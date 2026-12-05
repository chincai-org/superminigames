//! Task T3.4: the WebSocket gateway end to end (PLAN 3.3).
//!
//! Every test here goes through the real TLS 1.3 listener, the real upgrade
//! handler, the real codec and a recording [`LobbyHost`], so what is asserted is
//! what a client gets. The lobby layer itself is a fake on purpose: T3.4 owns the
//! seam, T3.5 fills it in.
//!
//! REQ: SEC-6, SEC-7, SEC-9, SRV-1, SRV-3, SRV-6, SRV-7, SRV-11, SRV-12,
//! LAT-6, LAT-7, TMR-11

mod support;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use sqlx::PgPool;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use superminigames_core::ids::PlayerId;
use superminigames_engine::round::LAG_CAP_MS;
use superminigames_protocol::version::{MAX_MESSAGE_BYTES, PROTOCOL_VERSION};
use superminigames_protocol::{ClientMessage, Envelope, ErrorCode, ServerMessage, encode_client};
use superminigames_server::auth::password::normalize_password;
use superminigames_server::auth::session::SESSION_COOKIE;
use superminigames_server::config::Config;
use superminigames_server::http::auth::lock;
use superminigames_server::http::error::ApiError;
use superminigames_server::storage::NewAccount;
use superminigames_server::ws::host::{
    AttachError, ConnectionId, Frame, HostFuture, LobbyHost, OUTBOUND_CAPACITY, Outbound,
};
use superminigames_server::ws::rtt::RttEwma;

use support::{
    SilentSocket, TestServer, client_frame, config_from_env, https_json, server_message,
    ws_connect, ws_try_connect,
};

/// `close_code::AWAY` from `axum::extract::ws`, spelled out because the wire
/// value is what the client sees (PRO-17).
const AWAY: u16 = 1001;

/// The fixture password (SEC-4 compliant, and long enough for SEC-2).
const PASSWORD: &str = "correct horse battery staple";

// ---------------------------------------------------------------------------
// The lobby seam, recorded
// ---------------------------------------------------------------------------

/// A [`LobbyHost`] that records what the gateway hands it (T3.4).
///
/// It answers OK to every dispatch and, when asked, refuses every attach or
/// every dispatch, which is the whole vocabulary a connection uses.
#[derive(Default)]
struct RecordingHost {
    outbound: Mutex<BTreeMap<PlayerId, Outbound>>,
    attached: Mutex<Vec<(PlayerId, ConnectionId)>>,
    detached: Mutex<Vec<(PlayerId, ConnectionId)>>,
    dispatched: Mutex<Vec<(PlayerId, ClientMessage, u32)>>,
    refuse: Option<AttachError>,
    /// The error every dispatch answers with, when a test sets one (SRV-12).
    refuse_dispatch: Option<ApiError>,
}

impl RecordingHost {
    /// A host that accepts every attach.
    fn accepting() -> Self {
        Self::default()
    }

    /// A host that refuses every attach with `error` (SRV-11).
    fn refusing(error: AttachError) -> Self {
        Self {
            refuse: Some(error),
            ..Self::default()
        }
    }

    /// A host that accepts every attach and refuses every dispatch with
    /// `error`, which is what a full engine inbox looks like at this seam
    /// (SRV-12).
    fn refusing_dispatch(error: ApiError) -> Self {
        Self {
            refuse_dispatch: Some(error),
            ..Self::default()
        }
    }

    fn attached(&self) -> Vec<PlayerId> {
        lock(&self.attached)
            .iter()
            .map(|(player, _)| *player)
            .collect()
    }

    /// The players whose connection closed, in order (SRV-3).
    fn detached(&self) -> Vec<PlayerId> {
        lock(&self.detached)
            .iter()
            .map(|(player, _)| *player)
            .collect()
    }

    /// The `(player, connection)` pairs the gateway registered (SRV-11, SEC-9).
    fn attached_connections(&self) -> Vec<(PlayerId, ConnectionId)> {
        lock(&self.attached).clone()
    }

    /// The `(player, connection)` pairs the gateway released (SRV-3).
    fn detached_connections(&self) -> Vec<(PlayerId, ConnectionId)> {
        lock(&self.detached).clone()
    }

