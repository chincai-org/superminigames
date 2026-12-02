//! Login throttling with exponential backoff (T3.3, SEC-5, T-SEC-5).
//!
//! SEC-5 requires per-account *and* per-IP backoff, exponential, without a
//! permanent lockout. Two deliberate choices:
//!
//! - The per-account key is only created for an account that exists. A spray of
//!   made-up usernames therefore cannot grow the map: unknown names are throttled
//!   by the per-IP key alone, which is what SEC-5 asks for ("per account", not
//!   "per submitted string").
//! - A success clears the account's own key, so a legitimate user is never
//!   punished for a neighbour's failures and an attacker cannot keep a victim
//!   locked out by racing them. The per-IP key deliberately survives a success:
//!   otherwise an attacker holding one valid account could reset the address's
//!   spray penalty at will, which is the limit SEC-5 asks for.
//!
//! The clock is [`tokio::time::Instant`] because CI-2 forbids `std::time::Instant`
//! and because the virtual clock lets tests advance time instead of sleeping.

use std::collections::BTreeMap;
use std::time::Duration;

use tokio::time::Instant;

use crate::limits::LoginBackoff;

/// How long an idle key is remembered after its backoff has expired.
const IDLE_RETENTION: Duration = Duration::from_secs(3_600);

/// The largest number of keys the throttle will track (SEC-5).
///
/// A spray from many source addresses is exactly the attack the per-IP limit
/// exists for, and it is also what could grow this map without bound. At the cap
/// the entry closest to expiry is dropped, so the limit keeps working for
/// everybody else instead of degrading into unbounded memory.
const MAX_TRACKED_KEYS: usize = 4_096;

/// The key prefix of a per-IP entry (SEC-5).
const IP_PREFIX: &str = "ip:";
/// The key prefix of a per-account entry (SEC-5).
const ACCOUNT_PREFIX: &str = "account:";

/// One key's failure history (SEC-5).
#[derive(Clone, Copy, Debug)]
struct Failure {
    /// Consecutive failures since the last success.
    count: u32,
    /// Until when further attempts are refused.
    retry_at: Instant,
}

/// Per-account and per-IP login backoff (SEC-5).
#[derive(Debug)]
pub struct LoginThrottle {
    backoff: LoginBackoff,
    failures: BTreeMap<String, Failure>,
}

impl LoginThrottle {
    /// A throttle using `backoff` (SEC-5).
    pub fn new(backoff: LoginBackoff) -> Self {
        Self {
            backoff,
            failures: BTreeMap::new(),
        }
    }

    /// The per-IP key for `ip`.
    pub fn ip_key(ip: std::net::IpAddr) -> String {
        format!("{IP_PREFIX}{ip}")
    }

    /// The per-account key for `username` (case-insensitive, like the column).
    pub fn account_key(username: &str) -> String {
        format!("{ACCOUNT_PREFIX}{}", username.to_lowercase())
    }

    /// How long the caller must wait before trying again (SEC-5).
    ///
    /// The longest wait across `keys` wins, so the stricter of the account and
    /// IP limits applies.
    pub fn retry_after(&self, keys: &[String], now: Instant) -> Option<Duration> {
        keys.iter()
            .filter_map(|key| self.failures.get(key))
            .map(|failure| failure.retry_at.saturating_duration_since(now))
            .filter(|wait| !wait.is_zero())
            .max()
    }

    /// Record one failed attempt on every key and arm the next delay (SEC-5).
    pub fn record_failure(&mut self, keys: &[String], now: Instant) {
        for key in keys {
            let count = self
                .failures
                .get(key)
                .map_or(1, |failure| failure.count + 1);
            let retry_at = now + self.backoff.delay(count);
            self.failures
                .insert(key.clone(), Failure { count, retry_at });
        }
        self.evict(now);
        self.cap();
    }

    /// Clear an account's own failure history after a successful login (SEC-5).
    ///
    /// Only per-account keys are cleared. The per-IP limit must survive a
    /// success, otherwise an attacker who owns one valid account could reset the
    /// address's backoff after every handful of guesses and the spray limit
    /// would be worth nothing. A victim of somebody else's failures is protected
    /// by the account key being cleared, and the per-IP delay is bounded by
    /// `LoginBackoff::cap`, so it is a wait, never a lockout (SEC-5).
    pub fn record_success(&mut self, keys: &[String]) {
        for key in keys {
            if key.starts_with(ACCOUNT_PREFIX) {
                self.failures.remove(key);
            }
        }
    }

    /// Drop keys whose backoff expired long ago, so the map stays bounded.
    fn evict(&mut self, now: Instant) {
        self.failures
            .retain(|_, failure| now.saturating_duration_since(failure.retry_at) < IDLE_RETENTION);
    }

    /// Enforce `MAX_TRACKED_KEYS` by dropping the entry closest to expiry.
    ///
    /// Only reached when the map is at its cap, so the scan is paid rarely; the
    /// victim is the key that would expire soonest, which is the least useful
    /// one to keep.
    fn cap(&mut self) {
        while self.failures.len() > MAX_TRACKED_KEYS {
            let oldest = self
                .failures
                .iter()
                .min_by_key(|(_, failure)| failure.retry_at)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    self.failures.remove(&key);
                }
                None => break,
            }
        }
    }

    /// The number of tracked keys; used by the tests and the metrics.
    pub fn tracked(&self) -> usize {
        self.failures.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TEST: T-SEC-5
    // REQ: SEC-5
    #[test]
    fn t_sec_5_a_success_does_not_reset_the_per_ip_backoff() {
        let mut throttle = LoginThrottle::new(LoginBackoff {
            free_attempts: 0,
            base: Duration::from_secs(1),
            cap: Duration::from_secs(300),
        });
        let now = Instant::now();
        let ip = LoginThrottle::ip_key("203.0.113.7".parse().expect("a literal address"));
        let account = LoginThrottle::account_key("alice");

        throttle.record_failure(&[ip.clone(), account.clone()], now);
        assert!(
            throttle
                .retry_after(std::slice::from_ref(&ip), now)
                .is_some()
        );

        throttle.record_success(&[ip.clone(), account.clone()]);
        assert!(
            throttle.retry_after(&[account], now).is_none(),
            "a good login must clear the account's own penalty"
        );
        assert!(
            throttle.retry_after(&[ip], now).is_some(),
            "SEC-5: an attacker with one valid account must not reset the per-IP limit"
        );
    }

    // TEST: T-SEC-5
    // REQ: SEC-5
    #[test]
    fn t_sec_5_the_map_is_capped() {
        let mut throttle = LoginThrottle::new(LoginBackoff {
            free_attempts: 0,
            base: Duration::from_secs(1),
            cap: Duration::from_secs(300),
        });
        let now = Instant::now();
        for octet in 0..=MAX_TRACKED_KEYS {
            let ip = LoginThrottle::ip_key(std::net::IpAddr::from([
                10,
                0,
                (octet / 256) as u8,
                (octet % 256) as u8,
            ]));
            throttle.record_failure(&[ip], now);
        }
        assert_eq!(
            throttle.tracked(),
            MAX_TRACKED_KEYS,
            "a spray from many addresses must not grow the map without bound"
        );
    }
}
