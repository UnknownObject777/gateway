use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use gw_compiler::{lower_virtual_tool_call_json, CompileInput, TargetShell, VirtualToolKind};
use gw_core::{
    calculate_cost_and_savings, ActiveTier, ChatRequestIr, HarnessPolicy, MiddlewareContext,
    ModelAliasConfig, ResolvedModelPricing, TelemetryEvent, TrackConfig, UsageIr, WorkflowScene,
};
use gw_guards::fold_oversized_tool_messages;
use gw_workflow::{
    extract_model_family, select_heterogeneous_candidate, AskChoice, BlockCardInput,
    CardLeaseContext, HeterogeneousCandidate, KanbanStore, LeaseError,
};
use serde_json::{json, Map, Value};

use crate::error::ApiError;
use crate::headers::{build_gateway_response_headers, InboundWorkflowHeaders};
use crate::nim::{
    count_prompt_chars, estimate_tokens_from_chars, into_chat_request_ir,
    is_stream_options_rejection, normalize_non_streaming_response, normalize_upstream_payload,
    validate_inbound_chat_request,
};
use crate::sse::{spawn_sse_normalizer, unix_epoch_ms_i64, SseProxyContext};
use crate::ProxyState;

pub(crate) async fn chat_completions_handler(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body_bytes: axum::body::Bytes,
) -> Response {
    match handle_chat_completions(&state, &headers, &body_bytes).await {
        Ok(resp) => resp,
        Err(api_err) => api_err.into_scrubbed_response(&state.redactor, state.telemetry.as_ref()),
    }
}

#[allow(clippy::too_many_lines)]
async fn handle_chat_completions(
    state: &ProxyState,
    headers: &HeaderMap,
    body_bytes: &[u8],
) -> Result<Response, ApiError> {
    let started_at = Instant::now();

    // Step 1: Parse InboundWorkflowHeaders + validate X-Card-Lease (fail closed 503/401/403)
    let inbound = InboundWorkflowHeaders::parse(headers)?;
    if inbound.worktree_id.is_some() || inbound.local_diagnostics.is_some() {
        tracing::debug!(
            workflow_run_id = ?inbound.workflow_run_id,
            worktree_id = ?inbound.worktree_id,
            local_diagnostics = ?inbound.local_diagnostics,
            "captured workflow diagnostic context"
        );
    }

    let lease_ctx = validate_inbound_card_lease(state, &inbound).await?;
    let effective_scene = match &lease_ctx {
        Some(lease) if !inbound.scene_explicit => lease.effective_scene,
        _ => inbound.workflow_scene,
    };
    let effective_classification = match &lease_ctx {
        Some(lease) if !inbound.classification_explicit => lease.classification,
        _ => inbound.project_classification,
    };
    let effective_run_id = inbound
        .workflow_run_id
        .clone()
        .or_else(|| lease_ctx.as_ref().map(|l| l.card_id.clone()));

    let mut body_map: Map<String, Value> = serde_json::from_slice(body_bytes).map_err(|err| {
        ApiError::bad_request("invalid_json", format!("invalid JSON request body: {err}"))
    })?;

    let (inbound_model, stream) = validate_inbound_chat_request(&body_map)?;
    run_inbound_hooks(
        state,
        &mut body_map,
        effective_scene,
        effective_classification,
        effective_run_id.as_deref(),
    )?;

    let mut ir = into_chat_request_ir(&body_map);
    ir.workflow_scene = Some(effective_scene);
    ir.project_classification = Some(effective_classification);
    ir.workflow_run_id.clone_from(&effective_run_id);

    // Step 2: Run Tool Output Folding on inbound role == "tool" messages
    let folded_log_hints =
        run_tool_output_folding(state, &mut ir, effective_run_id.as_deref()).await?;

    // Step 3: Run ThrashingTracker evaluation (Stages 1/2/3)
    let verdict = state
        .thrashing_tracker
        .evaluate(effective_run_id.as_deref(), &ir.messages);

    if verdict.suspend_thrashing {
        return handle_stage3_suspend_thrashing(
            state,
            lease_ctx.as_ref(),
            effective_run_id.as_deref(),
            effective_scene,
            effective_classification,
            &inbound_model,
            stream,
            verdict.halt_message.as_deref(),
            verdict.auto_block_reason.as_deref(),
            started_at,
        )
        .await;
    }

    let spot_escalate_single_turn = verdict.spot_escalate_single_turn;
    let mut spot_escalation_reminders = Vec::new();
    if let Some(reminder) = verdict.system_reminder {
        spot_escalation_reminders.push(reminder);
    }

    // Step 4: Resolve effective target model/track (Spot Escalation -> Review heterogeneous -> Sluice -> Health)
    let origin_family = resolve_origin_family(state, &inbound, lease_ctx.as_ref());
    let targets = resolve_target_candidates(
        state,
        &inbound_model,
        effective_scene,
        effective_classification,
        origin_family.as_deref(),
        spot_escalate_single_turn,
    )?;

    if spot_escalate_single_turn {
        state
            .thrashing_tracker
            .consume_spot_escalation(effective_run_id.as_deref());
    }

    let mut last_failover_err: Option<ApiError> = None;

    for target in targets {
        // Step 5: Run Capability-Adaptive Compiler per attempt target & recompute prompt_chars
        let (attempt_body, prompt_chars, target_shell, exposed_virtual_tools) =
            compile_attempt_body(
                state,
                &ir,
                &body_map,
                target.effective_tier,
                effective_scene,
                inbound.target_shell.as_deref(),
                &folded_log_hints,
                &spot_escalation_reminders,
            )?;

        let gw_headers = build_gateway_response_headers(
            effective_scene.harness_policy(),
            target.effective_tier,
            target.track.trust_level,
            effective_scene,
        );

        let ctx = AttemptContext {
            state,
            track: target.track,
            effective_tier: target.effective_tier,
            target_shell,
            exposed_virtual_tools,
            effective_scene,
            effective_classification,
            effective_run_id: effective_run_id.clone(),
            model_label: target.model_label,
            upstream_model: target.upstream_model,
            gw_headers,
            started_at,
        };

        match execute_track_attempt(&ctx, &attempt_body, stream, prompt_chars).await {
            TrackAttempt::Response(resp) => return Ok(resp),
            TrackAttempt::Fatal(api_err) => return Err(api_err),
            TrackAttempt::SkipUnconfigured => {}
            TrackAttempt::Failover(api_err) => {
                last_failover_err = Some(api_err);
            }
        }
    }

    if let Some(err) = last_failover_err {
        record_failed_telemetry(
            state,
            effective_run_id.as_deref(),
            effective_scene,
            effective_classification,
            &inbound_model,
            err.status.as_u16(),
            err.code,
            started_at,
        );
        return Err(err);
    }

    Err(ApiError::service_unavailable(
        "no_configured_tracks",
        "no compute tracks had resolvable credentials",
    ))
}

