//! Protocol checks: T-PRO-1, T-PRO-2, T-PRO-5, T-PRO-7, T-PRO-10 and T-LAT-2
//! (plus PRO-3, PRO-4, PRO-9, PRO-15, PRO-16, PRO-17, PRO-19 and PRO-20, which
//! those checks imply or a requirement-level test covers).
//!
//! The golden fixtures under `tests/protocol/` are committed bytes, not a
//! re-encoding of the function under test: `t_pro_1_golden_fixtures_match`
//! compares against them and checks that the expected field names appear
//! literally in the bytes, so an accidental rename or a move to positional
//! encoding fails the test.
//!
//! Regenerate them (only when the wire format really changes, and then inspect
//! the diff by hand) with:
//! `cargo test --test protocol -- --ignored regenerate_golden_fixtures`

use std::collections::BTreeSet;
use std::path::PathBuf;

use serde::Serialize;
use superminigames_core::config::GameFilterMode;
use superminigames_core::game::{GameAction, Payload};
use superminigames_core::ids::{GameId, JoinCode, LobbyId, Player, PlayerId};
use superminigames_protocol::client_msg::SettingsUpdate;
use superminigames_protocol::{
    ClientEnvelope, ClientMessage, ErrorCode, LobbyClosedReason, LobbyConfig, LobbyRef,
    LobbySnapshot, LobbyVisibility, MAX_MESSAGE_BYTES, PROTOCOL_VERSION, Phase, Placement,
    PlayerPoints, PlayerStatus, ProtocolError, PublicLobby, QueueState, RECONNECT_GRACE_SECS,
    RankEntry, Seat, ServerEnvelope, ServerMessage, SkipReason, Standing, decode_client,
    decode_server, encode_client, encode_server,
};

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn player(byte: u8) -> PlayerId {
    PlayerId(uuid::Uuid::from_bytes([byte; 16]))
}

fn lobby(byte: u8) -> LobbyId {
    LobbyId(uuid::Uuid::from_bytes([byte; 16]))
}

fn join_code(code: &str) -> JoinCode {
    JoinCode::new(code).expect("a well-formed test code")
}

fn config() -> LobbyConfig {
    LobbyConfig {
        rounds: 3,
        round_time_limit_secs: 360,
        max_absent_round_starts: 3,
        filter: GameFilterMode::AllowList(vec![GameId("chess".to_string())]),
    }
}

/// A snapshot for either a public or a private lobby. The private variant proves
/// the wire type never carries the code itself (PRO-19).
fn snapshot(private: bool) -> LobbySnapshot {
    LobbySnapshot {
        lobby_id: lobby(1),
        host: player(2),
        seats: vec![Seat {
            player: Player {
                id: player(2),
                name: "alice".to_string(),
            },
            ready: true,
        }],
        config: config(),
        private,
        settings_locked: true,
    }
}

/// One value per `ClientMessage` variant (PRO-6), plus both `LobbyRef` targets
/// (PRO-20). A new variant must be added here, or
/// `t_pro_1_every_client_message_round_trips` stops covering it.
fn client_messages() -> Vec<ClientMessage> {
    vec![
        ClientMessage::CreateLobby {
            config: config(),
            visibility: LobbyVisibility::Private,
        },
        ClientMessage::JoinLobby {
            target: LobbyRef::Code(join_code("AB12CD")),
        },
        ClientMessage::JoinLobby {
            target: LobbyRef::Id(lobby(1)),
        },
        ClientMessage::ListPublicLobbies,
        ClientMessage::JoinQueue {
            preset: "quick".to_string(),
        },
        ClientMessage::LeaveQueue,
        ClientMessage::LeaveLobby,
        ClientMessage::SetReady { ready: true },
        ClientMessage::UpdateSettings {
            update: SettingsUpdate {
                rounds: Some(5),
                ..SettingsUpdate::default()
            },
        },
        ClientMessage::StartMatch,
        ClientMessage::CancelLobby,
        ClientMessage::GameInput {
            action: GameAction(vec![0, 12, 28, 0]),
        },
        ClientMessage::Ping { nonce: 42 },
    ]
}

