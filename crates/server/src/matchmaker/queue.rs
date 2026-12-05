//! Pure matchmaking transitions for FIFO queues, pending accepts and MAT-5.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Duration;

use superminigames_core::ids::{LobbyId, PlayerId};
use superminigames_protocol::ErrorCode;
use superminigames_protocol::client_msg::LobbyConfig;
use superminigames_protocol::server_msg::QueueState;
use tokio::time::Instant;

use crate::http::error::ApiError;

use super::{MATCH_ACCEPT_TIMEOUT, QUEUE_STATUS_INTERVAL};

const MISS_WINDOW: Duration = Duration::from_secs(600);
const MISS_BLOCK: Duration = Duration::from_secs(300);
const MISS_LIMIT: usize = 3;

#[derive(Clone, Debug)]
pub(crate) struct QueueEntry {
    pub(crate) player: PlayerId,
    pub(crate) enqueued_at: Instant,
}

/// What one [`Matchmaker::tick`] owes the host: statuses to send and pairs whose
/// accept window ran out.
#[derive(Debug)]
pub(crate) struct Tick {
    pub(crate) statuses: Vec<(PlayerId, u64)>,
    pub(crate) expired: Vec<(LobbyId, PendingPair)>,
}

#[derive(Clone, Debug)]
pub(crate) struct Pairing {
    pub(crate) lobby_id: LobbyId,
    pub(crate) preset: String,
    pub(crate) first: QueueEntry,
    pub(crate) second: QueueEntry,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingPair {
    pub(crate) preset: String,
    pub(crate) host: PlayerId,
    pub(crate) guest: PlayerId,
    pub(crate) accepted: BTreeSet<PlayerId>,
    pub(crate) deadline: Instant,
}

impl PendingPair {
    pub(crate) fn contains(&self, player: PlayerId) -> bool {
        self.host == player || self.guest == player
    }

    pub(crate) fn other(&self, player: PlayerId) -> Option<PlayerId> {
        if player == self.host {
            Some(self.guest)
        } else if player == self.guest {
            Some(self.host)
        } else {
            None
        }
    }

