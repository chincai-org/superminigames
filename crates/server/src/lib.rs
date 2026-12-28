#![forbid(unsafe_code)]
//! SuperMiniGames server library (T3.2).
//!
//! `main.rs` is a thin binary over [`run`]. Every module is public so the
//! integration tests in `tests/` can start the real server in process (they
//! cannot import a binary crate's modules).

pub mod auth;
pub mod config;
pub mod email;
pub mod error;
pub mod http;
pub mod jobs;
pub mod limits;
pub mod lobby;
pub mod matchmaker;
pub mod metrics;
pub mod storage;
pub mod supervisor;
pub mod tls;
pub mod ws;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::serve::ListenerExt;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::config::Config;
use crate::error::ServerError;

/// Start the server and block until shutdown (T3.2).
///
/// Installs the crypto provider and tracing once, then serves the public
/// TLS 1.3 router and the loopback health/metrics router until ctrl-c or
/// SIGTERM, shutting both down gracefully (PLAN 8.2).
pub fn run() -> Result<(), ServerError> {
    let config = Arc::new(Config::from_env()?);
    init_tracing(&config.log);
    tls::install_crypto_provider();

    // PERF-3: one multi-threaded runtime, one task per connection.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run_async(config))
}

async fn run_async(config: Arc<Config>) -> Result<(), ServerError> {
    let tls_config = tls::server_config(&config.tls_cert, &config.tls_key)?;
    let state = http::build_state(Arc::clone(&config)).await?;

    let tls_listener = tls::TlsListener::bind(tls_config, config.bind_addr).await?;
    let internal_listener = tokio::net::TcpListener::bind(config.metrics_addr).await?;
    // SEC-1, T-SEC-10: the optional plaintext listener only redirects to HTTPS
    // and answers ACME HTTP-01 challenges. Without SMG_HTTP_REDIRECT_ADDR the
    // process opens no plaintext socket at all (M3 TLS ruling).
    let redirect_listener = match config.http_redirect_addr {
        Some(addr) => Some(tokio::net::TcpListener::bind(addr).await?),
        None => None,
    };

    let api = http::api_router(state.clone());
    let internal = http::internal_router(state.clone());
    // PLAN 2.4, SEC-14: the daily retention sweep. Detached because nothing
    // waits for it, and the first run is one full interval away so startup never
    // spends time on maintenance.
    jobs::spawn(state.store.clone());
    // The process is serving; later tasks gate readiness on the database too
    // (PLAN 8.3).
    state.ready.store(true, Ordering::Release);
    tracing::info!(
        redirect = ?config.http_redirect_addr,
        web_root = ?config.web_root,
        acme_root = ?config.acme_root,
        public = %config.bind_addr,
        internal = %config.metrics_addr,
        "listening"
    );

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let signal = tokio::spawn(async move {
        shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    });

    // `ConnectInfo<SocketAddr>` gives the auth layer the peer IP for the
    // per-IP limits (SEC-5, SEC-21). `tap_io` is a zero-cost wrapper: axum's
    // `Connected` impl only exists for `IncomingStream<TapIo<L, F>>`, and it
    // does not spawn an extra task per connection (PERF-3). The TLS listener
    // already sets `TCP_NODELAY` before the handshake (LAT-1).
    let api_server = axum::serve(
        tls_listener.tap_io(|_| {}),
        api.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(wait_for_shutdown(shutdown_rx.clone()));
    let internal_server = axum::serve(internal_listener, internal)
        .with_graceful_shutdown(wait_for_shutdown(shutdown_rx.clone()));
    let redirect_server = async move {
        match redirect_listener {
            Some(listener) => {
                axum::serve(listener, http::redirect::redirect_router(state.clone()))
                    .with_graceful_shutdown(wait_for_shutdown(shutdown_rx))
                    .await
            }
            None => Ok(()),
        }
    };

    // Every router must be polled at once: `axum::serve` is a future that only
    // runs while it is awaited, so awaiting the public one first would leave the
    // loopback listener accepting connections nobody answers (PLAN 8.3).
    let (api_result, internal_result, redirect_result) =
        tokio::join!(api_server, internal_server, redirect_server);
    signal.abort();
    api_result?;
    internal_result?;
    redirect_result?;
    Ok(())
}

/// Resolve once the shutdown flag is set, or the sender is dropped.
async fn wait_for_shutdown(mut receiver: watch::Receiver<bool>) {
    while !*receiver.borrow_and_update() {
        if receiver.changed().await.is_err() {
            return;
        }
    }
}

/// Wait for ctrl-c or SIGTERM (PLAN 8.2 graceful shutdown).
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => tracing::warn!(%error, "cannot install the SIGTERM handler"),
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

/// Initialise structured JSON logging with `SMG_LOG` as the filter (OBS-1,
/// PERF-10).
fn init_tracing(filter: &str) {
    let env_filter =
        EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new(crate::config::DEFAULT_LOG));
    let subscriber = tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer().json());
    // A second call (for example from a test) is a no-op, not a panic.
    let _ = subscriber.try_init();
}
