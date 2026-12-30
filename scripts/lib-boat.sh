#!/bin/bash
# Builds and tests on a Boat sandbox when the machine's build slots are all taken (sourced by lib-buildslot.sh; used by scripts/cargo-q and scripts/dev-build.sh).
#
# What happens: bq_run (lib-buildslot.sh) finds no free local slot, has queued long enough or is low on memory (bq_offload_now), and runs the same script under a BOAT LEASE (a flock file like a slot,
# BUILD_LOCK_DIR/boat.N, N below BP_BOAT_POOL). The script then
#   1. bo_box   finds or starts pool box bp-build-N (resumes it if stopped; creates it from the snapshot bp-build-base otherwise);
#   2. bo_sync  copies the exact worktree state (tracked and untracked files, committed or not, nothing git ignores) with rsync over `boat ssh`; only changed
#               files travel, and the box deletes what the worktree does not have;
#   3. bo_run   runs the same command there (scripts/cargo-q or scripts/dev-build.sh itself, so the slots, sccache, -j and test TMPDIR rules are the same),
#               streaming its output, with the same exit code;
#   4. bo_pull  copies the artifacts back to the paths a local run would have written, after a sha256 check;
#   5. bo_finish stops the job's leftovers and arms the idle stop.
# From before 2 until 5, bo_keep keeps the box's switch-off time ahead of the job.
# Anything that goes wrong BEFORE the command starts is exit code 98: the caller then waits for a local slot as it always did. BP_NO_BOAT=1 never offloads.
# Secrets: nothing of the person's goes to a box. The box is made from a snapshot taken on a sandbox with no environment (`--no-env`, env bp-build injects nothing),
# the job gets only the variables bo_env allows (build knobs, never a name that looks like a credential), and only `git ls-files` sources are copied (no .git, no home).
# Env: BP_NO_BOAT, BP_BOAT_POOL (boxes, default 11: bp-build-0..10, which exist and keep their disks; a lease past those makes a new box), BP_BOAT_TYPE (small|default|large|xlarge; default large), BP_BOAT_IDLE (seconds idle before the box is stopped, default 300),
#      BP_BOAT_TTL (seconds a box with a job on it has left, renewed all the time, default 3600),
#      BP_BOAT_COOLDOWN (seconds without offloading after boat itself failed, default 300), BP_BOAT_PASS (extra variable names to forward), BP_BOAT_BASE (snapshot name),
#      BP_BOAT_LIST_SECS (seconds one `boat list` may take, default 15), BP_BOAT_LIST_WAITS (the pauses before it is asked again, default "2 4 8"),
#      BP_BOAT_DISK_HIGH / BP_BOAT_DISK_LOW (the disk guard's marks, default 70 / 55 %, scripts/boat-disk.py).
BO_HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
. "$BO_HERE/lib-boat-ssh.sh"   # boat ssh/scp/rsync work under a hardened ~/.ssh/config
# Every place that counts boxes reads this one. Two was the default while eleven boxes stood stopped (Dec 24: 15 land gates in line behind it).
BP_BOAT_POOL=${BP_BOAT_POOL:-11}
. "$BO_HERE/lib-boat-affinity.sh"   # which box a job tries first: the one whose target directory is warm for it
bo_dir() { echo "${BUILD_LOCK_DIR:-$HOME/.cache/backplane-build.locks}"; }
bo_say() { echo "boat: $*" >&2; }
bo_b() { ${BO_LIMIT:+timeout -k 2 "$BO_LIMIT"} boat --no-update "$@"; }   # BO_LIMIT: seconds this call may take
# the python helper for JSON: bo_py CODE ARGS... (stdin is the JSON)
bo_py() { local c=$1; shift; python3 -I -c "$c" "$@"; }

