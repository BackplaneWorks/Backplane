//! Backplane's own editor interface around the embedded KiCad (Settings, General: "Editor interface"; off by default). KiCad draws its canvas
//! and does the editing; everything around it is Backplane's: the menu bar and pages along the top, the toolbar, docked panels at the left
//! (layers, outline, projects) and right (the thread, the inspector), the tool shelf over the canvas, the checks below, the status bar.
//! Off, not one pixel of the window is different.
//!
//! What KiCad has (its layers, tool, selection) comes from the hub (info `kicad.shell.<digest>`, host kicad/shellui.rs), and every control here
//! runs one of KiCad's own actions by name, so undo, hotkeys and dialogs are KiCad's as ever. The canvas fills the pane unless a native notice needs the frame: `nc::fit_switch`.
use super::{ctxmenu::{Item, Menu}, docking::{self, Dock, Placed, Plan, Target, LOW, R}, kit::{self, mix, one_line, Look}};
use crate::{hub::Command, i18n::{tf, trs}, scale::tpx, screens::{composer::Composer, settings::Secret}, theme, ui::with_rect, viewers::kicad_pane::KicadPane, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, time::{Duration, Instant}};

fn gap() -> f32 { theme::style().gap }
/// How tall a group's row of tabs is.
/// The client says "on" again this often; the hub gives KiCad its own chrome back once it stops (shellui.rs LEASE, 20 s).
const LEASE_EVERY: Duration = Duration::from_secs(6);

