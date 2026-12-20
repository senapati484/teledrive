//! Pure scheduling decisions. Timestamps are Unix milliseconds.
use crate::backup::{RunSummary, Status};
use serde::{Deserialize, Serialize};
const MIN: u64 = 60_000;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DueInput {
    pub now: u64,
    pub last_success_at: Option<u64>,
    pub last_attempt_at: Option<u64>,
    pub last_result: Option<RunSummary>,
    pub schedule_enabled_at: Option<u64>,
    pub interval_minutes: Option<u64>,
}
/// None = off, 0 = on-change with six-hour full-scan catchup, positive = timer.
pub fn effective_interval(minutes: Option<u64>) -> Option<u64> {
    minutes.map(|m| if m == 0 { 360 } else { m })
}
pub fn is_due(i: &DueInput) -> bool {
    let Some(interval) = effective_interval(i.interval_minutes).map(|m| m.saturating_mul(MIN))
    else {
        return false;
    };
    let age = i.last_attempt_at.map(|t| i.now.saturating_sub(t));
    if i.last_result
        .as_ref()
        .is_some_and(|r| r.status == Status::Partial && r.failed > 0)
        && age.is_some_and(|t| t >= 60 * MIN)
        && 60 * MIN < interval
    {
        return true;
    }
    let anchor = i
        .last_success_at
        .unwrap_or(0)
        .max(i.schedule_enabled_at.unwrap_or(i.now));
    i.now.saturating_sub(anchor) >= interval
        && !(age.is_some_and(|t| t < 30 * MIN)
            && i.last_result
                .as_ref()
                .is_some_and(|r| matches!(r.status, Status::Failed | Status::Cancelled)))
}
pub fn retry_delay_ms(attempt: usize) -> u64 {
    [1, 5, 15, 60][attempt.min(3)] * MIN
}
pub fn should_retry(r: &RunSummary) -> bool {
    r.status == Status::Failed || r.status == Status::Partial && r.failed > 0
}
/// Queue state for a platform directory watcher. Dates are supplied by the host; no polling thread.
#[derive(Debug, Default)]
pub struct WatchQueue {
    dirty: std::collections::BTreeSet<String>,
    full: bool,
    wake: Option<u64>,
    failures: usize,
    retrying: bool,
    running: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub paths: Vec<String>,
    pub rescan: bool,
}
impl WatchQueue {
    pub fn changed(&mut self, now: u64, path: Option<String>) {
        if let Some(p) = path {
            self.dirty.insert(p);
        } else {
            self.full = true;
        }
        if !self.retrying {
            self.wake = Some(now.saturating_add(3000));
        }
    }
    pub fn take_due(&mut self, now: u64, ready: bool) -> Option<Batch> {
        if !ready || self.running || !self.wake.is_some_and(|t| t <= now) {
            return None;
        }
        self.wake = None;
        self.running = true;
        self.retrying = false;
        Some(Batch {
            paths: std::mem::take(&mut self.dirty).into_iter().collect(),
            rescan: std::mem::take(&mut self.full),
        })
    }
    pub fn finish(&mut self, now: u64, batch: Batch, r: &RunSummary) {
        self.running = false;
        if should_retry(r) {
            self.dirty.extend(batch.paths);
            self.full |= batch.rescan;
            self.wake = Some(now.saturating_add(retry_delay_ms(self.failures)));
            self.failures = self.failures.saturating_add(1);
            self.retrying = true;
        } else {
            self.failures = 0;
            self.retrying = false;
        }
    }
    pub fn next_wake(&self) -> Option<u64> {
        self.wake
    }
}
