//! The persisted replay payload (T6.1, PLAN 2.5, STO-3, STO-7).
//!
//! The engine's [`ReplayLog`] names players by `PlayerId` and derives no
//! `Serialize` (PRO-4), so it never reaches the database as itself. This module
//! is the server-side form: a MessagePack document with named maps
//! (`rmp_serde::to_vec_named`) in which every player is a **seat number**, never
//! a player id (STO-7). Deleting an account therefore never rewrites a log.
//!
//! The seats are the `match_players.seat` values of the match, so decoding needs
//! that seat table and nothing else. `game_seed` and `time_limit_ms` are columns
//! of `replay_logs`, not fields here (PLAN 2.5), and [`REPLAY_FORMAT`] is the
//! `format` column this build writes.

use serde::{Deserialize, Serialize};
use superminigames_core::game::{GameAction, GameInput};
use superminigames_core::ids::{GameId, PlayerId};
use superminigames_engine::report::ReplayLog;

/// The `replay_logs.format` value this build writes (PLAN 2.5).
pub const REPLAY_FORMAT: i16 = 1;

/// Why a replay payload could not be written or read back.
#[derive(Debug, thiserror::Error)]
pub enum ReplayCodecError {
    /// The document could not be encoded as MessagePack.
    #[error("the replay payload could not be encoded: {0}")]
    Encode(#[from] rmp_serde::encode::Error),
    /// The stored bytes are not a replay document this build understands.
    #[error("the replay payload could not be decoded: {0}")]
    Decode(#[from] rmp_serde::decode::Error),
    /// A stored seat number is not a seat of this match.
    #[error("the replay names seat {0}, which this match does not have")]
    UnknownSeat(u8),
    /// A replayed player is not seated in this match, so it has no seat.
    #[error("the replay names a player who is not seated in this match")]
    UnknownPlayer(PlayerId),
}

/// A replay document: the header the columns do not carry, plus every input.
///
/// `players` is in first-mover order (RND-11) and holds seat numbers, so the
/// order carries the seat that moved first and the value carries who it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredReplay {
    /// The game id; also `replay_logs.game_id`.
    pub game: String,
    /// Seats in first-mover order (RND-11, STO-7).
    #[serde(deserialize_with = "bounded::seats")]
    pub players: Vec<u8>,
    /// `(at_ms, input)` in the exact order the engine ticked them (REP-1).
    #[serde(deserialize_with = "bounded::inputs")]
    pub inputs: Vec<(u64, StoredInput)>,
}

/// One ticked input with its player named by seat (STO-7, PLAN 2.5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredInput {
    /// A player's action at the moment the engine ticked it.
    Player {
        /// `match_players.seat` of the acting player.
        seat: u8,
        /// The game's own action bytes, stored as MessagePack `bin`.
        #[serde(with = "raw_bytes")]
        action: Vec<u8>,
        /// The clamped lag credit the engine applied (TMR-11).
        lag_credit_ms: u32,
    },
    /// The player left the round (PRS-6).
    Left(u8),
    /// The engine advanced the game's own clock (TMR-9).
    TimeAdvanced,
}

impl StoredReplay {
    /// Builds the document from an engine log, naming players by `seat_of`.
    pub fn from_log(
        log: &ReplayLog,
        seat_of: impl Fn(PlayerId) -> Option<u8>,
    ) -> Result<Self, ReplayCodecError> {
        let players = log
            .players
            .iter()
            .map(|&player| seat_of(player).ok_or(ReplayCodecError::UnknownPlayer(player)))
            .collect::<Result<Vec<u8>, ReplayCodecError>>()?;
        let mut inputs = Vec::with_capacity(log.inputs.len());
        for (at_ms, input) in &log.inputs {
            let stored = match input {
                GameInput::Player {
                    player,
                    action,
                    lag_credit_ms,
                } => StoredInput::Player {
                    seat: seat_of(*player).ok_or(ReplayCodecError::UnknownPlayer(*player))?,
                    action: action.0.clone(),
                    lag_credit_ms: *lag_credit_ms,
                },
                GameInput::PlayerLeft(player) => StoredInput::Left(
                    seat_of(*player).ok_or(ReplayCodecError::UnknownPlayer(*player))?,
                ),
                GameInput::TimeAdvanced => StoredInput::TimeAdvanced,
            };
            inputs.push((*at_ms, stored));
        }
        Ok(Self {
            game: log.game.0.clone(),
            players,
            inputs,
        })
    }

