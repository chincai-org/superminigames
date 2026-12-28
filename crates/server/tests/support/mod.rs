#![allow(dead_code)]
//! Shared integration-test helpers (T3.2).
//!
//! [`TestServer`] starts the real public TLS router and the real loopback
//! health/metrics router on ephemeral ports. The helpers below speak HTTP/1.1
//! directly over `tokio-rustls` because the crate has no HTTP client dependency
//! (only `hyper` on the server side). The client pins the exact certificate from
//! `SMG_TLS_CERT`, so the handshake is real but does not need the mkcert root
//! CA in the trust store.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::serve::ListenerExt;
use rustls::pki_types::pem::PemObject;
use superminigames_protocol::{ClientMessage, ServerMessage};
use superminigames_server::config::Config;
use superminigames_server::email::sender::{EmailSender, OutboundMail, RecordingSender};
use superminigames_server::http::{AppState, api_router, build_state_with_host, internal_router};
use superminigames_server::storage::{DEFAULT_MAX_CONNECTIONS, PgStore};
use superminigames_server::tls::HANDSHAKE_TIMEOUT;
use superminigames_server::ws::host::{LobbyHost, Unavailable};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

/// A running server on ephemeral loopback ports.
pub struct TestServer {
    /// The TLS 1.3 public listener.
    pub tls_addr: SocketAddr,
    /// The plaintext loopback health/metrics listener.
    pub internal_addr: SocketAddr,
    /// The plaintext redirect listener, present when the config sets
    /// `SMG_HTTP_REDIRECT_ADDR` (SEC-1, T-SEC-10).
    pub redirect_addr: Option<SocketAddr>,
    state: AppState,
    /// The recording mail sender backing `state.email` (T3.8).
    email: Arc<RecordingSender>,
    shutdown: watch::Sender<bool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl TestServer {
    /// Start the server bound to `127.0.0.1:0` using `config`'s TLS files.
    pub async fn start(config: &Config) -> Self {
        Self::start_inner(config, HANDSHAKE_TIMEOUT, None, None).await
    }

    /// Start the server over a migrated per-test database (T3.3).
    ///
    /// `sqlx::test` creates one database per test and applies `migrations/`, so
    /// the auth tests drive the real routers, hash pool and throttle over a real
    /// PostgreSQL instance without sharing state between tests.
    pub async fn start_with_pool(config: &Config, pool: sqlx::PgPool) -> Self {
        Self::start_inner(config, HANDSHAKE_TIMEOUT, Some(pool), None).await
    }

    /// Start over a migrated database with an explicit lobby host (T3.4).
    ///
    /// The gateway tests need to see what the connection hands the lobby layer,
    /// so they inject a recording host instead of the default
    /// [`Unavailable`] one.
    pub async fn start_with_pool_and_host(
        config: &Config,
        pool: sqlx::PgPool,
        host: Arc<dyn LobbyHost>,
    ) -> Self {
        Self::start_inner(config, HANDSHAKE_TIMEOUT, Some(pool), Some(host)).await
    }

    /// Start with an explicit public TLS handshake timeout (SEC-17).
    ///
    /// The stalled-handshake test shortens it so it does not wait the default.
    pub async fn start_with_handshake_timeout(
        config: &Config,
        handshake_timeout: Duration,
    ) -> Self {
        Self::start_inner(config, handshake_timeout, None, None).await
    }

    /// Start with an explicit lobby host and no database (T3.4).
    ///
    /// The gateway paths that never resolve a session — a single-use ticket, a
    /// refused attach, a slow client — need neither a database nor the real
    /// lobby layer, so this keeps them independent of `smg-pg`.
    pub async fn start_with_host(config: &Config, host: Arc<dyn LobbyHost>) -> Self {
        Self::start_inner(config, HANDSHAKE_TIMEOUT, None, Some(host)).await
    }

    async fn start_inner(
        config: &Config,
        handshake_timeout: Duration,
        pool: Option<sqlx::PgPool>,
        host: Option<Arc<dyn LobbyHost>>,
    ) -> Self {
        let tls_config = superminigames_server::tls::server_config(
            &resolve_path(&config.tls_cert),
            &resolve_path(&config.tls_key),
        )
        .expect("build the server TLS config");
        let tls_listener = superminigames_server::tls::TlsListener::bind_with_handshake_timeout(
            tls_config,
            "127.0.0.1:0".parse().expect("literal address"),
            handshake_timeout,
        )
        .await
        .expect("bind the TLS listener");
        let tls_addr = tls_listener.local_addr().expect("TLS local address");

        let internal_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the internal listener");
        let internal_addr = internal_listener
            .local_addr()
            .expect("internal local address");

        let redirect_listener = match config.http_redirect_addr {
            Some(_) => Some(
                tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind the redirect listener"),
            ),
            None => None,
        };
        let redirect_addr = redirect_listener
            .as_ref()
            .map(|listener| listener.local_addr().expect("redirect local address"));
        // Keep the real configuration but point it at the ephemeral ports.
        let mut bound = config.clone();
        bound.bind_addr = tls_addr;
        bound.metrics_addr = internal_addr;
        bound.http_redirect_addr = redirect_addr;
        // T3.8: tests read the mail a user would receive, so every server uses
        // a recording sender instead of SMTP.
        let email = Arc::new(RecordingSender::new());
        let sender: Arc<dyn EmailSender> = Arc::clone(&email) as Arc<dyn EmailSender>;
        let store = match pool {
            Some(pool) => PgStore::new(pool),
            None => PgStore::connect_lazy(&bound.database_url, DEFAULT_MAX_CONNECTIONS)
                .expect("build the lazy store"),
        };
        let host = host.unwrap_or_else(|| Arc::new(Unavailable));
        let state = build_state_with_host(Arc::new(bound), store, sender, host)
            .expect("build the app state");

        let (shutdown, receiver) = watch::channel(false);
        let api = api_router(state.clone());
        let internal = internal_router(state.clone());

        let api_task = tokio::spawn({
            let receiver = receiver.clone();
            async move {
                // Same wiring as `run()`: `ConnectInfo<SocketAddr>` for the
                // per-IP limits (SEC-5, SEC-21).
                let _ = axum::serve(
                    tls_listener.tap_io(|_| {}),
                    api.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .with_graceful_shutdown(wait_for_shutdown(receiver))
                .await;
            }
        });
        let internal_receiver = receiver.clone();
        let redirect_receiver = receiver.clone();
        let internal_task = tokio::spawn(async move {
            let _ = axum::serve(internal_listener, internal)
                .with_graceful_shutdown(wait_for_shutdown(internal_receiver))
                .await;
        });
        let redirect_state = state.clone();
        let redirect_task = tokio::spawn(async move {
            if let Some(listener) = redirect_listener {
                let _ = axum::serve(
                    listener,
                    superminigames_server::http::redirect::redirect_router(redirect_state),
                )
                .with_graceful_shutdown(wait_for_shutdown(redirect_receiver))
                .await;
            }
        });
        Self {
            tls_addr,
            internal_addr,
            redirect_addr,
            state,
            email,
            shutdown,
            tasks: vec![api_task, internal_task, redirect_task],
        }
    }

    /// The shared state, so a test can flip the readiness flag or inspect metrics.
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// Every mail the server has queued so far, oldest first (T3.8).
    pub fn sent_mail(&self) -> Vec<OutboundMail> {
        self.email.messages()
    }

    /// The plain-text body of the newest mail, or a panic when none was sent.
    ///
    /// The queue is drained by a background task, so callers poll with
    /// [`wait_for_mail`] rather than reading it immediately.
    pub fn newest_mail(&self) -> OutboundMail {
        self.sent_mail()
            .pop()
            .expect("expected the server to have sent a mail")
    }

    /// Set the readiness flag (`/readyz`, PLAN 8.3).
    pub fn set_ready(&self, ready: bool) {
        self.state
            .ready
            .store(ready, std::sync::atomic::Ordering::Release);
    }

    /// Signal shutdown and wait for both listeners to stop.
    pub async fn shutdown(self) {
        let _ = self.shutdown.send(true);
        for task in self.tasks {
            let _ = task.await;
        }
    }
}

async fn wait_for_shutdown(mut receiver: watch::Receiver<bool>) {
    while !*receiver.borrow_and_update() {
        if receiver.changed().await.is_err() {
            return;
        }
    }
}

/// The test environment's configuration (requires `DATABASE_URL` and `SMG_*`).
///
/// A value already exported wins; anything missing is read from the repository
/// `.env`, the same file `scripts/evidence.sh` exports. Production only calls
/// [`Config::from_env`], so the fallback changes nothing outside the tests.
pub fn config_from_env() -> Config {
    Config::from_lookup(lookup)
        .expect("the test environment must provide DATABASE_URL and the SMG_* variables")
}

/// Look up `name` in the process environment, then in the repository `.env`.
///
/// [`Config::from_env`] reads only the process environment (PLAN 8.1) and Cargo
/// never loads `.env`, so without this fallback `cargo test` needs every `SMG_*`
/// value exported by hand.
fn lookup(name: &str) -> Option<String> {
    std::env::var(name).ok().or_else(|| {
        dot_env()
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    })
}

/// The `NAME=VALUE` entries of the repository `.env`, parsed once per process.
///
/// The file is uncommitted local setup (T3.0) and holds no quoting or escaping,
/// so a trimmed split on the first `=` is the whole format.
fn dot_env() -> &'static [(String, String)] {
    static ENTRIES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.env");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Vec::new();
        };
        raw.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
            .collect()
    })
}

