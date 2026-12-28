#![forbid(unsafe_code)]
#![no_main]

use libfuzzer_sys::fuzz_target;
use superminigames_core::ids::JoinCode;

/// Exactly 6 characters from `A-Z` and `0-9` (TYP-1, LOB-3, LOB-12).
const JOIN_CODE_LEN: usize = 6;

fn well_formed(text: &str) -> bool {
    text.len() == JOIN_CODE_LEN
        && text
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

// VER-21 `join_code_parse`: arbitrary bytes are read as a join code and must
// never panic. The constructor accepts exactly the well-formed codes, and an
// accepted code round-trips through `as_str` (TYP-1, LOB-3, LOB-12). The input
// is the only source of data: no clock, no OS randomness, no I/O.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);

    match JoinCode::new(text.to_string()) {
        Ok(code) => {
            let accepted = code.as_str();
            assert!(well_formed(accepted), "an accepted code is well formed");
            assert_eq!(accepted, text.as_ref(), "the code is kept verbatim");
            let again = JoinCode::new(accepted).expect("an accepted code is accepted again");
            assert_eq!(again, code, "validation is idempotent");
        }
        Err(_) => assert!(
            !well_formed(&text),
            "a well-formed code must never be rejected"
        ),
    }
});
