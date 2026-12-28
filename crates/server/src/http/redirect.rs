//! Optional plaintext listener that only redirects to HTTPS (SEC-1, T-SEC-10).
//!
//! Bound only when `SMG_HTTP_REDIRECT_ADDR` is set (deployment: `0.0.0.0:80`).
//! An ACME HTTP-01 challenge path is answered from `SMG_ACME_ROOT` so certbot
//! can issue and renew without stopping the server; every other request is
//! answered with a redirect to the same host and path over HTTPS. Nothing else
//! is ever served in plaintext: the TLS listener stays the only app listener.

use axum::Router;
use axum::body::Body;
use axum::extract::{OriginalUri, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use super::AppState;

/// The path prefix certbot writes its HTTP-01 challenge files under.
const ACME_PREFIX: &str = "/.well-known/acme-challenge/";

/// The plaintext redirect router (SEC-1).
pub fn redirect_router(state: AppState) -> Router {
    Router::new().fallback(redirect).with_state(state)
}

async fn redirect(
    State(state): State<AppState>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    headers: HeaderMap,
) -> Response {
    let path = uri.path();
    if method == Method::GET && path.starts_with(ACME_PREFIX) {
        return acme_challenge(&state, &path[ACME_PREFIX.len()..]).await;
    }
    let Some(location) = https_location(&state, &headers, &uri) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(location) = HeaderValue::from_str(&location) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let status = if method == Method::GET || method == Method::HEAD {
        StatusCode::MOVED_PERMANENTLY
    } else {
        StatusCode::PERMANENT_REDIRECT
    };
    let mut response = status.into_response();
    response.headers_mut().insert(header::LOCATION, location);
    response
}

/// Answer one HTTP-01 challenge token from the configured webroot.
async fn acme_challenge(state: &AppState, token: &str) -> Response {
    let Some(root) = state.config.acme_root.as_deref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if token.is_empty()
        || token == "."
        || token == ".."
        || token.contains('/')
        || token.contains('\\')
        || token.contains('\0')
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = root.join(".well-known").join("acme-challenge").join(token);
    let Ok(body) = tokio::fs::read(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        )],
        Body::from(body),
    )
        .into_response()
}

/// `https://<authority><path and query>` for the TLS origin this server serves.
///
/// The authority is the configured `SMG_PUBLIC_BASE_URL` when it has one, so a
/// caller-supplied `Host` header cannot choose the redirect target; the header
/// is only a fallback when the base URL carries no host.
fn https_location(state: &AppState, headers: &HeaderMap, uri: &Uri) -> Option<String> {
    let authority = base_authority(&state.config.public_base_url).or_else(|| {
        headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
            .filter(|host| valid_host(host))
            .map(str::to_owned)
    })?;
    let path = uri
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/");
    Some(format!("https://{authority}{path}"))
}

/// The host[:port] of a base URL without its scheme and trailing path.
fn base_authority(base_url: &str) -> Option<String> {
    let rest = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    valid_host(authority).then(|| authority.to_owned())
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
        })
}
