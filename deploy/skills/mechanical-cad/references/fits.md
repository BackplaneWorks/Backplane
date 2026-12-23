# Fits and tolerance checks

1. Identify the functional requirement, datum, direction, units, and inspection state. Define allowable minimum and maximum clearance, preload, or travel. Record whether dimensions are before or after finishing.
2. Use the specified ISO or ANSI system, nominal size range, and applicable supplier limits. Verify limits from an authoritative table. Do not infer a class from nominal size or silently mix systems. Compare required tolerances with the selected process.
3. For a coaxial bore and shaft, minimum diametral clearance is smallest bore minus largest shaft. Maximum is largest bore minus smallest shaft. Entirely positive gives clearance, entirely negative gives interference, and a span across zero allows either. Flag exact zero as a line-to-line boundary. Divide by two for radial clearance only when concentric.
4. For a linear stack, choose a datum and sign for each contributor. Add minima and subtract maxima for the lower bound. Add maxima and subtract minima for the upper bound. Count each physical contribution once. Evaluate shared dependencies together. Use statistical estimates only with justified distributions and correlations.
5. Account for position, orientation, surface condition, and assembly misalignment separately. Include specified coating buildup once per affected surface. For material-dependent thermal movement, evaluate the operating extremes using documented expansion data and actual constraints.
6. Report the limiting combination, margin to the requirement, and unresolved contributors. Check manufacturability and measurement access. Nominal clearance alone cannot establish fit.

Example in mm: a bore of 10.00 to 10.04 and shaft of 9.95 to 9.98 yield 0.02 to 0.09 diametral clearance. A required minimum of 0.03 fails by 0.01 even if the nominal CAD assembly clears.
