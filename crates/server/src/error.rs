//! Server-wide typed errors (T3.2, FLR-8).
//!
//! `ConfigError` is what [`crate::config::Config::from_env`] rejects the
//! environment with (PLAN 8.1). `ServerError` is what the process maps to a
//! non-zero exit code in `main.rs`.

use std::net::SocketAddr;

/// Why the server process could not start or could not run (T3.2).
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// The environment is missing or malformed (PLAN 8.1).
    #[error("configuration error: {0}")]
    Config(#[from] ConfigError),
    /// Binding a listener, reading a file or building the runtime failed.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    /// The TLS engine rejected the configuration or a handshake.
    #[error("TLS error: {0}")]
    Tls(#[from] rustls::Error),
    /// A PEM certificate or key file could not be decoded (SEC-1).
    #[error("TLS PEM error: {0}")]
    TlsPem(#[from] rustls::pki_types::pem::Error),
    /// A supervised task failed to join (PLAN 1.7).
    #[error("task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
    /// The database could not be reached or rejected a statement (SEC-11, T3.3).
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    /// The database migration set could not be applied at startup (T3.3).
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// The OS CSPRNG refused to produce bytes (SEC-15).
    #[error("the OS random number generator failed: {0}")]
    Rng(String),
    /// The pepper file from `SMG_PEPPER_FILE` is unreadable (SEC-2).
    #[error("the pepper file {path} could not be read: {source}")]
    Pepper {
        /// The configured path, never the secret itself.
        path: String,
        /// Why the read failed.
        source: std::io::Error,
    },
    /// The Argon2id engine rejected the configured parameters, or a hash could
    /// not be computed or encoded (SEC-2).
    #[error("Argon2id hashing failed: {0}")]
    HashParams(String),
    /// `SMG_EMAIL_DSN` or `SMG_EMAIL_FROM` could not build a sender (SEC-19).
    #[error("email configuration error: {0}")]
    EmailConfig(String),
}

/// Why a configuration value was rejected (PLAN 8.1, T3.2).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// A variable that has no default is missing or empty.
    #[error("required environment variable {0} is not set")]
    Missing(&'static str),
    /// A variable that must hold a socket address does not.
    #[error("{name} is not a valid socket address: {value}")]
    BadAddress { name: &'static str, value: String },
    /// A variable that must hold an integer does not.
    #[error("{name} is not a valid integer: {value}")]
    BadInteger { name: &'static str, value: String },
    /// A variable that must hold `true` or `false` does not.
    #[error("{name} is not a valid boolean: {value}")]
    BadBool { name: &'static str, value: String },
    /// A variable that must hold an email mailbox does not (SEC-19).
    #[error("{name} is not a valid email mailbox: {value}")]
    BadMailbox { name: &'static str, value: String },
    /// A hash parameter is below the floor SEC-2 sets, so weakening it through
    /// the environment is not possible.
    #[error("{name} is {value}, below the SEC-2 floor of {floor}")]
    BelowFloor {
        name: &'static str,
        value: u64,
        floor: u64,
    },
    /// A count that must be at least one is not (SEC-9).
    #[error("{name} is {value}, must be greater than zero")]
    NotPositive { name: &'static str, value: u64 },
}

impl ConfigError {
    /// Parse `value` as a socket address or return [`ConfigError::BadAddress`].
    pub(crate) fn address(name: &'static str, value: String) -> Result<SocketAddr, Self> {
        value.parse().map_err(|_| Self::BadAddress { name, value })
    }

    /// Parse `value` as an integer or return [`ConfigError::BadInteger`].
    pub(crate) fn integer<T: std::str::FromStr>(
        name: &'static str,
        value: String,
    ) -> Result<T, Self> {
        value.parse().map_err(|_| Self::BadInteger { name, value })
    }

    /// Parse `value` as a boolean or return [`ConfigError::BadBool`].
    pub(crate) fn boolean(name: &'static str, value: String) -> Result<bool, Self> {
        match value.as_str() {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(Self::BadBool { name, value }),
        }
    }

    /// Parse `value` as an RFC 5322 mailbox or return [`ConfigError::BadMailbox`].
    ///
    /// The parser is `lettre`'s, the same one the SMTP sender uses to address
    /// the message, so a value that parses here will address every mail
    /// (SEC-19).
    pub(crate) fn mailbox(name: &'static str, value: String) -> Result<String, Self> {
        match value.parse::<lettre::message::Mailbox>() {
            Ok(_) => Ok(value),
            Err(_) => Err(Self::BadMailbox { name, value }),
        }
    }

    /// Reject `value` if it sits below `floor` (SEC-2).
    ///
    /// The floors are OWASP's minimums, so no environment can make stored
    /// passwords cheaper to attack than the spec allows.
    pub(crate) fn floor(name: &'static str, value: u32, floor: u32) -> Result<u32, Self> {
        if u64::from(value) < u64::from(floor) {
            return Err(Self::BelowFloor {
                name,
                value: u64::from(value),
                floor: u64::from(floor),
            });
        }
        Ok(value)
    }
}
