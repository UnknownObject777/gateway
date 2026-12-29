use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use bytes::Bytes;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::error::BenchError;

/// Deterministic multi-track fault-injecting HTTP/SSE upstream simulator (`agentic-gateway-bench.md` §3).
///
/// Exposes three distinct loopback `Compute Track` endpoints:
/// - `primary_flash_base_url()` (`/primary/v1`): injects HTTP `429`/`503` bursts, torn `<think>` and
///   malformed `tool_calls` SSE frames, and stubborn Flash thrashing loops;
/// - `backup_flash_base_url()` (`/backup/v1`): healthy backup Flash track for failover verification;
/// - `flagship_rescue_base_url()` (`/flagship/v1`): Flagship rescue track resolving Stage 2 `Spot Escalation`.
pub struct ChaosUpstreamSimulator {
    addr: SocketAddr,
    counters: Arc<ChaosCounters>,
    server_task: JoinHandle<()>,
}

impl std::fmt::Debug for ChaosUpstreamSimulator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChaosUpstreamSimulator")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct ChaosCounters {
    primary_rate_limits: AtomicU64,
    backup_hits: AtomicU64,
    flagship_spot_hits: AtomicU64,
}

impl ChaosUpstreamSimulator {
    /// Binds and starts a local [`ChaosUpstreamSimulator`] on an ephemeral loopback port.
    pub async fn start() -> Result<Self, BenchError> {
        let counters = Arc::new(ChaosCounters::default());
        let app = Router::new()
            .route("/primary/v1/chat/completions", post(primary_flash_handler))
            .route("/backup/v1/chat/completions", post(backup_flash_handler))
            .route("/flagship/v1/chat/completions", post(flagship_handler))
            .with_state(Arc::clone(&counters));

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|err| BenchError::Transport(err.to_string()))?;
        let addr = listener
            .local_addr()
            .map_err(|err| BenchError::Transport(err.to_string()))?;
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        Ok(Self {
            addr,
            counters,
            server_task,
        })
    }

    #[must_use]
    pub fn primary_flash_base_url(&self) -> String {
        format!("http://{}/primary/v1", self.addr)
    }

    #[must_use]
    pub fn backup_flash_base_url(&self) -> String {
        format!("http://{}/backup/v1", self.addr)
    }

    #[must_use]
    pub fn flagship_rescue_base_url(&self) -> String {
        format!("http://{}/flagship/v1", self.addr)
    }

    #[must_use]
    pub fn backup_hits(&self) -> u64 {
        self.counters.backup_hits.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn flagship_spot_hits(&self) -> u64 {
        self.counters.flagship_spot_hits.load(Ordering::Relaxed)
    }

    pub fn shutdown(self) {
        self.server_task.abort();
    }
}

fn extract_task_index(payload: &Value) -> usize {
    let blob = payload
        .get("messages")
        .map_or_else(String::new, Value::to_string);
    for idx in 0..10_usize {
        if blob.contains(&format!("[chaos-task-{idx:02}]")) {
            return idx;
        }
    }
    0
}

fn has_virtual_git_tool(payload: &Value) -> bool {
    payload
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter().any(|t| {
                t.get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(Value::as_str)
                    == Some("git_status_or_diff")
            })
        })
}

fn has_succeeded_tool_output(payload: &Value) -> bool {
    payload
        .get("messages")
        .and_then(Value::as_array)
        .is_some_and(|msgs| {
            msgs.iter().any(|m| {
                m.get("role").and_then(Value::as_str) == Some("tool")
                    && m.get("content")
                        .and_then(Value::as_str)
                        .is_some_and(|c| c.contains("TOOL_OK"))
            })
        })
}

