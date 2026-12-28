#![forbid(unsafe_code)]
//! The client-side integration layer (spec 1.1, PLAN 2.6, section 23).
//!
//! One crate serves the browser, desktop and mobile shells: the web UI loads it
//! as a WASM module (PLAN section 7) and native shells link it as a library. It
//! mirrors the server's projection of a lobby and match, holds the one premove
//! slot (LAT-4, UIX-5), counts clocks down for display only (LAT-8, UIX-4) and
//! asks the game crates for legal-move hints instead of keeping a copy of the
//! rules (UIX-9). It never decides anything authoritative: the server stays the
//! source of every score, place, outcome and clock (PRO-5, SEC-8).

pub mod clock_display;
pub mod commands;
pub mod event;
pub mod hints;
pub mod premove;
pub mod state;
pub mod wasm;

pub use clock_display::{format_ms, remaining_ms};
pub use hints::{
    CHECKERS_GAME_ID, CHESS_GAME_ID, DOUSHOUQI_GAME_ID, GAME_IDS, RoundHints, SHOGI_GAME_ID,
    XIANGQI_GAME_ID,
};
pub use premove::{Release, can_queue, queue_refusal};
pub use state::{
    ClientError, ClientState, MatchFoundView, PresenceView, QueueView, RoundView, ServerErrorView,
    lobby_closed_reason_name, parse_player_id, phase_name, player_id_text, player_status_name,
    queue_state_name, skip_reason_name, standing_name,
};
