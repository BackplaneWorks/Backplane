#!/bin/sh
# A GitHub Actions runner on one of our Macs (the Mac mini), as a launchd agent of the account that runs this (docs/ci.md).
#
#   scripts/runners/setup-macos.sh [--role ci|signing] [options]            say what would be done; every file it would install goes to a staging directory
#   scripts/runners/setup-macos.sh --apply [--role ci|signing] [options]    do it. Safe to run again.
#   scripts/runners/setup-macos.sh [--role R] status                        the agent, the runner's registration, the disk
#   scripts/runners/setup-macos.sh --apply [--role R] uninstall             stop and remove the agent (--token-file: also unregister)
#
# Two roles, two runners, and never one account for both (scripts/runner-guard.sh):
#   ci       labels self-hosted, macos, arm64, backplane. ci.yml's macOS jobs: main, and this repository's own pull requests. It must run in an
#            account that holds nothing worth taking: this script refuses an account with the signing keychain, ~/.bp-sign or an App Store Connect
#            key in it. Make a standard (not admin) account for it, sign it in once (a launchd agent runs in a login session; set automatic login),
#            and run this there. Its builds get a home of their own (<root>/home), so they read no settings of the account either.
#   signing  labels self-hosted, macos, arm64, backplane-signing. testflight.yml, and release.yml and nightly.yml when RELEASE_MAC_RUNNER or
#            NIGHTLY_MAC_RUNNER name the label. The account that has the signing identity (docs/ios-build.md). It takes no pull request, whoever
#            wrote it, and no ci.yml job.
# Both: hooks in <root>/hooks (runner-guard.sh with its roles file; job-completed.sh deletes the checkout after every job), the runner and sccache
# fetched by pinned sha256, low priority (launchd: Background, nice 10, low-priority IO), and every heavy step waits on the Mac's own build lock
# (/tmp/bp-mac-heavy.lockf), as scripts/mac-build.sh does, so a job and a lane's build never run at once.
# Registration needs a token only a repo admin can make; nothing is registered without --token-file (removed once used, never printed):
#   gh api -X POST repos/BackplaneWorks/Backplane/actions/runners/registration-token -q .token | ssh MAC 'umask 077; cat > ~/.bp-reg'
#   ssh MAC 'sh bp-setup/scripts/runners/setup-macos.sh --apply --role ci --token-file ~/.bp-reg'
set -eu
here=$(cd "$(dirname "$0")" && pwd)
REPO_URL=https://github.com/BackplaneWorks/Backplane
RUNNER_V=2.338.2; RUNNER_SHA=25a065af409ffa317ab4d5a3b614dd15fc9c40f2172bc1b35a1b1258e919a388        # actions-runner-osx-arm64
SCCACHE_V=0.19.0; SCCACHE_SHA=a35a0b7d622618774bc1bb8102d72562dfb21e619f88b153b370d7f89bc286af     # sccache aarch64-apple-darwin

apply=0; cmd=install; role=ci; root=; name=; token_file=; stage=
die() { echo "setup-macos: $*" >&2; exit 1; }
while [ $# -gt 0 ]; do
  case "$1" in
    --apply) apply=1;;
    --role) role=${2:?}; shift;;
    --root) root=${2:?}; shift;;
    --name) name=${2:?}; shift;;
    --token-file) token_file=${2:?}; shift;;
    --stage) stage=${2:?}; shift;;
    install|status|uninstall) cmd=$1;;
    -h|--help) sed -n '2,/^set -eu/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0;;
    *) die "unknown argument $1 (see --help)";;
  esac
  shift
done
case "$role" in
  ci) roles=ci; label=backplane;;
  signing) roles="release nightly testflight"; label=backplane-signing;;
  *) die "--role takes ci or signing";;
