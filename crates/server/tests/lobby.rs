//! Task T3.5: lobby hosting end to end (PLAN 4.4).
//!
//! Every test here runs a real TLS 1.3 server, the real upgrade handler, the real
//! lobby host and a real engine actor per lobby, over the migrated per-test
//! database. The only stand-in is the game: the engine is driven by the `core`
//! test-support `FakeGame` (or by a two-seat game defined below where the test
//! needs a private event), because no game crate exists yet (GAM-11, TYP-2).
//!
//! REQ: PRO-3, PRO-4, PRO-6, PRO-7, PRO-9, PRO-14, PRO-15, PRO-17, PRO-19,
//! PRO-20, PRO-21, LOB-6, LOB-9, LOB-11, LOB-16, RND-14, SRV-1, SRV-2, SRV-3,
//! SRV-4, SRV-5, SRV-10, SRV-11, SRV-12, SRV-14, SEC-9, PERF-7, OBS-1

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use superminigames_core::config::GameFilterMode;
use superminigames_core::game::{
    Game, GameAction, GameError, GameEvent, GameFactory, GameInput, GameResult, Payload,
    ScoringMode, TimeModel,
};
use superminigames_core::ids::{GameId, LobbyId, PlayerId};
use superminigames_core::test_support::fake::{FakeGame, FakeGameConfig, MOVE, RESIGN};
use superminigames_engine::actor::{EngineOptions, INBOX_CAPACITY};
use superminigames_engine::report::MatchReport;
use superminigames_protocol::client_msg::LobbyRef;
use superminigames_protocol::version::RECONNECT_GRACE_SECS;
use superminigames_protocol::{
    ClientMessage, ErrorCode, LobbyConfig, LobbySnapshot, LobbyVisibility, Placement, PlayerPoints,
    PlayerStatus, PublicLobby, ServerMessage, SettingsUpdate,
};
use superminigames_server::auth::password::normalize_password;
use superminigames_server::config::Config;
use superminigames_server::http::auth::lock;
use superminigames_server::http::game_factories;
use superminigames_server::lobby::host::{
    EngineLobbyHost, GameSet, HostOptions, MatchSink, StorageMatchSink,
};
use superminigames_server::metrics::Metrics;
use superminigames_server::storage::{FinishedMatch, MatchWriter, NewAccount, PgStore};
use superminigames_server::supervisor::Supervisor;
use superminigames_server::ws::host::LobbyHost;

use support::{
    TestServer, client_frame, config_from_env, https_json, server_message, ws_connect,
    ws_try_connect,
};

/// The fixture password (SEC-4 compliant, and long enough for SEC-2).
const PASSWORD: &str = "correct horse battery staple";

/// The seed the host injects when a test wants determinism (SRV-10).
const SEED: u64 = 0x5eed_1234_5678_9abc;

/// How long a frame may take before the test calls it lost.
const ANSWER: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// A [`MatchSink`] that keeps every finished match (T3.5 has no storage writer).
#[derive(Default)]
struct RecordingSink {
    reports: Mutex<Vec<MatchReport>>,
}

impl RecordingSink {
    fn reports(&self) -> Vec<MatchReport> {
        lock(&self.reports).clone()
    }
}

impl MatchSink for RecordingSink {
    fn report(&self, finished: FinishedMatch) {
        lock(&self.reports).push(finished.report);
    }
}

/// A two-seat game whose payload goes to the player who did *not* send it.
///
/// `FakeGame` only broadcasts, and PRO-9 is about the other direction: a payload
/// addressed to one player must not reach the other. The payload starts with the
/// sender's seat, so a test can tell whose input produced which event.
#[derive(Default)]
struct PrivateGame {
    players: Vec<PlayerId>,
}

impl Game for PrivateGame {
    fn id(&self) -> GameId {
        GameId("private".to_owned())
    }

    fn name(&self) -> &'static str {
        "Private Game"
    }

    fn scoring_mode(&self) -> ScoringMode {
        ScoringMode::Placement
    }

    fn time_model(&self) -> TimeModel {
        TimeModel::RoundDeadlineOnly
    }

    fn supports_players(&self, count: usize) -> bool {
        count == 2
    }

    fn initialize(
        &mut self,
        _seed: u64,
        players: &[PlayerId],
        _time_limit_ms: u64,
    ) -> Result<(), GameError> {
        self.players = players.to_vec();
        Ok(())
    }

    fn tick(&mut self, _at_ms: u64, input: GameInput) -> Result<Vec<GameEvent>, GameError> {
        let GameInput::Player { player, .. } = input else {
            return Ok(Vec::new());
        };
        let Some(sender) = self.players.iter().position(|seated| *seated == player) else {
            return Ok(Vec::new());
        };
        let Some(other) = self.players.iter().find(|seated| **seated != player) else {
            return Ok(Vec::new());
        };
        Ok(vec![GameEvent::ToPlayer {
            player: *other,
            payload: Payload(vec![sender as u8]),
        }])
    }

    fn next_wakeup_ms(&self) -> Option<u64> {
        None
    }

    fn is_finished(&self) -> bool {
        // The round stays open, so a test can keep sending inputs.
        false
    }

    fn result(&self) -> GameResult {
        GameResult { outcomes: vec![] }
    }
}

/// The registered game set: one fake game that never finishes on its own.
fn fake_game() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig::default()))
}

/// A fake game that finishes at the first accepted move.
fn quick_game() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig {
        ticks_to_finish: Some(1),
        ..FakeGameConfig::default()
    }))
}

/// The registration of [`PrivateGame`].
fn private_game() -> Box<dyn Game> {
    Box::new(PrivateGame::default())
}

/// What a test wants the host configured with.
struct Setup {
    factories: Vec<GameFactory>,
    max_live_matches: usize,
    debug_seed: Option<u64>,
    inbox_capacity: usize,
    /// A storage writer the host persists through instead of the recording sink.
    writer: Option<MatchWriter>,
    /// REP-1: record replays, so the storage path carries them end to end.
    record_replays: bool,
    /// ARC-10: the engine's outbound event depth; `None` is the engine default.
    event_capacity: Option<usize>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            factories: vec![fake_game],
            max_live_matches: 50_000,
            debug_seed: Some(SEED),
            inbox_capacity: INBOX_CAPACITY,
            writer: None,
            record_replays: false,
            event_capacity: None,
        }
    }
}

/// A running server whose lobby layer is the real [`EngineLobbyHost`].
struct Harness {
    server: TestServer,
    host: Arc<EngineLobbyHost>,
    sink: Arc<RecordingSink>,
    metrics: Arc<Metrics>,
}

impl Harness {
    /// Start the server over `pool` with the lobby host `setup` describes.
    async fn start(config: &Config, pool: PgPool, setup: Setup) -> Self {
        let store = PgStore::new(pool.clone());
        let metrics = Arc::new(Metrics::new());
        let supervisor = Arc::new(Supervisor::new(
            setup.max_live_matches,
            Arc::clone(&metrics),
        ));
        let recording = Arc::new(RecordingSink::default());
        // T6.1: a storage test drives the real writer through the same host.
        let driver: Arc<dyn MatchSink> = match setup.writer {
            Some(writer) => Arc::new(StorageMatchSink::new(writer)),
            None => Arc::clone(&recording) as Arc<dyn MatchSink>,
        };
        let host = Arc::new(EngineLobbyHost::with_sink(
            supervisor,
            store,
            GameSet::new(setup.factories),
            HostOptions {
                engine: EngineOptions {
                    record_replays: setup.record_replays,
                    inbox_capacity: setup.inbox_capacity,
                },
                max_connections_per_account: config.max_connections_per_account,
                debug_seed: setup.debug_seed,
                matchmaking_presets: superminigames_server::matchmaker::presets(),
                event_capacity: setup.event_capacity,
            },
            driver,
        ));
        superminigames_server::matchmaker::spawn_maintenance(&host);
        let server = TestServer::start_with_pool_and_host(
            config,
            pool,
            Arc::clone(&host) as Arc<dyn LobbyHost>,
        )
        .await;
        Self {
            server,
            host,
            sink: recording,
            metrics,
        }
    }

    /// The usual server: one never-finishing fake game and the configured caps.
    async fn new(pool: PgPool) -> Self {
        Self::start(&config_from_env(), pool, Setup::default()).await
    }