    fn dispatched(&self) -> Vec<(PlayerId, ClientMessage, u32)> {
        lock(&self.dispatched).clone()
    }

    /// The queue one connected player registered (SRV-7).
    fn outbound_for(&self, player: PlayerId) -> Option<Outbound> {
        lock(&self.outbound).get(&player).cloned()
    }
}

impl LobbyHost for RecordingHost {
    fn name(&self) -> &'static str {
        "recording"
    }

    fn attach(
        &self,
        player: PlayerId,
        outbound: Outbound,
    ) -> HostFuture<'_, Result<(), AttachError>> {
        if let Some(error) = self.refuse.clone() {
            return Box::pin(async move { Err(error) });
        }
        lock(&self.outbound).insert(player, outbound.clone());
        lock(&self.attached).push((player, outbound.id()));
        Box::pin(async { Ok(()) })
    }

    fn detach(&self, player: PlayerId, connection: ConnectionId) -> HostFuture<'_, ()> {
        // Only the socket that closed is released: an account may hold several
        // (SEC-9), and dropping a sibling's queue would close a live connection.
        let mut held = lock(&self.outbound);
        let same = held.get(&player).map(Outbound::id) == Some(connection);
        if same {
            held.remove(&player);
        }
        drop(held);
        lock(&self.detached).push((player, connection));
        Box::pin(async {})
    }

    fn dispatch(
        &self,
        player: PlayerId,
        message: ClientMessage,
        lag_credit_ms: u32,
    ) -> HostFuture<'_, Result<(), ApiError>> {
        lock(&self.dispatched).push((player, message, lag_credit_ms));
        if let Some(error) = self.refuse_dispatch.clone() {
            return Box::pin(async move { Err(error) });
        }
        Box::pin(async { Ok(()) })
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Mint a single-use upgrade ticket for `account` (SEC-7).
fn ticket(server: &TestServer, account: Uuid) -> String {
    lock(&server.state().tickets)
        .issue(account, Instant::now())
        .expect("the ticket store has room")
        .token
}

/// The `Authorization` header a native client sends with its ticket (SEC-7).
fn bearer(token: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {token}"))
}

/// The `Cookie` header that carries a session (SEC-6).
fn cookie_header(token: &str) -> (&'static str, String) {
    ("Cookie", format!("{SESSION_COOKIE}={token}"))
}

/// The `Origin` the server accepts, taken from its own configuration (SEC-6).
fn allowed_origin(config: &Config) -> String {
    config
        .allowed_origins
        .first()
        .cloned()
        .expect("SMG_ALLOWED_ORIGINS must name at least one origin")
}

/// Insert an account whose password the server's own pool hashed (T3.3).
async fn seed_account(server: &TestServer, username: &str, verified: bool) -> Uuid {
    let state = server.state();
    let phc = state
        .hashes
        .hash(normalize_password(PASSWORD).expect("the fixture password meets the policy"))
        .await
        .expect("hash the fixture password");
    let id = Uuid::new_v4();
    state
        .store
        .create_account(&NewAccount {
            id,
            username: username.to_owned(),
            password_hash: phc,
            email: format!("{username}@example.test"),
            email_verified_at: verified.then(Utc::now),
        })
        .await
        .expect("insert the fixture account");
    id
}

/// `POST /api/v1/login`, to obtain a session cookie (SEC-6).
async fn post_login(server: &TestServer, username: &str) -> support::HttpResponse {
    https_json(
        server.tls_addr,
        "POST",
        "/api/v1/login",
        &[],
        &serde_json::json!({ "username": username, "password": PASSWORD }),
    )
    .await
    .expect("a login request")
}

