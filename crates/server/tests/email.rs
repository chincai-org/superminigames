//! Task T3.8: registration, email verification and password reset.
//!
//! REQ: SEC-4, SEC-14, SEC-19, SEC-20, SEC-21, SEC-22
//!
//! The HTTP tests use `#[sqlx::test]`, which gives every test its own migrated
//! database, and drive the real routers over the real TLS listener. The server
//! under test records its mail with a `RecordingSender`, so a test reads a
//! confirmation link the way a user would.

mod support;

use std::time::Duration;

use chrono::Utc;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use superminigames_server::auth::password::{is_breached, normalize_password};
use superminigames_server::auth::reset::{self, EmailTokenKind, RESET_TTL, VERIFY_TTL};
use superminigames_server::auth::session::SESSION_COOKIE;
use superminigames_server::config::Config;
use superminigames_server::storage::{NewAccount, NewEmailToken};
use uuid::Uuid;

use superminigames_server::email::sender::OutboundMail;
use support::{HttpResponse, TestServer, config_from_env, https_call, https_json};

/// A password that satisfies the SEC-4 policy, so fixtures read as a user would.
const PASSWORD: &str = "correct horse battery staple";
/// The password chosen to replace [`PASSWORD`] in the change/reset tests.
const NEW_PASSWORD: &str = "a brand new longer passphrase";
/// The `Origin` the server accepts, taken from its own configuration (SEC-6).
fn allowed_origin(config: &Config) -> String {
    config
        .allowed_origins
        .first()
        .cloned()
        .expect("SMG_ALLOWED_ORIGINS must name at least one origin")
}

/// The `Cookie` header that carries a session.
fn cookie_header(token: &str) -> (&'static str, String) {
    ("Cookie", format!("{SESSION_COOKIE}={token}"))
}

/// Insert an account whose password the server's own pool hashed.
async fn seed_account(server: &TestServer, username: &str, email: &str, verified: bool) -> Uuid {
    let state = server.state();
    let phc = state
        .hashes
        .hash(normalize_password(PASSWORD).expect("the fixture password meets the policy"))
        .await
        .expect("hash the fixture password");
    let id = Uuid::new_v4();
    state
        .store
        .create_account(&NewAccount {
            id,
            username: username.to_owned(),
            password_hash: phc,
            email: email.to_owned(),
            email_verified_at: verified.then(Utc::now),
        })
        .await
        .expect("insert the fixture account");
    id
}

/// `POST /api/v1/login`.
async fn post_login(server: &TestServer, username: &str, password: &str) -> HttpResponse {
    https_json(
        server.tls_addr,
        "POST",
        "/api/v1/login",
        &[],
        &serde_json::json!({ "username": username, "password": password }),
    )
    .await
    .expect("a login request")
}

/// `POST /api/v1/register`.
async fn post_register(
    server: &TestServer,
    username: &str,
    email: &str,
    password: &str,
) -> HttpResponse {
    https_json(
        server.tls_addr,
        "POST",
        "/api/v1/register",
        &[],
        &serde_json::json!({ "username": username, "email": email, "password": password }),
    )
    .await
    .expect("a register request")
}

/// `POST /api/v1/password/forgot`.
async fn post_forgot(server: &TestServer, email: &str) -> HttpResponse {
    https_json(
        server.tls_addr,
        "POST",
        "/api/v1/password/forgot",
        &[],
        &serde_json::json!({ "email": email }),
    )
    .await
    .expect("a forgot request")
}

/// `POST /api/v1/email/verify`.
async fn post_verify(server: &TestServer, token: &str) -> HttpResponse {
    https_json(
        server.tls_addr,
        "POST",
        "/api/v1/email/verify",
        &[],
        &serde_json::json!({ "token": token }),
    )
    .await
    .expect("a verify request")
}

/// The token in a mail body's link, which is the only way a user would see it.
fn token_from(mail: &OutboundMail) -> String {
    let start = mail
        .body
        .find("token=")
        .expect("the mail must contain a link")
        + "token=".len();
    mail.body[start..]
        .split(|c: char| c.is_whitespace() || c == '\r' || c == '\n')
        .next()
        .expect("a token value")
        .to_owned()
}

