#!/bin/bash
# Fresh mode: the Rust hub and the GPUI window on a NEW home of their own. No copy of any store, no link to the live one, no stand-ins, no side-by-side limits:
# real agent turns, approvals and Improvements work as in a normal install. It stays apart from the running Backplane by its own home, port and token
# (the hub refuses to start on a home that looks like a copy of a real store, and the window refuses port 3787 and the live home).
#   scripts/fresh.sh [start]     start (or reopen the window on) the fresh hub, on your screen ($DISPLAY)
#   scripts/fresh.sh stop        stop the window and the hub (the home stays: your projects and threads)
#   scripts/fresh.sh status
#   scripts/fresh.sh restart|safe|rollback [--now]    through the guard (`backplane hub ...`, docs/HUB-RESILIENCE.md): normally, with agents paused, or back to the last good build
#   scripts/fresh.sh pair        a pairing link for your phone (with FRESH_TAILNET_PORT: the https tailnet address first, the tailnet IP second); single use, short lived
#   scripts/fresh.sh reset       stop and delete the fresh home (asks first)
#   scripts/fresh.sh log         where the logs are
# Env: FRESH_DIR (~/.backplane-gpui-fresh), FRESH_PORT (3797), FRESH_AGENT ("claude:claude-sonnet-5-5": provider:model for new threads;
# empty for the hub's own default), FRESH_TAILNET_PORT (a free port, e.g. 8451: also serve the hub to your phone over HTTPS on your tailnet, `--tailnet-only`; needs a hub
# build that has the flag; `stop` removes that one `tailscale serve --https=<port>` entry, never `serve reset`), BIN (a folder with backplane-hub, backplane-gpui, assets/; default: the dev build `dev-cut.sh` published last).
set -eu
D=${FRESH_DIR:-$HOME/.backplane-gpui-fresh}; PORT=${FRESH_PORT:-3797}; H=$D/home; AGENT=${FRESH_AGENT-claude:claude-sonnet-5-5}
DEV=${GPUI_DEV_DIR:-$HOME/.backplane-gpui-dev}
if [ -z "${BIN:-}" ]; then [ -f "$DEV/CURRENT" ] && BIN=$DEV/builds/$(head -1 "$DEV/CURRENT") || { echo "no build: set BIN=<folder with backplane-hub and backplane-gpui>" >&2; exit 1; }; fi
die() { echo "fresh: $*" >&2; exit 1; }
alive() { [ -n "${1:-}" ] && kill -0 "$1" 2>/dev/null; }
pid() { cat "$D/$1.pid" 2>/dev/null || true; }
serve_is_ours() {
  tailscale serve status 2>/dev/null | awk -v p=":$1 " -v t="http://127.0.0.1:$PORT" 'index($0,"ts.net"p){on=1;next} /^https:/{on=0} on&&($NF==t||$NF==t"/"){f=1} END{exit f?0:1}'
}
warn_serve_cleanup() {
  local stale=${1:-} json info
  json=$(tailscale serve status --json 2>/dev/null || true)
  info=$(printf '%s' "$json" | python3 -I -c '
import json, sys
stale = sys.argv[1]
try:
    d = json.loads(sys.stdin.read() or "{}")
except Exception:
    d = {}
bad = []
def scan(obj, svc=None):
    if not isinstance(obj, dict):
        return
    web = obj.get("Web")
    if isinstance(web, dict):
        for hp, entry in web.items():
            port = hp.rsplit(":", 1)[-1] if ":" in hp else ""
            handlers = (entry or {}).get("Handlers") if isinstance(entry, dict) else None
            if not isinstance(handlers, dict):
                continue
            for h in handlers.values():
                if not isinstance(h, dict):
                    continue
                p = h.get("Path")
                pr = h.get("Proxy")
                if isinstance(p, str) and p:
                    bad.append((svc, port, p))
                elif isinstance(pr, str) and pr.lower().startswith("unix:"):
                    bad.append((svc, port, pr))
    for k in ("Services", "Foreground"):
        sub = obj.get(k)
        if isinstance(sub, dict):
            for name, child in sub.items():
                scan(child, name if k == "Services" else svc)
scan(d)
seen, parts, cmds = set(), [], []
for svc, port, target in sorted(set(bad)):
    if not port:
        continue
    parts.append(f"{svc}:{port} -> {target}" if svc else f":{port} -> {target}")
    cmd = f"sudo tailscale serve --service={svc} --https={port} off" if svc else f"sudo tailscale serve --https={port} off"
    if cmd not in seen:
        seen.add(cmd); cmds.append(cmd)
if stale:
    cmd = f"sudo tailscale serve --https={stale} off"
    if cmd not in seen:
        seen.add(cmd); cmds.append(cmd)
if parts:
    print("offending path/unix handler(s): " + ", ".join(parts))
if cmds:
    print("cleanup: " + " && ".join(cmds))
' "$stale" 2>/dev/null || true)
  if [ -n "$info" ]; then
    printf '%s\n' "$info" | while IFS= read -r line; do echo "fresh: $line" >&2; done
  elif [ -n "$stale" ]; then
    echo "fresh: cleanup: sudo tailscale serve --https=$stale off" >&2
  fi
}
case "$PORT" in 3787|3788) die "port $PORT is Backplane's";; esac
case "$(realpath -m "$D")" in "$HOME/.backplane-bend"*|"$HOME/.backplane-gpui"|"$HOME/.backplane-gpui/"*|"$HOME/.backplane-gpui-copy"*|"$HOME/.backplane-gpui-side"*|"$HOME/.local/share/backplane"*) die "$D is another install's folder";; esac
cmd=${1:-start}
# one stop or start at a time: the watcher and the outside watchdog (hub-watchdog.sh) both come through here. -o: the hub and window it starts must not inherit the lock, or every later stop and start waits 60 s and fails
if [ -z "${FRESH_LOCKED:-}" ] && command -v flock >/dev/null; then case "$cmd" in start|stop) mkdir -p "$D"; export FRESH_LOCKED=1; exec flock -o -w 60 "$D/.lifecycle.lock" "$0" "$@";; esac; fi
case "$cmd" in
  status) for w in hub client; do p=$(pid $w); if alive "$p"; then echo "$w: running, pid $p"; else echo "$w: not running"; fi; done
          [ -f "$H/token" ] && { printf 'Authorization: Bearer %s\n' "$(cat "$H/token")" | curl -s -m2 -H @- "http://127.0.0.1:$PORT/hello" | head -c 200; echo; }
          [ -f "$D/tailnet.port" ] && { grep -a "on your tailnet:" "$D/hub.log" | tail -1 || echo "tailnet: not up (see $D/hub.log)"; }
          [ ! -x "$BIN/backplane" ] || "$BIN/backplane" hub status --home "$H"; exit 0;;
  restart|safe|rollback) [ -x "$BIN/backplane" ] || die "this build has no guard: use stop, then start"; exec "$BIN/backplane" hub "$cmd" --home "$H" "${@:2}";;
  pair) alive "$(pid hub)" || die "the hub is not running"
        inv=$(printf 'Authorization: Bearer %s\n' "$(cat "$H/token")" | curl -sf -m5 -X POST -H @- "http://127.0.0.1:$PORT/auth/invitations") || die "the hub gave no invitation"
        link=$(printf %s "$inv" | python3 -c "import json,sys;d=json.load(sys.stdin);print('routes:',', '.join(d['routes']),file=sys.stderr);print('code:',d['code'],file=sys.stderr);print(d['link'])") || die "the hub gave no invitation"
        echo "link: $link"
        if command -v qrencode >/dev/null; then
          echo; qrencode -t ansiutf8 -m 1 "$link"
          ( umask 077; qrencode -t PNG -s 8 -m 2 -o "$D/pair-qr.png" "$link" ) && echo "QR as a picture: $D/pair-qr.png (it holds a live invitation: it is removed by stop)"
        else echo "(no qrencode here: install it for a QR; the link above works as it is)"; fi
        exit 0;;
  log) echo "$D/hub.log  $D/client.log"; exit 0;;
  # FRESH_RESTART=1: this stop is half of a restart. Any other stop is the person's, and the outside watchdog leaves a stopped hub stopped.
  stop) [ -n "${FRESH_RESTART:-}" ] || : > "$D/.stopped"
        for w in client hub; do p=$(pid $w); if alive "$p"; then kill "$p"; i=0; while alive "$p" && [ $i -lt 150 ]; do sleep 0.1; i=$((i+1)); done; fi; rm -f "${D:?}/${w:?}.pid"; done; rm -f "${D:?}/pair-qr.png"
        [ -f "$D/tailnet.port" ] && { tp=$(cat "$D/tailnet.port")
          # only our own entry: it must still proxy to this hub's port; if another process took the port over, it is theirs and stays
          if serve_is_ours "$tp"; then
            if off_err=$(tailscale serve --https="$tp" off 2>&1); then
              echo "removed the tailscale serve entry on $tp"
            else
              echo "fresh: warning: could not remove tailscale serve entry on $tp: $off_err" >&2
              warn_serve_cleanup "$tp"
            fi
          else
            echo "left the tailscale serve entry on $tp alone (it does not proxy to this hub)"
          fi
          rm -f "$D/tailnet.port"; }
        echo stopped; exit 0;;
  reset) printf 'Delete %s (all fresh projects and threads)? [y/N] ' "$D"; read -r a; [ "$a" = y ] || exit 1
         for w in client hub; do p=$(pid $w); alive "$p" && kill "$p"; done; sleep 1; rm -rf "$D"; echo deleted; exit 0;;
  start) ;;
  *) sed -n 2,14p "$0"; exit 2;;
