#!/bin/bash
# The fold before the relaunch in scripts/fresh-watch.sh, with stand-ins for the builds, the hub and fresh.sh. Everything is in a temp folder and on a free port; no real home is read.
#   test/fresh-watch-prefold.sh
set -u
R=$(cd "$(dirname "$0")/.." && pwd); . "$R/scripts/lib-bptmp.sh"; T=$(mktemp -d "${BP_TMP:-${TMPDIR:-/tmp}}/fwp-XXXXXX"); fails=0; W=; WEB=
bye() { [ -z "$W" ] || kill "$W" 2>/dev/null; [ -z "$WEB" ] || kill "$WEB" 2>/dev/null; rm -rf "$T"; }
trap bye EXIT
mkdir -p "$T/scripts" "$T/fresh/home" "$T/dev/builds" "$T/home" "$T/bin"; cp "$R/scripts/fresh-watch.sh" "$T/scripts/"; echo x > "$T/fresh/home/token"
E=$T/events; : > "$E"
printf '#!/bin/sh\nexit 0\n' > "$T/bin/notify-send"; printf '#!/bin/sh\nexit 1\n' > "$T/bin/systemd-run"; chmod +x "$T/bin/"*
# fresh.sh: stop and start of a hub that is only a process
cat > "$T/scripts/fresh.sh" <<S
#!/bin/bash
printf '%s %s %s\n' "\$(date +%s%3N)" "\$1" "\$(basename "\$BIN")" >> "$E"
case \$1 in stop) kill "\$(cat "$T/fresh/hub.pid")";; start) setsid sleep 600 > /dev/null 2>&1 < /dev/null & echo \$! > "$T/fresh/hub.pid";; esac
S
chmod +x "$T/scripts/"*
python3 -I -c '
import http.server,sys
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(s): s.send_response(200); s.end_headers(); s.wfile.write(open(sys.argv[1]).read().encode())
    def log_message(s,*a): pass
h=http.server.HTTPServer(("127.0.0.1",0),H); print(h.server_port,flush=True); h.serve_forever()' "$T/turns" > "$T/port" & WEB=$!
for _ in $(seq 50); do [ -s "$T/port" ] && break; sleep 0.1; done
build() { # build NAME SECONDS: one whose fold takes that long (old: a build from before the flag)
  mkdir -p "$T/dev/builds/$1"
  if [ "$2" = old ]; then printf '#!/bin/bash\n# %s\necho usage >&2; exit 2\n' "$1"
  else printf '#!/bin/bash\n# %s\necho "$(date +%%s%%3N) fold %s $*" >> %s\nn=0; while [ $n -lt %s ]; do sleep 0.1; n=$((n+1)); done\necho "$(date +%%s%%3N) folded %s" >> %s\n' "$1" "$1" "$E" "$(($2 * 10))" "$1" "$E"; fi > "$T/dev/builds/$1/backplane-hub"
  chmod +x "$T/dev/builds/$1/backplane-hub"
}
publish() { echo "$1" > "$T/dev/CURRENT.w"; mv "$T/dev/CURRENT.w" "$T/dev/CURRENT"; }
start() { # start CAP: a hub on build b0, and the watcher
  : > "$E"; echo '{"running":0,"waited":0}' > "$T/turns"; rm -f "$T/dev/RESTART" "$T/dev/STATUS"; echo b0 > "$T/dev/.fresh-shown"; publish b0
  setsid sleep 600 > /dev/null 2>&1 < /dev/null & echo $! > "$T/fresh/hub.pid"
  env -i PATH="$T/bin:$PATH" HOME="$T/home" FRESH_DIR="$T/fresh" FRESH_PORT="$(cat "$T/port")" GPUI_DEV_DIR="$T/dev" BACKPLANE_DEV_STATUS="$T/dev/STATUS" FRESH_NO_WATCHDOG=1 GPUI_RELOAD_POLL=0.3 GPUI_RELOAD_BOOT=5 GPUI_RELOAD_CAP="$1" ${2:-} \
    bash "$T/scripts/fresh-watch.sh" > "$T/watch.log" 2>&1 < /dev/null & W=$!; sleep 0.6
}
end() { kill "$W" 2>/dev/null; wait "$W" 2>/dev/null; W=; kill "$(cat "$T/fresh/hub.pid")" 2>/dev/null; }
seen() { local i=0; while [ $i -lt "$(($2 * 10))" ]; do grep -q "$1" "$E" && return 0; sleep 0.1; i=$((i+1)); done; return 1; }
at() { grep -m1 "$1" "$E" | cut -d' ' -f1; }
ok() { if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FAIL  $1"; fails=$((fails+1)); sed 's/^/      /' "$E" "$T/watch.log"; fi; }
build b0 0; build b1 3; build b2 1; build slow 60; build old old

start 60; publish b1; seen 'start b1' 12; end
[ "$(sed 's/^[0-9]* //' "$E" | paste -sd,)" = "fold b1 --prefold --home $T/fresh/home,folded b1,stop b1,start b1" ]; ok "the new build folds beside the old hub, once, and the old one stops only when it is done" $?

start 60; publish slow; seen 'fold slow' 5; sleep 1; grep -q '"phase":"waiting".*"action":"restart"' "$T/dev/STATUS"; ok "the bar offers Restart now meanwhile" $?
t=$(date +%s%3N); : > "$T/dev/RESTART"; seen 'start slow' 8; a=$(at 'stop slow'); [ $((${a:-999999999999999} - t)) -lt 1500 ]; ok "Restart now does not wait for the fold" $?
sleep 0.5; ! pgrep -f "$T/dev/builds/slow/backplane-hub" > /dev/null; ok "and ends it" $?; end

start 4; publish slow; seen 'start slow' 10; ok "the cap holds with a fold that takes for ever" $?; end

start 60; publish old; seen 'start old' 5; ok "a build without the flag is switched to as before" $?; end

start 60; publish slow; seen 'fold slow' 5; publish b2; seen 'start b2' 8; r=$?; ! pgrep -f "$T/dev/builds/slow/backplane-hub" > /dev/null && [ $r = 0 ] && ! grep -q 'stop slow' "$E"; ok "a newer build ends the fold of the one before and takes its place" $?; end

start 60; publish slow; seen 'fold slow' 5; kill "$(cat "$T/fresh/hub.pid")"; seen 'start slow' 5; ok "a hub that died meanwhile is replaced at once" $?; end

start 60 FRESH_NO_PREFOLD=1; publish b1; seen 'start b1' 4; r=$?; ! grep -q fold "$E" && [ $r = 0 ]; ok "FRESH_NO_PREFOLD=1: no fold" $?; end

start 60; echo '{"running":1,"waited":1}' > "$T/turns"; publish b2; seen 'folded b2' 5; sleep 1.5; ! grep -q 'stop b2' "$E"; ok "a turn the person waits on still holds the relaunch when the fold is done" $?
echo '{"running":0,"waited":0}' > "$T/turns"; seen 'start b2' 5; ok "and lets go when it ends" $?; end
[ $fails = 0 ] && echo "all passed"; exit $fails