/// SEC-4: a breached password is rejected like any other weak one.
// REQ: SEC-4
// No `// TEST:` tag: section 17 has no T-SEC id for the breach list (T-SEC-4 is
// the unknown-versus-wrong-password timing test) and this crate has no
// k-anonymity service, so the local list is the whole of the requirement.
#[test]
fn t_sec_4_a_breached_password_is_rejected() {
    // Membership itself, including the case and compatibility spellings that
    // must fold onto the same list entry.
    for breached in [
        "password",
        "PASSWORD",
        "123456",
        "qwerty",
        "iloveyou",
        "\u{ff50}\u{ff41}\u{ff53}\u{ff53}\u{ff57}\u{ff4f}\u{ff52}\u{ff44}",
    ] {
        assert!(
            is_breached(breached),
            "{breached} must be on the embedded breach list"
        );
    }

    // Longer than the 10-character minimum, so the only rule left to reject
    // them is the breach rule itself: this is not the length check passing.
    for breached in ["password123", "1234567890"] {
        assert_eq!(
            normalize_password(breached),
            Err(superminigames_protocol::ErrorCode::WeakPassword),
            "SEC-4 must reject the breached password {breached}"
        );
    }

    // Control: a long, clean passphrase passes the same policy, so the
    // rejections above come from the list and not from a policy that refuses
    // everything.
    assert!(!is_breached("a brand new longer passphrase"));
    assert!(normalize_password("a brand new longer passphrase").is_ok());
}

/// SEC-4: the breach check lowercases but does not case-fold, and that narrow
/// rule is deliberate — SEC-4 asks for a check against a local list.
// REQ: SEC-4
// No `// TEST:` tag: section 17 has no T-SEC id for the breach list.
#[test]
fn t_sec_4_lowercase_mapping_is_not_case_folding() {
    assert!(is_breached("password123"));
    // Unicode lowercase mapping leaves `ß` alone, so this is a different
    // candidate. Full case folding (which the CaseFolding table would map to
    // `ss`) is not implemented and not required: see `is_breached`.
    assert!(
        !is_breached("pa\u{df}word123"),
        "documented behaviour: lowercase mapping is not case folding"
    );
    assert!(
        normalize_password("pa\u{df}word123").is_ok(),
        "SEC-4: only the listed entries are rejected, and this is not one"
    );
}

/// T-SEC-11: `forgot` answers identically and mails only a verified address.
// TEST: T-SEC-11
// REQ: SEC-20
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_11_forgot_is_generic_and_mails_only_a_verified_address(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", "alice@example.test", true).await;
    let before = server.state().hashes.completed();

    let known = post_forgot(&server, "alice@example.test").await;
    let known_hashes = server.state().hashes.completed();
    let unknown = post_forgot(&server, "nobody@example.test").await;

    assert_eq!(known.status, 202, "body: {}", known.body_text());
    assert_eq!(unknown.status, 202, "body: {}", unknown.body_text());
    assert_eq!(
        known.body_text(),
        unknown.body_text(),
        "the two responses must be byte-identical"
    );
    assert_eq!(
        known_hashes,
        before + 1,
        "SEC-3: a known address must spend one hash"
    );
    assert_eq!(
        server.state().hashes.completed(),
        known_hashes + 1,
        "SEC-3: an unknown address must spend one hash too"
    );

    let mail = support::wait_for_mail(&server, 1, Duration::from_secs(2)).await;
    assert_eq!(
        mail.len(),
        1,
        "only the verified address may receive a reset mail"
    );
    assert_eq!(mail[0].to, "alice@example.test");
}

