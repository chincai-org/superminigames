//! The authentication endpoints (T3.3).
//!
//! Routes: `POST /api/v1/login`, `POST /api/v1/logout`,
//! `POST /api/v1/logout-all`, `GET` and `DELETE /api/v1/me`,
//! `POST /api/v1/ws-ticket`,
//! `POST /api/v1/register`, `POST /api/v1/email/verify` and
//! `POST /api/v1/email/resend` (PLAN 3.2). Forgot, reset and change password
//! live in [`crate::http::password`].
//!
//! Requirements: SEC-2 (Argon2id, rehash), SEC-3 (bounded pool, dummy hash),
//! SEC-4 (password policy), SEC-5 (per-account and per-IP backoff), SEC-6
//! (256-bit tokens, hashed at rest, cookie or bearer, rotated on login),
//! SEC-10 (bounded bodies), SEC-11 (parameterized SQL), SEC-14 (no secrets or
//! addresses in logs), SEC-15 (OS CSPRNG) and T-SEC-17 (native token in body).
//!
//! [`authenticate`] and [`require_same_origin`] are `pub` because T3.4's
//! WebSocket upgrade enforces the same SEC-6/SEC-7 rules; there is exactly one
//! implementation of "who is this caller".

use std::net::SocketAddr;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use uuid::Uuid;

use superminigames_protocol::ErrorCode;

use crate::auth::password::{
    MAX_PASSWORD_CHARS, check_password_policy, normalize_for_verify, validate_username,
};
use crate::auth::reset::{self, EmailTokenKind};
use crate::auth::throttle::LoginThrottle;
use crate::auth::ticket;
use crate::auth::{AuthError, session};
use crate::email::sender::OutboundMail;
use crate::email::templates;
use crate::http::AppState;
use crate::http::error::ApiError;
use crate::limits::{MAIL_PER_ADDRESS, MAIL_PER_IP};
use crate::storage::{Account, EmailToken, NewAccount, NewEmailToken, NewSession, Session};

/// The largest JSON body an auth endpoint accepts (SEC-10).
///
/// The largest legitimate request is a registration — username, email and a
/// 128-character password — which is far under this. Anything bigger is a
/// parser attack, so it is refused before `serde_json` allocates for it.
pub const MAX_BODY_BYTES: usize = 8 * 1024;

/// `X-SMG-Client: native` asks for the token in the body (SEC-6, T-SEC-17).
const NATIVE_HEADER: &str = "x-smg-client";
/// The only value of [`NATIVE_HEADER`] that returns a token (SEC-6).
const NATIVE_VALUE: &str = "native";

/// `POST /api/v1/login` request (PLAN 3.2).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    /// The username, case-insensitive (SEC-19).
    pub username: String,
    /// The password, in any Unicode (SEC-4).
    pub password: String,
}

/// `POST /api/v1/login` response (PLAN 3.2, SEC-6).
#[derive(Debug, Serialize)]
pub struct LoginResponse {
    /// The account id, which the client knows as `player_id`.
    pub player_id: Uuid,
    /// The stored display spelling of the username.
    pub username: String,
    /// Only present for `X-SMG-Client: native` (SEC-6, T-SEC-17).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

/// `GET /api/v1/me` response (PLAN 3.2).
#[derive(Debug, Serialize)]
pub struct MeResponse {
    /// The account id.
    pub player_id: Uuid,
    /// The stored display spelling of the username.
    pub username: String,
    /// The account's own email address.
    pub email: String,
}

/// `POST /api/v1/ws-ticket` response (PLAN 3.2, SEC-7).
#[derive(Debug, Serialize)]
pub struct TicketResponse {
    /// The single-use ticket for `Authorization: Bearer` (SEC-7).
    pub ticket: String,
    /// The ticket lifetime in seconds.
    pub expires_in_secs: u64,
}

/// How the caller proved its identity (SEC-6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthMethod {
    /// The `__Host-smg_session` cookie; a browser is the only expected user.
    Cookie,
    /// `Authorization: Bearer <session token>`; native clients (SEC-6).
    Bearer,
}

