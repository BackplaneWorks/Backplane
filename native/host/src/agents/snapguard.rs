//! The hub's guard around an agent's turn (#1163), on files/snapshot.rs:
//! - before the agent gets the turn's input, the project folder is made a git repository if it is in none, and the work tree is
//!   snapshotted (`turn_guard_start`); the turn's first write through the hub (kicad_edit, a kicad_ipc write, a files_* write) snapshots
//!   again if anything changed since (`write_guard`). This is the hub's doing, never the agent's.
//! - a review request runs read-only: the hub refuses its writes to design files, and Claude is started with deny rules for them.
//! - KiCad IPC writes never refuse or block on large deletions (`kicad_write_guard`): instead, the hub snapshots before writing/deleting
//!   so rollback is always one git commit away; at the turn's end the design files are compared with the snapshot, and a mass loss, a
//!   deleted board or any change a review made opens an ask to restore (`turn_guard_end`).
//! - `/restore` (or `/restore <turn>`) from the person, and the ask's Restore, put the project back to before a turn as a new commit
//!   (`restore_turn`); the state before the restore is kept as a commit too.
use super::{lines::hub_id, now_s, Agents};
use crate::files::kicad::canonical as kc;
use crate::files::{others::{self, Back}, reach, snapshot as sn};
use serde_json::{json, Value};
use std::sync::Arc;

/// The ask a risky turn's end opens.
pub const RESTORE_TOOL: &str = "snapshot_restore";
pub const RESTORE_YES: &str = "Restore to before this turn";
pub const RESTORE_NO: &str = "Keep this turn's changes";
/// The ask a thread shows when git is missing, and what the turn says.
pub const GIT_TOOL: &str = "git_install";
pub const GIT_YES: &str = "Install Git";
pub const GIT_MISSING: &str = "Not started: git is not installed on this computer. Backplane snapshots the project with git before an agent may change it, so agents do not start without it. Press Install Git, then send your message again.";
/// The hub's own lines and settings (snapshots, review mode, restore asks), which the JS hub never wrote: left out of its parity tests.
#[cfg(test)]
pub fn is_guard_event(e: &Value) -> bool {
    (e["$"] == "ActivityLogged" && e["kind"] == "git" && e["act"].as_str().is_some_and(|a| a.starts_with("sg")))
        || (e["$"] == "SettingSet" && e["key"].as_str().is_some_and(|k| k.starts_with("review.ro.") || k.starts_with("restore.ask.") || k.starts_with("git.history.") || k.starts_with("git.confirm.")))
}
/// Timeout for the git availability probe before write_guard / turn_guard_start.
pub const GIT_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Timeout for the pre-turn snapshot inside `turn_guard_start` so a stalled git/repo_lock never leaves a thread stuck at "running" forever.
pub const TURN_SNAP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);
/// ... and for one that gets on, in such limits: ten minutes, with a word in the thread after each.
const SNAP_LIMITS: u32 = 5;
/// Timeout for the pre-write snapshot inside `write_guard` so a stalled git/repo_lock never hangs BeginCommit for 300s.
pub const WRITE_SNAP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

// Let a test wait for this caller's detached work even after the timeout dropped its receiver.
#[cfg(test)]
tokio::task_local! { pub(super) static DETACHED_DONE: tokio::sync::mpsc::UnboundedSender<()>; }

struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() { h.abort(); }
    }
}

pub(super) fn fmt_limit(limit: std::time::Duration) -> String {
    let secs = limit.as_secs_f64();
    if secs >= 1.0 && secs.fract() == 0.0 { format!("{} s", secs as u64) } else { format!("{secs:.2} s") }
}

fn fmt_wait(t: std::time::Duration) -> String { if t.as_secs() >= 60 { format!("{} minutes", t.as_secs() / 60) } else { fmt_limit(t) } }

/// Probe whether git runs here (Windows: one installed since this hub started is put on its PATH first).
/// Returns cached `GitProbe::Ok` immediately once git has succeeded in this session and still exists on PATH;
/// otherwise probes with retry on timeout and distinguishes missing git from transient errors.
pub async fn git_probe() -> crate::files::git::GitProbe {
    crate::files::git::probe_git_cached(GIT_PROBE_TIMEOUT).await
}
/// User-facing error when git is installed (or failed transiently) rather than genuinely missing.
pub fn git_transient_error(reason: &str) -> String {
    format!("Not started: git failed to start or respond ({reason}). Git appears to be installed, so this may be a temporary delay (such as antivirus scanning or a busy machine). Try sending your message again.")
}
/// What a review turn's Claude is told it may not use (deny rules apply in every permission mode).
pub const CLAUDE_DENY: &[&str] = &["Edit(**/*.kicad_pcb)", "Edit(**/*.kicad_sch)", "Edit(**/*.kicad_pro)", "Edit(**/*.kicad_sym)", "Edit(**/*.kicad_mod)", "Edit(**/*.kicad_dru)", "Edit(**/fp-lib-table)", "Edit(**/sym-lib-table)", "Edit(**/*.step)", "Edit(**/*.FCStd)", "Edit(**/*.fab.json)",
    "Write(**/*.kicad_pcb)", "Write(**/*.kicad_sch)", "Write(**/*.kicad_pro)", "Write(**/*.kicad_sym)", "Write(**/*.kicad_mod)", "Write(**/*.kicad_dru)",
    "Bash(rm:*)", "Bash(mv:*)", "Bash(git checkout:*)", "Bash(git restore:*)", "Bash(git reset:*)", "Bash(git clean:*)", "Bash(git stash:*)", "Bash(git rm:*)"];
pub use super::review_mode::{review_key, REVIEW_WHY};
/// What the agent is told with a review's message (agents/mod.rs), so it can say so rather than try and be refused.
pub const REVIEW_NOTE: &str = "[Backplane] This request looked like a review, so this thread is in review mode: the project's design files are read-only for this turn (Backplane refuses writes to them). Review and report; do not try to edit. If changes are needed, say what you would change and tell the person they can switch review mode off with one press (Allow edits, over the message box) or say \"go ahead\".";
/// What the agent is told when a thread was explicitly pinned read-only (saying "go ahead" does not clear a pin).
pub const PINNED_REVIEW_NOTE: &str = "[Backplane] This thread was started read-only (pinned review mode): the project's design files are read-only across turns (Backplane refuses writes to them). Review and report; do not try to edit. If changes are needed, say what you would change and tell the person they can switch review mode off with one press (Allow edits, over the message box).";
/// What the agent is told when the person switches review mode off or on during a thread.
pub fn review_told(on: bool) -> String {
    if on { "[Backplane] The person switched review mode on: the project's design files are read-only from now on (Backplane refuses writes to them). Review and report; do not edit the design.".into() }
    else { "[Backplane] The person switched review mode off: you may change the project's design files now (Backplane's tools no longer refuse it). Carry on with the edits that were asked for.".into() }
}

