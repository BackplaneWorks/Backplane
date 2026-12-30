# Manufacturability gate

Run this when a part is about to go out (print, quote, order) and at release. It is what makes a part right the first time at the shop. Add these rows to the part's assembly checks file and grade them with `scripts/review.py --md`. A row you can't measure stays `"value": null` and reports UNVERIFIED; the part is not ready while a hard row is unverified or failing.

## Clean geometry (every part)

| Row | Pass when |
|---|---|
| Closed solid, one body per part | `solidcraft_summary`: no open bodies, body count as intended |
| No failed features | 0 failing features |
| No slivers or knife edges | smallest wall/feature ≥ the process minimum below |
| Holes are Hole features | every fastener hole from `solid.hole` (`inspect.holes`) |
| Export reopens clean | the exported STEP (and DXF or 3MF) reopens with the same body count, volume within 0.1 % and the same bounding box |
| Units | the exported file is in mm and the size matches the model |

## By process

**3D printing (in-house FDM or resin, or a service)**
- Minimum wall ≥ the printer or service minimum (defaults.md: FDM 0.8, load-bearing 1.2; resin 0.8–1.0).
- Overhangs over 45° without support are either supported, chamfered or teardropped.
- Horizontal bores: teardrop or marked "ream after print".
- The part in its print orientation fits the build volume, including the brim.
- Self-tapping bosses: pilot, boss Ø and depth from defaults.md.
- Resin: drain and vent holes on hollow parts; no trapped cups.
- Service: limits from `fab_profile` (kind `3dp`) or the service's own page.

**CNC**
- The part envelope is within the shop's size limits for that axis count.
- Inside corner radius ≥ the shop minimum (Backplane review rule: ≥ 1 mm), and no undercuts unless the shop offers them.
- Pocket depth ≤ the shop's depth-to-width guidance; thin walls ≥ the shop minimum.
- Threads: callout and depth follow the shop's rules; tapped depth ≠ drilled depth.
- Tight tolerances only on surfaces that need them.

**Sheet metal**
- SendCutSend: `scs.py dfm` on the exact file with every service passes (sendcutsend skill).
- Other shops: flange ≥ 4 × thickness, hole-to-bend ≥ the shop's rule (at least 1 × thickness), bend relief present, and the flat pattern has closed contours with no overlaps.
- Press-in hardware: hole size, edge and bend distance and sheet range per the hardware maker.

**Purchased parts and BOM**
- Every fastener has a McMaster part number (or the named source), and the counts match the holes.
- Every purchased part is placed from its real model or a datasheet-dimensioned box.
- The fab file exists for every part to order, with features measured from the final geometry.

## Automatic, not by eye

Where a tool exists, use it instead of judging from a picture: `fab_profile` for Backplane's fab limits, `scs.py dfm` for SendCutSend, `inspect.holes` and `inspect.interference`, measured walls, and the reopened export. The report then says what passed and what is still unverified, and the person doesn't need to re-check the part.
