#![forbid(unsafe_code)]

//! Doushouqi (Dou Shou Qi, "Jungle"; DSQ-1 to DSQ-7), in three layers:
//! [`state`] knows the board and the moves, [`rules`] knows the result,
//! [`clock`] knows the time. [`DoushouqiGame`] wires them to the engine's game
//! contract.
//!
//! The capture ranks follow the spec exactly (DSQ-1: elephant 8, lion 7, tiger
//! 6, leopard 5, wolf 4, dog 3, cat 2, rat 1), which is the weak-first order
//! this spec fixes; some published descriptions number the animals the other
//! way round. The spec wins.

pub mod clock;
pub mod codec;
pub mod movegen;
pub mod rules;
pub mod state;

use superminigames_core::game::{
    Game, GameAction, GameError, GameEvent, GameFactory, GameInput, GameResult, ScoringMode,
    TimeModel,
};
use superminigames_core::ids::{GameId, PlayerId};
use superminigames_core::outcome::{DisqualificationReason, PlayerOutcome};

use crate::clock::Clocks;
use crate::codec::{Action, decode_action, encode_event};
use crate::rules::{DoushouqiState, Rejected};
use crate::state::{BLACK, WHITE};

/// The `GameId` every `doushouqi` round is recorded with (GME-1).
pub const GAME_ID: &str = "doushouqi";
/// The display name of the game (GME-1).
pub const GAME_NAME: &str = "Dou Shou Qi";
/// Doushouqi is a two-player game (GME-2).
pub const PLAYERS: usize = 2;

/// The doushouqi game as the engine sees it (GME-1 to GME-10).
#[derive(Clone, Debug)]
pub struct DoushouqiGame {
    players: Vec<PlayerId>,
    state: DoushouqiState,
    clocks: Clocks,
    /// The seat that left the round, if any (GME-8).
    left: Option<u8>,
}

impl Default for DoushouqiGame {
    fn default() -> Self {
        Self::new()
    }
}

impl DoushouqiGame {
    /// An uninitialized game: no players, no clocks (GAM-4).
    pub fn new() -> Self {
        Self {
            players: Vec::new(),
            state: DoushouqiState::new(),
            clocks: Clocks::new(0),
            left: None,
        }
    }

    /// The board, for tests and for the replay suite (T-REP-1).
    pub fn state(&self) -> &DoushouqiState {
        &self.state
    }

    /// Replace the board, so a test or a reference suite can start from a
    /// hand-built position (GME-11, T-REP-1). The clocks are left alone.
    pub fn set_state(&mut self, state: DoushouqiState) {
        self.state = state;
    }

    /// The clocks, for tests (T-GME-2, T-GME-3).
    pub fn clocks(&self) -> Clocks {
        self.clocks
    }

    /// The seat of a participant, `None` for anyone else (GAM-6).
    fn seat_of(&self, player: PlayerId) -> Option<u8> {
        self.players
            .iter()
            .position(|seated| *seated == player)
            .and_then(|index| u8::try_from(index).ok())
    }

    /// The broadcast for an accepted action (GME-10).
    fn broadcast(&self, action: &[u8]) -> GameEvent {
        GameEvent::Broadcast(encode_event(action, self.clocks, self.state.termination()))
    }

    fn reject(&self, player: PlayerId, reason: &str) -> Vec<GameEvent> {
        vec![GameEvent::InputRejected {
            player,
            reason: reason.to_string(),
        }]
    }

    /// The seat to move, when the game is under way.
    fn side_to_move(&self) -> u8 {
        self.state.side_to_move()
    }

    /// One player action (DSQ-5, DSQ-6, GAM-6).
    fn action(
        &mut self,
        player: PlayerId,
        seat: u8,
        action: GameAction,
        at_ms: u64,
        lag_credit_ms: u32,
    ) -> Result<Vec<GameEvent>, GameError> {
        let decoded = match decode_action(&action) {
            Ok(decoded) => decoded,
            Err(malformed) => return Ok(self.reject(player, malformed.reason())),
        };

        match decoded {
            Action::Move(mv) => {
                if seat != self.side_to_move() {
                    return Ok(self.reject(player, Rejected::OutOfTurn.reason()));
                }
                // T-GME-7: a rejected move must not touch the clock, so legality
                // is checked before the charge.
                if !self.state.is_legal(mv) {
                    return Ok(self.reject(player, Rejected::IllegalMove.reason()));
                }
                // CLK-2: the mover is charged, and only then. A charge past the
                // remaining time loses on time and the move is not applied.
                if self.clocks.charge(seat, at_ms, lag_credit_ms) {
                    let termination = self.state.time_expired(seat);
                    let events = vec![self.broadcast(&[])];
                    debug_assert_eq!(self.state.termination(), Some(termination));
                    return Ok(events);
                }
                if let Err(rejected) = self.state.apply_move(seat, mv) {
                    return Ok(self.reject(player, rejected.reason()));
                }
                Ok(vec![self.broadcast(&action.0)])
            }
            Action::Resign => {
                if let Err(rejected) = self.state.resign(seat) {
                    return Ok(self.reject(player, rejected.reason()));
                }
                Ok(vec![self.broadcast(&action.0)])
            }
            Action::OfferDraw => {
                if let Err(rejected) = self.state.offer_draw(seat) {
                    return Ok(self.reject(player, rejected.reason()));
                }
                Ok(vec![self.broadcast(&action.0)])
            }
            Action::AcceptDraw => {
                if let Err(rejected) = self.state.accept_draw(seat) {
                    return Ok(self.reject(player, rejected.reason()));
                }
                Ok(vec![self.broadcast(&action.0)])
            }
            Action::DeclineDraw => {
                if let Err(rejected) = self.state.decline_draw(seat) {
                    return Ok(self.reject(player, rejected.reason()));
                }
                Ok(vec![self.broadcast(&action.0)])
            }
        }
    }

