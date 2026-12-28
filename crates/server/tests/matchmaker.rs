//! Task T3.6: matchmaking end to end (SPEC §23.1, PLAN 2.2).
//!
//! Every test runs the real TLS server, the real upgrade handler, the real
//! [`EngineLobbyHost`] with the production matchmaker and maintenance task, and a
//! real engine actor per pair. The only stand-in is the game: the engine is
//! driven by the `core` test-support `FakeGame`, because no game crate exists yet
//! (GAM-11).
//!
//! The two matchmaking clocks are driven by the synthetic `now`
//! `EngineLobbyHost::matchmaking_tick` takes (R7): the 15 s accept deadline
//! (MAT-3) and the 10 min miss window behind the MAT-5 block are never waited
//! out. T-MAT-7 is the exception and waits ~6 s of real time on purpose, because
//! what it asserts is that the maintenance task itself emits `QueueStatus` every
//! 5 s (MAT-6).
//!
//! TEST: T-MAT-1, T-MAT-2, T-MAT-3, T-MAT-4, T-MAT-5, T-MAT-6, T-MAT-7, T-MAT-8
//! REQ: MAT-1, MAT-2, MAT-3, MAT-4, MAT-5, MAT-6, MAT-7, SRV-11, PRO-17

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use sqlx::PgPool;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use superminigames_core::config::GameFilterMode;
use superminigames_core::game::Game;
use superminigames_core::ids::{LobbyId, PlayerId};
use superminigames_core::test_support::fake::{FakeGame, FakeGameConfig};
use superminigames_engine::actor::{EngineOptions, INBOX_CAPACITY};
use superminigames_protocol::{
    ClientMessage, ErrorCode, LobbyClosedReason, LobbyConfig, LobbyRef, LobbySnapshot,
    LobbyVisibility, QueueState, ServerMessage, SettingsUpdate,
};
use superminigames_server::auth::password::normalize_password;
use superminigames_server::http::auth::lock;
use superminigames_server::lobby::host::{EngineLobbyHost, GameSet, HostOptions};
use superminigames_server::matchmaker::{
    MATCH_ACCEPT_TIMEOUT, QUEUE_STATUS_INTERVAL, presets, spawn_maintenance,
};
use superminigames_server::metrics::Metrics;
use superminigames_server::storage::{NewAccount, PgStore};
use superminigames_server::supervisor::Supervisor;
use superminigames_server::ws::host::LobbyHost;

use support::{TestServer, client_frame, config_from_env, server_message, ws_connect};

/// The fixture password (SEC-4 compliant, and long enough for SEC-2).
const PASSWORD: &str = "correct horse battery staple";

/// The seed the host injects, so a started match is deterministic (SRV-10).
const SEED: u64 = 0x5eed_1234_5678_9abc;

/// The preset MAT-1 defines.
const QUICK: &str = "quick";

/// How long a frame may take before the test calls it lost.
const ANSWER: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// The registered game set: one fake game that never finishes on its own, so a
/// started round (T-MAT-2) leaves its lobby open for the rest of the test.
fn fake_game() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig::default()))
}

/// The production `quick` preset as a plain lobby config (MAT-1).
fn quick_config() -> LobbyConfig {
    presets()
        .get(QUICK)
        .cloned()
        .expect("MAT-1: the build serves the `quick` preset")
}

/// The presets of a test build with a second one registered (R8, T-MAT-5).
fn two_presets() -> BTreeMap<String, LobbyConfig> {
    let mut presets = presets();
    presets.insert(
        "blitz".to_owned(),
        LobbyConfig {
            rounds: 1,
            round_time_limit_secs: 60,
            max_absent_round_starts: 1,
            filter: GameFilterMode::BanList(Vec::new()),
        },
    );
    presets
}

/// A running server whose lobby layer is the real [`EngineLobbyHost`].
struct Harness {
    server: TestServer,
    host: Arc<EngineLobbyHost>,
}

impl Harness {
    /// The production presets served by this build.
    async fn new(pool: PgPool) -> Self {
        Self::with_presets(pool, presets()).await
    }

