//! Display-only clock countdown (LAT-8, UIX-4).
//!
//! The server and the game crates own the clocks (GAM-2, CLK-2): every
//! broadcast carries the remaining milliseconds each participant had when the
//! move was applied, and this module only subtracts the time that passed since
//! that broadcast so the match screen can tick (UIX-4). Nothing here is ever
//! fed back into a decision, and a local guess can therefore never cost anyone
//! clock time (LAT-8).

/// The clocks to show now, in participant order, the first mover first (UIX-4).
///
/// `side_to_move` names the seat whose clock runs, which the game crate's own
/// replay reports; `first_move_pending` is true while that seat still owes the
/// first move of the round (CLK-6), when the game crate has not begun charging
/// it; `elapsed_ms` is the time the shell measured since the last broadcast
/// reached it. Only the running seat is charged, and the countdown saturates at
/// zero instead of going negative. When the seat is unknown (no round, a
/// finished game, a lost replay) the last reported values are returned unchanged
/// rather than guessed (LAT-8).
pub fn remaining_ms(
    clocks_ms: [u32; 2],
    side_to_move: Option<u8>,
    first_move_pending: bool,
    elapsed_ms: u64,
) -> [u32; 2] {
    if first_move_pending {
        return clocks_ms;
    }
    let running = side_to_move
        .map(usize::from)
        .filter(|seat| *seat < clocks_ms.len());
    let mut shown = clocks_ms;
    if let Some(seat) = running {
        let left = u64::from(clocks_ms[seat]).saturating_sub(elapsed_ms);
        shown[seat] = u32::try_from(left).unwrap_or(u32::MAX);
    }
    shown
}

/// A clock as a player reads it: `m:ss`, or `h:mm:ss` from an hour up (UIX-4).
///
/// The value is rounded up to the next whole second, so a clock that still has
/// time never shows `0:00` and a flag shows `0:00` only at exactly zero.
pub fn format_ms(ms: u32) -> String {
    let total_secs = u64::from(ms).div_ceil(1_000);
    let hours = total_secs / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
