# PCB Routing Workflow: Order of Operations, Customizable `tscircuit` Rules & `{comb}` Cleanup

Backplane guides agents to lay out boards in the same phased order an experienced PCB engineer uses — **rules upfront, planes first, critical signals locked, bulk autorouting via customizable `tscircuit` rules (never writing a router from scratch), and a post-DRC visual review + rip-up-and-re-route cleanup pass**.

## 1. The 5-Phase Order of Operations

1. **Phase 0 — Rules & Critical Net Manifest (before laying copper)**
   - Pull target fab capabilities and impedance stackup (`fab_profile`).
   - Configure net classes and custom design rules (`kicad_edit` `netclass` and `rule`): nominal signal width/clearance, power track widths, board minimum width/clearance, and board-edge pullback.
   - Assign copper layer roles (signal vs. reference/supply plane) and declare which nets are critical (power, clocks, differential pairs, RF, sensitive analog) so they route first.
2. **Phase 1 — Planes, Pours & Keep-Outs First**
   - Define ground/supply copper zones, thermal reliefs, and keep-out/guard zones (`add_zone`, then `refill`).
   - Verify plane continuity and return paths before routing signal traces over them.
3. **Phase 2 — Critical Signals Explicitly Routed & Locked**
   - Route high-current power copper, via stitching, differential pairs, clocks, and short critical runs deliberately (`kicad_edit` `add` or targeted `route` calls).
   - Never hand-type coordinates for bulk non-critical signal nets — token cost per millimeter is >2× higher than autorouting and does not scale on dense boards.
4. **Phase 3 — Bulk Autorouting with Customizable `tscircuit` Rules**
   - Use `kicad_edit` `{route}` with `"engine": "builtin"` for small/medium net sets and `"engine": "tscircuit"` for dense multi-net boards, BGA fanout, buses, and length matching.
   - **Do not write a router from scratch.** When default autorouting stalls or hits board-specific constraints, customize `tscircuit`'s rules (below) rather than writing a throwaway grid router.
   - Promote DRC-unconnected nets to the front of `priority_nets` on subsequent passes. Any clearance relaxation below netclass defaults (clamped to `board.min_clearance`) is explicitly disclosed in `relaxed_nets`.
5. **Phase 4 — Visual Review & `{comb}` Cleanup (`0 DRC` ≠ clean board)**
   - Reaching `0 DRC errors, 0 unconnected` still leaves detours, unnecessary vias, and awkward stubs.
   - Render copper layers (`board_render`) to inspect the layout visually.
   - Run `kicad_edit`'s `{comb: "*", lock: ["GND", "VDD", "<critical_nets>"]}` pass to lift each routed net in worst-detour-ratio order, re-route against current obstacles, and keep the new path **only when strictly cheaper** (shorter length and/or fewer vias).

---

## 2. Customizing `tscircuit` Rules (`rules` + `.backplane/tscircuit-rules.json`)

Pass `rules` on any `kicad_edit` `route` op using `"engine": "tscircuit"`, or persist board-wide rules in `<project>/.backplane/tscircuit-rules.json` so they carry across board revisions (Rev B → Rev C). Inline `op.rules` deep-merges on top of `.backplane/tscircuit-rules.json`.

```json
{
  "route": ["SPI_*", "I2C_*", "GPIO_*"],
  "engine": "tscircuit",
  "rules": {
    "clearance": 0.18,
    "board_edge_clearance": 0.3,
    "allow_via_in_pad": false,
    "full_board": false,
    "corridor_margin": 10.0,
    "priority_nets": ["SPI_CLK", "I2C_SCL"],
    "keepouts": [
      { "x0": 10.0, "y0": 2.0, "x1": 18.0, "y1": 9.0, "layers": ["F.Cu", "B.Cu"] }
    ],
    "net_rules": {
      "SPI_*": { "width": 0.15, "priority": 0 },
      "GPIO_14": { "clearance": 0.15 }
    },
    "solver_options": {
      "effort": 2.0,
      "capacity_depth": 6
    }
  }
}
```

### Supported `rules` Keys

| Key | Type | Effect |
| :--- | :--- | :--- |
| `clearance` / `default_obstacle_margin` | `number` (mm) | Overrides `defaultObstacleMargin` and `minTraceToPadEdgeClearance` (clamped ≥ `board.min_clearance` unless `allow_below_board_min: true`). |
| `trace_to_pad_clearance`, `trace_to_hole_clearance`, `board_edge_clearance`, `via_to_pad_clearance`, `via_to_via_clearance` | `number` (mm) | Fine-grained `SimpleRouteJson` clearance overrides. |
| `min_via_hole`, `min_via_pad`, `allow_via_in_pad`, `allow_blind_vias` | `number` / `boolean` | Via capability constraints forwarded to `@tscircuit/capacity-autorouter`. |
| `keepouts` | `Array<{x0,y0,x1,y1,layers?} \| {center:[x,y],width,height,layers?}>` | Extra guard/keepout rectangles injected as non-connected obstacles on the listed KiCad copper layers (default: all active signal layers). |
| `net_rules` | `Record<glob, {width?, clearance?, priority?}>` | Per-net width, clearance, and queue priority overrides matched via KiCad net globs. Any net relaxed below its netclass clearance is reported in `relaxed_nets`. |
| `power_rails` | `{auto_thicken?, default_width?, nets?, widths?, expand?}` | Automatically detects power/ground rails (`GND`, `VDD`, `VCC`, `VBUS`, `VBAT`, `+3V3`, `+5V`, `+12V`, etc., excluding control/sense suffixes like `_EN`, `_PG`, `_SENSE`), bumps their target width above thin signal defaults (default `max(0.40 mm, 2× minTraceWidth)`), enables Pipeline 9's `PowerTraceExpansionSolver` (widening open runs while necking down into fine-pitch pads), preserves per-segment widths in KiCad, and reports `power_rails_thickened`. |
| `priority_nets` | `string[]` | Glob patterns placed at the front of `SimpleRouteJson.connections` (e.g., critical nets or nets that failed the previous DRC pass). |
| `solver_options` | `{effort?, capacity_depth?, target_min_capacity?, max_node_dimension?, max_node_ratio?, min_node_area?}` | Forwarded directly to `new AutoroutingPipelineSolver(srj, solverOptions)`. Top-level `effort` on `route` or `rules` is also accepted. |
| `full_board` / `corridor_margin` | `boolean` / `number` (mm) | Controls dense-board obstacle corridor cropping (default `8.0` mm when `board.items.len() > 400`). |
| `hook` / `rules_hook` | `string` | Path inside the project folder to a custom ESM hook module (auto-loads `.backplane/routers/tscircuit-hook.mjs` if present unless `use_project_hook: false`). |

