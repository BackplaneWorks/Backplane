# CNC machining

## Before modelling

1. **Shop.** Reuse the project's; else ask: Backplane's fab (`fab_profile`, kind `cnc`), [SendCutSend](https://sendcutsend.com/services/cnc-machining/), another shop, or in-house. Get its current official design and submission rules for the process, material grade and condition, part size and finish. Record shop, process, material, links and limits in the fab file (`kind: "cnc"`) and project notes.
2. **Critical features.** List fits, datums, mating faces and sizes that must survive finishing, and compare them with the shop's capabilities. Resolve conflicts before modelling those features. Flag an unknown limit and agree a provisional value for concept work.
3. **Axes.** Confirm the shop offers what is needed: 3-axis, indexed 3+2, or simultaneous 5-axis. Features on several faces do not by themselves need 5-axis.
4. **Part size.** Use the shop's minimum and maximum for that service, material and axis count, not machine travel, and never a 3-axis maximum for 5-axis work. Unclear limits are unverified until confirmed.

After modelling, measure each part alone in its own coordinates, protrusions included, hardware excluded, in the shop's convention and units. Milling: all three dimensions against the limits in one permitted orientation. Turning: maximum outside diameter and length. Record size, range, service, source and result, with the limiting dimension if outside. Propose alternatives before changing functional sizes or shops. Claim a fit only when every limit is met.

## Features: before detailing and again after

A passing envelope says nothing about features. Get the shop's current limits per feature type (SendCutSend: [CNC guidelines](https://sendcutsend.com/guidelines/cnc-machining/) as well as the service page).

- Separate drillable round holes from milled holes, slots and pockets. Use the smaller drilled minimum only for eligible drill sizes; if unsure and below the milling minimum, flag it.
- **Milling:** narrowest cutout or slot, smallest inside radius, pocket width, depth against diameter or width, undercuts, thin walls and webs (thickness, height, support), clearance at mating corners.
- **Turning:** shoulders, bores, groove widths, thread runout.
- **Holes and threads:** native features. Separate through from blind, full-diameter depth from drill tip, usable thread from drilled depth. Check bottom clearance, breakthrough and seating faces. Follow the shop's thread representation and callout rules.
- Don't force uniform thickness. Keep tight tolerances and fine finishes for surfaces that need them.
- Separate mandatory limits from recommendations. Report exceptions by part and feature: actual size, criterion, source, correction that preserves fits and hardware. Resolve violations and flag unverified limits before claiming compliance.

## Handoff

- Section deep pockets, intersecting holes and blind features. Critical sizes must be measurable from the chosen datums. Check mating geometry at the tolerance limits where data permits.
- Compare model and exports for units, material, finish, threads, tolerances and surfaces. Follow the shop's file conventions. Reopen exports and check critical geometry.
- Recheck envelope and affected features after any change of geometry, shop, process, material or finish. Report unchecked items; without critical limits or checks, production readiness stays unresolved.
