#!/bin/bash
# Real rsync and SHA-256. Keep the worker fixture and its transport local.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/lib-boat.sh"
d=$(mktemp -d "$BP_TMP/boat-pull.XXXXXX")
trap 'rm -rf "$d"' EXIT
mkdir -p "$d"/{old,basis,worker/native-host}
ln -s "$d/old" "$d/basis/native-host"
printf 'old\n' > "$d/old/hub"
printf 'new\n' > "$d/worker/native-host/hub"
touch -r "$d/old/hub" "$d/worker/native-host/hub"
printf 'same\n' > "$d/old/helper"
cp -p "$d/old/helper" "$d/worker/native-host/helper"
printf '%s\n' native-host/hub native-host/helper > "$d/artifacts"
(cd "$d/worker" && sha256sum native-host/{hub,helper}) > "$d/sha256"
bo_b() {
  local cmd=${!#}
  python3 -I -c 'import json,sys;print(json.dumps({"stdout":open(sys.argv[1]).read()}))' "$d/${cmd##*/}"
}
rsync() { command rsync --no-whole-file "${@/fixture:/}"; }
bo_pull fixture run "$d/worker" "$d/files" "$d/basis"
cmp "$d/files/native-host/hub" "$d/worker/native-host/hub"
cmp "$d/files/native-host/helper" "$d/worker/native-host/helper"
grep -qx old "$d/old/hub"
bo_pull fixture run "$d/worker" "$d/cold"
cmp "$d/files/native-host/hub" "$d/cold/native-host/hub"
printf 'bad\n' > "$d/worker/native-host/hub"
rc=0
bo_pull fixture run "$d/worker" "$d/bad" "$d/basis" > "$d/log" 2>&1 || rc=$?
[ "$rc" = 99 ] || { cat "$d/log"; exit 1; }
echo 'ok: warm and cold artifact pulls, unchanged basis and hash mismatch'
