use std::collections::BTreeSet;

use gw_core::ProjectClassification;
use gw_vault::REDACTION_MARKER;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::BotStepStats;
use crate::error::BotError;
use crate::events::GatewayRuntimeEvent;
use crate::model::{
    BotKind, CreateProposalInput, ProposalCategory, PseudonymRuleKind, PseudonymRulePayload,
};
use crate::store::ProposalStore;

const DSN_SCHEMES: [&str; 10] = [
    "postgres://",
    "postgresql://",
    "mysql://",
    "mariadb://",
    "redis://",
    "rediss://",
    "mongodb://",
    "mongodb+srv://",
    "amqp://",
    "amqps://",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecOpsAuditorConfig {
    pub min_entropy_token_len: usize,
    pub min_shannon_entropy: f64,
}

impl Default for SecOpsAuditorConfig {
    fn default() -> Self {
        Self {
            min_entropy_token_len: 24,
            min_shannon_entropy: 4.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindingKind {
    PemPrivateKey,
    DatabaseDsn,
    InternalDomain,
    HighEntropyToken,
}

impl FindingKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::PemPrivateKey => "pem_private_key",
            Self::DatabaseDsn => "database_dsn",
            Self::InternalDomain => "internal_domain",
            Self::HighEntropyToken => "high_entropy_token",
        }
    }
}

#[derive(Debug, Clone)]
struct BlindSpotFinding {
    finding_kind: FindingKind,
    fingerprint: String,
    proposed_rule: Option<(PseudonymRuleKind, String)>,
}

/// `SecOps Auditor Bot`: inspects off-path `OutboundPromptMirrored` events for semantic blind spots
/// without ever persisting raw credentials, PEM bodies, or high-entropy secret tails.
#[derive(Debug, Default)]
pub(crate) struct SecOpsAuditorBot {
    config: SecOpsAuditorConfig,
}

impl SecOpsAuditorBot {
    #[must_use]
    pub(crate) const fn new(config: SecOpsAuditorConfig) -> Self {
        Self { config }
    }

    pub(crate) fn process_events(
        &self,
        events: &[GatewayRuntimeEvent],
        store: &ProposalStore,
        now_ms: i64,
    ) -> Result<BotStepStats, BotError> {
        let mut events_processed = 0_u64;
        let mut proposals_created = 0_u64;
        let mut alerts_raised = 0_u64;
        let mut staged_patterns: BTreeSet<(PseudonymRuleKind, String)> = BTreeSet::new();

        for event in events {
            let GatewayRuntimeEvent::OutboundPromptMirrored {
                classification,
                track_id,
                prompt_sample,
                ..
            } = event
            else {
                continue;
            };
            events_processed += 1;

            let findings = self.scan_prompt(prompt_sample);
            for finding in findings {
                alerts_raised += 1;
                if let Some((rule_kind, ref pattern)) = finding.proposed_rule {
                    if !is_safe_single_line_pattern(pattern)
                        || !staged_patterns.insert((rule_kind, pattern.clone()))
                    {
                        continue;
                    }
                    stage_pseudonym_proposal(store, *classification, track_id, &finding, now_ms)?;
                    proposals_created += 1;
                }
            }
        }

        let summary = format!(
            "secops_auditor scanned {events_processed} mirrored prompt(s), raised {alerts_raised} alert(s), staged {proposals_created} pseudonym_rule proposal(s)"
        );
        Ok(BotStepStats {
            events_processed,
            proposals_created,
            alerts_raised,
            summary,
        })
    }

    fn scan_prompt(&self, raw_prompt: &str) -> Vec<BlindSpotFinding> {
        // Strip already-redacted markers so [GATEWAY_REDACTED_SECRET] never triggers false positives.
        let mut working = raw_prompt.replace(REDACTION_MARKER, " ");
        let mut findings = Vec::new();

        // 1. PEM blocks (strip entire block so key material is never scanned or echoed)
        while let Some(start_idx) = working.find("-----BEGIN ") {
            let tail = &working[start_idx..];
            let Some(header_end_rel) = tail.find("-----").and_then(|first| {
                let after = first + 5;
                tail[after..].find("-----").map(|second| after + second + 5)
            }) else {
                break;
            };
            let header = tail[..header_end_rel].trim().to_string();
            let block_end_rel = tail
                .find("-----END ")
                .and_then(|end_start| {
                    let rest = &tail[end_start + 9..];
                    rest.find("-----").map(|close| end_start + 9 + close + 5)
                })
                .unwrap_or(tail.len());

            let full_block = &tail[..block_end_rel];
            let fp = short_sha256(full_block);
            if header.contains("KEY") || header.contains("PRIVATE") {
                findings.push(BlindSpotFinding {
                    finding_kind: FindingKind::PemPrivateKey,
                    fingerprint: fp,
                    proposed_rule: Some((PseudonymRuleKind::Literal, header)),
                });
            }
            working.replace_range(start_idx..start_idx + block_end_rel, " ");
        }

        // 2. Database DSNs (including jdbc:<subscheme>://..., stripping user:pass@ credentials)
        // 3. Internal domains (*.internal, *.corp, *.lan, including URLs & user@host)
        // 4. High-entropy unredacted tokens
        for raw_tok in working.split_whitespace() {
            for sub in raw_tok.split([',', ';', '(', ')', '[', ']', '{', '}', '"', '\'']) {
                let candidate = trim_wrapping_punct(sub);
                if candidate.is_empty() {
                    continue;
                }

                let (assign_key, value) = split_optional_assignment(candidate);

                if let Some((scheme_len, clean_scheme)) = match_dsn_scheme(value) {
                    let host = extract_authority_host(&value[scheme_len..]);

                    let fp = short_sha256(value);
                    let proposed_rule = if host.contains('.') && is_valid_hostname(host) {
                        Some((PseudonymRuleKind::Domain, host.to_ascii_lowercase()))
                    } else if !host.is_empty() {
                        Some((
                            PseudonymRuleKind::Literal,
                            format!("{clean_scheme}://{host}"),
                        ))
                    } else {
                        None
                    };

                    findings.push(BlindSpotFinding {
                        finding_kind: FindingKind::DatabaseDsn,
                        fingerprint: fp,
                        proposed_rule,
                    });
                    continue;
                }

                if let Some(domain) = extract_internal_domain(value) {
                    findings.push(BlindSpotFinding {
                        finding_kind: FindingKind::InternalDomain,
                        fingerprint: short_sha256(&domain),
                        proposed_rule: Some((PseudonymRuleKind::Domain, domain)),
                    });
                    continue;
                }

                if self.is_high_entropy_secret(value) {
                    let safe_prefix = extract_safe_token_prefix(value).or_else(|| {
                        assign_key
                            .filter(|k| is_safe_ident_key(k))
                            .map(|k| format!("{k}="))
                    });
                    findings.push(BlindSpotFinding {
                        finding_kind: FindingKind::HighEntropyToken,
                        fingerprint: short_sha256(value),
                        proposed_rule: safe_prefix.map(|p| (PseudonymRuleKind::Literal, p)),
                    });
                }
            }
        }

        findings
    }

    fn is_high_entropy_secret(&self, value: &str) -> bool {
        if value.len() < self.config.min_entropy_token_len
            || value.contains("://")
            || value.contains('/')
            || value.contains('\\')
        {
            return false;
        }
        let has_digit = value.bytes().any(|b| b.is_ascii_digit());
        let has_upper = value.bytes().any(|b| b.is_ascii_uppercase());
        let has_lower = value.bytes().any(|b| b.is_ascii_lowercase());
        if !(has_digit && (has_upper || has_lower)) {
            return false;
        }
        shannon_entropy(value) >= self.config.min_shannon_entropy
    }
}

fn match_dsn_scheme(value: &str) -> Option<(usize, String)> {
    let lower = value.to_ascii_lowercase();
    if let Some(scheme) = DSN_SCHEMES.iter().find(|s| lower.starts_with(**s)) {
        return Some((scheme.len(), scheme.trim_end_matches("://").to_string()));
    }
    if let Some(rest) = lower.strip_prefix("jdbc:") {
        if let Some(delim_rel) = rest.find("://") {
            let subscheme = &rest[..delim_rel];
            if !subscheme.is_empty()
                && subscheme
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.' | b':'))
            {
                let full_len = 5 + delim_rel + 3;
                return Some((full_len, lower[..5 + delim_rel].to_string()));
            }
        }
    }
    None
}

fn trim_wrapping_punct(s: &str) -> &str {
    s.trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | '`' | ',' | ';' | '(' | ')' | '[' | ']' | '<' | '>'
        )
    })
}

