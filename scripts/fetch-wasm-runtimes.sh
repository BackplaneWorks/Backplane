#!/usr/bin/env bash
# Fetch optional client-side CAD WASM runtimes into `$BP_TMP/wasm-runtimes/`:
#   1. `occt-import-js@0.0.23` (LGPL-2.1 OpenCASCADE WASM for `.step`/`.stp`)
#   2. `solidcraft-web-0.56.0` (pinned SHA-256 official SolidCraft Web WASM for real `.sc` designs)
# Served by `scripts/serve-wasm.ts` at `/wasm/occt-import-js/` and `/wasm/solidcraft-web/`.
# Never commits large binary WASM blobs into git.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/lib-bptmp.sh"

BASE_DEST="${1:-$BP_TMP/wasm-runtimes}"
OCCT_DEST="$BASE_DEST/occt-import-js"
SC_DEST="$BASE_DEST/solidcraft-web"
SC_URL="https://github.com/tangency-labs/solidcraft/releases/download/v0.56.0/solidcraft-web-0.56.0.zip"
SC_SHA256="58823554e1df0fa5a3abadc6e9b329b48821259a688b5b149b8b648f1d727242"

mkdir -p "$OCCT_DEST" "$SC_DEST"

# 1. OpenCASCADE WASM (`occt-import-js`)
if [ -f "$OCCT_DEST/occt-import-js.js" ] && [ -f "$OCCT_DEST/occt-import-js.wasm" ]; then
  echo "occt-import-js already staged at $OCCT_DEST"
else
  STAGE="$(mktemp -d "$BP_TMP/occt-fetch-XXXXXX")"
  trap 'rm -rf "$STAGE"' EXIT
  echo "Fetching occt-import-js@0.0.23 (LGPL-2.1) into $OCCT_DEST ..."
  (cd "$STAGE" && npm pack occt-import-js@0.0.23 >/dev/null && tar -xzf occt-import-js-*.tgz)
  cp "$STAGE/package/dist/occt-import-js.js" "$OCCT_DEST/occt-import-js.js"
  cp "$STAGE/package/dist/occt-import-js.wasm" "$OCCT_DEST/occt-import-js.wasm"
  cp "$STAGE/package/LICENSE" "$OCCT_DEST/LICENSE" 2>/dev/null || true
  rm -rf "$STAGE"
fi

# 2. Pinned SolidCraft Web WASM v0.56.0
if [ -f "$SC_DEST/index.html" ] && ls "$SC_DEST"/solidcraft-web-*.wasm >/dev/null 2>&1; then
  echo "solidcraft-web v0.56.0 already staged at $SC_DEST"
else
  SC_STAGE="$(mktemp -d "$BP_TMP/sc-fetch-XXXXXX")"
  trap 'rm -rf "$SC_STAGE"' EXIT
  echo "Fetching pinned solidcraft-web-0.56.0.zip (95 MB) ..."
  curl -fSL "$SC_URL" -o "$SC_STAGE/solidcraft-web-0.56.0.zip"
  GOT_SHA="$(sha256sum < "$SC_STAGE/solidcraft-web-0.56.0.zip" | awk '{print $1}')"   # stdin: no `\` escape for a Windows path
  if [ "$GOT_SHA" != "$SC_SHA256" ]; then
    echo "SHA-256 mismatch for solidcraft-web-0.56.0.zip: expected $SC_SHA256, got $GOT_SHA" >&2
    exit 1
  fi
  echo "SHA-256 verified ($GOT_SHA). Unpacking into $SC_DEST ..."
  unzip -qo "$SC_STAGE/solidcraft-web-0.56.0.zip" -d "$SC_STAGE/unpacked"
  if [ -d "$SC_STAGE/unpacked/solidcraft-web-0.56.0" ]; then
    cp -a "$SC_STAGE/unpacked/solidcraft-web-0.56.0/." "$SC_DEST/"
  else
    cp -a "$SC_STAGE/unpacked/." "$SC_DEST/"
  fi
  rm -rf "$SC_STAGE"
fi

ls -lh "$OCCT_DEST/occt-import-js.wasm" "$SC_DEST"/solidcraft-web-*.wasm
