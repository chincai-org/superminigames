//! The desktop and mobile shell (T7.5, WSP-7).
//!
//! It is a window around the same web UI, which is served from the same origin as
//! the API so the session cookie and the gateway upgrade behave as they do in a
//! browser (SEC-6, SEC-7, DEC-68). Nothing about matchmaking, the mirror, the
//! clocks or the premove rule lives here.

#![forbid(unsafe_code)]

use std::error::Error;

/// The origin the window opens when nothing overrides it: the Vite preview that
/// proxies `/api` and `/ws` on one origin (DEC-68).
const DEFAULT_APP_URL: &str = "http://localhost:4173";

/// The origin the window opens (WSP-7, DEC-68).
///
/// A desktop launch reads `SMG_APP_URL` from its environment, so a deployed host
/// needs no rebuild. A mobile shell is started by the launcher, not a shell, so
/// it has no environment to read: its origin is baked in at build time instead
/// (`SMG_APP_URL=https://<host> tauri android build`).
fn app_url() -> String {
    let runtime = std::env::var("SMG_APP_URL").unwrap_or_default();
    if !runtime.is_empty() {
        return runtime;
    }
    match option_env!("SMG_APP_URL") {
        Some(url) if !url.is_empty() => url.to_string(),
        _ => DEFAULT_APP_URL.to_string(),
    }
}

/// The shell has nothing to recover from, so the failure is the exit status
/// (FLR-8: no `unwrap`/`expect`).
fn main() -> Result<(), Box<dyn Error>> {
    let url = app_url();
    tauri::Builder::default()
        .setup(move |app| {
            open_window(app, &url)?;
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}

/// Open the one window this shell has, pointed at the UI origin (WSP-7).
fn open_window(app: &mut tauri::App, url: &str) -> Result<(), Box<dyn Error>> {
    tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::External(url.parse()?))
        .title("SuperMiniGames")
        .inner_size(1100.0, 780.0)
        .min_inner_size(480.0, 640.0)
        .build()?;
    Ok(())
}
