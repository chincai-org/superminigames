//! Place and group computation (SCR-3, SCR-4).

#[allow(unused_imports)]
use vstd::prelude::*;

verus! {

/// Lexicographic comparison of two ranking keys: the `u8` component first (0 =
/// InMatch, 1 = Removed), then the `i128` component (the negated score, so a
/// higher total compares smaller).
pub open spec fn key_lt(a: (u8, i128), b: (u8, i128)) -> bool {
    a.0 < b.0 || (a.0 == b.0 && a.1 < b.1)
}

/// Key equality.
pub open spec fn key_eq(a: (u8, i128), b: (u8, i128)) -> bool {
    a.0 == b.0 && a.1 == b.1
}

/// Number of keys in `s` that are strictly smaller than `key` (SCR-3).
pub open spec fn count_lt(s: Seq<(u8, i128)>, key: (u8, i128)) -> int {
    s.filter(|other: (u8, i128)| key_lt(other, key)).len() as int
}

/// Number of keys in `s` that equal `key` (SCR-4).
pub open spec fn count_eq(s: Seq<(u8, i128)>, key: (u8, i128)) -> int {
    s.filter(|other: (u8, i128)| key_eq(other, key)).len() as int
}

/// Place of `key` among `s`: one plus the number of strictly smaller keys (SCR-3).
pub open spec fn place_of(s: Seq<(u8, i128)>, key: (u8, i128)) -> int {
    1 + count_lt(s, key)
}

/// Size of the tie group of `key`: the number of equal keys (SCR-4).
pub open spec fn group_of(s: Seq<(u8, i128)>, key: (u8, i128)) -> int {
    count_eq(s, key)
}

// ---------------------------------------------------------------------------
// Order lemmas (SCR-3)
// ---------------------------------------------------------------------------

/// `key_lt` is transitive.
proof fn lemma_key_lt_trans(a: (u8, i128), b: (u8, i128), c: (u8, i128))
    // REQ: SCR-3
    requires
        key_lt(a, b),
        key_lt(b, c),
    // REQ: SCR-3
    ensures
        key_lt(a, c),
{
    assert(key_lt(a, c));
}

/// A strictly smaller key is not equal.
proof fn lemma_key_lt_not_eq(a: (u8, i128), b: (u8, i128))
    // REQ: SCR-3
    requires
        key_lt(a, b),
    // REQ: SCR-3
    ensures
        !key_eq(a, b),
{
    assert(!key_eq(a, b));
}

/// An equal key is not strictly smaller.
proof fn lemma_key_eq_not_lt(a: (u8, i128), b: (u8, i128))
    // REQ: SCR-3
    requires
        key_eq(a, b),
    // REQ: SCR-3
    ensures
        !key_lt(a, b),
{
    assert(!key_lt(a, b));
}

/// Splitting a filter by an implied predicate (SCR-3).
///
/// If `p` implies `q` on every element of `s` and `r` holds exactly on the
/// elements that satisfy `q` but not `p`, the `q`-filtered sequence is the
/// `p`-filtered sequence plus the `r`-filtered one.
proof fn lemma_filter_split<T>(
    s: Seq<T>,
    p: spec_fn(T) -> bool,
    q: spec_fn(T) -> bool,
    r: spec_fn(T) -> bool,
)
    // REQ: SCR-3
    requires
        forall|x: T| #[trigger] p(x) ==> q(x),
        forall|x: T| #[trigger] r(x) <==> q(x) && !p(x),
    // REQ: SCR-3
    ensures
        s.filter(q).len() == s.filter(p).len() + s.filter(r).len(),
    decreases s.len(),
{
    if s.len() == 0 {
    } else {
        let sd = s.drop_last();
        let last = s.last();
        assert(s =~= sd.push(last));
        lemma_filter_split(sd, p, q, r);
        sd.lemma_filter_push(last, q);
        sd.lemma_filter_push(last, p);
        sd.lemma_filter_push(last, r);
        if q(last) {
            if p(last) {
                assert(!r(last));
            } else {
                assert(r(last));
            }
        } else {
            assert(!p(last));
            assert(!r(last));
        }
    }
}

/// Filter length under splitting for the two key predicates (SCR-3).
proof fn lemma_count_lt_lt(s: Seq<(u8, i128)>, a: (u8, i128), b: (u8, i128))
    // REQ: SCR-3
    requires
        s.contains(a),
        key_lt(a, b),
    // REQ: SCR-3
    ensures
        count_lt(s, a) + 1 <= count_lt(s, b),
{
    let p: spec_fn((u8, i128)) -> bool = |x: (u8, i128)| key_lt(x, a);
    let q: spec_fn((u8, i128)) -> bool = |x: (u8, i128)| key_lt(x, b);
    let r: spec_fn((u8, i128)) -> bool = |x: (u8, i128)| key_lt(x, b) && !key_lt(x, a);
    assert forall|x: (u8, i128)| key_lt(x, a) implies key_lt(x, b) by {
        lemma_key_lt_trans(x, a, b);
    }
    lemma_filter_split(s, p, q, r);
    let rest = s.filter(r);
    assert(s.filter(q).len() == s.filter(p).len() + rest.len());
    let i = choose|i: int| 0 <= i < s.len() && s[i] == a;
    s.lemma_filter_contains(r, i);
    assert(rest.contains(a));
    assert(rest.len() as int == s.filter(r).len());
    let k = choose|k: int| 0 <= k < rest.len() && rest[k] == a;
    assert(rest.len() >= 1);
    assert(count_lt(s, a) + 1 <= count_lt(s, b));
}

/// At least one key of a non-empty sequence has place 1 (SCR-3, VER-14).
proof fn lemma_min_place(s: Seq<(u8, i128)>, key: (u8, i128))
    // REQ: SCR-3, VER-14
    requires
        s.contains(key),
    // REQ: SCR-3, VER-14
    ensures
        exists|k: (u8, i128)| s.contains(k) && place_of(s, k) == 1,
    decreases count_lt(s, key),
{
    if count_lt(s, key) == 0 {
        assert(place_of(s, key) == 1);
    } else {
        let smaller = s.filter(|x: (u8, i128)| key_lt(x, key));
        assert(smaller.len() >= 1);
        let k = smaller[0];
        s.lemma_filter_pred(|x: (u8, i128)| key_lt(x, key), 0);
        assert(key_lt(k, key));
        s.lemma_filter_contains_rev(|x: (u8, i128)| key_lt(x, key), k);
        assert(s.contains(k));
        lemma_count_lt_lt(s, k, key);
        lemma_min_place(s, k);
    }
}

/// The tie-group properties of SCR-3 and SCR-4 that follow from the places spec.
proof fn lemma_places_properties(s: Seq<(u8, i128)>, res: Seq<(usize, usize)>)
    // REQ: SCR-3, SCR-4, VER-14
    requires
        res.len() == s.len(),
        forall|i: int| 0 <= i < s.len() ==> ((res[i].0 as int) == place_of(s, s[i])
            && (res[i].1 as int) == group_of(s, s[i])),
    // REQ: SCR-3, SCR-4, VER-14
    ensures
        // SCR-3, VER-14: every place is in 1..=n.
        forall|i: int| 0 <= i < s.len() ==> 1 <= res[i].0 && res[i].0 <= s.len(),
        // SCR-3, SCR-4, VER-14: group >= 1 and place + group - 1 <= n.
        forall|i: int| 0 <= i < s.len() ==> res[i].1 >= 1
            && res[i].0 + res[i].1 - 1 <= s.len(),
        // SCR-3, VER-14: equal keys get equal (place, group).
        forall|i: int, j: int| 0 <= i < s.len() && 0 <= j < s.len() && s[i] == s[j] ==> res[i]
            == res[j],
        // SCR-3, VER-14: a strictly smaller key gets a strictly smaller place.
        forall|i: int, j: int| 0 <= i < s.len() && 0 <= j < s.len() && key_lt(s[i], s[j]) ==> res[i].0
            < res[j].0,
        // SCR-4, VER-14: at least one participant has place 1.
        s.len() > 0 ==> exists|i: int| #![trigger res[i]] 0 <= i < s.len() && res[i].0 == 1,
{
    assert forall|i: int| #![trigger res[i]] 0 <= i < s.len() implies 1 <= res[i].0
        && res[i].0 <= s.len() by {
        let key = s[i];
        assert(s.contains(key));
        // count_eq >= 1 because s[i] equals the key itself.
        s.lemma_filter_contains(|x: (u8, i128)| key_eq(x, key), i);
        let eqs = s.filter(|x: (u8, i128)| key_eq(x, key));
        let k = choose|k: int| 0 <= k < eqs.len() && eqs[k] == key;
        assert(eqs.len() >= 1);
        assert(count_eq(s, key) >= 1);
        // count_lt + count_eq <= n because the two filters are disjoint.
        lemma_count_lt_plus_eq(s, key);
    }
    assert forall|i: int| #![trigger res[i]] 0 <= i < s.len() implies res[i].1 >= 1
        && res[i].0 + res[i].1 - 1 <= s.len() by {
        let key = s[i];
        s.lemma_filter_contains(|x: (u8, i128)| key_eq(x, key), i);
        let eqs = s.filter(|x: (u8, i128)| key_eq(x, key));
        let k = choose|k: int| 0 <= k < eqs.len() && eqs[k] == key;
        assert(eqs.len() >= 1);
        lemma_count_lt_plus_eq(s, key);
    }
    assert forall|i: int, j: int| #![trigger s[i], s[j]] 0 <= i < s.len() && 0 <= j < s.len()
        && s[i] == s[j] implies res[i] == res[j] by {
    }
    assert forall|i: int, j: int| #![trigger key_lt(s[i], s[j])] 0 <= i < s.len()
        && 0 <= j < s.len() && key_lt(s[i], s[j]) implies res[i].0 < res[j].0 by {
        assert(s.contains(s[i]));
        lemma_count_lt_lt(s, s[i], s[j]);
    }
    if s.len() > 0 {
        lemma_min_place(s, s[0]);
        let k = choose|k: (u8, i128)| s.contains(k) && place_of(s, k) == 1;
        let i = choose|i: int| 0 <= i < s.len() && s[i] == k;
        assert(res[i].0 == 1);
    }
}

/// The two key filters are disjoint, so their lengths add up to at most `n`
/// (SCR-3, SCR-4).
proof fn lemma_count_lt_plus_eq(s: Seq<(u8, i128)>, key: (u8, i128))
    // REQ: SCR-3, SCR-4
    ensures
        count_lt(s, key) + count_eq(s, key) <= s.len(),
    decreases s.len(),
{
    if s.len() == 0 {
    } else {
        let sd = s.drop_last();
        let last = s.last();
        assert(s =~= sd.push(last));
        lemma_count_lt_plus_eq(sd, key);
        sd.lemma_filter_push(last, |x: (u8, i128)| key_lt(x, key));
        sd.lemma_filter_push(last, |x: (u8, i128)| key_eq(x, key));
        if key_lt(last, key) {
            lemma_key_lt_not_eq(last, key);
            assert(!key_eq(last, key));
        } else if key_eq(last, key) {
            lemma_key_eq_not_lt(last, key);
        }
    }
}

/// Returns `(place, group)` for each key, in input order (VER-13).
///
/// `place` is one plus the number of strictly smaller keys and `group` is the
/// number of keys equal to this one, so tied players share a place and the
/// following places are skipped (1, 1, 3, 4). Comparing the `(u8, i128)` tuples
/// is the lexicographic comparison SCR-3 requires.
pub fn places_from_keys(keys: &[(u8, i128)]) -> (result: Vec<(usize, usize)>)
    // SCR-3: the input length fits in `usize` (technical bound).
    requires
        keys.len() < usize::MAX,
    // VER-14 (SCR-3, SCR-4): the place and group properties.
    ensures
        // SCR-3: one result per key, in input order.
        result@.len() == keys@.len(),
        // SCR-3, SCR-4, VER-14: place is one plus the count of strictly smaller
        // keys and group is the count of equal keys.
        forall|i: int| #![trigger result@[i]] 0 <= i < keys@.len() ==> (
            (result@[i].0 as int) == place_of(keys@, keys@[i]) && (result@[i].1 as int)
                == group_of(keys@, keys@[i])
        ),
        // SCR-3, VER-14: every place is in 1..=n.
        forall|i: int| #![trigger result@[i]] 0 <= i < keys@.len() ==> 1 <= result@[i].0
            && result@[i].0 <= keys@.len(),
        // SCR-3, SCR-4, VER-14: group >= 1 and place + group - 1 <= n.
        forall|i: int| 0 <= i < keys@.len() ==> result@[i].1 >= 1 && result@[i].0
            + result@[i].1 - 1 <= keys@.len(),
        // SCR-3, VER-14: equal keys get equal (place, group).
        forall|i: int, j: int| 0 <= i < keys@.len() && 0 <= j < keys@.len() && keys@[i] == keys@[j]
            ==> result@[i] == result@[j],
        // SCR-3, VER-14: a strictly smaller key gets a strictly smaller place.
        forall|i: int, j: int| 0 <= i < keys@.len() && 0 <= j < keys@.len() && key_lt(
            keys@[i],
            keys@[j],
        ) ==> result@[i].0 < result@[j].0,
        // SCR-4, VER-14: at least one participant has place 1.
        keys@.len() > 0 ==> exists|i: int| #![trigger result@[i]] 0 <= i < keys@.len() && result@[i].0 == 1,
{
    let mut result: Vec<(usize, usize)> = Vec::new();
    let mut i: usize = 0;
    while i < keys.len()
        invariant
            i <= keys.len(),
            keys.len() < usize::MAX,
            result@.len() == i,
            forall|j: int| 0 <= j < i ==> ((result@[j].0 as int) == place_of(keys@, keys@[j])
                && (result@[j].1 as int) == group_of(keys@, keys@[j])),
        decreases keys.len() - i,
    {
        let key = keys[i];
        let mut smaller: usize = 0;
        let mut equal: usize = 0;
        let mut j: usize = 0;
        while j < keys.len()
            invariant
                j <= keys.len(),
                keys.len() < usize::MAX,
                smaller <= j,
                equal <= j,
                (smaller as int) == count_lt(keys@.subrange(0, j as int), key),
                (equal as int) == count_eq(keys@.subrange(0, j as int), key),
            decreases keys.len() - j,
        {
            let other = keys[j];
            assert(keys@[j as int] == other);
            if other.0 < key.0 || (other.0 == key.0 && other.1 < key.1) {
                assert(key_lt(other, key));
                proof {
                    lemma_count_lt_step(keys@, key, j);
                    lemma_count_eq_step(keys@, key, j);
                    lemma_key_lt_not_eq(other, key);
                }
                smaller += 1;
                assert((smaller as int) == count_lt(keys@.subrange(0, (j as int) + 1), key));
                assert((equal as int) == count_eq(keys@.subrange(0, (j as int) + 1), key));
            } else if other.0 == key.0 && other.1 == key.1 {
                assert(key_eq(other, key));
                proof {
                    lemma_count_lt_step(keys@, key, j);
                    lemma_count_eq_step(keys@, key, j);
                    lemma_key_eq_not_lt(other, key);
                }
                equal += 1;
                assert((smaller as int) == count_lt(keys@.subrange(0, (j as int) + 1), key));
                assert((equal as int) == count_eq(keys@.subrange(0, (j as int) + 1), key));
            } else {
                assert(!key_lt(other, key));
                assert(!key_eq(other, key));
                proof {
                    lemma_count_lt_step(keys@, key, j);
                    lemma_count_eq_step(keys@, key, j);
                }
                assert((smaller as int) == count_lt(keys@.subrange(0, (j as int) + 1), key));
                assert((equal as int) == count_eq(keys@.subrange(0, (j as int) + 1), key));
            }
            j += 1;
        }
        assert((j as int) == keys@.len());
        assert(keys@.subrange(0, j as int) == keys@);
        assert((smaller as int) == count_lt(keys@, key));
        assert((equal as int) == count_eq(keys@, key));
        assert(smaller < usize::MAX);
        let place: usize = smaller + 1;
        let group: usize = equal;
        assert((place as int) == 1 + count_lt(keys@, key));
        assert((group as int) == count_eq(keys@, key));
        result.push((place, group));
        assert(result@[i as int] == (place, group));
        assert(key == keys@[i as int]);
        i += 1;
    }
    proof {
        lemma_places_properties(keys@, result@);
    }
    result
}

