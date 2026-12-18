#!/bin/bash
# The live cross-machine swarm run, on a Boat box (nothing is built or run here): two real hubs linked as two machines, members on both,
# an outage of each, a guard, a synthesis (test/e2e/swarm_xmachine_two_hub.py), with the desktop and web clients' pictures of each state.
#   test/e2e/boat-swarm-xmachine-job.sh
# The job's folder (scripts/boat-job.sh names it, first and last line) holds job.log and artifacts/swarm-xmachine/ (the pictures, each
# hub's log, boards.json: both boards at the end).
set -u; cd "$(dirname "$0")/../.." || exit 1
exec scripts/boat-job.sh --timeout "${XSWARM_TIMEOUT:-3300}" --wait "${XSWARM_WAIT:-2400}" --artifact out/swarm-xmachine -- bash test/e2e/swarm_xmachine_boat_inner.sh
