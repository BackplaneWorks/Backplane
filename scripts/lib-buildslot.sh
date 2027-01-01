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
# The main builder's loop is up (it runs for days, most of the time building nothing: bq_lanes_full).
# Verify the pidfile like main-build.sh so a stale PID never costs a slot.
bq_main_running() {
  local p f=${GPUI_DEV_DIR:-$HOME/.backplane-gpui-dev}/.main-build.pid
  [ -r "$f" ] && read -r p < "$f" && [[ "$p" =~ ^[1-9][0-9]*$ ]] &&
    [ -r "/proc/$p/cmdline" ] && grep -azEq '(^|/)main-build[.]sh$' "/proc/$p/cmdline" 2>/dev/null
}
# bq_main_in DIR: the main builder sits in a slot now ($d/main.slot: "N PID.START", written as it takes slot N; one that a dead builder left does not count)
bq_main_in() {
  local i id REPLY; read -r i id 2> /dev/null < "$1/main.slot" && [ -n "$id" ] || return 1
  kill -0 "${id%%.*}" 2> /dev/null && bq_read_start "${id%%.*}" && [ "$REPLY" = "${id#*.}" ] && bq_slot_busy "$1/slot.$i"
}
# bq_lanes_full DIR N: no build of a lane may start now. One slot is kept for the main builder while it waits (slot.main is held: it is next). While its loop runs
# and it builds nothing, one is kept only from a job that a Boat box could take instead (BQ_OFFLOAD, bo_ready): with no box (BP_NO_BOAT, the boxes paused, no
# money: 94 above) the lanes may have all N. (Dec 27: the loop runs for days; nine builds stood behind one slot while the kept one was empty most of the night.)
# Kept means: lanes hold N - 1 at most, whichever they are. Once main sits in one, the others are the lanes'. (Dec 27: lanes tried only the slots below N - 1, main had
# taken slot 0 because the last one was busy as it came, and for two of its builds slot 1 stood empty with nine builds waiting.) Asked with `fit` held.
bq_lanes_full() {
  local i busy=0 most=$2
  if [ -z "${BQ_MAIN:-}" ]; then
    if bq_slot_busy "$1/slot.main"; then most=$(($2 - 1))
    elif [ "$2" -gt 1 ] && [ -z "${BUILD_SLOTS:-}${BP_ON_BOAT:-}" ] && [ -n "${BQ_OFFLOAD:-}" ] && bo_ready && bq_main_running && ! bq_main_in "$1"; then most=$(($2 - 1)); fi
  fi
  for ((i = 0; i < $2; i++)); do ! bq_slot_busy "$1/slot.$i" || busy=$((busy + 1)); done
  [ "$busy" -ge "$most" ]
}
# Overflow can use Boat immediately when a local slot is reserved for main.
bq_offload_now() { [ "$1" -ge "${BQ_OFFLOAD_AFTER:-${2:-15}}" ] || [ "$(bq_mem_gb)" -lt "${BQ_LOW_GB:-8}" ]; }
# bq_boat: asked once, as a job starts: may it go to a box? A pause of the boxes (bo_paused) says no, but not to a job with no local slot
# (BUILD_SLOTS=0): it has nowhere else to go, so bq_run waits for the pause to end.
bq_boat() { bo_ready || { [ "$(bq_slots)" = 0 ] && bo_able; }; }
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
  [ "${sd_ver:-0}" -ge 254 ] && BQ_SCOPE+=(--expand-environment=no)
  BQ_SCOPE+=(--); }
