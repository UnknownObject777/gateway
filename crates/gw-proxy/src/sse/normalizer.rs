use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use gw_compiler::{TargetShell, ToolLoweringError, VirtualToolKind};
use gw_core::{
    calculate_cost_and_savings, ActiveTier, MiddlewareContext, OutboundStreamHook,
    ProjectClassification, ResolvedModelPricing, RouteTrustLevel, StreamChunkIr, TelemetryEvent,
    TelemetrySink, TrackHealthRegistry, UsageIr, WorkflowScene,
};
use gw_vault::{SecretRedactor, StreamingRedactor};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use super::splitter::{SseLineSplitter, SseSplitError, MAX_SSE_FRAME_BYTES};
use super::think::ThinkState;
use super::tool_calls::ToolCallTracker;
use crate::nim::{
    estimate_tokens_from_chars, normalize_finish_reason, parse_usage_value, FinishReasonOutcome,
};

struct ChoiceStreamState {
    think_state: ThinkState,
    saw_explicit_reasoning: bool,
    content_scrubber: StreamingRedactor,
    reasoning_scrubber: StreamingRedactor,
    tool_calls: ToolCallTracker,
    saw_finish: bool,
}

impl ChoiceStreamState {
    fn new(
        redactor: &SecretRedactor,
        target_shell: TargetShell,
        bind_addr: &str,
        exposed_virtual_tools: BTreeSet<VirtualToolKind>,
    ) -> Self {
        Self {
            think_state: ThinkState::default(),
            saw_explicit_reasoning: false,
            content_scrubber: redactor.new_stream_scrubber(),
            reasoning_scrubber: redactor.new_stream_scrubber(),
            tool_calls: ToolCallTracker::new(target_shell, bind_addr, exposed_virtual_tools),
            saw_finish: false,
        }
    }
}

/// Runtime parameters passed into the SSE stream normalizer task.
pub(crate) struct SseProxyContext {
    pub track_id: String,
    pub model_label: String,
    pub bind_addr: String,
    pub target_shell: TargetShell,
    pub exposed_virtual_tools: BTreeSet<VirtualToolKind>,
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

            let redactor = Arc::clone(&self.ctx.redactor);
            let target_shell = self.ctx.target_shell;
            let bind_addr = self.ctx.bind_addr.clone();
            let exposed = self.ctx.exposed_virtual_tools.clone();
            let state = self.choices.entry(choice_index).or_insert_with(|| {
                ChoiceStreamState::new(&redactor, target_shell, &bind_addr, exposed)
            });

            if let Some(delta_obj) = choice_obj.get_mut("delta").and_then(Value::as_object_mut) {
                match normalize_choice_delta(
                    &self.ctx,
                    &mut self.completion_chars,
                    &mut self.redactions_count,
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
                if let Some(err) = self.apply_choice_finish_reason(
                    choice_index,
                    choice_obj,
                    &raw_fr,
                    &mut pre_finish_chunks,
                ) {
                    stream_error = Some(err);
                    break;
                }
            }
        }

        (pre_finish_chunks, stream_error)
    }

    fn apply_choice_finish_reason(
        &mut self,
        choice_index: usize,
        choice_obj: &mut Map<String, Value>,
        raw_fr: &str,
        pre_finish_chunks: &mut Vec<Value>,
    ) -> Option<(&'static str, String)> {
        let redactor = Arc::clone(&self.ctx.redactor);
        let target_shell = self.ctx.target_shell;
        let bind_addr = self.ctx.bind_addr.clone();
        let exposed = self.ctx.exposed_virtual_tools.clone();
        let state = self.choices.entry(choice_index).or_insert_with(|| {
            ChoiceStreamState::new(&redactor, target_shell, &bind_addr, exposed)
        });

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
            FinishReasonOutcome::Abort => Some((
                "upstream_stream_abort",
                format!("upstream stream aborted with finish_reason={raw_fr}"),
            )),
            FinishReasonOutcome::Normalized(mut norm_fr) => {
                if state.tool_calls.saw_tool_calls() && norm_fr == "stop" {
                    norm_fr = "tool_calls";
                }
                match flush_choice_buffers(
                    &self.ctx,
                    state,
                    &mut self.redactions_count,
                    &mut self.completion_chars,
                    true,
                ) {
                    Ok(Some(flush_delta)) => {
                        pre_finish_chunks.push(build_flush_chunk(
                            self.last_template.as_ref(),
                            &self.ctx.model_label,
                            choice_index,
                            flush_delta,
                        ));
                    }
                    Ok(None) => {}
                    Err(err) => {
                        return Some(("tool_lowering_validation_failed", err.to_string()));
                    }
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
                    state,
                    &mut self.redactions_count,
                    &mut self.completion_chars,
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
        self.record_telemetry(200, None);
        self.send_done_marker().await;
    }

    async fn emit_stream_error(&mut self, status_code: u16, code: &str, message: &str) {
        let _ = self.flush_all_choices(false).await;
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
) -> Result<Vec<Map<String, Value>>, ToolLoweringError> {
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

    // 4. Incremental delta.tool_calls repair + stateful virtual Tool Lowering
    if let Some(Value::Array(tool_calls)) = delta.get_mut("tool_calls") {
        let pre_rotation = state.tool_calls.normalize_delta_tool_calls(
            ctx,
            completion_chars,
            redactions_count,
            choice_index,
            tool_calls,
        )?;
        if tool_calls.is_empty() {
            delta.remove("tool_calls");
        }
        return Ok(pre_rotation);
    }
    Ok(Vec::new())
}

fn is_empty_withheld_frame(frame: &Value) -> bool {
    if frame.get("usage").is_some_and(|v| !v.is_null()) {
        return false;
    }
    let Some(choices) = frame.get("choices").and_then(Value::as_array) else {
        return false;
    };
    !choices.is_empty()
        && choices.iter().all(|c| {
            let empty_delta = c
                .get("delta")
                .and_then(Value::as_object)
                .is_some_and(Map::is_empty);
            let no_finish = c.get("finish_reason").is_none_or(Value::is_null);
            empty_delta && no_finish
        })
}

pub(super) fn run_outbound_hooks(ctx: &SseProxyContext, mut chunk: StreamChunkIr) {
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
    ctx: &SseProxyContext,
    state: &mut ChoiceStreamState,
    redactions_count: &mut u64,
    completion_chars: &mut usize,
    allow_virtual_flush: bool,
) -> Result<Option<Map<String, Value>>, ToolLoweringError> {
    let redactor = &ctx.redactor;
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

    let flushed_tools = state.tool_calls.flush_tails(
        ctx,
        redactions_count,
        completion_chars,
        allow_virtual_flush,
    )?;
    if !flushed_tools.is_empty() {
        delta.insert("tool_calls".to_string(), Value::Array(flushed_tools));
    }

    if delta.is_empty() {
        Ok(None)
    } else {
        Ok(Some(delta))
    }
}

pub(crate) fn unix_epoch_ms_i64() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
