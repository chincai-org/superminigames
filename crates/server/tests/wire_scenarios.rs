//! T3.10: reconnect, leave and absent-at-round-start scenarios over real TLS.

mod support;

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use sqlx::PgPool;
use tokio::time::Instant;
use uuid::Uuid;

use superminigames_botclient::{Bot, create_lobby, game_input};
use superminigames_core::game::{Game, GameFactory, TimeModel};
use superminigames_core::ids::PlayerId;
use superminigames_core::test_support::fake::{FakeGame, FakeGameConfig, MOVE};
use superminigames_engine::actor::{EngineOptions, INBOX_CAPACITY};
use superminigames_protocol::{
    ClientMessage, ErrorCode, LobbyRef, PlayerStatus, ServerMessage, Standing,
};
use superminigames_server::auth::password::normalize_password;
use superminigames_server::http::auth::lock;
use superminigames_server::lobby::host::{EngineLobbyHost, GameSet, HostOptions};
use superminigames_server::matchmaker::{presets, spawn_maintenance};
use superminigames_server::metrics::Metrics;
use superminigames_server::storage::{NewAccount, PgStore};
use superminigames_server::supervisor::Supervisor;
use superminigames_server::ws::host::LobbyHost;

use support::{TestServer, config_from_env};

const PASSWORD: &str = "correct horse battery staple";
const SEED: u64 = 0x5eed_1234_5678_9abc;
const READ_BOUND: Duration = Duration::from_secs(12);

/// The fake game with `ticks_to_finish` set (GAM-1: one `fn` per behaviour).
///
/// The count decides whether a round can end at all: the fake game finishes
/// only after that many ticks, and `None` means it never finishes on its own.
/// A scenario that waits for `RoundScored` must therefore pick a count its own
/// inputs reach, while one that only inspects a refusal leaves the round open.
fn wire_game_after_two_ticks() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig {
        time_model: TimeModel::PlayerClocks,
        ticks_to_finish: Some(2),
        supported_players: vec![2],
        ..FakeGameConfig::default()
    }))
}

/// A round that never finishes by itself, so a refusal is the only frame that
/// can arrive (T-PRS-8).
fn wire_game_that_never_finishes() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig {
        time_model: TimeModel::PlayerClocks,
        ticks_to_finish: None,
        supported_players: vec![2],
        ..FakeGameConfig::default()
    }))
}

/// A round that the very next tick finishes, so the `PlayerLeft` tick alone ends
/// it: LOB-17 says a mid-round `Leave` finishes that round normally.
fn wire_game_after_one_tick() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig {
        time_model: TimeModel::PlayerClocks,
        ticks_to_finish: Some(1),
        supported_players: vec![2],
        ..FakeGameConfig::default()
    }))
}

