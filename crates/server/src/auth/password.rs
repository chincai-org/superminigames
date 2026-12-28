//! Password policy and Argon2id hashing on a bounded pool (T3.3).
//!
//! Requirements: SEC-2 (Argon2id PHC storage, unique salt, rehash on login,
//! optional pepper), SEC-3 (dedicated bounded pool, dummy hash for unknown
//! users), SEC-4 (length policy, NFKC, no composition rules) and PERF-8
//! (hashing never starves match tasks).
//!
//! The policy functions are pure — no clock, no RNG, no I/O — because the
//! `auth_input` fuzz target calls them (VER-21, VER-23).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use argon2::password_hash::{PasswordHash, PasswordHasher as _, PasswordVerifier as _, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use tokio::sync::Semaphore;
use unicode_normalization::UnicodeNormalization;

use superminigames_protocol::ErrorCode;

use crate::auth::AuthError;
use crate::auth::random_bytes;
use crate::error::ServerError;

/// Shortest accepted password, in Unicode scalar values (SEC-4).
pub const MIN_PASSWORD_CHARS: usize = 10;
/// Longest accepted password, in Unicode scalar values (SEC-4).
pub const MAX_PASSWORD_CHARS: usize = 128;
/// Shortest accepted username, in bytes (SEC-19: ASCII only, so bytes = chars).
pub const MIN_USERNAME_BYTES: usize = 3;
/// Longest accepted username, in bytes (SEC-19).
pub const MAX_USERNAME_BYTES: usize = 20;

/// Bytes of per-password salt (SEC-2 requires at least 16).
const SALT_BYTES: usize = 16;
/// A fixed, non-secret salt for the dummy hash of SEC-3. Exactly 16 bytes.
const DUMMY_SALT: &[u8; SALT_BYTES] = b"smg-dummy-salt08";
/// The password hashed into the SEC-3 dummy string. Its value is irrelevant:
/// only the cost of hashing it matters.
const DUMMY_PASSWORD: &str = "smg-dummy-password";

/// The bytes actually hashed: an optional pepper followed by the password.
///
/// Shared by the dummy hash built in [`PasswordHasher::new`] and by every real
/// hash and verify, so a pepper cannot be applied to one and not the other.
fn material_with(pepper: Option<&[u8]>, normalized: &str) -> Vec<u8> {
    match pepper {
        None => normalized.as_bytes().to_vec(),
        Some(pepper) => {
            let mut material = Vec::with_capacity(pepper.len() + normalized.len());
            material.extend_from_slice(pepper);
            material.extend_from_slice(normalized.as_bytes());
            material
        }
    }
}

/// Validate a username against `^[A-Za-z0-9_-]{3,20}$` (SEC-19, T-SEC-14).
///
/// Pure and total: it never panics and needs no allocator, so the fuzz target
/// can call it on arbitrary input (VER-21).
pub fn validate_username(username: &str) -> Result<(), ErrorCode> {
    let well_formed = (MIN_USERNAME_BYTES..=MAX_USERNAME_BYTES).contains(&username.len())
        && username
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if well_formed {
        Ok(())
    } else {
        Err(ErrorCode::InvalidUsername)
    }
}

/// The embedded breach list (SEC-4).
///
/// SEC-4 rejects a password that appears in a breached-password list, without
/// a network call and without a new dependency. The list is a short, curated
/// sample of the most common leaked passwords; it is intentionally small
/// because it is compiled in. Entries are stored NFKC-normalized and
/// lowercased, the same form [`is_breached`] compares against.
const BREACHED: &[&str] = &[
    "password",
    "password1",
    "password123",
    "123456",
    "12345678",
    "123456789",
    "1234567890",
    "qwerty",
    "qwerty123",
    "abc123",
    "111111",
    "000000",
    "iloveyou",
    "admin",
    "letmein",
    "welcome",
    "monkey",
    "dragon",
    "football",
    "baseball",
    "sunshine",
    "princess",
    "trustno1",
    "superman",
    "starwars",
    "master",
    "shadow",
    "michael",
    "jordan23",
    "zaq12wsx",
    "1q2w3e4r",
    "qazwsx",
    "passw0rd",
    "p@ssw0rd",
    "hunter2",
    "changeme",
    "secret",
    "love",
    "login",
];