# bo_out: the command's stdout from `boat exec --json` on stdin (one JSON object, or a stream of JSON lines for a longer command)
bo_out() { bo_py 'import sys,json
for l in sys.stdin:
    try: j=json.loads(l)
    except ValueError: continue
    if j.get("type") == "stdout": sys.stdout.write(j.get("data") or "")
    elif "stdout" in j and "type" not in j: sys.stdout.write(j["stdout"] or "")'; }

# Offloading is possible: not switched off, not already on a box, the tools are here (bo_able), boat did not fail a moment ago (bo_paused).
bo_ready() { bo_able && ! bo_paused; }
bo_able() { [ -z "${BP_NO_BOAT:-}" ] && [ -z "${BP_ON_BOAT:-}" ] || return 1
  local c; for c in boat python3 rsync git flock base64 gzip sha256sum; do command -v "$c" > /dev/null 2>&1 || return 1; done; }
bo_paused() { local f; f=$(bo_dir)/boat.pause; [ -f "$f" ] && [ $(( $(date +%s) - $(stat -c %Y "$f" 2>/dev/null || echo 0) )) -lt "${BP_BOAT_COOLDOWN:-300}" ]; }
# bo_down WHY: Boat itself failed (no list, no new box): nobody offloads for a while. One box that failed is bo_fault's.
# WHY is kept in the mark, for whoever looks later; what counts is the mark's age (bo_ready). The mark is boat.pause; boat.down is that of
# older scripts, which old worktrees still run and where one bad box may pause everybody: it is neither read nor written, so they pause only each other.
bo_down() { mkdir -p "$(bo_dir)"; echo "$*" > "$(bo_dir)/boat.pause"; bo_say "$*; building locally (no offload for ${BP_BOAT_COOLDOWN:-300}s)"; }
# bo_fault IDX WHY: this box failed the job (it did not start, its copy failed, the connection was lost). It alone is left out for BP_BOAT_COOLDOWN
# seconds, and 201 tells bo_try "not this box": the job goes to the next one. (Dec 25: one dead box paused the pool for 5 minutes, 7 boxes idle and
# 43 jobs waiting.) One job marks at most two boxes (BP_BOAT_BAD: those it has marked, from bo_try). A third is not marked, and 94 ends the job's
# offloading: the fault is then probably on this side. (Dec 26: ssh here refused its own config, and one job marked seven good boxes.)
# BO_WHY: the copy's own error, where there is one (bo_sync).
bo_fault() { local b n=0; for b in ${BP_BOAT_BAD:-}; do [ "$b" = "$1" ] || n=$((n + 1)); done
  if [ "$n" -ge 2 ]; then
    bo_say "$2: the third box that fails for this job, after bp-build-${BP_BOAT_BAD// / and bp-build-}. The fault is probably on this side, not the boxes'${BO_WHY:+: $BO_WHY}. No more boxes are tried or left out"; return 94; fi
  mkdir -p "$(bo_dir)"; : > "$(bo_dir)/boat.$1.down"; bo_say "$2; bp-build-$1 is left out for ${BP_BOAT_COOLDOWN:-300}s, trying another box"; return 201; }
bo_faulty() { local f; f=$(bo_dir)/boat.$1.down; [ -f "$f" ] && [ $(( $(date +%s) - $(stat -c %Y "$f" 2>/dev/null || echo 0) )) -lt "${BP_BOAT_COOLDOWN:-300}" ]; }

# bo_try CMD...: run CMD under the first free boat lease (BP_BOAT_IDX=N in its environment). 200 = every lease is taken (or CMD said "not this box": 200 too, and the next one is tried); 98 = CMD said the box was unavailable; 95 = no box of the pool can hold this job; 94 = three boxes failed for it (bo_fault), or there is no money (bo_money).
# BO_BAD: the boxes this job has marked, kept from call to call.
bo_try() { local d n=${BP_BOAT_POOL:-2} i rc key well=; d=$(bo_dir); mkdir -p "$d"
  key=$(bo_key "${@:2}")   # the boxes in the order of lib-boat-affinity.sh: warm for this job first, then from its home box round
  # no box of the pool may run this job (each is marked unfit for it: the compiler was killed there): 95 at once, a failure with its reason,
  # rather than "all taken" and a wait that no box would ever end
  if [ "$n" -gt 0 ] && [ -z "$(bo_order "$d" "$n" "$key")" ]; then bo_say "no box of the pool ($n) can run this job ($key): the compiler was killed on each (BUILD_LOCK_DIR/boat.N.unfit/$key); failed without a result (a larger box: BP_BOAT_TYPE, scripts/boat-pool.sh)"; return 95; fi
  for i in $(bo_order "$d" "$n" "$key"); do bo_faulty "$i" && continue; well=1
    if [ -n "${BQ_UNTAKE_ME:-}" ]; then
      flock -n -E 200 -o "$d/boat.$i" sh -c 'rm -f -- "$1"/line.*."$2" "$1"/boatline.*."$2"; shift 2; exec env "$@"' sh "$BQ_UNTAKE_DIR" "$BQ_UNTAKE_ME" BP_BOAT_IDX=$i BP_BOAT_KEY="$key" BP_BOAT_BAD="${BO_BAD:-}" "$@"
    else
      flock -n -E 200 -o "$d/boat.$i" env BP_BOAT_IDX=$i BP_BOAT_KEY="$key" BP_BOAT_BAD="${BO_BAD:-}" "$@"
    fi; rc=$?
    case "$rc" in 200) ;; 201) case " ${BO_BAD:-} " in *" $i "*) ;; *) BO_BAD=${BO_BAD:+$BO_BAD }$i;; esac;; *) return "$rc";; esac; done
  [ -n "$well" ] || { bo_down "every box this job may use failed a moment ago"; return 98; }   # not one box's fault then
  return 200; }

