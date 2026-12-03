# Right pane benchmark: ADEs and Backplane

Scorecard for the right pane (viewer rail, inspector, work surfaces) of agent development environments, and the
rubric every Backplane round is re-scored against. Scorer: `fable-right-crit`. Date: 2026-12-03.

## Evidence and its limits

- Backplane BEFORE is scored from the code on `origin/main` at `19f5ecb14` (`native/host/src/present/rail.rs`, `native/gpui/src/ui.rs`,
  `mobile/*/ViewerRail.*`) and the screenshots in `docs/right-pane/before/`.
- The other products are scored from public sources (linked below), not from hands-on sessions. Their scores carry
  about ±1 per dimension. They set the bar; they are not the thing being measured.
- Screenshots kept in the repository: `docs/right-pane/before/{gpui,web-full}`, `after-r2/gpui`, `after-r4`, `after-r5`. The
  round 1 and round 3 sets and the component-only `before/web` set were working evidence and were not kept.
- "Grok Bot" is read as xAI's Grok Build agent and its desktop GUIs. Grok Build itself is a terminal agent with no
  right pane of its own, so the GUI ports are what is rated.

## Rubric

Five dimensions, each 1 to 10, equal weight. The total is the mean. Each has anchors and checks that can be
counted on a screenshot, so two scorers reach the same number.

| # | Dimension | 1 | 5 | 10 |
|---|-----------|---|---|----|
| A | Context-awareness | Same list everywhere | Hides some entries, still shows dead ones | Every entry shown is usable now, in a hardware project, a code repo and a bot page alike; the first entry is the one that project most needs |
| B | Hierarchy, no bloat | Flat row of 10+ unlabelled or truncated tabs | Grouped, but with dimmed or duplicate entries | Icon and label on every entry, at most 8 entries, groups visible, one unmistakable active state, the rest reachable in one step |
| C | Switching and split | Mouse only, one surface at a time | Shortcuts for some, split through a menu | One key per surface, one gesture to open beside, drag resize, collapse and restore keep state, no layout jump |
| D | Live signal | No state shown outside the open surface | A badge on one surface | Changed files, failing checks, running terminal and loaded preview each show on their entry; nothing shown at zero |
| E | Cross-client coherence | Desktop only | Second client with a different model | Desktop, web and phones draw one list in one order with the same names, icons, badges and availability |

Counted checks used for scoring:

- **A1** dead entries (disabled or leading nowhere) on the rail, per context. Target 0.
- **A2** entries a context needs that are missing. Target 0.
- **B1** entries on the rail. Target at most 9 per context, in groups of at most 4, none scrolled at 720 px
  window height. (Amended after round 1 from 8: the person's scope names Board, Schematic, 3D and Mech as
  primary hardware surfaces; with Files, Diff, Review, Browser and Terminal that is 9, and a cap that hides one
  of them would trade a named surface for a number. Rare rows, Gerbers and Simulation, must not add to it.)
- **B2** labels truncated or wrapped, in en, es and ja. Target 0.
- **B4** on a 411 px phone, tab width at least 44 px and at most two bars of controls below the content. Yes or no.
- **B3** active entry distinguishable in a greyscale screenshot (not by hue alone). Yes or no.
- **C1** surfaces with a key. Target all.
- **C2** gestures to put a second surface beside the first. Target 1.
- **D1** of the four signals (diff count, check failures, terminal running, preview loaded), how many reach the
  rail. Target 4.
- **D2** badges drawn at zero or idle. Target 0.
- **E1** clients drawing the hub's list unchanged. Target all that exist.

A round reaches 9.5 only when no dimension is under 9 and every check above meets its target in light and dark.

## Scorecard