/// T-SEC-12: a reset token is single use, invalidates older ones and revokes
/// every session; the TTLs match SEC-19/SEC-20.
// TEST: T-SEC-12
// REQ: SEC-20
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_12_reset_is_single_use_and_revokes_every_session(pool: PgPool) {
    let now = Utc::now();
    assert_eq!(VERIFY_TTL, Duration::from_secs(24 * 60 * 60));
    assert_eq!(RESET_TTL, Duration::from_secs(30 * 60));
    assert!(
        reset::is_expired(
            reset::expiry_from(EmailTokenKind::Reset, now),
            now + Duration::from_secs(30 * 60),
        ),
        "a reset token must be dead at 30 minutes"
    );
    assert!(
        !reset::is_expired(
            reset::expiry_from(EmailTokenKind::Verify, now),
            now + Duration::from_secs(24 * 60 * 60) - Duration::from_secs(1),
        ),
        "a verify token must still work just before 24 hours"
    );

    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool.clone()).await;
    seed_account(&server, "alice", "alice@example.test", true).await;

    // A live session that a reset must destroy.
    let session = post_login(&server, "alice", PASSWORD).await;
    assert_eq!(session.status, 200);
    let token = session.session_token().expect("a session token").to_owned();

    // Two requests: the newer link invalidates the older one.
    let first = post_forgot(&server, "alice@example.test").await;
    assert_eq!(first.status, 202);
    let older = token_from(&support::wait_for_mail(&server, 1, Duration::from_secs(2)).await[0]);
    let second = post_forgot(&server, "alice@example.test").await;
    assert_eq!(second.status, 202);
    let mail = support::wait_for_mail(&server, 2, Duration::from_secs(2)).await;
    let newer = token_from(&mail[mail.len() - 1]);

    // SEC-20: the token is stored only as SHA-256, never recoverable from the
    // database. The rows are read before the reset spends and clears them, so
    // this cannot pass on a fixture planted by the test.
    let stored: Vec<Vec<u8>> = sqlx::query_scalar!(
        r#"select token_hash as "token_hash!" from email_tokens where kind = 'reset'"#
    )
    .fetch_all(&pool)
    .await
    .expect("read the stored reset hashes");
    let expected = Sha256::digest(newer.as_bytes());
    assert!(
        stored
            .iter()
            .any(|hash| hash.as_slice() == expected.as_slice()),
        "SEC-20: the reset token must be stored as its SHA-256"
    );
    assert!(
        !stored
            .iter()
            .any(|hash| hash.as_slice() == newer.as_bytes()),
        "SEC-20: the raw token must never be stored"
    );

    let stale = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/password/reset",
        &[],
        &serde_json::json!({ "token": older, "new_password": NEW_PASSWORD }),
    )
    .await
    .expect("a reset with the older token");
    assert_eq!(stale.status, 400, "body: {}", stale.body_text());
    assert_eq!(stale.error_code(), "invalid_token");

    let reset = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/password/reset",
        &[],
        &serde_json::json!({ "token": newer, "new_password": NEW_PASSWORD }),
    )
    .await
    .expect("a reset request");
    assert_eq!(reset.status, 204, "body: {}", reset.body_text());
    assert!(
        reset.session_token().is_none(),
        "SEC-20: a reset must not issue a session"
    );

    // SEC-20: the token is stored only as SHA-256, never recoverable from the
    // database. This reads the row the request actually wrote, so it cannot pass
    // on a fixture planted by the test.
    // SEC-20: the account owner is told the password changed.
    let notified = support::wait_for_mail(&server, 3, Duration::from_secs(2)).await;
    assert!(
        notified.iter().any(|mail| mail
            .subject
            .eq_ignore_ascii_case("Your SuperMiniGames password was changed")),
        "SEC-20: a completed reset must send a change notice, sent: {:?}",
        notified
            .iter()
            .map(|mail| &mail.subject)
            .collect::<Vec<_>>()
    );

    // The old session is gone and the old password no longer works.
    let revoked = https_call(
        server.tls_addr,
        "GET",
        "/api/v1/me",
        &[cookie_header(&token)],
        None,
    )
    .await
    .expect("a /me request");
    assert_eq!(revoked.status, 401, "SEC-20: every session must be revoked");
    assert_eq!(post_login(&server, "alice", PASSWORD).await.status, 401);
    assert_eq!(
        post_login(&server, "alice", NEW_PASSWORD).await.status,
        200,
        "the new password must sign in"
    );

    // Replaying the redeemed token fails.
    let replay = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/password/reset",
        &[],
        &serde_json::json!({ "token": newer, "new_password": NEW_PASSWORD }),
    )
    .await
    .expect("a replayed reset");
    assert_eq!(replay.status, 400);
    assert_eq!(replay.error_code(), "invalid_token");
}

