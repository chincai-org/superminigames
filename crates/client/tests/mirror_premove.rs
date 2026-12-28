//! The client mirror, the premove rule and the display clock (LAT-4, LAT-8,
//! UIX-4, UIX-5).
//!
//! TEST: T-LAT-3, T-UIX-2, T-UIX-3
//! REQ: LAT-4, UIX-5, GAM-13, UIX-9, PLAN 2.6

use superminigames_client::state::DrawOffer;
use superminigames_client::{
    ClientError, ClientState, GAME_IDS, RoundHints, RoundView, can_queue, format_ms,
    parse_player_id, remaining_ms,
};
use superminigames_core::config::GameFilterMode;
use superminigames_core::game::{GameAction, Payload};
use superminigames_core::ids::{GameId, JoinCode, LobbyId, Player, PlayerId};
use superminigames_games_chess::clock::Clocks;
use superminigames_games_chess::codec::{Action, encode_action, encode_event};
use superminigames_games_chess::state::Move;
use superminigames_protocol::{
    ClientMessage, ErrorCode, LobbyClosedReason, LobbyConfig, LobbySnapshot, Phase, Placement,
    PlayerPoints, PlayerStatus, PublicLobby, QueueState, RankEntry, Seat, ServerMessage,
    SkipReason, Standing,
};
use uuid::Uuid;

/// A deterministic player id.
fn player(n: u128) -> PlayerId {
    PlayerId(Uuid::from_u128(n))
}

/// The two participants of a chess round, the first mover first.
fn seats() -> [PlayerId; 2] {
    [player(1), player(2)]
}

/// The `RoundStarting` a chess round begins with.
fn round_starting(game_id: &str) -> ServerMessage {
    ServerMessage::RoundStarting {
        round_index: 0,
        game_id: GameId(game_id.to_string()),
        game_name: "Chess".to_string(),
        participants: seats().to_vec(),
        time_limit_secs: 360,
    }
}

/// One chess broadcast: the applied move, both clocks and the state byte
/// (GME-10).
fn chess_payload(from: u8, to: u8) -> Payload {
    let action = encode_action(Action::Move(Move::new(from, to)));
    encode_event(&action, Clocks::new(360_000), None)
}

/// A mirror that has just seen a chess round start, as `me`.
fn chess_state(me: PlayerId) -> ClientState {
    let mut state = ClientState::new(me);
    let _ = state.apply(&round_starting("chess"));
    state
}

/// The lobby snapshot a lobby room paints.
fn lobby_snapshot() -> LobbySnapshot {
    LobbySnapshot {
        lobby_id: LobbyId(Uuid::from_u128(9)),
        host: player(1),
        seats: vec![
            Seat {
                player: Player {
                    id: player(1),
                    name: "alice".to_string(),
                },
                ready: true,
            },
            Seat {
                player: Player {
                    id: player(2),
                    name: "bob".to_string(),
                },
                ready: false,
            },
        ],
        config: LobbyConfig {
            rounds: 3,
            round_time_limit_secs: 360,
            max_absent_round_starts: 3,
            filter: GameFilterMode::BanList(Vec::new()),
        },
        private: false,
        settings_locked: true,
    }
}

/// T-LAT-3: a queued premove is sent in the same call that processed the
/// opponent's move, and a rejection costs nothing and clears it.
#[test]
fn t_lat_3_premove_goes_out_in_the_same_call() {
    // Seat 1 is the second mover, so White is to move first (GME-3).
    let mut state = chess_state(player(2));
    assert_eq!(state.is_my_turn(), Some(false));
    assert!(can_queue(&state));

    let premove = GameAction(encode_action(Action::Move(Move::new(52, 36))));
    state.queue_premove(premove.clone()).expect("queue premove");
    assert!(state.has_premove());

    // White plays e2-e4; the mirror replays it, the turn passes, the premove
    // leaves in this same call (LAT-4).
    let outbound = state.apply(&ServerMessage::GameEvent {
        payload: chess_payload(12, 28),
    });
    assert_eq!(
        outbound,
        vec![ClientMessage::GameInput {
            action: premove.clone()
        }]
    );
    assert!(!state.has_premove());
    assert_eq!(state.is_my_turn(), Some(true));

    // A rejection clears the slot and sends nothing back (GAM-13, LAT-4).
    let rejected = state.apply(&ServerMessage::InputRejected {
        round_index: 0,
        reason: "not your move".to_string(),
    });
    assert!(rejected.is_empty());
    assert!(!state.has_premove());
}