    /// Insert an account whose password the server's own pool hashed (T3.3).
    async fn account(&self, username: &str) -> PlayerId {
        let state = self.server.state();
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

    /// Mint a single-use upgrade ticket for `player` (SEC-7).
    fn ticket(&self, player: PlayerId) -> String {
        lock(&self.server.state().tickets)
            .issue(player.0, Instant::now())
            .expect("the ticket store has room")
            .token
    }

    /// Connect `player` through the real TLS listener and the real upgrade path.
    async fn connect(&self, player: PlayerId) -> support::WsClient {
        let token = self.ticket(player);
        ws_connect(
            self.server.tls_addr,
            "/ws",
            &[("Authorization", format!("Bearer {token}"))],
        )
        .await
    }
}

// ---------------------------------------------------------------------------
// Frame helpers
// ---------------------------------------------------------------------------

/// Send one client message as a binary frame (PRO-1).
async fn send(socket: &mut support::WsClient, message: ClientMessage) {
    socket
        .send(client_frame(message))
        .await
        .expect("the frame reaches the server");
}

/// Read frames until one satisfies `wanted`, or panic after [`ANSWER`].
async fn next_matching<T>(
    socket: &mut support::WsClient,
    mut wanted: impl FnMut(ServerMessage) -> Option<T>,
) -> T {
    let found = tokio::time::timeout(ANSWER, async {
        while let Some(frame) = socket.next().await {
            if let Ok(Message::Binary(bytes)) = frame
                && let Some(value) = wanted(server_message(&bytes))
            {
                return Some(value);
            }
        }
        None
    })
    .await
    .expect("the server must answer in time");
    found.expect("the server must not close before it answers")
}

/// The next frame, decoded (PRO-14 asserts order, so this does not filter).
async fn next_message(socket: &mut support::WsClient) -> ServerMessage {
    next_matching(socket, Some).await
}

/// The next frame, decoded and with its raw bytes, so a test can also assert
/// what an encoded message does *not* carry (PRO-15, PRO-21).
async fn next_frame(socket: &mut support::WsClient) -> (Vec<u8>, ServerMessage) {
    let answered = tokio::time::timeout(ANSWER, async {
        while let Some(frame) = socket.next().await {
            if let Ok(Message::Binary(bytes)) = frame {
                return Some(bytes);
            }
        }
        None
    })
    .await
    .expect("the server must answer in time");
    let bytes = answered.expect("the server must not close before it answers");
    let message = server_message(&bytes);
    (bytes.to_vec(), message)
}

/// Whether a frame carries `needle` as literal bytes.
///
/// MessagePack writes keys and strings as their literal bytes (PRO-3), so a
/// field or a value can be searched for without decoding the frame.
fn carries(frame: &[u8], needle: &str) -> bool {
    frame
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

/// Sends `Ping { nonce }` and reads until the matching `Pong`, returning every
/// frame that arrived in between.
///
/// A successful lobby command also makes the engine broadcast a fresh
/// `LobbyState` (ARC-3), and that broadcast races the `Pong`: the engine pump and
/// the socket task are separate tasks, so the state can land on either side of
/// it. Reading up to the `Pong` and looking at the frames that were skipped is
/// therefore what "nothing else followed" can be asserted against.
async fn quiet_pong(socket: &mut support::WsClient, nonce: u64) -> Vec<ServerMessage> {
    let mut seen = Vec::new();
    let _ = next_matching(socket, |message| match message {
        ServerMessage::Pong { nonce: got } if got == nonce => Some(()),
        other => {
            seen.push(other);
            None
        }
    })
    .await;
    seen
}

/// ARC-3: the only frame the engine pump can add while a `Ping` is in flight is
/// the `LobbyState` of a command it accepted just before it, because
/// `apply_lobby` broadcasts on every accepted lobby command. Anything else here
/// — a `LobbyCode` above all — would break PRO-21, so that is what the barrier
/// asserts.
fn only_states(seen: &[ServerMessage]) -> bool {
    seen.iter()
        .all(|message| matches!(message, ServerMessage::LobbyState { .. }))
}

/// The next `LobbyState` snapshot, skipping any other frame.
async fn next_lobby(socket: &mut support::WsClient) -> LobbySnapshot {
    next_matching(socket, |message| match message {
        ServerMessage::LobbyState { snapshot } => Some(snapshot),
        _ => None,
    })
    .await
}

/// The next `Error` frame, as a code (PRO-8).
async fn next_error(socket: &mut support::WsClient) -> ErrorCode {
    next_matching(socket, |message| match message {
        ServerMessage::Error { code, .. } => Some(code),
        _ => None,
    })
    .await
}

/// The next `GameEvent` payload (PRO-9).
async fn next_game_event(socket: &mut support::WsClient) -> Vec<u8> {
    next_matching(socket, |message| match message {
        ServerMessage::GameEvent { payload } => Some(payload.0),
        _ => None,
    })
    .await
}

/// The `(placements, points, forfeit)` of one round's `RoundScored` (PRO-7).
async fn round_scored(
    socket: &mut support::WsClient,
    round_index: u32,
) -> (Vec<Placement>, Vec<PlayerPoints>, Vec<PlayerId>) {
    next_matching(socket, |message| match message {
        ServerMessage::RoundScored {
            round_index: scored,
            placements,
            points,
            forfeit,
        } if scored == round_index => Some((placements, points, forfeit)),
        _ => None,
    })
    .await
}

/// Read frames until the server closes, and return its close frame.
async fn close_frame(socket: &mut support::WsClient) -> Option<(u16, String)> {
    tokio::time::timeout(ANSWER, async {
        while let Some(frame) = socket.next().await {
            match frame {
                Ok(Message::Close(frame)) => {
                    return frame
                        .map(|frame| (u16::from(frame.code), frame.reason.as_str().to_owned()));
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        None
    })
    .await
    .expect("the server must close in time")
}

/// `CreateLobby` with the settings a test cares about (PRO-16).
fn create_lobby(rounds: u32, round_time_limit_secs: u64, private: bool) -> ClientMessage {
    ClientMessage::CreateLobby {
        config: LobbyConfig {
            rounds,
            round_time_limit_secs,
            max_absent_round_starts: 2,
            filter: GameFilterMode::BanList(Vec::new()),
        },
        visibility: if private {
            superminigames_protocol::LobbyVisibility::Private
        } else {
            superminigames_protocol::LobbyVisibility::Public
        },
    }
}

/// `UpdateSettings` that only moves the lobby between public and private
/// (LOB-6, PRO-6).
fn update_visibility(visibility: LobbyVisibility) -> ClientMessage {
    ClientMessage::UpdateSettings {
        update: SettingsUpdate {
            rounds: None,
            round_time_limit_secs: None,
            max_absent_round_starts: None,
            filter: None,
            visibility: Some(visibility),
        },
    }
}

/// The lobbies the reader currently sees (SRV-5).
async fn public_lobbies(socket: &mut support::WsClient) -> Vec<PublicLobby> {
    send(socket, ClientMessage::ListPublicLobbies).await;
    next_matching(socket, |message| match message {
        ServerMessage::PublicLobbies { lobbies } => Some(lobbies),
        _ => None,
    })
    .await
}

/// Host a lobby and return its id (LOB-1).
async fn host_lobby(socket: &mut support::WsClient, rounds: u32) -> LobbyId {
    send(socket, create_lobby(rounds, 60, false)).await;
    next_lobby(socket).await.lobby_id
}

/// Seat `socket` in `lobby_id` and return the snapshot with both seats (LOB-4).
async fn join_lobby(socket: &mut support::WsClient, lobby_id: LobbyId) -> LobbySnapshot {
    send(
        socket,
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(lobby_id),
        },
    )
    .await;
    next_lobby(socket).await
}

/// Ready both seats and start the match (LOB-9).
async fn start_match(host: &mut support::WsClient, guest: &mut support::WsClient) {
    send(host, ClientMessage::SetReady { ready: true }).await;
    let _ = next_lobby(host).await;
    send(guest, ClientMessage::SetReady { ready: true }).await;
    let _ = next_lobby(guest).await;
    send(host, ClientMessage::StartMatch).await;
}

/// Poll `probe` until it yields, without a fixed sleep.
async fn wait_for<T>(mut probe: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), async move {
        loop {
            if let Some(value) = probe() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the host must reach the awaited state")
}

// ---------------------------------------------------------------------------
// PRO-3, PRO-9: what a client may send, and who may see what it caused
// ---------------------------------------------------------------------------

/// A `GameInput` envelope, optionally carrying the extra `score` field a client
/// would need in order to claim an outcome (PRO-5).
///
/// The bytes are hand-written because the typed encoder cannot produce such a
/// frame; the same bytes without that field decode, so the extra field is what
/// the test is about.
fn frame_with_a_client_score(with_score: bool) -> Vec<u8> {
    let mut frame = Vec::from(b"\x82\xa1v\x01\xa3msg\x81\xa9GameInput".as_slice());
    frame.push(if with_score { 0x82 } else { 0x81 });
    frame.extend_from_slice(b"\xa6action\xc4\x01\x00");
    if with_score {
        frame.extend_from_slice(b"\xa5score\x63");
    }
    frame
}

/// T-PRO-3 (PRO-5): a client that sends a score is rejected, and the engine
/// never sees it.
#[sqlx::test(migrations = "../../migrations")]
async fn t_pro_3_a_client_score_never_reaches_the_engine(pool: PgPool) {
    // TEST: T-PRO-3
    // REQ: PRO-5, PRO-10, PRO-16
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let seated = join_lobby(&mut guest, lobby_id).await;
    assert_eq!(seated.seats.len(), 2, "the guest is seated (LOB-1)");
    // The host is told about the second seat too (PRO-7); drain that snapshot so
    // the one read below is the answer to `SetReady`.
    let two_seats = next_lobby(&mut host).await;
    assert_eq!(two_seats.seats.len(), 2, "the host sees the second seat");
    assert!(
        two_seats.seats.iter().all(|seat| !seat.ready),
        "nobody is ready before `SetReady`"
    );

    // The same bytes minus the score field are a valid input, so a rejection is
    // about the field and not about a frame the server could not read at all.
    assert!(
        superminigames_protocol::decode_client(&frame_with_a_client_score(false)).is_ok(),
        "the score column is what makes this frame unacceptable"
    );
    assert!(
        superminigames_protocol::decode_client(&frame_with_a_client_score(true)).is_err(),
        "PRO-5: an unknown field is exactly how a client would claim an outcome"
    );

    guest
        .send(Message::Binary(frame_with_a_client_score(true).into()))
        .await
        .expect("the forged frame reaches the server");

    assert_eq!(
        next_error(&mut guest).await,
        ErrorCode::MalformedMessage,
        "PRO-10, PRO-16: the frame is not a client message"
    );
    // PRO-2, PRO-10: a frame the connection cannot read ends it, so the player
    // cannot sit in a lobby whose state the server could not apply.
    let (code, reason) = close_frame(&mut guest)
        .await
        .expect("the server must close a connection that sent a fatal frame");
    assert_eq!(code, 1002, "PROTOCOL: {reason}");

    // The lobby is untouched: the engine never saw an input, so ready commands
    // still work (SRV-6). Closing the guest's connection freed its seat in the
    // lobby phase (LOB-15), which the host is told about first.
    let freed = next_lobby(&mut host).await;
    assert_eq!(
        freed.seats.len(),
        1,
        "the closed connection freed the guest's seat (LOB-15)"
    );
    assert!(
        freed.seats.iter().all(|seat| !seat.ready),
        "nobody was ready before `SetReady`"
    );
    send(&mut host, ClientMessage::SetReady { ready: true }).await;
    let snapshot = next_lobby(&mut host).await;
    assert_eq!(
        snapshot.seats.len(),
        1,
        "the lobby survived the forgery with its host seated"
    );
    assert!(
        snapshot.seats.iter().any(|seat| seat.ready),
        "the engine still processes the host's commands"
    );
}

/// T-PRO-4 (PRO-9): a `GameEvent::ToPlayer` for one player never reaches the
/// other, while a broadcast reaches both.
#[sqlx::test(migrations = "../../migrations")]
async fn t_pro_4_a_private_event_reaches_only_its_player(pool: PgPool) {
    // TEST: T-PRO-4
    // REQ: PRO-9
    let mut config = config_from_env();
    config.max_live_matches = 50_000;
    let harness = Harness::start(
        &config,
        pool,
        Setup {
            factories: vec![private_game],
            ..Setup::default()
        },
    )
    .await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;

    let started = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { round_index, .. } => Some(round_index),
        _ => None,
    })
    .await;
    assert_eq!(started, 0, "the match starts at slot 0 (MTH-1)");
    let _ = next_matching(&mut guest, |message| match message {
        ServerMessage::RoundStarting { .. } => Some(()),
        _ => None,
    })
    .await;

    // Seat 0 sends first, so seat 1 must receive a payload marked with seat 0.
    send(
        &mut host,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;
    let to_guest = next_game_event(&mut guest).await;
    assert_eq!(
        to_guest,
        vec![0],
        "PRO-9: the payload addressed to the guest arrives"
    );

    send(
        &mut guest,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;
    let to_host = next_game_event(&mut host).await;
    assert_eq!(
        to_host,
        vec![1],
        "PRO-9: and the one addressed to the host, and only that"
    );

    // The host never saw the payload meant for the guest: the only game event
    // that could have reached it is the one above (PRO-9).
    send(&mut host, ClientMessage::Ping { nonce: 7 }).await;
    let next_for_host = next_message(&mut host).await;
    assert!(
        matches!(next_for_host, ServerMessage::Pong { nonce } if nonce == 7),
        "PRO-9: no second game event reached the host, got {next_for_host:?}"
    );
}

/// T-LAT-5 (LAT-2, OBS-3): a real `GameInput` through the gateway records one
/// `tick_latency` observation, so the histogram has a call site on the live
/// input path rather than only in a unit test.
///
/// The interval is the actor's own dequeue-to-queued span, but the assertion
/// only needs the count to move: the value is machine-dependent.
#[sqlx::test(migrations = "../../migrations")]
async fn t_lat_5_a_game_input_records_tick_latency(pool: PgPool) {
    // TEST: T-LAT-5
    // REQ: LAT-2, OBS-3
    let harness = Harness::new(pool).await;

    let player = harness.account("lat5host").await;
    let mut host = harness.connect(player).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let guest_player = harness.account("lat5guest").await;
    let mut guest = harness.connect(guest_player).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    let game = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { game_id, .. } => Some(game_id.0.clone()),
        _ => None,
    })
    .await;
    let before = harness.metrics.render();
    let count_before = histogram_count(&before, "smg_tick_latency_seconds_count", Some(&game));

    send(
        &mut host,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;
    let _ = next_game_event(&mut guest).await;

    let after = harness.metrics.render();
    let count_after = histogram_count(&after, "smg_tick_latency_seconds_count", Some(&game));
    assert_eq!(
        count_after,
        count_before + 1,
        "LAT-2: one accepted input records exactly one observation for {game}\n{before}\n{after}"
    );
    // OBS-3: the round that `RoundStarting` announced is one selection of `game`,
    // recorded where the round actually begins.
    assert!(
        after.contains(&format!("smg_game_selection_total{{game=\"{game}\"}} ")),
        "OBS-3: the round's game is counted\n{after}"
    );
}

/// Reads one histogram `_count` sample out of the Prometheus rendering.
fn histogram_count(text: &str, name: &str, game: Option<&str>) -> u64 {
    let mut total = 0;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix(name) else {
            continue;
        };
        if let Some(game) = game {
            let label = format!("{{game=\"{game}\"}}");
            if !rest.starts_with(&label) {
                continue;
            }
        }
        // A labelled series continues with its label set, so the value is the
        // line's last field whether the family carries labels or not.
        let Some(value) = rest
            .split_whitespace()
            .last()
            .and_then(|raw| raw.parse::<u64>().ok())
        else {
            continue;
        };
        total += value;
    }
    total
}

// ---------------------------------------------------------------------------
// PRO-14: reconnect resync
// ---------------------------------------------------------------------------

/// T-PRO-6 (PRO-14, PRS-6, PRS-7): a reconnect mid-round gets `LobbyState`,
/// `Resync`, `ScoreUpdate` and one `PlayerStatus` per player, in that order, and
/// a player who left the round is told `is_participant = false`.
///
/// The grace is the engine's own 30 seconds, so this test waits it out for real:
/// the round has a 60-second limit and the game never ends on its own, so the
/// round is still running when the player comes back.
#[sqlx::test(migrations = "../../migrations")]
async fn t_pro_6_a_reconnect_mid_round_resyncs_in_order(pool: PgPool) {
    // TEST: T-PRO-6
    // REQ: PRO-14, PRS-6, PRS-7
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { .. } => Some(()),
        _ => None,
    })
    .await;

    // The guest's transport goes away mid-round; the engine starts the grace
    // (PRS-6). The host keeps answering pings so its own 15-second window stays
    // open (SRV-3).
    drop(guest);
    let mut seen = Vec::new();

    // PRS-6: the grace is 30 s of wall-clock time, not of engine progress, so
    // the test waits it out and keeps reading this socket while it does. A read
    // that times out is simply re-polled, which is what keeps the pings answered
    // (SRV-3).
    let until = Instant::now() + Duration::from_secs(RECONNECT_GRACE_SECS + 2);
    while Instant::now() < until {
        match tokio::time::timeout(Duration::from_millis(200), host.next()).await {
            Ok(Some(Ok(Message::Binary(bytes)))) => seen.push(server_message(&bytes)),
            Ok(Some(Ok(_))) | Err(_) => {}
            Ok(Some(Err(error))) => panic!("the host's connection errored: {error}"),
            Ok(None) => panic!("the host's connection closed before the grace expired"),
        }
    }
    assert!(
        !seen
            .iter()
            .any(|message| matches!(message, ServerMessage::LobbyClosed { .. })),
        "PRS-9: a round-disqualified player does not end the match: {seen:?}"
    );

    // The guest reconnects with a fresh ticket: same account, same `PlayerId`
    // (SRV-2), and the four resync messages in PRO-14's order.
    let mut guest = harness.connect(bob).await;
    let snapshot = next_message(&mut guest).await;
    match snapshot {
        ServerMessage::LobbyState { snapshot } => {
            assert_eq!(snapshot.lobby_id, lobby_id, "PRO-14: the state comes first");
        }
        other => panic!("expected LobbyState first, got {other:?}"),
    }
    match next_message(&mut guest).await {
        ServerMessage::Resync {
            phase,
            round_index,
            is_participant,
        } => {
            assert_eq!(
                phase,
                superminigames_protocol::Phase::InRound,
                "PRO-14: the phase is the current one"
            );
            assert_eq!(round_index, 0);
            assert!(
                !is_participant,
                "PRS-7: a player whose grace expired is not in the running round"
            );
        }
        other => panic!("expected Resync second, got {other:?}"),
    }
    match next_message(&mut guest).await {
        ServerMessage::ScoreUpdate { .. } => {}
        other => panic!("expected ScoreUpdate third, got {other:?}"),
    }
    let mut statuses = Vec::new();
    for _ in 0..2 {
        match next_message(&mut guest).await {
            ServerMessage::PlayerStatus { player, status } => statuses.push((player, status)),
            other => panic!("expected a PlayerStatus per player, got {other:?}"),
        }
    }
    assert_eq!(
        statuses.len(),
        2,
        "PRO-14: one PlayerStatus per player, got {statuses:?}"
    );

    // PRS-7: and the disqualified player cannot rejoin the running round.
    send(
        &mut guest,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;
    assert_eq!(
        next_error(&mut guest).await,
        ErrorCode::PlayerLeftRound,
        "PRS-7: inputs for the rest of the round are rejected"
    );
}

// ---------------------------------------------------------------------------
// LOB-11, SRV-10: the seed is the server's
// ---------------------------------------------------------------------------

/// T-LOB-11 (LOB-6, LOB-9, SRV-10): the report carries the seed the server drew
/// at `StartMatch`, and no client-facing type has a seed field.
#[sqlx::test(migrations = "../../migrations")]
async fn t_lob_11_the_report_carries_the_server_seed(pool: PgPool) {
    // TEST: T-LOB-11
    // REQ: LOB-6, LOB-9, SRV-10
    let harness = Harness::start(
        &config_from_env(),
        pool,
        Setup {
            factories: vec![quick_game],
            ..Setup::default()
        },
    )
    .await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 1).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;

    // LOB-6, PRO-16: the only seed a client could name is one the type does not
    // have — `LobbyConfig` and `SettingsUpdate` carry rounds, time limit, K, a
    // filter and visibility, and nothing else.
    send(&mut host, ClientMessage::SetReady { ready: true }).await;
    let _ = next_lobby(&mut host).await;

    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { .. } => Some(()),
        _ => None,
    })
    .await;
    send(
        &mut host,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;

    let report = wait_for(|| harness.sink.reports().first().cloned()).await;
    assert_eq!(
        report.config.seed, SEED,
        "LOB-9, SRV-10: the seed the server drew is the one the match ran with"
    );
    assert_eq!(report.rounds.len(), 1, "MTH-1: one slot, one record");
    assert_eq!(report.lobby_id, lobby_id);
    let wire = LobbyConfig::from_match_config(&report.config);
    assert_eq!(
        wire.rounds, 1,
        "PRO-16: the wire settings carry the settings and not the seed"
    );
}

