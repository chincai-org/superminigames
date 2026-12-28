//! The shared conformance suite (GAM-11, CI-7), run against the real checkers
//! game rather than the `core` fake.
//!
//! Every test is named for the spec check it implements.

use superminigames_core::game::Game;
use superminigames_core::game::{GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::test_support::conformance::shape_malformed_actions;
use superminigames_core::test_support::{conformance, conformance::generic_script};
use superminigames_games_checkers::create;
use superminigames_games_checkers::state::{RED, WHITE};

/// A deterministic participant, as the engine tests build them.
fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

const SEED: u64 = 0x5eed_0000_0000_0001;

/// TEST: T-GAM-1
/// REQ: GAM-1, GAM-3, REP-2
#[test]
fn t_gam_1_same_seed_same_run() {
    let players = players();
    conformance::t_gam_1_same_seed_same_run(create, &players, SEED, &generic_script(&players));
}

/// TEST: T-GAM-2
/// REQ: GAM-5, TYP-2, GME-1, GME-2
#[test]
fn t_gam_2_metadata_is_pure() {
    conformance::t_gam_2_metadata_is_pure(create, &players(), SEED);
}

/// TEST: T-GAM-3
/// REQ: GAM-6, GAM-13, CHK-3, CHK-4
#[test]
fn t_gam_3_malformed_actions_are_rejected() {
    conformance::t_gam_3_malformed_actions_are_rejected(
        create,
        &players(),
        SEED,
        &shape_malformed_actions(),
    );
}

/// TEST: T-GAM-4
/// REQ: GAM-4, GAM-5
#[test]
fn t_gam_4_initialize_resets_and_validates() {
    conformance::t_gam_4_initialize_resets_and_validates(create, &players(), SEED, SEED + 1);
}

/// TEST: T-GAM-5
/// REQ: GAM-7, GAM-8, GAM-12, CLK-3
#[test]
fn t_gam_5_finished_is_final() {
    conformance::t_gam_5_finished_is_final(create, &players(), SEED);
}

/// TEST: T-GME-10
/// REQ: REP-2, GME-1
///
/// The suite's own script is only `TimeAdvanced` and `PlayerLeft`, so replay
/// determinism is repeated here with real turns in it, captures included.
#[test]
fn t_gme_10_replay_reproduces_events_and_result() {
    let players = players();
    let script = scripted_game(&players);
    let mut left = superminigames_games_checkers::CheckersGame::new();
    let mut right = superminigames_games_checkers::CheckersGame::new();
    left.initialize(SEED, &players, 600_000)
        .expect("checkers accepts two players");
    right
        .initialize(SEED, &players, 600_000)
        .expect("checkers accepts two players");

    let mut all_events = Vec::new();
    for (index, (at_ms, input)) in script.iter().enumerate() {
        let capture_opponent = match index {
            4 => Some(WHITE),
            5 => Some(RED),
            6 => Some(WHITE),
            _ => None,
        };
        let before_capture =
            capture_opponent.map(|opponent| left.state().position().count(opponent));
        let a = left
            .tick(*at_ms, input.clone())
            .expect("a scripted tick never fails");
        let b = right
            .tick(*at_ms, input.clone())
            .expect("a replayed scripted tick never fails");
        assert_eq!(
            format!("{a:?}"),
            format!("{b:?}"),
            "events differ at {at_ms}ms"
        );
        assert_eq!(
            left.result().outcomes,
            right.result().outcomes,
            "results differ at {at_ms}ms"
        );

        if let Some(opponent) = capture_opponent {
            let after = left.state().position().count(opponent);
            assert_eq!(
                before_capture,
                Some(after + 1),
                "ply {index} captures one opponent piece"
            );
            assert_eq!(after, right.state().position().count(opponent));
        }
        all_events.extend(a);
    }
    assert!(
        all_events
            .iter()
            .all(|event| !matches!(event, GameEvent::InputRejected { .. })),
        "the scripted replay contains no rejected turns"
    );
    assert_eq!(left.state().plies(), script.len() as u32);
    assert_eq!(left.state().position().count(RED), 11);
    assert_eq!(left.state().position().count(WHITE), 10);
}

/// A short opening with two captures in it: `[0, n, sq_1, .., sq_n]` per turn
/// (CHK-3).
fn scripted_game(players: &[PlayerId]) -> Vec<(u64, GameInput)> {
    let turns: [[u8; 4]; 7] = [
        [0, 2, 8, 12],  // 8-12
        [0, 2, 20, 17], // 20-17
        [0, 2, 4, 8],   // 4-8
        [0, 2, 17, 13], // 17-13
        [0, 2, 9, 18],  // 9x18, over 13
        [0, 2, 21, 14], // 21x14, over 18
        [0, 2, 10, 19], // 10x19
    ];
    let mut script = Vec::new();
    for (index, turn) in turns.iter().enumerate() {
        script.push((
            index as u64 * 1_000 + 100,
            GameInput::Player {
                player: players[index % 2],
                action: GameAction(turn.to_vec()),
                lag_credit_ms: 0,
            },
        ));
    }
    script
}
