# Bundled tool updates

The hub checks its managed tools at startup and hourly. That includes a start after a guard update, restart or rollback. The scheduler in `native/host/src/update/bundles.rs` runs in the background, including on package-managed installations. Each tool has its own installer and lock. Failure of one download leaves the others running.

## What selects the version

Backplane selects a release for its channel and platform in `update/rel.rs`, verifies the signed manifest, checks the downloaded archive and stages it under the builds folder in `update/run.rs`. The guard owns activation and fallback. The next hub reads the outcome in `update/svc.rs`. Tool compatibility follows the running build. Switching to beta or nightly takes effect when that build starts. A staged application release cannot change tools in the running hub.

| Tool | Source of approved versions | Managed folders |
| --- | --- | --- |
| KiCad | Compiled platform pins and the [signed KiCad feed](kicad-pins.md), with OS and minimum hub checks | `kicad/<version>` |
| SolidCraft | Native assets and SHA-256 in `solidcraft/runtime.rs`, Web asset in `solidcraft/web.rs` | `solidcraft/<version>`, `solidcraft/web/<version>` |
| tscircuit | Exact package versions and dependency integrity hashes in `update/tsci/`, platform Bun tarball hashes in `update/tsci.rs` | `tscircuit/<version>` |

The folders are relative to the hub home on Linux and macOS, and to `BACKPLANE_PREFIX` (or the active guarded install folder from `--install <DIR>`, defaulting to `%LOCALAPPDATA%\Backplane`) on Windows when available. KiCad also recognizes older managed folders under the hub home and XDG data directory. KiCad supports Linux x64, Apple Silicon and Windows x64. Native SolidCraft and tscircuit additionally support Linux ARM64 and Intel Macs. On macOS SolidCraft provides a CLI package only. The web bundle is platform independent.

## Activation and recovery

* KiCad and SolidCraft update existing managed installs. Their initial installation flows remain in setup and Settings. Custom paths and system copies stay under their owners' control.
* The native installers check both the pinned digest and release checksums, validate archive layout and links and probe the staged CLI on automatic upgrades. They publish a new version directory by rename. Discovery skips a held version until headless and embedded KiCad sessions or SolidCraft windows have closed. The next hub can immediately see a completed version even if this hub exited while waiting. An open web page continues to use the same JS and WASM tree until hub restart.
* The tscircuit resolver prefers a configured executable, the project's CLI and an installed system CLI. If none exists, selecting tscircuit as the preferred backend or using it for the first time provisions a private compiler. This downloads Bun and the locked npm packages. The compiler and dependencies take about 900 MB on Linux x64. Bun installs into a fresh staging directory with a private cache, integrity verification, a frozen lockfile and lifecycle scripts disabled. The hub checks the CLI version before publishing. Every export job keeps the same interpreter and script path for the snapshot and all derived files. Its cache key includes that version directory.
* Failed downloads and probes leave the old version available. Existing destination directories are never overwritten. Successful upgrades retain earlier versions for active processes and recovery. Budget disk space for both versions. A broken pre-existing destination requires inspection before retrying.
* Settings → Hardware & Editors shows progress and failures. Turning off silent application updates, setting `BACKPLANE_NO_UPDATE=1` or setting `BACKPLANE_NO_AUTO_UPGRADE` disables automatic tool installs. Safe mode and copies skip them as well. The KiCad offer feed has its own switch, `BACKPLANE_KICAD_PINS=off`.

## Updating pins

For SolidCraft, update the native and web version, asset sizes, names and digests together. For tscircuit, bump the package and CLI together, regenerate `bun.lock` with the pinned Bun using `bun install --ignore-scripts` in an empty directory with the new package.json, then update VERSION and review the integrity entries. Update the platform tarball hashes together with any Bun bump. From `native/host`, run `../../scripts/cargo-q test --offline --bin backplane-hub update::tsci::tests::real_managed_export -- --ignored` to exercise the npm download and a real TSX export in temporary folders on a machine without a global tsci.
