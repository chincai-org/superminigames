//! The client-to-server messages a UI sends (PRO-6), and their frames.
//!
//! Every constructor here is a thin wrapper over [`ClientMessage`]: the protocol
//! crate owns the field shapes (PRO-6, PRO-16), so this module never invents a
//! message and never restates a field. [`encode`] wraps one in the versioned
//! envelope exactly as the gateway expects (PRO-2, PRO-3).

use superminigames_core::game::GameAction;
use superminigames_core::ids::{JoinCode, LobbyId};
use superminigames_protocol::{
    ClientEnvelope, ClientMessage, LobbyConfig, LobbyRef, LobbyVisibility, ProtocolError,
    encode_client,
};

/// The only matchmaking preset v1 has (MAT-1).
pub const QUICK_PRESET: &str = "quick";

/// Join the `quick` matchmaking queue ("Play now", UIX-1, MAT-1).
pub fn join_quick_queue() -> ClientMessage {
    ClientMessage::JoinQueue {
        preset: QUICK_PRESET.to_string(),
    }
}

/// Leave the matchmaking queue (MAT-4).
pub fn leave_queue() -> ClientMessage {
    ClientMessage::LeaveQueue
}

/// Ask for the public lobby list (PRO-15, UIX-2).
pub fn list_public_lobbies() -> ClientMessage {
    ClientMessage::ListPublicLobbies
}

/// Open a lobby with the host's settings (PRO-6, LOB-1).
pub fn create_lobby(config: LobbyConfig, visibility: LobbyVisibility) -> ClientMessage {
    ClientMessage::CreateLobby { config, visibility }
}

/// Join a public lobby by the id its list entry carried (PRO-20).
pub fn join_lobby_by_id(lobby_id: LobbyId) -> ClientMessage {
    ClientMessage::JoinLobby {
        target: LobbyRef::Id(lobby_id),
    }
}

/// Join a private lobby by the code a player typed (PRO-20, LOB-3).
pub fn join_lobby_by_code(code: JoinCode) -> ClientMessage {
    ClientMessage::JoinLobby {
        target: LobbyRef::Code(code),
    }
}

/// Mark this player ready, or accept a match (MAT-3, LOB-7).
pub fn set_ready(ready: bool) -> ClientMessage {
    ClientMessage::SetReady { ready }
}

/// Start the match; the server rejects it for anyone but the host (LOB-13).
pub fn start_match() -> ClientMessage {
    ClientMessage::StartMatch
}

/// Leave the current lobby (LOB-10, UIX-11).
pub fn leave_lobby() -> ClientMessage {
    ClientMessage::LeaveLobby
}

/// One game action for the running round (PRO-6, PRO-12).
pub fn game_input(action: GameAction) -> ClientMessage {
    ClientMessage::GameInput { action }
}

/// One game action from the bytes a game crate's hint encoder produced (UIX-9).
pub fn game_input_bytes(bytes: Vec<u8>) -> ClientMessage {
    game_input(GameAction(bytes))
}

/// A latency probe for the connection indicator; the server echoes it in `Pong`
/// and never uses it for lag credit (LAT-6, UIX-4).
pub fn ping(nonce: u64) -> ClientMessage {
    ClientMessage::Ping { nonce }
}

/// Encode one client message as a versioned frame (PRO-1, PRO-2, PRO-3).
///
/// # Errors
/// [`ProtocolError::Unencodable`] when the message cannot be serialized, which is
/// a bug on this side rather than peer input.
pub fn encode(message: &ClientMessage) -> Result<Vec<u8>, ProtocolError> {
    encode_client(&ClientEnvelope::new(message.clone()))
}
