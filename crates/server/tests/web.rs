//! Static web app and plaintext redirect (SRV-13, SEC-1, T-SEC-10).
//!
//! `SMG_WEB_ROOT` serves the built `web/dist` on the public TLS listener with
//! an `index.html` fallback for extensionless routes, and never lets a path
//! leave the root or shadow `/api` and `/ws`. `SMG_HTTP_REDIRECT_ADDR` opens
//! one plaintext listener that only redirects to HTTPS and answers ACME
//! HTTP-01 challenges from `SMG_ACME_ROOT`.

mod support;

use std::fs;
use std::path::PathBuf;

use support::{ClientVersions, TestServer, config_from_env, https_call, https_get, plain_get};

/// A temporary directory removed when the test ends.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("smg-web-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&path).expect("create the temporary directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A built web app with one hashed asset and an SPA shell.
fn web_root() -> TempDir {
    let root = TempDir::new();
    fs::write(
        root.0.join("index.html"),
        "<!doctype html><title>smg</title>",
    )
    .expect("write index.html");
    fs::create_dir_all(root.0.join("assets")).expect("create assets");
    fs::write(root.0.join("assets/app.js"), "console.log('smg');").expect("write app.js");
    root
}

fn redirect_port(addr: std::net::SocketAddr) -> u16 {
    addr.port()
}

