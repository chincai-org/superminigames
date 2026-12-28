//! Xiangqi rules: whose turn, checkmate, perpetual check, the no-capture draw
//! and the result (XQ-1, XQ-2, XQ-4, GME-4, GME-6, GME-12).
//!
//! This layer takes moves that are already decoded and never looks at a clock.
//! Time is a separate concern (CLK-1 to CLK-5) so the rules stay replayable
//! from `(at_ms, input)` alone (REP-2).

use crate::movegen::legal_moves;
use crate::state::{BLACK, Move, NO_CAPTURE_PLIES, Position, RED};

/// How a game ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Termination {
    /// The side to move has no legal move and is in check (XQ-1).
    Checkmate { winner: u8 },
    /// The side to move has no legal move and is not in check. Unlike chess,
    /// xiangqi counts a stalemate as a loss (XQ-1).
    Stalemate { winner: u8 },
    /// The same position occurred three times and neither side always checked
    /// in between, so the game is drawn (XQ-2, section 16.2).
    ThreefoldRepetition,
    /// One side checked on every one of its moves in the repetition and
    /// loses (XQ-2, section 16.2).
    PerpetualCheck { winner: u8 },
    /// 60 rounds, 120 plies, without a capture (XQ-2, section 19).
    NoCapture,
    /// A player resigned (GME-4).
    Resignation { winner: u8 },
    /// A player's clock reached zero; the opponent wins (CLK-2, GME-4).
    TimeExpired { winner: u8 },
    /// Both players agreed to a draw (GME-6).
    Agreement,
    /// The round deadline was reached while the game was unfinished (GME-9).
    HardCap,
}

impl Termination {
    /// The seat that won, or `None` for a draw.
    pub fn winner(self) -> Option<u8> {
        match self {
            Termination::Checkmate { winner }
            | Termination::Stalemate { winner }
            | Termination::PerpetualCheck { winner }
            | Termination::Resignation { winner }
            | Termination::TimeExpired { winner } => Some(winner),
            Termination::ThreefoldRepetition
            | Termination::NoCapture
            | Termination::Agreement
            | Termination::HardCap => None,
        }
    }

    /// The state byte GME-10 asks for: 0 playing, 1 first mover won, 2 second
    /// mover won, 3 draw.
    pub fn state_byte(self) -> u8 {
        match self.winner() {
            Some(RED) => 1,
            Some(_) => 2,
            None => 3,
        }
    }

    /// A short reason, for the `InputRejected` text and for diagnostics.
    pub fn reason(self) -> &'static str {
        match self {
            Termination::Checkmate { .. } => "checkmate",
            Termination::Stalemate { .. } => "stalemate",
            Termination::ThreefoldRepetition => "threefold repetition",
            Termination::PerpetualCheck { .. } => "perpetual check",
            Termination::NoCapture => "60 rounds without a capture",
            Termination::Resignation { .. } => "resignation",
            Termination::TimeExpired { .. } => "time expired",
            Termination::Agreement => "draw agreed",
            Termination::HardCap => "round deadline",
        }
    }
}

/// Why an action changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// The game already ended; every later action is refused (GAM-8).
    Finished,
    /// The seat is not one of the two players.
    NotAParticipant,
    /// The action arrived on the other player's turn.
    OutOfTurn,
    /// The move is not legal in this position (XQ-1, XQ-4).
    IllegalMove,
    /// The opponent has no outstanding offer to accept (GME-6).
    NoOfferToAccept,
    /// The opponent has no outstanding offer to decline (GME-6).
    NoOfferToDecline,
    /// The player already has an offer standing (GME-6).
    OfferPending,
}

impl Rejected {
    /// A short reason, for `GameEvent::InputRejected` (GAM-13).
    pub fn reason(self) -> &'static str {
        match self {
            Rejected::Finished => "the game is over",
            Rejected::NotAParticipant => "not a player in this game",
            Rejected::OutOfTurn => "not your turn",
            Rejected::IllegalMove => "illegal move",
            Rejected::NoOfferToAccept => "the opponent has not offered a draw",
            Rejected::NoOfferToDecline => "the opponent has not offered a draw",
            Rejected::OfferPending => "a draw offer is already standing",
        }
    }
}

