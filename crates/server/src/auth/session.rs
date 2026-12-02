//! Session tokens and cookie handling (T3.3, SEC-6).
//!
//! A token is 256 bits from the OS CSPRNG (SEC-15), sent to the client exactly
//! once. The database stores only its SHA-256 (SEC-6, T-SEC-3), so a database
//! dump yields no usable session. Tokens never appear in URLs and never in logs
//! (SEC-6, SEC-14).

use std::time::Duration;

use axum::http::HeaderMap;
use axum::http::header;
use base64::Engine as _;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::auth::random_token;
use crate::auth::sha256;
use crate::error::ServerError;

/// The session cookie name; the `__Host-` prefix pins it to the exact host,
/// path `/` and `Secure` (PLAN 3.1, SEC-6).
pub const SESSION_COOKIE: &str = "__Host-smg_session";
/// Absolute session lifetime: 30 days (SEC-6).
pub const SESSION_TTL: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Rewrite `last_seen_at` at most this often (PERF-8).
pub const TOUCH_INTERVAL: Duration = Duration::from_secs(60);
/// The `Authorization` scheme for native clients (SEC-6).
pub const BEARER_SCHEME: &str = "Bearer";

/// A token that was just minted.
///
/// `token` is the only copy of the secret the process ever holds; `token_hash`
/// is what the database stores.
#[derive(Clone, Debug)]
pub struct IssuedToken {
    /// The base64url (unpadded) token to hand to the client (SEC-6).
    pub token: String,
    /// The SHA-256 of `token`, as stored in `sessions.token_hash` (SEC-6).
    pub token_hash: Vec<u8>,
}

/// Mint a fresh session token (SEC-6, SEC-15).
pub fn issue_token() -> Result<IssuedToken, ServerError> {
    let raw = random_token()?;
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
    Ok(IssuedToken {
        token_hash: token_hash(&token).to_vec(),
        token,
    })
}

/// The SHA-256 of a token string, which is the only form ever stored (SEC-6).
pub fn token_hash(token: &str) -> [u8; 32] {
    sha256(token.as_bytes())
}

/// When a session issued now expires (SEC-6: 30 days absolute).
pub fn expiry_from(now: DateTime<Utc>) -> DateTime<Utc> {
    now + chrono::Duration::from_std(SESSION_TTL).unwrap_or_else(|_| chrono::Duration::days(30))
}
/// The `last_seen_at` value that makes a touch worthwhile (PERF-8).
///
/// A session whose `last_seen_at` is older than this is updated; a fresher one
/// is left alone, so a client polling in a loop cannot turn one query into two.
pub fn touch_threshold(now: DateTime<Utc>) -> DateTime<Utc> {
    now - chrono::Duration::from_std(TOUCH_INTERVAL).unwrap_or_default()
}

/// The `Set-Cookie` value for a new session (PLAN 3.1, SEC-6).
///
/// `Secure; HttpOnly; SameSite=Strict` and `Path=/` are mandatory, and the
/// `__Host-` prefix makes the browser refuse any cookie that does not carry all
/// three, so a subdomain cannot overwrite it.
pub fn session_cookie(token: &str) -> String {
    format!(
        "{SESSION_COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={}",
        SESSION_TTL.as_secs()
    )
}

/// The `Set-Cookie` value that clears the session cookie (SEC-6).
pub fn clear_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0")
}

/// Read the session cookie from request headers (SEC-6).
///
/// A hand-rolled lookup keeps the crate free of an extra dependency; there is
/// exactly one cookie to find and its value is base64url, so no percent-decoding
/// is needed.
pub fn cookie_token(headers: &HeaderMap) -> Option<&str> {
    let cookies = headers.get(header::COOKIE)?.to_str().ok()?;
    cookies.split(';').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name.trim() == SESSION_COOKIE && !value.is_empty()).then_some(value.trim())
    })
}

/// Read a `Authorization: Bearer <token>` credential (SEC-6, SEC-7).
///
/// The scheme match is case-insensitive because RFC 9110 defines it that way.
pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case(BEARER_SCHEME) && !token.is_empty()).then_some(token.trim())
}

/// A new session id (T3.3).
pub fn new_session_id() -> Uuid {
    Uuid::new_v4()
}

/// A new account id (T3.3, used by T3.8 too).
pub fn new_account_id() -> Uuid {
    Uuid::new_v4()
}
