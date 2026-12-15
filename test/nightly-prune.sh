#!/usr/bin/env bash
# Tests the `prune` job script in .github/workflows/nightly.yml against a stub `gh`.
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
[ -f "$here/scripts/lib-bptmp.sh" ] && . "$here/scripts/lib-bptmp.sh"
tmp=$(mktemp -d "${BP_TMP:-${TMPDIR:-/tmp}}/nightly-prune.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

# Extract the exact `run` block from jobs.prune in .github/workflows/nightly.yml so the test cannot drift.
python3 - "$here/.github/workflows/nightly.yml" "$tmp/prune.sh" <<'PY'
import sys, yaml
wf = yaml.safe_load(open(sys.argv[1], encoding="utf-8"))
script = wf["jobs"]["prune"]["steps"][0]["run"]
with open(sys.argv[2], "w", encoding="utf-8") as f:
    f.write(script)
PY
bash -n "$tmp/prune.sh"

# Stub gh reads a scenario directory in STUB_DIR:
#   list_fails: number of initial `gh release list` calls that fail with HTTP 500
#   releases:   newline-separated tags returned by `gh release list` (after jq filter;
#               include non-nightly tags too to verify the bash filter never touches them)
#   del.<tag>:  newline-separated outcomes per attempt for `gh release delete <tag>`:
#               "ok" | "500" | "403" | "422" | "404"
#   tag.<tag>:  newline-separated outcomes per attempt for `gh api -X DELETE repos/.../git/refs/tags/<tag>`:
#               "ok" | "404" | "no_ref" | "403" | "500"
#   calls.log:  appended with each command invoked
mkdir -p "$tmp/bin"
cat > "$tmp/bin/gh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
d=$STUB_DIR
echo "$*" >> "$d/calls.log"

if [ "${1:-}" = "release" ] && [ "${2:-}" = "list" ]; then
  nfile="$d/.list_n"
  n=$(( $(cat "$nfile" 2>/dev/null || echo 0) + 1 ))
  echo "$n" > "$nfile"
  fails=$(cat "$d/list_fails" 2>/dev/null || echo 0)
  if [ "$n" -le "$fails" ]; then
    echo "HTTP 500 (https://api.github.com/repos/BackplaneWorks/Backplane/releases)" >&2
    exit 1
  fi
  cat "$d/releases" 2>/dev/null || true
  exit 0
fi

if [ "${1:-}" = "release" ] && [ "${2:-}" = "delete" ]; then
  tag=$3
  nfile="$d/.del_n.$tag"
  n=$(( $(cat "$nfile" 2>/dev/null || echo 0) + 1 ))
  echo "$n" > "$nfile"
  spec=$(sed -n "${n}p" "$d/del.$tag" 2>/dev/null || true)
  [ -n "$spec" ] || spec=$(tail -n 1 "$d/del.$tag" 2>/dev/null || echo "ok")
  case "$spec" in
    ok)  exit 0 ;;
    500) echo "HTTP 500 (https://api.github.com/repos/BackplaneWorks/Backplane/releases/462547821)" >&2; exit 1 ;;
    403) echo "HTTP 403: Resource not accessible by integration" >&2; exit 1 ;;
    422) echo "HTTP 422: Release is immutable" >&2; exit 1 ;;
    404) echo "release not found" >&2; exit 1 ;;
    *)   echo "unexpected stub spec: $spec" >&2; exit 2 ;;
  esac
fi

if [ "${1:-}" = "api" ] && [ "${2:-}" = "-X" ] && [ "${3:-}" = "DELETE" ]; then
  tag=${4##*/}
  nfile="$d/.tag_n.$tag"
  n=$(( $(cat "$nfile" 2>/dev/null || echo 0) + 1 ))
  echo "$n" > "$nfile"
  spec=$(sed -n "${n}p" "$d/tag.$tag" 2>/dev/null || true)
  [ -n "$spec" ] || spec=$(tail -n 1 "$d/tag.$tag" 2>/dev/null || echo "ok")
  case "$spec" in
    ok)     exit 0 ;;
    404)    echo "HTTP 404: Not Found" >&2; exit 1 ;;
    no_ref) echo "gh: Reference does not exist (HTTP 422)" >&2; exit 1 ;;
    403)    echo "HTTP 403: Protected tag" >&2; exit 1 ;;
    500)    echo "HTTP 500: Internal Server Error" >&2; exit 1 ;;
    *)      echo "unexpected tag stub spec: $spec" >&2; exit 2 ;;
  esac
