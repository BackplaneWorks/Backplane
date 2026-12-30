# Desktop navigation and viewer controls

## Move between places

In Settings, search for **Back and forward buttons** and choose **History**.
Search for **Zoom direction** to adjust the wheel and trackpad controls.
In a single viewer, Back retraces folders, previews and drawing pages in the
current thread. It can also close a subagent view. Forward reopens it.
Opening something new after Back starts a new path. Save text edits before
leaving the editor. Switching threads or hubs clears the viewer path so an
old file action cannot run in another project. A tiled layout keeps the
existing thread and project navigation.

## Take a file or link to another app

Drag a file from its Files row, the name in the preview toolbar, or a local
file link in a message. The destination app chooses which formats it accepts.
The source file stays in place. A remote checkout needs a download first.

On Linux X11, drag an HTTP or HTTPS link from a message into an application
that accepts a URI or plain text. Hold Shift to select message text instead.
Streamer mode disables exporting links directly from the timeline.

Right-click in a local preview to reveal the file in its folder or open it
with the default application. Copy Relative Path also works in remote
previews. The toolbar copy button flashes a check mark when used.

## Inspect an image or PDF in Files

| Gesture | Result |
| --- | --- |
| Turn the wheel over the drawing | Zoom around the pointer |
| Drag with the left or middle button | Pan a zoomed drawing |
| Alt and wheel | Pan vertically |
| Shift and wheel | Pan horizontally |
| Scroll with a pixel-scrolling trackpad | Pan |
| Pinch or Ctrl and scroll | Zoom |
| Double-click or choose Fit | Recenter and fit in the visible area |

Use the PDF page buttons to change pages while keeping manual zoom. If a
preview fails to load, use Retry on the failed preview.

## Choose what appears in Mech

The initial list favors top-level assemblies. Use **Show all models** or
search by name or path to reach other entries. The minus control hides a
model locally for this project. It leaves the CAD file and the assembly
unchanged. Use the plus control on the row in the full list to restore it.

The **+** in the header prepares a new project thread. Describe the existing
model to display, review the draft, and press Send. The request asks the
agent to show the model and update the project list without creating or
editing CAD. Sending is a separate step. An existing project draft must
be finished or cleared first.

For a shared list, keep the primary model in `mech` and name additional
catalog entries in `mechShow` in the project's `.backplane.json`. Merge
these fields with any other settings, using project-relative paths.

```json
{
  "mech": "mech/machine.sc",
  "mechShow": ["mech/head.sc", "mech/feeder.step"]
}
```

The plus and minus controls, and an agent's `mech_tab`, change one list the
hub keeps for the project (`.backplane/mech-tab.json`), over these defaults.
Every window and thread shows it. Hiding an entry is independent of deleting a
file or changing what an assembly contains.

## Set a question aside

Click **×** to collapse a pending question or settings proposal. **Show**
brings it back in the thread. This is a local view change. The agent may
still be waiting for an answer. To grant or refuse a permission, use the
explicit actions on the question.

## Appearance and board controls

In **Settings → General → Theme**, choose Night, Daylight or Warm for a
device palette. Dark and Light retain the original colors. Follow the hub is still
available. JetBrains Mono is the default for new profiles. Existing saved
font choices are preserved. Reset the Font row to use JetBrains Mono.

On Board, Layers becomes a stack icon when space is tight. The board picker
and Layers take precedence over the full schematic name. In full-screen
KiCad or SolidCraft, use the slim exit bar to return to the workspace.
