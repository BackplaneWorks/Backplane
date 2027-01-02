# Design review

Backplane's own review of a design, deterministic checks first. Code: `native/host/src/review/`; findings in lane E's model
(`kicad/findings.rs`: `{id, source, severity, rule, title, detail, anchors, fix}`), so the Checks list, the phones and "Fix with agent"
take them as they take DRC and ERC.

## Severity

`error` must change (the fab refuses it, or the order cannot be made), `warning` should change, `info` a note (a capability that costs
more, a value between the fab's limit and Backplane's recommendation, a board setup minimum the person may raise). In `review.md` and
the tool's answer: "must change", "should", "note".

## Sources (`review/checks.rs`)

- `drc`, `erc`: E's runs (kicad/checkrun.rs). A full or order review asks for them fresh and waits (5 minutes at most). They are of the
  saved files: a check KiCad ran on unsaved edits does not count, and the review's own run is always kicad-cli's (the open document is not
  touched). What did not run is listed as not checked, with why, and in `not_run`,
  and the verdict is then "issues", never "ok". A check put off for lack of memory ends the wait at once ("it needs about 2.0 GB free and 0.6 GB is free"). Fresh is asked of the files themselves (`checkrun::watch_now`): the check loop sees a save seconds
  later, and until then its last result is of the design before it.
- `fab`: the DRC rules' fab section missing or stale (fix: `fab_profile {action: "drc"}`); the person's rules that allow less than the
  fab (a conflict) or only what costs more (a note); board setup minimums under the fab's (notes: the person applies them from the Fab
  panel); the fab file's options against the fab (layer count, thickness and finish it offers, layers and thickness against the board);
  the board's size; the narrowest track, the smallest via (a microvia against the microvia minimum) and pad hole against the free and
  costs-more limits and the recommendation (tracks 0.127 mm, vias 0.3/0.45 mm).
