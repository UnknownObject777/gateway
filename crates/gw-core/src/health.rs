use std::collections::BTreeMap;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::TrackConfig;

/// Default consecutive failure count before tripping a `Compute Track` circuit to `Open`.
pub const DEFAULT_FAILURE_THRESHOLD: u32 = 3;
/// Default cooldown window in milliseconds (`30s`) while a circuit remains `Open`.
pub const DEFAULT_COOLDOWN_MS: u64 = 30_000;

/// Circuit breaker state for a single `Compute Track`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackCircuitState {
    Healthy,
    Degraded,
    Open,
}

/// Observable per-track health and circuit breaker state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackHealth {
    pub track_id: String,
    pub state: TrackCircuitState,
    pub configured: bool,
    pub consecutive_failures: u32,
    pub cooldown_until: Option<u64>,
    pub last_error_code: Option<u16>,
    pub total_requests: u64,
    pub failed_requests: u64,
    #[serde(default)]
    pub demoted: bool,
    #[serde(default)]
    pub priority_override: Option<u32>,
}

impl TrackHealth {
    #[must_use]
    pub fn new(track_id: impl Into<String>) -> Self {
        Self {
            track_id: track_id.into(),
            state: TrackCircuitState::Healthy,
            configured: true,
            consecutive_failures: 0,
            cooldown_until: None,
            last_error_code: None,
            total_requests: 0,
            failed_requests: 0,
            demoted: false,
            priority_override: None,
        }
    }
}

/// Thread-safe registry tracking health, circuit breaker cooldowns, and credential readiness per track.
#[derive(Debug)]
pub struct TrackHealthRegistry {
    tracks: RwLock<BTreeMap<String, TrackHealth>>,
    failure_threshold: u32,
    cooldown_ms: u64,
}

impl Default for TrackHealthRegistry {
    fn default() -> Self {
        Self::new(std::iter::empty::<String>())
    }
}

