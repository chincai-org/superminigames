#![forbid(unsafe_code)]
//! A scripted bot client for the `smg.v1` gateway (T3.7).
//!
//! This is a tool, not a product: `crates/server/tests/e2e.rs` drives two
//! [`Bot`]s through the real TLS listener to prove that a match can be played
//! from the wire end to end, and the `smg-botclient` binary exposes the same
//! client for a manual run.
//!
//! A bot holds no credential of its own (SEC-7). The caller mints a single-use
//! WebSocket ticket and passes it in, exactly as `POST /api/v1/ws-ticket` hands
//! one to a browser; there is no HTTP client here, no signup and no session
//! handling, so a bot can never be the reason an account exists.
//!
//! A few client messages carry a `superminigames-core` type
//! (`GameAction`, `GameFilterMode`, `JoinCode`), so this crate depends on `core`
//! exactly as `superminigames-client` does and builds those messages field by
//! field (spec 1.1). Nothing here goes through a serialized form: the unit tests
//! encode a built message with the protocol codec and decode it back, so a frame
//! is never trusted that a server would reject.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::pem::PemObject;
use superminigames_core::config::GameFilterMode;
use superminigames_core::game::GameAction;
use superminigames_core::ids::JoinCode;
use superminigames_protocol::{
    ClientMessage, Envelope, ErrorCode, LobbyConfig, LobbyRef, LobbyVisibility, ProtocolError,
    RankEntry, ServerMessage, decode_server, encode_client,
};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

/// The subprotocol the gateway selects (PLAN 3.3).
pub const SUBPROTOCOL: &str = "smg.v1";

/// The upgrade path of the public router (`GET /ws`).
pub const WS_PATH: &str = "/ws";

/// The variable naming the certificate to pin, the one the server's own harness
/// reads.
pub const CERT_ENV: &str = "SMG_TLS_CERT";

/// The name the pinned certificate was issued for.
const SERVER_NAME: &str = "localhost";

