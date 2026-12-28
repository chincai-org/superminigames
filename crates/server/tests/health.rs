//! Health, readiness, metrics and the shared HTTP error shape (PLAN 3.1, 3.5,
//! 8.3, OBS-3, T3.2 "Done when").

mod support;

use axum::body::to_bytes;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use sqlx::PgPool;
use superminigames_core::config::{GameFilterMode, MatchConfig};
use superminigames_core::ids::{LobbyId, MatchId};
use superminigames_engine::report::MatchReport;
use superminigames_protocol::ErrorCode;
use superminigames_server::http::error::ApiError;
use superminigames_server::http::health::reports_backed_up;
use superminigames_server::storage::queue::{self, FinishedMatch, READY_QUEUE_LIMIT};
use superminigames_server::storage::{DEFAULT_MAX_CONNECTIONS, PgStore};
use support::{TestServer, config_from_env, plain_get};
use uuid::Uuid;

#[sqlx::test(migrations = "../../migrations")]
// REQ: PLAN 8.3, T3.2
async fn t3_2_healthz_and_readyz_on_the_internal_listener(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;

    let health = plain_get(server.internal_addr, "/healthz")
        .await
        .expect("GET /healthz");
    assert_eq!(health.status, 200);
    assert_eq!(health.body_text(), "ok");

    let not_ready = plain_get(server.internal_addr, "/readyz")
        .await
        .expect("GET /readyz before ready");
    assert_eq!(not_ready.status, 503, "the process is not ready yet");

    server.set_ready(true);
    let ready = plain_get(server.internal_addr, "/readyz")
        .await
        .expect("GET /readyz after ready");
    assert_eq!(ready.status, 200);
    assert_eq!(ready.body_text(), "ok");

    server.shutdown().await;
}

#[sqlx::test(migrations = "../../migrations")]
// REQ: PLAN 8.3, PLAN 1.7
async fn t3_2_readyz_is_503_at_capacity(pool: PgPool) {
    let mut config = config_from_env();
    config.max_live_matches = 1;
    let server = TestServer::start_with_pool(&config, pool).await;
    server.set_ready(true);

    let ready = plain_get(server.internal_addr, "/readyz")
        .await
        .expect("GET /readyz while below capacity");
    assert_eq!(ready.status, 200);

    let admission = server
        .state()
        .supervisor
        .try_admit()
        .expect("the single match slot is free");
    assert!(
        server
            .state()
            .metrics
            .render()
            .contains("smg_live_matches 1"),
        "the gauge follows the authoritative count"
    );

    let busy = plain_get(server.internal_addr, "/readyz")
        .await
        .expect("GET /readyz at capacity");
    assert_eq!(busy.status, 503, "a full server is not ready (PERF-7)");

    drop(admission);
    assert!(
        server
            .state()
            .metrics
            .render()
            .contains("smg_live_matches 0"),
        "dropping the guard republishes the gauge"
    );
    let recovered = plain_get(server.internal_addr, "/readyz")
        .await
        .expect("GET /readyz after the slot is released");
    assert_eq!(recovered.status, 200);

    server.shutdown().await;
}

#[tokio::test]
// REQ: PLAN 8.3, STO-6
async fn t3_2_readyz_is_503_when_the_database_is_unreachable() {
    let mut config = config_from_env();
    config.database_url = "postgres://nobody@127.0.0.1:1/none".to_owned();
    let server = TestServer::start(&config).await;
    server.set_ready(true);

    let response = plain_get(server.internal_addr, "/readyz")
        .await
        .expect("GET /readyz with an unreachable database");
    assert_eq!(
        response.status, 503,
        "an instance without its database is not ready (PLAN 8.3)"
    );

    server.shutdown().await;
}

/// A report that only has to be enqueued: readiness never reads it, and the
/// writer it is handed to has no database to reach.
fn idle_report() -> MatchReport {
    MatchReport {
        match_id: MatchId(Uuid::new_v4()),
        lobby_id: LobbyId(Uuid::new_v4()),
        config: MatchConfig {
            rounds: 1,
            round_time_limit_secs: 60,
            seed: 1,
            max_absent_round_starts: 1,
            filter: GameFilterMode::AllowList(Vec::new()),
        },
        rounds: Vec::new(),
        final_ranking: Vec::new(),
        ended_early: false,
    }
}

