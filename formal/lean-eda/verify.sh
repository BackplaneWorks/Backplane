#!/bin/bash
# verify.sh: everything a reviewer needs, in one run, from a clean checkout.
#   1. lake build            the proofs check and the checker program (edacheck) is built
#   2. Audit.lean            every theorem in namespace Eda depends on the three standard axioms only (no sorryAx, no
#                            Lean.ofReduceBool, no axiom of ours), and the sources have no escape hatch
#   3. cargo test formal::   Rust == Lean on the recorded cases, on the same cases through the Lean program just built, and on
#                            the real boards. They are not in the repository: say where they are with FORMAL_ESD_REPO (a clone
#                            of the Open ESD Gun repository), FORMAL_RECEIVER and FORMAL_MINER (each a .kicad_pcb). With all
#                            three set the boards are required; without, their tests say so and are skipped.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.elan/bin:$PATH"
lake build
out=$(lake env lean Audit.lean); echo "$out"; grep -q 'AUDIT OK' <<<"$out"
if grep -rnE '\b(sorry|admit|native_decide|unsafe|implemented_by)\b|^ *(axiom|partial def)\b' Eda Main.lean; then echo "escape hatch in the sources" >&2; exit 1; fi
cd ../../native/host
need=0; [ -n "${FORMAL_ESD_REPO:-}" ] && [ -n "${FORMAL_RECEIVER:-}" ] && [ -n "${FORMAL_MINER:-}" ] && need=1
FORMAL_REQUIRE_LEAN=1 FORMAL_REQUIRE_BOARDS="${FORMAL_REQUIRE_BOARDS:-$need}" BP_NO_BOAT=1 ../../scripts/cargo-q test --locked --offline --bin backplane-hub formal:: -- --nocapture --test-threads=1