/// One step of the `count_lt` recurrence: adding the element at index `j` grows
/// the count exactly when that element is strictly smaller (SCR-3).
proof fn lemma_count_lt_step(s: Seq<(u8, i128)>, key: (u8, i128), j: usize)
    // REQ: SCR-3
    requires
        (j as int) < s.len(),
    // REQ: SCR-3
    ensures
        count_lt(s.subrange(0, (j as int) + 1), key) == count_lt(s.subrange(0, j as int), key) + (
        if key_lt(s[j as int], key) {
            1int
        } else {
            0int
        }),
{
    s.lemma_take_succ_push(j as int);
    s.subrange(0, j as int).lemma_filter_push(s[j as int], |other: (u8, i128)| key_lt(other, key));
}

/// One step of the `count_eq` recurrence (SCR-4).
proof fn lemma_count_eq_step(s: Seq<(u8, i128)>, key: (u8, i128), j: usize)
    // REQ: SCR-4
    requires
        (j as int) < s.len(),
    // REQ: SCR-4
    ensures
        count_eq(s.subrange(0, (j as int) + 1), key) == count_eq(s.subrange(0, j as int), key) + (
        if key_eq(s[j as int], key) {
            1int
        } else {
            0int
        }),
{
    s.lemma_take_succ_push(j as int);
    s.subrange(0, j as int).lemma_filter_push(s[j as int], |other: (u8, i128)| key_eq(other, key));
}

