//! Per-player clocks (CLK-1 to CLK-5) and the checks that drive them
//! (T-GME-2, T-GME-3, T-GME-4, T-GME-5, T-GME-7).

use superminigames_core::game::{Game, GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::{DisqualificationReason, PlayerOutcome};
use superminigames_games_doushouqi::DoushouqiGame;
use superminigames_games_doushouqi::clock::{
    CLOCK_GRACE_MS, Clocks, FIRST_MOVE_TIMEOUT_MS, FIRST_MOVER,
};
use superminigames_games_doushouqi::codec::ACTION_RESIGN;
use superminigames_games_doushouqi::state::{BLACK, WHITE};

fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

/// A move action: `[0, from, to]` (DSQ-5).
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

/// The side to move's first legal move as a `DSQ-5` action, so a test can play
/// a reply without restating the board.
fn any_input(game: &DoushouqiGame, player: PlayerId) -> GameInput {
    let found = game
        .state()
        .legal_moves()
        .into_iter()
        .next()
        .expect("the side to move has a legal move");
    move_input(player, found.from, found.to, 0)
}

/// A started game with the standard 600 s limit, as the spec checks use.
fn started(players: &[PlayerId]) -> DoushouqiGame {
    let mut game = DoushouqiGame::new();
    game.initialize(0xabc, players, 600_000)
        .expect("doushouqi accepts two players");
    game
}

/// TEST: T-GME-2
/// REQ: CLK-1, CLK-2, GME-3
#[test]
fn t_gme_2_clocks_split_the_limit_and_the_first_mover_starts_at_zero() {
    let players = players();
    let game = started(&players);

    assert_eq!(game.clocks().remaining(WHITE), 300_000);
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
    assert_eq!(FIRST_MOVER, WHITE, "DSQ-5: White moves first");

    // CLK-1: the two clocks together equal time_limit_ms, odd millisecond and
    // all, and the first mover takes the odd one.
    let odd = Clocks::new(600_001);
    assert_eq!(
        u64::from(odd.remaining(WHITE)) + u64::from(odd.remaining(BLACK)),
        600_001
    );
    assert_eq!(odd.remaining(WHITE), 300_001);
    assert_eq!(odd.remaining(BLACK), 300_000);
    assert_eq!(Clocks::new(600_000).turn_start_ms(), 0);
}

/// TEST: T-GME-3
/// REQ: CLK-2
#[test]
fn t_gme_3_the_charge_is_the_elapsed_time_minus_the_lag_credit() {
    let mut clocks = Clocks::new(600_000);

    // CLK-6: a seat's first move is a grace period and is never charged, so each
    // block spends that free move before the charge it checks.
    assert!(!clocks.charge(WHITE, 0, 0), "the first-move window is free");
    // The spec's own numbers: 1_500 ms elapsed with 1_000 ms credit is 500 ms.
    assert!(!clocks.charge(WHITE, 1_500, 1_000), "500 ms is affordable");
    assert_eq!(clocks.remaining(WHITE), 299_500);
    assert_eq!(
        clocks.turn_start_ms(),
        1_500,
        "CLK-2: the opponent's turn starts at that at_ms"
    );
    assert_eq!(
        clocks.remaining(BLACK),
        300_000,
        "only the mover is charged"
    );

    // Credit above the elapsed time charges nothing.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(WHITE, 0, 0), "the first-move window is free");
    assert!(!clocks.charge(WHITE, 300, 1_000));
    assert_eq!(clocks.remaining(WHITE), 300_000, "the charge is 0");
    assert_eq!(clocks.turn_start_ms(), 300);

    // A second charge at the same at_ms has nothing left to charge.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(WHITE, 0, 0), "the first-move window is free");
    assert!(!clocks.charge(WHITE, 1_500, 1_000));
    assert!(!clocks.charge(WHITE, 1_500, 0));
    assert_eq!(clocks.remaining(WHITE), 299_500);

    // A charge of exactly the remaining time is affordable; the clock is then
    // empty, and the wake-up is that deadline plus the grace.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(BLACK, 0, 0), "the first-move window is free");
    assert!(
        !clocks.charge(BLACK, 300_000, 0),
        "the boundary is affordable"
    );
    assert_eq!(clocks.remaining(BLACK), 0);
    assert_eq!(clocks.wakeup_ms(BLACK), 301_000);
}

/// TEST: T-GME-4
/// REQ: CLK-3
#[test]
fn t_gme_4_a_move_before_the_wake_up_is_processed_normally() {
    let players = players();
    let mut game = started(&players);

    // CLK-6: each seat's first move is a grace period and costs nothing, so the
    // clock can be spent down by the moves that follow them.
    let white_open = any_input(&game, players[WHITE as usize]);
    game.tick(0, white_open).expect("a tick never fails here");
    let black_open = any_input(&game, players[BLACK as usize]);
    game.tick(0, black_open).expect("a tick never fails here");
    assert_eq!(
        game.clocks().remaining(WHITE),
        300_000,
        "both first moves free"
    );

    // A move one millisecond before the limit is a legal charge.
    let events = game
        .tick(299_999, any_input(&game, players[WHITE as usize]))
        .expect("a tick never fails here");
    assert!(matches!(events.as_slice(), [GameEvent::Broadcast(_)]));
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(WHITE), 1);
    // CLK-2: the opponent's clock now starts at that at_ms.
    assert_eq!(game.clocks().turn_start_ms(), 299_999);
    assert_eq!(game.clocks().remaining(BLACK), 300_000);
    // Both first moves are behind us, so only the flag is left to wake for.
    assert_eq!(game.next_wakeup_ms(), Some(299_999 + 300_000 + 1_000));
}

