//! Environment configuration (PLAN 8.1, T3.2).
//!
//! `Config::from_env` reads only the process environment; the server never
//! reads `.env` itself (M3 local setup note). `Config::from_lookup` is the same
//! parser over a caller-supplied lookup, so tests exercise defaults and
//! overrides without mutating the process environment (which is `unsafe` in
//! edition 2024 and forbidden by `#![forbid(unsafe_code)]`).

use std::net::SocketAddr;
use std::path::PathBuf;

use crate::error::ConfigError;

/// Public TLS listener (PLAN 8.1).
pub const DEFAULT_BIND_ADDR: &str = "0.0.0.0:443";
/// Internal health and metrics listener (PLAN 8.1, M3 TLS ruling).
pub const DEFAULT_METRICS_ADDR: &str = "127.0.0.1:9090";
/// Admission limit for live matches (PLAN 8.1, PERF-7).
pub const DEFAULT_MAX_LIVE_MATCHES: usize = 50_000;
/// Concurrent Argon2id hashes (PLAN 8.1, SEC-3).
pub const DEFAULT_HASH_POOL_SIZE: usize = 8;
/// Argon2id memory cost in KiB (PLAN 8.1, SEC-2).
pub const DEFAULT_ARGON2_M_KIB: u32 = 19_456;
/// Argon2id iteration count (PLAN 8.1, SEC-2).
pub const DEFAULT_ARGON2_T: u32 = 2;
/// Argon2id lane count (PLAN 8.1, SEC-2).
pub const DEFAULT_ARGON2_P: u32 = 1;
/// Lowest memory cost SEC-2 permits, in KiB (OWASP minimum).
pub const MIN_ARGON2_M_KIB: u32 = 19_456;
/// Lowest iteration count SEC-2 permits (OWASP minimum).
pub const MIN_ARGON2_T: u32 = 2;
/// Lowest lane count SEC-2 permits (OWASP minimum).
pub const MIN_ARGON2_P: u32 = 1;
/// `SMG_LOG` fallback (PLAN 8.1).
pub const DEFAULT_LOG: &str = "info";
/// Concurrent `/ws` connections allowed from one peer address (SEC-9).
pub const DEFAULT_MAX_CONNECTIONS_PER_IP: usize = 64;
/// Concurrent `/ws` connections allowed for one account (SEC-9).
pub const DEFAULT_MAX_CONNECTIONS_PER_ACCOUNT: usize = 4;

/// Process configuration, parsed once at startup (PLAN 8.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `SMG_BIND_ADDR`: the public TLS listener.
    pub bind_addr: SocketAddr,
    /// `SMG_METRICS_ADDR`: the loopback health and metrics listener.
    pub metrics_addr: SocketAddr,
    /// `SMG_TLS_CERT`: PEM certificate chain.
    pub tls_cert: PathBuf,
    /// `SMG_TLS_KEY`: PEM private key.
    pub tls_key: PathBuf,
    /// `DATABASE_URL`: PostgreSQL connection string.
    pub database_url: String,
    /// `SMG_ALLOWED_ORIGINS`: comma-separated origins (SEC-7).
    pub allowed_origins: Vec<String>,
    /// `SMG_MAX_LIVE_MATCHES`: admission limit (PERF-7).
    pub max_live_matches: usize,
    /// `SMG_HASH_POOL_SIZE`: concurrent Argon2id hashes (SEC-3).
    pub hash_pool_size: usize,
    /// `SMG_ARGON2_M_KIB`: Argon2id memory cost (SEC-2).
    pub argon2_m_kib: u32,
    /// `SMG_ARGON2_T`: Argon2id iterations (SEC-2).
    pub argon2_t: u32,
    /// `SMG_ARGON2_P`: Argon2id lanes (SEC-2).
    pub argon2_p: u32,
    /// `SMG_PEPPER_FILE`: optional pepper secret path (SEC-2).
    pub pepper_file: Option<PathBuf>,
    /// `SMG_RECORD_REPLAYS`: persist replay logs (STO-3).
    pub record_replays: bool,
    /// `SMG_DEBUG_SEED`: fixed match seed for tests only (SRV-10).
    pub debug_seed: Option<u64>,
    /// `SMG_EMAIL_DSN`: SMTP connection URL (SEC-20).
    pub email_dsn: String,
    /// `SMG_EMAIL_FROM`: sender address (SEC-19).
    pub email_from: String,
    /// `SMG_PUBLIC_BASE_URL`: base URL for email links (SEC-19).
    pub public_base_url: String,
    /// `SMG_LOG`: the `EnvFilter` directive for `tracing-subscriber`.
    pub log: String,
    /// `SMG_MAX_CONNECTIONS_PER_IP`: concurrent `/ws` connections per peer
    /// address (SEC-9).
    pub max_connections_per_ip: usize,
    /// `SMG_MAX_CONNECTIONS_PER_ACCOUNT`: concurrent `/ws` connections per
    /// account (SEC-9).
    pub max_connections_per_account: usize,
    /// `SMG_WEB_ROOT`: directory of the built web app served on the public
    /// listener (SRV-13). Unset keeps the public fallback a bare 404.
    pub web_root: Option<PathBuf>,
    /// `SMG_ACME_ROOT`: webroot certbot writes HTTP-01 challenges into; the
    /// optional plaintext redirect listener serves them (SEC-1).
    pub acme_root: Option<PathBuf>,
    /// `SMG_HTTP_REDIRECT_ADDR`: optional plaintext listener that only
    /// redirects to HTTPS (SEC-1, T-SEC-10). Unset means no plaintext socket.
    pub http_redirect_addr: Option<SocketAddr>,
}

