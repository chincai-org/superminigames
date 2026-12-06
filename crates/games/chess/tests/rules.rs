//! The chess rule layer (CHS-1 to CHS-5, GME-4, GME-6, GME-8, GAM-8, GAM-13).
//!
//! Positions come from FENs so each test states one rule in the shortest
//! position that shows it. Squares are a1 = 0 to h8 = 63 (CHS-3).

use superminigames_core::game::GameAction;
use superminigames_games_chess::codec::{
    Action, Malformed, MalformedKind, decode_action, encode_action,
};
use superminigames_games_chess::movegen::{legal_moves, legal_moves_to};
use superminigames_games_chess::rules::{ChessState, Rejected, Termination};
use superminigames_games_chess::state::{BLACK, Move, Position, Promotion, WHITE};

fn state(fen: &str) -> ChessState {
    ChessState::from_position(Position::from_fen(fen).expect("a valid FEN"))
}

/// Play `from`-`to` for the side to move, so a test can build a repetition.
fn play(game: &mut ChessState, from: u8, to: u8) {
    let mv = Move::new(from, to);
    assert!(game.is_legal(mv), "test setup: {from}->{to} must be legal");
    game.apply_move(game.side_to_move(), mv)
        .expect("test setup: a legal move is accepted");
}

/// TEST: T-GME-9
/// REQ: CHS-1
///
/// Scholar's mate: the side to move is in check with no legal move.
#[test]
fn t_gme_9_checkmate_ends_the_game() {
    let mut game = ChessState::new();
    play(&mut game, 12, 28); // e2-e4
    play(&mut game, 52, 36); // e7-e5
    play(&mut game, 3, 39); // Qd1-h5
    play(&mut game, 57, 42); // Nb8-c6
    play(&mut game, 5, 26); // Bf1-c4
    play(&mut game, 62, 45); // Ng8-f6
    let mate = Move::new(39, 53); // Qh5xf7
    let termination = game
        .apply_move(WHITE, mate)
        .expect("the mating move is legal");
    assert_eq!(
        termination,
        Some(Termination::Checkmate { winner: WHITE }),
        "Qxf7# ends the game"
    );
    assert_eq!(
        game.termination(),
        Some(Termination::Checkmate { winner: WHITE })
    );
    assert!(game.is_finished());
    assert!(game.legal_moves().is_empty());

    // REQ: GME-4, GME-10 — the state byte names the winner.
    assert_eq!(Termination::Checkmate { winner: WHITE }.state_byte(), 1);
    assert_eq!(Termination::Checkmate { winner: BLACK }.state_byte(), 2);
    assert_eq!(Termination::Stalemate.state_byte(), 3);
}

/// TEST: T-GME-9
/// REQ: CHS-1
///
/// Fool's mate (1. f3 e5 2. g4 Qh4#).
#[test]
fn t_gme_9_fools_mate_from_the_start() {
    let mut game = ChessState::new();
    play(&mut game, 13, 21); // f2-f3
    play(&mut game, 52, 36); // e7-e5
    play(&mut game, 14, 30); // g2-g4
    let termination = game
        .apply_move(BLACK, Move::new(59, 31)) // Qd8-h4
        .expect("the mating move is legal");
    assert_eq!(termination, Some(Termination::Checkmate { winner: BLACK }));
}

/// TEST: T-GME-9
/// REQ: CHS-1
#[test]
fn t_gme_9_stalemate_is_a_draw() {
    // Kc6 + Qb6 against Ka8: the king has no legal move and is not in check.
    let game = state("k7/8/1QK5/8/8/8/8/8 b - - 0 1");
    assert!(game.legal_moves().is_empty(), "the position is stalemate");

    // The same position, reached by a legal move.
    let mut game = state("k7/8/2K5/8/8/8/8/1Q6 w - - 0 1");
    let termination = game
        .apply_move(WHITE, Move::new(1, 41)) // Qb1-b6
        .expect("Qb6 is legal");
    assert_eq!(termination, Some(Termination::Stalemate));
    assert_eq!(Termination::Stalemate.winner(), None);
    assert_eq!(Termination::Stalemate.state_byte(), 3);
    assert!(game.is_finished());
}

