//! Backplane's own editor interface over the embedded KiCad (the client's screens/shell.rs): KiCad keeps drawing and editing, its menu bar,
//! toolbars and status bar are switched off (`SetChrome`), and what they showed is read from KiCad here and published for the client to draw.
//!
//! - `kicad.shell {project, op}`:
//!   `on` a lease of LEASE (the client says it again every few seconds while the interface is on show); `off` gives KiCad its own chrome
//!   back at once, and so does a lease that ran out (a client that went away never leaves a KiCad without its menus); `off {all: true}` (no
//!   project needed) does so for every KiCad of the window: it leaves the interface;
//!   `park` the window shows another project: this KiCad is not read any more, and its chrome stays off while the window's own lease holds (any
//!   `on` of it, for whichever project, renews that lease, and so does a `park` while it holds) and no other window has this KiCad;
//!   `act {action, frame, again}` one of KiCad's own actions by name (RunAction), as its menu or toolbar would run it. KiCad runs nothing while
//!   one of its tools is chosen, not even its own cancel, and only Esc in its canvas puts a tool down: the answer is then `{status: "busy",
//!   esc: true, action, frame, why}`, the client presses Esc there and asks once more (`again`: how often it has);
//!   `layer {id}`, `visible {layers}`, `inactive {mode}`: the board editor's layers; `parts {frame}`: the parts, nets and zones of the open
//!   document (answered, never published: a large board's list is past an info's 64 KB).
//! - info `kicad.shell.<digest>`: `state_json`, on change, read every POLL while the lease holds and at once after an event or an op.
use super::{embed, kserve as ks};
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex, OnceLock, Weak}, time::{Duration, Instant}};

const NOT_YOURS: &str = "KiCad is not in this window";
/// The interface needs the fork (its SetChrome and events): with another KiCad the client keeps the Classic strip.
const NOT_FORK: &str = "this KiCad cannot hand its menus over";
const LEASE: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(450);
const READ_MS: u64 = 2_500;
/// A whole document's items: KiCad packs a board of 900 parts and its zones for seconds.
const ITEMS_MS: u64 = 40_000;
/// The board settings nothing announces (a layer hidden with KiCad's own hotkey) are read again this often.
const SETTINGS: Duration = Duration::from_secs(2);
const MAX_INFO: usize = 56 * 1024;
/// An action KiCad has not answered in this time is running (an interactive tool, a dialog): that is not a failure.
const ACT_MS: u64 = 900;
/// Goes at a KiCad that is in no session of this hub (about five minutes) before it is given up.
const GIVE_UP: u32 = 70;
const E: &str = "kiapi.backplane.embed.";
const C: &str = "kiapi.common.commands.";
const B: &str = "kiapi.board.commands.";

#[derive(Default)]
struct Shell {
    /// the pane that asked for the interface (embed::client_pane: a window, whichever connection it is on) and until when
    who: String, until: Option<Instant>, running: bool, wake: Arc<tokio::sync::Notify>,
    /// the KiCad (its socket) whose chrome is off: never forgotten before that KiCad said it has its chrome again, or is gone
    dark: String,
    last: Value, /** what SetChrome was last sent for (socket + frame windows) */ chrome: String, names: HashMap<String, String>, edits: u64,
    /// the window shows another project: nothing is read, the chrome stays off while the window lives (CLIENTS)
    parked: bool, /** counted at each note_dark: a restore that began before one owes KiCad its chrome still */ turn: u64, /** KiCad is told the interface's colours with the next picture */ recolor: bool,
    /// what was read last, and whether an event or an op made it old: the selection (its items can be thousands) and the board's settings
    /// the board colours the interface's theme goes with: "studio" (or nothing said), "dark" or "light" (KiCad's as Backplane has them everywhere)
    colors: String,
    /** the last action run here (editor, action): KiCad names only the group a running tool is of */ ran: Option<(String, String, Instant)>,
    sel: (String, u64, Value), sel_old: bool, sel_at: Option<Instant>, board: (String, Value), board_at: Option<Instant>,
}
static SHELLS: OnceLock<Mutex<HashMap<String, Shell>>> = OnceLock::new();
fn shells() -> &'static Mutex<HashMap<String, Shell>> { SHELLS.get_or_init(Default::default) }
fn with<T>(pro: &str, f: impl FnOnce(&mut Shell) -> T) -> T { f(shells().lock().unwrap_or_else(|e| e.into_inner()).entry(pro.to_string()).or_default()) }
static HUB: Mutex<Option<Weak<Hub>>> = Mutex::new(None);
/// Until when each window (embed::client_pane) has the interface, on whichever project.
static CLIENTS: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
fn clients<T>(f: impl FnOnce(&mut HashMap<String, Instant>) -> T) -> T { f(CLIENTS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new)) }
fn renew(who: &str) { let now = Instant::now(); clients(|c| { c.retain(|_, t| *t > now); c.insert(who.to_string(), now + LEASE); }) }
fn client_on(who: &str) -> bool { clients(|c| c.get(who).is_some_and(|t| *t > Instant::now())) }
/// KiCads left without their menus by a hub that went away (a restart, a crash) are given them back: each is a file here while its chrome is off.
fn marks(hub: &Hub) -> std::path::PathBuf { hub.cfg.home.join("kicad-shell") }
fn mark(hub: &Hub, pro: &str, sock: &str) {
    let d = marks(hub); let f = d.join(ks::digest(pro));
    if sock.is_empty() { let _ = std::fs::remove_file(f); } else { if let Err(e) = std::fs::create_dir_all(&d).and_then(|()| std::fs::write(&f, json!({"project": pro, "sock": sock}).to_string())) { eprintln!("kicad shell: {}: {e}: a hub that starts again will not know this KiCad's menus are off", f.display()); } }
}
pub fn start(hub: &Arc<Hub>) {
    *HUB.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(hub)); hub.register_rpc(Arc::new(ShellRpc));
    // a copied home carries the marks of the hub it was copied from: that hub's KiCads are not this one's to speak to
    if crate::copy::on() { return }
    for e in std::fs::read_dir(marks(hub)).into_iter().flatten().flatten() {
        let v: Value = std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        match (v["project"].as_str(), v["sock"].as_str()) { (Some(p), Some(k)) if !p.is_empty() && !k.is_empty() => { with(p, |s| s.dark = k.to_string()); run(hub, p); } _ => { let _ = std::fs::remove_file(e.path()); } }
    }
}

