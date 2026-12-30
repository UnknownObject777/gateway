use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gw_core::{ProjectClassification, WorkflowScene};
use gw_vault::SecretRedactor;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::domain::{MemoryBackend, MemoryKind, RecordMemoryInput};
use crate::error::MemoryError;

/// Asynchronous off-hot-path memory distillation event consumed by [`SleepCycleWorker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event_type", rename_all = "snake_case")]
pub enum DistillationEvent {
    CardCompleted {
        project_id: String,
        classification: ProjectClassification,
        scene: Option<WorkflowScene>,
        card_title: String,
        resolution_summary: String,
        pitfall_notes: Option<String>,
        anchor_paths: Vec<String>,
        completed_at_ms: i64,
    },
    ReviewRejected {
        project_id: String,
        classification: ProjectClassification,
        scene: Option<WorkflowScene>,
        card_title: String,
        rejection_reason: String,
        recommended_fix: String,
        anchor_paths: Vec<String>,
        rejected_at_ms: i64,
    },
    TutorSessionCompleted {
        project_id: String,
        classification: ProjectClassification,
        topic: String,
        knowledge_gap: String,
        coaching_strategy: String,
        anchor_paths: Vec<String>,
        completed_at_ms: i64,
    },
}

impl DistillationEvent {
    /// Constructs a scrubbed `ReviewRejected` distillation event for a `Thin Kanban` transition.
    #[must_use]
    pub fn kanban_review_rejected(
        classification: ProjectClassification,
        scene: WorkflowScene,
        card_title: &str,
        raw_reason: Option<&str>,
        rejected_at_ms: i64,
        redactor: &SecretRedactor,
    ) -> Self {
        let reason = redactor.redact(raw_reason.unwrap_or("AI review rejected"));
        Self::ReviewRejected {
            project_id: "default".to_string(),
            classification,
            scene: Some(scene),
            card_title: redactor.redact(card_title),
            rejection_reason: reason.clone(),
            recommended_fix: reason,
            anchor_paths: Vec::new(),
            rejected_at_ms,
        }
    }

    /// Constructs a scrubbed `CardCompleted` distillation event for a `Thin Kanban` completion.
    #[must_use]
    pub fn kanban_card_completed(
        classification: ProjectClassification,
        scene: WorkflowScene,
        card_title: &str,
        raw_summary: Option<&str>,
        completed_at_ms: i64,
        redactor: &SecretRedactor,
    ) -> Self {
        let scrubbed_title = redactor.redact(card_title);
        let resolution = raw_summary
            .map(|s| redactor.redact(s))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| scrubbed_title.clone());
        Self::CardCompleted {
            project_id: "default".to_string(),
            classification,
            scene: Some(scene),
            card_title: scrubbed_title,
            resolution_summary: resolution,
            pitfall_notes: None,
            anchor_paths: Vec::new(),
            completed_at_ms,
        }
    }
}

enum SleepCommand {
    Distill(DistillationEvent),
    Flush(oneshot::Sender<()>),
    Shutdown(oneshot::Sender<()>),
}

struct SleepCycleInner {
    sender: mpsc::Sender<SleepCommand>,
    dropped_events: AtomicU64,
    distilled_count: Arc<AtomicU64>,
    task_handle: Mutex<Option<JoinHandle<()>>>,
}

/// Non-blocking bounded background memory distillation worker (`Sleep Cycle`).
///
/// Uses `mpsc::Sender::try_send` on the hot path so proxy streaming and `Thin Kanban` transitions
/// never block; every distilled `Pitfall` and `TutorProfile` strictly inherits the source event's
/// [`ProjectClassification`].
#[derive(Clone)]
pub struct SleepCycleWorker {
    inner: Arc<SleepCycleInner>,
}

impl std::fmt::Debug for SleepCycleWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SleepCycleWorker")
            .field("dropped_events", &self.dropped_events())
            .field("distilled_count", &self.distilled_count())
            .finish_non_exhaustive()
    }
}

impl SleepCycleWorker {
    pub const DEFAULT_QUEUE_CAPACITY: usize = 512;

    #[must_use]
    pub fn spawn(backend: Arc<dyn MemoryBackend>, redactor: Arc<SecretRedactor>) -> Self {
        Self::spawn_with_capacity(backend, redactor, Self::DEFAULT_QUEUE_CAPACITY)
    }

