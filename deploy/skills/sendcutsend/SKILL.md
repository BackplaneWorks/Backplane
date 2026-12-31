---
name: sendcutsend
description: "Design flat/bent SendCutSend parts (laser, waterjet, CNC-router cut sheet metal, wood, acrylic, composites; bending, tapping, countersinking, PEM, powder coat, anodize, plating), run live DFM, and write .fab.json."
---

# SendCutSend

Read all materials/limits/services from SendCutSend's 3 live files via `scs.py`—never from memory or project copies.

```sh
SCS="<skill dir>/scripts/scs.py"   # <Backplane home>/bundled/skills/sendcutsend/scripts/scs.py
python3 -I "$SCS" fetch            # revalidate 3 files; prints age
python3 -I "$SCS" guide            # ordering guide (read once/task)
python3 -I "$SCS" materials --q 5052 --service bending  # --group|--category|--thickness|--process
python3 -I "$SCS" material ALU-063                      # SKU catalog + specs (inches)
python3 -I "$SCS" finishes --type powder                # anodizing|powder|plating
python3 -I "$SCS" hardware --q M3                       # PEM nuts/studs/standoffs
python3 -I "$SCS" dfm mech/p.step --flat mech/p.flat.dxf --sku ALU-063 --finish powder:matte_black --hardware F-M3-1
python3 -I "$SCS" fab mech/p.step --flat mech/p.flat.dxf --sku ALU-063 --finish powder:matte_black --hardware F-M3-1 --qty 4 --name "L bracket"
python3 -I "$SCS" dfm mech/p.fab.json                   # re-check from fab file; --json for JSON
```

Cache: `~/.cache/backplane/sendcutsend` (`SCS_CACHE`), TTL `SCS_TTL` (6 h, ETag/Last-Modified). `SCS_OFFLINE=1`/offline prints `OFFLINE` + age (warn user if stale; stop if uncached—never guess). Space requests ≥1 s; never scrape.

## Workflow
1. **Material first:** `materials` → group/category/grade/thickness (`out_of_stock` unorderable; check `available_services`, `cutting_process`: fiber/CO2 laser, waterjet, CNC router). Never synthesize SKUs; put SKU in script params.
2. **Model in FreeCAD (`mech/<part>.py`, edit in place, no `*_v2`):** pull limits from `material` (thickness, bend radius, K-factor, minimums). See `examples/bracket.py` and `scripts/scs_sheet.py` (`write_dxf`, `slot`, `rounded_rect`, `bend_allowance`, `flat_length`, `face_dxf`).
3. **DFM:** run `dfm` (exit `0` pass, `1` fail, `2` error). Fix all `FAIL`s in model; `WARN`s are user's call (custom quote, splines, part-in-part). Rerun after edits. Sources: `specs <SKU> <section.field>`, `catalog`, `ordering guide`, `skill`. Visually check narrow outline necks, router inside corners, L-cutouts.
4. **Fab:** run `fab` → `<part>.fab.json` (`sendcutsend` block + hash). Rerun on any part change (skip STEP re-export if only metadata changed).
5. **Show:** if asked, `viewer_show` STEP (`kind: "mech"`, `asked: true`); report flat size + bends.

**Ordering:** user orders via Buy it or direct upload. Never upload, fill cart, or open checkout unless the person asks for exactly that in their message; never handle payment.

## Cutting & Geometry
- **Formats:** STEP for bent (SendCutSend unfolds), DXF/DWG/SVG/AI/EPS for flat; 1 part/file; set DXF `$INSUNITS` (`1`=in, `4`=mm).
- **Lean contours:** closed loops; pure lines/arcs/polylines (no splines—smaller DXF, clean DFM); no font text (outlines or engrave/etch); no blocks, dims, title blocks, construction or doubled lines on cut layers.
- **Kerf/tolerances:** draw finished size (no kerf offset; `cutting_specs.cut_tolerance`); tabs/slots need `tab_slot_tolerance` play; design for `general_specs`/`cutting_specs` thickness & flatness.
- **Minimums (`cutting_specs`):** `min_hole_size` (and slot width), `min_bridge_size`, `min_hole_to_edge`, `min_part_size`..`max_instant_pricing_part_size`..`max_custom_quote_part_size`. No part-in-part (split loose cutouts). Router parts: inside radii ≥ cutter radius, larger `min_part_size`.

## Bending (`bending` in `available_services` & `bending_specs`)
- Inside radius = `effective_bend_radius` (mismatches warn). Flat uses `k_factor` (`angle*(r+K*t)`) or `bend_deduction` (`scs_sheet.flat_length`).
- Flanges: ≥ `min_flange_length_before_bend` (flat), ≥ `min_flange_length_after_bend` (formed). Angles: `min_bend_angle`..`max_bend_angle` (no hems); length ≤ `max_bend_length`; Z-bends `min_joggle`..`max_joggle`. Tol: `bend_angle_tolerance_up_to_24`/`_over_24`.
- Holes/cutouts ≥ min flange from bend, or cut a relief through the bend. Where a bend end meets material, add a bend relief (`bend_relief_depth` deep, ≥ thickness wide).
- DXF bend lines: own layer (`bend` or `--bend-layer`), full span, dashed (SW/AutoCAD) or solid (Fusion/AI); `--bend-angle` (default 90). Always pass `--flat` for bent STEPs.

## Secondary Ops & Finishes
Require service in `available_services` and flat within `<service>_specs` `min_flat_part_size`..`max_flat_part_size`:
- **Tap (`tapping_specs`):** `smallest_tap`..`largest_tap`, `min_distance_cl_hole_to_edge`; draw tap drill, `--tap DIA:THREAD` (e.g. `3.3mm:M4x0.7`).
- **Countersink (`countersinking_specs`):** `countersink_min_minor`..`countersink_max_major`, `min_hole_center_to_material_edge`; `--countersink DIA:MAJOR`.
- **PEM (`hardware`):** draw `hole_diameter`, edge ≥ `min_cl_to_edge_distance`, `min/max_sheet_thickness`; `--hardware SKU`.
- **Other:** dimples (`smallest_dimple`..`largest_dimple`), deburring/tumbling (services), engraving/etching (`engraving_specs`).
- **Finishes (`finishes`):** `--finish TYPE:VALUE` — anodizing (Al, Type II/III), powder coat (metals; check min flat), plating (zinc/nickel).

## `.fab.json` Mapping
- Metals → `sheetmetal`: 5052→`aluminum_5052`, 304→`stainless_304`, mild/CR→`steel_cold_rolled`, G90→`steel_galvanized`; powder→`powder_coat`, anodize II/III→`anodize`/`hard_anodize` + `flat_x_mm`, `flat_y_mm`, `cut_length_mm`, `holes`, `bends`, `countersinks`.
- Plastics → `cnc`: acrylic→`pmma`, polycarbonate, ABS, Delrin→`pom_*`, G-10→`fr4` + volume/area/sizes.
- Unmapped (MDF, plywood, rubber, 6061/7075, plating) → `sendcutsend.unmapped`; never invent options—tell user estimate is incomplete.
