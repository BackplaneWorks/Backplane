#!/usr/bin/env python3
"""Pin a Backplane KiCad release in native/host/src/kicad/install.rs: download, verify, fill in.

usage: scripts/kicad-pin.py <tag> [--platforms linux-x86_64,linux-aarch64,windows-x86_64,darwin-arm64] [--dir DIR] [--check] [--feed URL] [--json FILE]
  <tag>  e.g. backplane-kicad-v10.99.0-bp.13 (a release in install.rs FROM, or BLOOD_FROM for bp.18 and later)

For each platform named (default: linux-x86_64, windows-x86_64 and darwin-arm64, and linux-aarch64 when SHA256SUMS lists it):
  - its asset (backplane-kicad-<platform>-<version>.<tar.gz|zip>) must have a line in the release's SHA256SUMS;
  - the asset is downloaded (gh release download, into DIR, default $BP_TMP/kicad-pin/<tag>) and its sha256 must equal that line
    (the tarball's own SHA256SUMS line is the pin, never GitHub's artifact digest);
  - its manifest.json (the one root folder's) must say that platform and version; Windows and macOS must have the capability
    global-tables-seeded and a backplaneLibrary pin; macOS must say its minOs;
  - its install.rs line (LINUX, LINUX_ARM, WINDOWS, MAC) gets that version, release, asset, digest, size in bytes and minimum macOS version.
--feed URL reads SHA256SUMS and the assets from a staged http(s) folder instead of the release (a build before its tag; the hub installs
from the same folder with BACKPLANE_KICAD_FEED). --check verifies and prints without writing. Nothing is written unless every platform asked for passes.
--json FILE writes the checked pins as JSON ({platform: {version, release, asset, sha256, size, caps, min_os}}) instead of install.rs: what
.github/workflows/kicad-pins.yml signs into the KiCad pin feed (docs/kicad-pins.md).
"""
import hashlib, json, os, re, subprocess, sys, tarfile, zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
INSTALL = os.path.join(ROOT, "native/host/src/kicad/install.rs")
CONST = {"linux-x86_64": ("LINUX", "tar.gz"), "linux-aarch64": ("LINUX_ARM", "tar.gz"), "windows-x86_64": ("WINDOWS", "zip"), "darwin-arm64": ("MAC", "tar.gz")}
BLOOD_CONST = {"linux-x86_64": ("LINUX_BLOOD", "tar.gz"), "windows-x86_64": ("WINDOWS_BLOOD", "zip"), "darwin-arm64": ("MAC_BLOOD", "tar.gz")}
# Every release has these; linux-aarch64 (#1871) is pinned by default only from a release that has it.
REQUIRED = ["linux-x86_64", "windows-x86_64", "darwin-arm64"]


def die(msg):
    sys.exit(f"kicad-pin: {msg}")


def is_blood_version(version):
    m = re.search(r'-bp\.(\d+)', version)
    return bool(m and int(m.group(1)) >= 18)


def repo(blood=False):
    name = "BLOOD_FROM" if blood else "FROM"
    m = re.search(rf'pub const {name}: &str = "github\.com/([^"]+)"', open(INSTALL).read())
    return m.group(1) if m else die(f"no {name} in install.rs")


FEED = None


def gh_download(rep, tag, pattern, d):
    if FEED:
        import urllib.request
        try: urllib.request.urlretrieve(f"{FEED.rstrip('/')}/{pattern}", os.path.join(d, pattern))
        except Exception as e: die(f"could not download {pattern} from {FEED}: {e}")
        return
    r = subprocess.run(["gh", "release", "download", tag, "-R", rep, "-p", pattern, "-D", d, "--clobber"], capture_output=True, text=True)
    if r.returncode != 0: die(f"could not download {pattern} from {rep} {tag}: {r.stderr.strip()}")


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""): h.update(b)
    return h.hexdigest()


def manifest(path, fmt):
    if fmt == "zip":
        with zipfile.ZipFile(path) as z:
            names = [n for n in z.namelist() if n.count("/") == 1 and n.endswith("/manifest.json")]
            if len(names) != 1: die(f"{os.path.basename(path)}: no single <root>/manifest.json ({names[:3]})")
            return json.loads(z.read(names[0]))
    with tarfile.open(path, "r:gz") as t:
        for m in t:
            parts = m.name.lstrip("./").split("/")
            if len(parts) == 2 and parts[1] == "manifest.json":
                return json.load(t.extractfile(m))
    die(f"{os.path.basename(path)}: no <root>/manifest.json")


