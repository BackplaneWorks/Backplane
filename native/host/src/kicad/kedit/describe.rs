//! `kicad_edit`'s own account of itself: one registry of every op (its verb, where it runs, the keys it takes, their
//! values, an example), from which come
//! - `{describe: true | "route" | "add.zone" | "kinds" | ...}`: answered without KiCad and without a document;
//! - the verb list the dispatcher goes by (`verbs`, `all_ops`), so what is documented and what runs cannot drift;
//! - the error for an op nothing names (`unknown_op`) and for a misspelt key (`stray_key`): the nearest name, the valid
//!   ones, and the `describe` call that shows the rest.
//! An agent that had none of this read `strings _pcbnew.kiface` for the names (thread t1797468445-40).
use serde_json::{json, Map, Value};

/// Which document an op works on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum On { Board, Schematic, Both }
impl On {
    pub fn name(self) -> &'static str { match self { On::Board => "board", On::Schematic => "schematic", On::Both => "board, schematic" } }
    pub fn fits(self, board: bool) -> bool { match self { On::Both => true, On::Board => board, On::Schematic => !board } }
}

/// How an op takes effect, which is what an agent needs to know to order a call and to read a failure.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Reads only; with nothing else in the call, nothing is saved or checked.
    Read,
    /// An item change inside the call's one commit: dropped whole when a later op fails.
    Commit,
    /// Applied at once, outside the commit: not undone when a later op fails (the error names it).
    Immediate,
    /// Answered without opening the document in KiCad: in a call of its own.
    Offline,
}
impl Mode {
    pub fn name(self) -> &'static str { match self { Mode::Read => "read", Mode::Commit => "commit", Mode::Immediate => "immediate", Mode::Offline => "offline" } }
    fn says(self) -> &'static str { match self {
        Mode::Read => "reads only",
        Mode::Commit => "an item change in the call's one commit: dropped with it when a later op fails",
        Mode::Immediate => "applied at once, outside the commit: not undone when a later op fails",
        Mode::Offline => "answered without opening the document: send it in a call of its own (no other ops, no create)",
    } }
}

/// One key: its name, what its value is, and (for a closed set) the values.
#[derive(Clone, Copy, Debug)]
pub struct Key { pub name: &'static str, pub ty: &'static str, pub values: &'static [&'static str], pub required: bool }
pub const fn k(name: &'static str, ty: &'static str) -> Key { Key { name, ty, values: &[], required: false } }
pub const fn req(name: &'static str, ty: &'static str) -> Key { Key { name, ty, values: &[], required: true } }
pub const fn en(name: &'static str, ty: &'static str, values: &'static [&'static str]) -> Key { Key { name, ty, values, required: false } }

