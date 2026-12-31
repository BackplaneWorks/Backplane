# Manufacturability gate

Run when a part goes out (print, quote, order) and at release. Add these rows to the assembly's checks file and grade with `scripts/review.py --md`. A row you can't measure is `"value": null`, UNVERIFIED; the part is not ready while a hard row is unverified or failing.

Measure with tools, not from a picture: `fab_profile`, `scs.py dfm`, `inspect.holes`, `inspect.interference`, measured walls, the reopened export. The person shouldn't need to re-check the part.

## Every part

| Row | Pass when |
|---|---|
| Closed solid, one body per part | `solidcraft_summary`: no open bodies, intended body count |
| No failed features | 0 failing |
| No slivers or knife edges | smallest wall/feature ≥ the process minimum |
| Holes are Hole features | every fastener hole from `solid.hole` (`inspect.holes`) |
| Export reopens clean | STEP (and DXF or 3MF): same body count, volume within 0.1 %, same bounding box |
| Units | mm, size matches the model |

## By process

**3D printing**
- Walls ≥ the printer or service minimum (FDM 0.8, load-bearing 1.2; resin 0.8–1.0).
- Overhangs over 45° supported, chamfered or teardropped. Horizontal bores: teardrop or marked "ream after print".
- Fits the build volume in print orientation, brim included.
- Self-tapping bosses: pilot, boss Ø and depth from defaults.md.
- Resin: drain and vent holes on hollow parts, no trapped cups.
- Service: limits from `fab_profile` (kind `3dp`) or its own page.

**CNC**
- Envelope within the shop's limits for that axis count.
- Inside radius ≥ the shop minimum (Backplane review rule: ≥ 1 mm); no undercuts unless offered.
- Pocket depth within the depth-to-width guidance; thin walls ≥ the minimum.
- Thread callout and depth follow the shop's rules; tapped depth ≠ drilled depth.
- Tight tolerances only where needed.

**Sheet metal**
- SendCutSend: `scs.py dfm` passes on the exact file with every service.
- Other shops: flange ≥ 4 × thickness, hole-to-bend ≥ the shop's rule (at least 1 × thickness), bend relief present, flat pattern closed with no overlaps.
- Press-in hardware: hole size, edge and bend distance, sheet range per its maker.

**Purchased parts and BOM**
- Every fastener has a McMaster number (or the named source); counts match the holes.
- Every purchased part is a real model or a datasheet-dimensioned box.
- Every part to order has a fab file measured from the final geometry.
