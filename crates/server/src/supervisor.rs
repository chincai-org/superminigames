//! Admission control and task supervision (PERF-7, SEC-17, PLAN 1.7, T3.2).
//!
//! [`Supervisor::try_admit`] bounds the number of live matches; the returned
//! [`Admission`] guard releases the slot when it is dropped. [`Supervisor::spawn`]
//! runs a future, isolates a panic and records it, so one bad lobby cannot take
//! the process down (PLAN 1.7). T3.5 builds the real lobby host on top of this.

use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::FutureExt;
use tokio::task::JoinHandle;

use crate::metrics::Metrics;

/// Why admission was refused (PERF-7, SEC-17).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AdmissionError {
    /// Live matches reached the configured limit (PERF-7).
    #[error("the server is at its live-match limit")]
    Busy,
}

/// Admission control and panic isolation (PLAN 1.7, PERF-7, SEC-17).
#[derive(Debug)]
pub struct Supervisor {
    max_live_matches: usize,
    live: AtomicUsize,
    metrics: Arc<Metrics>,
}

impl Supervisor {
    /// Create a supervisor for `max_live_matches` concurrent matches.
    pub fn new(max_live_matches: usize, metrics: Arc<Metrics>) -> Self {
        Self {
            max_live_matches,
            live: AtomicUsize::new(0),
            metrics,
        }
    }

    /// The metric set this supervisor publishes to (OBS-3).
    ///
    /// The lobby host records the LAT-2 tick latency, and the supervisor is the
    /// one place a live server keeps the registry, so the host reaches it here
    /// instead of taking a second handle.
    pub fn metrics(&self) -> &Arc<Metrics> {
        &self.metrics
    }
    pub fn max_live_matches(&self) -> usize {
        self.max_live_matches
    }

    /// The number of matches currently admitted.
    pub fn live_matches(&self) -> usize {
        self.live.load(Ordering::Acquire)
    }

    /// `true` when the live-match count has reached the limit (PLAN 8.3).
    pub fn is_at_capacity(&self) -> bool {
        self.live_matches() >= self.max_live_matches
    }

    /// Admit one new live match, or refuse with [`AdmissionError::Busy`]
    /// instead of degrading running matches (PERF-7, SEC-17).
    pub fn try_admit(self: &Arc<Self>) -> Result<Admission, AdmissionError> {
        let previous = self.live.fetch_add(1, Ordering::AcqRel);
        if previous >= self.max_live_matches {
            self.live.fetch_sub(1, Ordering::AcqRel);
            self.publish_live_matches();
            return Err(AdmissionError::Busy);
        }
        self.publish_live_matches();
        Ok(Admission {
            supervisor: Arc::clone(self),
        })
    }

    /// Spawn a task under supervision: a panic is isolated and counted
    /// (PLAN 1.7).
    pub fn spawn<F>(&self, future: F) -> JoinHandle<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let metrics = Arc::clone(&self.metrics);
        tokio::spawn(async move {
            if AssertUnwindSafe(future).catch_unwind().await.is_err() {
                metrics.task_panicked();
                tracing::error!("supervised task panicked and was isolated");
            }
        })
    }

    /// Publish the authoritative count to the `smg_live_matches` gauge.
    ///
    /// The gauge is set from the atomic's current value rather than from the
    /// `fetch_add`/`fetch_sub` result, so concurrent admits and drops cannot
    /// leave it out of step with [`Supervisor::live_matches`].
    fn publish_live_matches(&self) {
        self.metrics
            .set_live_matches(self.live.load(Ordering::Acquire) as u64);
    }
}

/// A live match's admission guard; dropping it frees the slot (PERF-7).
#[derive(Debug)]
pub struct Admission {
    supervisor: Arc<Supervisor>,
}

impl Drop for Admission {
    fn drop(&mut self) {
        self.supervisor.live.fetch_sub(1, Ordering::AcqRel);
        self.supervisor.publish_live_matches();
    }
}