/// A verified caller: who it is and how it proved it (SEC-6).
#[derive(Clone, Debug)]
pub struct Caller {
    /// The live session row.
    pub session: Session,
    /// The account the session belongs to.
    pub account: Account,
    /// The credential kind, which decides the CSRF rule (SEC-6).
    pub method: AuthMethod,
}

/// A poison-tolerant lock (FLR-8: no `unwrap` outside tests).
///
/// A panic while a lock is held leaves the map behind it intact — every
/// mutation is a single insert or remove — so recovering the guard is correct
/// and keeps one bad request from wedging login for the whole process.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Resolve the caller from the cookie or the bearer token (SEC-6).
///
/// The cookie wins when both are present: a browser sends the cookie and never
/// a bearer token, so a request carrying both is a native client that also has
/// a cookie jar, and the cookie is the fresher credential.
pub async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<Caller, ApiError> {
    let (token, method) = match (
        session::cookie_token(headers),
        session::bearer_token(headers),
    ) {
        (Some(token), _) => (token, AuthMethod::Cookie),
        (None, Some(token)) => (token, AuthMethod::Bearer),
        (None, None) => return Err(unauthorized()),
    };

    let found = state
        .store
        .session_by_token_hash(&session::token_hash(token))
        .await
        .map_err(|error| internal(&error))?
        .ok_or_else(unauthorized)?;

    // PERF-8: a `last_seen_at` write per request would double the query count
    // of every authenticated call, so the statement is a no-op until the
    // interval elapses. A failure here must not log the user out.
    let stale_before = session::touch_threshold(Utc::now());
    if let Err(error) = state
        .store
        .touch_session(found.session.id, stale_before)
        .await
    {
        tracing::warn!(error = %error, "cannot update the session's last_seen_at");
    }

    Ok(Caller {
        session: found.session,
        account: found.account,
        method,
    })
}

/// Enforce the same-origin rule on a state-changing request (PLAN 3.1, SEC-6).
///
/// SEC-6 scopes this to cookie-authenticated requests: a browser attaches the
/// cookie automatically, so it is the only credential a hostile page can ride.
/// A bearer token is never attached automatically, so it needs no `Origin`.
pub fn require_same_origin(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
) -> Result<(), ApiError> {
    if caller.method == AuthMethod::Bearer {
        return Ok(());
    }
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| ApiError::new(ErrorCode::Unauthorized, "the Origin header is required"))?;
    let allowed = state
        .config
        .allowed_origins
        .iter()
        .any(|allowed| allowed == origin);
    if allowed {
        Ok(())
    } else {
        Err(ApiError::new(
            ErrorCode::Unauthorized,
            "the Origin header is not allowed",
        ))
    }
}