# bo_why: the first line of an error on stdin, short, without mail addresses or anything long enough to be a token or an account's id
bo_why() { bo_py 'import sys,re
s=next((l.strip() for l in sys.stdin.buffer.read(65536).decode("utf-8","replace").splitlines() if l.strip()), "")
s=re.sub(r"[^\x20-\x7e]+", " ", re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", s))
s=re.sub(r"(?i)\b(bearer|token|key|secret|password|authorization|cookie)\b([\s:=\"]+)(?!(?:is|was|has|not|expired|invalid|missing)\b)\S+", r"\1\2...", re.sub(r"\S+@\S+", "...", s))
print(re.sub(r"[A-Za-z0-9_+/=.-]{24,}|\b(?=\w*\d)\w{12,}", "...", s)[:200])'; }

# bo_list NAME: "ID STATE" of box NAME (" none": there is no such box), then "mem N GB" of every pool box. One failed list was
# enough to pause the pool for 5 minutes, so it is asked again after 2, 4 and 8 s, each time for at most 15 s. 1: four did not answer, 14 to 74 s in all (82 when each ignores the signal), and the reason is what is printed.
bo_list() { local ef out rec why rc p secs=${BP_BOAT_LIST_SECS:-15}
  ef=$(mktemp "${BP_TMP:-${TMPDIR:-/tmp}}/bo-err.XXXXXX") || ef=/dev/null
  for p in ${BP_BOAT_LIST_WAITS-2 4 8} last; do
    out=$(BO_LIMIT=$secs bo_b list --all --json 2> "$ef" < /dev/null); rc=$?
    rec=$(printf '%s' "$out" | bo_py 'import sys,json
n=sys.argv[1]
try: a=json.load(sys.stdin)["sandboxes"]; s=[x for x in a if x.get("name")==n and x.get("state") not in ("deleted","deleting")]
except Exception: sys.exit(1)
s.sort(key=lambda x: x["state"] in ("stopped", "archived"))   # a running box before a stopped one (`list` without --all leaves the stopped ones out)
print(*(s[0]["id"], s[0]["state"]) if s else ("", "none"))
# then the memory of every pool box, "mem N GB" (a running one before a stopped one of the same name), for lib-boat-affinity.sh
import re
m={}
for x in sorted(a, key=lambda x: x.get("state") in ("stopped", "archived"), reverse=True):
    k=re.fullmatch(r"bp-build-(\d+)", x.get("name") or "")
    if k and x.get("state") not in ("deleted","deleting") and x.get("memoryGB"): m[k.group(1)]=int(x["memoryGB"])
for k in m: print("mem", k, m[k])' "$1") && { [ "$ef" = /dev/null ] || rm -f "$ef"; printf '%s\n' "$rec"; return 0; }
    case "$rc" in 124|137) why="no answer in $secs s";; *) why=$(bo_why < "$ef"); why=${why:-an answer that is not a list, ${#out} characters}; why="exit $rc: $why";; esac
    [ "$p" = last ] && break
    bo_say "cannot list sandboxes ($why): asking again in $p s"; sleep "$p"
  done; [ "$ef" = /dev/null ] || rm -f "$ef"
  echo "cannot list sandboxes ($why)"; return 1; }

# bo_money TEXT: Boat's refusal TEXT says that the plan and the wallet are empty ("billing_required", status 402). Said in words, once: no box is at fault.
bo_money() { grep -qiE 'billing_required|"status": *402|wallet is empty|dashboard\?tab=billing' <<< "$1" || return 1
  bo_say "no money: Boat starts no box, because the plan's included time is used up and the wallet is empty (billing_required). The boxes are not at fault: none is left out and no other one is tried. Somebody has to add money, or the plan's next period has to begin: https://boat.dev/dashboard?tab=billing"; }
# bo_box IDX: print the id of pool box bp-build-IDX, running (started, resumed or created from the snapshot). 1: this box cannot be had; 2: Boat itself
# failed, and the reason is what is printed, for bo_down; 3: there is no money for a start (bo_money said so): the caller ends the offloading with 94, as bo_fault does.
bo_box() { local i=$1 name=bp-build-$1 rec id st n=0 j mem out tried=
  while [ "$n" -lt 40 ]; do
    rec=$(bo_list "$name") || { echo "$rec"; return 2; }
    # the pool's memory, for the jobs that need a large box (lib-boat-affinity.sh bo_order): written when it is new or has changed
    while read -r j id mem; do [ "$j" = mem ] || continue; [ "$(cat "$(bo_dir)/boat.$id.mem" 2> /dev/null)" = "$mem" ] || echo "$mem" > "$(bo_dir)/boat.$id.mem"; done <<< "$rec"
    rec=${rec%%$'\n'*}; id=${rec% *}; st=${rec##* }
    case "$st" in
      ready|idle|running|provisioned) echo "$id"; return 0;;
      stopped|archived) bo_say "resuming $name ($id)"; out=$(bo_b resume "$id" 2>&1) || { bo_money "$out" && return 3; bo_say "resume of $id failed"; return 1; };;
      error) [ -z "$tried" ] || { bo_say "$name ($id) is in error"; return 1; }   # its machine died: Boat's own advice is a resume, once
             tried=1; bo_say "$name ($id) is in error: resuming it"; out=$(bo_b resume "$id" 2>&1) || { bo_money "$out" && return 3; bo_say "resume of $id failed"; return 1; };;
      none) bo_say "creating $name from the snapshot ${BP_BOAT_BASE:-bp-build-base}"
            j=$(bo_b new --from "${BP_BOAT_BASE:-bp-build-base}" --name "$name" --environment bp-build --no-env --type "${BP_BOAT_TYPE:-large}" --ttl 1800 --json 2>&1 | tail -1)
            case "$j" in *'"ready"'*) ;; *) bo_money "$j" && return 3; j="cannot create $name: $(bo_why <<< "$j")"; bo_say "$j"; echo "$j"; return 2;; esac;;   # never asked again: that could be a second paid box
      *) sleep 3;;
    esac
    n=$((n + 1)); [ "$st" = stopped ] && [ "$n" -ge 2 ] && sleep 1
  done; bo_say "$name never became ready"; return 1; }

