# bp_is_shim DIR: DIR is a boat-shim folder, of this worktree or another (known by what is in it).
bp_is_shim() { [ -f "$1/real.sh" ] && grep -q '^bp_real()' "$1/real.sh" 2> /dev/null; }
# bp_real NAME: the first NAME on PATH that is not in a boat-shim folder (the system's ssh or scp), else /usr/bin/NAME. Every such folder is skipped:
# with two worktrees' on PATH, each shim took the other for the real ssh, and they ran each other for ever (Dec 26: three boxes held for 8 minutes).
bp_real() {
  old=$IFS; IFS=:
  for d in $PATH; do
    [ -n "$d" ] && [ -x "$d/$1" ] && ! bp_is_shim "$d" && { IFS=$old; echo "$d/$1"; return; }
  done
  IFS=$old; echo "/usr/bin/$1"
}
# bp_round NAME ARGS...: each time a shim runs it adds its option. Five of them: what it starts leads back to it (a wrapper on PATH), and it stops here.
bp_round() {
  name=$1; n=0; shift
  for a in "$@"; do [ "$a" != PubkeyAcceptedAlgorithms=+ssh-ed25519 ] || n=$((n + 1)); done
  [ "$n" -lt 5 ] || { echo "boat-shim: the $name found on PATH ($(bp_real "$name")) leads back to this shim, $n times now: stopped" >&2; exit 255; }
}
