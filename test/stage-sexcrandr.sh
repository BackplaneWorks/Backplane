#!/bin/bash
# The photo renderer a dev build ships (scripts/stage-sexcrandr.sh, build-sexcrandr.sh --dev-cache), without a compiler, a GPU or the network:
# a small copy of the checkout, and a stand-in cmake that "builds" a script saying which sources it came from.
set -eu
cd "$(dirname "$0")/.."
. scripts/lib-bptmp.sh
T=$(mktemp -d); trap 'rm -rf "${T:?}"' EXIT
unset SEXCRANDR_BUNDLE OIDN_ROOT SDL2_ROOT SEXCRANDR_BUILD_DIR
R=$T/checkout; DEV=$T/dev; export XDG_CACHE_HOME=$T/cache
export WGPU_ROOT=$T/wgpu HDRIS_DIR=$T/hdris SEXCRANDR_NO_OIDN=1 CMAKE_LOG=$T/cmake.log
mkdir -p "$R"/{scripts,deploy,native/sexcrandr_wgpu,native/sexcrandr} "$T"/{bin,hdris,wgpu/lib,wgpu/include/webgpu} "$DEV/sexcrandr/sexcrandr-venv"
touch "$T/wgpu/include/webgpu/webgpu.h" "$T/wgpu/lib/libwgpu_native.so"
cp scripts/build-sexcrandr.sh scripts/stage-sexcrandr.sh "$R/scripts/"
cp -r deploy/sexcrandr "$R/deploy/"; echo one > "$R/native/sexcrandr_wgpu/main.cpp"; echo doc > "$R/native/sexcrandr_wgpu/README.md"
git -C "$R" init -q; git -C "$R" add -A
cat > "$T/bin/cmake" <<'S'
#!/bin/bash
echo "$*" >> "$CMAKE_LOG"
case $1 in -S) mkdir -p "$4/assets"; cat "$2/main.cpp" > "$4/assets/source";;
  --build) [ -z "${CMAKE_HANGS:-}" ] || sleep 30
    [ -z "${CMAKE_FAILS:-}" ] || { echo "main.cpp:1: error: no such thing" >&2; echo "ninja: build stopped" >&2; exit 1; }
    printf '#!/bin/sh\n# %s --serve BACKPLANE_SEXCRANDR_EMBED\necho Usage: --scene\nexit 1\n' "$(cat "$2/assets/source")" > "$2/sexcrandr_wgpu"; chmod +x "$2/sexcrandr_wgpu";;
esac
S
printf '#!/bin/sh\n[ -z "${NO_SDL:-}" ]\n' > "$T/bin/pkg-config"
chmod +x "$T/bin/cmake" "$T/bin/pkg-config"; export PATH=$T/bin:$PATH
runs() { wc -l < "$CMAKE_LOG"; }; : > "$CMAKE_LOG"
stage() { S=$T/stage; rm -rf "$S"; mkdir "$S"; said=$(sh "$R/scripts/stage-sexcrandr.sh" "$S" "$DEV") || { echo "a stage failed: $1" >&2; exit 1; }; }
bad() { echo "FAIL: $*" >&2; echo "said: $said" >&2; exit 1; }
# program, assets and Python part of the stage are those of `$1` (main.cpp's word) and the folder `$2`
is() { grep -q "^# $1 " "$S/backplane-sexcrandr" && [ "$(cat "$S/sexcrandr-assets/source")" = "$1" ] && [ -d "$S/sexcrandr-lib" ] && diff -r "$S/sexcrandr-py" "$2" > /dev/null && [ -d "$S/sexcrandr-venv" ]; }

# a dev folder without a renderer never asked for one: nothing is built
rm -f "$DEV/sexcrandr/backplane-sexcrandr"; stage none; [ -z "$said$(ls "$S")" ] && [ "$(runs)" = 0 ] || bad "a renderer nobody asked for"
# the hand-made one of long ago, as every cut carried it
mkdir -p "$DEV"/sexcrandr/sexcrandr-{assets,lib,py}; echo ancient > "$DEV/sexcrandr/sexcrandr-assets/source"; touch "$DEV/sexcrandr/sexcrandr-py/cli.py"
printf '#!/bin/sh\n# ancient program\n' > "$DEV/sexcrandr/backplane-sexcrandr"; chmod +x "$DEV/sexcrandr/backplane-sexcrandr"; cp -a "$DEV/sexcrandr" "$T/before"

