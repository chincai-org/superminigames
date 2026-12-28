//! Per-player clocks for Shogi (CLK-1 to CLK-6).

use crate::state::{GOTE, SENTE};

/// Grace for an in-flight legal move (CLK-3).
pub const CLOCK_GRACE_MS: u32 = 1_000;

/// How long each player has to make their first move (CLK-6).
///
/// A player who has not moved by this plus `CLOCK_GRACE_MS` after their turn
/// starts loses the round. The first mover's turn starts with the round.
pub const FIRST_MOVE_TIMEOUT_MS: u32 = 30_000;

/// Both players' remaining time and the active turn's start time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clocks {
    /// Milliseconds remaining, Sente first then Gote.
    remaining: [u32; 2],
    turn_start_ms: u64,
    /// Whether each seat has made its first move of the round (CLK-6). Until
    /// then that seat's deadline is the earlier of the first-move timeout and
    /// the flag.
    first_move_done: [bool; 2],
}

impl Clocks {
    /// Split the time limit between players; Sente receives any odd millisecond.
    pub fn new(time_limit_ms: u64) -> Self {
        let half = time_limit_ms / 2;
        let capped = |ms: u64| u32::try_from(ms).unwrap_or(u32::MAX);
        Self {
            remaining: [capped(time_limit_ms - half), capped(half)],
            turn_start_ms: 0,
            first_move_done: [false; 2],
        }
    }

    /// Milliseconds left for `seat`.
    pub fn remaining(&self, seat: u8) -> u32 {
        self.remaining[usize::from(seat == GOTE)]
    }

    /// Both clocks, Sente first (GME-10).
    pub const fn both(&self) -> [u32; 2] {
        self.remaining
    }

    /// `at_ms` when the side to move started its turn.
    pub const fn turn_start_ms(&self) -> u64 {
        self.turn_start_ms
    }

    /// Charge the active player; true means the charge exceeded the balance.
    /// CLK-6: the first-move window is a grace period, so that move is not
    /// charged; a first move at or past the deadline loses on time.
    pub fn charge(&mut self, seat: u8, at_ms: u64, lag_credit_ms: u32) -> bool {
        let index = usize::from(seat == GOTE);
        let elapsed = at_ms.saturating_sub(self.turn_start_ms);
        if !self.first_move_done[index] {
            // CLK-6: the first-move window is a grace period, so the mover is not
            // charged for it. A first move at or past the deadline loses on time.
            if elapsed >= u64::from(FIRST_MOVE_TIMEOUT_MS) + u64::from(CLOCK_GRACE_MS) {
                self.remaining[index] = 0;
                return true;
            }
            self.first_move_done[index] = true;
            self.turn_start_ms = at_ms;
            return false;
        }
        let charge = elapsed.saturating_sub(u64::from(lag_credit_ms));
        if charge > u64::from(self.remaining[index]) {
            self.remaining[index] = 0;
            return true;
        }
        self.remaining[index] -= charge as u32;
        self.turn_start_ms = at_ms;
        false
    }

    /// Moment the current player's clock reaches zero, including grace.
    ///
    /// CLK-6: until a seat has made its first move of the round, that seat's
    /// deadline is the earlier of the first-move timeout and the flag.
    pub fn wakeup_ms(&self, seat: u8) -> u64 {
        let flag = self
            .turn_start_ms
            .saturating_add(u64::from(self.remaining(seat)))
            .saturating_add(u64::from(CLOCK_GRACE_MS));
        let index = usize::from(seat == GOTE);
        if self.first_move_done[index] {
            return flag;
        }
        let first_move = self
            .turn_start_ms
            .saturating_add(u64::from(FIRST_MOVE_TIMEOUT_MS))
            .saturating_add(u64::from(CLOCK_GRACE_MS));
        flag.min(first_move)
    }
}

/// The seat that moves first in shogi: Sente (GME-3, SHG-3).
pub const FIRST_MOVER: u8 = SENTE;