#[derive(Default)]
pub struct Shell {
    /// drawn this frame, whether a design page is open in it, and whether KiCad is in its pane (ui.rs sets all three before the window is drawn)
    pub on: bool, pub page_up: bool, pub kicad: bool,
    /// where every panel is (docking.rs), once read from this device's settings; what is there now, and its places as last drawn
    pub dock: Option<Dock>, there: BTreeSet<String>, pub plan: std::rc::Rc<Plan>, area: std::rc::Rc<std::cell::Cell<(R, (f32, f32))>>,
    /// panels the person asked to keep open while the window is narrow (transient; never saved into `local.dock`)
    narrow_kept: BTreeSet<String>,
    /// what the mouse has hold of, and where each tab was drawn
    held: std::rc::Rc<std::cell::RefCell<Option<Held>>>, tab_at: std::rc::Rc<std::cell::RefCell<HashMap<String, R>>>,
    /// the hub's open design panel as last seen, whether the terminal was open, the hub's active viewer kind, and which `view:*` dock tab hosts `viewer_part`
    seen_open: String, term_was: bool, seen_view: String, primary_view: Option<String>,
    /// per-thread cached viewer snapshots so secondary side-by-side `view:*` tabs stay live beside the active view
    cache_thread: String, cached_files: Value, cached_diff: Value, cached_review: Value,
    /// the hub's info keys to its picture of KiCad; the digest and project of the design on show
    infos: HashMap<String, Value>, pub digest: String, pub project: String, asked_at: Option<Instant>,
    /// the hub gives this design's interface now; before that, and while KiCad is on its way back, what it said last is shown
    live: bool, last: HashMap<String, Value>, /** the design they are of, once KiCad left it */ left: String,
    /// the parts, nets and zones by editor ("PCB", "SCH"), each with the edit count it was read at; the read on its way
    parts: HashMap<String, (u64, std::rc::Rc<Outline>)>, parts_asked: Option<(String, u64, Instant)>,
    /// layer choices made here that KiCad has not said back yet
    want: Option<(Value, Instant)>,
    /// the menu open: which, and where its title is
    pub menu: Option<usize>, menu_shown: usize, vw: f32, titles: std::rc::Rc<std::cell::RefCell<HashMap<usize, Bounds<Pixels>>>>,
    find: Option<Entity<Composer>>, open: BTreeSet<String>, shut: BTreeSet<String>,
    /// why the last action did not run, until the next one
    pub error: String,
    /// the KiCad action asked for last, its editor, and how often a tool was put down for it (`next_go`)
    asked: Option<(String, String, u8)>,
    /// the design pages KiCad was asked onto by the interface itself (when, how often), and those the person put back on Backplane's viewer
    auto: HashMap<String, (Instant, u8)>, viewer: BTreeSet<String>, /** the page KiCad was last up on */ up_on: String, left_at: Option<Instant>,
    seen_sel: String,
    /// the Theme panel's: the colour picked to change, as hue, saturation and lightness; where its sliders are; what a save said
    pub picked: Option<(&'static str, [f32; 3])>, pub slides: std::rc::Rc<std::cell::RefCell<HashMap<String, R>>>, pub said: String,
    /// the board colours KiCad was last asked for
    board: &'static str,
    /// how often in a row the hub would not give this design's interface, and whether that is for good: KiCad then keeps its own chrome here
    tries: u8, pub plain: bool,
    /// Backplane-eCAD, which is drawn in our own window with menus of its own, is the editor here: there is no KiCad to ask for its chrome
    own: bool,
    /// the setting as of the last frame, and the design KiCad shows outside the interface (`shown_aside`)
    studio: bool, aside: String,
    /// the hub's digest of every design seen here: one gone back to shows what it last had at once
    digests: HashMap<String, String>,
    /// the page `error` was said on: it goes with it
    error_on: String,
    /// why KiCad is not on a page that stays on the viewer: said there again whenever the person comes back to it
    why_not: HashMap<String, String>,
    /// where the pointer is on the canvas, the grid and the like, as KiCad says it; "" for nothing. Written from outside, on change only
    pub status_coords: String,
}

impl Shell {
    /// An older hub has no shell RPC. Leave the menus in KiCad and skip
    /// lease renewals until the editor changes. Keep real editor errors visible.
    fn use_native_menus(&mut self, why: &str) -> bool {
        if why != "unknown method" { return false } // i18n-ok: protocol error
        self.live = false;
        self.plain = true;
        self.menu = None;
        self.parts_asked = None;
        true
    }
    pub fn state(&self) -> Value {
        let mut v = self.infos.get(&format!("kicad.shell.{}", self.digest)).or_else(|| self.last.get(&self.digest)).cloned().unwrap_or(Value::Null);
        if let Some((w, at)) = &self.want { if at.elapsed() < Duration::from_millis(1500) { if let (Some(o), Some(w)) = (v.as_object_mut(), w.as_object()) { for (k, x) in w { o.insert(k.clone(), x.clone()); } } } }
        v
    }
    /// The hub's picture (main.rs): true when it is the one on show.
    pub fn info(&mut self, key: &str, text: &str) -> bool {
        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        if v.is_null() { if let Some(v) = self.infos.remove(key) { self.last.insert(key.trim_start_matches("kicad.shell.").to_string(), v); } } else {
            if let Some((w, _)) = &self.want { if w.as_object().is_some_and(|w| w.iter().all(|(k, x)| v[k] == *x)) { self.want = None; } }
            self.infos.insert(key.to_string(), v);
        }
        key.ends_with(&self.digest) && !self.digest.is_empty()
    }
    /// The person's own Edit on `page`: KiCad is theirs again there.
    pub fn edit_asked(&mut self, page: &str) { self.viewer.remove(page); self.auto.remove(page); self.why_not.remove(page); self.left_at = None; self.error.clear(); }
    /// The window is on `page` now: what was said of another page is over, and what stands of this one is said.
    fn on_page(&mut self, page: String) { if self.error_on != page { self.error = self.why_not.get(&page).cloned().unwrap_or_default(); self.error_on = page; } }
    /// `page` stays without KiCad, because of `why`.
    fn without(&mut self, page: String, why: String) { self.why_not.insert(page.clone(), why.clone()); self.error_on = page; self.error = why; }
    /// The person put the line away.
    fn hushed(&mut self) { self.error.clear(); self.why_not.remove(&self.error_on); }
    fn wish(&mut self, k: &str, v: Value) { let mut w = self.want.take().map_or(json!({}), |(w, _)| w); w[k] = v; self.want = Some((w, Instant::now())); }
    fn digest_of(&self, project: &str) -> Option<String> { self.digests.get(project).or_else(|| self.digests.iter().find(|(p, _)| same_design(p, project)).map(|(_, d)| d)).cloned() }
    fn parts_of(&self, kind: &str) -> Option<std::rc::Rc<Outline>> { self.parts.get(kind).map(|(_, v)| v.clone()) }
}

/// One entry of a menu, the shelf or a toolbar: its label, KiCad's hotkey for it, and what it does (`press`). "-" is a line.
type Row = (&'static str, &'static str, &'static str);
/* i18n-ok: every label here is drawn through trs */ const FILE: &[Row] = &[("Save", "Ctrl+S", "k:common.Control.save"), ("Save all", "", "k:common.Control.saveAll"), ("-", "", ""), ("Board setup…", "", "pcb:pcbnew.EditorControl.boardSetup"), ("Schematic setup…", "", "sch:eeschema.EditorControl.schematicSetup"), ("Page and title…", "", "k:common.Control.pageSettings"), ("-", "", ""), ("Import netlist…", "", "pcb:pcbnew.EditorControl.importNetlist"), ("Export STEP…", "", "pcb:pcbnew.EditorControl.exportSTEP"), ("Fabrication outputs…", "", "pcb:pcbnew.EditorControl.generateGerbers"), ("Plot…", "", "k:common.Control.plot"), ("Print…", "Ctrl+P", "k:common.Control.print")]; // i18n-ok: drawn through trs
const EDIT: &[Row] = &[("Undo", "Ctrl+Z", "k:common.Interactive.undo"), ("Redo", "Ctrl+Y", "k:common.Interactive.redo"), ("-", "", ""), ("Cut", "Ctrl+X", "k:common.Interactive.cut"), ("Copy", "Ctrl+C", "k:common.Interactive.copy"), ("Paste", "Ctrl+V", "k:common.Interactive.paste"), ("Duplicate", "Ctrl+D", "k:common.Interactive.duplicate"), ("Delete", "Del", "k:common.Interactive.delete"), ("-", "", ""), ("Select all", "Ctrl+A", "k:common.Interactive.selectAll"), ("Find…", "Ctrl+F", "k:common.Interactive.find"), ("Find and replace…", "", "sch:common.Interactive.findAndReplace"), ("Tracks and vias…", "", "pcb:pcbnew.GlobalEdit.editTracksAndVias"), ("Text and graphics…", "", "pcb:pcbnew.GlobalEdit.editTextAndGraphics"), ("Symbol fields…", "", "sch:eeschema.EditorControl.editSymbolFields")]; // i18n-ok: drawn through trs
const VIEW: &[Row] = &[("Fit to window", "Home", "k:common.Control.zoomFitScreen"), ("Fit the board", "Ctrl+Home", "k:common.Control.zoomFitObjects"), ("Fit the selection", "", "k:common.Control.zoomFitSelection"), ("Zoom in", "F1", "k:common.Control.zoomInCenter"), ("Zoom out", "F2", "k:common.Control.zoomOutCenter"), ("-", "", ""), ("Grid", "", "k:common.Control.toggleGrid"), ("Millimetres or inches", "Ctrl+U", "k:common.Control.toggleUnits"), ("Flip the board view", "", "pcb:pcbnew.Control.flipBoard"), ("Ratsnest", "", "pcb:pcbnew.Control.showRatsnest"), ("Zone fills", "", "pcb:pcbnew.Control.zoneDisplayToggle"), ("Tracks as outlines", "", "pcb:pcbnew.Control.trackDisplayMode"), ("Vias as outlines", "", "pcb:pcbnew.Control.viaDisplayMode"), ("Hidden pins", "", "sch:eeschema.EditorControl.showHiddenPins"), ("-", "", ""), ("Panels at the left", "", "ui:left"), ("Panels at the right", "", "ui:right"), ("Board only", "", "ui:canvas")]; // i18n-ok: drawn through trs
const PLACE_PCB: &[Row] = &[("Footprint…", "A", "pcb:pcbnew.EditorControl.placeFootprint"), ("Via", "", "pcb:pcbnew.InteractiveDrawing.via"), ("Zone", "Ctrl+Shift+Z", "pcb:pcbnew.InteractiveDrawing.zone"), ("Keep-out area", "Ctrl+Shift+K", "pcb:pcbnew.InteractiveDrawing.ruleArea"), ("-", "", ""), ("Line", "Ctrl+Shift+L", "pcb:pcbnew.InteractiveDrawing.line"), ("Arc", "Ctrl+Shift+A", "pcb:pcbnew.InteractiveDrawing.arc"), ("Rectangle", "", "pcb:pcbnew.InteractiveDrawing.rectangle"), ("Circle", "Ctrl+Shift+C", "pcb:pcbnew.InteractiveDrawing.circle"), ("Polygon", "Ctrl+Shift+P", "pcb:pcbnew.InteractiveDrawing.graphicPolygon"), ("Text", "Ctrl+Shift+T", "pcb:pcbnew.InteractiveDrawing.text"), ("Dimension", "Ctrl+Shift+H", "pcb:pcbnew.InteractiveDrawing.orthogonalDimension"), ("-", "", ""), ("Origin for drill and place files", "", "pcb:pcbnew.EditorControl.drillOrigin")]; // i18n-ok: drawn through trs
const PLACE_SCH: &[Row] = &[("Symbol…", "A", "sch:eeschema.InteractiveDrawing.placeSymbol"), ("Power symbol…", "P", "sch:eeschema.InteractiveDrawing.placePowerSymbol"), ("Wire", "W", "sch:eeschema.InteractiveDrawingLineWireBus.drawWires"), ("Bus", "B", "sch:eeschema.InteractiveDrawingLineWireBus.drawBuses"), ("Junction", "J", "sch:eeschema.InteractiveDrawing.placeJunction"), ("No connection", "Q", "sch:eeschema.InteractiveDrawing.placeNoConnect"), ("-", "", ""), ("Label", "L", "sch:eeschema.InteractiveDrawing.placeLabel"), ("Global label", "Ctrl+L", "sch:eeschema.InteractiveDrawing.placeGlobalLabel"), ("Hierarchical label", "H", "sch:eeschema.InteractiveDrawing.placeHierarchicalLabel"), ("Sheet", "S", "sch:eeschema.InteractiveDrawing.drawSheet"), ("Text", "T", "sch:eeschema.InteractiveDrawing.placeSchematicText")]; // i18n-ok: drawn through trs
const ROUTE: &[Row] = &[("Track", "X", "pcb:pcbnew.InteractiveRouter.SingleTrack"), ("Differential pair", "6", "pcb:pcbnew.InteractiveRouter.DiffPair"), ("Tune length", "7", "pcb:pcbnew.LengthTuner.TuneSingleTrack"), ("Tune pair length", "8", "pcb:pcbnew.LengthTuner.TuneDiffPair"), ("Tune pair skew", "9", "pcb:pcbnew.LengthTuner.TuneDiffPairSkew"), ("-", "", ""), ("Route the selection", "Shift+X", "pcb:pcbnew.InteractiveRouter.RouteSelected"), ("Unroute the selection", "", "pcb:pcbnew.InteractiveSelection.unrouteSelected"), ("Select the whole track", "U", "pcb:pcbnew.InteractiveSelection.SelectConnection"), ("-", "", ""), ("Refill all zones", "B", "pcb:pcbnew.ZoneFiller.zoneFillAll"), ("Unfill all zones", "Ctrl+B", "pcb:pcbnew.ZoneFiller.zoneUnfillAll"), ("Clean up tracks and vias…", "", "pcb:pcbnew.GlobalEdit.cleanupTracksAndVias"), ("Router settings…", "Ctrl+<", "pcb:pcbnew.InteractiveRouter.SettingsDialog")]; // i18n-ok: drawn through trs
const INSPECT: &[Row] = &[("Run the checks", "", "ui:run-checks"), ("Next marker", "", "k:common.Checker.nextMarker"), ("Previous marker", "", "k:common.Checker.prevMarker"), ("-", "", ""), ("Design rules check window…", "", "pcb:pcbnew.DRCTool.runDRC"), ("Electrical rules check window…", "", "sch:eeschema.InspectionTool.runERC"), ("Clearance between two items", "", "pcb:pcbnew.InspectionTool.InspectClearance"), ("Board statistics…", "", "pcb:pcbnew.InspectionTool.ShowBoardStatistics"), ("Measure", "Ctrl+Shift+M", "pcb:common.Interactive.measureTool"), ("Net inspector", "", "pcb:pcbnew.Control.showNetInspector"), ("-", "", ""), ("Datasheet of the selection", "D", "k:common.Control.showDatasheet")]; // i18n-ok: drawn through trs
const AGENT: &[Row] = &[("Ask about the selection", "", "ui:ask"), ("The thread", "", "ui:thread"), ("New thread", "", "ui:new-thread"), ("Projects and threads", "", "ui:projects"), ("-", "", ""), ("Jump or run a command…", "Ctrl+K", "ui:palette")]; // i18n-ok: drawn through trs
const TOOLS: &[Row] = &[("Update the board from the schematic…", "F8", "pcb:common.Control.updatePcbFromSchematic"), ("Update the schematic from the board…", "", "sch:common.Control.updateSchematicFromPCB"), ("Annotate…", "", "sch:eeschema.EditorControl.annotate"), ("Assign footprints…", "", "sch:eeschema.EditorControl.assignFootprints"), ("-", "", ""), ("Symbol editor", "", "k:common.Control.showSymbolEditor"), ("Footprint editor", "", "k:common.Control.showFootprintEditor"), ("Symbol libraries…", "", "k:common.SuiteControl.showSymbolLibTable"), ("Footprint libraries…", "", "k:common.SuiteControl.showFootprintLibTable"), ("-", "", ""), ("KiCad preferences…", "", "k:common.SuiteControl.openPreferences"), ("Backplane settings…", "Ctrl+,", "ui:settings")]; // i18n-ok: drawn through trs
const WINDOW: &[Row] = &[("Board", "", "ui:dock:view:board"), ("Schematic", "", "ui:dock:view:schematic"), ("3D", "", "ui:dock:view:3d"), ("Files", "", "ui:dock:view:files"), ("Diff", "", "ui:dock:view:diff"), ("Review", "", "ui:dock:view:review"), ("Browser", "", "ui:dock:view:browser"), ("-", "", ""), ("Layers", "", "ui:dock:layers"), ("Outline", "", "ui:dock:outline"), ("Inspector", "", "ui:dock:inspector"), ("Render", "", "ui:dock:render"), ("Agent", "", "ui:dock:thread"), ("Projects", "", "ui:dock:projects"), ("-", "", ""), ("Checks", "", "ui:dock:checks"), ("BOM", "", "ui:dock:bom"), ("Plan", "", "ui:dock:plan"), ("Fab", "", "ui:dock:fab"), ("Lifecycle", "", "ui:dock:life"), ("Terminal", "", "ui:dock:terminal"), ("-", "", ""), ("Theme", "", "ui:dock:theme"), ("-", "", ""), ("Layout: Workbench", "", "ui:lay:workbench"), ("Layout: Agent first", "", "ui:lay:agent"), ("Layout: Agent, like Classic", "", "ui:lay:classic"), ("Layout: Checks beside the board", "", "ui:lay:review"), ("Layout: Board only", "", "ui:lay:board"), ("-", "", ""), ("KiCad in its own window", "", "ui:popout"), ("Backplane's viewer", "", "ui:viewer"), ("-", "", ""), ("Classic interface", "", "ui:classic")]; // i18n-ok: drawn through trs
const VIEW3D: &[Row] = &[("From the top", "Z", "3d:3DViewer.Control.viewTop"), ("From the bottom", "Shift+Z", "3d:3DViewer.Control.viewBottom"), ("From the front", "Y", "3d:3DViewer.Control.viewFront"), ("From the back", "Shift+Y", "3d:3DViewer.Control.viewBack"), ("From the left", "Shift+X", "3d:3DViewer.Control.viewLeft"), ("From the right", "X", "3d:3DViewer.Control.viewRight"), ("-", "", ""), ("Home", "Home", "3d:3DViewer.Control.homeView"), ("Orthographic", "", "3d:3DViewer.Control.toggleOrtho"), ("Raytracing", "", "3d:3DViewer.Control.toggleRaytacing"), ("-", "", ""), ("Panels at the left", "", "ui:left"), ("Panels at the right", "", "ui:right"), ("Board only", "", "ui:canvas")]; // i18n-ok: drawn through trs

/// The menus for the editor on show (`kind`: PCB, SCH, PCB_3D, or "" while the page is not KiCad's), each entry only where it can run.
pub fn menus(kind: &str) -> Vec<(&'static str, Vec<Row>)> {
    let place = if kind == "SCH" { PLACE_SCH } else { PLACE_PCB };
    let view = if kind == "PCB_3D" { VIEW3D } else { VIEW };
    let all: [(&str, &[Row]); 10] = [("File", FILE), ("Edit", EDIT), ("View", view), ("Place", place), ("Route", ROUTE), ("Inspect", INSPECT), ("Agent", AGENT), ("Tools", TOOLS), ("Window", WINDOW), ("Help", &[("KiCad hotkeys…", "Ctrl+F1", "k:common.SuiteControl.listHotKeys"), ("Backplane shortcuts", "", "ui:keys"), ("-", "", ""), ("Splash screen", "", "ui:splash")])]; // i18n-ok: drawn through trs
    all.into_iter().filter_map(|(name, rows)| {
        let mut out: Vec<Row> = Vec::new();
        for r in rows.iter().filter(|r| r.0 == "-" || runs_in(r.2, kind)) { if r.0 != "-" || out.last().is_some_and(|l| l.0 != "-") { out.push(*r) } }
        while out.last().is_some_and(|l| l.0 == "-") { out.pop(); }
        (!out.is_empty()).then_some((name, out))
    }).collect()
}
/// Whether an entry's act can run with editor `kind` on show.
pub fn runs_in(act: &str, kind: &str) -> bool {
    match act.split(':').next().unwrap_or("") { "pcb" => kind == "PCB", "sch" => kind == "SCH", "3d" => kind == "PCB_3D", "k" => matches!(kind, "PCB" | "SCH"), "ui" => match act { "ui:popout" | "ui:viewer" | "ui:ask" => !kind.is_empty(), "ui:dock:layers" | "ui:dock:render" => kind == "PCB", "ui:dock:outline" | "ui:dock:inspector" => matches!(kind, "PCB" | "SCH"), _ => true }, _ => false } // i18n-ok: an id or a number
}

/// The tool shelf: icon, name, hotkey, act, and what KiCad calls the tool while it runs ("" for one that is done at once). "" is a line.
type Tool = (&'static str, &'static str, &'static str, &'static str, &'static str);
const SHELF_PCB: &[Tool] = &[("mouse-pointer", "Select", "Esc", "pcb:common.InteractiveSelection.selectionTool", "InteractiveSelection"), ("move", "Move", "M", "pcb:pcbnew.InteractiveMove.move", "InteractiveMove"), ("", "", "", "", ""), ("route", "Route a track", "X", "pcb:pcbnew.InteractiveRouter.SingleTrack", "InteractiveRouter.SingleTrack"), ("diff-pair", "Route a differential pair", "6", "pcb:pcbnew.InteractiveRouter.DiffPair", "InteractiveRouter.DiffPair"), ("tune", "Tune length", "7", "pcb:pcbnew.LengthTuner.TuneSingleTrack", "LengthTuner"), ("via", "Via", "", "pcb:pcbnew.InteractiveDrawing.via", "InteractiveDrawing.via"), ("zone", "Zone", "Ctrl+Shift+Z", "pcb:pcbnew.InteractiveDrawing.zone", "InteractiveDrawing.zone"), ("type", "Text", "Ctrl+Shift+T", "pcb:pcbnew.InteractiveDrawing.text", "InteractiveDrawing.text"), ("", "", "", "", ""), ("ruler", "Measure", "Ctrl+Shift+M", "pcb:common.Interactive.measureTool", "measureTool")]; // i18n-ok: drawn through trs
const SHELF_SCH: &[Tool] = &[("mouse-pointer", "Select", "Esc", "sch:common.InteractiveSelection.selectionTool", "InteractiveSelection"), ("move", "Move", "M", "sch:eeschema.InteractiveMove.move", "InteractiveMove"), ("", "", "", "", ""), ("symbol", "Symbol", "A", "sch:eeschema.InteractiveDrawing.placeSymbol", "placeSymbol"), ("zap", "Power symbol", "P", "sch:eeschema.InteractiveDrawing.placePowerSymbol", "placePowerSymbol"), ("wire", "Wire", "W", "sch:eeschema.InteractiveDrawingLineWireBus.drawWires", "drawWires"), ("tag", "Label", "L", "sch:eeschema.InteractiveDrawing.placeLabel", "placeLabel"), ("no-connect", "No connection", "Q", "sch:eeschema.InteractiveDrawing.placeNoConnect", "placeNoConnect"), ("sheet", "Sheet", "S", "sch:eeschema.InteractiveDrawing.drawSheet", "drawSheet"), ("type", "Text", "T", "sch:eeschema.InteractiveDrawing.placeSchematicText", "placeSchematicText")]; // i18n-ok: drawn through trs
fn shelf_of(kind: &str) -> &'static [Tool] { match kind { "PCB" => SHELF_PCB, "SCH" => SHELF_SCH, _ => &[] } }
/// Whether the shelf stands beside the canvas: as long as KiCad is there, also while a design just gone to has not said its state yet. Coming and
/// going, it would make the canvas narrower and wider at each change of design.
fn shelf_shown(kicad: bool, kind: &str) -> bool { kicad && !shelf_of(kind).is_empty() }
/// The shelf's entry for the tool that runs: none when it is one the shelf has not got.
fn tool_now(shelf: &'static [Tool], tool: &str) -> Option<Tool> { shelf.iter().find(|t| tool_on(t, tool)).copied() }
/// Whether KiCad's running tool `tool` is the shelf's `t` (Select is what runs when nothing else does).
pub fn tool_on(t: &Tool, tool: &str) -> bool { if t.4 == "InteractiveSelection" { tool.is_empty() || tool.ends_with("InteractiveSelection") || tool.ends_with("selectionTool") } else { !t.4.is_empty() && tool.contains(t.4) } }

/// The groups of the outline, by reference designator: the first letters say what a part is.
pub fn group_of(reference: &str) -> &'static str {
    let p: String = reference.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_uppercase();
    match p.as_str() { "U" | "IC" => "Chips", "J" | "P" | "CN" | "CON" | "X" => "Connectors", "C" => "Capacitors", "R" | "RN" | "RT" | "RV" => "Resistors", "L" | "FB" => "Inductors", "D" | "LED" => "Diodes", "Q" => "Transistors", "Y" => "Crystals", "SW" | "S" | "BTN" | "K" => "Switches", "TP" => "Test points", "H" | "MH" | "HS" => "Mechanical", _ => "Other" } // i18n-ok: drawn through trs
}
const GROUPS: [(&str, &str); 12] = [("Chips", "cpu"), ("Connectors", "plug"), ("Transistors", "zap"), ("Diodes", "sun"), ("Inductors", "tune"), ("Crystals", "gauge"), ("Switches", "radio"), ("Capacitors", "capacitor"), ("Resistors", "resistor"), ("Test points", "via"), ("Mechanical", "wrench"), ("Other", "box")]; // i18n-ok: drawn through trs
/// References in the order a person counts: U2 before U10.
pub fn ref_key(r: &str) -> (String, u64, String) { let p: String = r.chars().take_while(|c| !c.is_ascii_digit()).collect(); let n = r[p.len()..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0); (p, n, r.to_string()) }

/// The colour KiCad draws a layer in now, as the hub says it with the layer list.
fn swatch(st: &Value, layer: &str) -> Hsla { rgb(st["layers"].as_array().into_iter().flatten().find(|l| l[0] == layer).and_then(|l| l[2].as_u64()).unwrap_or(0x858a92) as u32).into() }
pub fn canonical(layer: &str) -> String { layer.trim_start_matches("BL_").replacen('_', ".", 1) }
/// The fold a layer is listed in.
fn layer_group(l: &str) -> &'static str { // i18n-ok: drawn through trs
    let n = l.trim_start_matches("BL_"); if n.ends_with("_Cu") { "Copper" } else if n == "Edge_Cuts" || n.ends_with("SilkS") || n.ends_with("_Mask") || n.ends_with("_Paste") { "Board" } else { "Technical" } // i18n-ok: drawn through trs
}
/// The layer list in the order it is read: copper top to bottom, then the board's outline, silkscreen, mask and paste, then the rest.
pub fn layer_order(l: &str) -> (u8, u32) {
    let n = l.trim_start_matches("BL_");
    if let Some(i) = n.strip_prefix("In").and_then(|x| x.strip_suffix("_Cu")).and_then(|x| x.parse::<u32>().ok()) { return (0, i) }
    const BOARD: [&str; 7] = ["Edge_Cuts", "F_SilkS", "B_SilkS", "F_Mask", "B_Mask", "F_Paste", "B_Paste"]; // i18n-ok: layer names
    const REST: [&str; 11] = ["F_CrtYd", "B_CrtYd", "F_Fab", "B_Fab", "F_Adhes", "B_Adhes", "Dwgs_User", "Cmts_User", "Eco1_User", "Eco2_User", "Margin"]; // i18n-ok: layer names
    match n { "F_Cu" => (0, 0), "B_Cu" => (0, 1000), _ => {
        if let Some(i) = BOARD.iter().position(|x| *x == n) { (1, i as u32) } else if let Some(i) = REST.iter().position(|x| *x == n) { (2, i as u32) }
        else { (3, n.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(999)) } } }
}

// What the controls do ----------------------------------------------------------------------------------------------------------

fn tell(app: &Backplane, p: Value) { let mut p = p; p["project"] = json!(app.screens.shell.project); let _ = app.tx.try_send(Command::Rpc("kicad.shell".into(), Secret(p), "kicad")); }
/// What is said of a design that may no longer be the one on show. Its answer is nobody's: a refusal must not make the design on show `plain`.
fn tell_of(app: &Backplane, project: &str, mut p: Value) { p["project"] = json!(project); let _ = app.tx.try_send(Command::Rpc("kicad.shell".into(), Secret(p), "kicad-lease")); }
fn pane(app: &Backplane) -> Option<Entity<KicadPane>> { app.screens.kicad.clone() }
fn kind(app: &Backplane, cx: &App) -> String { if app.screens.shell.kicad { pane(app).map(|p| p.read(cx).tab()).unwrap_or_default() } else { String::new() } }
/// A control's act (`Row`'s third): one of KiCad's actions in the editor on show, or one of Backplane's own.
pub fn press(app: &mut Backplane, act: &str, window: &mut Window, cx: &mut Context<Backplane>) {
    app.screens.shell.menu = None; app.screens.shell.error.clear();
    let (space, a) = act.split_once(':').unwrap_or(("", act));
    match space {
        "k" | "pcb" | "sch" | "3d" => {
            let k = kind(app, cx);
            if !runs_in(act, &k) { return }
            app.screens.shell.asked = Some((a.to_string(), k.clone(), 0));
            tell(app, json!({"op": "act", "action": a, "frame": k}));
            // the tool now runs in KiCad's canvas: the keyboard goes there with it, so its hotkeys and Esc reach it with no click first
            if let Some(p) = pane(app) { p.update(cx, |p, cx| p.from_bar(cx)); }
        }
        _ => match a {
            "left" => side(app, docking::Side::Left), "right" => side(app, docking::Side::Right),
            "canvas" => { let target = app.screens.shell.primary_view.clone().unwrap_or_else(|| docking::PAGES[0].into()); change(app, |d, _, _, _| d.fill(&target)); }
            "projects" | "thread" => show(app, a, cx),
            "ask" => ask(app, window, cx),
            "new-thread" => app.new_thread(cx),
            "palette" => app.palette_open(cx),
            "settings" => app.open_settings(cx),
            "keys" => { app.screens.keysheet = true; }
            "splash" => super::splash::show(app, cx),
            "terminal" => app.term_toggle(window, cx),
            _ if a.starts_with("dock:") => { let id = &a[5..]; if id == "terminal" && !app.screens.shell.page_up { app.term_toggle(window, cx); } else if on_show(app, id) { close(app, id, cx) } else { show(app, id, cx) } }
            _ if a.starts_with("lay:") => { app.screens.shell.dock = Some(Dock::layout(&a[4..])); keep(app); }
            "popout" => app.kicad_popout(cx),
            "viewer" => { let key = page_key(app); app.screens.shell.viewer.insert(key); app.kicad_view(cx) }
            "classic" => app.local_press("editor-shell", "off", cx),
            "run-checks" => { open_panel(app, "checks", cx); super::mgmt_checks::run(app, cx) }
            _ => {}
        },
    }
    cx.notify();
}
/// The selection named in the message box, in front of what is typed there.
fn ask(app: &mut Backplane, window: &mut Window, cx: &mut Context<Backplane>) {
    let st = app.screens.shell.state();
    let names: Vec<String> = st["selection"].as_array().into_iter().flatten().filter_map(|i| [&i["ref"], &i["net"]].into_iter().filter_map(Value::as_str).find(|s| !s.is_empty()).map(str::to_string)).take(12).collect::<BTreeSet<_>>().into_iter().collect();
    show(app, "thread", cx);
    if !names.is_empty() { let now = app.input.read(cx).content.to_string(); let t = names.join(", "); if !now.starts_with(&t) { app.input.update(cx, |i, cx| i.set(format!("{t}: {now}"), cx)); } } // i18n-ok: an id or a number
    let h = app.input.read(cx).focus_handle(cx); window.focus(&h);
}
fn open_panel(app: &mut Backplane, id: &str, cx: &mut Context<Backplane>) { show(app, id, cx) }
fn select(app: &mut Backplane, refs: Vec<String>, nets: Vec<String>, cx: &mut Context<Backplane>) {
    let tid = super::attach::raw_id(app.data["thread"]["id"].as_str().unwrap_or("")).to_string();
    let _ = app.tx.try_send(Command::Rpc("editor.kicad.select".into(), Secret(json!({"thread": tid, "references": refs, "nets": nets, "zoom": true, "quick": true})), "xsel"));
    if let Some(p) = pane(app) { p.update(cx, |p, cx| p.from_bar(cx)); }
    cx.notify();
}
fn set_layer(app: &mut Backplane, id: &str, cx: &mut Context<Backplane>) { app.screens.shell.wish("active", json!(id)); tell(app, json!({"op": "layer", "layer": id})); back_to_canvas(app, cx); cx.notify(); }
fn set_visible(app: &mut Backplane, id: &str, only: bool, cx: &mut Context<Backplane>) {
    let st = app.screens.shell.state();
    let all: Vec<String> = st["layers"].as_array().into_iter().flatten().filter_map(|l| l[0].as_str().map(str::to_string)).collect();
    let now: BTreeSet<String> = st["visible"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_string)).collect();
    let next: Vec<String> = if only { if now.len() == 1 && now.contains(id) { all } else { vec![id.to_string()] } } else { all.into_iter().filter(|l| if l == id { !now.contains(l) } else { now.contains(l) }).collect() };
    app.screens.shell.wish("visible", json!(next)); tell(app, json!({"op": "visible", "layers": next})); back_to_canvas(app, cx); cx.notify();
}

/// Esc with nothing of Backplane's open: it is the canvas's (the tool put down, the selection dropped), never the page closed. False: not ours.
pub fn escape(app: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    if let_go(app) || app.screens.shell.menu.take().is_some() { cx.notify(); return true }
    if !app.screens.shell.kicad { return false }
    let k = kind(app, cx); tell(app, json!({"op": "act", "action": "common.Interactive.cancel", "frame": k}));
    if let Some(p) = pane(app) { p.update(cx, |p, cx| p.from_bar(cx)); }
    true
}
/// The docks are pressed with the mouse and the canvas is worked with keys: a press in them leaves the keyboard with KiCad, so R after picking a
/// part turns it. Only the thread and the search box take the keyboard.
fn back_to_canvas(app: &mut Backplane, cx: &mut Context<Backplane>) { if app.screens.shell.kicad { if let Some(p) = pane(app) { p.update(cx, |p, cx| p.from_bar(cx)); } } }
/// The hub would not open KiCad here unasked (`held`: another window has it): the page stays on the viewer until the person presses Edit.
pub fn refused(app: &mut Backplane, held: bool) {
    if !app.screens.shell.on { return }
    let k = page_key(app); app.screens.shell.viewer.insert(k);
    if held { let k = page_key(app); app.screens.shell.without(k, trs("KiCad has this design open in another window. Press KiCad to take it over.")); }
}
/// KiCad, opened here unasked, did not start: this page stays on the viewer, with `why` in the line under it, until the person presses Edit.
pub fn gave_up(app: &mut Backplane, why: String) { refused(app, false); let k = page_key(app); app.screens.shell.without(k, why); }
fn page_key(app: &Backplane) -> String { page_of(&app.data["thread"]) }
/// A thread's page as the interface remembers it.
pub fn page_of(t: &Value) -> String { format!("{}|{}", t["id"].as_str().unwrap_or(""), super::viewer::shown_key(&t["viewer"])) }
/// A Board or Schematic page without KiCad in it: the interface is KiCad's canvas, so KiCad is asked onto it with no Edit press (shown without
/// taking the keyboard). Not where the person chose Backplane's own viewer, and at most a few times where it does not come.
fn open_kicad(app: &mut Backplane, cx: &mut Context<Backplane>) {
    let v = &app.data["thread"]["viewer"]; let open = v["open"].as_str().unwrap_or("").to_string();
    if !matches!(open.as_str(), "board" | "schematic") || v["gerbers"] == true || app.data["thread"]["diff"].is_object() || app.screens.kicad_window.is_some() || super::viewer::shown_key(v).is_empty()
        || app.screens.rail_pending.is_some() || !crate::viewers::kicad_pane::can_embed(app.screens.attacher.target.as_ref().map(|t| t.addr.as_str()), &app.data["thread"]) { return }
    let key = page_key(app); let asked = key.clone(); let s = &mut app.screens.shell;
    if s.viewer.contains(&key) { return }
    let e = s.auto.entry(key).or_insert((Instant::now(), 0));
    if e.1 >= 3 || (e.1 > 0 && e.0.elapsed() < Duration::from_secs(4)) { return }
    *e = (Instant::now(), e.1 + 1);
    let me = cx.entity(); cx.defer(move |cx| me.update(cx, |this, cx| {
        // (still the page it was asked for, and the interface still on)
        if this.local.editor_shell && this.screens.rail_pending.is_none() && page_key(this) == asked { this.kicad_attach(&open, crate::viewers::kicad_pane::ShowBy::Automatic, None, cx); }
    }));
}

fn same_design(a: &str, b: &str) -> bool { let file_in = |dir: &str, f: &str| !dir.is_empty() && f.ends_with(".kicad_pro") && std::path::Path::new(f).parent() == Some(std::path::Path::new(dir)); a != b && (file_in(a, b) || file_in(b, a)) }
fn project_now(app: &Backplane, cx: &App) -> String { pane(app).map(|p| { let p = p.read(cx); if p.bound.is_empty() { p.project.clone() } else { p.bound.clone() } }).unwrap_or_default() }
/// The design KiCad shows where the interface is not drawn round it (a window of its own, a page taken out, tiles), "" for none: it needs its
/// own menus there, parked or not.
fn shown_aside(app: &Backplane, cx: &App) -> String {
    if app.screens.kicad_window.is_some() || app.screens.detach.out() || super::viewer::is_tiled(&app.data["thread"]["viewer"]) { project_now(app, cx) } else { String::new() }
}
/// What the hub is told of the design that was in the interface: nothing, that it is only out of sight (KiCad stays without its chrome there,
/// so coming back changes nothing), or that the interface is over and every design of this window gets KiCad's chrome back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lease { Keep, Park, OffAll }
impl Lease { pub fn op(self) -> Option<Value> { match self { Lease::Keep => None, Lease::Park => Some(json!({"op": "park"})), Lease::OffAll => Some(json!({"op": "off", "all": true})) } } }
/// `was` and `now`: whether the interface is chosen in the settings, and whether KiCad is in it. `plain`: the hub will not give it. `moved`:
/// another design is in it now. `aside`: the design is shown outside it (`shown_aside`, told on its own).
pub fn lease(was: (bool, bool), now: (bool, bool), plain: bool, moved: bool, aside: bool) -> Lease {
    if (was.0 && !now.0) || (was.1 && plain) { Lease::OffAll } else if was.1 && (!now.1 || moved) && !aside { Lease::Park } else { Lease::Keep }
}
/// Whether the editor in the interface keeps its own menus (`Shell.plain`): Backplane-eCAD (`own`) always does, a page with no editor in it
/// (`KicadPane::is_empty`, also `own`) has none to give, and the KiCad that comes after either is asked anew. Of a KiCad, what the hub said stands while it is there.
fn plain_in(kicad: bool, own: bool, was_own: bool, plain: bool) -> bool { own || (kicad && !was_own && plain) }
/// Whether KiCad is gone from the page it was last up on (`up_on`; `page`: the one open now, `design`: a page KiCad draws). One that is still
/// there in another window (`elsewhere`: popped out, or its page is) was not left by anyone: docked again it is there as it was.
fn gone(up_on: &str, page: &str, design: bool, elsewhere: bool) -> bool { design && !elsewhere && up_on == page }
/// Each frame, before the window is drawn (ui.rs): whether the interface is on, whether a design page is open, and KiCad told so.
pub fn frame(app: &mut Backplane, on: bool, page_up: bool, kicad: bool, cx: &mut Context<Backplane>) {
    let (native, empty) = pane(app).map_or((false, false), |p| { let p = p.read(cx); (p.is_native(), p.is_empty()) }); let own = kicad && (native || empty);
    let (studio, up) = (app.local.editor_shell, kicad && !own && on && page_up); let was = (app.screens.shell.studio, app.screens.shell.kicad);
    if !kicad { app.screens.shell.tries = 0; }
    let page = page_key(app); app.screens.shell.on_page(page);
    app.screens.shell.plain = plain_in(kicad, own, app.screens.shell.own, app.screens.shell.plain); app.screens.shell.own = own;
    app.screens.shell.studio = studio; app.screens.shell.on = on; app.screens.shell.page_up = on && page_up; app.screens.shell.kicad = up && !app.screens.shell.plain;
    #[cfg(target_os = "macos")]
    {
        crate::viewers::kicad_link::set_tool_idle(tool_idle(app));
        let coords = if app.screens.shell.kicad { crate::viewers::kicad_link::status_text().unwrap_or_default() } else { String::new() };
        if app.screens.shell.status_coords != coords { app.screens.shell.status_coords = coords; }
    }
    if let Some(p) = pane(app) { let (menu, others) = (app.screens.shell.menu.is_some(), app.screens.kicad_loan.is_some() || app.screens.kcomment.is_some()); p.update(cx, |p, cx| p.set_menu_open(menu, others, cx)); }
    if let Some(p) = pane(app) { let fit = app.screens.shell.kicad; if p.read(cx).fit != fit { p.update(cx, |p, cx| p.set_fit(fit, cx)); } }
    let project = if up { project_now(app, cx) } else { String::new() };
    // the pane says the design's folder until it knows its file: the same design, and what KiCad was told stands
    if same_design(&app.screens.shell.project, &project) { app.screens.shell.project = project.clone(); }
    let old = app.screens.shell.project.clone(); let moved = !project.is_empty() && !old.is_empty() && project != old;
    let aside = if studio && !up && !native { shown_aside(app, cx) } else { String::new() };
    let step = lease(was, (studio, up), app.screens.shell.plain, moved, !aside.is_empty() && (aside == old || same_design(&aside, &old)));
    if let Some(op) = step.op() {
        // (the setting turned off with KiCad out of sight: the last design here, or none; the hub goes by the window)
        let of = [&old, &app.screens.shell.left].into_iter().find(|p| !p.is_empty()).cloned().unwrap_or_default(); tell_of(app, &of, op);
    }
    if !aside.is_empty() && aside != app.screens.shell.aside { tell_of(app, &aside, json!({"op": "off"})); }
    app.screens.shell.aside = aside;
    if !old.is_empty() && (!up || moved) {
        let s = &mut app.screens.shell; s.live = false; s.left = std::mem::take(&mut s.project); s.tries = 0; s.plain = false; s.asked_at = None; s.menu = None; s.want = None; s.parts_asked = None;
    }
    if step == Lease::OffAll { app.screens.shell.left.clear(); }
    if step == Lease::Park && project.is_empty() {
        app.screens.shell.asked_at = Some(Instant::now());
        cx.spawn(async move |this, cx| { cx.background_executor().timer(LEASE_EVERY + Duration::from_millis(50)).await; let _ = this.update(cx, |_, cx| cx.notify()); }).detach();
    }
    let elsewhere = app.screens.kicad.is_some() && (app.screens.kicad_window.is_some() || app.screens.detach.out());
    if on {
        // KiCad was up on this page and left it by someone's act (opened as its own app, closed): it is not put back there unasked
        let k = page_key(app);
        let design = matches!(app.data["thread"]["viewer"]["open"].as_str(), Some("board" | "schematic" | "3d")) && app.data["thread"]["diff"].is_null();
        if elsewhere { app.screens.shell.left_at = None; }
        if kicad { if app.screens.shell.viewer.contains(&k) && app.screens.rail_pending.is_none() {
                // a page the person put on the viewer, and KiCad here from another page of the design: the viewer it is
                let me = cx.entity(); cx.defer(move |cx| me.update(cx, |this, cx| { if this.screens.shell.viewer.contains(&page_key(this)) { this.kicad_view(cx); } }));
            } else if own || app.screens.shell.live { app.screens.shell.auto.remove(&k); app.screens.shell.up_on = k; app.screens.shell.left_at = None; } }
        else if gone(&app.screens.shell.up_on, &k, design, elsewhere) {
            // (a page on its way to another one lets KiCad go a moment before it changes: only a page that stays was left by an act)
            if app.screens.rail_pending.is_some() { app.screens.shell.left_at = None; }
            else if app.screens.shell.left_at.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(1200) { app.screens.shell.viewer.insert(k); app.screens.shell.up_on.clear(); app.screens.shell.left_at = None; }
        } else if app.screens.shell.up_on != k { app.screens.shell.up_on.clear(); app.screens.shell.left_at = None; }
    }
    if on && !kicad && !elsewhere && app.screens.shell.left_at.is_none() { open_kicad(app, cx); }
    if project.is_empty() {
        // While Studio stays on with KiCad parked (3D, Files, Diff, another thread), renew the window's lease every LEASE_EVERY
        // so parked KiCads do not expire after 20 s and flash their native chrome back on.
        if studio && app.screens.shell.aside.is_empty() && !app.screens.shell.left.is_empty()
            && app.screens.shell.asked_at.is_none_or(|t| t.elapsed() >= LEASE_EVERY)
        {
            let parked = app.screens.shell.left.clone();
            app.screens.shell.asked_at = Some(Instant::now());
            tell_of(app, &parked, json!({"op": "park"}));
            cx.spawn(async move |this, cx| { cx.background_executor().timer(LEASE_EVERY + Duration::from_millis(50)).await; let _ = this.update(cx, |_, cx| cx.notify()); }).detach();
        }
        return
    }
    let light = app.light(); let s = &mut app.screens.shell;
    if s.project != project { if s.left != project && !same_design(&s.left, &project) { s.digest = s.digest_of(&project).unwrap_or_default(); s.parts.clear(); } s.project = project; s.asked_at = None; s.tries = 0; s.plain = false; }
    let board = if light { "light" } else if theme::style().studio_board { "studio" } else { "dark" }; if s.board != board { s.board = board; if s.live { s.asked_at = None; } }
    if !s.plain && s.asked_at.is_none_or(|t| t.elapsed() >= LEASE_EVERY) {
        s.asked_at = Some(Instant::now()); tell(app, json!({"op": "on", "colors": board}));
        cx.spawn(async move |this, cx| { cx.background_executor().timer(LEASE_EVERY + Duration::from_millis(50)).await; let _ = this.update(cx, |_, cx| cx.notify()); }).detach();
    }
    // the parts of the document on show, read again when it was edited (at most once in two seconds); not of what was kept from the last time here
    let st = app.screens.shell.state(); let k = st["kind"].as_str().unwrap_or("").to_string(); let e = st["edits"].as_u64().unwrap_or(0);
    let s = &mut app.screens.shell;
    if s.live && matches!(k.as_str(), "PCB" | "SCH") && s.parts.get(&k).is_none_or(|(at, _)| *at != e) && s.parts_asked.as_ref().is_none_or(|(_, _, t)| t.elapsed() > PARTS_WAIT) { // i18n-ok: an id or a number
        s.parts_asked = Some((k.clone(), e, Instant::now())); tell(app, json!({"op": "parts", "frame": k}));
    }
}
/// The parts of a big board take a while to read: they are asked for again only when the answer is not coming, never on top of a read under way.
const PARTS_WAIT: Duration = Duration::from_secs(60);
/// Whether an ok answer is to something the person did.
fn acted(r: &Value) -> bool { r["digest"].is_null() && r["parts"].is_null() }
/// How often a running tool is put down for one press: a route under way takes two Esc, and one more for a KiCad slow to do it.
const GOES: u8 = 3;
/// KiCad would not run an action because a tool of its own runs (the hub's `busy`): the go to ask it with next, once Esc has gone to the canvas.
/// None: it was asked often enough, or the person has asked for something else since.
fn next_go(asked: &mut Option<(String, String, u8)>, r: &Value) -> Option<u8> {
    let (a, _, n) = asked.as_mut()?; if r["action"] != a.as_str() || r["esc"] != true || *n >= GOES { return None }
    *n += 1; Some(*n)
}
/// Esc in the canvas of KiCad's editor `frame`: the one way a tool of its own is put down (its API refuses every action, cancel too, while one runs).
fn esc_in_canvas(app: &Backplane, frame: &str, cx: &App) {
    let w = pane(app).and_then(|p| p.read(cx).info["frames"].as_array().into_iter().flatten().find(|f| f["kind"] == frame).and_then(|f| f["xid"].as_u64()));
    if let Some(w) = w { crate::viewers::native_child::poke(w, 0xff1b, 0); }
}
/// The hub's answer to a `kicad.shell` request (kicad_reply).
pub fn replied(app: &mut Backplane, reply: &Value, cx: &mut Context<Backplane>) {
    let s = &mut app.screens.shell;
    if reply["ok"] != true {
        s.want = None;
        let why = crate::hub::rpc_error(reply);
        if s.use_native_menus(&why) { cx.notify(); return }
        // KiCad on its way into the pane: asked again soon, nothing to say to the person
        if !s.live {
            // (a KiCad that cannot, a hub that will not: KiCad keeps its own menus, and the reason is said once)
            let coming = why == "KiCad is not in this window";
            s.tries = s.tries.saturating_add(1);
            if !coming || s.tries > 100 { if !s.plain { s.plain = true; s.error = why; } cx.notify(); return }
            s.asked_at = Instant::now().checked_sub(LEASE_EVERY - Duration::from_millis(400)); let me = cx.entity(); cx.spawn(async move |_, cx| { cx.background_executor().timer(Duration::from_millis(450)).await; let _ = me.update(cx, |_, cx| cx.notify()); }).detach(); }
        else {
            s.error = why;
            if let Some((_, _, t)) = &mut s.parts_asked && let Some(at) = Instant::now().checked_sub(PARTS_WAIT - Duration::from_secs(5)) { *t = (*t).min(at); }
            cx.notify();
        }
        return
    }
    let r = &reply["result"];
    // an answer about a design no longer on show (the person went to another meanwhile) is not this one's
    if r["asked"].is_string() && r["asked"] != s.project.as_str() { return }
    if r["status"] == "busy" {
        let (a, frame) = (r["action"].clone(), r["frame"].as_str().unwrap_or("").to_string());
        if a == "common.Interactive.cancel" { esc_in_canvas(app, &frame, cx); return }
        match next_go(&mut s.asked, r) {
            Some(n) => { esc_in_canvas(app, &frame, cx); tell(app, json!({"op": "act", "action": a, "frame": frame, "again": n})); }
            None if s.asked.as_ref().is_some_and(|x| a == x.0.as_str()) => { s.error = r["why"].as_str().unwrap_or("").to_string(); cx.notify(); }
            None => {}
        }
        return
    }
    // something ran: what did not before it is no longer the last word (the lease and the parts are the interface's own, not an act)
    if !s.error.is_empty() && acted(r) { s.error.clear(); cx.notify(); }
    if let Some(d) = r["digest"].as_str() { if s.digest != d { s.parts.clear(); } s.digest = d.to_string(); s.digests.insert(s.project.clone(), d.to_string()); s.live = true; s.tries = 0; s.plain = false; if r["state"].is_object() { s.infos.entry(format!("kicad.shell.{d}")).or_insert(r["state"].clone()); } cx.notify(); }
    if r["parts"].is_array() { let k = r["kind"].as_str().unwrap_or("").to_string(); let e = s.parts_asked.take().map_or(0, |a| a.1); s.parts.insert(k, (e, Outline::of(r))); cx.notify(); }
}

/// A document's parts by group and its nets, sorted once when they are read.
#[derive(Default)]
pub struct Outline { groups: Vec<(&'static str, &'static str, Vec<(String, String)>)>, nets: Vec<String>, parts: usize, zones: usize }
impl Outline {
    fn of(r: &Value) -> std::rc::Rc<Outline> {
        let mut by: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new(); let mut seen = BTreeSet::new();
        for p in r["parts"].as_array().into_iter().flatten() {
            let (r, v) = (p["ref"].as_str().unwrap_or("").to_string(), p["value"].as_str().unwrap_or("").to_string());
            if seen.insert(r.clone()) { by.entry(group_of(&r)).or_default().push((r, v)); }
        }
        let groups = GROUPS.iter().filter_map(|(n, i)| { let mut v = by.remove(n)?; v.sort_by_key(|(r, _)| ref_key(r)); Some((*n, *i, v)) }).collect();
        std::rc::Rc::new(Outline { groups, nets: r["nets"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect(), parts: seen.len(), zones: r["zones"].as_array().map_or(0, Vec::len) })
    }
}

// Drawing -----------------------------------------------------------------------------------------------------------------------

/// A bevelled button: icon, words, hotkey in its tip. `on`: it is in force.
pub(super) fn button(cx: &mut Context<Backplane>, l: &Look, id: &str, icon: Option<&'static str>, label: &str, tip: &str, key: &str, on: bool, act: &str) -> Stateful<Div> {
    let (idc, actc) = (id.to_string(), act.to_string());
    l.key(with_rect(div().id(SharedString::from(format!("shell-{id}"))), move || format!("shell:{idc}")), on).flex_none().h(l.h(26.)).px(px(if label.is_empty() { 5. } else { 9. })).flex().items_center().gap(px(6.)).cursor_pointer().tooltip(crate::keys::tip(if tip.is_empty() { label } else { tip }, key, l.light))
        .children(icon.map(|i| l.ic(i, 14., l.icon(if on { kit::Key::On } else { kit::Key::Plain }, if on { "accent" } else { "text" })))).when(!label.is_empty(), |d| d.child(one_line(trs(label))))
        .on_click(cx.listener(move |this, _, w, cx| press(this, &actc, w, cx)))
}
/// A bare icon in a bar.
fn glyph(cx: &mut Context<Backplane>, l: &Look, id: &str, icon: &'static str, tip: &str, key: &str, act: &str) -> Stateful<Div> {
    let (idc, actc) = (id.to_string(), act.to_string());
    with_rect(div().id(SharedString::from(format!("shell-{id}"))), move || format!("shell:{idc}")).flex_none().size(l.h(26.)).flex().items_center().justify_center().rounded(l.r(2.)).cursor_pointer().hover(|s| s.bg(l.c("raise")))
        .tooltip(crate::keys::tip(tip, key, l.light)).child(l.ic(icon, 15., "dim")).on_click(cx.listener(move |this, _, w, cx| press(this, &actc, w, cx)))
}
/// A tab: the one on show is lit, with the accent along its top, and runs into the panel under it.
fn tab(l: &Look, id: String, icon: &'static str, label: String, on: bool, first: bool) -> Stateful<Div> {
    if let Some(c) = l.tab(on, first) {
        let ink = c.icon.unwrap_or(if on { "accent" } else { "faint" }); // i18n-ok: colours
        let d = with_rect(div().id(SharedString::from(format!("shell-{id}"))), { let id = id.clone(); move || format!("shell:{id}") }).map(theme::heads).h_full().px(px(10.)).flex().flex_shrink().min_w_0().items_center().gap(px(6.)).cursor_pointer();
        return l.wear(d, c).when(!icon.is_empty(), |d| d.child(div().relative().flex_none().child(l.ic(icon, 13., ink)))).when(!label.is_empty(), |d| d.child(one_line(label).relative()))
    }
    let t = l.st().fine;
    with_rect(div().id(SharedString::from(format!("shell-{id}"))), { let id = id.clone(); move || format!("shell:{id}") }).map(theme::heads).relative().h_full().px(px(10.)).flex().flex_shrink().min_w_0().items_center().gap(px(6.)).cursor_pointer()
        .when(on && l.st().underline, |d| d.child(div().absolute().left_0().right_0().bottom_0().h(px(2.)).bg(l.c("accent"))))
        .when(!on && t.tab_part > 0., |d| d.child(div().absolute().right_0().top(relative(0.28)).bottom(relative(0.28)).w(px(1.)).bg(l.c("line").opacity(t.tab_part.min(1.)))))
        .when(on && !l.st().underline, |d| {
            let (r, low) = (px(t.tab_round), t.tab_foot > 0.5);
            let top_in = if t.tab_round > 0. || low { px(1.) } else { px(0.) };
            let left_in = if first { px(0.) } else { px(1.) };
            let line = div().absolute().left(left_in + px(t.tab_inset)).right(px(1. + t.tab_inset)).h(px(t.tab_line)).bg(l.c("accent"));
            let glow = (t.tab_glow > 0.).then(|| {
                let a = l.c("accent");
                let alpha = (t.tab_glow * if l.light { 0.65 } else { 1. }).clamp(0., 1.);
                let wash = linear_gradient(if low { 0. } else { 180. }, linear_color_stop(a.opacity(alpha), 0.), linear_color_stop(a.opacity(0.), 0.85));
                div().absolute().top(top_in).left(left_in).right(px(1.)).bottom_0().rounded_t(r).bg(wash)
            });
            d.child(div().absolute().inset_0().rounded_t(r).bg(l.seam())
                .child(div().absolute().top(top_in).left(left_in).right(px(1.)).bottom_0().rounded_t(r).bg(l.grad(l.lit("panel", t.tab_top), l.lit(theme::ground(), t.tab_low))))
                .children(glow)
                .when(t.tab_line > 0., |d| d.child(if low { line.bottom_0() } else { line.top_0() })))
        })
        .text_color(l.c(if on { "text" } else { "dim" })).when(!on, |d| d.hover(|s| s.bg(l.shade("panel", 0.045)).text_color(l.c("text"))))
        .when(on, |d| d.font_weight(FontWeight::SEMIBOLD)).when(!icon.is_empty(), |d| d.child(l.ic(icon, 13., if on { "accent" } else { "faint" })))
        .when(!label.is_empty(), |d| d.child(if on && !l.light {
            div().relative().min_w_0()
                .child(one_line(label.clone()).absolute().top(px(1.)).left(px(0.)).w_full().text_color(hsla(0., 0., 0., 0.78)))
                .child(one_line(label).relative())
        } else {
            one_line(label).relative()
        }))
}
/// A small button in a row of tabs, there while the mouse is over the panel.
fn mini(l: &Look, id: String, icon: &'static str, tip: &str, of: &SharedString) -> Stateful<Div> {
    with_rect(div().id(SharedString::from(format!("shell-{id}"))), { let id = id.clone(); move || format!("shell:{id}") }).flex_none().size(l.h(20.)).flex().items_center().justify_center().rounded(l.r(2.)).cursor_pointer().invisible().group_hover(of.clone(), |s| s.visible()).hover(|s| s.bg(l.shade("panel", 0.12)))
        .tooltip(crate::keys::tip(tip, "", l.light)).child(l.ic(icon, 12., "dim"))
}

/// Whether macOS draws the window's three buttons over the top of our content (main.rs main_window_options): not in full screen, which has none.
pub fn lights(window: &Window) -> bool { cfg!(target_os = "macos") && !window.is_fullscreen() }
/// The room for them at the left of a bar, before its own padding. They end 66 px from the edge, or 72 where the system draws them wider.
pub const LIGHTS: f32 = 72.;
/// Empty room in the top bar that is the window's to move by, and to zoom by a double click, as a title bar is. On macOS AppKit moves the window
/// itself from the title bar's height at the top; Linux and Windows have their own title bar over ours, and it stays as it was.
pub fn drags<E: StatefulInteractiveElement>(d: E) -> E {
    if !cfg!(target_os = "macos") { return d }
    d.window_control_area(WindowControlArea::Drag).on_click(|e, window, _| if e.click_count() == 2 { window.titlebar_double_click() })
}
/// Concentric corner radius and right-edge gap for a top-bar icon button sitting inside a curved macOS window corner (`R_outer = 16 px`).
/// Matching the right gap to the vertical inset keeps the hover background's arc equidistant from the window bezel (`R_inner = R_outer - inset`).
const MAC_WINDOW_RADIUS: f32 = 16.;
const WIN_WINDOW_RADIUS: f32 = 8.;
fn corner_glyph_metrics(bar_h: f32, btn_h: f32, base_r: f32) -> (f32, f32) {
    let gap = ((bar_h - btn_h) * 0.5).max(0.);
    let radius = (MAC_WINDOW_RADIUS - gap).max(base_r).min(btn_h * 0.5);
    (radius, gap)
}
/// Outer bottom corner radius of the OS window frame (`0` in fullscreen or on square-cornered platforms).
fn window_corner_radius(window: &Window) -> f32 {
    if window.is_fullscreen() { return 0. }
    if cfg!(target_os = "macos") { MAC_WINDOW_RADIUS }
    else if cfg!(target_os = "windows") { WIN_WINDOW_RADIUS }
    else { 0. }
}
/// Concentric `(bottom_left, bottom_right)` corner radii for a docked surface `rect` inside `dock_area`,
/// inset by `inset` px from an OS window bezel of radius `outer_r`. Only outer bottom corners curve; interior corners stay square.
fn dock_bottom_radii(rect: R, dock_area: R, outer_r: f32, inset: f32) -> (f32, f32) {
    let r = if outer_r <= 0. { 0. } else { (outer_r - inset).max(0.) };
    if r <= 0. || (rect.y + rect.h - (dock_area.y + dock_area.h)).abs() > 1.5 { return (0., 0.) }
    let bl = if (rect.x - dock_area.x).abs() <= 1.5 { r } else { 0. };
    let br = if (rect.x + rect.w - (dock_area.x + dock_area.w)).abs() <= 1.5 { r } else { 0. };
    (bl, br)
}
/// Sentinel `shell.menu` value for the overflow "⋯" menu when narrow windows fold trailing top-level menus.
const OVERFLOW_MENU: usize = usize::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TopFit { menus: usize, title: bool, crew: bool, palette_well: bool, wide: bool }

/// Width-driven density for `shell-top` (`w` in unscaled px after macOS traffic-light inset).
fn top_bar_fit(w: f32, menu_count: usize) -> TopFit {
    let wide = w >= 1250.;
    let palette_well = w >= 1060.;
    let crew = w >= 860.;
    let title = w >= 720.;
    let fixed = 40. + 26. + 26. + 8. + if palette_well { 252. } else { 30. } + if crew { 150. } else { 0. } + 40. + if wide { 30. } else { 0. } + if title { 90. } else { 12. };
    let budget = (w - fixed).max(0.);
    let menus = if (menu_count as f32) * 52. <= budget {
        menu_count
    } else {
        (((budget - 34.).max(0.) / 52.).floor() as usize).min(menu_count.saturating_sub(1))
    };
    TopFit { menus, title, crew, palette_well, wide }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ToolsFit { compact: bool, compact_design: bool, design_max_w: f32, show_seps: bool }

/// Width-driven density for `shell-tools` (`w` in unscaled px).
fn tools_bar_fit(w: f32, has_page: bool, page_count: usize) -> ToolsFit {
    let compact = if has_page { w < 1120. } else { w < (540. + (page_count as f32) * 88.).min(1180.) };
    let compact_design = w < 480.;
    let design_max_w = if !compact { 260. } else if w >= 600. { 150. } else { 90. };
    let show_seps = w >= 500.;
    ToolsFit { compact, compact_design, design_max_w, show_seps }
}

/// Along the top of the window: the menus, the design's pages, the command bar. `inset`: room for the window's buttons (LIGHTS), or 0.
pub fn top(app: &mut Backplane, inset: f32, connected: bool, waiting: bool, top_crew: Option<AnyElement>, window: &mut Window, cx: &mut Context<Backplane>) -> AnyElement {
    let l = Look::of(app.light()); let k = kind(app, cx);
    let vw = f32::from(window.viewport_size().width);
    app.screens.shell.vw = vw;
    let w = (vw - inset).max(0.) / crate::scale::s();
    let all_menus = menus(&k);
    let fit = top_bar_fit(w, all_menus.len());
    app.screens.shell.menu_shown = fit.menus;
    let dot_tok = if waiting { "accent" } else if connected { "ok" } else { "bad" };
    let conn_tip = if waiting { crate::i18n::t("gpui.startup.hub") } else if connected { trs("Connected") } else { trs("Not connected") };
    let mut row = crate::ui::over_window(div().id("shell-top").occlude(), cx).flex_none().h(l.h(34.)).w_full().overflow_hidden().flex().items_center().bg(l.bar()).map(theme::heads).child(crate::art::probe("shell:top"))
        .when(inset > 0., |d| d.child(drags(div().id("shell-lights")).flex_none().h_full().w(px(inset))))
        .child(div().id("shell-mark").flex_none().h_full().px(px(10.)).flex().items_center().cursor_pointer()
            .tooltip(crate::keys::tip_raw(&conn_tip, "", l.light))
            .child(div().relative().size(px(20.)).child(crate::appicon::mini_logo(crate::appicon::resolve_for(&app.local), 20., "shell-logo"))
                .child(div().absolute().right(px(-2.)).bottom(px(-1.)).size(px(6.)).rounded_full().bg(l.c(dot_tok))))
            .on_click(cx.listener(|this, _, w, cx| press(this, "ui:splash", w, cx))));
    let titles = app.screens.shell.titles.clone();
    for (i, (name, _)) in all_menus.iter().take(fit.menus).enumerate() {
        let name = *name;
        let on = app.screens.shell.menu == Some(i); let t = titles.clone();
        row = row.child(with_rect(div().id(SharedString::from(format!("shell-menu-{i}"))), move || format!("shell:menu:{name}")).relative().flex_none().h_full().px(px(8.)).flex().items_center().cursor_pointer()
            .when(on, |d| d.bg(l.row())).hover(|s| s.bg(l.c("raise"))).child(trs(name))
            .child(canvas(move |b, _, _| { t.borrow_mut().insert(i, b); }, |_, _, _, _| {}).absolute().inset_0())
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| { cx.stop_propagation(); let m = &mut this.screens.shell.menu; *m = if *m == Some(i) { None } else { Some(i) }; cx.notify(); }))
            .on_mouse_move(cx.listener(move |this, _, _, cx| if this.screens.shell.menu.is_some_and(|m| m != i) { this.screens.shell.menu = Some(i); cx.notify(); })));
    }
    if fit.menus < all_menus.len() {
        let on = app.screens.shell.menu.is_some_and(|m| m == OVERFLOW_MENU || m >= fit.menus);
        let t = titles.clone();
        row = row.child(with_rect(div().id("shell-menu-more"), || "shell:menu:more".into()).relative().flex_none().h_full().px(px(8.)).flex().items_center().cursor_pointer()
            .tooltip(crate::keys::tip("More", "", l.light))
            .when(on, |d| d.bg(l.row())).hover(|s| s.bg(l.c("raise"))).child("⋯") // i18n-ok: ellipsis glyph
            .child(canvas(move |b, _, _| { t.borrow_mut().insert(OVERFLOW_MENU, b); }, |_, _, _, _| {}).absolute().inset_0())
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| { cx.stop_propagation(); let m = &mut this.screens.shell.menu; *m = if *m == Some(OVERFLOW_MENU) { None } else { Some(OVERFLOW_MENU) }; cx.notify(); }))
            .on_mouse_move(cx.listener(move |this, _, _, cx| if this.screens.shell.menu.is_some_and(|m| m != OVERFLOW_MENU && m < fit.menus) { this.screens.shell.menu = Some(OVERFLOW_MENU); cx.notify(); })));
    }
    if let Some((short, full)) = app.screens.elsewhere.clone() {
        row = row.child(div().id("shell-elsewhere").flex_none().ml(px(6.)).flex().items_center().gap(px(3.)).px(px(5.)).py(px(1.)).rounded(l.r(2.)).border_1().border_color(l.c("accent")).text_size(tpx(11.)).text_color(l.c("accent"))
            .tooltip(crate::keys::tip_raw(&tf("gpui.b.window.on.machine", &[("machine", full.into())]), "", l.light)).child(l.ic("link", 11., "accent")).child(tf("gpui.b.on.machine", &[("machine", short.into())])));
    }
    // the design's name in the middle of what is left
    let name = shown_name(app);
    let pages = drags(div().id("shell-title")).flex_1().min_w_0().overflow_hidden().h_full().px(px(6.)).flex().items_center().justify_center().text_color(l.c("faint"))
        .when(fit.title, |d| d.child(one_line(if name.is_empty() { "Backplane".into() } else { name }))); // i18n-ok: app name
    let corner = (inset > 0.).then(|| corner_glyph_metrics(f32::from(l.h(34.)), f32::from(l.h(26.)), f32::from(l.r(2.))));
    let streamer: Option<AnyElement> = match app.screens.streamer.why.clone() {
        Some(why) => Some(with_rect(div().id("shell-streamer-on"), || "ui:Streamer mode".into()).flex_none().mr(px(4.)).flex().items_center().gap(px(5.)).px(px(7.)).h(l.h(22.)).rounded(l.r(2.)).bg(l.c("warn").opacity(0.12)).border_1().border_color(l.c("warn")).text_size(tpx(11.)).text_color(l.c("warn")).cursor_pointer() // i18n-ok: ui: id
            .tooltip(crate::keys::tip("Streamer mode: emails, paths, machine names and codes are hidden. Click to turn it off.", &crate::keys::hint(&app.local, "streamer"), l.light))
            .on_click(cx.listener(|this, _, _, cx| this.streamer_toggle(cx)))
            .child(l.ic("radio", 11., "warn")).child(if why.is_empty() { trs("Streamer mode") } else { format!("{} · {}", trs("Streamer mode"), trs(&why)) }).into_any_element()),
        None if fit.wide => Some(with_rect(div().id("shell-streamer-off"), || "ui:Streamer mode".into()).flex_none().size(l.h(26.)).flex().items_center().justify_center().rounded(l.r(2.)).cursor_pointer().hover(|s| s.bg(l.c("raise"))) // i18n-ok: ui: id
            .tooltip(crate::keys::tip("Streamer mode: hide emails, paths and machine names", &crate::keys::hint(&app.local, "streamer"), l.light))
            .on_click(cx.listener(|this, _, _, cx| this.streamer_toggle(cx))).child(l.ic("radio", 14., "dim")).into_any_element()),
        None => None,
    };
    let focus_btn = super::focus::top_button(app, cx, l.light);
    let improve = glyph(cx, &l, "improve", "improve", "Improvements", "", "ui:none").on_click(cx.listener(|this, _, _, cx| super::improvements::toggle(this, cx))) // i18n-ok: drawn through trs
        .when_some(corner, |d, (r, _)| d.rounded(px(r)).mr(px(2.)));
    let settings_key = crate::keys::hint(&app.local, "settings");
    let settings = glyph(cx, &l, "settings", "settings", "Settings", &settings_key, "ui:settings") // i18n-ok: drawn through trs
        .when_some(corner, |d, (r, _)| d.rounded(px(r)));
    let palette_key = crate::keys::hint(&app.local, "palette");
    let palette: AnyElement = if fit.palette_well {
        l.well(with_rect(div().id("shell-palette"), || "shell:palette".into())).flex_none().w(tpx(if fit.wide { 240. } else { 190. })).h(l.h(24.)).mx(px(6.)).px(px(8.)).flex().items_center().gap(px(6.)).text_color(l.c("faint")).cursor_pointer()
            .hover(|s| s.bg(l.shade("view", 0.04))).child(l.ic("search", 13., "faint")).child(one_line(trs("Jump or run a command"))).child(div().flex_1())
            .when(fit.wide, |d| d.child(div().flex_none().text_size(tpx(11.)).child(palette_key))).on_click(cx.listener(|this, _, w, cx| press(this, "ui:palette", w, cx))).into_any_element()
    } else {
        glyph(cx, &l, "palette", "search", "Jump or run a command", &palette_key, "ui:palette").mx(px(2.)).into_any_element() // i18n-ok: drawn through trs
    };
    let right_gap = corner.map_or(6., |(_, g)| g);
    row.child(pages)
        .when(fit.crew, |d| d.children(top_crew.map(|c| div().flex_none().mr(px(4.)).child(c))))
        .children(focus_btn.map(|f| div().flex_none().mr(px(4.)).child(f)))
        .children(streamer)
        .child(palette)
        .child(improve)
        .child(settings).child(div().w(px(right_gap))).into_any_element()
}
/// The open menu, over everything (the last thing drawn at the window's root).
pub fn menu(app: &mut Backplane, window: &mut Window, cx: &mut Context<Backplane>) -> Option<AnyElement> {
    let i = app.screens.shell.menu?; let l = Look::of(app.light()); let k = kind(app, cx);
    let all_menus = menus(&k);
    let at = {
        let titles = app.screens.shell.titles.borrow();
        titles.get(&i).or_else(|| titles.get(&OVERFLOW_MENU)).copied()
    }?;
    let left = at.origin.x.min((window.viewport_size().width - tpx(254.)).max(px(4.)));
    let mut list = with_rect(div().id("shell-menu-list"), || "shell:menu-list".into()).absolute().left(left).top(at.origin.y + at.size.height).min_w(tpx(250.)).max_h(window.viewport_size().height - at.size.height - px(20.)).overflow_y_scroll().py(px(5.)).px(px(1.)).occlude().shadow_lg().flex().flex_col();
    list = l.boxed(list, l.c("panel"), l.rim()).absolute().map(theme::heads);
    if i == OVERFLOW_MENU {
        for (idx, (name, _)) in all_menus.into_iter().enumerate().skip(app.screens.shell.menu_shown) {
            list = list.child(with_rect(div().id(("shell-mi-more", idx)), move || format!("shell:more:{name}")).h(l.h(26.)).px(px(10.)).flex().items_center().gap(px(8.)).cursor_pointer().hover(|s| s.bg(l.c("accent").opacity(0.32)))
                .child(div().flex_1().child(trs(name))).child(l.ic("chevron-right", 12., "faint"))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.screens.shell.menu = Some(idx); cx.notify(); })));
        }
    } else {
        let (_, rows) = all_menus.into_iter().nth(i)?;
        for (n, (label, key, act)) in rows.into_iter().enumerate() {
            if label == "-" { list = list.child(div().h(px(1.)).my(px(4.)).mx(px(8.)).bg(l.c("line"))); continue }
            let on = act.strip_prefix("ui:dock:").is_some_and(|id| if id == "terminal" && !app.screens.shell.page_up { app.screens.term.open } else { on_show(app, id) });
            let shown_key = if act == "ui:settings" { crate::keys::hint(&app.local, "settings") } else { key.to_string() };
            list = list.child(with_rect(div().id(("shell-mi", n)), move || format!("shell:item:{act}")).h(l.h(26.)).px(px(10.)).flex().items_center().gap(px(8.)).cursor_pointer().hover(|s| s.bg(l.c("accent").opacity(0.32)))
                .child(div().w(px(14.)).children(on.then(|| l.ic("check", 12., "accent")))).child(div().flex_1().child(trs(label))).when(!shown_key.is_empty(), |d| d.child(div().text_size(tpx(11.)).text_color(l.c("faint")).child(shown_key)))
                .on_click(cx.listener(move |this, _, w, cx| press(this, act, w, cx))));
        }
    }
    Some(div().absolute().inset_0().child(div().id("shell-menu-off").absolute().left_0().right_0().bottom_0().top(at.origin.y + at.size.height)
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| { this.screens.shell.menu = None; cx.notify(); })).on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| { this.screens.shell.menu = None; cx.notify(); }))).child(list).into_any_element())
}

