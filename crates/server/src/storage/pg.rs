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
use uuid::Uuid;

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
}
