use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use gw_core::{
    calculate_cost_and_savings, ActiveTier, MiddlewareContext, OutboundStreamHook,
    ProjectClassification, ResolvedModelPricing, RouteTrustLevel, StreamChunkIr, TelemetryEvent,
    TelemetrySink, ToolCallDeltaIr, TrackHealthRegistry, UsageIr, WorkflowScene,
};
use gw_vault::{SecretRedactor, StreamingRedactor};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use crate::nim::{
    estimate_tokens_from_chars, normalize_finish_reason, parse_usage_value, FinishReasonOutcome,
};

/// Hard cap (`1 MiB`) on a single SSE line or accumulated event block before a delimiter.
pub(crate) const MAX_SSE_FRAME_BYTES: usize = 1_048_576;

const MAX_THINK_HOLDBACK_BYTES: usize = 18;

const THINK_TAGS: [(&str, &str); 3] = [
    ("<think>", "</think>"),
    ("<thinking>", "</thinking>"),
    ("<budget:thinking>", "</budget:thinking>"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SseSplitError {
    FrameSizeLimitExceeded,
    InvalidUtf8,
}

/// Strict WHATWG SSE line splitter (`\r\n`, `\r`, `\n` only) with byte-0 UTF-8 BOM stripping
/// and a hard `MAX_SSE_FRAME_BYTES` (`1 MiB`) memory bound.
#[derive(Debug)]
pub(crate) struct SseLineSplitter {
    bom_resolved: bool,
    bom_buf: Vec<u8>,
    after_cr: bool,
    line_buf: Vec<u8>,
    event_bytes: usize,
    max_bytes: usize,
}

impl SseLineSplitter {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            bom_resolved: false,
            bom_buf: Vec::with_capacity(3),
            after_cr: false,
            line_buf: Vec::new(),
            event_bytes: 0,
            max_bytes,
        }
    }

    pub fn push_bytes(&mut self, chunk: &[u8]) -> Result<Vec<String>, SseSplitError> {
        let mut slice = chunk;
        let mut leftover_bom: Option<Vec<u8>> = None;

        if !self.bom_resolved {
            let needed = 3 - self.bom_buf.len();
            let take = slice.len().min(needed);
            self.bom_buf.extend_from_slice(&slice[..take]);
            slice = &slice[take..];

            if self.bom_buf.len() == 3 {
                self.bom_resolved = true;
                if self.bom_buf == [0xEF, 0xBB, 0xBF] {
                    self.bom_buf.clear();
                } else {
                    leftover_bom = Some(std::mem::take(&mut self.bom_buf));
                }
            } else if !self.bom_buf.is_empty() && ![0xEF, 0xBB, 0xBF].starts_with(&self.bom_buf) {
                self.bom_resolved = true;
                leftover_bom = Some(std::mem::take(&mut self.bom_buf));
            } else {
                return Ok(Vec::new());
            }
        }

        let mut lines = Vec::new();
        if let Some(prefix) = leftover_bom {
            self.process_slice(&prefix, &mut lines)?;
        }
        self.process_slice(slice, &mut lines)?;
        Ok(lines)
    }

    fn process_slice(
        &mut self,
        slice: &[u8],
        lines: &mut Vec<String>,
    ) -> Result<(), SseSplitError> {
        for &b in slice {
            if self.after_cr {
                self.after_cr = false;
                if b == b'\n' {
                    continue;
                }
            }

            match b {
                b'\r' => {
                    self.after_cr = true;
                    let line = self.take_line()?;
                    if line.is_empty() {
                        self.event_bytes = 0;
                    }
                    lines.push(line);
                }
                b'\n' => {
                    let line = self.take_line()?;
                    if line.is_empty() {
                        self.event_bytes = 0;
                    }
                    lines.push(line);
                }
                other => {
                    if self.line_buf.len() + 1 > self.max_bytes
                        || self.event_bytes + 1 > self.max_bytes
                    {
                        return Err(SseSplitError::FrameSizeLimitExceeded);
                    }
                    self.line_buf.push(other);
                    self.event_bytes += 1;
                }
            }
        }
        Ok(())
    }

    fn take_line(&mut self) -> Result<String, SseSplitError> {
        let bytes = std::mem::take(&mut self.line_buf);
        String::from_utf8(bytes).map_err(|_| SseSplitError::InvalidUtf8)
    }

    pub fn finish(&mut self) -> Result<Option<String>, SseSplitError> {
        if !self.bom_resolved && !self.bom_buf.is_empty() {
            self.bom_resolved = true;
            let prefix = std::mem::take(&mut self.bom_buf);
            let mut lines = Vec::new();
            self.process_slice(&prefix, &mut lines)?;
        }
        if self.line_buf.is_empty() {
            Ok(None)
        } else {
            self.take_line().map(Some)
        }
    }
}

