#!/usr/bin/env bash
# scripts/windows-setup.sh PKG VERSION OUT: Backplane-Setup.exe (deploy/windows/setup.nsi) from PKG, a Windows release as release.yml lays it out
# before it is zipped. Needs 7-Zip and NSIS 3 (makensis on PATH, or in its usual Windows folder; with Chocolatey it is installed). Runs on Windows and Linux.
# The release goes in as one .7z: 7-Zip compresses on every core, NSIS's own LZMA on one (16 minutes for 900 MB, for the same size).
# scripts/windows-setup.sh --unpacker FILE: 7-Zip's small 7zr.exe, which the setup unpacks that with, pinned. release.yml fetches it first, signs it and
# names it in SETUP_UNPACKER; without that it is fetched here.
set -euo pipefail
unpacker() {
  curl -fsSL --retry 5 --retry-all-errors -o "$1" https://github.com/ip7z/7zip/releases/download/25.01/7zr.exe
  echo "27cbe3d5804ad09e90bbcaa916da0d5c3b0be9462d0e0fb6cb54be5ed9030875  $1" | sha256sum -c - >&2 || { rm -f "$1"; echo "::error::7zr.exe is not the pinned file" >&2; exit 1; }
}
if [ "${1:-}" = --unpacker ] && [ $# = 2 ]; then mkdir -p "$(dirname "$2")"; unpacker "$2"; exit 0; fi
[ $# = 3 ] || { echo "usage: $0 PKG VERSION OUT | --unpacker FILE" >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd); pkg=$(cd "$1" && pwd); v=${2#v}; mkdir -p "$(dirname "$3")"; out=$(cd "$(dirname "$3")" && pwd)/$(basename "$3")
for f in backplane-gpui.exe backplane-hub.exe backplane.exe COMMIT; do [ -f "$pkg/$f" ] || { echo "::error::$1 is not a Windows release: no $f" >&2; exit 1; }; done
[[ "$v" =~ ^([0-9]+\.[0-9]+\.[0-9]+)(-[0-9A-Za-z.-]+)?$ ]] || { echo "::error::bad version $2" >&2; exit 1; }
v4=${BASH_REMATCH[1]}.0
find_nsis() { command -v makensis || { for d in "/c/Program Files (x86)/NSIS" "/c/Program Files/NSIS"; do [ -x "$d/makensis.exe" ] && { echo "$d/makensis.exe"; return 0; }; done; return 1; }; }
nsis=$(find_nsis) || { command -v choco >/dev/null && choco install nsis -y --no-progress >&2; nsis=$(find_nsis); } || { echo "::error::no makensis (NSIS 3)" >&2; exit 1; }
command -v 7z >/dev/null || { echo "::error::no 7z (7-Zip)" >&2; exit 1; }
p() { if command -v cygpath >/dev/null; then cygpath -w "$1"; else printf '%s' "$1"; fi; }
rm -f "$out"
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
if [ -n "${SETUP_UNPACKER:-}" ]; then cp "$SETUP_UNPACKER" "$tmp/7zr.exe"; else unpacker "$tmp/7zr.exe"; fi
# blocks of 64 MB: each core takes one
(cd "$pkg" && 7z a -t7z -mx=7 -m0=lzma2:d=64m:c=64m -mmt=on -bso0 -bsp0 "$(p "$tmp/app.7z")" .)
MSYS2_ARG_CONV_EXCL='*' "$nsis" -V2 -WX "-DAPP=$(p "$tmp/app.7z")" "-DUNPACKER=$(p "$tmp/7zr.exe")" "-DVERSION=$v" "-DVERSION4=$v4" "-DICON=$(p "$root/assets/icon/backplane.ico")" "-DOUT=$(p "$out")" "$(p "$root/deploy/windows/setup.nsi")"
[ -s "$out" ] && ls -l "$out"
