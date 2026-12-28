//! Server-owned lobby actors, routing and matchmaking boundary (T3.5).
//!
//! One engine actor per lobby (SRV-1): the server assigns the ids, draws the
//! match seed (SRV-10), keeps the `PlayerId -> LobbyId` and `JoinCode -> LobbyId`
//! indexes (SRV-11, SRV-14), never waits on a socket while an engine is working
//! (SRV-7) and never drops a command into a full inbox (SRV-12).
//!
//! The account store is read for one thing: the username a [`Player`] carries.
//! Names appear in `LobbySnapshot` and in the public list (PRO-15), so they are
//! taken from the account row rather than invented.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use rand::TryRng;
use rand::rngs::SysRng;
use superminigames_core::config::{MAX_PLAYERS, MatchConfig, SettingsUpdate};
use superminigames_core::game::{GameEvent, GameFactory};
use superminigames_core::ids::{GameId, JoinCode, LobbyId, MatchId, Player, PlayerId, Visibility};
use superminigames_engine::Phase as EnginePhase;
use superminigames_engine::actor::{
    Command, DEFAULT_EVENT_CAPACITY, EngineEvent, EngineInit, EngineOptions, TickObserver,
    spawn_engine_observed_with_event_capacity,
};
use superminigames_engine::error::{EngineError, InputError, LobbyError};
use superminigames_engine::registry::GameRegistry;
use superminigames_engine::report::{
    LobbySnapshot as EngineLobbySnapshot, PlayerStatus as EnginePlayerStatus, RoundRecord,
    SkipReason as EngineSkipReason, Standing,
};
use superminigames_protocol::client_msg::{
    ClientMessage, LobbyConfig, LobbyRef, LobbyVisibility, SettingsUpdate as WireSettingsUpdate,
};
use superminigames_protocol::error_code::ErrorCode;
use superminigames_protocol::server_msg::{
    LobbyClosedReason, Phase, PlayerPoints, PlayerStatus, PublicLobby, QueueState, RankEntry, Seat,
    ServerMessage, SkipReason, Standing as WireStanding,
};
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::Instant;
use tracing::Instrument;
use uuid::Uuid;

use crate::http::auth::lock;
use crate::http::error::ApiError;
use crate::limits::{LOBBY_CREATE, RateLimiter};
use crate::metrics::Metrics;
use crate::storage::{FinishedMatch, MatchWriter, PgStore};
use crate::supervisor::{Admission, Supervisor};
use crate::ws::host::{AttachError, ConnectionId, Frame, HostFuture, LobbyHost, Outbound};

use super::directory::{DirectoryError, LobbyDirectory, LobbyEntry, LobbySummary};
use super::fanout::Fanout;
use crate::matchmaker::{
    self,
    queue::{Departure, Matchmaker, Pairing, PendingPair},
};

/// Hands the engine's LAT-2 intervals to the server's metric set (OBS-3).
///
/// The engine owns the only place that sees both ends of the interval, so it
/// reports through this seam and the server keeps one recorder. Recording is a
/// single atomic histogram update and performs no I/O (LAT-3).
pub struct MetricsTickObserver {
    metrics: Arc<Metrics>,
}

impl MetricsTickObserver {
    /// Wraps the server's metric set.
    pub fn new(metrics: Arc<Metrics>) -> Self {
        Self { metrics }
    }
}

impl TickObserver for MetricsTickObserver {
    fn observe(&self, game: &GameId, elapsed: std::time::Duration) {
        self.metrics.observe_tick_latency(&game.0, elapsed);
    }
}

/// Match reporting seam (T3.5, T6.1).
///
/// The engine publishes a [`MatchReport`] that carries no time, so the host adds
/// the two UTC instants the storage layer persists (STO-2) before handing it on.
/// `report` is called from the lobby's event pump and MUST NOT block on I/O
/// (STO-6): the T6.1 writer only enqueues.
pub trait MatchSink: Send + Sync + 'static {
    /// Hands one finished match to whatever persists or accounts for it.
    fn report(&self, finished: FinishedMatch);
}

/// Default reporting emits a structured event and does not perform I/O.
#[derive(Default)]
pub struct TracingMatchSink;

impl MatchSink for TracingMatchSink {
    fn report(&self, finished: FinishedMatch) {
        let report = &finished.report;
        tracing::info!(
            match_id = %report.match_id.0,
            lobby_id = %report.lobby_id.0,
            rounds = report.rounds.len(),
            ended_early = report.ended_early,
            started_at = %finished.started_at,
            ended_at = %finished.ended_at,
            "match finished"
        );
    }
}

/// Persists every finished match through the bounded T6.1 writer (STO-6).
pub struct StorageMatchSink {
    writer: MatchWriter,
}

impl StorageMatchSink {
    /// Wraps the writer the storage module spawned.
    pub fn new(writer: MatchWriter) -> Self {
        Self { writer }
    }
}

impl MatchSink for StorageMatchSink {
    fn report(&self, finished: FinishedMatch) {
        // STO-6: a full queue is a database that has been unreachable long
        // enough to back up. Nothing in the match path may wait on it, so the
        // report is dropped and the failure is logged with its match.
        let match_id = finished.report.match_id.0;
        let lobby_id = finished.report.lobby_id.0;
        if !self.writer.try_send(finished) {
            tracing::error!(
                %match_id,
                %lobby_id,
                pending = self.writer.pending(),
                "the match report queue is full and the report is dropped"
            );
        }
    }
}

/// The games a lobby's engine may select (TYP-2, LOB-12).
///
/// A [`GameRegistry`] owns one prototype per game and is deliberately not
/// `Clone`, so the host keeps the factories and builds a fresh registry for every
/// lobby: one prototype per actor, no shared game state.
pub struct GameSet {
    factories: Vec<GameFactory>,
}

impl GameSet {
    /// The games this build serves.
    ///
    /// M4 and M5 pass the game crates' factories; an empty set means no game is
    /// selectable yet, which is the truth for a build without a game.
    pub fn new(factories: Vec<GameFactory>) -> Self {
        Self { factories }
    }

    /// The `GameId` of every game this set serves, sorted (WSP-4, TYP-2).
    ///
    /// `platform_host` builds the set from a literal list of factories, so this
    /// is what pins "every game crate this build serves" against the spec's
    /// five ids (GME-1) in a test (T-WSP-4).
    pub fn game_ids(&self) -> Vec<String> {
        self.registry()
            .games()
            .iter()
            .map(|game| game.id().0.clone())
            .collect()
    }

    /// A registry holding one prototype of every game in this set (TYP-3).
    fn registry(&self) -> GameRegistry {
        let mut registry = GameRegistry::new();
        for factory in &self.factories {
            // Two factories for one `GameId` are a wiring error in the caller
            // (TYP-2); the registry keeps the first and the log says so.
            if let Err(error) = registry.register(*factory) {
                tracing::error!(%error, "a game factory was rejected while building a lobby");
            }
        }
        registry
    }
}

/// How the host drives its engine actors (SRV-1, SRV-10, SEC-9).
pub struct HostOptions {
    /// The engine's own settings (ARC-2, REP-3).
    pub engine: EngineOptions,
    /// How many live connections one account may hold (SEC-9).
    pub max_connections_per_account: usize,
    /// A fixed match seed for tests and debug builds (SRV-10).
    pub debug_seed: Option<u64>,
    /// Matchmaking presets this host serves (MAT-1; tests may add a preset).
    pub matchmaking_presets: BTreeMap<String, LobbyConfig>,
    /// The engine's outbound event depth (ARC-8); `None` is the engine default.
    ///
    /// Tests set a tiny value so one burst of events fills the channel and the
    /// ARC-10 overload path runs end to end. `EngineOptions` cannot carry it
    /// because `section 3` fixes that shape.
    pub event_capacity: Option<usize>,
}

/// Whether a lobby was created by a human or by the matchmaker (MAT-7).
///
/// T3.6 refuses `UpdateSettings`, `CancelLobby` and `JoinLobby` on a matchmade
/// lobby with `WrongState`, which it can only do if the difference is recorded
/// here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreationKind {
    Hand,
    Matchmade,
}

/// What the server must remember about a lobby besides the engine's own state.
struct RuntimeLobby {
    /// Seated players with their names, mirrored from the engine's snapshots.
    players: BTreeMap<PlayerId, Player>,
    /// Held while the match runs, released when the entry is dropped (PERF-7).
    ///
    /// Nothing reads the guard: dropping it is what frees the slot.
    _admission: Option<Admission>,
    creation: CreationKind,
    /// The room the host holds, so `host_left` can be told from a plain leave.
    host: PlayerId,
    phase: EnginePhase,
    round_index: u32,
    participants: Vec<PlayerId>,
    /// Participants whose round ended early: an expired reconnect grace or a
    /// mid-round `Leave` (PRS-6, PRS-7, LOB-17). Cleared at every
    /// `RoundStarting`, so it only ever describes the current round.
    left_round: Vec<PlayerId>,
    totals: Vec<PlayerPoints>,
    statuses: BTreeMap<PlayerId, PlayerStatus>,
    /// The engine's last `LobbyChanged`, which is what a resync sends (PRO-14).
    snapshot: Option<EngineLobbySnapshot>,
    /// Why this lobby is about to close, recorded before the engine is asked to
    /// cancel because the engine publishes the cancellation before it answers
    /// (PRO-17).
    pending_close: Option<LobbyClosedReason>,
    /// Server UTC instant of `PhaseChanged(Starting)`, which is what STO-2
    /// stores as `matches.started_at`. `None` until the match actually starts.
    started_at: Option<DateTime<Utc>>,
    /// Monotonic instant of the current `RoundStarting`, which is what the
    /// OBS-3 round-duration histogram measures from. `None` between rounds.
    round_started_at: Option<Instant>,
}