// The canvas's right-click menu --------------------------------------------------------------------------------------------------

/// The canvas's menu among the window's right-click menus (ctxmenu.rs `Menu::probe`): its entries are acts of `press`, so it is drawn and answered
/// here. Its keys, Esc and a press outside are ctxmenu's as ever.
pub const CANVAS: &str = "canvas";
/// Its last entry: KiCad's own menu, for all that this one has not got.
pub const KICAD_MENU: &str = "kicad:native-menu";
/// An entry with this note has a line over it.
const LINE: &str = "-";
const ON_SELECTION: &[Row] = &[("Properties…", "E", "pcb:pcbnew.InteractiveEdit.properties"), ("Properties…", "E", "sch:eeschema.InteractiveEdit.properties"), ("Move", "M", "pcb:pcbnew.InteractiveMove.move"), ("Move", "M", "sch:eeschema.InteractiveMove.move"), ("Rotate", "R", "pcb:pcbnew.InteractiveEdit.rotateCcw"), ("Rotate", "R", "sch:eeschema.InteractiveEdit.rotateCCW"), ("Flip", "F", "pcb:pcbnew.InteractiveEdit.flip"), ("Lock / Unlock", "L", "pcb:pcbnew.EditorControl.toggleLock"), ("Lock / Unlock", "Ctrl+Shift+L", "sch:eeschema.InteractiveEdit.toggleLock"), ("Duplicate", "Ctrl+D", "k:common.Interactive.duplicate"), ("Delete", "Del", "k:common.Interactive.delete"), ("-", "", ""), ("Ask Agent about selection", "", "ui:ask"), ("-", "", ""), ("KiCad menu…", "", KICAD_MENU)]; // i18n-ok: drawn through trs
const ON_NOTHING: &[Row] = &[("Route a track", "X", "pcb:pcbnew.InteractiveRouter.SingleTrack"), ("Place via", "Ctrl+Shift+X", "pcb:pcbnew.InteractiveDrawing.via"), ("Draw zone", "", "pcb:pcbnew.InteractiveDrawing.zone"), ("Measure", "", "pcb:common.Interactive.measureTool"), ("Refill zones", "B", "pcb:pcbnew.ZoneFiller.zoneFillAll"), ("Draw wire", "W", "sch:eeschema.InteractiveDrawingLineWireBus.drawWires"), ("Add symbol", "A", "sch:eeschema.InteractiveDrawing.placeSymbol"), ("Net label", "L", "sch:eeschema.InteractiveDrawing.placeLabel"), ("-", "", ""), ("Fit to window", "Home", "k:common.Control.zoomFitScreen"), ("Toggle grid", "", "k:common.Control.toggleGrid"), ("-", "", ""), ("KiCad menu…", "", KICAD_MENU)]; // i18n-ok: drawn through trs
/// Whether the tool KiCad names is the one that runs when no other does (the hub's shellui.rs has the same).
fn idle(tool: &str) -> bool { tool.is_empty() || tool.ends_with("InteractiveSelection") || tool.ends_with("PointEditor") || tool == "pcbnew.Plan" }
/// Whether a right click on the canvas is Backplane's to answer: with a tool running (a route, a move) it is that tool's.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn tool_idle(app: &Backplane) -> bool { app.screens.shell.kicad && idle(app.screens.shell.state()["tool"].as_str().unwrap_or("")) }
/// The menu in editor `kind`: each entry's `action` is an act, its `value` the hotkey, its `note` LINE where a line goes over it.
fn canvas_items(kind: &str, selected: bool) -> Vec<Item> {
    let (mut out, mut line) = (Vec::new(), false);
    for r in if selected { ON_SELECTION } else { ON_NOTHING } {
        if r.0 == "-" { line = !out.is_empty(); continue }
        if r.2 != KICAD_MENU && !runs_in(r.2, kind) { continue }
        out.push(Item { note: if std::mem::take(&mut line) { LINE.into() } else { String::new() }, ..super::ctxmenu::item(r.0, r.2, r.1, false) });
    }
    out
}
/// What a right click on the canvas offers now.
pub fn canvas_menu(app: &Backplane, cx: &App) -> Vec<Item> {
    // (the other editor's selection, until the one just gone to has said its own, is not what is under the pointer)
    let k = kind(app, cx); let st = app.screens.shell.state(); canvas_items(&k, st["kind"] == k.as_str() && st["selected"].as_u64().unwrap_or(0) > 0)
}
/// A right click on the canvas at `at` of the window, for whoever hears it there (`tool_idle` says whether it is ours).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn open_canvas_menu(app: &mut Backplane, at: Point<Pixels>, cx: &mut Context<Backplane>) {
    if !app.screens.shell.kicad { return }
    let items = canvas_menu(app, cx); app.screens.shell.menu = None; app.ctx_open(at, items, cx);
    crate::art::forget_probes("canvas:"); if let Some(m) = app.screens.ctx.as_mut() { m.probe = CANVAS; }
}
/// "KiCad menu…": KiCad's own menu, where the right click was (`at`).
fn native_menu(app: &mut Backplane, _at: Point<Pixels>, cx: &mut Context<Backplane>) {
    #[cfg(target_os = "macos")]
    if crate::viewers::kicad_link::replay_context_click() { return }
    back_to_canvas(app, cx);
}
fn canvas_pick(app: &mut Backplane, i: usize, window: &mut Window, cx: &mut Context<Backplane>) {
    let Some((at, act)) = app.screens.ctx.as_ref().filter(|m| m.probe == CANVAS).and_then(|m| Some((m.at, m.items.get(i)?.action.clone()))) else { return };
    app.ctx_close(cx); if act == KICAD_MENU { native_menu(app, at, cx) } else { press(app, &act, window, cx) }
}
/// Enter in an open menu (ui.rs, before ctxmenu's own): true when it is the canvas's.
pub fn canvas_enter(app: &mut Backplane, window: &mut Window, cx: &mut Context<Backplane>) -> bool {
    let Some(cur) = app.screens.ctx.as_ref().filter(|m| m.probe == CANVAS).map(|m| m.cur) else { return false };
    if let Some(i) = cur { canvas_pick(app, i, window, cx); } true
}
/// The open canvas menu, over everything (ui.rs, in the place of ctxmenu's `render`): in the look of the menus along the top.
pub fn canvas_list(cx: &mut Context<Backplane>, window: &Window, light: bool, m: &Menu) -> AnyElement {
    let l = Look::of(light);
    let list = with_rect(div().id("canvas-menu").track_scroll(&m.scroll), || "canvas:menu".into()).min_w(tpx(220.)).max_h((window.viewport_size().height - px(8.)).max(px(64.))).overflow_y_scroll().py(px(5.)).px(px(1.)).occlude().shadow_lg().flex().flex_col();
    let mut list = l.boxed(list, l.c("panel"), l.rim()).map(theme::heads).text_size(tpx(13.));
    for (i, it) in m.items.iter().enumerate() {
        // (one child for each entry, its line in it: the list scrolls to the highlighted one by number)
        let (act, key) = (it.action.clone(), it.value.clone());
        list = list.child(div().flex_none().flex().flex_col().when(it.note == LINE, |d| d.child(div().h(px(1.)).my(px(4.)).mx(px(8.)).bg(l.c("line")))).child(
            with_rect(div().id(("canvas-mi", i)), move || format!("canvas:{act}")).h(l.h(26.)).px(px(12.)).flex().items_center().gap(px(16.)).cursor_pointer().when(m.cur == Some(i), |d| d.bg(l.c("accent").opacity(0.32)))
                .child(div().flex_1().whitespace_nowrap().child(trs(&it.label))).when(!key.is_empty(), |d| d.child(div().flex_none().text_size(tpx(11.)).text_color(l.c("faint")).child(key)))
                .on_hover(cx.listener(move |this, over: &bool, _, cx| if let Some(m) = this.screens.ctx.as_mut() { let to = if *over { Some(i) } else if m.cur == Some(i) { None } else { m.cur }; if to != m.cur { m.cur = to; cx.notify(); } }))
                .on_click(cx.listener(move |this, _, w, cx| canvas_pick(this, i, w, cx)))));
    }
    div().absolute().inset_0().child(div().id("canvas-menu-off").absolute().inset_0()
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| { cx.stop_propagation(); this.ctx_close(cx); })).on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| { cx.stop_propagation(); this.ctx_close(cx); })))
        .child(anchored().position(m.at).child(list)).into_any_element()
}

