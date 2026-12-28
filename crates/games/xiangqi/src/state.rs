//! The xiangqi board and the vocabulary the other layers share (XQ-1, XQ-3).
//!
//! Squares are numbered `rank * 9 + file`, 0 to 89, with rank 0 Black's back
//! rank and rank 9 Red's back rank, the order a published xiangqi FEN lists
//! (XQ-3). File 0 is Red's left, which CXA calls file 九; file 8 is file 一.
//!
//! The board is a plain array of 90 cells, so a position is `Copy` and the
//! move generator can test a candidate by playing it on a copy without
//! allocating (PERF-4).

use core::fmt;

/// Red, the first mover (GME-3, XQ-3).
pub const RED: u8 = 0;
/// Black.
pub const BLACK: u8 = 1;
/// Files on the board (XQ-1).
pub const FILES: u8 = 9;
/// Ranks on the board (XQ-1).
pub const RANKS: u8 = 10;
/// Intersections on the board (XQ-1).
pub const SQUARES: usize = 90;
/// Plies without a capture that draw the game: 60 rounds (XQ-2).
pub const NO_CAPTURE_PLIES: u16 = 120;

/// The start position as a published xiangqi FEN (XQ-3, section 29.1).
pub const START_FEN: &str = "rheakaehr/9/1c5c1/p1p1p1p1p/9/9/P1P1P1P1P/1C5C1/9/RHEAKAEHR w - - 0 1";

/// A xiangqi piece kind (XQ-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    /// The general: one point orthogonally, inside the palace.
    General,
    /// The advisor: one point diagonally, inside the palace.
    Advisor,
    /// The elephant: two points diagonally, past the elephant's eye, never
    /// across the river.
    Elephant,
    /// The horse: one point orthogonally and then one diagonally, past the
    /// horse's leg.
    Horse,
    /// The chariot: any distance orthogonally.
    Chariot,
    /// The cannon: any distance orthogonally without capturing, and a capture
    /// only over exactly one screen.
    Cannon,
    /// The soldier: one point forward, and sideways once it has crossed the
    /// river.
    Soldier,
}

impl Piece {
    /// The piece's own index, 0 to 6.
    const fn index(self) -> u8 {
        match self {
            Piece::General => 0,
            Piece::Advisor => 1,
            Piece::Elephant => 2,
            Piece::Horse => 3,
            Piece::Chariot => 4,
            Piece::Cannon => 5,
            Piece::Soldier => 6,
        }
    }

    /// The piece for an index, `None` outside 0 to 6.
    const fn from_index(index: u8) -> Option<Piece> {
        match index {
            0 => Some(Piece::General),
            1 => Some(Piece::Advisor),
            2 => Some(Piece::Elephant),
            3 => Some(Piece::Horse),
            4 => Some(Piece::Chariot),
            5 => Some(Piece::Cannon),
            6 => Some(Piece::Soldier),
            _ => None,
        }
    }

    /// The FEN letter for the piece, always lowercase.
    const fn letter(self) -> char {
        match self {
            Piece::General => 'k',
            Piece::Advisor => 'a',
            Piece::Elephant => 'e',
            Piece::Horse => 'h',
            Piece::Chariot => 'r',
            Piece::Cannon => 'c',
            Piece::Soldier => 'p',
        }
    }

    /// The piece for a FEN letter, either case.
    const fn from_letter(letter: char) -> Option<Piece> {
        match letter.to_ascii_lowercase() {
            'k' => Some(Piece::General),
            'a' => Some(Piece::Advisor),
            'e' => Some(Piece::Elephant),
            'h' => Some(Piece::Horse),
            'r' => Some(Piece::Chariot),
            'c' => Some(Piece::Cannon),
            'p' => Some(Piece::Soldier),
            _ => None,
        }
    }
}

/// A move from one intersection to another (XQ-3).
///
/// Xiangqi has no promotion, so the pair is the whole move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    /// The intersection the piece leaves.
    pub from: u8,
    /// The intersection it lands on.
    pub to: u8,
}

impl Move {
    /// A move from `from` to `to`.
    pub const fn new(from: u8, to: u8) -> Self {
        Self { from, to }
    }
}

/// A FEN string this crate cannot read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FenError;

impl fmt::Display for FenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the position description is not a valid xiangqi FEN")
    }
}

impl core::error::Error for FenError {}