/// One finished match for the queue, with the two server instants.
fn idle_finished() -> FinishedMatch {
    let now = chrono::Utc::now();
    FinishedMatch {
        report: idle_report(),
        started_at: now,
        ended_at: now,
    }
}

/// PLAN 1.7, STO-6: a database outage does not stop matches, but an instance
/// whose match-report queue has backed up past its limit is not ready, because
/// it is dropping the reports it was given.
// REQ: PLAN 1.7, STO-6
#[tokio::test]
async fn a_backed_up_report_queue_is_not_ready() {
    // The test harnesses that inject their own lobby host own no queue, and
    // readiness must not depend on one existing.
    assert!(!reports_backed_up(None), "no queue is an empty queue");

    // A pool that never connects is what an outage looks like to the writer:
    // the first report blocks on the acquire, so the backlog holds still.
    let stalled = PgStore::connect_lazy(
        "postgres://nobody@127.0.0.1:1/none",
        DEFAULT_MAX_CONNECTIONS,
    )
    .expect("a lazy pool is built without connecting");
    let writer = queue::spawn(stalled.pool().clone());

    for _ in 1..READY_QUEUE_LIMIT {
        assert!(writer.try_send(idle_finished()), "the queue has room");
    }
    assert_eq!(writer.pending(), READY_QUEUE_LIMIT - 1);
    assert!(
        !reports_backed_up(Some(&writer)),
        "PLAN 1.7: one report short of the limit is still ready"
    );

    assert!(writer.try_send(idle_finished()), "the queue has room");
    assert_eq!(writer.pending(), READY_QUEUE_LIMIT);
    assert!(
        reports_backed_up(Some(&writer)),
        "PLAN 1.7: a backlog at the limit stops the instance reporting ready"
    );
}

#[tokio::test]
// REQ: PLAN 3.1, PLAN 3.5, PRO-8
async fn t3_2_api_error_body_status_and_cache_control() {
    for (code, status) in [
        (ErrorCode::MalformedMessage, StatusCode::BAD_REQUEST),
        (ErrorCode::Unauthorized, StatusCode::UNAUTHORIZED),
        (ErrorCode::EmailNotVerified, StatusCode::FORBIDDEN),
        (ErrorCode::LobbyFull, StatusCode::CONFLICT),
        (ErrorCode::InvalidJoinCode, StatusCode::CONFLICT),
        (ErrorCode::RateLimited, StatusCode::TOO_MANY_REQUESTS),
        (ErrorCode::ServerBusy, StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let response = ApiError::new(code, "nope").into_response();
        assert_eq!(response.status(), status, "PLAN 3.5 status for {code:?}");
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "every error is uncacheable"
        );

        let body = to_bytes(response.into_body(), 1024)
            .await
            .expect("read the error body");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("JSON error body");
        let error = json["error"]
            .as_object()
            .expect("the `error` envelope object (PLAN 3.1)");
        assert_eq!(error.len(), 2, "exactly `code` and `message` (PLAN 3.1)");
        assert_eq!(
            json["error"]["code"],
            serde_json::to_value(code).expect("code to JSON"),
            "the wire code is the snake_case protocol code (PRO-8)"
        );
        assert_eq!(json["error"]["message"], "nope");
    }
}

#[tokio::test]
// REQ: OBS-3, T3.2
async fn t3_2_metrics_are_served_on_the_internal_listener() {
    let server = TestServer::start(&config_from_env()).await;

    let metrics = plain_get(server.internal_addr, "/metrics")
        .await
        .expect("GET /metrics");
    assert_eq!(metrics.status, 200);
    assert_eq!(
        metrics.header("content-type"),
        Some("text/plain; version=0.0.4")
    );
    assert!(
        metrics
            .body_text()
            .contains("# TYPE smg_lobby_created_total counter"),
        "{}",
        metrics.body_text()
    );

    server.shutdown().await;
}