/// A snapshot that takes longer than this says so in the thread (the agent waits for it: it must hold the state before the turn).
pub const SNAP_SAY: std::time::Duration = std::time::Duration::from_secs(1);

/// One turn's guard state.
#[derive(Debug, Default, Clone)]
pub struct TurnGuard {
    /// the repository's top and the turn's snapshot ("" when there is none)
    pub top: String, pub turn: u64, pub reference: String,
    pub review: bool, pub wrote: bool,
    // Only a live turn in this project's own repository can accept a reset.
    pub(super) history: Option<(String, String, String)>,
}

/// Whether the next turn is a review: a request for one starts it, and it lasts through the follow-ups until a message asks for a change.
/// Only a thread's FIRST message can start one (`first`: the thread has no answer yet): asked in the middle of design work, "what's left to
/// be done?" or "bring up the main items from the review" left a working thread read-only for no reason (the person, 2026-12-03).
pub fn review_next(prev: bool, first: bool, text: &str) -> bool { (first && sn::is_review(text)) || (prev && !sn::asks_change(text)) }
/// Compute `(review_active, next_setting)` for a turn given the current `review.ro.<thread>` value.
/// A thread explicitly started read-only (`"pin"`) stays read-only across any prompt until the person switches it off (`"0"`).
pub fn review_decision<'a>(cur: &'a str, first: bool, text: Option<&str>) -> (bool, &'a str) {
    if super::review_mode::is_pinned(cur) { return (true, super::review_mode::PINNED) }
    let prev = super::review_mode::is_on(cur);
    let review = text.map_or(prev, |t| review_next(prev, first, t));
    let want = if review { "1" } else if text.is_none() { cur } else { "" };
    (review, want)
}
/// What a review turn may still send to KiCad: reads, opening a document, the view (layers, selection), checks and exports.
pub fn review_allows(ty: &str) -> bool {
    let n = ty.rsplit('.').next().unwrap_or(ty);
    crate::files::kicad::ipc::is_read(ty) || crate::files::kicad::ipc::is_sim(ty) || matches!(n, "OpenDocument" | "SetActiveLayer" | "SetVisibleLayers" | "HitTest" | "RunChecks" | "RunDrc" | "RunErc") || n.contains("Selection") || n.starts_with("Export") || n.starts_with("Plot")
}
/// `/restore` or `/restore <turn>` from the person: Some(turn, 0 for the last one).
pub fn restore_command(text: &str) -> Option<u64> {
    let t = text.trim(); let rest = t.strip_prefix("/restore")?;
    if rest.is_empty() { return Some(0) }
    if !rest.starts_with(' ') { return None }
    rest.trim().parse().ok()
}
/// `/restore revert-<n>` from the person, also `/restore revert` (Some(0): the last one): the state before one of the thread's reverts.
pub fn revert_command(text: &str) -> Option<u64> {
    let rest = text.trim().strip_prefix("/restore ")?.trim().strip_prefix("revert")?;
    if rest.is_empty() { return Some(0) }
    rest.strip_prefix(['-', ' '])?.trim().parse().ok().filter(|n| *n > 0)
}