# The names a job may carry to the box: build knobs. Never a name that looks like a credential, whatever BP_BOAT_PASS says.
bo_env() { local v; for v in $(compgen -e); do
    case "$v" in
      *TOKEN*|*KEY*|*SECRET*|*PASS*|*CRED*|*AUTH*|*COOKIE*|*SESSION*) continue;;
      RUST_BACKTRACE|RUST_LOG|RUST_TEST_THREADS|RUSTFLAGS|RUSTDOCFLAGS|CARGO_INCREMENTAL|CARGO_TERM_*|CARGO_PROFILE_*|CARGO_BUILD_JOBS|BACKPLANE_COMMIT|PROFILE|GPUI_FEATURES|NO_SCCACHE|JOBS|BQ_SEQ_BUILD_GB|BP_TEST_*|BPT_KEEP) ;;
      *) case " ${BP_BOAT_PASS:-} " in *" $v "*) ;; *) continue;; esac;;
    esac
    printf 'export %s=%q\n' "$v" "${!v}"
  done; }

# bo_sync ID ROOT JOB: the worktree at ROOT, exactly, in ~/ws/src on the box (prune + throttled disk guard in one exec round-trip)
# BP_BOAT_COPY_QUIET (default 300): the seconds the copy may stand still before the box counts as failed.
# When the copy fails, BO_WHY is the first line of its error, fit to be said (bo_why).
bo_sync() { local id=$1 root=$2 job=$3 lf rc=0 out every=${BP_BOAT_GUARD_EVERY:-300}; BO_WHY=
  lf=$(mktemp "${BP_TMP:-${TMPDIR:-/tmp}}/bo-list.XXXXXX") || return 1
  # --cached includes unstaged deletions. Subtract the R records before
  # sending either list, even when the whole parent directory disappeared.
  (set -o pipefail
   git -C "$root" ls-files -zt --cached --deleted --others --exclude-standard |
     python3 -IS -c 'import sys
rows = sys.stdin.buffer.read().split(b"\0")
deleted = {r[2:] for r in rows if r.startswith(b"R ")}
sys.stdout.buffer.writelines(r[2:]+b"\0" for r in rows if r and r[2:] not in deleted)' > "$lf"
  ) || { rm -f "$lf"; return 1; }
  # --timeout: seconds without a byte either way, not the length of the copy. rsync's own keep-alives go out at half of it, between files.
  rsync -dlp --checksum --no-times --timeout="${BP_BOAT_COPY_QUIET:-300}" --from0 --files-from="$lf" -e "$BO_HERE/boat-ssh.sh" "$root/" "$id:/home/user/ws/src/" > /dev/null 2> "$lf.err" || rc=$?
  cat "$lf.err" >&2; [ "$rc" = 0 ] || BO_WHY=$(bo_why < "$lf.err"); rm -f "$lf.err"
  if [ "$rc" = 0 ]; then
    local cmd="mkdir -p ~/.bpjobs/$job && echo $(gzip -c "$lf" | base64 -w0) | base64 -d | gunzip > ~/.bpjobs/$job/list && python3 -IS ~/ws/src/scripts/boat-prune.py ~/ws/src ~/.bpjobs/$job/list"
    cmd="$cmd && { now=\$(date +%s); last=\$(cat ~/.bpjobs/.guard-ts 2>/dev/null || echo 0); if [ \$((now - last)) -ge $every ]; then echo \$now > ~/.bpjobs/.guard-ts; python3 -I ~/ws/src/scripts/boat-disk.py guard --high ${BP_BOAT_DISK_HIGH:-70} --low ${BP_BOAT_DISK_LOW:-55} || true; fi; }"
    out=$(bo_b exec "$id" --json --timeout 900 "$cmd" 2>/dev/null) || rc=$?
    if [ "$rc" = 0 ]; then
      out=$(printf '%s\n' "$out" | bo_out | grep '^boat-disk: ' || true)
      if [ -n "$out" ]; then
        printf '%s\n' "$out" | sed "s/^/$(date +%T) $id /" >> "$(bo_dir)/boat.log"
        printf '%s\n' "$out" | head -1 | sed 's/^boat-disk: //' | while read -r l; do bo_say "disk on $id: $l"; done
      fi
    fi
  fi
  rm -f "$lf"; return "$rc"; }