// ---------------------------------------------------------------------------
// Counting identities used by `round_points` (SCR-11)
// ---------------------------------------------------------------------------

/// Partial sum of `count_lt` over the first `m` keys of `s` (SCR-11).
pub open spec fn sum_lt(s: Seq<(u8, i128)>, m: int) -> int
    decreases m,
{
    if m <= 0 {
        0
    } else {
        sum_lt(s, m - 1) + count_lt(s, s[m - 1])
    }
}

/// Partial sum of `count_eq` over the first `m` keys of `s` (SCR-11).
pub open spec fn sum_eq(s: Seq<(u8, i128)>, m: int) -> int
    decreases m,
{
    if m <= 0 {
        0
    } else {
        sum_eq(s, m - 1) + count_eq(s, s[m - 1])
    }
}

/// Pushing a key onto a sequence adds one to `count_lt` exactly when the pushed
/// key is strictly smaller (SCR-3).
proof fn lemma_count_lt_push(sd: Seq<(u8, i128)>, x: (u8, i128), key: (u8, i128))
    // REQ: SCR-3
    ensures
        count_lt(sd.push(x), key) == count_lt(sd, key) + (if key_lt(x, key) { 1int } else { 0int }),
{
    sd.lemma_filter_push(x, |other: (u8, i128)| key_lt(other, key));
}

