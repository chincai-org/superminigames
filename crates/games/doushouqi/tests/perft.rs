//! Counting tests for doushouqi (GME-11).
//!
//! Doushouqi has no published perft table that matches this profile. The ICGA
//! table in `spec/rules/doushouqi.md` §13.3 was produced with Dog above Wolf,
//! while this game follows the brief's Wolf-above-Dog order (§13.1, DSQ-1), so
//! only depth 1 is profile-independent. Depths 2 and 3 do agree with the
//! published 576 and 12,240, but the deeper counts differ by construction:
//! depth 4 is 260,099 here against the published 260,100, and depth 5 is
//! 5,111,620 against 5,098,477. The counts below are this profile's own, taken
//! from DSQ-1 to DSQ-3 with a second, independent model of those rules, with
//! every depth-1 move list hand-checked against the rules document: do not
//! "correct" them towards the published table. `perft` counts legal moves only,
//! so only positions far from a den entry are counted. The depths above 3 are
//! ignored by default and are meant to run in release.

use superminigames_games_doushouqi::movegen::{decode_move, encode_move, legal_moves, perft};
use superminigames_games_doushouqi::state::{Animal, BLACK, Move, Position, WHITE, make_square};

/// The square index of a coordinate like `a1` (DSQ-5).
fn at(square: &str) -> u8 {
    let bytes = square.as_bytes();
    make_square(bytes[0].wrapping_sub(b'a'), bytes[1].wrapping_sub(b'1'))
}

/// A hand-built board from `(side, animal, square)` pieces.
fn board(side: u8, pieces: &[(u8, Animal, &str)]) -> Position {
    let mut position = Position::empty(side);
    for (piece_side, animal, square) in pieces {
        position.place(*piece_side, *animal, at(square));
    }
    position
}

/// The `from`-`to` pairs of the legal moves of `position`, sorted.
fn moves_of(position: &Position) -> Vec<(u8, u8)> {
    let mut moves: Vec<(u8, u8)> = legal_moves(position)
        .iter()
        .map(|mv| (mv.from, mv.to))
        .collect();
    moves.sort();
    moves
}

/// Count `depth` plies from the start position and compare with `expected`.
fn check(depth: u32, expected: u64) {
    let nodes = perft(&Position::start(), depth);
    assert_eq!(nodes, expected, "perft({depth}) of the start position");
}

/// TEST: T-GME-9
/// REQ: GME-11, DSQ-1, DSQ-5
#[test]
fn t_gme_9_perft_start_depth_1_to_3() {
    check(1, 24);
    check(2, 576);
    check(3, 12_240);
}

/// TEST: T-GME-9
/// REQ: GME-11, DSQ-1, DSQ-2
///
/// Every start position move is one orthogonal step (DSQ-1), so the count is
/// the free neighbour count of each of the eight pieces: 2 + 2 + 4 + 4 + 4 * 3.
#[test]
fn t_gme_9_the_start_position_has_twenty_four_moves() {
    let start = Position::start();
    let moves = legal_moves(&start);
    assert_eq!(moves.len(), 24);

    let expected = [
        ("a1", 2), // the Tiger is in a corner
        ("g1", 2), // the Lion is in a corner
        ("b2", 4), // the Cat is in the open
        ("f2", 4), // the Dog is in the open
        ("a3", 3), // the Elephant is on the a file
        ("c3", 3), // the Wolf may not step into the water on c4 (DSQ-2)
        ("e3", 3), // the Leopard may not step into the water on e4 (DSQ-2)
        ("g3", 3), // the Rat's fourth neighbour e3 holds the Leopard
    ];
    for (square, count) in expected {
        assert_eq!(
            moves.iter().filter(|mv| mv.from == at(square)).count(),
            count,
            "the moves from {square}"
        );
    }
    assert!(
        moves.iter().all(|mv| start.piece_at(mv.from).is_some()),
        "every move starts on a piece"
    );
}

