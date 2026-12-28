//! Thousands of random legal games play out without a panic and always end in
//! a valid result (GAM-6, GAM-7, GAM-8, GME-9).
//!
//! `rules.rs` states one rule at a time in the shortest position that shows
//! it. This file does the opposite: the shared keyed RNG picks a uniformly
//! random legal move every ply, so the search walks positions no test author
//! wrote down. Whatever the moves are, the state machine must not panic, the
//! turn must change hands, and the result must place both seats (GAM-7,
//! PRS-11).
//!
//! Doushouqi has no repetition or move-count draw (DSQ-4), so a game that
//! neither enters a den nor eliminates a side runs to the round's deadline.
//! That deadline is the hard cap, and DSQ-7 decides it from the remaining rank
//! totals, which is what the unfinished branch below checks.

use superminigames_core::game::Game;
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::PlayerOutcome;
use superminigames_core::rng::{chacha_from_seed, uniform_index};
use superminigames_games_doushouqi::DoushouqiGame;
use superminigames_games_doushouqi::rules::DoushouqiState;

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

/// Seat `seat` is `players[seat]`, and these tests seat `player(1)` first.
fn seat_player(seat: u8) -> PlayerId {
    player(u64::from(seat) + 1)
}

/// REQ: GAM-6, GAM-7, GAM-8, GME-9, DSQ-7
#[test]
fn random_legal_games_never_panic_and_always_end_with_a_valid_result() {
    let players = players();
    for game in 0..GAMES {
        let mut state = DoushouqiState::new();
        let mut rng = chacha_from_seed(game, 0);
        let mut ply = 0_u32;
        while !state.is_finished() && ply < MAX_PLIES {
            let moves = state.legal_moves();
            if moves.is_empty() {
                break;
            }
            let mv = moves[uniform_index(&mut rng, moves.len())];
            let seat = state.side_to_move();
            state
                .apply_move(seat, mv)
                .expect("a legal move is accepted (GAM-13)");
            ply += 1;
            assert_eq!(
                state.side_to_move(),
                1 - seat,
                "game {game} ply {ply}: the turn must change hands"
            );
        }

        // DSQ-7 is read off the state that is about to be asked for a result,
        // so the comparison below cannot pass by using a different position.
        let cap = state.hard_cap_outcome();
        let ended = state.is_finished();
        let mut finished = DoushouqiGame::new();
        finished
            .initialize(0, &players, 600_000)
            .expect("doushouqi seats exactly two players");
        finished.set_state(state);
        let outcomes = finished.result().outcomes;
        if ended {
            assert_placements(&outcomes, game);
        } else {
            assert_eq!(
                outcomes.len(),
                2,
                "game {game}: every player must have an outcome, got {outcomes:?}"
            );
            match cap {
                Some(winner) => assert_eq!(
                    outcomes,
                    vec![
                        (seat_player(winner), PlayerOutcome::Placed(1)),
                        (seat_player(1 - winner), PlayerOutcome::Placed(2)),
                    ],
                    "game {game}: the higher remaining rank total wins (DSQ-7)"
                ),
                None => assert_placements(&outcomes, game),
            }
        }
    }
}
