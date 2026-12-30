---
name: mechanical-cad
description: "Mechanical design judgment for parts and assemblies (enclosures, brackets, mechanisms; printed, CNC or sheet-metal parts): layout, fits, fasteners, motion, DFM review, BOM. Use with solidcraft-cad. Not for PCB-only, firmware or view-only tasks."
---

# Mechanical CAD

This skill is the engineering judgment; `solidcraft-cad` is how to drive the tool. SolidCraft covers files (`mech/<part>.sc` + `.step`), batches with `expect`, `solidcraft_look`, checkpoints and export, so this skill does not repeat them. SendCutSend parts follow the `sendcutsend` skill, and every part to be ordered gets a fab file (`fab-spec` skill).

## 0. Size the effort first

Decide which tier the request is, and do only what that tier needs. Most slowness comes from doing release-level work on a small change.

| Tier | Examples | Do |
|---|---|---|
| **Edit** | change a size, move a hole, add a fillet, re-export | Open the design, make the change through its driving parameter or feature, `solidcraft_look`, check the one relationship it affects with a measurement, save. No references, no checks file, no new report files. |
| **Part** | a new bracket, a new insert, a new panel | §1–§4. List its critical checks (§1.4) in the report; grade them when its assembly is complete. |
| **Assembly** | several mating parts, a mechanism, a subassembly finished | Everything, plus §6 and the full §7 checks once, at the end. |
| **Release** | ordering, quoting, sending a file to a shop | §7 in full, with the checks file graded by `scripts/review.py`, supplier DFM on the exact file, and the fab file current. Never call a part ready to make while a hard limit is unverified. |

**Decide, don't wait.** For a choice that is cheap to change later (a fillet size, a boss position, a clearance within the defaults), pick the documented default, note it in the report and keep going. Stop to ask only for what is expensive to undo: who makes the part, a requirement conflict, a change to a fixed interface, or spending money. Put all such questions in one message.

Read a reference file only when the task actually touches it (§4, §5, §6). Read `solidcraft-cad` and SolidCraft's command reference once per session, not before every change.

## 1. Requirements and layout before geometry