/// TEST: T-GME-9
/// REQ: CHS-1
#[test]
fn t_gme_9_insufficient_material_is_a_draw() {
    let draw = |fen: &str| {
        Position::from_fen(fen)
            .expect("a valid FEN")
            .is_insufficient_material()
    };
    // King vs king.
    assert!(draw("8/8/4k3/8/8/4K3/8/8 w - - 0 1"));
    // King and knight vs king.
    assert!(draw("8/8/4k3/8/8/4K3/8/6N1 w - - 0 1"));
    // King and bishop vs king.
    assert!(draw("8/8/4k3/8/8/4K3/8/6B1 w - - 0 1"));
    // Bishops on opposite colours: c1 is dark, c8 is light.
    assert!(!draw("2b5/8/4k3/8/8/4K3/8/2B5 w - - 0 1"));
    // Bishops on the same colour of square: c1 and f8 are both dark.
    assert!(draw("5b2/8/4k3/8/8/4K3/8/2B5 w - - 0 1"));
    // A rook is enough to mate.
    assert!(!draw("8/8/4k3/8/8/4K3/8/6R1 w - - 0 1"));
    // CHS-1 lists three cases only, so two knights are not a draw by rule.
    assert!(!draw("8/8/4k3/8/8/4K3/8/5NN1 w - - 0 1"));
}

/// TEST: T-GME-9
/// REQ: CHS-2
#[test]
fn t_gme_9_threefold_repetition_is_a_draw() {
    let mut game = ChessState::new();
    // Knights out and back, twice: the start position appears the third time.
    for _ in 0..2 {
        play(&mut game, 1, 18); // Nb1-c3
        play(&mut game, 57, 42); // Nb8-c6
        play(&mut game, 18, 1); // Nc3-b1
        play(&mut game, 42, 57); // Nc6-b8
        if game.is_finished() {
            break;
        }
    }
    assert_eq!(
        game.termination(),
        Some(Termination::ThreefoldRepetition),
        "the start position occurred three times"
    );
}

/// TEST: T-GME-9
/// REQ: CHS-2
#[test]
fn t_gme_9_fifty_moves_is_a_draw() {
    // The halfmove clock is set to 99 in the FEN, so one quiet move reaches 100.
    let mut game = state("4k3/8/8/8/8/8/8/R3K2R w KQ - 99 80");
    let termination = game
        .apply_move(WHITE, Move::new(0, 1)) // Ra1-b1: no capture, no pawn
        .expect("a quiet rook move is legal");
    assert_eq!(termination, Some(Termination::FiftyMoves));
    assert_eq!(Termination::FiftyMoves.winner(), None);
    assert_eq!(Termination::FiftyMoves.state_byte(), 3);
}

/// TEST: T-GME-1
/// REQ: CHS-4, GME-4
#[test]
fn t_gme_1_resignation_gives_the_opponent_the_win() {
    let mut game = ChessState::new();
    let termination = game.resign(BLACK).expect("resigning is always allowed");
    assert_eq!(termination, Termination::Resignation { winner: WHITE });
    assert_eq!(termination.state_byte(), 1);
    assert!(game.is_finished());

    let mut game = ChessState::new();
    let termination = game.resign(WHITE).expect("resigning is always allowed");
    assert_eq!(termination, Termination::Resignation { winner: BLACK });
    assert_eq!(termination.state_byte(), 2);
}

