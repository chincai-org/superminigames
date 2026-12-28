//! The checkers rule layer (CHK-1 to CHK-5, GME-4, GME-6, GME-8, GAM-8).
//!
//! Positions are built square by square so each test states one rule in the
//! shortest position that shows it. Squares are 0 to 31 in the CHK-3 order:
//! Red's back row is 0 to 3 and White's 28 to 31, so Red's men advance towards
//! the higher indices.

use superminigames_core::game::GameAction;
use superminigames_games_checkers::codec::{
    Action, Malformed, MalformedKind, decode_action, encode_action,
};
use superminigames_games_checkers::movegen::{is_legal, legal_turns};
use superminigames_games_checkers::rules::{
    CheckersState, NO_PROGRESS_PLIES, Rejected, Termination,
};
use superminigames_games_checkers::state::{Piece, Position, RED, Turn, WHITE, row_of};

/// One piece in a test position: square, seat, kind.
type Placed = (u8, u8, Piece);

/// Build a position from the pieces a test needs.
fn position(pieces: &[Placed], side: u8) -> Position {
    let mut position = Position::empty();
    for (square, seat, piece) in pieces {
        position.set_piece(*seat, *piece, *square);
    }
    position.set_side_to_move(side);
    position
}

fn state(pieces: &[Placed], side: u8) -> CheckersState {
    CheckersState::from_position(position(pieces, side))
}

/// The turn a test expects: a start square and its landings (CHK-3, §6.1).
fn turn(from: u8, landings: &[u8]) -> Turn {
    Turn {
        from,
        landings: landings.to_vec(),
    }
}

/// Play `from`-`to` for the side to move, so a test can build a repetition or a
/// long run of shuffles.
fn play(game: &mut CheckersState, from: u8, landings: &[u8]) {
    let turn = turn(from, landings);
    assert!(
        game.is_legal(&turn),
        "test setup: {from}->{landings:?} must be legal"
    );
    game.apply_move(game.side_to_move(), &turn)
        .expect("test setup: a legal turn is accepted");
}

/// TEST: T-GME-9
/// REQ: CHK-1
///
/// A capture exists, so no ordinary move may be played (§4.2), and a jump that
/// can continue must (§4.4): 9x18x27 captures the men on 13 and 22.
#[test]
fn t_gme_9_capture_is_compulsory_and_a_chain_is_completed() {
    let position = position(
        &[
            (9, RED, Piece::Man),
            (11, RED, Piece::Man),
            (13, WHITE, Piece::Man),
            (22, WHITE, Piece::Man),
        ],
        RED,
    );
    assert_eq!(
        legal_turns(&position),
        vec![turn(9, &[18, 27])],
        "the only legal turn is the completed capture"
    );
    assert!(
        !is_legal(&position, &turn(9, &[12])),
        "an ordinary move is not legal while a capture exists"
    );
    assert!(
        !is_legal(&position, &turn(9, &[18])),
        "the sequence may not stop while the piece can jump again"
    );
}

/// TEST: T-GME-9
/// REQ: CHK-1
///
/// There is no maximum-capture rule (§4.3): a one-jump capture is offered next
/// to a two-jump one.
#[test]
fn t_gme_9_any_capture_may_be_chosen() {
    let position = position(
        &[
            (9, RED, Piece::Man),
            (21, RED, Piece::Man),
            (13, WHITE, Piece::Man),
            (22, WHITE, Piece::Man),
            (25, WHITE, Piece::Man),
            (26, WHITE, Piece::Man),
        ],
        RED,
    );
    let turns = legal_turns(&position);
    assert!(
        turns.contains(&turn(9, &[18, 27])),
        "the two-capture chain is offered"
    );
    assert!(
        turns.contains(&turn(21, &[28])) && turns.contains(&turn(21, &[30])),
        "so are the shorter captures, which the player may prefer"
    );
    assert_eq!(turns.len(), 3, "and nothing that is not a capture");
}