impl RuntimeLobby {
    /// The connected players a lobby message goes to (PRO-17).
    fn recipients(&self) -> Vec<PlayerId> {
        self.players.keys().copied().collect()
    }
}

/// The accounts with a `JoinLobby` in flight (SRV-11).
///
/// The directory only records a seat once the engine has accepted the join, so
/// two joins of one account would both see an empty index. A reservation is
/// taken under the same lock as that check, and [`JoinReservation`]'s `Drop`
/// gives it back on every exit path: an engine error, a directory error and a
/// panic all take the same path, which is what keeps the index honest without a
/// cleanup step per branch.
#[derive(Debug, Default)]
struct JoinReservations {
    held: Mutex<BTreeSet<PlayerId>>,
}

impl JoinReservations {
    /// Reserves `player`, or answers `None` when a join for them is in flight.
    fn hold(self: &Arc<Self>, player: PlayerId) -> Option<JoinReservation> {
        let mut held = lock(&self.held);
        if !held.insert(player) {
            return None;
        }
        Some(JoinReservation {
            held: Arc::clone(self),
            player,
        })
    }

    /// Whether a join for `player` is in flight.
    fn contains(&self, player: PlayerId) -> bool {
        lock(&self.held).contains(&player)
    }
}

/// One in-flight join; dropping it frees the reservation (SRV-11).
struct JoinReservation {
    held: Arc<JoinReservations>,
    player: PlayerId,
}

impl Drop for JoinReservation {
    fn drop(&mut self) {
        lock(&self.held.held).remove(&self.player);
    }
}

struct HostInner {
    directory: LobbyDirectory,
    runtime: BTreeMap<LobbyId, RuntimeLobby>,
    create_limits: BTreeMap<PlayerId, RateLimiter>,
    /// Every live connection, seated or not (SRV-7).
    connections: Fanout,
    /// The queue and pending accepts share the host's lobby-state lock (MAT-2).
    matchmaker: Matchmaker,
}

/// The concrete WebSocket lobby host (SRV-1, SRV-11, SRV-14).
pub struct EngineLobbyHost {
    inner: Arc<AsyncMutex<HostInner>>,
    /// Joins in flight, which the directory cannot see yet (SRV-11).
    reservations: Arc<JoinReservations>,
    supervisor: Arc<Supervisor>,
    store: PgStore,
    games: GameSet,
    options: HostOptions,
    sink: Arc<dyn MatchSink>,
}

impl EngineLobbyHost {
    /// The host a live server runs, reporting to [`TracingMatchSink`].
    pub fn new(
        supervisor: Arc<Supervisor>,
        store: PgStore,
        games: GameSet,
        options: HostOptions,
    ) -> Self {
        Self::with_sink(
            supervisor,
            store,
            games,
            options,
            Arc::new(TracingMatchSink),
        )
    }

    /// [`EngineLobbyHost::new`] with a reporting sink chosen by the caller.
    pub fn with_sink(
        supervisor: Arc<Supervisor>,
        store: PgStore,
        games: GameSet,
        options: HostOptions,
        sink: Arc<dyn MatchSink>,
    ) -> Self {
        Self {
            inner: Arc::new(AsyncMutex::new(HostInner {
                directory: LobbyDirectory::new(),
                runtime: BTreeMap::new(),
                create_limits: BTreeMap::new(),
                connections: Fanout::default(),
                matchmaker: Matchmaker::new(options.matchmaking_presets.clone()),
            })),
            reservations: Arc::new(JoinReservations::default()),
            supervisor,
            store,
            games,
            options,
            sink,
        }
    }

    /// The join code of a lobby, if it has one (SRV-14, LOB-3).
    ///
    /// Nothing on the wire carries a code to anyone yet, so this is the read the
    /// invite path and the lobby tests use. It reports the directory's view, not
    /// the host's.
    pub async fn join_code(&self, lobby_id: LobbyId) -> Option<JoinCode> {
        self.inner.lock().await.directory.join_code(lobby_id)
    }

    /// The `Player` a `PlayerId` names, resolved from its account row.
    ///
    /// A missing row or a failing lookup is `ServerBusy`: a lobby cannot be built
    /// without the name that `LobbySnapshot` and the public list carry (PRO-15),
    /// and inventing one would publish a wrong name.
    async fn player(&self, id: PlayerId) -> Result<Player, ApiError> {
        match self.store.account_by_id(id.0).await {
            Ok(Some(account)) => Ok(Player {
                id,
                name: account.username,
            }),
            Ok(None) => Err(api(
                ErrorCode::ServerBusy,
                "the account is no longer available",
            )),
            Err(error) => {
                tracing::error!(%error, "cannot read the account behind a lobby command");
                Err(api(
                    ErrorCode::ServerBusy,
                    "the account store is unavailable",
                ))
            }
        }
    }

    /// Creates the lobby, its actor and its event pump (SRV-1).
    async fn create(
        &self,
        player: Player,
        config: LobbyConfig,
        visibility: LobbyVisibility,
        creation: CreationKind,
        requested_lobby_id: Option<LobbyId>,
    ) -> Result<LobbyId, ApiError> {
        let mut guard = self.inner.lock().await;
        // SRV-11: a join for this account may be in flight, in which case it will
        // be seated as soon as its own engine accepts.
        if guard.directory.contains_player(player.id)
            || self.reservations.contains(player.id)
            || (creation == CreationKind::Hand && guard.matchmaker.is_active(player.id))
        {
            return Err(api(
                ErrorCode::AlreadyInLobby,
                "the player is already in a lobby or queue",
            ));
        }
        // Revalidate while holding the state lock immediately before committing
        // a matchmade lobby: the pair may have been abandoned during name lookup.
        if creation == CreationKind::Matchmade
            && requested_lobby_id.is_none_or(|id| !guard.matchmaker.is_creating(id))
        {
            return Err(api(
                ErrorCode::ServerBusy,
                "the pair is no longer waiting for its lobby",
            ));
        }
        // R11: a matchmaker-formed pair must not consume the hand-created lobby quota.
        if creation == CreationKind::Hand
            && !guard
                .create_limits
                .entry(player.id)
                .or_insert_with(|| RateLimiter::new(LOBBY_CREATE))
                .check("create")
        {
            return Err(api(ErrorCode::RateLimited, "too many lobby creations"));
        }
        let admission = self
            .supervisor
            .try_admit()
            .map_err(|_| api(ErrorCode::ServerBusy, "the server is busy"))?;
        let (visibility, is_public, code) = match visibility {
            LobbyVisibility::Public => (Visibility::Public, true, None),
            LobbyVisibility::Private => {
                let code = fresh_join_code(&guard.directory)?;
                (Visibility::Private(code.clone()), false, Some(code))
            }
        };
        let summary = LobbySummary {
            host_name: player.name.clone(),
            seats_taken: 1,
            max_seats: MAX_PLAYERS as u8,
            rounds: config.rounds,
            round_time_limit_secs: config.round_time_limit_secs,
        };
        let lobby_id = requested_lobby_id.unwrap_or_else(|| LobbyId(Uuid::new_v4()));
        let match_id = MatchId(Uuid::new_v4());
        // SRV-10: the seed is drawn here and never comes from a client. The
        // match seed itself is drawn again at `StartMatch`.
        let match_config = config.with_seed(self.options.debug_seed.unwrap_or_else(random_seed));
        // OBS-3/T-LAT-5: the actor reports its LAT-2 interval here, so the
        // metric has a call site on the real input path.
        let tick_observer = Arc::new(MetricsTickObserver::new(Arc::clone(
            self.supervisor.metrics(),
        )));
        let mut handle = spawn_engine_observed_with_event_capacity(
            EngineInit {
                lobby_id,
                match_id,
                host: player.clone(),
                config: match_config.clone(),
                visibility,
                registry: self.games.registry(),
                options: self.options.engine,
            },
            self.options
                .event_capacity
                .unwrap_or(DEFAULT_EVENT_CAPACITY),
            Some(tick_observer),
        )
        .map_err(map_lobby)?;
        let events = handle.subscribe();
        let handle = Arc::new(handle);
        guard
            .directory
            .insert(
                lobby_id,
                player.id,
                LobbyEntry {
                    handle: Arc::clone(&handle),
                    summary,
                    is_public,
                    join_code: code.clone(),
                },
            )
            .map_err(map_directory)?;
        let snapshot = opening_snapshot(lobby_id, &player, &match_config, !is_public);
        guard.runtime.insert(
            lobby_id,
            RuntimeLobby {
                players: [(player.id, player.clone())].into_iter().collect(),
                _admission: Some(admission),
                creation,
                host: player.id,
                phase: EnginePhase::Lobby,
                round_index: 0,
                participants: Vec::new(),
                left_round: Vec::new(),
                totals: Vec::new(),
                statuses: [(player.id, PlayerStatus::Present)].into_iter().collect(),
                snapshot: Some(snapshot.clone()),
                pending_close: None,
                started_at: None,
                round_started_at: None,
            },
        );
        // PRO-7: the creator learns the lobby they just made. This is not a
        // resync — nothing was missed — so the state comes first.
        guard.connections.send_to(
            player.id,
            &ServerMessage::LobbyState {
                snapshot: wire_snapshot(&snapshot),
            },
        );
        // PRO-21: the creator of a private lobby is its host, so the code drawn
        // for it above reaches them and nobody else. MAT-2: a matchmade lobby's
        // code is generated by the server but never shown to players, so only a
        // hand-created private lobby tells its host here.
        if let Some(code) = code.filter(|_| creation == CreationKind::Hand) {
            guard
                .connections
                .send_to(player.id, &ServerMessage::LobbyCode { code });
        }
        let inner = Arc::clone(&self.inner);
        let sink = Arc::clone(&self.sink);
        let metrics = self.supervisor.metrics();
        // OBS-3: one lobby was created, counted once every fallible step above
        // has succeeded so a refused create is not a lobby.
        metrics.lobby_created();
        // OBS-1: one span per lobby carries both correlation ids, and every
        // event the pump emits below inherits them. `lobby_id` is also on the
        // span because the engine's own events are logged from inside it.
        let span = tracing::info_span!(
            "lobby",
            match_id = %match_id.0,
            lobby_id = %lobby_id.0
        );
        tokio::spawn(
            event_pump(inner, lobby_id, match_id, events, sink, metrics.clone()).instrument(span),
        );
        Ok(lobby_id)
    }

