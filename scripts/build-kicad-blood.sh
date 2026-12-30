#!/usr/bin/env bash
# scripts/build-kicad-blood.sh [OUT] [--target windows-x64] [--stock PACKAGE]: Backplane-eCAD's runtime (blood-kicad-cli, kicad-blood-ipc and the
# kicad_blood library) in OUT (default dist/kicad-blood), the folder the hub and the client look for beside themselves
# (native/host/src/kicad/blood.rs, kicad-blood-sys). Built from the runtime commit of the client's editor
# (native/gpui/Cargo.toml, scripts/lib-blood.sh), never the checkout's working files, so the three always speak the same ABI.
#   KICAD_BLOOD_SRC=<checkout>  a kicad-blood checkout that has the commit (default: what cargo fetched, else fetched from its repository)
#   BLOOD=<compiler>            default ~/.blood/bin/blood
# Beside them goes share/backplane/api.desc, the API schema the hub needs to edit, written by this commit's own server (--api-descriptor):
# no KiCad is read. Backplane-eCAD is GPL-3.0-or-later: its licence and the commit of its source go in licenses/.
#   --stock <KiCad package>     also put KiCad's stock symbols, footprints and templates in share/kicad (about 460 MB, 15 MB packed; no 3D
#                               models), from an unpacked package of any system, with their licence and sources. Without them, and on a
#                               computer with no KiCad, the checks cannot compare parts with their libraries. Default: KICAD_STOCK_PACKAGE.
#   --target windows-x64        from Linux: lld-link (llvm-mingw's) with Microsoft's CRT and SDK as cargo-xwin fetched them
#                               (scripts/windows-check.sh --xwin fetches both). macOS is built on a Mac.
# A build of the same commit, compiler and target is kept (~/.cache/backplane/kicad-blood-<key>) and only copied again.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
die() { echo "build-kicad-blood: $*" >&2; exit 1; }
out=; target=; stock=${KICAD_STOCK_PACKAGE:-}
while [ $# -gt 0 ]; do case "$1" in
  --target) [ $# -ge 2 ] || die "--target needs a value"; target=$2; shift 2;;
  --stock) [ $# -ge 2 ] || die "--stock needs a value"; stock=$2; shift 2;;
  -*) die "unknown option $1";;
  *) [ -z "$out" ] || die "unexpected argument $1"; out=$1; shift;;
esac; done
out=${out:-$root/dist/kicad-blood}
host=; case "$(uname -s)" in Linux) host=linux;; Darwin) host=macos;; MINGW*|MSYS*|CYGWIN*) host=windows-x64;; *) die "unsupported system $(uname -s)";; esac
target=${target:-$host}
flags=()
if [ "$target" != "$host" ]; then
  [ "$target" = windows-x64 ] && [ "$host" = linux ] || die "cannot build $target on $host"
  flags=(--target x86_64-pc-windows-msvc)
fi
case "$target" in
  linux) exe=; lib=libkicad_blood.so;;
  macos) exe=; lib=libkicad_blood.dylib;;
  windows-x64) exe=.exe; lib=kicad_blood.dll;;
esac
if [ "$target" = windows-x64 ] || { [ "$target" = linux ] && [ "$(uname -m)" = x86_64 ]; }; then
  # Avoid AVX2 (-march=x86-64-v3) so older x86-64 CPUs without AVX2 do not SIGILL.
  export BLOOD_CPU="${BLOOD_CPU:-x86-64-v2}"
fi
blood=${BLOOD:-$HOME/.blood/bin/blood$([ "$host" = windows-x64 ] && echo .exe || true)}
[ -x "$blood" ] || die "no Blood compiler at $blood (set BLOOD)"
. "$root/scripts/lib-blood.sh"
rev=$(blood_runtime_rev) || exit 1
KICAD_BLOOD_SRC=$(blood_repo "$rev") || exit 1

libs=
if [ -n "$stock" ]; then
  for d in share/kicad KiCad.app/Contents/SharedSupport SharedSupport; do [ ! -d "$stock/$d/footprints" ] || { libs=$stock/$d; break; }; done
  [ -n "$libs" ] || die "no KiCad libraries in $stock"
  for f in symbols template/sym-lib-table template/fp-lib-table; do [ -e "$libs/$f" ] || die "$libs has no $f"; done
  for f in KICAD_LIBRARY_SOURCES.txt licenses/LICENSE.CC-BY-SA-4.0 licenses/kicad-libraries/kicad-{footprints,symbols,templates}/LICENSE.md; do [ -s "$stock/$f" ] || die "$stock has no $f: the libraries do not ship without it"; done
fi

