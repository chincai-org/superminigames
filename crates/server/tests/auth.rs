//! Task T3.3: accounts, Argon2id hashing, sessions, login, logout and tickets.
//!
//! REQ: SEC-2, SEC-3, SEC-4, SEC-5, SEC-6, SEC-7, SEC-10, SEC-11, SEC-14,
//! SEC-19, PERF-8
//!
//! The tests split in two. The pure ones exercise the policy, the pool, the
//! throttle and the ticket store directly, so they run with no database at all.
//! The HTTP ones use `#[sqlx::test]`, which gives every test its own migrated
//! database, and drive the real routers over the real TLS listener.

mod support;

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use sqlx::PgPool;
use superminigames_server::auth::AuthError;
use superminigames_server::auth::password::{
    HashPool, MAX_PASSWORD_CHARS, PasswordHasher, PasswordPolicyError, check_password_policy,
    normalize_for_verify, normalize_password, validate_username,
};
use superminigames_server::auth::session::{self, SESSION_COOKIE};
use superminigames_server::auth::throttle::LoginThrottle;
use superminigames_server::auth::ticket::{MAX_LIVE_TICKETS, TICKET_TTL, TicketStore};
use superminigames_server::config::Config;
use superminigames_server::http::auth::lock;
use superminigames_server::limits::LOGIN_BACKOFF;
use superminigames_server::storage::NewAccount;
use tokio::time::Instant;
use uuid::Uuid;

use support::{HttpResponse, TestServer, config_from_env, https_call, https_json};

/// A password that satisfies the SEC-4 policy, so fixtures read as a user would.
const PASSWORD: &str = "correct horse battery staple";
/// The cheap parameters used to plant a hash that predates the configuration.
const STALE_PARAMS: (u32, u32, u32) = (8_192, 1, 1);

// ---------------------------------------------------------------------------
// Pure: the policy, the pool, the throttle and the ticket store
// ---------------------------------------------------------------------------

/// T-SEC-1: every hash of the same password is a different Argon2id PHC string.
// TEST: T-SEC-1
#[test]
fn t_sec_1_same_password_gets_distinct_argon2id_hashes() {
    let hasher = PasswordHasher::new(8, 1, 1, None).expect("cheap parameters for a unit test");
    let normalized = normalize_password(PASSWORD).expect("the fixture password meets the policy");

    let first = hasher.hash(&normalized).expect("hash the first copy");
    let second = hasher.hash(&normalized).expect("hash the second copy");

    assert_ne!(
        first, second,
        "a fresh salt per hash must make the stored strings differ"
    );
    for phc in [&first, &second] {
        assert!(
            phc.starts_with("$argon2id$"),
            "SEC-2 requires Argon2id, got {phc}"
        );
    }
}

/// SEC-2: `needs_rehash` is true exactly when the stored parameters differ.
// REQ: SEC-2
#[test]
fn t3_3_needs_rehash_tracks_the_configured_parameters() {
    let (m_cost, t_cost, p_cost) = STALE_PARAMS;
    let stale_hasher = PasswordHasher::new(m_cost, t_cost, p_cost, None).expect("cheap parameters");
    let current = PasswordHasher::new(19_456, 2, 1, None).expect("the plan's parameters");
    let normalized = normalize_password(PASSWORD).expect("the fixture password meets the policy");
    let stale = stale_hasher
        .hash(&normalized)
        .expect("hash with cheap parameters");

    assert!(
        current.needs_rehash(&stale),
        "a hash below the configured cost must be rehashed"
    );
    assert!(
        !stale_hasher.needs_rehash(&stale),
        "a hash already at the configured cost must be left alone"
    );
    let fresh = current
        .hash(&normalized)
        .expect("hash with current parameters");
    assert!(
        !current.needs_rehash(&fresh),
        "a freshly hashed password must not be rehashed again"
    );
}

/// SEC-2/SEC-4: a corrupt stored hash fails closed and never panics.
// REQ: SEC-2
#[test]
fn t3_3_a_corrupt_stored_hash_never_authenticates() {
    let hasher = PasswordHasher::new(8, 1, 1, None).expect("cheap parameters");
    let normalized = normalize_for_verify(PASSWORD);

    assert!(
        !hasher
            .verify(&normalized, "not-a-phc-string")
            .expect("no panic on corrupt input")
    );
    // SEC-2: an unparseable row is not stale, it is unusable, so it is
    // never queued for a rehash either.
    assert!(!hasher.needs_rehash("not-a-phc-string"));
}