#[derive(Debug, Clone)]
enum ThinkState {
    OutsideTag {
        buf: String,
    },
    InsideThink {
        close_tag: &'static str,
        holdback: String,
    },
    PassedBody,
}

impl Default for ThinkState {
    fn default() -> Self {
        Self::OutsideTag { buf: String::new() }
    }
}

impl ThinkState {
    /// Splits incoming `delta.content` into `(emitted_reasoning, emitted_content)`.
    fn push(&mut self, input: &str) -> (String, String) {
        let mut out_reasoning = String::new();
        let mut out_content = String::new();

        match self {
            Self::PassedBody => {
                out_content.push_str(input);
            }
            Self::OutsideTag { buf } => {
                buf.push_str(input);
                let trimmed = buf.trim_start();
                if trimmed.is_empty() {
                    if buf.len() > MAX_THINK_HOLDBACK_BYTES {
                        let flushed = std::mem::take(buf);
                        *self = Self::PassedBody;
                        out_content.push_str(&flushed);
                    }
                    return (out_reasoning, out_content);
                }

                if !trimmed.starts_with('<') {
                    let flushed = std::mem::take(buf);
                    *self = Self::PassedBody;
                    out_content.push_str(&flushed);
                    return (out_reasoning, out_content);
                }

                let mut matched_open: Option<(&'static str, String)> = None;
                let mut is_prefix = false;
                for (open, close) in THINK_TAGS {
                    if let Some(after) = trimmed.strip_prefix(open) {
                        matched_open = Some((close, after.to_string()));
                        break;
                    }
                    if open.starts_with(trimmed) {
                        is_prefix = true;
                    }
                }

                if let Some((close_tag, after)) = matched_open {
                    *self = Self::InsideThink {
                        close_tag,
                        holdback: String::new(),
                    };
                    if !after.is_empty() {
                        let OwnedAfter(next) = OwnedAfter(after);
                        let (r, c) = self.push(&next);
                        out_reasoning.push_str(&r);
                        out_content.push_str(&c);
                    }
                    return (out_reasoning, out_content);
                }

                if is_prefix && trimmed.len() <= MAX_THINK_HOLDBACK_BYTES {
                    if buf.len() != trimmed.len() {
                        *buf = trimmed.to_string();
                    }
                    return (out_reasoning, out_content);
                }

                let flushed = std::mem::take(buf);
                *self = Self::PassedBody;
                out_content.push_str(&flushed);
            }
            Self::InsideThink {
                close_tag,
                holdback,
            } => {
                holdback.push_str(input);
                if let Some(close_idx) = holdback.find(*close_tag) {
                    out_reasoning.push_str(&holdback[..close_idx]);
                    let after = holdback[close_idx + close_tag.len()..].to_string();
                    *self = Self::PassedBody;
                    out_content.push_str(&after);
                    return (out_reasoning, out_content);
                }

                let safe_split = compute_holdback_split(holdback, close_tag);
                if safe_split > 0 {
                    out_reasoning.push_str(&holdback[..safe_split]);
                    holdback.drain(..safe_split);
                }
            }
        }

        (out_reasoning, out_content)
    }

    fn flush(&mut self) -> (String, String) {
        match std::mem::replace(self, Self::PassedBody) {
            Self::OutsideTag { buf } => (String::new(), buf),
            Self::InsideThink { holdback, .. } => (holdback, String::new()),
            Self::PassedBody => (String::new(), String::new()),
        }
    }
}

struct OwnedAfter(String);

fn compute_holdback_split(buf: &str, close_tag: &str) -> usize {
    let max_suffix = close_tag.len().saturating_sub(1).min(buf.len());
    let mut best_hold = 0usize;
    let start_search = buf.len().saturating_sub(max_suffix);
    for (idx, _) in buf.char_indices() {
        if idx < start_search {
            continue;
        }
        let suffix = &buf[idx..];
        if close_tag.starts_with(suffix) {
            best_hold = suffix.len();
            break;
        }
    }
    let mut split = buf.len().saturating_sub(best_hold);
    while split > 0 && !buf.is_char_boundary(split) {
        split -= 1;
    }
    split
}

struct ToolSlotState {
    id: Option<String>,
    first_name: Option<String>,
    saw_distinct_name: bool,
    args_scrubber: StreamingRedactor,
}

impl ToolSlotState {
    fn new(redactor: &SecretRedactor) -> Self {
        Self {
            id: None,
            first_name: None,
            saw_distinct_name: false,
            args_scrubber: redactor.new_stream_scrubber(),
        }
    }
}

struct ChoiceStreamState {
    think_state: ThinkState,
    saw_explicit_reasoning: bool,
    content_scrubber: StreamingRedactor,
    reasoning_scrubber: StreamingRedactor,
    tool_slots: BTreeMap<usize, ToolSlotState>,
    id_to_index: HashMap<String, usize>,
    next_tool_index: usize,
    last_tool_index: Option<usize>,
    saw_tool_calls: bool,
    saw_finish: bool,
}

impl ChoiceStreamState {
    fn new(redactor: &SecretRedactor) -> Self {
        Self {
            think_state: ThinkState::default(),
            saw_explicit_reasoning: false,
            content_scrubber: redactor.new_stream_scrubber(),
            reasoning_scrubber: redactor.new_stream_scrubber(),
            tool_slots: BTreeMap::new(),
            id_to_index: HashMap::new(),
            next_tool_index: 0,
            last_tool_index: None,
            saw_tool_calls: false,
            saw_finish: false,
        }
    }
}

/// Runtime parameters passed into the SSE stream normalizer task.
pub(crate) struct SseProxyContext {
    pub track_id: String,
    pub model_label: String,
    pub active_tier: ActiveTier,
    pub route_trust_level: RouteTrustLevel,
    pub workflow_run_id: Option<String>,
    pub workflow_scene: WorkflowScene,
    pub project_classification: ProjectClassification,
    pub prompt_chars: usize,
    pub resolved_pricing: ResolvedModelPricing,
    pub baseline_pricing: Option<ResolvedModelPricing>,
    pub redactor: Arc<SecretRedactor>,
    pub health_registry: Arc<TrackHealthRegistry>,
    pub telemetry: Option<TelemetrySink>,
    pub outbound_hooks: Vec<Arc<dyn OutboundStreamHook>>,
    pub started_at: Instant,
}

/// Spawns a background task that reads raw upstream bytes, performs bounded 1 MiB WHATWG SSE
/// splitting + Stream IR normalization + cross-chunk redaction, and streams normalized SSE frames.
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

