use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Mutex;

use gw_core::ProjectClassification;
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};

use super::BotStepStats;
use crate::approval::read_confined_existing_skill;
use crate::error::BotError;
use crate::events::GatewayRuntimeEvent;
use crate::model::{BotKind, CreateProposalInput, ProposalCategory};
use crate::store::ProposalStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSmithConfig {
    pub repeat_threshold: usize,
}

impl Default for SkillSmithConfig {
    fn default() -> Self {
        Self {
            repeat_threshold: 2,
        }
    }
}

#[derive(Debug, Clone)]
struct FailureCluster {
    skill_slug: String,
    topic_label: String,
    max_classification: ProjectClassification,
    occurrences: usize,
    reasons: Vec<String>,
    samples: Vec<String>,
    emitted_at_count: usize,
}

/// `Skill-Smith Bot`: clusters repeated `ToolLoweringFailed` and `KanbanReviewRejected` events
/// into Unified Diff `skill_patch` proposals targeting `<skill_slug>/SKILL.md`.
#[derive(Debug)]
pub(crate) struct SkillSmithBot {
    config: SkillSmithConfig,
    clusters: Mutex<BTreeMap<String, FailureCluster>>,
}

impl Default for SkillSmithBot {
    fn default() -> Self {
        Self::new(SkillSmithConfig::default())
    }
}

impl SkillSmithBot {
    #[must_use]
    pub(crate) fn new(config: SkillSmithConfig) -> Self {
        Self {
            config: SkillSmithConfig {
                repeat_threshold: config.repeat_threshold.max(1),
            },
            clusters: Mutex::new(BTreeMap::new()),
        }
    }

    pub(crate) fn process_events(
        &self,
        events: &[GatewayRuntimeEvent],
        store: &ProposalStore,
        redactor: &SecretRedactor,
        now_ms: i64,
    ) -> Result<BotStepStats, BotError> {
        let mut processed = 0_u64;
        let mut created = 0_u64;

        let mut guard = self
            .clusters
            .lock()
            .map_err(|_| BotError::Storage("SkillSmithBot cluster mutex poisoned".to_string()))?;

        for event in events {
            if ingest_failure_event(&mut guard, event, redactor) {
                processed += 1;
            }
        }

        let threshold = self.config.repeat_threshold;
        let existing_root = store.skills_dirs().first().cloned();

        for cluster in guard.values_mut() {
            if cluster.occurrences >= threshold
                && cluster.occurrences.saturating_sub(cluster.emitted_at_count) >= threshold
            {
                let target_rel = format!("{}/SKILL.md", cluster.skill_slug);
                let existing_content = existing_root
                    .as_deref()
                    .and_then(|root| read_confined_existing_skill(root, &cluster.skill_slug));

                let proposed_content = render_skill_markdown(cluster);
                let diff = build_skill_unified_diff(
                    &target_rel,
                    existing_content.as_deref(),
                    &proposed_content,
                );

                store.create_proposal(
                    CreateProposalInput {
                        id: None,
                        bot_kind: BotKind::SkillSmith,
                        category: ProposalCategory::SkillPatch,
                        title: format!(
                            "Update {} ({} repeated failures)",
                            target_rel, cluster.occurrences
                        ),
                        summary: format!(
                            "Clustered {} repeated failure(s) into {}",
                            cluster.occurrences, target_rel
                        ),
                        classification: cluster.max_classification,
                        target_path: Some(target_rel),
                        proposed_content: Some(proposed_content),
                        diff,
                    },
                    now_ms,
                )?;

                cluster.emitted_at_count = cluster.occurrences;
                created += 1;
            }
        }

        let summary = format!(
            "skill_smith processed {processed} failure/rejection event(s), staged {created} skill_patch proposal(s)"
        );
        Ok(BotStepStats {
            events_processed: processed,
            proposals_created: created,
            alerts_raised: 0,
            summary,
        })
    }
}

