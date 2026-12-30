# Mechanical review

Define the affected parts, configurations, and requirements before inspecting. Gather evidence with SolidCraft (measure, `inspect.holes`, `inspect.interference`, section views, `solidcraft_look`) and the relevant shop limits. Include failed features, sketch constraints, regeneration, interface alignment, motion, manufacturing limits, BOM reconciliation, and export checks as applicable.

For automated comparisons, run the bundled [review script](../scripts/review.py) with Python 3 and a JSON file. It evaluates supplied evidence only. It does not connect to CAD or discover omitted checks. Include a row with null measurements for every planned check lacking evidence. Use consistent units per row.

Example input with illustrative values:

```json
[
  {"item":"Bracket / slot","source":"shop limit and CAD measurement","unit":"mm","value":4,"min":3},
  {"item":"Shaft / clearance","source":"fit requirement and measured limits","unit":"mm","bore":[10,10.04],"shaft":[9.95,9.98],"min":0.03},
  {"item":"Assembly / unexpected collisions","source":"motion check pending","unit":"count","value":null,"max":0}
]
```

Run it as `python -I <skill folder>/scripts/review.py checks.json` for JSON, or with `--md` for a ready-to-paste table with pass/fail/unverified counts. Specify at least one inclusive bound. For equality set both bounds to the target. The fit form checks the entire diametral clearance range. Use separate rows per dimension for a vendor envelope in one permitted orientation. Keep advisory findings separate from hard limits.

Exit codes are 0 for all supplied checks passing, 1 for any failure, and 2 for incomplete evidence or malformed input without a known failure. Inspect every result. A passing subset cannot establish full readiness.

Report each finding with component and feature, measured value or range, criterion, evidence source, and proposed correction. Include omitted checks and reasons. Keep one checks file per assembly or subassembly, and grade it with this script rather than writing a new script per check. Run this review once per completed assembly or subassembly, not after every part. After corrections, rerun the affected checks for that assembly and verify restored parameters and poses.
