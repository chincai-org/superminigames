//! T8.5, PERF-11: `tick` latency for one legal checkers turn (CHK-3, GAM-6).
//! PERF-11 budgets a p99 of 100 microseconds per legal move; Criterion reports
//! the distribution and never blocks a merge (VER-32).

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use superminigames_core::game::{Game, GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_games_checkers::CheckersGame;
use superminigames_games_checkers::codec::{Action, encode_action};
use superminigames_games_checkers::movegen::legal_turns;

/// The seed and limit the bench game is initialized with (GAM-4).
const SEED: u64 = 0x5eed_0000_0000_0001;
const TIME_LIMIT_MS: u64 = 600_000;

/// A deterministic player id in uuid's 32-hex form (TYP-3).
fn player(n: u64) -> PlayerId {
    match serde_json::from_str(&format!("\"{n:032x}\"")) {
        Ok(id) => id,
        Err(error) => panic!("a 32-hex uuid literal: {error}"),
    }
}

/// A fresh game plus the input for its first legal turn (CHK-3).
fn prepared() -> (CheckersGame, GameInput) {
    let players = [player(1), player(2)];
    let mut game = CheckersGame::new();
    if let Err(error) = game.initialize(SEED, &players, TIME_LIMIT_MS) {
        panic!("checkers initialize: {error}");
    }
    let Some(turn) = legal_turns(game.state().position()).into_iter().next() else {
        panic!("the opening position has legal turns");
    };
    let action = encode_action(&Action::Turn(turn));
    let seat = usize::from(game.state().side_to_move());
    let Some(&player) = players.get(seat) else {
        panic!("the side to move is a seated player");
    };
    let input = GameInput::Player {
        player,
        action: GameAction(action),
        lag_credit_ms: 0,
    };

    // The timed turn must be legal: a rejection would still run `tick` but
    // would not measure the accepted-move path (GAM-5, PERF-11).
    let mut probe = game.clone();
    let events = match probe.tick(1, input.clone()) {
        Ok(events) => events,
        Err(error) => panic!("the bench turn ticks: {error}"),
    };
    if events
        .iter()
        .any(|event| matches!(event, GameEvent::InputRejected { .. }))
    {
        panic!("the bench turn is rejected");
    }
    (game, input)
}

fn tick(c: &mut Criterion) {
    let (game, input) = prepared();
    let mut group = c.benchmark_group("checkers_tick");
    group.bench_function("legal_move", |b| {
        b.iter_batched(
            || game.clone(),
            |mut game| black_box(game.tick(1, black_box(input.clone()))),
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, tick);
criterion_main!(benches);
