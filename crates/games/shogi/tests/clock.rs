//! Clock split, charging and flag behavior (CLK-1..CLK-5, T-GME-2..T-GME-7).

use superminigames_core::game::{Game, GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::{DisqualificationReason, PlayerOutcome};
use superminigames_games_shogi::ShogiGame;
use superminigames_games_shogi::clock::{CLOCK_GRACE_MS, Clocks, FIRST_MOVE_TIMEOUT_MS};
use superminigames_games_shogi::codec::{Action, encode_action};
use superminigames_games_shogi::state::{GOTE, Move, SENTE};

fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}
fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

// TEST: T-GME-2
// REQ: CLK-1, CLK-2, GME-4
#[test]
fn t_gme_2_clocks_split_limit_and_start_at_zero() {
    let players = players();
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");
    assert_eq!(game.clocks().both(), [300_000, 300_000]);
    assert_eq!(game.clocks().turn_start_ms(), 0);
    assert_eq!(
        game.next_wakeup_ms(),
        Some(u64::from(FIRST_MOVE_TIMEOUT_MS + CLOCK_GRACE_MS))
    );
    assert_eq!(CLOCK_GRACE_MS, 1_000);
    assert_eq!(FIRST_MOVE_TIMEOUT_MS, 30_000);

    let mut odd = ShogiGame::new();
    odd.initialize(0, &players, 600_001)
        .expect("two players accepted");
    assert_eq!(odd.clocks().both(), [300_001, 300_000]);
}

// TEST: T-GME-3
// REQ: CLK-2
#[test]
fn t_gme_3_charge_elapsed_minus_lag_credit_and_clamp() {
    // CLK-6: a seat's first move is a grace period and is never charged, so the
    // block spends that free move before the charge it checks.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(SENTE, 0, 0), "the first-move window is free");
    assert_eq!(
        clocks.remaining(SENTE),
        300_000,
        "the free move costs nothing"
    );
    assert!(!clocks.charge(SENTE, 1_500, 1_000));
    assert_eq!(clocks.remaining(SENTE), 299_500);
    assert_eq!(clocks.turn_start_ms(), 1_500);
    assert!(!clocks.charge(SENTE, 1_800, 1_000));
    assert_eq!(
        clocks.remaining(SENTE),
        299_500,
        "credit exceeds elapsed time"
    );
    assert_eq!(clocks.turn_start_ms(), 1_800);

    let mut expired = Clocks::new(600_000);
    assert!(
        !expired.charge(SENTE, 0, 0),
        "the first-move window is free"
    );
    assert!(expired.charge(SENTE, 300_001, 0));
    assert_eq!(expired.remaining(SENTE), 0);
}

// TEST: T-GME-4
// REQ: CLK-3, GAM-12, GME-4
#[test]
fn t_gme_4_time_advanced_at_wakeup_flags_sente() {
    let players = players();
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");
    // CLK-6: the first-move timeout is the earliest wake-up, so tick straight
    // to the flag deadline (CLK-3).
    let wakeup = 301_000;
    let events = game
        .tick(wakeup, GameInput::TimeAdvanced)
        .expect("time tick succeeds");
    assert_eq!(events.len(), 1);
    assert!(game.is_finished());
    let outcomes = game.result().outcomes;
    assert!(outcomes.contains(&(players[0], PlayerOutcome::Placed(2))));
    assert!(outcomes.contains(&(players[1], PlayerOutcome::Placed(1))));
    assert_eq!(game.next_wakeup_ms(), None);
}

// TEST: T-GME-4
// REQ: CLK-3
#[test]
fn t_gme_4_early_time_tick_does_not_charge_or_finish() {
    let players = players();
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");
    assert!(
        game.tick(10_000, GameInput::TimeAdvanced)
            .expect("tick succeeds")
            .is_empty()
    );
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(SENTE), 300_000);
}

