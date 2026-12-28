//! The client-side state mirror (PLAN 2.6, LAT-8, UIX-4, UIX-7).
//!
//! Everything here comes from a [`ServerMessage`]: the mirror never invents
//! authoritative state and never reads a clock, so a stale or missing message can
//! only leave a field empty, never make one up (LAT-8). The one thing the crate
//! derives for itself is what the game crate's own rules say about the replayed
//! position (UIX-9), which is what the turn display and the premove rule use.
//!
//! The phase is the one field that gates behaviour rather than display: it is set
//! only by a message that names it (PRO-14), and the premove rule refuses to
//! queue outside [`Phase::InRound`] (LAT-4). TEST: T-LAT-3, T-UIX-2.

use superminigames_core::game::GameAction;
use superminigames_core::ids::{GameId, JoinCode, LobbyId, PlayerId};
use superminigames_protocol::{
    ClientMessage, ErrorCode, LobbyClosedReason, LobbySnapshot, Phase, Placement, PlayerPoints,
    PlayerStatus, PublicLobby, QueueState, RankEntry, ServerMessage, SkipReason, Standing,
};

use crate::commands;
use crate::hints::RoundHints;
use crate::premove;

/// The message the login response carries as `player_id` is a UUID string and
/// `PlayerId` has no `FromStr` (WSP-8), so the client parses it with the `uuid`
/// crate. Added with user approval under spec 1.1 and WSP-10.
///
/// # Errors
/// [`ClientError::InvalidPlayerId`] when `player_id` is not a hyphenated UUID.
pub fn parse_player_id(player_id: &str) -> Result<PlayerId, ClientError> {
    uuid::Uuid::parse_str(player_id)
        .map(PlayerId)
        .map_err(|_| ClientError::InvalidPlayerId(player_id.to_string()))
}

/// A [`PlayerId`] as the hyphenated UUID string the login JSON uses (WSP-8).
pub fn player_id_text(player: PlayerId) -> String {
    player.0.to_string()
}

/// Why the client refused something a UI asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// The `player_id` a shell passed in is not a UUID (spec 1.1, WSP-8).
    InvalidPlayerId(String),
    /// No round is running, so there is no move to queue (LAT-4).
    NoRound,
    /// This player is not playing the current round, so it can queue nothing
    /// (PRS-7, UIX-7).
    NotParticipant,
    /// A premove can only be queued while the opponent is to move (LAT-4, UIX-5).
    ///
    /// It also covers a turn the mirror cannot name, because a replay that lost
    /// track never guesses (LAT-8, UIX-9).
    NotOpponentTurn,
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPlayerId(player_id) => write!(
                formatter,
                "{player_id:?} is not the UUID the login response carries"
            ),
            Self::NoRound => formatter.write_str("no round is running"),
            Self::NotParticipant => {
                formatter.write_str("this player is not playing the current round")
            }
            Self::NotOpponentTurn => {
                formatter.write_str("a premove can only be queued while the opponent is to move")
            }
        }
    }
}

impl std::error::Error for ClientError {}

/// The matchmaking queue as last reported (MAT-6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueView {
    /// Whether the player waits in a queue (MAT-6).
    pub state: QueueState,
    /// Seconds waited, as the server counted them (MAT-6).
    pub waited_secs: u64,
}

impl Default for QueueView {
    fn default() -> Self {
        Self {
            state: QueueState::NotQueued,
            waited_secs: 0,
        }
    }
}

/// A pairing the server announced, until its lobby arrives (MAT-3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchFoundView {
    /// The lobby both players were seated in (MAT-3).
    pub lobby_id: LobbyId,
    /// Seconds to accept, `15` today (MAT-3).
    pub accept_secs: u64,
}

/// A slot's countdown before it starts (PRO-22, RND-15, UIX-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundCountdownView {
    /// Slot index from `0` (RND-2).
    pub round_index: u32,
    /// Seconds until the slot starts, as the server announced them (PRO-22).
    pub starts_in_secs: u64,
}

