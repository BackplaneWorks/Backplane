#!/bin/sh
# scripts/build-sexcrandr.sh [OUT]: build backplane-sexcrandr, the native wgpu-native
# GPU Path Tracer + Deferred PBR + Dear ImGui PCB studio renderer (SexyRendr), into OUT
# (default dist/backplane-sexcrandr, .exe on Windows) alongside:
#   <OUT's dir>/sexcrandr-assets/  (WGSL shaders, UI schema, fonts, 13 CC0 HDRIs)
#   <OUT's dir>/sexcrandr-lib/     (relocatable wgpu-native & OIDN shared libs; DLLs next to .exe on Windows)
#   <OUT's dir>/sexcrandr-py/      (standalone scene-preparation & watermark helper from deploy/sexcrandr)
#
# Automatically downloads & SHA-256 verifies pinned wgpu-native v29.0.1.1, OIDN v2.5.1,
# and the 13 CC0 Poly Haven HDRIs into ~/.cache/backplane/sexcrandr-deps/ when not overridden.
#
# Environment overrides:
#   WGPU_ROOT         Local wgpu-native v29 SDK path (skips download)
#   OIDN_ROOT         Local OIDN v2.5.1 SDK path (skips download)
#   SEXCRANDR_NO_OIDN Set to 1 to build without OIDN denoising
#   HDRIS_DIR         Local directory containing the 13 .hdr files (skips download)
#   SDL2_ROOT         Optional SDL2 dev kit path (Linux: the usr/ of libsdl2-dev, libsdl2-2.0-0 and libsdl2-classic, unpacked with dpkg -x, will do)
#   JOBS              Compile jobs at once (default: the build tool's own)
#   SEXCRANDR_OFFLINE Set to 1 to fail instead of downloading (a publish: scripts/stage-sexcrandr.sh)
set -eu
cd "$(dirname "$0")/.."
ROOT=$PWD
UNAME_S=$(uname -s)
EXE=; case "$UNAME_S" in MINGW*|MSYS*|CYGWIN*) EXE=.exe;; esac
# --dev-cache: the bundle for dev builds (scripts/stage-sexcrandr.sh), built once for the same sources and kept in
# ~/.cache/backplane/sexcrandr-<key>, the newest four; prints its folder. The folder also runs on another machine with the same system. --dev-path only prints it. The key leaves out
# deploy/sexcrandr: a dev build takes the Python part from its checkout, so a change there needs no compiler.
case "${1:-}" in
  --dev-cache|--dev-path)
    key=$(git ls-files -z native/sexcrandr_wgpu native/sexcrandr scripts/build-sexcrandr.sh ':!*.md' |
      xargs -0 sha256sum | sha256sum | cut -c1-20)
    bundle="${XDG_CACHE_HOME:-$HOME/.cache}/backplane/sexcrandr-$key"
    if [ "$1" = --dev-path ]; then echo "$bundle"; exit 0; fi
    if [ ! -d "$bundle" ]; then
      [ "$UNAME_S" != Linux ] || [ -n "${SDL2_ROOT:-}" ] || pkg-config --exists sdl2 ||
        { echo "build-sexcrandr: no SDL2 to build with (sudo apt install libsdl2-dev, or set SDL2_ROOT)" >&2; exit 1; }
      mkdir -p "$(dirname "$bundle")"
      tmp=$(mktemp -d "$bundle.XXXXXX")
      trap 'rm -rf "$tmp"' EXIT
      trap 'exit 1' HUP INT TERM
      # A CMake cache is bound to its source worktree.
      SEXCRANDR_BUILD_DIR="$tmp/build" sh scripts/build-sexcrandr.sh "$tmp/backplane-sexcrandr" >&2
      rm -rf "$tmp/build"
      # it starts, with its libraries: without a scene it answers with its usage, before it looks for a screen or a GPU
      usage=$("$tmp/backplane-sexcrandr" 2>&1) || true
      case "$usage" in *Usage:*) ;; *) echo "build-sexcrandr: the program does not run: $usage" >&2; exit 1;; esac
      if [ ! -d "$bundle" ]; then mv -T "$tmp" "$bundle"; fi
    fi
    touch "$bundle"
    # shellcheck disable=SC2010
    ls -t "$(dirname "$bundle")" | grep -xE 'sexcrandr-[0-9a-f]{20}' | tail -n +5 | while read -r old; do rm -rf "$(dirname "$bundle")/$old"; done
    echo "$bundle"
    exit 0;;
