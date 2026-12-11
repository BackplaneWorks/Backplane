# bp_real NAME: the first NAME on PATH that is not in this folder (the system's ssh or scp), else /usr/bin/NAME.
bp_real() {
  here=$(cd "$(dirname "$0")" && pwd -P); old=$IFS; IFS=:
  for d in $PATH; do
    [ -n "$d" ] && [ -x "$d/$1" ] && [ "$(cd "$d" 2>/dev/null && pwd -P)" != "$here" ] && { IFS=$old; echo "$d/$1"; return; }
  done
  IFS=$old; echo "/usr/bin/$1"
}
