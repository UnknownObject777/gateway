use std::time::Duration;

use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::error::McpError;

const HEADER_MCP_SESSION_ID: &str = "Mcp-Session-Id";
const MAX_SSE_BUFFER_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;

/// Bridges newline-delimited JSON-RPC frames on `stdin`/`stdout` to a Streamable HTTP `/mcp` endpoint.
pub async fn run_mcp_stdio<R, W>(
    url: &str,
    stdin: R,
    mut stdout: W,
    client: &Client,
) -> Result<(), McpError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut reader = BufReader::new(stdin);
    let mut session_id: Option<String> = None;
    let mut line = String::new();

    loop {
        line.clear();
        let bytes_read = reader
            .read_line(&mut line)
            .await
            .map_err(|err| McpError::Io(format!("failed to read stdin: {err}")))?;
        if bytes_read == 0 {
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        forward_jsonrpc_frame(url, trimmed, &mut session_id, &mut stdout, client).await?;
    }

    if let Some(ref sid) = session_id {
        let _ = client
            .delete(url)
            .header(HEADER_MCP_SESSION_ID, sid)
            .timeout(Duration::from_secs(2))
            .send()
            .await;
    }

    Ok(())
}

async fn forward_jsonrpc_frame<W: AsyncWrite + Unpin>(
    url: &str,
    trimmed: &str,
    session_id: &mut Option<String>,
    stdout: &mut W,
    client: &Client,
) -> Result<(), McpError> {
    let parsed: Value = match serde_json::from_str(trimmed) {
        Ok(val) => val,
        Err(err) => {
            let msg = format!("invalid JSON-RPC frame on stdin: {err}");
            emit_jsonrpc_error(stdout, Value::Null, -32700, &msg).await?;
            return Err(McpError::InvalidInput(msg));
        }
    };
    let request_id = parsed.get("id").cloned();

    let mut req = client
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .body(trimmed.to_owned());

    if let Some(ref sid) = *session_id {
        req = req.header(HEADER_MCP_SESSION_ID, sid);
    }

    let mut response = match req.send().await {
        Ok(resp) => resp,
        Err(err) => {
            let msg = format!("failed to reach MCP endpoint {url}: {err}");
            emit_jsonrpc_error(stdout, request_id.unwrap_or(Value::Null), -32000, &msg).await?;
            return Err(McpError::Transport(msg));
        }
    };

    if let Some(sid) = response
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        *session_id = Some(sid.to_string());
    }

    let status = response.status();
    if status == StatusCode::ACCEPTED {
        return Ok(());
    }

    if !status.is_success() {
        let body_text = read_bounded_error_body(&mut response).await;
        let msg = if body_text.is_empty() {
            format!("MCP endpoint {url} returned HTTP {status}")
        } else {
            format!("MCP endpoint {url} returned HTTP {status}: {body_text}")
        };
        emit_jsonrpc_error(stdout, request_id.unwrap_or(Value::Null), -32000, &msg).await?;
        return Err(McpError::Transport(msg));
    }

    let is_sse = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

    let mut emitted_any = false;
    let forward_res = if is_sse {
        stream_sse_to_ndjson(&mut response, stdout, &mut emitted_any).await
    } else {
        emit_json_response(&mut response, stdout, &mut emitted_any).await
    };

    if let Err(err) = forward_res {
        if !emitted_any {
            let err_msg = err.to_string();
            let _ = emit_jsonrpc_error(stdout, request_id.unwrap_or(Value::Null), -32000, &err_msg)
                .await;
        }
        return Err(err);
    }

    Ok(())
}

