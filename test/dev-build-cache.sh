#!/bin/bash
# Exercise the stock land-gate and dev-build cache contract in a tiny local repo.
set -euo pipefail
here=$(git rev-parse --show-toplevel)
. "$here/scripts/lib-bptmp.sh"
d=$(mktemp -d "$BP_TMP/gate-cache.XXXXXX")
trap 'rm -rf "$d"' EXIT
export ROOT=$d/repo BP_GATE_OK=$d/results BP_NO_BOAT=1
unset RUSTFLAGS RUSTC RUSTC_WRAPPER LAND_GATE_CARGO LAND_GATE_WINCHECK
mkdir -p "$ROOT"/{scripts,native/{gpui,host}/src,web/src}
cd "$ROOT"
git init -q
cp "$here"/scripts/{land-gate.sh,lib-gate-cache.sh,hub-outside-files.py,gate-skip.txt} scripts/
cat > scripts/cargo-q <<'SH'
#!/bin/bash
. ../../scripts/lib-gate-cache.sh
[ "${BP_TEST_REPORT_COMPILER:-}" = 1 ] && echo "gate-compiler: ${FAKE_VERSION:-$(gate_compiler)}"
echo "test result: ok. 5 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out"
exit "${TEST_RC:-0}"
SH
echo 'exit "${WIN_RC:-0}"' > scripts/windows-check.sh
chmod +x scripts/cargo-q
echo '#[path = "../../host/src/shared.rs"] mod shared;' > native/gpui/src/main.rs
mkdir -p native/guard/src
touch native/guard/src/scripts.rs native/{host,gpui,guard}/Cargo.toml native/host/src/{shared,main}.rs
snapshot() { git add .; git commit -qm fixture; }
snapshot
export LAND_GATE_BASE=$(git rev-parse HEAD)
echo 'fn test() {}' >> native/host/src/main.rs
snapshot
. scripts/lib-gate-cache.sh
declare -A KEY
gate_keys
hub=${KEY[hub]}; window=${KEY[window]}; guard=${KEY[guard]}; guard_build=${KEY[guard_build]}
absent() { if gok_get hub "$hub"; then echo "unexpected pass" >&2; exit 1; fi; }
gate() { bash scripts/land-gate.sh > "$d/log" 2>&1; }
if TEST_RC=1 gate; then exit 1; fi
absent
if WIN_RC=1 gate; then exit 1; fi
absent
FAKE_VERSION=different gate
absent
LAND_GATE_CARGO=$ROOT/scripts/cargo-q gate
absent
gate
gok_get guard "$guard" | grep -q '5 passed, 0 failed, 1 ignored (land-gate)'
gok_get hub "$hub" | grep -q '5 passed, 0 failed, 1 ignored (land-gate)'
# A pass never skips the next merge gate.
if TEST_RC=1 gate; then exit 1; fi
echo '// local' >> native/gpui/src/main.rs
if gate_keys; then exit 1; fi
snapshot
gate_keys
[ "${KEY[hub]}" = "$hub" ] && [ "${KEY[window]}" != "$window" ] || exit 1
[ "${KEY[guard]}" != "$guard" ] && [ "${KEY[guard_build]}" = "$guard_build" ] || exit 1
window=${KEY[window]}
echo 'new input' > web/src/style.css
snapshot
gate_keys
[ "${KEY[hub]}" != "$hub" ] && [ "${KEY[window]}" = "$window" ] || exit 1
hub=${KEY[hub]}
echo '// shared' >> native/host/src/shared.rs
snapshot
gate_keys
[ "${KEY[hub]}" != "$hub" ] && [ "${KEY[window]}" != "$window" ] || exit 1
guard=${KEY[guard]}
mkdir -p tools
echo 'exit 0' > tools/helper.sh
snapshot
gate_keys
[ "${KEY[guard]}" != "$guard" ] || exit 1
touch untracked
if gate_keys; then exit 1; fi
rm untracked native/host/src/shared.rs
snapshot
if gate_keys 2>/dev/null; then exit 1; fi
echo "gate cache checks passed"
