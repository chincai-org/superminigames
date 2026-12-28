//! T8.5, PERF-11: `tick` latency for one legal doushouqi move (DSQ-5, GAM-6).
//! PERF-11 budgets a p99 of 100 microseconds per legal move; Criterion reports
//! the distribution and never blocks a merge (VER-32).

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use superminigames_core::game::{Game, GameAction, GameEvent, GameInput};
use superminigames_core::ids::PlayerId;
use superminigames_games_doushouqi::DoushouqiGame;
use superminigames_games_doushouqi::codec::{Action, encode_action};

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

/// A fresh game plus the input for its first legal move (DSQ-5).
fn prepared() -> (DoushouqiGame, GameInput) {
    let players = [player(1), player(2)];
    let mut game = DoushouqiGame::new();
    if let Err(error) = game.initialize(SEED, &players, TIME_LIMIT_MS) {
        panic!("doushouqi initialize: {error}");
    }
    let state = game.state();
    let Some(&mv) = state.legal_moves().first() else {
        panic!("the opening position has legal moves");
    };
    let action = encode_action(Action::Move(mv));
    let seat = usize::from(state.side_to_move());
    let Some(&player) = players.get(seat) else {
        panic!("the side to move is a seated player");
    };
    let input = GameInput::Player {
        player,
        action: GameAction(action),
        lag_credit_ms: 0,
    };

    // The timed move must be legal: a rejection would still run `tick` but
    // would not measure the accepted-move path (GAM-5, PERF-11).
    let mut probe = game.clone();
    let events = match probe.tick(1, input.clone()) {
        Ok(events) => events,
        Err(error) => panic!("the bench move ticks: {error}"),
    };
    if events
        .iter()
        .any(|event| matches!(event, GameEvent::InputRejected { .. }))
    {
        panic!("the bench move is rejected");
    }
    (game, input)
}

fn tick(c: &mut Criterion) {
    let (game, input) = prepared();
    let mut group = c.benchmark_group("doushouqi_tick");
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