type CompiledAttemptBody = (
    Map<String, Value>,
    usize,
    TargetShell,
    BTreeSet<VirtualToolKind>,
);

#[allow(clippy::too_many_arguments)]
fn compile_attempt_body(
    state: &ProxyState,
    base_ir: &ChatRequestIr,
    base_body: &Map<String, Value>,
    tier: ActiveTier,
    scene: WorkflowScene,
    target_shell_hint: Option<&str>,
    folded_log_hints: &[String],
    spot_escalation_reminders: &[String],
) -> Result<CompiledAttemptBody, ApiError> {
    let mut attempt_ir = base_ir.clone();
    let redact_fn = |input: &str| state.redactor.redact(input);
    let compile_input = CompileInput::new(tier, scene)
        .with_target_shell_hint(target_shell_hint)
        .with_bind_addr(&state.bind_addr)
        .with_skills_dirs(&state.config.skills_dirs)
        .with_folded_log_hints(folded_log_hints)
        .with_spot_escalation_reminders(spot_escalation_reminders)
        .with_redactor(&redact_fn);

    let compiled = state
        .compiler
        .compile(&mut attempt_ir, &compile_input)
        .map_err(|err| ApiError::bad_request("compiler_rejected", err.to_string()))?;

    let mut attempt_body = base_body.clone();
    apply_ir_updates_back(&mut attempt_body, &attempt_ir);
    let prompt_chars = count_prompt_chars(&attempt_body);
    let exposed_virtual_tools: BTreeSet<VirtualToolKind> =
        compiled.exposed_virtual_tools.into_iter().collect();

    Ok((
        attempt_body,
        prompt_chars,
        compiled.target_shell,
        exposed_virtual_tools,
    ))
}

async fn validate_inbound_card_lease(
    state: &ProxyState,
    inbound: &InboundWorkflowHeaders,
) -> Result<Option<CardLeaseContext>, ApiError> {
    let Some(ref raw_lease) = inbound.card_lease else {
        return Ok(None);
    };

    let Some(store) = state.kanban.clone() else {
        return Err(ApiError::service_unavailable(
            "card_lease_store_unavailable",
            "X-Card-Lease cannot be validated because Thin Kanban store is not attached",
        ));
    };

    let token = raw_lease.clone();
    let lease_res = tokio::task::spawn_blocking(move || {
        store.validate_lease(&token, KanbanStore::current_time_ms())
    })
    .await
    .map_err(|err| ApiError::internal(format!("card lease validation task failed: {err}")))?;

    let lease = lease_res.map_err(|err| match err {
        LeaseError::Invalid => ApiError::unauthorized("card_lease_invalid", err.to_string()),
        LeaseError::Revoked => ApiError::forbidden("card_lease_revoked", err.to_string()),
        LeaseError::Expired => ApiError::forbidden("card_lease_expired", err.to_string()),
        LeaseError::CardMismatch { .. } => {
            ApiError::forbidden("card_lease_mismatch", err.to_string())
        }
        LeaseError::Storage(msg) => ApiError::internal(msg),
    })?;

    if inbound.scene_explicit && inbound.workflow_scene != lease.effective_scene {
        return Err(ApiError::forbidden(
            "card_lease_scene_mismatch",
            format!(
                "X-Workflow-Scene `{}` does not match leased card scene `{}`",
                inbound.workflow_scene.as_header_value(),
                lease.effective_scene.as_header_value()
            ),
        ));
    }

    if inbound.classification_explicit && inbound.project_classification < lease.classification {
        return Err(ApiError::forbidden(
            "card_lease_classification_mismatch",
            format!(
                "X-Project-Classification `{}` is below leased card classification `{}`",
                inbound.project_classification.as_header_value(),
                lease.classification.as_header_value()
            ),
        ));
    }

    Ok(Some(lease))
}

async fn run_tool_output_folding(
    state: &ProxyState,
    ir: &mut ChatRequestIr,
    workflow_run_id: Option<&str>,
) -> Result<Vec<String>, ApiError> {
    let Some(archive) = state.log_archive.clone() else {
        return Ok(Vec::new());
    };
    if !ir.messages.iter().any(|m| m.role == "tool") {
        return Ok(Vec::new());
    }

    let mut messages = std::mem::take(&mut ir.messages);
    let run_id = workflow_run_id.map(str::to_string);
    let redactor = Arc::clone(&state.redactor);

    let (returned_messages, folding_stats) = tokio::task::spawn_blocking(move || {
        let res =
            fold_oversized_tool_messages(&mut messages, run_id.as_deref(), &archive, &redactor);
        res.map(|s| (messages, s))
    })
    .await
    .map_err(|err| ApiError::internal(format!("tool output folding task failed: {err}")))?
    .map_err(|err| ApiError::internal(format!("tool output folding failed: {err}")))?;

    ir.messages = returned_messages;

    if folding_stats.messages_folded == 0 {
        return Ok(Vec::new());
    }
    Ok(vec![format!(
        "Folded {} oversized tool output(s) into archived blob(s): {}. Use inspect_archived_log or GET /api/blobs/<blob_id> for paged inspection.",
        folding_stats.messages_folded,
        folding_stats.blob_ids.join(", ")
    )])
}

