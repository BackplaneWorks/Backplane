#!/bin/bash
# Local Rust build & test speed benchmark + regression guardrail.
# Usage:
#   scripts/bench-rust-local.sh --check                     # fast (<1s) static invariant checks
#   scripts/bench-rust-local.sh --profile-slow-tests [N]    # profile all backplane-hub unit tests, print top N (default 20)
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

mode=${1:---check}

if [ "$mode" = "--check" ]; then
  fail=0
  ok() { echo "ok: $*"; }
  bad() { echo "FAIL: $*" >&2; fail=1; }

  grep -q 'target-wincheck' scripts/windows-check.sh \
    && ok "windows-check.sh isolates CARGO_TARGET_DIR to target-wincheck" \
    || bad "windows-check.sh must use target-wincheck to avoid .cargo-lock contention with Linux tests"

  grep -qF 'native/*/target-wincheck' .gitignore \
    && ok ".gitignore ignores native/*/target-wincheck" \
    || bad ".gitignore must ignore native/*/target-wincheck so land.sh sees a clean tree"

  grep -q 'test --locked --offline' scripts/land-gate.sh \
    && grep -q 'test --all-targets --locked --offline' scripts/land-gate.sh \
    && ! grep -q 'cargo check --all-targets' scripts/land-gate.sh \
    && ! grep -q -- '--skip e2e' scripts/land-gate.sh \
    && ok "land-gate.sh uses single-pass cargo test matching dev-build.sh --gate (respecting host test=false helper bins, --all-targets for voice examples, no --skip e2e)" \
    || bad "land-gate.sh must use single-pass cargo test matching dev-build.sh --gate without redundant cargo check or --skip e2e"

  ! grep -q 'id="${c}_local"' scripts/land-gate.sh \
    && ok "land-gate.sh runs Linux tests and Windows cross-check in parallel locally and on Boat" \
    || bad "land-gate.sh still serializes Windows cross-check in local mode"

  for c in host gpui voice; do
    grep -q 'fuse-ld=mold' "native/$c/.cargo/config.toml" \
      && ok "native/$c/.cargo/config.toml configures mold linker" \
      || bad "native/$c/.cargo/config.toml missing mold linker config"
    grep -q 'lto = "off"' "native/$c/Cargo.toml" && grep -q 'incremental = true' "native/$c/Cargo.toml" \
      && ok "native/$c/Cargo.toml keeps fast profile (lto=off, incremental=true)" \
      || bad "native/$c/Cargo.toml missing fast profile optimizations"
    grep -qF '[profile.dev.package."*"]' "native/$c/Cargo.toml" \
      && ok "native/$c/Cargo.toml disables debuginfo for dev dependencies" \
      || bad "native/$c/Cargo.toml missing [profile.dev.package.\"*\"] debug=false"
  done

  helper_disabled=$(grep -c '^test = false$' native/host/Cargo.toml || true)
  [ "$helper_disabled" -ge 7 ] \
    && ok "native/host/Cargo.toml disables empty test harnesses on $helper_disabled helper binaries" \
    || bad "native/host/Cargo.toml should disable test harnesses on helper binaries (found $helper_disabled)"

  grep -q 'if !crate::copy::on()' native/host/src/agents/tests.rs \
    && ok "agents/tests.rs locks_up skips 30s lock_ticks spin in copy mode" \
    || bad "agents/tests.rs locks_up missing copy-mode guard"

  grep -q 'changed.recv()' native/host/src/net/alwayson/tunnel.rs \
    && ok "net/alwayson/tunnel.rs wakes on hub.changed instead of blind 10s sleep" \
    || bad "net/alwayson/tunnel.rs missing hub.changed wakeup"

  grep -q 'out.windows(2).any(|w| w == b"\\r\\n")' native/host/src/net/alwayson/tests.rs \
    && ok "net/alwayson/tests.rs reads HTTP status line without 10s WebSocket read_to_end timeout" \
    || bad "net/alwayson/tests.rs still uses read_to_end on WebSocket upgrade probe"

  bash -n scripts/land-gate.sh scripts/windows-check.sh scripts/dev-build.sh scripts/smoke-start.sh scripts/bench-rust-local.sh \
    && ok "shell syntax clean across local build/gate scripts" \
    || bad "shell syntax error in build/gate scripts"

  exit "$fail"
