//! The doushouqi position: squares, animals, terrain and move application
//! (DSQ-1, DSQ-2, DSQ-3, DSQ-5).
//!
//! Squares are numbered 0 to 62 with `a1 = 0`, `b1 = 1`, ..., `g9 = 62`, the
//! fixed White-bottom board of DSQ-5: `index = rank_index * 7 + file_index`,
//! where `rank_index 0` is White's home rank and `file_index 0` is the `a`
//! file. The orientation never depends on whose turn it is. The board is one
//! array of 63 squares, so a position is `Copy` and applying a move never
//! allocates (PERF-4).

/// White, the first mover (GME-3, DSQ-5).
pub const WHITE: u8 = 0;
/// Black.
pub const BLACK: u8 = 1;
/// Files on the board, `a` to `g` (DSQ-1).
pub const FILES: u8 = 7;
/// Ranks on the board, 1 to 9 (DSQ-1).
pub const RANKS: u8 = 9;
/// Squares on the board (DSQ-5).
pub const SQUARES: usize = 63;

/// The file index of `square`: `a = 0`, ..., `g = 6` (DSQ-5).
pub const fn file_of(square: u8) -> u8 {
    square % FILES
}

/// The rank index of `square`: `1 = 0`, ..., `9 = 8` (DSQ-5).
pub const fn rank_of(square: u8) -> u8 {
    square / FILES
}

/// The square index of `(file, rank)` (DSQ-5).
pub const fn make_square(file: u8, rank: u8) -> u8 {
    rank * FILES + file
}

/// One of the eight animals, weakest capture rank first (DSQ-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Animal {
    /// Capture rank 1.
    Rat,
    /// Capture rank 2.
    Cat,
    /// Capture rank 3.
    Dog,
    /// Capture rank 4.
    Wolf,
    /// Capture rank 5.
    Leopard,
    /// Capture rank 6; may leap a river (DSQ-2).
    Tiger,
    /// Capture rank 7; may leap a river (DSQ-2).
    Lion,
    /// Capture rank 8.
    Elephant,
}

impl Animal {
    /// The eight animals, weakest first (DSQ-1).
    pub const ALL: [Animal; 8] = [
        Animal::Rat,
        Animal::Cat,
        Animal::Dog,
        Animal::Wolf,
        Animal::Leopard,
        Animal::Tiger,
        Animal::Lion,
        Animal::Elephant,
    ];

    /// The DSQ-1 capture rank: Rat 1, ..., Elephant 8.
    pub const fn rank(self) -> u8 {
        match self {
            Animal::Rat => 1,
            Animal::Cat => 2,
            Animal::Dog => 3,
            Animal::Wolf => 4,
            Animal::Leopard => 5,
            Animal::Tiger => 6,
            Animal::Lion => 7,
            Animal::Elephant => 8,
        }
    }

    /// Is this the Rat, the one animal that may enter water (DSQ-2)?
    pub const fn is_rat(self) -> bool {
        matches!(self, Animal::Rat)
    }

    /// Is this the Elephant, which may not capture an unweakened Rat (DSQ-1)?
    pub const fn is_elephant(self) -> bool {
        matches!(self, Animal::Elephant)
    }

    /// May this animal leap straight across a river (DSQ-2)?
    pub const fn is_leaper(self) -> bool {
        matches!(self, Animal::Tiger | Animal::Lion)
    }

    /// The one-letter symbol of the DSQ board diagram: `R`, `C`, `D`, `W`,
    /// `P`, `T`, `L`, `E`, uppercase for White.
    pub const fn symbol(self) -> char {
        match self {
            Animal::Rat => 'R',
            Animal::Cat => 'C',
            Animal::Dog => 'D',
            Animal::Wolf => 'W',
            Animal::Leopard => 'P',
            Animal::Tiger => 'T',
            Animal::Lion => 'L',
            Animal::Elephant => 'E',
        }
    }
}

/// A piece on the board: an animal and the side that owns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    /// [`WHITE`] or [`BLACK`].
    pub side: u8,
    pub animal: Animal,
}

impl Piece {
    pub const fn new(side: u8, animal: Animal) -> Self {
        Self { side, animal }
    }
}

/// One move: a piece steps or leaps from one square to another (DSQ-1, DSQ-2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: u8,
    pub to: u8,
}

impl Move {
    pub const fn new(from: u8, to: u8) -> Self {
        Self { from, to }
    }
}

/// `side`'s own den: `d1` for White, `d9` for Black (DSQ-3).
pub const fn den(side: u8) -> u8 {
    if side == WHITE { 3 } else { 59 }
}

/// Is `square` either den (DSQ-3)?
pub const fn is_den(square: u8) -> bool {
    square == den(WHITE) || square == den(BLACK)
}

