//! In-house metrics (OBS-3, LAT-2, PLAN 1.5, T3.2).
//!
//! Counters, one gauge and small fixed-bucket histograms, all over atomics so
//! recording never blocks the tick path. [`Metrics::render`] writes the
//! Prometheus text exposition format (OBS-4 leaves the transport to us, so
//! `/metrics` serves this on the loopback listener).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::auth::password::HashPool;

/// Bucket bounds for the sub-millisecond latency histograms (LAT-2, PLAN 1.5).
const LATENCY_SECONDS: &[f64] = &[0.000_1, 0.000_25, 0.000_5, 0.001, 0.002_5, 0.005, 0.01];
/// Bucket bounds for one round's wall-clock duration (OBS-3).
const ROUND_SECONDS: &[f64] = &[0.1, 0.5, 1.0, 5.0, 10.0, 30.0, 60.0, 300.0, 900.0];
/// Label slots for the per-game counter, above the number of registered games.
const GAME_SLOTS: usize = 64;

/// Every metric the server records (OBS-3, LAT-2).
pub struct Metrics {
    lobby_created_total: AtomicU64,
    disconnects_total: AtomicU64,
    matches_completed_total: AtomicU64,
    engine_overload_total: AtomicU64,
    task_panics_total: AtomicU64,
    live_matches: AtomicU64,
    game_selection_total: GameCounters,
    round_duration_seconds: Histogram,
    tick_latency_seconds: GameHistograms,
    server_turnaround_seconds: Histogram,
    /// The password-hash pool, bound once at start-up so the SEC-3 queue depth
    /// is read at scrape time instead of sampled on the request path.
    hash_pool: OnceLock<Arc<HashPool>>,
}

impl Metrics {
    /// Create an empty metric set.
    pub fn new() -> Self {
        Self {
            lobby_created_total: AtomicU64::new(0),
            disconnects_total: AtomicU64::new(0),
            matches_completed_total: AtomicU64::new(0),
            engine_overload_total: AtomicU64::new(0),
            task_panics_total: AtomicU64::new(0),
            live_matches: AtomicU64::new(0),
            game_selection_total: GameCounters::new(),
            round_duration_seconds: Histogram::new(
                "smg_round_duration_seconds",
                "Wall-clock duration of one scored round",
                ROUND_SECONDS,
            ),
            tick_latency_seconds: GameHistograms::new(
                "smg_tick_latency_seconds",
                "Engine actor dequeue-to-events latency",
                LATENCY_SECONDS,
            ),
            server_turnaround_seconds: Histogram::new(
                "smg_server_turnaround_seconds",
                "Frame read to frame written turnaround",
                LATENCY_SECONDS,
            ),
            hash_pool: OnceLock::new(),
        }
    }

    /// Attach the hash pool so its queue depth is exposed (OBS-3, SEC-3).
    ///
    /// Called once at start-up. A second call is ignored, so a scrape can only
    /// ever see one pool and the gauge cannot start reporting another server's
    /// backlog.
    pub fn bind_hash_pool(&self, pool: Arc<HashPool>) {
        let _ = self.hash_pool.set(pool);
    }

    /// A lobby was created (OBS-3).
    pub fn lobby_created(&self) {
        self.lobby_created_total.fetch_add(1, Ordering::Relaxed);
    }

    /// A game socket disconnected (OBS-3).
    pub fn disconnect(&self) {
        self.disconnects_total.fetch_add(1, Ordering::Relaxed);
    }

    /// A match reached `MatchFinished` (OBS-3).
    pub fn match_completed(&self) {
        self.matches_completed_total.fetch_add(1, Ordering::Relaxed);
    }

    /// The engine dropped its event stream because it was full (ARC-10, OBS-3).
    ///
    /// ARC-10 makes the engine cancel rather than block, so this counter is the
    /// only signal that a lobby was lost to backpressure instead of to play.
    pub fn engine_overloaded(&self) {
        self.engine_overload_total.fetch_add(1, Ordering::Relaxed);
    }

