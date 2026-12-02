//! TLS 1.3-only public listener (SEC-1, SEC-17, T-SEC-10, LAT-1, T3.2).
//!
//! There is no plaintext public listener (M3 TLS ruling). [`TlsListener`]
//! implements axum's public [`Listener`] trait over `tokio-rustls`; it sets
//! `TCP_NODELAY` on the accepted socket before the handshake (LAT-1, PRO-11)
//! and bounds the handshake with [`HANDSHAKE_TIMEOUT`] so one client that
//! connects and sends nothing cannot stall the accept loop (SEC-17). The
//! server config pins one `ring` provider and only `TLS13`, so a TLS 1.2
//! ClientHello fails (SEC-1).

use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::serve::Listener;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

use crate::error::ServerError;

/// How long a public connection may take to finish its TLS handshake (SEC-17).
///
/// A client that opens a socket and never sends a ClientHello is dropped after
/// this, so it cannot hold the serial accept loop (SEC-17, T-SEC-17).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Install the single process-wide `ring` `CryptoProvider` (SEC-1, M3 ruling).
///
/// Idempotent: installing a provider when one is already set is fine, so this
/// can be called once from `run` without checking.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Load a TLS 1.3-only server config from a PEM certificate chain and key
/// (SEC-1, T-SEC-10).
pub fn server_config(
    cert_path: &Path,
    key_path: &Path,
) -> Result<Arc<rustls::ServerConfig>, ServerError> {
    let certs = CertificateDer::pem_file_iter(cert_path)?.collect::<Result<Vec<_>, _>>()?;
    if certs.is_empty() {
        return Err(ServerError::TlsPem(
            rustls::pki_types::pem::Error::NoItemsFound,
        ));
    }
    let key = PrivateKeyDer::from_pem_file(key_path)?;
    build_server_config(certs, key)
}

/// Build the config from already-decoded PEM items (SEC-1).
fn build_server_config(
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<Arc<rustls::ServerConfig>, ServerError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(certs, key)?;
    Ok(Arc::new(config))
}

/// A TCP listener that completes a TLS 1.3 handshake per connection (SEC-1).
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
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    /// The trait cannot return an error, so a failed accept, a failed handshake
    /// or a handshake that exceeds [`HANDSHAKE_TIMEOUT`] is logged and the loop
    /// retries. Dropping the stalled stream here is what keeps one silent
    /// client from blocking every later connection (SEC-17, T-SEC-17).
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
            match tokio::time::timeout(self.handshake_timeout, self.acceptor.accept(stream)).await {
                Ok(Ok(stream)) => return (stream, addr),
                Ok(Err(error)) => {
                    tracing::warn!(%error, peer = %truncated_addr(addr), "TLS handshake failed");
                }
                Err(_) => tracing::warn!(
                    peer = %truncated_addr(addr),
                    timeout = ?self.handshake_timeout,
                    "TLS handshake timed out; dropping the connection"
                ),
            }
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