/// SEC-4: the policy counts Unicode scalars before and after NFKC.
// REQ: SEC-4
#[test]
fn t_sec_4_the_password_policy_is_length_only_and_nfkc_stable() {
    assert!(
        normalize_password(&"a".repeat(9)).is_err(),
        "nine characters is below the SEC-4 minimum"
    );
    assert!(
        normalize_password(&"a".repeat(10)).is_ok(),
        "ten is the minimum"
    );
    assert!(
        normalize_password(&"a".repeat(MAX_PASSWORD_CHARS)).is_ok(),
        "the maximum itself is accepted"
    );
    assert!(
        normalize_password(&"a".repeat(MAX_PASSWORD_CHARS + 1)).is_err(),
        "one character past the maximum is refused"
    );
    // No composition rule: ten spaces are as acceptable as a passphrase.
    assert!(normalize_password(&" ".repeat(10)).is_ok());

    // NFKC folds a compatibility character onto its plain letters, so the two
    // spellings of the same password are one key. The fixture is written with an
    // escape so no editor can silently rewrite it into a tautology.
    assert_eq!(normalize_for_verify("\u{fb01}le"), "file");

    for username in ["abc", "a_b-9", &"z".repeat(20)] {
        assert!(validate_username(username).is_ok(), "{username} is valid");
    }
    for username in [
        "ab",
        &"z".repeat(21),
        "with space",
        "na\u{ef}ve",
        "semi;colon",
    ] {
        assert!(
            validate_username(username).is_err(),
            "{username} is invalid"
        );
    }
}

/// SEC-4: the policy names the unmet condition (length or breach) so the HTTP
/// handler can tell the player what to change; there are no composition rules.
// REQ: SEC-4
#[test]
fn t_sec_4_the_policy_names_the_unmet_rule() {
    assert_eq!(
        check_password_policy(&"a".repeat(9)),
        Err(PasswordPolicyError::TooShort)
    );
    assert_eq!(
        check_password_policy(&"a".repeat(MAX_PASSWORD_CHARS + 1)),
        Err(PasswordPolicyError::TooLong)
    );
    assert_eq!(
        check_password_policy("password123"),
        Err(PasswordPolicyError::Breached)
    );
    assert!(check_password_policy("a brand new longer passphrase").is_ok());
    assert_eq!(
        PasswordPolicyError::TooShort.code(),
        superminigames_protocol::ErrorCode::WeakPassword
    );
    assert!(PasswordPolicyError::TooShort.message().contains("10"));
    assert!(PasswordPolicyError::TooLong.message().contains("128"));
    assert!(PasswordPolicyError::Breached.message().contains("breach"));
}

/// SEC-3/PERF-8: the pool hands its permits back, so a small pool keeps serving.
// REQ: SEC-3, PERF-8
#[tokio::test]
async fn t3_3_the_hash_pool_releases_its_permits() {
    let hasher = Arc::new(PasswordHasher::new(8, 1, 1, None).expect("cheap parameters"));
    let pool = HashPool::new(hasher, 1);
    let normalized = normalize_password(PASSWORD).expect("the fixture password meets the policy");

    // Three sequential jobs through a one-slot pool: if any permit leaked, the
    // third call would come back `Busy` instead of hashing.
    for round in 0..3 {
        let phc = pool
            .hash(normalized.clone())
            .await
            .unwrap_or_else(|error| panic!("round {round} must be served: {error}"));
        assert!(phc.starts_with("$argon2id$"));
    }
    let other = pool
        .hash(String::from("another password"))
        .await
        .expect("a fourth job must be served");
    assert!(
        !pool
            .verify(normalized, other)
            .await
            .expect("a fifth job must be served"),
        "a different password must not verify"
    );
    assert_eq!(
        pool.completed(),
        5,
        "every served job is counted, including a verification that failed"
    );
}