/// `POST /api/v1/login` (PLAN 3.2, T-SEC-4, T-SEC-5, T-SEC-17).
pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<LoginRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body?;
    let now = Instant::now();
    // `now` guards the entry checks and must stay before the hashing work, but
    // the penalty is armed from the moment the failure is *known*
    // (`Instant::now()` at each `record_failure`): charging the Argon2 time to
    // the delay would make the first one-second window partly elapsed before it
    // started, which is both wrong and a source of timing-dependent tests.
    let ip_key = LoginThrottle::ip_key(peer.ip());

    // SEC-5: the per-IP limit is the outer guard, so a spray across many
    // usernames still pays. It is checked before any hashing or database work.
    if let Some(wait) = lock(&state.logins).retry_after(std::slice::from_ref(&ip_key), now) {
        return Err(retry_later(wait));
    }

    // SEC-4/SEC-10: bound the work. Registration enforces the same maximum, so
    // no stored hash can match a longer password and rejecting early leaks
    // nothing that the public policy does not already say.
    if request.password.chars().count() > MAX_PASSWORD_CHARS {
        lock(&state.logins).record_failure(std::slice::from_ref(&ip_key), Instant::now());
        return Err(invalid_credentials());
    }
    let normalized = normalize_for_verify(&request.password);

    let account = state
        .store
        .account_by_username(&request.username)
        .await
        .map_err(|error| internal(&error))?;

    // SEC-5: the per-account key exists only for a real account, so invented
    // usernames cannot grow the throttle map.
    let mut keys = vec![ip_key];
    if let Some(account) = &account {
        keys.push(LoginThrottle::account_key(&account.username));
    }
    if let Some(wait) = lock(&state.logins).retry_after(&keys[1..], now) {
        return Err(retry_later(wait));
    }

    // SEC-3/T-SEC-4: both branches spend one hash on the bounded pool, so the
    // two responses are indistinguishable by timing or by message.
    let verified = match &account {
        Some(account) => {
            state
                .hashes
                .verify(normalized.clone(), account.password_hash.clone())
                .await
        }
        None => state
            .hashes
            .verify_dummy(normalized.clone())
            .await
            .map(|()| false),
    };
    let verified = verified.map_err(auth_error)?;

    let Some(account) = account else {
        lock(&state.logins).record_failure(&keys, Instant::now());
        return Err(invalid_credentials());
    };
    if !verified {
        lock(&state.logins).record_failure(&keys, Instant::now());
        return Err(invalid_credentials());
    }
    // SEC-19: the password was correct, so naming the pending state reveals
    // nothing the account's owner does not already know.
    if !account.is_verified() {
        return Err(ApiError::new(
            ErrorCode::EmailNotVerified,
            "verify your email address before signing in",
        ));
    }
    lock(&state.logins).record_success(&keys);

    // SEC-2/T-SEC-2: raise the stored hash to the current parameters on a
    // successful login. A failure here must not fail an authenticated login —
    // the stale hash still verifies next time — so it is logged and dropped.
    if state.hashes.hasher().needs_rehash(&account.password_hash) {
        match state.hashes.hash(normalized).await {
            Ok(phc) => {
                if let Err(error) = state.store.set_password_hash(account.id, &phc).await {
                    tracing::warn!(error = %error, "cannot rehash a stale password");
                }
            }
            Err(error) => tracing::warn!(error = %error, "cannot rehash a stale password"),
        }
    }

    // SEC-6: rotate on login by always minting a fresh token.
    let issued = session::issue_token().map_err(|error| internal(&error))?;
    state
        .store
        .insert_session(&NewSession {
            id: session::new_session_id(),
            account_id: account.id,
            token_hash: issued.token_hash.clone(),
            expires_at: session::expiry_from(Utc::now()),
        })
        .await
        .map_err(|error| internal(&error))?;

    let native = is_native_client(&headers);
    let body = LoginResponse {
        player_id: account.id,
        username: account.username,
        token: native.then(|| issued.token.clone()),
    };
    let mut response = (StatusCode::OK, Json(body)).into_response();
    // SEC-6: the cookie is always set; only a native client also reads the
    // token from the body, and only when it asked with the header.
    set_cookie(&mut response, &session::session_cookie(&issued.token))?;
    Ok(response)
}

/// `POST /api/v1/logout` — revoke the current session (SEC-6).
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    require_same_origin(&state, &caller, &headers)?;
    state
        .store
        .revoke_session(caller.session.id)
        .await
        .map_err(|error| internal(&error))?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    // A browser that keeps the stale cookie would 401 on every later request.
    set_cookie(&mut response, &session::clear_cookie())?;
    Ok(response)
}

/// `POST /api/v1/logout-all` — revoke every session (SEC-6).
pub async fn logout_all(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    require_same_origin(&state, &caller, &headers)?;
    state
        .store
        .revoke_all_sessions(caller.account.id)
        .await
        .map_err(|error| internal(&error))?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    set_cookie(&mut response, &session::clear_cookie())?;
    Ok(response)
}

