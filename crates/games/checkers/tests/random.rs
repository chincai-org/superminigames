//! Thousands of random legal games play out without a panic and always end in
//! a valid result (GAM-6, GAM-7, GAM-8, GME-9).
//!
//! `rules.rs` states one rule at a time in the shortest position that shows
//! it. This file does the opposite: the shared keyed RNG picks a uniformly
//! random legal turn every ply, so the search walks positions no test author
//! wrote down. Whatever the turns are, the state machine must not panic, the
//! turn must change hands, play must end (by a rule, or at the round's hard
//! cap) and the result must place both seats (GAM-7, PRS-11).

use superminigames_core::game::Game;
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::PlayerOutcome;
use superminigames_core::rng::{chacha_from_seed, uniform_index};
use superminigames_games_checkers::CheckersGame;
use superminigames_games_checkers::rules::CheckersState;

/// How many games to play. Each game's whole move sequence comes from its own
/// keyed stream, so the run is the same on every machine. The count is what a
/// debug build plays in a few seconds; the invariants below do not depend on
/// it.
const GAMES: u64 = 1_000;

/// Plies a game may run before the round's hard cap is taken (TMR-1). It also
/// bounds the test's cost, since a game that reaches it ends at the game's own
/// hard-cap rule below.
const MAX_PLIES: u32 = 64;

fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

/// The outcome every finished game must report: both seats, each placed, and
/// the two placements a win/loss pair or a draw (GAM-7, PRS-11).
fn assert_placements(outcomes: &[(PlayerId, PlayerOutcome)], game: u64) {
    assert_eq!(
        outcomes.len(),
        2,
        "game {game}: every player must have an outcome, got {outcomes:?}"
    );
    let seats: Vec<PlayerId> = outcomes.iter().map(|(id, _)| *id).collect();
    assert!(
        seats.contains(&player(1)) && seats.contains(&player(2)),
        "game {game}: both seats must be reported, got {outcomes:?}"
    );
    let mut places: Vec<u8> = outcomes
        .iter()
        .map(|(_, outcome)| match outcome {
            PlayerOutcome::Placed(place) => *place,
            other => panic!("game {game}: a finished game places every player, got {other:?}"),
        })
        .collect();
    places.sort_unstable();
    assert!(
        matches!(places.as_slice(), [1, 1] | [1, 2]),
        "game {game}: {outcomes:?}"
    );
}

/// REQ: GAM-6, GAM-7, GAM-8, GME-9, CHK-5
#[test]
fn random_legal_games_never_panic_and_always_end_with_a_valid_result() {
    let players = players();
    for game in 0..GAMES {
        let mut state = CheckersState::new();
        let mut rng = chacha_from_seed(game, 0);
        let mut ply = 0_u32;
        while !state.is_finished() && ply < MAX_PLIES {
            let turns = state.legal_turns();
            if turns.is_empty() {
                break;
            }
            let turn = turns[uniform_index(&mut rng, turns.len())].clone();
            let seat = state.side_to_move();
            state
                .apply_move(seat, &turn)
                .expect("a legal turn is accepted (GAM-13)");
            ply += 1;
            assert_eq!(
                state.side_to_move(),
                1 - seat,
                "game {game} ply {ply}: the turn must change hands"
            );
        }
        if !state.is_finished() {
            // TMR-1: the round deadline is a hard cap for every game, and this
            // is where checkers' own cap rule runs (CHK-5).
            state.apply_hard_cap();
            assert!(state.is_finished(), "game {game}: the hard cap must end it");
        }

        let mut finished = CheckersGame::new();
        finished
            .initialize(0, &players, 600_000)
            .expect("checkers seats exactly two players");
        finished.set_state(state);
        assert_placements(&finished.result().outcomes, game);
    }
}
