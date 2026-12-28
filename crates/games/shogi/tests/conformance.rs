//! Shared game-conformance and deterministic replay checks (GAM-11, REP-2).

use superminigames_core::game::{GameAction, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::PlayerOutcome;
use superminigames_core::test_support::conformance::{
    self, generic_script, shape_malformed_actions,
};
use superminigames_games_shogi::create;

fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}
fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}
const SEED: u64 = 0x5eed_0000_0000_0001;

// TEST: T-GAM-1
// REQ: GAM-1, GAM-3, REP-2
#[test]
fn t_gam_1_same_seed_same_run() {
    let players = players();
    conformance::t_gam_1_same_seed_same_run(create, &players, SEED, &generic_script(&players));
}

// TEST: T-GAM-2
// REQ: GAM-5, TYP-2, GME-1, GME-2
#[test]
fn t_gam_2_metadata_is_pure() {
    conformance::t_gam_2_metadata_is_pure(create, &players(), SEED);
}

// TEST: T-GAM-3
// REQ: GAM-6, GAM-13, SHG-3, SHG-4
#[test]
fn t_gam_3_malformed_actions_are_rejected() {
    conformance::t_gam_3_malformed_actions_are_rejected(
        create,
        &players(),
        SEED,
        &shape_malformed_actions(),
    );
}

// TEST: T-GAM-4
// REQ: GAM-4, GAM-5
#[test]
fn t_gam_4_initialize_resets_and_validates() {
    conformance::t_gam_4_initialize_resets_and_validates(create, &players(), SEED, SEED + 1);
}

// TEST: T-GAM-5
// REQ: GAM-7, GAM-8, GAM-12, CLK-3
#[test]
fn t_gam_5_finished_is_final() {
    conformance::t_gam_5_finished_is_final(create, &players(), SEED);
}

// TEST: T-GME-10
// REQ: REP-2, GME-1
#[test]
fn t_gme_10_replay_reproduces_events_and_result() {
    let players = players();
    let script = vec![
        (
            100,
            GameInput::Player {
                player: players[0],
                action: GameAction(vec![0, 54, 45, 0, 0]),
                lag_credit_ms: 0,
            },
        ),
        (
            1_100,
            GameInput::Player {
                player: players[1],
                action: GameAction(vec![0, 18, 27, 0, 0]),
                lag_credit_ms: 0,
            },
        ),
        (
            2_100,
            GameInput::Player {
                player: players[0],
                action: GameAction(vec![1]),
                lag_credit_ms: 0,
            },
        ),
    ];
    let mut left = create();
    let mut right = create();
    left.initialize(SEED, &players, 600_000)
        .expect("Shogi accepts two players");
    right
        .initialize(SEED, &players, 600_000)
        .expect("Shogi accepts two players");
    for (at_ms, input) in script {
        assert_eq!(
            left.tick(at_ms, input.clone()).expect("tick succeeds"),
            right.tick(at_ms, input).expect("tick succeeds")
        );
        assert_eq!(left.result().outcomes, right.result().outcomes);
    }
    assert!(left.is_finished());
    assert!(
        left.result()
            .outcomes
            .iter()
            .all(|(_, result)| !matches!(result, PlayerOutcome::NoResult(_)))
    );
}