# bo_guard ID: before the job, keep the box's disk from filling (scripts/boat-disk.py: stale incremental state >1d always goes, and over BP_BOAT_DISK_HIGH % (70) the oldest build output goes until under BP_BOAT_DISK_LOW % (55));
# what it removed goes to BUILD_LOCK_DIR/boat.log and stderr. A guard that fails does not stop the job.
bo_guard() { local id=$1 out
  out=$(bo_b exec "$id" --json --timeout 900 "python3 -I ~/ws/src/scripts/boat-disk.py guard --high ${BP_BOAT_DISK_HIGH:-70} --low ${BP_BOAT_DISK_LOW:-55}" 2>/dev/null | bo_out)
  [ -n "$out" ] || return 0
  printf '%s\n' "$out" | sed "s/^/$(date +%T) $id /" >> "$(bo_dir)/boat.log"
  printf '%s\n' "$out" | head -1 | sed 's/^boat-disk: //' | while read -r l; do bo_say "disk on $id: $l"; done; }

# bo_run ID JOB CWD BODY: write the job script (the allowed env, cd CWD, BODY) to the box and run it; stdout and stderr are the command's, the exit code is its own
bo_run() { local id=$1 job=$2 cwd=$3 body=$4 s
  s=$({ echo '#!/bin/bash'; echo 'export PATH="$HOME/.cargo/bin:/usr/local/cargo/bin:$HOME/.bun/bin:/usr/local/bin:$PATH" BP_NO_BOAT=1 BP_ON_BOAT=1 BP_JOB=$HOME/.bpjobs/'"$job"
             bo_env
             # agent CLIs a job installed in the home go (scripts/boat-agents-clean.sh; Boat's own stay, warned about): one that cannot go makes the box unusable (98)
             echo '[ ! -f ~/ws/src/scripts/boat-agents-clean.sh ] || BP_BOX_CLEAN=1 bash ~/ws/src/scripts/boat-agents-clean.sh || exit 98'
             printf 'cd ~/ws/src/%q || exit 96\n' "$cwd"; printf '%s\n' "$body"; })
  # Stage the script in the detached command itself. Keep run.sh for diagnostics
  # and exec bash so cancellation and the command exit status still reach boat-run.
  local encoded
  encoded=$(printf '%s\n' "$s" | base64 -w0) || return 98
  python3 -I "$BO_HERE/boat-run.py" "$id" "echo $encoded | base64 -d > ~/.bpjobs/$job/run.sh || exit 98; exec bash ~/.bpjobs/$job/run.sh" & BO_PID=$!
  trap 'kill -TERM "$BO_PID" 2>/dev/null; wait "$BO_PID" 2>/dev/null; exit 143' TERM HUP; trap 'kill -INT "$BO_PID" 2>/dev/null; wait "$BO_PID" 2>/dev/null; exit 130' INT
  wait "$BO_PID"; local rc=$?; trap - TERM HUP INT; [ "$rc" = 97 ] && { bo_say "lost the connection to $id"; return 98; }; return "$rc"; }

# bo_back ARGS...: rsync ARGS, from a box to here. BP_BOAT_COPY_QUIET (default 300) seconds without a byte, however long the copy takes, end it: it is
# tried once more, then it has failed (30). rsync gives a file its name only when it is whole, so what a broken copy leaves is never half a file.
bo_back() { local n=${BP_BOAT_COPY_QUIET:-300} k rc mark; mark=$(mktemp "${BP_TMP:-${TMPDIR:-/tmp}}/bo-line.XXXXXX") || return 99
  for k in 1 2; do rc=0; : > "$mark"; BP_BOAT_LINE_MARK=$mark rsync --timeout="$n" -e "$BO_HERE/boat-ssh.sh" "$@" || rc=$?
    [ "$rc" = 30 ] || { [ "$rc" != 0 ] && [ -s "$mark" ]; } || { rm -f "$mark"; return "$rc"; }
    if [ "$k" = 1 ]; then bo_say "the copy back stood still for $n s: trying it once more"; else bo_say "the copy back stood still for $n s again: it failed"; fi 2>&"${BO_SAY_FD:-2}"
  done; rm -f "$mark"; return 30; }
