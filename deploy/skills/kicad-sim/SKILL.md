---
name: kicad-sim
description: "Use for schematic simulation when the selected KiCad runtime exposes sim-run."
---

# kicad-sim

- Use `kicad_sim {path, ops}` (ngspice in KiCad), **batching a full step in one call** so the Simulation tab stays synced.
- Flow: `models` → settle parts (`model`/`exclude`/`import`) → `source`s → `run` with `measures` (`corner`, `phase_margin`, `overshoot`, `ripple`, `settling_time`, etc. — **never pull raw waveforms over wire/context**) → `sweep`/`tune` (read-only unless write asked).
- Missing models: fetch the maker's SPICE model by MPN from the maker's own site and `import` into `sim/models/` (keep source & licence). If missing/gated (login/licence/paid), stop and ask the person—never substitute a generic model.
- Never invoke `ngspice`/`kicad-cli` directly or edit `Sim.*` fields.