/// T-UIX-2: a premove is held and highlighted, one call cancels it, it is sent
/// when the opponent's move arrives, and a rejection clears it.
#[test]
fn t_uix_2_premove_held_cancelled_sent_and_cleared() {
    let mut state = chess_state(player(2));
    let premove = GameAction(encode_action(Action::Move(Move::new(52, 36))));

    // Held: the match screen highlights `state.premove()`.
    state.queue_premove(premove.clone()).expect("queue premove");
    assert_eq!(state.premove(), Some(&premove));

    // Cancelled by one gesture (UIX-5).
    state.cancel_premove();
    assert!(!state.has_premove());
    assert!(
        state
            .apply(&ServerMessage::GameEvent {
                payload: chess_payload(12, 28)
            })
            .is_empty()
    );

    // Cleared on rejection, not resent later.
    let mut state = chess_state(player(2));
    state.queue_premove(premove).expect("queue premove");
    assert!(
        state
            .apply(&ServerMessage::InputRejected {
                round_index: 0,
                reason: "illegal".to_string(),
            })
            .is_empty()
    );
    assert!(!state.has_premove());

    // A premove is refused while it is this player's own turn (UIX-5).
    let mut own_turn = chess_state(player(1));
    assert_eq!(own_turn.is_my_turn(), Some(true));
    assert_eq!(
        own_turn.queue_premove(GameAction(vec![0, 12, 28, 0])),
        Err(ClientError::NotOpponentTurn)
    );
    assert!(!can_queue(&own_turn));
}

/// Every `ServerMessage` variant updates the mirror without panicking (PLAN
/// 2.6).
#[test]
fn t_uix_2_the_mirror_takes_every_server_message() {
    let mut state = chess_state(player(2));
    let messages = vec![
        ServerMessage::LobbyState {
            snapshot: lobby_snapshot(),
        },
        ServerMessage::PublicLobbies {
            lobbies: vec![PublicLobby {
                lobby_id: LobbyId(Uuid::from_u128(9)),
                host_name: "alice".to_string(),
                seats_taken: 1,
                max_seats: 2,
                rounds: 3,
                round_time_limit_secs: 360,
            }],
        },
        ServerMessage::LobbyCode {
            code: JoinCode::new("ABC123").expect("join code"),
        },
        ServerMessage::QueueStatus {
            state: QueueState::Queued,
            waited_secs: 5,
        },
        ServerMessage::MatchFound {
            lobby_id: LobbyId(Uuid::from_u128(9)),
            accept_secs: 15,
        },
        round_starting("chess"),
        ServerMessage::GameEvent {
            payload: chess_payload(12, 28),
        },
        ServerMessage::InputRejected {
            round_index: 0,
            reason: "illegal".to_string(),
        },
        ServerMessage::LobbyClosed {
            reason: LobbyClosedReason::HostLeft,
        },
        ServerMessage::RoundScored {
            round_index: 0,
            placements: vec![Placement {
                player: player(1),
                place: 1,
            }],
            points: vec![PlayerPoints {
                player: player(1),
                points: 4096,
            }],
            forfeit: Vec::new(),
        },
        ServerMessage::RoundSkipped {
            round_index: 1,
            reason: SkipReason::EmptyPool,
        },
        ServerMessage::ScoreUpdate {
            totals: vec![PlayerPoints {
                player: player(1),
                points: 4096,
            }],
        },
        ServerMessage::PlayerStatus {
            player: player(2),
            status: PlayerStatus::Away,
        },
        ServerMessage::Resync {
            phase: Phase::InRound,
            round_index: 0,
            is_participant: true,
        },
        ServerMessage::MatchFinished {
            ranking: vec![RankEntry {
                player: player(1),
                rank: 1,
                total_points: 4096,
                standing: Standing::InMatch,
            }],
        },
        ServerMessage::Error {
            code: ErrorCode::WrongState,
            message: "not now".to_string(),
        },
        ServerMessage::Pong { nonce: 7 },
    ];

    for message in &messages {
        let _ = state.apply(message);
    }

    assert_eq!(state.public_lobbies().len(), 1);
    assert!(state.lobby().is_some());
    assert_eq!(state.opponent(), Some(player(1)));
    assert_eq!(state.status_of(player(2)), Some(PlayerStatus::Away));
    assert!(state.last_error().is_some());
    assert_eq!(state.totals().len(), 1);
    assert_eq!(state.ranking().len(), 1);
    assert_eq!(state.lobby_closed(), Some(LobbyClosedReason::HostLeft));
    assert_eq!(
        state.lobby_code().map(JoinCode::as_str),
        Some("ABC123".to_string()).as_deref()
    );

    // A round that starts anew drops the previous scores (PLAN 2.6).
    let fresh = state.apply(&round_starting("chess"));
    assert!(fresh.is_empty());
    assert!(state.round().is_some_and(|round| round.points.is_empty()));
}