sha() { sha256sum 2>/dev/null || shasum -a 256; }
key=$(printf '%s\n' "$rev" "$target" "$("$blood" --version)" "${BLOOD_CPU:-}" "${BLOOD_CC:-}" "$(sha < "${BASH_SOURCE[0]}")" | sha | cut -c1-16)
cache=${XDG_CACHE_HOME:-$HOME/.cache}/backplane; kept=$cache/kicad-blood-$key
if [ ! -f "$kept/REVISION" ]; then
  mkdir -p "$cache"; work=$(mktemp -d "$cache/.kicad-blood.XXXXXX"); trap 'rm -rf "$work"' EXIT
  mkdir "$work/src" "$work/out"
  git -C "$KICAD_BLOOD_SRC" archive "$rev" | tar -x -C "$work/src"
  if [ "$target" = linux ] && [ "$host" = linux ] && [ -z "${BLOOD_CC:-}" ]; then
    # Ubuntu 24.04+/26.04 toolchains emit GLIBC_ABI_DT_RELR (glibc 2.36+), GLIBC_ABI_GNU2_TLS (glibc 2.39+),
    # and fmod/fmodf@GLIBC_2.38 even when all other symbols are <= GLIBC_2.34. Keep Linux binaries runnable on Ubuntu 22.04 (glibc 2.35).
    real_cc=$(command -v clang 2>/dev/null || command -v cc 2>/dev/null || true)
    [ -n "$real_cc" ] && [ -x "$real_cc" ] || die "no clang or cc found for Linux build"
    mkdir -p "$work/bin"
    cat > "$work/bin/glibc_compat.c" <<'EOF'
extern double __bp_fmod(double, double);
extern float __bp_fmodf(float, float);
__asm__(".symver __bp_fmod, fmod@GLIBC_2.2.5");
__asm__(".symver __bp_fmodf, fmodf@GLIBC_2.2.5");
__attribute__((visibility("hidden"))) double __wrap_fmod(double x, double y) { return __bp_fmod(x, y); }
__attribute__((visibility("hidden"))) float __wrap_fmodf(float x, float y) { return __bp_fmodf(x, y); }
EOF
    "$real_cc" -c -fPIC -O2 -mtls-dialect=gnu "$work/bin/glibc_compat.c" -o "$work/bin/glibc_compat.o"
    cat > "$work/bin/blood-cc" <<EOF
#!/usr/bin/env bash
args=()
is_link=1
for a in "\$@"; do
  case "\$a" in
    -c|-S|-E|--version|-v) is_link=0; args+=("\$a") ;;
    -Wl,-z,pack-relative-relocs) ;;
    -mtls-dialect=gnu2) args+=("-mtls-dialect=gnu") ;;
    *) args+=("\$a") ;;
  esac
done
if [ "\$is_link" = 1 ]; then
  exec "$real_cc" "\${args[@]}" "$work/bin/glibc_compat.o" -Wl,--wrap=fmod -Wl,--wrap=fmodf -Wl,-z,nopack-relative-relocs
else
  exec "$real_cc" "\${args[@]}"
