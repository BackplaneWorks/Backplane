#!/bin/bash
# Shared by dev-build.sh and cargo-q: how many heavy cargo builds may run at once on this machine, a slot to hold while one runs, and the compiler cache.
#   . scripts/lib-buildslot.sh; BQ_HELD=1 bq_run [on-wait-callback] COMMAND...   (inside COMMAND: bq_cc; J=$(bq_jobs))
# Slots are flock files in $BUILD_LOCK_DIR (default ~/.cache/backplane-build.locks): a build holds slot.N while its command runs, the next waits for a free one.
# Env: BUILD_SLOTS (fixed count), BUILD_LOCK_DIR, SCCACHE_DIR (default $BP_DATA/sccache: /data/sccache with a data drive), SCCACHE_CACHE_SIZE (default 80G there, else 20G), NO_SCCACHE=1 (no compiler cache).
. "$(dirname "${BASH_SOURCE[0]}")/lib-boat.sh"   # builds on a Boat sandbox when every slot is taken (BQ_OFFLOAD=1 asks for it; BP_NO_BOAT=1 never)
bq_mem_gb() { awk '/^MemAvailable:/ {print int($2 / 1048576)}' /proc/meminfo 2>/dev/null || echo 16; }
# slots: at most 2 concurrent local builds (1 when MemAvailable < 20 GiB or fewer than 20 cores), so heavy rustc compiles never pile up on the desktop.
bq_slots() { [ -n "${BUILD_SLOTS:-}" ] && { echo "$BUILD_SLOTS"; return; }
  local avail c n; avail=$(bq_mem_gb)
  if [ "$avail" -lt 20 ]; then echo 1; return; fi
  c=$(( $(nproc) / 10 )); n=$c; [ "$n" -lt 1 ] && n=1; [ "$n" -gt 2 ] && n=2; echo "$n"; }
# When the main builder is running, keep the last auto-sized slot for it.
# Verify the pidfile like main-build.sh so a stale PID never costs a slot.
bq_main_running() {
  local p f=${GPUI_DEV_DIR:-$HOME/.backplane-gpui-dev}/.main-build.pid
  [ -r "$f" ] && read -r p < "$f" && [[ "$p" =~ ^[1-9][0-9]*$ ]] &&
    [ -r "/proc/$p/cmdline" ] && grep -azEq '(^|/)main-build[.]sh$' "/proc/$p/cmdline" 2>/dev/null
}
# Overflow can use Boat immediately when a local slot is reserved for main.
bq_offload_now() { [ "$1" -ge "${BQ_OFFLOAD_AFTER:-${2:-420}}" ] || [ "$(bq_mem_gb)" -lt "${BQ_LOW_GB:-8}" ]; }
# cargo -j for one build holding a slot: about 2 GB a job from this slot's share of what is free (every slot may fill at once: each sizing itself from all the free memory
# is how three builds asked for 60 GB on a 62 GB machine, Nov 12), a share of the cores, capped at 12 (BQ_MAX_JOBS), at least 1.
# Main takes one of these same slots (below). Its reservation is not an extra build.
bq_jobs() { local n s g c j maxj=${BQ_MAX_JOBS:-12}; n=$(bq_slots); s=$n; [ "$s" -lt 1 ] && s=1
  g=$(( $(bq_mem_gb) / (2 * s) )); c=$(( $(nproc) / s )); j=$g; [ "$c" -lt "$j" ] && j=$c; [ "$j" -gt "$maxj" ] && j=$maxj; [ "$j" -lt 1 ] && j=1; echo "$j"; }