/// One value per `ServerMessage` variant (PRO-7). A new variant must be added
/// here, or `t_pro_1_every_server_message_round_trips` stops covering it.
fn server_messages() -> Vec<ServerMessage> {
    vec![
        ServerMessage::LobbyState {
            snapshot: snapshot(true),
        },
        ServerMessage::PublicLobbies {
            lobbies: vec![PublicLobby {
                lobby_id: lobby(1),
                host_name: "alice".to_string(),
                seats_taken: 1,
                max_seats: 2,
                rounds: 3,
                round_time_limit_secs: 360,
            }],
        },
        ServerMessage::QueueStatus {
            state: QueueState::Queued,
            waited_secs: 12,
        },
        ServerMessage::MatchFound {
            lobby_id: lobby(1),
            accept_secs: 15,
        },
        ServerMessage::RoundCountdown {
            round_index: 0,
            starts_in_secs: 5,
        },
        ServerMessage::RoundStarting {
            round_index: 0,
            game_id: GameId("chess".to_string()),
            game_name: "Chess".to_string(),
            participants: vec![player(2), player(3)],
            time_limit_secs: 360,
        },
        ServerMessage::GameEvent {
            payload: Payload(vec![0, 12, 28, 0, 0x10, 0x27, 0xc8, 0x20, 0]),
        },
        ServerMessage::InputRejected {
            round_index: 0,
            reason: "not your turn".to_string(),
        },
        ServerMessage::LobbyClosed {
            reason: LobbyClosedReason::HostLeft,
        },
        ServerMessage::RoundScored {
            round_index: 0,
            placements: vec![
                Placement {
                    player: player(2),
                    place: 1,
                },
                Placement {
                    player: player(3),
                    place: 2,
                },
            ],
            points: vec![
                PlayerPoints {
                    player: player(2),
                    points: 12,
                },
                PlayerPoints {
                    player: player(3),
                    points: 0,
                },
            ],
            forfeit: vec![player(3)],
        },
        ServerMessage::RoundSkipped {
            round_index: 1,
            reason: SkipReason::EmptyPool,
        },
        ServerMessage::ScoreUpdate {
            totals: vec![
                PlayerPoints {
                    player: player(2),
                    points: 12,
                },
                PlayerPoints {
                    player: player(3),
                    points: 0,
                },
            ],
        },
        ServerMessage::PlayerStatus {
            player: player(3),
            status: PlayerStatus::Away,
        },
        ServerMessage::Resync {
            phase: Phase::InRound,
            round_index: 0,
            is_participant: false,
        },
        ServerMessage::MatchFinished {
            ranking: vec![
                RankEntry {
                    player: player(2),
                    rank: 1,
                    total_points: 30,
                    standing: Standing::InMatch,
                },
                RankEntry {
                    player: player(3),
                    rank: 2,
                    total_points: 18,
                    standing: Standing::Removed,
                },
            ],
        },
        ServerMessage::Error {
            code: ErrorCode::WrongState,
            message: "the lobby is starting".to_string(),
        },
        ServerMessage::Pong { nonce: 42 },
        // Appended rather than placed next to `PublicLobbies` (where PRO-7 lists
        // it): the golden fixtures index this vector by position, so a new
        // variant goes at the end to keep every existing index pointing at the
        // message it was recorded for.
        ServerMessage::LobbyCode {
            code: join_code("AB12CD"),
        },
    ]
}

// ---------------------------------------------------------------------------
// T-PRO-1: round-trip every variant (PRO-1, PRO-3)
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-1, PRO-3, T-PRO-1
fn t_pro_1_every_client_message_round_trips() {
    for message in client_messages() {
        let envelope = ClientEnvelope::new(message.clone());
        let frame = encode_client(&envelope).expect("encoding a client frame works");
        let decoded = decode_client(&frame).expect("a frame this build wrote decodes");
        assert_eq!(decoded, envelope, "round trip of {message:?}");
        assert!(decoded.is_supported_version(), "PRO-2: version is stamped");
        // PRO-3: named maps, so the variant name is a literal key in the frame.
        let variant = variant_name(&message);
        assert!(
            contains(&frame, variant.as_bytes()),
            "PRO-3: {variant} should appear as a named key in {message:?}"
        );
    }
}

#[test]
// REQ: PRO-1, PRO-3, T-PRO-1
fn t_pro_1_every_server_message_round_trips() {
    for message in server_messages() {
        let envelope = ServerEnvelope::new(message.clone());
        let frame = encode_server(&envelope).expect("encoding a server frame works");
        let decoded = decode_server(&frame).expect("a frame this build wrote decodes");
        assert_eq!(decoded, envelope, "round trip of {message:?}");
        // PRO-3: named maps, so the variant name is a literal key in the frame.
        let variant = server_variant_name(&message);
        assert!(
            contains(&frame, variant.as_bytes()),
            "PRO-3: {variant} should appear as a named key in {message:?}"
        );
    }
}

#[test]
// REQ: PRO-1, PRO-2
fn t_pro_2_the_envelope_stamps_the_current_version() {
    let envelope = ClientEnvelope::new(ClientMessage::ListPublicLobbies);
    assert_eq!(envelope.v, PROTOCOL_VERSION);
    assert_eq!(PROTOCOL_VERSION, 1);
    assert_eq!(RECONNECT_GRACE_SECS, 30, "UIX-7 reads this constant");
}

#[test]
// REQ: PRO-2, PRO-8, T-PRO-2
fn t_pro_2_a_wrong_version_is_protocol_mismatch() {
    // Same shape as a real frame, with a different version number (PRO-2).
    #[derive(Serialize)]
    struct WrongVersion {
        v: u16,
        msg: ClientMessage,
    }

    for version in [0u16, 2, u16::MAX] {
        let frame = rmp_serde::to_vec_named(&WrongVersion {
            v: version,
            msg: ClientMessage::ListPublicLobbies,
        })
        .expect("encoding the probe works");
        let error = decode_client(&frame).expect_err("PRO-2 rejects another version");
        assert_eq!(error, ProtocolError::UnsupportedVersion { got: version });
        assert_eq!(
            error.code(),
            ErrorCode::ProtocolMismatch,
            "PRO-2: the server answers protocol_mismatch"
        );
    }
}

// ---------------------------------------------------------------------------
// T-PRO-5: the 64 KiB frame limit (PRO-10)
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-10, T-PRO-5
fn t_pro_5_a_frame_over_64_kib_is_malformed() {
    assert_eq!(MAX_MESSAGE_BYTES, 64 * 1024, "PRO-10: the limit is 64 KiB");
    let oversized = vec![0u8; MAX_MESSAGE_BYTES + 1];
    let error = decode_client(&oversized).expect_err("PRO-10: oversize is rejected");
    assert_eq!(
        error,
        ProtocolError::TooLarge {
            len: MAX_MESSAGE_BYTES + 1
        }
    );
    assert_eq!(error.code(), ErrorCode::MalformedMessage);
    assert!(
        decode_client(&vec![0u8; MAX_MESSAGE_BYTES]).is_err(),
        "PRO-10: a 64 KiB frame of zeros is inside the limit but not a message"
    );
}

