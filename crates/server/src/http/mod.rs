//! HTTP routers and shared server state (PLAN 3.1, 3.2, T3.2, T3.3).
//!
//! [`api_router`] is the public TLS router and [`internal_router`] is the
//! loopback health/metrics router. Later tasks add their own route lines here
//! and extend [`build_state`]: T3.4 adds `/ws`, T3.8 adds email and reset
//! routes. `main.rs` never changes for those.

pub mod auth;
pub mod error;
pub mod health;
pub mod history;
pub mod password;
pub mod redirect;
pub mod web;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::extract::{OriginalUri, State};
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header::{self, HeaderValue};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

use crate::auth::password::{HashPool, PasswordHasher};
use crate::auth::throttle::LoginThrottle;
use crate::auth::ticket::TicketStore;
use crate::config::Config;
use crate::email::queue::{self, MailQueue};
use crate::email::sender::{EmailSender, SmtpSender};
use crate::error::ServerError;
use crate::limits::{
    ConnectionCap, FAILED_JOIN, LOGIN_BACKOFF, MAIL_PER_ADDRESS, MAIL_PER_IP, RateLimiter,
};
use crate::lobby::host::{EngineLobbyHost, GameSet, HostOptions, StorageMatchSink};
use crate::metrics::Metrics;
use crate::storage::{MatchWriter, PgStore};
use crate::supervisor::Supervisor;
use crate::ws::host::LobbyHost;
use crate::ws::upgrade;
use superminigames_core::game::GameFactory;
use superminigames_engine::actor::{EngineOptions, INBOX_CAPACITY};

/// Shared state handed to every handler (PLAN 1.3).
#[derive(Clone)]
pub struct AppState {
    /// The parsed process configuration (PLAN 8.1).
    pub config: Arc<Config>,
    /// The in-house metrics registry (OBS-3).
    pub metrics: Arc<Metrics>,
    /// Admission control and task supervision (PERF-7, PLAN 1.7).
    pub supervisor: Arc<Supervisor>,
    /// Readiness flag; T3.8 gates it on the database (PLAN 8.3).
    pub ready: Arc<AtomicBool>,
    /// The account and session store (SEC-6, SEC-11).
    pub store: PgStore,
    /// The bounded Argon2id pool (SEC-3, PERF-8).
    pub hashes: Arc<HashPool>,
    /// Login backoff state, per account and per IP (SEC-5).
    pub logins: Arc<Mutex<LoginThrottle>>,
    /// Outstanding WebSocket tickets (SEC-7).
    pub tickets: Arc<Mutex<TicketStore>>,
    /// The mail transport, shared with the queue's worker (SEC-19, SEC-20).
    pub email: Arc<dyn EmailSender>,
    /// The bounded outbound mail queue (SEC-17, SEC-21).
    pub mail: MailQueue,
    /// Mail limit keyed by normalized email address (SEC-21).
    pub mail_addresses: Arc<Mutex<RateLimiter>>,
    /// Mail limit keyed by caller IP (SEC-21).
    pub mail_ips: Arc<Mutex<RateLimiter>>,
    /// Live connections per IP, capped per SEC-9.
    pub connections: Arc<ConnectionCap>,
    /// Failed join attempts per IP (SRV-4); one connection's own budget lives in
    /// [`crate::ws::connection`] and consults this share.
    pub join_ips: Arc<Mutex<RateLimiter>>,
    /// The lobby layer behind `/ws` (SRV-11, T3.4, T3.5).
    pub host: Arc<dyn LobbyHost>,
    /// The bounded match writer, when this process owns one (STO-6, PLAN 1.7).
    ///
    /// Readiness reads its backlog; the tests that inject their own lobby host
    /// have no writer of their own, so this is optional.
    pub reports: Option<MatchWriter>,
}

/// Build the shared state (PLAN 1.3).
///
/// T3.3 adds the database pool, the hash pool, the login throttle and the ticket
/// store; T3.8 adds the email sender. The signature stays stable so `main.rs`
/// and the tests keep working.
pub async fn build_state(config: Arc<Config>) -> Result<AppState, ServerError> {
    let store = PgStore::connect_lazy(
        &config.database_url,
        crate::storage::DEFAULT_MAX_CONNECTIONS,
    )?;
    build_state_with_store(config, store)
}

/// Build the state around an existing store (T3.3).
pub fn build_state_with_store(
    config: Arc<Config>,
    store: PgStore,
) -> Result<AppState, ServerError> {
    // SEC-19: a live process always mails through SMTP; tests build the same
    // state with a recording sender instead (see `build_state_with_email`).
    let email: Arc<dyn EmailSender> = SmtpSender::from_config(&config)?;
    build_state_with_email(config, store, email)
}

