# Exports, BOM and fab files

## Exports

The files live where Backplane expects them: `mech/<part>.sc`, `mech/<part>.step`, and `.3mf` or `.stl` for printing. A sheet part also gets its flat DXF (`sheet.export_dxf`). Export with `solidcraft_export`, then check what you made:
- **STEP:** reopen it or render it with `viewer_render` (kind `mech`). Check the units, closed bodies, extents and critical features. For an assembly, check every part is present and placed.
- **DXF:** check the scale, closed cut contours, no doubled lines, and bend lines on their own layer. Leave out hardware and construction geometry.
- **Print files:** prefer 3MF. Keep separate objects and the print orientation. Leave purchased hardware out of printable meshes. Check the mesh is watertight and curved features are smooth enough.

Finish by naming the STEP. Show it with `mech_tab` (`asked: true`) when the person asked to see it.

## BOM

Use `assembly.bom` from the assembly. List physical items, not bodies. Give each line a part number, description, make or buy, quantity, material and finish. For bought parts, add the supplier and catalog number. Keep the installed quantity separate from the pack size, and date any price or stock you quote. Check counts against mounting locations: 4 bosses means 4 screws. Fix wrong metadata in the source and regenerate.

## Fab file

Every part to be ordered gets `mech/<part>.fab.json`, following the `fab-spec` skill. Measure its features from the final geometry: volume, area and size, or the flat-pattern numbers for sheet metal. Take them from `solidcraft_summary` mass properties or `sheet.measure_body`, never from estimates. Update the file whenever the part changes, because Backplane prices from it.

Report the output paths, units and what was checked, and name any file you couldn't verify.
