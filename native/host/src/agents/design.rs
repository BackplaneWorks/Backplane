//! Hardware threads (docs/git.md, "Design files on main"): a thread in a project with KiCad files
//! works in the main checkout for its design files, which the hub commits straight to main as it
//! goes (each turn's end, each SaveDocument), and in its own worktree for code, which lands the
//! normal way. One writer per board or schematic: each has a named lock (locks.rs), gated on the
//! hub's KiCad and file writes, released at the turn's end, and freed from a holder that sits idle
//! or is gone (a crash). The setting `kicad.main.<thread>` = "on" marks a thread that works this way.
use super::{lockrec::Party, lines::{hub_id, s}, mcp::fail, now_s, Agents};
use crate::files::kicad::canonical as kc;
use serde_json::{json, Value};
use std::sync::Arc;

/// In the answer to an agent whose explicit save took the person's edits along.
const SAVED_PERSONS: &str = "The save also wrote the person's own unsaved edits in this document: tell them it is saved.";

/// Bound on synchronous post-save / turn-end `commit_design` so a stalled `repo_lock` or git command never hangs `SaveDocument` / `kicad_edit` for 300 s or delays releasing document locks.
pub const DESIGN_COMMIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Bound on acquiring a free document lock in `kicad_gate_take` so a stalled `work_lock` never silently hangs `kicad_edit`.
pub const LOCK_WAIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

fn ipc_description_query(a: &Value) -> Result<Option<&str>, &'static str> {
    if let Some(q) = a.get("describe") {
        if a.get("type").is_some() || a.get("message").is_some() {
            return Err("Use describe alone with optional path, separately from a command.");
        }
        return q.as_str().map(Some).ok_or("describe expects a type name or search string");
    }
    if matches!(a["type"].as_str(), Some("describe" | "help" | "capabilities")) {
        return match a["message"].get("query") {
            Some(q) => q.as_str().map(Some).ok_or("message.query expects a string"),
            None => Ok(Some("")),
        };
    }
    Ok(None)
}

/// (agents/world.rs `cwd` reads the same key by its text: a fold input reaches nothing outside its inputs)
pub fn main_key(th: &str) -> String { format!("kicad.main.{th}") }
/// The trailer key that names the thread a design commit came from (#1188): `git log --format='%(trailers:key=Backplane-Thread,valueonly)'`.
/// Before 0.16.1 the thread was only in the subject, `design: <title> (<thread>)`; nothing in the hub reads either back.
pub const THREAD_TRAILER: &str = "Backplane-Thread";
/// The body of a design commit (#1188), below the subject that says what changed: a line saying who recorded it and when, the thread's
/// title, `note` (a format upgrade, savegate.rs), then the trailers `Backplane-Thread: <id>` and `Backplane-Recorded: <why>`. `why`:
/// "turn" (a turn's end), "save" (a SaveDocument) or "bring-back".
pub fn design_body(th: &str, title: &str, why: &str, note: &str) -> String {
    let t: String = title.chars().take(72).collect();
    let when = match why { "turn" => "at the end of an agent's turn", "save" => "when an agent saved the document", "bring-back" => "bringing an older worktree's design back", _ => "" };
    let mut b = format!("Recorded by Backplane {when}{}", if t.is_empty() || t == "New thread" { ".".to_string() } else { format!(", in the thread \"{t}\".") });
    if !note.trim().is_empty() { b.push_str("\n\n"); b.push_str(note.trim()) }
    b.push_str(&format!("\n\n{THREAD_TRAILER}: {th}\nBackplane-Recorded: {why}"));
    b
}
/// Commands that rewrite a whole document: the one place a writer still needs the document's lock with a co-editing KiCad.
pub fn structural(ty: &str) -> bool {
    matches!(ty.rsplit('.').next().unwrap_or(ty), "ImportNetlist" | "UpdateBoardStackup" | "SetBoardEnabledLayers" | "UpdatePCBFromSchematic" | "UpdateSchematicFromPCB" | "Annotate" | "AnnotateSchematic" | "RevertDocument" | "CloseDocument" | "OpenDocument" | "ImportSpecctraSession")
}

/// The simulation runs agents started: "<project>|<run id>" -> the thread (kicad_call: StopSimulation is the starter's alone).
fn sim_runs() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> { static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> = std::sync::OnceLock::new(); M.get_or_init(Default::default) }
fn edit_message(mut v: Value) -> Value {
    let mut m = v.get_mut("message").map(Value::take).unwrap_or_default();
    for k in ["not_saved", "format_upgrade", "kicad_load_changes"] { if v[k].is_string() { if !m.is_object() { m = json!({}) } m[k] = v[k].clone() } }
    m
}