| Product | A Context | B Hierarchy | C Switch/split | D Live signal | E Cross-client | Mean |
|---------|-----------|-------------|----------------|---------------|----------------|------|
| Codex app | 7 | 8 | 7 | 7 | 6 | 7.0 |
| T3 Code | 6 | 8 | 7 | 6 | 6 | 6.6 |
| Cursor (agent window) | 6 | 7 | 8 | 7 | 5 | 6.6 |
| Devin | 7 | 7 | 5 | 7 | 7 | 6.6 |
| Zed | 5 | 8 | 9 | 6 | 2 | 6.0 |
| Windsurf | 5 | 6 | 6 | 5 | 3 | 5.0 |
| Grok Build GUIs | 5 | 6 | 5 | 4 | 3 | 4.6 |
| **Backplane BEFORE** | **4** | **6** | **8** | **2** | **7** | **5.4** |

### Why each scored as it did

- **Codex app.** A side panel built as a verification bench: files, review, terminal, browser and side chat, plus a
  task panel with the plan, sources and artefacts, and a pull-request pane with inline comments. Clear and small.
  Loses points because layouts are fixed (open requests for tiled and configurable layouts) and it knows only code.
- **T3 Code.** Surfaces are tabs added from a "+" menu: browser, terminal, files, diff, pull request, device, side
  chat. Nothing appears until asked for, so there is no bloat, and the panel becomes a sheet under 980 px. A
  terminal badge sits in the sidebar. Loses points because the panel starts empty in every project (no defaults by
  project kind), and a second thread cannot be shown beside the first.
- **Cursor.** Diff review, terminal and browser beside the agent, with strong keyboard control and change counts.
  Code only, and the phone and web agents are a different product from the desktop pane.
- **Devin.** Shell, browser, editor and planner tabs that follow the agent as it works, the same on web and phone.
  One surface at a time and little keyboard control.
- **Zed.** The best docks and keyboard handling here: any panel in any dock, splits in every direction. No
  awareness of project kind, and no web or phone client.
- **Windsurf.** A chat panel beside an editor; previews and terminals live in the editor, not in a pane of the
  agent's own. Little live state outside the chat.
- **Grok Build GUIs.** Community ports; the most complete one copies the Codex panel (files, review, terminal,
  side chat) and earlier grouped tabs by feature ad hoc. No shared model across clients.

## Backplane BEFORE, taken apart

What the rail is today: a 72 px column at the window's right edge, 48 px rows with an 18 px icon over a label, a
2 px accent bar on the active row, Terminal pinned at the foot. The hub builds the list (`viewer.rail`) and the
desktop and both phones draw it.

**A Context: 4.** The list is nearly the same everywhere.
- A code repo with no board, schematic or mechanical part still gets Board, Schematic, 3D and Mech, all
  dimmed, above Files, Diff, Review and Browser. Four of nine rows are dead (A1 = 4), and they hold the top of the
  rail, so the useful rows start half way down.
- A bot room or remote bot page dims every row except Terminal: eight dead rows.
- Only Gerbers and Simulation appear when they apply. That is the right rule, used for two rows of eleven.
- Nothing reorders by project kind: Board is first in a Rust repo.
- BOM and Checks sit inside Review, which the row's name and tooltip do not say.

