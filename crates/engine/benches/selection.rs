//! T8.5, VER-31: selection benchmarks (PLL-1, RNG-3 to RNG-5, RNG-10,
//! RNG-11): building the per-round pool and picking from it. Run with
//! `cargo bench -p superminigames-engine`; `scripts/bench.sh` compares the run
//! with the stored baseline.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use superminigames_core::config::GameFilterMode;
use superminigames_core::game::{
    Game, GameError, GameEvent, GameInput, GameResult, ScoringMode, TimeModel,
};
use superminigames_core::ids::{GameId, PlayerId};
use superminigames_engine::registry::GameRegistry;
use superminigames_engine::selection::{game_seed, pick};

/// A minimal registered game: the five bench entries differ only by `GameId`,
/// which is all `pool` and `pick` read (TYP-2, PLL-1).
struct BenchGame {
    id: GameId,
}

impl BenchGame {
    fn new(id: &str) -> Self {
        Self {
            id: GameId(id.to_owned()),
        }
    }
}

impl Game for BenchGame {
    fn id(&self) -> GameId {
        self.id.clone()
    }

    fn name(&self) -> &'static str {
        "bench"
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
        _players: &[PlayerId],
        _time_limit_ms: u64,
    ) -> Result<(), GameError> {
        Ok(())
    }

    fn tick(&mut self, _at_ms: u64, _input: GameInput) -> Result<Vec<GameEvent>, GameError> {
        Ok(Vec::new())
    }

    fn next_wakeup_ms(&self) -> Option<u64> {
        None
    }

    fn is_finished(&self) -> bool {
        false
    }

    fn result(&self) -> GameResult {
        GameResult {
            outcomes: Vec::new(),
        }
    }
}

fn game_a() -> Box<dyn Game> {
    Box::new(BenchGame::new("A"))
}

fn game_b() -> Box<dyn Game> {
    Box::new(BenchGame::new("B"))
}

fn game_c() -> Box<dyn Game> {
    Box::new(BenchGame::new("C"))
}

fn game_d() -> Box<dyn Game> {
    Box::new(BenchGame::new("D"))
}

fn game_e() -> Box<dyn Game> {
    Box::new(BenchGame::new("E"))
}

fn registry() -> GameRegistry {
    let mut registry = GameRegistry::new();
    for factory in [game_a, game_b, game_c, game_d, game_e] {
        if let Err(error) = registry.register(factory) {
            panic!("bench registration: {error}");
        }
    }
    registry
}

fn selection(c: &mut Criterion) {
    let registry = registry();
    let filter = GameFilterMode::BanList(Vec::new());
    let pool = registry.pool(&filter, 2);

    let mut group = c.benchmark_group("engine_selection");
    group.bench_function("pool", |b| {
        b.iter(|| black_box(registry.pool(black_box(&filter), 2)));
    });
    group.bench_function("pick", |b| {
        let mut round = 0u64;
        b.iter(|| {
            round = (round + 1) % 100;
            black_box(pick(black_box(&pool), black_box(0x5eed), round))
        });
    });
    group.bench_function("game_seed", |b| {
        let mut round = 0u64;
        b.iter(|| {
            round = (round + 1) % 100;
            black_box(game_seed(black_box(0x5eed), round))
        });
    });
    group.finish();
}

criterion_group!(benches, selection);
criterion_main!(benches);
