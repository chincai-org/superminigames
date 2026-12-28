//! The xiangqi wire codec (XQ-3, XQ-4, GME-5, GME-10).
//!
//! Actions are the bytes the client sends; events are the bytes the game
//! broadcasts. The engine only forwards both (GME-5, GME-10).

use superminigames_core::game::{GameAction, Payload};

use crate::clock::Clocks;
use crate::rules::Termination;
use crate::state::Move;

/// Move action tag (XQ-3).
pub const ACTION_MOVE: u8 = 0;
/// Resign action tag (XQ-4).
pub const ACTION_RESIGN: u8 = 1;
/// Offer-draw action tag (XQ-4).
pub const ACTION_OFFER_DRAW: u8 = 2;
/// Accept-draw action tag (XQ-4).
pub const ACTION_ACCEPT_DRAW: u8 = 3;
/// Decline-draw action tag (XQ-4).
pub const ACTION_DECLINE_DRAW: u8 = 4;

/// The action bytes on the wire, decoded (XQ-3, XQ-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `[0, from, to]` (XQ-3).
    Move(Move),
    /// `[1]` (XQ-4).
    Resign,
    /// `[2]` (XQ-4).
    OfferDraw,
    /// `[3]` (XQ-4).
    AcceptDraw,
    /// `[4]` (XQ-4).
    DeclineDraw,
}

/// Why a payload is not a xiangqi action.
///
/// The text is what `InputRejected` carries (GAM-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed {
    /// Which rule the payload broke.
    pub kind: MalformedKind,
}

/// The malformed-payload cases the codec distinguishes (XQ-3, XQ-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MalformedKind {
    /// No bytes at all.
    Empty,
    /// `[0, ...]` without exactly three bytes.
    MoveLength,
    /// An intersection outside 0 to 89, or a move from a square to itself.
    Square,
    /// A single-byte tag that is not 1 to 4.
    Tag,
    /// A payload that is neither a move nor a recognised tag.
    Shape,
}

impl Malformed {
    /// The reason text for `GameEvent::InputRejected` (GAM-13).
    pub fn reason(self) -> &'static str {
        match self.kind {
            MalformedKind::Empty => "empty action",
            MalformedKind::MoveLength => "a move is three bytes: [0, from, to]",
            MalformedKind::Square => "intersection outside 0..=89",
            MalformedKind::Tag => "unknown action tag",
            MalformedKind::Shape => "unknown action shape",
        }
    }
}

/// Decode an action payload (XQ-3, XQ-4).
///
/// # Errors
/// [`Malformed`] for any payload the game does not accept; the caller reports
/// it as `InputRejected` (GAM-5).
pub fn decode_action(action: &GameAction) -> Result<Action, Malformed> {
    let bytes = action.0.as_slice();
    match bytes {
        [] => Err(Malformed {
            kind: MalformedKind::Empty,
        }),
        [ACTION_MOVE, from, to] => {
            if *from > 89 || *to > 89 {
                return Err(Malformed {
                    kind: MalformedKind::Square,
                });
            }
            if *from == *to {
                return Err(Malformed {
                    kind: MalformedKind::Square,
                });
            }
            Ok(Action::Move(Move::new(*from, *to)))
        }
        [ACTION_MOVE, ..] => Err(Malformed {
            kind: MalformedKind::MoveLength,
        }),
        [ACTION_RESIGN] => Ok(Action::Resign),
        [ACTION_OFFER_DRAW] => Ok(Action::OfferDraw),
        [ACTION_ACCEPT_DRAW] => Ok(Action::AcceptDraw),
        [ACTION_DECLINE_DRAW] => Ok(Action::DeclineDraw),
        [tag] if *tag > ACTION_DECLINE_DRAW => Err(Malformed {
            kind: MalformedKind::Tag,
        }),
        _ => Err(Malformed {
            kind: MalformedKind::Shape,
        }),
    }
}

/// The bytes of a decoded action, as they go into an event (GME-10).
pub fn encode_action(action: Action) -> Vec<u8> {
    match action {
        Action::Move(mv) => vec![ACTION_MOVE, mv.from, mv.to],
        Action::Resign => vec![ACTION_RESIGN],
        Action::OfferDraw => vec![ACTION_OFFER_DRAW],
        Action::AcceptDraw => vec![ACTION_ACCEPT_DRAW],
        Action::DeclineDraw => vec![ACTION_DECLINE_DRAW],
    }
}

/// Build the GME-10 broadcast: the applied action bytes, both remaining clocks
/// as `u32` little-endian (Red first, then Black), then the state byte.
///
/// A client reads the last nine bytes as `[clocks; 8][state; 1]` and the rest
/// as the action it acknowledges.
pub fn encode_event(action: &[u8], clocks: Clocks, termination: Option<Termination>) -> Payload {
    let [red, black] = clocks.both();
    let mut payload = Vec::with_capacity(action.len() + 9);
    payload.extend_from_slice(action);
    payload.extend_from_slice(&red.to_le_bytes());
    payload.extend_from_slice(&black.to_le_bytes());
    payload.push(termination.map_or(0, Termination::state_byte));
    Payload(payload)
}
