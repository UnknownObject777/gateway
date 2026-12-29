use gw_core::{
    ActiveTier, ModelAliasConfig, ProjectClassification, ResolvedModelPricing, TrackConfig,
    WorkflowScene,
};
use gw_workflow::{
    extract_model_family, select_heterogeneous_candidate, CardLeaseContext, HeterogeneousCandidate,
};

pub(super) use super::track_selection::{
    effective_track_order_key, resolve_governance_route_context, select_eligible_tracks,
    GovernanceRouteContext,
};
use crate::error::ApiError;
use crate::headers::InboundWorkflowHeaders;
use crate::ProxyState;

pub(super) struct ResolvedTarget<'a> {
    pub(super) track: &'a TrackConfig,
    pub(super) model_label: String,
    pub(super) upstream_model: String,
    pub(super) effective_tier: ActiveTier,
    pub(super) family: String,
}

pub(super) fn resolve_origin_family(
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

pub(super) fn resolve_target_candidates<'a>(
    state: &'a ProxyState,
    inbound_model: &str,
    effective_scene: WorkflowScene,
    effective_classification: ProjectClassification,
    origin_family: Option<&str>,
    spot_escalate_single_turn: bool,
    gov: &GovernanceRouteContext,
) -> Result<Vec<ResolvedTarget<'a>>, ApiError> {
    let alias_match = state.config.model_aliases.get(inbound_model);
    let available_tracks = select_eligible_tracks(
        state,
        effective_scene,
        effective_classification,
        inbound_model,
        alias_match,
        gov,
    )?;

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
    let mut best: Option<((bool, u32), u8, String, ResolvedTarget<'a>)> = None;

    for (alias_name, alias) in &state.config.model_aliases {
        let Some(track) = available_tracks
            .iter()
            .copied()
            .find(|t| t.id == alias.track)
        else {
            continue;
        };
        if alias.tier.unwrap_or(track.tier) != ActiveTier::FlagshipMinimal {
            continue;
        }
        let family = alias_model_family(alias);
        if origin_family.is_some_and(|orig| family == orig) {
            continue;
        }
        let order_key = effective_track_order_key(&state.health_registry, track);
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
            Some((best_key, best_rank, best_name, _)) => {
                (order_key, prefer_rank, alias_name) < (*best_key, *best_rank, best_name)
            }
        };
        if should_replace {
            best = Some((order_key, prefer_rank, alias_name.clone(), candidate));
        }
    }

    best.map(|(_, _, _, target)| target)
}

#[allow(clippy::too_many_lines)]
fn pick_heterogeneous_review_target<'a>(
    state: &'a ProxyState,
    available_tracks: &[&'a TrackConfig],
    inbound_model: &str,
    origin_family: &str,
    force_flagship: bool,
) -> Result<ResolvedTarget<'a>, ApiError> {
    struct CandidateRow<'a> {
        hc: HeterogeneousCandidate,
        demoted: bool,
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
        let (demoted, eff_prio) = effective_track_order_key(&state.health_registry, track);
        let tier = if force_flagship {
            ActiveTier::FlagshipMinimal
        } else {
            alias.tier.unwrap_or(track.tier)
        };
        rows.push(CandidateRow {
            hc: HeterogeneousCandidate {
                model_id: alias.upstream_model.clone(),
                family: alias_model_family(alias),
                track_id: track.id.clone(),
                priority: eff_prio,
            },
            demoted,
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
            let (demoted, eff_prio) = effective_track_order_key(&state.health_registry, track);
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
                    priority: eff_prio,
                },
                demoted,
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
            a.demoted,
            a.hc.priority,
            a.rank_review_alias,
            a.rank_flagship,
            &a.model_label,
        )
            .cmp(&(
                b.demoted,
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

pub(super) fn resolve_baseline_pricing(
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
