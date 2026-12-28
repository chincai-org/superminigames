//! Authoritative Shogi legality, repetition, and terminal rules (SHG-1, SHG-2).

use crate::movegen::{is_legal, legal_moves};
use crate::state::{Move, Position};

/// A terminal cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Termination {
    /// The opponent has no legal move, in check or not.
    NoLegalMove {
        winner: u8,
    },
    /// Sennichite without exactly one perpetual checker.
    FourfoldRepetition,
    /// One player gave check on every move in the fourfold cycle.
    PerpetualCheck {
        loser: u8,
    },
    Resignation {
        winner: u8,
    },
    TimeExpired {
        winner: u8,
    },
    Agreement,
    HardCap,
}

impl Termination {
    /// Winning seat, or none for a draw.
    pub const fn winner(self) -> Option<u8> {
        match self {
            Self::NoLegalMove { winner }
            | Self::Resignation { winner }
            | Self::TimeExpired { winner } => Some(winner),
            Self::PerpetualCheck { loser } => Some(1 - loser),
            Self::FourfoldRepetition | Self::Agreement | Self::HardCap => None,
        }
    }

    /// GME-10 status byte.
    pub const fn state_byte(self) -> u8 {
        match self.winner() {
            Some(0) => 1,
            Some(_) => 2,
            None => 3,
        }
    }

    /// Short diagnostic message.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::NoLegalMove { .. } => "no legal moves",
            Self::FourfoldRepetition => "fourfold repetition",
            Self::PerpetualCheck { .. } => "perpetual check",
            Self::Resignation { .. } => "resignation",
            Self::TimeExpired { .. } => "time expired",
            Self::Agreement => "draw agreed",
            Self::HardCap => "round deadline",
        }
    }
}

/// Why a game action was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    Finished,
    NotAParticipant,
    OutOfTurn,
    IllegalMove,
    NoOfferToAccept,
    NoOfferToDecline,
    OfferPending,
}

impl Rejected {
    /// Text suitable for `InputRejected`.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Finished => "the game is over",
            Self::NotAParticipant => "not a player in this game",
            Self::OutOfTurn => "not your turn",
            Self::IllegalMove => "illegal shogi move or drop",
            Self::NoOfferToAccept | Self::NoOfferToDecline => "the opponent has not offered a draw",
            Self::OfferPending => "a draw offer is already standing",
        }
    }
}

/// Mutable rules state for one game.
#[derive(Clone, Debug)]
pub struct ShogiState {
    position: Position,
    positions: Vec<Position>,
    /// Whether each mover gave check, aligned with transitions from positions[i].
    checks: Vec<(u8, bool)>,
    offered: [bool; 2],
    termination: Option<Termination>,
    plies: u32,
}

impl Default for ShogiState {
    fn default() -> Self {
        Self::new()
    }
}

impl ShogiState {
    /// Standard initial position.
    pub fn new() -> Self {
        Self::from_position(Position::start())
    }

    /// Rules state seeded with an explicit diagram position.
    pub fn from_position(position: Position) -> Self {
        Self {
            position,
            positions: vec![position],
            checks: Vec::new(),
            offered: [false; 2],
            termination: None,
            plies: 0,
        }
    }

    /// Current board and hands.
    pub const fn position(&self) -> &Position {
        &self.position
    }
    /// Side to move.
    pub const fn side_to_move(&self) -> u8 {
        self.position.side_to_move()
    }
    /// Completed plies.
    pub const fn plies(&self) -> u32 {
        self.plies
    }
    /// Terminal cause, if any.
    pub const fn termination(&self) -> Option<Termination> {
        self.termination
    }
    /// Whether the game is finished.
    pub const fn is_finished(&self) -> bool {
        self.termination.is_some()
    }
    /// Whether `seat` has a draw offer outstanding.
    pub fn has_offer(&self, seat: u8) -> bool {
        self.offered
            .get(usize::from(seat))
            .copied()
            .unwrap_or(false)
    }
    /// Whether `mv` is legal from this position.
    pub fn is_legal(&self, mv: Move) -> bool {
        !self.is_finished() && is_legal(&self.position, mv)
    }
    /// List legal moves in deterministic order.
    pub fn legal_moves(&self) -> Vec<Move> {
        if self.is_finished() {
            Vec::new()
        } else {
            legal_moves(&self.position)
        }
    }

