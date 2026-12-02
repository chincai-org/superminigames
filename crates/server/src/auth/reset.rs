//! Registration-verification and password-reset tokens (T3.8, SEC-19, SEC-20).
//!
//! A token is 256 random bits from the OS CSPRNG (SEC-15) and is sent to the
//! client exactly once, inside an email link. The database stores only its
//! SHA-256 (`email_tokens.token_hash`), so a database dump yields no usable
//! link (SEC-19, SEC-20). Nothing here touches the clock directly: the caller
//! passes `now`, so the expiry rules are testable and follow the plan's paused
//! time (T-SEC-12).

use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::auth::{random_token, sha256};
use crate::error::ServerError;

/// Which lifecycle a token belongs to (SEC-19, SEC-20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmailTokenKind {
    /// Confirms an email address and activates a pending account (SEC-19).
    Verify,
    /// Authorises a password reset (SEC-20).
    Reset,
}

impl EmailTokenKind {
    /// The `email_tokens.kind` spelling stored in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verify => "verify",
            Self::Reset => "reset",
        }
    }
}

/// Verification links live 24 hours (SEC-19).
pub const VERIFY_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Reset links live 30 minutes (SEC-20).
pub const RESET_TTL: Duration = Duration::from_secs(30 * 60);

/// A freshly minted token.
///
/// `token` is the only copy of the secret the process ever holds; `token_hash`
/// is what the database stores.
#[derive(Clone, Debug)]
pub struct IssuedToken {
    /// The base64url (unpadded) token for the email link (SEC-19, SEC-20).
    pub token: String,
    /// The SHA-256 of `token`, as stored in `email_tokens.token_hash`.
    pub token_hash: Vec<u8>,
}

/// Encode 32 random bytes as a base64url token with no padding (SEC-20).
///
/// The alphabet is URL-safe and the value is unpadded, so a token pastes into
/// a link without escaping and is exactly 43 characters.
pub fn mint(token: &[u8; 32]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token)
}

/// The SHA-256 of a token string, shared with the session code (SEC-19, SEC-20).
pub fn token_hash(token: &str) -> [u8; 32] {
    sha256(token.as_bytes())
}

/// The lifetime of `kind` (SEC-19, SEC-20).
pub fn ttl(kind: EmailTokenKind) -> Duration {
    match kind {
        EmailTokenKind::Verify => VERIFY_TTL,
        EmailTokenKind::Reset => RESET_TTL,
    }
}

/// When a token of `kind` issued at `now` expires (SEC-19, SEC-20).
///
/// Both TTLs are whole seconds far inside `chrono`'s range, so the conversion
/// cannot fail and needs no fallback.
pub fn expiry_from(kind: EmailTokenKind, now: DateTime<Utc>) -> DateTime<Utc> {
    now + chrono::TimeDelta::seconds(ttl(kind).as_secs() as i64)
}

/// Whether a token that expires at `expires_at` is no longer usable.
///
/// The comparison is `<=`, so a token is rejected at its expiry instant rather
/// than one tick later.
pub fn is_expired(expires_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    expires_at <= now
}

/// Mint a fresh 256-bit token and its stored hash (SEC-15, SEC-19, SEC-20).
pub fn issue_token() -> Result<IssuedToken, ServerError> {
    let raw = random_token()?;
    let token = mint(&raw);
    Ok(IssuedToken {
        token_hash: token_hash(&token).to_vec(),
        token,
    })
}