/// LOB-17 closes a finished match's lobby, so `LobbyClosed` arrives after
/// `MatchFinished`. The finished phase is what the results screen is chosen
/// from (UIX-6), so the closure must not undo it.
#[test]
fn t_uix_6_a_finished_match_survives_its_lobby_closing() {
    let mut state = chess_state(player(2));
    let _ = state.apply(&ServerMessage::MatchFinished {
        ranking: vec![RankEntry {
            player: player(1),
            rank: 1,
            total_points: 4096,
            standing: Standing::InMatch,
        }],
    });
    assert_eq!(state.phase(), Some(Phase::MatchFinished));

    let _ = state.apply(&ServerMessage::LobbyClosed {
        reason: LobbyClosedReason::Cancelled,
    });
    // The reason is still recorded; only the phase is kept (PRO-17).
    assert_eq!(state.phase(), Some(Phase::MatchFinished));
    assert_eq!(state.lobby_closed(), Some(LobbyClosedReason::Cancelled));

    // A lobby that never played is still cancelled (LOB-10).
    let mut lobby_only = ClientState::new(player(1));
    let _ = lobby_only.apply(&ServerMessage::LobbyClosed {
        reason: LobbyClosedReason::Cancelled,
    });
    assert_eq!(lobby_only.phase(), Some(Phase::Cancelled));
}

/// The server removes a lobby when the match ends and answers `LeaveLobby` with
/// nothing, so the shell forgets a finished match itself. Until it does, the
/// mirror's finished phase describes a room that is gone and every later frame
/// would route back to the results screen (UIX-6).
/// TEST: T-UIX-6
/// REQ: UIX-6, UIX-4, PRO-14
#[test]
fn t_uix_6_back_to_home_forgets_a_finished_match() {
    let mut state = ClientState::new(player(2));
    let _ = state.apply(&ServerMessage::LobbyState {
        snapshot: lobby_snapshot(),
    });
    let _ = state.apply(&round_starting("chess"));
    let _ = state.apply(&ServerMessage::MatchFinished {
        ranking: vec![RankEntry {
            player: player(1),
            rank: 1,
            total_points: 4096,
            standing: Standing::InMatch,
        }],
    });
    assert_eq!(state.phase(), Some(Phase::MatchFinished));
    assert!(state.round().is_some());
    assert_eq!(state.ranking().len(), 1);

    state.left_lobby();

    // Nothing of the finished match may route a screen or paint a result.
    assert_eq!(state.phase(), None);
    assert!(state.round().is_none());
    assert!(state.ranking().is_empty());
    assert!(state.totals().is_empty());
    assert!(state.lobby().is_none());
    assert_eq!(state.lobby_closed(), None);
    // A late snapshot of the finished lobby must not drag the player back in.
    let _ = state.apply(&ServerMessage::LobbyState {
        snapshot: lobby_snapshot(),
    });
    assert!(state.lobby().is_none());
    assert_eq!(state.phase(), None);
}