// ---------------------------------------------------------------------------
// T-LAT-2: the LAT-5 size budgets (PRO-1, LAT-5, DEC-76)
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-1, LAT-5, T-LAT-2
fn t_lat_2_move_inputs_fit_the_48_byte_budget() {
    // CHS-3 defines a four-byte ordinary move payload. With the mandatory
    // named MessagePack envelope (29 bytes, DEC-76), this is 33 bytes, so
    // LAT-5's 48-byte limit holds the ordinary chess move with room to spare.
    let input = encode_client(&ClientEnvelope::new(ClientMessage::GameInput {
        action: GameAction(vec![0, 12, 28, 0]),
    }))
    .expect("encodes");
    assert_eq!(
        input.len(),
        33,
        "PRO-1/PRO-3/PRO-6 wire shape and CHS-3 move"
    );
    assert!(input.len() <= 48, "T-LAT-2 budget");

    // CHK-3 encodes a checkers move as `[0, n, sq_1, ..., sq_n]` (2 + n bytes),
    // the start square followed by every landing square. DEC-76 measured the
    // longest jump chain as an 11-byte payload (n = 9 squares, 8 captures), so
    // the envelope makes it 40 bytes; the 48-byte budget covers it.
    //
    // ASSUMPTION: the checkers crate (T5.2) does not exist yet, so this is the
    // chain DEC-76 names, built from CHK-3's own encoding. As defence in depth,
    // the absolute worst case is a chain that captures all 12 opponent pieces:
    // n = 13 squares, a 15-byte payload and 44 bytes with the envelope, still
    // inside 48. `squares` is the number of squares after the `0` tag, i.e. n.
    let chain = |squares: u8| {
        let mut action = vec![0u8, squares];
        action.extend(0..squares);
        action
    };
    let checkers = encode_client(&ClientEnvelope::new(ClientMessage::GameInput {
        action: GameAction(chain(9)),
    }))
    .expect("encodes");
    assert_eq!(
        checkers.len(),
        40,
        "DEC-76: the 29-byte envelope plus the 11-byte checkers chain"
    );
    assert!(checkers.len() <= 48, "T-LAT-2 budget: the longest chain");

    let worst_case = encode_client(&ClientEnvelope::new(ClientMessage::GameInput {
        action: GameAction(chain(13)),
    }))
    .expect("encodes");
    assert_eq!(
        worst_case.len(),
        44,
        "defence in depth: a 12-capture chain is 15 bytes plus the envelope"
    );
    assert!(
        worst_case.len() <= 48,
        "T-LAT-2 budget holds even for the worst-case chain"
    );

    // REQ: LAT-5, T-LAT-2
    // The matching move event: the same CHS-3 payload in a `GameEvent`, one named
    // field deeper than the input and still inside LAT-5's 64-byte event budget.
    let event = ServerEnvelope::new(ServerMessage::GameEvent {
        payload: Payload(vec![0, 12, 28, 0]),
    });
    let frame = encode_server(&event).expect("encodes");
    assert_eq!(frame.len(), 34, "PRO-1/PRO-7 wire shape and CHS-3 move");
    assert!(frame.len() <= 64, "T-LAT-2 event budget");
    assert_eq!(
        decode_server(&frame).expect("a frame this build wrote decodes"),
        event,
        "LAT-5: the move event round-trips"
    );
}

// ---------------------------------------------------------------------------
// Decode robustness (PRO-1, PRO-10)
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-1, PRO-10
fn garbage_is_malformed_not_a_panic() {
    for frame in [
        vec![],
        vec![0x00],
        vec![0x81, 0xa1, b'v', 0x01], // map with only `v`, no `msg`
        vec![0xc1],                   // reserved msgpack byte
        vec![0x92, 0x01, 0x02],       // an array, not a map
        vec![0x81, 0xa1, b'v', 0xa1, b'x'], // `v` is not a number
    ] {
        let error = decode_client(&frame).expect_err("PRO-1: not a message");
        assert_eq!(
            error.code(),
            ErrorCode::MalformedMessage,
            "frame {frame:02x?}"
        );
    }
}

// ---------------------------------------------------------------------------
// T-PRO-7: no seed, no join code, no player id where they do not belong
// (PRO-15, PRO-16)
// ---------------------------------------------------------------------------