# bq_run CALLBACK CMD...: run CMD holding a slot, waiting for a free one (CALLBACK, if any, is run once when it has to wait, with the number of local builds ahead of it). `flock -o` closes the lock's descriptor in CMD,
# so nothing CMD leaves running in the background (a sleep, a server) can keep the slot after CMD ends; the flock process itself holds it until CMD exits.
# Waiters take turns, first come first served, one line for each thing waited for: $d/line.<ns>.<pid>.<start> for a local slot, and
# $d/boatline.<ns>.<pid>.<start> for a Boat box. A job takes its tickets when it first has to wait, both under the time it came: the local one unless
# it is Boat-only (BUILD_SLOTS=0), the Boat one once it may offload. Only the oldest live ticket of a line tries, so each slot or box goes to
# the job that has waited longest among those that can use it: a job that cannot offload never holds up the Boat line, nor a Boat-only one the local.
# The tickets go when the command starts (a slot: inside the slot; a box: inside the box lease, and back under the same names if the box could not run it).
# BQ_FAIR=0: no line, take whatever is free (a build a person waits for). The main builder (BQ_MAIN) has its reserved slot and never queues here.
# a ticket names its waiter by pid and start time (<pre>.<ns>.<pid>.<start>): a pid given out again is not the waiter
# Every waiter checks the tickets before its own. Parse in this shell so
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
# bq_ahead DIR LINE [NS] [first]: how many live tickets of LINE are older than NS (none given: all of them), in REPLY; "first" stops at one.
# Only a waiter's own seniors are looked up, and nothing is forked where /proc is.
bq_ahead() {
  local f r t p st n=0
  for f in "$1/$2".*; do
    r=${f##*/"$2".}; t=${r%%.*}; r=${r#*.}; p=${r%%.*}; st=${r#*.}; st=${st%%.*}
    [[ "$t" =~ ^[0-9]+$ ]] || continue   # no ticket at all: the pattern itself
    [ -z "${3:-}" ] || [ "$t" -lt "$3" ] || continue
    if [[ "$p" =~ ^[1-9][0-9]*$ ]] && kill -0 "$p" 2>/dev/null && bq_read_start "$p" && [ "$REPLY" = "$st" ]; then
      n=$((n + 1)); [ -z "${4:-}" ] || break
    else rm -f "$f"; fi
  done
  REPLY=$n
}
. "$(dirname "${BASH_SOURCE[0]}")/lib-buildmem.sh"   # which builds fit in memory side by side
bq_now() { local t; t=$(date +%s%N); case "$t" in *[!0-9]*) t=$(date +%s)000000000;; esac; echo "$t"; }   # (a date without %N)
bq_slot_busy() { [ -e "$1" ] && ! flock -n "$1" true 2>/dev/null; }
bq_run() { local cb=$1 d=${BUILD_LOCK_DIR:-$HOME/.cache/backplane-build.locks} i n mslot rc waited=0 tick=0 fair=${BQ_FAIR:-1} said=-60 me= t= bt= lt= local_ok=1 boat_ok= paused= mine offload_after REPLY
  local bw_fit= bw_mb= bw_name= bw_id= bw_n=0 bw_used=0 bw_more=0 bw_since= bw_forced= bw_names= bw_ids= bw_out= bw_told= bw_over= bw_was= bw_said= short= pass=; shift; mkdir -p "$d"; bq_scope; bq_mem_init "$@"
  [ "$fair" != 0 ] && [ -z "${BQ_MAIN:-}" ] || fair=
  [ "$(bq_slots)" != 0 ] || [ -n "${BQ_MAIN:-}" ] || local_ok=
  local run=("$@")
  while :; do
    # whose turn: mine only when nobody older waits for the same thing (a newcomer is younger than every ticket). Anyone else only waits, cheaply.
    mine=1
    if [ -n "$fair" ]; then
      mine=; pass=
      if [ -n "$local_ok" ]; then bq_ahead "$d" line "$t" first; [ "$REPLY" != 0 ] || mine=local
        [ -n "$mine" ] || [ -z "$bw_fit" ] || ! bq_may_pass "$d" "$t" || { mine=local; pass=1; }; fi
      if [ -n "${BQ_OFFLOAD:-}" ]; then
        if [ -z "$boat_ok" ] && [ $((tick % 5)) = 0 ]; then
          offload_after=15; [ -n "${BUILD_SLOTS:-}${BP_ON_BOAT:-}" ] || ! bq_main_running || offload_after=0
          bq_offload_now "$tick" "$offload_after" && bo_ready && boat_ok=1
          [ -z "$boat_ok" ] || [ -z "$t" ] || { bt=$t; : > "$d/boatline.$bt.$me"; }
        fi
        if [ -n "$boat_ok" ]; then bq_ahead "$d" boatline "$bt" first; [ "$REPLY" != 0 ] || mine="$mine boat"; fi
      fi
      if [ -n "$t" ]; then   # a ticket something swept away comes back under its own name
        [ -z "$local_ok" ] || [ -e "$lt" ] || echo "$bw_mb" > "$lt"
        [ -z "$bt" ] || [ -e "$d/boatline.$bt.$me" ] || : > "$d/boatline.$bt.$me"
      fi
    fi
    n=1; [ -z "$mine" ] || n=$(bq_slots)
    # the main builder reserves slot.main while waiting so lanes cannot starve it, then takes a real slot.$i lock
    # and releases slot.main: kernel flock enforces <= n concurrent builds even against older worktrees (no TOCTOU race)
    if [ -n "${BQ_MAIN:-}" ]; then
      exec 8>>"$d/slot.main"   # (appended to: a second main builder must not empty what the one that waits wrote)
      if flock -n 8; then
        : > "$d/slot.main"; [ -z "$bw_fit" ] || echo "$bw_mb" >&8   # what main waits for: bq_beside_main
        mslot=
        while :; do
          n=$(bq_slots)
          [ "$n" -le 0 ] && break
          # Prefer the reserved slot so a lane can still acquire slot.0.
          bq_room "$d" && for ((i = n - 1; i >= 0; i--)); do
            exec 9>"$d/slot.$i"
            if flock -n 9; then mslot=$i; echo "$i $$.$(bq_start $$)" > "$d/main.slot"; [ -z "$bw_fit" ] || echo "$bw_mb $bw_id $bw_name" > "$d/job.$i"; break; fi
            exec 9>&-
          done
          exec 7>&-
          [ -n "$mslot" ] && break
          if [ "$waited" = 0 ]; then waited=1; [ -n "$cb" ] && "$cb" "$n"; [ -z "$short" ] || echo "cargo-q: $short: waiting (nothing else starts before main)" >&2; fi
          [ -z "$bw_fit" ] || [ $((tick % 10)) != 0 ] || bq_stuck "$d"
          bq_outside
          if [ -n "${BQ_WAIT_MAX:-}" ] && [ "$tick" -ge "$BQ_WAIT_MAX" ]; then exec 8>&-; echo "cargo-q: no build slot for ${BQ_WAIT_MAX}s ($n shared builds running under main): giving up" >&2; return 75; fi
          tick=$((tick + 1)); sleep 1
        done
        if [ -n "$mslot" ]; then
          exec 8>&-
          rc=0; ${BQ_SCOPE[@]+"${BQ_SCOPE[@]}"} "${run[@]}" 9>&- || rc=$?
          [ -z "$bw_fit" ] || bq_unjob "$d/job.$mslot"
          rm -f "$d/main.slot"
          exec 9>&-
        else
          rc=0; ${BQ_SCOPE[@]+"${BQ_SCOPE[@]}"} "${run[@]}" 8>&- || rc=$?
          exec 8>&-
        fi
        return "$rc"
      fi
      exec 8>&-
    fi
    if [ -z "$fair" ] || [ "${mine#local}" != "$mine" ]; then
      # the look (memory, how many slots are lanes') and the slot are one step: `fit` is let go inside the slot, once the job's weight is written there
      bq_room "$d" && ! bq_lanes_full "$d" "$n" && bq_beside_main "$d" && { [ -z "$pass" ] || bq_pass "$d" "$t"; } && for ((i = 0; i < n; i++)); do
        flock -n -E 200 -o "$d/slot.$i" sh -c '[ -z "$2" ] || { echo "$2" > "$1"; export BQ_JOB_FILE="$1" BQ_JOB_ID="$3"; }; flock -u 7 2> /dev/null; exec 7>&-; shift 3; exec "$@"' sh "$d/job.$i" "${bw_fit:+$bw_mb $bw_id $bw_name}" "$bw_id" \
          ${BQ_SCOPE[@]+"${BQ_SCOPE[@]}"} "${run[@]}"; rc=$?
        [ "$rc" -ne 200 ] && { exec 7>&-; [ -z "$bw_fit" ] || bq_unjob "$d/job.$i"; bq_unpass "$d"; bq_untake; return "$rc"; }
      done
      [ -z "$pass" ] || bq_unpass "$d"; exec 7>&-
    fi
    # every lane slot is taken: with BQ_OFFLOAD=1 and bq_offload_now, the same command runs on a Boat box (scripts/lib-boat.sh;
    # the command sees BP_BOAT_IDX and does the run there). 98 = no box could be used (it said why): keep waiting locally, and at the back of the
    # Boat line, so a job no box can take does not hold it up. 200 = the boxes are busy too: look again (the one
    # at the head of the line every second, so a freed box does not stand idle; without a line every few seconds, as every waiter looks).
    if [ -z "$fair" ]; then
      offload_after=15; [ -n "${BUILD_SLOTS:-}${BQ_MAIN:-}${BP_ON_BOAT:-}" ] || ! bq_main_running || offload_after=0
      [ -n "${BQ_OFFLOAD:-}" ] && [ -z "${BQ_MAIN:-}" ] && [ $((tick % 5)) = 0 ] && bq_offload_now "$tick" "$offload_after" && mine=boat
    fi
    if [ "${mine%boat}" != "$mine" ] && bo_ready; then
      BQ_UNTAKE_DIR=$d BQ_UNTAKE_ME=${t:+$me} bo_try "$@"; rc=$?
      case "$rc" in 98) bq_untake; [ -z "$t" ] || bt=$(bq_now); bq_retake;;
        94) bq_untake; [ -n "$local_ok" ] || return 94; BQ_OFFLOAD=; boat_ok=; bt=; bq_retake;;   # (bo_fault said why) only a slot here is left for this job
        200) bq_retake;; *) bq_untake; return "$rc";; esac
    fi
    if [ "$waited" = 0 ]; then waited=1; [ -z "$cb" ] || "$cb" "$(bq_slots)"
      if [ -n "$fair" ]; then
        t=$(bq_now); me=$$.$(bq_start $$); lt=$d/line.$t.$me; [ -z "$boat_ok" ] || bt=$t
        trap "$(printf 'rm -f -- %q/line.*.%s %q/boatline.*.%s' "$d" "$me" "$d" "$me")" EXIT; bq_retake
        # inside the slot, as the command starts: every ticket of this job, whatever its time
        run=(sh -c 'rm -f -- "$1"/line.*."$2" "$1"/boatline.*."$2"; shift 2; exec "$@"' sh "$d" "$me" "$@")
      fi
    fi
    # the boxes are paused and there is no slot here: said once. No box is asked for until bo_ready says so (above).
    if [ -z "$local_ok$paused" ] && [ -n "${BQ_OFFLOAD:-}" ] && bo_paused; then paused=1
      echo "cargo-q: no local build slot, and the build boxes are paused ($(bq_why)): waiting for the pause to end" >&2; fi
    if [ -n "$t" ] && [ -n "$local_ok$bt" ] && [ $((tick - said)) -ge 60 ]; then said=$tick; echo "cargo-q: waiting for $(bq_places) ($((tick / 60)) min so far)${short:+; $short}" >&2; fi
    [ -z "$bw_fit" ] || [ $((tick % 10)) != 0 ] || bq_stuck "$d"
    bq_outside
    # BQ_WAIT_MAX (seconds; the merge gate sets it): a wait that long ends with a line instead of waiting for good
    if [ -n "${BQ_WAIT_MAX:-}" ] && [ "$tick" -ge "$BQ_WAIT_MAX" ]; then
      echo "cargo-q: no build slot for ${BQ_WAIT_MAX}s ($([ -z "$t" ] || [ -z "$local_ok$bt" ] || echo "waiting for $(bq_places); ")$(bq_slots) here$(if [ -z "${BQ_OFFLOAD:-}" ]; then echo ', Boat not usable for this command'; elif bo_paused; then echo ", and the build boxes are paused: $(bq_why)"; else echo ', and no Boat box free'; fi)${short:+; $short}): giving up" >&2; bq_untake; return 75; fi
    tick=$((tick + 1)); sleep 1; done; }
