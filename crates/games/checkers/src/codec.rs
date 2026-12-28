//! The checkers wire codec (CHK-3, CHK-4, CHK-5, GME-10).
//!
//! Actions are the bytes the client sends; events are the bytes the game
//! broadcasts. The engine only forwards both (GME-5, GME-10).

use superminigames_core::game::{GameAction, Payload};

use crate::clock::Clocks;
use crate::rules::Termination;
use crate::state::{LAST_SQUARE, Turn};

/// Turn action tag (CHK-3).
pub const ACTION_TURN: u8 = 0;
/// Resign action tag (CHK-4).
pub const ACTION_RESIGN: u8 = 1;
/// Offer-draw action tag (CHK-4).
pub const ACTION_OFFER_DRAW: u8 = 2;
/// Accept-draw action tag (CHK-4).
pub const ACTION_ACCEPT_DRAW: u8 = 3;
/// Decline-draw action tag (CHK-4).
pub const ACTION_DECLINE_DRAW: u8 = 4;

/// The most square indices a turn can carry (CHK-3, §9).
///
/// A turn lists its start square and every landing, and a single turn can
/// capture at most nine opposing pieces on an 8x8 board, so ten indices is the
/// widest legal turn: one tag byte, one count byte and ten squares, twelve
/// bytes in all. That is one byte more than the 11-byte checkers chain DEC-76
/// records as measured; the published rule wins, so a widest legal turn is
/// accepted rather than cut off by that budget, which the 48-byte input budget
/// still covers (29 + 12 = 41).
pub const MAX_TURN_SQUARES: usize = 10;

/// The action bytes on the wire, decoded (CHK-3, CHK-4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// `[0, n, sq_1, ..., sq_n]`, the start square then every landing
    /// (CHK-3).
    Turn(Turn),
    /// `[1]` (CHK-4).
    Resign,
    /// `[2]` (CHK-4).
    OfferDraw,
    /// `[3]` (CHK-4).
    AcceptDraw,
    /// `[4]` (CHK-4).
    DeclineDraw,
}

/// Why a payload is not a checkers action.
///
/// The text is what `InputRejected` carries (GAM-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed {
    /// Which rule the payload broke.
    pub kind: MalformedKind,
}

/// The malformed-payload cases the codec distinguishes (CHK-3, CHK-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MalformedKind {
    /// No bytes at all.
    Empty,
    /// `[0, n, ...]` whose byte count is not `2 + n`.
    TurnLength,
    /// A square count outside 2 to 10.
    Count,
    /// A square outside 0 to 31.
    Square,
    /// A single-byte tag that is not 1 to 4.
    Tag,
    /// A payload that is neither a turn nor a recognised tag.
    Shape,
}

impl Malformed {
    /// The reason text for `GameEvent::InputRejected` (GAM-13).
    pub fn reason(self) -> &'static str {
        match self.kind {
            MalformedKind::Empty => "empty action",
            MalformedKind::TurnLength => "a turn is [0, n, sq_1, .., sq_n] with n square bytes",
            MalformedKind::Count => "a turn has 2 to 10 squares: a start and up to nine landings",
            MalformedKind::Square => "square outside 0..=31",
            MalformedKind::Tag => "unknown action tag",
            MalformedKind::Shape => "unknown action shape",
        }
    }
}

/// Decode an action payload (CHK-3, CHK-4).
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
        [ACTION_TURN, count, squares @ ..] => {
            let count = usize::from(*count);
            if !(2..=MAX_TURN_SQUARES).contains(&count) {
                return Err(Malformed {
                    kind: MalformedKind::Count,
                });
            }
            if squares.len() != count {
                return Err(Malformed {
                    kind: MalformedKind::TurnLength,
                });
            }
            if squares.iter().any(|square| *square > LAST_SQUARE) {
                return Err(Malformed {
                    kind: MalformedKind::Square,
                });
            }
            // A turn is its start square and then every landing, in order
            // (CHK-3, §6.1); how the piece travels follows from the path.
            Ok(Action::Turn(Turn {
                from: squares[0],
                landings: squares[1..].to_vec(),
            }))
        }
        [ACTION_TURN, ..] => Err(Malformed {
            kind: MalformedKind::TurnLength,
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
pub fn encode_action(action: &Action) -> Vec<u8> {
    match action {
        Action::Turn(turn) => {
            let count = u8::try_from(turn.landings.len() + 1).unwrap_or(u8::MAX);
            let mut bytes = Vec::with_capacity(turn.landings.len() + 2);
            bytes.push(ACTION_TURN);
            bytes.push(count);
            bytes.push(turn.from);
            bytes.extend_from_slice(&turn.landings);
            bytes
        }
        Action::Resign => vec![ACTION_RESIGN],
        Action::OfferDraw => vec![ACTION_OFFER_DRAW],
        Action::AcceptDraw => vec![ACTION_ACCEPT_DRAW],
        Action::DeclineDraw => vec![ACTION_DECLINE_DRAW],
    }
}

/// Build the GME-10 broadcast: the applied action bytes, both remaining clocks
/// as `u32` little-endian (Red first, then White), then the state byte.
///
/// A client reads the last nine bytes as `[clocks; 8][state; 1]` and the rest
/// as the action it acknowledges.
pub fn encode_event(action: &[u8], clocks: Clocks, termination: Option<Termination>) -> Payload {
    let [red, white] = clocks.both();
    let mut payload = Vec::with_capacity(action.len() + 9);
    payload.extend_from_slice(action);
    payload.extend_from_slice(&red.to_le_bytes());
    payload.extend_from_slice(&white.to_le_bytes());
    payload.push(termination.map_or(0, Termination::state_byte));
    Payload(payload)
}
