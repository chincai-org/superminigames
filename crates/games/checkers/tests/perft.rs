//! Counting tests against published perft values (GME-11, CHK-1).
//!
//! Every number here is copied from the published table in
//! `spec/rules/checkers.md` §10, never measured from this implementation, so the
//! tests can fail it. The published generator does not merge duplicate capture
//! routes, and neither does this one (§10.1).

use superminigames_games_checkers::movegen::{legal_turns, perft};
use superminigames_games_checkers::state::{
    Piece, Position, RED, WHITE, column_of, row_of, square_at,
};

/// Count `depth` plies from the start position and compare with `expected`.
fn check(depth: u32, expected: u64) {
    let nodes = perft(&Position::start(), depth);
    assert_eq!(nodes, expected, "perft({depth}) of the start position");
}

// TEST: T-GME-9
// REQ: GME-11, CHK-1
#[test]
fn t_gme_9_perft_start_depth_0_to_3() {
    check(0, 1);
    check(1, 7);
    check(2, 49);
    check(3, 302);
}

// TEST: T-GME-9
// REQ: GME-11, CHK-1
#[test]
fn t_gme_9_perft_start_depth_4_to_5() {
    check(4, 1_469);
    check(5, 7_361);
}

// TEST: T-GME-9
// REQ: GME-11, CHK-1
#[test]
#[ignore = "179740 nodes; run in release"]
fn t_gme_9_perft_start_depth_6_and_7() {
    check(6, 36_768);
    check(7, 179_740);
}

// TEST: T-GME-9
// REQ: GME-11, CHK-1
#[test]
#[ignore = "845931 nodes; run in release"]
fn t_gme_9_perft_start_depth_8() {
    check(8, 845_931);
}

// TEST: T-GME-9
// REQ: GME-11, CHK-1
#[test]
#[ignore = "3963680 nodes; run in release"]
fn t_gme_9_perft_start_depth_9() {
    check(9, 3_963_680);
}

// TEST: T-GME-9
// REQ: CHK-3
///
/// CHK-3 numbers the dark squares row by row from the first mover's back row and
/// within a row from the first mover's right to left, so square 0 is Red's
/// double corner and square 31 White's.
#[test]
fn t_gme_9_square_numbering_is_chk_3() {
    assert_eq!(
        (row_of(0), column_of(0)),
        (0, 0),
        "square 0 is a double corner"
    );
    assert_eq!(
        (row_of(31), column_of(31)),
        (7, 7),
        "square 31 is the other"
    );
    // Literal row/column pairs from the WCDF table in §2.3. Internal indices
    // 13 and 28 are WCDF squares 14 and 29, respectively.
    assert_eq!((row_of(13), column_of(13)), (3, 3));
    assert_eq!((row_of(28), column_of(28)), (7, 1));
    assert_eq!((row_of(4), column_of(4)), (1, 1));
    assert_eq!((row_of(7), column_of(7)), (1, 7));
    for square in 0..32u8 {
        assert_eq!(
            (row_of(square) + column_of(square)) % 2,
            0,
            "square {square} is playable (dark)"
        );
        assert_eq!(
            square_at(
                i8::try_from(row_of(square)).unwrap_or(-1),
                i8::try_from(column_of(square)).unwrap_or(-1)
            ),
            Some(square),
            "square {square} round-trips through its row and column"
        );
    }
    // Light squares are not playable, so they have no index.
    assert_eq!(square_at(0, 1), None);
    assert_eq!(square_at(7, 6), None);
    assert_eq!(square_at(8, 0), None);
}

// TEST: T-GME-9
// REQ: CHK-1, CHK-3
#[test]
fn t_gme_9_start_position_is_red_then_white() {
    let position = Position::start();
    assert_eq!(position.side_to_move(), RED, "Red moves first (CHK-3)");
    assert_eq!(position.count(RED), 12);
    assert_eq!(position.count(WHITE), 12);
    assert_eq!(position.kings(RED), 0, "every piece starts as a man");
    assert_eq!(position.kings(WHITE), 0);
    for square in 0..12u8 {
        assert_eq!(position.piece_at(square), Some((RED, Piece::Man)));
    }
    for square in 12..20u8 {
        assert_eq!(position.piece_at(square), None, "the middle rows are empty");
    }
    for square in 20..32u8 {
        assert_eq!(position.piece_at(square), Some((WHITE, Piece::Man)));
    }
    assert_eq!(legal_turns(&position).len(), 7, "the published move count");
}
