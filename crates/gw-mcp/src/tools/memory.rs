use std::time::{SystemTime, UNIX_EPOCH};

use gw_core::{ProjectClassification, WorkflowScene};
use gw_memory::{
    BlackboardQuery, MemoryKind, MemorySearchQuery, PostBlackboardInput, RecordMemoryInput,
    SluiceWatermark,
};
use gw_workflow::KanbanStore;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::ControlPlaneService;

const DEFAULT_MEMORY_SEARCH_LIMIT: usize = 10;
const MAX_MEMORY_SEARCH_LIMIT: usize = 50;
const DEFAULT_BLACKBOARD_TTL_MS: i64 = 3_600_000;

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct MemorySearchArgs {
    pub query: String,
    #[serde(default)]
    pub project_classification: Option<String>,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct MemoryRecordArgs {
    #[schemars(length(min = 1))]
    pub title: String,
    pub trigger_condition: String,
    #[schemars(length(min = 1))]
    pub recommended_fix: String,
    #[serde(default)]
    pub project_classification: Option<String>,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub error_pattern: Option<String>,
    #[serde(default)]
    pub negative_snippet: Option<String>,
    #[serde(default)]
    pub positive_snippet: Option<String>,
    #[serde(default)]
    pub anchor_paths: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct BlackboardPostArgs {
    #[schemars(length(min = 1))]
    pub worktree_id: String,
    #[schemars(length(min = 1))]
    pub summary: String,
    #[serde(default)]
    pub project_classification: Option<String>,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub affected_paths: Option<Vec<String>>,
    #[serde(default)]
    pub ttl_ms: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars")]
pub(crate) struct BlackboardListArgs {
    #[serde(default)]
    pub project_classification: Option<String>,
    #[serde(default)]
    pub lease_token: Option<String>,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub include_archived: Option<bool>,
}

impl ControlPlaneService {
    pub(super) fn memory_router() -> ToolRouter<Self> {
        Self::memory_tool_router()
    }

    async fn validate_optional_lease_classification(
        &self,
        lease_token: Option<&str>,
    ) -> Result<Option<ProjectClassification>, CallToolResult> {
        let Some(raw_token) = lease_token else {
            return Ok(None);
        };
        let trimmed = raw_token.trim();
        if trimmed.is_empty() {
            return Err(self.structured_tool_error(
                "invalid_card_lease",
                "lease_token must not be empty when supplied",
            ));
        }
        let Some(store) = self.control_plane.kanban().cloned() else {
            return Err(self.structured_tool_error(
                "invalid_card_lease",
                "Card Lease cannot be validated because Thin Kanban store is not attached",
            ));
        };
        let owned_token = trimmed.to_string();
        let res = tokio::task::spawn_blocking(move || {
            store.validate_lease(&owned_token, KanbanStore::current_time_ms())
        })
        .await;

        let lease = match res {
            Ok(Ok(ctx)) => ctx,
            Ok(Err(err)) => {
                return Err(self.structured_tool_error("invalid_card_lease", &err.to_string()));
            }
            Err(err) => {
                return Err(self.structured_tool_error("internal_error", &err.to_string()));
            }
        };

        if let Err(err) = self.control_plane.redactor().register_secret(trimmed) {
            tracing::warn!(error = %err, "failed to register validated MCP lease_token in SecretRedactor");
        }
        Ok(Some(lease.classification))
    }

    fn parse_optional_classification(
        &self,
        raw: Option<&str>,
    ) -> Result<Option<ProjectClassification>, CallToolResult> {
        match raw {
            None => Ok(None),
            Some(s) => ProjectClassification::parse_header(s)
                .map(Some)
                .map_err(|err| self.structured_tool_error("invalid_argument", &err.to_string())),
        }
    }

    fn parse_optional_kind(&self, raw: Option<&str>) -> Result<Option<MemoryKind>, CallToolResult> {
        match raw {
            None => Ok(None),
            Some(s) => MemoryKind::parse_str(s)
                .map(Some)
                .map_err(|err| self.structured_tool_error("invalid_argument", &err.to_string())),
        }
    }

    fn parse_optional_scene(
        &self,
        raw: Option<&str>,
    ) -> Result<Option<WorkflowScene>, CallToolResult> {
        match raw {
            None => Ok(None),
            Some(s) => WorkflowScene::parse_header(s)
                .map(Some)
                .map_err(|err| self.structured_tool_error("invalid_argument", &err.to_string())),
        }
    }

    async fn resolve_read_watermark(
        &self,
        lease_token: Option<&str>,
        requested_raw: Option<&str>,
    ) -> Result<SluiceWatermark, CallToolResult> {
        let lease_cls = self
            .validate_optional_lease_classification(lease_token)
            .await?;
        let requested_cls = self.parse_optional_classification(requested_raw)?;
        let policy = self.control_plane.memory_policy();
        let ceiling = lease_cls.unwrap_or(policy.mcp_max_classification);
        if let Some(req) = requested_cls {
            if req > ceiling {
                return Err(self.structured_tool_error(
                    "classification_ceiling_exceeded",
                    &format!(
                        "requested project_classification `{}` exceeds MCP read ceiling `{}`",
                        req.as_header_value(),
                        ceiling.as_header_value()
                    ),
                ));
            }
        }
        Ok(SluiceWatermark::new(
            requested_cls.unwrap_or(ceiling),
            policy.mcp_trust_level,
        ))
    }

    async fn resolve_write_classification(
        &self,
        lease_token: Option<&str>,
        requested_raw: Option<&str>,
    ) -> Result<ProjectClassification, CallToolResult> {
        let lease_cls = self
            .validate_optional_lease_classification(lease_token)
            .await?;
        let requested_cls = self.parse_optional_classification(requested_raw)?;
        let policy = self.control_plane.memory_policy();
        let floor = lease_cls.unwrap_or(policy.mcp_min_write_classification);
        if let Some(req) = requested_cls {
            if req < floor {
                return Err(self.structured_tool_error(
                    "classification_downgrade_denied",
                    &format!(
                        "requested project_classification `{}` is below MCP write floor `{}`",
                        req.as_header_value(),
                        floor.as_header_value()
                    ),
                ));
            }
        }
        Ok(requested_cls.unwrap_or(floor))
    }

    fn scrubbed_structured_result<T: Serialize>(&self, payload: &T) -> CallToolResult {
        let raw = match serde_json::to_string(payload) {
            Ok(s) => s,
            Err(err) => return self.structured_tool_error("serialization_error", &err.to_string()),
        };
        let scrubbed = self.control_plane.redact_str(&raw);
        match serde_json::from_str::<Value>(&scrubbed) {
            Ok(val) => CallToolResult::structured(val),
            Err(err) => self.structured_tool_error("serialization_error", &err.to_string()),
        }
    }
}

#[tool_router(router = memory_tool_router)]
impl ControlPlaneService {
    #[tool(
        name = "memory_search",
        description = "Search hybrid cognitive memories (Pitfall, DiclExemplar, TutorProfile) under strict Classification Sluice Read Ceiling."
    )]
    async fn memory_search(
        &self,
        Parameters(args): Parameters<MemorySearchArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(memory) = self.control_plane.memory().cloned() else {
            return Ok(
                self.structured_tool_error("service_unavailable", "MemoryBackend is not attached")
            );
        };
        let watermark = match self
            .resolve_read_watermark(
                args.lease_token.as_deref(),
                args.project_classification.as_deref(),
            )
            .await
        {
            Ok(wm) => wm,
            Err(err_res) => return Ok(err_res),
        };
        let kind = match self.parse_optional_kind(args.kind.as_deref()) {
            Ok(k) => k,
            Err(err_res) => return Ok(err_res),
        };
        let scene = match self.parse_optional_scene(args.scene.as_deref()) {
            Ok(s) => s,
            Err(err_res) => return Ok(err_res),
        };
        let limit = match args.limit {
            Some(0) => {
                return Ok(self.structured_tool_error("invalid_argument", "limit must be >= 1"));
            }
            Some(n) => n.min(MAX_MEMORY_SEARCH_LIMIT),
            None => DEFAULT_MEMORY_SEARCH_LIMIT,
        };

        let scrubbed_query = self.control_plane.redact_str(&args.query);
        let search_res = memory
            .search_memories(MemorySearchQuery {
                watermark,
                query: scrubbed_query,
                project_id: None,
                kinds: kind.map(|k| vec![k]),
                scene,
                include_stale: false,
                limit,
            })
            .await;

        Ok(match search_res {
            Ok(entries) => self.scrubbed_structured_result(&json!({ "entries": entries })),
            Err(err) => self.structured_tool_error("storage_error", &err.to_string()),
        })
    }

    #[tool(
        name = "memory_record",
        description = "Record a scrubbed cognitive memory entry under strict Classification Sluice Write Floor."
    )]
    async fn memory_record(
        &self,
        Parameters(args): Parameters<MemoryRecordArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(memory) = self.control_plane.memory().cloned() else {
            return Ok(
                self.structured_tool_error("service_unavailable", "MemoryBackend is not attached")
            );
        };
        let classification = match self
            .resolve_write_classification(
                args.lease_token.as_deref(),
                args.project_classification.as_deref(),
            )
            .await
        {
            Ok(cls) => cls,
            Err(err_res) => return Ok(err_res),
        };
        let kind = match self.parse_optional_kind(args.kind.as_deref()) {
            Ok(Some(k)) => k,
            Ok(None) => MemoryKind::Pitfall,
            Err(err_res) => return Ok(err_res),
        };
        let scene = match self.parse_optional_scene(args.scene.as_deref()) {
            Ok(s) => s,
            Err(err_res) => return Ok(err_res),
        };

        let input = RecordMemoryInput {
            id: None,
            project_id: "default".to_string(),
            classification,
            kind,
            scene,
            title: self.control_plane.redact_str(&args.title),
            trigger_condition: self.control_plane.redact_str(&args.trigger_condition),
            error_pattern: args
                .error_pattern
                .as_deref()
                .map_or_else(String::new, |s| self.control_plane.redact_str(s)),
            recommended_fix: self.control_plane.redact_str(&args.recommended_fix),
            negative_snippet: args
                .negative_snippet
                .as_deref()
                .map(|s| self.control_plane.redact_str(s)),
            positive_snippet: args
                .positive_snippet
                .as_deref()
                .map(|s| self.control_plane.redact_str(s)),
            anchor_paths: args
                .anchor_paths
                .unwrap_or_default()
                .into_iter()
                .map(|p| self.control_plane.redact_str(&p))
                .collect(),
            now_ms: current_epoch_ms(),
        };

        Ok(match memory.record_memory(input).await {
            Ok(record) => self.scrubbed_structured_result(&json!({ "record": record })),
            Err(err) => self.structured_tool_error("invalid_argument", &err.to_string()),
        })
    }

    #[tool(
        name = "blackboard_post",
        description = "Broadcast a scrubbed interface-change summary across parallel worktrees under Classification Sluice Write Floor."
    )]
    async fn blackboard_post(
        &self,
        Parameters(args): Parameters<BlackboardPostArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(memory) = self.control_plane.memory().cloned() else {
            return Ok(
                self.structured_tool_error("service_unavailable", "MemoryBackend is not attached")
            );
        };
        let classification = match self
            .resolve_write_classification(
                args.lease_token.as_deref(),
                args.project_classification.as_deref(),
            )
            .await
        {
            Ok(cls) => cls,
            Err(err_res) => return Ok(err_res),
        };
        let ttl_ms = args.ttl_ms.unwrap_or(DEFAULT_BLACKBOARD_TTL_MS);
        if ttl_ms <= 0 {
            return Ok(self.structured_tool_error("invalid_argument", "ttl_ms must be > 0"));
        }

        let input = PostBlackboardInput {
            id: None,
            batch_id: args.batch_id.as_deref().map_or_else(
                || "default".to_string(),
                |s| self.control_plane.redact_str(s),
            ),
            worktree_id: self.control_plane.redact_str(&args.worktree_id),
            branch_name: args
                .branch_name
                .as_deref()
                .map(|s| self.control_plane.redact_str(s)),
            classification,
            summary: self.control_plane.redact_str(&args.summary),
            affected_paths: args
                .affected_paths
                .unwrap_or_default()
                .into_iter()
                .map(|p| self.control_plane.redact_str(&p))
                .collect(),
            ttl_ms,
            now_ms: current_epoch_ms(),
        };

        Ok(match memory.post_blackboard(input).await {
            Ok(entry) => self.scrubbed_structured_result(&json!({ "entry": entry })),
            Err(err) => self.structured_tool_error("invalid_argument", &err.to_string()),
        })
    }

    #[tool(
        name = "blackboard_list",
        description = "List active parallel Blackboard broadcasts permitted by Classification Sluice Read Ceiling."
    )]
    async fn blackboard_list(
        &self,
        Parameters(args): Parameters<BlackboardListArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let Some(memory) = self.control_plane.memory().cloned() else {
            return Ok(
                self.structured_tool_error("service_unavailable", "MemoryBackend is not attached")
            );
        };
        let watermark = match self
            .resolve_read_watermark(
                args.lease_token.as_deref(),
                args.project_classification.as_deref(),
            )
            .await
        {
            Ok(wm) => wm,
            Err(err_res) => return Ok(err_res),
        };

        let query = BlackboardQuery {
            watermark,
            batch_id: args
                .batch_id
                .as_deref()
                .map(|s| self.control_plane.redact_str(s)),
            exclude_worktree_id: None,
            include_archived: args.include_archived.unwrap_or(false),
            now_ms: current_epoch_ms(),
        };

        Ok(match memory.list_blackboard(query).await {
            Ok(entries) => self.scrubbed_structured_result(&json!({ "entries": entries })),
            Err(err) => self.structured_tool_error("storage_error", &err.to_string()),
        })
    }
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
