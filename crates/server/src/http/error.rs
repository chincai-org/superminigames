//! The shared HTTP error shape (PLAN 3.1, 3.5, T3.2).
//!
//! Every HTTP rejection renders `{"error":{"code":"...","message":"..."}}` with
//! `Cache-Control: no-store` and the status from the PLAN 3.5 table. The wire
//! code is always a [`ErrorCode`] so the server never invents a code the
//! WebSocket gateway does not use (PRO-8, T3.3/T3.8 return this too).
use std::time::Duration;

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use superminigames_protocol::ErrorCode;

/// An HTTP rejection carrying a protocol `ErrorCode` and a human message.
#[derive(Clone, Debug)]
pub struct ApiError {
    code: ErrorCode,
    message: String,
    status: StatusCode,
    /// Whole seconds for a `Retry-After` header (SEC-5).
    retry_after: Option<u64>,
}

impl ApiError {
    /// Build an error; the HTTP status comes from the code (PLAN 3.5).
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            status: status_for(code),
            retry_after: None,
        }
    }

    /// The protocol code a client should branch on (PRO-8).
    pub fn code(&self) -> ErrorCode {
        self.code
    }

    /// The HTTP status (PLAN 3.5).
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The human-readable message; clients never branch on this (PRO-8).
    pub fn message(&self) -> &str {
        &self.message
    }
    /// Build an error that also carries `Retry-After` (SEC-5, PLAN 3.2).
    ///
    /// The login backoff is the only place the server tells a client when to
    /// come back, and it does so with a whole number of seconds as RFC 9110
    /// `delay-seconds`; the `Duration` is rounded up so a sub-second wait never
    /// renders as `0`.
    pub fn retry_after(code: ErrorCode, message: impl Into<String>, retry_after: Duration) -> Self {
        let seconds = retry_after
            .as_secs()
            .saturating_add(u64::from(retry_after.subsec_nanos() > 0))
            .max(1);
        Self {
            code,
            message: message.into(),
            status: status_for(code),
            retry_after: Some(seconds),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorResponse {
            error: ErrorBody {
                code: self.code,
                message: &self.message,
            },
        };
        let mut response: Response = (
            self.status,
            [(header::CACHE_CONTROL, "no-store")],
            Json(body),
        )
            .into_response();
        if let Some(seconds) = self.retry_after
            && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response
    }
}

/// The PLAN 3.1 error envelope.
#[derive(Serialize)]
struct ErrorResponse<'a> {
    error: ErrorBody<'a>,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: ErrorCode,
    message: &'a str,
}

/// Map a protocol code to its HTTP status (PLAN 3.5).
///
/// PLAN 3.5 gives the `InputError` codes (`not_in_round`, `not_participant`,
/// `player_left_round`) no HTTP status because they are WebSocket-only, so
/// `ApiError` falls back to `409 CONFLICT`, the `wrong_state` family they
/// belong to. Clients branch on the wire code, not on this status (PRO-8).
fn status_for(code: ErrorCode) -> StatusCode {
    match code {
        ErrorCode::ProtocolMismatch | ErrorCode::MalformedMessage => StatusCode::BAD_REQUEST,
        ErrorCode::Unauthorized | ErrorCode::InvalidCredentials => StatusCode::UNAUTHORIZED,
        ErrorCode::InvalidUsername
        | ErrorCode::WeakPassword
        | ErrorCode::InvalidEmail
        | ErrorCode::InvalidToken
        | ErrorCode::InvalidConfig => StatusCode::BAD_REQUEST,
        ErrorCode::EmailNotVerified | ErrorCode::NotHost => StatusCode::FORBIDDEN,
        ErrorCode::UsernameTaken | ErrorCode::AlreadyInLobby => StatusCode::CONFLICT,
        ErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::ServerBusy => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::WrongState
        | ErrorCode::LobbyFull
        | ErrorCode::InvalidJoinCode
        | ErrorCode::SettingsLocked
        | ErrorCode::NotAllReady
        | ErrorCode::NotEnoughPlayers
        | ErrorCode::UnknownPlayer
        | ErrorCode::NotInRound
        | ErrorCode::NotParticipant
        | ErrorCode::PlayerLeftRound => StatusCode::CONFLICT,
        // PRO-8 lists `lobby_not_found` as a server-level code and PLAN 3.5 gives
        // it no HTTP status, because today it is a WebSocket answer. The only
        // HTTP path that can reach it is a lobby lookup, where 404 is the honest
        // status; clients still branch on the wire code (PRO-8).
        ErrorCode::LobbyNotFound => StatusCode::NOT_FOUND,
    }
}