/// One player's last reported presence (PRS-4, UIX-7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresenceView {
    /// Which player.
    pub player: PlayerId,
    /// Their new status.
    pub status: PlayerStatus,
}

/// The last rejection the server answered (PRO-8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerErrorView {
    /// The code a UI branches on (PRO-8).
    pub code: ErrorCode,
    /// The server's text, for a human only (PRO-8).
    pub message: String,
}

/// The current round as the server last described it (PLAN 2.6, LAT-8).
#[derive(Clone, Debug)]
pub struct RoundView {
    /// Slot index from `0` (RND-2).
    pub index: u32,
    /// The selected game (RND-4).
    pub game_id: GameId,
    /// Display name of that game (GAM-1).
    pub game_name: String,
    /// Who plays this round, in first-mover order (RND-11).
    pub participants: Vec<PlayerId>,
    /// Whether this player is playing this round (PRO-14, PRS-7).
    pub is_participant: bool,
    /// Seconds the round may run.
    pub time_limit_secs: u64,
    /// Remaining milliseconds per seat, in participant order, as the last game
    /// broadcast reported them (LAT-8, GME-10).
    pub clocks_ms: Option<[u32; 2]>,
    /// Places, one per participant, once the round was scored (SCR-3).
    pub placements: Vec<Placement>,
    /// Points this round earned (SCR-6).
    pub points: Vec<PlayerPoints>,
    /// The absent players in a forfeit round (RND-14).
    pub forfeit: Vec<PlayerId>,
    /// Why the slot produced no score, when it was skipped (RND-6).
    pub skip: Option<SkipReason>,
    /// The round replayed through its game crate, for hints and the turn display
    /// (UIX-9). `None` for a game this build has no board for.
    hints: Option<RoundHints>,
    /// This client sent the draw offer the next `OfferDraw` broadcast applies
    /// (GME-6, GME-10). A broadcast carries the applied action but no seat, so
    /// the replay learns which seat offered from what this client sent.
    own_offer: bool,
    /// The last control action the round broadcast applied: `resign`,
    /// `offer_draw`, `accept_draw` or `decline_draw` (GME-6, GME-10).
    ///
    /// GME-10 broadcasts the applied action but no seat and no reason, so the
    /// match screen reads the answer's kind from here: a draw offer the
    /// opponent declined, or how the round ended, without guessing from a
    /// phase change.
    pub last_control: Option<&'static str>,
}

impl RoundView {
    /// The seat of `player`, `0` being the first mover (GME-3, RND-11).
    pub fn seat_of(&self, player: PlayerId) -> Option<u8> {
        self.participants
            .iter()
            .position(|seated| *seated == player)
            .and_then(|index| u8::try_from(index).ok())
    }

    /// The seat the game crate says is to move (UIX-9).
    ///
    /// `None` while the game ended, when the round could not be replayed from its
    /// start, or for a game this build has no board for.
    pub fn side_to_move(&self) -> Option<u8> {
        self.hints.as_ref().and_then(RoundHints::side_to_move)
    }

    /// Whether `player` is to move; `None` when the mirror cannot tell (LAT-4).
    pub fn is_my_turn(&self, player: PlayerId) -> Option<bool> {
        Some(self.seat_of(player)? == self.side_to_move()?)
    }

    /// Whether the side to move has yet to make its first move of the round
    /// (CLK-6). `None` when the mirror cannot tell (LAT-4).
    pub fn first_move_pending(&self) -> Option<bool> {
        self.hints.as_ref().and_then(RoundHints::first_move_pending)
    }

    /// The replayed round, for the legal-move hints the UI asks for (UIX-9).
    pub fn hints(&self) -> Option<&RoundHints> {
        self.hints.as_ref()
    }

