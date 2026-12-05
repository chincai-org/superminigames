//! Engine report and state value types (TYP-1, section 3).
//!
//! These types are engine-internal. They do not cross a crate or network
//! boundary, so they derive no `Serialize`/`Deserialize` (TYP-1, PRO-4); the
//! server owns the mapping to the protocol types (PRO-4). Only the derives the
//! engine needs are added.

use superminigames_core::game::GameInput;
use superminigames_core::ids::{GameId, PlayerId};

pub use crate::types::{LobbySnapshot, MatchReport, PlayerState, RankEntry, RoundRecord};

/// A player's standing in a match (PRS-3, PRS-4). `Removed` is permanent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Still in the match; may be absent for a round and return later (PRS-5).
    InMatch,
    /// Removed by the absent-streak rule; never plays again (PRS-4).
    Removed,
}

/// Why a round slot was not scored (TYP-1, section 12.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// Fewer than 2 participants (RND-3).
    NotEnoughPlayers,
    /// No eligible game (RND-4).
    EmptyPool,
    /// All `START_ATTEMPTS` attempts failed (FLR-3).
    StartFailed,
    /// Every participant ended with `NoResult` (SCR-9).
    NoResults,
    /// The game result failed validation (RND-9).
    InvalidReport,
    /// The game returned `GameError::Fatal` or panicked (FLR-4).
    GameAborted,
}

/// Whether a round scored points or was skipped (TYP-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundStatus {
    /// A game produced a valid result for every present participant (SCR-1).
    Scored,
    /// One present InMatch player won by forfeit because every other InMatch
    /// player was absent at the round start (RND-14). No game was selected.
    Forfeit,
    /// The slot awarded no points (RND-3, RND-6, SCR-9).
    Skipped(SkipReason),
}

/// One round's full record, from the game down to the replay (TYP-1, REP-1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayLog {
    pub game: GameId,
    pub game_seed: u64,
    /// Participants in first-mover order (RND-11).
    pub players: Vec<PlayerId>,
    pub time_limit_ms: u64,
    /// `(at_ms, input)` in the exact order ticked (REP-1).
    pub inputs: Vec<(u64, GameInput)>,
}

/// A player's observable presence (TYP-1, PRS-6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerStatus {
    Present,
    Away,
    Removed,
}
