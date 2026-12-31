---
name: mechanical-cad
description: "Mechanical design judgment for parts and assemblies (enclosures, brackets, mechanisms; printed, CNC or sheet-metal parts): layout, fits, fasteners, motion, DFM review, BOM. Use with solidcraft-cad. Not for PCB-only, firmware or view-only tasks."
---

# Mechanical CAD

Engineering judgment. `solidcraft-cad` covers driving the tool: files, batches, looking, checkpoints, small exports. SendCutSend parts follow `sendcutsend`; every part to be ordered gets a fab file (`fab-spec`). Read `solidcraft-cad` and SolidCraft's reference once per session, and a reference file here only when the task touches it.

## 0. Size the effort first

Do only what the tier needs.

| Tier | Examples | Do |
|---|---|---|
| **Edit** | change a size, move a hole, add a fillet, re-export | Change the driving parameter or feature, `solidcraft_look`, measure the one relationship it affects, save. No references, checks file or new report files. |
| **Part** | a new bracket, insert or panel | §1–§4. List its critical checks (§1.4) in the report; grade them when its assembly is complete. |
| **Assembly** | mating parts, a mechanism, a finished subassembly | Everything, with §6 and the full §7 once, at the end. |
| **Release** | ordering, quoting, sending to a shop | §7 in full: checks graded by `scripts/review.py`, supplier DFM on the exact file, current fab file. Never call a part ready to make while a hard limit is unverified. |

**Decide, don't wait.** When a choice is cheap to change (fillet, boss position, clearance within the defaults), take the documented default, note it and go on. Ask only about what is expensive to undo: who makes the part, conflicting requirements, a fixed interface, spending money. Put all questions in one message.

## 1. Requirements and layout before geometry

1. **Who makes each kind of part** is settled once per project. Check `.backplane/intent.md`; if it doesn't say, ask before modelling: printed (in-house or service, process, material), machined (shop or in-house), sheet metal (SendCutSend, Backplane's fab, another shop). Record it under Notes.
2. **Read what exists:** the request, intent, the open design (`solidcraft_summary`), mating parts. Separate fixed requirements from preferences and assumptions; a measured size alone is not a requirement. Check that the listed parts fit the stated envelope (key rows across a width, display plus keypad down a length). On a conflict, stop and ask before modelling.
3. **Place real neighbours first.** Import the supplier STEP of each purchased part the design wraps around (board, motor, bearing, battery, connector). Without a model, draw a box from the dimensioned datasheet and name the source. Never guess a size.
4. **Plan in numbers, in the report:** driving parameters, the stack-up of each critical direction (wall + clearance + part + clearance + wall), travel, and the critical checks (datum, target or limit, source): 5–10 per part that could really fail. They become the rows for `scripts/review.py`.
5. **Assembly or mechanism: layout first** (`mech/<assembly>-layout.sc`): envelope, datums, interfaces, keep-outs, moving parts at both ends of travel. Compare bounding boxes against envelope and keep-outs before detailing any part. Swept linkages and full-travel collisions show up here.
6. Keep the person's own edits. Change the driving feature, not a downstream patch. Keep independent functions separately editable even when sizes match.

## 2. The simplest design that works

- Every part and feature has a function. **No cutouts, pockets, lightening holes or decorative relief unless asked;** a plain solid wall is the default. Propose anything clearly needed but not asked for (earpiece slot, drain hole), add it only as a separately removable feature, and name it in the report.
- **Fewest parts that still assemble.** Merge brackets, mounts, sensor holders, rests and stops into the part they attach to, and cut fasteners. Split only for printability, assembly access, wear or a different material.
- **Standard parts over clever ones:** square NEMA motors, catalog guides, McMaster hardware, direct drive over belts and adapters where it works. Accept a modest size increase and say how much.
- **Robust before light** unless asked otherwise: chunky, simple, uniform walls for prototypes and demos.
- **Repeat consistently:** same heights, offsets and sizes side by side. Prefer common hardware and drivers, few unique parts, few secondary operations, simple assembly. Before a handed copy, check whether one part rotated fits both positions.
- A significant redesign beyond the request needs the person's agreement first: explain benefit and tradeoff.

