//! One project's CAD session: the `solidcraft-cli mcp` child that serves it (bridged to the SolidCraft the pane runs when there is one,
//! so the person watches the edit; headless otherwise), the design file it works on, its checkpoints on disk, and what happens when a
//! call stalls or the child dies: the child is replaced, the design comes back from its last save, and the agent is told exactly what
//! was kept and what to check, instead of a tool call that never answers.
use super::{client::{self, CallErr, Client, Mode, Spawn}, harness::{self as h, Class}};
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::{Path, PathBuf}, sync::{Arc, Mutex as StdMutex}, time::{Duration, Instant}};

const START: Duration = Duration::from_secs(30);
const PROBE: Duration = Duration::from_secs(30);
/// How long a headless program is kept without a call. Closing it loses the undo steps, and an agent thinks, builds or waits for a
/// person in between: longer than the window's own ten minutes (solidcraft/embed.rs).
const IDLE: Duration = Duration::from_secs(30 * 60);
/// How soon an idle program that could not be closed yet is looked at again, and what one gets to end by itself.
const IDLE_AGAIN: Duration = Duration::from_secs(5 * 60);
pub(super) const CLOSE: Duration = Duration::from_secs(5);
/// `BACKPLANE_SOLIDCAD_IDLE_S`: another time than [`IDLE`]; 0: never closed (None).
pub fn idle_limit() -> Option<Duration> { idle_from(std::env::var("BACKPLANE_SOLIDCAD_IDLE_S").ok().as_deref()) }
pub(super) fn idle_from(set: Option<&str>) -> Option<Duration> { let d = set.and_then(|v| v.trim().parse().ok()).map_or(IDLE, Duration::from_secs); (!d.is_zero()).then_some(d) }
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
    client: Option<Client>,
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
}

pub struct Session {
    pub root: PathBuf,
    /// `<home>/solidcad/<digest>`: checkpoints, never inside the project
    dir: PathBuf,
    inner: Arc<tokio::sync::Mutex<Inner>>,
    /// a changing call whose caller went away before the answer (the turn was interrupted): said once, to the next caller
    interrupted: StdMutex<Option<String>>,
    used: StdMutex<Used>,
    /// the child's environment: SolidCraft's own folders under the hub's home (solidcraft/embed.rs `data_env`, the pane's too), so
    /// nothing lands in the person's own SolidCraft
    pub env: Vec<(&'static str, std::ffi::OsString)>,
    /// a test's one budget for every call (None: harness::budget)
    pub fixed_budget: Option<Duration>,
    /// Hub handle for publishing live co-edit state (`editing` / `waiting_save`) to the embedded SolidCraft pane.
    pub hub: Option<Arc<crate::hub::Hub>>,
    /// Tests can model a headless session or an interactive pane.
    #[cfg(test)]
    pub interactive_gate: Option<bool>,
}

/// The turn's snapshot of project files about to be written (`Agents::files_write_guard`): Err refuses the write.
pub type Guard = dyn Fn(Vec<String>) -> crate::api::Fut<'static, Result<(), String>> + Send + Sync;

/// Set when a changing call starts, cleared when it answers; left set when the caller is dropped mid-call.
struct InFlight<'a> { slot: &'a StdMutex<Option<String>>, armed: bool }
impl<'a> InFlight<'a> {
    fn new(slot: &'a StdMutex<Option<String>>, tool: &str, armed: bool) -> Self { if armed { *slot.lock().unwrap() = Some(tool.to_string()) } InFlight { slot, armed } }
    fn done(mut self) { if self.armed { *self.slot.lock().unwrap() = None } self.armed = false }
}

/// Drop guard that clears `editor.solidcraft.<digest>`'s `coedit` banner if a bridged call or save-gate
/// is cancelled/dropped mid-flight.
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
        if self.armed {
            if let Some(hub) = self.hub.take() {
                let root = self.root.clone();
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        crate::solidcraft::embed::set_coedit_state(&hub, &root, Value::Null).await;
                    });
                }
            }
        }
    }
}