/// T-SEC-5: backoff grows exponentially and is keyed per account *and* per IP.
// TEST: T-SEC-5
#[test]
fn t_sec_5_backoff_is_exponential_and_keyed_per_account_and_ip() {
    let mut throttle = LoginThrottle::new(LOGIN_BACKOFF);
    let now = Instant::now();
    let account_a = LoginThrottle::account_key("alice");
    let account_b = LoginThrottle::account_key("bob");
    let ip_a = LoginThrottle::ip_key("203.0.113.7".parse().expect("a literal address"));
    let ip_b = LoginThrottle::ip_key("203.0.113.8".parse().expect("a literal address"));

    assert!(
        throttle
            .retry_after(std::slice::from_ref(&ip_a), now)
            .is_none()
    );
    for _ in 0..LOGIN_BACKOFF.free_attempts {
        throttle.record_failure(&[ip_a.clone(), account_a.clone()], now);
    }
    assert!(
        throttle
            .retry_after(std::slice::from_ref(&ip_a), now)
            .is_none(),
        "the free attempts must not cost anything"
    );

    throttle.record_failure(&[ip_a.clone(), account_a.clone()], now);
    let first = throttle
        .retry_after(std::slice::from_ref(&ip_a), now)
        .expect("one failure past the free attempts must delay");
    throttle.record_failure(&[ip_a.clone(), account_a.clone()], now);
    let second = throttle
        .retry_after(std::slice::from_ref(&ip_a), now)
        .expect("a second failure must still delay");
    assert!(
        second > first,
        "SEC-5 doubles the wait: {second:?} must exceed {first:?}"
    );

    // Another account from the same address is caught by the per-IP key.
    assert!(
        throttle
            .retry_after(std::slice::from_ref(&account_b), now)
            .is_none()
    );
    // Another address and another account are untouched.
    assert!(throttle.retry_after(&[ip_b, account_b], now).is_none());

    // A success clears the account's own penalty, but not the per-IP one: an
    // attacker with one valid account must not be able to reset the spray limit.
    throttle.record_success(&[ip_a.clone(), account_a.clone()]);
    assert!(
        throttle.retry_after(&[account_a], now).is_none(),
        "the account's own backoff must be cleared by a good login"
    );
    assert!(
        throttle.retry_after(&[ip_a], now).is_some(),
        "SEC-5: the per-IP backoff must survive a successful login"
    );
}

/// SEC-7: a ticket works once, and only inside its lifetime.
// REQ: SEC-7
#[test]
fn t3_3_a_ws_ticket_works_exactly_once() {
    let mut store = TicketStore::with_ttl(Duration::from_secs(30));
    let now = Instant::now();
    let account_id = Uuid::new_v4();

    let issued = store.issue(account_id, now).expect("the store is empty");
    assert_eq!(store.live(), 1);
    assert_eq!(
        store.redeem(&issued.token, now),
        Some(account_id),
        "the first redemption must succeed"
    );
    assert_eq!(
        store.redeem(&issued.token, now),
        None,
        "SEC-7: a ticket must not work twice"
    );
    assert_eq!(store.live(), 0, "a redeemed ticket is gone");

    let expired = store.issue(account_id, now).expect("issue another");
    assert_eq!(
        store.redeem(&expired.token, now + TICKET_TTL + Duration::from_secs(1)),
        None
    );
}

/// SEC-17/SEC-7: the ticket store is bounded and reports `Busy` at the cap.
// REQ: SEC-7, SEC-17
#[test]
fn t3_3_the_ticket_store_refuses_past_its_cap() {
    let mut store = TicketStore::new();
    let now = Instant::now();
    let account_id = Uuid::new_v4();

    for _ in 0..MAX_LIVE_TICKETS {
        store
            .issue(account_id, now)
            .expect("the store must accept up to its cap");
    }
    assert_eq!(store.live(), MAX_LIVE_TICKETS);
    assert!(
        matches!(store.issue(account_id, now), Err(AuthError::Busy)),
        "past the cap the store must fail fast rather than grow"
    );

    // Once the outstanding tickets expire, the store accepts again.
    let later = now + TICKET_TTL + Duration::from_secs(1);
    assert!(
        store.issue(account_id, later).is_ok(),
        "expired tickets must be reclaimed"
    );
}

// ---------------------------------------------------------------------------
// HTTP: the real routers over a real database
// ---------------------------------------------------------------------------

/// The `Origin` the server accepts, taken from its own configuration (SEC-6).
fn allowed_origin(config: &Config) -> String {
    config
        .allowed_origins
        .first()
        .cloned()
        .expect("SMG_ALLOWED_ORIGINS must name at least one origin")
}

