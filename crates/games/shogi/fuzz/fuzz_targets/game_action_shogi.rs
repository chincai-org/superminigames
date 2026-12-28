#![forbid(unsafe_code)]
#![no_main]

//! VER-21 boundary: arbitrary action payloads must never panic and reports must
//! satisfy the engine's RND-9 result constraints (GAM-7, GAM-13).

use libfuzzer_sys::fuzz_target;
use superminigames_core::game::{GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::PlayerOutcome;
use superminigames_games_shogi::{create, state::SENTE};

// REQ: VER-21, GAM-6, GAM-7, GAM-13, T-GAM-3
fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal")
}

fn report_is_valid(
    outcomes: &[(PlayerId, PlayerOutcome)],
    participants: &[PlayerId],
    finished: bool,
) {
    for (index, (id, outcome)) in outcomes.iter().enumerate() {
        assert!(
            participants.contains(id),
            "RND-9: every outcome names a participant"
        );
        assert!(
            !outcomes[..index].iter().any(|(seen, _)| seen == id),
            "RND-9: no duplicates"
        );
        match outcome {
            PlayerOutcome::Placed(place) => {
                assert!(*place >= 1 && usize::from(*place) <= participants.len())
            }
            PlayerOutcome::Scored(_) => panic!("Shogi uses placement outcomes"),
            PlayerOutcome::NoResult(_) => {}
        }
    }
    if finished {
        assert!(
            participants
                .iter()
                .all(|id| outcomes.iter().any(|(reported, _)| reported == id))
        );
    }
}

fuzz_target!(|data: &[u8]| {
    let participants = [player(1), player(2)];
    let mut game = create();
    if game.initialize(0x5eed, &participants, 600_000).is_err() {
        return;
    }
    let mut at_ms = 0u64;
    for (index, byte) in data.iter().enumerate() {
        let seat = usize::from(index % 2 == 1);
        at_ms = at_ms.saturating_add(u64::from(*byte & 0x1f) * 7);
        let payload = match byte & 0xc0 {
            // Drops and board moves are the deepest decode paths, so bias them.
            0x40 => vec![0, 0xff, byte % 81, 0, (byte % 7) + 1],
            0x80 => vec![
                0,
                byte & 0x7f,
                byte.rotate_left(2) & 0x7f,
                (byte >> 3) & 1,
                0,
            ],
            0xc0 => vec![byte & 7],
            _ => vec![*byte],
        };
        let events = game
            .tick(
                at_ms,
                GameInput::Player {
                    player: participants[seat],
                    action: GameAction(payload),
                    lag_credit_ms: u32::from(*byte),
                },
            )
            .expect("tick reports malformed actions as events");
        for event in events {
            if let GameEvent::InputRejected {
                player: rejected,
                reason,
            } = event
            {
                assert!(participants.contains(&rejected));
                assert!(!reason.is_empty());
            }
        }
        report_is_valid(&game.result().outcomes, &participants, game.is_finished());
        if byte & 0x20 != 0
            && let Some(wakeup) = game.next_wakeup_ms()
        {
            at_ms = at_ms.max(wakeup);
            game.tick(at_ms, GameInput::TimeAdvanced)
                .expect("time tick succeeds");
            assert!(game.is_finished());
        }
        if game.is_finished() {
            let before = game.result().outcomes;
            let events = game
                .tick(
                    at_ms,
                    GameInput::Player {
                        player: participants[SENTE as usize],
                        action: GameAction(vec![1]),
                        lag_credit_ms: 0,
                    },
                )
                .expect("finished game ignores future actions");
            assert!(events.is_empty());
            assert_eq!(game.result().outcomes, before);
            break;
        }
    }
});
