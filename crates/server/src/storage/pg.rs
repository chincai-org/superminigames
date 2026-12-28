//! PostgreSQL access for accounts and sessions (T3.3, SEC-11, PLAN 2.3).
//!
//! Every statement here is a `sqlx` macro with bind parameters — never SQL built
//! from strings (SEC-11) — and the macros are compile-time checked, with the
//! offline metadata committed under `.sqlx/` (PLAN 7).
//!
//! `citext` columns are compared and inserted through `::text::citext` so the
//! bind parameter is typed `text`: `$1::citext` makes PostgreSQL report the
//! parameter as `citext`, which `sqlx` cannot bind. The explicit cast keeps the
//! case-insensitive comparison (SEC-19) *and* a bindable parameter.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use superminigames_core::config::GameFilterMode;
use superminigames_core::ids::PlayerId;
use superminigames_engine::report::{MatchReport, ReplayLog, RoundStatus, Standing};
use uuid::Uuid;

use super::Storage;
use super::load::{
    LoadError, MatchRow, PlayerRow, RoundResultRow, RoundRow, StoredMatch, match_report,
    reason_text, skip_reason_text, status_text,
};
use super::queue::FinishedMatch;
use super::replay::{REPLAY_FORMAT, ReplayCodecError, StoredReplay};
use crate::error::ServerError;

/// An account as the authentication layer needs it (SEC-2, SEC-6, SEC-14).
#[derive(Clone, Debug)]
pub struct Account {
    /// `accounts.id`.
    pub id: Uuid,
    /// `accounts.username`, decoded from `citext` (SEC-19).
    pub username: String,
    /// The Argon2id PHC string; never plaintext (SEC-2).
    pub password_hash: String,
    /// `accounts.email`, decoded from `citext`.
    pub email: String,
    /// `None` while the account is pending and cannot log in (SEC-19).
    pub email_verified_at: Option<DateTime<Utc>>,
}

impl Account {
    /// Whether the account may sign in (SEC-19).
    pub fn is_verified(&self) -> bool {
        self.email_verified_at.is_some()
    }
}

/// A live session row (SEC-6).
#[derive(Clone, Debug)]
pub struct Session {
    /// `sessions.id`.
    pub id: Uuid,
    /// The owning account.
    pub account_id: Uuid,
    /// Absolute expiry, 30 days after issue by default (SEC-6).
    pub expires_at: DateTime<Utc>,
    /// When the session was last seen; used to throttle `last_seen_at` writes.
    pub last_seen_at: DateTime<Utc>,
}

/// A session row joined with its account, as one login lookup returns it.
#[derive(Clone, Debug)]
pub struct SessionWithAccount {
    /// The session itself.
    pub session: Session,
    /// The account the session belongs to.
    pub account: Account,
}

/// The fields needed to create an account (T3.3 storage API, used by T3.8 too).
#[derive(Clone, Debug)]
pub struct NewAccount {
    /// The pre-generated account id.
    pub id: Uuid,
    /// The validated username (SEC-19).
    pub username: String,
    /// The Argon2id PHC string (SEC-2).
    pub password_hash: String,
    /// The lowercased, validated email (SEC-19).
    pub email: String,
    /// `Some(now)` for a test fixture, `None` for a pending registration.
    pub email_verified_at: Option<DateTime<Utc>>,
}

/// The fields needed to create a session (SEC-6).
#[derive(Clone, Debug)]
pub struct NewSession {
    /// The pre-generated session id.
    pub id: Uuid,
    /// The owning account.
    pub account_id: Uuid,
    /// The SHA-256 of the token; the raw token is never stored (SEC-6).
    pub token_hash: Vec<u8>,
    /// Absolute expiry.
    pub expires_at: DateTime<Utc>,
}

/// The fields needed to store a verification or reset token (SEC-19, SEC-20).
#[derive(Clone, Debug)]
pub struct NewEmailToken {
    /// The pre-generated token id.
    pub id: Uuid,
    /// The account the token belongs to.
    pub account_id: Uuid,
    /// `verify` or `reset` (`email_tokens.kind`).
    pub kind: String,
    /// The SHA-256 of the token; the raw token is never stored (SEC-19, SEC-20).
    pub token_hash: Vec<u8>,
    /// Absolute expiry: 24 hours for verify, 30 minutes for reset.
    pub expires_at: DateTime<Utc>,
}

/// A stored verification or reset token (SEC-19, SEC-20).
#[derive(Clone, Debug)]
pub struct EmailToken {
    /// `email_tokens.id`.
    pub id: Uuid,
    /// The owning account.
    pub account_id: Uuid,
    /// `verify` or `reset`.
    pub kind: String,
    /// When the token stops working.
    pub expires_at: DateTime<Utc>,
    /// `Some(now)` once the token has been redeemed; a used token is dead.
    pub used_at: Option<DateTime<Utc>>,
}

/// The account and session store (SEC-11).
#[derive(Clone, Debug)]
pub struct PgStore {
    pool: PgPool,
}

