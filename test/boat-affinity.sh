#!/bin/bash
# scripts/lib-boat-affinity.sh: the order bo_try tries the pool boxes in, and that only the order changed.
#   test/boat-affinity.sh        exit 0 when it holds (no Boat, no network: leases are local flock files, the "job" is a shell line)
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/lib-bptmp.sh"
. "$root/scripts/lib-boat.sh"
T=$(mktemp -d "${BP_TMP:-${TMPDIR:-/tmp}}/boat-aff.XXXXXX"); trap 'rm -rf "$T"' EXIT
export BUILD_LOCK_DIR=$T/locks; d=$T/locks; mkdir -p "$d"
fail() { echo "boat-affinity: FAILED: $*" >&2; exit 1; }
eq() { [ "$2" = "$3" ] || fail "$1: got '$2', want '$3'"; }
unset BP_BOAT_AFFINITY BP_BOAT_KEY BP_BOAT_IDX
# 1. keys: the crate, the kind of build, the triple; the test's own arguments (after --) are not read
git init -q "$T/r"; mkdir -p "$T/r/native/host" "$T/r/native/gpui"
k() { (cd "$T/r/$1" && shift && bo_key "$@"); }
eq key-test "$(k native/host test --locked --offline -- --skip e2e --target nope)" native-host.build
eq key-build "$(k native/host build --locked)" native-host.build
eq key-check "$(k native/host check --all-targets)" native-host.check
eq key-win "$(k native/gpui check --locked --target x86_64-pc-windows-gnu --all-targets)" native-gpui.check.x86_64-pc-windows-gnu
eq key-win= "$(k native/gpui check --target=x86_64-pc-windows-gnu)" native-gpui.check.x86_64-pc-windows-gnu
eq key-job "$(k . --gate)" root.job
eq key-safe "$(k native/host test --target 'a/b c')" native-host.build.a_b_c
# 2. every order is each box once, whatever the markers; with affinity off it is 0..n-1
perm() { [ "$(printf '%s\n' $1 | sort -n | tr '\n' ' ')" = "$(seq 0 $(($2 - 1)) | tr '\n' ' ')" ] || fail "not each of $2 boxes once: $1"; }
for n in 1 2 3 8; do for key in native-host.build native-gpui.check.x86_64-pc-windows-gnu root.job; do perm "$(bo_order "$d" "$n" "$key" | tr '\n' ' ')" "$n"; done; done
eq off "$(BP_BOAT_AFFINITY=0 bo_order "$d" 4 native-host.build | tr '\n' ' ')" "0 1 2 3 "
eq nokey "$(bo_order "$d" 3 '' | tr '\n' ' ')" "0 1 2 "
# 3. no marker anywhere: from the key's home box round (the same every time)
home=$(( $(printf native-host.build | cksum | cut -d' ' -f1) % 8 ))
o=$(bo_order "$d" 8 native-host.build | tr '\n' ' '); eq home "${o%% *}" "$home"; eq stable "$(bo_order "$d" 8 native-host.build | tr '\n' ' ')" "$o"
# 4. warm boxes first, the latest first; a marker outside the pool is not a box; another key's marker is not this key's
bo_warm "$d" 5 native-host.build; touch -d '2 hours ago' "$d/boat.5.warm/native-host.build"
bo_warm "$d" 2 native-host.build; touch -d '1 hour ago' "$d/boat.2.warm/native-host.build"
bo_warm "$d" 11 native-host.build
o=$(bo_order "$d" 8 native-host.build | tr '\n' ' '); perm "$o" 8
case "$o" in "2 5 "*) ;; *) fail "warm boxes not first, latest first: $o";; esac
# 5. a cold key passes over boxes warm for other keys while an emptier one is free
o=$(bo_order "$d" 8 native-gpui.build | tr '\n' ' '); perm "$o" 8
case "$o" in *" 2 5 "|*" 5 2 ") ;; *) fail "a cold key should try boxes warm for others last: $o";; esac
# 6. bo_try: the warm box when it is free; the next one when it is leased; 200 when all are; the job sees its box and key
job='echo "$BP_BOAT_IDX $BP_BOAT_KEY"'
run() { (cd "$T/r/native/host" && BP_BOAT_POOL=8 bo_try sh -c "$job" test --locked); }
eq try-warm "$(run)" "2 native-host.build"
( flock -n 9 || exit 1; echo held > "$T/held"; sleep 30 ) 9> "$d/boat.2" & hp=$!
for _ in $(seq 50); do [ -f "$T/held" ] && break; sleep 0.1; done
eq try-next "$(run)" "5 native-host.build"
kill "$hp" 2> /dev/null; wait "$hp" 2> /dev/null || true
eq try-off "$(cd "$T/r/native/host" && BP_BOAT_AFFINITY=0 BP_BOAT_POOL=8 bo_try sh -c "$job" test)" "0 native-host.build"
rc=0; (cd "$T/r/native/host" && BP_BOAT_POOL=3 bo_try sh -c 'exit 7' test) || rc=$?; eq try-rc "$rc" 7
( exec 7> "$d/boat.0" 8> "$d/boat.1"; flock -n 7 && flock -n 8 || exit 1; echo held > "$T/held2"; sleep 30 ) & hp=$!
for _ in $(seq 50); do [ -f "$T/held2" ] && break; sleep 0.1; done
rc=0; (cd "$T/r/native/host" && BP_BOAT_POOL=2 bo_try sh -c 'exit 0' test) || rc=$?; eq try-busy "$rc" 200
kill "$hp" 2> /dev/null; wait "$hp" 2> /dev/null || true
# 7. affinity off writes no marker
BP_BOAT_AFFINITY=0 bo_warm "$d" 7 x.build; [ ! -e "$d/boat.7.warm" ] || fail "BP_BOAT_AFFINITY=0 wrote a marker"
# 8. the gate's seven jobs, started together on an empty pool of 8, then again: every job gets its own box the second time (the box it warmed)
rm -rf "$d"; mkdir -p "$d"
gate() { local c; for c in host gpui guard; do for a in "test --locked" "check --target x86_64-pc-windows-gnu"; do
      ( mkdir -p "$T/r/native/$c"; cd "$T/r/native/$c" && BP_BOAT_POOL=8 bo_try bash -c 'sleep 1; echo "$BP_BOAT_KEY $BP_BOAT_IDX"; . "$0/scripts/lib-boat-affinity.sh"; bo_warm "$BUILD_LOCK_DIR" "$BP_BOAT_IDX" "$BP_BOAT_KEY"' "$root" $a ) & done; done; wait; }
