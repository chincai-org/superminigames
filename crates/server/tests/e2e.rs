//! Task T3.7: two bot clients play a match from the wire end to end (PLAN 4.4).
//!
//! Both tests drive two real [`superminigames_botclient::Bot`]s over the real TLS
//! listener, the real upgrade handler, the real lobby host and a real engine
//! actor per match. The only stand-in is the game: the `core` test-support
//! `FakeGame`, because no game crate exists yet (GAM-11). The bot crate has no
//! dependency on the server, so nothing here shares code with the server's own
//! frame helpers.
//!
//! REQ: PRO-1, PRO-7, PRO-12, LOB-2, LOB-9, MAT-2, MAT-3, RND-8, RND-11, FIN-1,
//! FIN-2
//!
//! The `quick` preset plays three slots (MAT-1) and `ROUND_BREAK` between them is
//! real time (RND-15), so the queued test takes about ten seconds: one break at
//! each slot boundary and nothing else waited on.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use sqlx::PgPool;
use tokio::time::Instant;
use uuid::Uuid;

use superminigames_botclient::{Bot, create_lobby, game_input};
use superminigames_core::game::{Game, TimeModel};
use superminigames_core::ids::{LobbyId, PlayerId};
use superminigames_core::test_support::fake::{FakeGame, FakeGameConfig, MOVE};
use superminigames_engine::actor::{EngineOptions, INBOX_CAPACITY};
use superminigames_protocol::{
    ClientMessage, LobbyRef, Placement, PlayerPoints, QueueState, RankEntry, ServerMessage,
    Standing,
};
use superminigames_server::auth::password::normalize_password;
use superminigames_server::http::auth::lock;
use superminigames_server::lobby::host::{EngineLobbyHost, GameSet, HostOptions};
use superminigames_server::matchmaker::{MATCH_ACCEPT_TIMEOUT, presets, spawn_maintenance};
use superminigames_server::metrics::Metrics;
use superminigames_server::storage::{NewAccount, PgStore};
use superminigames_server::supervisor::Supervisor;
use superminigames_server::ws::host::LobbyHost;

use support::{TestServer, config_from_env};

/// The fixture password (SEC-4 compliant, and long enough for SEC-2).
const PASSWORD: &str = "correct horse battery staple";

/// The seed the host injects, so a played match is deterministic (SRV-10).
const SEED: u64 = 0x5eed_1234_5678_9abc;

/// The preset MAT-1 defines, and the one the queued bots wait in.
const QUICK: &str = "quick";

/// The slots the `quick` preset plays (MAT-1).
const QUICK_ROUNDS: u32 = 3;

/// The match total the player who moves first in slot 0 ends with: the first
/// mover alternates every slot that starts (RNG-11), so with three slots they win
/// the first and the third at 12 points a win (SCR-6).
const OPENING_TOTAL: u32 = 12 * QUICK_ROUNDS.div_ceil(2);

/// The match total the other player ends with: they move first in slot 1 only.
const OTHER_TOTAL: u32 = 12 * (QUICK_ROUNDS / 2);

/// How long one read may take before the test calls it lost (TMR-1). The longest
/// wait any read covers is one `ROUND_BREAK` between two slots (RND-15).
const READ_BOUND: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

/// The registered game: the `core` fake playing one two-seat round per slot.
fn e2e_game() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig {
        // GAM-12, TMR-2: a `PlayerClocks` game arms a wake-up every second, so a
        // round also ends when a bot's input never arrives.
        time_model: TimeModel::PlayerClocks,
        // Both bots send their one input at every round start, and the second of
        // the two is what finishes the round: no input can arrive after the
        // round it was meant for.
        ticks_to_finish: Some(2),
        // GAM-5: this fixture is a two-player match by construction.
        supported_players: vec![2],
        ..FakeGameConfig::default()
    }))
}

/// Start the real server with the fake game registered and the matchmaker kept
/// alive by its production timer (R6).
async fn start_server(pool: PgPool) -> TestServer {
    let mut config = config_from_env();
    // SEC-9: both bots dial from 127.0.0.1, so the per-IP cap has to admit two
    // sockets; the fixture sets it rather than depending on the environment.
    config.max_connections_per_ip = 8;
    let store = PgStore::new(pool.clone());
    let supervisor = Arc::new(Supervisor::new(50_000, Arc::new(Metrics::new())));
    let host = Arc::new(EngineLobbyHost::new(
        supervisor,
        store,
        GameSet::new(vec![e2e_game]),
        HostOptions {
            engine: EngineOptions {
                record_replays: false,
                inbox_capacity: INBOX_CAPACITY,
            },
            max_connections_per_account: config.max_connections_per_account,
            debug_seed: Some(SEED),
            matchmaking_presets: presets(),
            event_capacity: None,
        },
    ));
    spawn_maintenance(&host);
    TestServer::start_with_pool_and_host(&config, pool, Arc::clone(&host) as Arc<dyn LobbyHost>)
        .await
}

