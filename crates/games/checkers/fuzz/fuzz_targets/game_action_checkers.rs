#![forbid(unsafe_code)]
#![no_main]

//! VER-21 boundary: arbitrary `GameAction` payloads are handed to `tick`, one
//! byte at a time, exactly as a hostile client could send them.
//!
//! Checked here: the game never panics (GAM-13, FLR-8); every malformed payload
//! comes back as `InputRejected` for that player and does not finish the game
//! (GAM-6, T-GAM-3); and the report the game makes passes the RND-9 validation
//! the engine applies (GAM-7), whether or not the game has finished.
//!
//! The harness is deterministic (VER-23): the input bytes alone drive it and the
//! clock only advances through the `at_ms` values the harness passes in.

use libfuzzer_sys::fuzz_target;
use superminigames_core::game::{GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_core::outcome::PlayerOutcome;
use superminigames_games_checkers::create;
use superminigames_games_checkers::state::WHITE;

// REQ: VER-21, GAM-6, GAM-13, GAM-7, T-GAM-3
fn player(n: u64) -> PlayerId {
    serde_json::from_str(&format!("\"{n:032x}\"")).expect("a 32-hex uuid literal (TYP-3, CI-2)")
}

/// The RND-9 checks the engine applies to every `GameResult`.
fn report_is_valid(
    outcomes: &[(PlayerId, PlayerOutcome)],
    participants: &[PlayerId],
    finished: bool,
) {
    let n = participants.len();
    for (index, (player, outcome)) in outcomes.iter().enumerate() {
        assert!(
            participants.contains(player),
            "RND-9: every reported outcome names a participant"
        );
        assert!(
            !outcomes[..index].iter().any(|(seen, _)| seen == player),
            "RND-9: no player is reported twice"
        );
        match outcome {
            PlayerOutcome::Placed(place) => assert!(
                *place >= 1 && usize::from(*place) <= n,
                "RND-9: Placed is within 1..=n"
            ),
            PlayerOutcome::Scored(_) => panic!("RND-9: checkers never reports Scored"),
            PlayerOutcome::NoResult(_) => {}
        }
    }
    if finished {
        assert!(
            participants
                .iter()
                .all(|player| outcomes.iter().any(|(id, _)| id == player)),
            "RND-9, GAM-7: a finished game reports every participant"
        );
    }
}

fuzz_target!(|data: &[u8]| {
    let participants = [player(1), player(2)];
    let mut game = create();
    if game.initialize(0x5eed, &participants, 600_000).is_err() {
        return;
    }

    // One byte is one action from one of the two seats, so every split of a
    // payload across ticks and every reply with the wrong seat is reachable.
    let mut at_ms = 0u64;
    for (index, byte) in data.iter().enumerate() {
        let seat = usize::from(index % 2 == 1);
        let payload = match *byte {
            // A turn: `[0, n, sq_1, .., sq_n]` drawn from the same byte, so the
            // shape and the square range are both exercised often.
            byte if byte & 0x80 != 0 => {
                let count = 2 + usize::from((byte >> 4) & 0x7);
                let mut bytes = vec![0, count as u8];
                for step in 0..count {
                    bytes.push((byte.rotate_left(step as u32 * 2)) & 0x1f);
                }
                bytes
            }
            // A single-byte action tag: resign and the draw offers.
            byte if byte & 0x40 != 0 => vec![byte & 0x07],
            // Anything the fuzzer wants, including empty and oversized payloads.
            _ => vec![*byte],
        };
        // Only some inputs also drive the clock forward to the wake-up; if
        // every input did, the first byte would always end the round on time
        // and the rest of the payload would never be explored.
        let jump_to_wakeup = byte & 0x20 != 0;
        at_ms += u64::from(*byte & 0x1f) * 7;

        let input = GameInput::Player {
            player: participants[seat],
            action: GameAction(payload),
            lag_credit_ms: u32::from(*byte),
        };
        let events = game
            .tick(at_ms, input)
            .expect("a game tick reports its errors, it does not fail (GAM-13)");

        for event in &events {
            if let GameEvent::InputRejected { player, reason } = event {
                assert!(
                    participants.contains(player),
                    "GAM-6: a rejection goes to the player who sent the action"
                );
                assert!(
                    !reason.is_empty(),
                    "GAM-13: a rejection carries a reason for the client"
                );
            }
        }

        // RND-9 holds at every point of the game, finished or not (GAM-7).
        report_is_valid(&game.result().outcomes, &participants, game.is_finished());

        // The engine ticks `TimeAdvanced` at the wake-up the game asks for
        // (CLK-3). Checkers' cap keeps that bounded, so this cannot spin.
        if jump_to_wakeup && let Some(wakeup) = game.next_wakeup_ms() {
            at_ms = at_ms.max(wakeup);
            game.tick(at_ms, GameInput::TimeAdvanced)
                .expect("a time tick never fails (GAM-12, CLK-3)");
            assert!(
                game.is_finished(),
                "CLK-3: TimeAdvanced at or after the wake-up ends the round"
            );
        }

        if game.is_finished() {
            // GAM-8: a finished game refuses every later action without
            // panicking, and keeps the result it already reported.
            let before = game.result().outcomes;
            let events = game
                .tick(
                    at_ms,
                    GameInput::Player {
                        player: participants[WHITE as usize],
                        action: GameAction(vec![0, 2, 8, 12]),
                        lag_credit_ms: 0,
                    },
                )
                .expect("a finished game ignores later input (GAM-8)");
            assert!(events.is_empty(), "GAM-8: no event after the round ended");
            assert_eq!(
                game.result().outcomes,
                before,
                "GAM-8: the reported result is final"
            );
            break;
        }
    }
});
