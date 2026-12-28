//! The doushouqi rule layer (DSQ-1 to DSQ-7, GME-4, GME-6, GME-8, GME-9,
//! GAM-8, GAM-13).
//!
//! Every rule is shown in the shortest hand-verified position that shows it.
//! Squares are a1 = 0 to g9 = 62 (DSQ-5), so a test names coordinates and the
//! helpers turn them into indexes.

use superminigames_core::game::{Game, GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::PlayerOutcome;
use superminigames_games_doushouqi::DoushouqiGame;
use superminigames_games_doushouqi::clock::FIRST_MOVER;
use superminigames_games_doushouqi::codec::encode_action;
use superminigames_games_doushouqi::codec::{
    ACTION_RESIGN, Action, Malformed, MalformedKind, decode_action,
};
use superminigames_games_doushouqi::movegen::{is_legal, legal_moves_from};
use superminigames_games_doushouqi::rules::{DoushouqiState, Rejected, Termination};
use superminigames_games_doushouqi::state::{
    Animal, BLACK, Move, Piece, Position, RANKS, SQUARES, WHITE, den, file_of, is_trap_of,
    is_water, make_square, rank_of,
};

fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn players() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

/// The square index of a coordinate like `a1` or `g9` (DSQ-5).
fn at(square: &str) -> u8 {
    let bytes = square.as_bytes();
    let file = bytes[0].wrapping_sub(b'a');
    let rank = bytes[1].wrapping_sub(b'1');
    make_square(file, rank)
}

/// The coordinate of a square, the inverse of [`at`].
fn name_of(square: u8) -> String {
    let file = char::from(b'a' + file_of(square));
    let rank = char::from(b'1' + rank_of(square));
    format!("{file}{rank}")
}

/// A hand-built board: the side to move, then each piece as
/// `(side, animal, square)`.
fn board(side: u8, pieces: &[(u8, Animal, &str)]) -> Position {
    let mut position = Position::empty(side);
    for (piece_side, animal, square) in pieces {
        position.place(*piece_side, *animal, at(square));
    }
    position
}

fn game(side: u8, pieces: &[(u8, Animal, &str)]) -> DoushouqiState {
    DoushouqiState::from_position(board(side, pieces))
}

/// The destinations of the piece on `from`, as sorted coordinates.
fn targets(position: &Position, from: &str) -> Vec<String> {
    let mut names: Vec<String> = legal_moves_from(position, at(from))
        .iter()
        .map(|mv| name_of(mv.to))
        .collect();
    names.sort();
    names
}

fn can(position: &Position, from: &str, to: &str) -> bool {
    is_legal(position, Move::new(at(from), at(to)))
}

/// Play `from`-`to` for the side to move, so a test can build a repetition.
fn play(game: &mut DoushouqiState, from: &str, to: &str) {
    let mv = Move::new(at(from), at(to));
    assert!(game.is_legal(mv), "test setup: {from}-{to} must be legal");
    game.apply_move(game.side_to_move(), mv)
        .expect("test setup: a legal move is accepted");
}

fn outcome_of(outcomes: &[(PlayerId, PlayerOutcome)], player: PlayerId) -> Option<PlayerOutcome> {
    outcomes
        .iter()
        .find(|(id, _)| *id == player)
        .map(|(_, outcome)| *outcome)
}

/// A move action: `[0, from, to]` (DSQ-5).
fn move_action(from: u8, to: u8) -> GameAction {
    GameAction(vec![0, from, to])
}

fn move_input(player: PlayerId, from: u8, to: u8, lag_credit_ms: u32) -> GameInput {
    GameInput::Player {
        player,
        action: move_action(from, to),
        lag_credit_ms,
    }
}

/// TEST: T-GME-9
/// REQ: DSQ-1, DSQ-3, DSQ-5
///
/// The board, the terrain and the start position are the ones the rules
/// document prints (DSQ sections 2.2 and 2.3).
#[test]
fn t_gme_9_the_board_terrain_and_start_position() {
    // DSQ-5: row-major from a1, 7 files and 9 ranks, White's home rank first.
    assert_eq!((RANKS, SQUARES), (9, 63));
    assert_eq!(at("a1"), 0);
    assert_eq!(at("g1"), 6);
    assert_eq!(at("a9"), 56);
    assert_eq!(at("g9"), 62);
    for square in 0..SQUARES as u8 {
        assert_eq!(make_square(file_of(square), rank_of(square)), square);
    }

    // DSQ-3: dens and traps.
    assert_eq!(den(WHITE), at("d1"));
    assert_eq!(den(BLACK), at("d9"));
    for square in ["c1", "d2", "e1"] {
        assert!(is_trap_of(WHITE, at(square)), "{square} is White's trap");
        assert!(!is_trap_of(BLACK, at(square)));
    }
    for square in ["c9", "d8", "e9"] {
        assert!(is_trap_of(BLACK, at(square)), "{square} is Black's trap");
        assert!(!is_trap_of(WHITE, at(square)));
    }

    // DSQ-2: the two rivers b4-c6 and e4-f6, and nothing else.
    let water: Vec<String> = (0..SQUARES as u8)
        .filter(|square| is_water(*square))
        .map(name_of)
        .collect();
    assert_eq!(
        water,
        [
            "b4", "c4", "e4", "f4", "b5", "c5", "e5", "f5", "b6", "c6", "e6", "f6"
        ]
    );
    for square in ["d1", "c1", "d2", "e1", "c9", "d8", "e9", "d4", "d5", "d6"] {
        assert!(!is_water(at(square)), "{square} is land");
    }

    // DSQ section 2.3: the sixteen pieces and their squares.
    let start = Position::start();
    let expected = [
        (WHITE, Animal::Tiger, "a1"),
        (WHITE, Animal::Lion, "g1"),
        (WHITE, Animal::Cat, "b2"),
        (WHITE, Animal::Dog, "f2"),
        (WHITE, Animal::Elephant, "a3"),
        (WHITE, Animal::Wolf, "c3"),
        (WHITE, Animal::Leopard, "e3"),
        (WHITE, Animal::Rat, "g3"),
        (BLACK, Animal::Lion, "a9"),
        (BLACK, Animal::Tiger, "g9"),
        (BLACK, Animal::Dog, "b8"),
        (BLACK, Animal::Cat, "f8"),
        (BLACK, Animal::Rat, "a7"),
        (BLACK, Animal::Leopard, "c7"),
        (BLACK, Animal::Wolf, "e7"),
        (BLACK, Animal::Elephant, "g7"),
    ];
    for (side, animal, square) in expected {
        assert_eq!(
            start.piece_at(at(square)),
            Some(Piece::new(side, animal)),
            "{square}"
        );
    }
    let occupied = (0..SQUARES as u8)
        .filter(|square| start.piece_at(*square).is_some())
        .count();
    assert_eq!(occupied, expected.len(), "no other square is occupied");
    assert_eq!(start.side_to_move(), WHITE, "DSQ-5: White moves first");
    assert_eq!(start.rank_sum(WHITE), 36, "DSQ-7: the start is 36 to 36");
    assert_eq!(start.rank_sum(BLACK), 36);
}

/// TEST: T-GME-9
/// REQ: DSQ-1, DSQ-3
///
/// A piece moves one square orthogonally (DSQ-1) and never into its own den
/// (DSQ-3).
#[test]
fn t_gme_9_a_piece_steps_one_square_orthogonally() {
    let open = board(WHITE, &[(WHITE, Animal::Wolf, "d7")]);
    assert_eq!(targets(&open, "d7"), ["c7", "d6", "d8", "e7"]);
    assert!(!can(&open, "d7", "c6"), "no diagonal move");
    assert!(!can(&open, "d7", "d7"), "a move must move");
    assert!(!can(&open, "d7", "b7"), "no move of two squares");

    // The board edge bounds it.
    let corner = board(WHITE, &[(WHITE, Animal::Wolf, "a1")]);
    assert_eq!(targets(&corner, "a1"), ["a2", "b1"]);

    // DSQ-3: White's own den d1 is not a destination, even from d2.
    let before_den = board(WHITE, &[(WHITE, Animal::Wolf, "d2")]);
    assert_eq!(targets(&before_den, "d2"), ["c2", "d3", "e2"]);
    assert!(
        !can(&before_den, "d2", "d1"),
        "a piece may not enter its own den"
    );
}

/// TEST: T-GME-9
/// REQ: DSQ-1, DSQ-3
///
/// A capture needs an equal or higher rank; the Rat and the Elephant are the
/// two exceptions (DSQ-1), and a trap weakens a piece to rank 0 (DSQ-3).
#[test]
fn t_gme_9_a_capture_needs_an_equal_or_higher_rank() {
    let equal = board(
        WHITE,
        &[(WHITE, Animal::Dog, "d7"), (BLACK, Animal::Dog, "e7")],
    );
    assert!(can(&equal, "d7", "e7"), "DSQ-1: an equal rank may capture");

    let higher = board(
        WHITE,
        &[(WHITE, Animal::Lion, "d7"), (BLACK, Animal::Dog, "e7")],
    );
    assert!(can(&higher, "d7", "e7"), "DSQ-1: a higher rank may capture");

    let lower = board(
        WHITE,
        &[(WHITE, Animal::Dog, "d7"), (BLACK, Animal::Lion, "e7")],
    );
    assert!(
        !can(&lower, "d7", "e7"),
        "DSQ-1: a lower rank may not capture"
    );

    let friendly = board(
        WHITE,
        &[(WHITE, Animal::Dog, "d7"), (WHITE, Animal::Lion, "e7")],
    );
    assert!(!can(&friendly, "d7", "e7"), "DSQ-1: no friendly capture");
    assert_eq!(
        targets(&friendly, "d7"),
        ["c7", "d6", "d8"],
        "and the occupied square is not a destination"
    );

    // DSQ-1: the Rat takes the Elephant, and not the other way round.
    let rat_attacks = board(
        WHITE,
        &[(WHITE, Animal::Rat, "d7"), (BLACK, Animal::Elephant, "e7")],
    );
    assert!(can(&rat_attacks, "d7", "e7"));
    let elephant_attacks = board(
        WHITE,
        &[(WHITE, Animal::Elephant, "d7"), (BLACK, Animal::Rat, "e7")],
    );
    assert!(!can(&elephant_attacks, "d7", "e7"));
    // The exception is only for the Elephant: a Rat still loses to a Lion.
    let rat_attacks_lion = board(
        WHITE,
        &[(WHITE, Animal::Rat, "d7"), (BLACK, Animal::Lion, "e7")],
    );
    assert!(!can(&rat_attacks_lion, "d7", "e7"));

    // DSQ-3: a Rat weakened to rank 0 in an enemy trap loses the exception.
    let weakened = board(
        WHITE,
        &[(WHITE, Animal::Rat, "d8"), (BLACK, Animal::Elephant, "e8")],
    );
    assert!(
        !can(&weakened, "d8", "e8"),
        "a trapped Rat may not take the Elephant"
    );
    // DSQ-3: any piece may capture a rank-0 piece, even an Elephant a Rat.
    let weakened_rat = board(
        WHITE,
        &[(WHITE, Animal::Elephant, "c2"), (BLACK, Animal::Rat, "d2")],
    );
    assert!(
        can(&weakened_rat, "c2", "d2"),
        "the Rat in White's trap d2 has rank 0"
    );
    let healthy_rat = board(
        WHITE,
        &[(WHITE, Animal::Elephant, "c2"), (BLACK, Animal::Rat, "b2")],
    );
    assert!(
        !can(&healthy_rat, "c2", "b2"),
        "b2 is no trap, so the Elephant still may not take a Rat"
    );
}

/// TEST: T-GME-9
/// REQ: DSQ-3
///
/// A trap only weakens the piece standing in an *enemy* trap (DSQ-3).
#[test]
fn t_gme_9_a_trap_weakens_only_the_opponent() {
    // White's Cat in Black's trap d8 has rank 0, so it cannot take the Dog.
    let trapped = board(
        WHITE,
        &[(WHITE, Animal::Cat, "d8"), (BLACK, Animal::Dog, "e8")],
    );
    assert!(!can(&trapped, "d8", "e8"), "the Cat has rank 0 in d8");
    // Black may take the weakened Cat with anything, even a Rat.
    let take_it = board(
        BLACK,
        &[(WHITE, Animal::Cat, "d8"), (BLACK, Animal::Rat, "e8")],
    );
    assert!(
        can(&take_it, "e8", "d8"),
        "rank 0 is capturable by any enemy"
    );

    // A piece in its *own* trap keeps its rank.
    let own = board(
        WHITE,
        &[(WHITE, Animal::Dog, "d2"), (BLACK, Animal::Cat, "e2")],
    );
    assert!(
        can(&own, "d2", "e2"),
        "White's trap d2 does not weaken White"
    );
}

/// TEST: T-GME-9
/// REQ: DSQ-2
///
/// Only a Rat enters water, and a capture may not cross the water line either
/// way (DSQ-2).
#[test]
fn t_gme_9_only_a_rat_enters_water() {
    let wolf = board(WHITE, &[(WHITE, Animal::Wolf, "d4")]);
    assert_eq!(
        targets(&wolf, "d4"),
        ["d3", "d5"],
        "d4 is the land bridge between the rivers"
    );

    let in_water = board(WHITE, &[(WHITE, Animal::Rat, "f4")]);
    assert_eq!(targets(&in_water, "f4"), ["e4", "f3", "f5", "g4"]);

    let to_water = board(WHITE, &[(WHITE, Animal::Rat, "f3")]);
    assert_eq!(
        targets(&to_water, "f3"),
        ["e3", "f2", "f4", "g3"],
        "a Rat on the bank may step into the river"
    );
}

/// TEST: T-GME-9
/// REQ: DSQ-2
#[test]
fn t_gme_9_no_capture_across_the_water_line() {
    // Land to water, and water to land, are both forbidden.
    let land_to_water = board(
        WHITE,
        &[(WHITE, Animal::Rat, "f3"), (BLACK, Animal::Rat, "f4")],
    );
    assert!(
        !can(&land_to_water, "f3", "f4"),
        "a Rat may not take from land"
    );
    let water_to_land = board(
        BLACK,
        &[(WHITE, Animal::Rat, "f3"), (BLACK, Animal::Rat, "f4")],
    );
    assert!(
        !can(&water_to_land, "f4", "f3"),
        "a Rat may not take from water"
    );

    // A Lion on land may not take a Rat in the river, and the reverse holds.
    let lion_to_water = board(
        WHITE,
        &[(WHITE, Animal::Lion, "e4"), (BLACK, Animal::Rat, "d4")],
    );
    assert!(!can(&lion_to_water, "e4", "d4"));
    let water_to_lion = board(
        WHITE,
        &[(WHITE, Animal::Rat, "f4"), (BLACK, Animal::Lion, "f3")],
    );
    assert!(!can(&water_to_lion, "f4", "f3"));

    // Within the water, and on land, the ordinary rank rules apply.
    let within = board(
        WHITE,
        &[(WHITE, Animal::Rat, "f4"), (BLACK, Animal::Rat, "e4")],
    );
    assert!(can(&within, "f4", "e4"), "rat fights rat in the river");
    let ashore = board(
        WHITE,
        &[(WHITE, Animal::Rat, "b3"), (BLACK, Animal::Rat, "c3")],
    );
    assert!(can(&ashore, "b3", "c3"), "rat fights rat on the bank");
}

/// TEST: T-GME-9
/// REQ: DSQ-2
///
/// A Lion or Tiger leaps a river in a straight line, and any Rat in the water
/// it crosses blocks the leap (DSQ-2).
#[test]
fn t_gme_9_lion_and_tiger_leap_the_river() {
    let lion = board(WHITE, &[(WHITE, Animal::Lion, "a4")]);
    assert_eq!(targets(&lion, "a4"), ["a3", "a5", "d4"], "a4-d4 over b4,c4");

    let blocked = board(
        WHITE,
        &[(WHITE, Animal::Lion, "a4"), (BLACK, Animal::Rat, "c4")],
    );
    assert_eq!(
        targets(&blocked, "a4"),
        ["a3", "a5"],
        "a Rat in the path blocks"
    );
    let own_rat = board(
        WHITE,
        &[(WHITE, Animal::Lion, "a4"), (WHITE, Animal::Rat, "b4")],
    );
    assert_eq!(
        targets(&own_rat, "a4"),
        ["a3", "a5"],
        "a Rat of either side blocks the leap"
    );

    // A vertical leap over three water squares.
    let tiger = board(WHITE, &[(WHITE, Animal::Tiger, "b3")]);
    assert_eq!(
        targets(&tiger, "b3"),
        ["a3", "b2", "b7", "c3"],
        "b3-b7 over b4,b5,b6"
    );
    let blocked_tiger = board(
        WHITE,
        &[(WHITE, Animal::Tiger, "b3"), (BLACK, Animal::Rat, "b5")],
    );
    assert_eq!(
        targets(&blocked_tiger, "b3"),
        ["a3", "b2", "c3"],
        "the leap is blocked mid-river"
    );

    // The leap may land on an enemy it can capture, but only Lion and Tiger leap.
    let capture = board(
        WHITE,
        &[(WHITE, Animal::Lion, "a4"), (BLACK, Animal::Dog, "d4")],
    );
    assert!(can(&capture, "a4", "d4"), "the Lion lands on the Dog");
    let leopard = board(WHITE, &[(WHITE, Animal::Leopard, "a4")]);
    assert_eq!(
        targets(&leopard, "a4"),
        ["a3", "a5"],
        "a Leopard never leaps"
    );
}

/// TEST: T-GME-9
/// REQ: DSQ-3
///
/// A den entry wins and capturing everything wins (DSQ-3). The no-legal-move
/// loss is shown by T-GME-14.
#[test]
fn t_gme_9_the_terminal_positions() {
    // DSQ-3: reaching the enemy den wins, even from the enemy trap.
    let mut den_entry = game(
        WHITE,
        &[(WHITE, Animal::Wolf, "d8"), (BLACK, Animal::Elephant, "g7")],
    );
    let termination = den_entry
        .apply_move(WHITE, Move::new(at("d8"), at("d9")))
        .expect("the den entry is legal");
    assert_eq!(termination, Some(Termination::DenEntry { winner: WHITE }));
    assert_eq!(den_entry.termination(), termination);
    assert_eq!(Termination::DenEntry { winner: WHITE }.state_byte(), 1);
    assert!(den_entry.is_finished());

    // DSQ-3: capturing the last enemy piece wins.
    let mut elimination = game(
        WHITE,
        &[(WHITE, Animal::Lion, "d7"), (BLACK, Animal::Cat, "d8")],
    );
    let termination = elimination
        .apply_move(WHITE, Move::new(at("d7"), at("d8")))
        .expect("the capture is legal");
    assert_eq!(
        termination,
        Some(Termination::Elimination { winner: WHITE })
    );
}

/// TEST: T-GME-14
/// REQ: DSQ-3, GME-12
///
/// A player with no legal move loses, and the opponent is `Placed(1)` (DSQ-3,
/// DEC-81). Black's Rat on `a1` has only two neighbours: `b1` holds a stronger
/// White Cat, and White's Dog steps to `a2`, which the Rat also cannot take. So
/// after White's move Black has nothing to play and White wins.
#[test]
fn t_gme_14_no_legal_move_loses() {
    let mut state = game(
        WHITE,
        &[
            (WHITE, Animal::Dog, "b2"),
            (WHITE, Animal::Cat, "b1"),
            (BLACK, Animal::Rat, "a1"),
        ],
    );

    assert!(
        !state.is_finished(),
        "test setup: the game is still running"
    );
    let termination = state.apply_move(WHITE, Move::new(at("b2"), at("a2")));
    assert_eq!(
        termination,
        Ok(Some(Termination::NoLegalMove { winner: WHITE }))
    );
    assert_eq!(
        state.termination(),
        Some(Termination::NoLegalMove { winner: WHITE })
    );
    assert!(state.is_finished());
    assert!(state.legal_moves().is_empty());

    // GME-4, GME-10: the first mover won and the loser is placed second.
    assert_eq!(Termination::NoLegalMove { winner: WHITE }.state_byte(), 1);
    assert_eq!(
        Termination::NoLegalMove { winner: WHITE }.winner(),
        Some(WHITE)
    );

    let players = players();
    let mut game = DoushouqiGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("doushouqi accepts two players");
    game.set_state(state);
    assert_eq!(
        outcome_of(&game.result().outcomes, players[WHITE as usize]),
        Some(PlayerOutcome::Placed(1))
    );
    assert_eq!(
        outcome_of(&game.result().outcomes, players[BLACK as usize]),
        Some(PlayerOutcome::Placed(2))
    );
}

/// TEST: T-GME-11
/// REQ: DSQ-4, GME-12
///
/// Doushouqi has no repetition rule: the same two positions four times over
/// leave the game running (DSQ-4).
#[test]
fn t_gme_11_repetition_is_not_a_draw() {
    let mut game = DoushouqiState::new();
    for _ in 0..4 {
        play(&mut game, "c3", "c2"); // White's Wolf
        play(&mut game, "g9", "f9"); // Black's Tiger
        play(&mut game, "c2", "c3");
        play(&mut game, "f9", "g9");
    }
    assert_eq!(game.plies(), 16);
    assert_eq!(game.termination(), None, "DSQ-4: repetition is not a draw");
    assert!(!game.is_finished());
}

/// TEST: T-GME-1
/// REQ: GME-4, DSQ-6
#[test]
fn t_gme_1_resignation_gives_the_opponent_the_win() {
    let mut game = DoushouqiState::new();
    let termination = game.resign(BLACK).expect("resigning is always allowed");
    assert_eq!(termination, Termination::Resignation { winner: WHITE });
    assert_eq!(termination.state_byte(), 1);
    assert!(game.is_finished());

    let mut game = DoushouqiState::new();
    let termination = game.resign(WHITE).expect("resigning is always allowed");
    assert_eq!(termination, Termination::Resignation { winner: BLACK });
    assert_eq!(termination.state_byte(), 2);
}

/// TEST: T-GME-1
/// REQ: GME-6, DSQ-6
#[test]
fn t_gme_1_draw_by_agreement() {
    let mut game = DoushouqiState::new();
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
/// REQ: GME-6, DSQ-6
#[test]
fn t_gme_1_declining_clears_the_offer() {
    let mut game = DoushouqiState::new();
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
/// REQ: GME-6, DSQ-6
#[test]
fn t_gme_1_an_offer_lapses_when_the_opponent_moves() {
    let mut game = DoushouqiState::new();
    game.offer_draw(BLACK)
        .expect("Black may offer while White is to move");
    assert!(game.has_offer(BLACK));
    // White moves, so Black's offer lapses.
    play(&mut game, "g3", "g4"); // White's Rat
    assert!(!game.has_offer(BLACK), "the offer lapsed on White's move");
    assert_eq!(game.accept_draw(WHITE), Err(Rejected::NoOfferToAccept));
}

/// TEST: T-GME-1
/// REQ: GME-6, DSQ-6
#[test]
fn t_gme_1_my_own_offer_survives_my_move() {
    let mut game = DoushouqiState::new();
    game.offer_draw(WHITE).expect("White may offer");
    // A move clears only the *opponent's* offer, so White's own stands.
    play(&mut game, "g3", "g4");
    assert!(game.has_offer(WHITE), "White's own offer still stands");
    let termination = game.accept_draw(BLACK).expect("White offered");
    assert_eq!(termination, Termination::Agreement);
}

/// TEST: T-GAM-5
/// REQ: GAM-8
#[test]
fn t_gam_5_a_finished_game_refuses_every_action() {
    let mut game = DoushouqiState::new();
    game.resign(BLACK).expect("resigning is always allowed");
    assert_eq!(
        game.apply_move(WHITE, Move::new(at("g3"), at("g4"))),
        Err(Rejected::Finished)
    );
    assert_eq!(game.resign(WHITE), Err(Rejected::Finished));
    assert_eq!(game.offer_draw(WHITE), Err(Rejected::Finished));
    assert_eq!(game.accept_draw(WHITE), Err(Rejected::Finished));
    assert_eq!(game.decline_draw(WHITE), Err(Rejected::Finished));
    assert!(game.legal_moves().is_empty());
}

/// TEST: T-GME-7
/// REQ: GAM-13, DSQ-1, DSQ-5
#[test]
fn t_gme_7_rejected_moves_change_nothing() {
    let mut game = DoushouqiState::new();
    let before = *game.position();
    let plies = game.plies();

    // Out of turn: Black cannot move first.
    assert_eq!(
        game.apply_move(BLACK, Move::new(at("a7"), at("a6"))),
        Err(Rejected::OutOfTurn)
    );
    // Illegal: there is no piece on d5.
    assert_eq!(
        game.apply_move(WHITE, Move::new(at("d5"), at("d6"))),
        Err(Rejected::IllegalMove)
    );
    // Illegal: a move that does not move.
    assert_eq!(
        game.apply_move(WHITE, Move::new(at("g3"), at("g3"))),
        Err(Rejected::IllegalMove)
    );
    // Not a seat.
    assert_eq!(
        game.apply_move(7, Move::new(at("g3"), at("g4"))),
        Err(Rejected::NotAParticipant)
    );
    assert_eq!(*game.position(), before, "the board did not change");
    assert_eq!(game.plies(), plies, "no ply was recorded");
    assert!(!game.is_finished());
}

/// TEST: T-GME-1
/// REQ: GME-10, DSQ-5, DSQ-6
///
/// The broadcast leads with the applied action, then both clocks and the state
/// byte (GME-10).
#[test]
fn t_gme_1_the_event_carries_the_action_both_clocks_and_the_state() {
    let players = players();
    let mut game = DoushouqiGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("doushouqi accepts two players");

    let events = game
        .tick(
            1_000,
            move_input(players[WHITE as usize], at("g3"), at("g4"), 0),
        )
        .expect("a tick never fails here");
    let [GameEvent::Broadcast(payload)] = events.as_slice() else {
        panic!("one broadcast, got {events:?}");
    };
    assert_eq!(
        &payload.0[..3],
        &move_action(at("g3"), at("g4")).0[..],
        "the applied action leads the event"
    );
    let tail = &payload.0[payload.0.len() - 9..];
    assert_eq!(
        &tail[..4],
        &300_000u32.to_le_bytes(),
        "CLK-6: White's first move is a free grace, so it costs nothing"
    );
    assert_eq!(&tail[4..8], &300_000u32.to_le_bytes(), "Black is untouched");
    assert_eq!(tail[8], 0, "the game is still playing");

    // A resignation leads with its tag and closes with the opponent's win.
    let events = game
        .tick(
            1_100,
            GameInput::Player {
                player: players[WHITE as usize],
                action: GameAction(vec![ACTION_RESIGN]),
                lag_credit_ms: 0,
            },
        )
        .expect("a tick never fails here");
    let [GameEvent::Broadcast(payload)] = events.as_slice() else {
        panic!("one broadcast, got {events:?}");
    };
    assert_eq!(payload.0[0], ACTION_RESIGN, "the tag leads the event");
    let tail = &payload.0[payload.0.len() - 9..];
    assert_eq!(
        &tail[..4],
        &300_000u32.to_le_bytes(),
        "a resignation costs no time"
    );
    assert_eq!(tail[8], 2, "White resigned, so the state byte is Black");
}

/// TEST: T-GME-1
/// REQ: DSQ-5, DSQ-6, GME-5
#[test]
fn t_gme_1_the_codec_round_trips_every_action() {
    for action in [
        Action::Move(Move::new(at("g3"), at("g4"))),
        Action::Move(Move::new(at("d8"), at("d9"))),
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
/// REQ: GME-5, DSQ-5, DSQ-6
#[test]
fn t_gme_1_the_codec_rejects_malformed_payloads() {
    let cases: [(Vec<u8>, MalformedKind); 7] = [
        (Vec::new(), MalformedKind::Empty),
        (vec![0], MalformedKind::MoveLength),
        (vec![0, 20, 27, 0], MalformedKind::MoveLength),
        (vec![0, 20, 63], MalformedKind::Square),
        (vec![0, 20, 20], MalformedKind::Square),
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

/// TEST: T-GME-6
/// REQ: DSQ-7, GME-9
///
/// The hard cap is the total rank of the pieces a player still has (DSQ-7).
#[test]
fn t_gme_6_the_hard_cap_is_the_rank_sum() {
    assert_eq!(Position::start().rank_sum(WHITE), 36);
    assert_eq!(Position::start().rank_sum(BLACK), 36);

    let players = players();
    let mut game = DoushouqiGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("doushouqi accepts two players");

    // The start is 36 to 36, so an unfinished game at the cap is a draw.
    let outcomes = game.result().outcomes;
    assert_eq!(outcomes.len(), 2, "every participant is reported (GAM-7)");
    for (_, outcome) in &outcomes {
        assert_eq!(*outcome, PlayerOutcome::Placed(1));
    }

    // Losing the rank-1 Rat leaves White a point behind, so Black wins.
    let mut behind = Position::start();
    behind.remove(at("g3"));
    let decisive = DoushouqiState::from_position(behind);
    assert_eq!(decisive.hard_cap_outcome(), Some(BLACK));
    game.set_state(decisive);
    assert_eq!(
        outcome_of(&game.result().outcomes, players[BLACK as usize]),
        Some(PlayerOutcome::Placed(1))
    );
    assert_eq!(
        outcome_of(&game.result().outcomes, players[WHITE as usize]),
        Some(PlayerOutcome::Placed(2))
    );

    // Both Rats gone is 35 to 35: equal totals draw.
    let mut equal = Position::start();
    equal.remove(at("g3"));
    equal.remove(at("a7"));
    let drawn = DoushouqiState::from_position(equal);
    assert_eq!(drawn.hard_cap_outcome(), None);
    game.set_state(drawn);
    for (_, outcome) in &game.result().outcomes {
        assert_eq!(*outcome, PlayerOutcome::Placed(1), "equal totals draw");
    }
}

/// TEST: T-GME-8
/// REQ: GME-3, DSQ-5, RND-11
///
/// Players are seated in the order they are passed, and the first one moves
/// first (GME-3).
#[test]
fn t_gme_8_the_first_player_moves_first() {
    assert_eq!(FIRST_MOVER, WHITE);
    let players = players();

    let mut game = DoushouqiGame::new();
    game.initialize(0xabc, &players, 600_000)
        .expect("doushouqi accepts two players");
    assert_eq!(game.state().side_to_move(), WHITE);
    let events = game
        .tick(100, move_input(players[0], at("g3"), at("g4"), 0))
        .expect("a tick never fails here");
    assert!(
        matches!(events.as_slice(), [GameEvent::Broadcast(_)]),
        "the first participant's move is applied: {events:?}"
    );

    // The same move from the second participant is out of turn.
    let mut second = DoushouqiGame::new();
    second
        .initialize(0xabc, &players, 600_000)
        .expect("doushouqi accepts two players");
    let events = second
        .tick(100, move_input(players[1], at("a7"), at("a6"), 0))
        .expect("a tick never fails here");
    assert!(
        matches!(
            events.as_slice(),
            [GameEvent::InputRejected { player, .. }] if *player == players[1]
        ),
        "the second participant cannot move first: {events:?}"
    );
    assert!(!second.is_finished());

    // After the first participant's move it is the second's turn.
    let events = game
        .tick(200, move_input(players[1], at("a7"), at("a6"), 0))
        .expect("a tick never fails here");
    assert!(matches!(events.as_slice(), [GameEvent::Broadcast(_)]));
}