/// Read frames until the server closes, and return its close frame.
///
/// This client answers pings with pongs (which `tungstenite` queues and flushes
/// on its next write), so the connection stays alive by design and only a server
/// decision — a slow-consumer disconnect — can end it (SRV-7, T-SRV-7).
async fn close_frame(socket: &mut support::WsClient, within: Duration) -> Option<(u16, String)> {
    let mut seen = Vec::new();
    let closed = tokio::time::timeout(within, async {
        while let Some(frame) = socket.next().await {
            match frame {
                Ok(Message::Close(frame)) => return frame.map(|frame| (frame.code, frame.reason)),
                Ok(Message::Ping(_)) => seen.push("ping"),
                Ok(Message::Pong(_)) => seen.push("pong"),
                Ok(Message::Binary(_)) => seen.push("binary"),
                Ok(Message::Text(_)) => seen.push("text"),
                Ok(Message::Frame(_)) => seen.push("frame"),
                Err(error) => {
                    seen.push("error");
                    eprintln!("the socket errored: {error}");
                    break;
                }
            }
        }
        None
    })
    .await
    .unwrap_or_else(|_| {
        panic!("the server must close the connection within {within:?}; read {seen:?}")
    });
    closed.map(|(code, reason)| (u16::from(code), reason.as_str().to_owned()))
}

/// Read frames until one decodes to `wanted`, or panic after `within`.
async fn next_message(socket: &mut support::WsClient, within: Duration) -> ServerMessage {
    let wanted = tokio::time::timeout(within, async {
        while let Some(frame) = socket.next().await {
            if let Ok(Message::Binary(bytes)) = frame {
                return Some(server_message(&bytes));
            }
        }
        None
    })
    .await
    .expect("the server must answer in time");
    wanted.expect("the server must not close before it answers")
}

/// Poll `probe` until it yields, without a fixed sleep (T-SRV assertions).
async fn wait_for<T>(mut probe: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), async move {
        loop {
            if let Some(value) = probe() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the gateway must reach the awaited state")
}

// ---------------------------------------------------------------------------
// SEC-7, SEC-9: the credential decides the identity, and it cannot ride a URL
// ---------------------------------------------------------------------------

/// T-SEC-7 (SEC-7): a frame that carries a client-supplied score is rejected,
/// so no client value can reach the lobby layer as an outcome.
///
/// The frame is hand-encoded: the typed encoder could not produce a `GameInput`
/// with an extra `score` field, which is exactly the frame this test needs. The
/// same bytes without that field decode, so the rejection is the extra field and
/// not a malformed frame.
#[tokio::test]
async fn t_sec_7_a_client_cannot_supply_a_score() {
    let without = frame_with_a_client_score(false);
    match superminigames_protocol::decode_client(&without) {
        Ok(envelope) => assert!(
            matches!(envelope.msg, ClientMessage::GameInput { .. }),
            "the hand-encoded frame must be a GameInput"
        ),
        Err(error) => panic!("the hand-encoded frame must decode: {error}"),
    }

    let forged = frame_with_a_client_score(true);
    assert!(
        superminigames_protocol::decode_client(&forged).is_err(),
        "SEC-7: an unknown field is what carries a client score"
    );

    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;
    let account = Uuid::new_v4();
    let mut socket = ws_connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, account))]).await;

    socket
        .send(Message::Binary(forged.into()))
        .await
        .expect("the frame reaches the server");

    match next_message(&mut socket, Duration::from_secs(5)).await {
        ServerMessage::Error { code, .. } => assert_eq!(
            code,
            ErrorCode::MalformedMessage,
            "SEC-7, PRO-16: the frame is not a client message"
        ),
        other => panic!("expected a MalformedMessage error, got {other:?}"),
    }
    assert!(
        host.dispatched().is_empty(),
        "SEC-7: the forged score must never reach the lobby layer"
    );

    // PRO-2, PRO-10: the connection cannot recover from a frame it cannot read.
    let (code, _) = close_frame(&mut socket, Duration::from_secs(5))
        .await
        .expect("the server closes a fatal frame");
    assert_eq!(code, 1002, "a protocol error closes with PROTOCOL");
    server.shutdown().await;
}

