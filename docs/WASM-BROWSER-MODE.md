# Backplane Wholly-in-Browser WASM Mode

Backplane can run **wholly inside a modern browser** with zero native `backplane-hub` installation required.

## Architecture

1. **Rust `wasm32-unknown-unknown` Core (`native/wasm-core` -> `bp-wasm-core.wasm`):**
   - Compiles Backplane's own pure-Rust KiCad parsers (`bp-kicad-core/src/{sexpr,board,schematic,drawings,glb,ae_theme,strokefont}.rs`) and a pure-Rust SolidCraft `.sc` ZIP/container parser directly to WebAssembly with zero OS syscalls.
   - Drives Backplane's production `Plot2DViewer` (`web/src/viewers/plot2d.ts`) and WebGL2 PBR `Solid3DViewer` (`web/src/viewers/solid3d.ts`).
2. **OPFS Virtual Project Workspace (`web/src/browser-mode/opfs.ts`):**
   - Uses the Origin Private File System (`navigator.storage.getDirectory()`) for persistent local project storage.
   - Supports drag-and-drop import of files and nested folders, in-browser editing/saving, and zero-dependency ZIP export back to disk.
3. **SolidCraft 3D in Browser (`web/src/browser-mode/solidcraft-wasm.ts`):**
   - Parses `.sc` containers with `bp-wasm-core.wasm` (role, link tree, features, embedded geometry) and tessellates B-rep `.step`/`.stp` files client-side with OpenCASCADE WASM (`occt-import-js`, LGPL-2.1, fetched separately via `scripts/fetch-wasm-runtimes.sh`).
4. **Isolated KiCad-WASM / PCBJam Bridge (`web/src/browser-mode/pcbjam-bridge.ts`) — Strict GPL-3.0 Boundary:**
   - `PCBJam/pcbjam` and `PCBJam/kicad-source-mirror` are **GPL-3.0**. Backplane contains **zero** GPL-3.0 source code.
   - The full C++ KiCad + wxWidgets WASM runtime is staged externally (`scripts/fetch-pcbjam-wasm.sh` -> `/vendor-gpl/pcbjam/`) and mounted inside a sandboxed `iframe` communicating with Backplane's OPFS workspace strictly via `postMessage` + transferable `ArrayBuffer` file sync.
   - Instant zero-wait `.kicad_pcb` / `.kicad_sch` viewing is always available via `bp-wasm-core.wasm` even before the heavy GPL-3.0 runtime is fetched.
5. **Browser AI Provider Bridge (`web/src/browser-mode/ai-bridge.ts`):**
   - **Mode A (BYOK Direct):** Direct browser calls to Anthropic (`anthropic-dangerous-direct-browser-access: true`), OpenAI, and Google Gemini with Web Crypto `AES-GCM` encrypted local key storage.
   - **Mode B (Hub / Cloud OAuth Relay):** Connect to an existing local, Tailscale, or Cloud Backplane Hub to reuse existing Claude/Codex/Gemini OAuth sessions without putting API keys in the browser.
   - **Mode C (Local Ollama / OpenAI-Compatible):** Connect to `http://127.0.0.1:11434/v1` or any OpenAI-compatible local server.
   - All modes share a unified tool-calling runtime (`list_files`, `read_file`, `write_file`, `inspect_pcb`, `inspect_cad`, `open_viewer`) wired directly to OPFS and `bp-wasm-core.wasm`.

## Running Locally

```sh
scripts/build-wasm-core.sh          # Compile native/wasm-core -> bp-wasm-core.wasm (offloads via scripts/bp-build.sh)
scripts/fetch-wasm-runtimes.sh      # Optional: serve-wasm.ts fetches occt-import-js (LGPL-2.1 OpenCASCADE WASM, pinned SHA-256) on start; this also stages SolidCraft Web
scripts/build-web.sh                # Build web/dist/ including wasm.html & assets/wasm.js
bun scripts/serve-wasm.ts 4173      # Serve with COOP: same-origin & COEP: require-corp
```

Open `http://127.0.0.1:4173/wasm.html` (or `/wasm.html?sample=1`).
