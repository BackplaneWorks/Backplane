#!/bin/bash
# Tests scripts/main-build.sh (stale .last-failure clearing, SIGKILL synthesis, transient retry,
# failure notification deduplication, retry subcommand) and scripts/main-build-notify.mjs
# (local uberbot selection + bot.say, and fallback to thread.create when no uberbot exists).
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
. "$ROOT/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/main-build-test.XXXX")
trap 'rm -rf "$T"' EXIT

bash -n "$ROOT/scripts/main-build.sh" "$ROOT/scripts/dev-build.sh"
sh "$ROOT/scripts/check-no-dev-profile.sh"

# Helper: make a tiny bare origin + main clone with scripts/main-build.sh and a controllable fake dev-build.sh.
setup_repo() {
  local d=$1
  mkdir -p "$d/origin.git" "$d/repo" "$d/dev" "$d/tg"
  git -C "$d/origin.git" init --bare -q -b main
  git -C "$d/repo" init -q -b main
  git -C "$d/repo" config user.name "Test"
  git -C "$d/repo" config user.email "test@example.com"
  mkdir -p "$d/repo/scripts"
  cp "$ROOT/scripts/main-build.sh" "$d/repo/scripts/main-build.sh"
  cat > "$d/repo/scripts/worktree-gc.sh" <<'EOF'
#!/bin/sh
exit 0
EOF
  chmod +x "$d/repo/scripts/main-build.sh" "$d/repo/scripts/worktree-gc.sh"
  cat > "$d/repo/scripts/dev-build.sh" <<'EOF'
#!/bin/bash
set -u
DEV=${GPUI_DEV_DIR:?}
MODE=$(cat "$DEV/.fake-mode" 2>/dev/null || echo ok)
CNT_FILE="$DEV/.fake-count"
n=$(( $(cat "$CNT_FILE" 2>/dev/null || echo 0) + 1 ))
echo "$n" > "$CNT_FILE"
case "$MODE" in
  ok) exit 0;;
  fail-stale-137) exit 137;;
  retry-then-ok) [ "$n" -eq 1 ] && exit 137 || exit 0;;
  fail-real)
    echo 'hub tests: test "quote" failed' > "$DEV/.last-failure"
    echo 'failure log line 1' > "$DEV/.last-failure.log"
    exit 1;;
esac
EOF
  chmod +x "$d/repo/scripts/dev-build.sh"
  git -C "$d/repo" add scripts
  git -C "$d/repo" commit -q -m "seed main-build test"
  git -C "$d/repo" remote add origin "$d/origin.git"
  git -C "$d/repo" push -q -u origin main
}

# 1. SIGKILL (137) clears stale .last-failure, synthesizes SIGKILL reason, and notifies once.
D1="$T/case1"; setup_repo "$D1"
echo "stale failure from older commit" > "$D1/dev/.last-failure"
echo "fail-stale-137" > "$D1/dev/.fake-mode"
cat > "$D1/notify.sh" <<EOF
#!/bin/sh
printf '%s|%s|%s\n' "\$1" "\$2" "\$3" >> "$D1/notified.log"
echo "mock-notified"
EOF
chmod +x "$D1/notify.sh"
set +e
GPUI_DEV_DIR="$D1/dev" MAIN_TARGET="$D1/tg" MAIN_WT="$D1/wt" MAIN_FETCH=9999 MAIN_POLL=1 \
  MAIN_NOTIFY_CMD="$D1/notify.sh" "$D1/repo/scripts/main-build.sh" --once > "$D1/out.log" 2>&1
rc=$?
set -e
[ "$rc" = 137 ] || { echo "FAIL case1: expected rc 137, got $rc"; cat "$D1/out.log"; exit 1; }
grep -q "killed by SIGKILL (exit 137" "$D1/dev/.last-failure" || { echo "FAIL case1: stale .last-failure not replaced"; cat "$D1/dev/.last-failure"; exit 1; }
[ "$(wc -l < "$D1/notified.log")" = 1 ] || { echo "FAIL case1: expected 1 notify"; cat "$D1/notified.log"; exit 1; }
grep -q "killed by SIGKILL" "$D1/notified.log" || { echo "FAIL case1: notify missing SIGKILL reason"; cat "$D1/notified.log"; exit 1; }

# 2. retry subcommand clears .main-bad and .main-notified; real failure writes valid JSON BUILD and notifies once.
GPUI_DEV_DIR="$D1/dev" MAIN_TARGET="$D1/tg" MAIN_WT="$D1/wt" "$D1/repo/scripts/main-build.sh" retry > /dev/null
[ ! -e "$D1/dev/.main-bad" ] && [ ! -e "$D1/dev/.main-notified" ] || { echo "FAIL case2: retry did not clear state"; exit 1; }
echo "fail-real" > "$D1/dev/.fake-mode"
set +e
GPUI_DEV_DIR="$D1/dev" MAIN_TARGET="$D1/tg" MAIN_WT="$D1/wt" MAIN_FETCH=9999 MAIN_POLL=1 \
  MAIN_NOTIFY_CMD="$D1/notify.sh" "$D1/repo/scripts/main-build.sh" --once > "$D1/out2.log" 2>&1