/// One `GameInput` frame, optionally with the `score` field a client must not
/// have (SEC-7, T-SEC-7).
fn frame_with_a_client_score(with_score: bool) -> Vec<u8> {
    // Envelope `{ v: 1, msg: GameInput { action: [0] } }`, then the extra field
    // a client would need in order to claim a score (SEC-7).
    let mut frame = Vec::from(b"\x82\xa1v\x01\xa3msg\x81\xa9GameInput".as_slice());
    frame.push(if with_score { 0x82 } else { 0x81 });
    frame.extend_from_slice(b"\xa6action\xc4\x01\x00");
    if with_score {
        frame.extend_from_slice(b"\xa5score\x63");
    }
    frame
}
/// T-SEC-9 (SEC-7, SEC-9): a ticket in the query is refused, and a ticket in
/// the `Authorization` header upgrades exactly once.
#[tokio::test]
async fn t_sec_9_a_url_credential_is_refused_and_a_bearer_ticket_is_spent_once() {
    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;

    // SEC-7: a credential in the request line reaches logs, proxies and history.
    // No headers at all are offered, so a refusal here cannot be an
    // authentication failure: there is nothing to authenticate with.
    let refusal = ws_try_connect(server.tls_addr, "/ws?ticket=abc123", &[])
        .await
        .expect_err("a credential in the query must be refused");
    assert_eq!(refusal.status, 401, "body: {}", refusal.body_text());
    assert_eq!(refusal.error_code(), "unauthorized");

    let account = Uuid::new_v4();

    // The rule is about the URL, not about credentials being absent: the same
    // request is still refused with a valid ticket in the header, which is what
    // makes the query path a rejection rather than an authentication miss.
    let valid = ticket(&server, account);
    let refusal = ws_try_connect(server.tls_addr, "/ws?ticket=abc123", &[bearer(&valid)])
        .await
        .expect_err("a query credential is refused even with a valid header");
    assert_eq!(refusal.status, 401, "body: {}", refusal.body_text());
    assert_eq!(refusal.error_code(), "unauthorized");
    assert!(
        host.attached().is_empty(),
        "SEC-7: a refused upgrade must not seat a player"
    );
    let mut socket = ws_connect(server.tls_addr, "/ws", &[bearer(&valid)]).await;
    assert_eq!(
        host.attached(),
        vec![PlayerId(account)],
        "the host must see the account the ticket was minted for"
    );

    // SEC-9: the ticket is spent the moment it is redeemed.
    let refusal = ws_try_connect(server.tls_addr, "/ws", &[bearer(&valid)])
        .await
        .expect_err("a spent ticket must not upgrade again");
    assert_eq!(refusal.status, 401, "body: {}", refusal.body_text());
    assert_eq!(refusal.error_code(), "unauthorized");

    socket.close(None).await.expect("close the socket");
    let detached = wait_for(|| (!host.detached().is_empty()).then(|| host.detached())).await;
    assert_eq!(detached, vec![PlayerId(account)]);
    server.shutdown().await;
}

