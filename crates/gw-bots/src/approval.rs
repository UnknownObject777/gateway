use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use gw_vault::{SecretRedactor, REDACTION_MARKER};
use rusqlite::{params, Transaction};
use uuid::Uuid;

use crate::error::BotError;
use crate::model::{
    ApprovedPseudonymRule, ApprovedRouteOverride, BotProposal, DiclPromotionPayload,
    PseudonymRulePayload, RoutePolicyPayload,
};
use crate::sinks::{DiclPromotionSink, PseudonymRuleSink, RouteOverrideSink};

/// Validates `<skill_slug>/SKILL.md` per `[C3]` (`scavenger-bots-and-flywheel.md` §3.2).
pub(crate) fn validate_skill_patch_target(raw_target: &str) -> Result<&str, BotError> {
    if raw_target.is_empty()
        || raw_target.contains('\0')
        || raw_target.contains('\\')
        || raw_target.contains(':')
        || raw_target.starts_with('/')
        || raw_target.ends_with('/')
    {
        return Err(BotError::ConfinementViolation(format!(
            "target_path '{raw_target}' contains prohibited path characters"
        )));
    }

    let mut parts = raw_target.split('/');
    let Some(slug) = parts.next() else {
        return Err(BotError::ConfinementViolation(
            "target_path missing skill_slug segment".to_string(),
        ));
    };
    let Some(file_name) = parts.next() else {
        return Err(BotError::ConfinementViolation(format!(
            "target_path '{raw_target}' must be '<skill_slug>/SKILL.md'"
        )));
    };
    if parts.next().is_some() || file_name != "SKILL.md" {
        return Err(BotError::ConfinementViolation(format!(
            "target_path '{raw_target}' must be an exact two-segment '<skill_slug>/SKILL.md'"
        )));
    }

    if !is_valid_skill_slug(slug) {
        return Err(BotError::ConfinementViolation(format!(
            "skill_slug '{slug}' fails ^[A-Za-z0-9][A-Za-z0-9._-]{{0,127}}$ validation"
        )));
    }
    Ok(slug)
}

pub(crate) fn is_valid_skill_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'.' | b'_' | b'-'))
}

#[cfg(windows)]
pub(crate) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
pub(crate) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Reads an existing `<skills_root>/<skill_slug>/SKILL.md` only after enforcing the full
/// anti-symlink / reparse-point confinement checks against `skills_root`.
pub(crate) fn read_confined_existing_skill(skills_root: &Path, skill_slug: &str) -> Option<String> {
    if !is_valid_skill_slug(skill_slug) {
        return None;
    }
    let canon_root = fs::canonicalize(skills_root).ok()?;
    let skill_dir = canon_root.join(skill_slug);
    let dir_meta = fs::symlink_metadata(&skill_dir).ok()?;
    if is_symlink_or_reparse(&dir_meta) || !dir_meta.is_dir() {
        return None;
    }
    let canon_dir = fs::canonicalize(&skill_dir).ok()?;
    if !canon_dir.starts_with(&canon_root) || canon_dir == canon_root {
        return None;
    }

    let skill_file = canon_dir.join("SKILL.md");
    let file_meta = fs::symlink_metadata(&skill_file).ok()?;
    if is_symlink_or_reparse(&file_meta) || !file_meta.is_file() {
        return None;
    }
    let canon_file = fs::canonicalize(&skill_file).ok()?;
    if !canon_file.starts_with(&canon_root) {
        return None;
    }

    fs::read_to_string(&canon_file).ok()
}

/// Applies a `skill_patch` proposal using the 4-step canonical confinement sequence.
pub(crate) fn apply_skill_patch(
    proposal: &BotProposal,
    skills_dirs: &[PathBuf],
    redactor: &SecretRedactor,
) -> Result<(), BotError> {
    let raw_target = proposal.target_path.as_deref().ok_or_else(|| {
        BotError::ConfinementViolation("skill_patch proposal missing target_path".to_string())
    })?;
    let raw_content = proposal.proposed_content.as_deref().ok_or_else(|| {
        BotError::InvalidInput("skill_patch proposal missing proposed_content".to_string())
    })?;

    // Step 1: Two-segment relative path whitelist check
    let skill_slug = validate_skill_patch_target(raw_target)?;

    // Step 2: Canonicalize configured skills_dir root
    let root_dir = skills_dirs.first().ok_or_else(|| {
        BotError::ConfinementViolation(
            "no skills_dir configured for skill_patch confinement".to_string(),
        )
    })?;
    if !root_dir.exists() {
        fs::create_dir_all(root_dir).map_err(|err| {
            BotError::ConfinementViolation(format!(
                "failed to initialize skills_dir '{}': {err}",
                root_dir.display()
            ))
        })?;
    }
    let canon_root = fs::canonicalize(root_dir).map_err(|err| {
        BotError::ConfinementViolation(format!(
            "failed to canonicalize skills_dir '{}': {err}",
            root_dir.display()
        ))
    })?;

    // Step 3: Anti-symlink subdirectory creation & confinement verification
    let canon_dir = ensure_confined_skill_dir(&canon_root, skill_slug)?;

    // Step 4: Target file anti-symlink check & same-directory atomic temp-file rename
    let target_file = canon_dir.join("SKILL.md");
    verify_target_file_confinement(&canon_root, &target_file)?;

    let scrubbed = redactor.redact(raw_content);
    atomic_write_in_dir(&canon_dir, &target_file, scrubbed.as_bytes())
}