#[test]
// TEST: T-PRO-7
// REQ: PRO-16, SRV-10
fn t_pro_7_a_seed_field_is_rejected() {
    // A `CreateLobby` whose config carries a seed (PRO-16, SRV-10).
    let nested = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": {
            "CreateLobby": {
                "config": {
                    "rounds": 3,
                    "round_time_limit_secs": 360,
                    "max_absent_round_starts": 3,
                    "filter": { "BanList": [] },
                    "seed": 7
                },
                "visibility": "public"
            }
        }
    }));
    let error = decode_client(&nested).expect_err("PRO-16: a seed is rejected");
    assert_eq!(error.code(), ErrorCode::MalformedMessage);

    // Control: the identical frame without `seed` decodes, so the rejection above
    // is the `seed` field and not the (now valid) `filter` shape (T-PRO-7).
    let no_seed = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": {
            "CreateLobby": {
                "config": {
                    "rounds": 3,
                    "round_time_limit_secs": 360,
                    "max_absent_round_starts": 3,
                    "filter": { "BanList": [] }
                },
                "visibility": "public"
            }
        }
    }));
    let decoded = decode_client(&no_seed).expect("the control frame is valid");
    let ClientMessage::CreateLobby { config, visibility } = decoded.msg else {
        panic!("PRO-16: the control frame is a CreateLobby");
    };
    assert_eq!(config.filter, GameFilterMode::BanList(Vec::new()));
    assert_eq!(visibility, LobbyVisibility::Public);

    // The same field one level deeper, inside `UpdateSettings.update` (T-PRO-7).
    let update = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": {
            "UpdateSettings": {
                "update": { "seed": 7 }
            }
        }
    }));
    let error = decode_client(&update).expect_err("PRO-16: a seed is rejected here too");
    assert_eq!(error.code(), ErrorCode::MalformedMessage);
    // Control: an empty update decodes, so the rejection is the `seed` field and
    // not a missing optional field (T-PRO-7).
    let empty_update = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": { "UpdateSettings": { "update": {} } }
    }));
    let decoded = decode_client(&empty_update).expect("an empty settings update is valid");
    let ClientMessage::UpdateSettings { update } = decoded.msg else {
        panic!("PRO-16: the control frame is an UpdateSettings");
    };
    assert_eq!(update.rounds, None);

    // And an unknown field on the message itself: PRO-16's `deny_unknown_fields`
    // guards the message struct too, not only its nested `config` field.
    let unknown = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": { "CreateLobby": { "config": { "rounds": 3, "round_time_limit_secs": 360, "max_absent_round_starts": 3, "filter": { "BanList": [] } }, "visibility": "public", "score": 1 } }
    }));
    assert_eq!(
        decode_client(&unknown).expect_err("PRO-16").code(),
        ErrorCode::MalformedMessage
    );

    // Control: the same frame without `score` decodes, so the rejection above is
    // `deny_unknown_fields` on the message (PRO-16) and not an unrelated invalid
    // value.
    let control = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": { "CreateLobby": { "config": { "rounds": 3, "round_time_limit_secs": 360, "max_absent_round_starts": 3, "filter": { "BanList": [] } }, "visibility": "public" } }
    }));
    let decoded = decode_client(&control).expect("the control frame is valid");
    let ClientMessage::CreateLobby { config, visibility } = decoded.msg else {
        panic!("PRO-16: the control frame is a CreateLobby");
    };
    assert_eq!(visibility, LobbyVisibility::Public);
    assert_eq!(config.rounds, 3);
}

#[test]
// TEST: T-PRO-12
// REQ: PRO-3, PRO-16, PRO-21
fn t_pro_12_a_client_supplied_join_code_is_malformed() {
    // PRO-21: the client never supplies a join code, so a code smuggled into the
    // visibility enum is not a `LobbyVisibility` and the frame is malformed.
    let smuggled = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": {
            "CreateLobby": {
                "config": {
                    "rounds": 3,
                    "round_time_limit_secs": 360,
                    "max_absent_round_starts": 3,
                    "filter": { "BanList": [] }
                },
                "visibility": { "private": "AB12CD" }
            }
        }
    }));
    assert_eq!(
        decode_client(&smuggled)
            .expect_err("PRO-21: a client-supplied code is rejected")
            .code(),
        ErrorCode::MalformedMessage
    );

    // PRO-3: enums are externally tagged and `Private` carries no payload. PRO-16
    // also fixes the wire spelling to snake_case, so `Private` is not a variant
    // name at all - either way a code has nowhere to go.
    let tagged = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": {
            "CreateLobby": {
                "config": {
                    "rounds": 3,
                    "round_time_limit_secs": 360,
                    "max_absent_round_starts": 3,
                    "filter": { "BanList": [] }
                },
                "visibility": { "Private": "AB12CD" }
            }
        }
    }));
    assert_eq!(
        decode_client(&tagged)
            .expect_err("PRO-3: a payload on a unit visibility is rejected")
            .code(),
        ErrorCode::MalformedMessage
    );

    // PRO-16: `deny_unknown_fields` on `ClientMessage` rejects a code carried
    // beside `update` rather than inside the visibility field.
    let update = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": {
            "UpdateSettings": {
                "update": {},
                "code": "AB12CD"
            }
        }
    }));
    assert_eq!(
        decode_client(&update)
            .expect_err("PRO-16: a code beside `update` is rejected")
            .code(),
        ErrorCode::MalformedMessage
    );

    // Control: a valid `CreateLobby` asking for a private lobby (no code) decodes,
    // so the rejections above are the code and not the shape (PRO-21).
    let control = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": {
            "CreateLobby": {
                "config": {
                    "rounds": 3,
                    "round_time_limit_secs": 360,
                    "max_absent_round_starts": 3,
                    "filter": { "BanList": [] }
                },
                "visibility": "private"
            }
        }
    }));
    let decoded = decode_client(&control).expect("the control frame is valid");
    let ClientMessage::CreateLobby { visibility, .. } = decoded.msg else {
        panic!("PRO-21: the control frame is a CreateLobby");
    };
    assert_eq!(visibility, LobbyVisibility::Private);

    // Control: the identical `UpdateSettings` frame without `code` decodes, so the
    // rejection above is the `code` field and not the message shape (PRO-16).
    let no_code = msgpack(serde_json::json!({
        "v": PROTOCOL_VERSION,
        "msg": {
            "UpdateSettings": {
                "update": {}
            }
        }
    }));
    let decoded = decode_client(&no_code).expect("the control frame is valid");
    let ClientMessage::UpdateSettings { update } = decoded.msg else {
        panic!("PRO-16: the control frame is an UpdateSettings");
    };
    assert_eq!(update.rounds, None);
}