/// What the repetition rule remembers about one played move (XQ-2, section
/// 16.2): who moved and whether the move left the opponent in check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ply {
    seat: u8,
    checking: bool,
}

/// Everything the rule layer tracks besides the board: the positions reached,
/// the checks given, the outstanding draw offers and the result.
#[derive(Clone, Debug)]
pub struct XiangqiState {
    position: Position,
    /// The repetition key of every position reached, the first included
    /// (XQ-2, section 16.2).
    seen: Vec<u64>,
    /// One entry per played move, for the perpetual-check rule (XQ-2).
    played: Vec<Ply>,
    /// Whether each seat has a draw offer standing (GME-6).
    offered: [bool; 2],
    termination: Option<Termination>,
}

impl Default for XiangqiState {
    fn default() -> Self {
        Self::new()
    }
}

impl XiangqiState {
    /// A game from the standard start position (XQ-3).
    pub fn new() -> Self {
        Self::from_position(Position::start())
    }

    /// A game from any position, for the reference suites (GME-11, section
    /// 29).
    pub fn from_position(position: Position) -> Self {
        Self {
            seen: vec![position.repetition_key()],
            position,
            played: Vec::new(),
            offered: [false; 2],
            termination: None,
        }
    }

    /// The current board.
    pub fn position(&self) -> &Position {
        &self.position
    }

    /// The seat to move, [`RED`] or [`BLACK`].
    pub fn side_to_move(&self) -> u8 {
        self.position.side_to_move()
    }

    /// Moves played so far.
    pub fn plies(&self) -> usize {
        self.played.len()
    }

    /// How the game ended, if it has.
    pub fn termination(&self) -> Option<Termination> {
        self.termination
    }

    /// Has the game ended (GAM-8)?
    pub fn is_finished(&self) -> bool {
        self.termination.is_some()
    }

    /// Does `seat` have a draw offer standing (GME-6)?
    pub fn has_offer(&self, seat: u8) -> bool {
        self.offered
            .get(usize::from(seat))
            .copied()
            .unwrap_or(false)
    }

    /// Is `mv` legal for the player to move (XQ-1)?
    pub fn is_legal(&self, mv: Move) -> bool {
        !self.is_finished() && crate::movegen::is_legal(&self.position, mv)
    }

    /// Every legal move for the player to move; empty once the game ended.
    pub fn legal_moves(&self) -> Vec<Move> {
        if self.is_finished() {
            Vec::new()
        } else {
            legal_moves(&self.position)
        }
    }

