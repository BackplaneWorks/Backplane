# Embedded KiCad in real use: numbers

What working in embedded KiCad costs on real boards, measured on the machine's GPU. The harness is `test/kicad_embed/real_use_*.sh`: it drives
`backplane-gpui` and a test hub (temp home, stand-in agents) on copies of real projects, never the originals, as a person would (XTest clicks on
the client's controls, XTest pan/zoom/keys into KiCad), with an agent's commits over KiCad's API and the hub's RPCs, while the pane's pixels are
sampled throughout.

## How to run

```sh
# one KiCad at a time on this desktop: run under the kicad-embed-e2e lock (work_run lock)
REAL_HARDWARE=1 test/kicad_embed/real_use_all.sh [OUT]           # every board x runtime, then the table against real_use_budgets.json
KEMBED_BOARDS="hubble" KEMBED_RUNTIMES="bp12" KEMBED_JOURNEYS="switch,edit"   # narrow (names in lib/real_use.sh; journeys below)
REAL_HARDWARE=1 EMBED_MODE=fork BACKPLANE_KICAD_BIN=.../bin/kicad KEMBED_PROJ_SRC=<staged copy> test/kicad_embed/real_use_journeys.sh  # one run
python3 test/kicad_embed/lib/real_use_table.py OUT [--strict]   # the table again; --strict (or KEMBED_REAL_STRICT=1) exits 1 on a miss
REAL_HARDWARE=1 test/kicad_embed/real_use_baseline.sh [OUT]      # embed_perf_e2e.sh on each board x runtime (the first baseline)
test/kicad_embed/real_use_watch.sh                               # Edit then Schematic with a screenshot every 4 s (what a hang shows)
```

Each run prints `PERF <measure> <ms> key=value...` lines and a `JSON` line, and writes `OUT/<board>-<runtime>/real_use.json`; the matrix writes
`OUT/summary.json` (every run, every budget miss). Screenshots: `OUT/<run>/shots/` (each thread round trip, each dialog, the end).

- **Real hardware.** `REAL_HARDWARE=1` runs on a private display the GPU draws (`lib/gpu_display.sh`): a headless GNOME Shell (Wayland only, a
  virtual 1800x1050 monitor at 60 Hz, its own session bus and an empty private system bus, so it never reaches the person's GDM or logind) with a
  rootful Xwayland on it (glamor) and i3 inside, as on Xvfb. Nothing shows on the person's screen; XTest reaches only that Xwayland. The client
  reports `"software":false` (RTX 5080) and KiCad's GAL draws with the GPU (the hub gets no `LIBGL_ALWAYS_SOFTWARE` then). Xvfb has no GPU:
  its numbers are llvmpipe's. `KEMBED_XVFB=1` forces Xvfb.
- **Boards.** `lib/real_use.sh` stages a slim copy (KiCad files, sheets, libraries, 3D models; no backups, build, mfg, git, locks) of
  `~/Documents/projects/Board_A` (hubble) and `~/Documents/projects/Board_B/boards/main` (collar_main).
- **Runtimes.** bp11: the released runtime the person runs (`~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.11`, only read); bp12: the test build
  (`~/.cache/kicad-test/10.99.0-bp.12`, or `KEMBED_BP12=<dir>`). Add a runtime (bp.13 for the floorplanner) as one line in `REAL_RUNTIMES`.
  Each run passes `BACKPLANE_KICAD_BIN` and `BACKPLANE_KICAD_CLI` from the same runtime: the hub starts the KiCad beside the CLI, and agent shells
  export bp.11's CLI, so a run that sets only the first runs bp.11. The KiCad actually running is recorded in `real_use.json` (`kicad_running`:
  its executable, its runtime's SOURCE_VERSION/SOURCE_COMMIT, its API's version), and a run whose KiCad is not the one asked for says FAIL.

### What is measured, and how

- **Pixels** (`lib/pane_sampler.py`): `XGetImage` of the pane's rectangle on the root (what the person sees, composited) about every 2 ms; each
  sample's CRC, and for a new picture the share of its most common colour. A *switch* event (a click, a key, an RPC): `first_change` (old content
  shown until), `settled` (the last change before 400 ms of stillness: click to drawn), `blank_frames` (distinct pictures in between that are
  one colour: a flash of background), `mid_frames`. An *input* event (pan, wheel, drag, routing): the intervals between changed pictures while it
  runs, p50/p95/p99/max and the counts above 33 and 50 ms. A *commit*: the agent's call to the first repaint. The sampler's own cost is checked
  each run: `pan_6s_sample20` repeats the pan with a sample at most every 20 ms; neither shows hitches, so the readback does not make them.
- **Input** (`lib/rt_input.py`): middle-button pan circling at 120 Hz, wheel at 60 notches/s (8 in, 8 out), drags at 60 Hz, keys, each with its
  epoch times. The client's controls come from its `controls` metric (`BACKPLANE_GPUI_RECTS=1`); the editor's tabs register no rect yet, so they
  are clicked at their measured place over the pane (`TAB_AT` in `real_use_drive.py`).
- **Dialogs**: a KiCad window that appears on its own (not an editor frame, not embedded) is recorded with its title and a screenshot and
  dismissed with Return; it blocks KiCad. **Lost editor**: after the thread journey, no KiCad frame over the pane in the X tree is a `lost_after_*`
  miss; the editor is reopened so the rest still measures.

