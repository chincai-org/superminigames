//! Forgot, reset and change password (T3.8, PLAN 3.2).
//!
//! Requirements: SEC-4 (policy, breached check), SEC-14 (no addresses in
//! logs), SEC-20 (30-minute single-use reset, notice mail) and SEC-22 (change
//! password revokes every other session and keeps the caller).

use std::net::SocketAddr;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use tokio::time::Instant;

use crate::auth::password::{MAX_PASSWORD_CHARS, check_password_policy, normalize_for_verify};
use crate::auth::reset::EmailTokenKind;
use crate::auth::throttle::LoginThrottle;
use crate::email::templates;
use crate::http::AppState;
use crate::http::auth::{
    auth_error, authenticate, check_mail_limits, enqueue, internal, invalid_credentials, lock,
    normalize_email, redeem_token, require_same_origin, retry_later, send_reset,
};
use crate::http::error::ApiError;

/// `POST /api/v1/password/reset` request (PLAN 3.2, SEC-20).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetPasswordRequest {
    /// The token from the reset email.
    pub token: String,
    /// The new password (SEC-4).
    pub new_password: String,
}

/// `POST /api/v1/password/change` request (PLAN 3.2, SEC-22).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangePasswordRequest {
    /// The caller's current password, re-checked before the change (SEC-22).
    pub current_password: String,
    /// The new password (SEC-4).
    pub new_password: String,
}

/// `POST /api/v1/password/forgot` (SEC-20, T-SEC-11).
///
/// The response and the hashing work are identical whether or not the address
/// has an account, so this endpoint cannot be used to enumerate addresses
/// (SEC-20). Only a verified account is mailed.
pub async fn forgot(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    body: Result<Json<super::auth::EmailRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body?;
    let email = normalize_email(&request.email)?;
    check_mail_limits(&state, peer, &email)?;

    let account = state
        .store
        .account_by_email(&email)
        .await
        .map_err(|error| internal(&error))?;

    // SEC-3/SEC-20: spend one dummy hash on the bounded pool either way, so the
    // known and unknown paths cost the same Argon2 time.
    state
        .hashes
        .verify_dummy(String::from("smg-forgot-password"))
        .await
        .map_err(auth_error)?;

    if let Some(account) = account
        && account.is_verified()
    {
        send_reset(&state, account.id, &email).await?;
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

/// `POST /api/v1/password/reset` (SEC-20, T-SEC-12).
///
/// The token is single use and 30 minutes old at most, and redeeming it revokes
/// every session before any new one could exist, so a stolen session cannot
/// survive a reset.
pub async fn reset(
    State(state): State<AppState>,
    body: Result<Json<ResetPasswordRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body?;
    let normalized = check_password_policy(&request.new_password)
        .map_err(|reason| ApiError::new(reason.code(), reason.message()))?;
    let token = redeem_token(&state, &request.token, EmailTokenKind::Reset).await?;
    let password_hash = state.hashes.hash(normalized).await.map_err(auth_error)?;
    state
        .store
        .set_password_hash(token.account_id, &password_hash)
        .await
        .map_err(|error| internal(&error))?;
    // SEC-20: no new session is issued here, and every old one dies.
    state
        .store
        .revoke_all_sessions(token.account_id)
        .await
        .map_err(|error| internal(&error))?;
    // The redeemed token is spent; drop any other live reset token of the
    // account so the reset leaves no second way in.
    state
        .store
        .delete_email_tokens(token.account_id, EmailTokenKind::Reset.as_str())
        .await
        .map_err(|error| internal(&error))?;

    let account = state
        .store
        .account_by_id(token.account_id)
        .await
        .map_err(|error| internal(&error))?;
    if let Some(account) = account
        && enqueue(&state, templates::password_changed(&account.email)).is_err()
    {
        tracing::error!("the password reset notice could not be queued");
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `POST /api/v1/password/change` (SEC-22, T-SEC-16).
///
/// The current password is re-checked on the hash pool. On success the new hash
/// is stored, every other session is revoked, the caller's session stays, and a
/// notice is mailed. SEC-22 throttles this endpoint like login: the same
/// per-IP-then-per-account backoff, armed by a wrong current password and
/// cleared by a correct one (SEC-5).
pub async fn change(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Json<ChangePasswordRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body?;
    // SEC-5/SEC-22: the per-IP guard is the outer check, before any hashing or
    // database work, exactly like login.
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

    // SEC-4/SEC-22: bound the work exactly as login does, so this route cannot
    // be used to spend unbounded Argon2 time on a huge "current password".
    if request.current_password.chars().count() > MAX_PASSWORD_CHARS {
        lock(&state.logins).record_failure(&keys, Instant::now());
        return Err(invalid_credentials());
    }

    // SEC-22: verify on the hash pool, exactly like login, so the check costs
    // the same whether the guess is right or wrong.
    let normalized = normalize_for_verify(&request.current_password);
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

    let normalized = check_password_policy(&request.new_password)
        .map_err(|reason| ApiError::new(reason.code(), reason.message()))?;
    let password_hash = state.hashes.hash(normalized).await.map_err(auth_error)?;
    state
        .store
        .set_password_hash(caller.account.id, &password_hash)
        .await
        .map_err(|error| internal(&error))?;

    // SEC-22: the current session stays signed in; every other one is revoked.
    state
        .store
        .revoke_other_sessions(caller.account.id, caller.session.id)
        .await
        .map_err(|error| internal(&error))?;
    if enqueue(&state, templates::password_changed(&caller.account.email)).is_err() {
        tracing::error!("the password change notice could not be queued");
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