#[tokio::test]
// REQ: SRV-13
async fn t_srv_13_static_assets_and_spa_fallback() {
    let root = web_root();
    let mut config = config_from_env();
    config.web_root = Some(root.0.clone());
    let server = TestServer::start(&config).await;

    let index = https_get(server.tls_addr, "/", ClientVersions::Tls13)
        .await
        .expect("GET /");
    assert_eq!(index.status, 200);
    assert_eq!(
        index.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(index.header("cache-control"), Some("no-cache"));
    assert_eq!(index.body_text(), "<!doctype html><title>smg</title>");

    let asset = https_get(server.tls_addr, "/assets/app.js", ClientVersions::Tls13)
        .await
        .expect("GET the asset");
    assert_eq!(asset.status, 200);
    assert_eq!(
        asset.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(
        asset.header("cache-control"),
        Some("public, max-age=31536000, immutable")
    );
    assert_eq!(asset.body_text(), "console.log('smg');");

    // A browser reload of a client-side route gets the shell.
    let deep = https_get(server.tls_addr, "/lobby/ABC123", ClientVersions::Tls13)
        .await
        .expect("GET a client route");
    assert_eq!(deep.status, 200);
    assert_eq!(deep.body_text(), "<!doctype html><title>smg</title>");

    // HEAD returns the headers with no body.
    let head = https_call(server.tls_addr, "HEAD", "/assets/app.js", &[], None)
        .await
        .expect("HEAD the asset");
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());
    assert_eq!(
        head.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );

    server.shutdown().await;
}

#[tokio::test]
// REQ: SRV-13
async fn t_srv_13_paths_outside_the_root_are_refused() {
    let root = TempDir::new();
    fs::write(root.0.join("index.html"), "shell").expect("write index.html");
    fs::write(root.0.join("secret.txt"), "do not serve").expect("write secret.txt");
    fs::write(
        root.0.parent().expect("parent").join("outside.txt"),
        "outside",
    )
    .expect("write");
    let mut config = config_from_env();
    config.web_root = Some(root.0.clone());
    let server = TestServer::start(&config).await;

    for path in [
        "/../secret.txt",
        "/%2e%2e/secret.txt",
        "/assets/..%2fsecret.txt",
        "/..%5csecret.txt",
        "/.env",
        "/assets/missing.js",
        "/api/unknown",
        "/%zz",
    ] {
        let response = https_get(server.tls_addr, path, ClientVersions::Tls13)
            .await
            .expect("request must complete");
        assert_eq!(response.status, 404, "path {path} must be refused");
    }

    let secret = https_get(server.tls_addr, "/secret.txt", ClientVersions::Tls13)
        .await
        .expect("GET secret.txt");
    assert_eq!(secret.status, 200);
    assert_eq!(secret.body_text(), "do not serve");

    server.shutdown().await;
}

#[tokio::test]
// REQ: SRV-13
async fn t_srv_13_without_web_root_unmatched_paths_stay_404() {
    let server = TestServer::start(&config_from_env()).await;

    let response = https_get(server.tls_addr, "/", ClientVersions::Tls13)
        .await
        .expect("GET /");
    assert_eq!(response.status, 404);

    server.shutdown().await;
}

#[tokio::test]
// REQ: SEC-1, T-SEC-10
async fn t_sec_10_plaintext_redirects_to_https() {
    let mut config = config_from_env();
    config.public_base_url = "https://game.example".to_owned();
    // Any address asks the test server for a redirect listener on an
    // ephemeral port; the test reads the bound port back.
    config.http_redirect_addr = Some("127.0.0.1:0".parse().expect("literal address"));
    let server = TestServer::start(&config).await;
    let addr = server
        .redirect_addr
        .expect("the redirect listener is bound");
    assert_ne!(redirect_port(addr), server.tls_addr.port());

    let get = plain_get(addr, "/lobby?x=1").await.expect("GET plain HTTP");
    assert_eq!(get.status, 301);
    assert_eq!(
        get.header("location"),
        Some("https://game.example/lobby?x=1")
    );

    let post = https_call(server.tls_addr, "GET", "/", &[], None).await;
    assert!(post.is_ok());
    let plain_post = post_plain(addr, "POST", "/join").await;
    assert_eq!(plain_post.status, 308);
    assert_eq!(
        plain_post.header("location"),
        Some("https://game.example/join")
    );

    server.shutdown().await;
}

#[tokio::test]
// REQ: SEC-1, T-SEC-10
async fn t_sec_10_redirect_uses_host_without_base_url() {
    let mut config = config_from_env();
    config.public_base_url.clear();
    config.http_redirect_addr = Some("127.0.0.1:0".parse().expect("literal address"));
    let server = TestServer::start(&config).await;
    let addr = server
        .redirect_addr
        .expect("the redirect listener is bound");

    let get = plain_get(addr, "/play").await.expect("GET plain HTTP");
    assert_eq!(get.status, 301);
    assert_eq!(get.header("location"), Some("https://localhost/play"));

    server.shutdown().await;
}

#[tokio::test]
// REQ: SEC-1, T-SEC-10
async fn t_sec_10_acme_challenge_is_answered_in_plaintext() {
    let root = TempDir::new();
    let challenges = root.0.join(".well-known").join("acme-challenge");
    fs::create_dir_all(&challenges).expect("create the challenge directory");
    fs::write(challenges.join("token-123"), "challenge-value").expect("write the challenge");

    let mut config = config_from_env();
    config.acme_root = Some(root.0.clone());
    config.http_redirect_addr = Some("127.0.0.1:0".parse().expect("literal address"));
    let server = TestServer::start(&config).await;
    let addr = server
        .redirect_addr
        .expect("the redirect listener is bound");

    let answer = plain_get(addr, "/.well-known/acme-challenge/token-123")
        .await
        .expect("GET the challenge");
    assert_eq!(answer.status, 200);
    assert_eq!(answer.body_text(), "challenge-value");

    let missing = plain_get(addr, "/.well-known/acme-challenge/missing")
        .await
        .expect("GET a missing challenge");
    assert_eq!(missing.status, 404);

    let escape = plain_get(addr, "/.well-known/acme-challenge/..%2f..%2fetc")
        .await
        .expect("GET a traversal attempt");
    assert_eq!(escape.status, 404);

    let plain_https = plain_get(addr, "/healthz").await.expect("GET /healthz");
    assert_eq!(plain_https.status, 301);
    assert!(
        plain_https
            .header("location")
            .is_some_and(|value| value.starts_with("https://")),
        "only the ACME path is answered in plaintext"
    );

    server.shutdown().await;
}

async fn post_plain(addr: std::net::SocketAddr, method: &str, path: &str) -> support::HttpResponse {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect to the redirect listener");
    let request =
        format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write the request");
    let mut raw = Vec::new();
    let read = async {
        loop {
            let mut buffer = [0_u8; 4096];
            match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(count) => raw.extend_from_slice(&buffer[..count]),
            }
        }
    };
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), read).await;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, _) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect::<Vec<_>>();
    support::HttpResponse {
        status,
        headers,
        body: Vec::new(),
    }
}
