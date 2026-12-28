//! Per-player clocks (CLK-1 to CLK-3, CLK-5, GAM-12) and the checks that drive
//! them (T-GME-2, T-GME-3, T-GME-4).
//!
//! Xiangqi has no equivalent of chess's CLK-4, so a flag is always a loss on
//! time and is tested as one here.

use superminigames_core::game::{Game, GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::PlayerOutcome;
use superminigames_games_xiangqi::XiangqiGame;
use superminigames_games_xiangqi::clock::{CLOCK_GRACE_MS, Clocks, FIRST_MOVE_TIMEOUT_MS};
use superminigames_games_xiangqi::state::{BLACK, RED, START_FEN};

fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

/// A move action: `[0, from, to]` (XQ-3).
fn mv(from: u8, to: u8) -> GameAction {
    GameAction(vec![0, from, to])
}

fn move_input(player: PlayerId, from: u8, to: u8, lag_credit_ms: u32) -> GameInput {
    GameInput::Player {
        player,
        action: mv(from, to),
        lag_credit_ms,
    }
}

/// The side to move's first legal move as an `XQ-3` action, so a test can play
/// a reply without restating the board.
fn any_input(game: &XiangqiGame, player: PlayerId) -> GameInput {
    let found = game
        .state()
        .legal_moves()
        .into_iter()
        .next()
        .expect("the side to move has a legal move");
    move_input(player, found.from, found.to, 0)
}

/// A started game, as the engine starts one.
fn started() -> XiangqiGame {
    let mut game = XiangqiGame::new();
    game.initialize(0xabc, &players(), 600_000)
        .expect("xiangqi accepts two players");
    game
}

/// TEST: T-GME-2
/// REQ: CLK-1, CLK-2, GAM-12
#[test]
fn t_gme_2_clocks_split_the_limit_and_the_first_mover_starts_at_zero() {
    let game = started();
    assert_eq!(game.clocks().remaining(RED), 300_000);
    assert_eq!(game.clocks().remaining(BLACK), 300_000);
    assert_eq!(game.clocks().both(), [300_000, 300_000]);
    assert_eq!(
        game.clocks().turn_start_ms(),
        0,
        "the first mover's clock starts at at_ms = 0"
    );
    assert_eq!(
        game.next_wakeup_ms(),
        Some(u64::from(FIRST_MOVE_TIMEOUT_MS + CLOCK_GRACE_MS)),
        "CLK-3, CLOCK_GRACE_MS"
    );
    assert_eq!(CLOCK_GRACE_MS, 1_000);
    assert_eq!(FIRST_MOVE_TIMEOUT_MS, 30_000);

    // CLK-1: the two clocks together equal time_limit_ms.
    let mut odd = XiangqiGame::new();
    odd.initialize(0xabc, &players(), 600_001)
        .expect("xiangqi accepts two players");
    assert_eq!(
        u64::from(odd.clocks().remaining(RED)) + u64::from(odd.clocks().remaining(BLACK)),
        600_001
    );
}

/// TEST: T-GME-3
/// REQ: CLK-2
#[test]
fn t_gme_3_the_charge_is_elapsed_minus_credit() {
    // CLK-6: a seat's first move is a grace period and is never charged, so each
    // block spends that free move before the charge it checks.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(RED, 0, 0), "the first-move window is free");
    assert_eq!(
        clocks.remaining(RED),
        300_000,
        "the free move costs nothing"
    );
    // REQ: CLK-2 — elapsed 1500 ms and credit 1000 ms charges 500 ms.
    assert!(!clocks.charge(RED, 1_500, 1_000));
    assert_eq!(clocks.remaining(RED), 299_500);
    assert_eq!(clocks.turn_start_ms(), 1_500);

    // REQ: CLK-2 — elapsed 300 ms and credit 1000 ms charges nothing.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(RED, 0, 0), "the first-move window is free");
    assert!(!clocks.charge(RED, 300, 1_000));
    assert_eq!(clocks.remaining(RED), 300_000, "never a negative charge");
    assert_eq!(clocks.turn_start_ms(), 300);

    // A charge past the remaining time loses on time.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(BLACK, 0, 0), "the first-move window is free");
    assert!(clocks.charge(BLACK, 300_001, 0));
    assert_eq!(clocks.remaining(BLACK), 0);
}

/// TEST: T-GME-3
/// REQ: CLK-2
///
/// The clock only moves when the engine ticks it, never from a wall clock
/// (GAM-2). Two ticks with the same `at_ms` charge nothing the second time.
#[test]
fn t_gme_3_a_repeated_tick_charges_nothing() {
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(RED, 0, 0), "the first-move window is free");
    assert!(!clocks.charge(RED, 5_000, 0));
    assert_eq!(clocks.turn_start_ms(), 5_000);
    assert!(!clocks.charge(RED, 5_000, 0));
    assert_eq!(clocks.remaining(RED), 295_000);
}

