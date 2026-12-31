# KiCad Full IPC & LLM Ergonomics Audit (Wing 2)

> **Baseline:** Backplane `origin/main` (`33608d029b`), KiCad runtime `10.99.0-bp.17.2`.
> **Evidence sources:** Read-only forensic inspection of `demo-review` (`DemoAdapter`), `docs/kicad-zombie-interview-proposals.md` (2,159 transcripts / 2,280 KiCad tool calls), `native/host/src/kicad/` (`kedit`, `klib`, `libtables`, `bp-kicad-core`), and `/data/kicad-test/Backplane_KiCad/api/proto/`.

---

## 1. Forensic Audit of `demo-review` (`DemoAdapter`)

Designing a 4-layer USB-C 10 Gb/s to M.2 PCIe Gen3 x2 NVMe adapter (`JMS583` bridge, `TPS563201DDCR` buck, USB-C receptacle, M.2 M-key socket) from scratch exposed three systemic LLM friction classes that force agents out of the IPC contract and into brittle shell/file hacks:

### Friction 1: Physical Stackup Table Was Read-Only / Unreachable
- **Observed artifact:** `boards/NVMe/NVMe.kicad_pcb` carries `(comment 1 "2280  |  PCIe Gen3 x2  |  JLC04161H-7628")` in its title block, yet its `(setup (stackup ...))` remained stuck on KiCad's default symmetric 4-layer stackup (`0.48 mm` prepreg / `0.48 mm` core / `0.48 mm` prepreg, `epsilon_r 4.5`, `copper_finish "None"`, `dielectric_constraints no`) instead of JLC04161H-7628 (`0.2104 mm` 7628 prepreg εr=4.4, `1.065 mm` core εr=4.6, 1 oz outer / 0.5 oz inner copper, ENIG finish, impedance-controlled).
- **Root cause:**
  1. `kicad_edit` `create: {layers: 4, thickness: 1.6}` writes only a generic symmetric 4-layer stackup and has no `stackup` read/write op.
  2. KiCad's `api/proto/board/board_commands.proto` exposes `GetBoardStackup` (read-only) with **no** `UpdateBoardStackup` / `SetBoardStackup` RPC.
- **Wing 2 fix (`kedit/stackup.rs`):** First-class `{stackup: "get"}`, `{stackup: {preset: "JLC04161H-7628"}}`, and `{stackup: {layers, finish, impedance_controlled, ...}}` ops with built-in fab presets, validation with self-correcting error messages, live IPC `UpdateBoardStackup` when supported by Wing 1's runtime, and graceful closed-file S-expression fallback on `bp.17.2`.

### Friction 2: Hand-Written `sym-lib-table` / `fp-lib-table` & Plugin-Type Guessing
- **Observed artifacts:**
  - `boards/NVMe/sym-lib-table` was hand-written to register `Catalog` (`${KIPRJMOD}/vendor/Catalog.kicad_sym`) and `Drive` (`${KIPRJMOD}/Drive.kicad_sym`).
  - `boards/NVMe/fp-lib-table` was hand-written (and `sed`-patched) to register `JMicron` (`${KIPRJMOD}/vendor/bridge.json`) and `LOTES` (`${KIPRJMOD}/vendor/socket.json`) with the exact KiCad plugin type string `"EasyEDA / JLCEDA Std"`.
  - Vendor JSON footprints and symbols had to be manually staged in `vendor/` and inspected with shell tools because `lib_search`/`lib_inspect` only parse local `.kicad_sym`/`.pretty` S-expressions, not plugin-backed libraries (`EasyEDA / JLCEDA Std`, HTTP, etc.).
- **Root cause:**
  1. `api/proto/common/commands/library_commands.proto` already declares `GetLibraryTable`, `AddLibraryTableEntry`, `UpdateLibraryTableEntry`, `DeleteLibraryTableEntry`, but KiCad C++ had no handlers for them.
  2. `kicad_edit` lacked a `lib_table` op to list/add/update/remove project/global table entries, validate canonical KiCad plugin types (preventing `sed` guesswork), and create empty `.kicad_sym` / `.pretty` libraries.
  3. `kicad_edit` lacked live IPC library asset ops (`lib_items`, `lib_item`, `lib_save`) to query plugin-backed libraries and save/import assets into project libraries without shell/Python workarounds.
