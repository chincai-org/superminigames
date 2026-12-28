# Load test results (T8.3, T-PERF-1)

Recorded 2026-12-22. Harness: `tools/loadtest` (`smg-loadtest`), release build,
real TLS 1.3 gateway, real Postgres (`superminigames-postgres`), the child
server is the real release binary.

## How it was run

```sh
set -a && . ./.env && set +a
env SMG_LOADTEST_PG_CONTAINER=superminigames-postgres \
    SMG_BIND_ADDR=127.0.0.1:18443 SMG_METRICS_ADDR=127.0.0.1:19090 \
    ./target/release/smg-loadtest --one 50000
```

The harness spawns `target/release/superminigames-server` with
`SMG_MAX_LIVE_MATCHES=50000`, seats one pair of bots per match (100,000 TLS
WebSocket connections), holds every match in round 0 at a measurement barrier
until `smg_live_matches` reaches the requested count, samples the child's
resident set, then plays every match out and prints the report.

## Host

- 18 cores, MemTotal 32,449,432 KiB (31.0 GiB), Linux, local loopback.
- The **server and the 100,000-bot harness share this host**, and the database
  (a container) runs here too. PERF-1 names an 8-core, 16 GiB instance; this
  host is bigger, so the CPU figure below is a measurement, not a proof for that
  instance (see "Caveats").

## 50,000 matches (T-PERF-1)

```text
    matches=50000 rss_live=2596428KiB rss_idle=9744KiB memory_per_match=51KiB inputs=1049996 rejected=0 rounds_played=50000
    tick_latency game=checkers rounds=19928 samples=189405 mean=13.0us p50=100us p99=100us p999=500us
    tick_latency game=chess rounds=20097 samples=190911 mean=12.4us p50=100us p99=100us p999=250us
    tick_latency game=doushouqi rounds=19982 samples=189754 mean=6.5us p50=100us p99=100us p999=250us
    tick_latency game=shogi rounds=20016 samples=190143 mean=75.7us p50=100us p99=250us p999=1000us
    tick_latency game=xiangqi rounds=19977 samples=189783 mean=17.5us p50=100us p99=100us p999=500us
    window=116.91s inputs_per_second=8982
    client_roundtrip samples=799997 p50=2600660us p99=7197187us p999=7474792us
    server_turnaround samples=999996 p50=above-last-bucket p99=above-last-bucket p999=above-last-bucket
    cores=18 mem_total=32449432KiB
    sockstat sockets_used=200985 TCP_inuse=200061 TCP_orphan=1 TCP_tw=1 TCP_alloc=200104 TCP_mem=99597
    cpu server=434.81s (372% of one core, 21% of the machine) harness=325.57s (278% of one core)
    bots=100000 local_first=127.1.0.1:20000 local_last=127.2.137.178:20000
```

The transcript above is the one the harness printed. The field it now calls
`matches_played=` was printed as `rounds_played=` in this run, and the
`live_end=` field did not exist yet (it would have read 0: every match had
completed by the time the report was printed).

Server-side state at the barrier and while playing, and how each figure was
read:

- The gate scrape: `curl -s http://127.0.0.1:19090/metrics` →
  `smg_live_matches 50000`, `smg_lobby_created_total 50000`,
  `smg_disconnects_total 0` (the harness's own gate assertion requires
  `smg_live_matches == 50000` to open the gate at all); `ss -tn state
  established '( sport = :18443 )' | wc -l` → 100,001 (the peer's side of the
  100,000 gateway sockets plus the scrape).