    #[must_use]
    pub fn spawn_with_capacity(
        backend: Arc<dyn MemoryBackend>,
        redactor: Arc<SecretRedactor>,
        capacity: usize,
    ) -> Self {
        let bounded = capacity.max(1);
        let (tx, mut rx) = mpsc::channel::<SleepCommand>(bounded);
        let distilled_count = Arc::new(AtomicU64::new(0));
        let distilled_for_task = Arc::clone(&distilled_count);

        let handle = tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd {
                    SleepCommand::Distill(event) => {
                        if let Some(input) = distill_event_to_record_input(event, &redactor) {
                            match backend.record_memory(input).await {
                                Ok(_) => {
                                    distilled_for_task.fetch_add(1, Ordering::Relaxed);
                                }
                                Err(err) => {
                                    let scrubbed_err = redactor.redact(&err.to_string());
                                    tracing::warn!(
                                        error = %scrubbed_err,
                                        "SleepCycleWorker failed recording distilled memory"
                                    );
                                }
                            }
                        }
                    }
                    SleepCommand::Flush(ack) => {
                        let _ = ack.send(());
                    }
                    SleepCommand::Shutdown(ack) => {
                        let _ = ack.send(());
                        break;
                    }
                }
            }
        });

        Self {
            inner: Arc::new(SleepCycleInner {
                sender: tx,
                dropped_events: AtomicU64::new(0),
                distilled_count,
                task_handle: Mutex::new(Some(handle)),
            }),
        }
    }

    /// Enqueues a distillation event without blocking the caller; returns `false` and increments
    /// [`Self::dropped_events`] when the bounded queue is full or closed.
    #[must_use]
    pub fn enqueue_non_blocking(&self, event: DistillationEvent) -> bool {
        if self
            .inner
            .sender
            .try_send(SleepCommand::Distill(event))
            .is_ok()
        {
            true
        } else {
            self.inner.dropped_events.fetch_add(1, Ordering::Relaxed);
            false
        }
    }

    #[must_use]
    pub fn dropped_events(&self) -> u64 {
        self.inner.dropped_events.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn distilled_count(&self) -> u64 {
        self.inner.distilled_count.load(Ordering::Relaxed)
    }

    /// Drains all previously enqueued events and waits until they are persisted.
    pub async fn flush(&self) -> Result<(), MemoryError> {
        let (tx, rx) = oneshot::channel();
        self.inner
            .sender
            .send(SleepCommand::Flush(tx))
            .await
            .map_err(|_| {
                MemoryError::BackgroundTask("SleepCycleWorker channel already closed".to_string())
            })?;
        rx.await.map_err(|_| {
            MemoryError::BackgroundTask("SleepCycleWorker stopped during flush".to_string())
        })
    }

    /// Gracefully drains remaining queued events and terminates the background worker task.
    pub async fn shutdown(self) -> Result<(), MemoryError> {
        let (tx, rx) = oneshot::channel();
        if self
            .inner
            .sender
            .send(SleepCommand::Shutdown(tx))
            .await
            .is_ok()
        {
            let _ = rx.await;
        }
        let maybe_handle = self
            .inner
            .task_handle
            .lock()
            .map_err(|err| MemoryError::BackgroundTask(format!("worker mutex poisoned: {err}")))?
            .take();
        if let Some(handle) = maybe_handle {
            handle.await.map_err(|err| {
                MemoryError::BackgroundTask(format!("SleepCycleWorker join error: {err}"))
            })?;
        }
        Ok(())
    }
}

fn distill_event_to_record_input(
    event: DistillationEvent,
    redactor: &SecretRedactor,
) -> Option<RecordMemoryInput> {
    match event {
        DistillationEvent::CardCompleted {
            project_id,
            classification,
            scene,
            card_title,
            resolution_summary,
            pitfall_notes,
            anchor_paths,
            completed_at_ms,
        } => {
            let title = card_title.trim();
            let summary = resolution_summary.trim();
            let notes = pitfall_notes.as_deref().unwrap_or_default().trim();
            if title.is_empty() || (summary.is_empty() && notes.is_empty()) {
                return None;
            }
            let fix = if summary.is_empty() { notes } else { summary };
            Some(RecordMemoryInput {
                id: None,
                project_id,
                classification,
                kind: MemoryKind::Pitfall,
                scene,
                title: redactor.redact(&format!("Card lesson: {title}")),
                trigger_condition: redactor.redact(title),
                error_pattern: redactor.redact(notes),
                recommended_fix: redactor.redact(fix),
                negative_snippet: None,
                positive_snippet: None,
                anchor_paths,
                now_ms: completed_at_ms,
            })
        }
        DistillationEvent::ReviewRejected {
            project_id,
            classification,
            scene,
            card_title,
            rejection_reason,
            recommended_fix,
            anchor_paths,
            rejected_at_ms,
        } => {
            let title = card_title.trim();
            let fix = recommended_fix.trim();
            if title.is_empty() || fix.is_empty() {
                return None;
            }
            Some(RecordMemoryInput {
                id: None,
                project_id,
                classification,
                kind: MemoryKind::Pitfall,
                scene: Some(scene.unwrap_or(WorkflowScene::Review)),
                title: redactor.redact(&format!("Review rejection: {title}")),
                trigger_condition: redactor.redact(title),
                error_pattern: redactor.redact(rejection_reason.trim()),
                recommended_fix: redactor.redact(fix),
                negative_snippet: None,
                positive_snippet: None,
                anchor_paths,
                now_ms: rejected_at_ms,
            })
        }
        DistillationEvent::TutorSessionCompleted {
            project_id,
            classification,
            topic,
            knowledge_gap,
            coaching_strategy,
            anchor_paths,
            completed_at_ms,
        } => {
            let trimmed_topic = topic.trim();
            let strategy = coaching_strategy.trim();
            if trimmed_topic.is_empty() || strategy.is_empty() {
                return None;
            }
            Some(RecordMemoryInput {
                id: None,
                project_id,
                classification,
                kind: MemoryKind::TutorProfile,
                scene: Some(WorkflowScene::Tutor),
                title: redactor.redact(&format!("Tutor profile: {trimmed_topic}")),
                trigger_condition: redactor.redact(trimmed_topic),
                error_pattern: redactor.redact(knowledge_gap.trim()),
                recommended_fix: redactor.redact(strategy),
                negative_snippet: None,
                positive_snippet: None,
                anchor_paths,
                now_ms: completed_at_ms,
            })
        }
    }
}
