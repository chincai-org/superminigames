#!/usr/bin/env bash
# Build the `client` crate for the browser and emit the wasm-bindgen package
# into `src/wasm/` (PLAN section 7, WSP-7). The output is generated, so it is
# git-ignored: run this after every change to `crates/client`.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
web="$(dirname "$here")"
root="$(dirname "$web")"

profile="${PROFILE:-debug}"
target="wasm32-unknown-unknown"

if [ "$profile" = "release" ]; then
  cargo build -p superminigames-client --features wasm --target "$target" --release
  wasm="target/$target/release/superminigames_client.wasm"
else
  cargo build -p superminigames-client --features wasm --target "$target"
  wasm="target/$target/debug/superminigames_client.wasm"
fi

cd "$root"
wasm-bindgen --target web --out-dir "$web/src/wasm" --out-name superminigames_client "$wasm"
