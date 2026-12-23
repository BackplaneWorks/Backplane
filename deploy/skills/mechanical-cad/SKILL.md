---
name: mechanical-cad
description: "Engineering guidelines for mechanical parts (enclosures, brackets, mechanisms; printed, CNC or sheet-metal parts): design intent, process rules, fasteners, fits, assemblies and review. Worth a read for any mechanical CAD work; follow it closely when the person asks for a part that is manufacturable, ready to order, or reviewed."
---

# Mechanical CAD

Guidelines for designing parts well. `solidcraft-cad` is how to drive the tool; this skill is the engineering judgment around it. Use what fits the task: a small edit needs only the affected relationship checked, a concept needs choices that stay easy to change. Follow it closely when the person asks for something manufacturable, fab-ready, or a design review. Parts made by SendCutSend follow the `sendcutsend` skill, and every part to be ordered gets a fab file (`fab-spec` skill).

SolidCraft command names in this skill (`solid.hole`, `inspect.interference`, `sheet.flat_pattern`, ...) show the kind of command to use, not exact ids. Look up the real one with `solidcraft_list_commands {filter}` or `solidcraft_describe_command` before calling it.

## 1. Design intent before geometry

1. **Who makes the parts.** Only when the person asks for something manufacturable ("make it manufacturable", "ready to order", "can this be machined", a named shop or process), check `.backplane/intent.md` for who makes each kind of part (printed: in-house printer or a service, which process and material; machined: which shop; sheet metal: SendCutSend, Backplane's fab or another shop). If it isn't recorded, ask once, and record the answer under Notes in `.backplane/intent.md`. Lean towards asking whenever making the part is in question. Never block on it: if no answer comes within about 5 minutes, carry on with SendCutSend's published capabilities (the `sendcutsend` skill) and say so.
2. Read the request, `.backplane/intent.md`, the existing design (`solidcraft_summary`) and the mating parts: the board's STEP, purchased parts, other `mech/` parts. Separate fixed requirements from preferences, adjustable sizes and assumptions. A measured size alone does not make it a requirement.
3. Decide which sizes drive the design and which follow. If the inside clearance is fixed, a thicker wall grows the outside. If both inside and outside are fixed, flag the conflict instead of picking one.
4. For each critical requirement, know how you will check it: its datum, target or range, and source.
5. Ask only about gaps or conflicts that change the result. Reuse decisions already made in the project.
6. Keep the person's own edits. Change the driving feature rather than patching downstream. Keep independent functions separately editable even when their sizes happen to match.

## 2. The simplest design that works

- Give every part and feature a function. Leave out speculative extras. If the design clearly needs something the person didn't ask for (a drain hole, a cable exit), propose it, add it only as a separately removable feature, and name it in the report. Before removing existing geometry, check mating parts, dependent features, manufacturing and service access.
- Prefer common hardware and drivers, fewer unique parts, fewer secondary operations and simpler assembly. Before making a handed copy, check whether one part can be rotated into both positions.
- Compare alternatives against the same requirements. Keep the existing design when the benefit is unclear.
- For a significant redesign beyond the request, explain the benefit and tradeoff and get the person's agreement first.

## 3. Parameters

- Keep user-facing parameters few and name them for what a designer will change (`wall`, `pcb_w`, `screw_d`). Derive the rest as expressions.
- Choose datums that reflect intent: the board's origin, a mating face, a symmetry plane. Use mirror and circular patterns where the repetition is intentional, so one edit updates the set.
- Use SolidCraft's hole feature for fastener holes, counterbores and countersinks rather than cylinder cuts. Model physical parts as closed solids.

## 4. Choosing the process

The process sets the wall, hole and corner rules, so settle it before detailing. Reuse the choice in `.backplane/intent.md`; otherwise see §1 step 1 (default: SendCutSend's capabilities). Record it in the part's fab file (`kind` and `options`).

- 3D printing: [references/additive.md](references/additive.md).
- CNC: [references/cnc-machining.md](references/cnc-machining.md).
- Sheet metal: the `sendcutsend` skill when SendCutSend makes it, otherwise [references/sheet-metal.md](references/sheet-metal.md).

Take limits from the chosen shop's current published rules. For Backplane's own fab, use the `fab_profile` tool. Never borrow another shop's limits. Apply a coating allowance only when a coating is specified, once per coated surface, and say whether sizes are before or after coating.

## 5. Purchased parts, fasteners and fits

- Prefer simplified supplier STEP without modelled threads. Before reusing a part without its threads, check each threaded interface (size, pitch or TPI, usable depth) against the supplier's data, and mention it in your report. Never guess pitch from diameter.
- If only detailed CAD is available, keep the original unchanged and use a copy with smooth bores and shafts in assemblies. Keep thread callouts in the fabrication data.
- Fasteners, inserts, bearings and purchased parts: [references/interfaces.md](references/interfaces.md).
- Any clearance, press fit, sliding fit or tolerance stack: [references/fits.md](references/fits.md). A nominal clearance in the model does not prove a fit.

## 6. Assemblies

- Placing parts, joints, travel and assembly order: [references/assembly.md](references/assembly.md). SolidCraft's `solidcraft-mechanisms` reference has the joint commands.
- Keep each manufactured part in its own file, and use one assembly file to place them.

## 7. Review and verify

Before calling a design done, as far as the task needs:

1. **Rebuild.** `solidcraft_summary` shows no failing features and no open bodies.
2. **Exercise the parameters.** For a significant parametric edit, try each driving parameter across its range (`solidcraft_check_parameters`). Dependent geometry must follow and fixed interfaces must stay put.
3. **Check the interfaces.** Run an interference check on the assembly. Tell intended thread or press overlap apart from real collisions.
4. **Measure, don't eyeball.** Take values from the model (`solidcraft_measure`, inspect commands), not from the parameter you meant to set. For a manufacturability check, list each requirement with its limit and source (shop limit, datasheet, printer profile, the person's requirement) and run `python -I <this skill's folder>/scripts/review.py <checks.json>` on a scratch file outside the project ([references/review.md](references/review.md) has the format). A requirement with no evidence yet gets `"value": null`, so it reports UNVERIFIED rather than silently passing.
5. **Fix recurring mistakes everywhere.** When you correct a modelling mistake, look for the same mistake in similar parts.
6. **Leave `mech/` clean.** No backup or scratch files, no throwaway test bodies.
7. **Deliver.** Follow [references/delivery.md](references/delivery.md) for exports, the BOM and the fab file.
8. **Report.** Say what was measured, what was assumed and what could not be checked. Never claim a part is ready to make while a hard limit is unverified.
