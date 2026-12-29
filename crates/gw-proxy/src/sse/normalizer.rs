use std::collections::BTreeMap;

use bytes::Bytes;
use gw_compiler::ToolLoweringError;
use gw_core::UsageIr;
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use super::choice_delta::{
    apply_choice_finish_reason, build_flush_chunk, extract_frame_template, flush_choice_buffers,
    is_empty_withheld_frame, normalize_choice_delta, ChoiceStreamState,
};
use super::splitter::{SseLineSplitter, SseSplitError, MAX_SSE_FRAME_BYTES};
use super::telemetry::finalize_stream_telemetry;
pub(crate) use super::telemetry::{unix_epoch_ms_i64, SseProxyContext};
use crate::nim::parse_usage_value;

/// Spawns a background task that reads raw upstream bytes, performs bounded 1 MiB WHATWG SSE
/// splitting + Stream IR normalization + cross-chunk redaction + pseudonym restoration + virtual
/// tool lowering, and streams normalized SSE frames.
pub(crate) fn spawn_sse_normalizer(
    upstream_resp: reqwest::Response,
    ctx: SseProxyContext,
) -> ReceiverStream<Result<Bytes, std::io::Error>> {
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);

    tokio::spawn(async move {
        let mut runner = StreamRunner::new(ctx, tx);
        runner.drive(upstream_resp).await;
    });

    ReceiverStream::new(rx)
}

struct StreamRunner {
    ctx: SseProxyContext,
    tx: mpsc::Sender<Result<Bytes, std::io::Error>>,
    splitter: SseLineSplitter,
    data_lines: Vec<String>,
    choices: BTreeMap<usize, ChoiceStreamState>,
    last_template: Option<Map<String, Value>>,
    saw_usage: bool,
    usage: UsageIr,
    completion_chars: usize,
    assistant_preview: String,
    redactions_count: u64,
    emitted_done: bool,
    telemetry_recorded: bool,
}

impl StreamRunner {
    fn new(ctx: SseProxyContext, tx: mpsc::Sender<Result<Bytes, std::io::Error>>) -> Self {
        Self {
            ctx,
            tx,
            splitter: SseLineSplitter::new(MAX_SSE_FRAME_BYTES),
            data_lines: Vec::new(),
            choices: BTreeMap::new(),
            last_template: None,
            saw_usage: false,
            usage: UsageIr::default(),
            completion_chars: 0,
            assistant_preview: String::new(),
            redactions_count: 0,
            emitted_done: false,
            telemetry_recorded: false,
        }
    }

    async fn drive(&mut self, mut upstream_resp: reqwest::Response) {
        while let Some(chunk_res) = upstream_resp.chunk().await.transpose() {
            let chunk = match chunk_res {
                Ok(bytes) => bytes,
                Err(err) => {
                    let msg = format!("upstream stream transport error: {err}");
                    self.emit_stream_error(502, "upstream_stream_error", &msg)
                        .await;
                    return;
                }
            };

            let lines = match self.splitter.push_bytes(&chunk) {
                Ok(lines) => lines,
                Err(SseSplitError::FrameSizeLimitExceeded) => {
                    self.emit_stream_error(
                        502,
                        "frame_size_limit_exceeded",
                        "upstream SSE frame exceeded 1 MiB limit",
                    )
                    .await;
                    return;
                }
                Err(SseSplitError::InvalidUtf8) => {
                    self.emit_stream_error(
                        502,
                        "invalid_utf8_stream",
                        "upstream SSE stream contained invalid UTF-8",
                    )
                    .await;
                    return;
                }
            };

            for line in lines {
                if !self.handle_sse_line(&line).await {
                    return;
                }
            }
        }

        match self.splitter.finish() {
            Ok(Some(line)) => {
                if !self.handle_sse_line(&line).await {
                    return;
                }
            }
            Ok(None) => {}
            Err(SseSplitError::FrameSizeLimitExceeded) => {
                self.emit_stream_error(
                    502,
                    "frame_size_limit_exceeded",
                    "upstream SSE frame exceeded 1 MiB limit",
                )
                .await;
                return;
            }
            Err(SseSplitError::InvalidUtf8) => {
                self.emit_stream_error(
                    502,
                    "invalid_utf8_stream",
                    "upstream SSE stream contained invalid UTF-8",
                )
                .await;
                return;
            }
        }

        if !self.data_lines.is_empty() {
            let joined = self.data_lines.join("\n");
            self.data_lines.clear();
            if joined.trim() == "[DONE]" {
                self.handle_done().await;
                return;
            } else if serde_json::from_str::<Value>(&joined).is_ok()
                && !self.handle_event_data(&joined).await
            {
                return;
            }
        }

        if !self.emitted_done {
            let any_finish = self.choices.values().any(|c| c.saw_finish);
            if any_finish {
                self.handle_done().await;
            } else {
                self.emit_stream_error(
                    502,
                    "premature_eof",
                    "upstream SSE stream closed before completion",
                )
                .await;
            }
        }
    }

