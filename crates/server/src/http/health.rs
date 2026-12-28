//! Health and metrics endpoints (PLAN 8.3, OBS-3, T3.2).
//!
//! Served only on the loopback listener (`SMG_METRICS_ADDR`); there is no public plaintext listener.

use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::http::AppState;
use crate::storage::MatchWriter;
use crate::storage::queue::READY_QUEUE_LIMIT;

/// How long `/readyz` waits for the database probe before reporting 503.
const DB_READY_TIMEOUT: Duration = Duration::from_secs(2);

/// Liveness: the process is up (PLAN 8.3).
pub async fn healthz() -> &'static str {
    "ok"
}

/// Readiness: the ready flag is set, live matches are below the limit, the
/// match writer's backlog is below its own limit, and the database answers
/// (PLAN 8.3, PLAN 1.7, PERF-7).
///
/// A database outage does not stop live matches (STO-6), but an instance that
/// cannot reach its database is not ready to take new traffic. An instance that
/// has half-filled the report queue is not healthy either: reports are being
/// dropped, so it must stop taking traffic.
pub async fn readyz(State(state): State<AppState>) -> Response {
    if state.ready.load(Ordering::Acquire)
        && !state.supervisor.is_at_capacity()
        && !reports_backed_up(state.reports.as_ref())
        && database_reachable(&state).await
    {
        (StatusCode::OK, "ok").into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "not_ready" })),
        )
            .into_response()
    }
}

/// Probe the database with a bounded timeout (PLAN 8.3).
async fn database_reachable(state: &AppState) -> bool {
    matches!(
        tokio::time::timeout(DB_READY_TIMEOUT, state.store.ping()).await,
        Ok(Ok(()))
    )
}

/// PLAN 1.7: an instance whose match-report backlog has passed the limit is
/// dropping the reports it was given, so it must stop taking traffic.
///
/// Split out so the rule can be tested without a live server; [`readyz`] is the
/// only caller.
pub fn reports_backed_up(writer: Option<&MatchWriter>) -> bool {
    writer.is_some_and(|writer| writer.pending() >= READY_QUEUE_LIMIT)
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
