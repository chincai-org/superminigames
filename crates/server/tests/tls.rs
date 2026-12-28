//! TLS 1.3-only transport (SEC-1, SEC-17, T-SEC-10, T-SEC-17, LAT-1, T3.2).
//!
//! The public listener must speak TLS 1.3 and nothing else, keep the accepted
//! socket low-latency, and never let one silent client stall it. This file
//! checks the TLS 1.2 rejection, the absent plaintext path, a successful 1.3
//! request with HSTS, `TCP_NODELAY`, and the bounded, non-blocking handshake
//! (SEC-17).

mod support;

use std::time::Duration;

use tokio::io::AsyncReadExt;

use support::{
    ClientVersions, TestServer, config_from_env, https_get, raw_plain_get, tls_server_config,
};

#[tokio::test]
// REQ: SEC-1, T-SEC-10
async fn t_sec_10_tls12_handshake_fails() {
    let server = TestServer::start(&config_from_env()).await;

    let result = https_get(server.tls_addr, "/", ClientVersions::Tls12Only).await;
    assert!(
        result.is_err(),
        "a TLS 1.2-only client must not complete a handshake"
    );

    server.shutdown().await;
}

#[tokio::test]
// REQ: SEC-1, T-SEC-10
async fn t_sec_10_plaintext_is_not_served() {
    let server = TestServer::start(&config_from_env()).await;

    let raw = raw_plain_get(server.tls_addr, "/healthz")
        .await
        .expect("connect to the TLS port");
    assert!(
        !raw.starts_with(b"HTTP/"),
        "the TLS port must not answer plain HTTP: {:?}",
        String::from_utf8_lossy(&raw)
    );

    server.shutdown().await;
}

#[tokio::test]
// REQ: SEC-1
async fn t_sec_1_tls13_request_succeeds_with_hsts() {
    let server = TestServer::start(&config_from_env()).await;

    let response = https_get(server.tls_addr, "/", ClientVersions::Tls13)
        .await
        .expect("a TLS 1.3 request must succeed");
    assert_eq!(response.status, 404, "the public router has no routes yet");
    let hsts = response
        .header("strict-transport-security")
        .expect("every public response carries HSTS (SEC-1)");
    assert!(hsts.contains("max-age="), "unexpected HSTS value: {hsts}");

    server.shutdown().await;
}

#[tokio::test]
// REQ: LAT-1, T-LAT-1
async fn t_lat_1_accepted_socket_has_nodelay() {
    let listener = superminigames_server::tls::TlsListener::bind(
        tls_server_config(),
        "127.0.0.1:0".parse().expect("literal address"),
    )
    .await
    .expect("bind the TLS listener");
    let addr = listener.local_addr().expect("local address");

    let _client = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect a raw TCP socket");
    let (accepted, _) = listener.accept_tcp().await.expect("accept the socket");
    assert!(
        accepted.nodelay().expect("read TCP_NODELAY"),
        "TCP_NODELAY is set on the accepted socket (LAT-1)"
    );
}

#[tokio::test]
// REQ: SEC-17, T-SEC-17
async fn t_sec_17_a_stalled_handshake_does_not_block_accept() {
    // A five-second handshake budget is far longer than the request below: an
    // accept loop that awaited the handshake would still be parked when the
    // one-second outer timeout fires.
    let server =
        TestServer::start_with_handshake_timeout(&config_from_env(), Duration::from_secs(5)).await;

    // A client that connects and never sends a ClientHello (SEC-17).
    let stalled = tokio::net::TcpStream::connect(server.tls_addr)
        .await
        .expect("open a stalled TCP connection");

    // The next real connection must still be served immediately, while the
    // first handshake is still pending.
    let response = tokio::time::timeout(
        Duration::from_secs(1),
        https_get(server.tls_addr, "/", ClientVersions::Tls13),
    )
    .await
    .expect("a stalled handshake must not block the next accept")
    .expect("the TLS 1.3 request must succeed while the stall is pending");
    assert_eq!(response.status, 404);

    // Dropping the silent client lets its pending handshake finish as an EOF,
    // so graceful shutdown does not wait out the long timeout.
    drop(stalled);
    server.shutdown().await;
}

#[tokio::test]
// REQ: SEC-17, T-SEC-17
async fn t_sec_17_a_stalled_handshake_is_dropped_at_the_timeout() {
    // Shorten the handshake budget so the test proves the connection task closes
    // a stalled handshake at the deadline without waiting the 10 s default.
    let server =
        TestServer::start_with_handshake_timeout(&config_from_env(), Duration::from_millis(250))
            .await;

    let mut stalled = tokio::net::TcpStream::connect(server.tls_addr)
        .await
        .expect("open a stalled TCP connection");

    // The server drops the stalled socket when its handshake times out.
    let mut byte = [0_u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(2), stalled.read(&mut byte)).await;
    assert!(
        read.is_ok(),
        "the server must close a stalled handshake once the timeout elapses"
    );

    server.shutdown().await;
}
