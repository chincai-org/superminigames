//! TLS 1.3-only public listener (SEC-1, SEC-17, T-SEC-10, LAT-1, T3.2).
//!
//! There is no plaintext public listener (M3 TLS ruling). [`TlsListener`]
//! implements axum's public [`Listener`] trait over `tokio-rustls`; it sets
//! `TCP_NODELAY` on the accepted socket before the handshake (LAT-1, PRO-11)
//! and bounds the handshake with [`HANDSHAKE_TIMEOUT`] so one client that
//! connects and sends nothing neither stalls nor delays the accept loop
//! (SEC-17). The handshake is polled lazily by the per-connection task, never
//! inside [`Listener::accept`]. The server config pins one `ring` provider and
//! only `TLS13`, so a TLS 1.2 ClientHello fails (SEC-1).

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime};

use axum::serve::Listener;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::sign;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use crate::error::ServerError;

/// How long a public connection may take to finish its TLS handshake (SEC-17).
///
/// A client that opens a socket and never sends a ClientHello is dropped after
/// this, so it cannot hold a connection task or the accept loop (SEC-17,
/// T-SEC-17).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Install the single process-wide `ring` `CryptoProvider` (SEC-1, M3 ruling).
///
/// Idempotent: installing a provider when one is already set is fine, so this
/// can be called once from `run` without checking.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Load a TLS 1.3-only server config from a PEM certificate chain and key
/// (SEC-1, T-SEC-10, PLAN 8.1).
///
/// The certificate and key are read once here and then reloaded when the
/// files on disk change (PLAN 8.1). [`ReloadingCert`] re-checks them at most
/// every [`RELOAD_CHECK_INTERVAL`] during a handshake, so a renewal takes
/// effect without restarting the process and dropping live matches (SRV-8).
pub fn server_config(
    cert_path: &Path,
    key_path: &Path,
) -> Result<Arc<rustls::ServerConfig>, ServerError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let resolver = ReloadingCert::load(cert_path, key_path, Arc::clone(&provider))?;
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(resolver));
    Ok(Arc::new(config))
}

/// How often a handshake re-checks the certificate files (PLAN 8.1 reload).
///
/// Two `stat` calls per check and one check per connection at most every ten
/// seconds, so the steady-state cost is negligible and a renewal is live
/// within ten seconds of the files being replaced.
pub const RELOAD_CHECK_INTERVAL: Duration = Duration::from_secs(10);

/// A certificate resolver that re-reads its PEM files when they change
/// (PLAN 8.1).
///
/// The current key is kept if the new files cannot be parsed, so a half-written
/// renewal never breaks handshakes that the old certificate can still serve.
#[derive(Debug)]
struct ReloadingCert {
    cert_path: PathBuf,
    key_path: PathBuf,
    provider: Arc<rustls::crypto::CryptoProvider>,
    state: Mutex<CertState>,
}

/// The current certificate and the file stamps it was loaded from.
#[derive(Debug)]
struct CertState {
    key: Arc<sign::CertifiedKey>,
    cert_stamp: Option<FileStamp>,
    key_stamp: Option<FileStamp>,
    checked_at: Instant,
}

/// The `stat` facts that say a PEM file was replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl ReloadingCert {
    /// Read both PEM files and return a resolver that serves them.
    fn load(
        cert_path: &Path,
        key_path: &Path,
        provider: Arc<rustls::crypto::CryptoProvider>,
    ) -> Result<Self, ServerError> {
        let key = read_material(cert_path, key_path, &provider)?;
        Ok(Self {
            cert_path: cert_path.to_path_buf(),
            key_path: key_path.to_path_buf(),
            provider,
            state: Mutex::new(CertState {
                key: Arc::new(key),
                cert_stamp: stamp(cert_path),
                key_stamp: stamp(key_path),
                checked_at: Instant::now(),
            }),
        })
    }

    /// Re-read the PEM files when their stamps changed; keep the old key if
    /// the new material is not valid yet.
    fn reload_if_changed(&self, state: &mut CertState) {
        let cert_stamp = stamp(&self.cert_path);
        let key_stamp = stamp(&self.key_path);
        if (cert_stamp, key_stamp) == (state.cert_stamp, state.key_stamp) {
            return;
        }
        match read_material(&self.cert_path, &self.key_path, &self.provider) {
            Ok(key) => {
                state.key = Arc::new(key);
                state.cert_stamp = cert_stamp;
                state.key_stamp = key_stamp;
                tracing::info!("reloaded the TLS certificate and key");
            }
            Err(error) => {
                tracing::warn!(%error, "cannot reload the TLS certificate; keeping the current one");
            }
        }
    }
}

