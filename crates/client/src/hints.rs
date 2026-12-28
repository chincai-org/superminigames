//! Legal-move hints and premove checks, from the game crates' own rules (UIX-9).
//!
//! The web, desktop and mobile UIs MUST NOT keep a second copy of the game rules
//! (UIX-9), so the client asks the game crate itself: it replays the round's
//! broadcasts through that crate's rules state and then calls that crate's move
//! generator and action encoder. No legality, promotion, chain or draw rule is
//! restated here; this module only knows the shared broadcast framing of GME-10
//! (see [`crate::event`]) and the `snake_case` game ids.
//!
//! The replay starts from the round's standard start position and consumes every
//! broadcast it is given, so hints are available only once the client has seen
//! the round from its `RoundStarting`.
//!
//! SPEC-GAP: a client that reconnects mid-round cannot rebuild the position,
//! because `Resync` (PRO-14) carries the phase and the slot index but no board
//! and the broadcasts it missed are gone. `PRO-14` and `GME-10` together leave
//! the client with no way to ask for the current position, so this replay stays
//! `None` until the next `RoundStarting` and the UI shows no hints meanwhile.

use superminigames_core::game::GameAction;
use superminigames_games_checkers::{
    codec as checkers_codec, rules::CheckersState, state::Piece as CheckersPiece,
};
use superminigames_games_chess::{
    codec as chess_codec, rules::ChessState, state::Piece as ChessPiece,
};
use superminigames_games_doushouqi::{
    codec as doushouqi_codec,
    rules::DoushouqiState,
    state::{
        Animal as DoushouqiAnimal, BLACK as DOUSHOUQI_BLACK, WHITE as DOUSHOUQI_WHITE, is_den,
        is_trap_of, is_water,
    },
};
use superminigames_games_shogi::{
    codec as shogi_codec,
    rules::ShogiState,
    state::{Piece as ShogiPiece, PieceKind as ShogiPieceKind},
};
use superminigames_games_xiangqi::{
    codec as xiangqi_codec,
    rules::XiangqiState,
    state::{Piece as XiangqiPiece, in_palace},
};

/// The `GameId` of chess (GME-1).
pub const CHESS_GAME_ID: &str = superminigames_games_chess::GAME_ID;
/// The `GameId` of checkers (GME-1).
pub const CHECKERS_GAME_ID: &str = superminigames_games_checkers::GAME_ID;
/// The `GameId` of xiangqi (GME-1).
pub const XIANGQI_GAME_ID: &str = superminigames_games_xiangqi::GAME_ID;
/// The `GameId` of shogi (GME-1).
pub const SHOGI_GAME_ID: &str = superminigames_games_shogi::GAME_ID;
/// The `GameId` of doushouqi (GME-1).
pub const DOUSHOUQI_GAME_ID: &str = superminigames_games_doushouqi::GAME_ID;

/// The five game ids this crate can draw a board for, so a UI can pick one (UIX-9).
pub const GAME_IDS: [&str; 5] = [
    CHESS_GAME_ID,
    CHECKERS_GAME_ID,
    XIANGQI_GAME_ID,
    SHOGI_GAME_ID,
    DOUSHOUQI_GAME_ID,
];

/// One round replayed through the game crate that owns it (UIX-9).
///
/// Cloning it is cheap enough for a UI: the rules states are board-sized values.
#[derive(Clone, Debug)]
pub struct RoundHints {
    replay: Replay,
    /// Whether each seat has already played its first move of the round (CLK-6).
    moved: [bool; 2],
}

/// The game crate state this round is replayed through.
#[derive(Clone, Debug)]
enum Replay {
    Chess(Box<ChessState>),
    Checkers(Box<CheckersState>),
    Xiangqi(Box<XiangqiState>),
    Shogi(Box<ShogiState>),
    Doushouqi(Box<DoushouqiState>),
    /// The replay lost track, so no hint is reported rather than a wrong one.
    ///
    /// It is entered when a payload is shorter than the GME-10 suffix, when the
    /// game's own codec rejects an action, when the game rejects a move the
    /// server broadcast as applied, or when a broadcast reports that the game
    /// ended.
    Lost,
}