/// Is `square` a water square (DSQ-2)?
///
/// The two rivers are `b4`-`c6` and `e4`-`f6`: ranks 4 to 6 on files `b`, `c`,
/// `e` and `f`.
pub const fn is_water(square: u8) -> bool {
    let rank = rank_of(square);
    let file = file_of(square);
    (rank == 3 || rank == 4 || rank == 5) && (file == 1 || file == 2 || file == 4 || file == 5)
}

/// Is `square` one of `side`'s three trap squares (DSQ-3)?
///
/// White's traps are `c1`, `d2`, `e1`; Black's are `c9`, `d8`, `e9`.
pub const fn is_trap_of(side: u8, square: u8) -> bool {
    if side == WHITE {
        square == 2 || square == 10 || square == 4
    } else {
        square == 58 || square == 52 || square == 60
    }
}

/// `piece`'s effective capture rank while it stands on `square` (DSQ-3).
///
/// A piece in an opponent's trap has rank 0; everywhere else its rank is
/// [`Animal::rank`].
pub const fn effective_rank(square: u8, piece: Piece) -> u8 {
    if is_trap_of(1 - piece.side, square) {
        0
    } else {
        piece.animal.rank()
    }
}

/// A board with a side to move, at the fixed DSQ-5 orientation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    board: [Option<Piece>; SQUARES],
    side: u8,
}

impl Position {
    /// The fixed initial arrangement of DSQ section 2.3, White to move.
    pub fn start() -> Self {
        let mut position = Self::empty(WHITE);
        for (side, animal, square) in [
            // White, the lower half: rank 1 is the home rank.
            (WHITE, Animal::Tiger, 0),     // a1
            (WHITE, Animal::Lion, 6),      // g1
            (WHITE, Animal::Cat, 8),       // b2
            (WHITE, Animal::Dog, 12),      // f2
            (WHITE, Animal::Elephant, 14), // a3
            (WHITE, Animal::Wolf, 16),     // c3
            (WHITE, Animal::Leopard, 18),  // e3
            (WHITE, Animal::Rat, 20),      // g3
            // Black, the upper half: rank 9 is the home rank.
            (BLACK, Animal::Lion, 56),     // a9
            (BLACK, Animal::Tiger, 62),    // g9
            (BLACK, Animal::Dog, 50),      // b8
            (BLACK, Animal::Cat, 54),      // f8
            (BLACK, Animal::Rat, 42),      // a7
            (BLACK, Animal::Leopard, 44),  // c7
            (BLACK, Animal::Wolf, 46),     // e7
            (BLACK, Animal::Elephant, 48), // g7
        ] {
            position.place(side, animal, square);
        }
        position
    }

    /// An empty board with `side` to move, for the hand-verified reference
    /// positions (GME-11).
    pub fn empty(side: u8) -> Self {
        Self {
            board: [None; SQUARES],
            side: if side == BLACK { BLACK } else { WHITE },
        }
    }

    /// The piece on `square`, or `None` when it is empty or off the board.
    pub fn piece_at(&self, square: u8) -> Option<Piece> {
        self.board.get(usize::from(square)).copied().flatten()
    }

    /// The side to move (DSQ-5: White moves first).
    pub fn side_to_move(&self) -> u8 {
        self.side
    }

    /// Put `side`'s `animal` on `square`, replacing anything there.
    pub fn place(&mut self, side: u8, animal: Animal, square: u8) {
        if let Some(cell) = self.board.get_mut(usize::from(square)) {
            *cell = Some(Piece::new(side, animal));
        }
    }

    /// Clear `square`, returning the piece that was there (DSQ-3: a capture
    /// removes the target permanently).
    pub fn remove(&mut self, square: u8) -> Option<Piece> {
        self.board
            .get_mut(usize::from(square))
            .and_then(Option::take)
    }

    /// Hand the turn to the other side, without moving a piece.
    pub fn set_side_to_move(&mut self, side: u8) {
        self.side = if side == BLACK { BLACK } else { WHITE };
    }

    /// Apply `mv`: the target is replaced, so a capture removes the piece that
    /// stood on `to`, and the other side is to move (DSQ-1).
    pub fn play(&mut self, mv: Move) {
        if mv.from >= SQUARES as u8 || mv.to >= SQUARES as u8 || mv.from == mv.to {
            return;
        }
        let Some(piece) = self.piece_at(mv.from) else {
            return;
        };
        self.board[usize::from(mv.to)] = Some(piece);
        self.board[usize::from(mv.from)] = None;
        self.side = 1 - self.side;
    }

    /// Does `side` still have at least one piece (DSQ-3: capturing every enemy
    /// piece wins)?
    pub fn has_pieces(&self, side: u8) -> bool {
        self.board.iter().flatten().any(|piece| piece.side == side)
    }

    /// The total capture rank of `side`'s remaining pieces (DSQ-7).
    pub fn rank_sum(&self, side: u8) -> u32 {
        self.board
            .iter()
            .flatten()
            .filter(|piece| piece.side == side)
            .map(|piece| u32::from(piece.animal.rank()))
            .sum()
    }
}