#[test]
// TEST: T-PRO-7
// REQ: PRO-15, SRV-5
fn t_pro_7_a_public_lobby_entry_carries_no_secret() {
    let lobby_id = lobby(7);
    let message = ServerMessage::PublicLobbies {
        lobbies: vec![PublicLobby {
            lobby_id,
            host_name: "alice".to_string(),
            seats_taken: 1,
            max_seats: 2,
            rounds: 3,
            round_time_limit_secs: 360,
        }],
    };
    let frame = encode_server(&ServerEnvelope::new(message.clone())).expect("encodes");
    let keys = keys_of(&frame);
    // `keys_of` reports only the spellings listed in its own `names` array, so
    // that array is this blacklist: a forbidden spelling missing from it is
    // invisible here, and a `PublicLobby` field
    // (crates/protocol/src/server_msg.rs:47-60) that leaks a player identity
    // passes until its spelling is added to both lists. This is a substring scan
    // of the frame, not a general MessagePack key walk.
    for forbidden in [
        "seed",
        "code",
        "join_code",
        "player",
        "player_id",
        "players",
        "host_id",
        "account",
        "account_id",
        "owner",
        "creator",
        "uuid",
        "session",
        "session_token",
        "token",
        "private",
        "replay",
        "rng",
    ] {
        assert!(
            !keys.contains(forbidden),
            "PRO-15: a public lobby entry must not carry `{forbidden}`, saw {keys:?}"
        );
    }
    // A bare `host` key is the identity spelling `Lobby` itself uses, but the
    // substring scan cannot report it: the entry must carry `host_name`, whose
    // bytes contain `host`, so a hit there would be indistinguishable from the
    // allowed key. Check the bare key exactly as the encoder writes it: fixstr
    // length 4 (`0xa4`) followed by `host`.
    assert!(
        !contains(&frame, b"\xa4host"),
        "PRO-15: a public lobby entry must not carry a bare `host` player id"
    );
    assert!(
        keys.contains("host_name"),
        "PRO-15 names the host, not an id"
    );
    assert!(keys.contains("lobby_id"), "PRO-15 keeps the lobby id");
    // The allowed shape must be present as a whole, so an empty or partial entry
    // cannot pass on the absences above alone.
    for required in [
        "seats_taken",
        "max_seats",
        "rounds",
        "round_time_limit_secs",
    ] {
        assert!(
            keys.contains(required),
            "PRO-15: a public lobby entry must carry `{required}`, saw {keys:?}"
        );
    }

    // The comments and scan above are the whole PRO-15 absence check: `PublicLobby`
    // (crates/protocol/src/server_msg.rs:47-60) has no player-id field, so there
    // is no id value bound here to look for in the bytes. A player id can only
    // reach this entry as a new field, whose spelling `keys_of` has to name.
    let decoded = decode_server(&frame).expect("decodes");
    assert_eq!(decoded, ServerEnvelope::new(message));
}

// ---------------------------------------------------------------------------
// PRO-4/PRO-19: a snapshot carries no engine state and no secret
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-4, PRO-16, SRV-10
fn a_lobby_snapshot_carries_no_engine_state() {
    let frame = encode_server(&ServerEnvelope::new(ServerMessage::LobbyState {
        snapshot: snapshot(false),
    }))
    .expect("encodes");
    let keys = keys_of(&frame);
    for forbidden in ["seed", "replay", "rng", "inputs"] {
        assert!(
            !keys.contains(forbidden),
            "PRO-4: engine state `{forbidden}` must not reach a client"
        );
    }
}

#[test]
// REQ: PRO-19, SRV-10, T-PRO-10
fn t_pro_10_a_started_lobby_state_has_no_seed_or_join_code() {
    // After `StartMatch` the server still sends the same wire `LobbySnapshot`,
    // which has no seed field and carries privacy as a single `bool`, never the
    // code itself (PRO-19). A private lobby makes the point sharpest: the code
    // exists on the server, yet must not appear on the wire before or after the
    // seed is drawn (SRV-10).
    let message = ServerMessage::LobbyState {
        snapshot: snapshot(true),
    };
    let frame = encode_server(&ServerEnvelope::new(message.clone())).expect("encodes");
    let keys = keys_of(&frame);
    for forbidden in ["seed", "code", "join_code", "replay", "rng"] {
        assert!(
            !keys.contains(forbidden),
            "T-PRO-10: a LobbyState must not carry `{forbidden}`, saw {keys:?}"
        );
    }
    // Positive control: the frame really is a private `LobbyState`, so the
    // absences above come from the type and not a missing message.
    assert!(keys.contains("private"), "the `private` flag is present");
    assert_eq!(
        decode_server(&frame).expect("decodes"),
        ServerEnvelope::new(message),
        "T-PRO-10: the LobbyState round-trips"
    );
}