/// Resolve a possibly-relative path against the workspace root.
///
/// The `.env` file uses paths like `./localhost.pem`, which are relative to the
/// workspace root, while cargo runs test binaries from the package directory.
pub fn resolve_path(path: &Path) -> PathBuf {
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

/// Build the same TLS 1.3 server config the process uses (SEC-1).
pub fn tls_server_config() -> Arc<rustls::ServerConfig> {
    let cert = PathBuf::from(lookup("SMG_TLS_CERT").expect("SMG_TLS_CERT is set"));
    let key = PathBuf::from(lookup("SMG_TLS_KEY").expect("SMG_TLS_KEY is set"));
    superminigames_server::tls::server_config(&resolve_path(&cert), &resolve_path(&key))
        .expect("build the server TLS config")
}

/// The TLS versions the test client offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientVersions {
    /// TLS 1.3 only, like a current browser.
    Tls13,
    /// TLS 1.2 only, to prove the server rejects it (T-SEC-10).
    Tls12Only,
}

/// A parsed HTTP/1.1 response.
pub struct HttpResponse {
    /// The status code.
    pub status: u16,
    /// All response headers.
    pub headers: Vec<(String, String)>,
    /// The response body.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Case-insensitive header lookup.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The body decoded as UTF-8 (lossy).
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    /// The `Set-Cookie` value for `name`, if the response set it (SEC-6).
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie"))
            .map(|(_, value)| value.as_str())
            .find(|value| value.starts_with(&format!("{name}=")))
    }

    /// The session cookie's token, if the response set one (SEC-6).
    pub fn session_token(&self) -> Option<&str> {
        let cookie = self.cookie(superminigames_server::auth::session::SESSION_COOKIE)?;
        let (_, rest) = cookie.split_once('=')?;
        Some(rest.split(';').next()?.trim())
    }

    /// The JSON body, or a panic naming the status and the body when it is not
    /// JSON. Used by the auth tests, which assert on `error.code` (PLAN 3.5).
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "expected a JSON body, got status {} and {:?}: {error}",
                self.status,
                self.body_text()
            )
        })
    }

    /// The `error.code` of a PLAN 3.1 error envelope (PRO-8).
    pub fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("no error.code in {:?}", self.body_text()))
            .to_owned()
    }
}

