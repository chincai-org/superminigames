//! Authentication core: password policy and hashing, sessions, WebSocket
//! tickets and login throttling (T3.3, spec section 21).
//!
//! Everything here is transport-agnostic. `crate::http::auth` maps these types
//! to HTTP, and T3.4 maps them to the WebSocket upgrade, so the same rules run
//! on both paths.

pub mod password;
pub mod reset;
pub mod session;
pub mod throttle;
pub mod ticket;

use rand::TryRng;
use rand::rngs::SysRng;

use crate::error::ServerError;

/// Why an authentication operation failed (T3.3).
///
/// `Busy` is the observable SEC-3 case: the bounded hash pool has no room right
/// now, so the request must fail fast instead of queueing without bound
/// (PERF-8). `Internal` is a defect or an outage; the HTTP layer logs it and
/// answers `server_busy`, because a caller can only retry either way.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// The hash pool's bounded queue is full (SEC-3, PERF-8).
    #[error("the password hash pool is full")]
    Busy,
    /// A database, RNG, task or hashing failure (FLR-8).
    #[error(transparent)]
    Internal(#[from] ServerError),
}

/// Fill `buffer` from the OS CSPRNG (SEC-15: server-side secrets only).
///
/// The server is the one crate allowed OS randomness (spec 1.1, CI-2): every
/// token, salt and ticket nonce in this process comes from here.
pub(crate) fn random_bytes(buffer: &mut [u8]) -> Result<(), ServerError> {
    SysRng
        .try_fill_bytes(buffer)
        .map_err(|error| ServerError::Rng(error.to_string()))
}

/// 32 fresh random bytes: the 256-bit tokens of SEC-6, SEC-19 and SEC-20.
pub(crate) fn random_token() -> Result<[u8; 32], ServerError> {
    let mut bytes = [0_u8; 32];
    random_bytes(&mut bytes)?;
    Ok(bytes)
}

/// The SHA-256 of `bytes`, which is all the database ever stores (SEC-6).
pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}
