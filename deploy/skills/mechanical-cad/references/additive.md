# 3D printing

## Process

Reuse the project's printer or service; if unknown, ask in-house or ordered, process and material. Record it in the fab file (`kind: "3dp"`, `options.process`, `material`, `color`). Don't impose one nozzle, material or clearance on every machine.

- **In-house:** build volume, nozzle and line width, layer height, material, supports.
- **Ordered:** Backplane's fab: `fab_profile`. Another service: its current published limits (walls, holes, gaps, clearances, file rules), with the source.
- Check the part in its print orientation, with supports and brim, against the build volume. Keep the assembly pose separate. To split a part, propose seam, alignment and fastening before changing functional geometry.

## Design

- **One flat orientation, ideally no supports,** decided before modelling and stated in the report: flat base, overhangs ≤ 45°, chamfers instead of downward fillets, short bridges.
- **FDM:** orient for load paths, layer adhesion, bed contact and mating faces; parts are weaker across layers. Walls are whole multiples of the line width; check small horizontal details against the layer height. Check bridges, islands and first-layer squish.
- **Holes:** horizontal or angled ones get a teardrop (apex up, full round clearance kept), or reorient or ream if the bore must stay round. They print small and droop: say which fix you used. Vertical holes stay round.
- **Solid parts** stay solid; infill is the slicer's job unless internal geometry has a function. Consider creep under screws, heat, moisture and UV.
- **Resin:** no suction cups, trapped resin or islands; mind support scars. Add drain and vent holes.
- **Powder (MJF/SLS):** powder-removal paths, warping of thin flats, gaps between moving or nested parts.

## Fits and inserts

Classify each interface: press, friction, removable, sliding, free-running or print-in-place. State clearance per side or on the diameter. For an uncertain critical fit, propose a labelled test coupon printed in the real orientation. Don't compensate for what the slicer already does.

Heat-set inserts, captive nuts, embedded parts: supplier hole sizes. Check surrounding wall, displaced plastic, pull-out direction, iron or tool access, and the layer of any print pause.

## Validate

With a slicer and profile, check first and last layers, perimeters, holes, bridges, supports, time and material. Otherwise say it wasn't done.
