# Stored Criterion baselines (T8.5, VER-32)

Each directory under `benches-baseline/` mirrors `target/criterion/` and holds
the two files Criterion compares a new run against:

- `<group>/<bench>[/<parameter>]/stored/estimates.json`
- `<group>/<bench>[/<parameter>]/stored/sample.json`

Run the benches and compare with the stored baseline (VER-32: a regression is
reported in the change summary and never blocks a merge):

```
scripts/bench.sh               # compare every crate that owns a bench target
scripts/bench.sh compare superminigames-logic
scripts/bench.sh save          # refresh the stored baseline after an intended change
```

Criterion compares only the `stored` baseline; the other output under
`target/criterion/` (reports, plots) is not tracked. The baseline is machine
dependent — refresh it on the reference machine rather than tuning code to it.

## PERF-11 (spec 19.5, `tick` legal move p99 <= 100 us)

PERF-11 is non-blocking and checked per game with Criterion (`tick.rs` in each
game crate). Criterion reports the mean estimate; the p99 below is computed from
the 100 recorded samples of the stored baseline (`sample.json`), the same data
Criterion compares:

| Game | Mean | p99 |
| --- | --- | --- |
| chess | 2.22 us | 2.29 us |
| checkers | 1.20 us | 1.25 us |
| xiangqi | 4.00 us | 4.13 us |
| shogi | 32.41 us | 35.19 us |
| doushouqi | 0.24 us | 0.25 us |

Measured on the development host (18 cores); the reference 8-core/16 GiB
machine was not used.