/// Build the state around an existing store and an explicit mail sender.
///
/// The integration tests inject a [`RecordingSender`](crate::email::sender::RecordingSender)
/// so they can read a link the way a user would, without a mail server.
pub fn build_state_with_email(
    config: Arc<Config>,
    store: PgStore,
    email: Arc<dyn EmailSender>,
) -> Result<AppState, ServerError> {
    build_state_inner(config, store, email, None)
}

/// Every game crate this binary serves, in registration order (WSP-4, GME-1).
///
/// A function rather than a `vec!` inside [`platform_host`] so the wiring test
/// pins the shipped list instead of a copy of it. Registration order does not
/// matter to the engine: [`GameRegistry`](superminigames_engine::registry::GameRegistry)
/// sorts by `GameId` (TYP-2).
pub fn game_factories() -> Vec<GameFactory> {
    vec![
        superminigames_games_chess::create,
        superminigames_games_checkers::create,
        superminigames_games_xiangqi::create,
        superminigames_games_shogi::create,
        superminigames_games_doushouqi::create,
    ]
}

/// Build the lobby layer a live server runs (SRV-1, T3.5, WSP-4).
///
/// M4 registers chess; M5 adds the remaining four game crates to the same list.
/// A build with no game registered would still work — the engine refuses
/// `StartMatch` for want of an eligible game (LOB-12) — but the list is the
/// honest set of games this binary serves.
fn platform_host(
    config: Arc<Config>,
    store: PgStore,
    supervisor: Arc<Supervisor>,
    writer: MatchWriter,
) -> Arc<dyn LobbyHost> {
    let options = HostOptions {
        // REP-3, STO-3: replay recording is off unless the operator enables it.
        engine: EngineOptions {
            record_replays: config.record_replays,
            inbox_capacity: INBOX_CAPACITY,
        },
        max_connections_per_account: config.max_connections_per_account,
        debug_seed: None,
        matchmaking_presets: crate::matchmaker::presets(),
        event_capacity: None,
    };
    let host = Arc::new(EngineLobbyHost::with_sink(
        supervisor,
        store,
        // WSP-4: every game crate this build serves, registered by factory.
        GameSet::new(game_factories()),
        options,
        Arc::new(StorageMatchSink::new(writer)),
    ));
    crate::matchmaker::spawn_maintenance(&host);
    host
}

/// Build the state around an existing store, mail sender and lobby host (T3.4).
///
/// `sqlx::test` hands each test its own migrated database, so the integration
/// tests build the real state — real routers, real hash pool, real throttle —
/// over that pool instead of over `DATABASE_URL`; the gateway tests also pass
/// their own [`LobbyHost`], and the email tests their own sender. Nothing here
/// touches the network, which also keeps the T3.2 tests working without a
/// database.
pub fn build_state_with_host(
    config: Arc<Config>,
    store: PgStore,
    email: Arc<dyn EmailSender>,
    host: Arc<dyn LobbyHost>,
) -> Result<AppState, ServerError> {
    build_state_inner(config, store, email, Some(host))
}

/// The one state builder; `host` is `None` for the layer a live server runs.
fn build_state_inner(
    config: Arc<Config>,
    store: PgStore,
    email: Arc<dyn EmailSender>,
    host: Option<Arc<dyn LobbyHost>>,
) -> Result<AppState, ServerError> {
    let metrics = Arc::new(Metrics::new());
    let supervisor = Arc::new(Supervisor::new(
        config.max_live_matches,
        Arc::clone(&metrics),
    ));

    // SEC-2: the pepper lives outside the database. Reading it once at startup
    // fails loudly rather than silently hashing without it.
    let pepper = match &config.pepper_file {
        Some(path) => Some(std::fs::read(path).map_err(|source| ServerError::Pepper {
            path: path.display().to_string(),
            source,
        })?),
        None => None,
    };
    let hasher = Arc::new(PasswordHasher::new(
        config.argon2_m_kib,
        config.argon2_t,
        config.argon2_p,
        pepper,
    )?);
    let hashes = Arc::new(HashPool::new(hasher, config.hash_pool_size));
    // OBS-3, SEC-3: expose the hash-pool queue depth on the internal listener.
    metrics.bind_hash_pool(Arc::clone(&hashes));
    // T6.1, STO-6: finished matches leave the match path through this bounded
    // queue; a database outage backs it up instead of stalling a match. The
    // handle is kept in the state so `/readyz` can read the backlog (PLAN 1.7).
    let (host, reports) = match host {
        Some(host) => (host, None),
        None => {
            let writer = crate::storage::queue::spawn(store.pool().clone());
            let host = platform_host(
                Arc::clone(&config),
                store.clone(),
                Arc::clone(&supervisor),
                writer.clone(),
            );
            (host, Some(writer))
        }
    };

    Ok(AppState {
        config,
        metrics,
        supervisor,
        // Not ready until the process has bound both listeners and, in T3.8, the
        // database answers (PLAN 8.3).
        ready: Arc::new(AtomicBool::new(false)),
        store,
        hashes,
        logins: Arc::new(Mutex::new(LoginThrottle::new(LOGIN_BACKOFF))),
        tickets: Arc::new(Mutex::new(TicketStore::new())),
        // SEC-17: one background task drains the bounded queue; a request only
        // ever enqueues.
        mail: queue::spawn(Arc::clone(&email)),
        email,
        mail_addresses: Arc::new(Mutex::new(RateLimiter::new(MAIL_PER_ADDRESS))),
        mail_ips: Arc::new(Mutex::new(RateLimiter::new(MAIL_PER_IP))),
        connections: Arc::new(ConnectionCap::new()),
        join_ips: Arc::new(Mutex::new(RateLimiter::new(FAILED_JOIN))),
        host,
        reports,
    })
}