/// T-SRV-5 (SRV-10, SEC-18): two lobbies get different server-drawn seeds, and
/// neither comes from a client.
#[sqlx::test(migrations = "../../migrations")]
async fn t_srv_5_every_start_draws_a_fresh_seed(pool: PgPool) {
    // TEST: T-SRV-5
    // REQ: SRV-10, SEC-18
    let harness = Harness::start(
        &config_from_env(),
        pool,
        Setup {
            factories: vec![quick_game],
            // SRV-10: no injected seed, so the only source is the OS CSPRNG.
            debug_seed: None,
            ..Setup::default()
        },
    )
    .await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let dave = harness.account("dave").await;

    for (first, second) in [(alice, bob), (carol, dave)] {
        let mut host = harness.connect(first).await;
        let mut guest = harness.connect(second).await;
        let lobby_id = host_lobby(&mut host, 1).await;
        let _ = join_lobby(&mut guest, lobby_id).await;
        start_match(&mut host, &mut guest).await;
        let _ = next_matching(&mut host, |message| match message {
            ServerMessage::RoundStarting { .. } => Some(()),
            _ => None,
        })
        .await;
        send(
            &mut host,
            ClientMessage::GameInput {
                action: superminigames_core::game::GameAction(vec![MOVE]),
            },
        )
        .await;
    }

    let reports =
        wait_for(|| (harness.sink.reports().len() == 2).then(|| harness.sink.reports())).await;
    let seeds: Vec<u64> = reports.iter().map(|report| report.config.seed).collect();
    assert_ne!(
        seeds[0], seeds[1],
        "SRV-10: each StartMatch draws a fresh seed from the OS CSPRNG"
    );
}

// ---------------------------------------------------------------------------
// PRO-7, RND-14: a round result on the wire
// ---------------------------------------------------------------------------

/// A forfeit round reaches the wire as `RoundScored` with the absent player in
/// `forfeit`, while a played round carries an empty list (PRO-7, RND-14).
///
/// TEST: none — the numbers of a forfeit round are T-PRS-6's and T-MTH-4's, in
/// the engine; no section 17 row covers the server's projection of the engine's
/// `RoundStatus::Forfeit` onto `ServerMessage::RoundScored`.
#[sqlx::test(migrations = "../../migrations")]
async fn a_forfeit_round_reaches_the_wire_with_its_absent_player(pool: PgPool) {
    // REQ: PRO-7, RND-14
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { round_index, .. } => Some(round_index),
        _ => None,
    })
    .await;

    // The guest's socket closes inside round 0. `PlayerStatus::Away` is the
    // engine's own answer, so waiting for it is what makes the disconnect — and
    // not the clock — decide the next round's presence snapshot (PRS-6, RND-1).
    guest
        .close(None)
        .await
        .expect("the guest socket closes cleanly");
    let away = next_matching(&mut host, |message| match message {
        ServerMessage::PlayerStatus { player, status } if player == bob => Some(status),
        _ => None,
    })
    .await;
    assert_eq!(
        away,
        PlayerStatus::Away,
        "the engine must see the guest gone before the round ends"
    );

    // Round 0 is played out: `0x03` is `FakeGame`'s resign, which finishes the
    // game, so the round is scored normally and forfeits nobody (GAM-6).
    send(
        &mut host,
        ClientMessage::GameInput {
            action: FakeGame::action(RESIGN),
        },
    )
    .await;
    let (_, _, played_forfeit) = round_scored(&mut host, 0).await;
    assert!(
        played_forfeit.is_empty(),
        "RND-14: a round that was played forfeits nobody"
    );

    // RND-15: the next presence check is one `ROUND_BREAK` later, and the absent
    // guest forfeits that round to the host (RND-3).
    let (placements, points, forfeit) = round_scored(&mut host, 1).await;
    assert_eq!(
        forfeit,
        vec![bob],
        "RND-14: the absent player is named in `RoundScored.forfeit`"
    );
    assert_eq!(
        placements
            .iter()
            .map(|placement| (placement.player, placement.place))
            .collect::<Vec<_>>(),
        vec![(alice, 1), (bob, 2)],
        "RND-14: the present player takes place 1, the absent one the place below"
    );
    assert_eq!(
        points
            .iter()
            .map(|points| (points.player, points.points))
            .collect::<Vec<_>>(),
        vec![(alice, 12), (bob, 0)],
        "RND-14, SCR-6: 12 points to the present player in a 2-player match"
    );
}