# Minimum available GiB for overlapping the two fast builds. A warm Boat
# has 16 GiB total and runs a single job. Keep cold builds and desktops at 24.
bq_parallel_build_gb() {
  if [ -n "${BQ_SEQ_BUILD_GB:-}" ]; then echo "$BQ_SEQ_BUILD_GB"
  elif [ -n "${BP_ON_BOAT:-}" ] && [ "$1" = fast ] && [ -x "$2/fast/backplane-hub" ] && [ -x "$3/fast/backplane-gpui" ]; then echo 14
  else echo 24; fi
}
# Dynamic slice headroom in MiB (same formula as native/host/src/memscope.rs `slice_limits_for`):
# MemoryHigh = 40% of total RAM (capped so >= 24 GiB stays free on >= 48 GiB machines);
# MemoryMax  = 50% of total RAM (capped so >= 24 GiB stays free on >= 48 GiB machines, >= MemoryHigh).
# Env overrides: BACKPLANE_BUILD_MEM_HIGH_PCT / BACKPLANE_BUILD_MEM_MAX_PCT, BACKPLANE_BUILD_MEM_HIGH_MB / BACKPLANE_BUILD_MEM_MAX_MB.
bq_slice_limits_mb() {
  local tot hi mx cap hp mp
  tot=$(awk '/^MemTotal:/ {print int($2 / 1024)}' /proc/meminfo 2>/dev/null)
  [ -n "$tot" ] && [ "$tot" -gt 0 ] || { echo "0 0"; return; }
  hp=${BACKPLANE_BUILD_MEM_HIGH_PCT:-40}; mp=${BACKPLANE_BUILD_MEM_MAX_PCT:-50}
  hi=$((tot * hp / 100)); mx=$((tot * mp / 100))
  if [ -z "${BACKPLANE_BUILD_MEM_HIGH_PCT:-}" ] && [ -z "${BACKPLANE_BUILD_MEM_MAX_PCT:-}" ] && [ "$tot" -ge 49152 ]; then
    cap=$((tot - 24576))
    [ "$hi" -gt "$cap" ] && hi=$cap
    [ "$mx" -gt "$cap" ] && mx=$cap
  fi
  if [ -n "${BACKPLANE_BUILD_MEM_HIGH_MB:-}" ] && [ "${BACKPLANE_BUILD_MEM_HIGH_MB}" -gt 0 ] 2>/dev/null; then
    hi=$BACKPLANE_BUILD_MEM_HIGH_MB
  fi
  if [ -n "${BACKPLANE_BUILD_MEM_MAX_MB:-}" ] && [ "${BACKPLANE_BUILD_MEM_MAX_MB}" -gt 0 ] 2>/dev/null; then
    mx=$BACKPLANE_BUILD_MEM_MAX_MB
  fi
  [ "$hi" -lt 1 ] && hi=1
  [ "$mx" -lt "$hi" ] && mx=$hi
  echo "$hi $mx"
}
# BQ_SCOPE: a build runs in a transient scope of its own in bpbuild.slice, never in the scope of whoever started it. An agent's build used to run inside the hub's scope
# (the hub, its agents, their builds and tests: 28 GB), so systemd-oomd's pressure kill took the whole hub with it (Nov 12 01:25 and 02:16). Now a build is its own
# candidate: oomd kills the build, the hub's scope (ManagedOOMPreference=avoid, fresh.sh) is picked last. Both the per-build scope and bpbuild.slice itself get
# MemoryHigh/MemoryMax/MemorySwapMax and ManagedOOMMemoryPressure=kill so concurrent builds can never thrash swap or freeze the desktop.
# No user systemd (the Mac, a container), a Boat box (BP_ON_BOAT) or BQ_NO_SCOPE=1: the command runs as it is. A Boat box has user systemd, but it
# runs nothing but builds, and 60% of its memory (9 GB of a 15 GB box) is less than the hub's test build needs: the scope's memory cgroup
# killed rustc there and systemd then sent the rest of the build SIGTERM (exit 143 at about 55 s, Nov 20, bp-build-1 23:21:58).
bq_scope() { BQ_SCOPE=()
  [ -z "${BQ_NO_SCOPE:-}" ] && [ -z "${BP_ON_BOAT:-}" ] && command -v systemd-run > /dev/null 2>&1 && [ -S "${XDG_RUNTIME_DIR:-/nonexistent}/bus" ] || return 0
  local hi mx sd_ver swap_slice=${BQ_SLICE_SWAP_MAX:-512M} swap_scope=${BQ_SWAP_MAX:-512M} sh sm
  read -r hi mx < <(bq_slice_limits_mb)
  sh=${BQ_SLICE_MEM_HIGH:-${hi}M}
  sm=${BQ_SLICE_MEM_MAX:-${mx}M}
  sd_ver=$(systemd-run --version 2>/dev/null | awk 'NR==1{print $2}' | tr -dc '0-9')
  if [ "${hi:-0}" -gt 0 ] && [ "${mx:-0}" -gt 0 ]; then
    if [ "${sd_ver:-0}" -ge 248 ]; then
      systemctl --user set-property --runtime bpbuild.slice "MemoryHigh=${sh}" "MemoryMax=${sm}" "MemorySwapMax=${swap_slice}" ManagedOOMMemoryPressure=kill 2>/dev/null || true
    else
      systemctl --user set-property --runtime bpbuild.slice "MemoryHigh=${sh}" "MemoryMax=${sm}" "MemorySwapMax=${swap_slice}" 2>/dev/null || true
    fi
  fi
  local oom_pref=none
  [ -n "${BQ_MAIN:-}" ] && oom_pref=avoid
  BQ_SCOPE=(systemd-run --user --scope -q --collect --slice=bpbuild.slice -p "MemoryHigh=${BQ_MEM_HIGH:-35%}" -p "MemoryMax=${BQ_MEM_MAX:-45%}" -p "MemorySwapMax=${swap_scope}" -p "ManagedOOMPreference=${oom_pref}")
  [ "${sd_ver:-0}" -ge 248 ] && BQ_SCOPE+=(-p ManagedOOMMemoryPressure=kill)
  BQ_SCOPE+=(--); }