/// Send `GET path` over TLS and read the response (T-SEC-10, SEC-1).
pub async fn https_get(
    addr: SocketAddr,
    path: &str,
    versions: ClientVersions,
) -> std::io::Result<HttpResponse> {
    let supported: &[&'static rustls::SupportedProtocolVersion] = match versions {
        ClientVersions::Tls13 => &[&rustls::version::TLS13],
        ClientVersions::Tls12Only => &[&rustls::version::TLS12],
    };
    let connector = tokio_rustls::TlsConnector::from(pinned_client_config(supported));
    let tcp = tokio::net::TcpStream::connect(addr).await?;
    tcp.set_nodelay(true)?;
    let server_name = rustls::pki_types::ServerName::try_from("localhost")
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad server name"))?;
    let mut stream = connector.connect(server_name, tcp).await?;

    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;
    let raw = read_http_response(&mut stream).await?;
    Ok(parse_response(&raw))
}
/// Send any HTTP/1.1 request over TLS 1.3 with a JSON body (T3.3).
///
/// The auth routes need methods other than `GET`, JSON bodies and extra headers
/// (`Origin`, `Cookie`, `Authorization`, `X-SMG-Client`), and the crate has no
/// HTTP client dependency — only `hyper` on the server side — so the request is
/// assembled by hand over the same pinned TLS connection [`https_get`] uses.
pub async fn https_call(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<&str>,
) -> std::io::Result<HttpResponse> {
    let connector =
        tokio_rustls::TlsConnector::from(pinned_client_config(&[&rustls::version::TLS13]));
    let tcp = tokio::net::TcpStream::connect(addr).await?;
    tcp.set_nodelay(true)?;
    let server_name = rustls::pki_types::ServerName::try_from("localhost")
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad server name"))?;
    let mut stream = connector.connect(server_name, tcp).await?;

    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(body) = body {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }

    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;
    let raw = read_http_response(&mut stream).await?;
    Ok(parse_response(&raw))
}

