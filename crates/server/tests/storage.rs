//! Task T6.1: writing a finished match and reading it back (PLAN 2.3, 2.5).
//!
//! These tests use the real store against the migrated per-test database and the
//! real writer queue; nothing is mocked. The engine-driven half of STO-6 (a match
//! that finishes while the database is down) is
//! `t_sto_1_a_match_completes_while_the_database_is_down` in `tests/lobby.rs`,
//! because only that harness has a lobby to run a match in.
//!
//! REQ: STO-2, STO-3, STO-6, STO-7, STO-8

use chrono::{TimeZone, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use superminigames_core::config::{GameFilterMode, MatchConfig};
use superminigames_core::game::{Game, GameAction, GameInput};
use superminigames_core::ids::{GameId, LobbyId, MatchId, PlayerId};
use superminigames_core::outcome::DisqualificationReason;
use superminigames_core::test_support::fake::{FakeGame, FakeGameConfig, MOVE, PASS};
use superminigames_engine::replay::{ReplayOutcome, replay};
use superminigames_engine::report::{
    MatchReport, RankEntry, ReplayLog, RoundRecord, RoundStatus, SkipReason, Standing,
};
use superminigames_server::storage::queue::FinishedMatch;
use superminigames_server::storage::{PgStore, REPLAY_FORMAT, StoredReplay};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A player id with a recognizable byte pattern, so a test can look for it.
fn player(byte: u8) -> PlayerId {
    PlayerId(Uuid::from_bytes([byte; 16]))
}

/// The fixed server timestamps STO-2 stores alongside the report.
fn started_at() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5)
        .single()
        .expect("a valid instant")
}

fn ended_at() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 2, 3, 34, 5)
        .single()
        .expect("a valid instant")
}

/// A finished match with everything T-STO-4 names: a forfeit round, a skipped
/// round whose participants were disqualified with `NoResult`, and a player
/// removed at a round start.
///
/// The seed is `u64::MAX - 1` so the stored `bigint` holds a value that only
/// survives the two's-complement round trip (PLAN 2.3).
fn report(replay: Option<ReplayLog>) -> MatchReport {
    let (alice, bob) = (player(0xa1), player(0xb2));
    MatchReport {
        match_id: MatchId(Uuid::from_bytes([0x11; 16])),
        lobby_id: LobbyId(Uuid::from_bytes([0x22; 16])),
        config: MatchConfig {
            rounds: 3,
            round_time_limit_secs: 60,
            seed: u64::MAX - 1,
            max_absent_round_starts: 2,
            filter: GameFilterMode::BanList(vec![GameId("shogi".to_owned())]),
        },
        rounds: vec![
            RoundRecord {
                round_index: 0,
                game: None,
                participants: vec![alice, bob],
                attempts: 0,
                status: RoundStatus::Forfeit,
                placements: vec![(alice, 1, 12), (bob, 2, 0)],
                round_disqualified: Vec::new(),
                forfeited: vec![bob],
                removed_this_round: Vec::new(),
                replay: None,
            },
            RoundRecord {
                round_index: 1,
                game: Some(GameId("fake".to_owned())),
                participants: vec![alice, bob],
                attempts: 2,
                status: RoundStatus::Skipped(SkipReason::NoResults),
                placements: Vec::new(),
                round_disqualified: vec![
                    (alice, DisqualificationReason::TimerExpired),
                    (bob, DisqualificationReason::TimerExpired),
                ],
                forfeited: Vec::new(),
                removed_this_round: Vec::new(),
                replay,
            },
            RoundRecord {
                round_index: 2,
                game: Some(GameId("fake".to_owned())),
                participants: vec![alice],
                attempts: 0,
                status: RoundStatus::Skipped(SkipReason::NotEnoughPlayers),
                placements: Vec::new(),
                round_disqualified: Vec::new(),
                forfeited: Vec::new(),
                removed_this_round: vec![bob],
                replay: None,
            },
        ],
        final_ranking: vec![
            RankEntry {
                player: alice,
                rank: 1,
                total_points: 12,
                standing: Standing::InMatch,
            },
            RankEntry {
                player: bob,
                rank: 2,
                total_points: 0,
                standing: Standing::Removed,
            },
        ],
        ended_early: false,
    }
}