/// Insert an account whose password the server's own pool hashed (T3.3).
async fn account(server: &TestServer, username: &str) -> PlayerId {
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
    PlayerId(id)
}

/// Connect one bot through the real TLS listener with a single-use ticket (SEC-7).
async fn connect(server: &TestServer, player: PlayerId) -> Bot {
    let issued = lock(&server.state().tickets)
        .issue(player.0, Instant::now())
        .expect("the ticket store has room");
    Bot::connect(server.tls_addr, &issued.token)
        .await
        .expect("the bot completes the TLS handshake and the upgrade")
}

// ---------------------------------------------------------------------------
// Frame helpers
// ---------------------------------------------------------------------------

/// The `waited_secs` of the first queue status a bot is sent (MAT-6).
async fn queued(bot: &mut Bot) -> u64 {
    bot.read_until(
        |message| match message {
            ServerMessage::QueueStatus { waited_secs, .. } => Some(*waited_secs),
            _ => None,
        },
        READ_BOUND,
        "the queue status",
    )
    .await
    .expect("MAT-6: entering the queue is reported")
}

/// The lobby a paired bot was seated in, after the `NotQueued` status R2 puts
/// first (MAT-2, MAT-3).
///
/// The pair's messages are produced by the pairing task while the lobby's
/// snapshot is broadcast by the engine, so the snapshot may arrive either side of
/// them; this reads only until `MatchFound`, then asserts on the frames recorded
/// before it, which is arrival order.
async fn paired(bot: &mut Bot) -> LobbyId {
    let before = bot.seen().len();
    let (lobby_id, accept_secs) = bot
        .read_until(
            |message| match message {
                ServerMessage::MatchFound {
                    lobby_id,
                    accept_secs,
                } => Some((*lobby_id, *accept_secs)),
                _ => None,
            },
            READ_BOUND,
            "MatchFound",
        )
        .await
        .expect("MAT-2: a queued bot is paired in time");
    let since = &bot.seen()[before..];
    let found = since
        .iter()
        .position(|message| matches!(message, ServerMessage::MatchFound { .. }))
        .expect("the read above returned on that frame");
    let not_queued = since[..found].iter().any(|message| {
        matches!(
            message,
            ServerMessage::QueueStatus {
                state: QueueState::NotQueued,
                waited_secs: 0,
            }
        )
    });
    assert!(
        not_queued,
        "R2: `MatchFound` follows the `NotQueued` status; seen: {since:?}"
    );
    assert_eq!(
        accept_secs,
        MATCH_ACCEPT_TIMEOUT.as_secs(),
        "MAT-3: the announced accept window is MATCH_ACCEPT_TIMEOUT"
    );
    lobby_id
}

/// The participants of one round start, in first-mover order (RND-8, RND-11).
async fn round_starting(bot: &mut Bot, round_index: u32) -> Vec<PlayerId> {
    bot.read_until(
        |message| match message {
            ServerMessage::RoundStarting {
                round_index: started,
                participants,
                ..
            } if *started == round_index => Some(participants.clone()),
            _ => None,
        },
        READ_BOUND,
        "the round start",
    )
    .await
    .expect("RND-8: the slot starts for both players")
}

/// The places and points of one round (PRO-7).
async fn round_scored(bot: &mut Bot, round_index: u32) -> (Vec<Placement>, Vec<PlayerPoints>) {
    bot.read_until(
        |message| match message {
            ServerMessage::RoundScored {
                round_index: scored,
                placements,
                points,
                ..
            } if *scored == round_index => Some((placements.clone(), points.clone())),
            _ => None,
        },
        READ_BOUND,
        "the round score",
    )
    .await
    .expect("PRO-7: the round is scored for both players")
}

/// The ranking a bot read at the end of the match (FIN-2).
async fn finished_ranking(bot: &mut Bot) -> Vec<RankEntry> {
    bot.read_to_match_end(READ_BOUND)
        .await
        .expect("FIN-2: the match ends within the read bound")
}

