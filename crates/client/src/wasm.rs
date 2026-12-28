//! `wasm_bindgen` bindings for the web, desktop and mobile shells (PLAN section
//! 7, WSP-7).
//!
//! The TypeScript UI owns rendering and nothing else: it hands every server
//! frame to [`ClientSession::apply_frame`], paints [`ClientSession::snapshot`],
//! and sends back the frames that call returned. Because the state mirror, the
//! premove rule (LAT-4, UIX-5) and the legal-move hints (UIX-9) live in Rust,
//! the browser, the desktop wrapper and any native shell behave identically.
//!
//! Everything here is a thin projection: no rule, no clock decision and no
//! score is computed on this side (PRO-5, LAT-8).
#![cfg(feature = "wasm")]

use js_sys::{Array, Object, Reflect, Uint8Array};
use superminigames_core::config::GameFilterMode;
use superminigames_core::game::GameAction;
use superminigames_core::ids::{GameId, JoinCode, LobbyId};
use superminigames_protocol::{
    ClientMessage, LobbyConfig, LobbyVisibility, ProtocolError, RECONNECT_GRACE_SECS, decode_server,
};
use uuid::Uuid;
use wasm_bindgen::JsError;
use wasm_bindgen::prelude::*;

use crate::clock_display;
use crate::commands;
use crate::hints::GAME_IDS;
use crate::state::{
    ClientState, DrawOffer, lobby_closed_reason_name, parse_player_id, phase_name, player_id_text,
    player_status_name, queue_state_name, skip_reason_name, standing_name,
};

/// `ROUND_BREAK` from `engine`, repeated for the results countdown (UIX-6).
///
/// See [`ClientSession::round_break_secs`] for why this is a copy.
const ROUND_BREAK_SECS: u64 = 5;

/// One client-side session: the mirror, the premove slot and the frames to send
/// (PLAN 2.6).
#[wasm_bindgen]
pub struct ClientSession {
    state: ClientState,
}

#[wasm_bindgen]
impl ClientSession {
    /// A session for the `player_id` the login response carried (SEC-6).
    ///
    /// # Errors
    /// Throws when `player_id` is not the hyphenated UUID the login JSON holds.
    #[wasm_bindgen(constructor)]
    pub fn new(player_id: &str) -> Result<ClientSession, JsError> {
        let me = parse_player_id(player_id).map_err(js_error)?;
        Ok(ClientSession {
            state: ClientState::new(me),
        })
    }

    /// Feed one server frame and return the frames this call requires (LAT-4).
    ///
    /// The mirror is updated first, so a premove released by the opponent's move
    /// comes back here, in the same call (T-LAT-3).
    ///
    /// # Errors
    /// Throws when the frame is not a server message this build understands
    /// (PRO-1, PRO-2).
    pub fn apply_frame(&mut self, frame: &[u8]) -> Result<Array, JsError> {
        let envelope = decode_server(frame).map_err(protocol_error)?;
        let outbound = self.state.apply(&envelope.msg);
        let frames = Array::new();
        for message in outbound {
            let encoded = commands::encode(&message).map_err(protocol_error)?;
            frames.push(&Uint8Array::from(encoded.as_slice()));
        }
        Ok(frames)
    }

    /// The whole mirror as one plain JS object to paint (UIX-1 to UIX-7).
    pub fn snapshot(&self) -> JsValue {
        snapshot(&self.state)
    }

    /// Queue the move the player made while it was the opponent's turn (UIX-5).
    ///
    /// # Errors
    /// Throws with the reason the queue refused it: no round, this player is not
    /// a participant, or it is this player's own turn (LAT-4).
    pub fn queue_premove(&mut self, action: &[u8]) -> Result<(), JsError> {
        self.state
            .queue_premove(GameAction(action.to_vec()))
            .map_err(js_error)
    }

    /// Drop the held premove; this is the one gesture UIX-5 asks for.
    pub fn cancel_premove(&mut self) {
        self.state.cancel_premove();
    }