async fn auto_block_thrashing_card(
    state: &ProxyState,
    lease_ctx: Option<&CardLeaseContext>,
    auto_block_reason: Option<&str>,
) {
    if let (Some(store), Some(lease)) = (state.kanban.clone(), lease_ctx) {
        let card_id = lease.card_id.clone();
        let reason_text = auto_block_reason
            .unwrap_or("Trajectory thrashing suspended after repeated similar tool failures")
            .to_string();
        let _ = tokio::task::spawn_blocking(move || {
            store.block_card(
                BlockCardInput {
                    card_id,
                    question: reason_text.clone(),
                    choices: vec![
                        AskChoice {
                            id: "reset_and_retry".to_string(),
                            label: "Reset thrashing state and retry".to_string(),
                            description: None,
                        },
                        AskChoice {
                            id: "abort_card".to_string(),
                            label: "Keep blocked for manual inspection".to_string(),
                            description: None,
                        },
                    ],
                    allow_freeform: true,
                    reason: Some(reason_text),
                    lease_token: None,
                    operator_override: true,
                },
                KanbanStore::current_time_ms(),
            )
        })
        .await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_stage3_suspend_thrashing(
    state: &ProxyState,
    lease_ctx: Option<&CardLeaseContext>,
    effective_run_id: Option<&str>,
    effective_scene: WorkflowScene,
    effective_classification: gw_core::ProjectClassification,
    inbound_model: &str,
    stream: bool,
    halt_message: Option<&str>,
    auto_block_reason: Option<&str>,
    started_at: Instant,
) -> Result<Response, ApiError> {
    auto_block_thrashing_card(state, lease_ctx, auto_block_reason).await;

    let raw_halt = halt_message.unwrap_or(
        "[Spot Escalation Stage 3] Execution suspended (`X-Harness-Policy: suspend_thrashing`).",
    );
    let (scrubbed_halt, redactions) = state.redactor.redact_and_count(raw_halt);

    let default_track = state.config.tracks.first();
    let active_tier = state
        .config
        .model_aliases
        .get(inbound_model)
        .and_then(|a| a.tier)
        .or_else(|| default_track.map(|t| t.tier))
        .unwrap_or(ActiveTier::FlagshipMinimal);
    let trust_level =
        default_track.map_or(gw_core::RouteTrustLevel::Verified3rd, |t| t.trust_level);

    if let Some(ref sink) = state.telemetry {
        let latency_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: effective_run_id.map(str::to_string),
            workflow_scene: effective_scene,
            project_classification: effective_classification,
            track_id: default_track.map_or_else(|| "gateway_guard".to_string(), |t| t.id.clone()),
            route_trust_level: trust_level,
            active_tier,
            model: inbound_model.to_string(),
            status_code: 200,
            prompt_tokens: 0,
            completion_tokens: estimate_tokens_from_chars(scrubbed_halt.chars().count()),
            cached_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: true,
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            redactions_count: redactions,
            latency_ms,
            error_code: Some("suspend_thrashing".to_string()),
        });
    }

    let gw_headers = build_gateway_response_headers(
        HarnessPolicy::SuspendThrashing,
        active_tier,
        trust_level,
        effective_scene,
    );

    if stream {
        let chunk = json!({
            "id": "chatcmpl-gateway-suspend",
            "object": "chat.completion.chunk",
            "model": inbound_model,
            "choices": [{
                "index": 0,
                "delta": {
                    "role": "assistant",
                    "content": scrubbed_halt,
                },
                "finish_reason": "stop",
            }],
        });
        let sse_body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        let mut resp = Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from(sse_body))
            .map_err(|err| ApiError::internal(err.to_string()))?;
        for (name, val) in &gw_headers {
            resp.headers_mut().insert(name, val.clone());
        }
        return Ok(resp);
    }

    let completion_tokens = estimate_tokens_from_chars(scrubbed_halt.chars().count());
    let payload = json!({
        "id": "chatcmpl-gateway-suspend",
        "object": "chat.completion",
        "model": inbound_model,
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": scrubbed_halt,
            },
            "finish_reason": "stop",
        }],
        "usage": {
            "prompt_tokens": 0,
            "completion_tokens": completion_tokens,
            "total_tokens": completion_tokens,
        }
    });
    let mut resp = (StatusCode::OK, axum::Json(payload)).into_response();
    for (name, val) in &gw_headers {
        resp.headers_mut().insert(name, val.clone());
    }
    Ok(resp)
}

fn run_inbound_hooks(
    state: &ProxyState,
    body_map: &mut Map<String, Value>,
    effective_scene: WorkflowScene,
    effective_classification: gw_core::ProjectClassification,
    effective_run_id: Option<&str>,
) -> Result<(), ApiError> {
    if state.inbound_hooks.is_empty() {
        return Ok(());
    }
    let mut ir = into_chat_request_ir(body_map);
    ir.workflow_scene = Some(effective_scene);
    ir.project_classification = Some(effective_classification);
    ir.workflow_run_id = effective_run_id.map(str::to_string);

    let hook_ctx = MiddlewareContext {
        workflow_run_id: ir.workflow_run_id.clone(),
        workflow_scene: effective_scene,
        project_classification: effective_classification,
        active_tier: state
            .config
            .tracks
            .first()
            .map_or(ActiveTier::FlagshipMinimal, |t| t.tier),
        track_id: None,
    };
    for hook in &state.inbound_hooks {
        hook.on_inbound(&hook_ctx, &mut ir)
            .map_err(|err| ApiError::bad_request("middleware_rejected", err.to_string()))?;
    }
    apply_ir_updates_back(body_map, &ir);
    Ok(())
}

struct ResolvedTarget<'a> {
    track: &'a TrackConfig,
    model_label: String,
    upstream_model: String,
    effective_tier: ActiveTier,
    family: String,
}

fn resolve_origin_family(
    state: &ProxyState,
    inbound: &InboundWorkflowHeaders,
    lease_ctx: Option<&CardLeaseContext>,
) -> Option<String> {
    inbound
        .origin_model
        .as_deref()
        .map(|raw| resolve_model_family_from_input(state, raw))
        .or_else(|| {
            lease_ctx
                .and_then(|l| l.origin_model_family.as_deref())
                .map(|raw| resolve_model_family_from_input(state, raw))
        })
}

