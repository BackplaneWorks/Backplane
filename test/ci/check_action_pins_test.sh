#!/bin/sh
# Regression tests for scripts/check-action-pins.sh: the repository passes, and each kind of unpinned `uses:` fails (F-015).
set -eu
here=$(cd "$(dirname "$0")/../.." && pwd)
check="$here/scripts/check-action-pins.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }
sha=0123456789abcdef0123456789abcdef01234567
t=$(mktemp -d "${TMPDIR:-/tmp}/action-pins.XXXXXX"); trap 'rm -rf "$t"' EXIT

sh "$check" "$here" > /dev/null || fail "the repository's own workflows do not pass"

case_root() { rm -rf "$t/r"; mkdir -p "$t/r/.github/workflows" "$t/r/.github/actions/a"
  cat > "$t/r/.github/workflows/ok.yml" <<EOF
jobs:
  call:
    uses: ./.github/workflows/other.yml
  j:
    steps:
      - uses: actions/checkout@$sha # v4.4.0
      - name: x
        uses: "azure/login@$sha"   # v2.3.1
      - uses: github/codeql-action/init@$sha
      - uses: docker://alpine@sha256:$sha$(echo $sha | cut -c1-24)
      - run: echo "uses: not-a-step@v1"
EOF
  echo "runs: {using: composite, steps: []}" > "$t/r/.github/actions/a/action.yml"; }

case_root
sh "$check" "$t/r" > /dev/null || fail "a clean synthetic tree is refused"

bad() { # $1 file under .github, $2 the uses: line
  case_root; printf '%s\n' "$2" >> "$t/r/.github/$1"
  if out=$(sh "$check" "$t/r" 2>&1); then fail "accepted: $2 in $1"; fi
  echo "$out" | grep -q "not pinned\|cannot read" || fail "no file:line report for: $2 ($out)"
}
bad workflows/ok.yml      "      - uses: azure/login@v2"
bad workflows/ok.yml      "      - uses: azure/trusted-signing-action@v0 # v0.5.11"
bad workflows/ok.yml      "        uses: actions/checkout@main"
bad workflows/ok.yml      "      - uses: actions/checkout@3d3c42e"
bad workflows/ok.yml      "      - uses: actions/checkout@3D3C42E5AAC5BA805825DA76410C181273BA90B1"
bad workflows/ok.yml      "      - uses: actions/checkout"
bad workflows/ok.yml      "      - uses: 'actions/checkout@v4'"
bad workflows/ok.yml      "      - uses: docker://alpine:3.20"
bad workflows/ok.yml      "    uses: other-org/repo/.github/workflows/x.yml@main"
bad workflows/ok.yml      "      - {uses: actions/checkout@v4}"
bad workflows/ok.yml      "      - { name: x, uses: actions/checkout@$sha }"
bad workflows/ok.yml      "    steps: [{uses: actions/checkout@v4}]"
bad workflows/ok.yml      "  k: {uses: o/r/.github/workflows/x.yml@main}"
bad workflows/ok.yml      "      - &a uses: actions/checkout@v4"
bad workflows/ok.yml      "      - !!str uses: actions/checkout@v4"
bad workflows/ok.yml      "      - ? uses"
bad actions/a/action.yml  "    - uses: actions/setup-node@v4"
case_root; printf 'jobs:\n  j:\n    steps:\n      - uses: actions/cache@v4\n' > "$t/r/.github/workflows/new.yaml"
sh "$check" "$t/r" > /dev/null 2>&1 && fail "a .yaml workflow is not checked"
case_root; printf -- '- uses: actions/cache@v4\n' > "$t/r/.github/workflows/a b*.yml"
out=$(sh "$check" "$t/r" 2>&1) && fail "a workflow with a space in its name is not checked"
echo "$out" | grep -q "a b\*.yml:1: not pinned" || fail "no report for a workflow with a space in its name ($out)"
echo "check_action_pins_test: ok"