    /// The held premove, for the highlight, or `null` when none is held.
    pub fn premove(&self) -> JsValue {
        match self.state.premove() {
            Some(action) => Uint8Array::from(action.0.as_slice()).into(),
            None => JsValue::NULL,
        }
    }

    /// Whether a premove is held (UIX-5).
    pub fn has_premove(&self) -> bool {
        self.state.has_premove()
    }

    /// Record the round-trip time the shell measured for one `Ping` (UIX-4).
    pub fn set_rtt_ms(&mut self, rtt_ms: u32) {
        self.state.set_rtt_ms(rtt_ms);
    }

    /// Whether it is this player's turn; `undefined` when unknown (LAT-4).
    pub fn is_my_turn(&self) -> Option<bool> {
        self.state.is_my_turn()
    }

    /// This player's seat, `0` being the first mover; `undefined` when unknown.
    pub fn my_seat(&self) -> Option<u8> {
        let round = self.state.round()?;
        round.seat_of(self.state.me())
    }

    /// The seat the game crate says is to move (UIX-9).
    pub fn side_to_move(&self) -> Option<u8> {
        self.state.round()?.side_to_move()
    }

    /// The marked terrain of the round's board, as `{ square, kind }` (XQ-1,
    /// DSQ-2, DSQ-3).
    ///
    /// The terrain is the game crate's own rule data, so a board paints what the
    /// rules hold instead of a second copy of them (UIX-9). It is empty when no
    /// round runs or when that game marks no terrain.
    pub fn terrain(&self) -> Array {
        let terrain = Array::new();
        let Some(round) = self.state.round() else {
            return terrain;
        };
        for (square, kind) in round.terrain() {
            let entry = Object::new();
            put_num(&entry, "square", f64::from(square));
            put_str(&entry, "kind", kind);
            terrain.push(&entry);
        }
        terrain
    }

    /// The standing draw offer from this player's point of view (GME-6, UIX-4):
    /// `"mine"` while the opponent decides, `"theirs"` while this player decides,
    /// and `null` when none stands.
    pub fn draw_offer(&self) -> Option<String> {
        self.state.draw_offer().map(|offer| match offer {
            DrawOffer::Mine => "mine".to_string(),
            DrawOffer::Theirs => "theirs".to_string(),
        })
    }

    /// Forget the lobby a `LeaveLobby` just left (PRO-6, UIX-3).
    ///
    /// The server answers `LeaveLobby` with nothing at all, so the shell reports it
    /// here the moment it sends the request; otherwise the mirror keeps a lobby the
    /// player has left and the UI can never route back home.
    pub fn left_lobby(&mut self) {
        self.state.left_lobby();
    }

    /// The clocks the last broadcast reported, in participant order (LAT-8).
    pub fn clocks_ms(&self) -> Array {
        let clocks = self
            .state
            .round()
            .and_then(|round| round.clocks_ms)
            .unwrap_or([0, 0]);
        numbers(&[clocks[0], clocks[1]])
    }

    /// The clocks to paint now, counted down for display only (UIX-4, LAT-8).
    ///
    /// Before the round's first broadcast the server clocks are not known yet,
    /// so the display holds the CLK-1 share (both players half the round limit)
    /// unchanged instead of guessing that the first mover has been running
    /// since the round started. A guess would tick down and then jump back up
    /// when the first real values arrived. Once a broadcast lands its values
    /// are the display, counted down locally from then on.
    pub fn displayed_clocks_ms(&self, elapsed_ms: f64) -> Array {
        let Some(round) = self.state.round() else {
            return numbers(&[0, 0]);
        };
        let Some(clocks) = round.clocks_ms else {
            let half = u32::try_from(round.time_limit_secs.saturating_mul(500)).unwrap_or(u32::MAX);
            return numbers(&[half, half]);
        };
        let elapsed = if elapsed_ms.is_finite() && elapsed_ms > 0.0 {
            elapsed_ms as u64
        } else {
            0
        };
        let pending = round.first_move_pending() == Some(true);
        let shown = clock_display::remaining_ms(clocks, round.side_to_move(), pending, elapsed);
        numbers(&shown)
    }

