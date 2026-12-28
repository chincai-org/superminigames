#![forbid(unsafe_code)]
#![no_main]

use libfuzzer_sys::fuzz_target;
use superminigames_server::auth::password::{
    MAX_PASSWORD_CHARS, MAX_USERNAME_BYTES, MIN_PASSWORD_CHARS, MIN_USERNAME_BYTES, is_breached,
    normalize_for_verify, normalize_password, validate_username,
};
use superminigames_server::http::auth::normalize_email;

/// The largest expansion NFKC can produce from one scalar value, in bytes:
/// U+FDFA is the worst case and becomes 18 characters. Used to prove that
/// normalization cannot blow up the allocation budget (SEC-10).
const MAX_NFKC_EXPANSION: usize = 18;

// VER-21 `auth_input`: arbitrary bytes are read as a username and a password and
// must never panic; every accepted value satisfies the SEC-4/SEC-19 policy, and
// normalization stays inside a bounded multiple of its input (SEC-10).
//
// The target deliberately stops at the policy: hashing is never called, so the
// fuzzer spends its budget on parsing rather than on Argon2. Randomness and the
// clock are not used, which keeps a reproducer deterministic.
fuzz_target!(|data: &[u8]| {
    // Three fields, so the email parser is driven by the same budget (T3.8).
    let third = data.len() / 3;
    let (username_bytes, rest) = data.split_at(third);
    let (password_bytes, email_bytes) = rest.split_at(rest.len() / 2);
    let username = String::from_utf8_lossy(username_bytes);
    let password = String::from_utf8_lossy(password_bytes);
    let email = String::from_utf8_lossy(email_bytes);

    // SEC-19: a username is either accepted, or it breaks exactly the rule the
    // policy states. There is no third outcome, and no panic.
    match validate_username(&username) {
        Ok(()) => {
            assert!(
                (MIN_USERNAME_BYTES..=MAX_USERNAME_BYTES).contains(&username.len()),
                "an accepted username must be within the length bounds"
            );
            assert!(
                username
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
                "an accepted username must be ASCII alphanumeric, underscore or hyphen"
            );
        }
        Err(_) => {
            let within_length = (MIN_USERNAME_BYTES..=MAX_USERNAME_BYTES).contains(&username.len());
            let well_formed = username
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
            assert!(
                !(within_length && well_formed),
                "a policy-conforming username must never be rejected"
            );
        }
    }

    // SEC-4: acceptance is "the input and its NFKC form are both within the
    // scalar-value bounds, and the normalized form is not a known breach". A
    // rejection must therefore break one of those three rules; an in-bounds,
    // NFKC-stable input may still be rejected for being on the breach list.
    let input_chars = password.chars().count();
    let normalized = normalize_for_verify(&password);
    let normalized_chars = normalized.chars().count();
    let within_bounds = |count: usize| (MIN_PASSWORD_CHARS..=MAX_PASSWORD_CHARS).contains(&count);

    match normalize_password(&password) {
        Ok(accepted) => {
            assert!(within_bounds(input_chars), "the input was out of bounds");
            assert!(
                within_bounds(accepted.chars().count()),
                "the out was out of bounds"
            );
            assert_eq!(
                accepted, normalized,
                "the policy must return exactly the NFKC form"
            );
            assert_eq!(
                normalize_for_verify(&accepted),
                accepted,
                "NFKC must be idempotent"
            );
        }
        Err(_) => {
            let in_bounds = within_bounds(input_chars) && within_bounds(normalized_chars);
            assert!(
                !in_bounds || is_breached(&normalized),
                "an in-bounds, non-breached password must never be rejected"
            );
        }
    }

    // SEC-10: normalization is bounded. One scalar value expands to at most
    // `MAX_NFKC_EXPANSION` characters, and anything that passes the policy is
    // capped at the policy's own maximum, so no input can make the parser
    // allocate without bound.
    assert!(
        normalized_chars <= input_chars * MAX_NFKC_EXPANSION + MAX_NFKC_EXPANSION,
        "NFKC expansion must stay bounded"
    );

    // SEC-19, SEC-21: an email is either canonicalized or rejected, never a
    // panic. An accepted form is exactly what gets stored and rate-limited on,
    // so it must be lowercase, free of surrounding whitespace and stable under a
    // second pass (otherwise the unique `citext` column and the per-address mail
    // limiter could see two spellings of one address).
    if let Ok(accepted) = normalize_email(&email) {
        assert_eq!(
            accepted,
            accepted.to_lowercase(),
            "SEC-19: stored lowercased"
        );
        assert_eq!(accepted.trim(), accepted, "no surrounding whitespace");
        assert!(accepted.contains('@'), "a mailbox has an `@`");
        assert_eq!(
            normalize_email(&accepted).ok().as_deref(),
            Some(accepted.as_str()),
            "normalization must be idempotent"
        );
    }
});