/// The four lines through an intersection: files first, then ranks.
pub const ORTHOGONAL: [(i8, i8); 4] = [(0, 1), (0, -1), (1, 0), (-1, 0)];
/// The four diagonal directions.
pub const DIAGONAL: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, -1), (-1, 1)];
/// The elephant's two-point diagonals (XQ-1).
pub const ELEPHANT_STEPS: [(i8, i8); 4] = [(2, 2), (2, -2), (-2, -2), (-2, 2)];
/// The horse's eight moves (XQ-1).
pub const HORSE_STEPS: [(i8, i8); 8] = [
    (1, 2),
    (2, 1),
    (2, -1),
    (1, -2),
    (-1, -2),
    (-2, -1),
    (-2, 1),
    (-1, 2),
];

/// The file of `square`, 0 to 8 (XQ-3).
pub const fn file_of(square: u8) -> u8 {
    square % FILES
}

/// The rank of `square`, 0 to 9 (XQ-3).
pub const fn rank_of(square: u8) -> u8 {
    square / FILES
}

/// The square at `file` and `rank` (XQ-3).
pub const fn make_square(file: u8, rank: u8) -> u8 {
    rank * FILES + file
}

/// The intersection `file_step` files and `rank_step` ranks from `square`, or
/// `None` off the board.
pub fn step(square: u8, file_step: i8, rank_step: i8) -> Option<u8> {
    let file = i16::from(file_of(square)) + i16::from(file_step);
    let rank = i16::from(rank_of(square)) + i16::from(rank_step);
    if (0..i16::from(FILES)).contains(&file) && (0..i16::from(RANKS)).contains(&rank) {
        Some(make_square(file as u8, rank as u8))
    } else {
        None
    }
}

/// Is `square` inside `colour`'s palace (XQ-1)?
pub fn in_palace(colour: u8, square: u8) -> bool {
    if !(3..=5).contains(&file_of(square)) {
        return false;
    }
    if colour == RED {
        (7..=9).contains(&rank_of(square))
    } else {
        rank_of(square) <= 2
    }
}

/// Is `square` on `colour`'s own side of the river (XQ-1)?
///
/// Red's half is ranks 5 to 9, Black's is ranks 0 to 4.
pub fn in_own_half(colour: u8, square: u8) -> bool {
    if colour == RED {
        rank_of(square) >= 5
    } else {
        rank_of(square) <= 4
    }
}

/// Has a soldier of `colour` on `square` crossed the river (XQ-1)?
pub fn has_crossed_river(colour: u8, square: u8) -> bool {
    !in_own_half(colour, square)
}

/// Which way a soldier of `colour` advances: Red towards rank 0, Black towards
/// rank 9 (XQ-3).
pub const fn forward(colour: u8) -> i8 {
    if colour == RED { -1 } else { 1 }
}

/// A xiangqi position: the 90 intersections, the side to move, the no-capture
/// counter and the move number (XQ-1, XQ-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    /// One cell per intersection: 0 is empty, anything else encodes the piece.
    cells: [u8; SQUARES],
    side: u8,
    /// Plies since the last capture (XQ-2, section 19).
    /// The brief declares `u7`; `u16` is a deliberate, behaviour-identical widening.
    no_capture_plies: u16,
    fullmove_number: u32,
}

impl Position {
    /// The standard start position (XQ-3). Red is to move.
    pub fn start() -> Self {
        let mut position = Self {
            cells: [0; SQUARES],
            side: RED,
            no_capture_plies: 0,
            fullmove_number: 1,
        };
        for (file, piece) in BACK_RANK.into_iter().enumerate() {
            let file = file as u8;
            position.set(BLACK, piece, make_square(file, 0));
            position.set(RED, piece, make_square(file, 9));
        }
        for file in [1, 7] {
            position.set(BLACK, Piece::Cannon, make_square(file, 2));
            position.set(RED, Piece::Cannon, make_square(file, 7));
        }
        for file in [0, 2, 4, 6, 8] {
            position.set(BLACK, Piece::Soldier, make_square(file, 3));
            position.set(RED, Piece::Soldier, make_square(file, 6));
        }
        position
    }