/// Insert an account whose password the server's own pool hashed (T3.3).
async fn seed_account(server: &TestServer, username: &str, password: &str, verified: bool) -> Uuid {
    let state = server.state();
    let phc = state
        .hashes
        .hash(normalize_password(password).expect("the fixture password meets the policy"))
        .await
        .expect("hash the fixture password");
    let id = Uuid::new_v4();
    state
        .store
        .create_account(&NewAccount {
            id,
            username: username.to_owned(),
            password_hash: phc,
            email: format!("{username}@example.test"),
            email_verified_at: verified.then(Utc::now),
        })
        .await
        .expect("insert the fixture account");
    id
}

/// `POST /api/v1/login` with the JSON body the client sends (PLAN 3.2).
async fn post_login(
    server: &TestServer,
    username: &str,
    password: &str,
    headers: &[(&str, String)],
) -> HttpResponse {
    https_json(
        server.tls_addr,
        "POST",
        "/api/v1/login",
        headers,
        &serde_json::json!({ "username": username, "password": password }),
    )
    .await
    .expect("a login request")
}

/// The `Cookie` header that carries a session, for the cookie-auth paths.
fn cookie_header(token: &str) -> (&'static str, String) {
    ("Cookie", format!("{SESSION_COOKIE}={token}"))
}

/// SEC-6: login sets a host-only, secure, http-only session cookie.
// REQ: SEC-6
#[sqlx::test(migrations = "../../migrations")]
async fn t3_3_login_sets_the_host_only_cookie(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    let id = seed_account(&server, "Alice", PASSWORD, true).await;

    let response = post_login(&server, "alice", PASSWORD, &[]).await;

    assert_eq!(response.status, 200, "body: {}", response.body_text());
    assert_eq!(response.json()["player_id"], id.to_string());
    assert_eq!(
        response.json()["username"],
        "Alice",
        "the stored spelling is returned, not the one the client sent"
    );
    assert_eq!(
        response.header("cache-control"),
        Some("no-store"),
        "PLAN 3.1: an auth response is never cached"
    );
    assert!(
        response.json().get("token").is_none(),
        "a browser must not receive the token in the body"
    );

    let cookie = response
        .cookie(SESSION_COOKIE)
        .expect("login must set the session cookie");
    for attribute in [
        "Path=/",
        "Secure",
        "HttpOnly",
        "SameSite=Strict",
        "Max-Age=2592000",
    ] {
        assert!(
            cookie.contains(attribute),
            "{cookie} must carry {attribute}"
        );
    }

    // The cookie authenticates `GET /me` (SEC-6).
    let token = response
        .session_token()
        .expect("a token inside the cookie")
        .to_owned();
    let me = https_call(
        server.tls_addr,
        "GET",
        "/api/v1/me",
        &[cookie_header(&token)],
        None,
    )
    .await
    .expect("a /me request");
    assert_eq!(me.status, 200);
    // SEC-19: the username keeps its stored spelling, while the email is
    // lowercased on the way in (`create_account`), and `/me` reports the row.
    assert_eq!(me.json()["username"], "Alice");
    assert_eq!(me.json()["email"], "alice@example.test");
}

/// T-SEC-4: an unknown username and a wrong password are the same response.
// TEST: T-SEC-4
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_4_unknown_user_and_wrong_password_are_indistinguishable(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", PASSWORD, true).await;
    let baseline = server.state().hashes.completed();

    let unknown = post_login(&server, "nobody", PASSWORD, &[]).await;
    let unknown_hashes = server.state().hashes.completed();
    let wrong = post_login(&server, "alice", "definitely not the password", &[]).await;
    let wrong_hashes = server.state().hashes.completed();

    assert_eq!(unknown.status, 401);
    assert_eq!(wrong.status, 401);
    assert_eq!(unknown.error_code(), "invalid_credentials");
    assert_eq!(wrong.error_code(), "invalid_credentials");
    assert_eq!(
        unknown.body_text(),
        wrong.body_text(),
        "the two rejections must be byte-identical"
    );
    assert_eq!(
        unknown_hashes,
        baseline + 1,
        "SEC-3: an unknown username must still spend one hash"
    );
    assert_eq!(
        wrong_hashes,
        unknown_hashes + 1,
        "a wrong password must spend one hash too"
    );
}

