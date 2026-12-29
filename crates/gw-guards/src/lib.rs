//! Runtime guards: `Tool Output Folding` (`archived_logs`) and 3-stage `Spot Escalation`
//! trajectory thrashing protection.

mod archive;
mod error;
mod folding;
mod thrashing;

pub use archive::{ArchivedLogPage, FoldingPolicy, LogArchiveStore};
pub use error::GuardError;
pub use folding::{fold_oversized_tool_messages, FoldedMessageStats};
pub use thrashing::{EscalationStage, ThrashingTracker, ThrashingVerdict};