/// `true` when `normalized` matches a breached password after NFKC (SEC-4).
///
/// The comparison is normalized on both sides and case-insensitive, so a
/// compatibility spelling such as a fullwidth `ｐａｓｓｗｏｒｄ` and an all-caps
/// `PASSWORD` are both caught. The input is normal, not adversarial: it is
/// already bounded by the length policy, and the list is a compile-time
/// constant, so the linear scan is cheap.
///
/// The case handling here is Unicode *lowercase mapping* ([`str::to_lowercase`]),
/// not full case folding: `paßword123` does not become `password123`, and Greek
/// final sigma does not become sigma. SEC-4 asks for a check against a local
/// breached list, not for folding, and the list is ours, so only the entries
/// above are rejected — the narrow matching rule is deliberate and pinned by
/// `t_sec_4_lowercase_mapping_is_not_case_folding`.
pub fn is_breached(normalized: &str) -> bool {
    let candidate: String = normalized.nfkc().collect::<String>().to_lowercase();
    BREACHED.iter().any(|known| {
        let known: String = known.nfkc().collect::<String>().to_lowercase();
        known == candidate
    })
}

/// Why a password was rejected by the SEC-4 policy.
///
/// Kept separate from [`ErrorCode`] so the HTTP layer can tell the player which
/// rule failed without adding a wire code: SEC-4 has no composition rules, so
/// the only conditions are length and the breached list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordPolicyError {
    /// Fewer than [`MIN_PASSWORD_CHARS`] scalar values.
    TooShort,
    /// More than [`MAX_PASSWORD_CHARS`] scalar values.
    TooLong,
    /// Appears on the embedded breach list (SEC-4).
    Breached,
}

impl PasswordPolicyError {
    /// The wire code a client branches on (PRO-8). Every policy failure is
    /// still `weak_password`.
    pub const fn code(self) -> ErrorCode {
        ErrorCode::WeakPassword
    }

    /// Human-readable text that names the unmet rule (SEC-4).
    pub const fn message(self) -> &'static str {
        match self {
            Self::TooShort => "Password must be at least 10 characters — add more characters.",
            Self::TooLong => "Password must be at most 128 characters — shorten it.",
            Self::Breached => {
                "This password appears in a known data breach. Choose a different one — a longer, unique phrase works best."
            }
        }
    }
}

/// Apply the password policy and return the NFKC-normalized form (SEC-4).
///
/// The bounds are counted in Unicode scalar values, not bytes, so a 10-character
/// passphrase of multi-byte characters is accepted. NFKC is applied *after* the
/// first length check and the result is length-checked *again*: normalization
/// is not length-preserving — one scalar value can decompose into several — so
/// checking only the input would let a short input normalize into a much longer
/// key, and checking only the output would reject a valid 128-character secret
/// that happens to expand.
pub fn check_password_policy(password: &str) -> Result<String, PasswordPolicyError> {
    let input_chars = password.chars().count();
    if input_chars < MIN_PASSWORD_CHARS {
        return Err(PasswordPolicyError::TooShort);
    }
    if input_chars > MAX_PASSWORD_CHARS {
        return Err(PasswordPolicyError::TooLong);
    }

    let normalized: String = password.nfkc().collect();
    let normalized_chars = normalized.chars().count();
    if normalized_chars < MIN_PASSWORD_CHARS {
        return Err(PasswordPolicyError::TooShort);
    }
    if normalized_chars > MAX_PASSWORD_CHARS {
        return Err(PasswordPolicyError::TooLong);
    }
    // SEC-4: a breached password is rejected like any other weak one. The
    // check runs on the normalized form, so a compatibility spelling cannot
    // slip past it.
    if is_breached(&normalized) {
        return Err(PasswordPolicyError::Breached);
    }
    Ok(normalized)
}

/// Apply the password policy, collapsing every failure to `weak_password`.
///
/// Used by the pure policy tests and the `auth_input` fuzz target (VER-21);
/// HTTP handlers call [`check_password_policy`] so their message can name the
/// unmet rule.
pub fn normalize_password(password: &str) -> Result<String, ErrorCode> {
    check_password_policy(password).map_err(PasswordPolicyError::code)
}
/// NFKC-normalize a password for *verification*, without the policy (SEC-4).
///
/// Login must hash exactly what registration hashed, so the normalization step
/// is shared, but the length policy must not apply: an account created under an
/// older policy still has to be able to sign in, and refusing here would leak
/// that the policy changed.
pub fn normalize_for_verify(password: &str) -> String {
    password.nfkc().collect()
}

