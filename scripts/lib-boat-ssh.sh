# Sourced (bash) by every script that reaches a Boat box with `boat ssh`, `boat scp` or rsync over scripts/boat-ssh.sh. Boat's CLI signs in
# with an ed25519 key (~/.ssh/ascii_box_ed25519) and runs the ssh and scp it finds on PATH. A ~/.ssh/config whose `Host *` sets
# PubkeyAcceptedAlgorithms without ssh-ed25519 (a hardened list) makes ssh never offer that key: "Permission denied (publickey)" on every
# box (Dec 11: the bare gate and the build offload stopped). boat-shim/ puts ssh-ed25519 back for the commands these scripts start (the
# command line wins over the config); the person's ssh config is never changed.
# Only one such folder is on PATH: this one replaces another worktree's (a script of one worktree that builds in another).
_bp_shim=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/boat-shim; . "$_bp_shim/real.sh"; _bp_path=$_bp_shim
while IFS= read -r -d : _bp_dir; do bp_is_shim "$_bp_dir" || _bp_path=$_bp_path:$_bp_dir; done <<< "$PATH:"
PATH=$_bp_path; export PATH; unset _bp_shim _bp_path _bp_dir
