#!/bin/bash
# Which builds fit in memory side by side (scripts/lib-buildslot.sh bq_run asks). Every build here runs in bpbuild.slice, and above the slice's MemoryHigh the
# kernel takes pages back: two hub compiles (13 GB each) held all 24 GB of it, nothing was left for the files they read, and both stood still at 3 GB/s
# from the disk until one was ended (Dec 26). So each job says the most it will need, and a newcomer starts only when the sum leaves BQ_FILE_MB for file pages.
#   $d/job.N    the job in slot N: "MB PID.START words", written in the slot, removed when it ends. A slot whose job has none (an older worktree's cargo-q
#               knows no weights) is weighed by its command line, read from the process that holds the lock, or as the heaviest when that cannot be read.
#   $d/passed   the one job at work that went before older ones (bq_may_pass)
#   $d/fit      held while a newcomer looks and takes its slot: two never count the same free memory.
# Under that limit a job with nothing beside it always starts. An older cargo-q that comes later does not look: it still starts beside a heavy job.
# The rest of the machine (bq_machine): a job as heavy as a hub compile (BQ_MB_HUB and up) also waits until MemAvailable covers its weight, what the jobs in the
# slots have yet to take (their weights less the slice's anon), and BQ_FILE_MB. Never for good: with no job in a slot it starts anyway once BQ_AVAIL_WAIT seconds (600) have passed
# since it was first held back so, and says it; while it is first in line no later job goes before it. The main builder does not look (everybody waits behind it),
# nor does a lighter job. It is looked at as a job starts, not after: what other programs take later is not seen. (Jan 1: the machine ran out of memory, the hub stood
# still for 13 s and the kernel killed a release build of the hub's tests. That one had started 32 minutes before, with about 33 GB available: this rule would have let
# it start. What was wrong there was its weight, 14,000, which let other builds run beside it.)
# Env: BQ_JOB_MB, BQ_JOB_NAME (what a job says of itself), BQ_FIT_MB (the limit; default the slice's MemoryHigh; 0: do not look), BQ_FILE_MB, BQ_SLICE_DIR,
# BQ_AVAIL_WAIT, BQ_MEMINFO (a file to read in place of /proc/meminfo: the tests).
# Linux with the slice only: elsewhere (the Mac, a Boat box, BQ_NO_SCOPE=1) nothing is weighed.
#
# The weights: the most the compilers of one job held (VmHWM), MB, Dec 26, rustc 1.97.1 and 1.100.0, on a desktop with -j 6 to 12.
# The hub's tests, by the incremental state they start from: 12,776 and 13,287 (a near one), 14,666 to 15,031 (empty), 17,647 (main's own build), 17,902 (an older
# one). VmHWM counts mapped files too, which the kernel can drop; what it cannot drop (the slice's anon) was 13,542 (empty), 15,182 (main's), 17,010 (older).
# So 14,000 is the ordinary case, not the worst: two hub compiles never fit, a check, a viewer test or a window build beside one does.
BQ_MB_HUB_TEST=14000    # native/host, its tests
# --release, test or not (opt-level 3, thin LTO, 4 codegen units), Jan 1, rustc's VmHWM: 21,637 (killed by the kernel while it still compiled) and 21,618. It may want
# more: both stood at the MemoryHigh of a build's own scope (35%: 21,299), which slows a compiler down there (9 min of work in 32), so it holds little more than this.
# Only the tests were measured; the hub itself is taken to need the same. A before/after comparison needs no release build: --profile fast (docs/DEV-PROFILE.md).
BQ_MB_HUB_RELEASE=22100
BQ_MB_HUB=13300         # the hub itself: 12,152 and 13,076 (the fast build)
BQ_MB_HUB_CHECK=6600    # 5,786 to 6,503
BQ_MB_HUB_CHECK_ALL=16300   # with --all-targets or --tests cargo checks the hub and its tests at once: 6,503 and 9,757
BQ_MB_WINDOW=3600       # native/gpui: tests 3,230, the fast build 3,518 (--release, fat LTO: not measured on this desktop, nor the viewer's; they weigh as any other)
BQ_MB_WINDOW_CHECK=2000 # 1,598
BQ_MB_VIEWER=6400       # gpui-app, the KiCad viewer: tests 2,555 to 6,322
BQ_MB_VIEWER_CHECK=2400 # 2,019 to 2,387
BQ_MB_FULL=15300        # dev-build.sh: the hub and the window at once, 12,152 and 3,081
BQ_MB_OTHER=3000        # any other crate (not measured)
BQ_MB_TESTS=2000        # the compile is over, the tests run (scripts/cargo-q says so)
# bq_weight DIR COMMAND...: REPLY = "MB words" of a command started in DIR (a cargo-q, a dev-build.sh, or what holds a slot: flock ... cargo-q ...)
bq_weight() {
  local dir=$1 a kind= sub= want= crate= all= prof= wt; shift
  case "$dir" in */.backplane/worktrees/*) wt=${dir#*/.backplane/worktrees/}; wt=${wt%%/*};; *) wt=${dir##*/};; esac
  case "$dir/" in */native/host/*) crate=hub;; */native/gpui/*) crate=window;; */gpui-app/*) crate=viewer;; esac
  for a in "$@"; do
    if [ -z "$kind" ]; then case "$a" in cargo-q|*/cargo-q) kind=cargo;; dev-build.sh|*/dev-build.sh) kind=full; break;; esac; continue; fi
    case "$want" in
      package) case "$a" in backplane-hub) crate=hub;; backplane-gpui) crate=window;; *) crate=;; esac; want=; continue;;
      manifest) case "$a" in */*) ;; *) a=./$a;; esac; case "$a" in ./Cargo.toml) ;; *host/Cargo.toml) crate=hub;; *gpui/Cargo.toml) crate=window;; *) crate=;; esac; want=; continue;;
      profile) prof=$a; want=; continue;;
      skip) want=; continue;;
    esac
    case "$a" in
      --) break;;
      -p|--package) want=package;; --package=*) case "$a" in *=backplane-hub) crate=hub;; *=backplane-gpui) crate=window;; *) crate=;; esac;;
      --manifest-path) want=manifest;;
      -j|--jobs|--features|-F|--target|--target-dir|--bin|--test|--example|--bench|--config|--color|--message-format) want=skip;;
      --all-targets|--tests) all=1;;
      --release|-r) prof=release;; --profile) want=profile;; --profile=*) prof=${a#*=};;
      -*|+*|xwin) ;;
      *) [ -n "$sub" ] || sub=$a;;
    esac
  done
  case "$sub" in clippy|doc) kind=${kind:+check};; check) kind=check;; esac
  case "$sub:$prof" in bench:|*:bench) prof=release;; esac   # (cargo bench takes the release profile's settings)
  case "$kind:$crate:$sub" in
    full:*) REPLY="$BQ_MB_FULL a full build of $wt";;
    check:hub:*) if [ -n "$all" ]; then REPLY=$BQ_MB_HUB_CHECK_ALL; else REPLY=$BQ_MB_HUB_CHECK; fi; REPLY="$REPLY a hub $sub of $wt";;
    check:window:*) REPLY="$BQ_MB_WINDOW_CHECK a window $sub of $wt";;
    check:viewer:*) REPLY="$BQ_MB_VIEWER_CHECK a viewer $sub of $wt";;
    check:*) REPLY="$BQ_MB_OTHER a cargo $sub of $wt";;
    cargo:*:fmt|cargo:*:fetch|cargo:*:metadata|cargo:*:tree|cargo:*:clean) REPLY="500 cargo $sub of $wt";;
    cargo:hub:*) if [ "$prof" = release ]; then REPLY="$BQ_MB_HUB_RELEASE a release hub $sub of $wt"
      else case "$sub" in test|bench) REPLY=$BQ_MB_HUB_TEST;; *) REPLY=$BQ_MB_HUB;; esac; REPLY="$REPLY a hub $sub of $wt"; fi;;
    cargo:window:*) REPLY="$BQ_MB_WINDOW a window $sub of $wt";;
    cargo:viewer:*) REPLY="$BQ_MB_VIEWER a viewer $sub of $wt";;
    cargo:*) REPLY="$BQ_MB_OTHER a cargo $sub of $wt";;
    *) REPLY="$BQ_MB_FULL a job that does not say what it is";;
  esac
}
bq_slice_dir() { echo "${BQ_SLICE_DIR:-/sys/fs/cgroup/user.slice/user-$UID.slice/user@$UID.service/bpbuild.slice}"; }
bq_gb() { REPLY=$((($1 + 51) / 102)); REPLY="${REPLY%?}.${REPLY: -1} GB"; [ "${REPLY#.}" = "$REPLY" ] || REPLY=0$REPLY; }
# bq_mem_init DIR COMMAND...: weighs this job (bw_mb, bw_name) against the limit bw_fit; bw_fit empty: nothing is weighed. The names are bq_run's locals.
bq_mem_init() {
  local REPLY dir; bw_fit=${BQ_FIT_MB:-}
  if [ -z "$bw_fit" ]; then
    [ "${#BQ_SCOPE[@]}" -gt 0 ] && [ -r /proc/locks ] || return 0
    dir=$(bq_slice_dir); read -r bw_fit 2> /dev/null < "$dir/memory.high" || bw_fit=
    case "$bw_fit" in ''|*[!0-9]*) read -r bw_fit _ < <(bq_slice_limits_mb);; *) bw_fit=$((bw_fit / 1048576));; esac
  fi
  [ "$bw_fit" -gt 0 ] 2> /dev/null || { bw_fit=; return 0; }
  bw_id=$$.$(bq_start $$); bq_weight "$PWD" "$@"; bw_mb=${BQ_JOB_MB:-${REPLY%% *}}; bw_name=${BQ_JOB_NAME:-${REPLY#* }}
}
# bq_beside DIR: what runs in the slots: bw_n jobs, bw_used MB (at least what the slice holds now), bw_more MB they have yet to take, bw_names, bw_ids (PID.START), bw_out (bq_outside). First what each job wrote down; a slot without
# that is tried, and who holds it is looked up in /proc/locks (which is not read in one step: an entry can be missed while others come and go, so it only names).
bq_beside() {
  local d=$1 f mb id rest k v REPLY
  bw_n=0; bw_used=0; bw_more=0; bw_names=; bw_ids=; bw_out=
  for f in "$d"/slot.[0-9]*; do
    [ -e "$f" ] || continue
    mb=; if read -r mb id rest 2> /dev/null < "$d/job.${f##*/slot.}"; then
      case "$mb" in ''|*[!0-9]*) mb=;; *) kill -0 "${id%%.*}" 2> /dev/null && bq_read_start "${id%%.*}" && [ "$REPLY" = "${id#*.}" ] || mb=;; esac
    fi
    if [ -z "$mb" ]; then bq_holder "$f" || continue; mb=${REPLY%% *}; rest=${REPLY#* }; else bw_ids="$bw_ids $id"; fi
    bw_n=$((bw_n + 1)); bw_used=$((bw_used + mb)); bq_gb "$mb"; bw_names="${bw_names:+$bw_names and }$rest ($REPLY)"
  done
  bw_more=$bw_used
  while read -r k v; do [ "$k" = anon ] || continue; v=$((v / 1048576)); bw_more=$((v < bw_used ? bw_used - v : 0)); [ "$v" -le "$bw_used" ] || bw_used=$v; break; done 2> /dev/null < "$(bq_slice_dir)/memory.stat"
}
# bq_holder SLOTFILE: REPLY = the weight of a job that wrote none down, by the command line of the process that holds the lock; 1 when the slot is free, or
# somebody only looks whether it is (flock ... true)
bq_holder() {
  local n ino; local -a line args; bq_slot_busy "$1" || return 1
  ino=$(stat -c %i "$1" 2> /dev/null) || return 1
  for n in 1 2 3; do
    while read -r -a line; do
      [ "${line[1]:-}" = FLOCK ] && [ "${line[5]##*:}" = "$ino" ] || continue
      args=(); { mapfile -d '' -t args < "/proc/${line[4]}/cmdline"; } 2> /dev/null
      [ "${#args[@]}" -gt 0 ] || continue   # (the main builder's lock names a process that is gone)
      [ "${args[${#args[@]} - 1]}" != true ] || return 1
      bw_out="$bw_out ${line[4]}"; bq_weight "$(readlink "/proc/${line[4]}/cwd" 2> /dev/null)" "${args[@]}"; return 0
    done < /proc/locks
    bq_slot_busy "$1" || return 1
  done
  bq_weight "" unknown
}
# bq_fits MB: beside what bq_beside saw
bq_fits() { [ "$bw_n" = 0 ] || [ $((bw_used + $1 + ${BQ_FILE_MB:-2048})) -le "$bw_fit" ]; }
bq_short() { local REPLY a; bq_gb "$bw_mb"; a=$REPLY; bq_gb "$bw_fit"; echo "the memory is not free: $bw_name (up to $a) does not fit beside $bw_names under the builds' limit of $REPLY"; }
# bq_machine: after bq_beside: the machine has the memory too (the rule is in the header). 1: wait (short: why, in words)
bq_machine() {
  local k v avail= need REPLY a; [ -z "${BQ_MAIN:-}" ] && [ "$bw_mb" -ge "$BQ_MB_HUB" ] || return 0
  while read -r k v _; do [ "$k" = MemAvailable: ] && { avail=$((v / 1024)); break; }; done 2> /dev/null < "${BQ_MEMINFO:-/proc/meminfo}"
  need=$((bw_mb + bw_more + ${BQ_FILE_MB:-2048})); [ -n "$avail" ] && [ "$avail" -lt "$need" ] || return 0
  bq_gb "$need"; a=$REPLY; bq_gb "$avail"; short="this machine is short of memory: $bw_name needs $a available${bw_names:+ beside $bw_names}, and $REPLY is"
  [ "$bw_n" = 0 ] || return 1
  bw_since=${bw_since:-$SECONDS}; [ $((SECONDS - bw_since)) -ge "${BQ_AVAIL_WAIT:-600}" ] || return 1
  [ -n "$bw_forced" ] || echo "cargo-q: $short: starting all the same after ${BQ_AVAIL_WAIT:-600} s, nothing else builds here" >&2
  bw_forced=1; short=
}
# bq_may_pass DIR NS: this job may go before older ones. The first in line waits for memory only; a later job goes when it fits now AND will fit beside the first
# too: so the first starts the moment what it waits for ends, whether or not the later one is done. The oldest such job goes, and one at a time ($d/passed: its
# PID.START): the first never finds both slots taken by later ones. bw_over: it does go before somebody. Decided once more with `fit` held (bq_pass).
# One case costs the first something: a hub test beside it is compiled and gives its memory back (bq_tests_run) while the later job still has the slot.
# A ticket that says no weight is an older worktree's: it takes a free slot at once, whatever the memory, so nobody passes it. But while the main
# builder's loop runs it knows only the slots below the last one: when those are taken it cannot start, and to go before it costs it nothing.
bq_may_pass() {
  local f r t p st mb first= REPLY; bw_over=
  bq_beside "$1"; bq_fits "$bw_mb" || return 1
  for f in "$1"/line.*; do   # (oldest first: the names sort by time)
    r=${f##*/line.}; t=${r%%.*}; r=${r#*.}; p=${r%%.*}; st=${r#*.}
    [[ "$t" =~ ^[0-9]+$ ]] && { [ -z "$2" ] || [ "$t" -lt "$2" ]; } || continue
    [[ "$p" =~ ^[1-9][0-9]*$ ]] && kill -0 "$p" 2> /dev/null && bq_read_start "$p" && [ "$REPLY" = "$st" ] || continue
    case "$bw_ids " in *" $p.$st "*) continue;; esac   # (it has its slot, its ticket is about to go)
    mb=; read -r mb 2> /dev/null < "$f"; case "$mb" in ''|*[!0-9]*) bq_old_blind "$1" && continue; return 1;; esac
    if [ -z "$first" ]; then first=$mb; ! bq_fits "$mb" && bq_pair "$bw_mb" "$first" || return 1
    else ! { bq_fits "$mb" && bq_pair "$mb" "$first"; } || return 1; fi
  done
  [ -n "$first" ] || return 0
  bw_over=1; read -r r 2> /dev/null < "$1/passed" || return 0
  ! { kill -0 "${r%%.*}" 2> /dev/null && bq_read_start "${r%%.*}" && [ "$REPLY" = "${r#*.}" ]; }
}
bq_pair() { [ $(($1 + $2 + ${BQ_FILE_MB:-2048})) -le "$bw_fit" ]; }
# bq_beside_main DIR: while the main builder waits (slot.main is held, its weight in it) only a job that fits beside it starts. Both look once a second: without
# this the heavy job that looked first took the memory main was waiting for. (No weight there: the scripts of an older main builder; as before.)
bq_beside_main() { local mb=; [ -n "$bw_fit" ] && bq_slot_busy "$1/slot.main" || return 0; read -r mb 2> /dev/null < "$1/slot.main"
  case "$mb" in ''|*[!0-9]*) return 0;; esac; bq_pair "$bw_mb" "$mb"; }