    /// Apply a legal move or drop.
    pub fn apply_move(&mut self, seat: u8, mv: Move) -> Result<Option<Termination>, Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if seat != self.side_to_move() {
            return Err(Rejected::OutOfTurn);
        }
        if !is_legal(&self.position, mv) {
            return Err(Rejected::IllegalMove);
        }
        self.offered[usize::from(1 - seat)] = false;
        self.position.play(mv);
        self.plies = self.plies.saturating_add(1);
        self.checks
            .push((seat, self.position.in_check(self.position.side_to_move())));
        self.positions.push(self.position);
        self.termination = self.terminal_position();
        Ok(self.termination)
    }

    /// Resign; the other participant wins.
    pub fn resign(&mut self, seat: u8) -> Result<Termination, Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        let termination = Termination::Resignation { winner: 1 - seat };
        self.termination = Some(termination);
        Ok(termination)
    }

    /// Offer a draw.
    pub fn offer_draw(&mut self, seat: u8) -> Result<(), Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if self.offered[usize::from(seat)] {
            return Err(Rejected::OfferPending);
        }
        self.offered[usize::from(seat)] = true;
        Ok(())
    }

    /// Accept an outstanding offer from the other player.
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

    /// Decline an outstanding offer from the other player.
    pub fn decline_draw(&mut self, seat: u8) -> Result<(), Rejected> {
        self.require_playing()?;
        self.require_participant(seat)?;
        if !self.offered[usize::from(1 - seat)] {
            return Err(Rejected::NoOfferToDecline);
        }
        self.offered[usize::from(1 - seat)] = false;
        Ok(())
    }

    /// End due to a clock flag; Shogi has no insufficient-material exception.
    pub fn time_expired(&mut self, loser: u8) -> Termination {
        if let Some(termination) = self.termination {
            return termination;
        }
        let termination = Termination::TimeExpired { winner: 1 - loser };
        self.termination = Some(termination);
        termination
    }

    /// Apply the game-owned hard-cap draw unless already finished.
    pub fn apply_hard_cap(&mut self) -> Termination {
        if let Some(termination) = self.termination {
            return termination;
        }
        self.termination = Some(Termination::HardCap);
        Termination::HardCap
    }

    fn require_playing(&self) -> Result<(), Rejected> {
        if self.is_finished() {
            Err(Rejected::Finished)
        } else {
            Ok(())
        }
    }
    fn require_participant(&self, seat: u8) -> Result<(), Rejected> {
        if seat <= 1 {
            Ok(())
        } else {
            Err(Rejected::NotAParticipant)
        }
    }

    fn terminal_position(&self) -> Option<Termination> {
        if legal_moves(&self.position).is_empty() {
            return Some(Termination::NoLegalMove {
                winner: 1 - self.position.side_to_move(),
            });
        }
        let current = self.position;
        let occurrences: Vec<usize> = self
            .positions
            .iter()
            .enumerate()
            .filter_map(|(index, position)| (*position == current).then_some(index))
            .collect();
        if occurrences.len() < 4 {
            return None;
        }
        let first = occurrences[occurrences.len() - 4];
        let mut all_check = [true; 2];
        for (side, gave_check) in self.checks.iter().skip(first).copied() {
            all_check[usize::from(side)] &= gave_check;
        }
        match all_check {
            [true, false] => Some(Termination::PerpetualCheck { loser: 0 }),
            [false, true] => Some(Termination::PerpetualCheck { loser: 1 }),
            _ => Some(Termination::FourfoldRepetition),
        }
    }
}
