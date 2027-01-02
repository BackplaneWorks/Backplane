# Exports, BOM and fab files

## Exports

`mech/<part>.sc`, `mech/<part>.step`, `.3mf` (or binary `.stl`) for printing, and the flat DXF of a sheet part (`sheet.export_dxf`). Export only what changed since the last export, then check it:

- **STEP:** reopen, or `viewer_render` (kind `mech`): units, closed bodies, extents, critical features; in an assembly, every part present and placed.
- **DXF:** scale, closed cut contours, no doubled lines, bend lines on their own layer, no hardware or construction geometry.
- **Print files:** prefer 3MF. Separate objects, print orientation kept, purchased hardware left out, mesh watertight, curves smooth enough at `standard` quality before going finer.

## Keep the repo light

On the first CAD task make sure `.gitignore` has these lines; never remove existing ones:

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

Name one-off review exports `*-review.step`. Keep tracked: part and assembly `.sc`, and the STEP/DXF/3MF a fab file points to. If `.git` is over about 500 MB, report it with the biggest files; don't rewrite history.

## BOM

Use `assembly.bom`. List physical items, not bodies: part number, description, make or buy, quantity, material, finish, plus supplier and catalog number when bought. Separate installed quantity from pack size; date any price or stock. Check counts against mounting locations (4 bosses, 4 screws). Fix wrong metadata in the source and regenerate.

## Fab file

Every part to be ordered gets `mech/<part>.fab.json` (`fab-spec` skill). Measure its features from the final geometry (volume, area, size, or flat-pattern numbers) with `solidcraft_summary` or `sheet.measure_body`, never estimates. Update it whenever the part changes: Backplane prices from it.

Name the STEP. Report output paths, units, what was checked, and any file you couldn't verify.
