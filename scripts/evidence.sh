#!/usr/bin/env bash
# Evidence run for one crate (VER-2 exception, recorded in spec/TASK.md).
#
# The editor hooks run `cargo clippy`/`cargo test` in a shell that has no
# DATABASE_URL or SMG_* variables, so the database-backed and TLS-backed server
# tests cannot run there, and their output is cut to the last 40 lines, which
# hides whole test binaries. This script loads the repository `.env` (never
# printed, never echoed) and runs the same two commands the hook runs, for one
# crate, so a worker has real evidence instead of a claim.
#
# Usage: bash scripts/evidence.sh <package> [test-filter]
#   bash scripts/evidence.sh superminigames-server
#   bash scripts/evidence.sh superminigames-server ws::
#   bash scripts/evidence.sh superminigames-engine --test match
#
# Clippy uses CI's per-crate lint levels (`.github/workflows/ci.yml`): the
# restricted crates get CI-2/CI-6 denied, the permissive ones (server, client,
# protocol) get them allowed. The hook omits those flags and pipes through
# `tail`, so its "clippy exit" is tail's, not clippy's.
set -uo pipefail

package="${1:?usage: scripts/evidence.sh <package> [test-filter]}"
shift || true

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root" || exit 1

if [ ! -f .env ]; then
  echo "scripts/evidence.sh: no .env in $repo_root" >&2
  exit 1
fi

# `set -a` exports every assignment; the file is never echoed and no value is
# printed by this script or by cargo.
set -a
# shellcheck disable=SC1091
. ./.env
set +a

case "$package" in
  superminigames-server | superminigames-client | superminigames-protocol)
    lint_flags=(-D warnings -A clippy::disallowed_methods -A clippy::disallowed_types)
    ;;
  *)
    lint_flags=(-D warnings -D clippy::disallowed_methods -D clippy::disallowed_types)
    ;;
esac

echo "== cargo clippy -p ${package} --all-targets -- ${lint_flags[*]}"
cargo clippy -p "$package" --all-targets -- "${lint_flags[@]}" 2>&1 | tail -60
clippy_status=${PIPESTATUS[0]}

echo "== cargo test -p ${package} $*"
cargo test -p "$package" "$@" 2>&1 | tail -120
test_status=${PIPESTATUS[0]}

echo "== clippy exit ${clippy_status}, test exit ${test_status}"
[ "$clippy_status" -eq 0 ] && [ "$test_status" -eq 0 ]
