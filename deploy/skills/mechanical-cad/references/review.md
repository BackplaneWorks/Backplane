# Mechanical review

Define the affected parts, configurations and requirements first. Gather evidence with SolidCraft (measure, `inspect.holes`, `inspect.interference`, sections, `solidcraft_look`) and the shop's limits. Cover failed features, sketch constraints, regeneration, interface alignment, motion, manufacturing limits, BOM and exports as applicable.

## Steps

1. **Rebuild:** `solidcraft_summary` shows no failing features or open bodies.
2. **Interfaces:** `inspect.interference` on the subassembly. Separate intended thread or press overlap from collisions.
3. **Motion:** both ends of travel plus the positions nearest an obstacle (a handful), or one `joint.sweep`.
4. **Parameters,** after a significant parametric edit: `solidcraft_check_parameters` across each driving range.
5. **Grade the critical checks** planned in SKILL.md §1.4. Values come from the model (`solidcraft_measure`, `inspect.*`), not the parameter you set; limits carry their real source. One `mech/review/<assembly>_checks.json` per assembly; run `python -I <this skill's folder>/scripts/review.py --md <file>` and paste its table (format below). No evidence: `"value": null`, reported UNVERIFIED. Don't write a script per check.
6. **Manufacturability gate,** for any part that goes out and at release: [dfm-gate.md](dfm-gate.md).
7. **Deliver** per [delivery.md](delivery.md). Remove `.bak` and scratch files from `mech/`.
8. **Report in the reply,** not new files: what changed, what was measured, what failed or is unverified, the revision checked if copies differ. At most one review note per assembly. Label incomplete designs prototypes.

## Grading with review.py

[scripts/review.py](../scripts/review.py) grades supplied evidence only: it does not read CAD or find omitted checks. Give every planned check a row, with null where evidence is missing, and consistent units per row. Illustrative input:

```json
[
  {"item":"Bracket / slot","source":"shop limit and CAD measurement","unit":"mm","value":4,"min":3},
  {"item":"Shaft / clearance","source":"fit requirement and measured limits","unit":"mm","bore":[10,10.04],"shaft":[9.95,9.98],"min":0.03},
  {"item":"Assembly / unexpected collisions","source":"motion check pending","unit":"count","value":null,"max":0}
]
```

`python -I <skill folder>/scripts/review.py checks.json` prints JSON; `--md` prints a table with counts. Give at least one inclusive bound, or both set to the target for equality. The bore/shaft form checks the whole diametral range. For a vendor envelope, use one row per dimension in one permitted orientation. Keep advisory findings apart from hard limits.

Exit codes: 0 all supplied checks pass, 1 any failure, 2 incomplete evidence or malformed input without a known failure. A passing subset does not establish readiness.

Report each finding with component and feature, measured value or range, criterion, source and correction, plus omitted checks and why. After corrections, rerun the affected checks and confirm parameters and poses are restored.
