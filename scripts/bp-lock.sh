#!/bin/sh
# A lease-backed hub lock, or a POSIX flock when no hub answers initially.
# BP_LOCK_TRY=1: take it only if it is free now; held by another, exit 75 at once without running CMD (and without queueing).
set -eu
try=${BP_LOCK_TRY:-}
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
# The native guard can find this directory from the opaque nonce after a
# hub or helper disappears. It contains captured identities, never secrets.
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
  rm -f "$nonce/owner.pid" "$nonce/owner.id" "$nonce/cmd.pid" "$nonce/cmd.id" "$nonce/intent" "$nonce/done"
  rmdir "$nonce" 2>/dev/null || :
}
holder="pid:$$@$host:${nonce##*/}"
export BP_LOCK_NAME=$name BP_LOCK_HOLDER=$holder   # the command learns the lock it runs under and this holder's id (in the hub's lock list while held)
wait=true; [ -z "$try" ] || wait=false
body="{\"name\":\"$name\",\"holder\":\"$holder\",\"note\":\"bp-lock.sh\",\"wait\":$wait}"
post() { printf 'Authorization: Bearer %s\n' "$token" | curl -fsS --connect-timeout 2 --max-time 35 -H @- -H 'Content-Type: application/json' -d "$body" "$url/lock/$1"; }
held() { printf '%s' "$1" | tr -d ' \n\r\t' | grep -q '"held":true'; }
if ! answer=$(post acquire 2>/dev/null); then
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
cleanup() {
  trap - 0 1 2 15
  # A signal or a failed HTTP heartbeat must never stop the command. Its
  # captured identity lets the native guard retain exclusion until it exits.
  if [ -n "$cmd_pid" ] && [ "$(pid_id "$cmd_pid")" = "$(cat "$nonce/cmd.id" 2>/dev/null)" ]; then
    echo 'bp-lock: helper ended while work is busy; the native guard retains the lock until that command exits' >&2
    return
  fi
  : > "$nonce/done"
  post cancel >/dev/null 2>&1 || :
  post release >/dev/null 2>&1 || :
  remove_nonce
}
trap cleanup 0
trap 'exit 129' 1
trap 'exit 130' 2
trap 'exit 143' 15
lost_note() { case $(printf '%s' "$1" | tr -d ' \n\r\t') in *'"requeued":true'*) echo 'bp-lock: the hub had lost this waiter; queued again' >&2 ;; esac; }
# The wait belongs to this helper, never to an agent's MCP call.
n=0 down=0
while ! held "$answer"; do
  sleep 1
  n=$((n + 1))
  if [ "$n" -ge 30 ]; then
    n=0
    # A hub that is restarting is not the end of the wait: status retries below.
    if r=$(post renew 2>/dev/null); then lost_note "$r"; fi
  fi
  if next=$(post status 2>/dev/null); then
    down=0
    answer=$next
    case "$answer" in *'"error"'*) echo "$answer" >&2; exit 1 ;; esac
    lost_note "$answer"
  else
    [ "$down" -gt 0 ] || down=$(date +%s)
    # Give a restarting hub two minutes before giving up.
    [ $(($(date +%s) - down)) -lt 120 ] || { echo 'hub disappeared while waiting' >&2; exit 1; }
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
(
  # A caller collecting the output waits for EOF on both pipes. Make the
  # heartbeat interruptible and keep its timer off those pipes.
  trap 'exit 0' TERM
  warned=0
  ticks=0
  while [ ! -e "$nonce/done" ]; do
    sleep 1 >/dev/null 2>&1 &
    wait "$!" || exit 0
    kill -0 "$owner_pid" 2>/dev/null || exit 0
    [ "$(ps -o lstart= -p "$owner_pid" 2>/dev/null)" = "$owner_stamp" ] || exit 0
    [ ! -e "$nonce/done" ] || exit 0
    ticks=$((ticks + 1))
    [ "$ticks" -ge 30 ] || continue
    ticks=0
    if ! answer=$(post renew) || ! held "$answer"; then
      if [ "$warned" = 0 ]; then
        echo 'bp-lock: heartbeat unavailable; work continues and its native guard retains exclusion' >&2
        warned=1
      fi
    else
      warned=0
    fi
  done
) &
renew_pid=$!
rc=0
wait "$cmd_pid" || rc=$?
cmd_pid=
# Only stop renewal once the command has exited. The EXIT trap still
# releases the lease and handles interrupted helpers as before.
kill -TERM "$renew_pid" 2>/dev/null || :
exit "$rc"
