---
name: freecad
description: "Mechanical modeling, STEP export, assemblies, and fit checks in FreeCAD."
---

# freecad

Use `solidcraft-cad` for new parts when SolidCraft is installed (`<backplane_solidcraft>`). Use FreeCAD only for existing `.FCStd`/scripts or without SolidCraft.

- **Parts:** one script in `mech/<part>.py` (edit in place; no `*_v2`/`*_B` copies), mm params at top, Z-up, front `-Y`, assert `shape.isValid()`, save `mech/<part>.FCStd`, export `mech/<part>.step`.
- **Assemblies:** one script placing parts + exporting one STEP. Insert vendor/board STEPs via `ImportGui.insert` (keeps colours); first run `App.ParamGet("User parameter:BaseApp/Preferences/Mod/Import").SetInt("ImportMode", 0)` (in-memory; avoids offscreen hang on ImportMode=2).
- **Iterate fast (no STEP colours):** `"<FreeCAD console>" -c "exec(open('mech/<part>.py').read())"`.
- **Coloured STEP (final/view):** give every part a colour that reads as what it is (printed housing, aluminium, rubber, board green). Unset `DISPLAY`/`WAYLAND_DISPLAY`, run `QT_QPA_PLATFORM=offscreen timeout 300 "<FreeCAD GUI>" mech/<part>.py`. After `doc.recompute()`, set `ViewObject.ShapeColor = (r, g, b)` (0–1), `ImportGui.export(objects, 'mech/<part>.step')`, log to file (stdout hidden), end with `os._exit(0)`. Use GUI/console paths from system prompt. Never re-export unchanged STEPs or commit raw STL/OBJ intermediates.
- **Verify/show:** check log & files before `viewer_show` (`kind: "mech"`, `asked: true` only if requested). Static check: `--render mech/a.step mech/b.step` (inspect isometric first in `mech/renders/`, plus front/top/right; report errors). PCB fit check: `kicad-cli pcb export step --board-only` unless component heights matter.
