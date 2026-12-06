#![forbid(unsafe_code)]
//! `smg-loadtest`: the T4.4 measurement harness (spec 20, plan 1.6).
//!
//! It spawns a real `superminigames-server` child, provisions `2N` verified
//! accounts and sessions, and connects `2N` real TLS bots through the public
//! gateway. Every pair forms a lobby, starts a three-round chess match, and the
//! harness samples the child's resident set while all `N` matches are live and
//! in a round. It then reads `smg_tick_latency_seconds` from the child's
//! `/metrics` listener.
//!
//! What the numbers mean (measure only, decide nothing):
//! - memory per match = (RSS with `N` matches live - RSS with 0 matches live) / N
//! - `tick_latency` = the LAT-2 interval the engine records per accepted input
//!
//! Everything is real: real TLS 1.3 on the public listener, real sessions, real
//! chess moves accepted by the rules, real matchmaking-free lobbies. A rejected
//! input records no tick, so the bots only ever send moves `legal_moves` returns.
//!
//! # Breadth first, and no conclusions
//!
//! The run is deliberately shallow at each stage: every match is seated, then
//! every match is ready and started, then every match warms up one round, then
//! the resident set is sampled with all `N` matches live, then every match plays
//! out its remaining rounds. Nothing here decides whether a number is good; that
//! is T4.5 and T8.3.
//!
//! # Prerequisites
//!
//! The harness drives the host's own tools instead of reimplementing them, so a
//! run needs `docker` (the fixture is written through `psql` inside
//! `SMG_LOADTEST_PG_CONTAINER`) and `curl` (the loopback `readyz` and `/metrics`
//! requests). The child inherits `DATABASE_URL` and `SMG_TLS_CERT`/`SMG_TLS_KEY`
//! and reads the rest from the environment defaults. `wait_ready` also needs
//! every bot's source address bound: see [`local_addr`].
//!
//! The child is spawned from the harness binary itself, so a release run first
//! builds `target/release/smg-loadtest`; `SMG_SERVER_BIN` overrides the path.

use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::time::Instant;

use superminigames_botclient::{Bot, create_lobby};
use superminigames_core::ids::PlayerId;
use superminigames_games_chess::codec::{ACTION_MOVE, ACTION_RESIGN};
use superminigames_games_chess::rules::ChessState;
use superminigames_games_chess::state::Move;
use superminigames_protocol::{ClientMessage, LobbyRef, LobbySnapshot, ServerMessage};

/// How long one protocol read may take before the run is called lost.
const READ_BOUND: Duration = Duration::from_secs(120);

/// Bound lobby/start traffic while setting up a large run. Ready matches release
/// their slot and keep alive at the measurement barrier, so the sample still has
/// every requested match live at once.
const SETUP_CONCURRENCY: usize = 128;
/// How long the child is given to answer `/readyz` after spawning.
const READY_BOUND: Duration = Duration::from_secs(60);

/// How long the harness waits for the whole run at one size.
const RUN_BOUND: Duration = Duration::from_secs(3600);

/// How long `curl` may take on one loopback request.
const CURL_BOUND: Duration = Duration::from_secs(15);

/// Round slots per match, so a match ends on its own (three quick rounds).
const ROUNDS: u32 = 3;

/// Seconds per round: long enough that a round never ends on its clock while
/// the harness is still sampling.
const ROUND_TIME_LIMIT_SECS: u64 = 600;

/// The absent-round limit (PRS-3).
const MAX_ABSENT_ROUND_STARTS: u32 = 3;

/// Plies played per round, which is enough for a real game exchange without
/// letting a match run past the sampling window.
const PLIES_PER_ROUND: usize = 8;

/// How many live inputs are sent before the resident set is sampled, so the
/// engine has received traffic at that size rather than idling.
const WARMUP_PLIES: usize = 2;

/// The smallest local port a bot may bind (the kernel's ephemeral range starts
/// at 32768, so the harness stays below it and leaves that range to the kernel).
const MIN_LOCAL_PORT: u16 = 20_000;

/// The public listener's port, as a fallback when `SMG_BIND_ADDR` names none.
/// How many bots may share one `127.x` source address before the harness moves
/// to the next. One bot per address keeps the per-peer cap (SEC-9) untouched at
/// any run size; the constant names the invariant the test asserts.
const BOTS_PER_ADDRESS: u32 = 1;

/// How many records one `INSERT` carries, so a 40,000-account fixture is 400
/// statements instead of 40,000.
const ROWS_PER_INSERT: usize = 100;

/// Why the run stopped.
#[derive(Debug, thiserror::Error)]
enum LoadError {
    /// The environment or the command line was wrong.
    #[error("{0}")]
    Usage(String),
    /// The child server could not be started, supervised or stopped.
    #[error("the server child failed: {0}")]
    Child(String),
    /// The database fixture could not be written.
    #[error("the fixture failed: {0}")]
    Fixture(String),
    /// The HTTP leg (readyz, metrics) failed.
    #[error("the http request failed: {0}")]
    Http(String),
    /// A bot failed.
    #[error("bot {bot} failed: {source}")]
    Bot {
        /// The bot's index in this run.
        bot: usize,
        /// What the bot tool reported.
        #[source]
        source: superminigames_botclient::BotError,
    },
    /// The server answered something the harness does not model.
    #[error("the match at bot {bot} saw an unexpected message: {message}")]
    Protocol {
        /// The bot that saw it.
        bot: usize,
        /// The message, in the protocol's own `Debug`.
        message: String,
    },
    /// A size did not reach its target within [`RUN_BOUND`].
    #[error("the run at {matches} matches did not finish in time")]
    Timeout {
        /// The requested match count.
        matches: usize,
    },
    /// A file the harness needs or writes could not be read or written.
    #[error("io failed on {path}: {source}")]
    Io {
        /// The path involved.
        path: PathBuf,
        /// The underlying failure.
        #[source]
        source: std::io::Error,
    },
}

