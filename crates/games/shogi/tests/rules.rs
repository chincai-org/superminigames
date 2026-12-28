//! Hand-verified positions and action-codec cases for Shogi (GME-11, SHG-1..SHG-4).

use superminigames_core::game::GameAction;
use superminigames_games_shogi::clock::Clocks;
use superminigames_games_shogi::codec::{
    Action, Malformed, MalformedKind, decode_action, encode_action, encode_event,
};
use superminigames_games_shogi::movegen::{find_move, legal_moves};
use superminigames_games_shogi::rules::{Rejected, ShogiState, Termination};
use superminigames_games_shogi::state::{GOTE, Move, Piece, PieceKind, Position, SENTE};

fn position_with_kings(sente: u8, gote: u8) -> Position {
    let mut position = Position::empty();
    assert!(position.set_piece(sente, Some(Piece::new(SENTE, PieceKind::King))));
    assert!(position.set_piece(gote, Some(Piece::new(GOTE, PieceKind::King))));
    position
}

fn play(state: &mut ShogiState, mv: Move) -> Option<Termination> {
    assert!(state.is_legal(mv), "test setup: {mv:?} is legal");
    state
        .apply_move(state.side_to_move(), mv)
        .expect("legal move accepted")
}

// TEST: T-GME-9
// REQ: SHG-1
#[test]
fn t_gme_9_optional_and_mandatory_promotion() {
    let mut position = position_with_kings(80, 0);
    assert!(position.set_piece(27, Some(Piece::new(SENTE, PieceKind::Pawn))));
    let moves = legal_moves(&position);
    assert!(
        moves.contains(&Move::new(27, 18)),
        "promotion-zone pawn can decline promotion"
    );
    assert!(
        moves.contains(&Move::with_promotion(27, 18, true)),
        "promotion is optional in the zone"
    );

    let mut last_rank = position_with_kings(80, 8);
    assert!(last_rank.set_piece(9, Some(Piece::new(SENTE, PieceKind::Pawn))));
    let moves = legal_moves(&last_rank);
    assert!(moves.contains(&Move::with_promotion(9, 0, true)));
    assert!(
        !moves.contains(&Move::new(9, 0)),
        "a pawn cannot remain immobile on the last rank"
    );
}

// TEST: T-GME-9
// REQ: SHG-1
#[test]
fn t_gme_9_nifu_and_dead_rank_drop_restrictions() {
    let mut position = position_with_kings(80, 0);
    assert!(position.set_piece(36, Some(Piece::new(SENTE, PieceKind::Pawn))));
    assert!(position.add_to_hand(SENTE, PieceKind::Pawn, 1));
    assert!(position.add_to_hand(SENTE, PieceKind::Knight, 1));
    assert_eq!(
        find_move(&position, Move::drop(PieceKind::Pawn, 45)),
        None,
        "nifu bans a second pawn on file 9"
    );
    assert_eq!(
        find_move(&position, Move::drop(PieceKind::Pawn, 46)),
        Some(Move::drop(PieceKind::Pawn, 46)),
        "a pawn may be dropped on the other file"
    );
    assert!(
        !legal_moves(&position).contains(&Move::drop(PieceKind::Knight, 9)),
        "a Sente knight cannot be dropped on the last two ranks"
    );
}

// TEST: T-GME-9
// REQ: SHG-1
#[test]
fn t_gme_9_pawn_drop_mate_is_uchifuzume() {
    let mut position = position_with_kings(80, 0);
    assert!(position.set_piece(10, Some(Piece::new(SENTE, PieceKind::Rook))));
    assert!(position.set_piece(19, Some(Piece::new(SENTE, PieceKind::Gold))));
    assert!(position.add_to_hand(SENTE, PieceKind::Pawn, 1));
    let pawn_drop_mate = Move::drop(PieceKind::Pawn, 9);
    assert!(!legal_moves(&position).contains(&pawn_drop_mate));
    assert!(!ShogiState::from_position(position).is_legal(pawn_drop_mate));
}

// TEST: T-GME-9
// REQ: SHG-1
#[test]
fn t_gme_9_capture_normalizes_piece_into_hand() {
    let mut position = position_with_kings(80, 0);
    assert!(position.set_piece(41, Some(Piece::new(SENTE, PieceKind::Silver))));
    assert!(position.set_piece(
        31,
        Some(Piece {
            owner: GOTE,
            kind: PieceKind::Pawn,
            promoted: true
        })
    ));
    let mut state = ShogiState::from_position(position);
    play(&mut state, Move::new(41, 31));
    assert_eq!(state.position().hand_count(SENTE, PieceKind::Pawn), 1);
    assert_eq!(
        state.position().piece_at(31),
        Some(Piece::new(SENTE, PieceKind::Silver))
    );
}

