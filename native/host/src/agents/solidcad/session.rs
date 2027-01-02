//! One project's CAD session: the `solidcraft-cli mcp` child that serves it (bridged to the SolidCraft the pane runs when there is one,
//! so the person watches the edit; headless otherwise), the design file it works on, its checkpoints on disk, and what happens when a
//! call stalls or the child dies: the child is replaced, the design comes back from its last save, and the agent is told exactly what
//! was kept and what to check, instead of a tool call that never answers.
use super::{client::{self, CallErr, Client, Mode, Spawn}, harness::{self as h, Class}};
use serde_json::{json, Value};
use std::{collections::{BTreeSet, HashMap}, path::{Path, PathBuf}, sync::{Arc, Mutex as StdMutex, Weak}, time::{Duration, Instant}};

const START: Duration = Duration::from_secs(30);
const PROBE: Duration = Duration::from_secs(30);
/// How long a call waits for the person to answer the banner, and how often it looks whether they saved without it.
const ASK: Duration = Duration::from_secs(10 * 60);
const ASK_LOOK: Duration = Duration::from_secs(3);
/// How long `solidcraft_status` waits for a call that runs before it says so instead.
const STATUS: Duration = Duration::from_secs(1);
/// How soon an idle program that could not be closed yet is looked at again, and what one gets to end by itself.
const IDLE_AGAIN: Duration = Duration::from_secs(5 * 60);
pub(super) const CLOSE: Duration = Duration::from_secs(5);
/// How long a headless program is kept without a call: for good (None), since closing it loses the design's undo steps.
/// `BACKPLANE_SOLIDCAD_IDLE_S` sets a time in seconds for whoever wants the memory back (0: for good).
pub fn idle_limit() -> Option<Duration> { idle_from(std::env::var("BACKPLANE_SOLIDCAD_IDLE_S").ok().as_deref()) }
pub(super) fn idle_from(set: Option<&str>) -> Option<Duration> { set.and_then(|v| v.trim().parse().ok()).filter(|s| *s > 0).map(Duration::from_secs) }
fn minutes(d: Duration) -> String { let s = d.as_secs(); if s < 120 { format!("{s} seconds") } else { format!("{} minutes", s / 60) } }

/// Who uses the program: what `close_idle` goes by.
#[derive(Default)]
struct Used { calls: u32, last: Option<Instant>, threads: BTreeSet<String>, watched: bool }
/// A call, from before it waits for its turn until it has answered (or its caller went away).
pub struct Using(Arc<Session>);
impl Drop for Using { fn drop(&mut self) { let mut u = self.0.used.lock().unwrap(); u.calls -= 1; u.last = Some(Instant::now()); } }
/// A program closed because nobody used it: the design's file as it was then, and whether undo steps went with it.
#[derive(Clone)]
struct Closed { after: Duration, file: crate::solidcraft::embed::FileStamp, undo: bool }
#[derive(Debug, PartialEq)]
pub enum Idle { Closed, Nothing, Wait(Duration) }

/// Where the program and the pane's control channel come from (the runtime lane's functions; a test's stand-ins).
pub struct Seam {
    pub cli: Box<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    /// (port, token) of the SolidCraft open on this project root, None when no pane runs
    pub control: Box<dyn Fn(&str) -> Option<(u16, String)> + Send + Sync>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Checkpoint { pub id: u64, pub at: u64, pub file: String, pub note: String, pub bytes: u64, pub hash: String }

#[derive(Default)]
struct Inner {
    client: Option<Arc<Client>>,
    /// the design's own file (`.sc`), once it has one: what a restart reopens and what checkpoints copy
    design: Option<String>,
    /// what was opened last (a STEP has no design file until it is saved as one)
    source: Option<String>,
    edits_since_look: u32,
    repeats: h::Repeats,
    restarts: u32,
    /// the design's file when the program last read or wrote it: another file there now is another writer's
    on_disk: Option<crate::solidcraft::embed::FileStamp>,
    /// set while the program is closed for want of use
    closed: Option<Closed>,
    /// the program was closed and started again since the design was opened: what its history no longer has
    lost: Option<Closed>,
    /// `document.revision` of each open tab right after a call of ours changed it: a design that still has it holds nothing
    /// of the person's, however unsaved it is
    ours: HashMap<String, u64>,
    /// a change that SolidCraft goes on with after its call was answered, and the tab it is in
    going_on: Option<String>,
}

/// A call that must wait for the person: what it wants to do and the unsaved tab in its way.
struct Ask { tool: String, file: String, doc: Option<String>, client: Arc<Client> }
/// What runs now, for whoever asks while the session is locked.
#[derive(Clone)]
struct Now { tool: String, since: Instant, design: Option<String>, opened: Option<String> }
struct Busy<'a>(&'a StdMutex<Option<Now>>);
impl Drop for Busy<'_> { fn drop(&mut self) { *self.0.lock().unwrap() = None } }

pub struct Session {
    pub root: PathBuf,
    /// `<home>/solidcad/<digest>`: checkpoints, never inside the project
    dir: PathBuf,
    inner: Arc<tokio::sync::Mutex<Inner>>,
    /// a changing call whose caller went away before the answer (the turn was interrupted): said once, to the next caller
    interrupted: StdMutex<Option<String>>,
    used: StdMutex<Used>,
    /// the call that holds `inner`, and the child it uses: what `status`, `running`, `pending` and `cancel` go by meanwhile
    now: StdMutex<Option<Now>>,
    live: StdMutex<Weak<Client>>,
    /// how long the person is waited for, and how often the design is looked at meanwhile
    pub ask: (Duration, Duration),
    /// the child's environment: SolidCraft's own folders under the hub's home (solidcraft/embed.rs `data_env`, the pane's too), so
    /// nothing lands in the person's own SolidCraft
    pub env: Vec<(&'static str, std::ffi::OsString)>,
    /// a test's one budget for every call (None: harness::budget)
    pub fixed_budget: Option<Duration>,
    /// Hub handle for publishing live co-edit state (`editing` / `waiting_save`) to the embedded SolidCraft pane.
    pub hub: Option<Arc<crate::hub::Hub>>,
    /// The design the agents work on headless while SolidCraft's window shows the person another one ("": not saved yet). A child
    /// bridged to the window acts on the tab in front, so opening theirs there would take the person's view away.
    apart: StdMutex<Option<String>>,
    /// Tests can model a headless session or an interactive pane.
    #[cfg(test)]
    pub interactive_gate: Option<bool>,
}

/// The turn's snapshot of project files about to be written (`Agents::files_write_guard`): Err refuses the write.
pub type Guard = dyn Fn(Vec<String>) -> crate::api::Fut<'static, Result<(), String>> + Send + Sync;

fn apart_note(root: &Path) -> String {
    format!("The person's window goes on showing {}. This design is worked on apart from it, so they do not see it yet. When they asked to see it, show it with mech_tab.", crate::solidcraft::embed::open_file_of(&root.to_string_lossy()))
}

/// Set when a changing call starts, cleared when it answers; left set when the caller is dropped mid-call.
struct InFlight<'a> { slot: &'a StdMutex<Option<String>>, armed: bool }
impl<'a> InFlight<'a> {
    fn new(slot: &'a StdMutex<Option<String>>, tool: &str, armed: bool) -> Self { if armed { *slot.lock().unwrap() = Some(tool.to_string()) } InFlight { slot, armed } }
    fn done(mut self) { if self.armed { *self.slot.lock().unwrap() = None } self.armed = false }
}

/// A change on its way in the SolidCraft window: dropped before its answer was read, what it leaves is still found out.
struct Sent(Option<Arc<tokio::sync::Mutex<Inner>>>);
impl Drop for Sent { fn drop(&mut self) { if let Some(i) = self.0.take() { Session::settle_later(i) } } }

/// Clears `editor.solidcraft.<digest>`'s "editing" banner when a bridged call ends or is dropped mid-flight.
/// The question another call asks meanwhile stays (`embed::show_coedit`).
struct CoeditClear {
    hub: Option<Arc<crate::hub::Hub>>,
    root: String,
    armed: bool,
}
impl CoeditClear {
    fn new(hub: Option<Arc<crate::hub::Hub>>, root: String) -> Self {
        Self { hub, root, armed: false }
    }
    fn arm(&mut self) { self.armed = true; }
    fn disarm(&mut self) { self.armed = false; }
}
impl Drop for CoeditClear {
    fn drop(&mut self) {
        if self.armed { clear_later(self.hub.take(), self.root.clone()) }
    }
}
fn clear_later(hub: Option<Arc<crate::hub::Hub>>, root: String) {
    if let (Some(hub), Ok(handle)) = (hub, tokio::runtime::Handle::try_current()) {
        handle.spawn(async move { crate::solidcraft::embed::show_coedit(&hub, &root, Value::Null).await; });
    }
}
/// A waiting call's place in the banner; dropped with the call (an interrupted turn), the banner goes with it.
struct Asking { hub: Option<Arc<crate::hub::Hub>>, root: String, ticket: crate::solidcraft::embed::CoeditTicket }
impl Drop for Asking {
    fn drop(&mut self) {
        crate::solidcraft::embed::coedit_gate(&self.root).leave(self.ticket.request);
        clear_later(self.hub.take(), std::mem::take(&mut self.root));
    }
}

fn sha(bytes: &[u8]) -> String { use sha2::Digest; hex::encode(&sha2::Sha256::digest(bytes)[..8]) }
fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
/// Read once, then check and send that same inline batch. Passing the filename on
/// would let the steps change between the project's write checks and execution.
fn read_batch(root: &Path, dir: &Path, mut args: Value) -> Result<Value, String> {
    use std::io::Read;
    const LIMIT: usize = 32 << 20; // SolidCraft MCP's MAX_SCRIPT_BYTES
    if args.get("commands").is_some() { return Err("Give either path or commands for a batch.".into()) }
    let name = args["path"].as_str().filter(|s| !s.trim().is_empty()).ok_or("A batch needs a script filename.")?;
    let file = PathBuf::from(h::abs_path(root, name));
    let (base, rel) = [root, dir].into_iter().find_map(|d| file.strip_prefix(d).ok().map(|p| (d,p)))
        .ok_or("The batch file must be in the project or session folder.")?;
    let rel = rel.to_str().ok_or("Invalid batch filename.")?;
    let file = crate::files::ops::raw_path(base, &rel.replace(std::path::MAIN_SEPARATOR, "/"))?;
    let mut text = String::new();
    crate::plat::open_file(&file).and_then(|f| f.take(LIMIT as u64 + 1).read_to_string(&mut text)).map_err(|e| e.to_string())?;
    if text.len() > LIMIT { return Err("Batch file exceeds 32 MiB.".into()) }
    let mut script: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("Invalid batch JSON: {e}"))?;
    let mut commands = if script.is_array() { script.take() } else { script.get_mut("commands").map(Value::take).unwrap_or_default() };
    let steps = commands.as_array_mut().filter(|a| !a.is_empty()).ok_or("Expected a nonempty array or an object containing commands.")?;
    // Recorded timeline steps inherit the script's design format when the engine
    // reads a file. Preserve that upgrade information when sending them inline.
    let about = &script["about"];
    if about["format"].as_str().and_then(|s| s.strip_prefix("solidcraft/")).and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v > 0) {
        let mut remaining = LIMIT;
        let header_size = about["format"].to_string().len() + about["format_pending"].to_string().len();
        for step in steps {
            if step.get("command").or_else(|| step.get("id")).and_then(Value::as_str) != Some("timeline.add") { continue }
            if let Some(p) = step.get_mut("params").and_then(Value::as_object_mut) {
                if ["format", "format_pending"].iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null())) { continue }
                remaining = remaining.checked_sub(header_size).ok_or("Expanded batch header exceeds 32 MiB.")?;
                p.insert("format".into(), about["format"].clone());
                if about["format_pending"].as_array().is_some_and(|a| a.iter().all(Value::is_string)) {
                    p.insert("format_pending".into(), about["format_pending"].clone());
                }
            }
        }
    }
    args.as_object_mut().unwrap().remove("path");
    args["commands"] = commands;
    Ok(args)
}