/// `GET /api/v1/me` — the current account (PLAN 3.2).
pub async fn me(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let body = MeResponse {
        player_id: caller.account.id,
        username: caller.account.username,
        email: caller.account.email,
    };
    Ok((StatusCode::OK, Json(body)).into_response())
}

/// `DELETE /api/v1/me` request (PLAN 3.2, SEC-14).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteAccountRequest {
    /// The caller's password, re-checked before the account goes away.
    pub password: String,
}

/// `DELETE /api/v1/me` — delete the account and anonymize its history
/// (SEC-14, PLAN 2.4).
///
/// The password is verified on the bounded pool exactly like login, so a stolen
/// session alone cannot destroy an account, and a wrong guess costs the same as
/// a wrong login. The matches stay: [`crate::jobs::delete_account`] clears
/// `match_players.player_id` first, so the opponent's history survives with an
/// unnamed seat where this account used to be.
pub async fn delete_account(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<DeleteAccountRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body?;
    // SEC-5: the same outer per-IP guard as login and change-password, before
    // any hashing or database work.
    let now = Instant::now();
    let ip_key = LoginThrottle::ip_key(peer.ip());
    if let Some(wait) = lock(&state.logins).retry_after(std::slice::from_ref(&ip_key), now) {
        return Err(retry_later(wait));
    }

    let caller = authenticate(&state, &headers).await?;
    require_same_origin(&state, &caller, &headers)?;
    let keys = vec![ip_key, LoginThrottle::account_key(&caller.account.username)];
    if let Some(wait) = lock(&state.logins).retry_after(&keys[1..], now) {
        return Err(retry_later(wait));
    }

    // SEC-4/SEC-10: bound the work before spending a hash on it.
    if request.password.chars().count() > MAX_PASSWORD_CHARS {
        lock(&state.logins).record_failure(&keys, Instant::now());
        return Err(invalid_credentials());
    }
    let normalized = normalize_for_verify(&request.password);
    let verified = state
        .hashes
        .verify(normalized, caller.account.password_hash.clone())
        .await
        .map_err(auth_error)?;
    if !verified {
        lock(&state.logins).record_failure(&keys, Instant::now());
        return Err(invalid_credentials());
    }
    lock(&state.logins).record_success(&keys);

    crate::jobs::delete_account(&state.store, caller.account.id)
        .await
        .map_err(|error| internal(&error))?;

    // The session is already gone with the account, so the cookie this caller
    // still holds now names nothing. Clearing it is the only correct answer.
    let mut response = StatusCode::NO_CONTENT.into_response();
    set_cookie(&mut response, &session::clear_cookie())?;
    Ok(response)
}

/// `POST /api/v1/ws-ticket` — a single-use upgrade ticket (SEC-7).
pub async fn ws_ticket(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    require_same_origin(&state, &caller, &headers)?;
    let issued = lock(&state.tickets)
        .issue(caller.account.id, Instant::now())
        .map_err(auth_error)?;
    let body = TicketResponse {
        ticket: issued.token,
        expires_in_secs: ticket::TICKET_TTL.as_secs(),
    };
    Ok((StatusCode::OK, Json(body)).into_response())
}

/// Whether the request asked for the token in the body (SEC-6, T-SEC-17).
fn is_native_client(headers: &HeaderMap) -> bool {
    headers
        .get(NATIVE_HEADER)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case(NATIVE_VALUE))
}

/// Attach one `Set-Cookie` header.
///
/// The value is built from base64url plus constants, so `HeaderValue` cannot
/// reject it; a failure would still be a real defect, so it surfaces as an
/// internal error rather than a silently missing cookie.
fn set_cookie(response: &mut Response, cookie: &str) -> Result<(), ApiError> {
    // SEC-14: a defensive branch must not put the header's parser message (or
    // any part of the value) on the wire; the log line keeps the detail.
    let value = HeaderValue::from_str(cookie).map_err(|error| {
        tracing::error!(error = %error, "cannot build a Set-Cookie header");
        ApiError::new(ErrorCode::ServerBusy, "cannot issue a session cookie")
    })?;
    response.headers_mut().insert(header::SET_COOKIE, value);
    Ok(())
}

