//! The chess position: squares, pieces, FEN and attack queries (CHS-1, CHS-3).
//!
//! Squares are numbered 0 to 63 with a1 = 0, b1 = 1, ..., h8 = 63 (CHS-3). The
//! board is eight bitboards, one per piece and colour, so a position is `Copy`
//! and applying a move never allocates (PERF-4).

/// White, the first mover (GME-3, CHS-3).
pub const WHITE: u8 = 0;
/// Black.
pub const BLACK: u8 = 1;
/// Squares on the board.
pub const SQUARES: usize = 64;

/// Every square on the a-file.
pub const FILE_A: u64 = 0x0101_0101_0101_0101;
/// Every square on the h-file.
pub const FILE_H: u64 = 0x8080_8080_8080_8080;

/// A piece kind, without colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    Pawn,
    Knight,
    Bishop,
    Rook,
    Queen,
    King,
}

impl Piece {
    /// Index into [`Position`]'s piece tables.
    const fn index(self) -> usize {
        match self {
            Piece::Pawn => 0,
            Piece::Knight => 1,
            Piece::Bishop => 2,
            Piece::Rook => 3,
            Piece::Queen => 4,
            Piece::King => 5,
        }
    }

    /// The piece `index` names, if any.
    const fn from_index(index: usize) -> Option<Piece> {
        match index {
            0 => Some(Piece::Pawn),
            1 => Some(Piece::Knight),
            2 => Some(Piece::Bishop),
            3 => Some(Piece::Rook),
            4 => Some(Piece::Queen),
            5 => Some(Piece::King),
            _ => None,
        }
    }
}

/// The promotion a move carries (CHS-3: 0 none, 1 knight, 2 bishop, 3 rook,
/// 4 queen).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Promotion {
    #[default]
    None,
    Knight,
    Bishop,
    Rook,
    Queen,
}

impl Promotion {
    /// The CHS-3 payload code.
    pub fn code(self) -> u8 {
        match self {
            Promotion::None => 0,
            Promotion::Knight => 1,
            Promotion::Bishop => 2,
            Promotion::Rook => 3,
            Promotion::Queen => 4,
        }
    }

    /// The piece `code` names, or `None` for an unknown code.
    pub fn from_code(code: u8) -> Option<Promotion> {
        match code {
            0 => Some(Promotion::None),
            1 => Some(Promotion::Knight),
            2 => Some(Promotion::Bishop),
            3 => Some(Promotion::Rook),
            4 => Some(Promotion::Queen),
            _ => None,
        }
    }

    /// The piece a promotion produces; `None` for [`Promotion::None`].
    pub fn piece(self) -> Option<Piece> {
        match self {
            Promotion::None => None,
            Promotion::Knight => Some(Piece::Knight),
            Promotion::Bishop => Some(Piece::Bishop),
            Promotion::Rook => Some(Piece::Rook),
            Promotion::Queen => Some(Piece::Queen),
        }
    }
}

/// One move. Castling is a king move of two squares (CHS-3); the rook and the
/// castling right are moved by [`Position::play`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: u8,
    pub to: u8,
    pub promotion: Promotion,
}

impl Move {
    /// A move with no promotion.
    pub fn new(from: u8, to: u8) -> Self {
        Self {
            from,
            to,
            promotion: Promotion::None,
        }
    }
}

/// Castling rights: white may castle kingside (CHS-1).
pub const WHITE_KING_SIDE: u8 = 1;
/// Castling rights: white may castle queenside.
pub const WHITE_QUEEN_SIDE: u8 = 2;
/// Castling rights: black may castle kingside.
pub const BLACK_KING_SIDE: u8 = 4;
/// Castling rights: black may castle queenside.
pub const BLACK_QUEEN_SIDE: u8 = 8;

/// A board description that could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FenError;

impl core::fmt::Display for FenError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("the position description is not a valid FEN")
    }
}

impl core::error::Error for FenError {}

/// The file of `square`, 0 for the a-file.
pub fn file_of(square: u8) -> u8 {
    square & 7
}

/// The rank of `square`, 0 for rank 1.
pub fn rank_of(square: u8) -> u8 {
    square >> 3
}

/// The square at `file` and `rank`.
pub fn make_square(file: u8, rank: u8) -> u8 {
    (rank << 3) | file
}

