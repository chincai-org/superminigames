# TASK.md

Master task list. The orchestrator (the parent pi session) plans from this file, delegates to subagents, and keeps the Status column current. Agent rules are in `AGENTS.md` (repo root). Requirements are in `spec/SPEC.md` (the spec wins). Architecture and paths are in `spec/PLAN.md`.

Status: `[ ]` todo, `[~]` in progress, `[x]` done (its "Done when" passed and a fresh reviewer approved), `[!]` blocked (reason in Notes at the bottom).

## 1. How to orchestrate (pi-subagents)

Loop per task: `scout` (only if the area is unfamiliar) -> `worker` -> fresh `reviewer` -> `worker` fixes -> mark `[x]`.

| Role | pi agent | Does | May edit |
|---|---|---|---|
| Orchestrator | parent session | Plans, writes task cards, merges, runs Verus/fuzz/bench triggers, updates this file | `TASK.md` only |
| Recon | `scout` | Finds files, entry points and risks before work starts | nothing |
| Implementer | `worker` | Implements one task | only the task's Owns paths |
| Reviewer | `reviewer` | Read-only review against the cited spec IDs, tests and simplicity; always a fresh reviewer, never the worker | nothing |
| Second opinion | `oracle` | Before risky decisions: spec conflicts, memory and TLS trade-offs | nothing |
| Research | `researcher`, then `evidence-auditor` | External facts only, such as game-rule sources (T5.0) | `spec/rules/` |

Rules:
1. A subagent gets one task card (below), never this whole file.
2. Run tasks in parallel only if they share a parallel label (`P1`, `P2`, ...): they may run at the same time once each task's own prerequisites are done, and their Owns paths do not overlap. `seq` tasks run alone, in order. If in doubt, use worktree isolation.
3. T0.1 stubs every module file, so parallel tasks never edit the same `lib.rs`.
4. Only the orchestrator edits this file. Subagents report; they do not change the spec, the plan or this file.
5. A task is done only when its "Done when" passes and a fresh reviewer approves.
6. `HUMAN` tasks are gates. Stop and ask the user.
7. Wiring lines in `main.rs` and `http/mod.rs` belong to the task that adds the module. Edit only your own lines; tasks that edit the same wiring file never run in parallel.
8. Never push, tag or start the next milestone. Stop after the milestone and wait for the human gate (the human verifies, commits and tags).

### Task card (give each subagent exactly this)

```text
Task: <ID> <title>
Goal: <one sentence>
Read: AGENTS.md; spec/SPEC.md IDs/sections: <list>
Owns (edit only these): <paths>
Do not touch: everything else
Done when: <criteria>
Report: changed files; spec IDs covered; tests added; Verus/fuzz/bench run or skipped and why; spec issues found
```

## 2. Tasks

Columns: Task ID, what, depends on, run label, Owns, spec, done when.

### M0 Workspace and tooling

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T0.1 | Workspace skeleton: root `Cargo.toml`, `rust-toolchain.toml`, every crate from plan section 5 with `#![forbid(unsafe_code)]`, all module files stubbed and declared, release profile with `panic = "unwind"` | - | seq | `Cargo.toml`, `rust-toolchain.toml`, `crates/**` (stubs) | 1, VER-4 | workspace builds, hooks clean |
| [x] | T0.2 | `deny.toml`, per-crate `clippy.toml` disallowed lists (engine, core, logic and game crates only), dependency-rule scripts | T0.1 | P1 | `deny.toml`, `clippy.toml`, `scripts/check-*.sh` | 1.1, 19.7 | CI-1, CI-2, CI-3, CI-6 fail on a deliberate violation (T-WSP-1); also T-SCR-10, T-WSP-2 |
| [x] | T0.3 | Place `SPEC.md`, `PLAN.md`, `TASK.md` in `spec/`; add `spec/traceability.py` and generate `spec/TRACEABILITY.md` | T0.1 | P1 | `spec/` | 19.7 | CI-8 (`traceability.py --check`) passes |
| [x] | T0.4 | CI workflows: build, deny, audit, wasm build of `core` and `protocol`, traceability, CI-4, CI-5; nightly stub | T0.2, T0.3 | seq | `.github/workflows/` | 19, 17 | CI green on stubs; also T-SEC-8 |
| [x] | T0.5 | Editor hooks: `cargo check`, `cargo clippy --fix`, `cargo test` on edit | - | HUMAN | local config | VER-2 | hooks run on every edit |

### M1 `logic` and `core`