/// Pushing a key onto a sequence adds one to `count_eq` exactly when the pushed
/// key equals the key (SCR-4).
proof fn lemma_count_eq_push(sd: Seq<(u8, i128)>, x: (u8, i128), key: (u8, i128))
    // REQ: SCR-4
    ensures
        count_eq(sd.push(x), key) == count_eq(sd, key) + (if key_eq(x, key) { 1int } else { 0int }),
{
    sd.lemma_filter_push(x, |other: (u8, i128)| key_eq(other, key));
}

/// The three key predicates partition a sequence: every element is smaller than,
/// equal to, or greater than `x` (SCR-3).
proof fn lemma_key_trichotomy(s: Seq<(u8, i128)>, x: (u8, i128))
    // REQ: SCR-3
    ensures
        s.filter(|k: (u8, i128)| key_lt(x, k)).len() + s.filter(|k: (u8, i128)| key_eq(k, x)).len()
            + s.filter(|k: (u8, i128)| key_lt(k, x)).len() == s.len(),
    decreases s.len(),
{
    if s.len() == 0 {
    } else {
        let sd = s.drop_last();
        let last = s.last();
        assert(s =~= sd.push(last));
        lemma_key_trichotomy(sd, x);
        sd.lemma_filter_push(last, |k: (u8, i128)| key_lt(x, k));
        sd.lemma_filter_push(last, |k: (u8, i128)| key_eq(k, x));
        sd.lemma_filter_push(last, |k: (u8, i128)| key_lt(k, x));
        if key_lt(x, last) {
            assert(!key_eq(x, last));
            assert(!key_lt(last, x));
        } else if key_eq(x, last) {
            assert(!key_lt(x, last));
            assert(!key_lt(last, x));
        } else {
            assert(key_lt(last, x));
            assert(!key_lt(x, last));
            assert(!key_eq(x, last));
        }
    }
}