/// T-SEC-13: mail is limited per address and per IP.
// TEST: T-SEC-13
// REQ: SEC-21
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_13_mail_is_rate_limited_per_address_and_per_ip(pool: PgPool) {
    let config = config_from_env();

    // Per address: three requests pass, the fourth is `rate_limited`.
    let per_address = TestServer::start_with_pool(&config, pool.clone()).await;
    for attempt in 0..3 {
        let response = post_forgot(&per_address, "spam@example.test").await;
        assert_eq!(response.status, 202, "attempt {attempt}");
    }
    let blocked = post_forgot(&per_address, "spam@example.test").await;
    assert_eq!(blocked.status, 429, "body: {}", blocked.body_text());
    assert_eq!(blocked.error_code(), "rate_limited");

    // Per IP: ten distinct addresses pass, the eleventh is `rate_limited`.
    let per_ip = TestServer::start_with_pool(&config, pool).await;
    for attempt in 0..10 {
        let response = post_forgot(&per_ip, &format!("user{attempt}@example.test")).await;
        assert_eq!(response.status, 202, "attempt {attempt}");
    }
    let blocked = post_forgot(&per_ip, "eleventh@example.test").await;
    assert_eq!(blocked.status, 429, "body: {}", blocked.body_text());
    assert_eq!(blocked.error_code(), "rate_limited");
}

/// T-SEC-14: registration is generic except for a taken username, and it does
/// the same work whether or not the address is already known.
// TEST: T-SEC-14
// REQ: SEC-19, SEC-23
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_14_registration_is_generic_except_for_a_taken_username(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;

    // SEC-23: the hash is spent before the lookup, so every registration pays
    // exactly one Argon2 job. The pool's counter is the evidence; a wall-clock
    // comparison would be flaky and a response-only assertion would not tell the
    // equal-work half of the requirement apart from the generic-response half.
    let completed = || server.state().hashes.completed();

    let before_new = completed();
    let fresh = post_register(&server, "alice", "alice@example.test", PASSWORD).await;
    assert_eq!(fresh.status, 202, "body: {}", fresh.body_text());
    assert_eq!(
        completed() - before_new,
        1,
        "SEC-23: a free address spends one hash"
    );
    let mail = support::wait_for_mail(&server, 1, Duration::from_secs(2)).await;
    assert_eq!(mail.len(), 1, "a new account gets one confirmation mail");

    // The same address with a different username is still a generic 202, so the
    // endpoint cannot be used to test whether an address is registered.
    let before_pending = completed();
    let repeat = post_register(&server, "bob", "alice@example.test", PASSWORD).await;
    assert_eq!(repeat.status, 202, "body: {}", repeat.body_text());
    assert_eq!(
        completed() - before_pending,
        1,
        "SEC-23: an address awaiting confirmation spends the same one hash"
    );
    assert_eq!(
        repeat.body_text(),
        fresh.body_text(),
        "SEC-19: the two responses must be byte-identical"
    );

    // A free address with a taken username is the one distinguishable outcome.
    let before_taken = completed();
    let taken = post_register(&server, "alice", "bob@example.test", PASSWORD).await;
    assert_eq!(taken.status, 409, "body: {}", taken.body_text());
    assert_eq!(taken.error_code(), "username_taken");
    assert_eq!(
        completed() - before_taken,
        1,
        "SEC-23: the refusal is decided after the hash, so it pays it too"
    );

    // SEC-19: an *active* address gets the "already registered" notice and
    // nothing is created — the answer is still the generic `202`, so the state
    // of the address is not observable from the response.
    // The resend above invalidated the first link (SEC-19: a newer request
    // wins), so the newest mail carries the live token.
    let pending = server.sent_mail();
    let token = token_from(pending.last().expect("a confirmation mail"));
    assert_eq!(post_verify(&server, &token).await.status, 204);
    let before = server.sent_mail().len();
    let before_active = completed();
    let active = post_register(&server, "carol", "alice@example.test", PASSWORD).await;
    assert_eq!(active.status, 202, "body: {}", active.body_text());
    assert_eq!(active.body_text(), fresh.body_text());
    assert_eq!(
        completed() - before_active,
        1,
        "SEC-23: an address that already has an account spends the same one hash"
    );
    let notice = support::wait_for_mail(&server, before + 1, Duration::from_secs(2)).await;
    assert!(
        notice
            .last()
            .is_some_and(|mail| mail.body.to_lowercase().contains("already")),
        "SEC-19: an active address must be told it is already registered"
    );
    assert!(
        server
            .state()
            .store
            .account_by_email("alice@example.test")
            .await
            .expect("read the account")
            .is_some(),
        "SEC-19: the active account still exists"
    );
}

