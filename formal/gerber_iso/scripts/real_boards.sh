#!/bin/bash
# real_boards.sh: export real KiCad boards into a scratch directory without modifying them: each project's KiCad files are COPIED
# into $BP_TMP/iso-real/<name>/src, and from the copy kicad-cli writes Gerbers with X2 attributes (copper layers), the drill files,
# and the schematic's netlist. The sources are only ever read.
#
# Usage:
#   real_boards.sh [out_dir] <name>=<board.kicad_pcb>:<root.kicad_sch> [...]
#   GERBER_ISO_BOARDS=/path/to/boards.tsv real_boards.sh [out_dir]
#     (TSV/whitespace lines: <name> <board.kicad_pcb> <root.kicad_sch> [shipped_gerbers_dir])
# Example:
#   real_boards.sh "$BP_TMP/iso-real" my_board=/home/user/projects/my_board/my_board.kicad_pcb:/home/user/projects/my_board/my_board.kicad_sch
set -uo pipefail
out=${BP_TMP:-$HOME/.cache/bp-tmp}/iso-real
if [ $# -gt 0 ] && [[ "$1" != *=* ]]; then
  out=$1
  shift
fi
mkdir -p "$out"
one() { # name, board file, root schematic, [shipped gerber dir]
  local name=$1 pcb=$2 sch=$3 shipped=${4:-} d="$out/$1"
  [ -f "$pcb" ] || { echo "$name: no board at $pcb"; return; }
  rm -rf "$d"; mkdir -p "$d/src" "$d/gerbers"
  # the board's folder: KiCad's own files only (no backups, no outputs)
  ( cd "$(dirname "$pcb")" && find . -maxdepth 2 \( -name '*.kicad_pcb' -o -name '*.kicad_sch' -o -name '*.kicad_pro' -o -name '*.kicad_sym' -o -name 'sym-lib-table' -o -name 'fp-lib-table' -o -name '*.kicad_dru' \) -not -path '*backups*' -print0 | cpio -0pdm --quiet "$d/src" )
  local b="$d/src/$(basename "$pcb")" s="$d/src/$(basename "$sch")"
  local cu; cu=$(grep -oE '\(([0-9]+) "(F|B|In[0-9]+)\.Cu"|"(F|B|In[0-9]+)\.Cu" (signal|power|mixed|jumper)' "$b" | grep -oE '(F|B|In[0-9]+)\.Cu' | sort -u | paste -sd, -)
  kicad-cli pcb export gerbers --layers "$cu" --no-protel-ext -o "$d/gerbers/" "$b" > "$d/export.log" 2>&1 || echo "$name: gerber export failed (see $d/export.log)"
  kicad-cli pcb export drill --format excellon --excellon-separate-th -o "$d/gerbers/" "$b" >> "$d/export.log" 2>&1 || echo "$name: drill export failed"
  if [ -f "$s" ]; then kicad-cli sch export netlist --format kicadsexpr -o "$d/netlist.net" "$s" >> "$d/export.log" 2>&1 || echo "$name: netlist export failed"; fi
  cp "$b" "$d/board.kicad_pcb"
  local nets=none
  if [ -f "$d/netlist.net" ]; then
    # KiCad 10 puts the code on the following line. A valid empty netlist still has a count.
    nets=$(awk '/^[[:space:]]*\(net([[:space:]]|$)/ {n++} END {print n+0}' "$d/netlist.net")
  fi
  echo "$name: layers $cu; $(ls "$d/gerbers" | wc -l) files; netlist $nets nets"
  if [ -n "$shipped" ] && [ -d "$shipped" ]; then
    mkdir -p "$d/shipped"
    cp "$shipped"/* "$d/shipped/" 2>/dev/null || true
    echo "$name: shipped set copied ($(ls "$d/shipped" | wc -l) files)"
  fi
}
ran=0
for spec in "$@"; do
  name=${spec%%=*}
  rest=${spec#*=}
  pcb=${rest%%:*}
  sch=${rest#*:}
  one "$name" "$pcb" "$sch"
  ran=$((ran + 1))
done
if [ -n "${GERBER_ISO_BOARDS:-}" ] && [ -f "$GERBER_ISO_BOARDS" ]; then
  while read -r name pcb sch shipped; do
    [ -z "$name" ] || [[ "$name" == \#* ]] && continue
    one "$name" "$pcb" "$sch" "${shipped:-}"
    ran=$((ran + 1))
  done < "$GERBER_ISO_BOARDS"
fi
if [ "$ran" -eq 0 ]; then
  echo "usage: $0 [out_dir] <name>=<board.kicad_pcb>:<root.kicad_sch> [...] (or set GERBER_ISO_BOARDS=<file>)" >&2
  exit 2
fi
