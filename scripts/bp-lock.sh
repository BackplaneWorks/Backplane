#!/bin/sh
# A lease-backed hub lock, or a POSIX flock when no hub answers initially.
# BP_LOCK_EVERY, BP_LOCK_DOWN: seconds between two renewals (30), and how long a waiter lets a hub be away (120). For the tests.
# BP_LOCK_TRY=1: take it only if it is free now; held by another, exit 75 at once without running CMD (and without queueing).
set -eu
try=${BP_LOCK_TRY:-}
every=${BP_LOCK_EVERY:-30} away=${BP_LOCK_DOWN:-120}
name=${1:-}
case "$name" in ''|*[!A-Za-z0-9_-]*) echo 'usage: bp-lock.sh NAME -- CMD ARGS...' >&2; exit 2 ;; esac
[ ${#name} -le 64 ] || exit 2
shift
[ "${1:-}" = -- ] || { echo 'expected -- before command' >&2; exit 2; }
shift
[ "$#" -gt 0 ] || exit 2
# The hub of this home (BACKPLANE_LOCK_HOME, which the hub gives the agents and
# jobs it starts, else BACKPLANE_HOME, else ~/.backplane): its port from its hub.lock, its pairing
# token from its token file (sent on curl's stdin, never on a command line)
home=${BACKPLANE_LOCK_HOME:-${BACKPLANE_HOME:-${HOME:-/tmp}/.backplane}}
lockport=$(sed -n 's/^[0-9][0-9]* \([0-9][0-9]*\) flock.*/\1/p' "$home/hub.lock" 2>/dev/null) || lockport=
token=$(cat "$home/token" 2>/dev/null) || token=
url=${BACKPLANE_LOCK_URL:-http://127.0.0.1:${BACKPLANE_PORT:-${lockport:-3787}}}
case "$url" in http://127.0.0.1:*|http://localhost:*) ;; *) echo 'lock URL must use loopback HTTP' >&2; exit 2 ;; esac
host=$(hostname | tr -cd 'A-Za-z0-9_.-')
# Include a nonce: a reused PID must never inherit a killed helper's lease.
# Its directory holds the command's identity and what was found out about the lock, never secrets.
nonce=$(mktemp -d "${TMPDIR:-${BP_TMP:-$HOME/.cache/bp-tmp}}/bp-lock-client.XXXXXX")
pid_id() {
  q=$1
  if [ -r "/proc/$q/stat" ]; then
    b=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null)
    st=$(sed 's/^.*) //' "/proc/$q/stat" | cut -d' ' -f20)
    printf '%s:%s\n' "$b" "$st"
  elif ps -p "$q" >/dev/null 2>&1; then
    ps -o lstart= -p "$q" | tr -s ' ' '_'
  fi
}
printf '%s\n' "$$" > "$nonce/owner.pid"
pid_id "$$" > "$nonce/owner.id"
remove_nonce() {
  rm -f "$nonce/owner.pid" "$nonce/owner.id" "$nonce/cmd.pid" "$nonce/cmd.id" "$nonce/intent" "$nonce/lost" "$nonce/done"
  rmdir "$nonce" 2>/dev/null || :
}
holder="pid:$$@$host:${nonce##*/}"
export BP_LOCK_NAME=$name BP_LOCK_HOLDER=$holder   # the command learns the lock it runs under and this holder's id (in the hub's lock list while held)
wait=true; [ -z "$try" ] || wait=false
# post OP [WAIT]. WAIT=true: the hub may keep the answer back until the lock is ours, 25 s at most.
post() { body="{\"name\":\"$name\",\"holder\":\"$holder\",\"note\":\"bp-lock.sh\",\"wait\":${2:-false}}"; printf 'Authorization: Bearer %s\n' "$token" | curl -fsS --connect-timeout 2 --max-time 35 -H @- -H 'Content-Type: application/json' -d "$body" "$url/lock/$1"; }
says() { printf '%s' "$1" | tr -d ' \n\r\t' | grep -qF -- "$2"; }
held() { says "$1" '"held":true'; }
last=$(date +%s)   # the lease runs from here: this call too can take 25 s
if ! answer=$(post acquire "$wait" 2>/dev/null); then
  remove_nonce
  path="${BACKPLANE_LOCK_DIR:-/tmp}/bp-$name.lock"
  export BP_LOCK_NAME=$name BP_LOCK_HOLDER="flock:$$"   # no hub answered: a local flock, which another machine's or a hub lane's hold cannot see
  if command -v flock >/dev/null 2>&1; then exec flock ${try:+-n -E 75} "$path" "$@"; fi
  # macOS has flock(2), but usually no flock(1).
  exec perl -MFcntl=:flock -e 'my $path = shift; my $nb = shift; open(my $f, ">>", $path) or die "$path: $!"; flock($f, LOCK_EX | ($nb ? LOCK_NB : 0)) or exit 75; $^F = fileno($f); exec @ARGV or die "exec: $!"' "$path" "$try" "$@"
fi
case "$answer" in *'"error"'*) echo "$answer" >&2; remove_nonce; exit 1 ;; esac
if [ -n "$try" ] && ! printf '%s' "$answer" | tr -d ' \n\r\t' | grep -q '"held":true'; then
  post cancel >/dev/null 2>&1 || :; post release >/dev/null 2>&1 || :; remove_nonce; echo "bp-lock: $name is held by another; not waiting (BP_LOCK_TRY)" >&2; exit 75
fi
owner_pid=$$
owner_stamp=$(ps -o lstart= -p "$owner_pid")
cmd_pid= renew_pid=
# The hub did not keep the lock for this command: said when it is found out, and again as the last line. $1: the hub's answer.
lost() {
  [ ! -s "$nonce/lost" ] || return 0
  if says "$1" '"held":false' && says "$1" '"holder":"' && ! says "$1" '"holder":""' && ! says "$1" "\"holder\":\"$holder\""; then
    echo "bp-lock: the lock $name was given to somebody else while this ran; its result may be mixed with theirs"
  else
    echo "bp-lock: the hub had taken the lock $name back while this ran; somebody else may have had it, and its result may be mixed with theirs"
  fi > "$nonce/lost"
  cat "$nonce/lost" >&2
}
cleanup() {
  trap - 0 1 2 15
  # A signal must never stop the command. But nobody renews its lock any more, and the hub does not know the command: it lets the lock go
  # once the lease has run out.
  if [ -n "$cmd_pid" ] && [ "$(pid_id "$cmd_pid")" = "$(cat "$nonce/cmd.id" 2>/dev/null)" ]; then
    echo "bp-lock: this helper ended while its command goes on; the hub lets the lock $name go within two minutes, whether the command has ended or not" >&2
    return
  fi
  : > "$nonce/done"
  # waited for: a renewal still on its way would queue this helper again after the release
  if [ -n "$renew_pid" ]; then kill -TERM "$renew_pid" 2>/dev/null || :; wait "$renew_pid" 2>/dev/null || :; fi
  post cancel >/dev/null 2>&1 || :
  end=$(post release 2>/dev/null) || end=
  if [ -s "$nonce/lost" ]; then cat "$nonce/lost" >&2
  elif [ -e "$nonce/intent" ] && says "$end" '"released":false'; then lost "$end"; fi
  remove_nonce
}
trap cleanup 0
trap 'exit 129' 1
trap 'exit 130' 2
trap 'exit 143' 15
lost_note() { if says "$1" '"requeued":true'; then echo 'bp-lock: the hub had lost this waiter; queued again' >&2; fi; }
# Renews by the clock beside whatever this helper does: while it waits (one status call can take 25 s), and while the command runs.
(
  # A caller collecting the output waits for EOF on both pipes. Make the
  # heartbeat interruptible and keep its timer off those pipes.
  trap 'exit 0' TERM
  silent=
  while [ ! -e "$nonce/done" ]; do
    sleep 1 >/dev/null 2>&1 &
    wait "$!" || exit 0
    kill -0 "$owner_pid" 2>/dev/null || exit 0
    [ "$(ps -o lstart= -p "$owner_pid" 2>/dev/null)" = "$owner_stamp" ] || exit 0
    now=$(date +%s)
    [ $((now - last)) -ge "$every" ] || continue
    last=$now
    touch "$nonce/owner.pid" 2>/dev/null || :   # the janitor (worktree-gc.sh) takes the folder of a long wait for a leftover
    # looked at before the call: what the hub said to a waiter says nothing about a command started since
    runs=
    if [ -e "$nonce/intent" ]; then runs=1; fi
    if answer=$(post renew 2>/dev/null) && ! says "$answer" '"error"'; then
      silent=
      if [ -z "$runs" ]; then lost_note "$answer"
      elif ! held "$answer" || says "$answer" '"requeued":true'; then lost "$answer"; fi
    elif [ -n "$runs" ] && [ -z "$silent" ]; then
      silent=1
      echo "bp-lock: the hub did not answer; the command goes on, and whether the lock $name is still ours is not known until it does" >&2
    fi
  done
) &
renew_pid=$!
# The wait belongs to this helper, never to an agent's MCP call. A lock that was waited for is renewed once more before the command
# starts: a hub from before a grant gave a whole lease may be about to take it back.
down=0 sure=
if held "$answer"; then sure=1; fi
while [ -z "$sure" ]; do
  if held "$answer"; then op=renew; else op=status; sleep 1; fi
  if next=$(if [ "$op" = renew ]; then post renew; else post status "$wait"; fi 2>/dev/null); then
    down=0
    answer=$next
    if says "$answer" '"error"'; then echo "$answer" >&2; exit 1; fi
    lost_note "$answer"
    if [ "$op" = renew ] && held "$answer"; then sure=1; fi
  else
    [ "$down" -gt 0 ] || down=$(date +%s)
    # Give a restarting hub two minutes before giving up.
    [ $(($(date +%s) - down)) -lt "$away" ] || { echo 'hub disappeared while waiting' >&2; exit 1; }
    if [ "$op" = renew ]; then sleep 1; fi
  fi
done
: > "$nonce/intent"
# The command records its own PID and start identity before exec. Even a
# helper SIGKILL immediately after fork cannot lose the command's identity.
sh -c '
  d=$1; shift
  echo $$ > "$d/cmd.pid"
  if [ -r "/proc/$$/stat" ]; then
    b=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null)
    st=$(sed "s/^.*) //" "/proc/$$/stat" | cut -d" " -f20)
    printf "%s:%s\n" "$b" "$st" > "$d/cmd.id"
  else
    ps -o lstart= -p $$ | tr -s " " "_" > "$d/cmd.id"
  fi
  exec "$@"
' sh "$nonce" "$@" &
cmd_pid=$!
rc=0
wait "$cmd_pid" || rc=$?
cmd_pid=
exit "$rc"