    async fn handle_sse_line(&mut self, line: &str) -> bool {
        if line.is_empty() {
            if self.data_lines.is_empty() {
                return true;
            }
            let payload = self.data_lines.join("\n");
            self.data_lines.clear();
            return self.handle_event_data(&payload).await;
        }

        if line.starts_with(':') {
            return true;
        }

        if let Some(rest) = line.strip_prefix("data:") {
            let val = rest.strip_prefix(' ').unwrap_or(rest);
            self.data_lines.push(val.to_string());
        }
        true
    }

    async fn handle_event_data(&mut self, payload: &str) -> bool {
        let trimmed = payload.trim();
        if trimmed == "[DONE]" {
            self.handle_done().await;
            return false;
        }

        let Ok(mut frame) = serde_json::from_str::<Value>(trimmed) else {
            let (scrubbed, count) = self.ctx.redactor.redact_and_count(trimmed);
            self.redactions_count = self.redactions_count.saturating_add(count);
            return self.send_sse_data(&scrubbed).await;
        };

        if let Some(err_obj) = frame.get("error").filter(|v| !v.is_null()) {
            let msg = err_obj
                .get("message")
                .and_then(Value::as_str)
                .map_or_else(|| err_obj.to_string(), str::to_string);
            let code = err_obj
                .get("code")
                .and_then(Value::as_u64)
                .and_then(|c| u16::try_from(c).ok())
                .unwrap_or(502);
            self.emit_stream_error(code, "upstream_stream_error", &msg)
                .await;
            return false;
        }

        if let Some(usage_val) = frame.get("usage") {
            if let Some(parsed) = parse_usage_value(usage_val) {
                self.saw_usage = true;
                self.usage = parsed;
            }
        }

        if let Some(template) = extract_frame_template(&frame) {
            self.last_template = Some(template);
        }

        let (pre_finish_chunks, stream_err) = self.normalize_choices_in_frame(&mut frame);

        if let Some((err_code, err_msg)) = stream_err {
            for pre_chunk in pre_finish_chunks {
                if !self.send_json_frame(&pre_chunk).await {
                    return false;
                }
            }
            self.emit_stream_error(502, err_code, &err_msg).await;
            return false;
        }

        for pre_chunk in pre_finish_chunks {
            if !self.send_json_frame(&pre_chunk).await {
                return false;
            }
        }

        if is_empty_withheld_frame(&frame) {
            return true;
        }

        self.send_json_frame(&frame).await
    }

