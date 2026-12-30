use gw_core::{ActiveTier, ChatMessageIr, HarnessPolicy, WorkflowScene};
use serde_json::{json, Value};

use crate::shell::TargetShell;
use crate::skills::SkillSnippet;
use crate::virtual_tools::VirtualToolKind;

/// Produces a deterministic, byte-identical static system prefix for identical
/// `(ActiveTier, WorkflowScene, TargetShell, exposed_virtual_tools)`.
#[must_use]
pub fn static_system_prompt(
    tier: ActiveTier,
    scene: WorkflowScene,
    target_shell: TargetShell,
    exposed_virtual_tools: &[VirtualToolKind],
) -> String {
    let scene_contract = match scene {
        WorkflowScene::Ask => {
            "Workflow Scene: ask (read-only exploration; do not modify workspace files)."
        }
        WorkflowScene::Tutor => {
            "Workflow Scene: tutor (read-only guided teaching; do not modify workspace files)."
        }
        WorkflowScene::Refactor => {
            "Workflow Scene: refactor (scoped multi-file refactoring; verify changes with tests)."
        }
        WorkflowScene::Review => {
            "Workflow Scene: review (adversarial read-only code review; do not modify files or execute mutating commands)."
        }
        WorkflowScene::Migration => {
            "Workflow Scene: migration (systematic migration across scoped files with compile/test verification)."
        }
    };

    let policy_note = match scene.harness_policy() {
        HarnessPolicy::LockFileEdit => "Harness Policy: lock_file_edit.",
        HarnessPolicy::AllowScopedWrite => "Harness Policy: allow_scoped_write.",
        HarnessPolicy::SuspendThrashing => "Harness Policy: suspend_thrashing.",
    };

    match tier {
        ActiveTier::FlagshipMinimal => {
            format!(
                "[Gateway Capability Profile: flagship_minimal]\n\
                 {scene_contract}\n\
                 {policy_note}\n\
                 Native harness tools (including `{}`) pass through directly. Plan autonomously and verify outcomes against concrete workspace evidence.",
                target_shell.as_tool_name()
            )
        }
        ActiveTier::FlashGuided => {
            let canonical_tools = VirtualToolKind::canonical_set(exposed_virtual_tools);
            let tool_list = if canonical_tools.is_empty() {
                "No tools are attached for this turn; answer directly from context.".to_string()
            } else {
                let mut lines = vec![format!(
                    "Available virtual tools (lowered safely to `{}`):",
                    target_shell.as_tool_name()
                )];
                for kind in canonical_tools {
                    lines.push(format!(
                        "- `{}`: {}",
                        kind.as_tool_name(),
                        tool_summary(kind)
                    ));
                }
                lines.join("\n")
            };

            format!(
                "[Gateway Capability Profile: flash_guided]\n\
                 {scene_contract}\n\
                 {policy_note}\n\
                 {tool_list}\n\
                 Follow strict JSON-Schema arguments only; never invent hidden shell or edit tools."
            )
        }
    }
}

const fn tool_summary(kind: VirtualToolKind) -> &'static str {
    match kind {
        VirtualToolKind::SafeCodeSearch => {
            "fixed-string code search with relative path/glob bounds"
        }
        VirtualToolKind::RunScopedTest => "run scoped project tests/checks via allowed runners",
        VirtualToolKind::GitStatusOrDiff => "inspect bounded git status, diff, diff_stat, or log",
        VirtualToolKind::InspectArchivedLog => {
            "read bounded line ranges from folded archived log blobs"
        }
    }
}

/// Merges the static gateway prefix once at the top of `messages[0]` when `messages[0]` is
/// `"system"` or `"developer"`, or prepends a single leading `"system"` message otherwise.
pub(crate) fn merge_static_prefix(messages: &mut Vec<ChatMessageIr>, static_prefix: &str) {
    if let Some(first) = messages.first_mut() {
        if first.role == "system" || first.role == "developer" {
            prepend_to_message_content(&mut first.content, static_prefix);
            return;
        }
    }

    messages.insert(
        0,
        ChatMessageIr {
            role: "system".to_string(),
            content: Value::String(static_prefix.to_string()),
            name: None,
            tool_calls: None,
            tool_call_id: None,
            reasoning_content: None,
        },
    );
}

fn prepend_to_message_content(content: &mut Value, prefix: &str) {
    match content {
        Value::String(ref mut existing) => {
            if existing.is_empty() {
                *existing = prefix.to_string();
            } else if !existing.starts_with(prefix) {
                *existing = format!("{prefix}\n\n{existing}");
            }
        }
        Value::Array(ref mut parts) => {
            let already_present = parts
                .first()
                .and_then(|part| part.get("text"))
                .and_then(Value::as_str)
                .is_some_and(|text| text.starts_with(prefix));
            if !already_present {
                if let Some(first_part) = parts.first_mut().and_then(Value::as_object_mut) {
                    if first_part.get("type").and_then(Value::as_str) == Some("text") {
                        let old = first_part.get("text").and_then(Value::as_str).unwrap_or("");
                        let merged = if old.is_empty() {
                            prefix.to_string()
                        } else {
                            format!("{prefix}\n\n{old}")
                        };
                        first_part.insert("text".to_string(), Value::String(merged));
                        return;
                    }
                }
                parts.insert(
                    0,
                    json!({
                        "type": "text",
                        "text": format!("{prefix}\n\n"),
                    }),
                );
            }
        }
        _ => {
            *content = Value::String(prefix.to_string());
        }
    }
}