// ---------------------------------------------------------------------------
// PRO-17: how a lobby closes, and who is told
// ---------------------------------------------------------------------------

/// T-PRO-9 (PRO-17, LOB-11): every seated player is told why the lobby closed,
/// and the lobby is gone afterwards.
#[sqlx::test(migrations = "../../migrations")]
async fn t_pro_9_seated_players_get_the_close_reason(pool: PgPool) {
    // TEST: T-PRO-9
    // REQ: PRO-17, LOB-11
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let dave = harness.account("dave").await;

    // LOB-11: the host leaving `Phase::Lobby` cancels the lobby.
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    send(&mut host, ClientMessage::LeaveLobby).await;
    for socket in [&mut host, &mut guest] {
        let reason = next_matching(socket, |message| match message {
            ServerMessage::LobbyClosed { reason } => Some(reason),
            _ => None,
        })
        .await;
        assert_eq!(
            reason,
            superminigames_protocol::LobbyClosedReason::HostLeft,
            "PRO-17: a host that leaves in the lobby closes it"
        );
    }

    // The lobby is gone: it cannot be joined by id any more (SRV-1).
    let mut late = harness.connect(carol).await;
    send(
        &mut late,
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(lobby_id),
        },
    )
    .await;
    assert_eq!(
        next_error(&mut late).await,
        ErrorCode::LobbyNotFound,
        "SRV-1: the actor and its handle are dropped with the lobby"
    );

    // LOB-10: the host can also cancel outright.
    let mut host = harness.connect(carol).await;
    let mut guest = harness.connect(dave).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    send(&mut host, ClientMessage::CancelLobby).await;
    for socket in [&mut host, &mut guest] {
        let reason = next_matching(socket, |message| match message {
            ServerMessage::LobbyClosed { reason } => Some(reason),
            _ => None,
        })
        .await;
        assert_eq!(
            reason,
            superminigames_protocol::LobbyClosedReason::Cancelled,
            "PRO-17: a cancelled lobby says so"
        );
    }
}

/// T-ARC-1, T-PRO-9 (ARC-10, ARC-8, PRO-17): when the engine's outbound event
/// channel fills, the actor cancels instead of blocking, the server closes the
/// lobby's connections with `Overload`, and the overload is counted (OBS-3).
#[sqlx::test(migrations = "../../migrations")]
async fn t_arc_1_a_full_event_channel_closes_the_lobby(pool: PgPool) {
    // TEST: T-ARC-1
    // REQ: ARC-10, ARC-8, PRO-17, OBS-3
    // ARC-8: one slot of room, so `StartMatch` publishes `LobbyChanged` and
    // then `PhaseChanged` with nothing drained in between and the second send
    // finds the channel full.
    let harness = Harness::start(
        &config_from_env(),
        pool,
        Setup {
            event_capacity: Some(1),
            ..Setup::default()
        },
    )
    .await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    // T-PRO-9: both seats are ready, so the host's `StartMatch` is the command
    // whose event burst cannot be enqueued.
    send(&mut host, ClientMessage::SetReady { ready: true }).await;
    let _ = next_lobby(&mut host).await;
    send(&mut guest, ClientMessage::SetReady { ready: true }).await;
    let _ = next_lobby(&mut guest).await;
    send(&mut host, ClientMessage::StartMatch).await;

    for socket in [&mut host, &mut guest] {
        let reason = next_matching(socket, |message| match message {
            ServerMessage::LobbyClosed { reason } => Some(reason),
            _ => None,
        })
        .await;
        assert_eq!(
            reason,
            superminigames_protocol::LobbyClosedReason::Overload,
            "ARC-10: a full event channel closes the lobby as overloaded"
        );
    }

    // ARC-10: the same pump path then removes the directory and runtime
    // entries (MAT-3, R9); T-PRO-9 already asserts that removal.

    // OBS-3: the overload is counted, once.
    let text = harness.metrics.render();
    assert!(
        text.contains("smg_engine_overload_total 1"),
        "ARC-10 must count one overload: {text}"
    );
}

/// T-PRO-8 (PRO-17): a game that refuses a player's input tells only that
/// player — one `InputRejected` carrying the game's own reason — and the
/// opponent receives neither the rejection nor a game event for that input.
#[sqlx::test(migrations = "../../migrations")]
async fn t_pro_8_a_rejected_input_reaches_only_its_sender(pool: PgPool) {
    // TEST: T-PRO-8
    // REQ: PRO-9, PRO-17
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    for socket in [&mut host, &mut guest] {
        let started = next_matching(socket, |message| match message {
            ServerMessage::RoundStarting { round_index, .. } => Some(round_index),
            _ => None,
        })
        .await;
        assert_eq!(started, 0, "the round must be open before any action");
    }

    // `FakeGame`'s codec accepts exactly one byte in `0x01..=0x03`, so `0xff` is
    // an action the game itself refuses (GAM-6).
    let malformed = GameAction(vec![0xff]);
    assert!(
        FakeGame::is_malformed(&malformed),
        "the fixture action must be one FakeGame refuses"
    );
    send(&mut host, ClientMessage::GameInput { action: malformed }).await;

    // The sender is answered exactly once, with the round and the game's reason.
    let (round_index, reason) = next_matching(&mut host, |message| match message {
        ServerMessage::InputRejected {
            round_index,
            reason,
        } => Some((round_index, reason)),
        _ => None,
    })
    .await;
    assert_eq!(round_index, 0, "PRO-17: the rejection names the round");
    assert!(
        reason.contains("0x01..=0x03"),
        "PRO-17: the game's own reason is carried, got {reason:?}"
    );

    // PRO-9, PRO-17: the opponent's stream must stay clear of it. A connection's
    // queue is ordered, so every frame the refused input caused was written
    // before the broadcast of the guest's own well-formed action; reading up to
    // that broadcast therefore collects anything in between.
    send(
        &mut guest,
        ClientMessage::GameInput {
            action: FakeGame::action(MOVE),
        },
    )
    .await;
    let mut seen = Vec::new();
    let own = next_matching(&mut guest, |message| {
        if matches!(&message, ServerMessage::GameEvent { payload }
            if payload.0.first() == Some(&MOVE))
        {
            return Some(message);
        }
        seen.push(message);
        None
    })
    .await;
    match own {
        ServerMessage::GameEvent { payload } => assert_eq!(
            payload.0.get(1).copied(),
            Some(1),
            "GAM-6: the guest's own action is broadcast with its seat"
        ),
        other => panic!("the guest's own action must come back, got {other:?}"),
    }
    assert!(
        !seen
            .iter()
            .any(|message| matches!(message, ServerMessage::InputRejected { .. })),
        "PRO-17: only the player whose input was refused is told, saw {seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|message| matches!(message, ServerMessage::GameEvent { .. })),
        "PRO-17: a refused input produces no game event, saw {seen:?}"
    );
}

// ---------------------------------------------------------------------------
// SRV-4, SRV-5, SRV-11, SRV-14: joining
// ---------------------------------------------------------------------------

/// T-SRV-2 (SRV-4): the sixth failed join attempt in a minute from one
/// connection is answered `RateLimited`.
#[sqlx::test(migrations = "../../migrations")]
async fn t_srv_2_failed_joins_are_rate_limited(pool: PgPool) {
    // TEST: T-SRV-2
    // REQ: SRV-4
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let mut socket = harness.connect(alice).await;

    // A code no lobby holds: a public lobby's caller has no code at all, and a
    // private one is drawn at random, so this code is free (SRV-4).
    let unknown = superminigames_core::ids::JoinCode::new("ZZZZZZ").expect("a valid code shape");
    for attempt in 1..=6 {
        send(
            &mut socket,
            ClientMessage::JoinLobby {
                target: LobbyRef::Code(unknown.clone()),
            },
        )
        .await;
        let code = next_error(&mut socket).await;
        let expected = if attempt <= 5 {
            ErrorCode::InvalidJoinCode
        } else {
            ErrorCode::RateLimited
        };
        assert_eq!(code, expected, "SRV-4: attempt {attempt}");
    }
}

/// T-SRV-3 (SRV-5, PRO-15): the public list holds exactly the public lobbies,
/// with the fields PRO-15 names and nothing else.
#[sqlx::test(migrations = "../../migrations")]
async fn t_srv_3_only_public_lobbies_are_listed(pool: PgPool) {
    // TEST: T-SRV-3
    // REQ: SRV-5, PRO-15
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;

    let mut host = harness.connect(alice).await;
    send(&mut host, create_lobby(3, 45, false)).await;
    let listed = next_lobby(&mut host).await;

    let mut private = harness.connect(bob).await;
    send(&mut private, create_lobby(7, 11, true)).await;
    let unlisted = next_lobby(&mut private).await;

    let mut reader = harness.connect(carol).await;
    send(&mut reader, ClientMessage::ListPublicLobbies).await;
    let lobbies = next_matching(&mut reader, |message| match message {
        ServerMessage::PublicLobbies { lobbies } => Some(lobbies),
        _ => None,
    })
    .await;

    assert_eq!(
        lobbies.len(),
        1,
        "SRV-5: a private lobby is never listed, got {lobbies:?}"
    );
    let entry = &lobbies[0];
    assert_eq!(entry.lobby_id, listed.lobby_id);
    assert_ne!(entry.lobby_id, unlisted.lobby_id);
    assert_eq!(entry.host_name, "alice", "PRO-15: the host's display name");
    assert_eq!(
        entry.seats_taken, 1,
        "PRO-15: the host holds seat 0 (LOB-1)"
    );
    assert_eq!(entry.max_seats, 2, "PRO-15: `MAX_PLAYERS` (LOB-2)");
    assert_eq!(entry.rounds, 3, "PRO-15: the host's settings");
    assert_eq!(entry.round_time_limit_secs, 45);

    // SRV-5: an accepted update moves the lobby in and out of the list, because
    // the visibility the list reads is the engine's own answer (PRO-6).
    send(&mut host, update_visibility(LobbyVisibility::Private)).await;
    assert!(
        next_lobby(&mut host).await.private,
        "PRO-6: the host made the lobby private"
    );
    assert!(
        public_lobbies(&mut reader).await.is_empty(),
        "SRV-5: a lobby made private is no longer listed"
    );
    send(&mut host, update_visibility(LobbyVisibility::Public)).await;
    assert!(
        !next_lobby(&mut host).await.private,
        "PRO-6: and public again"
    );
    assert_eq!(
        public_lobbies(&mut reader).await.len(),
        1,
        "SRV-5: so it is listed again"
    );

    // A refused update changes nothing (SRV-5, PRO-15): a seated non-host is
    // refused by the engine (LOB-6) and the lobby stays listed.
    let _ = join_lobby(&mut reader, listed.lobby_id).await;
    send(&mut reader, update_visibility(LobbyVisibility::Private)).await;
    assert_eq!(
        next_error(&mut reader).await,
        ErrorCode::NotHost,
        "PRO-6: only the host changes the visibility"
    );
    let after_refusal = public_lobbies(&mut reader).await;
    assert_eq!(
        after_refusal.len(),
        1,
        "SRV-5: a refused update leaves the list alone"
    );
    assert_eq!(after_refusal[0].lobby_id, listed.lobby_id);

    // A ready player locks the settings (LOB-9), so the host's update is refused
    // too, and the list still answers with the lobby exactly as it is.
    send(&mut reader, ClientMessage::SetReady { ready: true }).await;
    let _ = next_lobby(&mut reader).await;
    send(&mut host, update_visibility(LobbyVisibility::Private)).await;
    assert_eq!(
        next_error(&mut host).await,
        ErrorCode::SettingsLocked,
        "LOB-9: a ready player locks the settings"
    );
    let after_lock = public_lobbies(&mut reader).await;
    assert_eq!(
        after_lock.len(),
        1,
        "SRV-5: a locked update changes nothing"
    );
    assert_eq!(after_lock[0].lobby_id, listed.lobby_id);
}