    pub(crate) fn accepted(&self, player: PlayerId) -> bool {
        self.accepted.contains(&player)
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Departure {
    NotQueued,
    LeftQueue {
        waited_secs: u64,
    },
    LeftPair {
        lobby_id: LobbyId,
        pair: PendingPair,
        requeue: Vec<PlayerId>,
    },
}

#[derive(Debug)]
pub(crate) struct Matchmaker {
    presets: BTreeMap<String, LobbyConfig>,
    queues: BTreeMap<String, VecDeque<QueueEntry>>,
    pending: BTreeMap<LobbyId, PendingPair>,
    pending_players: BTreeMap<PlayerId, LobbyId>,
    /// Pairs whose lobby is being built, keyed by the id already drawn for it.
    ///
    /// The players leave the queue the moment they pair (MAT-2), so this is the
    /// only record of them until `pair_created` runs; without it a leave or a
    /// disconnect during the build would be lost (MAT-4) and the pair would be
    /// seated into a lobby one of them had already abandoned.
    creating: BTreeMap<LobbyId, Pairing>,
    misses: BTreeMap<PlayerId, VecDeque<Instant>>,
    blocked_until: BTreeMap<PlayerId, Instant>,
    last_status: BTreeMap<PlayerId, Instant>,
}

impl Matchmaker {
    pub(crate) fn new(presets: BTreeMap<String, LobbyConfig>) -> Self {
        Self {
            presets,
            queues: BTreeMap::new(),
            pending: BTreeMap::new(),
            pending_players: BTreeMap::new(),
            creating: BTreeMap::new(),
            misses: BTreeMap::new(),
            blocked_until: BTreeMap::new(),
            last_status: BTreeMap::new(),
        }
    }

    pub(crate) fn preset_config(&self, preset: &str) -> Option<LobbyConfig> {
        self.presets.get(preset).cloned()
    }

    pub(crate) fn is_active(&self, player: PlayerId) -> bool {
        self.pending_players.contains_key(&player)
            || self
                .creating
                .values()
                .any(|pairing| pairing.first.player == player || pairing.second.player == player)
            || self.waiting_entry(player).is_some()
    }

    /// Whether the pair drawn for `lobby_id` is still waiting to be built.
    ///
    /// The host re-checks this under the lock before it commits the lobby, so a
    /// pair abandoned while its lobby was being prepared cannot be seated.
    pub(crate) fn is_creating(&self, lobby_id: LobbyId) -> bool {
        self.creating.contains_key(&lobby_id)
    }

    /// Adds a player, or forms a pair from the two oldest entries (MAT-1, MAT-2).
    pub(crate) fn join(
        &mut self,
        player: PlayerId,
        preset: &str,
        now: Instant,
        already_in_lobby: bool,
    ) -> Result<(QueueState, u64, Option<Pairing>), ApiError> {
        if !self.presets.contains_key(preset) {
            // MAT-1: an unknown preset must not silently select `quick`.
            return Err(api(ErrorCode::InvalidConfig, "unknown matchmaking preset"));
        }
        // MAT-4 and SRV-11: queue membership is a lobby-equivalent reservation;
        // an existing seat or pending join cannot be queued either.
        if already_in_lobby || self.is_active(player) {
            return Err(api(
                ErrorCode::AlreadyInLobby,
                "the player is already in a lobby or queue",
            ));
        }
        if let Some(until) = self.blocked_until.get(&player).copied() {
            if now < until {
                return Err(api(
                    ErrorCode::RateLimited,
                    "matchmaking is temporarily blocked",
                ));
            }
            self.blocked_until.remove(&player);
        }
        let queue = self.queues.entry(preset.to_owned()).or_default();
        queue.push_back(QueueEntry {
            player,
            enqueued_at: now,
        });
        self.last_status.insert(player, now);
        if queue.len() < 2 {
            return Ok((QueueState::Queued, 0, None));
        }
        let first = queue
            .pop_front()
            .ok_or_else(|| api(ErrorCode::ServerBusy, "queue changed"))?;
        let second = queue
            .pop_front()
            .ok_or_else(|| api(ErrorCode::ServerBusy, "queue changed"))?;
        self.last_status.remove(&first.player);
        self.last_status.remove(&second.player);
        let pairing = Pairing {
            lobby_id: LobbyId(uuid::Uuid::new_v4()),
            preset: preset.to_owned(),
            first,
            second,
        };
        self.creating.insert(pairing.lobby_id, pairing.clone());
        Ok((QueueState::NotQueued, 0, Some(pairing)))
    }

    /// Registers a successfully created pair and starts its accept window.
    pub(crate) fn pair_created(&mut self, pairing: &Pairing, now: Instant) -> PendingPair {
        let pair = PendingPair {
            preset: pairing.preset.clone(),
            host: pairing.first.player,
            guest: pairing.second.player,
            accepted: BTreeSet::new(),
            deadline: now + MATCH_ACCEPT_TIMEOUT,
        };
        self.creating.remove(&pairing.lobby_id);
        self.pending_players.insert(pair.host, pairing.lobby_id);
        self.pending_players.insert(pair.guest, pairing.lobby_id);
        self.pending.insert(pairing.lobby_id, pair.clone());
        pair
    }

    /// Pair creation failed, so both players return to the front of the queue.
    pub(crate) fn pairing_failed(&mut self, pairing: &Pairing, now: Instant) {
        self.creating.remove(&pairing.lobby_id);
        self.requeue_front(&pairing.preset, pairing.second.player, now);
        self.requeue_front(&pairing.preset, pairing.first.player, now);
    }

    /// Removes a waiting player; paired players are not waiting in a queue (R13).
    pub(crate) fn leave_queue(&mut self, player: PlayerId, now: Instant) -> Departure {
        for queue in self.queues.values_mut() {
            if let Some(index) = queue.iter().position(|entry| entry.player == player) {
                let waited_secs = queue
                    .get(index)
                    .map(|entry| now.saturating_duration_since(entry.enqueued_at).as_secs())
                    .unwrap_or_default();
                queue.remove(index);
                self.last_status.remove(&player);
                return Departure::LeftQueue { waited_secs };
            }
        }
        // MAT-4: a player who paired is out of the queue but not in a lobby
        // yet. Leaving now abandons the build, and the partner — who is not at
        // fault — returns to the front (R9) to pair with the next arrival.
        let abandoned = self
            .creating
            .iter()
            .find(|(_, pairing)| pairing.first.player == player || pairing.second.player == player)
            .map(|(lobby_id, pairing)| (*lobby_id, pairing.clone()));
        if let Some((lobby_id, pairing)) = abandoned {
            self.creating.remove(&lobby_id);
            let other = if pairing.first.player == player {
                pairing.second.player
            } else {
                pairing.first.player
            };
            self.requeue_front(&pairing.preset, other, now);
            return Departure::LeftQueue { waited_secs: 0 };
        }
        Departure::NotQueued
    }

    /// Cancels a pending pair when a player leaves its lobby or disconnects.
    pub(crate) fn leave_pair(&mut self, player: PlayerId, now: Instant) -> Departure {
        let Some(lobby_id) = self.pending_players.get(&player).copied() else {
            return Departure::NotQueued;
        };
        let Some(pair) = self.take_pending(lobby_id) else {
            return Departure::NotQueued;
        };
        // R9: every player who did not accept is charged and not requeued; the
        // non-leaver returns only when they accepted. If neither accepted, neither
        // is blameless and neither returns to the queue.
        for participant in [pair.host, pair.guest] {
            if !pair.accepted(participant) {
                self.charge_miss(participant, now);
            }
        }
        let requeue: Vec<_> = pair
            .other(player)
            .filter(|other| pair.accepted(*other))
            .into_iter()
            .collect();
        for other in &requeue {
            self.requeue_front(&pair.preset, *other, now);
        }
        Departure::LeftPair {
            lobby_id,
            pair,
            requeue,
        }
    }

    /// Records acceptance; returns the pair when both players are ready.
    pub(crate) fn accept(
        &mut self,
        lobby_id: LobbyId,
        player: PlayerId,
        ready: bool,
    ) -> Option<PendingPair> {
        let both_ready = {
            let pair = self.pending.get_mut(&lobby_id)?;
            if !pair.contains(player) {
                return None;
            }
            if ready {
                pair.accepted.insert(player);
            } else {
                pair.accepted.remove(&player);
            }
            pair.accepted.len() == 2
        };
        both_ready.then(|| self.take_pending(lobby_id)).flatten()
    }

    /// Moves a player to the front of a preset queue (MAT-3).
    pub(crate) fn requeue_front(&mut self, preset: &str, player: PlayerId, now: Instant) {
        self.last_status.insert(player, now);
        self.queues
            .entry(preset.to_owned())
            .or_default()
            .push_front(QueueEntry {
                player,
                enqueued_at: now,
            });
    }

    /// Records an unanswered accept and blocks at three within ten minutes (MAT-5).
    pub(crate) fn charge_miss(&mut self, player: PlayerId, now: Instant) {
        let history = self.misses.entry(player).or_default();
        while history
            .front()
            .is_some_and(|miss| now.saturating_duration_since(*miss) > MISS_WINDOW)
        {
            history.pop_front();
        }
        history.push_back(now);
        if history.len() >= MISS_LIMIT {
            self.blocked_until.insert(player, now + MISS_BLOCK);
            history.clear();
        }
    }

    /// Sends due queue statuses and removes pairs whose accept deadline expired.
    pub(crate) fn tick(&mut self, now: Instant) -> Tick {
        let mut statuses = Vec::new();
        for queue in self.queues.values() {
            for entry in queue {
                if self.last_status.get(&entry.player).is_some_and(|sent| {
                    now.saturating_duration_since(*sent) < QUEUE_STATUS_INTERVAL
                }) {
                    continue;
                }
                statuses.push((
                    entry.player,
                    now.saturating_duration_since(entry.enqueued_at).as_secs(),
                ));
                self.last_status.insert(entry.player, now);
            }
        }
        let expired: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, pair)| now >= pair.deadline)
            .map(|(id, pair)| (*id, pair.clone()))
            .collect();
        for (id, _) in &expired {
            self.take_pending(*id);
        }
        self.blocked_until.retain(|_, until| now < *until);
        Tick { statuses, expired }
    }