impl RoundHints {
    /// A replay of `game_id` from its standard start position, or `None` when
    /// this client has no board for that game (XQ-3, CHS-3, SHG-3, DSQ-5, CHK-3).
    pub fn new(game_id: &str) -> Option<Self> {
        let replay = match game_id {
            CHESS_GAME_ID => Replay::Chess(Box::new(ChessState::new())),
            CHECKERS_GAME_ID => Replay::Checkers(Box::new(CheckersState::new())),
            XIANGQI_GAME_ID => Replay::Xiangqi(Box::new(XiangqiState::new())),
            SHOGI_GAME_ID => Replay::Shogi(Box::new(ShogiState::new())),
            DOUSHOUQI_GAME_ID => Replay::Doushouqi(Box::new(DoushouqiState::new())),
            _ => return None,
        };
        Some(Self {
            replay,
            moved: [false; 2],
        })
    }

    /// Replay one `GameEvent` broadcast payload (GME-10).
    ///
    /// `seat` is this player's seat in the round, and `own_offer` says this
    /// client sent the `OfferDraw` the payload applies: GME-10 broadcasts the
    /// applied action but no seat, so the offer it carries is attributed through
    /// what the player's own client sent (see [`Actor`]).
    pub fn observe(&mut self, payload: &[u8], seat: Option<u8>, own_offer: bool) {
        let Some(broadcast) = crate::event::split(payload) else {
            self.replay = Replay::Lost;
            return;
        };
        // GME-10: a non-zero state byte says the game ended, so the round is over
        // and there is nothing left to hint at.
        if broadcast.state != 0 {
            self.replay = Replay::Lost;
            return;
        }
        self.apply(broadcast.action, Actor { seat, own_offer });
    }

    /// Whether the side to move has yet to make its first move of the round
    /// (CLK-6). `None` when the game ended or the replay lost track (LAT-4).
    pub fn first_move_pending(&self) -> Option<bool> {
        let seat = self.side_to_move()?;
        self.moved.get(usize::from(seat)).map(|moved| !*moved)
    }

    /// The seat to move, as the game's own rules state it, `None` when the game
    /// ended or the replay lost track.
    pub fn side_to_move(&self) -> Option<u8> {
        match &self.replay {
            Replay::Chess(state) => Some(state.side_to_move()),
            Replay::Checkers(state) => Some(state.side_to_move()),
            Replay::Xiangqi(state) => Some(state.side_to_move()),
            Replay::Shogi(state) => Some(state.side_to_move()),
            Replay::Doushouqi(state) => Some(state.side_to_move()),
            Replay::Lost => None,
        }
    }

    /// Whether each seat has a draw offer standing, seat `0` first (GME-6).
    ///
    /// A draw offer and its answer are ordinary game actions, so a broadcast
    /// carries them like any other and the game crate's own state is the answer.
    /// That is what lets the UI show a pending offer without a dedicated server
    /// message; a replay that lost track reports no offer rather than a wrong one.
    pub fn draw_offers(&self) -> [bool; 2] {
        match &self.replay {
            Replay::Chess(state) => [state.has_offer(0), state.has_offer(1)],
            Replay::Checkers(state) => [state.has_offer(0), state.has_offer(1)],
            Replay::Xiangqi(state) => [state.has_offer(0), state.has_offer(1)],
            Replay::Shogi(state) => [state.has_offer(0), state.has_offer(1)],
            Replay::Doushouqi(state) => [state.has_offer(0), state.has_offer(1)],
            Replay::Lost => [false; 2],
        }
    }

