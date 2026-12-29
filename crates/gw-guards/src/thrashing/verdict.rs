use serde::{Deserialize, Serialize};

/// 3-stage `Spot Escalation` state machine outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscalationStage {
    None,
    Stage1Reflection,
    Stage2SpotEscalation,
    Stage3SuspendThrashing,
}

/// Evaluation verdict returned by [`super::ThrashingTracker::evaluate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThrashingVerdict {
    pub stage: EscalationStage,
    pub consecutive_similar_failures: u32,
    pub system_reminder: Option<String>,
    pub spot_escalate_single_turn: bool,
    pub suspend_thrashing: bool,
    pub halt_message: Option<String>,
    pub auto_block_reason: Option<String>,
    pub deduplicated_retry: bool,
}

impl ThrashingVerdict {
    /// Clean non-escalating verdict returned when no run key is present or no failure streak applies.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            stage: EscalationStage::None,
            consecutive_similar_failures: 0,
            system_reminder: None,
            spot_escalate_single_turn: false,
            suspend_thrashing: false,
            halt_message: None,
            auto_block_reason: None,
            deduplicated_retry: false,
        }
    }
}

impl Default for ThrashingVerdict {
    fn default() -> Self {
        Self::none()
    }
}

pub(super) fn verdict_for_count(count: u32) -> ThrashingVerdict {
    match count {
        0 | 1 => ThrashingVerdict {
            stage: EscalationStage::None,
            consecutive_similar_failures: count,
            system_reminder: None,
            spot_escalate_single_turn: false,
            suspend_thrashing: false,
            halt_message: None,
            auto_block_reason: None,
            deduplicated_retry: false,
        },
        2 => ThrashingVerdict {
            stage: EscalationStage::Stage1Reflection,
            consecutive_similar_failures: count,
            system_reminder: Some(
                "[Spot Escalation Stage 1] You have hit the same tool failure twice in a row. Stop repeating the same action, explain the root cause, verify preconditions, and choose a different approach before the next tool call."
                    .to_string(),
            ),
            spot_escalate_single_turn: false,
            suspend_thrashing: false,
            halt_message: None,
            auto_block_reason: None,
            deduplicated_retry: false,
        },
        3 => ThrashingVerdict {
            stage: EscalationStage::Stage2SpotEscalation,
            consecutive_similar_failures: count,
            system_reminder: Some(
                "[Spot Escalation Stage 2] Consecutive similar failures reached 3. This single turn is escalated to a flagship model for diagnostic unblocking. Identify the structural cause and provide a verified recovery plan."
                    .to_string(),
            ),
            spot_escalate_single_turn: true,
            suspend_thrashing: false,
            halt_message: None,
            auto_block_reason: None,
            deduplicated_retry: false,
        },
        _ => ThrashingVerdict {
            stage: EscalationStage::Stage3SuspendThrashing,
            consecutive_similar_failures: count,
            system_reminder: None,
            spot_escalate_single_turn: false,
            suspend_thrashing: true,
            halt_message: Some(format!(
                "[Spot Escalation Stage 3] Execution suspended after {count} consecutive similar tool failures. Further mutations are blocked (`X-Harness-Policy: suspend_thrashing`); human review or Kanban blocker resolution is required."
            )),
            auto_block_reason: Some(format!(
                "Trajectory thrashing suspended after {count} consecutive similar tool failures"
            )),
            deduplicated_retry: false,
        },
    }
}