/// T-SEC-6 (SEC-6): a missing session and a foreign `Origin` are both refused,
/// and the allowed `Origin` with the same session upgrades.
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_6_a_foreign_origin_and_a_missing_session_are_refused(pool: PgPool) {
    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server = TestServer::start_with_pool_and_host(
        &config,
        pool,
        Arc::clone(&host) as Arc<dyn LobbyHost>,
    )
    .await;

    let refusal = ws_try_connect(server.tls_addr, "/ws", &[])
        .await
        .expect_err("an unauthenticated upgrade must be refused");
    assert_eq!(refusal.status, 401, "body: {}", refusal.body_text());
    assert_eq!(refusal.error_code(), "unauthorized");

    let id = seed_account(&server, "alice", true).await;
    let login = post_login(&server, "alice").await;
    assert_eq!(login.status, 200, "body: {}", login.body_text());
    let cookie = cookie_header(login.session_token().expect("login sets a session cookie"));

    // The cookie is attached by the browser automatically, so a hostile page
    // could ride it; that is what the Origin check is for (SEC-6).
    let refusal = ws_try_connect(
        server.tls_addr,
        "/ws",
        &[
            cookie.clone(),
            ("Origin", "https://evil.example".to_owned()),
        ],
    )
    .await
    .expect_err("a foreign Origin must be refused");
    assert_eq!(refusal.status, 401, "body: {}", refusal.body_text());
    assert_eq!(refusal.error_code(), "unauthorized");

    let socket = ws_connect(
        server.tls_addr,
        "/ws",
        &[cookie, ("Origin", allowed_origin(&config))],
    )
    .await;
    assert_eq!(host.attached(), vec![PlayerId(id)]);
    drop(socket);
    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// SRV-1, SRV-3: a silent client is disconnected, and the engine is told
// ---------------------------------------------------------------------------

/// T-SRV-1 (SRV-1, SRV-3): 15 seconds of silence ends the connection with
/// `AWAY`, and the lobby layer is told the player is gone exactly once.
#[tokio::test]
async fn t_srv_1_silence_ends_the_connection() {
    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;

    let account = Uuid::new_v4();
    // A real client answers every ping, so silence needs a hand-rolled one: this
    // socket reads frames and writes nothing at all (SRV-3).
    let mut socket =
        SilentSocket::connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, account))])
            .await
            .expect("the upgrade succeeds");

    let closed = tokio::time::timeout(Duration::from_secs(30), socket.read_close())
        .await
        .expect("the server closes the silent connection")
        .expect("the frame stream stays readable");
    match closed {
        Some((code, reason, pings)) => {
            assert_eq!(code, AWAY, "SRV-1: a silent client is away, not in error");
            assert_eq!(reason, "lost");
            // SRV-3, LAT-6: the gateway probes a lobby every 5 s, so a 15 s
            // window cannot pass without at least two pings. Without this the
            // cadence constants would be pinned by nothing.
            assert!(
                pings >= 2,
                "SRV-3: the server must probe a silent lobby, saw {pings} pings"
            );
        }
        None => panic!("SRV-1: the server must send a close frame, not drop the TCP stream"),
    }

    let detached = wait_for(|| (!host.detached().is_empty()).then(|| host.detached())).await;
    assert_eq!(
        detached,
        vec![PlayerId(account)],
        "SRV-3: the engine must be told the player is gone"
    );
    // SRV-3, SRV-11: the release names the very connection the attach registered,
    // which is what lets a multi-connection account close one socket and keep the
    // others; a player-only detach would silently release whichever queue was
    // last registered (SEC-9).
    let attached = host.attached_connections();
    assert_eq!(
        host.detached_connections(),
        attached,
        "SRV-3: the detach reports the connection the attach registered"
    );
    assert_eq!(host.attached(), vec![PlayerId(account)]);
    server.shutdown().await;
}

/// T-PRO-5 (PRO-10): a message over 64 KiB is rejected with `MalformedMessage`,
/// not silently dropped with the socket.
///
/// The frame is one byte past the protocol limit and is written by
/// [`SilentSocket`], because `tokio-tungstenite` enforces the same limit on its
/// own and would refuse to send the frame the gateway has to answer.
#[tokio::test]
async fn t_pro_5_a_message_over_64_kib_is_malformed() {
    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;

    let account = Uuid::new_v4();
    let mut socket =
        SilentSocket::connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, account))])
            .await
            .expect("the upgrade succeeds");

    let oversize = vec![0_u8; MAX_MESSAGE_BYTES + 1];
    socket
        .write_binary(&oversize)
        .await
        .expect("the frame reaches the server");

    // PRO-10: the answer is the structured error a client can act on, and only
    // then the protocol close (PRO-2, PRO-17).
    let mut error = None;
    let mut closed = None;
    while closed.is_none() {
        let frame = tokio::time::timeout(Duration::from_secs(10), socket.read_frame())
            .await
            .expect("the server answers an oversize frame")
            .expect("the frame stream stays readable");
        let Some((opcode, payload)) = frame else {
            break;
        };
        match opcode {
            // Ping: this client stays silent on purpose (SRV-3).
            0x9 => {}
            0x2 => {
                error = Some(
                    superminigames_protocol::decode_server(&payload)
                        .expect("a server envelope")
                        .msg,
                )
            }
            0x8 => closed = Some(close_payload_of(&payload)),
            other => panic!("unexpected frame opcode {other}"),
        }
    }

    match error {
        Some(ServerMessage::Error { code, .. }) => assert_eq!(
            code,
            ErrorCode::MalformedMessage,
            "PRO-10: a message over 64 KiB is a malformed message"
        ),
        other => panic!("PRO-10: expected a MalformedMessage error, got {other:?}"),
    }
    assert_eq!(closed, Some((1002, String::from("protocol error"))));
    assert!(
        host.dispatched().is_empty(),
        "PRO-10: an oversize frame must not reach the lobby layer"
    );
    server.shutdown().await;
}