fn ensure_confined_skill_dir(canon_root: &Path, skill_slug: &str) -> Result<PathBuf, BotError> {
    let candidate_dir = canon_root.join(skill_slug);
    match fs::symlink_metadata(&candidate_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return Err(BotError::ConfinementViolation(format!(
                    "skill directory '{}' is a symlink or reparse point",
                    candidate_dir.display()
                )));
            }
            if !meta.is_dir() {
                return Err(BotError::ConfinementViolation(format!(
                    "skill path '{}' exists and is not a directory",
                    candidate_dir.display()
                )));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&candidate_dir).map_err(|io_err| {
                BotError::ConfinementViolation(format!(
                    "failed to create skill directory '{}': {io_err}",
                    candidate_dir.display()
                ))
            })?;
        }
        Err(err) => {
            return Err(BotError::ConfinementViolation(format!(
                "failed to inspect skill directory '{}': {err}",
                candidate_dir.display()
            )));
        }
    }

    let canon_dir = fs::canonicalize(&candidate_dir).map_err(|err| {
        BotError::ConfinementViolation(format!(
            "failed to canonicalize skill directory '{}': {err}",
            candidate_dir.display()
        ))
    })?;
    if !canon_dir.starts_with(canon_root) || canon_dir == canon_root {
        return Err(BotError::ConfinementViolation(format!(
            "resolved skill directory '{}' escaped skills_dir root '{}'",
            canon_dir.display(),
            canon_root.display()
        )));
    }
    Ok(canon_dir)
}

fn verify_target_file_confinement(canon_root: &Path, target_file: &Path) -> Result<(), BotError> {
    match fs::symlink_metadata(target_file) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return Err(BotError::ConfinementViolation(format!(
                    "target SKILL.md '{}' is a symlink or reparse point",
                    target_file.display()
                )));
            }
            if !meta.is_file() {
                return Err(BotError::ConfinementViolation(format!(
                    "target SKILL.md '{}' is not a regular file",
                    target_file.display()
                )));
            }
            let canon_file = fs::canonicalize(target_file).map_err(|err| {
                BotError::ConfinementViolation(format!(
                    "failed to canonicalize '{}': {err}",
                    target_file.display()
                ))
            })?;
            if !canon_file.starts_with(canon_root) {
                return Err(BotError::ConfinementViolation(format!(
                    "resolved SKILL.md '{}' escaped skills_dir root '{}'",
                    canon_file.display(),
                    canon_root.display()
                )));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(BotError::ConfinementViolation(format!(
            "failed to inspect '{}': {err}",
            target_file.display()
        ))),
    }
}

fn atomic_write_in_dir(dir: &Path, target_file: &Path, content: &[u8]) -> Result<(), BotError> {
    let tmp_path = dir.join(format!(".SKILL.md.tmp.{}", Uuid::new_v4().simple()));
    let write_res = (|| -> Result<(), std::io::Error> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(content)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(BotError::Storage(format!(
            "failed writing temp skill file '{}': {err}",
            tmp_path.display()
        )));
    }

    if let Err(err) = fs::rename(&tmp_path, target_file) {
        let _ = fs::remove_file(&tmp_path);
        return Err(BotError::Storage(format!(
            "failed atomic rename '{}' -> '{}': {err}",
            tmp_path.display(),
            target_file.display()
        )));
    }
    Ok(())
}

/// Parses and scrubs a `dicl_promotion` payload upfront (inheriting `proposal.classification`)
/// and verifies a [`DiclPromotionSink`] is attached before claiming `status = 'approved'`.
pub(crate) fn prepare_dicl_promotion<'a>(
    proposal: &BotProposal,
    sink: Option<&'a dyn DiclPromotionSink>,
    redactor: &SecretRedactor,
) -> Result<(&'a dyn DiclPromotionSink, DiclPromotionPayload), BotError> {
    let sink = sink.ok_or_else(|| {
        BotError::SinkFailed(
            "no DiclPromotionSink attached for dicl_promotion approval".to_string(),
        )
    })?;
    let raw_json = proposal.proposed_content.as_deref().ok_or_else(|| {
        BotError::InvalidInput("dicl_promotion proposal missing proposed_content".to_string())
    })?;
    let mut payload: DiclPromotionPayload = serde_json::from_str(raw_json)
        .map_err(|err| BotError::Serialization(format!("invalid DiclPromotionPayload: {err}")))?;

    // Classification Sluice invariant: strictly inherit parent proposal classification!
    payload.classification = proposal.classification;
    payload.project_id = redactor.redact(&payload.project_id);
    payload.title = redactor.redact(&payload.title);
    payload.trigger_condition = redactor.redact(&payload.trigger_condition);
    payload.error_pattern = redactor.redact(&payload.error_pattern);
    payload.recommended_fix = redactor.redact(&payload.recommended_fix);
    payload.negative_snippet = redactor.redact(&payload.negative_snippet);
    payload.positive_snippet = redactor.redact(&payload.positive_snippet);
    payload.anchor_paths = payload
        .anchor_paths
        .into_iter()
        .map(|p| redactor.redact(&p))
        .collect();

    Ok((sink, payload))
}

