//! Non-blocking encoding and outbound fanout (SRV-7, LAT-3).
//!
//! One instance holds every connection the host knows, because a connection
//! exists before the player it belongs to has a lobby and outlives it after a
//! `LobbyClosed` (PRO-17). A lobby's messages therefore name their recipients
//! instead of relying on the map's contents.

use std::collections::BTreeMap;

use superminigames_core::ids::PlayerId;
use superminigames_protocol::server_msg::ServerMessage;

use crate::ws::host::{ConnectionId, Frame, Outbound};

/// Live recipients, ordered by player id for deterministic fanout.
#[derive(Default)]
pub struct Fanout {
    connections: BTreeMap<PlayerId, Vec<(ConnectionId, Outbound)>>,
}

impl Fanout {
    pub fn insert(&mut self, player: PlayerId, outbound: Outbound) {
        let id = outbound.id();
        self.connections
            .entry(player)
            .or_default()
            .push((id, outbound));
    }

    /// Drop `connection` and answer how many that player still holds (SRV-3).
    ///
    /// Only the named connection goes: SEC-9 lets one account hold several, and
    /// releasing a different one would close a socket that is still open (the
    /// survivor would read its queue closing as "the lobby is gone"). An id the
    /// fanout does not hold removes nothing and still answers the current count.
    pub fn remove_one(&mut self, player: PlayerId, connection: ConnectionId) -> usize {
        let Some(connections) = self.connections.get_mut(&player) else {
            return 0;
        };
        connections.retain(|(id, _)| *id != connection);
        let remaining = connections.len();
        if remaining == 0 {
            self.connections.remove(&player);
        }
        remaining
    }

    /// How many live connections this player holds (SEC-9).
    pub fn count(&self, player: PlayerId) -> usize {
        self.connections.get(&player).map_or(0, Vec::len)
    }

    pub fn send_to(&self, player: PlayerId, message: &ServerMessage) {
        let Ok(bytes) = crate::ws::codec::encode(message) else {
            tracing::error!(?player, "cannot encode outbound server message");
            return;
        };
        if let Some(connections) = self.connections.get(&player) {
            for (_, outbound) in connections {
                let _ = outbound.try_send(Frame::plain(bytes.clone()));
            }
        }
    }

    /// Encodes once, then queues the frame for every connected recipient (LAT-3).
    ///
    /// A slow or gone recipient is not an error: its queue refuses the frame and
    /// the connection's own writer reports the failure (SRV-7).
    pub fn broadcast(
        &self,
        recipients: &[PlayerId],
        message: &ServerMessage,
        in_round: Option<bool>,
    ) {
        let Ok(bytes) = crate::ws::codec::encode(message) else {
            tracing::error!("cannot encode outbound server message");
            return;
        };
        for player in recipients {
            let Some(connections) = self.connections.get(player) else {
                continue;
            };
            for (_, outbound) in connections {
                let frame = match in_round {
                    Some(in_round) => Frame::with_phase(bytes.clone(), in_round),
                    None => Frame::plain(bytes.clone()),
                };
                let _ = outbound.try_send(frame);
            }
        }
    }
}