/// The title and the project button name the same project on every page.
fn shown_name(app: &Backplane) -> String {
    let page = app.project_page.as_deref().and_then(|id| super::projects::find(&app.data, id));
    let thread = &app.data["thread"];
    let name = project_label(page, thread, &app.screens.shell.project);
    if name.is_empty() { crate::string(thread, "title") } else { crate::streamer::project_shown(&name) }
}

fn project_label(page: Option<&Value>, thread: &Value, bound: &str) -> String {
    let project = page.unwrap_or(&thread["project"]);
    if let Some(title) = project["title"].as_str().filter(|t| !t.is_empty()) {
        return title.to_owned();
    }
    // Older hubs may omit the project title. A 3D key can end in an empty
    // file component, in which case project_of returns the parent folder.
    let viewer = &thread["viewer"];
    let source = viewer["identity"]["source"]["name"].as_str().unwrap_or("");
    let shown = if !bound.is_empty() { bound.to_owned() }
        else if !source.is_empty() && matches!(viewer["open"].as_str(), Some("board" | "schematic" | "3d")) { source.to_owned() }
        else { crate::viewers::kicad_pane::project_of(&super::viewer::shown_key(viewer)).unwrap_or_default() };
    std::path::Path::new(&shown).file_stem().map(|s| s.to_string_lossy().replace('_', " ")).unwrap_or_default()
}
/// Under the menus: what is done to the whole design (and, when no viewer page is open yet, one-click openers for the thread/project's pages).
pub fn tools(app: &mut Backplane, has_page: bool, cx: &mut Context<Backplane>) -> AnyElement {
    let l = Look::of(app.light()); let k = kind(app, cx); let st = app.screens.shell.state();
    let sep = |l: &Look| div().flex_none().w(px(1.)).h(l.h(18.)).mx(px(4.)).bg(l.c("line"));
    let design = shown_name(app);
    let design_label = if design.is_empty() { trs("Projects") } else { design };
    let dirty = st["modified"].as_array().is_some_and(|m| !m.is_empty());
    let panels = app.screens.mgmt.state()["panels"].as_array().cloned().unwrap_or_default();
    let has_checks = matches!(k.as_str(), "PCB" | "SCH") || panels.iter().any(|x| x["id"] == "checks"); // i18n-ok: wire frame kind
    let t = &app.data["thread"];
    let page_rail = (!has_page).then(|| super::projects::page_rail(&app.data, app.project_page.as_deref(), &app.selected, t["viewer"]["rail"].is_array()).map(|r| json!({"rail": r}))).flatten();
    let pages: Vec<_> = if has_page {
        Vec::new()
    } else {
        let bot_room = !(app.data["bot"]["kind"] == "room" && app.data["bot"]["swarm"].is_object()) && matches!(app.data["bot"]["kind"].as_str(), Some("room" | "remote"));
        let rv = page_rail.as_ref().unwrap_or(&t["viewer"]);
        if bot_room { Vec::new() } else {
            crate::ui::rail_rows(rv, false).into_iter().filter(|r| r.state != "disabled" && !r.fold && r.under.is_empty() && r.group != "tools" && !crate::ui::rail_row_hidden(r.group) && !matches!(r.id, "terminal" | "split")).collect()
        }
    };
    let w = if app.screens.shell.vw > 0. { app.screens.shell.vw / crate::scale::s() } else { 1280. };
    let fit = tools_bar_fit(w, has_page, pages.len());
    let lbl = |s: &'static str| if fit.compact { "" } else { s };
    let mut row = crate::ui::over_window(div().id("shell-tools").occlude(), cx).flex_none().h(l.h(38.)).w_full().px(px(if fit.compact { 4. } else { 8. })).flex().items_center().gap(px(if fit.compact { 3. } else { 6. })).overflow_hidden().bg(l.tools()).border_t_1().border_color(mix(l.c("rule"), l.shade("panel", 0.1), l.st().depth * 2.)).map(theme::heads).child(crate::art::probe("shell:tools"));
    if matches!(k.as_str(), "PCB" | "SCH") { // i18n-ok: an id or a number
        let save_btn = button(cx, &l, "save", Some("save"), lbl("Save"), if dirty { "Not saved" } else { "Save" }, "Ctrl+S", dirty, "k:common.Control.save") // i18n-ok: drawn through trs
            .when(dirty && fit.compact, |d| d.child(div().flex_none().size(px(6.)).rounded_full().bg(l.c("warn"))));
        row = row.child(glyph(cx, &l, "undo", "undo", "Undo", "Ctrl+Z", "k:common.Interactive.undo")).child(glyph(cx, &l, "redo", "redo", "Redo", "Ctrl+Y", "k:common.Interactive.redo")) // i18n-ok: drawn through trs
            .child(save_btn)
            .when(fit.show_seps, |d| d.child(sep(&l)));
    }
    row = row.child(l.key(with_rect(div().id("shell-design"), || "shell:design".into()), false).flex_shrink().min_w_0().max_w(tpx(fit.design_max_w)).overflow_hidden().h(l.h(26.)).px(px(if fit.compact_design { 6. } else { 8. })).flex().items_center().gap(px(if fit.compact_design { 4. } else { 6. })).cursor_pointer()
        .tooltip(crate::keys::tip("Projects and threads", "", l.light)).child(l.ic("circuit-board", 14., "accent")).when(!fit.compact_design, |d| d.child(one_line(design_label).font_weight(FontWeight::SEMIBOLD))).child(l.ic("chevron-down", 12., "dim")).on_click(cx.listener(|this, _, w, cx| press(this, "ui:projects", w, cx))))
        .when(dirty && !fit.compact, |d| d.child(div().flex_none().text_color(l.c("warn")).child(trs("Not saved"))));
    if has_page {
        if fit.show_seps && (matches!(k.as_str(), "PCB" | "SCH") || has_checks) { row = row.child(sep(&l)); } // i18n-ok: wire frame kind
        if k == "PCB" { row = row.child(button(cx, &l, "update", Some("download"), lbl("Update from schematic"), "Bring the schematic's changes onto the board", "F8", false, "pcb:common.Control.updatePcbFromSchematic")).child(button(cx, &l, "refill", Some("zone"), lbl("Refill zones"), "Refill zones", "B", false, "pcb:pcbnew.ZoneFiller.zoneFillAll")); } // i18n-ok: drawn through trs
        if k == "SCH" { row = row.child(button(cx, &l, "annotate", Some("tag"), lbl("Annotate"), "Number the parts that have no number yet", "", false, "sch:eeschema.EditorControl.annotate")).child(button(cx, &l, "fields", Some("table"), lbl("Fields"), "Every symbol's fields in one table", "", false, "sch:eeschema.EditorControl.editSymbolFields")); } // i18n-ok: drawn through trs
        if has_checks { row = row.child(button(cx, &l, "run-checks", Some("play"), lbl("Run checks"), "Run the design's rule checks", "", false, "ui:run-checks")); } // i18n-ok: drawn through trs
        // what Studio has no button for: KiCad's own window has every menu
        if runs_in("ui:popout", &k) { row = row.child(button(cx, &l, "kicad-menus", Some("external-link"), lbl("All KiCad menus"), "KiCad in its own window", "", false, "ui:popout")); } // i18n-ok: drawn through trs
    } else {
        // No viewer open yet (boot, plain chat, project home, detached viewer): offer the current thread/project's pages right here.
        if !pages.is_empty() {
            if fit.show_seps { row = row.child(sep(&l)); }
            for r in pages {
                let id = r.id.to_string(); let ic = crate::art::icon_name(r.icon);
                row = row.child(l.key(with_rect(div().id(SharedString::from(format!("shell-open-{id}"))), { let id = id.clone(); move || format!("shell:open:{id}") }), false)
                    .flex_none().h(l.h(26.)).px(px(if fit.compact { 5. } else { 9. })).flex().items_center().gap(px(6.)).cursor_pointer()
                    .tooltip(crate::keys::tip(r.label, "", l.light))
                    .children(ic.map(|i| l.ic(i, 14., "dim")))
                    .when(!fit.compact, |d| d.child(one_line(trs(r.label))))
                    .on_click(cx.listener(move |this, _, _, cx| if id == "diff" { this.rail_press("diff", "", cx) } else { this.rail_press("view-kind", &id, cx) })));
            }
        }
        if has_checks { row = row.when(fit.show_seps, |d| d.child(sep(&l))).child(button(cx, &l, "run-checks", Some("play"), lbl("Run checks"), "Run the design's rule checks", "", false, "ui:run-checks")); } // i18n-ok: drawn through trs
    }
    row = row.child(div().flex_1().min_w_0());
    if st["kicad_busy"] == true { row = row.child(div().flex().items_center().gap(px(6.)).text_color(l.c("dim")).child(kit::squinner(l.light, "kicad-busy", 14.)).when(!fit.compact, |d| d.child(trs("KiCad is working…")))); }
    if !on_show(app, "thread") {
        row = row.child(button(cx, &l, "agent-open", Some("message-square"), lbl("Agent"), "The thread", "", false, "ui:thread")); // i18n-ok: drawn through trs
    }
    if !has_page {
        row = row.child(button(cx, &l, "term", Some("terminal"), lbl("Terminal"), "Terminal", &crate::keys::hint(&app.local, "terminal"), app.screens.term.open, "ui:terminal")); // i18n-ok: drawn through trs
    }
    // Order: the fabrication panel (its own page says what is ready and what is not)
    if panels.iter().any(|x| x["id"] == "fab") {
        row = row.child(l.fill(with_rect(div().id("shell-order"), || "shell:order".into()), "accent").flex_none().h(l.h(26.)).px(px(if fit.compact { 7. } else { 12. })).flex().items_center().gap(px(6.)).cursor_pointer()
            .tooltip(crate::keys::tip("What a board house needs, and what is missing", "", l.light)).child(l.ic("shopping-cart", 14., "on-accent")).when(!fit.compact, |d| d.child(trs("Order"))).on_click(cx.listener(|this, _, _, cx| open_panel(this, "fab", cx))));
    }
    row.into_any_element()
}

fn layers(app: &mut Backplane, l: &Look, cx: &mut Context<Backplane>) -> AnyElement {
    let st = app.screens.shell.state();
    let mut ls: Vec<(String, String)> = st["layers"].as_array().into_iter().flatten().filter_map(|x| Some((x[0].as_str()?.to_string(), x[1].as_str()?.to_string()))).collect();
    if ls.is_empty() { return div().p_3().text_color(l.c("dim")).child(trs("Reading the board…")).into_any_element() }
    ls.sort_by_key(|(id, _)| layer_order(id));
    let vis: BTreeSet<&str> = st["visible"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let active = st["active"].as_str().unwrap_or("").to_string(); let mode = st["inactive"].as_str().unwrap_or("").to_string();
    let mut seg = kit::track(l.light);
    for (m, label) in [("ILDM_NORMAL", "Show"), ("ILDM_DIMMED", "Dim"), ("ILDM_HIDDEN", "Hide")] { // i18n-ok: drawn through trs
        let on = mode == m;
        seg = seg.child(kit::segment(l.light, with_rect(div().id(label), move || format!("shell:inactive:{m}")), on).px(px(9.)).h(l.h(22.)).flex().items_center().child(trs(label))
            .on_click(cx.listener(move |this, _, _, cx| { this.screens.shell.wish("inactive", json!(m)); tell(this, json!({"op": "inactive", "mode": m})); cx.notify(); })));
    }
    let mut list = div().id("shell-layers").flex_1().min_h_0().overflow_y_scroll().pb(px(8.)).flex().flex_col();
    let count = |g: &str| ls.iter().filter(|(id, _)| layer_group(id) == g).count();
    let (mut at, mut odd) = ("", false);
    for (id, name) in ls.iter().cloned() {
        let g = layer_group(&id);
        // the layers a person rarely draws on are folded away until asked for (or drawn on)
        let open = if g == "Technical" { app.screens.shell.open.contains(g) || (layer_group(&active) == g && !app.screens.shell.shut.contains(g)) } else { !app.screens.shell.shut.contains(g) };
        if at != g {
            at = g;
            list = list.child(with_rect(div().id(SharedString::from(format!("shell-group-{g}"))), move || format!("shell:group:{g}")).flex_none().h(l.h(26.)).pl(px(8.)).pr(px(12.)).flex().items_center().gap(px(6.)).cursor_pointer().bg(l.sect()).border_t_1().border_color(l.seam()).hover(|s| s.bg(l.shade("panel", 0.075)))
                .child(l.ic(if open { "chevron-down" } else { "chevron-right" }, 12., "dim")).child(div().flex_1().map(theme::heads).text_size(tpx(13.)).font_weight(FontWeight::BOLD).child(trs(g))).child(div().text_color(l.c("faint")).child(count(g).to_string()))
                .on_click(cx.listener(move |this, _, _, cx| { let s = &mut this.screens.shell; if open { s.open.remove(g); s.shut.insert(g.into()); } else { s.shut.remove(g); s.open.insert(g.into()); } back_to_canvas(this, cx); cx.notify(); })));
        }
        if !open { continue }
        odd = !odd;
        let (on, shown) = (id == active, vis.contains(id.as_str())); let (a, b, c2) = (id.clone(), id.clone(), id.clone());
        list = list.child(with_rect(div().id(SharedString::from(format!("shell-layer-{id}"))), { let id = id.clone(); move || format!("shell:layer:{id}") }).flex_none().h(l.h(26.)).pl(px(26.)).pr(px(6.)).flex().items_center().gap(px(9.)).cursor_pointer()
            .when(on, |d| d.relative().bg(l.row()).children(l.row_bar())).when(!on, |d| d.when(odd, |d| d.bg(l.shade("panel", 0.014))).hover(|s| s.bg(l.shade("panel", 0.06)))).text_color(l.c(if on || shown { "text" } else { "faint" }))
            .child(div().size(px(12.)).rounded(l.r(2.)).bg(if shown { swatch(&st, &id) } else { swatch(&st, &id).opacity(0.35) })).child(one_line(name).flex_1().when(on, |d| d.font_weight(FontWeight::SEMIBOLD)))
            .child(with_rect(div().id(SharedString::from(format!("shell-eye-{id}"))), move || format!("shell:eye:{c2}")).size(l.h(22.)).flex().items_center().justify_center().rounded(l.r(2.)).hover(|s| s.bg(l.c("line")))
                .tooltip(crate::keys::tip("Show or hide this layer (Alt: only this one)", "", l.light)).child(l.ic(if shown { "eye" } else { "eye-off" }, 14., if shown { "dim" } else { "faint" }))
                .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| { cx.stop_propagation(); set_visible(this, &b, e.modifiers().alt, cx) })))
            .on_click(cx.listener(move |this, _, _, cx| set_layer(this, &a, cx))));
    }
    div().flex_1().min_h_0().flex().flex_col().child(div().flex_none().h(l.h(34.)).px(px(10.)).flex().items_center().justify_between().border_b_1().border_color(l.c("rule")).gap(px(8.)).child(div().flex_1().min_w_0().truncate().text_color(l.c("dim")).child(trs("Inactive layers"))).child(div().flex_none().child(seg))).child(list).into_any_element()
}
fn outline(app: &mut Backplane, l: &Look, cx: &mut Context<Backplane>) -> AnyElement {
    if app.screens.shell.find.is_none() {
        let f = cx.new(|cx| Composer::one_row(cx, "AskInput")); f.update(cx, |i, _| i.set_placeholder(&trs("Find a part or net")));
        cx.observe(&f, |_, _, cx| cx.notify()).detach(); app.screens.shell.find = Some(f);
    }
    let field = app.screens.shell.find.clone().unwrap(); field.update(cx, |i, _| i.light = l.light);
    let q = field.read(cx).content.trim().to_lowercase();
    let st = app.screens.shell.state(); let k = st["kind"].as_str().unwrap_or("").to_string();
    let d = app.screens.shell.parts_of(&k);
    let sel: BTreeSet<String> = st["selection"].as_array().into_iter().flatten().filter_map(|i| i["ref"].as_str().map(str::to_string)).collect();
    let sel_nets: BTreeSet<String> = st["selection"].as_array().into_iter().flatten().filter(|i| i["ref"].is_null()).filter_map(|i| i["net"].as_str().map(str::to_string)).collect();
    // a part picked on the canvas opens its group here, once
    let key = sel.iter().cloned().collect::<Vec<_>>().join(",");
    if app.screens.shell.seen_sel != key { app.screens.shell.seen_sel = key; if sel.len() == 1 { if let Some(r) = sel.first() { let g = group_of(r).to_string(); app.screens.shell.shut.remove(&g); app.screens.shell.open.insert(g); } } }
    let search = div().flex_none().p(px(6.)).border_b_1().border_color(l.c("rule")).child(l.well(with_rect(div().id("shell-find"), || "shell:find".into())).h(l.h(26.)).px(px(8.)).flex().items_center().gap(px(6.)).child(l.ic("search", 13., "faint")).child(div().flex_1().min_w_0().child(field)));
    let mut list = div().id("shell-outline").flex_1().min_h_0().overflow_y_scroll().pb(px(8.)).flex().flex_col();
    if d.is_none() { list = list.child(div().p_3().text_color(l.c("dim")).child(trs("Reading the design…"))); }
    let d = d.unwrap_or_default(); let hit = |t: &str| q.is_empty() || t.to_lowercase().contains(&q);
    let odd = std::cell::Cell::new(false);
    let row = |list: Stateful<Div>, id: String, icon: &'static str, name: String, note: String, on: bool, refs: Vec<String>, nets: Vec<String>, cx: &mut Context<Backplane>| list.child(
        with_rect(div().id(SharedString::from(format!("shell-row-{id}"))), move || format!("shell:row:{id}")).flex_none().h(l.h(25.)).pl(px(30.)).pr(px(8.)).flex().items_center().gap(px(7.)).cursor_pointer().when(on, |d| d.relative().bg(l.row()).children(l.row_bar())).when(!on, |d| d.when(odd.replace(!odd.get()), |d| d.bg(l.shade("panel", 0.014))).hover(|s| s.bg(l.shade("panel", 0.06))))
            .child(l.ic(icon, 13., if on { "accent" } else { "dim" })).child(div().flex_none().min_w(tpx(42.)).max_w(tpx(130.)).child(one_line(name)).when(on, |d| d.font_weight(FontWeight::SEMIBOLD))).child(one_line(note).flex_1().text_color(l.c("dim")))
            .on_click(cx.listener(move |this, _, _, cx| select(this, refs.clone(), nets.clone(), cx))));
    let fold = |app: &Backplane, list: Stateful<Div>, name: &'static str, icon: &'static str, n: usize, first: bool, cx: &mut Context<Backplane>| {
        let open = !q.is_empty() || app.screens.shell.open.contains(name) || (first && !app.screens.shell.shut.contains(name));
        (open, list.child(with_rect(div().id(SharedString::from(format!("shell-group-{name}"))), move || format!("shell:group:{name}")).flex_none().h(l.h(26.)).pl(px(8.)).pr(px(10.)).flex().items_center().gap(px(6.)).cursor_pointer().bg(l.sect()).border_t_1().border_color(l.seam()).hover(|s| s.bg(l.shade("panel", 0.075)))
            .child(l.ic(if open { "chevron-down" } else { "chevron-right" }, 12., "dim")).child(l.ic(icon, 14., "dim")).child(div().flex_1().map(theme::heads).text_size(tpx(13.)).font_weight(FontWeight::BOLD).child(trs(name))).child(div().text_color(l.c("faint")).child(n.to_string()))
            .on_click(cx.listener(move |this, _, _, cx| { let s = &mut this.screens.shell; if open { s.open.remove(name); s.shut.insert(name.into()); } else { s.shut.remove(name); s.open.insert(name.into()); } back_to_canvas(this, cx); cx.notify(); }))))
    };
    let mut first = true;
    for (name, icon, all) in &d.groups {
        let (name, icon) = (*name, *icon); let ps: Vec<&(String, String)> = all.iter().filter(|(r, v)| hit(r) || hit(v)).collect();
        if ps.is_empty() { continue }
        let (open, l2) = fold(app, list, name, icon, ps.len(), first, cx); list = l2; first = false;
        if open { for (r, v) in ps.into_iter().take(400) { let on = sel.contains(r); list = row(list, r.clone(), icon, r.clone(), v.clone(), on, vec![r.clone()], vec![], cx); } }
    }
    let nets: Vec<String> = if q.is_empty() && !app.screens.shell.open.contains("Nets") { vec![String::new(); d.nets.len()] } else { d.nets.iter().filter(|n| hit(n)).cloned().collect() };
    if !nets.is_empty() {
        let (open, l2) = fold(app, list, "Nets", "git-fork", nets.len(), false, cx); list = l2; // i18n-ok: drawn through trs
        if open { for n in nets.into_iter().take(400) { let on = sel_nets.contains(&n); list = row(list, format!("net:{n}"), "git-fork", n.clone(), String::new(), on, vec![], vec![n], cx); } }
    }
    div().flex_1().min_h_0().flex().flex_col().child(search).child(list).into_any_element()
}

