//! Per-player clocks (CLK-1 to CLK-5, GAM-12) and the checks that drive them
//! (T-GME-2, T-GME-3, T-GME-4).

use superminigames_core::game::{Game, GameAction, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::{DisqualificationReason, PlayerOutcome};
use superminigames_games_chess::ChessGame;
use superminigames_games_chess::clock::{CLOCK_GRACE_MS, Clocks};
use superminigames_games_chess::state::{BLACK, WHITE};

fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

/// A move action: `[0, from, to, promotion]` (CHS-3).
fn mv(from: u8, to: u8) -> GameAction {
    GameAction(vec![0, from, to, 0])
}

fn move_input(player: PlayerId, from: u8, to: u8, lag_credit_ms: u32) -> GameInput {
    GameInput::Player {
        player,
        action: mv(from, to),
        lag_credit_ms,
    }
}

/// TEST: T-GME-2
/// REQ: CLK-1, CLK-2, GME-4
#[test]
fn t_gme_2_clocks_split_the_limit_and_the_first_mover_starts_at_zero() {
    let players = players();
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("chess accepts two players");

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
        Some(301_000),
        "CLK-3, CLOCK_GRACE_MS"
    );
    assert_eq!(CLOCK_GRACE_MS, 1_000);

    // CLK-1: the two clocks together equal time_limit_ms.
    let mut odd = ChessGame::new();
    odd.initialize(0xabc, &players, 600_001)
        .expect("two players");
    assert_eq!(
        u64::from(odd.clocks().remaining(WHITE)) + u64::from(odd.clocks().remaining(BLACK)),
        600_001
    );
}

/// TEST: T-GME-3
/// REQ: CLK-2
#[test]
fn t_gme_3_the_charge_is_elapsed_minus_credit() {
    let mut clocks = Clocks::new(600_000);
    // REQ: CLK-2 — elapsed 1500 ms and credit 1000 ms charges 500 ms.
    assert!(!clocks.charge(WHITE, 1_500, 1_000));
    assert_eq!(clocks.remaining(WHITE), 299_500);
    assert_eq!(clocks.turn_start_ms(), 1_500);

    // REQ: CLK-2 — elapsed 300 ms and credit 1000 ms charges nothing.
    let mut clocks = Clocks::new(600_000);
    assert!(!clocks.charge(WHITE, 300, 1_000));
    assert_eq!(clocks.remaining(WHITE), 300_000, "never a negative charge");
    assert_eq!(clocks.turn_start_ms(), 300);

    // A charge past the remaining time loses on time.
    let mut clocks = Clocks::new(600_000);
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
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    // The wake-up is exactly when the first mover's clock runs out (CLK-3).
    let wakeup = game.next_wakeup_ms().expect("the game is running");
    assert_eq!(wakeup, 301_000);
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
            .find(|(id, _)| *id == players[BLACK as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(1)),
        "the opponent wins"
    );
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[WHITE as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2)),
        "the loser is Placed(2), not a disqualification "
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
    let players = players();
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    // A move one millisecond before the limit is a legal charge.
    let events = game
        .tick(299_999, move_input(players[WHITE as usize], 12, 28, 0))
        .expect("a tick never fails here");
    assert!(matches!(
        events.as_slice(),
        [superminigames_core::game::GameEvent::Broadcast(_)]
    ));
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(WHITE), 1);
    // CLK-2: the opponent's clock now starts at that `at_ms`.
    assert_eq!(game.clocks().turn_start_ms(), 299_999);
    // Waiting for the opponent now wakes at their own deadline.
    assert_eq!(game.next_wakeup_ms(), Some(299_999 + 300_000 + 1_000));
}

/// TEST: T-GME-4
/// REQ: CLK-3
#[test]
fn t_gme_4_a_move_past_the_remaining_time_flags_the_mover() {
    let players = players();
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");

    // White has 300_000 ms; the move arrives one millisecond past that.
    game.tick(300_001, move_input(players[WHITE as usize], 12, 28, 0))
        .expect("a tick never fails here");
    assert!(
        game.is_finished(),
        "the clock failed, so the move was not applied"
    );
    let outcomes = game.result().outcomes;
    assert_eq!(
        outcomes
            .iter()
            .find(|(id, _)| *id == players[WHITE as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2))
    );
}

/// TEST: T-GME-4
/// REQ: CLK-4, CHS-1
#[test]
fn t_gme_4_flagging_against_a_lone_king_is_a_draw() {
    let players = players();
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");
    // Black has only a king, so Black could never mate: CLK-4 makes it a draw.
    game.set_state(
        superminigames_games_chess::rules::ChessState::from_position(
            superminigames_games_chess::state::Position::from_fen("4k3/8/8/8/8/8/8/R3K3 w - - 0 1")
                .expect("a valid FEN"),
        ),
    );

    let wakeup = game.next_wakeup_ms().expect("the game is running");
    game.tick(wakeup, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert!(game.is_finished());
    let outcomes = game.result().outcomes;
    for (_, outcome) in &outcomes {
        assert_eq!(
            *outcome,
            PlayerOutcome::Placed(1),
            "CLK-4: insufficient mating material makes the flag a draw"
        );
    }
    assert_eq!(outcomes.len(), 2);
}

/// TEST: T-GME-4
/// REQ: CLK-4, CHS-1
///
/// The same flag with mating material on the other side is a loss, so the draw
/// above really comes from the material rule.
#[test]
fn t_gme_4_flagging_against_mating_material_is_a_loss() {
    let players = players();
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");
    // Black has a rook, so Black can mate; White flagging is a loss, and the
    // winner is Black. White is `players[0]`, so White is `Placed(2)`.
    game.set_state(
        superminigames_games_chess::rules::ChessState::from_position(
            superminigames_games_chess::state::Position::from_fen("4k2r/8/8/8/8/8/8/4K3 w - - 0 1")
                .expect("a valid FEN"),
        ),
    );
    let wakeup = game.next_wakeup_ms().expect("the game is running");
    game.tick(wakeup, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert_eq!(
        game.result()
            .outcomes
            .iter()
            .find(|(id, _)| *id == players[WHITE as usize])
            .map(|(_, outcome)| *outcome),
        Some(PlayerOutcome::Placed(2))
    );
}

/// TEST: T-GME-2
/// REQ: CLK-2, GAM-12
///
/// `TimeAdvanced` before the wake-up does nothing at all.
#[test]
fn t_gme_2_time_advanced_early_changes_nothing() {
    let players = players();
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");
    let events = game
        .tick(10_000, GameInput::TimeAdvanced)
        .expect("a tick never fails here");
    assert!(events.is_empty(), "no clock has run out yet");
    assert!(!game.is_finished());
    assert_eq!(game.clocks().remaining(WHITE), 300_000);
}

/// TEST: T-GME-5
/// REQ: GME-8, RND-9
#[test]
fn t_gme_5_player_left_gives_no_result_to_the_leaver() {
    let players = players();
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");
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
}

/// TEST: T-GME-6
/// REQ: GME-9, CHS-5
#[test]
fn t_gme_6_the_hard_cap_is_a_draw() {
    let players = players();
    let mut game = ChessGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("two players");
    let outcomes = game.result().outcomes;
    assert_eq!(outcomes.len(), 2);
    for (_, outcome) in &outcomes {
        assert_eq!(*outcome, PlayerOutcome::Placed(1), "chess's cap is a draw");
    }
}