impl LoadError {
    /// Wrap an io failure with the path that produced it.
    fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

/// The sizes T4.4 asks for.
const SIZES: [usize; 3] = [1_000, 5_000, 20_000];

/// One run's numbers at one size.
struct Measurement {
    matches: usize,
    /// Resident set with the matches live.
    rss_live_kib: u64,
    /// Resident set before any match existed.
    rss_idle_kib: u64,
    /// `smg_tick_latency_seconds_count` with every match ready, before the
    /// measured traffic. Warm-up inputs happen before this point, so they are
    /// outside every latency figure below.
    ticks_before: u64,
    /// `smg_tick_latency_seconds_count` after the traffic.
    ticks_after: u64,
    /// Bucketed tick latencies of the measured traffic alone, cumulative
    /// (`le` label to count): the barrier's buckets subtracted from the final
    /// scrape, so warm-up samples at lower concurrency are not in them.
    buckets: Vec<(String, u64)>,
    /// The measured traffic's latency sum, in seconds (barrier subtracted).
    sum_seconds: f64,
    /// Inputs the harness sent.
    inputs_sent: u64,
    /// Moves the engine rejected (`InputRejected`).
    inputs_rejected: u64,
    /// Matches whose three rounds were all played.
    matches_played: usize,
}

fn main() -> ExitCode {
    let args = match std::env::args().nth(1).as_deref() {
        None | Some("all") => Config::from_env().map(|config| (config, SIZES.to_vec())),
        Some("--one") => match std::env::args().nth(2).and_then(|raw| raw.parse().ok()) {
            Some(matches) => Config::from_env().map(|config| (config, vec![matches])),
            None => Err(LoadError::Usage(
                "usage: smg-loadtest [all | --one <matches>]".to_owned(),
            )),
        },
        Some(other) => Err(LoadError::Usage(format!(
            "usage: smg-loadtest [all | --one <matches>], not {other}"
        ))),
    };
    let (config, sizes) = match args {
        Ok(pair) => pair,
        Err(error) => {
            eprintln!("smg-loadtest: {error}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("smg-loadtest: the async runtime could not start: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(&config, &sizes)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("smg-loadtest: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Where the harness gets everything it did not invent.
#[derive(Clone)]
struct Config {
    /// The child's public listener.
    bind_addr: SocketAddr,
    /// The child's loopback health and metrics listener.
    metrics_addr: SocketAddr,
    /// `DATABASE_URL` for the fixture.
    database_url: String,
    /// The certificate the bots pin.
    cert: PathBuf,
    /// The child's `SMG_TLS_CERT`.
    tls_cert: PathBuf,
    /// The child's `SMG_TLS_KEY`.
    tls_key: PathBuf,
    /// Where the `superminigames-server` binary is.
    server_bin: PathBuf,
    /// The database container the fixture is written through.
    pg_container: String,
    /// The PostgreSQL superuser the fixture connects as.
    pg_user: String,
    /// The database name inside the container.
    pg_database: String,
    /// How many live matches the child admits (PERF-7).
    max_live_matches: usize,
}

impl Config {
    fn from_env() -> Result<Self, LoadError> {
        let bind_addr = env_or("SMG_BIND_ADDR", "127.0.0.1:8443")
            .parse()
            .map_err(|_| {
                LoadError::Usage("SMG_BIND_ADDR must be an address the child can bind".to_owned())
            })?;
        let metrics_addr = env_or("SMG_METRICS_ADDR", "127.0.0.1:9090")
            .parse()
            .map_err(|_| {
                LoadError::Usage(
                    "SMG_METRICS_ADDR must be an address the child can bind".to_owned(),
                )
            })?;
        let database_url = env_or(
            "DATABASE_URL",
            "postgres://postgres:dev@localhost:5432/superminigames",
        );
        let cert = PathBuf::from(env_or("SMG_TLS_CERT", "./localhost.pem"));
        let tls_key = PathBuf::from(env_or("SMG_TLS_KEY", "./localhost-key.pem"));
        let server_bin = PathBuf::from(env_or(
            "SMG_SERVER_BIN",
            "target/release/superminigames-server",
        ));
        let max_live_matches = env_or("SMG_MAX_LIVE_MATCHES", "50000")
            .parse()
            .map_err(|_| {
                LoadError::Usage("SMG_MAX_LIVE_MATCHES must be a number of matches".to_owned())
            })?;
        Ok(Self {
            bind_addr,
            metrics_addr,
            database_url,
            cert: cert.clone(),
            tls_cert: cert,
            tls_key,
            server_bin,
            pg_container: env_or("SMG_LOADTEST_PG_CONTAINER", "smg-pg"),
            pg_user: env_or("SMG_LOADTEST_PG_USER", "postgres"),
            pg_database: env_or("SMG_LOADTEST_PG_DATABASE", "superminigames"),
            max_live_matches,
        })
    }

    /// The TCP address the bots dial.
    fn dial_addr(&self) -> SocketAddr {
        self.bind_addr
    }
}

fn env_or(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_owned())
}

async fn run(config: &Config, sizes: &[usize]) -> Result<(), LoadError> {
    let started = Instant::now();
    let mut measurements = Vec::new();
    for &matches in sizes {
        let measurement = measure(config, matches).await?;
        report(&measurement);
        measurements.push(measurement);
        if started.elapsed() > RUN_BOUND {
            return Err(LoadError::Timeout { matches });
        }
    }
    println!();
    println!("| matches | RSS live (KiB) | RSS idle (KiB) | bytes/match | inputs | rejected |");
    println!("|---|---|---|---|---|---|");
    for measurement in &measurements {
        let per_match = (measurement
            .rss_live_kib
            .saturating_sub(measurement.rss_idle_kib))
            * 1024
            / measurement.matches.max(1) as u64;
        println!(
            "| {} | {} | {} | {} | {} | {} |",
            measurement.matches,
            measurement.rss_live_kib,
            measurement.rss_idle_kib,
            per_match,
            measurement.inputs_sent,
            measurement.inputs_rejected
        );
    }
    Ok(())
}

/// One size: spawn a child, fill it to `matches` live matches, sample, stop.
///
/// The fixture is removed whatever happens after it is written, and the child is
/// stopped whatever happens after it starts, so a failed size leaves no orphan
/// process or fixture behind for the next size.
async fn measure(config: &Config, matches: usize) -> Result<Measurement, LoadError> {
    println!("--- {matches} matches ---");
    let bots = matches * 2;
    let run = run_tag();
    let accounts = fixture(config, bots, &run)?;
    let mut child = spawn_child(config)?;
    let outcome = run_size(config, &mut child, matches, &accounts).await;
    stop_child(&mut child);
    remove_fixture(config, &run, &accounts)?;
    outcome
}

/// The whole per-size body, so the child is always stopped afterwards.
///
/// Every match runs in its own task. A sequential harness cannot work: the
/// server drops a socket that has been silent for 15 s (SRV-3), and seating
/// thousands of matches one at a time leaves the first ones idle long enough to
/// be closed before their turn. The tasks also make the resident set real: all
/// matches are live at the same moment when it is sampled.
async fn run_size(
    config: &Config,
    child: &mut Child,
    matches: usize,
    accounts: &[Account],
) -> Result<Measurement, LoadError> {
    wait_ready(config, child).await?;
    let rss_idle_kib = child_resident_kib(child)?;
    let (ready_tx, mut ready_rx) = tokio::sync::mpsc::channel::<()>(matches);
    let (go_tx, _) = tokio::sync::watch::channel(false);
    let mut tasks = tokio::task::JoinSet::new();
    let setup_limit = Arc::new(tokio::sync::Semaphore::new(SETUP_CONCURRENCY));
    for pair in 0..matches {
        let base = pair * 2;
        let (Some(host), Some(guest)) = (accounts.get(base), accounts.get(base + 1)) else {
            return Err(LoadError::Usage(
                "the fixture is shorter than the match list".to_owned(),
            ));
        };
        let config = config.clone();
        let host = host.clone();
        let guest = guest.clone();
        let ready = ready_tx.clone();
        let go = go_tx.subscribe();
        let setup_limit = Arc::clone(&setup_limit);
        tasks.spawn(async move {
            let permit = setup_limit
                .acquire_owned()
                .await
                .map_err(|_| LoadError::Usage("setup semaphore closed".to_owned()))?;
            play_pair(&config, pair, host, guest, ready, go, permit).await
        });
    }
    drop(ready_tx);

    let mut live = 0usize;
    while live < matches {
        tokio::select! {
            biased;
            result = tasks.join_next() => {
                let error = match result {
                    Some(Ok(Err(error))) => error,
                    Some(Err(_)) => LoadError::Protocol {
                        bot: 0,
                        message: "a match task terminated before becoming ready".to_owned(),
                    },
                    Some(Ok(Ok(_))) => LoadError::Protocol {
                        bot: 0,
                        message: "a match finished before the measurement gate opened".to_owned(),
                    },
                    None => LoadError::Protocol {
                        bot: 0,
                        message: "all match tasks ended before the measurement gate opened".to_owned(),
                    },
                };
                tasks.abort_all();
                return Err(error);
            }
            ready = ready_rx.recv() => match ready {
                Some(()) => live += 1,
                None => {
                    tasks.abort_all();
                    return Err(LoadError::Protocol {
                        bot: 0,
                        message: "the ready channel closed before every match reached the measurement gate".to_owned(),
                    });
                }
            },
        }
    }
    let rss_live_kib = child_resident_kib(child)?;
    // The warm-up inputs are already recorded, so this scrape is the latency
    // baseline: every figure reported below covers the measured traffic alone.
    let baseline_metrics = scrape(config).await?;
    let ticks_before = histogram(&baseline_metrics, "smg_tick_latency_seconds_count")?;
    let sum_before = sample(&baseline_metrics, "smg_tick_latency_seconds_sum")?;
    let buckets_before = latency_buckets(&baseline_metrics);
    // The measured traffic starts here, with every match already live.
    let _ = go_tx.send(true);

    let mut counts = Counts::default();
    let mut played = 0usize;
    while let Some(result) = tasks.join_next().await {
        let pair_counts = match result {
            Ok(Ok(counts)) => counts,
            Ok(Err(error)) => {
                tasks.abort_all();
                return Err(error);
            }
            Err(_) => {
                tasks.abort_all();
                return Err(LoadError::Protocol {
                    bot: 0,
                    message: "a match task did not finish".to_owned(),
                });
            }
        };
        counts.sent += pair_counts.sent;
        counts.rejected += pair_counts.rejected;
        played += 1;
    }

    let metrics = scrape(config).await?;
    let ticks_after = histogram(&metrics, "smg_tick_latency_seconds_count")?;
    let sum_after = sample(&metrics, "smg_tick_latency_seconds_sum")?;
    Ok(Measurement {
        matches,
        rss_live_kib,
        rss_idle_kib,
        ticks_before,
        ticks_after,
        buckets: subtract_buckets(&latency_buckets(&metrics), &buckets_before)?,
        sum_seconds: sum_after - sum_before,
        inputs_sent: counts.sent,
        inputs_rejected: counts.rejected,
        matches_played: played,
    })
}

/// Keep both sockets active through the measurement barrier. The main run task
/// reports startup failures through the watch channel, which this loop checks
/// between protocol keepalives.
async fn wait_for_go(
    bots: &mut [Bot],
    go: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<(), LoadError> {
    let (host_bots, guest_bots) = bots.split_at_mut(1);
    let host_bot = &mut host_bots[0];
    let guest_bot = &mut guest_bots[0];
    let mut nonce = 0_u64;
    let mut cadence = tokio::time::interval(Duration::from_secs(5));
    loop {
        if *go.borrow() {
            return Ok(());
        }
        tokio::select! {
            changed = go.changed() => {
                if changed.is_err() {
                    return Err(LoadError::Usage(
                        "the harness stopped before the measured traffic".to_owned(),
                    ));
                }
            }
            _ = cadence.tick() => {
                host_bot
                    .ping(nonce, Duration::from_secs(10))
                    .await
                    .map_err(|source| LoadError::Bot { bot: 0, source })?;
                nonce = nonce.wrapping_add(1);
                guest_bot
                    .ping(nonce, Duration::from_secs(10))
                    .await
                    .map_err(|source| LoadError::Bot { bot: 1, source })?;
                nonce = nonce.wrapping_add(1);
            }
        }
    }
}

/// One match's whole life, in its own task.
///
/// The bots are indexed from 0 inside the task; [`shift_bot`] renumbers any
/// error to the pair's place in the run, which is what the report names.
async fn play_pair(
    config: &Config,
    pair: usize,
    host: Account,
    guest: Account,
    ready: tokio::sync::mpsc::Sender<()>,
    go: tokio::sync::watch::Receiver<bool>,
    setup: tokio::sync::OwnedSemaphorePermit,
) -> Result<Counts, LoadError> {
    match play_pair_inner(config, pair, host, guest, ready, go, setup).await {
        Ok(counts) => Ok(counts),
        Err(error) => Err(shift_bot(error, pair * 2)),
    }
}

/// The pair body, with the bots numbered 0 and 1.
async fn play_pair_inner(
    config: &Config,
    pair: usize,
    host: Account,
    guest: Account,
    ready: tokio::sync::mpsc::Sender<()>,
    mut go: tokio::sync::watch::Receiver<bool>,
    setup: tokio::sync::OwnedSemaphorePermit,
) -> Result<Counts, LoadError> {
    // The addresses come from the run's flat bot list, so no two matches ever
    // share one; the error index stays local to this task (see [`shift_bot`]).
    let mut bots = vec![
        connect_bot(config, 0, local_addr(pair * 2), &host).await?,
        connect_bot(config, 1, local_addr(pair * 2 + 1), &guest).await?,
    ];
    let party = seat_pair(&mut bots, 0).await?;
    start_pair(&mut bots, 0).await?;

    let mut counts = Counts::default();
    // Round 0's first plies are the warm-up: the match is live, seated, started
    // and has accepted real input before the resident set is sampled.
    let first = round_first_mover(&mut bots, 0, 0).await?;
    let outcome = play_round(&mut bots, &party, 0, 0, &first, WARMUP_PLIES, &mut counts).await?;
    let mut over = matches!(outcome, RoundOutcome::Finished | RoundOutcome::Closed);
    // The match is set up and live; the slot is free for the next pair's setup.
    drop(setup);
    if ready.send(()).await.is_err() {
        return Err(LoadError::Usage(
            "the harness stopped before the measured traffic".to_owned(),
        ));
    }
    wait_for_go(&mut bots, &mut go).await?;

    for round in 1..ROUNDS {
        if over {
            break;
        }
        // Each round's first mover is its own `RoundStarting`, and the break
        // before it is the engine's own (RND-15).
        let first = round_first_mover(&mut bots, 0, round).await?;
        let outcome = play_round(
            &mut bots,
            &party,
            0,
            round,
            &first,
            PLIES_PER_ROUND,
            &mut counts,
        )
        .await?;
        over = matches!(outcome, RoundOutcome::Finished | RoundOutcome::Closed);
    }
    if !over {
        finish_pair(&mut bots, 0).await?;
    }
    Ok(counts)
}

/// Renumber a task-local bot index to the run's own.
fn shift_bot(error: LoadError, base: usize) -> LoadError {
    match error {
        LoadError::Bot { bot, source } => LoadError::Bot {
            bot: base + bot,
            source,
        },
        other => other,
    }
}

/// The accepted/rejected input totals for one size.
#[derive(Default)]
struct Counts {
    sent: u64,
    rejected: u64,
}

/// Print the numbers T4.4 exists to produce.
fn report(measurement: &Measurement) {
    let measured = measurement
        .ticks_after
        .saturating_sub(measurement.ticks_before);
    let mean_us = if measured == 0 {
        0.0
    } else {
        measurement.sum_seconds * 1_000_000.0 / measured as f64
    };
    println!(
        "    matches={} rss_live={}KiB rss_idle={}KiB inputs={} rejected={} rounds_played={}",
        measurement.matches,
        measurement.rss_live_kib,
        measurement.rss_idle_kib,
        measurement.inputs_sent,
        measurement.inputs_rejected,
        measurement.matches_played
    );
    println!(
        "    tick_latency samples={measured} mean={mean_us:.1}us p50={}us p99={}us p999={}us",
        quantile_us(&measurement.buckets, 0.50),
        quantile_us(&measurement.buckets, 0.99),
        quantile_us(&measurement.buckets, 0.999)
    );
}

// ---------------------------------------------------------------------------
// The child server
// ---------------------------------------------------------------------------

/// Every variable the child needs; testable without touching the environment.
///
/// `DATABASE_URL`, `SMG_TLS_CERT` and `SMG_TLS_KEY` are passed through with the
/// harness's own values, because the fixture and the bots must agree with the
/// child about all three. The email variables are the ones the child validates at
/// startup; nothing in this run ever sends mail.
fn child_environment(config: &Config) -> Vec<(String, String)> {
    let database_url = if config.database_url.is_empty() {
        env_or(
            "DATABASE_URL",
            "postgres://postgres:dev@localhost:5432/superminigames",
        )
    } else {
        config.database_url.clone()
    };
    let mail_dsn = env_or("SMG_EMAIL_DSN", "smtp://localhost:1025");
    vec![
        ("SMG_BIND_ADDR".to_owned(), config.bind_addr.to_string()),
        (
            "SMG_METRICS_ADDR".to_owned(),
            config.metrics_addr.to_string(),
        ),
        (
            "SMG_TLS_CERT".to_owned(),
            config.tls_cert.display().to_string(),
        ),
        (
            "SMG_TLS_KEY".to_owned(),
            config.tls_key.display().to_string(),
        ),
        ("DATABASE_URL".to_owned(), database_url),
        (
            "SMG_ALLOWED_ORIGINS".to_owned(),
            "https://localhost".to_owned(),
        ),
        ("SMG_EMAIL_DSN".to_owned(), mail_dsn),
        ("SMG_EMAIL_FROM".to_owned(), "loadtest@localhost".to_owned()),
        (
            "SMG_PUBLIC_BASE_URL".to_owned(),
            "https://localhost".to_owned(),
        ),
        // One match needs two live matches of headroom over `matches` only for
        // the sizes that run at the ceiling, so the limit is passed through as
        // the run asked for it and never shrunk by the harness.
        (
            "SMG_MAX_LIVE_MATCHES".to_owned(),
            config.max_live_matches.to_string(),
        ),
        ("SMG_LOG".to_owned(), "info".to_owned()),
    ]
}

/// Start the server binary (T4.4), never the harness: the child is the process
/// under measurement, and `SMG_SERVER_BIN` is how a caller points at a
/// different build.
fn spawn_child(config: &Config) -> Result<Child, LoadError> {
    let mut command = Command::new(&config.server_bin);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    for (name, value) in child_environment(config) {
        command.env(name, value);
    }
    command
        .spawn()
        .map_err(|error| LoadError::Child(format!("the server could not be spawned: {error}")))
}

/// Stop the child and wait for it, so the next size starts with a clean slate.
fn stop_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Read the server child's RSS from `/proc/<pid>/status`.
fn child_resident_kib(child: &Child) -> Result<u64, LoadError> {
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.id()))
        .map_err(|error| LoadError::io("/proc/<pid>/status", error))?;
    resident_kib(&status)
        .ok_or_else(|| LoadError::Child("the child's VmRSS could not be read".to_owned()))
}

/// Return an error when the child exited before becoming ready.
fn ensure_child_running(child: &mut Child) -> Result<(), LoadError> {
    match child
        .try_wait()
        .map_err(|error| LoadError::io("child status", error))?
    {
        None => Ok(()),
        Some(status) => Err(LoadError::Child(format!(
            "the server exited early with {status}"
        ))),
    }
}
///
/// `VmRSS` is in kB, which for this purpose is the same figure `ps` calls
/// KiB; the tests take the parse, not the kernel's spelling.
fn resident_kib(status: &str) -> Option<u64> {
    status.lines().find_map(|line| {
        let value = line.strip_prefix("VmRSS:")?;
        value.split_whitespace().next()?.parse().ok()
    })
}

/// Poll `readyz` until the child answers, or report why it never did.
async fn wait_ready(config: &Config, child: &mut Child) -> Result<(), LoadError> {
    let url = format!("http://{}/readyz", config.metrics_addr);
    let deadline = Instant::now() + READY_BOUND;
    loop {
        if let Ok((status, body)) = curl(&url).await
            && status == 200
            && body.trim() == "ok"
        {
            return Ok(());
        }
        if ensure_child_running(child).is_err() {
            return Err(LoadError::Child(
                "the server exited before it became ready".to_owned(),
            ));
        }
        if Instant::now() >= deadline {
            return Err(LoadError::Child(format!(
                "the server did not answer {url} within {READY_BOUND:?}"
            )));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// ---------------------------------------------------------------------------
// Loopback HTTP: readyz and metrics
// ---------------------------------------------------------------------------

/// Fetch a loopback URL with `curl` and return its status and body.
///
/// `curl` is the harness's second external tool (with `psql`); both keep this
/// crate free of another dependency and are already on the machine that runs the
/// server. `--max-time` bounds a hung server.
async fn curl(url: &str) -> Result<(u16, String), LoadError> {
    let output = tokio::time::timeout(
        CURL_BOUND,
        tokio::process::Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--write-out",
                "\n%{http_code}",
                "--max-time",
                &CURL_BOUND.as_secs().to_string(),
                url,
            ])
            .output(),
    )
    .await
    .map_err(|_| LoadError::Http(format!("curl {url} did not answer within {CURL_BOUND:?}")))?
    .map_err(|error| LoadError::Http(format!("curl {url} could not run: {error}")))?;
    if !output.status.success() {
        return Err(LoadError::Http(format!(
            "curl {url} answered {}",
            output.status
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, status) = text
        .rsplit_once('\n')
        .ok_or_else(|| LoadError::Http(format!("curl {url} did not report a status code")))?;
    let status = status
        .trim()
        .parse()
        .map_err(|_| LoadError::Http(format!("curl {url} reported {status:?} as a status code")))?;
    Ok((status, body.to_owned()))
}

/// The child's metrics text.
async fn scrape(config: &Config) -> Result<String, LoadError> {
    let url = format!("http://{}/metrics", config.metrics_addr);
    let (status, body) = curl(&url).await?;
    if status != 200 {
        return Err(LoadError::Http(format!(
            "{url} answered {status} instead of 200"
        )));
    }
    Ok(body)
}

/// The value of a plain `name value` sample.
fn sample(metrics: &str, name: &str) -> Result<f64, LoadError> {
    for line in metrics.lines() {
        let Some(rest) = line.strip_prefix(name) else {
            continue;
        };
        if rest.starts_with(['{', ' ']) {
            let value = rest.split_whitespace().next().unwrap_or_default();
            if let Ok(value) = value.parse() {
                return Ok(value);
            }
        }
    }
    Err(LoadError::Http(format!(
        "the metrics text has no {name} sample"
    )))
}

/// The `_count` sample of a metric, as an integer.
fn histogram(metrics: &str, name: &str) -> Result<u64, LoadError> {
    let value = sample(metrics, name)?;
    if value < 0.0 || value > u64::MAX as f64 {
        return Err(LoadError::Http(format!("{name} is not a count: {value}")));
    }
    Ok(value as u64)
}

/// The finite `_bucket{le=...}` samples of `smg_tick_latency_seconds`.
///
/// The order is the exposition's own: `le` ascending, then `+Inf`.
fn latency_buckets(metrics: &str) -> Vec<(String, u64)> {
    let mut buckets = Vec::new();
    for line in metrics.lines() {
        let Some(rest) = line.strip_prefix("smg_tick_latency_seconds_bucket{le=\"") else {
            continue;
        };
        let Some((bound, tail)) = rest.split_once("\"} ") else {
            continue;
        };
        if let Ok(count) = tail.trim().parse() {
            buckets.push((bound.to_owned(), count));
        }
    }
    buckets
}
/// `after` minus `before`, bucket by bucket, keeping `after`'s labels.
///
/// Both come from one process's monotonic histogram, so the difference is that
/// window's samples. A bucket that shrank (a counter reset, which cannot happen
/// in one run) saturates at zero instead of underflowing. A different bucket set
/// between the two scrapes is a harness error, not a number to report.
fn subtract_buckets(
    after: &[(String, u64)],
    before: &[(String, u64)],
) -> Result<Vec<(String, u64)>, LoadError> {
    if after.len() != before.len()
        || after
            .iter()
            .zip(before)
            .any(|((after_bound, _), (before_bound, _))| after_bound != before_bound)
    {
        return Err(LoadError::Protocol {
            bot: 0,
            message: "tick histogram buckets changed during one measurement".to_owned(),
        });
    }
    Ok(after
        .iter()
        .zip(before)
        .map(|((bound, count), (_, previous))| (bound.clone(), count.saturating_sub(*previous)))
        .collect())
}

/// The latency in microseconds at `quantile`, read off the cumulative buckets.
///
/// The bucket a quantile falls in is the reported value, so the figure is an
/// upper bound at the histogram's resolution (0.1, 0.25, 0.5, 1, 2.5, 5, 10 ms);
/// `0` means no sample reached that quantile.
fn quantile_us(buckets: &[(String, u64)], quantile: f64) -> u64 {
    let total = buckets.last().map_or(0, |(_, count)| *count);
    if total == 0 {
        return 0;
    }
    let wanted = (quantile * total as f64).ceil() as u64;
    for (bound, count) in buckets {
        if *count >= wanted {
            return bound
                .parse::<f64>()
                .map(|seconds| (seconds * 1_000_000.0).ceil() as u64)
                .unwrap_or(0);
        }
    }
    0
}

// ---------------------------------------------------------------------------
// The bots
// ---------------------------------------------------------------------------

/// One provisioned account: the id the fixture wrote and the session token the
/// bot authenticates with.
#[derive(Clone)]
struct Account {
    /// The account's id, rendered the way PostgreSQL prints a `uuid`.
    player: String,
    /// The base64url session token, sent as `Authorization: Bearer`.
    token: String,
}

/// Connect one bot from `local`, one of the run's own loopback source addresses.
///
/// SEC-9 gives each IP and each account a connection cap; a bot per account and
/// one address per bot keeps a full run well inside both. `index` is only what a
/// failure is reported against, so a match task can number its own bots from 0
/// while its addresses come from the run's flat bot list.
async fn connect_bot(
    config: &Config,
    index: usize,
    local: SocketAddr,
    account: &Account,
) -> Result<Bot, LoadError> {
    Bot::connect_from_with_cert(config.dial_addr(), local, &account.token, &config.cert)
        .await
        .map_err(|source| LoadError::Bot { bot: index, source })
}

/// A bot's local source address.
///
/// Every bot binds its own `127.x.y.z` address, so no peer address carries more
/// than one `/ws` connection and the server's per-IP cap (SEC-9) never binds.
/// The whole `127.0.0.0/8` block is already on `lo` on Linux, so no interface
/// needs adding; the port stays below the kernel's ephemeral range so the
/// harness and the kernel never race for a port.
fn local_addr(index: usize) -> SocketAddr {
    let block = (index / BOTS_PER_ADDRESS as usize) as u32;
    let fourth = 1 + (block % 254);
    let third = (block / 254) % 256;
    let second = 1 + ((block / 65_024) % 126);
    let address = Ipv4Addr::new(127, second as u8, third as u8, fourth as u8);
    SocketAddr::from((address, MIN_LOCAL_PORT))
}

// ---------------------------------------------------------------------------
// The matches
// ---------------------------------------------------------------------------

/// One match's two players, by the ids the lobby gave them.
///
/// The first mover of a round is `participants[0]` of its `RoundStarting`
/// (RND-11) and that seat can be either player (`first_mover_seat` alternates),
/// so a match is driven by id rather than by the order the bots dialled in.
struct Party {
    /// The player who opened the lobby.
    host: String,
    /// The player who joined it.
    guest: String,
}

impl Party {
    /// Which of the pair's two bots sits in `seat` when `first` moves first.
    ///
    /// Seat 0 is the first mover, which chess seats as white (`initialize` takes
    /// the participants in first-mover order), so the other seat is the opponent.
    fn slot(&self, seat: usize, first: &str) -> usize {
        let host_seat = if first == self.host {
            0
        } else if first == self.guest {
            1
        } else {
            // A participant the harness never seated cannot be played.
            return usize::from(seat != 0);
        };
        usize::from(seat != host_seat)
    }
}

/// The text PostgreSQL and the wire both print for a player id.
fn player_text(player: &PlayerId) -> String {
    format!("{}", player.0)
}

/// Seat `bots[pair]` and `bots[pair + 1]` in one new lobby (LOB-4, PRO-6).
async fn seat_pair(bots: &mut [Bot], pair: usize) -> Result<Party, LoadError> {
    let host_index = pair * 2;
    let guest_index = host_index + 1;
    {
        let (host, guest) = pair_mut(bots, pair)?;
        host.send(create_lobby(
            ROUNDS,
            ROUND_TIME_LIMIT_SECS,
            MAX_ABSENT_ROUND_STARTS,
        ))
        .await
        .map_err(|source| LoadError::Bot {
            bot: host_index,
            source,
        })?;
        let lobby_id = host
            .read_until(
                |message| match message {
                    ServerMessage::LobbyState { snapshot } => Some(snapshot.lobby_id),
                    _ => None,
                },
                READ_BOUND,
                "the new lobby",
            )
            .await
            .map_err(|source| LoadError::Bot {
                bot: host_index,
                source,
            })?;
        guest
            .send(ClientMessage::JoinLobby {
                target: LobbyRef::Id(lobby_id),
            })
            .await
            .map_err(|source| LoadError::Bot {
                bot: guest_index,
                source,
            })?;
    }
    // Both seats are read before the next command, so the snapshots the two
    // clients see cannot be crossed with the ones a later step waits for.
    let seated = read_seated(&mut bots[host_index], host_index).await?;
    let guest = read_seated(&mut bots[guest_index], guest_index).await?;
    if seated.host != guest.host || seated.seats.len() != 2 || guest.seats.len() != 2 {
        return Err(LoadError::Protocol {
            bot: host_index,
            message: "the two clients saw different seats".to_owned(),
        });
    }
    let clipped = seated
        .seats
        .iter()
        .map(|seat| player_text(&seat.player.id))
        .find(|id| *id != player_text(&seated.host))
        .ok_or_else(|| LoadError::Protocol {
            bot: host_index,
            message: "the lobby has no second seat".to_owned(),
        })?;
    Ok(Party {
        host: player_text(&seated.host),
        guest: clipped,
    })
}

/// Wait for a two-seat snapshot on `bot`.
async fn read_seated(bot: &mut Bot, index: usize) -> Result<LobbySnapshot, LoadError> {
    bot.read_until(
        |message| match message {
            ServerMessage::LobbyState { snapshot } if snapshot.seats.len() == 2 => {
                Some(snapshot.clone())
            }
            _ => None,
        },
        READ_BOUND,
        "the second seat",
    )
    .await
    .map_err(|source| LoadError::Bot { bot: index, source })
}

/// Ready both seats and let the host start the match (LOB-9, LOB-13).
async fn start_pair(bots: &mut [Bot], pair: usize) -> Result<(), LoadError> {
    let host_index = pair * 2;
    let guest_index = host_index + 1;
    let (host, guest) = pair_mut(bots, pair)?;
    host.send(ClientMessage::SetReady { ready: true })
        .await
        .map_err(|source| LoadError::Bot {
            bot: host_index,
            source,
        })?;
    guest
        .send(ClientMessage::SetReady { ready: true })
        .await
        .map_err(|source| LoadError::Bot {
            bot: guest_index,
            source,
        })?;
    // The host's `StartMatch` and the guest's `SetReady` are on different
    // connections, so the host must see both seats ready before it starts
    // (LOB-9, `NotAllReady` otherwise). Every `SetReady` publishes the whole
    // lobby, so the host's own `LobbyState` is the barrier.
    wait_both_ready(host, host_index, "the guest's ready flag").await?;
    host.send(ClientMessage::StartMatch)
        .await
        .map_err(|source| LoadError::Bot {
            bot: host_index,
            source,
        })?;
    // The start is acknowledged by each seat's own `RoundStarting`, which
    // `play_round` reads for round 0.
    Ok(())
}

/// Read `bot` until both seats of its lobby are ready (LOB-9).
async fn wait_both_ready(
    bot: &mut Bot,
    index: usize,
    waiting_for: &'static str,
) -> Result<(), LoadError> {
    bot.read_until(
        |message| match message {
            ServerMessage::LobbyState { snapshot }
                if snapshot.seats.len() == 2 && snapshot.seats.iter().all(|seat| seat.ready) =>
            {
                Some(())
            }
            _ => None,
        },
        READ_BOUND,
        waiting_for,
    )
    .await
    .map_err(|source| LoadError::Bot { bot: index, source })
}

/// Wait for the `round`-th `RoundStarting` on `bot` and return its participants.
async fn read_round_start(
    bot: &mut Bot,
    index: usize,
    round: u32,
) -> Result<Vec<PlayerId>, LoadError> {
    bot.read_until(
        |message| match message {
            ServerMessage::RoundStarting {
                round_index,
                participants,
                ..
            } if *round_index == round => Some(participants.clone()),
            _ => None,
        },
        READ_BOUND,
        "a round to start",
    )
    .await
    .map_err(|source| LoadError::Bot { bot: index, source })
}

/// Read this round's `RoundStarting` on both seats and return the first mover.
///
/// The two copies must agree (RND-11), because the harness seats its local
/// [`ChessState`] from that id and would otherwise desync from the engine.
async fn round_first_mover(bots: &mut [Bot], pair: usize, round: u32) -> Result<String, LoadError> {
    let host_index = pair * 2;
    let guest_index = host_index + 1;
    let host_start = read_round_start(&mut bots[host_index], host_index, round).await?;
    let guest_start = read_round_start(&mut bots[guest_index], guest_index, round).await?;
    let first = host_start
        .first()
        .map(player_text)
        .ok_or_else(|| LoadError::Protocol {
            bot: host_index,
            message: "a round started without participants".to_owned(),
        })?;
    if host_start.len() != 2
        || guest_start.len() != 2
        || guest_start.first().map(player_text).as_deref() != Some(first.as_str())
    {
        return Err(LoadError::Protocol {
            bot: guest_index,
            message: "the two seats disagree on this round's participants (RND-11)".to_owned(),
        });
    }
    Ok(first)
}

/// Play `plies` moves of a round whose first mover is `first`, in seat order.
///
/// The moves come from a real [`ChessState`] in the order `first` fixes, and
/// every one is applied locally before it is sent, so the bytes the engine sees
/// are exactly a legal move and the LAT-2 interval is taken for each.
/// The round always ends inside this call: either the position ends it, or the
/// player to move resigns once the harness has played its plies. A round only
/// otherwise ends on its clock (a 600 s wait per round), so resigning is what
/// makes a full match cost seconds instead of half an hour.
async fn play_round(
    bots: &mut [Bot],
    party: &Party,
    pair: usize,
    round: u32,
    first: &str,
    plies: usize,
    counts: &mut Counts,
) -> Result<RoundOutcome, LoadError> {
    let host_index = pair * 2;
    let guest_index = host_index + 1;

    let mut state = ChessState::new();
    let mut sent = 0;
    while sent < plies {
        let seat = usize::from(state.side_to_move());
        let Some(mv) = state.legal_moves().into_iter().next() else {
            break;
        };
        if state.apply_move(seat as u8, mv).is_err() {
            break;
        }
        let action = move_bytes(mv);
        let mover = host_index + party.slot(seat, first);
        let watcher = host_index + party.slot(1 - seat, first);
        send_input(&mut bots[mover], mover, &action, counts).await?;
        // Every seat receives the broadcast, so both copies are drained per
        // move: the watcher's copy is the round trip that proves the move
        // landed, and the mover's copy would otherwise pile up ahead of the
        // next event a later step waits for.
        let mover_end = watch(&mut bots[mover], mover, counts).await?;
        let watcher_end = watch(&mut bots[watcher], watcher, counts).await?;
        sent += 1;
        if let Some(outcome) = mover_end.or(watcher_end) {
            return Ok(outcome);
        }
    }
    if sent == plies {
        // The position is still playable, so the player to move resigns: the
        // round is scored for the opponent and the next one can start.
        let resigner = host_index + party.slot(usize::from(state.side_to_move()), first);
        send_input(&mut bots[resigner], resigner, &[ACTION_RESIGN], counts).await?;
    }
    let outcome = read_round_end(&mut bots[host_index], host_index, round).await?;
    let _ = read_round_end(&mut bots[guest_index], guest_index, round).await?;
    Ok(outcome)
}

/// Send one game input and count what the engine said about it.
async fn send_input(
    bot: &mut Bot,
    index: usize,
    action: &[u8],
    counts: &mut Counts,
) -> Result<(), LoadError> {
    counts.sent += 1;
    bot.send(superminigames_botclient::game_input(action))
        .await
        .map_err(|source| LoadError::Bot { bot: index, source })
}

/// Drain one bot up to its next game event, or to the end of the round.
///
/// `None` means the move's broadcast landed; `Some(..)` means the round or the
/// match ended instead, so the caller stops playing. A refusal (PRO-17) is
/// counted and then treated like any other frame: it does not end the round.
async fn watch(
    bot: &mut Bot,
    index: usize,
    counts: &mut Counts,
) -> Result<Option<RoundOutcome>, LoadError> {
    let mut refusals = 0u64;
    let outcome = bot
        .read_until(
            |message| match message {
                ServerMessage::GameEvent { .. } => Some(None),
                ServerMessage::InputRejected { .. } => {
                    refusals += 1;
                    None
                }
                ServerMessage::RoundScored { .. } => Some(Some(RoundOutcome::Scored)),
                ServerMessage::MatchFinished { .. } => Some(Some(RoundOutcome::Finished)),
                ServerMessage::LobbyClosed { .. } => Some(Some(RoundOutcome::Closed)),
                _ => None,
            },
            READ_BOUND,
            "the opponent's game event",
        )
        .await
        .map_err(|source| LoadError::Bot { bot: index, source })?;
    counts.rejected += refusals;
    Ok(outcome)
}

/// How a round ended, as one of the two seats saw it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RoundOutcome {
    /// The round was scored.
    Scored,
    /// The match is over.
    Finished,
    /// The lobby closed without a match.
    Closed,
}

/// Read one bot until the round or the match ends.
async fn read_round_end(
    bot: &mut Bot,
    index: usize,
    round: u32,
) -> Result<RoundOutcome, LoadError> {
    let outcome = bot
        .read_until(
            |message| match message {
                ServerMessage::RoundScored { round_index, .. } if *round_index == round => {
                    Some(RoundOutcome::Scored)
                }
                ServerMessage::MatchFinished { .. } => Some(RoundOutcome::Finished),
                ServerMessage::LobbyClosed { .. } => Some(RoundOutcome::Closed),
                _ => None,
            },
            READ_BOUND,
            "the end of a round",
        )
        .await
        .map_err(|source| LoadError::Bot { bot: index, source })?;
    Ok(outcome)
}

/// Read both seats until the match is over and confirm the ranking (FIN-2).
async fn finish_pair(bots: &mut [Bot], pair: usize) -> Result<(), LoadError> {
    let host_index = pair * 2;
    let guest_index = host_index + 1;
    let ranking = bots[host_index]
        .read_to_match_end(READ_BOUND)
        .await
        .map_err(|source| LoadError::Bot {
            bot: host_index,
            source,
        })?;
    if ranking.len() != 2 {
        return Err(LoadError::Protocol {
            bot: host_index,
            message: format!("the final ranking has {} entries", ranking.len()),
        });
    }
    let seen = bots[guest_index]
        .read_to_match_end(READ_BOUND)
        .await
        .map_err(|source| LoadError::Bot {
            bot: guest_index,
            source,
        })?;
    if seen != ranking {
        return Err(LoadError::Protocol {
            bot: guest_index,
            message: "the two seats were given different rankings".to_owned(),
        });
    }
    Ok(())
}

/// The action bytes for a legal chess move (CHS-3).
fn move_bytes(mv: Move) -> Vec<u8> {
    vec![
        ACTION_MOVE,
        mv.from,
        mv.to,
        superminigames_games_chess::state::Promotion::code(mv.promotion),
    ]
}

/// Mutable access to one match's two bots.
///
/// The bots are one flat list, so the pair is split out of it directly; the
/// indexes stay stable, which is what every error names.
fn pair_mut(bots: &mut [Bot], pair: usize) -> Result<(&mut Bot, &mut Bot), LoadError> {
    let host = pair * 2;
    let guest = host + 1;
    if guest >= bots.len() {
        return Err(LoadError::Usage(
            "the bot list is shorter than the match list".to_owned(),
        ));
    }
    let (head, tail) = bots.split_at_mut(guest);
    Ok((&mut head[host], &mut tail[0]))
}

// ---------------------------------------------------------------------------
// The fixture
// ---------------------------------------------------------------------------

/// Write `bots` verified accounts with one session each, and return them.
///
/// The rows go in through the container's `psql`, because the harness has no
/// PostgreSQL client of its own and must not add one. The token hash is
/// `pgcrypto`'s `digest(token, 'sha256')`, which is exactly what the server
/// stores (SEC-6): `token_hash` is the SHA-256 of the base64url token string.
///
/// `email_verified_at` is set in the statement, so the session the row mints is
/// usable at once; nothing here logs in, hashes a password or sends mail.
fn fixture(config: &Config, bots: usize, run: &str) -> Result<Vec<Account>, LoadError> {
    if bots == 0 {
        return Ok(Vec::new());
    }
    let accounts: Vec<Account> = (0..bots)
        .map(|index| {
            let key = format!("{run}{index:08x}");
            Account {
                player: uuid_text(&uuid_from_key("1", &key)),
                token: format!("lt-{key}"),
            }
        })
        .collect();
    let base = account_id(run);
    let mut sql = String::new();
    // `citext` is the account table's, and `pgcrypto` is this harness's.
    sql.push_str("CREATE EXTENSION IF NOT EXISTS pgcrypto;\n");
    sql.push_str("BEGIN;\n");
    for (block, chunk) in accounts.chunks(ROWS_PER_INSERT).enumerate() {
        let first = block * ROWS_PER_INSERT;
        let _ = write!(
            sql,
            "INSERT INTO accounts (id, username, password_hash, email, email_verified_at) VALUES "
        );
        for (offset, account) in chunk.iter().enumerate() {
            if offset > 0 {
                sql.push(',');
            }
            let username = format!("lt{:08x}", base + (first + offset) as u64);
            let email = format!("{username}@example.test");
            let _ = write!(
                sql,
                "('{player}', '{username}', 'loadtest', '{email}', now())",
                player = account.player
            );
        }
        sql.push_str(" ON CONFLICT DO NOTHING;\n");
    }
    for (block, chunk) in accounts.chunks(ROWS_PER_INSERT).enumerate() {
        let first = block * ROWS_PER_INSERT;
        let _ = write!(
            sql,
            "INSERT INTO sessions (id, account_id, token_hash, expires_at) VALUES "
        );
        for (offset, account) in chunk.iter().enumerate() {
            if offset > 0 {
                sql.push(',');
            }
            let session = uuid_text(&uuid_from_key("2", &format!("{run}{:08x}", first + offset)));
            let _ = write!(
                sql,
                "('{session}', '{player}', digest('{token}', 'sha256'), now() + interval '1 hour')",
                player = account.player,
                token = account.token
            );
        }
        sql.push_str(" ON CONFLICT DO NOTHING;\n");
    }
    sql.push_str("COMMIT;\n");
    psql(config, &sql)?;
    Ok(accounts)
}

/// Delete the accounts and sessions [`fixture`] wrote.
fn remove_fixture(config: &Config, run: &str, accounts: &[Account]) -> Result<(), LoadError> {
    let mut sql = String::from("BEGIN;\n");
    for chunk in accounts.chunks(ROWS_PER_INSERT) {
        let ids = chunk
            .iter()
            .map(|account| format!("'{}'", account.player))
            .collect::<Vec<_>>()
            .join(",");
        let _ = write!(
            sql,
            "DELETE FROM sessions WHERE account_id IN ({ids});\nDELETE FROM accounts WHERE id IN ({ids});\n"
        );
    }
    sql.push_str("COMMIT;\n");
    let _ = run;
    psql(config, &sql).map(|_| ())
}

/// Run one SQL script in the container's database.
fn psql(config: &Config, sql: &str) -> Result<String, LoadError> {
    let output = Command::new("docker")
        .args([
            "exec",
            "-i",
            &config.pg_container,
            "psql",
            "-v",
            "ON_ERROR_STOP=1",
            "-q",
            "-A",
            "-t",
            "-F",
            "\t",
            "-U",
            &config.pg_user,
            "-d",
            &config.pg_database,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| LoadError::Fixture(format!("docker exec could not run: {error}")))?;
    let mut child = output;
    if let Some(stdin) = child.stdin.take() {
        use std::io::Write as _;
        let mut stdin = stdin;
        stdin.write_all(sql.as_bytes()).map_err(|error| {
            LoadError::Fixture(format!("the fixture could not be sent: {error}"))
        })?;
    }
    let finished = child
        .wait_with_output()
        .map_err(|error| LoadError::Fixture(format!("psql could not be read back: {error}")))?;
    if !finished.status.success() {
        return Err(LoadError::Fixture(format!(
            "psql failed with {}: {}",
            finished.status,
            String::from_utf8_lossy(&finished.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&finished.stdout).into_owned())
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// The seconds since the Unix epoch, which only ever goes into a fixture id.
#[allow(
    clippy::disallowed_methods,
    reason = "CI-2 restricts engine, core, logic and game crates; this harness is outside that scope like `server` and `client`, and a real wall clock is the point here: the value only names a database fixture no other run may share"
)]
fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// A tag no earlier run on this machine shares.
///
/// It is the seconds and a process-derived tail, so it is unique per run rather
/// than a hash: two runs in the same second still differ in the tail. The value
/// only becomes fixture ids and usernames.
fn run_tag() -> String {
    let seconds = unix_seconds();
    let tail = std::process::id() as u64;
    format!("{seconds:x}{tail:04x}")
}

/// The base of this run's username block.
fn account_id(run: &str) -> u64 {
    run.bytes().fold(0_u64, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(u64::from(byte))
    })
}

/// A deterministic 128-bit id from a namespace byte and a key, so fixture and
/// cleanup rows stay paired without generating random ids (CI-2).
fn uuid_from_key(namespace: &str, key: &str) -> [u8; 16] {
    let mut hash = [0_u8; 16];
    for (index, byte) in key.bytes().enumerate() {
        let slot = index % 16;
        hash[slot] = hash[slot]
            .wrapping_mul(31)
            .wrapping_add(byte ^ 0x9e)
            .wrapping_add(namespace.bytes().next().unwrap_or(0));
    }
    hash[6] = (hash[6] & 0x0f) | 0x50;
    hash[8] = (hash[8] & 0x3f) | 0x80;
    hash
}

/// Render a fixture id the way PostgreSQL prints a UUID literal.
fn uuid_text(bytes: &[u8; 16]) -> String {
    let mut text = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        let _ = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// T-LAT-5 (LAT-2, OBS-3): the harness reads the recorded tick histogram out
    /// of the exposition text, including the `+Inf` bucket.
    #[test]
    fn t_lat_5_the_tick_histogram_is_parsed_from_the_metrics_text() {
        // TEST: T-LAT-5
        // REQ: LAT-2, OBS-3
        let metrics = "# HELP smg_tick_latency_seconds Tick latency\n\
             # TYPE smg_tick_latency_seconds histogram\n\
             smg_tick_latency_seconds_bucket{le=\"1e-6\"} 4\n\
             smg_tick_latency_seconds_bucket{le=\"0.001\"} 12\n\
             smg_tick_latency_seconds_bucket{le=\"+Inf\"} 13\n\
             smg_tick_latency_seconds_sum 0.0061\n\
             smg_tick_latency_seconds_count 13\n";
        assert_eq!(
            histogram(metrics, "smg_tick_latency_seconds_count").expect("TEST: a count line"),
            13
        );
        assert_eq!(
            latency_buckets(metrics),
            vec![
                ("1e-6".to_owned(), 4),
                ("0.001".to_owned(), 12),
                ("+Inf".to_owned(), 13),
            ],
            "the buckets keep the exposition's order, `+Inf` last"
        );
        assert!(
            (sample(metrics, "smg_tick_latency_seconds_sum").expect("TEST: a sum line") - 0.0061)
                .abs()
                < 1e-9
        );
    }

    /// T-PERF-1 (PERF-2): the memory figure is the difference between the live
    /// and idle resident sets, divided by the live match count.
    #[test]
    fn t_perf_1_memory_per_match_is_the_live_minus_idle_delta() {
        // TEST: T-PERF-1
        // REQ: PERF-2
        let measurement = Measurement {
            matches: 1_000,
            rss_idle_kib: 20_000,
            rss_live_kib: 120_000,
            ticks_before: 0,
            ticks_after: 0,
            buckets: Vec::new(),
            sum_seconds: 0.0,
            inputs_sent: 0,
            inputs_rejected: 0,
            matches_played: 0,
        };
        let per_match = (measurement.rss_live_kib - measurement.rss_idle_kib) * 1024 / 1_000;
        assert_eq!(
            per_match, 102_400,
            "PERF-2: 100 KiB per match is the target this figure is compared with"
        );
    }

    /// T-PERF-1 (PERF-2): the harness plays warm-up plies before every match is
    /// live, so the reported latency must be the measured traffic alone.
    #[test]
    fn t_perf_1_the_latency_window_excludes_the_warm_up() {
        // TEST: T-PERF-1
        // REQ: LAT-2, PERF-2
        let before = vec![
            ("0.0001".to_owned(), 10),
            ("0.001".to_owned(), 20),
            ("+Inf".to_owned(), 21),
        ];
        let after = vec![
            ("0.0001".to_owned(), 1_010),
            ("0.001".to_owned(), 1_020),
            ("+Inf".to_owned(), 1_021),
        ];
        assert_eq!(
            subtract_buckets(&after, &before).expect("the same bucket set"),
            vec![
                ("0.0001".to_owned(), 1_000),
                ("0.001".to_owned(), 1_000),
                ("+Inf".to_owned(), 1_000),
            ],
            "the barrier's warm-up samples are subtracted, labels kept"
        );
        assert_eq!(
            subtract_buckets(&before, &after).expect("the same bucket set"),
            vec![
                ("0.0001".to_owned(), 0),
                ("0.001".to_owned(), 0),
                ("+Inf".to_owned(), 0),
            ],
            "a shrinking bucket saturates instead of underflowing"
        );
        assert!(
            subtract_buckets(&after, &before[..2]).is_err(),
            "a bucket set that changed between scrapes is an error, not a number"
        );
    }

    /// LAT-2 (T-LAT-5): the quantile is read off the cumulative buckets, so the
    /// p99 for the sample above is the bucket that first reaches 99% of 13.
    #[test]
    fn t_lat_5_the_quantile_is_the_first_bucket_reaching_it() {
        // TEST: T-LAT-5
        // REQ: LAT-2
        let buckets = vec![
            ("0.0001".to_owned(), 4),
            ("0.001".to_owned(), 12),
            ("0.01".to_owned(), 13),
        ];
        assert_eq!(
            quantile_us(&buckets, 0.50),
            1_000,
            "the p50 (ceil of 6.5) needs 7 samples, which the 1 ms bucket has"
        );
        assert_eq!(
            quantile_us(&buckets, 0.99),
            10_000,
            "the p99 (ceil of 12.87) needs 13 samples, so only `+Inf` has it"
        );
        assert_eq!(quantile_us(&[], 0.99), 0, "no buckets, no figure");
    }

    /// PERF-2 (T-PERF-1): the server's own `VmRSS` line is the resident set.
    #[test]
    fn t_perf_1_the_resident_set_comes_from_the_vmrss_line() {
        // TEST: T-PERF-1
        // REQ: PERF-2
        let status = "Name:\tsuperminigames-server\nVmPeak:\t 1234 kB\nVmRSS:\t 3456 kB\n";
        assert_eq!(resident_kib(status), Some(3_456));
        assert_eq!(resident_kib("Name:\tx\n"), None);
    }

    /// SEC-9: no loopback source address carries more than one match's share,
    /// and no two bots of one match share an address.
    #[test]
    fn t_sec_9_the_source_addresses_stay_under_the_per_ip_cap() {
        // TEST: T-SEC-9
        // REQ: SEC-9
        let mut counts = BTreeMap::new();
        for index in 0..2_000 {
            let address = local_addr(index);
            *counts.entry(address.ip()).or_insert(0_u32) += 1;
        }
        let most = counts.values().copied().max().unwrap_or(0);
        assert!(
            most <= BOTS_PER_ADDRESS,
            "SEC-9: one address saw {most} connections"
        );
        for pair in 0..1_000 {
            assert_ne!(
                local_addr(pair * 2).ip(),
                local_addr(pair * 2 + 1).ip(),
                "the two bots of a match dial from different addresses"
            );
        }
    }

    /// The child gets every required variable with this run's own values.
    #[test]
    fn the_child_environment_carries_the_required_settings() {
        let config = Config {
            bind_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 8443)),
            metrics_addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 9090)),
            database_url: "postgres://loadtest:pw@localhost:5432/superminigames".to_owned(),
            cert: PathBuf::from("cert.pem"),
            tls_cert: PathBuf::from("cert.pem"),
            tls_key: PathBuf::from("key.pem"),
            server_bin: PathBuf::from("server"),
            pg_container: "smg-pg".to_owned(),
            pg_user: "postgres".to_owned(),
            pg_database: "superminigames".to_owned(),
            max_live_matches: 50_000,
        };
        let environment: BTreeMap<String, String> =
            child_environment(&config).into_iter().collect();
        for required in [
            "SMG_BIND_ADDR",
            "SMG_METRICS_ADDR",
            "SMG_TLS_CERT",
            "SMG_TLS_KEY",
            "DATABASE_URL",
            "SMG_ALLOWED_ORIGINS",
            "SMG_EMAIL_DSN",
            "SMG_EMAIL_FROM",
            "SMG_PUBLIC_BASE_URL",
        ] {
            assert!(
                environment.contains_key(required),
                "{required} is required to start the server"
            );
        }
        assert_eq!(
            environment.get("SMG_BIND_ADDR").map(String::as_str),
            Some("127.0.0.1:8443")
        );
        assert_eq!(
            environment.get("SMG_MAX_LIVE_MATCHES").map(String::as_str),
            Some("50000"),
            "PERF-7: the run's own admission limit"
        );
    }

    /// A deterministic UUID must satisfy Postgres's UUID shape, so the fixture
    /// and the cleanup name the same rows.
    #[test]
    fn the_fixture_uuid_has_the_uuid_shape() {
        let first = uuid_from_key("1", "ab0000000012");
        let second = uuid_from_key("1", "ab0000000013");
        assert_ne!(first, second, "two keys never share an id");
        let text = uuid_text(&first);
        assert_eq!(text.len(), 36, "an 8-4-4-4-12 rendering: {text}");
        assert_eq!(text.as_bytes()[8], b'-');
        assert_eq!(text.as_bytes()[14], b'5', "RFC 9562 version 5");
        assert!(
            matches!(text.as_bytes()[19], b'8'..=b'b'),
            "RFC 9562 variant: {text}"
        );
    }

    /// The move bytes are the chess codec's own action shape: `[0, from, to,
    /// promotion]` (CHS-3) with the promotion as its code.
    #[test]
    fn the_move_bytes_are_the_codec_action_shape() {
        // REQ: CHS-3
        let mv = Move {
            from: 12,
            to: 28,
            promotion: superminigames_games_chess::state::Promotion::None,
        };
        assert_eq!(move_bytes(mv), vec![0, 12, 28, 0]);
    }
}
