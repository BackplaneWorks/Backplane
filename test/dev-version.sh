#!/bin/bash
# Exercise the same tags as dev-build, without depending on the clone's releases.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/lib-bptmp.sh"
d=$(mktemp -d "$BP_TMP/dev-version.XXXXXX")
trap 'rm -rf "$d"' EXIT
cd "$d"
git init -q -b main
git config user.name Test
git config user.email person@example.com
git config commit.gpgsign false
mkdir -p native/host
printf '[package]\nversion = "0.17.1"\n' > native/host/Cargo.toml
git add native/host/Cargo.toml
git commit -qm package
expect_version() {
  got=$(python3 "$root/scripts/dev-version.py" "$d" "$(git rev-parse --short HEAD)")
  [ "$got" = "$1" ] || { echo "expected $1, got $got" >&2; exit 1; }
}
expect_version 0.17.1
git tag v0.16.8
git tag v0.17.1-nightly.20261215.1
git tag v9.0.0-other
expect_version 0.17.1
git switch -qc release
git commit -qm 'another branch' --allow-empty
git tag v0.18.0
git switch -q main
git tag v0.17.3-nightly.20261216.3
git commit -qm 'ahead of the published nightly' --allow-empty
expect_version 0.17.3-nightly.20261216.3
git tag v0.17.3-nightly.20261216.10
expect_version 0.17.3-nightly.20261216.10
git tag v0.17.3
expect_version 0.17.3
echo 'dev version checks passed'
