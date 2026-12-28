//! The xiangqi rule layer (XQ-1 to XQ-4, GME-4, GME-6, GME-8, GAM-8, GAM-13).
//!
//! Positions come from FENs so each test states one rule in the shortest
//! position that shows it. Squares are `rank * 9 + file`, 0 to 89 (XQ-3), with
//! rank 0 Black's back rank, so square 4 is Black's general and square 84 is the
//! same file on Red's back rank.

use superminigames_core::game::{Game, GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::{DisqualificationReason, PlayerOutcome};
use superminigames_games_xiangqi::clock::Clocks;
use superminigames_games_xiangqi::codec::{
    Action, Malformed, MalformedKind, decode_action, encode_action, encode_event,
};
use superminigames_games_xiangqi::movegen::legal_moves;
use superminigames_games_xiangqi::rules::{Rejected, Termination, XiangqiState};
use superminigames_games_xiangqi::state::{BLACK, Move, Position, RED};
use superminigames_games_xiangqi::{XiangqiGame, create};

/// A deterministic participant, as the engine tests build them.
fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

fn state(fen: &str) -> XiangqiState {
    XiangqiState::from_position(Position::from_fen(fen).expect("a valid FEN"))
}

fn game_with(fen: &str) -> XiangqiGame {
    let mut game = XiangqiGame::new();
    game.initialize(0, &players(), 600_000)
        .expect("xiangqi accepts two players");
    game.set_state(state(fen));
    game
}

/// Play `from`-`to` for the side to move, so a test can build a repetition.
fn play(game: &mut XiangqiState, from: u8, to: u8) {
    let mv = Move::new(from, to);
    assert!(game.is_legal(mv), "test setup: {from}->{to} must be legal");
    game.apply_move(game.side_to_move(), mv)
        .expect("test setup: a legal move is accepted");
}

/// A position where Red's chariot to 21 mates the bare Black general
/// (`C2k5/9/R8/9/9/9/9/9/9/4K4`).
const MATE_IN_ONE: &str = "C2k5/9/R8/9/9/9/9/9/9/4K4 w - - 0 1";
/// The position one Red move before the Black general is stalemated.
const STALEMATE_IN_ONE: &str = "3k5/9/3P5/9/R8/9/9/9/9/4K4 w - - 0 1";
/// A bare Black general with no legal move and no check on it.
const STALEMATE: &str = "3k5/9/3P5/9/9/4R4/9/9/9/4K4 b - - 0 1";
/// Red's chariot can check the Black general on either palace file; Black can
/// only step between the two, so Red checks on every turn of the cycle.
const PERPETUAL_CHECK: &str = "4k4/9/9/9/9/3R5/9/9/9/5K3 w - - 0 1";
/// The same board with the no-capture counter one quiet move short of 120.
const NO_CAPTURE_DRAW: &str = "4k4/9/9/9/9/3R5/9/9/9/5K3 w - - 119 60";
/// The same board with a Black soldier the Red chariot can take.
const NO_CAPTURE_RESET: &str = "4k4/9/9/3p5/9/3R5/9/9/9/5K3 w - - 119 60";

/// TEST: T-GME-9
/// REQ: XQ-1, GME-4, GME-10
#[test]
fn t_gme_9_checkmate_ends_the_game() {
    let mut game = state(MATE_IN_ONE);
    let mate = Move::new(18, 21); // the chariot lands under the Black general
    let termination = game
        .apply_move(RED, mate)
        .expect("the mating move is legal");
    assert_eq!(
        termination,
        Some(Termination::Checkmate { winner: RED }),
        "Red's chariot mates the bare general"
    );
    assert_eq!(
        game.termination(),
        Some(Termination::Checkmate { winner: RED })
    );
    assert!(game.is_finished());
    assert!(game.legal_moves().is_empty());

    // REQ: GME-4, GME-10 — the state byte names the winner.
    assert_eq!(Termination::Checkmate { winner: RED }.state_byte(), 1);
    assert_eq!(Termination::Checkmate { winner: BLACK }.state_byte(), 2);
}

/// TEST: T-GME-9
/// REQ: XQ-1, GME-4
///
/// Unlike chess, a side with no legal move loses even when it is not in check.
#[test]
fn t_gme_9_stalemate_is_a_loss() {
    let game = state(STALEMATE);
    assert!(game.legal_moves().is_empty(), "the position is stalemate");
    assert!(!game.position().is_check(), "the general is not in check");

    // The same position, reached by a legal move.
    let mut game = state(STALEMATE_IN_ONE);
    let termination = game
        .apply_move(RED, Move::new(36, 40)) // the chariot takes the general's flight square
        .expect("the chariot move is legal");
    assert_eq!(termination, Some(Termination::Stalemate { winner: RED }));
    assert_eq!(Termination::Stalemate { winner: RED }.winner(), Some(RED));
    assert_eq!(Termination::Stalemate { winner: RED }.state_byte(), 1);
    assert!(game.is_finished());
}

/// TEST: T-GME-12
/// REQ: XQ-2, GME-12
#[test]
fn t_gme_9_perpetual_check_loses() {
    let mut game = state(PERPETUAL_CHECK);
    // Red checks on every move; Black only steps the general between two files.
    let cycle = [(48, 49), (4, 3), (49, 48), (3, 4)];
    for round in 0..2 {
        for (from, to) in cycle {
            let mv = Move::new(from, to);
            assert!(game.is_legal(mv), "setup round {round}: {from}->{to}");
            game.apply_move(game.side_to_move(), mv)
                .expect("setup: the cycle is legal");
        }
    }
    assert_eq!(
        game.termination(),
        Some(Termination::PerpetualCheck { winner: BLACK }),
        "Red gave check on all four of its moves in the cycle"
    );
    assert_eq!(
        Termination::PerpetualCheck { winner: BLACK }.state_byte(),
        2
    );
}
/// A position where both sides have a perpetual check of the other: Red's
/// chariot and cannon on the d/e files mirror Black's, so each side checks on
/// every move of the cycle (`3r5/9/4k4/3c5/3R5/9/4C4/3K5/9/9`).
const MUTUAL_PERPETUAL_CHECK: &str = "3r5/9/4k4/3c5/3R5/9/4C4/3K5/9/9 w - - 0 1";

/// TEST: T-GME-12
/// REQ: XQ-2, GME-12
///
/// When both sides check on every move of the repetition, neither is at fault,
/// so the third occurrence is a plain threefold draw (XQ-2, section 17.3).
#[test]
fn t_gme_12_mutual_perpetual_check_is_a_draw() {
    let mut game = state(MUTUAL_PERPETUAL_CHECK);
    // Red's chariot d5-e5 checks down the e-file; Black's cannon d4-e4
    // uncovers Black's chariot on the d-file. The return moves restore both
    // screens, so every one of the four plies gives check.
    let cycle = [(39, 40), (30, 31), (40, 39), (31, 30)];
    for _ in 0..2 {
        for (from, to) in cycle {
            play(&mut game, from, to);
        }
    }
    assert_eq!(
        game.termination(),
        Some(Termination::ThreefoldRepetition),
        "both sides checked on every move of the cycle, so it is a draw"
    );
    assert_eq!(Termination::ThreefoldRepetition.winner(), None);
    assert_eq!(Termination::ThreefoldRepetition.state_byte(), 3);
    assert!(game.is_finished());
}

/// TEST: T-GME-12
/// REQ: XQ-2, GME-12
#[test]
fn t_gme_9_threefold_repetition_is_a_draw() {
    let mut game = XiangqiState::new();
    // Both horses out and back, twice: the start position appears the third
    // time, with no check in between.
    for _ in 0..2 {
        play(&mut game, 82, 63); // Red's file-1 horse
        play(&mut game, 7, 26); // Black's file-7 horse
        play(&mut game, 63, 82);
        play(&mut game, 26, 7);
        if game.is_finished() {
            break;
        }
    }
    assert_eq!(
        game.termination(),
        Some(Termination::ThreefoldRepetition),
        "the start position occurred three times"
    );
    assert_eq!(Termination::ThreefoldRepetition.winner(), None);
    assert_eq!(Termination::ThreefoldRepetition.state_byte(), 3);
}

/// TEST: T-GME-9
/// REQ: XQ-2
#[test]
fn t_gme_9_sixty_rounds_without_a_capture_is_a_draw() {
    // The FEN's counter is 119, so one quiet move reaches the 120th ply.
    let mut game = state(NO_CAPTURE_DRAW);
    let termination = game
        .apply_move(RED, Move::new(48, 49))
        .expect("a quiet chariot move is legal");
    assert_eq!(termination, Some(Termination::NoCapture));
    assert_eq!(Termination::NoCapture.winner(), None);
    assert_eq!(Termination::NoCapture.state_byte(), 3);
    assert!(game.is_finished());
}

/// TEST: T-GME-9
/// REQ: XQ-2
#[test]
fn t_gme_9_a_capture_resets_the_no_capture_counter() {
    let mut game = state(NO_CAPTURE_RESET);
    let termination = game
        .apply_move(RED, Move::new(48, 30)) // the chariot takes the soldier
        .expect("the capture is legal");
    assert_eq!(termination, None, "a capture does not end the game");
    assert_eq!(game.position().no_capture_plies(), 0);
}

/// TEST: T-GME-1
/// REQ: XQ-4, GME-4
#[test]
fn t_gme_1_resignation_gives_the_opponent_the_win() {
    let mut game = XiangqiState::new();
    let termination = game.resign(BLACK).expect("resigning is always allowed");
    assert_eq!(termination, Termination::Resignation { winner: RED });
    assert_eq!(termination.state_byte(), 1);
    assert!(game.is_finished());

    let mut game = XiangqiState::new();
    let termination = game.resign(RED).expect("resigning is always allowed");
    assert_eq!(termination, Termination::Resignation { winner: BLACK });
    assert_eq!(termination.state_byte(), 2);
}

/// TEST: T-GME-1
/// REQ: GME-6, XQ-4
#[test]
fn t_gme_1_draw_by_agreement() {
    let mut game = XiangqiState::new();
    // REQ: GME-6 — accepting with no outstanding offer from the opponent.
    assert_eq!(game.accept_draw(RED), Err(Rejected::NoOfferToAccept));
    // REQ: GME-6 — declining with no outstanding offer.
    assert_eq!(game.decline_draw(BLACK), Err(Rejected::NoOfferToDecline));

    game.offer_draw(RED).expect("the first offer stands");
    // REQ: GME-6 — one outstanding offer per player.
    assert_eq!(game.offer_draw(RED), Err(Rejected::OfferPending));
    assert!(game.has_offer(RED));
    // The offerer cannot accept their own offer.
    assert_eq!(game.accept_draw(RED), Err(Rejected::NoOfferToAccept));

    let termination = game.accept_draw(BLACK).expect("there is an offer");
    assert_eq!(termination, Termination::Agreement);
    assert_eq!(termination.state_byte(), 3);
    assert!(game.is_finished());
    assert!(!game.has_offer(RED) && !game.has_offer(BLACK));
}

/// TEST: T-GME-1
/// REQ: GME-6
#[test]
fn t_gme_1_declining_clears_the_offer() {
    let mut game = XiangqiState::new();
    game.offer_draw(RED).expect("the first offer stands");
    game.decline_draw(BLACK)
        .expect("there is an offer to decline");
    assert!(!game.has_offer(RED));
    assert!(!game.is_finished(), "a decline does not end the game");
    // The opponent may now make their own offer.
    game.offer_draw(BLACK).expect("a fresh offer is allowed");
    assert!(game.has_offer(BLACK));
}

/// TEST: T-GME-1
/// REQ: GME-6
#[test]
fn t_gme_1_an_offer_lapses_when_the_opponent_moves() {
    let mut game = XiangqiState::new();
    game.offer_draw(BLACK)
        .expect("Black may offer on Red's turn");
    assert!(game.has_offer(BLACK));
    // Red moves, so Black's offer lapses.
    play(&mut game, 70, 67);
    assert!(!game.has_offer(BLACK), "the offer lapsed on Red's move");
    assert_eq!(game.accept_draw(RED), Err(Rejected::NoOfferToAccept));
}

/// TEST: T-GME-1
/// REQ: GME-6
#[test]
fn t_gme_1_my_own_offer_survives_my_move() {
    let mut game = XiangqiState::new();
    game.offer_draw(RED).expect("Red may offer");
    // A move clears only the *opponent's* offer, so Red's own stands.
    play(&mut game, 70, 67);
    assert!(game.has_offer(RED), "Red's own offer still stands");
    let termination = game.accept_draw(BLACK).expect("Red offered");
    assert_eq!(termination, Termination::Agreement);
}

/// TEST: T-GME-6
/// REQ: GME-9
#[test]
fn t_gme_6_hard_cap_is_a_draw() {
    let mut game = XiangqiState::new();
    let termination = game.apply_hard_cap();
    assert_eq!(termination, Termination::HardCap);
    assert_eq!(termination.winner(), None, "xiangqi's hard cap is a draw");
    assert_eq!(termination.state_byte(), 3);
    assert!(game.is_finished());
    // A second call returns the first termination, never a new one.
    assert_eq!(game.apply_hard_cap(), Termination::HardCap);
}

/// TEST: T-GAM-5
/// REQ: GAM-8
#[test]
fn t_gam_5_a_finished_game_refuses_every_action() {
    let mut game = XiangqiState::new();
    game.resign(BLACK).expect("resigning is always allowed");
    assert_eq!(
        game.apply_move(RED, Move::new(70, 67)),
        Err(Rejected::Finished)
    );
    assert_eq!(game.resign(RED), Err(Rejected::Finished));
    assert_eq!(game.offer_draw(RED), Err(Rejected::Finished));
    assert_eq!(game.accept_draw(RED), Err(Rejected::Finished));
    assert_eq!(game.decline_draw(RED), Err(Rejected::Finished));
}

/// TEST: T-GME-7
/// REQ: GAM-13, XQ-1
#[test]
fn t_gme_7_rejected_moves_change_nothing() {
    let mut game = XiangqiState::new();
    let before = game.position().to_fen();
    let plies = game.plies();

    // Out of turn: Black cannot move first.
    assert_eq!(
        game.apply_move(BLACK, Move::new(7, 26)),
        Err(Rejected::OutOfTurn)
    );
    // Illegal: there is no piece on rank 5, file 0.
    assert_eq!(
        game.apply_move(RED, Move::new(45, 54)),
        Err(Rejected::IllegalMove)
    );
    // Illegal: a chariot cannot jump over its own pieces.
    assert_eq!(
        game.apply_move(RED, Move::new(81, 89)),
        Err(Rejected::IllegalMove)
    );
    // Not a seat.
    assert_eq!(
        game.apply_move(7, Move::new(70, 67)),
        Err(Rejected::NotAParticipant)
    );
    assert_eq!(game.position().to_fen(), before, "the board did not change");
    assert_eq!(game.plies(), plies, "no ply was recorded");
    assert!(!game.is_finished());
}

/// TEST: T-GME-1
/// REQ: XQ-3, XQ-4, GAM-6
#[test]
fn t_gme_1_the_codec_round_trips_every_action() {
    for action in [
        Action::Move(Move::new(70, 67)),
        Action::Move(Move::new(18, 21)),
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
/// REQ: GAM-5, XQ-3, XQ-4
#[test]
fn t_gme_1_the_codec_rejects_malformed_payloads() {
    let cases: [(Vec<u8>, MalformedKind); 7] = [
        (Vec::new(), MalformedKind::Empty),
        (vec![0], MalformedKind::MoveLength),
        (vec![0, 70, 67, 0], MalformedKind::MoveLength),
        (vec![0, 90, 3], MalformedKind::Square),
        (vec![0, 70, 70], MalformedKind::Square),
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
    // Every malformed payload has a reason for the rejection event.
    for kind in [
        MalformedKind::Empty,
        MalformedKind::MoveLength,
        MalformedKind::Square,
        MalformedKind::Tag,
        MalformedKind::Shape,
    ] {
        assert!(!Malformed { kind }.reason().is_empty());
    }
}

/// TEST: T-GME-10
/// REQ: GME-10
///
/// The broadcast is the applied action, then both clocks and the state byte.
#[test]
fn t_gme_10_the_event_carries_clocks_and_state_byte() {
    let clocks = Clocks::new(600_000);
    let payload = encode_event(&[0, 70, 67], clocks, None);
    assert_eq!(&payload.0[..3], &[0, 70, 67]);
    assert_eq!(payload.0.len(), 3 + 9);
    assert_eq!(&payload.0[3..7], &300_000u32.to_le_bytes());
    assert_eq!(&payload.0[7..11], &300_000u32.to_le_bytes());
    assert_eq!(payload.0[11], 0, "the game is still running");

    let payload = encode_event(&[], clocks, Some(Termination::Agreement));
    assert_eq!(payload.0.len(), 9);
    assert_eq!(payload.0[8], 3, "a draw is state byte 3");
}

/// TEST: T-GME-1
/// REQ: GME-4, GME-10
#[test]
fn t_gme_1_result_places_the_winner_first() {
    let mut game = game_with(MATE_IN_ONE);
    let events = game
        .tick(
            1_000,
            GameInput::Player {
                player: player(1),
                action: GameAction(vec![0, 18, 21]),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick on a running game");
    let Some(GameEvent::Broadcast(payload)) = events.first() else {
        panic!("the mating move must be broadcast, got {events:?}");
    };
    assert_eq!(&payload.0[..3], &[0, 18, 21]);
    assert_eq!(*payload.0.last().expect("a state byte"), 1, "Red won");
    assert_eq!(
        game.result().outcomes,
        vec![
            (player(1), PlayerOutcome::Placed(1)),
            (player(2), PlayerOutcome::Placed(2)),
        ]
    );
}

/// TEST: T-GME-8
/// REQ: GME-3, XQ-3, RND-11
///
/// The first entry of `players` moves first, and here that is Red.
#[test]
fn t_gme_8_the_first_player_moves_first() {
    let mut game = XiangqiGame::new();
    game.initialize(0, &players(), 600_000)
        .expect("xiangqi accepts two players");
    assert_eq!(game.state().side_to_move(), RED, "Red moves first");

    // Black cannot open the game.
    let events = game
        .tick(
            100,
            GameInput::Player {
                player: player(2),
                action: GameAction(vec![0, 7, 26]),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick on a running game");
    assert!(
        matches!(events.as_slice(), [GameEvent::InputRejected { .. }]),
        "Black's opening move is rejected, got {events:?}"
    );

    // Red can.
    let events = game
        .tick(
            200,
            GameInput::Player {
                player: player(1),
                action: GameAction(vec![0, 70, 67]),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick on a running game");
    assert!(
        matches!(events.as_slice(), [GameEvent::Broadcast(_)]),
        "Red's opening move is broadcast, got {events:?}"
    );
    assert_eq!(game.state().side_to_move(), BLACK);
}

/// TEST: T-GME-5
/// REQ: GME-8
#[test]
fn t_gme_5_leaving_gives_the_opponent_the_win() {
    let mut game = game_with(MATE_IN_ONE);
    game.tick(1_000, GameInput::PlayerLeft(player(2)))
        .expect("a tick on a running game");
    assert!(game.is_finished());
    assert_eq!(
        game.result().outcomes,
        vec![
            (
                player(2),
                PlayerOutcome::NoResult(DisqualificationReason::LeftRound)
            ),
            (player(1), PlayerOutcome::Placed(1)),
        ]
    );
}

/// TEST: T-GME-6
/// REQ: GME-9
///
/// Called while the game is unfinished, `result` is this game's hard cap: a
/// draw for both players.
#[test]
fn t_gme_9_an_unfinished_result_is_a_draw() {
    let mut game = XiangqiGame::new();
    assert!(
        game.result().outcomes.is_empty(),
        "an uninitialized game has no result"
    );
    game.initialize(0, &players(), 600_000)
        .expect("xiangqi accepts two players");
    assert!(!game.is_finished());
    assert_eq!(
        game.result().outcomes,
        vec![
            (player(1), PlayerOutcome::Placed(1)),
            (player(2), PlayerOutcome::Placed(1)),
        ]
    );
}

/// TEST: T-GME-1
/// REQ: GME-1, WSP-4
#[test]
fn t_gme_1_the_factory_builds_a_two_player_placement_game() {
    let game = create();
    assert_eq!(game.id().0, "xiangqi");
    assert_eq!(game.name(), "Xiangqi");
    assert!(game.supports_players(2));
    assert!(!game.supports_players(1));
    assert!(!game.supports_players(3));
    // GME-2: two players, placement scoring, per-player clocks.
    assert_eq!(
        game.scoring_mode(),
        superminigames_core::game::ScoringMode::Placement
    );
    assert_eq!(
        game.time_model(),
        superminigames_core::game::TimeModel::PlayerClocks
    );
    assert_eq!(
        legal_moves(XiangqiState::new().position()).len(),
        44,
        "Red has 44 legal moves from the start position"
    );
}

/// TEST: T-GME-11
/// REQ: GME-12, XQ-2
///
/// Xiangqi draws only by the conditions in its own section, so a few quiet
/// plies from the start leave the game running (GME-12, XQ-2).
#[test]
fn t_gme_11_quiet_plies_are_not_a_draw() {
    let mut game = XiangqiState::new();
    play(&mut game, 82, 63); // Red's file-1 horse
    play(&mut game, 7, 26); // Black's file-7 horse
    play(&mut game, 63, 82);
    play(&mut game, 26, 7);
    assert_eq!(game.plies(), 4);
    assert_eq!(game.termination(), None, "XQ-2: quiet plies are not a draw");
    assert!(!game.is_finished());
}