/// TEST: T-GME-9
/// REQ: GME-11
#[test]
#[ignore = "260099 nodes; run in release"]
fn t_gme_9_perft_start_depth_4() {
    check(4, 260_099);
}

/// TEST: T-GME-9
/// REQ: GME-11
#[test]
#[ignore = "5111620 nodes; run in release"]
fn t_gme_9_perft_start_depth_5() {
    check(5, 5_111_620);
}

/// A Lion and a Tiger on each side of the river, all four able to leap.
///
/// The depth-1 list is the leap rule itself: the Lion on `a4` reaches `d4` over
/// `b4` and `c4`, and the Tiger on `g4` reaches `d4` over `f4` and `e4`
/// (DSQ-2).
/// TEST: T-GME-9
/// REQ: GME-11, DSQ-2
#[test]
fn t_gme_9_perft_of_the_river_position() {
    const RIVER: [(u8, Animal, &str); 4] = [
        (WHITE, Animal::Lion, "a4"),
        (WHITE, Animal::Tiger, "g4"),
        (BLACK, Animal::Lion, "a6"),
        (BLACK, Animal::Tiger, "g6"),
    ];
    let white_to_move = board(WHITE, &RIVER);
    let black_to_move = board(BLACK, &RIVER);

    assert_eq!(
        moves_of(&white_to_move),
        [
            (at("a4"), at("a3")),
            (at("a4"), at("d4")),
            (at("a4"), at("a5")),
            (at("g4"), at("g3")),
            (at("g4"), at("d4")),
            (at("g4"), at("g5")),
        ],
        "both leapers keep their steps and gain the far bank"
    );
    assert_eq!(
        moves_of(&black_to_move),
        [
            (at("a6"), at("a5")),
            (at("a6"), at("d6")),
            (at("a6"), at("a7")),
            (at("g6"), at("g5")),
            (at("g6"), at("d6")),
            (at("g6"), at("g7")),
        ]
    );

    assert_eq!(perft(&white_to_move, 1), 6);
    assert_eq!(perft(&white_to_move, 2), 36);
    assert_eq!(perft(&white_to_move, 3), 198);
}

/// A Rat of either side in the water blocks the leap (DSQ-2), and a Rat in the
/// water itself swims.
/// TEST: T-GME-9
/// REQ: GME-11, DSQ-2
#[test]
fn t_gme_9_perft_of_a_blocked_river() {
    let blocked = board(
        WHITE,
        &[
            (WHITE, Animal::Lion, "a4"),
            (BLACK, Animal::Rat, "c4"),
            (BLACK, Animal::Lion, "a6"),
            (BLACK, Animal::Tiger, "g4"),
            (WHITE, Animal::Rat, "f6"),
        ],
    );

    // The White Lion keeps its two steps but loses the leap, and the White Rat
    // in the water keeps its four steps: two into the river, two onto land.
    assert_eq!(
        moves_of(&blocked),
        [
            (at("a4"), at("a3")),
            (at("a4"), at("a5")),
            (at("f6"), at("f5")),
            (at("f6"), at("e6")),
            (at("f6"), at("g6")),
            (at("f6"), at("f7")),
        ]
    );

    assert_eq!(perft(&blocked, 1), 6);
    assert_eq!(perft(&blocked, 2), 60);
}

/// TEST: T-GME-9
/// REQ: DSQ-5
#[test]
fn t_gme_9_the_move_payload_is_a_tag_then_from_then_to() {
    let mv = Move::new(at("g3"), at("g4"));
    assert_eq!(encode_move(mv), [0, 20, 27], "DSQ-5: [0, from, to]");
    assert_eq!(decode_move(&[0, 20, 27]), Some(mv));
    // A tag other than the move tag is not a move.
    assert_eq!(decode_move(&[1, 20, 27]), None, "tag 1 is a resignation");
    // The shape must be exactly three bytes of in-range squares.
    assert_eq!(decode_move(&[0, 20]), None);
    assert_eq!(decode_move(&[0, 20, 27, 0]), None);
    assert_eq!(decode_move(&[0, 20, 63]), None);
}