impl Agents {
    /// The thread works in the main checkout for design files.
    pub async fn on_main(&self, th: &str) -> bool { self.world().await.setting(&main_key(th)) == "on" }
    /// The main checkout of a thread's project ("" for none).
    async fn main_root(&self, th: &str) -> String {
        let w = self.world().await;
        let Some(t) = w.threads.get(th) else { return String::new() };
        let root = w.roots.get(&t.project).cloned().unwrap_or_default();
        if root.is_empty() { kc::main_of(&t.worktree) } else { kc::main_of(&root) }
    }
    async fn say(&self, th: &str, tone: &str, kind: &str, summary: String) {
        let now = now_s();
        self.commit_events(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("kd", now, self.seq_n()),"tone":tone,"kind":kind,"summary":summary,"at":now})]).await
    }

    /// One writer per document: a write to a board or schematic goes ahead only for the thread
    /// holding that document's lock; any other is told who holds it, as a queued locker is —
    /// nothing blocks. Answers the main checkout's path the request must use. Reads are free.
    pub async fn kicad_gate(&self, thread: &str, path: &str, ty: &str) -> Result<String, String> {
        let routed = kc::route(path);
        // (a simulation run changes no document: no lock, whoever holds the schematic's; what a kicad_sim call writes goes through its own commands)
        if crate::copy::on() || crate::files::kicad::ipc::is_read(ty) || crate::files::kicad::ipc::is_sim(ty) { return Ok(routed) }
        let doc = kc::doc_of(&routed);
        if doc.is_empty() || kc::split_worktree(&doc).is_some() { return Ok(routed) } // none (the IPC check names that), or an explicit experiment copy
        // A co-editing KiCad has the document open: agents and the person edit it live, together (docs/kicad-coedit.md); only
        // whole-document commands still take the lock (an annotation or a netlist import rewrites everything).
        // Code Mode plans against a snapshot. Take its named writer lock before
        // the second read even when individual live IPC edits can co-edit.
        if ty != "kicad_code" && crate::files::kicad::ipc::coedit_live(&routed) && !structural(ty) { return Ok(routed) }
        self.doc_gate(thread, &doc).await.map(|_| routed)
    }
    /// The gate for an agent's own tool call (`kicad_ipc`, `kicad_edit`): a write to a document nobody holds takes its lock for this
    /// thread on the spot, as `lock_acquire` would (released when its turn ends), instead of an error that only says to call it.
    /// A document another thread holds is refused as before: nothing blocks, nobody is queued without asking.
    pub async fn kicad_gate_take(self: &Arc<Self>, thread: &str, path: &str, ty: &str) -> Result<String, String> {
        self.kicad_gate_take_within(thread, path, ty, LOCK_WAIT_TIMEOUT).await
    }
    pub(crate) async fn kicad_gate_take_within(self: &Arc<Self>, thread: &str, path: &str, ty: &str, limit: std::time::Duration) -> Result<String, String> {
        match self.kicad_gate(thread, path, ty).await {
            Err(why) if why.starts_with("writes to") => {
                if self.take_doc_lock(thread, &kc::doc_of(&kc::route(path)), limit).await? { self.kicad_gate(thread, path, ty).await } else { Err(why) }
            }
            r => r,
        }
    }
    /// The free lock of `doc`, taken for this thread as `lock_acquire` would: whether it is held now.
    async fn take_doc_lock(self: &Arc<Self>, thread: &str, doc: &str, limit: std::time::Duration) -> Result<bool, String> {
        let name = kc::doc_lock(doc);
        match tokio::time::timeout(limit, self.tool_lock_acquire(thread, &json!({"name": name, "note": "editing"}))).await {
            Ok((ok, r)) => Ok(ok && r["held"] == true),
            Err(_) => {
                let secs = limit.as_secs_f64();
                let secs_str = if secs >= 1.0 && secs.fract() == 0.0 { format!("{} s", secs as u64) } else { format!("{secs:.2} s") };
                Err(format!("document lock wait timed out after {secs_str} while acquiring lock `{name}` for {doc}"))
            }
        }
    }
    /// `doc_gate` for a file an agent's own tool call writes (a stackup): a lock nobody holds is taken on the spot, as `kicad_gate_take` does.
    pub(crate) async fn doc_gate_take(self: &Arc<Self>, thread: &str, doc: &str) -> Result<(), String> {
        match self.doc_gate(thread, doc).await {
            Err(why) if why.starts_with("writes to") => if self.take_doc_lock(thread, doc, LOCK_WAIT_TIMEOUT).await? { self.doc_gate(thread, doc).await } else { Err(why) },
            r => r,
        }
    }
    /// One command of an agent's for the project's KiCad: the approval refusals, the document's gate, the command, and a save's commit
    /// to main. Ok is `kicad_ipc`'s answer ({type, message, ...}).
    pub async fn kicad_call(self: &Arc<Self>, thread: &str, path: &str, ty: &str, msg: Value) -> Result<Value, String> { self.kicad_call_on(thread, path, ty, msg, false).await }
    /// The same, `beside`: to the project's headless KiCad beside the editor's KiCad that could not open the document (kicad_edit's file
    /// edit, `embed::agent_open`).
    pub async fn kicad_call_on(self: &Arc<Self>, thread: &str, path: &str, ty: &str, msg: Value, beside: bool) -> Result<Value, String> {
        use crate::files::kicad::ipc;
        if let Some(why) = ipc::approval_refused(ty, &msg) { return Err(why) }
        // #1163, before the gate and any save: review mode refuses writes and writes/deletions are snapshotted to git first (snapguard.rs)
        self.kicad_write_guard(thread, &kc::doc_of(&kc::route(path)), ty, &msg).await?;
        let routed = self.kicad_gate_take(thread, path, ty).await?;
        // an agent stops only a run it started (the person stops any, in KiCad): the runs each thread started are kept by project and id
        let short = ty.rsplit('.').next().unwrap_or(""); let run_key = |id: &Value| format!("{}|{}", ipc::pro_of(&routed), id.as_str().map(String::from).unwrap_or_else(|| id.to_string()));
        if short == "StopSimulation" && sim_runs().lock().unwrap().get(&run_key(&msg["run_id"])).map(String::as_str) != Some(thread) {
            return Err("StopSimulation stops a run this thread started (its run_id, from RunSimulation): this one is not this thread's. The person stops any run in KiCad's Simulator".into()) }
        // a library write this KiCad would save broken (every way an agent sends one comes through here)
        let to = &routed;
        crate::files::kicad::libguard::refused(|ty, msg| async move {
            let v = if beside { ipc::kicad_ipc_beside(&self.hub, Some(thread), to, ty, msg).await? } else { ipc::kicad_ipc_in(&self.hub, Some(thread), to, ty, msg).await? };
            Ok(edit_message(v))
        }, ty, &msg).await?;
        let v = if beside { ipc::kicad_ipc_beside(&self.hub, Some(thread), &routed, ty, msg).await? } else { ipc::kicad_ipc_in(&self.hub, Some(thread), &routed, ty, msg).await? };
        if short == "RunSimulation" && !v["message"]["run_id"].is_null() { let mut m = sim_runs().lock().unwrap(); if m.len() > 512 { m.clear() } m.insert(run_key(&v["message"]["run_id"]), thread.to_string()); }
        // a saved document is committed straight to main
        if ty.rsplit('.').next() == Some("SaveDocument") && v["not_saved"].is_null() {
            crate::files::kicad::watch::notify_changed(&self.hub, &routed);
            self.design_record_note(thread, "save", v["format_upgrade"].as_str().unwrap_or("")).await }
        Ok(v)
    }
    /// The MCP tool `kicad_ipc`: a short or misplaced command name is completed (`GetItems`, `kiapi.board.commands.CreateItems`), `$doc` and
    /// `$project` in the message stand for the open document and its project, and a command that finds its document closed opens it and
    /// runs again, so none of the three costs the agent a request.
    pub async fn tool_kicad_ipc(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        use crate::files::kicad::{embed, ipc, kedit, kserve, proto};
        let path = a["path"].as_str().unwrap_or("");
        let requested = a["type"].as_str().unwrap_or("");
        let query = match ipc_description_query(a) {
            Ok(q) => q,
            Err(e) => return fail(e),
        };
        if query.is_none() && (!crate::plat::fs::is_abs(path) || requested.is_empty()) {
            return fail("Provide an absolute path and command type, or use {\"describe\":\"GetItems\"} to inspect the schema.");
        }
        if let Err(e) = ipc::known_pro(path).await { return fail(&e) }
        // Use the open editor's descriptor when present. Discovery never opens
        // a document, obtains a write lock, or starts a headless process.
        let gui = (!path.is_empty()).then(|| ipc::pro_of(&kc::route(path))).and_then(|p| embed::gui_route(&p));
        let (desc, version, caps, source) = if let Some(g) = gui {
            (g.desc, g.version, g.caps, "open editor")
        } else {
            let env = ipc::runtime(&self.hub).await;
            (kserve::desc(&env.root, &env.caps), env.version, env.caps, "selected runtime")
        };
        let schema = proto::load(&desc);
        if let Some(q) = query {
            let mut report = schema.describe(q);
            report["runtime"] = json!({"source":source,"version":version,"capabilities":caps});
            return (true, report);
        }
        let canonical = kedit::full_type(requested);
        let ty = match schema.raw_type(&canonical) {
            Ok(t) => t, Err(report) => return (false, report),
        };
        if let Some(msg) = a.get("message").filter(|v| !v.is_null()) {
            if let Err(report) = schema.check_raw(&ty, msg) { return (false, report) }
        }
        let short = ty.rsplit('.').next().unwrap_or("").to_string();
        let pro = ipc::pro_of(path); let key = format!("{pro}|{thread}");
        // Cover the gap between sending a raw BeginCommit and recording it below.
        let _opening = if short == "BeginCommit" {
            let sch = a["message"]["header"]["document"]["type"] == "DOCTYPE_SCHEMATIC" || path.ends_with(".kicad_sch");
            match kedit::Live::new(format!("{pro}|{}", if sch { "sch" } else { "pcb" })) {
                Ok(guard) => Some(guard), Err(e) => return fail(&e),
            }
        } else { None };
        let _presence = super::mcp::activity::begin(&self.hub, thread, "kicad_ipc", a, path,
            !short.starts_with("Get") && !short.starts_with("List")).await;
        let (ok, mut v) = self.tool_kicad_ipc_inner(thread, a, &ty).await;
        if !ok { return (ok, v) }
        // an agent's change in the person's open KiCad is saved by the hub when it lands (a commit, or an item write outside one), as
        // kicad_edit does: a crash never loses it (KiCad marks no document modified for an API commit, so it would neither autosave it nor
        // ask to save it). `save: false` keeps it unsaved for a batch of commits: the hub then counts it as unsaved (close, quit, the
        // closed-unexpectedly words) until a save
        if short == "BeginCommit" { open_commits().lock().unwrap().insert(key.clone()); }
        let in_commit = open_commits().lock().unwrap().contains(&key);
        if matches!(short.as_str(), "EndCommit" | "RevertDocument" | "CloseDocument") { open_commits().lock().unwrap().remove(&key); }
        let lands = (short == "EndCommit" && !a["message"].to_string().contains("CMA_DROP")) || (ipc::ITEM_WRITES.contains(&short.as_str()) && !in_commit);
        if lands && embed::gui_route(&pro).is_some() && v.is_object() {
            let persons = embed::unsaved_update(&pro, |u| u).person;
            if a["save"] == json!(false) { v["saved"] = json!(false); v["unsaved"] = json!("Not saved, as asked (save: false): the person's KiCad shows it, the file does not have it yet. Save it (SaveDocument, or a commit without save: false) before you end your turn."); return (true, v) }
            if persons && a["save"] != json!(true) {
                crate::files::kicad::coedit::set_waiting_unsaved(&pro, thread, path);
                v["saved"] = json!(false);
                v["unsaved"] = json!("Left unsaved because the person has unsaved edits in KiCad: your edit is live in the editor (in its own undo group), and the person's unsaved edits were not written to disk. Ask the person to save (or click Save & continue in the pane).");
                return (true, v)
            }
            let kind = if path.ends_with(".kicad_sch") { "DOCTYPE_SCHEMATIC" } else { "DOCTYPE_PCB" };
            match self.kicad_open(thread, path, kind).await {
                Ok(doc) => match self.kicad_call(thread, path, "kiapi.common.commands.SaveDocument", json!({"document": doc})).await {
                    Ok(s) => { v["saved"] = json!(ipc::doc_file(path, &pro)); if s["not_saved"].is_string() { v["save_note"] = s["not_saved"].clone() }
                        if persons { v["save_note"] = json!(SAVED_PERSONS) } }
                    Err(e) => { v["saved"] = json!(false); v["unsaved"] = json!(format!("The hub could not save it: {e}. It is in the person's KiCad but not on disk: say so.")) }
                },
                Err(e) => { v["saved"] = json!(false); v["unsaved"] = json!(format!("The hub could not save it: {e}")) }
            }
        }
        (true, v)
    }
    async fn tool_kicad_ipc_inner(self: &Arc<Self>, thread: &str, a: &Value, ty: &str) -> (bool, Value) {
        use crate::files::kicad::kedit;
        let path = a["path"].as_str().unwrap_or("");
        let mut msg = a.get("message").cloned().unwrap_or(json!({}));
        let doc_kind = if path.ends_with(".kicad_pcb") { "DOCTYPE_PCB" } else if path.ends_with(".kicad_sch") { "DOCTYPE_SCHEMATIC" } else { "" };
        let short = ty.rsplit('.').next().unwrap_or("").to_string();
        if !doc_kind.is_empty() && msg.to_string().contains("\"$") {
            let gui = crate::files::kicad::embed::gui_route(&crate::files::kicad::ipc::pro_of(path)).is_some();
            let doc = match self.kicad_call(thread, path, "kiapi.common.commands.GetOpenDocuments", json!({"type": doc_kind})).await {
                Ok(v) => v["message"]["documents"].as_array().and_then(|docs| match_open_document(docs, path, doc_kind)),
                Err(_) => None,
            };
            match doc { Some(d) => kedit::fill(&mut msg, &d),
                // the person's KiCad has the project but not this document: Backplane opens its editor there (never the person)
                None if gui => match crate::files::kicad::embed::gui_route(&crate::files::kicad::ipc::pro_of(path)) {
                    Some(g) => match crate::files::kicad::embed::agent_open(&g, path, crate::files::kicad::embed::AGENT_OPEN_WAIT, false).await {
                        Ok(Some(d)) => kedit::fill(&mut msg, &d), Ok(None) => return fail(&format!("{path} could not be opened")), Err(e) => return fail(&e) },
                    None => match self.kicad_open(thread, path, doc_kind).await { Ok(d) => kedit::fill(&mut msg, &d), Err(e) => return fail(&e) } },
                None => match self.kicad_open(thread, path, doc_kind).await { Ok(d) => kedit::fill(&mut msg, &d), Err(e) => return fail(&e) } }
        }
        match self.kicad_call(thread, path, ty, msg.clone()).await {
            Ok(v) => (true, v),
            // its document is not open in this KiCad yet: open it and ask again
            // (never in the person's own KiCad: what it has open is theirs to decide, and no frame is shown or raised for an agent)
            // a command about a project sent without one (GetNetClasses {}): the document's own project, and asked again
            Err(e) if (e.contains("a project name and path must be specified") || e.contains("the requested project  is not open")) && !doc_kind.is_empty() && crate::files::kicad::embed::gui_route(&crate::files::kicad::ipc::pro_of(path)).is_none() => {
                match self.kicad_open(thread, path, doc_kind).await { Ok(d) => { let mut m = msg; if !m.is_object() { m = json!({}) } m["project"] = d["project"].clone();
                        match self.kicad_call(thread, path, ty, m).await { Ok(v) => (true, v), Err(e) => fail(&e) } }
                    Err(_) => fail(&e) }
            }
            Err(e) if e.contains("no handler available for request") && !doc_kind.is_empty() && short != "OpenDocument"
                && crate::files::kicad::embed::gui_route(&crate::files::kicad::ipc::pro_of(path)).is_none() => {
                if let Err(e2) = self.kicad_open(thread, path, doc_kind).await { return fail(&format!("{e}; opening {path} failed: {e2}")) }
                match self.kicad_call(thread, path, ty, msg).await { Ok(v) => (true, v), Err(e) => fail(&e) }
            }
            Err(e) => fail(&e),
        }
    }
    /// The open document of `path`'s kind (its specifier), opened if it is not.
    async fn kicad_open(self: &Arc<Self>, thread: &str, path: &str, kind: &str) -> Result<Value, String> {
        if let Ok(v) = self.kicad_call(thread, path, "kiapi.common.commands.GetOpenDocuments", json!({"type": kind})).await {
            if let Some(d) = v["message"]["documents"].as_array().and_then(|docs| match_open_document(docs, path, kind)) {
                return Ok(d);
            }
        }
        let doc = self.kicad_call(thread, path, "kiapi.common.commands.OpenDocument", json!({"type": kind, "path": path})).await?["message"]["document"].clone();
        match_open_document(std::slice::from_ref(&doc), path, kind)
            .ok_or_else(|| format!("OpenDocument for {path} returned a different document ({})", doc["board_filename"].as_str().unwrap_or("unnamed")))
    }
    /// The MCP tool `kicad_edit` (kicad/kedit.rs): a whole edit in one call, each of its commands through [`Self::kicad_call`].
    pub async fn tool_kicad_edit(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        use crate::files::kicad::kedit;
        // `file`: the KiCad that has the project could not open the document, so this edit goes to the file through the headless KiCad
        // beside it (`started`: this edit started that KiCad, retired after)
        struct Via<'a> { ag: &'a Arc<Agents>, thread: &'a str, path: &'a str, person: std::sync::Mutex<Value>, caps: Vec<String>, rt_root: String, rt_version: String, file: std::sync::atomic::AtomicBool, started: std::sync::atomic::AtomicBool }
        impl kedit::Call for Via<'_> {
            fn call<'b>(&'b self, ty: &'b str, msg: Value) -> kedit::Fut<'b> { Box::pin(async move {
                use std::sync::atomic::Ordering::SeqCst;
                use crate::files::kicad::{embed, ipc};
                // the person's KiCad has the project but not this document: Backplane opens its editor there and waits for it (never the
                // person); when it cannot, the edit goes to the file, unless that KiCad holds unsaved edits it would lose (embed::agent_open)
                if ty.ends_with(".OpenDocument") && !self.file.load(SeqCst) {
                    let pro = ipc::pro_of(self.path);
                    if let Some(g) = embed::gui_route(&pro) {
                        match embed::agent_open(&g, self.path, embed::AGENT_OPEN_WAIT, true).await? {
                            Some(doc) => return Ok(json!({"document": doc})),
                            None => { self.started.store(!ipc::headless_active(&pro).await, SeqCst); self.file.store(true, SeqCst); }
                        }
                    }
                }
                let v = self.ag.kicad_call_on(self.thread, self.path, ty, msg, self.file.load(SeqCst)).await?;
                if !v["person"].is_null() { *self.person.lock().unwrap() = v["person"].clone() }
                Ok(edit_message(v))
            }) }
            fn caps(&self) -> Vec<String> { self.caps.clone() }
            fn served(&self) -> Option<&'static str> { crate::files::kicad::ipc::SERVED.try_with(|s| s.borrow().last()).ok().flatten() }
            fn sheet_texts(&self) -> Option<Vec<String>> {
                if !self.path.ends_with(".kicad_sch") { return None }
                fn walk(d: &std::path::Path, depth: u32, out: &mut Vec<String>) {
                    for e in std::fs::read_dir(d).into_iter().flatten().flatten() { let p = e.path();
                        if p.is_dir() { if depth < 3 && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.') || n.to_string_lossy().ends_with("-backups")) && !crate::plat::tcc_protected_dir(&p) { walk(&p, depth + 1, out) } }
                        else if p.extension().is_some_and(|x| x == "kicad_sch") { if let Ok(t) = std::fs::read_to_string(&p) { out.push(t) } } }
                }
                let mut out = vec![]; walk(std::path::Path::new(&kc::route(self.path)).parent()?, 0, &mut out); Some(out)
            }
            fn nets<'b>(&'b self) -> kedit::Fut<'b> { Box::pin(async move { Ok(crate::files::kicad::checkrun::netlist_of(&self.ag.hub, &kc::route(self.path)).await.unwrap_or(Value::Null)) }) }
            fn export_netlist<'b>(&'b self, sch_path: &'b str) -> kedit::Fut<'b> { Box::pin(async move {
                let routed = kc::route(sch_path);
                crate::files::kicad::checkrun::export_netlist(&self.ag.hub, &routed).await.map(|p| json!(p))
            }) }
            fn check<'b>(&'b self) -> kedit::Fut<'b> { Box::pin(async move { Ok(crate::files::kicad::checkrun::report_after(&self.ag.hub, &kc::route(self.path)).await.unwrap_or(Value::Null)) }) }
            fn check_before<'b>(&'b self) -> kedit::Fut<'b> { Box::pin(async move { Ok(crate::files::kicad::checkrun::report_of_cached(&self.ag.hub, &kc::route(self.path)).await.unwrap_or(Value::Null)) }) }
            // (a link that points nowhere counts as there: KiCad would write through it)
            fn exists(&self, path: &str) -> Option<bool> { Some(std::path::Path::new(&kc::route(path)).symlink_metadata().is_ok()) }
            fn routed(&self, path: &str) -> String { kc::route(path) }
            fn make_dir(&self, dir: &str) { let _ = std::fs::create_dir_all(kc::route(dir)); }
            fn kicad_runtime(&self) -> (String, String) { (self.rt_root.clone(), self.rt_version.clone()) }
            fn raw_commit_open(&self) -> bool { raw_commit_open(&crate::files::kicad::ipc::pro_of(self.path)) }
            // a stackup for a KiCad that cannot write one: the saved board's own text (kedit/stackup.rs), held to what any write of the
            // board's file is (the review's refusal and the turn's snapshot, the document's lock, the person's unsaved edits)
            fn stackup_file<'b>(&'b self, args: Vec<Value>) -> kedit::Fut<'b> { Box::pin(async move {
                let routed = kc::route(self.path);
                self.ag.write_guard(self.thread, self.path).await?;
                // the gate of the file as asked and of the file written (a worktree's alias is main's board: the same project, the same lock)
                self.ag.doc_gate_take(self.thread, self.path).await?;
                if routed != self.path { self.ag.doc_gate_take(self.thread, &routed).await? }
                let (results, changed) = tokio::task::spawn_blocking(move || kedit::stackup::run_file(&routed, &args.iter().collect::<Vec<_>>())).await.map_err(|e| e.to_string())??;
                Ok(json!({"results": results, "changed": changed}))
            }) }
        }
        let path = a["path"].as_str().unwrap_or("");
        // what kicad_edit can do (kedit/describe.rs), asked on its own: no path, no lock, no KiCad; with a path, the ops of that kind of document
        if kedit::describe::only_describes(&a["ops"]) && (a["create"].is_null() || a["create"] == json!(false)) {
            let board = if path.ends_with(".kicad_pcb") { Some(true) } else if path.ends_with(".kicad_sch") { Some(false) } else { None };
            let caps = crate::files::kicad::ipc::runtime(&self.hub).await.caps;
            return kedit::describe::run_offline(a["ops"].as_array().map(Vec::as_slice).unwrap_or(&[]), board, Some(&caps), kedit::EXTRA);
        }
        // another tool's design (JLC EDA / EasyEDA, ...) brought into a new project by KiCad's own importers (kicad/kimport.rs)
        if !a["import"].is_null() { return self.kicad_import(thread, path, a).await }
        if !crate::plat::fs::is_abs(path) { return fail("path must be the absolute path of the board (.kicad_pcb) or schematic (.kicad_sch) to edit. What kicad_edit can do needs no path: {ops: [{describe: true}]}") }
        if let Err(e) = crate::files::kicad::ipc::known_pro(path).await { return fail(&e) }
        let creating = !a["create"].is_null() && a["create"] != json!(false);
        // schematic capture (kicad/sch_tool.rs): pins, localsym, plan_check, audit, nets and render are answered without KiCad;
        // plan_apply becomes the ordinary ops that draw the plan, in this call's one commit
        use crate::files::kicad::sch_tool;
        let all_ops: Vec<Value> = a["ops"].as_array().cloned().unwrap_or_default();
        // Structured library inspection/search (P1-7): pure read-only, answered offline when sent on its own
        if !all_ops.is_empty() && !creating && all_ops.iter().all(crate::files::kicad::klib::is_lib_op) {
            let routed = kc::route(path);
            return crate::files::kicad::klib::run_offline(&self.hub, &routed, &all_ops).await;
        }
        let offline = all_ops.iter().filter(|o| sch_tool::offline_verb(o).is_some()).count();
        if offline > 0 {
            if offline != all_ops.len() || creating { return fail("pins, localsym, plan_check, audit, nets and render are answered without opening the document: send them in a call of their own, with no other ops and no create") }
            let routed = kc::route(path);
            if all_ops.iter().any(|o| sch_tool::offline_verb(o) == Some("localsym")) {
                let lib = std::path::Path::new(&routed).with_file_name("sym-lib-table").to_string_lossy().into_owned();
                if let Err(e) = self.write_guard(thread, &lib).await { return fail(&e) }
            }
            return sch_tool::offline(&self.hub, &routed, &all_ops).await
        }
        let apply_plan = sch_tool::has_plan_apply(&a["ops"]);
        let requested = kc::route(path);
        let (document, sheet) = if !creating && path.ends_with(".kicad_sch") && std::path::Path::new(&requested).is_file() {
            let target = requested.clone();
            let Some(boundary) = crate::files::kicad::ipc::sheet_boundary(&self.hub, &target).await else {
                return fail("Schematic is outside the projects this hub knows")
            };
            match tokio::task::spawn_blocking(move || sch_tool::schematic_target(&target, apply_plan, &boundary)).await {
                Ok(Ok(t)) => t, Ok(Err(e)) => return fail(&e), Err(e) => return fail(&e.to_string()),
            }
        } else { (requested.clone(), "/".to_string()) };
        let expanded;
        let a = if apply_plan {
            let requested = requested.clone();
            let (root, a2, doc) = (crate::files::kicad::ipc::runtime(&self.hub).await.root, a.clone(), document.clone());
            match tokio::task::spawn_blocking(move || {
                let libs = sch_tool::libs_for(&doc, &root);
                let existing = if creating { None } else { Some(std::fs::read(&requested).map_err(|e| json!({"error": format!("Cannot read sheet {requested}: {e}")}))?) };
                sch_tool::expand(&a2, &libs, existing.as_deref(), &sheet)
            }).await {
                Ok(Ok(v)) => { expanded = v; &expanded }
                Ok(Err(e)) => return (false, e),
                Err(e) => return fail(&e.to_string()),
            }
        } else if document != requested && a["ops"].is_array() {
            let mut v = a.clone(); sch_tool::drawn_on(&mut v["ops"], &sheet); expanded = v; &expanded
        } else { a };
        let path = if !creating && path.ends_with(".kicad_sch") { document.as_str() } else { path };
        let no_ops = a["ops"].as_array().map_or(a["ops"].is_null(), |o| o.is_empty());
        // a new file is planned before anything else is asked: a path that exists, a second project in a folder or a bad setting is refused here
        if creating { if let Err(e) = self.kicad_create_plan(thread, path, &a["create"]).await { return fail(&e) } }
        // (a `close` of a document that is not there is answered as already closed, kedit.rs)
        else if (path.ends_with(".kicad_sch") || path.ends_with(".kicad_pcb")) && !a["ops"].as_array().is_some_and(|o| !o.is_empty() && o.iter().all(|x| x.get("close").is_some())) && !std::path::Path::new(&kc::route(path)).exists() && crate::files::kicad::embed::gui_route(&crate::files::kicad::ipc::pro_of(path)).is_none() {
            return fail(&kedit::missing(path, &crate::files::kicad::ipc::pro_of(path)))
        }
        // what an agent may never send is refused before anything is opened or locked
        for op in a["ops"].as_array().into_iter().flatten() {
            if let Some(why) = crate::files::kicad::ipc::approval_refused(&kedit::full_type(op["ipc"]["type"].as_str().unwrap_or("")), &op["ipc"]["message"]) { return fail(&why) }
        }
        // P1-6: pure local schema/op-shape validation runs across the entire ops array BEFORE
        // `kicad_create` writes any new files to disk or any KiCad IPC command is sent.
        if !a["ops"].is_null() && !a["ops"].is_array() {
            return fail("ops must be a list of edits");
        }
        if !no_ops && (path.ends_with(".kicad_pcb") || path.ends_with(".kicad_sch")) {
            if let Some(ops) = a["ops"].as_array() {
                if let Err(e) = kedit::batch::validate_ops(ops, path.ends_with(".kicad_pcb"), path) {
                    return fail(&e);
                }
            }
        }
        // the person is at work in this KiCad: a change waits for the agent to have seen what they are doing, as after a kicad_ipc read's `person`
        let pro_for_gate = crate::files::kicad::ipc::pro_of(path);
        let person_dirty = crate::files::kicad::embed::unsaved_update(&pro_for_gate, |u| u).person;
        if kedit::writes(&a["ops"]) && a["person_seen"].as_bool() != Some(true) {
            if let Some(p) = crate::files::kicad::coedit::person_now(&pro_for_gate) {
                if person_dirty { crate::files::kicad::coedit::set_waiting_unsaved(&pro_for_gate, thread, path); }
                return (false, json!({"error": kedit::person_first(&p), "person": p}))
            }
        }
        // If the person still has unsaved edits in KiCad and the agent explicitly proceeded with person_seen: true
        // without explicitly requesting save: true, apply the edit live in KiCad's buffer (in its own actor undo group)
        // WITHOUT silently saving/committing the person's unsaved edits to disk.
        let mut a_owned = a.clone();
        let deferred_save_for_dirty = kedit::writes(&a["ops"])
            && person_dirty
            && a["save"].is_null()
            && crate::files::kicad::embed::gui_route(&pro_for_gate).is_some();
        if deferred_save_for_dirty {
            if let Some(o) = a_owned.as_object_mut() { o.insert("save".into(), json!(false)); }
        }
        let a = &a_owned;
        // the new file (and its project file, in a folder that has none), written before KiCad is asked to open it
        let _presence = super::mcp::activity::begin(&self.hub, thread, "kicad_edit", a, &requested,
            creating || kedit::writes(&a["ops"])).await;
        let created: Vec<String> = if creating { match self.kicad_create(thread, path, &a["create"]).await { Ok(c) => c, Err(e) => return fail(&e) } } else { vec![] };
        let names = |c: &[String]| c.iter().map(|p| p.rsplit('/').next().unwrap_or(p).to_string()).collect::<Vec<_>>();
        if creating && no_ops {
            // new files alone: committed to main as a save is, and shown
            self.design_record_note(thread, "save", "").await;
            let mut v = json!({"created": created, "results": [], "next": "The files are new and empty: send the ops for this path without create."});
            if a["show"].as_bool().unwrap_or(true) && self.viewer_show(thread, path, "", false, false).await.1["shown"].is_string() { v["shown"] = json!(true) }
            return (true, v)
        }
        let rt = crate::files::kicad::ipc::runtime(&self.hub).await;
        let via = Via { ag: self, thread, path, person: std::sync::Mutex::new(Value::Null), caps: rt.caps, rt_root: rt.root, rt_version: rt.version, file: false.into(), started: false.into() };
        let spill_dir = std::path::PathBuf::from(&self.hub.cfg.home).join("cache").join("kicad-edit");
        // which KiCad served this call's requests, counted as they are sent (ipc::SERVED, this call's own)
        use crate::files::kicad::ipc::{Served, SERVED};
        let (r, served) = SERVED.scope(std::cell::RefCell::new(Served::default()), async {
            let r = kedit::run_with_timeouts_err(&via, path, a, kedit::Timeouts::from_env(), Some(&spill_dir)).await;
            (r, SERVED.with(|s| s.borrow().word()))
        }).await;
        if kedit::writes(&a["ops"]) {
            crate::files::kicad::coedit::hub_command(&crate::files::kicad::ipc::pro_of(path));
            if deferred_save_for_dirty {
                crate::files::kicad::coedit::set_waiting_unsaved(&pro_for_gate, thread, path);
            }
            crate::files::kicad::watch::notify_changed(&self.hub, path);
            crate::net::farwatch::notify_changed(&self.hub.cfg.home);
        }
        let filed = via.file.load(std::sync::atomic::Ordering::SeqCst);
        // the headless KiCad this edit started beside the editor's is retired: no second KiCad keeps the project's locks
        if filed && via.started.load(std::sync::atomic::Ordering::SeqCst) { crate::files::kicad::ipc::retire(&crate::files::kicad::ipc::pro_of(path)).await; }
        let served = json!(served);
        match r {
            Ok(mut v) => { v["served_by"] = served;
                if deferred_save_for_dirty {
                    v["saved"] = json!(false);
                    v["unsaved"] = json!("Left unsaved because the person has unsaved edits in KiCad: your edit is live in the editor (in its own undo group), and the person's unsaved edits were not written to disk. Ask the person to save (or click Save & continue in the pane).");
                }
                // `save: true` over the person's unsaved edits writes them too, and the agent has to say so
                if person_dirty && !filed && a["save"] == json!(true) && v["saved"].is_string() && v["save_note"].is_null() && crate::files::kicad::embed::gui_route(&pro_for_gate).is_some() { v["save_note"] = json!(SAVED_PERSONS) }
                if filed { v["file_edit"] = json!("The KiCad that has this project could not open this document, so the edit was made in the file (and saved there); that KiCad shows it when it opens the document. Nobody needs to open anything."); }
                if !created.is_empty() { v["created"] = json!(created) }
                let p = via.person.lock().unwrap().clone(); if !p.is_null() { v["person"] = p }
                // a saved edit is shown: the person's viewer turns to the document, as `viewer_show` after the save would have it (show: false leaves it)
                // (a thread whose person turned Follow agent on is brought to the edit's place even when `show` is false: kicad/follow.rs)
                let followed = v["saved"].as_str() == Some(path) && crate::files::kicad::follow::following(thread) && {
                    let cwd = self.world().await.cwd(thread);
                    let sch = tokio::task::spawn_blocking(move || crate::files::kicad::project::read(&kc::design_root(&cwd)).sch).await.unwrap_or_default();
                    crate::files::kicad::follow::record(thread, path, &sch, &v).is_some() };
                // the thread's page holds the embedded KiCad: the edit never switches the frame the person's KiCad shows (Follow on or off; an
                // agent's own viewer_show still does); Follow brings KiCad's view to it in the frame on show (kicad/follow.rs `pane`)
                let in_pane = v["saved"].as_str() == Some(path) && crate::files::kicad::follow::in_pane(thread, path);
                if followed && in_pane {
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), crate::files::kicad::follow::pane(&self.hub, thread, path)).await;
                    self.hub.bump_views();
                }
                if crate::files::kicad::follow::tool_shows(v["saved"].as_str() == Some(path), in_pane, followed || a["show"].as_bool().unwrap_or(true)) { if self.viewer_show(thread, path, "", false, false).await.1["shown"].is_string() { v["shown"] = json!(true) } }
                kedit::cap_response(&mut v, kedit::RESPONSE_MAX_CHARS, Some(&spill_dir));
                (true, v)
            }
            // the new files stay (KiCad may have them open): the next call edits them, and must not ask for them again
            Err(e) if !created.is_empty() => { self.design_record_note(thread, "save", "").await;
                let suffix = if e.replay_unsafe || e.split.is_some() {
                    "omit create on subsequent edits."
                } else {
                    "send the ops again without create."
                };
                let mut out = json!({"error": format!("{} This call created {} ({} there now, with nothing the ops did not save): {suffix}", e.message, names(&created).join(" and "), if created.len() == 1 { "it is" } else { "they are" }), "created": created, "served_by": served});
                e.attach_to_json(&mut out);
                (false, out) }
            Err(e) => {
                let mut out = json!({"error": e.message, "served_by": served});
                e.attach_to_json(&mut out);
                (false, out)
            }
        }
    }
    /// `kicad_edit {path, import}`: the design file `import` names (a JLC EDA / EasyEDA Std or Pro project or export, a zip of one, or
    /// another tool's design) made a new KiCad project at `path` by `kicad-cli import` (kicad/kimport.rs), never over anything there; then
    /// committed to main as a save is, checked (ERC and DRC counts) and shown.
    async fn kicad_import(self: &Arc<Self>, thread: &str, path: &str, a: &Value) -> (bool, Value) {
        use crate::files::kicad::kimport;
        let Some(src) = a["import"].as_str().map(str::to_string) else { return fail("import is the absolute path of the file to bring in: a JLC EDA / EasyEDA .epro, .epro2, .json export or .zip (or another tool's design KiCad imports)") };
        if !a["create"].is_null() && a["create"] != json!(false) { return fail("import makes the new project itself: send it without create") }
        if a["ops"].as_array().is_some_and(|o| !o.is_empty()) { return fail("import runs alone: once it answers, send the ops for the imported board or schematic in a call of their own") }
        if !crate::plat::fs::is_abs(path) { return fail("path is the absolute path of the new project's .kicad_pro, e.g. \"<root>/boards/<name>/<name>.kicad_pro\"") }
        if crate::copy::on() { return fail("this hub runs on a copy of a real log and writes no design files: nothing was imported") }
        let routed = kc::route(path);
        let cwd = self.world().await.cwd(thread);
        let root = if cwd.is_empty() { String::new() } else { match crate::files::reach::design_root(&cwd).await { Ok(r) => r, Err(s) => return fail(&s.to_string()) } };
        let (r2, s2) = (routed.clone(), src.clone());
        let plan = match tokio::task::spawn_blocking(move || {
            let dir = std::path::Path::new(&r2).parent().and_then(kimport::dir_state);
            let p = kimport::plan(&r2, &s2, std::path::Path::new(&s2).is_file(), dir)?;
            if !root.is_empty() { crate::files::fm::check_win_under(std::path::Path::new(&root), &r2)? }
            Ok::<_, String>(p)
        }).await { Ok(Ok(p)) => p, Ok(Err(e)) => return fail(&e), Err(e) => return fail(&e.to_string()) };
        let pro = format!("{}/{}.kicad_pro", plan.dir.to_string_lossy(), plan.stem);
        if let Err(e) = self.write_guard(thread, &pro).await { return fail(&e) }
        let rt = crate::files::kicad::ipc::runtime(&self.hub).await;
        let mut v = match kimport::run(&rt.cli, &plan).await { Ok(v) => v,
            // a file that is not a JLC EDA / EasyEDA design by its name and head is said so: the person may have attached something else
            Err(e) if !kimport::importable(&src) => return fail(&format!("{e} ({} does not look like a JLC EDA / EasyEDA project or export either; KiCad's importers read the formats `kicad-cli import --help` lists)", src.rsplit(['/', '\\']).next().unwrap_or(&src))),
            Err(e) => return fail(&e) };
        self.design_record_note(thread, "save", &format!("Imported from {}", src.rsplit(['/', '\\']).next().unwrap_or(&src))).await;
        crate::net::farwatch::notify_changed(&self.hub.cfg.home);
        // KiCad's own check of what came in: it loads, and how much it says (an import keeps the source's rules, not KiCad's)
        if a["check"].as_bool().unwrap_or(true) {
            for (k, doc) in [("erc", v["schematic"].as_str().map(str::to_string)), ("drc", v["board"].as_str().map(str::to_string))] {
                let Some(doc) = doc else { continue };
                if let Some(why) = crate::files::kicad::checkrun::refused(&self.hub, &doc).await { v[k] = json!(why); continue }
                v[k] = match crate::files::kicad::checkrun::report_of(&self.hub, &doc).await { Some(r) => kimport::check_counts(&r), None => json!("not run (no kicad-cli, or it took longer than 90 s)") };
            }
        }
        let shown = v["schematic"].as_str().or(v["board"].as_str()).map(str::to_string);
        if let Some(s) = shown { if a["show"].as_bool().unwrap_or(true) && self.viewer_show(thread, &s, "", false, false).await.1["shown"].is_string() { v["shown"] = json!(s) } }
        v["next"] = json!("Edit the imported board or schematic with kicad_edit {path, ops} (without import). The importer keeps the source's footprints and symbols in the project's own libraries beside them.");
        (true, v)
    }
    /// What `kicad_edit`'s `create` would write for `path` (kicad/knew.rs): the new board or root schematic, and the project file when its
    /// folder has none. Refused, with nothing written: a path that exists, a second project in a folder, a setting KiCad has no such value for.
    async fn kicad_create_plan(&self, thread: &str, path: &str, opts: &Value) -> Result<Vec<(String, String)>, String> {
        use crate::files::kicad::knew;
        let (routed, opts) = (kc::route(path), opts.clone());
        let cwd = self.world().await.cwd(thread);
        let root = if cwd.is_empty() { String::new() } else { crate::files::reach::design_root(&cwd).await? };
        tokio::task::spawn_blocking(move || { let p = std::path::Path::new(&routed);
            let exists = p.symlink_metadata().is_ok_and(|m| m.is_file() || m.is_dir() || m.file_type().is_symlink());
            let planned = knew::plan(&routed, &opts, exists, &p.parent().map(knew::pros_in).unwrap_or_default())?;
            if !exists && !root.is_empty() {
                crate::files::fm::check_win_under(std::path::Path::new(&root), &routed)?;
            }
            Ok(planned) }).await.map_err(|e| e.to_string())?
    }
    /// `kicad_edit`'s `create`: the planned files written, each only if it is not there (`knew::write_new`), under what any write of the
    /// thread to a design file is held to: never on a copy hub, never in a review, the turn's snapshot first, the document's lock taken.
    async fn kicad_create(self: &Arc<Self>, thread: &str, path: &str, opts: &Value) -> Result<Vec<String>, String> {
        if crate::copy::on() { return Err("this hub runs on a copy of a real log and writes no design files: nothing was created".into()) }
        let files = self.kicad_create_plan(thread, path, opts).await?;
        let routed = kc::route(path);
        self.write_guard(thread, &routed).await?;
        self.kicad_gate_take(thread, path, "kiapi.common.commands.SaveDocument").await?;
        tokio::task::spawn_blocking(move || crate::files::kicad::knew::write_new(&files)).await.map_err(|e| e.to_string())?
    }
    /// The MCP tool `viewer_show`: the person's viewer shows `path` (a canonical board named by its worktree twin shows main's live copy).
    /// `wait`: the answer carries what the viewer then shows (kind, source, part, sheet, layer, selection) as the client reports it; a client
    /// that does not answer in 2 s leaves the last report, marked. Without it the viewer is told and nothing is waited for.
    /// `explicit`: the agent's own viewer_show (the MCP tool), the one call that may bring the embedded pane to the shown file's frame
    /// (issue 1355); a tool's own show after a save (kicad_edit, kicad_sim) never does.
    pub async fn viewer_show(self: &Arc<Self>, thread: &str, path: &str, kind: &str, wait: bool, explicit: bool) -> (bool, Value) { self.viewer_show_as(thread, path, kind, wait, explicit, false).await }
    /// `asked`: the person asked to see it. Else the show is the agent's own, and gives way to a model on show (`viewer::show_waits`): the
    /// answer then has `opened: false` and no `shown`.
    pub async fn viewer_show_as(self: &Arc<Self>, thread: &str, path: &str, kind: &str, wait: bool, explicit: bool, asked: bool) -> (bool, Value) {
        let shown = kc::route(path);
        let cwd = self.world().await.cwd(thread); let roots = match crate::files::reach::design_root(&cwd).await { Ok(r) => [r, cwd], Err(s) => return fail(&s.to_string()) };
        if let Some(why) = crate::present::viewer::show_refusal(kind, &shown, &roots) { return fail(&why) }
        // If SolidCraft is already showing this exact CAD file and the file changed on disk,
        // reload it before replying so `viewer_show` never leaves stale geometry in the live CAD pane.
        let mut sc_reload_note: Option<String> = None;
        if crate::solidcraft::is_cad(&shown) && !roots[0].is_empty() {
            let abs = if crate::plat::fs::is_abs(&shown) {
                shown.clone()
            } else {
                std::path::Path::new(&roots[0]).join(&shown).to_string_lossy().into_owned()
            };
            if let Err(why) = crate::solidcraft::embed::refresh_if_changed(&self.hub, &roots[0], &abs).await {
                sc_reload_note = Some(why);
            }
        }
        // the window holding the project's embedded KiCad shows another frame (the person's strip tab): its pane is brought to this one,
        // unless KiCad is busy, which the answer says (issue 1355; a kicad_edit's own push never comes here while the page holds KiCad)
        let (before, now) = crate::files::kicad::watch::viewer_state(thread);
        if !asked && !(self.hub.clients().is_empty() && self.hub.far_machines().is_empty()) { if let Some(on) = crate::present::viewer::show_waits(kind, &shown, &roots[0], &now) {
            return (true, json!({"opened": false, "available": shown, "on_screen": on,
                "next": "The person is looking at something else, so their view was left as it is. The file is listed in the viewer. Tell them it is ready. Only when they asked to see it now, call again with asked: true."}))
        } }
        let (frame, busy) = if explicit { crate::files::kicad::follow::bring_frame(thread, &shown).await } else { (None, String::new()) };
        // the push carries what is asked (kind and the whole source path) and a token the desktop answers with (`view-show`), so the hub applies nothing by guesswork
        let mut push = crate::present::viewer::show_push(thread, kind, &shown, asked);
        let token = push["token"].as_str().unwrap_or("").to_string();
        if let Some(f) = frame { push["frame"] = json!(f) }
        // a window has a connection from before it opens its first page: with none at all nobody here got the push. The owner's windows on linked
        // machines get it below and report back over the link (`viewer.state`), so a machine it goes to is waited for like a window here
        let nobody = self.hub.clients().is_empty() && self.hub.far_machines().is_empty();
        self.hub.push_all(&push);
        // (the owner's windows on other machines show it too)
        { let (hub, ann) = (self.hub.clone(), json!({"thread":thread,"path":shown.clone(),"kind":kind,"asked":asked})); tokio::spawn(async move { hub.far_announce("viewer.show", &ann).await }); }
        // a CAD file: what it is (assembly, sub-assembly, part, export, build output, broken), from the project's catalog (solidcraft/catalog.rs)
        let about = |r: String, p: String| async move { if crate::solidcraft::is_cad(&p) { tokio::task::spawn_blocking(move || crate::solidcraft::catalog::describe(&r, &p)).await.ok().flatten() } else { None } };
        let note = |mut v: Value, file: Option<Value>| {
            if !busy.is_empty() { v["kicad"] = json!(busy) }
            if let Some(ref why) = sc_reload_note { v["solidcraft_reload_skipped"] = json!(why) }
            if let Some(f) = file { v["file"] = f }
            v
        };
        if !wait { let f = about(roots[0].clone(), shown.clone()).await; return (true, note(json!({"shown":shown}), f)) }
        // settled: the picture the client reports is, now or when it reports, exactly the page and source asked (already showing counts), in the frame
        // brought; a show the hub refused (a KiCad dialog is open) answers with its reason instead of waiting out the time
        let root = roots[0].clone();
        let defaults = { let r = root.clone(); tokio::task::spawn_blocking(move || {
            let f = crate::files::kicad::project::read(&r);
            let set = crate::files::kicad::gerber::default_set(std::path::Path::new(&r)).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            crate::present::viewer::ShowDefaults { root: r.clone(), pcb: f.pcb, sch: f.sch, set }
        }).await.unwrap_or_default() };
        let want = crate::present::viewer::show_want(kind, &shown, &root, &defaults);
        // settled: the report is the one of a session that applied this token (`view-show` answered, and no refusal) and it shows exactly the page and source asked
        // (already showing counts). A client that did not advertise the new report (`report` < 2: an older desktop answers plain `view`, never a token) is read
        // back as on main: a newer report, in the frame brought.
        let on_frame = |s: &(u64, u64, Value)| frame.map_or(true, |f| s.2["kicadFrame"] == f);
        let settled = |s: &(u64, u64, Value)| {
            if !on_frame(s) { return false }
            if s.2["report"].as_u64().unwrap_or(0) < 2 { return s.0 > before }
            // (the counter, the reporting client and its picture are one snapshot: never A's picture with B's acknowledgement)
            crate::present::viewer::show_applied_by(&token, s.1) && crate::present::viewer::show_settled_with(&want, &s.2, &defaults, crate::present::viewer::show_resolved(&token, s.1).as_ref())
        };
        let mut now = crate::files::kicad::watch::viewer_snapshot(thread);
        for _ in 0..60 {
            // a refusal any session recorded is part of the answer whatever else was seen: the agent is told why
            if let Some(why) = crate::present::viewer::show_refusal_of(&token) { return (false, json!({"error": why, "shown": shown, "viewer": now.2, "settled": settled(&now)})) }
            if settled(&now) || (nobody && self.hub.clients().is_empty()) { break }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await; now = crate::files::kicad::watch::viewer_snapshot(thread);
        }
        if let Some(why) = crate::present::viewer::show_refusal_of(&token) { return (false, json!({"error": why, "shown": shown, "viewer": now.2, "settled": settled(&now)})) }
        let ok = settled(&now);
        let f = about(roots[0].clone(), shown.clone()).await;
        (true, note(json!({"shown":shown,"viewer":now.2,"settled":ok}), f))
    }
    /// Resolve a `viewer_render` / `viewer_show {render: true}` target, compiling tscircuit sources
    /// to cached KiCad/GLB artifacts before passing them to `vrender`.
    async fn resolve_render_target(self: &Arc<Self>, thread: &str, path: &str, a: &Value) -> Result<(String, Value), String> {
        let mut args = a.clone();
        if crate::files::kicad::tscircuit::is_source(path) {
            let root = self.world().await.cwd(thread);
            let raw_kind = a.get("kind").and_then(Value::as_str).unwrap_or("").trim();
            let (kind, render_kind) = match raw_kind.to_ascii_lowercase().as_str() {
                "" | "board" | "pcb" => (0, "pcb"),
                "schematic" | "sch" => (1, "schematic"),
                "3d" | "pcb3d" | "mech" => (2, "mech"),
                _ => return Err("Choose board, schematic, or 3d for this circuit".into()),
            };
            let cli = crate::update::tsci::prepare(&self.hub, &root).await;
            let rev = crate::files::kicad::tscircuit::project_revision(&root).await?;
            let artifact = crate::files::kicad::tscircuit::artifact(&self.hub.cfg.home, &root, path, &rev, kind, &cli).await?;
            if let Some(o) = args.as_object_mut() {
                o.insert("kind".into(), json!(render_kind));
            }
            return Ok((artifact.to_string_lossy().into_owned(), args));
        }
        if let Some(o) = args.as_object_mut() {
            if o.get("kind").and_then(Value::as_str).is_some_and(|k| k.eq_ignore_ascii_case("board")) {
                o.insert("kind".into(), json!("pcb"));
            }
        }
        Ok((path.to_string(), args))
    }
    /// `raw` on the thread's folder, as its canonical copy when that file exists; None: relative, and the thread has no folder.
    async fn routed_path(&self, thread: &str, raw: &str) -> Option<String> {
        let abs = if crate::plat::fs::is_abs(raw) { raw.to_string() } else {
            let cwd = self.world().await.cwd(thread); if cwd.is_empty() { return None }
            std::path::Path::new(&cwd).join(raw).to_string_lossy().into_owned()
        };
        let routed = kc::route(&abs);
        Some(if std::path::Path::new(&routed).is_file() { routed } else { abs })
    }
    /// The MCP tool `viewer_render`: render `.kicad_sch`, `.kicad_pcb` (2D or 3D), or `.step`/`.stp`/`.glb`/`.stl` to cached PNGs for agent inspection.
    pub async fn viewer_render(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let raw = a.get("path").and_then(Value::as_str).unwrap_or("").trim();
        if raw.is_empty() { return fail("path is required") }
        let Some(path) = self.routed_path(thread, raw).await else { return fail("path must be absolute") };
        let (target, args) = match self.resolve_render_target(thread, &path, a).await {
            Ok(v) => v,
            Err(error) => return fail(&error),
        };
        let sync = args.get("review_view").or_else(|| args.get("review"))
            .and_then(|r| r.get("sync_editor")).or_else(|| args.get("sync_editor")) == Some(&Value::Bool(true));
        if !sync { return crate::files::kicad::vrender::call(&self.hub, &target, &args).await }
        let (mut meta, inline) = match crate::files::kicad::vrender::render_inner(&self.hub, &target, &args).await {
            Ok(v) => v,
            Err(e) => return fail(&e),
        };
        if meta["review_view"].is_object() {
            let (shown, reply) = self.viewer_show(thread, &target, "", true, true).await;
            if shown && reply["shown"].is_string() {
                crate::files::kicad::review_focus::sync(&self.hub, thread, &target, &args, &mut meta).await;
            } else { meta["editor_sync"] = reply; }
        }
        crate::files::kicad::vrender::build_mcp_content(meta, inline)
    }
    /// Combined `viewer_show` + `viewer_render` when `viewer_show {render: true}` is called.
    pub async fn viewer_show_and_render(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let raw_path = a.get("path").and_then(Value::as_str).unwrap_or("");
        let raw_kind = a.get("kind").and_then(Value::as_str).unwrap_or("");
        let (ok, show_val) = self.viewer_show_as(thread, raw_path, raw_kind, true, true, a["asked"] == true).await;
        if !ok { return (false, show_val) }
        let Some(resolved) = self.routed_path(thread, raw_path.trim()).await else { return fail("path must be absolute") };
        let render_res = match self.resolve_render_target(thread, &resolved, a).await {
            Ok((target, ra)) => {
                let mut result = crate::files::kicad::vrender::render_inner(&self.hub, &target, &ra).await;
                if let Ok((meta, _)) = &mut result {
                    crate::files::kicad::review_focus::sync(&self.hub, thread, &target, &ra, meta).await;
                }
                result
            }
            Err(e) => Err(e),
        };
        match render_res {
            Ok((mut meta, inline)) => {
                if let (Some(mo), Some(so)) = (meta.as_object_mut(), show_val.as_object()) {
                    for (k, v) in so {
                        mo.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                }
                crate::files::kicad::vrender::build_mcp_content(meta, inline)
            }
            Err(e) => {
                let mut v = show_val;
                if let Some(o) = v.as_object_mut() {
                    o.insert("render_error".into(), json!(e));
                }
                (true, v)
            }
        }
    }
    /// The same gate for a direct write of a board or schematic (`files_write`, `files_rename`, `files_delete`): Err names the holder or active unsaved KiCad edits.
    pub async fn doc_gate(&self, thread: &str, doc: &str) -> Result<(), String> {
        if crate::copy::on() || !kc::is_document(doc) { return Ok(()) }
        let pro = crate::files::kicad::ipc::known_pro(doc).await?;
        if !pro.is_empty() {
            let why = match crate::files::kicad::embed::gui_route(&pro) {
                Some(_) => crate::files::kicad::embed::file_edit_refused(&pro, doc),
                None => crate::files::kicad::embed::cannot_ask(&pro),
            };
            if let Some(why) = why { return Err(why) }
        }
        let name = kc::doc_lock(doc);
        match kc::write_blocked(&self.lock_get(&name).await, thread, &name, doc) { None => Ok(()), Some(why) => Err(why) }
    }

    /// The board or schematic a `files_write` of `rel` lands on (main's copy), if it is one.
    pub async fn files_doc(&self, thread: &str, rel: &str) -> Option<String> {
        let root = crate::files::root_of(&self.hub, thread).await?; let root = root.to_string_lossy().into_owned();
        let (r, p) = kc::direct(&root, rel);
        let abs = if p.starts_with('/') { p } else { format!("{r}/{p}") };
        kc::is_document(&abs).then_some(abs)
    }
    async fn finish_design_record(&self, th: &str, root: &str, skip: &[String], rec: Result<kc::Recorded, String>) {
        match rec {
            Ok(r) if r.commit.is_empty() => {}
            Ok(r) => {
                crate::settings::telemetry_usage::bump(crate::settings::telemetry_usage::BOARDS_CREATED, r.new_boards);
                // a STEP or a SolidCraft design written this turn is meshed now, in the background, so its first showing reads it from the cache
                let steps: Vec<String> = r.files.iter().filter(|p| crate::files::kicad::solidread::is_step(p) || crate::files::kicad::solidread::is_design(p)).map(|p| format!("{root}/{p}")).collect();
                if !steps.is_empty() { let home = self.hub.cfg.home.clone(); tokio::task::spawn_blocking(move || { let tools = crate::files::kicad::stepglb::machine(&home); for p in steps { crate::files::kicad::solidread::warm(&p, &tools); } }); }
                let n = r.files.len();
                let pushed = if r.pushed.is_empty() { String::new() } else if r.pushed.starts_with("not pushed") { format!("; {}", r.pushed) } else { format!(", pushed to {}", r.pushed) };
                let left = if skip.is_empty() { String::new() } else { format!(" (left for its writer: {})", skip.iter().map(|d| d.rsplit('/').next().unwrap_or(d)).collect::<Vec<_>>().join(", ")) };
                let files = r.files.iter().take(6).cloned().collect::<Vec<_>>().join(", ");
                let line = if r.reference.is_empty() { format!("Committed {n} design file{} to main as {}{pushed}{left}: {files}", if n == 1 { "" } else { "s" }, r.commit) }
                    else { format!("Recorded {n} design file{} on {} as {} (your branch is untouched; commit when you choose){left}: {files}", if n == 1 { "" } else { "s" }, r.reference, r.commit) };
                self.say(th, "info", "git", line).await
            }
            Err(e) => self.say(th, "warn", "git", format!("Design files not committed to main: {e}")).await,
        }
    }
    /// Commit the design files changed in the thread's main checkout straight to main (and push
    /// when it has an upstream and `git.auto_push` is on: settings/autopush.rs), leaving any document another thread holds for that thread.
    /// `why`: "turn" (a turn's end) or "save" (a SaveDocument). Each commit is a line in the thread.
    pub async fn design_record(self: &Arc<Self>, th: &str, why: &str) { self.design_record_note(th, why, "").await }
    /// The same, `note` a line of the commit's body (a save that also upgraded the file's format says so: savegate.rs).
    pub async fn design_record_note(self: &Arc<Self>, th: &str, why: &str, note: &str) {
        self.design_record_note_within(th, why, note, DESIGN_COMMIT_TIMEOUT).await
    }
    pub(crate) async fn design_record_note_within(self: &Arc<Self>, th: &str, why: &str, note: &str, limit: std::time::Duration) {
        if crate::copy::on() { return }
        let root = self.main_root(th).await; if root.is_empty() { return }
        let (title, mine, push, off) = { let w = self.world().await; (w.threads.get(th).map(|t| t.title.clone()).unwrap_or_default(), w.setting(&main_key(th)) == "on", crate::settings::autopush::on(&w.setting(crate::settings::autopush::KEY)), crate::settings::offbranch::on(&w.setting(crate::settings::offbranch::KEY))) };
        if !mine && why == "turn" { return } // a thread still in an older worktree edits its own copies (bring_back moves them)
        // the project's documents, each with its lock's name; asked first and apart: every turn ends here, also one that could not start because the folder's drive is gone
        let r = root.clone();
        let docs: Vec<(String, String)> = match crate::files::reach::apart(&root, move || async move {
            kc::hardware(&r).then(|| { let f = kc::for_cwd(&r); [f.pcb, f.sch].into_iter().filter(|d| !d.is_empty()).map(|d| { let l = kc::doc_lock(&d); (d, l) }).collect() })
        }).await { Ok(Some(d)) => d, _ => return };
        let mut held: Vec<String> = vec![];
        for n in self.lock_names().await.into_iter().filter(|n| kc::is_doc_lock(n)) {
            let l = self.lock_get(&n).await;
            if let Some(h) = &l.holder { if h.thread != th { held.push(n) } }
        }
        // the documents of the project whose lock another thread holds
        let skip: Vec<String> = docs.into_iter().filter(|(_, l)| held.contains(l)).map(|(d, _)| d).collect();
        // #1188: the subject says what changed (kc::describe); the thread it came from is the body, never the subject
        let body = crate::files::others::design(&self.hub, th, &root, why, design_body(th, &title, why, note)).await;
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let me = self.clone();
        let th_s = th.to_string();
        tokio::spawn(async move {
            let (r, k) = (root.clone(), skip.clone());
            let rec = crate::files::reach::apart(&root, move || async move { kc::commit_design(&r, &body, &k, push, off).await }).await.unwrap_or_else(|s| Err(s.to_string()));
            me.finish_design_record(&th_s, &root, &skip, rec).await;
            let _ = done_tx.send(());
        });
        match tokio::time::timeout(limit, done_rx).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                self.say(th, "warn", "git", "Design files not committed to main: commit task stopped unexpectedly.".into()).await;
            }
            Err(_) => {
                let secs_str = super::snapguard::fmt_limit(limit);
                let prefix = if why == "save" { "Design files were saved, but committing to main" } else { "Committing design files to main" };
                self.say(th, "warn", "git", format!("{prefix} did not finish within {secs_str} (git or the repository lock is still busy); it will finish in the background.")).await;
            }
        }
    }
    /// The documents' locks a thread holds go when its turn ends (a waiter is granted at once).
    pub async fn doc_locks_free(self: &Arc<Self>, th: &str) -> Vec<String> {
        let mut freed = vec![];
        let mut tells = vec![];
        for n in self.lock_names().await.into_iter().filter(|n| kc::is_doc_lock(n)) {
            let _g = self.work_lock.lock().await;
            let l = self.lock_get(&n).await;
            if l.owner() == th && self.lock_free(&n, th, &mut tells).await { freed.push(n) } // a thread waiting in the queue stays there: its grant wakes it
        }
        self.flush_lock_tells(tells).await;
        freed
    }
    /// A turn ended: its design work is committed to main, then its documents are let go.
    pub async fn design_turn_end(self: &Arc<Self>, th: &str) {
        if crate::copy::on() { return }
        self.sim_turn_end(th).await; // (kicad/ksim_tool.rs: the turn's token cost beside its simulations)
        self.design_record(th, "turn").await;
        self.doc_locks_free(th).await;
        // the open co-editing editors stop showing this agent at work (docs/kicad-coedit.md)
        crate::files::kicad::coedit::forget(th);
        { let suffix = format!("|{th}"); open_commits().lock().unwrap().retain(|k| !k.ends_with(&suffix)); }
        for route in crate::files::kicad::embed::coedit_routes() {
            crate::files::kicad::coedit::set_activity(&route.pro, th, "", "idle");
            let _ = crate::files::kicad::embed::gui_call_as(&route, "kiapi.backplane.coedit.SetAgentActivity", crate::files::kicad::coedit::activity(th, "", "idle"), &crate::files::kicad::coedit::client_name(&crate::files::kicad::coedit::Who::Agent(th))).await;
        }
    }
    /// The thread's title ("" for none): the task an open co-editing KiCad shows for it.
    pub async fn thread_title(&self, th: &str) -> String { self.world().await.threads.get(th).map(|t| t.title.clone()).unwrap_or_default() }
    /// A hardware thread's code worktree is there before its turn: one removed after it settled is
    /// made again from its branch, without design files.
    pub async fn design_ensure(&self, th: &str) {
        if crate::copy::on() || !self.on_main(th).await { return }
        let (wt, branch) = { let w = self.world().await; w.threads.get(th).map(|t| (t.worktree.clone(), t.branch.clone())).unwrap_or_default() };
        // (before every turn: a folder that does not answer is not made again, and the turn says so itself)
        if wt.is_empty() || kc::split_worktree(&wt).is_none() || crate::files::reach::ask(&wt).await != Ok(false) { return }
        let main = kc::main_of(&wt);
        let top = crate::files::git::run_ro(&main, &["rev-parse", "--show-toplevel"]).await.answer().to_string();
        let wtop = kc::split_worktree(&wt).map(|(m, r)| { let first = r.split('/').next().unwrap_or(""); format!("{m}/.backplane/worktrees/{first}") }).unwrap_or_default();
        if top.is_empty() || wtop.is_empty() { return }
        let _ = crate::files::git::worktree_prune(&top).await;
        let r = if branch.is_empty() { crate::files::git::worktree_add(&top, &["--detach", &wtop, "HEAD"]).await } else { crate::files::git::worktree_add(&top, &[&wtop, &branch]).await };
        if r.code == 0 { let _ = kc::strip_design(&wtop).await; }
    }

    /// `kicad_bring_back`: an older hardware worktree's design changes go back to the main checkout
    /// (main's copies backed up first), are committed to main, and the thread works in the main
    /// checkout from then on. Only when asked (the person said yes to the offer): never on its own.
    pub async fn tool_bring_back(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        if crate::copy::on() { return fail("a copy of a log changes no folders") }
        let target = if s(a, "thread").is_empty() { thread.to_string() } else { s(a, "thread").to_string() };
        let (wt, title) = { let w = self.world().await; match w.threads.get(&target) { Some(t) => (t.worktree.clone(), t.title.clone()), None => return fail("unknown thread") } };
        if wt.is_empty() || kc::split_worktree(&wt).is_none() { return fail("that thread has no worktree: its design is already in the main checkout") }
        let main = kc::main_of(&wt);
        if !kc::hardware(&main) { return fail("that project has no KiCad files") }
        let files = kc::worktree_changes(&main, &wt);
        if s(a, "mode") != "apply" {
            return (true, json!({"thread":target,"worktree":wt,"main":main,"files":files,"next":"call again with mode \"apply\" once the person agrees: main's copies are backed up first"}))
        }
        // a document someone else is writing is not overwritten under them
        for d in files.iter().filter(|f| kc::is_document(f)) {
            let abs = format!("{main}/{d}");
            if let Err(why) = self.doc_gate(thread, &abs).await { if !why.starts_with("writes to") { return fail(&why) } }
        }
        let stamp = chrono_stamp();
        let r = { let (m, w, t) = (main.clone(), wt.clone(), target.clone()); tokio::task::spawn_blocking(move || kc::bring_back(&m, &w, &t, &stamp)).await.unwrap_or_else(|e| Err(e.to_string())) };
        let (backup, moved) = match r { Ok(x) => x, Err(e) => return fail(&format!("nothing was changed on main past the backup: {e}")) };
        let stripped = kc::strip_design(&wt).await.unwrap_or(0);
        let now = now_s();
        self.commit_events(vec![json!({"$":"SettingSet","key":main_key(&target),"value":"on","at":now}), json!({"$":"SettingSet","key":format!("kicad.offer.{target}"),"value":"done","at":now})]).await;
        let body = design_body(&target, &title, "bring-back", &format!("From the worktree {wt}."));
        let (push, off) = { let w = self.world().await; (crate::settings::autopush::on(&w.setting(crate::settings::autopush::KEY)), crate::settings::offbranch::on(&w.setting(crate::settings::offbranch::KEY))) };
        let rec = kc::commit_design(&main, &body, &[], push, off).await;
        let line = match &rec { Ok(r) if !r.commit.is_empty() => format!("Brought {} design file{} back to main {} {} (backup {backup}); this thread now works in the main checkout for design files", moved.len(), if moved.len() == 1 { "" } else { "s" }, if r.reference.is_empty() { "as".to_string() } else { format!("(recorded on {}, your branch untouched) as", r.reference) }, r.commit), Ok(_) => format!("No design changes to bring back; this thread now works in the main checkout for design files"), Err(e) => format!("Brought {} design files back to main (backup {backup}) but did not commit: {e}", moved.len()) };
        self.say(&target, "info", "git", line.clone()).await;
        (true, json!({"thread":target,"backup":backup,"files":moved,"stripped":stripped,"commit":rec.as_ref().map(|r| r.commit.clone()).unwrap_or_default(),"said":line}))
    }
    /// The offer, once per older hardware thread whose worktree has design changes main lacks:
    /// a line in the thread saying what differs and how to bring it back. Never applied on its own.
    pub async fn design_offer(self: &Arc<Self>, th: &str) {
        if crate::copy::on() || self.on_main(th).await { return }
        let (wt, offered) = { let w = self.world().await; (w.threads.get(th).map(|t| t.worktree.clone()).unwrap_or_default(), w.setting(&format!("kicad.offer.{th}")).to_string()) };
        if wt.is_empty() || !offered.is_empty() || kc::split_worktree(&wt).is_none() { return }
        let main = kc::main_of(&wt);
        let files = { let (m, w) = (main.clone(), wt.clone()); tokio::task::spawn_blocking(move || if kc::hardware(&m) { kc::worktree_changes(&m, &w) } else { vec![] }).await.unwrap_or_default() };
        let now = now_s();
        self.commit_events(vec![json!({"$":"SettingSet","key":format!("kicad.offer.{th}"),"value":if files.is_empty() { "none" } else { "offered" },"at":now})]).await;
        if files.is_empty() { return }
        self.say(th, "warn", "git", format!("This thread's worktree has design changes the main checkout does not ({}). KiCad work now lives on main: ask the agent to bring them back (kicad_bring_back; main's copies are backed up first). Nothing changes until you say so.", files.iter().take(5).cloned().collect::<Vec<_>>().join(", "))).await;
    }
}

