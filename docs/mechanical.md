# Mechanical projects

A Backplane project can be an ordinary folder containing mechanical parts.
It does not need a KiCad project or a board. The files and modelling tools
live on the machine running the hub, even when you use a browser or phone.

## View an existing model

1. Add the project folder to Backplane and open a thread in it.
2. Put the models you want in the parts list in a folder named `mech/` at
   the project's root. For example:

   ```text
   bracket-project/
     mech/
       bracket.step
       spacer.step
   ```

3. Open the viewer's **Mech** tab and select a part to turn it in 3D.
4. For still images, open **Renders**, then **Create renders**. Backplane
   writes isometric, front, top and right views under `mech/renders/`.
   The renders page also has **Refresh** to reload the parts list.

The supported model formats are `.sc`, `.solidcraft`, `.step`, `.stp`, `.stpz`, `.stepz`, `.step.gz`, `.stp.gz`, `.stpx`, `.osd`, `.iges`, `.igs`, `.stl`, `.3mf`, `.obj` and `.glb`. On Linux and Windows desktop, Backplane embeds SolidCraft directly in the **Mech** tab; on macOS, web and phones, the hub uses `solidcraft-cli` (to convert `.sc`/`.solidcraft` designs) and the configured STEP mesher (`backplane-step2glb`) for 3D viewing. Legacy FreeCAD documents (`.FCStd`) are not displayed directly — export or convert them to a supported format first.

**Shared designs.** Viewing and closing an unchanged `.sc` preserves the original file. SolidCraft 0.80 writes design format 110 and drawing format 40 in the usual ZIP container. Version 0.79 wrote 109 and 39. Its CLI opened a simple 110 design with a newer-format warning and a 40 drawing in our tests. It preserved a note’s requirement flag on resave but could not interpret it. New features may be missing or fail to rebuild on older versions. Update everyone who edits the design before saving it. Keep the original revision in version control.

