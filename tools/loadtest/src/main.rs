#![forbid(unsafe_code)]
//! `smg-loadtest`: the load-test measurement harness (spec 20, T4.4 and T8.3,
//! plan 1.6).
//!
//! It spawns a real `superminigames-server` child, provisions `2N` verified
//! accounts and sessions, and connects `2N` real TLS bots through the public
//! gateway. Every pair forms a lobby and starts a three-round match whose game
//! the engine picks per round (RND-4), and the harness samples the child's
//! resident set while all `N` matches are live and in a round. It then reads
//! `smg_tick_latency_seconds` from the child's `/metrics` listener, one labelled
//! series per game (OBS-3).
//!
//! What the numbers mean (measure only, decide nothing):
//! - memory per match = (RSS with `N` matches live - RSS with 0 matches live) / N
//! - `tick_latency` = the LAT-2 interval the engine records per accepted input,
//!   reported per game
//!
//! Everything is real: real TLS 1.3 on the public listener, real sessions, real
//! moves of whichever game the round is, accepted by that game's own rules, real
//! matchmaking-free lobbies. A rejected input records no tick, so the harness
//! only ever sends a move the game's own `legal_moves` returned.
//!
//! # Breadth first, and no conclusions
//!
//! The run is deliberately shallow at each stage: every match is seated, then
//! every match is ready and started, then every match warms up to the
//! measurement barrier inside round 0, then the resident set is sampled with all
//! `N` matches live, then every match plays out its remaining rounds. The gate
//! opens for every pair at once but the measured rounds are released paced (see
//! [`RELEASES_PER_SECOND`]), so the run measures `N` live matches instead of
//! `N` sockets all writing in the same second. Nothing here decides whether a
//! number is good; that is T4.5 and T8.3.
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

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::time::Instant;

use superminigames_botclient::{Bot, create_lobby};
use superminigames_core::ids::PlayerId;
use superminigames_core::rng::{chacha_from_seed, uniform_index};
use superminigames_games_checkers as checkers;
use superminigames_games_chess as chess;
use superminigames_games_doushouqi as doushouqi;
use superminigames_games_shogi as shogi;
use superminigames_games_xiangqi as xiangqi;
use superminigames_protocol::{ClientMessage, LobbyRef, LobbySnapshot, ServerMessage};

/// How long one protocol read may take before the run is called lost.
const READ_BOUND: Duration = Duration::from_secs(120);

/// How many setup waves a run is split into before [`MAX_SETUP_CONCURRENCY`]
/// caps it. Every pair spends the engine's `ROUND_BREAK` (5 s, RND-15) before
/// its first round starts, so a wave costs about 5 s: three waves keep a small
/// run inside CLK-6's 30 s first-move deadline. Above ~3,000 matches the cap is
/// what bounds the seating (a 50,000-match run seats in ~49 waves, ~4 min), so
/// the held round must outlast the whole ramp-up.
const SETUP_WAVES: usize = 3;

/// The smallest setup concurrency, so a short run does not serialise.
const MIN_SETUP_CONCURRENCY: usize = 128;

/// The largest setup concurrency: enough dials in flight to keep the gateway's
/// serial TLS accept loop (SEC-17) busy, and few enough that a wave never
/// fills the accept backlog (4096 on the reference host).
const MAX_SETUP_CONCURRENCY: usize = 1024;

/// How many pairs may be setting up at once for a run of `matches` pairs.
fn setup_concurrency(matches: usize) -> usize {
    matches
        .div_ceil(SETUP_WAVES)
        .clamp(MIN_SETUP_CONCURRENCY, MAX_SETUP_CONCURRENCY)
}

/// How long the child is given to answer `/readyz` after spawning.
const READY_BOUND: Duration = Duration::from_secs(60);

/// How long the harness waits for the whole run at one size.
const RUN_BOUND: Duration = Duration::from_secs(3600);

/// How long `curl` may take on one loopback request.
const CURL_BOUND: Duration = Duration::from_secs(15);

/// Round slots per match, so a match ends on its own (three quick rounds).
const ROUNDS: u32 = 3;

/// Seconds per round (CLK-1), at the top of the engine's `1..=3600` range: the
/// round the measurement barrier holds open has to outlast the whole ramp-up,
/// and a held round whose two seats have both moved ends only on this clock.
const ROUND_TIME_LIMIT_SECS: u64 = 3600;

/// The absent-round limit (PRS-3).
const MAX_ABSENT_ROUND_STARTS: u32 = 3;

/// Plies played per round, which is enough for a real game exchange without
/// letting a match run past the sampling window.
const PLIES_PER_ROUND: usize = 8;

/// How many pairs the gate releases into their measured rounds per second.
///
/// Every match is live from before the gate until its own measured rounds are
/// over, so the run stays at `N` matches; what this paces is how many of them
/// move at once. A burst of all `N` pairs puts every socket of the run on the
/// wire in the same second, which starves the harness as a client and fills
/// outbound queues the server may not wait on (SRV-7); 1,000 a second keeps the
/// measured traffic steady and still finishes a 50,000-match run in a minute.
const RELEASES_PER_SECOND: usize = 1_000;

/// Plies per round under `SMG_WATCH=1`, so a human sees a real game rather than
/// the short exchange a measured round needs.
const WATCH_PLIES: usize = 60;