impl Agents {
    async fn guard_say(&self, th: &str, tone: &str, summary: String) {
        let now = now_s();
        self.commit_events(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("sg", now, self.seq_n()),"tone":tone,"kind":"git","summary":summary,"at":now})]).await
    }
    pub fn turn_guard(&self, th: &str) -> Option<TurnGuard> { self.turn_guards.lock().unwrap().get(th).cloned() }
    /// Settings > Threads and git > Git > Keep Backplane's commits off my branch (settings/offbranch.rs, #1188): snapshots go on Backplane's refs
    /// even in a repository it made.
    async fn off_branch(&self) -> bool { crate::settings::offbranch::on(&self.world().await.setting(crate::settings::offbranch::KEY)) }
    /// `thread.review {thread, on}`: the person's press on the thread's review bar. Review mode switches on or off at once, the running turn's
    /// guard too (its next write is refused or allowed), it is logged in the thread, and the agent is told (a running Claude turn at once,
    /// another at its next Backplane tool result or its next turn).
    pub async fn review_set(self: &Arc<Self>, th: &str, on: bool) -> Result<(), String> {
        let cur = self.world().await.setting(&review_key(th)).to_string();
        let was = super::review_mode::is_on(&cur) || self.turn_guard(th).is_some_and(|g| g.review);
        let now = now_s();
        let want = if on { if super::review_mode::is_pinned(&cur) { super::review_mode::PINNED } else { "1" } } else { "0" };
        // kept first: a switch the log did not take is refused and changes nothing, or the next turn would undo what the person believes is on
        if cur != want { self.stored(vec![json!({"$":"SettingSet","key":review_key(th),"value":want,"at":now})]).await? }
        if let Some(g) = self.turn_guards.lock().unwrap().get_mut(th) { g.review = on }
        if was == on { return Ok(()) }
        self.guard_say(th, "info", if on { "You switched review mode on: the design files are read-only for this thread until a message asks for a change.".into() } else { "You switched review mode off: the agent may change the design files.".into() }).await;
        let id = hub_id("rv", now, self.seq_n());
        // off the press's path: the thread's actor may be busy a moment (a snapshot), and the person's press answers at once
        let (me, th2) = (self.clone(), th.to_string());
        tokio::spawn(async move { if let Err(e) = me.ride_note(&th2, &id, &review_told(on)).await { eprintln!("snapguard: {th2}: review {on}: the agent was not told: {e}") } });
        Ok(())
    }
    /// Whether this thread's turn is a review (read-only).
    pub async fn in_review(&self, th: &str) -> bool { self.turn_guard(th).map_or_else(|| false, |g| g.review) || super::review_mode::is_on(&self.world().await.setting(&review_key(th))) }
    /// Whether this thread is pinned read-only (`review.ro.<thread> == "pin"`).
    pub async fn is_pinned_review(&self, th: &str) -> bool { super::review_mode::is_pinned(&self.world().await.setting(&review_key(th))) }

    /// Before a turn's input reaches the agent: the folder made a repository if it is in none, the review mode decided from the request
    /// (`text`, None to keep the last one), and the work tree snapshotted.
    /// Ok(true): ready to start; Ok(false): cancelled by Stop/Interrupt while waiting; Err: git missing or pre-turn snapshot timed out.
    pub(crate) async fn turn_guard_start_interruptible(
        self: &Arc<Self>,
        th: &str,
        cwd: &str,
        text: Option<&str>,
        ends: &super::HistEnds,
        stop_gen: u64,
    ) -> Result<bool, String> {
        if crate::copy::on() || cwd.is_empty() { return Ok(true) }
        // a bot's own thread or a project-free Quick Chat works in its own folder, never blocked for git, never snapshotted
        { let w = self.world().await; if w.bot_of.contains_key(th) || w.threads.get(th).is_some_and(|t| t.project == crate::sidebar::CHATS) { return Ok(true) } }
        let git = tokio::select! {
            biased;
            _ = ends.stopped_since(stop_gen) => return Ok(false),
            res = git_probe() => res,
        };
        match git {
            crate::files::git::GitProbe::Ok { .. } => {}
            crate::files::git::GitProbe::NotInstalled => {
                self.git_missing(th).await;
                return Err(GIT_MISSING.into());
            }
            crate::files::git::GitProbe::TransientError { reason, .. } => {
                eprintln!("snapguard: {th}: pre-turn git probe failed transiently: {reason}");
                return Err(git_transient_error(&reason));
            }
        }
        self.close_asks(th, GIT_TOOL, "Git is installed").await; // installed meanwhile (setup, or this ask's own press): the ask is done
        let limit = self.hub.setting("snap.timeout.ms").await
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&ms| ms > 0).map(std::time::Duration::from_millis)
            .unwrap_or(TURN_SNAP_TIMEOUT);
        // a folder that does not answer: the turn could neither be snapshotted nor run there, and starting anything in it would hold the hub
        let root = reach::design_root(cwd).await?;
        let say = if reach::ask(&root).await? {
            let (me, th2) = (self.clone(), th.to_string());
            Some(tokio::spawn(async move {
                tokio::time::sleep(SNAP_SAY).await;
                me.guard_say(&th2, "info", "Taking a snapshot of the project before the agent starts (a large folder takes a while the first time)\u{2026}".into()).await;
            }))
        } else { None };
        let _say = AbortOnDrop(say);
        // Detached so a timeout or Stop never drops `repo_lock` while a non-abortable write git child is still finishing,
        // and a late-finishing snapshot never overwrites a newer turn's guard.
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let (me, th_s, cwd_s, text_s) = (self.clone(), th.to_string(), cwd.to_string(), text.map(str::to_string));
        tokio::spawn(async move {
            let g = me.compute_guard(&th_s, &cwd_s, text_s.as_deref(), true, false).await;
            let _ = tx.send(g);
        });
        let mut waited = limit;
        let res = tokio::select! {
            biased;
            _ = ends.stopped_since(stop_gen) => return Ok(false),
            r = async {
                // the limit is for a git that hangs: one that wrote objects meanwhile is at work (many new files on a slow disk), and is waited for
                // (nearly every one is done long before: git's folder is looked at only once it takes seconds, and beside the wait)
                let early = (limit / 4).min(std::time::Duration::from_secs(5));
                if let Ok(r) = tokio::time::timeout(early, &mut rx).await { return Ok(r) }
                let mut last = tokio::select! { r = &mut rx => return Ok(r), o = sn::last_object(&root) => o };
                for n in 1.. {
                    let r = tokio::time::timeout(if n == 1 { limit - early } else { limit }, &mut rx).await; waited = limit * n;
                    if r.is_ok() || n >= SNAP_LIMITS { return r }
                    let now = sn::last_object(&root).await; if now <= last { return r } last = now;
                    self.guard_say(th, "info", format!("Still taking the snapshot after {}: git is at work on many new files. The agent starts when it is done; Stop ends the wait.", fmt_wait(waited))).await;
                }
                unreachable!()
            } => r,
        };
        drop(_say);
        match res {
            Ok(Ok(g)) => {
                self.turn_guards.lock().unwrap().insert(th.to_string(), g);
                Ok(true)
            }
            Ok(Err(_)) => Err("Pre-turn git snapshot failed unexpectedly. Retry the turn.".into()),
            Err(_) => {
                let secs_str = if waited > limit { fmt_wait(waited) } else { fmt_limit(limit) };
                Err(format!("Could not snapshot the project before starting: pre-turn git snapshot timed out after {secs_str} (git or the project repository lock did not finish). Retry once git is idle."))
            }
        }
    }
    /// Compute the snapshot and review state without mutating `self.turn_guards` (used so a timed-out detached call cannot overwrite a newer turn).
    async fn compute_guard(self: &Arc<Self>, th: &str, cwd: &str, text: Option<&str>, new_turn: bool, emit_say: bool) -> TurnGuard {
        let w = self.world().await;
        let cur = w.setting(&review_key(th)).to_string(); let prev = super::review_mode::is_on(&cur);
        let first = w.threads.get(th).map_or(true, |t| !t.has_assistant && t.last_assistant.is_empty());
        drop(w);
        let (review, want) = review_decision(&cur, first, text);
        if want != cur { let now = now_s(); self.commit_events(vec![json!({"$":"SettingSet","key":review_key(th),"value":want,"at":now})]).await }
        if review && !prev { self.guard_say(th, "info", format!("{REVIEW_WHY} Allow edits (over the message box) switches it off, or ask for a change in a message.")).await }
        if new_turn { self.close_asks(th, RESTORE_TOOL, RESTORE_NO).await }
        let root = match reach::design_root(cwd).await { Ok(r) => r, Err(s) => { self.guard_say(th, "warn", s.to_string()).await; return TurnGuard { review, ..Default::default() } } };
        if !reach::ask(&root).await.unwrap_or(false) { return TurnGuard { review, ..Default::default() } } // no folder: nothing to snapshot (the turn says why it cannot run there)
        let mut g = TurnGuard { review, ..Default::default() };
        // The agent gets the turn only once the snapshot is taken: it must hold the state before the turn, whatever the agent's own tools write
        // (#1233, #1246). The snapshot is incremental (files/snapshot.rs keeps its index between turns), so it is quick after the first; a slow one
        // says so in the thread.
        let _say = if emit_say {
            let (me, th2) = (self.clone(), th.to_string());
            AbortOnDrop(Some(tokio::spawn(async move { tokio::time::sleep(SNAP_SAY).await; me.guard_say(&th2, "info", "Taking a snapshot of the project before the agent starts (a large folder takes a while the first time)\u{2026}".into()).await })))
        } else { AbortOnDrop(None) };
        let r = self.take_snapshot(th, &root).await;
        drop(_say);
        if let Some(mut snap) = r {
            snap.review = review;
            if !new_turn { snap.history = None }
            g = snap;
        }
        g
    }

    /// The folder `root` made a repository if it is in none, and its work tree snapshotted for `th`'s next turn: a turn guard, None when
    /// there is no repository or no snapshot (said in the thread).
    pub(super) async fn take_snapshot(self: &Arc<Self>, th: &str, root: &str) -> Option<TurnGuard> {
        let uh = std::path::PathBuf::from(&self.host.user_home);
        let off = self.off_branch().await;
        let r = root.to_string();
        let made = reach::apart(root, move || async move { sn::ensure_repo(&r, Some(&uh), off).await }).await.unwrap_or_else(|s| Err(s.into()));
        match &made { Ok(e) => { let l = e.line(); if !l.is_empty() { self.guard_say(th, if e.not_made.is_empty() { "info" } else { "warn" }, l).await } } Err(e) => self.guard_say(th, "warn", format!("Not made a git repository: {e}")).await }
        let top = match made {
            Ok(e) if !e.top.is_empty() => e.top,
            _ => sn::top_of(root).await.ok()??,
        };
        let title = self.thread_title(th).await;
        let (t, h) = (top.clone(), th.to_string());
        match reach::apart(&top, move || async move { sn::snapshot_next(&t, &h, |turn| sn::snap_msg(&h, turn, &title, ""), off).await }).await.unwrap_or_else(|s| Err(s.into())) {
            // every turn's snapshot is logged, a quiet line (present::thread::quiet_act): the person's message offers Restore to before this from it
            Ok(s) => {
                // A bot or reparented thread can work in an unrelated repository.
                let project = {
                    let m = self.hub.model().await;
                    m.threads.get(th).filter(|t| !t.deleted).and_then(|t| m.projects.get(&t.project)
                        .filter(|p| !p.removed).map(|p| (t.project.clone(), p.root.clone())))
                };
                let now = now_s();
                let mut events = vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("sg", now, self.seq_n()),"tone":"info","kind":"git","summary":s.line(),"at":now})];
                let mut guard = TurnGuard { top, turn: s.turn, reference: s.reference, ..Default::default() };
                if let Some((p, dir)) = project {
                    use crate::files::{git::dirs_of, history_guard};
                    if let (Ok(Some(actual)), Ok(Some(owner))) = (dirs_of(&guard.top).await, dirs_of(&dir).await) {
                        if actual.common == owner.common {
                            let key = history_guard::history(&p);
                            let mut known = self.hub.setting(&key).await.unwrap_or_default();
                            if known.is_empty() {
                                known = history_guard::remember(&s.history, "");
                                events.push(history_guard::setting(&key, &known));
                            }
                            guard.history = Some((p, dir, known));
                        }
                    }
                }
                self.commit_events(events).await;
                Some(guard)
            }
            Err(e) => { self.guard_say(th, "warn", format!("No snapshot before this turn: {e}")).await; None }
        }
    }

    /// Run a future on a detached task bounded by `limit` so a caller timeout never drops the spawned task's guards (such as `repo_lock`)
    /// while an underlying non-abortable write subprocess is still finishing.
    pub(crate) async fn await_detached<T: Send + 'static>(
        limit: std::time::Duration,
        fut: impl std::future::Future<Output = T> + Send + 'static,
    ) -> Result<T, ()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        #[cfg(test)] let done = DETACHED_DONE.try_with(Clone::clone);
        tokio::spawn(async move {
            let res = fut.await;
            let _ = tx.send(res);
            #[cfg(test)] if let Ok(done) = done { let _ = done.send(()); }
        });
        match tokio::time::timeout(limit, rx).await {
            Ok(Ok(v)) => Ok(v),
            _ => Err(()),
        }
    }

    /// Before a write through the hub to `path` (absolute): a review refuses it when it is a design file; the turn's first write snapshots
    /// first (again, when the person or the agent changed something since the turn's snapshot).
    pub async fn write_guard(self: &Arc<Self>, th: &str, path: &str) -> Result<(), String> {
        self.write_guard_within(th, path, WRITE_SNAP_TIMEOUT).await
    }
    pub(crate) async fn write_guard_within(self: &Arc<Self>, th: &str, path: &str, limit: std::time::Duration) -> Result<(), String> {
        if crate::copy::on() { return Ok(()) }
        let rel = path.rsplit_once("/.backplane/worktrees/").map(|x| x.1.split_once('/').map_or("", |y| y.1).to_string()).unwrap_or_else(|| path.to_string());
        let design = kc::is_design(&rel) || kc::is_document(path) || path.ends_with(".kicad_pro");
        if design && self.in_review(th).await { return Err(sn::review_refusal_for(path.rsplit('/').next().unwrap_or(path), self.is_pinned_review(th).await)) }
        let g = self.turn_guard(th);
        if g.as_ref().is_some_and(|g| g.wrote) { return Ok(()) }
        let timed_out = || {
            let secs_str = fmt_limit(limit);
            (
                format!("No snapshot before this turn's first edit: pre-write git snapshot timed out after {secs_str}"),
                format!("KiCad write blocked: pre-write git snapshot timed out after {secs_str} (git or the project repository lock did not finish). Retry once git is idle."),
            )
        };
        match g {
            Some(g) if !g.top.is_empty() => {
                let title = self.thread_title(th).await;
                let off_branch = self.off_branch().await;
                let top = g.top.clone();
                let reference = format!("{}-edit", g.reference);
                let msg = sn::snap_msg(th, g.turn, &title, "before its first edit");
                let th_s = th.to_string();
                match Self::await_detached(limit, async move { sn::snapshot(&top, &th_s, &reference, &msg, off_branch).await }).await {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => self.guard_say(th, "warn", format!("No snapshot before this turn's first edit: {e}")).await,
                    Err(()) => {
                        let (say_msg, err_msg) = timed_out();
                        self.guard_say(th, "warn", say_msg).await;
                        return Err(err_msg);
                    }
                }
            }
            // no snapshot of this turn yet (a turn that started before this hub did): take it now
            _ => {
                match git_probe().await {
                    crate::files::git::GitProbe::Ok { .. } => {}
                    crate::files::git::GitProbe::NotInstalled => {
                        self.git_missing(th).await;
                        return Err(GIT_MISSING.into());
                    }
                    crate::files::git::GitProbe::TransientError { reason, .. } => {
                        eprintln!("snapguard: {th}: pre-write git probe failed transiently: {reason}");
                        return Err(format!("Write blocked: git failed to start or respond ({reason}). Retry once git is responsive."));
                    }
                }
                let cwd = self.world().await.cwd(th);
                if !crate::copy::on() && !cwd.is_empty() {
                    let me = self.clone();
                    let th_s = th.to_string();
                    match Self::await_detached(limit, async move { me.compute_guard(&th_s, &cwd, None, false, true).await }).await {
                        Ok(mut computed) => {
                            computed.wrote = true;
                            self.turn_guards.lock().unwrap().insert(th.to_string(), computed);
                            return Ok(());
                        }
                        Err(()) => {
                            let (say_msg, err_msg) = timed_out();
                            self.guard_say(th, "warn", say_msg).await;
                            return Err(err_msg);
                        }
                    }
                }
            }
        }
        if let Some(x) = self.turn_guards.lock().unwrap().get_mut(th) { x.wrote = true }
        Ok(())
    }

    /// Before a KiCad IPC write: review mode refuses writes; the turn's first write snapshots the work tree (`write_guard`), and a
    /// `DeleteItems` after an earlier write in the same turn snapshots any uncommitted work on disk before deleting so rollback is always
    /// one git commit away. Large deletions are never refused or blocked on approval.
    pub async fn kicad_write_guard(self: &Arc<Self>, th: &str, doc: &str, ty: &str, msg: &Value) -> Result<(), String> {
        if crate::copy::on() || doc.is_empty() { return Ok(()) }
        if self.in_review(th).await && !review_allows(ty) { return Err(sn::review_refusal_for(doc.rsplit('/').next().unwrap_or(doc), self.is_pinned_review(th).await)) }
        if review_allows(ty) { return Ok(()) }
        let already_wrote = self.turn_guard(th).is_some_and(|g| g.wrote);
        self.write_guard(th, doc).await?;
        let short = ty.rsplit('.').next().unwrap_or(ty);
        if already_wrote && short == "DeleteItems" && msg["item_ids"].as_array().is_some_and(|a| !a.is_empty()) {
            self.pre_delete_snapshot(th, WRITE_SNAP_TIMEOUT).await?;
        }
        Ok(())
    }
    /// Snapshot any uncommitted work on disk before a KiCad `DeleteItems` call when the turn has already written earlier,
    /// so every deletion has a clean pre-edit rollback point in git. No-op commit when the tree is already clean.
    async fn pre_delete_snapshot(self: &Arc<Self>, th: &str, limit: std::time::Duration) -> Result<(), String> {
        let Some(g) = self.turn_guard(th).filter(|g| !g.top.is_empty()) else { return Ok(()) };
        let title = self.thread_title(th).await;
        let off_branch = self.off_branch().await;
        let top = g.top.clone();
        let reference = format!("{}-pre-delete", g.reference);
        let msg = sn::snap_msg(th, g.turn, &title, "before deleting items");
        let th_s = th.to_string();
        match Self::await_detached(limit, async move { sn::snapshot(&top, &th_s, &reference, &msg, off_branch).await }).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => { self.guard_say(th, "warn", format!("No snapshot before deleting items: {e}")).await; Ok(()) }
            Err(()) => {
                let secs_str = fmt_limit(limit);
                self.guard_say(th, "warn", format!("No snapshot before deleting items: pre-write git snapshot timed out after {secs_str}")).await;
                Err(format!("KiCad write blocked: pre-write git snapshot timed out after {secs_str} (git or the project repository lock did not finish). Retry once git is idle."))
            }
        }
    }
    /// A `files_*` write of `paths` (project-relative, "" skipped): `write_guard` for each, resolved the way the files tools resolve them.
    pub async fn files_write_guard(self: &Arc<Self>, th: &str, paths: &[&str]) -> Result<(), String> {
        let Some(root) = crate::files::root_of(&self.hub, th).await else { return Ok(()) }; let root = root.to_string_lossy().into_owned();
        for p in paths.iter().filter(|p| !p.is_empty()) {
            let (r, rel) = kc::direct(&root, p);
            self.write_guard(th, &if rel.starts_with('/') { rel } else { format!("{r}/{rel}") }).await?;
        }
        Ok(())
    }

    /// A turn ended: its design files are compared with its snapshot. A mass loss, a board or schematic gone, or any design change a review
    /// made opens an ask to restore to before the turn. Use only the guard jobs_end took before spawning this task.
    pub async fn turn_guard_end(self: &Arc<Self>, th: &str, g: TurnGuard) {
        if crate::copy::on() || g.top.is_empty() { return }
        let lines = design_losses(&g.top, &g.reference).await;
        let changed = if g.review { review_changes(&g.top, &g.reference).await } else { vec![] };
        if lines.is_empty() && changed.is_empty() { return }
        let detail = restore_detail(&lines, &changed, &short_of(&g.top, &g.reference).await, g.turn);
        let now = now_s(); let id = hub_id("q", now, self.seq_n());
        let pend = self.pending_ev(th, 1, "", now).await;
        self.commit_events(vec![
            json!({"$":"SettingSet","key":format!("restore.ask.{id}"),"value":format!("{}\n{}", g.top, g.turn),"at":now}),
            json!({"$":"AskOpened","id":id,"thread":th,"kind":"input","tool":RESTORE_TOOL,"detail":detail,"options":format!("{RESTORE_YES}\n{RESTORE_NO}"),"at":now}), pend]).await;
    }
    /// Git is missing: an Install Git ask in the thread (once while it is open).
    async fn git_missing(&self, th: &str) {
        if self.world().await.asks.values().any(|a| a.thread == th && a.tool == GIT_TOOL) { return }
        let now = now_s(); let id = hub_id("q", now, self.seq_n());
        let pend = self.pending_ev(th, 1, "", now).await;
        self.commit_events(vec![json!({"$":"AskOpened","id":id,"thread":th,"kind":"input","tool":GIT_TOOL,"detail":format!("{GIT_MISSING} {}", crate::present::onboard::GIT_WHY),"options":format!("{GIT_YES}\nNot now"),"at":now}), pend]).await;
    }
    /// This thread's open asks of `tool` close, answered `answer`: Git runs now (else its ask, and the phone alert, stays open after Git is installed),
    /// or a new turn starts and an earlier turn's restore ask closes as kept (its snapshot stays; `/restore <turn>` still works).
    async fn close_asks(&self, th: &str, tool: &str, answer: &str) {
        let open: Vec<String> = { let w = self.world().await; w.asks.iter().filter(|(_, a)| a.thread == th && a.tool == tool).map(|(i, _)| i.clone()).collect() };
        for id in open { let now = now_s(); let pend = self.pending_ev(th, 0, &id, now).await; self.commit_events(vec![json!({"$":"AskClosed","id":id,"answer":answer,"at":now}), pend]).await }
    }
    /// The person answered the Install Git ask.
    pub async fn git_answer(self: &Arc<Self>, ask: &str, th: &str, answer: &str) -> Result<(), String> {
        let now = now_s(); let pend = self.pending_ev(th, 0, ask, now).await;
        self.commit_events(vec![json!({"$":"AskClosed","id":ask,"answer":answer,"at":now}), pend]).await;
        if answer != GIT_YES { return Ok(()) }
        match crate::settings::onboard::install_tool(&self.hub, "git").await {
            Ok(_) => self.guard_say(th, "info", "Installing Git. Setup's Design tools step shows how it goes; send your message again once it is done.".into()).await,
            Err(e) => self.guard_say(th, "error", format!("Git did not start installing: {e}. Install it from https://git-scm.com/downloads, then send your message again.")).await,
        }
        Ok(())
    }
    /// The person answered a restore ask.
    pub async fn restore_answer(self: &Arc<Self>, ask: &str, th: &str, answer: &str) -> Result<(), String> {
        let now = now_s();
        let at = self.world().await.setting(&format!("restore.ask.{ask}")).to_string();
        let pend = self.pending_ev(th, 0, ask, now).await;
        self.commit_events(vec![json!({"$":"AskClosed","id":ask,"answer":answer,"at":now}), pend]).await;
        if answer != RESTORE_YES { self.guard_say(th, "info", "Kept this turn's changes. The snapshot from before it stays: /restore brings it back.".into()).await; return Ok(()) }
        crate::files::history_guard::check(&self.hub, th, None).await?;
        let (top, turn) = at.split_once('\n').map(|(a, b)| (a.to_string(), b.parse().unwrap_or(0))).unwrap_or_default();
        self.restore_turn(th, &top, turn).await.map(|_| ())
    }
    /// `/restore [turn]`: the thread's project back to before that turn (0: its last), said in the thread.
    pub async fn restore_command(self: &Arc<Self>, th: &str, turn: u64) -> Result<(), String> {
        crate::files::history_guard::check(&self.hub, th, None).await?;
        let cwd = self.world().await.cwd(th);
        let root = match reach::design_root(&cwd).await { Ok(r) => r, Err(s) => { self.guard_say(th, "warn", s.to_string()).await; return Ok(()) } };
        let top = match sn::top_of(&root).await { Ok(t) => t, Err(s) => { self.guard_say(th, "warn", s.to_string()).await; return Ok(()) } };
        let Some(top) = top else { self.guard_say(th, "warn", "Nothing to restore: this project is not a git repository yet (its next turn makes it one).".into()).await; return Ok(()) };
        if self.strayed(th, &root, &top).await { self.guard_say(th, "warn", format!("Not restored: {root} has lost its own .git, and git takes it for a part of {top}. No file was changed.")).await; return Ok(()) }
        // after a restore that was cut, `/restore` alone only repairs: the last turn's work is not taken away with it
        if turn == 0 && !self.world().await.threads.get(th).is_some_and(|t| t.turn == "running") {
            let mut cut = vec![];
            let tops = match self.tops_of(th).await { Ok(t) => t, Err(s) => { self.guard_say(th, "warn", s.to_string()).await; return Ok(()) } };
            for t in tops { let d = t.clone(); match reach::apart(&t, move || async move { sn::is_cut(&d).await }).await {
                Ok(Ok(true)) => cut.push(t), Ok(Ok(false)) => {}
                // not known: another folder's last turn is not what the person asks for then
                Ok(Err(e)) => { self.guard_say(th, "warn", not_seen(&t, &e)).await; return Ok(()) }
                Err(s) => { self.guard_say(th, "warn", s.to_string()).await; return Ok(()) } } }
            for t in &cut {
                match sn::put_cut_back(t).await {
                    Ok(n) => self.guard_say(th, "info", format!("Put back {n} file{} of the restore that was cut in the middle: {} is as it was before it.", if n == 1 { "" } else { "s" }, if *t == top { "the project" } else { "this thread's worktree" })).await,
                    Err(e) => self.guard_say(th, "error", format!("Not put back: {e}.")).await,
                }
            }
            if !cut.is_empty() { return Ok(()) }
        }
        let turn = if turn == 0 { sn::snaps(&top, th).await.last().map_or(0, |x| x.0) } else { turn };
        if turn == 0 { self.guard_say(th, "warn", "Nothing to restore: this thread has no snapshot yet.".into()).await; return Ok(()) }
        self.restore_turn(th, &top, turn).await.map(|_| ())
    }
    /// The checkouts a restore or a revert of this thread changes: the one its design is in, and its own folder (a hardware thread's worktree).
    async fn tops_of(&self, th: &str) -> Result<Vec<String>, String> {
        let cwd = self.world().await.cwd(th); let mut all = vec![reach::design_root(&cwd).await?]; all.extend(crate::files::root_of(&self.hub, th).await.map(|r| r.to_string_lossy().into_owned()));
        let mut tops = vec![]; for d in all { match sn::top_of(&d).await? {
            Some(t) if self.strayed(th, &d, &t).await => return Err(not_seen(&d, STRAYED)),
            Some(t) => if !tops.contains(&t) { tops.push(t) },
            // a folder that is gone has nothing to put back; one that is there and that git cannot open may have
            None => match std::fs::symlink_metadata(&d) { Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {} _ => return Err(not_seen(&d, "git cannot open it")) },
        } }
        Ok(tops)
    }
    /// Whether `d` is the thread's own worktree and `top`, where git found a repository for it, is another folder's: with its `.git` gone git goes on
    /// upwards, to the main checkout most of the time. A project that is a folder of its repository has its worktrees' same folder.
    async fn strayed(&self, th: &str, d: &str, top: &str) -> bool {
        let (wt, root) = { let w = self.world().await; let Some(t) = w.threads.get(th) else { return false }; if t.project.is_empty() || t.project == crate::sidebar::CHATS { return false } (t.worktree.clone(), w.roots.get(&t.project).cloned().unwrap_or_default()) };
        if wt.is_empty() || root.is_empty() || !same_folder(d, std::path::Path::new(&wt)) || same_folder(d, std::path::Path::new(&root)) { return false }
        let under = match sn::top_of(&root).await { Ok(Some(t)) => match (std::fs::canonicalize(&root), std::fs::canonicalize(&t)) { (Ok(r), Ok(t)) => r.strip_prefix(&t).map(|p| p.to_path_buf()).unwrap_or_default(), _ => Default::default() }, _ => Default::default() };
        let top = std::path::Path::new(top); !same_folder(d, top) && !same_folder(d, &top.join(under))
    }
    /// `/restore revert-<n>` (0: the last): the project as it was before that revert, in the folder the revert changed (files/mod.rs `git.revert`): a
    /// hardware thread's own worktree, not the main checkout its snapshots are of. When the thread has another folder now, or that one is gone,
    /// nothing is written anywhere and the thread is told where the state is.
    pub async fn restore_revert(self: &Arc<Self>, th: &str, n: u64) -> Result<(), String> {
        crate::files::history_guard::check(&self.hub, th, None).await?;
        let warn = |m: String| self.guard_say(th, "warn", m);
        let Some(root) = crate::files::root_of(&self.hub, th).await else { warn(format!("Nothing to restore: {}", crate::files::threadpath::NO_FOLDER)).await; return Ok(()) };
        let here = match sn::top_of(&root.to_string_lossy()).await { Ok(t) => t, Err(s) => { warn(s.to_string()).await; return Ok(()) } };
        // (the refs are the repository's: with the thread's folder gone, the project's own has them)
        let top = if here.is_some() { here.clone() } else {
            let project = self.world().await.threads.get(th).map(|t| t.project.clone()).unwrap_or_default();
            match crate::files::root_of(&self.hub, &format!("project-home-{project}")).await { None => None, Some(r) => match sn::top_of(&r.to_string_lossy()).await { Ok(t) => t, Err(s) => { warn(s.to_string()).await; return Ok(()) } } }
        };
        let none = || warn(if n == 0 { "Nothing to restore: no revert of this thread has kept anything.".into() } else { format!("Nothing to restore: this thread has no revert-{n}.") });
        let Some(top) = top else { none().await; return Ok(()) };
        let last = match sn::last_revert(&top, th).await { Ok(l) => l, Err(e) => { self.guard_say(th, "error", format!("Not restored: {e}")).await; return Ok(()) } };
        let n = if n == 0 { last } else { n }; if n == 0 || n > last { none().await; return Ok(()) }
        let r = sn::revert_ref(th, n);
        let was = match sn::revert_in(&top, &r).await { Ok(w) => w, Err(e) => { self.guard_say(th, "error", format!("Not restored: {e}")).await; return Ok(()) } };
        let now = match here { None => None, Some(t) => match reach::apart(&t.clone(), move || async move { sn::worktree_name(&t) }).await { Ok(Ok(w)) => Some(w), Ok(Err(e)) => { warn(format!("Not restored: {e}. No file was changed.")).await; return Ok(()) } Err(s) => { warn(s.to_string()).await; return Ok(()) } } };
        if now.as_ref() != Some(&was) {
            let name = |w: &str| if w.is_empty() { "the project's main folder".to_string() } else { format!("the worktree {w}") };
            let now = now.map_or("this thread's folder is not there any more".to_string(), |w| format!("this thread now works in {}", name(&w)));
            warn(format!("Not restored: revert {n} was in {}, and {now}. No file was changed. What it kept is in git as {r}: `git ls-tree -r --name-only {r}^` lists the files, `git cat-file blob {r}^:<file>` gives one.", name(&was))).await; return Ok(())
        }
        let done = self.restore_to(th, &top, Back::Undo(n)).await?;
        if !done.left.is_empty() { self.guard_say(th, "info", format!("As they were before that revert, the big ones are kept in git: `git cat-file blob {r}^:<file>`.")).await }
        Ok(())
    }
    /// `thread.restore {thread, turn, commit}`: a user message's Restore to before this. `turn` 0 (a snapshot line from before it named its turn):
    /// the thread's snapshot whose commit is `commit`.
    pub async fn restore_pressed(self: &Arc<Self>, th: &str, turn: u64, commit: &str) -> Result<(), String> {
        if turn > 0 { return self.restore_command(th, turn).await }
        crate::files::history_guard::check(&self.hub, th, None).await?;
        let cwd = self.world().await.cwd(th);
        let top = sn::top_of(&reach::design_root(&cwd).await?).await?.ok_or("this project is not a git repository")?;
        let c = commit.trim();
        let n = if c.len() >= 4 && c.chars().all(|x| x.is_ascii_hexdigit()) { sn::snaps(&top, th).await.into_iter().filter(|(_, full)| full.starts_with(c)).map(|x| x.0).last() } else { None };
        match n { Some(n) => self.restore_command(th, n).await, None => Err(format!("no snapshot {c} of this thread")) }
    }
    /// At the hub's start: a restore or revert the last hub was killed in is said in its thread. The files are left to the person.
    /// Each different folder is asked for itself, so one that does not answer keeps no other's from being said; a few are read at a time.
    pub async fn say_cut_restores(self: &Arc<Self>) {
        if crate::copy::on() { return }
        // each with the threads that work there: a hardware thread has its own worktree beside the main checkout
        let folders = { let w = self.world().await; let mut f = std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
            for (id, t) in w.threads.iter().filter(|(_, t)| !t.archived && !t.deleted) { for d in [w.cwd(id), t.worktree.clone()] { if !d.is_empty() { f.entry(d).or_default().insert(id.clone()); } } } f };
        let (few, mut all) = (Arc::new(tokio::sync::Semaphore::new(8)), tokio::task::JoinSet::new());
        for (dir, there) in folders { let (me, few) = (self.clone(), few.clone()); all.spawn(async move {
            if reach::ask(&dir).await.is_err() { return }
            let _one = few.acquire_owned().await;
            let cut = reach::blocking(move || sn::cut_restores(&[kc::design_root(&dir), dir].into())).await;
            for (th, n, top) in cut {
                // its thread, when `/restore` there reaches this folder; else one that works in it (a worktree made for a fork of that thread)
                let reaches = match me.tops_of(&th).await { Ok(tops) => reach::blocking(move || tops.iter().any(|t| same_folder(t, &top))).await, Err(_) => false };
                let told = if reaches { Some(th) } else { there.iter().next().cloned() };
                let Some(th) = told else { continue };
                me.guard_say(&th, "warn", format!("Backplane was stopped in the middle of a restore: {n} file{} half way. /restore puts {} back as before it.", if n == 1 { " is" } else { "s are" }, if n == 1 { "it" } else { "them" })).await
            }
        }); }
        while all.join_next().await.is_some() {}
    }
    async fn restore_turn(self: &Arc<Self>, th: &str, top: &str, turn: u64) -> Result<sn::Restored, String> { self.restore_to(th, top, Back::Restore(turn)).await }
    async fn restore_to(self: &Arc<Self>, th: &str, top: &str, back: Back) -> Result<sn::Restored, String> {
        let (reference, when) = match back { Back::Undo(n) => (sn::revert_ref(th, n), format!("before revert {n}")), Back::Restore(n) | Back::Revert(n) => (sn::snap_ref(th, n), format!("before turn {n}")) };
        if self.world().await.threads.get(th).is_some_and(|t| t.turn == "running") { let m = "Not restored: the thread's turn is still running. Stop it first, then restore.".to_string(); self.guard_say(th, "warn", m.clone()).await; return Err(m) }
        others::before(&self.hub, th, top, back, others::PERSON.try_with(|v| *v).unwrap_or(false)).await?;
        let (t, h, off, to, what) = (top.to_string(), th.to_string(), self.off_branch().await, reference, format!("{th} to {when}"));
        let r = reach::apart(top, move || async move { sn::restore(&t, &h, &to, &what, off).await }).await.unwrap_or_else(|s| Err(s.into()));
        if let Ok(x) = &r { others::after(&self.hub, th, top, back, Some(&x.saved), None); }
        // the next prompt its agent predicted was about the project as it was
        if r.is_ok() { self.restored.lock().unwrap().insert(th.to_string()); self.commit_events(vec![json!({"$":"SettingSet","key":crate::present::suggest::key(th),"value":"","at":now_s()})]).await }
        match &r {
            Ok(x) => self.guard_say(th, "info", format!("Restored the project to {when} (snapshot {}){}. The state before the restore is kept as {}.{}", x.to, if x.unsaved.is_empty() { format!(" as {}", x.commit) } else { format!(", but the result could not be snapshotted ({})", x.unsaved) }, x.saved, if x.removed > 0 { format!(" Removed {} file{} added since.", x.removed, if x.removed == 1 { "" } else { "s" }) } else { String::new() } + &x.left_note())).await,
            Err(e) => self.guard_say(th, "error", format!("Not restored: {e}")).await,
        }
        r
    }
}