    /// A supervised task panicked and was isolated (PLAN 1.7).
    pub fn task_panicked(&self) {
        self.task_panics_total.fetch_add(1, Ordering::Relaxed);
    }

    /// Record that `game` was selected for a round (OBS-3).
    pub fn game_selected(&self, game: &str) {
        self.game_selection_total.increment(game);
    }

    /// Set the live-match gauge (OBS-3, admission control).
    pub fn set_live_matches(&self, live: u64) {
        self.live_matches.store(live, Ordering::Relaxed);
    }

    /// Record a scored round's duration (OBS-3).
    pub fn observe_round_duration(&self, duration: Duration) {
        self.round_duration_seconds.observe(duration);
    }

    /// Record the LAT-2 tick latency for one input of `game` (LAT-2, OBS-3,
    /// T-LAT-5).
    pub fn observe_tick_latency(&self, game: &str, duration: Duration) {
        self.tick_latency_seconds.observe(game, duration);
    }

    /// Record the PLAN 1.5 server turnaround for one input.
    pub fn observe_server_turnaround(&self, duration: Duration) {
        self.server_turnaround_seconds.observe(duration);
    }

    /// Render the Prometheus text exposition (OBS-3, OBS-4).
    pub fn render(&self) -> String {
        let mut out = String::new();
        render_counter(
            &mut out,
            "smg_lobby_created_total",
            "Lobbies created",
            &self.lobby_created_total,
        );
        render_counter(
            &mut out,
            "smg_disconnects_total",
            "Game socket disconnects",
            &self.disconnects_total,
        );
        render_counter(
            &mut out,
            "smg_matches_completed_total",
            "Matches completed",
            &self.matches_completed_total,
        );
        render_counter(
            &mut out,
            "smg_engine_overload_total",
            "Lobbies cancelled because the engine event channel was full",
            &self.engine_overload_total,
        );
        render_counter(
            &mut out,
            "smg_task_panics_total",
            "Supervised tasks that panicked",
            &self.task_panics_total,
        );

        out.push_str("# HELP smg_live_matches Live matches currently admitted\n");
        out.push_str("# TYPE smg_live_matches gauge\n");
        out.push_str(&format!(
            "smg_live_matches {}\n",
            self.live_matches.load(Ordering::Relaxed)
        ));

        // SEC-3: the depth of the bounded hash queue. A gauge, not a counter,
        // because the interesting fact is how full the pool is right now.
        let queue_depth = self
            .hash_pool
            .get()
            .map_or(0, |pool: &Arc<HashPool>| pool.queue_depth());
        out.push_str("# HELP smg_hash_pool_queue_depth Password hashes waiting for a slot\n");
        out.push_str("# TYPE smg_hash_pool_queue_depth gauge\n");
        out.push_str(&format!("smg_hash_pool_queue_depth {queue_depth}\n"));
        out.push_str("# HELP smg_game_selection_total Rounds started per game\n");
        out.push_str("# TYPE smg_game_selection_total counter\n");
        for (game, count) in self.game_selection_total.snapshot() {
            out.push_str(&format!(
                "smg_game_selection_total{{game=\"{}\"}} {count}\n",
                escape_label(&game)
            ));
        }

        self.round_duration_seconds.render(&mut out);
        self.tick_latency_seconds.render(&mut out);
        self.server_turnaround_seconds.render(&mut out);
        out
    }
}

impl std::fmt::Debug for Metrics {
    /// `HashPool` holds no `Debug` impl, so the bound pool is reported as its
    /// presence rather than by the semaphore internals.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Metrics")
            .field("live_matches", &self.live_matches.load(Ordering::Relaxed))
            .field("hash_pool_bound", &self.hash_pool.get().is_some())
            .finish_non_exhaustive()
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

/// Counters labelled by `GameId` (OBS-3).
///
/// The label set is discovered at runtime, so each counter owns one slot of a
/// fixed array: the slot claims its label once with [`OnceLock`] and counts
/// with a plain atomic, keeping the recording path lock-free (PLAN 1.5).
#[derive(Debug)]
struct GameCounters {
    slots: Vec<GameSlot>,
}

#[derive(Debug)]
struct GameSlot {
    label: OnceLock<String>,
    count: AtomicU64,
}

impl GameCounters {
    fn new() -> Self {
        Self {
            slots: (0..GAME_SLOTS)
                .map(|_| GameSlot {
                    label: OnceLock::new(),
                    count: AtomicU64::new(0),
                })
                .collect(),
        }
    }