    /// The marked terrain of the round's board, as `(square, kind)` (XQ-1, DSQ-2,
    /// DSQ-3).
    ///
    /// It comes from the replayed game crate, like the pieces, so a board paints
    /// the crate's own terrain instead of a second copy of the rules (UIX-9).
    pub fn terrain(&self) -> Vec<(u8, &'static str)> {
        self.hints
            .as_ref()
            .map(RoundHints::terrain)
            .unwrap_or_default()
    }

    /// Whether `action` is this round's own `OfferDraw` bytes (GME-6, UIX-9).
    ///
    /// The bytes come from the game crate's own encoder, so the mirror never
    /// learns a draw tag (UIX-9).
    fn offers_draw(&self, action: &[u8]) -> bool {
        self.hints.as_ref().is_some_and(|hints| {
            hints
                .controls()
                .iter()
                .any(|(kind, bytes)| *kind == "offer_draw" && bytes == action)
        })
    }

    /// Track one `GameEvent` broadcast: its clocks and the replay behind the
    /// hints (LAT-8, UIX-9).
    fn observe_event(&mut self, payload: &[u8], me: PlayerId) {
        if let Some(broadcast) = crate::event::split(payload) {
            self.clocks_ms = Some(broadcast.clocks_ms);
            // GME-6, GME-10: a draw answer, an accepted draw and a resignation
            // are ordinary applied actions, so the kind is read from the
            // game crate's own bytes before the replay consumes them.
            let control = self.hints.as_ref().and_then(|hints| {
                hints
                    .controls()
                    .into_iter()
                    .find(|(_, bytes)| bytes.as_slice() == broadcast.action)
                    .map(|(kind, _)| kind)
            });
            if control.is_some() {
                self.last_control = control;
            }
        }
        let seat = self.seat_of(me);
        let own_offer = self.own_offer;
        if let Some(hints) = self.hints.as_mut() {
            hints.observe(payload, seat, own_offer);
        }
        // GME-6, GME-10: the echo of this client's own offer is now standing, so
        // the next `OfferDraw` broadcast to arrive is the opponent's.
        if own_offer
            && let Some(hints) = self.hints.as_ref()
            && let Some(seat) = seat
            && hints.draw_offers().get(usize::from(seat)) == Some(&true)
        {
            self.own_offer = false;
        }
    }
}

/// A draw offer that is standing, and whose it is (GME-6, UIX-4).
///
/// GME-6 lets each player keep one offer outstanding and lapses it when the other
/// declines or moves, so the offer and its answer are ordinary game actions the
/// round broadcasts to both seats. The replayed round therefore already knows the
/// answer and no server message has to carry it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawOffer {
    /// This player offered, so the answer is the opponent's.
    Mine,
    /// The opponent offered, so this player may accept or decline.
    Theirs,
}
/// Everything the client knows, fed only by [`ServerMessage`]s (PLAN 2.6).
#[derive(Clone, Debug)]
pub struct ClientState {
    me: PlayerId,
    phase: Option<Phase>,
    lobby: Option<LobbySnapshot>,
    lobby_code: Option<JoinCode>,
    public_lobbies: Vec<PublicLobby>,
    queue: QueueView,
    match_found: Option<MatchFoundView>,
    countdown: Option<RoundCountdownView>,
    round: Option<RoundView>,
    totals: Vec<PlayerPoints>,
    ranking: Vec<RankEntry>,
    presence: Vec<PresenceView>,
    rtt_ms: Option<u32>,
    last_error: Option<ServerErrorView>,
    lobby_closed: Option<LobbyClosedReason>,
    premove: Option<GameAction>,
    /// The lobby this client walked out of (UIX-4, LOB-17).
    ///
    /// The server answers `LeaveLobby` with nothing at all, so the shell clears
    /// the room itself; the snapshot another player's join causes can still list
    /// this player for a frame, and taking it would drag them back in.
    left: Option<LobbyId>,
    /// Whether the player walked out of the match that is still reporting.
    ///
    /// A leaver stays in the lobby's recipients until the entry is released, so
    /// the forfeit's `PlayerStatus`, `RoundScored` and `MatchFinished` arrive
    /// after the shell already went home (UIX-4, LOB-17). Taking them would drag
    /// the player to the results of a match they left, and a later "Play now"
    /// would paint those results instead of the queue.
    abandoned: bool,
}

