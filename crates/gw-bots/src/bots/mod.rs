pub(crate) mod canary_transport;
pub(crate) mod flywheel_eval;
pub(crate) mod memory_gardener;
pub(crate) mod secops_auditor;
pub(crate) mod shadow_replay;
pub(crate) mod skill_smith;
pub(crate) mod sre_finops;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gw_core::TrackHealthRegistry;
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use uuid::Uuid;

use crate::error::BotError;
use crate::events::{BotEventBus, GatewayRuntimeEvent};
use crate::model::{BotKind, BotRunRecord, MorningBrief, ProposalStatus};
use crate::policy::{ForegroundActivityTracker, ScavengerPolicy};
use crate::sinks::{InMemoryMaintenanceTarget, MemoryMaintenanceTarget};
use crate::store::ProposalStore;

use self::canary_transport::{CanaryProbeTarget, CanaryTransport, MockCanaryTransport};
use self::flywheel_eval::FlywheelEvalBot;
use self::memory_gardener::MemoryGardenerBot;
use self::secops_auditor::{SecOpsAuditorBot, SecOpsAuditorConfig};
use self::shadow_replay::{ShadowReplayCase, ShadowReplayHook, ShadowReplaySummary};
use self::skill_smith::{SkillSmithBot, SkillSmithConfig};
use self::sre_finops::{SreFinOpsBot, SreFinOpsConfig};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BotStepStats {
    pub events_processed: u64,
    pub proposals_created: u64,
    pub alerts_raised: u64,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScavengerBotConfig {
    pub drain_batch_limit: usize,
    pub sre_finops: SreFinOpsConfig,
    pub skill_smith: SkillSmithConfig,
    pub secops_auditor: SecOpsAuditorConfig,
    pub workspace_root: PathBuf,
}

impl Default for ScavengerBotConfig {
    fn default() -> Self {
        Self {
            drain_batch_limit: 256,
            sre_finops: SreFinOpsConfig::default(),
            skill_smith: SkillSmithConfig::default(),
            secops_auditor: SecOpsAuditorConfig::default(),
            workspace_root: PathBuf::from("."),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCycleReport {
    pub deferred_by_load: bool,
    pub runs: Vec<BotRunRecord>,
    pub morning_brief: Option<MorningBrief>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotStatusSnapshot {
    pub inflight_requests: usize,
    pub last_active_ms: u64,
    pub can_scavenge: bool,
    pub dropped_events: u64,
    pub pending_proposals: usize,
    pub recent_runs: Vec<BotRunRecord>,
    pub latest_morning_brief: Option<MorningBrief>,
}

/// Coordinator executing all 5 `Scavenger Bot` roles under `ScavengerPolicy` idle backoff.
pub struct ScavengerBotRuntime {
    event_bus: Arc<BotEventBus>,
    staged_events: Mutex<Vec<GatewayRuntimeEvent>>,
    activity_tracker: ForegroundActivityTracker,
    policy: ScavengerPolicy,
    store: ProposalStore,
    redactor: Arc<SecretRedactor>,
    config: ScavengerBotConfig,
    health_registry: Arc<TrackHealthRegistry>,
    canary_transport: Arc<dyn CanaryTransport>,
    canary_targets: Vec<CanaryProbeTarget>,
    maintenance_target: Arc<dyn MemoryMaintenanceTarget>,
    flywheel: FlywheelEvalBot,
    sre_finops: SreFinOpsBot,
    skill_smith: SkillSmithBot,
    secops: SecOpsAuditorBot,
    memory_gardener: MemoryGardenerBot,
}

impl std::fmt::Debug for ScavengerBotRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScavengerBotRuntime")
            .field("policy", &self.policy)
            .finish_non_exhaustive()
    }
}

impl ScavengerBotRuntime {
    #[must_use]
    pub fn new(
        event_bus: Arc<BotEventBus>,
        activity_tracker: ForegroundActivityTracker,
        policy: ScavengerPolicy,
        store: ProposalStore,
        redactor: Arc<SecretRedactor>,
    ) -> Self {
        let config = ScavengerBotConfig::default();
        Self {
            event_bus,
            staged_events: Mutex::new(Vec::new()),
            activity_tracker,
            policy,
            store,
            redactor,
            flywheel: FlywheelEvalBot::new(),
            sre_finops: SreFinOpsBot::new(config.sre_finops.clone()),
            skill_smith: SkillSmithBot::new(config.skill_smith),
            secops: SecOpsAuditorBot::new(config.secops_auditor.clone()),
            memory_gardener: MemoryGardenerBot::new(config.workspace_root.clone()),
            config,
            health_registry: Arc::new(TrackHealthRegistry::default()),
            canary_transport: Arc::new(MockCanaryTransport::new()),
            canary_targets: Vec::new(),
            maintenance_target: Arc::new(InMemoryMaintenanceTarget::new()),
        }
    }

    #[must_use]
    pub fn with_config(mut self, config: ScavengerBotConfig) -> Self {
        self.sre_finops = SreFinOpsBot::new(config.sre_finops.clone());
        self.skill_smith = SkillSmithBot::new(config.skill_smith);
        self.secops = SecOpsAuditorBot::new(config.secops_auditor.clone());
        self.memory_gardener = MemoryGardenerBot::new(config.workspace_root.clone());
        self.config = config;
        self
    }

    #[must_use]
    pub fn with_health_registry(mut self, registry: Arc<TrackHealthRegistry>) -> Self {
        self.health_registry = registry;
        self
    }

    #[must_use]
    pub fn with_shadow_replay_hook(mut self, hook: Arc<dyn ShadowReplayHook>) -> Self {
        self.flywheel = self.flywheel.with_shadow_replay_hook(hook);
        self
    }

    #[must_use]
    pub fn with_canary_transport(mut self, transport: Arc<dyn CanaryTransport>) -> Self {
        self.canary_transport = transport;
        self
    }

    #[must_use]
    pub fn with_canary_targets(mut self, targets: Vec<CanaryProbeTarget>) -> Self {
        self.canary_targets = targets;
        self
    }

    #[must_use]
    pub fn with_memory_maintenance(mut self, target: Arc<dyn MemoryMaintenanceTarget>) -> Self {
        self.maintenance_target = target;
        self
    }

    #[must_use]
    pub fn with_workspace_root(mut self, workspace_root: PathBuf) -> Self {
        self.memory_gardener
            .set_workspace_root(workspace_root.clone());
        self.config.workspace_root = workspace_root;
        self
    }

    /// Evaluates offline/shadow replay cases through the attached [`ShadowReplayHook`],
    /// scrubs all notes with [`SecretRedactor`], and records a `flywheel_eval` `bot_runs` entry.
    pub async fn run_shadow_replay(
        &self,
        cases: &[ShadowReplayCase],
    ) -> Result<ShadowReplaySummary, BotError> {
        let started_at_ms = i64::try_from(self.activity_tracker.now_ms()).unwrap_or(i64::MAX);
        let summary = self
            .flywheel
            .evaluate_shadow_replay(cases, &self.redactor)
            .await?;
        let completed_at_ms = self.activity_tracker.now_ms_i64().max(started_at_ms);

        let record = BotRunRecord {
            id: format!("run_{}", Uuid::new_v4().simple()),
            bot_kind: BotKind::FlywheelEval,
            started_at_ms,
            completed_at_ms,
            deferred_by_load: false,
            events_processed: u64::try_from(summary.total_cases).unwrap_or(u64::MAX),
            proposals_created: 0,
            alerts_raised: u64::try_from(summary.regressions).unwrap_or(u64::MAX),
            morning_brief_json: None,
            summary: format!(
                "flywheel_eval shadow replay evaluated {} case(s): {} passed, {} regression(s)",
                summary.total_cases, summary.passed_cases, summary.regressions
            ),
        };
        self.store.record_bot_run(&record)?;
        Ok(summary)
    }

    /// Runs one scavenger cycle for `filter` (or all 5 bots when `None`), respecting `ScavengerPolicy`
    /// unless `force == true`, and recording every run (including `deferred_by_load`) in `bot_runs`.
    pub async fn run_cycle(
        &self,
        filter: Option<BotKind>,
        force: bool,
        now_ms: i64,
    ) -> Result<BotCycleReport, BotError> {
        let selected_bots = filter.map_or_else(|| BotKind::ALL.to_vec(), |kind| vec![kind]);
        let now_u64 = u64::try_from(now_ms.max(0)).unwrap_or(0);
        if !force && !self.policy.can_scavenge(&self.activity_tracker, now_u64) {
            return self.record_deferred_runs(selected_bots, now_ms);
        }

        let events = self.collect_events_for(&selected_bots)?;
        let mut runs = Vec::with_capacity(selected_bots.len());
        let mut latest_brief = None;

        for kind in selected_bots {
            let bot_events: Vec<GatewayRuntimeEvent> = events
                .iter()
                .filter(|ev| event_owner(ev) == kind)
                .cloned()
                .collect();

            let (record, maybe_brief) = self.execute_bot(kind, &bot_events, now_ms).await?;
            if let Some(brief) = maybe_brief {
                latest_brief = Some(brief);
            }
            self.store.record_bot_run(&record)?;
            runs.push(record);
        }

        Ok(BotCycleReport {
            deferred_by_load: false,
            runs,
            morning_brief: latest_brief,
        })
    }

    fn record_deferred_runs(
        &self,
        selected_bots: Vec<BotKind>,
        now_ms: i64,
    ) -> Result<BotCycleReport, BotError> {
        let mut deferred_runs = Vec::with_capacity(selected_bots.len());
        for kind in selected_bots {
            let record = BotRunRecord {
                id: format!("run_{}", Uuid::new_v4().simple()),
                bot_kind: kind,
                started_at_ms: now_ms,
                completed_at_ms: now_ms,
                deferred_by_load: true,
                events_processed: 0,
                proposals_created: 0,
                alerts_raised: 0,
                morning_brief_json: None,
                summary: "deferred by foreground load policy".to_string(),
            };
            self.store.record_bot_run(&record)?;
            deferred_runs.push(record);
        }
        Ok(BotCycleReport {
            deferred_by_load: true,
            runs: deferred_runs,
            morning_brief: None,
        })
    }

    async fn execute_bot(
        &self,
        kind: BotKind,
        bot_events: &[GatewayRuntimeEvent],
        now_ms: i64,
    ) -> Result<(BotRunRecord, Option<MorningBrief>), BotError> {
        match kind {
            BotKind::FlywheelEval => {
                let stats = FlywheelEvalBot::process_events(
                    bot_events,
                    &self.store,
                    &self.redactor,
                    now_ms,
                )?;
                Ok((build_run_record(kind, now_ms, stats, None), None))
            }
            BotKind::SreFinOps => {
                let stats = self
                    .sre_finops
                    .run(
                        bot_events,
                        &self.canary_targets,
                        self.canary_transport.as_ref(),
                        &self.health_registry,
                        &self.store,
                        now_ms,
                    )
                    .await?;
                Ok((build_run_record(kind, now_ms, stats, None), None))
            }
            BotKind::SkillSmith => {
                let stats = self.skill_smith.process_events(
                    bot_events,
                    &self.store,
                    &self.redactor,
                    now_ms,
                )?;
                Ok((build_run_record(kind, now_ms, stats, None), None))
            }
            BotKind::SecOpsAuditor => {
                let stats = self
                    .secops
                    .process_events(bot_events, &self.store, now_ms)?;
                Ok((build_run_record(kind, now_ms, stats, None), None))
            }
            BotKind::MemoryGardener => {
                let (stats, brief) = self.memory_gardener.run(
                    bot_events,
                    self.maintenance_target.as_ref(),
                    &self.store,
                    &self.redactor,
                    now_ms,
                )?;
                let brief_json = serde_json::to_string(&brief)
                    .map_err(|err| BotError::Serialization(err.to_string()))?;
                Ok((
                    build_run_record(kind, now_ms, stats, Some(brief_json)),
                    Some(brief),
                ))
            }
        }
    }

    #[must_use]
    pub fn staged_events_len(&self) -> usize {
        self.staged_events.lock().map_or(0, |g| g.len())
    }

    pub fn status_snapshot(&self, now_ms: i64) -> Result<BotStatusSnapshot, BotError> {
        let now_u64 = u64::try_from(now_ms.max(0)).unwrap_or(0);
        let pending_proposals = self
            .store
            .list_proposals(Some(ProposalStatus::Pending))?
            .len();
        let recent_runs = self.store.list_bot_runs(None, 25)?;
        let latest_morning_brief = self.store.latest_morning_brief()?;

        Ok(BotStatusSnapshot {
            inflight_requests: self.activity_tracker.inflight_requests(),
            last_active_ms: self.activity_tracker.last_active_ms(),
            can_scavenge: self.policy.can_scavenge(&self.activity_tracker, now_u64),
            dropped_events: self.event_bus.dropped_events(),
            pending_proposals,
            recent_runs,
            latest_morning_brief,
        })
    }

    pub fn spawn_background_loop(
        self: Arc<Self>,
        interval: Duration,
        mut shutdown: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let safe_interval = interval.max(Duration::from_millis(1));
            let mut ticker = tokio::time::interval_at(
                tokio::time::Instant::now() + safe_interval,
                safe_interval,
            );
            loop {
                tokio::select! {
                    _ = shutdown.changed() => {
                        if *shutdown.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let now = self.activity_tracker.now_ms_i64();
                        if let Err(err) = self.run_cycle(None, false, now).await {
                            tracing::warn!(error = %err, "scavenger bot background cycle failed");
                        }
                    }
                }
            }
        })
    }

    fn collect_events_for(
        &self,
        selected_bots: &[BotKind],
    ) -> Result<Vec<GatewayRuntimeEvent>, BotError> {
        let drained = self
            .event_bus
            .drain_batch(self.config.drain_batch_limit.max(1));
        let mut staged = self
            .staged_events
            .lock()
            .map_err(|_| BotError::Storage("staged_events mutex poisoned".to_string()))?;

        let mut combined = Vec::with_capacity(staged.len() + drained.len());
        combined.append(&mut *staged);
        combined.extend(drained);

        let mut matching = Vec::new();
        for ev in combined {
            if selected_bots.contains(&event_owner(&ev)) {
                matching.push(ev);
            } else {
                staged.push(ev);
            }
        }
        Ok(matching)
    }
}

const fn event_owner(event: &GatewayRuntimeEvent) -> BotKind {
    match event {
        GatewayRuntimeEvent::SpotEscalationRecovered { .. } => BotKind::FlywheelEval,
        GatewayRuntimeEvent::TelemetrySampled { .. } => BotKind::SreFinOps,
        GatewayRuntimeEvent::ToolLoweringFailed { .. }
        | GatewayRuntimeEvent::KanbanReviewRejected { .. } => BotKind::SkillSmith,
        GatewayRuntimeEvent::OutboundPromptMirrored { .. } => BotKind::SecOpsAuditor,
        GatewayRuntimeEvent::KanbanCardCompleted { .. } => BotKind::MemoryGardener,
    }
}

fn build_run_record(
    bot_kind: BotKind,
    now_ms: i64,
    stats: BotStepStats,
    morning_brief_json: Option<String>,
) -> BotRunRecord {
    BotRunRecord {
        id: format!("run_{}", Uuid::new_v4().simple()),
        bot_kind,
        started_at_ms: now_ms,
        completed_at_ms: now_ms,
        deferred_by_load: false,
        events_processed: stats.events_processed,
        proposals_created: stats.proposals_created,
        alerts_raised: stats.alerts_raised,
        morning_brief_json,
        summary: stats.summary,
    }
}

pub(crate) fn scrub_bearer_and_secrets(
    raw: &str,
    bearer: Option<&str>,
    redactor: Option<&SecretRedactor>,
) -> String {
    let without_bearer = match bearer {
        Some(tok) if !tok.is_empty() => raw.replace(tok, gw_vault::REDACTION_MARKER),
        _ => raw.to_string(),
    };
    match redactor {
        Some(r) => r.redact(&without_bearer),
        None => without_bearer,
    }
}

pub(crate) fn flatten_single_line(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect()
}
