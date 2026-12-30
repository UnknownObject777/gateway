//! `Scavenger Bot` runtime, non-blocking `BotEventBus`, `ScavengerPolicy` idle backoff,
//! and SQLite `ProposalStore` with deterministic 4-category approval gates.

mod approval;
mod bots;
mod error;
mod events;
mod model;
mod policy;
mod sinks;
mod store;

pub use bots::canary_transport::{
    CanaryProbeOutcome, CanaryProbeTarget, CanaryTransport, MockCanaryTransport,
    ReqwestCanaryTransport, DEFAULT_CANARY_PROMPT, DEFAULT_CANARY_TOKEN,
};
pub use bots::secops_auditor::SecOpsAuditorConfig;
pub use bots::shadow_replay::{
    summarize_shadow_replay, HttpShadowReplayHook, MockShadowReplayHook, ShadowReplayCase,
    ShadowReplayHook, ShadowReplayResult, ShadowReplaySummary,
};
pub use bots::skill_smith::SkillSmithConfig;
pub use bots::sre_finops::SreFinOpsConfig;
pub use bots::{BotCycleReport, BotStatusSnapshot, ScavengerBotConfig, ScavengerBotRuntime};
pub use error::BotError;
pub use events::{BotEventBus, GatewayRuntimeEvent, DEFAULT_BOT_EVENT_CAPACITY};
pub use gw_core::PseudonymRuleKind;
pub use model::{
    ApprovedPseudonymRule, ApprovedRouteOverride, BotKind, BotProposal, BotRunRecord,
    CreateProposalInput, DiclPromotionPayload, MorningBrief, ProposalCategory, ProposalStatus,
    PseudonymRulePayload, RoutePolicyPayload,
};
pub use policy::{
    ForegroundActivityTracker, ForegroundLoadGuard, ScavengerPolicy, DEFAULT_IDLE_QUIET_WINDOW_MS,
};
pub use sinks::{
    AnchoredMemoryItem, ApprovedDiclRecord, CompletedWorktreeScope, DiclPromotionSink,
    InMemoryDiclPromotionSink, InMemoryMaintenanceTarget, InMemoryPseudonymRuleSink,
    InMemoryRouteOverrideSink, MemoryMaintenanceTarget, PseudonymRuleSink, RouteOverrideSink,
};
pub use store::ProposalStore;