    /// Read a position from the six standard FEN fields (XQ-3).
    ///
    /// The first rank listed is rank 0, Black's back rank, so [`START_FEN`] is
    /// the start position. Castling and en passant have no xiangqi meaning and
    /// must be `-`; the fifth field is the no-capture counter and the sixth the
    /// move number.
    ///
    /// This exists so reference positions and replay logs can be written down;
    /// a game never parses a FEN off the wire.
    ///
    /// # Errors
    /// [`FenError`] for any malformed field: a board that is not ten ranks of
    /// nine files, an unknown piece letter, castling or en-passant fields other
    /// than `-`, a general that is missing or doubled, an unparsable counter or
    /// move number, or a number of fields other than six.
    pub fn from_fen(fen: &str) -> Result<Self, FenError> {
        let mut fields = fen.split_whitespace();
        let board = fields.next().ok_or(FenError)?;
        let side = fields.next().ok_or(FenError)?;
        let castling = fields.next().ok_or(FenError)?;
        let en_passant = fields.next().ok_or(FenError)?;
        let no_capture = fields.next().ok_or(FenError)?;
        let fullmove = fields.next().ok_or(FenError)?;
        if fields.next().is_some() {
            return Err(FenError);
        }
        if castling != "-" || en_passant != "-" {
            return Err(FenError);
        }

        let mut position = Self {
            cells: [0; SQUARES],
            side: match side {
                "w" => RED,
                "b" => BLACK,
                _ => return Err(FenError),
            },
            no_capture_plies: no_capture.parse().map_err(|_| FenError)?,
            fullmove_number: fullmove.parse().map_err(|_| FenError)?,
        };
        if position.fullmove_number == 0 {
            return Err(FenError);
        }

        let ranks: Vec<&str> = board.split('/').collect();
        if ranks.len() != usize::from(RANKS) {
            return Err(FenError);
        }
        for (rank, row) in ranks.iter().enumerate() {
            let rank = rank as u8;
            let mut file = 0u8;
            for symbol in row.chars() {
                if let Some(skip) = symbol.to_digit(10) {
                    file = file.checked_add(skip as u8).ok_or(FenError)?;
                    continue;
                }
                if file >= FILES {
                    return Err(FenError);
                }
                let piece = Piece::from_letter(symbol).ok_or(FenError)?;
                let colour = if symbol.is_ascii_uppercase() {
                    RED
                } else {
                    BLACK
                };
                position.set(colour, piece, make_square(file, rank));
                file += 1;
            }
            if file != FILES {
                return Err(FenError);
            }
        }

        for colour in [RED, BLACK] {
            if position.count(colour, Piece::General) != 1 {
                return Err(FenError);
            }
        }
        Ok(position)
    }

    /// The position as a FEN, in the notation [`Position::from_fen`] reads.
    pub fn to_fen(&self) -> String {
        let mut fen = String::with_capacity(120);
        for rank in 0..RANKS {
            if rank > 0 {
                fen.push('/');
            }
            let mut empty = 0u8;
            for file in 0..FILES {
                match self.piece_at(make_square(file, rank)) {
                    Some((colour, piece)) => {
                        if empty > 0 {
                            fen.push(char::from(b'0' + empty));
                            empty = 0;
                        }
                        let letter = piece.letter();
                        fen.push(if colour == RED {
                            letter.to_ascii_uppercase()
                        } else {
                            letter
                        });
                    }
                    None => empty += 1,
                }
            }
            if empty > 0 {
                fen.push(char::from(b'0' + empty));
            }
        }
        fen.push_str(if self.side == RED { " w " } else { " b " });
        fen.push_str("- - ");
        fen.push_str(&self.no_capture_plies.to_string());
        fen.push(' ');
        fen.push_str(&self.fullmove_number.to_string());
        fen
    }

    /// The side to move, [`RED`] or [`BLACK`].
    pub fn side_to_move(&self) -> u8 {
        self.side
    }

    /// The piece on `square`, with its colour.
    pub fn piece_at(&self, square: u8) -> Option<(u8, Piece)> {
        let cell = *self.cells.get(usize::from(square))?;
        if cell == 0 {
            return None;
        }
        let code = cell - 1;
        Some((code / 8, Piece::from_index(code % 8)?))
    }

    /// How many plies have passed without a capture (XQ-2, section 19).
    pub fn no_capture_plies(&self) -> u16 {
        self.no_capture_plies
    }

    /// The move number, starting at 1.
    pub fn fullmove_number(&self) -> u32 {
        self.fullmove_number
    }

    /// How many pieces of one kind `colour` has left.
    pub fn count(&self, colour: u8, piece: Piece) -> usize {
        let wanted = encode(colour, piece);
        self.cells.iter().filter(|cell| **cell == wanted).count()
    }

    /// The square of `colour`'s general, if it is on the board.
    pub fn general_square(&self, colour: u8) -> Option<u8> {
        let wanted = encode(colour, Piece::General);
        self.cells
            .iter()
            .position(|cell| *cell == wanted)
            .and_then(|index| u8::try_from(index).ok())
    }

