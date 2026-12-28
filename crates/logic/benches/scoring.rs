//! T8.5, VER-31: score aggregation benchmarks (SCR-3, SCR-4, SCR-6, SCR-10,
//! FIN-1). Run with `cargo bench -p superminigames-logic`; `scripts/bench.sh`
//! compares the run with the stored baseline.
//!
//! VER-32: benchmarks never block a merge; a regression is reported in the
//! change summary.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use superminigames_logic::places::places_from_keys;
use superminigames_logic::points::{points_for_place, round_points};
use superminigames_logic::ranking::{add_points, rank_players};

/// One round's ranking keys, in seat order: `0` is InMatch, and the negated
/// score makes a higher total compare smaller (SCR-2, SCR-3). The totals here
/// are distinct, so every place is a tie group of one.
fn keys(n: usize) -> Vec<(u8, i128)> {
    (0..n).map(|index| (0u8, -(index as i128) * 12)).collect()
}

fn places(c: &mut Criterion) {
    let mut group = c.benchmark_group("logic_places");
    for n in [2usize, 4, 8] {
        let input = keys(n);
        group.bench_with_input(BenchmarkId::from_parameter(n), &input, |b, input| {
            b.iter(|| black_box(places_from_keys(black_box(input))));
        });
    }
    group.finish();
}

fn points(c: &mut Criterion) {
    let mut group = c.benchmark_group("logic_points");
    let cases = [(4usize, 1usize, 1usize), (4, 2, 1), (4, 2, 2), (2, 1, 1)];
    group.bench_function("points_for_place", |b| {
        let mut index = 0usize;
        b.iter(|| {
            let (n, place, size) = cases[index % cases.len()];
            index += 1;
            black_box(points_for_place(n, place, size))
        });
    });
    // A two-way tie for first and a clear third place (SCR-4, SCR-6).
    let tied = [(0u8, -24i128), (0, -24), (0, 0), (0, 12)];
    group.bench_function("round_points", |b| {
        b.iter(|| black_box(round_points(black_box(&tied))));
    });
    group.finish();
}

fn ranking(c: &mut Criterion) {
    let mut group = c.benchmark_group("logic_ranking");
    for n in [4usize, 64] {
        let removed = vec![false; n];
        let totals: Vec<u32> = (0..n as u32).map(|index| index * 12).collect();
        group.bench_with_input(BenchmarkId::from_parameter(n), &n, |b, _| {
            b.iter(|| black_box(rank_players(black_box(&removed), black_box(&totals))));
        });
    }
    group.bench_function("add_points", |b| {
        b.iter(|| black_box(add_points(black_box(120), black_box(12))));
    });
    group.finish();
}

criterion_group!(benches, places, points, ranking);
criterion_main!(benches);