fn resolve_model_family_from_input(state: &ProxyState, raw: &str) -> String {
    if let Some(alias) = state.config.model_aliases.get(raw.trim()) {
        return alias_model_family(alias);
    }
    extract_model_family(raw)
}

fn alias_model_family(alias: &ModelAliasConfig) -> String {
    alias
        .model_family
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || extract_model_family(&alias.upstream_model),
            str::to_ascii_lowercase,
        )
}

fn resolve_target_candidates<'a>(
    state: &'a ProxyState,
    inbound_model: &str,
    effective_scene: WorkflowScene,
    effective_classification: gw_core::ProjectClassification,
    origin_family: Option<&str>,
    spot_escalate_single_turn: bool,
) -> Result<Vec<ResolvedTarget<'a>>, ApiError> {
    let alias_match = state.config.model_aliases.get(inbound_model);
    let available_tracks =
        select_eligible_tracks(state, effective_classification, inbound_model, alias_match)?;

    let mut primary_candidates: Vec<ResolvedTarget<'a>> = available_tracks
        .iter()
        .map(|track| {
            let use_alias = alias_match.filter(|a| a.track == track.id);
            let upstream_model = resolve_upstream_model(inbound_model, use_alias, track);
            let effective_tier = if spot_escalate_single_turn {
                ActiveTier::FlagshipMinimal
            } else {
                use_alias.and_then(|a| a.tier).unwrap_or(track.tier)
            };
            let family =
                use_alias.map_or_else(|| extract_model_family(&upstream_model), alias_model_family);
            ResolvedTarget {
                track,
                model_label: inbound_model.to_string(),
                upstream_model,
                effective_tier,
                family,
            }
        })
        .collect();

    if spot_escalate_single_turn {
        if let Some(flagship_target) =
            pick_spot_escalation_target(state, &available_tracks, origin_family)
        {
            primary_candidates.retain(|c| {
                !(c.track.id == flagship_target.track.id
                    && c.upstream_model == flagship_target.upstream_model)
            });
            primary_candidates.insert(0, flagship_target);
        }
    }

    if effective_scene == WorkflowScene::Review {
        if let Some(origin_fam) = origin_family {
            let primary_is_heterogeneous = primary_candidates
                .first()
                .is_some_and(|c| !c.family.is_empty() && c.family != origin_fam);

            if !primary_is_heterogeneous {
                let hetero = pick_heterogeneous_review_target(
                    state,
                    &available_tracks,
                    inbound_model,
                    origin_fam,
                    spot_escalate_single_turn,
                )?;
                let mut filtered_fallbacks: Vec<ResolvedTarget<'a>> = primary_candidates
                    .into_iter()
                    .filter(|c| {
                        c.family != origin_fam
                            && !(c.track.id == hetero.track.id
                                && c.upstream_model == hetero.upstream_model)
                    })
                    .collect();
                let mut out = Vec::with_capacity(1 + filtered_fallbacks.len());
                out.push(hetero);
                out.append(&mut filtered_fallbacks);
                return Ok(out);
            }

            primary_candidates.retain(|c| !c.family.is_empty() && c.family != origin_fam);
            if primary_candidates.is_empty() {
                return Err(ApiError::conflict(
                    "heterogeneous_review_unavailable",
                    format!(
                        "heterogeneous_review_unavailable: no healthy candidate differs from origin family '{origin_fam}'"
                    ),
                ));
            }
        }
    }

    Ok(primary_candidates)
}

fn pick_spot_escalation_target<'a>(
    state: &'a ProxyState,
    available_tracks: &[&'a TrackConfig],
    origin_family: Option<&str>,
) -> Option<ResolvedTarget<'a>> {
    let mut best: Option<(u32, u8, String, ResolvedTarget<'a>)> = None;

    for (alias_name, alias) in &state.config.model_aliases {
        let Some(track) = available_tracks
            .iter()
            .copied()
            .find(|t| t.id == alias.track)
        else {
            continue;
        };
        let alias_tier = alias.tier.unwrap_or(track.tier);
        if alias_tier != ActiveTier::FlagshipMinimal {
            continue;
        }
        let family = alias_model_family(alias);
        if origin_family.is_some_and(|orig| family == orig) {
            continue;
        }
        let prefer_rank = u8::from(alias_name != "flagship-default");
        let candidate = ResolvedTarget {
            track,
            model_label: alias_name.clone(),
            upstream_model: alias.upstream_model.clone(),
            effective_tier: ActiveTier::FlagshipMinimal,
            family,
        };
        let should_replace = match &best {
            None => true,
            Some((best_prio, best_rank, best_name, _)) => {
                (track.priority, prefer_rank, alias_name) < (*best_prio, *best_rank, best_name)
            }
        };
        if should_replace {
            best = Some((track.priority, prefer_rank, alias_name.clone(), candidate));
        }
    }

    best.map(|(_, _, _, target)| target)
}

