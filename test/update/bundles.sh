#!/bin/bash
# Real hub startup and restart using temporary managed runtimes, no live feeds.
# Run with test/update/bundles.sh native/host/target/debug/backplane-hub
set -eu
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/scripts/lib-bptmp.sh"
. "$root/test/e2e/lib/own-group.sh"
bin=$(realpath "${1:?give the built hub executable}")
[ "$(uname -sm)" = "Linux x86_64" ] || { echo "Linux x64 only"; exit 2; }
t=$(mktemp -d)
trap 'own_stop || true; rm -rf "$t"' EXIT
home=$t/home
mkdir -p "$t/user" "$t/agents" "$home"
port=${BUNDLE_TEST_PORT:-39617}
python3 -I "$root/test/guard/make-home.py" "$home" --small >/dev/null
cat >"$t/installer" <<'SCRIPT'
#!/bin/sh
set -eu
dir=$1/$3
mkdir -p "$dir/bin" "$dir/share/backplane"
printf '#!/bin/sh\necho %s\n' "$3" >"$dir/bin/kicad-cli"
chmod +x "$dir/bin/kicad-cli"
printf '{"version":"%s","platform":"%s","apiVersion":2}' "$3" "$2" >"$dir/manifest.json"
echo x >"$dir/share/backplane/api.desc"
echo "$3" >>"$CALLS"
SCRIPT
chmod +x "$t/installer"
old=10.99.0-bp.1
CALLS=/dev/null "$t/installer" "$home/kicad" linux-x86_64 "$old"
start() {
    own env -i PATH=/usr/bin:/bin HOME="$t/user" TMPDIR="$t" BACKPLANE_AGENTS="$t/agents" \
        BACKPLANE_KICAD_NO_SYSTEM=1 BACKPLANE_KICAD_PINS=off BACKPLANE_KICAD_INSTALLER="$t/installer" \
        CALLS="$t/calls" "$@" "$bin" --home "$home" --port "$port" --no-tailscale --foreground >"$t/log" 2>&1 </dev/null
}
await_log() {
    for _ in {1..200}; do
        if grep -Fq "$1" "$t/log"; then return 0; fi
        sleep .1
    done
    tail -30 "$t/log" >&2
    exit 1
}
start BACKPLANE_NO_AUTO_UPGRADE=1
await_log "at $home/kicad/$old/bin/kicad-cli"
own_stop || true
test ! -e "$t/calls"
start
await_log "kicad: installed Backplane KiCad"
own_stop || true
new=$(cat "$t/calls")
test "$new" != "$old"
test -x "$home/kicad/$old/bin/kicad-cli"
test -x "$home/kicad/$new/bin/kicad-cli"
start
await_log "at $home/kicad/$new/bin/kicad-cli"
own_stop || true
test "$(cat "$t/calls")" = "$new"
echo "PASS: restart updated $old to $new once and kept the prior CLI"