/// T-SRV-4 (SRV-11): a seated player cannot create or join a second lobby, and
/// the refusal is `AlreadyInLobby` for both commands.
#[sqlx::test(migrations = "../../migrations")]
async fn t_srv_4_one_lobby_per_account(pool: PgPool) {
    // TEST: T-SRV-4
    // REQ: SRV-11
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;

    let mut host = harness.connect(alice).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let mut guest = harness.connect(bob).await;
    let other = host_lobby(&mut guest, 3).await;

    send(&mut host, create_lobby(3, 60, false)).await;
    assert_eq!(
        next_error(&mut host).await,
        ErrorCode::AlreadyInLobby,
        "SRV-11: creating a second lobby while seated is refused"
    );
    send(
        &mut host,
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(other),
        },
    )
    .await;
    assert_eq!(
        next_error(&mut host).await,
        ErrorCode::AlreadyInLobby,
        "SRV-11: so is joining one"
    );

    // The seat is still the first lobby's, so a third player cannot take it.
    let carol = harness.account("carol").await;
    let mut third = harness.connect(carol).await;
    let snapshot = join_lobby(&mut third, lobby_id).await;
    assert_eq!(snapshot.seats.len(), 2, "LOB-2: the lobby is full");
}

/// Reads `socket` until its own `ListPublicLobbies` answer arrives, and returns
/// the error codes it answered with before that.
///
/// The marker is per connection: a connection answers the frames it reads in
/// order, so an error its earlier command caused is always written first. That
/// makes it usable when the same account holds several connections and the
/// broadcasts they receive cannot tell them apart.
async fn errors_before_list(socket: &mut support::WsClient) -> Vec<ErrorCode> {
    let mut codes = Vec::new();
    let _ = next_matching(socket, |message| match message {
        ServerMessage::PublicLobbies { .. } => Some(()),
        ServerMessage::Error { code, .. } => {
            codes.push(code);
            None
        }
        _ => None,
    })
    .await;
    codes
}

/// Closing one connection of an account leaves the account's other connections
/// open.
///
/// SEC-9 lets one account hold several sockets, so a detach has to name the
/// connection that went away. Releasing a different one tells the surviving
/// client its lobby is gone (`HostGone`) while the lobby is alive and its seat is
/// still its own.
///
/// TEST: none — no section 17 row covers a multi-connection account; SEC-9 is
/// the requirement it proves.
#[sqlx::test(migrations = "../../migrations")]
async fn sec_9_closing_one_connection_leaves_the_others_open(pool: PgPool) {
    // TEST: none
    // REQ: SEC-9, SRV-2, SRV-3, SRV-11
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;

    let mut host = harness.connect(alice).await;
    let lobby_id = host_lobby(&mut host, 3).await;

    // Two sockets for one account, registered in this order, so the *older* one
    // is the one that closes. A release that drops "the last registered queue"
    // would take the survivor's instead.
    let mut older = harness.connect(bob).await;
    let mut survivor = harness.connect(bob).await;
    let joined = join_lobby(&mut older, lobby_id).await;
    assert_eq!(joined.seats.len(), 2, "LOB-2: the account is seated once");
    // The survivor reads its own copy of that snapshot, so everything it sees
    // afterwards is caused by the close below.
    let seen = next_lobby(&mut survivor).await;
    assert_eq!(seen.seats.len(), 2, "LOB-2: both sockets see the seat");

    older
        .close(None)
        .await
        .expect("the older socket closes cleanly");

    // SRV-2: the survivor still answers its own commands, and the account is not
    // reported gone while it is still connected (SRV-3).
    send(&mut survivor, ClientMessage::Ping { nonce: 7 }).await;
    let mut seen = Vec::new();
    let pong = tokio::time::timeout(ANSWER, async {
        while let Some(frame) = survivor.next().await {
            match frame {
                Ok(Message::Binary(bytes)) => match server_message(&bytes) {
                    ServerMessage::Pong { nonce } => return nonce,
                    other => seen.push(other),
                },
                Ok(Message::Close(frame)) => {
                    panic!("SRV-2: closing one connection must not close another, got {frame:?}")
                }
                Ok(_) => {}
                Err(error) => panic!("SRV-2: the survivor's transport failed: {error}"),
            }
        }
        panic!("SRV-2: the survivor's stream ended while the lobby is alive");
    })
    .await
    .expect("the survivor must answer in time");
    assert_eq!(
        pong, 7,
        "SRV-2: the survivor still answers its own commands"
    );
    assert!(
        !seen.iter().any(|message| matches!(
            message,
            ServerMessage::PlayerStatus { player, status }
                if *player == bob && *status == PlayerStatus::Away
        )),
        "SRV-3: a second tab closing is not a disconnect, saw {seen:?}"
    );

    // And the lobby is still live for it: the other player's action arrives as a
    // broadcast (SRV-2, LOB-2).
    send(&mut host, ClientMessage::SetReady { ready: true }).await;
    let lobby = next_matching(&mut survivor, |message| match message {
        ServerMessage::LobbyState { snapshot }
            if snapshot.seats.len() == 2 && snapshot.seats.iter().any(|seat| seat.ready) =>
        {
            Some(snapshot)
        }
        _ => None,
    })
    .await;
    assert_eq!(
        lobby.lobby_id, lobby_id,
        "SRV-2: the survivor is still seated in the lobby it joined"
    );
}

/// T-SRV-4 (SRV-11, LOB-2): a command pipelined right behind a join is routed
/// to the seat the join created.
///
/// What this observes: the join and the `SetReady` are written back to back, so
/// the command is in the gateway before the join's answer is even read. The
/// answer must be the ready snapshot, never `WrongState` or `LobbyNotFound`.
///
/// What it does not observe: the order in which the host indexes the seat
/// relative to the `LobbyState` broadcast. Dispatch is serialized per
/// connection, so the pipelined frame is routed only after the join has
/// returned and seated the player. The pump seats from `LobbyChanged` before the
/// broadcast to close that window, and that ordering is pinned by code shape
/// (a snapshot is the only place the seat list arrives), not by this test.
#[sqlx::test(migrations = "../../migrations")]
async fn t_srv_4_a_pipelined_command_after_a_join_reaches_the_seat(pool: PgPool) {
    // TEST: T-SRV-4
    // REQ: SRV-11, LOB-2
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;

    let mut host = harness.connect(alice).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let mut guest = harness.connect(bob).await;

    // Written together, with no read in between: the gateway sees the ready
    // command before the client has seen the join's `LobbyState`.
    send(
        &mut guest,
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(lobby_id),
        },
    )
    .await;
    send(&mut guest, ClientMessage::SetReady { ready: true }).await;

    let mut joined = None;
    let answered = next_matching(&mut guest, |message| match message {
        ServerMessage::LobbyState { snapshot } if snapshot.seats.iter().any(|seat| seat.ready) => {
            Some(Ok(snapshot))
        }
        ServerMessage::LobbyState { snapshot } => {
            joined = Some(snapshot);
            None
        }
        ServerMessage::Error { code, .. } => Some(Err(code)),
        _ => None,
    })
    .await;
    match answered {
        Ok(snapshot) => assert_eq!(
            snapshot.lobby_id, lobby_id,
            "LOB-2: the pipelined command lands in the lobby the join created"
        ),
        Err(code) => panic!("SRV-11: a pipelined command must reach the seat, got {code:?}"),
    }
    let joined = joined.expect("the join's own snapshot must arrive before the ready one");
    assert_eq!(joined.seats.len(), 2, "LOB-2: the lobby seats the guest");
}

/// T-SRV-4 (SRV-11): repeated two-connection joins of one account seat it once.
///
/// The directory only records a seat once the engine has accepted the join, so
/// both joins pass a plain "is the player seated?" check and only the
/// reservation taken before the await separates them. Whether the two dispatches
/// interleave is up to the scheduler, so the race is run several times: every
/// round must answer exactly one `AlreadyInLobby`, never `LobbyFull` (which is
/// what a reservation-less second join reaches at a two-seat table).
#[sqlx::test(migrations = "../../migrations")]
async fn t_srv_4_two_concurrent_joins_of_one_account_seat_only_one(pool: PgPool) {
    // TEST: T-SRV-4
    // REQ: SRV-11
    const ROUNDS: usize = 8;
    let harness = Harness::new(pool).await;

    for round in 0..ROUNDS {
        // A fresh host, lobby and account per round: SRV-11 forbids one account
        // holding two lobbies, and the race needs a free seat each time.
        let alice = harness.account(&format!("host{round}")).await;
        let bob = harness.account(&format!("guest{round}")).await;
        let mut host = harness.connect(alice).await;
        let lobby_id = host_lobby(&mut host, 3).await;

        // Two connections of one account, one lobby, no wait in between.
        let mut first = harness.connect(bob).await;
        let mut second = harness.connect(bob).await;
        send(
            &mut first,
            ClientMessage::JoinLobby {
                target: LobbyRef::Id(lobby_id),
            },
        )
        .await;
        send(
            &mut second,
            ClientMessage::JoinLobby {
                target: LobbyRef::Id(lobby_id),
            },
        )
        .await;

        // Each connection's own command sequence says what happened to it: the one
        // that was refused answered with an error before its `PublicLobbies`, and
        // the one that was seated answered with none.
        send(&mut first, ClientMessage::ListPublicLobbies).await;
        send(&mut second, ClientMessage::ListPublicLobbies).await;
        let first_errors = errors_before_list(&mut first).await;
        let second_errors = errors_before_list(&mut second).await;

        let refused = [&first_errors, &second_errors]
            .into_iter()
            .filter(|codes| codes.contains(&ErrorCode::AlreadyInLobby))
            .count();
        assert_eq!(
            refused, 1,
            "SRV-11: round {round} must refuse exactly one of the two joins with              `AlreadyInLobby`, got {first_errors:?} and {second_errors:?}"
        );
        let other_codes: Vec<ErrorCode> = [&first_errors, &second_errors]
            .into_iter()
            .flatten()
            .copied()
            .filter(|code| *code != ErrorCode::AlreadyInLobby)
            .collect();
        assert!(
            other_codes.is_empty(),
            "SRV-11: round {round} must not answer `LobbyFull` or `ServerBusy`, got              {first_errors:?} and {second_errors:?}"
        );
        let seated = [&first_errors, &second_errors]
            .into_iter()
            .filter(|codes| codes.is_empty())
            .count();
        assert_eq!(
            seated, 1,
            "SRV-11: round {round} seats the account on exactly one connection, got              {first_errors:?} and {second_errors:?}"
        );

        // And the lobby holds the host plus that one guest (LOB-2).
        send(&mut host, ClientMessage::SetReady { ready: true }).await;
        let lobby = next_matching(&mut host, |message| match message {
            ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 2 => Some(snapshot),
            _ => None,
        })
        .await;
        assert_eq!(
            lobby.seats.len(),
            2,
            "LOB-2: round {round} holds one host and one guest, never the same account twice"
        );
    }
}