    fn normalize_choices_in_frame(
        &mut self,
        frame: &mut Value,
    ) -> (Vec<Value>, Option<(&'static str, String)>) {
        let mut pre_finish_chunks: Vec<Value> = Vec::new();
        let mut stream_error: Option<(&'static str, String)> = None;

        let Some(choices_arr) = frame.get_mut("choices").and_then(Value::as_array_mut) else {
            return (pre_finish_chunks, stream_error);
        };

        for (pos, choice_val) in choices_arr.iter_mut().enumerate() {
            let Some(choice_obj) = choice_val.as_object_mut() else {
                continue;
            };
            let choice_index = choice_obj
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(pos);

            let state = self
                .choices
                .entry(choice_index)
                .or_insert_with(|| ChoiceStreamState::new(&self.ctx));

            if let Some(delta_obj) = choice_obj.get_mut("delta").and_then(Value::as_object_mut) {
                match normalize_choice_delta(
                    &self.ctx,
                    &mut self.completion_chars,
                    &mut self.redactions_count,
                    &mut self.assistant_preview,
                    choice_index,
                    state,
                    delta_obj,
                ) {
                    Ok(pre_rotation_deltas) => {
                        for flush_delta in pre_rotation_deltas {
                            pre_finish_chunks.push(build_flush_chunk(
                                self.last_template.as_ref(),
                                &self.ctx.model_label,
                                choice_index,
                                flush_delta,
                            ));
                        }
                    }
                    Err(err) => {
                        stream_error = Some(("tool_lowering_validation_failed", err.to_string()));
                        break;
                    }
                }
            }

            if let Some(raw_fr) = choice_obj
                .get("finish_reason")
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                if let Some(err) = apply_choice_finish_reason(
                    &self.ctx,
                    self.last_template.as_ref(),
                    choice_index,
                    state,
                    choice_obj,
                    &raw_fr,
                    &mut self.redactions_count,
                    &mut self.completion_chars,
                    &mut self.assistant_preview,
                    &mut pre_finish_chunks,
                ) {
                    stream_error = Some(err);
                    break;
                }
            }
        }

        (pre_finish_chunks, stream_error)
    }

    async fn flush_all_choices(
        &mut self,
        allow_virtual_flush: bool,
    ) -> Result<bool, ToolLoweringError> {
        let choice_indices: Vec<usize> = self.choices.keys().copied().collect();
        for idx in choice_indices {
            let mut flush_delta = None;
            if let Some(state) = self.choices.get_mut(&idx) {
                flush_delta = flush_choice_buffers(
                    &self.ctx,
                    idx,
                    state,
                    &mut self.redactions_count,
                    &mut self.completion_chars,
                    &mut self.assistant_preview,
                    allow_virtual_flush,
                )?;
            }
            if let Some(delta) = flush_delta {
                let chunk = build_flush_chunk(
                    self.last_template.as_ref(),
                    &self.ctx.model_label,
                    idx,
                    delta,
                );
                if !self.send_json_frame(&chunk).await {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    async fn handle_done(&mut self) {
        if self.emitted_done {
            return;
        }

        match self.flush_all_choices(true).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(err) => {
                self.emit_stream_error(502, "tool_lowering_validation_failed", &err.to_string())
                    .await;
                return;
            }
        }

        self.ctx.health_registry.record_success(&self.ctx.track_id);
        self.record_telemetry(200, None).await;
        self.send_done_marker().await;
    }

    async fn emit_stream_error(&mut self, status_code: u16, code: &str, message: &str) {
        let _ = self.flush_all_choices(false).await;
        let (scrubbed_msg, count) = self.ctx.redactor.redact_and_count(message);
        self.redactions_count = self.redactions_count.saturating_add(count);

        self.ctx
            .health_registry
            .record_failure(&self.ctx.track_id, Some(status_code));
        self.record_telemetry(status_code, Some(code.to_string()))
            .await;

        let err_frame = json!({
            "error": {
                "message": scrubbed_msg,
                "type": "upstream_stream_error",
                "param": Value::Null,
                "code": code,
            }
        });
        let _ = self.send_json_frame(&err_frame).await;
        self.send_done_marker().await;
    }

    async fn record_telemetry(&mut self, status_code: u16, error_code: Option<String>) {
        if self.telemetry_recorded {
            return;
        }
        self.telemetry_recorded = true;
        finalize_stream_telemetry(
            &mut self.ctx,
            self.saw_usage,
            self.usage,
            self.completion_chars,
            &self.assistant_preview,
            self.redactions_count,
            status_code,
            error_code,
        )
        .await;
    }

    async fn send_json_frame(&mut self, value: &Value) -> bool {
        let Ok(raw) = serde_json::to_string(value) else {
            return true;
        };
        let (scrubbed, count) = self.ctx.redactor.redact_and_count(&raw);
        self.redactions_count = self.redactions_count.saturating_add(count);
        self.send_sse_data(&scrubbed).await
    }

    async fn send_done_marker(&mut self) {
        if self.emitted_done {
            return;
        }
        self.emitted_done = true;
        let _ = self.send_sse_data("[DONE]").await;
    }

    async fn send_sse_data(&self, data: &str) -> bool {
        let frame = format!("data: {data}\n\n");
        self.tx.send(Ok(Bytes::from(frame))).await.is_ok()
    }
}
