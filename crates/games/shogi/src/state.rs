//! Shogi board representation, SFEN parsing, and position transitions (SHG-1, SHG-3).

/// Sente (Black), the first mover.
pub const SENTE: u8 = 0;
/// Gote (White).
pub const GOTE: u8 = 1;
/// Number of playable squares.
pub const SQUARES: usize = 81;

/// A piece kind, without owner or promotion state. Wire values are 1 through 7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PieceKind {
    Pawn,
    Lance,
    Knight,
    Silver,
    Gold,
    Bishop,
    Rook,
    King,
}

impl PieceKind {
    /// The SHG-3 drop code, or zero for a King which cannot be dropped.
    pub const fn code(self) -> u8 {
        match self {
            Self::Pawn => 1,
            Self::Lance => 2,
            Self::Knight => 3,
            Self::Silver => 4,
            Self::Gold => 5,
            Self::Bishop => 6,
            Self::Rook => 7,
            Self::King => 0,
        }
    }

    /// Convert a SHG-3 drop code.
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Pawn),
            2 => Some(Self::Lance),
            3 => Some(Self::Knight),
            4 => Some(Self::Silver),
            5 => Some(Self::Gold),
            6 => Some(Self::Bishop),
            7 => Some(Self::Rook),
            _ => None,
        }
    }

    pub(crate) const fn hand_index(self) -> Option<usize> {
        match self {
            Self::Pawn => Some(0),
            Self::Lance => Some(1),
            Self::Knight => Some(2),
            Self::Silver => Some(3),
            Self::Gold => Some(4),
            Self::Bishop => Some(5),
            Self::Rook => Some(6),
            Self::King => None,
        }
    }

    pub(crate) const fn promotable(self) -> bool {
        matches!(
            self,
            Self::Pawn | Self::Lance | Self::Knight | Self::Silver | Self::Bishop | Self::Rook
        )
    }
}

/// A piece on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub owner: u8,
    pub kind: PieceKind,
    pub promoted: bool,
}

impl Piece {
    /// Construct an unpromoted piece.
    pub const fn new(owner: u8, kind: PieceKind) -> Self {
        Self {
            owner,
            kind,
            promoted: false,
        }
    }
}

/// A board move or a drop. A drop uses `from = 0xff` and has a piece kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    pub from: u8,
    pub to: u8,
    pub promote: bool,
    pub drop: Option<PieceKind>,
}

impl Move {
    /// Construct an unpromoted board move.
    pub const fn new(from: u8, to: u8) -> Self {
        Self {
            from,
            to,
            promote: false,
            drop: None,
        }
    }

    /// Construct a board move with its promotion choice.
    pub const fn with_promotion(from: u8, to: u8, promote: bool) -> Self {
        Self {
            from,
            to,
            promote,
            drop: None,
        }
    }

    /// Construct a drop action.
    pub const fn drop(kind: PieceKind, to: u8) -> Self {
        Self {
            from: 0xff,
            to,
            promote: false,
            drop: Some(kind),
        }
    }
}

/// A position including pieces in hand and the side to move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    board: [Option<Piece>; SQUARES],
    hands: [[u8; 7]; 2],
    side: u8,
}

/// Invalid SFEN position text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SfenError;

impl core::fmt::Display for SfenError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("invalid shogi SFEN")
    }
}
impl core::error::Error for SfenError {}

impl Position {
    /// The standard initial position (SHG-1, SHG-3).
    pub fn start() -> Self {
        let mut position = Self::empty();
        let back = [
            PieceKind::Lance,
            PieceKind::Knight,
            PieceKind::Silver,
            PieceKind::Gold,
            PieceKind::King,
            PieceKind::Gold,
            PieceKind::Silver,
            PieceKind::Knight,
            PieceKind::Lance,
        ];
        for (file, kind) in back.into_iter().enumerate() {
            position.board[file] = Some(Piece::new(GOTE, kind));
            position.board[72 + file] = Some(Piece::new(SENTE, kind));
            position.board[18 + file] = Some(Piece::new(GOTE, PieceKind::Pawn));
            position.board[54 + file] = Some(Piece::new(SENTE, PieceKind::Pawn));
        }
        position.board[10] = Some(Piece::new(GOTE, PieceKind::Rook));
        position.board[16] = Some(Piece::new(GOTE, PieceKind::Bishop));
        position.board[64] = Some(Piece::new(SENTE, PieceKind::Bishop));
        position.board[70] = Some(Piece::new(SENTE, PieceKind::Rook));
        position
    }

    /// An empty diagram position for rule tests.
    pub const fn empty() -> Self {
        Self {
            board: [None; SQUARES],
            hands: [[0; 7]; 2],
            side: SENTE,
        }
    }

