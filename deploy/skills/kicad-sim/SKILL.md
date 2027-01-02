---
name: kicad-sim
description: "Use for schematic simulation when the runtime advertises both sim-run and sim-safe-deck (Backplane-eCAD 10.99.0-bp.18.4+)."
---

# kicad-sim

Every call, including a plain `.op`, requires both `sim-run` and `sim-safe-deck`. If either is missing, tell the person to select Backplane-eCAD 10.99.0-bp.18.4+ in Settings > Labs and reopen the project.

- Use `kicad_sim {path, ops}` (ngspice in KiCad), **batching a full step in one call** so the Simulation tab stays synced.
- Flow: `models` → settle parts (`model`/`exclude`/`import`) → `source`s → `run` with `measures` (`corner`, `phase_margin`, `overshoot`, `ripple`, `settling_time`, etc. — **never pull raw waveforms over wire/context**) → `sweep`/`tune` (read-only unless write asked).
- Missing models: fetch the maker's SPICE model by MPN from the maker's own site and `import` into `sim/models/` (keep source & licence). If missing/gated (login/licence/paid), stop and ask the person—never substitute a generic model.
- Never invoke `ngspice`/`kicad-cli` directly or edit `Sim.*` fields.
