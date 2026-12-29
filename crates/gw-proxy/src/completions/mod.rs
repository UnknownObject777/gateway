mod guards_and_lease;
mod lowering;
mod m3_memory_tap;
mod m3_taps;
mod non_streaming;
mod pipeline;
mod routing;
mod track_selection;
mod upstream;

use axum::http::HeaderMap;
use axum::response::Response;

pub(crate) use m3_taps::{
    emit_spot_escalation_recovered, emit_telemetry_sampled, emit_tool_lowering_failed,
    emit_tutor_session_completed, OtelSpanMeta, SpotRecoveryHint, ToolLoweringFailureTap,
};
pub(crate) use pipeline::chat_completions_handler;

pub(super) fn attach_gateway_headers(resp: &mut Response, gw_headers: &HeaderMap) {
    for (name, val) in gw_headers {
        resp.headers_mut().insert(name, val.clone());
    }
}
