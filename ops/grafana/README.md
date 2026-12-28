# Grafana dashboards (T6.3, OBS-3)

`/metrics` is served on the internal listener only (`SMG_METRICS_ADDR`, default
`127.0.0.1:9090`, OBS-4 leaves the format to us and the text exposition is what
this build writes). Prometheus scrapes that address; Grafana points at
Prometheus and imports `dashboards/smg-server.json`.

## Import

1. Prometheus scrape job:

   ```yaml
   scrape_configs:
     - job_name: superminigames
       static_configs:
         - targets: ["127.0.0.1:9090"]
   ```

2. Grafana: *Dashboards → New → Import → Upload JSON file* and pick
   `dashboards/smg-server.json`. The dashboard declares one input,
   `DS_PROMETHEUS`, so a second environment needs no edit to the file.

## What the dashboard covers (OBS-3)

| Panel | Metric | Requirement |
| --- | --- | --- |
| Live matches | `smg_live_matches` | OBS-3, PERF-7 |
| Lobby creation rate | `smg_lobby_created_total` | OBS-3 |
| Match completion rate | `smg_matches_completed_total` | OBS-3 |
| Disconnect rate | `smg_disconnects_total` | OBS-3 |
| Tick latency p50 / p99 | `smg_tick_latency_seconds` | LAT-2 (p99 <= 1 ms) |
| Round duration p90 | `smg_round_duration_seconds` | OBS-3 |
| Game selection distribution | `smg_game_selection_total{game}` | OBS-3 |
| Hash pool queue depth | `smg_hash_pool_queue_depth` | OBS-3, SEC-3 |
| Engine overloads | `smg_engine_overload_total` | OBS-3, ARC-10 |
| Panics isolated | `smg_task_panics_total` | PLAN 1.7 |
| Server turnaround p99 | `smg_server_turnaround_seconds` | PLAN 1.5 (p99 <= 3 ms) |

The dashboards are the only place these numbers are visualised; the server never
depends on Grafana or Prometheus being up.

## Correlation ids (OBS-1)

Logs, not dashboards: every span and event of a match carries `match_id` and
`lobby_id`. The engine's actor task runs inside a `match` span with both fields,
the server's event pump runs inside a `lobby` span with the same two, and the
per-round event (OBS-2) repeats them so a line is still correlatable after a
`--json` re-format.
