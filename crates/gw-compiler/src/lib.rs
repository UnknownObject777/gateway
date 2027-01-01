//! `Capability-Adaptive Compiler` and cross-platform `Tool Lowering` (`bash` / `pwsh`).

mod compat;
mod compiler;
mod error;
mod prompt;
mod shell;
mod skills;
mod virtual_tools;

pub use compat::drop_unsupported_params;
pub use compiler::{AdaptiveCompiler, CompileInput, CompiledRequest};
pub use error::{CompilerError, ToolLoweringError};
pub use prompt::static_system_prompt;
pub use shell::TargetShell;
pub use skills::{load_matching_skill_snippets, SkillSnippet};
pub use virtual_tools::{
    lower_virtual_tool_call, lower_virtual_tool_call_json, normalize_historical_virtual_tool_calls,
    static_virtual_tools, AccumulateAction, CompletedVirtualSlot, LoweredToolCall,
    VirtualToolAccumulator, VirtualToolKind, MAX_VIRTUAL_TOOL_ARGS_BYTES,
};