impl Config {
    /// Read the configuration from the process environment (PLAN 8.1).
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Parse the configuration from a key lookup (tests use this instead of
    /// mutating the process environment).
    pub fn from_lookup(
        mut lookup: impl FnMut(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let bind_addr = ConfigError::address(
            "SMG_BIND_ADDR",
            optional(&mut lookup, "SMG_BIND_ADDR").unwrap_or_else(|| DEFAULT_BIND_ADDR.to_owned()),
        )?;
        let metrics_addr = ConfigError::address(
            "SMG_METRICS_ADDR",
            optional(&mut lookup, "SMG_METRICS_ADDR")
                .unwrap_or_else(|| DEFAULT_METRICS_ADDR.to_owned()),
        )?;

        let tls_cert = PathBuf::from(required(&mut lookup, "SMG_TLS_CERT")?);
        let tls_key = PathBuf::from(required(&mut lookup, "SMG_TLS_KEY")?);
        let database_url = required(&mut lookup, "DATABASE_URL")?;

        let origins = required(&mut lookup, "SMG_ALLOWED_ORIGINS")?;
        let allowed_origins: Vec<String> = origins
            .split(',')
            .map(str::trim)
            .filter(|origin| !origin.is_empty())
            .map(str::to_owned)
            .collect();
        if allowed_origins.is_empty() {
            return Err(ConfigError::Missing("SMG_ALLOWED_ORIGINS"));
        }

        let max_live_matches = ConfigError::integer(
            "SMG_MAX_LIVE_MATCHES",
            optional(&mut lookup, "SMG_MAX_LIVE_MATCHES")
                .unwrap_or_else(|| DEFAULT_MAX_LIVE_MATCHES.to_string()),
        )?;
        let hash_pool_size = ConfigError::integer(
            "SMG_HASH_POOL_SIZE",
            optional(&mut lookup, "SMG_HASH_POOL_SIZE")
                .unwrap_or_else(|| DEFAULT_HASH_POOL_SIZE.to_string()),
        )?;
        // SEC-2: the parameters may be raised, never lowered. The defaults are
        // the OWASP minimums, so a floor keeps an environment from making every
        // stored hash cheaper to attack than the spec allows (T3.3 review).
        let argon2_m_kib = ConfigError::floor(
            "SMG_ARGON2_M_KIB",
            ConfigError::integer(
                "SMG_ARGON2_M_KIB",
                optional(&mut lookup, "SMG_ARGON2_M_KIB")
                    .unwrap_or_else(|| DEFAULT_ARGON2_M_KIB.to_string()),
            )?,
            MIN_ARGON2_M_KIB,
        )?;
        let argon2_t = ConfigError::floor(
            "SMG_ARGON2_T",
            ConfigError::integer(
                "SMG_ARGON2_T",
                optional(&mut lookup, "SMG_ARGON2_T")
                    .unwrap_or_else(|| DEFAULT_ARGON2_T.to_string()),
            )?,
            MIN_ARGON2_T,
        )?;
        let argon2_p = ConfigError::floor(
            "SMG_ARGON2_P",
            ConfigError::integer(
                "SMG_ARGON2_P",
                optional(&mut lookup, "SMG_ARGON2_P")
                    .unwrap_or_else(|| DEFAULT_ARGON2_P.to_string()),
            )?,
            MIN_ARGON2_P,
        )?;

        let pepper_file = optional(&mut lookup, "SMG_PEPPER_FILE").map(PathBuf::from);
        let record_replays = match optional(&mut lookup, "SMG_RECORD_REPLAYS") {
            Some(value) => ConfigError::boolean("SMG_RECORD_REPLAYS", value)?,
            None => false,
        };
        let debug_seed = match optional(&mut lookup, "SMG_DEBUG_SEED") {
            Some(value) => Some(ConfigError::integer("SMG_DEBUG_SEED", value)?),
            None => None,
        };

        let email_dsn = required(&mut lookup, "SMG_EMAIL_DSN")?;
        // SEC-19: reject an unusable sender at startup rather than at the first
        // delivery, when the address is already detached from a live request.
        let email_from =
            ConfigError::mailbox("SMG_EMAIL_FROM", required(&mut lookup, "SMG_EMAIL_FROM")?)?;
        let public_base_url = required(&mut lookup, "SMG_PUBLIC_BASE_URL")?;

        let log = optional(&mut lookup, "SMG_LOG").unwrap_or_else(|| DEFAULT_LOG.to_owned());

        // SRV-13: the built web app may be served from the same origin as the
        // API. SPEC-GAP: the web root, the ACME webroot and the optional
        // plaintext redirect listener are deployment choices the spec leaves
        // open (SEC-1 allows one plaintext listener that only redirects).
        let web_root = optional(&mut lookup, "SMG_WEB_ROOT").map(PathBuf::from);
        let acme_root = optional(&mut lookup, "SMG_ACME_ROOT").map(PathBuf::from);
        let http_redirect_addr = match optional(&mut lookup, "SMG_HTTP_REDIRECT_ADDR") {
            Some(value) => Some(ConfigError::address("SMG_HTTP_REDIRECT_ADDR", value)?),
            None => None,
        };

        // SEC-9: a cap of zero would refuse every connection, which is a
        // misconfiguration rather than a limit, so it fails at startup.
        let max_connections_per_ip = positive(
            "SMG_MAX_CONNECTIONS_PER_IP",
            ConfigError::integer(
                "SMG_MAX_CONNECTIONS_PER_IP",
                optional(&mut lookup, "SMG_MAX_CONNECTIONS_PER_IP")
                    .unwrap_or_else(|| DEFAULT_MAX_CONNECTIONS_PER_IP.to_string()),
            )?,
        )?;
        let max_connections_per_account = positive(
            "SMG_MAX_CONNECTIONS_PER_ACCOUNT",
            ConfigError::integer(
                "SMG_MAX_CONNECTIONS_PER_ACCOUNT",
                optional(&mut lookup, "SMG_MAX_CONNECTIONS_PER_ACCOUNT")
                    .unwrap_or_else(|| DEFAULT_MAX_CONNECTIONS_PER_ACCOUNT.to_string()),
            )?,
        )?;

        Ok(Self {
            bind_addr,
            metrics_addr,
            tls_cert,
            tls_key,
            database_url,
            allowed_origins,
            max_live_matches,
            hash_pool_size,
            argon2_m_kib,
            argon2_t,
            argon2_p,
            pepper_file,
            record_replays,
            debug_seed,
            email_dsn,
            email_from,
            public_base_url,
            log,
            max_connections_per_ip,
            max_connections_per_account,
            web_root,
            acme_root,
            http_redirect_addr,
        })
    }
}

/// A variable with a default: an empty value counts as unset.
fn optional(lookup: &mut impl FnMut(&str) -> Option<String>, name: &str) -> Option<String> {
    lookup(name).filter(|value| !value.is_empty())
}

/// A SEC-9 connection cap: any value above zero is a usable limit.
fn positive(name: &'static str, value: usize) -> Result<usize, ConfigError> {
    if value == 0 {
        Err(ConfigError::NotPositive {
            name,
            value: value as u64,
        })
    } else {
        Ok(value)
    }
}

/// A variable with no default.
fn required(
    lookup: &mut impl FnMut(&str) -> Option<String>,
    name: &'static str,
) -> Result<String, ConfigError> {
    optional(lookup, name).ok_or(ConfigError::Missing(name))
}