/// SEC-5: an ambiguous rejection, identical for unknown users and bad passwords.
///
/// `pub(crate)` for `POST /password/change`, which SEC-22 throttles and rejects
/// exactly like login.
pub(crate) fn invalid_credentials() -> ApiError {
    ApiError::new(ErrorCode::InvalidCredentials, "invalid credentials")
}

/// SEC-6: a missing, expired or revoked credential.
fn unauthorized() -> ApiError {
    ApiError::new(ErrorCode::Unauthorized, "authentication required")
}

/// SEC-5: backoff rejection, with `Retry-After` (PLAN 3.2).
///
/// `pub(crate)` for `POST /password/change`, which SEC-22 throttles like login.
pub(crate) fn retry_later(wait: Duration) -> ApiError {
    let seconds = wait
        .as_secs()
        .saturating_add(u64::from(wait.subsec_nanos() > 0));
    ApiError::retry_after(
        ErrorCode::RateLimited,
        "too many failed attempts, try again later",
        Duration::from_secs(seconds.max(1)),
    )
}

/// Map an [`AuthError`] to the wire (SEC-3, FLR-8).
pub(crate) fn auth_error(error: AuthError) -> ApiError {
    match error {
        AuthError::Busy => {
            ApiError::new(ErrorCode::ServerBusy, "the server is busy, retry shortly")
        }
        AuthError::Internal(error) => internal(&error),
    }
}

/// Map an internal failure to the wire without leaking it (SEC-14).
///
/// A database error can name a table, a column or a value, so it goes to the
/// log and the client gets a code it can only act on by retrying. PLAN 3.5 has
/// no `internal_error` code and inventing one would change the wire protocol
/// (PRO-8), so `server_busy`/503 is used: it is true from the caller's side.
pub(crate) fn internal(error: &dyn std::fmt::Display) -> ApiError {
    tracing::error!(error = %error, "internal error on an auth route");
    ApiError::new(ErrorCode::ServerBusy, "the server is busy, retry shortly")
}

impl From<JsonRejection> for ApiError {
    /// Keep one JSON error shape even for a malformed body (PLAN 3.1, SEC-10).
    ///
    /// `axum`'s own rejection body is `{"message": ...}`, which the client
    /// (T7.2) would have to special-case, so every rejection becomes
    /// `malformed_message`/400 here.
    fn from(rejection: JsonRejection) -> Self {
        ApiError::new(ErrorCode::MalformedMessage, rejection.body_text())
    }
}

/// `POST /api/v1/register` request (PLAN 3.2, SEC-19).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterRequest {
    /// The requested username (SEC-19).
    pub username: String,
    /// The email address that will own the account (SEC-19).
    pub email: String,
    /// The password, in any Unicode (SEC-4).
    pub password: String,
}

/// A request that names an email address (SEC-19, SEC-20).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmailRequest {
    /// The address to act on.
    pub email: String,
}

/// A request carrying one opaque token (SEC-19, SEC-20).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRequest {
    /// The token from an email link.
    pub token: String,
}