def main():
    args = sys.argv[1:]
    if not args or args[0].startswith("-"): die(__doc__)
    tag = args[0]; check = "--check" in args
    global FEED
    if "--feed" in args: FEED = args[args.index("--feed") + 1]
    plats = args[args.index("--platforms") + 1].split(",") if "--platforms" in args else None
    for p in plats or []:
        if p not in CONST: die(f"unknown platform {p}")
    version = tag.removeprefix("backplane-kicad-v")
    if not re.fullmatch(r"\d+\.\d+\.\d+-bp\.\d+(\.\d+)?", version): die(f"{tag} is not backplane-kicad-v<version>")
    d = args[args.index("--dir") + 1] if "--dir" in args else os.path.join(os.environ.get("BP_TMP", os.path.expanduser("~/.cache/bp-tmp")), "kicad-pin", tag)
    os.makedirs(d, exist_ok=True)
    rep = repo(blood=is_blood_version(version))
    gh_download(rep, tag, "SHA256SUMS", d)
    sums = {}
    for line in open(os.path.join(d, "SHA256SUMS")):
        f = line.split()
        if len(f) == 2: sums[f[1].lstrip("*").removeprefix("./")] = f[0].lower()
    if plats is None: plats = REQUIRED + [p for p in CONST if p not in REQUIRED and f"backplane-kicad-{p}-{version}.{CONST[p][1]}" in sums]
    pins = {}; feed = {}; engines = set()
    for p in plats:
        const, fmt = CONST[p]
        asset = f"backplane-kicad-{p}-{version}.{fmt}"
        want = sums.get(asset) or die(f"SHA256SUMS of {tag} has no line for {asset}")
        if not re.fullmatch(r"[0-9a-f]{64}", want): die(f"{asset}: SHA256SUMS says {want!r}, not a sha256")
        path = os.path.join(d, asset)
        if not (os.path.isfile(path) and sha256(path) == want): gh_download(rep, tag, asset, d)
        got = sha256(path)
        if got != want: die(f"{asset}: downloaded sha256 {got} is not SHA256SUMS's {want}")
        m = manifest(path, fmt)
        eng = "blood" if m.get("engine") == "blood" else "regular"
        engines.add(eng)
        if len(engines) > 1:
            die(f"{asset}: refusing to mix regular KiCad and Backplane-eCAD assets in one pin run")
        if eng == "blood":
            if p not in BLOOD_CONST: die(f"{asset}: no Blood pin constant for platform {p}")
            const, fmt = BLOOD_CONST[p]
        caps = m.get("capabilities", [])
        bad = []
        if m.get("platform") != p: bad.append(f"platform {m.get('platform')!r}")
        if m.get("version") != version: bad.append(f"version {m.get('version')!r}")
        if not p.startswith("linux-") and "global-tables-seeded" not in caps: bad.append("no global-tables-seeded")
        if not p.startswith("linux-") and not (m.get("backplaneLibrary") or {}).get("commit"): bad.append("no backplaneLibrary pin")
        if p == "darwin-arm64" and not (isinstance(m.get("minOs"), str) and re.fullmatch(r"[0-9]+(?:\.[0-9]+)*", m["minOs"])):
            bad.append("missing or invalid minOs")
        if bad: die(f"{asset}: manifest {', '.join(bad)}")
        lib = m.get("backplaneLibrary") or {}
        print(f"ok {p}: {asset} {os.path.getsize(path):,} bytes sha256 {got}; manifest {m.get('version')} {len(caps)} capabilities"
              f"{', minOs ' + m['minOs'] if m.get('minOs') else ''}{', library ' + str(lib.get('version')) + ' ' + str(lib.get('commit', ''))[:7] if lib else ''};"
              f" source {str(m.get('sourceCommit', ''))[:10]}")
        cli = m.get("cli") or ("bin/blood-kicad-cli.exe" if m.get("engine") == "blood" and fmt == "zip" else "bin/blood-kicad-cli" if m.get("engine") == "blood" else "bin/kicad-cli.exe" if fmt == "zip" else "bin/kicad-cli")
        pins[const] = (p, asset, got, fmt, os.path.getsize(path), cli)
        feed[p] = {"version": version, "release": tag, "asset": asset, "sha256": got, "size": os.path.getsize(path), "caps": sorted(set(caps)), **({"min_os": m["minOs"]} if m.get("minOs") else {})}
    if "--json" in args:
        out = args[args.index("--json") + 1]
        with open(out, "w") as f: json.dump(feed, f, indent=1, sort_keys=True)
        print(f"wrote {', '.join(feed)} to {out}; install.rs not written"); return
    if check: print("checked; install.rs not written (--check)"); return
    s = open(INSTALL).read()
    for const, (p, asset, digest, fmt, size, cli) in pins.items():
        rx = re.compile(rf'^pub const {const}: Package = Package \{{[^\n]*\}};$', re.M)
        if len(rx.findall(s)) != 1: die(f"install.rs: no single `pub const {const}` line")
        minimum = [int(v) for v in feed[p]["min_os"].split(".")] if p == "darwin-arm64" else []
        line = (f'pub const {const}: Package = Package {{ platform: "{p}", version: "{version}", release: "{tag}", asset: "{asset}", '
                f'sha256: "{digest}", format: "{fmt}", cli: "{cli}", size: {size}, caps: &[], min_os: &{minimum} }};')
        s = rx.sub(lambda _: line, s)
    open(INSTALL, "w").write(s)
    left = re.findall(r'sha256: "PIN-ME[^"]*"', s)
    print(f"wrote {', '.join(pins)} in {os.path.relpath(INSTALL, ROOT)}" + (f"; placeholders left: {left}" if left else ""))


if __name__ == "__main__":
    main()