/// T-SEC-2: a successful login raises an outdated hash to the current cost.
// TEST: T-SEC-2
// REQ: SEC-2
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_2_a_login_rehashes_an_outdated_hash(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    let state = server.state();
    assert!(
        config.pepper_file.is_none(),
        "this fixture hashes without a pepper, so the test configuration must not set one"
    );

    // Plant a hash produced with parameters below the configured cost, exactly
    // as a row written by an older release would look (SEC-2).
    let (m_cost, t_cost, p_cost) = STALE_PARAMS;
    let stale_hasher = PasswordHasher::new(m_cost, t_cost, p_cost, None).expect("stale parameters");
    let stale = stale_hasher
        .hash(&normalize_password(PASSWORD).expect("the fixture password meets the policy"))
        .expect("hash with the stale parameters");
    let id = Uuid::new_v4();
    state
        .store
        .create_account(&NewAccount {
            id,
            username: String::from("alice"),
            password_hash: stale.clone(),
            email: String::from("alice@example.test"),
            email_verified_at: Some(Utc::now()),
        })
        .await
        .expect("insert the fixture account");
    assert!(
        state.hashes.hasher().needs_rehash(&stale),
        "the fixture must start out stale"
    );

    let response = post_login(&server, "alice", PASSWORD, &[]).await;
    assert_eq!(response.status, 200, "body: {}", response.body_text());

    let stored = state
        .store
        .account_by_username("alice")
        .await
        .expect("read the account back")
        .expect("the account must still exist")
        .password_hash;
    assert_ne!(stored, stale, "the login must have rewritten the hash");
    assert!(
        !state.hashes.hasher().needs_rehash(&stored),
        "the stored hash must now match the configured parameters"
    );
}

/// T-SEC-3: a database dump holds no plaintext password and no raw token.
// TEST: T-SEC-3
// REQ: SEC-2, SEC-6
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_3_the_database_stores_no_plaintext_or_raw_tokens(pool: PgPool) {
    let config = config_from_env();
    // Keep the pool, so the assertions can read the raw columns underneath the
    // store's own typed API.
    let server = TestServer::start_with_pool(&config, pool.clone()).await;
    seed_account(&server, "alice", PASSWORD, true).await;

    let login = post_login(&server, "alice", PASSWORD, &[]).await;
    assert_eq!(login.status, 200, "body: {}", login.body_text());
    let token = login.session_token().expect("a session token").to_owned();

    let stored_hash = sqlx::query_scalar!(
        "SELECT password_hash FROM accounts WHERE username = $1::text::citext",
        "alice"
    )
    .fetch_one(&pool)
    .await
    .expect("read the stored password hash");
    assert!(
        !stored_hash.contains(PASSWORD),
        "the password must never be stored in the clear"
    );
    assert!(
        stored_hash.starts_with("$argon2id$"),
        "the stored value must be an Argon2id PHC string, got {stored_hash}"
    );

    let stored_tokens: Vec<Vec<u8>> = sqlx::query_scalar!("SELECT token_hash FROM sessions")
        .fetch_all(&pool)
        .await
        .expect("read the stored session hashes");
    assert_eq!(stored_tokens.len(), 1, "one login means one session");
    let stored_token = &stored_tokens[0];
    assert_eq!(
        stored_token.len(),
        32,
        "a session row keys the session by a 32-byte SHA-256"
    );
    assert_eq!(
        stored_token.as_slice(),
        session::token_hash(&token).as_slice(),
        "SEC-6: the row must key the session by the SHA-256 of the token"
    );
    // SEC-6: the digest above cannot be the token itself — a 32-byte column
    // cannot hold a 43-character base64url token, and the row is a hash, not a
    // disguised copy.
    assert!(
        stored_token.len() < token.len(),
        "a stored hash is shorter than the token it came from"
    );
}