// TEST: T-GME-4
// REQ: CLK-4, SHG-5
#[test]
fn t_gme_4_flag_always_loses_in_shogi() {
    // CLK-6: the first move is a free grace, so Sent's 1 000 ms half of the
    // 2 000 ms limit is only charged from the move after it.
    let mut clocks = Clocks::new(2_000);
    assert!(!clocks.charge(SENTE, 0, 0), "the first-move window is free");
    assert!(clocks.charge(SENTE, 1_001, 0));
    let mut state = superminigames_games_shogi::rules::ShogiState::new();
    let termination = state.time_expired(SENTE);
    assert_eq!(termination.winner(), Some(GOTE));
    assert_eq!(termination.state_byte(), 2);
}

// TEST: T-GME-6
// REQ: GME-9, SHG-5
#[test]
fn t_gme_6_hard_cap_draws_every_unfinished_position() {
    let players = players();
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");
    assert_eq!(game.result().outcomes.len(), 2);
    assert!(
        game.result()
            .outcomes
            .iter()
            .all(|(_, outcome)| *outcome == PlayerOutcome::Placed(1))
    );
}

// TEST: T-GME-5
// REQ: GME-8
#[test]
fn t_gme_5_player_left_gives_no_result_to_the_leaver() {
    let players = players();
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");
    let events = game
        .tick(1_000, GameInput::PlayerLeft(players[0]))
        .expect("a tick never fails here");
    assert_eq!(events.len(), 1, "the departure is broadcast");
    assert!(game.is_finished());
    assert_eq!(game.next_wakeup_ms(), None);
    let outcomes = game.result().outcomes;
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[0])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::NoResult(DisqualificationReason::LeftRound))
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[1])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1))
    );
}

// TEST: T-GME-7
// REQ: GAM-13, CLK-2
#[test]
fn t_gme_7_illegal_and_out_of_turn_moves_leave_the_clocks_unchanged() {
    let players = players();
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");
    let rejected = [
        // Sente's pawn on 54 may only step straight to 45.
        (players[0], Move::new(54, 36)),
        // Sente's pawn moved by Gote.
        (players[1], Move::new(54, 45)),
    ];
    for (player, mv) in rejected {
        let events = game
            .tick(
                1_000,
                GameInput::Player {
                    player,
                    action: GameAction(encode_action(Action::Move(mv))),
                    lag_credit_ms: 0,
                },
            )
            .expect("a tick never fails here");
        let [event] = events.as_slice() else {
            panic!("one rejection expected, got {events:?}");
        };
        let GameEvent::InputRejected {
            player: rejected_player,
            ..
        } = event
        else {
            panic!("a rejection expected, got {event:?}");
        };
        assert_eq!(*rejected_player, player);
        assert_eq!(game.clocks().remaining(SENTE), 300_000);
        assert_eq!(game.clocks().remaining(GOTE), 300_000);
        assert_eq!(game.clocks().turn_start_ms(), 0);
        assert!(!game.is_finished());
    }
}

// TEST: T-GME-8
// REQ: GME-3, RND-11, SHG-3
#[test]
fn t_gme_8_the_first_player_moves_first() {
    let players = players();
    let action = GameAction(encode_action(Action::Move(Move::new(54, 45))));

    let mut first = ShogiGame::new();
    first
        .initialize(0, &players, 600_000)
        .expect("two players accepted");
    let accepted = first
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
    assert_eq!(first.state().plies(), 1, "players[0] plays Sente (GME-3)");
    assert_eq!(first.state().side_to_move(), GOTE);

    let mut second = ShogiGame::new();
    second
        .initialize(0, &players, 600_000)
        .expect("two players accepted");
    let rejected = second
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
        second.state().plies(),
        0,
        "the out-of-turn action changed nothing"
    );
    assert_eq!(second.state().side_to_move(), SENTE);
}

/// TEST: T-GME-15
/// REQ: CLK-6
#[test]
fn t_gme_15_a_missing_first_move_loses_at_the_first_move_timeout() {
    let players = players();
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");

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
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");

    let events = game
        .tick(
            29_000,
            GameInput::Player {
                player: players[0],
                action: GameAction(encode_action(Action::Move(Move::new(54, 45)))),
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
    let mut game = ShogiGame::new();
    game.initialize(0, &players, 600_000)
        .expect("two players accepted");

    // The first mover plays at 29_000 ms; the second mover's turn starts there.
    game.tick(
        29_000,
        GameInput::Player {
            player: players[0],
            action: GameAction(encode_action(Action::Move(Move::new(54, 45)))),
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