    pub(crate) fn finish_pair(&mut self, lobby_id: LobbyId) -> Option<PendingPair> {
        self.take_pending(lobby_id)
    }

    pub(crate) fn waiting_secs(&self, player: PlayerId, now: Instant) -> Option<u64> {
        self.waiting_entry(player)
            .map(|entry| now.saturating_duration_since(entry.enqueued_at).as_secs())
    }

    fn waiting_entry(&self, player: PlayerId) -> Option<&QueueEntry> {
        self.queues
            .values()
            .find_map(|queue| queue.iter().find(|entry| entry.player == player))
    }

    fn take_pending(&mut self, lobby_id: LobbyId) -> Option<PendingPair> {
        let pair = self.pending.remove(&lobby_id)?;
        self.pending_players.remove(&pair.host);
        self.pending_players.remove(&pair.guest);
        self.last_status.remove(&pair.host);
        self.last_status.remove(&pair.guest);
        Some(pair)
    }
}

fn api(code: ErrorCode, message: impl Into<String>) -> ApiError {
    ApiError::new(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matchmaker::presets;

    fn player(id: u128) -> PlayerId {
        PlayerId(uuid::Uuid::from_u128(id))
    }

    fn maker() -> Matchmaker {
        Matchmaker::new(presets())
    }

    /// TEST: T-MAT-1
    /// REQ: MAT-2
    #[test]
    fn t_mat_1_fifo_pairs_the_two_oldest() {
        let now = Instant::now();
        let mut maker = maker();
        let (_, _, waiting) = maker.join(player(1), "quick", now, false).expect("first");
        assert!(waiting.is_none(), "one player waits for a partner");
        let (_, _, pairing) = maker
            .join(player(2), "quick", now + Duration::from_secs(1), false)
            .expect("second");
        let pairing = pairing.expect("the oldest two pair");
        assert_eq!(pairing.first.player, player(1));
        assert_eq!(pairing.second.player, player(2));
        // FIFO survives a pair leaving the queue: the next two keep their order.
        maker
            .join(player(3), "quick", now + Duration::from_secs(2), false)
            .expect("third");
        let (_, _, next) = maker
            .join(player(4), "quick", now + Duration::from_secs(3), false)
            .expect("fourth");
        let next = next.expect("the next two pair");
        assert_eq!(next.first.player, player(3));
        assert_eq!(next.second.player, player(4));
    }

    /// TEST: T-MAT-3
    /// REQ: MAT-3
    #[test]
    fn t_mat_3_a_leaving_member_requeues_the_blameless_partner_at_front() {
        let now = Instant::now();
        let mut maker = maker();
        maker.join(player(1), "quick", now, false).expect("first");
        let pairing = maker
            .join(player(2), "quick", now, false)
            .expect("second")
            .2
            .expect("pair");
        maker.pair_created(&pairing, now);
        // R9: the player who answered the accept is the blameless one; a player
        // who never answered is charged a miss instead (MAT-5).
        assert!(
            maker.accept(pairing.lobby_id, player(1), true).is_none(),
            "one accept is not a match"
        );
        assert!(matches!(
            maker.leave_pair(player(2), now),
            Departure::LeftPair { .. }
        ));
        let (_, _, next) = maker.join(player(3), "quick", now, false).expect("third");
        let next = next.expect("the requeued player pairs first");
        assert_eq!(next.first.player, player(1));
        assert_eq!(next.second.player, player(3));
    }

    /// TEST: T-MAT-3
    /// REQ: MAT-3
    #[test]
    fn t_mat_3_leaving_a_creating_pair_requeues_the_blameless_member_once() {
        let now = Instant::now();
        let mut maker = maker();
        maker.join(player(1), "quick", now, false).expect("first");
        let pairing = maker
            .join(player(2), "quick", now, false)
            .expect("second")
            .2
            .expect("pair");
        // This is the state the host leaves the machine in while it builds the
        // pair's lobby: drawn, recorded under `creating`, no lobby yet (MAT-2).
        assert!(
            maker.is_creating(pairing.lobby_id),
            "a drawn pair is waiting for its lobby"
        );
        // MAT-4: one member leaves during the build. `leave_queue` is the path a
        // disconnect and a `LeaveQueue` both take, and it is the one that has to
        // requeue the member who did not leave.
        assert!(matches!(
            maker.leave_queue(pairing.first.player, now),
            Departure::LeftQueue { .. }
        ));
        let queue = maker.queues.get("quick").expect("the preset queue");
        assert_eq!(
            queue
                .iter()
                .filter(|entry| entry.player == pairing.second.player)
                .count(),
            1,
            "the blameless member is requeued exactly once"
        );
        assert_eq!(queue.len(), 1, "nobody else is waiting");
        assert_eq!(
            queue.front().map(|entry| entry.player),
            Some(pairing.second.player),
            "the blameless member is at the front (R9)"
        );
        assert!(
            !maker.is_creating(pairing.lobby_id),
            "the abandoned pair is gone, so the host's commit check refuses it"
        );
        // The same path a second time must be a no-op for that member: the pair
        // is no longer creating and the leaver no longer waits, so a requeue
        // that ran twice would show up as two entries here.
        assert!(matches!(
            maker.leave_queue(pairing.first.player, now),
            Departure::NotQueued
        ));
        let queue = maker.queues.get("quick").expect("the preset queue");
        assert_eq!(
            queue
                .iter()
                .filter(|entry| entry.player == pairing.second.player)
                .count(),
            1,
            "a second departure does not requeue again"
        );
        assert_eq!(queue.len(), 1, "and it adds no other entry");
    }

    /// TEST: T-MAT-6
    /// REQ: MAT-5
    #[test]
    fn t_mat_6_three_misses_block_for_five_minutes() {
        let now = Instant::now();
        let mut maker = maker();
        for offset in 0..3 {
            maker.charge_miss(player(1), now + Duration::from_secs(offset));
        }
        assert_eq!(
            maker
                .join(player(1), "quick", now + Duration::from_secs(3), false)
                .expect_err("blocked")
                .code(),
            ErrorCode::RateLimited
        );
        maker.tick(now + Duration::from_secs(303));
        assert!(
            maker
                .join(player(1), "quick", now + Duration::from_secs(303), false)
                .is_ok()
        );
    }

    /// TEST: T-MAT-7
    /// REQ: MAT-6
    #[test]
    fn t_mat_7_waiting_status_is_emitted_after_five_seconds() {
        let now = Instant::now();
        let mut maker = maker();
        maker.join(player(1), "quick", now, false).expect("queued");
        assert!(maker.tick(now + Duration::from_secs(4)).statuses.is_empty());
        assert_eq!(
            maker.tick(now + Duration::from_secs(5)).statuses,
            vec![(player(1), 5)]
        );
    }
}