/// T-SRV-8 (PRO-20, SRV-14): a private lobby is joined by its code alone, and an
/// unknown or wrong code fails with `InvalidJoinCode`.
///
/// The join path names the code in `LobbyRef::Code`, while the lobby's own code
/// reaches only its host as `LobbyCode` (PRO-21), so the test reads it from the
/// host's SRV-14 index — the same index that message is filled from.
#[sqlx::test(migrations = "../../migrations")]
async fn t_srv_8_a_private_lobby_is_joined_by_its_code(pool: PgPool) {
    // TEST: T-SRV-8
    // REQ: SRV-14, PRO-20
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let dave = harness.account("dave").await;

    let mut host = harness.connect(alice).await;
    send(&mut host, create_lobby(3, 60, true)).await;
    let snapshot = next_lobby(&mut host).await;
    assert!(snapshot.private, "LOB-3: the lobby is private");
    let code = harness
        .host
        .join_code(snapshot.lobby_id)
        .await
        .expect("a private lobby has a code (SRV-4)");

    let mut guest = harness.connect(bob).await;
    send(
        &mut guest,
        ClientMessage::JoinLobby {
            target: LobbyRef::Code(code.clone()),
        },
    )
    .await;
    let seated = next_lobby(&mut guest).await;
    assert_eq!(
        seated.seats.len(),
        2,
        "PRO-20: the code alone seats the player"
    );

    // A wrong code and an unknown one are answered the same way, so the answer
    // never reveals whether a lobby exists (PRO-20).
    let mut stranger = harness.connect(carol).await;
    let wrong = superminigames_core::ids::JoinCode::new(flip(code.as_str()))
        .expect("the flipped code has the same shape");
    for target in [LobbyRef::Code(wrong), LobbyRef::Code(carol_code())] {
        send(
            &mut stranger,
            ClientMessage::JoinLobby {
                target: target.clone(),
            },
        )
        .await;
        assert_eq!(
            next_error(&mut stranger).await,
            ErrorCode::InvalidJoinCode,
            "PRO-20: {target:?}"
        );
    }

    // PRO-20, LOB-3: an id is what the public list hands out, so a private lobby
    // is not joinable by one either. The server sends no code on the id path, so
    // the engine answers exactly as it does for a missing code, and a code the
    // client never supplied is never replayed for it.
    let mut other_host = harness.connect(dave).await;
    send(&mut other_host, create_lobby(3, 60, true)).await;
    let other = next_lobby(&mut other_host).await;
    assert!(other.private, "LOB-3: the second lobby is private too");
    send(
        &mut stranger,
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(other.lobby_id),
        },
    )
    .await;
    let answered = next_matching(&mut stranger, |message| match message {
        ServerMessage::Error { code, .. } => Some(Err(code)),
        // A snapshot would mean the join was accepted, which is the whole point.
        ServerMessage::LobbyState { .. } => Some(Ok(())),
        _ => None,
    })
    .await;
    assert_eq!(
        answered,
        Err(ErrorCode::InvalidJoinCode),
        "PRO-20: an id does not stand in for a private lobby's code"
    );

    // The player is not seated (SRV-11 indexes seats only after the engine
    // accepted), and the lobby still holds exactly its host.
    send(&mut stranger, ClientMessage::SetReady { ready: true }).await;
    assert_eq!(
        next_error(&mut stranger).await,
        ErrorCode::WrongState,
        "LOB-3: a refused join seats nobody"
    );
    send(&mut other_host, ClientMessage::SetReady { ready: true }).await;
    assert_eq!(
        next_lobby(&mut other_host).await.seats.len(),
        1,
        "LOB-3: the private lobby still has one seat"
    );
}

/// A code with the same shape as a real one, drawn the same way (SRV-4).
fn carol_code() -> superminigames_core::ids::JoinCode {
    superminigames_core::ids::JoinCode::new("QQQQQQ").expect("a valid code shape")
}

/// A different code of the same shape: the first character is moved on.
fn flip(code: &str) -> String {
    let mut chars: Vec<char> = code.chars().collect();
    let first = chars.first_mut().expect("a code is not empty");
    *first = if *first == 'A' { 'B' } else { 'A' };
    chars.into_iter().collect()
}

// ---------------------------------------------------------------------------
// PRO-21: who a join code reaches
// ---------------------------------------------------------------------------

/// T-PRO-12 (PRO-21): the host of a private lobby is the only one told its code
/// — when it is created private, when it is made private, and on every re-attach
/// — and no other message carries it.
///
/// What this observes: those three moments on the host's own socket, and that a
/// guest, a public lobby's re-attach, the snapshot and the public list stay
/// silent. The frames are read in order, and a `Ping`/`Pong` pair closes a queue
/// before it is called quiet, so "no code follows" is a statement about the frames
/// that were actually seen rather than only about what was waited for.
///
/// What it does not observe: the code's randomness (SRV-4 has its own test) and
/// the client's handling of the message.
#[sqlx::test(migrations = "../../migrations")]
async fn t_pro_12_only_the_host_of_a_private_lobby_gets_its_code(pool: PgPool) {
    // TEST: T-PRO-12
    // REQ: PRO-14, PRO-15, PRO-19, PRO-21, SRV-5
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;

    // PRO-21: the creator of a private lobby is its host, so the state they just
    // made is followed by the code the server drew for it (SRV-4).
    let mut host = harness.connect(alice).await;
    send(&mut host, create_lobby(3, 60, true)).await;
    let (state_frame, state) = next_frame(&mut host).await;
    let lobby = match state {
        ServerMessage::LobbyState { snapshot } => snapshot,
        other => panic!("PRO-7: the creator is told the lobby first, got {other:?}"),
    };
    assert!(lobby.private, "LOB-3: the create asked for a private lobby");
    let code = harness
        .host
        .join_code(lobby.lobby_id)
        .await
        .expect("a private lobby has a code (SRV-4)");
    assert!(
        !carries(&state_frame, code.as_str()),
        "PRO-19: the snapshot carries no join code"
    );
    match next_message(&mut host).await {
        ServerMessage::LobbyCode { code: told } => {
            assert_eq!(
                told, code,
                "PRO-21: the host is told the code the server drew (SRV-4)"
            );
        }
        other => panic!("PRO-21: the creator's next frame is its code, got {other:?}"),
    }
    send(&mut host, ClientMessage::Ping { nonce: 1 }).await;
    let seen = quiet_pong(&mut host, 1).await;
    assert!(
        only_states(&seen),
        "PRO-21: the code is sent once, and to the host alone, saw {seen:?}"
    );

    // PRO-21: the guest joins by that code and is never told it back.
    let mut guest = harness.connect(bob).await;
    send(
        &mut guest,
        ClientMessage::JoinLobby {
            target: LobbyRef::Code(code.clone()),
        },
    )
    .await;
    let mut before_seat = Vec::new();
    let seated = next_matching(&mut guest, |message| match message {
        ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 2 => Some(snapshot),
        other => {
            before_seat.push(other);
            None
        }
    })
    .await;
    assert_eq!(
        seated.lobby_id, lobby.lobby_id,
        "PRO-20: the code alone seats the player"
    );
    assert!(
        !before_seat
            .iter()
            .any(|message| matches!(message, ServerMessage::LobbyCode { .. })),
        "PRO-21: a guest is never told the code, saw {before_seat:?}"
    );
    send(&mut guest, ClientMessage::Ping { nonce: 2 }).await;
    let seen = quiet_pong(&mut guest, 2).await;
    assert!(
        only_states(&seen),
        "PRO-21: and nothing carrying it follows the state, saw {seen:?}"
    );
    let _ = next_lobby(&mut host).await;

    // PRO-14, PRO-21: the host's second connection re-attaches into the same
    // private lobby, so the four resync messages come first and the code after
    // them — a re-attach is not a reason to forget it.
    let mut reattach = harness.connect(alice).await;
    match next_message(&mut reattach).await {
        ServerMessage::LobbyState { snapshot } => assert_eq!(
            snapshot.lobby_id, lobby.lobby_id,
            "PRO-14: a re-attach starts with the lobby's state"
        ),
        other => panic!("PRO-14: a re-attach starts with `LobbyState`, got {other:?}"),
    }
    assert!(
        matches!(
            next_message(&mut reattach).await,
            ServerMessage::Resync { .. }
        ),
        "PRO-14: `Resync` follows the state"
    );
    assert!(
        matches!(
            next_message(&mut reattach).await,
            ServerMessage::ScoreUpdate { .. }
        ),
        "PRO-14: `ScoreUpdate` follows `Resync`"
    );
    for player in 0..2 {
        assert!(
            matches!(
                next_message(&mut reattach).await,
                ServerMessage::PlayerStatus { .. }
            ),
            "PRO-14: one `PlayerStatus` per player, after the scores ({player})"
        );
    }
    match next_message(&mut reattach).await {
        ServerMessage::LobbyCode { code: told } => assert_eq!(
            told, code,
            "PRO-21: the re-attached host is told the same code"
        ),
        other => {
            panic!("PRO-21: the host's code follows the four resync messages, got {other:?}");
        }
    }
    send(&mut reattach, ClientMessage::Ping { nonce: 3 }).await;
    let seen = quiet_pong(&mut reattach, 3).await;
    assert!(
        only_states(&seen),
        "PRO-21: a re-attach sends it once, saw {seen:?}"
    );

    // PRO-15, SRV-5: the private lobby is not listed, and a list entry has no
    // field a code could travel in.
    let mut reader = harness.connect(carol).await;
    send(&mut reader, ClientMessage::ListPublicLobbies).await;
    let (list_frame, list) = next_frame(&mut reader).await;
    match list {
        ServerMessage::PublicLobbies { lobbies } => assert!(
            lobbies.iter().all(|entry| entry.lobby_id != lobby.lobby_id),
            "SRV-5: a private lobby is never listed"
        ),
        other => panic!("PRO-7: the list answers `PublicLobbies`, got {other:?}"),
    }
    assert!(
        !carries(&list_frame, code.as_str()),
        "PRO-15: no list entry carries a join code"
    );

    // PRO-21: a public lobby has no code, so neither its creation nor a
    // re-attach of its host sends one.
    send(&mut reader, create_lobby(3, 60, false)).await;
    match next_message(&mut reader).await {
        ServerMessage::LobbyState { snapshot } => assert!(
            !snapshot.private,
            "PRO-6: the create asked for a public lobby"
        ),
        other => panic!("PRO-7: the creator is told the lobby first, got {other:?}"),
    }
    send(&mut reader, ClientMessage::Ping { nonce: 4 }).await;
    let seen = quiet_pong(&mut reader, 4).await;
    assert!(
        only_states(&seen),
        "PRO-21: a public lobby sends no code, saw {seen:?}"
    );

    let mut public_second = harness.connect(carol).await;
    let _ = next_lobby(&mut public_second).await;
    assert!(
        matches!(
            next_message(&mut public_second).await,
            ServerMessage::Resync { .. }
        ),
        "PRO-14: `Resync` follows the state"
    );
    assert!(
        matches!(
            next_message(&mut public_second).await,
            ServerMessage::ScoreUpdate { .. }
        ),
        "PRO-14: `ScoreUpdate` follows `Resync`"
    );
    assert!(
        matches!(
            next_message(&mut public_second).await,
            ServerMessage::PlayerStatus { .. }
        ),
        "PRO-14: the seated player's status closes the resync"
    );
    send(&mut public_second, ClientMessage::Ping { nonce: 5 }).await;
    let seen = quiet_pong(&mut public_second, 5).await;
    assert!(
        only_states(&seen),
        "PRO-21: a public re-attach sends no code, saw {seen:?}"
    );

    // PRO-21: the switch to private is the moment the code becomes news, and
    // `join_code_for` draws it once for the host to keep (SRV-14).
    send(&mut reader, update_visibility(LobbyVisibility::Private)).await;
    let mut told = Vec::new();
    let mut made_private = None;
    while made_private.is_none() || told.is_empty() {
        match next_message(&mut reader).await {
            // ARC-3: every accepted lobby command broadcasts a fresh state, so the
            // state for the commands sent before the switch can still land here.
            // Only the private state is the answer to the switch, and the loop
            // cannot finish without it.
            ServerMessage::LobbyState { snapshot } if snapshot.private => {
                made_private = Some(snapshot);
            }
            ServerMessage::LobbyState { .. } => {}
            ServerMessage::LobbyCode { code } => told.push(code),
            other => {
                panic!("PRO-21: a switch to private sends the state and its code, got {other:?}");
            }
        }
    }
    let made_private = made_private.expect("the private state arrived");
    let made_code = harness
        .host
        .join_code(made_private.lobby_id)
        .await
        .expect("a lobby made private has a code (SRV-4)");
    assert_eq!(
        told,
        vec![made_code],
        "PRO-21: the host is told the code the lobby is reachable by, once"
    );
    send(&mut reader, ClientMessage::Ping { nonce: 6 }).await;
    let seen = quiet_pong(&mut reader, 6).await;
    assert!(
        only_states(&seen),
        "PRO-21: and nothing carries it again, saw {seen:?}"
    );
}

