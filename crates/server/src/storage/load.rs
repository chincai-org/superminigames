//! The pure half of match persistence: stored rows in, `MatchReport` out
//! (STO-1, STO-2, STO-8).
//!
//! [`super::pg`] executes SQL and hands the decoded rows here; nothing in this
//! module carries a `sqlx` type, reads the clock, or touches the network. That
//! keeps the mapping reviewable in one file and lets the fuzz target in VER-21
//! (`storage_load`) drive it with arbitrary bytes instead of a live database.
//!
//! The text spellings below are the other half of the same seam: every one of
//! them is pinned by a `CHECK` in `migrations/0003_matches.sql`, so a value this
//! module writes is exactly a value it can read back.

use superminigames_core::config::{GameFilterMode, MatchConfig};
use superminigames_core::ids::{GameId, LobbyId, MatchId, PlayerId};
use superminigames_core::outcome::DisqualificationReason;
use superminigames_engine::report::{
    MatchReport, RankEntry, RoundRecord, RoundStatus, SkipReason, Standing,
};
use uuid::Uuid;

/// A stored row this build cannot turn back into a [`MatchReport`] (STO-8).
///
/// STO-8 makes a stored match round-trip, so an unreadable row is a real error
/// and never a panic: the columns are `NOT NULL` with `CHECK` constraints, and
/// anything else means the row was written by a different build.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct LoadError(String);

impl LoadError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// One row of `matches`, as the columns decode it (PLAN 2.3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchRow {
    /// `matches.id`.
    pub id: Option<Uuid>,
    /// `matches.lobby_id`.
    pub lobby_id: Option<Uuid>,
    /// `matches.seed`: the original `u64` bits.
    pub seed: i64,
    /// `matches.rounds`.
    pub rounds: i16,
    /// `matches.round_time_limit_secs`.
    pub round_time_limit_secs: i32,
    /// `matches.max_absent_round_starts`.
    pub max_absent_round_starts: i16,
    /// `matches.filter_mode`, `allow` or `ban`.
    pub filter_mode: String,
    /// `matches.filter_game_ids`.
    pub filter_game_ids: Vec<String>,
    /// `matches.ended_early`.
    pub ended_early: bool,
}

/// One row of `match_players`: a seat, and where it finished.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerRow {
    /// `match_players.seat`.
    pub seat: i16,
    /// `None` once the account was deleted and the seat anonymized (SEC-14).
    pub player_id: Option<Uuid>,
    /// `match_players.final_rank`.
    pub final_rank: i16,
    /// `match_players.total_points`, scale 12 (SCR-10).
    pub total_points: i32,
    /// `match_players.removed`.
    pub removed: bool,
}

/// One row of `round_results`: what one seat did in one round (STO-2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoundResultRow {
    /// `round_results.seat`.
    pub seat: i16,
    /// `round_results.participated`.
    pub participated: bool,
    /// `round_results.place`.
    pub place: Option<i16>,
    /// `round_results.points`, scale 12.
    pub points: i16,
    /// `round_results.disqualification`.
    pub disqualification: Option<String>,
    /// `round_results.forfeited`.
    pub forfeited: bool,
    /// `round_results.removed_this_round`.
    pub removed_this_round: bool,
}

/// One row of `rounds`, with its `round_results` already attached.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoundRow {
    /// `rounds.round_index`.
    pub round_index: i16,
    /// `rounds.game_id`; `None` for a round that was skipped before selection.
    pub game_id: Option<String>,
    /// `rounds.status`.
    pub status: String,
    /// `rounds.skip_reason`.
    pub skip_reason: Option<String>,
    /// `rounds.attempts`.
    pub attempts: i16,
    /// The round's `round_results`, ordered by seat.
    pub results: Vec<RoundResultRow>,
}

/// Everything one stored match consists of, as the loader reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoredMatch {
    /// The `matches` row.
    pub row: MatchRow,
    /// The `match_players` rows.
    pub players: Vec<PlayerRow>,
    /// The `rounds` rows, each with its `round_results`.
    pub rounds: Vec<RoundRow>,
}

