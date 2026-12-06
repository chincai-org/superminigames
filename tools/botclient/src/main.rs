#![forbid(unsafe_code)]
//! `smg-botclient`: a shell-driven client for manual and wire-level scenarios.

use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use superminigames_botclient::{Bot, BotError, CERT_ENV, create_lobby, game_input, join_lobby};
use superminigames_protocol::{ClientMessage, ErrorCode, RECONNECT_GRACE_SECS, ServerMessage};

/// Bound for waiting on a server frame (TMR-1).
const READ_BOUND: Duration = Duration::from_secs(30);
/// Default short lobby duration for manual runs.
const LOBBY_ROUNDS: u32 = 1;
/// Per-round limit when creating a manual lobby.
const LOBBY_ROUND_SECS: u64 = 60;
/// Absent-round limit when creating a manual lobby (PRS-3).
const LOBBY_ABSENT_LIMIT: u32 = 3;
/// Short reconnect delay, strictly within the protocol grace (PRS-6).
const WITHIN_GRACE_WAIT: Duration = Duration::from_secs(2);
/// Delay beyond the protocol grace (PRS-7).
const AFTER_GRACE_WAIT: Duration = Duration::from_secs(RECONNECT_GRACE_SECS + 2);
/// Bound for obtaining a fresh single-use reconnect ticket (SEC-7).
const RECONNECT_TICKET_BOUND: Duration = Duration::from_secs(10);
const USAGE: &str = "usage: smg-botclient --addr <ip:port> --ticket <ticket> (--preset <name> | --create-lobby | --join-code <code>) [--input-hex <hex>] [--leave | --drop-and-reconnect <within|after> --reconnect-ticket-stdin | --absent-at-round-start] [--until <queue|lobby|round|match>]";

fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(error) => {
            eprintln!("smg-botclient: {error}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("smg-botclient: runtime failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("smg-botclient: {error}");
            ExitCode::FAILURE
        }
    }
}

struct Args {
    addr: SocketAddr,
    ticket: String,
    mode: Mode,
    input: Option<Vec<u8>>,
    until: Until,
    scenario: Option<Scenario>,
}

enum Mode {
    Preset(String),
    CreateLobby,
    JoinCode(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Leave,
    ReconnectWithin,
    ReconnectAfter,
    AbsentAtRoundStart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Until {
    Queue,
    Lobby,
    Round,
    Match,
}

impl Args {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut addr = None;
        let mut ticket = None;
        let mut mode = None;
        let mut input = None;
        let mut until = Until::Match;
        let mut scenario = None;
        let mut reconnect_ticket_stdin = false;
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--addr" => {
                    let text = value()?;
                    addr = Some(
                        text.parse()
                            .map_err(|error| format!("invalid --addr: {error}"))?,
                    );
                }
                "--ticket" => ticket = Some(value()?),
                "--preset" => set_mode(&mut mode, Mode::Preset(value()?))?,
                "--create-lobby" => set_mode(&mut mode, Mode::CreateLobby)?,
                "--join-code" => set_mode(&mut mode, Mode::JoinCode(value()?))?,
                "--input-hex" => input = Some(parse_hex(&value()?)?),
                "--until" => {
                    until = match value()?.as_str() {
                        "queue" => Until::Queue,
                        "lobby" => Until::Lobby,
                        "round" => Until::Round,
                        "match" => Until::Match,
                        other => return Err(format!("unknown --until value {other}")),
                    };
                }
                "--leave" => set_scenario(&mut scenario, Scenario::Leave)?,
                "--drop-and-reconnect" => {
                    let selected = match value()?.as_str() {
                        "within" => Scenario::ReconnectWithin,
                        "after" => Scenario::ReconnectAfter,
                        other => return Err(format!("unknown reconnect schedule {other}")),
                    };
                    set_scenario(&mut scenario, selected)?;
                }
                "--reconnect-ticket-stdin" => reconnect_ticket_stdin = true,
                "--absent-at-round-start" => {
                    set_scenario(&mut scenario, Scenario::AbsentAtRoundStart)?
                }
                other => return Err(format!("unknown flag {other}")),
            }
        }
        match (scenario, reconnect_ticket_stdin) {
            (Some(Scenario::ReconnectWithin | Scenario::ReconnectAfter), true) => {}
            (Some(Scenario::ReconnectWithin | Scenario::ReconnectAfter), false) => {
                return Err("--drop-and-reconnect requires --reconnect-ticket-stdin".to_owned());
            }
            (_, true) => {
                return Err("--reconnect-ticket-stdin requires --drop-and-reconnect".to_owned());
            }
            _ => {}
        }
        if scenario == Some(Scenario::AbsentAtRoundStart) && matches!(mode, Some(Mode::CreateLobby))
        {
            return Err(
                "--absent-at-round-start needs at least 2 rounds; --create-lobby creates 1"
                    .to_owned(),
            );
        }
        Ok(Self {
            addr: addr.ok_or("--addr is required")?,
            ticket: ticket.ok_or("--ticket is required")?,
            mode: mode.ok_or("one entry mode is required")?,
            input,
            until,
            scenario,
        })
    }
}

