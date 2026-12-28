//! Backplane's own editor interface over the embedded KiCad (the client's screens/shell.rs): KiCad keeps drawing and editing, its menu bar,
//! toolbars and status bar are switched off (`SetChrome`), and what they showed is read from KiCad here and published for the client to draw.
//!
//! - `kicad.shell {project, op}`:
//!   `on` a lease of LEASE (the client says it again every few seconds while the interface is on show); `off` gives KiCad its own chrome
//!   back at once, and so does a lease that ran out (a client that went away never leaves a KiCad without its menus);
//!   `act {action, frame}` one of KiCad's own actions by name (RunAction), as its menu or toolbar would run it;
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
    /// what was read last, and whether an event or an op made it old: the selection (its items can be thousands) and the board's settings
    /// the board colours the interface's theme goes with: "studio" (or nothing said), "dark" or "light" (KiCad's as Backplane has them everywhere)
    colors: String,
    sel: (String, u64, Value), sel_old: bool, sel_at: Option<Instant>, board: (String, Value), board_at: Option<Instant>,
}
static SHELLS: OnceLock<Mutex<HashMap<String, Shell>>> = OnceLock::new();
fn shells() -> &'static Mutex<HashMap<String, Shell>> { SHELLS.get_or_init(Default::default) }
fn with<T>(pro: &str, f: impl FnOnce(&mut Shell) -> T) -> T { f(shells().lock().unwrap_or_else(|e| e.into_inner()).entry(pro.to_string()).or_default()) }
static HUB: Mutex<Option<Weak<Hub>>> = Mutex::new(None);
/// KiCads left without their menus by a hub that went away (a restart, a crash) are given them back: each is a file here while its chrome is off.
fn marks(hub: &Hub) -> std::path::PathBuf { hub.cfg.home.join("kicad-shell") }
fn mark(hub: &Hub, pro: &str, sock: &str) {
    let d = marks(hub); let f = d.join(ks::digest(pro));
    if sock.is_empty() { let _ = std::fs::remove_file(f); } else { if let Err(e) = std::fs::create_dir_all(&d).and_then(|()| std::fs::write(&f, json!({"project": pro, "sock": sock}).to_string())) { eprintln!("kicad shell: {}: {e}: a hub that starts again will not know this KiCad's menus are off", f.display()); } }
}
pub fn start(hub: &Arc<Hub>) {
    *HUB.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(hub)); hub.register_rpc(Arc::new(ShellRpc));
    for e in std::fs::read_dir(marks(hub)).into_iter().flatten().flatten() {
        let v: Value = std::fs::read_to_string(e.path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
        match (v["project"].as_str(), v["sock"].as_str()) { (Some(p), Some(k)) if !p.is_empty() && !k.is_empty() => { with(p, |s| s.dark = k.to_string()); run(hub, p); } _ => { let _ = std::fs::remove_file(e.path()); } }
    }
}

