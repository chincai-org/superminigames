//! The premove queue (LAT-4, UIX-5, T-UIX-2, GAM-13).
//!
//! There is no premove message (PRO-12): a premove is one ordinary
//! `ClientMessage::GameInput` held back until the opponent's move arrives, and
//! then sent in the same call that processed that move, with no added delay
//! (LAT-4). The server validates it exactly like any move, so an illegal or
//! out-of-turn premove is answered `InputRejected` and costs no clock time
//! (GAM-13), which is what makes this queue safe.
//!
//! The whole rule set lives here, and [`crate::ClientState`] holds the single
//! slot:
//! - a move can be queued only while it is *not* this player's turn (UIX-5);
//! - exactly one premove is held at a time;
//! - the queue is cleared on any rejection (LAT-4) and when the round ends or the
//!   phase leaves [`Phase::InRound`] (LAT-4);
//! - a premove is never sent for a finished game, an ended round or while it is
//!   still this player's own turn.
//!
//! SPEC-GAP: LAT-4 and UIX-5 fix how a premove is held and released but not what
//! a second queue gesture does. This client replaces the held premove, because
//! UIX-5 makes cancelling one gesture and a second gesture otherwise needs a
//! cancel first.

use superminigames_protocol::{Phase, ServerMessage};

use crate::state::{ClientError, ClientState};

/// What happens to the held premove after one message (LAT-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// Keep it queued.
    Hold,
    /// Drop it: an input was rejected, or the round, match or lobby ended.
    Clear,
    /// Send it now: the opponent's move arrived and the turn is this player's.
    Send,
}

/// Whether a premove may be queued now (UIX-5, LAT-4).
pub fn can_queue(state: &ClientState) -> bool {
    queue_refusal(state).is_none()
}

/// Why a premove cannot be queued now, or `None` when it can (UIX-5, LAT-4).
pub fn queue_refusal(state: &ClientState) -> Option<ClientError> {
    let Some(round) = state.round() else {
        return Some(ClientError::NoRound);
    };
    if state.phase() != Some(Phase::InRound) {
        return Some(ClientError::NoRound);
    }
    if !round.is_participant {
        return Some(ClientError::NotParticipant);
    }
    // Only the opponent's turn leaves a move to hold: during this player's turn
    // the move goes out at once, and an unknown turn is refused rather than
    // guessed (LAT-8).
    if state.is_my_turn() != Some(false) {
        return Some(ClientError::NotOpponentTurn);
    }
    None
}

/// What [`Release`] one message causes (LAT-4, T-LAT-3, T-UIX-2).
///
/// It is asked *after* the mirror took the message, so the turn the message
/// delivered is the one that decides. TEST: T-LAT-3, T-UIX-2.
pub fn release_after(state: &ClientState, message: &ServerMessage) -> Release {
    // LAT-4: any rejection clears the queue. GAM-13 promises it costs no clock, so
    // nothing else happens (T-LAT-3).
    if matches!(message, ServerMessage::InputRejected { .. }) {
        return Release::Clear;
    }
    // LAT-4: the game ends, the round is scored or skipped, or the lobby closes.
    if matches!(
        message,
        ServerMessage::RoundScored { .. }
            | ServerMessage::RoundSkipped { .. }
            | ServerMessage::MatchFinished { .. }
            | ServerMessage::LobbyClosed { .. }
    ) {
        return Release::Clear;
    }
    // LAT-4: the phase left `InRound`, so no round is running any more.
    if matches!(message, ServerMessage::Resync { phase, .. } if *phase != Phase::InRound) {
        return Release::Clear;
    }
    if matches!(message, ServerMessage::GameEvent { .. }) {
        // GME-10: a non-zero state byte in the payload means the game ended, which
        // LAT-4 clears the queue for. The replay drops to `None` for that reason.
        if state
            .round()
            .is_some_and(|round| round.side_to_move().is_none())
        {
            return Release::Clear;
        }
        // LAT-4, T-LAT-3: the opponent's move just handed the turn over, so the
        // held premove goes out in this same call.
        if state.has_premove()
            && state.phase() == Some(Phase::InRound)
            && state.is_my_turn() == Some(true)
        {
            return Release::Send;
        }
    }
    Release::Hold
}
