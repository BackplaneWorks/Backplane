#!/bin/bash
# Which pool box a Boat job tries first (sourced by scripts/lib-boat.sh; bo_try uses it).
#
# Every box keeps one cargo target directory per crate (~/target/<slug>), and a job is fast only on a box whose directory already holds that
# crate's build of that kind: the hub's Windows check took 11-12 s on a box that had run it and 128-244 s on one that had not, the client's
# tests 32-62 s against 330 s (the merge gate's logs, Dec 18). bo_try used to take the first free box (0, 1, 2, ...), so which box a job got,
# and so whether it compiled everything again, was chance: the six jobs of one gate start in the same instant and race for box 0.
# Now a job has a KEY (what it warms: the crate, the kind of build, the target triple) and tries the boxes in this order:
#   1. the boxes that ran this key before, the latest first (BUILD_LOCK_DIR/boat.N.warm/KEY, touched by bo_warm when a job of that key ran there);
#   2. the others: those warm for the fewest other keys first, and among equals from the key's home box (a checksum of the key, modulo the
#      pool) going round, so keys with no warm box yet do not all start at box 0. Two keys may share a home: the one that loses the lease
#      takes the next box, its marker is written there, and from then on each has its own.
#   Big boxes go before these two for a key with a known need (bo_need: the hub's build, 24 GB): a box with that memory first, one whose memory is not
#   known next, a smaller one last. It is a wish, not a rule: cargo-q compiles the hub with one job on a small box, which works (Dec 25: no compiler
#   killed in 9 runs), and as a rule it left 4 of 11 boxes for most of the merge gates, with everyone behind them in the line waiting too.
# Boxes a job is never sent to (the pool is not uniform: seven boxes of 16 GB and one of 32 GB, Dec 18; the hub's test harness was killed by the
# kernel in 4 of the 6 compiles it began on a 16 GB box, about 300 s each, and each time the gate "failed" with no compiler error):
#   a box marked unfit for this key (BUILD_LOCK_DIR/boat.N.unfit/KEY, bo_unfit): the compiler was killed there building it (cargo-q's exit 95
#      on a box). The marker holds the box's memory then; a box that has since grown (boat.N.mem, written by bo_box) is tried again, and so is
#      any box once the marker is BO_UNFIT_MIN old: a box of that memory passes the same build at other times, and markers that stayed for
#      ever took five of the eleven boxes from the hub's build in one day (Dec 26).
# So the order may be shorter than the pool (its boxes busy: bo_try says "all taken", 200, and the caller waits as before), or empty (every box
# unfit): bo_try then answers 95 at once with the reason, a failure without a result, rather than a wait no box would end.
# Otherwise only the order changes: the same leases (flock), the same pool, the same job on whichever box it gets; a busy box is passed over as before.
# A marker is a hint, never a promise: a box made again from the snapshot is cold whatever its marker says, and the job that finds it so warms it.
# BP_BOAT_AFFINITY=0: the old order (0, 1, 2, ...), and no marker is written.

# bo_key ARGS...: the key of `cargo ARGS` run in $PWD (its own argument list, without the program): <crate dir>.<kind>[.<triple>]
#   kind: build (test, build, bench: full artifacts), check (check, clippy: metadata only), doc, or job (anything else: dev-build.sh)
bo_key() { local root rel k kind=job a prev=
  root=$(git rev-parse --show-toplevel 2> /dev/null) || root=$PWD
  rel=${PWD#"$root"}; rel=${rel#/}; k=${rel//\//-}; k=${k:-root}
  for a in "$@"; do case "$a" in
      --) break;;
      test|t|build|b|bench) [ "$kind" = job ] && kind=build;;
      check|c|clippy) [ "$kind" = job ] && kind=check;;
      doc) [ "$kind" = job ] && kind=doc;;
      --target=*) prev=; k=$k.${a#--target=}; continue;;
    esac
    [ "$prev" = --target ] && k=$k.$a
    prev=$a
  done
  # the kind goes before the triple; only characters a file name may hold
  case "$k" in *.*) k=${k%%.*}.$kind.${k#*.};; *) k=$k.$kind;; esac
  printf '%s\n' "$k" | tr -c 'A-Za-z0-9._\n-' _; }