1. **Who makes each kind of part** is settled once per project. Check `.backplane/intent.md`. If it doesn't say, ask once, before any modelling: printed parts (in-house printer or a service, process and material), machined parts (which shop, or in-house), sheet metal (SendCutSend, Backplane's fab or another shop). Record the answers under Notes and reuse them. Put every other blocking question in the same message, so the person answers once.
2. **Read what exists:** the request, `.backplane/intent.md`, the open design (`solidcraft_summary`) and the mating parts. Separate fixed requirements from preferences and assumptions. A measured size alone is not a requirement. If two requirements conflict (parts that don't fit the stated envelope, an inside and outside both fixed), stop and ask before modelling.
3. **Place the real neighbours first.** Import the supplier STEP of every purchased part the design wraps around (board, motor, bearing, battery, connector) before drawing anything around it. Never model around a guessed size. If no model exists, build a simple box from the datasheet's dimensioned drawing and name the source.
4. **Plan in numbers, in the report, before modelling:** the driving parameters, the stack-up of each critical direction (for example wall + clearance + part + clearance + wall), the travel or stroke, and the critical checks: datum, target or limit, and source. Keep it short. For a part, around 5–10 checks that could actually fail. These become the rows for `scripts/review.py` later.
5. **For an assembly or mechanism, build a layout first** (`mech/<assembly>-layout.sc`): the envelope, datums, interface positions and keep-out boxes for neighbours, moving parts at both ends of travel. Check it against the envelope and the keep-outs with a quick bounding-box comparison before detailing any part. Most "fails at the end" problems (a linkage that swings outside the frame, a part that collides at full travel) show up here in minutes.
6. Keep the person's own edits. Change the driving feature rather than patching downstream. Keep independent functions separately editable even when their sizes happen to match.

## 2. The simplest design that works

- Give every part and feature a function. Leave out speculative extras: **no cutouts, pockets, lightening holes or decorative relief unless asked.** A plain solid wall is the default. If the design clearly needs something the person didn't ask for (an earpiece slot, a drain hole), propose it; add it only as a separately removable feature, and name it in the report.
- **Consolidate by default.** Make the fewest parts that still assemble: merge brackets, motor and bearing mounts, sensor holders, rests and stops into the part they attach to, and cut the fastener count while you do. Split a part only for printability, assembly access, a wear item, or a different material.
- **Standard parts over clever ones.** Prefer common, off-the-shelf components (standard square NEMA motors, catalog guides, McMaster hardware), direct drive over belts and adapters where it works, and accept a modest size increase to use them. Say what it cost in size.
- **Robust before light** unless the request says otherwise: chunky, simple, uniform walls for prototypes and demos.
- **Keep repeated features consistent:** the same heights, offsets and sizes for parts that sit side by side, so the design reads as one.
- Prefer common hardware and drivers, fewer unique parts, fewer secondary operations and simpler assembly. Before making a handed copy, check whether one part can be rotated into both positions.
- For a significant redesign beyond the request, explain the benefit and tradeoff and get the person's agreement first.

## 3. Modelling for a right first shot

- Keep user-facing parameters few, named for what a designer changes (`wall`, `pcb_w`, `screw_d`). Derive the rest as expressions from them or from the layout.
- **Save it yourself, every time.** Give a new design its file at once (`solidcraft_save`) and save after every accepted change; never leave a save for the person. If SolidCraft still refuses (unsaved changes it attributes to the person, or a prompt to save as a new file), ask once, naming the exact file and the button to press, and carry on with other work meanwhile. Avoid editing a linked part while its parent assembly has unsaved changes open in the person's window. After you change a linked part, refresh its parent yourself (`component.update_links`) and save the parent (`file.save`, or `file.save_all` for several), so the refresh counts as your change rather than an unsaved edit of the person's. To show a result, use `viewer_show` or `viewer_render`; don't open an exported STEP in the person's SolidCraft window, where it becomes the active tab and Ctrl+S turns into Save As.
- Model a part in a few stages (2–4 batches), each with `expect` values (volume, bounding box, bodies) worked out from §1.4. A wrong expectation caught in the batch is cheaper than a wrong part found at review.
- Use SolidCraft's Hole feature (`solid.hole`) for every fastener hole, counterbore and countersink, not cylinder cuts. Model physical parts as closed solids.
- **Put new parts into the main assembly as soon as they exist,** in place, so the person sees them in context; say which assembly and where. When asked to isolate a subsystem for viewing, make a separate view or subassembly, not an edit to the main one.
- Every purchased part placed has a mount: check each motor, bearing, sensor and guide is actually held, not floating in position.
- `solidcraft_look` after each stage that changes the shape. On a large assembly, look at the subassembly you are working in, not the whole machine.
- **Keep the project light.** Backplane snapshots the project into git before every turn, so every large file you write is stored again each time it changes. On the first CAD task in a project, make sure its `.gitignore` has these lines (add any that are missing; never remove existing ones):

  ```
  # CAD: regenerable exports, scratch files and big references (mechanical-cad skill)
  mech/review/tmp/
  mech/review/*.step
  mech/**/*-review*.step
  mfg/**/*-review*/
  mech/**/*.bak
  .~*.lock
  research/**/*.step
  research/**/*.mp4
  ```

  Then: export STEP files at milestones, not after every batch; write review, sweep and scratch exports to `mech/review/tmp/`; keep big reference models (tens of MB) under `research/` and never copy them into `mech/` or a worktree; name one-off review exports `*-review.step`. Keep part and assembly `.sc` files and the STEP/DXF/3MF files a fab file points to tracked; those are the design and the deliverables. If `.git` is already over about 500 MB, say so in the report and name the biggest files; don't rewrite history yourself.
- Heavy supplier or legacy models (hundreds of solids): import once, then use a simplified copy or envelope box in working assemblies, and the full model only for the final check.

## 4. Process

Pick the process before detailing, because it sets the wall, hole and corner rules. Reuse the choice from §1.1; record it in the part's fab file (`kind` and `options`).

- 3D printing: [references/additive.md](references/additive.md).
- CNC: [references/cnc-machining.md](references/cnc-machining.md).
- Sheet metal: the `sendcutsend` skill when SendCutSend makes it, otherwise [references/sheet-metal.md](references/sheet-metal.md).

Take limits from the chosen shop's current published rules (Backplane's fab: the `fab_profile` tool). Never borrow another shop's limits. Apply a coating allowance only when a coating is specified.

