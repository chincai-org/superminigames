//! SHG-3/SHG-4 wire codec and GME-10 broadcast encoding.

use crate::clock::Clocks;
use crate::rules::Termination;
use crate::state::{Move, PieceKind};
use superminigames_core::game::{GameAction, GameEvent, Payload};

/// Move action tag (SHG-3).
pub const ACTION_MOVE: u8 = 0;
/// Resignation action tag (SHG-4).
pub const ACTION_RESIGN: u8 = 1;
/// Draw offer action tag (SHG-4).
pub const ACTION_OFFER_DRAW: u8 = 2;
/// Draw acceptance action tag (SHG-4).
pub const ACTION_ACCEPT_DRAW: u8 = 3;
/// Draw decline action tag (SHG-4).
pub const ACTION_DECLINE_DRAW: u8 = 4;

/// Decoded player input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Move(Move),
    Resign,
    OfferDraw,
    AcceptDraw,
    DeclineDraw,
}

/// Payload validation error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Malformed {
    pub kind: MalformedKind,
}

/// Specific malformed payload category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MalformedKind {
    Empty,
    MoveLength,
    Square,
    Promotion,
    Drop,
    Tag,
    Shape,
}

impl Malformed {
    /// Text for an `InputRejected` event.
    pub const fn reason(self) -> &'static str {
        match self.kind {
            MalformedKind::Empty => "empty action",
            MalformedKind::MoveLength => "a move is five bytes: [0, from, to, promote, drop]",
            MalformedKind::Square => "square outside 0..=80",
            MalformedKind::Promotion => "promotion flag must be 0 or 1",
            MalformedKind::Drop => "invalid drop encoding",
            MalformedKind::Tag => "unknown action tag",
            MalformedKind::Shape => "unknown action shape",
        }
    }
}

/// Decode an action payload according to SHG-3 and SHG-4.
pub fn decode_action(action: &GameAction) -> Result<Action, Malformed> {
    match action.0.as_slice() {
        [] => Err(Malformed {
            kind: MalformedKind::Empty,
        }),
        [ACTION_MOVE, from, to, promote, drop] => {
            if *to >= 81 || (*from != 0xff && *from >= 81) {
                return Err(Malformed {
                    kind: MalformedKind::Square,
                });
            }
            if *promote > 1 {
                return Err(Malformed {
                    kind: MalformedKind::Promotion,
                });
            }
            let mv = if *from == 0xff {
                let Some(kind) = PieceKind::from_code(*drop) else {
                    return Err(Malformed {
                        kind: MalformedKind::Drop,
                    });
                };
                if *promote != 0 {
                    return Err(Malformed {
                        kind: MalformedKind::Drop,
                    });
                }
                Move::drop(kind, *to)
            } else {
                if *drop != 0 || *from == *to {
                    return Err(Malformed {
                        kind: MalformedKind::Drop,
                    });
                }
                Move::with_promotion(*from, *to, *promote == 1)
            };
            Ok(Action::Move(mv))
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

/// Encode a decoded action as specified by SHG-3/SHG-4.
pub fn encode_action(action: Action) -> Vec<u8> {
    match action {
        Action::Move(mv) => vec![
            ACTION_MOVE,
            mv.from,
            mv.to,
            u8::from(mv.promote),
            mv.drop.map_or(0, PieceKind::code),
        ],
        Action::Resign => vec![ACTION_RESIGN],
        Action::OfferDraw => vec![ACTION_OFFER_DRAW],
        Action::AcceptDraw => vec![ACTION_ACCEPT_DRAW],
        Action::DeclineDraw => vec![ACTION_DECLINE_DRAW],
    }
}

/// Build the GME-10 broadcast: action, clocks in Sente/Gote order, then status.
pub fn encode_event(action: &[u8], clocks: Clocks, termination: Option<Termination>) -> GameEvent {
    let [sente, gote] = clocks.both();
    let mut payload = Vec::with_capacity(action.len() + 9);
    payload.extend_from_slice(action);
    payload.extend_from_slice(&sente.to_le_bytes());
    payload.extend_from_slice(&gote.to_le_bytes());
    payload.push(termination.map_or(0, Termination::state_byte));
    GameEvent::Broadcast(Payload(payload))
}
