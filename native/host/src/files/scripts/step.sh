exec 2>/dev/null
bp_pwd() { pwd -W || pwd; }
bp_safe() { n=${GIT_CONFIG_COUNT:-0}; ks=$(git config --show-scope --name-only --get-regexp '^filter[.].*[.](clean|smudge|process)$' 2>/dev/null | awk -F '	' '$1 == "local" || $1 == "worktree" { print $2 }'); o=$IFS; IFS='
'; for k in $ks; do export "GIT_CONFIG_KEY_$n=$k" "GIT_CONFIG_VALUE_$n="; n=$((n+1)); done; IFS=$o; export GIT_CONFIG_COUNT=$n; }; 
cd "$1" || exit 0
name=$2; reg=$3
ino() { stat -c '%d:%i' "$1" 2>/dev/null || stat -f '%d:%i' "$1"; }
if top=$(git rev-parse --show-toplevel) && [ -n "$top" ]; then
  # git names the top by its real path (macOS: /private/var/... for /var/...); the History compares it with the path the person
  # opened, so keep the folder's path as we were given it: the same folder, reached the way "$1" reached it (not on Windows' C:/...)
  case $top in /*) lt=$(cd "./$(git rev-parse --show-cdup)" && pwd) && [ "$lt" != "$top" ] && [ "$(cd "$lt" && pwd -P)" = "$(cd "$top" && pwd -P)" ] && top=$lt ;; esac
  gd=$(cd "$(git rev-parse --git-common-dir)" && bp_pwd) || exit 0
  pd=$(git rev-parse --absolute-git-dir) || exit 0
  shadow=
else
  top=$(bp_pwd); ltop=$(pwd); gd=$top/.backplane/history.git; lgd=$ltop/.backplane/history.git; pd=$gd; shadow=1
  [ "$top" = / ] || [ "$ltop" = / ] || [ "$top" = "$HOME" ] || [ "$ltop" = "$HOME" ] && exit 0
  [ -d "$gd" ] || [ -L "$gd" ] || [ -n "$(find . -maxdepth 4 \( -type d \( \( -name '.*' ! -name '.' \) -o -name node_modules -o -iname '*.photoslibrary' -o -iname '*.photolibrary' -o -iname '*.migratedphotolibrary' -o -iname '*.tvlibrary' -o -iname '*.musiclibrary' -o -iname 'Photo Booth Library*' -o -iname 'AddressBook' \) -prune \) -o \( -name '*.kicad_pcb' -o -name '*.kicad_sch' -o -name '*.kicad_pro' -o -iname '*.pcbdoc' -o -iname '*.schdoc' -o -iname '*.prjpcb' \) -print | head -n 1)" ] || exit 0
  if [ -e "$gd" ] || [ -L "$gd" ]; then
    # trusted: the registry names this folder with its inode (the device number before the colon is not compared: it changes when the disk is mounted again)
    if ! { [ -n "$reg" ] && [ ! -L "$gd" ] && [ -d "$gd" ] && i=$(ino "$gd") && awk -v i="${i#*:}" -v g="$gd" -v g2="$lgd" '{ k = $1; sub(/^[^:]*:/, "", k); p = substr($0, length($1) + 2) } k == i && (p == g || p == g2) { f = 1 } END { exit !f }' "$reg"; }; then
      mv "$gd" "$gd.untrusted-$(date +%s)" || exit 0
    fi
  fi
  export GIT_DIR="$gd" GIT_WORK_TREE="$top"
  if [ ! -d "$gd" ]; then
    mkdir -p "$top/.backplane" && git init -q >/dev/null || exit 0
    printf '/.backplane/\n' >> "$gd/info/exclude"
    [ -n "$reg" ] && printf '%s %s\n' "$(ino "$gd")" "$gd" >> "$reg"
  fi
fi
bp_safe
ref=refs/backplane/checkpoints/$name/steps
spec='*.kicad_[ps][cr][boh]'
# Altium's boards, sheets and projects (any case; History/ is Altium's own backups)
aspec1=':(icase)*.pcbdoc' aspec2=':(icase)*.schdoc' aspec3=':(icase)*.prjpcb'
[ -n "$shadow" ] || git rev-parse -q --verify "$ref" >/dev/null || [ -n "$(git ls-files -- "$spec" "$aspec1" "$aspec2" "$aspec3" | head -n 1)" ] || [ -n "$(find . -maxdepth 4 \( -type d \( \( -name '.*' ! -name '.' \) -o -name node_modules -o -iname '*.photoslibrary' -o -iname '*.photolibrary' -o -iname '*.migratedphotolibrary' -o -iname '*.tvlibrary' -o -iname '*.musiclibrary' -o -iname 'Photo Booth Library*' -o -iname 'AddressBook' \) -prune \) -o \( -name '*.kicad_pcb' -o -name '*.kicad_sch' -o -name '*.kicad_pro' -o -iname '*.pcbdoc' -o -iname '*.schdoc' -o -iname '*.prjpcb' \) -print | head -n 1)" ] || exit 0
idx=$pd/backplane-$name.steps.index
lock=$pd/backplane-$name.steps.lock
# a file the shell makes itself (set -C: only one can): uutils' mkdir lets two through. In it its owner's number and start time, as
# exclusive.rs writes and reads them too; older versions made a folder with the number in its pid file. Free when the owner is gone or its
# number is another process's by now, never while it runs; ten minutes count only where that cannot be told
born() { if [ -r "/proc/$1/stat" ]; then set -- $(sed 's/.*) //' "/proc/$1/stat"); [ "${1:-Z}" = Z ] || echo "${20:-}"; else case "$(ps -o stat= -p "$1")" in ''|Z*) ;; *) LC_ALL=C TZ=UTC0 ps -o lstart= -p "$1" | tr -s ' ' _ ;; esac; fi; }
take() { ( set -C; echo "$me" > "$1" ); }
old() { [ -n "$(find "$1" -prune -mmin "+$2")" ]; }
free() {
  f=$lock; [ ! -d "$lock" ] || f=$lock/pid
  o=; b=; read -r o b < "$f"
  case $o in ''|*[!0-9]*) ;; *) kill -0 "$o" || return 0; if [ -n "$b" ]; then b2=$(born "$o"); [ -z "$b2" ] || { [ "$b2" != "$b" ]; return; }; fi ;; esac
  [ $((n % 20)) = 0 ] && old "$lock" 10
}
me="$$ $(born $$)"
[ -w "${lock%/*}" ] || exit 0 # a project that is read-only: no lock can be made there, so there is none to wait for
n=0; began=$(date +%s)
until take "$lock"; do
  # one at a time clears it, and looks again first: it may be another's new one by now
  if free; then
    old "$lock.taken" 1 && rm -f "$lock.taken"
    if take "$lock.taken"; then free && rm -rf "$lock"; rm -f "$lock.taken"; [ -e "$lock" ] || continue; fi
  fi
  # a minute by the clock: where processes start slowly 600 rounds take several (the count stays for a clock that is set back)
  n=$((n+1)); [ $n -gt 600 ] && exit 0; [ $((n % 10)) != 0 ] || [ $(($(date +%s) - began)) -lt 60 ] || exit 0; sleep 0.1
done
trap '[ "$(cat "$lock")" = "$me" ] && rm -f "$lock"' EXIT
rm -f "$idx.lock"
# only the patterns that match a file here or in the index: git add refuses a pathspec that matches nothing (an Altium-only
# folder has no KiCad file, a KiCad one no Altium file); globbing off so the shell leaves the patterns to git
set -f; specs=
for x in "$spec" "$aspec1" "$aspec2" "$aspec3"; do
  [ -n "$(git ls-files -- "$x" | head -n 1)" ] || [ -n "$(git ls-files -o --exclude-standard -- "$x" | head -n 1)" ] && specs="$specs $x"
done
[ -n "$specs" ] || exit 0
[ -n "$shadow" ] || git ls-files -z -- $specs | GIT_INDEX_FILE=$idx xargs -0 git add -f -- >/dev/null
# Altium's own backups (History/) are left out; a KiCad file in a folder of that name is still the project's
hx=":(exclude,icase)History/*.schdoc :(exclude,icase)*/History/*.schdoc :(exclude,icase)History/*.pcbdoc :(exclude,icase)*/History/*.pcbdoc :(exclude,icase)History/*.prjpcb :(exclude,icase)*/History/*.prjpcb"
GIT_INDEX_FILE=$idx git add -A -- $specs ':(exclude)*_autosave-*' ':(exclude)*-backups/*' $hx >/dev/null
tree=$(GIT_INDEX_FILE=$idx git write-tree) || exit 0
prev=$(git rev-parse -q --verify "$ref")
if [ -n "$prev" ]; then
  [ "$(git rev-parse "$prev^{tree}")" = "$tree" ] && exit 0
else
  [ "$tree" = "$(git hash-object -t tree /dev/null)" ] && exit 0
fi
c=$(GIT_AUTHOR_NAME=Backplane GIT_AUTHOR_EMAIL=backplane@localhost GIT_COMMITTER_NAME=Backplane GIT_COMMITTER_EMAIL=backplane@localhost git commit-tree --no-gpg-sign -m "backplane step" ${prev:+-p "$prev"} "$tree") || exit 0
if [ -n "$prev" ]; then git update-ref "$ref" "$c" "$prev" || exit 0
else printf 'create %s %s\n' "$ref" "$c" | git update-ref --stdin || exit 0; fi
printf '%s\n%s\n%s\n%s\n' "$c" "$prev" "$gd" "$top"
git diff-tree -r -z --no-commit-id --name-status --root ${prev:+"$prev"} "$c"