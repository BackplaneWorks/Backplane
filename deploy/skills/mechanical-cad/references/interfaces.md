# Fasteners and mechanical interfaces

## Establish the interface

Identify the mating face, locating features, axes, orientation, pattern origin, and installation side. Distinguish features that locate the parts from those that clamp them. Drive both sides from shared dimensions or stable datums without circular references.

For purchased items, verify the exact variant against current manufacturer dimensional data. Compare key imported dimensions and units. Check the mounting face, pilot, bolt pattern, projections, connectors, cable exits, and service space. Simplified CAD may omit threads or flexible features. Record omissions that affect verification.

## Design each joint

1. Identify the clamped stack, receiving material, required removability, environment, and intended loading. Reuse compatible sizes and drivers. Check material compatibility and any insert or proprietary fastener requirements.
2. Choose clearance, tapped, pilot, or insert holes by function. Select close, normal, or loose clearance using the applicable standard and alignment needs. Obtain proprietary pilot data for the actual receiving material. Record source and units.
3. Use native hole features. Match countersink included angle and head seating depth, or counterbore diameter and depth, to the selected head and washer. Check edge distance, remaining material, and the full driver path.
4. Use the supplier's length datum. Calculate minimum usable engagement at maximum grip and maximum penetration at minimum grip. Account for washers, unthreaded shanks, lead-in, thread runout, drill tip, and bottom clearance. Check protrusion in through holes. Avoid universal engagement multipliers.
5. For shafts, pins, and bearings, verify shoulder clearance, axial retention, locating direction, and the supplier's fit guidance for the load and housing. Run [fit checks](fits.md).

After insertion or substitution, check every occurrence for coaxiality, seating, insertion, removal, and neighboring parts. Identify expected thread overlap by specific pair and region. Inspect any overlap outside that region.

## Supplier CAD models

**Fasteners: McMaster-Carr first.** Pick screws, nuts, washers, inserts, pins, standoffs and retaining rings from McMaster when it stocks them, and record the McMaster part number. Use another source only when McMaster doesn't carry the part or the project names one (a shop's own PEM hardware, a kit supplier's screws). Use the supplier's STEP for purchased parts. For McMaster-Carr fasteners, choose **Simplified STEP**. McMaster may need the Backplane browser (`preview_*`) and a login. If you can't get a model, say so before substituting one. Keep the supplier part number in the component name or metadata, and replace stand-ins once the real model is available.