/// A leaver stays in the live lobby's recipients, so a forfeit's status, score
/// and `MatchFinished` arrive after the shell already went home (UIX-4, LOB-17).
/// TEST: T-UIX-4
/// REQ: UIX-4, LOB-17, PRO-14
#[test]
fn t_uix_4_a_forfeit_does_not_drag_the_leaver_back() {
    let mut state = ClientState::new(player(2));
    let _ = state.apply(&ServerMessage::LobbyState {
        snapshot: lobby_snapshot(),
    });
    let _ = state.apply(&round_starting("chess"));
    assert_eq!(state.phase(), Some(Phase::InRound));

    state.left_lobby();
    assert_eq!(state.phase(), None);

    // The forfeit's own frames still name the round that was left.
    let _ = state.apply(&ServerMessage::PlayerStatus {
        player: player(2),
        status: PlayerStatus::Removed,
    });
    let _ = state.apply(&ServerMessage::RoundScored {
        round_index: 0,
        placements: vec![Placement {
            player: player(1),
            place: 1,
        }],
        points: vec![PlayerPoints {
            player: player(1),
            points: 12,
        }],
        forfeit: vec![player(2)],
    });
    let _ = state.apply(&ServerMessage::MatchFinished {
        ranking: vec![RankEntry {
            player: player(1),
            rank: 1,
            total_points: 12,
            standing: Standing::InMatch,
        }],
    });
    let _ = state.apply(&ServerMessage::LobbyClosed {
        reason: LobbyClosedReason::Cancelled,
    });

    // None of it belongs to the player any more.
    assert_eq!(state.phase(), None);
    assert!(state.round().is_none());
    assert!(state.ranking().is_empty());
    assert_eq!(state.lobby_closed(), None);

    // The next room the player enters is taken as usual.
    let mut next = lobby_snapshot();
    next.lobby_id = LobbyId(Uuid::from_u128(12));
    let _ = state.apply(&ServerMessage::LobbyState { snapshot: next });
    assert_eq!(state.phase(), Some(Phase::Lobby));
    assert_eq!(
        state.lobby().map(|lobby| lobby.lobby_id),
        Some(LobbyId(Uuid::from_u128(12)))
    );
}

/// A lobby the player is paired into after a finished match is a fresh room:
/// the finished phase must not hide it behind the results screen (MAT-4,
/// UIX-6).
/// TEST: T-UIX-3
/// REQ: UIX-6, UIX-3, PRO-14
#[test]
fn t_uix_3_a_new_lobby_replaces_a_finished_match() {
    let mut state = chess_state(player(1));
    let _ = state.apply(&ServerMessage::MatchFinished {
        ranking: vec![RankEntry {
            player: player(1),
            rank: 1,
            total_points: 4096,
            standing: Standing::InMatch,
        }],
    });
    assert_eq!(state.phase(), Some(Phase::MatchFinished));

    let mut next = lobby_snapshot();
    next.lobby_id = LobbyId(Uuid::from_u128(11));
    let _ = state.apply(&ServerMessage::LobbyState { snapshot: next });

    assert_eq!(state.phase(), Some(Phase::Lobby));
    assert_eq!(
        state.lobby().map(|lobby| lobby.lobby_id),
        Some(LobbyId(Uuid::from_u128(11)))
    );
    assert!(state.ranking().is_empty());
    assert!(state.round().is_none());
}

/// The clock display counts down for its own seat only and never goes negative
/// (LAT-8, UIX-4).
#[test]
fn t_uix_2_clock_display_is_display_only() {
    assert_eq!(
        remaining_ms([180_000, 180_000], Some(0), false, 1_000),
        [179_000, 180_000]
    );
    assert_eq!(
        remaining_ms([1_000, 180_000], Some(0), false, 5_000),
        [0, 180_000]
    );
    // CLK-6: while the first move of the round is still owed the clock is not
    // running, so the display holds still.
    assert_eq!(
        remaining_ms([180_000, 180_000], Some(0), true, 5_000),
        [180_000, 180_000]
    );
    // An unknown turn charges nobody rather than guessing (LAT-8).
    assert_eq!(
        remaining_ms([1_000, 2_000], None, false, 5_000),
        [1_000, 2_000]
    );
    assert_eq!(format_ms(180_000), "3:00");
    assert_eq!(format_ms(59_001), "1:00");
    assert_eq!(format_ms(0), "0:00");
    assert_eq!(format_ms(3_600_000), "1:00:00");
    // The mirror keeps the last reported values and exposes them.
    let mut state = chess_state(player(2));
    let payload = chess_payload(12, 28);
    let _ = state.apply(&ServerMessage::GameEvent { payload });
    assert!(state.round().and_then(|round| round.clocks_ms).is_some());
}

