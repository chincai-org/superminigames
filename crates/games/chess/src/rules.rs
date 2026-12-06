//! Chess rules: whose turn, terminal positions, draws and resignations
//! (CHS-1, CHS-2, CHS-4, CHS-5, GME-6, GME-12).
//!
//! This layer takes moves that are already decoded and never looks at a clock.
//! Time is a separate concern (CLK-1 to CLK-5) so the rules stay replayable
//! from `(at_ms, input)` alone (REP-2).

use crate::movegen::legal_moves;
use crate::state::{BLACK, Move, Position, WHITE};

/// How a game ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Termination {
    /// The side to move has no legal move and is in check (CHS-1).
    Checkmate { winner: u8 },
    /// The side to move has no legal move and is not in check (CHS-1).
    Stalemate,
    /// Neither side can force mate (CHS-1).
    InsufficientMaterial,
    /// The same position occurred three times (CHS-2).
    ThreefoldRepetition,
    /// 100 plies without a pawn move or a capture (CHS-2).
    FiftyMoves,
    /// A player resigned (GME-4, CHS-4).
    Resignation { winner: u8 },
    /// A player's clock reached zero; the opponent wins (CLK-3, GME-4).
    TimeExpired { winner: u8 },
    /// Both players agreed to a draw (GME-6, CHS-4).
    Agreement,
    /// The round deadline was reached while the game was unfinished (CHS-5).
    HardCap,
}

impl Termination {
    /// The seat that won, or `None` for a draw.
    pub fn winner(self) -> Option<u8> {
        match self {
            Termination::Checkmate { winner }
            | Termination::Resignation { winner }
            | Termination::TimeExpired { winner } => Some(winner),
            Termination::Stalemate
            | Termination::InsufficientMaterial
            | Termination::ThreefoldRepetition
            | Termination::FiftyMoves
            | Termination::Agreement
            | Termination::HardCap => None,
        }
    }

    /// The state byte GME-10 asks for: 0 playing, 1 first mover won, 2 second
    /// mover won, 3 draw.
    pub fn state_byte(self) -> u8 {
        match self.winner() {
            Some(WHITE) => 1,
            Some(_) => 2,
            None => 3,
        }
    }

    /// A short reason, for the `InputRejected` text and for diagnostics.
    pub fn reason(self) -> &'static str {
        match self {
            Termination::Checkmate { .. } => "checkmate",
            Termination::Stalemate => "stalemate",
            Termination::InsufficientMaterial => "insufficient material",
            Termination::ThreefoldRepetition => "threefold repetition",
            Termination::FiftyMoves => "fifty-move rule",
            Termination::Resignation { .. } => "resignation",
            Termination::Agreement => "draw agreed",
            Termination::TimeExpired { .. } => "time expired",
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
    /// The move is not legal in this position (CHS-1).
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

/// Everything the rule layer tracks besides the board: the moves played, the
/// outstanding draw offers and the result.
#[derive(Clone, Debug)]
pub struct ChessState {
    position: Position,
    /// The repetition key of every position reached, the first included
    /// (CHS-2).
    seen: Vec<u64>,
    /// How many plies have been played.
    plies: u32,
    /// Whether each seat has a draw offer standing (GME-6).
    offered: [bool; 2],
    termination: Option<Termination>,
}

impl Default for ChessState {
    fn default() -> Self {
        Self::new()
    }
}

impl ChessState {
    /// A game from the standard start position (CHS-3).
    pub fn new() -> Self {
        Self::from_position(Position::start())
    }

    /// A game from any position, for the reference suites (GME-11).
    pub fn from_position(position: Position) -> Self {
        Self {
            seen: vec![position.repetition_key()],
            position,
            plies: 0,
            offered: [false; 2],
            termination: None,
        }
    }

    /// The current board.
    pub fn position(&self) -> &Position {
        &self.position
    }

    /// The seat to move, [`WHITE`] or [`BLACK`].
    pub fn side_to_move(&self) -> u8 {
        self.position.side_to_move()
    }

    /// Moves played so far.
    pub fn plies(&self) -> u32 {
        self.plies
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
        self.offered.get(seat as usize).copied().unwrap_or(false)
    }

    /// Is `mv` legal for the player to move (CHS-1)?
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

    /// Play `seat`'s move. Returns the termination the move caused, if it
    /// ended the game; the same value is then in [`ChessState::termination`].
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
        self.offered[1 - seat as usize] = false;

        self.position.play(mv);
        self.plies = self.plies.saturating_add(1);
        self.seen.push(self.position.repetition_key());

        let termination = self.terminal_position();
        self.termination = termination;
        Ok(termination)
    }

    /// Resign. The opponent wins (GME-4, CHS-4).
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

    /// Offer a draw (GME-6, CHS-4).
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`] or
    /// [`Rejected::OfferPending`] when this seat already has one standing.
    pub fn offer_draw(&mut self, seat: u8) -> Result<(), Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if self.offered[seat as usize] {
            return Err(Rejected::OfferPending);
        }
        self.offered[seat as usize] = true;
        Ok(())
    }

    /// Accept the opponent's offer (GME-6, CHS-4).
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`] or
    /// [`Rejected::NoOfferToAccept`] when the opponent has none standing.
    pub fn accept_draw(&mut self, seat: u8) -> Result<Termination, Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if !self.offered[1 - seat as usize] {
            return Err(Rejected::NoOfferToAccept);
        }
        self.offered = [false; 2];
        self.termination = Some(Termination::Agreement);
        Ok(Termination::Agreement)
    }

    /// Decline the opponent's offer (GME-6, CHS-4).
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`] or
    /// [`Rejected::NoOfferToDecline`] when the opponent has none standing.
    pub fn decline_draw(&mut self, seat: u8) -> Result<(), Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if !self.offered[1 - seat as usize] {
            return Err(Rejected::NoOfferToDecline);
        }
        self.offered[1 - seat as usize] = false;
        Ok(())
    }

    /// Apply this game's hard cap: an unfinished game is a draw (CHS-5,
    /// GME-9).
    pub fn apply_hard_cap(&mut self) -> Termination {
        if let Some(termination) = self.termination {
            return termination;
        }
        self.termination = Some(Termination::HardCap);
        Termination::HardCap
    }

    /// End the game because the player to move ran out of time (CLK-3, CLK-4);
    /// the opponent wins.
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

    /// The termination the current position implies, if any (CHS-1, CHS-2).
    fn terminal_position(&self) -> Option<Termination> {
        if legal_moves(&self.position).is_empty() {
            return Some(if self.position.is_check() {
                Termination::Checkmate {
                    winner: 1 - self.position.side_to_move(),
                }
            } else {
                Termination::Stalemate
            });
        }
        if self.position.is_insufficient_material() {
            return Some(Termination::InsufficientMaterial);
        }
        if self.position.halfmove_clock() >= 100 {
            return Some(Termination::FiftyMoves);
        }
        let key = self.position.repetition_key();
        let mut repeats = 0usize;
        for seen in &self.seen {
            if *seen == key {
                repeats += 1;
            }
        }
        if repeats >= 3 {
            return Some(Termination::ThreefoldRepetition);
        }
        None
    }
}