const STRAYED: &str = "its own .git is gone, and git takes it for a part of another folder";
/// `/restore` alone stops there: another folder's last turn is not what the person asks for then.
fn not_seen(at: &str, why: &str) -> String { format!("Not restored: whether a restore was cut in the middle in {at} cannot be seen now ({why}). No file was changed. Send /restore again in a moment, or /restore <turn> for the project before that turn.") }
/// Whether two paths name one folder, links and letter case aside.
fn same_folder(a: &str, b: &std::path::Path) -> bool { match (std::fs::canonicalize(a), b.canonicalize()) { (Ok(a), Ok(b)) => a == b, _ => false } }

// A snapshot comparison sees all writers, including KiCad local history restores.
/// Keep the loss warning and recovery option without attributing the write to a turn.
fn restore_detail(lines: &[String], changed: &[String], snapshot: &str, turn: u64) -> String {
    let mut why = Vec::new();
    if !lines.is_empty() { why.push(format!("A large part of the design is missing compared with the snapshot. {}.", lines.join(", "))) }
    if !changed.is_empty() { why.push(format!("Design files changed during the review. {}.", changed.iter().take(6).cloned().collect::<Vec<_>>().join(", "))) }
    format!("{} The comparison cannot identify who made the changes. Check for a KiCad restore or other edits before restoring snapshot {snapshot} from before turn {turn}. Restoring makes a new commit and keeps the current state in another commit.", why.join(" "))
}
async fn short_of(top: &str, r: &str) -> String { crate::files::git::run_ro(top, &["rev-parse", "--short", r]).await.answer().to_string() }
/// The boards and schematics a snapshot has that lost a mass of their items on disk since (or are gone).
pub async fn design_losses(top: &str, reference: &str) -> Vec<String> {
    use crate::files::git;
    let r = git::run_ro(top, &["ls-tree", "-r", "-z", "--name-only", reference]).await;
    let docs: Vec<String> = r.raw().split('\0').filter(|p| kc::is_document(p) && kc::is_design(p)).map(str::to_string).collect();
    let gd = git::own_git_dir(top).await.unwrap_or_default();
    let mut out = vec![];
    for d in docs {
        let Some(old) = git::show(&gd, &format!("{reference}:{d}")).await else { continue };
        let sch = d.ends_with(".kicad_sch");
        let before = sn::count_items(&String::from_utf8_lossy(&old), sch);
        let now = crate::plat::read_text(std::path::Path::new(top).join(&d)).ok();
        match now {
            None if before > 0 => out.push(format!("{d} was deleted")),
            Some(t) => { if let Some(l) = sn::mass_loss(&d, before, sn::count_items(&t, sch)) { out.push(l) } }
            None => {}
        }
    }
    out
}
/// The design files that differ on disk from a snapshot (repo-relative, added and removed ones too): what a review must not have changed.
pub async fn review_changes(top: &str, reference: &str) -> Vec<String> {
    let Ok(now) = sn::tree_now(top, "review").await else { return vec![] };
    let r = crate::files::git::run_ro(top, &["diff", "--name-only", "-z", "--no-renames", reference, &now, "--"]).await;
    r.raw().split('\0').filter(|p| !p.is_empty() && kc::is_design(p)).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_review_may_read_check_and_export_but_not_write() {
        for ty in ["kiapi.common.commands.GetItems", "kiapi.common.commands.GetOpenDocuments", "kiapi.common.commands.OpenDocument", "kiapi.common.commands.SetVisibleLayers", "kiapi.board.commands.RunChecks", "kiapi.common.commands.ExportGerbers"] { assert!(review_allows(ty), "{ty}") }
        for ty in ["kiapi.common.commands.DeleteItems", "kiapi.common.commands.CreateItems", "kiapi.common.commands.UpdateItems", "kiapi.common.commands.SaveDocument", "kiapi.common.commands.BeginCommit", "kiapi.common.commands.RunAction", "kiapi.board.commands.RefillZones", "kiapi.common.commands.SetNetClasses"] { assert!(!review_allows(ty), "{ty}") }
    }
    #[test] fn pinned_readonly_survives_change_wording_until_unlocked() {
        assert_eq!(review_decision(crate::agents::review_mode::PINNED, true, Some("audit and list what to fix")), (true, crate::agents::review_mode::PINNED));
        assert_eq!(review_decision(crate::agents::review_mode::PINNED, false, Some("ok go ahead and fix it")), (true, crate::agents::review_mode::PINNED));
        assert_eq!(review_decision(crate::agents::review_mode::PINNED, false, None), (true, crate::agents::review_mode::PINNED));
        assert_eq!(review_decision("0", false, Some("ok go ahead and fix it")), (false, ""));
        assert_eq!(review_decision("1", false, Some("ok go ahead and fix it")), (false, ""));
        assert!(!PINNED_REVIEW_NOTE.contains("go ahead"));
        assert!(REVIEW_NOTE.contains("go ahead"));
        assert!(!sn::review_refusal_for("board.kicad_pcb", true).contains("go ahead"));
        assert!(sn::review_refusal_for("board.kicad_pcb", false).contains("go ahead"));
    }
}
