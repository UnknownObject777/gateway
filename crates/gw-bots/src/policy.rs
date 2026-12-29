use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Default quiet window (`2,000 ms`) after foreground activity before scavenging resumes.
pub const DEFAULT_IDLE_QUIET_WINDOW_MS: u64 = 2_000;

type ClockFn = dyn Fn() -> u64 + Send + Sync;

struct TrackerInner {
    inflight_requests: AtomicUsize,
    last_active_ms: AtomicU64,
    has_seen_activity: AtomicBool,
    clock: Arc<ClockFn>,
}

impl TrackerInner {
    fn stamp_now(&self) {
        let now = (self.clock)();
        self.last_active_ms.fetch_max(now, Ordering::AcqRel);
        self.has_seen_activity.store(true, Ordering::Release);
    }
}

/// Lock-free tracker of active foreground proxy/MCP requests and last activity timestamp.
#[derive(Clone)]
pub struct ForegroundActivityTracker {
    inner: Arc<TrackerInner>,
}

impl std::fmt::Debug for ForegroundActivityTracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForegroundActivityTracker")
            .field("inflight_requests", &self.inflight_requests())
            .field("last_active_ms", &self.last_active_ms())
            .finish_non_exhaustive()
    }
}

impl Default for ForegroundActivityTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ForegroundActivityTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(Arc::new(system_epoch_ms))
    }

    #[must_use]
    pub fn with_clock(clock: Arc<ClockFn>) -> Self {
        Self {
            inner: Arc::new(TrackerInner {
                inflight_requests: AtomicUsize::new(0),
                last_active_ms: AtomicU64::new(0),
                has_seen_activity: AtomicBool::new(false),
                clock,
            }),
        }
    }

    /// Enters a foreground request scope, incrementing `inflight_requests` and stamping `last_active_ms`
    /// both immediately and when the returned [`ForegroundLoadGuard`] drops.
    #[must_use]
    pub fn enter_foreground(&self) -> ForegroundLoadGuard {
        self.inner.inflight_requests.fetch_add(1, Ordering::AcqRel);
        self.inner.stamp_now();
        ForegroundLoadGuard {
            inner: Arc::clone(&self.inner),
        }
    }

    #[must_use]
    pub fn inflight_requests(&self) -> usize {
        self.inner.inflight_requests.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn last_active_ms(&self) -> u64 {
        self.inner.last_active_ms.load(Ordering::Acquire)
    }

    /// Reads the current Unix epoch timestamp in milliseconds from the tracker's clock.
    #[must_use]
    pub fn now_ms(&self) -> u64 {
        (self.inner.clock)()
    }

    /// Reads the current Unix epoch timestamp as `i64` milliseconds from the tracker's clock.
    #[must_use]
    pub fn now_ms_i64(&self) -> i64 {
        i64::try_from(self.now_ms()).unwrap_or(i64::MAX)
    }

    #[must_use]
    pub(crate) fn has_seen_activity(&self) -> bool {
        self.inner.has_seen_activity.load(Ordering::Acquire)
    }
}

/// Owned `'static` RAII guard keeping `inflight_requests > 0` across sync and streaming lifecycles.
pub struct ForegroundLoadGuard {
    inner: Arc<TrackerInner>,
}

impl std::fmt::Debug for ForegroundLoadGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForegroundLoadGuard")
            .finish_non_exhaustive()
    }
}

impl Drop for ForegroundLoadGuard {
    fn drop(&mut self) {
        self.inner.stamp_now();
        self.inner.inflight_requests.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Idle-backoff policy governing when `Scavenger Bot` cycles may execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScavengerPolicy {
    pub idle_quiet_window_ms: u64,
}

impl Default for ScavengerPolicy {
    fn default() -> Self {
        Self::new(DEFAULT_IDLE_QUIET_WINDOW_MS)
    }
}

impl ScavengerPolicy {
    #[must_use]
    pub const fn new(idle_quiet_window_ms: u64) -> Self {
        Self {
            idle_quiet_window_ms,
        }
    }

    /// Returns `false` whenever `inflight_requests > 0` or `now_ms - last_active_ms < idle_quiet_window_ms`.
    #[must_use]
    pub fn can_scavenge(&self, tracker: &ForegroundActivityTracker, now_ms: u64) -> bool {
        if tracker.inflight_requests() > 0 {
            return false;
        }
        if !tracker.has_seen_activity() {
            return true;
        }
        now_ms.saturating_sub(tracker.last_active_ms()) >= self.idle_quiet_window_ms
    }
}

pub(crate) fn system_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