/// If `p` implies `q` on every element, the `p`-filtered sequence is no longer
/// than the `q`-filtered one (SCR-3).
proof fn lemma_filter_len_le<T>(s: Seq<T>, p: spec_fn(T) -> bool, q: spec_fn(T) -> bool)
    // REQ: SCR-3
    requires
        forall|x: T| #[trigger] p(x) ==> q(x),
    // REQ: SCR-3
    ensures
        s.filter(p).len() <= s.filter(q).len(),
    decreases s.len(),
{
    if s.len() == 0 {
    } else {
        let sd = s.drop_last();
        let last = s.last();
        assert(s =~= sd.push(last));
        lemma_filter_len_le(sd, p, q);
        sd.lemma_filter_push(last, p);
        sd.lemma_filter_push(last, q);
        if p(last) {
            assert(q(last));
        }
    }
}

/// A key followed by its whole tie group precedes any strictly greater key
/// (SCR-3, SCR-4): the places of the group and of `b` do not overlap.
pub proof fn lemma_group_before_lt(s: Seq<(u8, i128)>, a: (u8, i128), b: (u8, i128))
    // REQ: SCR-3, SCR-4
    requires
        s.contains(a),
        key_lt(a, b),
    // REQ: SCR-3, SCR-4
    ensures
        count_lt(s, a) + count_eq(s, a) <= count_lt(s, b),
{
    let p: spec_fn((u8, i128)) -> bool = |x: (u8, i128)| key_lt(x, a);
    let q: spec_fn((u8, i128)) -> bool = |x: (u8, i128)| key_lt(x, b);
    let r: spec_fn((u8, i128)) -> bool = |x: (u8, i128)| key_eq(x, a);
    let t: spec_fn((u8, i128)) -> bool = |x: (u8, i128)| key_lt(x, b) && !key_eq(x, a);
    assert forall|x: (u8, i128)| #[trigger] r(x) implies q(x) by {
        assert(key_lt(x, b));
    }
    lemma_filter_split(s, r, q, t);
    let rest = s.filter(t);
    let inner: spec_fn((u8, i128)) -> bool = |x: (u8, i128)| key_lt(x, a);
    assert forall|x: (u8, i128)| #[trigger] inner(x) implies t(x) by {
        lemma_key_lt_trans(x, a, b);
        lemma_key_lt_not_eq(x, a);
    }
    lemma_filter_len_le(s, inner, t);
    assert(s.filter(t).len() == rest.len());
    assert(count_lt(s, a) <= rest.len() as int);
}