#[test]
fn recorded_batch_preserves_format_and_explicit_step_overrides() {
    let tmp = crate::plat::tmp::dir("sc-batch");
    let script = json!({"about":{"format":"solidcraft/109","format_pending":["example"]},"commands":[
        {"command":"timeline.add","params":{}},
        {"id":"timeline.add","params":{"format":"solidcraft/108"}},
        {"command":"file.list","params":{}}
    ]});
    std::fs::write(tmp.join("steps.json"), format!("\u{feff}{script}")).unwrap();
    let a = read_batch(&tmp, &tmp, json!({"path":"steps.json","coalesce_edits":true})).unwrap();
    assert!(a.get("path").is_none());
    assert_eq!(a["coalesce_edits"], true);
    assert_eq!(a["commands"][0]["params"], script["about"]);
    assert_eq!(a["commands"][1], script["commands"][1]);
    assert_eq!(a["commands"][2], script["commands"][2]);
}

fn fail(v: Value) -> (bool, Value) { (false, v) }
/// `v` with what the harness has to say beside it (an interrupted earlier call, a session that changed).
fn noted(mut v: Value, notes: &[String]) -> Value { if !notes.is_empty() { v["earlier"] = json!(notes) } v }

impl Session {
    pub fn new(root: PathBuf, dir: PathBuf) -> Session { Session { root, dir, inner: Default::default(), interrupted: Default::default(), used: Default::default(), now: Default::default(), live: Default::default(), apart: Default::default(), ask: (ASK, ASK_LOOK), env: vec![], fixed_budget: None, hub: None, #[cfg(test)] interactive_gate: None } }
    fn budget(&self, tool: &str, class: Class) -> Duration { self.fixed_budget.unwrap_or_else(|| h::budget(tool, class)) }
    fn can_prompt(&self) -> bool {
        #[cfg(test)]
        if let Some(on) = self.interactive_gate { return on }
        self.hub.is_some()
    }
    async fn publish_coedit(&self, state: Value) {
        if let Some(ref hub) = self.hub {
            crate::solidcraft::embed::show_coedit(hub, &self.root.to_string_lossy(), state).await;
        }
    }

    /// Fail-closed pre-edit dirty check for a bridged SolidCraft window.
    /// Returns `Ok((open_path, false))` when the buffer is clean OR confirmed to be an untouched
    /// imported non-design file (`.step`, `.stp`, `.iges`, `.stl`, `.3mf`, `.obj`, `.glb`).
    async fn probe_dirty_bridged(
        c: &Client,
        opened_file: Option<&str>,
        baseline_rev: Option<u64>,
    ) -> Result<(Option<String>, bool), String> {
        let res = c
            .call(
                "inspect_design",
                &json!({"measure":false,"sketches":false,"timeline":false,"bodies":false,"joints":false}),
                Duration::from_secs(5),
            )
            .await
            .map_err(|e| format!("could not verify whether SolidCraft has unsaved edits: {}", client::say(&e)))?;
        if client::is_error(&res) {
            return Err(format!("could not verify whether SolidCraft has unsaved edits: {}", client::first_text(&res)));
        }
        let j = client::first_json(&res)
            .ok_or_else(|| "could not verify whether SolidCraft has unsaved edits: inspect_design returned non-JSON".to_string())?;
        let dirty = crate::solidcraft::has_unsaved_user_edits(&j, opened_file, baseline_rev)
            .map_err(|why| format!("could not verify whether SolidCraft has unsaved edits: {why}"))?;
        let path = j.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        Ok((path, dirty))
    }

    /// The tab this child acts on (the one in front, when it is bridged to a window) and its revision, which moves with every change of the
    /// design and never comes back. None: SolidCraft did not say.
    async fn bound(c: &Client) -> Option<(String, u64)> {
        let r = c.call("execute", &json!({"command":"document.revision","params":{}}), Duration::from_secs(5)).await.ok().filter(|r| !client::is_error(r))?;
        let j = client::first_json(&r)?;
        Some((j["document_id"].as_str().filter(|s| !s.is_empty())?.to_string(), j["revision"].as_u64()?))
    }
    /// Whether every unsaved edit of the design is ours: nothing changed it since our last call left it.
    async fn is_ours(inner: &Inner, c: &Client) -> bool {
        if inner.ours.is_empty() { return false }
        Self::bound(c).await.is_some_and(|(doc, rev)| inner.ours.get(&doc) == Some(&rev))
    }
    /// Remembers what a call of ours left in tab `before`, the one it was sent to; in another tab only when the call made it.
    async fn note_ours(inner: &mut Inner, before: Option<&str>, made: bool) {
        let Some(c) = inner.client.clone().filter(|c| matches!(c.mode, Mode::Bridged { .. })) else { return };
        let Some((doc, rev)) = Self::bound(&c).await else { return };
        if made || before == Some(doc.as_str()) { inner.ours.insert(doc, rev); }
    }
    /// A change SolidCraft went on with after its call was answered: once it has ended, what it left is ours too.
    async fn settle(inner: &mut Inner) -> Result<(), String> {
        let (Some(doc), Some(c)) = (inner.going_on.clone(), inner.client.clone()) else { return Ok(()) };
        let r = c.call("running", &json!({}), Duration::from_secs(10)).await.ok().and_then(|r| client::first_json(&r));
        match r.as_ref().and_then(|r| r["running"].as_array()) {
            Some(a) if a.is_empty() => { inner.going_on = None; Self::note_ours(inner, Some(&doc), false).await; Ok(()) }
            _ => Err(format!("An earlier change is still running in SolidCraft, so this one was not sent. Wait for it with {p}pending, or stop it with {p}cancel, then send this again.", p = h::PREFIX)),
        }
    }
    /// `settle` for a change nobody waits for any more (its turn was interrupted, or it outlived its budget): soon after it ends, so
    /// what the person does next is not taken for ours.
    fn settle_later(inner: Arc<tokio::sync::Mutex<Inner>>) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        rt.spawn(async move {
            for _ in 0..600 {
                { let mut i = inner.lock().await; if i.going_on.is_none() || Self::settle(&mut i).await.is_ok() { return } }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    fn busy(&self, inner: &Inner, tool: &str) -> Busy<'_> {
        *self.now.lock().unwrap() = Some(Now { tool: tool.to_string(), since: Instant::now(), design: inner.design.clone(), opened: inner.source.clone() });
        Busy(&self.now)
    }

    /// Compare active document identity before vs after acquiring `root_locks.docs`.
    /// For backed designs (`Some(path)`), compares canonical paths (and `doc_id` if both present).
    /// For unbacked imports (`None`), requires matching `doc_id` whenever an embedded window is live
    /// so switching between two different unbacked imports is always caught.
    fn active_doc_matches(
        expected: &(Option<String>, Option<String>),
        actual: &(Option<String>, Option<String>),
        embed_live: bool,
    ) -> bool {
        match (&expected.0, &actual.0) {
            (Some(e), Some(a)) => {
                crate::files::kicad::canonical::same_file(e) == crate::files::kicad::canonical::same_file(a)
                    && match (&expected.1, &actual.1) {
                        (Some(eid), Some(aid)) => eid == aid,
                        _ => true,
                    }
            }
            (None, None) => {
                if embed_live {
                    matches!((&expected.1, &actual.1), (Some(eid), Some(aid)) if eid == aid)
                } else {
                    expected.1 == actual.1
                }
            }
            _ => false,
        }
    }

    async fn resolve_doc_identity(c: &Client, root_str: &str, path: Option<String>) -> Result<(Option<String>, Option<String>), String> {
        let doc_id = if path.is_none() {
            match Self::bound(c).await { Some((doc, _)) => Some(doc), None => crate::solidcraft::embed::active_doc_id(root_str).await? }
        } else {
            None
        };
        Ok((path, doc_id))
    }

    /// Whether a change may go ahead in the SolidCraft window, as (the design's file, whether it holds unsaved edits of ours).
    /// - Clean, an untouched import, or unsaved edits that are all ours: yes.
    /// - Probe failure/timeout/malformed JSON: no, `coedit.blocked = "busy"`.
    /// - Unsaved edits of the person's: `ask` is set, and the caller lets go of the session before it waits (`wait_for_person`).
    async fn gate_bridged_dirty(&self, inner: &mut Inner, tool: &str, interactive: bool, answered: bool, ask: &mut Option<Ask>) -> Result<(Option<String>, bool), Value> {
        let busy = |why: String| json!({"error": why, "coedit": {"blocked": "busy"}});
        let Some(c) = inner.client.clone().filter(|c| matches!(c.mode, Mode::Bridged { .. })) else {
            return Ok((inner.design.clone(), false));
        };
        Self::settle(inner).await.map_err(busy)?;
        let root_str = self.root.to_string_lossy().into_owned();
        let (embed_file, baseline_rev, force_dirty) = crate::solidcraft::embed::active_import_context_live(&root_str).await.map_err(busy)?;
        let opened_hint = embed_file.or_else(|| inner.source.clone());
        let (open_path, dirty) = match Self::probe_dirty_bridged(&c, opened_hint.as_deref(), baseline_rev).await {
            // (an import kept in a tab has no file of its own: `force_dirty` says nothing of a design that has one)
            Ok((p, d)) => { let d = d || (force_dirty && p.is_none()); (p, d) }
            Err(why) if why.contains("no open design matches") => return Err(json!({
                "error": format!("The SolidCraft tab these tools worked in was closed, so nothing was done. Open the design again with {p}open {{path}}, or start one with {p}new_design.", p = h::PREFIX),
                "coedit": {"blocked": "closed"},
            })),
            Err(why) => return Err(busy(why)),
        };
        if open_path.is_some() {
            inner.design = open_path.clone();
        }
        if !dirty {
            return Ok((open_path, false));
        }
        if interactive {
            return Err(json!({"error":"Save your changes in SolidCraft before running Code Mode."}));
        }
        if Self::is_ours(inner, &c).await { return Ok((open_path, true)) }
        // (without a file of its own it is a new design, or an import: only then is the hint its name and not another tab's)
        let file = open_path.or_else(|| opened_hint.filter(|f| crate::solidcraft::is_import(f))).unwrap_or_default();
        if answered {
            return Err(json!({
                "error": "SolidCraft still reports unsaved edits after save/reload. Ask the person to save before retrying.",
                "coedit": {"blocked": "unsaved_user_edits", "file": file},
            }));
        }
        if !self.can_prompt() {
            return Err(json!({
                "error": "SolidCraft has unsaved edits from the person. Ask them to save (or click 'Save & Continue' in the SolidCraft banner) before applying changes.",
                "coedit": {"blocked": "unsaved_user_edits", "file": file},
            }));
        }
        let doc = Self::bound(&c).await.map(|(doc, _)| doc);
        *ask = Some(Ask { tool: tool.to_string(), file, doc, client: c });
        Err(Value::Null)
    }

    /// Asks the person to save, in the banner, and waits: for their answer, for the design to be saved or closed without it, or for
    /// `self.ask` to run out. The session is not locked meanwhile: other calls go on. Ok: look at the design again.
    async fn wait_for_person(&self, seam: &Seam, a: Ask) -> Result<(), Value> {
        use crate::solidcraft::embed::{coedit_gate, CoeditDecision};
        let root = self.root.to_string_lossy().into_owned();
        let name = Path::new(&a.file).file_name().map(|n| n.to_string_lossy().into_owned());
        let ticket = coedit_gate(&root).ask(json!({
            "state": "waiting_save",
            "tool": a.tool,
            "file": a.file,
            "document_id": a.doc,
            "reason": match &name {
                Some(n) => format!("Unsaved edits in {n} — save to let the agent continue"),
                None => "Unsaved edits in a new design — save to let the agent continue".to_string(),
            },
        }));
        let mut asking = Asking { hub: self.hub.clone(), root, ticket };
        self.publish_coedit(Value::Null).await;
        crate::agents::mcp::waiting_for_person("solidcraft_save");
        let since = Instant::now(); let (limit, every) = self.ask;
        let out = loop {
            match tokio::time::timeout(every, asking.ticket.answer()).await {
                Ok(CoeditDecision::Save | CoeditDecision::Reload) => break Ok(()),
                Ok(CoeditDecision::Keep) => {
                    crate::agents::mcp::dismissed();
                    break Err(json!({
                        "error": format!("The person chose to keep editing their unsaved changes in SolidCraft. Leave that design alone until they save. {}", self.elsewhere()),
                        "coedit": {"blocked": "user_kept_edits", "file": a.file},
                    }))
                }
                Err(_) => {}
            }
            // the pane was closed, or its program replaced: the call finds out what to do now
            if self.want(seam) != a.client.mode || !a.client.alive() { break Ok(()) }
            // saved with Ctrl+S, undone, or closed: the button is not the only way. (A busy window answers nothing: ask again.)
            let now = a.client.call("inspect_design", &json!({"measure":false,"sketches":false,"timeline":false,"bodies":false,"joints":false}), Duration::from_secs(5)).await;
            if now.is_ok_and(|r| if client::is_error(&r) { client::first_text(&r).contains("no open design matches") } else { client::first_json(&r).is_some_and(|j| j["dirty"] == false) }) { break Ok(()) }
            if since.elapsed() >= limit {
                break Err(json!({
                    "error": format!("SolidCraft has unsaved edits from the person{}, and they have not answered for {}. Nothing was done. {}", name.as_ref().map_or(String::new(), |n| format!(" in {n}")), minutes(limit), self.elsewhere()),
                    "coedit": {"blocked": "no_answer", "file": a.file},
                }))
            }
        };
        coedit_gate(&asking.root).leave(asking.ticket.request);
        self.publish_coedit(Value::Null).await;
        out
    }
    fn elsewhere(&self) -> String { format!("You can work without touching it: {p}new_design and {p}open {{path}} use a tab of their own and never wait for it.", p = h::PREFIX) }

    /// Fail-closed check against all open SolidCraft tabs (including inactive ones) so an agent
    /// write, replace, or checkpoint restore can never clobber an unsaved inactive tab on disk.
    /// `ours`: the design whose unsaved edits are the agent's own.
    async fn check_inactive_dirty_targets(&self, targets: &[String], ours: Option<&str>) -> Result<(), Value> {
        if targets.is_empty() {
            return Ok(());
        }
        let root_str = self.root.to_string_lossy().into_owned();
        let unsaved = crate::solidcraft::embed::unsaved_docs_checked(&root_str)
            .await
            .map_err(|why| json!({"error": why, "coedit": {"blocked": "busy"}}))?;
        if unsaved.is_empty() {
            return Ok(());
        }
        for t in targets {
            let t_norm = crate::files::kicad::canonical::same_file(t);
            if ours.is_some_and(|o| crate::files::kicad::canonical::same_file(o) == t_norm) { continue }
            if unsaved.iter().any(|u| crate::files::kicad::canonical::same_file(u) == t_norm) {
                return Err(json!({
                    "error": format!("SolidCraft has unsaved edits in open tab {t}. Ask the person to save that tab before overwriting or replacing it."),
                    "coedit": {"blocked": "unsaved_user_edits", "file": t},
                }));
            }
        }
        Ok(())
    }

    fn index_path(&self) -> PathBuf { self.dir.join("checkpoints.json") }
    /// The checkpoints as shown and counted: none when their list cannot be read.
    pub fn checkpoints(&self) -> Vec<Checkpoint> { self.read_checkpoints().unwrap_or_default() }
    /// The checkpoints for whoever writes the list back or restores from it: a list that is there and cannot be read is an error, never an empty one.
    fn read_checkpoints(&self) -> Result<Vec<Checkpoint>, String> {
        let p = self.index_path(); let why = |e: String| format!("the list of checkpoints {} could not be read, so it is left as it is: {e}", p.display());
        match crate::kept::read(&p).map_err(|e| why(e.to_string()))? { None => Ok(vec![]), Some(b) => serde_json::from_slice(&b).map_err(|e| why(e.to_string())) }
    }
    fn ck_file(&self, id: u64) -> PathBuf { self.dir.join(format!("{id}.sc")) }
    fn put_index(&self, v: &[Checkpoint]) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        crate::agents::bundled::put(&self.index_path(), &serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
    /// Copies the design's file as it is on disk into the session's folder. None: nothing new to keep (no file yet, or the same bytes as
    /// the newest checkpoint of that file).
    pub fn checkpoint_file(&self, file: &str, note: &str, force: bool) -> Result<Option<Checkpoint>, String> {
        if crate::copy::on() { return Ok(None) }
        let Ok(bytes) = std::fs::read(file) else { return Ok(None) };
        let hash = sha(&bytes); let mut all = self.read_checkpoints()?;
        if !force && all.iter().rev().find(|c| c.file == file).map_or(false, |c| c.hash == hash) { return Ok(None) }

        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let mut last = all.iter().map(|c| c.id).max().unwrap_or(0);
        for entry in std::fs::read_dir(&self.dir).map_err(|e| e.to_string())? {
            let name = entry.map_err(|e| e.to_string())?.file_name();
            if let Some(n) = name.to_str().and_then(|s| s.strip_suffix(".sc")).and_then(|s| s.parse::<u64>().ok()) { last = last.max(n) }
        }
        let id = last.checked_add(1).ok_or("no checkpoint number available")?;
        // A restored or missing index can be behind the files already here.
        use std::io::Write;
        let p = self.ck_file(id);
        let mut out = std::fs::File::create_new(&p).map_err(|e| format!("the checkpoint could not be written: {e}"))?;
        let written = out.write_all(&bytes);
        drop(out);
        if let Err(e) = written { let _ = std::fs::remove_file(&p); return Err(format!("the checkpoint could not be written: {e}")) }
        let ck = Checkpoint { id, at: now(), file: file.to_string(), note: note.chars().take(200).collect(), bytes: bytes.len() as u64, hash };
        all.push(ck.clone());
        let ids: Vec<u64> = all.iter().map(|c| c.id).collect();
        let gone = h::prune(&ids);
        all.retain(|c| !gone.contains(&c.id));
        if let Err(e) = self.put_index(&all) { let _ = std::fs::remove_file(&p); return Err(e) }
        for old in gone { let _ = std::fs::remove_file(self.ck_file(old)); }
        Ok(Some(ck))
    }
    /// Puts checkpoint `id` (the newest when None) back as its design file, keeping what is there now as a checkpoint of its own.
    fn restore_file(&self, id: Option<u64>) -> Result<(Checkpoint, Option<Checkpoint>), String> {
        if crate::copy::on() { return Err(crate::copy::HOME_ONLY.into()) }
        let all = self.read_checkpoints()?;
        let ck = match id { Some(i) => all.iter().find(|c| c.id == i), None => all.last() }.cloned().ok_or_else(|| match id { Some(i) => format!("no checkpoint {i} (solidcraft_checkpoint {{action:\"list\"}} shows them)"), None => "there is no checkpoint yet".to_string() })?;
        let bytes = std::fs::read(self.ck_file(ck.id)).map_err(|e| format!("checkpoint {} is gone: {e}", ck.id))?;
        let kept = self.checkpoint_file(&ck.file, &format!("before restoring checkpoint {}", ck.id), false)?;
        crate::agents::bundled::put(Path::new(&ck.file), &bytes).map_err(|e| format!("{} could not be written: {e}", ck.file))?;
        Ok((ck, kept))
    }

    fn want(&self, seam: &Seam) -> Mode {
        let root = self.root.to_string_lossy();
        match (seam.control)(&root) { Some((port, token)) if !self.is_apart(&crate::solidcraft::embed::open_file_of(&root)) => Mode::Bridged { port, token }, _ => Mode::Headless }
    }
    /// Whether the agents' design is another one than `shown`. The window showing theirs brings them together again.
    fn is_apart(&self, shown: &str) -> bool { self.apart.lock().unwrap().as_deref().is_some_and(|mine| mine.is_empty() || !crate::solidcraft::embed::same_path(mine, shown)) }
    /// Whether the tools act on SolidCraft's window now.
    pub fn in_window(&self, seam: &Seam) -> bool { matches!(self.want(seam), Mode::Bridged { .. }) }

    /// What a call means for the person's view: Ok(true) when it opens a design other than the one on show, which is then done apart
    /// from the window; Err for a call that could only be done by moving the window.
    fn moves_view(&self, seam: &Seam, tool: &str, args: &Value) -> Result<Option<String>, Value> {
        let root = self.root.to_string_lossy();
        let shown = crate::solidcraft::embed::open_file_of(&root);
        if shown.is_empty() || (seam.control)(&root).is_none() { return Ok(None) }
        if h::starts_design(tool, args) { return Ok(Some(String::new())) }
        if h::opens_file(tool, args) {
            let path = args.get("path").or_else(|| args.pointer("/params/path")).and_then(Value::as_str).unwrap_or("");
            if path.is_empty() { return Ok(None) }
            if crate::solidcraft::embed::same_path(path, &shown) { *self.apart.lock().unwrap() = None; return Ok(None) }
            return Ok(Some(path.to_string()))
        }
        if h::moves_window(tool, args) && !self.is_apart(&shown) {
            return Err(json!({"error": format!("This would change the design the person has on show ({shown}), so nothing was done. Call {p}open {{path}} or {p}new_design first: with another design on show they work apart from the window. To show the person a design they asked for, call mech_tab.", p = h::PREFIX)}))
        }
        Ok(None)
    }

    /// A live child in the mode this moment calls for. A new headless one reopens the design. Says what it did in `notes`.
    async fn ensure(&self, seam: &Seam, inner: &mut Inner, notes: &mut Vec<String>) -> Result<(), String> {
        let want = self.want(seam);
        if let Some(c) = inner.client.as_ref().filter(|_| inner.closed.is_none()) { if c.alive() && c.mode == want {
            // Switch to a newly installed CLI without dropping an unsaved headless design.
            if (seam.cli)().as_ref() == Some(&c.program) || (want == Mode::Headless
                && Self::probe_inspect(c).await.is_none_or(|i| i["dirty"] != false)) { return Ok(()) }
        } }
        let had = inner.client.take();
        let Some(program) = (seam.cli)() else { return Err(format!("{}. Tell the person and offer this link on its own line: [Open Settings › Editors](backplane://settings/cad) (opening a CAD file in the viewer offers the same install). Nothing was done.", crate::solidcraft::runtime::unusable().unwrap_or("SolidCraft is not installed on this machine yet".into()))) };
        let _ = std::fs::create_dir_all(&self.dir);
        let spawn = Spawn { program, mode: want.clone(), allow: vec![self.root.clone(), self.dir.clone()], env: self.env.clone() };
        let c = Client::start(&spawn, START).await?;
        if let Some(old) = had { if old.mode != want { notes.push(match &want {
            Mode::Bridged { .. } => "SolidCraft is now open on this project: these tools act on the design in its window, and the person sees each change.".to_string(),
            Mode::Headless if self.apart.lock().unwrap().is_some() => apart_note(&self.root),
            Mode::Headless => "SolidCraft's window was closed: the session is headless again, on the design's last saved file.".to_string() }) } }
        let was = inner.closed.clone();
        if was.is_some() && want != Mode::Headless { notes.push("SolidCraft is now open on this project: these tools act on the design in its window, and the person sees each change.".into()); inner.closed = None }
        if let (Some(was), Mode::Headless, Some(p)) = (was, &want, inner.design.clone().filter(|p| Path::new(p).is_file())) {
            // the same file again, as if the program had never been closed
            let why = match c.call("open", &json!({"path": p}), self.budget("open", Class::Replace)).await { Ok(r) if !client::is_error(&r) => None, Ok(r) => Some(client::first_text(&r)), Err(e) => Some(client::say(&e)) };
            if let Some(why) = why { c.kill(); return Err(format!("SolidCraft was closed after {} without use, and {p} could not be opened again: {why}. Nothing was done. {}checkpoint lists the earlier states of the file.", minutes(was.after), h::PREFIX)) }
            inner.on_disk = crate::solidcraft::embed::snapshot_file_stamp(&p);
            if !inner.on_disk.as_ref().is_some_and(|now| now.same_content(&was.file)) { notes.push(format!("{p} was changed by someone else while SolidCraft was closed ({} without use): this is the design as the file has it now.", minutes(was.after))) }
            inner.closed = None; inner.lost = Some(was);
        } else if want == Mode::Headless && inner.closed.is_none() {
            if let Some(p) = inner.design.clone().or_else(|| inner.source.clone()).filter(|p| Path::new(p).is_file()) {
                match c.call("open", &json!({"path": p}), self.budget("open", Class::Replace)).await {
                    Ok(r) if !client::is_error(&r) => notes.push(format!("The session was started on {p}.")),
                    Ok(r) => notes.push(format!("The session was started, but {p} could not be reopened: {}", client::first_text(&r))),
                    Err(e) => notes.push(format!("The session was started, but {p} could not be reopened: {}", client::say(&e))),
                }
            }
        }
        let c = Arc::new(c); *self.live.lock().unwrap() = Arc::downgrade(&c);
        inner.client = Some(c);
        Ok(())
    }

    /// The program was closed for want of use and the design's file has gone since: nothing may act on an empty design in its place.
    fn vanished(&self, seam: &Seam, inner: &Inner) -> Option<String> {
        if self.want(seam) != Mode::Headless { return None }
        let (was, p) = (inner.closed.as_ref()?, inner.design.as_ref()?);
        (!Path::new(p).is_file()).then(|| format!("{p} is no longer there: it was moved or deleted while SolidCraft was closed ({} without use). Nothing was done. Open another design, or put this one back with {}checkpoint {{action:\"restore\"}}.", minutes(was.after), h::PREFIX))
    }

    /// One call by `thread` begins. The answer's last act is to drop this.
    pub fn using(self: &Arc<Self>, thread: &str) -> Using {
        let mut u = self.used.lock().unwrap(); u.calls += 1; u.last = Some(Instant::now()); if !thread.is_empty() { u.threads.insert(thread.to_string()); }
        drop(u); Using(self.clone())
    }
    /// True once for each time somebody must begin to watch this session's program (`close_idle`).
    pub fn watch(&self) -> bool { !std::mem::replace(&mut self.used.lock().unwrap().watched, true) }

    /// Closes the headless program when no call came for `limit`, none runs or waits, no turn that used it still runs (`turns`), and
    /// closing loses nothing but its undo steps: the design has a file, is saved, and that file is the one the program knows.
    pub async fn close_idle<F: std::future::Future<Output = bool>>(&self, limit: Duration, turns: impl FnOnce(Vec<String>) -> F) -> Idle {
        let again = IDLE_AGAIN.min(limit);
        let threads = { let u = self.used.lock().unwrap();
            let since = u.last.map_or(limit, |t| t.elapsed());
            if u.calls > 0 { return Idle::Wait(again) } if since < limit { return Idle::Wait(limit - since) }
            u.threads.iter().cloned().collect::<Vec<_>>() };
        if turns(threads).await { return Idle::Wait(again) }
        let Ok(mut guard) = self.inner.try_lock() else { return Idle::Wait(again) }; let inner = &mut *guard;
        // (a call that comes from here on waits for `inner`, and finds the program closed)
        let left = |s: &Self| { let mut u = s.used.lock().unwrap(); if u.calls > 0 { return Idle::Wait(again) } u.watched = false; u.threads.clear(); Idle::Nothing };
        let Some(c) = inner.client.as_ref().filter(|c| c.alive()) else { return left(self) };
        if c.mode != Mode::Headless { return Idle::Wait(again) }
        let busy = c.call("running", &json!({}), PROBE).await.ok().and_then(|r| client::first_json(&r)).is_none_or(|r| r["running"].as_array().is_none_or(|a| !a.is_empty()));
        let Some(i) = Self::probe_inspect(c).await else { return Idle::Wait(again) };
        let saved = i["dirty"] == false && i["path"].as_str().is_some_and(|p| inner.design.as_deref() == Some(p));
        let file = inner.design.as_deref().and_then(crate::solidcraft::embed::snapshot_file_stamp);
        let (Some(known), Some(file)) = (&inner.on_disk, file) else { return Idle::Wait(again) };
        if busy || !saved || !known.same_content(&file) || self.used.lock().unwrap().calls > 0 { return Idle::Wait(again) }
        let undo = ["undo", "redo"].iter().any(|k| i[*k].as_u64().unwrap_or(0) > 0) || inner.lost.as_ref().is_some_and(|l| l.undo);
        inner.closed = Some(Closed { after: limit, file, undo }); inner.lost = None;
        if let Some(c) = inner.client.take() { c.close(CLOSE).await }
        match left(self) { Idle::Nothing => Idle::Closed, wait => wait }
    }

    /// The upstream tool list (a child is started for it when none runs).
    pub async fn tools(&self, seam: &Seam) -> Result<Vec<Value>, String> {
        let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let mut notes = vec![];
        self.ensure(seam, inner, &mut notes).await?;
        inner.client.as_ref().unwrap().tools(PROBE).await.map_err(|e| client::say(&e))
    }

    async fn probe_inspect(c: &Client) -> Option<Value> {
        c.call("inspect_design", &json!({"measure":false,"sketches":false,"timeline":"summary","bodies":"names","joints":false}), PROBE)
            .await.ok().filter(|r| !client::is_error(r)).and_then(|r| client::first_json(&r))
    }

    // The BOM and naming template determine the files. Ask the same runtime that will write
    // them, so every STEP goes through the snapshot, review and inactive-tab guards.
    async fn part_outputs(c: &Client, args: &Value) -> Result<Vec<String>, String> {
        let mut params = args["params"].clone();
        if !params.is_object() { return Err("file.export_parts requires params with a folder".into()) }
        params["dry_run"] = json!(true);
        let mut request = json!({"command":"file.export_parts","params":params});
        if let Some(doc) = args.get("document") { request["document"] = doc.clone() }
        let plan = c.call("execute", &request, PROBE)
            .await.map_err(|e| client::say(&e))?;
        if client::is_error(&plan) { return Err(client::first_text(&plan)) }
        let plan = client::first_json(&plan).filter(|p| p["dry_run"] == true).ok_or("Missing SolidCraft export preview")?;
        if plan["problems"].as_array().is_some_and(|a| !a.is_empty()) {
            return Err(format!("Cannot export parts: {}", plan["problems"]));
        }
        let files = plan["files"].as_array().filter(|a| !a.is_empty()).ok_or("No parts to export")?;
        files.iter().map(|f| f["path"].as_str().filter(|p| crate::plat::fs::is_abs(p))
            .map(str::to_owned).ok_or_else(|| "Missing STEP path in SolidCraft export preview".into())).collect()
    }

    async fn probe_measure(c: &Client) -> Option<Value> {
        c.call("measure", &json!({"summary":true}), PROBE)
            .await.ok().filter(|r| !client::is_error(r)).and_then(|r| client::first_json(&r))
    }

    async fn probe(c: &Client) -> (Option<Value>, Option<Value>) {
        // Pipeline inspect_design and measure concurrently over the multiplexed JSON-RPC Client.
        tokio::join!(Self::probe_inspect(c), Self::probe_measure(c))
    }

    /// A stalled or dead child is replaced; what the agent is told of it.
    async fn recover(&self, seam: &Seam, inner: &mut Inner, tool: &str, class: Class, stalled: bool, detail: &str) -> Value {
        let old = inner.client.take(); inner.restarts += 1;
        let mode = old.as_ref().map(|c| c.mode.clone()).unwrap_or(Mode::Headless);
        let mut rec = serde_json::Map::new();
        if let Some(c) = &old {
            if stalled { if let Mode::Bridged { .. } = &mode {
                // the app goes on with the request: ask it to stop, through a server of our own (the stalled one answers nothing)
                if let Some(program) = (seam.cli)() {
                    if let Ok(side) = Client::start(&Spawn { program, mode: mode.clone(), allow: vec![self.root.clone()], env: self.env.clone() }, START).await {
                        let said = side.call("cancel", &json!({}), self.budget("cancel", Class::Control)).await.map(|r| client::first_text(&r)).unwrap_or_else(|e| client::say(&e));
                        rec.insert("cancel".into(), json!(said)); side.kill();
                    }
                }
            } }
            c.kill();
        }
        drop(old);
        let mut notes = vec![];
        let started = self.ensure(seam, inner, &mut notes).await;
        rec.insert("session".into(), json!(match &started { Ok(()) => "restarted".to_string(), Err(e) => format!("could not be restarted: {e}") }));
        let changing = matches!(class, Class::Edit | Class::Replace | Class::Write);
        let design = match (&mode, &inner.design) {
            (Mode::Bridged { .. }, _) => "The design is the one in SolidCraft's window: the call may or may not have been applied there.".to_string(),
            (Mode::Headless, Some(p)) => format!("The design was reopened from its last save ({p}): {}.", if changing { "the change this call was making is not in it" } else { "nothing was lost" }),
            (Mode::Headless, None) => match &inner.source { Some(p) => format!("The design had never been saved as a .sc file: it was reopened from {p}, and the edits made since are lost."), None => "The design had never been saved: the session starts empty.".to_string() },
        };
        rec.insert("design".into(), json!(design));
        if !notes.is_empty() { rec.insert("notes".into(), json!(notes)); }
        let what = if stalled { format!("{}{tool} did not answer within {} s: the kernel stalled on it and the session was replaced", h::PREFIX, self.budget(tool, class).as_secs()) } else { format!("SolidCraft's MCP server ended during {}{tool} ({detail}) and was replaced", h::PREFIX) };
        json!({"error": what, "recovery": Value::Object(rec),
            "next": format!("Call {p}summary to see the design as it is now before sending any change again. If the same call stalls twice, it is the geometry: make the step smaller (fewer edges in a fillet, a simpler profile, a coarser export quality) or take another route.", p = h::PREFIX)})
    }

    /// One upstream tool call, with everything the harness does around it.
    pub async fn call(&self, seam: &Seam, tool: &str, args: &Value, guard: &Guard) -> (bool, Value) {
        self.call_on(seam, tool, args, guard, None).await
    }

    /// A pane submission is bound to the displayed design. Never follow a tab switch into
    /// another design or fall back to a headless session if the pane closed while queued.
    pub(super) async fn call_on(&self, seam: &Seam, tool: &str, args: &Value, guard: &Guard, pane_file: Option<&str>) -> (bool, Value) {
        let expanded;
        let args = if tool == "batch" && args.get("path").is_some() {
            let (root, dir, request) = (self.root.clone(), self.dir.clone(), args.clone());
            expanded = match tokio::task::spawn_blocking(move || read_batch(&root, &dir, request)).await {
                Ok(Ok(v)) => v,
                Ok(Err(why)) => return fail(json!({"error":why})),
                Err(e) => return fail(json!({"error":format!("Cannot read the batch: {e}")})),
            };
            &expanded
        } else { args };
        // about a call that runs: never waits behind it
        if h::class(tool, args) == Class::Control && self.inner.try_lock().is_err() {
            let live = self.live.lock().unwrap().upgrade().filter(|c| c.alive());
            if let Some(c) = live {
                return match c.call(tool, args, self.budget(tool, Class::Control)).await {
                    Ok(r) => (!client::is_error(&r), json!({"$content": r.get("content").cloned().unwrap_or(json!([]))})),
                    Err(e) => fail(json!({"error": client::say(&e)})),
                }
            }
        }
        let mut notes = vec![]; let mut answered = false;
        loop {
            let mut ask = None;
            let out = self.attempt(seam, tool, args, guard, pane_file, answered, &mut notes, &mut ask).await;
            let Some(a) = ask else { return out };
            if let Err(why) = self.wait_for_person(seam, a).await { return fail(noted(why, &notes)) }
            answered = true;
        }
    }

    /// One try of `call_on`. `ask` set: the person has unsaved edits in the way, and nothing was done.
    #[allow(clippy::too_many_arguments)]
    async fn attempt(&self, seam: &Seam, tool: &str, args: &Value, guard: &Guard, pane_file: Option<&str>, answered: bool, notes: &mut Vec<String>, ask: &mut Option<Ask>) -> (bool, Value) {
        let mut guard_ = self.inner.lock().await; let inner = &mut *guard_;
        if pane_file.is_some() {
            // the person's own script runs in their window; the agents' design apart from it is as it was afterwards
            let Some(mine) = self.apart.lock().unwrap().take() else { return self.attempt_on(inner, seam, tool, args, guard, pane_file, answered, notes, ask).await };
            let kept = (inner.client.take(), inner.design.take(), inner.source.take(), inner.on_disk.take(), inner.edits_since_look);
            let out = self.attempt_on(inner, seam, tool, args, guard, pane_file, answered, notes, ask).await;
            if let Some(c) = inner.client.take() { c.kill() }
            *self.live.lock().unwrap() = kept.0.as_ref().map(Arc::downgrade).unwrap_or_default();
            (inner.client, inner.design, inner.source, inner.on_disk, inner.edits_since_look) = kept;
            *self.apart.lock().unwrap() = Some(mine);
            return out
        }
        let was = self.apart.lock().unwrap().clone();
        let goes = match self.moves_view(seam, tool, &h::resolve_paths(&self.root, tool, args)) { Ok(g) => g, Err(v) => return fail(v) };
        let Some(to) = goes else {
            let out = self.attempt_on(inner, seam, tool, args, guard, pane_file, answered, notes, ask).await;
            // (Save As, or the first save of a new design)
            if let Some(a) = self.apart.lock().unwrap().as_mut() { if let Some(d) = inner.design.as_ref().or(inner.source.as_ref()) { *a = d.clone() } }
            return out
        };
        // leaving the window: its design stays there, and is not opened again here
        let from = was.is_none().then(|| (inner.design.take(), inner.source.take(), inner.on_disk.take()));
        *self.apart.lock().unwrap() = Some(to);
        let out = self.attempt_on(inner, seam, tool, args, guard, pane_file, answered, notes, ask).await;
        if !out.0 {
            // nothing was opened: the tools are where they were
            *self.apart.lock().unwrap() = was;
            if let Some(f) = from { (inner.design, inner.source, inner.on_disk) = f }
        } else if let Some(d) = inner.design.as_ref().or(inner.source.as_ref()) { *self.apart.lock().unwrap() = Some(d.clone()) }
        out
    }
    #[allow(clippy::too_many_arguments)]
    async fn attempt_on(&self, inner: &mut Inner, seam: &Seam, tool: &str, args: &Value, guard: &Guard, pane_file: Option<&str>, answered: bool, notes: &mut Vec<String>, ask: &mut Option<Ask>) -> (bool, Value) {
        if h::active_design_only(tool) && args.get("document").is_some() {
            return fail(json!({"error":"Use design to target a project file instead of document."}));
        }
        // Earlier batch steps can change the BOM, so the output list cannot be known up front.
        if tool == "batch" && h::batch_tools(args).any(|(name, a)|
            h::command(name, a) == "file.export_parts" && a["params"]["dry_run"] != true) {
            return fail(json!({"error":"Send file.export_parts separately after the batch so Backplane can check each STEP path."}));
        }
        let preview = tool == "run_script" && args["dry_run"] == true;
        let mut args = h::resolve_paths(&self.root, tool, args); let class = h::class(tool, &args);
        if crate::copy::on() && h::writes_files(tool, &args) { return fail(json!({"error": crate::copy::HOME_ONLY})) }
        let _busy = self.busy(inner, tool);
        if class != Class::Replace && !h::about_program(tool) { if let Some(why) = self.vanished(seam, inner) { return fail(json!({"error": why})) } }
        if let Some(prev) = self.interrupted.lock().unwrap().take() { notes.push(format!("The earlier {}{prev} call was interrupted before it answered: it may or may not have been applied. Check the design ({}summary) before relying on it.", h::PREFIX, h::PREFIX)) }
        if let Err(e) = self.ensure(seam, inner, notes).await { return fail(json!({"error": e})) }
        let changing = matches!(class, Class::Edit | Class::Replace);
        let saves_open_doc = tool == "save"
            || (matches!(tool, "execute" | "call_command")
                && matches!(
                    args.get(if tool == "execute" { "command" } else { "id" }).and_then(Value::as_str),
                    Some("file.save" | "file.save_as")
                ));
        let is_bridged = inner.client.as_ref().is_some_and(|c| matches!(c.mode, Mode::Bridged { .. }));
        // Fail-closed dirty-buffer gate in bridged mode: never clobber, replace, or silently auto-save unsaved user edits.
        // `expected_active_doc`: `Some((path, doc_id))` captures the active document identity (including `doc_id` for
        // unbacked imports) validated before acquiring `root_locks.docs` so tab switches (even between two unbacked
        // imports) are detected for Edit/Replace/Write/Save.
        let root_str_pre = self.root.to_string_lossy().into_owned();
        // A call that leaves the open design as it is needs nobody's leave: SolidCraft opens every file in a tab of its own. Only
        // older runtimes can replace a dirty design with an empty one, so explicitly request a new tab there too.
        let mut keeps = is_bridged && h::switches_tab(tool, &args);
        if is_bridged && h::starts_design(tool, &args) {
            let clean = h::is_in_new_tab(tool, &args) || matches!(Self::probe_dirty_bridged(inner.client.as_ref().unwrap(), None, None).await, Ok((_, false)));
            if !clean { args = h::in_new_tab(tool, args) }
            keeps = h::is_in_new_tab(tool, &args);
        }
        let changes_open = (changing && !keeps) || saves_open_doc;
        // the design whose unsaved edits are the agent's own
        let mut ours: Option<String> = None;
        let expected_active_doc: Option<(Option<String>, Option<String>)> = if changes_open && is_bridged {
            match self.gate_bridged_dirty(inner, tool, pane_file.is_some(), answered, ask).await {
                Ok((p, mine)) => match Self::resolve_doc_identity(inner.client.as_ref().unwrap(), &root_str_pre, p).await {
                    Ok(ident) => { if mine { ours = ident.0.clone() } Some(ident) }
                    Err(why) => return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), notes)),
                },
                Err(blocked) => return fail(noted(blocked, notes)),
            }
        } else if class == Class::Write && is_bridged {
            let c = inner.client.as_ref().unwrap();
            let Some(j) = Self::probe_inspect(c).await else {
                return fail(noted(json!({"error": "could not verify active SolidCraft document before write", "coedit": {"blocked": "busy"}}), notes));
            };
            let p = j.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
            match Self::resolve_doc_identity(c, &root_str_pre, p).await {
                Ok(ident) => Some(ident),
                Err(why) => return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), notes)),
            }
        } else {
            None
        };
        if let Some(target) = pane_file {
            let active = expected_active_doc.as_ref().and_then(|(path, _)| path.as_deref());
            if !active.is_some_and(|p| crate::solidcraft::embed::same_path(p, target)) {
                return fail(json!({"error":"The active design changed. Reopen Code Mode on the intended file."}));
            }
        }
        // the turn's snapshot of the project files this call writes (the design's own file, saved after an edit; a save's or export's target)
        let mut touched = h::written_paths(tool, &args);
        let mut export_revision = None;
        if class == Class::Write && h::command(tool, &args) == "file.export_parts" {
            let c = inner.client.as_ref().unwrap();
            if is_bridged {
                let Some(rev) = Self::bound(c).await else { return fail(json!({"error":"Cannot verify the assembly revision"})) };
                if args.get("document").is_some_and(|d| d.as_str() != Some(rev.0.as_str())) {
                    return fail(json!({"error":"Use design to export parts from the active assembly."}));
                }
                args["document"] = json!(rev.0);
                export_revision = Some(rev);
            }
            match Self::part_outputs(c, &args).await {
                Ok(files) => touched.extend(files),
                Err(why) => return fail(json!({"error":why})),
            }
        }
        let sandboxed = inner.client.as_ref().is_some_and(|c| crate::solidcraft::flatpak::sandboxed(&c.program));
        for p in &touched {
            if sandboxed && ![&self.root, &self.dir].iter().any(|d| crate::solidcraft::embed::path_under(p, &d.to_string_lossy())) {
                return fail(json!({"error": format!("{}. Nothing was done.", crate::solidcraft::flatpak::unseen(p))}));
            }
            if !std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()) {
                if let Err(why) = crate::files::fm::check_win_under(&self.root, p) {
                    return fail(json!({"error": why}));
                }
            }
        }
        let mut project_files = touched.clone();
        if changing && !preview { project_files.extend(inner.design.clone()) }
        let mut tab_targets = if keeps { vec![] } else { project_files.clone() };
        if class == Class::Replace && !keeps {
            if let Some(p) = args.get("path").or_else(|| args.pointer("/params/path")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                tab_targets.push(p.to_string());
            }
        }
        // (apart from the window too: the file may be open in a tab of it)
        if (is_bridged || self.apart.lock().unwrap().is_some()) && !tab_targets.is_empty() {
            if let Err(blocked) = self.check_inactive_dirty_targets(&tab_targets, ours.as_deref()).await {
                return fail(noted(blocked, notes));
            }
        }
        project_files.retain(|p| Path::new(p).starts_with(&self.root));
        if !project_files.is_empty() { if let Err(why) = guard(project_files).await { return fail(json!({"error": why})) } }
        let mut ck = None;
        if changing && !preview { if let Some(f) = inner.design.clone() { match self.checkpoint_file(&f, &format!("before {tool}"), false) { Ok(c) => ck = c, Err(e) => notes.push(e) } } }
        let mut coedit_clear = CoeditClear::new(self.hub.clone(), self.root.to_string_lossy().into_owned());
        if changing && is_bridged && pane_file.is_none() {
            coedit_clear.arm();
            self.publish_coedit(json!({
                "state": "editing",
                "tool": tool,
                "file": inner.design.as_deref().unwrap_or(""),
            })).await;
        }
        let flight = InFlight::new(&self.interrupted, tool, matches!(class, Class::Edit | Class::Replace | Class::Write));
        let root_str = self.root.to_string_lossy().into_owned();
        let open_target = (tool == "open"
            || (tool == "execute" && args["command"] == "doc.open")
            || (tool == "call_command" && args["id"] == "doc.open"))
            .then(|| args.get("path").or_else(|| args.pointer("/params/path")).and_then(Value::as_str).map(str::to_string))
            .flatten()
            .filter(|s| !s.is_empty());
        // In bridged mode with a live embedded SolidCraft pane, calling `doc.open` on a file that is
        // already open and changed on disk would leave stale geometry in the GUI tab (for `.sc`) or
        // pile up duplicate import tabs (for `.step`/mesh). Route same-path reload through `embed::reload_file`.
        let reloaded_via_embed = if is_bridged {
            if let (Some(ref hub), Some(ref target)) = (&self.hub, &open_target) {
                if crate::solidcraft::embed::is_live(&root_str)
                    && crate::solidcraft::embed::same_path(&crate::solidcraft::embed::open_file_of(&root_str), target)
                    && crate::solidcraft::embed::is_disk_changed(&root_str, target)
                {
                    let exp_doc_id = expected_active_doc.as_ref().and_then(|(_, id)| id.as_deref());
                    let exp_path_mismatch = expected_active_doc
                        .as_ref()
                        .and_then(|(p, _)| p.as_deref())
                        .is_some_and(|p| {
                            crate::files::kicad::canonical::same_file(p) != crate::files::kicad::canonical::same_file(target)
                        });
                    if exp_path_mismatch {
                        Some(Err(format!("SolidCraft switched active document before reloading {target}")))
                    } else {
                        match crate::solidcraft::embed::reload_file_expecting_active(hub, &root_str, target, exp_doc_id).await {
                            Ok(()) => Some(Ok(json!({"content": [{"type": "text", "text": json!({"reloaded": target}).to_string()}]}))),
                            Err(why) => Some(Err(why)),
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        let pre_open_stamp = if is_bridged {
            open_target.as_deref().and_then(crate::solidcraft::embed::snapshot_file_stamp)
        } else {
            None
        };
        let did_embed_reload = reloaded_via_embed.is_some();
        // Serialize bridged mutating RPCs (`Edit`, `Replace`, `Write`) AND their post-edit auto-save
        // against embed open/reload/watcher via `root_locks.docs` (strict lock order: Session::inner -> root_locks.docs).
        // Never held during `gate_bridged_dirty` (so `coedit_resolve` can acquire `docs` without deadlocking)
        // or when `reloaded_via_embed` ran (which acquires `docs` itself), and dropped before `sync_bridged_file` / `refresh_if_changed`.
        let docs_lock = (is_bridged
            && !did_embed_reload
            && matches!(class, Class::Edit | Class::Replace | Class::Write))
            .then(|| crate::solidcraft::embed::root_locks(&root_str));
        let mut docs_guard = match docs_lock.as_ref() {
            Some(l) => Some(l.docs.lock().await),
            None => None,
        };
        // Non-blocking TOCTOU re-validation under `root_locks.docs` right before mutating/replacing/writing:
        // guarantees no concurrent tab switch or user edit slipped in between pre-checks and acquiring `docs`.
        if is_bridged && !did_embed_reload && docs_guard.is_some() {
            let embed_live = crate::solidcraft::embed::is_live(&root_str);
            if changes_open {
                let (embed_file, baseline_rev, force_dirty) = match crate::solidcraft::embed::active_import_context_live(&root_str).await {
                    Ok(v) => v,
                    Err(why) => {
                        drop(docs_guard.take());
                        flight.done();
                        if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                        return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), notes));
                    }
                };
                let opened_hint = embed_file.or_else(|| inner.source.clone());
                let c = inner.client.as_ref().unwrap();
                match Self::probe_dirty_bridged(c, opened_hint.as_deref(), baseline_rev).await {
                    Ok((now_path, d)) if (d || (force_dirty && now_path.is_none())) && !Self::is_ours(inner, c).await => {
                        drop(docs_guard.take());
                        flight.done();
                        if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                        let f = now_path.or_else(|| expected_active_doc.as_ref().and_then(|(p, _)| p.clone())).unwrap_or_default();
                        return fail(noted(json!({"error": "SolidCraft gained unsaved local edits before this call ran; ask the person to save first.", "coedit": {"blocked": "unsaved_user_edits", "file": f}}), notes));
                    }
                    Ok((now_path, _)) => {
                        if let Some(ref exp) = expected_active_doc {
                            let actual = match Self::resolve_doc_identity(c, &root_str, now_path).await {
                                Ok(v) => v,
                                Err(why) => {
                                    drop(docs_guard.take());
                                    flight.done();
                                    if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                                    return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), notes));
                                }
                            };
                            if !Self::active_doc_matches(exp, &actual, embed_live) {
                                drop(docs_guard.take());
                                flight.done();
                                if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                                let label = exp.0.as_deref().unwrap_or("active import");
                                return fail(noted(json!({"error": format!("SolidCraft switched away from {label} before {tool} ran; retry on the active design."), "coedit": {"blocked": "busy", "file": exp.0.as_deref().unwrap_or("")}}), notes));
                            }
                        }
                    }
                    Err(why) => {
                        drop(docs_guard.take());
                        flight.done();
                        if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                        return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), notes));
                    }
                }
            } else if let Some(ref exp) = expected_active_doc {
                // Non-save Class::Write (e.g. export): confirm active document (including unbacked doc_id) did not switch.
                let c = inner.client.as_ref().unwrap();
                let Some(j) = Self::probe_inspect(c).await else {
                    drop(docs_guard.take());
                    flight.done();
                    if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                    return fail(noted(json!({"error": "could not verify active SolidCraft document before write", "coedit": {"blocked": "busy"}}), notes));
                };
                let now_path = j.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
                let actual = match Self::resolve_doc_identity(c, &root_str, now_path).await {
                    Ok(v) => v,
                    Err(why) => {
                        drop(docs_guard.take());
                        flight.done();
                        if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                        return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), notes));
                    }
                };
                if !Self::active_doc_matches(exp, &actual, embed_live) {
                    drop(docs_guard.take());
                    flight.done();
                    if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                    let label = exp.0.as_deref().unwrap_or("active import");
                    return fail(noted(json!({"error": format!("SolidCraft switched away from {label} before {tool} ran; retry on the active design."), "coedit": {"blocked": "busy", "file": exp.0.as_deref().unwrap_or("")}}), notes));
                }
            }
            if !tab_targets.is_empty() {
                if let Err(blocked) = self.check_inactive_dirty_targets(&tab_targets, ours.as_deref()).await {
                    drop(docs_guard.take());
                    flight.done();
                    if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                    return fail(noted(blocked, notes));
                }
            }
        }
        if let Some(target) = pane_file {
            if crate::solidcraft::embed::is_disk_changed(&root_str, target) || !Path::new(target).is_file() {
                flight.done();
                return fail(json!({"error":"The design changed on disk. Reload it before running Code Mode."}));
            }
        }
        if export_revision.is_some() && Self::bound(inner.client.as_ref().unwrap()).await != export_revision {
            flight.done();
            return fail(json!({"error":"The assembly changed during the export preview. Retry on the intended design."}));
        }
        let got = match reloaded_via_embed {
            Some(Ok(r)) => Ok(r),
            Some(Err(why)) => {
                drop(docs_guard.take());
                flight.done();
                if coedit_clear.armed {
                    coedit_clear.disarm();
                    self.publish_coedit(Value::Null).await;
                }
                return fail(noted(json!({"error": why}), notes));
            }
            None => {
                let c = inner.client.clone().unwrap();
                let before = if is_bridged && changing { Self::bound(&c).await.map(|(doc, _)| doc) } else { None };
                inner.going_on = before.clone().or(inner.going_on.take());
                let mut sent = Sent(before.is_some().then(|| self.inner.clone()));
                let got = c.call(tool, &args, self.budget(tool, class)).await;
                let said = got.as_ref().ok().map(client::first_text).unwrap_or_default();
                if h::goes_on(&said) || matches!(got, Err(CallErr::Timeout | CallErr::Exited(_))) {
                    // `sent` finds out what it left once it has ended
                } else if before.is_some() {
                    inner.going_on = None; sent.0 = None;
                    // (a tab this call only switched to may hold the person's edits)
                    let made = got.is_ok() && !h::switches_tab(tool, &args) && (h::starts_design(tool, &args) || ["\"file.new\"", "\"new_design\""].iter().any(|n| args.to_string().contains(n)));
                    if !h::switches_tab(tool, &args) { Self::note_ours(inner, before.as_deref(), made).await }
                }
                got
            }
        };
        flight.done();
        let res = match got {
            Ok(r) => r,
            Err(CallErr::Rpc(m)) => { drop(docs_guard.take()); let mut v = json!({"error": m}); if let Some(n) = inner.repeats.record(tool, &args, false) { v["stuck"] = json!(h::repeat_advice(tool, n)) } return fail(noted(v, notes)) }
            Err(CallErr::Timeout) => { drop(docs_guard.take()); return fail(noted(self.recover(seam, inner, tool, class, true, "").await, notes)) }
            Err(CallErr::Exited(why)) => {
                drop(docs_guard.take());
                let told = self.recover(seam, inner, tool, class, false, &why).await;
                // a read loses nothing by being asked again of the new child
                let again = if matches!(class, Class::Read | Class::Look) { match &inner.client { Some(c) => c.call(tool, &args, self.budget(tool, class)).await.ok(), None => None } } else { None };
                match again { Some(r) => { notes.push("SolidCraft's MCP server had ended and was restarted before this answer.".into()); r } None => return fail(noted(told, notes)) }
            }
        };
        if is_bridged && h::goes_on(&client::first_text(&res)) {
            // nothing can be asked of the design until it is done, so there is no digest and no save now
            drop(docs_guard.take());
            if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
            let mut v = json!({"$content": res.get("content").cloned().unwrap_or(json!([]))});
            if changing { v["$content"].as_array_mut().unwrap().push(json!({"type":"text","text": json!({"backplane": {"next": format!("Not saved yet: when {p}pending says it is done, call {p}save.", p = h::PREFIX)}}).to_string()})) }
            return (!client::is_error(&res), v)
        }
        let ok = !client::is_error(&res);
        let mut blocks = res.get("content").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut bp = serde_json::Map::new();
        if let Some(n) = inner.repeats.record(tool, &args, ok) { bp.insert("stuck".into(), json!(h::repeat_advice(tool, n))); }
        if !ok { if let (Some(l), Some(want)) = (&inner.lost, h::needs_history(tool, &args)) { if l.undo || want == h::History::Checkpoint {
            bp.insert("why".into(), json!(format!("SolidCraft was closed after {} without use, and its undo steps and edit checkpoints went with it. The design itself is as it was saved. {p}checkpoint {{action:\"list\"}} shows the states Backplane kept before each change, {{action:\"restore\", id}} puts one back.", minutes(l.after), p = h::PREFIX)));
        } } }
        // A failed read can leave valid edits by explicit request. Keep the
        // error reply, but checkpointed edits still need the usual save and digest.
        // A failed/refused rollback must never trigger this path.
        let kept_edits = !ok && tool == "run_script" && args["rollback_on_read_error"] == false
            && args["rollback"] != false && client::first_json(&res).is_some_and(|r| {
                r["rolled_back"] == false && r.get("rollback_refused").is_none()
                    && r["note"].as_str().is_some_and(|n| n.starts_with("rollback_on_read_error: false"))
            });
        if (ok || kept_edits) && !preview { match class {
            Class::Look => inner.edits_since_look = 0,
            Class::Edit | Class::Replace | Class::Write => {
                let c = inner.client.as_ref().unwrap();
                // Pipeline `inspect_design` (+ immediate `save` on Class::Edit) concurrently with `measure`:
                // cuts 3 serial MCP round-trips down to max(inspect + save, measure).
                let save_budget = self.budget("save", Class::Write);
                let is_edit = class == Class::Edit;
                let inspect_and_save = async {
                    let mut i = Self::probe_inspect(c).await;
                    let path = i.as_ref().and_then(|i| i.get("path")).and_then(Value::as_str).map(str::to_string);
                    let mut saved_note: Option<(&'static str, String)> = None;
                    if is_edit {
                        let dirty = i.as_ref().and_then(|i| i.get("dirty")).and_then(Value::as_bool).unwrap_or(false);
                        let same_as_expected = match &expected_active_doc {
                            Some(exp) => Self::active_doc_matches(exp, &(path.clone(), None), false),
                            None => true,
                        };
                        if let (Some(p), true, true, false) = (&path, dirty, same_as_expected, crate::copy::on()) {
                            match c.call("save", &json!({}), save_budget).await {
                                Ok(r) if !client::is_error(&r) => {
                                    saved_note = Some(("saved", p.clone()));
                                    if let Some(o) = i.as_mut().and_then(Value::as_object_mut) { o.insert("dirty".into(), json!(false)); }
                                }
                                Ok(r) => { saved_note = Some(("not_saved", client::first_text(&r))); }
                                Err(e) => { saved_note = Some(("not_saved", client::say(&e))); }
                            }
                        }
                    }
                    (i, path, saved_note)
                };
                let ((i, path, saved_note), m) = tokio::join!(inspect_and_save, Self::probe_measure(c));
                // Release `root_locks.docs` after mutating RPC + auto-save complete, before `sync_bridged_file` / `refresh_if_changed`.
                drop(docs_guard.take());
                if class == Class::Replace { inner.source = args.get("path").or_else(|| args.pointer("/params/path")).and_then(Value::as_str).map(str::to_string); inner.design = None; inner.edits_since_look = 1; inner.closed = None; inner.lost = None }
                if path.is_some() { inner.design = path.clone() }
                if class != Class::Write || saves_open_doc { inner.on_disk = path.as_deref().and_then(crate::solidcraft::embed::snapshot_file_stamp); }
                if is_edit { inner.edits_since_look += 1; }
                let did_save = saved_note.as_ref().is_some_and(|(k, _)| *k == "saved");
                if let Some((k, v)) = saved_note {
                    if k == "saved" && is_bridged {
                        crate::solidcraft::embed::note_saved(&root_str, &v);
                    }
                    bp.insert(k.into(), json!(v));
                }
                if is_bridged {
                    if let Some(ref hub) = self.hub {
                        if class == Class::Replace && !did_embed_reload {
                            if let Some(opened_path) = path.as_deref().or(inner.source.as_deref()) {
                                crate::solidcraft::embed::sync_bridged_file_with_stamp(hub, &root_str, opened_path, pre_open_stamp).await;
                            }
                        } else if saves_open_doc {
                            if let Some(saved_path) = path.as_deref().or_else(|| args.get("path").or_else(|| args.pointer("/params/path")).and_then(Value::as_str)) {
                                // Save As (e.g. saving an imported `.step` as `.sc`) changes the tab's backing path:
                                // sync full tab identity so the old `.step` doc_id mapping is retired cleanly.
                                let current_pane = crate::solidcraft::embed::open_file_of(&root_str);
                                if !current_pane.is_empty() && !crate::solidcraft::embed::same_path(&current_pane, saved_path) {
                                    crate::solidcraft::embed::sync_bridged_file(hub, &root_str, saved_path).await;
                                } else {
                                    crate::solidcraft::embed::note_saved(&root_str, saved_path);
                                }
                            }
                        }
                    }
                }
                if did_save || class == Class::Write || h::writes_files(tool, &args) {
                    crate::solidcraft::catalog::forget(&root_str);
                    // After exporting/writing a CAD file (e.g. `solidcraft_export` updating `mech/<part>.step`),
                    // immediately refresh the live SolidCraft pane if it is displaying that exact file.
                    if let Some(ref hub) = self.hub {
                        if crate::solidcraft::embed::is_live(&root_str) {
                            let pane_file = crate::solidcraft::embed::open_file_of(&root_str);
                            for wp in &touched {
                                if crate::solidcraft::is_cad(wp) && crate::solidcraft::embed::same_path(&pane_file, wp) {
                                    let _ = crate::solidcraft::embed::refresh_if_changed(hub, &root_str, wp).await;
                                }
                            }
                        }
                    }
                }
                let d = h::digest(i.as_ref(), m.as_ref());
                if class != Class::Write { let hint = h::next_hint(inner.edits_since_look, &d, inner.design.is_some()); if !hint.is_empty() { bp.insert("next".into(), json!(hint)); } }
                bp.insert("design".into(), d);
            }
            _ => {}
        } }
        if coedit_clear.armed {
            coedit_clear.armed = false;
            self.publish_coedit(Value::Null).await;
        }
        if let Some(c) = ck { bp.insert("checkpoint".into(), json!({"id": c.id, "of": c.file})); }
        if !notes.is_empty() { bp.insert("notes".into(), json!(notes)); }
        if changing && !is_bridged && self.apart.lock().unwrap().is_some() { bp.insert("window".into(), json!({"shows": crate::solidcraft::embed::open_file_of(&root_str), "note": "the person sees that file, not this design; pass design to say which one a call is about"})); }
        if !bp.is_empty() { blocks.push(json!({"type":"text","text": json!({"backplane": Value::Object(bp)}).to_string()})); }
        (ok, json!({"$content": blocks}))
    }

    /// `solidcraft_checkpoint`
    pub async fn checkpoint(&self, seam: &Seam, a: &Value, guard: &Guard) -> (bool, Value) {
        let mut answered = false;
        loop {
            let mut ask = None;
            let out = self.checkpoint_try(seam, a, guard, answered, &mut ask).await;
            let Some(q) = ask else { return out };
            if let Err(why) = self.wait_for_person(seam, q).await { return fail(why) }
            answered = true;
        }
    }
    async fn checkpoint_try(&self, seam: &Seam, a: &Value, guard: &Guard, answered: bool, ask: &mut Option<Ask>) -> (bool, Value) {
        let action = a.get("action").and_then(Value::as_str).unwrap_or("list");
        let list = |s: &Session| json!(s.checkpoints().iter().rev().map(|c| json!({"id": c.id, "at": c.at, "file": c.file, "note": c.note, "bytes": c.bytes})).collect::<Vec<_>>());
        match action {
            "list" => match self.read_checkpoints() { Ok(_) => (true, json!({"checkpoints": list(self)})), Err(e) => (false, json!({"error": e})) },
            "save" => {
                let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let _busy = self.busy(inner, "checkpoint"); let mut notes = vec![];
                if let Some(why) = self.vanished(seam, inner) { return fail(json!({"error": why})) }
                if let Err(e) = self.ensure(seam, inner, &mut notes).await { return fail(json!({"error": e})) }
                let is_bridged = inner.client.as_ref().is_some_and(|c| matches!(c.mode, Mode::Bridged { .. }));
                let root_str = self.root.to_string_lossy().into_owned();
                let docs_lock = is_bridged.then(|| crate::solidcraft::embed::root_locks(&root_str));
                let _docs_guard = match docs_lock.as_ref() {
                    Some(l) => Some(l.docs.lock().await),
                    None => None,
                };
                let c = inner.client.as_ref().unwrap();
                let (i, _) = Self::probe(c).await;
                let Some(p) = i.as_ref().and_then(|i| i.get("path")).and_then(Value::as_str).map(str::to_string) else { return fail(json!({"error": format!("the design has no file yet: {}save {{path}} first, then checkpoint it", h::PREFIX)})) };
                if i.as_ref().and_then(|i| i.get("dirty")).and_then(Value::as_bool).unwrap_or(false) && !crate::copy::on() {
                    if Path::new(&p).starts_with(&self.root) { if let Err(why) = guard(vec![p.clone()]).await { return fail(json!({"error": why})) } }
                    match c.call("save", &json!({}), self.budget("save", Class::Write)).await {
                        Ok(r) if !client::is_error(&r) => {
                            if is_bridged {
                                crate::solidcraft::embed::note_saved(&root_str, &p);
                            }
                        }
                        Ok(r) => return fail(json!({"error": client::first_text(&r)})),
                        Err(e) => return fail(json!({"error": client::say(&e)})),
                    }
                }
                drop(_docs_guard);
                inner.design = Some(p.clone()); inner.on_disk = crate::solidcraft::embed::snapshot_file_stamp(&p);
                match self.checkpoint_file(&p, a.get("note").and_then(Value::as_str).unwrap_or("saved by the agent"), true) {
                    Ok(Some(c)) => (true, json!({"checkpoint": {"id": c.id, "file": c.file, "bytes": c.bytes}})),
                    Ok(None) => fail(json!({"error": format!("{p} could not be read")})), Err(e) => fail(json!({"error": e})) }
            }
            "restore" => {
                let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let _busy = self.busy(inner, "checkpoint");
                let mut notes = vec![];
                // another file than the one on show is put back without the window turning to it
                let all = self.checkpoints();
                if let Some(t) = match a.get("id").and_then(Value::as_u64) { Some(i) => all.iter().find(|c| c.id == i), None => all.last() } {
                    if let Ok(Some(to)) = self.moves_view(seam, "open", &json!({"path": t.file})) {
                        if self.apart.lock().unwrap().replace(to).is_none() { inner.design = None; inner.source = None; inner.on_disk = None }
                    }
                }
                if let Err(e) = self.ensure(seam, inner, &mut notes).await { return fail(json!({"error": e})) }
                let is_bridged = inner.client.as_ref().is_some_and(|c| matches!(c.mode, Mode::Bridged { .. }));
                let root_str_pre = self.root.to_string_lossy().into_owned();
                let mut ours: Option<String> = None;
                let expected_active = if is_bridged {
                    match self.gate_bridged_dirty(inner, "checkpoint.restore", false, answered, ask).await {
                        Ok((p, mine)) => match Self::resolve_doc_identity(inner.client.as_ref().unwrap(), &root_str_pre, p).await {
                            Ok(ident) => { if mine { ours = ident.0.clone() } Some(ident) }
                            Err(why) => return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes)),
                        },
                        Err(blocked) => return fail(noted(blocked, &notes)),
                    }
                } else {
                    None
                };
                // the file a restore overwrites is a project file like any other: check inactive dirty tabs + turn's snapshot first
                let target = { let all = self.checkpoints(); match a.get("id").and_then(Value::as_u64) { Some(i) => all.iter().find(|c| c.id == i).cloned(), None => all.last().cloned() } };
                if let Some(t) = &target {
                    if is_bridged || self.apart.lock().unwrap().is_some() {
                        if let Err(blocked) = self.check_inactive_dirty_targets(std::slice::from_ref(&t.file), ours.as_deref()).await {
                            return fail(noted(blocked, &notes));
                        }
                    }
                    if Path::new(&t.file).starts_with(&self.root) { if let Err(why) = guard(vec![t.file.clone()]).await { return fail(json!({"error": why})) } }
                }
                let mut coedit_clear = CoeditClear::new(self.hub.clone(), self.root.to_string_lossy().into_owned());
                if is_bridged {
                    coedit_clear.arm();
                    self.publish_coedit(json!({
                        "state": "editing",
                        "tool": "checkpoint.restore",
                        "file": target.as_ref().map(|t| t.file.as_str()).unwrap_or(""),
                    })).await;
                }
                let root_str = self.root.to_string_lossy().into_owned();
                let docs_lock = is_bridged.then(|| crate::solidcraft::embed::root_locks(&root_str));
                let _docs_guard = match docs_lock.as_ref() {
                    Some(l) => Some(l.docs.lock().await),
                    None => None,
                };
                if is_bridged {
                    let (embed_file, baseline_rev, force_dirty) = match crate::solidcraft::embed::active_import_context_live(&root_str).await {
                        Ok(v) => v,
                        Err(why) => return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes)),
                    };
                    let opened_hint = embed_file.or_else(|| inner.source.clone());
                    let c = inner.client.as_ref().unwrap();
                    let embed_live = crate::solidcraft::embed::is_live(&root_str);
                    match Self::probe_dirty_bridged(c, opened_hint.as_deref(), baseline_rev).await {
                        Ok((p, d)) if (d || (force_dirty && p.is_none())) && !Self::is_ours(inner, c).await => return fail(noted(json!({"error": "SolidCraft gained unsaved local edits before checkpoint restore; save first.", "coedit": {"blocked": "unsaved_user_edits", "file": p.unwrap_or_default()}}), &notes)),
                        Ok((now_path, _)) => {
                            if let Some(ref exp) = expected_active {
                                let actual = match Self::resolve_doc_identity(c, &root_str, now_path).await {
                                    Ok(v) => v,
                                    Err(why) => return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes)),
                                };
                                if !Self::active_doc_matches(exp, &actual, embed_live) {
                                    let label = exp.0.as_deref().unwrap_or("active import");
                                    return fail(noted(json!({"error": format!("SolidCraft switched away from {label} before checkpoint restore; retry on the active design."), "coedit": {"blocked": "busy", "file": exp.0.as_deref().unwrap_or("")}}), &notes));
                                }
                            }
                        }
                        Err(why) => return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes)),
                    }
                    if let Some(t) = &target {
                        if let Err(blocked) = self.check_inactive_dirty_targets(std::slice::from_ref(&t.file), ours.as_deref()).await {
                            return fail(noted(blocked, &notes));
                        }
                    }
                }
                let (ck, kept) = match self.restore_file(a.get("id").and_then(Value::as_u64)) { Ok(x) => x, Err(e) => return fail(json!({"error": e})) };
                let pre_restore_stamp = crate::solidcraft::embed::snapshot_file_stamp(&ck.file);
                let c = inner.client.as_ref().unwrap();
                let opened = c.call("open", &json!({"path": ck.file}), self.budget("open", Class::Replace)).await;
                // `open` only shows a design that is open already: unsaved edits of ours in it go the way the restore was asked for
                let opened = if ours.as_deref().is_some_and(|o| crate::solidcraft::embed::same_path(o, &ck.file)) && opened.as_ref().is_ok_and(|r| !client::is_error(r)) {
                    c.call("execute", &json!({"command":"file.revert_saved","params":{}}), self.budget("open", Class::Replace)).await
                } else { opened };
                let (i, m) = Self::probe(c).await;
                drop(_docs_guard);
                if is_bridged && opened.as_ref().is_ok_and(|r| !client::is_error(r)) {
                    if let Some(ref hub) = self.hub {
                        crate::solidcraft::embed::sync_bridged_file_with_stamp(hub, &root_str, &ck.file, pre_restore_stamp).await;
                    }
                }
                if coedit_clear.armed {
                    coedit_clear.disarm();
                    self.publish_coedit(Value::Null).await;
                }
                inner.design = Some(ck.file.clone()); inner.source = Some(ck.file.clone()); inner.edits_since_look = 1; inner.repeats = Default::default();
                inner.on_disk = opened.as_ref().is_ok_and(|r| !client::is_error(r)).then(|| crate::solidcraft::embed::snapshot_file_stamp(&ck.file)).flatten(); inner.closed = None; inner.lost = None;
                let mut out = json!({"restored": {"id": ck.id, "file": ck.file, "note": ck.note}, "design": h::digest(i.as_ref(), m.as_ref())});
                if let Some(k) = kept { out["kept"] = json!({"id": k.id, "note": k.note}) }
                match opened { Ok(r) if !client::is_error(&r) => (true, out), Ok(r) => { out["error"] = json!(format!("the file was restored, but SolidCraft did not reopen it: {}", client::first_text(&r))); fail(out) } Err(e) => { out["error"] = json!(format!("the file was restored, but SolidCraft did not reopen it: {}", client::say(&e))); fail(out) } }
            }
            _ => fail(json!({"error": "action is list, save or restore"})),
        }
    }

    /// `solidcraft_summary`
    pub async fn summary(&self, seam: &Seam) -> (bool, Value) {
        let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let _busy = self.busy(inner, "summary"); let mut notes = vec![];
        if let Some(why) = self.vanished(seam, inner) { return fail(json!({"error": why})) }
        if let Err(e) = self.ensure(seam, inner, &mut notes).await { return fail(json!({"error": e})) }
        let c = inner.client.as_ref().unwrap();
        let i = c.call("inspect_design", &json!({"measure":false,"sketches":false,"timeline":"summary","bodies":"names","joints":false}), PROBE).await;
        let m = c.call("measure", &json!({}), self.budget("measure", Class::Read)).await;
        match (i, m) {
            (Ok(i), Ok(m)) if !client::is_error(&i) && !client::is_error(&m) => {
                let (i, m) = (client::first_json(&i).unwrap_or(Value::Null), client::first_json(&m).unwrap_or(Value::Null));
                let mut s = h::summary(&i, &m);
                s["session"] = json!(c.mode.word()); s["checkpoints"] = json!(self.checkpoints().len());
                if !notes.is_empty() { s["notes"] = json!(notes) }
                (true, s)
            }
            (Ok(i), _) if client::is_error(&i) => fail(json!({"error": client::first_text(&i)})),
            (_, Ok(m)) if client::is_error(&m) => fail(json!({"error": client::first_text(&m)})),
            (Err(e), _) | (_, Err(e)) => { let stalled = e == CallErr::Timeout; fail(self.recover(seam, inner, "summary", Class::Read, stalled, &client::say(&e)).await) }
            _ => fail(json!({"error": "the design could not be read"})),
        }
    }

    /// `solidcraft_look`: the design drawn from several sides in one answer, with its digest: the render and inspect half of the loop.
    pub async fn look(&self, seam: &Seam, a: &Value) -> (bool, Value) {
        let views: Vec<String> = a.get("views").and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).take(6).collect()).filter(|v: &Vec<String>| !v.is_empty())
            .unwrap_or_else(|| vec!["iso".into(), "front".into(), "top".into(), "right".into()]);
        let dim = |k: &str, d: u64| a.get(k).and_then(Value::as_u64).unwrap_or(d).clamp(160, 1600);
        let (w, hgt) = (dim("width", 560), dim("height", 420));
        let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let _busy = self.busy(inner, "look"); let mut notes = vec![];
        if let Some(why) = self.vanished(seam, inner) { return fail(json!({"error": why})) }
        if let Err(e) = self.ensure(seam, inner, &mut notes).await { return fail(json!({"error": e})) }
        let mut blocks = vec![]; let mut seen = 0;
        // Without the ground grid: its hairlines barely compress, and made four small pictures of a plain box 785 KB of base64 instead of 54 KB.
        for v in &views {
            let c = inner.client.as_ref().unwrap();
            match c.call("screenshot", &json!({"view": v, "width": w, "height": hgt, "source": "model", "grid": false}), self.budget("screenshot", Class::Look)).await {
                Ok(r) if !client::is_error(&r) => { blocks.push(json!({"type":"text","text": format!("view: {v}")})); blocks.extend(r.get("content").and_then(Value::as_array).into_iter().flatten().filter(|b| b["type"] == "image").cloned()); seen += 1 }
                Ok(r) => blocks.push(json!({"type":"text","text": format!("view {v}: {}", client::first_text(&r))})),
                Err(e) => { let stalled = e == CallErr::Timeout; return fail(self.recover(seam, inner, "look", Class::Look, stalled, &client::say(&e)).await) }
            }
        }
        let (i, m) = Self::probe(inner.client.as_ref().unwrap()).await;
        if seen > 0 { inner.edits_since_look = 0 }
        let mut bp = json!({"design": h::digest(i.as_ref(), m.as_ref()), "check": "Compare each view with the intent: proportions, feature positions, holes through, nothing missing or doubled. Fix what is wrong before going on."});
        if !notes.is_empty() { bp["notes"] = json!(notes) }
        blocks.push(json!({"type":"text","text": json!({"backplane": bp}).to_string()}));
        (seen > 0, json!({"$content": blocks}))
    }

    /// `solidcraft_status`: nothing is started for it.
    /// While a call runs it does not queue behind it: it says which one, for how long.
    pub async fn status(&self, seam: &Seam) -> Value {
        let mut v = match tokio::time::timeout(STATUS, self.status_after(seam)).await {
            Ok(v) => v,
            Err(_) => {
                let now = self.now.lock().unwrap().clone();
                json!({
                    "running": self.live.lock().unwrap().upgrade().is_some_and(|c| c.alive()), "session": self.want(seam).word(),
                    "busy": now.as_ref().map_or(json!({}), |n| json!({"tool": n.tool, "seconds": n.since.elapsed().as_secs()})),
                    "design": now.as_ref().and_then(|n| n.design.clone()), "opened": now.as_ref().and_then(|n| n.opened.clone()),
                    "checkpoints": self.checkpoints().len(), "folder": self.root.to_string_lossy(),
                })
            }
        };
        let ask = crate::solidcraft::embed::coedit_gate(&self.root.to_string_lossy()).shown();
        if !ask.is_null() { v["waiting_for_person"] = json!({"tool": ask["tool"], "file": ask["file"], "reason": ask["reason"]}) }
        v
    }
    /// The same once every call before it has ended.
    pub async fn status_after(&self, seam: &Seam) -> Value {
        let inner = self.inner.lock().await;
        json!({
            "running": inner.client.as_ref().is_some_and(|c| c.alive()),
            "session": inner.client.as_ref().map(|c| c.mode.word()).unwrap_or(self.want(seam).word()),
            "design": inner.design, "opened": inner.source, "restarts": inner.restarts,
            "edits_since_look": inner.edits_since_look, "checkpoints": self.checkpoints().len(),
            "folder": self.root.to_string_lossy(),
        })
    }

    /// Acquires `Session::inner` across an external write so an agent edit/save cannot race with it.
    pub async fn lock_external(&self) -> ExternalGuard {
        ExternalGuard { inner: self.inner.clone().lock_owned().await }
    }

}

