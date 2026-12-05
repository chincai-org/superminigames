//! Server-side matchmaker: pure queue transitions and host actions (MAT-1..MAT-7).

pub mod accept;
pub mod pairing;
pub mod queue;

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use superminigames_core::config::GameFilterMode;
use superminigames_core::ids::{LobbyId, PlayerId};
use superminigames_protocol::client_msg::LobbyConfig;
use superminigames_protocol::server_msg::ServerMessage;
use tokio::time::Instant;

use crate::http::error::ApiError;
use crate::lobby::host::EngineLobbyHost;

use self::queue::{Departure, Matchmaker, Pairing, PendingPair};

pub const MATCH_ACCEPT_TIMEOUT: Duration = Duration::from_secs(15);
pub const QUEUE_STATUS_INTERVAL: Duration = Duration::from_secs(5);
pub const MATCHMAKER_TICK_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(crate) enum MatchAction {
    Send {
        player: PlayerId,
        message: ServerMessage,
    },
    CreatePair {
        pairing: Pairing,
        config: LobbyConfig,
    },
    CancelPair {
        lobby_id: LobbyId,
        pair: PendingPair,
        requeue: Vec<PlayerId>,
    },
    StartMatch {
        lobby_id: LobbyId,
        host: PlayerId,
    },
}

/// Production presets from MAT-1; tests can extend the returned table.
pub fn presets() -> BTreeMap<String, LobbyConfig> {
    let quick = LobbyConfig {
        rounds: 3,
        round_time_limit_secs: 360,
        max_absent_round_starts: 3,
        filter: GameFilterMode::BanList(Vec::new()),
    };
    [("quick".to_owned(), quick)].into_iter().collect()
}

pub(crate) async fn apply_actions(host: &EngineLobbyHost, actions: Vec<MatchAction>, now: Instant) {
    for action in actions {
        match action {
            MatchAction::Send { player, message } => host.matchmaking_send(player, message).await,
            MatchAction::CreatePair { pairing, config } => {
                // Boxed because seating the pair re-enters this function for the
                // pair's R2 messages; without the indirection the future would
                // contain itself.
                let created = Box::pin(host.matchmaking_create_pair(pairing, config, now));
                if let Err(error) = created.await {
                    tracing::warn!(code = ?error.code(), "matchmaking pair creation failed");
                }
            }
            MatchAction::CancelPair {
                lobby_id,
                pair,
                requeue,
            } => {
                host.matchmaking_cancel_pair(lobby_id, pair, requeue, now)
                    .await;
            }
            MatchAction::StartMatch {
                lobby_id,
                host: player,
            } => {
                host.matchmaking_start(lobby_id, player).await;
            }
        }
    }
}

/// Starts the sole host-owned maintenance task (R6).
pub fn spawn_maintenance(host: &Arc<EngineLobbyHost>) {
    let weak: Weak<EngineLobbyHost> = Arc::downgrade(host);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(MATCHMAKER_TICK_INTERVAL);
        loop {
            interval.tick().await;
            let Some(host) = weak.upgrade() else {
                break;
            };
            host.matchmaking_tick(Instant::now()).await;
        }
    });
}

pub(crate) fn join(
    maker: &mut Matchmaker,
    player: PlayerId,
    preset: &str,
    now: Instant,
    already_in_lobby: bool,
) -> Result<Vec<MatchAction>, ApiError> {
    pairing::join_actions(maker, player, preset, now, already_in_lobby)
}

pub(crate) fn tick(maker: &mut Matchmaker, now: Instant) -> Vec<MatchAction> {
    accept::tick(maker, now)
}

/// The R2 messages a freshly built pair receives, in order.
pub(crate) fn pair_created(pairing: &Pairing, lobby_id: LobbyId) -> Vec<MatchAction> {
    pairing::pair_created_actions(pairing, lobby_id)
}

/// Records an accept (`SetReady`) and returns the start when both are in.
pub(crate) fn accept(
    maker: &mut Matchmaker,
    player: PlayerId,
    lobby_id: LobbyId,
    ready: bool,
) -> Vec<MatchAction> {
    accept::accept_actions(maker, player, lobby_id, ready)
}

/// Applies a client's `LeaveQueue` to the queue state (MAT-6, R13).
pub(crate) fn leave_queue(maker: &mut Matchmaker, player: PlayerId, now: Instant) -> Departure {
    maker.leave_queue(player, now)
}

/// Applies a client's departure from a pair whose lobby already exists (MAT-3, R9).
pub(crate) fn leave_pair(maker: &mut Matchmaker, player: PlayerId, now: Instant) -> Departure {
    maker.leave_pair(player, now)
}

/// Forgets a pair whose lobby ended for a reason other than the accept window.
pub(crate) fn lobby_closed(maker: &mut Matchmaker, lobby_id: LobbyId) -> Option<PendingPair> {
    accept::lobby_closed(maker, lobby_id)
}