/// The gap between watched moves, under the 20-per-second per-connection input
/// limit (SEC-9): 100 ms is 10 a second.
const WATCH_DELAY: Duration = Duration::from_millis(100);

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
    /// The server did not hold every requested match at the measurement gate.
    #[error("the server held {live} live matches at the gate, not {matches}")]
    Gate {
        /// The live count the server published.
        live: u64,
        /// The count the run asked for.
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

/// The sizes the `all` run sweeps. T4.4 measured 20,000 by hand; T8.3 needs
/// 50,000 through `--one`, so the sweep stays small and quick.
const SIZES: [usize; 2] = [1_000, 5_000];

/// One run's numbers at one size.
struct Measurement {
    matches: usize,
    /// `smg_live_matches` when the measured window closed: the paced release
    /// starts every pair in turn, so the live count falls from `matches` to this
    /// across the window.
    live_end_matches: u64,
    /// Resident set with the matches live.
    rss_live_kib: u64,
    /// Resident set before any match existed.
    rss_idle_kib: u64,
    /// The latency of every measured input, one series per game the engine
    /// selected (LAT-2, OBS-3).
    ///
    /// The barrier's scrape is subtracted from the final one, so warm-up inputs
    /// at lower concurrency are outside every figure here.
    games: Vec<GameTicks>,
    /// Inputs the harness sent.
    inputs_sent: u64,
    /// Moves the engine rejected (`InputRejected`).
    inputs_rejected: u64,
    /// Matches whose three rounds were all played.
    matches_played: usize,
    /// Wall-clock length of the measured traffic window.
    window: Duration,
    /// Server process CPU seconds during the measured window.
    server_cpu_seconds: f64,
    /// Load-test process CPU seconds during the measured window.
    harness_cpu_seconds: f64,
    /// CPUs available to this process.
    cores: usize,
    /// `/proc/meminfo` MemTotal, in KiB.
    mem_total_kib: u64,
    /// `/proc/net/sockstat` at the fully-live barrier.
    sockstat: String,
    /// `smg_server_turnaround_seconds` buckets, baseline-subtracted.
    server_turnaround_buckets: Vec<(String, u64)>,
    /// Number of server turnaround observations during the measured window.
    server_turnaround_samples: u64,
    /// Client round trips, sorted: send to the mover's own echo.
    client_roundtrips_us: Vec<u64>,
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
    /// `SMG_WATCH=1`: print every frame and move, so a human can watch the
    /// bots play. Off by default, because a measured run must not print.
    watch: bool,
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
            watch: env_or("SMG_WATCH", "0") != "0",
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
    println!(
        "| matches | RSS live (KiB) | RSS idle (KiB) | memory/match (KiB) | inputs | rejected |"
    );
    println!("|---|---|---|---|---|---|");
    for measurement in &measurements {
        let per_match = memory_per_match_kib(measurement);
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
    let setup_limit = Arc::new(tokio::sync::Semaphore::new(setup_concurrency(matches)));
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
    // Snapshot before opening the measurement gate; these deltas cover the
    // server's internal tick and turnaround metrics and process-level CPU.
    let mem_total_kib = meminfo_kib("MemTotal")?;
    let sockstat = sockstat()?;
    let baseline_metrics = scrape(config).await?;
    let games_before = game_series(&baseline_metrics);
    // The gate is only honest if the server still holds every match: a match
    // whose round timed out while its pair waited would make the sample and the
    // measured rounds describe a smaller run than the one asked for.
    let live_at_gate = sample(&baseline_metrics, "smg_live_matches")?;
    if live_at_gate != matches as f64 {
        tasks.abort_all();
        return Err(LoadError::Gate {
            live: live_at_gate as u64,
            matches,
        });
    }
    let server_turnaround_before =
        histogram(&baseline_metrics, "smg_server_turnaround_seconds_count")?;
    let server_turnaround_buckets_before =
        latency_buckets(&baseline_metrics, "smg_server_turnaround_seconds");
    let server_cpu_before = cpu_seconds(child.id())?;
    let harness_cpu_before = cpu_seconds(std::process::id())?;
    let window_start = Instant::now();
    let _ = go_tx.send(true);

    let mut counts = Counts {
        watch: config.watch,
        ..Counts::default()
    };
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
        counts
            .client_roundtrips_us
            .extend(pair_counts.client_roundtrips_us);
        played += 1;
    }

    let window = window_start.elapsed();
    let server_cpu_seconds = cpu_seconds(child.id())? - server_cpu_before;
    let harness_cpu_seconds = cpu_seconds(std::process::id())? - harness_cpu_before;
    let metrics = scrape(config).await?;
    let live_end_matches = sample(&metrics, "smg_live_matches")?.round() as u64;
    let games = subtract_game_series(&game_series(&metrics), &games_before)?;
    let server_turnaround_after = histogram(&metrics, "smg_server_turnaround_seconds_count")?;
    let mut client_roundtrips_us = std::mem::take(&mut counts.client_roundtrips_us);
    client_roundtrips_us.sort_unstable();
    Ok(Measurement {
        matches,
        live_end_matches,
        rss_live_kib,
        rss_idle_kib,
        games,
        inputs_sent: counts.sent,
        inputs_rejected: counts.rejected,
        matches_played: played,
        window,
        server_cpu_seconds,
        harness_cpu_seconds,
        cores: std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
        mem_total_kib,
        sockstat: format_sockstat(sockstat),
        server_turnaround_buckets: subtract_buckets(
            &latency_buckets(&metrics, "smg_server_turnaround_seconds"),
            &server_turnaround_buckets_before,
        )?,
        server_turnaround_samples: server_turnaround_after.saturating_sub(server_turnaround_before),
        client_roundtrips_us,
    })
}

/// The measurement barrier: every pair reports its match live, then holds there
/// until the whole run is seated and the gate opens.
///
/// A pair cannot simply wait after its warm-up round: the engine runs its slots
/// on its own clock (RND-10). A round whose first mover has not moved ends at
/// CLK-6's 30 s first-move deadline plus `CLOCK_GRACE_MS`, and a match with no
/// slots left reaches `MatchFinished`, which drops the lobby and both sockets
/// (SRV-1). The barrier therefore sits *inside* round 0 with both seats' first
/// move already played: that round is then bounded only by
/// [`ROUND_TIME_LIMIT_SECS`], long enough to seat the whole run.
struct Barrier {
    /// This pair's place in the run, which is what spreads the release.
    pair: usize,
    /// Tells the run that one more match is live and seated.
    ready: tokio::sync::mpsc::Sender<()>,
    /// Fires when every match is at the gate.
    go: tokio::sync::watch::Receiver<bool>,
    /// The setup slot, held until this pair is live.
    setup: Option<tokio::sync::OwnedSemaphorePermit>,
}

impl Barrier {
    /// Release the setup slot, report this match live, and hold both sockets
    /// alive until the run opens the gate.
    ///
    /// The gate opens for every match in one instant, and the measured rounds
    /// then start spread over [`RELEASES_PER_SECOND`]: a burst of all `N` pairs
    /// moving at once starves the harness's own sockets, and a connection whose
    /// outbound queue fills is closed by SRV-7 with frames still queued.
    async fn reach(&mut self, bots: &mut [Bot]) -> Result<(), LoadError> {
        drop(self.setup.take());
        if self.ready.send(()).await.is_err() {
            return Err(LoadError::Usage(
                "the harness stopped before the measured traffic".to_owned(),
            ));
        }
        wait_for_go(bots, &mut self.go).await?;
        let release =
            Duration::from_millis(self.pair as u64 * 1_000 / RELEASES_PER_SECOND.max(1) as u64);
        hold_both(bots, release).await
    }
}

/// Ping both seats once, so an idle socket stays inside SRV-3's 15 s window.
async fn keep_alive(bots: &mut [Bot], nonce: &mut u64) -> Result<(), LoadError> {
    let (host_bots, guest_bots) = bots.split_at_mut(1);
    let host_bot = &mut host_bots[0];
    let guest_bot = &mut guest_bots[0];
    host_bot
        .ping(*nonce, Duration::from_secs(10))
        .await
        .map_err(|source| LoadError::Bot { bot: 0, source })?;
    *nonce = nonce.wrapping_add(1);
    guest_bot
        .ping(*nonce, Duration::from_secs(10))
        .await
        .map_err(|source| LoadError::Bot { bot: 1, source })?;
    *nonce = nonce.wrapping_add(1);
    Ok(())
}

/// Keep both sockets alive for `delay`, then return.
async fn hold_both(bots: &mut [Bot], delay: Duration) -> Result<(), LoadError> {
    if delay.is_zero() {
        return Ok(());
    }
    let until = Instant::now() + delay;
    let mut nonce = 0_u64;
    let mut cadence = tokio::time::interval(Duration::from_secs(5));
    // The first tick of an interval completes at once; spend it so a short hold
    // is not a ping.
    cadence.tick().await;
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(until) => return Ok(()),
            _ = cadence.tick() => keep_alive(bots, &mut nonce).await?,
        }
    }
}

