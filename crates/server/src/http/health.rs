//! Internal health and metrics endpoints (PLAN 8.3, OBS-3, T3.2).
//!
//! These are served only on the loopback listener (`SMG_METRICS_ADDR`), per the
//! M3 TLS ruling: there is no public plaintext listener.

use std::sync::atomic::Ordering;

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::http::AppState;

/// Liveness: the process is up (PLAN 8.3).
pub async fn healthz() -> &'static str {
    "ok"
}

/// Readiness: the ready flag is set and live matches are below the limit
/// (PLAN 8.3, PERF-7).
pub async fn readyz(State(state): State<AppState>) -> Response {
    if state.ready.load(Ordering::Acquire) && !state.supervisor.is_at_capacity() {
        (StatusCode::OK, "ok").into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "not_ready" })),
        )
            .into_response()
    }
}

/// Prometheus metrics in text exposition format (OBS-3, OBS-4).
pub async fn metrics(State(state): State<AppState>) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        state.metrics.render(),
    )
        .into_response()
}
