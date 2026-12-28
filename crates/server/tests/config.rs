//! Configuration parsing (PLAN 8.1, T3.2).
//!
//! These tests drive [`Config::from_lookup`] instead of [`Config::from_env`],
//! because edition 2024 makes `std::env::set_var` unsafe and the crate forbids
//! unsafe code. Production only calls `from_env`; both go through the same
//! parser, so the defaults, overrides and typed errors below are the ones the
//! process sees.

use std::net::SocketAddr;
use std::path::PathBuf;

use superminigames_server::config::{
    Config, DEFAULT_ARGON2_M_KIB, DEFAULT_ARGON2_P, DEFAULT_ARGON2_T, DEFAULT_BIND_ADDR,
    DEFAULT_HASH_POOL_SIZE, DEFAULT_LOG, DEFAULT_MAX_CONNECTIONS_PER_ACCOUNT,
    DEFAULT_MAX_CONNECTIONS_PER_IP, DEFAULT_MAX_LIVE_MATCHES, DEFAULT_METRICS_ADDR,
    MIN_ARGON2_M_KIB, MIN_ARGON2_P, MIN_ARGON2_T,
};
use superminigames_server::error::ConfigError;

/// A complete, valid environment with no optional overrides.
fn base_env() -> Vec<(String, String)> {
    [
        ("SMG_TLS_CERT", "/run/secrets/cert.pem"),
        ("SMG_TLS_KEY", "/run/secrets/key.pem"),
        ("DATABASE_URL", "postgres://localhost/smg"),
        ("SMG_ALLOWED_ORIGINS", "https://smg.example"),
        ("SMG_EMAIL_DSN", "smtp://localhost:1025"),
        ("SMG_EMAIL_FROM", "no-reply@smg.example"),
        ("SMG_PUBLIC_BASE_URL", "https://smg.example"),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect()
}

/// Set `key` to `value`, replacing any earlier entry so the last write wins.
fn set(entries: &mut Vec<(String, String)>, key: &str, value: &str) {
    entries.retain(|(existing, _)| existing != key);
    entries.push((key.to_owned(), value.to_owned()));
}

/// Parse `entries` the way `Config::from_env` parses the process environment.
fn parse(entries: &[(String, String)]) -> Result<Config, ConfigError> {
    Config::from_lookup(|name| {
        entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    })
}

fn addr(value: &str) -> SocketAddr {
    value.parse().expect("literal socket address")
}

#[test]
// REQ: PLAN 8.1, T3.2
fn t3_2_config_defaults() {
    let config = parse(&base_env()).expect("a complete environment must parse");

    assert_eq!(config.bind_addr, addr(DEFAULT_BIND_ADDR));
    assert_eq!(config.metrics_addr, addr(DEFAULT_METRICS_ADDR));
    assert_eq!(config.max_live_matches, DEFAULT_MAX_LIVE_MATCHES);
    assert_eq!(config.hash_pool_size, DEFAULT_HASH_POOL_SIZE);
    assert_eq!(config.argon2_m_kib, DEFAULT_ARGON2_M_KIB);
    assert_eq!(config.argon2_t, DEFAULT_ARGON2_T);
    assert_eq!(config.argon2_p, DEFAULT_ARGON2_P);
    assert_eq!(config.log, DEFAULT_LOG);
    assert!(!config.record_replays);
    assert_eq!(config.pepper_file, None);
    assert_eq!(config.debug_seed, None);
    assert_eq!(config.tls_cert, PathBuf::from("/run/secrets/cert.pem"));
    assert_eq!(
        config.allowed_origins,
        vec!["https://smg.example".to_owned()]
    );
}

#[test]
// REQ: PLAN 8.1, T3.2
fn t3_2_config_overrides() {
    let mut entries = base_env();
    for (key, value) in [
        ("SMG_BIND_ADDR", "127.0.0.1:8443"),
        ("SMG_METRICS_ADDR", "127.0.0.1:9091"),
        (
            "SMG_ALLOWED_ORIGINS",
            "https://a.example, https://b.example",
        ),
        ("SMG_MAX_LIVE_MATCHES", "1234"),
        ("SMG_HASH_POOL_SIZE", "2"),
        ("SMG_ARGON2_M_KIB", "32768"),
        ("SMG_ARGON2_T", "3"),
        ("SMG_ARGON2_P", "4"),
        ("SMG_PEPPER_FILE", "/run/secrets/pepper"),
        ("SMG_RECORD_REPLAYS", "true"),
        ("SMG_DEBUG_SEED", "42"),
        ("SMG_LOG", "debug"),
    ] {
        set(&mut entries, key, value);
    }

    let config = parse(&entries).expect("overrides must parse");

    assert_eq!(config.bind_addr, addr("127.0.0.1:8443"));
    assert_eq!(config.metrics_addr, addr("127.0.0.1:9091"));
    assert_eq!(
        config.allowed_origins,
        vec![
            "https://a.example".to_owned(),
            "https://b.example".to_owned()
        ]
    );
    assert_eq!(config.max_live_matches, 1234);
    assert_eq!(config.hash_pool_size, 2);
    assert_eq!(config.argon2_m_kib, 32_768);
    assert_eq!(config.argon2_t, 3);
    assert_eq!(config.argon2_p, 4);
    assert_eq!(
        config.pepper_file,
        Some(PathBuf::from("/run/secrets/pepper"))
    );
    assert!(config.record_replays);
    assert_eq!(config.debug_seed, Some(42));
    assert_eq!(config.log, "debug");
}

#[test]
// REQ: PLAN 8.1, T3.2
fn t3_2_config_missing_required_is_typed() {
    let mut entries = base_env();
    entries.retain(|(key, _)| key != "DATABASE_URL");
    assert_eq!(parse(&entries), Err(ConfigError::Missing("DATABASE_URL")));

    let mut entries = base_env();
    entries.retain(|(key, _)| key != "SMG_TLS_KEY");
    assert_eq!(parse(&entries), Err(ConfigError::Missing("SMG_TLS_KEY")));

    // An all-comma origin list has no usable origin (SEC-7).
    let mut entries = base_env();
    set(&mut entries, "SMG_ALLOWED_ORIGINS", ",");
    assert_eq!(
        parse(&entries),
        Err(ConfigError::Missing("SMG_ALLOWED_ORIGINS"))
    );
}

#[test]
// REQ: PLAN 8.1, T3.2
fn t3_2_config_bad_values_are_typed() {
    let mut entries = base_env();
    set(&mut entries, "SMG_BIND_ADDR", "not-an-address");
    assert!(matches!(
        parse(&entries),
        Err(ConfigError::BadAddress {
            name: "SMG_BIND_ADDR",
            ..
        })
    ));

    let mut entries = base_env();
    set(&mut entries, "SMG_MAX_LIVE_MATCHES", "lots");
    assert!(matches!(
        parse(&entries),
        Err(ConfigError::BadInteger {
            name: "SMG_MAX_LIVE_MATCHES",
            ..
        })
    ));

    let mut entries = base_env();
    set(&mut entries, "SMG_RECORD_REPLAYS", "maybe");
    assert!(matches!(
        parse(&entries),
        Err(ConfigError::BadBool {
            name: "SMG_RECORD_REPLAYS",
            ..
        })
    ));
}

/// T-SEC-2 support: an environment may raise the Argon2id parameters, never
/// lower them.
// TEST: T-SEC-2
// REQ: SEC-2
#[test]
fn t3_3_a_weakened_hash_parameter_is_rejected() {
    let mut entries = base_env();
    set(&mut entries, "SMG_ARGON2_M_KIB", "4096");
    assert_eq!(
        parse(&entries),
        Err(ConfigError::BelowFloor {
            name: "SMG_ARGON2_M_KIB",
            value: 4_096,
            floor: u64::from(MIN_ARGON2_M_KIB),
        })
    );

    let mut entries = base_env();
    set(&mut entries, "SMG_ARGON2_T", "1");
    assert_eq!(
        parse(&entries),
        Err(ConfigError::BelowFloor {
            name: "SMG_ARGON2_T",
            value: 1,
            floor: u64::from(MIN_ARGON2_T),
        })
    );

    let mut entries = base_env();
    set(&mut entries, "SMG_ARGON2_P", "0");
    assert_eq!(
        parse(&entries),
        Err(ConfigError::BelowFloor {
            name: "SMG_ARGON2_P",
            value: 0,
            floor: u64::from(MIN_ARGON2_P),
        })
    );

    // The floor itself is allowed: the defaults sit exactly on it.
    let config = parse(&base_env()).expect("the defaults must parse");
    assert_eq!(config.argon2_m_kib, MIN_ARGON2_M_KIB);
    assert_eq!(config.argon2_t, MIN_ARGON2_T);
    assert_eq!(config.argon2_p, MIN_ARGON2_P);
}

/// SEC-9 caps a connection count above zero, so a misconfigured environment
/// cannot silently refuse every `/ws` upgrade.
// TEST: none
// REQ: SEC-9
#[test]
fn t3_5_a_zero_connection_cap_is_rejected() {
    let mut entries = base_env();
    set(&mut entries, "SMG_MAX_CONNECTIONS_PER_IP", "0");
    assert_eq!(
        parse(&entries),
        Err(ConfigError::NotPositive {
            name: "SMG_MAX_CONNECTIONS_PER_IP",
            value: 0,
        })
    );

    let mut entries = base_env();
    set(&mut entries, "SMG_MAX_CONNECTIONS_PER_ACCOUNT", "0");
    assert_eq!(
        parse(&entries),
        Err(ConfigError::NotPositive {
            name: "SMG_MAX_CONNECTIONS_PER_ACCOUNT",
            value: 0,
        })
    );

    // A cap of one is the tightest legal setting, not an error.
    let mut entries = base_env();
    set(&mut entries, "SMG_MAX_CONNECTIONS_PER_IP", "1");
    set(&mut entries, "SMG_MAX_CONNECTIONS_PER_ACCOUNT", "1");
    let config = parse(&entries).expect("a cap of one is legal");
    assert_eq!(config.max_connections_per_ip, 1);
    assert_eq!(config.max_connections_per_account, 1);
}

/// The SEC-9 caps have documented defaults, so an environment that says
/// nothing gets the server's own limits rather than an unlimited server.
// TEST: none
// REQ: SEC-9
#[test]
fn t3_5_the_connection_caps_default() {
    let config = parse(&base_env()).expect("a complete environment must parse");
    assert_eq!(
        config.max_connections_per_ip,
        DEFAULT_MAX_CONNECTIONS_PER_IP
    );
    assert_eq!(
        config.max_connections_per_account,
        DEFAULT_MAX_CONNECTIONS_PER_ACCOUNT
    );
    assert_eq!(DEFAULT_MAX_CONNECTIONS_PER_IP, 64);
    assert_eq!(DEFAULT_MAX_CONNECTIONS_PER_ACCOUNT, 4);
}

/// SRV-13, SEC-1: the web root, the ACME webroot and the optional plaintext
/// redirect listener are unset by default and parse when given.
// TEST: none
// REQ: SRV-13, SEC-1
#[test]
fn t_srv_13_deployment_paths_are_optional() {
    let config = parse(&base_env()).expect("a complete environment must parse");
    assert_eq!(config.web_root, None);
    assert_eq!(config.acme_root, None);
    assert_eq!(config.http_redirect_addr, None);

    let mut entries = base_env();
    set(&mut entries, "SMG_WEB_ROOT", "/opt/smg/web/dist");
    set(&mut entries, "SMG_ACME_ROOT", "/var/www/smg");
    set(&mut entries, "SMG_HTTP_REDIRECT_ADDR", "0.0.0.0:80");
    let config = parse(&entries).expect("deployment paths must parse");
    assert_eq!(config.web_root, Some(PathBuf::from("/opt/smg/web/dist")));
    assert_eq!(config.acme_root, Some(PathBuf::from("/var/www/smg")));
    assert_eq!(config.http_redirect_addr, Some(addr("0.0.0.0:80")));
}

/// A malformed plaintext listen address is a typed error, not a silent
/// default, so a typo cannot leave port 80 closed (SEC-1, T-SEC-10).
// TEST: none
// REQ: SEC-1, T-SEC-10
#[test]
fn t_sec_10_a_bad_redirect_address_is_typed() {
    let mut entries = base_env();
    set(&mut entries, "SMG_HTTP_REDIRECT_ADDR", "not-an-address");
    assert_eq!(
        parse(&entries),
        Err(ConfigError::BadAddress {
            name: "SMG_HTTP_REDIRECT_ADDR",
            value: "not-an-address".to_owned(),
        })
    );
}