/// TEST: T-GME-9
/// REQ: CHK-1
///
/// A man that reaches its king-row by a jump is crowned and stops there, even
/// though a king could jump again from that square (§5.2).
#[test]
fn t_gme_9_a_crowned_man_ends_its_turn() {
    let mut game = state(
        &[
            (20, RED, Piece::Man),
            (25, WHITE, Piece::Man),
            (26, WHITE, Piece::Man),
        ],
        RED,
    );
    assert_eq!(
        game.legal_turns(),
        vec![turn(20, &[29])],
        "the crowned man may not continue backwards over 26"
    );
    let termination = game
        .apply_move(RED, &turn(20, &[29]))
        .expect("the jump is legal");
    assert_eq!(termination, None);
    let position = *game.position();
    assert_eq!(
        position.piece_at(29),
        Some((RED, Piece::King)),
        "the man is crowned on square 29"
    );
    assert_eq!(position.piece_at(25), None, "the jumped man is removed");
    assert_eq!(
        position.piece_at(26),
        Some((WHITE, Piece::Man)),
        "the unjumped man stays"
    );
    assert_eq!(game.side_to_move(), WHITE, "a completed turn passes over");
}

/// TEST: T-GME-9
/// REQ: CHK-1
///
/// Immobilisation is a loss, not a draw: White's man on the double corner has
/// nowhere to go (§7.1). Red's quiet move leaves White stuck, so Red wins.
#[test]
fn t_gme_9_no_legal_move_loses_the_game() {
    let blocked = position(&[(0, WHITE, Piece::Man), (20, RED, Piece::Man)], WHITE);
    assert!(
        legal_turns(&blocked).is_empty(),
        "White's man on square 0 has nowhere to go"
    );

    let mut game = CheckersState::from_position(blocked);
    assert_eq!(
        game.apply_move(RED, &turn(20, &[24])),
        Err(Rejected::OutOfTurn),
        "Red may not move when it is White's turn"
    );

    let mut game = CheckersState::from_position(position(
        &[(0, WHITE, Piece::Man), (20, RED, Piece::Man)],
        RED,
    ));
    play(&mut game, 20, &[24]);
    assert_eq!(
        game.termination(),
        Some(Termination::NoLegalMove { winner: RED }),
        "White has no move and loses"
    );
    assert!(game.is_finished());
    assert_eq!(
        Termination::NoLegalMove { winner: RED }.state_byte(),
        1,
        "GME-10: Red is the first mover"
    );
    assert_eq!(
        Termination::NoLegalMove { winner: WHITE }.state_byte(),
        2,
        "GME-10: White is the second mover"
    );
}

/// Red moves on even plies and White on odd ones (RED, WHITE in state.rs).
fn turn_seat(ply: usize) -> u8 {
    if ply.is_multiple_of(2) { RED } else { WHITE }
}

/// A deterministic pseudo-random index into a list, so the walk below needs no
/// runtime RNG (CI-2) and is reproducible from run to run.
fn next_index(state: &mut u64, len: usize) -> usize {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    usize::try_from(x % len as u64).expect("an index into a non-empty list")
}

/// Whether `square` is in its seat's own half of the board: Red rows 0 to 2,
/// White rows 5 to 7, so the kings never meet.
fn stays_in_half(seat: u8, square: u8) -> bool {
    match seat {
        RED => row_of(square) <= 2,
        _ => row_of(square) >= 5,
    }
}

/// A 40-move-each king walk with no capture and no man advance. Only kings
/// move, so the no-progress counter runs the whole way, and every ply is picked
/// so the game has not ended there: the repetition rule (CHK-2, §7.5) and the
/// compulsory-capture rule must not fire first.
fn no_progress_walk(start: &CheckersState, plies: usize) -> Vec<Turn> {
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    for _attempt in 0..64 {
        let mut game = start.clone();
        let mut out: Vec<Turn> = Vec::new();
        while out.len() < plies {
            // A king's single step: no capture, no chain (CHK-2, §7.6).
            let seat = game.side_to_move();
            let mut turns: Vec<Turn> = legal_turns(game.position())
                .into_iter()
                .filter(|turn| turn.captures() == 0 && turn.landings.len() == 1)
                .filter(|turn| stays_in_half(seat, turn.from) && stays_in_half(seat, turn.to()))
                .collect();
            let mut accepted = None;
            while !turns.is_empty() {
                let pick = next_index(&mut seed, turns.len());
                let turn = turns.swap_remove(pick);
                let mut next = game.clone();
                if next.apply_move(next.side_to_move(), &turn).is_err() {
                    continue;
                }
                // A position worth standing on: the game has not ended there,
                // except on the last ply, which is the one the window closes on.
                if next.termination().is_none() || out.len() + 1 == plies {
                    accepted = Some((next, turn));
                    break;
                }
            }
            match accepted {
                Some((next, turn)) => {
                    game = next;
                    out.push(turn);
                }
                None => break,
            }
        }
        if out.len() == plies {
            return out;
        }
    }
    panic!("no {plies}-ply king walk without a repetition was found");
}

