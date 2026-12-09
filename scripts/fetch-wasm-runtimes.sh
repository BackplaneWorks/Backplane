#!/usr/bin/env bash
# Fetch optional client-side OpenCASCADE WASM runtime (`occt-import-js`, LGPL-2.1)
# into a scratch/runtime directory served at `/wasm/occt-import-js/` by `scripts/serve-wasm.ts`.
# Never commits large binary WASM blobs into git.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/lib-bptmp.sh"

DEST="${1:-$BP_TMP/wasm-runtimes/occt-import-js}"
mkdir -p "$DEST"

if [ -f "$DEST/occt-import-js.js" ] && [ -f "$DEST/occt-import-js.wasm" ]; then
  echo "occt-import-js already staged at $DEST"
  ls -lh "$DEST/occt-import-js.js" "$DEST/occt-import-js.wasm"
  exit 0
fi

STAGE="$(mktemp -d "$BP_TMP/occt-fetch-XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT

echo "Fetching occt-import-js@0.0.23 (LGPL-2.1) into $DEST ..."
cd "$STAGE"
npm pack occt-import-js@0.0.23 >/dev/null
tar -xzf occt-import-js-*.tgz
cp package/dist/occt-import-js.js "$DEST/occt-import-js.js"
cp package/dist/occt-import-js.wasm "$DEST/occt-import-js.wasm"
cp package/LICENSE "$DEST/LICENSE" 2>/dev/null || true

ls -lh "$DEST/occt-import-js.js" "$DEST/occt-import-js.wasm"
