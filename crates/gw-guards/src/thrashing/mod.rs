mod fingerprint;
mod verdict;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gw_core::ChatMessageIr;

pub use verdict::{EscalationStage, ThrashingVerdict};

use self::fingerprint::{
    collect_failure_fingerprints, compute_call_signature, trailing_tool_messages, CallSignature,
};
use self::verdict::verdict_for_count;

const DEFAULT_TRACKER_CAPACITY: usize = 512;

#[derive(Debug, Clone, Default)]
struct RunState {
    last_seq: u64,
    consecutive_similar_failures: u32,
    last_fingerprint: Option<String>,
    last_call_signature: Option<CallSignature>,
    last_verdict: ThrashingVerdict,
    spot_escalation_consumed: bool,
}

#[derive(Debug)]
struct TrackerInner {
    capacity: usize,
    seq: u64,
    runs: HashMap<String, RunState>,
}

impl TrackerInner {
    fn touch_or_insert(&mut self, run_id: &str) -> &mut RunState {
        self.seq = self.seq.saturating_add(1);
        let seq = self.seq;

        if !self.runs.contains_key(run_id) && self.runs.len() >= self.capacity {
            if let Some(evict_key) = self
                .runs
                .iter()
                .min_by_key(|(_, st)| st.last_seq)
                .map(|(k, _)| k.clone())
            {
                self.runs.remove(&evict_key);
            }
        }

        let entry = self.runs.entry(run_id.to_string()).or_default();
        entry.last_seq = seq;
        entry
    }
}

/// Bounded-LRU trajectory thrashing detector and 3-stage `Spot Escalation` state machine.
///
/// Keyed strictly by explicit `workflow_run_id` (`X-Workflow-Run-Id` or bound `CardLeaseContext.card_id`).
/// Requests with `None` or blank run IDs skip stateful counting cleanly.
#[derive(Debug, Clone)]
pub struct ThrashingTracker {
    inner: Arc<Mutex<TrackerInner>>,
}

impl Default for ThrashingTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ThrashingTracker {
    /// Creates a tracker with the default bounded LRU capacity (`512` runs).
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_TRACKER_CAPACITY)
    }

    /// Creates a tracker with an explicit bounded LRU capacity.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(TrackerInner {
                capacity,
                seq: 0,
                runs: HashMap::with_capacity(capacity.min(DEFAULT_TRACKER_CAPACITY)),
            })),
        }
    }

    /// Evaluates trailing contiguous `role == "tool"` messages for `workflow_run_id`.
    #[must_use]
    pub fn evaluate(
        &self,
        workflow_run_id: Option<&str>,
        messages: &[ChatMessageIr],
    ) -> ThrashingVerdict {
        let Some(run_id) = workflow_run_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return ThrashingVerdict::none();
        };

        let trailing = trailing_tool_messages(messages);
        if trailing.is_empty() {
            return ThrashingVerdict::none();
        }

        let call_sig = compute_call_signature(messages.len(), trailing);
        let failure_fingerprints = collect_failure_fingerprints(trailing);

        let Ok(mut guard) = self.inner.lock() else {
            return ThrashingVerdict::none();
        };
        if guard.capacity == 0 {
            return ThrashingVerdict::none();
        }

        let state = guard.touch_or_insert(run_id);

        if state.last_call_signature.as_ref() == Some(&call_sig) {
            let mut verdict = state.last_verdict.clone();
            verdict.deduplicated_retry = true;
            if state.spot_escalation_consumed {
                verdict.spot_escalate_single_turn = false;
            }
            return verdict;
        }

        state.last_call_signature = Some(call_sig);

        if failure_fingerprints.is_empty() {
            state.consecutive_similar_failures = 0;
            state.last_fingerprint = None;
            state.spot_escalation_consumed = false;
            state.last_verdict = ThrashingVerdict::none();
            return ThrashingVerdict::none();
        }

        let combined_fp = failure_fingerprints.join(" | ");
        if state.last_fingerprint.as_deref() == Some(combined_fp.as_str()) {
            state.consecutive_similar_failures =
                state.consecutive_similar_failures.saturating_add(1);
        } else {
            state.consecutive_similar_failures = 1;
            state.last_fingerprint = Some(combined_fp);
            state.spot_escalation_consumed = false;
        }

        let verdict = verdict_for_count(state.consecutive_similar_failures);
        state.last_verdict = verdict.clone();
        verdict
    }

    /// Marks the active Stage 2 single-turn `Spot Escalation` for `workflow_run_id` as consumed,
    /// ensuring subsequent turns or retries do not re-trigger the flagship override.
    pub fn consume_spot_escalation(&self, workflow_run_id: Option<&str>) -> bool {
        let Some(run_id) = workflow_run_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        let Ok(mut guard) = self.inner.lock() else {
            return false;
        };
        let Some(state) = guard.runs.get_mut(run_id) else {
            return false;
        };
        if state.last_verdict.stage == EscalationStage::Stage2SpotEscalation
            && !state.spot_escalation_consumed
        {
            state.spot_escalation_consumed = true;
            state.last_verdict.spot_escalate_single_turn = false;
            true
        } else {
            false
        }
    }

    /// Clears tracked state for `workflow_run_id`, returning `true` if an entry existed.
    pub fn reset_run(&self, workflow_run_id: Option<&str>) -> bool {
        let Some(run_id) = workflow_run_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return false;
        };
        self.inner
            .lock()
            .is_ok_and(|mut g| g.runs.remove(run_id).is_some())
    }

    /// Returns the number of workflow runs currently retained in the bounded LRU.
    #[must_use]
    pub fn tracked_runs_len(&self) -> usize {
        self.inner.lock().map_or(0, |g| g.runs.len())
    }
}
