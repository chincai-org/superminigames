//! The checkers board (CHK-1, CHK-3).
//!
//! Squares are numbered as CHK-3 asks: the 32 dark squares, row by row from the
//! first mover's back row and within a row from the first mover's right to
//! left. Red's pieces therefore sit on the low indices and advance towards row
//! 7, White's on the high indices and advance towards row 0.

/// The first mover (CHK-3, GME-3).
pub const RED: u8 = 0;
/// The second mover (CHK-3).
pub const WHITE: u8 = 1;
/// The 8 rows and 4 dark squares per row of the board (CHK-3).
pub const ROWS: usize = 8;
/// The 32 playable squares (CHK-3).
pub const SQUARES: usize = 32;
/// The highest square index (CHK-3).
pub const LAST_SQUARE: u8 = 31;

/// The row each seat's men are crowned on (CHK-1, §5).
pub const KING_ROW: [u8; 2] = [7, 0];

/// A piece without its owner (CHK-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    /// Moves and captures one square diagonally forward, and is crowned on the
    /// far row (CHK-1, §3.2).
    Man,
    /// Moves and captures one square diagonally in any direction; short kings
    /// do not slide (CHK-1, §3.3).
    King,
}

/// The four diagonal steps of the 8x8 board, as (row, column) steps.
pub const DIAGONAL: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];

/// The two diagonal steps each seat's men may take, indexed by seat: Red
/// advances towards the higher rows, White towards the lower ones (CHK-1,
/// §3.2).
pub const FORWARD: [[(i8, i8); 2]; 2] = [[(1, 1), (1, -1)], [(-1, 1), (-1, -1)]];

/// The board row of `square`, 0 on Red's back row (CHK-3).
pub fn row_of(square: u8) -> u8 {
    square / 4
}

/// The 8x8 board column of `square`, 0 on Red's right (CHK-3).
pub fn column_of(square: u8) -> u8 {
    2 * (square % 4) + (square / 4) % 2
}

/// The square at `row` and `column`, if that pair is one of the 32 dark
/// squares (CHK-3).
pub fn square_at(row: i8, column: i8) -> Option<u8> {
    if !(0..8).contains(&row) || !(0..8).contains(&column) || (row + column) % 2 != 0 {
        return None;
    }
    u8::try_from(row * 4 + column / 2).ok()
}

/// The square a jump from `from` to `to` passes over, when the two are a jump
/// apart (CHK-3, §6.1).
pub fn jumped_square(from: u8, to: u8) -> Option<u8> {
    let (from_row, from_column) = (row_of(from) as i8, column_of(from) as i8);
    let (to_row, to_column) = (row_of(to) as i8, column_of(to) as i8);
    if (to_row - from_row).abs() != 2 || (to_column - from_column).abs() != 2 {
        return None;
    }
    square_at((from_row + to_row) / 2, (from_column + to_column) / 2)
}

/// Whether `to` is two rows away from `from`, so the step between them is a
/// jump rather than an ordinary move (CHK-3, §4.1).
pub fn is_jump(from: u8, to: u8) -> bool {
    row_of(from).abs_diff(row_of(to)) == 2
}

/// One turn: the square the piece starts on, then every landing square in
/// order (CHK-3, §6.1).
///
/// The squares jumped over are not sent; they follow from the path
/// ([`jumped_square`]), which is what CHK-3's `[0, n, sq_1, ..., sq_n]` payload
/// carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The square the moving piece leaves.
    pub from: u8,
    /// Every landing square, one entry per ordinary move or jump.
    pub landings: Vec<u8>,
}

impl Turn {
    /// How many pieces this turn captures (§4.1).
    pub fn captures(&self) -> usize {
        let mut previous = self.from;
        let mut count = 0;
        for landing in &self.landings {
            if is_jump(previous, *landing) {
                count += 1;
            }
            previous = *landing;
        }
        count
    }

    /// The square the moving piece ends on.
    pub fn to(&self) -> u8 {
        self.landings.last().copied().unwrap_or(self.from)
    }
}

/// A checkers position (CHK-1, CHK-3).
///
/// The board is four bitboards, so copying a position and applying a turn
/// allocate nothing and a repetition key is cheap to fold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// Uncrowned men, indexed by seat.
    men: [u32; 2],
    /// Kings, indexed by seat.
    kings: [u32; 2],
    side: u8,
}

impl Position {
    /// The standard starting position: Red on squares 0 to 11, White on 20 to
    /// 31, Red to move (CHK-3, §2.4).
    pub fn start() -> Self {
        Self {
            men: [0x0000_0fff, 0xfff0_0000],
            kings: [0, 0],
            side: RED,
        }
    }

    /// A board with no pieces, Red to move.
    pub fn empty() -> Self {
        Self {
            men: [0, 0],
            kings: [0, 0],
            side: RED,
        }
    }

    /// The seat to move, [`RED`] or [`WHITE`] (CHK-3).
    pub fn side_to_move(&self) -> u8 {
        self.side
    }

    /// Hand the turn to `seat`, so the reference suites can set up a position
    /// (§11).
    pub fn set_side_to_move(&mut self, seat: u8) {
        debug_assert!(seat <= WHITE, "seat {seat} is not a player");
        if seat <= WHITE {
            self.side = seat;
        }
    }