    /// The squares `from` may legally move to, deduplicated, for highlighting.
    ///
    /// In checkers this is the first landing of each legal chain, so a multi-jump
    /// is offered by [`RoundHints::actions`] rather than one square at a time.
    pub fn targets(&self, from: u8) -> Vec<u8> {
        let mut squares: Vec<u8> = match &self.replay {
            Replay::Chess(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_moves()
                        .into_iter()
                        .filter(|mv| mv.from == from)
                        .map(|mv| mv.to)
                        .collect()
                }
            }
            Replay::Xiangqi(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_moves()
                        .into_iter()
                        .filter(|mv| mv.from == from)
                        .map(|mv| mv.to)
                        .collect()
                }
            }
            Replay::Doushouqi(state) => {
                superminigames_games_doushouqi::movegen::legal_moves_from(state.position(), from)
                    .into_iter()
                    .map(|mv| mv.to)
                    .collect()
            }
            Replay::Shogi(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_moves()
                        .into_iter()
                        .filter(|mv| mv.from == from)
                        .map(|mv| mv.to)
                        .collect()
                }
            }
            Replay::Checkers(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_turns()
                        .into_iter()
                        .filter(|turn| turn.from == from)
                        .filter_map(|turn| turn.landings.first().copied())
                        .collect()
                }
            }
            Replay::Lost => Vec::new(),
        };
        squares.sort_unstable();
        squares.dedup();
        squares
    }

    /// The actions the game would accept from `from`, as `GameInput` bytes.
    ///
    /// The bytes come from the game crate's own encoder, so a UI sends them back
    /// unchanged: a chess promotion is one entry per promotion piece and a
    /// checkers jump chain is one entry per chain (CHS-3, CHK-3). A shogi drop
    /// asks with `from = 0xff`, the square the crate's own `Move::drop` uses.
    /// Each entry is paired with the square it lands on, so a click can pick
    /// the move by target instead of by position in a list that is sorted
    /// separately from the moves (UIX-9).
    pub fn actions(&self, from: u8) -> Vec<(u8, Vec<u8>)> {
        match &self.replay {
            Replay::Chess(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_moves()
                        .into_iter()
                        .filter(|mv| mv.from == from)
                        .map(|mv| {
                            (
                                mv.to,
                                chess_codec::encode_action(chess_codec::Action::Move(mv)),
                            )
                        })
                        .collect()
                }
            }
            Replay::Xiangqi(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_moves()
                        .into_iter()
                        .filter(|mv| mv.from == from)
                        .map(|mv| {
                            (
                                mv.to,
                                xiangqi_codec::encode_action(xiangqi_codec::Action::Move(mv)),
                            )
                        })
                        .collect()
                }
            }
            Replay::Doushouqi(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_moves()
                        .into_iter()
                        .filter(|mv| mv.from == from)
                        .map(|mv| {
                            (
                                mv.to,
                                doushouqi_codec::encode_action(doushouqi_codec::Action::Move(mv)),
                            )
                        })
                        .collect()
                }
            }
            Replay::Shogi(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_moves()
                        .into_iter()
                        .filter(|mv| mv.from == from)
                        .map(|mv| {
                            (
                                mv.to,
                                shogi_codec::encode_action(shogi_codec::Action::Move(mv)),
                            )
                        })
                        .collect()
                }
            }
            Replay::Checkers(state) => {
                if state.is_finished() {
                    Vec::new()
                } else {
                    state
                        .legal_turns()
                        .into_iter()
                        .filter(|turn| turn.from == from)
                        .filter_map(|turn| {
                            let to = *turn.landings.first()?;
                            Some((
                                to,
                                checkers_codec::encode_action(&checkers_codec::Action::Turn(turn)),
                            ))
                        })
                        .collect()
                }
            }
            Replay::Lost => Vec::new(),
        }
    }

    /// The non-move actions this game defines, as `GameInput` bytes.
    ///
    /// Every game crate encodes Resign `[1]`, OfferDraw `[2]`, AcceptDraw `[3]`
    /// and DeclineDraw `[4]` (CHS-4, CHK-4, XQ-4, SHG-4, DSQ-6). The bytes come
    /// from that game crate's own encoder, so the UI sends one back unchanged and
    /// never restates an action tag (UIX-9, GME-6).
    pub fn controls(&self) -> Vec<(&'static str, Vec<u8>)> {
        // The four tags of one game, encoded by that game's own codec. Checkers
        // takes the action by reference; the other four take it by value.
        macro_rules! owned_controls {
            ($codec:ident) => {
                vec![
                    ("resign", $codec::encode_action($codec::Action::Resign)),
                    (
                        "offer_draw",
                        $codec::encode_action($codec::Action::OfferDraw),
                    ),
                    (
                        "accept_draw",
                        $codec::encode_action($codec::Action::AcceptDraw),
                    ),
                    (
                        "decline_draw",
                        $codec::encode_action($codec::Action::DeclineDraw),
                    ),
                ]
            };
        }
        macro_rules! borrowed_controls {
            ($codec:ident) => {
                vec![
                    ("resign", $codec::encode_action(&$codec::Action::Resign)),
                    (
                        "offer_draw",
                        $codec::encode_action(&$codec::Action::OfferDraw),
                    ),
                    (
                        "accept_draw",
                        $codec::encode_action(&$codec::Action::AcceptDraw),
                    ),
                    (
                        "decline_draw",
                        $codec::encode_action(&$codec::Action::DeclineDraw),
                    ),
                ]
            };
        }
        match &self.replay {
            Replay::Chess(_) => owned_controls!(chess_codec),
            Replay::Checkers(_) => borrowed_controls!(checkers_codec),
            Replay::Xiangqi(_) => owned_controls!(xiangqi_codec),
            Replay::Shogi(_) => owned_controls!(shogi_codec),
            Replay::Doushouqi(_) => owned_controls!(doushouqi_codec),
            Replay::Lost => Vec::new(),
        }
    }

    /// The occupied squares of the replayed position, as `(square, seat, kind)`.
    ///
    /// The kind is the game crate's own piece name, so a board paints what the
    /// rules hold instead of a second copy of the game (UIX-9, T-UIX-3). Every
    /// game has a board (T7.4); a promoted shogi piece reports its promoted name,
    /// so the board paints the crate's own distinction without knowing the rule.
    pub fn pieces(&self) -> Vec<(u8, u8, &'static str)> {
        match &self.replay {
            Replay::Chess(state) => (0..64u8)
                .filter_map(|square| {
                    state
                        .position()
                        .piece_at(square)
                        .map(|(seat, piece)| (square, seat, chess_piece_kind(piece)))
                })
                .collect(),
            Replay::Checkers(state) => (0..32u8)
                .filter_map(|square| {
                    state
                        .position()
                        .piece_at(square)
                        .map(|(seat, piece)| (square, seat, checkers_piece_kind(piece)))
                })
                .collect(),
            Replay::Xiangqi(state) => (0..90u8)
                .filter_map(|square| {
                    state
                        .position()
                        .piece_at(square)
                        .map(|(seat, piece)| (square, seat, xiangqi_piece_kind(piece)))
                })
                .collect(),
            Replay::Shogi(state) => (0..81u8)
                .filter_map(|square| {
                    state
                        .position()
                        .piece_at(square)
                        .map(|piece| (square, piece.owner, shogi_piece_kind(piece)))
                })
                .collect(),
            Replay::Doushouqi(state) => (0..63u8)
                .filter_map(|square| {
                    state
                        .position()
                        .piece_at(square)
                        .map(|piece| (square, piece.side, doushouqi_piece_kind(piece.animal)))
                })
                .collect(),
            Replay::Lost => Vec::new(),
        }
    }

    /// The marked terrain of the replayed board, as `(square, kind)`.
    ///
    /// Terrain is the game crate's own rule data, not a second copy of it: the
    /// xiangqi palaces (XQ-1) and doushouqi's water, dens and traps (DSQ-2, DSQ-3)
    /// all come from that crate's own helpers, so a board paints what the rules
    /// hold (UIX-9). A game with no marked terrain, or a replay that lost track,
    /// reports none.
    pub fn terrain(&self) -> Vec<(u8, &'static str)> {
        match &self.replay {
            Replay::Xiangqi(_) => (0..90u8)
                .filter(|square| in_palace(0, *square) || in_palace(1, *square))
                .map(|square| (square, "palace"))
                .collect(),
            Replay::Doushouqi(_) => (0..63u8)
                .filter_map(|square| {
                    if is_den(square) {
                        Some((square, "den"))
                    } else if is_trap_of(DOUSHOUQI_WHITE, square)
                        || is_trap_of(DOUSHOUQI_BLACK, square)
                    {
                        Some((square, "trap"))
                    } else if is_water(square) {
                        Some((square, "water"))
                    } else {
                        None
                    }
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Move the replay on by one applied action, terminating it when the game
    /// crate refuses the move the server broadcast as applied.
    fn apply(&mut self, action: &[u8], actor: Actor) {
        let mover = self.side_to_move();
        let kept = match &mut self.replay {
            Replay::Chess(state) => apply_chess(state, action, actor),
            Replay::Checkers(state) => apply_checkers(state, action, actor),
            Replay::Xiangqi(state) => apply_xiangqi(state, action, actor),
            Replay::Shogi(state) => apply_shogi(state, action, actor),
            Replay::Doushouqi(state) => apply_doushouqi(state, action, actor),
            Replay::Lost => false,
        };
        if !kept {
            self.replay = Replay::Lost;
        } else if let Some(seat) = mover
            && self.side_to_move() != Some(seat)
            && let Some(moved) = self.moved.get_mut(usize::from(seat))
        {
            // A move is the only action that passes the turn, so a changed side to
            // move means `seat` has made its first move (CLK-6).
            *moved = true;
        }
    }
}

/// What this client knows about the seat an applied action came from (GME-6).
///
/// GME-10 broadcasts the applied action, both clocks and the state byte, but no
/// seat. A move names its own seat by whose piece moved, and a decline is always
/// the opponent of the standing offer's; only an `OfferDraw` is ambiguous, and
/// then the player's own client is the one thing that knows whether the offer it
/// is seeing echoed is its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Actor {
    /// This player's seat in the round, `None` when the mirror has no seat here.
    seat: Option<u8>,
    /// This client sent the offer the payload applies.
    own_offer: bool,
}

impl Actor {
    /// The seat that sent the `OfferDraw` the payload applies, or `None` when
    /// this player has no seat in the round.
    fn offerer(self) -> Option<u8> {
        let seat = self.seat?;
        Some(if self.own_offer { seat } else { seat ^ 1 })
    }

    /// The seat that sent the `DeclineDraw` the payload applies: GME-6 lets only
    /// the opponent of the offerer decline, so the seat without the standing
    /// offer is the one that declined.
    fn decliner(self, has_offer: impl Fn(u8) -> bool) -> Option<u8> {
        let seat = self.seat?;
        Some(if has_offer(seat ^ 1) { seat } else { seat ^ 1 })
    }
}

/// Play one chess action. An offer and its answer change no square, and a resign
/// or an accepted draw ends the round, which the state byte already reported
/// (GME-6).
fn apply_chess(state: &mut ChessState, action: &[u8], actor: Actor) -> bool {
    let Ok(decoded) = chess_codec::decode_action(&GameAction(action.to_vec())) else {
        return false;
    };
    match decoded {
        chess_codec::Action::Move(mv) => state.apply_move(state.side_to_move(), mv).is_ok(),
        chess_codec::Action::OfferDraw => match actor.offerer() {
            Some(seat) => state.offer_draw(seat).is_ok(),
            None => true,
        },
        chess_codec::Action::DeclineDraw => match actor.decliner(|seat| state.has_offer(seat)) {
            Some(seat) => state.decline_draw(seat).is_ok(),
            None => true,
        },
        _ => true,
    }
}

/// Play one xiangqi action (see [`apply_chess`] for the offer tags).
fn apply_xiangqi(state: &mut XiangqiState, action: &[u8], actor: Actor) -> bool {
    let Ok(decoded) = xiangqi_codec::decode_action(&GameAction(action.to_vec())) else {
        return false;
    };
    match decoded {
        xiangqi_codec::Action::Move(mv) => state.apply_move(state.side_to_move(), mv).is_ok(),
        xiangqi_codec::Action::OfferDraw => match actor.offerer() {
            Some(seat) => state.offer_draw(seat).is_ok(),
            None => true,
        },
        xiangqi_codec::Action::DeclineDraw => match actor.decliner(|seat| state.has_offer(seat)) {
            Some(seat) => state.decline_draw(seat).is_ok(),
            None => true,
        },
        // A resign or an accepted draw ends the round, which the state byte
        // already reported (GME-6).
        _ => true,
    }
}

/// Play one shogi action (see [`apply_chess`] for the offer tags).
fn apply_shogi(state: &mut ShogiState, action: &[u8], actor: Actor) -> bool {
    let Ok(decoded) = shogi_codec::decode_action(&GameAction(action.to_vec())) else {
        return false;
    };
    match decoded {
        shogi_codec::Action::Move(mv) => state.apply_move(state.side_to_move(), mv).is_ok(),
        shogi_codec::Action::OfferDraw => match actor.offerer() {
            Some(seat) => state.offer_draw(seat).is_ok(),
            None => true,
        },
        shogi_codec::Action::DeclineDraw => match actor.decliner(|seat| state.has_offer(seat)) {
            Some(seat) => state.decline_draw(seat).is_ok(),
            None => true,
        },
        // A resign or an accepted draw ends the round, which the state byte
        // already reported (GME-6).
        _ => true,
    }
}

/// Play one doushouqi action (see [`apply_chess`] for the offer tags).
fn apply_doushouqi(state: &mut DoushouqiState, action: &[u8], actor: Actor) -> bool {
    let Ok(decoded) = doushouqi_codec::decode_action(&GameAction(action.to_vec())) else {
        return false;
    };
    match decoded {
        doushouqi_codec::Action::Move(mv) => state.apply_move(state.side_to_move(), mv).is_ok(),
        doushouqi_codec::Action::OfferDraw => match actor.offerer() {
            Some(seat) => state.offer_draw(seat).is_ok(),
            None => true,
        },
        doushouqi_codec::Action::DeclineDraw => {
            match actor.decliner(|seat| state.has_offer(seat)) {
                Some(seat) => state.decline_draw(seat).is_ok(),
                None => true,
            }
        }
        // A resign or an accepted draw ends the round, which the state byte
        // already reported (GME-6).
        _ => true,
    }
}

/// Play one checkers action (see [`apply_chess`] for the offer tags).
fn apply_checkers(state: &mut CheckersState, action: &[u8], actor: Actor) -> bool {
    let Ok(decoded) = checkers_codec::decode_action(&GameAction(action.to_vec())) else {
        return false;
    };
    match decoded {
        checkers_codec::Action::Turn(turn) => state.apply_move(state.side_to_move(), &turn).is_ok(),
        checkers_codec::Action::OfferDraw => match actor.offerer() {
            Some(seat) => state.offer_draw(seat).is_ok(),
            None => true,
        },
        checkers_codec::Action::DeclineDraw => match actor.decliner(|seat| state.has_offer(seat)) {
            Some(seat) => state.decline_draw(seat).is_ok(),
            None => true,
        },
        // A resign or an accepted draw ends the round, which the state byte
        // already reported (GME-6).
        _ => true,
    }
}

/// The `snake_case` name of a chess piece, for the board (UIX-9).
fn chess_piece_kind(piece: ChessPiece) -> &'static str {
    match piece {
        ChessPiece::Pawn => "pawn",
        ChessPiece::Knight => "knight",
        ChessPiece::Bishop => "bishop",
        ChessPiece::Rook => "rook",
        ChessPiece::Queen => "queen",
        ChessPiece::King => "king",
    }
}

/// The `snake_case` name of a checkers piece, for the board (UIX-9).
fn checkers_piece_kind(piece: CheckersPiece) -> &'static str {
    match piece {
        CheckersPiece::Man => "man",
        CheckersPiece::King => "king",
    }
}

