//! Persistence: accounts, sessions and (T6.1) match results (PLAN 2.3, SEC-11).
//!
//! [`pg`] holds the PostgreSQL store; [`queue`] is the bounded writer of T6.1 and
//! [`replay`] the seat-based replay payload that writer stores (STO-3, STO-7),
//! and [`load`] the pure row-to-report mapping (STO-8).

use chrono::{DateTime, Utc};
use superminigames_core::ids::PlayerId;
use uuid::Uuid;

pub mod load;
pub mod pg;
pub mod queue;
pub mod replay;

pub use load::{LoadError, MatchRow, PlayerRow, RoundResultRow, RoundRow, StoredMatch};
pub use pg::{
    Account, EmailToken, MatchDetailRow, MatchHistoryRow, MatchRankRow, MatchRoundResultRow,
    MatchRoundRow, NewAccount, NewEmailToken, NewSession, PgStore, Session, SessionWithAccount,
    StoredReplayRow,
};
pub use queue::{FinishedMatch, MatchWriter};
pub use replay::{REPLAY_FORMAT, ReplayCodecError, StoredInput, StoredReplay};

/// How many pooled connections the server keeps per process.
///
/// PLAN 8.1 does not fix a number. The server waits on the database only on the
/// auth routes, so a small pool is enough and keeps the connection count bounded
/// (SEC-17).
pub const DEFAULT_MAX_CONNECTIONS: u32 = 10;

/// Every persistence operation the server performs (STO-1, STO-8).
///
/// STO-1 puts persistence behind one seam: no handler, engine, lobby or game
/// crate opens a connection, and the only SQL in the workspace is the
/// implementation of this trait in [`pg`]. Keeping the surface a trait means the
/// seam is a type, not a convention: a caller that needs stored data asks for
/// `impl Storage`, and a test can answer without a database.
///
/// The methods are the storage vocabulary, not a query list: one call is one
/// fact the server keeps. Auth calls return the row they read (or `None`), and a
/// match call returns the report STO-2 wrote, so a caller never sees a column.
///
/// Nothing here is object-safe on purpose: the futures are `impl Future`, so
/// `&dyn Storage` is not a thing and the server keeps paying static dispatch.
// The `async_fn_in_trait` warning asks for an explicit `Send` bound on every
// returned future. `PgStore`'s futures are `Send`, but nothing awaits a
// `Storage` method through a generic parameter yet, so declaring the bound now
// would only add noise to the one implementation that exists.
#[allow(async_fn_in_trait)]
pub trait Storage {
    /// Insert one account row (SEC-2).
    async fn create_account(&self, new: &NewAccount) -> Result<(), sqlx::Error>;
    /// The account with this username, case-insensitively (SEC-19).
    async fn account_by_username(&self, username: &str) -> Result<Option<Account>, sqlx::Error>;
    /// The account with this id.
    async fn account_by_id(&self, account_id: Uuid) -> Result<Option<Account>, sqlx::Error>;
    /// The account with this email, case-insensitively (SEC-19).
    async fn account_by_email(&self, email: &str) -> Result<Option<Account>, sqlx::Error>;
    /// Replace the Argon2id hash of an account (SEC-2).
    async fn set_password_hash(
        &self,
        account_id: Uuid,
        password_hash: &str,
    ) -> Result<(), sqlx::Error>;
    /// Mark an address confirmed, which is what makes an account able to log in
    /// (SEC-19).
    async fn mark_email_verified(&self, account_id: Uuid) -> Result<(), sqlx::Error>;
    /// Delete an account and anonymize the seats it held (SEC-14).
    async fn delete_account(&self, account_id: Uuid) -> Result<(), sqlx::Error>;

    /// Insert one session row (SEC-11).
    async fn insert_session(&self, new: &NewSession) -> Result<(), sqlx::Error>;
    /// The live session with this token hash, and its account.
    async fn session_by_token_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<SessionWithAccount>, sqlx::Error>;
    /// Record that a session was used, if it is stale enough to be worth a write.
    async fn touch_session(
        &self,
        session_id: Uuid,
        stale_before: DateTime<Utc>,
    ) -> Result<(), sqlx::Error>;
    /// Revoke one session.
    async fn revoke_session(&self, session_id: Uuid) -> Result<(), sqlx::Error>;
    /// Revoke every session of an account.
    async fn revoke_all_sessions(&self, account_id: Uuid) -> Result<(), sqlx::Error>;
    /// Revoke every session of an account except the caller's (SEC-13).
    async fn revoke_other_sessions(
        &self,
        account_id: Uuid,
        keep_session_id: Uuid,
    ) -> Result<(), sqlx::Error>;

    /// Insert one verification or reset token (SEC-21).
    async fn insert_email_token(&self, new: &NewEmailToken) -> Result<(), sqlx::Error>;
    /// The token with this hash, used or not.
    async fn email_token_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<EmailToken>, sqlx::Error>;
    /// Mark a token used; `false` means it was already spent.
    async fn consume_email_token(&self, id: Uuid) -> Result<bool, sqlx::Error>;
    /// Drop every token of one kind for an account.
    async fn delete_email_tokens(&self, account_id: Uuid, kind: &str) -> Result<(), sqlx::Error>;

    /// Write a finished match and its replay logs in one transaction (STO-2).
    async fn store_match(&self, finished: &FinishedMatch) -> Result<(), sqlx::Error>;
    /// Rebuild the report of a stored match (STO-8).
    async fn load_match(
        &self,
        match_id: Uuid,
    ) -> Result<Option<superminigames_engine::report::MatchReport>, sqlx::Error>;
    /// Read one stored replay row back (STO-7).
    async fn load_replay(
        &self,
        match_id: Uuid,
        round_index: u32,
    ) -> Result<Option<StoredReplayRow>, sqlx::Error>;
    /// The account ids seated in a match, by seat (SEC-14).
    async fn match_seats(&self, match_id: Uuid) -> Result<Vec<Option<PlayerId>>, sqlx::Error>;
    /// One page of an account's matches, newest first (PLAN 3.2).
    async fn player_matches(
        &self,
        player_id: Uuid,
        before: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<MatchHistoryRow>, sqlx::Error>;
    /// Whether an account played in a match (PLAN 3.2).
    async fn played_in_match(&self, match_id: Uuid, player_id: Uuid) -> Result<bool, sqlx::Error>;
    /// Everything one match detail response needs (PLAN 3.2).
    async fn match_detail(&self, match_id: Uuid) -> Result<Option<MatchDetailRow>, sqlx::Error>;

    /// Remove expired and revoked sessions (SEC-14).
    async fn purge_dead_sessions(&self) -> Result<u64, sqlx::Error>;
    /// Remove spent and expired tokens (SEC-14).
    async fn purge_expired_email_tokens(&self) -> Result<u64, sqlx::Error>;
    /// Remove accounts that never confirmed their address (SEC-14).
    async fn purge_pending_accounts(&self) -> Result<u64, sqlx::Error>;
    /// Remove replay logs older than the retention window (STO-7).
    async fn purge_old_replays(&self) -> Result<u64, sqlx::Error>;
}