impl ClientState {
    /// An empty mirror for the signed-in player.
    pub fn new(me: PlayerId) -> Self {
        Self {
            me,
            phase: None,
            lobby: None,
            lobby_code: None,
            public_lobbies: Vec::new(),
            queue: QueueView::default(),
            match_found: None,
            countdown: None,
            round: None,
            totals: Vec::new(),
            ranking: Vec::new(),
            presence: Vec::new(),
            rtt_ms: None,
            last_error: None,
            lobby_closed: None,
            premove: None,
            left: None,
            abandoned: false,
        }
    }

    /// Adopt the `player_id` the login response names (spec 1.1, WSP-8).
    ///
    /// A shell calls this once, at sign-in. `RoundStarting` names the round's
    /// participants, so which of them this client is follows from here.
    pub fn set_player(&mut self, me: PlayerId) {
        self.me = me;
    }

    /// This client's player (TYP-3).
    pub fn me(&self) -> PlayerId {
        self.me
    }

    /// The phase, `None` before the server has described one (PRO-14).
    pub fn phase(&self) -> Option<Phase> {
        self.phase
    }

    /// The whole lobby, as last broadcast (PRO-7, PRO-14).
    pub fn lobby(&self) -> Option<&LobbySnapshot> {
        self.lobby.as_ref()
    }

    /// The join code of a private lobby this client hosts (PRO-21).
    pub fn lobby_code(&self) -> Option<&JoinCode> {
        self.lobby_code.as_ref()
    }

    /// The public lobby list (PRO-15).
    pub fn public_lobbies(&self) -> &[PublicLobby] {
        &self.public_lobbies
    }

    /// The queue position (MAT-6).
    pub fn queue(&self) -> QueueView {
        self.queue
    }

    /// The pairing the server announced, if any (MAT-3).
    pub fn match_found(&self) -> Option<MatchFoundView> {
        self.match_found
    }

    /// The countdown before a slot starts, until `RoundStarting` arrives
    /// (PRO-22, UIX-4).
    pub fn countdown(&self) -> Option<RoundCountdownView> {
        self.countdown
    }

    /// The current or last processed round (PRO-14).
    pub fn round(&self) -> Option<&RoundView> {
        self.round.as_ref()
    }

    /// Match totals after the last scored round (SCR-10).
    pub fn totals(&self) -> &[PlayerPoints] {
        &self.totals
    }

    /// The final ranking, once the match is over (FIN-1).
    pub fn ranking(&self) -> &[RankEntry] {
        &self.ranking
    }

    /// Every player's last reported presence (PRS-4).
    pub fn presence(&self) -> &[PresenceView] {
        &self.presence
    }

    /// One player's last reported presence (PRS-4, UIX-7).
    pub fn status_of(&self, player: PlayerId) -> Option<PlayerStatus> {
        self.presence
            .iter()
            .find(|entry| entry.player == player)
            .map(|entry| entry.status)
    }

    /// The other participant of the current round, if it has one (UIX-7).
    pub fn opponent(&self) -> Option<PlayerId> {
        self.round
            .as_ref()?
            .participants
            .iter()
            .copied()
            .find(|player| *player != self.me)
    }

    /// The round-trip time of the last `Ping`/`Pong` pair, for the connection
    /// indicator (UIX-4).
    ///
    /// The mirror keeps no clock (LAT-8), so the shell times the pair and reports
    /// it with [`ClientState::set_rtt_ms`].
    pub fn rtt_ms(&self) -> Option<u32> {
        self.rtt_ms
    }