stage first; is one "$R/deploy/sexcrandr" && [ -z "$said" ] || bad "the first build is this checkout's"
n=$(runs); [ "$n" = 2 ] || bad "built once, not $n cmake calls"
stage again; is one "$R/deploy/sexcrandr" && [ "$(runs)" = "$n" ] || bad "unchanged sources are not built again"
echo '# new' >> "$R/deploy/sexcrandr/cli.py"; echo more >> "$R/native/sexcrandr_wgpu/README.md"
stage python; is one "$R/deploy/sexcrandr" && [ "$(runs)" = "$n" ] && [ -z "$said" ] || bad "new Python comes along without a compiler"
# published, then the program's sources change and it does not compile: the published one stays whole, old Python part included, and it is said
mkdir -p "$DEV/builds/b1"; cp -a "$S/." "$DEV/builds/b1/"; echo b1 > "$DEV/CURRENT"; cp -r "$R/deploy/sexcrandr" "$T/py1"
echo two > "$R/native/sexcrandr_wgpu/main.cpp"; echo '# newer' >> "$R/deploy/sexcrandr/cli.py"
CMAKE_FAILS=1 stage broken; is one "$T/py1" || bad "a failed build keeps the published renderer as a whole"
case "$said" in *"is OLD, of 20"*"error: no such thing"*) ;; *) bad "the old one is said with its date and the reason";; esac
n=$(runs); NO_SDL=1 stage nosdl; is one "$T/py1" && [ "$(runs)" = "$n" ] || bad "nothing is tried without SDL2"
case "$said" in *"is OLD"*"sudo apt install libsdl2-dev"*) ;; *) bad "what to install is said";; esac
# nothing published yet: the hand-made one, as a whole
rm "$DEV/CURRENT"; CMAKE_FAILS=1 stage handmade; is ancient "$DEV/sexcrandr/sexcrandr-py" || bad "without a build before, the dev folder's own"
case "$said" in *"is OLD"*) ;; *) bad "the hand-made one is said too";; esac
# an SDK that is not here is not downloaded by a publish
printf '#!/bin/sh\ntouch "%s/curled"\n' "$T" > "$T/bin/curl"; chmod +x "$T/bin/curl"
WGPU_ROOT= stage nosdk; [ ! -e "$T/curled" ] || bad "a publish downloads"
case "$said" in *"is OLD"*"--dev-cache once"*) ;; *) bad "the missing SDK is said";; esac
# a build that hangs is stopped, and leaves nothing half-made
t=$SECONDS
CMAKE_HANGS=1 SEXCRANDR_BUILD_SECS=1 stage hangs; [ $((SECONDS - t)) -lt 15 ] || bad "a hanging build holds the publish"
case "$said" in *"is OLD"*) ;; *) bad "stopped, and said";; esac
[ -z "$(ls "$T/cache/backplane" | grep -xE 'sexcrandr-[0-9a-f]{20}\..*')" ] || bad "half-made bundles stay: $(ls "$T/cache/backplane")"
stage fixed; is two "$R/deploy/sexcrandr" && [ -z "$said" ] || bad "the next good build is the new one"
# the newest four are kept, the downloads beside them too
mkdir -p "$T/cache/backplane/sexcrandr-deps"
for i in 3 4 5 6; do echo "$i" > "$R/native/sexcrandr_wgpu/main.cpp"; stage "$i"; is "$i" "$R/deploy/sexcrandr" || bad "build $i"; done
[ "$(ls "$T/cache/backplane" | grep -cxE 'sexcrandr-[0-9a-f]{20}')" = 4 ] && [ -d "$T/cache/backplane/sexcrandr-deps" ] || bad "kept: $(ls "$T/cache/backplane")"
diff -r "$DEV/sexcrandr" "$T/before" || bad "the dev folder's own renderer was changed"
echo ok
