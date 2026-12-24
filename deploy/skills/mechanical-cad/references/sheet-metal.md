# Sheet metal (shops other than SendCutSend)

For SendCutSend, use the `sendcutsend` skill. It reads that shop's live specs and writes the fab file.

1. **Choose the shop first.** Reuse the project's shop. Otherwise, when the person asked for a manufacturable part, ask who will make it before setting bend rules; with no answer after about 5 minutes, use SendCutSend (the `sendcutsend` skill) and say so. For Backplane's fab, use `fab_profile` with kind `sheetmetal`. For in-house work, use the shop's tooling and bend tables.
2. **Use that shop's rules, not anyone else's.** Take them from its current published rules for the exact material, thickness and operations: cut minimums, bend radius and K-factor, flange length, hole-to-bend distance, hardware and finish. Name the sources in your report. If a rule isn't published, say so and agree a provisional value before modelling with it.
3. **Model in native sheet metal.** Set thickness, radius and K-factor with SolidCraft's sheet-metal rules, and build with its flange, tab, hem and fold commands (or convert an existing solid); look up the exact command ids. Never hand in a generic solid as a sheet part.
4. **Make the flat pattern.** Make the flat pattern and export it as DXF (plus a bend table if useful). Check for overlaps, and don't apply bend compensation twice.
5. **Keep fixed sizes fixed.** Note which formed sizes must stay fixed (inside clearance, outside envelope, hole positions) and recheck them after any change to thickness or radius.
6. **Place press-in hardware** with SolidCraft's sheet-metal hardware command, using the shop's exact part number. Check the hole size, sheet thickness range, distance to edges and bends, and install side. Keep the hardware out of the cut pattern. Settle whether it goes in before or after bending and finishing.
7. **Review.** Look at the folded and flat views, with sections at tight corners. Look for bends or operations you could remove. Record the shop, material, thickness and bend rule in the part's fab file (`kind: "sheetmetal"`, with flat-pattern features measured). Recheck everything if the shop, material, thickness or operations change.

Consider grain direction only when the person, the shop, or a cosmetic or functional need calls for it.