impl rustls::server::ResolvesServerCert for ReloadingCert {
    fn resolve(
        &self,
        _client_hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<sign::CertifiedKey>> {
        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if state.checked_at.elapsed() >= RELOAD_CHECK_INTERVAL {
            state.checked_at = Instant::now();
            self.reload_if_changed(&mut state);
        }
        Some(Arc::clone(&state.key))
    }
}

/// Decode one PEM certificate chain and key into a certified key (SEC-1).
fn read_material(
    cert_path: &Path,
    key_path: &Path,
    provider: &rustls::crypto::CryptoProvider,
) -> Result<sign::CertifiedKey, ServerError> {
    let certs = CertificateDer::pem_file_iter(cert_path)?.collect::<Result<Vec<_>, _>>()?;
    if certs.is_empty() {
        return Err(ServerError::TlsPem(
            rustls::pki_types::pem::Error::NoItemsFound,
        ));
    }
    let key = PrivateKeyDer::from_pem_file(key_path)?;
    Ok(sign::CertifiedKey::from_der(certs, key, provider)?)
}

/// The file stamp, or `None` when the file cannot be stat-ed yet.
fn stamp(path: &Path) -> Option<FileStamp> {
    std::fs::metadata(path).ok().map(|metadata| FileStamp {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// One connection whose TLS 1.3 handshake runs on first poll (SEC-1, SEC-17).
///
/// The accept loop must not await a handshake: a client that connects and sends
/// nothing would hold every later connection for the whole timeout. Accepting a
/// socket therefore only wraps it in this stream; the connection task axum
/// spawns drives the bounded handshake when it first reads or writes.
pub struct LazyTlsStream {
    state: StreamState,
}

type HandshakeFuture =
    Pin<Box<dyn Future<Output = io::Result<TlsStream<TcpStream>>> + Send + 'static>>;

enum StreamState {
    Handshaking(HandshakeFuture),
    Ready(Box<TlsStream<TcpStream>>),
    Failed,
}

impl LazyTlsStream {
    /// Wrap `stream`, starting its handshake when the connection task polls it.
    fn upgrade(
        stream: TcpStream,
        addr: SocketAddr,
        acceptor: TlsAcceptor,
        timeout: Duration,
    ) -> Self {
        let peer = truncated_addr(addr);
        let handshake = Box::pin(async move {
            match tokio::time::timeout(timeout, acceptor.accept(stream)).await {
                Ok(Ok(stream)) => Ok(stream),
                Ok(Err(error)) => {
                    tracing::warn!(%error, peer = %peer, "TLS handshake failed");
                    Err(error)
                }
                Err(_) => {
                    tracing::warn!(
                        peer = %peer,
                        timeout = ?timeout,
                        "TLS handshake timed out; dropping the connection"
                    );
                    Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "TLS handshake timed out",
                    ))
                }
            }
        });
        Self {
            state: StreamState::Handshaking(handshake),
        }
    }

    /// Drive the handshake to completion, or report that it already failed.
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let outcome = match &mut self.state {
            StreamState::Ready(_) => return Poll::Ready(Ok(())),
            StreamState::Failed => {
                return Poll::Ready(Err(io::Error::other("the TLS handshake failed")));
            }
            StreamState::Handshaking(handshake) => handshake.as_mut().poll(cx),
        };
        match outcome {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(stream)) => {
                self.state = StreamState::Ready(Box::new(stream));
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(error)) => {
                self.state = StreamState::Failed;
                Poll::Ready(Err(error))
            }
        }
    }
}

impl AsyncRead for LazyTlsStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match this.poll_ready(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Ready(Ok(())) => match &mut this.state {
                StreamState::Ready(stream) => Pin::new(&mut **stream).poll_read(cx, buf),
                _ => Poll::Ready(Err(io::Error::other("the TLS stream is not ready"))),
            },
        }
    }
}