fn pick_heterogeneous_review_target<'a>(
    state: &'a ProxyState,
    available_tracks: &[&'a TrackConfig],
    inbound_model: &str,
    origin_family: &str,
    force_flagship: bool,
) -> Result<ResolvedTarget<'a>, ApiError> {
    struct CandidateRow<'a> {
        hc: HeterogeneousCandidate,
        track: &'a TrackConfig,
        model_label: String,
        effective_tier: ActiveTier,
        rank_review_alias: u8,
        rank_flagship: u8,
    }

    let mut rows: Vec<CandidateRow<'a>> = Vec::new();
    for (alias_name, alias) in &state.config.model_aliases {
        let Some(track) = available_tracks
            .iter()
            .copied()
            .find(|t| t.id == alias.track)
        else {
            continue;
        };
        let tier = if force_flagship {
            ActiveTier::FlagshipMinimal
        } else {
            alias.tier.unwrap_or(track.tier)
        };
        let family = alias_model_family(alias);
        rows.push(CandidateRow {
            hc: HeterogeneousCandidate {
                model_id: alias.upstream_model.clone(),
                family,
                track_id: track.id.clone(),
                priority: track.priority,
            },
            track,
            model_label: alias_name.clone(),
            effective_tier: tier,
            rank_review_alias: u8::from(alias_name != "review-default"),
            rank_flagship: u8::from(
                alias.tier.unwrap_or(track.tier) != ActiveTier::FlagshipMinimal,
            ),
        });
    }

    if !state.config.model_aliases.contains_key(inbound_model) {
        for &track in available_tracks {
            let upstream = resolve_upstream_model(inbound_model, None, track);
            let family = extract_model_family(&upstream);
            let tier = if force_flagship {
                ActiveTier::FlagshipMinimal
            } else {
                track.tier
            };
            rows.push(CandidateRow {
                hc: HeterogeneousCandidate {
                    model_id: upstream,
                    family,
                    track_id: track.id.clone(),
                    priority: track.priority,
                },
                track,
                model_label: inbound_model.to_string(),
                effective_tier: tier,
                rank_review_alias: 2,
                rank_flagship: u8::from(track.tier != ActiveTier::FlagshipMinimal),
            });
        }
    }

    rows.sort_by(|a, b| {
        (
            a.hc.priority,
            a.rank_review_alias,
            a.rank_flagship,
            &a.model_label,
        )
            .cmp(&(
                b.hc.priority,
                b.rank_review_alias,
                b.rank_flagship,
                &b.model_label,
            ))
    });

    let hc_list: Vec<HeterogeneousCandidate> = rows.iter().map(|r| r.hc.clone()).collect();
    let selected = select_heterogeneous_candidate(origin_family, &hc_list)
        .map_err(|err| ApiError::conflict("heterogeneous_review_unavailable", err.to_string()))?;

    let matched = rows
        .into_iter()
        .find(|r| r.hc.track_id == selected.track_id && r.hc.model_id == selected.model_id)
        .ok_or_else(|| {
            ApiError::conflict(
                "heterogeneous_review_unavailable",
                format!(
                    "heterogeneous_review_unavailable: no healthy candidate differs from origin family '{origin_family}'"
                ),
            )
        })?;

    Ok(ResolvedTarget {
        track: matched.track,
        model_label: matched.model_label,
        upstream_model: matched.hc.model_id,
        effective_tier: matched.effective_tier,
        family: matched.hc.family,
    })
}

fn select_eligible_tracks<'a>(
    state: &'a ProxyState,
    project_classification: gw_core::ProjectClassification,
    inbound_model: &str,
    alias_match: Option<&ModelAliasConfig>,
) -> Result<Vec<&'a TrackConfig>, ApiError> {
    if state.config.tracks.is_empty() {
        return Err(ApiError::service_unavailable(
            "no_tracks_configured",
            "no compute tracks configured",
        ));
    }

    let ordered_tracks = select_ordered_tracks(
        &state.config.tracks,
        inbound_model,
        alias_match.map(|a| a.track.as_str()),
    );

    if let Some(alias) = alias_match {
        if let Some(pinned) = ordered_tracks.iter().find(|t| t.id == alias.track) {
            if !pinned.trust_level.allows(project_classification) {
                return Err(ApiError::forbidden(
                    "classification_sluice_blocked",
                    format!(
                        "classification `{}` cannot route to track `{}` (trust_level `{}`)",
                        project_classification.as_header_value(),
                        pinned.id,
                        pinned.trust_level.as_header_value()
                    ),
                ));
            }
        }
    }

    let sluice_allowed: Vec<&TrackConfig> = ordered_tracks
        .into_iter()
        .filter(|track| track.trust_level.allows(project_classification))
        .collect();

    if sluice_allowed.is_empty() {
        return Err(ApiError::forbidden(
            "classification_sluice_blocked",
            format!(
                "all configured compute tracks are blocked by Classification Sluice for `{}`",
                project_classification.as_header_value()
            ),
        ));
    }

    let available_tracks: Vec<&TrackConfig> = sluice_allowed
        .into_iter()
        .filter(|track| state.health_registry.is_available(&track.id))
        .collect();

    if available_tracks.is_empty() {
        return Err(ApiError::service_unavailable(
            "no_available_tracks",
            "all classification-eligible compute tracks are currently unconfigured or circuit-open",
        ));
    }

    Ok(available_tracks)
}

struct AttemptContext<'a> {
    state: &'a ProxyState,
    track: &'a TrackConfig,
    effective_tier: ActiveTier,
    target_shell: TargetShell,
    exposed_virtual_tools: BTreeSet<VirtualToolKind>,
    effective_scene: WorkflowScene,
    effective_classification: gw_core::ProjectClassification,
    effective_run_id: Option<String>,
    model_label: String,
    upstream_model: String,
    gw_headers: HeaderMap,
    started_at: Instant,
}

enum TrackAttempt {
    Response(Response),
    Fatal(ApiError),
    SkipUnconfigured,
    Failover(ApiError),
}

async fn execute_track_attempt(
    ctx: &AttemptContext<'_>,
    body_map: &Map<String, Value>,
    stream: bool,
    prompt_chars: usize,
) -> TrackAttempt {
    let Ok(api_key) = ctx.state.broker.resolve(&ctx.track.api_key_ref) else {
        tracing::warn!(
            track_id = %ctx.track.id,
            api_key_ref = %ctx.track.api_key_ref,
            "credential resolution failed for compute track; marking unconfigured"
        );
        ctx.state
            .health_registry
            .set_configured(&ctx.track.id, false);
        return TrackAttempt::SkipUnconfigured;
    };

    let resolved_pricing = ctx.state.pricing_catalog.resolve(
        &ctx.model_label,
        Some(&ctx.track.provider),
        &ctx.state.config.model_aliases,
        &ctx.state.config.models,
    );
    let baseline_pricing = resolve_baseline_pricing(ctx.state, ctx.track, &ctx.model_label);

    let mut normalized = normalize_upstream_payload(
        body_map,
        &ctx.track.provider,
        &ctx.upstream_model,
        stream,
        ctx.track.stream_options_mode,
        resolved_pricing.supports_logprobs,
    );

    let upstream_url = format!(
        "{}/chat/completions",
        ctx.track.base_url.trim_end_matches('/')
    );

    let upstream_resp = match send_with_stream_options_retry(
        ctx,
        &upstream_url,
        &api_key,
        &mut normalized.payload,
        stream && normalized.can_strip_retry_stream_options,
    )
    .await
    {
        Ok(resp) => resp,
        Err(attempt) => return attempt,
    };

    let status = upstream_resp.status();
    if status.is_success() {
        if stream {
            return build_sse_response(
                ctx,
                prompt_chars,
                resolved_pricing,
                baseline_pricing,
                upstream_resp,
            );
        }

        return match handle_non_streaming_success(
            ctx,
            prompt_chars,
            &resolved_pricing,
            baseline_pricing.as_ref(),
            upstream_resp,
        )
        .await
        {
            Ok(resp) => TrackAttempt::Response(resp),
            Err(err) => TrackAttempt::Fatal(err),
        };
    }

    classify_upstream_error(ctx, status, upstream_resp).await
}

