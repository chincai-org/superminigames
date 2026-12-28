#![forbid(unsafe_code)]
#![no_main]

use libfuzzer_sys::fuzz_target;
use superminigames_core::outcome::DisqualificationReason;
use superminigames_engine::report::{RoundStatus, SkipReason};
use superminigames_server::storage::load::{
    MatchRow, PlayerRow, RoundResultRow, RoundRow, StoredMatch, match_report, parse_reason,
    parse_status, reason_text, skip_reason_text, status_text,
};
use uuid::Uuid;

// VER-21 `storage_load`: arbitrary bytes are read as a stored match and must
// never panic while being turned back into a `MatchReport`, and a report this
// build accepts must agree with the rows it came from (STO-2, STO-8).
//
// The target stops at the pure mapping: `PgStore::load_match` executes SQL and
// hands its decoded rows to `storage::load`, so the SQL is not driven here and
// no database is needed. No clock and no randomness are touched, which keeps a
// reproducer deterministic (VER-23).

/// A byte cursor: every field is read from the fuzzer's input, and running out
/// of input yields a default instead of a panic.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn byte(&mut self) -> u8 {
        let byte = self.data.get(self.at).copied().unwrap_or(0);
        self.at = self.at.saturating_add(1);
        byte
    }

    fn take(&mut self, len: usize) -> &'a [u8] {
        let start = self.at.min(self.data.len());
        let end = start.saturating_add(len).min(self.data.len());
        self.at = end;
        &self.data[start..end]
    }

    fn i16(&mut self) -> i16 {
        i16::from_le_bytes([self.byte(), self.byte()])
    }

    fn i32(&mut self) -> i32 {
        i32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }

    /// Sixteen bytes; past the end of the input the cursor yields zeros, so a
    /// truncated case still produces an id instead of failing in the harness.
    fn uuid(&mut self) -> Uuid {
        let mut bytes = [0u8; 16];
        for byte in &mut bytes {
            *byte = self.byte();
        }
        Uuid::from_bytes(bytes)
    }

    /// A short text, as valid UTF-8; the length is capped so a fuzz case stays
    /// cheap and a table of spellings is still reached.
    fn text(&mut self) -> String {
        let len = usize::from(self.byte() % 16);
        String::from_utf8_lossy(self.take(len)).into_owned()
    }

    /// One value from a small set, so spellings the `CHECK` allows are hit more
    /// often than a random string would hit them.
    fn pick(&mut self, choices: &[&'static str]) -> String {
        let index = usize::from(self.byte()) % (choices.len() + 1);
        match choices.get(index) {
            Some(choice) => (*choice).to_owned(),
            // Past the table: a spelling no column allows, so the load refuses.
            None => self.text(),
        }
    }
}

fn status_pick(bits: &mut Bits<'_>) -> String {
    bits.pick(&["scored", "forfeit", "skipped"])
}

