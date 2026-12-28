//! Points per place and per round (SCR-6, SCR-7, SCR-11).

#[allow(unused_imports)]
use vstd::prelude::*;

use crate::places::places_from_keys;

#[cfg(verus_keep_ghost)]
use crate::places::{count_eq, count_lt, group_of, key_eq, key_lt, place_of, sum_eq, sum_lt};

verus! {

/// Points are integers at scale 12; scoring never uses floating point
/// (SCR-6, SCR-10, CI-3).
pub const POINTS_SCALE: u32 = 12;

/// Base points of a single place `q` out of `n` (SCR-6).
pub open spec fn base_points(n: int, q: int) -> int {
    12 * (n - q) / (n - 1)
}

/// Sum of the base points of the places `p .. p + g - 1` (SCR-6).
pub open spec fn sum_base(n: int, p: int, g: int) -> int {
    if g <= 0 {
        0
    } else if g == 1 {
        base_points(n, p)
    } else if g == 2 {
        base_points(n, p) + base_points(n, p + 1)
    } else if g == 3 {
        base_points(n, p) + base_points(n, p + 1) + base_points(n, p + 2)
    } else {
        base_points(n, p) + base_points(n, p + 1) + base_points(n, p + 2) + base_points(n, p + 3)
    }
}

/// Points of a tie group of size `g` at place `p` out of `n` (SCR-6).
pub open spec fn points_formula(n: int, p: int, g: int) -> int {
    6 * (2 * n + 1 - 2 * p - g) / (n - 1)
}

/// The integer factor `6 / (n - 1)` of SCR-6: for `n` in 2..=4 the division is
/// exact (6, 3 or 2), which is why a tie group's points have no remainder.
pub open spec fn points_factor(n: int) -> int {
    6int / (n - 1)
}

/// `6 / (n - 1)` is an exact integer factor for `n` in 2..=4 (SCR-6).
proof fn lemma_points_factor(n: int)
    // REQ: SCR-6
    requires
        2 <= n <= 4,
    // REQ: SCR-6
    ensures
        points_factor(n) * (n - 1) == 6,
{
    if n == 2 {
        assert(points_factor(2) == 6) by (compute);
        assert(points_factor(2) * (2 - 1) == 6);
    } else if n == 3 {
        assert(points_factor(3) == 3) by (compute);
        assert(points_factor(3) * (3 - 1) == 6);
    } else {
        assert(points_factor(4) == 2) by (compute);
        assert(points_factor(4) * (4 - 1) == 6);
    }
}

/// Sum of a sequence of point values (SCR-11).
pub open spec fn sum_points(v: Seq<u32>) -> int
    decreases v.len(),
{
    if v.len() == 0 {
        0
    } else {
        sum_points(v.drop_last()) + v.last() as int
    }
}

/// Pushing a value onto a sequence adds it to `sum_points` (SCR-11).
proof fn lemma_sum_points_push(v: Seq<u32>, x: u32)
    // REQ: SCR-11
    ensures
        sum_points(v.push(x)) == sum_points(v) + x as int,
{
    assert(v.push(x).drop_last() =~= v);
    assert(v.push(x).last() == x);
}

proof fn lemma_points(n: int, p: int, g: int)
    // REQ: SCR-6, SCR-7, SCR-8
    requires
        2 <= n <= 4,
        p >= 1,
        g >= 1,
        p + g - 1 <= n,
    // REQ: SCR-6, SCR-7, SCR-8
    ensures
        (g * points_formula(n, p, g)) == sum_base(n, p, g),
        points_formula(n, p, g) <= 12,
        points_formula(n, p, g) >= 0,
        (g == 1 && p == 1) ==> points_formula(n, p, g) == 12,
        (g == 1 && p == n) ==> points_formula(n, p, g) == 0,
        points_formula(n, p, g) == points_factor(n) * (2 * n + 1 - 2 * p - g),
{
    if n == 2 {
        if p == 1 {
            if g == 1 {
                assert(points_formula(2, 1, 1) == 12) by (compute);
            assert(points_formula(2, 1, 1) == 6 * (2 * 2 + 1 - 2 * 1 - 1)) by (compute);
                assert(sum_base(2, 1, 1) == 12) by (compute);
            } else {
                assert(g == 2);
                assert(points_formula(2, 1, 2) == 6) by (compute);
            assert(points_formula(2, 1, 2) == 6 * (2 * 2 + 1 - 2 * 1 - 2)) by (compute);
                assert(sum_base(2, 1, 2) == 12) by (compute);
            }
        } else {
            assert(p == 2);
            assert(g == 1);
            assert(points_formula(2, 2, 1) == 0) by (compute);
            assert(points_formula(2, 2, 1) == 6 * (2 * 2 + 1 - 2 * 2 - 1)) by (compute);
            assert(sum_base(2, 2, 1) == 0) by (compute);
        }
    } else if n == 3 {
        if p == 1 {
            if g == 1 {
                assert(points_formula(3, 1, 1) == 12) by (compute);
            assert(points_formula(3, 1, 1) == 3 * (2 * 3 + 1 - 2 * 1 - 1)) by (compute);
                assert(sum_base(3, 1, 1) == 12) by (compute);
            } else if g == 2 {
                assert(points_formula(3, 1, 2) == 9) by (compute);
            assert(points_formula(3, 1, 2) == 3 * (2 * 3 + 1 - 2 * 1 - 2)) by (compute);
                assert(sum_base(3, 1, 2) == 18) by (compute);
            } else {
                assert(g == 3);
                assert(points_formula(3, 1, 3) == 6) by (compute);
            assert(points_formula(3, 1, 3) == 3 * (2 * 3 + 1 - 2 * 1 - 3)) by (compute);
                assert(sum_base(3, 1, 3) == 18) by (compute);
            }
        } else if p == 2 {
            if g == 1 {
                assert(points_formula(3, 2, 1) == 6) by (compute);
            assert(points_formula(3, 2, 1) == 3 * (2 * 3 + 1 - 2 * 2 - 1)) by (compute);
                assert(sum_base(3, 2, 1) == 6) by (compute);
            } else {
                assert(g == 2);
                assert(points_formula(3, 2, 2) == 3) by (compute);
            assert(points_formula(3, 2, 2) == 3 * (2 * 3 + 1 - 2 * 2 - 2)) by (compute);
                assert(sum_base(3, 2, 2) == 6) by (compute);
            }
        } else {
            assert(p == 3);
            assert(g == 1);
            assert(points_formula(3, 3, 1) == 0) by (compute);
            assert(points_formula(3, 3, 1) == 3 * (2 * 3 + 1 - 2 * 3 - 1)) by (compute);
            assert(sum_base(3, 3, 1) == 0) by (compute);
        }
    } else {
        assert(n == 4);
        if p == 1 {
            if g == 1 {
                assert(points_formula(4, 1, 1) == 12) by (compute);
            assert(points_formula(4, 1, 1) == 2 * (2 * 4 + 1 - 2 * 1 - 1)) by (compute);
                assert(sum_base(4, 1, 1) == 12) by (compute);
            } else if g == 2 {
                assert(points_formula(4, 1, 2) == 10) by (compute);
            assert(points_formula(4, 1, 2) == 2 * (2 * 4 + 1 - 2 * 1 - 2)) by (compute);
                assert(sum_base(4, 1, 2) == 20) by (compute);
            } else if g == 3 {
                assert(points_formula(4, 1, 3) == 8) by (compute);
            assert(points_formula(4, 1, 3) == 2 * (2 * 4 + 1 - 2 * 1 - 3)) by (compute);
                assert(sum_base(4, 1, 3) == 24) by (compute);
            } else {
                assert(g == 4);
                assert(points_formula(4, 1, 4) == 6) by (compute);
            assert(points_formula(4, 1, 4) == 2 * (2 * 4 + 1 - 2 * 1 - 4)) by (compute);
                assert(sum_base(4, 1, 4) == 24) by (compute);
            }
        } else if p == 2 {
            if g == 1 {
                assert(points_formula(4, 2, 1) == 8) by (compute);
            assert(points_formula(4, 2, 1) == 2 * (2 * 4 + 1 - 2 * 2 - 1)) by (compute);
                assert(sum_base(4, 2, 1) == 8) by (compute);
            } else if g == 2 {
                assert(points_formula(4, 2, 2) == 6) by (compute);
            assert(points_formula(4, 2, 2) == 2 * (2 * 4 + 1 - 2 * 2 - 2)) by (compute);
                assert(sum_base(4, 2, 2) == 12) by (compute);
            } else {
                assert(g == 3);
                assert(points_formula(4, 2, 3) == 4) by (compute);
            assert(points_formula(4, 2, 3) == 2 * (2 * 4 + 1 - 2 * 2 - 3)) by (compute);
                assert(sum_base(4, 2, 3) == 12) by (compute);
            }
        } else if p == 3 {
            if g == 1 {
                assert(points_formula(4, 3, 1) == 4) by (compute);
            assert(points_formula(4, 3, 1) == 2 * (2 * 4 + 1 - 2 * 3 - 1)) by (compute);
                assert(sum_base(4, 3, 1) == 4) by (compute);
            } else {
                assert(g == 2);
                assert(points_formula(4, 3, 2) == 2) by (compute);
            assert(points_formula(4, 3, 2) == 2 * (2 * 4 + 1 - 2 * 3 - 2)) by (compute);
                assert(sum_base(4, 3, 2) == 4) by (compute);
            }
        } else {
            assert(p == 4);
            assert(g == 1);
            assert(points_formula(4, 4, 1) == 0) by (compute);
            assert(points_formula(4, 4, 1) == 2 * (2 * 4 + 1 - 2 * 4 - 1)) by (compute);
            assert(sum_base(4, 4, 1) == 0) by (compute);
        }
    }
}


/// Points for a tie group of `group` participants starting at `place` (SCR-6).
///
/// A tied group receives the average of the base points of the places it
/// occupies; at scale 12 that average has no remainder for `n` in 2..=4.
pub fn points_for_place(n: usize, place: usize, group: usize) -> (r: u32)
    // SCR-6, SCR-7, SCR-8: the preconditions of the scoring formula.
    requires
        // SCR-6: the formula is defined for 2 <= n <= 4.
        2 <= n <= 4,
        // SCR-6: the tie group occupies real places.
        place >= 1,
        group >= 1,
        place + group - 1 <= n,
    // VER-14 (SCR-6, SCR-7, SCR-8): the points properties.
    ensures
        // SCR-6: the result is the average of the base points of the group's
        // places, with no remainder.
        (r as int) == points_formula(n as int, place as int, group as int),
        (group as int) * (r as int) == sum_base(n as int, place as int, group as int),
        // SCR-6, SCR-7: no place awards more than the scale.
        r <= 12,
        // SCR-6, SCR-7: first place alone awards 12, last place alone awards 0.
        (group == 1 && place == 1) ==> r == 12,
        (group == 1 && place == n) ==> r == 0,
        // SCR-7, VER-14: for groups of size 1 the result never increases as
        // the place grows.
        (group == 1 && place < n) ==> (r as int) >= points_formula(
            n as int,
            place as int + 1,
            1,
        ),
{
    proof {
        lemma_points(n as int, place as int, group as int);
        if group == 1 && place < n {
            lemma_points_single_monotone(n as int, place as int, place as int + 1);
        }
    }
    let (n32, p32, g32) = (n as u32, place as u32, group as u32);
    assert(2 * p32 + g32 <= 2 * n32 + 1);
    6 * (2 * n32 + 1 - 2 * p32 - g32) / (n32 - 1)
}

/// `points_factor(n)` is positive for `n` in 2..=4 (SCR-6).
proof fn lemma_points_factor_pos(n: int)
    // REQ: SCR-6
    requires
        2 <= n <= 4,
    // REQ: SCR-6
    ensures
        points_factor(n) >= 1,
{
    lemma_points_factor(n);
    if n == 2 {
        assert(points_factor(2) == 6) by (compute);
        assert(points_factor(2) * (2 - 1) == 6);
    } else if n == 3 {
        assert(points_factor(3) == 3) by (compute);
        assert(points_factor(3) * (3 - 1) == 6);
    } else {
        assert(points_factor(4) == 2) by (compute);
        assert(points_factor(4) * (4 - 1) == 6);
    }
}

/// `points_factor(n)` is one of the three exact factors 6, 3, 2 (SCR-6).
proof fn lemma_points_factor_cases(n: int)
    // REQ: SCR-6
    requires
        2 <= n <= 4,
    // REQ: SCR-6
    ensures
        points_factor(n) == 2 || points_factor(n) == 3 || points_factor(n) == 6,
{
    lemma_points_factor(n);
    if n == 2 {
        assert(points_factor(2) == 6) by (compute);
    } else if n == 3 {
        assert(points_factor(3) == 3) by (compute);
    } else {
        assert(points_factor(4) == 2) by (compute);
    }
}

/// The unscaled score weight of a place and group (SCR-6):
/// `2 * n + 1 - 2 * place - group`, so `points = points_factor(n) * weight`.
pub open spec fn weight(n: int, p: int, g: int) -> int {
    2 * n + 1 - 2 * p - g
}

/// Sum of the score weights of the first `m` keys of `s` (SCR-11).
pub open spec fn sum_weights(s: Seq<(u8, i128)>, n: int, m: int) -> int
    decreases m,
{
    if m <= 0 {
        0
    } else {
        sum_weights(s, n, m - 1) + weight(n, place_of(s, s[m - 1]), group_of(s, s[m - 1]))
    }
}

/// The closed form of `sum_weights` (SCR-11).
proof fn lemma_sum_weights_closed(s: Seq<(u8, i128)>, n: int, m: int)
    // REQ: SCR-11
    requires
        0 <= m <= s.len(),
        s.len() as int == n,
        2 <= n <= 4,
    // REQ: SCR-11
    ensures
        sum_weights(s, n, m) == m * (2 * n + 1) - 2 * (m + sum_lt(s, m)) - sum_eq(s, m),
    decreases m,
{
    if m == 0 {
    } else {
        lemma_sum_weights_closed(s, n, m - 1);
        if n == 2 {
            assert(m * 5 == (m - 1) * 5 + 5);
        } else if n == 3 {
            assert(m * 7 == (m - 1) * 7 + 7);
        } else {
            assert(m * 9 == (m - 1) * 9 + 9);
        }
    }
}

/// For groups of size 1 the points never increase as the place grows (SCR-7).
proof fn lemma_points_single_monotone(n: int, p1: int, p2: int)
    // REQ: SCR-7
    requires
        2 <= n <= 4,
        1 <= p1 < p2 <= n,
    // REQ: SCR-7
    ensures
        points_formula(n, p1, 1) >= points_formula(n, p2, 1),
{
    lemma_points(n, p1, 1);
    lemma_points(n, p2, 1);
    lemma_points_factor(n);
    if n == 2 {
        assert(points_formula(2, 1, 1) == 12) by (compute);
        assert(points_formula(2, 2, 1) == 0) by (compute);
    } else if n == 3 {
        assert(points_formula(3, 1, 1) == 12) by (compute);
        assert(points_formula(3, 2, 1) == 6) by (compute);
        assert(points_formula(3, 3, 1) == 0) by (compute);
    } else {
        assert(points_formula(4, 1, 1) == 12) by (compute);
        assert(points_formula(4, 2, 1) == 8) by (compute);
        assert(points_formula(4, 3, 1) == 4) by (compute);
        assert(points_formula(4, 4, 1) == 0) by (compute);
    }
}


/// Points for every key, in input order (SCR-4, SCR-6, SCR-11).
#[allow(unused_variables, unused_assignments)]
pub fn round_points(keys: &[(u8, i128)]) -> (result: Vec<u32>)
    // SCR-6, SCR-11: a scored round has 2..=4 participants (T-SCR-11).
    requires
        2 <= keys.len() <= 4,
    // VER-14 (SCR-4, SCR-6, SCR-11): the round-points properties.
    ensures
        // SCR-4: one entry per key, in input order.
        result@.len() == keys@.len(),
        // SCR-4, SCR-6: every entry is the place/group formula.
        forall|i: int| 0 <= i < keys@.len() ==> (result@[i] as int) == points_formula(
            keys@.len() as int,
            place_of(keys@, keys@[i]),
            group_of(keys@, keys@[i]),
        ),
        // SCR-11, VER-14: the points sum to exactly 6 * n.
        sum_points(result@) == 6 * (keys@.len() as int),
        // SCR-4, VER-14: equal keys get equal points.
        forall|i: int, j: int| 0 <= i < keys@.len() && 0 <= j < keys@.len() && keys@[i] == keys@[j]
            ==> result@[i] == result@[j],
        // SCR-6, VER-14: a strictly smaller key never gets fewer points.
        forall|i: int, j: int| 0 <= i < keys@.len() && 0 <= j < keys@.len() && key_lt(
            keys@[i],
            keys@[j],
        ) ==> result@[i] >= result@[j],
{
    let n = keys.len();
    let places = places_from_keys(keys);
    let mut result: Vec<u32> = Vec::new();
    let mut acc: u32 = 0;
    let mut i: usize = 0;
    proof {
        lemma_points_factor(n as int);
        assert(points_factor(n as int) == points_factor(n as int));
        assert(sum_lt(keys@, 0) == 0);
        assert(sum_eq(keys@, 0) == 0);
        assert(i == 0);
        assert((acc as int) == 0);
        assert((i as int) == 0);
        assert((i as int) * (2 * n as int + 1) == 0);
        assert(2 * ((i as int) + sum_lt(keys@, i as int)) == 0);
        assert(sum_eq(keys@, i as int) == 0);
        assert((i as int) * (2 * n as int + 1) - 2 * ((i as int) + sum_lt(keys@, i as int))
            - sum_eq(keys@, i as int) == 0);
        assert((points_factor(n as int)) * 0 == 0);
    }
    while i < n
        invariant
            i <= n,
            n == keys.len(),
            2 <= n <= 4,
            places@.len() == n,
            result@.len() == i,
            acc as int == sum_points(result@),
            (acc as int) <= 12 * (i as int),
            (acc as int) == (points_factor(n as int)) * sum_weights(keys@, n as int, i as int),
            forall|j: int| 0 <= j < n ==> (places@[j].0 as int) == place_of(keys@, keys@[j]),
            forall|j: int| 0 <= j < n ==> (places@[j].1 as int) == group_of(keys@, keys@[j]),
            forall|j: int| 0 <= j < n ==> places@[j].0 >= 1 && places@[j].1 >= 1 && places@[j].0
                + places@[j].1 - 1 <= n,
            forall|j: int| 0 <= j < i ==> (result@[j] as int) == points_formula(
                n as int,
                places@[j].0 as int,
                places@[j].1 as int,
            ),
        decreases n - i,
    {
        let (place, group) = places[i];
        let pts = points_for_place(n, place, group);
        proof {
            assert((place as int) == place_of(keys@, keys@[i as int]));
            assert((group as int) == group_of(keys@, keys@[i as int]));
            assert((pts as int) == points_formula(n as int, place as int, group as int));
            lemma_points(n as int, place as int, group as int);
            assert(points_formula(n as int, place as int, group as int) == (points_factor(n as int)) * weight(
                n as int,
                place as int,
                group as int,
            ));
            assert((pts as int) == (points_factor(n as int)) * weight(
                n as int,
                place_of(keys@, keys@[i as int]),
                group_of(keys@, keys@[i as int]),
            ));
            assert(sum_weights(keys@, n as int, i as int + 1) == sum_weights(
                keys@,
                n as int,
                i as int,
            ) + weight(
                n as int,
                place_of(keys@, keys@[i as int]),
                group_of(keys@, keys@[i as int]),
            ));
            assert((acc + pts) as int == (acc as int) + (pts as int));
            let w_prev = sum_weights(keys@, n as int, i as int);
            let w_now = weight(
                n as int,
                place_of(keys@, keys@[i as int]),
                group_of(keys@, keys@[i as int]),
            );
            assert((points_factor(n as int)) * w_prev + (points_factor(n as int)) * w_now == (points_factor(n as int)) * (
            w_prev + w_now)) by (nonlinear_arith);
            assert((acc + pts) as int == (points_factor(n as int)) * sum_weights(
                keys@,
                n as int,
                i as int + 1,
            ));
            assert((acc + pts) as int <= 12 * ((i as int) + 1));
        }
        proof {
            lemma_sum_points_push(result@, pts);
        }
        acc += pts;
        result.push(pts);
        i += 1;
    }
    proof {
        assert(i as int == n as int);
        lemma_sum_weights_closed(keys@, n as int, n as int);
        lemma_points_factor(n as int);
        let a = sum_lt(keys@, n as int);
        let e = sum_eq(keys@, n as int);
        let f = points_factor(n as int);
        lemma_sum_identity_n(keys@);
        assert(2 * a + e == (n as int) * (n as int));
        assert(sum_weights(keys@, n as int, n as int) == (n as int) * (2 * n as int + 1) - 2 * (
        (n as int) + a) - e);
        assert((acc as int) == f * sum_weights(keys@, n as int, n as int));
        lemma_points_factor_cases(n as int);
        assert(f * (n as int - 1) == 6);
        if n == 2 {
            assert(points_factor(2) == 6) by (compute);
            assert((n as int) == 2);
            assert((n as int) * (n as int) == 2 * 2);
            assert(2 * 2 == 4);
            assert((n as int) * (n as int) == 4);
            assert(2 * a + e == 4);
            assert(sum_weights(keys@, 2, 2) == 2 * 5 - 2 * (2 + a) - e);
            assert(2 * 5 - 2 * (2 + a) - e == 2);
            assert(f == 6);
            assert(f * 2 == 12);
        } else if n == 3 {
            assert(points_factor(3) == 3) by (compute);
            assert((n as int) == 3);
            assert((n as int) * (n as int) == 3 * 3);
            assert(3 * 3 == 9);
            assert((n as int) * (n as int) == 9);
            assert(2 * a + e == 9);
            assert(sum_weights(keys@, 3, 3) == 3 * 7 - 2 * (3 + a) - e);
            assert(3 * 7 - 2 * (3 + a) - e == 6);
            assert(f == 3);
            assert(f * 6 == 18);
        } else {
            assert(points_factor(4) == 2) by (compute);
            assert((n as int) == 4);
            assert((n as int) * (n as int) == 4 * 4);
            assert(4 * 4 == 16);
            assert((n as int) * (n as int) == 16);
            assert(2 * a + e == 16);
            assert(sum_weights(keys@, 4, 4) == 4 * 9 - 2 * (4 + a) - e);
            assert(4 * 9 - 2 * (4 + a) - e == 12);
            assert(f == 2);
            assert(f * 12 == 24);
        }
        assert forall|i: int, j: int| #![trigger keys@[i], keys@[j]] 0 <= i < keys@.len()
            && 0 <= j < keys@.len() && keys@[i] == keys@[j] implies result@[i] == result@[j] by {
        }
        assert forall|i: int, j: int| #![trigger key_lt(keys@[i], keys@[j])] 0 <= i < keys@.len()
            && 0 <= j < keys@.len() && key_lt(keys@[i], keys@[j]) implies result@[i] >= result@[j] by {
            let pi = place_of(keys@, keys@[i]);
            let pj = place_of(keys@, keys@[j]);
            let gi = group_of(keys@, keys@[i]);
            let gj = group_of(keys@, keys@[j]);
            lemma_points_factor_cases(n as int);
            assert(1 <= pi && 1 <= gi && pi + gi - 1 <= n as int);
            assert(1 <= pj && 1 <= gj && pj + gj - 1 <= n as int);
            assert(keys@.contains(keys@[i]));
            crate::places::lemma_group_before_lt(keys@, keys@[i], keys@[j]);
            assert(pi + gi <= pj);
            lemma_points(n as int, pi, gi);
            lemma_points(n as int, pj, gj);
            assert((result@[i] as int) == points_formula(n as int, pi, gi));
            assert((result@[j] as int) == points_formula(n as int, pj, gj));
            assert((result@[i] as int) == (points_factor(n as int)) * weight(n as int, pi, gi));
            assert((result@[j] as int) == (points_factor(n as int)) * weight(n as int, pj, gj));
            assert(2 * pi + gi <= 2 * pj + gj);
            let u = weight(n as int, pi, gi);
            let w = weight(n as int, pj, gj);
            assert(u >= w);
            if points_factor(n as int) == 2 {
                assert((points_factor(n as int)) * u >= (points_factor(n as int)) * w);
            } else if points_factor(n as int) == 3 {
                assert((points_factor(n as int)) * u >= (points_factor(n as int)) * w);
            } else {
                assert(points_factor(n as int) == 6);
                assert((points_factor(n as int)) * u >= (points_factor(n as int)) * w);
            }
            assert((result@[i] as int) >= (result@[j] as int));
        }
    }
    result
}

/// The ordered-pair identity of SCR-11 in the shape `round_points` needs.
proof fn lemma_sum_identity_n(s: Seq<(u8, i128)>)
    // REQ: SCR-11
    ensures
        2 * sum_lt(s, s.len() as int) + sum_eq(s, s.len() as int) == (s.len() as int) * (s.len()
            as int),
{
    crate::places::lemma_sum_identity(s);
}

} // verus!
