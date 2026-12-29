mod guards_and_lease;
mod lowering;
mod pipeline;
mod routing;
mod upstream;

use axum::http::HeaderMap;
use axum::response::Response;

pub(crate) use pipeline::chat_completions_handler;

pub(super) fn attach_gateway_headers(resp: &mut Response, gw_headers: &HeaderMap) {
    for (name, val) in gw_headers {
        resp.headers_mut().insert(name, val.clone());
    }
}