    /// Count one selection of `game`, claiming a free slot on first sight.
    ///
    /// A full table drops the selection: the registry is far smaller than
    /// [`GAME_SLOTS`], and dropping beats blocking or growing on the tick path.
    fn increment(&self, game: &str) {
        for slot in &self.slots {
            match slot.label.get() {
                Some(label) if label == game => {
                    slot.count.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                Some(_) => {}
                None => {
                    if slot.label.set(game.to_owned()).is_ok() {
                        slot.count.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                    // Another thread claimed the slot between the read and the
                    // set; count it when it claimed our label, else keep scanning.
                    if slot.label.get().is_some_and(|label| label == game) {
                        slot.count.fetch_add(1, Ordering::Relaxed);
                        return;
                    }
                }
            }
        }
    }

    /// The `(game, count)` pairs seen so far, sorted by game id.
    fn snapshot(&self) -> Vec<(String, u64)> {
        let mut counts: Vec<(String, u64)> = self
            .slots
            .iter()
            .filter_map(|slot| {
                let label = slot.label.get()?;
                Some((label.clone(), slot.count.load(Ordering::Relaxed)))
            })
            .collect();
        counts.sort();
        counts
    }
}

/// A fixed-bucket histogram in seconds (OBS-3).
#[derive(Debug)]
struct Histogram {
    name: &'static str,
    help: &'static str,
    /// Upper bounds of the finite buckets, strictly increasing.
    bounds: &'static [f64],
    /// Per-bucket observation counts plus one slot for the `+Inf` bucket.
    buckets: Vec<AtomicU64>,
    count: AtomicU64,
    /// Sum in microseconds so the sum stays integer (no float atomics).
    sum_micros: AtomicU64,
}

impl Histogram {
    fn new(name: &'static str, help: &'static str, bounds: &'static [f64]) -> Self {
        let buckets = (0..=bounds.len()).map(|_| AtomicU64::new(0)).collect();
        Self {
            name,
            help,
            bounds,
            buckets,
            count: AtomicU64::new(0),
            sum_micros: AtomicU64::new(0),
        }
    }

    fn observe(&self, duration: Duration) {
        let seconds = duration.as_secs_f64();
        let index = self.bounds.partition_point(|bound| *bound < seconds);
        if let Some(bucket) = self.buckets.get(index) {
            bucket.fetch_add(1, Ordering::Relaxed);
        }
        self.count.fetch_add(1, Ordering::Relaxed);
        self.sum_micros
            .fetch_add(duration.as_micros() as u64, Ordering::Relaxed);
    }

    fn render(&self, out: &mut String) {
        out.push_str(&format!("# HELP {} {}\n", self.name, self.help));
        out.push_str(&format!("# TYPE {} histogram\n", self.name));
        self.render_series(None, out);
    }

    /// Writes the bucket, sum and count series of one family.
    ///
    /// `label` is the single `(name, value)` pair the family carries, or `None`
    /// for an unlabelled family. The `HELP`/`TYPE` header belongs to the family
    /// and is written once by whoever renders it.
    fn render_series(&self, label: Option<(&str, &str)>, out: &mut String) {
        let (bucket_label, series_label) = match label {
            Some((name, value)) => {
                let value = escape_label(value);
                (
                    format!("{name}=\"{value}\","),
                    format!("{{{name}=\"{value}\"}}"),
                )
            }
            None => (String::new(), String::new()),
        };
        let mut cumulative = 0_u64;
        for (index, bound) in self.bounds.iter().enumerate() {
            cumulative += self.bucket_count(index);
            out.push_str(&format!(
                "{}_bucket{{{bucket_label}le=\"{bound}\"}} {cumulative}\n",
                self.name
            ));
        }
        cumulative += self.bucket_count(self.bounds.len());
        out.push_str(&format!(
            "{}_bucket{{{bucket_label}le=\"+Inf\"}} {cumulative}\n",
            self.name
        ));
        out.push_str(&format!(
            "{}_sum{series_label} {}\n",
            self.name,
            seconds_text(self.sum_micros.load(Ordering::Relaxed))
        ));
        out.push_str(&format!(
            "{}_count{series_label} {}\n",
            self.name,
            self.count.load(Ordering::Relaxed)
        ));
    }

    /// One bucket's raw observation count, `0` past the end of the array.
    fn bucket_count(&self, index: usize) -> u64 {
        self.buckets
            .get(index)
            .map_or(0, |bucket| bucket.load(Ordering::Relaxed))
    }
}

/// One LAT-2 histogram family labelled by `GameId` (OBS-3, LAT-2).
///
/// The label set is discovered at runtime, exactly like [`GameCounters`]: each
/// game owns one slot of a fixed array and claims its label once with a
/// [`OnceLock`], so recording stays a plain atomic update on the input path
/// (LAT-3). The labelled series replaces an unlabelled total, which Prometheus
/// reads back with `sum by (le)`.
#[derive(Debug)]
struct GameHistograms {
    name: &'static str,
    help: &'static str,
    slots: Vec<GameHistogramSlot>,
}

/// One game's series: its label, claimed once, and its own buckets.
#[derive(Debug)]
struct GameHistogramSlot {
    label: OnceLock<String>,
    histogram: Histogram,
}

impl GameHistograms {
    fn new(name: &'static str, help: &'static str, bounds: &'static [f64]) -> Self {
        Self {
            name,
            help,
            slots: (0..GAME_SLOTS)
                .map(|_| GameHistogramSlot {
                    label: OnceLock::new(),
                    histogram: Histogram::new(name, help, bounds),
                })
                .collect(),
        }
    }

    /// Record one observation for `game`, claiming a free slot on first sight.
    ///
    /// A full table drops the observation: the registry is far smaller than
    /// [`GAME_SLOTS`], and dropping beats blocking or growing on the tick path.
    fn observe(&self, game: &str, duration: Duration) {
        for slot in &self.slots {
            match slot.label.get() {
                Some(label) if label == game => {
                    slot.histogram.observe(duration);
                    return;
                }
                Some(_) => {}
                None => {
                    if slot.label.set(game.to_owned()).is_ok() {
                        slot.histogram.observe(duration);
                        return;
                    }
                    // Another thread claimed the slot between the read and the
                    // set; record it when it claimed our label, else keep going.
                    if slot.label.get().is_some_and(|label| label == game) {
                        slot.histogram.observe(duration);
                        return;
                    }
                }
            }
        }
    }

    /// Writes one family header and the series of every game seen so far.
    fn render(&self, out: &mut String) {
        out.push_str(&format!("# HELP {} {}\n", self.name, self.help));
        out.push_str(&format!("# TYPE {} histogram\n", self.name));
        for slot in &self.slots {
            if let Some(label) = slot.label.get() {
                slot.histogram.render_series(Some(("game", label)), out);
            }
        }
    }
}

fn render_counter(out: &mut String, name: &str, help: &str, value: &AtomicU64) {
    out.push_str(&format!("# HELP {name} {help}\n"));
    out.push_str(&format!("# TYPE {name} counter\n"));
    out.push_str(&format!("{name} {}\n", value.load(Ordering::Relaxed)));
}

/// Escape a Prometheus label value (backslash, quote and newline).
fn escape_label(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// Format microseconds as seconds with a trailing decimal fraction.
fn seconds_text(micros: u64) -> String {
    if micros.is_multiple_of(1_000_000) {
        format!("{}", micros / 1_000_000)
    } else {
        let fraction = format!("{:06}", micros % 1_000_000);
        format!("{}.{}", micros / 1_000_000, fraction.trim_end_matches('0'))
    }
}