    /// The squares `from` may legally move to, for the highlight (UIX-9).
    ///
    /// The list comes from the game crate's own move generation, never from a
    /// second copy of the rules.
    pub fn hint_targets(&self, from: u8) -> Vec<u8> {
        self.state
            .round()
            .and_then(|round| round.hints())
            .map(|hints| hints.targets(from))
            .unwrap_or_default()
    }

    /// The actions the game crate would accept from `from` that land on `to`.
    ///
    /// Each entry can be sent back unchanged as a `GameInput` action, which is
    /// what makes a premove a normal move (PRO-12, UIX-9). A chess promotion
    /// answers with one entry per promotion piece, so the caller picks (CHS-3).
    /// Matching by target square keeps the click on the piece the player meant
    /// even though the hinted targets are sorted and deduplicated.
    pub fn hint_actions_to(&self, from: u8, to: u8) -> Array {
        let actions = Array::new();
        let Some(hints) = self.state.round().and_then(|round| round.hints()) else {
            return actions;
        };
        for (landing, action) in hints.actions(from) {
            if landing == to {
                actions.push(&Uint8Array::from(action.as_slice()));
            }
        }
        actions
    }

    /// The non-move actions the current round's game defines (GME-6).
    ///
    /// Each entry is `{ kind, action }`, `action` being the input bytes to hand
    /// back to [`ClientSession::cmd_game_input`]. The kinds and the bytes both come
    /// from the game crate, so the menu offers Resign and the draw steps without
    /// restating an action tag (UIX-4, UIX-9).
    pub fn control_actions(&self) -> Array {
        let controls = Array::new();
        for (kind, action) in self.state.controls() {
            let entry = Object::new();
            put_str(&entry, "kind", kind);
            put(&entry, "action", &Uint8Array::from(action.as_slice()));
            controls.push(&entry);
        }
        controls
    }

    /// The occupied squares of the round's board, as `{ square, seat, kind }`.
    ///
    /// The position is the game crate's own replay of the round, so the board
    /// paints what the rules hold and not a second copy of them (UIX-9,
    /// T-UIX-3). It is empty when no round runs or when this client has no board
    /// for that game yet, and those keep the placeholder board (T7.4).
    pub fn board_pieces(&self) -> Array {
        let pieces = Array::new();
        let Some(hints) = self.state.round().and_then(|round| round.hints()) else {
            return pieces;
        };
        for (square, seat, kind) in hints.pieces() {
            let entry = Object::new();
            put_num(&entry, "square", f64::from(square));
            put_num(&entry, "seat", f64::from(seat));
            put_str(&entry, "kind", kind);
            pieces.push(&entry);
        }
        pieces
    }

    /// How long the server lets an absent opponent reconnect (UIX-7, DEC-64).
    pub fn reconnect_grace_secs() -> f64 {
        RECONNECT_GRACE_SECS as f64
    }

    /// How long the results overlay stays up between rounds (UIX-6, RND-15).
    ///
    /// SPEC-GAP: `ROUND_BREAK` is defined in `engine` (`actor.rs`), which this
    /// crate may not depend on (spec 1.1), and `protocol` does not export it. The
    /// value is therefore repeated here. It should move to `protocol`, next to
    /// `RECONNECT_GRACE_SECS`, and this copy should then read it from there.
    pub fn round_break_secs() -> f64 {
        ROUND_BREAK_SECS as f64
    }

    /// The game ids this client can draw a board for, so a UI can pick one.
    pub fn game_ids() -> Array {
        let ids = Array::new();
        for id in GAME_IDS {
            ids.push(&JsValue::from_str(id));
        }
        ids
    }
}

/// One [`ProtocolError`] as the JS exception the UI catches (PRO-1).
fn protocol_error(error: ProtocolError) -> JsError {
    JsError::new(&error.to_string())
}

/// One client error as the JS exception the UI catches (LAT-4).
fn js_error<E: std::fmt::Display>(error: E) -> JsError {
    JsError::new(&error.to_string())
}