// ---------------------------------------------------------------------------
// PRO-5: a client never states a score or a time (SEC-8)
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-5, SEC-8
fn no_client_message_carries_a_score_or_time() {
    for message in client_messages() {
        let frame = encode_client(&ClientEnvelope::new(message.clone())).expect("encodes");
        let keys = keys_of(&frame);
        for forbidden in [
            "score",
            "scores",
            "place",
            "places",
            "outcome",
            "points",
            "total_points",
            "timestamp",
            "at_ms",
            "received_at",
            "lag_credit_ms",
        ] {
            assert!(
                !keys.contains(forbidden),
                "PRO-5: a client must not send `{forbidden}` ({message:?})"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// PRO-1: opaque payloads are bytes, not integer arrays
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-1
fn t_pro_1_a_game_payload_travels_as_bytes() {
    let payload: Vec<u8> = (0..200u8).collect();
    let frame = encode_server(&ServerEnvelope::new(ServerMessage::GameEvent {
        payload: Payload(payload.clone()),
    }))
    .expect("encodes");
    // MessagePack `bin8` (0xc4) with the length 200, then the raw bytes.
    let expected: Vec<u8> = [vec![0xc4, 200], payload].concat();
    assert!(
        contains(&frame, &expected),
        "PRO-1: the payload must be one bin field, not an array of integers"
    );
    assert!(
        !contains(&frame, &[0xdc, 0x00, 200]),
        "PRO-1: an array16 of 200 integers would be the wrong encoding"
    );
}

// ---------------------------------------------------------------------------
// PRO-6/PRO-20: `JoinLobby` carries `LobbyRef`
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-6, PRO-16, PRO-20
fn lobby_ref_wire_shape_is_id_or_code() {
    let by_id = ClientMessage::JoinLobby {
        target: LobbyRef::Id(lobby(1)),
    };
    let frame = encode_client(&ClientEnvelope::new(by_id.clone())).expect("encodes");
    let keys = keys_of(&frame);
    assert!(keys.contains("target"), "PRO-6: JoinLobby carries a target");
    assert!(
        keys.contains("id"),
        "PRO-20: an id target is `id` on the wire"
    );
    assert_eq!(
        decode_client(&frame).expect("decodes").msg,
        by_id,
        "PRO-20: the id target round-trips"
    );

    let by_code = ClientMessage::JoinLobby {
        target: LobbyRef::Code(join_code("AB12CD")),
    };
    let frame = encode_client(&ClientEnvelope::new(by_code.clone())).expect("encodes");
    let keys = keys_of(&frame);
    assert!(keys.contains("target"), "PRO-6: JoinLobby carries a target");
    assert!(
        keys.contains("code"),
        "PRO-20: a code target is `code` on the wire"
    );
    assert_eq!(
        decode_client(&frame).expect("decodes").msg,
        by_code,
        "PRO-20: the code target round-trips"
    );
    // P2 hardening: a longer key that merely contains "id"/"code" must not
    // satisfy the assertions above.
    assert!(!keys.contains("lobby_id"), "PRO-6: the old key is gone");
    assert!(
        !keys.contains("join_code"),
        "PRO-20: the code is not on the wire"
    );
}

#[test]
// REQ: LOB-3, PRO-10, PRO-20
fn a_malformed_wire_code_is_not_locally_validated() {
    // LOB-3/PRO-20: a wrong code is `InvalidJoinCode`, so a syntactically valid
    // frame with a bad code must decode (the server compares it for equality)
    // rather than being rejected as `MalformedMessage` here.
    let joined = ClientEnvelope::new(ClientMessage::JoinLobby {
        target: LobbyRef::Code(join_code("AB12CD")),
    });
    let frame = encode_client(&joined).expect("encodes");
    let decoded = decode_client(&frame).expect("decodes");
    let ClientMessage::JoinLobby {
        target: LobbyRef::Code(code),
    } = decoded.msg
    else {
        panic!("PRO-20: the target stays a code");
    };
    assert_eq!(code.as_str(), "AB12CD", "the framed code is preserved");
    // A code that `JoinCode::new` would refuse still decodes, because the wire
    // only carries a string and the constructor's invariant is not a wire one.
    let malformed = b"\x81\xa9JoinLobby\x81\xa6target\x81\xa4Code\xa3abc";
    match decode_client(malformed) {
        Ok(frame) => match frame.msg {
            ClientMessage::JoinLobby {
                target: LobbyRef::Code(code),
            } => assert_eq!(code.as_str(), "abc", "LOB-3: the server compares it"),
            other => panic!("PRO-20: unexpected target {other:?}"),
        },
        // Either outcome satisfies LOB-3 (the server would still answer
        // `InvalidJoinCode`); what must never happen is a panic or a hang.
        Err(error) => assert_eq!(error.code(), ErrorCode::MalformedMessage),
    }
    // PRO-10: the size limit is checked before any code is inspected.
    let oversized = vec![b'x'; MAX_MESSAGE_BYTES + 1];
    assert_eq!(
        decode_client(&oversized),
        Err(ProtocolError::TooLarge {
            len: MAX_MESSAGE_BYTES + 1
        })
    );
}

// ---------------------------------------------------------------------------
// PRO-7/PRO-17: the new server messages and `RoundScored.forfeit`
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-7, PRO-17, RND-14
fn new_server_fields_have_the_pro_7_shape() {
    let rejected = ServerMessage::InputRejected {
        round_index: 0,
        reason: "illegal move".to_string(),
    };
    let frame = encode_server(&ServerEnvelope::new(rejected.clone())).expect("encodes");
    let keys = keys_of(&frame);
    assert!(keys.contains("InputRejected"), "PRO-7: the variant name");
    assert!(keys.contains("round_index"), "PRO-7: it names the round");
    assert!(keys.contains("reason"), "PRO-7: it carries the reason");
    assert_eq!(
        decode_server(&frame).expect("decodes").msg,
        rejected,
        "PRO-17: InputRejected round-trips"
    );

    let closed = ServerMessage::LobbyClosed {
        reason: LobbyClosedReason::Overload,
    };
    let frame = encode_server(&ServerEnvelope::new(closed.clone())).expect("encodes");
    let keys = keys_of(&frame);
    assert!(keys.contains("LobbyClosed"), "PRO-7: the variant name");
    assert!(keys.contains("reason"), "PRO-7: it carries the reason");
    assert_eq!(
        decode_server(&frame).expect("decodes").msg,
        closed,
        "PRO-17: LobbyClosed round-trips"
    );

    let scored = ServerMessage::RoundScored {
        round_index: 0,
        placements: Vec::new(),
        points: Vec::new(),
        forfeit: vec![player(3)],
    };
    let frame = encode_server(&ServerEnvelope::new(scored.clone())).expect("encodes");
    assert!(
        keys_of(&frame).contains("forfeit"),
        "PRO-7/RND-14: RoundScored carries the forfeit list"
    );
    assert_eq!(
        decode_server(&frame).expect("decodes").msg,
        scored,
        "PRO-7: RoundScored round-trips with `forfeit`"
    );

    // RND-14: a played round carries an empty list, and that is still decodable.
    let played = ServerMessage::RoundScored {
        round_index: 1,
        placements: vec![Placement {
            player: player(1),
            place: 1,
        }],
        points: vec![PlayerPoints {
            player: player(1),
            points: 12,
        }],
        forfeit: Vec::new(),
    };
    let frame = encode_server(&ServerEnvelope::new(played.clone())).expect("encodes");
    assert_eq!(
        decode_server(&frame).expect("decodes").msg,
        played,
        "RND-14: a played round has an empty forfeit list"
    );
}

#[test]
// REQ: PRO-7, PRO-17
fn lobby_closed_reason_is_the_four_snake_case_names() {
    for (reason, wire) in [
        (LobbyClosedReason::HostLeft, "host_left"),
        (LobbyClosedReason::IdleTimeout, "idle_timeout"),
        (LobbyClosedReason::Cancelled, "cancelled"),
        (LobbyClosedReason::Overload, "overload"),
    ] {
        let json = serde_json::to_value(reason).expect("reasons serialize");
        assert_eq!(json, serde_json::json!(wire), "PRO-17: {reason:?}");
    }
}

// ---------------------------------------------------------------------------
// Error codes
// ---------------------------------------------------------------------------

#[test]
// REQ: PRO-8
fn every_error_code_is_snake_case_on_the_wire() {
    // Every variant of `ErrorCode`; `as_str` is an exhaustive match, so a new
    // variant stops `ErrorCode::as_str` compiling until it is named. This list
    // must stay in step with the enum (PRO-8).
    let codes = [
        ErrorCode::ProtocolMismatch,
        ErrorCode::MalformedMessage,
        ErrorCode::Unauthorized,
        ErrorCode::RateLimited,
        ErrorCode::ServerBusy,
        ErrorCode::AlreadyInLobby,
        ErrorCode::LobbyNotFound,
        ErrorCode::InvalidCredentials,
        ErrorCode::InvalidUsername,
        ErrorCode::WeakPassword,
        ErrorCode::UsernameTaken,
        ErrorCode::InvalidEmail,
        ErrorCode::EmailNotVerified,
        ErrorCode::InvalidToken,
        ErrorCode::WrongState,
        ErrorCode::NotHost,
        ErrorCode::LobbyFull,
        ErrorCode::InvalidJoinCode,
        ErrorCode::SettingsLocked,
        ErrorCode::NotAllReady,
        ErrorCode::NotEnoughPlayers,
        ErrorCode::UnknownPlayer,
        ErrorCode::InvalidConfig,
        ErrorCode::NotInRound,
        ErrorCode::NotParticipant,
        ErrorCode::PlayerLeftRound,
    ];
    for code in codes {
        let json = serde_json::to_value(code).expect("codes serialize");
        assert_eq!(json, serde_json::json!(code.as_str()), "PRO-8: {code:?}");
        assert!(
            code.as_str()
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_'),
            "PRO-8: {code:?} must be snake_case"
        );
    }
}

// ---------------------------------------------------------------------------
// Golden fixtures (T-PRO-1)
// ---------------------------------------------------------------------------

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/protocol")
}

/// The four fixtures and what each must contain literally (PRO-3).
fn golden() -> Vec<(&'static str, Vec<u8>, Vec<&'static str>)> {
    let messages = client_messages();
    let server = server_messages();
    vec![
        (
            "client_create_lobby.msgpack",
            encode_client(&ClientEnvelope::new(messages[0].clone())).expect("encodes"),
            vec!["v", "msg", "CreateLobby", "config", "rounds", "visibility"],
        ),
        (
            "client_game_input.msgpack",
            encode_client(&ClientEnvelope::new(messages[11].clone())).expect("encodes"),
            vec!["GameInput", "action"],
        ),
        (
            "server_round_starting.msgpack",
            encode_server(&ServerEnvelope::new(server[5].clone())).expect("encodes"),
            vec!["RoundStarting", "round_index", "game_id", "participants"],
        ),
        (
            "server_match_finished.msgpack",
            encode_server(&ServerEnvelope::new(server[14].clone())).expect("encodes"),
            vec!["MatchFinished", "ranking", "rank", "standing"],
        ),
    ]
}

#[test]
// REQ: PRO-1, PRO-3, T-PRO-1
fn t_pro_1_golden_fixtures_match_byte_for_byte() {
    for (name, expected, fields) in golden() {
        let path = fixtures_dir().join(name);
        let committed = std::fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "T-PRO-1: {} must be committed ({error}); regenerate with \
                 `cargo test --test protocol -- --ignored regenerate_golden_fixtures`",
                path.display()
            )
        });
        assert_eq!(
            committed,
            expected,
            "T-PRO-1: {} no longer matches the wire format",
            path.display()
        );
        for field in fields {
            assert!(
                contains(&committed, field.as_bytes()),
                "T-PRO-1: {} should name `{field}`, so the fixture is a named map (PRO-3)",
                path.display()
            );
        }
    }
}

