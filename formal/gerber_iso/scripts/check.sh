#!/bin/bash
# check.sh: build the kernel from clean and fail unless it is whole: no sorry/admit/native_decide/axiom in the sources,
# and no axiom but Lean's three standard ones under any headline theorem (GerberIso/Audit.lean). Then every witness file the Rust
# engine wrote (witnesses/*.lean: one fab output set each, its verdict restated for Lean's kernel) is checked the same way.
set -euo pipefail
cd "$(dirname "$0")/.."
if grep -rnE '\b(sorry|admit|native_decide)\b|^\s*axiom\b|unsafe|implemented_by|extern' GerberIso/*.lean witnesses/*.lean 2>/dev/null | grep -vE '^\S+:[0-9]+:\s*(--|/-|`|  `)' | grep -vE 'Audit.lean.*(sorryAx|native_decide)'; then
  echo "check: a hole or a trusted escape in the sources" >&2; exit 1; fi
rm -rf .lake/build
out=$(lake build 2>&1) || { echo "$out"; echo "check: lake build failed" >&2; exit 1; }
echo "$out" | grep -E "depends on axioms|does not depend" | sort | uniq -c | sed 's/^/  /' | awk '{ $1=""; print }' | sort -u > .lake/axioms.txt
n=$(echo "$out" | grep -cE "depends on axioms|does not depend on any axioms")
bad=$(echo "$out" | grep -E "depends on axioms" | grep -E "sorryAx|ofReduceBool|trustCompiler" || true)
other=$(echo "$out" | grep -E "depends on axioms" | sed -E 's/.*\[(.*)\]/\1/' | tr ',' '\n' | sed 's/ //g' | sort -u | grep -vE '^(propext|Quot\.sound|Classical\.choice)$' || true)
[ -z "$bad" ] && [ -z "$other" ] || { echo "$out" | grep "depends on axioms"; echo "check: a non-standard axiom: $bad $other" >&2; exit 1; }
warn=$(echo "$out" | grep -c "warning" || true)
echo "check: lake build green; $n theorems audited, axioms used: $(echo "$out" | grep -E "depends on axioms" | sed -E 's/.*\[(.*)\]/\1/' | tr ',' '\n' | sed 's/ //g' | sort -u | tr '\n' ' '); warnings: $warn"
w=0
for f in witnesses/*.lean; do
  [ -e "$f" ] || continue
  o=$(lake env lean "$f" 2>&1) || { echo "$o" | head -20; echo "check: $f does not check" >&2; exit 1; }
  if echo "$o" | grep -E "error|warning|sorryAx|ofReduceBool|trustCompiler"; then echo "check: $f" >&2; exit 1; fi
  x=$(echo "$o" | grep -E "depends on axioms" | sed -E 's/.*\[(.*)\]/\1/' | tr ',' '\n' | sed 's/ //g' | sort -u | grep -vE '^(propext|Quot\.sound|Classical\.choice)$' || true)
  [ -z "$x" ] || { echo "check: $f: a non-standard axiom: $x" >&2; exit 1; }
  echo "  witness $f: $(echo "$o" | grep -cE "depends on axioms|does not depend") theorems checked by the kernel"
  w=$((w+1))
done
echo "check: $w witness files checked"