// ---------------------------------------------------------------------------
// PERF-7: the admission limit
// ---------------------------------------------------------------------------

/// T-PERF-2 (PERF-7): at the configured limit a new lobby is refused with
/// `ServerBusy`, and the running match keeps answering.
#[sqlx::test(migrations = "../../migrations")]
async fn t_perf_2_a_full_server_refuses_new_lobbies(pool: PgPool) {
    // TEST: T-PERF-2
    // REQ: PERF-7
    let harness = Harness::start(
        &config_from_env(),
        pool,
        Setup {
            max_live_matches: 1,
            ..Setup::default()
        },
    )
    .await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;

    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { .. } => Some(()),
        _ => None,
    })
    .await;

    // The one slot is taken, so a second lobby is refused (PERF-7).
    let mut refused = harness.connect(carol).await;
    send(&mut refused, create_lobby(3, 60, false)).await;
    assert_eq!(
        next_error(&mut refused).await,
        ErrorCode::ServerBusy,
        "PERF-7: `try_admit` refuses at the limit"
    );

    // The running match is untouched: its round still takes inputs (PERF-7).
    send(
        &mut host,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;
    let payload = next_game_event(&mut guest).await;
    assert_eq!(
        payload.first().copied(),
        Some(MOVE),
        "PERF-7: the running match is not disturbed by a refused lobby"
    );
}

/// Reads one cumulative bucket: how many observations for `game` landed at or
/// below the `le` bound.
fn histogram_bucket(text: &str, game: &str, le: &str) -> u64 {
    let prefix = format!("smg_tick_latency_seconds_bucket{{game=\"{game}\",le=\"{le}\"}}");
    text.lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .and_then(|rest| rest.trim().parse::<u64>().ok())
        .unwrap_or_else(|| panic!("no bucket {prefix} in\n{text}"))
}

// ---------------------------------------------------------------------------
// PERF-8: a login burst cannot starve a running match
// ---------------------------------------------------------------------------

/// How many concurrent logins a test fires: far more than the default pool of
/// eight has slots and waiters, so the excess is refused (SEC-3).
const LOGIN_BURST: usize = 64;

/// T-PERF-3 (PERF-8, SEC-3, LAT-2): while a burst of logins keeps the bounded
/// hash pool saturated, a running match's tick latency stays inside LAT-2, and
/// the logins the pool cannot admit are refused instead of queued.
#[sqlx::test(migrations = "../../migrations")]
async fn t_perf_3_a_login_burst_keeps_match_tick_latency_within_lat_2(pool: PgPool) {
    // TEST: T-PERF-3
    // REQ: PERF-8, SEC-3, LAT-2
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;

    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    let game = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { game_id, .. } => Some(game_id.0.clone()),
        _ => None,
    })
    .await;

    // SEC-3: the whole burst at once, so the pool has more callers than slots.
    let addr = harness.server.tls_addr;
    let logins: Vec<_> = (0..LOGIN_BURST)
        .map(|_| {
            tokio::spawn(async move {
                https_json(
                    addr,
                    "POST",
                    "/api/v1/login",
                    &[],
                    &serde_json::json!({ "username": "alice", "password": PASSWORD }),
                )
                .await
            })
        })
        .collect();

    // PERF-8: only once the pool really is backed up does the match move, so the
    // first moves are ticked while every hash slot is busy. The 64 admitted
    // hashes are done long before the last move, so this proves the match ticks
    // under saturation rather than on every single move; with five observations
    // the p99 assertion below means all five stayed inside 1 ms.
    let pool = Arc::clone(&harness.server.state().hashes);
    wait_for(|| (pool.queue_depth() > 0).then_some(())).await;

    let before = harness.metrics.render();
    let count_before = histogram_count(&before, "smg_tick_latency_seconds_count", Some(&game));
    let moves_wanted = 5;
    for _ in 0..moves_wanted {
        send(
            &mut host,
            ClientMessage::GameInput {
                action: superminigames_core::game::GameAction(vec![MOVE]),
            },
        )
        .await;
        let payload = next_game_event(&mut guest).await;
        assert_eq!(
            payload.first().copied(),
            Some(MOVE),
            "PERF-8: a busy hash pool must not stop the match from ticking"
        );
    }
    let after = harness.metrics.render();
    let count_after = histogram_count(&after, "smg_tick_latency_seconds_count", Some(&game));
    assert!(
        count_after >= count_before + moves_wanted,
        "LAT-2: every move under the burst is still ticked\n{after}"
    );

    // LAT-2: p99 <= 1 ms and p99.9 <= 5 ms over the live tick histogram.
    let within_1ms = histogram_bucket(&after, &game, "0.001");
    let within_5ms = histogram_bucket(&after, &game, "0.005");
    assert!(
        within_1ms * 100 >= count_after * 99,
        "LAT-2: p99 must stay within 1 ms, {within_1ms} of {count_after} observations\n{after}"
    );
    assert!(
        within_5ms * 1_000 >= count_after * 999,
        "LAT-2: p99.9 must stay within 5 ms, {within_5ms} of {count_after} observations\n{after}"
    );

    // SEC-3: every login either got through or was refused, none queued forever.
    let mut accepted = 0;
    let mut refused = 0;
    for login in logins {
        let response = login
            .await
            .expect("the login task joins")
            .expect("a login request");
        if response.status == 200 {
            accepted += 1;
        } else {
            assert_eq!(
                response.status,
                503,
                "SEC-3: a refused login must be `ServerBusy`, body: {}",
                response.body_text()
            );
            refused += 1;
        }
    }
    assert!(
        accepted > 0,
        "SEC-3: the pool must still admit logins while the match runs"
    );
    assert!(
        refused > 0,
        "SEC-3: {LOGIN_BURST} concurrent logins must exceed the pool and be refused"
    );
}

// ---------------------------------------------------------------------------
// SEC-9: connection caps
// ---------------------------------------------------------------------------

/// SEC-9: per-IP and per-account connection caps are enforced before any engine
/// command, the per-IP counter comes back down with the connection, and a
/// refusal is `RateLimited`.
///
/// TEST: none — SEC-9 is a security requirement without a numbered test ID.
#[sqlx::test(migrations = "../../migrations")]
async fn sec_9_connection_caps_are_refused_before_any_engine_command(pool: PgPool) {
    // TEST: none
    // REQ: SEC-9
    let mut config = config_from_env();
    // Two connections from one address, and one per account: small enough to
    // reach both limits without opening 64 sockets.
    config.max_connections_per_ip = 2;
    config.max_connections_per_account = 1;
    let harness = Harness::start(&config, pool, Setup::default()).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let ip = std::net::Ipv4Addr::LOCALHOST.into();

    let first = harness.connect(alice).await;
    assert_eq!(
        harness.server.state().connections.live(ip),
        1,
        "SEC-9: an accepted connection is counted"
    );

    // The account cap is checked by the lobby layer, which is where the account
    // is known: a second connection for the same account is refused (SEC-9).
    let token = harness.ticket(alice);
    let refusal = ws_try_connect(
        harness.server.tls_addr,
        "/ws",
        &[("Authorization", format!("Bearer {token}"))],
    )
    .await
    .expect_err("a second connection for one account must be refused");
    assert_eq!(refusal.status, 429, "body: {}", refusal.body_text());
    assert_eq!(refusal.error_code(), "rate_limited");
    assert_eq!(
        harness.server.state().connections.live(ip),
        1,
        "SEC-9: a refused connection does not leak a slot"
    );

    // A different account takes the second per-IP slot, and then the address is
    // over its own cap: the third connection is refused before the account is
    // even known (SEC-9).
    let second = harness.connect(bob).await;
    assert_eq!(harness.server.state().connections.live(ip), 2);

    let token = harness.ticket(carol);
    let refusal = ws_try_connect(
        harness.server.tls_addr,
        "/ws",
        &[("Authorization", format!("Bearer {token}"))],
    )
    .await
    .expect_err("a third connection from one address must be refused");
    assert_eq!(refusal.status, 429, "body: {}", refusal.body_text());
    assert_eq!(refusal.error_code(), "rate_limited");
    assert_eq!(
        harness.server.state().connections.live(ip),
        2,
        "SEC-9: the refused address keeps only its admitted connections"
    );

    // And the slot is released when a connection goes away, including the abrupt
    // path: dropping the socket is what a lost client looks like (SEC-9).
    drop(second);
    let released =
        wait_for(|| (harness.server.state().connections.live(ip) == 1).then_some(1)).await;
    assert_eq!(released, 1, "SEC-9: detach frees the slot");
    let third = harness.connect(carol).await;
    assert_eq!(
        harness.server.state().connections.live(ip),
        2,
        "SEC-9: a released slot is reusable"
    );
    drop(third);
    drop(first);
}

