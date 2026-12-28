//! Pure decision logic: the engine phase table, places, points, ranking and
//! absence streaks (VER-11, VER-16).
//!
//! Every function here is synchronous, takes primitives and returns primitives:
//! no serde, no tokio, no IO, no clock and no randomness, so the same code can
//! be driven by the engine and, from T8.2 on, verified with Verus (VER-12).

#![forbid(unsafe_code)]

#[allow(unused_imports)]
use vstd::prelude::*;

pub mod outcome;
pub mod phase;
pub mod places;
pub mod points;
pub mod ranking;
pub mod streak;
