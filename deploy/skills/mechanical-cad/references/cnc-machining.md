# CNC machining

## Establish shop capabilities before modeling

1. Reuse the project's selected machine shop. Otherwise, when the person asked for a manufacturable part, ask which shop will machine it: Backplane's fab (limits from the `fab_profile` tool, kind `cnc`), [SendCutSend](https://sendcutsend.com/services/cnc-machining/), another shop, or in-house. Don't block on the answer: with none after about 5 minutes, use SendCutSend's published limits and say so.
2. Retrieve the shop's current official design and submission guidelines. Match capabilities to the selected process, material grade and condition, part size, and required finish. Record the shop, process and material in the part's fab file (`kind: "cnc"`) and name the limits' sources in your report.
3. Identify critical fits, datums, mating faces, and dimensions that must survive finishing. Compare them with the shop's published capabilities. Resolve conflicts before modeling affected features. If a required limit is unknown, flag it and get agreement on provisional assumptions for concept work.

## Verify axis capability and part size

1. For milling, verify the shop supports the required axis capability. Distinguish 3-axis, indexed 3+2, and simultaneous 5-axis where relevant. Do not infer a 5-axis requirement solely from features on multiple faces.
2. Find the current minimum and maximum accepted part dimensions for that service, material, and axis capability. Use the shop's part-size rules, not machine travel. Never transfer a 3-axis maximum to 5-axis work. Resolve conflicting or conditional limits with the shop's published guidance or flag them for confirmation.
3. Screen proposed dimensions before modeling. After modeling, measure each individual part in its own coordinates, including protrusions. Exclude unrelated hardware and assembly components. Use the vendor's measurement convention and normalize units. For milling, compare all three bounding dimensions against their respective limits in the same permitted orientation. For turning, check maximum outside diameter and overall length against the applicable limits.
4. Record measured dimensions, allowed range, service, source, and result for each part. Report the limiting dimension and discrepancy if outside the envelope. Mark unclear limits as unverified. Propose alternatives before changing functional dimensions or switching vendors. Only confirm fit when every applicable limit is met.

## Check feature sizes before detailing and again after modeling

Check local features separately from the overall part envelope. Before sizing features, retrieve the selected shop's current limits for each feature type. For SendCutSend, consult its [CNC machining design guidelines](https://sendcutsend.com/guidelines/cnc-machining/) in addition to the service page.

- Distinguish drillable circular holes from milled holes, slots, and pockets. Verify drill-size eligibility before using a smaller drilled-hole minimum. If eligibility is uncertain and the hole falls below the milling minimum, flag it for confirmation.
- Measure the narrowest internal cutout or slot, smallest internal corner radius, and local pocket widths. Check depths against the applicable diameter or width guidance. Check thin walls and webs against the shop's thickness, height, and support criteria.
- Compare final CAD measurements with the applicable limits. Distinguish mandatory restrictions from recommendations. Report exceptions by part and feature with actual size, published criterion, source, and proposed correction. Preserve functional fits and hardware requirements when proposing changes.
- A passing part envelope does not establish feature compliance. Resolve violations and flag unverified limits before claiming the design meets the shop's rules.

## Review finished features

- **Milling.** Check pocket and slot sizes, corner radii, depths, and undercuts against vendor rules. Verify mating corner clearance.
- **Turning.** Check shoulders, bores, groove widths, and thread runout against vendor rules.
- **Holes and threads.** Use native features. Distinguish through holes from blind holes, full-diameter depth from drill-tip depth, and usable thread depth from drilled depth. Verify bottom clearance, breakthrough, and seating surfaces. Follow the shop's thread representation and callout rules.
- Check thin features against published minimums without imposing uniform thickness. Reserve tight tolerances and fine surface finishes for surfaces that need them.

## Check the handoff

- Inspect sections through deep pockets, intersecting holes, and blind features. Check that critical dimensions can be measured from the chosen datums. Verify mating geometry at the specified tolerance limits where data permits.
- Compare the model and requested exports for units, material, finish, threads, tolerances, and surface requirements. Follow the shop's file conventions. Reopen generated files and check critical geometry against the source.
- Recheck the envelope and affected features after changes to geometry, shop, process, material, or finish. Report unchecked items. Leave production readiness unresolved when critical shop limits or checks are missing.
