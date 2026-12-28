//! Checkers rules: turn legality, terminal positions, draws and resignations
//! (CHK-1, CHK-2, CHK-4, CHK-5, GME-6, GME-12).
//!
//! This layer takes turns that are already decoded and never looks at a clock.
//! Time is a separate concern (CLK-1 to CLK-5) so the rules stay replayable
//! from `(at_ms, input)` alone (REP-2).

use crate::movegen::legal_turns;
use crate::state::{Piece, Position, RED, Turn};

/// The no-progress window CHK-2 asks for: 40 moves by each player, counted as
/// 80 completed plies without a capture or an uncrowned man advancing (§7.6).
pub const NO_PROGRESS_PLIES: u32 = 80;

/// How a game ended (CHK-1, CHK-2, CHK-5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Termination {
    /// The side to move has no legal move, so the opponent wins; unlike chess,
    /// immobilisation is not a draw (CHK-1, §7.1).
    NoLegalMove { winner: u8 },
    /// The player to move would create the same position for the third time
    /// (CHK-2, §7.5).
    Repetition,
    /// 80 plies in which no piece was captured and no uncrowned man advanced
    /// (CHK-2, §7.6).
    NoProgress,
    /// A player resigned (GME-4, CHK-4).
    Resignation { winner: u8 },
    /// A player's clock reached zero; the opponent wins (CLK-3, GME-4, §7.3).
    TimeExpired { winner: u8 },
    /// Both players agreed to a draw (GME-6, CHK-4, §7.4).
    Agreement,
    /// The round deadline was reached while the game was unfinished (CHK-5).
    HardCap,
}

impl Termination {
    /// The seat that won, or `None` for a draw.
    pub fn winner(self) -> Option<u8> {
        match self {
            Termination::NoLegalMove { winner }
            | Termination::Resignation { winner }
            | Termination::TimeExpired { winner } => Some(winner),
            Termination::Repetition
            | Termination::NoProgress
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

    /// A short reason, for diagnostics and the `InputRejected` text.
    pub fn reason(self) -> &'static str {
        match self {
            Termination::NoLegalMove { .. } => "no legal move",
            Termination::Repetition => "threefold repetition",
            Termination::NoProgress => "no progress in 40 moves each",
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
    /// The turn is not legal in this position (CHK-1, §6.3).
    IllegalTurn,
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
            Rejected::IllegalTurn => "illegal move",
            Rejected::NoOfferToAccept => "the opponent has not offered a draw",
            Rejected::NoOfferToDecline => "the opponent has not offered a draw",
            Rejected::OfferPending => "a draw offer is already standing",
        }
    }
}

/// Everything the rule layer tracks besides the board: the positions reached,
/// the no-progress counter, the outstanding draw offers and the result
/// (CHK-2, CHK-5, GME-6).
#[derive(Clone, Debug)]
pub struct CheckersState {
    position: Position,
    /// The repetition key of every position reached, the first included
    /// (CHK-2, §7.5).
    seen: Vec<u64>,
    /// Plies since the last capture or uncrowned-man advance (CHK-2, §7.6).
    progress: u32,
    /// How many plies have been played.
    plies: u32,
    /// Whether each seat has a draw offer standing (GME-6).
    offered: [bool; 2],
    termination: Option<Termination>,
}

impl Default for CheckersState {
    fn default() -> Self {
        Self::new()
    }
}

impl CheckersState {
    /// A game from the standard start position (CHK-3, §2.4).
    pub fn new() -> Self {
        Self::from_position(Position::start())
    }

    /// A game from any position, for the reference suites (GME-11, §11).
    pub fn from_position(position: Position) -> Self {
        Self {
            seen: vec![position.repetition_key()],
            position,
            progress: 0,
            plies: 0,
            offered: [false; 2],
            termination: None,
        }
    }

    /// The current board.
    pub fn position(&self) -> &Position {
        &self.position
    }

    /// The seat to move, [`RED`] or [`WHITE`].
    pub fn side_to_move(&self) -> u8 {
        self.position.side_to_move()
    }

    /// Plies played so far.
    pub fn plies(&self) -> u32 {
        self.plies
    }