async fn send_with_stream_options_retry(
    ctx: &AttemptContext<'_>,
    upstream_url: &str,
    api_key: &str,
    payload: &mut Map<String, Value>,
    allow_strip_retry: bool,
) -> Result<reqwest::Response, TrackAttempt> {
    let mut response_res =
        send_upstream_request(&ctx.state.http_client, upstream_url, api_key, payload).await;

    if allow_strip_retry {
        if let Ok(resp) = response_res {
            let status = resp.status();
            if status == StatusCode::BAD_REQUEST || status == StatusCode::UNPROCESSABLE_ENTITY {
                let err_text = resp.text().await.unwrap_or_default();
                if is_stream_options_rejection(status, &err_text) {
                    payload.remove("stream_options");
                    response_res = send_upstream_request(
                        &ctx.state.http_client,
                        upstream_url,
                        api_key,
                        payload,
                    )
                    .await;
                } else {
                    return Err(TrackAttempt::Response(build_scrubbed_upstream_error(
                        ctx, status, &err_text,
                    )));
                }
            } else {
                response_res = Ok(resp);
            }
        }
    }

    response_res.map_err(|err| {
        let msg = format!(
            "upstream transport error on track `{}`: {err}",
            ctx.track.id
        );
        tracing::warn!(track_id = %ctx.track.id, error = %ctx.state.redactor.redact(&msg));
        ctx.state
            .health_registry
            .record_failure(&ctx.track.id, None);
        TrackAttempt::Failover(
            ApiError::bad_gateway("upstream_transport_error", msg)
                .with_headers(ctx.gw_headers.clone()),
        )
    })
}

fn build_sse_response(
    ctx: &AttemptContext<'_>,
    prompt_chars: usize,
    resolved_pricing: ResolvedModelPricing,
    baseline_pricing: Option<ResolvedModelPricing>,
    upstream_resp: reqwest::Response,
) -> TrackAttempt {
    let sse_stream = spawn_sse_normalizer(
        upstream_resp,
        SseProxyContext {
            track_id: ctx.track.id.clone(),
            model_label: ctx.model_label.clone(),
            bind_addr: ctx.state.bind_addr.clone(),
            target_shell: ctx.target_shell,
            exposed_virtual_tools: ctx.exposed_virtual_tools.clone(),
            active_tier: ctx.effective_tier,
            route_trust_level: ctx.track.trust_level,
            workflow_run_id: ctx.effective_run_id.clone(),
            workflow_scene: ctx.effective_scene,
            project_classification: ctx.effective_classification,
            prompt_chars,
            resolved_pricing,
            baseline_pricing,
            redactor: Arc::clone(&ctx.state.redactor),
            health_registry: Arc::clone(&ctx.state.health_registry),
            telemetry: ctx.state.telemetry.clone(),
            outbound_hooks: ctx.state.outbound_hooks.clone(),
            started_at: ctx.started_at,
        },
    );

    match Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(sse_stream))
    {
        Ok(mut resp) => {
            for (name, val) in &ctx.gw_headers {
                resp.headers_mut().insert(name, val.clone());
            }
            TrackAttempt::Response(resp)
        }
        Err(err) => TrackAttempt::Fatal(ApiError::internal(err.to_string())),
    }
}

async fn classify_upstream_error(
    ctx: &AttemptContext<'_>,
    status: StatusCode,
    upstream_resp: reqwest::Response,
) -> TrackAttempt {
    let err_body = upstream_resp.text().await.unwrap_or_default();
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        ctx.state
            .health_registry
            .record_failure(&ctx.track.id, Some(status.as_u16()));
        return TrackAttempt::Failover(ApiError {
            status,
            code: if status == StatusCode::TOO_MANY_REQUESTS {
                "upstream_rate_limited"
            } else {
                "upstream_server_error"
            },
            error_type: "upstream_error",
            message: if err_body.trim().is_empty() {
                format!(
                    "upstream track `{}` returned HTTP {}",
                    ctx.track.id,
                    status.as_u16()
                )
            } else {
                err_body
            },
            headers: ctx.gw_headers.clone(),
        });
    }

    TrackAttempt::Response(build_scrubbed_upstream_error(ctx, status, &err_body))
}

async fn send_upstream_request(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    payload: &Map<String, Value>,
) -> Result<reqwest::Response, reqwest::Error> {
    client
        .post(url)
        .bearer_auth(api_key)
        .json(payload)
        .send()
        .await
}

