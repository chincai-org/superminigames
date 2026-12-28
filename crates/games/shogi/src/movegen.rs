//! Legal move generation for Shogi (SHG-1, SHG-3).

use crate::state::{GOTE, Move, PieceKind, Position, SENTE, SQUARES, attacks};

/// Every legal move for the side to move, in stable square and kind order.
pub fn legal_moves(position: &Position) -> Vec<Move> {
    legal_moves_inner(position, true)
}

fn legal_moves_inner(position: &Position, enforce_uchifuzume: bool) -> Vec<Move> {
    let side = position.side_to_move();
    let mut moves = Vec::with_capacity(96);
    for from in 0..SQUARES as u8 {
        let Some(piece) = position.piece_at(from).filter(|p| p.owner == side) else {
            continue;
        };
        for to in 0..SQUARES as u8 {
            if position
                .piece_at(to)
                .is_some_and(|target| target.owner == side || target.kind == PieceKind::King)
            {
                continue;
            }
            if !attacks(position, from, to, piece) {
                continue;
            }
            let can_promote = piece.kind.promotable()
                && !piece.promoted
                && (in_promotion_zone(side, from) || in_promotion_zone(side, to));
            let mandatory = !piece.promoted && must_promote(piece.kind, side, to);
            if can_promote {
                push_if_legal(
                    position,
                    Move::with_promotion(from, to, true),
                    enforce_uchifuzume,
                    &mut moves,
                );
            }
            if !mandatory {
                push_if_legal(
                    position,
                    Move::new(from, to),
                    enforce_uchifuzume,
                    &mut moves,
                );
            }
        }
    }
    for kind in [
        PieceKind::Pawn,
        PieceKind::Lance,
        PieceKind::Knight,
        PieceKind::Silver,
        PieceKind::Gold,
        PieceKind::Bishop,
        PieceKind::Rook,
    ] {
        if position.hand_count(side, kind) == 0 {
            continue;
        }
        for to in 0..SQUARES as u8 {
            if position.piece_at(to).is_some() || must_promote(kind, side, to) {
                continue;
            }
            if kind == PieceKind::Pawn && has_unpromoted_pawn_on_file(position, side, to % 9) {
                continue;
            }
            push_if_legal(
                position,
                Move::drop(kind, to),
                enforce_uchifuzume,
                &mut moves,
            );
        }
    }
    moves
}

/// Test whether `mv` is legal, including king safety and drop restrictions.
pub fn is_legal(position: &Position, mv: Move) -> bool {
    legal_moves(position).contains(&mv)
}

/// Count leaf nodes after `depth` plies (GME-11).
pub fn perft(position: &Position, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    let moves = legal_moves(position);
    if depth == 1 {
        return u64::try_from(moves.len()).unwrap_or(u64::MAX);
    }
    moves.into_iter().fold(0u64, |nodes, mv| {
        let mut next = *position;
        next.play(mv);
        nodes.saturating_add(perft(&next, depth - 1))
    })
}

/// Return the legal move matching the action fields.
pub fn find_move(position: &Position, mv: Move) -> Option<Move> {
    legal_moves(position)
        .into_iter()
        .find(|candidate| *candidate == mv)
}

fn push_if_legal(position: &Position, mv: Move, enforce_uchifuzume: bool, moves: &mut Vec<Move>) {
    let side = position.side_to_move();
    let mut next = *position;
    next.play(mv);
    if next.in_check(side) {
        return;
    }
    if enforce_uchifuzume
        && mv.drop == Some(PieceKind::Pawn)
        && next.in_check(next.side_to_move())
        && legal_moves_inner(&next, true).is_empty()
    {
        return;
    }
    moves.push(mv);
}

fn in_promotion_zone(side: u8, square: u8) -> bool {
    let rank = square / 9;
    if side == SENTE { rank <= 2 } else { rank >= 6 }
}

fn must_promote(kind: PieceKind, side: u8, square: u8) -> bool {
    let rank = square / 9;
    match (kind, side) {
        (PieceKind::Pawn | PieceKind::Lance, SENTE) => rank == 0,
        (PieceKind::Pawn | PieceKind::Lance, GOTE) => rank == 8,
        (PieceKind::Knight, SENTE) => rank <= 1,
        (PieceKind::Knight, GOTE) => rank >= 7,
        _ => false,
    }
}

fn has_unpromoted_pawn_on_file(position: &Position, side: u8, file: u8) -> bool {
    (0..9).any(|rank| {
        position.piece_at(rank * 9 + file).is_some_and(|piece| {
            piece.owner == side && piece.kind == PieceKind::Pawn && !piece.promoted
        })
    })
}
