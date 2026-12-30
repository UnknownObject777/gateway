use gw_core::{
    ModelAliasConfig, ProjectClassification, TrackConfig, TrackHealthRegistry, WorkflowScene,
};
use gw_enterprise::{
    resolve_sub_role, AccessDecision, AccessRequest, EgressMode, EgressModeInput, EnterpriseError,
    Principal,
};

use crate::error::ApiError;
use crate::ProxyState;

#[derive(Debug, Clone)]
pub(super) struct GovernanceRouteContext {
    pub(super) sub_role: String,
    pub(super) casbin_enabled: bool,
    pub(super) casbin_verdict: &'static str,
    pub(super) pseudonymization_active: bool,
    pub(super) egress_mode: EgressMode,
}

pub(super) fn resolve_governance_route_context(
    state: &ProxyState,
    verified_principal: Option<&Principal>,
) -> Result<GovernanceRouteContext, ApiError> {
    let ent_cfg = &state.config.enterprise;
    let pseudonymizer_opt = state
        .enterprise
        .pseudonymizer
        .as_ref()
        .filter(|_| ent_cfg.enabled && ent_cfg.pseudonymization.enabled);
    let pattern_count = pseudonymizer_opt.map_or(0, |p| p.pattern_count());
    let pseudonymization_active = pattern_count > 0;
    let egress_mode = EgressMode::resolve(EgressModeInput {
        enterprise_enabled: ent_cfg.enabled,
        pseudonymization_enabled: ent_cfg.pseudonymization.enabled,
        pattern_count,
        outbound_pass_executed: pseudonymizer_opt.is_some(),
    });

    if !(ent_cfg.enabled && ent_cfg.casbin.enabled) {
        let sub_role = verified_principal
            .map_or_else(|| ent_cfg.casbin.default_role.clone(), |p| p.role.clone());
        return Ok(GovernanceRouteContext {
            sub_role,
            casbin_enabled: false,
            casbin_verdict: "bypass",
            pseudonymization_active,
            egress_mode,
        });
    }

    let sub_role = resolve_sub_role(
        ent_cfg.oidc.enabled,
        verified_principal.map(|p| p.role.as_str()),
        &ent_cfg.casbin.default_role,
    )
    .map_err(|err| match err {
        EnterpriseError::Unauthorized(msg) => ApiError::unauthorized("oidc_unauthorized", msg),
        other => ApiError::service_unavailable("governance_config_error", other.to_string()),
    })?;

    Ok(GovernanceRouteContext {
        sub_role,
        casbin_enabled: true,
        casbin_verdict: "allow",
        pseudonymization_active,
        egress_mode,
    })
}

pub(super) fn effective_track_order_key(
    registry: &TrackHealthRegistry,
    track: &TrackConfig,
) -> (bool, u32) {
    registry
        .get(&track.id)
        .map_or((false, track.priority), |h| {
            (h.demoted, h.priority_override.unwrap_or(track.priority))
        })
}

pub(super) fn select_eligible_tracks<'a>(
    state: &'a ProxyState,
    effective_scene: WorkflowScene,
    project_classification: ProjectClassification,
    inbound_model: &str,
    alias_match: Option<&ModelAliasConfig>,
    gov: &GovernanceRouteContext,
) -> Result<Vec<&'a TrackConfig>, ApiError> {
    if state.config.tracks.is_empty() {
        return Err(ApiError::service_unavailable(
            "no_tracks_configured",
            "no compute tracks configured",
        ));
    }

    let ordered_tracks = select_ordered_tracks(
        &state.config.tracks,
        &state.health_registry,
        inbound_model,
        alias_match.map(|a| a.track.as_str()),
    );

    let policy_allowed: Vec<&TrackConfig> = if gov.casbin_enabled && gov.pseudonymization_active {
        filter_tracks_by_casbin(
            state,
            &ordered_tracks,
            alias_match,
            gov,
            project_classification,
            effective_scene,
        )?
    } else {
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

        if gov.casbin_enabled {
            filter_tracks_by_casbin(
                state,
                &sluice_allowed,
                alias_match,
                gov,
                project_classification,
                effective_scene,
            )?
        } else {
            sluice_allowed
        }
    };

    let available_tracks: Vec<&TrackConfig> = policy_allowed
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

fn filter_tracks_by_casbin<'a>(
    state: &ProxyState,
    candidates: &[&'a TrackConfig],
    alias_match: Option<&ModelAliasConfig>,
    gov: &GovernanceRouteContext,
    classification: ProjectClassification,
    scene: WorkflowScene,
) -> Result<Vec<&'a TrackConfig>, ApiError> {
    let governor = state.enterprise.casbin.as_ref().ok_or_else(|| {
        ApiError::service_unavailable(
            "casbin_governor_unavailable",
            "enterprise.casbin.enabled is true without a CasbinGovernor attached",
        )
    })?;

    if let Some(alias) = alias_match {
        if let Some(pinned) = candidates.iter().find(|t| t.id == alias.track) {
            let decision = governor
                .authorize(&AccessRequest {
                    sub_role: gov.sub_role.clone(),
                    proj_class: classification,
                    workflow_scene: scene,
                    target_trust: pinned.trust_level,
                    egress_mode: gov.egress_mode,
                })
                .map_err(|err| ApiError::internal(err.to_string()))?;
            if decision == AccessDecision::Deny {
                return Err(ApiError::forbidden(
                    "casbin_policy_denied",
                    format!(
                        "Casbin 5-tuple denied role `{}` on track `{}` ({}, {}, {})",
                        gov.sub_role,
                        pinned.id,
                        classification.as_header_value(),
                        scene.as_header_value(),
                        gov.egress_mode.as_str()
                    ),
                ));
            }
        }
    }

    let mut allowed = Vec::with_capacity(candidates.len());
    for &track in candidates {
        let decision = governor
            .authorize(&AccessRequest {
                sub_role: gov.sub_role.clone(),
                proj_class: classification,
                workflow_scene: scene,
                target_trust: track.trust_level,
                egress_mode: gov.egress_mode,
            })
            .map_err(|err| ApiError::internal(err.to_string()))?;
        if decision == AccessDecision::Allow {
            allowed.push(track);
        }
    }

    if allowed.is_empty() {
        return Err(ApiError::forbidden(
            "casbin_policy_denied",
            format!(
                "Casbin 5-tuple denied role `{}` across all candidate tracks ({}, {}, {})",
                gov.sub_role,
                classification.as_header_value(),
                scene.as_header_value(),
                gov.egress_mode.as_str()
            ),
        ));
    }

    Ok(allowed)
}

fn select_ordered_tracks<'a>(
    tracks: &'a [TrackConfig],
    health_registry: &TrackHealthRegistry,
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
        let (a_demoted, a_prio) = effective_track_order_key(health_registry, a);
        let (b_demoted, b_prio) = effective_track_order_key(health_registry, b);
        let a_primary = primary_id.as_deref() == Some(a.id.as_str());
        let b_primary = primary_id.as_deref() == Some(b.id.as_str());
        a_demoted
            .cmp(&b_demoted)
            .then_with(|| b_primary.cmp(&a_primary))
            .then_with(|| a_prio.cmp(&b_prio))
            .then_with(|| a.id.cmp(&b.id))
    });
    ordered
}
