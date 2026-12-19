# KiCad review on iOS

## Audit of the starting point

The baseline is main at `290c63ba4c`. The native phone uses the hub's data/1 socket. The browser client in `web/src/viewers` uses the same viewer calls. The desktop has both a plotted view and a local KiCad editor.

| Workflow | Desktop and browser | iOS before this change | iOS review workflow |
| --- | --- | --- | --- |
| Projects and sheets | Desktop board selection, sheet hierarchy, sheet links and cross-probes. Browser board and sheet controls. | Board, file and sheet pickers, split panes, history and Gerbers. The data socket filtered out sheet notifications. The client also discarded sheet boxes and references. | Tap a sheet symbol or pick a row. The inspector offers another sheet for a missing reference when the hub knows it. |
| Navigation and rendering | GPUI plot and solid renderers, docked panes, linked selection. Browser canvas and 3D views. | Native Metal, cached chunks, progressive model parts, pose cache, pan, pinch, orbit, double tap, face presets and STEP viewer. Thread menu opened a new viewer. | Thread shortcut retains board, sheet, tab and pending sketches while the conversation is mounted. Fit and rotation use the current canvas size. |
| Inspection | GPUI and browser query held pieces with info and probe. | A tap lit one piece. The card could run under the management strip. All, Dim, Only and individual layer toggles already existed. | Search the exact reference or net. Tap a reference, net or connected group in the inspector to light the matching visible geometry. Select Board or Schematic to carry the probe across. |
| Review | GPUI supports KiCad selection comments, review threads and markup. Browser offers comments and plotted markup. | The review page added and resolved comments. The canvas had unused pin hooks. | Hold to anchor a comment, tap a pin to reply or resolve. The bubble button anchors at the viewport centre. The pencil starts markup. Review comments stay in the review log. Sending a sketch posts a message to the agent. |
| BOM and checks | Desktop includes sourcing, lifecycle, fabrication and editor focus. Browser management uses hub panels. | Search, stock, edit and undo, grouped checks and agent fixes. Long fields shared a single line. Focus called the desktop. | The phone uses the available panel height. Tap a line to see the footprint and jump by reference. The warning filter shows low or insufficient stock. Findings use the hub's anchors for local focus. |
| Fabrication and ordering | Desktop fabrication profiles, preview, quotes, approval and order status. | Gerber preview and the thread's Buy it and Order card already handle status, re-quote, cancel, total, lead time and checkout. | Board exposes Gerbers when available. Return to the thread for the existing order flow. No order action is implicit in review. |

## Wire contracts and limits

- `viewer.watch` owns the current plots. The hub forwards existing `sheets` notifications only to watches that opt in. Each new connection starts a fresh generation sequence. The phone checks the project root and top sheet before using the tree. The phone reads sheet rows, boxes and reference tables. Repeated sheet instances have separate picker entries but share the hub’s file-level plot and reference table. `viewer.info` and `viewer.probe` use chunk and piece indices from that watch. A replacement frame invalidates a probe in flight.
- `review.comment` takes a project-relative file and design mm. A reply is an add with a parent ID. `review.list` folds comments for one thread. Project-only viewers require a thread for review.
- `viewer.redline` takes the held plot key, viewport, visible layer masks, theme, marks and note. Freehand, arrow, numbered pin, box and keepout are sent in design mm. The hub renders the PNG and resolves intersections. Drag a diagonal for a rectangular keepout or trace its outline. Add labels to individual marks before sending. Zoom or pan before drawing. Use Undo to remove the last mark.
- `kicad.checks.list` supplies full anchors on demand for a selected rule. A finding without a place, net or reference stays in the panel. The row menu offers Open in KiCad on the desktop and Fix with agent. The BOM opens a reference in the current design view.
- The native viewer does not embed the desktop editor. Board and schematic share inspection. Split, 3D and STEP do not support sketching. No new RPC, event variant or dictionary entry is required.

## Regression checks

Run `scripts/mobile/ios-unit-tests.sh` on the Mac. The `design-review` journey in `test/e2e/ios/run.sh` requires a disposable hub with stand-in agents, the KiCad complex hierarchy demo as the default board, a second board and a generated Gerber set. Set `HUB_VIEWER_THREAD` to the disposable thread. This test posts a real review and sends markup. Use a fresh thread for each run. Inspect the journey screenshots and verify the PNG and mm JSON in the test hub's KiCad comments directory. Never point this journey at a live user thread.