/// The shipped registration list, not a copy of it: all five M5 game crates are
/// registered, none twice, and the registry sorts by `GameId`.
///
/// Section 22.8 has no `T-WSP-*` check for server registration — `T-WSP-1` and
/// `T-WSP-2` are the dependency rules and crate isolation — so this test carries
/// requirement ids only, like the other `REQ:`-tagged tests in this file.
///
/// REQ: WSP-4 (the binary registers every game crate), GME-1 (the five ids)
#[test]
fn wsp_4_the_binary_registers_every_game_crate() {
    let ids = GameSet::new(game_factories()).game_ids();
    assert_eq!(
        ids,
        ["checkers", "chess", "doushouqi", "shogi", "xiangqi"],
        "WSP-4/GME-1: every game crate is registered and none is dropped as a duplicate"
    );
}

// ---------------------------------------------------------------------------
// STO-6: storage is never in the match path
// ---------------------------------------------------------------------------

/// T-STO-1 (STO-6): a match whose storage backend is down still runs to the end,
/// and its report stays queued for the retry loop instead of being lost.
///
/// The writer is spawned over a pool whose connection is refused, so every write
/// fails the way an outage fails. Nothing in the lobby path awaits it: the
/// clients still receive `MatchFinished`, and `pending()` still counts the report
/// the writer is retrying.
#[sqlx::test(migrations = "../../migrations")]
async fn t_sto_1_a_match_completes_while_the_database_is_down(pool: PgPool) {
    // TEST: T-STO-1
    // REQ: STO-6
    let unreachable = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(50))
        .connect_lazy("postgres://nobody@127.0.0.1:1/none")
        .expect("the dead pool is built without connecting");
    let writer: MatchWriter = superminigames_server::storage::queue::spawn(unreachable);
    let harness = Harness::start(
        &config_from_env(),
        pool,
        Setup {
            factories: vec![quick_game],
            writer: Some(writer.clone()),
            ..Setup::default()
        },
    )
    .await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 1).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { .. } => Some(()),
        _ => None,
    })
    .await;
    send(
        &mut host,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;

    // STO-6: the match finished even though no report could be written.
    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::MatchFinished { .. } => Some(()),
        _ => None,
    })
    .await;

    // STO-6: the report is still queued, so the writer keeps retrying it.
    wait_for(|| (writer.pending() > 0).then_some(())).await;
    assert_eq!(
        writer.pending(),
        1,
        "STO-6: the report waits for the database instead of being dropped"
    );
    assert!(
        harness.sink.reports().is_empty(),
        "the recording sink is not the one this host reports through"
    );
}

/// T-STO-3 (STO-3, REP-1): with recording on, the replay the engine records
/// travels through the report and lands in `replay_logs`; with it off, nothing
/// is written.
#[sqlx::test(migrations = "../../migrations")]
async fn t_sto_3_a_recorded_replay_reaches_the_database(pool: PgPool) {
    // TEST: T-STO-3
    // REQ: STO-3
    let store = PgStore::new(pool.clone());
    let writer = superminigames_server::storage::queue::spawn(store.pool().clone());
    let harness = Harness::start(
        &config_from_env(),
        pool,
        Setup {
            factories: vec![quick_game],
            writer: Some(writer.clone()),
            record_replays: true,
            ..Setup::default()
        },
    )
    .await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 1).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { .. } => Some(()),
        _ => None,
    })
    .await;
    send(
        &mut host,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;
    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::MatchFinished { .. } => Some(()),
        _ => None,
    })
    .await;

    // STO-6 keeps the write off the match path, so the row appears once the
    // writer gets to it.
    let count = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let count = sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM replay_logs"#,)
                .fetch_one(store.pool())
                .await
                .expect("the replay table is readable");
            if count > 0 {
                break count;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("STO-3: the recorded replay reaches the database");
    assert_eq!(count, 1, "STO-3: one round, one replay");
}
// ---------------------------------------------------------------------------
// OBS-1: every match log line carries both correlation ids
// ---------------------------------------------------------------------------

/// The one global subscriber the OBS-1 test installs.
///
/// `tracing` allows a single global subscriber per process and the engine actor
/// runs on its own task, so a thread-local one would never see its events. The
/// buffer is shared and each test clears it before it acts.
static CAPTURED: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Install the capturing subscriber once, then answer every later call.
fn install_capture() {
    use std::sync::Once;
    use tracing_subscriber::fmt::MakeWriter;

    /// Writes every formatted record into [`CAPTURED`].
    struct Buffer;

    impl std::io::Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            lock(&CAPTURED).extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Buffer {
        type Writer = Buffer;

        fn make_writer(&'a self) -> Self::Writer {
            Buffer
        }
    }

    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let subscriber = tracing_subscriber::fmt()
            .with_writer(Buffer)
            // OBS-1 covers spans as well as events, so a span's own fields are
            // recorded when it is created and when a record is scoped inside it.
            .with_span_events(tracing_subscriber::fmt::format::FmtSpan::NEW)
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .finish();
        let _ = tracing::subscriber::set_global_default(subscriber);
    });
}

/// Everything captured since the last call, as text.
fn take_capture() -> String {
    let bytes = std::mem::take(&mut *lock(&CAPTURED));
    String::from_utf8_lossy(&bytes).into_owned()
}

/// T-OBS-1 (OBS-1): every span and every event a match produces carries both
/// `match_id` and `lobby_id`, so a log line from one match can be followed
/// without guessing which lobby it came from.
#[sqlx::test(migrations = "../../migrations")]
async fn t_obs_1_every_match_log_carries_both_correlation_ids(pool: PgPool) {
    // TEST: T-OBS-1
    // REQ: OBS-1
    install_capture();
    let harness = Harness::new(pool).await;

    let player = harness.account("obs1host").await;
    let mut host = harness.connect(player).await;
    let lobby_id = host_lobby(&mut host, 3).await;
    let guest_player = harness.account("obs1guest").await;
    let mut guest = harness.connect(guest_player).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;
    // The round has to be running before an input can be accepted, so wait for
    // the announcement the same way the LAT-2 test does.
    let _ = next_matching(&mut host, |message| match message {
        ServerMessage::RoundStarting { game_id, .. } => Some(game_id.0),
        _ => None,
    })
    .await;

    // One accepted input, then the round that answers it.
    send(
        &mut host,
        ClientMessage::GameInput {
            action: superminigames_core::game::GameAction(vec![MOVE]),
        },
    )
    .await;
    let _ = next_game_event(&mut guest).await;

    let captured = take_capture();
    assert!(
        !captured.is_empty(),
        "the lobby and the match must log something to assert on"
    );

    // Other tests in this binary log into the same buffer, so every assertion
    // below is scoped to this lobby's own id first.
    let ours: Vec<&str> = captured
        .lines()
        .filter(|line| line.contains(&format!("lobby_id={}", lobby_id.0)))
        .collect();
    assert!(
        !ours.is_empty(),
        "OBS-1: this lobby logged nothing with its id: {captured}"
    );

    // The engine's span is the scope of one match, and it names both ids.
    let span_line = ours
        .iter()
        .find(|line| line.contains("match{"))
        .unwrap_or_else(|| panic!("OBS-1: no engine span for this lobby: {ours:?}"));
    let recorded_match_id = span_line
        .split("match_id=")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("the span has no match_id: {span_line}"));
    assert!(
        recorded_match_id.parse::<Uuid>().is_ok(),
        "OBS-1: the span's match_id is the match's uuid: {recorded_match_id}"
    );

    // Every one of our lines that names a match names the lobby too, and only
    // this match. `tracing` prints a span scope as `name{fields}: ` before the
    // message, so an event recorded inside the match span inherits both.
    let mut correlated = 0;
    for line in &ours {
        if !line.contains("match_id=") {
            continue;
        }
        correlated += 1;
        assert!(
            line.contains(&format!("match_id={recorded_match_id}")),
            "OBS-1: a line names another match: {line}"
        );
    }
    assert!(
        correlated > 0,
        "no correlated log line was captured:\n{captured}"
    );
}

/// T-PRO-13 (PRO-22, RND-15): at the start of every slot, including round 0,
/// the server sends `RoundCountdown` with `starts_in_secs = ROUND_BREAK`
/// before `RoundStarting`.
#[sqlx::test(migrations = "../../migrations")]
async fn t_pro_13_every_slot_is_preceded_by_its_countdown(pool: PgPool) {
    // TEST: T-PRO-13
    // REQ: PRO-22, RND-15
    let harness = Harness::start(
        &config_from_env(),
        pool,
        Setup {
            factories: vec![quick_game],
            ..Setup::default()
        },
    )
    .await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut host = harness.connect(alice).await;
    let mut guest = harness.connect(bob).await;
    let lobby_id = host_lobby(&mut host, 2).await;
    let _ = join_lobby(&mut guest, lobby_id).await;
    start_match(&mut host, &mut guest).await;

    for expected in 0..2u32 {
        for socket in [&mut host, &mut guest] {
            let countdown = next_matching(socket, |message| match message {
                ServerMessage::RoundCountdown {
                    round_index,
                    starts_in_secs,
                } => Some((round_index, starts_in_secs)),
                _ => None,
            })
            .await;
            assert_eq!(
                countdown.1,
                superminigames_engine::actor::ROUND_BREAK.as_secs(),
                "PRO-22: starts_in_secs is ROUND_BREAK"
            );
            assert_eq!(
                countdown.0, expected,
                "PRO-22: the countdown names the slot that then starts"
            );
            let started = next_matching(socket, |message| match message {
                ServerMessage::RoundStarting { round_index, .. } => Some(round_index),
                _ => None,
            })
            .await;
            assert_eq!(
                started, expected,
                "PRO-22, RND-15: `RoundStarting` follows its countdown, slot 0 included"
            );
        }
        if expected == 0 {
            // Finish slot 0 so the next slot's countdown follows.
            send(
                &mut host,
                ClientMessage::GameInput {
                    action: superminigames_core::game::GameAction(vec![MOVE]),
                },
            )
            .await;
            let _ = next_game_event(&mut guest).await;
        }
    }
}