# bq_run CALLBACK CMD...: run CMD holding a slot, waiting for a free one (CALLBACK, if any, is run once when it has to wait, with the number of local builds ahead of it). `flock -o` closes the lock's descriptor in CMD,
# so nothing CMD leaves running in the background (a sleep, a server) can keep the slot after CMD ends; the flock process itself holds it until CMD exits.
# BQ_FAIR (the merge gate, which holds no lock while it waits): waiters take turns, first come first served. Each takes a ticket
# ($d/line.<ns>.<pid>.<start> for local-slot waiters, $d/boatline.<ns>.<pid>.<start> for Boat-only BUILD_SLOTS=0 waiters) when it first
# has to wait; only the oldest live ticket in its queue tries, the others say their place every minute. Separate queues ensure a Boat-only
# waiter (which never takes a local slot) cannot head-of-line block local-slot waiters when local slots are idle, and vice versa.
# A ticket goes when its command starts (a slot: inside the slot; a box: just before it is tried, and back under the same name if every box was busy).
# a ticket names its waiter by pid and start time (<pre>.<ns>.<pid>.<start>): a pid given out again is not the waiter
# Every waiter checks every ticket once a second. Parse in this shell so
# a long queue does not fork several processes per ticket per waiter.
bq_read_start() {
  local stat
  if [ -r "/proc/$1/stat" ]; then
    stat=$(<"/proc/$1/stat") || return 1
    # comm can contain spaces and parentheses. Field 22 is the twentieth
    # after the final ") ". All remaining fields are numbers or the state.
    local -a fields
    IFS=' ' read -r -a fields <<< "${stat##*) }"
    REPLY=${fields[19]:-}
  else
    REPLY=$(ps -o lstart= -p "$1" 2>/dev/null | tr -cd '0-9')
  fi
  [ -n "$REPLY" ]
}
bq_start() { local REPLY; bq_read_start "$1" && echo "$REPLY"; }
bq_line() {
  local d=$1 pre=${2:-line} f p st r REPLY
  for f in "$d"/"$pre".*; do
    [ -e "$f" ] || continue
    r=${f##*/"$pre".}; r=${r#*.}; p=${r%%.*}; st=${r#*.}; st=${st%%.*}
    { [[ "$p" =~ ^[1-9][0-9]*$ ]] && kill -0 "$p" 2>/dev/null &&
      bq_read_start "$p" && [ "$REPLY" = "$st" ]; } || { rm -f "$f"; continue; }
    echo "$f"
  done | sort
}
bq_slot_busy() { [ -e "$1" ] && ! flock -n "$1" true 2>/dev/null; }
bq_run() { local cb=$1 d=${BUILD_LOCK_DIR:-$HOME/.cache/backplane-build.locks} i n sn busy mslot rc waited=0 tick=0 tk= said=-60 pl qpre=line offload_after; shift; mkdir -p "$d"; bq_scope
  [ -z "${BQ_MAIN:-}" ] && [ "$(bq_slots)" = 0 ] && qpre=boatline
  local run=("$@")
  # BQ_FAIR: a newcomer joins its queue at once when someone already waits in it, rather than taking a slot/box from under them
  if [ -n "${BQ_FAIR:-}" ] && [ -n "$(bq_line "$d" "$qpre")" ]; then waited=1; [ -n "$cb" ] && "$cb" "$(bq_slots)"; tk=$d/$qpre.$(date +%s%N).$$.$(bq_start $$); : > "$tk"; trap "$(printf 'rm -f -- %q' "$tk")" EXIT; fi
  while :; do n=$(bq_slots)
    if [ -n "$tk" ]; then                                   # in the line: only its head tries
      [ -e "$tk" ] || : > "$tk"
      pl=$(bq_line "$d" "$qpre" | grep -n -x -F "$tk" | cut -d: -f1)
      if [ "${pl:-1}" != 1 ]; then
        [ $((tick - said)) -lt 60 ] || { echo "cargo-q: waiting for $([ "$qpre" = boatline ] && echo 'a Boat box' || echo 'a build slot or a Boat box'): place $pl in line ($((tick / 60)) min so far)" >&2; said=$tick; }
        if [ -n "${BQ_WAIT_MAX:-}" ] && [ "$tick" -ge "$BQ_WAIT_MAX" ]; then rm -f "$tk"; echo "cargo-q: no build slot for ${BQ_WAIT_MAX}s (place $pl in line): giving up" >&2; return 75; fi
        tick=$((tick + 1)); sleep 1; continue
      fi
      run=(env BQ_TICKET_RM="$tk" sh -c 'rm -f "$BQ_TICKET_RM"; exec "$@"' sh "$@")   # its ticket goes as its command starts
    fi
    # the main builder reserves slot.main while waiting so lanes cannot starve it, then takes a real slot.$i lock
    # and releases slot.main: kernel flock enforces <= n concurrent builds even against older worktrees (no TOCTOU race)
    if [ -n "${BQ_MAIN:-}" ]; then
      exec 8>"$d/slot.main"
      if flock -n 8; then
        mslot=
        while :; do
          n=$(bq_slots)
          [ "$n" -le 0 ] && break
          # Prefer the reserved slot so a lane can still acquire slot.0.
          for ((i = n - 1; i >= 0; i--)); do
            exec 9>"$d/slot.$i"
            if flock -n 9; then mslot=$i; break; fi
            exec 9>&-
          done
          [ -n "$mslot" ] && break
          if [ "$waited" = 0 ]; then waited=1; [ -n "$cb" ] && "$cb" "$n"; fi
          if [ -n "${BQ_WAIT_MAX:-}" ] && [ "$tick" -ge "$BQ_WAIT_MAX" ]; then exec 8>&-; [ -z "$tk" ] || rm -f "$tk"; echo "cargo-q: no build slot for ${BQ_WAIT_MAX}s ($n shared builds running under main): giving up" >&2; return 75; fi
          tick=$((tick + 1)); sleep 1
        done
        [ -z "$tk" ] || rm -f "$tk"
        if [ -n "$mslot" ]; then
          exec 8>&-
          rc=0; ${BQ_SCOPE[@]+"${BQ_SCOPE[@]}"} "${run[@]}" 9>&- || rc=$?
          exec 9>&-
        else
          rc=0; ${BQ_SCOPE[@]+"${BQ_SCOPE[@]}"} "${run[@]}" 8>&- || rc=$?
          exec 8>&-
        fi
        return "$rc"
      fi
      exec 8>&-
    fi
    sn=$n; offload_after=420
    if [ "$n" -gt 1 ] && [ -z "${BUILD_SLOTS:-}${BQ_MAIN:-}${BP_ON_BOAT:-}" ] && bq_main_running; then
      sn=$((n - 1)); offload_after=0
    fi
    if [ -z "${BQ_MAIN:-}" ] && bq_slot_busy "$d/slot.main"; then
      busy=0; for ((i = 0; i < n; i++)); do bq_slot_busy "$d/slot.$i" && busy=$((busy + 1)); done
      [ "$busy" -ge $((n - 1)) ] && sn=0
    fi
    for ((i = 0; i < sn; i++)); do flock -n -E 200 -o "$d/slot.$i" ${BQ_SCOPE[@]+"${BQ_SCOPE[@]}"} "${run[@]}"; rc=$?; [ "$rc" -ne 200 ] && { [ -z "$tk" ] || rm -f "$tk"; return "$rc"; }; done
    # every lane slot is taken: with BQ_OFFLOAD=1 and bq_offload_now, the same command runs on a Boat box (scripts/lib-boat.sh;
    # the command sees BP_BOAT_IDX and does the run there). 98 = no box could be used (it said why): keep waiting locally. 200 = the boxes are busy too: look again every few seconds.
    if [ -n "${BQ_OFFLOAD:-}" ] && [ -z "${BQ_MAIN:-}" ] && [ $((tick % 5)) = 0 ] && bq_offload_now "$tick" "$offload_after" && bo_ready; then
      [ -z "$tk" ] || rm -f "$tk"; bo_try "$@"; rc=$?; case "$rc" in 98|200) [ -z "$tk" ] || : > "$tk";; *) return "$rc";; esac; fi
    if [ "$waited" = 0 ]; then waited=1; [ -n "$cb" ] && "$cb" "$n"
      [ -z "${BQ_FAIR:-}" ] || { tk=$d/$qpre.$(date +%s%N).$$.$(bq_start $$); : > "$tk"; trap "$(printf 'rm -f -- %q' "$tk")" EXIT; }; fi
    # BQ_WAIT_MAX (seconds; the merge gate sets it): a wait that long ends with a line instead of waiting for good
    if [ -n "${BQ_WAIT_MAX:-}" ] && [ "$tick" -ge "$BQ_WAIT_MAX" ]; then [ -z "$tk" ] || rm -f "$tk"; echo "cargo-q: no build slot for ${BQ_WAIT_MAX}s ($n here$([ -n "${BQ_OFFLOAD:-}" ] && echo ', and no Boat box free' || echo ', Boat not usable for this command')): giving up" >&2; return 75; fi
    tick=$((tick + 1)); sleep 1; done; }
