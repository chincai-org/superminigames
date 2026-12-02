//! Health, readiness, metrics and the shared HTTP error shape (PLAN 3.1, 3.5,
//! 8.3, OBS-3, T3.2 "Done when").

mod support;

use axum::body::to_bytes;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use superminigames_protocol::ErrorCode;
use superminigames_server::http::error::ApiError;
use support::{TestServer, config_from_env, plain_get};

#[tokio::test]
// REQ: PLAN 8.3, T3.2
async fn t3_2_healthz_and_readyz_on_the_internal_listener() {
    let server = TestServer::start(&config_from_env()).await;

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

#[tokio::test]
// REQ: PLAN 8.3, PERF-7
async fn t3_2_readyz_is_503_at_capacity() {
    let mut config = config_from_env();
    config.max_live_matches = 1;
    let server = TestServer::start(&config).await;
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