/// T-SEC-5: repeated failures back off with `Retry-After`, then reset.
// TEST: T-SEC-5
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_5_repeated_failures_return_429_with_retry_after(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", PASSWORD, true).await;

    // `LoginBackoff::delay` arms on the failure *after* the free allowance
    // (limits.rs), so the backoff is observable on attempt `free_attempts + 2`.
    for attempt in 0..=LOGIN_BACKOFF.free_attempts {
        let response = post_login(&server, "alice", "wrong password", &[]).await;
        assert_eq!(
            response.status, 401,
            "attempt {attempt} is within the free allowance"
        );
    }

    let throttled = post_login(&server, "alice", "wrong password", &[]).await;
    assert_eq!(throttled.status, 429, "body: {}", throttled.body_text());
    assert_eq!(throttled.error_code(), "rate_limited");
    let retry_after = throttled
        .header("retry-after")
        .expect("SEC-5: a throttled login must say when to retry")
        .parse::<u64>()
        .expect("Retry-After is delay-seconds");
    assert!(
        retry_after >= 1,
        "a retry delay must be at least one second"
    );

    // The throttle is checked before the password is verified, so even the
    // correct password is refused while the backoff stands (SEC-5).
    let blocked = post_login(&server, "alice", PASSWORD, &[]).await;
    assert_eq!(blocked.status, 429);
}

/// SEC-5: guessing invented usernames is throttled by the per-IP key alone, and
/// those guesses must not grow the throttle map.
// REQ: SEC-5
#[sqlx::test(migrations = "../../migrations")]
async fn t3_3_guesswork_is_throttled_by_ip_and_does_not_grow_the_map(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    assert_eq!(
        lock(&server.state().logins).tracked(),
        0,
        "a fresh server tracks nothing"
    );

    // `LoginBackoff::delay` arms on the failure after the free allowance, so the
    // backoff shows on the attempt after that.
    let mut attempts = 0;
    while lock(&server.state().logins)
        .retry_after(
            &[LoginThrottle::ip_key([127, 0, 0, 1].into())],
            Instant::now(),
        )
        .is_none()
    {
        attempts += 1;
        assert!(
            attempts <= LOGIN_BACKOFF.free_attempts + 1,
            "an unknown username must be throttled by the per-IP key"
        );
        let response = post_login(&server, &format!("nobody{attempts}"), PASSWORD, &[]).await;
        assert_eq!(response.status, 401, "body: {}", response.body_text());
    }
    assert_eq!(attempts, LOGIN_BACKOFF.free_attempts + 1);

    let throttled = post_login(&server, "nobody-again", PASSWORD, &[]).await;
    assert_eq!(throttled.status, 429, "body: {}", throttled.body_text());
    assert_eq!(throttled.error_code(), "rate_limited");

    // Every name was invented, so the only key the throttle may hold is the
    // address's. A per-account key here would let an attacker grow the map.
    assert_eq!(
        lock(&server.state().logins).tracked(),
        1,
        "only the per-IP key may exist after guessing unknown usernames"
    );
}

/// SEC-6: `logout` revokes exactly the session that made the request.
// REQ: SEC-6
#[sqlx::test(migrations = "../../migrations")]
async fn t3_3_logout_revokes_the_current_session(pool: PgPool) {
    let config = config_from_env();
    let origin = allowed_origin(&config);
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", PASSWORD, true).await;

    let first = post_login(&server, "alice", PASSWORD, &[]).await;
    let second = post_login(&server, "alice", PASSWORD, &[]).await;
    let first_token = first.session_token().expect("a first token").to_owned();
    let second_token = second.session_token().expect("a second token").to_owned();
    assert_ne!(first_token, second_token, "SEC-6: login rotates the token");

    let runaway = https_call(
        server.tls_addr,
        "POST",
        "/api/v1/logout",
        &[cookie_header(&first_token)],
        None,
    )
    .await
    .expect("a logout without an Origin");
    assert_eq!(
        runaway.status, 401,
        "SEC-6: a cookie-authenticated change needs an allowed Origin"
    );

    let logout = https_call(
        server.tls_addr,
        "POST",
        "/api/v1/logout",
        &[cookie_header(&first_token), ("Origin", origin.clone())],
        None,
    )
    .await
    .expect("a logout request");
    assert_eq!(logout.status, 204);
    let cleared = logout
        .cookie(SESSION_COOKIE)
        .expect("logout clears the cookie");
    assert!(
        cleared.contains("Max-Age=0"),
        "{cleared} must expire the cookie"
    );

    let revoked = https_call(
        server.tls_addr,
        "GET",
        "/api/v1/me",
        &[cookie_header(&first_token)],
        None,
    )
    .await
    .expect("a /me request");
    assert_eq!(revoked.status, 401, "the revoked session must be gone");

    let surviving = https_call(
        server.tls_addr,
        "GET",
        "/api/v1/me",
        &[cookie_header(&second_token)],
        None,
    )
    .await
    .expect("a /me request");
    assert_eq!(
        surviving.status, 200,
        "logging out one session must not touch the others"
    );
}