esac
[ -n "$root" ] || root=$HOME/bp-runner-$role
[ -n "$name" ] || name=$(hostname -s 2>/dev/null | tr -c 'A-Za-z0-9._\n-' '-')-$role
case "$root" in /*) ;; *) die "--root must be an absolute path";; esac
case "$name" in *[!A-Za-z0-9._-]*|'') die "--name takes letters, digits, . _ -";; esac
[ -z "$token_file" ] || [ -s "$token_file" ] || die "--token-file $token_file is missing or empty"
agent=works.backplane.runner.$role; plist=$HOME/Library/LaunchAgents/$agent.plist; uid=$(id -u)

if [ "$apply" = 1 ]; then
  if [ "$(uname -s)" != Darwin ] || [ "$(uname -m)" != arm64 ]; then die "--apply runs on an Apple silicon Mac (this is $(uname -s) $(uname -m)); without it, this is a dry run anywhere"; fi
fi
if [ "$role" = ci ]; then
  # the tier wall on a Mac: CI code and the signing identity never share an account
  for f in "$HOME/.bp-sign" "$HOME/backplane-ios/signing.env" "$HOME/Library/Keychains/backplane-signing.keychain-db"; do
    [ ! -e "$f" ] || die "this account has signing material ($f): the ci role runs pull-request code and must be in an account of its own, without it (see --help)"
  done
fi
run() { if [ "$apply" = 1 ]; then "$@"; else echo "would run: $*"; fi; }

if [ "$cmd" = status ]; then
  launchctl print "gui/$uid/$agent" 2>/dev/null | grep -E "state =|pid =|last exit code" || echo "$agent: not loaded"
  if [ -f "$root/runner/.runner" ]; then echo "registered: $root/runner"; else echo "not registered"; fi
  df -h "$HOME" | sed -n 2p
  exit 0
fi
if [ "$cmd" = uninstall ]; then
  run launchctl bootout "gui/$uid/$agent"
  run rm -f "$plist"
  if [ -n "$token_file" ]; then
    run sh -c "cd '$root/runner' && ./config.sh remove --token \"\$(cat '$token_file')\""
    run rm -f "$token_file"
  fi
  echo "setup-macos: removed the agent; $root is left for you to delete"
  exit 0
fi

# ---- every file that gets installed, staged first
[ -n "$stage" ] || stage=$(mktemp -d "${TMPDIR:-/tmp}/bp-runner-stage.XXXXXX")
mkdir -p "$stage/hooks"
cp "$here/../runner-guard.sh" "$here/job-completed.sh" "$stage/hooks/"; chmod 755 "$stage/hooks/runner-guard.sh" "$stage/hooks/job-completed.sh"
echo "$roles" > "$stage/hooks/runner-guard.roles"
{
  echo "ACTIONS_RUNNER_HOOK_JOB_STARTED=$root/hooks/runner-guard.sh"
  echo "ACTIONS_RUNNER_HOOK_JOB_COMPLETED=$root/hooks/job-completed.sh"
  echo "DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer"
  echo "HOMEBREW_NO_AUTO_UPDATE=1"
  echo "HOMEBREW_NO_INSTALL_CLEANUP=1"
  echo "BACKPLANE_KICAD_NO_SYSTEM=1"
  echo "LANG=en_US.UTF-8"
  if [ "$role" = ci ]; then
    # a home, toolchain and caches of the runner's own: a build reads and changes nothing of the account's
    echo "HOME=$root/home"
    echo "CARGO_HOME=$root/cache/cargo"
    echo "RUSTUP_HOME=$root/cache/rustup"
    echo "KICAD_CONFIG_HOME=$root/home/kicad-config"
    echo "KICAD_DOCUMENTS_HOME=$root/home/kicad-documents"
    echo "BP_CI_CACHE=$root/cache"
    echo "BP_CI_MIN_FREE_GB=40"
    echo "SCCACHE_CACHE_SIZE=30G"
    echo "PATH=$root/cache/cargo/bin:$root/tools/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
  else
    # the signing identity, its profiles and the App Store Connect key are in this account's own home: it stays the home
    echo "PATH=$HOME/.cargo/bin:$root/tools/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
  fi
} > "$stage/env"
cat > "$stage/$agent.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$agent</string>
  <key>ProgramArguments</key><array><string>$root/runner/run.sh</string></array>
  <key>WorkingDirectory</key><string>$root/runner</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>15</integer>
  <key>ProcessType</key><string>Background</string>
  <key>LowPriorityIO</key><true/>
  <key>Nice</key><integer>10</integer>
  <key>StandardOutPath</key><string>$root/runner.log</string>
  <key>StandardErrorPath</key><string>$root/runner.log</string>
</dict></plist>
EOF
echo "setup-macos: runner $name, role $role (takes: $roles), labels self-hosted,macos,arm64,$label, in $root"
echo "setup-macos: files staged in $stage"
if command -v plutil >/dev/null 2>&1; then plutil -lint "$stage/$agent.plist" >/dev/null || die "the staged plist does not parse"; fi

# ---- the machine
run mkdir -p "$root/hooks" "$root/runner" "$root/tools/bin" "$root/cache/sccache" "$root/cache/target" "$root/home" "$HOME/Library/LaunchAgents"
# shellcheck disable=SC2016  # a script for sh -c: its $1..$3 are its own
fetch='set -eu; url=$1; sha=$2; out=$3; [ -f "$out" ] && [ "$(shasum -a 256 "$out" | cut -d" " -f1)" = "$sha" ] && exit 0; curl -sSfLo "$out" "$url"; [ "$(shasum -a 256 "$out" | cut -d" " -f1)" = "$sha" ] || { rm -f "$out"; echo "sha256 mismatch: $url" >&2; exit 1; }'
run sh -c "$fetch" fetch "https://github.com/actions/runner/releases/download/v$RUNNER_V/actions-runner-osx-arm64-$RUNNER_V.tar.gz" "$RUNNER_SHA" "$root/tools/runner.tgz"
run sh -c "[ -x '$root/runner/run.sh' ] || tar -xzf '$root/tools/runner.tgz' -C '$root/runner'"
run sh -c "$fetch" fetch "https://github.com/mozilla/sccache/releases/download/v$SCCACHE_V/sccache-v$SCCACHE_V-aarch64-apple-darwin.tar.gz" "$SCCACHE_SHA" "$root/tools/sccache.tgz"
run sh -c "tar -xzf '$root/tools/sccache.tgz' -C '$root/tools' && install -m 755 '$root/tools/sccache-v$SCCACHE_V-aarch64-apple-darwin/sccache' '$root/tools/bin/sccache'"
if [ "$role" = ci ]; then
  run env "RUSTUP_HOME=$root/cache/rustup" "CARGO_HOME=$root/cache/cargo" sh -c "[ -x '$root/cache/cargo/bin/rustup' ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain stable"
fi
for f in runner-guard.sh job-completed.sh; do run install -m 555 "$stage/hooks/$f" "$root/hooks/$f"; done
run install -m 444 "$stage/hooks/runner-guard.roles" "$root/hooks/runner-guard.roles"
run install -m 644 "$stage/env" "$root/runner/.env"
if [ -n "$token_file" ]; then
  # a runner registered before is unregistered first (config.sh refuses to configure one twice)
  run sh -c "cd '$root/runner' && { [ ! -f .runner ] || ./config.sh remove --token \"\$(cat '$token_file')\" || true; } && ./config.sh --unattended --url $REPO_URL --token \"\$(cat '$token_file')\" --name '$name' --labels '$label' --work _work --replace"
  run rm -f "$token_file"
fi
run install -m 644 "$stage/$agent.plist" "$plist"
if [ "$apply" = 1 ] && [ ! -f "$root/runner/.runner" ]; then
  echo "setup-macos: the runner is not registered (run again with --token-file): the agent is installed, not started"
else
  run sh -c "launchctl bootout 'gui/$uid/$agent' 2>/dev/null; launchctl bootstrap 'gui/$uid' '$plist'"
fi
if [ "$apply" = 1 ]; then echo "setup-macos: done. scripts/runners/setup-macos.sh --role $role status (docs/ci.md says which repo variable turns it on)"
else echo "setup-macos: dry run, nothing was changed. Run again with --apply."; fi