/// The squares a knight on `square` reaches.
pub const KNIGHT_ATTACKS: [u64; SQUARES] = leap_table([
    (1, 2),
    (2, 1),
    (2, -1),
    (1, -2),
    (-1, -2),
    (-2, -1),
    (-2, 1),
    (-1, 2),
]);

/// The squares a king on `square` reaches.
pub const KING_ATTACKS: [u64; SQUARES] = leap_table([
    (0, 1),
    (1, 1),
    (1, 0),
    (1, -1),
    (0, -1),
    (-1, -1),
    (-1, 0),
    (-1, 1),
]);

/// The four orthogonal directions, as (file, rank) steps.
pub const ROOK_DIRS: [(i8, i8); 4] = [(0, 1), (1, 0), (0, -1), (-1, 0)];

/// The four diagonal directions, as (file, rank) steps.
pub const BISHOP_DIRS: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, -1), (-1, 1)];

/// Build a leap table in a `const` context, so nothing is computed at startup.
const fn leap_table(steps: [(i8, i8); 8]) -> [u64; SQUARES] {
    let mut table = [0u64; SQUARES];
    let mut square = 0usize;
    while square < SQUARES {
        let file = (square % 8) as i8;
        let rank = (square / 8) as i8;
        let mut step = 0;
        while step < steps.len() {
            let to_file = file + steps[step].0;
            let to_rank = rank + steps[step].1;
            if to_file >= 0 && to_file < 8 && to_rank >= 0 && to_rank < 8 {
                table[square] |= 1u64 << (to_rank as usize * 8 + to_file as usize);
            }
            step += 1;
        }
        square += 1;
    }
    table
}

/// The squares `pawns` of `colour` attack.
pub fn pawn_attacks(pawns: u64, colour: u8) -> u64 {
    if colour == WHITE {
        ((pawns & !FILE_A) << 7) | ((pawns & !FILE_H) << 9)
    } else {
        ((pawns & !FILE_H) >> 7) | ((pawns & !FILE_A) >> 9)
    }
}

/// A chess position (CHS-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pieces: [[u64; 6]; 2],
    side: u8,
    castling: u8,
    en_passant: Option<u8>,
    halfmove_clock: u16,
    fullmove_number: u32,
}

impl Position {
    /// The standard starting position (CHS-3).
    pub fn start() -> Self {
        let mut position = Self {
            pieces: [[0; 6]; 2],
            side: WHITE,
            castling: WHITE_KING_SIDE | WHITE_QUEEN_SIDE | BLACK_KING_SIDE | BLACK_QUEEN_SIDE,
            en_passant: None,
            halfmove_clock: 0,
            fullmove_number: 1,
        };
        position.set_piece(WHITE, Piece::Rook, make_square(0, 0));
        position.set_piece(WHITE, Piece::Knight, make_square(1, 0));
        position.set_piece(WHITE, Piece::Bishop, make_square(2, 0));
        position.set_piece(WHITE, Piece::Queen, make_square(3, 0));
        position.set_piece(WHITE, Piece::King, make_square(4, 0));
        position.set_piece(WHITE, Piece::Bishop, make_square(5, 0));
        position.set_piece(WHITE, Piece::Knight, make_square(6, 0));
        position.set_piece(WHITE, Piece::Rook, make_square(7, 0));
        for file in 0..8 {
            position.set_piece(WHITE, Piece::Pawn, make_square(file, 1));
        }
        position.set_piece(BLACK, Piece::Rook, make_square(0, 7));
        position.set_piece(BLACK, Piece::Knight, make_square(1, 7));
        position.set_piece(BLACK, Piece::Bishop, make_square(2, 7));
        position.set_piece(BLACK, Piece::Queen, make_square(3, 7));
        position.set_piece(BLACK, Piece::King, make_square(4, 7));
        position.set_piece(BLACK, Piece::Bishop, make_square(5, 7));
        position.set_piece(BLACK, Piece::Knight, make_square(6, 7));
        position.set_piece(BLACK, Piece::Rook, make_square(7, 7));
        for file in 0..8 {
            position.set_piece(BLACK, Piece::Pawn, make_square(file, 6));
        }
        position
    }

