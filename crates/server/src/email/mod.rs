//! Outbound account email (T3.8, SEC-19, SEC-20, SEC-21).
//!
//! [`sender`] is the transport-agnostic delivery trait, [`queue`] is the
//! bounded non-blocking queue a request writes to, and [`templates`] builds the
//! plain-text bodies. Nothing here reads the clock or the database.

pub mod queue;
pub mod sender;
pub mod templates;