/// From locks_tick, for each held lock: a document's lock whose thread has no turn running and no
/// work of its own for IDLE_GRACE seconds (it went idle, or the hub or its agent crashed while it
/// held it) is freed, its waiters granted. true when it was.
pub(super) async fn doc_lock_idle(ag: &Arc<Agents>, name: &str, h: &Party, now: u64, tells: &mut Vec<super::locks::LockTell>) -> bool {
    if !kc::is_doc_lock(name) || h.kind != "thread" { return false }
    let idle = !ag.party_busy(h).await;
    if !kc::idle_long(name, &h.id, idle, now) { return false }
    if !ag.lock_free(name, &h.id, tells).await { return false }
    tells.push(super::locks::LockTell { thread: h.thread.clone(), name: name.into(), say: format!("Lock {name} was released: your turn had ended and nothing of yours was running.") });
    true
}

fn chrono_stamp() -> String {
    let t = now_s(); let (d, s) = (t / 86400, t % 86400);
    // civil date from days since 1970 (Howard Hinnant's algorithm)
    let z = d as i64 + 719468; let era = z.div_euclid(146097); let doe = z - era * 146097; let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153; let dd = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", y + (m <= 2) as i64, m, dd, s / 3600, s % 3600 / 60, s % 60)
}

/// The agents' open commits in the person's KiCad ("<project>|<thread>"): an item write inside one lands with its EndCommit.
pub(crate) fn raw_commit_open(pro: &str) -> bool {
    let prefix = format!("{pro}|");
    open_commits().lock().unwrap().iter().any(|k| k.starts_with(&prefix))
}
fn open_commits() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static S: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// Pick the open document matching `path` from a `GetOpenDocuments` response (P3-2).
///
/// For PCB documents (`DOCTYPE_PCB` or `.kicad_pcb`), matches `board_filename` (and prefers
/// matching `project.path` when present) so two `.kicad_pcb` files inside one `.kicad_pro`
/// never silently target the wrong board. For schematics (`DOCTYPE_SCHEMATIC`), preserves
/// hierarchical sheet selection by returning the open project schematic document.
pub fn match_open_document(docs: &[Value], path: &str, kind: &str) -> Option<Value> {
    if docs.is_empty() {
        return None;
    }
    let is_pcb = kind == "DOCTYPE_PCB" || path.ends_with(".kicad_pcb");
    if !is_pcb {
        return docs.first().cloned();
    }
    fn base_of(p: &str) -> &str {
        p.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
    }
    fn dir_of(p: &str) -> &str {
        let trimmed = p.trim_end_matches(['/', '\\']);
        match trimmed.rfind(['/', '\\']) {
            Some(0) => "/",
            Some(i) => trimmed[..i].trim_end_matches(['/', '\\']),
            None => "",
        }
    }
    let want_file = base_of(path);
    if want_file.is_empty() {
        return (docs.len() == 1).then(|| docs[0].clone());
    }
    let any_named = docs
        .iter()
        .any(|d| d["board_filename"].as_str().is_some_and(|s| !s.is_empty()));
    if !any_named {
        return (docs.len() == 1).then(|| docs[0].clone());
    }
    let norm_dir = |p: &str| -> String {
        p.replace('\\', "/").trim_end_matches('/').to_string()
    };
    let want_dir = norm_dir(dir_of(path));
    let mut name_match: Option<&Value> = None;
    for d in docs {
        let Some(bf) = d["board_filename"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        if base_of(bf) != want_file {
            continue;
        }
        let proj_dir = norm_dir(d["project"]["path"].as_str().unwrap_or(""));
        if !want_dir.is_empty() && !proj_dir.is_empty() {
            if proj_dir == want_dir {
                return Some(d.clone());
            }
            // Explicit directory conflict: never match a board from a different folder
            continue;
        }
        if name_match.is_none() {
            name_match = Some(d);
        }
    }
    name_match.cloned()
}

#[cfg(test)]
mod match_doc_tests {
    use super::*;

    #[test]
    fn kicad_reply_keeps_edit_warnings_without_copying_items() {
        let input = json!({"message":{"items":[1,2]},"person":"busy","kicad_load_changes":"models"});
        let items = input["message"]["items"].as_array().unwrap().as_ptr();
        let out = edit_message(input);
        assert_eq!(out, json!({"items":[1,2],"kicad_load_changes":"models"}));
        assert_eq!(out["items"].as_array().unwrap().as_ptr(), items);
        assert_eq!(edit_message(json!({"not_saved":"why"})), json!({"not_saved":"why"}));
        assert_eq!(edit_message(json!({})), Value::Null);
    }

    #[test]
    fn two_pcbs_in_one_project_match_by_exact_filename() {
        let main_doc = json!({
            "type": "DOCTYPE_PCB",
            "board_filename": "main.kicad_pcb",
            "project": {"name": "dual", "path": "/proj/dual"}
        });
        let aux_doc = json!({
            "type": "DOCTYPE_PCB",
            "board_filename": "aux.kicad_pcb",
            "project": {"name": "dual", "path": "/proj/dual"}
        });

        // Only main.kicad_pcb is open; asking for aux.kicad_pcb must NOT return main.kicad_pcb
        assert_eq!(
            match_open_document(&[main_doc.clone()], "/proj/dual/aux.kicad_pcb", "DOCTYPE_PCB"),
            None,
            "must not silently target main.kicad_pcb when aux.kicad_pcb is requested"
        );

        // Both open: each path selects its exact board regardless of order
        let both = vec![main_doc.clone(), aux_doc.clone()];
        assert_eq!(
            match_open_document(&both, "/proj/dual/aux.kicad_pcb", "DOCTYPE_PCB"),
            Some(aux_doc.clone())
        );
        assert_eq!(
            match_open_document(&both, "/proj/dual/main.kicad_pcb", "DOCTYPE_PCB"),
            Some(main_doc.clone())
        );
    }

    #[test]
    fn rejects_conflicting_project_dir_and_ambiguous_unnamed_docs() {
        let a = json!({
            "type": "DOCTYPE_PCB",
            "board_filename": "board.kicad_pcb",
            "project": {"name": "a", "path": "/work/a"}
        });
        let b = json!({
            "type": "DOCTYPE_PCB",
            "board_filename": "board.kicad_pcb",
            "project": {"name": "b", "path": "/work/b"}
        });
        assert_eq!(
            match_open_document(&[a.clone(), b.clone()], "/work/b/board.kicad_pcb", "DOCTYPE_PCB"),
            Some(b)
        );
        // Conflicting project.path must return None instead of falling back to same basename
        assert_eq!(
            match_open_document(&[a], "/work/c/board.kicad_pcb", "DOCTYPE_PCB"),
            None
        );
        // Ambiguous unnamed docs must return None
        let u1 = json!({"type": "DOCTYPE_PCB"});
        let u2 = json!({"type": "DOCTYPE_PCB"});
        assert_eq!(
            match_open_document(&[u1.clone(), u2], "/work/a/board.kicad_pcb", "DOCTYPE_PCB"),
            None
        );
        assert_eq!(
            match_open_document(&[u1.clone()], "/work/a/board.kicad_pcb", "DOCTYPE_PCB"),
            Some(u1)
        );
    }

}
