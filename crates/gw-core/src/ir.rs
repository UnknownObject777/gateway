use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::domain::{ProjectClassification, WorkflowScene};

/// Normalized inbound message in the Gateway IR.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessageIr {
    pub role: String,
    #[serde(default)]
    pub content: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
}

/// Canonical inbound chat request IR shared across `gw-proxy` and middleware hooks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequestIr {
    pub model: String,
    pub messages: Vec<ChatMessageIr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<serde_json::Value>,
    #[serde(default)]
    pub stream: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logprobs: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_logprobs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_scene: Option<WorkflowScene>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_classification: Option<ProjectClassification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_run_id: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

/// Normalized incremental tool-call delta inside [`StreamChunkIr`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallDeltaIr {
    pub choice_index: usize,
    pub tool_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments_fragment: Option<String>,
}

/// Token accounting snapshot (authoritative upstream usage or deterministic fallback estimate).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageIr {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    #[serde(default)]
    pub estimated: bool,
}

/// Canonical outbound SSE chunk IR emitted by `gw-proxy` stream normalization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StreamChunkIr {
    TextDelta {
        choice_index: usize,
        content: String,
    },
    ReasoningDelta {
        choice_index: usize,
        content: String,
    },
    ToolCallDelta(ToolCallDeltaIr),
    Usage(UsageIr),
    Finish {
        choice_index: usize,
        reason: String,
    },
    Error {
        message: String,
        code: Option<u16>,
    },
    Done,
}