bq_why() { local w; w=$(head -c 270 "$(bo_dir)/boat.pause" 2> /dev/null | head -1); echo "${w:-no reason given}"; }
# bq_room DIR: this job fits beside what runs, and in what the machine has left (short: why not, in words). fd 7 keeps `fit` until it is closed, or until the job is in its slot. (Linux only:
# not every flock of a Mac lets go of a lock by its number, and there a held `fit` would stop everybody. The slots alone keep it to N builds.)
bq_room() { [ -d /proc/self ] || return 0; exec 7> "$1/fit"; flock 7; [ -n "$bw_fit" ] || return 0; bq_beside "$1"; short=; bq_fits "$bw_mb" || { short=$(bq_short); return 1; }; bq_machine; }
bq_unjob() { local id; read -r _ id _ 2> /dev/null < "$1"; [ "$id" != "$bw_id" ] || rm -f "$1"; }   # (only this job's own)
# The three below run inside bq_run and use its variables: this job's tickets removed, put back, and its places said.
bq_untake() { [ -z "$t" ] || rm -f -- "$d"/line.*."$me" "$d"/boatline.*."$me"; }
bq_retake() { [ -n "$t" ] || return 0; [ -z "$local_ok" ] || echo "$bw_mb" > "$lt"; [ -z "$bt" ] || : > "$d/boatline.$bt.$me"; }
bq_places() { local o=; if [ -n "$local_ok" ]; then bq_ahead "$d" line "$t"; o="a build slot: place $((REPLY + 1)) in line"; fi
  if [ -n "$bt" ]; then bq_ahead "$d" boatline "$bt"; o="${o:+$o, }a Boat box: place $((REPLY + 1)) in line"; fi; echo "$o"; }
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
bpt_rm() { local d=${1:-} f=-x
  [ -n "$d" ] || return 0
  if [ -L "$d" ]; then echo "bpt_rm: refusing symlink: $d" >&2; return 1; fi
  [ -e "$d" ] || return 0
  if [ ! -d "$d" ]; then echo "bpt_rm: refusing non-directory: $d" >&2; return 1; fi
  case "$(rm --help 2>&1 || :)" in *--one-file-system*) f=--one-file-system;; esac
  chmod -R u+rwX -- "$d" 2>/dev/null || :
  if ! rm -rf "$f" -- "$d" || [ -e "$d" ]; then echo "bpt_rm: failed to remove $d" >&2; return 1; fi; }
bpt_end() { local t=$1 rc=${2:-0} k=${BPT_KEEP:-5} d i=0
  [ -n "$t" ] && [ -d "$t" ] || return 0
  if [ "$rc" = 0 ]; then bpt_rm "$t" || :; return 0; fi
  : > "$t/.bpt-failed"; echo "tests failed (exit $rc): their temp files are kept in $t" >&2
  for d in $(ls -dt "${BPT_BASE:-$BP_TMP}"/bpt-*/ 2>/dev/null); do d=${d%/}; [ -f "$d/.bpt-failed" ] && [ -O "$d" ] && [ ! -L "$d" ] || continue
    i=$((i + 1)); [ "$i" -gt "$k" ] && { bpt_rm "$d" || :; }; done; return 0; }