        // Flush any final line without trailing newline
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

        // If `[DONE]` or final blank line was omitted at clean EOF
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

        self.capture_frame_template(&frame);

        let (pre_finish_chunks, abort_error) = self.normalize_choices_in_frame(&mut frame);

        if let Some(err_msg) = abort_error {
            for pre_chunk in pre_finish_chunks {
                if !self.send_json_frame(&pre_chunk).await {
                    return false;
                }
            }
            self.emit_stream_error(502, "upstream_stream_abort", &err_msg)
                .await;
            return false;
        }

        for pre_chunk in pre_finish_chunks {
            if !self.send_json_frame(&pre_chunk).await {
                return false;
            }
        }

        self.send_json_frame(&frame).await
    }

    fn capture_frame_template(&mut self, frame: &Value) {
        let Some(obj) = frame.as_object() else {
            return;
        };
        let mut template = Map::new();
        for key in ["id", "object", "created", "model", "system_fingerprint"] {
            if let Some(v) = obj.get(key) {
                template.insert(key.to_string(), v.clone());
            }
        }
        if !template.is_empty() {
            self.last_template = Some(template);
        }
    }

    fn normalize_choices_in_frame(&mut self, frame: &mut Value) -> (Vec<Value>, Option<String>) {
        let mut pre_finish_chunks: Vec<Value> = Vec::new();
        let mut abort_error: Option<String> = None;

        let Some(choices_arr) = frame.get_mut("choices").and_then(Value::as_array_mut) else {
            return (pre_finish_chunks, abort_error);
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

            let redactor = Arc::clone(&self.ctx.redactor);
            let state = self
                .choices
                .entry(choice_index)
                .or_insert_with(|| ChoiceStreamState::new(&redactor));

            if let Some(delta_obj) = choice_obj.get_mut("delta").and_then(Value::as_object_mut) {
                let pre_rotation_deltas = normalize_choice_delta(
                    &self.ctx,
                    &mut self.completion_chars,
                    &mut self.redactions_count,
                    choice_index,
                    state,
                    delta_obj,
                );
                for flush_delta in pre_rotation_deltas {
                    pre_finish_chunks.push(build_flush_chunk(
                        self.last_template.as_ref(),
                        &self.ctx.model_label,
                        choice_index,
                        flush_delta,
                    ));
                }
            }

            if let Some(raw_fr) = choice_obj
                .get("finish_reason")
                .and_then(Value::as_str)
                .map(str::to_string)
            {
                if let Some(err) = self.apply_choice_finish_reason(
                    choice_index,
                    choice_obj,
                    &raw_fr,
                    &mut pre_finish_chunks,
                ) {
                    abort_error = Some(err);
                    break;
                }
            }
        }

        (pre_finish_chunks, abort_error)
    }

    fn apply_choice_finish_reason(
        &mut self,
        choice_index: usize,
        choice_obj: &mut Map<String, Value>,
        raw_fr: &str,
        pre_finish_chunks: &mut Vec<Value>,
    ) -> Option<String> {
        let redactor = Arc::clone(&self.ctx.redactor);
        let state = self
            .choices
            .entry(choice_index)
            .or_insert_with(|| ChoiceStreamState::new(&redactor));

        if let Some(delta_obj) = choice_obj.get_mut("delta").and_then(Value::as_object_mut) {
            if !delta_obj.is_empty() {
                let extracted = std::mem::take(delta_obj);
                pre_finish_chunks.push(build_flush_chunk(
                    self.last_template.as_ref(),
                    &self.ctx.model_label,
                    choice_index,
                    extracted,
                ));
            }
        }

        match normalize_finish_reason(raw_fr) {
            FinishReasonOutcome::Abort => Some(format!(
                "upstream stream aborted with finish_reason={raw_fr}"
            )),
            FinishReasonOutcome::Normalized(mut norm_fr) => {
                if state.saw_tool_calls && norm_fr == "stop" {
                    norm_fr = "tool_calls";
                }
                if let Some(flush_delta) = flush_choice_buffers(
                    state,
                    &redactor,
                    &mut self.redactions_count,
                    &mut self.completion_chars,
                ) {
                    pre_finish_chunks.push(build_flush_chunk(
                        self.last_template.as_ref(),
                        &self.ctx.model_label,
                        choice_index,
                        flush_delta,
                    ));
                }
                state.saw_finish = true;
                choice_obj.insert(
                    "finish_reason".to_string(),
                    Value::String(norm_fr.to_string()),
                );
                None
            }
        }
    }

    async fn flush_all_choices(&mut self) -> bool {
        let choice_indices: Vec<usize> = self.choices.keys().copied().collect();
        let redactor = Arc::clone(&self.ctx.redactor);
        for idx in choice_indices {
            let mut flush_delta = None;
            if let Some(state) = self.choices.get_mut(&idx) {
                flush_delta = flush_choice_buffers(
                    state,
                    &redactor,
                    &mut self.redactions_count,
                    &mut self.completion_chars,
                );
            }
            if let Some(delta) = flush_delta {
                let chunk = build_flush_chunk(
                    self.last_template.as_ref(),
                    &self.ctx.model_label,
                    idx,
                    delta,
                );
                if !self.send_json_frame(&chunk).await {
                    return false;
                }
            }
        }
        true
    }

    async fn handle_done(&mut self) {
        if self.emitted_done {
            return;
        }

        if !self.flush_all_choices().await {
            return;
        }

        self.ctx.health_registry.record_success(&self.ctx.track_id);
        self.record_telemetry(200, None);
        self.send_done_marker().await;
    }

    async fn emit_stream_error(&mut self, status_code: u16, code: &str, message: &str) {
        let _ = self.flush_all_choices().await;
        let (scrubbed_msg, count) = self.ctx.redactor.redact_and_count(message);
        self.redactions_count = self.redactions_count.saturating_add(count);

        self.ctx
            .health_registry
            .record_failure(&self.ctx.track_id, Some(status_code));
        self.record_telemetry(status_code, Some(code.to_string()));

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

    fn record_telemetry(&mut self, status_code: u16, error_code: Option<String>) {
        if self.telemetry_recorded {
            return;
        }
        self.telemetry_recorded = true;

        let final_usage = if self.saw_usage {
            self.usage
        } else {
            UsageIr {
                prompt_tokens: estimate_tokens_from_chars(self.ctx.prompt_chars),
                completion_tokens: estimate_tokens_from_chars(self.completion_chars),
                cached_tokens: 0,
                reasoning_tokens: 0,
                estimated: true,
            }
        };

        let cost = calculate_cost_and_savings(
            &self.ctx.resolved_pricing,
            &final_usage,
            self.ctx.baseline_pricing.as_ref(),
        );

        if let Some(ref sink) = self.ctx.telemetry {
            let latency_ms =
                u64::try_from(self.ctx.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
            sink.record_non_blocking(TelemetryEvent {
                created_at_ms: unix_epoch_ms_i64(),
                workflow_run_id: self.ctx.workflow_run_id.clone(),
                workflow_scene: self.ctx.workflow_scene,
                project_classification: self.ctx.project_classification,
                track_id: self.ctx.track_id.clone(),
                route_trust_level: self.ctx.route_trust_level,
                active_tier: self.ctx.active_tier,
                model: self.ctx.model_label.clone(),
                status_code,
                prompt_tokens: final_usage.prompt_tokens,
                completion_tokens: final_usage.completion_tokens,
                cached_tokens: final_usage.cached_tokens,
                reasoning_tokens: final_usage.reasoning_tokens,
                usage_estimated: final_usage.estimated,
                estimated_cost_usd: cost.estimated_cost_usd,
                estimated_savings_usd: cost.estimated_savings_usd,
                redactions_count: self.redactions_count,
                latency_ms,
                error_code,
            });
        }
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

fn normalize_choice_delta(
    ctx: &SseProxyContext,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    choice_index: usize,
    state: &mut ChoiceStreamState,
    delta: &mut Map<String, Value>,
) -> Vec<Map<String, Value>> {
    // 1. Unify delta.reasoning -> delta.reasoning_content
    let explicit_rc = delta
        .get("reasoning_content")
        .and_then(Value::as_str)
        .map(str::to_string);
    let alt_reasoning = delta
        .remove("reasoning")
        .and_then(|v| v.as_str().map(str::to_string));

    let mut incoming_reasoning = String::new();
    if let Some(rc) = explicit_rc {
        if !rc.is_empty() {
            state.saw_explicit_reasoning = true;
            incoming_reasoning.push_str(&rc);
        }
    } else if let Some(r) = alt_reasoning {
        if !r.is_empty() {
            state.saw_explicit_reasoning = true;
            incoming_reasoning.push_str(&r);
        }
    }

    // 2. Process delta.content through <think> extractor if no explicit reasoning seen
    let mut incoming_content = String::new();
    if let Some(raw_content) = delta.get("content").and_then(Value::as_str) {
        if state.saw_explicit_reasoning {
            incoming_content.push_str(raw_content);
        } else {
            let (think_r, body_c) = state.think_state.push(raw_content);
            if !think_r.is_empty() {
                incoming_reasoning.push_str(&think_r);
            }
            if !body_c.is_empty() {
                incoming_content.push_str(&body_c);
            }
        }
    }

    // 3. Scrub reasoning & content via StreamingRedactor
    if !incoming_reasoning.is_empty() {
        let before_count = state.reasoning_scrubber.redactions_count();
        let scrubbed_r = state.reasoning_scrubber.push_str(&incoming_reasoning);
        *redactions_count = redactions_count
            .saturating_add(state.reasoning_scrubber.redactions_count() - before_count);
        if scrubbed_r.is_empty() {
            delta.remove("reasoning_content");
        } else {
            *completion_chars = completion_chars.saturating_add(scrubbed_r.chars().count());
            run_outbound_hooks(
                ctx,
                StreamChunkIr::ReasoningDelta {
                    choice_index,
                    content: scrubbed_r.clone(),
                },
            );
            delta.insert("reasoning_content".to_string(), Value::String(scrubbed_r));
        }
    } else if delta.get("reasoning_content").is_some_and(Value::is_null) {
        delta.remove("reasoning_content");
    }

    if delta.contains_key("content") || !incoming_content.is_empty() {
        if incoming_content.is_empty() {
            if delta.get("content").is_some_and(Value::is_string) {
                delta.remove("content");
            }
        } else {
            let before_count = state.content_scrubber.redactions_count();
            let scrubbed_c = state.content_scrubber.push_str(&incoming_content);
            *redactions_count = redactions_count
                .saturating_add(state.content_scrubber.redactions_count() - before_count);
            if scrubbed_c.is_empty() {
                delta.remove("content");
            } else {
                *completion_chars = completion_chars.saturating_add(scrubbed_c.chars().count());
                run_outbound_hooks(
                    ctx,
                    StreamChunkIr::TextDelta {
                        choice_index,
                        content: scrubbed_c.clone(),
                    },
                );
                delta.insert("content".to_string(), Value::String(scrubbed_c));
            }
        }
    }

    // 4. Incremental delta.tool_calls repair
    let mut pre_rotation_deltas = Vec::new();
    if let Some(Value::Array(tool_calls)) = delta.get_mut("tool_calls") {
        normalize_delta_tool_calls(
            ctx,
            completion_chars,
            redactions_count,
            choice_index,
            state,
            tool_calls,
            &mut pre_rotation_deltas,
        );
    }
    pre_rotation_deltas
}

fn normalize_delta_tool_calls(
    ctx: &SseProxyContext,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    choice_index: usize,
    state: &mut ChoiceStreamState,
    tool_calls: &mut [Value],
    pre_rotation_deltas: &mut Vec<Map<String, Value>>,
) {
    for tc in tool_calls.iter_mut() {
        if let Some(tc_obj) = tc.as_object_mut() {
            normalize_single_tool_call(
                ctx,
                completion_chars,
                redactions_count,
                choice_index,
                state,
                tc_obj,
                pre_rotation_deltas,
            );
        }
    }
}

fn normalize_single_tool_call(
    ctx: &SseProxyContext,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
    choice_index: usize,
    state: &mut ChoiceStreamState,
    tc_obj: &mut Map<String, Value>,
    pre_rotation_deltas: &mut Vec<Map<String, Value>>,
) {
    let redactor = Arc::clone(&ctx.redactor);
    state.saw_tool_calls = true;

    let incoming_id = tc_obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let resolved_index = if let Some(idx) = tc_obj
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
    {
        idx
    } else if let Some(ref id_str) = incoming_id {
        if let Some(&existing_idx) = state.id_to_index.get(id_str) {
            existing_idx
        } else {
            let assigned = state.next_tool_index;
            state.next_tool_index = assigned + 1;
            state.id_to_index.insert(id_str.clone(), assigned);
            assigned
        }
    } else {
        state.last_tool_index.unwrap_or(0)
    };

    tc_obj.insert("index".to_string(), json!(resolved_index));
    state.last_tool_index = Some(resolved_index);
    state.next_tool_index = state.next_tool_index.max(resolved_index + 1);

    let slot = state
        .tool_slots
        .entry(resolved_index)
        .or_insert_with(|| ToolSlotState::new(&redactor));

    if let Some(ref new_id) = incoming_id {
        if let Some(ref prev_id) = slot.id {
            if prev_id != new_id {
                let before = slot.args_scrubber.redactions_count();
                let (tail_args, total) =
                    std::mem::replace(&mut slot.args_scrubber, redactor.new_stream_scrubber())
                        .finish();
                *redactions_count = redactions_count.saturating_add(total.saturating_sub(before));
                if !tail_args.is_empty() {
                    *completion_chars = completion_chars.saturating_add(tail_args.chars().count());
                    run_outbound_hooks(
                        ctx,
                        StreamChunkIr::ToolCallDelta(ToolCallDeltaIr {
                            choice_index,
                            tool_index: resolved_index,
                            id: Some(prev_id.clone()),
                            call_type: None,
                            name: None,
                            arguments_fragment: Some(tail_args.clone()),
                        }),
                    );
                    let mut flush_delta = Map::new();
                    flush_delta.insert(
                        "tool_calls".to_string(),
                        json!([{
                            "index": resolved_index,
                            "id": prev_id,
                            "function": {
                                "arguments": tail_args,
                            }
                        }]),
                    );
                    pre_rotation_deltas.push(flush_delta);
                }
                slot.first_name = None;
                slot.saw_distinct_name = false;
            }
        }
        slot.id = Some(new_id.clone());
        state.id_to_index.insert(new_id.clone(), resolved_index);
    }

    let call_type = tc_obj
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_string);
    let (emitted_name, emitted_args) = tc_obj
        .get_mut("function")
        .and_then(Value::as_object_mut)
        .map_or((None, None), |func_obj| {
            normalize_tool_function_fields(func_obj, slot, completion_chars, redactions_count)
        });

    run_outbound_hooks(
        ctx,
        StreamChunkIr::ToolCallDelta(ToolCallDeltaIr {
            choice_index,
            tool_index: resolved_index,
            id: incoming_id,
            call_type,
            name: emitted_name,
            arguments_fragment: emitted_args,
        }),
    );
}

fn normalize_tool_function_fields(
    func_obj: &mut Map<String, Value>,
    slot: &mut ToolSlotState,
    completion_chars: &mut usize,
    redactions_count: &mut u64,
) -> (Option<String>, Option<String>) {
    let mut emitted_name = None;
    let mut emitted_args = None;

    if let Some(raw_name) = func_obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        if raw_name.is_empty() {
            func_obj.remove("name");
        } else if let Some(ref first) = slot.first_name {
            if *first == raw_name && !slot.saw_distinct_name {
                func_obj.remove("name");
            } else {
                slot.saw_distinct_name = true;
                *completion_chars = completion_chars.saturating_add(raw_name.chars().count());
                emitted_name = Some(raw_name);
            }
        } else {
            slot.first_name = Some(raw_name.clone());
            *completion_chars = completion_chars.saturating_add(raw_name.chars().count());
            emitted_name = Some(raw_name);
        }
    }

    if let Some(raw_args) = func_obj
        .get("arguments")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        let before_count = slot.args_scrubber.redactions_count();
        let scrubbed_args = slot.args_scrubber.push_str(&raw_args);
        *redactions_count =
            redactions_count.saturating_add(slot.args_scrubber.redactions_count() - before_count);
        if scrubbed_args.is_empty() {
            func_obj.remove("arguments");
        } else {
            *completion_chars = completion_chars.saturating_add(scrubbed_args.chars().count());
            emitted_args = Some(scrubbed_args.clone());
            func_obj.insert("arguments".to_string(), Value::String(scrubbed_args));
        }
    }

    (emitted_name, emitted_args)
}