// TEST: T-GME-9
// REQ: SHG-1, SHG-2
#[test]
fn t_gme_9_no_legal_move_loses_after_the_opponent_moves() {
    let mut position = position_with_kings(80, 0);
    assert!(position.set_piece(70, Some(Piece::new(GOTE, PieceKind::Gold))));
    assert!(position.set_piece(71, Some(Piece::new(GOTE, PieceKind::Rook))));
    assert!(position.set_side_to_move(GOTE));
    let mut state = ShogiState::from_position(position);
    let termination = state
        .apply_move(GOTE, Move::new(0, 1))
        .expect("Gote's king move is legal");
    assert_eq!(termination, Some(Termination::NoLegalMove { winner: GOTE }));
    assert!(state.legal_moves().is_empty());
}

// TEST: T-GME-9
// REQ: SHG-2
#[test]
fn t_gme_9_fourfold_repetition_is_sennichite_draw() {
    let position = position_with_kings(40, 0);
    let mut state = ShogiState::from_position(position);
    for _ in 0..3 {
        play(&mut state, Move::new(40, 39));
        play(&mut state, Move::new(0, 1));
        play(&mut state, Move::new(39, 40));
        let termination = play(&mut state, Move::new(1, 0));
        if state.plies() == 12 {
            assert_eq!(termination, Some(Termination::FourfoldRepetition));
        }
    }
    assert_eq!(state.termination(), Some(Termination::FourfoldRepetition));
    assert_eq!(state.termination().and_then(Termination::winner), None);
}

// TEST: T-GME-1
// REQ: GME-6, SHG-4
#[test]
fn t_gme_1_draw_offer_decline_and_accept_flow() {
    let mut state = ShogiState::new();
    assert_eq!(state.accept_draw(SENTE), Err(Rejected::NoOfferToAccept));
    assert_eq!(state.decline_draw(GOTE), Err(Rejected::NoOfferToDecline));
    state.offer_draw(SENTE).expect("first offer succeeds");
    assert_eq!(state.offer_draw(SENTE), Err(Rejected::OfferPending));
    state.decline_draw(GOTE).expect("opponent declines offer");
    assert!(!state.has_offer(SENTE));
    state.offer_draw(SENTE).expect("a new offer succeeds");
    assert_eq!(state.accept_draw(GOTE), Ok(Termination::Agreement));
}

// TEST: T-GME-1
// REQ: GME-4, SHG-4, SHG-5
#[test]
fn t_gme_1_resignation_and_hard_cap_termination() {
    let mut state = ShogiState::new();
    assert_eq!(
        state.resign(SENTE),
        Ok(Termination::Resignation { winner: GOTE })
    );
    assert_eq!(
        state.termination().and_then(Termination::winner),
        Some(GOTE)
    );
    let mut capped = ShogiState::new();
    assert_eq!(capped.apply_hard_cap(), Termination::HardCap);
    assert_eq!(capped.termination().and_then(Termination::winner), None);
}

// TEST: T-GME-1
// REQ: SHG-3, SHG-4
#[test]
fn t_gme_1_action_codec_and_malformed_inputs() {
    let actions = [
        Action::Move(Move::new(54, 45)),
        Action::Move(Move::with_promotion(27, 18, true)),
        Action::Move(Move::drop(PieceKind::Pawn, 45)),
        Action::Resign,
        Action::OfferDraw,
        Action::AcceptDraw,
        Action::DeclineDraw,
    ];
    for action in actions {
        let bytes = encode_action(action);
        assert_eq!(decode_action(&GameAction(bytes)), Ok(action));
    }
    assert_eq!(
        encode_action(Action::Move(Move::drop(PieceKind::Pawn, 45))),
        vec![0, 0xff, 45, 0, 1]
    );
    for (payload, kind) in [
        (vec![0], MalformedKind::MoveLength),
        (vec![0, 81, 1, 0, 0], MalformedKind::Square),
        (vec![0, 1, 2, 2, 0], MalformedKind::Promotion),
        (vec![0, 0xff, 1, 0, 8], MalformedKind::Drop),
        (vec![5], MalformedKind::Tag),
    ] {
        assert_eq!(decode_action(&GameAction(payload)), Err(Malformed { kind }));
    }
}

