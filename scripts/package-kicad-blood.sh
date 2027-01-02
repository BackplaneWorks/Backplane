#!/usr/bin/env bash
# scripts/package-kicad-blood.sh: build a downloadable Backplane-eCAD runtime archive
# matching native/host/src/kicad/install.rs and scripts/kicad-pin.py:
#   backplane-kicad-<platform>-<version>.<tar.gz|zip> + SHA256SUMS
#
# Layout inside backplane-kicad-<platform>-<version>/:
#   REVISION                        40-char kicad-blood commit
#   KICAD_LIBRARY_SOURCES.txt       library provenance from the stock KiCad package
#   manifest.json                   version, engineVersion, platform, engine="blood", capabilities, backplaneLibrary, sourceCommit
#   bin/
#     blood-kicad-cli[.exe]         Blood CLI
#     kicad-blood-ipc[.exe]         Blood IPC server
#     backplane-step2glb[.exe]      static STEP->GLB converter (beside blood-kicad-cli; no dynamic libTK*)
#     libkicad_blood.{so,dylib} | kicad_blood.dll
#     ngspice or ngspice_con.exe    console solver, with XSPICE models under lib/ngspice
#   licenses/
#     LICENSE, LICENSE.README, SOURCE   Blood GPL-3.0-or-later
#     LICENSE.CC-BY-SA-4.0              KiCad libraries CC-BY-SA-4.0
#     kicad-libraries/                  footprints, symbols, templates, packages3D, backplane-kicad-library
#     step2glb/                         OpenCascade LGPL-2.1 + exception + NOTICE.md
#   share/
#     backplane/api.desc            API schema from kicad-blood-ipc --api-descriptor
#     kicad/                        full share/kicad from stock KiCad (incl. 3dmodels, footprints, symbols, template, backplane-library)
#
# Zero regular C++ KiCad binaries are included.
#
# Usage:
#   scripts/package-kicad-blood.sh --out DIR --stock <17.4-unpacked-dir> [--version VER] [--platform PLAT]
#     [--blood-dir DIR] [--step2glb BIN] [--describe-json FILE] [--redist-dir DIR] [--min-os VER]
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
die() { echo "package-kicad-blood: $*" >&2; exit 1; }

out_dir=
stock=
version=10.99.0-bp.18.8
platform=
blood_dir=
step2glb_bin=
describe_file=
redist_dir=
min_os=

while [ $# -gt 0 ]; do
  case "$1" in
    --out)           [ $# -ge 2 ] || die "--out needs a value"; out_dir=$2; shift 2;;
    --stock)         [ $# -ge 2 ] || die "--stock needs a value"; stock=$2; shift 2;;
    --version)       [ $# -ge 2 ] || die "--version needs a value"; version=$2; shift 2;;
    --platform)      [ $# -ge 2 ] || die "--platform needs a value"; platform=$2; shift 2;;
    --blood-dir)     [ $# -ge 2 ] || die "--blood-dir needs a value"; blood_dir=$2; shift 2;;
    --step2glb)      [ $# -ge 2 ] || die "--step2glb needs a value"; step2glb_bin=$2; shift 2;;
    --describe-json) [ $# -ge 2 ] || die "--describe-json needs a value"; describe_file=$2; shift 2;;
    --redist-dir)    [ $# -ge 2 ] || die "--redist-dir needs a value"; redist_dir=$2; shift 2;;
    --min-os)        [ $# -ge 2 ] || die "--min-os needs a value"; min_os=$2; shift 2;;
    -h|--help)       sed -n '2,30p' "$0"; exit 0;;
    *)               die "unknown argument: $1";;
  esac
done

[ -n "$out_dir" ] || die "--out DIR is required"
[ -n "$stock" ] || die "--stock <unpacked-kicad-17.4-dir> is required"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+-bp\.[0-9]+(\.[0-9]+)*$ ]] || die "invalid --version: $version"

if [ -z "$platform" ]; then
  case "$(uname -s):$(uname -m)" in
    Linux:x86_64)         platform=linux-x86_64;;
    Linux:aarch64|Linux:arm64) platform=linux-aarch64;;
    Darwin:arm64|Darwin:aarch64) platform=darwin-arm64;;
    MINGW*:x86_64|MSYS*:x86_64|CYGWIN*:x86_64) platform=windows-x86_64;;
    *) die "unsupported host $(uname -s):$(uname -m); pass --platform";;
  esac
