#!/bin/bash
# A worktree's link to its build folder on the data drive leads somewhere: scripts/lib-bptmp.sh bp_target_link makes a folder again that was removed, and the
# janitor (scripts/worktree-gc.sh) does not take a worktree for gone whose only link is target-wincheck.
#   test/target-link.sh        exit 0 when it holds (a few seconds; its own folders only). Linux, as the janitor. The guard's tests run it (native/guard/src/scripts.rs).
set -eu
# the data drive as a folder, as a link to another place, and with its target as a link: at the same time
if [ $# = 0 ]; then pids=(); bad=0; for k in folder data-link target-link; do bash "$0" "$k" & pids+=($!); done
  for p in "${pids[@]}"; do wait "$p" || bad=1; done; [ "$bad" = 0 ] || exit 1; echo "target-link: ok"; exit 0; fi
kind=$1
root=$(cd "$(dirname "$0")/.." && pwd); . "$root/scripts/lib-bptmp.sh"
T=$(mktemp -d "$BP_TMP/target-link.XXXXXX"); T=$(readlink -f "$T"); trap 'rm -rf "$T"' EXIT
export BP_DATA=$T/data BP_TARGET=$T/bptarget HOME=$T/home; mkdir -p "$BP_DATA" "$HOME" "$T/tmp"
fail() { echo "target-link: FAILED: $kind: $*" >&2; exit 1; }
git init -q -b main "$T/repo"; git -C "$T/repo" -c user.name=t -c user.email=t@example.org -c core.hooksPath=/dev/null commit -q --allow-empty -m one
c=$T/repo/native/host; mkdir -p "$c"

bp_target_link "$c" target-wincheck; to=$(readlink "$c/target-wincheck")
case "$to" in "$BP_DATA"/target/repo-*/host-target-wincheck) [ -d "$to" ] || fail "the new link's folder is not there";; *) fail "a new link leads to $to";; esac
rm -r "$BP_DATA/target"; bp_target_link "$c" target-wincheck
[ -d "$to" ] && [ "$(readlink "$c/target-wincheck")" = "$to" ] || fail "a removed folder is not made again where the link leads"
echo x > "$to/lib"; bp_target_link "$c" target-wincheck; [ -e "$to/lib" ] || fail "a good link's folder was touched"
for other in "$T/elsewhere" "$BP_DATA/target/../elsewhere" "$BP_DATA/targets/x" "$BP_DATA/target"; do rm -rf "$c/target" "$BP_DATA/target.kept"
  [ "$other" != "$BP_DATA/target" ] || mv "$BP_DATA/target" "$BP_DATA/target.kept"
  ln -s "$other" "$c/target"; bp_target_link "$c"; [ ! -e "$other" ] && [ "$(readlink "$c/target")" = "$other" ] || fail "somebody else's dangling link was changed: $other"
  [ ! -d "$BP_DATA/target.kept" ] || mv "$BP_DATA/target.kept" "$BP_DATA/target"; done
rm "$c/target"; mkdir "$c/target"; bp_target_link "$c"; [ ! -L "$c/target" ] || fail "a real folder became a link"

# the janitor: worktrees whose only link is target-wincheck, unused for 2 hours and for 3 days, and a folder nobody links to
for w in short long; do git -C "$T/repo" worktree add -q -b "$w" "$T/repo/.backplane/worktrees/$w"; h=$T/repo/.backplane/worktrees/$w/native/host; mkdir -p "$h"
  bp_target_link "$h" target-wincheck; echo x > "$h/target-wincheck/lib"; done
# and two whose link leads nowhere: the folder and its parent are gone; not into the data drive's target at all
for w in lost other; do git -C "$T/repo" worktree add -q -b "$w" "$T/repo/.backplane/worktrees/$w"; mkdir -p "$T/repo/.backplane/worktrees/$w/native/host"; done
ln -s "$BP_DATA/target/lost-12345678/host-target-wincheck" "$T/repo/.backplane/worktrees/lost/native/host/target-wincheck"
ln -s "$T/nowhere/at/all" "$T/repo/.backplane/worktrees/other/native/host/target-wincheck"
mkdir -p "$BP_DATA/target/gone-12345678/host"; echo x > "$BP_DATA/target/gone-12345678/host/lib"
find "$BP_DATA/target" -exec touch -d '3 days ago' {} +; find "$BP_DATA"/target/short-* -exec touch -d '2 hours ago' {} +
case $kind in folder) ;; data-link) mv "$BP_DATA" "$T/real"; ln -s "$T/real" "$BP_DATA";; target-link) mv "$BP_DATA/target" "$T/real"; ln -s "$T/real" "$BP_DATA/target";; *) fail "no such kind";; esac
out=$(cd "$T" && GC_REPO=$T/repo GC_UPSTREAM=main BP_TMP=$T/tmp GC_TMP_BASES=$T/tmp GC_LEGACY_TMP='' GC_LOW_GB=0 GC_WORK_NOTES='' GC_LOCK=$T/lock GC_PAUSE=$T/no-pause GC_SCRATCH=$T SCCACHE_DIR=$T/no-sccache \
  GC_CTIME=0 bash "$root/scripts/worktree-gc.sh" --apply 2>&1) || fail "the janitor did not end with 0: $out"
link() { echo "$T/repo/.backplane/worktrees/$1/native/host/target-wincheck"; }
[ -e "$(link short)/lib" ] || fail "a folder used 2 hours ago, of a worktree that is there, was removed: $out"
[ -d "$(link long)" ] || fail "a link leads nowhere after the janitor: $out"
[ ! -e "$(link long)/lib" ] || fail "a Windows check's folder unused for 3 days is not emptied: $out"
[ ! -e "$BP_DATA/target/gone-12345678" ] || fail "a gone worktree's folder stays: $out"
case "$out" in *"bad array subscript"*) fail "the janitor stumbled over a link: $out";; esac
for w in lost other; do [ -L "$(link $w)" ] && [ ! -e "$(link $w)" ] || fail "the janitor changed the dangling link of $w"; done
