//! Single-use WebSocket tickets for native clients (T3.3, SEC-7, PLAN 3.2).
//!
//! A native client holds a session token in the OS keychain but cannot rely on a
//! cookie across origins (SEC-6), so it trades the session for a short-lived
//! ticket and sends `Authorization: Bearer <ticket>` on the upgrade. The ticket
//! is single use and lives 30 seconds, which is why an in-memory map is enough:
//! a restart only costs the clients one extra round trip, and nothing durable
//! ever holds a ticket.
//!
//! Tickets never go in URLs (SEC-7). Only the SHA-256 of the ticket is kept, as
//! with session tokens (SEC-6), so a heap dump of the process is the only place
//! a live ticket could be read — and it dies with the process.

use std::collections::BTreeMap;
use std::time::Duration;

use tokio::time::Instant;
use uuid::Uuid;

use crate::auth::session::{self, IssuedToken};
use crate::auth::{AuthError, sha256};

/// How long a ticket may be redeemed (PLAN 3.2: 30 seconds).
pub const TICKET_TTL: Duration = Duration::from_secs(30);
/// Hard cap on live tickets, so a client that requests tickets in a loop cannot
/// grow the map without bound (SEC-17).
pub const MAX_LIVE_TICKETS: usize = 1_024;

/// One unredeemed ticket.
#[derive(Clone, Copy, Debug)]
struct Ticket {
    account_id: Uuid,
    expires_at: Instant,
}

/// Live tickets, keyed by the SHA-256 of the ticket string (SEC-7).
#[derive(Debug)]
pub struct TicketStore {
    tickets: BTreeMap<[u8; 32], Ticket>,
    ttl: Duration,
}

impl Default for TicketStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TicketStore {
    /// A store with the PLAN 3.2 lifetime.
    pub fn new() -> Self {
        Self::with_ttl(TICKET_TTL)
    }

    /// A store with an explicit lifetime, so tests need no sleeping.
    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            tickets: BTreeMap::new(),
            ttl,
        }
    }

    /// Mint a single-use ticket for `account_id` (SEC-7).
    ///
    /// Returns [`AuthError::Busy`] when [`MAX_LIVE_TICKETS`] are already
    /// outstanding, which the HTTP layer renders as `server_busy` (SEC-17).
    pub fn issue(&mut self, account_id: Uuid, now: Instant) -> Result<IssuedToken, AuthError> {
        self.evict(now);
        if self.tickets.len() >= MAX_LIVE_TICKETS {
            return Err(AuthError::Busy);
        }
        let issued = session::issue_token()?;
        self.tickets.insert(
            sha256(issued.token.as_bytes()),
            Ticket {
                account_id,
                expires_at: now + self.ttl,
            },
        );
        Ok(issued)
    }

    /// Redeem a ticket, which consumes it (SEC-7: "a ticket works once").
    ///
    /// Removing before checking the expiry keeps the store monotone: an expired
    /// ticket can never be redeemed later, and a replay finds nothing.
    pub fn redeem(&mut self, token: &str, now: Instant) -> Option<Uuid> {
        let ticket = self.tickets.remove(&sha256(token.as_bytes()))?;
        (ticket.expires_at > now).then_some(ticket.account_id)
    }

    /// The number of outstanding tickets (tests and metrics).
    pub fn live(&self) -> usize {
        self.tickets.len()
    }

    /// Drop tickets that expired, keeping the map bounded (SEC-17).
    fn evict(&mut self, now: Instant) {
        self.tickets.retain(|_, ticket| ticket.expires_at > now);
    }
}