/// Exclusive lock over a project's `Session::inner` held by an external writer (remote push) across
/// dirty-check -> folder_guard -> baseSha check -> atomic write -> headless reload.
pub struct ExternalGuard {
    inner: tokio::sync::OwnedMutexGuard<Inner>,
}

/// Outcome of `ExternalGuard::unsaved_for` when an external writer must wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalBlock {
    /// Confirmed unsaved in-memory edit on the open design path.
    Unsaved(String),
    /// Live client is alive, but `inspect_design` failed, timed out, or returned invalid JSON (fail closed).
    Busy(String),
}

impl ExternalGuard {
    /// Returns why an external write must be refused while `Session::inner` is held:
    /// - `None` when no client is live or `inspect_design` confirms no unsaved edits matching `paths`.
    /// - `Some(ExternalBlock::Unsaved(path))` when dirty in-memory edits match a path in `paths`.
    /// - `Some(ExternalBlock::Busy(path))` when a live client failed to answer `inspect_design` (fail closed).
    pub async fn unsaved_for(&self, paths: &[PathBuf]) -> Option<ExternalBlock> {
        if paths.is_empty() { return None }
        let c = self.inner.client.as_ref()?;
        if !c.alive() { return None }
        let fallback_path = self.inner.design.clone().or_else(|| self.inner.source.clone()).unwrap_or_default();
        let Ok(res) = c.call(
            "inspect_design",
            &json!({"measure":false,"sketches":false,"timeline":false,"bodies":false,"joints":false}),
            Duration::from_secs(5),
        ).await else {
            return Some(ExternalBlock::Busy(fallback_path));
        };
        if client::is_error(&res) {
            return Some(ExternalBlock::Busy(fallback_path));
        }
        let Some(j) = client::first_json(&res) else {
            return Some(ExternalBlock::Busy(fallback_path));
        };
        let open_hint = self.inner.design.as_deref().or(self.inner.source.as_deref());
        let Ok(dirty) = crate::solidcraft::has_unsaved_user_edits(&j, open_hint, None) else {
            return Some(ExternalBlock::Busy(fallback_path));
        };
        if !dirty { return None }
        let open_path = j.get("path").and_then(Value::as_str).filter(|s| !s.is_empty())
            .or(self.inner.design.as_deref())
            .or(self.inner.source.as_deref());
        let Some(open_path) = open_path else {
            return Some(ExternalBlock::Unsaved(String::new()));
        };
        let open_norm = crate::files::kicad::canonical::same_file(open_path);
        paths.iter()
            .any(|p| crate::files::kicad::canonical::same_file(&p.to_string_lossy()) == open_norm)
            .then(|| ExternalBlock::Unsaved(open_path.to_string()))
    }