/// The code and reason of a close frame (RFC 6455 5.5.1).
fn close_payload_of(payload: &[u8]) -> (u16, String) {
    assert!(payload.len() >= 2, "a close frame carries a code");
    let code = u16::from_be_bytes([payload[0], payload[1]]);
    (code, String::from_utf8_lossy(&payload[2..]).into_owned())
}

// ---------------------------------------------------------------------------
// PRO-2: a wrong version is answered, then closed
// ---------------------------------------------------------------------------

/// T-PRO-2 (PRO-2, PRO-8): a frame whose `v` is not `PROTOCOL_VERSION` is
/// answered with exactly one `ProtocolMismatch` and then closed with
/// `PROTOCOL`, so a client cannot keep talking on a version this build does not
/// speak.
///
/// The frame is written by the protocol crate's own encoder from an
/// [`Envelope`] whose version field is public, so the only thing that differs
/// from a frame this build sends is that one number: no hand-patched bytes.
#[tokio::test]
async fn t_pro_2_a_wrong_version_is_answered_then_closed() {
    // TEST: T-PRO-2
    // REQ: PRO-2, PRO-8
    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;

    let account = Uuid::new_v4();
    let mut socket =
        SilentSocket::connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, account))])
            .await
            .expect("the upgrade succeeds");

    let frame = encode_client(&Envelope {
        v: PROTOCOL_VERSION + 1,
        msg: ClientMessage::ListPublicLobbies,
    })
    .expect("a client frame encodes");
    socket
        .write_binary(&frame)
        .await
        .expect("the frame reaches the server");

    // PRO-8: the structured answer names the rule in its `code`. Only pings can
    // arrive before it, because this client never speaks first again (SRV-3).
    let answer = loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), socket.read_frame())
            .await
            .expect("the server answers a wrong version")
            .expect("the frame stream stays readable");
        let Some((opcode, payload)) = frame else {
            panic!("PRO-2: the server must answer before it closes")
        };
        match opcode {
            // Ping: this client stays silent on purpose (SRV-3).
            0x9 => {}
            0x2 => {
                break superminigames_protocol::decode_server(&payload)
                    .expect("a server envelope")
                    .msg;
            }
            0x8 => panic!("PRO-2: the server must answer a wrong version before it closes"),
            other => panic!("unexpected frame opcode {other}"),
        }
    };
    match answer {
        ServerMessage::Error { code, .. } => assert_eq!(
            code,
            ErrorCode::ProtocolMismatch,
            "PRO-2: a wrong version is a protocol mismatch"
        ),
        other => panic!("PRO-2: expected a protocol mismatch error, got {other:?}"),
    }

    // PRO-2: one answer and then the close. `read_close` ignores pings and
    // refuses any other frame, so a second data frame fails this assertion
    // instead of passing unnoticed.
    let (code, reason, _) = tokio::time::timeout(Duration::from_secs(10), socket.read_close())
        .await
        .expect("the server closes a wrong version")
        .expect("PRO-2: the answer is the last frame before the close")
        .expect("PRO-2: the server sends a close frame, not a bare TCP end");
    assert_eq!(code, 1002, "PRO-2: a wrong version closes with PROTOCOL");
    assert_eq!(reason, "protocol error");
    assert!(
        host.dispatched().is_empty(),
        "PRO-2: a wrong version must not reach the lobby layer"
    );
    server.shutdown().await;
}

/// T-SRV-6 (SRV-6): the identity belongs to the account, so reconnecting
/// resumes the same `PlayerId` instead of minting a new one.
#[tokio::test]
async fn t_srv_6_a_reconnect_resumes_the_same_player() {
    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;

    let account = Uuid::new_v4();
    let first = ws_connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, account))]).await;
    assert_eq!(host.attached(), vec![PlayerId(account)]);
    drop(first);
    wait_for(|| (!host.detached().is_empty()).then_some(())).await;

    let _second = ws_connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, account))]).await;
    assert_eq!(
        host.attached(),
        vec![PlayerId(account), PlayerId(account)],
        "T-SRV-6: a reconnect must resume the account's player id"
    );

    // A different account is a different player, so the id is not per socket.
    let other = Uuid::new_v4();
    let _third = ws_connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, other))]).await;
    assert_eq!(host.attached().last(), Some(&PlayerId(other)));
    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// SRV-7: a slow client is disconnected, and the engine is never blocked