/// Set one property, ignoring the impossible failure (a string key on a plain
/// object cannot throw).
fn put(target: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(target, &JsValue::from_str(key), value);
}

/// Set one string property.
fn put_str(target: &Object, key: &str, value: &str) {
    put(target, key, &JsValue::from_str(value));
}

/// Set one number property.
fn put_num(target: &Object, key: &str, value: f64) {
    put(target, key, &JsValue::from_f64(value));
}

/// Set one boolean property.
fn put_bool(target: &Object, key: &str, value: bool) {
    put(target, key, &JsValue::from_bool(value));
}

/// Set one property to `null`, for a value the mirror does not have (LAT-8).
fn put_null(target: &Object, key: &str) {
    put(target, key, &JsValue::NULL);
}

/// Set one optional string property.
fn put_opt_str(target: &Object, key: &str, value: Option<&str>) {
    match value {
        Some(text) => put_str(target, key, text),
        None => put_null(target, key),
    }
}

/// An array of numbers, for clocks and coordinates.
fn numbers(values: &[u32]) -> Array {
    let array = Array::new();
    for value in values {
        array.push(&JsValue::from_f64(f64::from(*value)));
    }
    array
}

/// The mirror as the plain object the UI paints (UIX-1 to UIX-7).
fn snapshot(state: &ClientState) -> JsValue {
    let root = Object::new();
    put_str(&root, "playerId", &player_id_text(state.me()));
    put_opt_str(&root, "phase", state.phase().map(phase_name));

    match state.lobby() {
        Some(lobby) => {
            let seat = state
                .round()
                .and_then(|round| round.seat_of(state.me()))
                .map(i32::from)
                .or_else(|| {
                    let index = lobby
                        .seats
                        .iter()
                        .position(|entry| entry.player.id == state.me())?;
                    Some(i32::from(u8::try_from(index).ok()?))
                });
            match seat {
                Some(seat) => put_num(&root, "meSeat", f64::from(seat)),
                None => put_null(&root, "meSeat"),
            }
            put(&root, "lobby", &lobby_object(state));
        }
        None => {
            put_null(&root, "meSeat");
            put_null(&root, "lobby");
        }
    }

    put_opt_str(
        &root,
        "lobbyCode",
        state.lobby_code().map(|code| code.as_str()),
    );

    let lobbies = Array::new();
    for lobby in state.public_lobbies() {
        let entry = Object::new();
        put_str(&entry, "lobbyId", &lobby.lobby_id.0.to_string());
        put_str(&entry, "hostName", &lobby.host_name);
        put_num(&entry, "seatsTaken", f64::from(lobby.seats_taken));
        put_num(&entry, "maxSeats", f64::from(lobby.max_seats));
        put_num(&entry, "rounds", f64::from(lobby.rounds));
        put(
            &entry,
            "roundTimeLimitSecs",
            &JsValue::from_f64(lobby.round_time_limit_secs as f64),
        );
        lobbies.push(&entry);
    }
    put(&root, "publicLobbies", &lobbies);

    let queue = Object::new();
    put_str(&queue, "state", queue_state_name(state.queue().state));
    put(
        &queue,
        "waitedSecs",
        &JsValue::from_f64(state.queue().waited_secs as f64),
    );
    put(&root, "queue", &queue);

    match state.match_found() {
        Some(found) => {
            let entry = Object::new();
            put_str(&entry, "lobbyId", &found.lobby_id.0.to_string());
            put(
                &entry,
                "acceptSecs",
                &JsValue::from_f64(found.accept_secs as f64),
            );
            put(&root, "matchFound", &entry);
        }
        None => put_null(&root, "matchFound"),
    }

    match state.countdown() {
        Some(countdown) => {
            let view = Object::new();
            put_num(&view, "roundIndex", f64::from(countdown.round_index));
            put(
                &view,
                "startsInSecs",
                &JsValue::from_f64(countdown.starts_in_secs as f64),
            );
            put(&root, "countdown", &view);
        }
        None => put_null(&root, "countdown"),
    }

    match state.round() {
        Some(round) => put(&root, "round", &round_object(round, state)),
        None => put_null(&root, "round"),
    }

    let totals = Array::new();
    for entry in state.totals() {
        let points = Object::new();
        put_str(&points, "player", &player_id_text(entry.player));
        put_num(&points, "points", f64::from(entry.points));
        totals.push(&points);
    }
    put(&root, "totals", &totals);

    let ranking = Array::new();
    for entry in state.ranking() {
        let line = Object::new();
        put_str(&line, "player", &player_id_text(entry.player));
        put_num(&line, "rank", f64::from(entry.rank));
        put_num(&line, "totalPoints", f64::from(entry.total_points));
        put_str(&line, "standing", standing_name(entry.standing));
        ranking.push(&line);
    }
    put(&root, "ranking", &ranking);

    let presence = Array::new();
    for entry in state.presence() {
        let view = Object::new();
        put_str(&view, "player", &player_id_text(entry.player));
        put_str(&view, "status", player_status_name(entry.status));
        presence.push(&view);
    }
    put(&root, "presence", &presence);

    match state.rtt_ms() {
        Some(rtt) => put_num(&root, "rttMs", f64::from(rtt)),
        None => put_null(&root, "rttMs"),
    }

    match state.last_error() {
        Some(error) => {
            let view = Object::new();
            put_str(&view, "code", error.code.as_str());
            put_str(&view, "message", &error.message);
            put(&root, "lastError", &view);
        }
        None => put_null(&root, "lastError"),
    }

    put_opt_str(
        &root,
        "lobbyClosed",
        state.lobby_closed().map(lobby_closed_reason_name),
    );

    match state.premove() {
        Some(action) => put(&root, "premove", &Uint8Array::from(action.0.as_slice())),
        None => put_null(&root, "premove"),
    }

    root.into()
}

