//! The engine's shared command, event, state and report types (TYP-1, section 3).
//!
//! These are the values the actor loop and the server exchange in process: the
//! [`Command`] the server sends, the [`EngineEvent`] the actor publishes, and the
//! lobby, round and match values those events carry (ARC-2, ARC-3). They are
//! engine-internal and derive no `Serialize`/`Deserialize` (TYP-1, PRO-4); the
//! server owns the mapping to the protocol types (PRO-4).

use superminigames_core::config::{MatchConfig, SettingsUpdate};
use superminigames_core::game::{GameAction, GameEvent};
use superminigames_core::ids::{GameId, JoinCode, LobbyId, MatchId, Player, PlayerId};
use superminigames_core::outcome::DisqualificationReason;
use superminigames_logic::phase::Phase;

// `Command::Input::received_at` carries a `tokio::time::Instant`, never the
// `std` one: the actor is the only reader of time (ARC-4, CI-2).
use tokio::time::Instant;

use crate::report::{PlayerStatus, ReplayLog, RoundStatus, Standing};

/// A command the server sends to one actor (TYP-1, ARC-2).
#[derive(Clone, Debug)]
pub enum Command {
    /// A player joins an open lobby (LOB-2, LOB-3).
    Join {
        player: Player,
        code: Option<JoinCode>,
    },
    /// A player leaves the lobby or the match (LOB-11, LOB-15, section 8).
    Leave { player: PlayerId },
    /// A seated player sets or clears Ready (LOB-5).
    SetReady { player: PlayerId, ready: bool },
    /// The host replaces the lobby settings (LOB-6).
    UpdateSettings {
        player: PlayerId,
        update: SettingsUpdate,
    },
    /// The host cancels the lobby (LOB-10).
    Cancel { player: PlayerId },
    /// The host starts the match with the server-drawn seed (LOB-9, SRV-10).
    StartMatch { player: PlayerId, seed: u64 },
    /// A transport connection change from the server (LOB-15, PRS-1).
    Connection { player: PlayerId, connected: bool },
    /// In-round game input (section 7).
    Input {
        player: PlayerId,
        action: GameAction,
        lag_credit_ms: u32,
        received_at: Instant,
    },
}

/// Something an actor publishes to the server (TYP-1, ARC-3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// The client-visible lobby state after an accepted command (PRO-14).
    LobbyChanged(LobbySnapshot),
    /// A validated phase transition (ARC-3, section 12.1).
    PhaseChanged(Phase),
    /// A slot's countdown begins (RND-15, PRO-22).
    ///
    /// Emitted when a slot's `ROUND_BREAK` wait starts, including slot 0.
    SlotStarting { round_index: u32 },
    /// A slot is starting (section 5, stage B).
    RoundStarting {
        round_index: u32,
        game: GameId,
        participants: Vec<PlayerId>,
        time_limit_secs: u64,
    },
    /// An event the running game produced (GAM-6).
    Game { round_index: u32, event: GameEvent },
    /// A player's observable presence (PRS-6).
    PlayerStatus {
        player: PlayerId,
        status: PlayerStatus,
    },
    /// A participant's reconnect grace expired, so they are out of this round
    /// (PRS-6, PRS-7, PRO-14).
    ///
    /// This is the only carrier of "left the round": it is neither a `Standing`
    /// change (PRS-8) nor a `NoResult` score (RND-9), and it says nothing about
    /// the player's presence, which stays `Away` (PRS-12). The server uses it
    /// for `Resync { is_participant }`.
    RoundDisqualified { round_index: u32, player: PlayerId },
    /// A slot finished (MTH-2, stage B).
    RoundFinished(RoundRecord),
    /// The match is over (MTH-3).
    MatchFinished(MatchReport),
}

/// One seated player's match state (TYP-1, ARC-1).
///
/// `ready` is meaningful in the lobby only. `connected` is changed only by
/// `Command::Connection` (PRS-1). `absent_streak` and `standing` change only at
/// a round start (PRS-2, PRS-3, PRS-8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerState {
    pub player: Player,
    pub ready: bool,
    pub connected: bool,
    pub standing: Standing,
    pub absent_streak: u32,
    pub total_points: u32,
}

/// What a client may see of a lobby (TYP-1, PRO-14).
///
/// The join code itself is never included; only the `private` flag is (PRO-15).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LobbySnapshot {
    pub lobby_id: LobbyId,
    pub host: PlayerId,
    /// `(player, ready)` in seat order.
    pub seats: Vec<(Player, bool)>,
    pub config: MatchConfig,
    pub private: bool,
    pub settings_locked: bool,
}

/// What the engine reports about one round slot (TYP-1, MTH-3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundRecord {
    pub round_index: u32,
    pub game: Option<GameId>,
    /// Participants in seat order (RND-3, RND-11).
    pub participants: Vec<PlayerId>,
    pub attempts: u8,
    pub status: RoundStatus,
    /// `(player, place, points)`, empty when `status` is `Skipped` (SCR-2).
    pub placements: Vec<(PlayerId, u8, u32)>,
    /// Round disqualifications only; not a `Standing` (PRS-8, section 12.3).
    pub round_disqualified: Vec<(PlayerId, DisqualificationReason)>,
    /// Absent InMatch players in a forfeit round: they take the places below the
    /// present winner and score 0 (RND-14). Empty for every other status.
    pub forfeited: Vec<PlayerId>,
    /// Players removed at this slot's round start (PRS-3).
    pub removed_this_round: Vec<PlayerId>,
    /// Present only when `EngineOptions.record_replays` is set (REP-3).
    pub replay: Option<ReplayLog>,
}

/// One player's line in the final ranking (TYP-1, FIN-1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankEntry {
    pub player: PlayerId,
    /// Competition ranking; ties share a rank (FIN-1).
    pub rank: u32,
    pub total_points: u32,
    pub standing: Standing,
}

/// The complete result of a match (TYP-1, MTH-3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchReport {
    pub match_id: MatchId,
    pub lobby_id: LobbyId,
    pub config: MatchConfig,
    pub rounds: Vec<RoundRecord>,
    /// Every seated player, in seat order (FIN-1).
    pub final_ranking: Vec<RankEntry>,
    /// True if the end condition fired before all slots were processed (PRS-10).
    pub ended_early: bool,
}
