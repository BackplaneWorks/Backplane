# Design tool logos

The logo of each design tool in setup's first step, in its own colours: `native/gpui/src/art.rs` `tool_logo` on the desktop, `web/src/provider-mark.ts` `makeToolLogo` in the web client.
Checked 2026-12-28 against each upstream.

| File | Tool | Source | Licence / terms |
|---|---|---|---|
| kicad.svg | KiCad | KiCad's application icon, `resources/bitmaps_png/sources/light/icon_kicad_24.svg` in https://gitlab.com/kicad/code/kicad, editor metadata removed | CC BY-SA 4.0 (the file's own metadata), KiCad's authors; trademark of the KiCad project |
| kicad-blood.svg | Backplane-eCAD | `kicad.svg` with its blue turned red | CC BY-SA 4.0, as the file it is made from |
| tscircuit.svg | tscircuit | `static/logo/ts.svg` in https://github.com/tscircuit/docs, the mark tscircuit.com shows | No licence found in that repository; the tscircuit project's mark. Shown to identify the tool |
| solidcraft.svg | SolidCraft | `assets/branding/logo/solidcraft-mark.svg` in https://github.com/tangency-labs/solidcraft | Apache-2.0 (the repository); SolidCraft's mark |
| freecad.svg | FreeCAD | `src/Gui/Icons/freecad.svg` in https://github.com/FreeCAD/FreeCAD | LGPL-2.1 (the repository); trademark of the FreeCAD project |

## What is not an official mark

- **Backplane-eCAD:** it publishes no logo yet. It is a KiCad-compatible editor built from KiCad's board and schematic design, so KiCad's icon in red stands for it. Replace `kicad-blood.svg` when it has one.

## Terms

The logos only say which tool a row is, never Backplane's own branding.