fn set_mode(slot: &mut Option<Mode>, mode: Mode) -> Result<(), String> {
    if slot.is_some() {
        return Err("choose exactly one entry mode".to_owned());
    }
    *slot = Some(mode);
    Ok(())
}

fn set_scenario(slot: &mut Option<Scenario>, scenario: Scenario) -> Result<(), String> {
    if slot.is_some() {
        return Err("choose at most one scenario mode".to_owned());
    }
    *slot = Some(scenario);
    Ok(())
}

fn parse_hex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err("--input-hex needs pairs of hex digits".to_owned());
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}

async fn run(args: Args) -> Result<(), BotError> {
    let mut bot = Bot::connect(args.addr, &args.ticket).await?;
    match &args.mode {
        Mode::Preset(preset) => {
            bot.send(ClientMessage::JoinQueue {
                preset: preset.clone(),
            })
            .await?;
            if args.until == Until::Queue {
                bot.read_until(
                    |m| matches!(m, ServerMessage::QueueStatus { .. }).then_some(()),
                    READ_BOUND,
                    "QueueStatus",
                )
                .await?;
                println!("QueueStatus received");
                return Ok(());
            }
            bot.read_until(
                |m| matches!(m, ServerMessage::MatchFound { .. }).then_some(()),
                READ_BOUND,
                "MatchFound",
            )
            .await?;
            bot.send(ClientMessage::SetReady { ready: true }).await?;
        }
        Mode::CreateLobby => {
            bot.send(create_lobby(
                LOBBY_ROUNDS,
                LOBBY_ROUND_SECS,
                LOBBY_ABSENT_LIMIT,
            ))
            .await?;
            bot.read_until(
                |m| matches!(m, ServerMessage::LobbyState { .. }).then_some(()),
                READ_BOUND,
                "LobbyState",
            )
            .await?;
            if args.until == Until::Lobby {
                return Ok(());
            }
            bot.send(ClientMessage::SetReady { ready: true }).await?;
            bot.read_until(|m| matches!(m, ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 2 && snapshot.seats.iter().all(|s| s.ready)).then_some(()), READ_BOUND, "ready partner").await?;
            bot.send(ClientMessage::StartMatch).await?;
        }
        Mode::JoinCode(code) => {
            bot.send(join_lobby(code)?).await?;
            bot.read_until(
                |m| matches!(m, ServerMessage::LobbyState { .. }).then_some(()),
                READ_BOUND,
                "LobbyState",
            )
            .await?;
            if args.until == Until::Lobby {
                return Ok(());
            }
            bot.send(ClientMessage::SetReady { ready: true }).await?;
        }
    }
    play(bot, args).await
}

async fn read_reconnect_ticket() -> Result<String, BotError> {
    use tokio::io::AsyncBufReadExt;
    println!("ready for a reconnect ticket");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let mut stdin = tokio::io::BufReader::new(tokio::io::stdin());
    let count = tokio::time::timeout(RECONNECT_TICKET_BOUND, stdin.read_line(&mut line))
        .await
        .map_err(|_| BotError::Timeout {
            waiting_for: "a reconnect ticket on stdin",
            after: RECONNECT_TICKET_BOUND,
        })??;
    if count == 0 || line.trim().is_empty() {
        return Err(BotError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "stdin ended or supplied an empty reconnect ticket",
        )));
    }
    Ok(line.trim().to_owned())
}

