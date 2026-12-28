//! T8.5, VER-31: gateway latency-sensitive paths: the input rate limiter
//! (SEC-9), frame decode (PRO-2, PRO-10, SEC-10) and server-message encode
//! (PRO-1, PRO-3, LAT-3). Run with `cargo bench -p superminigames-server`;
//! `scripts/bench.sh` compares the run with the stored baseline.

use std::hint::black_box;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use superminigames_core::game::{GameAction, Payload};
use superminigames_protocol::envelope::encode_client;
use superminigames_protocol::{ClientEnvelope, ClientMessage, ServerMessage};
use superminigames_server::limits::{INPUT, RateLimiter};
use superminigames_server::ws::codec;

fn rate_limit(c: &mut Criterion) {
    let mut limiter = RateLimiter::new(INPUT);
    // 256 distinct keys stand in for concurrent connections, so the measured
    // path stays the steady-state bucket lookup plus the idle eviction pass.
    let keys: Vec<String> = (0..256).map(|index| format!("key-{index}")).collect();
    let start = tokio::time::Instant::now();

    let mut group = c.benchmark_group("server_rate_limit");
    group.bench_function("check_at", |b| {
        let mut index = 0usize;
        b.iter(|| {
            let key = &keys[index % keys.len()];
            index += 1;
            let now = start + Duration::from_millis(u64::from((index % 1_000) as u32));
            black_box(limiter.check_at(black_box(key), now))
        });
    });
    group.finish();
}

fn frames(c: &mut Criterion) {
    let input = ClientEnvelope::new(ClientMessage::GameInput {
        action: GameAction(vec![0, 3, 4, 0]),
    });
    let frame = match encode_client(&input) {
        Ok(frame) => frame,
        Err(error) => panic!("the bench message encodes: {error}"),
    };
    let outbound = ServerMessage::GameEvent {
        payload: Payload(vec![1, 2, 3, 4]),
    };

    let mut group = c.benchmark_group("server_frames");
    group.bench_function("decode_client", |b| {
        b.iter(|| black_box(codec::decode(black_box(&frame))));
    });
    group.bench_function("encode_server", |b| {
        b.iter(|| black_box(codec::encode(black_box(&outbound))));
    });
    group.finish();
}

criterion_group!(benches, rate_limit, frames);
criterion_main!(benches);