// ---------------------------------------------------------------------------

/// T-SRV-7 (SRV-7): a full outbound queue refuses the frame without waiting
/// (so the engine's event pump cannot be blocked by one stalled socket) and the
/// connection is closed with `AWAY`.
///
/// No engine is spawned behind the seam: wiring one is the `LobbyHost`
/// implementation of T3.5, and an actor the gateway never talks to would make
/// the "engine keeps running" half of the test unfalsifiable.
#[tokio::test]
async fn t_srv_7_a_slow_client_is_disconnected_and_the_engine_keeps_running() {
    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;

    let player = PlayerId(Uuid::new_v4());
    let mut socket = ws_connect(
        server.tls_addr,
        "/ws",
        &[bearer(&ticket(&server, player.0))],
    )
    .await;
    let outbound = host
        .outbound_for(player)
        .expect("the connection registers its queue on attach");

    // One engine tick's worth of frames, with no await in between: the
    // connection cannot drain the queue while the host is filling it (SRV-7).
    for _ in 0..OUTBOUND_CAPACITY {
        assert!(outbound.try_send(Frame::plain(vec![0u8])));
    }
    let started = Instant::now();
    assert!(
        !outbound.try_send(Frame::plain(vec![0u8])),
        "SRV-7: the frame that does not fit must be refused"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "SRV-7: refusing a frame must not wait on the socket"
    );

    let (code, reason) = close_frame(&mut socket, Duration::from_secs(5))
        .await
        .expect("the server closes the slow client");
    assert_eq!(code, AWAY);
    assert_eq!(reason, "slow");
    let detached = wait_for(|| (!host.detached().is_empty()).then(|| host.detached())).await;
    assert_eq!(detached, vec![player]);
    server.shutdown().await;
}

/// An attach the lobby layer refuses is answered with an HTTP status before the
/// socket is handed over (SRV-7, PERF-7). There is no `T-SRV-11` in SPEC
/// section 17, so this test carries no spec test ID.
// TEST: none (the seam's refusal path; SPEC section 17 has no test for it)
// REQ: SRV-7, PERF-7
#[tokio::test]
async fn an_attach_refusal_is_an_http_status() {
    let config = config_from_env();
    let host = Arc::new(RecordingHost::refusing(AttachError::Busy));
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;

    let refusal = ws_try_connect(
        server.tls_addr,
        "/ws",
        &[bearer(&ticket(&server, Uuid::new_v4()))],
    )
    .await
    .expect_err("a refused attach must not upgrade");
    assert_eq!(refusal.status, 503, "body: {}", refusal.body_text());
    assert_eq!(refusal.error_code(), "server_busy");
    assert!(host.attached().is_empty(), "the host refused the seat");
    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// SRV-12: a command the engine cannot take is answered, never dropped
// ---------------------------------------------------------------------------

/// T-SRV-9 (SRV-12): a dispatch the lobby layer refuses because the engine's
/// inbox is full is answered with exactly one `Error { code: server_busy }`, and
/// the connection stays open for the next command.
///
/// The full inbox itself is proved in `superminigames-engine`, whose
/// `t_srv_9_a_full_inbox_is_busy_and_is_never_dropped_silently` polls the
/// handle without yielding, so the second `try_send` meets a full inbox
/// deterministically. The same state cannot be reached honestly over a live
/// socket: a connection has at most one command in flight (it reads the answer
/// before the next frame), so a full inbox would need a second writer racing
/// this test. What this test pins is the gateway's half of SRV-12 — that the
/// refusal becomes an answer rather than a dropped command or a closed socket.
#[tokio::test]
async fn t_srv_9_a_busy_dispatch_is_answered_and_keeps_the_connection() {
    // TEST: T-SRV-9
    // REQ: SRV-12
    let config = config_from_env();
    let host = Arc::new(RecordingHost::refusing_dispatch(ApiError::new(
        ErrorCode::ServerBusy,
        "the engine inbox is full",
    )));
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;

    let account = Uuid::new_v4();
    let mut socket = ws_connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, account))]).await;

    socket
        .send(client_frame(ClientMessage::ListPublicLobbies))
        .await
        .expect("send a command");
    match next_message(&mut socket, Duration::from_secs(5)).await {
        ServerMessage::Error { code, message } => {
            assert_eq!(
                code,
                ErrorCode::ServerBusy,
                "SRV-12: a refused command is answered `ServerBusy`"
            );
            assert_eq!(
                message, "the engine inbox is full",
                "SRV-12: the answer carries the lobby layer's own message"
            );
        }
        other => panic!("SRV-12: expected a server_busy error, got {other:?}"),
    }
    assert_eq!(
        host.dispatched().len(),
        1,
        "SRV-12: the command reached the lobby layer exactly once"
    );

    // SRV-12 is about that one command, not the connection: the next one is
    // served, which a pong proves on the very same socket.
    socket
        .send(client_frame(ClientMessage::Ping { nonce: 3 }))
        .await
        .expect("send a ping");
    match next_message(&mut socket, Duration::from_secs(5)).await {
        ServerMessage::Pong { nonce } => assert_eq!(nonce, 3),
        other => panic!("SRV-12: the connection must stay open, got {other:?}"),
    }
    server.shutdown().await;
}