/// `2 * sum_lt + sum_eq == n * n`, because every ordered pair of keys is either
/// strictly ordered one way or equal (SCR-11).
pub proof fn lemma_sum_identity(s: Seq<(u8, i128)>)
    // REQ: SCR-11
    ensures
        2 * sum_lt(s, s.len() as int) + sum_eq(s, s.len() as int) == s.len() * s.len(),
    decreases s.len(),
{
    if s.len() == 0 {
    } else {
        let sd = s.drop_last();
        let x = s.last();
        let m = sd.len() as int;
        assert(s =~= sd.push(x));
        assert(m + 1 == s.len());
        lemma_sum_identity(sd);
        lemma_sum_lt_shift(sd, x, m);
        lemma_sum_eq_shift(sd, x, m);
        lemma_count_lt_push(sd, x, x);
        lemma_count_eq_push(sd, x, x);
        lemma_key_trichotomy(sd, x);
        lemma_count_lt_push(sd, x, x);
        assert(sd.subrange(0, m) =~= sd);
        assert(s[m] == x);
        assert(s.len() == m + 1);
        assert(sum_lt(s, m + 1) == sum_lt(s, m) + count_lt(s, s[m]));
        assert(sum_lt(s, m) == sum_lt(sd.push(x), m));
        assert(sum_eq(s, m + 1) == sum_eq(s, m) + count_eq(s, s[m]));
        assert(sum_eq(s, m) == sum_eq(sd.push(x), m));
        assert(count_lt(s, x) == count_lt(sd, x));
        assert(count_eq(s, x) == count_eq(sd, x) + 1);
        let p = sd.subrange(0, m).filter(|k: (u8, i128)| key_lt(x, k)).len() as int;
        let q = sd.filter(|k: (u8, i128)| key_lt(k, x)).len() as int;
        let e = sd.filter(|k: (u8, i128)| key_eq(k, x)).len() as int;
        assert(count_lt(sd, x) == q);
        assert(count_eq(sd, x) == e);
        assert(p == sd.filter(|k: (u8, i128)| key_lt(x, k)).len() as int);
        assert(p + e + q == m);
        assert(sum_lt(s, m) == sum_lt(sd, m) + p);
        assert(sum_lt(s, m + 1) == sum_lt(s, m) + count_lt(s, s[m]));
        assert(count_lt(s, x) == count_lt(sd, x) + 0);
        assert(sum_lt(s, m + 1) == sum_lt(s, m) + q);
        assert(sum_eq(s, m) == sum_eq(sd, m) + e);
        assert(sum_eq(s, m + 1) == sum_eq(s, m) + e + 1);
        assert(sum_lt(s, m + 1) == sum_lt(sd, m) + p + q);
        assert(sum_eq(s, m + 1) == sum_eq(sd, m) + e + e + 1);
        assert(2 * sum_lt(sd, m) + sum_eq(sd, m) == m * m);
        assert(2 * sum_lt(s, m + 1) + sum_eq(s, m + 1) == m * m + 2 * (p + q + e) + 1);
        assert(p + q + e == m);
        assert(2 * (p + q + e) == 2 * m);
        assert(m * m + 2 * m + 1 == (m + 1) * (m + 1)) by (nonlinear_arith);
        assert(m * m + 2 * (p + q + e) + 1 == (m + 1) * (m + 1));
    }
}

