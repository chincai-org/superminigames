//! Match formation and protocol actions (MAT-1..MAT-3, MAT-6).

use superminigames_core::ids::{LobbyId, PlayerId};
use superminigames_protocol::ErrorCode;
use superminigames_protocol::server_msg::{QueueState, ServerMessage};
use tokio::time::Instant;

use crate::http::error::ApiError;

use super::queue::{Matchmaker, Pairing};
use super::{MATCH_ACCEPT_TIMEOUT, MatchAction};

/// Enters a preset queue and returns the actions to run after releasing HostInner.
pub(super) fn join_actions(
    maker: &mut Matchmaker,
    player: PlayerId,
    preset: &str,
    now: Instant,
    already_in_lobby: bool,
) -> Result<Vec<MatchAction>, ApiError> {
    let (state, waited_secs, pairing) = maker.join(player, preset, now, already_in_lobby)?;
    let Some(pairing) = pairing else {
        return Ok(vec![MatchAction::Send {
            player,
            message: ServerMessage::QueueStatus { state, waited_secs },
        }]);
    };
    let config = maker
        .preset_config(&pairing.preset)
        .ok_or_else(|| ApiError::new(ErrorCode::InvalidConfig, "unknown matchmaking preset"))?;
    Ok(vec![MatchAction::CreatePair { pairing, config }])
}

/// The two ordered messages sent after both seats are in the private lobby (R2).
pub(super) fn pair_created_actions(pairing: &Pairing, lobby_id: LobbyId) -> Vec<MatchAction> {
    let mut actions = Vec::with_capacity(4);
    for entry in [&pairing.first, &pairing.second] {
        actions.push(MatchAction::Send {
            player: entry.player,
            message: ServerMessage::QueueStatus {
                state: QueueState::NotQueued,
                waited_secs: 0,
            },
        });
        actions.push(MatchAction::Send {
            player: entry.player,
            message: ServerMessage::MatchFound {
                lobby_id,
                accept_secs: MATCH_ACCEPT_TIMEOUT.as_secs(),
            },
        });
    }
    actions
}