esac
OUT=${1:-dist/backplane-sexcrandr$EXE}
OUT_DIR=$(dirname "$OUT")
ASSETS_OUT="$OUT_DIR/sexcrandr-assets"
LIB_OUT="$OUT_DIR/sexcrandr-lib"
PY_OUT="$OUT_DIR/sexcrandr-py"
CACHE=${XDG_CACHE_HOME:-$HOME/.cache}/backplane
DEPS="$CACHE/sexcrandr-deps"
GEN=; command -v ninja >/dev/null 2>&1 && GEN="-G Ninja"

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

fetch_pinned() {
  url=$1; dst=$2; want=$3
  mkdir -p "$(dirname "$dst")"
  if [ -f "$dst" ] && [ "$(sha256_file "$dst")" = "$want" ]; then
    return 0
  fi
  if [ "${SEXCRANDR_OFFLINE:-0}" = 1 ]; then
    echo "build-sexcrandr: $(basename "$dst") not found, and nothing is downloaded here: run scripts/build-sexcrandr.sh --dev-cache once" >&2; exit 1
  fi
  echo "build-sexcrandr: fetching $(basename "$dst")..." >&2
  curl -fsSL --retry 3 -A "Backplane-SexyRendr/1.0" -o "$dst.part" "$url"
  got=$(sha256_file "$dst.part")
  if [ "$got" != "$want" ]; then
    echo "build-sexcrandr: sha256 mismatch for $(basename "$dst") (got $got, want $want)" >&2
    rm -f "$dst.part"
    exit 1
  fi
  mv "$dst.part" "$dst"
}

extract_zip() {
  arc=$1; dst=$2
  mkdir -p "$dst"
  if command -v unzip >/dev/null 2>&1; then
    unzip -qo "$arc" -d "$dst"
  else
    PY=${PYTHON:-$(command -v python3 || command -v python)}
    "$PY" -c "import zipfile, sys; zipfile.ZipFile(sys.argv[1]).extractall(sys.argv[2])" "$arc" "$dst"
  fi
}

case "$UNAME_S" in
  Darwin)
    PLAT="macos-arm64"
    WGPU_URL="https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-macos-aarch64-release.zip"
    WGPU_SHA="a5797a37b1adf720bcd5dcffb291edbbd5b7b14be0a3874c28e6393a655a7a3e"
    OIDN_URL="https://github.com/RenderKit/oidn/releases/download/v2.5.1/oidn-2.5.1.arm64.macos.tar.gz"
    OIDN_SHA="98e0aca8e7ab69e9f4f0191582a500fd8b0d9085d68662f18ab6469e934a6efd"
    OIDN_EXT="tar.gz"
    ;;
  MINGW*|MSYS*|CYGWIN*)
    PLAT="windows-x86_64-msvc"
    WGPU_URL="https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-windows-x86_64-msvc-release.zip"
    WGPU_SHA="7e67d7445c42aeb85e30f88930fd8d7d83ee769e3390aeb1ada75ebf3cf78132"
    OIDN_URL="https://github.com/RenderKit/oidn/releases/download/v2.5.1/oidn-2.5.1.x64.windows.zip"
    OIDN_SHA="f11f91bc072a5e3a564515724cb72ab8fcfbc445c84a84c197ff9b16cc01396f"
    OIDN_EXT="zip"
    ;;
  *)
    PLAT="linux-x86_64"
    WGPU_URL="https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-linux-x86_64-release.zip"
    WGPU_SHA="95a4d90c071005a98d03eab348beaa6b07e16eb00d1dcdb9f8348f75eb97ec5a"
    OIDN_URL="https://github.com/RenderKit/oidn/releases/download/v2.5.1/oidn-2.5.1.x86_64.linux.tar.gz"
    OIDN_SHA="743c3e2aff8c220d5d70fe6cb970fb3d36f2702d2693c61d1d148e404cf37cd6"
    OIDN_EXT="tar.gz"
    ;;