/// TEST: T-GME-13
/// REQ: CHK-2
///
/// Threefold repetition is granted automatically, with no claim action: White's
/// next move would bring back the starting position for the third time (§7.5).
#[test]
fn t_gme_13_threefold_repetition_is_a_draw() {
    let mut game = state(&[(0, RED, Piece::King), (31, WHITE, Piece::King)], RED);
    play(&mut game, 0, &[4]);
    play(&mut game, 31, &[27]);
    play(&mut game, 4, &[0]);
    play(&mut game, 27, &[31]);
    play(&mut game, 0, &[4]);
    play(&mut game, 31, &[27]);
    assert_eq!(game.termination(), None, "six plies are not enough");
    play(&mut game, 4, &[0]);
    assert_eq!(
        game.termination(),
        Some(Termination::Repetition),
        "the third occurrence is granted to the player to move"
    );
    assert_eq!(Termination::Repetition.winner(), None);
    assert_eq!(Termination::Repetition.state_byte(), 3, "GME-10");
}

/// TEST: T-GME-9
/// REQ: CHK-2
///
/// Only a capture or an uncrowned man advancing resets the no-progress counter
/// (§7.6); a king moving back and forth counts up to the 80-ply window.
#[test]
fn t_gme_9_no_progress_counter_tracks_captures_and_man_moves() {
    assert_eq!(NO_PROGRESS_PLIES, 80, "40 moves by each player");

    // A king move is not progress, so the counter runs.
    let mut game = state(&[(0, RED, Piece::King), (20, WHITE, Piece::Man)], RED);
    play(&mut game, 0, &[4]);
    assert_eq!(game.progress(), 1, "a king move counts as no progress");

    // A man advancing is progress, so the counter resets.
    let mut game = state(&[(0, RED, Piece::King), (20, WHITE, Piece::Man)], RED);
    play(&mut game, 0, &[4]);
    play(&mut game, 20, &[16]);
    assert_eq!(game.progress(), 0, "an uncrowned man advanced");

    // A capture is progress, so the counter resets.
    let mut game = state(
        &[
            (9, RED, Piece::Man),
            (13, WHITE, Piece::Man),
            (31, WHITE, Piece::King),
        ],
        RED,
    );
    play(&mut game, 9, &[18]);
    assert_eq!(game.progress(), 0, "a piece was captured");
}

/// TEST: T-GME-9
/// REQ: CHK-2
///
/// A king-only shuffle cannot reach 80 plies without repeating, so the game
/// ends on the repetition rule first; the no-progress threshold itself is
/// checked above.
#[test]
fn t_gme_9_repetition_preempts_no_progress_in_a_two_king_shuffle() {
    let mut game = state(&[(0, RED, Piece::King), (31, WHITE, Piece::King)], RED);
    for ply in 0..7 {
        let (from, landings) = match ply % 4 {
            0 => (0, [4]),
            1 => (31, [27]),
            2 => (4, [0]),
            _ => (27, [31]),
        };
        play(&mut game, from, &landings);
    }
    assert_eq!(game.termination(), Some(Termination::Repetition));
    assert_eq!(game.progress(), 7, "no progress was made in those plies");
}

/// TEST: T-GME-13
/// REQ: CHK-2, GME-12
///
/// 40 moves by each player with no man advancing and no capture is a draw
/// (§7.6). The counter is checked one ply short of the window first, so the
/// test shows the exact threshold rather than only the final value.
#[test]
fn t_gme_13_forty_moves_each_without_progress_is_a_draw() {
    // Red keeps to rows 0 to 2 and White to rows 5 to 7, so the two sides stay
    // three rows apart and no capture is ever offered (§4.2).
    let start = state(
        &[
            (0, RED, Piece::King),
            (5, RED, Piece::King),
            (9, RED, Piece::King),
            (22, WHITE, Piece::King),
            (26, WHITE, Piece::King),
            (31, WHITE, Piece::King),
        ],
        RED,
    );
    let mut game = start.clone();
    let window = usize::try_from(NO_PROGRESS_PLIES).expect("80 fits");
    let walk = no_progress_walk(&start, window);
    for (index, step) in walk.iter().enumerate().take(window - 1) {
        assert_eq!(game.side_to_move(), turn_seat(index), "ply {index}");
        play(&mut game, step.from, &step.landings);
        assert_eq!(
            game.termination(),
            None,
            "ply {index}: {} of {NO_PROGRESS_PLIES} plies is not a draw yet",
            index + 1
        );
        assert_eq!(game.progress(), index as u32 + 1, "ply {index}");
    }
    let last = &walk[window - 1];
    play(&mut game, last.from, &last.landings);
    assert_eq!(
        game.termination(),
        Some(Termination::NoProgress),
        "the 80th ply completes the window"
    );
    assert_eq!(game.progress(), NO_PROGRESS_PLIES);
    assert_eq!(game.plies(), NO_PROGRESS_PLIES);
    assert_eq!(Termination::NoProgress.winner(), None);
    assert!(game.is_finished());
}