/// TEST: T-GME-1
/// REQ: GME-6, CHS-4
#[test]
fn t_gme_1_draw_by_agreement() {
    let mut game = ChessState::new();
    // REQ: GME-6 — accepting with no outstanding offer from the opponent.
    assert_eq!(game.accept_draw(WHITE), Err(Rejected::NoOfferToAccept));
    // REQ: GME-6 — declining with no outstanding offer.
    assert_eq!(game.decline_draw(BLACK), Err(Rejected::NoOfferToDecline));

    game.offer_draw(WHITE).expect("the first offer stands");
    // REQ: GME-6 — one outstanding offer per player.
    assert_eq!(game.offer_draw(WHITE), Err(Rejected::OfferPending));
    assert!(game.has_offer(WHITE));
    // The offerer cannot accept their own offer.
    assert_eq!(game.accept_draw(WHITE), Err(Rejected::NoOfferToAccept));

    let termination = game.accept_draw(BLACK).expect("there is an offer");
    assert_eq!(termination, Termination::Agreement);
    assert_eq!(termination.winner(), None);
    assert_eq!(termination.state_byte(), 3);
    assert!(game.is_finished());
    assert!(!game.has_offer(WHITE) && !game.has_offer(BLACK));
}

/// TEST: T-GME-1
/// REQ: GME-6
#[test]
fn t_gme_1_declining_clears_the_offer() {
    let mut game = ChessState::new();
    game.offer_draw(WHITE).expect("the first offer stands");
    game.decline_draw(BLACK)
        .expect("there is an offer to decline");
    assert!(!game.has_offer(WHITE));
    assert!(!game.is_finished(), "a decline does not end the game");
    // The opponent may now make their own offer.
    game.offer_draw(BLACK).expect("a fresh offer is allowed");
    assert!(game.has_offer(BLACK));
}

/// TEST: T-GME-1
/// REQ: GME-6
#[test]
fn t_gme_1_an_offer_lapses_when_the_opponent_moves() {
    let mut game = ChessState::new();
    game.offer_draw(BLACK)
        .expect("Black may offer while White is to move");
    assert!(game.has_offer(BLACK));
    // White moves, so Black's offer lapses.
    play(&mut game, 12, 28); // e2-e4
    assert!(!game.has_offer(BLACK), "the offer lapsed on White's move");
    assert_eq!(game.accept_draw(WHITE), Err(Rejected::NoOfferToAccept));
}

/// TEST: T-GME-1
/// REQ: GME-6
#[test]
fn t_gme_1_my_own_offer_survives_my_move() {
    let mut game = ChessState::new();
    game.offer_draw(WHITE).expect("White may offer");
    // A move clears only the *opponent's* offer, so White's own stands.
    play(&mut game, 12, 28); // e2-e4
    assert!(game.has_offer(WHITE), "White's own offer still stands");
    let termination = game.accept_draw(BLACK).expect("White offered");
    assert_eq!(termination, Termination::Agreement);
}

/// TEST: T-GME-6
/// REQ: CHS-5, GME-9
#[test]
fn t_gme_6_hard_cap_is_a_draw() {
    let mut game = ChessState::new();
    let termination = game.apply_hard_cap();
    assert_eq!(termination, Termination::HardCap);
    assert_eq!(termination.winner(), None, "chess's hard cap is a draw");
    assert_eq!(termination.state_byte(), 3);
    assert!(game.is_finished());
    // A second call returns the first termination, never a new one.
    assert_eq!(game.apply_hard_cap(), Termination::HardCap);
}

/// TEST: T-GAM-5
/// REQ: GAM-8
#[test]
fn t_gam_5_a_finished_game_refuses_every_action() {
    let mut game = ChessState::new();
    game.resign(BLACK).expect("resigning is always allowed");
    assert_eq!(
        game.apply_move(WHITE, Move::new(12, 28)),
        Err(Rejected::Finished)
    );
    assert_eq!(game.resign(WHITE), Err(Rejected::Finished));
    assert_eq!(game.offer_draw(WHITE), Err(Rejected::Finished));
    assert_eq!(game.accept_draw(WHITE), Err(Rejected::Finished));
    assert_eq!(game.decline_draw(WHITE), Err(Rejected::Finished));
}