# bo_need KEY: the memory (GB) a box should have for this job, 0 when any box will do. BP_BOAT_NEED_GB overrides it for every key.
bo_need() { [ -z "${BP_BOAT_NEED_GB:-}" ] || { echo "$BP_BOAT_NEED_GB"; return 0; }
  case "$1" in native-host.build) echo 24;; *) echo 0;; esac; }
# bo_unfit DIR IDX KEY: the compiler was killed on box IDX building KEY (the marker holds the box's memory, "?" when not known)
bo_unfit() { [ -n "${3:-}" ] && [ -n "${2:-}" ] || return 0
  mkdir -p "$1/boat.$2.unfit" 2> /dev/null && { cat "$1/boat.$2.mem" 2> /dev/null || echo '?'; } > "$1/boat.$2.unfit/$3"; rm -f "$1/boat.$2.warm/$3"; return 0; }

# bo_is_unfit DIR IDX KEY MEM: whether it still counts (the box has the memory it had, and the marker is not old). An old one is removed: a
# worktree with an older copy of this file, which knows no age, shares the markers.
BO_UNFIT_MIN=180
bo_is_unfit() { local f=$1/boat.$2.unfit/$3
  [ -e "$f" ] && [ "$(cat "$f" 2> /dev/null)" = "${4:-?}" ] || return 1
  [ -n "$(find "$f" -mmin "-$BO_UNFIT_MIN" 2> /dev/null)" ] || { rm -f "$f"; return 1; }; }

# bo_order DIR N KEY: the box numbers (below N) this job may use, each once, in the order to try them
bo_order() { local d=$1 n=$2 key=$3 i home seen=" " f need m last= late=
  if [ "${BP_BOAT_AFFINITY:-1}" = 0 ] || [ -z "$key" ]; then for ((i = 0; i < n; i++)); do echo "$i"; done; return 0; fi
  # the boxes left out ($seen holds them from the start), and for a key with a need the ones to try late (memory not known) and last (too little)
  need=$(bo_need "$key"); case "$need" in ''|*[!0-9]*) need=0;; esac
  for ((i = 0; i < n; i++)); do m=$(cat "$d/boat.$i.mem" 2> /dev/null); case "$m" in ''|*[!0-9]*) m=;; esac
    if bo_is_unfit "$d" "$i" "$key" "$m"; then seen="$seen$i "; continue; fi
    [ "$need" -gt 0 ] || continue
    if [ -z "$m" ]; then late="$late$i "; elif [ "$m" -lt "$need" ]; then last="$last$i "; fi
  done
  {
  # the warm ones, the latest first (ls -t: by the marker's time; a box number outside the pool is not a box)
  for f in $(ls -t "$d"/boat.*.warm/"$key" 2> /dev/null); do
    i=${f%.warm/*}; i=${i##*/boat.}
    case "$i" in ''|*[!0-9]*) continue;; esac
    [ "$i" -lt "$n" ] || continue
    case "$seen" in *" $i "*) continue;; esac
    seen="$seen$i "; echo "0 0 $i"
  done
  # the others: the boxes warm for the fewest other keys first (a cold job does not take the box another job is fast on while an emptier
  # one is free), and among equals from the key's home box round
  home=$(( $(printf '%s' "$key" | cksum | cut -d' ' -f1) % n ))
  for ((f = 0; f < n; f++)); do i=$(( (home + f) % n ))
    case "$seen" in *" $i "*) continue;; esac
    echo "1 $(ls "$d/boat.$i.warm" 2> /dev/null | wc -l) $f $i"
  done | sort -n -k1,1 -k2,2 -k3,3 | cut -d' ' -f2-
  } | while read -r f i; do i=${i##* }; case " $late" in *" $i "*) echo "1 $i"; continue;; esac; case " $last" in *" $i "*) echo "2 $i";; *) echo "0 $i";; esac; done | sort -s -n -k1,1 | cut -d' ' -f2; }

# bo_warm DIR IDX KEY: a job of KEY ran on box IDX (its target directory there now holds that build)
bo_warm() { [ "${BP_BOAT_AFFINITY:-1}" != 0 ] && [ -n "${3:-}" ] && [ -n "${2:-}" ] || return 0
  mkdir -p "$1/boat.$2.warm" 2> /dev/null && : > "$1/boat.$2.warm/$3"; return 0; }