- Rounds: a scan of the child's JSON log counting `fields.message ==
  "round finished"` by `fields.round_index` → `{0: 50000, 1: 50000, 2: 50000}`,
  every one `fields.status == "scored"`; `rejected=0` is the harness's own
  count.

### Verdicts

| Target | Limit | Measured | Result |
|---|---|---|---|
| PERF-1 capacity | 50,000 live matches / 100,000 connections | 50,000 live, 100,000 connections, 3.72 of 18 cores | met on this host; 8-core/16 GiB instance not exercised |
| PERF-2 memory | ≤ 100 KiB per live match | 51 KiB (`(2,596,428 − 9,744) / 50,000`) | met, and flat: 61 KiB at 5,000, 51 KiB at 50,000 |
| LAT-2 tick latency | p99 ≤ 1 ms, p99.9 ≤ 5 ms | p99 100–250 µs, p99.9 250 µs–1 ms across the five games | met |
| T-PERF-3 login burst | tick latency stays within LAT-2 | `crates/server/tests/lobby.rs::t_perf_3_...` | see that test |

## 5,000 matches (smoke run, same harness)

```text
    matches=5000 rss_live=315536KiB rss_idle=9892KiB memory_per_match=61KiB inputs=104999 rejected=0 rounds_played=5000
    tick_latency game=checkers rounds=1889 samples=18024 mean=6.1us p50=100us p99=100us p999=100us
    tick_latency game=chess rounds=1999 samples=19000 mean=7.7us p50=100us p99=100us p999=100us
    tick_latency game=doushouqi rounds=2078 samples=19705 mean=2.5us p50=100us p99=100us p999=100us
    tick_latency game=shogi rounds=1995 samples=18923 mean=61.4us p50=100us p99=250us p999=250us
    tick_latency game=xiangqi rounds=2039 samples=19347 mean=11.7us p50=100us p99=100us p999=100us
    window=15.01s inputs_per_second=6996
    client_roundtrip samples=80000 p50=75us p99=316us p999=509us
    server_turnaround samples=99999 p50=250us p99=above-last-bucket p999=above-last-bucket
    cpu server=14.67s (98% of one core, 5% of the machine) harness=11.60s (77% of one core)
```

## Caveats and findings

1. **The harness starves itself at 50,000.** `client_roundtrip` (its own ping
   round trip) is p50 2.6 s and `server_turnaround` (frame read to frame
   written, a PLAN metric, p99 target 3 ms) is above the 10 ms last bucket,
   while the server's own tick latency stays at 100–250 µs. The server's
   `server_turnaround` includes the socket write, which blocks when the
   client is not draining; 100,000 TLS bots in one process on the same 18
   cores as the server cannot drain 3.6 k frames/s promptly. At 5,000 matches
   on the same host the same counter reads p50 250 µs. So the 50,000-match
   turnaround and client round trip measure the *harness*, not the server;
   a clean measurement needs the load generators on separate hosts.
2. **`server_turnaround` p99 already exceeds the 3 ms plan target at 5,000**
   (`p50=250us p99=above-last-bucket`). Worth a look outside this task.
3. **Match reports are dropped at full capacity (STO-2, STO-6).** With 50,000
   matches finishing over ~95 s (~530 matches/s sustained, peaks higher), the
   single storage writer (`crates/server/src/storage/queue.rs`, one task, queue
   depth 256) fell behind and 40,978 of the 50,000 reports were dropped with
   `"the match report queue is full and the report is dropped"` (`pending = 257`,
   counted as distinct `match_id` in the child's log);
   `psql -tAc "SELECT count(*) FROM matches WHERE ended_at BETWEEN
   '2026-12-22T14:38:30Z' AND '2026-12-22T14:41:00Z'"` → 8,771 matches stored in
   that window.
   Matches still finished and scored correctly on the wire — the drop path is
   STO-6's deliberate non-blocking design — but at the PERF-1 capacity target
   most finished matches are not persisted. Not fixed here: it is a storage
   design change (`queue.rs`), outside T8.3's `tools/loadtest/` ownership.
4. **Host mismatch (PERF-1).** The run used 18 cores and 31.0 GiB, not the
   spec's 8-core/16 GiB instance. The server used 3.72 cores and 2.5 GiB, which
   fits inside that instance on paper, but no measurement on such a host was
   made here. T8.4 is the human decision on capacity targets.
5. **Round pacing.** The harness holds the warm-up round at a barrier
   (`Barrier`), because the engine runs its slots on its own clock (RND-10) and
   an unmoved first mover would be adjudicated at CLK-6's 30 s deadline before
   the run could seat. After the gate the measured rounds are released at
   `RELEASES_PER_SECOND = 1_000` pairs per second: a single burst of all
   `N` pairs puts every socket of the run on the wire at once and starves the
   harness (a connection whose outbound queue fills is closed by SRV-7 with
   frames still queued, which aborted an earlier 50,000-match attempt at the
   last round). The resident-set sample and the gate's `smg_live_matches` scrape
   both describe all `N` matches live, taken before the gate opens. The
   tick-latency figures are collected over the whole release window, in which the
   live count falls from `N` to 0 (the last pair starts ~50 s into a 116.91 s
   window), so they are a blend that includes the full-`N` peak and not a
   steady-state 50,000-match reading; the paced input rate is what
   `inputs_per_second` reports.