/// Builds dynamic `<system-reminder>` sections (SOP checklist, `tutor` Socratic instructions,
/// matched `SKILL.md` snippets, folded-log pointers, `Spot Escalation` reminders, and M3
/// cognitive memory / `Blackboard` reminders).
#[allow(clippy::too_many_arguments)]
#[must_use]
pub(crate) fn build_dynamic_reminder_sections(
    tier: ActiveTier,
    scene: WorkflowScene,
    exposed_virtual_tools: &[VirtualToolKind],
    skills: &[SkillSnippet],
    folded_log_hints: &[String],
    spot_escalation_reminders: &[String],
    memory_reminders: &[String],
    redact: Option<&dyn Fn(&str) -> String>,
) -> Vec<String> {
    let mut sections = Vec::new();

    if tier == ActiveTier::FlashGuided {
        sections.push(flash_guided_sop(scene, exposed_virtual_tools));
    }

    if scene == WorkflowScene::Tutor {
        sections.push(
            "[Tutor Mode — Socratic Guided Teaching]\n\
             Guide the learner step-by-step using Socratic questions and targeted hints.\n\
             Verify understanding before revealing full solutions and never edit workspace files."
                .to_string(),
        );
    }

    if !skills.is_empty() {
        let mut skill_lines = vec!["[Matched Skills]".to_string()];
        for skill in skills {
            let name = redact.map_or_else(|| skill.name.clone(), |f| f(&skill.name));
            let excerpt = redact.map_or_else(|| skill.excerpt.clone(), |f| f(&skill.excerpt));
            skill_lines.push(format!("### {name}\n{excerpt}"));
        }
        sections.push(skill_lines.join("\n"));
    }

    for hint in folded_log_hints {
        let trimmed = hint.trim();
        if !trimmed.is_empty() {
            let scrubbed = redact.map_or_else(|| trimmed.to_string(), |f| f(trimmed));
            sections.push(format!("[Folded Log Hint]\n{scrubbed}"));
        }
    }

    for reminder in spot_escalation_reminders {
        let trimmed = reminder.trim();
        if !trimmed.is_empty() {
            let scrubbed = redact.map_or_else(|| trimmed.to_string(), |f| f(trimmed));
            sections.push(scrubbed);
        }
    }

    for reminder in memory_reminders {
        let trimmed = reminder.trim();
        if !trimmed.is_empty() {
            let scrubbed = redact.map_or_else(|| trimmed.to_string(), |f| f(trimmed));
            sections.push(scrubbed);
        }
    }

    sections
}

fn flash_guided_sop(scene: WorkflowScene, exposed_virtual_tools: &[VirtualToolKind]) -> String {
    let has_tools = !exposed_virtual_tools.is_empty();
    let step_1 = if has_tools {
        "1. Locate relevant symbols/files first with `safe_code_search` or `git_status_or_diff`."
    } else {
        "1. Ground every statement in the provided context without guessing unverified details."
    };
    let step_2 = match scene {
        WorkflowScene::Ask | WorkflowScene::Tutor | WorkflowScene::Review => {
            "2. Workspace edits are locked; cite exact file paths and evidence only."
        }
        WorkflowScene::Refactor | WorkflowScene::Migration => {
            "2. Validate target scope via `run_scoped_test` after changes and inspect diffs."
        }
    };
    format!("[FlashGuided SOP Checklist]\n{step_1}\n{step_2}")
}

/// Appends one single trailing `<system-reminder>...</system-reminder>` block to the latest
/// `role == "user"` message, leaving all earlier messages byte-identical.
pub(crate) fn append_trailing_system_reminder(messages: &mut [ChatMessageIr], sections: &[String]) {
    if sections.is_empty() {
        return;
    }
    let Some(latest_user) = messages.iter_mut().rfind(|msg| msg.role == "user") else {
        return;
    };

    let block = format!(
        "<system-reminder>\n{}\n</system-reminder>",
        sections.join("\n\n")
    );
    match latest_user.content {
        Value::String(ref mut existing) => {
            if existing.is_empty() {
                *existing = block;
            } else {
                existing.push_str("\n\n");
                existing.push_str(&block);
            }
        }
        Value::Array(ref mut parts) => {
            if let Some(last_part) = parts.last_mut().and_then(Value::as_object_mut) {
                if last_part.get("type").and_then(Value::as_str) == Some("text") {
                    let old = last_part.get("text").and_then(Value::as_str).unwrap_or("");
                    let merged = if old.is_empty() {
                        block
                    } else {
                        format!("{old}\n\n{block}")
                    };
                    last_part.insert("text".to_string(), Value::String(merged));
                    return;
                }
            }
            parts.push(json!({
                "type": "text",
                "text": format!("\n\n{block}"),
            }));
        }
        _ => {
            latest_user.content = Value::String(block);
        }
    }
}

/// Extracts plain text from the latest `user` message for skill keyword matching.
#[must_use]
pub(crate) fn latest_user_query_text(messages: &[ChatMessageIr]) -> String {
    let Some(latest_user) = messages.iter().rfind(|msg| msg.role == "user") else {
        return String::new();
    };
    match &latest_user.content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}