async fn emit_json_response<W: AsyncWrite + Unpin>(
    response: &mut reqwest::Response,
    stdout: &mut W,
    emitted_any: &mut bool,
) -> Result<(), McpError> {
    let bytes = read_bounded_body(response, MAX_SSE_BUFFER_BYTES).await?;
    let text = String::from_utf8(bytes)
        .map_err(|_| McpError::Transport("non-UTF-8 JSON response from MCP".to_string()))?;
    let trimmed_resp = text.trim();
    if !trimmed_resp.is_empty() {
        let val: Value = serde_json::from_str(trimmed_resp)
            .map_err(|err| McpError::Transport(format!("invalid JSON response from MCP: {err}")))?;
        let compacted =
            serde_json::to_string(&val).map_err(|err| McpError::Serialization(err.to_string()))?;
        write_ndjson_line(stdout, &compacted).await?;
        *emitted_any = true;
    }
    Ok(())
}

async fn stream_sse_to_ndjson<W: AsyncWrite + Unpin>(
    response: &mut reqwest::Response,
    stdout: &mut W,
    emitted_any: &mut bool,
) -> Result<(), McpError> {
    let mut unwrapper = SseEventUnwrapper::default();

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| McpError::Transport(format!("failed reading MCP SSE stream: {err}")))?
    {
        let events = unwrapper.push_bytes(&chunk)?;
        for event_payload in events {
            write_ndjson_line(stdout, &compact_json_line(&event_payload)).await?;
            *emitted_any = true;
        }
    }

    if let Some(trailing) = unwrapper.finish()? {
        write_ndjson_line(stdout, &compact_json_line(&trailing)).await?;
        *emitted_any = true;
    }

    Ok(())
}

async fn read_bounded_body(
    response: &mut reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, McpError> {
    let mut buf = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| McpError::Transport(format!("failed reading MCP response body: {err}")))?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(McpError::Transport(format!(
                "MCP response exceeded {max_bytes} byte buffer limit"
            )));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn read_bounded_error_body(response: &mut reqwest::Response) -> String {
    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        let remaining = MAX_ERROR_BODY_BYTES.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take_len = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take_len]);
        if take_len < chunk.len() {
            break;
        }
    }
    String::from_utf8_lossy(&buf).trim().to_string()
}

async fn emit_jsonrpc_error<W: AsyncWrite + Unpin>(
    stdout: &mut W,
    id: Value,
    code: i64,
    message: &str,
) -> Result<(), McpError> {
    let frame = json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    });
    let serialized =
        serde_json::to_string(&frame).map_err(|err| McpError::Serialization(err.to_string()))?;
    write_ndjson_line(stdout, &serialized).await
}

async fn write_ndjson_line<W: AsyncWrite + Unpin>(
    stdout: &mut W,
    line: &str,
) -> Result<(), McpError> {
    stdout
        .write_all(line.as_bytes())
        .await
        .map_err(|err| McpError::Io(format!("failed writing stdout: {err}")))?;
    stdout
        .write_all(b"\n")
        .await
        .map_err(|err| McpError::Io(format!("failed writing stdout newline: {err}")))?;
    stdout
        .flush()
        .await
        .map_err(|err| McpError::Io(format!("failed flushing stdout: {err}")))?;
    Ok(())
}

fn compact_json_line(raw: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .and_then(|val| serde_json::to_string(&val))
        .unwrap_or_else(|_| raw.replace(['\r', '\n'], " "))
}

#[derive(Default)]
struct SseEventUnwrapper {
    byte_buf: Vec<u8>,
    data_lines: Vec<String>,
    data_bytes: usize,
}

impl SseEventUnwrapper {
    fn push_bytes(&mut self, chunk: &[u8]) -> Result<Vec<String>, McpError> {
        if self.byte_buf.len().saturating_add(chunk.len()) > MAX_SSE_BUFFER_BYTES {
            return Err(McpError::Transport(format!(
                "SSE event exceeded {MAX_SSE_BUFFER_BYTES} byte buffer limit"
            )));
        }
        self.byte_buf.extend_from_slice(chunk);

        let mut events = Vec::new();
        while let Some(pos) = self.byte_buf.iter().position(|&b| b == b'\n') {
            let mut raw_line = self.byte_buf.drain(..=pos).collect::<Vec<u8>>();
            if raw_line.last() == Some(&b'\n') {
                raw_line.pop();
            }
            if raw_line.last() == Some(&b'\r') {
                raw_line.pop();
            }
            let line = String::from_utf8(raw_line)
                .map_err(|_| McpError::Transport("non-UTF-8 SSE line from MCP".to_string()))?;
            if let Some(ev) = self.process_line(&line)? {
                events.push(ev);
            }
        }
        Ok(events)
    }