# bo_pull ID JOB REMOTEBASE LOCALBASE [BASIS]: the files listed in the job's `artifacts` (paths relative to REMOTEBASE), verified against the job's `sha256`, into LOCALBASE
bo_pull() { local id=$1 job=$2 rb=$3 lb=$4 lf sf rc=0
  lf=$(mktemp "${BP_TMP:-${TMPDIR:-/tmp}}/bo-art.XXXXXX") || return 99
  sf=$(mktemp "${BP_TMP:-${TMPDIR:-/tmp}}/bo-sha.XXXXXX") || { rm -f "$lf"; return 99; }
  # One exec. A slash alone cannot be a relative artifact name. Require both
  # delimiters so a missing or truncated response cannot look like an empty build.
  local out
  if ! out=$(bo_b exec "$id" --json --timeout 60 "cd ~/.bpjobs/$job && cat artifacts && echo / && cat sha256 && echo /") ||
     ! printf '%s\n' "$out" | bo_out | bo_py 'import re, sys
parts = sys.stdin.buffer.read().split(b"/\n")
if len(parts) != 3: sys.exit(1)
files, hashes, end = parts
names = files.splitlines()
if end or any(not p or p.startswith(b"/") or b".." in p.split(b"/") for p in names):
    sys.exit(1)
lines = hashes.splitlines()
if len(names) != len(lines) or any(not re.fullmatch(b"[0-9a-f]{64}  ", h[:66]) or h[66:] != p for h,p in zip(lines,names)):
    sys.exit(1)
open(sys.argv[1], "wb").write(files)
open(sys.argv[2], "wb").write(hashes)' "$lf" "$sf"; then
    bo_say "could not verify artifact manifest"; rm -f "$lf" "$sf"; return 99
  fi
  [ -s "$lf" ] || { rm -f "$lf" "$sf"; return 0; }
  mkdir -p "$lb"
  local -a delta=()
  if [ -n "${5:-}" ] && [ -d "$5" ]; then
    delta=(--checksum --copy-dest="$(cd "$5" && pwd -P)")
  fi
  bo_back -rlp "${delta[@]}" --no-times --files-from="$lf" "$id:$rb/" "$lb/" > /dev/null || rc=$?
  # the artifact is hashed again here: what was built on the box is what is on this disk
  [ "$rc" = 0 ] && { (cd "$lb" && sha256sum -c --quiet "$sf" > /dev/null) || { bo_say "an artifact does not match the hash computed on the box"; rc=99; }; }
  rm -f "$lf" "$sf"; return "$rc"; }

# bo_keep IDX ID JOB: before the copy: the box stays on while this job has it. Its time is set now and again every sixth of it, for as long as the
# job runs, so no length is assumed. (Dec 26: only bo_finish set a time, 15 minutes, and the next job on the box was cut off by it.)
# BUILD_LOCK_DIR/boat.N.job names the job the box is kept for; its lock is held while a time is being set, so no late renewal follows bo_finish's.
bo_keep() { local d; d=$(bo_dir); mkdir -p "$d"
  ( flock 8; echo "$3" > "$d/boat.$1.job" ) 8>> "$d/boat.$1.job"
  bo_renew "$1" "$2" "$3" || bo_say "could not set the switch-off time of $2; trying again while the job runs"
  ( setsid bash -c '. "$0/lib-boat.sh"; bo_keeper "$@"' "$BO_HERE" "$1" "$2" "$3" "$$" > /dev/null 2>&1 < /dev/null 9>&- & ) 2> /dev/null; }
bo_kept() { [ "$(cat "$(bo_dir)/boat.$1.job" 2> /dev/null)" = "$2" ]; }   # IDX JOB: the box is still kept for this job
bo_renew() { ( flock 8; ! bo_kept "$1" "$3" || timeout 60 boat --no-update extend "$2" --ttl "${BP_BOAT_TTL:-3600}" > /dev/null 2>&1 8>&- ) 8>> "$(bo_dir)/boat.$1.job"; }
# bo_keeper IDX ID JOB PID: bo_keep's background half. It ends when bo_finish has run, and runs it itself when the job went without (^C, killed).
bo_keeper() { local d every=$(( ${BP_BOAT_TTL:-3600} / 6 )) next; d=$(bo_dir); next=$(( $(date +%s) + every ))
  while sleep $(( every < 5 ? 1 : 5 )); do
    bo_kept "$1" "$3" || return 0
    if ! kill -0 "$4" 2> /dev/null || flock -n "$d/boat.$1" true; then bo_finish "$1" "$2" "$3"; return 0; fi
    [ "$(date +%s)" -ge "$next" ] || continue
    if bo_renew "$1" "$2" "$3"; then next=$(( $(date +%s) + every )); else next=$(( $(date +%s) + (every < 30 ? every : 30) )); fi
  done; }