/// TEST: T-GME-3
/// REQ: GAM-13, CLK-2
///
/// A rejected action is not charged, and neither is an accepted one for the
/// wrong player.
#[test]
fn t_gme_3_a_rejected_move_costs_no_clock_time() {
    let mut game = started();
    // Out of turn: Black cannot open the game.
    let events = game
        .tick(5_000, move_input(players()[1], 7, 26, 0))
        .expect("a tick never fails here");
    assert!(matches!(
        events.as_slice(),
        [GameEvent::InputRejected { .. }]
    ));
    assert_eq!(game.clocks().both(), [300_000, 300_000]);
    assert_eq!(game.clocks().turn_start_ms(), 0);

    // Accepted: CLK-6 makes the first move of the round a free grace, so the
    // 5_000 ms elapsed and the 1_000 ms of credit charge nothing, but the turn
    // still starts at that `at_ms`.
    game.tick(5_000, move_input(players()[0], 70, 67, 1_000))
        .expect("a tick never fails here");
    assert_eq!(game.clocks().remaining(RED), 300_000);
    assert_eq!(game.clocks().remaining(BLACK), 300_000);
    assert_eq!(game.clocks().turn_start_ms(), 5_000);
}

/// TEST: T-GME-4
/// REQ: CLK-3, GAM-12, GME-4
#[test]
fn t_gme_4_a_clock_reaching_zero_loses_the_game() {
    let players = players();
    let mut game = started();

    // CLK-6: the first-move timeout is the earliest wake-up, so the flag is
    // not the next one; tick straight to the flag deadline (CLK-3).
    let wakeup = 301_000;
    let events = game
        .tick(wakeup, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert_eq!(events.len(), 1, "the flag is broadcast");
    assert!(game.is_finished(), "the flag ended the game");

    let outcomes = game.result().outcomes;
    assert_eq!(outcomes.len(), 2, "every participant is reported (GAM-7)");
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[1])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1)),
        "the opponent wins"
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[0])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the loser is Placed(2), not a disqualification"
    );
    assert_eq!(
        game.next_wakeup_ms(),
        None,
        "a finished game has no wake-up"
    );
}

/// TEST: T-GME-4
/// REQ: CLK-3
#[test]
fn t_gme_4_a_move_before_the_wake_up_is_processed_normally() {
    let mut game = started();
    let players = players();
    // CLK-6: each seat's first move is a grace period and costs nothing, so the
    // clock can be spent down by the moves that follow them.
    let red_open = any_input(&game, players[0]);
    game.tick(0, red_open).expect("a tick never fails here");
    let black_open = any_input(&game, players[1]);
    game.tick(0, black_open).expect("a tick never fails here");
    assert_eq!(
        game.clocks().remaining(RED),
        300_000,
        "both first moves free"
    );

    // A move one millisecond before the limit is a legal charge.
    let events = game
        .tick(299_999, any_input(&game, players[0]))
        .expect("a tick never fails here");
    assert!(matches!(events.as_slice(), [GameEvent::Broadcast(_)]));
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(RED), 1);
    // CLK-2: the opponent's clock now starts at that `at_ms`.
    assert_eq!(game.clocks().turn_start_ms(), 299_999);
    // Both first moves are behind us, so only the flag is left to wake for.
    assert_eq!(game.next_wakeup_ms(), Some(299_999 + 300_000 + 1_000));
}