pub(super) fn section(l: &Look, name: String, note: String) -> Div { let c = l.head(); let mut d = div().relative().flex_none().h(l.h(27.)).px(px(10.)).flex().items_center().justify_between().bg(l.sect()).border_t_1().border_color(l.seam()); d.style().refine(&c.base); d.children(c.marks).child(div().map(theme::heads).text_size(tpx(13.)).font_weight(FontWeight::BOLD).child(name)).child(div().text_color(l.c("faint")).child(note)) }
fn field(l: &Look, name: &str, value: String) -> Div { div().flex_none().min_h(l.h(28.)).px(px(12.)).flex().items_center().gap(px(10.)).child(div().flex_none().w(tpx(92.)).text_color(l.c("dim")).child(one_line(trs(name)).w_full().text_right()))
    .child(l.well(div().flex_1().min_w_0().h(l.h(24.)).px(px(8.)).flex().items_center()).child(one_line(value))) }
/// A turn, filled as far round as it goes.
fn dial(l: &Look, name: &str, deg: f64) -> Div {
    let part = (deg.rem_euclid(360.) / 360.) as f32;
    row_of(l, name).child(l.well(div().flex_1().min_w_0().h(l.h(24.)).relative().overflow_hidden()).when(part > 0., |d| d.child(div().absolute().left_0().top_0().bottom_0().w(relative(part)).bg(l.part()).border_r_2().border_color(l.c("accent"))))
        .child(div().absolute().inset_0().px(px(8.)).flex().items_center().child(format!("{deg:.1}°"))))
}
fn slot(l: &Look) -> Div { l.well(div().flex_1().min_w_0().h(l.h(24.)).px(px(8.)).flex().items_center().gap(px(6.))) }
pub(super) fn row_of(l: &Look, name: &str) -> Div { div().flex_none().min_h(l.h(28.)).px(px(12.)).flex().items_center().gap(px(10.)).child(div().flex_none().w(tpx(92.)).text_color(l.c("dim")).child(one_line(trs(name)).w_full().text_right())) }
/// Two numbers in one row, each in its own box.
fn pair(l: &Look, name: &str, a: &'static str, av: String, b: &'static str, bv: String) -> Div {
    let one = |n: &'static str, v: String| slot(l).child(div().flex_none().text_color(l.c("faint")).child(n)).child(one_line(v));
    row_of(l, name).child(div().flex_1().min_w_0().flex().gap(px(6.)).child(one(a, av)).child(one(b, bv)))
}
/// The side a part is on: the other one, pressed, flips it.
fn sides(cx: &mut Context<Backplane>, l: &Look, back: bool) -> Div {
    let mut seg = kit::track(l.light);
    for (label, on) in [("Front", !back), ("Back", back)] { // i18n-ok: drawn through trs
        seg = seg.child(kit::segment(l.light, with_rect(div().id(label), move || format!("shell:side:{label}")), on).h(l.h(22.)).px(px(12.)).flex().items_center().child(trs(label))
            .on_click(cx.listener(move |this, _, w, cx| if !on { press(this, "pcb:pcbnew.InteractiveEdit.flip", w, cx) })));
    }
    row_of(l, "Side").child(seg) // i18n-ok: drawn through trs
}
fn bare(v: &Value) -> String { v.as_f64().map_or(String::new(), |n| format!("{n:.3}")) }
fn mm(v: &Value) -> String { v.as_f64().map_or(String::new(), |n| format!("{n:.3} mm")) } // i18n-ok: an id or a number

/// The inspector: what is selected on the canvas, and what can be done to it.
fn inspector(app: &mut Backplane, cx: &mut Context<Backplane>) -> AnyElement {
    let l = Look::of(app.light()); let st = app.screens.shell.state(); let k = st["kind"].as_str().unwrap_or("").to_string();
    let items = st["selection"].as_array().cloned().unwrap_or_default(); let n = st["selected"].as_u64().unwrap_or(0);
    let mut col = div().id("shell-inspector").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().pb(px(12.));
    let title = |icon: &'static str, a: String, b: String| div().flex_none().h(l.h(48.)).px(px(12.)).flex().items_center().gap(px(9.)).child(l.ic(icon, 20., "accent")).child(div().flex_none().max_w(tpx(210.)).map(theme::heads).text_size(tpx(20.)).font_weight(FontWeight::BOLD).child(one_line(a))).child(one_line(b).flex_1().text_color(l.c("dim")));
    let sch = k == "SCH";
    if n == 0 {
        let d = app.screens.shell.parts_of(&k);
        let count = |f: &str| d.as_ref().map_or(String::new(), |d| match f { "nets" => d.nets.len(), "zones" => d.zones, _ => d.parts }.to_string());
        let name = std::path::Path::new(&app.screens.shell.project).file_stem().map(|s| s.to_string_lossy().replace('_', " ")).unwrap_or_default();
        col = col.child(title(if sch { "file-text" } else { "circuit-board" }, name, String::new())).child(section(&l, trs(if sch { "Sheet" } else { "Board" }), String::new())).child(div().h(px(6.))); // i18n-ok: drawn through trs
        if sch { col = col.child(field(&l, "Sheet", st["sheet"].as_str().unwrap_or("").to_string())).child(field(&l, "Symbols", count("parts"))); } // i18n-ok: drawn through trs
        else { col = col.child(field(&l, "Copper layers", st["copper"].as_u64().map_or(String::new(), |c| c.to_string()))).child(field(&l, "Parts", count("parts"))).child(field(&l, "Nets", count("nets"))).child(field(&l, "Zones", count("zones"))); } // i18n-ok: drawn through trs
        col = col.child(div().px(px(12.)).py(px(10.)).text_color(l.c("faint")).child(trs("Click a part, track or zone to see it here.")));
    } else if n > 1 {
        let mut by: BTreeMap<&str, usize> = BTreeMap::new(); for i in &items { *by.entry(i["k"].as_str().unwrap_or("other")).or_default() += 1; }
        col = col.child(title("layers", tf("gpui.shell.selected", &[("n", n.into())]), String::new())).child(actions(cx, &l, &k, false)).child(section(&l, trs("Selected"), String::new())).child(div().h(px(6.)));
        for (kind, c) in by { col = col.child(field(&l, kind_word(kind), if n > items.len() as u64 { format!("{c}+") } else { c.to_string() })); }
        let refs: Vec<String> = items.iter().filter_map(|i| i["ref"].as_str().map(str::to_string)).collect();
        if !refs.is_empty() { col = col.child(div().px(px(12.)).py(px(8.)).text_color(l.c("dim")).child(refs.join(", "))); }
    } else if let Some(i) = items.first() {
        let s = |f: &str| i[f].as_str().unwrap_or("").to_string();
        let lname = |id: &str| st["layers"].as_array().into_iter().flatten().find(|x| x[0] == id).and_then(|x| x[1].as_str()).map_or_else(|| canonical(id), str::to_string);
        let what = s("k");
        let (icon, a, b) = match what.as_str() { "part" | "symbol" => ("cpu", s("ref"), s("value")), "track" => ("route", trs("Track"), s("net")), "via" => ("via", trs("Via"), s("net")), "zone" => ("zone", if s("name").is_empty() { trs("Zone") } else { s("name") }, s("net")), "pad" => ("square", format!("{} {}", trs("Pad"), s("number")), s("net")), _ => ("box", trs(kind_word(&what)), s("type")) };
        let said = a.clone();
        col = col.child(with_rect(div().id("shell-insp").flex_none(), move || format!("shell:insp:{said}")).child(title(icon, a, b))).child(actions(cx, &l, &k, matches!(what.as_str(), "part" | "symbol")));
        col = col.child(section(&l, trs("Place"), if i["locked"] == true { trs("Locked") } else { String::new() })).child(div().h(px(6.)));
        if i["x"].is_number() { col = col.child(pair(&l, "Position", "X", bare(&i["x"]), "Y", bare(&i["y"]))); } // i18n-ok: drawn through trs
        if i["rot"].is_number() { col = col.child(dial(&l, "Rotation", i["rot"].as_f64().unwrap_or(0.))); } // i18n-ok: drawn through trs
        if !s("layer").is_empty() { col = col.child(if what == "part" { sides(cx, &l, s("layer") == "BL_B_Cu") } else { field(&l, "Layer", lname(&s("layer"))) }); } // i18n-ok: drawn through trs
        if i["layers"].is_array() { col = col.child(field(&l, "Layers", i["layers"].as_array().into_iter().flatten().filter_map(Value::as_str).map(&lname).collect::<Vec<_>>().join(", "))); } // i18n-ok: drawn through trs
        for (f, label) in [("width", "Width"), ("len", "Length"), ("size", "Size"), ("drill", "Drill"), ("clearance", "Clearance")] { if i[f].is_number() { col = col.child(field(&l, label, mm(&i[f]))); } } // i18n-ok: drawn through trs (field)
        if matches!(what.as_str(), "part" | "symbol") {
            col = col.child(div().h(px(6.))).child(section(&l, trs("Part"), String::new())).child(div().h(px(6.))).child(field(&l, "Value", s("value"))).child(field(&l, "Footprint", s("fp").rsplit(':').next().unwrap_or("").to_string())); // i18n-ok: drawn through trs
            if i["dnp"].is_boolean() { col = col.child(field(&l, "Fitted", trs(if i["dnp"] == true { "No" } else { "Yes" }))); } // i18n-ok: drawn through trs
            for f in i["fields"].as_array().into_iter().flatten() { let name = f[0].as_str().unwrap_or(""); if !matches!(name, "Description" | "Datasheet" | "Reference" | "Value" | "Footprint") { col = col.child(field(&l, name, f[1].as_str().unwrap_or("").to_string())); } } // i18n-ok: drawn through trs
        }
        if let Some(pads) = i["pads"].as_array().filter(|p| !p.is_empty()) {
            col = col.child(div().h(px(6.))).child(section(&l, trs("Pins and nets"), pads.len().to_string())).child(div().h(px(4.)));
            for (j, p) in pads.iter().enumerate() {
                let net = p[1].as_str().unwrap_or("").to_string(); let nn = net.clone();
                col = col.child(with_rect(div().id(("shell-pin", j)), move || format!("shell:pin:{j}")).flex_none().h(l.h(23.)).px(px(12.)).flex().items_center().gap(px(10.)).hover(|s| s.bg(l.c("raise")))
                    .child(div().flex_none().w(tpx(40.)).text_color(l.c("dim")).child(p[0].as_str().unwrap_or("").to_string())).child(one_line(if net.is_empty() { trs("Not connected") } else { net }).when(nn.is_empty(), |d| d.text_color(l.c("faint"))))
                    .when(!nn.is_empty(), |d| d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| select(this, vec![], vec![nn.clone()], cx)))));
            }
        }
    }
    div().size_full().flex().flex_col().child(col)
        .when(n > 0, |d| d.child(div().flex_none().p(px(10.)).border_t_1().border_color(l.c("rule")).child(l.well(with_rect(div().id("shell-ask"), || "shell:ask".into())).map(theme::heads).h(l.h(34.)).px(px(10.)).flex().items_center().gap(px(8.)).cursor_pointer().text_color(l.c("dim"))
            .hover(|s| s.border_color(l.c("accent"))).child(l.ic("message-square", 14., "accent")).child(one_line(trs("Ask the agent about the selection"))).on_click(cx.listener(|this, _, w, cx| press(this, "ui:ask", w, cx))))))
        .into_any_element()
}
fn kind_word(k: &str) -> &'static str { match k { "part" => "Parts", "symbol" => "Symbols", "track" => "Tracks", "via" => "Vias", "zone" => "Zones", "pad" => "Pads", _ => "Other items" } } // i18n-ok: drawn through trs
fn actions(cx: &mut Context<Backplane>, l: &Look, k: &str, part: bool) -> Div {
    let sch = k == "SCH";
    let mut d = div().flex_none().px(px(12.)).pb(px(10.)).flex().flex_wrap().gap(px(6.));
    d = d.child(if sch { button(cx, l, "rot", Some("rotate-ccw"), "", "Rotate", "R", false, "sch:eeschema.InteractiveEdit.rotateCCW") } else { button(cx, l, "rot", Some("rotate-ccw"), "", "Rotate", "R", false, "pcb:pcbnew.InteractiveEdit.rotateCcw") }); // i18n-ok: drawn through trs
    if !sch && !part { d = d.child(button(cx, l, "flip", Some("flip"), "", "Flip to the other side", "F", false, "pcb:pcbnew.InteractiveEdit.flip")); } // i18n-ok: drawn through trs
    d = d.child(if sch { button(cx, l, "lock", Some("lock"), "", "Lock or unlock", "Ctrl+Shift+L", false, "sch:eeschema.InteractiveEdit.toggleLock") } else { button(cx, l, "lock", Some("lock"), "", "Lock or unlock", "L", false, "pcb:pcbnew.EditorControl.toggleLock") }); // i18n-ok: drawn through trs
    d = d.child(button(cx, l, "props", Some("sliders"), "Properties…", "KiCad's own window for it", "E", false, if sch { "sch:eeschema.InteractiveEdit.properties" } else { "pcb:pcbnew.InteractiveEdit.properties" })); // i18n-ok: drawn through trs
    if part { d = d.child(button(cx, l, "sheet", Some("file-text"), "", "Datasheet", "D", false, "k:common.Control.showDatasheet")); } // i18n-ok: drawn through trs
    d
}

/// Width-driven density for `shell-view-bar` (`w` in unscaled px): `(compact_buttons, compact_tool)`.
/// Below 480 px Zones and Flip view drop to icon-only; below 370 px the active tool badge does too, so every control stays inside `PAGE`'s 320 px minimum.
fn view_bar_compact(w: f32) -> (bool, bool) { (w < 480., w < 370.) }
/// How many canvas hotkey hints `stage_status` shows at unscaled stage width `w` so coordinates, selection and checks never clip off the right edge.
fn status_key_count(w: f32) -> usize { if w >= 760. { 6 } else if w >= 540. { 3 } else { 0 } }

/// The page in the middle: the canvas with its own bar and shelf.
pub fn stage(app: &mut Backplane, page: AnyElement, cx: &mut Context<Backplane>) -> AnyElement {
    let l = Look::of(app.light()); let k = kind(app, cx); let st = app.screens.shell.state();
    let page_w = app.screens.shell.primary_view.as_deref().and_then(|id| app.screens.shell.plan.body(id)).map_or(1000., |r| r.w) / crate::scale::s();
    let (compact_btns, compact_tool) = view_bar_compact(page_w);
    let mut col = div().size_full().flex().flex_col().overflow_hidden().bg(l.c("panel"));
    let shelf = shelf_of(&k);
    if app.screens.shell.kicad {
        let tool = st["tool"].as_str().unwrap_or("").to_string();
        let now = tool_now(shelf, &tool);
        let mut bar = crate::ui::over_window(div().id("shell-view-bar").occlude(), cx).flex_none().w_full().overflow_hidden().map(theme::heads).h(l.h(32.)).px(px(8.)).flex().items_center().gap(px(if compact_btns { 4. } else { 6. })).bg(l.c("panel")).border_b_1().border_color(l.c("rule")).child(crate::art::probe("shell:view-bar"));
        if let Some(t) = now {
            let badge = div().id("shell-active-tool").h(l.h(26.)).px(px(if compact_tool { 6. } else { 8. })).flex().items_center().gap(px(6.)).text_color(l.c("text")).child(l.ic(t.0, 14., "accent"));
            bar = bar.child(if compact_tool {
                badge.flex_none().tooltip(crate::keys::tip(t.1, t.2, l.light))
            } else {
                badge.flex_shrink().min_w_0().child(one_line(trs(t.1)))
            });
        }
        if k == "PCB" {
            let a = st["active"].as_str().unwrap_or("").to_string();
            let name = st["layers"].as_array().into_iter().flatten().find(|x| x[0] == a.as_str()).and_then(|x| x[1].as_str()).unwrap_or("").to_string();
            if !a.is_empty() { bar = bar.child(l.key(with_rect(div().id("shell-active"), || "shell:active-layer".into()), false).flex_shrink().min_w_0().h(l.h(26.)).px(px(8.)).flex().items_center().gap(px(6.)).cursor_pointer()
                .tooltip(crate::keys::tip("The layer drawn on: press for the layers", "", l.light)).child(div().flex_none().size(px(11.)).rounded(l.r(2.)).bg(swatch(&st, &a))).child(one_line(name)).on_click(cx.listener(|this, _, _, cx| show(this, "layers", cx)))); }
        }
        if matches!(k.as_str(), "PCB" | "SCH") { // i18n-ok: an id or a number
            bar = bar.child(glyph(cx, &l, "grid", "grid", "Grid", "", "k:common.Control.toggleGrid")) // i18n-ok: drawn through trs
                .child(glyph(cx, &l, "fit", "maximize", "Fit to window", "Home", "k:common.Control.zoomFitScreen")); // i18n-ok: drawn through trs
            if k == "PCB" { bar = bar.child(button(cx, &l, "zones", Some("zone"), if compact_btns { "" } else { "Zones" }, "Draw the copper zones filled or as outlines", "", false, "pcb:pcbnew.Control.zoneDisplayToggle")); } // i18n-ok: drawn through trs
        }
        if k == "PCB_3D" { for (id, label, a) in [("top", "Top", "viewTop"), ("bottom", "Bottom", "viewBottom"), ("front", "Front", "viewFront"), ("right", "Right", "viewRight")] { bar = bar.child(button(cx, &l, &format!("3d-{id}"), None, label, "", "", false, &format!("3d:3DViewer.Control.{a}"))); } } // i18n-ok: drawn through trs (button)
        bar = bar.child(div().flex_1().min_w_0());
        if k == "PCB" { bar = bar.child(button(cx, &l, "flip-view", Some("flip"), if compact_btns { "" } else { "Flip view" }, "See the board from the back", "", false, "pcb:pcbnew.Control.flipBoard")); } // i18n-ok: drawn through trs
        // what the person has to answer (files changed on disk, an agent waiting for a save) stands in the bar's place: the canvas does not move
        if let Some(e) = pane(app).and_then(|p| crate::viewers::kicad_pane::urgent(l.light, &p, cx)) { bar = div().id("shell-ask-bar").flex_none().h(l.h(32.)).w_full().overflow_hidden().flex().items_center().bg(l.c("panel")).border_b_1().border_color(l.c("rule")).child(crate::art::probe("shell:urgent")).child(e); }
        col = col.child(bar);
    }
    let mut area = div().flex_1().min_h_0().w_full().overflow_hidden().flex();
    // beside the canvas, never over it: KiCad's canvas is a window of its own (on macOS anything over it hides it)
    if shelf_shown(app.screens.shell.kicad, &k) {
        let tool = st["tool"].as_str().unwrap_or("").to_string();
        let mut s = crate::ui::over_window(with_rect(div().id("shell-shelf").occlude(), || "shell:shelf".into()), cx).flex_none().h_full().w(tpx(38.)).px(px(3.)).py(px(5.)).flex().flex_col().gap(px(2.)).overflow_y_scroll().bg(l.shelf()).border_r_1().border_color(l.c("rule"));
        for (n, t) in shelf.iter().enumerate() {
            if t.0.is_empty() { s = s.child(div().flex_none().h(px(1.)).my(px(3.)).mx(px(4.)).bg(l.c("line"))); continue }
            let on = tool_on(t, &tool); let act = t.3; let name = t.1;
            s = s.child(with_rect(div().id(("shell-tool", n)), move || format!("shell:tool:{name}")).flex_none().h(l.h(30.)).w_full().flex().items_center().justify_center().cursor_pointer().map(|d| if on { l.key(d, true) } else { kit::quiet(l.light, d) })
                .tooltip(crate::keys::tip(t.1, t.2, l.light)).child(l.ic(t.0, 17., l.icon(if on { kit::Key::On } else { kit::Key::Quiet }, if on { "text" } else { "dim" }))).on_click(cx.listener(move |this, _, w, cx| press(this, act, w, cx))));
        }
        area = area.child(s);
    }
    col = col.child(area.child(div().flex_1().min_w_0().h_full().relative().overflow_hidden().child(page)));
    if app.screens.shell.kicad || matches!(k.as_str(), "PCB" | "SCH") || !app.screens.shell.error.is_empty() { // i18n-ok: wire frame kind
        col = col.child(stage_status(app, &l, &k, &st, page_w, cx));
    }
    col.into_any_element()
}

/// Along the bottom of the Board / Schematic stage: canvas hotkeys, KiCad jobs/errors, cursor coordinates, selection, and checks.
fn stage_status(app: &mut Backplane, l: &Look, k: &str, st: &Value, page_w: f32, cx: &mut Context<Backplane>) -> AnyElement {
    let mut row = crate::ui::over_window(div().id("shell-status").occlude(), cx).flex_none().h(l.h(25.)).w_full().px(px(10.)).flex().items_center().gap(px(12.)).overflow_hidden().text_size(tpx(12.)).bg(l.c("panel")).border_t_1().border_color(l.c("rule")).text_color(l.c("dim")).child(crate::art::probe("shell:status"));
    let keys: &[(&str, &str)] = match k { "PCB" => &[("M", "Move"), ("R", "Rotate"), ("X", "Route"), ("F", "Flip"), ("V", "Via"), ("E", "Properties")], "SCH" => &[("M", "Move"), ("R", "Rotate"), ("W", "Wire"), ("A", "Symbol"), ("L", "Label"), ("E", "Properties")], _ => &[] }; // i18n-ok: drawn through trs
    for (key, what) in &keys[..keys.len().min(status_key_count(page_w))] { row = row.child(div().flex_none().flex().items_center().gap(px(5.)).child(div().px(px(5.)).py(px(1.)).bg(l.c("raise")).rounded(l.r(3.)).text_color(l.c("text")).font_weight(FontWeight::BOLD).child(*key)).child(trs(what))); }
    if !app.screens.shell.error.is_empty() { row = row.child(with_rect(div().id("shell-error"), || "shell:error".into()).min_w_0().h(l.h(19.)).px(px(7.)).flex().items_center().gap(px(6.)).rounded(l.r(2.)).bg(l.c("bad").opacity(0.16)).border_1().border_color(l.c("bad").opacity(0.5)).cursor_pointer().text_color(l.c("bad"))
        .child(one_line(app.screens.shell.error.clone())).child(l.ic("x", 11., "bad")).on_click(cx.listener(|this, _, _, cx| { this.screens.shell.hushed(); cx.notify(); }))); }
    if let Some(p) = pane(app).filter(|_| app.screens.shell.kicad) {
        let job = p.read(cx).jobs.first().and_then(|j| j["title"].as_str().map(str::to_string));
        if let Some(t) = job { row = row.child(one_line(trs(&t)).text_color(l.c("accent"))); }
        for e in crate::viewers::kicad_pane::passing(l.light, &p, cx) { row = row.child(div().flex_shrink().min_w_0().max_w(tpx(420.)).h(l.h(24.)).overflow_hidden().child(e)); }
    }
    row = row.child(div().flex_1().min_w_0());
    let at = &app.screens.shell.status_coords;
    if app.screens.shell.kicad && !at.is_empty() { row = row.child(with_rect(div().id("shell-coords"), || "shell:coords".into()).flex_none().whitespace_nowrap().font_family(crate::art::MONO).child(at.clone())).child(div().flex_none().w(px(1.)).h(l.h(12.)).bg(l.c("line"))); }
    let n = st["selected"].as_u64().unwrap_or(0); if n > 0 { row = row.child(div().flex_none().child(tf("gpui.shell.selected", &[("n", n.into())]))); }
    if let Some((text, tone)) = super::mgmt_checks::chip_for(&app.screens.mgmt.checks, &app.screens.shell.project) {
        row = row.child(with_rect(div().id("shell-checks"), || "shell:checks".into()).flex_none().cursor_pointer().text_color(l.c(tone)).hover(|s| s.text_color(l.c("text"))).child(text).on_click(cx.listener(|this, _, _, cx| open_panel(this, "checks", cx))));
    }
    row.into_any_element()
}
// The docks ----------------------------------------------------------------------------------------------------------------------