/// The lobby snapshot as the lobby room and the list paint it (UIX-2, UIX-3).
fn lobby_object(state: &ClientState) -> JsValue {
    let object = Object::new();
    let Some(lobby) = state.lobby() else {
        return object.into();
    };
    put_str(&object, "lobbyId", &lobby.lobby_id.0.to_string());
    put_str(&object, "host", &player_id_text(lobby.host));
    put_bool(&object, "private", lobby.private);
    put_bool(&object, "settingsLocked", lobby.settings_locked);

    let seats = Array::new();
    for seat in &lobby.seats {
        let entry = Object::new();
        put_str(&entry, "player", &player_id_text(seat.player.id));
        put_str(&entry, "name", &seat.player.name);
        put_bool(&entry, "ready", seat.ready);
        put_bool(&entry, "host", seat.player.id == lobby.host);
        let is_me = seat.player.id == state.me();
        put_bool(&entry, "me", is_me);
        seats.push(&entry);
    }
    put(&object, "seats", &seats);

    let config = Object::new();
    put_num(&config, "rounds", f64::from(lobby.config.rounds));
    put(
        &config,
        "roundTimeLimitSecs",
        &JsValue::from_f64(lobby.config.round_time_limit_secs as f64),
    );
    put_num(
        &config,
        "maxAbsentRoundStarts",
        f64::from(lobby.config.max_absent_round_starts),
    );
    let (kind, games) = filter_parts(&lobby.config.filter);
    put_str(&config, "filterKind", kind);
    let ids = Array::new();
    for id in games {
        ids.push(&JsValue::from_str(id));
    }
    put(&config, "filterGames", &ids);
    put(&object, "config", &config);

    object.into()
}

/// A game filter as its kind and its game ids (TYP-1).
fn filter_parts(filter: &GameFilterMode) -> (&'static str, Vec<&str>) {
    match filter {
        GameFilterMode::AllowList(ids) => {
            ("allow_list", ids.iter().map(|id| id.0.as_str()).collect())
        }
        GameFilterMode::BanList(ids) => ("ban_list", ids.iter().map(|id| id.0.as_str()).collect()),
    }
}

