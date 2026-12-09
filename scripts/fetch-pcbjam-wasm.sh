#!/usr/bin/env bash
# Stage or build the isolated GPL-3.0 PCBJam / KiCad-WASM runtime outside Backplane's source tree.
#
# LICENSE BOUNDARY (CRITICAL):
# PCBJam (`https://github.com/PCBJam/pcbjam`) and `PCBJam/kicad-source-mirror` are GPL-3.0.
# This script keeps all GPL-3.0 artifacts in an isolated scratch/runtime directory
# (`$BP_TMP/wasm-runtimes/vendor-gpl/pcbjam` by default) mounted by `scripts/serve-wasm.ts`
# at `/vendor-gpl/pcbjam/` and loaded by Backplane exclusively inside a sandboxed iframe
# over `postMessage` (`web/src/browser-mode/pcbjam-bridge.ts`).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/lib-bptmp.sh"

DEST="${1:-$BP_TMP/wasm-runtimes/vendor-gpl/pcbjam}"
PCBJAM_URL="${PCBJAM_BUNDLE_URL:-}"
mkdir -p "$DEST"

if [ -n "$PCBJAM_URL" ]; then
  echo "Downloading PCBJam GPL-3.0 WASM bundle from $PCBJAM_URL ..."
  curl -fsSL "$PCBJAM_URL" -o "$DEST/pcbjam-bundle.tar.gz"
  tar -xzf "$DEST/pcbjam-bundle.tar.gz" -C "$DEST"
  rm -f "$DEST/pcbjam-bundle.tar.gz"
  echo "Staged PCBJam WASM bundle at $DEST"
  exit 0
fi

cat <<EOF
PCBJam / KiCad-WASM (GPL-3.0) isolated staging helper
=====================================================
Target directory: $DEST

To stage a prebuilt PCBJam WASM bundle:
  PCBJAM_BUNDLE_URL=https://.../pcbjam-wasm.tar.gz scripts/fetch-pcbjam-wasm.sh

To build from upstream GPL-3.0 source in an isolated directory (outside Backplane):
  git clone --recursive https://github.com/PCBJam/pcbjam.git "$BP_TMP/pcbjam-src"
  # Follow PCBJam's Emscripten + wxWidgets build instructions, then copy its dist/ to:
  #   $DEST
  # and restart:
  #   bun scripts/serve-wasm.ts
EOF
