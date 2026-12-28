//! The bounded, non-blocking match writer (T6.1, STO-6, PLAN 1.7).
//!
//! A finished match is handed here by the lobby host and never awaited: the
//! engine actor's `MatchFinished` is copied into a bounded queue with `try_send`
//! and one background task does the database work. A failing database therefore
//! never touches a running match, and a report that is already queued is retried
//! with backoff until it is stored (STO-6).
//!
//! The queue is bounded for the same reason the mail queue is: a database outage
//! must not grow memory without bound. When it is full the report is dropped with
//! a structured error log naming the match, and [`MatchWriter::pending`] stays at
//! the cap — the signal a readiness check reads (PLAN 1.7 "`/readyz` not ready if
//! the queue is over a limit").

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use tokio::sync::mpsc;

use super::pg::PgStore;
use superminigames_engine::report::MatchReport;

/// Queue depth: 256 finished matches waiting for the database (STO-6).
pub const MATCH_QUEUE_CAPACITY: usize = 256;

/// Backlog at which the process stops reporting itself ready (PLAN 1.7).
///
/// Half the queue: a purely transient hiccup still fills a few slots without
/// pulling the instance out of a load balancer, while a database that has stayed
/// down long enough to half-fill the queue is not a healthy replica.
pub const READY_QUEUE_LIMIT: usize = MATCH_QUEUE_CAPACITY / 2;

/// First retry delay after a failed write (STO-6).
const RETRY_START: Duration = Duration::from_millis(100);

/// Longest retry delay; a database that is down for minutes is retried this
/// slowly but never abandoned.
const RETRY_MAX: Duration = Duration::from_secs(30);

/// One finished match with the two server timestamps STO-2 requires.
///
/// The engine's [`MatchReport`] carries no time (it is engine-internal and has
/// no `SystemTime`), so the lobby host records the UTC instant it saw
/// `PhaseChanged(Starting)` and the instant the report arrived.
#[derive(Clone, Debug)]
pub struct FinishedMatch {
    /// The engine's report, exactly as published (STO-2).
    pub report: MatchReport,
    /// Server UTC instant of `PhaseChanged(Starting)`.
    pub started_at: DateTime<Utc>,
    /// Server UTC instant of `MatchFinished`.
    pub ended_at: DateTime<Utc>,
}

/// The enqueue side of the match writer (T6.1).
#[derive(Clone, Debug)]
pub struct MatchWriter {
    sender: mpsc::Sender<FinishedMatch>,
    pending: Arc<AtomicUsize>,
}

impl MatchWriter {
    /// Queues `finished` without waiting (STO-6).
    ///
    /// Returns `false` when the queue is full, which the caller logs: a full
    /// queue means the database has been unreachable long enough to back up, and
    /// nothing in the match path may block on it.
    pub fn try_send(&self, finished: FinishedMatch) -> bool {
        // Counted before the send so a report in flight is visible to
        // `pending`, and undone when the channel refuses it.
        self.pending.fetch_add(1, Ordering::Relaxed);
        if self.sender.try_send(finished).is_ok() {
            true
        } else {
            self.pending.fetch_sub(1, Ordering::Relaxed);
            false
        }
    }

    /// How many reports are queued or being written (readiness, PLAN 1.7).
    pub fn pending(&self) -> usize {
        self.pending.load(Ordering::Relaxed)
    }
}

/// Start the one background writer task and return the enqueue side.
///
/// The task ends when every [`MatchWriter`] clone is dropped, so it does not
/// outlive the server's state.
pub fn spawn(pool: PgPool) -> MatchWriter {
    let (sender, mut receiver) = mpsc::channel::<FinishedMatch>(MATCH_QUEUE_CAPACITY);
    let pending = Arc::new(AtomicUsize::new(0));
    let counters = Arc::clone(&pending);
    let store = PgStore::new(pool);
    tokio::spawn(async move {
        while let Some(finished) = receiver.recv().await {
            write(&store, &finished).await;
            counters.fetch_sub(1, Ordering::Relaxed);
        }
    });
    MatchWriter { sender, pending }
}

/// Stores one match, retrying with backoff until the database accepts it.
///
/// Only a report the database will never accept is abandoned: a constraint or
/// decoding failure is a bug in this server, not an outage, and retrying it
/// forever would block every later report.
async fn write(store: &PgStore, finished: &FinishedMatch) {
    let mut backoff = RETRY_START;
    loop {
        match store.store_match(finished).await {
            Ok(()) => return,
            Err(error) if is_permanent(&error) => {
                // STO-6: logged, never fatal. The match itself already ended.
                tracing::error!(
                    %error,
                    match_id = %finished.report.match_id.0,
                    lobby_id = %finished.report.lobby_id.0,
                    "match report was rejected by the database and is dropped"
                );
                return;
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    match_id = %finished.report.match_id.0,
                    lobby_id = %finished.report.lobby_id.0,
                    retry_in_ms = backoff.as_millis() as u64,
                    "match report could not be stored; retrying"
                );
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(RETRY_MAX);
            }
        }
    }
}

/// Whether the database will reject this report no matter how often it is sent.
///
/// Only failures that describe the report itself are permanent: a constraint or
/// data error (SQLSTATE class 22/23) or an undefined object (class 42) fails
/// identically on every retry. Everything else — a serialization failure, a
/// deadlock, too many clients, a statement timeout, a server shutting down — is
/// transient, and STO-6 wants the report retried rather than dropped.
///
/// An error that carries no SQLSTATE at all (a refused connection, a protocol
/// error) is retried for the same reason.
fn is_permanent(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Encode(_) | sqlx::Error::Decode(_) => true,
        sqlx::Error::Database(database) => database
            .code()
            .is_some_and(|code| matches!(code.get(..2), Some("22" | "23" | "42"))),
        _ => false,
    }
}