/// The current round as the match screen paints it (UIX-4, UIX-7).
fn round_object(round: &crate::state::RoundView, state: &ClientState) -> JsValue {
    let object = Object::new();
    put_num(&object, "index", f64::from(round.index));
    put_str(&object, "gameId", &round.game_id.0);
    put_str(&object, "gameName", &round.game_name);
    put(
        &object,
        "timeLimitSecs",
        &JsValue::from_f64(round.time_limit_secs as f64),
    );
    put_bool(&object, "isParticipant", round.is_participant);

    let participants = Array::new();
    for participant in &round.participants {
        participants.push(&JsValue::from_str(&player_id_text(*participant)));
    }
    put(&object, "participants", &participants);

    match round.clocks_ms {
        Some(clocks) => put(&object, "clocksMs", &numbers(&clocks)),
        None => put_null(&object, "clocksMs"),
    }

    match round.side_to_move() {
        Some(seat) => put_num(&object, "sideToMove", f64::from(seat)),
        None => put_null(&object, "sideToMove"),
    }
    match round.is_my_turn(state.me()) {
        Some(turn) => put_bool(&object, "isMyTurn", turn),
        None => put_null(&object, "isMyTurn"),
    }
    match round.seat_of(state.me()) {
        Some(seat) => put_num(&object, "mySeat", f64::from(seat)),
        None => put_null(&object, "mySeat"),
    }
    match round.first_move_pending() {
        Some(pending) => put_bool(&object, "firstMovePending", pending),
        None => put_null(&object, "firstMovePending"),
    }
    put_opt_str(&object, "lastControl", round.last_control);

    let placements = Array::new();
    for placement in &round.placements {
        let entry = Object::new();
        put_str(&entry, "player", &player_id_text(placement.player));
        put_num(&entry, "place", f64::from(placement.place));
        placements.push(&entry);
    }
    put(&object, "placements", &placements);

    let points = Array::new();
    for entry in &round.points {
        let view = Object::new();
        put_str(&view, "player", &player_id_text(entry.player));
        put_num(&view, "points", f64::from(entry.points));
        points.push(&view);
    }
    put(&object, "points", &points);

    let forfeit = Array::new();
    for player in &round.forfeit {
        forfeit.push(&JsValue::from_str(&player_id_text(*player)));
    }
    put(&object, "forfeit", &forfeit);

    match round.skip {
        Some(reason) => put_str(&object, "skip", skip_reason_name(reason)),
        None => put_null(&object, "skip"),
    }

    object.into()
}

/// The frames the UI sends for its own actions (PRO-6, PRO-12).
///
/// The TypeScript side never builds protocol bytes: it calls one of these, gets
/// the frame back and hands it to the socket. That keeps `deny_unknown_fields`,
/// the envelope version and the message shapes in Rust only (PRO-1, PRO-2).
#[wasm_bindgen]
impl ClientSession {
    /// "Play now": enter the quick matchmaking queue (MAT-1, UIX-1).
    pub fn cmd_join_queue(&self) -> Result<Uint8Array, JsError> {
        encode_command(&commands::join_quick_queue())
    }

    /// Leave the matchmaking queue (MAT-4).
    pub fn cmd_leave_queue(&self) -> Result<Uint8Array, JsError> {
        encode_command(&commands::leave_queue())
    }

    /// Ask for the public lobby list (UIX-2).
    pub fn cmd_list_public_lobbies(&self) -> Result<Uint8Array, JsError> {
        encode_command(&commands::list_public_lobbies())
    }

