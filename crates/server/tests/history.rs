//! Task T6.2 (history API) and T6.4 (deletion anonymizes history).
//!
//! The endpoints are session-only reads over the tables T6.1 writes, so these
//! tests store real matches with the real store and then drive the real TLS
//! router. Nothing is mocked: a failure here is a failure of the query, the
//! cursor or the DTO.
//!
//! REQ: SEC-14, SEC-17, SEC-18, SRV-10, STO-2, STO-8

mod support;

use std::collections::HashSet;

use chrono::{DateTime, TimeZone, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use superminigames_core::config::{GameFilterMode, MatchConfig};
use superminigames_core::ids::{GameId, LobbyId, MatchId, PlayerId};
use superminigames_core::outcome::DisqualificationReason;
use superminigames_engine::report::{
    MatchReport, RankEntry, RoundRecord, RoundStatus, SkipReason, Standing,
};
use superminigames_server::auth::password::normalize_password;
use superminigames_server::auth::session::SESSION_COOKIE;
use superminigames_server::config::Config;
use superminigames_server::storage::queue::FinishedMatch;
use superminigames_server::storage::{NewAccount, PgStore};

use support::{HttpResponse, TestServer, config_from_env, https_call, https_json};

/// A password that satisfies the SEC-4 policy.
const PASSWORD: &str = "correct horse battery staple";

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// One account with a real Argon2id hash, inserted through the store.
async fn seed_account(server: &TestServer, username: &str) -> Uuid {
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
            email: format!("{username}@example.test"),
            email_verified_at: Some(Utc::now()),
        })
        .await
        .expect("insert the fixture account");
    id
}

/// The `Origin` the server accepts, taken from its own configuration (SEC-6).
fn allowed_origin(config: &Config) -> String {
    config
        .allowed_origins
        .first()
        .cloned()
        .expect("SMG_ALLOWED_ORIGINS must name at least one origin")
}

/// Sign `username` in and return the `Cookie` header that carries the session.
async fn sign_in(server: &TestServer, username: &str) -> (&'static str, String) {
    let response = https_json(
        server.tls_addr,
        "POST",
        "/api/v1/login",
        &[],
        &serde_json::json!({ "username": username, "password": PASSWORD }),
    )
    .await
    .expect("a login request");
    assert_eq!(response.status, 200, "body: {}", response.body_text());
    let token = response
        .header("set-cookie")
        .and_then(|value| value.split(';').next())
        .and_then(|pair| pair.split_once('='))
        .map(|(_, token)| token.to_owned())
        .expect("login sets the session cookie");
    ("Cookie", format!("{SESSION_COOKIE}={token}"))
}

/// A three-round match between `me` and `opponent`, ending at `ended_at`.
///
/// It carries one scored round, one forfeit round and one skipped round with a
/// disqualification and a removal, so a detail response has every shape the
/// engine can produce (STO-2).
fn finished_match(
    me: PlayerId,
    opponent: PlayerId,
    ended_at: DateTime<Utc>,
    rounds: u32,
) -> FinishedMatch {
    let started_at = ended_at - chrono::Duration::minutes(30);
    let report = MatchReport {
        match_id: MatchId(Uuid::new_v4()),
        lobby_id: LobbyId(Uuid::new_v4()),
        config: MatchConfig {
            rounds,
            round_time_limit_secs: 60,
            seed: 0x5eed_1234_5678_9abc,
            max_absent_round_starts: 2,
            filter: GameFilterMode::AllowList(vec![GameId("fake".to_owned())]),
        },
        rounds: vec![
            RoundRecord {
                round_index: 0,
                game: Some(GameId("fake".to_owned())),
                participants: vec![me, opponent],
                attempts: 1,
                status: RoundStatus::Scored,
                placements: vec![(me, 1, 12), (opponent, 2, 0)],
                round_disqualified: Vec::new(),
                forfeited: Vec::new(),
                removed_this_round: Vec::new(),
                replay: None,
            },
            RoundRecord {
                round_index: 1,
                game: None,
                participants: vec![me, opponent],
                attempts: 0,
                status: RoundStatus::Forfeit,
                placements: vec![(me, 1, 12), (opponent, 2, 0)],
                round_disqualified: Vec::new(),
                forfeited: vec![opponent],
                removed_this_round: Vec::new(),
                replay: None,
            },
            RoundRecord {
                round_index: 2,
                game: Some(GameId("fake".to_owned())),
                participants: vec![me],
                attempts: 2,
                status: RoundStatus::Skipped(SkipReason::NoResults),
                placements: Vec::new(),
                round_disqualified: vec![(me, DisqualificationReason::TimerExpired)],
                forfeited: Vec::new(),
                removed_this_round: vec![opponent],
                replay: None,
            },
        ],
        final_ranking: vec![
            RankEntry {
                player: me,
                rank: 1,
                total_points: 24,
                standing: Standing::InMatch,
            },
            RankEntry {
                player: opponent,
                rank: 2,
                total_points: 0,
                standing: Standing::Removed,
            },
        ],
        ended_early: false,
    };
    FinishedMatch {
        report,
        started_at,
        ended_at,
    }
}