fn sha(bytes: &[u8]) -> String { use sha2::Digest; hex::encode(&sha2::Sha256::digest(bytes)[..8]) }
fn now() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }
fn fail(v: Value) -> (bool, Value) { (false, v) }
/// `v` with what the harness has to say beside it (an interrupted earlier call, a session that changed).
fn noted(mut v: Value, notes: &[String]) -> Value { if !notes.is_empty() { v["earlier"] = json!(notes) } v }

impl Session {
    pub fn new(root: PathBuf, dir: PathBuf) -> Session { Session { root, dir, inner: Default::default(), interrupted: Default::default(), used: Default::default(), env: vec![], fixed_budget: None, hub: None, #[cfg(test)] interactive_gate: None } }
    fn budget(&self, tool: &str, class: Class) -> Duration { self.fixed_budget.unwrap_or_else(|| h::budget(tool, class)) }
    fn can_prompt(&self) -> bool {
        #[cfg(test)]
        if let Some(on) = self.interactive_gate { return on }
        self.hub.is_some()
    }
    async fn publish_coedit(&self, state: Value) {
        if let Some(ref hub) = self.hub {
            crate::solidcraft::embed::set_coedit_state(hub, &self.root.to_string_lossy(), state).await;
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

    /// Coordinates a bridged agent mutation with unsaved user edits in the embedded SolidCraft pane.
    /// - Clean buffer or untouched import (`dirty == false`): returns `Ok(open_path)` immediately.
    /// - Probe failure/timeout/malformed JSON: fails closed with `coedit.blocked = "busy"`.
    /// - Real unsaved user edits (`dirty == true`): publishes `waiting_save` banner and waits
    ///   for the user's one-click resolution (`Save & Continue`, `Keep Editing`, or `Reload`).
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

    async fn resolve_doc_identity(root_str: &str, path: Option<String>) -> Result<(Option<String>, Option<String>), String> {
        let doc_id = if path.is_none() {
            crate::solidcraft::embed::active_doc_id(root_str).await?
        } else {
            None
        };
        Ok((path, doc_id))
    }

    async fn gate_bridged_dirty(&self, inner: &mut Inner, tool: &str, interactive: bool) -> Result<Option<String>, Value> {
        let Some(c) = inner.client.as_ref().filter(|c| matches!(c.mode, Mode::Bridged { .. })) else {
            return Ok(inner.design.clone());
        };
        let root_str = self.root.to_string_lossy().into_owned();
        let (embed_file, baseline_rev, force_dirty) = match crate::solidcraft::embed::active_import_context_live(&root_str).await {
            Ok(v) => v,
            Err(why) => return Err(json!({"error": why, "coedit": {"blocked": "busy"}})),
        };
        let opened_hint = embed_file.or_else(|| inner.source.clone());
        let (open_path, dirty) = match Self::probe_dirty_bridged(c, opened_hint.as_deref(), baseline_rev).await {
            Ok((p, d)) => (p, d || force_dirty),
            Err(why) => return Err(json!({"error": why, "coedit": {"blocked": "busy"}})),
        };
        if open_path.is_some() {
            inner.design = open_path.clone();
        }
        if !dirty {
            return Ok(open_path);
        }
        if interactive {
            return Err(json!({"error":"Save your changes in SolidCraft before running Code Mode."}));
        }
        let gate = crate::solidcraft::embed::coedit_gate(&root_str);
        gate.clear();
        let file_label = open_path
            .clone()
            .or_else(|| inner.design.clone())
            .or_else(|| opened_hint.clone())
            .unwrap_or_default();
        let mut clear = CoeditClear::new(self.hub.clone(), root_str.clone());
        clear.arm();
        self.publish_coedit(json!({
            "state": "waiting_save",
            "tool": tool,
            "file": file_label,
            "reason": "Unsaved edits in SolidCraft — save to let the agent continue",
        })).await;
        let decision = if self.can_prompt() {
            crate::agents::mcp::waiting_for_person("solidcraft_save");
            Some(gate.wait().await)
        } else { None };
        if matches!(decision, Some(crate::solidcraft::embed::CoeditDecision::Keep)) {
            crate::agents::mcp::dismissed();
        }
        let out = match decision {
            Some(crate::solidcraft::embed::CoeditDecision::Save)
            | Some(crate::solidcraft::embed::CoeditDecision::Reload) => {
                match inner.client.as_ref().filter(|c| matches!(c.mode, Mode::Bridged { .. })) {
                    None => Err(json!({"error": "SolidCraft session closed while waiting for save", "coedit": {"blocked": "busy"}})),
                    Some(c) => match Self::probe_dirty_bridged(c, opened_hint.as_deref(), None).await {
                        Ok((new_path, false)) => {
                            if new_path.is_some() {
                                inner.design = new_path.clone();
                            }
                            Ok(new_path.or(open_path))
                        }
                        Ok((new_path, true)) => {
                            let f = new_path.or(open_path).unwrap_or_default();
                            Err(json!({
                                "error": "SolidCraft still reports unsaved edits after save/reload. Ask the person to save before retrying.",
                                "coedit": {"blocked": "unsaved_user_edits", "file": f},
                            }))
                        }
                        Err(why) => Err(json!({"error": why, "coedit": {"blocked": "busy"}})),
                    },
                }
            }
            Some(crate::solidcraft::embed::CoeditDecision::Keep) => Err(json!({
                "error": "The person chose to keep editing their unsaved changes in SolidCraft. Wait until they save before editing again.",
                "coedit": {"blocked": "user_kept_edits", "file": file_label},
            })),
            None => Err(json!({
                "error": "SolidCraft has unsaved edits from the person. Ask them to save (or click 'Save & Continue' in the SolidCraft banner) before applying changes.",
                "coedit": {"blocked": "unsaved_user_edits", "file": file_label},
            })),
        };
        if out.is_err() {
            self.publish_coedit(Value::Null).await;
        }
        clear.disarm();
        out
    }

    /// Fail-closed check against all open SolidCraft tabs (including inactive ones) so an agent
    /// write, replace, or checkpoint restore can never clobber an unsaved inactive tab on disk.
    async fn check_inactive_dirty_targets(&self, targets: &[String]) -> Result<(), Value> {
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
    pub fn checkpoints(&self) -> Vec<Checkpoint> { std::fs::read(self.index_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() }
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
        let hash = sha(&bytes); let mut all = self.checkpoints();
        if !force && all.iter().rev().find(|c| c.file == file).map_or(false, |c| c.hash == hash) { return Ok(None) }
        let id = all.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        std::fs::write(self.ck_file(id), &bytes).map_err(|e| format!("the checkpoint could not be written: {e}"))?;
        let ck = Checkpoint { id, at: now(), file: file.to_string(), note: note.chars().take(200).collect(), bytes: bytes.len() as u64, hash };
        all.push(ck.clone());
        let ids: Vec<u64> = all.iter().map(|c| c.id).collect();
        for gone in h::prune(&ids) { let _ = std::fs::remove_file(self.ck_file(gone)); all.retain(|c| c.id != gone); }
        self.put_index(&all)?;
        Ok(Some(ck))
    }
    /// Puts checkpoint `id` (the newest when None) back as its design file, keeping what is there now as a checkpoint of its own.
    fn restore_file(&self, id: Option<u64>) -> Result<(Checkpoint, Option<Checkpoint>), String> {
        if crate::copy::on() { return Err(crate::copy::HOME_ONLY.into()) }
        let all = self.checkpoints();
        let ck = match id { Some(i) => all.iter().find(|c| c.id == i), None => all.last() }.cloned().ok_or_else(|| match id { Some(i) => format!("no checkpoint {i} (solidcraft_checkpoint {{action:\"list\"}} shows them)"), None => "there is no checkpoint yet".to_string() })?;
        let bytes = std::fs::read(self.ck_file(ck.id)).map_err(|e| format!("checkpoint {} is gone: {e}", ck.id))?;
        let kept = self.checkpoint_file(&ck.file, &format!("before restoring checkpoint {}", ck.id), false)?;
        crate::agents::bundled::put(Path::new(&ck.file), &bytes).map_err(|e| format!("{} could not be written: {e}", ck.file))?;
        Ok((ck, kept))
    }

    fn want(&self, seam: &Seam) -> Mode { match (seam.control)(&self.root.to_string_lossy()) { Some((port, token)) => Mode::Bridged { port, token }, None => Mode::Headless } }

    /// A live child in the mode this moment calls for. A new headless one reopens the design. Says what it did in `notes`.
    async fn ensure(&self, seam: &Seam, inner: &mut Inner, notes: &mut Vec<String>) -> Result<(), String> {
        let want = self.want(seam);
        if let Some(c) = inner.client.as_ref().filter(|_| inner.closed.is_none()) { if c.alive() && c.mode == want {
            // Switch to a newly installed CLI without dropping an unsaved headless design.
            if (seam.cli)().as_ref() == Some(&c.program) || (want == Mode::Headless
                && Self::probe_inspect(c).await.is_none_or(|i| i["dirty"] != false)) { return Ok(()) }
        } }
        let had = inner.client.take();
        let Some(program) = (seam.cli)() else { return Err("SolidCraft is not installed on this machine yet. Tell the person and offer this link on its own line: [Open Settings › CAD](backplane://settings/cad) (opening a CAD file in the viewer offers the same install). Nothing was done.".into()) };
        let _ = std::fs::create_dir_all(&self.dir);
        let spawn = Spawn { program, mode: want.clone(), allow: vec![self.root.clone(), self.dir.clone()], env: self.env.clone() };
        let c = Client::start(&spawn, START).await?;
        if let Some(old) = had { if old.mode != want { notes.push(match &want {
            Mode::Bridged { .. } => "SolidCraft is now open on this project: these tools act on the design in its window, and the person sees each change.".to_string(),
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
        if tool == "run_script" && args.get("document").is_some() {
            return fail(json!({"error":"Use design to target a project file instead of document."}));
        }
        let preview = tool == "run_script" && args["dry_run"] == true;
        let args = h::resolve_paths(&self.root, tool, args); let class = h::class(tool, &args);
        if crate::copy::on() && h::writes_files(tool, &args) { return fail(json!({"error": crate::copy::HOME_ONLY})) }
        let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let mut notes: Vec<String> = vec![];
        if class != Class::Replace && !h::about_program(tool) { if let Some(why) = self.vanished(seam, inner) { return fail(json!({"error": why})) } }
        if let Some(prev) = self.interrupted.lock().unwrap().take() { notes.push(format!("The earlier {}{prev} call was interrupted before it answered: it may or may not have been applied. Check the design ({}summary) before relying on it.", h::PREFIX, h::PREFIX)) }
        if let Err(e) = self.ensure(seam, inner, &mut notes).await { return fail(json!({"error": e})) }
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
        let expected_active_doc: Option<(Option<String>, Option<String>)> = if (changing || saves_open_doc) && is_bridged {
            match self.gate_bridged_dirty(inner, tool, pane_file.is_some()).await {
                Ok(p) => match Self::resolve_doc_identity(&root_str_pre, p).await {
                    Ok(ident) => Some(ident),
                    Err(why) => return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes)),
                },
                Err(blocked) => return fail(noted(blocked, &notes)),
            }
        } else if class == Class::Write && is_bridged {
            let c = inner.client.as_ref().unwrap();
            let Some(j) = Self::probe_inspect(c).await else {
                return fail(noted(json!({"error": "could not verify active SolidCraft document before write", "coedit": {"blocked": "busy"}}), &notes));
            };
            let p = j.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
            match Self::resolve_doc_identity(&root_str_pre, p).await {
                Ok(ident) => Some(ident),
                Err(why) => return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes)),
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
        for p in &touched {
            if !std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()) {
                if let Err(why) = crate::files::fm::check_win_under(&self.root, p) {
                    return fail(json!({"error": why}));
                }
            }
        }
        if changing && !preview { touched.extend(inner.design.clone()) }
        let mut tab_targets = touched.clone();
        if class == Class::Replace {
            if let Some(p) = args.get("path").or_else(|| args.pointer("/params/path")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                tab_targets.push(p.to_string());
            }
        }
        if is_bridged && !tab_targets.is_empty() {
            if let Err(blocked) = self.check_inactive_dirty_targets(&tab_targets).await {
                return fail(noted(blocked, &notes));
            }
        }
        touched.retain(|p| Path::new(p).starts_with(&self.root));
        if !touched.is_empty() { if let Err(why) = guard(touched).await { return fail(json!({"error": why})) } }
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
            if changing || saves_open_doc {
                let (embed_file, baseline_rev, force_dirty) = match crate::solidcraft::embed::active_import_context_live(&root_str).await {
                    Ok(v) => v,
                    Err(why) => {
                        drop(docs_guard.take());
                        flight.done();
                        if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                        return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes));
                    }
                };
                let opened_hint = embed_file.or_else(|| inner.source.clone());
                let c = inner.client.as_ref().unwrap();
                match Self::probe_dirty_bridged(c, opened_hint.as_deref(), baseline_rev).await {
                    Ok((now_path, d)) if d || force_dirty => {
                        drop(docs_guard.take());
                        flight.done();
                        if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                        let f = now_path.or_else(|| expected_active_doc.as_ref().and_then(|(p, _)| p.clone())).unwrap_or_default();
                        return fail(noted(json!({"error": "SolidCraft gained unsaved local edits before this call ran; ask the person to save first.", "coedit": {"blocked": "unsaved_user_edits", "file": f}}), &notes));
                    }
                    Ok((now_path, _)) => {
                        if let Some(ref exp) = expected_active_doc {
                            let actual = match Self::resolve_doc_identity(&root_str, now_path).await {
                                Ok(v) => v,
                                Err(why) => {
                                    drop(docs_guard.take());
                                    flight.done();
                                    if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                                    return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes));
                                }
                            };
                            if !Self::active_doc_matches(exp, &actual, embed_live) {
                                drop(docs_guard.take());
                                flight.done();
                                if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                                let label = exp.0.as_deref().unwrap_or("active import");
                                return fail(noted(json!({"error": format!("SolidCraft switched away from {label} before {tool} ran; retry on the active design."), "coedit": {"blocked": "busy", "file": exp.0.as_deref().unwrap_or("")}}), &notes));
                            }
                        }
                    }
                    Err(why) => {
                        drop(docs_guard.take());
                        flight.done();
                        if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                        return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes));
                    }
                }
            } else if let Some(ref exp) = expected_active_doc {
                // Non-save Class::Write (e.g. export): confirm active document (including unbacked doc_id) did not switch.
                let c = inner.client.as_ref().unwrap();
                let Some(j) = Self::probe_inspect(c).await else {
                    drop(docs_guard.take());
                    flight.done();
                    if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                    return fail(noted(json!({"error": "could not verify active SolidCraft document before write", "coedit": {"blocked": "busy"}}), &notes));
                };
                let now_path = j.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
                let actual = match Self::resolve_doc_identity(&root_str, now_path).await {
                    Ok(v) => v,
                    Err(why) => {
                        drop(docs_guard.take());
                        flight.done();
                        if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                        return fail(noted(json!({"error": why, "coedit": {"blocked": "busy"}}), &notes));
                    }
                };
                if !Self::active_doc_matches(exp, &actual, embed_live) {
                    drop(docs_guard.take());
                    flight.done();
                    if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                    let label = exp.0.as_deref().unwrap_or("active import");
                    return fail(noted(json!({"error": format!("SolidCraft switched away from {label} before {tool} ran; retry on the active design."), "coedit": {"blocked": "busy", "file": exp.0.as_deref().unwrap_or("")}}), &notes));
                }
            }
            if !tab_targets.is_empty() {
                if let Err(blocked) = self.check_inactive_dirty_targets(&tab_targets).await {
                    drop(docs_guard.take());
                    flight.done();
                    if coedit_clear.armed { coedit_clear.disarm(); self.publish_coedit(Value::Null).await; }
                    return fail(noted(blocked, &notes));
                }
            }
        }
        if let Some(target) = pane_file {
            if crate::solidcraft::embed::is_disk_changed(&root_str, target) || !Path::new(target).is_file() {
                flight.done();
                return fail(json!({"error":"The design changed on disk. Reload it before running Code Mode."}));
            }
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
                return fail(noted(json!({"error": why}), &notes));
            }
            None => inner.client.as_ref().unwrap().call(tool, &args, self.budget(tool, class)).await,
        };
        flight.done();
        let res = match got {
            Ok(r) => r,
            Err(CallErr::Rpc(m)) => { drop(docs_guard.take()); let mut v = json!({"error": m}); if let Some(n) = inner.repeats.record(tool, &args, false) { v["stuck"] = json!(h::repeat_advice(tool, n)) } return fail(noted(v, &notes)) }
            Err(CallErr::Timeout) => { drop(docs_guard.take()); return fail(noted(self.recover(seam, inner, tool, class, true, "").await, &notes)) }
            Err(CallErr::Exited(why)) => {
                drop(docs_guard.take());
                let told = self.recover(seam, inner, tool, class, false, &why).await;
                // a read loses nothing by being asked again of the new child
                let again = if matches!(class, Class::Read | Class::Look) { match &inner.client { Some(c) => c.call(tool, &args, self.budget(tool, class)).await.ok(), None => None } } else { None };
                match again { Some(r) => { notes.push("SolidCraft's MCP server had ended and was restarted before this answer.".into()); r } None => return fail(noted(told, &notes)) }
            }
        };
        let ok = !client::is_error(&res);
        let mut blocks = res.get("content").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut bp = serde_json::Map::new();
        if let Some(n) = inner.repeats.record(tool, &args, ok) { bp.insert("stuck".into(), json!(h::repeat_advice(tool, n))); }
        if !ok { if let (Some(l), Some(want)) = (&inner.lost, h::needs_history(tool, &args)) { if l.undo || want == h::History::Checkpoint {
            bp.insert("why".into(), json!(format!("SolidCraft was closed after {} without use, and its undo steps and edit checkpoints went with it. The design itself is as it was saved. {p}checkpoint {{action:\"list\"}} shows the states Backplane kept before each change, {{action:\"restore\", id}} puts one back.", minutes(l.after), p = h::PREFIX)));
        } } }
        if ok && !preview { match class {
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
                            for wp in h::written_paths(tool, &args) {
                                if crate::solidcraft::is_cad(&wp) && crate::solidcraft::embed::same_path(&pane_file, &wp) {
                                    let _ = crate::solidcraft::embed::refresh_if_changed(hub, &root_str, &wp).await;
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
        if !bp.is_empty() { blocks.push(json!({"type":"text","text": json!({"backplane": Value::Object(bp)}).to_string()})); }
        (ok, json!({"$content": blocks}))
    }

    /// `solidcraft_checkpoint`
    pub async fn checkpoint(&self, seam: &Seam, a: &Value, guard: &Guard) -> (bool, Value) {
        let action = a.get("action").and_then(Value::as_str).unwrap_or("list");
        let list = |s: &Session| json!(s.checkpoints().iter().rev().map(|c| json!({"id": c.id, "at": c.at, "file": c.file, "note": c.note, "bytes": c.bytes})).collect::<Vec<_>>());
        match action {
            "list" => (true, json!({"checkpoints": list(self)})),
            "save" => {
                let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let mut notes = vec![];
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
                let mut guard_ = self.inner.lock().await; let inner = &mut *guard_;
                let mut notes = vec![];
                if let Err(e) = self.ensure(seam, inner, &mut notes).await { return fail(json!({"error": e})) }
                let is_bridged = inner.client.as_ref().is_some_and(|c| matches!(c.mode, Mode::Bridged { .. }));
                let root_str_pre = self.root.to_string_lossy().into_owned();
                let expected_active = if is_bridged {
                    match self.gate_bridged_dirty(inner, "checkpoint.restore", false).await {
                        Ok(p) => match Self::resolve_doc_identity(&root_str_pre, p).await {
                            Ok(ident) => Some(ident),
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
                    if is_bridged {
                        if let Err(blocked) = self.check_inactive_dirty_targets(std::slice::from_ref(&t.file)).await {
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
                        Ok((p, d)) if d || force_dirty => return fail(noted(json!({"error": "SolidCraft gained unsaved local edits before checkpoint restore; save first.", "coedit": {"blocked": "unsaved_user_edits", "file": p.unwrap_or_default()}}), &notes)),
                        Ok((now_path, _)) => {
                            if let Some(ref exp) = expected_active {
                                let actual = match Self::resolve_doc_identity(&root_str, now_path).await {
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
                        if let Err(blocked) = self.check_inactive_dirty_targets(std::slice::from_ref(&t.file)).await {
                            return fail(noted(blocked, &notes));
                        }
                    }
                }
                let (ck, kept) = match self.restore_file(a.get("id").and_then(Value::as_u64)) { Ok(x) => x, Err(e) => return fail(json!({"error": e})) };
                let pre_restore_stamp = crate::solidcraft::embed::snapshot_file_stamp(&ck.file);
                let c = inner.client.as_ref().unwrap();
                let opened = c.call("open", &json!({"path": ck.file}), self.budget("open", Class::Replace)).await;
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
        let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let mut notes = vec![];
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
        let mut guard_ = self.inner.lock().await; let inner = &mut *guard_; let mut notes = vec![];
        if let Some(why) = self.vanished(seam, inner) { return fail(json!({"error": why})) }
        if let Err(e) = self.ensure(seam, inner, &mut notes).await { return fail(json!({"error": e})) }
        let mut blocks = vec![]; let mut seen = 0;
        for v in &views {
            let c = inner.client.as_ref().unwrap();
            match c.call("screenshot", &json!({"view": v, "width": w, "height": hgt, "source": "model"}), self.budget("screenshot", Class::Look)).await {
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
    pub async fn status(&self, seam: &Seam) -> Value {
        let inner = self.inner.lock().await;
        json!({
            "running": inner.client.as_ref().map_or(false, Client::alive),
            "session": inner.client.as_ref().map(|c| c.mode.word()).unwrap_or(self.want(seam).word()),
            "design": inner.design, "opened": inner.source, "restarts": inner.restarts,
            "edits_since_look": inner.edits_since_look, "checkpoints": self.checkpoints().len(),
            "folder": self.root.to_string_lossy(),
        })
    }
    /// Ends the child (the hub is stopping, or the project went away).
    pub async fn stop(&self) {
        crate::solidcraft::embed::coedit_gate(&self.root.to_string_lossy())
            .resolve(crate::solidcraft::embed::CoeditDecision::Keep);
        if let Some(c) = self.inner.lock().await.client.take() { c.kill() }
    }

    /// Acquires `Session::inner` across an external write so an agent edit/save cannot race with it.
    pub async fn lock_external(&self) -> ExternalGuard {
        ExternalGuard { inner: self.inner.clone().lock_owned().await }
    }

    /// Reloads the open headless CAD document when an external writer (such as a linked machine's remote push)
    /// updates a file on disk so agent `solidcraft_*` tools never read stale in-memory state.
    pub async fn reload_external(&self, written: &[PathBuf]) {
        self.lock_external().await.reload_written(written).await;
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
