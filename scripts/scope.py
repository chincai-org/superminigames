#!/usr/bin/env python3
"""Report the verification a change needs (spec 19.2 decision rule).

Usage: python3 scripts/scope.py [--bench] <changed-path>...

Prints one line per verification that applies:
  hooks        always (VER-1, VER-2: cargo check, cargo clippy --fix, cargo test)
  verus        verified logic, state-machine, timer or scoring code (VER-12)
  fuzz:<name>  an untrusted-input path and its VER-21 target (VER-20, VER-22)
  bench        only with --bench, never for routine edits (VER-30, VER-33)

A game-rules edit selects the hooks and that game's `game_action_<game>` fuzz
target only; Verus and benchmarks stay skipped (T-VER-5).
"""

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GAMES = sorted(p.name for p in (ROOT / "crates" / "games").iterdir() if p.is_dir())

VERUS_FILES = {
    "crates/core/src/scoring.rs",
    "crates/engine/src/lobby.rs",
    "crates/engine/src/round.rs",
    "crates/engine/src/presence.rs",
    "crates/engine/src/types.rs",
}

JOIN_CODE_FILES = {
    "crates/core/src/ids.rs",
    "crates/core/src/config.rs",
    "crates/core/src/game.rs",
}


def checks_for(path, bench):
    path = path.replace("\\", "/").removeprefix("./")
    checks = set()
    if path.startswith("crates/logic/") or path in VERUS_FILES:
        checks.add("verus")
    if path.startswith("crates/logic/"):
        checks.update({"verus", "fuzz:engine_commands"})
    for game in GAMES:
        if path.startswith(f"crates/games/{game}/"):
            checks.add(f"fuzz:game_action_{game}")
    if path.startswith("crates/protocol/"):
        checks.add("fuzz:protocol_decode")
    if path.startswith("crates/engine/"):
        checks.add("fuzz:engine_commands")
    if path in JOIN_CODE_FILES:
        checks.add("fuzz:join_code_parse")
    if path.startswith("crates/server/src/auth/"):
        checks.add("fuzz:auth_input")
    if path.startswith("crates/server/src/storage/"):
        checks.add("fuzz:storage_load")
        if path.endswith("replay.rs"):
            checks.add("fuzz:replay_log_decode")
    if bench:
        checks.add("bench")
    return checks


def main():
    args = sys.argv[1:]
    bench = "--bench" in args
    paths = [arg for arg in args if arg != "--bench"]
    if not paths:
        sys.exit("usage: scripts/scope.py [--bench] <changed-path>...")
    checks = {"hooks"}
    for path in paths:
        checks |= checks_for(path, bench)
    order = {"hooks": 0, "verus": 1, "bench": 2}
    lines = sorted(checks, key=lambda c: (order.get(c, 1), c))
    print("\n".join(lines))


if __name__ == "__main__":
    main()
