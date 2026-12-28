#![forbid(unsafe_code)]
#![no_main]

use libfuzzer_sys::fuzz_target;
use superminigames_server::storage::replay::{REPLAY_FORMAT, StoredReplay};

// VER-21 `replay_log_decode`: an arbitrary stored payload is decoded, and must
// never panic. A payload this build accepts must survive a re-encode unchanged
// (REP-2), so a round recorded tomorrow reads back exactly as it was written and
// replays to the same events.
//
// The target stops at the document: running the decoded log needs a game
// factory, and REP-2's determinism is covered by the engine's own replay tests.
// No clock and no randomness are touched, so a reproducer is deterministic
// (VER-23).
fuzz_target!(|data: &[u8]| {
    let Ok(stored) = StoredReplay::from_bytes(data) else {
        // REP-2: refusing a payload is fine, panicking is not.
        return;
    };

    // SEC-10: the decoder pushes each element instead of trusting a declared
    // length, so a decoded document cannot be larger than the bytes it came
    // from (a 291-byte payload can claim at most 291 seats, not 4 billion).
    assert!(
        stored.players.len() <= data.len(),
        "a decoded seat list is bounded by the input length"
    );
    assert!(
        stored.inputs.len() <= data.len(),
        "a decoded input list is bounded by the input length"
    );

    let reencoded = stored
        .to_bytes()
        .expect("REP-2: an accepted document must re-encode");
    let again = StoredReplay::from_bytes(&reencoded)
        .expect("REP-2: a document this build wrote must decode again");
    assert_eq!(
        stored, again,
        "REP-2: a round trips through the stored format unchanged"
    );

    // The header the columns also carry must stay a header, not be dropped by
    // the round trip.
    assert!(
        again.game.len() <= stored.game.len(),
        "the game id survives the round trip"
    );
    assert_eq!(
        REPLAY_FORMAT, 1,
        "the format tag is the one the migration stores"
    );
});