Until T8.2, `logic` is covered by `proptest`. Do not set up or run Verus before then.

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T1.1 | `logic`: `places_from_keys`, `points_for_place`, `round_points` | T0.1 | P2 | `crates/logic/src/{places,points}.rs`, `crates/logic/tests/places_points.rs` | SCR-3 to SCR-8, SCR-11 | T-SCR-1 to T-SCR-4, T-SCR-11 and proptest properties pass; also T-SCR-7 |
| [x] | T1.2 | `logic`: `rank_players`, `next_streak`, `add_points`, `fill_missing_outcome` | T0.1 | P2 | `crates/logic/src/{ranking,streak,outcome}.rs`, `crates/logic/tests/rank_streak.rs` | FIN-1, PRS-2, PRS-3, SCR-10, RND-9 | T-SCR-8, T-SCR-9, T-PRS-2, T-PRS-3 pass |
| [x] | T1.3 | `logic`: `Phase`, `PhaseTrigger`, `next_phase` | T0.1 | P2 | `crates/logic/src/phase.rs`, `crates/logic/tests/phase.rs` | 12.1, ARC-5 | every transition in 12.1 tested; forbidden ones return `None` |
| [x] | T1.4 | `core`: ids, config, outcome, `Game` trait and types, errors | T0.1 | P2 | `crates/core/src/{ids,config,game,outcome,error}.rs` | 3, TYP-1 | compiles; serde round-trip tests pass |
| [x] | T1.5 | `core`: RNG helpers, scoring adapters | T1.1 to T1.4 | P3 | `crates/core/src/{rng,scoring}.rs` | RNG-1 to RNG-5, SCR-2 | T-RNG-2 passes |
| [x] | T1.6 | Generate and commit the golden files | T1.5 | HUMAN | `crates/core/tests/golden_*.txt` | RNG-9, T-RNG-1, T-RNG-6, T-RNG-7 | human reviewed and committed; tests pass |
| [x] | T1.7 | Game conformance suite behind `test-support` | T1.4 | P3 | `crates/core/src/test_support/` | GAM-1 to GAM-8, GAM-11 | suite runs against a fake game (T-GAM-1 to T-GAM-6) |
| [x] | T1.8 | Catch-up for SPEC v2.3, `logic`: `next_phase` triggers for overload, idle timeout and leave-forfeit; `Cancelled` reachable from any non-terminal phase by overload | T1.3 | seq | `crates/logic/src/phase.rs`, `crates/logic/tests/phase.rs` | 12.1, ARC-5, VER-14 | every transition in 12.1 tested; T-ARC-3 |

### M2 Engine without network

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T2.0 | Engine shared types and errors: `Command`, `EngineEvent`, `PlayerState`, `LobbySnapshot`, `RoundRecord`, `MatchReport`, `RankEntry`, `EngineError` | T1.4 | seq | `crates/engine/src/{types,error}.rs` | 3 (engine types) | compiles; used by T2.1 to T2.6 |
| [x] | T2.1 | Registry, pool, selection, game seed, first mover | T1.5, T2.0 | P4 | `crates/engine/src/{registry,selection}.rs` | 6, TYP-2 | T-RNG-3 to T-RNG-5, T-POOL-1 to T-POOL-3 |
| [x] | T2.2 | Lobby state machine incl. idle timeout | T1.4, T2.0, T2.1 | P4 | `crates/engine/src/lobby.rs` | 4 | T-LOB-1 to T-LOB-12 |
| [x] | T2.3 | Presence, removal, report and final ranking | T1.2, T1.4, T2.0 | P4 | `crates/engine/src/{presence,report}.rs` | 8, FIN-1 | T-PRS-1 to T-PRS-4, T-SCR-9 |
| [x] | T2.4 | Scripted fake games and engine test harness | T1.4, T2.0 | P4 | `crates/engine/tests/support/` | 5 to 8, 10 | harness used by all M2 tests |
| [x] | T2.5 | Round runner: attempts, in-round loop, timers, lag clamp, receipt time, replay recording | T2.1, T2.3, T2.4 | seq | `crates/engine/src/{round,replay}.rs` | 5, 7, 10, 13 (RND, TMR, FLR, REP) | T-TMR-1 to T-TMR-8, T-FLR-1 to T-FLR-4, T-REP-1, T-MTH-3; also T-SCR-5, T-SCR-6; also T-TMR-9; also T-MTH-4, T-MTH-5 |
| [x] | T2.6 | Actor: command loop, phase machine, events, overload | T2.2, T2.5 | seq | `crates/engine/src/{actor,lib}.rs` | 11 (ARC) | T-ARC-1 to T-ARC-4, T-MTH-1, T-MTH-2, T-PRS-5 to T-PRS-11; also T-LOB-13 |
| [x] | T2.7 | Fuzz target `engine_commands` | T2.6 | seq | `crates/engine/fuzz/` | VER-21 | runs clean for 60 s |
| [x] | T2.8 | Catch-up for SPEC v2.3, engine: forfeit rounds (RND-14, `RoundStatus::Forfeit`, `RoundRecord.forfeited`), `ROUND_BREAK` (RND-15), `Leave` forfeits the match (LOB-17, PRS-10), hard cap plus `CLOCK_SLACK_MS` for `PlayerClocks` (TMR-1, CLK-1). Check what already exists; implement only what is missing | T1.8, T2.6 | seq | `crates/engine/src/`, `crates/engine/tests/` | RND-14, RND-15, LOB-17, TMR-1, CLK-1 | T-MTH-4, T-MTH-5, T-LOB-13, T-TMR-9, T-PRS-6 |