fi

echo "unexpected gh invocation: $*" >&2
exit 2
SH
chmod +x "$tmp/bin/gh"

fail=0
cases=0
assert_eq() {
  local label=$1 want=$2 got=$3
  cases=$((cases + 1))
  if [ "$want" != "$got" ]; then
    echo "FAIL [$label]: want '$want', got '$got'" >&2
    fail=1
  fi
}
assert_contains() {
  local label=$1 needle=$2 hay=$3
  cases=$((cases + 1))
  if ! printf '%s' "$hay" | grep -qF -- "$needle"; then
    echo "FAIL [$label]: expected output to contain '$needle', got:" >&2
    printf '%s\n' "$hay" >&2
    fail=1
  fi
}
assert_not_contains() {
  local label=$1 needle=$2 hay=$3
  cases=$((cases + 1))
  if printf '%s' "$hay" | grep -qF -- "$needle"; then
    echo "FAIL [$label]: expected output NOT to contain '$needle', got:" >&2
    printf '%s\n' "$hay" >&2
    fail=1
  fi
}

run_case() {
  local d=$1
  env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY="BackplaneWorks/Backplane" PRUNE_RETRY_DELAY=0 STUB_DIR="$d" bash "$tmp/prune.sh"
}

write_17_nightlies_plus_others() {
  local d=$1
  cat > "$d/releases" <<'EOF'
v0.17.1
v0.17.0
v0.17.2-beta.1
v0.17.2-nightly.20261215.2
v0.17.2-nightly.20261215.1
v0.17.2-nightly.20261213.1
v0.17.2-nightly.20261212.2
v0.17.2-nightly.20261212.1
v0.16.6-nightly.20261211.2
v0.16.6-nightly.20261211.1
v0.16.6-nightly.20261210.1
v0.16.6-nightly.20261209.2
v0.16.6-nightly.20261209.1
v0.16.6-nightly.20261208.2
v0.16.6-nightly.20261208.1
v0.16.6-nightly.20261130.1
v0.16.5-nightly.20261129.2
v0.16.5-nightly.20261129.1
v0.16.5-nightly.20261128.2
v0.16.5-nightly.20261128.1
v0.16.5
EOF
}

# Case 1: mixed outcomes beyond newest 14:
#   - 15th (20261129.1): transient 500 then ok on attempt 2
#   - 16th (20261128.2): persistent 500 across all 3 attempts -> warning, does not fail job
#   - 17th (20261128.1): ok on attempt 1 -> still pruned despite 16th failing
c1="$tmp/c1"; mkdir -p "$c1"
write_17_nightlies_plus_others "$c1"
printf '500\nok\n' > "$c1/del.v0.16.5-nightly.20261129.1"
printf '500\n500\n500\n' > "$c1/del.v0.16.5-nightly.20261128.2"
printf 'ok\n' > "$c1/del.v0.16.5-nightly.20261128.1"
rc=0; out=$(run_case "$c1" 2>&1) || rc=$?
assert_eq "c1 exit" "0" "$rc"
assert_eq "c1 20261129.1 attempts" "2" "$(cat "$c1/.del_n.v0.16.5-nightly.20261129.1")"
assert_eq "c1 20261128.2 attempts" "3" "$(cat "$c1/.del_n.v0.16.5-nightly.20261128.2")"
assert_eq "c1 20261128.1 attempts" "1" "$(cat "$c1/.del_n.v0.16.5-nightly.20261128.1")"
assert_contains "c1 pruned 15th" "pruned v0.16.5-nightly.20261129.1" "$out"
assert_contains "c1 warned 16th" "::warning::failed to prune nightly v0.16.5-nightly.20261128.2 after 3 attempts: HTTP 500" "$out"
assert_contains "c1 pruned 17th" "pruned v0.16.5-nightly.20261128.1" "$out"
assert_contains "c1 summary" "prune summary: 2 pruned, 1 failed" "$out"
calls=$(cat "$c1/calls.log")
assert_not_contains "c1 never touches stable v0.17.1" "delete v0.17.1" "$calls"
assert_not_contains "c1 never touches stable v0.16.5" "delete v0.16.5 " "$calls"
assert_not_contains "c1 never touches beta" "delete v0.17.2-beta.1" "$calls"
assert_not_contains "c1 keeps 14th nightly" "delete v0.16.5-nightly.20261129.2" "$calls"

