//! Reusable rate-limit primitives and the named server limits (T3.2).
//!
//! [`RateLimiter`] is a keyed token bucket. It is driven by
//! [`tokio::time::Instant`] on purpose: CI-2 forbids `std::time::Instant`, and
//! the virtual clock lets tests `pause`/`advance` time instead of sleeping.
//! Buckets are created on first use and evicted when their key falls idle, so
//! there is no background task per key.

use std::collections::BTreeMap;
use std::time::Duration;

use tokio::time::Instant;

/// Per-connection input rate: 20 inputs per second (SEC-9).
pub const INPUT: RateLimit = RateLimit::new(20, Duration::from_secs(1));
/// Failed join attempts: 5 per minute per connection and per IP (SRV-4).
pub const FAILED_JOIN: RateLimit = RateLimit::new(5, Duration::from_secs(60));
/// Lobby creation: 5 per minute per account (PLAN 3.7).
pub const LOBBY_CREATE: RateLimit = RateLimit::new(5, Duration::from_secs(60));
/// Mail: 3 per hour per address (SEC-21).
pub const MAIL_PER_ADDRESS: RateLimit = RateLimit::new(3, Duration::from_secs(3_600));
/// Mail: 10 per hour per IP (SEC-21).
pub const MAIL_PER_IP: RateLimit = RateLimit::new(10, Duration::from_secs(3_600));

/// A token bucket that refills `burst` tokens over `window` (SEC-9).
///
/// `window` is the time for the bucket to go from empty back to `burst` tokens,
/// so `burst` also bounds how many events may arrive back to back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateLimit {
    /// Bucket capacity and the largest allowed burst.
    pub burst: u32,
    /// The window over which `burst` tokens refill.
    pub window: Duration,
}

impl RateLimit {
    /// `burst` tokens per `window`.
    pub const fn new(burst: u32, window: Duration) -> Self {
        Self { burst, window }
    }
}

/// A keyed token-bucket limiter (SEC-9, SRV-4, SEC-21).
#[derive(Debug)]
pub struct RateLimiter {
    limit: RateLimit,
    buckets: BTreeMap<String, Bucket>,
}

impl RateLimiter {
    /// Create a limiter for `limit`.
    pub fn new(limit: RateLimit) -> Self {
        Self {
            limit,
            buckets: BTreeMap::new(),
        }
    }

    /// The limit this limiter enforces.
    pub fn limit(&self) -> RateLimit {
        self.limit
    }

    /// Try to spend one token for `key`. Returns `true` when allowed.
    pub fn check(&mut self, key: &str) -> bool {
        self.check_at(key, Instant::now())
    }

    /// Like [`RateLimiter::check`] but on an explicit clock, so tests can use a
    /// paused virtual clock.
    pub fn check_at(&mut self, key: &str, now: Instant) -> bool {
        self.evict(now);
        let limit = self.limit;
        self.buckets
            .entry(key.to_owned())
            .or_insert_with(|| Bucket::full(limit, now))
            .check(limit, now)
    }

    /// Drop buckets that have been idle long enough to be fully refilled.
    fn evict(&mut self, now: Instant) {
        let idle = self
            .limit
            .window
            .saturating_mul(2)
            .max(Duration::from_secs(1));
        self.buckets
            .retain(|_, bucket| now.saturating_duration_since(bucket.last) < idle);
    }
}

/// One key's token state, in thousandths of a token.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens_milli: u64,
    last: Instant,
}

impl Bucket {
    fn full(limit: RateLimit, now: Instant) -> Self {
        Self {
            tokens_milli: tokens_milli(limit.burst),
            last: now,
        }
    }

    fn check(&mut self, limit: RateLimit, now: Instant) -> bool {
        let capacity = tokens_milli(limit.burst);
        let elapsed_ms = now.saturating_duration_since(self.last).as_millis() as u64;
        let window_ms = limit.window.as_millis() as u64;
        // A zero window refills to full; `checked_div` keeps that explicit and
        // avoids the manual-zero-check pattern.
        let refill = elapsed_ms
            .saturating_mul(capacity)
            .checked_div(window_ms)
            .unwrap_or(capacity);
        self.tokens_milli = self.tokens_milli.saturating_add(refill).min(capacity);
        self.last = now;

        if self.tokens_milli >= 1_000 {
            self.tokens_milli -= 1_000;
            true
        } else {
            false
        }
    }
}

/// A token count in thousandths; keeps refill arithmetic integral (no floats).
fn tokens_milli(tokens: u32) -> u64 {
    u64::from(tokens) * 1_000
}

/// Login backoff parameters (SEC-5).
///
/// SEC-5 requires "exponential backoff" without fixing numbers, so these are the
/// plan defaults: `free_attempts` failures are allowed before the first delay,
/// then the delay doubles per further failure up to `cap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoginBackoff {
    /// Failures allowed before a delay is imposed.
    pub free_attempts: u32,
    /// The first delay, after `free_attempts` failures.
    pub base: Duration,
    /// The largest delay.
    pub cap: Duration,
}

impl LoginBackoff {
    /// The delay for `failures` consecutive failed logins (SEC-5).
    pub fn delay(self, failures: u32) -> Duration {
        if failures <= self.free_attempts {
            return Duration::ZERO;
        }
        let steps = failures - self.free_attempts - 1;
        let factor = 1_u32.checked_shl(steps).unwrap_or(u32::MAX);
        self.base.saturating_mul(factor).min(self.cap)
    }
}

/// Login throttling defaults (SEC-5).
pub const LOGIN_BACKOFF: LoginBackoff = LoginBackoff {
    free_attempts: 5,
    base: Duration::from_secs(1),
    cap: Duration::from_secs(300),
};