# bo_short IDX ID TTL: bo_finish's last step: the box has TTL seconds left, unless a next job has it. That job says so in boat.N.job (bo_keep); a lease
# that is only held says nothing yet: a reaper or a waiting job looks at it for a moment, or a job has it that will end before it has begun. (Dec 26: one
# held lease was taken for the next job, and an idle box stayed on for an hour.) So it is tried again for BP_BOAT_SHORT_TRY (300) seconds. The time is
# set under the lease, so no job can begin meanwhile.
bo_short() { local d end rc why; d=$(bo_dir); end=$(( $(date +%s) + ${BP_BOAT_SHORT_TRY:-300} ))
  flock "$d/boat.$1.job" true   # a renewal under way ends first
  while [ ! -s "$d/boat.$1.job" ]; do
    rc=0; ( flock -n 9 || exit 3; [ ! -s "$d/boat.$1.job" ] || exit 0; timeout 60 boat --no-update extend "$2" --ttl "$3" > /dev/null 2>&1 9>&- || exit 4 ) 9> "$d/boat.$1" || rc=$?
    case "$rc" in
      0) return 0;;
      3) why="its lease was held";;
      *) why="Boat did not take it"
         case "$(timeout 30 boat --no-update info "$2" --json 2> /dev/null | tr -d ' ')" in *'"state":"stopped"'*|*'"state":"archived"'*|*'"code":"not_found"'*) return 0;; esac;;   # off already
    esac
    [ "$(date +%s)" -lt "$end" ] || { echo "$(date +%T) bp-build-$1 ($2): could not set its short time ($why): left to the reaper" >> "$d/boat.log"; return 1; }
    sleep 5
  done; }

