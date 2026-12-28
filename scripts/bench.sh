#!/usr/bin/env bash
# T8.5 / VER-30..VER-32 (spec 19.5): run the Criterion benchmarks and compare
# them with the stored baseline.
#
#   scripts/bench.sh compare [crate...]   # run and compare with the baseline (default)
#   scripts/bench.sh save    [crate...]   # run and refresh the stored baseline
#
# With no crate arguments every crate that owns a bench target runs. The stored
# baseline lives in benches-baseline/: for each benchmark only the two files
# Criterion compares (estimates.json and sample.json) are tracked, under
# <group>/<bench>/<parameter>/stored/. A regression is printed by Criterion
# ("change: +x%") and never fails the script: VER-32 says it is reported in the
# change summary, never a merge blocker.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"

mode=${1:-compare}
shift || true

# crate manifest | package name | bench targets. The bench targets are named
# explicitly: `cargo bench --benches` also runs the library's test binary, which
# does not take Criterion's --save-baseline.
targets=(
    "crates/logic|superminigames-logic|scoring"
    "crates/core|superminigames-core|rng"
    "crates/protocol|superminigames-protocol|codec"
    "crates/engine|superminigames-engine|selection round"
    "crates/games/chess|superminigames-games-chess|tick"
    "crates/games/checkers|superminigames-games-checkers|tick"
    "crates/games/xiangqi|superminigames-games-xiangqi|tick"
    "crates/games/shogi|superminigames-games-shogi|tick"
    "crates/games/doushouqi|superminigames-games-doushouqi|tick"
    "crates/server|superminigames-server|gateway"
)

criterion_dir="${CARGO_TARGET_DIR:-$root/target}/criterion"
store="$root/benches-baseline"
baseline=stored

selected() {
    local pkg=$1
    shift
    [ "$#" -eq 0 ] && return 0
    local want
    for want in "$@"; do
        [ "$pkg" = "$want" ] && return 0
    done
    return 1
}

run() {
    local action=$1
    shift
    local entry manifest pkg benches bench
    for entry in "${targets[@]}"; do
        IFS='|' read -r manifest pkg benches <<<"$entry"
        selected "$pkg" "$@" || continue
        for bench in $benches; do
            cargo bench --manifest-path "$manifest/Cargo.toml" --bench "$bench" \
                -- "$action" "$baseline"
        done
    done
}

case "$mode" in
    save)
        run --save-baseline "$@"
        # Keep only the two files Criterion compares, so the stored baseline
        # stays small enough to commit and read.
        find "$criterion_dir" -type d -name "$baseline" -print0 |
            while IFS= read -r -d '' dir; do
                relative=${dir#"$criterion_dir"/}
                mkdir -p "$store/$relative"
                cp "$dir/estimates.json" "$dir/sample.json" "$store/$relative/"
            done
        echo "stored baseline updated in $store"
        ;;
    compare)
        if [ ! -d "$store" ]; then
            echo "no stored baseline at $store; run scripts/bench.sh save first" >&2
            exit 1
        fi
        mkdir -p "$criterion_dir"
        cp -R "$store/." "$criterion_dir/"
        run --baseline "$@"
        ;;
    *)
        echo "usage: scripts/bench.sh [compare|save] [crate...]" >&2
        exit 2
        ;;
esac