// ---------------------------------------------------------------------------
// LAT-4, LAT-6, LAT-7: the server measures the lag credit, the client does not
// ---------------------------------------------------------------------------

/// T-LAT-4 (LAT-6, LAT-7, TMR-11): the lag credit a connection passes to the
/// lobby layer is the server's own estimate, and a client cannot raise it.
#[tokio::test]
async fn t_lat_4_a_client_cannot_choose_its_own_lag_credit() {
    // LAT-6: an unsolicited pong is not a sample, so it cannot inflate the EWMA.
    let mut rtt = RttEwma::default();
    assert_eq!(
        rtt.lag_credit_ms(),
        0,
        "an unseen connection owes no credit"
    );
    assert!(
        rtt.pong_received(Instant::now()).is_none(),
        "LAT-6: a pong the server never asked for is ignored"
    );

    // A real round trip is measured, and the credit it produces is capped.
    let sent = Instant::now();
    rtt.ping_sent(sent);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let sample = rtt
        .pong_received(Instant::now())
        .expect("a measured sample");
    assert!(
        sample >= 20,
        "the sample is the server's own clock: {sample}"
    );
    assert!(
        rtt.lag_credit_ms() <= LAG_CAP_MS,
        "LAT-7: the credit stays under the per-input cap"
    );

    // The wire has no field for a client value (T-LAT-4): a `Ping` only carries
    // its nonce, and answering it does not touch the estimator.
    let config = config_from_env();
    let host = Arc::new(RecordingHost::accepting());
    let server =
        TestServer::start_with_host(&config, Arc::clone(&host) as Arc<dyn LobbyHost>).await;
    let account = Uuid::new_v4();
    let mut socket = ws_connect(server.tls_addr, "/ws", &[bearer(&ticket(&server, account))]).await;

    socket
        .send(client_frame(ClientMessage::Ping { nonce: 999_999 }))
        .await
        .expect("send a ping");
    match next_message(&mut socket, Duration::from_secs(5)).await {
        ServerMessage::Pong { nonce } => assert_eq!(nonce, 999_999),
        other => panic!("expected a pong, got {other:?}"),
    }

    socket
        .send(client_frame(ClientMessage::SetReady { ready: true }))
        .await
        .expect("send a ready flag");
    let dispatched = wait_for(|| (!host.dispatched().is_empty()).then(|| host.dispatched())).await;
    let (player, message, credit) = dispatched.first().cloned().expect("one dispatch");
    assert_eq!(player, PlayerId(account));
    assert!(
        matches!(message, ClientMessage::SetReady { ready: true }),
        "the gateway forwards the decoded message: {message:?}"
    );
    // LAT-7, T-LAT-4: the credit is bounded by the server's own cap. It is not
    // asserted to be exactly zero, because on a loaded machine a real heartbeat
    // round trip can land before this dispatch, and that credit would be
    // legitimately the server's measurement. The nonce the client chose above is
    // larger than the cap, so `credit <= LAG_CAP_MS` also excludes it: no value
    // the client sent can become a credit.
    assert!(
        credit <= LAG_CAP_MS,
        "T-LAT-4: the credit is the server's estimate, not the client's: {credit}"
    );
    server.shutdown().await;
}