/// `POST /api/v1/register` (PLAN 3.2, SEC-19, T-SEC-14).
///
/// The response is a bare `202` for every outcome except a taken username,
/// which is `409 username_taken`. A caller therefore cannot learn whether an
/// address already has an account (SEC-19); an existing active account gets a
/// notice, a pending one gets a fresh confirmation link.
pub async fn register(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    body: Result<Json<RegisterRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body?;
    // SEC-4/SEC-19: reject a malformed username or password before any expensive
    // work, so an obviously bad request costs no hash and no mail.
    validate_username(&request.username).map_err(|code| ApiError::new(code, "invalid username"))?;
    let normalized = check_password_policy(&request.password)
        .map_err(|reason| ApiError::new(reason.code(), reason.message()))?;
    let email = normalize_email(&request.email)?;
    check_mail_limits(&state, peer, &email)?;

    // SEC-3/SEC-19: hash before the lookup so a registered and a free address
    // spend the same Argon2 work and cannot be told apart by timing.
    let password_hash = state.hashes.hash(normalized).await.map_err(auth_error)?;

    if let Some(account) = state
        .store
        .account_by_email(&email)
        .await
        .map_err(|error| internal(&error))?
    {
        if account.is_verified() {
            enqueue(&state, templates::already_registered(&email))?;
        } else {
            send_verification(&state, account.id, &email).await?;
        }
        return Ok(StatusCode::ACCEPTED.into_response());
    }

    let account_id = session::new_session_id();
    let created = state
        .store
        .create_account(&NewAccount {
            id: account_id,
            username: request.username,
            password_hash,
            email: email.clone(),
            email_verified_at: None,
        })
        .await;
    match created {
        Ok(()) => {}
        // SEC-19: the only non-generic outcome. Postgres names the constraint.
        Err(sqlx::Error::Database(error))
            if error.constraint() == Some("accounts_username_key") =>
        {
            return Err(ApiError::new(
                ErrorCode::UsernameTaken,
                "that username is taken",
            ));
        }
        // A concurrent registration of the same address won the race. The
        // response must stay generic (SEC-19), and a unique-violation message
        // quotes the conflicting value, so this arm never logs the error
        // (SEC-14, SEC-21: an address is not written to a log in full).
        Err(sqlx::Error::Database(error)) if error.constraint() == Some("accounts_email_key") => {
            return Ok(StatusCode::ACCEPTED.into_response());
        }
        Err(error) => return Err(internal(&error)),
    }
    send_verification(&state, account_id, &email).await?;
    Ok(StatusCode::ACCEPTED.into_response())
}

