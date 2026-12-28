//! Final match ranking (FIN-1).

#[allow(unused_imports)]
use vstd::prelude::*;

use crate::places::places_from_keys;

#[cfg(verus_keep_ghost)]
use crate::places::{key_lt, place_of};

verus! {

/// Ranking key of one player: `(removed, -total)`, compared lexicographically
/// exactly like SCR-3 (0 = Removed, 1 = Removed; higher totals compare smaller).
pub open spec fn rank_key(is_removed: bool, total: u32) -> (u8, i128) {
    (if is_removed { 1u8 } else { 0u8 }, (-(total as int)) as i128)
}

/// The ranking keys of all seated players, in seat order (FIN-1).
pub open spec fn rank_keys(removed: Seq<bool>, totals: Seq<u32>) -> Seq<(u8, i128)> {
    Seq::new(removed.len(), |i: int| rank_key(removed[i], totals[i]))
}

/// Final ranks for every seated player, in seat order (FIN-1).
///
/// The order is "Removed last, then `total_points` descending", keyed exactly
/// like SCR-3, so competition ranking comes from [`places_from_keys`]:
/// a Removed player ranks below every player who was never Removed whatever the
/// totals, and players share a rank only inside the same group with equal
/// totals (FIN-1 has no tiebreaker). Ties keep seat order because the output is
/// in input order.
pub fn rank_players(removed: &[bool], totals: &[u32]) -> (result: Vec<u32>)
    // FIN-1: the two slices describe the same seated players.
    requires
        removed.len() == totals.len(),
        // FIN-1: the seat count fits the `u32` rank type (technical bound).
        removed.len() < u32::MAX,
    // VER-14 (FIN-1): the ranking properties.
    ensures
        // FIN-1: one rank per seated player, in seat order.
        result@.len() == removed.len(),
        // FIN-1, VER-14: each rank is 1 plus the number of players that sort
        // strictly before it.
        forall|i: int| 0 <= i < removed@.len() ==> (result@[i] as int) == place_of(
            rank_keys(removed@, totals@),
            rank_key(removed@[i], totals@[i]),
        ),
        // FIN-1, VER-14: a Removed player never gets a better rank than a
        // player who was not Removed.
        forall|i: int, j: int| #![trigger removed@[i], removed@[j]] 0 <= i < removed@.len()
            && 0 <= j < removed@.len() && removed@[i] && !removed@[j] ==> result@[i] >= result@[j],
        // FIN-1, VER-14: equal totals in the same Removed state get equal ranks.
        forall|i: int, j: int| #![trigger totals@[i], totals@[j]] 0 <= i < removed@.len()
            && 0 <= j < removed@.len() && removed@[i] == removed@[j] && totals@[i] == totals@[j]
            ==> result@[i] == result@[j],
        // FIN-1, VER-14: a higher total in the same Removed state never gets a
        // worse rank.
        forall|i: int, j: int| #![trigger totals@[i], totals@[j]] 0 <= i < removed@.len()
            && 0 <= j < removed@.len() && removed@[i] == removed@[j] && totals@[i] > totals@[j]
            ==> result@[i] <= result@[j],
{
    let mut keys: Vec<(u8, i128)> = Vec::new();
    let mut i: usize = 0;
    while i < removed.len()
        invariant
            i <= removed.len(),
            removed.len() == totals.len(),
            removed.len() < u32::MAX,
            keys@.len() == i,
            forall|j: int| 0 <= j < i ==> keys@[j] == rank_key(removed@[j], totals@[j]),
        decreases removed.len() - i,
    {
        let r: u8 = if removed[i] {
            1
        } else {
            0
        };
        let key: (u8, i128) = (r, -(totals[i] as i128));
        keys.push(key);
        i += 1;
    }
    proof {
        assert(keys@ =~= rank_keys(removed@, totals@));
    }
    let places = places_from_keys(&keys);
    let mut result: Vec<u32> = Vec::new();
    let mut i: usize = 0;
    while i < places.len()
        invariant
            i <= places.len(),
            removed.len() == totals.len(),
            removed.len() < u32::MAX,
            places@.len() == removed@.len(),
            keys@.len() == removed@.len(),
            keys@ =~= rank_keys(removed@, totals@),
            result@.len() == i,
            forall|j: int| #![trigger places@[j]] 0 <= j < places@.len() ==> (
                (places@[j].0 as int) == place_of(keys@, keys@[j]) && 1 <= places@[j].0
                    && places@[j].0 <= keys@.len()
            ),
            forall|j: int| 0 <= j < i ==> (result@[j] as int) == place_of(keys@, keys@[j]),
        decreases places.len() - i,
    {
        assert(places@.len() == keys@.len());
        let (place, _group) = places[i];
        assert(places@[i as int] == (place, _group));
        assert(places@[i as int].0 == place);
        assert(places@[i as int].1 == places@[i as int].1);
        assert((place as int) == place_of(keys@, keys@[i as int]));
        assert((place as int) <= keys@.len());
        assert((place as int) <= removed@.len());
        assert(place <= removed.len());
        assert(place < u32::MAX);
        let r: u32 = place as u32;
        result.push(r);
        i += 1;
    }
    proof {
        assert(keys@ == rank_keys(removed@, totals@));
        assert forall|i: int| 0 <= i < removed@.len() implies (result@[i] as int) == place_of(
            rank_keys(removed@, totals@),
            rank_key(removed@[i], totals@[i]),
        ) by {
            assert(keys@[i] == rank_key(removed@[i], totals@[i]));
        }
        assert forall|i: int, j: int| #![trigger removed@[i], removed@[j]] 0 <= i < removed@.len()
            && 0 <= j < removed@.len() && removed@[i] && !removed@[j] implies result@[i]
            >= result@[j] by {
            assert(keys@[i] == rank_key(removed@[i], totals@[i]));
            assert(keys@[j] == rank_key(removed@[j], totals@[j]));
            assert(key_lt(keys@[j], keys@[i]));
            assert(places@[j].0 < places@[i].0);
        }
        assert forall|i: int, j: int| #![trigger totals@[i], totals@[j]] 0 <= i < removed@.len()
            && 0 <= j < removed@.len() && removed@[i] == removed@[j] && totals@[i] == totals@[j]
            implies result@[i] == result@[j] by {
            assert(keys@[i] == rank_key(removed@[i], totals@[i]));
            assert(keys@[j] == rank_key(removed@[j], totals@[j]));
            assert(keys@[i] == keys@[j]);
            assert(places@[i] == places@[j]);
        }
        assert forall|i: int, j: int| #![trigger totals@[i], totals@[j]] 0 <= i < removed@.len()
            && 0 <= j < removed@.len() && removed@[i] == removed@[j] && totals@[i] > totals@[j]
            implies result@[i] <= result@[j] by {
            assert(keys@[i] == rank_key(removed@[i], totals@[i]));
            assert(keys@[j] == rank_key(removed@[j], totals@[j]));
            assert(key_lt(keys@[i], keys@[j]));
            assert(places@[i].0 < places@[j].0);
        }
    }
    result
}

/// Adds a round's points to a running total (SCR-10).
///
/// Totals are `u32` and points are added only for `Scored` rounds. A round
/// awards at most `POINTS_SCALE` points (SCR-6, VER-14) and a match has at most
/// 100 rounds, so the total stays below `12 * 100` and cannot overflow; the
/// `requires` clauses restate that precondition instead of hiding a wrap.
pub fn add_points(total: u32, points: u32) -> (result: u32)
    // SCR-10: a round awards at most POINTS_SCALE points, and the total was
    // within 100 rounds of 12 points each (SCR-10).
    requires
        points <= crate::points::POINTS_SCALE,
        total <= crate::points::POINTS_SCALE * 100,
    // SCR-10, VER-14: the total grows by exactly the points and never overflows.
    ensures
        total <= crate::points::POINTS_SCALE * 100,
        result == total + points,
        result <= crate::points::POINTS_SCALE * 101,
{
    total + points
}

}
