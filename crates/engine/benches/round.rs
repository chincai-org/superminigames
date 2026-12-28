//! T8.5, VER-31: round simulation with a scripted game and the engine tick
//! loop (RND-5, RND-6, GAM-6, TMR-1 to TMR-3, SCR-2 to SCR-6). Run with
//! `cargo bench -p superminigames-engine`; `scripts/bench.sh` compares the run
//! with the stored baseline.
//!
//! The actor is the async shell around [`RoundRunner`]; the per-input cost the
//! latency budget cares about (LAT-2) is the `submit_input` loop measured here.
//! The scripted game accepts every input, broadcasts one payload and finishes
//! on ply [`PLIES`], so a full round is one fixed sequence of ticks.

use std::hint::black_box;
use std::time::Duration;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use superminigames_core::config::GameFilterMode;
use superminigames_core::game::{
    Game, GameAction, GameError, GameEvent, GameInput, GameResult, Payload, ScoringMode, TimeModel,
};
use superminigames_core::ids::{GameId, Player, PlayerId};
use superminigames_core::outcome::PlayerOutcome;
use superminigames_engine::registry::{GameRegistry, RegisteredGame};
use superminigames_engine::report::{PlayerState, RoundRecord, Standing};
use superminigames_engine::round::RoundRunner;
use superminigames_engine::selection::pick;
use tokio::time::Instant;

/// Plies a scripted round plays before the game reports `is_finished`.
const PLIES: u32 = 64;
/// The round's wall-clock limit; the scripted game is deadline-only.
const TIME_LIMIT_MS: u64 = 600_000;
/// The seed the bench match starts with.
const SEED: u64 = 0x5eed_0000_0000_0001;

/// A scripted two-player game: every player input is accepted, produces one
/// broadcast payload, and the [`PLIES`]th input finishes the game with seat 0
/// placed first (GAM-6, GAM-7).
#[derive(Clone)]
struct ScriptedGame {
    id: GameId,
    players: Vec<PlayerId>,
    plies: u32,
}

impl ScriptedGame {
    fn new(id: &str) -> Self {
        Self {
            id: GameId(id.to_owned()),
            players: Vec::new(),
            plies: 0,
        }
    }
}

impl Game for ScriptedGame {
    fn id(&self) -> GameId {
        self.id.clone()
    }

    fn name(&self) -> &'static str {
        "scripted"
    }

    fn scoring_mode(&self) -> ScoringMode {
        ScoringMode::Placement
    }

    fn time_model(&self) -> TimeModel {
        TimeModel::RoundDeadlineOnly
    }

    fn supports_players(&self, count: usize) -> bool {
        count == 2
    }

    fn initialize(
        &mut self,
        _seed: u64,
        players: &[PlayerId],
        _time_limit_ms: u64,
    ) -> Result<(), GameError> {
        self.players = players.to_vec();
        self.plies = 0;
        Ok(())
    }

    fn tick(&mut self, _at_ms: u64, _input: GameInput) -> Result<Vec<GameEvent>, GameError> {
        self.plies += 1;
        Ok(vec![GameEvent::Broadcast(Payload(vec![0xaa]))])
    }

    fn next_wakeup_ms(&self) -> Option<u64> {
        None
    }

    fn is_finished(&self) -> bool {
        self.plies >= PLIES
    }

    fn result(&self) -> GameResult {
        let mut outcomes = Vec::with_capacity(self.players.len());
        for (seat, &player) in self.players.iter().enumerate() {
            let place = u8::try_from(seat + 1).unwrap_or(u8::MAX);
            outcomes.push((player, PlayerOutcome::Placed(place)));
        }
        GameResult { outcomes }
    }
}

fn scripted_factory() -> Box<dyn Game> {
    Box::new(ScriptedGame::new("scripted"))
}

fn registry() -> GameRegistry {
    let mut registry = GameRegistry::new();
    if let Err(error) = registry.register(scripted_factory) {
        panic!("bench registration: {error}");
    }
    registry
}

/// A deterministic player id in uuid's 32-hex form (TYP-3, CI-2).
fn player(n: u64) -> PlayerId {
    match serde_json::from_str(&format!("\"{n:032x}\"")) {
        Ok(id) => id,
        Err(error) => panic!("a 32-hex uuid literal: {error}"),
    }
}

fn participants() -> Vec<PlayerId> {
    vec![player(1), player(2)]
}

/// The two seated players' match state (ARC-1, RND-11).
fn states(players: &[PlayerId]) -> Vec<PlayerState> {
    players
        .iter()
        .enumerate()
        .map(|(seat, &id)| PlayerState {
            player: Player {
                id,
                name: format!("player-{seat}"),
            },
            ready: true,
            connected: true,
            standing: Standing::InMatch,
            absent_streak: 0,
            total_points: 0,
        })
        .collect()
}

/// Starts a fresh round on the bench pool at `round_start` (RND-5, RND-6).
fn start_round(
    pool: &[&RegisteredGame],
    players: &[PlayerId],
    round_start: Instant,
) -> Box<RoundRunner> {
    let Some(selected) = pick(pool, SEED, 0) else {
        panic!("the bench pool is non-empty");
    };
    match RoundRunner::start_at(&selected, players, 0, TIME_LIMIT_MS, false, round_start) {
        Ok(runner) => runner,
        Err(failed) => panic!("the scripted game starts: {failed:?}"),
    }
}

/// Feeds the scripted round `plies` player inputs, alternating seats, and
/// returns the last step (TMR-1, TMR-2, TMR-4).
fn play_plies(runner: &mut RoundRunner, players: &[PlayerId], round_start: Instant, plies: u32) {
    for ply in 0..plies {
        let seat = usize::from((ply % 2) as u8);
        let Some(&player) = players.get(seat) else {
            panic!("the round has two participants");
        };
        let received_at = round_start + Duration::from_millis(u64::from(ply) + 1);
        if let Err(error) = runner.submit_input(received_at, player, GameAction(vec![0]), 0) {
            panic!("ply {ply} is rejected: {error}");
        }
    }
}

fn round(c: &mut Criterion) {
    let registry = registry();
    let filter = GameFilterMode::BanList(Vec::new());
    let pool = registry.pool(&filter, 2);
    let players = participants();
    let base = tokio::time::Instant::now();

    let mut group = c.benchmark_group("engine_round");
    group.bench_function("start", |b| {
        b.iter(|| black_box(start_round(&pool, &players, base)));
    });
    group.bench_function("tick_loop", |b| {
        b.iter_batched(
            || start_round(&pool, &players, base),
            |mut runner| {
                play_plies(&mut runner, &players, base, PLIES);
                black_box(runner)
            },
            BatchSize::SmallInput,
        );
    });
    group.bench_function("simulation", |b| {
        let mut states = states(&players);
        b.iter_batched(
            || start_round(&pool, &players, base),
            |mut runner| {
                play_plies(&mut runner, &players, base, PLIES);
                let record: RoundRecord = runner.finish(&mut states, 0, Vec::new(), &[], false);
                black_box(record)
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, round);
criterion_main!(benches);