fuzz_target!(|data: &[u8]| {
    let mut bits = Bits::new(data);

    // The text pairs are the save/load seam: what `store_match` writes must be
    // exactly what `load_match` reads back, and the `CHECK` in
    // `migrations/0003_matches.sql` allows nothing else (STO-2).
    let status_choices = [
        RoundStatus::Scored,
        RoundStatus::Forfeit,
        RoundStatus::Skipped(SkipReason::NotEnoughPlayers),
        RoundStatus::Skipped(SkipReason::EmptyPool),
        RoundStatus::Skipped(SkipReason::StartFailed),
        RoundStatus::Skipped(SkipReason::NoResults),
        RoundStatus::Skipped(SkipReason::InvalidReport),
        RoundStatus::Skipped(SkipReason::GameAborted),
    ];
    for status in status_choices {
        let reason = match status {
            RoundStatus::Skipped(reason) => Some(skip_reason_text(reason)),
            RoundStatus::Scored | RoundStatus::Forfeit => None,
        };
        assert_eq!(
            parse_status(status_text(status), reason),
            Ok(status),
            "STO-8: the spelling store_match writes is the one load_match reads"
        );
    }

    for reason in [
        DisqualificationReason::TimerExpired,
        DisqualificationReason::LeftRound,
    ] {
        assert_eq!(
            parse_reason(reason_text(reason)),
            Ok(reason),
            "STO-8: a disqualification round-trips through its column"
        );
    }

    // A row table a stored match could plausibly have: one row per seat, one
    // result per seat per round, every count inside a small range.
    let seat_count = usize::from(bits.byte() % 5);
    let mut players = Vec::with_capacity(seat_count);
    for seat in 0..seat_count {
        let player_id = match bits.byte() % 8 {
            // SEC-14: an anonymized seat has no player id, and the history read
            // must refuse the match rather than invent one.
            0 => None,
            _ => Some(bits.uuid()),
        };
        players.push(PlayerRow {
            seat: seat as i16,
            player_id,
            final_rank: bits.i16(),
            total_points: bits.i32(),
            removed: bits.byte().is_multiple_of(2),
        });
    }

    let round_count = usize::from(bits.byte() % 4);
    let mut rounds = Vec::with_capacity(round_count);
    for round_index in 0..round_count {
        let mut results = Vec::with_capacity(seat_count);
        for seat in 0..seat_count {
            results.push(RoundResultRow {
                seat: seat as i16,
                participated: bits.byte().is_multiple_of(2),
                place: match bits.byte() % 4 {
                    0 => None,
                    _ => Some(bits.i16()),
                },
                points: bits.i16(),
                disqualification: match bits.byte() % 8 {
                    0 => Some(bits.pick(&["timer_expired", "left_round"])),
                    _ => None,
                },
                forfeited: bits.byte().is_multiple_of(4),
                removed_this_round: bits.byte().is_multiple_of(8),
            });
        }
        rounds.push(RoundRow {
            round_index: round_index as i16,
            game_id: match bits.byte() % 2 {
                0 => None,
                _ => Some(bits.text()),
            },
            status: status_pick(&mut bits),
            skip_reason: match bits.byte() % 3 {
                0 => None,
                _ => Some(bits.pick(&[
                    "not_enough_players",
                    "empty_pool",
                    "start_failed",
                    "no_results",
                    "invalid_report",
                    "game_aborted",
                ])),
            },
            attempts: bits.i16(),
            results,
        });
    }

    let stored = StoredMatch {
        row: MatchRow {
            id: match bits.byte() % 8 {
                0 => None,
                _ => Some(bits.uuid()),
            },
            lobby_id: match bits.byte() % 8 {
                0 => None,
                _ => Some(bits.uuid()),
            },
            seed: i64::from_le_bytes([
                bits.byte(),
                bits.byte(),
                bits.byte(),
                bits.byte(),
                bits.byte(),
                bits.byte(),
                bits.byte(),
                bits.byte(),
            ]),
            rounds: bits.i16(),
            round_time_limit_secs: bits.i32(),
            max_absent_round_starts: bits.i16(),
            filter_mode: bits.pick(&["allow", "ban"]),
            filter_game_ids: Vec::new(),
            ended_early: bits.byte().is_multiple_of(2),
        },
        players,
        rounds,
    };

    // STO-8: any row table either rebuilds a report or is refused; it never
    // panics, and it never invents data (a seat or a rank that was not stored).
    let Ok(report) = match_report(stored.clone()) else {
        return;
    };

    assert_eq!(
        report.rounds.len(),
        stored.rounds.len(),
        "STO-2: every stored round is in the report"
    );
    assert_eq!(
        report.config.seed as i64, stored.row.seed,
        "PLAN 2.3: the seed the column holds is the seed the report carries"
    );
    assert_eq!(
        report.ended_early, stored.row.ended_early,
        "the ended_early flag survives the mapping"
    );

    // Every player a round names must be one of the seated players, because a
    // report has no other way to name one (STO-2).
    let seated: Vec<_> = report
        .final_ranking
        .iter()
        .map(|entry| entry.player)
        .collect();
    for round in &report.rounds {
        for player in round.participants.iter().chain(round.forfeited.iter()) {
            assert!(
                seated.contains(player),
                "a round names only seats the match holds"
            );
        }
        for (player, _place, _points) in &round.placements {
            assert!(
                seated.contains(player),
                "a placement names only seats the match holds"
            );
        }

        // A report this build rebuilt writes back the spelling it read, so a
        // load followed by a store is the identity on the status columns.
        let reason = match round.status {
            RoundStatus::Skipped(reason) => Some(skip_reason_text(reason)),
            RoundStatus::Scored | RoundStatus::Forfeit => None,
        };
        assert_eq!(
            parse_status(status_text(round.status), reason),
            Ok(round.status),
            "STO-8: a loaded round status is stable"
        );
    }
});