/// TEST: T-GME-11
/// REQ: GME-12
///
/// Short ordinary play leaves checkers unfinished. Its only draw terminations
/// are repetition, no-progress, agreement, and the hard cap; immobilisation,
/// resignation, and time expiration award a win instead.
#[test]
fn t_gme_11_only_listed_conditions_can_draw_checkers() {
    let mut game = CheckersState::new();
    play(&mut game, 8, &[12]);
    play(&mut game, 20, &[16]);
    assert_eq!(game.plies(), 2);
    assert_eq!(game.termination(), None);
    assert!(!game.is_finished());

    let is_draw = |termination| match termination {
        Termination::Repetition
        | Termination::NoProgress
        | Termination::Agreement
        | Termination::HardCap => true,
        Termination::NoLegalMove { .. }
        | Termination::Resignation { .. }
        | Termination::TimeExpired { .. } => false,
    };
    let endings = [
        (Termination::NoLegalMove { winner: RED }, false),
        (Termination::Repetition, true),
        (Termination::NoProgress, true),
        (Termination::Resignation { winner: RED }, false),
        (Termination::TimeExpired { winner: WHITE }, false),
        (Termination::Agreement, true),
        (Termination::HardCap, true),
    ];
    for (termination, expected_draw) in endings {
        assert_eq!(is_draw(termination), expected_draw, "{termination:?}");
        assert_eq!(
            termination.winner().is_none(),
            expected_draw,
            "{termination:?}"
        );
    }
}

/// TEST: T-GME-1
/// REQ: CHK-4, GME-6
#[test]
fn t_gme_1_resignation_gives_the_opponent_the_game() {
    let mut game = CheckersState::new();
    assert_eq!(
        game.resign(WHITE),
        Ok(Termination::Resignation { winner: RED })
    );
    assert!(game.is_finished());
    assert_eq!(
        game.resign(WHITE),
        Err(Rejected::Finished),
        "GAM-8: the result is final"
    );
    assert_eq!(Termination::Resignation { winner: RED }.state_byte(), 1);
    assert_eq!(
        game.apply_move(RED, &turn(8, &[12])),
        Err(Rejected::Finished)
    );
}

/// TEST: T-GME-1
/// REQ: CHK-4, GME-6
#[test]
fn t_gme_1_draw_offers_are_accepted_or_declined() {
    let mut game = CheckersState::new();
    assert_eq!(game.accept_draw(WHITE), Err(Rejected::NoOfferToAccept));
    assert_eq!(game.decline_draw(WHITE), Err(Rejected::NoOfferToDecline));
    assert_eq!(game.offer_draw(RED), Ok(()));
    assert_eq!(
        game.offer_draw(RED),
        Err(Rejected::OfferPending),
        "one offer at a time"
    );
    assert!(game.has_offer(RED));
    assert_eq!(game.decline_draw(WHITE), Ok(()));
    assert!(!game.has_offer(RED));
    assert!(!game.is_finished(), "a declined offer changes nothing");

    assert_eq!(game.offer_draw(RED), Ok(()));
    assert_eq!(game.accept_draw(WHITE), Ok(Termination::Agreement));
    assert_eq!(game.termination(), Some(Termination::Agreement));
    assert_eq!(Termination::Agreement.state_byte(), 3);
    assert_eq!(Termination::Agreement.winner(), None);
}

/// TEST: T-GME-1
/// REQ: CHK-4, GME-6
///
/// An offer lapses when the opponent moves, so the mover's own offer survives
/// their move but not the reply.
#[test]
fn t_gme_1_a_draw_offer_lapses_when_the_opponent_moves() {
    let mut game = CheckersState::new();
    assert_eq!(game.offer_draw(RED), Ok(()));
    play(&mut game, 8, &[12]);
    assert!(game.has_offer(RED), "Red's own offer still stands");
    play(&mut game, 20, &[16]);
    assert!(!game.has_offer(RED), "White's reply lets the offer lapse");
    assert_eq!(game.accept_draw(RED), Err(Rejected::NoOfferToAccept));
}