Journeys (`KEMBED_JOURNEYS`): `open` (cold Edit by the client's script; View then Edit three times), `switch` (Board/Schematic/3D 16 times;
another thread and back three times through the command palette), `edit` (pan 10 s, wheel zoom 10 s, click, drag, Delete, Ctrl+Z, a track routed
with X), `coedit` (5 agent tracks while idle; 6 during an 8 s pan), `xprobe` (`editor.kicad.select` of 4 references with zoom), `save` (an agent
edit, then Ctrl+S: written and clean), `sch` (Schematic pan and zoom), `comment` (the fork's CommentSelection to the message in the thread).
`undo` (Schematic: the BOM panel sets C1 to `BP-REDO`, a click on the canvas, Ctrl+Z must give the old value back, Ctrl+Y `BP-REDO`
again, then the panel's `BP-AGAIN` must apply; any miss exits 1). It needs `KEMBED_UNDO_POINT=x,y`, an empty spot of the schematic canvas in
root coordinates (Board_B on the GPU display: `1126,700`): a screenshot taken just before the click must show canvas background there, on a
span of at least 300 px each way, else the journey fails without pressing a key (the pane's toolbars and the message panel are no canvas, and
GTK3 gives the canvas no X window to measure). `KEMBED_UNDO_NO_CTRL_Y=1` leaves out the Ctrl+Y only (a diagnostic: what happens without it).
The plan journey asks KiCad whether plan view is on (`in_plan_view`: until the fork's fix, a harmless RunAction is answered AS_BUSY only
while the plan tool runs) instead of reading pixels, enters it with the person's key when it is off, and never counts a refused RunAction
as done (`run_action`: every RunAction of real_use, `actions_refused` in the results). Withdrawn (Nov 16): "after a layer change with + the
plan tool ignores a corridor click" was the harness's. Its toggle count (a pixel change taken as a flip) drifted by one over ~26 toggles,
the togglePlanView it sent in plan view was answered AS_BUSY and never ran, and at the + presses and the click KiCad was in board view
with the plan drawn as an overlay, so the click went to the selection tool; in a clean session batch 9 takes the click after +. What it
found are two fork items (t1794827460-18): in plan view every gated API call is answered AS_BUSY, and board view's plan overlay looks
like plan view. `KEMBED_PLAN_NO_TOGGLE=1` leaves out the old off/on toggle before the click.
Between Ctrl+Z and Ctrl+Y it idles `KEMBED_UNDO_IDLE_S` seconds (10 by default, 0 leaves it out) after an agent adds a track to the board
and the test requests DRC through `kicad.checks.run` while the person is on the schematic. It must have run
(`undo_idle_ran_a_drc_in_kicad`, else the idle proved nothing) and the schematic must still be KiCad's focused, shown frame with the board
hidden (`undo_idle_stays_on_schematic`); the hub's "not followed" show requests are counted (`undo_idle_show_requests_not_followed`: 0 on
bp.13 batch 6, which no longer sends one; on batch 5 each is the board's raise that 0decc2de6 keeps off the pane).
A run that pins `CLIENT_BIN` must pin `HUB_BIN` too (it fails otherwise: the worktree's own `target/fast` hub would be taken, whatever
its age); each run logs both binaries (`INFO hub` / `INFO client`: path, sha256, mtime, the build folder's `COMMIT`) and `real_use.json` keeps them.
Not yet: schematic-to-board cross-probe by a click, DRC/ERC/Gerbers, hierarchical sheet/move symbol/wire/annotate.

## Budgets

`test/kicad_embed/real_use_budgets.json`. A budget marked `"strict": true` was met on real hardware and fails `real_use_all.sh` on any miss (✗✗ in the table, `STRICT MISS` lines): since 05d847f1e, reopen (300 ms, no blank frame), no blank frame in a later tab switch or a thread switch, and the thread keeping its editor. The rest print only (first Edit, first Schematic, first 3D among them). Proposed and corrected from the
hardware: first paint warm (reopen) <= 300 ms with no blank frame; cold <= 2.5 s; tab or thread switch <= 50 ms click to settled with no blank
frame; pan/zoom p99 interval <= 25 ms and no frame > 50 ms (the display is 60 Hz: a perfect pan is 16.7 ms a frame, and 1 to 2 ms of sampling
jitter puts p99 near 20, so 16 could never pass); routing and dragging no frame > 50 ms; agent commit to repaint <= 100 ms; cross-probe <= 100 ms;
save written and clean <= 300 ms; comment posted <= 300 ms; no KiCad dialog during the journeys; the editor still there after each journey.

## Numbers after lane B's 05d847f1e (2026-11-12, matrix `realuse-m4`, final bp.12 e14e66be, both boards)

Pixel-based, client built at 05d847f1e. Lane B's figures (their run of this harness on Board_A bp.12) beside mine.

| measure | collar bp12 | hubble bp12 | lane B (hubble) | budget |
|---|---|---|---|---|
| first Edit, settled (wait_painted) | 109, 1 blank (74) | cold: 4876 (see note) | 215, 1 blank | 300, 0 blank (non-strict) |
| first Schematic | 93, 0 blank | 63, 0 blank | 443, 1 blank | 50 (non-strict) |
| first 3D | 1258, 1 blank | 11, 0 blank (unverified: see note) | 1243, 1 blank | 50 (non-strict) |
| later tab switches (13) | 22-40, 0 blank | 24-119, 0 blank | 16-34, 0 blank | 50; 0 blank strict |
| reopen (View, Edit) | 18-137, 0 blank | 17-60, 0 blank | 17-31, 0 blank | 300 and 0 blank, strict |
| thread back by palette (Return to settled) | 36-80, 0 blank, editor kept 3/3 | 39-109, 0 blank, kept 3/3 | 6-28 | 50; kept and 0 blank strict |
| thread back by sidebar/page row | 72-80, 0 blank, kept 3/3 | 72-84, 0 blank, kept 3/3 | - | 50; kept and 0 blank strict |
| one click then Ctrl+K / Ctrl+; | 11 / 69 | no / no | - | works |
| Ctrl+; again after Escape | no | no | - | works |
| Ctrl+S written / clean | 97 / 165 | 103 / 261 | - | 300 |
| pan p99 / route > 50 ms / drag > 50 ms | 23.6 / 9 / 3 | 8.6 / 5 / 0 | - | 25 / 0 / 0 |
| editor.kicad.select settled | 320-591 | 401-465 | - | 100 |
| BOM panel: tab / Alt+Shift+B | 110 / 106 | 188 / 76 | - | 100 |
| KiCad RSS editors up / peak (MB) | 3872 / 4219 | 4431 / 4978 | - | - |

Notes. Board_A's first Edit was cold: the harness opens Board and presses Edit 2.5 s later, and Board_A's warm start (it begins when the
Board viewer opens) was not done by then; the hub log shows two "start ... spawned" lines for Board_A 100 ms apart. Board_A's first 3D read
11 ms with no change on screen, which looks like the 3D view not coming up, not a fast switch. Disagreements with lane B: the palette thread
back (36-109 ms here against 6-28), one reopen of 137 ms and later switches up to 119 ms on Board_A; first Schematic is faster here (63-93
against 443).

## Numbers after lane B's fc6a5e500 + cd72ba7c4 (2026-11-12, origin/main 72c32ca3f, matrix `realuse-m3`)

KiCad actually running, recorded in each `real_use.json`: bp11 = 882fdf4c (`10.99.0-bp.11`), bp12 = the final build (8e57d691,
SOURCE_COMMIT e14e66be, at `~/.cache/kicad-test/10.99.0-bp.12`); both variables set. ms; "settled" is pixel-based (click to the last change
before 400 ms of stillness). Earlier columns: the first matrix (5c6dd03c4; bp12 there = pre-release 441259d2).

| measure | collar bp11 | collar bp12 | hubble bp11 | hubble bp12 | before (bp11 / pre-bp12) | budget |
|---|---|---|---|---|---|---|
| first Edit, wait_painted | 3215 (cold) | 129 (warm) | 3797 (cold) | 46 (warm) | 2855-3213 cold | 2500 cold |
| first Edit, pixels settled | n/a (cold: placeholder) | 183, 1 blank | n/a | 91, 1 blank | - | 300, 0 blank |
| a KiCad window visible before Edit | none | none | none | none | - | none |
| board/schematic modified after pre-warm | pcb no, sch ? | pcb no, sch ? | pcb no, sch ? | pcb no, sch ? | - | no |
| KiCad dialogs during the run | Load PCB, Load Schematic | none | Load PCB, Information, Load Schematic | none | Board_A bp12-pre: Information | none |
| first Schematic, settled | 148, 1 blank | 148, 1 blank | 334 | 97, 1 blank | 230-940 | 50, 0 |
| first 3D, settled | 1248, 1 blank | 1312, 1 blank | (70: 3D not shown) | 1396, 2 blank | 1288-1398 | 50, 0 |
| later tab switches (13) | 66-85, 6 blank | 68-83, 6 blank | 66-470, 0 blank | 65-82, 5 blank | 65-87, 5-6 blank | 50, 0 |
| reopen (View, Edit), settled | 112-123, 1 blank each | 110-121, 1 blank each | 111-115 | 112-119, 1 blank each | 101-123, 1 blank | 300, 0 |
| thread away and back | (harness bug: see below) | | | | | kept |
| one click, then Ctrl+K (palette) | no | 36 | no | no | - | works |
| one click, then Ctrl+; (comment window) | 72 | 22 | no (second click: see log) | no | - | works |
| Ctrl+; again after Escape closed it | no | no | no | no | no | works |
| Ctrl+S written / clean | 35 / 53 | 56 / 73 | 56 / 121 | 58 / 113 | 36-57 / 55-192 | 300 |
| pan 10 s p99 / zoom p99 | 20.3 / 18.0 | 20.8 / 22.1 (1 > 50) | 30.2 / - | 16.0 / 16.0 | 19-20 / 17-19 | 25 |
| route a track: > 50 ms frames | 9 | 9 | 3 (max 482) | 5 | 5-9 | 0 |
| move a symbol / draw a wire: > 50 ms frames | 10 / 8 | 10 / 8 | 6 / 5 | 6 / 5 | (new) | 0 |
| BOM panel open: tab / Alt+Shift+B | 184 / 69 | 191 / 56 | 105 / 67 | 99 / 84 | 176-183 / 132 | 100 |
| editor.kicad.select, settled | 437 | 356 | 361 | 351 | 284-405 | 100 |
| schematic click -> footprint selected | 72-75 | 73 | 76 | 77 | (new) | 100 |
| KiCad DRC dialog open / busy (ping max) | 63 / 972 (702) | 60 / 1125 (851) | 152 / 1606 (1338) | 61 / 1635 (1366) | (new) | 300 / - |
| pan p99 while kicad-cli DRC / ERC runs | 34.0 / 27.5 | 30.4 / 36.1 | 21.5 / 35.4 | 24.0 / 22.6 | (new) | 25 |
| KiCad RSS: editors up / peak (MB) | 4059 / 4494 | 4466 / 4872 | 3827 / 4268 | 4573 / 5123 | 3763-3923 / 4143-4374 | - |

Notes. "sch ?": the API's modified call answers nothing for the schematic (it answers for the board), so the schematic's state after pre-warm
is not verified. The pixel "first Edit" on bp11 settles on the "Starting KiCad..." placeholder (it is still for more than 400 ms), so for a
cold start only wait_painted counts. ERC and annotate through the API's RunAction did nothing on either runtime (the names are right), so
those dialogs are not measured. Board_A bp11's 3D tab read 70 ms because the 3D view did not come up in the pane.

## Numbers (2026-11-12, origin/main 5c6dd03c4, RTX 5080, 1800x1050 at 60 Hz, pane 804x920)

ms. Matrix run `realuse-m1`: real_use_all.sh, both boards, both runtimes. Its bp12 columns are the bp.12 pre-release build 441259d2
(`10.99.0-bp.12-851cbefda6`, the only bp.12 then): real_use_all.sh set both the GUI and CLI variables, so these are not bp.11 relabelled, but
they are not the final bp.12 (8e57d691) either; they are re-run when it is installed. The same holds for the baseline below. The screenshot run
that found Board_A's "automatically fixed" modal (real_use_watch.sh) set only `BACKPLANE_KICAD_BIN`, so it ran bp.11.

| measure | collar bp11 | collar bp12 | hubble bp11 | hubble bp12 | budget |
|---|---|---|---|---|---|
| cold Edit to PCB painted | 2855 | 2820 | 3169 | 3213 | 2500 |
| reopen (View, Edit; warm), settled | 104-114, 1 blank each | 106-121, 1 blank each | 101-123, 1 blank each | 120-121, 1 blank each | 300, 0 blank |
| first switch to Schematic | 230, 1 blank | 364, 1 blank | 839, 2 blank | 940, 2 blank | 50, 0 |
| first switch to 3D | 1288, 1 blank | 1301, 1 blank | 1392, 1 blank | 1398, 1 blank | 50, 0 |
| later tab switches (14 each) | 67-82 | 65-83 | 67-87 | 66-82 | 50 |
| ... of them with a blank frame | 6 | 6 | 5 | 6 | 0 |
| thread away and back | (harness bug: see below) | | | | kept |
| pan 10 s: p50 / p99 / max | 16.7 / 19.8 / 21 | 16.7 / 19.3 / 20 | 7.1 / 7.1 | 8.1 / 8.1 | p99 25 |
| wheel zoom 10 s: p50 / p99 | 11.9 / 18.5 | 9.1 / 16.6 | 10.6 / 17.1 | 10.5 / 17.1 | p99 25 |
| pan during agent commits: p99, > 50 ms | 19.8, 0 | 19.6, 0 | 22.2, 1 | 20.6, 1 | 25, 0 |
| route a track 1.5 s: p99, > 50 ms | 89, 9 | 90, 9 | 197, 5 | 212, 7 | 0 > 50 |
| drag a footprint: p99, > 50 ms | 116, 2 | 103, 2 | 31, 0 | 35, 0 | 0 > 50 |
| click select / Delete / Ctrl+Z, settled | 60 / 40 / 27 | 60 / 40 / 24 | 206 / 65 / 53 | 118 / 61 / 56 | |
| agent commit to repaint (idle) | 19-22 | 19-21 | 27-31 | 30-46 | 100 |
| editor.kicad.select: pixels settled | 298-337 | 284-405 | 323-353 | 319-344 | 100 |
| editor.kicad.select: RPC answered | 544-600 | 547-597 | 595-627 | 593-619 | |
| Ctrl+S: written / clean | 36 / 55 | 57 / 78 | 56 / 192 | 56 / 117 | 300 |
| schematic pan p99 / zoom p99 | 21.2 / 18.2 | 21.0 / 18.0 | 20.7 / 18.8 | 20.2 / 16.6 | 25 |
| Comment to Backplane to the thread | 52 | 48 | 45 | 47 | 300 |
| KiCad dialogs during the run | Load PCB | none | Load PCB, Information, Load Schematic | Information | none |

Board_A's pan p50 of 7 to 8 ms: its board redraws faster than the compositor's 60 Hz, so Xwayland shows intermediate pictures.
The RPC times include starting `bun` for `hub_rpc.mjs` (about 50 ms).

### First baseline (embed_perf_e2e.sh, `wait_painted`)

`wait_painted` counts a mapped frame with pixels as drawn, so a warm switch reads 2 to 9 ms whatever is on screen; the pixel sampler above
supersedes it. Board_B: cold 3175 (bp11) / 3315 (bp12), first Schematic 209 / 286, first 3D 223 / 282, save written 209, clean 690 / 231. Board_A:
Schematic never showed (> 30 s, then KiCad unresponsive) because of the modal "An error was found when loading the schematic that has been
automatically fixed. Please save the schematic..." (`Load Schematic`), centred on the screen outside the pane; while it is up KiCad answers no
API ping, the hub reports `unresponsive` and the pane keeps saying "Starting KiCad...".

## Jank, ranked (2026-11-12)

1. ~~**Thread away and back loses the editor**~~ Struck: a harness bug, not the product. With two threads seeded, the journeys' `{"select":0}`
   picked the newest thread ("Other thread 2"), so Board and Edit opened there; "away" went to that same thread and "back" to one that never
   had a viewer. The harness now selects threads by id (`project:p1`, `page-thread:t1`; selecting by index is banned) and asserts each step
   from the client's `shown` metric and the X tree; measured that way (05d847f1e, bp.12) the thread comes back with its editor every time.
2. **KiCad's modal dialogs block it, outside the pane** (open, switch; 3 of 4 runs, and the person's Board_A). `Load PCB`, `Information`, `Load
   Schematic`: top-level windows centred on the screen, not over the pane; KiCad's loop is blocked (no API pings), the hub says `unresponsive`,
   the pane says "Starting KiCad...". Cause: the fork shows load-time message boxes as free top-level dialogs; the hub reports a modal as
   unresponsive instead of "KiCad is asking something" and the client does not bring the dialog to the pane.
3. **First switch to 3D: 1.3 to 1.4 s with a blank frame** (switch; all 4; budget 50). The prewarm (`editor.kicad.prewarm` 2 s after the first
   editor) does not make 3D's first show cheap. Cause: the fork's 3D viewer (its first show builds the GL scene and loads models; prewarm creates
   the frame at size but does not render it).
4. **First switch to Schematic: 230 to 360 ms on Board_B, 840 to 940 ms with 2 blank frames on Board_A** (switch; budget 50). Same cause as 3 for
   the schematic canvas: the first paint at the pane's size happens on show. Board_A's sheets make it 3 times longer.
5. **Every warm tab switch: 65 to 87 ms, and Schematic/3D targets flash one blank frame** (switch; 6 of 14 per run; budget 50 ms, 0 blank).
   Board never flashes. The pane shows one picture of plain background between the old editor and the new one: the new frame is mapped before
   its canvas has repainted. Cause: client/native_child placement (map the new frame and unmap the old in one step only after the new one has
   painted, or keep the old one up until then) with the fork's Expose repaint of the SCH and 3D canvases.
6. **Reopen (View then Edit, KiCad warm): 100 to 123 ms, one blank frame every time** (open; all 12; budget 300 ms, 0 blank). The time is
   within budget; the flash is the same mechanism as 5.
7. **Cross-probe from Backplane: 280 to 405 ms to KiCad's selection on screen; the RPC answers after 545 to 627 ms** (xprobe; budget 100).
   The answer comes about 250 ms after the pixels changed, so the hub waits after KiCad has acted (a fixed delay or a poll before replying), and
   KiCad's select + zoom itself takes about 300 ms. Cause: hub (`editor.kicad.select`) and the fork's select/zoom.
8. **Routing hitches: 5 to 9 frames over 50 ms in 1.5 s, p99 89 to 212 ms; dragging a footprint 2 frames over 50 ms on Board_B** (edit; budget no
   frame > 50). Cause: the fork (the interactive router and the move tool), worse on Board_A.
9. **Cold Edit: 2.8 to 3.2 s** (open; budget 2.5 s). Cause: KiCad start and board load (fork) after the hub's spawn.
10. **Pan during agent commits: one frame over 50 ms on Board_A** (coedit; budget 0). Pan alone and on Board_B: none. Cause: the fork repainting
    after an API commit on a large board.

Within budget: pan and zoom (p50 16.7 ms, the display's rate; p99 17 to 22), agent commit to repaint (19 to 46 ms), Ctrl+S (36 to 57 ms written,
55 to 192 clean), Comment to Backplane (45 to 52 ms to the thread).

## The routing floorplanner (bp.13 test build d5eaa3ae44, 2026-11-12/13)

`KEMBED_ONLY_PLAN=1 KEMBED_RUNTIMES=bp13 REAL_HARDWARE=1 test/kicad_embed/real_use_all.sh`: for a runtime whose `BACKPLANE_COMMIT` has the
fork's `scripts/backplane-plan-demo.py` (read from the fork's git at that commit), each board is copied, stripped of copper and given the
demo plan, and the `plan` journey runs: Alt+P as the person presses it (a menu that opens instead is recorded), the plan view toggled 10
times, the plan layer by its mini panel (right of the canvas), a corridor vertex and a plane vertex dragged round for 5 s each, W / Shift+W /
A / R on the selected corridor, and an agent's ProposePlan (merge) to the overlay on screen. Board millimetres reach the screen by a
two-point calibration (two C/R parts selected over the API, found by the canvas pixels they change); every edit is checked by GetPlan
before and after, so a drag that missed its handle is reported, not timed as one.

| step | collar_main | hubble | budget |
|---|---|---|---|
| Alt+P | opens KiCad's Place menu (mnemonic) | same | plan view |
| plan view toggle x10 | not measured: Alt+P is the menu, and RunAction(pcbnew.Plan.togglePlanView) answers nothing | same | 100 |
| plan layer by its mini panel | 58-98 ms, 0 blank; In1.Cu/In2.Cu become active | the click leaves B.Cu active | 100 |
| corridor vertex drag 5 s (moved: yes) | p50 16.5, p95 33.7, p99 38.2, max 153; 2 > 50 ms | missed (calibration) | p99 16, 0 > 50 |
| plane vertex drag 5 s (moved: yes) | p50 16.2, p95 33.1, p99 37.1, max 103; 1 > 50 ms | missed | p99 16, 0 > 50 |
| W / Shift+W / A / R on the selected corridor | no change in the plan (width 1.05, proposed, before and after) | - | changes |
| ProposePlan call / to overlay on screen | 16-56 ms / 14-43 ms (runs 4-6); refused after the person edited the corridor (run 7) | 28-90 / 19-75 ms | 100 |
| KiCad RSS editors up / peak | 3.9 / 4.1 GB | 3.9 / 4.1 GB | (bp.13 lazy libraries: ~1.7 GB expected) |

Also on bp.13: "File Open Warning" ("Project ... is already open by 'h' at 'desktop'") on Edit in 2 of 5 Board_A runs and 1 Board_B run (KiCad
waits on it; the hub reports "waiting on dialog: File Open Warning").

## bp.13 batch 3 (c53b5e0800, builds/10.99.0-bp.13-c53b5e0800), client/hub 1862e060d pinned, 2026-11-13

`KEMBED_RUNTIMES=bp13 REAL_HARDWARE=1 test/kicad_embed/real_use_all.sh` in an 8 GB scope; both boards, every journey, plan copies.
No strict miss. A run on the 03:3x client builds (f8f74b981, b64ecc48f) is void: their X-wake thread spun the client's main thread
(fixed by 82c67d16a), so no tab, thread or reopen click took effect (bp.12 the same).

| measure | Board_B | Board_A | budget |
|---|---|---|---|
| reopen (warm) | 85 / 19 / 29 ms, 0 blank | 89 / 23 / 30 ms, 0 blank | 300 |
| later tab switch | 12-57 ms, 0 blank | 15-54 ms, 0 blank | 50 |
| first 3D | 1235 ms, 1 blank | 15 ms (prewarmed) | 50 |
| thread back (sidebar) | 60-72 ms | 64-74 ms | 50 |
| pan / zoom 10 s p99 | 19.5 / 18.1 | 14.6 / 17.9 | 25 |
| comment window / posted | 9 / 55 ms | 10 / 61 ms | 100 / 300 |
| in-editor DRC / ERC (RunChecks) | 132 / 47 ms | 491 / 122 ms | 30 s |
| pan during in-editor DRC | p50 33, 64 frames > 50 ms | p50 49, 55 > 50 ms | 0 |
| host markers set -> on screen | 22 ms | 22 ms | 100 |
| Ctrl+E -> footprint editor | (click missed U1) | 760 ms, floating first | 1000 |
| GerbView shown -> hidden again | after 118 ms | after 117 ms | stays |
| plan: Ctrl+Shift+R, no canvas click | nothing | nothing | toggles |
| plan: key after a click x10 / toolbar x10 | 10/10, 15-38 ms / 10/10, 86-130 ms | 10/10, 27-38 ms / 10/10, 80-153 ms | 100 |
| plan vertex drag p99 | 37 / 35 ms, 1-2 > 50 | (missed the handle) | 16.7 |
| KiCad RSS, editors up | 4.17 GB | 4.23 GB | ~1.7 |

### Rerun on main's client (bd6c80dfa: 82c67d16a, 406d6b594 in; e3883aadc and the focus fix not yet), 2026-11-13 07:2x

Same runtime (c53b5e0800), both boards, every journey, 10 GB scope; xprobe timed from the request (lane D's sent_at), GerbView shown
through the hub. Board_A's run overlapped about ten other lanes' builds: its pan (p99 1173 ms) and cross-probe (1.8 s) are that load,
not a regression (Board_B and the earlier Board_A run: 19 ms / 78 ms).

| measure | Board_B | Board_A | budget |
|---|---|---|---|
| first Edit cold (painted / pixels) | 141 ms / 142 ms, 1 blank | 64 ms / 126 ms, 1 blank | 2500 / 0 blank |
| reopen (warm) | 95 / 21 / 18 ms, 0 blank | 144 / 21 / 33 ms, 0 blank | 300 |
| first Schematic / first 3D | 1052 ms / 1240 ms, 1 blank | 109 ms / 1180 ms | first-time, non-strict |
| later tab switch | 21-27 ms, 0 blank | 16-43 ms, 0 blank | 50 |
| thread back: palette / sidebar | 30 / 69-77 ms | 30 / 83-90 ms | 50 |
| cross-probe: hub rpc / to pixels | 37 / 78 ms | (load) | 100 |
| Ctrl+K / Ctrl+; after the first click | 9 / 9 ms | 47 / 26 ms | 100 |
| comment window / posted | 19 / 54 ms | 25 / 35 ms | 100 / 300 |
| Ctrl+E -> footprint editor (in the pane) | 910 ms | 947 ms | 1000 |
| GerbView through the hub: shown, stays | 1383 ms, stays | 1657 ms, stays | stays |
| in-editor DRC / ERC | 222 / 37 ms | 635 / 136 ms | 30 s |
| pan during in-editor DRC | 64 frames > 50 ms | 54 frames > 50 ms | 0 |
| host markers on screen | 20 ms | 27 ms | 100 |
| plan view by View menu | 78-87 ms | 89-91 ms | 100 |
| plan view by toolbar / key after a canvas click | 93 / 148 ms (first) | 167 / 36 ms (first) | 100 |
| plan view key straight after Edit | nothing | nothing | toggles |
| KiCad RSS, editors up | 4.75 GB | 4.37 GB | ~1.7 |

#### Misses, ranked (what a person sees, owner, repro)

1. **A KiCad hotkey right after Edit does nothing** (Ctrl+Shift+R, E, Ctrl+F...): X keeps the keyboard on Backplane's window,
   KiCad's frame is not focused, after Edit, after Full size and after the Board tab alike; one click on the canvas and it works.
   Owner: client, lane B (fixed in climb-b, not yet landed). Repro: open a board, Edit, press Ctrl+Shift+R. (Lane J's e2e passed
   only because its stand-in host sends ShowFrame{focus:true}.)
2. **KiCad uses 3.9-4.7 GB**, one process (the embedded GUI): 3.65 GB anonymous at the first sample after Edit, before any other
   editor; schematic, footprint and symbol editors, GerbView and 3D add 0.8 GB together. Owner: fork (library caches on open; the
   lazy loading is not in this build). Repro: the memory journey (KEMBED_JOURNEYS=memory).
3. **Panning stutters while DRC runs in the editor** (54-64 frames over 50 ms in 6 s, p50 33-48 ms). Owner: fork (RunChecks on
   the UI thread). Repro: RunChecks FK_PCB, pan meanwhile.
4. **W / Shift+W / A / R on a selected corridor change nothing** (GetPlan before and after). Owner: fork (floorplanner).
   Repro: plan view, click a corridor, W.
5. **GerbView shown freezes KiCad ~4.7 s** (one UI loop: 1,452 toolbar size events, BACKPLANE_KICAD_FRAMETRACE). Owner: fork.
   Shown through the hub it now stays on screen; shown by OpenGerbers alone the client unmaps it (the hub does not know it).
6. **The schematic editor answers no RunAction**: every eeschema.* action (Inspect > ERC included) does nothing over the API, from
   this drive or an agent's kicad_ipc; erc_gui_dialog_open -1 on every bp.13 run. Owner: fork (fix a376ea22f0, after batch 4).
   Parameterised actions over RunAction (showFootprintEditor, show3DViewer) raise the wrong editor until 4cae1323f9.
7. **Plan vertex drags drop about one frame in twenty** (p99 35-37 ms, 1-2 > 50 ms in 5 s); on Board_A the layer panels leave B.Cu
   active so the corridor is not editable there. Owner: fork. Repro: the plan journey on the plan copies.
8. **First Schematic on Board_B 1.05 s, first 3D 1.2 s (1 blank frame on Board_B)**: the first open of an editor not prewarmed.
   Owner: hub prewarm (lane B). It matters: it is the one blank frame and the one second-long wait a person still meets, once per
   session.
9. **Ctrl+E shows the footprint editor in 0.9 s**; with lane B's frame plumbing (e3883aadc) it no longer floats first.
   Owner: lane B (landed after this run's client).
10. **Thread back from the sidebar 69-90 ms** (budget 50; the palette's 30 ms): a step a person barely feels. Owner: client, lane B.
    Low.

Harness, not KiCad: the review-marker click lands on KiCad's own DRC arrow beside the ring (Board_A: an event without the host
marker; Board_B: none); the side-panel journey did not reach Full size in this run (fixed after it).

## bp.13 batch 4 (85dde9ab8d, builds/10.99.0-bp.13-85dde9ab8d), client a8bbdc74e (94b65170f, b8acf3295 in), 2026-11-13 08:0x

Both boards, every journey, plan copies, 10 GB scope. One strict miss (Board_A `switch_shows_the_asked_frame`). Board_A's main run again
overlapped other lanes' builds (pan p99 1269 ms, cross-probe 1.6 s: load; Board_B 19 ms / 69 ms). Against batch 3 (realuse-b3m):

| measure | Board_B b3 -> b4 | Board_A b3 -> b4 | budget |
|---|---|---|---|
| KiCad keyboard after Edit / Full size (no canvas click) | no -> **yes** | no -> **yes** | yes |
| Ctrl+Shift+R straight after Edit (plan copy) | nothing -> **toggles** | nothing -> nothing | toggles |
| Ctrl+K / Ctrl+; after the first click | 9 / 9 -> 34 / 55 ms | 47 / 26 -> 21 / 33 ms | 100 |
| ';' on the canvas -> comment window | - -> 32 ms | - -> 36 ms | 100 |
| Ctrl+K / Ctrl+; with a KiCad menu open | - -> 0.4 / 17 ms | - -> 29 / 28 ms | 100 |
| Ctrl+E -> footprint editor | 910 -> 566 ms, in the pane | 947 -> 681 ms, **floats first** | 1000, in the pane |
| GerbView through the hub | 1383 -> 1246 ms, stays | 1657 -> 1561 ms, stays | stays |
| kicad-cli DRC | 1714 -> **409 ms** | 2162 -> **919 ms** | - |
| in-editor DRC (RunChecks) / ERC | 222 / 37 -> 135 / 39 ms | 635 / 136 -> 353 / 117 ms | 30 s |
| pan during in-editor DRC: frames > 50 ms | 64 -> 38 | 54 -> 57 | 0 |
| DRC dialog run (busy) | - -> 958 ms | - -> 4914 ms | - |
| plan corridor on another layer: click, then W | (calibration failed) | B.Cu stays active, nothing | changes |
| Full size (side panels) | - -> 199 ms, 0 blank | - -> 71 ms, 0 blank | - |
| first 3D | 1240 -> 1220 ms, 1 blank | 1180 -> 1177 ms, 1 blank | first-time |
| thread back from the sidebar | 69-77 -> 154 ms | 83-90 -> 151 ms | 50 |
| KiCad RSS, editors up | 4.75 -> 4.79 GB | 4.37 -> 5.54 GB | ~1.7 |
| client RSS peak (lane C's guard) | - | 732 MB | 2 GB |

Misses, ranked:
1. **Board_A: a tab switch back to the board can leave the pane with no KiCad frame** (strict `switch_shows_the_asked_frame`: after the
   management panel, the schematic and the comment journeys, "asked for PCB, the pane shows no KiCad frame 4.2-4.5 s after the press").
   Owner: client, lane B. Repro: Board_A, Edit, Schematic tab, Board tab (or open and shut a management panel).
2. **Board_A: KiCad holds 5.5 GB** (4.4 GB in batch 3). Owner: fork.
3. **Plan: a click on a corridor of another layer does not select it on Board_A** (batch 4's other-layer hit test): the layer stays
   B.Cu, the drag misses, W / Shift+W / A / R change nothing. Owner: fork. Repro: Board_A plan copy, plan view, click c-1 (In1.Cu).
   Board_B: the harness's calibration failed this run, so not measured.
4. **Board_A: Ctrl+E's footprint editor still floats 0.5 s outside the pane** (Board_B: in the pane). Owner: lane B / fork.
5. **Board_A: Ctrl+Shift+R straight after Edit still does nothing on the plan copy**, though KiCad's frame has the keyboard after Edit
   in the main run (Board_B: works). Owner: lane B to look (the plan copy's run also showed a KiCad window before Edit).
6. **Panning during in-editor DRC still stutters** (38-57 frames > 50 ms); the DRC itself is 1.7-4x faster. Owner: fork.
7. **Thread back from the sidebar 151-154 ms** (was 69-90). Owner: lane B. Low, but it doubled.
8. **ERC from the API does nothing** (schematic editor has no RunAction): until a376ea22f0. Owner: fork.

Not measured (harness): ';' in the search box and the properties panel (the search box was not clicked into; the panel was looked for
on the wrong side); the review-marker click.

## Edit keys in the embedded editor (test/kicad_embed/embed_edit_keys_e2e.sh)

One definition for Linux, macOS and Windows: `test/kicad_embed/lib/edit_keys_table.json` (row ids, keys per platform, what counts as
works / nothing / wrong). Real OS key events with the keyboard in the embedded PCB, then schematic, canvas; judged from KiCad's own edit
events (ET_DOCUMENT_EDITED created/deleted), its selection, windows and the files, never pixels. Rows that exercise checks between keys explicitly
request each check and wait for its result. The keys, as stock KiCad binds them:

| | Linux, Windows | macOS |
|---|---|---|
| Undo | Ctrl+Z | Cmd+Z |
| Redo | Ctrl+Y | Cmd+Shift+Z |
| Select all, copy, cut, paste | Ctrl+A, Ctrl+C, Ctrl+X, Ctrl+V | Cmd+A, Cmd+C, Cmd+X, Cmd+V |
| Delete | Delete, BackSpace | fn+Delete, ⌫ |
| Save, find | Ctrl+S, Ctrl+F | Cmd+S, Cmd+F |

Ctrl+Shift+Z is not redo on Linux and Windows (in the PCB editor it is Draw Filled Zones): its row (`redo_shift_z`) is informational there
(what the chord did is recorded, never a failure) and gating as redo on macOS only. No extra binding is added (the lead, Nov 17).
Gating rows also include redo after the check, 10 cycles keys only, with and without the keyboard's trip to Backplane's chat
(`redo_after_check`, `redo_after_backplane`: bp.13 and bp.13.1 7038d2231b lost undo and redo once a check ended, until a click; fixed in
bp.13.1 e7f1bdb7a3), select all and copy on a fresh editor with no click, and typing in the Properties panel across a check.

## Undo/redo on bp.13 batch 5 (2026-11-13): what failed and why

Board_B, GPU display, batch 5 `332ac3bb99` (canvas-click focus). The undo journey first reported Ctrl+Y not redoing, then redoing one run
in two. Two causes, neither in KiCad's undo:
1. **The harness clicked outside the canvas.** The focus click was `PANE.y + PANE.h - 60` (y 932), on the message panel below the schematic
   canvas (which ends near y 785 when that panel shows), so 332ac3bb99's canvas branch never ran. Now an explicit point, checked on a
   screenshot (`KEMBED_UNDO_POINT`, f4424c080). First reading corrected: X11 cannot measure the canvas (GTK3 draws it inside the frame's
   one X window), so the check is on pixels.
2. **The hub moved the pane to the board just before Ctrl+Y.** The runs had pinned the client (46cd43ec0) but not the hub: the runner took
   the worktree's own hub, an older 015eb3206. That hub ran an automatic DRC in KiCad right after the schematic edit; DRC's schematic
   parity `Raise()`s the hidden board (`PCB_EDIT_FRAME::FetchNetlistFromSchematic`), which the embedded KiCad turns into
   `ET_SHOW_REQUESTED FK_PCB` with no actor, and the hub followed it as the person's switch: the pane went to the board (in
   realuse-tab-oldhub2 102 ms before Ctrl+Y) and the key with it. KiCad itself did not show the board, hide the schematic or take focus
   (first reading corrected): that was the hub's ShowFrame after following the request. When the DRC came after Ctrl+Y, redo passed and the
   pane still flipped afterwards. Fixes: the runner refuses a pinned client without a pinned hub and logs both (a1bdbbbc9); the hub does not
   follow a show request with no actor while its own check or pre-warm drives KiCad (0decc2de6; d4727ae95 had done it only for runtimes
   without actors); the fork drops the Raise when embedded (bp.13 batch 6, 532da6fbf3). The idle step above is the regression test.
How it was found: client and hub builds logging every pane tab change with its cause and every KiCad event (diagnostic only, not landed);
with them, 9 of 9 redo passes on the 46cd43ec0 and main hubs (no check reached KiCad in those runs) and the switch caught on 015eb3206.

## bp.13 batch 9 (6a227fdd28) against batch 8 (0050212e2b), 2026-11-16

Both runtimes in one sitting, the same client and hub (6cbac57ea, lane B's strip fix: no run went to Full screen), GPU display, both
boards, every journey, then the plan copies (found through `SOURCE_COMMIT` since 5161a5247: release CI runtimes have no `BACKPLANE_COMMIT`,
and the plan copies had been skipped without a word). One run per runtime and board: a difference under ~30 % is noise. Budget misses
56 -> 54 (strict 2 -> 2, both `switch_shows_the_asked_frame`).

| measure (Board_A / Board_B) | batch 8 | batch 9 | budget |
|---|---|---|---|
| reopen, first | 13.7 / 26.1 ms | 8.2 / 18.7 ms | 300 |
| pan 10 s p99 / zoom 10 s p99 | 19.7 / 19.6; 21.2 / 18.4 | 19.9 / 19.8; 18.8 / 18.7 | 25 |
| schematic pan 6 s: max, p50 | 1468, 99 / 1268, 68 ms | 1467, 99 / 1267, 67 ms | 50 |
| pan during in-editor DRC: max, frames > 50 ms | 108, 59 / 68, 42 | 108, 59 / 67, 36 | 50, 0 |
| in-editor DRC / ERC tab | 14 / 71; - / 33 ms | 175 / 127; - / 127 ms | - |
| kicad-cli DRC / ERC | 903 / 2303; 767 / 2180 ms | 891 / 2302; 537 / 1608 ms | - |
| Ctrl+E footprint editor (Board_B) | 1467 ms | 742 ms | 1000 |
| Plot dialog open | 322 / 540 ms | 306 / 316 ms | 300 |
| management panel open (Board_B, 5 panels) | 106-207 ms | 101-114 ms | 100 |
| thread back from the sidebar | 84-90 / 89-92 ms | 104-106 / 64-96 ms | 50 |
| cross-probe C32 (Board_A) | 1385 ms | 1195 ms | 100 |
| first 3D | 1096 / 1257 ms | 1157 / 1226 ms | first-time |
| KiCad RSS peak | 5.15 / 4.45 GB | 5.33 / 4.56 GB | - |
| plan: approve (Board_B), layer to plane (Board_B) | 937, 923 ms | 831, 1159 ms | 300 |

Undo/redo on batch 9 (undo journey alone, Board_B, 5 runs, idle step): 5/5, a DRC ran in KiCad each time, 0 show requests to ignore,
0 unrequested tab changes. In the matrix the undo journey did not run (the ERC dialog below covered its click point).

Misses, ranked:
1. **KiCad's ERC dialog stays up** (one item, lane B on it): the tools journey closes it with Escape, the editors journey brings it back
   and Escape no longer closes it. Behind it: `switch_shows_the_asked_frame` (sch_back_board, comment_board), `dialogs`, the comment
   window not opening twice (comment_window1/2) and the matrix's undo journey. Both batches, both boards, main's client too.
2. **Board_A: the editor is lost after the edit journey** (both batches; Board_B not): the strip's tabs and Edit are no longer drawn, Delete
   and Ctrl+Z change nothing, the Board tab shows no KiCad frame (mgmt_board), and the editor is reopened after the panels
   (lost_after_mgmt). Owner: lane B (client).
3. **The schematic pans at ~10 frames a second** (p50 67-99 ms, a 1.3-1.5 s stall), unchanged on both batches. Owner: fork.
4. **Panning during an in-editor DRC stutters** (36-59 frames > 50 ms), unchanged: the fork's known parity-fetch silence. Owner: fork.
5. **Plan editing applies nothing** on either board or batch: corridor click, vertex drags, widen/narrow and approve/reject all ok 0;
   the harness calibrates only in plan view. Owner: lane A to rule out the harness first, then the fork. Since found: the harness (plan view read
   from pixels: it was in board view with the plan overlay, where no mini panels are drawn; a calibration off the corridor); see above.
6. **In-editor DRC/ERC tab 127-175 ms on batch 9** (14-71 on batch 8). One run: to confirm before it goes to the fork.
7. **Management panels 100-145 ms and thread back from the sidebar ~100 ms** (budgets 100 and 50). Owner: lane B.
8. **Board_A cross-probe of C32 1.2 s, Board_A drag 348 ms frame, KiCad RSS 5.3 GB.** Owner: fork.
9. **Reserved keys after Escape** (ok 0, both) and **Board_A's marker click** (ok 0). Owner: lane B.

Better on batch 9: Board_B's kicad-cli DRC/ERC 30 % faster (parity loads like the editor), Ctrl+E's footprint editor 1467 -> 742 ms,
the Plot dialog 540 -> 316 ms, reopen 25-40 % faster.

## bp.13 batch 11 (59c2846b2b, the release candidate) against batch 10 (f1eb188413), 2026-11-16

**Nothing here should hold bp.13 on Linux.** Every strict miss of the run was the harness's (below), batch 10 has the same ones, and
no journey found a KiCad defect new in batch 11.

Both runtimes by their builds/ path in one sitting, client and hub main 0d242bed8 (copied, links resolved), GPU display, i3, both
boards, every journey and the plan copies; one run per runtime and board, so a difference under ~30 % is noise. Budget misses 54 -> 49
(strict 6 -> 6, all six `reopen0-2`: the harness, below).

| measure (Board_A / Board_B) | batch 10 | batch 11 | budget |
|---|---|---|---|
| reopen View -> Edit (rerun from the press) | - | Board_B 18-30 ms | 300 |
| cold Edit, first pixels | 210 / 117 ms | 209 / 126 ms | - |
| tab switch Board <-> Schematic | 25-35 / 28-34 ms | 19-21 / 22-32 ms | 50 |
| first 3D | 1165 / 1388 ms | 1315 / 1165 ms | first-time |
| thread back from the sidebar (from the release) | 46 / 38 ms | 20 / 21 ms | 50 |
| pan 10 s / zoom 10 s, max frame | 21, 23 / 20, 24 ms | 23, 25 / 21, 20 ms | 25 |
| pan during in-editor DRC, max frame | 132 / 68 ms | **245** / 67 ms | 50 |
| route a track, max frame | 232 / 92 ms | **338** / 93 ms | 50 |
| schematic pan 6 s, max frame | 36 / 33 ms | 33 / 23 ms | 50 |
| schematic move symbol / wire, max frame | 231, 317 / 40, 142 ms | 234, 300 / 45, 137 ms | 50 |
| cross-probe C32 (Board_A) / C5 (Board_B) | 1638 / 93 ms | 1816 / 53 ms | 100 |
| in-editor DRC / ERC | 447, 187 / 192, 42 ms | 600, 162 / 178, 38 ms | - |
| kicad-cli DRC / ERC | 904, 2516 / 572, 1927 ms | 945, 2840 / 573, 2024 ms | - |
| Ctrl+E footprint editor | 773 / 708 ms | 796 / 767 ms | 1000 |
| back to the board from the footprint editor | 207 / 204 ms | 23 / 24 ms | - |
| BOM panel open / close | 54, 427 / 56, 66 ms | 58, **711** / 63, 57 ms | 100 |
| project page open | 19 / 17 ms | 20 / 16 ms | 60 |
| KiCad RSS peak | 5.14 / 4.48 GB | 5.57 / 4.60 GB | - |
| tab switches show the asked frame | ok / ok | ok / ok | strict |
| KiCad dialogs left up (the ERC dialog) | 1 / 1 | **0 / 0** | 0 |
| plan journey (corridor click, W/A/R, drags) | partly | Board_B all; Board_A click/W/A/R, drags missed (harness) | - |

Undo/redo on batch 11 in the matrix: Board_A 2.2uF -> BP-REDO -> Ctrl+Z 2.2uF -> Ctrl+Y BP-REDO -> BP-AGAIN. Board_B's did not run: its
fixed click point (1126,700) was on a symbol in the view the earlier journeys left (the harness, below).

Under mutter: no results. real_use's driver reads the root picture (XGetImage) for its frame times and pixel checks, which mutter's
rootless Xwayland refuses (BadMatch), and the driver exits at the first one; only start-up ran. real_use is i3-only until its grab and
sampler read windows instead of the root (lane B's wm_ctl.py screenshot does that for single pictures).

Misses, ranked:
1. **Harness: reopen0-2 read no change** (the six strict misses, batches 10 and 11 alike). The viewer's Edit/View button acts on
   mouse-down (screens/viewer.rs), and since 55bdbb302 real_use measured it from the release, after the switch was drawn. Fixed: measured
   from the press, reopen 18-30 ms on Board_B batch 11.
2. **Harness: real_use does not run under mutter** (above). Owner: lane A.
3. **Board_A: pan during an in-editor DRC 245 ms max frame (132 on batch 10), routing 338 ms (232), BOM panel close 711 ms (427).** One
   run each: to repeat before they go anywhere; none is a correctness miss. Owner: lane A to repeat, then fork / lane B.
4. **Harness: the plan journey's board-to-screen calibration flips between two answers** (Board_A batch 11: 130 px off, so its vertex
   drags missed while the corridor click, W, Shift+W, A and R applied). Owner: lane A.
5. **Harness: Board_B's undo click point is fixed**; in the full list it lands on a symbol. Owner: lane A (find an empty canvas spot as the
   plan journey finds the band).
6. Known, on the fork's after-release list: schematic wire drawing and symbol moves (Board_A 230-320 ms frames), Board_A cross-probe C32
   1.6-1.8 s, Board_A KiCad RSS 5.1-5.6 GB.

Better on batch 11: the ERC dialog no longer comes back (0 dialogs on both boards), plan view answers the API (no AS_BUSY; GetPlan's
in_plan_view), back to the board from the footprint editor 205 -> 23 ms, Board_B's Plot dialog 320 -> 218 ms.
