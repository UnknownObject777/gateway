//! `Thin Kanban` SQLite state machine, SHA-256 `Card Lease` lifecycle, and heterogeneous
//! `review` model family routing.

mod db;
mod error;
mod lease;
mod model;
mod routing;

pub use db::KanbanStore;
pub use error::{KanbanError, LeaseError};
pub use model::{
    AskBlocker, AskChoice, AskResolution, BlockCardInput, BoardSnapshot, CardLeaseContext,
    CardPublicView, ClaimCardInput, CompleteCardInput, CreateCardInput, KanbanCard, KanbanColumn,
    MoveCardInput, ReadyCardsList, ResolveBlockInput, DEFAULT_LEASE_TTL_MS,
    DEFAULT_MAX_REVIEW_REJECTIONS, MAX_LEASE_TTL_MS,
};
pub use routing::{
    extract_model_family, select_heterogeneous_candidate, select_heterogeneous_model,
    HeterogeneousCandidate,
};
