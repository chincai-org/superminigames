//! Match history over HTTP (T6.2, PLAN 3.2).
//!
//! Two read-only routes, both keyed on the caller's own session:
//!
//! - `GET /api/v1/me/matches?limit=20&cursor=...` lists the caller's finished
//!   matches, newest first, one page at a time.
//! - `GET /api/v1/matches/{match_id}` returns one match with its rounds.
//!
//! Both answer from the tables T6.1 writes (migrations 0003 and 0004), so a
//! match appears here only after it has been stored. Neither route ever reads
//! `replay_logs`: the detail response never carries replay data (PLAN 3.2).
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use chrono::{DateTime, TimeZone, Utc};
use serde::Serialize;
use superminigames_protocol::ErrorCode;
use uuid::Uuid;

use super::AppState;
use super::auth::{authenticate, internal};
use super::error::ApiError;
use crate::storage::{
    MatchDetailRow, MatchHistoryRow, MatchRankRow, MatchRoundResultRow, MatchRoundRow,
};

/// The page size when the request names none (PLAN 3.2 uses 20 in its example).
pub const DEFAULT_LIMIT: usize = 20;

/// The largest page a caller may ask for.
///
/// A page is a keyset range scan, so a big page is not a denial-of-service by
/// itself, but the response would still be unbounded JSON; the cap keeps one
/// response small (SEC-17).
pub const MAX_LIMIT: usize = 100;

/// `GET /api/v1/me/matches` (PLAN 3.2).
pub async fn list_matches(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Query(query): Query<HistoryQuery>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let limit = query.limit()?;
    let before = query.cursor()?;

    // One row more than asked for decides whether another page exists, which
    // saves a second `COUNT(*)` over the caller's whole history.
    let rows = state
        .store
        .player_matches(caller.account.id, before, limit as i64 + 1)
        .await
        .map_err(|error| internal(&error))?;

    let has_more = rows.len() > limit;
    let page: Vec<MatchHistoryRow> = rows.into_iter().take(limit).collect();
    let next_cursor = has_more.then(|| page.last().map(encode_cursor)).flatten();

    let body = MatchListResponse {
        matches: page.into_iter().map(MatchSummary::from).collect(),
        next_cursor,
    };
    Ok((StatusCode::OK, Json(body)).into_response())
}

/// `GET /api/v1/matches/{match_id}` (PLAN 3.2).
pub async fn match_detail(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(match_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let match_id = Uuid::parse_str(&match_id)
        .map_err(|_| ApiError::new(ErrorCode::MalformedMessage, "match_id is not a uuid"))?;

    // A match the caller did not play is reported exactly like a match that
    // does not exist, so the route cannot be used to probe for match ids
    // (SEC-14: store only what is needed, reveal only to participants).
    if !state
        .store
        .played_in_match(match_id, caller.account.id)
        .await
        .map_err(|error| internal(&error))?
    {
        return Err(not_a_participant());
    }

    let detail = state
        .store
        .match_detail(match_id)
        .await
        .map_err(|error| internal(&error))?
        .ok_or_else(not_a_participant)?;

    Ok((StatusCode::OK, Json(MatchDetail::from(detail))).into_response())
}

/// The not-a-participant answer, identical for an unknown match id.
///
/// PRO-8 has no `match_not_found` code and inventing one would change the wire
/// protocol, so the answer reuses the code that is true from the caller's side:
/// they are not a participant of that match. It is the same answer either way,
/// which keeps match ids unprobeable.
fn not_a_participant() -> ApiError {
    ApiError::new(ErrorCode::NotParticipant, "you did not play in that match")
}

/// The query string of `GET /api/v1/me/matches`.
///
/// Both fields are `Option<String>` on purpose: a typed field would make `axum`
/// answer with its own rejection body, and PLAN 3.1 wants one JSON error shape
/// on every route.
#[derive(Debug, Default, serde::Deserialize)]
pub struct HistoryQuery {
    /// Page size, `1..=MAX_LIMIT`; absent means [`DEFAULT_LIMIT`].
    pub limit: Option<String>,
    /// The `next_cursor` of the previous page.
    pub cursor: Option<String>,
}

impl HistoryQuery {
    /// Parse `limit`, defaulting to [`DEFAULT_LIMIT`] (PLAN 3.2).
    fn limit(&self) -> Result<usize, ApiError> {
        let Some(raw) = self.limit.as_deref() else {
            return Ok(DEFAULT_LIMIT);
        };
        let limit: usize = raw
            .parse()
            .map_err(|_| ApiError::new(ErrorCode::MalformedMessage, "limit is not a number"))?;
        if limit == 0 || limit > MAX_LIMIT {
            return Err(ApiError::new(
                ErrorCode::MalformedMessage,
                format!("limit must be between 1 and {MAX_LIMIT}"),
            ));
        }
        Ok(limit)
    }

    /// Decode the opaque cursor into the keyset position it names.
    fn cursor(&self) -> Result<Option<(DateTime<Utc>, Uuid)>, ApiError> {
        self.cursor.as_deref().map(decode_cursor).transpose()
    }
}

/// Encode the last row of a page as an opaque cursor.
///
/// The cursor is the row's keyset, `(ended_at, match_id)`, because `ended_at`
/// alone is not unique and `match_id` alone does not order the history. It is
/// base64 so a client treats it as opaque instead of building its own.
fn encode_cursor(row: &MatchHistoryRow) -> String {
    let raw = format!("{}:{}", row.ended_at.timestamp_micros(), row.match_id);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw)
}