/// Applies a `pseudonym_rule` proposal, enforcing single-line non-control non-secret patterns.
pub(crate) fn apply_pseudonym_rule(
    tx: &Transaction<'_>,
    proposal: &BotProposal,
    sink: Option<&dyn PseudonymRuleSink>,
    redactor: &SecretRedactor,
    now_ms: i64,
) -> Result<(), BotError> {
    let raw_json = proposal.proposed_content.as_deref().ok_or_else(|| {
        BotError::InvalidInput("pseudonym_rule proposal missing proposed_content".to_string())
    })?;
    let payload: PseudonymRulePayload = serde_json::from_str(raw_json)
        .map_err(|err| BotError::Serialization(format!("invalid PseudonymRulePayload: {err}")))?;

    let pattern = payload.pattern;
    if pattern.trim().is_empty()
        || pattern.bytes().any(|b| b <= 0x1F || b == 0x7F)
        || pattern.contains(REDACTION_MARKER)
        || redactor.redact(&pattern) != pattern
    {
        return Err(BotError::InvalidInput(
            "pseudonym_rule pattern must be non-empty, single-line, free of control chars, and not a managed secret".to_string(),
        ));
    }

    let rule = ApprovedPseudonymRule {
        id: format!("prule_{}", Uuid::new_v4().simple()),
        proposal_id: proposal.id.clone(),
        rule_kind: payload.rule_kind,
        pattern,
        classification: proposal.classification,
        approved_at_ms: now_ms,
    };

    tx.execute(
        "INSERT INTO approved_pseudonym_rules (
            id, proposal_id, rule_kind, pattern, classification, approved_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            rule.id,
            rule.proposal_id,
            rule.rule_kind.as_str(),
            rule.pattern,
            rule.classification.as_header_value(),
            rule.approved_at_ms,
        ],
    )
    .map_err(|err| {
        BotError::Storage(format!("failed inserting approved_pseudonym_rules: {err}"))
    })?;

    if let Some(sink) = sink {
        sink.on_pseudonym_rule_approved(&rule)?;
    }
    Ok(())
}

/// Applies a `route_policy` proposal via `approved_route_overrides` upsert and optional
/// [`RouteOverrideSink`] (including an attached `TrackHealthRegistry`).
pub(crate) fn apply_route_policy(
    tx: &Transaction<'_>,
    proposal: &BotProposal,
    sink: Option<&dyn RouteOverrideSink>,
    redactor: &SecretRedactor,
    now_ms: i64,
) -> Result<(), BotError> {
    let raw_json = proposal.proposed_content.as_deref().ok_or_else(|| {
        BotError::InvalidInput("route_policy proposal missing proposed_content".to_string())
    })?;
    let payload: RoutePolicyPayload = serde_json::from_str(raw_json)
        .map_err(|err| BotError::Serialization(format!("invalid RoutePolicyPayload: {err}")))?;

    let track_id = payload.track_id.trim().to_string();
    if track_id.is_empty() {
        return Err(BotError::InvalidInput(
            "route_policy track_id must not be empty".to_string(),
        ));
    }

    let record = ApprovedRouteOverride {
        track_id,
        proposal_id: proposal.id.clone(),
        priority_override: payload.priority_override,
        demoted: payload.demoted,
        reason: redactor.redact(payload.reason.trim()),
        approved_at_ms: now_ms,
    };

    tx.execute(
        "INSERT INTO approved_route_overrides (
            track_id, proposal_id, priority_override, demoted, reason, approved_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(track_id) DO UPDATE SET
            proposal_id = excluded.proposal_id,
            priority_override = excluded.priority_override,
            demoted = excluded.demoted,
            reason = excluded.reason,
            approved_at_ms = excluded.approved_at_ms",
        params![
            record.track_id,
            record.proposal_id,
            record.priority_override.map(i64::from),
            i64::from(record.demoted),
            record.reason,
            record.approved_at_ms,
        ],
    )
    .map_err(|err| {
        BotError::Storage(format!("failed upserting approved_route_overrides: {err}"))
    })?;

    if let Some(sink) = sink {
        sink.on_route_override_approved(&record)?;
    }
    Ok(())
}
