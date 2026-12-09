#!/usr/bin/env bash
# Stage or build the isolated GPL-3.0 PCBJam / KiCad-WASM runtime strictly outside Backplane's source tree.
#
# LICENSE BOUNDARY (CRITICAL):
# PCBJam (`https://github.com/PCBJam/pcbjam`) and `PCBJam/kicad-source-mirror` are GPL-3.0.
# This script keeps all GPL-3.0 sources and WASM artifacts in an isolated scratch/runtime directory
# (`$BP_TMP/wasm-runtimes/vendor-gpl/pcbjam` by default) served on a **separate origin** (`PORT+1`)
# by `scripts/serve-wasm.ts` and mounted by Backplane exclusively inside a separate-origin sandboxed
# iframe over `postMessage` (`web/src/browser-mode/pcbjam-bridge.ts`).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
. "$ROOT/scripts/lib-bptmp.sh"

PCBJAM_REPO="https://github.com/PCBJam/pcbjam.git"
PCBJAM_COMMIT="${PCBJAM_COMMIT:-4ae64e6a}"
DEST="${BP_PCBJAM_DIR:-$BP_TMP/wasm-runtimes/vendor-gpl/pcbjam}"
PCBJAM_URL="${PCBJAM_BUNDLE_URL:-}"
BUILD_FROM_SRC=0

for arg in "$@"; do
  case "$arg" in
    --build) BUILD_FROM_SRC=1 ;;
    *) DEST="$arg" ;;
  esac
done

mkdir -p "$DEST"

if [ -n "$PCBJAM_URL" ]; then
  echo "Downloading PCBJam GPL-3.0 WASM bundle from $PCBJAM_URL ..."
  curl -fsSL "$PCBJAM_URL" -o "$DEST/pcbjam-bundle.tar.gz"
  tar -xzf "$DEST/pcbjam-bundle.tar.gz" -C "$DEST"
  rm -f "$DEST/pcbjam-bundle.tar.gz"
  echo "Staged PCBJam WASM bundle at $DEST"
  exit 0
fi

if [ "$BUILD_FROM_SRC" = "1" ]; then
  SRC_DIR="$BP_TMP/pcbjam-gpl-src"
  if [ ! -d "$SRC_DIR/.git" ]; then
    git clone --recursive "$PCBJAM_REPO" "$SRC_DIR"
  fi
  git -C "$SRC_DIR" fetch origin
  git -C "$SRC_DIR" checkout "$PCBJAM_COMMIT"
  git -C "$SRC_DIR" submodule update --init --recursive
  if ! command -v docker >/dev/null 2>&1; then
    echo "fetch-pcbjam-wasm: docker is required to run upstream PCBJam's ./docker/build.sh." >&2
    exit 1
  fi
  echo "Building pinned PCBJam ($PCBJAM_COMMIT) in isolated directory $SRC_DIR ..."
  (
    cd "$SRC_DIR"
    ./docker/build.sh
    if [ -x ./tests/scripts/setup-kicad-wasm.sh ]; then
      ./tests/scripts/setup-kicad-wasm.sh
    fi
  )
  if [ -d "$SRC_DIR/dist" ]; then
    cp -a "$SRC_DIR/dist/." "$DEST/"
  fi
  echo "Built and staged isolated GPL-3.0 PCBJam WASM bundle at $DEST"
  exit 0
fi

cat <<EOF
PCBJam / KiCad-WASM (GPL-3.0) isolated staging helper
=====================================================
Pinned upstream commit: $PCBJAM_REPO @ $PCBJAM_COMMIT
Isolated output dir:    $DEST (served on separate origin PORT+1 by scripts/serve-wasm.ts)

Option 1 — Stage a prebuilt GPL-3.0 PCBJam WASM bundle:
  PCBJAM_BUNDLE_URL=https://.../pcbjam-wasm.tar.gz scripts/fetch-pcbjam-wasm.sh

Option 2 — Build pinned upstream PCBJam from source in \$BP_TMP (requires Emscripten emcc):
  scripts/fetch-pcbjam-wasm.sh --build
EOF