/// Decode a cursor produced by [`encode_cursor`].
fn decode_cursor(raw: &str) -> Result<(DateTime<Utc>, Uuid), ApiError> {
    let invalid = || ApiError::new(ErrorCode::MalformedMessage, "cursor is not valid");
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw)
        .map_err(|_| invalid())?;
    let text = String::from_utf8(bytes).map_err(|_| invalid())?;
    let (micros, match_id) = text.split_once(':').ok_or_else(invalid)?;
    let micros: i64 = micros.parse().map_err(|_| invalid())?;
    let ended_at = Utc.timestamp_micros(micros).single().ok_or_else(invalid)?;
    let match_id = Uuid::parse_str(match_id).map_err(|_| invalid())?;
    Ok((ended_at, match_id))
}

/// The `GET /api/v1/me/matches` body (PLAN 3.2).
#[derive(Debug, Serialize)]
pub struct MatchListResponse {
    /// Newest first.
    pub matches: Vec<MatchSummary>,
    /// `None` on the last page.
    pub next_cursor: Option<String>,
}

/// One match in the caller's history (PLAN 3.2).
#[derive(Debug, Serialize)]
pub struct MatchSummary {
    pub match_id: Uuid,
    pub ended_at: DateTime<Utc>,
    /// The number of round slots the match was configured with.
    pub rounds: i16,
    pub ended_early: bool,
    pub my_rank: i16,
    pub my_total_points: i32,
    /// `None` once the opponent's account was deleted and anonymized (SEC-14).
    pub opponent: Option<MatchOpponent>,
}

/// The other player in a two-player match (PLAN 3.2).
#[derive(Debug, Serialize)]
pub struct MatchOpponent {
    pub player_id: Uuid,
    pub username: String,
}

impl From<MatchHistoryRow> for MatchSummary {
    fn from(row: MatchHistoryRow) -> Self {
        // Both halves come from the same `accounts` join, so they are present
        // or absent together: an anonymized opponent has neither.
        let opponent = row
            .opponent_id
            .zip(row.opponent_username)
            .map(|(player_id, username)| MatchOpponent {
                player_id,
                username,
            });
        Self {
            match_id: row.match_id,
            ended_at: row.ended_at,
            rounds: row.rounds,
            ended_early: row.ended_early,
            my_rank: row.my_rank,
            my_total_points: row.my_total_points,
            opponent,
        }
    }
}

