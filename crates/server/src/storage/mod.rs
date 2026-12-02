//! Persistence: accounts, sessions and (T6.1) match results (PLAN 2.3, SEC-11).
//!
//! [`pg`] holds the PostgreSQL store; [`queue`] is the bounded writer of T6.1.

pub mod pg;
pub mod queue;

pub use pg::{
    Account, EmailToken, NewAccount, NewEmailToken, NewSession, PgStore, Session,
    SessionWithAccount,
};

/// How many pooled connections the server keeps per process.
///
/// PLAN 8.1 does not fix a number. The server waits on the database only on the
/// auth routes, so a small pool is enough and keeps the connection count bounded
/// (SEC-17).
pub const DEFAULT_MAX_CONNECTIONS: u32 = 10;