# sccache shares compiled dependencies between worktrees (a new lane no longer compiles tokio, naga, zbus... from cold); through sccache-tmp, so the shared server never lives in a test run's TMPDIR.
# Check once per build here (setting BQ_CC_CHECKED=1) so sccache-tmp doesn't fork pgrep/tr/sed on every rustc invocation.
bq_cc() { [ -z "${NO_SCCACHE:-}" ] && [ -z "${RUSTC_WRAPPER:-}" ] && command -v sccache > /dev/null 2>&1 || return 0
  local cc=${BQ_CC_TMP:-${BP_TMP:-$HOME/.cache/bp-tmp}/sccache} p t
  mkdir -p "$cc"
  for p in $(pgrep -x -u "$(id -u)" sccache 2>/dev/null); do
    t=$({ tr '\0' '\n' < "/proc/$p/environ"; } 2>/dev/null | sed -n 's/^TMPDIR=//p')
    [ -n "$t" ] && [ ! -d "$t" ] && TMPDIR=$cc sccache --stop-server > /dev/null 2>&1
  done
  export BQ_CC_TMP=$cc BQ_CC_CHECKED=1 RUSTC_WRAPPER=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/sccache-tmp SCCACHE_DIR=${SCCACHE_DIR:-$BP_DATA/sccache} SCCACHE_CACHE_SIZE=${SCCACHE_CACHE_SIZE:-$([ "$BP_DATA" = "$HOME/.cache" ] && echo 20G || echo 80G)}; }