fi

if [ "$mode" = "--profile-slow-tests" ]; then
  top_n=${2:-20}
  . "$ROOT/scripts/lib-bptmp.sh"
  cd "$ROOT/native/host"
  BP_NO_BOAT=1 "$ROOT/scripts/cargo-q" test --locked --offline --no-run --bin backplane-hub >/dev/null
  python3 -I - "$top_n" <<'PY'
import subprocess, time, os, sys, tempfile, shutil, glob, concurrent.futures

top_n = int(sys.argv[1])
bins = [b for b in glob.glob("target/debug/build/backplane-hub/*/out/backplane_hub-*") if not b.endswith(".d")]
if not bins:
    bins = [b for b in glob.glob("target/debug/deps/backplane_hub-*") if os.access(b, os.X_OK) and not b.endswith(".d")]
bin_path = sorted(bins, key=os.path.getmtime)[-1]
env_base = os.environ.copy()
env_base["CARGO_MANIFEST_DIR"] = os.getcwd()

out = subprocess.check_output([bin_path, "--list", "--skip", "e2e"], env=env_base, text=True)
tests = [l.split(": test")[0] for l in out.splitlines() if l.endswith(": test")]
workers = min(24, max(4, (os.cpu_count() or 8)))
buckets = [tests[i::workers] for i in range(workers)]

def run_bucket(idx_bucket):
    idx, bucket = idx_bucket
    td = tempfile.mkdtemp(prefix=f"prof-b{idx}-", dir=os.environ.get("BP_TMP", "/tmp"))
    env = env_base.copy()
    env["TMPDIR"] = td
    results = []
    try:
        p = subprocess.Popen([bin_path, "--test-threads=1", "--exact"] + bucket, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env=env, bufsize=0)
        buf = b""
        cur_test = None
        t_start = time.monotonic()
        while True:
            ch = p.stdout.read(1)
            if not ch:
                break
            buf += ch
            if buf.endswith(b" ... "):
                line = buf.decode("utf-8", "replace")
                if "test " in line:
                    cur_test = line.split("test ", 1)[1][:-5]
                    t_start = time.monotonic()
            elif ch == b"\n":
                line = buf.decode("utf-8", "replace").strip()
                if cur_test is not None:
                    dt = time.monotonic() - t_start
                    status = line.rsplit(" ... ", 1)[-1] if " ... " in line else line
                    results.append((dt, cur_test, status))
                    cur_test = None
                buf = b""
        p.wait()
    finally:
        shutil.rmtree(td, ignore_errors=True)
    return results

t0 = time.monotonic()
all_res = []
with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as ex:
    for r in ex.map(run_bucket, enumerate(buckets)):
        all_res.extend(r)
wall = time.monotonic() - t0
all_res.sort(reverse=True)
total_cpu = sum(x[0] for x in all_res)
print(f"Profiled {len(all_res)} tests in {wall:.2f}s wall (sum={total_cpu:.2f}s)")
print(f"\nTOP {top_n} SLOWEST TESTS:")
for dt, name, st in all_res[:top_n]:
    print(f"{dt:7.3f}s  [{st}]  {name}")
print(f"\nTests > 1.0s: {sum(1 for x in all_res if x[0] >= 1.0)} (sum={sum(x[0] for x in all_res if x[0] >= 1.0):.2f}s)")
PY
  exit 0
fi

echo "usage: scripts/bench-rust-local.sh [--check | --profile-slow-tests [N]]" >&2
exit 2