    /// Open a lobby with the host's settings (LOB-1, UIX-3).
    ///
    /// `games` is the filter's game-id list; `allowList` says whether it is an
    /// allow-list or a ban-list (TYP-1).
    ///
    /// # Errors
    /// Throws when a game id is not a string or the time limit is not a whole
    /// number of seconds.
    pub fn cmd_create_lobby(
        &self,
        rounds: u32,
        round_time_limit_secs: f64,
        max_absent_round_starts: u32,
        allow_list: bool,
        games: Array,
        private: bool,
    ) -> Result<Uint8Array, JsError> {
        let mut ids = Vec::new();
        for value in games.iter() {
            let Some(id) = value.as_string() else {
                return Err(JsError::new("game id must be a string"));
            };
            ids.push(GameId(id));
        }
        let filter = if allow_list {
            GameFilterMode::AllowList(ids)
        } else {
            GameFilterMode::BanList(ids)
        };
        let config = LobbyConfig {
            rounds,
            round_time_limit_secs: whole_secs(round_time_limit_secs)?,
            max_absent_round_starts,
            filter,
        };
        let visibility = if private {
            LobbyVisibility::Private
        } else {
            LobbyVisibility::Public
        };
        encode_command(&commands::create_lobby(config, visibility))
    }

    /// Join one of the public lobbies the list painted (PRO-20).
    ///
    /// # Errors
    /// Throws when `lobby_id` is not a UUID.
    pub fn cmd_join_lobby_by_id(&self, lobby_id: &str) -> Result<Uint8Array, JsError> {
        let uuid =
            Uuid::parse_str(lobby_id).map_err(|_| JsError::new("lobby id must be a UUID"))?;
        encode_command(&commands::join_lobby_by_id(LobbyId(uuid)))
    }

    /// Join a private lobby by the code a player typed (LOB-3).
    ///
    /// # Errors
    /// Throws when the code is not six `A-Z`/`0-9` characters (TYP-1).
    pub fn cmd_join_lobby_by_code(&self, code: &str) -> Result<Uint8Array, JsError> {
        let code = JoinCode::new(code).map_err(js_error)?;
        encode_command(&commands::join_lobby_by_code(code))
    }

    /// Mark ready, or accept a match (MAT-3, LOB-7).
    pub fn cmd_set_ready(&self, ready: bool) -> Result<Uint8Array, JsError> {
        encode_command(&commands::set_ready(ready))
    }

    /// Ask the server to start the match; only the host may (LOB-13).
    pub fn cmd_start_match(&self) -> Result<Uint8Array, JsError> {
        encode_command(&commands::start_match())
    }

    /// Leave the current lobby (LOB-10).
    pub fn cmd_leave_lobby(&self) -> Result<Uint8Array, JsError> {
        encode_command(&commands::leave_lobby())
    }

    /// One of this player's own moves, from the bytes a hint action carried
    /// (PRO-12, UIX-9).
    ///
    /// The mirror is told what left, so a draw offer it sent is attributed to
    /// this player when the server echoes it back (GME-6, GME-10).
    pub fn cmd_game_input(&mut self, action: &[u8]) -> Result<Uint8Array, JsError> {
        self.state.note_sent_action(action);
        encode_command(&commands::game_input_bytes(action.to_vec()))
    }

    /// A latency probe; the shell times the `Pong` and reports it with
    /// `setRttMs` (LAT-6, UIX-4).
    ///
    /// # Errors
    /// Throws when `nonce` is not a whole number in `u64` range.
    pub fn cmd_ping(&self, nonce: f64) -> Result<Uint8Array, JsError> {
        encode_command(&commands::ping(whole_u64(nonce, "nonce")?))
    }
}

/// Encode one command as the frame the socket sends (PRO-2).
fn encode_command(message: &ClientMessage) -> Result<Uint8Array, JsError> {
    let encoded = commands::encode(message).map_err(protocol_error)?;
    Ok(Uint8Array::from(encoded.as_slice()))
}

/// A JS number that must be a whole, non-negative second count (PRO-16).
fn whole_secs(value: f64) -> Result<u64, JsError> {
    whole_u64(value, "seconds")
}

/// A JS number that must be a whole, non-negative `u64`.
fn whole_u64(value: f64, what: &str) -> Result<u64, JsError> {
    let whole = value.is_finite() && value >= 0.0 && value.fract() == 0.0;
    if !whole || value > u64::MAX as f64 {
        return Err(JsError::new(&format!("{what} must be a whole number")));
    }
    Ok(value as u64)
}