/// One round's log: two seats, an action from each, and one wakeup (REP-1).
fn replay_log() -> ReplayLog {
    let (alice, bob) = (player(0xa1), player(0xb2));
    ReplayLog {
        game: GameId("fake".to_owned()),
        game_seed: 0x5eed_1234_5678_9abc,
        // RND-11: first-mover order, so the log's order is part of the header.
        players: vec![bob, alice],
        time_limit_ms: 60_000,
        inputs: vec![
            (
                10,
                GameInput::Player {
                    player: bob,
                    action: GameAction(vec![MOVE]),
                    lag_credit_ms: 7,
                },
            ),
            (20, GameInput::TimeAdvanced),
            (
                30,
                GameInput::Player {
                    player: alice,
                    action: GameAction(vec![PASS]),
                    lag_credit_ms: 0,
                },
            ),
        ],
    }
}

/// The game a replay is run against (GAM-1, TYP-2).
fn fake_factory() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig::default()))
}

// ---------------------------------------------------------------------------
// STO-2, STO-8: the match round-trips
// ---------------------------------------------------------------------------

/// T-STO-4 (STO-8, STO-2): a match with a forfeit round, a skipped round whose
/// participants were disqualified and a player removed at a round start loads
/// back equal to the report it was written from.
#[sqlx::test(migrations = "../../migrations")]
async fn t_sto_4_a_forfeit_and_removal_match_round_trips(pool: PgPool) {
    // TEST: T-STO-4
    // REQ: STO-2, STO-8
    let store = PgStore::new(pool);
    let original = report(None);
    let finished = FinishedMatch {
        report: original.clone(),
        started_at: started_at(),
        ended_at: ended_at(),
    };
    store
        .store_match(&finished)
        .await
        .expect("the match is stored");

    let loaded = store
        .load_match(original.match_id.0)
        .await
        .expect("the match loads")
        .expect("the match exists");
    assert_eq!(
        loaded, original,
        "STO-8: loading the stored match rebuilds the original report"
    );

    // STO-2: the server's own UTC instants are persisted with it.
    let timestamps = sqlx::query!(
        "SELECT started_at, ended_at FROM matches WHERE id = $1",
        original.match_id.0
    )
    .fetch_one(store.pool())
    .await
    .expect("the stored row is readable");
    assert_eq!(timestamps.started_at, started_at());
    assert_eq!(timestamps.ended_at, ended_at());

    // PLAN 2.3: one `round_results` row per seat in every recorded round,
    // skipped rounds included.
    let rows = sqlx::query!(
        "SELECT count(*) AS \"count!\" FROM round_results WHERE match_id = $1",
        original.match_id.0
    )
    .fetch_one(store.pool())
    .await
    .expect("the result rows are countable");
    assert_eq!(
        rows.count, 6,
        "PLAN 2.3: three recorded rounds, two seats each"
    );

    assert!(
        store
            .load_match(Uuid::from_bytes([0xff; 16]))
            .await
            .expect("an unknown id is not an error")
            .is_none(),
        "STO-8: an unknown match loads as nothing"
    );
}

// ---------------------------------------------------------------------------
// STO-3, STO-7: replays
// ---------------------------------------------------------------------------

/// T-STO-2 (STO-3): with replay recording off nothing is stored, and with it on
/// exactly the rounds that recorded a log get a row.
#[sqlx::test(migrations = "../../migrations")]
async fn t_sto_2_a_replay_is_stored_only_when_it_was_recorded(pool: PgPool) {
    // TEST: T-STO-2
    // REQ: STO-3
    let store = PgStore::new(pool);
    let without = report(None);
    store
        .store_match(&FinishedMatch {
            report: without.clone(),
            started_at: started_at(),
            ended_at: ended_at(),
        })
        .await
        .expect("the match is stored");

    let stored = sqlx::query!(
        "SELECT count(*) AS \"count!\" FROM replay_logs WHERE match_id = $1",
        without.match_id.0
    )
    .fetch_one(store.pool())
    .await
    .expect("the replay rows are countable");
    assert_eq!(
        stored.count, 0,
        "STO-3: a match recorded without replays stores no replay log"
    );

    // A second match needs its own id: the fixture's id is fixed, and SC-2's
    // primary key makes two matches with one id impossible.
    let mut with = report(Some(replay_log()));
    with.match_id = MatchId(Uuid::new_v4());
    store
        .store_match(&FinishedMatch {
            report: with.clone(),
            started_at: started_at(),
            ended_at: ended_at(),
        })
        .await
        .expect("the match is stored");

    let row = store
        .load_replay(with.match_id.0, 1)
        .await
        .expect("the replay row is readable")
        .expect("the round that recorded a log has one");
    assert_eq!(row.format, REPLAY_FORMAT, "PLAN 2.5: format = 1");
    assert_eq!(row.game_id, "fake");
    assert_eq!(row.time_limit_ms, 60_000);
    assert_eq!(
        row.game_seed, 0x5eed_1234_5678_9abc,
        "PLAN 2.3: the seed survives the bigint round trip"
    );
    assert!(
        store
            .load_replay(with.match_id.0, 0)
            .await
            .expect("a round without a log is not an error")
            .is_none(),
        "STO-3: only a round that recorded a log gets a row"
    );

    // STO-8: a replay is the one thing a loaded report does not carry.
    let loaded = store
        .load_match(with.match_id.0)
        .await
        .expect("the match loads")
        .expect("the match exists");
    let mut expected = with.clone();
    for record in &mut expected.rounds {
        record.replay = None;
    }
    assert_eq!(loaded, expected, "STO-8: replay logs are excepted");
}

