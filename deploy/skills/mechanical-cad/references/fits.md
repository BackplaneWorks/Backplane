# Fits and tolerance checks

1. Define the functional requirement, datum, direction, units, and minimum and maximum clearance, preload or travel. Say whether sizes are before or after finishing.
2. Use the specified ISO or ANSI system, nominal range and supplier limits, from an authoritative table. Don't infer a class from nominal size or mix systems. Compare tolerances with what the process can hold.
3. Coaxial bore and shaft: minimum diametral clearance = smallest bore − largest shaft; maximum = largest bore − smallest shaft. All positive is clearance, all negative interference, spanning zero either. Flag exact zero as line-to-line. Halve for radial clearance only when concentric.
4. Linear stack: pick a datum and a sign per contributor. Lower bound = added minima − subtracted maxima; upper bound = added maxima − subtracted minima. Count each contribution once and shared dependencies together. Statistical estimates need justified distributions and correlations.
5. Account separately for position, orientation, surface condition and misalignment. Add coating buildup once per affected surface. For thermal movement, check the operating extremes with documented expansion data and real constraints.
6. Report the limiting combination, the margin and unresolved contributors. Check manufacturability and measurement access.

Example: bore 10.00–10.04, shaft 9.95–9.98 gives 0.02–0.09 diametral clearance. A required 0.03 fails by 0.01 although the nominal CAD clears.
