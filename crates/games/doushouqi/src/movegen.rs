//! Move generation and legality for doushouqi (DSQ-1, DSQ-2, DSQ-3).
//!
//! A piece moves one step orthogonally, or, for the Lion and the Tiger, leaps
//! straight across a river. The rules here are the only place that decides
//! whether a move is legal, so `perft` and the engine share one definition.

use crate::state::{
    Animal, FILES, Move, Piece, Position, RANKS, SQUARES, den, effective_rank, file_of, is_water,
    make_square, rank_of,
};

/// The four orthogonal directions, as `(file, rank)` deltas.
const DIRECTIONS: [(i8, i8); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

/// The most destinations one piece can have: four steps plus four leaps.
const MAX_TARGETS: usize = 8;

/// Every legal move for the side to move (DSQ-1, DSQ-2, DSQ-3).
pub fn legal_moves(position: &Position) -> Vec<Move> {
    let mut moves = Vec::new();
    let side = position.side_to_move();
    for from in 0..SQUARES as u8 {
        let Some(piece) = position.piece_at(from) else {
            continue;
        };
        if piece.side != side {
            continue;
        }
        push_targets(position, from, piece, &mut moves);
    }
    moves
}

/// Every legal move of the piece on `from`, empty when that piece is not the
/// side to move.
pub fn legal_moves_from(position: &Position, from: u8) -> Vec<Move> {
    let mut moves = Vec::new();
    if let Some(piece) = position.piece_at(from)
        && piece.side == position.side_to_move()
    {
        push_targets(position, from, piece, &mut moves);
    }
    moves
}

/// Is `mv` one of the side to move's legal moves (DSQ-1, DSQ-2, DSQ-3)?
pub fn is_legal(position: &Position, mv: Move) -> bool {
    if mv.from == mv.to {
        return false;
    }
    let Some(piece) = position.piece_at(mv.from) else {
        return false;
    };
    if piece.side != position.side_to_move() {
        return false;
    }
    let mut targets = [0u8; MAX_TARGETS];
    let count = piece_targets(position, mv.from, piece, &mut targets);
    targets[..count].contains(&mv.to)
}

/// `from`-`to` as a move when it is legal for the side to move (DSQ-5).
pub fn find_move(position: &Position, from: u8, to: u8) -> Option<Move> {
    let mv = Move::new(from, to);
    if is_legal(position, mv) {
        Some(mv)
    } else {
        None
    }
}

/// The DSQ-5 move payload: `[0, from, to]`.
pub fn encode_move(mv: Move) -> [u8; 3] {
    [0, mv.from, mv.to]
}

/// The move in a DSQ-5 payload, or `None` when it is not shaped like one.
pub fn decode_move(bytes: &[u8]) -> Option<Move> {
    if bytes.len() != 3 || bytes[0] != 0 {
        return None;
    }
    let from = bytes[1];
    let to = bytes[2];
    if from >= SQUARES as u8 || to >= SQUARES as u8 {
        return None;
    }
    Some(Move::new(from, to))
}

/// The number of leaf nodes in the legal move tree from `position` (GME-11).
pub fn perft(position: &Position, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    let mut nodes = 0;
    for mv in legal_moves(position) {
        let mut child = *position;
        child.play(mv);
        nodes += if depth == 1 {
            1
        } else {
            perft(&child, depth - 1)
        };
    }
    nodes
}

/// The square one step from `square` in `direction`, or `None` off the board.
fn step(square: u8, direction: (i8, i8)) -> Option<u8> {
    let file = i16::from(file_of(square)) + i16::from(direction.0);
    let rank = i16::from(rank_of(square)) + i16::from(direction.1);
    if file < 0 || rank < 0 || file >= i16::from(FILES) || rank >= i16::from(RANKS) {
        return None;
    }
    Some(make_square(file as u8, rank as u8))
}

fn push_targets(position: &Position, from: u8, piece: Piece, moves: &mut Vec<Move>) {
    let mut targets = [0u8; MAX_TARGETS];
    let count = piece_targets(position, from, piece, &mut targets);
    for &to in &targets[..count] {
        moves.push(Move::new(from, to));
    }
}

/// Fill `targets` with the squares the piece on `from` can move to, returning
/// how many there are.
fn piece_targets(
    position: &Position,
    from: u8,
    piece: Piece,
    targets: &mut [u8; MAX_TARGETS],
) -> usize {
    let mut count = 0;
    for direction in DIRECTIONS {
        if let Some(to) = step(from, direction)
            && can_step(position, from, to, piece)
        {
            targets[count] = to;
            count += 1;
        }
    }
    if piece.animal.is_leaper() {
        for direction in DIRECTIONS {
            if let Some(to) = leap_landing(position, from, direction)
                && can_leap(position, from, to, piece)
            {
                targets[count] = to;
                count += 1;
            }
        }
    }
    count
}

/// May the piece on `from` move one step to the adjacent square `to` (DSQ-2,
/// DSQ-3)?
fn can_step(position: &Position, from: u8, to: u8, piece: Piece) -> bool {
    if to == den(piece.side) {
        return false;
    }
    match position.piece_at(to) {
        // DSQ-2: the Rat is the only animal that may enter water.
        None => !is_water(to) || piece.animal.is_rat(),
        Some(target) => {
            target.side != piece.side
                // DSQ-2: no capture across a land/water boundary, either way.
                && is_water(from) == is_water(to)
                && can_capture(from, piece, to, target)
        }
    }
}

/// May the piece on `from` leap to the land square `to` beyond a river
/// (DSQ-2)?
fn can_leap(position: &Position, from: u8, to: u8, piece: Piece) -> bool {
    if to == den(piece.side) {
        return false;
    }
    match position.piece_at(to) {
        None => true,
        Some(target) => target.side != piece.side && can_capture(from, piece, to, target),
    }
}

/// The land square a Lion or Tiger on `from` reaches by leaping in
/// `direction`, or `None` when the path is not a river leap (DSQ-2).
fn leap_landing(position: &Position, from: u8, direction: (i8, i8)) -> Option<u8> {
    let mut current = step(from, direction)?;
    if !is_water(current) {
        return None;
    }
    loop {
        // DSQ-2: any piece on a water square of the path blocks the leap, so a
        // Rat of either side stops it.
        if position.piece_at(current).is_some() {
            return None;
        }
        let next = step(current, direction)?;
        if !is_water(next) {
            return Some(next);
        }
        current = next;
    }
}

/// May the piece on `from` capture the enemy `target` on `to` (DSQ-1, DSQ-3)?
fn can_capture(from: u8, mover: Piece, to: u8, target: Piece) -> bool {
    // DSQ-3: a piece in an opponent's trap has rank 0, and any enemy piece may
    // capture it.
    if effective_rank(to, target) == 0 {
        return true;
    }
    let attacker = effective_rank(from, mover);
    if mover.animal.is_rat() && target.animal.is_elephant() {
        // DSQ-1, DSQ-3: a Rat weakened to rank 0 in an enemy trap loses the
        // Rat-versus-Elephant exception.
        return attacker > 0;
    }
    if mover.animal.is_elephant() && target.animal.is_rat() {
        return false;
    }
    attacker >= target.animal.rank()
}

/// The animals of `side` on the board, for tests and diagnostics.
pub fn pieces_of(position: &Position, side: u8) -> Vec<(u8, Animal)> {
    let mut pieces = Vec::new();
    for square in 0..SQUARES as u8 {
        if let Some(piece) = position.piece_at(square)
            && piece.side == side
        {
            pieces.push((square, piece.animal));
        }
    }
    pieces
}