/// The socket a [`Bot`] speaks on.
pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Everything a bot run can fail on.
///
/// A refusal or an `Error` frame is a value, never a panic, so a caller asserts
/// on the code instead of on a closed socket (PRO-8).
#[derive(Debug, thiserror::Error)]
pub enum BotError {
    /// The environment does not name a certificate to pin.
    #[error("{CERT_ENV} is not set, so there is no certificate to pin")]
    MissingCertificate,
    /// The pinned certificate could not be read or decoded.
    #[error("the pinned certificate at {path} could not be read: {reason}")]
    Certificate {
        /// The file that was read.
        path: PathBuf,
        /// Why it failed.
        reason: String,
    },
    /// The TLS client configuration or the upgrade request was rejected.
    #[error("the TLS client configuration was rejected: {0}")]
    Tls(String),
    /// The upgrade was refused with an HTTP status.
    #[error("the upgrade was refused with {status}: {body}")]
    Refused {
        /// The HTTP status of the refused handshake.
        status: u16,
        /// The body the server answered, as text.
        body: String,
    },
    /// The gateway did not select `smg.v1`.
    #[error("the gateway selected {selected:?} instead of {SUBPROTOCOL}")]
    Subprotocol {
        /// What the handshake answered, if anything.
        selected: Option<String>,
    },
    /// The transport failed.
    #[error("the websocket transport failed: {0}")]
    Transport(#[from] tokio_tungstenite::tungstenite::Error),
    /// A socket could not be created, bound or connected (T4.4 load test).
    #[error("the socket could not be prepared: {0}")]
    Io(#[from] std::io::Error),
    /// The server sent a frame this build cannot decode.
    #[error("the server sent a frame this build cannot decode: {0}")]
    Protocol(#[from] ProtocolError),
    /// The server answered `Error { code }` (PRO-8).
    #[error("the server answered {code:?}: {message}")]
    Server {
        /// The structured code a client branches on.
        code: ErrorCode,
        /// The server's text, for a human only.
        message: String,
    },
    /// A client message could not be built (PRO-6).
    #[error("{message} could not be built: {reason}")]
    Message {
        /// The message the caller asked for.
        message: &'static str,
        /// Why the protocol rejected the value.
        reason: String,
    },
    /// Nothing arrived within the bound the caller gave.
    #[error("nothing arrived while waiting for {waiting_for} within {after:?}")]
    Timeout {
        /// What the caller was waiting for.
        waiting_for: &'static str,
        /// How long it was given.
        after: Duration,
    },
    /// The socket closed before the awaited message arrived.
    #[error("the socket closed while waiting for {waiting_for}")]
    Closed {
        /// What the caller was waiting for.
        waiting_for: &'static str,
    },
}

impl BotError {
    /// The structured code of a server rejection, if this error is one (PRO-8).
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Server { code, .. } => Some(*code),
            _ => None,
        }
    }
}

/// A certificate verifier that trusts exactly the certificate it was given.
///
/// The test certificate is signed by a local CA that is in no trust store, so a
/// root-store check cannot accept it. Pinning the leaf exercises a real
/// handshake and still rejects every other certificate, and the handshake
/// signatures are verified with the `ring` provider exactly as the server's own
/// harness does (T3.4).
#[derive(Debug)]
struct PinnedCertVerifier {
    cert: rustls::pki_types::CertificateDer<'static>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() == self.cert.as_ref() {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// A TLS 1.3 client configuration trusting exactly `cert` (SEC-1).
///
/// # Errors
/// [`BotError::Certificate`] when the file cannot be read, [`BotError::Tls`]
/// when `rustls` rejects the configuration.
pub fn pinned_client_config(cert: &Path) -> Result<Arc<rustls::ClientConfig>, BotError> {
    let cert = resolve_cert(cert);
    let leaf = rustls::pki_types::CertificateDer::from_pem_file(&cert).map_err(|error| {
        BotError::Certificate {
            path: cert.clone(),
            reason: error.to_string(),
        }
    })?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(PinnedCertVerifier {
        cert: leaf,
        provider: Arc::clone(&provider),
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| BotError::Tls(error.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Resolve a possibly-relative certificate path against the workspace root.
///
/// `.env` writes `./localhost.pem`, which is relative to the repository root,
/// while cargo runs a test from the package directory.
fn resolve_cert(path: &Path) -> PathBuf {
    if path.is_absolute() || path.exists() {
        return path.to_path_buf();
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let candidate = workspace.join(path);
    if candidate.exists() {
        candidate
    } else {
        path.to_path_buf()
    }
}

/// A `JoinLobby { target: LobbyRef::Code(code) }` (PRO-6, PRO-20).
///
/// # Errors
/// [`BotError::Message`] when the code is not six characters from `A-Z` and `0-9`
/// (TYP-1); the server would answer `InvalidJoinCode` to it, so refuse it here.
pub fn join_lobby(code: &str) -> Result<ClientMessage, BotError> {
    let code = JoinCode::new(code).map_err(|error| BotError::Message {
        message: "JoinLobby",
        reason: error.to_string(),
    })?;
    Ok(ClientMessage::JoinLobby {
        target: LobbyRef::Code(code),
    })
}

/// A `CreateLobby` for a public lobby with `rounds` slots (PRO-6, PRO-16).
///
/// The game filter is the empty ban list, so every registered game is eligible
/// (RND-4). The seed is not part of a `LobbyConfig`: the server draws it at
/// `StartMatch` (SRV-10). The engine validates the ranges and answers a refusal
/// with a typed code, so there is nothing to check before sending.
pub fn create_lobby(
    rounds: u32,
    round_time_limit_secs: u64,
    max_absent_round_starts: u32,
) -> ClientMessage {
    ClientMessage::CreateLobby {
        config: LobbyConfig {
            rounds,
            round_time_limit_secs,
            max_absent_round_starts,
            filter: GameFilterMode::BanList(Vec::new()),
        },
        visibility: LobbyVisibility::Public,
    }
}

/// A `GameInput` carrying `action` as the game's own bytes (PRO-12, GAM-6).
///
/// The payload is opaque to the engine, so any bytes build a message; the game
/// decides whether they are an action it accepts (GAM-4, GAM-5).
pub fn game_input(action: &[u8]) -> ClientMessage {
    ClientMessage::GameInput {
        action: GameAction(action.to_vec()),
    }
}

/// One connected bot.
///
/// Every message the bot sees is kept in [`Bot::seen`], so a caller can report
/// the whole trace after the fact instead of logging inside the read loop.
pub struct Bot {
    socket: Socket,
    seen: Vec<ServerMessage>,
    /// Frames read while keeping the socket alive that the caller has not asked
    /// for yet. A barrier keepalive must not swallow the next real event.
    deferred: VecDeque<ServerMessage>,
}

impl Bot {
    /// Connect to `addr` with the single-use `ticket` (SEC-7).
    ///
    /// The certificate is the one `CERT_ENV` names; the handshake offers and
    /// asserts `smg.v1` (PLAN 3.3).
    ///
    /// # Errors
    /// [`BotError::MissingCertificate`] when the environment does not name one,
    /// plus everything [`Bot::connect_with_cert`] can return.
    pub async fn connect(addr: SocketAddr, ticket: &str) -> Result<Self, BotError> {
        let cert = std::env::var(CERT_ENV).map_err(|_| BotError::MissingCertificate)?;
        Self::connect_with_cert(addr, ticket, Path::new(&cert)).await
    }

    /// Connect to `addr`, pinning `cert` instead of reading `CERT_ENV`.
    ///
    /// # Errors
    /// [`BotError::Certificate`] or [`BotError::Tls`] from the client
    /// configuration, [`BotError::Refused`] when the upgrade is refused,
    /// [`BotError::Subprotocol`] when the gateway does not select `smg.v1`, and
    /// [`BotError::Transport`] when the handshake or socket fails.
    pub async fn connect_with_cert(
        addr: SocketAddr,
        ticket: &str,
        cert: &Path,
    ) -> Result<Self, BotError> {
        let tcp = TcpStream::connect(addr).await?;
        Self::handshake(tcp, addr, ticket, cert).await
    }

    /// Connect from a chosen local address (T4.4 load test).
    ///
    /// The load test gives every bot pair its own loopback source address, so
    /// one run stays under the per-peer connection cap (SEC-9) without the
    /// server having to relax it.
    ///
    /// # Errors
    /// [`BotError::Io`] when the socket cannot be prepared or bound, plus
    /// everything [`Bot::connect_with_cert`] can return.
    pub async fn connect_from_with_cert(
        addr: SocketAddr,
        local: SocketAddr,
        ticket: &str,
        cert: &Path,
    ) -> Result<Self, BotError> {
        let socket = tokio::net::TcpSocket::new_v4()?;
        socket.set_reuseaddr(true)?;
        socket.bind(local)?;
        let tcp = socket.connect(addr).await?;
        Self::handshake(tcp, addr, ticket, cert).await
    }

    /// Upgrade an established socket to `wss://` and assert `smg.v1`.
    ///
    /// # Errors
    /// Everything [`Bot::connect_with_cert`] documents, minus the connect.
    async fn handshake(
        tcp: TcpStream,
        addr: SocketAddr,
        ticket: &str,
        cert: &Path,
    ) -> Result<Self, BotError> {
        // PRO-11/LAT-1: no Nagle delay on a latency-sensitive socket.
        tcp.set_nodelay(true)?;
        let config = pinned_client_config(cert)?;
        // The URI names the pinned certificate's own name, because SNI is
        // checked against it (the server's harness builds the same URI).
        let uri: tokio_tungstenite::tungstenite::http::Uri =
            format!("wss://{SERVER_NAME}:{}{WS_PATH}", addr.port())
                .parse()
                .map_err(|error| BotError::Tls(format!("the upgrade URI is invalid: {error}")))?;
        let mut request = uri
            .into_client_request()
            .map_err(|error| BotError::Tls(format!("the upgrade request is invalid: {error}")))?;
        // PLAN 3.3: the client offers the gateway's subprotocol, so a build that
        // speaks another version is told before a frame is sent.
        request.headers_mut().insert(
            HeaderName::from_static("sec-websocket-protocol"),
            HeaderValue::from_static(SUBPROTOCOL),
        );
        let bearer = format!("Bearer {ticket}");
        request.headers_mut().insert(
            HeaderName::from_static("authorization"),
            HeaderValue::from_str(&bearer)
                .map_err(|error| BotError::Tls(format!("the ticket is not a header: {error}")))?,
        );

        let (socket, response) = match tokio_tungstenite::client_async_tls_with_config(
            request,
            tcp,
            None,
            Some(Connector::Rustls(config)),
        )
        .await
        {
            Ok(connected) => connected,
            Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
                let status = response.status().as_u16();
                let body = response
                    .body()
                    .as_ref()
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                    .unwrap_or_default();
                return Err(BotError::Refused { status, body });
            }
            Err(error) => return Err(BotError::Transport(error)),
        };

        let selected = response
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        if selected.as_deref() != Some(SUBPROTOCOL) {
            return Err(BotError::Subprotocol { selected });
        }

        Ok(Self {
            socket,
            seen: Vec::new(),
            deferred: VecDeque::new(),
        })
    }

    /// Send an application-level ping and wait for its matching pong (LAT-6).
    ///
    /// The load-test harness sends this while a match waits at the measurement
    /// barrier, so an idle socket still carries traffic and the server's
    /// 15-second lost-peer timer (SRV-3) does not drop it.
    ///
    /// # Errors
    /// [`BotError::Timeout`] when no matching pong arrives, plus transport and
    /// protocol errors from sending and reading frames.
    pub async fn ping(&mut self, nonce: u64, within: Duration) -> Result<(), BotError> {
        self.send(ClientMessage::Ping { nonce }).await?;
        loop {
            let message = tokio::time::timeout(within, self.recv_frame("the matching pong"))
                .await
                .map_err(|_| BotError::Timeout {
                    waiting_for: "the matching pong",
                    after: within,
                })??;
            match message {
                ServerMessage::Pong { nonce: got } if got == nonce => return Ok(()),
                // Anything else arrived before the pong: keep it for the caller
                // instead of dropping the event it is waiting for.
                other => self.deferred.push_back(other),
            }
        }
    }

    /// Every message this bot has seen, in order.
    pub fn seen(&self) -> &[ServerMessage] {
        &self.seen
    }

    /// Close the socket and hand back the frames this bot saw before the drop.
    ///
    /// The bot is consumed: the WebSocket cannot be used once its close frame
    /// has gone out, so a caller that wants to reconnect builds a new [`Bot`]
    /// with a fresh ticket (SEC-7).
    ///
    /// A peer that is already gone is a normal disconnect, not an error; any
    /// other transport failure while writing the close frame is reported.
    ///
    /// # Errors
    /// [`BotError::Transport`] when the close frame cannot be written for a
    /// reason other than the connection already being closed.
    pub async fn disconnect(mut self) -> Result<Vec<ServerMessage>, BotError> {
        match self.socket.send(Message::Close(None)).await {
            Ok(())
            | Err(tokio_tungstenite::tungstenite::Error::ConnectionClosed)
            | Err(tokio_tungstenite::tungstenite::Error::AlreadyClosed) => Ok(self.seen),
            Err(error) => Err(BotError::Transport(error)),
        }
    }

    /// Send one client message as a binary frame (PRO-1).
    ///
    /// # Errors
    /// [`BotError::Protocol`] when the message cannot be encoded and
    /// [`BotError::Transport`] when the frame cannot be written.
    pub async fn send(&mut self, message: ClientMessage) -> Result<(), BotError> {
        let envelope = Envelope::new(message);
        let frame = encode_client(&envelope)?;
        self.socket.send(Message::Binary(frame.into())).await?;
        Ok(())
    }

    /// The next server message, or `None` when none arrived within `within`.
    ///
    /// # Errors
    /// [`BotError::Server`] for an `Error` frame (PRO-8),
    /// [`BotError::Protocol`] for a frame this build cannot decode,
    /// [`BotError::Closed`] when the socket ends first and
    /// [`BotError::Transport`] when the transport fails.
    pub async fn next_message(
        &mut self,
        within: Duration,
    ) -> Result<Option<ServerMessage>, BotError> {
        if let Some(message) = self.deferred.pop_front() {
            return Ok(Some(message));
        }
        match tokio::time::timeout(within, self.recv_frame("a message")).await {
            Ok(result) => result.map(Some),
            Err(_) => Ok(None),
        }
    }

    /// Read until `wanted` returns a value (PRO-7).
    ///
    /// # Errors
    /// [`BotError::Timeout`] when `within` passes first, plus what
    /// [`Bot::next_message`] returns. An `Error` frame is reported as
    /// [`BotError::Server`] rather than handed to `wanted`.
    pub async fn read_until<T>(
        &mut self,
        mut wanted: impl FnMut(&ServerMessage) -> Option<T>,
        within: Duration,
        waiting_for: &'static str,
    ) -> Result<T, BotError> {
        let read = async {
            loop {
                let message = self.next_frame(waiting_for).await?;
                if let Some(value) = wanted(&message) {
                    return Ok(value);
                }
            }
        };
        bounded(waiting_for, within, read).await
    }

    /// Read until the server reports the match over (FIN-2).
    ///
    /// Returns the final ranking, which is the end-of-match evidence: a bot that
    /// merely stopped erroring proves nothing.
    ///
    /// # Errors
    /// [`BotError::Timeout`] when the match does not end within `within`, plus
    /// what [`Bot::next_message`] returns.
    pub async fn read_to_match_end(
        &mut self,
        within: Duration,
    ) -> Result<Vec<RankEntry>, BotError> {
        self.read_until(
            |message| match message {
                ServerMessage::MatchFinished { ranking } => Some(ranking.clone()),
                _ => None,
            },
            within,
            "the end of the match",
        )
        .await
    }

    /// The next decodable server message, replaying any deferred one first.
    async fn next_frame(&mut self, waiting_for: &'static str) -> Result<ServerMessage, BotError> {
        if let Some(message) = self.deferred.pop_front() {
            return Ok(message);
        }
        self.recv_frame(waiting_for).await
    }

    /// The next decodable message from the socket, ignoring the deferred queue.
    async fn recv_frame(&mut self, waiting_for: &'static str) -> Result<ServerMessage, BotError> {
        loop {
            let frame = self
                .socket
                .next()
                .await
                .ok_or(BotError::Closed { waiting_for })?;
            match frame? {
                Message::Binary(bytes) => {
                    let message = decode_server(&bytes)?.msg;
                    self.seen.push(message.clone());
                    if let ServerMessage::Error { code, message } = &message {
                        return Err(BotError::Server {
                            code: *code,
                            message: message.clone(),
                        });
                    }
                    return Ok(message);
                }
                // PRO-1: the protocol is binary, so a close is the end of the
                // stream and a control frame is not a message.
                Message::Close(_) => return Err(BotError::Closed { waiting_for }),
                _ => continue,
            }
        }
    }
}

/// Runs `read` under `within`, reporting a timeout as a value (TMR-1).
async fn bounded<F, T>(waiting_for: &'static str, within: Duration, read: F) -> Result<T, BotError>
where
    F: Future<Output = Result<T, BotError>>,
{
    tokio::time::timeout(within, read)
        .await
        .map_err(|_| BotError::Timeout {
            waiting_for,
            after: within,
        })?
}

#[cfg(test)]
mod tests {
    use superminigames_protocol::{ClientMessage, decode_client, encode_client};

    use super::{create_lobby, game_input, join_lobby};

    /// The fake game's "move" action, the one byte its rules accept.
    const MOVE: u8 = 0x01;

    /// Every message the tool builds survives the wire codec a server decodes.
    ///
    /// Each built message is encoded by the protocol encoder and decoded by the
    /// protocol decoder, the same two calls the server makes, so a frame is never
    /// trusted that a server would reject.
    // No section 17 row describes this tool, so there is no `T-` id to claim: this
    // covers the requirement, and the exhaustive round trip is the protocol
    // crate's own suite (T-PRO-1).
    // REQ: PRO-1
    #[test]
    fn the_built_messages_round_trip_through_the_wire_codec() {
        let messages = [
            join_lobby("ABC123").expect("a well-formed code builds a JoinLobby"),
            create_lobby(1, 60, 3),
            game_input(&[MOVE]),
        ];
        for message in messages {
            let envelope = superminigames_protocol::Envelope::new(message.clone());
            let frame = encode_client(&envelope).expect("TEST: the message encodes");
            let decoded = decode_client(&frame).expect("TEST: the server can decode the frame");
            assert_eq!(
                decoded.msg, message,
                "PRO-1: the frame carries the message the tool meant"
            );
        }
    }

    /// The three constructors build the three messages they are named for.
    // REQ: PRO-6, PRO-12, PRO-16, PRO-20, GAM-5
    #[test]
    fn each_constructor_builds_its_own_message() {
        assert!(
            matches!(
                join_lobby("ABC123").expect("TEST: a well-formed code"),
                ClientMessage::JoinLobby { .. }
            ),
            "PRO-20: a join code is a JoinLobby"
        );
        match create_lobby(1, 60, 3) {
            ClientMessage::CreateLobby { config, .. } => {
                assert_eq!(config.rounds, 1, "PRO-16: the requested round count");
                assert_eq!(
                    config.round_time_limit_secs, 60,
                    "PRO-16: the requested round limit"
                );
            }
            other => panic!("PRO-6: create_lobby must build a CreateLobby, got {other:?}"),
        }
        match game_input(&[MOVE]) {
            ClientMessage::GameInput { action } => assert_eq!(
                action.0,
                vec![MOVE],
                "GAM-5: the payload is carried unchanged"
            ),
            other => panic!("PRO-12: game_input must build a GameInput, got {other:?}"),
        }
    }
}
