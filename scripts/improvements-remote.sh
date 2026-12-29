#!/bin/sh
# What the improvements lane runs on the remote Linux builder (through bp-build.sh): the focused tests, then the debug hub and client for the e2e.
# The hub's commands run in native/host: cargo reads its .cargo/config.toml (--cfg tokio_unstable) only from there.
(cd native/host && cargo test settings::issue_report) 2>&1 | grep -E 'FAILED|panicked|test result: (ok. [1-9]|FAILED)|^error' | tail -20
(cd native/host && cargo test settings::diagnostics_http) 2>&1 | grep -E 'FAILED|panicked|test result: (ok. [1-9]|FAILED)|^error' | tail -5
(cd native/host && cargo test settings::improvements) 2>&1 | grep -E 'FAILED|panicked|test result: (ok. [1-9]|FAILED)|^error' | tail -5
cargo test --manifest-path native/gpui/Cargo.toml improv 2>&1 | grep -E 'FAILED|panicked|test result: (ok. [1-9]|FAILED)|^error' | tail -20
(cd native/host && cargo build --bin backplane-hub) 2>&1 | tail -3
cargo build --manifest-path native/gpui/Cargo.toml 2>&1 | tail -3
ls -la .target/debug/backplane-hub .target/debug/backplane-gpui