/// What the mouse has hold of. Every one keeps the layout it started from, so Esc (or the right button) puts it back.
enum Held {
    /// tabs on their way somewhere: `on` is the one pressed; `live` once it has moved enough to be a drag
    Tabs { ids: Vec<String>, on: String, start: (f32, f32), at: (f32, f32), live: bool, to: Option<Target>, /** already on show when it was pressed: folds away if it is not dragged */ again: bool },
    /// the edge between two panels
    Edge { bar: docking::Bar, from: Vec<Option<f32>>, start: (f32, f32), was: Dock },
    /// a loose group moved by its tabs' row (dropped on a guide it docks), or made bigger by its corner
    Move { on: String, start: (f32, f32), at: (f32, f32), from: (f32, f32, f32, f32), was: Dock, to: Option<Target> },
    Size { on: String, start: (f32, f32), from: (f32, f32, f32, f32), was: Dock },
    /// a slider of the Theme panel
    Slide(super::themes::Slide),
}
fn pt(p: Point<Pixels>) -> (f32, f32) { (f32::from(p.x), f32::from(p.y)) }
fn rule() -> docking::Rule { let s = crate::scale::s(); docking::Rule { scale: s, gap: gap(), strip: (Look::of(false).strip_h().0 * s * theme::style().density).round() } }
fn dock(app: &mut Backplane) -> &mut Dock { let text = &app.local.dock; app.screens.shell.dock.get_or_insert_with(|| Dock::read(text)) }
fn keep(app: &mut Backplane) { let t = dock(app).text(); if app.local.dock != t { app.local.dock = t; app.local.save(); } }
/// The room for the docks this frame: as measured last, and grown or shrunk with the window since, so nothing lags a window being resized.
fn area(app: &Backplane, window: &Window) -> R {
    let v = window.viewport_size(); let v = (f32::from(v.width), f32::from(v.height)); let (r, at) = app.screens.shell.area.get();
    let r = if at.0 > 0. { R { w: r.w + v.0 - at.0, h: r.h + v.1 - at.1, ..r } } else { let s = crate::scale::s(); R::new(0., 72. * s, v.0, v.1 - 72. * s) };
    R::new(r.x + gap(), r.y + gap(), (r.w - 2. * gap()).max(1.), (r.h - 2. * gap()).max(1.))
}
fn last_area(app: &Backplane) -> R { let (r, _) = app.screens.shell.area.get(); R::new(r.x + gap(), r.y + gap(), (r.w - 2. * gap()).max(1.), (r.h - 2. * gap()).max(1.)) }
fn change<T>(app: &mut Backplane, f: impl FnOnce(&mut Dock, &Plan, R, f32) -> T) -> T { let (p, a) = (app.screens.shell.plan.clone(), last_area(app)); let t = f(dock(app), &p, a, crate::scale::s()); keep(app); t }
/// Whether a panel can be seen now.
pub fn on_show(app: &Backplane, id: &str) -> bool { app.screens.shell.plan.body(id).is_some() }
/// Whether the renderer has a panel of its own on show beside the board.
pub fn render_docked(app: &Backplane) -> bool { app.screens.shell.on && app.screens.shell.there.contains("render") && on_show(app, "render") }
/// The hub is told which of the design's panels is looked at, as in the Classic interface (its keys and an agent's links go by it).
fn tell_open(app: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    let st = app.screens.mgmt.state(); if st["open"] == id || !(id.is_empty() || st["panels"].as_array().is_some_and(|p| p.iter().any(|p| p["id"] == id))) { return }
    let mut want = st.clone(); want["open"] = json!(id); app.screens.shell.seen_open = id.into(); super::mgmt::set(app, want, json!({"open": id}), cx);
}
fn current_view_kind(app: &Backplane, cx: &App) -> String {
    let k = kind(app, cx);
    match k.as_str() {
        "PCB" => "board".into(),
        "SCH" => "schematic".into(),
        "PCB_3D" => "3d".into(),
        _ => super::viewer::active_kind(&app.data["thread"]["viewer"], app.screens.rail_pending.as_deref()),
    }
}
fn activate_view(app: &mut Backplane, view_kind: &str, cx: &mut Context<Backplane>) {
    let cur = current_view_kind(app, cx);
    app.screens.shell.seen_view = view_kind.to_string();
    if cur == view_kind { return }
    if view_kind == "diff" { app.rail_press("diff", "", cx); }
    else { app.rail_press("view-kind", view_kind, cx); }
}
/// A panel brought to the front, opened or unfolded as it needs.
pub fn show(app: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    app.screens.shell.narrow_kept.insert(id.to_string());
    change(app, |d, p, a, s| d.show(id, p, a, s));
    if LOW.contains(&id) && id != "terminal" { tell_open(app, id, cx); } // i18n-ok: an id
    if let Some(vk) = docking::page_kind(id) { activate_view(app, vk, cx); }
    cx.notify();
}
fn close(app: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    change(app, |d, p, _, s| d.close(id, p, s)); if app.screens.shell.seen_open == id { tell_open(app, "", cx); }
    cx.notify();
}
/// Every panel on one side of the page put away to its strip, or all of them brought back.
fn side(app: &mut Backplane, at: docking::Side) {
    let p = app.screens.shell.plan.clone();
    let Some(page) = app.screens.shell.primary_view.as_deref().and_then(|id| p.of(id)).or_else(|| p.first_page()).map(|g| g.rect) else { return };
    let ids: Vec<String> = p.groups.iter().filter(|g| g.float.is_none() && if at == docking::Side::Left { g.rect.x + g.rect.w <= page.x } else { g.rect.x >= page.x + page.w }).map(|g| g.on.clone()).collect();
    change(app, |d, p, _, _| { let to = ids.iter().any(|i| p.of(i).is_some_and(|g| !g.folded)); for i in &ids { d.fold(i, to); } });
}
/// The mouse lets go of what it holds and everything is as it was before. False: it held nothing.
pub fn let_go(app: &mut Backplane) -> bool {
    let h = app.screens.shell.held.borrow_mut().take();
    match h { Some(Held::Slide(s)) => { super::themes::undo(app, s); true } Some(Held::Tabs { live, .. }) => live, Some(Held::Edge { was, .. } | Held::Move { was, .. } | Held::Size { was, .. }) => { *dock(app) = was; true } None => false }
}
/// The terminal's key (Ctrl+J, a backtick) while the docks are drawn: shown with the keyboard in it, or put away when it has it.
pub fn terminal(app: &mut Backplane, focused: bool, cx: &mut Context<Backplane>) -> bool {
    let on = on_show(app, "terminal"); if on && focused { if dock(app).folds("terminal") { change(app, |d, _, _, _| d.fold("terminal", true)); } else { close(app, "terminal", cx); } app.want_focus = true; false } else { show(app, "terminal", cx); true }
}

/// The mouse has hold of a slider.
pub fn hold(app: &mut Backplane, s: super::themes::Slide) { *app.screens.shell.held.borrow_mut() = Some(Held::Slide(s)); }

/// The mouse moved with something held.
fn moved(app: &mut Backplane, p: (f32, f32), cx: &mut Context<Backplane>) {
    let (plan, area, s) = (app.screens.shell.plan.clone(), last_area(app), crate::scale::s()); let there = app.screens.shell.there.clone(); let there = |t: &str| there.contains(t);
    let held = app.screens.shell.held.clone(); let mut h = held.borrow_mut(); let Some(h) = h.as_mut() else { return };
    match h {
        Held::Slide(s) => { let s = s.clone(); super::themes::slid(app, &s, p.0, cx); }
        Held::Tabs { ids, start, at, live, to, .. } => {
            *at = p; if !*live && (p.0 - start.0).hypot(p.1 - start.1) < 6. { return } *live = true;
            *to = target(app, &plan, area, ids, p, s);
        }
        Held::Edge { bar, from, start, was } => { let by = if bar.row { p.0 - start.0 } else { p.1 - start.1 }; let mut d = was.clone(); d.slide(bar, from, by, rule(), &there); *dock(app) = d; }
        Held::Move { on, start, at, from, to, .. } => {
            *at = p; let (x, y) = (from.0 + (p.0 - start.0) / s, from.1 + (p.1 - start.1) / s);
            if let Some(f) = dock(app).floats.iter_mut().find(|f| f.group.tabs.contains(on)) { f.at.0 = x; f.at.1 = y; }
            let ids = dock(app).group(on).map(|g| g.tabs.clone()).unwrap_or_default(); *to = target(app, &plan, area, &ids, p, s).filter(|t| !matches!(t, Target::Float(..)));
        }
        Held::Size { on, start, from, .. } => { let (w, h) = ((from.2 + (p.0 - start.0) / s).max(180.), (from.3 + (p.1 - start.1) / s).max(110.)); if let Some(f) = dock(app).floats.iter_mut().find(|f| f.group.tabs.contains(on)) { f.at.2 = w; f.at.3 = h; } }
    }
    cx.notify();
}
/// The group a drag is over: not the loose one that is itself being moved.
fn under<'a>(plan: &'a Plan, ids: &[String], p: (f32, f32)) -> Option<&'a Placed> { let g = plan.at(p)?; if g.float.is_some() && g.tabs.iter().all(|t| ids.contains(t)) { plan.groups.iter().find(|g| g.float.is_none() && g.rect.has(p)) } else { Some(g) } }
/// What letting go here would do.
fn target(app: &Backplane, plan: &Plan, area: R, ids: &[String], p: (f32, f32), s: f32) -> Option<Target> {
    let over = under(plan, ids, p);
    if let Some((_, t)) = docking::guides(plan, over, area, ids, s).into_iter().find(|(r, _)| r.has(p)) { return Some(t) }
    if let Some(g) = over.filter(|g| g.strip.has(p)) {
        let name = g.tabs.iter().find(|t| !ids.contains(t))?.clone(); let at = app.screens.shell.tab_at.borrow();
        let before = g.tabs.iter().filter(|t| !ids.contains(t)).find(|t| at.get(*t).is_some_and(|r| if g.upright { r.mid().1 > p.1 } else { r.mid().0 > p.0 })).cloned();
        return Some(Target::Tab { group: name, before })
    }
    if app.screens.shell.dock.as_ref().is_some_and(|d| d.takes_last_docked_page(ids)) { return None }
    Some(Target::Float(p.0 - 60. * s, p.1 - 14. * s))
}
/// The mouse button came up.
fn dropped(app: &mut Backplane, cx: &mut Context<Backplane>) {
    let Some(h) = app.screens.shell.held.borrow_mut().take() else { return };
    match h {
        Held::Tabs { ids, on, live: true, to: Some(to), .. } => { change(app, |d, p, a, s| d.drop_at(&ids, &on, &to, p, a, s)); }
        Held::Move { on, to: Some(to), .. } => { let ids = dock(app).group(&on).map(|g| g.tabs.clone()).unwrap_or_default(); change(app, |d, p, a, s| d.drop_at(&ids, &on, &to, p, a, s)); }
        Held::Tabs { on, again: true, .. } => { change(app, |d, _, _, _| d.fold(&on, true)); tell_open(app, "", cx); }
        Held::Tabs { on, live: false, .. } if docking::is_page(&on) => { show(app, &on, cx); back_to_canvas(app, cx); }
        Held::Tabs { .. } => {} Held::Slide(_) => app.local.save(), _ => keep(app),
    }
    cx.notify();
}

/// The docks of one frame, in the order they are drawn: panels in their places, then (ui.rs) the page, the frames of loose panels ui.rs fills
/// itself, the thread and the projects, the other loose ones, and what a drag shows over it all. The places are in the docks' own space.
#[derive(Default)]
pub struct Docks { pub low: Vec<AnyElement>, pub mid: Vec<AnyElement>, pub top: Vec<AnyElement>, pub over: Vec<AnyElement>, pub page: Option<R>, pub page_loose: bool, pub thread: Option<R>, pub projects: Option<R>, pub page_r: (f32, f32), pub thread_r: (f32, f32), pub projects_r: (f32, f32) }
/// Says where the thing it is in was drawn, to whatever drives the window.
fn spy(name: impl FnOnce() -> String) -> Option<AnyElement> { crate::art::rects_on().then(|| crate::art::probe_rect(name())) }
/// `d` at `r`.
pub fn put(d: Div, r: R) -> Div { d.absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)) }
/// `d` at `r` with optional concentric bottom-left / bottom-right corner radii.
pub fn put_corners(d: Div, r: R, (bl, br): (f32, f32)) -> Div {
    put(d, r).when(bl > 0., |d| d.rounded_bl(px(bl))).when(br > 0., |d| d.rounded_br(px(br)))
}

/// Secondary live body for an untethered `view:*` tab rendered side-by-side beside the primary hub-active viewer.
fn secondary_view_body(app: &mut Backplane, l: &Look, vk: &str, window: &mut Window, cx: &mut Context<Backplane>) -> AnyElement {
    let light = l.light;
    let mut choice = None;
    let body: Option<AnyElement> = match vk {
        "3d" => {
            let pane = app.studio_aside(window, cx);
            choice = pane.choice;
            pane.picture
        }
        "browser" => {
            let tid = app.data["thread"]["id"].as_str().and_then(|s| s.rsplit('|').next());
            app.screens.browser.as_ref()
                .filter(|(owner, _)| tid == Some(owner.as_str()))
                .map(|(_, page)| page.clone().into_any_element())
        }
        "files" if app.screens.shell.cached_files["rows"].is_array() => {
            let data = app.screens.shell.cached_files.clone();
            Some(super::filesui::files_body(cx, light, &data, &app.screens.files, None))
        }
        "diff" if app.screens.shell.cached_diff["files"].is_array() => {
            let data = app.screens.shell.cached_diff.clone();
            Some(super::viewer::diff_body(cx, &app.screens.reg, light, &data, None))
        }
        "review" if app.screens.shell.cached_review.is_object() => {
            let data = app.screens.shell.cached_review.clone();
            let reg = app.screens.reg.clone();
            Some(super::viewer::review_body(cx, &reg, &mut app.screens.parsed, "dock-view-review", light, &data, None, None, None))
        }
        "board" | "schematic" => {
            let want_prefix: &[&str] = if vk == "schematic" { &["1|"] } else { &["0|", "5|"] };
            let frame = app.screens.plot.frames.iter()
                .find(|(key, f)| want_prefix.iter().any(|p| key.starts_with(p)) && f.none.is_empty() && !f.chunks.is_empty())
                .map(|(_, f)| f.clone());
            frame.map(|f| {
                let slot = if vk == "schematic" { 1 } else { 2 };
                let reg = app.screens.reg.clone();
                let viewer = app.data["thread"]["viewer"].clone();
                let sheets = app.screens.plot.sheets.clone();
                let refs = app.screens.plot.sheet_refs.clone();
                let pv = &mut app.screens.plots[slot];
                super::viewer::plot_pane_inner(cx, light, slot, vk, &viewer, Some(&f), pv, false, &sheets, &refs, None, false, None, None, None, Some(&reg))
            })
        }
        _ => None,
    };
    let id_str = docking::page_id(vk);
    let kind_owned = vk.to_string();
    let content = body.unwrap_or_else(|| {
        let (_, label) = named(app, &[], &id_str);
        div().size_full().flex().flex_col().items_center().justify_center().gap(px(8.)).bg(l.c("panel")).text_color(l.c("dim"))
            .child(div().text_size(tpx(12.)).child(label))
            .child(l.key(div().id(SharedString::from(format!("shell-activate-{vk}"))).px(px(10.)).h(l.h(26.)).flex().items_center().gap(px(6.)).cursor_pointer(), false)
                .child(trs("Open"))
                .on_click(cx.listener(move |this, _, _, cx| { activate_view(this, &kind_owned, cx); cx.notify(); })))
            .into_any_element()
    });
    let content = super::viewer::under_choice(choice, content);
    let click_kind = vk.to_string();
    div().size_full().relative().overflow_hidden().flex().flex_col()
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            // Clicking into a secondary board/schematic/unloaded view hands primary focus to it;
            // interactive 3D/Browser/Files/Diff/Review panes stay directly usable side-by-side.
            if matches!(click_kind.as_str(), "board" | "schematic" | "mech" | "gerbers" | "simulation") {
                activate_view(this, &click_kind, cx);
                cx.notify();
            }
        }))
        .child(content)
        .into_any_element()
}

/// Whether the available dock room is narrow enough to trigger transient folding (by window and text size, never by a dragged width).
fn narrow_room(area: R, scale: f32, has_page: bool) -> (bool, bool) {
    let (uw, uh) = (area.w / scale, area.h / scale);
    (uw < if has_page { 960. } else { 680. }, has_page && uh < 680.)
}

/// Transiently fold side panels when the window/text room is too tight.
/// Triggered only by room (`narrow_room`), never by a user-dragged width in a wide window.
/// Never folds a panel in `protected` (person-opened or focused) or the docked page; when a protected panel stays open, folds an unprotected side panel in its place.
/// Never mutates the saved dock layout.
fn narrow_fold(dock: &Dock, plan: &Plan, area: R, rule: docking::Rule, has_page: bool, protected: &BTreeSet<String>, is: &dyn Fn(&str) -> bool) -> Option<Plan> {
    let (tight_w, tight_h) = narrow_room(area, rule.scale, has_page);
    if !tight_w && !tight_h { return None }
    let mut tmp = dock.clone();
    let mut cur = plan.clone();
    let mut changed = false;
    let can_fold = |d: &Dock, id: &str| !protected.contains(id) && d.folds(id);
    if !has_page {
        if tight_w && can_fold(&tmp, "projects") && cur.body("projects").is_some_and(|p| p.w < 180. * rule.scale || cur.body("thread").is_some_and(|t| t.w < 260. * rule.scale)) {
            tmp.fold("projects", true);
            cur = tmp.plan(area, rule, is);
            changed = true;
        }
        return changed.then_some(cur);
    }
    if tight_w {
        let mins: &[(&str, f32)] = &[("projects", 180.), ("layers", 160.), ("outline", 160.), ("inspector", 160.), ("thread", 270.)];
        for &(id, min_w) in mins {
            if can_fold(&tmp, id) && cur.body(id).is_some_and(|b| b.w < min_w * rule.scale) {
                tmp.fold(id, true);
                cur = tmp.plan(area, rule, is);
                changed = true;
            }
        }
        // If the person opened a panel while narrow and it is still squeezed, fold an unprotected side panel in its place (never the page).
        if mins.iter().any(|&(id, min_w)| protected.contains(id) && cur.body(id).is_some_and(|b| b.w < min_w * rule.scale)) {
            for &(id, _) in mins {
                if can_fold(&tmp, id) && cur.body(id).is_some() {
                    tmp.fold(id, true);
                    cur = tmp.plan(area, rule, is);
                    changed = true;
                }
            }
        }
    }
    if tight_h && cur.body("inspector").is_some() && cur.body("thread").is_some_and(|t| t.h < 380. * rule.scale) {
        if can_fold(&tmp, "inspector") {
            tmp.fold("inspector", true);
            cur = tmp.plan(area, rule, is);
            changed = true;
        } else if can_fold(&tmp, "thread") {
            tmp.fold("thread", true);
            cur = tmp.plan(area, rule, is);
            changed = true;
        }
    }
    changed.then_some(cur)
}