    /// The engine says a participant left (GME-8).
    fn left_round(&mut self, player: PlayerId) -> Vec<GameEvent> {
        let Some(seat) = self.seat_of(player) else {
            return Vec::new();
        };
        self.left = Some(seat);
        // The round is over, so the state byte is the one a client needs.
        vec![self.broadcast(&[])]
    }

    /// The game's own clock tick (CLK-3, CLK-4, GAM-12).
    fn time_advanced(&mut self, at_ms: u64) -> Vec<GameEvent> {
        let seat = self.side_to_move();
        if at_ms < self.clocks.wakeup_ms(seat) {
            return Vec::new();
        }
        // CLK-4: doushouqi has no draw on a flag, so the opponent always wins.
        self.state.time_expired(seat);
        vec![self.broadcast(&[])]
    }
}

impl Game for DoushouqiGame {
    fn id(&self) -> GameId {
        GameId(GAME_ID.to_string())
    }

    fn name(&self) -> &'static str {
        GAME_NAME
    }

    fn scoring_mode(&self) -> ScoringMode {
        ScoringMode::Placement
    }

    fn time_model(&self) -> TimeModel {
        TimeModel::PlayerClocks
    }

    fn supports_players(&self, count: usize) -> bool {
        count == PLAYERS
    }

    fn initialize(
        &mut self,
        _seed: u64,
        players: &[PlayerId],
        time_limit_ms: u64,
    ) -> Result<(), GameError> {
        if !self.supports_players(players.len()) {
            return Err(GameError::InitFailed(format!(
                "doushouqi needs exactly {PLAYERS} players, got {}",
                players.len()
            )));
        }
        // GAM-4: every field is reset, including after an earlier run.
        // Doushouqi is deterministic (DSQ-5: no randomness at all), so the
        // seed is not used (GAM-3).
        self.players = players.to_vec();
        self.state = DoushouqiState::new();
        self.clocks = Clocks::new(time_limit_ms);
        self.left = None;
        Ok(())
    }

    fn tick(&mut self, at_ms: u64, input: GameInput) -> Result<Vec<GameEvent>, GameError> {
        // GAM-8: once finished, further inputs are ignored.
        if self.is_finished() {
            return Ok(Vec::new());
        }
        if self.players.len() != PLAYERS {
            return Err(GameError::Fatal("tick before initialize".to_string()));
        }

        match input {
            GameInput::Player {
                player,
                action,
                lag_credit_ms,
            } => {
                let Some(seat) = self.seat_of(player) else {
                    return Ok(self.reject(player, "not a participant"));
                };
                self.action(player, seat, action, at_ms, lag_credit_ms)
            }
            GameInput::PlayerLeft(player) => Ok(self.left_round(player)),
            GameInput::TimeAdvanced => Ok(self.time_advanced(at_ms)),
        }
    }

    fn next_wakeup_ms(&self) -> Option<u64> {
        if self.is_finished() {
            return None;
        }
        Some(self.clocks.wakeup_ms(self.side_to_move()))
    }

    fn is_finished(&self) -> bool {
        self.left.is_some() || self.state.is_finished()
    }

    fn result(&self) -> GameResult {
        let mut outcomes = Vec::with_capacity(PLAYERS);
        if self.players.len() != PLAYERS {
            return GameResult { outcomes };
        }
        let player = |seat: u8| self.players[usize::from(seat)];

        if let Some(termination) = self.state.termination() {
            match termination.winner() {
                Some(winner) => {
                    outcomes.push((player(winner), PlayerOutcome::Placed(1)));
                    outcomes.push((player(1 - winner), PlayerOutcome::Placed(2)));
                }
                None => {
                    // GME-4: a draw gives both `Placed(1)`.
                    outcomes.push((player(WHITE), PlayerOutcome::Placed(1)));
                    outcomes.push((player(BLACK), PlayerOutcome::Placed(1)));
                }
            }
        } else if let Some(seat) = self.left {
            // GME-8: the leaver has no result, the opponent wins.
            outcomes.push((
                player(seat),
                PlayerOutcome::NoResult(DisqualificationReason::LeftRound),
            ));
            outcomes.push((player(1 - seat), PlayerOutcome::Placed(1)));
        } else {
            // GME-9, DSQ-7: called while unfinished, this game's hard cap is
            // the higher total rank of the remaining pieces, and a draw only
            // when the two totals are equal.
            match self.state.hard_cap_outcome() {
                Some(winner) => {
                    outcomes.push((player(winner), PlayerOutcome::Placed(1)));
                    outcomes.push((player(1 - winner), PlayerOutcome::Placed(2)));
                }
                None => {
                    outcomes.push((player(WHITE), PlayerOutcome::Placed(1)));
                    outcomes.push((player(BLACK), PlayerOutcome::Placed(1)));
                }
            }
        }
        GameResult { outcomes }
    }
}

/// The factory the server registers (GME-1, WSP-4).
pub fn create() -> Box<dyn Game> {
    Box::new(DoushouqiGame::new())
}

/// The same factory as a plain function value (GAM-1).
pub fn factory() -> GameFactory {
    create
}
