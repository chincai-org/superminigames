//! Per-player clocks (CLK-1 to CLK-5, GAM-12) and the checks that drive them
//! (T-GME-2, T-GME-3, T-GME-4, T-GME-5, T-GME-6, T-GME-7).

use superminigames_core::game::{Game, GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::{DisqualificationReason, PlayerOutcome};
use superminigames_games_checkers::CheckersGame;
use superminigames_games_checkers::clock::{CLOCK_GRACE_MS, Clocks, FIRST_MOVE_TIMEOUT_MS};
use superminigames_games_checkers::state::{RED, WHITE};

fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

/// A turn action: `[0, n, sq_1, .., sq_n]` (CHK-3).
fn turn(squares: &[u8]) -> GameAction {
    let mut bytes = vec![0, squares.len() as u8];
    bytes.extend_from_slice(squares);
    GameAction(bytes)
}

/// Red's first move, `8-12`.
fn opening() -> GameAction {
    turn(&[8, 12])
}

/// The side to move's first legal turn as a `CHK-3` action, so a test can play
/// a reply without restating the board (§6.1).
fn any_input(game: &CheckersGame, player: PlayerId) -> GameInput {
    let turn = game
        .state()
        .legal_turns()
        .into_iter()
        .next()
        .expect("the side to move has a legal turn");
    let mut bytes = vec![0, (turn.landings.len() + 1) as u8, turn.from];
    bytes.extend_from_slice(&turn.landings);
    GameInput::Player {
        player,
        action: GameAction(bytes),
        lag_credit_ms: 0,
    }
}

fn outcome_of(game: &CheckersGame, player: PlayerId) -> Option<PlayerOutcome> {
    game.result()
        .outcomes
        .iter()
        .find(|(id, _)| *id == player)
        .map(|(_, outcome)| *outcome)
}

/// TEST: T-GME-2
/// REQ: CLK-1, CLK-2, GME-4
#[test]
fn t_gme_2_clocks_split_the_limit_and_the_first_mover_starts_at_zero() {
    let players = players();
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("checkers accepts two players");

    assert_eq!(game.clocks().remaining(RED), 300_000);
    assert_eq!(game.clocks().remaining(WHITE), 300_000);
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
    let mut odd = CheckersGame::new();
    odd.initialize(0xabc, &players, 600_001)
        .expect("two players");
    assert_eq!(
        u64::from(odd.clocks().remaining(RED)) + u64::from(odd.clocks().remaining(WHITE)),
        600_001
    );
    assert_eq!(odd.clocks().remaining(RED), 300_001, "Red takes the odd ms");
}

/// TEST: T-GME-8
/// REQ: GME-3, RND-11
#[test]
fn t_gme_8_the_first_player_may_open_and_the_second_is_out_of_turn() {
    let players = players();
    let action = opening();

    let mut first_game = CheckersGame::new();
    first_game
        .initialize(0xabc, &players, 600_000)
        .expect("checkers accepts two players");
    let accepted = first_game
        .tick(
            1,
            GameInput::Player {
                player: players[0],
                action: action.clone(),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick never fails here");
    assert!(matches!(accepted.as_slice(), [GameEvent::Broadcast(_)]));
    assert_eq!(first_game.state().plies(), 1, "players[0] moves first");

    let mut second_game = CheckersGame::new();
    second_game
        .initialize(0xabc, &players, 600_000)
        .expect("checkers accepts two players");
    let rejected = second_game
        .tick(
            1,
            GameInput::Player {
                player: players[1],
                action,
                lag_credit_ms: 0,
            },
        )
        .expect("a tick never fails here");
    assert!(matches!(
        rejected.as_slice(),
        [GameEvent::InputRejected { .. }]
    ));
    assert_eq!(
        second_game.state().plies(),
        0,
        "the out-of-turn action changed nothing"
    );
}

/// TEST: T-GME-2
/// REQ: CLK-2, GAM-12
///
/// `TimeAdvanced` before the wake-up does nothing at all.
#[test]
fn t_gme_2_time_advanced_early_changes_nothing() {
    let players = players();
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");
    let events = game
        .tick(10_000, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert!(events.is_empty(), "no clock has run out yet");
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(RED), 300_000);
}

/// TEST: T-GME-3
/// REQ: CLK-2
#[test]
fn t_gme_3_the_charge_is_elapsed_minus_credit() {
    // CLK-6: a seat's first move is a grace period and is never charged, so each
    // block spends that free move before the charge it checks.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(WHITE, 0, 0), "the first-move window is free");
    assert_eq!(
        clocks.remaining(WHITE),
        300_000,
        "the free move costs nothing"
    );
    // REQ: CLK-2 — elapsed 1500 ms and credit 1000 ms charges 500 ms.
    assert!(!clocks.charge(WHITE, 1_500, 1_000));
    assert_eq!(clocks.remaining(WHITE), 299_500);
    assert_eq!(clocks.turn_start_ms(), 1_500);

    // REQ: CLK-2 — elapsed 300 ms and credit 1000 ms charges nothing.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(WHITE, 0, 0), "the first-move window is free");
    assert!(!clocks.charge(WHITE, 300, 1_000));
    assert_eq!(clocks.remaining(WHITE), 300_000, "never a negative charge");
    assert_eq!(clocks.turn_start_ms(), 300);

    // A charge past the remaining time loses on time.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(WHITE, 0, 0), "the first-move window is free");
    assert!(clocks.charge(WHITE, 300_001, 0));
    assert_eq!(clocks.remaining(WHITE), 0);
}

/// TEST: T-GME-3
/// REQ: CLK-2, GAM-2
///
/// The clock only moves when the engine ticks it, never from a wall clock. Two
/// ticks with the same `at_ms` charge nothing the second time.
#[test]
fn t_gme_3_a_repeated_tick_charges_nothing() {
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(WHITE, 0, 0), "the first-move window is free");
    assert!(!clocks.charge(WHITE, 5_000, 0));
    assert_eq!(clocks.turn_start_ms(), 5_000);
    assert!(!clocks.charge(WHITE, 5_000, 0));
    assert_eq!(clocks.remaining(WHITE), 295_000);
}

/// TEST: T-GME-4
/// REQ: CLK-3, CLK-4, GAM-12, GME-4
#[test]
fn t_gme_4_a_clock_reaching_zero_loses_the_game() {
    let players = players();
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    // CLK-6: the first-move timeout is the earliest wake-up, so the flag is
    // not the next one; tick straight to the flag deadline (CLK-3).
    let wakeup = 301_000;
    let events = game
        .tick(wakeup, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert_eq!(events.len(), 1, "the flag is broadcast");
    assert!(game.is_finished(), "the flag ended the game");

    assert_eq!(
        game.result().outcomes.len(),
        2,
        "every participant is reported (GAM-7)"
    );
    assert_eq!(
        outcome_of(&game, players[WHITE as usize]),
        Some(PlayerOutcome::Placed(1)),
        "the opponent wins"
    );
    assert_eq!(
        outcome_of(&game, players[RED as usize]),
        Some(PlayerOutcome::Placed(2)),
        "checkers has no material-draw fallback, so the flagger loses (§7.3)"
    );
    assert_eq!(
        game.next_wakeup_ms(),
        None,
        "a finished game has no wake-up"
    );

    let later = game
        .tick(wakeup + 60_000, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert!(later.is_empty(), "GAM-8: the round already ended");
}

/// TEST: T-GME-4
/// REQ: CLK-2, CLK-3
#[test]
fn t_gme_4_a_move_before_the_wake_up_is_processed_normally() {
    let players = players();
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    // CLK-6: each seat's first move is a grace period and costs nothing, so the
    // clock can be spent down by the moves that follow them.
    let red_open = any_input(&game, players[RED as usize]);
    game.tick(0, red_open).expect("a tick never fails here");
    let white_open = any_input(&game, players[WHITE as usize]);
    game.tick(0, white_open).expect("a tick never fails here");
    assert_eq!(
        game.clocks().remaining(RED),
        300_000,
        "both first moves free"
    );

    // A move one millisecond before the limit is a legal charge.
    let events = game
        .tick(299_999, any_input(&game, players[RED as usize]))
        .expect("a tick never fails here");
    assert!(
        matches!(events.as_slice(), [GameEvent::Broadcast(_)]),
        "the accepted turn is broadcast"
    );
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(RED), 1);
    assert_eq!(game.state().plies(), 3, "the turn was applied");
    // CLK-2: the opponent's clock now starts at that `at_ms`.
    assert_eq!(game.clocks().turn_start_ms(), 299_999);
    // Both first turns are behind us, so only the flag is left to wake for.
    assert_eq!(game.next_wakeup_ms(), Some(299_999 + 300_000 + 1_000));
}

/// TEST: T-GME-4
/// REQ: CLK-3, CLK-4
#[test]
fn t_gme_4_a_move_past_the_remaining_time_flags_the_mover() {
    let players = players();
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    // Red has 300_000 ms; the turn arrives one millisecond past that.
    game.tick(
        300_001,
        GameInput::Player {
            player: players[RED as usize],
            action: opening(),
            lag_credit_ms: 0,
        },
    )
    .expect("a tick never fails here");
    assert!(
        game.is_finished(),
        "the clock failed, so the turn was not applied"
    );
    assert_eq!(game.state().plies(), 0, "the late turn was dropped");
    assert_eq!(
        outcome_of(&game, players[RED as usize]),
        Some(PlayerOutcome::Placed(2))
    );
    assert_eq!(
        outcome_of(&game, players[WHITE as usize]),
        Some(PlayerOutcome::Placed(1))
    );
}

/// TEST: T-GME-7
/// REQ: GAM-13, CLK-2
///
/// A rejected action costs nothing, and only an accepted turn charges (T-GME-7).
#[test]
fn t_gme_7_a_rejected_action_does_not_move_the_clock() {
    let players = players();
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    // Out of turn: White may not open.
    let events = game
        .tick(
            20_000,
            GameInput::Player {
                player: players[WHITE as usize],
                action: opening(),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick never fails here");
    assert!(matches!(
        events.as_slice(),
        [GameEvent::InputRejected { .. }]
    ));
    assert_eq!(game.clocks().remaining(WHITE), 300_000, "no charge");
    assert_eq!(game.clocks().turn_start_ms(), 0);

    // Malformed: still no charge, and the clock has not started for Red either.
    game.tick(
        25_000,
        GameInput::Player {
            player: players[RED as usize],
            action: GameAction(vec![0, 1, 8]),
            lag_credit_ms: 0,
        },
    )
    .expect("a tick never fails here");
    assert_eq!(game.clocks().remaining(RED), 300_000, "no charge");
    assert_eq!(game.state().side_to_move(), RED);
    assert_eq!(game.clocks().turn_start_ms(), 0, "no rejection moved it");

    // CLK-6: an accepted first turn is a free grace, and the turn starts at its
    // own `at_ms`, not at the rejections.
    let events = game
        .tick(
            25_000,
            GameInput::Player {
                player: players[RED as usize],
                action: opening(),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick never fails here");
    assert!(
        matches!(events.as_slice(), [GameEvent::Broadcast(_)]),
        "the accepted turn is broadcast"
    );
    assert_eq!(game.clocks().remaining(RED), 300_000, "the free first turn");
    assert_eq!(game.clocks().turn_start_ms(), 25_000);

    // The turns after the grace charge from their own start, so the rejected
    // actions above still cost nothing.
    let white_open = any_input(&game, players[WHITE as usize]);
    game.tick(25_000, white_open)
        .expect("a tick never fails here");
    game.tick(35_000, any_input(&game, players[RED as usize]))
        .expect("a tick never fails here");
    assert_eq!(game.clocks().remaining(RED), 290_000);
    assert_eq!(game.clocks().turn_start_ms(), 35_000);
}

/// TEST: T-GME-5
/// REQ: GME-8, RND-9
#[test]
fn t_gme_5_player_left_gives_no_result_to_the_leaver() {
    let players = players();
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");
    let events = game
        .tick(1_000, GameInput::PlayerLeft(players[WHITE as usize]))
        .expect("a tick never fails here");
    assert_eq!(events.len(), 1, "the departure is broadcast");
    assert!(game.is_finished());
    assert_eq!(game.next_wakeup_ms(), None);
    assert_eq!(
        outcome_of(&game, players[WHITE as usize]),
        Some(PlayerOutcome::NoResult(DisqualificationReason::LeftRound))
    );
    assert_eq!(
        outcome_of(&game, players[RED as usize]),
        Some(PlayerOutcome::Placed(1))
    );
    let later = game
        .tick(
            2_000,
            GameInput::Player {
                player: players[RED as usize],
                action: opening(),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick never fails here");
    assert!(later.is_empty(), "GAM-8: no action after the round ended");
}

/// TEST: T-GME-15
/// REQ: CLK-6
#[test]
fn t_gme_15_a_missing_first_move_loses_at_the_first_move_timeout() {
    let players = players();
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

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
            .find(|(id, _)| *id == players[RED as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the first mover has not moved, so they lose"
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[WHITE as usize])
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
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    let events = game
        .tick(
            29_000,
            GameInput::Player {
                player: players[RED as usize],
                action: opening(),
                lag_credit_ms: 0,
            },
        )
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
    let mut game = CheckersGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    // The first mover plays at 29_000 ms; the second mover's turn starts there.
    game.tick(
        29_000,
        GameInput::Player {
            player: players[RED as usize],
            action: opening(),
            lag_credit_ms: 0,
        },
    )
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
            .find(|(id, _)| *id == players[WHITE as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the second mover has not moved, so they lose"
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[RED as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1)),
        "the opponent wins"
    );
}