/// Keep both sockets active through the measurement barrier. The main run task
/// reports startup failures through the watch channel, which this loop checks
/// between protocol keepalives.
async fn wait_for_go(
    bots: &mut [Bot],
    go: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<(), LoadError> {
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
            _ = cadence.tick() => keep_alive(bots, &mut nonce).await?,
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
    go: tokio::sync::watch::Receiver<bool>,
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

    let mut counts = Counts {
        watch: config.watch,
        ..Counts::default()
    };
    // Round 0's first plies are the warm-up: the match is live, seated, started
    // and has accepted real input before the resident set is sampled. The same
    // round then holds the pair at the measurement barrier, so the match stays
    // live and in a round until the whole run is seated ([`Barrier`]).
    let mut barrier = Barrier {
        pair,
        ready,
        go,
        setup: Some(setup),
    };
    let opening = round_start(&mut bots, 0, 0).await?;
    let outcome = play_round(
        &mut bots,
        &party,
        0,
        &RoundPlan {
            round: 0,
            game: &opening.game,
            first: &opening.first,
            plies: WARMUP_PLIES,
            measured: false,
        },
        u64::from(pair as u32),
        &mut counts,
        Some(&mut barrier),
    )
    .await?;
    let mut over = matches!(outcome, RoundOutcome::Finished | RoundOutcome::Closed);

    for round in 1..ROUNDS {
        if over {
            break;
        }
        // Each round's first mover is its own `RoundStarting`, and the break
        // before it is the engine's own (RND-15).
        let opening = round_start(&mut bots, 0, round).await?;
        let outcome = play_round(
            &mut bots,
            &party,
            0,
            &RoundPlan {
                round,
                game: &opening.game,
                first: &opening.first,
                plies: PLIES_PER_ROUND,
                measured: true,
            },
            u64::from(pair as u32),
            &mut counts,
            None,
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
    /// Client-visible time from sending an action until receiving its echo.
    client_roundtrips_us: Vec<u64>,
    /// Print the round, the game, each move and each frame (SMG_WATCH=1).
    watch: bool,
}

/// PERF-2: the memory one live match costs, in KiB — the resident set with `N`
/// matches live minus the resident set with none, over `N`.
fn memory_per_match_kib(measurement: &Measurement) -> u64 {
    measurement
        .rss_live_kib
        .saturating_sub(measurement.rss_idle_kib)
        / measurement.matches.max(1) as u64
}

/// Print the numbers T4.4 exists to produce.
fn report(measurement: &Measurement) {
    let memory_per_match_kib = memory_per_match_kib(measurement);
    println!(
        "    matches={} live_end={} rss_live={}KiB rss_idle={}KiB memory_per_match={}KiB inputs={} rejected={} matches_played={}",
        measurement.matches,
        measurement.live_end_matches,
        measurement.rss_live_kib,
        measurement.rss_idle_kib,
        memory_per_match_kib,
        measurement.inputs_sent,
        measurement.inputs_rejected,
        measurement.matches_played
    );
    for game in &measurement.games {
        let measured = game.samples;
        let mean_us = if measured == 0 {
            0.0
        } else {
            game.sum_seconds * 1_000_000.0 / measured as f64
        };
        println!(
            "    tick_latency game={} rounds={} samples={measured} mean={mean_us:.1}us p50={} p99={} p999={}",
            game.game,
            game.rounds,
            quantile_text(quantile_us(&game.buckets, 0.50)),
            quantile_text(quantile_us(&game.buckets, 0.99)),
            quantile_text(quantile_us(&game.buckets, 0.999))
        );
    }
    let seconds = measurement.window.as_secs_f64().max(f64::EPSILON);
    println!(
        "    window={:.2}s inputs_per_second={:.0}",
        measurement.window.as_secs_f64(),
        measurement.inputs_sent as f64 / seconds
    );
    println!(
        "    client_roundtrip samples={} p50={}us p99={}us p999={}us",
        measurement.client_roundtrips_us.len(),
        percentile_us(&measurement.client_roundtrips_us, 0.50),
        percentile_us(&measurement.client_roundtrips_us, 0.99),
        percentile_us(&measurement.client_roundtrips_us, 0.999)
    );
    println!(
        "    server_turnaround samples={} p50={} p99={} p999={}",
        measurement.server_turnaround_samples,
        quantile_text(quantile_us(&measurement.server_turnaround_buckets, 0.50)),
        quantile_text(quantile_us(&measurement.server_turnaround_buckets, 0.99)),
        quantile_text(quantile_us(&measurement.server_turnaround_buckets, 0.999))
    );
    println!(
        "    cores={} mem_total={}KiB",
        measurement.cores, measurement.mem_total_kib
    );
    println!("    sockstat {}", measurement.sockstat);
    let cores = measurement.cores.max(1) as f64;
    println!(
        "    cpu server={:.2}s ({:.0}% of one core, {:.0}% of the machine) harness={:.2}s ({:.0}% of one core)",
        measurement.server_cpu_seconds,
        measurement.server_cpu_seconds / seconds * 100.0,
        measurement.server_cpu_seconds / seconds / cores * 100.0,
        measurement.harness_cpu_seconds,
        measurement.harness_cpu_seconds / seconds * 100.0
    );
    let bots = measurement.matches.saturating_mul(2);
    println!(
        "    bots={bots} local_first={} local_last={}",
        local_addr(0),
        local_addr(bots.saturating_sub(1)),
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

/// Linux reports `/proc/<pid>/stat` times in `USER_HZ` ticks, 100 per second on
/// every architecture this project builds for (`proc(5)`); `CLK_TCK` agrees.
const USER_HZ: f64 = 100.0;

/// The CPU time one process has used, from `/proc/<pid>/stat` fields 14 and 15.
///
/// The command field can hold spaces and brackets, so the parse starts after the
/// last `)`: from there the state is field 3, which makes `utime` index 11.
fn cpu_seconds(pid: u32) -> Result<f64, LoadError> {
    let path = format!("/proc/{pid}/stat");
    let stat =
        std::fs::read_to_string(&path).map_err(|error| LoadError::io(path.as_str(), error))?;
    cpu_ticks(&stat)
        .map(|ticks| ticks as f64 / USER_HZ)
        .ok_or_else(|| LoadError::Child("the process's stat line has no times".to_owned()))
}

/// The user plus system ticks of a `/proc/<pid>/stat` line, `None` if truncated.
fn cpu_ticks(stat: &str) -> Option<u64> {
    let (_, tail) = stat.rsplit_once(')')?;
    let fields: Vec<&str> = tail.split_whitespace().collect();
    let user: u64 = fields.get(11)?.parse().ok()?;
    let system: u64 = fields.get(12)?.parse().ok()?;
    Some(user + system)
}

/// One field of `/proc/meminfo`, in KiB.
fn meminfo_kib(field_name: &str) -> Result<u64, LoadError> {
    let path = "/proc/meminfo";
    let text = std::fs::read_to_string(path).map_err(|error| LoadError::io(path, error))?;
    meminfo_field(&text, field_name)
        .ok_or_else(|| LoadError::Child(format!("{path} has no {field_name}")))
}

/// Read `MemTotal: 32449436 kB` out of `/proc/meminfo`'s text.
fn meminfo_field(text: &str, field_name: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let value = line.strip_prefix(field_name)?.strip_prefix(':')?;
        value.split_whitespace().next()?.parse().ok()
    })
}

/// The kernel's socket counters, as `/proc/net/sockstat` prints them.
#[derive(Debug, Default, Clone, Copy)]
struct Sockstat {
    /// `sockets: used`.
    used: u64,
    /// `TCP: inuse`, sockets in use.
    tcp_inuse: u64,
    /// `TCP: orphan`, sockets with no owner.
    tcp_orphan: u64,
    /// `TCP: tw`, sockets in `TIME_WAIT`.
    tcp_tw: u64,
    /// `TCP: alloc`, allocated TCP sockets.
    tcp_alloc: u64,
    /// `TCP: mem`, pages of TCP memory.
    tcp_mem: u64,
}

/// The machine's socket counters, read from `/proc/net/sockstat`.
fn sockstat() -> Result<Sockstat, LoadError> {
    let path = "/proc/net/sockstat";
    let text = std::fs::read_to_string(path).map_err(|error| LoadError::io(path, error))?;
    Ok(parse_sockstat(&text))
}

/// Pick the counters this run reports out of `/proc/net/sockstat`'s text.
fn parse_sockstat(text: &str) -> Sockstat {
    let mut counters = Sockstat::default();
    for line in text.lines() {
        let mut words = line.split([':', ' ']).filter(|word| !word.is_empty());
        let Some(owner) = words.next() else {
            continue;
        };
        while let (Some(name), Some(value)) = (words.next(), words.next()) {
            let Ok(value) = value.parse::<u64>() else {
                continue;
            };
            match (owner, name) {
                ("sockets", "used") => counters.used = value,
                ("TCP", "inuse") => counters.tcp_inuse = value,
                ("TCP", "orphan") => counters.tcp_orphan = value,
                ("TCP", "tw") => counters.tcp_tw = value,
                ("TCP", "alloc") => counters.tcp_alloc = value,
                ("TCP", "mem") => counters.tcp_mem = value,
                _ => {}
            }
        }
    }
    counters
}

/// The sample at `quantile` of a sorted microsecond series (`0` when empty).
fn percentile_us(sorted: &[u64], quantile: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (quantile * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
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

/// The `_bucket{le=...}` samples of `histogram_name`, cumulative.
///
/// The order is the exposition's own: `le` ascending, then `+Inf`.
fn latency_buckets(metrics: &str, histogram_name: &str) -> Vec<(String, u64)> {
    let prefix = format!("{histogram_name}_bucket{{le=\"");
    let mut buckets = Vec::new();
    for line in metrics.lines() {
        let Some(rest) = line.strip_prefix(&prefix) else {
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

/// Render the captured socket counters as one line of `key=value` pairs.
fn format_sockstat(counters: Sockstat) -> String {
    format!(
        "sockets_used={} TCP_inuse={} TCP_orphan={} TCP_tw={} TCP_alloc={} TCP_mem={}",
        counters.used,
        counters.tcp_inuse,
        counters.tcp_orphan,
        counters.tcp_tw,
        counters.tcp_alloc,
        counters.tcp_mem
    )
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
/// `0` means no sample reached that quantile. `None` means the quantile falls in
/// the exposition's `+Inf` bucket: every finite bound was exceeded, and casting
/// infinity to microseconds would print a number the run never measured.
fn quantile_us(buckets: &[(String, u64)], quantile: f64) -> Option<u64> {
    let total = buckets.last().map_or(0, |(_, count)| *count);
    if total == 0 {
        return Some(0);
    }
    let wanted = (quantile * total as f64).ceil() as u64;
    for (bound, count) in buckets {
        if *count >= wanted {
            return bound
                .parse::<f64>()
                .ok()
                .filter(|seconds| seconds.is_finite())
                .map(|seconds| (seconds * 1_000_000.0).ceil() as u64);
        }
    }
    None
}

/// Render one quantile for the report, naming the `+Inf` bucket instead of a
/// number it does not have.
fn quantile_text(microseconds: Option<u64>) -> String {
    match microseconds {
        Some(us) => format!("{us}us"),
        None => "above-last-bucket".to_owned(),
    }
}

/// One game's share of the measured window (LAT-2, OBS-3, RND-4).
#[derive(Default)]
struct GameTicks {
    /// The `game` label, exactly as the server spells it.
    game: String,
    /// This window's cumulative buckets, `+Inf` last.
    buckets: Vec<(String, u64)>,
    /// This window's accepted inputs, which are the observations.
    samples: u64,
    /// This window's latency sum, in seconds.
    sum_seconds: f64,
    /// This window's rounds of that game.
    rounds: u64,
}

/// The value of one label inside a `{name="value",...}` label set.
fn label_value<'a>(labels: &'a str, name: &str) -> Option<&'a str> {
    let rest = labels.split_once(&format!("{name}=\""))?.1;
    rest.split_once('"').map(|(value, _)| value)
}

/// Every per-game series of one scrape, keyed by the `game` label (OBS-3).
///
/// The tick histogram is labelled by game and has no unlabelled series, so one
/// game's buckets, sum and count are three lines that share a label; the rounds
/// counter of `RND-4` is another family and lands in the same entry. A game that
/// has not been played yet simply has no entry.
fn game_series(metrics: &str) -> BTreeMap<String, GameTicks> {
    let mut series: BTreeMap<String, GameTicks> = BTreeMap::new();
    for line in metrics.lines() {
        // `smg_tick_latency_seconds_bucket{game="x",le="0.001"} 3`, with the
        // family's `_sum` and `_count`, then `smg_game_selection_total{game="x"} 7`.
        let Some(rest) = line
            .strip_prefix("smg_tick_latency_seconds")
            .or_else(|| line.strip_prefix("smg_game_selection_total"))
        else {
            continue;
        };
        let Some((kind, labelled)) = rest.split_once('{') else {
            continue;
        };
        let Some((labels, value)) = labelled.split_once("} ") else {
            continue;
        };
        let Some(game) = label_value(labels, "game") else {
            continue;
        };
        let Ok(value) = value.trim().parse::<f64>() else {
            continue;
        };
        let entry = series.entry(game.to_owned()).or_insert_with(|| GameTicks {
            game: game.to_owned(),
            ..GameTicks::default()
        });
        match kind {
            // The rounds counter's line has no family suffix at all.
            "" => entry.rounds = value as u64,
            "_bucket" => {
                if let Some(bound) = label_value(labels, "le") {
                    entry.buckets.push((bound.to_owned(), value as u64));
                }
            }
            "_sum" => entry.sum_seconds = value,
            _ => entry.samples = value as u64,
        }
    }
    series
}

/// The measured window alone: the final scrape minus the barrier's, per game.
///
/// A game the barrier had not seen keeps its whole series, because none of its
/// samples predate the window. A game whose bucket set changed between the two
/// scrapes is a harness error, not a number ([`subtract_buckets`]).
fn subtract_game_series(
    after: &BTreeMap<String, GameTicks>,
    before: &BTreeMap<String, GameTicks>,
) -> Result<Vec<GameTicks>, LoadError> {
    after
        .iter()
        .map(|(game, series)| {
            let previous = before.get(game);
            Ok(GameTicks {
                game: game.clone(),
                buckets: match previous {
                    Some(previous) => subtract_buckets(&series.buckets, &previous.buckets)?,
                    None => series.buckets.clone(),
                },
                samples: series
                    .samples
                    .saturating_sub(previous.map_or(0, |past| past.samples)),
                sum_seconds: series.sum_seconds - previous.map_or(0.0, |past| past.sum_seconds),
                rounds: series
                    .rounds
                    .saturating_sub(previous.map_or(0, |past| past.rounds)),
            })
        })
        .collect()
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

/// This round's own `RoundStarting`, as one seat reported it (RND-4, RND-11).
struct RoundStart {
    /// The game the engine selected for this round.
    game: String,
    /// The round's first mover, which every game seats as seat 0 (GME-3).
    first: String,
}

/// Wait for the `round`-th `RoundStarting` on `bot` and read its game and first
/// mover.
async fn read_round_start(
    bot: &mut Bot,
    index: usize,
    round: u32,
) -> Result<RoundStart, LoadError> {
    let (participants, game) = bot
        .read_until(
            |message| match message {
                ServerMessage::RoundStarting {
                    round_index,
                    game_id,
                    participants,
                    ..
                } if *round_index == round => Some((participants.clone(), game_id.0.clone())),
                _ => None,
            },
            READ_BOUND,
            "a round to start",
        )
        .await
        .map_err(|source| LoadError::Bot { bot: index, source })?;
    if participants.len() != 2 {
        return Err(LoadError::Protocol {
            bot: index,
            message: format!("a round started with {} participants", participants.len()),
        });
    }
    let first = participants
        .first()
        .map(player_text)
        .ok_or_else(|| LoadError::Protocol {
            bot: index,
            message: "a round started without participants".to_owned(),
        })?;
    Ok(RoundStart { game, first })
}

/// Read this round's `RoundStarting` on both seats and return their agreement.
///
/// The two copies must agree on the game and the first mover (RND-11), because
/// the harness mirrors that game's position and would otherwise desync from the
/// engine and send moves it refuses.
async fn round_start(bots: &mut [Bot], pair: usize, round: u32) -> Result<RoundStart, LoadError> {
    let host_index = pair * 2;
    let guest_index = host_index + 1;
    let host = read_round_start(&mut bots[host_index], host_index, round).await?;
    let guest = read_round_start(&mut bots[guest_index], guest_index, round).await?;
    if host.game != guest.game || host.first != guest.first {
        return Err(LoadError::Protocol {
            bot: guest_index,
            message: "the two seats disagree on this round's game or first mover (RND-11)"
                .to_owned(),
        });
    }
    Ok(host)
}

/// What one round needs beyond its seats and its counters.
struct RoundPlan<'a> {
    /// The round's slot number.
    round: u32,
    /// The game the engine picked for it (RND-4).
    game: &'a str,
    /// The round's first mover, as `RoundStarting` named it.
    first: &'a str,
    /// How many plies to play before the side to move resigns.
    plies: usize,
    /// Whether this round's moves are inside the measured latency window.
    measured: bool,
}

/// Play `plies` moves of a round whose game is `game` and whose first mover is
/// `first`, in seat order.
///
/// The moves come from a real [`Board`] of that game in the order `first` fixes,
/// and every one is applied locally before it is sent, so the bytes the engine
/// sees are exactly a legal move of the round's game and the LAT-2 interval is
/// taken for each. The round ends inside this call: either the position ends it,
/// or the player to move resigns once the harness has played its plies.
///
/// With a `barrier` the round instead holds there once the plies are played, and
/// only resigns when the run opens the gate: that is round 0's warm-up, which is
/// what keeps every match live and in a round until the resident set is sampled
/// ([`Barrier`]).
async fn play_round(
    bots: &mut [Bot],
    party: &Party,
    pair: usize,
    plan: &RoundPlan<'_>,
    seed: u64,
    counts: &mut Counts,
    barrier: Option<&mut Barrier>,
) -> Result<RoundOutcome, LoadError> {
    let RoundPlan {
        round,
        game,
        first,
        plies,
        measured,
    } = *plan;
    // A watched round plays a real game; a measured round stays short.
    let plies = if counts.watch {
        plies.max(WATCH_PLIES)
    } else {
        plies
    };
    let host_index = pair * 2;
    let guest_index = host_index + 1;
    let protocol = |message: String| LoadError::Protocol {
        bot: host_index,
        message,
    };

    let mut board = Board::new(game).map_err(protocol)?;
    if counts.watch {
        println!("round {round}: game={game} first_mover={first}");
    }
    let mut sent = 0;
    while sent < plies && !board.is_finished() {
        let seat = usize::from(board.side_to_move());
        let action = board
            .pick(seed, u32::try_from(sent).unwrap_or(u32::MAX))
            .map_err(protocol)?;
        if counts.watch {
            println!(
                "ply {}: seat {seat} plays {}\n{}",
                sent + 1,
                hex(&action),
                board.render()
            );
        }
        let mover = host_index + party.slot(seat, first);
        let watcher = host_index + party.slot(1 - seat, first);
        let started = Instant::now();
        send_input(&mut bots[mover], mover, &action, counts).await?;
        // Every seat receives the broadcast, so both copies are drained per
        // move: the watcher's copy is the round trip that proves the move
        // landed, and the mover's copy would otherwise pile up ahead of the
        // next event a later step waits for.
        // The mover's echo completes one client's network + server + network
        // path; the separately scraped metric measures only server internals.
        let mover_end = watch(&mut bots[mover], mover, counts).await?;
        if measured {
            counts
                .client_roundtrips_us
                .push(started.elapsed().as_micros().min(u128::from(u64::MAX)) as u64);
        }
        let watcher_end = watch(&mut bots[watcher], watcher, counts).await?;
        sent += 1;
        if let Some(outcome) = mover_end.or(watcher_end) {
            if barrier.is_some() {
                // The warm-up round is what holds this match at the barrier, so a
                // round that ended during its own warm-up plies has already
                // broken the run: stop here rather than wait for a gate this
                // pair can no longer reach.
                return Err(protocol(format!(
                    "the warm-up round ended before the measurement barrier (round {round})"
                )));
            }
            return Ok(outcome);
        }
        if counts.watch {
            // The server's per-connection input limit is 20 a second (SEC-9), so
            // a watched round paces itself instead of replaying at wire speed.
            tokio::time::sleep(WATCH_DELAY).await;
        }
    }
    // The barrier holds a warm-up round open: both seats have moved, so the
    // round is past CLK-6's first-move deadline and stays live on its own clock
    // until the run opens the gate. Nothing else may be awaited here, because
    // the engine runs its slots on its own clock.
    if let Some(barrier) = barrier {
        if board.is_finished() {
            return Err(protocol(format!(
                "the warm-up position ended before the measurement barrier (round {round})"
            )));
        }
        barrier.reach(bots).await?;
    }
    if sent == plies && !board.is_finished() {
        // The position is still playable, so the player to move resigns: the
        // round is scored for the opponent and the next one can start.
        let resigner = host_index + party.slot(usize::from(board.side_to_move()), first);
        send_input(&mut bots[resigner], resigner, &board.resign(), counts).await?;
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
            |message| {
                if counts.watch {
                    println!("frame {index}: {message:?}");
                }
                match message {
                    ServerMessage::GameEvent { .. } => Some(None),
                    ServerMessage::InputRejected { .. } => {
                        refusals += 1;
                        None
                    }
                    ServerMessage::RoundScored { .. } => Some(Some(RoundOutcome::Scored)),
                    ServerMessage::MatchFinished { .. } => Some(Some(RoundOutcome::Finished)),
                    ServerMessage::LobbyClosed { .. } => Some(Some(RoundOutcome::Closed)),
                    _ => None,
                }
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

/// One round's position, mirrored on the harness side (GME-10, REP-2).
///
/// Every game starts from its own initial position and is deterministic, so this
/// mirror reaches exactly the position the engine holds and can send only moves
/// the engine will accept. A rejected input records no tick, so the mirror is
/// what keeps the latency figures honest (LAT-2).
///
/// The five games are one enum because the harness has to name the round's game
/// anyway: `RoundStarting` says which game a round is (RND-4), and the crate
/// boundary rules leave the load test as the one crate that may know all five.
enum Board {
    Chess(chess::rules::ChessState),
    Checkers(checkers::rules::CheckersState),
    Xiangqi(xiangqi::rules::XiangqiState),
    Shogi(shogi::rules::ShogiState),
    Doushouqi(doushouqi::rules::DoushouqiState),
}

impl Board {
    /// A fresh board of `game`, or why this harness cannot play that round.
    fn new(game: &str) -> Result<Self, String> {
        match game {
            chess::GAME_ID => Ok(Self::Chess(chess::rules::ChessState::new())),
            checkers::GAME_ID => Ok(Self::Checkers(checkers::rules::CheckersState::new())),
            xiangqi::GAME_ID => Ok(Self::Xiangqi(xiangqi::rules::XiangqiState::new())),
            shogi::GAME_ID => Ok(Self::Shogi(shogi::rules::ShogiState::new())),
            doushouqi::GAME_ID => Ok(Self::Doushouqi(doushouqi::rules::DoushouqiState::new())),
            other => Err(format!("the engine selected an unknown game: {other}")),
        }
    }

    /// The side to move, which is also the seat that may move (GME-3).
    fn side_to_move(&self) -> u8 {
        match self {
            Self::Chess(state) => state.side_to_move(),
            Self::Checkers(state) => state.side_to_move(),
            Self::Xiangqi(state) => state.side_to_move(),
            Self::Shogi(state) => state.side_to_move(),
            Self::Doushouqi(state) => state.side_to_move(),
        }
    }

    /// Whether the round's position is already over (GME-12).
    fn is_finished(&self) -> bool {
        match self {
            Self::Chess(state) => state.is_finished(),
            Self::Checkers(state) => state.is_finished(),
            Self::Xiangqi(state) => state.is_finished(),
            Self::Shogi(state) => state.is_finished(),
            Self::Doushouqi(state) => state.is_finished(),
        }
    }

    /// Apply one legal move chosen by `(seed, ply)` alone and return its action
    /// bytes, so a pair replays the same random game (RNG-5) through the game's
    /// own codec (GAM-5).
    fn pick(&mut self, seed: u64, ply: u32) -> Result<Vec<u8>, String> {
        match self {
            Self::Chess(state) => {
                let legal = state.legal_moves();
                let mv = legal[choose(&legal, seed, ply, "chess")?];
                let seat = state.side_to_move();
                let _ = state
                    .apply_move(seat, mv)
                    .map_err(|rejected| format!("chess refused its own move: {rejected:?}"))?;
                Ok(chess::codec::encode_action(chess::codec::Action::Move(mv)))
            }
            Self::Checkers(state) => {
                let legal = state.legal_turns();
                let turn = legal[choose(&legal, seed, ply, "checkers")?].clone();
                let seat = state.side_to_move();
                let _ = state
                    .apply_move(seat, &turn)
                    .map_err(|rejected| format!("checkers refused its own turn: {rejected:?}"))?;
                Ok(checkers::codec::encode_action(
                    &checkers::codec::Action::Turn(turn),
                ))
            }
            Self::Xiangqi(state) => {
                let legal = state.legal_moves();
                let mv = legal[choose(&legal, seed, ply, "xiangqi")?];
                let seat = state.side_to_move();
                let _ = state
                    .apply_move(seat, mv)
                    .map_err(|rejected| format!("xiangqi refused its own move: {rejected:?}"))?;
                Ok(xiangqi::codec::encode_action(xiangqi::codec::Action::Move(
                    mv,
                )))
            }
            Self::Shogi(state) => {
                let legal = state.legal_moves();
                let mv = legal[choose(&legal, seed, ply, "shogi")?];
                let seat = state.side_to_move();
                let _ = state
                    .apply_move(seat, mv)
                    .map_err(|rejected| format!("shogi refused its own move: {rejected:?}"))?;
                Ok(shogi::codec::encode_action(shogi::codec::Action::Move(mv)))
            }
            Self::Doushouqi(state) => {
                let legal = state.legal_moves();
                let mv = legal[choose(&legal, seed, ply, "doushouqi")?];
                let seat = state.side_to_move();
                let _ = state
                    .apply_move(seat, mv)
                    .map_err(|rejected| format!("doushouqi refused its own move: {rejected:?}"))?;
                Ok(doushouqi::codec::encode_action(
                    doushouqi::codec::Action::Move(mv),
                ))
            }
        }
    }

    /// The resign action of the round's game (GME-4).
    fn resign(&self) -> Vec<u8> {
        match self {
            Self::Chess(_) => chess::codec::encode_action(chess::codec::Action::Resign),
            Self::Checkers(_) => checkers::codec::encode_action(&checkers::codec::Action::Resign),
            Self::Xiangqi(_) => xiangqi::codec::encode_action(xiangqi::codec::Action::Resign),
            Self::Shogi(_) => shogi::codec::encode_action(shogi::codec::Action::Resign),
            Self::Doushouqi(_) => doushouqi::codec::encode_action(doushouqi::codec::Action::Resign),
        }
    }

    /// The board as ASCII, so `SMG_WATCH=1` shows a position a human can read.
    ///
    /// Upper case is the first mover's pieces and lower case the second's, which
    /// is the convention every game here already uses in its own notation.
    fn render(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        match self {
            Self::Chess(state) => {
                let position = state.position();
                for rank in (0..8u8).rev() {
                    let mut line = format!("{} ", rank + 1);
                    for file in 0..8u8 {
                        let square = chess::state::make_square(file, rank);
                        let symbol = match position.piece_at(square) {
                            Some((colour, piece)) => {
                                let letter = match piece {
                                    chess::state::Piece::Pawn => 'p',
                                    chess::state::Piece::Knight => 'n',
                                    chess::state::Piece::Bishop => 'b',
                                    chess::state::Piece::Rook => 'r',
                                    chess::state::Piece::Queen => 'q',
                                    chess::state::Piece::King => 'k',
                                };
                                if colour == chess::state::WHITE {
                                    letter.to_ascii_uppercase()
                                } else {
                                    letter
                                }
                            }
                            None => '.',
                        };
                        line.push(symbol);
                        line.push(' ');
                    }
                    lines.push(line);
                }
                lines.push("  a b c d e f g h".to_owned());
            }
            Self::Checkers(state) => {
                let position = state.position();
                for row in (0..8i8).rev() {
                    let mut line = String::new();
                    for column in 0..8i8 {
                        let symbol = match checkers::state::square_at(row, column) {
                            Some(square) => match position.piece_at(square) {
                                Some((seat, piece)) => {
                                    let letter = match piece {
                                        checkers::state::Piece::Man => 'm',
                                        checkers::state::Piece::King => 'k',
                                    };
                                    if seat == checkers::state::RED {
                                        letter.to_ascii_uppercase()
                                    } else {
                                        letter
                                    }
                                }
                                None => '.',
                            },
                            None => ' ',
                        };
                        line.push(symbol);
                        line.push(' ');
                    }
                    lines.push(line);
                }
            }
            Self::Xiangqi(state) => {
                let position = state.position();
                for rank in (0..10u8).rev() {
                    let mut line = format!("{} ", rank + 1);
                    for file in 0..9u8 {
                        let square = xiangqi::state::make_square(file, rank);
                        let symbol = match position.piece_at(square) {
                            Some((side, piece)) => {
                                let letter = match piece {
                                    xiangqi::state::Piece::General => 'k',
                                    xiangqi::state::Piece::Advisor => 'a',
                                    xiangqi::state::Piece::Elephant => 'b',
                                    xiangqi::state::Piece::Horse => 'n',
                                    xiangqi::state::Piece::Chariot => 'r',
                                    xiangqi::state::Piece::Cannon => 'c',
                                    xiangqi::state::Piece::Soldier => 'p',
                                };
                                if side == xiangqi::state::RED {
                                    letter.to_ascii_uppercase()
                                } else {
                                    letter
                                }
                            }
                            None => '.',
                        };
                        line.push(symbol);
                        line.push(' ');
                    }
                    lines.push(line);
                }
                lines.push("   a b c d e f g h i".to_owned());
            }
            Self::Shogi(state) => {
                let position = state.position();
                for rank in (0..9u8).rev() {
                    let mut line = String::new();
                    for file in (0..9u8).rev() {
                        let square = rank * 9 + file;
                        let cell = match position.piece_at(square) {
                            Some(piece) => {
                                let letter = match piece.kind {
                                    shogi::state::PieceKind::Pawn => 'p',
                                    shogi::state::PieceKind::Lance => 'l',
                                    shogi::state::PieceKind::Knight => 'n',
                                    shogi::state::PieceKind::Silver => 's',
                                    shogi::state::PieceKind::Gold => 'g',
                                    shogi::state::PieceKind::Bishop => 'b',
                                    shogi::state::PieceKind::Rook => 'r',
                                    shogi::state::PieceKind::King => 'k',
                                };
                                let cased = if piece.owner == shogi::state::SENTE {
                                    letter.to_ascii_uppercase()
                                } else {
                                    letter
                                };
                                if piece.promoted {
                                    format!("+{cased}")
                                } else {
                                    format!("{cased} ")
                                }
                            }
                            None => " .".to_owned(),
                        };
                        line.push_str(&cell);
                    }
                    lines.push(line);
                }
            }
            Self::Doushouqi(state) => {
                let position = state.position();
                for rank in (0..9u8).rev() {
                    let mut line = format!("{} ", rank + 1);
                    for file in 0..7u8 {
                        let square = doushouqi::state::make_square(file, rank);
                        let symbol = match position.piece_at(square) {
                            Some(piece) => {
                                let letter = match piece.animal {
                                    doushouqi::state::Animal::Rat => 'r',
                                    doushouqi::state::Animal::Cat => 'c',
                                    doushouqi::state::Animal::Dog => 'd',
                                    doushouqi::state::Animal::Wolf => 'w',
                                    doushouqi::state::Animal::Leopard => 'p',
                                    doushouqi::state::Animal::Tiger => 't',
                                    doushouqi::state::Animal::Lion => 'l',
                                    doushouqi::state::Animal::Elephant => 'e',
                                };
                                if piece.side == doushouqi::state::WHITE {
                                    letter.to_ascii_uppercase()
                                } else {
                                    letter
                                }
                            }
                            None => '.',
                        };
                        line.push(symbol);
                        line.push(' ');
                    }
                    lines.push(line);
                }
                lines.push("  a b c d e f g".to_owned());
            }
        }
        lines.join("\n")
    }
}

/// One item of `items`, chosen by `(seed, ply)` alone (RNG-5).
fn choose<T>(items: &[T], seed: u64, ply: u32, game: &str) -> Result<usize, String> {
    if items.is_empty() {
        return Err(format!("{game}: a playable position with no legal move"));
    }
    Ok(uniform_index(
        &mut chacha_from_seed(seed, u64::from(ply)),
        items.len(),
    ))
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
        if let Err(error) = stdin.write_all(sql.as_bytes()) {
            // A psql that died before reading — a stopped container, a wrong
            // `-U` — closes the pipe, and only its stderr says why. Report both
            // instead of the bare `Broken pipe`.
            drop(stdin);
            let finished = child.wait_with_output().map_err(|error| {
                LoadError::Fixture(format!("psql could not be read back: {error}"))
            })?;
            return Err(LoadError::Fixture(format!(
                "the fixture could not be sent: {error}; psql said: {}",
                String::from_utf8_lossy(&finished.stderr).trim()
            )));
        }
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

/// Render a game input's bytes as lowercase hex, the way the wire carries them.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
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

    /// T-PERF-1 (PERF-1): a small run sets up in a few waves, and the number of
    /// pairs setting up at once stays inside the accept backlog and above the
    /// floor that keeps the gateway's serial accept loop busy.
    #[test]
    fn t_perf_1_setup_concurrency_is_clamped_for_large_and_small_runs() {
        // TEST: T-PERF-1
        // REQ: PERF-1
        assert_eq!(setup_concurrency(50_000), MAX_SETUP_CONCURRENCY);
        assert_eq!(setup_concurrency(10_000), MAX_SETUP_CONCURRENCY);
        assert_eq!(setup_concurrency(1_000), 334);
        assert_eq!(setup_concurrency(2), MIN_SETUP_CONCURRENCY);
    }

    /// T-PERF-1 (PERF-1): the round the measurement barrier holds open has to
    /// outlast the seating, and both seats must have moved in it, or CLK-6's
    /// 30 s first-move deadline ends the round while the run is still seating.
    #[test]
    fn t_perf_1_the_held_round_outlasts_the_seating() {
        // TEST: T-PERF-1
        // REQ: PERF-1
        assert!(WARMUP_PLIES >= 2, "both seats move in the warm-up round");
        // The engine accepts `1..=3600` (crates/engine/src/lobby.rs) and a
        // PlayerClocks round splits the limit between the two seats, so a held
        // round lives on at least half of it.
        assert!((1..=3600).contains(&ROUND_TIME_LIMIT_SECS));
        assert!(ROUND_TIME_LIMIT_SECS / 2 >= 1_800);
        assert!(ROUNDS >= 2, "a measured round follows the warm-up round");
    }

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
            latency_buckets(metrics, "smg_tick_latency_seconds"),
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
    /// T-LAT-5 (LAT-2, OBS-3): one scrape carries independent labelled latency
    /// buckets, sums and counts for every game; the measurement subtracts each
    /// game's own barrier, not a pooled total.
    #[test]
    fn t_lat_5_tick_latency_is_read_and_subtracted_per_game() {
        // TEST: T-LAT-5
        // REQ: LAT-2, OBS-3
        let before = r#"smg_tick_latency_seconds_bucket{game="chess",le="0.001"} 2
smg_tick_latency_seconds_bucket{game="chess",le="+Inf"} 2
smg_tick_latency_seconds_sum{game="chess"} 0.001
smg_tick_latency_seconds_count{game="chess"} 2
smg_tick_latency_seconds_bucket{game="shogi",le="0.001"} 0
smg_tick_latency_seconds_bucket{game="shogi",le="+Inf"} 1
smg_tick_latency_seconds_sum{game="shogi"} 0.01
smg_tick_latency_seconds_count{game="shogi"} 1
smg_game_selection_total{game="chess"} 4
smg_game_selection_total{game="shogi"} 1
"#;
        let after = r#"smg_tick_latency_seconds_bucket{game="chess",le="0.001"} 7
smg_tick_latency_seconds_bucket{game="chess",le="+Inf"} 8
smg_tick_latency_seconds_sum{game="chess"} 0.004
smg_tick_latency_seconds_count{game="chess"} 8
smg_tick_latency_seconds_bucket{game="shogi",le="0.001"} 0
smg_tick_latency_seconds_bucket{game="shogi",le="+Inf"} 1
smg_tick_latency_seconds_sum{game="shogi"} 0.01
smg_tick_latency_seconds_count{game="shogi"} 1
smg_tick_latency_seconds_bucket{game="xiangqi",le="+Inf"} 3
smg_tick_latency_seconds_sum{game="xiangqi"} 0.03
smg_tick_latency_seconds_count{game="xiangqi"} 3
smg_game_selection_total{game="chess"} 9
smg_game_selection_total{game="shogi"} 1
smg_game_selection_total{game="xiangqi"} 3
"#;
        let measured = subtract_game_series(&game_series(after), &game_series(before))
            .expect("TEST: a game's buckets retain their labels");
        assert_eq!(measured.len(), 3);
        let chess = measured
            .iter()
            .find(|game| game.game == "chess")
            .expect("TEST: chess");
        assert_eq!(chess.samples, 6);
        assert_eq!(chess.rounds, 5);
        assert_eq!(chess.buckets.last(), Some(&("+Inf".to_owned(), 6)));
        let shogi = measured
            .iter()
            .find(|game| game.game == "shogi")
            .expect("TEST: shogi");
        assert_eq!(shogi.samples, 0, "the barrier's warm-up is not measured");
        assert_eq!(shogi.rounds, 0);
        let xiangqi = measured
            .iter()
            .find(|game| game.game == "xiangqi")
            .expect("TEST: xiangqi");
        assert_eq!(
            xiangqi.samples, 3,
            "a game first seen after the barrier keeps all its samples"
        );
        assert_eq!(xiangqi.rounds, 3);
    }

    /// T-PERF-1 (PERF-2): the memory figure is the difference between the live
    /// and idle resident sets, divided by the live match count.
    #[test]
    fn t_perf_1_memory_per_match_is_the_live_minus_idle_delta() {
        // TEST: T-PERF-1
        // REQ: PERF-2
        let measurement = Measurement {
            matches: 1_000,
            live_end_matches: 1_000,
            rss_idle_kib: 20_000,
            rss_live_kib: 120_000,
            games: Vec::new(),
            inputs_sent: 0,
            inputs_rejected: 0,
            matches_played: 0,
            window: Duration::from_secs(1),
            server_cpu_seconds: 0.0,
            harness_cpu_seconds: 0.0,
            cores: 8,
            mem_total_kib: 0,
            sockstat: String::new(),
            server_turnaround_buckets: Vec::new(),
            server_turnaround_samples: 0,
            client_roundtrips_us: Vec::new(),
        };
        let per_match = memory_per_match_kib(&measurement);
        assert_eq!(
            per_match, 100,
            "PERF-2: 100 KiB per match is the target this figure is compared with"
        );
    }

    /// T-PERF-1 (LAT-2, OBS-3): the harness plays warm-up plies before every
    /// match is live, so the reported latency must be the measured traffic alone.
    #[test]
    fn t_perf_1_the_latency_window_excludes_the_warm_up() {
        // TEST: T-PERF-1
        // REQ: LAT-2, OBS-3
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
            Some(1_000),
            "the p50 (ceil of 6.5) needs 7 samples, which the 1 ms bucket has"
        );
        assert_eq!(
            quantile_us(&buckets, 0.99),
            Some(10_000),
            "the p99 (ceil of 12.87) needs 13 samples, so the 10 ms bucket has it"
        );
        let overflowing = vec![("0.0001".to_owned(), 1), ("+Inf".to_owned(), 13)];
        assert_eq!(
            quantile_us(&overflowing, 0.99),
            None,
            "a quantile in the `+Inf` bucket has no finite figure to report"
        );
        assert_eq!(quantile_text(None), "above-last-bucket");
        assert_eq!(quantile_us(&[], 0.99), Some(0), "no buckets, no figure");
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
            watch: false,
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

    /// The legal-move bot uses each codec and replays the same move sequence for
    /// a fixed seed (T-GME-10, REP-2).
    #[test]
    fn t_gme_10_legal_random_bot_replays_its_moves() {
        // TEST: T-GME-10
        // REQ: GME-10, RNG-5
        fn playout(game: &str) -> Vec<Vec<u8>> {
            let mut board = Board::new(game).expect("TEST: known game");
            let mut moves = Vec::new();
            for ply in 0..8 {
                if board.is_finished() {
                    break;
                }
                moves.push(board.pick(17, ply).expect("TEST: legal move"));
            }
            moves
        }

        for game in [
            chess::GAME_ID,
            checkers::GAME_ID,
            xiangqi::GAME_ID,
            shogi::GAME_ID,
            doushouqi::GAME_ID,
        ] {
            let first = playout(game);
            assert_eq!(
                first,
                playout(game),
                "{game}: a seed replays the same moves"
            );
            assert!(!first.is_empty(), "{game}: started with a legal move");
            assert!(
                first.iter().all(|action| action[0] == 0),
                "{game}: only legal move actions"
            );
        }
    }

    /// T-PERF-1 (PERF-1): the host counters and the client percentile are parsed
    /// from fixed text, so a matching answer cannot come from the same code path.
    #[test]
    fn t_perf_1_host_counters_and_client_percentiles_parse_known_values() {
        // TEST: T-PERF-1
        // REQ: PERF-2
        let meminfo = "MemTotal:       32768 kB\nMemAvailable:   16384 kB\n";
        assert_eq!(meminfo_field(meminfo, "MemTotal"), Some(32_768));
        assert_eq!(meminfo_field(meminfo, "MemAvailable"), Some(16_384));
        assert_eq!(meminfo_field(meminfo, "SwapTotal"), None);

        let text = "sockets: used 42\nTCP: inuse 7 orphan 2 tw 3 alloc 9 mem 4\n";
        let counters = parse_sockstat(text);
        assert_eq!(counters.used, 42);
        assert_eq!(counters.tcp_inuse, 7);
        assert_eq!(counters.tcp_orphan, 2);
        assert_eq!(counters.tcp_tw, 3);
        assert_eq!(counters.tcp_alloc, 9);
        assert_eq!(counters.tcp_mem, 4);

        let roundtrips = [120_u64, 340, 890, 1_500];
        assert_eq!(percentile_us(&roundtrips, 0.50), 340);
        assert_eq!(percentile_us(&roundtrips, 0.99), 1_500);
        assert_eq!(percentile_us(&roundtrips, 1.0), 1_500);
        assert_eq!(percentile_us(&[], 0.99), 0);
    }
}
