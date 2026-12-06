#!/bin/sh
# check-linux-archive.sh ARCHIVE.tar.gz : unpack a Linux release archive and fail if the embedded browser could not start from it.
# CEF reads icudtl.dat, the paks, the V8 snapshot and locales/ from the directory libcef.so was loaded from, and the client loads libcef.so through RUNPATH $ORIGIN or its delay-load trampoline:
# all of them must sit beside backplane-gpui (a missing one is a failed CHECK inside cef_initialize that kills the window). Used by release.yml on every Linux build.
set -eu
A=$(realpath "$1"); T=$(mktemp -d "${TMPDIR:-/tmp}/bp-archcheck.XXXXXX"); trap 'rm -rf "$T"' EXIT
tar -C "$T" -xzf "$A"
bad=0; miss() { echo "::error::$(basename "$A"): $1"; bad=1; }
for f in backplane-gpui libcef.so icudtl.dat resources.pak chrome_100_percent.pak chrome_200_percent.pak v8_context_snapshot.bin locales/en-US.pak; do
  [ -s "$T/$f" ] || miss "$f missing or empty beside backplane-gpui"
done
[ "$(ls "$T/locales" 2>/dev/null | grep -c '\.pak$')" -ge 20 ] || miss "locales/ has fewer than 20 .pak files"
[ ! -L "$T/libcef.so" ] || miss "libcef.so is a link (CEF would look for its files beside the link's target)"
linked=0; delayload=0; bin_arch=""
if command -v readelf > /dev/null; then
  if readelf -d "$T/backplane-gpui" | grep -q 'NEEDED.*\[libcef\.so\]'; then
    linked=1
  elif LC_ALL=C grep -aqF 'backplane-gpui: failed to lazy-load libcef.so' "$T/backplane-gpui" \
      && LC_ALL=C grep -aqF 'cef_initialize' "$T/backplane-gpui"; then
    delayload=1
  else
    miss "backplane-gpui neither links nor delay-loads libcef.so (built without the cef feature)"
  fi
  readelf -d "$T/backplane-gpui" | grep -Eq '(RUNPATH|RPATH).*\$ORIGIN' || miss "backplane-gpui has no \$ORIGIN runpath (libcef.so beside it would not be found)"
  arch_of() { readelf -h "$1" 2>/dev/null | sed -n 's/.*Machine:.*X86-64.*/x86_64/p; s/.*Machine:.*AArch64.*/aarch64/p'; }
  bin_arch=$(arch_of "$T/backplane-gpui")
  cef_arch=$(arch_of "$T/libcef.so")
  [ -n "$bin_arch" ] && [ "$bin_arch" = "$cef_arch" ] || miss "libcef.so arch '${cef_arch:-unknown}' does not match backplane-gpui arch '${bin_arch:-unknown}'"
  readelf --dyn-syms -W "$T/libcef.so" 2>/dev/null | awk '$4=="FUNC" && $7!="UND" && ($8=="cef_initialize" || index($8,"cef_initialize@")==1) {f=1} END{exit !f}' || miss "libcef.so does not export cef_initialize"
fi
# the loader resolves libcef.so to the archive's own copy, with no LD_LIBRARY_PATH (a runner of the archive's architecture only)
if [ "$linked" = 1 ] && [ "$(uname -m)" = "$bin_arch" ]; then
  L=$(env -u LD_LIBRARY_PATH ldd "$T/backplane-gpui" 2>/dev/null | awk '/libcef\.so/{print $3}')
  [ "$L" = "$T/libcef.so" ] || miss "libcef.so resolves to '${L:-nothing}', not the archive's own"
elif [ "$delayload" = 1 ] && [ "$(uname -m)" = "$bin_arch" ]; then
  L=$(env -u LD_LIBRARY_PATH ldd "$T/backplane-gpui" 2>/dev/null | awk '/libcef\.so/{print $3}')
  [ -z "$L" ] || miss "delay-loaded backplane-gpui unexpectedly links libcef.so at '$L'"
fi
[ $bad = 0 ] && echo "ok $(basename "$A"): libcef.so, icudtl.dat, resources.pak, chrome_{100,200}_percent.pak, v8_context_snapshot.bin and $(ls "$T/locales" | wc -l) locales beside backplane-gpui"
exit $bad