fn split_optional_assignment(s: &str) -> (Option<&str>, &str) {
    if let Some((k, v)) = s.split_once('=') {
        if !k.is_empty()
            && !v.is_empty()
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return (Some(k), trim_wrapping_punct(v));
        }
    }
    (None, s)
}

fn extract_authority_host(after_scheme: &str) -> &str {
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let without_userinfo = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host_part)| host_part);
    without_userinfo
        .split([':', '/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_matches('.')
}

fn extract_internal_domain(value: &str) -> Option<String> {
    let mut rest = value;
    if let Some(scheme_pos) = rest.find("://") {
        let scheme = &rest[..scheme_pos];
        if !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.' | b':'))
        {
            rest = &rest[scheme_pos + 3..];
        }
    }

    let host = extract_authority_host(rest);
    let lower = host.to_ascii_lowercase();
    let is_internal_tld = lower
        .rsplit('.')
        .next()
        .is_some_and(|tld| matches!(tld, "internal" | "corp" | "lan"));
    if is_internal_tld && is_valid_hostname(&lower) {
        Some(lower)
    } else {
        None
    }
}

fn is_valid_hostname(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    parts.iter().all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// Extracts ONLY leading non-secret structured identifier prefixes (e.g. `xcorp_pat_` from
/// `xcorp_pat_9A8b7C6d5E4f...`), never returning the high-entropy secret tail.
fn extract_safe_token_prefix(token: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('_').collect();
    if parts.len() < 2 {
        return None;
    }
    let mut prefix_parts = Vec::new();
    for part in &parts[..parts.len() - 1] {
        if !part.is_empty() && part.len() <= 12 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
            prefix_parts.push(*part);
        } else {
            break;
        }
    }
    if prefix_parts.is_empty() {
        return None;
    }
    let candidate = format!("{}_", prefix_parts.join("_"));
    if candidate.len() >= 4 && candidate.len() <= 32 {
        Some(candidate)
    } else {
        None
    }
}

fn is_safe_ident_key(key: &str) -> bool {
    key.len() >= 3
        && key.len() <= 32
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_safe_single_line_pattern(pattern: &str) -> bool {
    !pattern.trim().is_empty() && !pattern.bytes().any(|b| b <= 0x1F || b == 0x7F)
}

fn shannon_entropy(s: &str) -> f64 {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return 0.0;
    }
    let mut counts = [0_u32; 256];
    for &b in bytes {
        counts[usize::from(b)] += 1;
    }
    #[allow(clippy::cast_precision_loss)]
    let len = bytes.len() as f64;
    let mut entropy = 0.0_f64;
    for &c in &counts {
        if c > 0 {
            let p = f64::from(c) / len;
            entropy -= p * p.log2();
        }
    }
    entropy
}

fn short_sha256(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn stage_pseudonym_proposal(
    store: &ProposalStore,
    classification: ProjectClassification,
    track_id: &str,
    finding: &BlindSpotFinding,
    now_ms: i64,
) -> Result<(), BotError> {
    let Some((rule_kind, ref pattern)) = finding.proposed_rule else {
        return Ok(());
    };
    let finding_kind = finding.finding_kind.as_str();
    let fingerprint = &finding.fingerprint;
    let payload = PseudonymRulePayload {
        rule_kind,
        pattern: pattern.clone(),
    };
    let proposed_content = serde_json::to_string_pretty(&payload)
        .map_err(|err| BotError::Serialization(err.to_string()))?;
    let diff = format!(
        "--- a/pseudonym_rules.yaml\n+++ b/pseudonym_rules.yaml\n@@ -1,0 +1,3 @@\n+- rule_kind: {}\n+  pattern: \"{pattern}\"\n+  # audit_finding: {finding_kind} (sha256:{fingerprint})\n",
        rule_kind.as_str()
    );

    store.create_proposal(
        CreateProposalInput {
            id: None,
            bot_kind: BotKind::SecOpsAuditor,
            category: ProposalCategory::PseudonymRule,
            title: format!(
                "Register {} Reversible Pseudonymization rule '{}'",
                rule_kind.as_str(),
                pattern
            ),
            summary: format!(
                "Off-path {finding_kind} detected on track '{track_id}' (fingerprint sha256:{fingerprint})"
            ),
            classification,
            target_path: None,
            proposed_content: Some(proposed_content),
            diff,
        },
        now_ms,
    )?;
    Ok(())
}