    /// Forwards one command to a lobby's engine without ever blocking on it
    /// (SRV-12).
    async fn send_command(&self, lobby_id: LobbyId, command: Command) -> Result<(), ApiError> {
        let handle = {
            let guard = self.inner.lock().await;
            guard
                .directory
                .lobby(lobby_id)
                .map(|entry| Arc::clone(&entry.handle))
        }
        .ok_or_else(|| api(ErrorCode::LobbyNotFound, "the lobby no longer exists"))?;
        handle.try_send(command).await.map_err(map_engine)
    }

    /// Sends the four resync messages PRO-14 orders (LobbyState, Resync,
    /// ScoreUpdate, then one PlayerStatus per player).
    async fn resync(&self, player: PlayerId, lobby_id: LobbyId, outbound: &Outbound) {
        let guard = self.inner.lock().await;
        let Some(runtime) = guard.runtime.get(&lobby_id) else {
            return;
        };
        let Some(snapshot) = runtime.snapshot.as_ref() else {
            return;
        };
        // PRO-14: `is_participant` is false once the player left the round
        // (PRS-7), which the engine reports as their status.
        let is_participant = runtime.participants.contains(&player)
            && !runtime.left_round.contains(&player)
            && runtime.statuses.get(&player) != Some(&PlayerStatus::Removed);
        let hint = phase_hint(runtime.phase);
        send_one(
            outbound,
            ServerMessage::LobbyState {
                snapshot: wire_snapshot(snapshot),
            },
            hint,
        );
        send_one(
            outbound,
            ServerMessage::Resync {
                phase: protocol_phase(runtime.phase),
                round_index: runtime.round_index,
                is_participant,
            },
            None,
        );
        send_one(
            outbound,
            ServerMessage::ScoreUpdate {
                totals: runtime.totals.clone(),
            },
            None,
        );
        for (player, status) in &runtime.statuses {
            send_one(
                outbound,
                ServerMessage::PlayerStatus {
                    player: *player,
                    status: *status,
                },
                None,
            );
        }
        // PRO-21: the re-attach is complete, so the player it was written for
        // learns the code once more if they host a private lobby — after the four
        // PRO-14 messages. Nobody else ever does. MAT-2: a matchmade lobby's code
        // is never shown to players, so a host re-attach does not send it either.
        if runtime.host == player && snapshot.private && runtime.creation != CreationKind::Matchmade
        {
            let code = guard
                .directory
                .lobby(lobby_id)
                .and_then(|entry| entry.join_code.clone());
            if let Some(code) = code {
                send_one(outbound, ServerMessage::LobbyCode { code }, None);
            }
        }
    }

    /// Records why a lobby is about to close, before the engine is asked to
    /// close it (PRO-17).
    async fn set_close_reason(&self, lobby_id: LobbyId, reason: LobbyClosedReason) {
        let mut guard = self.inner.lock().await;
        if let Some(runtime) = guard.runtime.get_mut(&lobby_id) {
            runtime.pending_close = Some(reason);
        }
    }

    /// Takes back a recorded reason after the command that would have used it
    /// failed, so a later idle timeout is not reported as this reason.
    async fn clear_close_reason(&self, lobby_id: LobbyId) {
        let mut guard = self.inner.lock().await;
        if let Some(runtime) = guard.runtime.get_mut(&lobby_id) {
            runtime.pending_close = None;
        }
    }

    /// The code a lobby is reachable by, drawing one the first time it turns
    /// private (SRV-4, LOB-3).
    async fn join_code_for(&self, lobby_id: LobbyId) -> Option<JoinCode> {
        let mut guard = self.inner.lock().await;
        if let Some(code) = guard
            .directory
            .lobby(lobby_id)
            .and_then(|entry| entry.join_code.clone())
        {
            return Some(code);
        }
        let code = fresh_join_code(&guard.directory).ok()?;
        guard.directory.set_join_code(lobby_id, code.clone());
        Some(code)
    }

    /// Whether this lobby was made by the matchmaker (MAT-7).
    async fn is_matchmade(&self, lobby_id: LobbyId) -> bool {
        let guard = self.inner.lock().await;
        is_matchmade_locked(&guard, lobby_id)
    }

    /// Hands one message to one player's connection, wherever they are (SRV-7).
    async fn send_to(&self, player: PlayerId, message: ServerMessage) {
        let guard = self.inner.lock().await;
        guard.connections.send_to(player, &message);
    }

    /// One matchmaking message to one player (R2, MAT-6).
    ///
    /// The matchmaker's traffic is one message per player, never a broadcast to
    /// a lobby, so `matchmaker::apply_actions` is handed this rather than the
    /// fanout.
    pub(crate) async fn matchmaking_send(&self, player: PlayerId, message: ServerMessage) {
        self.send_to(player, message).await;
    }

    /// Builds the private lobby a pair agreed to share and seats both players
    /// (MAT-2).
    ///
    /// The lobby id and the accept window are the ones the queue drew, so the
    /// `MatchFound` both players receive names the lobby that exists. A failure
    /// before both seats are in puts the pair back at the FRONT of its queue: a
    /// busy server must not cost a pair its place (MAT-3, R9).
    pub(crate) async fn matchmaking_create_pair(
        &self,
        pairing: Pairing,
        config: LobbyConfig,
        now: Instant,
    ) -> Result<(), ApiError> {
        match self.seat_pair(&pairing, config, now).await {
            Ok(()) => Ok(()),
            Err(error) => {
                self.abandon_pair(&pairing, now).await;
                Err(error)
            }
        }
    }

    /// Creates the pair's lobby, seats the guest and opens the accept window.
    async fn seat_pair(
        &self,
        pairing: &Pairing,
        config: LobbyConfig,
        now: Instant,
    ) -> Result<(), ApiError> {
        // A leave during the build abandons the pair (MAT-4): the lobby must not
        // appear for two players who are no longer waiting together, and the
        // abandoned pair has already been requeued by the leave.
        if !self
            .inner
            .lock()
            .await
            .matchmaker
            .is_creating(pairing.lobby_id)
        {
            return Err(api(
                ErrorCode::ServerBusy,
                "the pair is no longer waiting for its lobby",
            ));
        }
        // Both names are read before a seat exists (PRO-15): a lobby named after
        // a player whose account row is gone would publish a wrong name.
        let first = self.player(pairing.first.player).await?;
        let second = self.player(pairing.second.player).await?;
        let host = first.id;
        let lobby_id = self
            .create(
                first,
                config,
                LobbyVisibility::Private,
                CreationKind::Matchmade,
                Some(pairing.lobby_id),
            )
            .await?;
        // LOB-3: the guest enters through the code the server drew — the only way
        // into a private lobby, and one no client is ever shown (MAT-2) — so the
        // pair never needs a code on the wire.
        let Some(code) = self.join_code(lobby_id).await else {
            self.close_pair_lobby(lobby_id, host).await;
            return Err(api(
                ErrorCode::ServerBusy,
                "the pair's lobby has no join code",
            ));
        };
        if let Err(error) = self.join(second.id, LobbyRef::Code(code), true).await {
            self.close_pair_lobby(lobby_id, host).await;
            return Err(error);
        }
        // Both seats are in, so the pair is committed: the state machine starts
        // the accept window and R2's two messages go out.
        {
            let mut guard = self.inner.lock().await;
            guard.matchmaker.pair_created(pairing, now);
        }
        let actions = matchmaker::pair_created(pairing, lobby_id);
        matchmaker::apply_actions(self, actions, now).await;
        Ok(())
    }