/// TEST: T-GME-4
/// REQ: CLK-3
#[test]
fn t_gme_4_a_move_past_the_remaining_time_flags_the_mover() {
    let players = players();
    let mut game = started(&players);

    // CLK-6: the first move arrives past the first-move deadline, so it loses.
    game.tick(300_001, move_input(players[WHITE as usize], 20, 27, 0))
        .expect("a tick never fails here");
    assert!(
        game.is_finished(),
        "the clock failed, so the move was not applied"
    );
    assert_eq!(game.state().plies(), 0, "a flagged move is not played");
    assert_eq!(
        game.result()
            .outcomes
            .iter()
            .find(|(id, _)| *id == players[WHITE as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "CLK-4: doushouqi has no draw on a flag"
    );
    assert_eq!(
        game.next_wakeup_ms(),
        None,
        "a finished game has no wake-up"
    );
}

/// TEST: T-GME-3
/// REQ: CLK-2, GAM-12
///
/// The lag credit is what lets a move that was sent in time still arrive in
/// time (SCP-4 clamps it to `CLOCK_GRACE_MS`).
#[test]
fn t_gme_3_the_lag_credit_can_save_a_late_looking_move() {
    let players = players();
    let mut game = started(&players);

    // CLK-6: each seat's first move is a grace period and costs nothing, so the
    // clock can be spent down by the moves that follow them.
    let white_open = any_input(&game, players[WHITE as usize]);
    game.tick(0, white_open).expect("a tick never fails here");
    let black_open = any_input(&game, players[BLACK as usize]);
    game.tick(0, black_open).expect("a tick never fails here");
    assert_eq!(
        game.clocks().remaining(WHITE),
        300_000,
        "both first moves free"
    );

    // Without credit this would be 1 ms too late.
    let events = game
        .tick(300_000, move_input(players[WHITE as usize], 20, 27, 1_000))
        .expect("a tick never fails here");
    assert!(
        matches!(events.as_slice(), [GameEvent::Broadcast(_)]),
        "600 ms after the credit is affordable"
    );
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(WHITE), 1_000);
}

/// TEST: T-GME-4
/// REQ: CLK-3, CLK-4, GAM-12
#[test]
fn t_gme_4_time_advanced_at_the_wake_up_gives_the_opponent_the_win() {
    let players = players();
    let mut game = started(&players);

    // CLK-6: the first-move timeout is the earliest wake-up, so the flag is
    // not the next one; tick straight to the flag deadline (CLK-3).
    let wakeup = 301_000;
    let events = game
        .tick(wakeup, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert!(matches!(events.as_slice(), [GameEvent::Broadcast(_)]));
    assert!(game.is_finished());
    let outcomes = game.result().outcomes;
    assert_eq!(outcomes.len(), 2);
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[WHITE as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the mover whose clock ran out loses"
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[BLACK as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1))
    );
}

/// TEST: T-GME-4
/// REQ: GAM-12
///
/// `TimeAdvanced` before the wake-up does nothing at all.
#[test]
fn t_gme_4_time_advanced_early_changes_nothing() {
    let players = players();
    let mut game = started(&players);

    let events = game
        .tick(10_000, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert!(events.is_empty(), "no clock has run out yet");
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(WHITE), 300_000);
    assert_eq!(
        game.next_wakeup_ms(),
        Some(u64::from(FIRST_MOVE_TIMEOUT_MS + CLOCK_GRACE_MS))
    );
}

/// TEST: T-GME-5
/// REQ: GME-8, RND-9
#[test]
fn t_gme_5_player_left_gives_no_result_to_the_leaver() {
    let players = players();
    let mut game = started(&players);

    let events = game
        .tick(1_000, GameInput::PlayerLeft(players[BLACK as usize]))
        .expect("a tick never fails here");
    assert_eq!(events.len(), 1, "the departure is broadcast");
    assert!(game.is_finished());
    let outcomes = game.result().outcomes;
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[BLACK as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::NoResult(DisqualificationReason::LeftRound))
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[WHITE as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1))
    );
    assert_eq!(game.next_wakeup_ms(), None, "the round is over");
}