esac

# 1. Resolve or fetch pinned wgpu-native v29.0.1.1 SDK
WGPU=${WGPU_ROOT:-}
if [ -z "$WGPU" ]; then
  if [ -d "$ROOT/native/sexcrandr/third_party/wgpu/$PLAT/include" ]; then
    WGPU="$ROOT/native/sexcrandr/third_party/wgpu/$PLAT"
  else
    WGPU="$DEPS/wgpu-v29.0.1.1-$PLAT"
    if [ ! -f "$WGPU/include/webgpu/webgpu.h" ]; then
      ARC="$DEPS/wgpu-v29.0.1.1-$PLAT.zip"
      fetch_pinned "$WGPU_URL" "$ARC" "$WGPU_SHA"
      rm -rf "$WGPU.tmp"
      extract_zip "$ARC" "$WGPU.tmp"
      rm -rf "$WGPU" && mv "$WGPU.tmp" "$WGPU"
    fi
  fi
fi
[ -f "$WGPU/include/webgpu/webgpu.h" ] || { echo "build-sexcrandr: wgpu-native SDK not found at $WGPU" >&2; exit 1; }

# 2. Resolve or fetch pinned OIDN v2.5.1 SDK (optional if SEXCRANDR_NO_OIDN=1)
OIDN=${OIDN_ROOT:-}
if [ "${SEXCRANDR_NO_OIDN:-0}" != "1" ] && [ -z "$OIDN" ]; then
  if [ -d "$ROOT/native/sexcrandr/third_party/oidn/$PLAT/include" ]; then
    OIDN="$ROOT/native/sexcrandr/third_party/oidn/$PLAT"
  else
    OIDN="$DEPS/oidn-2.5.1-$PLAT"
    if [ ! -f "$OIDN/include/OpenImageDenoise/oidn.h" ]; then
      ARC="$DEPS/oidn-2.5.1-$PLAT.$OIDN_EXT"
      fetch_pinned "$OIDN_URL" "$ARC" "$OIDN_SHA"
      rm -rf "$OIDN.tmp" && mkdir -p "$OIDN.tmp"
      if [ "$OIDN_EXT" = "zip" ]; then
        extract_zip "$ARC" "$OIDN.tmp"
      else
        tar xzf "$ARC" -C "$OIDN.tmp"
      fi
      SUB=$(find "$OIDN.tmp" -mindepth 1 -maxdepth 1 -type d | head -n 1)
      rm -rf "$OIDN" && mv "${SUB:-$OIDN.tmp}" "$OIDN"
      rm -rf "$OIDN.tmp"
    fi
  fi
fi

# 3. Resolve or fetch the 13 pinned Poly Haven CC0 studio & environmental HDRIs
HDRIS=${HDRIS_DIR:-}
if [ -z "$HDRIS" ]; then
  HDRIS="$DEPS/hdris"
  mkdir -p "$HDRIS"
  MANIFEST="$ROOT/native/sexcrandr/assets_src/hdris/manifest.txt"
  if [ -f "$MANIFEST" ]; then
    while read -r fname res sha; do
      case "$fname" in ""|\#*) continue ;; esac
      stem=${fname%.hdr}
      url="https://dl.polyhaven.org/file/ph-assets/HDRIs/hdr/${res}/${stem}_${res}.hdr"
      fetch_pinned "$url" "$HDRIS/$fname" "$sha"
    done < "$MANIFEST"
  fi
fi