/// UIX-4 needs Resign and the draw steps, and UIX-9 forbids the UI from keeping
/// their tags: they come from the round's game crate (CHS-4, GME-6).
#[test]
fn t_uix_2_control_actions_come_from_the_game_crate() {
    let state = chess_state(player(2));
    let controls: Vec<&str> = state.controls().into_iter().map(|(kind, _)| kind).collect();
    assert_eq!(
        controls,
        vec!["resign", "offer_draw", "accept_draw", "decline_draw"]
    );
    // CHS-4: one tag byte each, and resign is `[1]`.
    let resign = state
        .controls()
        .into_iter()
        .find(|(kind, _)| *kind == "resign")
        .map(|(_, bytes)| bytes)
        .expect("resign");
    assert_eq!(resign, vec![1]);

    // No round runs before `RoundStarting`, so there is nothing to offer.
    let before = ClientState::new(player(2));
    assert!(before.controls().is_empty());
}

/// Legal-move hints come from the game crate's own rules, not from a copy
/// (UIX-9).
#[test]
fn t_uix_2_hints_come_from_the_game_crate() {
    assert_eq!(GAME_IDS.len(), 5);
    let hints = RoundHints::new("chess").expect("chess replay");
    // From the standard start position White may play e3 and e4 from e2.
    assert_eq!(hints.targets(12), vec![20, 28]);
    assert!(!hints.actions(12).is_empty());
    assert!(RoundHints::new("no-such-game").is_none());
}

/// The `player_id` the login response carries is a UUID string (spec 1.1).
#[test]
fn t_uix_2_player_id_round_trips() {
    let text = "0f8fad5b-d9cb-469f-a165-70867728950e";
    let id = parse_player_id(text).expect("uuid");
    assert_eq!(superminigames_client::player_id_text(id), text);
    assert!(parse_player_id("alice").is_err());
}