impl TrackHealthRegistry {
    #[must_use]
    pub fn new<I>(track_ids: I) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        Self::with_thresholds(track_ids, DEFAULT_FAILURE_THRESHOLD, DEFAULT_COOLDOWN_MS)
    }

    #[must_use]
    pub fn from_tracks(tracks: &[TrackConfig]) -> Self {
        Self::new(tracks.iter().map(|t| t.id.clone()))
    }

    #[must_use]
    pub fn with_thresholds<I>(track_ids: I, failure_threshold: u32, cooldown_ms: u64) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        let mut map = BTreeMap::new();
        for id in track_ids {
            map.entry(id.clone())
                .or_insert_with(|| TrackHealth::new(id));
        }
        Self {
            tracks: RwLock::new(map),
            failure_threshold: failure_threshold.max(1),
            cooldown_ms,
        }
    }

    /// Updates credential readiness for `track_id` (marking `configured = false` degrades cleanly without panic).
    pub fn set_configured(&self, track_id: &str, configured: bool) {
        if let Ok(mut guard) = self.tracks.write() {
            let entry = guard
                .entry(track_id.to_string())
                .or_insert_with(|| TrackHealth::new(track_id));
            entry.configured = configured;
        }
    }

    /// Records a successful upstream response on `track_id`, resetting any open/degraded circuit.
    pub fn record_success(&self, track_id: &str) {
        if let Ok(mut guard) = self.tracks.write() {
            let entry = guard
                .entry(track_id.to_string())
                .or_insert_with(|| TrackHealth::new(track_id));
            entry.total_requests += 1;
            entry.consecutive_failures = 0;
            entry.cooldown_until = None;
            entry.last_error_code = None;
            entry.state = TrackCircuitState::Healthy;
        }
    }

    /// Records an upstream failure (`429`, `5xx`, or transport error) using the system clock.
    pub fn record_failure(&self, track_id: &str, error_code: Option<u16>) {
        self.record_failure_at(track_id, error_code, unix_epoch_ms());
    }

    /// Records an upstream failure at an explicit epoch timestamp (milliseconds) for deterministic tests.
    pub fn record_failure_at(&self, track_id: &str, error_code: Option<u16>, now_ms: u64) {
        if let Ok(mut guard) = self.tracks.write() {
            let entry = guard
                .entry(track_id.to_string())
                .or_insert_with(|| TrackHealth::new(track_id));
            entry.total_requests += 1;
            entry.failed_requests += 1;
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            entry.last_error_code = error_code;
            if entry.consecutive_failures >= self.failure_threshold
                || entry.state == TrackCircuitState::Open
            {
                entry.state = TrackCircuitState::Open;
                entry.cooldown_until = Some(now_ms.saturating_add(self.cooldown_ms));
            } else {
                entry.state = TrackCircuitState::Degraded;
            }
        }
    }

    /// Immediately trips `track_id` to `TrackCircuitState::Open` in a single step (e.g. failed Canary Probe).
    pub fn trip_open_at(&self, track_id: &str, error_code: Option<u16>, now_ms: u64) {
        if let Ok(mut guard) = self.tracks.write() {
            let entry = guard
                .entry(track_id.to_string())
                .or_insert_with(|| TrackHealth::new(track_id));
            entry.total_requests += 1;
            entry.failed_requests += 1;
            entry.consecutive_failures = entry
                .consecutive_failures
                .saturating_add(1)
                .max(self.failure_threshold);
            entry.last_error_code = error_code;
            entry.state = TrackCircuitState::Open;
            entry.cooldown_until = Some(now_ms.saturating_add(self.cooldown_ms));
        }
    }

    /// Applies an approved `route_policy` priority override and demotion flag to `track_id`.
    pub fn apply_route_override(
        &self,
        track_id: &str,
        priority_override: Option<u32>,
        demoted: bool,
    ) {
        if let Ok(mut guard) = self.tracks.write() {
            let entry = guard
                .entry(track_id.to_string())
                .or_insert_with(|| TrackHealth::new(track_id));
            entry.priority_override = priority_override;
            entry.demoted = demoted;
        }
    }

    /// Atomically reconciles all persisted `route_policy` overrides, clearing `priority_override`
    /// and `demoted` on registered tracks absent from `overrides` while preserving live circuit state.
    pub fn reconcile_route_overrides<I>(&self, overrides: I)
    where
        I: IntoIterator<Item = (String, Option<u32>, bool)>,
    {
        if let Ok(mut guard) = self.tracks.write() {
            for entry in guard.values_mut() {
                entry.priority_override = None;
                entry.demoted = false;
            }
            for (track_id, priority_override, demoted) in overrides {
                let entry = guard
                    .entry(track_id.clone())
                    .or_insert_with(|| TrackHealth::new(track_id));
                entry.priority_override = priority_override;
                entry.demoted = demoted;
            }
        }
    }

    /// Checks whether `track_id` is configured and either healthy/degraded or past its cooldown window.
    #[must_use]
    pub fn is_available(&self, track_id: &str) -> bool {
        self.is_available_at(track_id, unix_epoch_ms())
    }

    /// Checks track availability at an explicit epoch timestamp (milliseconds).
    #[must_use]
    pub fn is_available_at(&self, track_id: &str, now_ms: u64) -> bool {
        let Ok(guard) = self.tracks.read() else {
            return false;
        };
        let Some(entry) = guard.get(track_id) else {
            return false;
        };
        if !entry.configured {
            return false;
        }
        match entry.state {
            TrackCircuitState::Healthy | TrackCircuitState::Degraded => true,
            TrackCircuitState::Open => entry
                .cooldown_until
                .is_some_and(|cooldown_until| now_ms >= cooldown_until),
        }
    }

    /// Returns a point-in-time snapshot of all registered tracks.
    #[must_use]
    pub fn snapshot(&self) -> Vec<TrackHealth> {
        let Ok(guard) = self.tracks.read() else {
            return Vec::new();
        };
        guard.values().cloned().collect()
    }

    /// Returns the health snapshot for a single track if registered.
    #[must_use]
    pub fn get(&self, track_id: &str) -> Option<TrackHealth> {
        let Ok(guard) = self.tracks.read() else {
            return None;
        };
        guard.get(track_id).cloned()
    }
}

fn unix_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