    /// Puts a pair whose build failed back at the front of its queue (MAT-3, R9).
    ///
    /// Only the pair drawn for `pairing.lobby_id` is touched, and only while it
    /// is still in flight: a pair that ended some other way has already requeued
    /// whoever was blameless.
    async fn abandon_pair(&self, pairing: &Pairing, now: Instant) {
        let requeued: Vec<(PlayerId, u64)> = {
            let mut guard = self.inner.lock().await;
            if !guard.matchmaker.is_creating(pairing.lobby_id) {
                return;
            }
            guard.matchmaker.pairing_failed(pairing, now);
            [pairing.first.player, pairing.second.player]
                .into_iter()
                .map(|player| {
                    let waited = guard.matchmaker.waiting_secs(player, now);
                    (player, waited.unwrap_or_default())
                })
                .collect()
        };
        // MAT-6: both are waiting again, and they are told rather than left to
        // infer it from silence.
        for (player, waited_secs) in requeued {
            self.matchmaking_send(
                player,
                ServerMessage::QueueStatus {
                    state: QueueState::Queued,
                    waited_secs,
                },
            )
            .await;
        }
    }

    /// Closes a pair's lobby on the host's behalf (MAT-2, MAT-3).
    ///
    /// LOB-10 lets only the host cancel, and the reason is recorded first so the
    /// players hear the same `Cancelled` a `CancelLobby` produces (PRO-17).
    async fn close_pair_lobby(&self, lobby_id: LobbyId, host: PlayerId) {
        self.set_close_reason(lobby_id, LobbyClosedReason::Cancelled)
            .await;
        if let Err(error) = self
            .send_command(lobby_id, Command::Cancel { player: host })
            .await
        {
            tracing::warn!(
                lobby_id = ?lobby_id,
                code = ?error.code(),
                "a pair's lobby could not be cancelled"
            );
            self.clear_close_reason(lobby_id).await;
        }
    }

    /// Cancels a pair's lobby after the accept window ran out (MAT-3, R9).
    ///
    /// Every player in `requeue` is already back at the front of its queue; this
    /// is what tells them, and what closes the lobby they were sent to. The
    /// pending pair itself was taken by the same transition that produced the
    /// action.
    pub(crate) async fn matchmaking_cancel_pair(
        &self,
        lobby_id: LobbyId,
        pair: PendingPair,
        requeue: Vec<PlayerId>,
        now: Instant,
    ) {
        let notifying: Vec<(PlayerId, u64)> = {
            let guard = self.inner.lock().await;
            requeue
                .into_iter()
                .map(|player| {
                    let waited = guard.matchmaker.waiting_secs(player, now);
                    (player, waited.unwrap_or_default())
                })
                .collect()
        };
        for (player, waited_secs) in notifying {
            self.matchmaking_send(
                player,
                ServerMessage::QueueStatus {
                    state: QueueState::Queued,
                    waited_secs,
                },
            )
            .await;
        }
        self.close_pair_lobby(lobby_id, pair.host).await;
    }

    /// Starts a matchmade lobby's match on the host's behalf (MAT-3).
    ///
    /// No client sends `StartMatch` for a matchmade lobby: the two `SetReady`
    /// answers are the whole agreement.
    pub(crate) async fn matchmaking_start(&self, lobby_id: LobbyId, host: PlayerId) {
        // SRV-10: the seed is drawn here, never taken from a client.
        let seed = self.options.debug_seed.unwrap_or_else(random_seed);
        if let Err(error) = self
            .send_command(lobby_id, Command::StartMatch { player: host, seed })
            .await
        {
            tracing::warn!(
                lobby_id = ?lobby_id,
                code = ?error.code(),
                "the matchmaker could not start the pair's match"
            );
        }
    }

    /// One matchmaking maintenance pass: waiting statuses, expired accepts and
    /// the MAT-5 window (MAT-3, MAT-5, MAT-6).
    ///
    /// Public because a test drives a synthetic `now` (R7, T-MAT-3, T-MAT-6);
    /// the maintenance task is the only production caller.
    pub async fn matchmaking_tick(&self, now: Instant) {
        let actions = {
            let mut guard = self.inner.lock().await;
            matchmaker::tick(&mut guard.matchmaker, now)
        };
        matchmaker::apply_actions(self, actions, now).await;
    }

    /// Whether the matchmaker still holds this player: waiting, paired, or in a
    /// pair whose lobby is being built (MAT-4).
    ///
    /// A queued player has no seat and no lobby, so nothing else on the wire
    /// shows the queue membership this read does. The lobby tests use it to wait
    /// for a disconnect to take effect before they assert what the queue does
    /// next (T-MAT-4).
    pub async fn matchmaking_active(&self, player: PlayerId) -> bool {
        self.inner.lock().await.matchmaker.is_active(player)
    }

    /// Applies a departure from the queue to the lobby layer (MAT-3, MAT-4, R9).
    ///
    /// A waiting player has no lobby to close. A player who left a pair whose
    /// lobby exists closes that lobby on the host's behalf, and the partner who
    /// had already accepted returns to the front of the queue.
    async fn apply_departure(&self, departure: Departure, now: Instant) {
        match departure {
            Departure::NotQueued | Departure::LeftQueue { .. } => {}
            Departure::LeftPair {
                lobby_id,
                pair,
                requeue,
            } => {
                self.matchmaking_cancel_pair(lobby_id, pair, requeue, now)
                    .await;
            }
        }
    }
}