/// Argon2id hashing with the configured parameters (SEC-2).
pub struct PasswordHasher {
    argon2: Argon2<'static>,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    /// The SEC-2 pepper, prepended to the password before hashing so a database
    /// dump alone cannot mount an offline attack. `None` when unset.
    pepper: Option<Vec<u8>>,
    /// The SEC-3 dummy PHC string, built once in [`PasswordHasher::new`].
    ///
    /// Building it at startup is what makes T-SEC-4 hold for the *first*
    /// unknown-user login too: a lazily built dummy would charge that one
    /// request two Argon2 operations while a known user pays one.
    dummy: String,
}

impl PasswordHasher {
    /// Build a hasher from the `SMG_ARGON2_*` parameters (SEC-2, PLAN 8.1).
    pub fn new(
        m_cost: u32,
        t_cost: u32,
        p_cost: u32,
        pepper: Option<Vec<u8>>,
    ) -> Result<Self, ServerError> {
        let params = Params::new(m_cost, t_cost, p_cost, None)
            .map_err(|error| ServerError::HashParams(error.to_string()))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        // SEC-3: pay for the dummy hash once, here, so no request ever pays for
        // it. The salt is a public constant, so the only failure mode is a bug.
        let salt = SaltString::encode_b64(DUMMY_SALT)
            .map_err(|error| ServerError::HashParams(error.to_string()))?;
        let dummy = argon2
            .hash_password(&material_with(pepper.as_deref(), DUMMY_PASSWORD), &salt)
            .map_err(|error| ServerError::HashParams(error.to_string()))?
            .to_string();
        Ok(Self {
            argon2,
            m_cost,
            t_cost,
            p_cost,
            pepper,
            dummy,
        })
    }

    /// The bytes actually hashed: an optional pepper followed by the password.
    fn material(&self, normalized: &str) -> Vec<u8> {
        material_with(self.pepper.as_deref(), normalized)
    }

    /// Hash an already-normalized password into a PHC string (SEC-2).
    ///
    /// Every call draws a fresh 16-byte salt, so two accounts with the same
    /// password store different strings (T-SEC-1).
    pub fn hash(&self, normalized: &str) -> Result<String, ServerError> {
        let mut salt_bytes = [0_u8; SALT_BYTES];
        random_bytes(&mut salt_bytes)?;
        let salt = SaltString::encode_b64(&salt_bytes)
            .map_err(|error| ServerError::HashParams(error.to_string()))?;
        let phc = self
            .argon2
            .hash_password(&self.material(normalized), &salt)
            .map_err(|error| ServerError::HashParams(error.to_string()))?;
        Ok(phc.to_string())
    }

    /// Verify `normalized` against a stored PHC string (SEC-2).
    ///
    /// An unparseable stored value is treated as a failed match rather than an
    /// error: a corrupt row must not authenticate anybody, and it must not turn
    /// into a 500 that reveals which account is broken.
    pub fn verify(&self, normalized: &str, stored_phc: &str) -> Result<bool, ServerError> {
        let Ok(parsed) = PasswordHash::new(stored_phc) else {
            return Ok(false);
        };
        Ok(self
            .argon2
            .verify_password(&self.material(normalized), &parsed)
            .is_ok())
    }

    /// `true` when a stored hash predates the current parameters (T-SEC-2).
    ///
    /// An unparseable value is `false`, not an error: [`verify`](Self::verify)
    /// already fails closed for it, so a corrupt row can never reach the
    /// rehash path and a caller that checks this first still behaves correctly.
    pub fn needs_rehash(&self, stored_phc: &str) -> bool {
        let Ok(parsed) = PasswordHash::new(stored_phc) else {
            return false;
        };
        let parameter = |name: &str| {
            parsed
                .params
                .get(name)
                .and_then(|value| value.decimal().ok())
        };
        parameter("m") != Some(self.m_cost)
            || parameter("t") != Some(self.t_cost)
            || parameter("p") != Some(self.p_cost)
    }

    /// Verify against a fixed dummy hash and discard the result (SEC-3).
    ///
    /// An unknown username must cost the same as a known one, or response
    /// timing reveals which accounts exist (T-SEC-4). The dummy hash uses the
    /// configured parameters so the work is equivalent.
    pub fn verify_dummy(&self, normalized: &str) {
        // The dummy string was built in `new`, so this pays exactly one
        // verification, like a known username does (T-SEC-4).
        let _ = self.verify(normalized, &self.dummy);
    }
}

