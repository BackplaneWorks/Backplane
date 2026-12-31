---
name: fab-spec
description: "Use when creating, measuring, or updating a part's .fab.json for fabrication."
---

# fab-spec

Keep `<name>.fab.json` in the board folder or beside the STEP in `mech/`.

`{"kind": "<below>", "name": "Main board", "source": "<its file, relative to the fab.json>", "qty": 5, "options": {...}, "features": {...}}`

Use `"order": false` to exclude it.

**Measure features after every change. Never guess.** They set the price.

- Board, any kind: `width_mm`, `height_mm` (Edge.Cuts box), `min_drill_mm` (smallest plated hole, usually a via).
- Solid: `volume_cm3`, `area_cm2`, `size_x_mm`, `size_y_mm`, `size_z_mm` (tightest box, largest first). FreeCAD: `shape.Volume/1000`, `shape.Area/100`.
- Sheet part, from its flat pattern: `flat_x_mm`, `flat_y_mm`, and `cut_length_mm`, `holes`, `bends`, `countersinks` (these four default to 0).

Measure the open model or the existing `source`; re-export the STEP only when the geometry changed.

Board kinds are all measured and exported the same way; only `pcb` comes assembled. `pcb` rigid FR-4; `flex` flexible polyimide; `hdi` microvias and build-up layers; `aluminum`, `copper_core` single-layer metal core (LEDs, power); `rogers` (RO4350B), `ptfe` two-layer high-frequency.

## Options

An omitted option takes the first value listed. Exception: leave a board's `finish` out unless the person chose one. Backplane then reads the KiCad stackup's copper finish, else orders lead-free HASL. Plain `hasl` is also ordered lead-free unless that stackup says HAL SnPb; otherwise a person who wants leaded says so in Buy it's manufacturing notes.

- **pcb**: layers 1|2|4|6|8|10|12|14|16 (default 2); thickness_mm 1.6|0.4|0.6|0.8|1.0|1.2|2.0; color green|black|white|blue|red|yellow|purple; finish hasl_lead_free|hasl|enig|osp; copper_oz 1|2; castellated; gold_fingers; panelized (true only when the gerbers are a customer panel: breakaway frame/rails, mouse bites, V-scores or several sub-boards)
  - via_fill tented (default)|plugged (solder mask)|epoxy_filled (filled and capped, IPC-4761 VII for via-in-pad)
  - From 4 layers, use `fab_profile` for stackup (matching published ID) and impedance (20–150 Ω single-ended, omit for none). Only with impedance, impedance_tolerance_pct 10.
  - Record required options even if order review or `order_quote` says the server lacks them. Never drop one to quote.
- **flex**: layers 2|1|4; thickness_mm (total; sets substrate and copper; default the first for its layers) 1 layer 0.07|0.11|0.12|0.14, 2 layers 0.11|0.12|0.19|0.2|0.24, 4 layers 0.2|0.25|0.3|0.35|0.45; coverlay yellow|black|white; stiffener (mm) none|polyimide_0.1|polyimide_0.15|polyimide_0.2|polyimide_0.225|polyimide_0.25|fr4_0.1|fr4_0.2|fr4_0.4|fr4_0.6|fr4_0.8|fr4_1.0|fr4_1.2|fr4_1.6|steel_0.1|steel_0.2|steel_0.3|tape_3m468|tape_tesa8854|tape_3m9077; emi_shield none|one_side|both_sides; gold_uin 1|2 (its ENIG gold); gold_fingers
- **hdi**: layers 4|6|8|10|12|14|16; thickness_mm 1.6|0.6|0.8|1.0|1.2|1.4|1.8|2.0|2.5|3.0 (as the layers allow); steps 1|2|3 (build-up; max 1 at 4 layers, 2 at 6, 3 from 8); laminate np175f|s1000_2m (from 8 layers only s1000_2m); color as pcb; finish hasl_lead_free|hasl|enig|osp (from 6 layers only enig|osp); via_fill plugged|untented|epoxy_filled|copper_filled (from 6 layers only epoxy_filled); castellated; gold_fingers; edge_plating
- **aluminum**: thickness_mm 1.6|0.8|1.0|1.2; color white|black; finish hasl_lead_free|hasl
- **copper_core** (OSP): thickness_mm 1.6|1.0|1.2; color white|black
- **rogers**: thickness_mm 0.51|0.76|1.52; color green|purple; finish enig|osp; gold_uin 1|2; via_fill tented|untented
- **ptfe**: thickness_mm 0.76|1.52; laminate (dielectric constant) dk2.94|dk3.0|dk2.65|dk2.55; finish enig|osp; gold_uin 1|2; via_fill tented|untented
- **3dp**: process mjf|sla|sls|fdm|slm; material, with its allowed color in brackets:
  - mjf: pa12, pa11 [black|gray]; pa12_glass [black|white]
  - sla: standard_resin [white]; black_resin [black]; tough_resin [green]; high_temp_resin [yellow]; clear_resin [translucent|transparent]
  - sls: pa12 [black]; pa12_glass [white]
  - fdm: abs, asa [black|white]; pla [black|white|red|blue]; tpu [black|white|gray|translucent|green]; pa12_cf, pc_abs [black]; peek [brown]
  - slm: stainless_316l, titanium [metal]
- **cnc**: material aluminum_6061|aluminum_7075|stainless_304|steel_45|steel_q235|brass|copper|abs_black|abs_white|pom_black|pom_white|pmma|nylon|polycarbonate|fr4; finish none|anodize|bead_blast|bead_blast_anodize|hard_anodize|conductive_anodize|brushed|brushed_anodize|laser_mark; tolerance standard|0.1|0.05|0.02
- **sheetmetal**: material aluminum_5052|stainless_304|stainless_201|steel_cold_rolled|steel_galvanized; thickness_mm (0.5 to 6); finish none|powder_coat|anodize|conductive_anodize|hard_anodize
