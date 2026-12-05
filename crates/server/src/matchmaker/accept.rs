//! Pending-pair acceptance, cancellation, timeout and the MAT-5 charge (MAT-3, MAT-5).

use superminigames_core::ids::{LobbyId, PlayerId};
use superminigames_protocol::server_msg::{QueueState, ServerMessage};
use tokio::time::Instant;

use super::MatchAction;
use super::queue::{Matchmaker, PendingPair, Tick};

/// Records a ready answer and starts the match once both players accepted.
pub(super) fn accept_actions(
    maker: &mut Matchmaker,
    player: PlayerId,
    lobby_id: LobbyId,
    ready: bool,
) -> Vec<MatchAction> {
    maker
        .accept(lobby_id, player, ready)
        .map(|pair| {
            vec![MatchAction::StartMatch {
                lobby_id,
                host: pair.host,
            }]
        })
        .unwrap_or_default()
}

/// Emits due waiting statuses and cancels pairs whose accept window expired.
pub(super) fn tick(maker: &mut Matchmaker, now: Instant) -> Vec<MatchAction> {
    let Tick { statuses, expired } = maker.tick(now);
    let mut actions = statuses
        .into_iter()
        .map(|(player, waited_secs)| MatchAction::Send {
            player,
            message: ServerMessage::QueueStatus {
                state: QueueState::Queued,
                waited_secs,
            },
        })
        .collect::<Vec<_>>();
    for (lobby_id, pair) in expired {
        let (requeue, misses): (Vec<_>, Vec<_>) = [pair.host, pair.guest]
            .into_iter()
            .partition(|player| pair.accepted(*player));
        // MAT-5 charges every player who did not accept. If neither accepted,
        // neither is blameless and neither is requeued (R9's silent edge case).
        for player in misses {
            maker.charge_miss(player, now);
        }
        let pair = maker.finish_pair(lobby_id).unwrap_or(pair);
        // R9: the blameless players go back to the FRONT of the queue, host
        // first among equals. `requeue` is what the host uses to tell them;
        // the state change itself belongs to the pure machine.
        for player in requeue.iter().rev() {
            maker.requeue_front(&pair.preset, *player, now);
        }
        actions.push(MatchAction::CancelPair {
            lobby_id,
            pair,
            requeue,
        });
    }
    actions
}

/// A pair's lobby has been closed unexpectedly; remove stale pending indexes.
pub(super) fn lobby_closed(maker: &mut Matchmaker, lobby_id: LobbyId) -> Option<PendingPair> {
    maker.finish_pair(lobby_id)
}