fi

case "$platform" in
  linux-x86_64|linux-aarch64)
    fmt=tar.gz; exe=; lib=libkicad_blood.so; build_target=linux;;
  darwin-arm64)
    fmt=tar.gz; exe=; lib=libkicad_blood.dylib; build_target=macos; min_os=${min_os:-15.0};;
  windows-x86_64)
    fmt=zip; exe=.exe; lib=kicad_blood.dll; build_target=windows-x64;;
  *) die "unsupported platform: $platform";;
esac

# A Mac program runs only from the version it was linked for: never the builder's own.
if [ "$build_target" = macos ]; then export MACOSX_DEPLOYMENT_TARGET=$min_os; fi

# Validate stock KiCad share/kicad + licences
stock_share=
for cand in "$stock/share/kicad" "$stock/KiCad.app/Contents/SharedSupport" "$stock/SharedSupport"; do
  if [ -d "$cand/footprints" ] && [ -d "$cand/symbols" ] && [ -d "$cand/3dmodels" ]; then
    stock_share=$cand
    break
  fi
done
[ -n "$stock_share" ] || die "stock dir $stock must contain share/kicad/{footprints,symbols,3dmodels}"
for req in KICAD_LIBRARY_SOURCES.txt licenses/LICENSE.CC-BY-SA-4.0 licenses/kicad-libraries; do
  [ -e "$stock/$req" ] || die "stock dir $stock is missing $req"
done
for req in NOTICE.md LICENSE_LGPL_21.txt OCCT_LGPL_EXCEPTION.txt; do
  [ -s "$root/deploy/licenses/step2glb/$req" ] || die "repo is missing deploy/licenses/step2glb/$req"
done

# Use BP_TMP (never /tmp) for multi-GB staging
. "$root/scripts/lib-bptmp.sh"
mkdir -p "$out_dir"
work=$(mktemp -d "$BP_TMP/pkg-blood.XXXXXX")
trap 'rm -rf "$work"' EXIT

if [ -z "$blood_dir" ]; then
  blood_dir="$work/blood-built"
  build_args=("$blood_dir")
  if [ "$build_target" = windows-x64 ] && [ "$(uname -s)" = Linux ]; then
    build_args+=(--target windows-x64)
  fi
  bash "$root/scripts/build-kicad-blood.sh" "${build_args[@]}"
fi

for f in "blood-kicad-cli$exe" "kicad-blood-ipc$exe" "$lib" REVISION share/backplane/api.desc licenses/SOURCE; do
  [ -s "$blood_dir/$f" ] || die "blood dir $blood_dir is missing $f"
done

if [ -z "$step2glb_bin" ]; then
  step2glb_bin="$work/backplane-step2glb$exe"
  STATIC=1 sh "$root/scripts/build-step2glb.sh" "$step2glb_bin"
fi
[ -s "$step2glb_bin" ] || die "backplane-step2glb not found at $step2glb_bin"

