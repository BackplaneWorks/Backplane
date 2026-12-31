//! SolidCraft for agents: the tools of SolidCraft's own MCP server (`solidcraft-cli mcp`), served through the hub as `solidcraft_*`,
//! with a harness round every call.
//!
//! - One session per project (session.rs). When SolidCraft is open in the project's pane the session is bridged to it, so an agent's
//!   edit appears in the window as it is made; otherwise it is headless and works on the design's file, which the viewers follow.
//! - Before a call that changes the design, the design's file is copied to a checkpoint (`<home>/solidcad/<project>/`), and the turn's
//!   snapshot is taken as for any project file write. `solidcraft_checkpoint` lists, saves and restores them.
//! - A call that does not answer inside its budget (a stalled kernel) or whose server dies is not left hanging: the child is replaced,
//!   the design is reopened from its last save, and the answer says what was kept and what to check. An edit is saved as soon as it
//!   goes through, so that save is at most one call old. A call whose caller went away is reported to the next caller.
//! - After a change the answer carries a digest (bodies, volume, bounding box, failing features) and, when the model has changed since
//!   the agent last saw it, says to look: `solidcraft_look` draws it from several sides. `solidcraft_summary` gives the parameters and
//!   mass properties. The same failing call sent three times in a row is called out.
//!
//! The harness's shape (snapshot before a change, resolve a dangling call to an explicit error the model can act on, keep the worker
//! independent of any one caller, summarise parameters) follows patterns common to chat-driven CAD tools; it is written here from
//! scratch against SolidCraft's documented MCP interface (docs/SOLIDCRAFT.md).
pub mod client;
pub mod harness;
pub mod session;
#[cfg(test)]
mod tests;

use super::{mcp::ToolSet, Agents};
use crate::{api::Fut, files::kicad::canonical as kc, hub::Hub};
use harness as h;
use serde_json::{json, Value};
pub use session::Seam;
use session::Session;
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, Mutex as StdMutex, OnceLock, Weak}, time::{Duration, Instant}};

pub struct Cad {
    hub: Arc<Hub>,
    ag: Weak<Agents>,
    seam: Seam,
    sessions: StdMutex<HashMap<String, Arc<Session>>>,
    /// the upstream tools as agents are shown them, once a server has listed them
    defs: StdMutex<Option<Vec<Value>>>,
    /// which project folders get the tools (ten seconds each)
    wanted: StdMutex<HashMap<String, (Instant, bool)>>,
}

static CAD: OnceLock<Arc<Cad>> = OnceLock::new();
pub fn get() -> Option<Arc<Cad>> { CAD.get().cloned() }


/// Registers the tools (main.rs, once the agents run). `seam`: where the program and the pane's control channel are found.
pub fn register(hub: &Arc<Hub>, ag: &Arc<Agents>, seam: Seam) -> Arc<Cad> {
    let cad = Arc::new(Cad { hub: hub.clone(), ag: Arc::downgrade(ag), seam, sessions: Default::default(), defs: Default::default(), wanted: Default::default() });
    let _ = CAD.set(cad.clone());
    ag.add_tools(cad.clone());
    // the tool list, read once from the program when it is there (nothing is installed for it)
    let c = cad.clone(); tokio::spawn(async move { c.learn().await });
    cad
}

const BOARD_EXT: &[&str] = &[".kicad_pro", ".kicad_pcb", ".kicad_sch", ".prjpcb", ".pcbdoc", ".schdoc"];
/// (CAD files, a `mech`/`mechanical`/`cad` folder, board files) in `root`, four folders deep, hidden and build folders left out.
pub fn scan(root: &Path) -> (bool, bool, bool) {
    let (mut cad, mut mech, mut board) = (false, false, false); let mut seen = 0usize;
    let mut stack = vec![(root.to_path_buf(), 0u8)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1; if seen > 20_000 || (cad && board) { return (cad, mech, board) }
            let name = e.file_name().to_string_lossy().to_lowercase();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "target" | "build" | "dist") { continue }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() { if matches!(name.as_str(), "mech" | "mechanical" | "cad") { mech = true } if depth < 4 && !crate::plat::tcc_protected_dir(&e.path()) { stack.push((e.path(), depth + 1)) } }
            else if crate::solidcraft::is_cad(&name) { cad = true }
            else if BOARD_EXT.iter().any(|x| name.ends_with(x)) { board = true }
        }
    }
    (cad, mech, board)
}