/// TEST: T-GME-4
/// REQ: CLK-3, GME-4
#[test]
fn t_gme_4_a_move_past_the_remaining_time_flags_the_mover() {
    let players = players();
    let mut game = started();
    // CLK-6: the first move arrives past the first-move deadline, so it loses.
    game.tick(300_001, move_input(players[0], 70, 67, 0))
        .expect("a tick never fails here");
    assert!(
        game.is_finished(),
        "the clock failed, so the move was not applied"
    );
    assert_eq!(
        game.state().position().to_fen(),
        START_FEN,
        "a flagged move never reaches the board"
    );
    assert_eq!(
        game.result()
            .outcomes
            .iter()
            .find(|(id, _)| *id == players[0])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2))
    );
}

/// TEST: T-GME-2
/// REQ: CLK-3, GAM-12
///
/// `TimeAdvanced` before the wake-up does nothing at all.
#[test]
fn t_gme_2_time_advanced_early_changes_nothing() {
    let mut game = started();
    let events = game
        .tick(10_000, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert!(events.is_empty(), "no clock has run out yet");
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(RED), 300_000);
}

/// TEST: T-GME-15
/// REQ: CLK-6
#[test]
fn t_gme_15_a_missing_first_move_loses_at_the_first_move_timeout() {
    let players = players();
    let mut game = started();

    let deadline = u64::from(FIRST_MOVE_TIMEOUT_MS + CLOCK_GRACE_MS);
    assert_eq!(game.next_wakeup_ms(), Some(deadline), "CLK-6");
    assert!(
        game.tick(deadline - 1, GameInput::TimeAdvanced)
            .expect("a tick never fails here")
            .is_empty(),
        "nothing ends before the deadline"
    );
    assert!(!game.is_finished());

    let events = game
        .tick(deadline, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert_eq!(events.len(), 1, "the timeout is broadcast");
    assert!(game.is_finished());
    let outcomes = game.result().outcomes;
    assert_eq!(outcomes.len(), 2, "every participant is reported (GAM-7)");
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[0])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the first mover has not moved, so they lose"
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[1])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1)),
        "the opponent wins"
    );
}

/// TEST: T-GME-15
/// REQ: CLK-6
#[test]
fn t_gme_15_a_first_move_at_29_seconds_is_accepted() {
    let players = players();
    let mut game = started();

    let events = game
        .tick(29_000, move_input(players[0], 70, 67, 0))
        .expect("a tick never fails here");
    assert_eq!(events.len(), 1, "the first move is accepted and broadcast");
    assert!(!game.is_finished(), "the game continues");
    assert_eq!(game.clocks().turn_start_ms(), 29_000);
    assert_eq!(
        game.next_wakeup_ms(),
        Some(29_000 + u64::from(FIRST_MOVE_TIMEOUT_MS + CLOCK_GRACE_MS)),
        "CLK-6: the second mover's first-move deadline is now the wake-up"
    );
}

/// TEST: T-GME-15
/// REQ: CLK-6
#[test]
fn t_gme_15_a_missing_second_move_loses_at_the_first_move_timeout() {
    let players = players();
    let mut game = started();

    // The first mover plays at 29_000 ms; the second mover's turn starts there.
    game.tick(29_000, move_input(players[0], 70, 67, 0))
        .expect("a tick never fails here");
    assert!(!game.is_finished(), "the game continues");

    // CLK-6: the second mover also has FIRST_MOVE_TIMEOUT_MS + CLOCK_GRACE_MS.
    let deadline = 29_000 + u64::from(FIRST_MOVE_TIMEOUT_MS + CLOCK_GRACE_MS);
    assert_eq!(game.next_wakeup_ms(), Some(deadline), "CLK-6");
    assert!(
        game.tick(deadline - 1, GameInput::TimeAdvanced)
            .expect("a tick never fails here")
            .is_empty(),
        "nothing ends before the deadline"
    );
    assert!(!game.is_finished());

    let events = game
        .tick(deadline, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert_eq!(events.len(), 1, "the timeout is broadcast");
    assert!(game.is_finished());
    let outcomes = game.result().outcomes;
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[1])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the second mover has not moved, so they lose"
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[0])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1)),
        "the opponent wins"
    );
}