    /// Plies since the last capture or uncrowned-man advance (CHK-2, §7.6).
    pub fn progress(&self) -> u32 {
        self.progress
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

    /// Is `turn` legal for the player to move (CHK-1, §6)?
    pub fn is_legal(&self, turn: &Turn) -> bool {
        !self.is_finished() && crate::movegen::is_legal(&self.position, turn)
    }

    /// Every legal turn for the player to move; empty once the game ended.
    pub fn legal_turns(&self) -> Vec<Turn> {
        if self.is_finished() {
            Vec::new()
        } else {
            legal_turns(&self.position)
        }
    }

    /// Play `seat`'s turn. Returns the termination the turn caused, if it ended
    /// the game; the same value is then in [`CheckersState::termination`].
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`],
    /// [`Rejected::OutOfTurn`] or [`Rejected::IllegalTurn`]. A rejected turn
    /// changes nothing (GAM-13, §6.3).
    pub fn apply_move(&mut self, seat: u8, turn: &Turn) -> Result<Option<Termination>, Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if seat != self.position.side_to_move() {
            return Err(Rejected::OutOfTurn);
        }
        let Some((_, piece)) = self.position.piece_at(turn.from) else {
            return Err(Rejected::IllegalTurn);
        };
        if !crate::movegen::is_legal(&self.position, turn) {
            return Err(Rejected::IllegalTurn);
        }

        // GME-6: the mover's own offer stands until the opponent moves or
        // declines, so only the other seat's offer lapses here.
        self.offered[usize::from(1 - seat)] = false;

        // CHK-2: only a capture or a man moving forward is progress, so a king
        // shuffling back and forth runs the counter up (§7.6).
        let progress = piece == Piece::Man || turn.captures() > 0;
        self.position.play(turn);
        self.progress = if progress {
            0
        } else {
            self.progress.saturating_add(1)
        };
        self.plies = self.plies.saturating_add(1);
        self.seen.push(self.position.repetition_key());

        let termination = self.terminal_position();
        self.termination = termination;
        Ok(termination)
    }

    /// Resign. The opponent wins (GME-4, CHK-4, §7.2).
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

    /// Offer a draw (GME-6, CHK-4, §7.4).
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

    /// Accept the opponent's offer (GME-6, CHK-4, §7.4).
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`] or
    /// [`Rejected::NoOfferToAccept`] when the opponent has none standing.
    pub fn accept_draw(&mut self, seat: u8) -> Result<Termination, Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if !self.offered[usize::from(1 - seat)] {
            return Err(Rejected::NoOfferToAccept);
        }
        self.offered = [false; 2];
        self.termination = Some(Termination::Agreement);
        Ok(Termination::Agreement)
    }

    /// Decline the opponent's offer (GME-6, CHK-4).
    ///
    /// # Errors
    /// [`Rejected::Finished`], [`Rejected::NotAParticipant`] or
    /// [`Rejected::NoOfferToDecline`] when the opponent has none standing.
    pub fn decline_draw(&mut self, seat: u8) -> Result<(), Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if !self.offered[usize::from(1 - seat)] {
            return Err(Rejected::NoOfferToDecline);
        }
        self.offered[usize::from(1 - seat)] = false;
        Ok(())
    }

    /// Apply this game's hard cap: an unfinished game is a draw (CHK-5,
    /// GME-9, T-GME-6).
    pub fn apply_hard_cap(&mut self) -> Termination {
        if let Some(termination) = self.termination {
            return termination;
        }
        self.termination = Some(Termination::HardCap);
        Termination::HardCap
    }

    /// End the game because the player to move ran out of time (CLK-3, §7.3);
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
        if seat <= RED + 1 {
            Ok(())
        } else {
            Err(Rejected::NotAParticipant)
        }
    }

    /// The termination the current position implies, if any (CHK-1, CHK-2).
    fn terminal_position(&self) -> Option<Termination> {
        if legal_turns(&self.position).is_empty() {
            // §7.1: immobilisation and elimination both lose for the side to
            // move; checkers has no stalemate draw.
            return Some(Termination::NoLegalMove {
                winner: 1 - self.position.side_to_move(),
            });
        }
        if self.progress >= NO_PROGRESS_PLIES {
            return Some(Termination::NoProgress);
        }
        if self.repeats_on_next_move() {
            return Some(Termination::Repetition);
        }
        None
    }

    /// Does any legal turn create a position that has already occurred twice
    /// (CHK-2, §7.5)?
    fn repeats_on_next_move(&self) -> bool {
        legal_turns(&self.position).iter().any(|turn| {
            let mut next = self.position;
            next.play(turn);
            let key = next.repetition_key();
            self.seen.iter().filter(|seen| **seen == key).count() >= 2
        })
    }
}