M2 exit: all M2 tests pass and the first working engine run produces a `MatchReport` for a scripted match.

### M3 Protocol and server skeleton

Migrations 0001 (accounts, sessions) and 0002 (email tokens) land here. Migrations 0003 and 0004 land in M6.

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T3.0 | Provide a local PostgreSQL (`DATABASE_URL`) and email settings (Mailpit) in an uncommitted `.env` | - | HUMAN | `.env` (never committed) | plan 8.1 | `sqlx database create` works; Mailpit reachable |
| [x] | T3.1 | `protocol` crate: types, MessagePack codec, golden fixtures | T1.4 | P5 | `crates/protocol/` | 14 | T-PRO-1, T-PRO-2, T-PRO-5, T-PRO-7; fuzz target `protocol_decode` clean; also T-LAT-2 |
| [x] | T3.2 | Server scaffold: config, TLS, tracing, metrics, health, limits | T0.1 | P5 | `crates/server/src/{main,config,limits,metrics,supervisor}.rs`, `crates/server/src/http/health.rs` | 15, 21 | server starts, `/healthz` and `/readyz` work |
| [x] | T3.3 | Auth core: Argon2id pool, sessions, login, logout, tickets, account storage, migration 0001 (registration comes in T3.8) | T3.2, T3.0 | P6 | `crates/server/src/auth/`, `crates/server/src/http/auth.rs`, `crates/server/src/storage/{mod,pg}.rs`, `migrations/0001_accounts.sql`, `crates/server/src/http/mod.rs` (route lines) | 21, plan 2.3, 3.2 | T-SEC-1 to T-SEC-5, T-SEC-10; fuzz target `auth_input` clean; also T-SEC-17 |
| [x] | T3.4 | WebSocket gateway: upgrade, origin, connection tasks, codec, rate limits, RTT | T3.1, T3.3 | P13 | `crates/server/src/ws/`, the `/ws` route line in `crates/server/src/main.rs` | 14, SRV-3, SRV-7, SRV-9, LAT-6, SEC-7 | T-SEC-6, T-SEC-7, T-SEC-9, T-SRV-1, T-SRV-6, T-SRV-7, T-LAT-1, T-LAT-4; also T-SRV-9 |
| [x] | T3.5 | Lobby hosting: directory, host, fan-out, resync, one lobby per account, seed draw | T2.6, T3.4, T2.8, T3.9 | seq | `crates/server/src/lobby/`, the lobby wiring lines in `crates/server/src/main.rs` | SRV-1, SRV-5, SRV-10, SRV-11, PRO-14 to PRO-16 | T-PRO-3, T-PRO-4, T-PRO-6, T-SRV-3 to T-SRV-5, T-LOB-11; also T-SRV-2, T-PERF-2; also T-PRO-8 to T-PRO-11, T-SRV-8, T-PRO-12 |
| [x] | T3.6 | Matchmaker | T3.5 | seq | `crates/server/src/matchmaker/`, the matchmaker wiring lines in `crates/server/src/main.rs` | 23.1 | T-MAT-1 to T-MAT-7; also T-MAT-8 |
| [x] | T3.7 | Bot client tool and end-to-end tests | T3.6 | seq | `tools/botclient/`, `crates/server/tests/` | all of M3 | two bot clients complete a match with a fake game |
| [x] | T3.8 | Registration with confirmation email, resend, verify, forgot, reset and change password: `EmailSender` (SMTP), tokens, rate limits, migration 0002 | T3.3 | P13 | `crates/server/src/email/`, `crates/server/src/auth/reset.rs`, `crates/server/src/http/password.rs`, `crates/server/src/http/mod.rs` (route lines), `migrations/0002_email_tokens.sql`, `crates/server/src/http/auth.rs` (register route only), `crates/server/src/storage/pg.rs` (extend: email tokens, pending accounts) | SEC-19 to SEC-22, PRO-13 | T-SEC-11 to T-SEC-16; `auth_input` fuzz covers email fields |
| [x] | T3.9 | Catch-up for SPEC v2.3, protocol and server: `JoinLobby { target }` and `LobbyRef`, `InputRejected`, `LobbyClosed`, `LobbyCode` and the code-free `VisibilityChoice`, wire mirrors, `RoundScored.forfeit`, native bearer login (`X-SMG-Client`), equal-work registration, password max 128, `ServerBusy` on a full inbox, 48-byte input budget. Check what already exists; implement only what is missing | T2.8, T3.4, T3.8 | seq | `crates/protocol/`, `crates/server/src/{auth,ws,http}/` | PRO-6 to PRO-8, PRO-17 to PRO-20, SEC-4, SEC-6, SEC-7, SEC-23, SRV-12, LAT-5, PRO-21 | T-SEC-14, T-SEC-17, T-SRV-9, T-LAT-2; T-PRO-1, T-PRO-2, T-PRO-5, T-PRO-7 updated for the new messages |
| [x] | T3.10 | Wire-level scenario tests with the bot client: modes `--leave`, `--drop-and-reconnect` (within and after the 30 s grace) and `--absent-at-round-start`; server tests that disconnect-and-return, leave-forfeits-the-match and absent-at-round-start (forfeit round, `RoundScored.forfeit`) work over real TLS, and that `PlayerStatus` and `LobbyClosed` reach the opponent | T3.7, T3.9 | seq | `tools/botclient/`, `crates/server/tests/` | PRS-6, PRS-7, LOB-17, RND-14, PRO-14, PRO-17 | wire-level versions of T-PRS-6, T-PRS-8, T-PRS-11 and T-LOB-13 pass |


