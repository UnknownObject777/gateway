use crate::domain::{ActiveTier, ProjectClassification, WorkflowScene};
use crate::error::CoreError;
use crate::ir::{ChatRequestIr, StreamChunkIr};

/// Per-request metadata passed to reserved Tower onion middleware hooks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiddlewareContext {
    pub workflow_run_id: Option<String>,
    pub workflow_scene: WorkflowScene,
    pub project_classification: ProjectClassification,
    pub active_tier: ActiveTier,
    pub track_id: Option<String>,
}

/// Reserved inbound hook trait for M2/M3 middleware (`Capability-Adaptive Compiler`, etc.).
pub trait InboundRequestHook: Send + Sync {
    fn name(&self) -> &'static str;

    fn on_inbound(
        &self,
        _ctx: &MiddlewareContext,
        _request: &mut ChatRequestIr,
    ) -> Result<(), CoreError> {
        Ok(())
    }
}

/// Reserved outbound stream hook trait for M2/M3 middleware (`Tool Lowering`, `Reversible Pseudonymization`, etc.).
pub trait OutboundStreamHook: Send + Sync {
    fn name(&self) -> &'static str;

    fn on_chunk(
        &self,
        _ctx: &MiddlewareContext,
        _chunk: &mut StreamChunkIr,
    ) -> Result<(), CoreError> {
        Ok(())
    }
}

/// Unified Tower-compatible onion middleware reservation trait (no-op in M1).
pub trait GatewayMiddlewareHook: InboundRequestHook + OutboundStreamHook {}

impl<T> GatewayMiddlewareHook for T where T: InboundRequestHook + OutboundStreamHook {}

/// Default M1 pass-through hook implementing zero-overhead no-op forwarding.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopMiddlewareHook;

impl InboundRequestHook for NoopMiddlewareHook {
    fn name(&self) -> &'static str {
        "noop"
    }
}

impl OutboundStreamHook for NoopMiddlewareHook {
    fn name(&self) -> &'static str {
        "noop"
    }
}