/// Rebuild the [`MatchReport`] one stored match describes (STO-2, STO-8).
///
/// # Errors
/// [`LoadError`] when a row this build cannot read is found: a seat outside the
/// stored players, an unknown text spelling, a value that does not fit the
/// domain type, or a match whose seats were all anonymized (SEC-14).
pub fn match_report(stored: StoredMatch) -> Result<MatchReport, LoadError> {
    let StoredMatch {
        row,
        players,
        rounds,
    } = stored;
    let match_id = MatchId(
        row.id
            .ok_or_else(|| LoadError::new("a stored match has no id"))?,
    );
    let lobby_id = LobbyId(
        row.lobby_id
            .ok_or_else(|| LoadError::new("a stored match has no lobby id"))?,
    );

    let mut seats = Vec::with_capacity(players.len());
    let mut final_ranking = Vec::with_capacity(players.len());
    for player in &players {
        // SEC-14: the seat stays, the name does not. A history read of an
        // anonymized match has no `MatchReport` to rebuild, which is why this
        // is an error rather than a placeholder player.
        let player_id = player
            .player_id
            .ok_or_else(|| LoadError::new("the match was anonymized, so it has no player ids"))?;
        let player_id = PlayerId(player_id);
        seats.push(player_id);
        final_ranking.push(RankEntry {
            player: player_id,
            rank: u32::try_from(player.final_rank)
                .map_err(|_| LoadError::new(format!("rank {} is negative", player.final_rank)))?,
            total_points: u32::try_from(player.total_points).map_err(|_| {
                LoadError::new(format!("points {} are negative", player.total_points))
            })?,
            standing: if player.removed {
                Standing::Removed
            } else {
                Standing::InMatch
            },
        });
    }

    let game_ids: Vec<GameId> = row
        .filter_game_ids
        .iter()
        .map(|game| GameId(game.clone()))
        .collect();
    let filter = match row.filter_mode.as_str() {
        "allow" => GameFilterMode::AllowList(game_ids),
        "ban" => GameFilterMode::BanList(game_ids),
        other => return Err(LoadError::new(format!("unknown filter mode {other}"))),
    };
    let config = MatchConfig {
        rounds: count(row.rounds, "rounds")?,
        round_time_limit_secs: u64::try_from(row.round_time_limit_secs)
            .map_err(|_| LoadError::new("the round time limit is negative"))?,
        // PLAN 2.3: the stored bits are the original `u64`.
        seed: row.seed as u64,
        max_absent_round_starts: count(row.max_absent_round_starts, "max_absent_round_starts")?,
        filter,
    };

    let mut records = Vec::with_capacity(rounds.len());
    for round in rounds {
        let mut participants = Vec::new();
        let mut placements = Vec::new();
        let mut round_disqualified = Vec::new();
        let mut forfeited = Vec::new();
        let mut removed_this_round = Vec::new();
        for result in &round.results {
            // STO-2: a round result names a seat, so it must name one this match
            // holds; the foreign key says the same thing to the database.
            let player = usize::try_from(result.seat)
                .ok()
                .and_then(|seat| seats.get(seat))
                .copied()
                .ok_or_else(|| {
                    LoadError::new(format!("round result names seat {}", result.seat))
                })?;
            if result.participated {
                participants.push(player);
            }
            if let Some(place) = result.place {
                placements.push((
                    player,
                    u8::try_from(place)
                        .map_err(|_| LoadError::new(format!("place {place} is out of range")))?,
                    u32::try_from(result.points).map_err(|_| {
                        LoadError::new(format!("points {} are negative", result.points))
                    })?,
                ));
            }
            if let Some(reason) = &result.disqualification {
                round_disqualified.push((player, parse_reason(reason)?));
            }
            if result.forfeited {
                forfeited.push(player);
            }
            if result.removed_this_round {
                removed_this_round.push(player);
            }
        }
        records.push(RoundRecord {
            round_index: u32::try_from(round.round_index)
                .map_err(|_| LoadError::new("the round index is negative"))?,
            game: round.game_id.map(GameId),
            participants,
            attempts: u8::try_from(round.attempts).map_err(|_| {
                LoadError::new(format!("attempts {} are out of range", round.attempts))
            })?,
            status: parse_status(&round.status, round.skip_reason.as_deref())?,
            placements,
            round_disqualified,
            forfeited,
            removed_this_round,
            // STO-3: replay logs are their own table and are never part of the
            // report the report table rebuilds.
            replay: None,
        });
    }

    Ok(MatchReport {
        match_id,
        lobby_id,
        config,
        rounds: records,
        final_ranking,
        ended_early: row.ended_early,
    })
}