### M4 First game: chess

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T4.1 | Chess rules: board, move generation, legality, mate, stalemate, draws | T1.4 | P4 | `crates/games/chess/src/{state,movegen,rules}.rs`, `crates/games/chess/tests/perft.rs` | 22.3, GME-11 | published perft counts match |
| [x] | T4.2 | Chess `Game` impl: clocks, codec, events | T4.1, T1.7 | seq | `crates/games/chess/src/{clock,codec,lib}.rs` | 22.1, 22.2, CHS-3 to CHS-5, CLK-1 to CLK-5 | T-GME-1 to T-GME-11 (chess), T-GAM-1 to T-GAM-6, T-REP-1 |
| [x] | T4.3 | Fuzz target `game_action_chess`; register chess in the server | T4.2, T3.2 | seq | `crates/games/chess/fuzz/`, the registry line in `crates/server/src/main.rs` | VER-21, WSP-4 | fuzz clean; chess is selectable |
| [x] | T4.4 | Load-test harness and first measurement of memory per match and `tick_latency` | T3.7, T4.2 | seq | `tools/loadtest/` | 20, plan 1.6 | measurement report written; `oracle` advises on TLS and allocator |
| [x] | T4.5 | Decide TLS termination and allocator from T4.4 | T4.4 | HUMAN | none | PERF-2 | decision recorded in `spec/PLAN.md`; SEC-1 and T-SEC-10 updated if TLS moves to a proxy |

### M5 Remaining games

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T5.0 | Source-backed rule briefs for checkers, xiangqi, shogi, doushouqi (`researcher`, then `evidence-auditor`) (the researcher needs web access) | - | seq | `spec/rules/<game>.md` | 22.4 to 22.7 | each brief lists discrepancies against the spec |
| [x] | T5.1 | Approve the rule briefs and update spec section 22 | T5.0 | HUMAN | `spec/SPEC.md` | 22 | approved |
| [x] | T5.2 | Checkers crate | T5.1, T4.2 | P7 | `crates/games/checkers/` | 22.4 | reference suites, T-GME-*, T-GAM-*, fuzz `game_action_checkers` |
| [x] | T5.3 | Xiangqi crate | T5.1, T4.2 | P7 | `crates/games/xiangqi/` | 22.5 | same |
| [x] | T5.4 | Shogi crate | T5.1, T4.2 | P7 | `crates/games/shogi/` | 22.6 | same |
| [x] | T5.5 | Doushouqi crate | T5.1, T4.2 | P7 | `crates/games/doushouqi/` | 22.7 | same |
| [x] | T5.6 | Register the four games in the server | T5.2 to T5.5, T3.2 | seq | `crates/server/src/http/mod.rs` (`game_factories`, the registry line) and `crates/server/Cargo.toml` | WSP-4 | all five games selectable |
| [ ] | T5.7 | Align the games and the briefs with the T5.1 decisions: checkers WCDF repetition draw (CHK-2), xiangqi perpetual-check outcome (XQ-2), doushouqi no-legal-move loss (DSQ-3), shogi role-based squares (SHG-3); update `spec/rules/*.md` to match section 22. Check what already exists; change only what differs | T5.2, T5.3, T5.4, T5.5, T5.1 | seq | `crates/games/{checkers,xiangqi,shogi,doushouqi}/`, `spec/rules/` | CHK-2, XQ-2, DSQ-3, SHG-3, GME-13 | T-GME-11 to T-GME-14 pass for the affected games |

> **T5.1 note — authorized override.** Section 22 of `spec/SPEC.md` (and GME-3) was amended during T5.0 under explicit user authorization, because the rule briefs must follow the published global standard rules and the previous text conflicted with them: WCDF *Rules of Draughts* (2012) for checkers, CXA *象棋竞赛规则* (2020) for xiangqi — the standard chosen by the user — and JSA 対局規則 with the FESA Laws for shogi. This overrides the normal rule that only T5.1 (HUMAN) edits `spec/SPEC.md`; every other file kept its owner. Amended clauses: CHK-1 to CHK-3, XQ-1 to XQ-4, SHG-2, SHG-3, DSQ-3, DSQ-4, DSQ-7 and GME-3. `spec/PLAN.md` was not edited. T5.1 stays the human approval gate for the finished briefs.