/// The interface is on for this project's KiCad: asked for lately, by the window whose pane KiCad is in. Another window taking KiCad over ends it.
fn leased(pro: &str) -> bool { let (who, on) = with(pro, |s| (s.who.clone(), s.until.is_some_and(|t| t > Instant::now()))); on && embed::pane_key(pro).is_some_and(|k| k == who) }
/// Parked with its chrome off: the window that parked it still has the interface, and no other window has this KiCad (or is being given it).
fn kept(pro: &str) -> bool {
    let (who, parked) = with(pro, |s| (s.who.clone(), s.parked && !s.dark.is_empty()));
    parked && client_on(&who) && (embed::pane_key(pro).is_none_or(|k| k == who) || embed::bare_for(pro).is_some_and(|k| k == who))
}
/// embed.rs is about to switch the chrome of the KiCad at `sock` off, before its window is shown in `who`'s pane: remembered first (a hub that
/// goes away meanwhile leaves the mark), and given back like any other when `who` never says `on` and its lease runs out.
pub fn note_dark(hub: &Arc<Hub>, pro: &str, sock: &str, who: String) {
    renew(&who);
    with(pro, |s| {
        // (a window that has the interface on this very project now is not parked by its own attach)
        if s.who != who || s.until.is_none_or(|t| t <= Instant::now()) { s.parked = true; s.until = None; s.sel_old = true; }
        s.who = who; s.turn += 1;
        if s.dark != sock { s.dark = sock.to_string(); s.chrome.clear(); s.recolor = true; }
        mark(hub, pro, sock); s.wake.notify_one();
    });
    run(hub, pro);
}
/// What KiCad said to it: `done`, or that it has no such request (nothing is owed to it then).
pub fn noted(hub: &Hub, pro: &str, sock: &str, done: bool) {
    with(pro, |s| if s.dark == sock { if done { if s.chrome.is_empty() { s.chrome = format!("{sock}|start"); } } else { s.dark.clear(); s.chrome.clear(); s.parked = false; mark(hub, pro, ""); } });
}
/// The KiCad at `sock` said its chrome is off, and was not asked to show it since.
pub fn is_dark(pro: &str, sock: &str) -> bool { with(pro, |s| s.dark == sock && s.chrome.strip_prefix(sock).is_some_and(|r| r.starts_with('|'))) }
/// `who` has the interface no more on this project: KiCad gets its chrome back.
pub fn let_go(pro: &str, who: &str) { with(pro, |s| if s.who == who { s.until = None; s.parked = false; s.wake.notify_one(); }) }
/// `who` leaves the interface: every KiCad it has, on show or parked, gets its chrome back.
fn let_all_go(hub: &Arc<Hub>, who: &str) {
    clients(|c| c.remove(who));
    let pros: Vec<String> = shells().lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, s)| s.who == who).map(|(p, _)| p.clone()).collect();
    for p in pros { let_go(&p, who); if with(&p, |s| !s.dark.is_empty()) { run(hub, &p); } }
}
/// A SetTheme for `pro` with the interface's own canvas colours while it is on, where its theme asks for them (a dark one only).
pub fn themed(pro: &str, mut payload: Value) -> Value { if payload["color_theme"].is_string() && payload["mode"] == "TM_DARK" && (leased(pro) || kept(pro)) && matches!(with(pro, |s| s.colors.clone()).as_str(), "" | "studio") { super::ae_theme::ensure_studio_installed(&embed::gui_route(pro).map(|g| g.version).unwrap_or_default()); payload["color_theme"] = json!(bp_kicad_core::ae_theme::STUDIO_THEME_NAME); } payload }
/// From the fork's events loop (embed.rs): something the interface shows changed. Never takes the event.
pub fn on_event(pro: &str, ev: &Value) {
    let (t, n) = (ev["type"].as_str().unwrap_or(""), ev["type"].as_i64().unwrap_or(0));
    if !(matches!(t, "ET_SELECTION_CHANGED" | "ET_MODIFIED_CHANGED" | "ET_DOCUMENT_EDITED" | "ET_FRAME_OPENED" | "ET_FRAME_CLOSED" | "ET_FRAME_SHOWN" | "ET_FRAME_HIDDEN") || matches!(n, 1 | 2 | 3 | 4 | 6 | 14 | 20)) { return }
    let mut m = shells().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = m.get_mut(pro) { if t == "ET_DOCUMENT_EDITED" || n == 20 { s.edits += 1; } s.sel_old = true; s.board_at = None; s.wake.notify_one(); }
}

/// A selection was made through the API (editor.kicad.select): KiCad does not always say so.
pub fn selected(pro: &str) { let mut m = shells().lock().unwrap_or_else(|e| e.into_inner()); if let Some(s) = m.get_mut(pro) { s.sel_old = true; s.wake.notify_one(); } }
async fn read(gui: &embed::GuiRoute, ty: &str, msg: Value) -> Result<Value, Value> {
    let o = embed::gui_call_timeout(gui, ty, msg, "", READ_MS).await;
    if o["ok"] == true { Ok(o["message"].clone()) } else { Err(o) }
}
fn num(v: &Value) -> f64 { v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.) }
/// Nanometres as millimetres, to the micrometre.
fn mm(v: &Value) -> f64 { let n = if v.is_object() { num(&v["value_nm"]) } else { num(v) }; (n / 1000.).round() / 1000. }
fn txt(f: &Value) -> String { let t = &f["text"]; let t = if t["text"].is_object() { &t["text"] } else { t }; t["text"].as_str().or_else(|| t.as_str()).unwrap_or("").to_string() }
fn kind_of(v: &Value) -> &str { v["@type"].as_str().and_then(|t| t.rsplit('.').next()).unwrap_or("") }
fn net(v: &Value) -> String { v["net"]["name"].as_str().unwrap_or("").to_string() }
fn lib(v: &Value) -> String { let (l, e) = (v["library_nickname"].as_str().unwrap_or(""), v["entry_name"].as_str().unwrap_or("")); if l.is_empty() { e.to_string() } else { format!("{l}:{e}") } }

