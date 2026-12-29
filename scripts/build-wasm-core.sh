#!/usr/bin/env bash
# Build `native/wasm-core` -> `web/vendor/bp-wasm-core/bp-wasm-core.wasm`.
# Offloads compilation to the remote Linux builder via `scripts/bp-build.sh` by default so the local host stays light.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEFAULT_LANE="$(git -C "$ROOT" rev-parse --abbrev-ref HEAD 2>/dev/null | tr '/ ' '--' || echo wasm-core)"
LANE="${BP_WASM_LANE:-$DEFAULT_LANE}"
OUT="$ROOT/web/vendor/bp-wasm-core/bp-wasm-core.wasm"
mkdir -p "$(dirname "$OUT")"

if [ "${BP_WASM_LOCAL:-0}" = "1" ]; then
  cd "$ROOT/native/wasm-core"
  cargo test --lib -- --skip cross_client_tables_match_vendored_jsons
  cargo build --target wasm32-unknown-unknown --release
  cp target/wasm32-unknown-unknown/release/bp_wasm_core.wasm "$OUT"
else
  cd "$ROOT"
  . "$ROOT/scripts/lib-fleet.sh"
  HOST=$(bp_linux_host)
  scripts/bp-build.sh "$LANE" 'export PATH="$HOME/.cargo/bin:$PATH"; cd native/wasm-core && cargo test --lib -- --skip cross_client_tables_match_vendored_jsons && cargo build --target wasm32-unknown-unknown --release'
  scp -o BatchMode=yes "$HOST:bp-gpui-build/$LANE/.target/wasm32-unknown-unknown/release/bp_wasm_core.wasm" "$OUT"
fi

ls -lh "$OUT"