/// The `snake_case` name of a xiangqi piece, for the board (UIX-9).
fn xiangqi_piece_kind(piece: XiangqiPiece) -> &'static str {
    match piece {
        XiangqiPiece::General => "general",
        XiangqiPiece::Advisor => "advisor",
        XiangqiPiece::Elephant => "elephant",
        XiangqiPiece::Horse => "horse",
        XiangqiPiece::Chariot => "chariot",
        XiangqiPiece::Cannon => "cannon",
        XiangqiPiece::Soldier => "soldier",
    }
}

/// The `snake_case` name of a shogi piece, for the board (UIX-9).
///
/// A promoted piece reports its promoted name, the shogi crate's own term, so a
/// board paints the distinction without knowing what promotes (SHG-2).
fn shogi_piece_kind(piece: ShogiPiece) -> &'static str {
    if piece.promoted {
        return match piece.kind {
            ShogiPieceKind::Pawn => "promoted_pawn",
            ShogiPieceKind::Lance => "promoted_lance",
            ShogiPieceKind::Knight => "promoted_knight",
            ShogiPieceKind::Silver => "promoted_silver",
            ShogiPieceKind::Gold => "gold",
            ShogiPieceKind::Bishop => "promoted_bishop",
            ShogiPieceKind::Rook => "promoted_rook",
            ShogiPieceKind::King => "king",
        };
    }
    match piece.kind {
        ShogiPieceKind::Pawn => "pawn",
        ShogiPieceKind::Lance => "lance",
        ShogiPieceKind::Knight => "knight",
        ShogiPieceKind::Silver => "silver",
        ShogiPieceKind::Gold => "gold",
        ShogiPieceKind::Bishop => "bishop",
        ShogiPieceKind::Rook => "rook",
        ShogiPieceKind::King => "king",
    }
}

/// The `snake_case` name of a doushouqi animal, for the board (UIX-9).
fn doushouqi_piece_kind(animal: DoushouqiAnimal) -> &'static str {
    match animal {
        DoushouqiAnimal::Rat => "rat",
        DoushouqiAnimal::Cat => "cat",
        DoushouqiAnimal::Dog => "dog",
        DoushouqiAnimal::Wolf => "wolf",
        DoushouqiAnimal::Leopard => "leopard",
        DoushouqiAnimal::Tiger => "tiger",
        DoushouqiAnimal::Lion => "lion",
        DoushouqiAnimal::Elephant => "elephant",
    }
}
