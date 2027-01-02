#!/bin/sh
# The CI runner inside the desktop session of its own account, so that a job may open windows: launchd starts this as root (the daemon of
# scripts/runners/setup-macos.sh --daemon --desktop), and it waits for that account to be signed in, which automatic login does at boot. No session, no
# runner: it stays offline, where scripts/runner-check.sh says so, instead of failing every job that draws.
set -eu
user=${1:?account}; root=${2:?runner root}; uid=$(id -u "$user"); said=
until launchctl print "gui/$uid" > /dev/null 2>&1 && ps -axo uid=,comm= | grep -q "^ *$uid .*/Dock$"; do
  [ -n "$said" ] || { echo "$(date): waiting for $user's desktop session"; said=1; }
  sleep 5
done
cd "$root/runner"
exec launchctl asuser "$uid" sudo -u "$user" -H ./run.sh
