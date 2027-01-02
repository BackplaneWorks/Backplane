# KiCad review on iOS

## Audit of the starting point

The baseline is main at `290c63ba4c`. The native phone uses the hub's data/1 socket. The browser client in `web/src/viewers` uses the same viewer calls. The desktop has both a plotted view and a local KiCad editor.

| Workflow | Desktop and browser | iOS before this change | iOS review workflow |
| --- | --- | --- | --- |
| Projects and sheets | Desktop board selection, sheet hierarchy, sheet links and cross-probes. Browser board and sheet controls. | Board, file and sheet pickers, split panes, history and Gerbers. The data socket filtered out sheet notifications. The client also discarded sheet boxes and references. | Tap a sheet symbol or pick a row. The inspector offers another sheet for a missing reference when the hub knows it. |
| Navigation and rendering | GPUI plot and solid renderers, docked panes, linked selection. Browser canvas and 3D views. | Native Metal, cached chunks, progressive model parts, pose cache, pan, pinch, orbit, double tap, face presets and STEP viewer. Thread menu opened a new viewer. | Thread shortcut retains board, sheet, tab and pending sketches while the conversation is mounted. Fit and rotation use the current canvas size. |
| Inspection | GPUI and browser query held pieces with info and probe. | A tap lit one piece. The card could run under the management strip. All, Dim, Only and individual layer toggles already existed. | Search the exact reference or net. Tap a reference, net or connected group in the inspector to light the matching visible geometry. Select Board or Schematic to carry the probe across. |
| Review | GPUI supports KiCad selection comments, review threads and markup. Browser offers comments and plotted markup. | The review page added and resolved comments. The canvas had unused pin hooks. | Hold to anchor a comment, tap a pin to reply or resolve. The bubble button anchors at the viewport centre. The mode buttons choose what a finger does (below). Review comments stay in the review log. Sending a sketch posts a message to the agent. |
| BOM and checks | Desktop includes sourcing, lifecycle, fabrication and editor focus. Browser management uses hub panels. | Search, stock, edit and undo, grouped checks and agent fixes. Long fields shared a single line. Focus called the desktop. | The phone uses the available panel height. Tap a line to see the footprint and jump by reference. The warning filter shows low or insufficient stock. Findings use the hub's anchors for local focus. |
| Fabrication and ordering | Desktop fabrication profiles, preview, quotes, approval and order status. | Gerber preview and the thread's Buy it and Order card already handle status, re-quote, cancel, total, lead time and checkout. | Board exposes Gerbers when available. Return to the thread for the existing order flow. No order action is implicit in review. |

## Wire contracts and limits

- `viewer.watch` owns the current plots. The hub forwards existing `sheets` notifications only to watches that opt in. Each new connection starts a fresh generation sequence. The phone checks the project root and top sheet before using the tree. The phone reads sheet rows, boxes and reference tables. Repeated sheet instances have separate picker entries but share the hub’s file-level plot and reference table. `viewer.info` and `viewer.probe` use chunk and piece indices from that watch. A replacement frame invalidates a probe in flight.
- `review.comment` takes a project-relative file and design mm. A reply is an add with a parent ID. `review.list` folds comments for one thread. Project-only viewers require a thread for review.
- `viewer.redline` takes the held plot key, viewport, visible layer masks, theme, marks and note. Freehand, arrow, numbered pin, box, keepout and, where the hub has `textMarks`, a text box are sent in design mm; an older hub gets a box with the words in the note. The hub renders the PNG and resolves intersections. Drag a diagonal for a rectangular keepout or trace its outline. Add labels to individual marks before sending.
- `kicad.checks.list` supplies full anchors on demand for a selected rule. A finding without a place, net or reference stays in the panel. The row menu offers Open in KiCad on the desktop and Fix with agent. The BOM opens a reference in the current design view.
- The native viewer does not embed the desktop editor. Board and schematic share inspection. Split and SolidCraft Web keep their own controls. A model and the Gerbers have no plot the hub could mark, so their marks go as a picture of the view with a `[markup: …]` block in an ordinary message.

## Modes and marks on a phone

The same on iOS, Android and the web viewers at phone width; the rules are pure functions with the same tests in each (`DesignMarks.swift`, `DesignMarks.kt`, `web/src/viewers/design-marks.ts`).

- **Move:** one finger moves a board or turns a model. **Select:** a tap picks, a drag boxes parts for the message (`viewer.box_select`, `viewer.mech_select`). **Text box, Box, Arrow:** the three marks with a button; Pen, Pin and Keepout stand behind More tools. The same button again goes back to Move.
- Two fingers pan and zoom in every mode, and take back a mark the first finger had begun.
- A tap places a mark as large as a thumb needs, a drag draws it. The mark in hand has handles and a small bar: edit the words, smaller and larger letters, delete. A tap beside it lets go and adds nothing. A whole drag, and all typing in one go, is one step of Undo.
- In the web viewer the Backplane-eCAD editor belongs to Select: its tools show there and leave the other modes the whole view. On a phone whose hub has no such library the page stays the plain viewer, with the same modes; Edit then says why it cannot.
- Marks are held in design mm. On a model each mark stands on the spot of the surface it was put on, and follows it as the model turns.
- On the iPhone Duo the modes, the page's actions, Send and the system's Back stand in the bar at the side; what does not fit goes to the system's own overflow menu. Back is the system's, because only that one never leaves the bar. On its side the Duo's bar is too short for the modes: they stand in a strip under the page, so the one that is on is always seen. Followed: [Designing for iPhone Duo](https://developer.apple.com/design/human-interface-guidelines/designing-for-iphone-duo), [Preparing your app](https://developer.apple.com/documentation/technologyoverviews/preparing-your-app-for-iphone-duo), [Adjusting bar behavior](https://developer.apple.com/documentation/technologyoverviews/adjusting-bar-behavior-on-iphone-duo).


## Regression checks

`JOURNEYS="viewer-marks duo-box" scripts/mobile/ios-duo-journey.sh phone wide` takes a mark through its whole life on a board, a schematic and a model; `web/test/phone-marks-e2e.mjs` does it in a browser.

Run `scripts/mobile/ios-unit-tests.sh` on the Mac. The `design-review` journey in `test/e2e/ios/run.sh` requires a disposable hub with stand-in agents, the KiCad complex hierarchy demo as the default board, a second board and a generated Gerber set. Set `HUB_VIEWER_THREAD` to the disposable thread. This test posts a real review and sends markup. Use a fresh thread for each run. Inspect the journey screenshots and verify the PNG and mm JSON in the test hub's KiCad comments directory. Never point this journey at a live user thread.
