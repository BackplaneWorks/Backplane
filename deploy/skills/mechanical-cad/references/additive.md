# 3D printing

## Process

Reuse the project's printer or service. If it isn't known, ask whether the part is printed in-house or ordered, and which process and material. Record it in the fab file (`kind: "3dp"`, `options.process`, `material`, `color`). Don't impose one nozzle, material or clearance on every machine.

- **In-house:** usable build volume, nozzle and line width, layer height, material and support options.
- **Ordered:** for Backplane's fab use `fab_profile`. For another service, use its current published limits (minimum walls, holes, gaps, clearances, file rules) and record the source.
- Check the part in its print orientation, with supports and brim, against the build volume. Keep the assembly pose separate from the print orientation. If the part must be split, propose the seam, alignment and fastening before changing functional geometry.

## Design for the process

- **One orientation, no supports.** Design each printed part so it prints from a single flat orientation, ideally with no supports: a flat base face, overhangs at 45° or less, chamfers instead of downward fillets, teardrop horizontal holes, bridges kept short. Decide the orientation before modelling and state it in the report.

- **FDM:** orient for load paths, layer adhesion, bed contact and mating faces. Check walls against whole multiples of the line width, and small horizontal details against the layer height.
  - **Holes:** check each hole's axis against the build direction. Give a horizontal or angled hole a self-supporting teardrop (apex up, full round clearance kept). If the bore must stay round, reorient the part or ream it after printing instead. Leave vertical holes round.
  - **Overhangs:** check bridges, overhangs, islands and first-layer squish. Prefer 45° chamfers to fillets on downward-facing edges.
- **Solid parts:** keep the part solid and leave infill to the slicer, unless internal geometry has a function. Consider creep under screws, heat, moisture and UV where relevant. Printed parts are weaker across layers than along them.
- **Resin:** avoid suction cups, trapped resin, islands and support scars. Add drain and vent holes.
- **Powder (MJF/SLS):** leave powder-removal paths, watch thin flat areas for warping, and leave enough gap between moving or nested parts.

## Fits and inserts

Classify each interface: press, friction, removable, sliding, free-running or print-in-place. Record each clearance per side or on the diameter, and say which. For a critical fit you're unsure of, propose a small test coupon with labelled candidate sizes, printed in the real orientation. Don't compensate in CAD for what the slicer already compensates.

For heat-set inserts, captive nuts and embedded parts, use the supplier's hole dimensions. Check the wall around them, where displaced plastic goes, the pull-out direction, iron or tool access, and the layer where a print pause is needed.

## Validate

When a slicer and profile are available, check the first and last layers, perimeters, holes, bridges, supports, print time and material use. Otherwise, say the slicer check wasn't done.
