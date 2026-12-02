//! `GET /ws`: the upgrade, its authentication, and the socket's bounds (T3.4).
//!
//! The order here is the security order. A credential in the query string is
//! refused before anything else, because a ticket in a URL ends up in logs,
//! referrers and shell history (SEC-7, SEC-14). Then the caller is resolved —
//! a single-use ticket or a session, never both meanings for one string — and a
//! cookie-authenticated upgrade must prove its `Origin` (SEC-6). Only then is the
//! connection registered with the lobby layer, so a request that fails any check
//! never causes an engine command (SRV-11).
//!
//! Requirements: SEC-6 (cookie or bearer, same-origin), SEC-7 (single-use
//! ticket, never in a URL), PRO-10 and PERF-6 (the read and message bounds are
//! installed on the socket), SRV-7 (the outbound queue is created bounded),
//! SRV-11 (attach failures are answered before the handshake completes).

use axum::extract::State;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use tokio::time::Instant;

use superminigames_core::ids::PlayerId;
use superminigames_protocol::ErrorCode;

use crate::auth::session;
use crate::http::error::ApiError;
use crate::http::{AppState, auth};
use crate::ws::codec;
use crate::ws::connection;
use crate::ws::host::{OUTBOUND_CAPACITY, Outbound};

/// `GET /ws` (PLAN 3.2, PLAN 3.3).
///
/// # Errors
/// An [`ApiError`] for every rejection, which becomes the HTTP status of the
/// failed handshake: `401` for a missing, spent or unproven credential, `404` for
/// a lobby that is gone and `503` at the live-match limit. A spent ticket is an
/// unproven credential, not a rate limit: the store drops it on redeem (SEC-9).
pub async fn upgrade(
    State(state): State<AppState>,
    uri: Uri,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    reject_url_credentials(&uri)?;
    let player = identify(&state, &headers).await?;

    // SRV-7: the queue is created here, before the host ever sees a handle, so
    // there is no way for a host to register a connection nobody drains and no
    // way for one to be unbounded. The receiver stays in this task's future.
    let (outbound, queue, slow) = Outbound::bounded(OUTBOUND_CAPACITY);

    // SRV-11: the attach happens before the handshake completes, so its failure
    // is an HTTP status the client can read instead of a socket that opens and
    // then closes without a reason.
    state
        .host
        .attach(player, outbound)
        .await
        .map_err(ApiError::from)?;

    // PRO-10, PERF-6: the socket bounds come from the codec, not from the axum
    // defaults, which are 128 KiB of read buffer and a 64 MiB message.
    let upgrade = upgrade
        .read_buffer_size(codec::READ_BUFFER_BYTES)
        .write_buffer_size(codec::WRITE_BUFFER_BYTES)
        .max_write_buffer_size(codec::MAX_WRITE_BUFFER_BYTES)
        .max_message_size(codec::MAX_FRAME_BYTES)
        .max_frame_size(codec::MAX_FRAME_BYTES)
        // PLAN 3.3: `smg.v1` is advertised so a client that speaks a different
        // subprotocol can tell before it sends a frame. A client that offers
        // nothing still gets a socket, because the version is already caught by
        // the envelope (PRO-2) and refusing here would add a rule the spec does
        // not have.
        .protocols([codec::SUBPROTOCOL]);

    Ok(upgrade.on_upgrade(move |socket| async move {
        connection::serve(state, player, queue, slow, socket).await;
    }))
}

/// Refuse a credential that arrived in the query string (SEC-7, SEC-14).
///
/// The gateway reads its credentials from a header only. A `?ticket=` or
/// `?token=` is refused even when the header is also present, so no deployment
/// can be talked into treating a URL as a credential and no proxy log can
/// become a token store.
fn reject_url_credentials(uri: &Uri) -> Result<(), ApiError> {
    let Some(query) = uri.query() else {
        return Ok(());
    };
    let present = query.split('&').any(|pair| {
        let key = pair.split('=').next().unwrap_or_default();
        key.eq_ignore_ascii_case("ticket") || key.eq_ignore_ascii_case("token")
    });
    if present {
        Err(ApiError::new(
            ErrorCode::Unauthorized,
            "a credential must be sent in a header, never in a URL",
        ))
    } else {
        Ok(())
    }
}

/// Resolve the player behind an upgrade request (SEC-6, SEC-7, T-SRV-6).
///
/// A bearer credential is tried against the ticket store first: a ticket is
/// single-use (SEC-7) and a session token is not, so a string that is a ticket
/// must be spent rather than looked up. The precedence between the cookie and
/// the bearer token matches [`auth::authenticate`]: a browser sends only the
/// cookie, so a request carrying both is a native client with a cookie jar and
/// the cookie is the fresher credential.
async fn identify(state: &AppState, headers: &HeaderMap) -> Result<PlayerId, ApiError> {
    if session::cookie_token(headers).is_none()
        && let Some(token) = session::bearer_token(headers)
    {
        let account = auth::lock(&state.tickets).redeem(token, Instant::now());
        if let Some(account) = account {
            // TYP-3: the player identity is the account's, assigned by the
            // server, so an authenticated reconnect resumes the same `PlayerId`
            // (T-SRV-6) and a client cannot choose one.
            return Ok(PlayerId(account));
        }
    }

    // SEC-6: no ticket, so this is a session cookie or a session bearer token and
    // `authenticate` is the one implementation of that rule. It also decides
    // whether the same-origin rule applies, which is why the check takes the
    // `Caller` rather than the raw headers.
    let caller = auth::authenticate(state, headers).await?;
    auth::require_same_origin(state, &caller, headers)?;
    Ok(PlayerId(caller.account.id))
}

#[cfg(test)]
mod tests {
    use axum::http::Uri;

    use super::reject_url_credentials;

    /// T-SEC-9 (SEC-7): a credential in the query string is refused.
    #[test]
    fn t_sec_9_a_ticket_in_the_query_is_refused() {
        for uri in [
            "/ws?ticket=abc",
            "/ws?TICKET=abc",
            "/ws?token=abc",
            "/ws?x=1&ticket=abc",
        ] {
            let uri: Uri = uri.parse().expect("TEST: a literal URI must parse");
            assert!(
                reject_url_credentials(&uri).is_err(),
                "T-SEC-9: {uri} must be refused"
            );
        }
    }

    /// SEC-7: an unrelated query string is not a credential.
    #[test]
    fn t_sec_9_a_query_without_a_credential_is_allowed() {
        for uri in ["/ws", "/ws?", "/ws?client=web"] {
            let uri: Uri = uri.parse().expect("TEST: a literal URI must parse");
            assert!(
                reject_url_credentials(&uri).is_ok(),
                "SEC-7: {uri} carries no credential"
            );
        }
    }
}
