# Sourced (bash) by every script that reaches a Boat box with `boat ssh`, `boat scp` or rsync over scripts/boat-ssh.sh. Boat's CLI signs in
# with an ed25519 key (~/.ssh/ascii_box_ed25519) and runs the ssh and scp it finds on PATH. A ~/.ssh/config whose `Host *` sets
# PubkeyAcceptedAlgorithms without ssh-ed25519 (a hardened list) makes ssh never offer that key: "Permission denied (publickey)" on every
# box (Dec 11: the bare gate and the build offload stopped). boat-shim/ puts ssh-ed25519 back for the commands these scripts start (the
# command line wins over the config); the person's ssh config is never changed.
case ":$PATH:" in *":$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/boat-shim:"*) ;; *) PATH="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/boat-shim:$PATH"; export PATH;; esac