/// The place one round gave `player`, if they were in it (SCR-3).
fn place_of(placements: &[Placement], player: PlayerId) -> Option<u8> {
    placements
        .iter()
        .find(|placement| placement.player == player)
        .map(|placement| placement.place)
}

/// The points one round gave `player`, if they were in it (SCR-6).
fn points_of(points: &[PlayerPoints], player: PlayerId) -> Option<u32> {
    points
        .iter()
        .find(|entry| entry.player == player)
        .map(|entry| entry.points)
}

/// Add one round's points to the running match totals (SCR-10).
fn add_round(totals: &mut BTreeMap<PlayerId, u32>, points: &[PlayerPoints]) {
    for entry in points {
        *totals.entry(entry.player).or_insert(0) += entry.points;
    }
}

// ---------------------------------------------------------------------------
// T3.7: the matchmaking path, driven by two bots
// ---------------------------------------------------------------------------

/// Two bots queue, accept the pair the matchmaker forms, play every slot and
/// both observe the match end. This is T3.7's "Done when" run.
///
/// No section 17 row describes an end-to-end bot run, so there is no `T-` id to
/// claim; the card for T3.7 asks for "two bot clients complete a match with a
/// fake game", which is what the assertions below read off the wire.
#[sqlx::test(migrations = "../../migrations")]
async fn t_e2e_1_two_bots_complete_a_queued_match(pool: PgPool) {
    // REQ: MAT-2, MAT-3, PRO-1, PRO-7, PRO-12, RND-8, RND-11, FIN-1, FIN-2
    let server = start_server(pool).await;
    let alice = account(&server, "alice").await;
    let bob = account(&server, "bob").await;
    let mut first = connect(&server, alice).await;
    let mut second = connect(&server, bob).await;

    // MAT-2, MAT-6: the first bot waits alone and is told where it stands.
    first
        .send(ClientMessage::JoinQueue {
            preset: QUICK.to_owned(),
        })
        .await
        .expect("PRO-1: the queue join reaches the server");
    assert_eq!(
        queued(&mut first).await,
        0,
        "MAT-6: the first bot is queued with nothing waited yet"
    );

    // MAT-2: the second bot's arrival pairs them into one lobby, so it is never
    // told it is waiting: its first status is the `NotQueued` of the pairing
    // (MAT-6, R2).
    second
        .send(ClientMessage::JoinQueue {
            preset: QUICK.to_owned(),
        })
        .await
        .expect("PRO-1: the second queue join reaches the server");
    let first_lobby = paired(&mut first).await;
    let second_lobby = paired(&mut second).await;
    assert_eq!(
        first_lobby, second_lobby,
        "MAT-2: both bots are seated in the same lobby"
    );

    // MAT-3: accepting is `SetReady { ready: true }`; no bot sends `StartMatch`.
    first
        .send(ClientMessage::SetReady { ready: true })
        .await
        .expect("PRO-1: the first bot accepts");
    second
        .send(ClientMessage::SetReady { ready: true })
        .await
        .expect("PRO-1: the second bot accepts");

    // MTH-1, MAT-3: the slots run in order and both bots play every one of them.
    let mut totals: BTreeMap<PlayerId, u32> = BTreeMap::new();
    let mut previous_first_mover: Option<PlayerId> = None;
    for round_index in 0..QUICK_ROUNDS {
        let participants = round_starting(&mut first, round_index).await;
        assert_eq!(
            participants.len(),
            2,
            "RND-8: round {round_index} has both bots as participants"
        );
        assert_eq!(
            round_starting(&mut second, round_index).await,
            participants,
            "RND-11: both bots see the same first-mover order in round {round_index}"
        );
        if let Some(previous) = previous_first_mover {
            assert_ne!(
                participants[0], previous,
                "RNG-11: the first mover alternates every slot that starts"
            );
        }
        previous_first_mover = Some(participants[0]);

        // PRO-12, GAM-6: one valid action from each bot, in the fake game's own
        // one-byte encoding.
        first
            .send(game_input(&[MOVE]))
            .await
            .expect("PRO-1: the first bot's input reaches the server");
        second
            .send(game_input(&[MOVE]))
            .await
            .expect("PRO-1: the second bot's input reaches the server");

        let (placements, points) = round_scored(&mut first, round_index).await;
        assert_eq!(
            placements.len(),
            2,
            "SCR-3: round {round_index} places both participants"
        );
        assert_eq!(
            place_of(&placements, participants[0]),
            Some(1),
            "SCR-3: the game's first mover takes place 1 in round {round_index}"
        );
        assert_eq!(
            place_of(&placements, participants[1]),
            Some(2),
            "SCR-3: and the other participant place 2 in round {round_index}"
        );
        assert_eq!(
            points_of(&points, participants[0]),
            Some(12),
            "SCR-6: winning a two-player round is 12 points"
        );
        assert_eq!(
            points_of(&points, participants[1]),
            Some(0),
            "SCR-6: and losing it 0 points"
        );

        // PRO-7: the other bot is told the same round result.
        let (seen_placements, seen_points) = round_scored(&mut second, round_index).await;
        assert_eq!(
            seen_placements, placements,
            "PRO-7: both bots are told the same places in round {round_index}"
        );
        assert_eq!(
            seen_points, points,
            "PRO-7: and the same points in round {round_index}"
        );
        add_round(&mut totals, &points);
    }

    // FIN-2, FIN-1: both bots see the match finish, with the totals the rounds
    // produced. This is the end-of-match evidence, not merely a quiet socket.
    let first_ranking = finished_ranking(&mut first).await;
    let second_ranking = finished_ranking(&mut second).await;
    assert_eq!(
        first_ranking, second_ranking,
        "FIN-1: both bots are told the same final ranking"
    );
    assert_eq!(first_ranking.len(), 2, "FIN-1: one ranking line per player");
    for entry in &first_ranking {
        assert_eq!(
            Some(entry.total_points),
            totals.get(&entry.player).copied(),
            "SCR-10: the ranking total is the sum of the round points"
        );
        assert_eq!(
            entry.standing,
            Standing::InMatch,
            "PRS-2: nobody was removed from this match"
        );
        let expected_rank = if entry.total_points == OPENING_TOTAL {
            1
        } else {
            2
        };
        assert_eq!(
            entry.rank, expected_rank,
            "FIN-1: the competition rank follows the match total"
        );
    }
    let mut totals_seen = first_ranking
        .iter()
        .map(|entry| entry.total_points)
        .collect::<Vec<_>>();
    totals_seen.sort_unstable();
    assert_eq!(
        totals_seen,
        vec![OTHER_TOTAL, OPENING_TOTAL],
        "SCR-6, SCR-10: the first mover of each slot wins it and the role \
         alternates, so the opening player takes two slots and the other one"
    );
}

