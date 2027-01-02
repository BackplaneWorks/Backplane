#!/usr/bin/env bash
# Fetch optional client-side CAD WASM runtimes into `$BP_TMP/wasm-runtimes/` (or DEST):
#   1. `occt-import-js@0.0.23` (LGPL-2.1 OpenCASCADE WASM for `.step`/`.stp`; the npm registry's tarball, pinned SHA-256, no npm needed)
#   2. `solidcraft-web-0.80.0` (pinned SHA-256 official SolidCraft Web WASM for real `.sc` designs)
# Served by `scripts/serve-wasm.ts` at `/wasm/occt-import-js/` and `/wasm/solidcraft-web/`; serve-wasm.ts runs `... DEST occt` itself on start
# when OCCT is missing (as it does for PCBJam), so the 3D CAD tab needs no step by hand.
# Usage: fetch-wasm-runtimes.sh [DEST] [all|occt|solidcraft]   (BP_OCCT_DIR: OCCT's own folder, as serve-wasm.ts reads it)
# Never commits large binary WASM blobs into git.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/lib-bptmp.sh"

BASE_DEST="${1:-$BP_TMP/wasm-runtimes}"
WHAT="${2:-all}"
case "$WHAT" in all|occt|solidcraft) ;; *) echo "fetch-wasm-runtimes: what to fetch is all, occt or solidcraft, not '$WHAT'" >&2; exit 2;; esac
OCCT_DEST="${BP_OCCT_DIR:-$BASE_DEST/occt-import-js}"
OCCT_URL="https://registry.npmjs.org/occt-import-js/-/occt-import-js-0.0.23.tgz"
OCCT_SHA256="eaab9ca7bf02799360d8fc70468dc8bf78eb2073c3fafb1ff982006e558fc1f3"
SC_DEST="$BASE_DEST/solidcraft-web"
SC_URL="https://github.com/tangency-labs/solidcraft/releases/download/v0.80.0/solidcraft-web-0.80.0.zip"
SC_SHA256="9bd8fc9ad4ae25ae430c7a0963d482872bd76d6ef725406c2aa81fb12a5ba731"

# stdin, not a path argument: GNU sha256sum prefixes the hash with `\` when the path holds a `\` (a Windows temp folder)
sha256_file() { if command -v sha256sum >/dev/null 2>&1; then sha256sum < "$1" | awk '{print $1}'; else shasum -a 256 < "$1" | awk '{print $1}'; fi; }

# 1. OpenCASCADE WASM (`occt-import-js`): the two files land together (staged beside, then moved), so a half fetch never looks ready
if [ "$WHAT" = solidcraft ]; then :
elif [ -f "$OCCT_DEST/occt-import-js.js" ] && [ -f "$OCCT_DEST/occt-import-js.wasm" ]; then
  echo "occt-import-js already staged at $OCCT_DEST"
else
  mkdir -p "$OCCT_DEST"
  STAGE="$(mktemp -d "$BP_TMP/occt-fetch-XXXXXX")"
  trap 'rm -rf "$STAGE"' EXIT
  echo "Fetching occt-import-js@0.0.23 (LGPL-2.1, 4 MB) into $OCCT_DEST ..."
  curl --proto '=https' --tlsv1.2 -fsSL "$OCCT_URL" -o "$STAGE/occt.tgz"
  GOT_SHA="$(sha256_file "$STAGE/occt.tgz")"
  if [ "$GOT_SHA" != "$OCCT_SHA256" ]; then
    echo "SHA-256 mismatch for occt-import-js-0.0.23.tgz: expected $OCCT_SHA256, got $GOT_SHA" >&2
    exit 1
  fi
  (cd "$STAGE" && tar -xzf -) < "$STAGE/occt.tgz"   # no path to tar: GNU tar reads `E:\…` as a remote host:path (-f) or mangles it (-C)
  cp "$STAGE/package/LICENSE"* "$OCCT_DEST/" 2>/dev/null || true
  cp "$STAGE/package/dist/occt-import-js.js" "$OCCT_DEST/.occt-import-js.js.part"
  cp "$STAGE/package/dist/occt-import-js.wasm" "$OCCT_DEST/occt-import-js.wasm"
  mv "$OCCT_DEST/.occt-import-js.js.part" "$OCCT_DEST/occt-import-js.js"
  echo "occt-import-js ready (sha256 verified)"
  rm -rf "$STAGE"
fi

# 2. Pinned SolidCraft Web WASM v0.80.0
if [ "$WHAT" = occt ]; then :
elif [ "$(cat "$SC_DEST/.archive-sha256" 2>/dev/null)" = "$SC_SHA256" ] && [ -f "$SC_DEST/index.html" ] && ls "$SC_DEST"/solidcraft-web-*.wasm >/dev/null 2>&1; then
  echo "solidcraft-web v0.80.0 already staged at $SC_DEST"
else
  mkdir -p "$SC_DEST"
  SC_STAGE="$(mktemp -d "$BP_TMP/sc-fetch-XXXXXX")"
  trap 'rm -rf "$SC_STAGE"' EXIT
  echo "Fetching pinned solidcraft-web-0.80.0.zip (120 MiB) ..."
  curl -fSL "$SC_URL" -o "$SC_STAGE/solidcraft-web-0.80.0.zip"
  GOT_SHA="$(sha256_file "$SC_STAGE/solidcraft-web-0.80.0.zip")"   # stdin: no `\` escape for a Windows path
  if [ "$GOT_SHA" != "$SC_SHA256" ]; then
    echo "SHA-256 mismatch for solidcraft-web-0.80.0.zip: expected $SC_SHA256, got $GOT_SHA" >&2
    exit 1
  fi
  echo "SHA-256 verified ($GOT_SHA). Unpacking into $SC_DEST ..."
  unzip -qo "$SC_STAGE/solidcraft-web-0.80.0.zip" -d "$SC_STAGE/unpacked"
  rm -f "$SC_DEST"/solidcraft-web-*.js "$SC_DEST"/solidcraft-web-*_bg.wasm
  if [ -d "$SC_STAGE/unpacked/solidcraft-web-0.80.0" ]; then
    cp -a "$SC_STAGE/unpacked/solidcraft-web-0.80.0/." "$SC_DEST/"
  else
    cp -a "$SC_STAGE/unpacked/." "$SC_DEST/"
  fi
  printf '%s\n' "$SC_SHA256" > "$SC_DEST/.archive-sha256"
  rm -rf "$SC_STAGE"
fi

[ "$WHAT" = solidcraft ] || ls -lh "$OCCT_DEST/occt-import-js.wasm"
[ "$WHAT" = occt ] || ls -lh "$SC_DEST"/solidcraft-web-*.wasm
