#!/bin/bash
# Called by scripts/ci-boat/pool.py (docs/ci.md, "More machines when jobs wait").
#   setup.sh base [--fresh]   the snapshot every CI Boat starts from, made on a Boat of its own and saved under its name only when every build in it
#                             passed: the old one stays until then. From the last base (minutes); --fresh, or when there is none: from nothing (~25 minutes)
#   setup.sh install          a copy of the scripts in ~/.local/share/bp-ci (never a worktree, which comes and goes), and the systemd user units:
#                             the pool, and the timer that makes the base again every morning
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); scripts=$(cd "$here/.." && pwd)
# shellcheck disable=SC1091
[ ! -f "$HOME/.config/bp-ci/pool.env" ] || . "$HOME/.config/bp-ci/pool.env"
base=${BP_CI_BOAT_BASE:-bp-ci-base}
b() { "$(command -v boat || echo "$HOME/.ascii/bin/boat")" --no-update "$@"; }
say() { echo "ci-boat: $*" >&2; }
field() { python3 -I -c 'import json,sys
last = {}
for line in sys.stdin:
    try: d = json.loads(line)
    except ValueError: continue
    if sys.argv[1] in d: last = d
print(last.get(sys.argv[1], ""))' "$1"; }
case "${1:-}" in
base)
  from=(); if [ "${2:-}" != --fresh ] && b snapshots --json | python3 -I -c 'import json,sys; sys.exit(0 if any(s["name"] == sys.argv[1] for s in json.load(sys.stdin)["named"]) else 1)' "$base"; then from=(--from "$base"); fi
  box=$(b new "${from[@]}" --no-env --inbound boat-only ${BP_CI_BOAT_TYPE:+--type "$BP_CI_BOAT_TYPE"} --ttl 7200 --name bp-ci-base-build --label bp-ci=base --json | field id)
  [ -n "$box" ] || { say "no Boat for the base"; exit 1; }
  trap 'b delete "$box" --yes --json > /dev/null 2>&1 || say "could not delete $box: its TTL ends it"' EXIT
  # by a command: `boat files` is closed on a Boat that takes no connections
  b exec "$box" --timeout 60 --json "echo $(tar -czf - -C "$scripts" ci-boat ci-linux runners/job-completed.sh runner-guard.sh | base64 -w0) | base64 -d > /tmp/s.tgz && tar -tzf /tmp/s.tgz > /dev/null" > /dev/null
  pid=$(b exec "$box" --detach --json 'sudo -n bash -c "rm -rf /root/s; mkdir -p /root/s; tar -xzf /tmp/s.tgz -C /root/s; bash /root/s/ci-boat/base.sh image && bash /root/s/ci-boat/base.sh warm" > /tmp/base.log 2>&1; echo "ended $?" >> /tmp/base.log' | field pid)
  say "building on $box (process $pid)"
  end=$((SECONDS + 6600)); last=
  while [ "$SECONDS" -lt "$end" ]; do
    sleep 15; last=$(b exec "$box" --json 'tail -n 1 /tmp/base.log' 2>/dev/null | field stdout) || last=
    case "$last" in "ended "*) break;; esac
  done
  b exec "$box" --json 'grep -E "^warm: [0-9]" /tmp/base.log; tail -n 25 /tmp/base.log' | field stdout >&2
  [ "$last" = "ended 0" ] || { say "the base did not build: ${last:-no answer}; the last one stays"; exit 1; }
  b snapshot "$box" "$base" --json > /dev/null
  say "saved $base"
  ;;
install)
  to=$HOME/.local/share/bp-ci; mkdir -p "$to" "$HOME/.config/systemd/user" "$HOME/.local/state/bp-ci"
  rm -rf "$to/scripts.new"; mkdir -p "$to/scripts.new/runners"
  cp -r "$scripts/ci-boat" "$scripts/ci-azure" "$scripts/ci-linux" "$to/scripts.new/"; cp "$scripts/runners/job-completed.sh" "$to/scripts.new/runners/"; cp "$scripts/runner-guard.sh" "$to/scripts.new/"
  rm -rf "$to/scripts.old"; [ ! -e "$to/scripts" ] || mv "$to/scripts" "$to/scripts.old"; mv "$to/scripts.new" "$to/scripts"
  cat > "$HOME/.config/systemd/user/bp-ci-pool.service" <<EOF
[Unit]
Description=Backplane CI: Boats for waiting Linux jobs
After=network-online.target
StartLimitIntervalSec=0
[Service]
Environment=PATH=$HOME/.ascii/bin:$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin
ExecStart=/usr/bin/python3 -I $to/scripts/ci-boat/pool.py serve
Restart=always
RestartSec=20
MemoryMax=400M
Nice=5
[Install]
WantedBy=default.target
EOF
  cat > "$HOME/.config/systemd/user/bp-ci-base.service" <<EOF
[Unit]
Description=Backplane CI: the snapshot every CI Boat starts from, made again from main
[Service]
Type=oneshot
Environment=PATH=$HOME/.ascii/bin:$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin
ExecStart=/bin/bash $to/scripts/ci-boat/setup.sh base
EOF
  cat > "$HOME/.config/systemd/user/bp-ci-base.timer" <<EOF
[Unit]
Description=Backplane CI: the Boat base, every morning
[Timer]
OnCalendar=*-*-* 05:30
Persistent=true
[Install]
WantedBy=timers.target
EOF
  systemctl --user daemon-reload; systemctl --user enable bp-ci-pool.service; systemctl --user enable --now bp-ci-base.timer; systemctl --user restart bp-ci-pool.service
  systemctl --user --no-pager --lines=3 status bp-ci-pool.service
  ;;
*) sed -n '2,6p' "$0"; exit 2;;
esac
