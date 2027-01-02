# Starting values

For a first version, in mm. Starting points, not guarantees: a supplier's, printer profile's or shop's value wins. Name the one used in the check's `source`.

## Metric screws (ISO)

| Size | Clearance hole, normal (ISO 273) | Tap drill | Socket head Ø × height | Its counterbore Ø × depth |
|---|---|---|---|---|
| M2 | 2.4 | 1.6 | 3.8 × 2.0 | 4.4 × 2.2 |
| M2.5 | 2.9 | 2.05 | 4.5 × 2.5 | 5.0 × 2.7 |
| M3 | 3.4 | 2.5 | 5.5 × 3.0 | 6.5 × 3.3 |
| M4 | 4.5 | 3.3 | 7.0 × 4.0 | 8.0 × 4.4 |
| M5 | 5.5 | 4.2 | 8.5 × 5.0 | 9.5 × 5.4 |
| M6 | 6.6 | 5.0 | 10.0 × 6.0 | 11.0 × 6.5 |

- Engagement: ≥ 1.5 × diameter in aluminium, 1 × in steel. In plastic, self-tap instead of tapping.
- Length: full engagement at maximum grip, no bottoming at minimum grip, 0.5 below the tip.

## Screws into plastic: self-tapping first

**The default for plastic parts:** no insert, hot tool or extra BOM line. Prefer screws made for plastic (McMaster "thread-forming screws for plastic", Plastite and similar 30–35° flanks; EJOT PT/Delta PT elsewhere) over sheet-metal self-tappers, which split plastic more easily.

| Screw (ISO 7049 / DIN 7981 style, or PT equivalent) | Pilot hole in FDM (PLA, PETG, ABS, ASA) | Pilot hole in nylon / PC / tough resin | Boss outside Ø | Minimum engagement |
|---|---|---|---|---|
| ST2.2 / PT 22 | 1.7 | 1.8 | 5.0 | 4.5 |
| ST2.9 / PT 30 | 2.3 | 2.5 | 6.5 | 6.0 |
| ST3.5 / PT 35 | 2.8 | 3.0 | 8.0 | 7.0 |
| ST4.2 / PT 40 | 3.4 | 3.6 | 9.5 | 8.5 |

- Boss Ø about 2.2–2.5 × screw size, with a 0.3–0.5 chamfer or counterbore at the entry against splitting. Pilot depth = engagement + 1. Rib tall bosses to a wall.
- FDM bosses: at least 3–4 perimeters or solid. Along the build direction holds best.
- About 5–10 re-assemblies. Restart in the old thread: turn backwards until it drops in.
- Rigid and standard resins (Formlabs Rigid, Standard, Clear) crack: larger pilot and a test, or an insert.
- If the fit matters, first print a test boss with two or three pilot sizes.

**Use an insert** when the joint is opened more than about 10 times, carries high load or vibration, needs a machine thread for a purchased part, or is brittle resin.

### Heat-set inserts in printed parts (Ruthex-type; check the maker's sheet)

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

- FDM walls: multiples of the line width (0.45), at least 0.8; 1.2–2.0 under load. Resin: at least 0.8; 1.0 or more under load.
- Holes across the layers print 0.1–0.2 small: teardrop or ream.

## Bearings and pins (ISO fits)

- Bearing housing (outer ring) H7; rotating shaft (inner ring) k6; sliding pin H7/g6; locating dowel, press, H7/m6 or the maker's value.
- Grade a fit with the bore/shaft form in `scripts/review.py`, not nominal sizes.

## Seals

- Static face-seal O-ring: 20–30 % squeeze, groove fill under 85 %. Groove sizes: the maker's table (Parker O-Ring Handbook).
- Screws outside the seal line, pitch ≤ about 6–8 × wall thickness.

## Sheet metal

No generic values: bend radius, K-factor, flange and hole-to-bend minimums depend on shop and material. See `sendcutsend` or [sheet-metal.md](sheet-metal.md).
