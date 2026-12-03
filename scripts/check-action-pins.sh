#!/bin/sh
# Fails when a GitHub Actions workflow or composite action uses an external action that is not pinned to a full commit SHA (F-012, F-015).
# usage: scripts/check-action-pins.sh [ROOT]        ROOT defaults to the repository top level
#   Checked: ROOT/.github/workflows/*.yml|*.yaml and every *.yml|*.yaml under ROOT/.github/actions/.
#   Accepted `uses:` values:
#     owner/repo[/path]@<40 lowercase hex>   (write the tag as a trailing comment, `# v2.3.1`, so Dependabot keeps tracking it)
#     ./local/path                          (an action or reusable workflow in this repository)
#     docker://image@sha256:<64 lowercase hex>
#   Anything else (a tag, a branch, a short SHA, an unpinned docker image, an expression) is reported with file:line and the script exits 1.
set -eu
root=${1:-$(git rev-parse --show-toplevel)}
files=$(
  { ls "$root"/.github/workflows/*.yml "$root"/.github/workflows/*.yaml 2>/dev/null || true
    [ -d "$root/.github/actions" ] && find "$root/.github/actions" -type f \( -name '*.yml' -o -name '*.yaml' \) || true; } | sort -u
)
[ -n "$files" ] || { echo "check-action-pins: no workflow files under $root/.github" >&2; exit 1; }
bad=0
for f in $files; do
  # `uses:` as a step key (`- uses: x`, `uses: x`) or a job-level reusable workflow; quotes and a trailing comment are stripped
  out=$(awk -v file="${f#"$root"/}" '
    /^[[:space:]]*(-[[:space:]]+)?["\047]?uses["\047]?[[:space:]]*:/ {
      v = $0
      sub(/^[[:space:]]*(-[[:space:]]+)?["\047]?uses["\047]?[[:space:]]*:[[:space:]]*/, "", v)
      sub(/[[:space:]]+#.*$/, "", v)
      sub(/[[:space:]]+$/, "", v)
      gsub(/^["\047]|["\047]$/, "", v)
      if (v ~ /^\.\//) next
      # length() rather than {n}: mawk (Ubuntu runners) has no interval expressions
      at = 0; for (i = length(v); i > 0; i--) if (substr(v, i, 1) == "@") { at = i; break }
      name = substr(v, 1, at - 1); ref = substr(v, at + 1)
      if (at > 0 && name ~ /^docker:\/\/[^@[:space:]]+$/ && ref ~ /^sha256:[0-9a-f]+$/ && length(ref) == 71) next
      if (at > 0 && name ~ /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.\/-]+$/ && ref ~ /^[0-9a-f]+$/ && length(ref) == 40) next
      printf "%s:%d: not pinned to a 40-character commit SHA: %s\n", file, NR, v
    }' "$f")
  [ -z "$out" ] || { echo "$out" >&2; bad=1; }
done
if [ "$bad" = 1 ]; then
  echo "check-action-pins: FAILED: pin every external action to a full commit SHA with its tag as a comment, e.g. uses: owner/repo@<sha> # v1.2.3 (git ls-remote --tags https://github.com/owner/repo; take the ^{} commit of an annotated tag)" >&2
  exit 1
fi
echo "check-action-pins: every external action is pinned to a commit SHA ($(echo "$files" | wc -l | tr -d ' ') files)"