    /// Play `seat`'s move. Returns the termination the move caused, if it ended
    /// the game; the same value is then in [`XiangqiState::termination`].
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`],
    /// [`Rejected::OutOfTurn`] or [`Rejected::IllegalMove`]. A rejected move
    /// changes nothing (GAM-13).
    pub fn apply_move(&mut self, seat: u8, mv: Move) -> Result<Option<Termination>, Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if seat != self.position.side_to_move() {
            return Err(Rejected::OutOfTurn);
        }
        if !crate::movegen::is_legal(&self.position, mv) {
            return Err(Rejected::IllegalMove);
        }

        // GME-6: the mover's own offer stands until the opponent moves or
        // declines, so only the other seat's offer lapses here.
        self.offered[1 - usize::from(seat)] = false;

        self.position.play(mv);
        let checking = self.position.is_check();
        self.seen.push(self.position.repetition_key());
        self.played.push(Ply { seat, checking });

        let termination = self.terminal_position();
        self.termination = termination;
        Ok(termination)
    }

    /// Resign. The opponent wins (GME-4).
    ///
    /// # Errors
    /// [`Rejected::Finished`] or [`Rejected::NotAParticipant`].
    pub fn resign(&mut self, seat: u8) -> Result<Termination, Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        let termination = Termination::Resignation { winner: 1 - seat };
        self.termination = Some(termination);
        Ok(termination)
    }

    /// Offer a draw (GME-6).
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`] or
    /// [`Rejected::OfferPending`] when this seat already has one standing.
    pub fn offer_draw(&mut self, seat: u8) -> Result<(), Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if self.offered[usize::from(seat)] {
            return Err(Rejected::OfferPending);
        }
        self.offered[usize::from(seat)] = true;
        Ok(())
    }

    /// Accept the opponent's offer (GME-6).
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`] or
    /// [`Rejected::NoOfferToAccept`] when the opponent has none standing.
    pub fn accept_draw(&mut self, seat: u8) -> Result<Termination, Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if !self.offered[1 - usize::from(seat)] {
            return Err(Rejected::NoOfferToAccept);
        }
        self.offered = [false; 2];
        self.termination = Some(Termination::Agreement);
        Ok(Termination::Agreement)
    }

    /// Decline the opponent's offer (GME-6).
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`] or
    /// [`Rejected::NoOfferToDecline`] when the opponent has none standing.
    pub fn decline_draw(&mut self, seat: u8) -> Result<(), Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if !self.offered[1 - usize::from(seat)] {
            return Err(Rejected::NoOfferToDecline);
        }
        self.offered[1 - usize::from(seat)] = false;
        Ok(())
    }

    /// Apply this game's hard cap: an unfinished game is a draw (GME-9).
    pub fn apply_hard_cap(&mut self) -> Termination {
        if let Some(termination) = self.termination {
            return termination;
        }
        self.termination = Some(Termination::HardCap);
        Termination::HardCap
    }

    /// End the game because the player to move ran out of time (CLK-2); the
    /// opponent wins.
    pub fn time_expired(&mut self, loser: u8) -> Termination {
        if let Some(termination) = self.termination {
            return termination;
        }
        let termination = Termination::TimeExpired { winner: 1 - loser };
        self.termination = Some(termination);
        termination
    }

    fn require_playing(&self) -> Result<(), Rejected> {
        if self.is_finished() {
            Err(Rejected::Finished)
        } else {
            Ok(())
        }
    }

    fn require_participant(&self, seat: u8) -> Result<(), Rejected> {
        if seat <= BLACK {
            Ok(())
        } else {
            Err(Rejected::NotAParticipant)
        }
    }

    /// The termination the current position implies, if any (XQ-1, XQ-2).
    ///
    /// A position with no legal move loses whether or not the side to move is
    /// in check, so checkmate and stalemate are told apart only for the
    /// reason text (XQ-1). Repetition is checked before the no-capture draw:
    /// a repetition adjudication is the more specific rule.
    fn terminal_position(&self) -> Option<Termination> {
        let seat = self.position.side_to_move();
        if legal_moves(&self.position).is_empty() {
            return Some(if self.position.is_check() {
                Termination::Checkmate { winner: 1 - seat }
            } else {
                Termination::Stalemate { winner: 1 - seat }
            });
        }
        if let Some(termination) = self.repetition_termination() {
            return Some(termination);
        }
        if self.position.no_capture_plies() >= NO_CAPTURE_PLIES {
            return Some(Termination::NoCapture);
        }
        None
    }

    /// The threefold rule with the perpetual-check rider (XQ-2, section 16.2).
    ///
    /// The third occurrence of a position ends the game. Look at the moves
    /// between the first occurrence and now: if one side checked on every one
    /// of its own moves there, that side was giving perpetual check alone and
    /// loses; otherwise repeating the position is a draw.
    fn repetition_termination(&self) -> Option<Termination> {
        let key = self.position.repetition_key();
        let occurrences: Vec<usize> = self
            .seen
            .iter()
            .enumerate()
            .filter(|(_, other)| **other == key)
            .map(|(index, _)| index)
            .collect();
        let first = *occurrences.first()?;
        if occurrences.len() < 3 {
            return None;
        }

        let mut perpetual_checker = None;
        for seat in [RED, BLACK] {
            let mut moved = false;
            let mut always_checking = true;
            for ply in &self.played[first..] {
                if ply.seat != seat {
                    continue;
                }
                moved = true;
                always_checking &= ply.checking;
            }
            if moved && always_checking {
                if perpetual_checker.is_some() {
                    // Both sides kept checking: neither is at fault.
                    return Some(Termination::ThreefoldRepetition);
                }
                perpetual_checker = Some(seat);
            }
        }

        match perpetual_checker {
            Some(seat) => Some(Termination::PerpetualCheck { winner: 1 - seat }),
            None => Some(Termination::ThreefoldRepetition),
        }
    }
}
