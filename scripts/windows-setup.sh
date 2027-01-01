#!/usr/bin/env bash
# scripts/windows-setup.sh PKG VERSION OUT: Backplane-Setup.exe (deploy/windows/setup.nsi) from PKG, a Windows release as release.yml lays it out
# before it is zipped. Needs NSIS 3 (makensis on PATH, or in its usual Windows folder; with Chocolatey it is installed). Runs on Windows and Linux.
set -euo pipefail
[ $# = 3 ] || { echo "usage: $0 PKG VERSION OUT" >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd); pkg=$(cd "$1" && pwd); v=${2#v}; mkdir -p "$(dirname "$3")"; out=$(cd "$(dirname "$3")" && pwd)/$(basename "$3")
for f in backplane-gpui.exe backplane-hub.exe backplane.exe COMMIT; do [ -f "$pkg/$f" ] || { echo "::error::$1 is not a Windows release: no $f" >&2; exit 1; }; done
[[ "$v" =~ ^([0-9]+\.[0-9]+\.[0-9]+)(-[0-9A-Za-z.-]+)?$ ]] || { echo "::error::bad version $2" >&2; exit 1; }
v4=${BASH_REMATCH[1]}.0
find_nsis() { command -v makensis || { for d in "/c/Program Files (x86)/NSIS" "/c/Program Files/NSIS"; do [ -x "$d/makensis.exe" ] && { echo "$d/makensis.exe"; return 0; }; done; return 1; }; }
nsis=$(find_nsis) || { command -v choco >/dev/null && choco install nsis -y --no-progress >&2; nsis=$(find_nsis); } || { echo "::error::no makensis (NSIS 3)" >&2; exit 1; }
p() { if command -v cygpath >/dev/null; then cygpath -w "$1"; else printf '%s' "$1"; fi; }
rm -f "$out"
MSYS2_ARG_CONV_EXCL='*' "$nsis" -V2 -WX "-DSRC=$(p "$pkg")" "-DVERSION=$v" "-DVERSION4=$v4" "-DICON=$(p "$root/assets/icon/backplane.ico")" "-DOUT=$(p "$out")" "$(p "$root/deploy/windows/setup.nsi")"
[ -s "$out" ] && ls -l "$out"