    fn finish(mut self) -> Result<Option<String>, McpError> {
        if !self.byte_buf.is_empty() {
            if self.byte_buf.last() == Some(&b'\r') {
                self.byte_buf.pop();
            }
            let line = String::from_utf8(std::mem::take(&mut self.byte_buf))
                .map_err(|_| McpError::Transport("non-UTF-8 trailing SSE bytes".to_string()))?;
            if let Some(ev) = self.process_line(&line)? {
                return Ok(Some(ev));
            }
        }
        Ok(self.flush_event())
    }

    fn process_line(&mut self, line: &str) -> Result<Option<String>, McpError> {
        if line.is_empty() {
            return Ok(self.flush_event());
        }
        if line.starts_with(':') {
            return Ok(None);
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let payload = rest.strip_prefix(' ').unwrap_or(rest);
            let line_cost = payload.len().saturating_add(1);
            if self.data_bytes.saturating_add(line_cost) > MAX_SSE_BUFFER_BYTES {
                return Err(McpError::Transport(format!(
                    "SSE event data exceeded {MAX_SSE_BUFFER_BYTES} byte buffer limit"
                )));
            }
            self.data_bytes += line_cost;
            self.data_lines.push(payload.to_string());
        }
        Ok(None)
    }

    fn flush_event(&mut self) -> Option<String> {
        self.data_bytes = 0;
        if self.data_lines.is_empty() {
            return None;
        }
        let joined = self.data_lines.join("\n");
        self.data_lines.clear();
        let trimmed = joined.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_unwrapper_rejects_cumulative_data_lines_exceeding_max_buffer_without_flush() {
        let mut unwrapper = SseEventUnwrapper::default();
        let payload = "a".repeat(1024 * 1024 - 1);
        let line = format!("data: {payload}\n");

        for _ in 0..4 {
            let events = unwrapper
                .push_bytes(line.as_bytes())
                .expect("chunks up to MAX_SSE_BUFFER_BYTES should fit");
            assert_eq!(events, Vec::<String>::new());
        }

        let err = unwrapper
            .push_bytes(b"data: x\n")
            .expect_err("5th data line exceeding MAX_SSE_BUFFER_BYTES must fail");
        assert!(
            matches!(err, McpError::Transport(_)),
            "expected McpError::Transport, got {err:?}"
        );
    }

    #[test]
    fn sse_unwrapper_rejects_repeated_empty_data_lines_exceeding_max_buffer() {
        let mut unwrapper = SseEventUnwrapper::default();
        let chunk = "data:\n".repeat(10_000);
        let mut hit_err = None;

        for _ in 0..500 {
            match unwrapper.push_bytes(chunk.as_bytes()) {
                Ok(events) => assert_eq!(events, Vec::<String>::new()),
                Err(err) => {
                    hit_err = Some(err);
                    break;
                }
            }
        }

        let err =
            hit_err.expect("repeated empty data: lines exceeding MAX_SSE_BUFFER_BYTES must fail");
        assert!(
            matches!(err, McpError::Transport(_)),
            "expected McpError::Transport, got {err:?}"
        );
    }

    #[test]
    fn sse_unwrapper_resets_data_bytes_on_flush() {
        let mut unwrapper = SseEventUnwrapper::default();
        let payload = "b".repeat(1024 * 1024);
        let event = format!("data: {payload}\ndata: {payload}\n\n");

        for _ in 0..3 {
            let events = unwrapper
                .push_bytes(event.as_bytes())
                .expect("flushed events should reset data_bytes");
            assert_eq!(events.len(), 1);
        }
    }
}
