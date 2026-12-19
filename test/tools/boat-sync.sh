#!/bin/bash
# Real git, rsync and worker commands. Only the Boat transport is local.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
. "$root/scripts/lib-bptmp.sh"
. "$root/scripts/lib-boat.sh"
d=$(mktemp -d "$BP_TMP/boat-sync.XXXXXX")
trap 'rm -rf "$d"' EXIT
export HOME=$d BUILD_LOCK_DIR=$d BP_BOAT_GUARD_EVERY=9999999999
mkdir -p "$d/ws/src" "$d/input/scripts"
worker=$d/ws/src
rsync() { command rsync --no-whole-file "${@/fixture:\/home\/user/$d}"; }
bo_b() {
  [[ $1 == exec && $2 == fixture ]]
  # The worker prints only prune/guard diagnostics here.
  bash -c "${!#}" >&2 || return 1
  echo '{"stdout":""}'
}
if [[ ${1:-} == --bench ]]; then
  git -C "$root" rev-parse HEAD
  for i in {1..6}; do time bo_sync fixture "$root" "$i"; done
  exit
fi
cd "$d/input"
git init -q
cp "$root/scripts/boat-prune.py" scripts/
echo ignored > .gitignore
echo one > tracked
mkdir nested
echo old > nested/deleted
echo old > deleted
git add .
echo skip > ignored
echo include > 'new file'
ln -s scripts stale
bo_sync fixture "$PWD" first
[[ ! -e $worker/ignored && ! -e $worker/.git && -L $worker/stale ]]
cmp 'new file' "$worker/new file"
rm deleted stale 'new file' nested/deleted
rmdir nested
echo two > tracked
touch -r "$worker/tracked" tracked
mkdir -p "$worker/old/dir" "$worker/.git"
touch "$worker/old/dir/file" "$worker/.git/config"
bo_sync fixture "$PWD" second
cmp tracked "$worker/tracked"
[[ ! -e $worker/deleted && ! -L $worker/stale && ! -e $worker/'new file' ]]
[[ ! -e $worker/nested && ! -e $worker/old && -f $worker/.git/config ]]
echo 'ok: warm sync, tracked deletion, stale symlink, same-mtime change, ignored files'

# Exercise boat-run.py and the actual detached shell payload without a live box.
cat > "$d/boat" <<'SH'
#!/bin/bash
[[ $1 == --no-update && $2 == exec && $3 == fixture && $4 == --json ]] || exit 1
echo "$5" >> "$HOME/calls"
case $5 in
  --detach)
    bash -c "$6" >&2
    echo "$?" > "$HOME/status"
    echo '{"pid":1}' ;;
  --attach)
    printf '{"type":"exit","exitCode":%d}\n' "$(cat "$HOME/status")" ;;
  *) exit 1 ;;
esac
SH
chmod +x "$d/boat"
export PATH="$d:$PATH"
rc=0
bo_run fixture second scripts '[[ $PWD == "$HOME/ws/src/scripts" && $BP_ON_BOAT == 1 ]] || exit 1
echo "runner reached" > "$BP_JOB/proof"
exit 42' || rc=$?
[[ $rc == 42 && $(cat "$d/calls") == $'--detach\n--attach' ]]
grep -qx 'runner reached' "$d/.bpjobs/second/proof"
echo 'ok: detached launch, working directory, environment, exit code'