# Guard: refuse a backplane-step2glb that dynamically links OpenCascade (or libstdc++/libgcc on Linux)
# Never skip silently when an inspection tool is missing.
case "$platform" in
  linux-*)
    if command -v readelf >/dev/null 2>&1; then
      deps=$(readelf -d "$step2glb_bin" 2>&1) || die "readelf failed on $step2glb_bin"
      bad_occt=$(printf '%s\n' "$deps" | grep -E 'NEEDED.*(libTK|libOCCT|libstdc\+\+|libgcc_s)' || true)
    elif command -v ldd >/dev/null 2>&1; then
      deps=$(ldd "$step2glb_bin" 2>&1) || die "ldd failed on $step2glb_bin"
      bad_occt=$(printf '%s\n' "$deps" | grep -E 'libTK|libOCCT|libstdc\+\+|libgcc_s' || true)
    else
      die "neither readelf nor ldd is available to inspect $step2glb_bin"
    fi
    [ -z "$bad_occt" ] || die "refusing converter with non-system dynamic deps $step2glb_bin (rebuild with STATIC=1): $bad_occt"
    ;;
  darwin-*)
    otool_bin=$(command -v otool 2>/dev/null || command -v llvm-otool 2>/dev/null || ls /usr/bin/llvm-otool* 2>/dev/null | sort -V | tail -n 1 || true)
    [ -n "$otool_bin" ] && [ -x "$otool_bin" ] || die "no otool or llvm-otool available to inspect $step2glb_bin"
    deps=$("$otool_bin" -L "$step2glb_bin" 2>&1) || die "$otool_bin -L failed on $step2glb_bin"
    bad_occt=$(printf '%s\n' "$deps" | grep -E 'libTK|libOCCT|/opt/homebrew/' || true)
    [ -z "$bad_occt" ] || die "refusing dynamic OpenCascade/Homebrew converter $step2glb_bin (rebuild with STATIC=1): $bad_occt"
    ;;
  windows-*)
    if command -v llvm-readobj >/dev/null 2>&1; then
      deps=$(llvm-readobj --coff-imports "$step2glb_bin" 2>&1) || die "llvm-readobj failed on $step2glb_bin"
      bad_occt=$(printf '%s\n' "$deps" | grep -iE 'Name:.*TK[A-Za-z0-9_]+\.dll' || true)
    elif command -v objdump >/dev/null 2>&1; then
      deps=$(objdump -p "$step2glb_bin" 2>&1) || die "objdump -p failed on $step2glb_bin"
      bad_occt=$(printf '%s\n' "$deps" | grep -iE 'DLL Name:.*TK[A-Za-z0-9_]+\.dll' || true)
    else
      die "neither llvm-readobj nor objdump is available to inspect $step2glb_bin"
    fi
    [ -z "$bad_occt" ] || die "refusing dynamic OpenCascade converter $step2glb_bin (rebuild with STATIC=1): $bad_occt"
    ;;
esac

rev=$(tr -d '[:space:]' < "$blood_dir/REVISION")
pkg_root="backplane-kicad-$platform-$version"
stage="$work/$pkg_root"
mkdir -p "$stage/bin" "$stage/share/backplane" "$stage/licenses/step2glb"

# 1. Blood programs + static backplane-step2glb (zero regular C++ KiCad binaries)
cp -p "$blood_dir/blood-kicad-cli$exe" "$stage/bin/blood-kicad-cli$exe"
cp -p "$blood_dir/kicad-blood-ipc$exe" "$stage/bin/kicad-blood-ipc$exe"
cp -p "$blood_dir/$lib" "$stage/bin/$lib"
cp -p "$step2glb_bin" "$stage/bin/backplane-step2glb$exe"
chmod 0755 "$stage/bin/blood-kicad-cli$exe" "$stage/bin/kicad-blood-ipc$exe" "$stage/bin/backplane-step2glb$exe"
cp -p "$blood_dir/REVISION" "$stage/REVISION"
cp -p "$blood_dir/share/backplane/api.desc" "$stage/share/backplane/api.desc"
chmod 0644 "$stage/share/backplane/api.desc" "$stage/REVISION"

# Build the solver from pinned source on the builder. The installed app needs no PATH setup.
solver=ngspice
if [ "$platform" = windows-x86_64 ]; then solver=ngspice_con.exe; fi
BP_TMP="$work" python3 "$root/scripts/bundle-ngspice.py" "$platform" "$stage"

# 2. Per-platform share/kicad entries matching each system's 17.3 package (dereferencing symlinks)
mkdir -p "$stage/share/kicad"
share_entries=(3dmodels backplane-library colors footprints libwmf plugins resources schemas symbols template design-block-lib-table fp-lib-table sym-lib-table)
case "$platform" in
  linux-*) share_entries+=(demos);;
esac
for entry in "${share_entries[@]}"; do
  [ -e "$stock_share/$entry" ] || die "stock share/kicad is missing $entry"
  cp -RL "$stock_share/$entry" "$stage/share/kicad/$entry"
done

# 2b. Windows MSVC runtime redistributables (required for windows-x86_64)
if [ "$platform" = windows-x86_64 ]; then
  [ -n "$redist_dir" ] && [ -d "$redist_dir" ] || die "--redist-dir DIR is required for windows-x86_64 (msvcp140.dll, vcruntime140.dll, vcruntime140_1.dll, Redist.txt)"
  python3 - "$redist_dir" "$stage/bin" "$stage/licenses" <<'PY'
