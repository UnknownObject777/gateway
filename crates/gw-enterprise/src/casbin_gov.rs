use std::path::Path;
use std::sync::Arc;

use casbin::{CoreApi, DefaultModel, Enforcer, StringAdapter};
use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use serde::{Deserialize, Serialize};

use crate::error::EnterpriseError;

/// Outbound egress sanitization mode evaluated by [`CasbinGovernor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EgressMode {
    Direct,
    Pseudonymized,
}

/// Named inputs for [`EgressMode::resolve`] (`enterprise-governance-and-dlp.md` §1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EgressModeInput {
    pub enterprise_enabled: bool,
    pub pseudonymization_enabled: bool,
    pub pattern_count: usize,
    pub outbound_pass_executed: bool,
}

impl EgressMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Pseudonymized => "pseudonymized",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, EnterpriseError> {
        match raw.trim() {
            "direct" => Ok(Self::Direct),
            "pseudonymized" => Ok(Self::Pseudonymized),
            other => Err(EnterpriseError::InvalidConfig(format!(
                "unknown egress_mode '{other}'"
            ))),
        }
    }

    /// Resolves deterministic `egress_mode` per `enterprise-governance-and-dlp.md` §1.3:
    /// `"pseudonymized"` iff `enterprise_enabled && pseudonymization_enabled && pattern_count > 0`
    /// and the outbound `ReversiblePseudonymizer` scan has executed on the request (independent
    /// of whether `0` or `>0` tokens matched in that specific prompt).
    #[must_use]
    pub const fn resolve(input: EgressModeInput) -> Self {
        if input.enterprise_enabled
            && input.pseudonymization_enabled
            && input.pattern_count > 0
            && input.outbound_pass_executed
        {
            Self::Pseudonymized
        } else {
            Self::Direct
        }
    }
}

/// 5-tuple request evaluated by [`CasbinGovernor::authorize`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessRequest {
    pub sub_role: String,
    pub proj_class: ProjectClassification,
    pub workflow_scene: WorkflowScene,
    pub target_trust: RouteTrustLevel,
    pub egress_mode: EgressMode,
}

/// Verdict returned by [`CasbinGovernor::authorize`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessDecision {
    Allow,
    Deny,
}

impl AccessDecision {
    #[must_use]
    pub const fn is_allowed(self) -> bool {
        matches!(self, Self::Allow)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }
}

/// Resolves the sole trusted `sub_role` (`Principal.role` when `oidc_enabled == true`, or
/// server-configured `default_role` when `oidc_enabled == false`), ignoring client headers.
pub fn resolve_sub_role(
    oidc_enabled: bool,
    verified_role: Option<&str>,
    default_role: &str,
) -> Result<String, EnterpriseError> {
    if oidc_enabled {
        let role = verified_role.map_or("", str::trim);
        if role.is_empty() {
            return Err(EnterpriseError::Unauthorized(
                "missing verified OIDC principal role".to_string(),
            ));
        }
        Ok(role.to_string())
    } else {
        let role = default_role.trim();
        if role.is_empty() {
            return Err(EnterpriseError::InvalidConfig(
                "casbin.default_role must not be empty when oidc is disabled".to_string(),
            ));
        }
        Ok(role.to_string())
    }
}

/// Embedded `casbin 3.0` 5-tuple Default-Deny egress governor.
///
/// Pure and stateless: safe to invoke per candidate `Compute Track` during route selection
/// without mutating [`crate::QuotaLedger`].
#[derive(Clone)]
pub struct CasbinGovernor {
    enforcer: Arc<Enforcer>,
}

impl std::fmt::Debug for CasbinGovernor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CasbinGovernor").finish_non_exhaustive()
    }
}

impl CasbinGovernor {
    /// Loads a [`CasbinGovernor`] from model `.conf` and policy `.csv` files on disk.
    pub async fn from_files(
        model_path: &Path,
        policy_path: &Path,
    ) -> Result<Self, EnterpriseError> {
        let model_conf = std::fs::read_to_string(model_path).map_err(|err| {
            EnterpriseError::InvalidConfig(format!(
                "failed to read casbin model '{}': {err}",
                model_path.display()
            ))
        })?;
        let policy_csv = std::fs::read_to_string(policy_path).map_err(|err| {
            EnterpriseError::InvalidConfig(format!(
                "failed to read casbin policy '{}': {err}",
                policy_path.display()
            ))
        })?;
        Self::from_model_and_policy_str(&model_conf, &policy_csv).await
    }

    /// Loads a [`CasbinGovernor`] from in-memory model and policy strings (normalizing CRLF).
    pub async fn from_model_and_policy_str(
        model_conf: &str,
        policy_csv: &str,
    ) -> Result<Self, EnterpriseError> {
        let normalized_model = model_conf.replace("\r\n", "\n");
        if normalized_model.trim().is_empty() {
            return Err(EnterpriseError::InvalidConfig(
                "casbin model configuration must not be empty".to_string(),
            ));
        }
        let normalized_policy = policy_csv.replace("\r\n", "\n");
        let model = DefaultModel::from_str(&normalized_model)
            .await
            .map_err(|err| EnterpriseError::Casbin(format!("invalid casbin model: {err}")))?;
        let adapter = StringAdapter::new(normalized_policy);
        let enforcer = Enforcer::new(model, adapter).await.map_err(|err| {
            EnterpriseError::Casbin(format!("casbin enforcer init failed: {err}"))
        })?;
        Ok(Self {
            enforcer: Arc::new(enforcer),
        })
    }

    /// Evaluates `(sub_role, proj_class, workflow_scene, target_trust, egress_mode)` pure-statelessly.
    pub fn authorize(&self, req: &AccessRequest) -> Result<AccessDecision, EnterpriseError> {
        let role = req.sub_role.trim();
        if role.is_empty() {
            return Ok(AccessDecision::Deny);
        }
        let allowed = self
            .enforcer
            .enforce((
                role,
                req.proj_class.as_header_value(),
                req.workflow_scene.as_header_value(),
                req.target_trust.as_header_value(),
                req.egress_mode.as_str(),
            ))
            .map_err(|err| EnterpriseError::Casbin(format!("casbin enforce error: {err}")))?;
        Ok(if allowed {
            AccessDecision::Allow
        } else {
            AccessDecision::Deny
        })
    }

    /// Convenience wrapper over [`Self::authorize`] returning [`EnterpriseError::Forbidden`] on `Deny`.
    pub fn enforce(&self, req: &AccessRequest) -> Result<(), EnterpriseError> {
        match self.authorize(req)? {
            AccessDecision::Allow => Ok(()),
            AccessDecision::Deny => Err(EnterpriseError::Forbidden {
                role: req.sub_role.clone(),
                classification: req.proj_class,
                scene: req.workflow_scene,
                target_trust: req.target_trust,
                egress_mode: req.egress_mode,
            }),
        }
    }
}