## 5. Purchased parts, fasteners and fits

- **Fasteners come from McMaster-Carr where McMaster stocks them:** screws, nuts, washers, inserts, pins, standoffs, retaining rings. Use the McMaster part number in the BOM and its Simplified STEP in CAD. Go elsewhere only when McMaster doesn't carry the part, or the project names another source (a shop's own PEM hardware, a kit supplier's screws).
- **Screws into plastic: self-tapping screws first** (pilot hole and boss from defaults.md), heat-set inserts only for frequent disassembly, high load, a needed machine thread, or brittle resin.
- **Starting values** for screw holes, counterbores, self-tapping pilots and bosses, heat-set inserts, printed clearances, bearing fits and O-ring grooves: [references/defaults.md](references/defaults.md). Use them for the first version instead of looking each one up; a supplier's or shop's own value wins.
- Fasteners, inserts, bearings and purchased parts: [references/interfaces.md](references/interfaces.md).
- Any clearance, press fit, sliding fit or tolerance stack: [references/fits.md](references/fits.md). A nominal clearance in the model does not prove a fit.
- **Supplier CAD:** prefer simplified STEP without modelled threads. Record a thread in `docs/supplier-threads.md` (part number, location, size, pitch, source) only where something you design screws into it or it into something you design. Never guess pitch from diameter; if unknown, flag it.

## 6. Assemblies

- Placing parts, joints, travel and assembly order: [references/assembly.md](references/assembly.md). SolidCraft's `solidcraft-mechanisms` reference has the joint commands.
- Keep each manufactured part in its own file, and use one assembly file to place them.

## Known traps (from earlier projects)

- **Work on the main checkout.** Mechanical files live in the project's main folder. If you are in a Backplane worktree and its `mech/` differs from the main folder's, say which you changed and get it merged before anyone else edits the design; two diverging copies of an assembly cost more than any check.
- **Save early.** A design opened in the person's SolidCraft window with unsaved agent changes can be taken for their edit and lock further changes until they click Save. Give new designs a file at once.
- **Fit the stated envelope before detailing.** Check that the listed parts fit the size the person gave (key rows across a board width, display plus keypad down its length) before modelling; ask if they don't.
- **Linkages and slides:** check the swept envelope at both ends of travel in the layout (§1.5), not after the parts exist.
- **Pins in a moving joint** that cross another link: split them or give each side its own pin before the clash check finds it.
- **Supplier sizes:** don't trust a guessed placeholder; import the model or draw from the dimensioned datasheet.
- **Printed bores** come out small and droop across layers: teardrop or ream, and say which.

## 7. Review and verify

Run these once per completed assembly or subassembly, and for any part that goes out on its own (a print, a quote, an order). Not after every part, feature or batch.

1. **Rebuild.** `solidcraft_summary` shows no failing features and no open bodies.
2. **Interfaces.** `inspect.interference` on the subassembly. Tell intended thread or press overlap apart from real collisions.
3. **Motion,** where something moves: both ends of travel plus the positions nearest an obstacle (a handful of positions, not hundreds), or one `joint.sweep`.
4. **Parameters,** for a significant parametric edit: `solidcraft_check_parameters` across each driving parameter's valid range.
5. **Grade the checks** listed in §1.4. Take each value from the model (`solidcraft_measure`, `inspect.*`), not from the parameter you set, with each limit's real source. Save them as one `mech/review/<assembly>_checks.json` per assembly and run `python -I <this skill's folder>/scripts/review.py --md <file>`; paste its table into the report ([references/review.md](references/review.md)). A check with no evidence stays as `"value": null` and reports UNVERIFIED. Use the script; don't write a new script per check.
6. **Manufacturability gate,** for any part that goes out and at release: [references/dfm-gate.md](references/dfm-gate.md). Clean geometry plus the process rules, measured by tools (`fab_profile`, `scs.py dfm`, `inspect.*`, the reopened export), not by eye.
7. **Deliver** per [references/delivery.md](references/delivery.md): exports, BOM, fab file. Remove `.bak` and scratch files from `mech/`.
8. **Report** in the reply, not in new files: what changed, what was measured, what failed or is unverified, and the revision you checked if copies differ. Keep one review note per assembly at most. Label incomplete designs as prototypes.