import os, shutil, sys
src, dst_bin, dst_lic = sys.argv[1:4]
by_lower = {f.lower(): os.path.join(src, f) for f in os.listdir(src) if os.path.isfile(os.path.join(src, f))}
for dll in ("msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"):
    if dll not in by_lower:
        sys.exit(f"package-kicad-blood: --redist-dir {src} is missing {dll}")
    shutil.copy2(by_lower[dll], os.path.join(dst_bin, os.path.basename(by_lower[dll])))
if "redist.txt" not in by_lower:
    sys.exit(f"package-kicad-blood: --redist-dir {src} is missing Redist.txt")
shutil.copy2(by_lower["redist.txt"], os.path.join(dst_lic, "Redist.txt"))
PY
fi

# 3. Licences and provenance (Blood GPL-3.0, KiCad libraries CC-BY-SA-4.0, OpenCascade LGPL-2.1 + exception)
cp -RL "$blood_dir/licenses/." "$stage/licenses/"
cp -p "$stock/KICAD_LIBRARY_SOURCES.txt" "$stage/KICAD_LIBRARY_SOURCES.txt"
cp -p "$stock/licenses/LICENSE.CC-BY-SA-4.0" "$stage/licenses/LICENSE.CC-BY-SA-4.0"
cp -RL "$stock/licenses/kicad-libraries" "$stage/licenses/kicad-libraries"
cp -p "$root/deploy/licenses/step2glb/NOTICE.md" \
      "$root/deploy/licenses/step2glb/LICENSE_LGPL_21.txt" \
      "$root/deploy/licenses/step2glb/OCCT_LGPL_EXCEPTION.txt" \
      "$stage/licenses/step2glb/"