impl AsyncWrite for LazyTlsStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        match this.poll_ready(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Ready(Ok(())) => match &mut this.state {
                StreamState::Ready(stream) => Pin::new(&mut **stream).poll_write(cx, buf),
                _ => Poll::Ready(Err(io::Error::other("the TLS stream is not ready"))),
            },
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match this.poll_ready(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Ready(Ok(())) => match &mut this.state {
                StreamState::Ready(stream) => Pin::new(&mut **stream).poll_flush(cx),
                _ => Poll::Ready(Err(io::Error::other("the TLS stream is not ready"))),
            },
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match this.poll_ready(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Ready(Ok(())) => match &mut this.state {
                StreamState::Ready(stream) => Pin::new(&mut **stream).poll_shutdown(cx),
                _ => Poll::Ready(Err(io::Error::other("the TLS stream is not ready"))),
            },
        }
    }
}

/// A TCP listener whose accepted streams perform a TLS 1.3 handshake (SEC-1).
pub struct TlsListener {
    inner: TcpListener,
    acceptor: TlsAcceptor,
    handshake_timeout: Duration,
}

impl TlsListener {
    /// Bind `addr` with the default [`HANDSHAKE_TIMEOUT`].
    pub async fn bind(config: Arc<rustls::ServerConfig>, addr: SocketAddr) -> io::Result<Self> {
        Self::bind_with_handshake_timeout(config, addr, HANDSHAKE_TIMEOUT).await
    }

    /// Bind `addr` with an explicit handshake timeout (tests shorten it).
    pub async fn bind_with_handshake_timeout(
        config: Arc<rustls::ServerConfig>,
        addr: SocketAddr,
        handshake_timeout: Duration,
    ) -> io::Result<Self> {
        let inner = TcpListener::bind(addr).await?;
        Ok(Self::from_listener_with_handshake_timeout(
            config,
            inner,
            handshake_timeout,
        ))
    }

    /// Wrap an already-bound TCP listener with the default timeout.
    pub fn from_listener(config: Arc<rustls::ServerConfig>, inner: TcpListener) -> Self {
        Self::from_listener_with_handshake_timeout(config, inner, HANDSHAKE_TIMEOUT)
    }

    /// Wrap an already-bound TCP listener with an explicit handshake timeout.
    pub fn from_listener_with_handshake_timeout(
        config: Arc<rustls::ServerConfig>,
        inner: TcpListener,
        handshake_timeout: Duration,
    ) -> Self {
        Self {
            inner,
            acceptor: TlsAcceptor::from(config),
            handshake_timeout,
        }
    }

    /// The bound address.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    /// Accept a raw TCP connection and set `TCP_NODELAY` before any handshake
    /// work (LAT-1, PRO-11, T-LAT-1).
    pub async fn accept_tcp(&self) -> io::Result<(TcpStream, SocketAddr)> {
        let (stream, addr) = self.inner.accept().await?;
        stream.set_nodelay(true)?;
        Ok((stream, addr))
    }
}

impl Listener for TlsListener {
    type Io = LazyTlsStream;
    type Addr = SocketAddr;

    /// The trait cannot return an error, so a failed TCP accept is logged and
    /// the loop retries. A successful accept returns immediately; the handshake
    /// runs in the spawned connection task, bounded by [`HANDSHAKE_TIMEOUT`], so
    /// one silent client cannot delay the next connection (SEC-17, T-SEC-17).
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (stream, addr) = match self.accept_tcp().await {
                Ok(pair) => pair,
                Err(error) => {
                    tracing::warn!(%error, "TCP accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            return (
                LazyTlsStream::upgrade(stream, addr, self.acceptor.clone(), self.handshake_timeout),
                addr,
            );
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// A peer address with the port dropped and the host part shortened (SEC-14).
///
/// Logs keep enough to tell two networks apart and never enough to identify a
/// subscriber: an IPv4 host loses its last octet and an IPv6 host keeps its /32
/// prefix, which is the same rule SEC-14 sets for every other log line.
fn truncated_addr(addr: SocketAddr) -> String {
    match addr.ip() {
        std::net::IpAddr::V4(ip) => {
            let octets = ip.octets();
            format!("{}.{}.{}.0", octets[0], octets[1], octets[2])
        }
        std::net::IpAddr::V6(ip) => {
            let segments = ip.segments();
            format!("{:x}:{:x}:{:x}::", segments[0], segments[1], segments[2])
        }
    }
}
