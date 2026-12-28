//! Counting tests against published perft values (GME-11, XQ-1).
//!
//! Every number here is copied from the published table in section 29.1, never
//! measured from this implementation, so the tests can fail it. The published
//! table covers the initial position only; nickname positions from section
//! 29.3 are added once their notation and counts are verified.

use superminigames_games_xiangqi::movegen::{encode_move, find_move, legal_moves, perft};
use superminigames_games_xiangqi::state::{Move, Position, START_FEN};

/// Count `depth` plies from `fen` and compare with `expected`.
fn check(fen: &str, depth: u32, expected: u64) {
    let position = Position::from_fen(fen).expect("the test FEN must parse");
    let nodes = perft(&position, depth);
    assert_eq!(nodes, expected, "perft({depth}) of {fen}");
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
fn t_gme_9_perft_start_depth_1_to_3() {
    check(START_FEN, 1, 44);
    check(START_FEN, 2, 1_920);
    check(START_FEN, 3, 79_666);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "3290240 nodes; run in release"]
fn t_gme_9_perft_start_depth_4() {
    check(START_FEN, 4, 3_290_240);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "133312995 nodes; run in release"]
fn t_gme_9_perft_start_depth_5() {
    check(START_FEN, 5, 133_312_995);
}

// TEST: T-GME-9
// REQ: XQ-3
#[test]
fn t_gme_9_start_matches_its_fen() {
    let from_fen = Position::from_fen(START_FEN).expect("the start FEN must parse");
    assert_eq!(Position::start(), from_fen);
    assert_eq!(Position::start().to_fen(), START_FEN);
}

// TEST: T-GME-9
// REQ: GME-11, XQ-2
///
/// Section 29.2: perft counts legal move paths only. A position whose
/// no-capture counter is already past the draw threshold still expands, because
/// perft never adjudicates.
#[test]
fn t_gme_9_perft_ignores_the_no_capture_counter() {
    let fresh = Position::from_fen(START_FEN).expect("the start FEN must parse");
    let stale = Position::from_fen(
        "rheakaehr/9/1c5c1/p1p1p1p1p/9/9/P1P1P1P1P/1C5C1/9/RHEAKAEHR w - - 200 60",
    )
    .expect("the start position parses with a full counter");
    assert_eq!(perft(&stale, 2), perft(&fresh, 2));
    assert_eq!(perft(&stale, 3), perft(&fresh, 3));
}

// TEST: T-GME-9
// REQ: GME-11, XQ-3
#[test]
fn t_gme_9_depth_one_is_the_legal_move_count() {
    let position = Position::start();
    assert_eq!(perft(&position, 1), legal_moves(&position).len() as u64);
    assert_eq!(perft(&position, 0), 1);
}

// TEST: T-GME-9
// REQ: XQ-3
#[test]
fn t_gme_9_move_payload_is_from_to() {
    let position = Position::start();
    // 炮二平五: the file-7 cannon joins the centre file.
    let mv = find_move(&position, 70, 67).expect("the opening cannon move is legal");
    assert_eq!(mv, Move::new(70, 67));
    assert_eq!(encode_move(mv), [0, 70, 67]);
    assert!(
        find_move(&position, 81, 89).is_none(),
        "a chariot cannot jump over its own pieces"
    );
}