/// One op. `value` is what stands after the verb; `arg` the keys inside it when it is an object; `top` the keys beside
/// the verb. `closed_*`: the list is every key the op reads, so a key not in it is a mistake (`stray_key`).
#[derive(Clone, Copy, Debug)]
pub struct OpDoc {
    pub name: &'static str,
    pub stage: &'static str,
    pub on: On,
    pub mode: Mode,
    pub summary: &'static str,
    pub value: &'static str,
    pub arg: &'static [Key],
    pub top: &'static [Key],
    pub closed_arg: bool,
    pub closed_top: bool,
    pub examples: &'static [&'static str],
    pub notes: &'static [&'static str],
    /// A runtime capability the op's best path wants (`kicad_ipc_status`'s list); without it the op says what it did instead.
    pub wants: &'static str,
}
impl OpDoc {
    pub const fn new(name: &'static str, stage: &'static str, on: On, mode: Mode, summary: &'static str, value: &'static str) -> Self {
        OpDoc { name, stage, on, mode, summary, value, arg: &[], top: &[], closed_arg: false, closed_top: false, examples: &[], notes: &[], wants: "" }
    }
    pub const fn arg(mut self, keys: &'static [Key], closed: bool) -> Self { self.arg = keys; self.closed_arg = closed; self }
    pub const fn top(mut self, keys: &'static [Key], closed: bool) -> Self { self.top = keys; self.closed_top = closed; self }
    pub const fn ex(mut self, e: &'static [&'static str]) -> Self { self.examples = e; self }
    pub const fn notes(mut self, n: &'static [&'static str]) -> Self { self.notes = n; self }
    pub const fn wants(mut self, cap: &'static str) -> Self { self.wants = cap; self }
}

pub const STAGES: &[(&str, &str)] = &[
    ("discover", "what kicad_edit can do, and what the libraries hold"),
    ("project", "new files, sheets, paper and title block"),
    ("library", "symbol and footprint libraries and their tables"),
    ("schematic", "capture, ERC, netlist"),
    ("board_setup", "stackup, net classes, custom rules, schematic to board"),
    ("layout", "placement, footprints, items"),
    ("routing", "tracks, vias, zones, clearances"),
    ("document", "the open document itself, and raw IPC"),
];

const SHEET: Key = k("sheet", "schematic only: the sheet's name or path the op works in (\"Power\", \"/Power/\"); the root when left out");
const PT: &str = "[x, y] in mm";

/// Every op the dispatcher (`Edit::op`) runs, in the order a key is looked for (an op object names one verb).
pub const OPS: &[OpDoc] = &[
    OpDoc::new("find", "layout", On::Both, Mode::Read, "The rows of a kind, filtered by a selector.", "{kind, ...match}")
        .arg(&[
            req("kind", "board: footprint, pad, track, arc, via, zone, text, shape, net; schematic: symbol, wire, label, text, junction, no_connect, sheet (see {describe: \"kinds\"})"),
            k("ref", "reference(s): \"R3\", \"C*\", [\"R1\", \"R2\"]"), k("near", "[x, y, radius] in mm"), SHEET,
            k("fields", "true: add a part's fields"), k("raw", "true: KiCad's own items instead of rows"), k("limit", "rows at most (200)"),
            k("<row key>", "any key of the kind's row matches it: text takes * and ?, a list is any-of"),
        ], false)
        .ex(&[r#"{"find": {"kind": "footprint", "ref": "C*", "fields": true}}"#, r#"{"find": {"kind": "track", "net": "/USB_D+", "layer": "F.Cu"}}"#])
        .notes(&["A find after a change ends the commit so far: its rows are the document as changed. Board pad at is the absolute centre in mm (X right, Y down)."]),
    OpDoc::new("move", "layout", On::Both, Mode::Commit, "Move parts (or one of a part's field texts) by an offset or to a place.", "refs: \"R3\", [\"R3\", \"C5\"], {kind, ...match}, or {ref, field}")
        .top(&[k("by", "[dx, dy] in mm"), k("to", PT), k("rot", "footprint: absolute degrees, positive counterclockwise in top view"), k("layer", "board: \"F.Cu\" or \"B.Cu\" (the side)"), k("side", "board: \"front\" or \"back\""), k("field", "a field's name: move that text, not the part"), SHEET], false)
        .ex(&[r#"{"move": ["R3", "R4"], "by": [2.54, 0]}"#, r#"{"move": "U1", "to": [120, 80], "rot": 90}"#, r#"{"move": {"ref": "C5", "field": "Value"}, "by": [0, 1.5]}"#])
        .notes(&["On F.Cu, standard Capacitor_SMD C_0402/C_0603 pad 1 faces left at 0°, down at +90°, right at 180°, up at -90°. Check both pad nets with find after moving. Face the matching pad toward the IC or connector pin."]),
    OpDoc::new("set", "layout", On::Both, Mode::Commit, "Change what a row shows, with the row's own keys; exchange a footprint; change pads or field texts.", "refs, \"U1.4\" (a pad), {kind, ...match}, or {ref, field}")
        .top(&[
            k("footprint", "\"Lib:Name\": board: the footprint exchanged in place, nets kept; schematic: the symbols' Footprint field"),
            k("value", "text"), k("fields", "{name: text}"), k("at", PT), k("rot", "degrees"),
            k("dnp | in_bom | on_board | in_pos | in_sim", "bool (on_board: symbols only)"),
            k("width | layer | net", "a track's"), k("net | clearance | min_width | min_thickness | name | priority | layers | pad_connection | connection | zone_connection | thermal_gap | thermal_bridge_width | thermal_spoke_width | thermal_width", "zone settings (see add.zone). Rule areas take name, priority and layers only"),
            k("size | shape | roundrect_ratio | chamfer_ratio | teardrop | mask_margin | paste_margin | paste_margin_ratio | drill | locked", "a pad's (the target is \"U1.4\" or {kind: \"pad\", ...})"),
            k("visible | justify | text | size | bold | italic | show_name", "a field text's (the target names {ref, field})"),
            k("raw", "{...} merged into KiCad's own item"), SHEET,
        ], false)
        .ex(&[r#"{"set": "R3", "value": "4k7", "fields": {"MPN": "RC0402FR-074K7L"}}"#, r#"{"set": ["C5", "C6"], "footprint": "Capacitor_SMD:C_0402_1005Metric"}"#, r#"{"set": {"kind": "track", "net": "/VBUS"}, "width": 0.5}"#, r#"{"set": "U1.4", "teardrop": true}"#])
        .notes(&["The keys a kind's row can take: {describe: \"kinds\"}. A symbol's `definition` is refused: delete and add."]),
    OpDoc::new("flip", "layout", On::Board, Mode::Commit, "Flip footprints to the other side of the board.", "refs or {kind: \"footprint\", ...match}")
        .ex(&[r#"{"flip": ["C5", "C6"]}"#]),
    OpDoc::new("add", "layout", On::Both, Mode::Commit, "Add items: tracks, vias, zones, shapes, text, wires, labels, symbols, sheets.", "[{<item>: {...}}, ...]: see {describe: \"add\"} for each item's keys")
        .top(&[SHEET, k("fit", "schematic: [x0, y0, x1, y1] the room new symbols may be moved into, or false to leave them where asked")], true)
        .ex(&[r#"{"add": [{"symbol": {"lib": "Device:C", "ref": "C5", "value": "100n", "at": [120, 80], "footprint": "Capacitor_SMD:C_0402_1005Metric", "pins": {"1": "+3V3", "2": "GND"}}}]}"#, r#"{"add": [{"zone": {"net": "GND", "layers": ["F.Cu", "B.Cu"], "outline": [[100, 100], [150, 100], [150, 140], [100, 140]]}}]}"#]),
    OpDoc::new("delete", "layout", On::Both, Mode::Commit, "Delete items by id or by a selector that says more than a kind.", "ids: \"uuid\" or [...], or {kind, ...match}")
        .top(&[k("optional", "true: no match is {deleted: 0}, not an error"), SHEET], true)
        .ex(&[r#"{"delete": {"kind": "track", "net": "/LED1"}}"#, r#"{"delete": {"kind": "footprint", "ref": "R9"}, "optional": true}"#]),
    OpDoc::new("ipc", "document", On::Both, Mode::Immediate, "Any raw KiCad IPC command in the sequence, for what no op covers.", "{type, message}")
        .arg(&[req("type", "the command: \"GetItems\", \"kiapi.board.commands.GetBoardStackup\" (a short name is completed)"), k("message", "its fields; \"$doc\" and \"$project\" stand for the document and its project")], true)
        .ex(&[r#"{"ipc": {"type": "GetBoardStackup", "message": {"board": "$doc"}}}"#])
        .notes(&["What commands and fields exist: kicad_ipc {describe: \"\"} (the index), {describe: \"GetItems\"} (a command's fields and enum values). Never read the binaries for this."]),
    OpDoc::new("place_board", "layout", On::Board, Mode::Commit, "Default whole-board placement with model-guided Rust bp-placement. Keeps sides, locked parts and fixed anchors.", "guidance object")
        .top(&[k("dry_run", "true returns proposed moves without editing or saving")], true)
        .arg(&[req("fixed", "refs already positioned and oriented, including mechanical anchors and key ICs"),
            k("decaps", "map capacitor pad to supply pin on its net, e.g. C1.1 to U1.4 (2 mm target)"),
            k("near", "list of [pad, pad, target mm, weight] on the same net"),
            k("pairs", "list of [positive source, positive sink, negative source, negative sink] pad names"),
            k("power", "list of power component refs"), k("nets", "map net name to [width mm, weight]"),
            k("clearance", "extra courtyard gap in mm"), k("keepouts", "list of [[x0,y0],[x1,y1]] rectangles in board mm on both sides"),
            k("clusters", "map group name to {parts: [refs], zone?: [[x0,y0],[x1,y1]], hard_zone?: bool}")], true)
        .ex(&[r#"{"place_board":{"fixed":["J1","U1"],"decaps":{"C1.1":"U1.4"},"near":[["L1.1","U1.2",2,3]]},"dry_run":true}"#])
        .notes(&["Use layout-placement to plan functional groups and pin access. Move and save anchors first. Send this op alone on an unrouted board before pours.",
            "Provide fixed refs and at least one electrical link or functional cluster. Use REF.PAD for every pin. Remove dry_run to apply. Inspect both sides, DRC and routing access before routing."]),
    OpDoc::new("netclass", "board_setup", On::Both, Mode::Immediate, "Add or change a net class (merged) and the net patterns assigned to it.", "{name, ...}")
        .arg(&[req("name", "the class"), k("clearance", "mm"), k("track_width", "mm"), k("diff_pair_width", "mm"), k("diff_pair_gap", "mm"), k("diff_pair_via_gap", "mm"), k("via_diameter", "mm (with via_drill)"), k("via_drill", "mm (with via_diameter)"), k("patterns", "[\"/USB_D*\", ...] net name patterns put in the class")], true)
        .ex(&[r#"{"netclass": {"name": "USB", "track_width": 0.2, "clearance": 0.15, "diff_pair_width": 0.2, "diff_pair_gap": 0.15, "patterns": ["/USB_D*"]}}"#]),
    OpDoc::new("rule", "board_setup", On::Board, Mode::Immediate, "A custom design rule by name, written to the board's .kicad_dru.", "{name, condition, constraints} (or a list), or {remove: name}")
        .arg(&[k("name", "the rule"), k("condition", "KiCad's rule expression: \"A.NetClass == 'USB'\""),
            k("constraints", "[{type, min?, opt?, max?}] lengths in mm; type is KiCad's constraint name: clearance, track_width, via_diameter, hole_size, edge_clearance, hole_clearance, courtyard_clearance, silk_clearance, annular_width, diff_pair_gap, diff_pair_uncoupled, length, skew, via_count, ..."),
            k("layer", "one layer: \"F.Cu\""), en("severity", "", &["error", "warning", "ignore"]), k("remove", "a rule's name: remove it")], true)
        .ex(&[r#"{"rule": {"name": "usb_gap", "condition": "A.NetClass == 'USB'", "constraints": [{"type": "clearance", "min": 0.2}]}}"#]),
    OpDoc::new("refill", "routing", On::Board, Mode::Immediate, "Run KiCad's full refill with true or [], or name the zones to refill by ID. Copper edits also refill before save.", "true or an array of zone IDs")
        .ex(&[r#"{"refill": true}"#]),
    OpDoc::new("route", "routing", On::Board, Mode::Commit, "Route what is unconnected on nets: tracks and vias at the net class's width and clearance.", "nets or parts: \"/LED*\", [\"/SDA\", \"R3\", \"U1.4\"]")
        .top(&[k("width", "mm (the net class's when left out)"), k("layers", "[\"F.Cu\", \"In1.Cu\"] the layers allowed"), k("vias", "false: no vias"), k("via", "{size, drill} in mm"),
            k("ripup", "true: take the nets' old tracks up first"), k("budget", "search seconds (60; 300 at most)"), k("atomic", "true: a failed net skips every change of this route")], true)
        .ex(&[r#"{"route": ["/SDA", "/SCL"], "layers": ["F.Cu"], "vias": false}"#, r#"{"route": ["/USB_D+", "/USB_D-"], "ripup": true, "atomic": true}"#])
        .notes(&["Avoids track/via keepouts on the board and in footprints, and other nets’ signal-layer pours. Answers per net: length, vias, layers, or `failed` with why. Do not work out track coordinates yourself."]),
    OpDoc::new("optimize", "routing", On::Board, Mode::Commit, "KiCad's Optimize Selected Tracks on the lines of the tracks named: segments merged, corners straightened, pad entries cleaned; the pours refilled after.", "nets or parts: \"/LED*\", [\"R3\", \"U1.4\"]; track ids; {kind: \"track\", net, layer, near: [x, y, r]}; or \"selection\" (what is selected in KiCad)")
        .top(&[k("obtuse", "true: keep the optimized lines to obtuse corners")], true)
        .ex(&[r#"{"optimize": "/LED*"}"#, r#"{"optimize": {"kind": "track", "net": "/SDA", "layer": "F.Cu", "near": [120.5, 80.2, 0.1]}}"#])
        .notes(&["Each track stands for its whole line (between pads, vias and junctions). Differential pair members, lines with arcs and locked lines are skipped; a line whose optimized form would collide is left as it is. Answers considered, optimized and skipped (with why)."])
        .wants("optimize-tracks"),
    OpDoc::new("corridor", "routing", On::Board, Mode::Read, "Measure the free width of a straight cross-section against what a net or pair needs.", "{from, to, layer, net | nets, width?, gap?}")
        .arg(&[req("from", PT), req("to", PT), req("layer", "\"In2.Cu\""), k("net", "one net"), k("nets", "[\"D+\", \"D-\"] a pair"), k("width", "mm"), k("gap", "mm")], false)
        .ex(&[r#"{"corridor": {"from": [139.6, 20], "to": [139.6, 21], "layer": "In2.Cu", "nets": ["D+", "D-"]}}"#]),
    OpDoc::new("place", "layout", On::Board, Mode::Commit, "Put each part next to a pin (a decoupling capacitor at its supply pin), clear of courtyards and copper.", "{\"C5\": \"U1.26\", ...} part: the pin it goes next to")
        .top(&[k("within", "mm from the pin (2)"), k("pad", "pad to face the pin (default: first on its net): \"1\""), k("near", "the pin, when place is one part's reference: {place: \"C5\", near: \"U1.26\"}")], true)
        .ex(&[r#"{"place": {"C5": "U1.26", "C6": "U1.31"}, "within": 2}"#]),
    OpDoc::new("place_footprint", "layout", On::Board, Mode::Commit, "Place a footprint from a library on the board.", "{lib, at, ...} or a list of them")
        .arg(&[req("lib", "\"Lib:Footprint\""), req("at", PT), k("rot", "degrees"), en("layer", "the side", &["F.Cu", "B.Cu"]), k("ref", "reference"), k("value", "text"), k("fields", "{name: text}")], false)
        .ex(&[r#"{"place_footprint": {"lib": "Connector_USB:USB_C_Receptacle_GCT_USB4105-xx-A_16P_TopMnt_Horizontal", "at": [100, 100], "ref": "J1"}}"#])
        .notes(&["Parts that come from the schematic are brought by import_netlist, not placed one by one."]),
    OpDoc::new("check", "routing", On::Board, Mode::Read, "Check tracks and vias you propose against the board's clearances, without adding them.", "{tracks: [...], vias: [...]}")
        .arg(&[k("tracks", "[{a: [x, y], b: [x, y], width, net, layer}] in mm"), k("vias", "[{at: [x, y], size, drill, net, layers?}] in mm")], true)
        .ex(&[r#"{"check": {"tracks": [{"a": [100, 100], "b": [110, 100], "width": 0.2, "net": "/SDA", "layer": "F.Cu"}]}}"#])
        .notes(&["KiCad's own DRC or ERC runs on every saving call and is the answer's `check`; this op is a what-if."]),
    OpDoc::new("reload_library", "library", On::Both, Mode::Immediate, "Reload a symbol or footprint library after its file changed, or load them all.", "\"MyLib\", [\"A\", \"B\"], true (all), or {nickname?, type?, scope?, all?}")
        .arg(&[k("nickname", "the library's name in its table"), en("type", "", &["symbol", "footprint", "design_block"]), en("scope", "which table (the project's first when left out)", &["project", "global"]), k("all", "true")], true)
        .ex(&[r#"{"reload_library": "MyParts"}"#]),
    OpDoc::new("import_netlist", "board_setup", On::Board, Mode::Immediate, "Bring the schematic's parts and nets onto the board (Update PCB from Schematic).", "true (the project's schematic), \"x.kicad_sch\", \"x.net\", or {...}")
        .arg(&[k("path", "a .kicad_sch or netlist"), k("schematic", "a .kicad_sch"), k("netlist", "a netlist file"), k("dry_run", "true: report, change nothing"), en("match_mode", "how footprints are matched to symbols", &["uuid", "reference"]),
            k("delete_extra_footprints", "bool"), k("update_footprints", "bool"), k("transfer_groups", "bool"), k("override_locks", "bool")], true)
        .ex(&[r#"{"import_netlist": true}"#, r#"{"import_netlist": {"dry_run": true}}"#]),
    OpDoc::new("page_settings", "project", On::Both, Mode::Immediate, "Paper size, orientation, drawing sheet.", "\"A3\" or {size?, user_size?, orientation?, portrait?, drawing_sheet?}")
        .arg(&[en("size", "", &["A5", "A4", "A3", "A2", "A1", "A0", "ANSI_A", "ANSI_B", "ANSI_C", "ANSI_D", "ANSI_E", "USLetter", "USLegal", "USLedger", "Gerber", "User"]), k("user_size", "[w, h] in mm (size User)"), en("orientation", "", &["landscape", "portrait"]), k("portrait", "bool"), k("drawing_sheet", "a .kicad_wks path"), SHEET], false)
        .top(&[SHEET], true)
        .ex(&[r#"{"page_settings": "A3"}"#]),
    OpDoc::new("title_block", "project", On::Both, Mode::Immediate, "Title block texts; what is not named stays.", "{title?, rev?, date?, company?, comments?}")
        .arg(&[k("title", "text"), k("rev", "text"), k("date", "text"), k("company", "text"), k("comments", "[...] or {\"1\": text}"), k("comment1..comment9", "text"), SHEET], false)
        .top(&[SHEET], true)
        .ex(&[r#"{"title_block": {"title": "USB-C NVMe Adapter", "rev": "A"}}"#]),
    OpDoc::new("revert", "document", On::Both, Mode::Immediate, "Reload the document from disk, discarding unsaved changes.", "true").ex(&[r#"{"revert": true}"#]),
    OpDoc::new("close", "document", On::Both, Mode::Immediate, "Close the document in the headless KiCad (refused in the person's open KiCad).", "true").ex(&[r#"{"close": true}"#]),
    OpDoc::new("lib_inspect", "library", On::Both, Mode::Read, "A library symbol's pins, fields and body, or a footprint's pads, courtyard and 3D models, read from the library files.", "\"Lib:Name\" or {id?, ids?, symbol?, footprint?, kind?, library?, name?}")
        .arg(&[k("id", "\"Lib:Name\""), k("ids", "[\"Lib:Name\", ...]"), k("symbol", "\"Lib:Name\""), k("footprint", "\"Lib:Name\""), en("kind", "", &["symbol", "footprint"]), k("library", "nickname"), k("name", "entry name")], false)
        .ex(&[r#"{"lib_inspect": "Device:C"}"#, r#"{"lib_inspect": {"footprint": "Package_QFP:LQFP-48_7x7mm_P0.5mm"}}"#])
        .notes(&["Alone in a call it is answered offline. A library the files cannot read (a plugin library: EasyEDA, HTTP, database) is read by lib_item."]),
    OpDoc::new("lib_search", "library", On::Both, Mode::Read, "Search the project's and the global symbol and footprint libraries; with no query, list the libraries.", "\"query\" or {query?, kind?, library?, scope?, limit?}")
        .arg(&[k("query", "words; all must match the name, description or keywords"), en("kind", "", &["symbol", "footprint", "all"]), k("library", "nickname"), en("scope", "", &["project", "global", "all"]), k("limit", "rows at most")], false)
        .ex(&[r#"{"lib_search": {"query": "usb c receptacle 16p", "kind": "footprint"}}"#, r#"{"lib_search": {}}"#]),
];

/// Ops answered by the schematic-capture tool (`sch_tool.rs`) before the dispatcher: documented here, run there.
pub const CAPTURE: &[OpDoc] = &[
    OpDoc::new("pins", "schematic", On::Schematic, Mode::Offline, "Each library symbol's pins per unit: number, name, type, side, offset from the symbol's `at`.", "\"Lib:Sym\", [...], or {symbols, rot?, mirror?, unit?, at?, mm?}")
        .arg(&[req("symbols", "\"Lib:Sym\" or a list"), k("rot", "degrees"), en("mirror", "", &["x", "y"]), k("unit", "number"), k("at", "the symbol's place, for sheet places"), k("mm", "true: millimetres, not plan units (1.27 mm)")], false)
        .ex(&[r#"{"pins": "Regulator_Linear:AMS1117-3.3"}"#]),
    OpDoc::new("localsym", "library", On::Schematic, Mode::Offline, "A project copy of a library symbol with pins retyped, entered in the project's sym-lib-table.", "{symbol, pins, nick?}")
        .arg(&[req("symbol", "\"Lib:Sym\""), req("pins", "{\"5\": \"input\"} or [\"5=input\"]"), k("nick", "the project library's name (the project folder's when left out)")], false)
        .ex(&[r#"{"localsym": {"symbol": "MCU_ST_STM32F1:STM32F103C8Tx", "pins": {"44": "input"}}}"#]),
    OpDoc::new("plan_check", "schematic", On::Schematic, Mode::Offline, "A schematic plan laid out and checked (ERC matrix, overlaps, netlist diff) without KiCad.", "{plan, expect?, partial?, layout?, nets?, max?}")
        .arg(&[req("plan", "the plan inline, or the absolute path of its .json (the kicad-schematic-capture skill's plan-format.md)"), k("expect", "the netlist expected: text `NAME: REF.PIN ...`, its file, or {name: [pins]}"), k("partial", "true: compare only the parts drawn"), k("layout", "bool"), k("nets", "bool"), k("max", "findings at most")], false)
        .ex(&[r#"{"plan_check": {"plan": "/abs/project/plan.json", "expect": "/abs/project/nets.txt"}}"#]),
    OpDoc::new("plan_apply", "schematic", On::Schematic, Mode::Commit, "Draw a checked plan on the sheet in this call (refused while plan_check finds anything).", "{plan, expect?, force?, clear?}")
        .arg(&[req("plan", "as plan_check"), k("expect", "as plan_check"), k("force", "true: draw despite findings"), k("clear", "false: keep the sheet's old drawing")], true)
        .ex(&[r#"{"plan_apply": {"plan": "/abs/project/plan.json"}}"#])
        .notes(&["May share a call with other ops and with create: true."]),
    OpDoc::new("audit", "schematic", On::Schematic, Mode::Offline, "The saved sheets read back and checked as a plan is, plus KiCad's ERC.", "{erc?, max?}")
        .arg(&[k("erc", "false: leave KiCad's ERC out"), k("max", "findings at most")], false).ex(&[r#"{"audit": {}}"#]),
    OpDoc::new("nets", "schematic", On::Schematic, Mode::Offline, "KiCad's own netlist of the saved schematic as `NAME: REF.PIN ...` rows; with expect, the diff.", "{expect?}")
        .arg(&[k("expect", "as plan_check")], false).ex(&[r#"{"nets": {}}"#]),
    OpDoc::new("render", "schematic", On::Schematic, Mode::Offline, "The saved sheet as a PNG, each block and each asked box zoomed.", "{blocks?, boxes?, dpi?, inline?}")
        .arg(&[k("blocks", "false: no per-block pictures"), k("boxes", "[[x, y, w, h]] in mm"), k("dpi", "number"), k("inline", "false: paths only")], false).ex(&[r#"{"render": {}}"#]),
];

/// The board's physical stackup (`kedit/stackup.rs`).
pub const STACKUP: &[OpDoc] = &[
    OpDoc::new("stackup", "board_setup", On::Board, Mode::Immediate, "Read or set the board's physical stackup (Board Setup > Physical Stackup): copper count and thicknesses, each dielectric's type, thickness, material, epsilon_r and loss tangent, solder mask, finish, impedance control; or a fab's whole published build by name.", "\"get\", \"presets\", or {...} a change")
        .arg(&[
            en("preset", "a fab's whole build (sets the copper count too); the board's colours, finish and edge settings stay", STACKUP_PRESETS),
            k("copper_layers", "2, 4, 6 ... 32: refused while a layer that would go still has items"),
            k("thickness", "mm: the finished board, reached by resizing the cores"),
            k("outer_copper", "mm or \"1oz\": F.Cu and B.Cu"), k("inner_copper", "mm or \"0.5oz\": every inner copper layer"), k("copper", "[mm or oz, ...] every copper layer, top to bottom"),
            k("dielectrics", "[{type: core | prepreg, thickness, material, epsilon_r, loss_tangent, locked?, color?, sublayers?}, ...] every dielectric, top to bottom (one fewer than copper layers)"),
            k("layers", "{name: {...}} single layers by name: \"dielectric 1\", \"F.Cu\", \"In1.Cu\", \"F.Mask\", \"F.SilkS\", with the keys of their kind"),
            k("mask", "{thickness, material, epsilon_r, loss_tangent, color}: both solder masks"), k("silk", "{material, color}: both silkscreens"),
            en("finish", "", STACKUP_FINISHES), k("impedance_controlled", "bool"), en("edge_connector", "", &["none", "yes", "bevelled"]), k("edge_plating", "bool"),
        ], true)
        .ex(&[r#"{"stackup": "get"}"#, r#"{"stackup": "presets"}"#, r#"{"stackup": {"preset": "JLC04161H-7628", "finish": "ENIG", "impedance_controlled": true}}"#, r#"{"stackup": {"layers": {"dielectric 1": {"type": "prepreg", "thickness": 0.0994, "material": "3313", "epsilon_r": 4.1}}}}"#])
        .notes(&[
            "Answers {stackup: {copper_layers, thickness, finish, ..., layers: [rows top to bottom]}, changed: [\"dielectric 1.thickness: 0.48 -> 0.2104\", ...]}.",
            "Adding copper layers preserves enabled technical layers and updates the physical stackup. Removing layers or using an older runtime requires one stackup op alone with saving enabled and no unsaved edits. Occupied layers cannot be removed.",
            "A preset is the fab's published nominal build: before ordering controlled impedance compare it with the fab's current table. Track widths for an impedance follow from it: set the net classes after.",
        ]),
];
pub const STACKUP_PRESETS: &[&str] = &["JLC04161H-7628", "JLC04161H-3313", "JLC04161H-2116", "JLC06161H-3313", "JLC02161H", "generic-4-1.6"];
pub const STACKUP_FINISHES: &[&str] = &["None", "ENIG", "ENEPIG", "HAL SnPb", "HAL lead-free", "Hard gold", "Immersion tin", "Immersion nickel", "Immersion silver", "Immersion gold", "HT_OSP", "OSP", "User defined"];

/// The libraries' ops (`kedit/libtable.rs`, `kedit/parts.rs`): none touches the document's commit or its save.
pub const LIBRARY: &[OpDoc] = &[
    OpDoc::new("lib_table", "library", On::Both, Mode::Immediate, "The project's or the global sym-lib-table / fp-lib-table: list, add, update, remove an entry, or make a new empty library and enter it. Never write these files by hand.", "\"list\", \"plugin_types\", or {action, ...}")
        .arg(&[
            en("action", "(list)", &["list", "plugin_types", "add", "update", "upsert", "remove", "delete", "create_lib"]),
            en("kind", "list: both when left out; a write: from the uri, else the document's kind", &["symbol", "footprint", "both"]),
            en("scope", "list: both when left out; a write: project", &["project", "global", "both"]),
            k("name", "the library's nickname (also: nickname); every action but list and plugin_types needs it"),
            k("uri", "the library's file or folder (also: path): \"Drive.kicad_sym\", \"MyLib.pretty\", \"vendor/part.json\"; a relative path becomes ${KIPRJMOD}/..."),
            k("type", "the plugin type (also: plugin_type), from the uri when left out (.kicad_sym / .pretty: KiCad; .json: EasyEDA / JLCEDA Std); {lib_table: \"plugin_types\"} lists what this KiCad reads"),
            k("descr", "text (also: description)"), k("options", "the plugin's options text"), k("disabled", "bool"), k("hidden", "bool"),
            k("create", "true: make the empty .kicad_sym or .pretty when it is not there (create_lib does)"), k("reload", "false: do not reload the library in the running KiCad after"),
            k("optional", "remove: true makes an absent entry {removed: false}, not an error"), k("substituted", "list: true answers the uris with ${KIPRJMOD} filled in"),
        ], true)
        .ex(&[r#"{"lib_table": "list"}"#, r#"{"lib_table": {"action": "create_lib", "kind": "symbol", "name": "Drive", "descr": "Project symbols"}}"#, r#"{"lib_table": {"action": "upsert", "kind": "footprint", "name": "JMicron", "uri": "vendor/bridge.json"}}"#, r#"{"lib_table": {"action": "remove", "kind": "footprint", "name": "OldLib", "optional": true}}"#])
        .notes(&["Goes over KiCad's library-table IPC where the runtime has it, else edits the table file whole and reloads the library; the answer says which."]),
    OpDoc::new("lib_items", "library", On::Both, Mode::Read, "The entries of one library as the running KiCad has loaded it: also a plugin library (EasyEDA, HTTP, database) the files alone do not show. Symbols on a schematic, footprints on a board.", "{library, query?, limit?, offset?}")
        .arg(&[req("library", "the library's nickname"), k("query", "a part of the entry's name"), k("limit", "1 to 200"), k("offset", "rows to skip")], true)
        .ex(&[r#"{"lib_items": {"library": "LOTES", "query": "M2", "limit": 30}}"#]),
    OpDoc::new("lib_item", "library", On::Both, Mode::Read, "One library entry from the running KiCad: a symbol's pins or a footprint's pads, in mm.", "{id, limit?, offset?}")
        .arg(&[req("id", "\"Library:Name\""), k("limit", "pins or pads at most, 1 to 200"), k("offset", "rows to skip")], true)
        .ex(&[r#"{"lib_item": {"id": "LOTES:M2"}}"#])
        .notes(&["For a stock or project library, lib_inspect answers the same offline, with courtyard and 3D models."]),
    OpDoc::new("lib_save", "library", On::Both, Mode::Immediate, "Save one symbol or footprint into a project library: a copy of another library's entry, a definition you give, or a footprint as it stands on the board.", "{id, from | definition | footprint_id, overwrite?}")
        .arg(&[req("id", "\"ProjectLibrary:Name\" to write (the library is in the project's table: lib_table create_lib)"), k("from", "\"Library:Name\" to copy"), k("definition", "KiCad's own Footprint or SchematicSymbol object with an items array (kicad_ipc {describe} shows its fields)"), k("footprint_id", "board: a footprint's id from find"), k("overwrite", "true: replace an entry of that name")], true)
        .ex(&[r#"{"lib_save": {"id": "Drive:M2", "from": "LOTES:M2"}}"#])
        .notes(&["Exactly one of from, definition, footprint_id.", "Needs a KiCad runtime whose IPC writes libraries; one that cannot answers so, with nothing written."]),
    OpDoc::new("lib_import", "library", On::Both, Mode::Immediate, "Import a vendor or other-format library (an EasyEDA .json, another tool's library, KiCad text) into a project library, entry by entry.", "{library, source_path | source_text | source_library, ...}")
        .arg(&[req("library", "the project library's nickname to write into"), k("source_path", "a file or folder to read"), k("source_text", "KiCad's own library text"), k("source_library", "the nickname of a library in the tables"),
            k("source_plugin_type", "the source's format when it cannot be told from the path ({lib_table: \"plugin_types\"})"), k("names", "[\"entry\", ...] (all when left out)"), k("rename", "{old: new}"), k("overwrite", "bool"), k("dry_run", "true: say what would be imported, write nothing")], true)
        .ex(&[r#"{"lib_import": {"library": "Drive", "source_path": "vendor/bridge.json", "dry_run": true}}"#])
        .notes(&["Exactly one of source_path, source_text, source_library.", "Needs a KiCad runtime whose IPC imports libraries; one that cannot answers so, with nothing written."]),
];

/// `describe` itself.
pub const DESCRIBE: OpDoc = OpDoc::new("describe", "discover", On::Both, Mode::Offline, "What kicad_edit can do: every op, or one op's keys, values and examples. No KiCad, no document needed.", "true (every op), \"route\" (one op), \"add.zone\" (one item), or a topic: ops, add, kinds, selector, create, answer, capabilities, workflow")
    .ex(&[r#"{"describe": true}"#, r#"{"describe": "route"}"#, r#"{"describe": ["add.symbol", "kinds"]}"#])
    .notes(&["`path` may be left out of a call that only describes. Raw IPC commands and their fields: kicad_ipc {describe: \"...\"}."]);

/// Ops that live in a module of their own bring their rows here (`kedit.rs` lists them once: `EXTRA`).
pub fn all(extra: &'static [&'static [OpDoc]]) -> impl Iterator<Item = &'static OpDoc> {
    std::iter::once(&DESCRIBE).chain(OPS.iter()).chain(extra.iter().flat_map(|s| s.iter())).chain(CAPTURE.iter())
}

/// What `add` takes: (item, where, its keys, an example).
pub const ADD: &[(&str, On, &[Key], &str)] = &[
    ("track", On::Board, &[req("from", PT), req("to", PT), k("width", "mm (the net class's)"), req("layer", "\"F.Cu\""), k("net", "net name")], r#"{"track": {"from": [100, 100], "to": [110, 100], "width": 0.2, "layer": "F.Cu", "net": "/SDA"}}"#),
    ("via", On::Board, &[req("at", PT), k("size", "mm"), k("drill", "mm"), k("net", "net name"), k("layers", "[\"F.Cu\", \"B.Cu\"] the span (through when left out)")], r#"{"via": {"at": [110, 100], "size": 0.6, "drill": 0.3, "net": "GND"}}"#),
    ("zone", On::Board, &[
        req("outline", "[[x, y], ...] at least three corners in mm, or use corners"), k("corners", "alias for outline"),
        k("layers", "nonempty array of copper layers, default [F.Cu]"), k("layer", "one copper layer instead of layers"),
        k("name", "text"), k("priority", "unsigned 32-bit integer, higher fills first"),
        k("net", "net name, omit for unconnected copper"), k("clearance", "mm >= 0"), k("min_width", "positive mm"), k("min_thickness", "alias for min_width"),
        en("pad_connection", "solid also means full, tht or pth means pth_thermal", &["thermal", "full", "pth_thermal", "none", "inherited"]),
        k("connection", "alias for pad_connection"), k("zone_connection", "alias for pad_connection"),
        k("thermal_gap", "positive mm"), k("thermal_bridge_width", "positive mm"), k("thermal_spoke_width", "alias for thermal_bridge_width"), k("thermal_width", "alias for thermal_bridge_width"),
        k("keepout", "true blocks tracks, vias and pours. Or use {tracks?, vias?, copper?, pads?, footprints?} with only true entries blocked. No copper settings on rule areas"),
        k("keepout_tracks", "bool, flat flags imply keepout, default true"), k("keepout_vias", "bool, default true"),
        k("keepout_copper", "bool, default true"), k("keepout_pads", "bool, default false"), k("keepout_footprints", "bool, default false")],
        r#"{"zone": {"net": "GND", "layers": ["In1.Cu"], "outline": [[100, 100], [150, 100], [150, 140], [100, 140]]}}"#),
    ("shape", On::Board, &[en("shape_type", "", &["segment", "rect", "rounded_rect", "arc", "circle", "poly"]), k("from", PT), k("to", PT), k("mid", "an arc's middle point"), k("center", PT), k("radius", "mm"), k("points", "[[x, y], ...] a poly"), k("layer", "\"Edge.Cuts\", \"F.SilkS\", ..."), k("width", "stroke in mm (0.05)"), k("fill", "bool")],
        r#"{"shape": {"shape_type": "rounded_rect", "from": [20, 20], "to": [50, 40], "radius": 2, "layer": "Edge.Cuts"}}"#),
    ("text", On::Both, &[req("text", "the text"), req("at", PT), k("size", "mm, or [w, h]"), k("rot", "degrees"), en("justify", "", &["left", "center", "right"]), k("layer", "board only (F.SilkS)")], r#"{"text": {"text": "REV A", "at": [25, 25], "size": 1, "layer": "F.SilkS"}}"#),
    ("symbol", On::Schematic, &[req("lib", "\"Lib:Symbol\""), k("ref", "reference"), k("value", "text"), req("at", "[x, y] in mm, or a pin \"U7.2\""), k("rot", "degrees"), en("mirror", "", &["x", "y"]), k("unit", "number"), k("footprint", "\"Lib:Footprint\""), k("fields", "{name: text}"),
        k("pins", "{pin: net}: each pin joined to its net by a short wire and a power symbol or label"), k("allow_empty", "true: accept a symbol KiCad gives with no pins")], r#"{"symbol": {"lib": "Device:R", "ref": "R3", "value": "10k", "at": [100, 60], "pins": {"1": "+3V3", "2": "/EN"}}}"#),
    ("wire", On::Schematic, &[k("<list>", "[[x, y] or \"REF.PIN\", ...] the points; between pins it runs square")], r#"{"wire": ["U1.5", "R3.1"]}"#),
    ("label", On::Schematic, &[req("text", "the net's name"), req("at", "[x, y] or a pin \"U1.5\""), en("type", "Use local on one sheet, buses for groups, hierarchical for sheet pins and power symbols for rails. Never use global (legacy only).", &["local", "global", "hierarchical"]), en("dir", "the way the text runs from its anchor", &["left", "right", "up", "down"])], r#"{"label": {"text": "ENABLE", "at": "U1.5", "type": "local", "dir": "right"}}"#),
    ("junction", On::Schematic, &[k("<point>", PT)], r#"{"junction": [100, 60]}"#),
    ("no_connect", On::Schematic, &[k("<point>", "[x, y] or a pin \"U1.7\"")], r#"{"no_connect": "U1.7"}"#),
    ("sheet", On::Schematic, &[req("name", "the sheet's name"), req("file", "a new .kicad_sch below the folder (never one that exists)"), req("at", "the box's top left"), k("size", "[w, h] (made to fit the pins)"), k("pins", "[{name, side: left|right|top|bottom, type: input|output|bidirectional|tri_state|passive}]"), k("parent", "the sheet it goes on"),
        k("page", "page number"), k("paper", "as create's"), k("portrait", "bool"), k("title | date | rev | company | comments", "its title block")], r#"{"sheet": {"name": "Power", "file": "power.kicad_sch", "at": [40, 40], "pins": [{"name": "VIN", "side": "left", "type": "input"}]}}"#),
    ("@type", On::Both, &[k("<KiCad's own item>", "an object with \"@type\": KiCad's protobuf item as kicad_ipc {describe} shows it")], r#"{"@type": "type.googleapis.com/kiapi.board.types.Track", "...": "..."}"#),
];

/// A kind's row: what `find` answers and, with the same keys, what `set` writes.
pub const KINDS: &[(&str, On, &str)] = &[
    ("footprint", On::Board, "id, ref, value, at, rot, layer (+ dnp, in_bom, in_pos, in_sim when not default; fields with fields: true)"),
    ("pad", On::Board, "id, ref, pad, net, at, pin (+ size, rot, layer, shape, teardrop, mask_margin, paste_margin when present)"),
    ("track", On::Board, "id, from, to, width, layer, net"),
    ("arc", On::Board, "id, from, to, width, layer, net"),
    ("via", On::Board, "id, at, size, drill, net"),
    ("zone", On::Board, "id, name, net, layers, priority, clearance, min_width, pad_connection, thermal_gap, thermal_bridge_width, corners (count), type"),
    ("shape", On::Board, "id, layer, shape_type, width, fill and its geometry (from, to, mid, center, radius, points)"),
    ("net", On::Board, "name (read only)"),
    ("text", On::Both, "id, text, at, size, rot, justify (+ layer on a board)"),
    ("symbol", On::Schematic, "id, ref, value, at, rot, lib, unit, sheet (+ dnp, in_bom, on_board, in_pos, in_sim when not default; fields with fields: true)"),
    ("wire", On::Schematic, "id, from, to, type"),
    ("label", On::Schematic, "id, text, at, type"),
    ("junction", On::Schematic, "id, at"),
    ("no_connect", On::Schematic, "id, at"),
    ("sheet", On::Schematic, "id, name, file, at, size, page, pins: {name: [x, y]}, sheet"),
];

pub const TOPICS: &[&str] = &["ops", "add", "kinds", "selector", "create", "answer", "capabilities", "workflow"];

/// Runtime capabilities kicad_edit goes by, and what each changes (`kicad_ipc_status` lists what the runtime has).
pub const CAPS: &[(&str, &str)] = &[
    ("api-field-fixes", "a new symbol is created by its library id with its fields in one request; without it the hub places KiCad's own item whole (slower, same result)"),
];

/// The stages of a board from nothing to fabrication files, and the op or tool for each.
pub const WORKFLOW: &[(&str, &str)] = &[
    ("1 project", "kicad_edit {path: \".../boards/x/x.kicad_sch\", create: {paper, title}, ops} then the board: {path: \".../x.kicad_pcb\", create: {layers: 4, size: [w, h]}}. Never write .kicad_* files yourself."),
    ("2 parts and libraries", "pcbparts tools find parts; lib_search / lib_inspect (stock and project libraries, offline); lib_items / lib_item (plugin libraries, live); lib_table (register or make a library); lib_save / lib_import (bring a vendor or stock part into a project library); reload_library after a library file changed."),
    ("3 schematic", "pins -> plan_check -> plan_apply (the kicad-schematic-capture skill), or add symbols with pins: {pin: net}; then audit and nets. ERC is in every saving call's `check`."),
    ("4 board setup", "stackup (layers, thicknesses, materials, finish, fab presets); netclass; rule (custom DRC rules)."),
    ("5 schematic to board", "import_netlist: true on the board (dry_run first to see what it would do)."),
    ("6 placement", "Default to place_board after positioning anchors. Use move / flip / place (one part by a pin) for local edits. Exchange with set footprint: \"Lib:Name\"."),
    ("7 routing", "route (never compute track coordinates); corridor to measure room; check for a what-if; add zone / via; refill. DRC with schematic parity is in every saving call's `check`."),
    ("8 outputs", "the kistack kicad-export and kicad-gerbers skills (kicad-cli: Gerbers, drill, BOM, position, STEP), viewer_render for pictures."),
];

fn key_json(key: &Key) -> Value {
    let mut o = Map::new();
    o.insert("type".into(), json!(key.ty));
    if !key.values.is_empty() { o.insert("values".into(), json!(key.values)); }
    if key.required { o.insert("required".into(), json!(true)); }
    Value::Object(o)
}
fn keys_json(keys: &[Key]) -> Value { Value::Object(keys.iter().map(|x| (x.name.to_string(), key_json(x))).collect()) }
fn examples(ex: &[&str]) -> Value { json!(ex.iter().map(|e| serde_json::from_str::<Value>(e).unwrap_or_else(|_| json!(e))).collect::<Vec<_>>()) }

/// One op in full. `fields` are the keys inside the verb's object, `beside` the keys next to the verb.
pub fn op_json(d: &OpDoc) -> Value {
    let mut o = json!({"op": d.name, "on": d.on.name(), "mode": d.mode.name(), "effect": d.mode.says(), "summary": d.summary, "value": d.value});
    if !d.arg.is_empty() { o["fields"] = keys_json(d.arg) }
    if !d.top.is_empty() { o["beside"] = keys_json(d.top) }
    if !d.examples.is_empty() { o["examples"] = examples(d.examples) }
    if !d.notes.is_empty() { o["notes"] = json!(d.notes) }
    if !d.wants.is_empty() { o["wants_capability"] = json!(d.wants) }
    if d.name == "add" { o["items"] = json!(ADD.iter().map(|a| a.0).collect::<Vec<_>>()); o["more"] = json!("{describe: \"add.zone\"} for one item's keys"); }
    o
}

fn add_json(a: &(&str, On, &[Key], &str)) -> Value {
    json!({"add": a.0, "on": a.1.name(), "fields": keys_json(a.2), "example": {"add": [serde_json::from_str::<Value>(a.3).unwrap_or(Value::Null)]}})
}

/// Edit distance, for the nearest valid name.
pub fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0]; row[0] = i;
        for j in 1..=b.len() { let cur = row[j]; row[j] = (prev + usize::from(a[i - 1] != b[j - 1])).min(row[j] + 1).min(row[j - 1] + 1); prev = cur; }
    }
    row[b.len()]
}
/// The names nearest `word` (three at most): a small edit away, or one containing the other.
pub fn nearest<'a>(word: &str, names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let w = word.to_ascii_lowercase().replace(['-', ' '], "_");
    let mut hits: Vec<(usize, &str)> = names.into_iter().filter_map(|n| {
        let d = distance(&w, n);
        let limit = match w.len().min(n.len()) { 0..=2 => 0, 3..=5 => 1, _ => 2 };
        if d <= limit { Some((d, n)) } else if w.len() >= 3 && (n.contains(w.as_str()) || (n.len() >= 4 && w.contains(n))) { Some((3, n)) } else { None }
    }).collect();
    hits.sort(); hits.dedup(); hits.into_iter().take(3).map(|h| h.1).collect()
}
fn or_list(names: &[&str]) -> String { names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(" or ") }

/// What people call things `kicad_edit` names otherwise: the word, and the op that does it.
const ALIASES: &[(&str, &str)] = &[
    ("update", "set"), ("modify", "set"), ("edit", "set"), ("change", "set"), ("remove", "delete"), ("create", "add"), ("insert", "add"), ("list", "find"), ("get", "find"), ("query", "find"), ("search", "find"), ("select", "find"),
    ("autoroute", "route"), ("connect", "route"), ("drc", "check"), ("erc", "audit"), ("fill", "refill"), ("zone_fill", "refill"), ("pour", "refill"), ("rotate", "move"), ("mirror", "flip"),
    ("update_pcb", "import_netlist"), ("sync", "import_netlist"), ("update_pcb_from_schematic", "import_netlist"), ("netlist", "import_netlist"), ("net_class", "netclass"), ("netclasses", "netclass"), ("design_rule", "rule"), ("rules", "rule"), ("dru", "rule"),
    ("layers", "stackup"), ("layer_stack", "stackup"), ("board_setup", "stackup"), ("get_stackup", "stackup"), ("set_stackup", "stackup"),
    ("help", "describe"), ("capabilities", "describe"), ("ops", "describe"), ("schema", "describe"), ("usage", "describe"),
    ("paper", "page_settings"), ("page", "page_settings"), ("title", "title_block"), ("reload", "reload_library"), ("save", ""), ("open", ""), ("undo", "revert"),
    ("symbol", "add"), ("footprint", "place_footprint"), ("track", "add"), ("via", "add"), ("zone", "add"), ("wire", "add"), ("label", "add"), ("text", "add"), ("shape", "add"), ("sheet", "add"),
    ("lib_add", "lib_table"), ("add_library", "lib_table"), ("library", "lib_search"), ("libraries", "lib_search"), ("lib_list", "lib_search"), ("import", "lib_import"), ("lib_table_add", "lib_table"), ("sym_lib_table", "lib_table"), ("fp_lib_table", "lib_table"),
];
const ITEMS: &[&str] = &["symbol", "track", "via", "zone", "wire", "label", "text", "shape", "sheet", "junction", "no_connect"];

/// The error for an op object no verb names. `keys` are the object's keys, `names` every verb.
pub fn unknown_op(keys: &[&str], names: &[&str]) -> String {
    let all = names.join(", ");
    if keys.is_empty() { return format!("an op is an object named by its verb, {{\"find\": {{...}}}}: one of {all}. {{\"describe\": true}} lists what each does") }
    let got = keys.iter().map(|x| format!("`{x}`")).collect::<Vec<_>>().join(", ");
    for key in keys {
        let low = key.to_ascii_lowercase();
        if ITEMS.contains(&low.as_str()) && names.contains(&"add") { return format!("`{key}` is not an op but an item `add` takes: {{\"add\": [{{\"{low}\": {{...}}}}]}} ({{\"describe\": \"add.{low}\"}} shows its keys). Ops: {all}") }
        if let Some((_, to)) = ALIASES.iter().find(|(a, _)| *a == low) {
            if to.is_empty() { return format!("`{key}` is not an op: kicad_edit opens the document and saves it itself (save: false on the call leaves it unsaved). Ops: {all}") }
            if names.contains(to) { return format!("`{key}` is not an op: use `{to}` ({{\"describe\": \"{to}\"}} shows its keys). Ops: {all}") }
        }
        let near = nearest(key, names.iter().copied());
        if !near.is_empty() { return format!("`{key}` is not an op: did you mean {}? ({{\"describe\": \"{}\"}} shows its keys.) Ops: {all}", or_list(&near), near[0]) }
    }
    format!("no key of this op names a verb (got {got}): an op is one of {all}. {{\"describe\": true}} lists what each does, {{\"describe\": \"<op>\"}} one op's keys")
}

/// A key the op does not have that is one edit from one it has (`ripip` for `ripup`): the error, else None. Only where
/// the op's key list is complete (`closed_*`); a key far from every name is left to the op.
pub fn stray_key(d: &OpDoc, op: &Value) -> Option<String> {
    let known = |keys: &'static [Key]| -> Vec<&'static str> { keys.iter().flat_map(|x| x.name.split(" | ")).filter(|n| !n.starts_with('<')).collect() };
    let check = |have: Vec<&'static str>, got: &Map<String, Value>, what: &str| -> Option<String> {
        got.keys().filter(|g| g.as_str() != d.name && !have.contains(&g.as_str())).find_map(|g| {
            let near = nearest(g, have.iter().copied()); let near: Vec<&str> = near.into_iter().filter(|n| distance(&g.to_ascii_lowercase(), n) <= 2).collect();
            if near.is_empty() { return None }
            Some(format!("{what} has no key `{g}`: did you mean {}? Its keys: {} ({{\"describe\": \"{}\"}})", or_list(&near), have.join(", "), d.name))
        })
    };
    let o = op.as_object()?;
    if d.closed_top { if let Some(e) = check(known(d.top), o, d.name) { return Some(e) } }
    if d.closed_arg { for a in match &op[d.name] { Value::Array(a) => a.iter().collect::<Vec<_>>(), v => vec![v] } { if let Some(e) = a.as_object().and_then(|a| check(known(d.arg), a, &format!("{}'s object", d.name))) { return Some(e) } } }
    None
}

/// `{describe: ...}` answered. `board`: the document's kind when the call names one (ops of the other kind are left out
/// of the list, never refused by name). `caps`: the runtime's capabilities when known.
pub fn describe(arg: &Value, board: Option<bool>, caps: Option<&[String]>, extra: &'static [&'static [OpDoc]]) -> Result<Value, String> {
    match arg {
        Value::Array(a) => Ok(Value::Array(a.iter().map(|t| describe(t, board, caps, extra)).collect::<Result<Vec<_>, _>>()?)),
        Value::Null | Value::Bool(_) => topic("ops", board, caps, extra),
        Value::String(s) => topic(s.trim(), board, caps, extra),
        Value::Object(o) => match o.get("op").or(o.get("topic")).or(o.get("query")) { Some(t @ Value::String(_)) => describe(t, board, caps, extra), _ => Err("describe is true (every op), an op's name (\"route\"), an item (\"add.zone\") or a topic (ops, add, kinds, selector, create, answer, capabilities, workflow), or a list of those".into()) },
        _ => Err("describe is true, an op's name, or a topic".into()),
    }
}

fn topic(t: &str, board: Option<bool>, caps: Option<&[String]>, extra: &'static [&'static [OpDoc]]) -> Result<Value, String> {
    let fits = |on: On| board.is_none_or(|b| on.fits(b));
    let low = t.to_ascii_lowercase(); let low = low.trim_start_matches("kicad_edit.").trim();
    match low {
        "" | "ops" | "all" | "help" | "true" | "*" => {
            let mut stages = Map::new();
            for (stage, what) in STAGES {
                let rows: Vec<Value> = all(extra).filter(|d| d.stage == *stage && fits(d.on)).map(|d| json!({"op": d.name, "on": d.on.name(), "mode": d.mode.name(), "does": d.summary, "value": d.value})).collect();
                if !rows.is_empty() { stages.insert(stage.to_string(), json!({"for": what, "ops": rows})); }
            }
            Ok(json!({
                "tool": "kicad_edit {path, ops: [...], create?, message?, save?, check?, show?, person_seen?}",
                "units": "lengths mm, angles degrees, layers as KiCad names them (F.Cu), parts by reference (R3), pads and pins as REF.PAD (U1.4)",
                "modes": {"read": Mode::Read.says(), "commit": Mode::Commit.says(), "immediate": Mode::Immediate.says(), "offline": Mode::Offline.says()},
                "stages": stages,
                "more": {"one op": "{describe: \"route\"}", "what add takes": "{describe: \"add\"} or {describe: \"add.zone\"}", "topics": TOPICS, "raw IPC commands and fields": "kicad_ipc {describe: \"\"} or {describe: \"GetBoardStackup\"}", "the runtime's capabilities": "kicad_ipc_status"},
            }))
        }
        "add" => Ok(json!({"op": "add", "value": "[{<item>: {...}}, ...]", "items": ADD.iter().filter(|a| fits(a.1)).map(add_json).collect::<Vec<_>>()})),
        "kinds" | "kind" | "rows" | "row" => Ok(json!({"kinds": KINDS.iter().filter(|x| fits(x.1)).map(|x| json!({"kind": x.0, "on": x.1.name(), "row": x.2})).collect::<Vec<_>>(), "note": "find answers these rows; set writes the same keys ({set: {kind, ...match}, key: value})"})),
        "selector" | "selectors" | "match" => Ok(json!({"selector": "{kind, ...match}", "match": {
            "<row key>": "equals the row's value; text takes * and ?; a list is any-of", "ref": "\"R3\", \"C*\", [\"R1\", \"R2\"]: a reference named outright that is not there is an error",
            "near": "[x, y, radius] in mm (a track or wire is near anywhere along it)", "sheet": "schematic: a sheet's name or path", "id": "an item's uuid", "limit": "find: rows at most (200)"},
            "short forms": {"\"R3\" / [\"R3\", \"C5\"]": "parts by reference", "\"U1.4\"": "a pad (board) or pin (schematic)", "{ref, field}": "one of a part's field texts"}})),
        "create" | "new" => Ok(json!({"create": "kicad_edit {path, create: true | {...}, ops?}: path is a .kicad_sch or .kicad_pcb that does not exist; its .kicad_pro is made beside it when the folder has none. Never overwrites.", "fields": {
            "paper": {"type": "A5..A0, A..E, USLetter, USLegal, USLedger, or [w, h] in mm (A4)"}, "portrait": {"type": "bool"}, "title | date | rev | company": {"type": "text"}, "comments": {"type": "[text, ...] nine at most"},
            "layers": {"type": "board: copper layers, 2 or an even count to 32"}, "thickness": {"type": "board: mm (1.6)"}, "size": {"type": "board: [w, h] a rectangular Edge.Cuts outline"}, "at": {"type": "board: the outline's top left ([100, 100])"}},
            "examples": [{"path": "/abs/boards/main/main.kicad_sch", "create": {"paper": "A3", "title": "Main"}}, {"path": "/abs/boards/main/main.kicad_pcb", "create": {"layers": 4, "size": [60, 22]}}],
            "note": "a sub-sheet is not a create: {add: [{sheet: {name, file, at, pins}}]} on the root schematic"})),
        "answer" | "result" | "results" | "errors" | "error" => Ok(json!({"answer": {
            "results": "one per op, in order", "saved": "whether the document was saved (not_saved says why not)", "check": "{by, new: [findings this call added], more, elsewhere, left, gone}: KiCad's DRC with schematic parity (board) or ERC (schematic), before against after",
            "nets": "schematic: the saved net of every pin of the parts the call touched", "served_by": "headless, embedded, both, or null (nothing reached KiCad)", "created": "the files a create made"},
            "error": {"error": "what failed, as `op N (verb): why`, and what of the call was kept", "committed_through": "the last op whose changes were kept, when a find or sheet split the commit", "dropped_ops": "the ops to send again", "replay_unsafe": "true: read the document before sending anything again"}})),
        "capabilities" | "caps" | "capability" => {
            let mut o = json!({"capabilities kicad_edit goes by": CAPS.iter().map(|x| json!({"capability": x.0, "with it": x.1, "has": caps.map(|have| have.iter().any(|h| h == x.0))})).collect::<Vec<_>>(),
                "ops that want one": all(extra).filter(|d| !d.wants.is_empty()).map(|d| json!({"op": d.name, "wants": d.wants, "has": caps.map(|have| have.iter().any(|h| h == d.wants))})).collect::<Vec<_>>(),
                "note": "an op whose capability is missing says so and what it did instead; it is never a reason to edit KiCad's files by hand. kicad_ipc_status answers the running KiCad's version and full list"});
            if let Some(have) = caps { o["runtime"] = json!(have) } else { o["runtime"] = json!("not asked (no document in this call): give path, or call kicad_ipc_status") }
            Ok(o)
        }
        "workflow" | "stages" | "flow" => Ok(json!({"workflow": WORKFLOW.iter().map(|x| json!({"stage": x.0, "with": x.1})).collect::<Vec<_>>()})),
        _ => {
            if let Some(item) = low.strip_prefix("add.") {
                return match ADD.iter().find(|a| a.0 == item) { Some(a) => Ok(add_json(a)), None => { let near = nearest(item, ADD.iter().map(|a| a.0)); Err(format!("add takes no `{item}`{}: {}", if near.is_empty() { String::new() } else { format!(" (did you mean {}?)", or_list(&near)) }, ADD.iter().map(|a| a.0).collect::<Vec<_>>().join(", "))) } }
            }
            if let Some(d) = all(extra).find(|d| d.name == low) { return Ok(op_json(d)) }
            if let Some(a) = ADD.iter().find(|a| a.0 == low) { return Ok(add_json(a)) }
            if let Some(x) = KINDS.iter().find(|x| x.0 == low) { return Ok(json!({"kind": x.0, "on": x.1.name(), "row": x.2})) }
            let names: Vec<&str> = all(extra).map(|d| d.name).collect();
            if let Some((_, to)) = ALIASES.iter().find(|(a, to)| *a == low && names.contains(to)) { if let Some(d) = all(extra).find(|d| d.name == *to) { let mut o = op_json(d); o["asked"] = json!(format!("`{t}` is `{to}` here")); return Ok(o) } }
            // a word in what an op does: the ops that mention it
            let hits: Vec<Value> = all(extra).filter(|d| d.summary.to_ascii_lowercase().contains(low) || d.arg.iter().chain(d.top).any(|x| x.name.split(" | ").any(|n| n == low))).map(|d| json!({"op": d.name, "does": d.summary})).collect();
            if !hits.is_empty() { return Ok(json!({"asked": t, "ops that mention it": hits, "more": "{describe: \"<op>\"}"})) }
            let near = nearest(low, names.iter().copied().chain(TOPICS.iter().copied()));
            Err(format!("describe knows no `{t}`{}. Ops: {}. Topics: {}. A raw IPC command or message: kicad_ipc {{describe: \"{t}\"}}", if near.is_empty() { String::new() } else { format!(": did you mean {}?", or_list(&near)) }, names.join(", "), TOPICS.join(", ")))
        }
    }
}

/// Whether a call is only `describe` ops (answered without a path, a lock or KiCad).
pub fn only_describes(ops: &Value) -> bool { ops.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|o| o.as_object().is_some_and(|o| o.contains_key("describe") || o.contains_key("help")))) }
/// The whole answer of such a call.
pub fn run_offline(ops: &[Value], board: Option<bool>, caps: Option<&[String]>, extra: &'static [&'static [OpDoc]]) -> (bool, Value) {
    let mut ok = true;
    let results: Vec<Value> = ops.iter().map(|o| describe(o.get("describe").or(o.get("help")).unwrap_or(&Value::Null), board, caps, extra).unwrap_or_else(|e| { ok = false; json!({"error": e}) })).collect();
    (ok, json!({"results": results, "saved": false, "served_by": null}))
}

#[cfg(test)]
mod tests {
    use super::*;
    const NONE: &[&[OpDoc]] = &[];
    fn names() -> Vec<&'static str> { all(NONE).map(|d| d.name).collect() }

    #[test] fn every_example_is_json_named_by_its_op_and_uses_only_documented_keys() {
        for d in all(NONE) {
            assert!(!d.examples.is_empty(), "{} has no example", d.name);
            for e in d.examples {
                let v: Value = serde_json::from_str(e).unwrap_or_else(|x| panic!("{}: {e}: {x}", d.name));
                assert!(v.get(d.name).is_some(), "{}'s example does not name it: {e}", d.name);
                assert_eq!(stray_key(d, &v), None, "{e}");
                if d.closed_top { for key in v.as_object().unwrap().keys().filter(|x| *x != d.name) { assert!(d.top.iter().any(|t| t.name.split(" | ").any(|n| n == key)), "{}: example key `{key}` is not documented", d.name) } }
            }
        }
        for a in ADD { let v: Value = serde_json::from_str(a.3).unwrap(); assert!(v.get(a.0).is_some(), "{}", a.3) }
    }
    #[test] fn names_are_unique_and_every_stage_is_known() {
        let n = names(); for x in &n { assert_eq!(n.iter().filter(|y| y == &x).count(), 1, "{x} twice") }
        for d in all(NONE) { assert!(STAGES.iter().any(|s| s.0 == d.stage), "{}: stage {}", d.name, d.stage) }
    }
    #[test] fn the_index_lists_every_op_once_and_only_the_documents_kind() {
        let v = describe(&json!(true), None, None, NONE).unwrap();
        let listed: Vec<String> = v["stages"].as_object().unwrap().values().flat_map(|s| s["ops"].as_array().unwrap().iter().map(|o| o["op"].as_str().unwrap().to_string())).collect();
        for n in names() { assert_eq!(listed.iter().filter(|l| *l == n).count(), 1, "{n}") }
        let sch = describe(&json!("ops"), Some(false), None, NONE).unwrap().to_string();
        assert!(!sch.contains("\"op\":\"route\"") && sch.contains("\"op\":\"plan_check\""), "{sch}");
        let pcb = describe(&json!("ops"), Some(true), None, NONE).unwrap().to_string();
        assert!(pcb.contains("\"op\":\"route\"") && !pcb.contains("\"op\":\"plan_check\""), "{pcb}");
    }
    #[test] fn one_op_answers_its_keys_values_and_examples() {
        let v = describe(&json!("route"), None, None, NONE).unwrap();
        assert_eq!(v["op"], "route"); assert_eq!(v["mode"], "commit"); assert!(v["beside"]["ripup"]["type"].is_string()); assert_eq!(v["examples"][0]["route"][0], "/SDA");
        let v = describe(&json!("reload_library"), None, None, NONE).unwrap();
        assert_eq!(v["fields"]["type"]["values"], json!(["symbol", "footprint", "design_block"]));
        let v = describe(&json!("add.zone"), None, None, NONE).unwrap();
        assert_eq!(v["fields"]["pad_connection"]["values"][0], "thermal"); assert_eq!(v["fields"]["outline"]["required"], true);
        assert_eq!(v["fields"]["corners"]["type"], "alias for outline");
        assert_eq!(describe(&json!(["kinds", "selector", "create", "answer", "workflow", "capabilities", "add"]), None, None, NONE).unwrap().as_array().unwrap().len(), 7);
    }
    #[test] fn a_word_that_is_not_an_op_finds_one() {
        assert_eq!(describe(&json!("autoroute"), None, None, NONE).unwrap()["op"], "route");
        assert_eq!(describe(&json!("zone"), None, None, NONE).unwrap()["add"], "zone");
        assert_eq!(describe(&json!("footprint"), None, None, NONE).unwrap()["kind"], "footprint");
        assert!(describe(&json!("decoupling"), None, None, NONE).unwrap()["ops that mention it"][0]["op"] == "place");
        let e = describe(&json!("roote"), None, None, NONE).unwrap_err(); assert!(e.contains("did you mean `route`"), "{e}");
        let e = describe(&json!("xyzzy"), None, None, NONE).unwrap_err(); assert!(e.contains("Ops: describe, find") && e.contains("kicad_ipc {describe: \"xyzzy\"}"), "{e}");
        let e = describe(&json!("add.zon"), None, None, NONE).unwrap_err(); assert!(e.contains("did you mean `zone`"), "{e}");
    }
    #[test] fn an_unknown_op_says_the_nearest_the_alias_or_the_item() {
        let n = names();
        let e = unknown_op(&["rout", "ripup"], &n); assert!(e.contains("`rout` is not an op: did you mean `route`") && e.contains("{\"describe\": \"route\"}"), "{e}");
        let e = unknown_op(&["update", "value"], &n); assert!(e.contains("use `set`"), "{e}");
        let e = unknown_op(&["zone"], &n); assert!(e.contains("{\"add\": [{\"zone\": {...}}]}") && e.contains("add.zone"), "{e}");
        let e = unknown_op(&["save"], &n); assert!(e.contains("saves it itself"), "{e}");
        let e = unknown_op(&["frobnicate"], &n); assert!(e.contains("got `frobnicate`") && e.contains("find, move, set"), "{e}");
        let e = unknown_op(&[], &n); assert!(e.contains("{\"find\": {...}}"), "{e}");
        // an alias to an op this build does not have is not offered
        let e = unknown_op(&["get_stackup"], &n); assert!(!e.contains("use `stackup`"), "{e}");
    }
    #[test] fn a_misspelt_key_is_named_with_the_right_one_and_a_right_key_is_not() {
        let route = all(NONE).find(|d| d.name == "route").unwrap();
        let e = stray_key(route, &json!({"route": ["/A"], "ripip": true})).unwrap(); assert!(e.contains("route has no key `ripip`: did you mean `ripup`") && e.contains("width, layers"), "{e}");
        assert_eq!(stray_key(route, &json!({"route": ["/A"], "ripup": true, "budget": 5, "atomic": true, "via": {"size": 0.6, "drill": 0.3}})), None);
        assert_eq!(stray_key(route, &json!({"route": ["/A"], "something_far": 1})), None);
        let nc = all(NONE).find(|d| d.name == "netclass").unwrap();
        let e = stray_key(nc, &json!({"netclass": {"name": "USB", "trackwidth": 0.2}})).unwrap(); assert!(e.contains("netclass's object has no key `trackwidth`: did you mean `track_width`"), "{e}");
        assert_eq!(stray_key(nc, &json!({"netclass": {"name": "USB", "track_width": 0.2, "patterns": ["/D*"]}})), None);
        // an open op is never second-guessed
        let set = all(NONE).find(|d| d.name == "set").unwrap(); assert_eq!(stray_key(set, &json!({"set": "R1", "valeu": "1k"})), None);
    }
    #[test] fn nearest_is_strict_for_short_names() {
        assert!(nearest("at", ["rot", "to"]).is_empty()); assert_eq!(nearest("fnd", ["find", "flip"]), vec!["find"]); assert_eq!(nearest("lib", ["lib_search", "lib_inspect", "find"]), vec!["lib_inspect", "lib_search"]);
        assert_eq!(distance("kitten", "sitting"), 3);
    }
    #[test] fn a_call_of_describes_alone_is_answered_whole() {
        assert!(only_describes(&json!([{"describe": true}, {"help": "route"}]))); assert!(!only_describes(&json!([{"describe": true}, {"find": {"kind": "via"}}]))); assert!(!only_describes(&json!([])));
        let (ok, v) = run_offline(&[json!({"describe": "route"}), json!({"describe": "nope"})], None, None, NONE);
        assert!(!ok); assert_eq!(v["results"][0]["op"], "route"); assert!(v["results"][1]["error"].as_str().unwrap().contains("describe knows no `nope`")); assert_eq!(v["saved"], false);
    }
}
