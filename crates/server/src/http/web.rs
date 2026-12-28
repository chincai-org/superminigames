//! The built web app on the public listener (SRV-13, SEC-1).
//!
//! `SMG_WEB_ROOT` points at the directory `npm run build` writes (`web/dist`).
//! A path under it is served as a file; a path with no extension that names no
//! file falls back to `index.html`, so a browser reload of a UI route still
//! boots the app. `/api/...` and `/ws` never fall through to the app. Without
//! `SMG_WEB_ROOT` every unmatched path is the bare 404 the API tests expect.
//!
//! This is not a general file server: the path is percent-decoded, split on
//! `/` and every segment must be a plain name (no `.`, `..`, hidden file or
//! `\`), so a request can only ever name a file under the root.

use std::path::{Path, PathBuf};

use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::AppState;

/// The longest request path considered for a static file.
const MAX_PATH_BYTES: usize = 1024;

/// Serve `path` from the configured web root, or the bare 404 (SRV-13).
pub async fn serve(state: &AppState, head: bool, path: &str) -> Response {
    let Some(root) = state.config.web_root.as_deref() else {
        return not_found();
    };
    if path.len() > MAX_PATH_BYTES || path == "/ws" || path == "/api" || path.starts_with("/api/") {
        return not_found();
    }
    let Some(decoded) = percent_decode(path) else {
        return not_found();
    };
    let Some(segments) = plain_segments(&decoded) else {
        return not_found();
    };
    let Some((file, is_index)) = resolve(root, &segments, decoded.ends_with('/')).await else {
        return not_found();
    };
    let Ok(body) = tokio::fs::read(&file).await else {
        return not_found();
    };

    let mut response = Response::new(if head {
        Body::empty()
    } else {
        Body::from(body)
    });
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&file)),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control(&file, is_index, root)),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// The file to serve: a directory is its `index.html`, a missing extensionless
/// path is the app shell, and a missing asset is a 404.
async fn resolve(root: &Path, segments: &[&str], trailing_slash: bool) -> Option<(PathBuf, bool)> {
    if trailing_slash || segments.is_empty() {
        return Some((root.join("index.html"), true));
    }
    let mut candidate = root.to_path_buf();
    for segment in segments {
        candidate.push(segment);
    }
    match tokio::fs::metadata(&candidate).await {
        Ok(metadata) if metadata.is_dir() => Some((candidate.join("index.html"), true)),
        Ok(_) => Some((candidate, false)),
        Err(_)
            if segments
                .last()
                .is_some_and(|segment| !segment.contains('.')) =>
        {
            Some((root.join("index.html"), true))
        }
        Err(_) => None,
    }
}

/// Decode `%XX` escapes; `None` for a malformed escape or non-UTF-8 path.
fn percent_decode(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            decoded.push(high << 4 | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The plain path segments, or `None` when one could leave the root.
fn plain_segments(path: &str) -> Option<Vec<&str>> {
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment.starts_with('.') || segment.contains('\0') || segment.contains('\\') {
            return None;
        }
        segments.push(segment);
    }
    Some(segments)
}

fn content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    match extension.to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "wasm" => "application/wasm",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// The shell is always revalidated; content-hashed build assets never change.
fn cache_control(file: &Path, is_index: bool, root: &Path) -> &'static str {
    if is_index {
        return "no-cache";
    }
    let under_assets = file.strip_prefix(root).ok().is_some_and(|relative| {
        relative
            .components()
            .next()
            .is_some_and(|part| part.as_os_str() == "assets")
    });
    if under_assets {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    }
}

fn not_found() -> Response {
    StatusCode::NOT_FOUND.into_response()
}