/// A stored small count, as the domain's `u32`, refusing a negative row.
fn count(value: i16, column: &str) -> Result<u32, LoadError> {
    u32::try_from(value).map_err(|_| LoadError::new(format!("{column} is negative: {value}")))
}

/// `rounds.status` for a record (the `CHECK` in `0003_matches.sql` allows these).
pub fn status_text(status: RoundStatus) -> &'static str {
    match status {
        RoundStatus::Scored => "scored",
        RoundStatus::Forfeit => "forfeit",
        RoundStatus::Skipped(_) => "skipped",
    }
}

/// `rounds.skip_reason` for a skipped round (STO-2).
pub fn skip_reason_text(reason: SkipReason) -> &'static str {
    match reason {
        SkipReason::NotEnoughPlayers => "not_enough_players",
        SkipReason::EmptyPool => "empty_pool",
        SkipReason::StartFailed => "start_failed",
        SkipReason::NoResults => "no_results",
        SkipReason::InvalidReport => "invalid_report",
        SkipReason::GameAborted => "game_aborted",
    }
}

/// `round_results.disqualification` for a disqualified seat (STO-2).
pub fn reason_text(reason: DisqualificationReason) -> &'static str {
    match reason {
        DisqualificationReason::TimerExpired => "timer_expired",
        DisqualificationReason::LeftRound => "left_round",
    }
}

/// The [`RoundStatus`] a `rounds` row stores (STO-8).
///
/// # Errors
/// [`LoadError`] when the text is not one the column's `CHECK` allows, or when a
/// skipped round carries no reason.
pub fn parse_status(status: &str, skip_reason: Option<&str>) -> Result<RoundStatus, LoadError> {
    match status {
        "scored" => Ok(RoundStatus::Scored),
        "forfeit" => Ok(RoundStatus::Forfeit),
        "skipped" => Ok(RoundStatus::Skipped(parse_skip_reason(skip_reason)?)),
        other => Err(LoadError::new(format!("unknown round status {other}"))),
    }
}

/// The [`SkipReason`] a `rounds.skip_reason` column stores (STO-8).
///
/// # Errors
/// [`LoadError`] when the reason is missing or is not one the `CHECK` allows.
pub fn parse_skip_reason(reason: Option<&str>) -> Result<SkipReason, LoadError> {
    match reason {
        Some("not_enough_players") => Ok(SkipReason::NotEnoughPlayers),
        Some("empty_pool") => Ok(SkipReason::EmptyPool),
        Some("start_failed") => Ok(SkipReason::StartFailed),
        Some("no_results") => Ok(SkipReason::NoResults),
        Some("invalid_report") => Ok(SkipReason::InvalidReport),
        Some("game_aborted") => Ok(SkipReason::GameAborted),
        Some(other) => Err(LoadError::new(format!("unknown skip reason {other}"))),
        None => Err(LoadError::new("a skipped round has no skip reason")),
    }
}

/// The [`DisqualificationReason`] a `round_results` row stores (STO-8).
///
/// # Errors
/// [`LoadError`] when the text is not one the column's `CHECK` allows.
pub fn parse_reason(reason: &str) -> Result<DisqualificationReason, LoadError> {
    match reason {
        "timer_expired" => Ok(DisqualificationReason::TimerExpired),
        "left_round" => Ok(DisqualificationReason::LeftRound),
        other => Err(LoadError::new(format!("unknown disqualification {other}"))),
    }
}