bq_pass() { bq_may_pass "$1" "$2" || return 1; [ -z "$bw_over" ] || echo "$bw_id" > "$1/passed"; }   # (with `fit` held, just before the slot is taken)
bq_unpass() { local id; [ -n "$bw_over" ] || return 0; read -r id 2> /dev/null < "$1/passed" && [ "$id" = "$bw_id" ] && rm -f "$1/passed"; bw_over=; }
bq_old_blind() { local i n; n=$(bq_slots); [ "$n" -gt 1 ] && bq_main_running || return 1; for ((i = 0; i < n - 1; i++)); do bq_slot_busy "$1/slot.$i" || return 1; done; }
# bq_outside: said by a waiting job, once for each: a build in a slot whose scripts know no line at all (its lib-buildslot.sh has no bq_ahead). It takes a slot the
# moment one is free, before everybody here; the folder as it is on disk says whose it is. Nothing is ended.
bq_outside() {
  local p a cwd dir gb REPLY; local -a args
  for p in $bw_out; do
    case " $bw_told " in *" $p "*) continue;; esac
    args=(); { mapfile -d '' -t args < "/proc/$p/cmdline"; } 2> /dev/null; cwd=$(readlink "/proc/$p/cwd" 2> /dev/null) && [ "${#args[@]}" -gt 0 ] || continue
    bw_told="$bw_told $p"
    for a in "${args[@]}"; do
      case "$a" in /*/cargo-q|/*/dev-build.sh) ;; */cargo-q|*/dev-build.sh) a=$cwd/$a;; *) continue;; esac
      dir=$(cd "${a%/*}" 2> /dev/null && pwd -P) && [ -r "$dir/lib-buildslot.sh" ] && ! grep -q '^bq_ahead()' "$dir/lib-buildslot.sh" || break
      bq_weight "$cwd" "${args[@]}"; a=${REPLY#* }; bq_gb "${REPLY%% *}"; gb=$REPLY
      echo "cargo-q: $a ($gb) builds outside the line, with the old scripts in $dir: it waits for nobody. That worktree should use the scripts of today's main." >&2; break
    done
  done
}
# bq_stuck DIR: asked by a waiting job every 10 s: the slice is full, holds almost no file pages, reads them again and again and does less than one core of work.
# Said in one line with the names, at most every 5 minutes. Nothing is ended.
bq_stuck() {
  local dir k v anon=0 file=0 re=0 cpu=0 now dt gb REPLY; dir=$(bq_slice_dir); [ -r "$dir/memory.stat" ] || return 0
  while read -r k v; do case "$k" in anon) anon=$((v / 1048576));; file) file=$((v / 1048576));; workingset_refault_file) re=$v;; esac; done < "$dir/memory.stat"
  while read -r k v; do [ "$k" != user_usec ] || cpu=$v; done 2> /dev/null < "$dir/cpu.stat"
  now=$(bq_now); now=$((now / 1000000))
  if [ -n "${bw_was:-}" ]; then set -- "$1" $bw_was; dt=$((now - $2)); [ "$dt" -gt 0 ] || return 0
    gb=$(((re - $3) * 4096 / 1048576 * 1000 / dt))   # MB/s
    if [ $((file * 20)) -lt "$bw_fit" ] && [ $((anon * 10)) -ge $((bw_fit * 9)) ] && [ "$gb" -ge 300 ] && [ $(((cpu - $4) / dt)) -lt 1000 ] && [ $((now - ${bw_said:-0})) -ge 300000 ]; then
      bw_said=$now; bq_beside "$1"
      echo "cargo-q: the builds here stand still: they hold all their memory, $gb MB/s of the same files is read again and again, and almost no work is done: ${bw_names:-no job in a slot}. Ending one of them lets the other go on." >&2
    fi
  fi
  bw_was="$now $re $cpu"
}
# bq_tests_run PID: called by cargo-q beside `cargo test` (PID): once cargo runs a test program, all is compiled, and the job in the slot weighs little
bq_tests_run() {
  local c e id; [ -n "${BQ_JOB_FILE:-}" ] || return 0
  while kill -0 "$1" 2> /dev/null; do
    for c in $(cat "/proc/$1/task/"*/children 2> /dev/null); do e=$(readlink "/proc/$c/exe" 2> /dev/null) || continue
      # (deps/NAME-HASH; since cargo 1.100 build/CRATE/HASH/out/NAME-HASH, where build scripts are too)
      [[ "$e" =~ /(deps|out)/[^/]+-[0-9a-f]{16}$ ]] && [[ ! "${e##*/}" =~ ^build[-_]script ]] || continue
      read -r _ id _ 2> /dev/null < "$BQ_JOB_FILE" && [ "$id" = "$BQ_JOB_ID" ] && echo "$BQ_MB_TESTS $id tests at work, all is compiled" > "$BQ_JOB_FILE"
      return 0; done
    sleep 2
  done
}
