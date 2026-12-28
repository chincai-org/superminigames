//! Per-player clocks for xiangqi (CLK-1 to CLK-3, CLK-5, CLK-6).
//!
//! The clock reads time only from the engine-supplied `at_ms`, never from the
//! wall clock (GAM-2), and it is the same logic for both seats. Xiangqi has no
//! CLK-4 exception: a flag is a loss on time.

use crate::state::{BLACK, RED};

/// The grace a legitimate move in flight still has (CLK-3).
///
/// It equals `LAG_CAP_MS` (SCP-4): the engine already clamps `lag_credit_ms`
/// to that value, so a move that was sent before the flag cannot be charged
/// more than the grace it was given.
pub const CLOCK_GRACE_MS: u32 = 1_000;

/// How long each player has to make their first move (CLK-6).
///
/// A player who has not moved by this plus `CLOCK_GRACE_MS` after their turn
/// starts loses the round. The first mover's turn starts with the round.
pub const FIRST_MOVE_TIMEOUT_MS: u32 = 30_000;

/// Both players' remaining time and whose turn started when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clocks {
    /// Milliseconds left, indexed by seat: 0 is Red, 1 is Black.
    remaining: [u32; 2],
    /// `at_ms` at which the player to move started their turn (CLK-2).
    turn_start_ms: u64,
    /// Whether each seat has made its first move of the round (CLK-6). Until
    /// then that seat's deadline is the earlier of the first-move timeout and
    /// the flag.
    first_move_done: [bool; 2],
}

impl Clocks {
    /// Fresh clocks for a round of `time_limit_ms` (CLK-1).
    ///
    /// Each side gets `time_limit_ms / 2`; Red, the first mover, gets the odd
    /// millisecond when the limit is odd, so the two always sum to
    /// `time_limit_ms`.
    pub fn new(time_limit_ms: u64) -> Self {
        let half = time_limit_ms / 2;
        let capped = |ms: u64| u32::try_from(ms).unwrap_or(u32::MAX);
        Self {
            remaining: [capped(time_limit_ms - half), capped(half)],
            turn_start_ms: 0,
            first_move_done: [false; 2],
        }
    }

    /// Milliseconds left for `seat` (CLK-1).
    pub fn remaining(&self, seat: u8) -> u32 {
        if seat == BLACK {
            self.remaining[1]
        } else {
            self.remaining[0]
        }
    }

    /// Both clocks, Red first, in the GME-10 event order.
    pub fn both(&self) -> [u32; 2] {
        self.remaining
    }

    /// `at_ms` at which the player to move started their turn (CLK-2).
    pub fn turn_start_ms(&self) -> u64 {
        self.turn_start_ms
    }

    /// Charge `seat` for a move arriving at `at_ms` with `lag_credit_ms`
    /// (CLK-2).
    ///
    /// Returns `true` when the charge exceeds the remaining time: the mover
    /// loses on time and the move is not applied. The caller only charges after
    /// the move is accepted, so a rejected move costs nothing (GAM-13).
    /// CLK-6: the first-move window is a grace period, so that move is not
    /// charged; a first move at or past the deadline loses on time.
    pub fn charge(&mut self, seat: u8, at_ms: u64, lag_credit_ms: u32) -> bool {
        let index = usize::from(seat == BLACK);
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

    /// The moment the player to move runs out of time (CLK-3):
    /// `turn_start_ms + remaining_ms + CLOCK_GRACE_MS`.
    ///
    /// CLK-6: until a seat has made its first move of the round, that seat's
    /// deadline is the earlier of the first-move timeout and the flag.
    pub fn wakeup_ms(&self, seat: u8) -> u64 {
        let flag = self.turn_start_ms + u64::from(self.remaining(seat)) + u64::from(CLOCK_GRACE_MS);
        let index = usize::from(seat == BLACK);
        if self.first_move_done[index] {
            return flag;
        }
        let first_move =
            self.turn_start_ms + u64::from(FIRST_MOVE_TIMEOUT_MS) + u64::from(CLOCK_GRACE_MS);
        flag.min(first_move)
    }
}

/// The seat that moves first in xiangqi: Red (GME-3, XQ-3).
pub const FIRST_MOVER: u8 = RED;