- **Wing 2 fix (`kedit/libtable.rs` + `libtables.rs` + `kedit/parts.rs`):**
  - `lib_table` op (`list`, `add`, `update`, `remove`, `create_lib`) with canonical plugin-type validation, `${KIPRJMOD}` path normalization, auto-creation of empty `.kicad_sym`/`.pretty` libraries, and IPC `AddLibraryTableEntry` + `ReloadLibrary` (`LTS_PROJECT`/`LTS_GLOBAL`) with S-expression fallback.
  - `lib_items`, `lib_item`, `lib_save`, `lib_import` ops for live IPC inspection, importing vendor/EasyEDA/stock libraries (`source_path` / `source_text` / `source_library`, `dry_run`, `rename`), and saving footprints (including by `footprint_id`) or symbols into project libraries.

### Friction 3: Opaque IPC Surface (`strings _pcbnew.kiface` & Protobuf Guessing)
- **Observed behavior:** To discover what IPC RPCs and protobuf fields existed, the agent ran `strings _pcbnew.kiface` and parsed protobuf descriptors in Python — a direct indictment of missing tool-level introspection.
- **Root cause:**
  1. `kicad_ipc` had no `describe` / reflection mode; agents had to guess fully-qualified command names, nested message field names, and enum strings (accounting for 55 `IPC_AS_BAD_REQUEST` / schema errors in the zombie-interview corpus).
  2. `kicad_edit` had no `{describe: ...}` / `{help: ...}` op, and unknown op verbs or unknown keys failed without suggesting valid alternatives or printing the op's schema (90 op-shape errors = 17.3% of all corpus errors).
  3. `test/agents/fixtures/mcp-tools.json` required both `path` and `type` on `kicad_ipc`, preventing offline/discovery calls without a document path.
- **Wing 2 fix (`bp-kicad-core/src/kipc.rs` + `proto.rs` + `kedit/describe.rs` + `mcp-tools.json` + `harness_guide.rs`):**
  - `kicad_ipc {describe: "<query>"}` (with `path` and `type` optional for discovery) returns matching RPCs, request/response message fields, and enum values directly from compiled protobuf descriptors.
  - `kicad_edit {ops: [{describe: true}]}` (or replace `true` with `"<verb>"` or `"<verb>.<subtopic>"`) (offline, no KiCad or `path` needed) returns the live op registry generated from the same table that drives dispatch, plus fuzzy `did you mean` suggestions on unknown verbs/keys.

---

## 2. Status of Prior Zombie-Interview Proposals on `origin/main`

Before adding new ops, we verified which items from `docs/kicad-zombie-interview-proposals.md` are already shipped on `origin/main` (`33608d029b`) vs still open:

| ID | Proposal | Status on `origin/main` | Notes |
| :--- | :--- | :--- | :--- |
| P0-1 | `shape` & `text` row serialization | **Shipped** | `kedit/graphics.rs` + normalized `row()`/`apply()` |
| P0-2 | `reload_library` `LTS_BOTH` fix | **Shipped** | `kedit/reload.rs` defaults to `LTS_PROJECT` with `LTS_GLOBAL` fallback |
| P1-1 | Opt-in `atomic: true` on `route` | **Shipped** | `kedit/route.rs` + `kroute.rs` |
| P1-2 | Actionable `route` blocker diagnostics | **Shipped** | `kroute.rs` frontier blockers + escape diagnostics |
| P1-3 | First-class `set` for `pad` & symbol `dnp`/`in_bom`/`on_board` | **Shipped** | `kedit/attrs.rs` |
| P1-4 | First-class `add` for `shape` & `text` | **Shipped** | `kedit/graphics.rs` |
| P1-5 | `SaveFootprintToLibrary` + `AddLibraryTableEntry` | **In Wing 1 + Wing 2** | Covered by `lib_table` + `lib_save` |
| P1-6 | Pre-commit batch validation + `delete {optional: true}` | **Shipped** | `kedit/batch.rs` |
| P1-7 | Offline `lib_inspect` / `lib_search` | **Shipped** | `klib.rs` (local `.kicad_sym`/`.pretty`); extended by live `lib_items`/`lib_item` for plugin libs |
| P2-1..P2-3 | STEP `--model-report`, render `--focus`, `replicate` | **Wing 1 / Future** | KiCad C++ CLI & multichannel IPC |
| P2-4..P2-5 | Diff-pair `corridor` gauge, schematic field placement | **Shipped** | `corridor` + `kedit/attrs.rs` |
| P3-1..P3-2 | `place_footprint` after `import_netlist`, multi-PCB doc match | **Open (Backlog)** | Follow-up hardening |

