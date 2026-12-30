# Starting values

Use these to model a first version without a lookup for each feature. Each is a common starting point, not a guarantee. When the part's supplier, printer profile or shop publishes a value, theirs wins. Name which you used in the check's `source` ("defaults.md" or the supplier's page).

## Metric screws (ISO)

| Size | Clearance hole, normal (ISO 273) | Tap drill | Socket head: head Ø × height | Counterbore Ø × depth for a socket head |
|---|---|---|---|---|
| M2 | 2.4 | 1.6 | 3.8 × 2.0 | 4.4 × 2.2 |
| M2.5 | 2.9 | 2.05 | 4.5 × 2.5 | 5.0 × 2.7 |
| M3 | 3.4 | 2.5 | 5.5 × 3.0 | 6.5 × 3.3 |
| M4 | 4.5 | 3.3 | 7.0 × 4.0 | 8.0 × 4.4 |
| M5 | 5.5 | 4.2 | 8.5 × 5.0 | 9.5 × 5.4 |
| M6 | 6.6 | 5.0 | 10.0 × 6.0 | 11.0 × 6.5 |

- Thread engagement: at least 1.5 × diameter in aluminium and 1 × in steel. In plastic, use a self-tapping screw (below) rather than a tapped thread.
- Screw length: choose it so it reaches full engagement at maximum grip and doesn't bottom out at minimum grip. Leave 0.5 mm below the tip.

## Screws into plastic: self-tapping first

For plastic parts, **default to self-tapping screws** straight into a printed or moulded boss. They need no insert, no hot tool and no extra part on the BOM. Prefer screws made for plastics, from McMaster where it stocks them (its "thread-forming screws for plastic", Plastite and similar 30–35° flank screws; EJOT PT/Delta PT elsewhere) over sheet-metal self-tappers, which split plastic more easily. Use a heat-set insert only where it earns its place (see below).

| Screw (ISO 7049 / DIN 7981 style, or PT equivalent) | Pilot hole in FDM (PLA, PETG, ABS, ASA) | Pilot hole in nylon / PC / tough resin | Boss outside Ø | Minimum engagement |
|---|---|---|---|---|
| ST2.2 / PT 22 | 1.7 | 1.8 | 5.0 | 4.5 |
| ST2.9 / PT 30 | 2.3 | 2.5 | 6.5 | 6.0 |
| ST3.5 / PT 35 | 2.8 | 3.0 | 8.0 | 7.0 |
| ST4.2 / PT 40 | 3.4 | 3.6 | 9.5 | 8.5 |

- Boss: outside diameter about 2.2–2.5 × the screw size, with a 0.3–0.5 mm chamfer or counterbore at the entry so the top doesn't split. Pilot depth = engagement + 1 mm. Tie tall bosses to a wall with a rib.
- FDM: print bosses with at least 3–4 perimeters (or a solid boss) so the screw cuts into walls, not infill. Vertical bosses (screw along the build direction) hold best.
- Re-assembly: plan on about 5–10 cycles. Re-start the screw in its existing thread by turning it backwards until it drops in.
- Brittle materials: standard and rigid resins (Formlabs Rigid, Standard, Clear) crack under self-tappers. Use a larger pilot and test, or an insert.
- First print: if the fit matters, make a small test boss with two or three pilot sizes.

**Use an insert instead when:** the joint is taken apart often (more than about 10 times), it carries high load or vibration, it needs a machine-screw thread for a purchased part, or the material is brittle resin.

### Heat-set inserts in printed parts (Ruthex-type, check the maker's sheet)

| Size | Hole Ø | Hole depth | Minimum wall around |
|---|---|---|---|
| M2 | 3.2 | insert length + 0.5 | 1.5 |
| M2.5 | 3.6 | insert length + 0.5 | 1.6 |
| M3 | 4.0 | insert length + 0.5 | 1.8 |
| M4 | 5.6 | insert length + 0.5 | 2.2 |

## Printed-part clearances (per side)

| Fit | FDM (0.4 mm nozzle) | Resin (Formlabs) |
|---|---|---|
| Press / no play | 0.0–0.05 | 0.0–0.05 |
| Snug, removable | 0.1 | 0.05–0.1 |
| Sliding | 0.2–0.3 | 0.1–0.15 |
| Free / print-in-place | 0.4–0.5 | 0.3 |

- FDM walls: whole multiples of the line width (0.45 mm). The minimum practical wall is 0.8 mm; use 1.2–2.0 for walls that carry load.
- Holes across the layers print about 0.1–0.2 mm small. Use a teardrop on a horizontal hole, or ream it after printing.
- Resin walls: at least 0.8 mm; 1.0 mm or more where they carry load.

## Bearings and pins (ISO fits)

- Bearing housing, outer ring: H7. Rotating shaft, inner ring: k6. A pin that should slide: H7/g6. A locating dowel: press, H7/m6 (or as the dowel maker specifies).
- Grade a fit with the bore/shaft form in `scripts/review.py`, not from the nominal sizes.

## Seals

- Static face-seal O-ring: 20–30 % squeeze, groove fill under 85 %. The groove sizes come from the O-ring maker's table (Parker O-Ring Handbook).
- Screws outside the seal line, at a pitch no more than about 6–8 × the wall thickness.

## Sheet metal

No generic values: bend radius, K-factor, flange and hole-to-bend minimums depend on the shop and material. Use the `sendcutsend` skill or [sheet-metal.md](sheet-metal.md).