/// SEC-6: `logout-all` revokes every session of the account.
// REQ: SEC-6
#[sqlx::test(migrations = "../../migrations")]
async fn t3_3_logout_all_revokes_every_session(pool: PgPool) {
    let config = config_from_env();
    let origin = allowed_origin(&config);
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", PASSWORD, true).await;

    let first_token = post_login(&server, "alice", PASSWORD, &[])
        .await
        .session_token()
        .expect("a first token")
        .to_owned();
    let second_token = post_login(&server, "alice", PASSWORD, &[])
        .await
        .session_token()
        .expect("a second token")
        .to_owned();

    let all = https_call(
        server.tls_addr,
        "POST",
        "/api/v1/logout-all",
        &[cookie_header(&first_token), ("Origin", origin)],
        None,
    )
    .await
    .expect("a logout-all request");
    assert_eq!(all.status, 204);

    for token in [&first_token, &second_token] {
        let me = https_call(
            server.tls_addr,
            "GET",
            "/api/v1/me",
            &[cookie_header(token)],
            None,
        )
        .await
        .expect("a /me request");
        assert_eq!(me.status, 401, "every session must be revoked");
    }
}

/// T-SEC-17: `X-SMG-Client: native` gets a bearer token that authenticates.
// TEST: T-SEC-17
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_17_native_login_returns_a_working_bearer_token(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", PASSWORD, true).await;

    let native = post_login(
        &server,
        "alice",
        PASSWORD,
        &[("X-SMG-Client", String::from("native"))],
    )
    .await;
    assert_eq!(native.status, 200);
    let token = native.json()["token"]
        .as_str()
        .expect("a native client reads the token from the body")
        .to_owned();
    assert!(token.len() >= 40, "the token must be a full 32-byte value");
    assert!(
        native.cookie(SESSION_COOKIE).is_some(),
        "the cookie is set for every client, native included"
    );

    let me = https_call(
        server.tls_addr,
        "GET",
        "/api/v1/me",
        &[("Authorization", format!("{BEARER} {token}"))],
        None,
    )
    .await
    .expect("a /me request");
    assert_eq!(me.status, 200, "the bearer token must authenticate");
    assert_eq!(me.json()["username"], "alice");

    // A bearer token is not attached automatically, so it needs no Origin.
    let logout = https_call(
        server.tls_addr,
        "POST",
        "/api/v1/logout",
        &[("Authorization", format!("{BEARER} {token}"))],
        None,
    )
    .await
    .expect("a logout request");
    assert_eq!(logout.status, 204);
}

/// T-SEC-15 (login half): a pending account cannot sign in.
// TEST: T-SEC-15
// REQ: SEC-19
#[sqlx::test(migrations = "../../migrations")]
async fn t_sec_15_a_pending_account_cannot_log_in(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "pending", PASSWORD, false).await;
    let ready = seed_account(&server, "ready", PASSWORD, true).await;

    let refused = post_login(&server, "pending", PASSWORD, &[]).await;
    assert_eq!(refused.status, 403, "body: {}", refused.body_text());
    assert_eq!(refused.error_code(), "email_not_verified");

    // T-SEC-15: a pending account with a *wrong* password is an ordinary
    // credential failure, so the pending state is only revealed to somebody who
    // already knows the password (SEC-19, SEC-14).
    let wrong = post_login(&server, "pending", "wrong password", &[]).await;
    assert_eq!(wrong.status, 401, "body: {}", wrong.body_text());
    assert_eq!(wrong.error_code(), "invalid_credentials");

    let accepted = post_login(&server, "ready", PASSWORD, &[]).await;
    assert_eq!(accepted.status, 200, "body: {}", accepted.body_text());
    assert_eq!(accepted.json()["player_id"], ready.to_string());
}

