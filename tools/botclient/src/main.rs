#![forbid(unsafe_code)]
//! `smg-botclient`: one bot, driven from a shell (T3.7).
//!
//! The binary is the manual face of the `superminigames-botclient` library: it
//! takes a single-use WebSocket ticket that something else minted (SEC-7), joins
//! a queue, a new lobby or an existing one, optionally sends one game action per
//! round, and reports the message trace as it goes. A completed match exits `0`;
//! a refusal, a timeout or an `Error` frame prints one line and exits `1`; bad
//! arguments print the usage and exit `2`.
//!
//! A private lobby's join code is never put on the wire (PRO-15, LOB-3), so
//! `--join-code` needs a code the caller already has.

use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use superminigames_botclient::{Bot, BotError, create_lobby, game_input, join_lobby};
use superminigames_protocol::{ClientMessage, ServerMessage};

/// How long one read may take before the run is called lost (TMR-1).
const READ_BOUND: Duration = Duration::from_secs(30);

/// The round limit `--create-lobby` asks for: one round, so a manual run is quick.
const LOBBY_ROUNDS: u32 = 1;

/// The per-round limit `--create-lobby` asks for, in seconds.
const LOBBY_ROUND_SECS: u64 = 60;

/// The absent-round limit `--create-lobby` asks for (PRS-3).
const LOBBY_ABSENT_LIMIT: u32 = 3;

const USAGE: &str = "usage: smg-botclient --addr <ip:port> --ticket <ticket> \
(--preset <name> | --create-lobby | --join-code <code>) \
[--input-hex <hex>] [--until <queue|lobby|round|match>]";

fn main() -> ExitCode {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("smg-botclient: {message}");
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("smg-botclient: the async runtime could not start: {error}");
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

/// What the caller asked the bot to do.
struct Args {
    /// The gateway's TLS address.
    addr: SocketAddr,
    /// The already-minted single-use ticket (SEC-7).
    ticket: String,
    /// Which way the bot enters a match.
    mode: Mode,
    /// The action sent at every round start, if any (GAM-6).
    input: Option<Vec<u8>>,
    /// The event that ends the run.
    until: Until,
}

/// How a bot reaches a match.
enum Mode {
    /// Join the matchmaking queue for a preset (MAT-2).
    Preset(String),
    /// Create a one-round public lobby and host it (PRO-6).
    CreateLobby,
    /// Join an existing lobby by its code (PRO-20).
    JoinCode(String),
}

/// The event a run stops at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Until {
    /// The first `QueueStatus` (MAT-6).
    Queue,
    /// The first seat in a lobby (PRO-7).
    Lobby,
    /// The first `RoundStarting` (RND-8).
    Round,
    /// `MatchFinished` (FIN-2), the exit run.
    Match,
}

impl Args {
    /// Parse the command line, or say what is wrong with it.
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut addr = None;
        let mut ticket = None;
        let mut mode = None;
        let mut input = None;
        let mut until = Until::Match;
        while let Some(flag) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--addr" => {
                    let text = value()?;
                    addr =
                        Some(text.parse().map_err(|error| {
                            format!("--addr {text} is not an address: {error}")
                        })?);
                }
                "--ticket" => ticket = Some(value()?),
                "--preset" => {
                    set_mode(&mut mode, Mode::Preset(value()?))?;
                }
                "--create-lobby" => set_mode(&mut mode, Mode::CreateLobby)?,
                "--join-code" => {
                    set_mode(&mut mode, Mode::JoinCode(value()?))?;
                }
                "--input-hex" => input = Some(hex(&value()?)?),
                "--until" => {
                    let text = value()?;
                    until = match text.as_str() {
                        "queue" => Until::Queue,
                        "lobby" => Until::Lobby,
                        "round" => Until::Round,
                        "match" => Until::Match,
                        other => {
                            return Err(format!(
                                "--until {other} is not one of queue, lobby, round, match"
                            ));
                        }
                    };
                }
                other => return Err(format!("{other} is not a flag this tool knows")),
            }
        }
        Ok(Self {
            addr: addr.ok_or("--addr is required")?,
            ticket: ticket.ok_or("--ticket is required")?,
            mode: mode.ok_or("one of --preset, --create-lobby or --join-code is required")?,
            input,
            until,
        })
    }
}

/// Accepts one entry mode and refuses a second (PRO-6 has one entry per bot).
fn set_mode(slot: &mut Option<Mode>, mode: Mode) -> Result<(), String> {
    if slot.is_some() {
        return Err("only one of --preset, --create-lobby and --join-code may be given".to_owned());
    }
    *slot = Some(mode);
    Ok(())
}