fi
EOF
    chmod +x "$work/bin/blood-cc"
    export BLOOD_CC="$work/bin/blood-cc"
  fi
  if [ "$target" = windows-x64 ] && [ "$host" = linux ]; then
    xwin=${XWIN_CACHE_DIR:-$HOME/.cache/cargo-xwin}/xwin
    [ -d "$xwin/crt" ] && [ -d "$xwin/sdk" ] || die "no Windows CRT and SDK in $xwin (scripts/windows-check.sh --xwin fetches them)"
    # lld-link and the compiler's runtime helpers from llvm-mingw, never its clang. Microsoft's CRT has no 128-bit division
    # (__udivti3, which Blood's barcode code needs): the helpers are named last, so only what nothing else defines comes from them.
    ll=$(ls -d "${WIN_LLVM_MINGW:-/nonexistent}" "$HOME"/.local/opt/llvm-mingw-* 2>/dev/null | sort -V | tail -1 || true)
    [ -x "$ll/bin/lld-link" ] || die "no lld-link (set WIN_LLVM_MINGW)"
    rt=$(ls "$ll"/lib/clang/*/lib/windows/libclang_rt.builtins-x86_64.a 2>/dev/null | tail -1 || true)
    [ -f "$rt" ] || die "no libclang_rt.builtins-x86_64.a in $ll"
    mkdir "$work/bin"; printf '#!/bin/sh\nexec "%s" "$@" "%s"\n' "$ll/bin/lld-link" "$rt" > "$work/bin/lld-link"
    chmod +x "$work/bin/lld-link"; export PATH="$work/bin:$PATH"
    export LIB="$xwin/crt/lib/x86_64;$xwin/sdk/lib/ucrt/x86_64;$xwin/sdk/lib/um/x86_64"
    # the IPC server's pipe listener is C (winpipe.c): clang on Linux takes its folders from C_INCLUDE_PATH
    inc=$xwin/sdk/include
    export INCLUDE="$xwin/crt/include;$inc/ucrt;$inc/um;$inc/shared" C_INCLUDE_PATH="$xwin/crt/include:$inc/ucrt:$inc/um:$inc/shared"
  fi
  build() { (cd "$work/src" && "$blood" build "$@"); }
  export BLOOD_DB="$work/db"
  build kicad_cli.main.main --release "${flags[@]+"${flags[@]}"}" -o "$work/out/blood-kicad-cli$exe"
  build kicad_ipc_server.main.main --release "${flags[@]+"${flags[@]}"}" -o "$work/out/kicad-blood-ipc$exe"
  build kicad_ffi --emit cdylib "${flags[@]+"${flags[@]}"}" -o "$work/out/$lib"
  # a program that starts here says so; a cross-built one is only looked at
  if [ "$target" = "$host" ]; then
    "$work/out/blood-kicad-cli$exe" --version >/dev/null || die "blood-kicad-cli does not start"
    "$work/out/kicad-blood-ipc$exe" --describe | grep -q '"api-server"' || die "kicad-blood-ipc --describe names no api-server"
  fi
  mkdir -p "$work/kept/share/backplane"
  # The schema is the same on every system: a cross-built server cannot run here, so this machine's writes it. Never a file an environment names.
  server=$work/out/kicad-blood-ipc$exe
  if [ "$target" != "$host" ]; then
    server=$work/host-ipc; (unset LIB INCLUDE C_INCLUDE_PATH; build kicad_ipc_server.main.main --release -o "$server")
  fi
  env -u KICAD_API_DESCRIPTOR -u KICAD_RUNTIME "$server" --api-descriptor "$work/kept/share/backplane/api.desc"
  [ -s "$work/kept/share/backplane/api.desc" ] || die "kicad-blood-ipc wrote no API schema"
  for f in "blood-kicad-cli$exe" "kicad-blood-ipc$exe" "$lib"; do
    [ -s "$work/out/$f" ] || die "$f was not built"; cp "$work/out/$f" "$work/kept/"
  done
  printf '%s\n' "$rev" > "$work/kept/REVISION"
  rm -rf "$kept"; mv "$work/kept" "$kept"
  # the kept builds: the newest four
  ls -dt "$cache"/kicad-blood-* | tail -n +5 | while read -r d; do rm -rf "$d"; done
fi
# files are replaced, not written into: a running server keeps the program it started from
mkdir -p "$out"
for f in "blood-kicad-cli$exe" "kicad-blood-ipc$exe" "$lib" REVISION; do cp "$kept/$f" "$out/.$f.new"; mv -f "$out/.$f.new" "$out/$f"; done
mkdir -p "$out/share/backplane"
cp "$kept/share/backplane/api.desc" "$out/share/backplane/.api.desc.new"; chmod 644 "$out/share/backplane/.api.desc.new"; mv -f "$out/share/backplane/.api.desc.new" "$out/share/backplane/api.desc"
rm -rf "$out/.licenses.new"; mkdir "$out/.licenses.new"
for f in LICENSE LICENSE.README; do
  if ! git -C "$KICAD_BLOOD_SRC" show "$rev:$f" > "$out/.licenses.new/$f" 2>/dev/null; then
    rm -f "$out/.licenses.new/$f"; echo "build-kicad-blood: ${rev:0:10} has no $f: this build is not for release" >&2
  fi
done
printf 'Backplane-eCAD, GPL-3.0-or-later\ncommit=%s\n' "$rev" > "$out/.licenses.new/SOURCE"
rm -rf "$out/licenses"; mv "$out/.licenses.new" "$out/licenses"
# The libraries come whole or not at all, and never stay from an earlier build with another package.
rm -rf "$out/share/.kicad.new"
if [ -n "$libs" ]; then
  mkdir "$out/share/.kicad.new"
  cp -RL "$libs/footprints" "$libs/symbols" "$libs/template" "$out/share/.kicad.new/"
  cp "$stock/KICAD_LIBRARY_SOURCES.txt" "$stock/licenses/LICENSE.CC-BY-SA-4.0" "$out/share/.kicad.new/"
  # these hold KiCad's exception for designs made with the libraries, which the general licence text does not
  for f in footprints symbols templates; do cp "$stock/licenses/kicad-libraries/kicad-$f/LICENSE.md" "$out/share/.kicad.new/LICENSE.kicad-$f.md"; done
fi
rm -rf "$out/share/kicad"
[ -z "$libs" ] || mv "$out/share/.kicad.new" "$out/share/kicad"
echo "$out: Backplane-eCAD ${rev:0:10} for $target$([ -n "$libs" ] && echo ", with KiCad's libraries" || echo ", WITHOUT KiCad's libraries (--stock)")"
