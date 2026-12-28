//! Counting tests against the published start-position perft table (GME-11).
//!
//! The expected values are copied from `spec/rules/shogi.md` §21.2, never
//! measured from this implementation, so the tests can fail it. Deeper counts
//! are `#[ignore]`d like the chess suite's; they need a release build.

use superminigames_games_shogi::movegen::perft;
use superminigames_games_shogi::state::Position;

// TEST: T-GME-9
// REQ: GME-11, SHG-1
#[test]
fn t_gme_9_perft_start_depth_4() {
    // About five seconds in a debug build; the whole published table sits here.
    assert_eq!(perft(&Position::start(), 4), 719_731);
}

// TEST: T-GME-9
// REQ: GME-11, SHG-1
#[test]
#[ignore = "19,861,490 nodes; run in release"]
fn t_gme_9_perft_start_depth_5() {
    assert_eq!(perft(&Position::start(), 5), 19_861_490);
}

// TEST: T-GME-9
// REQ: GME-11, SHG-1
#[test]
#[ignore = "547,581,517 nodes; run in release"]
fn t_gme_9_perft_start_depth_6() {
    assert_eq!(perft(&Position::start(), 6), 547_581_517);
}