/// [`https_call`] with a JSON body serialized from `body`.
pub async fn https_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: &serde_json::Value,
) -> std::io::Result<HttpResponse> {
    let encoded = serde_json::to_string(body).unwrap_or_default();
    https_call(addr, method, path, headers, Some(&encoded)).await
}

/// One connected WebSocket test client over TLS 1.3 (T3.4, PLAN 3.3).
pub type WsClient =
    tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>;

/// A refused upgrade: the HTTP response instead of a socket (SRV-11).
#[derive(Debug)]
pub struct UpgradeRefusal {
    /// The HTTP status the gateway answered with.
    pub status: u16,
    /// The raw response body, which is the PLAN 3.1 error envelope.
    pub body: Vec<u8>,
}

impl UpgradeRefusal {
    /// The body decoded as UTF-8 (lossy).
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The `error.code` of the refusal (PRO-8).
    pub fn error_code(&self) -> String {
        let value: serde_json::Value = serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("expected JSON, got {:?}: {error}", self.body_text()));
        value["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("no error.code in {:?}", self.body_text()))
            .to_owned()
    }
}

/// A TLS 1.3 stream to `addr` with the pinned test certificate.
async fn pinned_tls_stream(
    addr: SocketAddr,
) -> std::io::Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> {
    let connector =
        tokio_rustls::TlsConnector::from(pinned_client_config(&[&rustls::version::TLS13]));
    let tcp = tokio::net::TcpStream::connect(addr).await?;
    tcp.set_nodelay(true)?;
    let server_name = rustls::pki_types::ServerName::try_from("localhost")
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad server name"))?;
    connector.connect(server_name, tcp).await
}

/// Perform the `GET /ws` upgrade and return the socket plus the handshake
/// response, or the HTTP response that refused it (T3.4, PLAN 3.3).
///
/// The request offers the `smg.v1` subprotocol and carries only the headers the
/// caller passes, so a test decides whether there is a `Cookie`, an
/// `Authorization` or an `Origin` (SEC-6, SEC-7).
pub async fn ws_try_connect(
    addr: SocketAddr,
    path: &str,
    headers: &[(&str, String)],
) -> Result<
    (
        WsClient,
        tokio_tungstenite::tungstenite::handshake::client::Response,
    ),
    UpgradeRefusal,
