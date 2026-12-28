//! Legal-turn generation (CHK-1, CHK-3, §6).
//!
//! Capture is compulsory and a multiple jump must be finished by the same
//! piece, but there is no maximum-capture rule: every legal capture sequence is
//! offered, not only the longest (CHK-1, §4.3). Captured pieces leave the board
//! when the sequence ends, so while the sequence is searched their squares are
//! still occupied and the same piece cannot be jumped twice (§4.4, §4.5).

use crate::state::{
    DIAGONAL, FORWARD, KING_ROW, Piece, Position, Turn, column_of, row_of, square_at,
};

/// The steps `piece` may take, indexed by seat for men: Red advances towards
/// the higher rows, White towards the lower ones (CHK-1, §3.2, §3.4).
fn steps(piece: Piece, seat: u8) -> &'static [(i8, i8)] {
    match piece {
        Piece::Man => &FORWARD[usize::from(seat == crate::state::WHITE)],
        Piece::King => &DIAGONAL,
    }
}

/// Every legal turn for the player to move, captures first (CHK-1, §6).
///
/// An ordinary move is offered only when no capture exists anywhere on the
/// board (§4.2); a capture chain is offered only when it is complete (§4.4).
pub fn legal_turns(position: &Position) -> Vec<Turn> {
    let seat = position.side_to_move();
    let mut captures = Vec::new();
    let mut board = position.occupied_by(seat);
    while board != 0 {
        let square = board.trailing_zeros() as u8;
        board &= board - 1;
        let Some((_, piece)) = position.piece_at(square) else {
            continue;
        };
        // The moving piece leaves its square before the first jump, and no
        // landing can be the square it stands on, so clearing the start square
        // once describes the whole chain (§4.5).
        let blockers = position.occupied() & !(1u32 << square);
        let mut path = Vec::new();
        extend(
            position,
            blockers,
            seat,
            piece,
            square,
            square,
            0,
            &mut path,
            &mut captures,
        );
    }
    if !captures.is_empty() {
        return captures;
    }

    let mut turns = Vec::new();
    let mut board = position.occupied_by(seat);
    while board != 0 {
        let square = board.trailing_zeros() as u8;
        board &= board - 1;
        let Some((_, piece)) = position.piece_at(square) else {
            continue;
        };
        let (row, column) = (row_of(square) as i8, column_of(square) as i8);
        for (row_step, column_step) in steps(piece, seat) {
            let Some(to) = square_at(row + row_step, column + column_step) else {
                continue;
            };
            if position.is_empty(to) {
                turns.push(Turn {
                    from: square,
                    landings: vec![to],
                });
            }
        }
    }
    turns
}

/// Search every jump that continues the chain from `square`, and return how
/// many complete sequences were found (§4.4).
///
/// `blockers` is the board as the sequence sees it: the moving piece has already
/// left `from`, and pieces captured earlier in the sequence still stand.
/// `captured` marks the squares jumped over so far, so none is jumped twice.
#[allow(clippy::too_many_arguments)]
fn extend(
    position: &Position,
    blockers: u32,
    seat: u8,
    piece: Piece,
    from: u8,
    square: u8,
    captured: u32,
    path: &mut Vec<u8>,
    turns: &mut Vec<Turn>,
) -> usize {
    let (row, column) = (row_of(square) as i8, column_of(square) as i8);
    let mut found = 0;
    for (row_step, column_step) in steps(piece, seat) {
        let over = square_at(row + row_step, column + column_step);
        let land = square_at(row + 2 * row_step, column + 2 * column_step);
        let (Some(over), Some(land)) = (over, land) else {
            continue;
        };
        if blockers & (1u32 << over) == 0 || captured & (1u32 << over) != 0 {
            continue;
        }
        match position.piece_at(over) {
            Some((owner, _)) if owner != seat => {}
            _ => continue,
        }
        if blockers & (1u32 << land) != 0 {
            continue;
        }

        path.push(land);
        // A man crowned by a jump ends its turn there, even when more jumps
        // would be available (§4.4, §5.2).
        let crowned = piece == Piece::Man && row_of(land) == KING_ROW[usize::from(seat)];
        let deeper = if crowned {
            0
        } else {
            extend(
                position,
                blockers,
                seat,
                piece,
                from,
                land,
                captured | (1u32 << over),
                path,
                turns,
            )
        };
        if deeper == 0 {
            turns.push(Turn {
                from,
                landings: path.clone(),
            });
            found += 1;
        } else {
            found += deeper;
        }
        path.pop();
    }
    found
}

/// Is `turn` one of the legal turns in this position (CHK-1, §6)?
pub fn is_legal(position: &Position, turn: &Turn) -> bool {
    legal_turns(position).iter().any(|legal| legal == turn)
}

/// The published node counts for the standard start position (GME-11, §10).
///
/// This is the reference suite's yardstick: the number of legal turns after
/// `depth` plies. Duplicate capture routes are counted as separate turns, as
/// the published generator counts them (§10.1).
pub fn perft(position: &Position, depth: u32) -> u64 {
    if depth == 0 {
        return 1;
    }
    let turns = legal_turns(position);
    if depth == 1 {
        return turns.len() as u64;
    }
    turns
        .iter()
        .map(|turn| {
            let mut next = *position;
            next.play(turn);
            perft(&next, depth - 1)
        })
        .sum()
}
