//! Move generation and legality (CHS-1, CHS-3).
//!
//! Moves are generated pseudo-legally per piece and then filtered by playing
//! them on a copy of the position and asking whether the mover's king is left
//! attacked. A position is `Copy`, so the filter allocates nothing per move
//! (PERF-4).

use crate::state::{
    BISHOP_DIRS, BLACK, BLACK_KING_SIDE, BLACK_QUEEN_SIDE, KING_ATTACKS, KNIGHT_ATTACKS, Move,
    Piece, Position, Promotion, ROOK_DIRS, SQUARES, WHITE, WHITE_KING_SIDE, WHITE_QUEEN_SIDE,
    file_of, make_square, rank_of,
};

/// The promotion pieces a pawn move produces, in payload order (CHS-3).
const PROMOTIONS: [Promotion; 4] = [
    Promotion::Queen,
    Promotion::Rook,
    Promotion::Bishop,
    Promotion::Knight,
];

/// Every legal move for the side to move, in a deterministic order.
pub fn legal_moves(position: &Position) -> Vec<Move> {
    let mut moves = Vec::with_capacity(48);
    let side = position.side_to_move();
    let own = position.occupied_by(side);
    let theirs = position.occupied_by(1 - side);

    for from in 0..SQUARES as u8 {
        let Some((colour, piece)) = position.piece_at(from) else {
            continue;
        };
        if colour != side {
            continue;
        }
        match piece {
            Piece::Pawn => pawn_moves(position, from, side, theirs, &mut moves),
            Piece::Knight => {
                let mut targets = KNIGHT_ATTACKS[from as usize] & !own;
                while targets != 0 {
                    let to = targets.trailing_zeros() as u8;
                    targets &= targets - 1;
                    push_if_legal(position, Move::new(from, to), &mut moves);
                }
            }
            Piece::Bishop => {
                let mut targets = position.sliding(from, &BISHOP_DIRS) & !own;
                while targets != 0 {
                    let to = targets.trailing_zeros() as u8;
                    targets &= targets - 1;
                    push_if_legal(position, Move::new(from, to), &mut moves);
                }
            }
            Piece::Rook => {
                let mut targets = position.sliding(from, &ROOK_DIRS) & !own;
                while targets != 0 {
                    let to = targets.trailing_zeros() as u8;
                    targets &= targets - 1;
                    push_if_legal(position, Move::new(from, to), &mut moves);
                }
            }
            Piece::Queen => {
                let mut targets = (position.sliding(from, &ROOK_DIRS)
                    | position.sliding(from, &BISHOP_DIRS))
                    & !own;
                while targets != 0 {
                    let to = targets.trailing_zeros() as u8;
                    targets &= targets - 1;
                    push_if_legal(position, Move::new(from, to), &mut moves);
                }
            }
            Piece::King => {
                let mut targets = KING_ATTACKS[from as usize] & !own;
                while targets != 0 {
                    let to = targets.trailing_zeros() as u8;
                    targets &= targets - 1;
                    push_if_legal(position, Move::new(from, to), &mut moves);
                }
                castle_moves(position, side, from, &mut moves);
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
/// move no piece of that kind can make, or a move that leaves the mover's king
/// attacked.
pub fn is_legal(position: &Position, mv: Move) -> bool {
    if mv.from >= SQUARES as u8 || mv.to >= SQUARES as u8 || mv.from == mv.to {
        return false;
    }
    let Some((colour, piece)) = position.piece_at(mv.from) else {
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
    // A promotion is only possible on the far rank, and only for a pawn.
    let reaches_last_rank = if colour == WHITE {
        rank_of(mv.to) == 7
    } else {
        rank_of(mv.to) == 0
    };
    if piece == Piece::Pawn {
        if mv.promotion != Promotion::None && !reaches_last_rank {
            return false;
        }
        if reaches_last_rank && mv.promotion == Promotion::None {
            return false;
        }
    } else if mv.promotion != Promotion::None {
        return false;
    }
    legal_moves(position).contains(&mv)
}

/// Count the leaf nodes at `depth` plies, legal moves only (GME-11).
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

/// Find the legal move encoded by `(from, to, promotion)`.
pub fn find_move(position: &Position, from: u8, to: u8, promotion: Promotion) -> Option<Move> {
    let wanted = Move {
        from,
        to,
        promotion,
    };
    legal_moves(position)
        .into_iter()
        .find(|candidate| *candidate == wanted)
}

/// The CHS-3 payload of `mv`: `[0, from, to, promotion]`.
pub fn encode_move(mv: Move) -> [u8; 4] {
    [0, mv.from, mv.to, mv.promotion.code()]
}

/// Read a CHS-3 move payload back. `None` for any other shape.
pub fn decode_move(payload: &[u8]) -> Option<Move> {
    match payload {
        [0, from, to, code] => Some(Move {
            from: *from,
            to: *to,
            promotion: Promotion::from_code(*code)?,
        }),
        _ => None,
    }
}

/// Add `mv` when playing it leaves the mover's king safe.
fn push_if_legal(position: &Position, mv: Move, moves: &mut Vec<Move>) {
    let side = position.side_to_move();
    let mut next = *position;
    next.play(mv);
    // A king move carries the king to its new square, so the check has to look
    // for the king in the resulting position, not on the square it left.
    let Some(king) = next.king_square(side) else {
        return;
    };
    // After `play` the side to move is the opponent, which is exactly the side
    // that would have to attack the king.
    if !next.is_attacked(king, next.side_to_move()) {
        moves.push(mv);
    }
}

/// Pawn pushes, double pushes, captures, en passant and promotions (CHS-1).
fn pawn_moves(position: &Position, from: u8, side: u8, theirs: u64, moves: &mut Vec<Move>) {
    let rank = rank_of(from);
    let file = file_of(from);
    let (forward, start_rank, last_rank) = if side == WHITE {
        (8i8, 1u8, 7u8)
    } else {
        (-8i8, 6u8, 0u8)
    };
    let occupied = position.occupied();

    let one = (i16::from(from) + i16::from(forward)) as u8;
    if one < SQUARES as u8 && occupied & (1u64 << one) == 0 {
        push_pawn(position, from, one, last_rank, moves);
        if rank == start_rank {
            let two = (i16::from(one) + i16::from(forward)) as u8;
            if occupied & (1u64 << two) == 0 {
                push_if_legal(position, Move::new(from, two), moves);
            }
        }
    }

    for file_step in [-1i8, 1i8] {
        let target_file = file as i8 + file_step;
        if !(0..8).contains(&target_file) {
            continue;
        }
        let target_rank = rank as i8 + if side == WHITE { 1 } else { -1 };
        if !(0..8).contains(&target_rank) {
            continue;
        }
        let to = make_square(target_file as u8, target_rank as u8);
        if theirs & (1u64 << to) != 0 {
            push_pawn(position, from, to, last_rank, moves);
        } else if position.en_passant() == Some(to) {
            push_if_legal(position, Move::new(from, to), moves);
        }
    }
}

/// Add a pawn move, expanding promotions on the far rank (CHS-3).
fn push_pawn(position: &Position, from: u8, to: u8, last_rank: u8, moves: &mut Vec<Move>) {
    if rank_of(to) == last_rank {
        for promotion in PROMOTIONS {
            push_if_legal(
                position,
                Move {
                    from,
                    to,
                    promotion,
                },
                moves,
            );
        }
    } else {
        push_if_legal(position, Move::new(from, to), moves);
    }
}

/// Castling: a king move of two squares (CHS-3, CHS-1).
///
/// The right must still exist, the squares between king and rook must be empty,
/// and the king may not start in, pass through, or land on an attacked square.
fn castle_moves(position: &Position, side: u8, from: u8, moves: &mut Vec<Move>) {
    let (king_home, king_side, queen_side, enemy) = if side == WHITE {
        (4u8, WHITE_KING_SIDE, WHITE_QUEEN_SIDE, BLACK)
    } else {
        (60u8, BLACK_KING_SIDE, BLACK_QUEEN_SIDE, WHITE)
    };
    if from != king_home || position.is_attacked(king_home, enemy) {
        return;
    }
    let rank = rank_of(king_home);
    let occupied = position.occupied();
    let rights = position.castling_rights();

    if rights & king_side != 0 {
        let f = make_square(5, rank);
        let g = make_square(6, rank);
        if occupied & ((1u64 << f) | (1u64 << g)) == 0
            && !position.is_attacked(f, enemy)
            && !position.is_attacked(g, enemy)
            && leaves_king_safe(position, king_home, g)
        {
            moves.push(Move::new(king_home, g));
        }
    }

    if rights & queen_side != 0 {
        let b = make_square(1, rank);
        let c = make_square(2, rank);
        let d = make_square(3, rank);
        if occupied & ((1u64 << b) | (1u64 << c) | (1u64 << d)) == 0
            && !position.is_attacked(d, enemy)
            && !position.is_attacked(c, enemy)
            && leaves_king_safe(position, king_home, c)
        {
            moves.push(Move::new(king_home, c));
        }
    }
}

/// Would a king move from `from` to `to` leave the king unattacked?
fn leaves_king_safe(position: &Position, from: u8, to: u8) -> bool {
    let mut next = *position;
    next.play(Move::new(from, to));
    !next.is_attacked(to, next.side_to_move())
}