# bo_finish IDX ID JOB: after a job, however it ended (async cleanup/report/extend/reap so the caller returns immediately; fd 9 closed so the lease is never held)
# The short time is set under the box's lease: when the next job has it already, the time is that job's (bo_keep) and stays.
bo_finish() { local i=$1 id=$2 job=$3 d ttl=$(( ${BP_BOAT_IDLE:-300} + 600 )); d=$(bo_dir)
  date +%s > "$d/boat.$i.last"; ! bo_kept "$i" "$job" || : > "$d/boat.$i.job"
  ( setsid bash -c '
      d=$1 i=$2 id=$3 job=$4 ttl=$5 here=$6; . "$here/lib-boat.sh"
      if [ -n "$id" ]; then
        tmp="$d/boat.$i.disk.tmp.$$"
        timeout 330 boat --no-update exec "$id" --json --timeout 300 "rm -rf ~/.bpjobs/$job; python3 -I ~/ws/src/scripts/boat-disk.py report" 2>/dev/null \
          | python3 -I -c "import sys,json
for l in sys.stdin:
    try: j=json.loads(l)
    except ValueError: continue
    if j.get(\"type\") == \"stdout\": sys.stdout.write(j.get(\"data\") or \"\")
    elif \"stdout\" in j and \"type\" not in j: sys.stdout.write(j[\"stdout\"] or \"\")" \
          | tail -1 > "$tmp" && [ -s "$tmp" ] && mv -f "$tmp" "$d/boat.$i.disk"
        rm -f "$tmp"
        bo_short "$i" "$id" "$ttl"
      fi
      "$here/boat-pool.sh" reap > /dev/null 2>&1
    ' _ "$d" "$i" "$id" "$job" "$ttl" "$BO_HERE" > /dev/null 2>&1 < /dev/null 9>&- & ) 2> /dev/null; }

# ---- scripts/cargo-q on a box ------------------------------------------------------------------------------------------------------------------------------------
# bo_cargo_ok ARGS...: the cargo command can run on a box and give the same result: a command that builds or tests, with no path that only this machine has
bo_cargo_ok() { local root a
  case "${1:-}" in test|build|check|clippy|doc|bench|t|b|c) ;; *) return 1;; esac
  root=$(git rev-parse --show-toplevel 2> /dev/null) || return 1; case "$PWD/" in "$root"/*) ;; *) return 1;; esac
  for a in "$@"; do case "$a" in
    --no-run|--target-dir|--target-dir=*|--out-dir|--out-dir=*|--message-format|--message-format=*|--artifact-dir|--artifact-dir=*|--config|--config=*|--manifest-path|--manifest-path=*|-Z*) return 1;;
    /*) case "$a" in "$root"/*) ;; *) return 1;; esac;; esac; done
  return 0; }
# bo_cargo ARGS...: run `scripts/cargo-q ARGS` on box BP_BOAT_IDX, in the same directory of the same worktree. Returns the command's exit code, 98 when Boat could not be used, or what bo_fault says when this box could not.
bo_cargo() { local i=${BP_BOAT_IDX} id job root rel slug body rc lt tdir args=() a build=
  root=$(git rev-parse --show-toplevel) || return 98; rel=${PWD#"$root"}; rel=${rel#/}; slug=${rel//\//-}; slug=${slug:-root}
  job="$(date +%s)-$$"; unset BP_BOAT_IDX
  id=$(bo_box "$i"); rc=$?
  case "$rc" in 0) ;; 2) bo_down "no box${id:+: $id}"; return 98;; 3) return 94;; *) bo_fault "$i" "bp-build-$i cannot be used"; return;; esac
  bo_say "all build slots are busy: cargo $1 runs on Boat bp-build-$i ($id) in $rel"
  bo_keep "$i" "$id" "$job"
  bo_sync "$id" "$root" "$job" || { bo_fault "$i" "could not copy the worktree to $id"; rc=$?; bo_finish "$i" "$id" "$job"; return "$rc"; }
  for a in "$@"; do [ "$a" = --offline ] || args+=("$a"); done          # the box has the network and no registry mirror
  [ "$1" = build ] || [ "$1" = b ] && build=1
  [ -n "$build" ] && args+=(--message-format=json-render-diagnostics)
  body="export CARGO_TARGET_DIR=\$HOME/target/$slug; T=\$CARGO_TARGET_DIR"
  if [ -n "$build" ]; then body+=$'\n'"bash ~/ws/src/scripts/cargo-q $(printf '%q ' "${args[@]}") > \$BP_JOB/msgs; rc=\$?"$'\n'"[ \$rc = 0 ] && python3 -I ~/ws/src/scripts/boat-artifacts.py \$BP_JOB/msgs \$T \$BP_JOB/artifacts \$BP_JOB/sha256"$'\n''exit $rc'
  else body+=$'\n'"exec bash ~/ws/src/scripts/cargo-q $(printf '%q ' "${args[@]}")"; fi
  bo_run "$id" "$job" "$rel" "$body"; rc=$?
  if [ "$rc" = 98 ]; then bo_fault "$i" "the run did not start, or was lost, on $id"; rc=$?; bo_finish "$i" "$id" "$job"; return "$rc"; fi
  # 95 (scripts/cargo-q on the box): the compiler was killed there, most likely for memory: no result for this change, and nothing wrong with Boat
  # (no bo_down). This box is left out for this job for three hours (bo_unfit), and the job goes to the next box that may hold it: 200 tells bo_try
  # "not this box". When no other box of the pool may hold it, 95 is the result: a failure, said plainly, never a pass.
  if [ "$rc" = 95 ] && [ -n "${BP_BOAT_KEY:-}" ] && [ "${BP_BOAT_AFFINITY:-1}" != 0 ]; then
    bo_unfit "$(bo_dir)" "$i" "$BP_BOAT_KEY"; bo_finish "$i" "$id" "$job"
    if [ -n "$(bo_order "$(bo_dir)" "${BP_BOAT_POOL:-2}" "$BP_BOAT_KEY")" ]; then bo_say "bp-build-$i is too small for this job (the compiler was killed there): trying another box"; return 200; fi
    bo_say "bp-build-$i is too small for this job (the compiler was killed there), and no other box of the pool (${BP_BOAT_POOL:-2}) can take it: failed without a result (a larger box: BP_BOAT_TYPE, scripts/boat-pool.sh)"; return 95
  fi
  if [ -n "$build" ] && [ "$rc" = 0 ]; then
    tdir=${CARGO_TARGET_DIR:-}; [ -n "$tdir" ] || { lt=$(cargo locate-project --workspace --message-format plain 2> /dev/null) && tdir=$(dirname "$lt")/target; }
    if [ -z "$tdir" ] || ! bo_pull "$id" "$job" "/home/user/target/$slug" "$tdir"; then bo_say "could not copy the build back"; rc=1; fi
  fi
  [ "$rc" = 95 ] || bo_warm "$(bo_dir)" "$i" "${BP_BOAT_KEY:-}"   # the command ran there (passed or not): that box now holds this build
  bo_finish "$i" "$id" "$job"; return "$rc"; }
