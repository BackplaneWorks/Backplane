#!/bin/sh
# check-linux-archive.sh ARCHIVE.tar.gz : unpack a Linux release archive and fail if the embedded browser could not start from it.
# CEF reads icudtl.dat, the paks, the V8 snapshot and locales/ from the directory libcef.so was loaded from; on Linux x86_64/aarch64
# backplane-gpui lazy-loads libcef.so via its delay-load trampoline (native/gpui/build.rs, with RUNPATH $ORIGIN as fallback), and on
# other Linux architectures it links libcef.so directly with RUNPATH $ORIGIN. All runtime files must sit beside backplane-gpui
# (a missing one is a failed CHECK inside cef_initialize that kills the window). Used by release.yml on every Linux build.
set -eu
A=$(realpath "$1"); T=$(realpath "$(mktemp -d "${TMPDIR:-/tmp}/bp-archcheck.XXXXXX")"); trap 'rm -rf "$T"' EXIT
tar -C "$T" -xzf "$A"
bad=0; miss() { echo "::error::$(basename "$A"): $1"; bad=1; }
for f in backplane-gpui libcef.so icudtl.dat resources.pak chrome_100_percent.pak chrome_200_percent.pak v8_context_snapshot.bin locales/en-US.pak \
         backplane-sexcrandr sexcrandr-lib/libwgpu_native.so sexcrandr-assets/shaders/pathtrace.wgsl sexcrandr-assets/ui_schema.json sexcrandr-py/cli.py; do
  [ -s "$T/$f" ] || miss "$f missing or empty in archive"
done
[ -x "$T/backplane-gpui" ] || miss "backplane-gpui is not executable"
[ -x "$T/backplane-sexcrandr" ] || miss "backplane-sexcrandr is not executable"
[ "$(ls "$T/locales" 2>/dev/null | grep -c '\.pak$')" -ge 20 ] || miss "locales/ has fewer than 20 .pak files"
[ ! -L "$T/libcef.so" ] || miss "libcef.so is a link (CEF would look for its files beside the link's target)"
[ -z "$(find "$T/sexcrandr-lib" \( -type l -o \( -type f -links +1 \) \) 2>/dev/null)" ] || miss "sexcrandr-lib contains symlinks or hardlinks (updater rejects links)"
for font in "$T"/assets/fonts/noto-sans-cjk-jp/*.otf "$T"/assets/fonts/jetbrains-mono/*.ttf; do
  [ ! -e "$font" ] || miss "loose font in archive: ${font#"$T"/}"
done
elf_arch() {
  readelf -h "$1" 2>/dev/null | sed -n 's/.*Machine:.*X86-64.*/x86_64/p; s/.*Machine:.*AArch64.*/aarch64/p'
}
cef_mode=unknown; bin_arch=
if command -v readelf > /dev/null; then
  for lib in libcef.so libvk_swiftshader.so libvulkan.so.1; do
    [ -f "$T/$lib" ] || continue  # SwiftShader and the Vulkan loader are optional
    sections=$(readelf -SW "$T/$lib") || miss "cannot read $lib sections"
    if echo "$sections" | grep -Eq '[[:space:]]\.(z?debug_|symtab[[:space:]])'; then
      miss "$lib is unstripped"
    fi
  done
  bin_arch=$(elf_arch "$T/backplane-gpui")
  lib_arch=$(elf_arch "$T/libcef.so")
  if [ -n "$bin_arch" ] && [ "$bin_arch" != "$lib_arch" ]; then
    miss "libcef.so arch '${lib_arch:-unknown}' does not match backplane-gpui arch '$bin_arch'"
  fi
  if readelf -d "$T/backplane-gpui" 2>/dev/null | grep -q 'NEEDED.*\[libcef\.so\]'; then
    cef_mode=direct
  elif readelf --dyn-syms -W "$T/backplane-gpui" 2>/dev/null | grep -Eq '[[:space:]]dlopen(@|[[:space:]]|$)' \
    && readelf --dyn-syms -W "$T/backplane-gpui" 2>/dev/null | grep -Eq '[[:space:]]dlsym(@|[[:space:]]|$)' \
    && grep -aq 'backplane-gpui: failed to lazy-load libcef\.so' "$T/backplane-gpui"; then
    cef_mode=lazy
  else
    cef_mode=none
    miss "backplane-gpui neither links libcef.so nor embeds the CEF lazy-loader (built without the cef feature)"
  fi
  readelf -d "$T/backplane-gpui" 2>/dev/null | grep -Eq '(RUNPATH|RPATH).*\$ORIGIN' || miss "backplane-gpui has no \$ORIGIN runpath (libcef.so beside it would not be found)"
  sexc_arch=$(elf_arch "$T/backplane-sexcrandr")
  wgpu_arch=$(elf_arch "$T/sexcrandr-lib/libwgpu_native.so")
  if [ -n "$bin_arch" ] && [ -n "$sexc_arch" ] && [ "$bin_arch" != "$sexc_arch" ]; then
    miss "backplane-sexcrandr arch '$sexc_arch' does not match backplane-gpui arch '$bin_arch'"
  fi
  if [ -n "$bin_arch" ] && [ -n "$wgpu_arch" ] && [ "$bin_arch" != "$wgpu_arch" ]; then
    miss "sexcrandr-lib/libwgpu_native.so arch '$wgpu_arch' does not match backplane-gpui arch '$bin_arch'"
  fi
  readelf -d "$T/backplane-sexcrandr" 2>/dev/null | grep -Eq '(RUNPATH|RPATH).*\$ORIGIN/sexcrandr-lib' || miss "backplane-sexcrandr has no \$ORIGIN/sexcrandr-lib rpath"
  if readelf -d "$T/backplane-sexcrandr" 2>/dev/null | grep -q 'NEEDED.*\[libSDL2-'; then
    miss "backplane-sexcrandr dynamically links system libSDL2 (should link static SDL2 in releases)"
  fi
  for sym in cef_api_hash cef_initialize cef_execute_process; do
    readelf --dyn-syms -W "$T/libcef.so" 2>/dev/null | awk -v s="$sym" '$4=="FUNC" && $7!="UND" && ($8==s || index($8, s"@")==1) { ok=1 } END { exit !ok }' \
      || miss "libcef.so does not export $sym"
  done