    /// Reopens any modified file in a clean headless `solidcraft-cli mcp` session while still holding `Session::inner`.
    /// Never overwrites or kills a dirty session.
    pub async fn reload_written(mut self, written: &[PathBuf]) {
        if written.is_empty() { return }
        if self.unsaved_for(written).await.is_some() { return }
        let Some(c) = self.inner.client.as_ref() else { return };
        if !c.alive() || !matches!(c.mode, Mode::Headless) { return }
        let current = self.inner.design.as_deref().or(self.inner.source.as_deref());
        let Some(cur) = current.map(str::to_string) else { return };
        let cur_norm = crate::files::kicad::canonical::same_file(&cur);
        let hit = written.iter().any(|p| crate::files::kicad::canonical::same_file(&p.to_string_lossy()) == cur_norm);
        if !hit { return }
        let ok = matches!(c.call("open", &json!({"path": cur}), PROBE).await, Ok(r) if !client::is_error(&r));
        if ok { self.inner.on_disk = crate::solidcraft::embed::snapshot_file_stamp(&cur); }
        if !ok {
            if let Some(old) = self.inner.client.take() { old.kill(); }
        }
    }
}

#[cfg(test)]
#[test]
fn r120_a_checkpoint_without_its_index_survives_the_next_save() {
    let d = crate::plat::tmp::dir("missing-index");
    let s = Session::new(d.to_path_buf(), d.join("checkpoints"));
    let f = d.join("design.sc"); let file = f.to_str().unwrap();
    std::fs::write(&f, b"original").unwrap();
    let ck = s.checkpoint_file(file, "", true).unwrap().unwrap();
    std::fs::remove_file(s.index_path()).unwrap();
    std::fs::write(&f, b"later").unwrap();
    let next = s.checkpoint_file(file, "", true).unwrap().unwrap();
    assert_eq!(next.id, ck.id + 1);
    std::fs::write(&f, b"edited").unwrap();
    s.restore_file(Some(next.id)).unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"later");
    assert_eq!(std::fs::read(s.ck_file(ck.id)).unwrap(), b"original");
}
