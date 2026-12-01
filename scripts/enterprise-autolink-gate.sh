#!/bin/sh
# Enterprise auto-link (docs/enterprise-autolink.md) is a local-only feature: hub cargo feature `enterprise-autolink` plus the run-time
# switch BACKPLANE_ENTERPRISE_AUTOLINK=1. Its code carries the mark below, so a binary that has it was built with the feature.
# This gate refuses that in anything shipped, the same way release.yml refuses feature e2e-trust.
#
# usage: scripts/enterprise-autolink-gate.sh --repo              the repo's defaults and pipelines never turn it on
#        scripts/enterprise-autolink-gate.sh <binary>...          none of these binaries carries the mark (release.yml, nightly)
#        scripts/enterprise-autolink-gate.sh --expect-on <binary> this binary does carry it (the local E2E's flag-on build)
set -eu
MARK=backplane-enterprise-autolink-enabled
FEATURE=enterprise-autolink
ENV_NAME=BACKPLANE_ENTERPRISE_AUTOLINK
fail() { echo "enterprise-autolink-gate: $*" >&2; exit 1; }
[ $# -gt 0 ] || { sed -n '2,9p' "$0" >&2; exit 2; }

# 0 when the mark is in the file, 1 when it is not; anything else (unreadable file, grep failure) stops the gate
has_mark() {
  [ -f "$1" ] && [ -r "$1" ] || fail "missing or unreadable binary: $1"
  rc=0; grep -aq "$MARK" "$1" || rc=$?
  [ "$rc" -le 1 ] || fail "failed to scan $1 (grep exit $rc)"
  return "$rc"
}

if [ "$1" = --expect-on ]; then
  [ $# -eq 2 ] || fail "--expect-on takes one binary"
  has_mark "$2" || fail "$2 was built without feature $FEATURE"
  echo "enterprise-autolink-gate: $2 carries the mark (feature on, as expected)"; exit 0
fi

if [ "$1" = --repo ]; then
  root=$(cd "$(dirname "$0")/.." && pwd); cd "$root"
  # 1. no crate turns the feature on by default, and none forwards it from another feature
  for toml in native/*/Cargo.toml; do
    awk -v f="$FEATURE" '
      /^\[/ { in_features = ($0 == "[features]") }
      in_features && /^[A-Za-z0-9_-]+[ \t]*=/ {
        name = $0; sub(/[ \t]*=.*/, "", name)
        if (name != f && index($0, "\"" f "\"")) { print FILENAME ": feature " name " turns on " f; bad = 1 }
      }
      END { exit bad }' "$toml" || fail "feature $FEATURE must stay off by default ($toml)"
  done
  # 2. no pipeline, packaging script, installer or service unit builds with the feature or sets the switch. Only this gate, the feature's own
  #    E2E and docs may name them.
  hits=$(git grep -n -I -e "$FEATURE" -e "$ENV_NAME" -- .github deploy scripts build ':!scripts/enterprise-autolink-gate.sh' ':!scripts/enterprise-autolink-e2e*' 2>/dev/null |
    grep -v 'enterprise-autolink-gate\.sh' || true)
  [ -z "$hits" ] || { printf '%s\n' "$hits" >&2; fail "a pipeline or packaging file names $FEATURE / $ENV_NAME (above): it must stay local-only"; }
  # 3. the release build runs this gate on what it built
  grep -q 'enterprise-autolink-gate\.sh' .github/workflows/release.yml || fail "release.yml does not run this gate on its binaries"
  # 4. the mark exists only behind the feature (so its absence from a binary proves the code is not compiled in)
  if git grep -q -e "$MARK" -- native/host/src; then
    git grep -n -e "$MARK" -- native/host/src | while IFS= read -r line; do
      case "$line" in *"cfg(feature = \"$FEATURE\")"*) ;; *) echo "$line" >&2; exit 1;; esac
    done || fail "the mark must sit on a line guarded by #[cfg(feature = \"$FEATURE\")] (above)"
  fi
  echo "enterprise-autolink-gate: repo defaults and pipelines keep $FEATURE off"; exit 0
fi

for bin in "$@"; do
  if has_mark "$bin"; then fail "$bin was built with feature $FEATURE: auto-link must not ship"; fi
  echo "enterprise-autolink-gate: $bin is clean"
done