/// TEST: T-GME-7
/// REQ: GAM-13, CLK-2
#[test]
fn t_gme_7_a_rejected_move_does_not_touch_the_clock() {
    let players = players();
    let mut game = started(&players);

    // There is no piece on d5, so the move is illegal.
    let events = game
        .tick(5_000, move_input(players[WHITE as usize], 31, 38, 0))
        .expect("a tick never fails here");
    assert!(
        matches!(events.as_slice(), [GameEvent::InputRejected { .. }]),
        "an illegal move is rejected: {events:?}"
    );
    assert_eq!(game.clocks().remaining(WHITE), 300_000);
    assert_eq!(game.clocks().turn_start_ms(), 0);
    assert!(!game.is_finished());
    assert_eq!(
        game.next_wakeup_ms(),
        Some(u64::from(FIRST_MOVE_TIMEOUT_MS + CLOCK_GRACE_MS))
    );

    // Black's move is out of turn, and costs just as little.
    let events = game
        .tick(60_000, move_input(players[BLACK as usize], 42, 35, 0))
        .expect("a tick never fails here");
    assert!(
        matches!(events.as_slice(), [GameEvent::InputRejected { .. }]),
        "an out-of-turn move is rejected: {events:?}"
    );
    assert_eq!(game.clocks().remaining(BLACK), 300_000);
    assert_eq!(game.clocks().turn_start_ms(), 0, "the turn never started");
    assert_eq!(game.state().plies(), 0);
}

/// TEST: T-GME-1
/// REQ: GME-4, GME-6, DSQ-6
///
/// Resigning and agreeing a draw end the round at once and cost no time.
#[test]
fn t_gme_1_the_draw_and_resign_actions_come_through_the_clock() {
    let players = players();
    let mut game = started(&players);

    // An offer by the player to move is broadcast and ends nothing.
    let events = game
        .tick(
            1_000,
            GameInput::Player {
                player: players[WHITE as usize],
                action: GameAction(vec![2]),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick never fails here");
    assert!(matches!(events.as_slice(), [GameEvent::Broadcast(_)]));
    assert!(!game.is_finished());
    assert!(game.state().has_offer(WHITE));
    assert_eq!(
        game.clocks().remaining(WHITE),
        300_000,
        "no charge for an offer"
    );

    // The opponent accepts, and both are drawn.
    game.tick(
        2_000,
        GameInput::Player {
            player: players[BLACK as usize],
            action: GameAction(vec![3]),
            lag_credit_ms: 0,
        },
    )
    .expect("a tick never fails here");
    assert!(game.is_finished());
    assert!(
        game.result()
            .outcomes
            .iter()
            .all(|(_, outcome)| matches!(outcome, PlayerOutcome::Placed(1)))
    );

    // A resignation by the other seat is the opponent's win.
    let mut game = started(&players);
    game.tick(
        3_000,
        GameInput::Player {
            player: players[WHITE as usize],
            action: GameAction(vec![ACTION_RESIGN]),
            lag_credit_ms: 0,
        },
    )
    .expect("a tick never fails here");
    assert!(game.is_finished());
    assert_eq!(
        game.result()
            .outcomes
            .iter()
            .find(|(id, _)| *id == players[BLACK as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1))
    );
}

/// TEST: T-GME-15
/// REQ: CLK-6
#[test]
fn t_gme_15_a_missing_first_move_loses_at_the_first_move_timeout() {
    let players = players();
    let mut game = started(&players);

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
            .find(|(id, _)| *id == players[WHITE as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the first mover has not moved, so they lose"
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[BLACK as usize])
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
    let mut game = started(&players);

    let events = game
        .tick(29_000, move_input(players[WHITE as usize], 20, 27, 0))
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
    let mut game = started(&players);

    // The first mover plays at 29_000 ms; the second mover's turn starts there.
    game.tick(29_000, move_input(players[WHITE as usize], 20, 27, 0))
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
            .find(|(id, _)| *id == players[BLACK as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the second mover has not moved, so they lose"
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