# Case 2: non-retryable 403/422 fails fast (1 attempt each) and 404 after partial delete cleans up tag
c2="$tmp/c2"; mkdir -p "$c2"
write_17_nightlies_plus_others "$c2"
printf '422\n' > "$c2/del.v0.16.5-nightly.20261129.1"
printf '403\n' > "$c2/del.v0.16.5-nightly.20261128.2"
printf '500\n404\n' > "$c2/del.v0.16.5-nightly.20261128.1"
printf 'ok\n' > "$c2/tag.v0.16.5-nightly.20261128.1"
rc=0; out=$(run_case "$c2" 2>&1) || rc=$?
assert_eq "c2 exit" "0" "$rc"
assert_eq "c2 422 single attempt" "1" "$(cat "$c2/.del_n.v0.16.5-nightly.20261129.1")"
assert_eq "c2 403 single attempt" "1" "$(cat "$c2/.del_n.v0.16.5-nightly.20261128.2")"
assert_eq "c2 partial-delete tag cleanup" "1" "$(cat "$c2/.tag_n.v0.16.5-nightly.20261128.1")"
assert_contains "c2 422 warning" "::warning::could not prune nightly v0.16.5-nightly.20261129.1 (non-retryable):" "$out"
assert_contains "c2 403 warning" "::warning::could not prune nightly v0.16.5-nightly.20261128.2 (non-retryable):" "$out"
assert_contains "c2 tag cleaned" "pruned v0.16.5-nightly.20261128.1 (release already deleted; cleaned up tag)" "$out"
assert_contains "c2 summary" "prune summary: 1 pruned, 2 failed" "$out"

# Case 3: 404 with tag already gone ("Reference does not exist" HTTP 422) counts as pruned, not failed
c3="$tmp/c3"; mkdir -p "$c3"
write_17_nightlies_plus_others "$c3"
printf '404\n' > "$c3/del.v0.16.5-nightly.20261129.1"
printf 'no_ref\n' > "$c3/tag.v0.16.5-nightly.20261129.1"
printf 'ok\n' > "$c3/del.v0.16.5-nightly.20261128.2"
printf 'ok\n' > "$c3/del.v0.16.5-nightly.20261128.1"
rc=0; out=$(run_case "$c3" 2>&1) || rc=$?
assert_eq "c3 exit" "0" "$rc"
assert_contains "c3 already deleted" "pruned v0.16.5-nightly.20261129.1 (already deleted)" "$out"
assert_contains "c3 summary" "prune summary: 3 pruned, 0 failed" "$out"

# Case 4: transient list failure retries and succeeds; persistent list failure warns and exits 0
c4="$tmp/c4"; mkdir -p "$c4"
echo 2 > "$c4/list_fails"
printf 'v0.17.2-nightly.20261215.1\n' > "$c4/releases"
rc=0; out=$(run_case "$c4" 2>&1) || rc=$?
assert_eq "c4 transient list exit" "0" "$rc"
assert_eq "c4 list attempts" "3" "$(cat "$c4/.list_n")"
assert_contains "c4 summary" "prune summary: 0 pruned, 0 failed" "$out"

c5="$tmp/c5"; mkdir -p "$c5"
echo 5 > "$c5/list_fails"
rc=0; out=$(run_case "$c5" 2>&1) || rc=$?
assert_eq "c5 persistent list exit" "0" "$rc"
assert_eq "c5 list attempts" "3" "$(cat "$c5/.list_n")"
assert_contains "c5 list warning" "::warning::failed to list releases for nightly prune after 3 attempts:" "$out"

# Case 6: empty release list (0 nightlies) exits 0 without deleting anything
c6="$tmp/c6"; mkdir -p "$c6"
printf 'v0.17.1\nv0.17.0\n' > "$c6/releases"
rc=0; out=$(run_case "$c6" 2>&1) || rc=$?
assert_eq "c6 exit" "0" "$rc"
assert_contains "c6 summary" "prune summary: 0 pruned, 0 failed" "$out"
assert_not_contains "c6 no delete calls" "release delete" "$(cat "$c6/calls.log")"

if [ "$fail" = 0 ]; then
  echo "nightly-prune: ok ($cases assertions)"
fi
exit "$fail"