    /// Read a position from the six standard FEN fields.
    ///
    /// This exists so the reference test positions and a replay log can be
    /// written down; a game never parses FEN from the wire.
    ///
    /// # Errors
    /// [`FenError`] for any malformed field: a board that is not 8 by 8, an
    /// unknown piece letter, an unparsable halfmove or fullmove number, or a
    /// number of fields other than six.
    pub fn from_fen(fen: &str) -> Result<Self, FenError> {
        let mut fields = fen.split_whitespace();
        let board = fields.next().ok_or(FenError)?;
        let side = fields.next().ok_or(FenError)?;
        let castling = fields.next().ok_or(FenError)?;
        let en_passant = fields.next().ok_or(FenError)?;
        let halfmove = fields.next().ok_or(FenError)?;
        let fullmove = fields.next().ok_or(FenError)?;
        if fields.next().is_some() {
            return Err(FenError);
        }

        let mut position = Self {
            pieces: [[0; 6]; 2],
            side: match side {
                "w" => WHITE,
                "b" => BLACK,
                _ => return Err(FenError),
            },
            castling: 0,
            en_passant: None,
            halfmove_clock: halfmove.parse().map_err(|_| FenError)?,
            fullmove_number: fullmove.parse().map_err(|_| FenError)?,
        };
        if position.fullmove_number == 0 {
            return Err(FenError);
        }

        let ranks: Vec<&str> = board.split('/').collect();
        if ranks.len() != 8 {
            return Err(FenError);
        }
        for (index, row) in ranks.iter().enumerate() {
            let rank = 7 - index as u8;
            let mut file = 0u8;
            for symbol in row.chars() {
                if let Some(skip) = symbol.to_digit(10) {
                    file = file.checked_add(skip as u8).ok_or(FenError)?;
                    continue;
                }
                if file >= 8 {
                    return Err(FenError);
                }
                let (colour, piece) = match symbol {
                    'P' => (WHITE, Piece::Pawn),
                    'N' => (WHITE, Piece::Knight),
                    'B' => (WHITE, Piece::Bishop),
                    'R' => (WHITE, Piece::Rook),
                    'Q' => (WHITE, Piece::Queen),
                    'K' => (WHITE, Piece::King),
                    'p' => (BLACK, Piece::Pawn),
                    'n' => (BLACK, Piece::Knight),
                    'b' => (BLACK, Piece::Bishop),
                    'r' => (BLACK, Piece::Rook),
                    'q' => (BLACK, Piece::Queen),
                    'k' => (BLACK, Piece::King),
                    _ => return Err(FenError),
                };
                position.set_piece(colour, piece, make_square(file, rank));
                file += 1;
            }
            if file != 8 {
                return Err(FenError);
            }
        }

        if castling != "-" {
            for right in castling.chars() {
                let flag = match right {
                    'K' => WHITE_KING_SIDE,
                    'Q' => WHITE_QUEEN_SIDE,
                    'k' => BLACK_KING_SIDE,
                    'q' => BLACK_QUEEN_SIDE,
                    _ => return Err(FenError),
                };
                position.castling |= flag;
            }
        }

        if en_passant != "-" {
            let bytes = en_passant.as_bytes();
            if bytes.len() != 2 {
                return Err(FenError);
            }
            let file = match bytes[0] {
                byte @ b'a'..=b'h' => byte - b'a',
                _ => return Err(FenError),
            };
            let rank = match bytes[1] {
                byte @ b'1'..=b'8' => byte - b'1',
                _ => return Err(FenError),
            };
            position.en_passant = Some(make_square(file, rank));
        }

        Ok(position)
    }

    /// The six fields of this position, for test diagnostics.
    pub fn to_fen(&self) -> String {
        let mut board = String::new();
        for rank in (0..8).rev() {
            let mut empty = 0u8;
            for file in 0..8 {
                let square = make_square(file, rank);
                match self.piece_at(square) {
                    Some((colour, piece)) => {
                        if empty > 0 {
                            board.push(char::from(b'0' + empty));
                            empty = 0;
                        }
                        board.push(symbol(colour, piece));
                    }
                    None => empty += 1,
                }
            }
            if empty > 0 {
                board.push(char::from(b'0' + empty));
            }
            if rank > 0 {
                board.push('/');
            }
        }

        let mut castling = String::new();
        if self.castling & WHITE_KING_SIDE != 0 {
            castling.push('K');
        }
        if self.castling & WHITE_QUEEN_SIDE != 0 {
            castling.push('Q');
        }
        if self.castling & BLACK_KING_SIDE != 0 {
            castling.push('k');
        }
        if self.castling & BLACK_QUEEN_SIDE != 0 {
            castling.push('q');
        }
        if castling.is_empty() {
            castling.push('-');
        }

        let en_passant = match self.en_passant {
            Some(square) => {
                let mut text = String::new();
                text.push(char::from(b'a' + file_of(square)));
                text.push(char::from(b'1' + rank_of(square)));
                text
            }
            None => "-".to_string(),
        };

        format!(
            "{board} {} {castling} {en_passant} {} {}",
            if self.side == WHITE { "w" } else { "b" },
            self.halfmove_clock,
            self.fullmove_number
        )
    }