async fn play(mut bot: Bot, args: Args) -> Result<(), BotError> {
    let mut sent_input = false;
    loop {
        let message = bot
            .next_message(READ_BOUND)
            .await?
            .ok_or(BotError::Timeout {
                waiting_for: "next server frame",
                after: READ_BOUND,
            })?;
        println!("{message:?}");
        match message {
            ServerMessage::RoundStarting { .. } if args.scenario == Some(Scenario::Leave) => {
                bot.send(ClientMessage::LeaveLobby).await?;
                loop {
                    let follow = bot
                        .next_message(READ_BOUND)
                        .await?
                        .ok_or(BotError::Timeout {
                            waiting_for: "leave result",
                            after: READ_BOUND,
                        })?;
                    println!("{follow:?}");
                    if matches!(
                        follow,
                        ServerMessage::MatchFinished { .. } | ServerMessage::LobbyClosed { .. }
                    ) {
                        return Ok(());
                    }
                }
            }
            ServerMessage::RoundStarting { .. }
                if matches!(
                    args.scenario,
                    Some(Scenario::ReconnectWithin | Scenario::ReconnectAfter)
                ) && !sent_input =>
            {
                let schedule = args.scenario.expect("matched reconnect scenario");
                let _ = bot.disconnect().await?;
                let delay = if schedule == Scenario::ReconnectWithin {
                    WITHIN_GRACE_WAIT
                } else {
                    AFTER_GRACE_WAIT
                };
                tokio::time::sleep(delay).await;
                let ticket = read_reconnect_ticket().await?;
                let cert = std::env::var(CERT_ENV).map_err(|_| BotError::MissingCertificate)?;
                bot = Bot::connect_with_cert(args.addr, &ticket, Path::new(&cert)).await?;
                bot.read_until(
                    |m| matches!(m, ServerMessage::Resync { .. }).then_some(()),
                    READ_BOUND,
                    "Resync",
                )
                .await?;
                let bytes = args.input.as_deref().unwrap_or(&[0x01]);
                match bot.send(game_input(bytes)).await {
                    Ok(()) => {}
                    Err(error)
                        if schedule == Scenario::ReconnectAfter
                            && error.code() == Some(ErrorCode::PlayerLeftRound) =>
                    {
                        println!("post-grace input refused: {error}");
                        return Ok(());
                    }
                    Err(error) => return Err(error),
                }
                if schedule == Scenario::ReconnectAfter {
                    let started = tokio::time::Instant::now();
                    loop {
                        let remaining = READ_BOUND.saturating_sub(started.elapsed());
                        if remaining.is_zero() {
                            return Err(BotError::Timeout {
                                waiting_for: "PlayerLeftRound after grace expiry",
                                after: READ_BOUND,
                            });
                        }
                        match bot.next_message(remaining).await {
                            Err(error) if error.code() == Some(ErrorCode::PlayerLeftRound) => {
                                println!("post-grace input refused: {error}");
                                return Ok(());
                            }
                            Err(error) => return Err(error),
                            // Broadcasts such as ScoreUpdate and PlayerStatus may
                            // precede the refusal on this connection.
                            Ok(Some(message)) => println!("{message:?}"),
                            Ok(None) => {
                                return Err(BotError::Timeout {
                                    waiting_for: "PlayerLeftRound after grace expiry",
                                    after: READ_BOUND,
                                });
                            }
                        }
                    }
                }
                sent_input = true;
            }
            ServerMessage::RoundScored { .. }
                if args.scenario == Some(Scenario::AbsentAtRoundStart) =>
            {
                // PRS-12/RND-14: the drop lands in the round break, so the next
                // round starts with this seat absent and scores a forfeit.
                let _ = bot.disconnect().await?;
                println!("disconnected during round break");
                return Ok(());
            }
            ServerMessage::RoundStarting { .. } => {
                if let Some(input) = args.input.as_deref() {
                    bot.send(game_input(input)).await?;
                }
                sent_input = true;
                if args.until == Until::Round {
                    return Ok(());
                }
            }
            ServerMessage::MatchFinished { .. } | ServerMessage::LobbyClosed { .. } => {
                return Ok(());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Args, Scenario};

    fn parse(extra: &[&str]) -> Result<Args, String> {
        let base = [
            "--addr",
            "127.0.0.1:1",
            "--ticket",
            "ticket",
            "--join-code",
            "ABC123",
        ];
        Args::parse(
            base.into_iter()
                .chain(extra.iter().copied())
                .map(str::to_owned),
        )
    }

    // TEST: T-PRS-8
    // REQ: PRS-6, PRS-7
    #[test]
    fn t_prs_8_reconnect_modes_require_stdin_ticket() {
        assert!(parse(&["--drop-and-reconnect", "within"]).is_err());
        assert!(parse(&["--drop-and-reconnect", "within", "--reconnect-ticket-stdin"]).is_ok());
        assert!(parse(&["--drop-and-reconnect", "after", "--reconnect-ticket-stdin"]).is_ok());
        assert!(parse(&["--reconnect-ticket-stdin"]).is_err());
    }

    // TEST: T-LOB-13
    // REQ: LOB-17
    #[test]
    fn t_lob_13_leave_flag_is_accepted() {
        assert_eq!(parse(&["--leave"]).unwrap().scenario, Some(Scenario::Leave));
    }

    // TEST: T-PRS-6
    // REQ: PRS-12, RND-14
    #[test]
    fn t_prs_6_absent_flag_is_accepted_for_supplied_multiround_lobby() {
        assert_eq!(
            parse(&["--absent-at-round-start"]).unwrap().scenario,
            Some(Scenario::AbsentAtRoundStart)
        );
    }
}