/// TEST: T-GME-6
/// REQ: CHK-5, GME-9
///
/// This game's hard cap is a draw (T-GME-6), and a finished game keeps its
/// result (GAM-8).
#[test]
fn t_gme_6_hard_cap_is_a_draw() {
    let mut game = CheckersState::new();
    assert_eq!(game.apply_hard_cap(), Termination::HardCap);
    assert_eq!(Termination::HardCap.winner(), None);
    assert_eq!(Termination::HardCap.state_byte(), 3);
    assert_eq!(
        game.apply_hard_cap(),
        Termination::HardCap,
        "the first result stands"
    );
    assert_eq!(game.resign(RED), Err(Rejected::Finished));

    // A game that already ended keeps its own result.
    let mut decided = CheckersState::new();
    assert_eq!(
        decided.resign(RED),
        Ok(Termination::Resignation { winner: WHITE })
    );
    assert_eq!(
        decided.apply_hard_cap(),
        Termination::Resignation { winner: WHITE }
    );
}

/// TEST: T-GME-1
/// REQ: CHK-3
#[test]
fn t_gme_1_a_turn_payload_is_tag_count_and_squares() {
    let action = GameAction(vec![0, 2, 8, 12]);
    assert_eq!(
        decode_action(&action),
        Ok(Action::Turn(turn(8, &[12]))),
        "an ordinary move is a start and one landing"
    );
    assert_eq!(encode_action(&Action::Turn(turn(8, &[12]))), action.0);

    let chain = GameAction(vec![0, 4, 9, 18, 27, 20]);
    assert_eq!(
        decode_action(&chain),
        Ok(Action::Turn(turn(9, &[18, 27, 20]))),
        "a chain lists every landing"
    );
    assert_eq!(
        encode_action(&Action::Turn(turn(9, &[18, 27, 20]))),
        chain.0
    );
}

/// TEST: T-GME-1
/// REQ: CHK-3
///
/// A turn can capture at most nine pieces, so ten square indices (twelve bytes
/// with the tag and the count) is the widest legal payload (§9).
#[test]
fn t_gme_1_the_widest_turn_is_accepted() {
    let squares: [u8; 10] = [0, 3, 6, 9, 12, 15, 18, 21, 24, 27];
    let mut bytes = vec![0, 10];
    bytes.extend_from_slice(&squares);
    assert_eq!(bytes.len(), 12, "the widest payload is twelve bytes");
    let decoded = decode_action(&GameAction(bytes)).expect("the widest turn decodes");
    match decoded {
        Action::Turn(turn) => {
            assert_eq!(turn.from, 0);
            assert_eq!(turn.landings.len(), 9);
        }
        other => panic!("expected a turn, got {other:?}"),
    }
}

/// TEST: T-GME-1
/// REQ: CHK-3, GAM-13
#[test]
fn t_gme_1_malformed_payloads_are_named() {
    let kind = |bytes: Vec<u8>| {
        decode_action(&GameAction(bytes))
            .expect_err("the payload is malformed")
            .kind
    };
    assert_eq!(kind(Vec::new()), MalformedKind::Empty);
    assert_eq!(kind(vec![0, 2, 8]), MalformedKind::TurnLength);
    assert_eq!(kind(vec![0, 2, 8, 12, 16]), MalformedKind::TurnLength);
    assert_eq!(kind(vec![0, 1, 8]), MalformedKind::Count);
    assert_eq!(kind(vec![0, 2, 8, 32]), MalformedKind::Square);
    let too_wide = {
        let mut bytes = vec![0, 11];
        bytes.extend(std::iter::repeat_n(0u8, 11));
        bytes
    };
    assert_eq!(kind(too_wide), MalformedKind::Count);
    assert_eq!(kind(vec![9]), MalformedKind::Tag);
    assert_eq!(kind(vec![0]), MalformedKind::TurnLength);
    assert_eq!(kind(vec![1, 2]), MalformedKind::Shape);
    assert_eq!(
        decode_action(&GameAction(vec![1])),
        Ok(Action::Resign),
        "CHK-4 keeps the single-byte actions"
    );
    assert!(
        !Malformed {
            kind: MalformedKind::Count,
        }
        .reason()
        .is_empty(),
        "GAM-13: every rejection carries a reason"
    );
}
