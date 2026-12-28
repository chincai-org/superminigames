//! Splitting a game broadcast payload (GME-10).
//!
//! Each game crate's `encode_event` writes the applied action bytes, then both
//! remaining clocks as `u32` little-endian, then a state byte, and its doc
//! comment is the only description of that layout ("a client reads the last nine
//! bytes as `[clocks; 8][state; 1]`"). The client keeps the split in one place
//! so the clock display (LAT-8, UIX-4) and the legal-move replay (UIX-9) read
//! the same bytes.

/// Bytes every broadcast appends to the action: two `u32` clocks and the state byte.
pub const SUFFIX_BYTES: usize = 9;

/// One decoded game broadcast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broadcast<'a> {
    /// The action the game applied, as the bytes a client would have sent (GME-10).
    pub action: &'a [u8],
    /// Remaining time in milliseconds, in participant order: the first mover first (LAT-8).
    pub clocks_ms: [u32; 2],
    /// The state byte: `0` while the game runs, `1`/`2` the winner, `3` a draw (GME-10).
    pub state: u8,
}

/// Split a broadcast payload, or `None` when it is shorter than the fixed suffix.
pub fn split(payload: &[u8]) -> Option<Broadcast<'_>> {
    let action_len = payload.len().checked_sub(SUFFIX_BYTES)?;
    let (action, suffix) = payload.split_at(action_len);
    Some(Broadcast {
        action,
        clocks_ms: [clock(suffix.get(0..4)?)?, clock(suffix.get(4..8)?)?],
        state: *suffix.get(8)?,
    })
}

/// One little-endian `u32` clock.
fn clock(bytes: &[u8]) -> Option<u32> {
    let fixed: [u8; 4] = bytes.try_into().ok()?;
    Some(u32::from_le_bytes(fixed))
}
