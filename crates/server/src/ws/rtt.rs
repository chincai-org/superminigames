//! Server-measured round-trip time (LAT-6, LAT-7, SRV-3, T-LAT-4, T3.4).
//!
//! The server never trusts a client's idea of its own latency: the sample is the
//! time between the WebSocket `Ping` this process sent and the matching `Pong`
//! control frame it read ([`RttEwma::pong_received`]). The single application-level
//! `Ping`/`Pong` pair stays available to the client for its own display and is
//! echoed by the connection task without touching this estimator, so a client
//! cannot inflate its own lag credit (T-LAT-4).
//!
//! The value that reaches the engine is integer milliseconds, smoothed with an
//! integer EWMA (LAT-6, LAT-7) and capped at the engine's own per-input limit, so
//! the gateway and the engine cannot disagree about the ceiling (TMR-11).

use std::time::Duration;

use tokio::time::Instant;

use superminigames_engine::round::LAG_CAP_MS;

/// How often a healthy connection is probed between rounds (SRV-3).
pub const PING_HEARTBEAT: Duration = Duration::from_secs(5);

/// How often a connection is probed during a round (SRV-3, LAT-6).
pub const PING_IN_ROUND: Duration = Duration::from_secs(1);

/// Silence after which the peer is treated as gone (SRV-3, T-SRV-1).
///
/// SRV-3 states one flat window regardless of phase: "a connection is considered
/// lost after 15 seconds with no frame". At the 5-second heartbeat that is three
/// missed probes and at the 1-second in-round cadence fifteen, which is why the
/// gateway refreshes the window on *any* inbound frame and not only on data.
pub const LOST_AFTER: Duration = Duration::from_secs(15);

/// The weight of the newest sample in the EWMA (LAT-6).
///
/// Eight samples halve the influence of an old one, which is fast enough to track
/// a real network change within a second of in-round probes and slow enough that
/// one delayed `Pong` cannot raise the cap (LAT-7).
const EWMA_WEIGHT: u64 = 8;

/// The server's own view of one connection's round trip (LAT-6).
#[derive(Clone, Copy, Debug, Default)]
pub struct RttEwma {
    average_ms: Option<u64>,
    awaiting: Option<Instant>,
}

impl RttEwma {
    /// A fresh estimator with no sample yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that a `Ping` was written at `at` (LAT-6).
    pub fn ping_sent(&mut self, at: Instant) {
        self.awaiting = Some(at);
    }

    /// Records the matching `Pong` and updates the average (LAT-6).
    ///
    /// Returns the new average in milliseconds. A `Pong` that does not answer a
    /// `Ping` this process sent — a replayed or unsolicited one — is ignored, so
    /// a client cannot choose its own sample.
    pub fn pong_received(&mut self, at: Instant) -> Option<u64> {
        let sent = self.awaiting.take()?;
        let sample = at.saturating_duration_since(sent).as_millis() as u64;
        let next = match self.average_ms {
            None => sample,
            Some(previous) => {
                previous
                    .saturating_mul(EWMA_WEIGHT - 1)
                    .saturating_add(sample)
                    / EWMA_WEIGHT
            }
        };
        self.average_ms = Some(next);
        Some(next)
    }

    /// The current average, or `None` before the first `Pong` (LAT-6).
    pub fn average_ms(&self) -> Option<u64> {
        self.average_ms
    }

    /// The lag credit to attach to this connection's next input (LAT-7, TMR-11).
    ///
    /// `min(rtt_ewma_ms, LAG_CAP_MS)`; `0` until the first sample, which is the
    /// safe direction because the engine also caps the total credit it grants
    /// (`LAG_TOTAL_CAP_MS`).
    pub fn lag_credit_ms(&self) -> u32 {
        let average = self.average_ms.unwrap_or(0);
        let capped = average.min(u64::from(LAG_CAP_MS));
        capped as u32
    }
}