    /// Record the round-trip time a shell measured for one `Ping` (UIX-4).
    pub fn set_rtt_ms(&mut self, rtt_ms: u32) {
        self.rtt_ms = Some(rtt_ms);
    }

    /// The last structured rejection (PRO-8).
    pub fn last_error(&self) -> Option<&ServerErrorView> {
        self.last_error.as_ref()
    }

    /// Why the lobby ended without a match, once it did (PRO-17).
    pub fn lobby_closed(&self) -> Option<LobbyClosedReason> {
        self.lobby_closed
    }

    /// The standing draw offer involving this player, if any (GME-6, UIX-4).
    ///
    /// `None` when neither seat offered, when this player is not seated in the
    /// round, or when the position could not be replayed.
    pub fn draw_offer(&self) -> Option<DrawOffer> {
        let round = self.round.as_ref()?;
        let mine = usize::from(round.seat_of(self.me).filter(|seat| *seat < 2)?);
        let offers = round.hints()?.draw_offers();
        if offers[mine] {
            Some(DrawOffer::Mine)
        } else if offers[1 - mine] {
            Some(DrawOffer::Theirs)
        } else {
            None
        }
    }

    /// Forget the lobby a `LeaveLobby` just left (PRO-6, UIX-3).
    ///
    /// `LeaveLobby` releases the seat and is answered with nothing at all, so
    /// without this the mirror would keep a lobby the player is no longer in and the
    /// UI could never route back out of the room.
    ///
    /// It is also how the shell leaves a finished match (UIX-6). The server
    /// removes the lobby when the match ends, so the finished phase, the last
    /// round and the ranking describe a room that no longer exists; nothing later
    /// replaces them, so every frame after "Back to home" would route to the
    /// results screen again.
    pub fn left_lobby(&mut self) {
        self.left = self.lobby.as_ref().map(|lobby| lobby.lobby_id);
        self.lobby = None;
        self.lobby_code = None;
        self.match_found = None;
        self.countdown = None;
        self.round = None;
        self.ranking.clear();
        self.totals.clear();
        self.lobby_closed = None;
        self.premove = None;
        self.phase = None;
        self.abandoned = true;
    }

    /// The one premove held, for the highlight UIX-5 asks for.
    pub fn premove(&self) -> Option<&GameAction> {
        self.premove.as_ref()
    }

    /// Whether a premove is held (UIX-5).
    pub fn has_premove(&self) -> bool {
        self.premove.is_some()
    }

    /// Whether this player is playing the current round (PRO-14, PRS-7).
    pub fn is_participant(&self) -> bool {
        self.round
            .as_ref()
            .is_some_and(|round| round.participants.contains(&self.me))
    }

    /// Whether the mirror says it is this player's turn (LAT-4).
    ///
    /// `None` when no round runs or when the position could not be replayed, so a
    /// caller that queues premoves refuses instead of guessing (LAT-8).
    pub fn is_my_turn(&self) -> Option<bool> {
        self.round.as_ref()?.is_my_turn(self.me)
    }

    /// The non-move actions the current round's game defines (GME-6).
    ///
    /// The bytes come from the game crate's own encoder, so a UI offers Resign and
    /// the draw steps without knowing an action tag (UIX-4, UIX-9).
    pub fn controls(&self) -> Vec<(&'static str, Vec<u8>)> {
        self.round
            .as_ref()
            .and_then(|round| round.hints())
            .map(|hints| hints.controls())
            .unwrap_or_default()
    }

    /// Note an action this client is about to send (GME-6, GME-10).
    ///
    /// A broadcast carries the applied action but no seat, so the replayed round
    /// cannot tell its own draw offer from the opponent's by itself (GME-10).
    /// The shell sends every move and control from here, so the mirror hears
    /// what left and can attribute the next `OfferDraw` echo to this player.
    pub fn note_sent_action(&mut self, action: &[u8]) {
        let Some(round) = self.round.as_mut() else {
            return;
        };
        if round.offers_draw(action) {
            round.own_offer = true;
        }
    }