async fn handle_non_streaming_success(
    ctx: &AttemptContext<'_>,
    prompt_chars: usize,
    resolved_pricing: &ResolvedModelPricing,
    baseline_pricing: Option<&ResolvedModelPricing>,
    upstream_resp: reqwest::Response,
) -> Result<Response, ApiError> {
    let raw_bytes = upstream_resp.bytes().await.map_err(|err| {
        ctx.state
            .health_registry
            .record_failure(&ctx.track.id, Some(502));
        ApiError::bad_gateway(
            "upstream_read_error",
            format!("failed reading upstream response: {err}"),
        )
    })?;

    let raw_text = String::from_utf8_lossy(&raw_bytes);
    let (normalized_text, usage, redactions_count) =
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw_text) {
            let (mut norm_val, mut usage) = normalize_non_streaming_response(parsed, prompt_chars);
            let lowered_any = lower_non_streaming_virtual_tool_calls(
                &mut norm_val,
                ctx.target_shell,
                &ctx.state.bind_addr,
                &ctx.exposed_virtual_tools,
            )
            .map_err(|err| {
                ctx.state
                    .health_registry
                    .record_failure(&ctx.track.id, Some(502));
                err.with_headers(ctx.gw_headers.clone())
            })?;
            if lowered_any && usage.estimated {
                usage = recompute_estimated_usage(&norm_val, prompt_chars);
            }
            let serialized = serde_json::to_string(&norm_val)
                .map_err(|err| ApiError::internal(err.to_string()))?;
            let (scrubbed, count) = ctx.state.redactor.redact_and_count(&serialized);
            (scrubbed, usage, count)
        } else {
            let (scrubbed, count) = ctx.state.redactor.redact_and_count(&raw_text);
            let usage = UsageIr {
                prompt_tokens: estimate_tokens_from_chars(prompt_chars),
                completion_tokens: 0,
                cached_tokens: 0,
                reasoning_tokens: 0,
                estimated: true,
            };
            (scrubbed, usage, count)
        };

    ctx.state.health_registry.record_success(&ctx.track.id);

    let cost = calculate_cost_and_savings(resolved_pricing, &usage, baseline_pricing);
    if let Some(ref sink) = ctx.state.telemetry {
        let latency_ms = u64::try_from(ctx.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: ctx.effective_run_id.clone(),
            workflow_scene: ctx.effective_scene,
            project_classification: ctx.effective_classification,
            track_id: ctx.track.id.clone(),
            route_trust_level: ctx.track.trust_level,
            active_tier: ctx.effective_tier,
            model: ctx.model_label.clone(),
            status_code: 200,
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            cached_tokens: usage.cached_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            usage_estimated: usage.estimated,
            estimated_cost_usd: cost.estimated_cost_usd,
            estimated_savings_usd: cost.estimated_savings_usd,
            redactions_count,
            latency_ms,
            error_code: None,
        });
    }

    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )
        .body(Body::from(normalized_text))
        .map_err(|err| ApiError::internal(err.to_string()))?;
    for (name, val) in &ctx.gw_headers {
        response.headers_mut().insert(name, val.clone());
    }
    Ok(response)
}

fn lower_non_streaming_virtual_tool_calls(
    value: &mut Value,
    target_shell: TargetShell,
    bind_addr: &str,
    exposed_virtual_tools: &BTreeSet<VirtualToolKind>,
) -> Result<bool, ApiError> {
    if exposed_virtual_tools.is_empty() {
        return Ok(false);
    }
    let Some(choices) = value.get_mut("choices").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    let mut lowered_any = false;
    for choice in choices {
        let Some(choice_obj) = choice.as_object_mut() else {
            continue;
        };
        let mut choice_had_lowered = false;
        if let Some(tool_calls) = choice_obj
            .get_mut("message")
            .and_then(|m| m.get_mut("tool_calls"))
            .and_then(Value::as_array_mut)
        {
            for tc in tool_calls {
                let Some(func_obj) = tc.get_mut("function").and_then(Value::as_object_mut) else {
                    continue;
                };
                let Some(name) = func_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                else {
                    continue;
                };
                let Some(kind) = VirtualToolKind::from_tool_name(&name) else {
                    continue;
                };
                if !exposed_virtual_tools.contains(&kind) {
                    continue;
                }
                let args_str = func_obj
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let lowered =
                    lower_virtual_tool_call_json(&name, args_str, target_shell, bind_addr)
                        .map_err(|err| {
                            ApiError::bad_gateway(
                                "tool_lowering_validation_failed",
                                format!("virtual tool `{name}` lowering failed: {err}"),
                            )
                        })?;
                func_obj.insert(
                    "name".to_string(),
                    Value::String(lowered.target_tool_name.to_string()),
                );
                func_obj.insert(
                    "arguments".to_string(),
                    Value::String(lowered.arguments_json),
                );
                choice_had_lowered = true;
                lowered_any = true;
            }
        }
        if choice_had_lowered {
            choice_obj.insert(
                "finish_reason".to_string(),
                Value::String("tool_calls".to_string()),
            );
        }
    }
    Ok(lowered_any)
}

fn recompute_estimated_usage(value: &Value, prompt_chars: usize) -> UsageIr {
    let mut completion_chars = 0usize;
    if let Some(choices) = value.get("choices").and_then(Value::as_array) {
        for choice in choices {
            if let Some(msg) = choice.get("message") {
                if let Some(c) = msg.get("content").and_then(Value::as_str) {
                    completion_chars = completion_chars.saturating_add(c.chars().count());
                }
                if let Some(r) = msg.get("reasoning_content").and_then(Value::as_str) {
                    completion_chars = completion_chars.saturating_add(r.chars().count());
                }
                if let Some(tcs) = msg.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcs {
                        if let Some(func) = tc.get("function") {
                            if let Some(n) = func.get("name").and_then(Value::as_str) {
                                completion_chars =
                                    completion_chars.saturating_add(n.chars().count());
                            }
                            if let Some(a) = func.get("arguments").and_then(Value::as_str) {
                                completion_chars =
                                    completion_chars.saturating_add(a.chars().count());
                            }
                        }
                    }
                }
            }
        }
    }
    UsageIr {
        prompt_tokens: estimate_tokens_from_chars(prompt_chars),
        completion_tokens: estimate_tokens_from_chars(completion_chars),
        cached_tokens: 0,
        reasoning_tokens: 0,
        estimated: true,
    }
}