/// A `design` argument as the absolute path of one of the project's CAD files; Err says why it is not one (never another file instead).
pub fn design_target(root: &str, want: &str) -> Result<String, String> {
    let w = want.trim();
    let abs = if crate::plat::fs::is_abs(w) { w.to_string() } else { Path::new(root).join(w).to_string_lossy().into_owned() };
    if !crate::solidcraft::is_cad(&abs) { return Err(format!("{w} is not a CAD file (.sc, .step, .stl, ...): nothing was done")) }
    if !crate::solidcraft::embed::path_under(&abs, root) { return Err(format!("{w} is not in this project: nothing was done")) }
    if !Path::new(&abs).is_file() { return Err(format!("{w} does not exist in this project: nothing was done")) }
    Ok(abs)
}
/// The `design` argument every SolidCraft tool takes (solidcraft_status describes it; the others act on it).
pub fn design_prop() -> Value { json!({"type":"string","description":"the project CAD file to act on (from the project root, e.g. mech/arm.sc); opened first if another is open; an error, never another file, when it is not one of the project's"}) }
fn def(name: &str, desc: &str, props: Value, req: &[&str]) -> Value { json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":props,"required":req}}) }
fn ro_def(name: &str, desc: &str, props: Value, req: &[&str]) -> Value {
    json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":props,"required":req},"annotations":{"readOnlyHint":true,"destructiveHint":false}})
}
/// The harness's own tools.
pub fn own_defs() -> Vec<Value> { vec![
    ro_def("solidcraft_look", "Draw the open SolidCraft design from several sides at once (default iso, front, top, right) and return the pictures with a digest (bodies, volume, bounding box, failing features). Call it after every stage of modelling and compare with the intent before going on.",
        json!({"views":{"type":"array","items":{"type":"string"},"description":"iso, top, front, back, bottom, left, right, home, fit, or a saved view's name; at most 6"},"width":{"type":"number"},"height":{"type":"number"},"design":design_prop()}), &[]),
    ro_def("solidcraft_summary", "The open SolidCraft design in brief: its file, the user parameters (name, expression, value, unit), the timeline's features (failing ones carry their error) and each body's mass properties (volume, area, mass, density, centre of mass, bounding box). `design` names the file to sum up.", json!({"design": design_prop()}), &[]),
    def("solidcraft_checkpoint", "Checkpoints of the design's file, kept outside the project. One is taken by itself before every change. list shows them (newest first); save keeps the design as it is now (saving it first); restore puts one back as the design's file and reopens it (the newest without id), keeping the current state as a checkpoint of its own.",
        json!({"action":{"type":"string","enum":["list","save","restore"]},"id":{"type":"number","description":"restore: the checkpoint's id"},"note":{"type":"string","description":"save: what this state is"}}), &["action"]),
    ro_def("solidcraft_status", "The CAD session of this project: whether SolidCraft is installed, whether the session is headless or acts on the SolidCraft window open in Backplane, the design's file and what it is (assembly, sub-assembly, part, export, build output, or broken, with the assembly it sits in and the files it links), the file the window shows, the project's assemblies and broken designs, checkpoints, restarts. Give `path` to ask about another file.",
        json!({"path":{"type":"string","description":"a CAD file of the project to describe (from the project root or absolute)"}}), &[]),
    def("solidcraft_call", "Call a SolidCraft MCP tool by its own name with its own arguments: for tools not listed here (an installed plugin's `<plugin>.<entry>`), or when the solidcraft_* list has not loaded.",
        json!({"tool":{"type":"string","description":"the tool's upstream name, e.g. inspect_design"},"arguments":{"type":"object"},"design":design_prop()}), &["tool"]),
] }

impl Cad {
    /// The environment of a child: the same folders and switches as the pane's SolidCraft, its first-run settings written when absent
    /// (without them a headless import of a STEP waits on a dialog nobody sees).
    fn env(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        let home = &self.hub.cfg.home;
        if !crate::copy::on() { let _ = crate::solidcraft::embed::seed_settings(home); }
        crate::solidcraft::embed::data_env(home)
    }
    pub(crate) fn refresh(self: &Arc<Self>) {
        *self.defs.lock().unwrap() = None;
        let cad = self.clone();
        tokio::spawn(async move { cad.learn().await });
    }
    async fn learn(&self) {
        if self.defs.lock().unwrap().is_some() { return }
        let Some(program) = (self.seam.cli)() else { return };
        // Discovery has no project. Give it a dedicated folder, never unrestricted file access.
        let catalog = self.hub.cfg.home.join("solidcraft").join("catalog");
        if std::fs::create_dir_all(&catalog).is_err() { return }
        let spawn = client::Spawn { program, mode: client::Mode::Headless, allow: vec![catalog], env: self.env() };
        let Ok(c) = client::Client::start(&spawn, Duration::from_secs(30)).await else { return };
        if let Ok(tools) = c.tools(Duration::from_secs(30)).await {
            if (self.seam.cli)().as_ref() == Some(&spawn.program) { self.learned(&tools) }
        }
        c.close(session::CLOSE).await; // (killed, it leaves its folder in the temp folder)
    }
    fn learned(&self, tools: &[Value]) { let v: Vec<Value> = tools.iter().filter_map(h::listed).collect(); if !v.is_empty() { *self.defs.lock().unwrap() = Some(v) } }

    /// The folder a thread's design files live in (the main checkout for a hardware project).
    fn session(&self, root: &Path) -> Arc<Session> {
        let key = root.to_string_lossy().into_owned();
        self.sessions.lock().unwrap().entry(key.clone()).or_insert_with(|| {
            let mut s = Session::new(root.to_path_buf(), self.hub.cfg.home.join("solidcad").join(crate::files::kicad::kserve::digest(&key)));
            s.env = self.env();
            s.hub = Some(self.hub.clone());
            Arc::new(s)
        }).clone()
    }

    /// Closes this session's headless program once nobody uses it (`Session::close_idle`), when a time is set for that; else nothing
    /// watches it (`session::idle_limit`). One watcher while there is a program, none after.
    fn watch(&self, s: &Arc<Session>) {
        let Some(limit) = session::idle_limit() else { return };
        if !s.watch() { return }
        let (s, ag) = (Arc::downgrade(s), self.ag.clone());
        tokio::spawn(async move {
            let mut wait = limit;
            loop {
                tokio::time::sleep(wait).await;
                let Some(s) = s.upgrade() else { return };
                let ag = ag.clone();
                let turns = |threads: Vec<String>| async move { let Some(ag) = ag.upgrade() else { return true }; let w = ag.world().await; threads.iter().any(|t| w.running(t)) };
                match s.close_idle(limit, turns).await { session::Idle::Wait(d) => wait = d, _ => return }
            }
        });
    }

    /// Local desktop input. Use the agent session's serialization, document checks, checkpoint
    /// and autosave. A human action has no agent turn to snapshot.
    pub(crate) async fn pane_script(&self, root: &str, file: &str, source: &str, dry_run: bool) -> Value {
        let session = self.session(Path::new(root)); let _using = session.using(""); self.watch(&session);
        let args = json!({"source":source, "dry_run":dry_run});
        let (ok, reply) = session.call_on(&self.seam, "run_script", &args, &|_| Box::pin(async { Ok(()) }), Some(file)).await;
        script_result(ok, &reply)
    }

    /// Whether this thread's project gets the tools up front (harness::wanted).
    /// Asked before every tool: the folder is waited for `most`, then it is what it said last (files/reach.rs `known`); not wanted while nothing is known.
    pub async fn wanted(&self, thread: &str, most: Duration) -> bool {
        use crate::files::reach::known;
        let Some(r) = crate::files::root_of(&self.hub, thread).await else { return false }; let r = r.to_string_lossy().into_owned(); let d = r.clone();
        let Some(key) = known("solidcad-root", &r, most, move || kc::design_root(&d)).await else { return false };
        if (self.seam.control)(&key).is_some() { return true }
        if let Some((at, v)) = self.wanted.lock().unwrap().get(&key) { if at.elapsed() < Duration::from_secs(10) { return *v } }
        let d = key.clone();
        let Some((cad, mech, board)) = known("solidcad", &key, most, move || scan(Path::new(&d))).await else { return false };
        let v = h::wanted(cad, mech, board, false);
        self.wanted.lock().unwrap().insert(key, (Instant::now(), v)); v
    }
    /// tools/list for one thread: a project with nothing mechanical keeps only the two small entry tools. `up_front`: `solidcraft_look` with its whole schema.
    pub async fn filter(&self, thread: &str, tools: &mut Vec<Value>, most: Duration, up_front: bool) {
        if self.wanted(thread, most).await { if up_front { super::mcp::always_load(tools, "solidcraft_look") } return }
        tools.retain(|t| { let n = t.get("name").and_then(Value::as_str).unwrap_or(""); !n.starts_with(h::PREFIX) || matches!(n, "solidcraft_call" | "solidcraft_status") });
    }


    /// Acquires `Session::inner` for `root` across an external write (e.g. remote push), if a session exists.
    pub async fn lock_external(&self, root: &Path) -> Option<session::ExternalGuard> {
        let key = kc::same_file(&root.to_string_lossy());
        let sess = {
            let g = self.sessions.lock().unwrap();
            g.get(&root.to_string_lossy().into_owned()).cloned()
                .or_else(|| g.iter().find(|(k, _)| kc::same_file(k) == key).map(|(_, s)| s.clone()))
        }?;
        Some(sess.lock_external().await)
    }


    async fn run(&self, thread: &str, name: &str, a: &Value) -> (bool, Value) {
        let Some(root) = crate::files::root_of(&self.hub, thread).await else { return (false, json!({"error":"this thread has no project folder: SolidCraft works on a project's files"})) };
        let root = match crate::files::reach::design_root(&root.to_string_lossy()).await { Ok(r) => PathBuf::from(r), Err(s) => return (false, json!({"error": s.to_string(), "errorCode": crate::files::reach::CODE})) };
        let s = self.session(&root); let _using = s.using(thread); self.watch(&s);
        let (ag, th) = (self.ag.clone(), thread.to_string());
        let guard = move |paths: Vec<String>| -> Fut<'static, Result<(), String>> { let (ag, th) = (ag.clone(), th.clone()); Box::pin(async move {
            let Some(ag) = ag.upgrade() else { return Ok(()) };
            let ps: Vec<&str> = paths.iter().map(String::as_str).collect(); ag.files_write_guard(&th, &ps).await }) };
        if name == "solidcraft_checkpoint" {
            let restore = a["action"] == "restore";
            let _presence = super::mcp::activity::begin(&self.hub, thread, name, a, "", restore).await;
            let result = s.checkpoint(&self.seam, a, &guard).await;
            if restore { crate::files::kicad::watch::notify_dir(&self.hub, &root); }
            return result
        }
        let design = a["design"].as_str().unwrap_or("");
        // `design`: the project CAD file this call acts on. Opened first when another is open; never a silent fallback to another file
        let mut targeted = None;
        let a_owned;
        let a = if let Some(want) = a.get("design").and_then(Value::as_str).filter(|w| !w.trim().is_empty()).map(str::to_string) {
            // (`running`, `pending` and `cancel` are about a call that runs, whatever it is on: they open nothing and wait for nothing)
            let about_a_call = matches!(h::class(if name == "solidcraft_call" { a["tool"].as_str().unwrap_or("").trim_start_matches(h::PREFIX) } else { h::upstream(name).unwrap_or("") }, &Value::Null), h::Class::Control);
            if name != "solidcraft_status" && !about_a_call {
                let r = root.to_string_lossy().into_owned();
                let abs = match design_target(&r, &want) { Ok(p) => p, Err(e) => {
                    let (r2, w2) = (r.clone(), want.clone());
                    let project = tokio::task::spawn_blocking(move || { let _ = w2; crate::solidcraft::catalog::brief(&r2, &crate::present::viewer::mech_primary(&r2)) }).await.unwrap_or(Value::Null);
                    return (false, json!({"error": e, "project": project}))
                } };
                let st = s.status_after(&self.seam).await;
                let open_now = [crate::solidcraft::embed::open_file_of(&r), st["design"].as_str().unwrap_or("").to_string(), st["opened"].as_str().unwrap_or("").to_string()];
                let live = s.in_window(&self.seam);
                let current = if live { open_now[0].clone() } else { open_now.iter().skip(1).find(|p| !p.is_empty()).cloned().unwrap_or_default() };
                // the tools keep to their own tab: the window showing the file does not mean they are on it
                // (an import opened again is a second tab: only when they are surely on something else)
                let elsewhere = live && !open_now[1..].iter().any(|p| crate::solidcraft::embed::same_path(p, &abs))
                    && (!crate::solidcraft::is_import(&abs) || open_now[1..].iter().any(|p| !p.is_empty()));
                let needs_open = elsewhere || !crate::solidcraft::embed::same_path(&current, &abs)
                    || (live && crate::solidcraft::embed::is_disk_changed(&r, &abs));
                if needs_open {
                    let (ok, v) = s.call(&self.seam, "open", &json!({"path": abs}), &guard).await;
                    if !ok { return (false, json!({"error": format!("{want} could not be opened, so nothing was done on it"), "detail": v})) }
                }
                let (r2, p2) = (r.clone(), abs.clone());
                targeted = tokio::task::spawn_blocking(move || crate::solidcraft::catalog::describe(&r2, &p2)).await.ok().flatten().or(Some(json!({"value": abs})));
            }
            let mut c = a.clone(); if let Some(o) = c.as_object_mut() { o.remove("design"); } a_owned = c; &a_owned
        } else { a };
        let mark = |(ok, mut v): (bool, Value)| -> (bool, Value) { if let Some(t) = &targeted { if v.is_object() { v["design_file"] = t.clone(); } } (ok, v) };
        let (tool, args) = match name {
            "solidcraft_status" => {
                let mut v = s.status(&self.seam).await; let cli = (self.seam.cli)(); v["installed"] = json!(cli.is_some()); if let Some(p) = cli { v["cli"] = json!(p.to_string_lossy()) }
                // what the open file is and what the project holds (solidcraft/catalog.rs), so a tool call names the right file: the design
                // open in the session, the one the pane's window shows, or the `path` asked about
                let r = root.to_string_lossy().into_owned();
                let asked = a.get("path").and_then(Value::as_str).unwrap_or("").to_string();
                let open = [asked.clone(), v["design"].as_str().unwrap_or("").to_string(), v["opened"].as_str().unwrap_or("").to_string()].into_iter().find(|p| !p.is_empty()).unwrap_or_default();
                let pane = crate::solidcraft::embed::open_file_of(&r);
                let (r2, o2, p2) = (r.clone(), open.clone(), pane.clone());
                let (file, window, project) = tokio::task::spawn_blocking(move || (crate::solidcraft::catalog::describe(&r2, &o2), crate::solidcraft::catalog::describe(&r2, &p2),
                    crate::solidcraft::catalog::brief(&r2, &crate::present::viewer::mech_primary(&r2)))).await.unwrap_or((None, None, Value::Null));
                if !asked.is_empty() && file.is_none() { v["file_error"] = json!(format!("{asked} is not one of this project's CAD files (mech/, mechanical/, cad/, extra/, build/)")) }
                v["file"] = file.unwrap_or(Value::Null); v["window"] = json!({"file": pane, "about": window}); v["project"] = project;
                return (true, v)
            }
            "solidcraft_summary" => return mark(s.summary(&self.seam).await),
            "solidcraft_look" => return mark(s.look(&self.seam, a).await),
            "solidcraft_call" => {
                let raw = a.get("tool").and_then(Value::as_str).unwrap_or("");
                let t = h::upstream(raw).unwrap_or_else(|| raw.trim_start_matches(h::PREFIX));
                if t.is_empty() { return (false, json!({"error":"tool is required"})) }
                (t.to_string(), a.get("arguments").cloned().unwrap_or(json!({})))
            }
            n => match h::upstream(n) { Some(t) => (t.to_string(), a.clone()), None => return (false, json!({"error":"unknown tool"})) },
        };
        if h::HIDDEN.contains(&tool.as_str()) { return (false, json!({"error": format!("{tool} acts on the person's SolidCraft app, not the design: it is not offered here")})) }
        if self.defs.lock().unwrap().is_none() && h::class(&tool, &args) != h::Class::Control { if let Ok(t) = s.tools(&self.seam).await { self.learned(&t) } }
        let editing = matches!(h::class(&tool, &args), h::Class::Edit | h::Class::Write | h::Class::Replace);
        let current = if design.is_empty() && editing && self.hub.frames.receiver_count() > 0 {
            s.status(&self.seam).await
        } else { Value::Null };
        let file = if design.is_empty() { current["design"].as_str().or_else(|| current["opened"].as_str()).unwrap_or("") } else { design };
        let _presence = super::mcp::activity::begin(&self.hub, thread, &format!("solidcraft_{tool}"), &args, file, editing).await;
        let result = s.call(&self.seam, &tool, &args, &guard).await;
        // Session autosaves a successful edit before returning. An export or
        // a batch may have touched more than the design it started on.
        if editing { crate::files::kicad::watch::notify_dir(&self.hub, &root); }
        mark(result)
    }
}