    /// Feed one server message to the mirror and return the frames the same call
    /// requires (PLAN 2.6, LAT-4).
    ///
    /// The mirror is updated first, so the premove rule sees the turn the message
    /// just delivered: the opponent's move comes in, the held premove goes out in
    /// this same call (LAT-4, T-LAT-3).
    pub fn apply(&mut self, message: &ServerMessage) -> Vec<ClientMessage> {
        self.observe(message);
        match premove::release_after(self, message) {
            premove::Release::Hold => Vec::new(),
            premove::Release::Clear => {
                self.premove = None;
                Vec::new()
            }
            premove::Release::Send => self
                .premove
                .take()
                .map(commands::game_input)
                .into_iter()
                .collect(),
        }
    }

    /// Queue one premove, replacing any earlier one (LAT-4, UIX-5).
    ///
    /// # Errors
    /// [`ClientError::NoRound`] when no round is running,
    /// [`ClientError::NotParticipant`] when this player is not playing it, and
    /// [`ClientError::NotOpponentTurn`] when it is this player's own turn or the
    /// mirror cannot tell whose turn it is.
    pub fn queue_premove(&mut self, action: GameAction) -> Result<(), ClientError> {
        if let Some(refusal) = premove::queue_refusal(self) {
            return Err(refusal);
        }
        self.premove = Some(action);
        Ok(())
    }

    /// Drop the held premove; this is the one gesture UIX-5 asks for.
    pub fn cancel_premove(&mut self) {
        self.premove = None;
    }

    /// Drop the last refusal once the server describes the player's standing again
    /// (UIX-4): the error banner reports a live problem, not a history of them.
    fn clear_error(&mut self) {
        self.last_error = None;
    }

    /// Whether a message describes the room or match this player walked out of
    /// (UIX-4).
    ///
    /// A lobby snapshot names its room, so the `left` latch answers for it; the
    /// queue is the next thing the player asks for and never belongs to a room.
    /// Everything else is the left room still talking.
    fn describes_left_room(&self, message: &ServerMessage) -> bool {
        !matches!(
            message,
            ServerMessage::LobbyState { .. }
                | ServerMessage::PublicLobbies { .. }
                | ServerMessage::QueueStatus { .. }
                | ServerMessage::MatchFound { .. }
                | ServerMessage::LobbyCode { .. }
                | ServerMessage::Pong { .. }
                | ServerMessage::Error { .. }
        )
    }