/// `GET /api/v1/me/matches` for a signed-in caller.
async fn list(server: &TestServer, auth: &(&'static str, String), query: &str) -> HttpResponse {
    https_call(
        server.tls_addr,
        "GET",
        &format!("/api/v1/me/matches{query}"),
        std::slice::from_ref(auth),
        None,
    )
    .await
    .expect("a history request")
}

/// `GET /api/v1/matches/{match_id}` for a signed-in caller.
async fn detail(server: &TestServer, auth: &(&'static str, String), id: Uuid) -> HttpResponse {
    https_call(
        server.tls_addr,
        "GET",
        &format!("/api/v1/matches/{id}"),
        std::slice::from_ref(auth),
        None,
    )
    .await
    .expect("a match detail request")
}

// ---------------------------------------------------------------------------
// T6.2: the list endpoint
// ---------------------------------------------------------------------------

/// PLAN 3.2: the caller's own matches, newest first, with the opponent named
/// and nothing else from the other account.
// REQ: SEC-14, STO-2
#[sqlx::test(migrations = "../../migrations")]
async fn t6_2_the_list_returns_only_the_callers_own_matches(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;
    let alice = seed_account(&server, "Alice").await;
    let bob = seed_account(&server, "Bob").await;
    let carol = seed_account(&server, "Carol").await;

    let store = server.state().store.clone();
    let newest = Utc::now() - chrono::Duration::minutes(1);
    let older = newest - chrono::Duration::hours(1);
    let mine_newest = finished_match(PlayerId(alice), PlayerId(bob), newest, 3);
    let mine_older = finished_match(PlayerId(alice), PlayerId(carol), older, 2);
    // A match Alice did not play cannot appear in her list.
    let theirs = finished_match(PlayerId(bob), PlayerId(carol), newest, 5);
    for match_ in [&mine_newest, &mine_older, &theirs] {
        store
            .store_match(match_)
            .await
            .expect("the match is stored");
    }

    let auth = sign_in(&server, "Alice").await;
    let response = list(&server, &auth, "").await;

    assert_eq!(response.status, 200, "body: {}", response.body_text());
    assert_eq!(
        response.header("cache-control"),
        Some("no-store"),
        "PLAN 3.1: a per-account response is never cached"
    );
    let body = response.json();
    let matches = body["matches"].as_array().expect("a matches array");
    assert_eq!(matches.len(), 2, "body: {body}");
    assert_eq!(
        matches[0]["match_id"],
        mine_newest.report.match_id.0.to_string(),
        "newest first"
    );
    assert_eq!(
        matches[1]["match_id"],
        mine_older.report.match_id.0.to_string()
    );
    assert_eq!(matches[0]["rounds"], 3);
    assert_eq!(matches[0]["ended_early"], false);
    assert_eq!(matches[0]["my_rank"], 1);
    assert_eq!(matches[0]["my_total_points"], 24);
    assert_eq!(
        matches[0]["opponent"]["username"], "Bob",
        "the opponent is named, because the client cannot look it up"
    );
    assert_eq!(matches[0]["opponent"]["player_id"], bob.to_string());
    // STO-2 allows storing the seed; SEC-18 keeps it out of the wire.
    assert!(
        !response.body_text().contains("5eed"),
        "the match seed is never sent: {}",
        response.body_text()
    );
}

/// PLAN 3.2/3.3: the cursor pages without repeating or skipping a row, and a
/// malformed cursor is a 400 in the single PLAN 3.1 error shape.
// REQ: SEC-17
#[sqlx::test(migrations = "../../migrations")]
async fn t6_2_the_cursor_pages_the_list_once(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;
    let alice = seed_account(&server, "Alice").await;
    let bob = seed_account(&server, "Bob").await;

    let store = server.state().store.clone();
    let base = Utc::now() - chrono::Duration::hours(2);
    let mut stored = Vec::new();
    for index in 0..5 {
        let match_ = finished_match(
            PlayerId(alice),
            PlayerId(bob),
            base + chrono::Duration::minutes(index),
            2,
        );
        store
            .store_match(&match_)
            .await
            .expect("the match is stored");
        stored.push(match_.report.match_id.0.to_string());
    }
    stored.reverse(); // newest first

    let auth = sign_in(&server, "Alice").await;
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..3 {
        let query = match &cursor {
            Some(cursor) => format!("?limit=2&cursor={cursor}"),
            None => "?limit=2".to_owned(),
        };
        let response = list(&server, &auth, &query).await;
        assert_eq!(response.status, 200, "body: {}", response.body_text());
        let body = response.json();
        for item in body["matches"].as_array().expect("a matches array") {
            seen.push(item["match_id"].as_str().expect("a uuid").to_owned());
        }
        cursor = body["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }

    assert_eq!(cursor, None, "the last page reports no further cursor");
    assert_eq!(seen, stored, "every match exactly once, newest first");
    assert_eq!(
        seen.iter().collect::<HashSet<_>>().len(),
        seen.len(),
        "no page repeats a match"
    );

    let broken = list(&server, &auth, "?cursor=not-a-cursor").await;
    assert_eq!(broken.status, 400, "body: {}", broken.body_text());
    assert_eq!(
        broken.json()["error"]["code"],
        "malformed_message",
        "PLAN 3.1: one JSON error shape, not axum's rejection body"
    );
}

/// SEC-17: the page size is bounded, and the bound is enforced by us rather
/// than by a silent clamp.
// REQ: SEC-17
#[sqlx::test(migrations = "../../migrations")]
async fn t6_2_the_limit_is_validated(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;
    seed_account(&server, "Alice").await;
    let auth = sign_in(&server, "Alice").await;

    for query in ["?limit=0", "?limit=101", "?limit=many"] {
        let response = list(&server, &auth, query).await;
        assert_eq!(
            response.status,
            400,
            "{query} must be rejected: {}",
            response.body_text()
        );
        assert_eq!(response.json()["error"]["code"], "malformed_message");
    }

    let accepted = list(&server, &auth, "?limit=100").await;
    assert_eq!(accepted.status, 200, "body: {}", accepted.body_text());
}

/// PLAN 3.2: a caller with no history gets an empty page, not an error.
#[sqlx::test(migrations = "../../migrations")]
async fn t6_2_an_account_with_no_matches_lists_nothing(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;
    seed_account(&server, "Alice").await;
    let auth = sign_in(&server, "Alice").await;

    let response = list(&server, &auth, "").await;

    assert_eq!(response.status, 200, "body: {}", response.body_text());
    assert_eq!(response.json()["matches"], serde_json::json!([]));
    assert_eq!(response.json()["next_cursor"], serde_json::Value::Null);
}

/// The history routes are session-only: no cookie, no answer.
// REQ: SEC-6
#[sqlx::test(migrations = "../../migrations")]
async fn t6_2_history_requires_a_session(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;
    let alice = seed_account(&server, "Alice").await;
    let bob = seed_account(&server, "Bob").await;
    let match_ = finished_match(PlayerId(alice), PlayerId(bob), Utc::now(), 2);
    server
        .state()
        .store
        .store_match(&match_)
        .await
        .expect("the match is stored");

    let list_response = https_call(server.tls_addr, "GET", "/api/v1/me/matches", &[], None)
        .await
        .expect("a history request");
    assert_eq!(list_response.status, 401);

    let detail_response = detail(
        &server,
        &("Cookie", format!("{SESSION_COOKIE}=nonsense")),
        match_.report.match_id.0,
    )
    .await;
    assert_eq!(detail_response.status, 401);
}

// ---------------------------------------------------------------------------
// T6.2: the detail endpoint
// ---------------------------------------------------------------------------

/// PLAN 3.2: a participant sees the config, the ranking and every round, and
/// the replay data is never part of the answer.
// REQ: STO-2, STO-3, SEC-18
#[sqlx::test(migrations = "../../migrations")]
async fn t6_2_a_participant_reads_the_full_match(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;
    let alice = seed_account(&server, "Alice").await;
    let bob = seed_account(&server, "Bob").await;
    let match_ = finished_match(PlayerId(alice), PlayerId(bob), Utc::now(), 3);
    server
        .state()
        .store
        .store_match(&match_)
        .await
        .expect("the match is stored");

    let auth = sign_in(&server, "Alice").await;
    let response = detail(&server, &auth, match_.report.match_id.0).await;

    assert_eq!(response.status, 200, "body: {}", response.body_text());
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body = response.json();
    assert_eq!(body["match_id"], match_.report.match_id.0.to_string());
    assert_eq!(body["lobby_id"], match_.report.lobby_id.0.to_string());
    assert_eq!(body["config"]["rounds"], 3);
    assert_eq!(body["config"]["round_time_limit_secs"], 60);
    assert_eq!(body["config"]["max_absent_round_starts"], 2);
    assert_eq!(body["config"]["filter"]["mode"], "allow");
    assert_eq!(body["config"]["filter"]["games"][0], "fake");
    assert!(
        body["config"].get("seed").is_none(),
        "SEC-18: the seed is never sent, not even in the config"
    );

    let ranking = body["final_ranking"].as_array().expect("a ranking");
    assert_eq!(ranking.len(), 2);
    assert_eq!(ranking[0]["player_id"], alice.to_string());
    assert_eq!(ranking[0]["rank"], 1);
    assert_eq!(ranking[0]["total_points"], 24);
    assert_eq!(ranking[1]["removed"], true);

    let rounds = body["rounds"].as_array().expect("rounds");
    assert_eq!(rounds.len(), 3);
    assert_eq!(rounds[0]["status"], "scored");
    assert_eq!(rounds[0]["game"], "fake");
    assert_eq!(rounds[1]["status"], "forfeit");
    assert_eq!(rounds[1]["game"], serde_json::Value::Null);
    assert_eq!(rounds[2]["status"], "skipped");
    assert_eq!(rounds[2]["skip_reason"], "no_results");
    assert_eq!(rounds[2]["attempts"], 2);

    // STO-2: every per-round field survives, including a skipped round's own
    // disqualification and removal.
    let scored = rounds[0]["results"].as_array().expect("results");
    assert_eq!(scored[0]["place"], 1);
    assert_eq!(scored[0]["points"], 12);
    assert_eq!(scored[1]["place"], 2);
    assert_eq!(rounds[1]["results"][1]["forfeited"], true);
    // RND-14: a forfeit names the absent player in `forfeited`, not in
    // `round_disqualified`, so there is nothing to keep here.
    assert_eq!(
        rounds[1]["results"][1]["disqualification"],
        serde_json::Value::Null,
        "a forfeit round disqualifies nobody"
    );
    assert_eq!(
        rounds[2]["results"][0]["disqualification"], "timer_expired",
        "a skipped round keeps its disqualification"
    );
    assert_eq!(rounds[2]["results"][1]["removed_this_round"], true);
    assert_eq!(
        rounds[2]["results"][0]["place"],
        serde_json::Value::Null,
        "a skipped round has no placements"
    );
    assert!(
        !response.body_text().contains("replay"),
        "PLAN 3.2: the detail never carries replay data"
    );
}

/// PLAN 3.2: only a participant may read a match, and an unknown id is answered
/// the same way as a foreign one, so ids cannot be probed.
// REQ: PRO-8
#[sqlx::test(migrations = "../../migrations")]
async fn t6_2_a_non_participant_cannot_read_a_match(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;
    let alice = seed_account(&server, "Alice").await;
    let bob = seed_account(&server, "Bob").await;
    let _carol = seed_account(&server, "Carol").await;
    let match_ = finished_match(PlayerId(alice), PlayerId(bob), Utc::now(), 2);
    server
        .state()
        .store
        .store_match(&match_)
        .await
        .expect("the match is stored");

    let auth = sign_in(&server, "Carol").await;
    let foreign = detail(&server, &auth, match_.report.match_id.0).await;
    let unknown = detail(&server, &auth, Uuid::new_v4()).await;

    assert_eq!(foreign.status, 409, "body: {}", foreign.body_text());
    assert_eq!(foreign.json()["error"]["code"], "not_participant");
    assert_eq!(
        unknown.status, foreign.status,
        "an unknown id must not be distinguishable from a foreign one"
    );
    assert_eq!(
        unknown.body_text(),
        foreign.body_text(),
        "the two answers must be byte-identical"
    );

    let malformed = detail(&server, &auth, Uuid::nil()).await;
    assert_eq!(
        malformed.status,
        409,
        "a nil uuid is a real id that no match has: {}",
        malformed.body_text()
    );

    let not_a_uuid = https_call(
        server.tls_addr,
        "GET",
        "/api/v1/matches/not-a-uuid",
        std::slice::from_ref(&auth),
        None,
    )
    .await
    .expect("a detail request");
    assert_eq!(not_a_uuid.status, 400, "body: {}", not_a_uuid.body_text());
    assert_eq!(not_a_uuid.json()["error"]["code"], "malformed_message");
}

// ---------------------------------------------------------------------------
// T6.4: deleting an account anonymizes its history
// ---------------------------------------------------------------------------

/// The `DELETE /api/v1/me` body a client sends.
async fn delete_account(
    server: &TestServer,
    auth: &(&'static str, String),
    password: &str,
) -> HttpResponse {
    // SEC-7: a cookie-authenticated state change carries an allowed `Origin`.
    let config = config_from_env();
    let headers = [auth.clone(), ("Origin", allowed_origin(&config))];
    https_json(
        server.tls_addr,
        "DELETE",
        "/api/v1/me",
        &headers,
        &serde_json::json!({ "password": password }),
    )
    .await
    .expect("a delete request")
}

/// SEC-14, PLAN 2.4: the account, its sessions and its tokens go; the matches
/// stay, with the deleted player as an unnamed seat.
// REQ: SEC-14
#[sqlx::test(migrations = "../../migrations")]
async fn t6_4_deleting_an_account_anonymizes_its_history(pool: PgPool) {
    // REQ: SEC-14
    let server = TestServer::start_with_pool(&config_from_env(), pool.clone()).await;
    let alice = seed_account(&server, "Alice").await;
    let bob = seed_account(&server, "Bob").await;
    let match_ = finished_match(PlayerId(alice), PlayerId(bob), Utc::now(), 2);
    server
        .state()
        .store
        .store_match(&match_)
        .await
        .expect("the match is stored");

    let alice_auth = sign_in(&server, "Alice").await;
    let bob_auth = sign_in(&server, "Bob").await;

    // A wrong password does not delete anything.
    let refused = delete_account(&server, &alice_auth, "not the password").await;
    assert_eq!(refused.status, 401, "body: {}", refused.body_text());
    assert_eq!(refused.json()["error"]["code"], "invalid_credentials");
    let still_there = sqlx::query!(
        "SELECT count(*) AS \"count!\" FROM accounts WHERE id = $1",
        alice
    )
    .fetch_one(&pool)
    .await
    .expect("the count");
    assert_eq!(still_there.count, 1, "a failed delete changes nothing");

    let deleted = delete_account(&server, &alice_auth, PASSWORD).await;
    assert_eq!(deleted.status, 204, "body: {}", deleted.body_text());
    assert!(
        deleted
            .header("set-cookie")
            .is_some_and(|value| value.contains("Max-Age=0")),
        "the dead session cookie is cleared"
    );

    let accounts = sqlx::query!(
        "SELECT count(*) AS \"count!\" FROM accounts WHERE id = $1",
        alice
    )
    .fetch_one(&pool)
    .await
    .expect("the count");
    assert_eq!(accounts.count, 0, "SEC-14: the account row is deleted");
    let sessions = sqlx::query!(
        "SELECT count(*) AS \"count!\" FROM sessions WHERE account_id = $1",
        alice
    )
    .fetch_one(&pool)
    .await
    .expect("the count");
    assert_eq!(sessions.count, 0, "SEC-14: its sessions go with it");

    // The match survived and the deleted player is an unnamed seat (PLAN 2.4).
    let seats = sqlx::query!(
        r#"SELECT player_id FROM match_players WHERE match_id = $1 ORDER BY seat"#,
        match_.report.match_id.0
    )
    .fetch_all(&pool)
    .await
    .expect("the seats");
    assert_eq!(seats.len(), 2);
    assert_eq!(seats[0].player_id, None, "the deleted player is anonymized");
    assert_eq!(seats[1].player_id, Some(bob), "the opponent is untouched");

    // Bob still reads the match, and his own list no longer names an account.
    let detail_response = detail(&server, &bob_auth, match_.report.match_id.0).await;
    assert_eq!(
        detail_response.status,
        200,
        "the opponent keeps the match: {}",
        detail_response.body_text()
    );
    assert_eq!(
        detail_response.json()["final_ranking"][0]["player_id"],
        serde_json::Value::Null,
        "the deleted seat has no player id"
    );
    let list_response = list(&server, &bob_auth, "").await;
    assert_eq!(list_response.status, 200);
    assert_eq!(
        list_response.json()["matches"][0]["opponent"],
        serde_json::Value::Null,
        "an anonymized opponent is reported as absent, not as a name"
    );
}

/// PLAN 2.4: the daily job removes what SEC-14 says must not be kept, and only
/// that.
// REQ: SEC-14, STO-7
#[sqlx::test(migrations = "../../migrations")]
async fn t6_4_the_retention_job_purges_only_expired_rows(pool: PgPool) {
    // REQ: SEC-14, STO-7
    let store = PgStore::new(pool.clone());
    let account = Uuid::new_v4();
    store
        .create_account(&NewAccount {
            id: account,
            username: "Alice".to_owned(),
            password_hash: "not checked here".to_owned(),
            email: "alice@example.test".to_owned(),
            email_verified_at: Some(Utc::now()),
        })
        .await
        .expect("insert the account");
    let pending = Uuid::new_v4();
    store
        .create_account(&NewAccount {
            id: pending,
            username: "Bob".to_owned(),
            password_hash: "not checked here".to_owned(),
            email: "bob@example.test".to_owned(),
            email_verified_at: None,
        })
        .await
        .expect("insert the pending account");
    // A pending account is only purged once it is older than 24 hours.
    sqlx::query!(
        "UPDATE accounts SET created_at = now() - interval '25 hours' WHERE id = $1",
        pending
    )
    .execute(&pool)
    .await
    .expect("age the pending account");

    // One live session, one revoked, one expired.
    for (id, expires, revoked) in [
        (Uuid::new_v4(), 1_i64, false),
        (Uuid::new_v4(), 1, true),
        (Uuid::new_v4(), -1, false),
    ] {
        sqlx::query!(
            r#"INSERT INTO sessions (id, account_id, token_hash, expires_at, revoked_at)
               VALUES ($1, $2, $3, now() + make_interval(hours => $4::int),
                       CASE WHEN $5 THEN now() ELSE NULL END)"#,
            id,
            account,
            id.as_bytes().to_vec(),
            expires as i32,
            revoked,
        )
        .execute(&pool)
        .await
        .expect("insert the session");
    }

    // One live token and one expired one.
    for (id, hours) in [(Uuid::new_v4(), 1_i64), (Uuid::new_v4(), -1)] {
        sqlx::query!(
            r#"INSERT INTO email_tokens (id, account_id, kind, token_hash, expires_at)
               VALUES ($1, $2, 'verify', $3, now() + make_interval(hours => $4::int))"#,
            id,
            account,
            id.as_bytes().to_vec(),
            hours as i32,
        )
        .execute(&pool)
        .await
        .expect("insert the token");
    }

    // One replay of an old match and one of a recent match (STO-7).
    for (days, id) in [(-40_i64, Uuid::new_v4()), (-1, Uuid::new_v4())] {
        let match_id = Uuid::new_v4();
        sqlx::query!(
            r#"INSERT INTO matches (id, lobby_id, seed, rounds, round_time_limit_secs,
                      max_absent_round_starts, filter_mode, filter_game_ids,
                      started_at, ended_at, ended_early)
               VALUES ($1, $2, 7, 1, 60, 2, 'allow', ARRAY[]::text[],
                       now() + make_interval(days => $3::int),
                       now() + make_interval(days => $3::int), false)"#,
            match_id,
            Uuid::new_v4(),
            days as i32,
        )
        .execute(&pool)
        .await
        .expect("insert the match");
        // 0004 references `rounds`, so the round the replay belongs to exists.
        sqlx::query!(
            r#"INSERT INTO rounds (match_id, round_index, game_id, status, attempts)
               VALUES ($1, 0, 'fake', 'scored', 1)"#,
            match_id,
        )
        .execute(&pool)
        .await
        .expect("insert the round");
        sqlx::query!(
            r#"INSERT INTO replay_logs (match_id, round_index, game_id, game_seed,
                      time_limit_ms, format, log)
               VALUES ($1, 0, 'fake', 7, 60000, 1, $2)"#,
            match_id,
            id.as_bytes().to_vec(),
        )
        .execute(&pool)
        .await
        .expect("insert the replay");
    }

    let purged = superminigames_server::jobs::purge_once(&store).await;

    assert_eq!(purged.sessions, 2, "the revoked and the expired session go");
    assert_eq!(purged.email_tokens, 1, "the expired token goes");
    assert_eq!(purged.pending_accounts, 1, "the stale pending account goes");
    assert_eq!(purged.replays, 1, "only the old replay log goes");

    let live_sessions = sqlx::query!(
        "SELECT count(*) AS \"count!\" FROM sessions WHERE account_id = $1",
        account
    )
    .fetch_one(&pool)
    .await
    .expect("the count");
    assert_eq!(live_sessions.count, 1, "the live session stays");
    let live_tokens = sqlx::query!(
        "SELECT count(*) AS \"count!\" FROM email_tokens WHERE account_id = $1",
        account
    )
    .fetch_one(&pool)
    .await
    .expect("the count");
    assert_eq!(live_tokens.count, 1, "the live token stays");
    let live_accounts = sqlx::query!(
        "SELECT count(*) AS \"count!\" FROM accounts WHERE id = $1",
        account
    )
    .fetch_one(&pool)
    .await
    .expect("the count");
    assert_eq!(live_accounts.count, 1, "a verified account is kept");
    let replays = sqlx::query!("SELECT count(*) AS \"count!\" FROM replay_logs")
        .fetch_one(&pool)
        .await
        .expect("the count");
    assert_eq!(replays.count, 1, "the recent replay stays");
}

/// A stored match must render an ISO-8601 instant, because the client parses it.
#[sqlx::test(migrations = "../../migrations")]
async fn t6_2_timestamps_are_iso_8601(pool: PgPool) {
    let server = TestServer::start_with_pool(&config_from_env(), pool).await;
    let alice = seed_account(&server, "Alice").await;
    let bob = seed_account(&server, "Bob").await;
    let ended_at = Utc
        .with_ymd_and_hms(2026, 1, 2, 3, 4, 5)
        .single()
        .expect("a valid instant");
    let match_ = finished_match(PlayerId(alice), PlayerId(bob), ended_at, 2);
    server
        .state()
        .store
        .store_match(&match_)
        .await
        .expect("the match is stored");

    let auth = sign_in(&server, "Alice").await;
    let response = list(&server, &auth, "").await;
    let body = response.json();
    let reported = body["matches"][0]["ended_at"]
        .as_str()
        .expect("an ended_at string");

    let parsed = DateTime::parse_from_rfc3339(reported)
        .expect("an RFC 3339 instant")
        .with_timezone(&Utc);
    assert_eq!(
        parsed, ended_at,
        "the reported instant is the stored one, in ISO 8601"
    );

    let detail_response = detail(&server, &auth, match_.report.match_id.0).await;
    let detail_body = detail_response.json();
    assert!(detail_body["started_at"].is_string());
    assert!(detail_body["ended_at"].is_string());
}