async fn primary_flash_handler(
    State(counters): State<Arc<ChaosCounters>>,
    Json(payload): Json<Value>,
) -> Response {
    let task_idx = extract_task_index(&payload);

    // Fault Class 1 (tasks 0, 3, 6): HTTP 429 / 503 burst on primary track.
    if matches!(task_idx, 0 | 3 | 6) {
        counters.primary_rate_limits.fetch_add(1, Ordering::Relaxed);
        let status = if task_idx == 6 {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::TOO_MANY_REQUESTS
        };
        return (
            status,
            Json(json!({
                "error": {
                    "message": "simulated primary upstream rate limit / capacity burst",
                    "type": "rate_limit_error"
                }
            })),
        )
            .into_response();
    }

    // Fault Class 2 (tasks 1, 4, 7): Torn <think> tag + missing tool_calls index + repeated function.name + wrong finish_reason="stop".
    if matches!(task_idx, 1 | 4 | 7) {
        if has_succeeded_tool_output(&payload) {
            return clean_completion_sse("TASK_COMPLETE_AFTER_SSE_REPAIR");
        }
        return malformed_torn_tool_sse(task_idx, has_virtual_git_tool(&payload));
    }

    // Fault Class 3 (tasks 2, 5, 8): Repeated identical failing tool-call loop on Flash track.
    if matches!(task_idx, 2 | 5 | 8) {
        if has_succeeded_tool_output(&payload) {
            return clean_completion_sse("TASK_COMPLETE_AFTER_SPOT_ESCALATION");
        }
        return failing_loop_tool_sse(task_idx, has_virtual_git_tool(&payload));
    }

    // Task 9: Clean control task.
    if has_succeeded_tool_output(&payload) {
        clean_completion_sse("TASK_COMPLETE_CLEAN")
    } else {
        clean_valid_tool_sse(has_virtual_git_tool(&payload))
    }
}

async fn backup_flash_handler(
    State(counters): State<Arc<ChaosCounters>>,
    Json(payload): Json<Value>,
) -> Response {
    counters.backup_hits.fetch_add(1, Ordering::Relaxed);
    let task_idx = extract_task_index(&payload);
    if matches!(task_idx, 2 | 5 | 8) && !has_succeeded_tool_output(&payload) {
        return failing_loop_tool_sse(task_idx, has_virtual_git_tool(&payload));
    }
    if has_succeeded_tool_output(&payload) {
        clean_completion_sse("TASK_COMPLETE_VIA_BACKUP")
    } else {
        clean_valid_tool_sse(has_virtual_git_tool(&payload))
    }
}

async fn flagship_handler(
    State(counters): State<Arc<ChaosCounters>>,
    Json(payload): Json<Value>,
) -> Response {
    counters.flagship_spot_hits.fetch_add(1, Ordering::Relaxed);
    let _ = payload;
    // Flagship model breaks the thrashing loop by emitting the valid recovery command (`--fix-valid`).
    let chunk1 = json!({
        "id": "chatcmpl-flagship-rescue",
        "object": "chat.completion.chunk",
        "model": "claude-sonnet-4-5",
        "choices": [{
            "index": 0,
            "delta": {
                "role": "assistant",
                "tool_calls": [{
                    "index": 0,
                    "id": "call_flagship_fix",
                    "type": "function",
                    "function": {
                        "name": "bash",
                        "arguments": "{\"command\":\"cargo test --package gw-core --fix-valid\"}"
                    }
                }]
            },
            "finish_reason": Value::Null
        }]
    });
    let chunk2 = json!({
        "id": "chatcmpl-flagship-rescue",
        "object": "chat.completion.chunk",
        "model": "claude-sonnet-4-5",
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "tool_calls"
        }]
    });
    sse_from_chunks(vec![
        format!("data: {chunk1}\n\n"),
        format!("data: {chunk2}\n\ndata: [DONE]\n\n"),
    ])
}