    /// Update the mirror from one message (PLAN 2.6).
    fn observe(&mut self, message: &ServerMessage) {
        if self.abandoned && self.describes_left_room(message) {
            return;
        }
        match message {
            ServerMessage::LobbyState { snapshot } => {
                if self.left.as_ref() == Some(&snapshot.lobby_id) {
                    // UIX-4: a snapshot that still lists this player after they
                    // left describes the room they walked out of, not a new one.
                    return;
                }
                self.left = None;
                self.abandoned = false;
                let entered = self
                    .lobby
                    .as_ref()
                    .is_none_or(|lobby| lobby.lobby_id != snapshot.lobby_id);
                if entered {
                    // A different lobby: nothing of the old one describes this one.
                    self.lobby_code = None;
                    self.round = None;
                    self.totals.clear();
                    self.ranking.clear();
                    self.presence.clear();
                    self.lobby_closed = None;
                    self.match_found = None;
                    self.countdown = None;
                }
                if entered || self.phase.is_none() {
                    // PRO-14: a snapshot describes the lobby room, so it is the lobby
                    // phase only until a message that names a phase arrives (LAT-8).
                    // A different lobby always is the lobby phase: the phase before
                    // it described the room this player came from, which may have
                    // ended as a finished match. A reconnect still gets its real
                    // phase from the `Resync` that follows the snapshot.
                    self.phase = Some(Phase::Lobby);
                }
                self.lobby = Some(snapshot.clone());
                // PRO-14: a lobby room describes where this player now stands, so
                // "not seated in a lobby" from before it is stale.
                self.clear_error();
            }
            ServerMessage::PublicLobbies { lobbies } => self.public_lobbies = lobbies.clone(),
            ServerMessage::LobbyCode { code } => self.lobby_code = Some(code.clone()),
            ServerMessage::QueueStatus { state, waited_secs } => {
                self.queue = QueueView {
                    state: *state,
                    waited_secs: *waited_secs,
                };
            }
            ServerMessage::MatchFound {
                lobby_id,
                accept_secs,
            } => {
                self.match_found = Some(MatchFoundView {
                    lobby_id: *lobby_id,
                    accept_secs: *accept_secs,
                });
            }
            ServerMessage::RoundCountdown {
                round_index,
                starts_in_secs,
            } => {
                // PRO-22, UIX-4: the slot's countdown, shown until the slot
                // starts and `RoundStarting` replaces it.
                self.countdown = Some(RoundCountdownView {
                    round_index: *round_index,
                    starts_in_secs: *starts_in_secs,
                });
            }
            ServerMessage::RoundStarting {
                round_index,
                game_id,
                game_name,
                participants,
                time_limit_secs,
            } => {
                self.match_found = None;
                self.countdown = None;
                self.clear_error();
                // A round starting is the phase change (PRO-14); a client that was
                // present all along never receives `Resync`.
                self.phase = Some(Phase::InRound);
                self.round = Some(RoundView {
                    index: *round_index,
                    game_id: game_id.clone(),
                    game_name: game_name.clone(),
                    participants: participants.clone(),
                    is_participant: participants.contains(&self.me),
                    time_limit_secs: *time_limit_secs,
                    clocks_ms: None,
                    placements: Vec::new(),
                    points: Vec::new(),
                    forfeit: Vec::new(),
                    skip: None,
                    hints: RoundHints::new(game_id.0.as_str()),
                    own_offer: false,
                    last_control: None,
                });
            }
            ServerMessage::GameEvent { payload } => {
                let me = self.me;
                if let Some(round) = self.round.as_mut() {
                    round.observe_event(payload.0.as_slice(), me);
                }
            }
            // LAT-4: the premove rule clears the queue on a rejection, so nothing
            // of the mirror changes here (GAM-13).
            ServerMessage::InputRejected { .. } => {}
            ServerMessage::LobbyClosed { reason } => {
                // UIX-4: a lobby this player walked out of cannot close under
                // them, so the close they caused is not news to them.
                if self.left.take().is_some() {
                    return;
                }
                self.lobby_closed = Some(*reason);
                // LOB-17: a match that ends early still closes its lobby, so this
                // frame arrives after `MatchFinished`. The finished phase is what
                // the results screen is chosen from (UIX-6), so it is not undone.
                if self.phase != Some(Phase::MatchFinished) {
                    self.phase = Some(Phase::Cancelled);
                }
            }
            ServerMessage::RoundScored {
                round_index,
                placements,
                points,
                forfeit,
            } => {
                if let Some(round) = self.round.as_mut()
                    && round.index == *round_index
                {
                    // RND-10: the slot is scored, so the round is over for display
                    // and the premove rule clears the queue (LAT-4).
                    self.phase = Some(Phase::RoundFinished);
                    round.placements = placements.clone();
                    round.points = points.clone();
                    round.forfeit = forfeit.clone();
                }
            }
            ServerMessage::RoundSkipped {
                round_index,
                reason,
            } => {
                if let Some(round) = self.round.as_mut()
                    && round.index == *round_index
                {
                    self.phase = Some(Phase::RoundFinished);
                    round.skip = Some(*reason);
                }
            }
            ServerMessage::ScoreUpdate { totals } => self.totals = totals.clone(),
            ServerMessage::PlayerStatus { player, status } => self.set_status(*player, *status),
            ServerMessage::Resync {
                phase,
                round_index,
                is_participant,
            } => {
                self.phase = Some(*phase);
                // UIX-7: a resync is the server saying what this player's standing
                // is after a reconnect, so an earlier refusal is history.
                self.clear_error();
                // PRO-14 describes the current or last processed slot. An index
                // that is not the round this mirror saw start is a stale one, so
                // it changes nothing rather than dropping a newer view.
                if let Some(round) = self.round.as_mut()
                    && round.index == *round_index
                {
                    round.is_participant = *is_participant;
                }
            }
            ServerMessage::MatchFinished { ranking } => {
                self.phase = Some(Phase::MatchFinished);
                self.ranking = ranking.clone();
            }
            ServerMessage::Error { code, message } => {
                self.last_error = Some(ServerErrorView {
                    code: *code,
                    message: message.clone(),
                });
            }
            // PRO-7: `Pong` only echoes the nonce. The RTT the connection
            // indicator shows belongs to the `Ping` the shell timed, so the mirror
            // takes it through `set_rtt_ms` and changes nothing here.
            ServerMessage::Pong { .. } => {}
        }
    }

