#!/bin/bash
# Run under the Backplane mac-heavy lock. Build and run the production data/1 app with a disposable two-hub rig.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../../.." && pwd)
HUB=$(realpath "${1:?hub binary}")
MODE=${3:-all}
OUT=$(mkdir -p "${2:?output directory}" && cd "$2" && pwd)
M=${MAC_SSH:-$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")/build/gpui/mac-ssh}
export PRESENCE_PORT_A=${PRESENCE_PORT_A:-3995} PRESENCE_PORT_B=${PRESENCE_PORT_B:-3996}
MAC_DIR=${MAC_DIR:-bp-presence-ios-m3b}; SIM=${SIM:-bp-presence-m3b}
. "$ROOT/scripts/lib-bptmp.sh"
W=$(mktemp -d "$BP_TMP/bp-ios-m3b.XXXXXX")
TUN=; RIG=
mac() { "$M" hs-mac-mini "SIM=$SIM lockf -k /tmp/bp-mac-heavy.lockf sh \$HOME/$MAC_DIR/ios-mac.sh $*"; }
stop() {
    if [ -n "$RIG" ]; then
        exec 9>&-
        wait "$RIG" || true
        RIG=
    fi
}
cleanup() {
    stop
    [ -z "$TUN" ] || kill "$TUN" 2>/dev/null || true
    RSYNC_RSH=$M rsync -a --include 'ios-*.png' --include 'ios-*.txt' --include '*.log' --exclude '*' "hs-mac-mini:$MAC_DIR/out/" "$OUT/" || true
    mac down || true
    rm -rf "$W"
}
trap cleanup EXIT
trap "exit 143" INT TERM HUP
"$M" hs-mac-mini "mkdir -p $MAC_DIR/mobile"
RSYNC_RSH=$M rsync -a --delete --exclude build --exclude Backplane/SolidCraftWeb.bundle "$ROOT/mobile/ios/" "hs-mac-mini:$MAC_DIR/mobile/ios/"
RSYNC_RSH=$M rsync -a "$HERE/ios-mac.sh" "hs-mac-mini:$MAC_DIR/ios-mac.sh"
RSYNC_RSH=$M rsync -a --delete --exclude build --exclude xcuserdata "$HERE/ios-uitest/" "hs-mac-mini:$MAC_DIR/ios-uitest/"
mac build
mac up
"$M" -N -o ExitOnForwardFailure=yes -R "127.0.0.1:$PRESENCE_PORT_A:127.0.0.1:$PRESENCE_PORT_A" hs-mac-mini & TUN=$!
sleep 2
kill -0 "$TUN"

start() {
    local name=$1 rig=$2; shift 2
    dir=$W/$name; mkdir "$dir"; mkfifo "$dir/in"
    env -u DISPLAY -u WAYLAND_DISPLAY -u BACKPLANE_AGENT_OWNER python3 -I "$rig" "$HUB" "$dir" "$@" < "$dir/in" > "$dir/transcript" 2>"$OUT/$name.rig.log" & RIG=$!
    exec 9> "$dir/in"
    await_line hold
}
await_line() {
    local key=$1
    for _ in $(seq 250); do
        if grep -q "\"$key\"" "$dir/transcript"; then return; fi
        kill -0 "$RIG" 2>/dev/null || break
        sleep 1
    done
    echo "rig did not reach $key" >&2
    return 1
}
hold() { sed -n '/^{"hold":/p' "$dir/transcript" | head -1; }
field() { hold | jq -r ".$1"; }

failed=0
if [ "$MODE" = policy ]; then
    for lang in en ja; do
        if start "ios-policy-$lang" "$HERE/phone-policy-rig.py" policy; then
            printf 'before\n' >&9
            await_line command
            field token | mac policy "$lang" "$PRESENCE_PORT_A" "$(field thread)" || failed=1
            printf 'after\n' >&9
            await_line after
            jq -s 'map(select(.command != null))' "$dir/transcript" > "$OUT/ios-policy-$lang.hub.json"
            jq -e '
                .[0].reply.cards[0].status == "pending" and
                .[0].reply.tasks[0].state == "reserved" and
                .[1].reply.cards == [] and
                .[1].reply.grants[0].scope == "until_time" and
                .[1].reply.grants[0].status == "revoked"
            ' "$OUT/ios-policy-$lang.hub.json" >/dev/null || failed=1
        else
            failed=1
        fi
        stop
    done
    exit "$failed"
fi
if [ "$MODE" = all ] || [ "$MODE" = memory ]; then
    for lang in en ja; do
        if PRESENCE_MEMORY_LANG=$lang start "ios-memory-$lang" "$HERE/ios-m3b-rig.py" conflict; then
            hold | jq 'del(.token, .base, .home)' > "$OUT/ios-memory-$lang-before.hub.json"
            field token | mac memory "$lang" "$PRESENCE_PORT_A" || failed=1
            printf 'evidence\n' >&9
            await_line memory-after
            jq 'select(.step == "memory-after")' "$dir/transcript" > "$OUT/ios-memory-$lang-after.hub.json"
            choice=0; [ "$lang" = ja ] && choice=1
            jq -e --argjson choice "$choice" --slurpfile before "$OUT/ios-memory-$lang-before.hub.json" '
                ($before[0].data_hello_conflicts[0].versions[$choice]) as $version |
                .data_reply.conflicts == [] and .resolution.op.resolve == true and
                .resolution.op.ctx == $version.rn and .resolution.op.value == $version.value
            ' "$OUT/ios-memory-$lang-after.hub.json" >/dev/null || failed=1
        else
            failed=1
        fi
        stop
    done
fi
if [ "$MODE" = memory ]; then exit "$failed"; fi

if [ "$MODE" = all ] || [ "$MODE" = needs ]; then
    start ios-needs-ja "$HERE/states.py" hold prompt
    hold | python3 -I "$HERE/ios-hub-says.py" prompt > "$OUT/ios-needs-ja-before.hub.json"
    field token | mac prompt ja "$PRESENCE_PORT_A" allow || failed=1
    hold | python3 -I "$HERE/ios-hub-says.py" prompt > "$OUT/ios-needs-ja-after.hub.json"
    stop
fi
if [ "$MODE" = needs ]; then exit "$failed"; fi

for lang in en ja; do
    start "ios-delivery-$lang" "$HERE/ios-m3b-rig.py" delivery
    printf 'sleep\n' >&9
    await_line sleep
    printf 'watch %s\n' "$lang" >&9
    field token | mac delivery "$lang" "$PRESENCE_PORT_A" "$(field thread)" || failed=1
    await_line drained || failed=1
    if grep -q '"drained": true' "$dir/transcript"; then
        printf 'big\n' >&9
        await_line big
        if grep -q '"reason_code": "delivery.failed.too_large"' "$dir/transcript"; then
            field token | mac delivery-big "$lang" "$PRESENCE_PORT_A" "$(field thread)" || failed=1
        else
            failed=1
        fi
    fi
    jq -s 'map(del(.token, .home, .home_b, .base))' "$dir/transcript" > "$OUT/ios-delivery-$lang.hub.json"
    stop
done

exit "$failed"