/// T-SEC-15: a pending account verifies once with a 24-hour token and no session.
// TEST: T-SEC-15
// REQ: SEC-19
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_15_verification_is_single_use_and_creates_no_session(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;

    let register = post_register(&server, "alice", "alice@example.test", PASSWORD).await;
    assert_eq!(register.status, 202, "body: {}", register.body_text());
    let token = token_from(&support::wait_for_mail(&server, 1, Duration::from_secs(2)).await[0]);

    let pending = post_login(&server, "alice", PASSWORD).await;
    assert_eq!(pending.status, 403, "body: {}", pending.body_text());
    assert_eq!(pending.error_code(), "email_not_verified");

    let verify = post_verify(&server, &token).await;
    assert_eq!(verify.status, 204, "body: {}", verify.body_text());
    assert!(
        verify.session_token().is_none(),
        "SEC-19: confirming an address must not sign the user in"
    );

    let replay = post_verify(&server, &token).await;
    assert_eq!(replay.status, 400);
    assert_eq!(replay.error_code(), "invalid_token");

    let accepted = post_login(&server, "alice", PASSWORD).await;
    assert_eq!(accepted.status, 200, "body: {}", accepted.body_text());

    // Resend only mails a pending account.
    let before = server.sent_mail().len();
    let resend = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/email/resend",
        &[],
        &serde_json::json!({ "email": "alice@example.test" }),
    )
    .await
    .expect("a resend request");
    assert_eq!(resend.status, 202);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        server.sent_mail().len(),
        before,
        "SEC-19: an already-verified address must not be mailed again"
    );

    // An expired token is rejected, even though it is otherwise well-formed.
    let account = server
        .state()
        .store
        .account_by_email("alice@example.test")
        .await
        .expect("read the account")
        .expect("the account exists");
    let issued = reset::issue_token().expect("mint a token");
    server
        .state()
        .store
        .insert_email_token(&NewEmailToken {
            id: Uuid::new_v4(),
            account_id: account.id,
            kind: EmailTokenKind::Verify.as_str().to_owned(),
            token_hash: issued.token_hash,
            expires_at: Utc::now() - chrono::Duration::seconds(1),
        })
        .await
        .expect("plant an expired token");
    let expired = post_verify(&server, &issued.token).await;
    assert_eq!(expired.status, 400);
    assert_eq!(expired.error_code(), "invalid_token");
}

/// T-SEC-16: changing a password keeps the current session and revokes the rest.
// TEST: T-SEC-16
// REQ: SEC-22
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_16_change_password_keeps_the_current_session_only(pool: PgPool) {
    let config = config_from_env();
    let origin = allowed_origin(&config);
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", "alice@example.test", true).await;

    let first = post_login(&server, "alice", PASSWORD).await;
    let current = first.session_token().expect("a first token").to_owned();
    let second = post_login(&server, "alice", PASSWORD).await;
    let other = second.session_token().expect("a second token").to_owned();

    let wrong = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/password/change",
        &[cookie_header(&current), ("Origin", origin.clone())],
        &serde_json::json!({
            "current_password": "definitely not the password",
            "new_password": NEW_PASSWORD,
        }),
    )
    .await
    .expect("a change with the wrong current password");
    assert_eq!(wrong.status, 401, "body: {}", wrong.body_text());
    assert_eq!(wrong.error_code(), "invalid_credentials");

    let changed = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/password/change",
        &[cookie_header(&current), ("Origin", origin)],
        &serde_json::json!({
            "current_password": PASSWORD,
            "new_password": NEW_PASSWORD,
        }),
    )
    .await
    .expect("a change request");
    assert_eq!(changed.status, 204, "body: {}", changed.body_text());

    let kept = https_call(
        server.tls_addr,
        "GET",
        "/api/v1/me",
        &[cookie_header(&current)],
        None,
    )
    .await
    .expect("a /me request");
    assert_eq!(kept.status, 200, "SEC-22: the caller stays signed in");
    let revoked = https_call(
        server.tls_addr,
        "GET",
        "/api/v1/me",
        &[cookie_header(&other)],
        None,
    )
    .await
    .expect("a /me request");
    assert_eq!(
        revoked.status, 401,
        "SEC-22: every other session is revoked"
    );

    assert_eq!(post_login(&server, "alice", PASSWORD).await.status, 401);
    assert_eq!(post_login(&server, "alice", NEW_PASSWORD).await.status, 200);

    let notice = support::wait_for_mail(&server, 1, Duration::from_secs(2)).await;
    assert!(
        notice.iter().any(|mail| mail.to == "alice@example.test"),
        "SEC-22: a password change must send a notice"
    );
}