    /// Parse a four-field SFEN position (board, side, hands, move number).
    pub fn from_sfen(sfen: &str) -> Result<Self, SfenError> {
        let mut fields = sfen.split_whitespace();
        let board_field = fields.next().ok_or(SfenError)?;
        let side_field = fields.next().ok_or(SfenError)?;
        let hand_field = fields.next().ok_or(SfenError)?;
        let _move_number = fields.next().ok_or(SfenError)?;
        if fields.next().is_some() {
            return Err(SfenError);
        }
        let side = match side_field {
            "b" => SENTE,
            "w" => GOTE,
            _ => return Err(SfenError),
        };
        let ranks: Vec<&str> = board_field.split('/').collect();
        if ranks.len() != 9 {
            return Err(SfenError);
        }
        let mut position = Self::empty();
        position.side = side;
        for (rank, text) in ranks.iter().enumerate() {
            let mut file = 0usize;
            let mut chars = text.chars().peekable();
            while let Some(ch) = chars.next() {
                if ch.is_ascii_digit() {
                    let empty = ch.to_digit(10).ok_or(SfenError)? as usize;
                    if empty == 0 {
                        return Err(SfenError);
                    }
                    file = file.checked_add(empty).ok_or(SfenError)?;
                    continue;
                }
                let promoted = ch == '+';
                let letter = if promoted {
                    chars.next().ok_or(SfenError)?
                } else {
                    ch
                };
                let (owner, kind) = piece_from_sfen(letter).ok_or(SfenError)?;
                if promoted && !kind.promotable() {
                    return Err(SfenError);
                }
                if file >= 9 {
                    return Err(SfenError);
                }
                position.board[rank * 9 + file] = Some(Piece {
                    owner,
                    kind,
                    promoted,
                });
                file += 1;
            }
            if file != 9 {
                return Err(SfenError);
            }
        }
        if hand_field != "-" {
            let mut count = 0u32;
            for ch in hand_field.chars() {
                if let Some(digit) = ch.to_digit(10) {
                    count = count
                        .checked_mul(10)
                        .and_then(|n| n.checked_add(digit))
                        .ok_or(SfenError)?;
                    continue;
                }
                let (owner, kind) = piece_from_sfen(ch).ok_or(SfenError)?;
                let index = kind.hand_index().ok_or(SfenError)?;
                let amount = if count == 0 {
                    1
                } else {
                    u8::try_from(count).map_err(|_| SfenError)?
                };
                position.hands[usize::from(owner)][index] = position.hands[usize::from(owner)]
                    [index]
                    .checked_add(amount)
                    .ok_or(SfenError)?;
                count = 0;
            }
            if count != 0 {
                return Err(SfenError);
            }
        }
        Ok(position)
    }

    /// Piece on `square`, if occupied.
    pub fn piece_at(&self, square: u8) -> Option<Piece> {
        self.board.get(usize::from(square)).copied().flatten()
    }

    /// Current player to move.
    pub const fn side_to_move(&self) -> u8 {
        self.side
    }

    /// Pieces held by `owner`.
    pub fn hand_count(&self, owner: u8, kind: PieceKind) -> u8 {
        let Some(index) = kind.hand_index() else {
            return 0;
        };
        self.hands
            .get(usize::from(owner))
            .and_then(|hand| hand.get(index))
            .copied()
            .unwrap_or(0)
    }

    /// Set a piece in test/reference positions.
    pub fn set_piece(&mut self, square: u8, piece: Option<Piece>) -> bool {
        let Some(target) = self.board.get_mut(usize::from(square)) else {
            return false;
        };
        *target = piece;
        true
    }

    /// Set the side to move in test/reference positions.
    pub fn set_side_to_move(&mut self, side: u8) -> bool {
        if side > GOTE {
            return false;
        }
        self.side = side;
        true
    }

    /// Add a piece to a player's hand in a test/reference position.
    pub fn add_to_hand(&mut self, owner: u8, kind: PieceKind, count: u8) -> bool {
        let (Some(hand), Some(index)) = (self.hands.get_mut(usize::from(owner)), kind.hand_index())
        else {
            return false;
        };
        let Some(value) = hand[index].checked_add(count) else {
            return false;
        };
        hand[index] = value;
        true
    }

    /// The king square of `owner`, if present.
    pub fn king_square(&self, owner: u8) -> Option<u8> {
        self.board.iter().enumerate().find_map(|(sq, piece)| {
            piece
                .filter(|p| p.owner == owner && p.kind == PieceKind::King)
                .map(|_| sq as u8)
        })
    }