/// `POST /api/v1/email/verify` — redeem a confirmation token (SEC-19, T-SEC-15).
///
/// A successful confirmation creates no session: the user still has to log in.
pub async fn email_verify(
    State(state): State<AppState>,
    body: Result<Json<TokenRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body?;
    let token = redeem_token(&state, &request.token, EmailTokenKind::Verify).await?;
    state
        .store
        .mark_email_verified(token.account_id)
        .await
        .map_err(|error| internal(&error))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /api/v1/email/resend` — send a fresh confirmation link (SEC-19).
///
/// Always `202`: only a pending account actually mails, so this cannot be used
/// to test whether an address is registered.
pub async fn email_resend(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    body: Result<Json<EmailRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body?;
    let email = normalize_email(&request.email)?;
    check_mail_limits(&state, peer, &email)?;
    if let Some(account) = state
        .store
        .account_by_email(&email)
        .await
        .map_err(|error| internal(&error))?
        && !account.is_verified()
    {
        send_verification(&state, account.id, &email).await?;
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

/// Parse and canonicalize an email address (SEC-19).
///
/// The parsed `Address` is re-rendered and lowercased, so the stored and mailed
/// form matches the unique `citext` column.
///
/// Public because the `auth_input` fuzz target (VER-21) has to drive the same
/// parser a registration body reaches, and a copy in the fuzz crate would prove
/// nothing about the server.
pub fn normalize_email(email: &str) -> Result<String, ApiError> {
    let mailbox = email
        .trim()
        .parse::<lettre::message::Mailbox>()
        .map_err(|_| ApiError::new(ErrorCode::InvalidEmail, "that email address is not valid"))?;
    Ok(mailbox.email.to_string().to_lowercase())
}

/// Enforce the per-address and per-IP mail limits (SEC-21).
pub(crate) fn check_mail_limits(
    state: &AppState,
    peer: SocketAddr,
    email: &str,
) -> Result<(), ApiError> {
    let now = Instant::now();
    let address_key = email.to_lowercase();
    let ip_key = LoginThrottle::ip_key(peer.ip());
    if !lock(&state.mail_addresses).check_at(&address_key, now) {
        return Err(ApiError::retry_after(
            ErrorCode::RateLimited,
            "too many mail requests, try again later",
            MAIL_PER_ADDRESS.window,
        ));
    }
    if !lock(&state.mail_ips).check_at(&ip_key, now) {
        return Err(ApiError::retry_after(
            ErrorCode::RateLimited,
            "too many mail requests, try again later",
            MAIL_PER_IP.window,
        ));
    }
    Ok(())
}

/// Enqueue a mail without waiting for SMTP (SEC-17, SEC-20).
pub(crate) fn enqueue(state: &AppState, mail: OutboundMail) -> Result<(), ApiError> {
    if state.mail.try_send(mail) {
        Ok(())
    } else {
        Err(ApiError::new(
            ErrorCode::ServerBusy,
            "the mail queue is full, retry shortly",
        ))
    }
}

/// Mint a fresh token of `kind`, replacing any older one, and mail the link.
pub(crate) async fn send_verification(
    state: &AppState,
    account_id: Uuid,
    email: &str,
) -> Result<(), ApiError> {
    issue_and_send(
        state,
        account_id,
        email,
        EmailTokenKind::Verify,
        templates::verify,
    )
    .await
}

/// Mint a fresh reset token, replacing any older one, and mail the link (SEC-20).
pub(crate) async fn send_reset(
    state: &AppState,
    account_id: Uuid,
    email: &str,
) -> Result<(), ApiError> {
    issue_and_send(
        state,
        account_id,
        email,
        EmailTokenKind::Reset,
        templates::reset,
    )
    .await
}

/// The shared mint-replace-mail path for the two token kinds.
async fn issue_and_send(
    state: &AppState,
    account_id: Uuid,
    email: &str,
    kind: EmailTokenKind,
    build: fn(&str, &str, &str) -> OutboundMail,
) -> Result<(), ApiError> {
    let issued = reset::issue_token().map_err(|error| internal(&error))?;
    // SEC-20: a new request invalidates older tokens by deleting them first.
    state
        .store
        .delete_email_tokens(account_id, kind.as_str())
        .await
        .map_err(|error| internal(&error))?;
    state
        .store
        .insert_email_token(&NewEmailToken {
            id: session::new_session_id(),
            account_id,
            kind: kind.as_str().to_owned(),
            token_hash: issued.token_hash,
            expires_at: reset::expiry_from(kind, Utc::now()),
        })
        .await
        .map_err(|error| internal(&error))?;
    enqueue(
        state,
        build(email, &state.config.public_base_url, &issued.token),
    )
}

/// Resolve and redeem a token of `kind` in one atomic step (SEC-19, SEC-20).
///
/// An unknown, wrong-kind, used or expired token all produce the same
/// `invalid_token`, so a probe learns nothing about a token it does not hold.
pub(crate) async fn redeem_token(
    state: &AppState,
    raw: &str,
    kind: EmailTokenKind,
) -> Result<EmailToken, ApiError> {
    let found = state
        .store
        .email_token_by_hash(&reset::token_hash(raw))
        .await
        .map_err(|error| internal(&error))?
        .ok_or_else(invalid_token)?;
    if found.kind != kind.as_str()
        || found.used_at.is_some()
        || reset::is_expired(found.expires_at, Utc::now())
    {
        return Err(invalid_token());
    }
    if !state
        .store
        .consume_email_token(found.id)
        .await
        .map_err(|error| internal(&error))?
    {
        // Another request redeemed it first; single use still holds.
        return Err(invalid_token());
    }
    Ok(found)
}

/// SEC-19/SEC-20: an unknown, used or expired token.
pub(crate) fn invalid_token() -> ApiError {
    ApiError::new(ErrorCode::InvalidToken, "the token is invalid or expired")
}
