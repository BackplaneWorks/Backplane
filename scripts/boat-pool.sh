#!/bin/bash
# The Boat build boxes that scripts/cargo-q and scripts/dev-build.sh use when the local build slots are all taken (scripts/lib-boat.sh).
#   scripts/boat-pool.sh status          the pool: each box, its state, how long idle, what it has cost, its disk as the last job left it (scripts/boat-disk.py)
#   scripts/boat-pool.sh reap            stop the boxes idle for BP_BOAT_IDLE seconds (default 300); runs by itself after every offloaded job and ends when none is running
#   scripts/boat-pool.sh stop            stop every pool box now (the disk is kept 14 days; the next job resumes it)
#   scripts/boat-pool.sh base            (re)build the snapshot every box starts from: a sandbox with NO environment (no logins, no tokens), scripts/boat-base.sh on it
#   scripts/boat-pool.sh delete          delete every pool box (not the snapshot)
#   scripts/boat-pool.sh clean-agents    remove the agent CLIs jobs installed in the home of every running pool box now (each job also does, first);
#                                        Boat's own (/opt/ascii-agent, /usr/local/bin/{claude,codex,opencode,pi,cursor-agent}) stay, named in a warning
set -u
HERE=$(cd "$(dirname "$0")" && pwd); . "$HERE/lib-boat.sh"
d=$(bo_dir); mkdir -p "$d"
# the pool boxes now: "N id state LEFT", LEFT the seconds until the box switches itself off (0: not known)
boxes() { bo_b list --all --json 2>/dev/null | bo_py 'import sys,json,re,time,datetime
def left(x):
    try: return max(0, int(datetime.datetime.fromisoformat(x["archiveAfter"].replace("Z", "+00:00")).timestamp() - time.time()))
    except Exception: return 0
for x in json.load(sys.stdin)["sandboxes"]:
    m = re.fullmatch(r"bp-build-(\d+)", x.get("name") or "")
    if m and x.get("state") not in ("deleted", "deleting"): print(m.group(1), x["id"], x["state"], left(x))'; }
# the disk as the last job left it (lib-boat.sh bo_finish, scripts/boat-disk.py report): "disk 48% (70/146G, target 44G) at 02:34"
disk() { bo_py 'import sys,json,time
try: j=json.load(open(sys.argv[1]))
except Exception: print("disk unknown"); sys.exit()
print("disk %.0f%% (%.0f/%.0fG, target %.0fG, sccache %.0fG) at %s%s" % (j["pct"], j["used_gb"], j["size_gb"], j["target_gb"], j["sccache_gb"], time.strftime("%m-%d %H:%M", time.localtime(j["at"])), " FULL" if j["pct"] >= 90 else ""))' "$d/boat.$1.disk"; }
live() { case "$1" in ready|idle|running|provisioned|starting|cloning) return 0;; esac; return 1; }
leased() { ( flock -n 9 ) 9> "$d/boat.$1" && return 1; return 0; }
case "${1:-status}" in
  clean-agents) bad=0   # a box a job holds is skipped (that job cleaned it first); exit 1 when one could not be cleaned
      while read -r n id st _; do live "$st" || continue
        if leased "$n"; then echo "bp-build-$n ($id): in use: skipped (its job cleaned it first)"; continue; fi
        out=$(exec 9> "$d/boat.$n"; flock -n 9 || { echo "taken by a job just now: skipped"; exit 0; }
          bo_b exec "$id" --json --timeout 120 -- env BP_BOX_CLEAN=1 bash -c "$(cat "$HERE/boat-agents-clean.sh")" 2>/dev/null | bo_py 'import sys,json
d=json.load(sys.stdin); sys.stdout.write((d.get("stderr") or "") + "exit %s" % d.get("exitCode"))')
        echo "bp-build-$n ($id): ${out:-no answer}"; case "$out" in *"exit 0"|*skipped) ;; *) bad=1;; esac
      done < <(boxes); exit $bad ;;
  status) now=$(date +%s); boxes | while read -r n id st _; do
      l=$(cat "$d/boat.$n.last" 2>/dev/null || echo 0); s="idle $(( now - l ))s"; leased "$n" && s="in use"
      echo "bp-build-$n $id $st ($s) $(bo_b usage "$id" --json 2>/dev/null | bo_py 'import sys,json;j=json.load(sys.stdin);print("%ds, $%.3f" % (j["seconds"], j["dollars"]))' 2>/dev/null) $(disk "$n")"; done ;;
  reap) exec 8> "$d/boat.reaper"; flock -n 8 || exit 0
      while :; do act=0; now=$(date +%s 8>&-)
        while read -r n id st left; do live "$st" || continue
          # Scope the job lease to one box. Only the reaper holds it while Boat runs.
          {
            if ! flock -n 9 8>&-; then act=1; continue; fi
            # No record (a new or emptied lock folder) says nothing about the box: it starts to count now. (Dec 26: it read as idle since 1970, and a
            # reaper with an empty folder stopped nine boxes, four of them building.) And a box with more time left than bo_finish ever sets is kept
            # on by a job (bo_keep), whose lease may be in another folder or on another machine.
            l=$(cat "$d/boat.$n.last" 8>&- 9>&- 2>/dev/null)
            case "$l" in ''|*[!0-9]*) l=$now; echo "$l" > "$d/boat.$n.last";; esac
            # Unless nobody renews that time any more: a running job sets BP_BOAT_TTL again every sixth of it, so at three quarters it has been left alone.
            # With its lease free here and a job of this folder on it before (boat.N.job), the end of that job did not shorten it (bo_short, or the
            # machine went down): idle like any other.
            if [ "$left" -gt $(( ${BP_BOAT_IDLE:-300} + 600 )) ] && { [ ! -e "$d/boat.$n.job" ] || [ "$left" -gt $(( ${BP_BOAT_TTL:-3600} * 3 / 4 )) ]; }; then act=1
            elif [ $(( now - l )) -ge "${BP_BOAT_IDLE:-300}" ]; then
              bo_b stop "$id" 8>&- 9>&- > /dev/null 2>&1 &&
                echo "$(date +%T 8>&- 9>&-) stopped bp-build-$n ($id) after $(( now - l ))s idle" >> "$d/boat.log"
            else act=1; fi
          } 9> "$d/boat.$n"
        done < <(boxes 8>&-)
        [ "$act" = 0 ] && exit 0; sleep 20 8>&-; done ;;
  stop) boxes | while read -r n id st _; do live "$st" && bo_b stop "$id" > /dev/null 2>&1 && echo "stopped bp-build-$n"; done ;;
  delete) boxes | while read -r n id st _; do bo_b delete "$id" --yes > /dev/null 2>&1 && echo "deleted bp-build-$n"; done ;;
  base) # a clean source box: no environment, so no logins of the person's are on it, then the snapshot
      src=$(bo_b new --name bp-build-base-src --environment bp-build --no-env --type default --ttl 3000 --json 2>&1 | tail -1 | bo_py 'import sys,json;print(json.load(sys.stdin)["id"])') || exit 1
      bo_b scp "$HERE/boat-base.sh" "$src:/home/user/boat-base.sh" > /dev/null 2>&1; bo_b scp "$HERE/lib-winmingw.sh" "$src:/home/user/lib-winmingw.sh" > /dev/null 2>&1
      python3 -I "$HERE/boat-run.py" "$src" bash -c "'set -o pipefail; BP_BOAT_RUST=$(rustc --version | awk '{print $2}') bash /home/user/boat-base.sh 2>&1 | tail -3'" || { bo_b delete "$src" --yes > /dev/null 2>&1; echo "boat-pool: the base build failed (above): no snapshot taken" >&2; exit 1; }
      bo_b snapshot "$src" "${BP_BOAT_BASE:-bp-build-base}" && bo_b delete "$src" --yes > /dev/null 2>&1 ;;
  *) sed -n '2,8p' "$0"; exit 2 ;;
esac
