//! The lobby layer: one engine actor per lobby, its indexes and its fanout
//! (SRV-1, SRV-11, SRV-12, SRV-14).
//!
//! [`host::EngineLobbyHost`] is what the WebSocket gateway drives through
//! [`crate::ws::host::LobbyHost`]; [`directory`] holds the `LobbyId`,
//! `PlayerId` and `JoinCode` views of the same lobby and [`fanout`] encodes one
//! broadcast frame once for every recipient.

pub mod directory;
pub mod fanout;
pub mod host;

pub use host::{
    EngineLobbyHost, GameSet, HostOptions, MatchSink, StorageMatchSink, TracingMatchSink,
};
