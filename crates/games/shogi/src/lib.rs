#![forbid(unsafe_code)]

//! Shogi (`将棋`), implementing SHG-1 to SHG-5 and the shared game contract.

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
use crate::rules::{Rejected, ShogiState, Termination};
use crate::state::{GOTE, SENTE};

/// The `GameId` every Shogi round is recorded with (GME-1).
pub const GAME_ID: &str = "shogi";
/// The display name of the game (GME-1).
pub const GAME_NAME: &str = "Shogi";
/// Shogi has two players (GME-2).
pub const PLAYERS: usize = 2;

/// Shogi as the engine sees it (GME-1 to GME-10).
#[derive(Clone, Debug)]
pub struct ShogiGame {
    players: Vec<PlayerId>,
    state: ShogiState,
    clocks: Clocks,
    left: Option<u8>,
}

impl Default for ShogiGame {
    fn default() -> Self {
        Self::new()
    }
}

impl ShogiGame {
    /// An uninitialized game.
    pub fn new() -> Self {
        Self {
            players: Vec::new(),
            state: ShogiState::new(),
            clocks: Clocks::new(0),
            left: None,
        }
    }

    /// The board and rules state, for reference and replay suites.
    pub fn state(&self) -> &ShogiState {
        &self.state
    }

    /// Replace the current rules state for a test/reference position.
    pub fn set_state(&mut self, state: ShogiState) {
        self.state = state;
    }

    /// Clocks, for conformance tests.
    pub const fn clocks(&self) -> Clocks {
        self.clocks
    }

    fn seat_of(&self, player: PlayerId) -> Option<u8> {
        self.players
            .iter()
            .position(|seated| *seated == player)
            .and_then(|seat| u8::try_from(seat).ok())
    }

    fn broadcast(&self, action: &[u8]) -> GameEvent {
        encode_event(action, self.clocks, self.state.termination())
    }

    fn reject(&self, player: PlayerId, reason: &str) -> Vec<GameEvent> {
        vec![GameEvent::InputRejected {
            player,
            reason: reason.to_string(),
        }]
    }

    fn side_to_move(&self) -> u8 {
        self.state.side_to_move()
    }

    /// End the game because `seat`'s clock ran out. Shogi has no flag-fall draw.
    fn flag(&mut self, seat: u8) -> Termination {
        self.state.time_expired(seat)
    }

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
                // Check legality before charging: an illegal action cannot change the clock (T-GME-7).
                if !self.state.is_legal(mv) {
                    return Ok(self.reject(player, Rejected::IllegalMove.reason()));
                }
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
            Action::Resign => match self.state.resign(seat) {
                Ok(_) => Ok(vec![self.broadcast(&action.0)]),
                Err(rejected) => Ok(self.reject(player, rejected.reason())),
            },
            Action::OfferDraw => match self.state.offer_draw(seat) {
                Ok(()) => Ok(vec![self.broadcast(&action.0)]),
                Err(rejected) => Ok(self.reject(player, rejected.reason())),
            },
            Action::AcceptDraw => match self.state.accept_draw(seat) {
                Ok(_) => Ok(vec![self.broadcast(&action.0)]),
                Err(rejected) => Ok(self.reject(player, rejected.reason())),
            },
            Action::DeclineDraw => match self.state.decline_draw(seat) {
                Ok(()) => Ok(vec![self.broadcast(&action.0)]),
                Err(rejected) => Ok(self.reject(player, rejected.reason())),
            },
        }
    }

    fn left_round(&mut self, player: PlayerId) -> Vec<GameEvent> {
        let Some(seat) = self.seat_of(player) else {
            return Vec::new();
        };
        self.left = Some(seat);
        vec![self.broadcast(&[])]
    }

    fn time_advanced(&mut self, at_ms: u64) -> Vec<GameEvent> {
        let seat = self.side_to_move();
        if at_ms < self.clocks.wakeup_ms(seat) {
            return Vec::new();
        }
        self.flag(seat);
        vec![self.broadcast(&[])]
    }
}

impl Game for ShogiGame {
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
                "Shogi needs exactly {PLAYERS} players, got {}",
                players.len()
            )));
        }
        self.players = players.to_vec();
        self.state = ShogiState::new();
        self.clocks = Clocks::new(time_limit_ms);
        self.left = None;
        Ok(())
    }

    fn tick(&mut self, at_ms: u64, input: GameInput) -> Result<Vec<GameEvent>, GameError> {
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
            None
        } else {
            Some(self.clocks.wakeup_ms(self.side_to_move()))
        }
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
                    outcomes.push((player(SENTE), PlayerOutcome::Placed(1)));
                    outcomes.push((player(GOTE), PlayerOutcome::Placed(1)));
                }
            }
        } else if let Some(seat) = self.left {
            outcomes.push((
                player(seat),
                PlayerOutcome::NoResult(DisqualificationReason::LeftRound),
            ));
            outcomes.push((player(1 - seat), PlayerOutcome::Placed(1)));
        } else {
            // SHG-5 / GME-9: the game's own hard-cap result is a draw.
            outcomes.push((player(SENTE), PlayerOutcome::Placed(1)));
            outcomes.push((player(GOTE), PlayerOutcome::Placed(1)));
        }
        GameResult { outcomes }
    }
}

/// The factory the server registers (GME-1).
pub fn create() -> Box<dyn Game> {
    Box::new(ShogiGame::new())
}
/// The same factory as a plain function value (GAM-1).
pub fn factory() -> GameFactory {
    create
}