### Optional Project Rules / Stage Hook (`.backplane/routers/tscircuit-hook.mjs`)

For advanced board-specific tuning without writing a router from scratch, a project-local ESM hook (strictly confined inside the project directory) may export either or both:

- `transformSrj(srj, ctx)`: inspect or mutate `SimpleRouteJson` (obstacles, connection order, bus hints, preloaded traces) and `ctx.solverOptions` before solving.
- `createSolver(routeSrj, solverOptions, mod)`: construct an `AutoroutingPipelineSolver` instance with customized stage overrides in `pipelineDef` (for example swapping a single `BaseSolver` stage or post-processor).

---

## 3. Regional Supply Pours (`{pour}`) & Automatic Power Rail Thickening

Power delivery requires both **regional copper pours** feeding specific functional areas and **thicker-by-default power traces** where rails run on signal layers:

```json
{
  "pour": [
    { "net": "GND", "layer": "In1.Cu", "board": true, "clearance": 0.2 },
    { "net": "+3V3", "layer": "In2.Cu", "parts": ["U1", "C1", "C2", "C3"], "margin": 1.5, "priority": 1 },
    { "net": "VBUS", "layer": "F.Cu", "parts": ["J1", "U2"], "margin": 1.0, "priority": 2 }
  ]
}
```

- **`board: true`**: creates a full-board plane cleanly inset from `Edge.Cuts` by `edge_inset` (default `max(board.edge_clearance, 0.3 mm)`).
- **`parts: [...]` (or rail-scoped pads)**: computes a padded regional supply polygon around that functional cluster's pads (clamped inside `Edge.Cuts`) so split supply islands feed each area directly instead of daisy-chaining thin power traces across the board.
- **Automatic power rail thickening (`power_rails`, enabled by default on `engine: "tscircuit"`)**:
  - Classifies power/ground rails automatically (`is_power_rail_net`, excluding control/status lines like `VDD_EN`, `PWR_GOOD`, `VBUS_SENSE`).
  - Thickens rails left at thin signal defaults up to `default_width` (`>= 0.40 mm` / `2×` signal width, or per-rail `power_rails.widths` like `{"VBUS": 0.65, "VBAT": 0.8}`).
  - Keeps `minTraceWidth` at signal width and activates `@tscircuit/capacity-autorouter`'s `PowerTraceExpansionSolver`, preserving **per-segment** expanded + pad-necked widths all the way into KiCad tracks.

---

## 4. Native `{comb}` Post-DRC Cleanup Op

```json
{
  "comb": "*",
  "lock": ["GND", "VDD", "VBUS", "USB_*"],
  "via_weight": 10.0,
  "passes": 2,
  "budget": 120
}
```

- Measures every matching routed net's detour ratio `(routed_length + via_weight * vias) / mst_pad_length` and processes worst detours first so untangling them opens corridors for subsequent nets.
- Temporarily lifts a single net's tracks and vias, re-routes against current copper via `kroute::route_net`, and commits the replacement **only if strictly cheaper** (`score + 0.25 < old_score` or strictly fewer vias without increasing score).
- Returns `{combed, improved_count, unchanged, skipped, total_saved_mm, total_saved_vias, budgeted?}` alongside Backplane's standard automatic KiCad DRC delta check.

---

## 5. Follow-Up Roadmap

Planned next increments building on this foundation:
1. **Preloaded-Trace Pass-Through (`SRJ.traces`)**: export locked Phase 2 copper as Pipeline 9 `preloadedTraces` (in addition to obstacles) so `@tscircuit/capacity-autorouter` can reason about existing traces natively in `PreloadedTraceGraphSolver`.
2. **Per-Stage Visual Debugging Hook**: expose `--stop-after-stage` / `--ai-visuals` PNG output from `scripts/tscircuit-autoroute.mjs` so agents can visually diagnose which pipeline stage jammed before tuning `rules` or `tscircuit-hook.mjs`.
3. **Mission Orchestrator Stage Playbooks**: wire the 5-phase Order of Operations and `{comb}` gate into Mission Mode's layout milestone templates.
4. **Automated Post-Route Self-Critique**: combine `board_render` copper PNGs with detour-ratio summaries (`net_metrics`) so agents automatically spot high-detour nets and plane splits before human review.