# (the stand-in job's own arguments: $0 the repo, then the cargo words bo_key reads; bash -c takes "$root" as $0)
a=$(gate | sort); b=$(gate | sort)
eq gate-count "$(printf '%s\n' "$a" | wc -l)" 6
eq gate-distinct "$(printf '%s\n' "$a" | cut -d' ' -f2 | sort -u | wc -l)" 6
eq gate-same-box "$b" "$a"
eq gate-markers "$(ls "$d"/boat.*.warm/* | wc -l)" 6
# 9. memory: the hub's build wants 24 GB. Nothing known: every box. One box known large: it, then the unknown ones, the known small ones last.
rm -rf "$d"; mkdir -p "$d"
eq need "$(bo_need native-host.build) $(bo_need native-host.check.x86_64-pc-windows-gnu) $(bo_need native-gpui.build)" "24 0 0"
perm "$(bo_order "$d" 4 native-host.build | tr '\n' ' ')" 4
echo 16 > "$d/boat.0.mem"; echo 16 > "$d/boat.1.mem"
perm "$(bo_order "$d" 4 native-host.build | tr '\n' ' ')" 4          # no box known to have enough: as before, all of them
echo 32 > "$d/boat.2.mem"
o=$(bo_order "$d" 4 native-host.build | tr '\n' ' '); perm "$o" 4; case "$o" in "2 3 "*) ;; *) fail "big-first: $o";; esac
bo_warm "$d" 0 native-host.build                                      # warm, but small: still after them, before the cold small one
eq big-over-warm "$(bo_order "$d" 4 native-host.build | tr '\n' ' ')" "2 3 0 1 "
perm "$(bo_order "$d" 4 native-gpui.build | tr '\n' ' ')" 4          # a key with no need: every box
eq need-env "$(BP_BOAT_NEED_GB=0 bo_order "$d" 4 native-host.build | tr '\n' ' ' | wc -w)" 4
# 10. unfit: the box is left out for that key alone, its warm marker goes; a box that has grown since is tried again
bo_warm "$d" 1 native-gpui.build; bo_unfit "$d" 1 native-gpui.build
o=$(bo_order "$d" 4 native-gpui.build | tr '\n' ' '); case " $o" in *" 1 "*) fail "an unfit box is still tried: $o";; esac; eq unfit-rest "$(echo $o | wc -w)" 3
[ ! -e "$d/boat.1.warm/native-gpui.build" ] || fail "bo_unfit left the warm marker"
perm "$(bo_order "$d" 4 native-guard.build | tr '\n' ' ')" 4
echo 32 > "$d/boat.1.mem"; perm "$(bo_order "$d" 4 native-gpui.build | tr '\n' ' ')" 4
# (and any box once its marker is three hours old; a kill there marks it anew)
bo_unfit "$d" 1 native-gpui.build; touch -d '170 minutes ago' "$d/boat.1.unfit/native-gpui.build"
eq unfit-stays "$(bo_order "$d" 4 native-gpui.build | grep -c '^1$')" 0
touch -d '181 minutes ago' "$d/boat.1.unfit/native-gpui.build"; perm "$(bo_order "$d" 4 native-gpui.build | tr '\n' ' ')" 4
[ ! -e "$d/boat.1.unfit/native-gpui.build" ] || fail "an old unfit marker is still there for a script that knows no age"
bo_unfit "$d" 1 native-gpui.build; eq unfit-again "$(bo_order "$d" 4 native-gpui.build | grep -c '^1$')" 0
for i in 0 1 2 3; do bo_unfit "$d" "$i" native-guard.build; done
eq all-unfit "$(bo_order "$d" 4 native-guard.build)" ""
# (every box unfit before the job starts: 95 at once with the reason, the job not run, never "all taken" and a 45 minute wait)
rc=0; (cd "$T/r/native/host" && mkdir -p ../guard && cd ../guard && BP_BOAT_POOL=4 bo_try sh -c 'echo ran > "$0"' "$T/ran-unfit" test) 2> "$T/err" || rc=$?; eq try-all-unfit "$rc" 95
[ ! -e "$T/ran-unfit" ] || fail "the job ran on an unfit box"; grep -q 'no box of the pool (4) can run this job (native-guard.build)' "$T/err" || fail "all unfit: no reason said"
# 11. "not this box" (200 from the job, what bo_cargo answers to cargo-q's 95): bo_try goes on to the next box in the order
rm -rf "$d"; mkdir -p "$d"
o=$(cd "$T/r/native/gpui" && BP_BOAT_POOL=3 bo_try bash -c '. "$0/scripts/lib-boat-affinity.sh"; echo "$BP_BOAT_IDX" >> "$BUILD_LOCK_DIR/tried"; [ "$(wc -l < "$BUILD_LOCK_DIR/tried")" -ge 2 ] || { bo_unfit "$BUILD_LOCK_DIR" "$BP_BOAT_IDX" "$BP_BOAT_KEY"; exit 200; }; echo ran-on "$BP_BOAT_IDX"' "$root" test)
eq next-box-count "$(wc -l < "$d/tried")" 2
eq next-box "$o" "ran-on $(sed -n 2p "$d/tried")"
[ "$(sed -n 1p "$d/tried")" != "$(sed -n 2p "$d/tried")" ] || fail "the same box was tried twice"
# 12. bo_cargo itself, with a stand-in box (bo_box, bo_sync, bo_run, bo_finish; the rest is the real code, called as cargo-q calls it): a box
# that answers 95 is marked unfit and the job goes on to another; a pass there is the result, and that box is the warm one after. The hub's
# harness on a pool where every box answers 95: the result is 95 with the line that says so, no box tried twice, Boat not marked down.
cat > "$T/cq" <<EOF
#!/bin/bash
. "$root/scripts/lib-boat.sh"
bo_box() { echo "bx_\$1"; }; bo_sync() { :; }; bo_finish() { :; }; bo_keep() { :; }
bo_run() { local i=\${1#bx_}; echo "\$i" >> "\$BUILD_LOCK_DIR/ran"; [ "\$(cat "\$BUILD_LOCK_DIR/boat.\$i.mem")" -ge "\$FIT_GB" ] || return 95; return 0; }
bo_cargo "\$@"; rc=\$?; [ "\$rc" = 98 ] && exit 98; exit "\$rc"
EOF
chmod +x "$T/cq"
rm -rf "$d"; mkdir -p "$d"; for i in 0 1 2 3; do echo 16 > "$d/boat.$i.mem"; done; echo 32 > "$d/boat.3.mem"
rc=0; (cd "$T/r/native/gpui" && FIT_GB=20 BP_BOAT_POOL=4 bo_try "$T/cq" test --locked) 2> "$T/err" || rc=$?
eq cargo95-rc "$rc" 0; eq cargo95-last "$(tail -1 "$d/ran")" 3
eq cargo95-once "$(sort "$d/ran" | uniq -d | wc -l)" 0
eq cargo95-unfit "$(ls "$d"/boat.*.unfit/native-gpui.build | wc -l)" "$(( $(wc -l < "$d/ran") - 1 ))"
eq cargo95-warm "$(ls "$d"/boat.*.warm/native-gpui.build)" "$d/boat.3.warm/native-gpui.build"
[ ! -e "$d/boat.pause" ] || fail "a 95 marked Boat down"
eq cargo95-order "$(bo_order "$d" 4 native-gpui.build | head -1)" 3
: > "$d/ran"; rc=0; (cd "$T/r/native/guard" && FIT_GB=64 BP_BOAT_POOL=4 bo_try "$T/cq" test --locked) 2> "$T/err" || rc=$?
eq all95-rc "$rc" 95; eq all95-each-once "$(sort "$d/ran" | tr '\n' ' ')" "0 1 2 3 "
grep -q 'no other box of the pool (4) can take it: failed without a result' "$T/err" || fail "the last 95 did not say why: $(cat "$T/err")"
[ ! -e "$d/boat.pause" ] || fail "a 95 marked Boat down"
# (affinity off: 95 is the job's exit code, as any failure; no marker)
rm -rf "$d"; mkdir -p "$d"; echo 16 > "$d/boat.0.mem"
rc=0; (cd "$T/r/native/guard" && BP_BOAT_AFFINITY=0 FIT_GB=64 BP_BOAT_POOL=2 bo_try "$T/cq" test) 2> /dev/null || rc=$?
eq off95-rc "$rc" 95; [ ! -e "$d/boat.0.unfit" ] || fail "affinity off wrote an unfit marker"
# 13. one box fails the job (it cannot be had, its copy fails, its connection is lost): it alone is left out for a while and the job goes to the next (94 at the third: test/boat-fault.sh);
# Boat is marked down only when Boat itself fails, or every box did. Then the box is tried again.
cat > "$T/cf" <<EOF
#!/bin/bash
. "$root/scripts/lib-boat.sh"
is() { case " \${!1:-} " in *" \$2 "*) return 0;; esac; return 1; }
bo_box() { [ -z "\${NOLIST:-}" ] || return 2; is NOBOX "\$1" && return 1; echo "bx_\$1"; }; bo_sync() { ! is NOCOPY "\${1#bx_}"; }; bo_finish() { :; }; bo_keep() { :; }
bo_run() { is LOST "\${1#bx_}" && return 98; echo "\${1#bx_}" >> "\$BUILD_LOCK_DIR/ran"; return 0; }
bo_cargo "\$@"; rc=\$?; [ "\$rc" = 98 ] && exit 98; exit "\$rc"
EOF
chmod +x "$T/cf"; f() { (cd "$T/r/native/guard" && env BP_BOAT_POOL=4 "$@" bash -c '. "$0/scripts/lib-boat.sh"; bo_try "$1" test --locked' "$root" "$T/cf") 2>> "$T/err"; }
rm -rf "$d"; mkdir -p "$d"; h=$(bo_order "$d" 4 native-guard.build | tr '\n' ' '); read -r b0 b1 b2 b3 <<< "$h"
rc=0; f NOBOX="$b0" NOCOPY="$b1" || rc=$?; eq fault-rc "$rc" 0; eq fault-ran "$(cat "$d/ran")" "$b2"
rc=0; f LOST="$b2" || rc=$?; eq lost-rc "$rc" 0; eq lost-ran "$(tail -1 "$d/ran")" "$b3"
[ ! -e "$d/boat.pause" ] || fail "one bad box marked Boat down"
for i in "$b0" "$b1" "$b2"; do [ -e "$d/boat.$i.down" ] || fail "box $i is not left out"; done; [ ! -e "$d/boat.$b3.down" ] || fail "the good box is left out"
bo_warm "$d" "$b0" native-guard.build; f || fail "after a fault"; eq fault-skipped "$(tail -1 "$d/ran")" "$b3"    # well again, and warm, but still left out
touch -d '10 minutes ago' "$d/boat.$b0.down"; touch -d '1 minute' "$d/boat.$b0.warm/native-guard.build"; f || fail "after the cooldown"; eq fault-back "$(tail -1 "$d/ran")" "$b0"
rm -rf "$d"; mkdir -p "$d"; rc=0; f NOBOX="0 1 2 3" || rc=$?; eq third-bad "$rc" 94; rc=0; f NOBOX="0 1 2 3" || rc=$?; eq all-bad "$rc" 200; rc=0; f || rc=$?; eq all-bad-next "$rc" 98; [ -e "$d/boat.pause" ] || fail "every box bad: Boat is not marked down"
rm -rf "$d"; mkdir -p "$d"; rc=0; f NOLIST=1 || rc=$?; eq nolist "$rc" 98; [ -e "$d/boat.pause" ] || fail "no list: Boat is not marked down"; [ -z "$(ls "$d" | grep 'boat\..*\.down')" ] || fail "no list: a box was blamed"
# bo_box itself with a stand-in boat: a box in error is resumed once, and refused when that does not help
bo_b() { case "$1" in list) echo "{\"sandboxes\":[{\"id\":\"bx_e\",\"name\":\"bp-build-1\",\"state\":\"$(cat "$T/st")\",\"memoryGB\":16}]}";; resume) echo r >> "$T/res"; cp "$T/after" "$T/st";; esac; }
echo error > "$T/st"; echo ready > "$T/after"; eq error-resumed "$(bo_box 1 2> /dev/null)" bx_e; eq error-once "$(wc -l < "$T/res")" 1
echo error > "$T/st"; echo error > "$T/after"; rc=0; bo_box 1 > /dev/null 2>&1 || rc=$?; eq error-stays "$rc" 1; eq error-tries "$(wc -l < "$T/res")" 2
echo "boat-affinity: ok"
