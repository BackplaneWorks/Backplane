#!/bin/bash
# rsync -e wrapper: `rsync -e scripts/boat-ssh.sh SRC bx_id:DEST` reaches the sandbox through `boat ssh` (rsync passes [-l user] host command...).
while [ "${1:-}" = -l ]; do shift 2; done
h=$1; shift
# A copy with rsync's --timeout=N (the remote command has it too): the line is watched, and given up after N seconds without a byte (boat-line.py).
for a in "$@"; do case "$a" in --timeout=*[!0-9]*|--timeout=0) ;; --timeout=[0-9]*) exec python3 -I "$(dirname "$0")/boat-line.py" "${a#*=}" boat --no-update ssh "$h" -- "$@";; esac; done
exec boat --no-update ssh "$h" -- "$@"