- `bom` checks the complete BOM, including lines beyond the [panel's display limit](MANAGEMENT.md#bom-mgmtbomdigest). Each placed line needs an MPN. One supplier
  code assigned to different MPNs or a returned code or model contradicting the schematic is an error. A manufacturer name
  mismatch or different footprints for the same maker and MPN merit review. The stock check adds quantities across every
  populated line using the same catalogue item. Short stock and EOL parts must change, NRND parts should change and extended
  parts get a note. Catalogue conflicts count as findings and are excluded from the unanswered lookup count.
  Lines still waiting for a response are listed. The lookups start with the
  review and its other checks run meanwhile: it waits for them up to 20 s from its start (longer only while those checks still run), less
  when lookups are paused by a rate limit, two calls in a row failed, or nothing at all was heard for 8 s. They go on behind it, and what
  comes later is there for the next review; one within a minute also has the time the early stop left. The hub log says how many lines stayed without an answer.
  So does the review, beside its verdict ("Parts not checked: the service did not answer, 11 of 11 lines. This matters only if the fab places
  the parts."; also: is busy, refused, did not answer in time): in `parts` {open, of, why} of the run, in the Fab panel, over the Checks list, `review.md`, the
  tool's answer (`parts_not_checked`), and once in a buy thread when its gate passes. Rigid boards only, not one whose fab file says it comes
  bare, and nothing when the person turned the parts search off. It is no finding: verdict, counts, `not_run` and the order stay as they are.
  A kept order review with such lines is recorded again by asking for the parts alone; DRC, ERC and the rest of it stand.
- `outputs` checks the newest matching Gerber set in the board’s own `mfg/`, then the project’s `mfg/`.
  Job metadata or matching layer filenames identify the board. A custom prefix still works for a single board.
  The checks cover every copper layer of the board, the outline, both masks, the drill files, and their smallest
  tools against the fab's smallest hole (laser files against the microvia minimum). A full or order review also exports the saved board
  again and compares it with the set (review/fresh.rs): copper, masks and outline layer by layer (dates left out; a layer is known by its
  Gerber's own words, so a renamed one counts too), and the holes by place, size and plating, whatever the drill files' units and however
  they are split. The export is made the way the Buy it skill makes it; only when that does not match whole, once more with the board's
  own plot settings, always as Gerber. Differences count against the closer of the two. A set made by another KiCad (only the outline and
  the holes are compared), with other options or from another origin is not called out of date: before an order a finding says that its age
  is not known (should, as for an outdated set), in a full review a line does.
  The [copper check](CERTIFIED_GERBER_NETLIST_BENCHMARK.md) flags a second path around a net tie as a short.
  It uses X2 net attributes on save. Full and order reviews use the exported schematic netlist when available and fall back to X2.
- `assembly` (assembled rigid boards): parts on both sides (a note: the standard service), fiducials then, the placement file in the
  outputs against the board (parts missing, parts on the other side).
- `mech`: fab files of 3D-printed, CNC and sheet metal parts: their own DFM results (a SendCutSend part's failed rules with their sources).
  Geometry rules (walls, radii) need the model: they belong to the agent-judged review.

## Agent-judged checks (`review/judged.rs`)

Kept apart from the deterministic ones, never mixed in silently: a part's symbol and footprint against its datasheet.

- `design_review {scope: "judged"}` hands the agent the evidence: for each part worth it (ICs, connectors, transistors, crystals, anything
  with six pads or more, with an MPN), most pins first, 24 at most (`more` counts the rest): reference, value, MPN, maker, the datasheet
  link (the symbol's), the symbol's pins `[number, name, type]` from the schematic's own library copy, the footprint's pad count, numbers
  and smallest centre-to-centre distance from the board; and what to do (`how`): the parts service (pcbparts jlc_get_part, jlc_get_pinout,
  cse_get_kicad) and the datasheet, mismatches only, never a guessed pinout.
- `design_review_judged {findings: [{reference, pin?, severity, title, detail, page, confidence, fix?}], checked, unchecked}` records the
  answer: source `judged` in the Checks list (`meta.judged: true`, label "Datasheets"), each finding anchored to the part (and pin), with
  the datasheet page (required) and the confidence in its detail; a section of its own in the run (`judged`, kept while the design is the
  one judged) and in `review.md` ("Agent-judged (datasheets)"). Its must-changes join the order's issues.
- When: on request (the Fab panel's Datasheets sends the hub's request as the person's message in the pane's thread), and before an order
  (the manufacturing review's instructions: `design_review` scope order, then judged). Never on save.
- On copies: Board A hands 24 parts (3 more), from the nRF54LM20 (98 pins and pads) down; Board B main 5.

## A run (`review/mod.rs`)

`design_review {scope}` (every thread's tool): `full` (default) or `order` (DRC and ERC fresh) or `save` (file checks only). It keeps the run
in `.backplane/design-review.json` (`{at, scope, fingerprint, rev, took_ms, counts, by_source, skipped, not_run, verdict, findings}`), writes
`.backplane/review.md` and publishes it as info `review.<digest>` (findings cut at 300). On a copy hub nothing is written.

The findings, the fingerprint and `rev` (the files DRC and ERC ran on; null for one that was not fresh) are of the same files. When the
design is saved while the review runs, it runs once more; saved again during that, the result is kept with an empty fingerprint and says so
first in `skipped`, and nothing takes it for the design's review.

`order_review {action: "record"}` rests on it: the run for the design as it is now (the order fingerprint, and `rev` against the files on
disk), else a run of scope `order` first; the record carries that run's fingerprint, so a save since then leaves it stale (the answer says
`current: false`); its must-changes lead the issues and make the verdict "issues" whatever the agent says; `review.md` is the run's findings with the
agent's notes. A DRC or ERC that did not run (`not_run`: failed, put off, not started or not
ended in 5 minutes) leads the issues ("DRC did not run on the saved board: <why>"), so the gate asks the person. Such a run is never
answered from again: the next `record` runs what is missing (a DRC still running is waited for, not started over). A project with no board
has no DRC to run, one with no schematic no ERC. The Buy gate is unchanged: a review older than the design or the rules it was checked against is stale and
asks again. So does a record of an older hub, which did not note the rules (`docs/order.md`, Manufacturing reviews). `rev` is made of file
times: it decides whether a kept run is used again, never whether a record is current (a fresh checkout has new times).

## When (`review/policy.rs`)

On demand (the tool); before an order (`order_review record`); on save, scope `save`, for a project shown in the last 30 minutes, after
1.5 s of quiet, one run at a time, not with under 400 MB free. A save is a change of the board, of any sheet the root sheet reaches (64 at
most), of the custom rules, of the rules in the `.kicad_pro` or of a fab file; a look costs file times, and only a new or changed sheet or
project file is read.

## Phones

All hub data: `review.<digest>` (the run: verdict, counts by source, what was skipped, findings), the Checks list's sources (`mgmt.checks.<digest>`
and `kicad.checks.list`, with `judged` rows marked), and the Fab panel's `review` (`mgmt.fab.<digest>`: the last run's verdict and counts,
`running`, `judge`: the request Datasheets sends).

## In KiCad: review markers (Backplane KiCad bp.13)

Where the open KiCad has `SetHostMarkers`, each review run also sends its findings (DRC and ERC excepted: KiCad draws its own) as one
named marker set, `review`, to each editor: the board's findings to the PCB editor, the schematic's to the schematic editor, worst
first, at most 400 each, placed on the finding's items (KIIDs) or its point. Markers are host state: nothing is written to the design,
its DRC/ERC results or its undo; a run with no findings clears the set. A click on one (ET_MARKER_CLICKED, set `review`) opens the
Checks panel and publishes `review.clicked.<digest>` {id, at} for the panel to show that finding. Older runtimes get nothing (no
command, no call). Linux-tested so far; nothing platform-specific in it.

## DRC second opinion (stock KiCad 10.0) and the zone-fill warning

Backplane KiCad bp.10 to bp.12 can miss a short inside a zone fill: its DRC can leave real fill copper out of the check, so a track
of another net inside a GND fill passes (in the CLI and the editor alike; the saved copper and Gerbers are right). bp.12.1 fixes it
and advertises the capability `drc-zone-guard`. Source `stockdrc` ("Stock DRC (second opinion)", review/stockdrc.rs):

- When the runtime lacks `drc-zone-guard` and the board has filled zones, one should-level finding says this KiCad build's DRC can
  miss a short inside a zone fill, and to get a second opinion before ordering. `order_review record` appends the same words to its
  summary, so the Buy flow's review never reads as clean on that DRC alone.
- On a full or order review (never on save; under a memory guard), when a stock KiCad 10.0.x `kicad-cli` is on the machine (one
  that is not a Backplane runtime: no manifest.json beside its bin/, not the runtime in use; `BACKPLANE_STOCK_KICAD_CLI` for tests),
  the board's .kicad_pro, .kicad_pcb and .kicad_dru are copied to the hub's cache, exported with the runtime's
  `project downgrade --target 10.0` (forced only when a feature must be dropped, and the dropped features named), and checked by
  stock `pcb drc --format json`. Each violation stock reports that the runtime's DRC did not (same type and items, or the same type
  at the same places; unconnected items, library checks and exclusions left out) is a finding: errors are must-change, warnings
  should. After a forced export, only a short stays a must-change; anything else becomes a should naming what was dropped. When
  stock ran and added nothing, the warning drops to a note: "Second opinion (stock KiCad 10.0.x DRC on the exported project): no
  additional violations". Stock staying quiet is said as that, never as the board being clean. The copy is removed after the run.
- The stock report is kept in the hub's cache (review/kept.rs) and read again while everything it depends on is the same: the three
  files, both KiCad programs, KiCad's path variables, language and footprint tables. Only a run that ended well is kept. A board that
  draws text with system fonts is checked anew each time.
- With `drc-zone-guard` present the warning and the note go; the stock cross-check still runs when stock is installed.

Measured: Board A copy, bp.13 test build against stock 10.0.7, 534 vs 564 violations, no extras (the export dropped the custom
rule 'U1 fanout area', so a forced export). Linux-tested; the install paths for macOS and Windows are in, untested.