    /// Place `piece` of `colour` on `square`.
    fn set_piece(&mut self, colour: u8, piece: Piece, square: u8) {
        self.pieces[colour as usize][piece.index()] |= 1u64 << square;
    }

    /// Remove whatever stands on `square`, returning it.
    fn take_piece(&mut self, square: u8) -> Option<(u8, Piece)> {
        let taken = self.piece_at(square)?;
        self.pieces[taken.0 as usize][taken.1.index()] &= !(1u64 << square);
        Some(taken)
    }

    /// The side to move ([`WHITE`] or [`BLACK`]).
    pub fn side_to_move(&self) -> u8 {
        self.side
    }

    /// The piece on `square`, if any.
    pub fn piece_at(&self, square: u8) -> Option<(u8, Piece)> {
        if square >= SQUARES as u8 {
            return None;
        }
        let bit = 1u64 << square;
        for colour in [WHITE, BLACK] {
            for (index, board) in self.pieces[colour as usize].iter().enumerate() {
                if board & bit != 0 {
                    return Piece::from_index(index).map(|piece| (colour, piece));
                }
            }
        }
        None
    }

    /// The squares `piece` of `colour` stands on.
    pub fn pieces(&self, colour: u8, piece: Piece) -> u64 {
        self.pieces[colour as usize][piece.index()]
    }

    /// Every square `colour` occupies.
    pub fn occupied_by(&self, colour: u8) -> u64 {
        self.pieces[colour as usize]
            .iter()
            .fold(0u64, |occupancy, board| occupancy | board)
    }

    /// Every occupied square.
    pub fn occupied(&self) -> u64 {
        self.occupied_by(WHITE) | self.occupied_by(BLACK)
    }

    /// The castling rights still available (the `WHITE_*`/`BLACK_*` flags).
    pub fn castling_rights(&self) -> u8 {
        self.castling
    }

    /// The en-passant target square, when the previous move offered one.
    pub fn en_passant(&self) -> Option<u8> {
        self.en_passant
    }

    /// Plies since the last capture or pawn move (CHS-2).
    pub fn halfmove_clock(&self) -> u16 {
        self.halfmove_clock
    }

    /// The move number, starting at 1.
    pub fn fullmove_number(&self) -> u32 {
        self.fullmove_number
    }

    /// The square of `colour`'s king, if it is on the board.
    pub fn king_square(&self, colour: u8) -> Option<u8> {
        let kings = self.pieces[colour as usize][Piece::King.index()];
        if kings == 0 {
            None
        } else {
            Some(kings.trailing_zeros() as u8)
        }
    }

    /// Every square reached from `square` along `directions`, stopping at the
    /// first occupied square (which is included, so a caller can test a capture
    /// and `is_attacked` can test a slider).
    pub fn sliding(&self, square: u8, directions: &[(i8, i8); 4]) -> u64 {
        let occupied = self.occupied();
        let mut targets = 0u64;
        let from_file = file_of(square) as i8;
        let from_rank = rank_of(square) as i8;
        for (file_step, rank_step) in *directions {
            let mut file = from_file + file_step;
            let mut rank = from_rank + rank_step;
            while (0..8).contains(&file) && (0..8).contains(&rank) {
                let target = make_square(file as u8, rank as u8);
                targets |= 1u64 << target;
                if occupied & (1u64 << target) != 0 {
                    break;
                }
                file += file_step;
                rank += rank_step;
            }
        }
        targets
    }

