//! Counting tests against published perft values (GME-11).
//!
//! Every number here is copied from a published table, never measured from this
//! implementation, so the tests can fail it. The positions are the standard
//! Chess Programming Wiki set.

use superminigames_games_chess::movegen::perft;
use superminigames_games_chess::state::Position;

/// The start position.
const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
/// Kiwipete.
const KIWIPETE: &str = "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1";
/// A sparse endgame with an en-passant and pin edge case.
const SPARSE: &str = "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1";
/// Castling and promotion under attack.
const PROMOTIONS: &str = "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1";
/// A busy middlegame.
const MIDDLEGAME: &str = "rnbq1k1r/pp1Pbppp/2p5/8/2B5/8/PPP1NnPP/RNBQK2R w KQ - 1 8";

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
    check(START, 1, 20);
    check(START, 2, 400);
    check(START, 3, 8_902);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "197281 nodes; run in release"]
fn t_gme_9_perft_start_depth_4() {
    check(START, 4, 197_281);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "4865609 nodes; run in release"]
fn t_gme_9_perft_start_depth_5() {
    check(START, 5, 4_865_609);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
fn t_gme_9_perft_kiwipete_depth_1_to_3() {
    check(KIWIPETE, 1, 48);
    check(KIWIPETE, 2, 2_039);
    check(KIWIPETE, 3, 97_862);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "4085603 nodes; run in release"]
fn t_gme_9_perft_kiwipete_depth_4() {
    check(KIWIPETE, 4, 4_085_603);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
fn t_gme_9_perft_sparse_depth_1_to_3() {
    check(SPARSE, 1, 14);
    check(SPARSE, 2, 191);
    check(SPARSE, 3, 2_812);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "43238 nodes; run in release"]
fn t_gme_9_perft_sparse_depth_4() {
    check(SPARSE, 4, 43_238);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "674624 nodes; run in release"]
fn t_gme_9_perft_sparse_depth_5() {
    check(SPARSE, 5, 674_624);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
fn t_gme_9_perft_promotions_depth_1_to_3() {
    check(PROMOTIONS, 1, 6);
    check(PROMOTIONS, 2, 264);
    check(PROMOTIONS, 3, 9_467);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "422333 nodes; run in release"]
fn t_gme_9_perft_promotions_depth_4() {
    check(PROMOTIONS, 4, 422_333);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
fn t_gme_9_perft_middlegame_depth_1_to_3() {
    check(MIDDLEGAME, 1, 44);
    check(MIDDLEGAME, 2, 1_486);
    check(MIDDLEGAME, 3, 62_379);
}

// TEST: T-GME-9
// REQ: GME-11
#[test]
#[ignore = "2103487 nodes; run in release"]
fn t_gme_9_perft_middlegame_depth_4() {
    check(MIDDLEGAME, 4, 2_103_487);
}

// TEST: T-GME-9
// REQ: CHS-3
#[test]
fn t_gme_9_start_matches_its_fen() {
    let from_fen = Position::from_fen(START).expect("the start FEN must parse");
    assert_eq!(Position::start(), from_fen);
    assert_eq!(Position::start().to_fen(), START);
}

// TEST: T-GME-9
// REQ: CHS-3
#[test]
fn t_gme_9_move_payload_is_from_to_promotion() {
    let position =
        Position::from_fen("4k3/P7/8/8/8/8/8/4K3 w - - 0 1").expect("the promotion FEN must parse");
    let moves = superminigames_games_chess::movegen::legal_moves(&position);
    assert_eq!(moves.len(), 9, "four promotions and five king moves");
    let queen_promotion = superminigames_games_chess::movegen::find_move(
        &position,
        48,
        56,
        superminigames_games_chess::state::Promotion::Queen,
    )
    .expect("a8=queen must be legal");
    assert_eq!(
        superminigames_games_chess::movegen::encode_move(queen_promotion),
        [0, 48, 56, 4],
    );
}
