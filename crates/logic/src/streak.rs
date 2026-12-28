//! Absence streak at a round start (PRS-2, PRS-3).

#[allow(unused_imports)]
use vstd::prelude::*;

verus! {

/// New `(absent_streak, removed)` for one InMatch player at a round start.
///
/// PRS-2: Present resets the streak to 0. PRS-3: absent adds 1 and the player is
/// removed exactly when the new streak reaches `k`. The addition saturates, so a
/// streak can never wrap (VER-14). Only round-start checks call this (PRS-8).
pub fn next_streak(streak: u32, present: bool, k: u32) -> (r: (u32, bool))
    // PRS-3: the removal threshold is 1..=10 (K in config, DEC-6); a threshold
    // of 0 would mean "removed even when Present" (PRS-3).
    requires
        k >= 1,
    // VER-14 (PRS-2, PRS-3): the three clauses below are the streak rules.
    ensures
        // PRS-2: Present resets the streak to 0 and removes nobody.
        present ==> r.0 == 0 && !r.1,
        // PRS-3, VER-14: absent adds 1 without wrapping.
        !present ==> (
            (streak < u32::MAX ==> r.0 as int == streak as int + 1)
                && (streak == u32::MAX ==> r.0 == u32::MAX)
        ),
        // PRS-3, VER-14: the player is removed exactly when the new streak is >= k.
        r.1 == (r.0 >= k),
{
    if present {
        (0, false)
    } else {
        // Saturating add written out so the proof sees the bound (PRS-3).
        let next = if streak == u32::MAX { u32::MAX } else { streak + 1 };
        (next, next >= k)
    }
}

} // verus!