    /// A server whose matchmaker serves `presets` (R8).
    async fn with_presets(pool: PgPool, presets: BTreeMap<String, LobbyConfig>) -> Self {
        let mut config = config_from_env();
        // T-MAT-3 and T-MAT-5 keep four sockets open at once, and the per-IP cap
        // (SEC-9) is part of what the environment may configure, so the harness
        // raises it rather than depend on the environment's value.
        config.max_connections_per_ip = 8;
        let store = PgStore::new(pool.clone());
        let supervisor = Arc::new(Supervisor::new(50_000, Arc::new(Metrics::new())));
        let host = Arc::new(EngineLobbyHost::new(
            supervisor,
            store,
            GameSet::new(vec![fake_game]),
            HostOptions {
                engine: EngineOptions {
                    record_replays: false,
                    inbox_capacity: INBOX_CAPACITY,
                },
                max_connections_per_account: config.max_connections_per_account,
                debug_seed: Some(SEED),
                matchmaking_presets: presets,
                event_capacity: None,
            },
        ));
        // R6: the production timer, not a test-only loop.
        spawn_maintenance(&host);
        let server = TestServer::start_with_pool_and_host(
            &config,
            pool,
            Arc::clone(&host) as Arc<dyn LobbyHost>,
        )
        .await;
        Self { server, host }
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

/// The pair's next two-seat lobby state, unfiltered by anything it asserts.
///
/// Only the seat count is filtered on: the pair's joining snapshot is drained by
/// [`pair_seats`] first, so this reads the state the accept itself produced. A
/// predicate on `settings_locked` or on a ready seat could only ever return a
/// frame that already satisfies the assertion built on it.
async fn next_pair_state(socket: &mut support::WsClient) -> LobbySnapshot {
    next_matching(socket, |message| match message {
        ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 2 => Some(snapshot),
        _ => None,
    })
    .await
}

/// `JoinQueue` for one preset (MAT-2).
fn join_queue(preset: &str) -> ClientMessage {
    ClientMessage::JoinQueue {
        preset: preset.to_owned(),
    }
}

/// The next `QueueStatus`, as the wire carries it (MAT-6).
async fn next_status(socket: &mut support::WsClient) -> (QueueState, u64) {
    next_matching(socket, |message| match message {
        ServerMessage::QueueStatus { state, waited_secs } => Some((state, waited_secs)),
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

/// What a paired player receives (MAT-2, MAT-3, R2).
struct Invitation {
    /// The `waited_secs` of the `NotQueued` status that must come first (R2).
    waited_secs: u64,
    /// The private lobby both players were seated in.
    lobby_id: LobbyId,
    /// The accept window the server announced (MAT-3).
    accept_secs: u64,
    /// Two-seat snapshot seen before the `MatchFound`, if it came first.
    snapshot: Option<LobbySnapshot>,
}

/// Reads one player's side of a pair forming (R2, T-MAT-1).
async fn paired(socket: &mut support::WsClient) -> Invitation {
    let mut waited_secs = None;
    let mut snapshot = None;
    let (lobby_id, accept_secs) = next_matching(socket, |message| match message {
        ServerMessage::QueueStatus {
            state: QueueState::NotQueued,
            waited_secs: waited,
        } => {
            waited_secs = Some(waited);
            None
        }
        // The lobby's snapshot and the pair's two messages are produced by
        // different tasks, so the two seats may be mirrored either side of the
        // `MatchFound`; whichever arrives first is the one the test reads.
        ServerMessage::LobbyState { snapshot: seen } if seen.seats.len() == 2 => {
            snapshot = Some(seen);
            None
        }
        ServerMessage::MatchFound {
            lobby_id,
            accept_secs,
        } => Some((lobby_id, accept_secs)),
        _ => None,
    })
    .await;
    Invitation {
        waited_secs: waited_secs.expect("R2: a NotQueued status precedes MatchFound"),
        lobby_id,
        accept_secs,
        snapshot,
    }
}

/// The two-seat snapshot of a pair, from the read that paired or from the next
/// frame (MAT-2).
async fn pair_seats(socket: &mut support::WsClient, seen: Option<LobbySnapshot>) -> LobbySnapshot {
    match seen {
        Some(snapshot) => snapshot,
        None => {
            next_matching(socket, |message| match message {
                ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 2 => {
                    Some(snapshot)
                }
                _ => None,
            })
            .await
        }
    }
}

/// What a pair's player hears when the accept window ends or a partner leaves
/// (MAT-3, R9).
#[derive(Debug, PartialEq, Eq)]
enum Ending {
    /// The lobby ended; the reason is PRO-17's word for it.
    Closed(LobbyClosedReason),
    /// The player is back at the front of a queue (MAT-3, R9).
    Requeued,
}

/// The next ending a paired player hears (MAT-3, R9).
async fn ending(socket: &mut support::WsClient) -> Ending {
    next_matching(socket, |message| match message {
        ServerMessage::LobbyClosed { reason } => Some(Ending::Closed(reason)),
        ServerMessage::QueueStatus {
            state: QueueState::Queued,
            ..
        } => Some(Ending::Requeued),
        _ => None,
    })
    .await
}

/// The next round start with its participants, or the code the server refused
/// with (MAT-3, PRO-8).
async fn round_started(socket: &mut support::WsClient) -> Result<(u32, Vec<PlayerId>), ErrorCode> {
    next_matching(socket, |message| match message {
        ServerMessage::RoundStarting {
            round_index,
            participants,
            ..
        } => Some(Ok((round_index, participants))),
        ServerMessage::Error { code, .. } => Some(Err(code)),
        _ => None,
    })
    .await
}

/// The lobbies the reader currently sees (SRV-5).
async fn public_lobbies(
    socket: &mut support::WsClient,
) -> Vec<superminigames_protocol::PublicLobby> {
    send(socket, ClientMessage::ListPublicLobbies).await;
    next_matching(socket, |message| match message {
        ServerMessage::PublicLobbies { lobbies } => Some(lobbies),
        _ => None,
    })
    .await
}

/// Poll the matchmaker until it has let `player` go, without a fixed sleep
/// (MAT-4).
async fn wait_until_unqueued(host: &EngineLobbyHost, player: PlayerId) {
    let waited = tokio::time::timeout(ANSWER, async {
        while host.matchmaking_active(player).await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    assert!(
        waited.is_ok(),
        "MAT-4: the disconnect must take the player out of the queue"
    );
}

/// The expire instant a test uses: past any deadline the pair just received
/// (MAT-3, MAT-5).
fn after_accept_window() -> Instant {
    Instant::now() + MATCH_ACCEPT_TIMEOUT + Duration::from_secs(1)
}

// ---------------------------------------------------------------------------
// T-MAT-1: FIFO pairing into a private lobby with the preset's config
// ---------------------------------------------------------------------------

/// TEST: T-MAT-1
/// REQ: MAT-1, MAT-2, MAT-6
#[sqlx::test(migrations = "../../migrations")]
async fn t_mat_1_the_two_queued_players_pair_into_a_private_preset_lobby(pool: PgPool) {
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let mut first = harness.connect(alice).await;
    let mut second = harness.connect(bob).await;

    // MAT-6: entering the queue is reported, and the first player waits alone.
    send(&mut first, join_queue(QUICK)).await;
    assert_eq!(
        next_status(&mut first).await,
        (QueueState::Queued, 0),
        "MAT-6: joining is reported with the time already waited"
    );

    send(&mut second, join_queue(QUICK)).await;
    let host_side = paired(&mut first).await;
    let guest_side = paired(&mut second).await;

    // MAT-2: both are told about the same lobby, and R2 orders the two messages.
    assert_eq!(
        host_side.waited_secs, 0,
        "R2: the paired player is told they are no longer waiting"
    );
    assert_eq!(
        host_side.lobby_id, guest_side.lobby_id,
        "MAT-2: one lobby for the pair"
    );
    assert_eq!(
        host_side.accept_secs,
        MATCH_ACCEPT_TIMEOUT.as_secs(),
        "MAT-3: the announced accept window is MATCH_ACCEPT_TIMEOUT"
    );
    assert_eq!(
        guest_side.accept_secs,
        MATCH_ACCEPT_TIMEOUT.as_secs(),
        "MAT-3: both sides get the same window"
    );

    // MAT-1, MAT-2: the lobby carries the preset's config and is private; the
    // first-queued player is the host in seat 0 (R3).
    let snapshot = pair_seats(&mut first, host_side.snapshot).await;
    assert_eq!(
        snapshot.lobby_id, host_side.lobby_id,
        "MAT-2: the lobby is the one announced"
    );
    assert_eq!(
        snapshot.config,
        quick_config(),
        "MAT-1: a matchmade lobby carries the preset's config"
    );
    assert_eq!(
        snapshot.host, alice,
        "MAT-2: the first-queued player is the host"
    );
    assert_eq!(
        snapshot
            .seats
            .iter()
            .map(|seat| seat.player.id)
            .collect::<Vec<_>>(),
        vec![alice, bob],
        "MAT-2: both are seated, in FIFO order"
    );
    assert!(
        snapshot.private,
        "MAT-2: the pair's lobby is private, so its code is never listed"
    );

    // MAT-2: the code is generated by the server and never shown. Nothing on the
    // wire carries it — `LobbyState` publishes a `private` flag, not the code
    // (PRO-15) — so the listing is what a test can assert: it does not appear.
    let mut third = harness.connect(carol).await;
    assert!(
        public_lobbies(&mut third).await.is_empty(),
        "MAT-2: a matchmade lobby is not listed"
    );
}

// ---------------------------------------------------------------------------
// T-MAT-2: both accepts start round 0 on the host's behalf
// ---------------------------------------------------------------------------

/// TEST: T-MAT-2
/// REQ: MAT-3
#[sqlx::test(migrations = "../../migrations")]
async fn t_mat_2_both_accepts_start_the_match_on_the_hosts_behalf(pool: PgPool) {
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut first = harness.connect(alice).await;
    let mut second = harness.connect(bob).await;

    send(&mut first, join_queue(QUICK)).await;
    let _ = next_status(&mut first).await;
    send(&mut second, join_queue(QUICK)).await;
    let _ = paired(&mut second).await;
    let host_side = paired(&mut first).await;
    let _ = pair_seats(&mut first, host_side.snapshot).await;

    // MAT-3: accepting is `SetReady { ready: true }`; the second one is the one
    // that makes both Ready, so the server starts on the host's behalf.
    send(&mut first, ClientMessage::SetReady { ready: true }).await;
    send(&mut second, ClientMessage::SetReady { ready: true }).await;

    for (name, socket) in [("host", &mut first), ("guest", &mut second)] {
        match round_started(socket).await {
            Ok((round_index, participants)) => {
                assert_eq!(round_index, 0, "MAT-3: the {name} sees round 0 start");
                assert_eq!(
                    participants,
                    vec![alice, bob],
                    "MAT-3: both seated players are in round 0"
                );
            }
            Err(code) => panic!("MAT-3: the {name}'s match must start, not fail with {code:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// T-MAT-3: a missed accept cancels the lobby and requeues the other player
// ---------------------------------------------------------------------------

/// TEST: T-MAT-3
/// REQ: MAT-3, PRO-17
#[sqlx::test(migrations = "../../migrations")]
async fn t_mat_3_a_missed_accept_cancels_the_lobby_and_requeues_the_other(pool: PgPool) {
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let dave = harness.account("dave").await;
    let mut first = harness.connect(alice).await;
    let mut second = harness.connect(bob).await;
    let mut waiting = harness.connect(carol).await;
    let mut arriving = harness.connect(dave).await;

    send(&mut first, join_queue(QUICK)).await;
    let _ = next_status(&mut first).await;
    send(&mut second, join_queue(QUICK)).await;
    let _ = paired(&mut second).await;
    let host_side = paired(&mut first).await;
    // Drain the pair's joining snapshot so the frame read after the accept can
    // only be the one the accept produced.
    let before = pair_seats(&mut first, host_side.snapshot).await;
    assert!(
        !before.seats.iter().any(|seat| seat.ready),
        "LOB-7: no seat is ready before anyone accepts"
    );

    // Only the host accepts; this is the player R9 calls blameless.
    send(&mut first, ClientMessage::SetReady { ready: true }).await;
    let accepted = next_pair_state(&mut first).await;
    assert!(
        accepted.settings_locked,
        "MAT-3: the accept locks the settings"
    );
    assert!(
        accepted
            .seats
            .iter()
            .any(|seat| seat.player.id == alice && seat.ready),
        "MAT-3: the accepting player's own seat is ready"
    );

    // A third player is already waiting, so the requeued host must pass them.
    send(&mut waiting, join_queue(QUICK)).await;
    assert_eq!(
        next_status(&mut waiting).await,
        (QueueState::Queued, 0),
        "MAT-6: the third player waits"
    );

    // MAT-3: the accept window runs out on the synthetic instant (R7).
    harness.host.matchmaking_tick(after_accept_window()).await;

    // MAT-3 and R9: the blameless player is told they are queued again, then the
    // lobby ends for them (PRO-17 reuses `Cancelled`).
    assert_eq!(
        ending(&mut first).await,
        Ending::Requeued,
        "MAT-3: the player who accepted returns to the queue"
    );
    assert_eq!(
        ending(&mut first).await,
        Ending::Closed(LobbyClosedReason::Cancelled),
        "MAT-3: the pair's lobby is cancelled, not left half-full"
    );
    // MAT-3 and R9: the player who did not accept is not requeued; they are
    // charged a miss (MAT-5, T-MAT-6) and only hear the lobby end.
    assert_eq!(
        ending(&mut second).await,
        Ending::Closed(LobbyClosedReason::Cancelled),
        "MAT-3: the player who missed the accept is not requeued"
    );

    // MAT-3: "the front of the queue" is only observable by who the next
    // arrival pairs with: the requeued host is ahead of the player who was
    // already waiting.
    send(&mut arriving, join_queue(QUICK)).await;
    let next_pair = paired(&mut waiting).await;
    let snapshot = pair_seats(&mut waiting, next_pair.snapshot).await;
    assert_eq!(
        snapshot.seats[0].player.id, alice,
        "MAT-3: the requeued player is at the front, so they are seat 0"
    );
    assert_eq!(
        snapshot.seats[1].player.id, carol,
        "MAT-3: the next arrival pairs with them"
    );
}

// ---------------------------------------------------------------------------
// T-MAT-4: a queued player is in a lobby, and a disconnect leaves the queue
// ---------------------------------------------------------------------------

/// TEST: T-MAT-4
/// REQ: MAT-4, SRV-11
#[sqlx::test(migrations = "../../migrations")]
async fn t_mat_4_a_queued_player_cannot_create_or_join_and_a_disconnect_leaves(pool: PgPool) {
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let dave = harness.account("dave").await;
    let mut first = harness.connect(alice).await;
    let mut host = harness.connect(carol).await;

    send(&mut first, join_queue(QUICK)).await;
    assert_eq!(
        next_status(&mut first).await,
        (QueueState::Queued, 0),
        "MAT-6: the player is waiting"
    );

    // MAT-4: queueing counts as being in a lobby, so creating one is refused.
    send(
        &mut first,
        ClientMessage::CreateLobby {
            config: quick_config(),
            visibility: LobbyVisibility::Public,
        },
    )
    .await;
    assert_eq!(
        next_error(&mut first).await,
        ErrorCode::AlreadyInLobby,
        "MAT-4: a queued player cannot create a lobby"
    );

    // MAT-4: and neither can the queued player join someone else's.
    send(
        &mut host,
        ClientMessage::CreateLobby {
            config: quick_config(),
            visibility: LobbyVisibility::Public,
        },
    )
    .await;
    let open = next_matching(&mut host, |message| match message {
        ServerMessage::LobbyState { snapshot } => Some(snapshot),
        _ => None,
    })
    .await;
    // The reverse direction: an existing seat counts as being in a lobby too,
    // so it cannot enter a queue (the supervisor ruling for MAT-4).
    send(&mut host, join_queue(QUICK)).await;
    assert_eq!(
        next_error(&mut host).await,
        ErrorCode::AlreadyInLobby,
        "MAT-4: a seated player cannot enter a matchmaking queue"
    );
    send(
        &mut first,
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(open.lobby_id),
        },
    )
    .await;
    assert_eq!(
        next_error(&mut first).await,
        ErrorCode::AlreadyInLobby,
        "MAT-4: a queued player cannot join a lobby either"
    );

    // MAT-4: the disconnect path takes the player out of the queue. Nothing on
    // the wire reports a queue that nobody is told about, so the host's own view
    // is what the test waits on before it asserts the queue's behaviour below.
    drop(first);
    wait_until_unqueued(&harness.host, alice).await;

    // The next two arrivals pair with each other: if the dropped player were
    // still queued they would pair with `bob` and `dave` would only be told to
    // wait, so this cannot pass on a queue that kept a disconnected player.
    let mut second = harness.connect(bob).await;
    let mut third = harness.connect(dave).await;
    send(&mut second, join_queue(QUICK)).await;
    assert_eq!(
        next_status(&mut second).await,
        (QueueState::Queued, 0),
        "MAT-6: the second player waits alone"
    );
    send(&mut third, join_queue(QUICK)).await;
    let invitation = paired(&mut third).await;
    let snapshot = pair_seats(&mut third, invitation.snapshot).await;
    assert_eq!(
        snapshot
            .seats
            .iter()
            .map(|seat| seat.player.id)
            .collect::<Vec<_>>(),
        vec![bob, dave],
        "MAT-4: the disconnected player left the queue, so the next two pair"
    );
}

// ---------------------------------------------------------------------------
// T-MAT-5: players in different presets are never paired
// ---------------------------------------------------------------------------

/// TEST: T-MAT-5
/// REQ: MAT-2
#[sqlx::test(migrations = "../../migrations")]
async fn t_mat_5_players_in_different_presets_are_never_paired(pool: PgPool) {
    let harness = Harness::with_presets(pool, two_presets()).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let dave = harness.account("dave").await;
    let mut quick_one = harness.connect(alice).await;
    let mut blitz_one = harness.connect(bob).await;
    let mut quick_two = harness.connect(carol).await;

    // R1: an unknown preset is rejected rather than silently routed to `quick`.
    send(&mut quick_two, join_queue("unserved")).await;
    assert_eq!(
        next_error(&mut quick_two).await,
        ErrorCode::InvalidConfig,
        "MAT-1: an unknown preset is InvalidConfig"
    );

    send(&mut quick_one, join_queue(QUICK)).await;
    assert_eq!(
        next_status(&mut quick_one).await,
        (QueueState::Queued, 0),
        "MAT-6: the first player waits in `quick`"
    );
    send(&mut blitz_one, join_queue("blitz")).await;
    assert_eq!(
        next_status(&mut blitz_one).await,
        (QueueState::Queued, 0),
        "MAT-2: a player in another preset never pairs with them"
    );

    // Each preset pairs its own next arrival, in its own queue.
    send(&mut quick_two, join_queue(QUICK)).await;
    let quick_pair = paired(&mut quick_two).await;
    let quick_seats = pair_seats(&mut quick_two, quick_pair.snapshot).await;
    assert_eq!(
        quick_seats
            .seats
            .iter()
            .map(|seat| seat.player.id)
            .collect::<Vec<_>>(),
        vec![alice, carol],
        "MAT-2: the two `quick` players pair with each other"
    );

    let mut blitz_two = harness.connect(dave).await;
    send(&mut blitz_two, join_queue("blitz")).await;
    let blitz_pair = paired(&mut blitz_two).await;
    let blitz_seats = pair_seats(&mut blitz_two, blitz_pair.snapshot).await;
    assert_eq!(
        blitz_seats
            .seats
            .iter()
            .map(|seat| seat.player.id)
            .collect::<Vec<_>>(),
        vec![bob, dave],
        "MAT-2: the two `blitz` players pair with each other"
    );

    // MAT-2: each pair's lobby carries its own preset's config (MAT-1).
    assert_eq!(
        quick_seats.config,
        quick_config(),
        "MAT-1: the `quick` pair gets the `quick` config"
    );
    assert_eq!(
        blitz_seats.config.rounds, 1,
        "MAT-1: the `blitz` pair gets `blitz`'s config, not `quick`'s"
    );
}

// ---------------------------------------------------------------------------
// T-MAT-6: three missed accepts block queueing for five minutes
// ---------------------------------------------------------------------------

/// TEST: T-MAT-6
/// REQ: MAT-5, MAT-3
#[sqlx::test(migrations = "../../migrations")]
async fn t_mat_6_three_missed_accepts_block_queueing(pool: PgPool) {
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let mut first = harness.connect(alice).await;
    let mut second = harness.connect(bob).await;

    // MAT-5: three unanswered accepts inside the ten-minute window. Nobody
    // accepts in any of them, so R9's "the other player" has no referent and
    // neither player is requeued; both are charged one miss per pair.
    for attempt in 1..=3 {
        send(&mut first, join_queue(QUICK)).await;
        assert_eq!(
            next_status(&mut first).await,
            (QueueState::Queued, 0),
            "attempt {attempt}: the player queues again"
        );
        send(&mut second, join_queue(QUICK)).await;
        let _ = paired(&mut second).await;
        let _ = paired(&mut first).await;

        harness.host.matchmaking_tick(after_accept_window()).await;

        assert_eq!(
            ending(&mut first).await,
            Ending::Closed(LobbyClosedReason::Cancelled),
            "attempt {attempt}: MAT-3 cancels the pair nobody accepted"
        );
        assert_eq!(
            ending(&mut second).await,
            Ending::Closed(LobbyClosedReason::Cancelled),
            "attempt {attempt}: and neither player is requeued"
        );
    }

    // MAT-5: the fourth attempt is refused, and the block is what refuses it.
    send(&mut first, join_queue(QUICK)).await;
    assert_eq!(
        next_error(&mut first).await,
        ErrorCode::RateLimited,
        "MAT-5: three missed accepts block queueing"
    );

    // The window's expiry (5 minutes of blocked time, 10 minutes of history) is
    // not asserted here: the block is stored against the synthetic instant, so
    // the real clock a live `JoinQueue` reads can never reach its end. The pure
    // state machine covers both halves (`matchmaker/queue.rs`,
    // `t_mat_6_three_misses_block_for_five_minutes`).
}

// ---------------------------------------------------------------------------
// T-MAT-7: QueueStatus on joining, every 5 s while waiting, and on leaving
// ---------------------------------------------------------------------------

/// TEST: T-MAT-7
/// REQ: MAT-6
#[sqlx::test(migrations = "../../migrations")]
async fn t_mat_7_queue_status_arrives_on_join_periodically_and_on_leave(pool: PgPool) {
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let mut first = harness.connect(alice).await;

    // MAT-6: on joining.
    send(&mut first, join_queue(QUICK)).await;
    assert_eq!(
        next_status(&mut first).await,
        (QueueState::Queued, 0),
        "MAT-6: joining reports the queue immediately"
    );

    // MAT-6: every 5 s while waiting. This is the one place a T-MAT test waits
    // real time: the period is the maintenance task's, so proving it means
    // letting the task run. The lower bound is what makes it fail-able.
    let (state, waited_secs) = next_status(&mut first).await;
    assert_eq!(state, QueueState::Queued, "MAT-6: still waiting");
    assert!(
        waited_secs >= QUEUE_STATUS_INTERVAL_SECS,
        "MAT-6: the periodic status is due after {QUEUE_STATUS_INTERVAL_SECS} s, not {waited_secs} s"
    );

    // MAT-6: and on leaving.
    send(&mut first, ClientMessage::LeaveQueue).await;
    let (state, left_after) = next_status(&mut first).await;
    assert_eq!(
        state,
        QueueState::NotQueued,
        "MAT-6: leaving the queue is reported"
    );
    assert!(
        left_after >= waited_secs,
        "MAT-6: leaving reports the time actually waited ({left_after} s)"
    );

    // R13: a second leave has nothing to remove and answers the same way.
    send(&mut first, ClientMessage::LeaveQueue).await;
    assert_eq!(
        next_status(&mut first).await,
        (QueueState::NotQueued, 0),
        "R13: leaving when not queued is idempotent"
    );
}

/// MAT-6's period, taken from the matchmaker so the test cannot drift from it.
const QUEUE_STATUS_INTERVAL_SECS: u64 = QUEUE_STATUS_INTERVAL.as_secs();

// ---------------------------------------------------------------------------
// T-MAT-8: a matchmade lobby is fixed, but accepting and leaving still work
// ---------------------------------------------------------------------------

/// TEST: T-MAT-8
/// REQ: MAT-7, MAT-3, PRO-17
#[sqlx::test(migrations = "../../migrations")]
async fn t_mat_8_a_matchmade_lobby_rejects_edits_cancels_and_joins(pool: PgPool) {
    let harness = Harness::new(pool).await;
    let alice = harness.account("alice").await;
    let bob = harness.account("bob").await;
    let carol = harness.account("carol").await;
    let mut first = harness.connect(alice).await;
    let mut second = harness.connect(bob).await;
    let mut outsider = harness.connect(carol).await;

    send(&mut first, join_queue(QUICK)).await;
    let _ = next_status(&mut first).await;
    send(&mut second, join_queue(QUICK)).await;
    let _ = paired(&mut second).await;
    let host_side = paired(&mut first).await;
    let lobby_id = host_side.lobby_id;
    // Drain the pair's joining snapshot so the frame read after the accept can
    // only be the one the accept produced.
    let before = pair_seats(&mut first, host_side.snapshot).await;
    assert!(
        !before.seats.iter().any(|seat| seat.ready),
        "LOB-7: no seat is ready before anyone accepts"
    );

    // MAT-7: the settings are fixed.
    send(
        &mut first,
        ClientMessage::UpdateSettings {
            update: SettingsUpdate {
                rounds: Some(1),
                ..SettingsUpdate::default()
            },
        },
    )
    .await;
    assert_eq!(
        next_error(&mut first).await,
        ErrorCode::WrongState,
        "MAT-7: a matchmade lobby's settings are fixed"
    );

    // MAT-7: and so is its existence.
    send(&mut first, ClientMessage::CancelLobby).await;
    assert_eq!(
        next_error(&mut first).await,
        ErrorCode::WrongState,
        "MAT-7: a matchmade lobby cannot be cancelled"
    );

    // MAT-7 and HUMAN RULING R4 (the SPEC sentence for this precedence is still
    // being added by the human): a paired player naming their own lobby gets
    // `WrongState`, not the ordinary `AlreadyInLobby`.
    send(
        &mut first,
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(lobby_id),
        },
    )
    .await;
    assert_eq!(
        next_error(&mut first).await,
        ErrorCode::WrongState,
        "MAT-7: a paired player cannot join their own matchmade lobby"
    );

    // MAT-7: the same lobby refuses a client who is not in it at all.
    send(
        &mut outsider,
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(lobby_id),
        },
    )
    .await;
    assert_eq!(
        next_error(&mut outsider).await,
        ErrorCode::WrongState,
        "MAT-7: a matchmade lobby cannot be joined by anyone"
    );

    // MAT-7: accepting still works.
    send(&mut first, ClientMessage::SetReady { ready: true }).await;
    let accepted = next_pair_state(&mut first).await;
    assert!(
        accepted.settings_locked,
        "MAT-7: accepting is still allowed, and locks the settings"
    );
    assert!(
        accepted
            .seats
            .iter()
            .any(|seat| seat.player.id == alice && seat.ready),
        "MAT-7: accepting is still allowed, and shows as a ready seat"
    );

    // MAT-7: and leaving still works. R9 then requeues the player who had
    // accepted, because they were not the one who left (MAT-3).
    send(&mut second, ClientMessage::LeaveLobby).await;
    assert_eq!(
        ending(&mut first).await,
        Ending::Requeued,
        "MAT-3: the blameless partner returns to the queue"
    );
    assert_eq!(
        ending(&mut first).await,
        Ending::Closed(LobbyClosedReason::Cancelled),
        "MAT-3: leaving cancels the pair's lobby (PRO-17)"
    );
    assert_eq!(
        ending(&mut second).await,
        Ending::Closed(LobbyClosedReason::Cancelled),
        "MAT-3: the player who left is not requeued"
    );
}
