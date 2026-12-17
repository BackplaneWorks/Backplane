//! User-defined keyboard shortcuts. Editor files remain authoritative and are
//! re-read on every request, including immediately before a read-modify-write.
use crate::{
    files::kicad::libtables,
    hub::{now_ms, Hub},
    solidcraft::embed,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
include!("shortcut_table.rs");
type Map = BTreeMap<String, String>;
type Result<T> = std::result::Result<T, String>;
type Definition = (&'static str, &'static str, &'static str, &'static str);
const KICAD: &[Definition] = &[
    (
        "pcbnew.InteractiveRouter.SingleTrack",
        "Route a track",
        "Draw copper traces between pads",
        "x",
    ),
    (
        "pcbnew.InteractiveRouter.DiffPair",
        "Route a differential pair",
        "Connect paired signals together",
        "6",
    ),
    (
        "pcbnew.InteractiveEdit.rotateCcw",
        "Rotate footprint",
        "Turn selection counterclockwise",
        "r",
    ),
    (
        "pcbnew.InteractiveEdit.rotateCw",
        "Rotate clockwise",
        "Turn selection to the right",
        "shift-r",
    ),
    (
        "pcbnew.InteractiveEdit.flip",
        "Flip footprint",
        "Move between front and back copper",
        "f",
    ),
    (
        "eeschema.InteractiveDrawingLineWireBus.drawWires",
        "Draw a wire",
        "Connect schematic pins and nets",
        "w",
    ),
    (
        "eeschema.InteractiveDrawing.placeSymbol",
        "Add symbol",
        "Place a component on the schematic",
        "a",
    ),
    (
        "eeschema.InteractiveEdit.rotateCCW",
        "Rotate symbol",
        "Turn selection counterclockwise",
        "r",
    ),
    (
        "common.Interactive.measureTool",
        "Measure distance",
        "Check spacing with the ruler",
        "ctrl-shift-m",
    ),
    (
        "common.Control.zoomFitScreen",
        "Zoom to fit",
        "Frame the whole design",
        "home",
    ),
    (
        "pcbnew.InteractiveRouter.PlaceVia",
        "Place a via",
        "Switch copper layers while routing a track",
        "v",
    ),
    (
        "pcbnew.InteractiveRouter.PlaceBlindVia",
        "Place blind via",
        "Route between selected layers",
        "alt-shift-v",
    ),
    (
        "pcbnew.InteractiveRouter.PlaceMicroVia",
        "Place microvia",
        "Connect adjacent copper layers",
        "",
    ),
    (
        "pcbnew.EditorControl.placeFootprint",
        "Add footprint",
        "Place a component on the PCB",
        "a",
    ),
    (
        "pcbnew.InteractiveMove.move",
        "Move footprint",
        "Reposition selected board items",
        "m",
    ),
    (
        "pcbnew.InteractiveEdit.properties",
        "Footprint properties",
        "Edit the selected board item",
        "e",
    ),
    (
        "pcbnew.InteractiveDrawing.via",
        "Add standalone via",
        "Stitch copper without starting a route",
        "",
    ),
    (
        "pcbnew.EditorControl.highlightNet",
        "Highlight net",
        "Follow a signal across the PCB",
        "",
    ),
    (
        "eeschema.InteractiveMove.move",
        "Move symbol",
        "Reposition without stretching wires",
        "m",
    ),
    (
        "eeschema.InteractiveMove.drag",
        "Drag symbol",
        "Move a symbol and keep wires connected",
        "g",
    ),
    (
        "eeschema.InteractiveEdit.rotateCW",
        "Rotate symbol clockwise",
        "Turn the selection to the right",
        "shift-r",
    ),
    (
        "eeschema.InteractiveEdit.properties",
        "Symbol properties",
        "Change value, reference or footprint",
        "e",
    ),
    (
        "eeschema.InteractiveDrawing.placeLabel",
        "Add net label",
        "Name a signal on the current sheet",
        "l",
    ),
    (
        "eeschema.InteractiveDrawing.placePowerSymbol",
        "Add power symbol",
        "Place ground or a supply rail",
        "p",
    ),
    (
        "eeschema.InteractiveDrawing.placeJunction",
        "Add junction",
        "Connect crossing wires",
        "j",
    ),
    (
        "eeschema.InteractiveDrawing.placeNoConnect",
        "Mark no connection",
        "Leave a pin intentionally open",
        "q",
    ),
    (
        "eeschema.InteractiveDrawingLineWireBus.drawBuses",
        "Draw bus",
        "Group several signals into one bus",
        "b",
    ),
    (
        "eeschema.EditorControl.highlightNet",
        "Highlight signal",
        "Follow a net through the schematic",
        "",
    ),
    (
        "common.Interactive.undo",
        "Undo edit",
        "Reverse your last design change",
        "ctrl-z",
    ),
    (
        "common.Interactive.redo",
        "Redo edit",
        "Restore a change you undid",
        "ctrl-y",
    ),
    (
        "common.Interactive.delete",
        "Delete selection",
        "Remove items from the design",
        "delete",
    ),
    (
        "common.Interactive.duplicate",
        "Duplicate selection",
        "Place a second copy of the selected items",
        "ctrl-d",
    ),
    (
        "common.Interactive.copy",
        "Copy selection",
        "Send selected items to the clipboard",
        "ctrl-c",
    ),
    (
        "common.Interactive.cut",
        "Cut selection",
        "Remove selected items and keep a copy",
        "ctrl-x",
    ),
    (
        "common.Interactive.paste",
        "Paste selection",
        "Place items from the clipboard",
        "ctrl-v",
    ),
    (
        "common.Interactive.find",
        "Find in design",
        "Search references, values and text",
        "ctrl-f",
    ),
    (
        "common.Control.save",
        "Save design",
        "Write changes to the current document",
        "ctrl-s",
    ),
    (
        "common.Control.zoomIn",
        "Zoom in",
        "See finer detail around the pointer",
        "f1",
    ),
    (
        "common.Control.zoomOut",
        "Zoom out",
        "See more of the design",
        "f2",
    ),
    (
        "common.Control.zoomFitSelection",
        "Zoom to selection",
        "Frame only the selected objects",
        "",
    ),
    (
        "common.Control.show3DViewer",
        "Open 3D viewer",
        "Inspect the assembled circuit board",
        "alt-3",
    ),
];
const SOLID: &[Definition] = &[
    (
        "view.fit",
        "Zoom to fit",
        "Frame the selected body or model",
        "f6",
    ),
    (
        "view.orbit_mode",
        "Orbit",
        "Rotate the camera around the model",
        "",
    ),
    (
        "view.pan_mode",
        "Pan",
        "Move the camera across the scene",
        "",
    ),
    ("view.zoom_mode", "Zoom", "Move closer or farther away", ""),
    (
        "sketch.create",
        "Create sketch",
        "Draw a profile on a plane",
        "",
    ),
    (
        "solid.extrude",
        "Extrude",
        "Pull a sketch into a solid body",
        "e",
    ),
    (
        "inspect.measure",
        "Measure",
        "Inspect dimensions and distances",
        "i",
    ),
    (
        "inspect.section",
        "Section analysis",
        "Cut through a body to inspect its interior",
        "",
    ),
    (
        "solid.revolve",
        "Revolve",
        "Spin a profile around an axis",
        "",
    ),
    (
        "sketch.line",
        "Sketch line",
        "Draw a straight segment between two points",
        "l",
    ),
    (
        "sketch.dimension",
        "Sketch dimension",
        "Set a length, radius or angle",
        "d",
    ),
    (
        "sketch.rectangle.center",
        "Center rectangle",
        "Draw a rectangle from its midpoint",
        "",
    ),
    (
        "sketch.arc.three_point",
        "Three-point arc",
        "Curve a sketch through three points",
        "",
    ),
    (
        "sketch.finish",
        "Finish sketch",
        "Return to the solid model",
        "",
    ),
    ("solid.fillet", "Fillet", "Round sharp edges on a body", "f"),
    (
        "solid.chamfer",
        "Chamfer",
        "Bevel edges with a flat angled face",
        "",
    ),
    (
        "solid.hole",
        "Hole",
        "Cut a circular opening in a body",
        "h",
    ),
    (
        "solid.shell",
        "Shell",
        "Hollow a body to a wall thickness",
        "",
    ),
    (
        "solid.mirror",
        "Mirror",
        "Reflect features across a plane",
        "",
    ),
    (
        "construct.plane",
        "Construction plane",
        "Create a reference for a new sketch",
        "",
    ),
    (
        "view.home",
        "Home view",
        "Restore the default camera direction",
        "",
    ),
    (
        "view.isometric",
        "Isometric view",
        "See three faces of the model at once",
        "",
    ),
    (
        "view.front",
        "Front view",
        "Look straight at the front plane",
        "",
    ),
    (
        "view.right",
        "Right view",
        "Look along the side of the model",
        "",
    ),
    (
        "view.normal_to",
        "Normal to face",
        "Look straight at a selected surface",
        "",
    ),
    (
        "view.grid",
        "Toggle grid",
        "Show or hide the modeling grid",
        "",
    ),
    (
        "ui.toggle_visibility",
        "Toggle visibility",
        "Show or hide selected bodies",
        "",
    ),
    (
        "edit.undo",
        "Undo edit",
        "Reverse the last modeling operation",
        "ctrl-z",
    ),
    (
        "edit.redo",
        "Redo edit",
        "Restore an undone operation",
        "ctrl-y",
    ),
    (
        "file.save",
        "Save model",
        "Write changes to the design file",
        "ctrl-s",
    ),
];
trait Adapter {
    fn name(&self) -> &str;
    fn path(&self) -> &Path;
    fn definitions(&self) -> &[Definition];
    fn read(&self, src: &str) -> Result<Map>;
    fn patch(&self, src: &str, action: &str, key: Option<&str>) -> Result<String>;
    fn load(&self) -> Result<String> {
        match fs::read_to_string(self.path()) {
            Ok(s) => Ok(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e.to_string()),
        }
    }
    fn save(&self, src: &str, next: &str) -> Result<()> {
        if self.load()? != src {
            return Err("Editor settings changed. Try again.".into());
        }
        crate::ckpt::write_atomic(self.path(), &[next.as_bytes()]).map_err(|e| e.to_string())
    }
}
struct KiCad(PathBuf);
struct Solid(PathBuf);
fn from_editor(k: &str) -> String {
    k.to_ascii_lowercase().replace('+', "-")
}
fn to_editor(k: &str) -> String {
    k.split('-')
        .map(|s| match s {
            "ctrl" | "secondary" => "Ctrl".into(),
            "shift" => "Shift".into(),
            "alt" => "Alt".into(),
            "super" => "Cmd".into(),
            _ => s.to_ascii_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}
impl Adapter for KiCad {
    fn name(&self) -> &str {
        "KiCad"
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn definitions(&self) -> &[Definition] {
        KICAD
    }
    fn read(&self, src: &str) -> Result<Map> {
        Ok(src
            .lines()
            .filter_map(|l| {
                let mut it = l.split('\t');
                let id = it.next()?;
                if !["pcbnew.", "eeschema.", "common."]
                    .iter()
                    .any(|p| id.starts_with(p))
                {
                    return None;
                }
                Some((id.into(), from_editor(it.next()?)))
            })
            .collect())
    }
    fn patch(&self, src: &str, action: &str, key: Option<&str>) -> Result<String> {
        let mut out = String::new();
        let mut found = false;
        let default = KICAD.iter().find(|d| d.0 == action).map(|d| d.3);
        let value = key.or(default).map(to_editor);
        for line in src.split_inclusive('\n') {
            if let Some(rest) = line.strip_prefix(action).and_then(|s| s.strip_prefix('\t')) {
                found = true;
                if let Some(k) = &value {
                    let tail = rest.find(['\t', '\r', '\n']).unwrap_or(rest.len());
                    out.push_str(&format!("{action}\t{k}{}", &rest[tail..]))
                }
            } else {
                out.push_str(line)
            }
        }
        if !found {
            if let Some(k) = value {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n')
                }
                out.push_str(&format!("{action}\t{k}\t\n"))
            }
        }
        Ok(out)
    }
}
fn prefs(src: &str) -> Result<(std::ops::Range<usize>, Value)> {
    let start = src
        .find("\"solidcraft.prefs\"")
        .ok_or("Missing SolidCraft preferences")?;
    let value = src[start..]
        .split_once(':')
        .ok_or("Invalid preferences")?
        .1
        .trim_start();
    let mut parser = serde_json::Deserializer::from_str(value).into_iter::<String>();
    let raw = parser
        .next()
        .ok_or("Incomplete preferences")?
        .map_err(|e| e.to_string())?;
    let offset = src.len() - value.len();
    let p: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if !p.is_object() || p.get("shortcuts").is_some_and(|v| !v.is_object()) {
        return Err("Unknown SolidCraft shortcuts format".into());
    }
    Ok((offset..offset + parser.byte_offset(), p))
}
impl Adapter for Solid {
    fn name(&self) -> &str {
        "SolidCraft"
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn definitions(&self) -> &[Definition] {
        SOLID
    }
    fn read(&self, src: &str) -> Result<Map> {
        if src.is_empty() {
            return Ok(Map::new());
        }
        let (_, p) = prefs(src)?;
        Ok(p["shortcuts"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), from_editor(v.as_str()?))))
            .collect())
    }
    fn patch(&self, src: &str, action: &str, key: Option<&str>) -> Result<String> {
        let mut out = if src.is_empty() {
            embed::seed_text()
        } else {
            src.to_string()
        };
        let (span, mut p) = prefs(&out)?;
        if let Some(k) = key {
            p["shortcuts"][action] = json!(to_editor(k))
        } else if let Some(m) = p["shortcuts"].as_object_mut() {
            m.remove(action);
        }
        out.replace_range(span, &json!(p.to_string()).to_string());
        Ok(out)
    }
}
fn category(id: &str) -> &str {
    if id.starts_with("pcbnew.") {
        "PCB"
    } else if id.starts_with("eeschema.") {
        "Schematic"
    } else {
        "KiCad"
    }
}
fn catalog(overrides: &Map) -> Vec<Value> {
    let mut rows = Vec::new();
    for e in TABLE {
        if e.kind == Fixed
            && !matches!(
                e.id,
                "kcomment" | "rail" | "zoom-in" | "zoom-out" | "focus" | "newline"
            )
        {
            continue;
        }
        let scope = match e.id {
            "files" | "term" => "Files & Terminal",
            "new" | "new-chat" => "Global",
            _ => match e.scope {
                "Composer" | "Timeline" => "Chat",
                "Viewer" => "Viewer",
                _ => "Global",
            },
        };
        let (title, detail) = match e.id {
            "new" => ("New thread", "Start a conversation in this project"),
            "palette" => ("Command palette", "Find and run an action by name"),
            "focus-key" => ("Focus composer", "Jump to the message box from anywhere"),
            "term" => ("Toggle terminal", "Show or hide the floating shell"),
            "files" => ("Open files", "Browse documents and edit code"),
            "diff" => ("Review changes", "Compare file versions in the diff viewer"),
            "kcomment" => ("Comment in KiCad", "Annotate selected objects for review"),
            "rail" => (
                "Switch views",
                "Board, schematic, 3D, split, mechanical and files",
            ),
            "layers" => ("Layer focus", "Dim or hide other layers in the viewer"),
            "search" => ("Search threads", "Find messages across conversations"),
            "close" => ("Dismiss popup", "Close the current dialog, menu or picker"),
            "sidebar" => ("Toggle sidebar", "Make more room for the current thread"),
            "back" => ("Go back", "Return to the previous page or thread"),
            "forward" => ("Go forward", "Revisit the page you just left"),
            "prev" => (
                "Previous thread",
                "Move up through conversations in this project",
            ),
            "next" => (
                "Next thread",
                "Move down through conversations in this project",
            ),
            "uber" => ("Uberbot chat", "Open the workspace assistant"),
            "new-chat" => ("New chat", "Start a conversation outside a project"),
            "always" => (
                "Always-on dictation",
                "Listen for speech or mute the microphone",
            ),
            "streamer" => (
                "Streamer mode",
                "Hide private details when sharing your screen",
            ),
            "zoom-in" => ("Zoom in", "Make interface text larger"),
            "zoom-out" => ("Zoom out", "Make interface text smaller"),
            "viewer-window" => (
                "Detach viewer",
                "Move the design into a separate window or dock it",
            ),
            "perf" => (
                "Performance overlay",
                "Inspect render times and recent activity",
            ),
            "send" => ("Send message", "Submit your draft to the active thread"),
            "newline" => ("Insert line break", "Continue typing without sending"),
            "focus" => ("Focus composer", "Start typing outside an input field"),
            "models" => ("Choose model", "Switch agents or change reasoning effort"),
            "account" => (
                "Switch account",
                "Review usage and choose a provider account",
            ),
            "find" => ("Find in thread", "Search text in the current conversation"),
            "settle" => (
                "Toggle settled",
                "Move this thread in or out of settled work",
            ),
            "stop" => ("Stop response", "Interrupt the running turn"),
            "mgmt-bom" => (
                "Bill of materials",
                "Review parts and stock beside the design",
            ),
            "mgmt-checks" => ("Design checks", "Inspect electrical and layout violations"),
            "mgmt-life" => ("Lifecycle", "Review availability and replacement parts"),
            "mgmt-fab" => ("Fabrication", "Inspect manufacturing options and outputs"),
            "mgmt-plan" => ("Plan", "Review the project plan beside the design"),
            _ => (e.label, e.scope),
        };
        let key = overrides.get(e.id).map(String::as_str).unwrap_or(e.key);
        rows.push(json!({"id":e.id,"title":title,"detail":detail,"scope":scope,"category":e.scope,"key":key,"default":e.key,"modified":key!=e.key,"fixed":e.kind==Fixed,"keywords":e.label}));
    }
    rows
}
fn editor_rows(a: &dyn Adapter, keys: &Map) -> Vec<Value> {
    let mut rows = vec![];
    let mut add = |id: &str, title: &str, detail: &str, default: &str| {
        let key = keys.get(id).map(String::as_str).unwrap_or(default);
        let group = if a.name() == "KiCad" {
            category(id)
        } else {
            a.name()
        };
        rows.push(json!({"id":id,"title":title,"detail":detail,"scope":a.name(),"category":group,"key":key,"default":default,"modified":key!=default,"fixed":matches!(id,"edit.undo"|"edit.redo"|"file.save"),"editor":true}));
    };
    for &(id, title, note, key) in a.definitions() {
        add(id, title, note, key)
    }
    for id in keys.keys().filter(|id| {
        id.contains('.') && id.len() <= 256 && !a.definitions().iter().any(|e| e.0 == id.as_str())
    }) {
        let mut title = String::new();
        for ch in id.rsplit('.').next().unwrap_or(id).chars() {
            if ch.is_uppercase() && !title.is_empty() {
                title.push(' ')
            }
            title.push(if ch == '_' { ' ' } else { ch })
        }
        add(id, &title, "Imported from editor settings", "")
    }
    rows
}
fn normalized(k: &str, mac: bool) -> String {
    let k = k
        .replace("secondary", if mac { "cmd" } else { "ctrl" })
        .replace("super", "cmd");
    let mut parts = k.split('-').collect::<Vec<_>>();
    parts.sort();
    parts.join("-")
}
fn overlaps(a: &Value, b: &Value) -> bool {
    if a["editor"] != b["editor"] {
        return false;
    }
    if a["editor"] != true {
        return true;
    }
    a["scope"] == b["scope"]
        && (a["category"] == b["category"] || a["category"] == "KiCad" || b["category"] == "KiCad")
}
fn check(rows: &[Value], row: &Value, key: &str, mac: bool) -> Result<()> {
    if row["fixed"] == true {
        return Err("Reserved shortcut".into());
    }
    if key.is_empty() {
        return Ok(());
    }
    let parts: Vec<_> = key.split('-').collect();
    let last = *parts.last().unwrap();
    let mods = &parts[..parts.len() - 1];
    if key.len() > 42
        || mods
            .iter()
            .enumerate()
            .any(|(index, m)| mods[..index].contains(m))
        || !mods
            .iter()
            .all(|m| matches!(*m, "ctrl" | "secondary" | "super" | "shift" | "alt"))
        || !(last.len() == 1 && last.as_bytes()[0].is_ascii_graphic() && last != "+"
            || matches!(
                last,
                "left"
                    | "right"
                    | "up"
                    | "down"
                    | "space"
                    | "enter"
                    | "tab"
                    | "delete"
                    | "home"
                    | "end"
                    | "pageup"
                    | "pagedown"
            )
            || last
                .strip_prefix('f')
                .and_then(|s| s.parse::<u8>().ok())
                .is_some_and(|n| (1..=24).contains(&n)))
    {
        return Err("Choose a letter, number or function key".into());
    }
    if row["scope"] == "SolidCraft"
        && matches!(
            normalized(key, mac).as_str(),
            "f6" | "ctrl-z"
                | "ctrl-y"
                | "ctrl-shift-z"
                | "ctrl-s"
                | "ctrl-shift-s"
                | "ctrl-n"
                | "ctrl-w"
        )
    {
        return Err("SolidCraft reserves this shortcut".into());
    }
    if row["editor"] != true
        && !mods.iter().any(|&m| m != "shift")
        && !(last.starts_with('f') && last.len() > 1)
        && !(row["id"] == "send" && last == "enter")
    {
        return Err("Include Ctrl, Cmd or Alt to keep typing available".into());
    }
    if row["editor"] != true {
        for entry in TABLE
            .iter()
            .filter(|e| e.kind == Fixed && !e.id.starts_with("menu-"))
        {
            for part in entry.key.split(" or ").flat_map(|s| s.split_whitespace()) {
                if (1..=9).any(|d| {
                    normalized(&part.replace("1…9", &d.to_string()), mac) == normalized(key, mac)
                }) {
                    return Err(format!("Already used by {}", entry.label));
                }
            }
        }
    }
    if let Some(other) = rows.iter().find(|r| {
        r["id"] != row["id"]
            && overlaps(row, r)
            && normalized(r["key"].as_str().unwrap_or(""), mac) == normalized(key, mac)
    }) {
        return Err(format!(
            "Already used by {}",
            other["title"].as_str().unwrap_or("")
        ));
    }
    Ok(())
}
async fn request(hub: &Arc<Hub>, write: bool, p: &Value) -> Result<Value> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _lock = LOCK.lock().await;
    let stored = hub.setting("keybinds").await;
    let mut app: Map =
        serde_json::from_str(stored.as_deref().unwrap_or("{}")).map_err(|e| e.to_string())?;
    if write && p.get("import").is_some() {
        if stored.is_none() {
            let legacy: Map =
                serde_json::from_value(p["import"].clone()).map_err(|e| e.to_string())?;
            for (id, k) in legacy {
                let rows = catalog(&app);
                if let Some(row) = rows.iter().find(|r| r["id"] == id) {
                    if check(&rows, row, &k, p["mac"] == true).is_ok() {
                        app.insert(id, k);
                    }
                }
            }
            hub.commit_many(&[json!({"$":"SettingSet","key":"keybinds","value":json!(app).to_string(),"at":now_ms()/1000})]).await.map_err(|e|e.to_string())?;
        }
        return Ok(json!({"saved":true}));
    }
    if !write && p["compact"] == true {
        return Ok(json!({"overrides":app,"initial":stored.is_none()}));
    }
    let mut rows = catalog(&app);
    let home = &hub.cfg.home;
    let mut adapters: Vec<Box<dyn Adapter + Send + Sync>> =
        vec![Box::new(Solid(embed::settings_dir(home).join("app.ron")))];
    if !crate::copy::on() {
        if let Some(root) = libtables::config_root() {
            let version = crate::files::kicad::install::package()
                .and_then(|pkg| libtables::settings_version(pkg.version))
                .unwrap_or_else(|| "10.99".into());
            adapters.push(Box::new(KiCad(root.join(version).join("user.hotkeys"))));
        }
    }
    let mut status = json!({});
    let mut paths = json!({});
    let mut sources = Map::new();
    for a in &adapters {
        // Show a relative location without exposing the hub account name to a remote browser.
        paths[a.name()] = json!(a
            .path()
            .components()
            .rev()
            .take(2)
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("/"));
        match a.load().and_then(|s| a.read(&s).map(|m| (s, m))) {
            Ok((s, m)) => {
                status[a.name()] = json!(if s.is_empty() {
                    "Defaults"
                } else {
                    "File synced"
                });
                sources.insert(a.name().into(), s);
                rows.extend(editor_rows(a.as_ref(), &m));
            }
            Err(e) => status[a.name()] = json!(e),
        }
    }
    if write {
        // Validate both sides against one fresh snapshot before changing either.
        // Replacing a binding is confined to one backing store.
        let mut updates = Map::new();
        if let Some(other) = p["replace"].as_str() {
            let row = rows
                .iter()
                .find(|r| r["id"] == p["id"])
                .ok_or("Unknown shortcut")?;
            let key = p["key"]
                .as_str()
                .filter(|k| !k.is_empty())
                .ok_or("Missing shortcut")?;
            let mac = p["mac"] == true;
            let taken = rows
                .iter()
                .find(|r| r["id"] == other)
                .ok_or("Original action changed")?;
            if taken["fixed"] == true
                || row["id"] == other
                || !overlaps(row, taken)
                || normalized(taken["key"].as_str().unwrap_or(""), mac) != normalized(key, mac)
            {
                return Err("Shortcut changed. Record again.".into());
            }
            let previous = if p["swap"] == true {
                row["key"].as_str().unwrap_or("")
            } else {
                ""
            };
            let mut proposed = rows.clone();
            for r in &mut proposed {
                if r["id"] == other {
                    r["key"] = json!(previous)
                } else if r["id"] == row["id"] {
                    r["key"] = json!(key)
                }
            }
            check(&proposed, taken, previous, mac)?;
            check(&proposed, row, key, mac)?;
            updates.insert(other.into(), previous.into());
            updates.insert(row["id"].as_str().unwrap().into(), key.into());
        }
        let reset = p["reset"].as_str();
        let mut changed = false;
        let mut edits = Map::new();
        for row in &rows {
            let id = row["id"].as_str().unwrap();
            if let Some(scope) = reset {
                if row["modified"] != true
                    || !(scope == "All"
                        || scope == "Backplane" && row["editor"] != true
                        || row["scope"] == scope)
                {
                    continue;
                }
            } else if p["id"] != id && !updates.contains_key(id) {
                continue;
            }
            let key = if reset.is_some() {
                None
            } else {
                updates
                    .get(id)
                    .map(String::as_str)
                    .or_else(|| p["key"].as_str())
            };
            if reset.is_none() && p.get("key").is_some() && key.is_none() {
                return Err("Invalid shortcut".into());
            }
            if reset.is_none() && updates.is_empty() {
                check(&rows, row, key.unwrap_or(""), p["mac"] == true)?
            }
            if row["editor"] == true {
                let name = row["scope"].as_str().unwrap();
                let a = adapters.iter().find(|a| a.name() == name).unwrap();
                let s = edits
                    .entry(name.into())
                    .or_insert_with(|| sources[name].clone());
                *s = a.patch(s, id, key)?;
            } else {
                changed = true;
                if let Some(k) = key {
                    app.insert(id.into(), k.into());
                } else {
                    app.remove(id);
                }
            }
        }
        if edits.contains_key("SolidCraft") && embed::any_session_live() {
            return Err(
                "Close SolidCraft first so it cannot overwrite your shortcuts on exit.".into(),
            );
        }
        if !changed && edits.is_empty() && reset.is_none() {
            return Err("Shortcut unavailable".into());
        }
        for a in &adapters {
            if let Some(next) = edits.get(a.name()) {
                a.save(&sources[a.name()], next)?;
            }
        }
        if changed {
            hub.commit_many(&[json!({"$":"SettingSet","key":"keybinds","value":json!(app).to_string(),"at":now_ms()/1000})]).await.map_err(|e|e.to_string())?;
        }
        return Ok(json!({"saved":true}));
    }
    let mut chords: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        if let Some(k) = r["key"].as_str().filter(|k| !k.is_empty()) {
            chords
                .entry(normalized(k, p["mac"] == true))
                .or_default()
                .push(i);
        }
    }
    for group in chords.values().filter(|g| g.len() > 1) {
        for &i in group {
            if let Some(&j) = group.iter().find(|&&j| {
                i != j
                    && (overlaps(&rows[i], &rows[j])
                        || (rows[i]["editor"] != rows[j]["editor"]
                            && (rows[i]["scope"] == "Global" || rows[j]["scope"] == "Global")))
            }) {
                rows[i]["conflict"] = rows[j]["title"].clone();
                rows[i]["other"] = rows[j]["id"].clone();
                rows[i]["shadow"] = json!(!overlaps(&rows[i], &rows[j]));
            }
        }
    }
    Ok(
        json!({"rows":rows,"paths":paths,"status":status,"overrides":app,"initial":stored.is_none(),"at":now_ms()}),
    )
}
pub async fn handle(hub: &Arc<Hub>, id: &Value, method: &str, p: &Value) -> Value {
    match request(hub, method == "keybinds.set", p).await {
        Ok(result) => json!({"t":"reply","id":id,"ok":true,"result":result}),
        Err(error) => json!({"t":"reply","id":id,"ok":false,"error":error}),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let dir = crate::plat::tmp::dir("shortcut-editor");
        let k = KiCad(dir.join("user.hotkeys"));
        let s = Solid(dir.join("app.ron"));
        let before = "# note\r\npcbnew.InteractiveRouter.SingleTrack\tX\tAlt+L\r\nunknown\tB\n";
        for (a, src) in [
            (&k as &dyn Adapter, before),
            (&s as &dyn Adapter, embed::seed_text().as_str()),
        ] {
            crate::ckpt::write_atomic(a.path(), &[src.as_bytes()]).unwrap();
            let id = a.definitions()[0].0;
            a.save(src, &a.patch(src, id, Some("ctrl-alt-g")).unwrap())
                .unwrap();
            let after = a.load().unwrap();
            assert_eq!(a.read(&after).unwrap()[id], "ctrl-alt-g");
            assert!(a.save(src, src).is_err());
            if a.name() == "KiCad" {
                assert_eq!(after, before.replace("\tX", "\tCtrl+Alt+G"))
            } else {
                assert!(after.contains("usage_statistics"));
                assert!(a
                    .read(&a.patch(&after, id, None).unwrap())
                    .unwrap()
                    .is_empty())
            }
        }
        let _ = fs::remove_dir_all(dir);
    }
    #[test]
    fn check_conflicts() {
        let rows = catalog(&Map::new());
        let new = rows.iter().find(|r| r["id"] == "new").unwrap();
        assert!(check(&rows, new, "ctrl-k", false).is_err());
        assert!(check(&rows, new, "g", false).is_err());
        assert!(check(&rows, new, "f", false).is_err());
        assert!(check(&rows, new, "alt-2", false).is_err());
        assert!(check(&rows, new, "super-k", true).is_err());
        assert!(check(&rows, new, "ctrl-\n", false).is_err());
        assert!(check(&rows, new, "ctrl-alt-g", false).is_ok());
    }
}
