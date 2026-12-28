//! T8.5, VER-31: selection RNG benchmarks (RNG-1 to RNG-5). Run with
//! `cargo bench -p superminigames-core`; `scripts/bench.sh` compares the run
//! with the stored baseline.
//!
//! The opening-bit stream (`1 << 63`) and the game-seed streams are the ones
//! the engine draws from per round (RNG-10, RNG-11).

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use rand_core::RngCore;
use superminigames_core::rng::{chacha_from_seed, uniform_index};

fn keyed_rng(c: &mut Criterion) {
    let mut group = c.benchmark_group("core_chacha");
    group.bench_function("chacha_from_seed", |b| {
        let mut seed = 0u64;
        b.iter(|| {
            seed = seed.wrapping_add(1);
            let mut rng = chacha_from_seed(black_box(seed), black_box(1 << 63));
            black_box(rng.next_u64())
        });
    });
    group.finish();
}

fn index(c: &mut Criterion) {
    let mut group = c.benchmark_group("core_uniform_index");
    for n in [1usize, 5, 1_000] {
        let mut rng = chacha_from_seed(0x5eed, n as u64);
        group.bench_with_input(BenchmarkId::from_parameter(n), &n, |b, &n| {
            b.iter(|| black_box(uniform_index(black_box(&mut rng), black_box(n))));
        });
    }
    group.finish();
}

criterion_group!(benches, keyed_rng, index);
criterion_main!(benches);