/// TEST: T-GME-7
/// REQ: GAM-13, CHS-1
#[test]
fn t_gme_7_rejected_moves_change_nothing() {
    let mut game = ChessState::new();
    let before = game.position().to_fen();
    let plies = game.plies();

    // Out of turn: Black cannot move first.
    assert_eq!(
        game.apply_move(BLACK, Move::new(52, 36)),
        Err(Rejected::OutOfTurn)
    );
    // Illegal: there is no piece on a4.
    assert_eq!(
        game.apply_move(WHITE, Move::new(24, 32)),
        Err(Rejected::IllegalMove)
    );
    // Not a seat.
    assert_eq!(
        game.apply_move(7, Move::new(12, 28)),
        Err(Rejected::NotAParticipant)
    );
    assert_eq!(game.position().to_fen(), before, "the board did not change");
    assert_eq!(game.plies(), plies, "no ply was recorded");
    assert!(!game.is_finished());
}

/// TEST: T-GME-9
/// REQ: CHS-3
#[test]
fn t_gme_9_a_pawn_lands_on_the_last_rank_as_four_moves() {
    let game = state("4k3/P7/8/8/8/8/8/4K3 w - - 0 1");
    let from = 48; // a7
    let to = 56; // a8
    assert_eq!(
        legal_moves_to(game.position(), to)
            .iter()
            .filter(|mv| mv.from == from)
            .map(|mv| mv.promotion)
            .collect::<Vec<_>>(),
        vec![
            Promotion::Queen,
            Promotion::Rook,
            Promotion::Bishop,
            Promotion::Knight
        ],
        "CHS-3 orders the promotions queen, rook, bishop, knight"
    );
    // CHS-3: the payload of the queen promotion is [0, 48, 56, 4].
    let queen = Move {
        from,
        to,
        promotion: Promotion::Queen,
    };
    assert_eq!(encode_action(Action::Move(queen)), vec![0, 48, 56, 4]);
}

/// TEST: T-GME-9
/// REQ: CHS-3
#[test]
fn t_gme_9_castling_is_a_king_move_of_two_squares() {
    let game = state("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1");
    let moves = legal_moves(game.position());
    assert!(
        moves.iter().any(|mv| mv.from == 4 && mv.to == 6),
        "white castles king side as e1-g1"
    );
    assert!(
        moves.iter().any(|mv| mv.from == 4 && mv.to == 2),
        "white castles queen side as e1-c1"
    );
    assert!(
        !moves.iter().any(|mv| mv.from == 4 && mv.to == 7),
        "the king never castles onto its own rook's square"
    );
}

/// TEST: T-GME-1
/// REQ: CHS-3, CHS-4, GAM-6
#[test]
fn t_gme_1_the_codec_round_trips_every_action() {
    for action in [
        Action::Move(Move::new(12, 28)),
        Action::Move(Move {
            from: 48,
            to: 56,
            promotion: Promotion::Knight,
        }),
        Action::Resign,
        Action::OfferDraw,
        Action::AcceptDraw,
        Action::DeclineDraw,
    ] {
        let bytes = GameAction(encode_action(action));
        assert_eq!(decode_action(&bytes), Ok(action));
    }
}

/// TEST: T-GME-1
/// REQ: GAM-5, CHS-3, CHS-4
#[test]
fn t_gme_1_the_codec_rejects_malformed_payloads() {
    let cases: [(Vec<u8>, MalformedKind); 8] = [
        (Vec::new(), MalformedKind::Empty),
        (vec![0], MalformedKind::MoveLength),
        (vec![0, 12, 28], MalformedKind::MoveLength),
        (vec![0, 12, 64, 0], MalformedKind::Square),
        (vec![0, 12, 12, 0], MalformedKind::Square),
        (vec![0, 12, 28, 5], MalformedKind::Promotion),
        (vec![5], MalformedKind::Tag),
        (vec![0xff; 1_024], MalformedKind::Shape),
    ];
    for (bytes, kind) in cases {
        let action = GameAction(bytes.clone());
        assert_eq!(
            decode_action(&action),
            Err(Malformed { kind }),
            "payload {bytes:?}"
        );
    }
}