# 4. Configure and build native/sexcrandr_wgpu
BUILD=${SEXCRANDR_BUILD_DIR:-"$CACHE/sexcrandr-wgpu-build"}
RPATH=OFF
case "$UNAME_S" in Linux|Darwin) RPATH=ON;; esac
# Use the built-in stb PNG writer on packaged Macs to avoid a Homebrew dylib.
PNG_FLAGS=
[ "$UNAME_S" != Darwin ] || PNG_FLAGS=-DCMAKE_DISABLE_FIND_PACKAGE_PNG=ON
NET_FLAGS=
[ "${SEXCRANDR_OFFLINE:-0}" != 1 ] || NET_FLAGS=-DFETCHCONTENT_FULLY_DISCONNECTED=ON
# an unpacked libsdl2-dev: its SDL_config.h includes one from the folder of this architecture
[ "$UNAME_S" != Linux ] || [ -z "${SDL2_ROOT:-}" ] || export CPATH="$SDL2_ROOT/include/$(uname -m)-linux-gnu${CPATH:+:$CPATH}"
# shellcheck disable=SC2086
cmake -S native/sexcrandr_wgpu -B "$BUILD" $GEN $PNG_FLAGS $NET_FLAGS -DCMAKE_BUILD_WITH_INSTALL_RPATH="$RPATH" -DCMAKE_BUILD_TYPE=Release \
  -DWGPU_ROOT="$WGPU" \
  ${OIDN:+-DOIDN_ROOT="$OIDN"} \
  -DHDRIS_SRC_DIR="$HDRIS" \
  ${SDL2_ROOT:+-DSDL2_ROOT="$SDL2_ROOT"}
# shellcheck disable=SC2086
cmake --build "$BUILD" --config Release --parallel ${JOBS:-}

BIN="$BUILD/sexcrandr_wgpu$EXE"
[ -f "$BIN" ] || BIN="$BUILD/Release/sexcrandr_wgpu$EXE"
mkdir -p "$OUT_DIR" "$ASSETS_OUT" "$LIB_OUT"
cp "$BIN" "$OUT.tmp" && mv "$OUT.tmp" "$OUT"
chmod +x "$OUT" 2>/dev/null || true
rm -rf "$ASSETS_OUT" && cp -R "$BUILD/assets" "$ASSETS_OUT"
rm -rf "$PY_OUT" && cp -R "$ROOT/deploy/sexcrandr" "$PY_OUT"

# 5. Bundle relocatable wgpu-native & OIDN shared libraries alongside backplane-sexcrandr
rm -rf "$LIB_OUT" && mkdir -p "$LIB_OUT"
if [ "$UNAME_S" = "Darwin" ]; then
  cp -a "$WGPU/lib"/libwgpu_native*.dylib "$LIB_OUT/" 2>/dev/null || true
  [ -n "$OIDN" ] && [ -d "$OIDN/lib" ] && cp -a "$OIDN/lib"/libOpenImageDenoise*.dylib "$OIDN/lib"/libtbb*.dylib "$LIB_OUT/" 2>/dev/null || true
  for dylib in "$LIB_OUT"/libwgpu_native.dylib; do
    [ -f "$dylib" ] && install_name_tool -id "@rpath/$(basename "$dylib")" "$dylib" 2>/dev/null || true
  done
  install_name_tool -change "$WGPU/lib/libwgpu_native.dylib" "@rpath/libwgpu_native.dylib" "$OUT" 2>/dev/null || true
elif [ -n "$EXE" ]; then
  cp -f "$WGPU/lib"/*.dll "$OUT_DIR/" 2>/dev/null || true
  [ -n "$OIDN" ] && [ -d "$OIDN/bin" ] && cp -f "$OIDN/bin"/*.dll "$OUT_DIR/" 2>/dev/null || true
  if [ -f "$BUILD/SDL2.dll" ]; then
    cp -f "$BUILD/SDL2.dll" "$OUT_DIR/SDL2.dll"
  elif [ -n "${SDL2_ROOT:-}" ] && [ -f "$SDL2_ROOT/lib/x64/SDL2.dll" ]; then
    cp -f "$SDL2_ROOT/lib/x64/SDL2.dll" "$OUT_DIR/SDL2.dll"
  fi
else
  cp -a "$WGPU/lib"/libwgpu_native*.so* "$LIB_OUT/" 2>/dev/null || true
  if [ -n "$OIDN" ] && [ -d "$OIDN/lib" ]; then
    # Include the device backends and their transitive SYCL and TBB runtimes.
    cp -a "$OIDN/lib"/lib*.so* "$LIB_OUT/"
  fi
fi

echo "$OUT"