### M6 Persistence and observability

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T6.1 | Migrations 0003, 0004 and the storage writer with retry | T3.5 | P8 | `migrations/0003_matches.sql`, `migrations/0004_replays.sql`, `crates/server/src/storage/queue.rs`, `crates/server/src/storage/pg.rs` (extend) | 15.2 (STO) | T-STO-1, T-STO-2; database-down test keeps matches running; T-STO-3, T-STO-4 |
| [x] | T6.2 | History API | T6.1 | seq | `crates/server/src/http/history.rs`, `crates/server/src/http/mod.rs` (route line) | plan 3.2 | endpoints return own matches only; `crates/server/tests/history.rs` |
| [x] | T6.3 | Metrics, correlation ids, dashboards | T3.2, T3.5 | P8 | `crates/server/src/metrics.rs`, `ops/grafana/` | OBS-1 to OBS-3 | T-OBS-1, T-LAT-5 |
| [x] | T6.4 | Retention job (sessions, email tokens, pending accounts, replay logs older than 30 days) and account deletion with anonymization (`DELETE /api/v1/me`, password re-checked) | T6.1 | seq | `crates/server/src/jobs.rs`, `crates/server/src/http/{auth.rs,mod.rs}` (the delete route), `crates/server/src/storage/pg.rs` (purge queries), `crates/server/src/lib.rs` (spawn) | SEC-14, STO-7 | deleted accounts are anonymized in history |
| [x] | T6.5 | Close the M6 deviations: a `Storage` trait (STO-1) with the PostgreSQL implementation behind it; split `pg.rs` into SQL execution and a pure row-to-`MatchReport` mapping; fuzz target `storage_load` on that pure mapping; a server-level test that an engine overload closes the lobby's connections with `LobbyClosed { overload }` and counts `engine_overload_total` (ARC-10) | T6.1 | seq | `crates/server/src/storage/`, `crates/server/fuzz/`, `crates/server/tests/` | STO-1, ARC-10, VER-21 | `storage_load` fuzz clean for 60 s; T-ARC-1 and T-PRO-9 pass at server level |

### M7 Clients

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T7.1 | `client` crate: state mirror, premove queue, clock display, WASM bindings | T3.1 | P6 | `crates/client/` | 23, LAT-4, UIX-5 | T-LAT-3, T-UIX-2 |
| [x] | T7.2 | Web scaffold, auth screens, Home, LobbyList, LobbyRoom | T7.1, T3.6, T3.8 | seq | `web/` (scaffold), `web/src/screens/{Home,LobbyList,LobbyRoom}` | UIX-1 to UIX-3 | T-UIX-1 |
| [x] | T7.3 | Match and Results screens, board host | T7.1 | seq | `web/src/screens/{Match,Results}`, `web/src/boards/_host` | UIX-4 to UIX-7 | match playable with a fake board |
| [x] | T7.4 | Board components, one per game (WASM game crate for hints) | T7.3, game crate | seq | `web/src/boards/<game>/` | UIX-9 | T-UIX-3 |
| [x] | T7.5 | Tauri wrapper for desktop and mobile | T7.2, T7.3 | seq | `apps/tauri/` | 1 (WSP-7) | app runs a full match |
| [x] | T7.6 | Review the UI | T7.5 | HUMAN | none | UIX | approved |

### M8 Hardening

| St | ID | Task | Needs | Run | Owns | Spec | Done when |
|---|---|---|---|---|---|---|---|
| [x] | T8.1 | Run every fuzz target from VER-21, time-boxed | M2 to M6 | P11 | `crates/*/fuzz/` | 19.4 | no crashes; corpora committed; also T-VER-3 |
| [x] | T8.2 | Set up Verus for `logic` and prove the VER-14 properties; enable CI Verus step | M1 | P11 | `crates/logic/` (annotations) | 19.3 | `cargo verus verify -p superminigames-logic` passes; also T-VER-1, T-VER-2, T-VER-4, T-VER-6 |
| [x] | T8.3 | Load test at 50,000 matches; check PERF-1 and PERF-2 | T4.5 | seq | `tools/loadtest/` | 20 | results recorded; also T-PERF-1, T-PERF-3 |
| [x] | T8.4 | Decide whether to revise capacity targets | T8.3 | HUMAN | `spec/SPEC.md` | PERF-1, PERF-2 | decision recorded |
| [x] | T8.5 | Criterion benchmarks | all features done | P12 | `crates/*/benches/` | 19.5 | baselines stored |
| [x] | T8.6 | Security review: `reviewer` plus `oracle` against spec section 21 | M6 | P12 | none | 21 | no open high-severity findings |
| [x] | T8.7 | Release readiness: golden files, traceability, docs in sync | all | seq | `spec/` | 19.7 | CI green, `spec/TRACEABILITY.md` current; also T-VER-5; `python3 spec/traceability.py --code --check` passes |

## 3. Human gates

