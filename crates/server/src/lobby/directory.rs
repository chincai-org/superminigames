//! Lobby lookup indexes (SRV-11, SRV-14).

use std::collections::BTreeMap;
use std::sync::Arc;

use superminigames_core::ids::{JoinCode, LobbyId, PlayerId};
use superminigames_engine::actor::EngineHandle;

/// Fields needed to construct the public lobby list (SRV-5, PRO-15).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LobbySummary {
    pub host_name: String,
    pub seats_taken: u8,
    pub max_seats: u8,
    pub rounds: u32,
    pub round_time_limit_secs: u64,
}

/// One live lobby indexed by its server-assigned id.
pub struct LobbyEntry {
    pub handle: Arc<EngineHandle>,
    pub summary: LobbySummary,
    pub is_public: bool,
    pub join_code: Option<JoinCode>,
}

/// Why an entry could not be inserted consistently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DirectoryError {
    #[error("lobby id already exists")]
    LobbyExists,
    #[error("player is already seated in another lobby")]
    PlayerSeated,
    #[error("join code already exists")]
    JoinCodeExists,
}

/// The authoritative mapping between live lobby ids, seated players and codes.
#[derive(Default)]
pub struct LobbyDirectory {
    lobbies: BTreeMap<LobbyId, LobbyEntry>,
    players: BTreeMap<PlayerId, LobbyId>,
    codes: BTreeMap<String, LobbyId>,
}

impl LobbyDirectory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add an entry and its initially seated player as one operation.
    pub fn insert(
        &mut self,
        lobby_id: LobbyId,
        host: PlayerId,
        entry: LobbyEntry,
    ) -> Result<(), DirectoryError> {
        if self.lobbies.contains_key(&lobby_id) {
            return Err(DirectoryError::LobbyExists);
        }
        if self.players.contains_key(&host) {
            return Err(DirectoryError::PlayerSeated);
        }
        if let Some(code) = &entry.join_code
            && self.codes.contains_key(code.as_str())
        {
            return Err(DirectoryError::JoinCodeExists);
        }
        if let Some(code) = &entry.join_code {
            self.codes.insert(code.as_str().to_owned(), lobby_id);
        }
        self.players.insert(host, lobby_id);
        self.lobbies.insert(lobby_id, entry);
        Ok(())
    }

    pub fn lobby(&self, lobby_id: LobbyId) -> Option<&LobbyEntry> {
        self.lobbies.get(&lobby_id)
    }

    pub fn lobby_mut(&mut self, lobby_id: LobbyId) -> Option<&mut LobbyEntry> {
        self.lobbies.get_mut(&lobby_id)
    }

    pub fn lobby_for_player(&self, player: PlayerId) -> Option<LobbyId> {
        self.players.get(&player).copied()
    }

    pub fn lobby_for_code(&self, code: &JoinCode) -> Option<LobbyId> {
        self.codes.get(code.as_str()).copied()
    }

    pub fn contains_player(&self, player: PlayerId) -> bool {
        self.players.contains_key(&player)
    }

    /// Index `player` as seated in `lobby_id` (SRV-11, LOB-2).
    ///
    /// Idempotent for the mapping it already holds: the engine's snapshot seats a
    /// player and the joining task seats the same player again once its command
    /// returns, so the second call must be `Ok`. A player already seated in a
    /// *different* lobby is [`DirectoryError::PlayerSeated`].
    pub fn seat_player(
        &mut self,
        lobby_id: LobbyId,
        player: PlayerId,
    ) -> Result<(), DirectoryError> {
        match self.players.get(&player) {
            Some(seated) if *seated == lobby_id => return Ok(()),
            Some(_) => return Err(DirectoryError::PlayerSeated),
            None => {}
        }
        if !self.lobbies.contains_key(&lobby_id) {
            return Err(DirectoryError::LobbyExists);
        }
        self.players.insert(player, lobby_id);
        Ok(())
    }

    /// Forgets `player`'s seat, but only while it still points at `lobby_id`.
    ///
    /// A snapshot from one lobby must not unseat a player who has since been
    /// seated elsewhere (SRV-11); naming the lobby keeps the index monotone in
    /// the same way `remove` does for a whole lobby. Returns the lobby the seat
    /// was dropped from.
    pub fn unseat_player(&mut self, lobby_id: LobbyId, player: PlayerId) -> Option<LobbyId> {
        if self.players.get(&player) != Some(&lobby_id) {
            return None;
        }
        self.players.remove(&player)
    }

    /// Remove one lobby and all indexes pointing to it.
    pub fn remove(&mut self, lobby_id: LobbyId) -> Option<LobbyEntry> {
        let entry = self.lobbies.remove(&lobby_id)?;
        self.players.retain(|_, id| *id != lobby_id);
        self.codes.retain(|_, id| *id != lobby_id);
        Some(entry)
    }

    /// Refresh the seat count the public list reads (SRV-5, PRO-15).
    pub fn set_seats_taken(&mut self, lobby_id: LobbyId, seats_taken: u8) {
        if let Some(entry) = self.lobbies.get_mut(&lobby_id) {
            entry.summary.seats_taken = seats_taken;
        }
    }

    /// Follow a visibility change so the list shows only public lobbies (SRV-5).
    pub fn set_public(&mut self, lobby_id: LobbyId, is_public: bool) {
        if let Some(entry) = self.lobbies.get_mut(&lobby_id) {
            entry.is_public = is_public;
        }
    }

    /// Record the code a lobby is reachable by (SRV-14).
    ///
    /// The caller has already checked [`LobbyDirectory::lobby_for_code`], so the
    /// code is free and the `JoinCode -> LobbyId` index stays consistent.
    pub fn set_join_code(&mut self, lobby_id: LobbyId, code: JoinCode) {
        if let Some(entry) = self.lobbies.get_mut(&lobby_id) {
            self.codes.insert(code.as_str().to_owned(), lobby_id);
            entry.join_code = Some(code);
        }
    }

    /// The code a lobby is reachable by, if it has one (SRV-14, LOB-3).
    ///
    /// This is the read side of the `JoinCode -> LobbyId` index. `LobbyCode` is
    /// the one message that carries a code, and only to the host (PRO-21), so
    /// its send sites and the tests read the code here.
    pub fn join_code(&self, lobby_id: LobbyId) -> Option<JoinCode> {
        self.lobbies
            .get(&lobby_id)
            .and_then(|entry| entry.join_code.clone())
    }

    pub fn public_lobbies(&self) -> impl Iterator<Item = (LobbyId, &LobbyEntry)> {
        self.lobbies
            .iter()
            .filter(|(_, entry)| entry.is_public)
            .map(|(id, entry)| (*id, entry))
    }
}