impl LobbyHost for EngineLobbyHost {
    fn name(&self) -> &'static str {
        "engine-lobby-host"
    }

    fn attach(
        &self,
        player: PlayerId,
        outbound: Outbound,
    ) -> HostFuture<'_, Result<(), AttachError>> {
        Box::pin(async move {
            let lobby_id = {
                let mut guard = self.inner.lock().await;
                if guard.connections.count(player) >= self.options.max_connections_per_account {
                    return Err(AttachError::TooManyConnections);
                }
                guard.connections.insert(player, outbound.clone());
                guard.directory.lobby_for_player(player)
            };
            let Some(lobby_id) = lobby_id else {
                // A connection without a lobby is the normal first state: the
                // client has not created or joined anything yet.
                return Ok(());
            };
            // PRO-14: the four messages go out before the engine is told about
            // the new connection, so nothing can interleave with them.
            self.resync(player, lobby_id, &outbound).await;
            match self
                .send_command(
                    lobby_id,
                    Command::Connection {
                        player,
                        connected: true,
                    },
                )
                .await
            {
                Ok(()) => Ok(()),
                Err(error) => {
                    // The upgrade is refused, so this connection never reaches
                    // `detach`: give the queue back here.
                    self.inner
                        .lock()
                        .await
                        .connections
                        .remove_one(player, outbound.id());
                    if error.code() == ErrorCode::ServerBusy {
                        Err(AttachError::Busy)
                    } else {
                        Err(AttachError::Gone)
                    }
                }
            }
        })
    }

    fn detach(&self, player: PlayerId, connection: ConnectionId) -> HostFuture<'_, ()> {
        Box::pin(async move {
            let (lobby_id, departure) = {
                let mut guard = self.inner.lock().await;
                // SRV-3: only the last connection of an account says goodbye, so a
                // second tab does not read as a disconnect. The detach names the
                // socket that closed (SEC-9), so the survivor keeps its queue and
                // never reads the close as "the lobby is gone".
                if guard.connections.remove_one(player, connection) != 0 {
                    // Another connection of this account is still open, so
                    // nobody departs and the queue is left alone.
                    (None, Departure::NotQueued)
                } else {
                    // MAT-4: a disconnect leaves the queue. This runs before the
                    // "no lobby" case below, because a waiting player has no
                    // lobby and a paired one has a lobby that has to close (R9).
                    let now = Instant::now();
                    let departure = matchmaker::leave_queue(&mut guard.matchmaker, player, now);
                    let departure = if matches!(departure, Departure::NotQueued) {
                        matchmaker::leave_pair(&mut guard.matchmaker, player, now)
                    } else {
                        departure
                    };
                    let lobby_id = guard.directory.lobby_for_player(player);
                    // LOB-15 and LOB-11: in `Phase::Lobby` a disconnect frees the
                    // seat, and the host's departure cancels the lobby. The reason
                    // is recorded before the engine finds out (PRO-17).
                    if let Some(lobby_id) = lobby_id
                        && let Some(runtime) = guard.runtime.get_mut(&lobby_id)
                        && runtime.host == player
                        && runtime.phase == EnginePhase::Lobby
                    {
                        runtime.pending_close = Some(LobbyClosedReason::HostLeft);
                    }
                    (lobby_id, departure)
                }
            };
            // A pair whose lobby is closing needs no presence event from this
            // socket: the engine is about to lose the whole lobby (MAT-3).
            let closing = matches!(departure, Departure::LeftPair { .. });
            self.apply_departure(departure, Instant::now()).await;
            let Some(lobby_id) = lobby_id.filter(|_| !closing) else {
                return;
            };
            // ARC-10, SRV-12: the disconnect is best effort here, because the
            // socket task must not wait on an engine that is behind. A busier
            // inbox answers `Busy` without enqueuing, so the player stays
            // registered and the seat stays taken until the LOB-16 idle timeout
            // frees it; mid-round no reconnect grace starts either. That is a
            // degraded recovery, not a lost connection, and the log is what makes
            // it visible (OBS-1).
            if let Err(error) = self
                .send_command(
                    lobby_id,
                    Command::Connection {
                        player,
                        connected: false,
                    },
                )
                .await
            {
                tracing::warn!(
                    player = ?player,
                    lobby_id = ?lobby_id,
                    code = ?error.code(),
                    "the engine did not take the disconnect; only the idle timeout frees the seat"
                );
            }
        })
    }

    fn dispatch(
        &self,
        player: PlayerId,
        message: ClientMessage,
        lag_credit_ms: u32,
    ) -> HostFuture<'_, Result<(), ApiError>> {
        Box::pin(async move {
            let lobby_id = self.inner.lock().await.directory.lobby_for_player(player);
            match message {
                ClientMessage::CreateLobby { config, visibility } => {
                    if lobby_id.is_some() {
                        return Err(api(
                            ErrorCode::AlreadyInLobby,
                            "the player is already in a lobby",
                        ));
                    }
                    let player = self.player(player).await?;
                    self.create(player, config, visibility, CreationKind::Hand, None)
                        .await?;
                    Ok(())
                }
                ClientMessage::ListPublicLobbies => {
                    let lobbies = {
                        let guard = self.inner.lock().await;
                        guard
                            .directory
                            .public_lobbies()
                            .map(|(id, entry)| public_lobby(id, entry))
                            .collect()
                    };
                    self.send_to(player, ServerMessage::PublicLobbies { lobbies })
                        .await;
                    Ok(())
                }
                ClientMessage::JoinLobby { target } => self.join_client(player, target).await,
                ClientMessage::SetReady { ready } => {
                    let lobby_id = seated(lobby_id)?;
                    // MAT-3: accepting a pair is exactly `SetReady { ready:
                    // true }`, and the engine still owns the ready flags, so it
                    // is told first and the matchmaker second.
                    if !self.is_matchmade(lobby_id).await {
                        return self
                            .send_command(lobby_id, Command::SetReady { player, ready })
                            .await;
                    }
                    self.send_command(lobby_id, Command::SetReady { player, ready })
                        .await?;
                    let actions = {
                        let mut guard = self.inner.lock().await;
                        matchmaker::accept(&mut guard.matchmaker, player, lobby_id, ready)
                    };
                    matchmaker::apply_actions(self, actions, Instant::now()).await;
                    Ok(())
                }
                ClientMessage::UpdateSettings { update } => {
                    self.update_settings(player, seated(lobby_id)?, update)
                        .await
                }
                ClientMessage::CancelLobby => {
                    let lobby_id = seated(lobby_id)?;
                    if self.is_matchmade(lobby_id).await {
                        return Err(api(ErrorCode::WrongState, "matchmade lobbies are fixed"));
                    }
                    self.set_close_reason(lobby_id, LobbyClosedReason::Cancelled)
                        .await;
                    match self
                        .send_command(lobby_id, Command::Cancel { player })
                        .await
                    {
                        Ok(()) => Ok(()),
                        Err(error) => {
                            self.clear_close_reason(lobby_id).await;
                            Err(error)
                        }
                    }
                }
                ClientMessage::StartMatch => {
                    let lobby_id = seated(lobby_id)?;
                    // SRV-10: a fresh 64-bit seed from the OS CSPRNG, never from
                    // client input, and only handed over with `StartMatch`.
                    let seed = self.options.debug_seed.unwrap_or_else(random_seed);
                    self.send_command(lobby_id, Command::StartMatch { player, seed })
                        .await
                }
                ClientMessage::LeaveLobby => {
                    let lobby_id = seated(lobby_id)?;
                    // MAT-3: while a pair is waiting to accept, leaving cancels
                    // the pair exactly as `LeaveQueue` does, so the blameless
                    // partner goes back to the front. The engine is not sent the
                    // half departure that would leave a one-seat private lobby.
                    let now = Instant::now();
                    let departure = if self.is_matchmade(lobby_id).await {
                        let mut guard = self.inner.lock().await;
                        matchmaker::leave_pair(&mut guard.matchmaker, player, now)
                    } else {
                        Departure::NotQueued
                    };
                    if matches!(departure, Departure::LeftPair { .. }) {
                        self.apply_departure(departure, now).await;
                        return Ok(());
                    }
                    let is_host = {
                        let guard = self.inner.lock().await;
                        guard
                            .runtime
                            .get(&lobby_id)
                            .is_some_and(|runtime| runtime.host == player)
                    };
                    if is_host {
                        self.set_close_reason(lobby_id, LobbyClosedReason::HostLeft)
                            .await;
                    }
                    let result = self.send_command(lobby_id, Command::Leave { player }).await;
                    if result.is_err() && is_host {
                        self.clear_close_reason(lobby_id).await;
                    }
                    result
                }
                ClientMessage::GameInput { action } => {
                    let lobby_id = seated(lobby_id)?;
                    // SRV-9: the measured credit rides on every input. LAT-2 is
                    // timed inside the actor, which is the only place that sees
                    // the dequeue and the queued events.
                    self.send_command(
                        lobby_id,
                        Command::Input {
                            player,
                            action,
                            lag_credit_ms,
                            received_at: tokio::time::Instant::now(),
                        },
                    )
                    .await
                }
                ClientMessage::JoinQueue { preset } => {
                    // MAT-4, SRV-11: a seat, or a join in flight, already makes
                    // this player busy; the queue is refused before it is asked.
                    if lobby_id.is_some() {
                        return Err(api(
                            ErrorCode::AlreadyInLobby,
                            "the player is already in a lobby",
                        ));
                    }
                    let now = Instant::now();
                    let actions = {
                        let mut guard = self.inner.lock().await;
                        let already_in_lobby = guard.directory.contains_player(player)
                            || self.reservations.contains(player);
                        matchmaker::join(
                            &mut guard.matchmaker,
                            player,
                            &preset,
                            now,
                            already_in_lobby,
                        )?
                    };
                    matchmaker::apply_actions(self, actions, now).await;
                    Ok(())
                }
                ClientMessage::LeaveQueue => {
                    let now = Instant::now();
                    let (departure, waited_secs) = {
                        let mut guard = self.inner.lock().await;
                        let departure = matchmaker::leave_queue(&mut guard.matchmaker, player, now);
                        let waited_secs = match departure {
                            Departure::LeftQueue { waited_secs } => waited_secs,
                            _ => 0,
                        };
                        (departure, waited_secs)
                    };
                    self.apply_departure(departure, now).await;
                    // MAT-6: leaving is reported too, and R13 answers a player
                    // who was not waiting with the same message.
                    self.matchmaking_send(
                        player,
                        ServerMessage::QueueStatus {
                            state: QueueState::NotQueued,
                            waited_secs,
                        },
                    )
                    .await;
                    Ok(())
                }
                ClientMessage::Ping { .. } => Ok(()),
            }
        })
    }
}

impl EngineLobbyHost {
    /// Seats a client in an existing lobby (LOB-2, LOB-3, SRV-11).
    async fn join_client(&self, player: PlayerId, target: LobbyRef) -> Result<(), ApiError> {
        self.join(player, target, false).await
    }