/// T-STO-3 (STO-7, REP-2): a stored log names seats and never player ids, and
/// replaying the decoded log reproduces the original events and result.
#[sqlx::test(migrations = "../../migrations")]
async fn t_sto_3_a_stored_replay_names_seats_and_replays_identically(pool: PgPool) {
    // TEST: T-STO-3
    // REQ: STO-7, REP-2
    let store = PgStore::new(pool);
    let original = report(Some(replay_log()));
    store
        .store_match(&FinishedMatch {
            report: original.clone(),
            started_at: started_at(),
            ended_at: ended_at(),
        })
        .await
        .expect("the match is stored");

    let row = store
        .load_replay(original.match_id.0, 1)
        .await
        .expect("the replay row is readable")
        .expect("the recorded round has a row");

    // STO-7: neither player id appears anywhere in the stored bytes.
    for id in [player(0xa1), player(0xb2)] {
        assert!(
            !row.log.windows(16).any(|window| window == id.0.as_bytes()),
            "STO-7: the payload names seat numbers, never player ids"
        );
    }

    // STO-7: the seats come back from the match's own seat table.
    let seats = store
        .match_seats(original.match_id.0)
        .await
        .expect("the seat table is readable");
    assert_eq!(seats, vec![Some(player(0xa1)), Some(player(0xb2))]);

    let stored = StoredReplay::from_bytes(&row.log).expect("the payload decodes");
    let restored = stored
        .clone()
        .into_log(row.game_seed, row.time_limit_ms, |seat| {
            seats.get(usize::from(seat)).copied().flatten()
        })
        .expect("the seats resolve");
    assert_eq!(restored, replay_log(), "REP-1: the log round-trips");

    // REP-2: replaying the stored log reproduces the original run.
    let mut game = fake_factory();
    game.initialize(
        restored.game_seed,
        &restored.players,
        restored.time_limit_ms,
    )
    .expect("the game initializes");
    let mut events = Vec::new();
    for (at_ms, input) in &restored.inputs {
        events.extend(
            game.tick(*at_ms, input.clone())
                .expect("the recorded input is accepted"),
        );
    }
    let expected = ReplayOutcome {
        events,
        result: game.result(),
    };
    assert_eq!(
        replay(fake_factory, &restored).expect("the log replays"),
        expected,
        "REP-2: a stored log reproduces the same events and the same result"
    );
}

/// TEST: T-STO-3
/// A stored payload is untrusted input, so the length it declares is never
/// believed (SEC-10). Found by the `replay_log_decode` fuzz target as a 3.7 GB
/// allocation, which is a blocking OOM (VER-24).
#[test]
fn t_sto_3_a_declared_length_is_not_trusted() {
    // TEST: T-STO-3
    // REQ: STO-3, SEC-10
    /// A MessagePack `map` of three entries: `game: "fake"`, then `key` with the
    /// given value, then the remaining field as an empty array.
    fn document(key: &str, value: &[u8]) -> Vec<u8> {
        let mut bytes = vec![
            0x83, 0xa4, b'g', b'a', b'm', b'e', 0xa4, b'f', b'a', b'k', b'e',
        ];
        bytes.push(0xa0 | key.len() as u8);
        bytes.extend_from_slice(key.as_bytes());
        bytes.extend_from_slice(value);
        bytes
    }

    // An `array32` header claiming 4294967295 elements, which is what the fuzzer
    // found: `Vec::with_capacity` would ask for four gigabytes up front.
    let huge = [0xdd, 0xff, 0xff, 0xff, 0xff];

    let mut players = document("players", &huge);
    players.extend_from_slice(&[0xa6, b'i', b'n', b'p', b'u', b't', b's', 0x90]);
    let mut inputs = document("inputs", &huge);
    inputs.extend_from_slice(&[0xa7, b'p', b'l', b'a', b'y', b'e', b'r', b's', 0x90]);

    for payload in [players, inputs] {
        assert!(
            StoredReplay::from_bytes(&payload).is_err(),
            "SEC-10: a truncated sequence is refused, not allocated"
        );
    }
}