---

## 3. Full End-to-End LLM KiCad Workflow Gap Matrix

Every stage an LLM executes to design a production PCB end-to-end:

| Stage | Current Backplane / KiCad Support | Remaining Gaps & Friction | Owner |
| :--- | :--- | :--- | :--- |
| **1. Project Creation & Setup** | `kicad_edit {create}`, `page_settings`, `title_block` | No board-level design-rule minimums (`min_via_diameter`, `min_track_width`, `min_text_height`, tenting/plugging) via IPC (noted in `NVMe` `review.md`). | Wing 1 (`GetBoardDesignSettings`/`SetBoardDesignSettings`) + Wing 2 (`stackup` / `board_setup`) |
| **2. Parts, Libraries & Lib-Tables** | `pcbparts` MCP, `lib_search`/`lib_inspect` (local files), `localsym`, `reload_library` | No `lib_table` management (`sym-lib-table`/`fp-lib-table`), no plugin-library query (`EasyEDA / JLCEDA Std`, HTTP), no `lib_save` (footprint/symbol write-back to project library). | **Wing 1** (`Add/Update/DeleteLibraryTableEntry`, `SaveFootprintToLibrary`, `SaveSymbolToLibrary`) + **Wing 2** (`lib_table`, `lib_items`, `lib_item`, `lib_save`) |
| **3. Schematic Capture & ERC** | `plan_check`, `plan_apply`, `pins`, `audit`, `nets`, `render`, `add`/`set`/`move`/`delete`, auto ERC delta | Hierarchical sub-sheet creation works via `add {sheet}`; custom symbol creation still relies on `localsym` or `lib_save`. | **Wing 2** (`lib_save` for symbols) |
| **4. Stackup, Netclasses & DRU** | `netclass`, `rule`, `fab_profile` | Physical stackup was read-only (`GetBoardStackup`); no `stackup` op or fab presets (`JLC04161H-7628`, `JLC04161H-3313`, etc.); no board-level via tenting/plugging/capping control. | **Wing 1** (`UpdateBoardStackup`) + **Wing 2** (`stackup` op + presets + S-expr fallback) |
| **5. Schematic-to-PCB Sync** | `import_netlist`, `place_footprint` | Same-batch `import_netlist` + `place_footprint` commit-boundary edge case (P3-1). | Wing 2 backlog |
| **6. Placement, Footprints & 3D Models** | `place`, `move`, `set` (footprint exchange, pad attrs), `flip` | Assigning/updating footprint 3D model paths + offset/scale/rotation via first-class `set` (currently requires raw `UpdateItems`); STEP missing-model audit (P2-1). | Wing 1 (STEP `--model-report`) + Wing 2 follow-up (`set {model: ...}`) |
| **7. Routing, Diff-Pairs, Zones & Teardrops** | `route` (atomic, budget, blockers), `corridor`, `add` (track/via/zone/shape), `refill`, `SketchRoute`/`OptimizeTracks`/`RoutePlan`/`VerifyPlan` | Multichannel `replicate` (P2-3), first-class teardrop enable/config op, explicit diff-pair skew/length-tuning op. | Wing 1 (`ReplicateLayout`, teardrop/length-tune IPC) + Wing 2 adapters |
| **8. DRC & Verification** | Automatic DRC delta on every `kicad_edit`, `check`, `gerber_verify`, `design_review` | Mostly complete; board-setup minimums vs `.kicad_dru` fab section drift (`NVMe` `review.md`). | Wing 1 (`SetBoardDesignSettings`) |
| **9. Fab Exports & Visual Inspection** | `viewer_render`, `viewer_show`, `kicad-cli` Gerbers/drill/BOM/POS/STEP | `kicad-cli pcb render --focus <ref>` (P2-2) and `step --model-report` (P2-1) reduce visual/3D guesswork. | Wing 1 (`kicad-cli`) |
| **10. Discovery, Capabilities & Error UX** | `kicad_ipc_status`, `harness_guide("kicad")` | No `kicad_edit {describe}` or `kicad_ipc {describe}`; unknown op/field errors didn't suggest valid verbs/fields/enums; agents fell back to `strings _pcbnew.kiface`. | **Wing 2** (`kedit/describe.rs`, `bp-kicad-core` reflection, `mcp-tools.json`, `harness_guide.rs`, `kicad-ipc/SKILL.md`) |

