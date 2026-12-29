mod accumulator;
mod lowering;
mod schemas;

use serde::{Deserialize, Serialize};

pub use accumulator::VirtualToolAccumulator;
pub use lowering::{
    lower_virtual_tool_call, lower_virtual_tool_call_json, normalize_historical_virtual_tool_calls,
};
pub use schemas::static_virtual_tools;

/// Maximum buffered virtual tool-call arguments size per slot (`64 KiB`).
pub const MAX_VIRTUAL_TOOL_ARGS_BYTES: usize = 65_536;

/// Strict virtual tools exposed to `FlashGuided` models and lowered to native `bash`/`pwsh`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VirtualToolKind {
    SafeCodeSearch,
    RunScopedTest,
    GitStatusOrDiff,
    InspectArchivedLog,
}

impl VirtualToolKind {
    /// Returns the canonical `OpenAI` function tool name.
    #[must_use]
    pub const fn as_tool_name(self) -> &'static str {
        match self {
            Self::SafeCodeSearch => "safe_code_search",
            Self::RunScopedTest => "run_scoped_test",
            Self::GitStatusOrDiff => "git_status_or_diff",
            Self::InspectArchivedLog => "inspect_archived_log",
        }
    }

    /// Resolves a function tool name to a [`VirtualToolKind`] if it is a gateway virtual tool.
    #[must_use]
    pub fn from_tool_name(name: &str) -> Option<Self> {
        match name {
            "safe_code_search" => Some(Self::SafeCodeSearch),
            "run_scoped_test" => Some(Self::RunScopedTest),
            "git_status_or_diff" => Some(Self::GitStatusOrDiff),
            "inspect_archived_log" => Some(Self::InspectArchivedLog),
            _ => None,
        }
    }

    #[must_use]
    pub(crate) fn canonical_set(tools: &[Self]) -> Vec<Self> {
        let mut out = tools.to_vec();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Output of lowering a validated virtual tool call into a native `bash`/`pwsh` invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoweredToolCall {
    pub source_tool: VirtualToolKind,
    pub target_tool_name: &'static str,
    pub command: String,
    pub description: String,
    pub arguments_json: String,
}

/// Completed virtual tool call emitted by [`VirtualToolAccumulator`] upon slot completion/flush.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletedVirtualSlot {
    pub choice_index: usize,
    pub tool_index: usize,
    pub id: Option<String>,
    pub call_type: Option<String>,
    pub lowered: LoweredToolCall,
}

/// Outcome of feeding an incremental SSE tool-call delta into [`VirtualToolAccumulator`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccumulateAction {
    /// Non-virtual native tool delta; caller should forward immediately.
    Passthrough,
    /// Virtual tool delta buffered within the `64 KiB` slot limit.
    Buffered,
    /// Slot rotated to a new virtual tool `id`; previous slot was lowered and flushed.
    FlushedVirtual(CompletedVirtualSlot),
    /// Slot rotated to a native tool `id`; previous virtual slot was lowered and flushed,
    /// and the current delta should pass through.
    FlushedThenPassthrough(CompletedVirtualSlot),
}
