//! The engine actor: the command loop, the section 12.1 phase machine, the
//! event channel and the ARC-10 overload path (ARC-2..ARC-10, LOB-16, LOB-17).
//!
//! The decision rules themselves live in `superminigames-logic`; this crate owns
//! the async shell that drives them with `tokio::time::Instant` only (CI-2).

#![forbid(unsafe_code)]

pub mod actor;
pub mod error;
pub mod lobby;
pub mod presence;
pub mod registry;
pub mod replay;
pub mod report;
pub mod round;
pub mod selection;
pub mod types;

pub use actor::{
    Command, EngineEvent, EngineHandle, EngineInit, EngineOptions, TickObserver, spawn_engine,
    spawn_engine_observed,
};
// TYP-1: the engine's phase type is the `logic` one, re-exported here.
pub use superminigames_logic::phase::Phase;