impl PgStore {
    /// Wrap an existing pool (`sqlx::test` hands tests a migrated database).
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Build a pool that connects on first use (PLAN 8.3).
    ///
    /// Nothing touches the network here, so `build_state` stays offline and a
    /// database outage is reported by the request that needs it rather than at
    /// startup; `/readyz` owns the reachability probe (T3.8).
    pub fn connect_lazy(database_url: &str, max_connections: u32) -> Result<Self, ServerError> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .connect_lazy(database_url)?;
        Ok(Self::new(pool))
    }

    /// The underlying pool, for the readiness probe and later tasks.
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Probe the database to prove a connection is usable (PLAN 8.3).
    ///
    /// Used by `/readyz` with a bounded timeout; `SELECT 1` is a literal with no
    /// input, so it is not SQL built from strings (SEC-11).
    pub async fn ping(&self) -> Result<(), sqlx::Error> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    /// Insert an account (SEC-2, SEC-19).
    ///
    /// A unique violation on `username` or `email` surfaces as a
    /// [`sqlx::Error`]; T3.8 maps it to `username_taken` or the generic `202`.
    ///
    /// SEC-19: the email is stored lowercased, at this single write path for the
    /// column, so every later caller inherits the rule instead of each having to
    /// remember it. The column is `citext`, so uniqueness is already
    /// case-insensitive; lowercasing keeps the *stored value* conforming too.
    pub async fn create_account(&self, new: &NewAccount) -> Result<(), sqlx::Error> {
        let email = new.email.to_lowercase();
        sqlx::query!(
            r#"INSERT INTO accounts (id, username, password_hash, email, email_verified_at)
               VALUES ($1, $2::text::citext, $3, $4::text::citext, $5)"#,
            new.id,
            new.username,
            new.password_hash,
            email,
            new.email_verified_at,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Look up an account by username, case-insensitively (SEC-5, SEC-19).
    pub async fn account_by_username(
        &self,
        username: &str,
    ) -> Result<Option<Account>, sqlx::Error> {
        let row = sqlx::query!(
            r#"SELECT id, username::text AS "username!", password_hash,
                      email::text AS "email!", email_verified_at
               FROM accounts
               WHERE username = $1::text::citext AND deleted_at IS NULL"#,
            username,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| Account {
            id: row.id,
            username: row.username,
            password_hash: row.password_hash,
            email: row.email,
            email_verified_at: row.email_verified_at,
        }))
    }

    /// Replace the stored password hash after a rehash or a password change
    /// (SEC-2, SEC-20, SEC-22).
    pub async fn set_password_hash(
        &self,
        account_id: Uuid,
        password_hash: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "UPDATE accounts SET password_hash = $2 WHERE id = $1",
            account_id,
            password_hash,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Store a new session (SEC-6).
    pub async fn insert_session(&self, new: &NewSession) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"INSERT INTO sessions (id, account_id, token_hash, expires_at)
               VALUES ($1, $2, $3, $4)"#,
            new.id,
            new.account_id,
            new.token_hash,
            new.expires_at,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Resolve a token hash to its live session and account (SEC-6).
    ///
    /// Expired and revoked sessions, and deleted accounts, are invisible to
    /// callers: one predicate here is the only place the rules live.
    pub async fn session_by_token_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<SessionWithAccount>, sqlx::Error> {
        let row = sqlx::query!(
            r#"SELECT s.id, s.account_id, s.expires_at, s.last_seen_at,
                      a.username::text AS "username!", a.password_hash,
                      a.email::text AS "email!", a.email_verified_at
               FROM sessions s
               JOIN accounts a ON a.id = s.account_id
               WHERE s.token_hash = $1
                 AND s.revoked_at IS NULL
                 AND s.expires_at > now()
                 AND a.deleted_at IS NULL"#,
            token_hash,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| SessionWithAccount {
            session: Session {
                id: row.id,
                account_id: row.account_id,
                expires_at: row.expires_at,
                last_seen_at: row.last_seen_at,
            },
            account: Account {
                id: row.account_id,
                username: row.username,
                password_hash: row.password_hash,
                email: row.email,
                email_verified_at: row.email_verified_at,
            },
        }))
    }

    /// Move `last_seen_at` forward, but only when it is already stale.
    ///
    /// The `WHERE` clause is what keeps a busy client from writing a row on
    /// every request (PERF-8): the caller passes `now - interval` and the
    /// statement becomes a no-op until the interval elapses.
    pub async fn touch_session(
        &self,
        session_id: Uuid,
        stale_before: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "UPDATE sessions SET last_seen_at = now() WHERE id = $1 AND last_seen_at < $2",
            session_id,
            stale_before,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Revoke one session, for `POST /api/v1/logout` (SEC-6).
    pub async fn revoke_session(&self, session_id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "UPDATE sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
            session_id,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Revoke every session of an account, for `POST /api/v1/logout-all`
    /// (SEC-6).
    pub async fn revoke_all_sessions(&self, account_id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"UPDATE sessions SET revoked_at = now()
               WHERE account_id = $1 AND revoked_at IS NULL"#,
            account_id,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Store a verification or reset token, hashed (SEC-19, SEC-20).
    pub async fn insert_email_token(&self, new: &NewEmailToken) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"INSERT INTO email_tokens (id, account_id, kind, token_hash, expires_at)
               VALUES ($1, $2, $3, $4, $5)"#,
            new.id,
            new.account_id,
            new.kind,
            new.token_hash,
            new.expires_at,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Resolve a token hash to its row, used or not (SEC-19, SEC-20).
    pub async fn email_token_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<EmailToken>, sqlx::Error> {
        let row = sqlx::query!(
            r#"SELECT id, account_id, kind, expires_at, used_at
               FROM email_tokens
               WHERE token_hash = $1"#,
            token_hash,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| EmailToken {
            id: row.id,
            account_id: row.account_id,
            kind: row.kind,
            expires_at: row.expires_at,
            used_at: row.used_at,
        }))
    }

    /// Redeem a token in one atomic statement (SEC-19, SEC-20).
    ///
    /// The `WHERE used_at IS NULL` predicate is the single-use rule: exactly
    /// one concurrent caller sees a row returned and may proceed.
    pub async fn consume_email_token(&self, id: Uuid) -> Result<bool, sqlx::Error> {
        let row = sqlx::query!(
            r#"UPDATE email_tokens SET used_at = now()
               WHERE id = $1 AND used_at IS NULL
               RETURNING id"#,
            id,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    /// Drop an account's live tokens of one `kind`.
    ///
    /// A new request invalidates older tokens by deleting them before it mints
    /// a new one (SEC-20), and a redeem clears the rest.
    pub async fn delete_email_tokens(
        &self,
        account_id: Uuid,
        kind: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "DELETE FROM email_tokens WHERE account_id = $1 AND kind = $2",
            account_id,
            kind,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Mark a pending account's email as confirmed (SEC-19).
    ///
    /// The idempotent `email_verified_at IS NULL` predicate means a second
    /// confirmation cannot rewrite the timestamp.
    pub async fn mark_email_verified(&self, account_id: Uuid) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"UPDATE accounts SET email_verified_at = now()
               WHERE id = $1 AND email_verified_at IS NULL"#,
            account_id,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Look up an account by id (SEC-20).
    pub async fn account_by_id(&self, account_id: Uuid) -> Result<Option<Account>, sqlx::Error> {
        let row = sqlx::query!(
            r#"SELECT id, username::text AS "username!", password_hash,
                      email::text AS "email!", email_verified_at
               FROM accounts
               WHERE id = $1 AND deleted_at IS NULL"#,
            account_id,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| Account {
            id: row.id,
            username: row.username,
            password_hash: row.password_hash,
            email: row.email,
            email_verified_at: row.email_verified_at,
        }))
    }

    /// Look up an account by email, case-insensitively (SEC-19, SEC-20).
    pub async fn account_by_email(&self, email: &str) -> Result<Option<Account>, sqlx::Error> {
        let row = sqlx::query!(
            r#"SELECT id, username::text AS "username!", password_hash,
                      email::text AS "email!", email_verified_at
               FROM accounts
               WHERE email = $1::text::citext AND deleted_at IS NULL"#,
            email,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| Account {
            id: row.id,
            username: row.username,
            password_hash: row.password_hash,
            email: row.email,
            email_verified_at: row.email_verified_at,
        }))
    }

    /// Revoke every session of an account except `keep_session_id` (SEC-22).
    ///
    /// `POST /password/change` uses this so the caller stays signed in while
    /// every other device is signed out.
    pub async fn revoke_other_sessions(
        &self,
        account_id: Uuid,
        keep_session_id: Uuid,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"UPDATE sessions SET revoked_at = now()
               WHERE account_id = $1 AND id <> $2 AND revoked_at IS NULL"#,
            account_id,
            keep_session_id,
        )
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Store one finished match in a single transaction (STO-2, STO-6, PLAN 2.3).
    ///
    /// `match_players` is written first because `round_results` references it, and
    /// every recorded round writes one `round_results` row per seat, skipped
    /// rounds included (PLAN 2.3). A replay row is written only for a round whose
    /// record carries a log, which the engine already gated on `record_replays`
    /// (STO-3); a log this module cannot encode is logged and skipped rather than
    /// failing the whole match, because replay logs are the one thing STO-8 does
    /// not round-trip.
    pub async fn store_match(&self, finished: &FinishedMatch) -> Result<(), sqlx::Error> {
        let report = &finished.report;
        let (filter_mode, filter_game_ids): (&str, Vec<String>) = match &report.config.filter {
            GameFilterMode::AllowList(games) => {
                ("allow", games.iter().map(|game| game.0.clone()).collect())
            }
            GameFilterMode::BanList(games) => {
                ("ban", games.iter().map(|game| game.0.clone()).collect())
            }
        };
        // FIN-1: the final ranking lists every seated player in seat order, so
        // its index is the `match_players.seat` every other row refers to.
        let seats: Vec<PlayerId> = report
            .final_ranking
            .iter()
            .map(|entry| entry.player)
            .collect();

        let mut transaction = self.pool.begin().await?;
        sqlx::query!(
            r#"INSERT INTO matches (id, lobby_id, seed, rounds, round_time_limit_secs,
                      max_absent_round_starts, filter_mode, filter_game_ids,
                      started_at, ended_at, ended_early)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)"#,
            report.match_id.0,
            report.lobby_id.0,
            // PLAN 2.3: a `u64` seed is stored as the same two's-complement bits.
            report.config.seed as i64,
            report.config.rounds as i16,
            report.config.round_time_limit_secs as i32,
            report.config.max_absent_round_starts as i16,
            filter_mode,
            &filter_game_ids[..],
            finished.started_at,
            finished.ended_at,
            report.ended_early,
        )
        .execute(&mut *transaction)
        .await?;

        for (seat, entry) in report.final_ranking.iter().enumerate() {
            sqlx::query!(
                r#"INSERT INTO match_players (match_id, seat, player_id, final_rank,
                          total_points, removed)
                   VALUES ($1, $2, $3, $4, $5, $6)"#,
                report.match_id.0,
                seat as i16,
                entry.player.0,
                entry.rank as i16,
                entry.total_points as i32,
                matches!(entry.standing, Standing::Removed),
            )
            .execute(&mut *transaction)
            .await?;
        }

        for record in &report.rounds {
            let skip_reason = match record.status {
                RoundStatus::Skipped(reason) => Some(skip_reason_text(reason)),
                RoundStatus::Scored | RoundStatus::Forfeit => None,
            };
            sqlx::query!(
                r#"INSERT INTO rounds (match_id, round_index, game_id, status, skip_reason,
                          attempts)
                   VALUES ($1, $2, $3, $4, $5, $6)"#,
                report.match_id.0,
                record.round_index as i16,
                record.game.as_ref().map(|game| game.0.clone()),
                status_text(record.status),
                skip_reason,
                record.attempts as i16,
            )
            .execute(&mut *transaction)
            .await?;

            for (seat, player) in seats.iter().enumerate() {
                let placement = record
                    .placements
                    .iter()
                    .find(|(placed, _, _)| placed == player);
                sqlx::query!(
                    r#"INSERT INTO round_results (match_id, round_index, seat, participated,
                              place, points, disqualification, forfeited, removed_this_round)
                       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
                    report.match_id.0,
                    record.round_index as i16,
                    seat as i16,
                    record.participants.contains(player),
                    placement.map(|(_, place, _)| *place as i16),
                    // The column CHECKs `BETWEEN 0 AND 12`; that bound is the
                    // two-player scoring table (SCR-6, `MAX_PLAYERS`), so a
                    // wider match would need a new migration, not a wider cast.
                    placement.map_or(0, |(_, _, points)| *points as i16),
                    record
                        .round_disqualified
                        .iter()
                        .find(|(removed, _)| removed == player)
                        .map(|(_, reason)| reason_text(*reason)),
                    record.forfeited.contains(player),
                    record.removed_this_round.contains(player),
                )
                .execute(&mut *transaction)
                .await?;
            }

            if let Some(log) = &record.replay {
                match encode_replay(log, &seats) {
                    Ok(bytes) => {
                        sqlx::query!(
                            r#"INSERT INTO replay_logs (match_id, round_index, game_id, game_seed,
                                      time_limit_ms, format, log)
                               VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
                            report.match_id.0,
                            record.round_index as i16,
                            log.game.0.clone(),
                            log.game_seed as i64,
                            log.time_limit_ms as i64,
                            REPLAY_FORMAT,
                            bytes,
                        )
                        .execute(&mut *transaction)
                        .await?;
                    }
                    Err(error) => tracing::warn!(
                        %error,
                        match_id = %report.match_id.0,
                        round_index = record.round_index,
                        "the replay log could not be encoded and is not stored"
                    ),
                }
            }
        }

        transaction.commit().await?;
        Ok(())
    }

    /// Load a match back into the `MatchReport` it was written from (STO-8).
    ///
    /// Replay logs are not restored (STO-8), so the rebuilt report always has
    /// `replay: None`; [`PgStore::load_replay`] reads one back on its own. A match
    /// whose accounts were deleted has no player ids left (PLAN 2.4) and therefore
    /// cannot be rebuilt — that is a `Decode` error, not an empty match.
    pub async fn load_match(&self, match_id: Uuid) -> Result<Option<MatchReport>, sqlx::Error> {
        // STO-1/STO-8: the statements live here and the row-to-report mapping
        // lives in `super::load`, which is pure and therefore fuzzable.
        let Some(row) = sqlx::query!(
            r#"SELECT id, lobby_id, seed, rounds, round_time_limit_secs,
                      max_absent_round_starts, filter_mode, filter_game_ids,
                      ended_early
               FROM matches
               WHERE id = $1"#,
            match_id,
        )
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };

        let player_rows = sqlx::query!(
            r#"SELECT seat, player_id, final_rank, total_points, removed
               FROM match_players
               WHERE match_id = $1
               ORDER BY seat"#,
            match_id,
        )
        .fetch_all(&self.pool)
        .await?;

        let round_rows = sqlx::query!(
            r#"SELECT round_index, game_id, status, skip_reason, attempts
               FROM rounds
               WHERE match_id = $1
               ORDER BY round_index"#,
            match_id,
        )
        .fetch_all(&self.pool)
        .await?;

        let mut rounds = Vec::with_capacity(round_rows.len());
        for round in round_rows {
            let result_rows = sqlx::query!(
                r#"SELECT seat, participated, place, points, disqualification, forfeited,
                          removed_this_round
                   FROM round_results
                   WHERE match_id = $1 AND round_index = $2
                   ORDER BY seat"#,
                match_id,
                round.round_index,
            )
            .fetch_all(&self.pool)
            .await?;

            rounds.push(RoundRow {
                round_index: round.round_index,
                game_id: round.game_id,
                status: round.status,
                skip_reason: round.skip_reason,
                attempts: round.attempts,
                results: result_rows
                    .into_iter()
                    .map(|result| RoundResultRow {
                        seat: result.seat,
                        participated: result.participated,
                        place: result.place,
                        points: result.points,
                        disqualification: result.disqualification,
                        forfeited: result.forfeited,
                        removed_this_round: result.removed_this_round,
                    })
                    .collect(),
            });
        }

        let stored = StoredMatch {
            row: MatchRow {
                id: Some(row.id),
                lobby_id: Some(row.lobby_id),
                seed: row.seed,
                rounds: row.rounds,
                round_time_limit_secs: row.round_time_limit_secs,
                max_absent_round_starts: row.max_absent_round_starts,
                filter_mode: row.filter_mode,
                filter_game_ids: row.filter_game_ids,
                ended_early: row.ended_early,
            },
            players: player_rows
                .into_iter()
                .map(|player| PlayerRow {
                    seat: player.seat,
                    player_id: player.player_id,
                    final_rank: player.final_rank,
                    total_points: player.total_points,
                    removed: player.removed,
                })
                .collect(),
            rounds,
        };

        match_report(stored).map(Some).map_err(unreadable)
    }

    /// Read one stored replay row back (T-STO-3, STO-7).
    pub async fn load_replay(
        &self,
        match_id: Uuid,
        round_index: u32,
    ) -> Result<Option<StoredReplayRow>, sqlx::Error> {
        let row = sqlx::query!(
            r#"SELECT game_id, game_seed, time_limit_ms, format, log
               FROM replay_logs
               WHERE match_id = $1 AND round_index = $2"#,
            match_id,
            round_index as i16,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|row| StoredReplayRow {
            game_id: row.game_id,
            game_seed: row.game_seed as u64,
            time_limit_ms: row.time_limit_ms as u64,
            format: row.format,
            log: row.log,
        }))
    }

    /// Delete an account and everything that only exists for it (SEC-14).
    ///
    /// PLAN 2.4: the seats the account held are anonymized in the same
    /// transaction, so there is no window where the account is gone but its
    /// history still names it. Sessions go with the row through `ON DELETE
    /// CASCADE`; email tokens are removed explicitly because that table is keyed
    /// by account id, not owned by a foreign key this build relies on for
    /// deletion.
    pub async fn delete_account(&self, account_id: Uuid) -> Result<(), sqlx::Error> {
        let mut transaction = self.pool.begin().await?;
        // PLAN 2.4: anonymize the seats in the same transaction as the deletes.
        sqlx::query!(
            "UPDATE match_players SET player_id = NULL WHERE player_id = $1",
            account_id,
        )
        .execute(&mut *transaction)
        .await?;
        sqlx::query!("DELETE FROM email_tokens WHERE account_id = $1", account_id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query!("DELETE FROM sessions WHERE account_id = $1", account_id)
            .execute(&mut *transaction)
            .await?;
        sqlx::query!("DELETE FROM accounts WHERE id = $1", account_id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }

    /// Remove every session that can no longer be used (PLAN 2.4, SEC-6).
    ///
    /// A revoked session is dead the moment it is revoked, so the daily job is
    /// the only thing that has to remember it.
    pub async fn purge_dead_sessions(&self) -> Result<u64, sqlx::Error> {
        let result = sqlx::query!(
            "DELETE FROM sessions WHERE expires_at <= now() OR revoked_at IS NOT NULL"
        )
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Remove expired verification and reset tokens (PLAN 2.4, SEC-19, SEC-20).
    pub async fn purge_expired_email_tokens(&self) -> Result<u64, sqlx::Error> {
        let result = sqlx::query!("DELETE FROM email_tokens WHERE expires_at <= now()")
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    /// Remove accounts that never confirmed their address (SEC-19).
    ///
    /// They cannot log in and their username and email are reserved, so they are
    /// deleted after 24 hours. Sessions cannot exist for them, but the cascade
    /// would clean them up anyway.
    pub async fn purge_pending_accounts(&self) -> Result<u64, sqlx::Error> {
        let result = sqlx::query!(
            r#"DELETE FROM accounts
               WHERE email_verified_at IS NULL
                 AND created_at <= now() - interval '24 hours'"#
        )
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Remove replay logs whose match ended more than 30 days ago (STO-7).
    ///
    /// `replay_logs` carries no timestamp of its own, and the only moment a log
    /// is written is `MatchFinished`, so the match's `ended_at` is the age of the
    /// log (PLAN 2.4).
    pub async fn purge_old_replays(&self) -> Result<u64, sqlx::Error> {
        let result = sqlx::query!(
            r#"DELETE FROM replay_logs
               USING matches
               WHERE replay_logs.match_id = matches.id
                 AND matches.ended_at <= now() - interval '30 days'"#
        )
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// The seat table of a stored match, in seat order (STO-7).
    ///
    /// A stored replay names seats, so this is what turns them back into players
    /// when a log is replayed. An anonymized seat (PLAN 2.4) drops out, and a log
    /// that names it then fails to decode instead of replaying as a wrong player.
    pub async fn match_seats(&self, match_id: Uuid) -> Result<Vec<Option<PlayerId>>, sqlx::Error> {
        let rows = sqlx::query!(
            r#"SELECT player_id FROM match_players WHERE match_id = $1 ORDER BY seat"#,
            match_id,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| row.player_id.map(PlayerId))
            .collect())
    }

    /// One page of an account's own finished matches, newest first (PLAN 3.2).
    ///
    /// The caller's row is the anchor, so a match the account did not play can
    /// never appear here. The cursor is keyset: the last `(ended_at, match_id)`
    /// of the previous page, which keeps the query an index range scan instead of
    /// an `OFFSET`.
    pub async fn player_matches(
        &self,
        player_id: Uuid,
        before: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<MatchHistoryRow>, sqlx::Error> {
        let (cursor_ended_at, cursor_match_id) = match before {
            Some((ended_at, match_id)) => (Some(ended_at), Some(match_id)),
            None => (None, None),
        };
        let rows = sqlx::query!(
            r#"SELECT m.id, m.ended_at, m.rounds, m.ended_early,
                      mine.final_rank, mine.total_points,
                      opponent.player_id AS "opponent_id?",
                      opponent_account.username::text AS "opponent_username?"
               FROM matches m
               JOIN match_players mine
                 ON mine.match_id = m.id AND mine.player_id = $1
               LEFT JOIN match_players opponent
                 ON opponent.match_id = m.id AND opponent.seat <> mine.seat
               LEFT JOIN accounts opponent_account
                 ON opponent_account.id = opponent.player_id
              WHERE ($2::timestamptz IS NULL OR (m.ended_at, m.id) < ($2::timestamptz, $3::uuid))
              ORDER BY m.ended_at DESC, m.id DESC
              LIMIT $4"#,
            player_id,
            cursor_ended_at,
            cursor_match_id,
            limit,
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| MatchHistoryRow {
                match_id: row.id,
                ended_at: row.ended_at,
                rounds: row.rounds,
                ended_early: row.ended_early,
                my_rank: row.final_rank,
                my_total_points: row.total_points,
                opponent_id: row.opponent_id,
                opponent_username: row.opponent_username,
            })
            .collect())
    }

    /// Whether an account played in a match (PLAN 3.2: own matches only).
    pub async fn played_in_match(
        &self,
        match_id: Uuid,
        player_id: Uuid,
    ) -> Result<bool, sqlx::Error> {
        let row = sqlx::query!(
            r#"SELECT 1 AS "found!" FROM match_players
               WHERE match_id = $1 AND player_id = $2"#,
            match_id,
            player_id,
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.is_some())
    }

    /// Everything `GET /api/v1/matches/{match_id}` returns (PLAN 3.2).
    ///
    /// No replay row is read: the endpoint never includes replay data.
    pub async fn match_detail(
        &self,
        match_id: Uuid,
    ) -> Result<Option<MatchDetailRow>, sqlx::Error> {
        let Some(row) = sqlx::query!(
            r#"SELECT id, lobby_id, rounds, round_time_limit_secs,
                      max_absent_round_starts, filter_mode, filter_game_ids,
                      started_at, ended_at, ended_early
               FROM matches
               WHERE id = $1"#,
            match_id,
        )
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };

        let ranking = sqlx::query!(
            r#"SELECT player_id, final_rank, total_points, removed
               FROM match_players
               WHERE match_id = $1
               ORDER BY seat"#,
            match_id,
        )
        .fetch_all(&self.pool)
        .await?;

        let round_rows = sqlx::query!(
            r#"SELECT round_index, game_id, status, skip_reason, attempts
               FROM rounds
               WHERE match_id = $1
               ORDER BY round_index"#,
            match_id,
        )
        .fetch_all(&self.pool)
        .await?;

        let result_rows = sqlx::query!(
            r#"SELECT round_index, seat, participated, place, points, disqualification,
                      forfeited, removed_this_round
               FROM round_results
               WHERE match_id = $1
               ORDER BY round_index, seat"#,
            match_id,
        )
        .fetch_all(&self.pool)
        .await?;

        let seat_of = |seat: i16| -> Option<Uuid> {
            usize::try_from(seat)
                .ok()
                .and_then(|seat| ranking.get(seat))
                .and_then(|entry| entry.player_id)
        };
        let mut rounds = Vec::with_capacity(round_rows.len());
        for round in round_rows {
            let results = result_rows
                .iter()
                .filter(|result| result.round_index == round.round_index)
                .map(|result| MatchRoundResultRow {
                    player_id: seat_of(result.seat),
                    participated: result.participated,
                    place: result.place,
                    points: result.points,
                    disqualification: result.disqualification.clone(),
                    forfeited: result.forfeited,
                    removed_this_round: result.removed_this_round,
                })
                .collect();
            rounds.push(MatchRoundRow {
                round_index: round.round_index,
                game_id: round.game_id,
                status: round.status,
                skip_reason: round.skip_reason,
                attempts: round.attempts,
                results,
            });
        }

        Ok(Some(MatchDetailRow {
            match_id: row.id,
            lobby_id: row.lobby_id,
            rounds_slots: row.rounds,
            round_time_limit_secs: row.round_time_limit_secs,
            max_absent_round_starts: row.max_absent_round_starts,
            filter_mode: row.filter_mode,
            filter_game_ids: row.filter_game_ids,
            started_at: row.started_at,
            ended_at: row.ended_at,
            ended_early: row.ended_early,
            ranking: ranking
                .into_iter()
                .map(|row| MatchRankRow {
                    player_id: row.player_id,
                    final_rank: row.final_rank,
                    total_points: row.total_points,
                    removed: row.removed,
                })
                .collect(),
            rounds,
        }))
    }
}

/// One stored replay row (T-STO-3, PLAN 2.5).
#[derive(Clone, Debug)]
pub struct StoredReplayRow {
    /// `replay_logs.game_id`.
    pub game_id: String,
    /// The round's seed, stored as the two's-complement bits of a `u64`.
    pub game_seed: u64,
    /// The round's time limit in milliseconds.
    pub time_limit_ms: u64,
    /// `replay_logs.format`; this build writes [`REPLAY_FORMAT`].
    pub format: i16,
    /// MessagePack of [`StoredReplay`], naming players by seat (STO-7).
    pub log: Vec<u8>,
}

/// Encode one round's replay, naming its players by their match seat (STO-7).
fn encode_replay(log: &ReplayLog, seats: &[PlayerId]) -> Result<Vec<u8>, ReplayCodecError> {
    StoredReplay::from_log(log, |player| {
        seats
            .iter()
            .position(|seated| *seated == player)
            .map(|seat| seat as u8)
    })?
    .to_bytes()
}

/// A stored row `super::load` refused, as a `sqlx` decoding failure (STO-8).
fn unreadable(error: LoadError) -> sqlx::Error {
    decode_error(error.to_string())
}

/// A stored row this build cannot read back, as a `sqlx` decoding failure.
fn decode_error(message: impl Into<String>) -> sqlx::Error {
    #[derive(Debug, thiserror::Error)]
    #[error("{0}")]
    struct UnreadableRow(String);

    sqlx::Error::Decode(Box::new(UnreadableRow(message.into())))
}

/// One row of `GET /api/v1/me/matches` (PLAN 3.2).
#[derive(Clone, Debug)]
pub struct MatchHistoryRow {
    pub match_id: Uuid,
    pub ended_at: DateTime<Utc>,
    /// `matches.rounds`, the number of slots the match was configured with.
    pub rounds: i16,
    pub ended_early: bool,
    pub my_rank: i16,
    pub my_total_points: i32,
    /// `None` when the opponent's account was deleted and anonymized (PLAN 2.4).
    pub opponent_id: Option<Uuid>,
    /// The opponent's username, for the same reason.
    pub opponent_username: Option<String>,
}

/// One player's line in a stored match's final ranking (STO-2).
#[derive(Clone, Debug)]
pub struct MatchRankRow {
    /// `None` once the account was deleted and anonymized (PLAN 2.4).
    pub player_id: Option<Uuid>,
    pub final_rank: i16,
    pub total_points: i32,
    pub removed: bool,
}

/// One seat's line in a stored round (STO-2).
#[derive(Clone, Debug)]
pub struct MatchRoundResultRow {
    pub player_id: Option<Uuid>,
    pub participated: bool,
    pub place: Option<i16>,
    pub points: i16,
    pub disqualification: Option<String>,
    pub forfeited: bool,
    pub removed_this_round: bool,
}

/// One stored round (STO-2, STO-4).
#[derive(Clone, Debug)]
pub struct MatchRoundRow {
    pub round_index: i16,
    pub game_id: Option<String>,
    pub status: String,
    pub skip_reason: Option<String>,
    pub attempts: i16,
    /// One entry per seat, in seat order.
    pub results: Vec<MatchRoundResultRow>,
}

/// A stored match as `GET /api/v1/matches/{match_id}` reads it (PLAN 3.2).
#[derive(Clone, Debug)]
pub struct MatchDetailRow {
    pub match_id: Uuid,
    pub lobby_id: Uuid,
    pub rounds_slots: i16,
    pub round_time_limit_secs: i32,
    pub max_absent_round_starts: i16,
    pub filter_mode: String,
    pub filter_game_ids: Vec<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub ended_early: bool,
    pub ranking: Vec<MatchRankRow>,
    pub rounds: Vec<MatchRoundRow>,
}

/// [`Storage`] over the pool (STO-1).
///
/// Each method forwards to the inherent one with the same name, which resolves
/// to the inherent method first; the trait exists so callers can name the seam,
/// and this impl is the one place a real database is behind it.
impl Storage for PgStore {
    async fn create_account(&self, new: &NewAccount) -> Result<(), sqlx::Error> {
        PgStore::create_account(self, new).await
    }

    async fn account_by_username(&self, username: &str) -> Result<Option<Account>, sqlx::Error> {
        PgStore::account_by_username(self, username).await
    }

    async fn account_by_id(&self, account_id: Uuid) -> Result<Option<Account>, sqlx::Error> {
        PgStore::account_by_id(self, account_id).await
    }

    async fn account_by_email(&self, email: &str) -> Result<Option<Account>, sqlx::Error> {
        PgStore::account_by_email(self, email).await
    }

    async fn set_password_hash(
        &self,
        account_id: Uuid,
        password_hash: &str,
    ) -> Result<(), sqlx::Error> {
        PgStore::set_password_hash(self, account_id, password_hash).await
    }

    async fn mark_email_verified(&self, account_id: Uuid) -> Result<(), sqlx::Error> {
        PgStore::mark_email_verified(self, account_id).await
    }

    async fn delete_account(&self, account_id: Uuid) -> Result<(), sqlx::Error> {
        PgStore::delete_account(self, account_id).await
    }

    async fn insert_session(&self, new: &NewSession) -> Result<(), sqlx::Error> {
        PgStore::insert_session(self, new).await
    }

    async fn session_by_token_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<SessionWithAccount>, sqlx::Error> {
        PgStore::session_by_token_hash(self, token_hash).await
    }

    async fn touch_session(
        &self,
        session_id: Uuid,
        stale_before: DateTime<Utc>,
    ) -> Result<(), sqlx::Error> {
        PgStore::touch_session(self, session_id, stale_before).await
    }

    async fn revoke_session(&self, session_id: Uuid) -> Result<(), sqlx::Error> {
        PgStore::revoke_session(self, session_id).await
    }

    async fn revoke_all_sessions(&self, account_id: Uuid) -> Result<(), sqlx::Error> {
        PgStore::revoke_all_sessions(self, account_id).await
    }

    async fn revoke_other_sessions(
        &self,
        account_id: Uuid,
        keep_session_id: Uuid,
    ) -> Result<(), sqlx::Error> {
        PgStore::revoke_other_sessions(self, account_id, keep_session_id).await
    }

    async fn insert_email_token(&self, new: &NewEmailToken) -> Result<(), sqlx::Error> {
        PgStore::insert_email_token(self, new).await
    }

    async fn email_token_by_hash(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<EmailToken>, sqlx::Error> {
        PgStore::email_token_by_hash(self, token_hash).await
    }

    async fn consume_email_token(&self, id: Uuid) -> Result<bool, sqlx::Error> {
        PgStore::consume_email_token(self, id).await
    }

    async fn delete_email_tokens(&self, account_id: Uuid, kind: &str) -> Result<(), sqlx::Error> {
        PgStore::delete_email_tokens(self, account_id, kind).await
    }

    async fn store_match(&self, finished: &FinishedMatch) -> Result<(), sqlx::Error> {
        PgStore::store_match(self, finished).await
    }

    async fn load_match(&self, match_id: Uuid) -> Result<Option<MatchReport>, sqlx::Error> {
        PgStore::load_match(self, match_id).await
    }

    async fn load_replay(
        &self,
        match_id: Uuid,
        round_index: u32,
    ) -> Result<Option<StoredReplayRow>, sqlx::Error> {
        PgStore::load_replay(self, match_id, round_index).await
    }

    async fn match_seats(&self, match_id: Uuid) -> Result<Vec<Option<PlayerId>>, sqlx::Error> {
        PgStore::match_seats(self, match_id).await
    }

    async fn player_matches(
        &self,
        player_id: Uuid,
        before: Option<(DateTime<Utc>, Uuid)>,
        limit: i64,
    ) -> Result<Vec<MatchHistoryRow>, sqlx::Error> {
        PgStore::player_matches(self, player_id, before, limit).await
    }

    async fn played_in_match(&self, match_id: Uuid, player_id: Uuid) -> Result<bool, sqlx::Error> {
        PgStore::played_in_match(self, match_id, player_id).await
    }

    async fn match_detail(&self, match_id: Uuid) -> Result<Option<MatchDetailRow>, sqlx::Error> {
        PgStore::match_detail(self, match_id).await
    }

    async fn purge_dead_sessions(&self) -> Result<u64, sqlx::Error> {
        PgStore::purge_dead_sessions(self).await
    }

    async fn purge_expired_email_tokens(&self) -> Result<u64, sqlx::Error> {
        PgStore::purge_expired_email_tokens(self).await
    }

    async fn purge_pending_accounts(&self) -> Result<u64, sqlx::Error> {
        PgStore::purge_pending_accounts(self).await
    }

    async fn purge_old_replays(&self) -> Result<u64, sqlx::Error> {
        PgStore::purge_old_replays(self).await
    }
}
