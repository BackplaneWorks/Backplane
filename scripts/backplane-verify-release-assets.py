#!/usr/bin/env python3
"""Verify staged Backplane assets before stable, prerelease or nightly publication.

Usage: scripts/backplane-verify-release-assets.py DIR --version VERSION --expected-commit SHA [--platforms all|linux|linux-x64]
Run before renaming nightly manifest files. Only nightlies may select a subset of targets.
The signed manifest covers native archives. SHA256SUMS also covers the installer,
the macOS disk image, the Windows installer, legacy upgrade bundles and Android packages. Check the Android signers separately.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import stat
import subprocess
import tarfile
import zipfile

KEYS = Path(__file__).resolve().parents[1] / "native/host/src/update"
PLATFORMS = ("linux-x64", "linux-arm64", "darwin-arm64", "windows-x64")
TARGETS = {"all": PLATFORMS, "linux": ("linux-x64", "linux-arm64"), "linux-x64": ("linux-x64",)}
SIGNED = {"manifest.json", "manifest.json.sig", "manifest.json.keyid"}
SEXCRANDR_COMMON = (
    "sexcrandr-assets/shaders/pathtrace.wgsl",
    "sexcrandr-assets/ui_schema.json",
    "sexcrandr-assets/mat_logo.png",
    "sexcrandr-assets/fonts/Roboto.ttf",
    "sexcrandr-assets/fonts/RobotoMono.ttf",
    "sexcrandr-assets/hdris/studio_small_09.hdr",
    "sexcrandr-py/cli.py",
    "licenses/sexcrandr/NOTICE.md",
    "licenses/sexcrandr/SDL2-LICENSE.txt",
    "licenses/sexcrandr/imgui-LICENSE.txt",
    "licenses/sexcrandr/nlohmann-json-LICENSE.txt",
    "licenses/sexcrandr/cgltf-LICENSE.txt",
    "licenses/sexcrandr/stb-LICENSE.txt",
    "licenses/sexcrandr/OFL-1.1.txt",
    "licenses/sexcrandr/LICENSE-APACHE",
    "licenses/sexcrandr/oidn-third-party-programs.txt",
    "licenses/sexcrandr/oidn-third-party-programs-oneTBB.txt",
    "licenses/sexcrandr/oidn-third-party-programs-DPCPP.txt",
)
SEXCRANDR_REQUIRED = {
    "windows-x64": (
        "backplane-sexcrandr.exe",
        "wgpu_native.dll",
        "SDL2.dll",
        "OpenImageDenoise.dll",
        "OpenImageDenoise_core.dll",
        "OpenImageDenoise_device_cpu.dll",
        "tbb12.dll",
    ) + SEXCRANDR_COMMON,
    "linux-x64": (
        "backplane-sexcrandr",
        "sexcrandr-lib/libwgpu_native.so",
        "sexcrandr-lib/libOpenImageDenoise.so.2",
        "sexcrandr-lib/libOpenImageDenoise_core.so.2.5.1",
        "sexcrandr-lib/libOpenImageDenoise_device_cpu.so.2.5.1",
        "sexcrandr-lib/libtbb.so.12",
    ) + SEXCRANDR_COMMON,
    "linux-arm64": (
        "backplane-sexcrandr",
        "sexcrandr-lib/libwgpu_native.so",
    ) + SEXCRANDR_COMMON,
    "darwin-arm64": (
        "backplane-sexcrandr",
        "sexcrandr-lib/libwgpu_native.dylib",
        "sexcrandr-lib/libOpenImageDenoise.2.dylib",
        "sexcrandr-lib/libOpenImageDenoise_core.2.5.1.dylib",
        "sexcrandr-lib/libOpenImageDenoise_device_cpu.2.5.1.dylib",
        "sexcrandr-lib/libOpenImageDenoise_device_metal.2.5.1.dylib",
        "sexcrandr-lib/libtbb.12.dylib",
    ) + SEXCRANDR_COMMON,
}


def check(condition, message):
    if not condition:
        raise ValueError(message)


def digest(f):
    h = hashlib.sha256()
    while block := f.read(1024 * 1024):
        h.update(block)
    return h.hexdigest()


def checksums(text, expected):
    sums = {}
    for line in text.splitlines():
        m = re.fullmatch(r"([a-f0-9]{64})  ([^/\\]+)", line)
        check(m, f"expected a digest and bare filename in SHA256SUMS: {line!r}")
        sha, name = m.groups()
        check(name not in sums, f"duplicate checksum for {name}")
        sums[name] = sha
    check(sums.keys() == expected, f"wrong checksum entries: {sums.keys() ^ expected}")
    return sums


def telemetry_hub(path):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            matches = [n for n in archive.namelist() if n in ("backplane-hub.exe", "./backplane-hub.exe")]
            check(len(matches) == 1, f"missing or duplicate hub in {path}")
            data = archive.read(matches[0])
    else:
        data = None
        with tarfile.open(path, "r|gz") as archive:
            for entry in archive:
                if entry.name.removeprefix("./") == "backplane-hub":
                    check(data is None and entry.isfile(), f"invalid hub in {path}")
                    data = archive.extractfile(entry).read()
    check(data and b"bp-telemetry-release-v1" in data, f"missing release telemetry in {path}")
    return data


def verify_sexcrandr(path, target):
    wanted = set(SEXCRANDR_REQUIRED[target])
    if path.suffix == ".zip":
        present = set()
        seen = set()
        with zipfile.ZipFile(path) as archive:
            for info in archive.infolist():
                name = info.filename.replace("\\", "/").removeprefix("./")
                check(not stat.S_ISLNK(info.external_attr >> 16),
                      f"archive {path} contains symlink {name} (updater rejects links)")
                if info.is_dir():
                    continue
                check(name not in seen, f"duplicate archive entry {name} in {path}")
                seen.add(name)
                if name in wanted:
                    check(info.file_size > 0, f"empty SexyRendr entry {name} in {path}")
                    present.add(name)
    else:
        present = set()
        seen = set()
        with tarfile.open(path, "r|gz") as archive:
            for entry in archive:
                name = entry.name.removeprefix("./")
                check(not entry.issym() and not entry.islnk(),
                      f"archive {path} contains symlink or hardlink {name} (updater rejects links)")
                if entry.isdir():
                    continue
                check(name not in seen, f"duplicate archive entry {name} in {path}")
                seen.add(name)
                if name in wanted:
                    check(entry.isfile() and entry.size > 0, f"invalid or empty SexyRendr entry {name} in {path}")
                    present.add(name)
    missing = sorted(wanted - present)
    check(not missing, f"missing SexyRendr entries in {path} ({target}): {', '.join(missing)}")


def tar_entries(path, wanted):
    entries = {}
    with tarfile.open(path, "r|gz") as archive:
        for entry in archive:
            name = entry.name.removeprefix("./")
            if name in wanted:
                check(entry.isfile() and name not in entries, f"bad entry {name} in {path}")
                with archive.extractfile(entry) as stream:
                    entries[name] = digest(stream)
    check(entries.keys() == wanted.keys(), f"missing entries in {path}: {wanted.keys() - entries.keys()}")
    for name, sha in wanted.items():
        check(entries[name] == sha, f"unexpected {name} in {path}")


def verify_receipt(folder, target, version, sha, dmg_sha=None):
    receipt = folder / f"telemetry-{target}.json"
    expected = {
        "target": target, "version": version, "sha256": sha,
        "credentials": "matched", "events": ["active", "install", "update"],
    }
    if target == "darwin-arm64":
        check(dmg_sha, "missing disk image digest")
        expected["dmg_sha256"] = dmg_sha
    check(receipt.is_file() and json.loads(receipt.read_bytes()) == expected,
          f"missing or mismatched telemetry evidence for {target}")


def verify(root, version, commit, platforms="all", receipts=None):
    check(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", version), "invalid version")
    channel = "nightly" if "-nightly." in version else "beta" if "-" in version else "stable"
    check(platforms == "all" or channel == "nightly", "only nightlies can select fewer targets")
    targets = TARGETS[platforms]
    check(re.fullmatch(r"[0-9a-f]{40}", commit), "expected full commit SHA")
    tag = f"v{version}"
    prefix = f"backplane-{tag}-"
    native = {p: prefix + p + "-native." + ("zip" if p == "windows-x64" else "tar.gz")
              for p in targets}
    compat = {p: prefix + p + ("-cef" if p == "linux-x64" else "") + ".tar.gz"
              for p in targets if p != "windows-x64"}
    payload = set(native.values()) | set(compat.values()) | {"install.sh"}
    # Finder installs are checksummed separately. The signed update manifest stays native-only.
    if "darwin-arm64" in targets:
        payload.add(prefix + "darwin-arm64.dmg")
    # The Windows installer for people, named without a version so a link to the latest release's never changes. The updater takes the zip.
    if "windows-x64" in targets:
        payload.add("Backplane-Setup.exe")
    # Android is optional for nightlies. When present, verify the pair together.
    android = {prefix + "android.apk", prefix + "android.aab"}
    if channel != "nightly" or any((root / name).exists() for name in android):
        payload.update(android)
    expected = payload | SIGNED | {"SHA256SUMS"}
    present = {p.name for p in root.iterdir()}
    check(present == expected, f"unexpected or missing files: {present ^ expected}")
    for name in expected:
        path = root / name
        check(not path.is_symlink() and path.is_file() and path.stat().st_size, f"bad file {name}")
    sums = checksums((root / "SHA256SUMS").read_text(), payload)
    check((root / "manifest.json.keyid").read_bytes() == (KEYS / "release.keyid").read_bytes(),
          "wrong signing identity")
    subprocess.run(["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey",
                    KEYS / "release.pub", "-in", root / "manifest.json", "-sigfile",
                    root / "manifest.json.sig"], check=True)
    manifest = json.loads((root / "manifest.json").read_bytes())
    assets = {p: {"name": n, "sha256": sums[n], "size": (root / n).stat().st_size}
              for p, n in native.items()}
    check(manifest == {"schema": 1, "tag": tag, "version": version, "channel": channel,
                       "commit": commit, "assets": assets}, "signed manifest disagrees with release")
    hashes = {}
    for name in sorted(expected):
        with (root / name).open("rb") as f:
            hashes[name] = digest(f)
        if name in payload:
            check(hashes[name] == sums[name], f"wrong SHA-256 for {name}")
    installer = (root / "install.sh").read_text()
    subprocess.run(["sh", "-n", root / "install.sh"], check=True)
    check(tag in installer, "wrong installer version")
    for p, name in native.items():
        telemetry_hub(root / name)
        if receipts is not None:
            verify_receipt(receipts, p, version, hashes[name], hashes.get(prefix + p + ".dmg"))
        verify_sexcrandr(root / name, p)
        if p == "windows-x64":
            with zipfile.ZipFile(root / name) as archive:
                check(archive.namelist().count("COMMIT") == 1 and
                      archive.read("COMMIT") == (commit + "\n").encode(), f"wrong commit in {name}")
            continue
        check(hashes[name] in installer, f"wrong installer hash for {p}")
        tar_entries(root / name, {"COMMIT": hashlib.sha256((commit + "\n").encode()).hexdigest()})
        base = f"backplane-{p}/"
        contents = {base + f: hashes[f] for f in SIGNED}
        contents[base + "native.tar.gz"] = hashes[name]
        for member, value in [("NATIVE", name), ("VERSION", tag)]:
            contents[base + member] = hashlib.sha256((value + "\n").encode()).hexdigest()
        tar_entries(root / compat[p], contents)
    for name, sha in hashes.items():
        print(f"{sha}  {name}")


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("directory", type=Path)
    args.add_argument("--version", required=True)
    args.add_argument("--expected-commit", required=True)
    args.add_argument("--platforms", choices=TARGETS, default="all")
    args.add_argument("--telemetry-receipts", type=Path, help="require CI results for each signed native archive")
    options = args.parse_args()
    verify(options.directory, options.version, options.expected_commit, options.platforms, options.telemetry_receipts)