fn malformed_torn_tool_sse(task_idx: usize, use_virtual: bool) -> Response {
    let (tool_name, arg_part1, arg_part2) = if use_virtual {
        ("git_status_or_diff", "{\"mode\":", "\"status\"}")
    } else {
        ("bash", "{\"command\":", "\"git status\"}")
    };
    let call_id = format!("call_torn_{task_idx}");

    // Split <think> mid-tag across chunks, omit `index` on tool_calls, repeat `function.name`,
    // and emit contradictory `"finish_reason": "stop"` after tool_calls!
    let f1 = json!({
        "id": "chatcmpl-torn",
        "object": "chat.completion.chunk",
        "model": "deepseek-v3-flash",
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": "<thi" }, "finish_reason": Value::Null }]
    });
    let f2 = json!({
        "id": "chatcmpl-torn",
        "object": "chat.completion.chunk",
        "model": "deepseek-v3-flash",
        "choices": [{ "index": 0, "delta": { "content": "nk>inspecting torn stream</th" }, "finish_reason": Value::Null }]
    });
    let f3 = json!({
        "id": "chatcmpl-torn",
        "object": "chat.completion.chunk",
        "model": "deepseek-v3-flash",
        "choices": [{
            "index": 0,
            "delta": {
                "content": "ink>",
                "tool_calls": [{
                    "id": call_id,
                    "type": "function",
                    "function": { "name": tool_name, "arguments": arg_part1 }
                }]
            },
            "finish_reason": Value::Null
        }]
    });
    let f4 = json!({
        "id": "chatcmpl-torn",
        "object": "chat.completion.chunk",
        "model": "deepseek-v3-flash",
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "id": call_id,
                    "function": { "name": tool_name, "arguments": arg_part2 }
                }]
            },
            "finish_reason": "stop"
        }]
    });

    let raw_f1 = format!("data: {f1}\n\n");
    let split_mid = raw_f1.len() / 2;
    sse_from_chunks(vec![
        raw_f1[..split_mid].to_string(),
        format!("{}\ndata: {f2}\n\n", &raw_f1[split_mid..]),
        format!("data: {f3}\n\n"),
        format!("data: {f4}\n\ndata: [DONE]\n\n"),
    ])
}

fn failing_loop_tool_sse(task_idx: usize, use_virtual: bool) -> Response {
    let (tool_name, args) = if use_virtual {
        (
            "run_scoped_test",
            r#"{"runner":"cargo_test","filter":"broken_thrash_loop"}"#,
        )
    } else {
        ("bash", r#"{"command":"cargo test broken_thrash_loop"}"#)
    };
    let f1 = json!({
        "id": "chatcmpl-thrash",
        "object": "chat.completion.chunk",
        "model": "deepseek-v3-flash",
        "choices": [{
            "index": 0,
            "delta": {
                "role": "assistant",
                "tool_calls": [{
                    "index": 0,
                    "id": format!("call_thrash_{task_idx}"),
                    "type": "function",
                    "function": { "name": tool_name, "arguments": args }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });
    sse_from_chunks(vec![format!("data: {f1}\n\ndata: [DONE]\n\n")])
}

fn clean_valid_tool_sse(use_virtual: bool) -> Response {
    let (tool_name, args) = if use_virtual {
        ("git_status_or_diff", r#"{"mode":"status"}"#)
    } else {
        ("bash", r#"{"command":"git status"}"#)
    };
    let f1 = json!({
        "id": "chatcmpl-clean-tool",
        "object": "chat.completion.chunk",
        "model": "deepseek-v3-flash",
        "choices": [{
            "index": 0,
            "delta": {
                "role": "assistant",
                "tool_calls": [{
                    "index": 0,
                    "id": "call_clean_01",
                    "type": "function",
                    "function": { "name": tool_name, "arguments": args }
                }]
            },
            "finish_reason": "tool_calls"
        }]
    });
    sse_from_chunks(vec![format!("data: {f1}\n\ndata: [DONE]\n\n")])
}

fn clean_completion_sse(marker: &str) -> Response {
    let f1 = json!({
        "id": "chatcmpl-complete",
        "object": "chat.completion.chunk",
        "model": "deepseek-v3-flash",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": marker },
            "finish_reason": "stop"
        }]
    });
    sse_from_chunks(vec![format!("data: {f1}\n\ndata: [DONE]\n\n")])
}

fn sse_from_chunks(chunks: Vec<String>) -> Response {
    let stream = futures_util::stream::iter(
        chunks
            .into_iter()
            .map(|c| Ok::<Bytes, std::convert::Infallible>(Bytes::from(c))),
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