# A private temp dir for a test run. The tests make dirs under std::env::temp_dir() (bp-<area>-<pid>-<name>) and never remove them; temp_dir() honours TMPDIR, so every run gets its own
# TMPDIR and drops it when it ends. /tmp here is a RAM tmpfs with an inode quota, and leftovers once stopped every agent shell.
#   t=$(bpt_new); TMPDIR=$t cmd; bpt_end "$t" $?
# The base is ~/.cache/bp-tmp/bpt-XXXXXX (disk, not the /tmp RAM tmpfs; short: unix socket paths are limited to ~108 bytes). A run that failed keeps its dir (marked .bpt-failed) as evidence, and only the BPT_KEEP (default 5)
# newest kept dirs survive; a passing or interrupted run removes its own. Only dirs this function made are ever touched; BPT_BASE (default $BP_TMP, ~/.cache/bp-tmp) moves it.
. "$(dirname "${BASH_SOURCE[0]}")/lib-bptmp.sh"
bpt_new() { mkdir -p "${BPT_BASE:-$BP_TMP}"; mktemp -d "${BPT_BASE:-$BP_TMP}/bpt-XXXXXX"; }
bpt_rm() { [ -n "$1" ] && [ -d "$1" ] && [ ! -L "$1" ] || return 0; chmod -R u+rwX "$1" 2>/dev/null; rm -rf --one-file-system "$1"; }
bpt_end() { local t=$1 rc=${2:-0} k=${BPT_KEEP:-5} d i=0
  [ -n "$t" ] && [ -d "$t" ] || return 0
  if [ "$rc" = 0 ]; then bpt_rm "$t"; return 0; fi
  : > "$t/.bpt-failed"; echo "tests failed (exit $rc): their temp files are kept in $t" >&2
  for d in $(ls -dt "${BPT_BASE:-$BP_TMP}"/bpt-*/ 2>/dev/null); do d=${d%/}; [ -f "$d/.bpt-failed" ] && [ -O "$d" ] && [ ! -L "$d" ] || continue
    i=$((i + 1)); [ "$i" -gt "$k" ] && bpt_rm "$d"; done; return 0; }
