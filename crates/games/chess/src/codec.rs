//! The chess wire codec (CHS-3, CHS-4, GME-10).
//!
//! Actions are the bytes the client sends; events are the bytes the game
//! broadcasts. The engine only forwards both (GME-5, GME-10).

use superminigames_core::game::{GameAction, Payload};

use crate::clock::Clocks;
use crate::rules::Termination;
use crate::state::{Move, Promotion};

/// Move action tag (CHS-3).
pub const ACTION_MOVE: u8 = 0;
/// Resign action tag (CHS-4).
pub const ACTION_RESIGN: u8 = 1;
/// Offer-draw action tag (CHS-4).
pub const ACTION_OFFER_DRAW: u8 = 2;
/// Accept-draw action tag (CHS-4).
pub const ACTION_ACCEPT_DRAW: u8 = 3;
/// Decline-draw action tag (CHS-4).
pub const ACTION_DECLINE_DRAW: u8 = 4;

/// The action bytes on the wire, decoded (CHS-3, CHS-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// `[0, from, to, promotion]` (CHS-3).
    Move(Move),
    /// `[1]` (CHS-4).
    Resign,
    /// `[2]` (CHS-4).
    OfferDraw,
    /// `[3]` (CHS-4).
    AcceptDraw,
    /// `[4]` (CHS-4).
    DeclineDraw,
}

/// Why a payload is not a chess action.
///
/// The text is what `InputRejected` carries (GAM-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed {
    /// Which rule the payload broke.
    pub kind: MalformedKind,
}

/// The malformed-payload cases the codec distinguishes (CHS-3, CHS-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MalformedKind {
    /// No bytes at all.
    Empty,
    /// `[0, ...]` without exactly four bytes.
    MoveLength,
    /// A square outside 0 to 63.
    Square,
    /// A promotion code outside 0 to 4.
    Promotion,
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
            MalformedKind::MoveLength => "a move is four bytes: [0, from, to, promotion]",
            MalformedKind::Square => "square outside 0..=63",
            MalformedKind::Promotion => "promotion code outside 0..=4",
            MalformedKind::Tag => "unknown action tag",
            MalformedKind::Shape => "unknown action shape",
        }
    }
}

/// Decode an action payload (CHS-3, CHS-4).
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
        [ACTION_MOVE, from, to, promotion] => {
            if *from > 63 || *to > 63 {
                return Err(Malformed {
                    kind: MalformedKind::Square,
                });
            }
            if *from == *to {
                return Err(Malformed {
                    kind: MalformedKind::Square,
                });
            }
            let promotion = match Promotion::from_code(*promotion) {
                Some(promotion) => promotion,
                None => {
                    return Err(Malformed {
                        kind: MalformedKind::Promotion,
                    });
                }
            };
            Ok(Action::Move(Move {
                from: *from,
                to: *to,
                promotion,
            }))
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
        Action::Move(mv) => {
            let code = mv.promotion.code();
            vec![ACTION_MOVE, mv.from, mv.to, code]
        }
        Action::Resign => vec![ACTION_RESIGN],
        Action::OfferDraw => vec![ACTION_OFFER_DRAW],
        Action::AcceptDraw => vec![ACTION_ACCEPT_DRAW],
        Action::DeclineDraw => vec![ACTION_DECLINE_DRAW],
    }
}

/// Build the GME-10 broadcast: the applied action bytes, both remaining clocks
/// as `u32` little-endian (White first, then Black), then the state byte.
///
/// A client reads the last nine bytes as `[clocks; 8][state; 1]` and the rest
/// as the action it acknowledges.
pub fn encode_event(action: &[u8], clocks: Clocks, termination: Option<Termination>) -> Payload {
    let [white, black] = clocks.both();
    let mut payload = Vec::with_capacity(action.len() + 9);
    payload.extend_from_slice(action);
    payload.extend_from_slice(&white.to_le_bytes());
    payload.extend_from_slice(&black.to_le_bytes());
    payload.push(termination.map_or(0, Termination::state_byte));
    Payload(payload)
}
