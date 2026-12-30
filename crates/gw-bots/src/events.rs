use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use gw_core::{ProjectClassification, RouteTrustLevel, WorkflowScene};
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

/// Default bounded capacity for the hot-path `BotEventBus` channel (`scavenger-bots-and-flywheel.md` §1.1).
pub const DEFAULT_BOT_EVENT_CAPACITY: usize = 2048;

/// Off-path runtime telemetry and lifecycle events tapped from `Compute Plane` and `Control Plane`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event_kind", rename_all = "snake_case")]
pub enum GatewayRuntimeEvent {
    SpotEscalationRecovered {
        workflow_run_id: String,
        scene: WorkflowScene,
        classification: ProjectClassification,
        trigger_error: String,
        failed_attempt: String,
        flagship_fix: String,
    },
    ToolLoweringFailed {
        workflow_run_id: Option<String>,
        scene: WorkflowScene,
        classification: ProjectClassification,
        virtual_tool: String,
        raw_arguments: String,
        reason: String,
    },
    KanbanReviewRejected {
        card_id: String,
        classification: ProjectClassification,
        rejection_count: u32,
        reason: String,
    },
    OutboundPromptMirrored {
        workflow_run_id: Option<String>,
        classification: ProjectClassification,
        track_id: String,
        route_trust_level: RouteTrustLevel,
        prompt_sample: String,
    },
    KanbanCardCompleted {
        card_id: String,
        worktree_id: String,
        branch_name: Option<String>,
        batch_id: String,
        classification: ProjectClassification,
    },
    TelemetrySampled {
        track_id: String,
        prompt_tokens: u64,
        cached_tokens: u64,
    },
}

impl GatewayRuntimeEvent {
    /// Constructs a scrubbed `KanbanReviewRejected` runtime event for `BotEventBus`.
    #[must_use]
    pub fn kanban_review_rejected(
        card_id: impl Into<String>,
        classification: ProjectClassification,
        rejection_count: u32,
        raw_reason: Option<&str>,
        redactor: &SecretRedactor,
    ) -> Self {
        Self::KanbanReviewRejected {
            card_id: card_id.into(),
            classification,
            rejection_count,
            reason: redactor.redact(raw_reason.unwrap_or("AI review rejected")),
        }
    }

    /// Constructs a scrubbed `KanbanCardCompleted` runtime event for `BotEventBus`.
    #[must_use]
    pub fn kanban_card_completed(
        card_id: impl Into<String>,
        worktree_id: Option<&str>,
        classification: ProjectClassification,
        redactor: &SecretRedactor,
    ) -> Self {
        Self::KanbanCardCompleted {
            card_id: card_id.into(),
            worktree_id: redactor.redact(worktree_id.unwrap_or("default")),
            branch_name: None,
            batch_id: "default".to_string(),
            classification,
        }
    }
}

/// Non-blocking bounded event bus bridging gateway hot paths to background `Scavenger Bot` workers.
pub struct BotEventBus {
    capacity: usize,
    sender: mpsc::Sender<GatewayRuntimeEvent>,
    receiver: Mutex<mpsc::Receiver<GatewayRuntimeEvent>>,
    dropped_events: AtomicU64,
}

impl std::fmt::Debug for BotEventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BotEventBus")
            .field("capacity", &self.capacity)
            .field("dropped_events", &self.dropped_events())
            .finish_non_exhaustive()
    }
}

impl Default for BotEventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl BotEventBus {
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_BOT_EVENT_CAPACITY)
    }

    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        let bounded = capacity.max(1);
        let (sender, receiver) = mpsc::channel(bounded);
        Self {
            capacity: bounded,
            sender,
            receiver: Mutex::new(receiver),
            dropped_events: AtomicU64::new(0),
        }
    }

    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Publishes an event via `try_send`, never awaiting or blocking the caller.
    /// Increments `dropped_events` and returns `false` when the bounded ring is full.
    pub fn publish_non_blocking(&self, event: GatewayRuntimeEvent) -> bool {
        match self.sender.try_send(event) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_) | mpsc::error::TrySendError::Closed(_)) => {
                let dropped = self.dropped_events.fetch_add(1, Ordering::Relaxed) + 1;
                tracing::debug!(
                    dropped_bot_events = dropped,
                    "bot event bus full; dropping runtime event to keep hot path non-blocking"
                );
                false
            }
        }
    }

    #[must_use]
    pub fn dropped_events(&self) -> u64 {
        self.dropped_events.load(Ordering::Relaxed)
    }

    /// Approximate count of events currently buffered in the bounded channel.
    #[must_use]
    pub fn queued_events(&self) -> usize {
        self.sender
            .max_capacity()
            .saturating_sub(self.sender.capacity())
    }

    /// Drains up to `max_items` queued events in FIFO order without blocking.
    #[must_use]
    pub fn drain_batch(&self, max_items: usize) -> Vec<GatewayRuntimeEvent> {
        if max_items == 0 {
            return Vec::new();
        }
        let Ok(mut rx) = self.receiver.lock() else {
            return Vec::new();
        };
        let mut drained = Vec::with_capacity(max_items.min(self.capacity));
        while drained.len() < max_items {
            match rx.try_recv() {
                Ok(ev) => drained.push(ev),
                Err(mpsc::error::TryRecvError::Empty | mpsc::error::TryRecvError::Disconnected) => {
                    break
                }
            }
        }
        drained
    }
}