/// The board paints what the game crate holds, and it is the client's replay
/// that reads the crate — the web tree keeps no second copy (UIX-9, T-UIX-3).
#[test]
fn t_uix_3_board_pieces_come_from_the_game_crate() {
    // Chess: 32 pieces at the start, the same counting the crate's own `Position`.
    let hints = RoundHints::new("chess").expect("chess replay");
    let start = hints.pieces();
    assert_eq!(start.len(), 32);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 0).count(), 16);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 1).count(), 16);
    // e2 is square 12 and holds a white pawn; a1 is 0 and holds a white rook.
    assert_eq!(
        start.iter().find(|(square, _, _)| *square == 12),
        Some(&(12, 0, "pawn"))
    );
    assert_eq!(
        start.iter().find(|(square, _, _)| *square == 0),
        Some(&(0, 0, "rook"))
    );
    // One move, and the same square now holds something else: the list follows the
    // replay the server led it through, not a snapshot taken once.
    let mut hints = hints;
    hints.observe(&chess_payload(12, 28).0, Some(0), false);
    assert_eq!(
        hints.pieces().iter().find(|(square, _, _)| *square == 28),
        Some(&(28, 0, "pawn"))
    );
    assert!(hints.pieces().iter().all(|(square, _, _)| *square != 12));

    // Checkers: twelve men each, all men, on the 32 dark squares (CHK-1).
    let mut checkers = RoundHints::new("checkers").expect("checkers replay");
    let start = checkers.pieces();
    assert_eq!(start.len(), 24);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 0).count(), 12);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 1).count(), 12);
    assert!(start.iter().all(|(_, _, kind)| *kind == "man"));
    assert!(start.iter().all(|(square, _, _)| *square < 32));

    // Xiangqi: sixteen pieces a side on the 90 intersections (XQ-3).
    let xiangqi = RoundHints::new("xiangqi").expect("xiangqi replay");
    let start = xiangqi.pieces();
    assert_eq!(start.len(), 32);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 0).count(), 16);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 1).count(), 16);
    assert!(start.iter().all(|(square, _, _)| *square < 90));
    // a9 is square 81 and holds RED's chariot in `START_FEN`.
    assert_eq!(
        start.iter().find(|(square, _, _)| *square == 81),
        Some(&(81, 0, "chariot"))
    );

    // Shogi: twenty pieces a side on the 81 squares, all unpromoted (SHG-1).
    let shogi = RoundHints::new("shogi").expect("shogi replay");
    let start = shogi.pieces();
    assert_eq!(start.len(), 40);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 0).count(), 20);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 1).count(), 20);
    assert!(start.iter().all(|(square, _, _)| *square < 81));
    assert!(
        start
            .iter()
            .all(|(_, _, kind)| !kind.starts_with("promoted"))
    );
    // Sente's king sits on square 76 (`5i` in SFEN terms).
    assert_eq!(
        start.iter().find(|(square, _, _)| *square == 76),
        Some(&(76, 0, "king"))
    );

    // Doushouqi: eight animals a side on the 63 squares (DSQ-5).
    let doushouqi = RoundHints::new("doushouqi").expect("doushouqi replay");
    let start = doushouqi.pieces();
    assert_eq!(start.len(), 16);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 0).count(), 8);
    assert_eq!(start.iter().filter(|(_, seat, _)| *seat == 1).count(), 8);
    assert!(start.iter().all(|(square, _, _)| *square < 63));
    // White's tiger starts on a1, square 0 (DSQ-1).
    assert_eq!(
        start.iter().find(|(square, _, _)| *square == 0),
        Some(&(0, 0, "tiger"))
    );
    let _ = &mut checkers;
}

/// T-UIX-2, T-UIX-3: a refusal is history, not state. Once the server describes
/// where the player stands again — a lobby, a round starting, a resync — the
/// "not seated in a lobby" banner from before it goes away (UIX-4, LAT-8).
#[test]
fn t_uix_4_error_clears_when_standing_returns() {
    let refused = ServerMessage::Error {
        code: ErrorCode::WrongState,
        message: "not seated in a lobby".to_string(),
    };

    let mut state = ClientState::new(player(1));
    let _ = state.apply(&refused);
    assert!(state.last_error().is_some());
    let _ = state.apply(&ServerMessage::LobbyState {
        snapshot: lobby_snapshot(),
    });
    assert!(state.last_error().is_none());

    let _ = state.apply(&refused);
    let _ = state.apply(&round_starting("chess"));
    assert!(state.last_error().is_none());

    let _ = state.apply(&refused);
    let _ = state.apply(&ServerMessage::Resync {
        phase: Phase::InRound,
        round_index: 0,
        is_participant: true,
    });
    assert!(state.last_error().is_none());
}

/// A draw offer broadcast names no seat (GME-10), so the mirror attributes it
/// from what this client sent: its own offer reads `Mine`, the opponent's reads
/// `Theirs`, a decline clears it, and a move lapses the offer against the mover
/// (GME-6, UIX-4).
#[test]
fn t_uix_4_draw_offer_knows_which_side_offered() {
    let offer = encode_action(Action::OfferDraw);
    let decline = encode_action(Action::DeclineDraw);
    let broadcast = |action: &[u8]| ServerMessage::GameEvent {
        payload: encode_event(action, Clocks::new(360_000), None),
    };

    // Seat 1 offered, and the client says so before the echo arrives.
    let mut mine = chess_state(player(2));
    mine.note_sent_action(&offer);
    let _ = mine.apply(&broadcast(&offer));
    assert_eq!(mine.draw_offer(), Some(DrawOffer::Mine));
    assert_eq!(
        mine.round()
            .and_then(RoundView::hints)
            .map(RoundHints::draw_offers),
        Some([false, true])
    );

    // The opponent's offer is the other case: nothing left this client.
    let mut theirs = chess_state(player(2));
    let _ = theirs.apply(&broadcast(&offer));
    assert_eq!(theirs.draw_offer(), Some(DrawOffer::Theirs));
    assert_eq!(
        theirs
            .round()
            .and_then(RoundView::hints)
            .map(RoundHints::draw_offers),
        Some([true, false])
    );

    // Declining clears the offer and the replay stays usable.
    let _ = theirs.apply(&broadcast(&decline));
    assert_eq!(theirs.draw_offer(), None);
    assert_eq!(theirs.round().and_then(RoundView::side_to_move), Some(0));

    // Moving lapses the opponent's standing offer, and only that one (GME-6).
    let mut lapsing = chess_state(player(2));
    lapsing.note_sent_action(&offer);
    let _ = lapsing.apply(&broadcast(&offer));
    let _ = lapsing.apply(&ServerMessage::GameEvent {
        payload: chess_payload(12, 28),
    });
    assert_eq!(lapsing.draw_offer(), None);
}