    /// Is `square` attacked by any piece of `by`?
    pub fn is_attacked(&self, square: u8, by: u8) -> bool {
        if square >= SQUARES as u8 {
            return false;
        }
        let bit = 1u64 << square;
        let theirs = &self.pieces[by as usize];
        if pawn_attacks(theirs[Piece::Pawn.index()], by) & bit != 0 {
            return true;
        }
        if KNIGHT_ATTACKS[square as usize] & theirs[Piece::Knight.index()] != 0 {
            return true;
        }
        if KING_ATTACKS[square as usize] & theirs[Piece::King.index()] != 0 {
            return true;
        }
        let queens = theirs[Piece::Queen.index()];
        if self.sliding(square, &ROOK_DIRS) & (theirs[Piece::Rook.index()] | queens) != 0 {
            return true;
        }
        if self.sliding(square, &BISHOP_DIRS) & (theirs[Piece::Bishop.index()] | queens) != 0 {
            return true;
        }
        false
    }

    /// Is the side to move in check?
    pub fn is_check(&self) -> bool {
        match self.king_square(self.side) {
            Some(king) => self.is_attacked(king, 1 - self.side),
            None => false,
        }
    }

    /// Apply a legal move.
    ///
    /// Callers (the move generator, the rule layer) validate first; this only
    /// performs the update: promotion, castling rook, en-passant capture,
    /// castling rights, en-passant square and the halfmove clock.
    pub fn play(&mut self, mv: Move) {
        let Some((colour, piece)) = self.piece_at(mv.from) else {
            return;
        };
        let mover = colour;
        let mut capture = self.piece_at(mv.to).is_some();

        // En passant: a pawn arriving on the offered square captures the pawn
        // that passed it, not the square it lands on.
        if piece == Piece::Pawn
            && self.en_passant == Some(mv.to)
            && file_of(mv.from) != file_of(mv.to)
        {
            let behind = if mover == WHITE {
                mv.to.wrapping_sub(8)
            } else {
                mv.to.wrapping_add(8)
            };
            if self.take_piece(behind).is_some() {
                capture = true;
            }
        }

        self.take_piece(mv.to);
        self.pieces[mover as usize][piece.index()] &= !(1u64 << mv.from);
        let landed = mv.promotion.piece().unwrap_or(piece);
        self.set_piece(mover, landed, mv.to);

        // Castling: the king moved two squares, so the rook jumps over it.
        if piece == Piece::King {
            let from_file = file_of(mv.from);
            let to_file = file_of(mv.to);
            if from_file.abs_diff(to_file) == 2 {
                let rank = rank_of(mv.from);
                let (rook_from, rook_to) = if to_file > from_file {
                    (make_square(7, rank), make_square(5, rank))
                } else {
                    (make_square(0, rank), make_square(3, rank))
                };
                if self.take_piece(rook_from).is_some() {
                    self.set_piece(mover, Piece::Rook, rook_to);
                }
            }
        }

        // Castling rights survive only while the king and that rook stay home.
        let rights = match piece {
            Piece::King => {
                if mover == WHITE {
                    WHITE_KING_SIDE | WHITE_QUEEN_SIDE
                } else {
                    BLACK_KING_SIDE | BLACK_QUEEN_SIDE
                }
            }
            Piece::Rook => match (mover, mv.from) {
                (WHITE, 0) => WHITE_QUEEN_SIDE,
                (WHITE, 7) => WHITE_KING_SIDE,
                (BLACK, 56) => BLACK_QUEEN_SIDE,
                (BLACK, 63) => BLACK_KING_SIDE,
                _ => 0,
            },
            _ => 0,
        };
        self.castling &= !rights;
        // A rook captured on its home square removes the right too.
        match mv.to {
            0 => self.castling &= !WHITE_QUEEN_SIDE,
            7 => self.castling &= !WHITE_KING_SIDE,
            56 => self.castling &= !BLACK_QUEEN_SIDE,
            63 => self.castling &= !BLACK_KING_SIDE,
            _ => {}
        }

        // A double pawn push offers the square it skipped.
        self.en_passant = None;
        if piece == Piece::Pawn && rank_of(mv.from).abs_diff(rank_of(mv.to)) == 2 {
            let skipped = if mover == WHITE {
                mv.from + 8
            } else {
                mv.from - 8
            };
            self.en_passant = Some(skipped);
        }

        if piece == Piece::Pawn || capture {
            self.halfmove_clock = 0;
        } else {
            self.halfmove_clock = self.halfmove_clock.saturating_add(1);
        }

        if mover == BLACK {
            self.fullmove_number = self.fullmove_number.saturating_add(1);
        }
        self.side = 1 - mover;
    }

