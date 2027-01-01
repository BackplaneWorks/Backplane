#!/bin/sh
# actionlint (with shellcheck, when installed, over every `run:` script) on the workflows that are kept clean of findings: the ones a pull request
# starts on our machines' say-so and the ones that sign or publish from them. The older workflows carry style notes of their own and are not in the
# list; add a workflow here when it is clean, and write new ones clean.
#   scripts/lint-workflows.sh           uses actionlint from PATH, or fetches the pinned release (sha256 checked) into a temp directory
set -eu
cd "$(dirname "$0")/.."
FILES=".github/workflows/ci.yml .github/workflows/ci-hub.yml .github/workflows/testflight.yml .github/workflows/nightly.yml
  .github/workflows/browser-e2e.yml .github/workflows/e2e-sizes.yml .github/workflows/studio-live-e2e.yml .github/workflows/windows-install.yml"
V=1.7.7; SHA=023070a287cd8cccd71515fedc843f1985bf96c436b7effaecce67290e7e0757   # actionlint_${V}_linux_amd64.tar.gz
al=$(command -v actionlint 2>/dev/null || true)
if [ -z "$al" ]; then
  [ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || { echo "lint-workflows: no actionlint on PATH (the pinned download is for Linux x86_64)" >&2; exit 1; }
  d=$(mktemp -d "${TMPDIR:-/tmp}/actionlint.XXXXXX"); trap 'rm -rf "$d"' EXIT
  curl -sSfLo "$d/al.tgz" "https://github.com/rhysd/actionlint/releases/download/v$V/actionlint_${V}_linux_amd64.tar.gz"
  echo "$SHA  $d/al.tgz" | sha256sum -c --quiet -
  tar -xzf "$d/al.tgz" -C "$d" actionlint; al="$d/actionlint"
fi
# shellcheck disable=SC2086  # a list of files
"$al" $FILES
echo "lint-workflows: ok ($("$al" -version | head -1); $(command -v shellcheck >/dev/null 2>&1 && echo "with shellcheck" || echo "no shellcheck here"))"