    /// Seats a player in an existing lobby (LOB-2, LOB-3, SRV-11).
    ///
    /// `matchmade_seat` is true only for the matchmaker's own seating of a pair
    /// (MAT-2).
    async fn join(
        &self,
        player: PlayerId,
        target: LobbyRef,
        matchmade_seat: bool,
    ) -> Result<(), ApiError> {
        // HUMAN RULING R4 (SPEC sentence pending): a player who received
        // MatchFound gets WrongState for that match before the ordinary seated
        // check; any other probe retains the private-lobby InvalidJoinCode path.
        if !matchmade_seat
            && let LobbyRef::Id(id) = target
            && self.is_matchmade(id).await
        {
            return Err(api(
                ErrorCode::WrongState,
                "matchmade lobbies cannot be joined",
            ));
        }
        let (lobby_id, handle, code, _reservation) = {
            let guard = self.inner.lock().await;
            if guard.directory.contains_player(player) {
                return Err(api(
                    ErrorCode::AlreadyInLobby,
                    "the player is already in a lobby",
                ));
            }
            // MAT-4 and R10: a queued player counts as being in a lobby
            // (SRV-11), so they cannot join one either until they leave the
            // queue. The matchmaker's own seating of a pair is the exception.
            if !matchmade_seat && guard.matchmaker.is_active(player) {
                return Err(api(
                    ErrorCode::AlreadyInLobby,
                    "the player is already in the matchmaking queue",
                ));
            }
            // SRV-11: the directory only learns the seat once the engine accepts,
            // so a second join of this account would pass the check above. The
            // reservation is taken under this same lock, before the await below.
            let reservation = self.reservations.hold(player).ok_or_else(|| {
                api(
                    ErrorCode::AlreadyInLobby,
                    "a join for this account is already in flight",
                )
            })?;
            let (lobby_id, code) = match target {
                // PRO-20: an id is what the public list hands out, so a join by
                // id carries no code. LOB-3 does the rest: a public lobby accepts
                // it and a private one answers `InvalidJoinCode`, exactly as a
                // missing code must, so a code the client never supplied is never
                // replayed for it.
                LobbyRef::Id(id) => {
                    if guard.directory.lobby(id).is_none() {
                        return Err(api(ErrorCode::LobbyNotFound, "the lobby no longer exists"));
                    }
                    (id, None)
                }
                // PRO-20: an unknown code and a wrong code answer the same way,
                // so a code never reveals whether a lobby exists.
                LobbyRef::Code(code) => {
                    let id = guard
                        .directory
                        .lobby_for_code(&code)
                        .ok_or_else(|| api(ErrorCode::InvalidJoinCode, "invalid join code"))?;
                    (id, Some(code))
                }
            };
            // MAT-7 withholds every client route into a matchmade lobby. The id
            // target was already refused before the seated check (R4); a target
            // that names one by code is refused here, once the code has resolved.
            if !matchmade_seat && is_matchmade_locked(&guard, lobby_id) {
                return Err(api(
                    ErrorCode::WrongState,
                    "matchmade lobbies cannot be joined",
                ));
            }
            let entry = guard
                .directory
                .lobby(lobby_id)
                .ok_or_else(|| api(ErrorCode::LobbyNotFound, "the lobby no longer exists"))?;
            (lobby_id, Arc::clone(&entry.handle), code, reservation)
        };
        let player = self.player(player).await?;
        // The engine validates the code and the seat count (SRV-6); the directory
        // is updated only once it has accepted, because its seat list is what the
        // other commands are routed by.
        handle
            .try_send(Command::Join {
                player: player.clone(),
                code,
            })
            .await
            .map_err(map_engine)?;
        let mut guard = self.inner.lock().await;
        guard
            .directory
            .seat_player(lobby_id, player.id)
            .map_err(map_directory)?;
        // The engine publishes the new seats before it answers, so the pump may
        // already have mirrored this player; writing it twice is harmless and
        // covers the case where the pump is still behind.
        if let Some(runtime) = guard.runtime.get_mut(&lobby_id) {
            runtime.players.insert(player.id, player.clone());
            runtime
                .statuses
                .entry(player.id)
                .or_insert(PlayerStatus::Present);
        }
        Ok(())
    }

    /// Changes lobby settings through the engine, which owns the validation
    /// (LOB-6, SRV-6).
    async fn update_settings(
        &self,
        player: PlayerId,
        lobby_id: LobbyId,
        update: WireSettingsUpdate,
    ) -> Result<(), ApiError> {
        if self.is_matchmade(lobby_id).await {
            return Err(api(ErrorCode::WrongState, "matchmade lobbies are fixed"));
        }
        // PRO-21: only the transition *into* private is news to the host, so
        // this is the state the update has to be compared against.
        let was_private = {
            let guard = self.inner.lock().await;
            guard
                .runtime
                .get(&lobby_id)
                .and_then(|runtime| runtime.snapshot.as_ref())
                .is_some_and(|snapshot| snapshot.private)
        };
        // LOB-3: the server owns join codes, so a switch to private carries a code
        // the server drew, not one the client sent.
        let mut announced = None;
        let visibility = match update.visibility {
            None => None,
            Some(LobbyVisibility::Public) => Some(Visibility::Public),
            Some(LobbyVisibility::Private) => {
                let code = self
                    .join_code_for(lobby_id)
                    .await
                    .ok_or_else(|| api(ErrorCode::ServerBusy, "no join code available"))?;
                announced = Some((code.clone(), !was_private));
                Some(Visibility::Private(code))
            }
        };
        // SRV-5: the list follows the engine's accepted state, which the pump
        // mirrors from `LobbySnapshot::private`, so a refused update (`NotHost`,
        // `SettingsLocked`) cannot change what is listed.
        self.send_command(
            lobby_id,
            Command::UpdateSettings {
                player,
                update: SettingsUpdate {
                    rounds: update.rounds,
                    round_time_limit_secs: update.round_time_limit_secs,
                    max_absent_round_starts: update.max_absent_round_starts,
                    filter: update.filter,
                    visibility,
                },
            },
        )
        .await?;
        // PRO-21: the engine accepted the change and only the host may make one
        // (LOB-13), so `player` is the account that has to learn the code.
        if let Some((code, true)) = announced {
            self.send_to(player, ServerMessage::LobbyCode { code })
                .await;
        }
        Ok(())
    }
}