- When upgrading from 0.79, compare saved bodies with the rebuild before using **Use Rebuilt Body**. A retained body can stop following earlier edits. Check contour flange bend radii and flat patterns, chamfers near bosses, joint plate outlines and hole locations. Some shells, sweeps and lofts now fail geometry checks. Check the body names after Unstitch before replaying scripts.
- Give weld formulas explicit units. In inch designs, bare lengths in new or edited weld formulas now mean inches. Existing formulas keep their millimetre interpretation until edited. Inspect each bead, particularly across notches or crossing ribs. Check imported bodies after cutting near edges flagged at import.
- If a design from 0.76 or earlier was resaved in 0.77 or 0.78, check fillets and chamfers after a Stitch made from a multi-loop 3D Patch. Changing an earlier size can silently move them to a different edge. Compare with the original revision. Also check features that depend on repaired STEP imports.
- Check mass and material on older designs. Feature Pattern and Mirror copies now inherit the source material and colour. The weight can change even when the shape stays the same.
- Check weld sizes after reopening. Beads rebuild around notches and tight corners. Some fillets, chamfers, shells and sweeps now fail stricter checks. If SolidCraft retains a saved body, compare the dimensions and volume before accepting a rebuild.
- A line, circle or arc tangent to a spline, conic or ellipse can move on rebuild as the solver now uses the exact curve. Check the reported shift, dimensions and volume before saving. The desktop can keep the saved body. Undo cannot restore the old position of a standalone sketch.
- For designs with 400 or more features and a late split into three or more pieces, a 0.75 or 0.76 resave may have broken references. Open the original 0.74 or earlier revision in 0.80 if available. Avoid **Use Rebuilt Body** on an affected resave. It can apply later operations to the wrong piece ([release notes](https://github.com/tangency-labs/solidcraft/releases/tag/v0.80.0)).

**Assistant permissions.** Since 0.79, SolidCraft gives locally installed agents in its own Assistant access to files across your account. Its Allowed folders list no longer limits their SolidCraft tools. Backplane starts new embedded profiles at **Ask first**. On upgrade it resets the **All permissions** setting earlier versions forced to **Ask first** once. It preserves other modes and later choices. Check individual agent overrides under **Preferences → Assistant**. This change applies only to Backplane’s embedded profile. Backplane's own CAD sessions still pass explicit folders to MCP.

A model can also stay elsewhere in the project. Open it from **Files** or **Project Home**,
or ask the agent:

> Show `vendor/spacer.step` on the Mech tab without changing it.

The agent does this with `mech_tab`. You can also tell it what the tab
should hold: "keep only the arm and the gripper on the Mech tab", "open it
on the full assembly", "take the old bracket off". The list belongs to the
project, so every thread and window has the same one and it is still there
after a restart. A model you are looking at changes only when you pick
another or ask for one. An agent that finishes a part on its own says so
and leaves your view alone. The viewer follows saves to that file (and live MCP edits when opened in embedded SolidCraft). Copy or export it
into `mech/` if you also want it in the project's parts list. The **3D**
tab is for the KiCad board; standalone models belong on **Mech**.

## Model a part with an agent

Install **SolidCraft** (`v0.80.0`) from onboarding or **Settings → Editors** (one-click download), or use one you already have (below); you can also install FreeCAD optionally for legacy `.FCStd` workflows (`BACKPLANE_FREECAD`). Existing GLB models can be viewed without a conversion.

Backplane looks for SolidCraft in this order, and **Settings → Editors** says what it found:

1. The folder in `BACKPLANE_SOLIDCRAFT` (set when starting the hub), else the one in **Settings → Editors**. On Linux either can also name SolidCraft's Flatpak: its app ID, `io.tangencylabs.solidcraft`, or its exported command (`…/flatpak/exports/bin/io.tangencylabs.solidcraft`).
2. The copy Backplane installed.
3. The hub's `PATH`, then the places SolidCraft's packages use.
4. On Linux, SolidCraft's Flatpak: your own installation, the system's, then any other an administrator added.

The Flatpak needs SolidCraft 0.50.0 or newer. Backplane runs it with `flatpak run` and gives it the project's folder and Backplane's own SolidCraft folders, nothing more of your files; what the Flatpak allows itself (Documents) stays allowed. A model outside the project can be opened first, but a running window cannot reach one: copy it into the project.

In the desktop **Mech** pane, open a local `.sc` file and choose **Code Mode**. Type `inspect.measure({}).total` and choose **Dry run** to see the result. Enter inserts a newline and Tab indents. **Run** applies the TypeScript to the current model and saves changes. Save any manual edits first. **Close Code Mode** returns to the full viewport. Your script stays in memory while the pane is open. The `.sc` file contains the design. From chat, ask an agent to use `solidcraft_run_script` for a checked edit or dry run.

Start with a small, concrete request, for example:

> Make an 80 by 30 by 3 mm rectangular mounting plate with two 5 mm
> through-holes, centred across its width and 60 mm apart along its length.
> Centre the pair on the plate. Keep the dimensions as named parameters
> in `mech/plate.sc`, export `mech/plate.step`, and show it on the Mech tab.

Backplane's mechanical instructions (`solidcraft_*` MCP tools and the bundled `solidcraft-cad` skill; see [SOLIDCRAFT-AGENTS.md](SOLIDCRAFT-AGENTS.md)) tell the agent to work in millimetres,
verify geometry and renders visually, keep named parameters in `.sc` designs, and export STEP/STL for manufacturing. Ask for changes to parameters or features to see live updates in the embedded **Mech** tab.

Keep the source and exports in Git if you want to track mechanical
revisions. The design history's per-tool KiCad snapshots and board or
schematic Compare do not provide a STEP geometry comparison.

Choose a [primary mechanical model](mechanical-model.md) when a project
has several parts and the assembly heuristic is not the preferred default.