    /// Apply a move already validated by the move generator.
    pub(crate) fn play(&mut self, mv: Move) {
        let owner = self.side;
        if let Some(kind) = mv.drop {
            if let Some(index) = kind.hand_index() {
                self.hands[usize::from(owner)][index] =
                    self.hands[usize::from(owner)][index].saturating_sub(1);
            }
            self.board[usize::from(mv.to)] = Some(Piece::new(owner, kind));
        } else if let Some(mut piece) = self.board[usize::from(mv.from)] {
            if let Some(captured) = self.board[usize::from(mv.to)]
                && captured.kind != PieceKind::King
                && let Some(index) = captured.kind.hand_index()
            {
                self.hands[usize::from(owner)][index] =
                    self.hands[usize::from(owner)][index].saturating_add(1);
            }
            self.board[usize::from(mv.from)] = None;
            piece.promoted |= mv.promote;
            self.board[usize::from(mv.to)] = Some(piece);
        }
        self.side = 1 - owner;
    }

    /// Whether the king of `owner` is attacked.
    pub fn in_check(&self, owner: u8) -> bool {
        self.king_square(owner)
            .is_some_and(|king| self.is_attacked(king, 1 - owner))
    }

    /// Whether `square` is attacked by any piece of `attacker`.
    pub fn is_attacked(&self, square: u8, attacker: u8) -> bool {
        self.board.iter().enumerate().any(|(from, piece)| {
            piece.is_some_and(|p| p.owner == attacker && attacks(self, from as u8, square, p))
        })
    }
}

pub(crate) fn attacks(position: &Position, from: u8, to: u8, piece: Piece) -> bool {
    let (ff, fr, tf, tr) = (
        i16::from(from % 9),
        i16::from(from / 9),
        i16::from(to % 9),
        i16::from(to / 9),
    );
    let dx = tf - ff;
    let dy = tr - fr;
    let forward = if piece.owner == SENTE { -1 } else { 1 };
    let gold = (dy == forward && dx.abs() <= 1)
        || (dy == 0 && dx.abs() == 1)
        || (dy == -forward && dx == 0);
    let promoted_minor = piece.promoted
        && matches!(
            piece.kind,
            PieceKind::Pawn | PieceKind::Lance | PieceKind::Knight | PieceKind::Silver
        );
    if piece.kind == PieceKind::King {
        dx.abs() <= 1 && dy.abs() <= 1 && (dx != 0 || dy != 0)
    } else if piece.kind == PieceKind::Gold || promoted_minor {
        gold
    } else if piece.promoted
        && ((piece.kind == PieceKind::Rook && dx.abs() == 1 && dy.abs() == 1)
            || (piece.kind == PieceKind::Bishop && dx.abs() + dy.abs() == 1))
    {
        true
    } else {
        match piece.kind {
            PieceKind::Pawn => dx == 0 && dy == forward,
            PieceKind::Lance => dx == 0 && dy.signum() == forward && clear_ray(position, from, to),
            PieceKind::Knight => dx.abs() == 1 && dy == 2 * forward,
            PieceKind::Silver => {
                (dy == forward && dx.abs() <= 1) || (dy == -forward && dx.abs() == 1)
            }
            PieceKind::Gold | PieceKind::King => false,
            PieceKind::Bishop => dx.abs() == dy.abs() && dx != 0 && clear_ray(position, from, to),
            PieceKind::Rook => ((dx == 0) != (dy == 0)) && clear_ray(position, from, to),
        }
    }
}

pub(crate) fn clear_ray(position: &Position, from: u8, to: u8) -> bool {
    let (ff, fr, tf, tr) = (
        i16::from(from % 9),
        i16::from(from / 9),
        i16::from(to % 9),
        i16::from(to / 9),
    );
    let dx = (tf - ff).signum();
    let dy = (tr - fr).signum();
    let mut file = ff + dx;
    let mut rank = fr + dy;
    while file != tf || rank != tr {
        let square = usize::try_from(rank * 9 + file).unwrap_or(SQUARES);
        if position.board.get(square).is_none_or(Option::is_some) {
            return false;
        }
        file += dx;
        rank += dy;
    }
    true
}

fn piece_from_sfen(ch: char) -> Option<(u8, PieceKind)> {
    let owner = if ch.is_ascii_uppercase() { SENTE } else { GOTE };
    let kind = match ch.to_ascii_lowercase() {
        'p' => PieceKind::Pawn,
        'l' => PieceKind::Lance,
        'n' => PieceKind::Knight,
        's' => PieceKind::Silver,
        'g' => PieceKind::Gold,
        'b' => PieceKind::Bishop,
        'r' => PieceKind::Rook,
        'k' => PieceKind::King,
        _ => return None,
    };
    Some((owner, kind))
}