    /// The piece on `square`, with its owner, if the square is occupied
    /// (CHK-3).
    pub fn piece_at(&self, square: u8) -> Option<(u8, Piece)> {
        if square > LAST_SQUARE {
            return None;
        }
        let bit = 1u32 << square;
        for seat in [RED, WHITE] {
            if self.men[seat as usize] & bit != 0 {
                return Some((seat, Piece::Man));
            }
            if self.kings[seat as usize] & bit != 0 {
                return Some((seat, Piece::King));
            }
        }
        None
    }

    /// Whether `square` holds no piece.
    pub fn is_empty(&self, square: u8) -> bool {
        self.piece_at(square).is_none()
    }

    /// `seat`'s men (CHK-1).
    pub fn men(&self, seat: u8) -> u32 {
        self.men[usize::from(seat == WHITE)]
    }

    /// `seat`'s kings (CHK-1).
    pub fn kings(&self, seat: u8) -> u32 {
        self.kings[usize::from(seat == WHITE)]
    }

    /// Every square `seat` occupies.
    pub fn occupied_by(&self, seat: u8) -> u32 {
        self.men(seat) | self.kings(seat)
    }

    /// Every occupied square.
    pub fn occupied(&self) -> u32 {
        self.occupied_by(RED) | self.occupied_by(WHITE)
    }

    /// How many pieces `seat` still has.
    pub fn count(&self, seat: u8) -> u32 {
        self.occupied_by(seat).count_ones()
    }

    /// Put `seat`'s `piece` on `square`, replacing whatever stands there.
    ///
    /// This exists so a reference position can be written down in a test; a
    /// game never builds a board from the wire.
    pub fn set_piece(&mut self, seat: u8, piece: Piece, square: u8) {
        debug_assert!(square <= LAST_SQUARE, "square {square} is off the board");
        debug_assert!(seat <= WHITE, "seat {seat} is not a player");
        if square > LAST_SQUARE || seat > WHITE {
            return;
        }
        self.remove(square);
        let board = match piece {
            Piece::Man => &mut self.men[usize::from(seat == WHITE)],
            Piece::King => &mut self.kings[usize::from(seat == WHITE)],
        };
        *board |= 1u32 << square;
    }

    /// Remove whatever stands on `square`.
    pub fn remove(&mut self, square: u8) {
        if square > LAST_SQUARE {
            return;
        }
        let bit = !(1u32 << square);
        for seat in 0..2 {
            self.men[seat] &= bit;
            self.kings[seat] &= bit;
        }
    }

    /// Apply a legal turn: the piece walks every landing, each jumped piece is
    /// removed, and a man ending on its king-row becomes a king (CHK-1, §5).
    ///
    /// Callers validate first (CHK-1, §6.2). A turn that does not start on the
    /// mover's piece changes nothing.
    pub fn play(&mut self, turn: &Turn) {
        let Some((seat, piece)) = self.piece_at(turn.from) else {
            return;
        };
        if turn.landings.is_empty() {
            return;
        }
        self.remove(turn.from);
        let mut previous = turn.from;
        let mut landed = piece;
        for landing in &turn.landings {
            if let Some(over) = jumped_square(previous, *landing) {
                self.remove(over);
            }
            previous = *landing;
            // A man crowned by a jump cannot move again in the same turn, so
            // the piece only ever changes kind on the last landing (CHK-1).
            landed = if piece == Piece::Man && row_of(previous) == KING_ROW[usize::from(seat)] {
                Piece::King
            } else {
                piece
            };
        }
        self.set_piece(seat, landed, previous);
        self.side = 1 - seat;
    }

    /// A deterministic identity for the placement and the side to move, for the
    /// repetition claim (CHK-2, §7.5).
    ///
    /// CHK-2 compares the owner and the kind of every occupied square and the
    /// side to move, so the draw counters do not take part.
    pub fn repetition_key(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for seat in [RED, WHITE] {
            for (index, mut board) in [self.men(seat), self.kings(seat)].into_iter().enumerate() {
                while board != 0 {
                    let square = board.trailing_zeros();
                    board &= board - 1;
                    hash = mix(hash, (u64::from(seat) << 3) | index as u64);
                    hash = mix(hash, u64::from(square));
                }
            }
        }
        hash = mix(hash, u64::from(self.side));
        // A final avalanche, so a one-byte difference spreads over the word.
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^= hash >> 33;
        hash
    }
}

/// Fold one value into a repetition key (FNV-1a).
fn mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(0x0000_0100_0000_01b3)
}

/// Write a position the way the reference suites read it: 32 characters in
/// square order, `r`/`R` for a Red man/king, `w`/`W` for a White one and `.`
/// for an empty square (§11, GME-11).
impl core::fmt::Display for Position {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for square in 0..SQUARES as u8 {
            let symbol = match self.piece_at(square) {
                Some((RED, Piece::Man)) => 'r',
                Some((RED, Piece::King)) => 'R',
                Some((_, Piece::Man)) => 'w',
                Some((_, Piece::King)) => 'W',
                None => '.',
            };
            formatter.write_str(&symbol.to_string())?;
        }
        Ok(())
    }
}