pub fn docks(app: &mut Backplane, has_page: bool, window: &mut Window, cx: &mut Context<Backplane>) -> Docks {
    let l = Look::of(app.light()); let k = kind(app, cx); let area = area(app, window); let s = crate::scale::s();
    super::mgmt::watch(app); super::mgmt::plan_pending(app, cx);
    // Keep per-thread snapshots of Files / Diff / Review so untethered side-by-side tabs stay live.
    let tid = app.data["thread"]["id"].as_str().unwrap_or("").to_string();
    if tid != app.screens.shell.cache_thread {
        app.screens.shell.cache_thread = tid;
        app.screens.shell.cached_files = Value::Null;
        app.screens.shell.cached_diff = Value::Null;
        app.screens.shell.cached_review = Value::Null;
        app.screens.shell.seen_view.clear();
    }
    if app.data["thread"]["viewer"]["files"].is_object() { app.screens.shell.cached_files = app.data["thread"]["viewer"]["files"].clone(); }
    if app.data["thread"]["diff"].is_object() { app.screens.shell.cached_diff = app.data["thread"]["diff"].clone(); }
    if app.data["thread"]["viewer"]["review"].is_object() { app.screens.shell.cached_review = app.data["thread"]["viewer"]["review"].clone(); }
    // what there is now
    let ms = app.screens.mgmt.state(); let design: Vec<(String, String)> = ms["panels"].as_array().into_iter().flatten().map(|p| (crate::string(p, "id"), crate::string(p, "label"))).collect();
    let mut there: BTreeSet<String> = ["projects", "thread", "theme"].into_iter().map(str::to_string).collect(); // i18n-ok: ids
    let hub_at = if has_page { current_view_kind(app, cx) } else { String::new() };
    if has_page {
        let viewer = app.data["thread"]["viewer"].clone();
        let sim = crate::viewers::kicad_pane::rail_simulation(&viewer, true).is_some();
        for r in crate::ui::rail_rows(&viewer, sim) {
            if r.state == "disabled" || r.fold || r.group == "tools" || crate::ui::rail_row_hidden(r.group) || matches!(r.id, "terminal" | "split") { continue }
            let vid = docking::page_id(r.id);
            dock(app).meet(&vid);
            there.insert(vid);
        }
        if !hub_at.is_empty() {
            let vid = docking::page_id(&hub_at);
            dock(app).meet(&vid);
            there.insert(vid);
        }
        there.insert("terminal".into());
        if k == "PCB" { there.insert("layers".into()); there.insert("render".into()); }
        if matches!(k.as_str(), "PCB" | "SCH") { there.extend(["outline".to_string(), "inspector".to_string()]); } // i18n-ok: ids
    }
    for (id, _) in &design {
        dock(app).meet(id);
        // Without a design page open, keep folded bottom panels out of the layout so no stray upright strip sits between Projects and Agent.
        if has_page || dock(app).group(id).is_some_and(|g| !g.folded) { there.insert(id.clone()); }
    }
    app.screens.shell.there = there.clone();
    // Sync hub viewer changes (hotkeys, palette, links, agent viewer_show) to the matching `view:*` dock tab.
    if has_page && !hub_at.is_empty() && hub_at != app.screens.shell.seen_view {
        app.screens.shell.seen_view = hub_at.clone();
        let vid = docking::page_id(&hub_at);
        if !dock(app).group(&vid).is_some_and(|g| g.on == vid && !g.folded) {
            change(app, |d, p, a, s| d.show(&vid, p, a, s));
        }
    }
    // a design panel the hub was asked for elsewhere (a key, an agent's link) comes to the front, one shut there folds away
    let open = ms["open"].as_str().unwrap_or("").to_string();
    if ms.is_object() && open != app.screens.shell.seen_open {
        let was = std::mem::replace(&mut app.screens.shell.seen_open, open.clone());
        if !open.is_empty() { change(app, |d, p, a, s| d.show(&open, p, a, s)); there.insert(open.clone()); app.screens.shell.there = there.clone(); }
        else if on_show(app, &was) { change(app, |d, _, _, _| d.fold(&was, true)); }
    }
    let is = |t: &str| there.contains(t);
    let mut plan = dock(app).plan(area, rule(), &is);
    let mut hide_bars = false;
    let mut active_dock: Option<Dock> = None;
    if !has_page && plan.body("thread").is_none() {
        // e.g. "Board only" layout when no board is open: transiently unfold Agent so the main workspace is never blank.
        let mut tmp = dock(app).clone(); tmp.max = None; tmp.show("thread", &plan, area, s);
        plan = tmp.plan(area, rule(), &is); active_dock = Some(tmp); hide_bars = true;
    }
    let (tight_w, tight_h) = narrow_room(area, s, has_page);
    if !tight_w && !tight_h { app.screens.shell.narrow_kept.clear(); }
    let mut protected = app.screens.shell.narrow_kept.clone();
    if app.input.focus_handle(cx).is_focused(window) && !app.input.read(cx).content.is_empty() {
        protected.insert("thread".into());
    }
    if let Some(folded) = narrow_fold(active_dock.as_ref().unwrap_or_else(|| dock(app)), &plan, area, rule(), has_page, &protected, &is) {
        plan = folded;
    }
    // the terminal runs while its panel is on show; opened by something else, its panel comes to the front
    if has_page && !app.screens.term.is_remote() {
        let (open, was) = (app.screens.term.open, app.screens.shell.term_was);
        if open && !was && plan.body("terminal").is_none() { change(app, |d, p, a, s| d.show("terminal", p, a, s)); plan = dock(app).plan(area, rule(), &is); }
        let on = plan.body("terminal").is_some(); if on != open { app.term_quiet(on, cx); }
        app.screens.shell.term_was = app.screens.term.open;
        let at = plan.body("terminal").map(|r| (r.x, r.y, r.w, r.h)); if app.screens.term.place != at { app.screens.term.place = at; let me = cx.entity(); cx.defer(move |cx| me.update(cx, |_, cx| cx.notify())); }
    } else if !has_page {
        app.screens.term.place = None;
        app.screens.shell.term_was = false;
    }
    let plan = std::rc::Rc::new(plan); app.screens.shell.plan = plan.clone();
    // Choose which visible `view:*` dock group hosts the live hub-bound `viewer_part`.
    let primary_view: Option<String> = if has_page {
        let hub_vid = (!hub_at.is_empty()).then(|| docking::page_id(&hub_at));
        if let Some(vid) = hub_vid.filter(|id| plan.body(id).is_some()) {
            Some(vid)
        } else {
            plan.groups.iter().find(|g| docking::is_page(&g.on) && !g.folded && g.body.h > 0.).map(|g| g.on.clone())
        }
    } else { None };
    app.screens.shell.primary_view = primary_view.clone();
    let (o, _) = app.screens.shell.area.get(); let o = if app.screens.shell.area.get().1.0 > 0. { (o.x, o.y) } else { (area.x - gap(), area.y - gap()) };
    let here = |r: R| R { x: r.x - o.0, y: r.y - o.1, ..r };
    let outer_r = window_corner_radius(window); let inset = gap();
    let body_radii = |id: &str| {
        if plan.of(id).is_some_and(|g| g.float.is_some()) { (0., 0.) }
        else { plan.body(id).map_or((0., 0.), |b| dock_bottom_radii(b, area, outer_r, inset)) }
    };
    let page_loose = primary_view.as_deref().is_some_and(|id| plan.of(id).is_some_and(|g| g.float.is_some()));
    let mut out = Docks {
        page: primary_view.as_deref().and_then(|id| plan.body(id).map(here)), page_loose,
        thread: plan.body("thread").map(here), projects: plan.body("projects").map(here),
        page_r: primary_view.as_deref().map_or((0., 0.), body_radii), thread_r: body_radii("thread"), projects_r: body_radii("projects"),
        ..Default::default()
    };

    let gone = app.screens.shell.held.borrow().as_ref().and_then(|h| match h { Held::Tabs { live: true, on, .. } => Some(on.clone()), _ => None });
    for g in &plan.groups {
        let name = SharedString::from(format!("dock-{}", g.on)); let loose = g.float.is_some();
        let is_primary_page = Some(&g.on) == primary_view.as_ref();
        let strip = strip(app, &l, g, &design, &name, gone.as_deref(), cx);
        let body: Option<AnyElement> = if g.folded { None } else if is_primary_page { None } else if let Some(vk) = docking::page_kind(&g.on) {
            Some(secondary_view_body(app, &l, vk, window, cx))
        } else { match g.on.as_str() {
            "thread" | "projects" => None, // i18n-ok: ids
            "theme" => Some(super::themes::panel(app, &l, cx)), "layers" => Some(layers(app, &l, cx)), "outline" => Some(outline(app, &l, cx)), "inspector" => Some(inspector(app, cx)),
            "render" => Some(app.studio_docked(window, cx)), // i18n-ok: an id
            "terminal" => { let t = crate::screens::badge::from_machine(&app.data["thread"]["mark"], &crate::string(&app.data["thread"], "title")); app.screens.term.open.then(|| super::term::docked_view(cx, window, l.light, &app.local, &t, &app.screens.term)) }
            id => { let id = id.to_string(); Some(super::mgmt::panel_body(app, &id, l.light, cx)) }
        } };
        let probe = g.on.clone(); let r = here(g.rect);
        let corners = if loose { (0., 0.) } else { dock_bottom_radii(g.rect, area, outer_r, inset) };
        let mut f = put_corners(div(), r, corners).group(name.clone()).flex().flex_col().overflow_hidden().bg(l.floor()).children(spy(move || format!("shell:group:{probe}"))).child(strip)
            .children(body.map(|b| div().flex_1().min_h_0().w_full().relative().overflow_hidden().flex().flex_col().child(b)));
        let c = l.panel(); f.style().refine(&c.base); f = f.children(c.marks);
        if loose {
            // a loose panel stands on an edge of its own; its corner makes it bigger
            let on = g.on.clone(); f = f.occlude();
            let frame = put(div(), R::new(r.x - 1., r.y - 1., r.w + 2., r.h + 2.)).bg(l.rim_on()).shadow_lg().occlude().into_any_element();
            let sizing = matches!(&*app.screens.shell.held.borrow(), Some(Held::Size { on: held_on, .. }) if *held_on == g.on);
            let accent = l.c("accent");
            let grip = put(div(), R::new(r.x + r.w - 14. * s, r.y + r.h - 14. * s, 14. * s, 14. * s)).cursor(CursorStyle::ResizeUpLeftDownRight)
                .opacity(if sizing { 1. } else { 0.48 }).hover(|st| st.opacity(1.))
                .child(canvas(|_, _, _| {}, move |b, _, w, _| {
                    let leg = (10. * s).min(f32::from(b.size.width) - 2.).max(6.);
                    let (x2, y2) = (b.origin.x + b.size.width - px(1.), b.origin.y + b.size.height - px(1.));
                    let mut p = PathBuilder::fill();
                    p.move_to(point(x2, y2 - px(leg)));
                    p.line_to(point(x2, y2));
                    p.line_to(point(x2 - px(leg), y2));
                    p.close();
                    if let Ok(path) = p.build() { w.paint_path(path, accent); }
                }).size_full())
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| { cx.stop_propagation(); let was = dock(this).clone(); if let Some(f) = was.floats.iter().find(|f| f.group.tabs.contains(&on)) { let from = f.at; *this.screens.shell.held.borrow_mut() = Some(Held::Size { on: on.clone(), start: pt(e.position), from, was }); cx.notify(); } })).into_any_element();
            let to = if matches!(g.on.as_str(), "thread" | "projects") || is_primary_page { &mut out.mid } else { &mut out.top }; to.push(frame); to.push(f.into_any_element()); out.top.push(grip); // i18n-ok: ids
        } else {
            let (bl, br) = corners;
            let frame_corners = (if bl > 0. { bl + 1. } else { 0. }, if br > 0. { br + 1. } else { 0. });
            let t = l.st().fine; if t.frame > 0. { out.low.push(put_corners(div().rounded(l.r(1.)), R::new(r.x - 1., r.y - 1., r.w + 2., r.h + 2.), frame_corners).bg(l.lit("panel", t.frame)).into_any_element()); }
            if l.st().edge > 0. { out.low.push(put_corners(div().rounded(l.r(1.)), R::new(r.x - 1., r.y - 1., r.w + 2., r.h + 2.), frame_corners).bg(l.grad(mix(l.c("line"), l.c("accent"), l.st().edge), l.c("line"))).into_any_element()); }
            out.low.push(f.into_any_element());
            // the page, the thread and the projects are drawn over their panels: the frame once more over them
            if (is_primary_page || matches!(g.on.as_str(), "thread" | "projects")) && !g.folded { let c = l.panel(); if !c.marks.is_empty() { out.top.push(put(div(), r).children(c.marks).into_any_element()); } } // i18n-ok: ids
        }
    }
    // the edges between panels
    for (n, b) in plan.bars.iter().enumerate().filter(|_| !hide_bars) {
        let r = here(b.rect); let wide = if b.row { R::new(r.x - 3., r.y, r.w + 6., r.h) } else { R::new(r.x, r.y - 3., r.w, r.h + 6.) }; let (bar, tag) = (b.clone(), SharedString::from(format!("dock-edge-{n}")));
        let now = matches!(&*app.screens.shell.held.borrow(), Some(Held::Edge { bar, .. }) if bar.path == b.path && bar.b == b.b); let path = b.path.iter().map(usize::to_string).collect::<Vec<_>>().join("."); let at = b.b;
        out.top.push(put(div(), wide).group(tag.clone()).cursor(if b.row { CursorStyle::ResizeLeftRight } else { CursorStyle::ResizeUpDown }).children(spy(move || format!("shell:edge:{path}:{at}")))
            .child(div().absolute().map(|d| if b.row { d.left(px(2. + gap() / 2.)).w(px(2.)).top_0().bottom_0() } else { d.top(px(2. + gap() / 2.)).h(px(2.)).left_0().right_0() }).when(now, |d| d.bg(l.c("accent"))).group_hover(tag, |s| s.bg(l.c("accent"))))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation(); let (a, there) = (last_area(this), this.screens.shell.there.clone()); let is = |t: &str| there.contains(t); let was = dock(this).clone(); let from = was.sizes(&bar.path, a, rule(), &is);
                if e.click_count == 2 { this.screens.shell.held.borrow_mut().take(); dock(this).even(&bar, &from, rule(), &is); keep(this); cx.notify(); return }
                *this.screens.shell.held.borrow_mut() = Some(Held::Edge { bar: bar.clone(), from, start: pt(e.position), was }); cx.notify();
            })).into_any_element());
    }
    // what the mouse does while it holds something, wherever it goes: the button went down in our window, so its moves come here over KiCad's too
    let (held, me, room) = (app.screens.shell.held.clone(), cx.entity().downgrade(), app.screens.shell.area.clone()); let v = window.viewport_size(); let v = (f32::from(v.width), f32::from(v.height)); let me2 = cx.entity().downgrade();
    out.over.push(canvas(move |b, _, cx| {
        let r = R::new(f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height));
        if room.get() != (r, v) { let moved = room.get().1 != v || room.get().0 != r; room.set((r, v)); if moved { let me = me2.clone(); cx.defer(move |cx| { let _ = me.update(cx, |_, cx| cx.notify()); }); } }
    }, move |_, _, window, _| {
        if let Some(h) = held.borrow().as_ref() { window.set_window_cursor_style(match h { Held::Edge { bar, .. } => if bar.row { CursorStyle::ResizeLeftRight } else { CursorStyle::ResizeUpDown }, Held::Size { .. } => CursorStyle::ResizeUpLeftDownRight, Held::Slide(_) => CursorStyle::ResizeLeftRight, Held::Tabs { live: false, .. } => CursorStyle::PointingHand, _ => CursorStyle::ClosedHand }); }
        let (h, m) = (held.clone(), me.clone());
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || h.borrow().is_none() { return }
            let up = e.pressed_button != Some(MouseButton::Left); let p = pt(e.position); // (let go outside every window: the drop is where it was)
            let _ = m.update(cx, |this, cx| if up { dropped(this, cx) } else { moved(this, p, cx) }); cx.stop_propagation();
        });
        let (h, m) = (held.clone(), me.clone());
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || e.button != MouseButton::Left || h.borrow().is_none() { return }
            let still = matches!(&*h.borrow(), Some(Held::Tabs { live: false, .. })); let _ = m.update(cx, |this, cx| dropped(this, cx)); if !still { cx.stop_propagation(); }
        });
        window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || e.button != MouseButton::Right || held.borrow().is_none() { return }
            let _ = me.update(cx, |this, cx| { let_go(this); cx.notify(); }); cx.stop_propagation();
        });
    }).absolute().inset_0().into_any_element());
    // a drag: what it would do, the marks to drop on, and the tab at the pointer
    let shown = match &*app.screens.shell.held.borrow() { Some(Held::Tabs { ids, on, at, live: true, to, .. }) => Some((ids.clone(), on.clone(), *at, to.clone(), true)), Some(Held::Move { on, at, to, start, .. }) if at != start => Some((app.screens.shell.dock.as_ref().and_then(|d| d.group(on)).map(|g| g.tabs.clone()).unwrap_or_default(), on.clone(), *at, to.clone(), false)), _ => None };
    if let Some((ids, on, at, to, tag)) = shown {
        if let Some(t) = &to {
            let mut d = dock(app).clone(); d.max = None;
            if d.drop_at(&ids, &on, t, &plan, area, s) { if let Some(g) = d.plan(area, rule(), &is).of(&on) {
                let r = here(g.rect); out.over.push(put(div(), r).occlude().rounded(l.r(3.)).bg(l.c("accent").opacity(0.2)).border_2().border_color(l.c("accent")).children(spy(|| "shell:drop".into())).into_any_element());
                if let Target::Tab { before, .. } = t { if let (Some(x), Some(o)) = (before.as_ref().and_then(|b| app.screens.shell.tab_at.borrow().get(b).copied()), plan.of(before.as_deref().unwrap_or(""))) { let x = here(x); out.over.push(put(div(), if o.upright { R::new(x.x, x.y - 1., x.w, 3.) } else { R::new(x.x - 1., x.y, 3., x.h) }).bg(l.c("accent")).into_any_element()); } }
            } }
        }
        for (r, t) in docking::guides(&plan, under(&plan, &ids, at), area, &ids, s) {
            let on = to.as_ref() == Some(&t); let (side, edge) = match &t { Target::Beside { side, .. } => (Some(*side), false), Target::Edge(side) => (Some(*side), true), _ => (None, false) };
            let q = here(r); let w = q.w - 14. * s; let (a, b) = (l.c(if on { "on-accent" } else { "accent" }), l.c(if on { "on-accent" } else { "dim" }));
            // a small window with the part that would be taken filled in
            let part = |d: Div| match side { None => d.inset_0(), Some(docking::Side::Left) => d.left_0().top_0().bottom_0().w(relative(if edge { 0.3 } else { 0.5 })), Some(docking::Side::Right) => d.right_0().top_0().bottom_0().w(relative(if edge { 0.3 } else { 0.5 })), Some(docking::Side::Top) => d.left_0().right_0().top_0().h(relative(if edge { 0.3 } else { 0.5 })), Some(docking::Side::Bottom) => d.left_0().right_0().bottom_0().h(relative(if edge { 0.3 } else { 0.5 })) };
            let name = format!("shell:guide:{}", match &t { Target::Beside { side, .. } => format!("{side:?}"), Target::Edge(side) => format!("Edge{side:?}"), _ => "Tab".into() }); // i18n-ok: ids
            let box_ = put(div(), q).occlude().shadow_lg(); let box_ = if on { l.fill(box_, "accent") } else { l.key(box_, false) };
            out.over.push(box_.absolute().flex().items_center().justify_center().children(spy(move || name)).child(div().relative().w(px(w)).h(px(w)).border_1().border_color(b).child(part(div().absolute()).bg(a.opacity(if on { 0.9 } else { 0.7 })))).into_any_element());
        }
        if tag {
            let (icon, label) = named(app, &design, &on); let label = if ids.len() > 1 { format!("{label} +{}", ids.len() - 1) } else { label }; let p = here(R::new(at.0 + 14., at.1 + 16., 0., 0.)); // i18n-ok: a count
            out.over.push(l.boxed(div().absolute().left(px(p.x)).top(px(p.y)), l.shade("panel", 0.07), l.rim_on()).absolute().occlude().h(l.h(28.)).px(px(10.)).flex().items_center().gap(px(6.)).map(theme::heads).font_weight(FontWeight::SEMIBOLD).shadow_lg().child(l.ic(icon, 13., "accent")).child(one_line(label).relative().max_w(tpx(220.))).into_any_element());
        }
    }
    out
}
/// A panel's mark and name.
fn named(app: &Backplane, design: &[(String, String)], id: &str) -> (&'static str, String) {
    match id { // i18n-ok: ids
        "view:board" => ("circuit-board", trs("Board")), "view:schematic" => ("cpu", trs("Schematic")), "view:3d" => ("box", trs("3D")), // i18n-ok: ids
        "view:mech" => ("wrench", trs("Mech")), "view:gerbers" => ("layers", trs("Gerbers")), "view:simulation" => ("gauge", trs("Simulation")), // i18n-ok: ids
        "view:files" => ("folder", trs("Files")), "view:diff" => ("diff", trs("Diff")), "view:review" => ("circle-check", trs("Review")), "view:browser" => ("globe", trs("Browser")), // i18n-ok: ids
        "layers" => ("layers", trs("Layers")), "outline" => ("list-tree", trs("Outline")), "inspector" => ("sliders", trs("Inspector")), "render" => ("box", trs("Render")), "projects" => ("folder", trs("Projects")), "terminal" => ("terminal", trs("Terminal")), "theme" => ("contrast", trs("Theme")), // i18n-ok: ids
        "thread" => { // i18n-ok: an id
            if let Some(p) = app.project_page.as_deref().and_then(|p| super::projects::find(&app.data, p)) {
                let t = crate::string(p, "title");
                ("folder", if t.is_empty() { trs("Project") } else { crate::streamer::project_shown(&t) })
            } else if matches!(app.data["bot"]["kind"].as_str(), Some("room" | "remote")) {
                let t = crate::string(&app.data["bot"], "name");
                ("message-square", if t.is_empty() { trs("Agent") } else { t })
            } else { ("message-square", trs("Agent")) }
        }
        _ => (match id { "checks" => "circle-check", "bom" => "table", "plan" => "square-pen", "fab" => "shopping-cart", _ => "clock" }, design.iter().find(|p| p.0 == id).map_or_else(String::new, |p| trs(&p.1))), // i18n-ok: ids
    }
}
/// The name a tab is known by to whatever drives the window.
fn tag_of(id: &str) -> String {
    if let Some(vk) = docking::page_kind(id) { return format!("page:{vk}") }
    match id { "layers" => "left:Layers".into(), "outline" => "left:Outline".into(), "projects" => "left:Projects".into(), "thread" => "right:thread".into(), "inspector" => "right:inspector".into(), _ => format!("panel:{id}") } // i18n-ok: ids
}
/// Remembers where a tab is drawn, for a drop between two.
fn spot(app: &Backplane, id: &str) -> AnyElement { let (at, id) = (app.screens.shell.tab_at.clone(), id.to_string()); canvas(move |b, _, _| { at.borrow_mut().insert(id, R::new(f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))); }, |_, _, _, _| {}).absolute().inset_0().into_any_element() }

/// At this width the thread's header row has room for its title (ui.rs).
pub fn title_in_head(w: f32) -> bool { w >= 460. * crate::scale::s() }
/// The open thread's title for the free end of its panel's strip, where the header row under it is too narrow to say it. Not where the tab
/// already names what is open (a project, a room).
fn title_beside(app: &Backplane, w: f32) -> Option<String> {
    if title_in_head(w) || app.project_page.is_some() || !app.data["bot"].is_null() { return None }
    Some(crate::string(&app.data["thread"], "title")).filter(|t| !t.is_empty())
}
/// A group's row of tabs. Every tab (including Board, Schematic, 3D, Files, Diff, Review, Browser) is independent:
/// click selects it, drag moves/splits/floats it anywhere, double-click maximizes it, middle-click or × closes it.
fn strip(app: &mut Backplane, l: &Look, g: &Placed, design: &[(String, String)], name: &SharedString, gone: Option<&str>, cx: &mut Context<Backplane>) -> AnyElement {
    let whole = g.on.clone(); let filled = app.screens.shell.dock.as_ref().is_some_and(|d| d.max.is_some());
    let can_fold = g.float.is_none() && !filled && app.screens.shell.dock.as_ref().is_some_and(|d| d.folds(&g.on));
    let grab = cx.listener(move |this: &mut Backplane, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Backplane>| {
        if e.click_count == 2 { this.screens.shell.held.borrow_mut().take(); let id = whole.clone(); if dock(this).folds(&id) && this.screens.shell.plan.of(&id).is_some_and(|g| g.folded) { this.screens.shell.narrow_kept.insert(id.clone()); change(this, |d, _, _, _| d.fold(&id, false)); } else { change(this, |d, _, _, _| d.fill(&id)); } cx.notify(); return }
        if dock(this).max.is_some() { return }
        let was = dock(this).clone(); let Some(ids) = was.group(&whole).map(|g| g.tabs.clone()) else { return }; let start = pt(e.position);
        let h = match was.floats.iter().find(|f| f.group.tabs.contains(&whole)) { Some(f) => Held::Move { on: whole.clone(), start, at: start, from: f.at, to: None, was: was.clone() }, None => Held::Tabs { ids, on: whole.clone(), start, at: start, live: false, to: None, again: false } };
        *this.screens.shell.held.borrow_mut() = Some(h);
    });
    let apart = l.strip_h().1; let mut row = div().id(SharedString::from(format!("shell-strip-{}", g.on))).flex_none().relative().overflow_hidden().flex().when(!g.upright, |d| d.gap(px(apart))).when(g.upright, |d| d.flex_col().w_full().h_full().bg(l.tools())).when(!g.upright, |d| d.h(px(g.strip.h.min(rule().strip))).w_full().items_center().bg(l.strip())).on_mouse_down(MouseButton::Left, grab);
    let compact_tabs = !g.upright && g.tabs.len() > 1 && g.strip.w / crate::scale::s() < (g.tabs.len() as f32) * 86.;
    let mut tabs_row = (!g.upright).then(|| div().id(SharedString::from(format!("shell-tabs-{}", g.on))).h_full().flex_shrink().min_w_0().flex().gap(px(apart)).overflow_x_scroll());
    for id in &g.tabs {
        let on = *id == g.on && !g.folded; let faint = gone == Some(id.as_str());
        let (icon, label) = named(app, design, id); let tag = tag_of(id); let close_id = id.clone();
        if g.upright {
            row = row.child(with_rect(div().id(SharedString::from(format!("shell-{tag}"))), { let tag = tag.clone(); move || format!("shell:{tag}") }).relative().flex_none().w_full().h(px(g.strip.w + 4.)).flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(l.shade("panel", 0.1)))
                .when(faint, |d| d.opacity(0.45)).tooltip(crate::keys::tip(&label, "", l.light)).child(spot(app, id)).child(l.ic(icon, 15., "dim")).on_mouse_down(MouseButton::Left, press_tab(id.clone(), cx)));
            continue
        }
        let badge = super::mgmt::badge(&app.screens.mgmt.data(id));
        let last_page = docking::is_page(id) && app.screens.shell.dock.as_ref().is_some_and(|d| d.takes_last_docked_page(&[id.clone()]));
        let closable = !matches!(id.as_str(), "thread" | "projects") && !last_page; // i18n-ok: panel ids (fold with chevron or toggle in Window menu)
        let icon_only = compact_tabs && !on && !icon.is_empty();
        let tab_label = if icon_only { String::new() } else { label.clone() };
        let mut t = tab(l, tag, icon, tab_label, on, g.tabs.first() == Some(id)).flex_none().when(icon_only, |d| d.px(px(7.)).tooltip(crate::keys::tip(&label, "", l.light))).child(spot(app, id)).when(faint, |d| d.opacity(0.45)).on_mouse_down(MouseButton::Left, press_tab(id.clone(), cx))
            .when(closable, |d| d.on_mouse_down(MouseButton::Middle, cx.listener({ let id = id.clone(); move |this, _, _, cx| { cx.stop_propagation(); close(this, &id, cx) } })))
            .children(badge.map(|(n, tone)| div().relative().flex_none().text_color(l.c(tone)).font_weight(FontWeight::BOLD).child(n)));
        if id == "thread" { t = t.on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| { let items = this.title_menu(); if !items.is_empty() { this.ctx_open(e.position, items, cx); } })); }
        if on && closable { t = t.pr(px(5.)).child(mini(l, format!("close:{id}"), "x", "Close (it is in the Window menu)", name).relative().size(l.h(16.)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); close(this, &close_id, cx) }))); } // i18n-ok: drawn through trs
        if let Some(tr) = tabs_row.take() { tabs_row = Some(tr.child(t)); }
    }
    if g.upright { return row.child(div().flex_1()).into_any_element() }
    if let Some(tr) = tabs_row { row = row.child(tr); }
    // empty strip space drags the whole group (the thread's own title lives in its header row below, never here where it looks like a second tab)
    let titled = (g.on == "thread" && !g.folded).then(|| title_beside(app, g.body.w)).flatten(); // i18n-ok: an id
    row = row.child(div().flex_1().min_w(px(8.)).h_full().overflow_hidden().flex().items_center().children(titled.map(|t| with_rect(div().id("shell-strip-title"), || "shell:strip-title".into()).min_w_0().pl(px(8.)).text_size(tpx(12.)).text_color(l.c("dim")).tooltip(crate::keys::tip_raw(&t, "", l.light)).child(one_line(t)))));
    let (a, b) = (g.on.clone(), g.on.clone()); let stop = |_: &MouseDownEvent, _: &mut Window, cx: &mut App| cx.stop_propagation();
    if can_fold { let to = !g.folded; row = row.child(mini(l, format!("fold:{}", g.on), if g.folded { "chevron-up" } else { "chevron-down" }, if g.folded { "Unfold" } else { "Fold to its tabs" }, name).on_mouse_down(MouseButton::Left, stop).on_click(cx.listener(move |this, _, _, cx| { if to { this.screens.shell.narrow_kept.remove(&a); } else { this.screens.shell.narrow_kept.insert(a.clone()); } change(this, |d, _, _, _| d.fold(&a, to)); if to { tell_open(this, "", cx); } cx.notify(); }))); } // i18n-ok: drawn through trs
    if !g.folded { row = row.child(mini(l, format!("fill:{}", g.on), if filled { "minimize" } else { "maximize" }, if filled { "Back among the other panels" } else { "Fill the window" }, name).when(filled, |d| d.visible()).on_mouse_down(MouseButton::Left, stop).on_click(cx.listener(move |this, _, _, cx| { change(this, |d, _, _, _| d.fill(&b)); cx.notify(); }))); } // i18n-ok: drawn through trs
    row.child(div().flex_none().w(px(4.))).into_any_element()
}
/// The mouse goes down on a tab: it is shown at once, and is the mouse's to take away.
/// For `view:*` tabs, switching the hub's active viewer waits until mouse-up when not dragged so dragging another view out to split never flickers KiCad.
fn press_tab(id: String, cx: &mut Context<Backplane>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this: &mut Backplane, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Backplane>| {
        cx.stop_propagation(); let shown = on_show(this, &id);
        if e.click_count == 2 { this.screens.shell.held.borrow_mut().take(); change(this, |d, _, _, _| d.fill(&id)); cx.notify(); return }
        // one along the bottom that is on show folds away when it is pressed again, as those tabs always have
        let p = this.screens.shell.plan.clone(); let low = LOW.contains(&id.as_str()) && p.of(&id).is_some_and(|g| g.tabs.iter().all(|t| !docking::is_page(t) && !matches!(t.as_str(), "thread" | "inspector" | "layers" | "outline" | "projects")));
        let again = shown && low && dock(this).folds(&id) && dock(this).max.is_none();
        if !again && !docking::is_page(&id) { show(this, &id, cx); if !matches!(id.as_str(), "thread" | "projects" | "terminal") { back_to_canvas(this, cx); } } // i18n-ok: ids
        if dock(this).max.is_none() { let start = pt(e.position); *this.screens.shell.held.borrow_mut() = Some(Held::Tabs { ids: vec![id.clone()], on: id.clone(), start, at: start, live: false, to: None, again }); }
        else if docking::is_page(&id) { show(this, &id, cx); back_to_canvas(this, cx); }
    })
}