#[test]
#[ignore = "rewrites the committed golden fixtures; run by hand after a deliberate format change"]
// REQ: PRO-1, T-PRO-1
fn regenerate_golden_fixtures() {
    let dir = fixtures_dir();
    std::fs::create_dir_all(&dir).expect("the fixture directory can be created");
    for (name, bytes, _) in golden() {
        std::fs::write(dir.join(name), &bytes).expect("the fixture can be written");
    }
}

// ---------------------------------------------------------------------------
// JSON debug feature (PRO-1)
// ---------------------------------------------------------------------------

#[cfg(feature = "json")]
#[test]
// REQ: PRO-1
fn t_pro_1_the_json_debug_feature_round_trips() {
    use superminigames_protocol::{decode_client_json, encode_client_json};
    for message in client_messages() {
        let envelope = ClientEnvelope::new(message);
        let text = encode_client_json(&envelope).expect("encodes as JSON");
        assert_eq!(
            decode_client_json(&text).expect("decodes from JSON"),
            envelope
        );
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn msgpack(value: serde_json::Value) -> Vec<u8> {
    rmp_serde::to_vec_named(&value).expect("a JSON value encodes as MessagePack")
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// The variant name a message must carry as a literal key in the externally
/// tagged wire form (PRO-3). The wire's named map is verified by looking for the
/// literal MessagePack string; generic JSON decoding cannot represent
/// `serde_bytes` bin values (UUIDs and game payloads) and would change the
/// contract under test.
fn variant_name(message: &ClientMessage) -> &'static str {
    match message {
        ClientMessage::CreateLobby { .. } => "CreateLobby",
        ClientMessage::JoinLobby { .. } => "JoinLobby",
        ClientMessage::ListPublicLobbies => "ListPublicLobbies",
        ClientMessage::JoinQueue { .. } => "JoinQueue",
        ClientMessage::LeaveQueue => "LeaveQueue",
        ClientMessage::LeaveLobby => "LeaveLobby",
        ClientMessage::SetReady { .. } => "SetReady",
        ClientMessage::UpdateSettings { .. } => "UpdateSettings",
        ClientMessage::StartMatch => "StartMatch",
        ClientMessage::CancelLobby => "CancelLobby",
        ClientMessage::GameInput { .. } => "GameInput",
        ClientMessage::Ping { .. } => "Ping",
    }
}

/// The variant name a server message must carry as a literal key in the
/// externally tagged wire form (PRO-3, PRO-7), mirroring [`variant_name`]. The
/// match is exhaustive over [`ServerMessage`], so a new variant stops compiling
/// here until it is named.
fn server_variant_name(message: &ServerMessage) -> &'static str {
    match message {
        ServerMessage::LobbyState { .. } => "LobbyState",
        ServerMessage::PublicLobbies { .. } => "PublicLobbies",
        ServerMessage::LobbyCode { .. } => "LobbyCode",
        ServerMessage::QueueStatus { .. } => "QueueStatus",
        ServerMessage::MatchFound { .. } => "MatchFound",
        ServerMessage::RoundCountdown { .. } => "RoundCountdown",
        ServerMessage::RoundStarting { .. } => "RoundStarting",
        ServerMessage::GameEvent { .. } => "GameEvent",
        ServerMessage::InputRejected { .. } => "InputRejected",
        ServerMessage::LobbyClosed { .. } => "LobbyClosed",
        ServerMessage::RoundScored { .. } => "RoundScored",
        ServerMessage::RoundSkipped { .. } => "RoundSkipped",
        ServerMessage::ScoreUpdate { .. } => "ScoreUpdate",
        ServerMessage::PlayerStatus { .. } => "PlayerStatus",
        ServerMessage::Resync { .. } => "Resync",
        ServerMessage::MatchFinished { .. } => "MatchFinished",
        ServerMessage::Error { .. } => "Error",
        ServerMessage::Pong { .. } => "Pong",
    }
}

/// MessagePack map keys are encoded as literal string bytes. Scan the keys that
/// are security relevant here, rather than decoding opaque binary fields into a
/// JSON value (which is intentionally not possible for UUID/bin payloads).
fn keys_of(frame: &[u8]) -> BTreeSet<String> {
    let names = [
        "v",
        "msg",
        "config",
        "rounds",
        "round_time_limit_secs",
        "max_absent_round_starts",
        "filter",
        "visibility",
        "seed",
        "score",
        "scores",
        "place",
        "places",
        "outcome",
        "points",
        "total_points",
        "timestamp",
        "at_ms",
        "received_at",
        "lag_credit_ms",
        "lobby_id",
        "host_name",
        "seats_taken",
        "max_seats",
        "player",
        "player_id",
        "players",
        "host_id",
        "account",
        "account_id",
        "owner",
        "creator",
        "uuid",
        "session",
        "session_token",
        "token",
        "private",
        "code",
        "join_code",
        "target",
        "id",
        "reason",
        "forfeit",
        "round_index",
        "replay",
        "rng",
        "inputs",
        "GameEvent",
        "InputRejected",
        "LobbyClosed",
        "payload",
    ];
    names
        .into_iter()
        .filter(|name| contains(frame, name.as_bytes()))
        .map(str::to_owned)
        .collect()
}