/// The answer to a draw offer and the way a round ended are ordinary applied
/// actions (GME-6, GME-10), so the mirror names the last one for the screens
/// that tell a player what happened instead of moving on silently (UIX-4).
#[test]
fn t_uix_4_draw_answer_and_round_end_are_named() {
    use superminigames_games_chess::rules::Termination;

    let offer = encode_action(Action::OfferDraw);
    let decline = encode_action(Action::DeclineDraw);
    let accept = encode_action(Action::AcceptDraw);
    let resign = encode_action(Action::Resign);
    let broadcast = |action: &[u8], termination: Option<Termination>| ServerMessage::GameEvent {
        payload: encode_event(action, Clocks::new(360_000), termination),
    };

    // Decline: the standing offer's answer travels back to both seats.
    let mut declined = chess_state(player(2));
    let _ = declined.apply(&broadcast(&offer, None));
    assert_eq!(
        declined.round().and_then(|round| round.last_control),
        Some("offer_draw")
    );
    let _ = declined.apply(&broadcast(&decline, None));
    assert_eq!(
        declined.round().and_then(|round| round.last_control),
        Some("decline_draw")
    );
    assert_eq!(declined.draw_offer(), None);

    // Accept: the round ends drawn, and the mirror names the action that did it.
    let mut agreed = chess_state(player(2));
    let _ = agreed.apply(&broadcast(&offer, None));
    let _ = agreed.apply(&broadcast(&accept, Some(Termination::Agreement)));
    assert_eq!(
        agreed.round().and_then(|round| round.last_control),
        Some("accept_draw")
    );

    // Resign: a resignation is named too, never inferred from a phase change.
    let mut resigned = chess_state(player(2));
    let _ = resigned.apply(&broadcast(
        &resign,
        Some(Termination::Resignation { winner: 0 }),
    ));
    assert_eq!(
        resigned.round().and_then(|round| round.last_control),
        Some("resign")
    );
}

// UIX-4, LOB-17: the server answers `LeaveLobby` with nothing at all, so the
// shell clears the room itself; a snapshot that still lists the player a frame
// later must not route them back into the room they walked out of.
// TEST: T-UIX-4
// REQ: UIX-4, LOB-17
#[test]
fn t_uix_4_left_lobby_stays_left() {
    let me = player(1);
    let mut state = chess_state(me);
    let _ = state.apply(&ServerMessage::LobbyState {
        snapshot: lobby_snapshot(),
    });
    assert!(state.lobby().is_some());
    state.left_lobby();
    assert!(state.lobby().is_none());
    // The late snapshot of the same lobby describes a room already left.
    let _ = state.apply(&ServerMessage::LobbyState {
        snapshot: lobby_snapshot(),
    });
    assert!(state.lobby().is_none());
    // A different lobby is a fresh room, so it is taken as usual.
    let mut other = lobby_snapshot();
    other.lobby_id = LobbyId(Uuid::from_u128(10));
    let _ = state.apply(&ServerMessage::LobbyState { snapshot: other });
    assert_eq!(
        state.lobby().map(|lobby| lobby.lobby_id),
        Some(LobbyId(Uuid::from_u128(10)))
    );
}