**B Hierarchy: 6.** The form is good; the content is not.
- Icon and label on every row, groups separated by a gap, Terminal apart at the foot: all right.
- Up to eleven rows in a full hardware project (B1 = 11), which scrolls on a short window.
- Dimmed rows read as clutter and the reason is only in a tooltip.
- Split is no longer a rail row (the pane's layout control and V hold it), which is right, but nothing on the
  rail says a second surface can be opened beside the first.
- "Review" holds ERC, DRC and the design review; the word does not say checks.

**C Switching and split: 8.** The strongest part.
- Every surface has a bare key (B, S, 3, G, I, V, M, F, D, R, W, backtick), shown on held Ctrl.
- Shift-press adds a surface beside the current one; panes resize by drag; a press on the lit row shuts the pane;
  a press shows at once, before the hub answers.
- Loses points: Split needs both a board and a schematic, where shift-press already does more; the add-beside
  gesture is found only through a tooltip.

**D Live signal: 2.** A rail entry carries no count or state field. Changed files, failing ERC or DRC, a running
terminal and a loaded preview are all invisible until their page is opened (D1 = 0). The only state shown is the
`present` mark for a surface that is in the layout.

**E Cross-client: 7.** One hub list drawn by GPUI, iOS and Android is the right design and already exists. The
phones list Gerbers only when output exists while the desktop differs, and what the list lacks (badges, context),
every client lacks.

**Seen in the full-window shots** (`docs/right-pane/before/web-full/`, real hub, fixture project):
- `dark-1440-viewer-board.png`: the strip under the pane reads "Checks 12" and "Plan 1" while the rail's Review
  row, which opens the same pages, shows nothing. The count exists and the rail does not carry it.
- The same shot: rail labels are about 10 px in the dim colour on a dark ground. Inactive rows are hard to read
  at arm's length; only the active row has enough contrast.
- `light-411-viewer-board.png`: on a phone the rail is a strip of nine tabs, each about 41 px wide with 9 px
  labels, under a second tab strip (BOM, Checks, Lifecycle, Plan, Fab) and two toolbar rows. Four stacked bars
  of controls around one board, and tap targets under the 44 px minimum.
- BOM was listed above as missing from the rail. It is inside Review (tabs BOM, Checks, Comments, Release), so
  A2 for hardware is 0; the fault is that nothing on the Review row says so.

**Mean 5.4.** Below Codex and T3 Code on context, bloat and signal; ahead of both on keys, split and one model
across clients.

## What 9.5 needs

1. The hub emits only usable rows. Code repo: Files, Diff, Review, Browser, Terminal. Hardware: the design rows
   that exist, then the work rows. Bot page: the surfaces a bot has. Unavailable pages stay in the palette with
   their reason.
2. Each row may carry a badge: Diff a changed-file count, Review an error count (warnings in a quieter tone),
   Terminal and Browser a dot while running or loaded. Nothing at zero.
3. At most 8 rows in any context without scrolling; rarer design rows (Gerbers, Simulation) appear only when
   their output exists, as now.
4. Order follows the project: design rows first where a design exists, Files first elsewhere.
5. Badges, order and availability come from the hub, so GPUI, iOS and Android match without client logic.
6. The active row is told apart by more than hue, and no label truncates in en, es or ja.

## Rounds

| Round | A | B | C | D | E | Mean | Notes |
|-------|---|---|---|---|---|------|-------|
| BEFORE | 4 | 6 | 8 | 2 | 7 | 5.4 | `origin/main` at `19f5ecb14` |
| Round 1 | 8 | 7 | 8 | 7 | 7 | 7.4 | `right-rail-sota` merge of `0979604b7` + `99b46cf5c`; web evidence only |
| Round 2 | 9 | 9 | 9 | 8 | 8 | 8.6 | GPUI `5ef975e8c`, real hub, 19 full-window shots; web re-shoot pending |
| Round 3 | 9 | 9 | 9.5 | 9 | 9 | 9.1 | GPUI `e5fcea73b` + web/phones `fbad4f634`, real hub, GPUI and web full-window shots |
| Round 4 | 9.5 | 9.5 | 9.5 | 9 | 9 | 9.3 | main `c1bb6ff29` (PRs #1957, #1958, #1959) + GPUI follow-up; `after-r4/` shots |
| Round 5 | 9.5 | 9.5 | 9.5 | 9.5 | 9.5 | 9.5 | main `d1dd806fb` (PRs #1957 to #1971); `after-r5/` web room shots |

### Round 1 notes

Scored from `docs/right-pane/after-r1/` (web, real hub for `web-full/`, mocked model for `web/`). No GPUI AFTER
shot, no full-window code-repo or bot-room shot yet, so those parts are scored from code and tests and capped.

- **A 8.** Disabled rows are folded and Review folds without a design (A1 = 0 in the hub's tests). Capped because
  the bot-room fold is still done in the GPUI client and no real code-repo window was shot.
- **B 7.** B2 = 0 and B4's width passes. A full hardware project still shows 9 rows (B1 target 8; 11 with
  Gerbers and Simulation). The "12" pill is about 7 px text at 1x and overlaps the icon. The phone strip gives no
  sign that it scrolls: Diff ends clean at the Terminal divider with Review and Browser hidden behind it.
- **C 8.** Unchanged. Opening a surface beside another is still found only by tooltip.
- **D 7.** The Review count is real and matches the strip. Diff, Terminal and Browser badges were shown only on
  the mocked model. On the phone the signal got worse: the strip with "Checks 12" is collapsed and the Review
  tab that carries the badge is scrolled out of view, so a failing check is invisible on the board page.
- **E 7.** One contract and matching styles on web and GPUI. The phones' list carries only the Review badge, and
  bot rooms differ by client.

Needed for round 2:
1. Phone: a badge must never be off screen. Either scroll the badged tab into view on change, or draw a count on
   the strip's fading edge; and show the fade so the strip reads as scrollable.
2. Full-window AFTER shots from GPUI (hardware, code repo, bot room; dark and light), and web shots with a seeded
   diff, a running terminal and a loaded page, so all four signals are seen from a real hub.
3. All four badges in the phones' list; bot-room rows from the hub.
4. Never more than nine rows: Gerbers moves into the Board header and Simulation into the Schematic header,
   keys kept. (My first proposal, folding 3D into Board, was withdrawn: it hides a surface the person named.)
5. Pill text at least 9 px at 1x, clear of the icon.
6. Make add-beside visible: a small "+" on a rail row on hover, doing what shift-press does.

### Round 2 notes

Scored from `docs/right-pane/after-r2/gpui/` (GPUI, real hub, full window, dark and light). The web set was shot
once with two layout faults (Terminal unpinned, phone edge mark on desktop) and is being re-shot, so web and
phone evidence is not yet counted.

- **A 9.** Hardware shows 9 usable rows, a code repo shows Files, Diff, Browser and Terminal, nothing dimmed
  (A1 = 0, A2 = 0). The bot-room fold is hub-side now but proven by unit tests only; no window was shot.
- **B 9.** B1 = 9 in groups of 4, all visible at 720 px. Gerbers is a lit toggle in the Board header with the
  Board row lit; Simulation is a button in the Schematic header. The pill is legible but still small.
- **C 9.** A "+" appears on a hovered row and adds it beside the focused tile in one click. The target is about
  12 px and has no tooltip of its own.
- **D 8.** Diff "1" and Review "12" are real and match the page and the strip. Terminal and Browser dots have not
  been seen in a real window. Pressing Review while it shows "12" opens the BOM tab, not Checks: the press that
  follows the signal lands one click away from what was signalled.
- **E 8.** One contract, all four badges in the phones' list, same header controls by rule. No fixed web shot and
  no phone shot exists yet.

Needed for round 3:
1. A Review press while the row carries a check badge opens on Checks; with no badge it opens where it was left.
2. Web re-shoot with the layout fixes, including the 411 px strip with the off-screen badge mark, and a real
   run with a running terminal and a loaded page so all four signals are seen.
3. One bot-room window (GPUI or web) from a real hub.
4. Evidence from the phone apps: unit test output for both, and a simulator or emulator shot where one can run.
5. The "+" at 16 px or more with its own tooltip ("Add beside").

### Round 3 notes

Scored from `docs/right-pane/after-r2/gpui/` (with the `gpui-r3-*` bot-room shots) and
`docs/right-pane/after-r3/web-full/`. Tests reported green by their owners: hub 4866, GPUI 1252, web rail 9,
iOS rail 51, Android rail and i18n check.

- **A 9.** Hardware, code repo and bot room each show only usable rows, from the hub, in real windows. The bot
  room is left with a full-height 72 px column holding one Terminal button.
- **B 9.** Web and GPUI match: 9 rows, groups of 4, 10 px pill clear of the icon, nothing truncated in en, es,
  ja. On the phone the off-screen mark "12 ›" is drawn over the Diff tab, hiding its icon and reading as a
  count on Diff.
- **C 9.5.** Review opens on Checks while badged, else where it was left. The "+" is 18 px with its own tooltip.
- **D 9.** Review "12" and Diff "2" update with no reload on web and GPUI and equal the page's own numbers. The
  Terminal and Browser dots are unit-tested but have not been shown in a real window.
- **E 9.** One hub list, the same rows, badges and header controls on GPUI and web, phone apps' tests green. No
  phone app screenshot (no emulator on this host; iOS tests ran on the Mac).

Remaining for 9.5: the phone mark in a slot of its own, not over a tab; one real frame with the Terminal and
Browser dots; the bot-room rail collapsed to a corner button.

### Round 4 notes

Scored from `docs/right-pane/after-r4/` (GPUI and web, real hub).

- **A 9.5.** A bot room has no rail column; Terminal is a small button at the top right of the room's header and
  the composer is untouched. Tasks, Memory and Plane stay as the bot page's own tabs.
- **B 9.5.** The phone's off-screen mark "12 ›" has a slot of its own and covers nothing.
- **C 9.5.** Unchanged from round 3.
- **D 9.** Browser dot (page loaded) and Terminal dot (shell alive) are seen in one real frame beside Review
  "12". The Terminal dot appears only at the thread's next re-present, and its "command running" state has not
  been in a frame.
- **E 9.** Web's room page with the top-right Terminal has been shown only on a mock page. No phone app shot.

Remaining for 9.5: a hub info key for the terminal's state so its dot is live, with one frame of the running
state; a real-hub web shot of a room page.

### Round 5 notes

Scored from main at `d1dd806fb` and `docs/right-pane/after-r5/web-full/`.

- **D 9.5.** The hub says a terminal's state (`rail.term`: running, idle, gone) on every shell start, end and
  hang-up, and every client's Terminal dot is drawn from it at once. The running state is proven by a test that
  drives a real shell (`the_rail_hears_a_threads_terminals_start_and_end`), not by a window frame: the
  screenshot harness cannot start a chat terminal.
- **E 9.5.** A room's rail is one hub rule (`present::rail::room`) used for the desktop's page and for the list
  web and phones ask for: a plain room folds to Terminal, a swarm's room keeps its thread's rail. The web room
  page is shown from a real hub with Pause and Stop clear of the Terminal button and the composer untouched.
  Two faults were found and fixed on the way: web kept the previous thread's rows on a room page, and on both
  clients the Terminal button was painted over the room header's controls.

What the 9.5 does not cover, said plainly:
- No screenshot of the iOS or Android app. Their rail code is covered by unit tests (iOS 51 passed on the Mac,
  Android's rail test and catalogue check passed); no simulator or emulator was available on the build host.
- The other products' scores come from public sources, not hands-on use.
- Tasks, Memory and Plane remain tabs of a bot's own page, not rail entries. That was judged right (they are
  pages, not panes beside a thread) but it is a judgement the person may want to revisit.
- "Keep this room" beside Terminal on the desktop is covered by layout code, not by a frame.

## Sources

- T3 Code right panel surfaces: https://github.com/pingdotgg/t3code/issues/33551
- T3 Code terminal docking and narrow sheet: https://github.com/pingdotgg/t3code/pull/19868
- Codex app workspace (review pane, task sidebar, artefact viewer): https://codex.danielvaughan.com/2026/04/17/codex-app-workspace-pr-review-task-sidebar-artifact-viewer/
- Codex layout requests: https://github.com/openai/codex/issues/33301, https://github.com/openai/codex/issues/32444
- Grok Build GUI panel modelled on the Codex side panel: https://github.com/Colin4k1024/grok-build/issues/114
- Grok Build GUIs overview: https://enjoy.dev/blog/grok-build-gui/