/// One selected (or listed) item in the few fields the interface shows, by its own kind; `full` with a part's pads.
pub fn item(v: &Value, full: bool) -> Value {
    let id = v["id"]["value"].as_str().unwrap_or("");
    let at = |p: &Value| (mm(&p["x_nm"]), mm(&p["y_nm"]));
    let locked = v["locked"] == "LS_LOCKED";
    match kind_of(v) {
        "FootprintInstance" => {
            let (x, y) = at(&v["position"]);
            let mut o = json!({"k": "part", "id": id, "ref": txt(&v["reference_field"]), "value": txt(&v["value_field"]), "fp": lib(&v["definition"]["id"]),
                "layer": v["layer"], "x": x, "y": y, "rot": num(&v["orientation"]["value_degrees"]), "locked": locked});
            if full {
                let a = &v["attributes"];
                o["dnp"] = json!(a["do_not_populate"] == true); o["bom"] = json!(a["exclude_from_bill_of_materials"] != true);
                let items = v["definition"]["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                o["pads"] = items.iter().filter(|i| kind_of(i) == "Pad" && i["number"].as_str().is_some_and(|n| !n.is_empty())).take(128)
                    .map(|p| json!([p["number"], net(p)])).collect();
                o["fields"] = items.iter().filter(|i| kind_of(i) == "Field").filter_map(|f| { let (n, t) = (f["name"].as_str().unwrap_or(""), txt(f)); (!n.is_empty() && !t.is_empty()).then(|| json!([n, t.chars().take(200).collect::<String>()])) }).take(12).collect();
            }
            o
        }
        "SchematicSymbolInstance" => {
            let (x, y) = at(&v["position"]);
            let mut o = json!({"k": "symbol", "id": id, "ref": txt(&v["reference_field"]), "value": txt(&v["value_field"]), "fp": txt(&v["footprint_field"]), "lib": lib(&v["definition"]["id"]), "x": x, "y": y, "locked": locked});
            if full { o["fields"] = v["user_fields"].as_array().into_iter().flatten().filter_map(|f| { let (n, t) = (f["name"].as_str().unwrap_or(""), txt(f)); (!n.is_empty() && !t.is_empty()).then(|| json!([n, t.chars().take(200).collect::<String>()])) }).take(12).collect(); }
            o
        }
        "Track" | "Arc" => { let ((x, y), (a, b)) = (at(&v["start"]), at(&v["end"]));
            json!({"k": "track", "id": id, "net": net(v), "layer": v["layer"], "width": mm(&v["width"]), "len": (((x - a).powi(2) + (y - b).powi(2)).sqrt() * 1000.).round() / 1000., "x": x, "y": y, "locked": locked}) }
        "Via" => { let (x, y) = at(&v["position"]); let ps = &v["pad_stack"];
            json!({"k": "via", "id": id, "net": net(v), "x": x, "y": y, "size": mm(&ps["copper_layers"][0]["size"]["x_nm"]), "drill": mm(&ps["drill"]["diameter"]["x_nm"]), "locked": locked}) }
        "Zone" => json!({"k": "zone", "id": id, "net": v["copper_settings"]["net"]["name"].as_str().unwrap_or(""), "name": v["name"], "layers": v["layers"], "clearance": mm(&v["copper_settings"]["clearance"]), "filled": v["filled"], "locked": locked}),
        "Pad" => { let (x, y) = at(&v["position"]); json!({"k": "pad", "id": id, "number": v["number"], "net": net(v), "x": x, "y": y}) }
        k => json!({"k": "other", "id": id, "type": k, "layer": v["layer"]}),
    }
}

async fn document(gui: &embed::GuiRoute, ty: &str) -> Result<Value, Value> {
    let d = read(gui, &format!("{C}GetOpenDocuments"), json!({"type": ty})).await?;
    d["documents"].get(0).cloned().ok_or(Value::Null)
}
/// The editor the interface talks about: the frame KiCad shows, `pick` when the client names one.
fn frame_on(frames: &[Value], pick: &str) -> Option<usize> {
    let short = |f: &Value| f["kind"].as_str().unwrap_or("").trim_start_matches("FK_").to_string();
    if !pick.is_empty() { if let Some(i) = frames.iter().position(|f| short(f) == pick) { return Some(i) } }
    frames.iter().position(|f| f["shown"] == true && f["focused"] == true).or_else(|| frames.iter().position(|f| f["shown"] == true))
}

/// KiCad now, as the interface shows it. Err(true): KiCad is busy (what was shown stays, said so).
async fn state(hub: &Hub, pro: &str, gui: &embed::GuiRoute) -> Result<Value, bool> {
    let busy = |o: Value| o["status"] == "AS_BUSY" || o["why"] == "timeout";
    let fr = read(gui, &format!("{E}GetFrames"), json!({})).await.map_err(busy)?;
    let frames = fr["frames"].as_array().cloned().unwrap_or_default();
    // KiCad's own chrome off, once per KiCad and again when an editor opened or another came on show
    let key = format!("{}|{}", gui.sock, frames.iter().map(|f| format!("{}:{}", f["window"], f["shown"] == true)).collect::<Vec<_>>().join(","));
    if with(pro, |s| s.chrome != key) {
        // (given back or taken over while KiCad was asked: nothing more is hidden, and the rest of the picture is not read)
        if !leased(pro) { return Err(false) }
        // remembered before it is done: a chrome that is off is always known to be
        let (fresh, recolor) = with(pro, |s| (std::mem::replace(&mut s.dark, gui.sock.clone()) != gui.sock, std::mem::take(&mut s.recolor)));
        if fresh { mark(hub, pro, &gui.sock); }
        if fresh || recolor { embed::resync_theme(gui); }
        let r = read(gui, &format!("{E}SetChrome"), json!({"menubar": false, "top_toolbar": false, "side_toolbars": false, "status_bar": false})).await.map_err(busy)?;
        if ["menubar", "top_toolbar", "side_toolbars", "status_bar"].iter().any(|k| r[*k] == true) { eprintln!("kicad shell: {pro}: SetChrome left {r}"); }
        with(pro, |s| s.chrome = key);
    }
    let Some(i) = frame_on(&frames, "") else { return Ok(json!({"project": pro, "kind": ""})) };
    let f = &frames[i];
    let kind = f["kind"].as_str().unwrap_or("").trim_start_matches("FK_").to_string();
    let tool = f["tool_name"].as_str().unwrap_or("");
    let ran = with(pro, |s| { if idle(tool) && s.ran.as_ref().is_some_and(|r| r.0 == kind && r.2.elapsed() > Duration::from_secs(1)) { s.ran = None; } s.ran.clone() });
    let mut o = json!({"project": pro, "kind": kind, "tool": tool_now(tool, ran.as_ref().filter(|r| r.0 == kind).map_or("", |r| &r.1)), "tool_busy": f["tool_busy"] == true, "edits": with(pro, |s| s.edits),
        "modified": frames.iter().filter(|f| f["modified"] == true).map(|f| json!(f["kind"].as_str().unwrap_or("").trim_start_matches("FK_"))).collect::<Vec<_>>(),
        "progress": fr["progress"]});
    let doc = match kind.as_str() { "PCB" => document(gui, "DOCTYPE_PCB").await, "SCH" => document(gui, "DOCTYPE_SCHEMATIC").await, _ => return Ok(o) }.map_err(busy)?;
    if kind == "PCB" {
        // what changes only by an act of someone's is read after an event or an op, and every two seconds for the acts that say nothing
        let at = format!("{}|{}", gui.sock, doc["board_filename"].as_str().unwrap_or(""));
        let b = match with(pro, |s| (s.board.0 == at && s.board_at.is_some_and(|t| t.elapsed() < SETTINGS)).then(|| s.board.1.clone())) { Some(b) => b, None => {
            let en = read(gui, &format!("{B}GetBoardEnabledLayers"), json!({"board": doc})).await.map_err(busy)?;
            let mut names = Vec::new();
            for l in en["layers"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                let k = format!("{at}|{l}");
                let n = match with(pro, |s| s.names.get(&k).cloned()) { Some(n) => n, None => {
                    if !leased(pro) { return Err(false) }
                    let n = read(gui, &format!("{B}GetBoardLayerName"), json!({"board": doc, "layer": l})).await.map_err(busy)?["name"].as_str().unwrap_or(l).chars().take(60).collect::<String>();
                    with(pro, |s| { if s.names.len() > 1000 { s.names.clear(); } s.names.insert(k, n.clone()) }); n
                } };
                names.push(json!([l, n, null]));
            }
            let b = json!({"copper": en["copper_layer_count"], "layers": names,
                "visible": read(gui, &format!("{B}GetVisibleLayers"), json!({"board": doc})).await.map_err(busy)?["layers"],
                "inactive": read(gui, &format!("{B}GetBoardEditorAppearanceSettings"), json!({})).await.map_err(busy)?["inactive_layer_display"]});
            with(pro, |s| { s.board = (at, b.clone()); s.board_at = Some(Instant::now()); }); b
        } };
        for (k, v) in b.as_object().into_iter().flatten() { o[k] = v.clone(); }
        // coloured as it is said: a list read before a change of theme is not kept in the colours of the one before
        dyed(&mut o, &with(pro, |s| s.colors.clone()));
        o["active"] = read(gui, &format!("{B}GetActiveLayer"), json!({"board": doc})).await.map_err(busy)?["layer"].clone();
    } else {
        o["sheet"] = doc["sheet_path"]["path_human_readable"].clone();
    }
    // the selection, when KiCad said it changed; a small one also every second (one made through the API is not said). Its answer has every
    // item whole: thousands after a Select all are not asked for again and again
    let at = format!("{}|{kind}|{}", gui.sock, o["sheet"].as_str().unwrap_or(""));
    if with(pro, |s| std::mem::replace(&mut s.sel_old, false) || s.sel.0 != at || (s.sel.1 < 200 && s.sel_at.is_none_or(|t| t.elapsed() > Duration::from_millis(900)))) {
        let r = read(gui, &format!("{C}GetSelection"), json!({"header": {"document": doc}})).await;
        let sel = match r { Ok(v) => v, Err(e) => { with(pro, |s| s.sel_old = true); return Err(busy(e)) } };
        let items = sel["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let few: Vec<Value> = items.iter().take(60).map(|v| item(v, items.len() == 1)).collect();
        with(pro, |s| { s.sel = (at, items.len() as u64, Value::Array(few)); s.sel_at = Some(Instant::now()); });
    }
    let (n, few) = with(pro, |s| (s.sel.1, s.sel.2.clone()));
    o["selected"] = json!(n); o["selection"] = few;
    Ok(fitting(o))
}
/// The layers of `state` in the colours the board is drawn in ("" is the studio's).
fn dyed(state: &mut Value, colors: &str) {
    let colors = if colors.is_empty() { "studio" } else { colors };
    for l in state["layers"].as_array_mut().into_iter().flatten() { let c = l[0].as_str().and_then(|l| bp_kicad_core::ae_theme::layer_color(colors, l)); l[2] = json!(c.map(|c| c.0)); }
}
/// An info holds 64 KB: fewer of the selection's items are said, then its one item's lists shorter, before the picture is too large to publish.
fn fitting(mut o: Value) -> Value {
    while o.to_string().len() > MAX_INFO {
        let Some(s) = o["selection"].as_array_mut().filter(|s| !s.is_empty()) else { break };
        if s.len() > 1 { let n = s.len() / 2; s.truncate(n); continue }
        let i = &mut s[0]; let mut cut = false;
        for k in ["pads", "fields", "layers"] { if let Some(l) = i[k].as_array_mut().filter(|l| l.len() > 1) { let n = l.len() / 2; l.truncate(n); cut = true; } }
        if !cut { s.clear(); }
    }
    o
}

/// Whether a board opens with its zones filled: what KiCad keeps beside it (`.kicad_prl`), filled when it says nothing.
fn filled(prl: &str) -> bool { serde_json::from_str::<Value>(prl).ok().and_then(|v| v["board"]["zone_display_mode"].as_i64()).unwrap_or(0) == 0 }
/// A board's copper areas are drawn as outlines the first time the interface shows it: filled, they cover the routing. Once for each board: what the
/// person then chooses (the Zones button) is KiCad's own setting, and stays.
async fn outlines(hub: &Hub, pro: &str, gui: &embed::GuiRoute) {
    let d = hub.cfg.home.join("kicad-outlines"); let f = d.join(ks::digest(pro)); if f.exists() { return }
    if filled(&std::fs::read_to_string(std::path::Path::new(pro).with_extension("kicad_prl")).unwrap_or_default()) {
        let o = embed::gui_call_timeout(gui, &format!("{C}RunAction"), json!({"action": "pcbnew.Control.zoneDisplayToggle", "frame": frame_type("PCB")}), "", READ_MS).await;
        if o["ok"] != true || o["message"]["status"] != "RAS_OK" { return } // asked again with the next picture
    }
    if let Err(e) = std::fs::create_dir_all(&d).and_then(|()| std::fs::write(&f, "")) { eprintln!("kicad shell: {}: {e}", f.display()); }
}

async fn publish(hub: &Arc<Hub>, pro: &str) {
    let Some(gui) = embed::gui_route(pro).filter(|g| g.mode == "fork") else { return };
    let v = match state(hub, pro, &gui).await {
        Ok(v) => v,
        // busy (a check, a refill, a route in progress): the last picture, marked, never an empty one
        Err(true) => { let mut v = with(pro, |s| s.last.clone()); if !v.is_object() { return } v["kicad_busy"] = json!(true); v }
        Err(false) => return,
    };
    if !leased(pro) || with(pro, |s| s.last == v) { return }
    if v["kind"] == "PCB" && v["kicad_busy"] != true { outlines(hub, pro, &gui).await; }
    if hub.set_info(&format!("kicad.shell.{}", ks::digest(pro)), &v.to_string()).await { with(pro, |s| s.last = v); }
}
/// No KiCad answers at `sock` any more: its process ended (a socket file alone may outlive it).
fn dead(sock: &str) -> bool {
    if crate::copy::on() { return true }
    #[cfg(unix)] { std::os::unix::net::UnixStream::connect(sock.trim_start_matches("ipc://")).is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused)) }
    #[cfg(not(unix))] { let _ = sock; false }
}
/// One go at giving KiCad its own menus, toolbars, status bar and colours again: true once it has them, or is gone (another process, its
/// socket removed): nothing is owed then. False: not yet (busy with a check, not answering), asked again until it is true.
async fn restore(hub: &Arc<Hub>, pro: &str) -> bool {
    let (dark, turn) = with(pro, |s| { s.last = Value::Null; s.chrome.clear(); s.sel.0.clear(); s.board_at = None; s.recolor = true; (s.dark.clone(), s.turn) });
    hub.set_info(&format!("kicad.shell.{}", ks::digest(pro)), "").await;
    let gone = match embed::gui_route(pro).filter(|g| g.mode == "fork") {
        _ if dark.is_empty() => true,
        Some(g) if g.sock == dark => {
            let all = json!({"menubar": true, "top_toolbar": true, "side_toolbars": true, "status_bar": true});
            // done when KiCad says all four are there, not when it says it heard
            let ok = read(&g, &format!("{E}SetChrome"), all).await.is_ok_and(|r| ["menubar", "top_toolbar", "side_toolbars", "status_bar"].iter().all(|k| r[*k] == true)); if ok { embed::resync_theme(&g); } ok
        }
        Some(_) => true,
        None => dead(&dark),
    };
    if gone && !leased(pro) { with(pro, |s| if s.turn == turn { s.dark.clear(); mark(hub, pro, ""); }); }
    gone
}
fn lease(hub: &Arc<Hub>, pro: &str, who: String) {
    renew(&who);
    with(pro, |s| { if s.who != who || s.parked { s.sel_old = true; s.board_at = None; } s.parked = false; s.who = who; s.until = Some(Instant::now() + LEASE); s.wake.notify_one(); });
    run(hub, pro);
}
fn run(hub: &Arc<Hub>, pro: &str) {
    if with(pro, |s| std::mem::replace(&mut s.running, true)) { return }
    let (weak, pro) = (Arc::downgrade(hub), pro.to_string());
    tokio::spawn(async move {
        let (mut tries, mut rests) = (0u32, 0u32);
        loop {
            let Some(hub) = weak.upgrade() else { return };
            let wait = if leased(&pro) { tries = 0; publish(&hub, &pro).await; POLL }
            // parked: nothing is asked of KiCad, only (now and then) whether it is still there
            else if kept(&pro) && { rests += 1; rests % 10 != 0 || embed::gui_route(&pro).is_some() || !dead(&with(&pro, |s| s.dark.clone())) } { tries = 0; POLL }
            // asked for, and KiCad not answering at all now: what is on show stays until it does
            else if embed::gui_route(&pro).is_none() && with(&pro, |s| !s.dark.is_empty() && s.until.is_some_and(|t| t > Instant::now())) { POLL }
            else if restore(&hub, &pro).await {
                if with(&pro, |s| { if s.until.is_some_and(|t| t > Instant::now()) || (s.parked && !s.dark.is_empty()) { true } else { s.parked = false; s.running = false; false } }) { POLL } else { return }
            // a KiCad with no way to it (a hub that started again never got it back, a pipe that says nothing of its process): not asked for ever
            } else if tries >= GIVE_UP && embed::gui_route(&pro).is_none() { eprintln!("kicad shell: {pro}: no way to the KiCad whose menus are off"); with(&pro, |s| { s.dark.clear(); s.parked = false; s.running = false; }); mark(&hub, &pro, ""); return }
            else { tries += 1; Duration::from_millis(500 * u64::from(tries.min(10))) };
            drop(hub);
            let wake = with(&pro, |s| s.wake.clone());
            let _ = tokio::time::timeout(wait, wake.notified()).await;
            // events come in bursts (a drag, a script's edits): one read answers them all
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    });
}

/// The frames RunAction names (kiapi.common.types.FrameType).
fn frame_type(kind: &str) -> &'static str { match kind { "SCH" => "FT_SCHEMATIC_EDITOR", _ => "FT_PCB_EDITOR" } }
/// KiCad's own names for its actions only (`pcbnew.InteractiveRouter.SingleTrack`): letters, digits and dots.
fn action_ok(a: &str) -> bool { a.len() < 120 && a.split('.').count() >= 3 && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') }

/// KiCad would not do it now (AS_BUSY) and did nothing of it, so it may be asked again. Not one that never answered: that was waited for.
fn is_busy(o: &Value) -> bool { o["ok"] != true && o["why"] != "timeout" && (o["status"] == "AS_BUSY" || o["error"].as_str().is_some_and(|e| e.to_ascii_lowercase().contains("busy"))) }
/// How long before each further go at a KiCad that is busy for a moment.
const AGAIN: [u64; 2] = [80, 160];
/// A read or a setting asked of KiCad, and again when it is busy for a moment.
async fn patient(gui: &embed::GuiRoute, ty: &str, msg: Value) -> Result<Value, Value> {
    let mut o = read(gui, ty, msg.clone()).await;
    for ms in AGAIN { if !matches!(&o, Err(e) if is_busy(e)) { break } tokio::time::sleep(Duration::from_millis(ms)).await; o = read(gui, ty, msg.clone()).await; }
    o
}
/// Whether the tool KiCad names is the one that runs when no other does (KiCad takes the API's calls then).
fn idle(tool: &str) -> bool { tool.is_empty() || tool.ends_with("InteractiveSelection") || tool.ends_with("PointEditor") || tool == "pcbnew.Plan" }
/// The group KiCad says a tool is of while action `a` runs (GetFrames' tool_name).
fn group_of(a: &str) -> &str {
    if a == "common.Interactive.measureTool" { "pcbnew.PCBViewerTools" } else if a.starts_with("pcbnew.InteractiveMove.") { "pcbnew.InteractiveEdit" } else if a.starts_with("pcbnew.LengthTuner.Tune") { "pcbnew.InteractiveDrawing" } else { a.rsplit_once('.').map_or("", |x| x.0) }
}
/// The running tool as the interface shows it: the action itself where it was run from here, so its own button is lit; else KiCad's group.
fn tool_now(tool: &str, ran: &str) -> String { if !idle(tool) && group_of(ran) == tool { ran.to_string() } else { tool.to_string() } }
/// An action that chooses another tool: the one running now is put down for it, as KiCad's own toolbar does.
fn switches(a: &str) -> bool {
    a.ends_with(".InteractiveSelection.selectionTool") || a == "common.Interactive.measureTool" || a.ends_with(".InteractiveRouter.SingleTrack") || a.ends_with(".InteractiveRouter.DiffPair")
        || [".InteractiveMove.", ".LengthTuner.Tune", ".InteractiveDrawing.", ".InteractiveDrawingLineWireBus."].iter().any(|t| a.contains(t))
}
/// An action on the selection. With nothing selected KiCad takes what is under the mouse, and the mouse is on the interface's button: whatever
/// the board has behind it would be moved or deleted.
fn on_selection(a: &str) -> bool { a.contains(".InteractiveMove.") || a.contains(".InteractiveEdit.") || ["cut", "copy", "duplicate", "delete"].iter().any(|x| a.strip_prefix("common.Interactive.") == Some(x)) }
/// The editor whose actions run for `kind` (the 3D viewer's are the board editor's: frame_type).
fn editor(kind: &str) -> &'static str { if kind == "SCH" { "SCH" } else { "PCB" } }
/// Whether a tool holds that editor.
async fn held(gui: &embed::GuiRoute, kind: &str) -> bool {
    let Ok(v) = read(gui, &format!("{E}GetFrames"), json!({})).await else { return false };
    let f = v["frames"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    frame_on(f, editor(kind)).is_some_and(|i| !idle(f[i]["tool_name"].as_str().unwrap_or("")))
}
const TOOL_RUNS: &str = "A KiCad tool is still running: press Esc in the canvas first";
/// Whether nothing is selected in editor `kind`, asked of KiCad now. A selection too large to be said in time is one.
async fn none_selected(gui: &embed::GuiRoute, kind: &str) -> Result<bool, Value> {
    let doc = document(gui, if kind == "SCH" { "DOCTYPE_SCHEMATIC" } else { "DOCTYPE_PCB" }).await?;
    match patient(gui, &format!("{C}GetSelection"), json!({"header": {"document": doc}})).await { Ok(v) => Ok(v["items"].as_array().is_none_or(Vec::is_empty)), Err(o) if o["why"] == "timeout" && o["unsent"] != true => Ok(false), Err(o) => Err(o) }
}
/// One of KiCad's actions. `again`: Esc went to the canvas just before this, so a tool still there is on its way out. `selected`: something is
/// known to be selected.
async fn act(gui: &embed::GuiRoute, kind: &str, a: &str, again: bool, selected: bool) -> Result<Value, String> {
    let why = |o: &Value| o["error"].as_str().unwrap_or("KiCad did not answer").to_string();
    if !selected && on_selection(a) && matches!(kind, "PCB" | "SCH") && none_selected(gui, kind).await.map_err(|o| why(&o))? { return Err("Nothing is selected in KiCad".into()) }
    let cancel = a == "common.Interactive.cancel";
    let run = format!("{C}RunAction"); let go = || embed::gui_call_timeout(gui, &run, json!({"action": a, "frame": frame_type(kind)}), "", ACT_MS);
    let mut o = go().await; let mut tool = false;
    for ms in AGAIN {
        if !is_busy(&o) { break }
        // a chosen tool does not go by itself: nothing to wait for
        tool = held(gui, kind).await; if cancel || (tool && !again) { break }
        tokio::time::sleep(Duration::from_millis(ms)).await; o = go().await;
    }
    if is_busy(&o) {
        // (a dialog of KiCad's says so in its own words, and Esc is its own)
        let e = why(&o); if e.contains("dialog") || !(tool || held(gui, kind).await) { return Err(e) }
        return if cancel || switches(a) { Ok(json!({"status": "busy", "esc": true, "action": a, "frame": editor(kind), "why": TOOL_RUNS})) } else { Err(TOOL_RUNS.into()) }
    }
    if o["ok"] == true { let st = o["message"]["status"].as_str().unwrap_or(""); if st == "RAS_OK" { Ok(json!({"status": st})) } else { Err(format!("KiCad did not run {a}: {st}")) } }
    else if (o["why"] == "timeout" && o["unsent"] == true) || o["error"].as_str().is_some_and(|e| e.contains("request not sent")) { Err("KiCad is busy: that was not done".into()) }
    else if o["why"] == "timeout" || o["error"].as_str().is_some_and(|e| e.contains("timed out")) { Ok(json!({"status": "running"})) }
    else { Err(why(&o)) }
}
/// A layer op of the board editor.
async fn layers(gui: &embed::GuiRoute, op: &str, p: &Value) -> Result<Value, String> {
    let doc = patient(gui, &format!("{C}GetOpenDocuments"), json!({"type": "DOCTYPE_PCB"})).await.ok().and_then(|d| d["documents"].get(0).cloned()).ok_or("no board is open")?;
    let r = match op {
        "layer" => patient(gui, &format!("{B}SetActiveLayer"), json!({"board": doc, "layer": p["layer"]})).await,
        "visible" => patient(gui, &format!("{B}SetVisibleLayers"), json!({"board": doc, "layers": p["layers"]})).await,
        _ => { let mut s = patient(gui, &format!("{B}GetBoardEditorAppearanceSettings"), json!({})).await.unwrap_or(json!({})); s["inactive_layer_display"] = p["mode"].clone(); patient(gui, &format!("{B}SetBoardEditorAppearanceSettings"), json!({"settings": s})).await }
    };
    match r {
        Ok(_) => Ok(json!({})),
        Err(o) => { let e = o["error"].as_str().unwrap_or("KiCad did not answer").to_string(); Err(if is_busy(&o) && !e.contains("dialog") && held(gui, "PCB").await { TOOL_RUNS.into() } else { e }) }
    }
}

async fn parts(gui: &embed::GuiRoute, kind: &str) -> Result<Value, String> {
    let why = |o: Value| if o["status"] == "AS_BUSY" { "KiCad is busy".to_string() } else { o["error"].as_str().unwrap_or("KiCad has no such document open").to_string() };
    let sch = kind == "SCH";
    let doc = document(gui, if sch { "DOCTYPE_SCHEMATIC" } else { "DOCTYPE_PCB" }).await.map_err(why)?;
    // the names and the count are all that is shown: not the pads, the drawings and the filled copper of each
    let get = |types: Value| { let msg = json!({"header": {"document": doc}, "types": types, "$without": ["definition", "filled_polygons", "outline"]}); async move {
        let o = embed::gui_call_timeout(gui, "kiapi.common.commands.GetItems", msg, "", ITEMS_MS).await; if o["ok"] == true { Ok(o["message"].clone()) } else { Err(o) } } };
    let ps = get(json!([if sch { "KOT_SCH_SYMBOL" } else { "KOT_PCB_FOOTPRINT" }])).await.map_err(why)?;
    let mut o = json!({"kind": kind, "parts": ps["items"].as_array().into_iter().flatten().map(|v| item(v, false)).filter(|p| p["ref"].as_str().is_some_and(|r| !r.is_empty() && !r.starts_with('#'))).collect::<Vec<_>>()});
    if !sch {
        o["nets"] = read(gui, &format!("{B}GetNets"), json!({"board": doc})).await.map_err(why)?["nets"].as_array().into_iter().flatten().filter_map(|n| n["name"].as_str().filter(|n| !n.is_empty())).map(|n| json!(n)).collect();
        o["zones"] = get(json!(["KOT_PCB_ZONE"])).await.map_err(why)?["items"].as_array().into_iter().flatten().map(|v| item(v, false)).collect();
    }
    Ok(o)
}

pub struct ShellRpc;
impl RpcHandler for ShellRpc {
    fn methods(&self) -> &'static [&'static str] { &["kicad.shell"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let err = |e: &str| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            let ok = |v: Value| vec![json!({"t":"reply","id":id,"ok":true,"result":v})];
            if crate::copy::on() { return err("a hub on a copied log (BACKPLANE_COPY=1) does not control GUI KiCad") }
            if p["op"] == "off" && p["all"] == true { let me = embed::client_pane(who.client); embed::bare_over(&me, None); let_all_go(hub, &me); return ok(json!({})) }
            let pro = match embed::resolve_pro(p["project"].as_str().unwrap_or("")) { Ok(p) => p, Err(e) => return err(&e) };
            if !super::known_root(hub, std::path::Path::new(&pro).parent().and_then(|p| p.to_str()).unwrap_or(""), "").await { return err("not in a project this hub knows") }
            let op = p["op"].as_str().unwrap_or("");
            // the window KiCad is in, and no other client: this runs KiCad's own actions
            let me = embed::client_pane(who.client); let mine = embed::pane_key(&pro).is_some_and(|k| k == me);
            match op {
                "on" => {
                    if !mine { return err(NOT_YOURS) }
                    if embed::gui_route(&pro).is_some_and(|g| g.mode != "fork") { return err(NOT_FORK) }
                    lease(hub, &pro, me);
                    // another theme: KiCad is told its colours, and the layers' are read again
                    if let Some(c) = p["colors"].as_str().filter(|c| matches!(*c, "studio" | "dark" | "light")) {
                        let was = with(&pro, |s| { if s.colors == c { return None } s.wake.notify_one(); Some(std::mem::replace(&mut s.colors, c.to_string())) });
                        if let Some(was) = was {
                            // (said now: KiCad is busy a moment with its new colours, and the list would keep the old ones until then)
                            let mut v = with(&pro, |s| s.last.clone()); if v["layers"].is_array() { dyed(&mut v, c); if hub.set_info(&format!("kicad.shell.{}", ks::digest(&pro)), &v.to_string()).await { with(&pro, |s| s.last = v); } }
                            embed::say_theme(&pro, if c == "light" { "light" } else { "dark" }); if !(was.is_empty() && c == "studio") || c == "light" { if let Some(g) = embed::gui_route(&pro) { embed::resync_theme(&g); } } }
                    }
                    return ok(json!({"asked": p["project"], "digest": ks::digest(&pro), "state": with(&pro, |s| s.last.clone())}))
                }
                // (a window whose lease ran out or was ended does not get it back by this: only `on` turns the interface on)
                "park" => { if client_on(&me) { renew(&me); } with(&pro, |s| if s.who == me { s.until = None; s.parked = true; s.wake.notify_one(); }); return ok(json!({})) }
                "off" => { embed::bare_over(&me, Some(&pro)); let_go(&pro, &me); return ok(json!({})) }
                _ => {}
            }
            if !mine || !leased(&pro) { return err(NOT_YOURS) }
            let Some(gui) = embed::gui_route(&pro).filter(|g| g.mode == "fork") else { return err("KiCad is not running") };
            let kind = p["frame"].as_str().unwrap_or("PCB");
            let r: Result<Value, String> = match op {
                "act" => {
                    let a = p["action"].as_str().unwrap_or("");
                    if !action_ok(a) { return err("not a KiCad action") }
                    let r = act(&gui, kind, a, p["again"].as_u64().unwrap_or(0) > 0, with(&pro, |s| !s.sel_old && s.sel.1 > 0 && s.sel.0.contains(&format!("|{kind}|")))).await;
                    if r.as_ref().is_ok_and(|v| v["status"] != "busy") && switches(a) { with(&pro, |s| s.ran = Some((kind.to_string(), a.to_string(), Instant::now()))); }
                    r
                }
                "layer" | "visible" | "inactive" => layers(&gui, op, p).await,
                "parts" => parts(&gui, kind).await.map(|mut v| { v["asked"] = p["project"].clone(); v }),
                _ => Err("unknown op".into()),
            };
            if op != "parts" { with(&pro, |s| { s.board_at = None; s.wake.notify_one(); }); }
            match r { Ok(v) => ok(v), Err(e) => err(&e) }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn an_item_is_said_in_the_fields_its_kind_has() {
        let f = json!({"@type": "type.googleapis.com/kiapi.board.types.FootprintInstance", "id": {"value": "u"}, "position": {"x_nm": "12500000", "y_nm": 3000000}, "layer": "BL_F_Cu", "orientation": {"value_degrees": 90.0},
            "reference_field": {"text": {"text": {"text": "U1"}}}, "value_field": {"text": {"text": {"text": "LT3932"}}}, "definition": {"id": {"library_nickname": "k", "entry_name": "QFN"}, "items": [{"@type": "x/kiapi.board.types.Pad", "number": "1", "net": {"name": "GND"}}]}});
        let v = item(&f, true);
        assert_eq!((v["ref"].as_str(), v["value"].as_str(), v["x"].as_f64(), v["fp"].as_str()), (Some("U1"), Some("LT3932"), Some(12.5), Some("k:QFN")));
        assert_eq!(v["pads"], json!([["1", "GND"]])); assert!(item(&f, false)["pads"].is_null());
        assert_eq!(item(&json!({"@type": "x/a.Track", "start": {"x_nm": 0}, "end": {"x_nm": 3000000, "y_nm": 4000000}, "width": {"value_nm": 250000}}), false)["len"], 5.0);
    }
    #[test] fn layers_are_said_in_the_colours_of_the_theme_now() {
        let mut v = json!({"layers": [["BL_F_Cu", "F.Cu", null], ["BL_nothing", "x", 5]]}); dyed(&mut v, "light"); let light = v["layers"][0][2].clone(); dyed(&mut v, "");
        assert!(light.is_u64() && v["layers"][0][2].is_u64() && light != v["layers"][0][2] && v["layers"][1][2].is_null());
    }
    #[test] fn a_picture_too_large_for_an_info_says_less_of_the_selection() {
        let one = json!({"k": "part", "ref": "U1", "value": "v".repeat(2000)});
        let o = fitting(json!({"selected": 60, "selection": vec![one; 60]}));
        assert!(o.to_string().len() <= MAX_INFO && o["selected"] == 60 && !o["selection"].as_array().unwrap().is_empty());
        let big = fitting(json!({"selected": 1, "selection": [{"ref": "U1", "pads": (0..4000).map(|i| json!([i.to_string(), "NET".repeat(8)])).collect::<Vec<_>>()}]}));
        assert!(big.to_string().len() <= MAX_INFO && big["selection"][0]["ref"] == "U1");
    }
    #[test] fn a_board_nobody_chose_for_opens_filled() { assert!(filled("") && filled("{}") && filled(r#"{"board":{"zone_display_mode":0}}"#) && !filled(r#"{"board":{"zone_display_mode":1}}"#)); }
    #[test] fn only_kicads_own_action_names_run() {
        assert!(action_ok("pcbnew.InteractiveRouter.SingleTrack") && action_ok("3DViewer.Control.viewTop"));
        assert!(!action_ok("rm -rf") && !action_ok("pcbnew.x") && !action_ok("a.b.c;d"));
    }
    /// A KiCad that answers RunAction as `runs` says, in turn (the last one for good), with `tool` running and `sel` items selected; what it was asked.
    fn kicad(runs: Vec<Value>, tool: &'static str, sel: usize) -> (embed::GuiRoute, Arc<Mutex<Vec<String>>>) {
        let (seen, runs) = (Arc::new(Mutex::new(Vec::<String>::new())), Mutex::new(runs)); let s2 = seen.clone();
        (embed::mock_gui_route_for_test("/p/a.kicad_pro", move |ty, _, reply| {
            let short = ty.rsplit('.').next().unwrap_or("").to_string(); s2.lock().unwrap().push(short.clone());
            let _ = reply.send(match short.as_str() {
                "GetFrames" => json!({"ok": true, "message": {"frames": [{"kind": "FK_PCB", "shown": true, "tool_name": tool}]}}),
                "GetOpenDocuments" => json!({"ok": true, "message": {"documents": [{"board_filename": "a.kicad_pcb"}]}}),
                "GetSelection" => json!({"ok": true, "message": {"items": vec![json!({}); sel]}}),
                _ => { let mut r = runs.lock().unwrap(); if r.len() > 1 { r.remove(0) } else { r[0].clone() } }
            });
        }), seen)
    }
    fn refused() -> Value { json!({"ok": false, "status": "AS_BUSY", "error": "KiCad is busy and cannot respond to API requests right now"}) }
    fn done() -> Value { json!({"ok": true, "message": {"status": "RAS_OK"}}) }
    fn count(seen: &Mutex<Vec<String>>, what: &str) -> usize { seen.lock().unwrap().iter().filter(|s| *s == what).count() }
    const VIA: &str = "pcbnew.InteractiveDrawing.via"; const SELECT: &str = "common.InteractiveSelection";
    #[tokio::test] async fn a_kicad_busy_for_a_moment_is_asked_again() {
        let (g, seen) = kicad(vec![refused(), refused(), done()], SELECT, 0);
        assert_eq!(act(&g, "PCB", VIA, false, false).await, Ok(json!({"status": "RAS_OK"}))); assert_eq!(count(&seen, "RunAction"), 3);
        let (g, seen) = kicad(vec![refused()], SELECT, 0);
        assert!(act(&g, "PCB", VIA, false, false).await.unwrap_err().contains("busy")); assert_eq!(count(&seen, "RunAction"), 3, "two more goes, then said");
        let (g, seen) = kicad(vec![refused(), json!({"ok": true, "message": {}})], SELECT, 0);
        assert_eq!(layers(&g, "layer", &json!({"layer": "BL_B_Cu"})).await, Ok(json!({}))); assert_eq!(count(&seen, "SetActiveLayer"), 2);
    }
    #[tokio::test] async fn a_running_tool_is_put_down_only_for_another_tool() {
        const ROUTER: &str = "pcbnew.InteractiveRouter";
        let (g, seen) = kicad(vec![refused()], ROUTER, 0);
        let v = act(&g, "PCB", VIA, false, false).await.unwrap(); assert_eq!((v["status"].as_str(), v["esc"].as_bool(), v["action"].as_str(), v["frame"].as_str()), (Some("busy"), Some(true), Some(VIA), Some("PCB")));
        assert_eq!(count(&seen, "RunAction"), 1, "a chosen tool does not go by itself");
        // Esc is on its way there: waited for
        let (g, seen) = kicad(vec![refused(), done()], ROUTER, 0); assert_eq!(act(&g, "PCB", VIA, true, false).await, Ok(json!({"status": "RAS_OK"}))); assert_eq!(count(&seen, "RunAction"), 2);
        let (g, _) = kicad(vec![refused()], ROUTER, 0); assert_eq!(act(&g, "PCB", "common.Interactive.cancel", false, false).await.unwrap()["esc"], true);
        for a in ["common.Interactive.undo", "common.Control.toggleGrid", "pcbnew.InteractiveRouter.RouteSelected"] { let (g, _) = kicad(vec![refused()], ROUTER, 0); assert_eq!(act(&g, "PCB", a, false, false).await, Err(TOOL_RUNS.into()), "{a}: a route under way is not dropped for it"); }
        let (g, _) = kicad(vec![refused()], ROUTER, 0); assert_eq!(layers(&g, "layer", &json!({})).await, Err(TOOL_RUNS.into()));
        let (g, _) = kicad(vec![json!({"ok": false, "status": "AS_BUSY", "error": "KiCad is showing the dialog 'Zone'"})], ROUTER, 0); assert!(act(&g, "PCB", VIA, false, false).await.unwrap_err().contains("dialog 'Zone'"));
    }
    #[tokio::test] async fn nothing_behind_the_button_is_moved_or_deleted() {
        for a in ["pcbnew.InteractiveMove.move", "common.Interactive.delete", "common.Interactive.cut", "common.Interactive.duplicate"] {
            let (g, seen) = kicad(vec![done()], SELECT, 0); assert!(act(&g, "PCB", a, false, false).await.unwrap_err().contains("Nothing is selected"), "{a}"); assert_eq!(count(&seen, "RunAction"), 0, "{a}");
            let (g, _) = kicad(vec![done()], SELECT, 1); assert!(act(&g, "PCB", a, false, false).await.is_ok(), "{a}");
        }
        let (g, seen) = kicad(vec![done()], SELECT, 0); assert!(act(&g, "PCB", "common.Interactive.paste", false, false).await.is_ok()); assert_eq!(count(&seen, "GetSelection"), 0);
    }
    #[test] fn the_tool_run_from_here_is_named_whole() {
        for (tool, ran, want) in [("pcbnew.InteractiveDrawing", VIA, VIA), ("pcbnew.InteractiveEdit", "pcbnew.InteractiveMove.move", "pcbnew.InteractiveMove.move"), ("pcbnew.InteractiveDrawing", "pcbnew.LengthTuner.TuneSingleTrack", "pcbnew.LengthTuner.TuneSingleTrack"),
            ("eeschema.InteractiveDrawingLineWireBus", "eeschema.InteractiveDrawingLineWireBus.drawWires", "eeschema.InteractiveDrawingLineWireBus.drawWires"), ("pcbnew.InteractiveRouter", VIA, "pcbnew.InteractiveRouter"), (SELECT, VIA, SELECT), ("", "", "")] { assert_eq!(tool_now(tool, ran), want, "{tool} {ran}"); }
    }
    /// Boards `names` of a project the hub knows, each open in a KiCad of its own, in no window yet; what SetChrome was asked of each (its menu
    /// bar's word), and how often its frames were read.
    struct Rig { hub: Arc<Hub>, dir: crate::plat::tmp::TempDir, boards: Vec<Board> }
    struct Board { pro: String, route: embed::GuiRoute, chrome: Arc<Mutex<Vec<bool>>>, reads: Arc<Mutex<usize>> }
    impl Board {
        fn asked(&self) -> Vec<bool> { self.chrome.lock().unwrap().clone() }
        fn reads(&self) -> usize { *self.reads.lock().unwrap() }
        async fn has(&self, want: &[bool]) { for _ in 0..200 { if self.asked() == want { return } tokio::time::sleep(Duration::from_millis(30)).await; } panic!("{}: {:?}, not {want:?}", self.pro, self.asked()) }
        /// The mark goes as the restore ends, a moment after KiCad's answer.
        async fn unmarked(&self, r: &Rig) { for _ in 0..100 { if !r.marked(self) { return } tokio::time::sleep(Duration::from_millis(30)).await; } panic!("{}: still marked", self.pro) }
    }
    impl Rig {
        async fn new(names: &[&str]) -> Rig {
            let dir = crate::plat::tmp::dir("shellui"); let (home, proj) = (dir.join("home"), dir.join("proj")); for d in [&home, &proj] { std::fs::create_dir_all(d).unwrap(); }
            let cfg = crate::hub::Cfg { home, version: "0.14.0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
            let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap(); start(&hub);
            let _ = hub.commit(&json!({"$": "ProjectCreated", "id": "p1", "title": "t", "root": proj.to_string_lossy(), "at": 1})).await;
            let boards = names.iter().map(|n| {
                let d = proj.join(n); std::fs::create_dir_all(&d).unwrap(); let f = d.join(format!("{n}.kicad_pro")); std::fs::write(&f, "{}").unwrap(); std::fs::write(f.with_extension("kicad_pcb"), "(kicad_pcb)").unwrap();
                let pro = embed::resolve_pro(&f.to_string_lossy()).unwrap();
                let (chrome, reads) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(0usize))); let (c, r) = (chrome.clone(), reads.clone());
                let route = embed::mock_gui_route_for_test(&pro, move |ty, msg, reply| { let _ = reply.send(json!({"ok": true, "message": match ty.rsplit('.').next().unwrap_or("") {
                    "GetFrames" => { *r.lock().unwrap() += 1; json!({"frames": [{"kind": "FK_GERBVIEW", "window": 7, "shown": true}]}) }
                    "SetChrome" => { c.lock().unwrap().push(msg["menubar"] == true); msg }
                    _ => json!({}) }})); });
                embed::pane_for_test(&route, None); Board { pro, route, chrome, reads }
            }).collect();
            Rig { hub, dir, boards }
        }
        async fn op(&self, c: &mut crate::hub::Conn, p: Value) -> Value { self.hub.request(c, &json!({"id": 1, "m": "kicad.shell", "p": p})).await[0].clone() }
        async fn on(&self, c: &mut crate::hub::Conn, b: &Board) { embed::pane_for_test(&b.route, Some(c.client)); let r = self.op(c, json!({"project": b.pro, "op": "on"})).await; assert_eq!(r["ok"], true, "{r}"); }
        async fn park(&self, c: &mut crate::hub::Conn, b: &Board) { let r = self.op(c, json!({"project": b.pro, "op": "park"})).await; assert_eq!(r["ok"], true, "{r}"); embed::pane_for_test(&b.route, None); }
        fn marked(&self, b: &Board) -> bool { self.dir.join("home").join("kicad-shell").join(ks::digest(&b.pro)).exists() }
    }
    /// The window is gone: nobody renews its lease.
    fn lapse(who: &str) { clients(|c| c.insert(who.to_string(), Instant::now() - Duration::from_secs(1))); }
    const A_WHILE: Duration = Duration::from_millis(1_300);
    #[tokio::test] async fn a_parked_board_keeps_its_chrome_off_and_is_not_read() {
        let r = Rig::new(&["a", "b"]).await; let (a, b) = (&r.boards[0], &r.boards[1]); let (mut me, _) = r.hub.connect(true);
        r.on(&mut me, a).await; a.has(&[false]).await; assert!(r.marked(a));
        r.park(&mut me, a).await; r.on(&mut me, b).await; b.has(&[false]).await;
        tokio::time::sleep(Duration::from_millis(100)).await; let n = a.reads();
        tokio::time::sleep(A_WHILE).await;
        assert_eq!((a.asked(), a.reads(), r.marked(a)), (vec![false], n, true), "nothing is asked of a parked KiCad"); assert!(b.reads() > 1, "the one on show is read");
        assert_eq!(r.op(&mut me, json!({"project": a.pro, "op": "layer", "layer": "BL_F_Cu"})).await["ok"], false, "nothing is run in it");
        // back: read at once, its chrome never on in between
        r.on(&mut me, a).await; for _ in 0..100 { if a.reads() > n { break } tokio::time::sleep(Duration::from_millis(20)).await; }
        assert!(a.reads() > n && !with(&a.pro, |s| s.parked)); assert_eq!(a.asked(), [false]);
        // the interface is left (no project named): the one on show and the parked one have their menus again
        r.park(&mut me, b).await; assert_eq!(r.op(&mut me, json!({"op": "off", "all": true})).await["ok"], true);
        a.has(&[false, true]).await; b.has(&[false, true]).await; a.unmarked(&r).await; b.unmarked(&r).await;
        // a late park does not take it back
        r.park(&mut me, a).await; tokio::time::sleep(A_WHILE).await; assert_eq!(a.asked(), [false, true]); assert!(!client_on(&embed::client_pane(me.client)));
    }
    #[tokio::test] async fn a_parked_board_has_its_menus_again_when_its_window_is_gone() {
        let r = Rig::new(&["a"]).await; let a = &r.boards[0]; let (mut me, _) = r.hub.connect(true);
        r.on(&mut me, a).await; a.has(&[false]).await; r.park(&mut me, a).await; tokio::time::sleep(A_WHILE).await; assert_eq!(a.asked(), [false]);
        lapse(&embed::client_pane(me.client)); a.has(&[false, true]).await; a.unmarked(&r).await;
    }
    #[tokio::test] async fn another_window_that_takes_a_parked_board_gets_its_menus() {
        let r = Rig::new(&["a"]).await; let a = &r.boards[0]; let ((mut me, _), (mut other, _)) = (r.hub.connect(true), r.hub.connect(true));
        r.on(&mut me, a).await; a.has(&[false]).await; r.park(&mut me, a).await;
        for op in ["park", "off"] { r.op(&mut other, json!({"project": a.pro, "op": op})).await; } r.op(&mut other, json!({"op": "off", "all": true})).await;
        tokio::time::sleep(A_WHILE).await; assert_eq!(a.asked(), [false], "another window's word is not its own");
        embed::pane_for_test(&a.route, Some(other.client)); a.has(&[false, true]).await; assert!(client_on(&embed::client_pane(me.client)), "though the first window lives on");
    }
    #[tokio::test] async fn off_gives_back_one_board_and_leaves_the_parked_ones() {
        let r = Rig::new(&["a", "b"]).await; let (a, b) = (&r.boards[0], &r.boards[1]); let (mut me, _) = r.hub.connect(true);
        r.on(&mut me, a).await; a.has(&[false]).await; r.park(&mut me, a).await; r.on(&mut me, b).await; b.has(&[false]).await;
        r.op(&mut me, json!({"project": b.pro, "op": "off"})).await; b.has(&[false, true]).await; assert_eq!(a.asked(), [false]);
        r.op(&mut me, json!({"project": a.pro, "op": "off"})).await; a.has(&[false, true]).await; assert!(!with(&a.pro, |s| s.parked));
    }
    #[tokio::test] async fn a_chrome_off_before_the_first_show_is_remembered_and_given_back() {
        let r = Rig::new(&["a", "b", "c"]).await; let (a, b, c) = (&r.boards[0], &r.boards[1], &r.boards[2]); let (mut me, _) = r.hub.connect(true); let who = embed::client_pane(me.client);
        for b in &r.boards { note_dark(&r.hub, &b.pro, &b.route.sock, who.clone()); assert!(r.marked(b), "before KiCad is asked"); assert!(!is_dark(&b.pro, &b.route.sock)); noted(&r.hub, &b.pro, &b.route.sock, b.pro != c.pro); }
        assert!(is_dark(&a.pro, &a.route.sock) && !is_dark(&a.pro, "/another.sock"));
        assert!(!r.marked(c) && !is_dark(&c.pro, &c.route.sock), "a KiCad with no SetChrome is owed nothing");
        r.on(&mut me, a).await; a.has(&[false]).await; tokio::time::sleep(A_WHILE).await; assert_eq!((a.asked(), b.asked()), (vec![false], vec![]));
        // its own attach again while it is on show does not park it
        note_dark(&r.hub, &a.pro, &a.route.sock, who.clone()); assert!(leased(&a.pro) && !with(&a.pro, |s| s.parked));
        // never said `on`, and its window gone: given back
        lapse(&who); b.has(&[true]).await; b.unmarked(&r).await; assert!(!is_dark(&b.pro, &b.route.sock)); assert!(c.asked().is_empty());
    }
    #[test] fn the_frame_on_show_is_the_one_talked_about() {
        let f = [json!({"kind": "FK_PCB"}), json!({"kind": "FK_SCH", "shown": true})];
        assert_eq!(frame_on(&f, ""), Some(1)); assert_eq!(frame_on(&f, "PCB"), Some(0)); assert_eq!(frame_on(&f[..1], ""), None);
    }
}