#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    #[test] fn older_hubs_keep_native_menus_without_reporting_an_error() {
        for live in [false, true] {
            let mut shell = Shell { live, ..Default::default() };
            assert!(!shell.use_native_menus("permission denied") && !shell.plain);
            let reply = json!({"ok":false, "error":"unknown method"});
            assert!(shell.use_native_menus(&crate::hub::rpc_error(&reply)));
            assert!(!shell.live && shell.plain && shell.error.is_empty());
            assert!(plain_in(true, false, false, shell.plain));
            assert!(!plain_in(false, false, false, shell.plain));
        }
    }
    #[test] fn project_title_survives_a_page_change_and_an_empty_model_path() {
        let mut thread = json!({"project":{"title":"ecc83-pp"}, "viewer":{"open":"board","key":"0|/proj|ecc83-pp.kicad_pcb"}});
        assert_eq!(project_label(None, &thread, "/proj/ecc83-pp.kicad_pro"), "ecc83-pp");
        for page in ["3d", "schematic", "files", "review"] {
            thread["viewer"] = json!({"open":page,"key":"2|/proj|"});
            assert_eq!(project_label(None, &thread, ""), "ecc83-pp");
        }
        assert_eq!(project_label(Some(&json!({"title":"Other"})), &thread, ""), "Other");
        thread["project"] = Value::Null;
        thread["viewer"] = json!({"open":"3d","key":"2|/proj|","identity":{"source":{"name":"ecc83-pp.kicad_pcb"}}});
        assert_eq!(project_label(None, &thread, ""), "ecc83-pp");
    }
    #[test] fn every_menu_has_only_what_its_editor_can_run() {
        for k in ["PCB", "SCH", "PCB_3D", ""] { for (name, rows) in menus(k) {
            assert!(!rows.is_empty() && rows[0].0 != "-" && rows[rows.len() - 1].0 != "-", "{k} {name}");
            for r in rows.iter().filter(|r| r.0 != "-") { assert!(runs_in(r.2, k), "{k} {name} {}", r.2); }
            assert!(rows.windows(2).all(|w| w[0].0 != "-" || w[1].0 != "-"), "{k} {name}: two lines together");
        } }
        assert!(menus("PCB").iter().any(|m| m.0 == "Route") && !menus("SCH").iter().any(|m| m.0 == "Route"));
    }
    #[test] fn a_hotkey_shown_for_an_act_is_the_same_wherever_it_is_shown() {
        // (a schematic's L places a label: its Lock button said L while the right-click menu said Ctrl+Shift+L)
        let src = include_str!("shell.rs").split("mod tests").next().unwrap();
        for r in ON_SELECTION.iter().filter(|r| r.2.contains("toggleLock")) { assert!(src.contains(&format!("\"Lock or unlock\", \"{}\", false, \"{}\"", r.1, r.2)), "{}", r.2); }
        for k in ["PCB", "SCH"] { assert!(runs_in("ui:popout", k), "All KiCad menus is offered on {k}"); }
    }
    #[test] fn a_running_tool_lights_its_own_button_and_select_is_the_rest() {
        let on = |t: &str| SHELF_PCB.iter().filter(|x| !x.0.is_empty() && tool_on(x, t)).map(|x| x.1).collect::<Vec<_>>();
        assert_eq!(on("common.InteractiveSelection"), ["Select"]); assert_eq!(on(""), ["Select"]);
        assert_eq!(on("pcbnew.InteractiveRouter.SingleTrack"), ["Route a track"]); assert_eq!(on("pcbnew.InteractiveDrawing.via"), ["Via"]);
    }
    #[test] fn a_tool_the_shelf_has_not_got_is_not_called_select() {
        let on = |t: &str| tool_now(SHELF_PCB, t).map(|x| x.1);
        assert_eq!(on("common.InteractiveSelection"), Some("Select")); assert_eq!(on("pcbnew.LengthTuner.TuneSingleTrack"), Some("Tune length")); assert_eq!(on("pcbnew.InteractiveMove.move"), Some("Move"));
        assert_eq!(on("pcbnew.InteractiveDrawing"), None); assert_eq!(on("pcbnew.InteractiveDrawing.arc"), None);
    }
    #[test] fn a_running_tool_is_put_down_a_few_times_for_the_one_pressed_last() {
        let busy = json!({"status": "busy", "esc": true, "action": "pcbnew.InteractiveDrawing.via", "frame": "PCB", "why": "x"});
        let mut asked = Some(("pcbnew.InteractiveDrawing.via".to_string(), "PCB".to_string(), 0));
        assert_eq!([(); 4].map(|_| next_go(&mut asked, &busy)), [Some(1), Some(2), Some(3), None]);
        let mut other = Some(("pcbnew.InteractiveRouter.SingleTrack".to_string(), "PCB".to_string(), 0)); assert_eq!(next_go(&mut other, &busy), None, "something else was pressed since");
        assert_eq!(next_go(&mut None, &busy), None);
    }
    #[test] fn an_editor_in_a_window_of_its_own_was_not_left() {
        assert!(!gone("t1|0|a", "t1|0|a", true, true), "popped out: docked again it is the editor, with what is not saved");
        assert!(gone("t1|0|a", "t1|0|a", true, false), "closed, or opened as its own app: the page stays on the viewer");
        assert!(!gone("t1|0|a", "t1|1|b", true, false) && !gone("t1|0|a", "t1|0|a", false, false), "another page, or no design page");
    }
    #[test] fn an_error_goes_with_the_next_act_that_ran_and_not_with_the_lease() {
        assert!(acted(&json!({"status": "RAS_OK"})) && acted(&json!({}))); assert!(!acted(&json!({"digest": "d", "state": {}})) && !acted(&json!({"kind": "PCB", "parts": []})));
    }
    #[test] fn layers_read_as_the_stack_does_and_parts_as_a_person_counts() {
        let mut l = vec!["BL_B_Cu", "BL_Edge_Cuts", "BL_In10_Cu", "BL_F_Cu", "BL_F_SilkS", "BL_In2_Cu"]; l.sort_by_key(|x| layer_order(x));
        assert_eq!(l, ["BL_F_Cu", "BL_In2_Cu", "BL_In10_Cu", "BL_B_Cu", "BL_Edge_Cuts", "BL_F_SilkS"]);
        let mut r = vec!["U10", "U2", "U1"]; r.sort_by_key(|x| ref_key(x)); assert_eq!(r, ["U1", "U2", "U10"]);
        assert_eq!((group_of("U3"), group_of("RT1"), group_of("ZZ9")), ("Chips", "Resistors", "Other"));
    }
    #[test] fn a_design_is_the_same_by_its_folder_and_its_file() {
        assert!(same_design("/p/a", "/p/a/x.kicad_pro") && same_design("/p/a/x.kicad_pro", "/p/a"));
        for (a, b) in [("", "/x.kicad_pro"), ("/p/a", "/p/b/x.kicad_pro"), ("/p", "/p/a/x.kicad_pro"), ("/p/a/x.kicad_pro", "/p/a/y.kicad_pro"), ("/p/a", "/p/a")] { assert!(!same_design(a, b), "{a} {b}"); }
    }
    #[test] fn what_was_pressed_shows_until_kicad_says_it() {
        let mut s = Shell { digest: "d".into(), ..Default::default() };
        s.info("kicad.shell.d", r#"{"active":"BL_F_Cu"}"#); s.wish("active", json!("BL_B_Cu")); assert_eq!(s.state()["active"], "BL_B_Cu");
        s.info("kicad.shell.d", ""); assert_eq!(s.state()["active"], "BL_B_Cu", "kept while KiCad is away");
        assert!(s.info("kicad.shell.d", r#"{"active":"BL_B_Cu","kind":"PCB"}"#)); assert!(s.want.is_none()); assert_eq!(s.state()["active"], "BL_B_Cu");
    }
    #[test] fn a_board_out_of_sight_is_parked_and_only_leaving_studio_gives_the_chrome_back() {
        let (off, idle, up) = ((false, false), (true, false), (true, true));
        assert_eq!(lease(up, up, false, true, false), Lease::Park, "another board"); assert_eq!(lease(up, idle, false, false, false), Lease::Park, "3D, Files, Diff");
        assert_eq!(lease(up, up, false, false, false), Lease::Keep); assert_eq!(lease(idle, up, false, false, false), Lease::Keep); assert_eq!(lease(off, up, false, false, false), Lease::Keep);
        assert_eq!(lease(up, off, false, false, false), Lease::OffAll); assert_eq!(lease(idle, off, false, false, false), Lease::OffAll, "turned off with KiCad out of sight: the parked ones too");
        assert_eq!(lease(up, up, true, false, false), Lease::OffAll); assert_eq!(lease(idle, up, true, false, false), Lease::Keep, "said once");
        assert_eq!(lease(up, idle, false, false, true), Lease::Keep, "in a window of its own it is told to have its chrome, not parked");
        assert_eq!(Lease::Park.op(), Some(json!({"op": "park"}))); assert_eq!(Lease::OffAll.op(), Some(json!({"op": "off", "all": true}))); assert_eq!(Lease::Keep.op(), None);
    }
    #[test] fn backplane_ecad_keeps_its_own_menus_from_the_first_frame() {
        assert!(plain_in(true, true, false, false) && plain_in(true, true, true, true));
        assert!(!plain_in(true, false, true, true), "a KiCad after it is asked for its menus");
        assert!(plain_in(true, false, false, true), "a KiCad that will not hand them over is not asked again");
        assert!(!plain_in(false, false, true, true) && !plain_in(false, false, false, true), "no editor here");
    }
    #[test] fn what_was_said_of_a_page_goes_with_it() {
        let mut s = Shell::default(); s.on_page("t1|board".into()); s.error = "no".into();
        s.on_page("t1|board".into()); assert_eq!(s.error, "no", "the page stays, so does the line");
        s.on_page("t1|3d".into()); assert!(s.error.is_empty(), "another page");
        // why KiCad is not on a page stands until the person puts it away or asks for KiCad there
        s.on_page("t1|board".into()); assert!(s.error.is_empty()); s.without("t1|board".into(), "not installed".into());
        s.on_page("t1|3d".into()); assert!(s.error.is_empty()); s.on_page("t1|board".into()); assert_eq!(s.error, "not installed");
        s.hushed(); s.on_page("t1|3d".into()); s.on_page("t1|board".into()); assert!(s.error.is_empty(), "put away");
        s.without("t1|board".into(), "no".into()); s.edit_asked("t1|board"); s.on_page("t1|3d".into()); s.on_page("t1|board".into()); assert!(s.error.is_empty(), "asked for again");
    }
    #[test] fn the_shelf_stands_while_the_state_is_on_its_way() {
        let s = Shell { kicad: true, digest: "new".into(), ..Default::default() }; assert!(s.state()["kind"].is_null());
        assert!(shelf_shown(s.kicad, "PCB") && shelf_shown(s.kicad, "SCH")); assert!(!shelf_shown(s.kicad, "PCB_3D") && !shelf_shown(false, "PCB"));
        assert_eq!(tool_now(shelf_of("PCB"), s.state()["tool"].as_str().unwrap_or("")).map(|t| t.1), Some("Select"));
    }
    #[test] fn a_board_gone_back_to_has_its_layers_at_once() {
        let mut s = Shell::default(); s.digests.insert("/p/a/a.kicad_pro".into(), "da".into()); s.digests.insert("/p/b/b.kicad_pro".into(), "db".into());
        s.info("kicad.shell.da", r#"{"kind":"PCB","active":"BL_B_Cu"}"#); s.info("kicad.shell.da", ""); s.info("kicad.shell.db", r#"{"kind":"PCB","active":"BL_F_Cu"}"#);
        s.digest = s.digest_of("/p/a").unwrap(); assert_eq!(s.state()["active"], "BL_B_Cu", "by its folder, before the pane knows the file");
        s.digest = s.digest_of("/p/b/b.kicad_pro").unwrap(); assert_eq!(s.state()["active"], "BL_F_Cu"); assert_eq!(s.digest_of("/p/c"), None);
    }
    #[test] fn a_right_click_is_the_running_tools() {
        for t in ["", "common.InteractiveSelection", "pcbnew.InteractiveSelection", "eeschema.InteractiveSelection", "pcbnew.PointEditor", "eeschema.PointEditor"] { assert!(idle(t), "{t}"); }
        for t in ["pcbnew.InteractiveRouter.SingleTrack", "pcbnew.InteractiveRouter", "pcbnew.InteractiveDrawing.via", "pcbnew.InteractiveMove.move", "pcbnew.InteractiveEdit", "eeschema.InteractiveDrawingLineWireBus.drawWires"] { assert!(!idle(t), "{t}"); }
    }
    #[test] fn the_canvas_menu_is_the_editors_and_the_selections() {
        let of = |k: &str, sel: bool| canvas_items(k, sel); let names = |k: &str, sel: bool| of(k, sel).iter().map(|i| format!("{}{}", i.note, i.label)).collect::<Vec<_>>();
        assert_eq!(names("PCB", true), ["Properties…", "Move", "Rotate", "Flip", "Lock / Unlock", "Duplicate", "Delete", "-Ask Agent about selection", "-KiCad menu…"]);
        assert_eq!(names("SCH", true), ["Properties…", "Move", "Rotate", "Lock / Unlock", "Duplicate", "Delete", "-Ask Agent about selection", "-KiCad menu…"]);
        assert_eq!(names("PCB", false), ["Route a track", "Place via", "Draw zone", "Measure", "Refill zones", "-Fit to window", "Toggle grid", "-KiCad menu…"]);
        assert_eq!(names("SCH", false), ["Draw wire", "Add symbol", "Net label", "-Fit to window", "Toggle grid", "-KiCad menu…"]);
        assert_eq!(names("PCB_3D", false), ["KiCad menu…"]);
        for k in ["PCB", "SCH", "PCB_3D", ""] { for sel in [true, false] {
            let v = of(k, sel); assert_eq!(v.last().map(|i| i.action.as_str()), Some(KICAD_MENU), "{k} {sel}"); assert!(v[0].note.is_empty(), "{k} {sel}: no line at the top");
            for i in &v[..v.len() - 1] { assert!(runs_in(&i.action, k) && !i.confirm, "{k} {}", i.action); }
        } }
    }
    #[test] fn mac_corner_glyph_is_concentric_with_window_bezel() {
        let (r, gap) = corner_glyph_metrics(34., 26., 2.);
        assert_eq!((r, gap), (12., 4.));
        assert_eq!(r + gap, MAC_WINDOW_RADIUS);
        let (r_compact, gap_compact) = corner_glyph_metrics(30., 22., 2.);
        assert_eq!((r_compact, gap_compact), (11., 4.));
    }
    #[test] fn dock_bottom_corners_are_concentric_with_window_bezel() {
        let area = R::new(4., 76., 1432., 820.);
        // Bottom-left panel gets only bottom-left concentric radius (16 - 4 = 12 px on macOS)
        assert_eq!(dock_bottom_radii(R::new(4., 76., 260., 820.), area, 16., 4.), (12., 0.));
        // Bottom-right panel gets only bottom-right concentric radius
        assert_eq!(dock_bottom_radii(R::new(1136., 76., 300., 820.), area, 16., 4.), (0., 12.));
        // Center bottom panel touches neither outer side edge -> square
        assert_eq!(dock_bottom_radii(R::new(268., 600., 864., 296.), area, 16., 4.), (0., 0.));
        // Top-right panel not touching bottom -> square
        assert_eq!(dock_bottom_radii(R::new(1136., 76., 300., 400.), area, 16., 4.), (0., 0.));
        // Full-width bottom panel (or maximized panel) gets both concentric corners
        assert_eq!(dock_bottom_radii(area, area, 16., 4.), (12., 12.));
        // Windows 11 (8 px outer - 4 px gap = 4 px) and fullscreen/Linux (0 px)
        assert_eq!(dock_bottom_radii(area, area, 8., 4.), (4., 4.));
        assert_eq!(dock_bottom_radii(area, area, 0., 4.), (0., 0.));
    }
    #[test] fn studio_without_a_design_page_gives_agent_the_main_stage_in_every_layout() {
        let area = R::new(0., 0., 1440., 900.);
        let r = docking::Rule { scale: 1., gap: 4., strip: 28. };
        let there = |t: &str| matches!(t, "projects" | "thread" | "theme");
        for (name, _) in Dock::LAYOUTS {
            let d = Dock::layout(name);
            let mut plan = d.plan(area, r, &there);
            if plan.body("thread").is_none() {
                let mut tmp = d.clone(); tmp.max = None; tmp.show("thread", &plan, area, 1.);
                plan = tmp.plan(area, r, &there);
            }
            let th = plan.body("thread").unwrap_or_else(|| panic!("{name}: thread must be visible")); // i18n-ok: test
            assert!(th.w >= area.w * 0.6, "{name}: thread width {} too small", th.w); // i18n-ok: test
            assert!(plan.first_page().is_none(), "{name}: no empty page panel"); // i18n-ok: test
            assert!(plan.groups.iter().all(|g| !(g.upright && g.rect.x > 0. && g.rect.x < th.x)), "{name}: no stray vertical strip between Projects and Agent"); // i18n-ok: test
        }
    }
    #[test] fn narrow_stage_compacts_view_bar_and_status_hints() {
        assert_eq!(view_bar_compact(600.), (false, false));
        assert_eq!(view_bar_compact(420.), (true, false));
        assert_eq!(view_bar_compact(320.), (true, true));
        assert_eq!(status_key_count(800.), 6);
        assert_eq!(status_key_count(600.), 3);
        assert_eq!(status_key_count(320.), 0);
    }
    #[test] fn narrow_top_and_tools_bars_fold_menus_and_switch_to_icons() {
        // 1920x1080 @ 100%: full top bar and full tools bar
        let wide_top = top_bar_fit(1920., 10);
        assert_eq!(wide_top, TopFit { menus: 10, title: true, crew: true, palette_well: true, wide: true });
        let wide_tools = tools_bar_fit(1920., false, 8);
        assert!(!wide_tools.compact && !wide_tools.compact_design && wide_tools.show_seps);
        // 1280x720 @ 160% (w = 800): palette becomes icon-only, tools bar switches to icons so Order never clips
        let t800 = top_bar_fit(800., 5);
        assert!(!t800.palette_well && !t800.crew && t800.title && t800.menus == 5);
        let tl800 = tools_bar_fit(800., false, 8);
        assert!(tl800.compact && !tl800.compact_design);
        // 640x720 @ 160% (w = 400): trailing PCB menus fold into overflow, title/crew hidden, palette and all tools + design icon-only
        let t400 = top_bar_fit(400., 10);
        assert!(t400.menus < 10 && !t400.title && !t400.crew && !t400.palette_well);
        let tl400 = tools_bar_fit(400., false, 8);
        assert!(tl400.compact && tl400.compact_design && !tl400.show_seps);
    }
    #[test] fn narrow_docks_fold_squeezed_projects_and_agent_panels() {
        let d = Dock::layout("workbench");
        let empty = BTreeSet::new();
        // 640x720 @ 160% on viewer-3d: projects would be ~64px (< 180*1.6), so narrow_fold folds it into its upright strip
        let area = R::new(0., 0., 640., 600.);
        let r = docking::Rule { scale: 1.6, gap: 4., strip: 45. };
        let there = |t: &str| matches!(t, "projects" | "thread" | "theme" | "view:3d" | "terminal");
        let raw = d.plan(area, r, &there);
        assert!(raw.body("projects").is_some_and(|b| b.w < 180. * r.scale), "raw layout squeezes projects");
        let folded = narrow_fold(&d, &raw, area, r, true, &empty, &there).expect("narrow window folds squeezed panels");
        assert!(folded.body("projects").is_none(), "projects folded to strip, never squeezed to 25 px");
        assert!(folded.body("thread").is_none(), "squeezed agent chat folded to strip beside 3D stage");
        assert!(folded.body("view:3d").is_some_and(|b| b.w > 400.), "3D stage keeps usable width");
        // Plain chat (!has_page) at 640x720 @ 160%: projects folds, thread stays open with full remaining width
        let there_chat = |t: &str| matches!(t, "projects" | "thread" | "theme");
        let raw_chat = d.plan(area, r, &there_chat);
        let folded_chat = narrow_fold(&d, &raw_chat, area, r, false, &empty, &there_chat).expect("chat folds squeezed projects");
        assert!(folded_chat.body("projects").is_none());
        assert!(folded_chat.body("thread").is_some_and(|b| b.w > 500.));
        // 640x720 @ 80% on viewer-3d: thread (~206px = 257 unscaled < 270) folds so Sandbox off never clips
        let area80 = R::new(0., 0., 640., 660.);
        let r80 = docking::Rule { scale: 0.8, gap: 4., strip: 22. };
        let raw80 = d.plan(area80, r80, &there);
        let folded80 = narrow_fold(&d, &raw80, area80, r80, true, &empty, &there).expect("640x720@80% folds squeezed thread");
        assert!(folded80.body("thread").is_none());
        // 1366x768 @ 110% on viewer-board: inspector above thread squeezes thread height (< 380*1.1), so inspector folds
        let area_short = R::new(0., 0., 1366., 680.);
        let r110 = docking::Rule { scale: 1.1, gap: 4., strip: 31. };
        let there_pcb = |t: &str| matches!(t, "projects" | "layers" | "outline" | "inspector" | "thread" | "theme" | "view:board" | "terminal");
        let raw_short = d.plan(area_short, r110, &there_pcb);
        let folded_short = narrow_fold(&d, &raw_short, area_short, r110, true, &empty, &there_pcb).expect("short window folds inspector above thread");
        assert!(folded_short.body("inspector").is_none() && folded_short.body("thread").is_some_and(|t| t.h > 550.));
        assert!(!folded_short.bars.is_empty(), "edges stay present between remaining open panels");
        // 1. Person opens a transiently folded panel (inspector at 1366x768@110% or thread at 640x720@80%): it stays open, unprotected panel folds instead
        let mut keep_insp = BTreeSet::new(); keep_insp.insert("inspector".to_string());
        let with_insp = narrow_fold(&d, &raw_short, area_short, r110, true, &keep_insp, &there_pcb).expect("folds thread in place of requested inspector");
        assert!(with_insp.body("inspector").is_some() && with_insp.body("thread").is_none() && with_insp.body("view:board").is_some());
        let mut keep_thread = BTreeSet::new(); keep_thread.insert("thread".to_string());
        let with_thread = narrow_fold(&d, &raw80, area80, r80, true, &keep_thread, &there).expect("keeps requested thread open, folds projects");
        assert!(with_thread.body("thread").is_some() && with_thread.body("projects").is_none() && with_thread.body("view:3d").is_some());
        assert!(!with_thread.bars.is_empty(), "edge between open 3D stage and requested thread stays usable");
        // 2. Dragging projects narrow (< 180 px) in a wide window (1440x900 @ 100%) never triggers narrow_fold
        let wide_area = R::new(0., 0., 1440., 820.);
        let wide_r = docking::Rule { scale: 1., gap: 4., strip: 28. };
        let mut dragged = Dock::layout("workbench");
        if let docking::Node::Split { kids, .. } = &mut dragged.root { kids[0].0 = 170.; }
        let raw_dragged = dragged.plan(wide_area, wide_r, &there);
        assert!(raw_dragged.body("projects").is_some_and(|b| b.w < 180.), "user dragged projects below 180 px");
        assert!(narrow_fold(&dragged, &raw_dragged, wide_area, wide_r, true, &empty, &there).is_none(), "wide window never folds a user-dragged panel");
        // 3. 1280x800 @ 100% and 1440x900 @ 100% are completely untouched (top bar, tools bar, docks)
        assert_eq!(top_bar_fit(1280., 10), TopFit { menus: 10, title: true, crew: true, palette_well: true, wide: true });
        assert!(!tools_bar_fit(1280., false, 8).compact && !tools_bar_fit(1440., false, 8).compact);
        let raw_wide = d.plan(wide_area, wide_r, &there);
        assert!(narrow_fold(&d, &raw_wide, wide_area, wide_r, true, &empty, &there).is_none());
    }
}
