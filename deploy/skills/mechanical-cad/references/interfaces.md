# Fasteners and mechanical interfaces

## Establish the interface

Identify mating face, locating features, axes, orientation, pattern origin and installation side. Separate features that locate from those that clamp. Drive both sides from shared dimensions or stable datums, without circular references.

For purchased items, check the exact variant against current manufacturer data: key dimensions and units of the import, mounting face, pilot, bolt pattern, projections, connectors, cable exits, service space. Record what simplified CAD leaves out if it affects verification.

## Each joint

1. Clamped stack, receiving material, removability, environment, load. Reuse compatible sizes and drivers. Check material compatibility and insert or proprietary fastener requirements.
2. Clearance, tapped, pilot or insert hole by function; close, normal or loose by the standard and alignment needs. Get proprietary pilot data for the actual material, with source and units.
3. Native hole features. Match countersink angle and seating depth, or counterbore diameter and depth, to the head and washer. Check edge distance, remaining material and the full driver path.
4. Use the supplier's length datum. Compute minimum engagement at maximum grip and maximum penetration at minimum grip, with washers, unthreaded shank, lead-in, runout, drill tip and bottom clearance. Check protrusion in through holes. Prefer computed engagement to a universal multiplier.
5. Shafts, pins, bearings: shoulder clearance, axial retention, locating direction, the supplier's fit for the load and housing. Run [fit checks](fits.md).

After inserting or swapping, check every occurrence: coaxial, seated, insertable, removable, clear of neighbours. Name expected thread overlap by pair and region; inspect any overlap elsewhere.

## Supplier CAD

Use the supplier's STEP; for McMaster-Carr choose **Simplified STEP** (it may need the Backplane browser, `preview_*`, and a login). If you can't get a model, say so before substituting one, and replace stand-ins later. Keep the supplier part number in the component name or metadata.