// TEST: T-GME-10
// REQ: GME-10, SHG-3, SHG-4
#[test]
fn t_gme_10_broadcast_contains_action_little_endian_clocks_and_status() {
    let mut clocks = Clocks::new(20_000);
    // CLK-6: the first move of the round is a free grace, so charge twice.
    assert!(!clocks.charge(SENTE, 0, 0));
    assert!(!clocks.charge(SENTE, 1_000, 0));
    let event = encode_event(
        &[1],
        clocks,
        Some(Termination::Resignation { winner: SENTE }),
    );
    let superminigames_core::game::GameEvent::Broadcast(payload) = event else {
        panic!("broadcast expected");
    };
    assert_eq!(payload.0, [1, 0x28, 0x23, 0, 0, 0x10, 0x27, 0, 0, 1]);
}

// TEST: T-GME-9
// REQ: GME-11, SHG-1
#[test]
fn t_gme_9_start_position_matches_the_reference_sfen() {
    let start = "lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b - 1";
    assert_eq!(Position::from_sfen(start), Ok(Position::start()));
    assert!(
        Position::from_sfen("lnsgkgsnl/1r5b1/ppppppppp/9/9/9/PPPPPPPPP/1B5R1/LNSGKGSNL b X 1")
            .is_err()
    );
}

// TEST: T-GME-9
// REQ: SHG-2
#[test]
fn t_gme_9_perpetual_check_loses_for_the_checking_side() {
    // Both players return to the same squares every four plies; Sente checks with
    // every move, so the repetition is perpetual check and Sente loses (SHG-2).
    let mut position = position_with_kings(80, 0);
    assert!(position.set_piece(10, Some(Piece::new(SENTE, PieceKind::Rook))));
    let mut state = ShogiState::from_position(position);
    for _ in 0..3 {
        play(&mut state, Move::new(10, 9));
        play(&mut state, Move::new(0, 1));
        play(&mut state, Move::new(9, 10));
        play(&mut state, Move::new(1, 0));
    }
    assert_eq!(
        state.termination(),
        Some(Termination::PerpetualCheck { loser: SENTE })
    );
}

// TEST: T-GME-9
// REQ: SHG-1
#[test]
fn t_gme_9_promoted_rook_and_bishop_gain_only_one_step() {
    let mut dragon = position_with_kings(80, 0);
    assert!(dragon.set_piece(
        40,
        Some(Piece {
            owner: SENTE,
            kind: PieceKind::Rook,
            promoted: true,
        })
    ));
    let moves = legal_moves(&dragon);
    assert!(
        moves.contains(&Move::new(40, 30)),
        "a dragon steps one diagonal"
    );
    assert!(
        !moves.contains(&Move::new(40, 20)),
        "a dragon does not slide diagonally"
    );
    assert!(
        moves.contains(&Move::new(40, 22)),
        "a dragon still slides orthogonally"
    );

    let mut horse = position_with_kings(80, 0);
    assert!(horse.set_piece(
        40,
        Some(Piece {
            owner: SENTE,
            kind: PieceKind::Bishop,
            promoted: true,
        })
    ));
    let moves = legal_moves(&horse);
    assert!(
        moves.contains(&Move::new(40, 31)),
        "a horse steps one orthogonally"
    );
    assert!(
        !moves.contains(&Move::new(40, 22)),
        "a horse does not slide orthogonally"
    );
    assert!(
        moves.contains(&Move::new(40, 20)),
        "a horse still slides diagonally"
    );
}

// TEST: T-GME-9
// REQ: SHG-1
#[test]
fn t_gme_9_promoted_pawn_still_moves_on_the_last_rank() {
    // A promoted pawn moves like a gold general, so the dead-rank restriction
    // that applies to an unpromoted pawn no longer bans its only move.
    let mut position = position_with_kings(80, 8);
    assert!(position.set_piece(
        1,
        Some(Piece {
            owner: SENTE,
            kind: PieceKind::Pawn,
            promoted: true,
        })
    ));
    assert!(position.set_piece(0, Some(Piece::new(GOTE, PieceKind::Rook))));
    assert!(
        legal_moves(&position).contains(&Move::new(1, 0)),
        "a promoted pawn captures sideways on the last rank"
    );
}