/// Decode a `--input-hex` value into the bytes a game action carries (GAM-6).
fn hex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err(format!("--input-hex {text} has an odd number of digits"));
    }
    (0..text.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&text[index..index + 2], 16)
                .map_err(|error| format!("--input-hex {text} is not hexadecimal: {error}"))
        })
        .collect()
}

/// Connects, enters a match the way `mode` says, and plays until `until`.
async fn run(args: Args) -> Result<(), BotError> {
    let mut bot = Bot::connect(args.addr, &args.ticket).await?;
    println!("connected to {}", args.addr);

    match &args.mode {
        Mode::Preset(preset) => {
            bot.send(ClientMessage::JoinQueue {
                preset: preset.clone(),
            })
            .await?;
            if args.until == Until::Queue {
                return read_until_queue(&mut bot).await;
            }
            let lobby_id = bot
                .read_until(
                    |message| match message {
                        ServerMessage::MatchFound { lobby_id, .. } => Some(*lobby_id),
                        _ => None,
                    },
                    READ_BOUND,
                    "MatchFound",
                )
                .await?;
            println!("paired into lobby {lobby_id:?}");
            bot.send(ClientMessage::SetReady { ready: true }).await?;
        }
        Mode::CreateLobby => {
            bot.send(create_lobby(
                LOBBY_ROUNDS,
                LOBBY_ROUND_SECS,
                LOBBY_ABSENT_LIMIT,
            ))
            .await?;
            let lobby_id = bot
                .read_until(
                    |message| match message {
                        ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 1 => {
                            Some(snapshot.lobby_id)
                        }
                        _ => None,
                    },
                    READ_BOUND,
                    "the lobby's first snapshot",
                )
                .await?;
            println!("created lobby {lobby_id:?}");
            if args.until == Until::Lobby {
                return Ok(());
            }
            bot.send(ClientMessage::SetReady { ready: true }).await?;
            // LOB-13: only the host may start, and only once a partner is seated
            // and ready; the wait is bounded so a lone run says so instead of
            // hanging.
            bot.read_until(
                |message| match message {
                    ServerMessage::LobbyState { snapshot }
                        if snapshot.seats.len() == 2
                            && snapshot.seats.iter().all(|seat| seat.ready) =>
                    {
                        Some(())
                    }
                    _ => None,
                },
                READ_BOUND,
                "a ready partner in the lobby",
            )
            .await?;
            bot.send(ClientMessage::StartMatch).await?;
        }
        Mode::JoinCode(code) => {
            bot.send(join_lobby(code)?).await?;
            bot.read_until(
                |message| match message {
                    ServerMessage::LobbyState { .. } => Some(()),
                    _ => None,
                },
                READ_BOUND,
                "the lobby's snapshot",
            )
            .await?;
            if args.until == Until::Lobby {
                return Ok(());
            }
            bot.send(ClientMessage::SetReady { ready: true }).await?;
        }
    }

    play(&mut bot, args.input.as_deref(), args.until).await
}

/// Reads the first queue status and stops (MAT-6).
async fn read_until_queue(bot: &mut Bot) -> Result<(), BotError> {
    let waited = bot
        .read_until(
            |message| match message {
                ServerMessage::QueueStatus { waited_secs, .. } => Some(*waited_secs),
                _ => None,
            },
            READ_BOUND,
            "the queue status",
        )
        .await?;
    println!("queued, waited {waited}s");
    Ok(())
}

/// Plays rounds until `until` is reached, sending `input` at every round start.
async fn play(bot: &mut Bot, input: Option<&[u8]>, until: Until) -> Result<(), BotError> {
    let mut sent: u32 = 0;
    loop {
        let message = bot
            .next_message(READ_BOUND)
            .await?
            .ok_or(BotError::Timeout {
                waiting_for: "the next message",
                after: READ_BOUND,
            })?;
        match &message {
            ServerMessage::RoundStarting {
                round_index,
                game_id,
                time_limit_secs,
                ..
            } => {
                println!(
                    "round {round_index} started: {game_id} ({time_limit_secs}s limit), \
                     input #{sent}"
                );
                if let Some(bytes) = input {
                    bot.send(game_input(bytes)).await?;
                    sent += 1;
                }
                if until == Until::Round {
                    return Ok(());
                }
            }
            ServerMessage::MatchFinished { ranking } => {
                println!("match finished: {ranking:?}");
                return Ok(());
            }
            ServerMessage::LobbyClosed { reason } => {
                println!("lobby closed: {reason:?}");
                return Ok(());
            }
            ServerMessage::Error { code, message } => {
                println!("server error {code:?}: {message}");
            }
            other => println!("{other:?}"),
        }
    }
}
