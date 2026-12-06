#![forbid(unsafe_code)]

//! Chess (CHS-1 to CHS-5), in three layers: [`state`] knows the board and the
//! moves, [`rules`] knows the result, [`clock`] knows the time. [`ChessGame`]
//! wires them to the engine's game contract.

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
use crate::rules::{ChessState, Termination};
use crate::state::{BLACK, WHITE};

/// The `GameId` every `chess` round is recorded with (GME-1).
pub const GAME_ID: &str = "chess";
/// The display name of the game (GME-1).
pub const GAME_NAME: &str = "Chess";
/// Chess is a two-player game (GME-2).
pub const PLAYERS: usize = 2;

/// The chess game as the engine sees it (GME-1 to GME-10).
#[derive(Clone, Debug)]
pub struct ChessGame {
    players: Vec<PlayerId>,
    state: ChessState,
    clocks: Clocks,
    /// The seat that left the round, if any (GME-8).
    left: Option<u8>,
}

impl Default for ChessGame {
    fn default() -> Self {
        Self::new()
    }
}

impl ChessGame {
    /// An uninitialized game: no players, no clocks (GAM-4).
    pub fn new() -> Self {
        Self {
            players: Vec::new(),
            state: ChessState::new(),
            clocks: Clocks::new(0),
            left: None,
        }
    }

    /// The board, for tests and for the replay suite (T-REP-1).
    pub fn state(&self) -> &ChessState {
        &self.state
    }

    /// Replace the board, so a test or a reference suite can start from a FEN
    /// (CHS-3, T-REP-1). The clocks are left alone.
    pub fn set_state(&mut self, state: ChessState) {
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

    /// End the game because `seat`'s clock ran out (CLK-3, CLK-4).
    ///
    /// Chess is a draw when the opponent could never mate, even with help.
    fn flag(&mut self, seat: u8) -> Termination {
        let winner = 1 - seat;
        if !self.state.position().has_mating_material(winner) {
            return self.state.apply_hard_cap();
        }
        self.state.time_expired(seat)
    }

    /// One player action (CHS-3, CHS-4, GAM-6).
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
                    return Ok(self.reject(player, crate::rules::Rejected::OutOfTurn.reason()));
                }
                // T-GME-7: a rejected move must not touch the clock, so legality
                // is checked before the charge.
                if !self.state.is_legal(mv) {
                    return Ok(self.reject(player, crate::rules::Rejected::IllegalMove.reason()));
                }
                // CLK-2: the mover is charged, and only then. A charge past the
                // remaining time loses on time and the move is not applied.
                if self.clocks.charge(seat, at_ms, lag_credit_ms) {
                    let termination = self.flag(seat);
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
        self.flag(seat);
        vec![self.broadcast(&[])]
    }
}

impl Game for ChessGame {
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
                "chess needs exactly {PLAYERS} players, got {}",
                players.len()
            )));
        }
        // GAM-4: every field is reset, including after an earlier run. Chess is
        // deterministic, so the seed is not used (GAM-3).
        self.players = players.to_vec();
        self.state = ChessState::new();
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
            // GME-9, CHS-5: called while unfinished, chess's hard cap is a draw.
            outcomes.push((player(WHITE), PlayerOutcome::Placed(1)));
            outcomes.push((player(BLACK), PlayerOutcome::Placed(1)));
        }
        GameResult { outcomes }
    }
}

/// The factory the server registers (GME-1, WSP-4).
pub fn create() -> Box<dyn Game> {
    Box::new(ChessGame::new())
}

/// The same factory as a plain function value (GAM-1).
pub fn factory() -> GameFactory {
    create
}