/// Mirrors one engine event stream into the lobby's connections (PRO-14, PRO-17).
///
/// It also releases the lobby: an entry lives exactly as long as its actor
/// (SRV-1), so `Cancelled`, `MatchFinished` and a closed stream all remove the
/// directory entry and the runtime entry that holds the handle.
async fn event_pump(
    inner: Arc<AsyncMutex<HostInner>>,
    lobby_id: LobbyId,
    match_id: MatchId,
    mut events: tokio::sync::mpsc::Receiver<EngineEvent>,
    sink: Arc<dyn MatchSink>,
    metrics: Arc<Metrics>,
) {
    while let Some(event) = events.recv().await {
        let mut guard = inner.lock().await;
        let mut remove = false;
        {
            // The three indexes are disjoint fields, so one lobby's event can
            // touch its runtime, its directory entry and its connections without
            // taking the whole state twice.
            let HostInner {
                directory,
                runtime,
                connections,
                ..
            } = &mut *guard;
            let Some(state) = runtime.get_mut(&lobby_id) else {
                return;
            };
            match event {
                EngineEvent::LobbyChanged(snapshot) => {
                    // SRV-11: the engine's seat list is authoritative, so a seat it
                    // dropped (LOB-11, LOB-15) leaves the directory index too. The
                    // call names this lobby, so a stale snapshot cannot unseat a
                    // player who has since joined another one.
                    for player in state.players.keys().copied().collect::<Vec<_>>() {
                        if !snapshot.seats.iter().any(|(seated, _)| seated.id == player) {
                            directory.unseat_player(lobby_id, player);
                        }
                    }
                    // SRV-11: the seat is indexed from the snapshot, before the
                    // broadcast below, so a client that answers its own
                    // `LobbyState` with a command is already routable. The join
                    // seats the same player again once its command returns, which
                    // `seat_player` accepts as the same mapping.
                    // SRV-11 invariant: a seat in this lobby's snapshot maps to
                    // this lobby, or the player holds a seat in another one. The
                    // second case cannot be repaired from here — routing this
                    // player to the other lobby would answer this lobby's frames
                    // with the wrong state — so it is logged and the engine's seat
                    // stays authoritative for this lobby. `create` and `join` both
                    // refuse a second lobby before the engine sees the command
                    // (`AlreadyInLobby`), so reaching this warn means an index that
                    // disagreed with the engine, not a legal state.
                    for (seated, _) in &snapshot.seats {
                        if let Err(error) = directory.seat_player(lobby_id, seated.id) {
                            tracing::warn!(
                                ?error,
                                player = ?seated.id,
                                lobby_id = ?lobby_id,
                                "the engine seated a player the directory cannot index"
                            );
                        }
                    }
                    update_runtime_from_snapshot(state, &snapshot);
                    directory.set_seats_taken(lobby_id, snapshot.seats.len() as u8);
                    // SRV-5: visibility is the engine's answer, so only an
                    // accepted `UpdateSettings` changes what is listed.
                    directory.set_public(lobby_id, !snapshot.private);
                    state.snapshot = Some(snapshot.clone());
                    let message = ServerMessage::LobbyState {
                        snapshot: wire_snapshot(&snapshot),
                    };
                    connections.broadcast(&state.recipients(), &message, phase_hint(state.phase));
                }
                EngineEvent::PhaseChanged(phase) => {
                    state.phase = phase;
                    // STO-2: `matches.started_at` is the server's UTC instant at
                    // the transition that starts the match, not a client's clock.
                    if phase == EnginePhase::Starting {
                        state.started_at.get_or_insert_with(Utc::now);
                    }
                    let message = ServerMessage::Resync {
                        phase: protocol_phase(phase),
                        round_index: state.round_index,
                        is_participant: true,
                    };
                    connections.broadcast(&state.recipients(), &message, phase_hint(phase));
                    if phase == EnginePhase::Cancelled {
                        // PRO-17: the reason is the one the server recorded before
                        // asking; an unrecorded cancellation is LOB-16's idle
                        // timeout, the only one the engine starts by itself.
                        let reason = state
                            .pending_close
                            .unwrap_or(LobbyClosedReason::IdleTimeout);
                        connections.broadcast(
                            &state.recipients(),
                            &ServerMessage::LobbyClosed { reason },
                            None,
                        );
                        remove = true;
                    }
                }
                EngineEvent::SlotStarting { round_index } => {
                    // PRO-22: the countdown precedes `RoundStarting` so clients
                    // can show `ROUND_BREAK` before the slot begins.
                    let message = ServerMessage::RoundCountdown {
                        round_index,
                        starts_in_secs: superminigames_engine::actor::ROUND_BREAK.as_secs(),
                    };
                    connections.broadcast(&state.recipients(), &message, Some(true));
                }
                EngineEvent::RoundStarting {
                    round_index,
                    game,
                    participants,
                    time_limit_secs,
                } => {
                    // OBS-3: one round of `game` begins here, so this is where the
                    // per-game selection counter is recorded.
                    metrics.game_selected(&game.0);
                    state.phase = EnginePhase::InRound;
                    state.round_index = round_index;
                    state.participants = participants.clone();
                    state.left_round.clear();
                    state.round_started_at = Some(Instant::now());
                    let message = ServerMessage::RoundStarting {
                        round_index,
                        game_id: game.clone(),
                        game_name: game.0.clone(),
                        participants,
                        time_limit_secs,
                    };
                    connections.broadcast(&state.recipients(), &message, Some(true));
                }
                EngineEvent::Game { round_index, event } => match event {
                    // LOB-2 and PRO-9: a broadcast reaches every seated player, a
                    // directed payload only its player, and a rejection only the
                    // player whose input the game refused (PRO-17).
                    GameEvent::Broadcast(payload) => connections.broadcast(
                        &state.recipients(),
                        &ServerMessage::GameEvent { payload },
                        None,
                    ),
                    GameEvent::ToPlayer { player, payload } => {
                        connections.send_to(player, &ServerMessage::GameEvent { payload })
                    }
                    GameEvent::InputRejected { player, reason } => {
                        connections.send_to(
                            player,
                            &ServerMessage::InputRejected {
                                round_index,
                                reason,
                            },
                        );
                    }
                },
                EngineEvent::RoundDisqualified {
                    round_index,
                    player,
                } => {
                    // PRO-14: the player left this round, which is what a later
                    // `Resync { is_participant }` must report. Their presence is
                    // untouched (PRS-8), and a late event from a finished round
                    // cannot mark the current one.
                    if round_index == state.round_index && !state.left_round.contains(&player) {
                        state.left_round.push(player);
                    }
                }
                EngineEvent::PlayerStatus { player, status } => {
                    let status = map_player_status(status);
                    state.statuses.insert(player, status);
                    let message = ServerMessage::PlayerStatus { player, status };
                    connections.broadcast(&state.recipients(), &message, None);
                }
                EngineEvent::RoundFinished(record) => {
                    // OBS-3: one round ended, so its wall-clock duration is one
                    // observation. The clock is the server's monotonic one, and
                    // a round the host never saw start (`round_started_at` still
                    // `None`) contributes nothing rather than a bogus zero.
                    let duration = state
                        .round_started_at
                        .take()
                        .map(|started| started.elapsed());
                    if let Some(duration) = duration {
                        metrics.observe_round_duration(duration);
                    }
                    // OBS-2: one structured event per round carrying the index,
                    // game, participants, attempts, status and duration. The
                    // match's span already carries `match_id` and `lobby_id`
                    // (OBS-1), so these fields inherit both.
                    tracing::info!(
                        match_id = %match_id.0,
                        lobby_id = %lobby_id.0,
                        round_index = record.round_index,
                        game = record.game.as_ref().map_or("-", |game| game.0.as_str()),
                        participants = record.participants.len(),
                        attempts = record.attempts,
                        status = round_status_text(&record.status),
                        duration_ms = duration.map(|value| value.as_millis()),
                        "round finished"
                    );
                    state.phase = EnginePhase::RoundFinished;
                    state.round_index = record.round_index;
                    state.totals = score_totals(&record);
                    let message = round_message(record);
                    connections.broadcast(&state.recipients(), &message, Some(false));
                }
                EngineEvent::MatchFinished(report) => {
                    // STO-2, STO-6: the report leaves the match path here. A
                    // match the engine started without a `PhaseChanged(Starting)`
                    // has no start instant, so it is stored as an instantaneous
                    // match rather than with an invented one.
                    // OBS-3: a match reached `MatchFinished`, which is the only
                    // place the completion counter can be honest.
                    metrics.match_completed();
                    let ended_at = Utc::now();
                    let started_at = state.started_at.unwrap_or(ended_at);
                    sink.report(FinishedMatch {
                        report: report.clone(),
                        started_at,
                        ended_at,
                    });
                    let message = ServerMessage::MatchFinished {
                        ranking: report.final_ranking.iter().map(rank_entry).collect(),
                    };
                    connections.broadcast(&state.recipients(), &message, None);
                    // LOB-17: a match that ended early still closes the lobby, and
                    // every seated player hears it before the entry is released.
                    connections.broadcast(
                        &state.recipients(),
                        &ServerMessage::LobbyClosed {
                            reason: LobbyClosedReason::Cancelled,
                        },
                        None,
                    );
                    remove = true;
                }
            }
        }
        if remove {
            // MAT-3 and R9: a pair whose lobby ended leaves no pending index
            // behind. Every ordinary exit takes its pair out itself, so finding
            // one here means an exit that forgot to requeue its blameless player.
            if matchmaker::lobby_closed(&mut guard.matchmaker, lobby_id).is_some() {
                tracing::warn!(
                    lobby_id = ?lobby_id,
                    "a lobby ended while its pair was still pending"
                );
            }
            guard.directory.remove(lobby_id);
            guard.runtime.remove(&lobby_id);
            return;
        }
    }
    // ARC-10: the stream closed under the pump, which is the overload path. The
    // counter is the observable OBS-3 requires, and it is recorded before the
    // lobby is torn down so the metric is never lost with the entry.
    metrics.engine_overloaded();
    // players are told before the entry that holds the handle goes away (PRO-17).
    let mut guard = inner.lock().await;
    if matchmaker::lobby_closed(&mut guard.matchmaker, lobby_id).is_some() {
        tracing::warn!(
            lobby_id = ?lobby_id,
            "an overloaded lobby still held a pending pair"
        );
    }
    let recipients = guard
        .runtime
        .get(&lobby_id)
        .map(RuntimeLobby::recipients)
        .unwrap_or_default();
    guard.connections.broadcast(
        &recipients,
        &ServerMessage::LobbyClosed {
            reason: LobbyClosedReason::Overload,
        },
        None,
    );
    guard.directory.remove(lobby_id);
    guard.runtime.remove(&lobby_id);
}

/// A seeded 6-character code from the OS CSPRNG, retried on collision (SRV-4).
fn fresh_join_code(directory: &LobbyDirectory) -> Result<JoinCode, ApiError> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = SysRng;
    loop {
        let mut bytes = [0u8; 6];
        rng.try_fill_bytes(&mut bytes).map_err(|error| {
            api(
                ErrorCode::ServerBusy,
                format!("OS randomness is unavailable: {error}"),
            )
        })?;
        // The modulo bias of 256 over 36 is removed by rejecting bytes inside the
        // last incomplete block, so every code is equally likely (SRV-4).
        let limit = 256 - (256 % ALPHABET.len());
        if bytes.iter().any(|byte| usize::from(*byte) >= limit) {
            continue;
        }
        let code: String = bytes
            .iter()
            .map(|byte| ALPHABET[usize::from(*byte) % ALPHABET.len()] as char)
            .collect();
        let Ok(code) = JoinCode::new(code) else {
            continue;
        };
        if directory.lobby_for_code(&code).is_none() {
            return Ok(code);
        }
    }
}

/// A fresh 64-bit seed from the OS CSPRNG (SRV-10, RNG-11).
fn random_seed() -> u64 {
    let mut bytes = [0u8; 8];
    if SysRng.try_fill_bytes(&mut bytes).is_err() {
        // A failed draw must not collapse every match onto one seed; the engine
        // mixes the seed with the round index, and a zero seed is the one value an
        // attacker could predict. Panicking here would take the lobby down, so the
        // address of a heap allocation is folded in instead.
        tracing::error!("OS randomness is unavailable for the match seed");
        return fallback_seed();
    }
    u64::from_ne_bytes(bytes)
}

/// A seed drawn without the OS generator, used only when the CSPRNG fails.
fn fallback_seed() -> u64 {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tick = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let address = Box::new(0u8);
    let mixed = (std::ptr::from_ref(&*address) as usize as u64) ^ tick.rotate_left(17);
    mixed | 1
}