---

## 4. Wing 1 <-> Wing 2 Wire Contract & Graceful Degradation

Every new Wing 2 op checks runtime capabilities (or catches `AS_UNHANDLED` cleanly) so it works immediately on `10.99.0-bp.17.2` and upgrades seamlessly when Wing 1's new KiCad build lands:

| Capability / Workflow | Wing 2 `kicad_edit` Op | Wing 1 KiCad IPC RPC | Fallback on `bp.17.2` |
| :--- | :--- | :--- | :--- |
| Physical stackup read/write | `{stackup: "get" \| "presets" \| {preset, copper_layers, thickness, layers: {"dielectric 1": ...}, finish, impedance_controlled, ...}}` | `GetBoardStackup` (exists), `UpdateBoardStackup` (Wing 1) | Read via `GetBoardStackup` or `.kicad_pcb` parse; write via fail-closed S-expr update (refuses unsaved KiCad edits or occupied removed layers) when `UpdateBoardStackup` is absent |
| Library table management | `{lib_table: {action: "list"\|"plugin_types"\|"add"\|"update"\|"upsert"\|"remove"\|"delete"\|"create_lib", kind, scope, ...}}` | `GetLibraryTable`, `GetLibraryPluginTypes`, `AddLibraryTableEntry`, `UpdateLibraryTableEntry`, `DeleteLibraryTableEntry`, `ReloadLibrary` | Direct atomic S-expr edit of `sym-lib-table` / `fp-lib-table` + `ReloadLibrary` (`LTS_PROJECT`/`LTS_GLOBAL`) |
| Live library asset query/save/import | `{lib_items: ...}`, `{lib_item: ...}`, `{lib_save: ...}`, `{lib_import: ...}` | `GetLibraryItems`, `GetItemsFromLibrary` (exist); `SaveFootprintToLibrary`, `SaveSymbolToLibrary`, `ImportLibrary` (Wing 1) | `lib_items`/`lib_item` work today on `bp.17.2`; `lib_save`/`lib_import` check capability and report actionable upgrade/fallback guidance when absent |
| Self-documenting discovery | `{describe: true \| "<verb>" \| "<verb>.<subtopic>"}` & `kicad_ipc {describe: "<query>"}` | Local compiled protobuf descriptors + static `kedit` registry (no KiCad RPC required) | Works 100% offline on every runtime |

---

## 5. Verification Plan

1. **Unit & contract tests (`scripts/cargo-q test --offline` in `native/host`):**
   - `harness_guide` tests verify `kicad_edit` and `kicad_ipc` schemas, frontier compaction, and `harness_guide("kicad")` content for all new ops (`describe`, `stackup`, `lib_table`, `lib_items`, `lib_item`, `lib_save`).
   - `mcp` tests verify `test/agents/fixtures/mcp-tools.json` stays valid JSON, documents every op, and allows `kicad_ipc {describe}` without `path`/`type`.
   - Peer modules (`stackup.rs`, `libtable.rs`, `parts.rs`, `describe.rs`, `kipc.rs`) each ship isolated unit tests and are integration-tested together on the combined Wing 2 branch.