fn build_scrubbed_upstream_error(
    ctx: &AttemptContext<'_>,
    status: StatusCode,
    err_body: &str,
) -> Response {
    let (scrubbed_body, redactions) = ctx.state.redactor.redact_and_count(err_body);
    if let Some(ref sink) = ctx.state.telemetry {
        let latency_ms = u64::try_from(ctx.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: ctx.effective_run_id.clone(),
            workflow_scene: ctx.effective_scene,
            project_classification: ctx.effective_classification,
            track_id: ctx.track.id.clone(),
            route_trust_level: ctx.track.trust_level,
            active_tier: ctx.effective_tier,
            model: ctx.model_label.clone(),
            status_code: status.as_u16(),
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: false,
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            redactions_count: redactions,
            latency_ms,
            error_code: Some(format!("upstream_http_{}", status.as_u16())),
        });
    }

    if let Ok(parsed) = serde_json::from_str::<Value>(&scrubbed_body) {
        let mut resp = (status, axum::Json(parsed)).into_response();
        for (name, val) in &ctx.gw_headers {
            resp.headers_mut().insert(name, val.clone());
        }
        return resp;
    }

    let message = if scrubbed_body.trim().is_empty() {
        format!("upstream returned HTTP {}", status.as_u16())
    } else {
        scrubbed_body
    };
    let body = json!({
        "error": {
            "message": message,
            "type": "upstream_error",
            "param": Value::Null,
            "code": "upstream_client_error",
        }
    });
    let mut resp = (status, axum::Json(body)).into_response();
    for (name, val) in &ctx.gw_headers {
        resp.headers_mut().insert(name, val.clone());
    }
    resp
}

#[allow(clippy::too_many_arguments)]
fn record_failed_telemetry(
    state: &ProxyState,
    workflow_run_id: Option<&str>,
    workflow_scene: WorkflowScene,
    project_classification: gw_core::ProjectClassification,
    inbound_model: &str,
    status_code: u16,
    error_code: &str,
    started_at: Instant,
) {
    if let Some(ref sink) = state.telemetry {
        let latency_ms = u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        let fallback_track = state.config.tracks.first();
        sink.record_non_blocking(TelemetryEvent {
            created_at_ms: unix_epoch_ms_i64(),
            workflow_run_id: workflow_run_id.map(str::to_string),
            workflow_scene,
            project_classification,
            track_id: fallback_track.map_or_else(|| "none".to_string(), |t| t.id.clone()),
            route_trust_level: fallback_track
                .map_or(gw_core::RouteTrustLevel::Verified3rd, |t| t.trust_level),
            active_tier: fallback_track.map_or(ActiveTier::FlagshipMinimal, |t| t.tier),
            model: inbound_model.to_string(),
            status_code,
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_tokens: 0,
            reasoning_tokens: 0,
            usage_estimated: false,
            estimated_cost_usd: 0.0,
            estimated_savings_usd: 0.0,
            redactions_count: 0,
            latency_ms,
            error_code: Some(error_code.to_string()),
        });
    }
}

fn select_ordered_tracks<'a>(
    tracks: &'a [TrackConfig],
    inbound_model: &str,
    alias_track_id: Option<&str>,
) -> Vec<&'a TrackConfig> {
    let mut primary_id = alias_track_id.map(str::to_string);
    if primary_id.is_none() {
        if let Some((prefix, _)) = inbound_model.split_once('/') {
            if let Some(found) = tracks
                .iter()
                .find(|t| t.id == prefix || t.provider == prefix)
            {
                primary_id = Some(found.id.clone());
            }
        }
    }

    let mut ordered: Vec<&TrackConfig> = tracks.iter().collect();
    ordered.sort_by(|a, b| {
        let a_primary = primary_id.as_deref() == Some(a.id.as_str());
        let b_primary = primary_id.as_deref() == Some(b.id.as_str());
        b_primary
            .cmp(&a_primary)
            .then_with(|| a.priority.cmp(&b.priority))
            .then_with(|| a.id.cmp(&b.id))
    });
    ordered
}

fn resolve_upstream_model(
    inbound_model: &str,
    alias_match: Option<&ModelAliasConfig>,
    track: &TrackConfig,
) -> String {
    if let Some(alias) = alias_match {
        return alias.upstream_model.clone();
    }
    let track_prefix = format!("{}/", track.id);
    if let Some(rest) = inbound_model.strip_prefix(&track_prefix) {
        return rest.to_string();
    }
    let provider_prefix = format!("{}/", track.provider);
    if let Some(rest) = inbound_model.strip_prefix(&provider_prefix) {
        return rest.to_string();
    }
    inbound_model.to_string()
}

fn resolve_baseline_pricing(
    state: &ProxyState,
    track: &TrackConfig,
    inbound_model: &str,
) -> Option<ResolvedModelPricing> {
    let baseline_id = track.baseline_track.as_deref()?;
    let baseline_track = state.config.tracks.iter().find(|t| t.id == baseline_id)?;
    Some(state.pricing_catalog.resolve(
        inbound_model,
        Some(&baseline_track.provider),
        &state.config.model_aliases,
        &state.config.models,
    ))
}

fn apply_ir_updates_back(body: &mut Map<String, Value>, ir: &ChatRequestIr) {
    body.insert("model".to_string(), Value::String(ir.model.clone()));
    if let Ok(msgs) = serde_json::to_value(&ir.messages) {
        body.insert("messages".to_string(), msgs);
    }
    body.insert("stream".to_string(), Value::Bool(ir.stream));
    match ir.tools {
        Some(ref tools) if !tools.is_empty() => {
            body.insert("tools".to_string(), Value::Array(tools.clone()));
            if let Some(ref tc) = ir.tool_choice {
                let sanitized_tc = sanitize_tool_choice_for_tools(tc, tools);
                body.insert("tool_choice".to_string(), sanitized_tc);
            } else {
                body.remove("tool_choice");
            }
        }
        Some(_) | None => {
            body.remove("tools");
            body.remove("functions");
            body.remove("tool_choice");
        }
    }
    if let Some(mt) = ir.max_tokens {
        body.insert("max_tokens".to_string(), Value::Number(mt.into()));
    }
    if let Some(mct) = ir.max_completion_tokens {
        body.insert(
            "max_completion_tokens".to_string(),
            Value::Number(mct.into()),
        );
    }
}

fn sanitize_tool_choice_for_tools(tool_choice: &Value, tools: &[Value]) -> Value {
    if let Some(forced_name) = tool_choice
        .get("function")
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
    {
        let exists = tools.iter().any(|t| {
            t.get("function")
                .and_then(|f| f.get("name"))
                .and_then(Value::as_str)
                .or_else(|| t.get("name").and_then(Value::as_str))
                == Some(forced_name)
        });
        if !exists {
            return Value::String("auto".to_string());
        }
    }
    tool_choice.clone()
}