/// Pushing a key shifts the `count_lt` partial sum by the number of earlier keys
/// greater than it (SCR-11).
proof fn lemma_sum_lt_shift(s: Seq<(u8, i128)>, x: (u8, i128), m: int)
    // REQ: SCR-11
    requires
        0 <= m <= s.len(),
    // REQ: SCR-11
    ensures
        sum_lt(s.push(x), m) == sum_lt(s, m) + s.subrange(0, m).filter(
            |k: (u8, i128)| key_lt(x, k),
        ).len() as int,
    decreases m,
{
    if m == 0 {
    } else {
        lemma_sum_lt_shift(s, x, m - 1);
        assert(s.push(x)[m - 1] == s[m - 1]);
        lemma_count_lt_push(s, x, s[m - 1]);
        s.lemma_take_succ_push(m - 1);
        s.subrange(0, m - 1).lemma_filter_push(s[m - 1], |k: (u8, i128)| key_lt(x, k));
        assert(s.subrange(0, m - 1).push(s[m - 1]) =~= s.subrange(0, m));
    }
}

/// Pushing a key shifts the `count_eq` partial sum by the number of earlier keys
/// equal to it (SCR-11).
proof fn lemma_sum_eq_shift(s: Seq<(u8, i128)>, x: (u8, i128), m: int)
    // REQ: SCR-11
    requires
        0 <= m <= s.len(),
    // REQ: SCR-11
    ensures
        sum_eq(s.push(x), m) == sum_eq(s, m) + s.subrange(0, m).filter(
            |k: (u8, i128)| key_eq(k, x),
        ).len() as int,
    decreases m,
{
    if m == 0 {
    } else {
        lemma_sum_eq_shift(s, x, m - 1);
        assert(s.push(x)[m - 1] == s[m - 1]);
        lemma_count_eq_push(s, x, s[m - 1]);
        s.lemma_take_succ_push(m - 1);
        s.subrange(0, m - 1).lemma_filter_push(s[m - 1], |k: (u8, i128)| key_eq(k, x));
        assert(s.subrange(0, m - 1).push(s[m - 1]) =~= s.subrange(0, m));
    }
}


} // verus!
