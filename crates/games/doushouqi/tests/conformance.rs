//! The shared conformance suite (GAM-11, CI-7), run against the real doushouqi
//! game rather than the `core` fake.
//!
//! Every test is named for the spec check it implements.

use superminigames_core::game::{GameAction, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::PlayerOutcome;
use superminigames_core::test_support::conformance::shape_malformed_actions;
use superminigames_core::test_support::{conformance, conformance::generic_script};
use superminigames_games_doushouqi::create;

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
/// REQ: GAM-6, GAM-13, DSQ-5, DSQ-6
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
/// determinism is repeated here with real moves in it.
#[test]
fn t_gme_10_replay_reproduces_events_and_result() {
    let players = players();
    let script = scripted_game(&players);
    let mut left = create();
    let mut right = create();
    left.initialize(SEED, &players, 600_000)
        .expect("doushouqi accepts two players");
    right
        .initialize(SEED, &players, 600_000)
        .expect("doushouqi accepts two players");

    for (at_ms, input) in &script {
        let a = left.tick(*at_ms, input.clone());
        let b = right.tick(*at_ms, input.clone());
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
    }
    assert!(left.is_finished(), "the scripted game ends in a den entry");
    assert!(
        left.result()
            .outcomes
            .iter()
            .all(|(_, outcome)| !matches!(outcome, PlayerOutcome::NoResult(_))),
        "the scripted game should end with a real result"
    );
}

/// A short game: the White leopard walks up the open `d` file while the Black
/// tiger shuffles, then steps into the Black den on `d9` (DSQ-1, DSQ-3).
fn scripted_game(players: &[PlayerId]) -> Vec<(u64, GameInput)> {
    let moves: [[u8; 3]; 13] = [
        [0, 18, 17], // P e3-d3
        [0, 62, 61], // t g9-f9
        [0, 17, 24], // P d3-d4
        [0, 61, 62], // t f9-g9
        [0, 24, 31], // P d4-d5
        [0, 62, 61], // t g9-f9
        [0, 31, 38], // P d5-d6
        [0, 61, 62], // t f9-g9
        [0, 38, 45], // P d6-d7
        [0, 62, 61], // t g9-f9
        [0, 45, 52], // P d7-d8
        [0, 61, 62], // t f9-g9
        [0, 52, 59], // P d8-d9, the Black den: White wins
    ];
    let mut script = Vec::new();
    for (index, mv) in moves.iter().enumerate() {
        script.push((
            index as u64 * 1_000 + 100,
            GameInput::Player {
                player: players[index % 2],
                action: GameAction(mv.to_vec()),
                lag_credit_ms: 0,
            },
        ));
    }
    script
}