    /// Is `square` attacked by a piece of `by` (XQ-1)?
    ///
    /// Only a general's square is ever asked, so advisors and elephants are
    /// left out: an advisor never leaves its palace and an elephant never
    /// crosses the river, so neither can attack a general. The opposing general
    /// is included, which is what makes two generals facing on an open file
    /// illegal.
    pub fn is_attacked(&self, square: u8, by: u8) -> bool {
        // Chariots, cannons and the flying general, along the four lines. The
        // first piece on a line is a chariot attacker, or the opposing general
        // on a file; the second piece, past the screen, is a cannon attacker.
        for (file_step, rank_step) in ORTHOGONAL {
            let mut current = step(square, file_step, rank_step);
            let mut screened = false;
            while let Some(target) = current {
                if let Some((colour, piece)) = self.piece_at(target) {
                    if !screened {
                        if colour == by && piece == Piece::Chariot {
                            return true;
                        }
                        if colour == by && piece == Piece::General && file_step == 0 {
                            return true;
                        }
                        screened = true;
                    } else {
                        if colour == by && piece == Piece::Cannon {
                            return true;
                        }
                        break;
                    }
                }
                current = step(target, file_step, rank_step);
            }
        }

        // Horses: the attacking horse stands on a horse move away and its leg
        // must be free.
        for (file_step, rank_step) in HORSE_STEPS {
            let Some(horse) = step(square, file_step, rank_step) else {
                continue;
            };
            if self.piece_at(horse) != Some((by, Piece::Horse)) {
                continue;
            }
            let leg = if file_step.abs() == 2 {
                step(horse, -file_step.signum(), 0)
            } else {
                step(horse, 0, -rank_step.signum())
            };
            if leg.is_some_and(|leg| self.piece_at(leg).is_none()) {
                return true;
            }
        }

        // Soldiers: one point forward, plus sideways once they have crossed the
        // river.
        if let Some(behind) = step(square, 0, -forward(by))
            && self.piece_at(behind) == Some((by, Piece::Soldier))
        {
            return true;
        }
        for file_step in [-1i8, 1i8] {
            let Some(beside) = step(square, file_step, 0) else {
                continue;
            };
            if self.piece_at(beside) == Some((by, Piece::Soldier)) && has_crossed_river(by, beside)
            {
                return true;
            }
        }
        false
    }

    /// Is the side to move in check (XQ-1)?
    pub fn is_check(&self) -> bool {
        match self.general_square(self.side) {
            Some(general) => self.is_attacked(general, 1 - self.side),
            None => false,
        }
    }

    /// Apply a move, legal or not, and report whether it captured a piece.
    ///
    /// Callers (the move generator, the rule layer) validate first; this only
    /// performs the update: the piece transfer, the no-capture counter, the
    /// move number and the side to move. A move that does not name a piece on a
    /// board intersection changes nothing and reports no capture.
    pub fn play(&mut self, mv: Move) -> bool {
        let from = usize::from(mv.from);
        let to = usize::from(mv.to);
        if from >= SQUARES || to >= SQUARES || self.cells[from] == 0 {
            return false;
        }
        let captured = self.cells[to] != 0;
        self.cells[to] = self.cells[from];
        self.cells[from] = 0;
        self.no_capture_plies = if captured {
            0
        } else {
            self.no_capture_plies.saturating_add(1)
        };
        if self.side == BLACK {
            self.fullmove_number = self.fullmove_number.saturating_add(1);
        }
        self.side = 1 - self.side;
        captured
    }

    /// A deterministic identity for the pieces and the side to move, for the
    /// threefold rule (XQ-2, section 16.2).
    ///
    /// The no-capture counter is not part of position identity.
    pub fn repetition_key(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for (square, cell) in self.cells.iter().enumerate() {
            if *cell == 0 {
                continue;
            }
            hash = mix(hash, u64::from(*cell));
            hash = mix(hash, square as u64);
        }
        hash = mix(hash, u64::from(self.side));
        // A final avalanche, so a one-cell difference spreads over the word.
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^= hash >> 33;
        hash
    }

    /// Put `piece` of `colour` on `square`, replacing anything there.
    fn set(&mut self, colour: u8, piece: Piece, square: u8) {
        if let Some(cell) = self.cells.get_mut(usize::from(square)) {
            *cell = encode(colour, piece);
        }
    }
}

/// The back rank both sides start with (XQ-3).
const BACK_RANK: [Piece; 9] = [
    Piece::Chariot,
    Piece::Horse,
    Piece::Elephant,
    Piece::Advisor,
    Piece::General,
    Piece::Advisor,
    Piece::Elephant,
    Piece::Horse,
    Piece::Chariot,
];

/// The cell code for `piece` of `colour`.
const fn encode(colour: u8, piece: Piece) -> u8 {
    1 + colour * 8 + piece.index()
}

/// One FNV-1a step, so the repetition key does not depend on iteration order
/// (GAM-2).
fn mix(hash: u64, byte: u64) -> u64 {
    (hash ^ byte).wrapping_mul(0x0000_0100_0000_01b3)
}