## 3. Modelling right the first time

- Few user parameters, named for what a designer changes (`wall`, `pcb_w`, `screw_d`); derive the rest as expressions.
- 2–4 batches per part, each with `expect` values from §1.4. `solidcraft_look` after each stage that changes the shape; on a large assembly, look at the subassembly only.
- `solid.hole` for every fastener hole, counterbore and countersink, not cylinder cuts. Physical parts are closed solids.
- **Save it yourself:** give a new design its file at once and save every accepted change. Unsaved agent changes in the person's window can be taken for theirs and lock further edits. If SolidCraft still refuses, ask once, naming the file and the button, and carry on elsewhere.
- **Linked parts:** don't edit one while its parent assembly has unsaved changes in the person's window. Afterwards refresh the parent yourself (`component.update_links`) and save it (`file.save`, `file.save_all`).
- Show results with `viewer_show` or `viewer_render`. Don't open an exported STEP in the person's SolidCraft window: Ctrl+S there becomes Save As.
- **Put new parts into the main assembly as soon as they exist** and say which and where. To isolate a subsystem, make a separate view or subassembly.
- Every motor, bearing, sensor and guide is held by a mount, not floating.
- Mechanical files live in the project's main checkout. If a worktree's `mech/` differs, say which you changed and get it merged before anyone else edits.
- **Heavy supplier or legacy models** (hundreds of solids, tens of MB): import once, keep under `research/`, never copy into `mech/` or a worktree. Use a simplified copy or envelope box in working assemblies and the full model only for the final check.
- **Keep the project light.** Backplane snapshots it into git before every turn, so a large file is stored again each time it changes. Export at milestones; scratch and review exports go to `mech/review/tmp/`. On the project's first CAD task, set up `.gitignore` per [references/delivery.md](references/delivery.md).

## 4. Process

It sets wall, hole and corner rules, so pick it before detailing (§1.1) and record it in the fab file (`kind`, `options`).

- 3D printing: [references/additive.md](references/additive.md). CNC: [references/cnc-machining.md](references/cnc-machining.md).
- Sheet metal: `sendcutsend` when SendCutSend makes it, else [references/sheet-metal.md](references/sheet-metal.md).

Limits come from the chosen shop's current published rules (Backplane's fab: `fab_profile`), never another shop's. Allow for a coating only when one is specified.

## 5. Purchased parts, fasteners and fits

- **McMaster-Carr first** for screws, nuts, washers, inserts, pins, standoffs and retaining rings: its part number in the BOM, its Simplified STEP in CAD. Elsewhere only when McMaster lacks the part or the project names a source (a shop's PEM hardware, a kit's screws).
- **Plastic: self-tapping screws first.** Heat-set inserts only for frequent disassembly, high load, a needed machine thread, or brittle resin.
- Starting values (holes, bosses, inserts, clearances, bearing fits, O-rings): [references/defaults.md](references/defaults.md). A supplier's or shop's value wins.
- Fasteners, bearings, purchased parts: [references/interfaces.md](references/interfaces.md). Clearances, press or sliding fits, stacks: [references/fits.md](references/fits.md). Nominal clearance does not prove a fit.
- Supplier CAD: simplified STEP without modelled threads. Record a thread in `docs/supplier-threads.md` (part number, location, size, pitch, source) only where it mates with something you design. Never guess pitch from diameter; flag it.

## 6. Assemblies

- Placement, joints, travel, assembly order: [references/assembly.md](references/assembly.md). Joint commands: SolidCraft's `solidcraft-mechanisms`.
- One file per manufactured part, one assembly file to place them.
- A pin in a moving joint that crosses another link: split it or give each side its own.

## 7. Review and verify

Once per completed assembly or subassembly, and for any part that goes out alone (print, quote, order). Not after every part, feature or batch. Then follow [references/review.md](references/review.md): rebuild, interference, motion, parameters, graded checks, [manufacturability gate](references/dfm-gate.md), delivery.

At every tier: values come from the model, not the parameter you set; a check without evidence is UNVERIFIED. Report in the reply, not new files: what changed, what was measured, what failed or is unverified. Label incomplete designs prototypes.
