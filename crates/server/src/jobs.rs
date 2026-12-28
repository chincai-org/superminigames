//! The daily retention job (T6.4, PLAN 2.4, SEC-14, STO-7).
//!
//! Nothing here runs on a request path. One task sleeps for a day and then
//! removes what SEC-14 says must not be kept: dead sessions, expired tokens,
//! accounts that never confirmed their address, and replay logs older than 30
//! days. Each delete is a single statement so a slow table cannot hold a
//! transaction open across the whole purge, and one failing step is logged and
//! skipped rather than stopping the rest.

use std::time::Duration;

use crate::storage::PgStore;

/// How often the retention sweep runs (PLAN 2.4: "a daily job").
pub const RETENTION_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// What one sweep removed, for the log line (SEC-14).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Purged {
    /// Sessions that had expired or been revoked.
    pub sessions: u64,
    /// Verification and reset tokens past their deadline.
    pub email_tokens: u64,
    /// Accounts whose address was never confirmed inside 24 hours.
    pub pending_accounts: u64,
    /// Replay logs of matches that ended more than 30 days ago (STO-7).
    pub replays: u64,
}

/// Run one sweep now, returning what was removed (SEC-14, PLAN 2.4).
///
/// Every step is attempted even when an earlier one failed, because the limits
/// are independent: a broken session table must not also delay the replay purge
/// that STO-7 promises.
pub async fn purge_once(store: &PgStore) -> Purged {
    let mut purged = Purged::default();

    match store.purge_dead_sessions().await {
        Ok(count) => purged.sessions = count,
        Err(error) => tracing::error!(%error, "retention: sessions could not be purged"),
    }
    match store.purge_expired_email_tokens().await {
        Ok(count) => purged.email_tokens = count,
        Err(error) => tracing::error!(%error, "retention: email tokens could not be purged"),
    }
    match store.purge_pending_accounts().await {
        Ok(count) => purged.pending_accounts = count,
        Err(error) => tracing::error!(%error, "retention: pending accounts could not be purged"),
    }
    match store.purge_old_replays().await {
        Ok(count) => purged.replays = count,
        Err(error) => tracing::error!(%error, "retention: old replay logs could not be purged"),
    }

    tracing::info!(
        sessions = purged.sessions,
        email_tokens = purged.email_tokens,
        pending_accounts = purged.pending_accounts,
        replays = purged.replays,
        "retention sweep finished"
    );
    purged
}

/// Delete one account, keeping its matches as unnamed seats (SEC-14, PLAN 2.4).
///
/// The anonymising `UPDATE` and the row deletions are one transaction in
/// [`PgStore::delete_account`], so there is no window where the account is gone
/// but its history still names it.
pub async fn delete_account(store: &PgStore, account_id: uuid::Uuid) -> Result<(), sqlx::Error> {
    store.delete_account(account_id).await
}

/// Spawn the daily sweep on this runtime (PLAN 2.4).
///
/// The task is detached on purpose: nothing waits for a retention run, and a
/// failure is a log line rather than a reason to stop the server. The first
/// sweep waits one interval, because the startup path must not spend time on
/// maintenance before the listeners are serving.
pub fn spawn(store: PgStore) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(RETENTION_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first tick of a `tokio` interval fires immediately; the first real
        // sweep has to wait a whole interval.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let _ = purge_once(&store).await;
        }
    });
}