/// The interface is on for this project's KiCad: asked for lately, by the window whose pane KiCad is in. Another window taking KiCad over ends it.
fn leased(pro: &str) -> bool { let (who, on) = with(pro, |s| (s.who.clone(), s.until.is_some_and(|t| t > Instant::now()))); on && embed::pane_key(pro).is_some_and(|k| k == who) }
/// A SetTheme for `pro` with the interface's own canvas colours while it is on, where its theme asks for them (a dark one only).
pub fn themed(pro: &str, mut payload: Value) -> Value { if payload["color_theme"].is_string() && payload["mode"] == "TM_DARK" && leased(pro) && matches!(with(pro, |s| s.colors.clone()).as_str(), "" | "studio") { super::ae_theme::ensure_studio_installed(&embed::gui_route(pro).map(|g| g.version).unwrap_or_default()); payload["color_theme"] = json!(bp_kicad_core::ae_theme::STUDIO_THEME_NAME); } payload }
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
        if with(pro, |s| std::mem::replace(&mut s.dark, gui.sock.clone()) != gui.sock) { mark(hub, pro, &gui.sock); embed::resync_theme(gui); }
        let r = read(gui, &format!("{E}SetChrome"), json!({"menubar": false, "top_toolbar": false, "side_toolbars": false, "status_bar": false})).await.map_err(busy)?;
        if ["menubar", "top_toolbar", "side_toolbars", "status_bar"].iter().any(|k| r[*k] == true) { eprintln!("kicad shell: {pro}: SetChrome left {r}"); }
        with(pro, |s| s.chrome = key);
    }
    let Some(i) = frame_on(&frames, "") else { return Ok(json!({"project": pro, "kind": ""})) };
    let f = &frames[i];
    let kind = f["kind"].as_str().unwrap_or("").trim_start_matches("FK_").to_string();
    let mut o = json!({"project": pro, "kind": kind, "tool": f["tool_name"], "tool_busy": f["tool_busy"] == true, "edits": with(pro, |s| s.edits),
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
    #[cfg(unix)] { std::os::unix::net::UnixStream::connect(sock.trim_start_matches("ipc://")).is_err_and(|e| matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused)) }
    #[cfg(not(unix))] { let _ = sock; false }
}
/// One go at giving KiCad its own menus, toolbars, status bar and colours again: true once it has them, or is gone (another process, its
/// socket removed): nothing is owed then. False: not yet (busy with a check, not answering), asked again until it is true.
async fn restore(hub: &Arc<Hub>, pro: &str) -> bool {
    let dark = with(pro, |s| { s.last = Value::Null; s.chrome.clear(); s.sel.0.clear(); s.board_at = None; s.dark.clone() });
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
    if gone && !leased(pro) { with(pro, |s| s.dark.clear()); mark(hub, pro, ""); }
    gone
}
fn lease(hub: &Arc<Hub>, pro: &str, who: String) {
    with(pro, |s| { if s.who != who { s.sel_old = true; } s.who = who; s.until = Some(Instant::now() + LEASE); s.wake.notify_one(); });
    run(hub, pro);
}
fn run(hub: &Arc<Hub>, pro: &str) {
    if with(pro, |s| std::mem::replace(&mut s.running, true)) { return }
    let (weak, pro) = (Arc::downgrade(hub), pro.to_string());
    tokio::spawn(async move {
        let mut tries = 0u32;
        loop {
            let Some(hub) = weak.upgrade() else { return };
            let wait = if leased(&pro) { tries = 0; publish(&hub, &pro).await; POLL }
            // asked for, and KiCad not answering at all now: what is on show stays until it does
            else if embed::gui_route(&pro).is_none() && with(&pro, |s| !s.dark.is_empty() && s.until.is_some_and(|t| t > Instant::now())) { POLL }
            else if restore(&hub, &pro).await {
                if with(&pro, |s| { if s.until.is_some_and(|t| t > Instant::now()) { true } else { s.running = false; false } }) { POLL } else { return }
            // a KiCad with no way to it (a hub that started again never got it back, a pipe that says nothing of its process): not asked for ever
            } else if tries >= GIVE_UP && embed::gui_route(&pro).is_none() { eprintln!("kicad shell: {pro}: no way to the KiCad whose menus are off"); with(&pro, |s| { s.dark.clear(); s.running = false; }); mark(&hub, &pro, ""); return }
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
                "off" => { with(&pro, |s| if s.who == me { s.until = None; s.wake.notify_one(); }); return ok(json!({})) }
                _ => {}
            }
            if !mine || !leased(&pro) { return err(NOT_YOURS) }
            let Some(gui) = embed::gui_route(&pro).filter(|g| g.mode == "fork") else { return err("KiCad is not running") };
            let kind = p["frame"].as_str().unwrap_or("PCB");
            let r: Result<Value, String> = match op {
                "act" => {
                    let a = p["action"].as_str().unwrap_or("");
                    if !action_ok(a) { return err("not a KiCad action") }
                    let o = embed::gui_call_timeout(&gui, &format!("{C}RunAction"), json!({"action": a, "frame": frame_type(kind)}), "", ACT_MS).await;
                    if o["ok"] == true { let st = o["message"]["status"].as_str().unwrap_or(""); if st == "RAS_OK" { Ok(json!({"status": st})) } else { Err(format!("KiCad did not run {a}: {st}")) } }
                    else if (o["why"] == "timeout" && o["unsent"] == true) || o["error"].as_str().is_some_and(|e| e.contains("request not sent")) { Err("KiCad is busy: that was not done".into()) }
                    else if o["why"] == "timeout" || o["error"].as_str().is_some_and(|e| e.contains("timed out")) { Ok(json!({"status": "running"})) }
                    else { Err(o["error"].as_str().unwrap_or("KiCad did not answer").to_string()) }
                }
                "layer" | "visible" | "inactive" => match document(&gui, "DOCTYPE_PCB").await {
                    Err(_) => Err("no board is open".into()),
                    Ok(doc) => {
                        let (ty, m) = match op {
                            "layer" => ("SetActiveLayer", json!({"board": doc, "layer": p["layer"]})),
                            "visible" => ("SetVisibleLayers", json!({"board": doc, "layers": p["layers"]})),
                            _ => { let mut s = read(&gui, &format!("{B}GetBoardEditorAppearanceSettings"), json!({})).await.unwrap_or(json!({})); s["inactive_layer_display"] = p["mode"].clone(); ("SetBoardEditorAppearanceSettings", json!({"settings": s})) }
                        };
                        read(&gui, &format!("{B}{ty}"), m).await.map(|_| json!({})).map_err(|o| o["error"].as_str().unwrap_or("KiCad did not answer").to_string())
                    }
                },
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
    #[test] fn the_frame_on_show_is_the_one_talked_about() {
        let f = [json!({"kind": "FK_PCB"}), json!({"kind": "FK_SCH", "shown": true})];
        assert_eq!(frame_on(&f, ""), Some(1)); assert_eq!(frame_on(&f, "PCB"), Some(0)); assert_eq!(frame_on(&f[..1], ""), None);
    }
}
