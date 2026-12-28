//! Move generation and legality (XQ-1, XQ-3, XQ-4).
//!
//! Moves are generated pseudo-legally per piece and then filtered by playing
//! them on a copy of the position and asking whether the mover's general is
//! left attacked. A position is `Copy`, so the filter allocates nothing per
//! move (PERF-4).

use crate::state::{
    DIAGONAL, ELEPHANT_STEPS, HORSE_STEPS, Move, ORTHOGONAL, Piece, Position, SQUARES, forward,
    has_crossed_river, in_own_half, in_palace, step,
};

/// Every legal move for the side to move, in a deterministic order.
pub fn legal_moves(position: &Position) -> Vec<Move> {
    let mut moves = Vec::with_capacity(48);
    let side = position.side_to_move();

    for from in 0..SQUARES as u8 {
        let Some((colour, piece)) = position.piece_at(from) else {
            continue;
        };
        if colour != side {
            continue;
        }
        match piece {
            Piece::General => {
                for (file_step, rank_step) in ORTHOGONAL {
                    let Some(to) = step(from, file_step, rank_step) else {
                        continue;
                    };
                    if in_palace(side, to) {
                        push_if_legal(position, Move::new(from, to), &mut moves);
                    }
                }
            }
            Piece::Advisor => {
                for (file_step, rank_step) in DIAGONAL {
                    let Some(to) = step(from, file_step, rank_step) else {
                        continue;
                    };
                    if in_palace(side, to) {
                        push_if_legal(position, Move::new(from, to), &mut moves);
                    }
                }
            }
            Piece::Elephant => {
                for (file_step, rank_step) in ELEPHANT_STEPS {
                    let Some(to) = step(from, file_step, rank_step) else {
                        continue;
                    };
                    if !in_own_half(side, to) {
                        continue;
                    }
                    // The elephant's eye is the intersection it steps through.
                    let eye = step(from, file_step / 2, rank_step / 2);
                    if eye.is_some_and(|eye| position.piece_at(eye).is_none()) {
                        push_if_legal(position, Move::new(from, to), &mut moves);
                    }
                }
            }
            Piece::Horse => {
                for (file_step, rank_step) in HORSE_STEPS {
                    let Some(to) = step(from, file_step, rank_step) else {
                        continue;
                    };
                    // The horse's leg is the orthogonal neighbour it steps out
                    // through.
                    let leg = if file_step.abs() == 2 {
                        step(from, file_step.signum(), 0)
                    } else {
                        step(from, 0, rank_step.signum())
                    };
                    if leg.is_some_and(|leg| position.piece_at(leg).is_none()) {
                        push_if_legal(position, Move::new(from, to), &mut moves);
                    }
                }
            }
            Piece::Chariot => chase(position, from, &mut moves),
            Piece::Cannon => bombard(position, from, &mut moves),
            Piece::Soldier => {
                if let Some(to) = step(from, 0, forward(side)) {
                    push_if_legal(position, Move::new(from, to), &mut moves);
                }
                if has_crossed_river(side, from) {
                    for file_step in [-1i8, 1i8] {
                        if let Some(to) = step(from, file_step, 0) {
                            push_if_legal(position, Move::new(from, to), &mut moves);
                        }
                    }
                }
            }
        }
    }

    moves
}

/// The legal moves that land on `to`, in payload order.
pub fn legal_moves_to(position: &Position, to: u8) -> Vec<Move> {
    legal_moves(position)
        .into_iter()
        .filter(|mv| mv.to == to)
        .collect()
}

/// Is `mv` legal in `position`?
///
/// False for a missing or enemy piece on `from`, a friendly piece on `to`, a
/// move no piece of that kind can make, or a move that leaves the mover's
/// general attacked (XQ-4).
pub fn is_legal(position: &Position, mv: Move) -> bool {
    if mv.from >= SQUARES as u8 || mv.to >= SQUARES as u8 || mv.from == mv.to {
        return false;
    }
    let Some((colour, _)) = position.piece_at(mv.from) else {
        return false;
    };
    if colour != position.side_to_move() {
        return false;
    }
    if position
        .piece_at(mv.to)
        .is_some_and(|(other, _)| other == colour)
    {
        return false;
    }
    legal_moves(position).contains(&mv)
}

/// Find the legal move from `from` to `to` (XQ-3).
pub fn find_move(position: &Position, from: u8, to: u8) -> Option<Move> {
    let wanted = Move::new(from, to);
    legal_moves(position)
        .into_iter()
        .find(|candidate| *candidate == wanted)
}

/// Count the leaf nodes at `depth` plies, legal moves only (GME-11).
///
/// Perft ignores repeat positions, the no-capture counter, clocks and draw
/// offers: it expands every legal move path (section 29.2).
pub fn perft(position: &Position, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    let moves = legal_moves(position);
    if depth == 1 {
        return moves.len() as u64;
    }
    let mut nodes = 0;
    for mv in moves {
        let mut next = *position;
        next.play(mv);
        nodes += perft(&next, depth - 1);
    }
    nodes
}

/// The XQ-3 payload of `mv`: `[0, from, to]`.
pub fn encode_move(mv: Move) -> [u8; 3] {
    [0, mv.from, mv.to]
}

/// Add `mv` when it takes an empty or enemy intersection and leaves the
/// mover's general unattackable.
fn push_if_legal(position: &Position, mv: Move, moves: &mut Vec<Move>) {
    let side = position.side_to_move();
    if position
        .piece_at(mv.to)
        .is_some_and(|(colour, _)| colour == side)
    {
        return;
    }
    let mut next = *position;
    next.play(mv);
    // A general move carries the general to its new square, so the check has to
    // look for it in the resulting position, not on the square it left.
    let Some(general) = next.general_square(side) else {
        return;
    };
    // After `play` the side to move is the opponent, which is exactly the side
    // that would have to attack the general.
    if !next.is_attacked(general, next.side_to_move()) {
        moves.push(mv);
    }
}

/// Chariot moves: any number of empty intersections, then one capture
/// (XQ-1).
fn chase(position: &Position, from: u8, moves: &mut Vec<Move>) {
    for (file_step, rank_step) in ORTHOGONAL {
        let mut current = step(from, file_step, rank_step);
        while let Some(to) = current {
            let blocked = position.piece_at(to).is_some();
            push_if_legal(position, Move::new(from, to), moves);
            if blocked {
                break;
            }
            current = step(to, file_step, rank_step);
        }
    }
}

/// Cannon moves: any number of empty intersections, and a capture of the first
/// piece past exactly one screen (XQ-1).
fn bombard(position: &Position, from: u8, moves: &mut Vec<Move>) {
    for (file_step, rank_step) in ORTHOGONAL {
        let mut current = step(from, file_step, rank_step);
        while let Some(to) = current {
            if position.piece_at(to).is_some() {
                break;
            }
            push_if_legal(position, Move::new(from, to), moves);
            current = step(to, file_step, rank_step);
        }
        // Skip the screen; the first piece past it is the only capture.
        if let Some(screen) = current {
            let mut current = step(screen, file_step, rank_step);
            while let Some(to) = current {
                if position.piece_at(to).is_some() {
                    push_if_legal(position, Move::new(from, to), moves);
                    break;
                }
                current = step(to, file_step, rank_step);
            }
        }
    }
}