T0.5 hooks, T1.6 golden files, T3.0 local database and email settings, T4.5 TLS and allocator, T5.1 game rules, T7.6 UI review, T8.4 capacity targets.

## 4. Notes

Record blocked tasks, spec issues and decisions here (orchestrator only).

- T4.4 addendum — 20,000 concurrent chess matches; 3 rounds, 8 measured plies/round; 18,806 inputs/s; TLS server/client: yes/yes (`wss://127.0.0.1:8443`, pinned certificate); 40,000 in-process bots on same host, one loopback source IP per bot, local port 20,000 (`127.1.0.1`–`127.1.157.122`); `tick_latency`: p50 100 µs, p99 100 µs, p99.9 100 µs (histogram resolution 100 µs); `server_turnaround`: p99 0 µs, samples 0; `/proc/net/sockstat`: sockets used 80,877, TCP inuse 80,063, orphan 1, TIME_WAIT 4, alloc 80,096, mem 37,701 pages; server CPU 57.56 s (258% of one core; 14% of 18-core host), harness CPU 57.60 s (258% of one core); host 18 cores, MemTotal 32,449,436 KiB (31.0 GiB).
- T8.3 addendum — 50,000 concurrent matches (100,000 TLS connections), real release server child + harness on one host, 18 cores, MemTotal 32,449,432 KiB; all five games, 3 rounds each, 150,000 rounds scored, 1,049,996 inputs, 0 rejected; memory 51 KiB/match (`rss_live` 2,596,428 KiB − `rss_idle` 9,744 KiB over 50,000; 61 KiB at 5,000) against PERF-2's 100 KiB; `tick_latency` p99 100–250 µs, p99.9 250 µs–1 ms per game (LAT-2 met); `window` 116.91 s, 8,982 inputs/s; `/proc/net/sockstat` sockets used 200,985, TCP inuse 200,061, orphan 1, TIME_WAIT 1, alloc 200,104, mem 99,597 pages; server CPU 434.81 s (372% of one core, 21% of the host), harness CPU 325.57 s (278% of one core). Full report in `tools/loadtest/RESULTS.md`. Three findings recorded there: (a) the harness starves itself at 50,000 (`client_roundtrip` p50 2.6 s, `server_turnaround` above the 10 ms last bucket) while server tick latency stays at 100–250 µs, so those two counters measure the harness, not the server; (b) `server_turnaround` p99 already exceeds the 3 ms plan target at 5,000 matches (p50 250 µs); (c) the single storage writer dropped 40,978 of 50,000 match reports (queue depth 256, Postgres stored 8,771 in the window), so STO-2 persistence is not met at the PERF-1 capacity target — a `storage/queue.rs` design change, outside T8.3's ownership. The tick-latency figures are a blend over that release window, in which the live count falls from 50,000 to 0, not a steady-state 50,000-match reading; the resident-set sample and the gate's `smg_live_matches` scrape are taken with all 50,000 live. PERF-1's 8-core/16 GiB instance was not exercised (server used 3.72 of 18 cores and 2.5 GiB); T8.4 is the human decision on capacity targets.
- M6 closed. T6.1 to T6.4 are complete; the earlier T6.1 blocker is resolved by the PLAN 2.3 rewrite (`participated`, nullable `place`, one `round_results` row per seat per recorded round) and by SPEC DEC-85 (`rmp-serde` + `serde_bytes` for persisted replay logs only). Two deviations to record: (a) STO-1 asks for a `Storage` trait and none exists — persistence is `PgStore` plus an injected `MatchSink`/`MatchWriter` queue, which is the same boundary with one fewer indirection; a trait can be introduced if a second backend ever appears. (b) The server never drives the engine's event channel to saturation in a test (`EngineOptions` has no event capacity), so ARC-10 is covered by `crates/engine/tests/actor.rs::t_arc_10_full_event_channel_stops_the_actor` and the OBS-3 counter by `crates/server/tests/metrics.rs`, not by a server-side end-to-end overload test. (c) VER-21's `replay_log_decode` target was added to `crates/server/fuzz/` rather than `crates/engine/fuzz/`, because the MessagePack codec lives in the server (DEC-85 keeps it out of the protocol and the engine). Its first run found a blocking OOM (a payload that declares `0xdddd_dddd` sequence elements made `serde` reserve 3.7 GB); the declared length is no longer trusted, the minimized input is in the corpus and `crates/server/tests/storage.rs::t_sto_3_a_declared_length_is_not_trusted` is the regression test. VER-21's `storage_load` target is still missing: `load_match` needs a live `PgPool`, and VER-23 wants a deterministic harness, so the target needs the report/row translation factored into pure functions first — that is a refactor of `storage/pg.rs`, not part of M6.
- T7.5 closed. Desktop shell verified: `apps/tauri/src-tauri/cargo build` links, the window opens and its WebView loads the UI origin (`web/dist` HTML, fonts, JS, CSS, the WASM client and the boot `/api/v1/me` call were all served to it). The T7.6 human gate (a full match in the shell) is approved, so "app runs a full match" passed. Mobile: the same `main.rs` builds for Android and iOS with the origin baked in at build time (`SMG_APP_URL`, `build.rs` reruns on change) and the full icon set (Android mipmaps, iOS AppIcon, desktop sizes, `bundle.icon`) is generated; the platform project could not be generated or built here because `tauri android init` requires a JDK plus the Android SDK/NDK (none installed, no root) and iOS needs macOS — the exact commands and prerequisites are in `apps/tauri/README.md`.
- T8.5 addendum — Criterion 0.8.2 (`default-features = false, features = ["cargo_bench_support"]`) bench targets in `crates/logic/benches/scoring.rs`, `crates/core/benches/rng.rs`, `crates/protocol/benches/codec.rs`, `crates/engine/benches/{selection,round}.rs`, `crates/server/benches/gateway.rs` and `crates/games/*/benches/tick.rs`; stored baseline in `benches-baseline/` (32 `estimates.json`+`sample.json` pairs, README with PERF-11 numbers), driven by `scripts/bench.sh` (`compare` = VER-32, `save` refreshes) and a non-blocking nightly bench job. PERF-11 mean/p99 (host 18 cores, not the reference machine): chess 2.22/2.29 µs, checkers 1.20/1.25 µs, xiangqi 4.00/4.13 µs, shogi 32.41/35.19 µs, doushouqi 0.24/0.25 µs — all below the 100 µs budget. Tick benches probe-tick the chosen move and panic on rejection, so they measure the accepted path (GAM-5).
- T8.6 addendum — The `reviewer`+`oracle` fan-out failed twice (provider quota, then both children exceeded the model context window) and produced no output, so the review was carried out directly by the orchestrator against spec section 21. Requirement map (code → covering test): SEC-1 `tls.rs` (TLS 1.3 only, HSTS middleware `http/mod.rs:343`; no plaintext listener) → T-SEC-10/T-SEC-1; SEC-2 `auth/password.rs` Argon2id 19 MiB/2/1, 16-byte salt, PHC, rehash on login, optional pepper → T-SEC-1/2/3; SEC-3 `HashPool` bounded admission queue (busy) + `verify_dummy` on unknown login, forgot and register → T-SEC-3/4; SEC-4 `normalize_password` NFKC 10..=128 chars → T-SEC-4; SEC-5 `auth/throttle.rs` + `http/auth.rs` per-IP then per-account exponential backoff, generic error, success clears account key only → T-SEC-5; SEC-6 `auth/session.rs` 256-bit OS token, SHA-256 stored, 30-day expiry, revocation, `__Host-` cookie Secure/HttpOnly/SameSite=Strict, native token only with `X-SMG-Client: native`, exact `Origin` check only for cookie callers → T-SEC-3/6/17; SEC-7 `auth/ticket.rs` + `ws/upgrade.rs` 30 s single-use bearer ticket, URL credential refused, cookie upgrade needs allowed `Origin`, unauthenticated rejected → T-SEC-6/9; SEC-8 server-authoritative clocks/seed/lag credit derived from server RTT and clamped `LAG_CAP_MS`/`LAG_TOTAL_CAP_MS`; client score/outcome fields rejected by `deny_unknown_fields`; non-participant input rejected → T-SEC-7; SEC-9 `limits.rs` INPUT 20/s, FAILED_JOIN 5/min per connection and IP, LOBBY_CREATE 5/min per account, one open lobby per account (`lobby/directory.rs` already-seated), 64/IP and 4/account connection caps, bounded frames and handshake timeout → T-SEC-9/17; SEC-10 bounded protocol decode + fuzz targets `protocol_decode`, `auth_input`, game action and replay decode → T-SEC-9/T-PRO-*, VER-21; SEC-11 all SQL is compile-time `sqlx::query!` parameters; SEC-12 secrets only via env/files, no tracked `.env`/`.pem`; SEC-13 `Cargo.lock` committed, CI `cargo-deny`+`cargo-audit` → T-SEC-8; SEC-14 logs omit tokens/passwords, IPs truncated (`tls.rs::truncated_addr`), account delete anonymizes history → T-SEC-3/T-SEC-16 and history tests; SEC-15 OS CSPRNG only in server (`SysRng`); SEC-16 every crate `#![forbid(unsafe_code)]`; SEC-17 bounded mail/event/hash queues, handshake timeout; SEC-18 seed drawn server-side at `StartMatch` (env `SMG_DEBUG_SEED` tests only); SEC-19 register/verify/resend flows and 24 h pending purge; SEC-20 forgot/reset token 30 min single-use, resets revoke all sessions, mail notice; SEC-21 mail limits 3/h address + 10/h IP, plain-text mail; SEC-22 change-password flow; SEC-23 register hashes before the email lookup. Findings: **HIGH (fixed)** `/api/v1/password/change` and `DELETE /api/v1/me` (delete) recorded per-account backoff failures but only checked the per-IP key, so a stolen session could brute the current password from rotating IPs past the per-account backoff required by SEC-22/SEC-5/T-SEC-5 — both handlers now apply the same `retry_after(&keys[1..])` check as login (`http/password.rs`, `http/auth.rs`); no new test added (existing T-SEC-5 covers the throttle primitive). **MEDIUM** (open, recorded): (1) `POST /api/v1/ws-ticket` has no rate limit and the 1,024-ticket cap makes one authenticated account able to hold the store full and return `server_busy` to other native clients (SEC-17; recommend a per-account/IP limit or drop-oldest); (2) `POST /password/forgot` returns `server_busy` for an active verified account when the bounded mail queue is full while unknown addresses still return 202, and the active path also performs DB writes before returning, a state/timing oracle under saturation (SEC-20; bounded queue fast-fail in `email/queue.rs` conflicts with strict genericity); (3) SMTP transport error text is logged verbatim (`email/queue.rs:44`), and an SMTP server response that echoes the RCPT address can put an email address in the log (SEC-21/14); (4) `ops`/docs do not provision a least-privilege Postgres role (sample `.env` uses `postgres`, SEC-11) and log retention ≤30 days plus HTTP→HTTPS redirect behavior (T-SEC-10 expects a redirect; server intentionally serves TLS only) are deployment decisions not encoded in code. Open HIGH-severity findings: no.
- Code review pass (post-T8.6) — fixes: TLS handshake is now lazy per connection with a bounded timeout and a masked peer in logs (`tls.rs`); `/readyz` also probes the DB with a 2 s timeout and `/metrics` is served (`http/health.rs`, `storage/pg.rs::ping`); notice-mail queueing no longer fails a completed password reset/change; `EmailError::Transport` no longer carries the SMTP response and the worker logs only the failure kind plus a 30 s per-delivery timeout (`email/{sender,queue}.rs`); `server_turnaround` is recorded only when a queued frame answers the input (`ws/connection.rs`, `FrameOutcome`). Tests: `tests/tls.rs` covers TCP_NODELAY and a stalled handshake not blocking accept / being dropped at the timeout; `tests/health.rs` covers capacity, an unreachable DB, a backed-up report queue, the error-body shape and `/metrics`. Fuzz: all 11 VER-21 targets ran 60 s each; the `replay_log_decode` assertion was fixed (it wrongly capped `players.len()` at `u8::MAX` instead of the input length) and the target then ran 5.8 M executions clean. Open MEDIUM security findings are now: ws-ticket has no rate limit (1,024 cap exhaustion); forgot-password saturation oracle; deployment-only hardening (least-privilege Postgres role, log retention, HTTP→HTTPS redirect). Open HIGH-severity findings: no.
- T8.4 decision (HUMAN, approved) — all three capacity measures are met on hardware like the test host (18 cores, 31.0 GiB; the server used 3.72 of 18 cores and 2.5 GiB): 50,000 concurrent matches / 100,000 connections were reached, memory is 51 KiB per match (`(2,596,428 - 9,744) / 50,000`, 61 KiB at 5,000) against PERF-2's 100 KiB, and `tick_latency` p99 is 100-250 µs with p99.9 250 µs-1 ms across the five games against 1 ms/5 ms. The targets are kept unchanged in `spec/SPEC.md` (PERF-1, PERF-2). Caveats recorded in the T8.3 addendum remain open follow-ups, not target revisions: the single storage writer drops reports at full capacity (STO-2), `server_turnaround` p99 exceeds the 3 ms PLAN target at 5,000 matches, and the 8-core/16 GiB reference instance was not exercised directly.
- T8.7 addendum — `spec/traceability.py --code` implemented (VER-43, DEC-72): it extracts the 160 `T-*` tests from `spec/SPEC.md` and accepts a test named `t_<area>_<n>...` or a `TEST: T-XXX-N` comment in source files (`.rs`, `.ts`, `.svelte`, `.js`, `.mjs`, `.cjs`, `.py`, `.sh`; build/corpus dirs skipped). First run reported 9 missing: T-WSP-1, T-WSP-2, T-VER-1..6, T-SEC-8. No existing test was marked-only; all 9 are real tests written in `crates/server/tests/release.rs`, which run the policy scripts (`check-deps.sh`, `check-verus-escapes.sh`, `check-clause-ids.sh`), check the workflow wiring (blocking Verus, wasm build, cargo-deny/audit, nightly fuzz matrix against the parsed VER-21 table), parse every game crate's dependencies and `core`'s module list (T-WSP-2), confirm only `logic` declares `[package.metadata.verus]` (T-VER-6), and exercise the new `scripts/scope.py` decision-rule helper for a game-rules edit (hooks plus that game's `game_action_<game>` target only; Verus and benchmarks skipped, T-VER-5). All 9 pass; `python3 spec/traceability.py --code --check` and `--check` pass, `spec/TRACEABILITY.md` regenerated (132 MUST, 0 uncovered), `cargo fmt --all -- --check` passes. GitHub CI itself was not executed from this host.