fn ingest_failure_event(
    clusters: &mut BTreeMap<String, FailureCluster>,
    event: &GatewayRuntimeEvent,
    redactor: &SecretRedactor,
) -> bool {
    match event {
        GatewayRuntimeEvent::ToolLoweringFailed {
            classification,
            virtual_tool,
            raw_arguments,
            reason,
            ..
        } => {
            let slug_suffix = sanitize_slug_component(virtual_tool);
            let skill_slug = format!("tool-lowering-{slug_suffix}");
            let key = format!("tl:{skill_slug}");
            let entry = clusters.entry(key).or_insert_with(|| FailureCluster {
                skill_slug,
                topic_label: format!(
                    "Tool Lowering Guardrails for `{}`",
                    redactor.redact(virtual_tool)
                ),
                max_classification: *classification,
                occurrences: 0,
                reasons: Vec::new(),
                samples: Vec::new(),
                emitted_at_count: 0,
            });
            entry.occurrences += 1;
            if *classification > entry.max_classification {
                entry.max_classification = *classification;
            }
            push_unique_bounded(&mut entry.reasons, redactor.redact(reason.trim()), 5);
            push_unique_bounded(&mut entry.samples, redactor.redact(raw_arguments.trim()), 3);
            true
        }
        GatewayRuntimeEvent::KanbanReviewRejected {
            card_id,
            classification,
            reason,
            ..
        } => {
            let entry = clusters
                .entry("kr:kanban-review-guardrails".to_string())
                .or_insert_with(|| FailureCluster {
                    skill_slug: "kanban-review-guardrails".to_string(),
                    topic_label: "Kanban AI Review Pre-Flight Checklist".to_string(),
                    max_classification: *classification,
                    occurrences: 0,
                    reasons: Vec::new(),
                    samples: Vec::new(),
                    emitted_at_count: 0,
                });
            entry.occurrences += 1;
            if *classification > entry.max_classification {
                entry.max_classification = *classification;
            }
            push_unique_bounded(&mut entry.reasons, redactor.redact(reason.trim()), 5);
            push_unique_bounded(
                &mut entry.samples,
                format!("card: {}", redactor.redact(card_id.trim())),
                5,
            );
            true
        }
        _ => false,
    }
}

fn sanitize_slug_component(raw: &str) -> String {
    let mut slug = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == '.') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 64 {
            break;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "virtual-tool".to_string()
    } else {
        trimmed.to_string()
    }
}

fn push_unique_bounded(vec: &mut Vec<String>, item: String, limit: usize) {
    if !item.is_empty() && !vec.contains(&item) && vec.len() < limit {
        vec.push(item);
    }
}

fn render_skill_markdown(cluster: &FailureCluster) -> String {
    let mut md = String::new();
    md.push_str("---\n");
    let _ = writeln!(md, "name: {}", cluster.skill_slug);
    let _ = writeln!(
        md,
        "description: Auto-synthesized guardrails for {}",
        cluster.topic_label
    );
    md.push_str("---\n\n");
    let _ = writeln!(md, "# {}\n", cluster.topic_label);
    md.push_str("## Recurring Failure Signatures\n\n");
    for reason in &cluster.reasons {
        let _ = writeln!(md, "- {}", super::flatten_single_line(reason));
    }
    if !cluster.samples.is_empty() {
        md.push_str("\n## Observed Context Samples\n\n");
        for sample in &cluster.samples {
            let _ = writeln!(md, "- `{}`", super::flatten_single_line(sample));
        }
    }
    md.push_str("\n## Mandatory Checklist\n\n");
    md.push_str("1. Validate every argument against workspace relative-path and schema constraints before invocation.\n");
    md.push_str("2. Verify edge-case error tests pass locally prior to submitting for review.\n");
    md
}

fn build_skill_unified_diff(target_rel: &str, existing: Option<&str>, proposed: &str) -> String {
    let new_lines: Vec<&str> = proposed.lines().collect();
    let mut diff = String::new();
    if let Some(old) = existing {
        let old_lines: Vec<&str> = old.lines().collect();
        let _ = writeln!(diff, "--- a/{target_rel}");
        let _ = writeln!(diff, "+++ b/{target_rel}");
        let _ = writeln!(diff, "@@ -1,{} +1,{} @@", old_lines.len(), new_lines.len());
        for line in old_lines {
            let _ = writeln!(diff, "-{line}");
        }
    } else {
        diff.push_str("--- /dev/null\n");
        let _ = writeln!(diff, "+++ b/{target_rel}");
        let _ = writeln!(diff, "@@ -0,0 +1,{} @@", new_lines.len());
    }
    for line in new_lines {
        let _ = writeln!(diff, "+{line}");
    }
    diff
}
