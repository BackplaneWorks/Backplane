# Sheet metal (shops other than SendCutSend)

For SendCutSend use the `sendcutsend` skill.

1. **Shop first.** Reuse the project's, else ask before setting bend rules. Backplane's fab: `fab_profile`, kind `sheetmetal`. In-house: the shop's tooling and bend tables.
2. **That shop's rules only,** current and for the exact material, thickness and operations: cut minimums, bend radius, K-factor, flange length, hole-to-bend, hardware, finish. Record the links. If a rule isn't published, say so and agree a provisional value first.
3. **Native sheet metal.** `sheet.manage_rules` sets thickness, radius and K-factor. Build with `sheet.flange`, `sheet.tab`, `sheet.hem`, `sheet.fold`, or `sheet.convert` an existing solid. Never hand in a generic solid as a sheet part.
4. **Flat pattern:** `sheet.flat_pattern`, `sheet.export_dxf`, and `sheet.export_bend_table` if useful. Check for overlaps; don't apply bend compensation twice.
5. **Fixed sizes:** note which formed sizes must hold (inside clearance, outside envelope, hole positions) and recheck them after any thickness or radius change.
6. **Press-in hardware:** `sheet.hardware` with the shop's exact part number. Check hole size, thickness range, distance to edges and bends, install side. Keep it out of the cut pattern. Settle whether it goes in before or after bending and finishing.
7. **Review** folded and flat views, with sections at tight corners; look for bends or operations to remove. Record shop, material, thickness and bend rule in the fab file (`kind: "sheetmetal"`, flat-pattern features measured). Recheck everything if any of them or the operations change.

Consider grain direction only when the person, the shop, or a cosmetic or functional need calls for it.