/// The `GET /api/v1/matches/{match_id}` body (PLAN 3.2).
#[derive(Debug, Serialize)]
pub struct MatchDetail {
    pub match_id: Uuid,
    pub lobby_id: Uuid,
    /// The stored settings, without the seed: the seed is server-drawn and is
    /// never sent to a client (SRV-10, SEC-18).
    pub config: MatchConfigBody,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub ended_early: bool,
    /// In seat order.
    pub final_ranking: Vec<MatchRankingEntry>,
    /// In round order.
    pub rounds: Vec<MatchRound>,
}

/// The stored match settings, minus the seed (SRV-10).
#[derive(Debug, Serialize)]
pub struct MatchConfigBody {
    pub rounds: i16,
    pub round_time_limit_secs: i32,
    pub max_absent_round_starts: i16,
    pub filter: MatchFilterBody,
}

/// The stored game filter (TYP-1).
#[derive(Debug, Serialize)]
pub struct MatchFilterBody {
    /// `allow` or `ban`, the stored `matches.filter_mode`.
    pub mode: String,
    pub games: Vec<String>,
}

/// One seat of the final ranking (SCR-2).
#[derive(Debug, Serialize)]
pub struct MatchRankingEntry {
    /// `None` once the account was deleted and anonymized (SEC-14).
    pub player_id: Option<Uuid>,
    pub rank: i16,
    pub total_points: i32,
    pub removed: bool,
}

/// One stored round (STO-2, STO-4).
#[derive(Debug, Serialize)]
pub struct MatchRound {
    pub round_index: i16,
    /// `None` when the round was skipped before a game was selected.
    pub game: Option<String>,
    /// `scored`, `forfeit` or `skipped`.
    pub status: String,
    /// One of the six `SkipReason` values, only for a skipped round.
    pub skip_reason: Option<String>,
    pub attempts: i16,
    /// One entry per seat, in seat order.
    pub results: Vec<MatchRoundResult>,
}

/// One seat's line in a stored round (STO-2).
#[derive(Debug, Serialize)]
pub struct MatchRoundResult {
    /// `None` once the account was deleted and anonymized (SEC-14).
    pub player_id: Option<Uuid>,
    pub participated: bool,
    pub place: Option<i16>,
    pub points: i16,
    /// `timer_expired` or `left_round`, when the round disqualified the seat.
    pub disqualification: Option<String>,
    pub forfeited: bool,
    pub removed_this_round: bool,
}

impl From<MatchDetailRow> for MatchDetail {
    fn from(row: MatchDetailRow) -> Self {
        Self {
            match_id: row.match_id,
            lobby_id: row.lobby_id,
            config: MatchConfigBody {
                rounds: row.rounds_slots,
                round_time_limit_secs: row.round_time_limit_secs,
                max_absent_round_starts: row.max_absent_round_starts,
                filter: MatchFilterBody {
                    mode: row.filter_mode,
                    games: row.filter_game_ids,
                },
            },
            started_at: row.started_at,
            ended_at: row.ended_at,
            ended_early: row.ended_early,
            final_ranking: row
                .ranking
                .into_iter()
                .map(MatchRankingEntry::from)
                .collect(),
            rounds: row.rounds.into_iter().map(MatchRound::from).collect(),
        }
    }
}

impl From<MatchRankRow> for MatchRankingEntry {
    fn from(row: MatchRankRow) -> Self {
        Self {
            player_id: row.player_id,
            rank: row.final_rank,
            total_points: row.total_points,
            removed: row.removed,
        }
    }
}

impl From<MatchRoundRow> for MatchRound {
    fn from(row: MatchRoundRow) -> Self {
        Self {
            round_index: row.round_index,
            game: row.game_id,
            status: row.status,
            skip_reason: row.skip_reason,
            attempts: row.attempts,
            results: row
                .results
                .into_iter()
                .map(MatchRoundResult::from)
                .collect(),
        }
    }
}

impl From<MatchRoundResultRow> for MatchRoundResult {
    fn from(row: MatchRoundResultRow) -> Self {
        Self {
            player_id: row.player_id,
            participated: row.participated,
            place: row.place,
            points: row.points,
            disqualification: row.disqualification,
            forfeited: row.forfeited,
            removed_this_round: row.removed_this_round,
        }
    }
}