fn run_outbound_hooks(ctx: &SseProxyContext, mut chunk: StreamChunkIr) {
    if ctx.outbound_hooks.is_empty() {
        return;
    }
    let hook_ctx = MiddlewareContext {
        workflow_run_id: ctx.workflow_run_id.clone(),
        workflow_scene: ctx.workflow_scene,
        project_classification: ctx.project_classification,
        active_tier: ctx.active_tier,
        track_id: Some(ctx.track_id.clone()),
    };
    for hook in &ctx.outbound_hooks {
        let _ = hook.on_chunk(&hook_ctx, &mut chunk);
    }
}

fn build_flush_chunk(
    last_template: Option<&Map<String, Value>>,
    model_label: &str,
    choice_index: usize,
    delta: Map<String, Value>,
) -> Value {
    let mut root = last_template.cloned().unwrap_or_else(|| {
        let mut m = Map::new();
        m.insert("object".to_string(), json!("chat.completion.chunk"));
        m.insert("model".to_string(), json!(model_label));
        m
    });
    root.insert(
        "choices".to_string(),
        json!([{
            "index": choice_index,
            "delta": Value::Object(delta),
            "finish_reason": Value::Null,
        }]),
    );
    Value::Object(root)
}

fn flush_choice_buffers(
    state: &mut ChoiceStreamState,
    redactor: &SecretRedactor,
    redactions_count: &mut u64,
    completion_chars: &mut usize,
) -> Option<Map<String, Value>> {
    let mut delta = Map::new();

    let (think_r, think_c) = state.think_state.flush();
    if !think_r.is_empty() {
        let before = state.reasoning_scrubber.redactions_count();
        let part = state.reasoning_scrubber.push_str(&think_r);
        *redactions_count =
            redactions_count.saturating_add(state.reasoning_scrubber.redactions_count() - before);
        if !part.is_empty() {
            *completion_chars = completion_chars.saturating_add(part.chars().count());
            delta.insert("reasoning_content".to_string(), Value::String(part));
        }
    }
    if !think_c.is_empty() {
        let before = state.content_scrubber.redactions_count();
        let part = state.content_scrubber.push_str(&think_c);
        *redactions_count =
            redactions_count.saturating_add(state.content_scrubber.redactions_count() - before);
        if !part.is_empty() {
            *completion_chars = completion_chars.saturating_add(part.chars().count());
            delta.insert("content".to_string(), Value::String(part));
        }
    }

    let content_scrubber =
        std::mem::replace(&mut state.content_scrubber, redactor.new_stream_scrubber());
    let before_c = content_scrubber.redactions_count();
    let (tail_c, total_c) = content_scrubber.finish();
    *redactions_count = redactions_count.saturating_add(total_c.saturating_sub(before_c));
    if !tail_c.is_empty() {
        *completion_chars = completion_chars.saturating_add(tail_c.chars().count());
        let existing = delta
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        delta.insert(
            "content".to_string(),
            Value::String(format!("{existing}{tail_c}")),
        );
    }

    let reasoning_scrubber = std::mem::replace(
        &mut state.reasoning_scrubber,
        redactor.new_stream_scrubber(),
    );
    let before_r = reasoning_scrubber.redactions_count();
    let (tail_r, total_r) = reasoning_scrubber.finish();
    *redactions_count = redactions_count.saturating_add(total_r.saturating_sub(before_r));
    if !tail_r.is_empty() {
        *completion_chars = completion_chars.saturating_add(tail_r.chars().count());
        let existing = delta
            .get("reasoning_content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        delta.insert(
            "reasoning_content".to_string(),
            Value::String(format!("{existing}{tail_r}")),
        );
    }

    let mut flushed_tools = Vec::new();
    for (&tool_idx, slot) in &mut state.tool_slots {
        let scrubber = std::mem::replace(&mut slot.args_scrubber, redactor.new_stream_scrubber());
        let before_t = scrubber.redactions_count();
        let (tail_args, total_t) = scrubber.finish();
        *redactions_count = redactions_count.saturating_add(total_t.saturating_sub(before_t));
        if !tail_args.is_empty() {
            *completion_chars = completion_chars.saturating_add(tail_args.chars().count());
            flushed_tools.push(json!({
                "index": tool_idx,
                "function": {
                    "arguments": tail_args,
                }
            }));
        }
    }
    if !flushed_tools.is_empty() {
        delta.insert("tool_calls".to_string(), Value::Array(flushed_tools));
    }

    if delta.is_empty() {
        None
    } else {
        Some(delta)
    }
}