> {
    let uri: tokio_tungstenite::tungstenite::http::Uri =
        format!("wss://localhost:{}{path}", addr.port())
            .parse()
            .expect("a literal WebSocket URI must parse");
    let mut request = uri
        .into_client_request()
        .expect("a URI with an authority must build a request");
    // PLAN 3.3: the client offers the gateway's subprotocol, and the gateway
    // selects it, so a client that speaks another version can tell before it
    // sends a frame.
    request.headers_mut().insert(
        tokio_tungstenite::tungstenite::http::HeaderName::from_static("sec-websocket-protocol"),
        tokio_tungstenite::tungstenite::http::HeaderValue::from_static("smg.v1"),
    );
    for (name, value) in headers {
        request.headers_mut().insert(
            tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                .expect("a literal header name"),
            tokio_tungstenite::tungstenite::http::HeaderValue::from_str(value)
                .expect("a test header value must be ASCII"),
        );
    }

    let tls = pinned_tls_stream(addr)
        .await
        .expect("connect to the test server");
    match tokio_tungstenite::client_async_with_config(request, tls, None).await {
        Ok((socket, response)) => Ok((socket, response)),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            let status = response.status().as_u16();
            let body = response.body().clone().unwrap_or_default();
            Err(UpgradeRefusal { status, body })
        }
        Err(error) => panic!("the WebSocket handshake failed: {error}"),
    }
}

/// [`ws_try_connect`] for the cases where the upgrade must succeed.
pub async fn ws_connect(addr: SocketAddr, path: &str, headers: &[(&str, String)]) -> WsClient {
    match ws_try_connect(addr, path, headers).await {
        Ok((socket, response)) => {
            assert_eq!(
                response
                    .headers()
                    .get("sec-websocket-protocol")
                    .map(|value| value.as_bytes()),
                Some(b"smg.v1".as_slice()),
                "PLAN 3.3: the gateway must select the smg.v1 subprotocol"
            );
            socket
        }
        Err(refusal) => panic!(
            "the upgrade was refused with {} and {:?}",
            refusal.status,
            refusal.body_text()
        ),
    }
}

/// Encode one client message into a binary frame (PRO-1).
pub fn client_frame(message: ClientMessage) -> Message {
    let envelope = superminigames_protocol::Envelope::new(message);
    let frame =
        superminigames_protocol::encode_client(&envelope).expect("a client message encodes");
    Message::Binary(frame.into())
}

/// Decode one binary frame from the server (PRO-1).
pub fn server_message(frame: &[u8]) -> ServerMessage {
    superminigames_protocol::decode_server(frame)
        .expect("the server must send a decodable envelope")
        .msg
}

/// A hand-rolled WebSocket client that never answers a control frame (T-SRV-1).
///
/// `tokio-tungstenite` replies to every `Ping` with a `Pong`, which is correct
/// client behaviour and therefore useless for proving SRV-3: a peer that answers
/// is alive. This client reads frames and stays silent, so the 15-second window
/// is the only thing that can end the connection.
pub struct SilentSocket {
    stream: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
}

impl SilentSocket {
    /// Performs the upgrade by hand and returns once the server answered `101`.
    ///
    /// The request is written byte for byte, so nothing between this test and the
    /// socket can answer a `Ping` on the test's behalf.
    pub async fn connect(
        addr: SocketAddr,
        path: &str,
        headers: &[(&str, String)],
    ) -> std::io::Result<Self> {
        use tokio::io::AsyncWriteExt;

        let mut stream = pinned_tls_stream(addr).await?;
        let mut request = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: localhost:{}\r\n\
             Connection: Upgrade\r\n\
             Upgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Protocol: smg.v1\r\n",
            addr.port()
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).await?;
        stream.flush().await?;