/// The bounded password-hash pool (SEC-3, PERF-8).
///
/// Two limits, both enforced without unbounded queueing:
/// - `slots` bounds how many hashes run at once (`SMG_HASH_POOL_SIZE`);
/// - `admission` bounds running hashes *plus* waiters, so a burst cannot
///   allocate an unbounded backlog and every caller is either served or told
///   `server_busy` immediately.
pub struct HashPool {
    hasher: Arc<PasswordHasher>,
    slots: Arc<Semaphore>,
    admission: Arc<Semaphore>,
    /// Concurrent hashes the pool allows (SEC-3).
    size: usize,
    /// Hashes admitted at once: running plus waiting (SEC-3).
    admission_capacity: usize,
    /// Jobs finished since startup (OBS/T-SEC-4: proves a dummy hash ran).
    completed: Arc<AtomicU64>,
}

impl HashPool {
    /// Build a pool of `size` concurrent hashes with a queue of the same depth.
    ///
    /// A zero size is treated as one: a pool that can never run anything would
    /// turn every login into `server_busy`.
    pub fn new(hasher: Arc<PasswordHasher>, size: usize) -> Self {
        let size = size.max(1);
        Self {
            hasher,
            slots: Arc::new(Semaphore::new(size)),
            admission: Arc::new(Semaphore::new(size.saturating_mul(2))),
            size,
            admission_capacity: size.saturating_mul(2),
            completed: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The hasher behind the pool, for the `needs_rehash` check.
    pub fn hasher(&self) -> &Arc<PasswordHasher> {
        &self.hasher
    }

    /// Jobs this pool has finished, including dummy verifications (SEC-3).
    ///
    /// T-SEC-4 needs to show that an unknown username still spent a hash, and a
    /// counter is hard evidence where a wall-clock comparison would be flaky.
    pub fn completed(&self) -> u64 {
        self.completed.load(Ordering::Acquire)
    }

    /// Hashes waiting for a slot right now (OBS-3, SEC-3).
    ///
    /// Derived from the two semaphores rather than from a separate counter: a
    /// waiting job holds an admission permit but no slot, so the difference is
    /// exactly the queue depth and it cannot drift from the real state.
    pub fn queue_depth(&self) -> usize {
        let admitted = self.admission_capacity - self.admission.available_permits();
        let running = self.size - self.slots.available_permits();
        admitted.saturating_sub(running)
    }

    /// Hash `normalized` on the blocking pool (SEC-3).
    pub async fn hash(&self, normalized: String) -> Result<String, AuthError> {
        self.run(move |hasher| hasher.hash(&normalized)).await
    }

    /// Verify `normalized` on the blocking pool (SEC-3).
    pub async fn verify(&self, normalized: String, phc: String) -> Result<bool, AuthError> {
        self.run(move |hasher| hasher.verify(&normalized, &phc))
            .await
    }

    /// Run one dummy verification on the blocking pool (SEC-3, T-SEC-4).
    pub async fn verify_dummy(&self, normalized: String) -> Result<(), AuthError> {
        self.run(move |hasher| {
            hasher.verify_dummy(&normalized);
            Ok(())
        })
        .await
    }

    /// Admit one job, run it on the blocking pool, and release both permits.
    ///
    /// `spawn_blocking` is what keeps Argon2's tens of milliseconds off the
    /// async worker threads (LAT-3, PERF-8).
    async fn run<T, F>(&self, job: F) -> Result<T, AuthError>
    where
        T: Send + 'static,
        F: FnOnce(&PasswordHasher) -> Result<T, ServerError> + Send + 'static,
    {
        let admission = Arc::clone(&self.admission)
            .try_acquire_owned()
            .map_err(|_| AuthError::Busy)?;
        let slot = Arc::clone(&self.slots)
            .acquire_owned()
            .await
            .map_err(|_| AuthError::Busy)?;
        let hasher = Arc::clone(&self.hasher);
        let result = tokio::task::spawn_blocking(move || job(&hasher))
            .await
            .map_err(|error| AuthError::Internal(ServerError::Task(error)))?;
        drop(slot);
        drop(admission);
        self.completed.fetch_add(1, Ordering::AcqRel);
        result.map_err(AuthError::Internal)
    }
}
