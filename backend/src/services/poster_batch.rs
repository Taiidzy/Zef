//! Progress tracking for background episode-poster regeneration.
//!
//! One poster = one FFmpeg invocation. Running that loop inside the HTTP
//! handler made large series hold the request open until the reverse proxy
//! gave up (504) while the UI spun forever, so the batch runs in a spawned
//! task and the client polls the counters kept here.
//!
//! State is in memory only: a server restart simply means the next click
//! starts a fresh batch, which is safe because every episode is regenerated
//! from its own video file.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A batch untouched for longer than this is considered dead (its task
/// panicked or hung) and may be replaced — otherwise a single panic would
/// lock the endpoint for the lifetime of the process.
const STALE_AFTER: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Serialize, Default)]
pub struct PosterBatch {
    pub running: bool,
    /// Episodes that will be attempted (already-posted ones excluded).
    pub total: usize,
    /// Episodes finished so far, successes and failures alike.
    pub done: usize,
    /// Episodes that already had a poster and were left untouched.
    pub skipped: usize,
    /// `episode_id: error` for every failure.
    pub failed: Vec<String>,
    #[serde(skip)]
    updated_at: Option<Instant>,
    /// Identifies the task allowed to write into this batch; a replaced
    /// (stale) batch's task can no longer corrupt the new one's counters.
    #[serde(skip)]
    token: u64,
}

#[derive(Default)]
pub struct PosterBatches {
    inner: Mutex<HashMap<String, PosterBatch>>,
    next_token: AtomicU64,
}

impl PosterBatches {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, PosterBatch>> {
        // A poisoned map would mean a panic while a counter was being
        // written; the data itself stays usable, so recover instead of
        // making every later request panic too.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register a new batch for `series_id` and return the token its task
    /// must present when reporting progress. Returns `None` when a live
    /// batch is already running for this series.
    pub fn begin(&self, series_id: &str, total: usize, skipped: usize) -> Option<u64> {
        let mut map = self.lock();
        if let Some(current) = map.get(series_id)
            && current.running
            && current.updated_at.is_some_and(|t| t.elapsed() < STALE_AFTER)
        {
            return None;
        }
        let token = self.next_token.fetch_add(1, Ordering::Relaxed) + 1;
        map.insert(
            series_id.to_string(),
            PosterBatch {
                running: true,
                total,
                skipped,
                updated_at: Some(Instant::now()),
                token,
                ..Default::default()
            },
        );
        Some(token)
    }

    /// Record one finished episode. Ignored when the batch was replaced.
    pub fn record(&self, series_id: &str, token: u64, failure: Option<String>) {
        let mut map = self.lock();
        let Some(batch) = map.get_mut(series_id) else { return };
        if batch.token != token || !batch.running {
            return;
        }
        batch.done += 1;
        if let Some(err) = failure {
            batch.failed.push(err);
        }
        batch.updated_at = Some(Instant::now());
    }

    /// Mark the batch complete. Ignored when the batch was replaced.
    pub fn finish(&self, series_id: &str, token: u64) {
        let mut map = self.lock();
        if let Some(batch) = map.get_mut(series_id)
            && batch.token == token
        {
            batch.running = false;
            batch.updated_at = Some(Instant::now());
        }
    }

    /// Snapshot for the status endpoint. An absent series reads as an
    /// idle, empty batch, which is exactly what a client that never
    /// started one should see.
    pub fn get(&self, series_id: &str) -> PosterBatch {
        self.lock()
            .get(series_id)
            .cloned()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn age(mut batch: PosterBatch, by: Duration) -> PosterBatch {
        batch.updated_at = batch.updated_at.map(|t| t - by);
        batch
    }

    #[test]
    fn a_live_batch_is_not_started_twice_and_can_be_restarted_after_finishing() {
        let batches = PosterBatches::default();
        let token = batches.begin("s1", 3, 1).expect("first batch starts");
        assert!(
            batches.begin("s1", 3, 1).is_none(),
            "a running batch must refuse a second one"
        );
        assert!(
            batches.begin("s2", 2, 0).is_some(),
            "another series must be independent"
        );

        batches.record("s1", token, None);
        batches.finish("s1", token);

        let state = batches.get("s1");
        assert!(!state.running);
        assert_eq!((state.total, state.done, state.skipped), (3, 1, 1));
        assert!(
            batches.begin("s1", 3, 1).is_some(),
            "a finished batch must be restartable"
        );
    }

    #[test]
    fn a_stale_batch_is_replaced_and_its_task_can_no_longer_write() {
        let batches = PosterBatches::default();
        let stale = batches.begin("s", 5, 0).expect("first batch starts");
        {
            let mut map = batches.lock();
            let current = map.get_mut("s").expect("batch exists");
            *current = age(current.clone(), STALE_AFTER + Duration::from_secs(1));
        }

        let fresh = batches
            .begin("s", 5, 0)
            .expect("a batch untouched for longer than STALE_AFTER must be replaceable");
        assert_ne!(stale, fresh, "the replacement must carry a new token");

        // The old task wakes up and reports into what is now a dead batch.
        batches.record("s", stale, Some("ep: boom".into()));
        batches.finish("s", stale);

        let state = batches.get("s");
        assert!(state.running, "the replaced task must not finish the new batch");
        assert_eq!(state.done, 0, "the replaced task must not count into it");

        batches.record("s", fresh, None);
        assert_eq!(batches.get("s").done, 1, "the new task reports normally");
    }

    #[test]
    fn failures_are_collected_and_an_unknown_series_reads_as_idle() {
        let batches = PosterBatches::default();
        assert!(!batches.get("never-seen").running);

        let token = batches.begin("s", 2, 0).expect("starts");
        batches.record("s", token, Some("e1: no such file".into()));
        batches.record("s", token, None);
        batches.finish("s", token);

        let state = batches.get("s");
        assert!(!state.running);
        assert_eq!(state.done, 2);
        assert_eq!(state.failed, vec!["e1: no such file".to_string()]);
    }
}