// ---------------------------------------------------------------------------
// T3.7: the hand-made lobby path, driven by two bots
// ---------------------------------------------------------------------------

/// Two bots meet in a lobby one of them created, play its single slot and both
/// observe the match end.
///
/// No section 17 row describes an end-to-end bot run, so there is no `T-` id to
/// claim; this covers T3.7's second half, a match that starts from a lobby
/// rather than from the queue.
#[sqlx::test(migrations = "../../migrations")]
async fn t_e2e_2_two_bots_complete_a_hand_made_lobby(pool: PgPool) {
    // REQ: LOB-2, LOB-9, PRO-1, PRO-6, PRO-7, PRO-12, RND-8, FIN-1, FIN-2
    let server = start_server(pool).await;
    let alice = account(&server, "alice").await;
    let bob = account(&server, "bob").await;
    let mut host = connect(&server, alice).await;
    let mut guest = connect(&server, bob).await;

    // PRO-6, PRO-16: one round, so the run ends as soon as that round is scored.
    host.send(create_lobby(1, 60, 3))
        .await
        .expect("PRO-1: the create reaches the server");
    let created = host
        .read_until(
            |message| match message {
                ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 1 => {
                    Some(snapshot.clone())
                }
                _ => None,
            },
            READ_BOUND,
            "the new lobby's snapshot",
        )
        .await
        .expect("PRO-7: a created lobby is announced to its host");
    let lobby_id = created.lobby_id;
    assert_eq!(
        created.host, alice,
        "LOB-13: the bot that created the lobby is its host"
    );
    assert!(
        !created.private,
        "PRO-6: the created lobby is public, so it is joined by its id"
    );
    assert_eq!(
        created.config.rounds, 1,
        "PRO-16: the lobby carries the requested round count"
    );

    // LOB-2, LOB-3: the second bot joins the lobby the server assigned an id to.
    guest
        .send(ClientMessage::JoinLobby {
            target: LobbyRef::Id(lobby_id),
        })
        .await
        .expect("PRO-1: the join reaches the server");
    for (name, bot) in [("host", &mut host), ("guest", &mut guest)] {
        let snapshot = bot
            .read_until(
                |message| match message {
                    ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 2 => {
                        Some(snapshot.clone())
                    }
                    _ => None,
                },
                READ_BOUND,
                "the two-seat lobby",
            )
            .await
            .unwrap_or_else(|error| panic!("LOB-2: the {name} sees both seats: {error}"));
        assert_eq!(
            snapshot
                .seats
                .iter()
                .map(|seat| seat.player.id)
                .collect::<Vec<_>>(),
            vec![alice, bob],
            "LOB-4: both bots are seated, in join order"
        );
        assert!(
            snapshot.seats.iter().all(|seat| !seat.ready),
            "LOB-7: nobody is ready before `SetReady`"
        );
    }

    // LOB-9, MAT-3: both seats ready themselves, then the host starts. Both
    // `SetReady` commands are sent before either bot reads, and each bot then
    // waits for the snapshot that shows *both* seats ready, so the start cannot
    // race a ready that is still in flight.
    guest
        .send(ClientMessage::SetReady { ready: true })
        .await
        .expect("PRO-1: the guest readies its seat");
    host.send(ClientMessage::SetReady { ready: true })
        .await
        .expect("PRO-1: the host readies its seat");
    for (name, bot) in [("host", &mut host), ("guest", &mut guest)] {
        bot.read_until(
            |message| match message {
                ServerMessage::LobbyState { snapshot }
                    if snapshot.seats.len() == 2
                        && snapshot.seats.iter().all(|seat| seat.ready) =>
                {
                    Some(())
                }
                _ => None,
            },
            READ_BOUND,
            "both seats ready",
        )
        .await
        .unwrap_or_else(|error| panic!("LOB-7: the {name} sees both seats ready: {error}"));
    }
    host.send(ClientMessage::StartMatch)
        .await
        .expect("PRO-1: the start reaches the server");

    // RND-8, PRO-12: the single slot is played by both bots.
    let participants = round_starting(&mut host, 0).await;
    assert_eq!(
        participants.len(),
        2,
        "RND-8: the slot has both bots as participants"
    );
    assert_eq!(
        round_starting(&mut guest, 0).await,
        participants,
        "RND-11: both bots see the same first-mover order"
    );
    host.send(game_input(&[MOVE]))
        .await
        .expect("PRO-1: the host's input reaches the server");
    guest
        .send(game_input(&[MOVE]))
        .await
        .expect("PRO-1: the guest's input reaches the server");

    let (placements, points) = round_scored(&mut host, 0).await;
    assert_eq!(
        place_of(&placements, participants[0]),
        Some(1),
        "SCR-3: the game's first mover takes place 1"
    );
    assert_eq!(
        place_of(&placements, participants[1]),
        Some(2),
        "SCR-3: and the other participant place 2"
    );
    assert_eq!(
        (
            points_of(&points, participants[0]),
            points_of(&points, participants[1])
        ),
        (Some(12), Some(0)),
        "SCR-6: a two-player round is 12 points to the winner and 0 to the loser"
    );
    let (seen_placements, seen_points) = round_scored(&mut guest, 0).await;
    assert_eq!(
        seen_placements, placements,
        "PRO-7: both bots are told the same places"
    );
    assert_eq!(seen_points, points, "PRO-7: and the same points");

    // FIN-2: one slot is the whole match, so both bots now see it end.
    let host_ranking = finished_ranking(&mut host).await;
    let guest_ranking = finished_ranking(&mut guest).await;
    assert_eq!(
        host_ranking, guest_ranking,
        "FIN-1: both bots are told the same final ranking"
    );
    assert_eq!(host_ranking.len(), 2, "FIN-1: one ranking line per player");
    for entry in &host_ranking {
        assert_eq!(
            Some(entry.total_points),
            points_of(&points, entry.player),
            "SCR-10: a one-slot match's total is that slot's points"
        );
        assert_eq!(
            entry.standing,
            Standing::InMatch,
            "PRS-2: nobody was removed from this match"
        );
        let expected_rank = if entry.total_points == 12 { 1 } else { 2 };
        assert_eq!(
            entry.rank, expected_rank,
            "FIN-1: the competition rank follows the match total"
        );
    }
}
