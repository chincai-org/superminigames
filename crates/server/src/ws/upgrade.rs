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
//!
//! The registration made before the handshake is released by all three exits the
//! host's detach has to cover: the awaited call at the end of
//! [`connection::serve`], the `DetachOnDrop` guard if that task unwinds, and
//! `failed_upgrade` when axum's own upgrade task never reaches the socket
//! callback at all.

use std::net::SocketAddr;

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{ConnectInfo, State};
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
use crate::ws::host::{ConnectionId, OUTBOUND_CAPACITY, Outbound};

/// `GET /ws` (PLAN 3.2, PLAN 3.3).
///
/// # Errors
/// An [`ApiError`] for every rejection, which becomes the HTTP status of the
/// failed handshake: `401` for a missing, spent or unproven credential, `404` for
/// a lobby that is gone and `503` at the live-match limit. A spent ticket is an
/// unproven credential, not a rate limit: the store drops it on redeem (SEC-9).
pub async fn upgrade(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    uri: Uri,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    reject_url_credentials(&uri)?;

    // SEC-9: the per-IP connection cap is spent before the credential is even
    // looked up, so an address that is over its limit cannot spend the ticket
    // store, the hash pool or a single engine command (SRV-11). The slot is
    // released by `Drop` inside the upgraded task, which is the one exit every
    // path shares, including a transport error.
    let slot = state
        .connections
        .admit(peer.ip(), state.config.max_connections_per_ip)
        .ok_or_else(|| {
            ApiError::new(
                ErrorCode::RateLimited,
                "too many connections from this address",
            )
        })?;
    let player = identify(&state, &headers).await?;

    // SRV-7: the queue is created here, before the host ever sees a handle, so
    // there is no way for a host to register a connection nobody drains and no
    // way for one to be unbounded. The receiver stays in this task's future.
    let (outbound, queue, slow) = Outbound::bounded(OUTBOUND_CAPACITY);
    // SEC-9, SRV-3: the tag is copied out before the host takes the handle, so
    // the socket loop can name the connection it must release on exit.
    let connection = outbound.id();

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

    // SRV-3, SRV-11: axum spawns its own task for the handshake, and a client
    // that completes the request and then drops TCP/TLS before the 101 makes
    // that task return without ever running the callback below. The attach has
    // already registered the queue and told the engine the player is present, so
    // this callback is the only place that can give the registration back.
    let failed = state.clone();
    let upgrade = upgrade.on_failed_upgrade(move |error| {
        tracing::warn!(
            player = ?player,
            connection = ?connection,
            %error,
            "the websocket handshake failed after the attach"
        );
        failed_upgrade(failed, player, connection);
    });

    Ok(upgrade.on_upgrade(move |socket| async move {
        // SEC-9: holding the slot for the life of the socket is what makes the
        // count a count of live connections rather than of handshakes.
        let _slot = slot;
        // SRV-3: armed here, disarmed after the awaited detach, so a panic or an
        // abort of this task still releases the registration exactly once.
        let release = DetachOnDrop {
            state: state.clone(),
            player,
            connection,
            armed: true,
        };
        connection::serve(state, player, peer, connection, queue, slow, socket).await;
        release.disarm();
    }))
}

/// Releases a registration whose socket never finished (SRV-3, SRV-11).
///
/// The detach is spawned rather than awaited: it runs in axum's upgrade task or
/// in the unwinding task's `Drop`, neither of which may block on the engine
/// (SRV-7, SRV-12), and the host does not need its answer.
fn failed_upgrade(state: AppState, player: PlayerId, connection: ConnectionId) {
    tokio::spawn(async move {
        state.host.detach(player, connection).await;
    });
}

/// Releases the connection's registration if the serving task is dropped without
/// reaching the awaited detach (SRV-3).
///
/// [`connection::serve`] detaches normally on every return path, so the guard is
/// armed only as a backstop: a panic inside the task or an abort of the spawned
/// future would otherwise leave the player registered forever (the queue entry,
/// the engine's `connected: true` and one SEC-9 per-account slot).
struct DetachOnDrop {
    state: AppState,
    player: PlayerId,
    connection: ConnectionId,
    armed: bool,
}

impl DetachOnDrop {
    /// Marks the registration as released, so the drop below does nothing.
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for DetachOnDrop {
    fn drop(&mut self) {
        if self.armed {
            tracing::warn!(
                player = ?self.player,
                connection = ?self.connection,
                "the connection task ended without detaching"
            );
            failed_upgrade(self.state.clone(), self.player, self.connection);
        }
    }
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