# Guard: refuse builder home paths inside packaged binaries (ASCII & UTF-16LE)
python3 - "$stage/bin/blood-kicad-cli$exe" "$stage/bin/kicad-blood-ipc$exe" "$stage/bin/$lib" "$stage/bin/backplane-step2glb$exe" "$stage/bin/$solver" "$stage"/lib/ngspice/*.cm <<'PY'
import os, re, sys

home = os.environ.get("HOME", "")
patterns = [
    re.compile(rb'/home/[A-Za-z0-9._-]+/'),
    re.compile(rb'/Users/[A-Za-z0-9._-]+/'),
    re.compile(rb'[A-Za-z]:\\Users\\[A-Za-z0-9._-]+\\'),
]
if home and home not in ("/", "/root") and len(home) > 4:
    patterns.append(re.compile(re.escape(home.encode("utf-8"))))
allow = (b"/home/user/", b"/Users/user/", b"C:\\Users\\user\\")

bad = []
for path in sys.argv[1:]:
    data = open(path, "rb").read()
    # Check raw UTF-8/ASCII and UTF-16LE at both even and odd byte offsets
    haystacks = [
        data,
        data.decode("utf-16-le", errors="ignore").encode("utf-8", errors="ignore"),
        data[1:].decode("utf-16-le", errors="ignore").encode("utf-8", errors="ignore"),
    ]
    for hay in haystacks:
        for pat in patterns:
            for m in pat.finditer(hay):
                s = m.group(0)
                if any(s.startswith(a) for a in allow):
                    continue
                bad.append((os.path.basename(path), s.decode("utf-8", errors="replace")))
                break
if bad:
    sys.exit("package-kicad-blood: refusing binary containing builder home path: " + ", ".join(f"{b}:{s}" for b, s in bad[:5]))
PY

# Guard: assert zero regular C++ KiCad binaries slipped into the package
stray=$(find "$stage" -maxdepth 4 -type f \( -name 'kicad-cli' -o -name 'kicad-cli.exe' -o -name 'kicad' -o -name 'kicad.exe' -o -name 'pcbnew' -o -name 'pcbnew.exe' -o -name 'eeschema' -o -name 'eeschema.exe' \) || true)
[ -z "$stray" ] || die "refusing package containing regular KiCad binaries: $stray"

# Guard: on macOS, refuse a program that needs a newer system than the package says
if [[ "$platform" == darwin-* ]]; then
  for bin in "$stage/bin/blood-kicad-cli" "$stage/bin/kicad-blood-ipc" "$stage/bin/$lib" "$stage/bin/backplane-step2glb" "$stage/bin/ngspice" "$stage"/lib/ngspice/*.cm; do
    needs=$("$otool_bin" -l "$bin" | awk '$1 == "cmd" { c = $2 } c == "LC_BUILD_VERSION" && $1 == "minos" { print $2 } c == "LC_VERSION_MIN_MACOSX" && $1 == "version" { print $2 }' | sort -V | tail -n 1)
    [ -n "$needs" ] || die "$(basename "$bin") does not say which macOS it needs"
    [ "$(printf '%s\n' "$needs" "$min_os" | sort -V | tail -n 1)" = "$min_os" ] || [ "$needs" = "$min_os.0" ] || die "refusing $(basename "$bin"): it needs macOS $needs, and the package says $min_os"
  done
fi

# Guard: on Linux, refuse glibc > 2.35 or newer ELF ABI tags (DT_RELR / GNU2_TLS) so Ubuntu 22.04 (glibc 2.35) can run all binaries
if [[ "$platform" == linux-* ]]; then
  command -v readelf >/dev/null 2>&1 || die "readelf is required to verify Linux glibc compatibility"
  for bin in "$stage/bin/blood-kicad-cli" "$stage/bin/kicad-blood-ipc" "$stage/bin/$lib" "$stage/bin/backplane-step2glb" "$stage/bin/ngspice" "$stage"/lib/ngspice/*.cm; do
    bad_abi=$(readelf -V "$bin" 2>&1 | grep -E 'Name: (GLIBC_ABI_DT_RELR|GLIBC_ABI_GNU2_TLS|GLIBC_2\.(3[6-9]|[4-9][0-9]))' || true)
    [ -z "$bad_abi" ] || die "refusing $(basename "$bin") requiring newer glibc/ABI (> 2.35): $bad_abi"
  done
fi

# Guard: on x86_64 (Linux & Windows), refuse AVX/AVX-512 (ymm/zmm) instructions in Blood's three binaries
# (backplane-step2glb is excluded because its AVX2 sits behind a runtime CPU feature check).
if [ "$platform" = linux-x86_64 ] || [ "$platform" = windows-x86_64 ]; then
  objdump_bin=$(command -v objdump 2>/dev/null || command -v llvm-objdump 2>/dev/null || true)
  [ -n "$objdump_bin" ] && [ -x "$objdump_bin" ] || die "objdump or llvm-objdump is required to verify x86-64-v2 instructions"
  python3 - "$objdump_bin" "$stage/bin/blood-kicad-cli$exe" "$stage/bin/kicad-blood-ipc$exe" "$stage/bin/$lib" <<'PY'
import os, re, subprocess, sys

objdump = sys.argv[1]
pat = re.compile(r'\b[yz]mm[0-9]+\b', re.IGNORECASE)
bad = []
for path in sys.argv[2:]:
    proc = subprocess.Popen([objdump, "-d", path], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, errors="replace")
    hits = 0
    sample = ""
    assert proc.stdout is not None
    for line in proc.stdout:
        if pat.search(line):
            hits += 1
            if not sample:
                sample = line.strip()
    err = proc.stderr.read() if proc.stderr is not None else ""
    rc = proc.wait()
    if rc != 0:
        sys.exit(f"package-kicad-blood: {objdump} -d failed on {path} (exit {rc}): {err.strip()[:200]}")
    if hits:
        bad.append(f"{os.path.basename(path)} ({hits} insns, e.g. {sample})")
if bad:
    sys.exit("package-kicad-blood: refusing x86_64 Blood binary with AVX/AVX-512 (ymm/zmm) instructions (build with BLOOD_CPU=x86-64-v2): " + "; ".join(bad))
PY
fi

# 4. Generate manifest.json (require real --describe output or --describe-json; never silently fall back)
describe_json=""
if [ -n "$describe_file" ]; then
  [ -s "$describe_file" ] || die "--describe-json file is missing or empty: $describe_file"
  describe_json=$(cat "$describe_file")
elif [ -x "$stage/bin/kicad-blood-ipc$exe" ]; then
  describe_json=$(env -u KICAD_API_DESCRIPTOR -u KICAD_RUNTIME "$stage/bin/kicad-blood-ipc$exe" --describe 2>/dev/null || true)
fi
[ -n "$describe_json" ] || die "could not obtain kicad-blood-ipc --describe output; pass --describe-json FILE when cross-packaging"

python3 - "$stage/manifest.json" "$version" "$platform" "$rev" "$min_os" "$stock/manifest.json" "$describe_json" <<'PY'
import json, os, sys

out_path, version, platform, rev, min_os, stock_manifest_path, describe_json = sys.argv[1:8]
d = json.loads(describe_json)
engine_version = d.get("version") or ""
if not engine_version:
    sys.exit("package-kicad-blood: --describe JSON has no version")
raw_caps = d.get("capabilities")
if not isinstance(raw_caps, list) or "api-server" not in raw_caps:
    sys.exit("package-kicad-blood: --describe JSON has no valid capabilities list")

api_version = d.get("apiVersion", 2)
kicad_version = d.get("kicadVersion", "10.99.0")
file_formats = d.get("fileFormats", {"board": 20261031, "schematic": 20261130})
caps = sorted(set(raw_caps + ["global-tables-seeded"]))

backplane_library = None
if os.path.isfile(stock_manifest_path):
    sm = json.load(open(stock_manifest_path, encoding="utf-8"))
    if isinstance(sm.get("backplaneLibrary"), dict):
        backplane_library = sm["backplaneLibrary"]

manifest = {
    "manifestVersion": 2,
    "engine": "blood",
    "version": version,
    "engineVersion": engine_version,
    "platform": platform,
    "kicadVersion": kicad_version,
    "apiVersion": api_version,
    "ngspice": "bin/ngspice_con.exe" if platform.startswith("windows-") else "bin/ngspice",
    "apiDescriptor": "share/backplane/api.desc",
    "cli": "bin/blood-kicad-cli.exe" if platform.startswith("windows-") else "bin/blood-kicad-cli",
    "capabilities": caps,
    "fileFormats": file_formats,
    "license": "GPL-3.0-or-later",
    "sourceCommit": rev,
    "sourceRepository": "https://github.com/BackplaneWorks/Backplane-eCAD",
}
if backplane_library:
    manifest["backplaneLibrary"] = backplane_library
if min_os:
    manifest["minOs"] = min_os

with open(out_path, "w", encoding="utf-8") as f:
    json.dump(manifest, f, indent=2, sort_keys=True)
    f.write("\n")
PY

read -r unpacked_bytes file_count < <(python3 - "$stage" <<'PY'
import os, sys
total = 0
count = 0
for dp, _, fns in os.walk(sys.argv[1]):
    for fn in fns:
        p = os.path.join(dp, fn)
        total += os.lstat(p).st_size
        count += 1
print(total, count)
PY
)

asset="$pkg_root.$fmt"
archive="$out_dir/$asset"
rm -f "$archive"

if [ "$fmt" = tar.gz ]; then
  tar_flags=()
  if tar --version 2>/dev/null | grep -qi 'GNU tar'; then
    tar_flags=(--owner=0 --group=0 --numeric-owner --sort=name)
  else
    tar_flags=(--uid 0 --gid 0 --uname "" --gname "")
  fi
  if command -v pigz >/dev/null 2>&1; then
    tar "${tar_flags[@]}" -C "$work" -cf - "$pkg_root" | pigz -6 > "$archive"
  else
    tar "${tar_flags[@]}" -C "$work" -czf "$archive" "$pkg_root"
  fi
else
  python3 - "$work" "$pkg_root" "$archive" <<'PY'
import os, sys, zipfile
work, pkg_root, archive = sys.argv[1:4]
base = os.path.join(work, pkg_root)
with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
    for dirpath, dirnames, filenames in os.walk(base):
        dirnames.sort()
        filenames.sort()
        for fn in filenames:
            full = os.path.join(dirpath, fn)
            rel = os.path.relpath(full, work).replace(os.sep, "/")
            zf.write(full, rel)
PY
fi

compressed_bytes=$(python3 -c 'import os, sys; print(os.path.getsize(sys.argv[1]))' "$archive")
sha=$( (sha256sum "$archive" 2>/dev/null || shasum -a 256 "$archive") | awk '{print $1}' )
printf '%s  %s\n' "$sha" "$asset" > "$out_dir/SHA256SUMS"

echo "asset=$asset"
echo "archive=$archive"
echo "sha256=$sha"
echo "compressed_bytes=$compressed_bytes"
echo "unpacked_bytes=$unpacked_bytes"
echo "files=$file_count"
echo "ratio=$(python3 -c "print(f'{$unpacked_bytes / max($compressed_bytes, 1):.2f}x')")"