    /// Record one presence change, replacing the player's earlier entry (PRS-4).
    fn set_status(&mut self, player: PlayerId, status: PlayerStatus) {
        match self
            .presence
            .iter_mut()
            .find(|entry| entry.player == player)
        {
            Some(entry) => entry.status = status,
            None => self.presence.push(PresenceView { player, status }),
        }
    }
}

/// The `snake_case` wire name of a phase, as `Resync` spells it (PRO-14).
pub fn phase_name(phase: Phase) -> &'static str {
    match phase {
        Phase::Lobby => "lobby",
        Phase::Starting => "starting",
        Phase::InRound => "in_round",
        Phase::RoundFinished => "round_finished",
        Phase::MatchFinished => "match_finished",
        Phase::Cancelled => "cancelled",
    }
}

/// The `snake_case` wire name of a queue state (MAT-6).
pub fn queue_state_name(state: QueueState) -> &'static str {
    match state {
        QueueState::Queued => "queued",
        QueueState::NotQueued => "not_queued",
    }
}

/// The `snake_case` wire name of a presence status (PRS-4).
pub fn player_status_name(status: PlayerStatus) -> &'static str {
    match status {
        PlayerStatus::Present => "present",
        PlayerStatus::Away => "away",
        PlayerStatus::Removed => "removed",
    }
}

/// The `snake_case` wire name of a standings value (FIN-1).
pub fn standing_name(standing: Standing) -> &'static str {
    match standing {
        Standing::InMatch => "in_match",
        Standing::Removed => "removed",
    }
}

/// The `snake_case` wire name of a skip reason (RND-6).
pub fn skip_reason_name(reason: SkipReason) -> &'static str {
    match reason {
        SkipReason::NotEnoughPlayers => "not_enough_players",
        SkipReason::EmptyPool => "empty_pool",
        SkipReason::StartFailed => "start_failed",
        SkipReason::NoResults => "no_results",
        SkipReason::InvalidReport => "invalid_report",
        SkipReason::GameAborted => "game_aborted",
    }
}

/// The `snake_case` wire name of a lobby closure reason (PRO-17).
pub fn lobby_closed_reason_name(reason: LobbyClosedReason) -> &'static str {
    match reason {
        LobbyClosedReason::HostLeft => "host_left",
        LobbyClosedReason::IdleTimeout => "idle_timeout",
        LobbyClosedReason::Cancelled => "cancelled",
        LobbyClosedReason::Overload => "overload",
    }
}