async fn start_wire_server(pool: PgPool, factory: GameFactory) -> TestServer {
    let mut config = config_from_env();
    config.max_connections_per_ip = 8;
    let host = Arc::new(EngineLobbyHost::new(
        Arc::new(Supervisor::new(50_000, Arc::new(Metrics::new()))),
        PgStore::new(pool.clone()),
        GameSet::new(vec![factory]),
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

async fn account(server: &TestServer, username: &str) -> PlayerId {
    let state = server.state();
    let phc = state
        .hashes
        .hash(normalize_password(PASSWORD).expect("fixture password is valid"))
        .await
        .expect("hash fixture password");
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
        .expect("insert account");
    PlayerId(id)
}

fn ticket(server: &TestServer, player: PlayerId) -> String {
    lock(&server.state().tickets)
        .issue(player.0, Instant::now())
        .expect("ticket capacity")
        .token
}

async fn connect(server: &TestServer, player: PlayerId) -> Bot {
    let ticket = ticket(server, player);
    let cert = support::resolve_path(&config_from_env().tls_cert);
    Bot::connect_with_cert(server.tls_addr, &ticket, &cert)
        .await
        .expect("real TLS bot connection")
}

async fn lobby_snapshot(bot: &mut Bot, seats: usize) -> superminigames_protocol::LobbySnapshot {
    bot.read_until(
        |message| match message {
            ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == seats => {
                Some(snapshot.clone())
            }
            _ => None,
        },
        READ_BOUND,
        "lobby snapshot",
    )
    .await
    .expect("lobby snapshot arrives")
}

async fn setup_lobby(server: &TestServer, host: &mut Bot, guest: &mut Bot, rounds: u32) {
    host.send(create_lobby(rounds, 60, 3))
        .await
        .expect("create lobby");
    let snapshot = lobby_snapshot(host, 1).await;
    guest
        .send(ClientMessage::JoinLobby {
            target: LobbyRef::Id(snapshot.lobby_id),
        })
        .await
        .expect("join lobby");
    let _ = lobby_snapshot(host, 2).await;
    let _ = lobby_snapshot(guest, 2).await;
    host.send(ClientMessage::SetReady { ready: true })
        .await
        .expect("host ready");
    guest
        .send(ClientMessage::SetReady { ready: true })
        .await
        .expect("guest ready");
    host.read_until(|message| matches!(message, ServerMessage::LobbyState { snapshot } if snapshot.seats.iter().all(|seat| seat.ready)).then_some(()), READ_BOUND, "both ready").await.expect("host ready snapshot");
    guest.read_until(|message| matches!(message, ServerMessage::LobbyState { snapshot } if snapshot.seats.iter().all(|seat| seat.ready)).then_some(()), READ_BOUND, "both ready").await.expect("guest ready snapshot");
    host.send(ClientMessage::StartMatch)
        .await
        .expect("start match");
    let _ = server;
}

async fn round_start(bot: &mut Bot, index: u32) -> Vec<PlayerId> {
    bot.read_until(
        |message| match message {
            ServerMessage::RoundStarting {
                round_index,
                participants,
                ..
            } if *round_index == index => Some(participants.clone()),
            _ => None,
        },
        READ_BOUND,
        "RoundStarting",
    )
    .await
    .expect("round starts")
}

async fn round_scored(
    bot: &mut Bot,
    index: u32,
) -> (
    Vec<PlayerId>,
    Vec<superminigames_protocol::Placement>,
    Vec<superminigames_protocol::PlayerPoints>,
) {
    bot.read_until(
        |message| match message {
            ServerMessage::RoundScored {
                round_index,
                forfeit,
                placements,
                points,
                ..
            } if *round_index == index => {
                Some((forfeit.clone(), placements.clone(), points.clone()))
            }
            _ => None,
        },
        READ_BOUND,
        "RoundScored",
    )
    .await
    .expect("round score arrives")
}

// TEST: T-PRS-11
// REQ: PRS-6, PRS-7, PRO-14
#[sqlx::test(migrations = "../../migrations")]
async fn t_prs_11_disconnect_reconnect_updates_presence_and_resync(pool: PgPool) {
    let server = start_wire_server(pool, wire_game_after_two_ticks).await;
    let alice = account(&server, "alice").await;
    let bob = account(&server, "bob").await;
    let mut absent = connect(&server, alice).await;
    let mut survivor = connect(&server, bob).await;
    setup_lobby(&server, &mut absent, &mut survivor, 1).await;
    let _ = round_start(&mut absent, 0).await;
    let _ = round_start(&mut survivor, 0).await;
    let _ = absent.disconnect().await.expect("disconnect bot");

    survivor.read_until(|message| matches!(message, ServerMessage::PlayerStatus { player, status: PlayerStatus::Away } if *player == alice).then_some(()), READ_BOUND, "Away status").await.expect("opponent observes immediate Away");
    let fresh_ticket = ticket(&server, alice);
    let cert = support::resolve_path(&config_from_env().tls_cert);
    let mut rejoined = Bot::connect_with_cert(server.tls_addr, &fresh_ticket, &cert)
        .await
        .expect("reattach with fresh ticket");
    let ordered = rejoined.seen().to_vec();
    rejoined.read_until(|message| matches!(message, ServerMessage::PlayerStatus { player, status: PlayerStatus::Present } if *player == alice).then_some(()), READ_BOUND, "Present status").await.expect("reconnect reports Present");
    let frames = rejoined.seen();
    let idx = |matches: fn(&ServerMessage) -> bool| {
        frames
            .iter()
            .position(matches)
            .expect("expected resync frame")
    };
    assert!(
        idx(|m| matches!(m, ServerMessage::LobbyState { .. }))
            < idx(|m| matches!(m, ServerMessage::Resync { .. })),
        "PRO-14 LobbyState precedes Resync"
    );
    assert!(
        idx(|m| matches!(m, ServerMessage::Resync { .. }))
            < idx(|m| matches!(m, ServerMessage::ScoreUpdate { .. })),
        "PRO-14 Resync precedes ScoreUpdate"
    );
    assert!(
        idx(|m| matches!(m, ServerMessage::ScoreUpdate { .. }))
            < idx(|m| matches!(m, ServerMessage::PlayerStatus { .. })),
        "PRO-14 ScoreUpdate precedes PlayerStatus"
    );
    let _ = ordered;
    rejoined
        .send(game_input(&[MOVE]))
        .await
        .expect("in-grace round input is accepted");
    survivor
        .send(game_input(&[MOVE]))
        .await
        .expect("survivor input is accepted");
    let (_, _, _) = round_scored(&mut survivor, 0).await;
    server.shutdown().await;
}

// TEST: T-PRS-8
// REQ: PRS-6, PRS-7, PRO-8
#[sqlx::test(migrations = "../../migrations")]
async fn t_prs_8_after_grace_reconnect_cannot_input(pool: PgPool) {
    let server = start_wire_server(pool, wire_game_that_never_finishes).await;
    let alice = account(&server, "alice").await;
    let bob = account(&server, "bob").await;
    let mut dropped = connect(&server, alice).await;
    let mut survivor = connect(&server, bob).await;
    setup_lobby(&server, &mut dropped, &mut survivor, 1).await;
    let _ = round_start(&mut dropped, 0).await;
    let _ = round_start(&mut survivor, 0).await;
    let _ = dropped.disconnect().await.expect("drop connection");
    survivor.read_until(|m| matches!(m, ServerMessage::PlayerStatus { player, status: PlayerStatus::Away } if *player == alice).then_some(()), READ_BOUND, "Away").await.expect("Away is broadcast");

    tokio::time::sleep(Duration::from_secs(
        superminigames_protocol::RECONNECT_GRACE_SECS + 1,
    ))
    .await;
    let ticket = ticket(&server, alice);
    let cert = support::resolve_path(&config_from_env().tls_cert);
    let mut rejoined = Bot::connect_with_cert(server.tls_addr, &ticket, &cert)
        .await
        .expect("ticket reattaches after grace");
    rejoined
        .read_until(
            |m| matches!(m, ServerMessage::Resync { .. }).then_some(()),
            READ_BOUND,
            "Resync",
        )
        .await
        .expect("expired reconnect resync");
    // PRO-17: a refused input is a frame the server sends, not a send failure,
    // so the assertion is on the `Error { code }` the bot reads back.
    rejoined
        .send(game_input(&[MOVE]))
        .await
        .expect("PRO-1: the frame reaches the server");
    let error = rejoined
        .read_until(|_: &ServerMessage| None::<()>, READ_BOUND, "the refusal")
        .await
        .expect_err("a disqualified player's input is refused");
    assert_eq!(
        error.code(),
        Some(ErrorCode::PlayerLeftRound),
        "PRO-8 uses PlayerLeftRound, not InputRejected: {error}"
    );
    server.shutdown().await;
}

// TEST: T-PRS-6
// REQ: PRS-12, RND-14, PRO-7
#[sqlx::test(migrations = "../../migrations")]
async fn t_prs_6_absent_at_round_start_scores_forfeit(pool: PgPool) {
    let server = start_wire_server(pool, wire_game_after_two_ticks).await;
    let alice = account(&server, "alice").await;
    let bob = account(&server, "bob").await;
    let mut host = connect(&server, alice).await;
    let mut absent = connect(&server, bob).await;
    setup_lobby(&server, &mut host, &mut absent, 2).await;
    let first = round_start(&mut host, 0).await;
    let _ = round_start(&mut absent, 0).await;
    host.send(game_input(&[MOVE])).await.expect("host input");
    host.read_until(
        |m| matches!(m, ServerMessage::RoundScored { round_index: 0, .. }).then_some(()),
        READ_BOUND,
        "first round scored",
    )
    .await
    .expect("round 0 score");
    let _ = absent
        .disconnect()
        .await
        .expect("disconnect in round break after score");
    // RND-14: the forfeit round starts no game, so the first round-1 event is
    // its score rather than a `RoundStarting` frame.
    enum RoundOneFrame {
        Started,
        Scored {
            forfeit: Vec<PlayerId>,
            placements: Vec<superminigames_protocol::Placement>,
            points: Vec<superminigames_protocol::PlayerPoints>,
        },
    }
    let round_one = host
        .read_until(
            |message| match message {
                ServerMessage::RoundStarting { round_index: 1, .. } => Some(RoundOneFrame::Started),
                ServerMessage::RoundScored {
                    round_index: 1,
                    forfeit,
                    placements,
                    points,
                } => Some(RoundOneFrame::Scored {
                    forfeit: forfeit.clone(),
                    placements: placements.clone(),
                    points: points.clone(),
                }),
                _ => None,
            },
            READ_BOUND,
            "round 1 start or score",
        )
        .await
        .expect("round 1 starts or is scored");
    let (forfeit, placements, points) = match round_one {
        RoundOneFrame::Started => panic!("RND-14: forfeit round 1 must not start a game"),
        RoundOneFrame::Scored {
            forfeit,
            placements,
            points,
        } => (forfeit, placements, points),
    };
    assert!(
        forfeit.contains(&bob),
        "RND-14 and T-PRS-6 report the absent player in RoundScored.forfeit"
    );
    assert_eq!(
        placements
            .iter()
            .find(|p| p.player == alice)
            .map(|p| p.place),
        Some(1),
        "RND-14 present player ranks first"
    );
    assert_eq!(
        points.iter().find(|p| p.player == alice).map(|p| p.points),
        Some(12),
        "RND-14 awards 12 points"
    );
    assert_eq!(
        points.iter().find(|p| p.player == bob).map(|p| p.points),
        Some(0),
        "RND-14 awards the absent player zero points"
    );
    let _ = first;
    server.shutdown().await;
}

// TEST: T-LOB-13
// REQ: LOB-17, PRO-17
#[sqlx::test(migrations = "../../migrations")]
async fn t_lob_13_leave_forfeits_and_notifies_opponent(pool: PgPool) {
    let server = start_wire_server(pool, wire_game_after_one_tick).await;
    let alice = account(&server, "alice").await;
    let bob = account(&server, "bob").await;
    let mut leaver = connect(&server, alice).await;
    let mut opponent = connect(&server, bob).await;
    setup_lobby(&server, &mut leaver, &mut opponent, 1).await;
    let _ = round_start(&mut leaver, 0).await;
    let _ = round_start(&mut opponent, 0).await;
    leaver
        .send(ClientMessage::LeaveLobby)
        .await
        .expect("LeaveLobby reaches server");
    opponent
        .read_until(
            |m| matches!(m, ServerMessage::PlayerStatus { player, status: PlayerStatus::Removed } if *player == alice).then_some(()),
            READ_BOUND,
            "Removed status",
        )
        .await
        .expect("opponent sees immediate Removed status");
    // LOB-17, FIN-1: the round is scored before the match ends with the
    // remaining player first. Reading `LobbyClosed` first would consume the
    // `MatchFinished` behind it.
    opponent
        .read_until(
            |m| matches!(m, ServerMessage::RoundScored { round_index: 0, .. }).then_some(()),
            READ_BOUND,
            "RoundScored",
        )
        .await
        .expect("the leave-forfeit round is scored before the match result");
    opponent
        .read_until(
            |m| matches!(m, ServerMessage::MatchFinished { ranking } if ranking.iter().any(|r| r.player == bob && r.standing == Standing::InMatch)).then_some(()),
            READ_BOUND,
            "MatchFinished",
        )
        .await
        .expect("remaining player finishes first");
    opponent
        .read_until(
            |m| matches!(m, ServerMessage::LobbyClosed { .. }).then_some(()),
            READ_BOUND,
            "LobbyClosed",
        )
        .await
        .expect("opponent receives LobbyClosed");
    server.shutdown().await;
}
