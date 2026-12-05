#![forbid(unsafe_code)]
#![no_main]

//! VER-21 boundary: arbitrary two-byte sequences select engine commands.
//! Input bytes alone select commands, command arguments and paused-time advances.
//! The target checks that lobby seats are known and within `MAX_PLAYERS` (LOB-2),
//! phase events follow `next_phase` (ARC-5), rounds have at most `MAX_PLAYERS`
//! participants, points stay within scale 12, and skipped placements are empty
//! (RND-9, CI-3, SCR-2), and match rounds and totals stay within their configured
//! bounds (VER-21). Typed command rejections must not panic (FLR-8). Presence
//! events are drained but not asserted here; the row's presence rules are covered
//! by `T-PRS-*` in `crates/engine/tests/`.

use libfuzzer_sys::fuzz_target;
use std::time::Duration;
use superminigames_core::config::{GameFilterMode, MAX_PLAYERS, MatchConfig, SettingsUpdate};
use superminigames_core::game::{Game, GameAction};
use superminigames_core::ids::{LobbyId, MatchId, Player, PlayerId, Visibility};
use superminigames_core::test_support::fake::{FakeGame, FakeGameConfig};
use superminigames_engine::registry::GameRegistry;
use superminigames_engine::report::RoundStatus;
use superminigames_engine::{Command, EngineEvent, EngineInit, EngineOptions, Phase, spawn_engine};
use superminigames_logic::phase::{PhaseTrigger, next_phase};

// REQ: VER-21, LOB-2, ARC-5, RND-9, SCR-2, CI-3, FLR-8

const TRIGGERS: [PhaseTrigger; 13] = [
    PhaseTrigger::StartMatch,
    PhaseTrigger::Cancel,
    PhaseTrigger::HostLeft,
    PhaseTrigger::PresenceCheckFailed,
    PhaseTrigger::SlotSkipped,
    PhaseTrigger::AttemptSucceeded,
    PhaseTrigger::RoundEnded,
    PhaseTrigger::RoundAborted,
    PhaseTrigger::MoreSlotsRemain,
    PhaseTrigger::LastSlotProcessed,
    PhaseTrigger::MatchForfeited,
    PhaseTrigger::IdleTimeout,
    PhaseTrigger::Overload,
];

fn player_id(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal (TYP-3, CI-2)")
}

fn lobby_id(n: u64) -> LobbyId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal (TYP-3, CI-2)")
}

fn match_id(n: u64) -> MatchId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal (TYP-3, CI-2)")
}

fn fake() -> Box<dyn Game> {
    Box::new(FakeGame::new(FakeGameConfig {
        ticks_to_finish: Some(1),
        ..FakeGameConfig::default()
    }))
}

fuzz_target!(|data: &[u8]| {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("the current-thread Tokio runtime builds (ARC-4)");

    runtime.block_on(async {
        let mut registry = GameRegistry::new();
        registry
            .register(fake)
            .expect("registering one fake game cannot duplicate an id (LOB-12)");

        let host_id = player_id(1);
        let guest_id = player_id(2);
        let Ok(mut handle) = spawn_engine(EngineInit {
            lobby_id: lobby_id(3),
            match_id: match_id(4),
            host: Player {
                id: host_id,
                name: "host".to_string(),
            },
            config: MatchConfig {
                rounds: 2,
                round_time_limit_secs: 1,
                seed: 0,
                max_absent_round_starts: 1,
                filter: GameFilterMode::BanList(Vec::new()),
            },
            visibility: Visibility::Public,
            registry,
            options: EngineOptions {
                record_replays: false,
                inbox_capacity: 256,
            },
        }) else {
            return;
        };
        let mut events = handle.subscribe();
        let players = [host_id, guest_id, player_id(3), player_id(4)];
        let mut prev = Phase::Lobby;

        let drain = |events: &mut tokio::sync::mpsc::Receiver<EngineEvent>, prev: &mut Phase| {
            while let Ok(event) = events.try_recv() {
                match event {
                    EngineEvent::LobbyChanged(snapshot) => {
                        assert!(
                            snapshot.seats.len() <= MAX_PLAYERS,
                            "LOB-2, SRV-11: lobby seat count stays within capacity"
                        );
                        for (seat, _) in snapshot.seats {
                            assert!(
                                players.contains(&seat.id),
                                "LOB-2: lobby seats contain only known players"
                            );
                        }
                    }
                    EngineEvent::PhaseChanged(to) => {
                        assert!(
                            TRIGGERS
                                .iter()
                                .any(|trigger| next_phase(*prev, *trigger) == Some(to)),
                            "ARC-5: emitted phase transition is allowed by section 12.1"
                        );
                        *prev = to;
                    }
                    EngineEvent::RoundFinished(record) => {
                        assert!(
                            record.participants.len() <= MAX_PLAYERS,
                            "RND-9: round participant count stays within player capacity"
                        );
                        for &(_, _, points) in &record.placements {
                            assert!(points <= 12, "CI-3, RND-9: round points use scale 12");
                        }
                        if matches!(record.status, RoundStatus::Skipped(_)) {
                            assert!(
                                record.placements.is_empty(),
                                "SCR-2: skipped rounds have no placements"
                            );
                        }
                    }
                    EngineEvent::MatchFinished(report) => {
                        assert!(
                            report.rounds.len() as u32 <= report.config.rounds,
                            "VER-21: a match reports no more rounds than configured"
                        );
                        for entry in report.final_ranking {
                            assert!(
                                entry.total_points <= 12u32.saturating_mul(report.config.rounds),
                                "VER-21, CI-3: match totals stay within scale 12 per round"
                            );
                        }
                    }
                    _ => {}
                }
            }
        };

        for chunk in data.chunks_exact(2) {
            let kind = (chunk[0] >> 1) % 8;
            let argument = chunk[1];
            let player = players[usize::from(chunk[0] & 1)];

            if argument & 0x80 != 0 {
                tokio::time::advance(Duration::from_secs(600)).await;
            }

            let command = match kind {
                0 => Command::Join {
                    player: Player {
                        id: player,
                        name: format!("player-{}", chunk[0] & 3),
                    },
                    code: None,
                },
                1 => Command::Leave { player },
                2 => Command::SetReady {
                    player,
                    ready: argument & 2 != 0,
                },
                3 => Command::UpdateSettings {
                    player,
                    update: SettingsUpdate {
                        rounds: Some(u32::from(argument % 100) + 1),
                        round_time_limit_secs: Some(u64::from(argument) + 1),
                        max_absent_round_starts: Some(u32::from(argument % 10) + 1),
                        ..SettingsUpdate::default()
                    },
                },
                4 => Command::Connection {
                    player,
                    connected: argument & 2 != 0,
                },
                5 => Command::Input {
                    player,
                    action: if argument % 4 == 0 {
                        GameAction(vec![argument.max(4)])
                    } else {
                        FakeGame::action(argument % 3 + 1)
                    },
                    lag_credit_ms: u32::from(argument),
                    received_at: tokio::time::Instant::now(),
                },
                6 => Command::Cancel { player },
                _ => Command::StartMatch {
                    player,
                    seed: u64::from(argument),
                },
            };
            let _ = handle.send(command).await;

            drain(&mut events, &mut prev);
        }

        drain(&mut events, &mut prev);
    });
});