        // Byte by byte: a buffered read could swallow the first server frame.
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte).await? == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "the server closed during the handshake",
                ));
            }
            head.push(byte[0]);
            if head.len() > 8 * 1024 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "the handshake response is not bounded",
                ));
            }
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        if !head.starts_with("HTTP/1.1 101") {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("expected 101, got {}", head.lines().next().unwrap_or("")),
            ));
        }
        Ok(Self { stream })
    }

    /// Sends one masked binary frame (RFC 6455 5.2).
    ///
    /// Hand-rolled for the same reason the reader is: the point of this client
    /// is to send a frame `tokio-tungstenite` would refuse to build, so a
    /// library that enforces the size limit cannot be used to prove the gateway
    /// enforces it (PRO-10).
    pub async fn write_binary(&mut self, payload: &[u8]) -> std::io::Result<()> {
        use tokio::io::AsyncWriteExt;

        let mask = [0x37_u8, 0xfa, 0x21, 0x3d];
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x82);
        if payload.len() < 126 {
            let short = u8::try_from(payload.len()).unwrap_or(125);
            frame.push(0x80 | short);
        } else if payload.len() <= usize::from(u16::MAX) {
            let wide = u16::try_from(payload.len()).unwrap_or(u16::MAX);
            frame.push(0x80 | 126);
            frame.extend_from_slice(&wide.to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        frame.extend(
            payload
                .iter()
                .enumerate()
                .map(|(index, byte)| byte ^ mask[index % 4]),
        );
        self.stream.write_all(&frame).await?;
        self.stream.flush().await
    }

    /// Reads one frame as `(opcode, payload)`, or `None` at end of stream.
    ///
    /// Masking is handled because a client must mask, but this client only ever
    /// reads: `Ping` (0x9) is returned to the caller and never answered.
    pub async fn read_frame(&mut self) -> std::io::Result<Option<(u8, Vec<u8>)>> {
        use tokio::io::AsyncReadExt;

        let mut head = [0_u8; 2];
        if let Err(error) = self.stream.read_exact(&mut head).await {
            return if error.kind() == std::io::ErrorKind::UnexpectedEof {
                Ok(None)
            } else {
                Err(error)
            };
        }
        let opcode = head[0] & 0x0f;
        let masked = head[1] & 0x80 != 0;
        let mut len = u64::from(head[1] & 0x7f);
        if len == 126 {
            let mut extended = [0_u8; 2];
            self.stream.read_exact(&mut extended).await?;
            len = u64::from(u16::from_be_bytes(extended));
        } else if len == 127 {
            let mut extended = [0_u8; 8];
            self.stream.read_exact(&mut extended).await?;
            len = u64::from_be_bytes(extended);
        }
        let mut mask = [0_u8; 4];
        if masked {
            self.stream.read_exact(&mut mask).await?;
        }
        let mut payload = vec![0_u8; usize::try_from(len).unwrap_or(usize::MAX)];
        self.stream.read_exact(&mut payload).await?;
        if masked {
            for (index, byte) in payload.iter_mut().enumerate() {
                *byte ^= mask[index % 4];
            }
        }
        Ok(Some((opcode, payload)))
    }

    /// Waits until the server sends its close frame, ignoring its pings.
    ///
    /// Returns `(code, reason, pings)`, or `None` if the transport closed
    /// first. The ping count is returned rather than thrown away so a test can
    /// pin the SRV-3 probe cadence (`rtt::PING_HEARTBEAT`).
    pub async fn read_close(&mut self) -> std::io::Result<Option<(u16, String, usize)>> {
        let mut pings = 0_usize;
        while let Some((opcode, payload)) = self.read_frame().await? {
            match opcode {
                // A ping is deliberately unanswered; counting them proves the
                // server was probing and the client stayed silent (SRV-3).
                0x9 => pings += 1,
                0x8 => {
                    return Ok(Some(close_payload(&payload, pings)));
                }
                other => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        format!("unexpected frame opcode {other} after {pings} pings"),
                    ));
                }
            }
        }
        Ok(None)
    }
}