fn seated(lobby_id: Option<LobbyId>) -> Result<LobbyId, ApiError> {
    lobby_id.ok_or_else(|| api(ErrorCode::WrongState, "not seated in a lobby"))
}

/// Whether a lobby the caller already holds the lock for was made by the
/// matchmaker (MAT-7).
fn is_matchmade_locked(guard: &HostInner, lobby_id: LobbyId) -> bool {
    guard
        .runtime
        .get(&lobby_id)
        .is_some_and(|runtime| runtime.creation == CreationKind::Matchmade)
}

fn public_lobby(lobby_id: LobbyId, entry: &LobbyEntry) -> PublicLobby {
    PublicLobby {
        lobby_id,
        host_name: entry.summary.host_name.clone(),
        seats_taken: entry.summary.seats_taken,
        max_seats: entry.summary.max_seats,
        rounds: entry.summary.rounds,
        round_time_limit_secs: entry.summary.round_time_limit_secs,
    }
}

/// The state `Lobby::new` defines: the host alone in seat 0, unready, in
/// `Phase::Lobby` (LOB-1, LOB-4).
///
/// The engine publishes the same snapshot on its next accepted command, so this
/// is the mirror a resync sends before any command has run, not a second source
/// of truth.
fn opening_snapshot(
    lobby_id: LobbyId,
    host: &Player,
    config: &MatchConfig,
    private: bool,
) -> EngineLobbySnapshot {
    EngineLobbySnapshot {
        lobby_id,
        host: host.id,
        seats: vec![(host.clone(), false)],
        config: config.clone(),
        private,
        settings_locked: false,
    }
}

fn update_runtime_from_snapshot(runtime: &mut RuntimeLobby, snapshot: &EngineLobbySnapshot) {
    runtime.players = snapshot
        .seats
        .iter()
        .map(|(player, _)| (player.id, player.clone()))
        .collect();
    runtime.host = snapshot.host;
    // PRO-14: a `PlayerStatus` per player must exist for the seats that never had
    // one, and a player the engine dropped must stop being reported.
    runtime
        .statuses
        .retain(|player, _| runtime.players.contains_key(player));
    for player in runtime.players.keys() {
        runtime
            .statuses
            .entry(*player)
            .or_insert(PlayerStatus::Present);
    }
}

fn wire_snapshot(
    snapshot: &EngineLobbySnapshot,
) -> superminigames_protocol::server_msg::LobbySnapshot {
    // PRO-19: the wire mirror carries neither the seed nor the join code, and
    // `LobbyConfig` is `MatchConfig` without the seed (PRO-16).
    superminigames_protocol::server_msg::LobbySnapshot {
        lobby_id: snapshot.lobby_id,
        host: snapshot.host,
        seats: snapshot
            .seats
            .iter()
            .map(|(player, ready)| Seat {
                player: player.clone(),
                ready: *ready,
            })
            .collect(),
        config: LobbyConfig::from_match_config(&snapshot.config),
        private: snapshot.private,
        settings_locked: snapshot.settings_locked,
    }
}

fn protocol_phase(phase: EnginePhase) -> Phase {
    match phase {
        EnginePhase::Lobby => Phase::Lobby,
        EnginePhase::Starting => Phase::Starting,
        EnginePhase::InRound => Phase::InRound,
        EnginePhase::RoundFinished => Phase::RoundFinished,
        EnginePhase::MatchFinished => Phase::MatchFinished,
        EnginePhase::Cancelled => Phase::Cancelled,
    }
}

/// The SRV-3 ping cadence hint that travels with a frame.
fn phase_hint(phase: EnginePhase) -> Option<bool> {
    match phase {
        EnginePhase::InRound => Some(true),
        EnginePhase::Lobby
        | EnginePhase::Starting
        | EnginePhase::RoundFinished
        | EnginePhase::MatchFinished
        | EnginePhase::Cancelled => Some(false),
    }
}

fn map_player_status(status: EnginePlayerStatus) -> PlayerStatus {
    match status {
        EnginePlayerStatus::Present => PlayerStatus::Present,
        EnginePlayerStatus::Away => PlayerStatus::Away,
        EnginePlayerStatus::Removed => PlayerStatus::Removed,
    }
}

fn rank_entry(entry: &superminigames_engine::report::RankEntry) -> RankEntry {
    RankEntry {
        player: entry.player,
        rank: entry.rank,
        total_points: entry.total_points,
        standing: match entry.standing {
            Standing::InMatch => WireStanding::InMatch,
            Standing::Removed => WireStanding::Removed,
        },
    }
}

fn score_totals(record: &RoundRecord) -> Vec<PlayerPoints> {
    record
        .placements
        .iter()
        .map(|(player, _, points)| PlayerPoints {
            player: *player,
            points: *points,
        })
        .collect()
}

/// The OBS-2 round status as one lowercase word, for the structured round log.
///
/// A skipped round keeps its reason, because "skipped" alone does not say
/// whether the pool was empty or the game aborted (FLR-4, RND-3, RND-4).
fn round_status_text(status: &superminigames_engine::report::RoundStatus) -> &'static str {
    use superminigames_engine::report::{RoundStatus, SkipReason};
    match status {
        RoundStatus::Scored => "scored",
        RoundStatus::Forfeit => "forfeit",
        RoundStatus::Skipped(reason) => match reason {
            SkipReason::NotEnoughPlayers => "skipped_not_enough_players",
            SkipReason::EmptyPool => "skipped_empty_pool",
            SkipReason::StartFailed => "skipped_start_failed",
            SkipReason::NoResults => "skipped_no_results",
            SkipReason::InvalidReport => "skipped_invalid_report",
            SkipReason::GameAborted => "skipped_game_aborted",
        },
    }
}

fn round_message(record: RoundRecord) -> ServerMessage {
    match record.status {
        superminigames_engine::report::RoundStatus::Scored
        | superminigames_engine::report::RoundStatus::Forfeit => ServerMessage::RoundScored {
            round_index: record.round_index,
            placements: record
                .placements
                .iter()
                .map(
                    |(player, place, _)| superminigames_protocol::server_msg::Placement {
                        player: *player,
                        place: *place,
                    },
                )
                .collect(),
            points: score_totals(&record),
            forfeit: record.forfeited,
        },
        superminigames_engine::report::RoundStatus::Skipped(reason) => {
            ServerMessage::RoundSkipped {
                round_index: record.round_index,
                reason: match reason {
                    EngineSkipReason::NotEnoughPlayers => SkipReason::NotEnoughPlayers,
                    EngineSkipReason::EmptyPool => SkipReason::EmptyPool,
                    EngineSkipReason::StartFailed => SkipReason::StartFailed,
                    EngineSkipReason::NoResults => SkipReason::NoResults,
                    EngineSkipReason::InvalidReport => SkipReason::InvalidReport,
                    EngineSkipReason::GameAborted => SkipReason::GameAborted,
                },
            }
        }
    }
}

fn api(code: ErrorCode, message: impl Into<String>) -> ApiError {
    ApiError::new(code, message)
}

fn map_engine(error: impl Into<EngineError>) -> ApiError {
    match error.into() {
        // SRV-12: the inbox was full, so the command was refused rather than
        // queued and dropped.
        EngineError::Busy => api(ErrorCode::ServerBusy, "the engine inbox is full"),
        EngineError::Lobby(error) => map_lobby(error),
        EngineError::Input(error) => api(
            match error {
                InputError::NotInRound => ErrorCode::NotInRound,
                InputError::NotParticipant => ErrorCode::NotParticipant,
                InputError::PlayerLeftRound => ErrorCode::PlayerLeftRound,
            },
            error.to_string(),
        ),
    }
}

fn map_lobby(error: LobbyError) -> ApiError {
    let message = error.to_string();
    match error {
        LobbyError::WrongState => api(ErrorCode::WrongState, message),
        LobbyError::NotHost => api(ErrorCode::NotHost, message),
        LobbyError::LobbyFull => api(ErrorCode::LobbyFull, message),
        LobbyError::InvalidJoinCode => api(ErrorCode::InvalidJoinCode, message),
        LobbyError::SettingsLocked => api(ErrorCode::SettingsLocked, message),
        LobbyError::NotAllReady => api(ErrorCode::NotAllReady, message),
        LobbyError::NotEnoughPlayers => api(ErrorCode::NotEnoughPlayers, message),
        LobbyError::UnknownPlayer => api(ErrorCode::UnknownPlayer, message),
        LobbyError::Config(_) => api(ErrorCode::InvalidConfig, message),
    }
}

fn map_directory(error: DirectoryError) -> ApiError {
    api(ErrorCode::ServerBusy, error.to_string())
}

fn send_one(outbound: &Outbound, message: ServerMessage, phase: Option<bool>) {
    match (crate::ws::codec::encode(&message), phase) {
        (Ok(bytes), Some(in_round)) => {
            let _ = outbound.try_send(Frame::with_phase(bytes, in_round));
        }
        (Ok(bytes), None) => {
            let _ = outbound.try_send(Frame::plain(bytes));
        }
        (Err(error), _) => {
            tracing::error!(%error, "cannot encode an outbound server message");
        }
    }
}