rc=$?
set -e
[ "$rc" = 1 ] || { echo "FAIL case2: expected rc 1, got $rc"; exit 1; }
bun -e "const j = JSON.parse(require('fs').readFileSync('$D1/dev/BUILD','utf8')); if (j.phase !== 'failed') process.exit(1);"
[ "$(wc -l < "$D1/notified.log")" = 2 ] || { echo "FAIL case2: expected 2nd notify after retry"; cat "$D1/notified.log"; exit 1; }
# Calling --once again on same bad tip must NOT notify again.
GPUI_DEV_DIR="$D1/dev" MAIN_TARGET="$D1/tg" MAIN_WT="$D1/wt" MAIN_FETCH=9999 MAIN_POLL=1 \
  MAIN_NOTIFY_CMD="$D1/notify.sh" "$D1/repo/scripts/main-build.sh" --once > /dev/null 2>&1
[ "$(wc -l < "$D1/notified.log")" = 2 ] || { echo "FAIL case2: duplicate notify on same bad tip"; cat "$D1/notified.log"; exit 1; }

# 3. Transient kill (137) in daemon mode retries and promotes cleanly without notifying.
D3="$T/case3"; setup_repo "$D3"
echo "retry-then-ok" > "$D3/dev/.fake-mode"
cat > "$D3/notify.sh" <<EOF
#!/bin/sh
echo "SHOULD_NOT_NOTIFY" >> "$D3/notified.log"
EOF
chmod +x "$D3/notify.sh"
GPUI_DEV_DIR="$D3/dev" MAIN_TARGET="$D3/tg" MAIN_WT="$D3/wt" MAIN_FETCH=9999 MAIN_POLL=1 \
  MAIN_TRANSIENT_RETRIES=2 MAIN_RETRY_WAIT=1 MAIN_NOTIFY_CMD="$D3/notify.sh" \
  "$D3/repo/scripts/main-build.sh" > "$D3/out.log" 2>&1 &
MPID=$!
ok=0
for _ in $(seq 1 40); do
  if [ -s "$D3/dev/.main-built" ]; then ok=1; break; fi
  sleep 0.25
done
kill -TERM "$MPID" 2>/dev/null || true
wait "$MPID" 2>/dev/null || true
[ "$ok" = 1 ] || { echo "FAIL case3: transient retry did not publish"; cat "$D3/out.log"; exit 1; }
[ ! -e "$D3/notified.log" ] || { echo "FAIL case3: notified despite transient retry succeeding"; cat "$D3/notified.log"; exit 1; }
[ "$(cat "$D3/dev/.fake-count")" = 2 ] || { echo "FAIL case3: expected 2 attempts, got $(cat "$D3/dev/.fake-count")"; exit 1; }

# 4. scripts/main-build-notify.mjs against a mock WebSocket hub (uberbot + thread.create fallback).
bun -e '
import {writeFileSync} from "node:fs";

const tokFile = process.argv[1] + "/token";
const logFile = process.argv[1] + "/fail.log";
writeFileSync(tokFile, "test-token\n");
writeFileSync(logFile, "line1\ntest foo ... FAILED\n");

async function runCase(bots, expectMethod) {
  const seen = [];
  const server = Bun.serve({
    port: 0,
    fetch(req, srv) {
      if (srv.upgrade(req)) return;
      return new Response("ok");
    },
    websocket: {
      message(ws, msg) {
        const req = JSON.parse(String(msg));
        seen.push(req);
        if (req.m === "bots.list") {
          ws.send(JSON.stringify({t: "reply", id: req.id, ok: true, result: {bots}}));
        } else if (req.m === "projects.list") {
          ws.send(JSON.stringify({t: "reply", id: req.id, ok: true, result: {projects: [{id: "p1", title: "Backplane", root: "/home/user/Backplane"}]}}));
        } else if (req.m === "bot.say") {
          ws.send(JSON.stringify({t: "reply", id: req.id, ok: true, result: {}}));
        } else if (req.m === "thread.create") {
          ws.send(JSON.stringify({t: "reply", id: req.id, ok: true, result: {thread: {id: "t-fix-1"}}}));
        }
      },
    },
  });
  try {
    const proc = Bun.spawn([
      "bun",
      process.argv[2],
      "abcdef1234567890",
      "1",
      "hub tests: test foo ... FAILED",
      logFile,
      "fix something",
    ], {
      env: {
        ...process.env,
        MAIN_NOTIFY_URL: `ws://127.0.0.1:${server.port}`,
        MAIN_NOTIFY_TOKEN: tokFile,
      },
      stdout: "pipe",
      stderr: "pipe",
    });
    const status = await proc.exited;
    const stdout = await new Response(proc.stdout).text();
    const stderr = await new Response(proc.stderr).text();
    if (status !== 0) {
      console.error("notify exited", status, stdout, stderr);
      process.exit(1);
    }
    const call = seen.find((r) => r.m === expectMethod);
    if (!call) {
      console.error("expected", expectMethod, "got", seen);
      process.exit(1);
    }
    if (expectMethod === "bot.say") {
      if (call.p.bot !== "b-local" || call.p.clientId !== "main-build-fail-abcdef1234") {
        console.error("unexpected bot.say params", call.p);
        process.exit(1);
      }
    } else if (expectMethod === "thread.create") {
      if (call.p.project !== "p1" || !String(call.p.title).includes("abcdef1234")) {
        console.error("unexpected thread.create params", call.p);
        process.exit(1);
      }
    }
  } finally {
    server.stop(true);
  }
}

await runCase([
  {id: "p999~b-remote", name: "Bub", uber: true},
  {id: "b-local", name: "Bub", uber: true},
  {id: "b-other", name: "Helper", uber: false},
], "bot.say");

await runCase([
  {id: "b-other", name: "Helper", uber: false},
], "thread.create");

console.log("notify.mjs mock WS tests passed");
' "$T" "$ROOT/scripts/main-build-notify.mjs"

echo "PASS: main-build and main-build-notify tests"
