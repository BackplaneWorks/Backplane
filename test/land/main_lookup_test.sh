#!/bin/bash
# Exercise the hook in an isolated repository. Its builder just records argv.
set -eu
root=$(git rev-parse --show-toplevel)
. "$root/scripts/lib-bptmp.sh"
d=$(mktemp -d "$BP_TMP/lookup.XXXXXX")
trap 'rm -rf "$d"' EXIT
export MAIN_TARGET=$d/target GPUI_DEV_DIR=$d/dev
unset MAIN_WT MAIN_REMOTE MAIN_BRANCH
mkdir -p "$d/main tree/scripts"
cd "$d/main tree"
git init -q
cp "$root/scripts/main-build.sh" scripts/
git add scripts
git commit -qm fixture
git update-ref refs/remotes/origin/main HEAD
git worktree add -q --detach "$d/lane"
cat >scripts/main-build.sh <<'EOF'
#!/bin/sh
echo "$1" > "$GPUI_DEV_DIR/called"
EOF
chmod +x scripts/main-build.sh
cd "$d/lane"
tip=$(git rev-parse HEAD)
scripts/main-build.sh status | grep -F "main:  ${tip:0:10} (origin/main)"
printf '%s %s refs/remotes/origin/main\n' "$tip" "$tip" | sh "$root/scripts/main.hook" committed
[ "$(cat "$GPUI_DEV_DIR/called")" = ensure ]