/// Reads the code and reason out of a close frame, panicking on a short one.
fn close_payload(payload: &[u8], pings: usize) -> (u16, String, usize) {
    assert!(
        payload.len() >= 2,
        "a close frame carries a code (after {pings} pings)"
    );
    let code = u16::from_be_bytes([payload[0], payload[1]]);
    (
        code,
        String::from_utf8_lossy(&payload[2..]).into_owned(),
        pings,
    )
}
/// Send `GET path` over plain HTTP to the internal listener.
pub async fn plain_get(addr: SocketAddr, path: &str) -> std::io::Result<HttpResponse> {
    let mut stream = tokio::net::TcpStream::connect(addr).await?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;
    let raw = read_http_response(&mut stream).await?;
    Ok(parse_response(&raw))
}

/// Write a plain HTTP/1.1 request to `addr` and return whatever bytes come back
/// (T-SEC-10: a TLS port must not answer in HTTP).
pub async fn raw_plain_get(addr: SocketAddr, path: &str) -> std::io::Result<Vec<u8>> {
    let mut stream = tokio::net::TcpStream::connect(addr).await?;
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;

    let mut raw = Vec::new();
    let mut buffer = [0_u8; 1024];
    let read = async {
        loop {
            match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(count) => raw.extend_from_slice(&buffer[..count]),
            }
        }
    };
    // The TLS server sends an alert or closes the socket; the timeout keeps a
    // misbehaving server from hanging the test.
    let _ = tokio::time::timeout(Duration::from_secs(5), read).await;
    Ok(raw)
}

/// Read one HTTP/1.1 message, stopping at `Content-Length` or EOF.
///
/// The server does not always send a TLS `close_notify`, so a plain
/// `read_to_end` could surface `UnexpectedEof`; stopping at the declared length
/// keeps the helper deterministic.
async fn read_http_response<S: AsyncRead + Unpin>(stream: &mut S) -> std::io::Result<Vec<u8>> {
    let mut raw = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        if let Some(expected) = expected_total_length(&raw)
            && raw.len() >= expected
        {
            return Ok(raw);
        }
        match stream.read(&mut buffer).await {
            Ok(0) => return Ok(raw),
            Ok(count) => raw.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(raw),
            Err(error) => return Err(error),
        }
    }
}

fn expected_total_length(raw: &[u8]) -> Option<usize> {
    let header_end = find_header_end(raw)?;
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let length = head
        .split("\r\n")
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())?;
    Some(header_end + 4 + length)
}

fn find_header_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4).position(|window| window == b"\r\n\r\n")
}

fn pinned_client_config(
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Arc<rustls::ClientConfig> {
    let cert_env = PathBuf::from(lookup("SMG_TLS_CERT").expect("SMG_TLS_CERT is set"));
    let cert = rustls::pki_types::CertificateDer::from_pem_file(resolve_path(&cert_env))
        .expect("read the pinned test certificate");
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(PinnedCertVerifier {
        cert,
        provider: Arc::clone(&provider),
    });
    Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .expect("select the client protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth(),
    )
}

/// A verifier that trusts exactly the certificate in `SMG_TLS_CERT`.
///
/// The leaf is signed by the mkcert CA, which is not in the trust store, so a
/// normal root-store check cannot accept it. Pinning the DER bundle exercises a
/// real handshake and still rejects any other certificate; the handshake
/// signature is verified with the `ring` provider.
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

fn parse_response(raw: &[u8]) -> HttpResponse {
    let (head, body) = match find_header_end(raw) {
        Some(index) => (&raw[..index], raw[index + 4..].to_vec()),
        None => (raw, Vec::new()),
    };
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    HttpResponse {
        status,
        headers,
        body,
    }
}

/// Poll until at least `count` mails have been delivered, up to `timeout` (T3.8).
///
/// The mail queue is drained by a background task, so a test that needs the
/// token out of a link has to wait for the worker to run. Waiting for a count
/// rather than for "some mail" keeps a two-mail test from reading the first
/// link twice.
pub async fn wait_for_mail(
    server: &TestServer,
    count: usize,
    timeout: Duration,
) -> Vec<OutboundMail> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let mail = server.sent_mail();
        if mail.len() >= count {
            return mail;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "expected {count} mail(s) within {timeout:?}, saw {}",
                mail.len()
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