else
  miss "readelf not found (install binutils to inspect ELF headers)"
fi
# verify the client resolves libcef.so to the archive's own copy, with no LD_LIBRARY_PATH (a runner of the archive's architecture only)
if [ -n "$bin_arch" ] && [ "$(uname -m)" = "$bin_arch" ] && [ -x "$T/backplane-gpui" ]; then
  if [ "$cef_mode" = direct ]; then
    L=$(env -u LD_LIBRARY_PATH ldd "$T/backplane-gpui" 2>/dev/null | awk '/libcef\.so/{print $3}')
    [ "$L" = "$T/libcef.so" ] || miss "libcef.so resolves to '${L:-nothing}', not the archive's own"
  elif [ "$cef_mode" = lazy ]; then
    mkdir -p "$T/.empty-home"
    ld_log="$T/.ld_debug"
    rc=0
    # Exercise the CEF delay-loader via the helper entrypoint (`--type=` invokes cef_api_hash and exits cleanly without
    # opening a display), with LD_LIBRARY_PATH, BACKPLANE_CEF, DISPLAY and XDG_CACHE_HOME cleared.
    if command -v timeout > /dev/null; then
      timeout 10 env -i HOME="$T/.empty-home" LD_DEBUG=files "$T/backplane-gpui" --type= >/dev/null 2>"$ld_log" || rc=$?
    else
      env -i HOME="$T/.empty-home" LD_DEBUG=files "$T/backplane-gpui" --type= >/dev/null 2>"$ld_log" || rc=$?
    fi
    L=$(sed -n 's/.*file=\(.*libcef\.so\) \[[0-9]*\];[[:space:]]*dynamically loaded by.*/\1/p' "$ld_log" | head -n 1)
    [ "$L" = "$T/libcef.so" ] || miss "lazy-loaded libcef.so resolved to '${L:-nothing}', not the archive's own ($T/libcef.so)"
    missing_sys=$(env -u LD_LIBRARY_PATH ldd "$T/libcef.so" 2>/dev/null | awk '/=> not found/{print $1}' | tr '\n' ' ')
    if [ "$rc" = 124 ] || [ "$rc" = 139 ]; then
      miss "lazy-load probe of $T/libcef.so crashed or timed out (exit $rc)"
    elif [ -z "$missing_sys" ]; then
      if grep -Eq 'failed to lazy-load libcef\.so|missing symbol .* in libcef\.so' "$ld_log" \
        || grep -F "file=$T/libcef.so " "$ld_log" | grep -q 'destroying link map' \
        || [ "$rc" = 134 ]; then
        miss "lazy-loading $T/libcef.so failed (exit $rc): $(grep -E 'failed to lazy-load|missing symbol' "$ld_log" | head -n 1)"
      fi
    else
      echo "::notice::$(basename "$A"): verified archive path resolution ($T/libcef.so); skipping full dlopen completion because host lacks libcef.so system deps: $missing_sys"
    fi
  fi
  if [ -x "$T/backplane-sexcrandr" ]; then
    WL=$(env -u LD_LIBRARY_PATH ldd "$T/backplane-sexcrandr" 2>/dev/null | awk '/libwgpu_native\.so/{print $3}')
    if [ "$WL" != "$T/sexcrandr-lib/libwgpu_native.so" ]; then
      miss "libwgpu_native.so resolves to '${WL:-nothing}', not the archive's own ($T/sexcrandr-lib/libwgpu_native.so)"
    fi
  fi
fi
[ $bad = 0 ] && echo "ok $(basename "$A"): libcef.so ($cef_mode), icudtl.dat, resources.pak, chrome_{100,200}_percent.pak, v8_context_snapshot.bin and $(ls "$T/locales" | wc -l) locales beside backplane-gpui"
exit $bad