pub(crate) fn unix_epoch_ms_i64() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatwg_sse_splitter_handles_bom_split_crlf_unicode_separators_and_1mib_cap() {
        let mut splitter = SseLineSplitter::new(MAX_SSE_FRAME_BYTES);
        // Split UTF-8 BOM across chunks + \r\n split across chunks + U+2028 inside JSON
        let c1 = b"\xEF\xBB";
        let c2 = b"\xBFdata: {\"text\":\"a\xE2\x80\xA8b\"}\r";
        let c3 = b"\n\rdata: [DONE]\n\n";

        assert_eq!(splitter.push_bytes(c1).expect("c1"), Vec::<String>::new());
        let l2 = splitter.push_bytes(c2).expect("c2");
        assert_eq!(l2, vec!["data: {\"text\":\"a\u{2028}b\"}"]);
        let l3 = splitter.push_bytes(c3).expect("c3");
        assert_eq!(l3, vec!["", "data: [DONE]", ""]);

        // 1 MiB cap enforcement
        let mut capped = SseLineSplitter::new(64);
        let err = capped
            .push_bytes(&[b'x'; 65])
            .expect_err("exceeds 64 bytes");
        assert_eq!(err, SseSplitError::FrameSizeLimitExceeded);
    }

    #[test]
    fn streaming_think_state_machine_handles_split_tags_and_eof_flush() {
        let mut sm = ThinkState::default();
        let (r1, c1) = sm.push("<thi");
        assert_eq!((r1.as_str(), c1.as_str()), ("", ""));
        let (r2, c2) = sm.push("nk>step 1");
        assert_eq!((r2.as_str(), c2.as_str()), ("step 1", ""));
        let (r3, c3) = sm.push("</thi");
        assert_eq!((r3.as_str(), c3.as_str()), ("", ""));
        let (r4, c4) = sm.push("nk>answer");
        assert_eq!((r4.as_str(), c4.as_str()), ("", "answer"));
        let (r5, c5) = sm.flush();
        assert_eq!((r5.as_str(), c5.as_str()), ("", ""));

        // Partial `<t` at EOF without closing tag flushes losslessly
        let mut eof_sm = ThinkState::default();
        let (er1, ec1) = eof_sm.push("<t");
        assert_eq!((er1.as_str(), ec1.as_str()), ("", ""));
        let (er2, ec2) = eof_sm.flush();
        assert_eq!((er2.as_str(), ec2.as_str()), ("", "<t"));
    }
}