    /// The file an en-passant capture is possible on right now, or `None`.
    ///
    /// CHS-2 counts a repeated position only when the side to move, the
    /// castling rights and the *possible* en-passant capture agree, so an
    /// offered square no pawn can use does not make a position different.
    pub fn capturable_en_passant_file(&self) -> Option<u8> {
        let target = self.en_passant?;
        let pawns = self.pieces[self.side as usize][Piece::Pawn.index()];
        if pawn_attacks(pawns, self.side) & (1u64 << target) != 0 {
            Some(file_of(target))
        } else {
            None
        }
    }

    /// A deterministic identity for the position, side to move, castling rights
    /// and possible en-passant capture, for the threefold rule (CHS-2).
    pub fn repetition_key(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for colour in [WHITE, BLACK] {
            for (index, mut board) in self.pieces[colour as usize].iter().copied().enumerate() {
                while board != 0 {
                    let square = board.trailing_zeros();
                    board &= board - 1;
                    hash = mix(hash, (u64::from(colour) << 3) | index as u64);
                    hash = mix(hash, u64::from(square));
                }
            }
        }
        hash = mix(hash, u64::from(self.side));
        hash = mix(hash, u64::from(self.castling));
        hash = mix(
            hash,
            match self.capturable_en_passant_file() {
                Some(file) => u64::from(file),
                None => 0xff,
            },
        );
        // A final avalanche, so a one-byte difference spreads over the word.
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^= hash >> 33;
        hash
    }

    /// Whether `colour` can still deliver checkmate with its own pieces
    /// (CLK-4): a pawn, a rook or a queen, or two or more minor pieces. A lone
    /// king and king plus one minor piece cannot mate.
    pub fn has_mating_material(&self, colour: u8) -> bool {
        let index = colour as usize;
        if index > BLACK as usize {
            return false;
        }
        if self.pieces[index][Piece::Pawn as usize] != 0
            || self.pieces[index][Piece::Rook as usize] != 0
            || self.pieces[index][Piece::Queen as usize] != 0
        {
            return true;
        }
        let minors = self.pieces[index][Piece::Knight as usize].count_ones()
            + self.pieces[index][Piece::Bishop as usize].count_ones();
        minors >= 2
    }

    /// The CHS-1 insufficient-material draws, and nothing else: king vs king,
    /// king and one minor piece vs king, and king and bishop vs king and bishop
    /// with both bishops on the same colour of square.
    pub fn is_insufficient_material(&self) -> bool {
        let mut minors: Vec<(u8, Piece, u8)> = Vec::new();
        let mut others = 0usize;
        for colour in [WHITE, BLACK] {
            for (index, piece) in [
                Piece::Pawn,
                Piece::Knight,
                Piece::Bishop,
                Piece::Rook,
                Piece::Queen,
            ]
            .into_iter()
            .enumerate()
            {
                let mut board = self.pieces[colour as usize][index];
                while board != 0 {
                    let square = board.trailing_zeros() as u8;
                    board &= board - 1;
                    match piece {
                        Piece::Knight | Piece::Bishop => minors.push((colour, piece, square)),
                        _ => others += 1,
                    }
                }
            }
        }
        if others > 0 {
            return false;
        }
        match minors.as_slice() {
            [] => true,
            [(_, _, _)] => true,
            [
                (first_colour, Piece::Bishop, first),
                (second_colour, Piece::Bishop, second),
            ] => {
                if first_colour == second_colour {
                    return false;
                }
                // A bishop on a light square keeps the colour of its square.
                let first_light = (file_of(*first) + rank_of(*first)) % 2 == 1;
                let second_light = (file_of(*second) + rank_of(*second)) % 2 == 1;
                first_light == second_light
            }
            _ => false,
        }
    }
}

/// The FEN letter for `piece` of `colour`.
fn symbol(colour: u8, piece: Piece) -> char {
    let letter = match piece {
        Piece::Pawn => 'p',
        Piece::Knight => 'n',
        Piece::Bishop => 'b',
        Piece::Rook => 'r',
        Piece::Queen => 'q',
        Piece::King => 'k',
    };
    if colour == WHITE {
        letter.to_ascii_uppercase()
    } else {
        letter
    }
}

/// One FNV-1a step, so the repetition key does not depend on iteration order
/// (GAM-2).
fn mix(hash: u64, byte: u64) -> u64 {
    (hash ^ byte).wrapping_mul(0x0000_0100_0000_01b3)
}