esac
[ -x "$BIN/backplane-hub" ] && [ -x "$BIN/backplane-gpui" ] || die "no hub and window in $BIN"
[ -n "${DISPLAY:-}" ] || die "no \$DISPLAY"
mkdir -p "$H"; chmod 700 "$D" "$H"
SD_NOEXP=(); [ "$(systemd-run --version 2>/dev/null | awk 'NR==1{print $2}' | tr -dc '0-9')" -ge 254 ] 2>/dev/null && SD_NOEXP=(--expand-environment=no)
if [ -s "$H/events.jsonl" ] && [ ! -f "$D/.fresh" ]; then die "$H holds a log that fresh mode did not make: pick another FRESH_DIR"; fi
rm -f "${D:?}/.stopped"; touch "$D/.fresh"; [ -e "$H/hub.owner" ] || echo "fresh.sh" > "$H/hub.owner"   # this home is ours (the hub refuses an unmarked log over a megabyte as someone else's data)
if ! alive "$(pid hub)"; then
  ! curl -s -m1 -o /dev/null "http://127.0.0.1:$PORT/hello" || die "port $PORT already answers (another hub): set FRESH_PORT"
  if [ ! -s "$H/events.jsonl" ] && [ -n "$AGENT" ]; then   # a new home: new threads start on this provider and model
    t=$(date +%s); printf '{"$":"SettingSet","key":"agent.provider","value":"%s","at":%s}\n{"$":"SettingSet","key":"agent.model","value":"%s","at":%s}\n' "${AGENT%%:*}" "$t" "${AGENT#*:}" "$t" > "$H/events.jsonl"
  fi
  # the hub: your own HOME (the agents' sign-ins are yours), no copy switches, in its own scope. ManagedOOMPreference=avoid: under memory pressure systemd-oomd kills anything else
  # first (the builds and tests agents start run in scopes of their own, scripts/lib-buildslot.sh); it took the whole hub scope on Nov 12 01:25 and 02:16.
  # OOMPolicy=continue: the kernel killing one process in this scope (a 45 GB test client, Nov 13 04:42) no longer makes systemd stop the hub with it;
  # agents and their jobs run in scopes of their own (native/host/src/memscope.rs)
  TN=; if [ -n "${FRESH_TAILNET_PORT:-}" ]; then
    case "$FRESH_TAILNET_PORT" in 443|3787|3788|"$PORT") die "FRESH_TAILNET_PORT $FRESH_TAILNET_PORT is not free to use";; esac
    if tailscale serve status 2>/dev/null | grep -q "ts.net:$FRESH_TAILNET_PORT "; then
      if serve_is_ours "$FRESH_TAILNET_PORT"; then
        echo "fresh: warning: stale tailscale serve entry on :$FRESH_TAILNET_PORT still points to http://127.0.0.1:$PORT (Tailscale 1.106+ blocks non-root serve edits when any path/unix handler exists); degrading to local HTTP." >&2
        warn_serve_cleanup "$FRESH_TAILNET_PORT"
      else
        die "tailscale serve port $FRESH_TAILNET_PORT is already used on this machine (tailscale serve status): pick another FRESH_TAILNET_PORT"
      fi
    else
      TN="--tailnet-only"; echo "$FRESH_TAILNET_PORT" > "$D/tailnet.port"
    fi
  fi
  LOG_OFF=$(stat -c %s "$D/hub.log" 2>/dev/null || echo 0)
  # under the guard when the build has one (it keeps the hub up: docs/HUB-RESILIENCE.md). hub.pid is then the guard's, and stopping it stops the hub. The log is kept across starts: a crash's last words are what matters.
  # agents' temporary files go to disk, not to a RAM /tmp that counts against the memory every agent shares; the janitor (worktree-gc.sh) sweeps this folder
  ATMP=(); [ "$(stat -f -c %T /tmp 2>/dev/null)" = tmpfs ] && ATMP=(BACKPLANE_AGENT_TMPDIR="${BACKPLANE_AGENT_TMPDIR:-${BP_TMP:-$HOME/.cache/bp-tmp}}")
  if [ -x "$BIN/backplane" ]; then
    case "$(realpath -m "$BIN")" in "$(realpath -m "$DEV/builds")"/*) WHICH=(--builds "$DEV" --build "$(basename "$BIN")");; *) WHICH=(--bin "$BIN");; esac
    ( exec setsid env -u BACKPLANE_AGENT_OWNER BACKPLANE_NO_UPDATE=1 ${ATMP[@]+"${ATMP[@]}"} ${FRESH_TAILNET_PORT:+BACKPLANE_HTTPS_PORT=$FRESH_TAILNET_PORT} ${BACKPLANE_COMMIT:+BACKPLANE_COMMIT=$BACKPLANE_COMMIT} \
        systemd-run --user --scope ${SD_NOEXP[@]+"${SD_NOEXP[@]}"} -q -p ManagedOOMPreference=avoid -p OOMPolicy=continue -- "$BIN/backplane" hub run --home "$H" --port "$PORT" --host 127.0.0.1 "${WHICH[@]}" --log "$D/hub.log" --pidfile "$D/hub.pid" --default -- ${TN:---no-tailscale} --foreground \
        >> "$D/hub.log" 2>&1 < /dev/null ) &
  else
    ( exec setsid env BACKPLANE_NO_UPDATE=1 ${ATMP[@]+"${ATMP[@]}"} ${FRESH_TAILNET_PORT:+BACKPLANE_HTTPS_PORT=$FRESH_TAILNET_PORT} ${BACKPLANE_COMMIT:+BACKPLANE_COMMIT=$BACKPLANE_COMMIT} \
        systemd-run --user --scope ${SD_NOEXP[@]+"${SD_NOEXP[@]}"} -q -p ManagedOOMPreference=avoid -p OOMPolicy=continue -- "$BIN/backplane-hub" --home "$H" --port "$PORT" --host 127.0.0.1 ${TN:---no-tailscale} --foreground \
        >> "$D/hub.log" 2>&1 < /dev/null ) &
  fi
  echo $! > "$D/hub.pid"
  for i in $(seq 1 100); do curl -sf -m1 "http://127.0.0.1:$PORT/hello" > /dev/null 2>&1 && break; alive "$(pid hub)" || { tail -5 "$D/hub.log"; die "the hub exited"; }; sleep 0.1; done
  echo "hub on 127.0.0.1:$PORT, home $H"
  if [ -n "$TN" ]; then   # the tailnet listener and `tailscale serve` come up just after the hub starts answering: say when they have, or that they have not
    new_log() { tail -c +"$((LOG_OFF + 1))" "$D/hub.log" 2>/dev/null; }
    for i in $(seq 1 100); do new_log | grep -aq "on your tailnet:" && break; alive "$(pid hub)" || break; sleep 0.2; done
    tailnet_line=$(new_log | grep -a "on your tailnet:" | tail -1 || true)
    if [ -n "$tailnet_line" ]; then
      printf '%s\n' "$tailnet_line"
      echo "pair your phone: $0 pair"
    else
      echo "fresh: the tailnet address did not come up in 20 s: tailscale up? see $D/hub.log" >&2
      new_log | grep -a -E "must be root to serve a path or Unix socket|sudo tailscale serve" | tail -3 >&2 || true
    fi
  fi
fi
alive "$(pid client)" && { echo "window already open (pid $(pid client))"; exit 0; }
# the window: in a scope of its own, oomd's last pick too (it used to land in whatever cgroup started it: the watchdog's, a watcher's)
SCOPE=(); command -v systemd-run > /dev/null && [ -S "${XDG_RUNTIME_DIR:-/nonexistent}/bus" ] && SCOPE=(systemd-run --user --scope ${SD_NOEXP[@]+"${SD_NOEXP[@]}"} -q --collect -p ManagedOOMPreference=avoid -p OOMPolicy=continue --)
( exec setsid env DISPLAY="$DISPLAY" ${BACKPLANE_GPUI_ASSETS:+BACKPLANE_GPUI_ASSETS="$BACKPLANE_GPUI_ASSETS"} BACKPLANE_GPUI_ASSETS="${BACKPLANE_GPUI_ASSETS:-$BIN/assets}" \
    ${SCOPE[@]+"${SCOPE[@]}"} "$BIN/backplane-gpui" --url "http://127.0.0.1:$PORT" --token-file "$H/token" > "$D/client.log" 2>&1 < /dev/null ) &
echo $! > "$D/client.pid"; echo "window open on $DISPLAY (pid $(pid client)); stop with: $0 stop"
