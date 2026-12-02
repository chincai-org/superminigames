#![forbid(unsafe_code)]
//! Thin binary over [`superminigames_server::run`] (T3.2).

use std::process::ExitCode;

fn main() -> ExitCode {
    match superminigames_server::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("superminigames-server: {error}");
            ExitCode::FAILURE
        }
    }
}
