# shellcheck shell=bash
# Backplane-eCAD's pinned commit and a repository that has it. The pin is the `rev` of kicad-blood-gpui in native/gpui/Cargo.toml, and
# `runtime` there is the commit of the engine's packages, nowhere else;
# scripts/pin-kicad-blood.sh moves it. Source this file.
BLOOD_URL=https://github.com/BackplaneWorks/Backplane-eCAD
_blood_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
blood_rev() { # the pinned commit
  local r; r=$(sed -n 's/^kicad-blood-gpui = .*rev = "\([0-9a-f]\{40\}\)".*/\1/p' "$_blood_root/native/gpui/Cargo.toml")
  [ -n "$r" ] || { echo "no kicad-blood commit in native/gpui/Cargo.toml" >&2; return 1; }
  printf '%s\n' "$r"
}
blood_runtime_rev() { # the commit the engine's packages are built from: the pin, or an earlier one with the same engine
  local r; r=$(sed -n 's/^runtime = "\([0-9a-f]\{40\}\)"$/\1/p' "$_blood_root/native/gpui/Cargo.toml")
  [ -n "$r" ] || { echo "no runtime commit in native/gpui/Cargo.toml" >&2; return 1; }
  printf '%s\n' "$r"
}
# blood_repo REV: a git folder that has REV: BACKPLANE_ECAD_SRC / KICAD_BLOOD_SRC when given, else what cargo fetched for the client, else a copy kept in the cache,
# fetched from BLOOD_URL (one commit, no history).
blood_repo() {
  local rev=$1 r kept=${XDG_CACHE_HOME:-$HOME/.cache}/backplane/kicad-blood.git src=${BACKPLANE_ECAD_SRC:-${KICAD_BLOOD_SRC:-}}
  if [ -n "$src" ]; then
    git -C "$src" cat-file -e "$rev^{commit}" 2>/dev/null || { echo "$src has no commit $rev (the pin in native/gpui/Cargo.toml)" >&2; return 1; }
    printf '%s\n' "$src"; return
  fi
  for r in "${CARGO_HOME:-$HOME/.cargo}"/git/db/Backplane-eCAD-* "${CARGO_HOME:-$HOME/.cargo}"/git/db/kicad-blood-* "$kept"; do
    if [ -d "$r" ] && git -C "$r" cat-file -e "$rev^{commit}" 2>/dev/null; then printf '%s\n' "$r"; return; fi
  done
  [ -d "$kept" ] || git init -q --bare "$kept" || return 1
  GIT_TERMINAL_PROMPT=0 git -C "$kept" fetch -q --depth 1 "$BLOOD_URL" "$rev" >&2 ||
    { echo "Backplane-eCAD $rev could not be fetched from $BLOOD_URL: this needs read access to it, or BACKPLANE_ECAD_SRC=<a checkout that has it>" >&2; return 1; }
  printf '%s\n' "$kept"
}