/// SEC-10: an oversized body and an unknown field are both rejected cleanly.
// REQ: SEC-10
#[sqlx::test(migrations = "../../migrations")]
async fn t3_3_the_login_body_is_bounded_and_strict(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", PASSWORD, true).await;

    let unknown_field = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/login",
        &[],
        &serde_json::json!({
            "username": "alice",
            "password": PASSWORD,
            "admin": true,
        }),
    )
    .await
    .expect("a login with an extra field");
    assert_eq!(unknown_field.status, 400);
    assert_eq!(unknown_field.error_code(), "malformed_message");

    // A body just under the cap still parses: the cap is the only difference.
    let acceptable = post_login(&server, "alice", &"a".repeat(1_000), &[]).await;
    assert_eq!(
        acceptable.status, 401,
        "a long but legal password must reach the verifier"
    );

    let oversized = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/login",
        &[],
        &serde_json::json!({
            "username": "alice",
            "password": "a".repeat(20_000),
        }),
    )
    .await
    .expect("a login with an oversized body");
    assert_eq!(
        oversized.status, 400,
        "SEC-10: a body past the cap must be refused before it is parsed"
    );
    assert_eq!(oversized.error_code(), "malformed_message");
}

/// SEC-14: no response echoes a password or an internal detail back.
// REQ: SEC-14
#[sqlx::test(migrations = "../../migrations")]
async fn t3_3_no_response_echoes_a_secret_or_an_internal_detail(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", PASSWORD, true).await;

    let wrong = post_login(&server, "alice", "wrong password", &[]).await;
    assert_eq!(wrong.status, 401);
    let body = wrong.body_text();
    for leak in ["wrong password", "argon2", "accounts", "sessions", "sqlx"] {
        assert!(!body.contains(leak), "{body} must not name {leak}");
    }

    let accepted = post_login(&server, "alice", PASSWORD, &[]).await;
    assert_eq!(accepted.status, 200);
    assert!(
        !accepted.body_text().contains(PASSWORD),
        "the response must never echo the password"
    );
}

/// SEC-7: `POST /api/v1/ws-ticket` mints a short-lived single-use ticket.
// REQ: SEC-7
#[sqlx::test(migrations = "../../migrations")]
async fn t3_3_ws_ticket_is_issued_for_a_live_session(pool: PgPool) {
    let config = config_from_env();
    let origin = allowed_origin(&config);
    let server = TestServer::start_with_pool(&config, pool).await;
    seed_account(&server, "alice", PASSWORD, true).await;

    let token = post_login(&server, "alice", PASSWORD, &[])
        .await
        .session_token()
        .expect("a session token")
        .to_owned();

    let anonymous = https_call(server.tls_addr, "POST", "/api/v1/ws-ticket", &[], None)
        .await
        .expect("a ws-ticket request without a credential");
    assert_eq!(anonymous.status, 401, "SEC-7: a ticket needs a session");

    let issued = https_call(
        server.tls_addr,
        "POST",
        "/api/v1/ws-ticket",
        &[cookie_header(&token), ("Origin", origin)],
        None,
    )
    .await
    .expect("a ws-ticket request");
    assert_eq!(issued.status, 200, "body: {}", issued.body_text());
    assert_eq!(issued.header("cache-control"), Some("no-store"));
    let ticket = issued.json()["ticket"]
        .as_str()
        .expect("a ticket string")
        .to_owned();
    assert_eq!(issued.json()["expires_in_secs"], TICKET_TTL.as_secs());

    let second = https_call(
        server.tls_addr,
        "POST",
        "/api/v1/ws-ticket",
        &[cookie_header(&token), ("Origin", allowed_origin(&config))],
        None,
    )
    .await
    .expect("a second ws-ticket request");
    assert_ne!(
        second.json()["ticket"].as_str(),
        Some(ticket.as_str()),
        "every ticket must be freshly random"
    );
}

/// PLAN 3.2: the auth routes answer 405/404 rather than silently succeeding.
// REQ: PLAN 3.2
#[sqlx::test(migrations = "../../migrations")]
async fn t3_3_unknown_methods_and_paths_are_refused(pool: PgPool) {
    let config = config_from_env();
    let server = TestServer::start_with_pool(&config, pool).await;

    let response = https_call(server.tls_addr, "GET", "/api/v1/login", &[], None)
        .await
        .expect("a GET on the login route");
    assert_eq!(response.status, 405, "the route is POST only");

    let missing = https_call(server.tls_addr, "POST", "/api/v1/nope", &[], None)
        .await
        .expect("a request to an unknown route");
    assert_eq!(missing.status, 404);
}

/// The bearer scheme, spelled once for the tests (SEC-6).
const BEARER: &str = "Bearer";