/// The public router, served over TLS 1.3 (SEC-1).
///
/// T3.3 adds the auth routes, T3.4 the `/ws` upgrade and T3.8 the email routes.
pub fn api_router(state: AppState) -> Router {
    Router::new()
        .merge(auth_routes())
        .merge(account_routes())
        .merge(password_routes())
        .merge(history_routes())
        .merge(gateway_routes())
        .fallback(public_fallback)
        .layer(map_response(add_hsts))
        .with_state(state)
}

/// The authentication routes (T3.3, PLAN 3.2).
fn auth_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/login", post(auth::login))
        .route("/api/v1/logout", post(auth::logout))
        .route("/api/v1/logout-all", post(auth::logout_all))
        .route("/api/v1/me", get(auth::me).delete(auth::delete_account))
        .route("/api/v1/ws-ticket", post(auth::ws_ticket))
        // SEC-10: cap the JSON body before `serde_json` grows a buffer for it.
        .layer(DefaultBodyLimit::max(auth::MAX_BODY_BYTES))
        // PLAN 3.1: every auth response is uncacheable, including the 204s.
        .layer(map_response(add_no_store))
}

/// Registration, email verification and resend (T3.8, PLAN 3.2).
fn account_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/register", post(auth::register))
        .route("/api/v1/email/verify", post(auth::email_verify))
        .route("/api/v1/email/resend", post(auth::email_resend))
        .layer(DefaultBodyLimit::max(auth::MAX_BODY_BYTES))
        .layer(map_response(add_no_store))
}

/// Forgot, reset and change password (T3.8, PLAN 3.2).
fn password_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/password/forgot", post(password::forgot))
        .route("/api/v1/password/reset", post(password::reset))
        .route("/api/v1/password/change", post(password::change))
        .layer(DefaultBodyLimit::max(auth::MAX_BODY_BYTES))
        .layer(map_response(add_no_store))
}

/// The read-only match history routes (T6.2, PLAN 3.2).
///
/// Both are session routes and both are uncacheable: a match list is per
/// account, so a shared cache must never hold one (PLAN 3.1).
fn history_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/me/matches", get(history::list_matches))
        .route("/api/v1/matches/{match_id}", get(history::match_detail))
        .layer(map_response(add_no_store))
}

/// The WebSocket gateway route (T3.4, PLAN 3.2).
///
/// No body limit or no-store layer: an upgrade carries no body, and SEC-7's
/// rules for the credential are enforced by the handler itself.
fn gateway_routes() -> Router<AppState> {
    Router::new().route("/ws", get(upgrade::upgrade))
}

/// The loopback router for health and metrics (PLAN 8.3, M3 TLS ruling).
pub fn internal_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health::healthz))
        .route("/readyz", get(health::readyz))
        .route("/metrics", get(health::metrics))
        .with_state(state)
}

/// Every path that has no route is a bare 404 (T3.2).
async fn public_fallback(
    State(state): State<AppState>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    let head = match method {
        Method::GET => false,
        Method::HEAD => true,
        _ => return not_found(),
    };
    web::serve(&state, head, uri.path()).await
}

/// Every path that has no route is a bare 404 (T3.2).
fn not_found() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

/// Add `Strict-Transport-Security` to every public response (SEC-1).
async fn add_hsts(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::STRICT_TRANSPORT_SECURITY,
        HeaderValue::from_static("max-age=31536000; includeSubDomains"),
    );
    response
}

/// Add `Cache-Control: no-store` to every auth response (PLAN 3.1).
async fn add_no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