/// Return the script's own output and expression value. Leave the potentially huge per-step
/// deltas on the MCP side. Surface a failed save separately from a failed program.
fn script_result(ok: bool, reply: &Value) -> Value {
    let blocks = reply["$content"].as_array();
    let text = blocks.and_then(|a| a.first()).and_then(|b| b["text"].as_str()).unwrap_or("");
    let result = serde_json::from_str::<Value>(text).unwrap_or_else(|_| json!(text));
    let mut lines = Vec::new();
    if let Some(output) = result["output"].as_str() { lines.push(output.to_owned()); }
    if !ok {
        let error = &result["error"];
        let detail = error["message"].as_str().or_else(|| error.as_str()).or_else(|| result.as_str().filter(|s| !s.is_empty()))
            .or_else(|| reply["error"].as_str()).unwrap_or("SolidCraft could not run the script.");
        lines.push(match error["line"].as_u64() {
            Some(line) => format!("Line {line}: {detail}"),
            None => detail.to_string(),
        });
    } else if !result["value"].is_null() { lines.push(result["value"].to_string()); }
    let bp = blocks.and_then(|a| a.get(1)).and_then(|b| b["text"].as_str())
        .and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_default();
    let unsaved = bp["backplane"]["design"]["unsaved"] == true;
    if unsaved {
        lines.push(format!("Not saved: {}", bp["backplane"]["not_saved"].as_str().unwrap_or("save the design in SolidCraft")));
    }
    // A read-only dry run reports rolled_back:false because it has nothing to undo.
    let refused = result["rollback_refused"].as_str();
    let rollback_failed = refused.is_some() || (result["rolled_back"] == false && result["commands"] != 0);
    if rollback_failed {
        lines.push(format!("Rollback failed. {}", refused.unwrap_or("Check the design before continuing.")));
    }
    json!({"success":ok && !unsaved && !rollback_failed, "saved":bp["backplane"]["saved"].is_string(),
        "output": lines.join("\n").chars().take(8192).collect::<String>()})
}

impl ToolSet for Cad {
    fn list(&self, _thread: &str) -> Vec<Value> { let mut v = self.defs.lock().unwrap().clone().unwrap_or_default(); v.extend(own_defs()); v }
    fn owns(&self, name: &str) -> bool { name.starts_with(h::PREFIX) }
    fn call<'a>(&'a self, thread: &'a str, name: &'a str, a: &'a Value) -> Fut<'a, (bool, Value)> { Box::pin(self.run(thread, name, a)) }
}

#[cfg(test)]
mod scan_tests {
    use super::*;

    #[test]
    fn scan_recognizes_empty_mech_mechanical_and_cad_dirs() {
        for folder in ["mech", "mechanical", "cad"] {
            let d = crate::plat::tmp::dir(&format!("solidcad-scan-{folder}"));
            std::fs::create_dir_all(d.join(folder)).unwrap();
            std::fs::write(d.join("board.kicad_pcb"), "(kicad_pcb)").unwrap();
            let (cad, mech, board) = scan(&d);
            assert!(!cad && mech && board, "folder {folder}/ should set mech=true alongside a board: ({cad}, {mech}, {board})");
            assert!(h::wanted(cad, mech, board, false), "solidcraft tools should be wanted when {folder}/ exists");
        }
    }
}