    /// Rebuilds the engine log, naming seats by `player_of` (STO-8, REP-2).
    ///
    /// `game_seed` and `time_limit_ms` come from the `replay_logs` columns.
    pub fn into_log(
        self,
        game_seed: u64,
        time_limit_ms: u64,
        player_of: impl Fn(u8) -> Option<PlayerId>,
    ) -> Result<ReplayLog, ReplayCodecError> {
        let players = self
            .players
            .iter()
            .map(|&seat| player_of(seat).ok_or(ReplayCodecError::UnknownSeat(seat)))
            .collect::<Result<Vec<PlayerId>, ReplayCodecError>>()?;
        let mut inputs = Vec::with_capacity(self.inputs.len());
        for (at_ms, input) in self.inputs {
            let restored = match input {
                StoredInput::Player {
                    seat,
                    action,
                    lag_credit_ms,
                } => GameInput::Player {
                    player: player_of(seat).ok_or(ReplayCodecError::UnknownSeat(seat))?,
                    action: GameAction(action),
                    lag_credit_ms,
                },
                StoredInput::Left(seat) => GameInput::PlayerLeft(
                    player_of(seat).ok_or(ReplayCodecError::UnknownSeat(seat))?,
                ),
                StoredInput::TimeAdvanced => GameInput::TimeAdvanced,
            };
            inputs.push((at_ms, restored));
        }
        Ok(ReplayLog {
            game: GameId(self.game),
            game_seed,
            players,
            time_limit_ms,
            inputs,
        })
    }

    /// The `replay_logs.log` bytes: named maps, `action` as `bin` (PRO-1).
    pub fn to_bytes(&self) -> Result<Vec<u8>, ReplayCodecError> {
        Ok(rmp_serde::to_vec_named(self)?)
    }

    /// Reads `replay_logs.log` back (T-STO-3).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ReplayCodecError> {
        Ok(rmp_serde::from_slice(bytes)?)
    }
}

/// Only the action field is `bin`; the `players` seat list must stay an array.
/// `rmp_serde`'s `BytesMode::ForceAll` would turn both into `bin`, and a
/// `serde_bytes` field attribute would add a dependency for one field (DEC-85
/// allows it, this module does not need it), so the field names the encoding.
mod raw_bytes {
    use std::fmt;
    use std::vec::Vec;

    use serde::de::{self, Deserializer, Visitor};
    use serde::ser::Serializer;

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(bytes)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        struct RawBytes;

        impl<'de> Visitor<'de> for RawBytes {
            type Value = Vec<u8>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("MessagePack bin or an array of bytes")
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Vec<u8>, E> {
                Ok(bytes.to_vec())
            }

            fn visit_byte_buf<E: de::Error>(self, bytes: Vec<u8>) -> Result<Vec<u8>, E> {
                Ok(bytes)
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
                // SEC-10: the declared length is not trusted; push instead.
                let mut bytes = Vec::new();
                while let Some(byte) = seq.next_element::<u8>()? {
                    bytes.push(byte);
                }
                Ok(bytes)
            }
        }

        deserializer.deserialize_bytes(RawBytes)
    }
}

/// Collects the two sequences without trusting the length the payload declares.
///
/// `serde` passes a sequence's declared length to `Vec::with_capacity`, so one
/// corrupt row claiming `0xdddd_dddd` elements asks for gigabytes before the
/// first element is read. This was found by the `replay_log_decode` fuzz target
/// and is a blocking OOM (VER-24, SEC-10): the sequences are built by pushing,
/// so the allocation tracks the bytes that actually parsed.
mod bounded {
    use std::fmt;

    use serde::de::{Deserializer, SeqAccess, Visitor};

    use super::StoredInput;

    pub fn seats<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        deserializer.deserialize_seq(Seats)
    }

    struct Seats;

    impl<'de> Visitor<'de> for Seats {
        type Value = Vec<u8>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a list of seat numbers")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut seats = Vec::new();
            while let Some(seat) = seq.next_element::<u8>()? {
                seats.push(seat);
            }
            Ok(seats)
        }
    }

    pub fn inputs<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<(u64, StoredInput)>, D::Error> {
        deserializer.deserialize_seq(Inputs)
    }

    struct Inputs;

    impl<'de> Visitor<'de> for Inputs {
        type Value = Vec<(u64, StoredInput)>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a list of (at_ms, input) pairs")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut inputs = Vec::new();
            while let Some(entry) = seq.next_element::<(u64, StoredInput)>()? {
                inputs.push(entry);
            }
            Ok(inputs)
        }
    }
}
