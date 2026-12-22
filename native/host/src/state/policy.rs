//! The policy core: one lean copy of the fold and the decisions made on it. It advances inside the hub's `Transform::before_commit` (on the
//! writer, after the secret mask, in commit order), so it is always at the log's head and what a batch derives (quiet marks, message
//! metadata) joins that batch. The Ticker and `Auto.read` take the same short lock. `before_commit` does no IO and no await: it folds and decides.
//! Pure of the hub, so it is tested here.
use super::autosettle;
use super::json::gnat;
use super::summary;
use super::turnend;
use super::watchdog;
use crate::state::State;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{RwLock, RwLockWriteGuard};

/// Settings the lean copy keeps: what the policies read (autosettle, liveness, wakes, locks, launches, the star ledger, told/alert/summary
/// records) and nothing that grows with the log for its own sake (`stopped.<msg>`, `failed.<msg>`, token totals, uber op lines, session and
/// seen counts...). A policy that starts reading another family adds its prefix here.
const KEEP: &[&str] = &["settle.", "autosettle.", "launch.", "launched.", "thread.parent.", "bg.", "watch.", "order.wait.", "order.state.", "wake.", "wakes.", "lock.", "locks.",
    "secret.ask.", "liveness.", "star.nudge.", "restart.retry", "provider.resume.", "thread.config.hold.", "watchdog.", "alert.", "summary.", "notify.", "push.webhook", "told.", "project.dormant.",
    "order.enabled", "order.estimates", "focus.", "account.default.", "account.thread.", "account.limit.", "fallback.outage.", "peer.own.", "allowance.", "sidebar.pin.", "sidebar.visit.", "sidebar.fold.", "sidebar.folder.", "sidebar.keys.moved.", "sidebar.archived.", "sidebar.wait.", "sidebar.swept", "sidebar.group.", "sidebar.hide.", "sidebar.pagehost.", "sidebar.looked.", "sidebar.cut.", "sidebar.swarm.", "auth.wait.", "carry.wait.", "room.need.", "room.member.", "accounts.inventory", "fork.", "usage.", "effort.", "speed.", "buy."]; // fork.<id>: the source thread id, a thread screen's "back" button; the action dispatcher's facts (Fab.at / Fab.want, Accounts.named): tiny values, one account key per thread
// A thread screen must see its refusal gate's configuration even in the lean copy. Exact global keys keep their values;
// per-thread keys keep only presence, never the possibly large body. stopped./failed. remain outside this allowlist.
const GATE_EXACT: &[&str] = &["files.max.mb", "person.tz", "person.tz.device", "tz.machine", "think", "agent.thinking", "permissions.default"];
const GATE_PRESENCE: &[&str] = &["effort:", "wait.", "stop.", "fail.", "stopped.", "failed."]; // stopped./failed.<msg>: how a turn ended, for the reply stamps (one per stopped or failed turn, presence only)
pub fn gate_presence(k: &str) -> bool { GATE_PRESENCE.iter().any(|p| k.starts_with(p)) }
// `told.` is a ledger that grows with the log until the minute tick prunes it (Told.prune: 30 days, 2000 records, run by `Core::tick`): only
// its keys are kept (`lean_value`), the prune reads nothing else. A turn's input (launch.input.<t>, fallback.input.<t>: 10-20 KB each) is kept the
// same way, key only, for Input.prune (the minute tick removes those of threads at rest); a thread's riding mail (ride.) is never kept.
pub fn lean_keeps(k: &str) -> bool {
    if GATE_EXACT.contains(&k) || gate_presence(k) { return true }
    // the to-do panel reads the thread's list and whether it shows (small); the merge base (`todos.base.`) stays out
    if k.starts_with("todos.") && !k.starts_with("todos.base.") { return true }
    // The GPUI recent root and existing sidebar read only bounded navigation settings.
    // a home move (net/homemove.rs): the uberbot's row says where it is going, a moved chat is drawn from its new home,
    // reclaim epoch/record keep post-reclaim status live, and `machine.steps.hide.*` hides dismissed set-up lists in GPUI Settings → Machines.
    if ["home.moving", "home.at", "home.reclaim_epoch", "home.reclaim_record", "uber.uid", "alwayson.boat", "machine.stays_on"].contains(&k) || k.starts_with("machine.steps.hide.") { return true }
    // Settings, Machines says whether the bot may run builds and tools on each paired machine (net/machinespage.rs `tools_allowed`): the
    // person's answers and the gate. Without them the desktop said "allowed" whatever the answer, and offered no Allow.
    if k.starts_with("bot.tools.") { return true }
    if ["ui.theme", "sidebar.view", "sidebar.groups", "sidebar.attention", "sidebar.tabs", "sidebar.pane.shut", "sidebar.pane.size", "mail.on", "uber.bot", "order.enabled", "order.estimates", "import.v014.ack", "enterprise.policy", "enterprise.seat_tier"].contains(&k)
        || ["thread.tree.", "project.icon.", "project.color.", "project.pick.", "project.link.", "buy.", "order.quote.", "order.specs.", "order.pick.", "plan.once.", "review.ro.", "mail.private.owner.", "mail.push.", "account.thread."].iter().any(|p| k.starts_with(p)) { return true }
    // the Context panel's readings (present/tokstats.rs): one short string a thread, and the epoch that names the thread totals' key; a provider's day (`.dv.`, Settings › Accounts)
    if ["tok.epoch", "tok.recount"].contains(&k) || ["turn.last.", "turn.speed.", "turn.models.", "turn.live.", "turn.tier."].iter().any(|p| k.starts_with(p)) || (k.starts_with("tok.") && [".t.", ".td.", ".tr.", ".tm.", ".bl.", ".bm.", ".dv."].iter().any(|p| k.starts_with(&format!("tok{p}")) || k.contains(p))) { return true }
    // the Settings pages' values (present/settings.rs): short strings, one per control
    if ["web.enabled", "settle.idle.minutes", "settle.personal.minutes", "settle.done", "restart.continue", "thread.env", "agent.provider", "agent.model", "models.favorites", "telemetry.share", "telemetry.usage.asked", "telemetry.asked", "telemetry.usage.generation", "telemetry.choice.revision", "telemetry.reset", "telemetry.notice", "onboard.usage", "update.channel", "update.silent.app", "update.silent.providers", "update.silent.peers", "text.provider", "text.model", "kicad.path", "freecad.path", "kicad.ipc", "labs.kicad_code", "eda.backend", "tscircuit.path", "viewer.board3d", "viewer.mech", "plan.routing", "fallback.chain", "fallback.on", "fallback.add.provider", "fallback.add.model", "recall.bots", "browser.start"].contains(&k) || ["push.webhook.", "notify.", "tz.rule.", "eda.project."].iter().any(|p| k.starts_with(p)) { return true }
    // Settings, Voice (voice/page.rs, drawn by present/settings.rs from this copy): the engine, the model and the microphone, and the dictionary's
    // entries and learned fixes (a short line each, a removed one is gone, `blank_gone`). Without them every choice there looked unchosen (matrix S09).
    if k.starts_with("mouse.") { return true }
    if ["voice.engine", "voice.model", "voice.device"].contains(&k) || k.starts_with("voice.e.") || k.starts_with("voice.l.") { return true }
    // Settings, Rules and task board: the person's standing rules and the task board's items (a few, each at most a few KB; a removed one is gone, `blank_gone`)
    if k.starts_with("rule.") || k.starts_with("board.") { return true }
    // Settings, Threads and git, its Git section (present/settings.rs `git`): git.auto_push and git.off_branch, one on/off value each; without them both chips always looked Off (#1232)
    if k == "git.auto_push" || k == "git.off_branch" { return true }
    // the viewer's probe, one per board (present/viewer.rs `probe_action`: the tapped piece's info line, at most 2000 characters)
    if k.starts_with("probe:") { return true }
    // a project's remembered viewer layout (present/viewer.rs `memory_key`): opaque root-relative tiles, a few KB at most; every client's copy needs it to bring it back
    if k.starts_with("layout:") { return true }
    // a halt card's facts (agents/halt.rs), one per turn that ended out of memory or out of context: the thread view draws the card from it (a few KB at most)
    if k.starts_with("halt.") { return true }
    if k.starts_with("limits.") { return true } // master switch for hub-enforced budgets and limits (agents/budget.rs; on by default)
    if k.starts_with("task.budget.") { return true } // optional per-task / per-thread spend budget (agents/budget.rs; off by default)
    if k.starts_with("quota.stop.") { return true } // optional unattended usage-window stop threshold (agents/quota.rs; off by default)
    // Settings, Agents, Sandbox (present/settings.rs `sandbox`) and a thread's shield before its agent starts (present/thread.rs): the profile, the
    // network switch and the folder lists, global and per project (a word, or at most 32 short lines each). Without them the page showed Off whatever was set.
    if k.starts_with("sandbox.") { return true }
    // setup (present/onboard.rs): the step reached, the skipped and seen lists, done, and the last checks of this machine (a few KB, replaced each time)
    if k.starts_with("onboard.") || k == "freecad.path" { return true }
    // setup's "Where your uberbot lives" (present/onboard_alwayson.rs): the choice made and the other machine picked, a word and a short
    // record. Without them the step never read as done: Stay on this computer showed Chosen, and Done still listed it as "Not done."
    if k == "alwayson.choice" || k == "alwayson.other" { return true }
    k.starts_with("launch.input.") || k.starts_with("fallback.input.") || (!k.starts_with("ride.") && KEEP.iter().any(|p| k.starts_with(p)))
}
/// True iff `PolicyState` keeps the exact, untruncated value of `k` (not a `"1"` presence/stamp placeholder).
pub fn lean_keeps_full(k: &str) -> bool {
    lean_keeps(k)
        && !gate_presence(k)
        && !k.starts_with("launch.input.")
        && !k.starts_with("fallback.input.")
        && !k.starts_with("told.")
        && !k.starts_with("wait.")
}
/// True iff every key starting with `prefix` is kept in full by `PolicyState` (exact value, never placeholder).
pub fn lean_keeps_prefix_full(prefix: &str) -> bool {
    const FULL_PREFIXES: &[&str] = &[
        "board.",
        "rule.",
        "allowance.",
        "provider.resume.",
        "account.default.",
        "account.thread.",
        "account.limit.",
        "fallback.outage.",
        "peer.own.",
        "project.icon.",
        "project.color.",
        "project.pick.",
        "sidebar.group.",
        "sidebar.folder.",
        "notify.",
        "push.webhook.",
        "tz.rule.",
        "eda.project.",
        "bot.tools.",
        "voice.e.",
        "voice.l.",
        "focus.",
        "secret.ask.",
        "alert.",
        "summary.",
        "bg.",
        "watch.",
        "order.wait.",
        "order.state.",
        "wake.",
        "wakes.",
        "lock.",
        "locks.",
        "liveness.",
        "star.nudge.",
        "thread.config.hold.",
        "watchdog.",
        "project.dormant.",
        "buy.",
        "fork.",
        "usage.",
        "effort.",
        "speed.",
        "halt.",
        "limits.",
        "task.budget.",
        "quota.stop.",
        "sandbox.",
        "onboard.",
        "mouse.",
    ];
    FULL_PREFIXES.iter().any(|p| prefix.starts_with(p))
}
/// the value the lean copy keeps for a setting: a told record keeps a placeholder (its key carries the time), unless it is not one of ours
pub fn lean_value(k: &str, v: &str) -> String {
    if v.is_empty() { return String::new() } // an empty value removes the key, as for the full state
    // wait.<t>: the person's messages the agent has not read yet, a few ids apart by spaces; the thread view says "not read yet" under them (r05)
    if k.starts_with("wait.") && v.len() <= 2048 { return v.to_string() }
    if gate_presence(k) || k.starts_with("launch.input.") || k.starts_with("fallback.input.") { return "1".to_string() }
    match k.strip_prefix("told.") { Some(id) if turnend::told_stamp(id).is_some() => "1".to_string(), _ => v.to_string() }
}

#[derive(Clone, Copy)]
struct TickMemo { state_id: u64, tick_rev: u64, next_due_s: u64 }
#[derive(Clone, Copy)]
struct ToldMemo { state_id: u64, told_rev: u64, next_due_s: u64 }
#[derive(Default)]
struct TickMemos { tick: Option<TickMemo>, told: Option<ToldMemo> }

/// What `Core::derive` makes of a batch, in log order (see there)
pub struct Derived { pub core: Vec<Value>, pub end: Vec<Value>, pub marks: Vec<Value>, pub after: Vec<Value>, pub asks: Vec<(String, String)> }
pub struct Core { pub st: State, tick_memo: std::sync::Mutex<TickMemos> }
impl Core {
    pub fn new() -> Core { let mut st = State::new(); st.lean = true; Core { st, tick_memo: std::sync::Mutex::new(TickMemos::default()) } }
    pub fn from_state(st: State) -> Core { Core { st, tick_memo: std::sync::Mutex::new(TickMemos::default()) } }
    pub fn fold_line(&mut self, l: &str) { self.st.apply_line(l); }
    /// Shared derivation body operating on borrowed `(core, marks)` slices without cloning `core`, `end`, `marks`, or `live`.
    fn derive_parts(&mut self, events: &[Value], core: &[Value], marks: &[Value]) -> (Vec<Value>, Vec<Value>, Vec<(String, String)>) {
        let now = events.iter().map(|e| gnat(e, "at", 0)).max().unwrap_or(0);
        let live = watchdog::after(&self.st, now, events);
        let quiet = autosettle::quiet(&self.st, events);
        let reopen = autosettle::reopen(&self.st, events);
        let ended: Vec<String> = turnend::ended_threads(core).into_iter().map(String::from).collect();
        let ctx = turnend::told_ctx(&self.st, core, &ended);
        let seq_before = self.st.seq;
        let seq = seq_before + core.len() as u64; // Alert.seq(post): the changes applied after the step's own, a failed end's mark not among them
        let pre_running: Vec<(String, bool)> = ended.iter().map(|t| (t.clone(), turnend::was_running(&self.st, t))).collect();
        let pre_due: Vec<(String, bool)> = ended.iter().map(|t| (t.clone(), turnend::sum_due(&self.st, t, now))).collect();
        let mut meta = vec![];
        for e in core {
            let mut m = autosettle::metadata(&self.st, e); // against the state before each change (Auto.messages.metadata)
            m.extend(crate::state::visible::meta(&self.st, e)); // a turn that starts ends a restart's cut mark (the sidebar's "Cut by a restart")
            self.st.apply(e);
            for x in &m { self.st.apply(x); }
            meta.extend(m);
        }
        let end = turnend::ended_events_from(&self.st, &pre_running, &pre_due, seq, now, core);
        // the asks the step opens get their alert records (Alerts.asks, over the state after the changes so far), then every record that alerts is marked
        for x in end.iter().chain(marks).chain(&live) { self.st.apply(x); }
        let list_len = core.len() + end.len() + marks.len() + live.len();
        let asks = turnend::alert_asks_iter(&self.st, seq_before + list_len as u64, core.iter().chain(&end).chain(marks).chain(&live));
        let told = turnend::told_marks_iter(&ctx, core.iter().chain(&end).chain(marks).chain(&live).chain(&asks));
        for x in asks.iter().chain(&told).chain(&quiet).chain(&reopen) { self.st.apply(x); }
        let after = live.into_iter().chain(asks).chain(told).chain(quiet).chain(meta).chain(reopen).collect();
        // Sum.out: a thread whose end stamped its summary clock is asked for, over the state after the whole step
        let sum_asks = summary::asked(&end).into_iter().map(|id| { let input = summary::thread_input_of(&self.st, &id); (id, input) }).collect();
        (end, after, sum_asks)
    }
    /// fold a batch and return what the policies add to it. Judged against the state before the batch, as Hub.step does. The parts are in
    /// log order: `core` (the batch without a failed end's marks), `end` (the summary clock and alert record of a marked end), `marks` (that
    /// failed end's `failed.<msg>`, which writes after the alert), then `after`: liveness records, told marks, quiet marks, message metadata.
    pub fn derive(&mut self, events: &[Value]) -> Derived {
        let (core, marks) = turnend::split_fail_marks(events);
        let (end, after, asks) = self.derive_parts(events, &core, &marks);
        Derived { core, end, marks, after, asks }
    }
    /// In-place `derive` for owned commit batches: zero `Value` clones in the common (non-failed-end) path,
    /// and leaves `events` completely untouched until after all policy logic succeeds (panic-safe).
    pub fn derive_into(&mut self, events: &mut Vec<Value>) -> Vec<(String, String)> {
        if !turnend::has_failed_end(events) {
            let (end, after, asks) = self.derive_parts(events, events, &[]);
            events.extend(end);
            events.extend(after);
            return asks;
        }
        let (mut core, marks) = turnend::split_fail_marks(events);
        let (end, after, asks) = self.derive_parts(events, &core, &marks);
        core.extend(end);
        core.extend(marks);
        core.extend(after);
        *events = core;
        asks
    }
    /// Uncached reference tick implementation (used by tests to verify exact parity).
    #[cfg(test)]
    pub(crate) fn tick_uncached(&self, now_s: u64) -> Vec<Value> {
        let mut v = autosettle::changes(&self.st, now_s);
        v.extend(autosettle::tick_post(&self.st, now_s));
        v.extend(turnend::told_prune(&self.st, now_s));
        v.extend(turnend::input_prune(&self.st, now_s));
        v
    }
    pub fn tick(&self, now_s: u64) -> Vec<Value> {
        let (sid, tick_rev, told_rev) = (self.st.state_id.0, self.st.tick_rev, self.st.told_rev);
        let mut told_memo_due: Option<u64> = None;
        if let Ok(g) = self.tick_memo.lock() {
            if let Some(m) = g.tick {
                if m.state_id == sid && m.tick_rev == tick_rev && now_s < m.next_due_s {
                    return vec![];
                }
            }
            if let Some(tm) = g.told {
                if tm.state_id == sid && tm.told_rev == told_rev && now_s < tm.next_due_s {
                    told_memo_due = Some(tm.next_due_s);
                }
            }
        }
        let (mut v, mut next_due) = autosettle::tick_with_due(&self.st, now_s);
        let (told_ev, told_due) = match told_memo_due {
            Some(due) => (vec![], due),
            None => {
                let (ev, due) = turnend::told_prune_with_due(&self.st, now_s);
                if ev.is_empty() {
                    if let Ok(mut g) = self.tick_memo.lock() {
                        g.told = Some(ToldMemo { state_id: sid, told_rev, next_due_s: due });
                    }
                }
                (ev, due)
            }
        };
        v.extend(told_ev);
        next_due = next_due.min(told_due);
        v.extend(turnend::input_prune(&self.st, now_s));
        if v.is_empty() {
            if let Ok(mut g) = self.tick_memo.lock() {
                g.tick = Some(TickMemo { state_id: sid, tick_rev, next_due_s: next_due });
            }
        }
        v
    }
}

struct Inner {
    core: Core,
    /// while the log is being folded (at start, and again after a failed commit): the batches `before_commit` saw, with their first line
    booting: Option<Vec<(u64, Vec<Value>)>>,
}
/// The policies behind one short lock. `before_commit` is the writer's call; `tick` and `read` are the ticker's and the viewers'.
/// A read-write lock: the windows' views (`with_state`, the whole sidebar of every desktop and phone window) only read, so they draw side by
/// side and wait only for a commit, never for each other (Dec 2026: behind a mutex, four windows made each switch of Bub, a swarm or a thread
/// wait 0.7 to 2 s, as every agent's event moved every window to ask for its view again).
pub struct Policy { inner: RwLock<Inner>, poisoned: AtomicBool, passive: AtomicBool, no_outward: AtomicBool, enrich_rev: std::sync::atomic::AtomicU64 }
impl Policy {
    pub fn new() -> Policy { Policy { inner: RwLock::new(Inner { core: Core::new(), booting: Some(vec![]) }), poisoned: AtomicBool::new(false), passive: AtomicBool::new(std::env::var("BACKPLANE_PASSIVE").map_or(false, |v| v == "1")), no_outward: AtomicBool::new(false), enrich_rev: std::sync::atomic::AtomicU64::new(0) } }
    /// Lock-free revision counter for `view.enrich` caching (0 while booting, non-zero once booted and bumped on enrich-affecting events).
    pub fn enrich_rev(&self) -> u64 { self.enrich_rev.load(Ordering::Acquire) }
    /// Read-only presentation over the same committed state the policies use. The closure must do no IO.
    pub fn with_state<R>(&self, f: impl FnOnce(&State) -> R) -> Option<R> {
        let g = self.shared();
        if g.booting.is_some() { None } else { Some(f(&g.core.st)) }
    }
    /// The lock, even after a panic inside it: the copy may be half-folded then, so it is flagged and the host folds the log again
    /// (`take_poisoned`); until that finishes the policies decide nothing, and a later batch never panics on the poisoned lock.
    fn lock(&self) -> impl std::ops::DerefMut<Target = Inner> + '_ {
        prof_lock!("state.write", self.inner.write().unwrap_or_else(|p| {
            self.poisoned.store(true, Ordering::SeqCst);
            self.inner.clear_poison(); // the flag, not the lock, remembers it from here
            let mut g: RwLockWriteGuard<'_, Inner> = p.into_inner(); g.booting = Some(vec![]); g
        }))
    }
    /// The lock for reading (views, the ticker, a provider line): readers hold it together. Poisoned (a writer panicked), the write side
    /// flags it and starts the refold first, as `lock` does.
    fn shared(&self) -> impl std::ops::Deref<Target = Inner> + '_ {
        prof_lock!("state.read", match self.inner.read() { Ok(g) => g, Err(p) => { drop(p); drop(self.lock()); self.inner.read().unwrap_or_else(|p| p.into_inner()) } })
    }
    /// true once after the lock was found poisoned: the caller starts the fold of the log again
    /// The star nudge's count (STARN Star.accept) for one accepted human prompt (the caller's accepted-input boundary: turn.start, bots.say/post/tell from a
    /// client, not a retry, not agent mail): the events to commit WITH the prompt, and the targeted offer frame when this prompt made it the fifth (sent). The
    /// caller commits first, then pushes the frame to that connection only.
    pub fn star_prompt(&self, msg_id: &str, now_s: u64) -> (Vec<Value>, Option<Value>) {
        let g = self.lock();
        if g.booting.is_some() { return (vec![], None) }
        let raw = g.core.st.get(super::star::KEY, "");
        // a snoozed offer whose week is up comes out again at the person's next prompt
        if super::star::woke(&raw, now_s) { return (vec![], Some(super::star::frame(super::star::offer(&raw, now_s)))) }
        let ev = super::star::accept(&raw, msg_id, now_s);
        let sent = ev.first().and_then(|e| e["value"].as_str()).map_or(false, |v| v.contains("\"status\":\"sent\""));
        let offer = if sent { ev.first().and_then(|e| e["value"].as_str()).map(|v| super::star::frame(super::star::offer(v, now_s))) } else { None };
        (ev, offer)
    }
    /// star.offer: the offer while it is out and undecided (null otherwise, and while the log is folded)
    pub fn star_offer(&self, now_s: u64) -> Value {
        let g = self.shared();
        if g.booting.is_some() { Value::Null } else { super::star::offer(&g.core.st.get(super::star::KEY, ""), now_s) }
    }
    /// star.replay: the offer made again (Settings, Setup, Developer)
    pub fn star_replay(&self, now_s: u64) -> Vec<Value> { if self.lock().booting.is_some() { vec![] } else { super::star::replay(now_s) } }
    /// star.nudge {token, action}: the decision (opened / dismissed, terminal; later, a week's snooze), only for the offered token
    pub fn star_decide(&self, token: &str, action: &str, now_s: u64) -> Vec<Value> {
        let g = self.lock();
        if g.booting.is_some() { vec![] } else { super::star::decide(&g.core.st.get(super::star::KEY, ""), token, action, now_s) }
    }
    /// whether the log has been folded: until then the policies decide nothing (and a batch is only remembered)
    pub fn booted(&self) -> bool { self.shared().booting.is_none() }
    pub fn take_poisoned(&self) -> bool { self.poisoned.swap(false, Ordering::SeqCst) }
    /// The batch about to be written: the batch plus what the policies derive from it. While the log is being folded the batch is
    /// remembered (and returned as it came); `finish_boot` derives for it afterwards.
    pub fn before_commit(&self, first_seq: u64, events: Vec<Value>) -> Vec<Value> { self.before_commit_asks(first_seq, events).0 }
    /// `before_commit`, and the summaries to ask the text model for once the batch is written: (thread, the writer's input)
    pub fn before_commit_asks(&self, first_seq: u64, mut events: Vec<Value>) -> (Vec<Value>, Vec<(String, String)>) {
        let asks = self.before_commit_batch(first_seq, std::slice::from_mut(&mut events));
        (events, asks)
    }
    /// Process all commits in a writer batch under a single `state.write` lock acquisition.
    /// Preserves exact per-commit `first_seq` accounting, booting buffer replay, and `strip_marks` semantics.
    pub fn before_commit_batch(&self, first_seq: u64, commits: &mut [Vec<Value>]) -> Vec<(String, String)> {
        let mut g = self.lock();
        let mut seq = first_seq;
        let mut all_asks = Vec::new();
        let mut derived_any = false;
        for evs in commits.iter_mut() {
            if evs.is_empty() { continue }
            if let Some(buf) = g.booting.as_mut() {
                buf.push((seq, evs.clone()));
                turnend::strip_marks(evs);
                seq += evs.len() as u64;
                continue;
            }
            let asks = g.core.derive_into(evs);
            turnend::strip_marks(evs);
            derived_any = true;
            all_asks.extend(asks);
            seq += evs.len() as u64;
        }
        if derived_any {
            self.enrich_rev.store(g.core.st.enrich_rev.wrapping_add(1), Ordering::Release);
        }
        all_asks
    }
    /// Sum.got: the writer's answer for a thread (`kind` "thread") or project: the events to commit and, for a thread whose project is due, the
    /// project's summary to ask for next (project, input). Judged against the state now.
    pub fn summary_done(&self, kind: &str, id: &str, text: &str, now_s: u64) -> (Vec<Value>, Option<(String, String)>) {
        let mut g = self.lock();
        if g.booting.is_some() { return (vec![], None) }
        let (ev, next) = if kind == "project" { (summary::project_done(now_s, id, text), None) } else { summary::thread_done(&g.core.st, now_s, id, text) };
        for e in &ev { g.core.st.apply(e); }
        self.enrich_rev.store(g.core.st.enrich_rev.wrapping_add(1), Ordering::Release);
        (ev, next.map(|n| (n.project, n.input)))
    }
    /// A batch returned by `before_commit` could not be written. The copy now holds marks the log lacks: fold the log again. True when the
    /// caller must start that fold (`begin_resync` was needed).
    pub fn commit_failed(&self, first_seq: u64) -> bool {
        let mut g = self.lock();
        if let Some(buf) = g.booting.as_mut() { buf.retain(|(s, _)| *s < first_seq); return false } // the writer calls this once with the batch's base: nothing at or past it was written
        g.booting = Some(vec![]);
        self.enrich_rev.store(0, Ordering::Release);
        true
    }
    /// The 0.14 import wrote these lines (no transform saw them): they join the state the views read, and nothing is derived from them (they are history, not
    /// news). While the start's own fold runs they are kept for it like any batch.
    /// The lock is taken per 100 events, so a client's batch waits behind one slice, not the chunk. Answers the longest it held the lock (ms).
    pub fn fold_quiet(&self, first_seq: u64, events: Vec<Value>) -> u64 {
        { let mut g = self.lock(); if let Some(buf) = g.booting.as_mut() { buf.push((first_seq, events)); return 0 } }
        let mut most = 0;
        for slice in events.chunks(100) {
            let t = std::time::Instant::now(); let mut g = self.lock();
            if let Some(buf) = g.booting.as_mut() { buf.push((first_seq, slice.to_vec())); continue } // (a refold began meanwhile: it replays these)
            for e in slice { g.core.st.apply(e); }
            self.enrich_rev.store(g.core.st.enrich_rev.wrapping_add(1), Ordering::Release);
            drop(g); most = most.max(t.elapsed().as_millis() as u64);
        }
        most
    }
    /// The 0.14 import is about to write lines no transform sees: hold every batch from now on, as a start does, until `finish_boot` folds the
    /// log again (`host::refold_end`). False when a fold is already pending (its own `finish_boot` covers the import too).
    pub fn begin_refold(&self) -> bool { let mut g = self.lock(); if g.booting.is_some() { return false } g.booting = Some(vec![]); self.enrich_rev.store(0, Ordering::Release); true }
    /// The log through line `len` was folded into `core` (read AFTER the transform was registered): install it, replay the batches seen
    /// since past `len`, and return the events they derive (to be committed by the caller).
    pub fn finish_boot(&self, core: Core, len: u64, now_s: u64) -> Vec<Value> {
        let mut g = self.lock();
        g.core = core;
        let held = g.booting.take().unwrap_or_default();
        let mut derived = vec![];
        for (seq, evs) in held {
            if evs.is_empty() || seq + evs.len() as u64 - 1 <= len { continue } // already inside the folded log
            let d = g.core.derive(&evs);
            derived.extend(d.end); derived.extend(d.after); // the batch itself is already in the log, and so are its marks
        }
        // Hub.autosettle.upgrade (Hub.recover.v): once at start, after the log is folded; nothing at version 1. On a fresh home it sets the version.
        derived.extend(autosettle::upgrade(&g.core.st, now_s));
        self.enrich_rev.store(g.core.st.enrich_rev.wrapping_add(1), Ordering::Release);
        derived
    }
    /// Side-by-side mode (env `BACKPLANE_PASSIVE=1`, or set by the switchover): nothing the policies do on their own happens. The minute tick writes
    /// nothing, the boot commits nothing (no Auto.upgrade), no summary is asked for. What a person's own action derives in the same batch still does.
    pub fn passive(&self) -> bool { self.passive.load(Ordering::SeqCst) }
    pub fn set_passive(&self, on: bool) { self.passive.store(on, Ordering::SeqCst) }
    /// A copy of a real log (`BACKPLANE_COPY=1`, set by the host from `crate::copy::on()`): nothing that leaves the machine (the summary model call)
    pub fn set_no_outward(&self, on: bool) { self.no_outward.store(on, Ordering::SeqCst) }
    /// the summaries to ask the text model for: none while passive, and none on a copy of a real log (`BACKPLANE_COPY=1`: the call leaves the machine)
    pub fn summaries_to_ask(&self, asks: Vec<(String, String)>) -> Vec<(String, String)> { if self.passive() || self.no_outward.load(Ordering::SeqCst) { vec![] } else { asks } }
    pub fn tick(&self, now_s: u64) -> Vec<Value> {
        if self.passive() { return vec![] }
        let g = self.shared();
        if g.booting.is_some() { vec![] } else { g.core.tick(now_s) }
    }
    /// Watchdog.line for one provider line of a thread's agent: the events that move its liveness record (to be committed by the caller)
    pub fn line(&self, thread: &str, now_s: u64, o: &Value) -> Vec<Value> {
        let g = self.shared();
        if g.booting.is_some() { vec![] } else { watchdog::line(&g.core.st, now_s, thread, o) }
    }
    pub fn read(&self, thread: &str, now_s: u64) -> Vec<Value> {
        let g = self.shared();
        if g.booting.is_some() { vec![] } else { let mut v = autosettle::read(&g.core.st, thread, now_s); v.extend(crate::state::visible::look(&g.core.st, thread, now_s)); v.extend(crate::state::visible::visit(&g.core.st, thread, now_s)); v }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn msg(th: &str, id: &str, role: &str, at: u64) -> Value { json!({"$":"MessagePosted","thread":th,"msg":id,"role":role,"text":"hello","at":at}) }
    const P: &str = r#"{"$":"ProjectCreated","id":"p","title":"p","root":"/r","at":1}"#;
    const T: &str = r#"{"$":"ThreadCreated","id":"t1","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}"#;
    fn booted() -> Policy { let p = Policy::new(); let mut c = Core::new(); c.fold_line(P); c.fold_line(T); assert!(p.finish_boot(c, 2, 1000).iter().all(|e| e["key"] == "autosettle.version")); p }
    fn keys(evs: &[Value]) -> Vec<String> { evs.iter().filter_map(|e| e["key"].as_str().map(String::from)).collect() }

    #[test] fn lean_keeps_what_policies_read_and_drops_what_grows() {
        for k in ["sidebar.hide.L~t1", "sidebar.fold.k1", "todos.t1", "todos.visible.t1", "text.provider", "text.model", "kicad.path", "kicad.ipc", "fallback.chain", "fallback.on", "fallback.add.provider", "fallback.add.model", "autosettle.quiet.t1", "liveness.t1", "wake.w1", "lock.merge", "launch.t2", "alert.t1", "told.k1-1", "settle.done", "launch.input.t1", "fallback.input.t1", "order.enabled", "order.estimates", "recall.bots", "account.thread.t1.claude", "files.max.mb", "person.tz", "tz.machine", "think", "permissions.default", "effort:t1", "wait.t1", "stop.t1", "fail.t1", "speed.t1", "turn.tier.t1"] { assert!(lean_keeps(k), "{k}"); }
        for k in ["tz.rule.Europe/Helsinki", "tz.rule.Pacific/Auckland"] { assert!(lean_keeps(k), "{k}: the thread view reads the person's zone rule, without it every time stamp is dropped"); }
        for k in ["allowance.claude", "allowance.codex", "accounts.inventory"] { assert!(lean_keeps(k), "{k}: the composer's limits chip reads it"); }
        for k in ["rule.r1", "board.b1"] { assert!(lean_keeps(k), "{k}: Settings, Rules and task board lists it"); }
        for k in ["room.need.r1", "room.member.r1.thread:t1", "sidebar.swarm.settled.r1"] { assert!(lean_keeps(k), "{k}: a swarm's Needs you row and settle mark (present/swarm_need.rs, sidebar.rs)"); }
        assert!(lean_keeps("models.favorites"), "the thread view and data/1 picker read favorite models from it");
        for k in ["bot.tools.p1", "bot.tools.gate.v1"] { assert!(lean_keeps(k), "{k}: Settings, Machines draws the bot's tools row from it"); }
        assert!(lean_keeps("plan.routing"), "Settings › CAD draws the Plan before routing switch from it");
        assert!(lean_keeps("halt.t1.oom5-1"), "the thread view draws a halt card from it");
        assert!(lean_keeps("review.ro.t1"), "the thread view draws the review bar from it (#1305)");
        assert!(lean_keeps("limits.budgets"), "limits.budgets: master budgets/limits toggle");
        assert!(lean_keeps("sandbox.profile") && lean_keeps_full("sandbox.project.p1.rw") && lean_keeps_prefix_full("sandbox."), "Settings, Agents, Sandbox and the thread shield read the policy from it");
        for k in ["task.budget.default_usd", "task.budget.thread.t1", "task.budget.paused.t1"] { assert!(lean_keeps(k), "{k}: optional per-task budget setting and pause prompt"); }
        for k in ["quota.stop.five_hour_pct", "quota.stop.weekly_pct", "quota.stop.override.t1", "quota.stop.paused.t1"] { assert!(lean_keeps(k), "{k}: optional unattended usage-window stop setting and pause prompt"); }
        for k in ["focus.enabled", "focus.rhythm", "focus.solo_calendar"] { assert!(lean_keeps(k), "{k}: opt-in Executive Focus / Chief-of-Staff settings"); }
        for k in ["voice.engine", "voice.model", "voice.device", "voice.e.kicad", "voice.l.jason"] { assert!(lean_keeps(k), "{k}: Settings, Voice shows it"); }
        for k in ["tok.dv.2026-11-19|grok", "tok.1b.dv.2026-11-19|pi"] { assert!(lean_keeps(k), "{k}: Settings › Accounts says what a provider without a usage reading ran today (provider_usage.rs)"); }
        for k in ["tok.t.t1", "tok.1b.t.t1", "tok.1b.tm.t1", "turn.last.t1", "turn.speed.t1", "turn.models.t1", "turn.live.t1", "tok.epoch", "tok.recount"] { assert!(lean_keeps(k), "{k}"); }
        for k in ["onboard.step", "onboard.skipped", "onboard.seen", "onboard.done", "onboard.checks", "onboard.usage", "freecad.path"] { assert!(lean_keeps(k), "{k}: setup reads it, and without it every press forgets the last"); }
        for k in ["alwayson.choice", "alwayson.other", "alwayson.boat", "machine.stays_on", "uber.uid"] { assert!(lean_keeps(k), "{k}: setup/presence/home enrichment reads it from lean state"); }
        for k in ["enterprise.policy", "enterprise.seat_tier"] { assert!(lean_keeps(k), "{k}: presenters read enterprise policy and seat tier from lean state"); }
        for (pre, sample) in [
            ("account.limit.", "account.limit.claude"),
            ("fallback.outage.", "fallback.outage.claude"),
            ("peer.own.", "peer.own.p1"),
            ("project.icon.", "project.icon.p1"),
            ("project.color.", "project.color.p1"),
            ("project.pick.", "project.pick.p1"),
            ("sidebar.group.", "sidebar.group.name.g1"),
            ("sidebar.folder.", "sidebar.folder.name.f1"),
        ] {
            assert!(lean_keeps(sample), "{sample}: must be kept by lean policy state");
            assert!(lean_keeps_full(sample), "{sample}: must be kept in full (not placeholder)");
            assert!(lean_keeps_prefix_full(pre), "{pre}: prefix must be served in full from PolicyState without store.get_many");
        }
        for k in ["ride.t1", "tok.basis.t1", "uber.op.u.m.1", "todos.base.t1", "session.t1.claude"] { assert!(!lean_keeps(k), "{k}"); }
    }
    #[test] fn lean_thread_screen_gate_preserves_exact_values_and_only_thread_key_presence() {
        let mut core=Core::new();
        for (key,value) in [("files.max.mb","10"),("person.tz","America/New_York"),("person.tz.device","Etc/UTC"),("tz.machine","Etc/UTC"),("think","off"),("permissions.default","ask")] {
            assert!(core.st.apply(&json!({"$":"SettingSet","key":key,"value":value,"at":1})));
            assert_eq!(core.st.settings.get(key).map(String::as_str),Some(value));
            assert!(!lean_keeps(&format!("{key}.unrelated")),"global config key is exact: {key}");
        }
        let large="x".repeat(20_000);
        for key in ["effort:t1","wait.t1","stop.t1","fail.t1"] {
            assert!(core.st.apply(&json!({"$":"SettingSet","key":key,"value":large,"at":2})));
            assert_eq!(core.st.settings.get(key).map(String::as_str),Some("1"),"{key}");
            assert!(core.st.apply(&json!({"$":"SettingSet","key":key,"value":"","at":3})));
            assert!(!core.st.settings.contains_key(key),"cleared gate key must disappear: {key}");
        }
        assert!(core.st.apply(&json!({"$":"SettingSet","key":"wait.t1","value":"m1 m2","at":4})));
        assert_eq!(core.st.settings.get("wait.t1").map(String::as_str),Some("m1 m2"),"the ids of the messages not read yet are kept: the thread view marks them");
        for key in ["stopped.m1","failed.m1"] {
            core.st.apply(&json!({"$":"SettingSet","key":key,"value":large,"at":4}));
            assert_eq!(core.st.settings.get(key).map(String::as_str),Some("1"),"per-message end marks keep presence only (the reply stamps read them): {key}");
        }
        // The full digest fold's empty-value semantics have not changed.
        let mut full=State::new(); full.apply(&json!({"$":"SettingSet","key":"stop.t1","value":"","at":1}));
        assert_eq!(full.settings.get("stop.t1").map(String::as_str),Some(""));
    }
    #[test] fn passive_mode_ticks_nothing_and_asks_for_no_summary() {
        let p = booted();
        // a turn input of an idle thread: the minute tick prunes it unless passive
        p.before_commit(3, vec![json!({"$":"SettingSet","key":"launch.input.t1","value":"x","at":1100})]);
        let ev = p.tick(2_000_000_000);
        assert!(keys(&ev).contains(&"launch.input.t1".to_string()), "active: the tick prunes the input: {ev:?}");
        p.set_passive(true);
        assert!(p.tick(2_000_000_000).is_empty(), "passive: the same tick writes nothing");
        let ask = vec![("t1".to_string(), "input".to_string())];
        assert_eq!(p.summaries_to_ask(ask.clone()), vec![], "passive: no summary asked for");
        p.set_passive(false);
        assert_eq!(p.summaries_to_ask(ask.clone()), ask);
    }
    #[test] fn a_batch_gets_its_derived_events_in_the_same_batch() {
        let p = booted();
        let out = p.before_commit(3, vec![msg("t1", "a1", "assistant", 10)]);
        assert_eq!(out.len(), 4, "the message, then the policies' events");
        assert_eq!(out[0]["msg"], "a1");
        assert_eq!(keys(&out), vec!["liveness.t1".to_string(), "autosettle.quiet.t1".to_string(), "autosettle.output.t1".to_string()], "order: the batch, the liveness record, the quiet marks, then the metadata");
    }
    #[test] fn two_back_to_back_batches_derive_in_order_from_the_state_the_first_left() {
        let p = booted();
        let a = p.before_commit(3, vec![msg("t1", "a1", "assistant", 10)]);
        let b = p.before_commit(6, vec![msg("t1", "a2", "assistant", 11)]);
        assert_eq!(a.iter().find(|e| e["key"].as_str() == Some("autosettle.output.t1")).unwrap()["value"], "a1");
        assert_eq!(b.iter().find(|e| e["key"].as_str() == Some("autosettle.output.t1")).unwrap()["value"], "a2");
        // the second batch's quiet mark is judged against the first's (10 -> 11), so it is written; a repeat at 11 is not
        assert!(keys(&b).contains(&"autosettle.quiet.t1".to_string()));
        let c = p.before_commit(9, vec![msg("t1", "a3", "assistant", 11)]);
        assert!(!keys(&c).contains(&"autosettle.quiet.t1".to_string()));
    }
    #[test] fn batches_seen_while_booting_are_replayed_past_the_folded_log() {
        let p = Policy::new();
        // lines 1-2 are in the log the boot read (len 2); batches at 3 and 4 were transformed meanwhile, one of them already inside len
        assert_eq!(p.before_commit(2, vec![msg("t1", "inside", "assistant", 5)]).len(), 1, "returned as it came while booting");
        assert_eq!(p.before_commit(3, vec![msg("t1", "a1", "assistant", 10)]).len(), 1);
        assert!(p.tick(100).is_empty() && p.read("t1", 100).is_empty(), "nothing is decided while booting");
        let mut c = Core::new(); c.fold_line(P); c.fold_line(T);
        let derived = p.finish_boot(c, 2, 1000);
        assert_eq!(keys(&derived).into_iter().filter(|k| k != "autosettle.version").collect::<Vec<_>>(), vec!["liveness.t1".to_string(), "autosettle.quiet.t1".to_string(), "autosettle.output.t1".to_string()], "only the batch past line 2 derives");
        let again = p.before_commit(4, vec![msg("t1", "a2", "assistant", 45)]); // (a message a precision past the first: its liveness record moves again)
        assert_eq!(again.len(), 4, "after boot the batch carries its own events");
    }
    #[test] fn a_failed_commit_asks_for_a_resync_and_buffers_until_it_is_done() {
        let p = booted();
        let _ = p.before_commit(3, vec![msg("t1", "a1", "assistant", 10)]);
        assert!(p.commit_failed(3), "the copy holds marks the log lacks: fold again");
        assert_eq!(p.before_commit(3, vec![msg("t1", "a2", "assistant", 12)]).len(), 1, "buffered while resyncing");
        assert!(!p.commit_failed(3), "a failed batch seen while resyncing just leaves the buffer");
        let mut c = Core::new(); c.fold_line(P); c.fold_line(T);
        assert!(p.finish_boot(c, 2, 1000).iter().all(|e| e["key"] == "autosettle.version"), "the failed batch is gone from the buffer");
    }
    #[test] fn a_failed_batch_with_several_buffered_commits_forgets_all_of_them() {
        // the writer's batch held three commits (seq 3, 4, 5) and calls commit_failed once with its base, 3; an earlier commit (2) was written
        let p = Policy::new();
        for (s, id) in [(2u64, "w"), (3, "x"), (4, "y"), (5, "z")] { let _ = p.before_commit(s, vec![msg("t1", id, "assistant", 10 + s)]); }
        assert!(!p.commit_failed(3), "still booting: just forget");
        let mut c = Core::new(); c.fold_line(P); c.fold_line(T);
        let derived = p.finish_boot(c, 1, 1000);
        let outs: Vec<&str> = derived.iter().filter(|e| e["key"].as_str() == Some("autosettle.output.t1")).map(|e| e["value"].as_str().unwrap()).collect();
        assert_eq!(outs, vec!["w"], "only the commit before the failed base is replayed; x, y, z were never written");
    }
    #[test] fn a_turns_end_writes_the_clock_the_alert_and_the_told_mark_before_the_quiet_marks() {
        let p = Policy::new(); let mut c = Core::new();
        for l in [P, T, r#"{"$":"MessagePosted","thread":"t1","msg":"mu1","role":"user","text":"do it","at":5}"#,
                  r#"{"$":"MessagePosted","thread":"t1","msg":"ma1","role":"assistant","text":"Done.\nmore","at":6}"#, r#"{"$":"TurnChanged","thread":"t1","state":"running","at":7}"#] { c.fold_line(l); }
        assert!(p.finish_boot(c, 5, 1000).iter().all(|e| e["key"] == "autosettle.version"));
        let end = json!({"$":"TurnChanged","thread":"t1","state":"completed","_end":true,"at":100});
        let out = p.before_commit(6, vec![end, json!({"$":"UsageSet","thread":"t1","used":1,"window":2,"at":100})]);
        let ks = keys(&out);
        assert_eq!(ks[0..3].to_vec(), vec!["summary.at.t1".to_string(), "alert.t1".to_string(), "told.k100-5-3".to_string()], "the clock, the alert record, then its mark numbered by its place (3)");
        let alert = out.iter().find(|e| e["key"] == "alert.t1").unwrap()["value"].as_str().unwrap().to_string();
        assert_eq!(alert, "done\tturn-t1\tmu1\t100.7\t", "kind, key, the person's message it settled, <now>.<changes applied after the step: 5 + 2>");
        let told = out.iter().find(|e| e["key"].as_str().map_or(false, |k| k.starts_with("told."))).unwrap()["value"].as_str().unwrap().to_string();
        assert_eq!(told, r#"{"key":"turn-t1","text":"T: Done.","channel":"alert","bot":"","at":100}"#);
        // the same person message does not alert twice: the memory holds it
        let again = p.before_commit(10, vec![json!({"$":"TurnChanged","thread":"t1","state":"completed","_end":true,"at":200})]);
        assert!(!keys(&again).contains(&"alert.t1".to_string()));
    }
    // E2 #14: the reply and the turn's end in one batch: the told mark quotes that reply, not the one before it
    #[test] fn a_reply_that_lands_with_the_turns_end_is_the_one_told() {
        let p = Policy::new(); let mut c = Core::new();
        for l in [P, T, r#"{"$":"MessagePosted","thread":"t1","msg":"mu1","role":"user","text":"do it","at":5}"#,
                  r#"{"$":"MessagePosted","thread":"t1","msg":"ma1","role":"assistant","text":"Old reply.","at":6}"#,
                  r#"{"$":"MessagePosted","thread":"t1","msg":"mu2","role":"user","text":"again","at":7}"#, r#"{"$":"TurnChanged","thread":"t1","state":"running","at":8}"#] { c.fold_line(l); }
        assert!(p.finish_boot(c, 6, 1000).iter().all(|e| e["key"] == "autosettle.version"));
        let out = p.before_commit(7, vec![json!({"$":"MessagePosted","thread":"t1","msg":"ma2","role":"assistant","text":"one0 one1","at":100}), json!({"$":"TurnChanged","thread":"t1","state":"completed","_end":true,"at":100})]);
        let told = out.iter().find(|e| e["key"].as_str().map_or(false, |k| k.starts_with("told."))).unwrap()["value"].as_str().unwrap().to_string();
        assert!(told.contains("one0 one1") && !told.contains("Old reply"), "{told}");
    }
    fn ended_world() -> Policy {
        let p = Policy::new(); let mut c = Core::new();
        for l in [P, T, r#"{"$":"MessagePosted","thread":"t1","msg":"mu1","role":"user","text":"do it","at":5}"#,
                  r#"{"$":"MessagePosted","thread":"t1","msg":"ma1","role":"assistant","text":"Done.","at":6}"#, r#"{"$":"TurnChanged","thread":"t1","state":"running","at":7}"#] { c.fold_line(l); }
        assert!(p.finish_boot(c, 5, 1000).iter().all(|e| e["key"] == "autosettle.version")); p
    }
    #[test] fn a_stop_and_a_spawn_failure_write_no_clock_and_no_alert() {
        // does not run Ended.out for Retire.turn.f (Stop) or Hub.spawned.fail: their TurnChanged carries no end marker
        let p = ended_world();
        let stop = p.before_commit(6, vec![json!({"$":"TurnChanged","thread":"t1","state":"interrupted","at":100}), json!({"$":"SettingSet","key":"stopped.mu1","value":"1","at":100})]);
        assert!(!keys(&stop).iter().any(|k| k.starts_with("summary.at.") || k.starts_with("alert.") || k.starts_with("told.")), "{:?}", keys(&stop));
        let p = ended_world();
        let spawn = p.before_commit(6, vec![json!({"$":"ActivityLogged","thread":"t1","act":"g1","tone":"error","kind":"spawn","summary":"no cli","at":100}), json!({"$":"TurnChanged","thread":"t1","state":"failed","at":100}), json!({"$":"SettingSet","key":"failed.mu1","value":"1","at":100})]);
        assert!(!keys(&spawn).iter().any(|k| k.starts_with("summary.at.") || k.starts_with("alert.") || k.starts_with("told.")), "{:?}", keys(&spawn));
    }
    #[test] fn a_failed_end_has_order_stamp_and_told_index_and_loses_its_marker() {
        let p = ended_world();
        let out = p.before_commit(6, vec![json!({"$":"ActivityLogged","thread":"t1","act":"g1","tone":"error","kind":"agent","summary":"boom","at":100}),
            json!({"$":"TurnChanged","thread":"t1","state":"failed","_end":true,"at":100}), json!({"$":"SettingSet","key":"failed.mu1","value":"1","at":100})]);
        let ks = keys(&out);
        assert_eq!(ks[0..4].to_vec(), vec!["summary.at.t1".to_string(), "alert.t1".to_string(), "failed.mu1".to_string(), "liveness.t1".to_string()], "the batch, the clock, the alert, THEN the failed mark (Stamp.fail.mark), then liveness");
        assert!(out.iter().all(|e| e.get("_end").is_none()), "the marker is not written");
        let alert = out.iter().find(|e| e["key"] == "alert.t1").unwrap()["value"].as_str().unwrap().to_string();
        assert_eq!(alert, "fail\tturn-t1\tmu1\t100.7\t", "stamp: 5 + the 2 events of the end, the mark not counted");
        let told = out.iter().find(|e| e["key"].as_str().map_or(false, |k| k.starts_with("told."))).unwrap();
        assert_eq!(told["key"], "told.k100-5-3", "the alert sits at index 3 of [act, turn, summary.at, alert]... as the list marks");
    }
    #[test] fn a_poisoned_lock_does_not_panic_the_next_batch_and_asks_for_a_resync() {
        let p = std::sync::Arc::new(booted());
        let q = p.clone();
        let _ = std::thread::spawn(move || { let _g = q.inner.write().unwrap(); panic!("a panic inside the policy"); }).join();
        let out = p.before_commit(3, vec![json!({"$":"TurnChanged","thread":"t1","state":"completed","_end":true,"at":9})]);
        assert_eq!(out.len(), 1, "the batch goes through as it came, with no records and no marker");
        assert!(out[0].get("_end").is_none(), "the marker is stripped even then");
        assert!(p.take_poisoned(), "the host is told to fold the log again"); assert!(!p.take_poisoned());
        assert!(p.tick(10).is_empty(), "nothing is decided until the fold is done");
    }
    #[test] fn the_legacy_upgrade_runs_once_at_start_after_the_fold() {
        // a home below version 1 with a launched thread and its launch mail: finish_boot returns Auto.upgrade's events; at version 1 it returns none
        let p = Policy::new(); let mut c = Core::new();
        for l in [P, T, r#"{"$":"ThreadLaunched","id":"t1","by":"boss","report":true,"at":2}"#,
                  r#"{"$":"MailPosted","id":"t:t1:lr-1","conv":"c","from":"thread:t1","to":"thread:boss","kind":"launch","ref":"","want":"","head":"","size":0,"at":9}"#] { c.fold_line(l); }
        let up = p.finish_boot(c, 4, 5000);
        assert!(up.iter().any(|e| e["key"] == "autosettle.delivery.t1\tthread:boss" && e["value"] == "9"), "{:?}", keys(&up));
        assert_eq!(up.iter().filter(|e| e["key"] == "autosettle.version").count(), 1, "the version is set once");
        let p2 = Policy::new(); let mut c2 = Core::new();
        for l in [P, T, r#"{"$":"SettingSet","key":"autosettle.version","value":"1","at":2}"#] { c2.fold_line(l); }
        assert!(p2.finish_boot(c2, 3, 5000).is_empty(), "nothing at version 1");
        let p3 = Policy::new(); let c3 = Core::new();
        assert_eq!(keys(&p3.finish_boot(c3, 0, 5000)), vec!["autosettle.version".to_string()], "a fresh home gets the version, as Auto.upgrade does on an empty state");
    }
    #[test] fn the_fifth_human_prompt_commits_with_a_sent_ledger_and_offers_once() {
        let p = booted();
        let apply = |p: &Policy, evs: &[Value]| { for e in evs { let _ = p.before_commit(99, vec![e.clone()]); } };
        for i in 1..=4 { let (ev, offer) = p.star_prompt(&format!("m{i}"), 10 + i); assert_eq!(ev.len(), 1); assert!(offer.is_none()); apply(&p, &ev); }
        let (ev, offer) = p.star_prompt("m5", 20);
        assert!(ev[0]["value"].as_str().unwrap().contains(r#""status":"sent""#));
        assert_eq!(p.star_offer(30), Value::Null, "not before the ledger commits");
        assert_eq!(offer.unwrap(), json!({"t":"star","offer":{"token":"m5","text":"Like Backplane? Give us a star on GitHub!","url":"https://github.com/BackplaneWorks/Backplane","label":"Star on GitHub","repo":"BackplaneWorks/Backplane","why":super::super::star::WHY}}), "the targeted frame");
        apply(&p, &ev);
        assert_eq!(p.star_offer(30)["token"], "m5", "a reconnecting client asks and gets the same offer");
        assert_eq!(p.star_prompt("m6", 21), (vec![], None), "after the offer nothing more is counted or offered");
        let done = p.star_decide("m5", "open", 22); assert!(done[0]["value"].as_str().unwrap().contains("opened"));
        assert!(p.star_decide("stale", "open", 22).is_empty());
        apply(&p, &done); assert_eq!(p.star_offer(30), Value::Null, "decided: no client shows it again");
    }
    #[test] fn tick_memo_exact_parity_across_settle_wake_told_and_mutations() {
        let mut c = Core::new();
        c.fold_line(P);
        // 1. Worker thread that settles at t = 1000 + 900 = 1900 (default 15m idle)
        c.fold_line(r#"{"$":"ThreadCreated","id":"run1","project":"p","title":"W","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1000}"#);
        c.fold_line(r#"{"$":"TurnChanged","thread":"run1","state":"completed","at":1000}"#);
        // 2. Work wake created at 1100 whose target work is gone -> expires at 1100 + 900 = 2000
        c.fold_line(r#"{"$":"ThreadCreated","id":"t_sub","project":"p","title":"Sub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1000}"#);
        c.fold_line(r#"{"$":"WakeSet","id":"w1","by":"t_sub","kind":"work","target":"gone-work","created":1100,"at":1100}"#);
        // 3. Told record stamped at 1000 -> expires at 1000 + TOLD_KEEP_S + 1
        c.fold_line(r#"{"$":"SettingSet","key":"told.k1000-1","value":"1","at":1000}"#);

        // Before 1900: idle ticks hit memo and match uncached
        for now in [1200, 1500, 1895, 1899] {
            assert_eq!(c.tick(now), c.tick_uncached(now), "now={now}");
            assert!(c.tick(now).is_empty(), "nothing due at now={now}");
        }
        // At 1900: run1 settles!
        let ev1900 = c.tick(1900);
        assert_eq!(ev1900, c.tick_uncached(1900));
        assert!(ev1900.iter().any(|e| e["$"] == "ThreadSettled" && e["id"] == "run1"), "{ev1900:?}");
        for e in &ev1900 { c.st.apply(e); }

        // Between 1901 and 1999: idle again, memoized until wake deadline 2000
        for now in [1905, 1950, 1999] {
            assert_eq!(c.tick(now), c.tick_uncached(now), "now={now}");
            assert!(c.tick(now).is_empty(), "nothing due at now={now}");
        }
        // At 2000: work wake w1 expires!
        let ev2000 = c.tick(2000);
        assert_eq!(ev2000, c.tick_uncached(2000));
        assert!(ev2000.iter().any(|e| e["$"] == "WakeDropped" && e["id"] == "w1"), "{ev2000:?}");
        for e in &ev2000 { c.st.apply(e); }

        // Between 2001 and told expiry: idle again
        let told_exp = 1000 + turnend::TOLD_KEEP_S;
        for now in [2005, told_exp - 1, told_exp] {
            assert_eq!(c.tick(now), c.tick_uncached(now), "now={now}");
            assert!(c.tick(now).is_empty(), "nothing due at now={now}");
        }
        // At told_exp + 1: told record prunes!
        let ev_told = c.tick(told_exp + 1);
        assert_eq!(ev_told, c.tick_uncached(told_exp + 1));
        assert!(ev_told.iter().any(|e| e["key"] == "told.k1000-1"), "{ev_told:?}");
        for e in &ev_told { c.st.apply(e); }

        // State mutation invalidates memo immediately (e.g. launch.input.t_sub added)
        assert!(c.tick(told_exp + 10).is_empty());
        c.fold_line(r#"{"$":"SettingSet","key":"launch.input.t_sub","value":"x","at":3000000}"#);
        let ev_in = c.tick(told_exp + 15);
        assert_eq!(ev_in, c.tick_uncached(told_exp + 15));
        assert!(ev_in.iter().any(|e| e["key"] == "launch.input.t_sub"), "{ev_in:?}");
    }
    #[test] fn tick_11k_threads_1k_told_bench() {
        let mut c = Core::new();
        c.fold_line(P);
        let base_t: u64 = 1_780_000_000;
        for i in 0..11_000u64 {
            let id = format!("t-{i:05}");
            c.st.apply(&json!({"$":"ThreadCreated","id":id,"project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_t - 10_000}));
            if i < 10_950 {
                c.st.apply(&json!({"$":"ThreadSettled","id":id,"manual":false,"at":base_t - 5_000}));
            } else {
                c.st.apply(&json!({"$":"TurnChanged","thread":id,"state":"completed","at":base_t}));
            }
        }
        for i in 0..1_000u64 {
            let k = format!("told.k{}-{i}", base_t - 1000 + i);
            c.st.apply(&json!({"$":"SettingSet","key":k,"value":"1","at":base_t - 1000 + i}));
        }
        let now = base_t + 10;
        // Parity
        assert_eq!(c.tick(now), c.tick_uncached(now));
        assert!(c.tick(now).is_empty());

        let iters = 50usize;
        let t_old = std::time::Instant::now();
        for i in 0..iters {
            std::hint::black_box(c.tick_uncached(now + (i as u64) * 5));
        }
        let old_us = t_old.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t_new = std::time::Instant::now();
        for i in 0..iters {
            std::hint::black_box(c.tick(now + (i as u64) * 5));
        }
        let new_us = t_new.elapsed().as_secs_f64() * 1e6 / iters as f64;

        eprintln!(
            "PERF_POLICY_TICK_11K (11k threads, 1k told.*): uncached={old_us:.1}us -> memoized={new_us:.3}us ({:.1}x)",
            old_us / new_us.max(0.001)
        );
    }
    #[test] fn before_commit_batch_matches_per_commit_for_normal_failed_and_booting() {
        let seed = |p: &Policy| {
            let mut c = Core::new();
            c.fold_line(P);
            c.fold_line(r#"{"$":"ThreadCreated","id":"t1","project":"p","title":"Alpha","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":10}"#);
            c.fold_line(r#"{"$":"ThreadCreated","id":"t2","project":"p","title":"Beta","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":11}"#);
            c.fold_line(r#"{"$":"MessagePosted","thread":"t1","msg":"u1","role":"user","text":"hello","at":12}"#);
            c.fold_line(r#"{"$":"TurnChanged","thread":"t1","state":"running","at":13}"#);
            c.fold_line(r#"{"$":"MessagePosted","thread":"t2","msg":"u2","role":"user","text":"world","at":14}"#);
            c.fold_line(r#"{"$":"TurnChanged","thread":"t2","state":"running","at":15}"#);
            let _ = p.finish_boot(c, 7, 15);
        };
        let commits_src = vec![
            vec![
                json!({"$":"MessagePosted","thread":"t1","msg":"a1","role":"assistant","text":"done!","at":20}),
                json!({"$":"TurnChanged","thread":"t1","state":"completed","_end":true,"at":21}),
            ],
            vec![], // empty commit in the middle must be skipped without shifting seq
            vec![
                json!({"$":"AskOpened","thread":"t2","ask":"k1","tool":"shell","detail":"run ls","at":22}),
            ],
            vec![
                json!({"$":"SettingSet","key":"failed.u2","value":"1","at":23}),
                json!({"$":"TurnChanged","thread":"t2","state":"failed","_end":true,"at":23}),
            ],
        ];
        let p_single = Policy::new();
        seed(&p_single);
        let mut single_out = Vec::new();
        let mut single_asks = Vec::new();
        let mut seq = 8u64;
        for c in &commits_src {
            if c.is_empty() {
                single_out.push(vec![]);
                continue;
            }
            let (out, asks) = p_single.before_commit_asks(seq, c.clone());
            seq += out.len() as u64;
            single_out.push(out);
            single_asks.extend(asks);
        }

        let p_batch = Policy::new();
        seed(&p_batch);
        let mut batch_out = commits_src.clone();
        let batch_asks = p_batch.before_commit_batch(8, &mut batch_out);

        assert_eq!(batch_out, single_out, "before_commit_batch output must match per-commit before_commit_asks");
        assert_eq!(batch_asks, single_asks, "before_commit_batch summary asks must match");
        assert_eq!(p_batch.with_state(|s| s.seq), p_single.with_state(|s| s.seq), "final policy state seq must match");
        assert_eq!(p_batch.with_state(|s| s.settings.clone()), p_single.with_state(|s| s.settings.clone()), "final policy settings must match");

        // Booting mode: batches buffered with exact advancing first_seq and `_end` stripped
        let p_boot_single = Policy::new();
        let mut b_seq = 1u64;
        let mut bs_out = Vec::new();
        for c in &commits_src {
            if c.is_empty() { bs_out.push(vec![]); continue; }
            let out = p_boot_single.before_commit(b_seq, c.clone());
            b_seq += out.len() as u64;
            bs_out.push(out);
        }
        let p_boot_batch = Policy::new();
        let mut bb_out = commits_src.clone();
        let _ = p_boot_batch.before_commit_batch(1, &mut bb_out);
        assert_eq!(bb_out, bs_out, "booting before_commit_batch output must match");
        let d_single = p_boot_single.finish_boot(Core::new(), 0, 30);
        let d_batch = p_boot_batch.finish_boot(Core::new(), 0, 30);
        assert_eq!(d_batch, d_single, "booting replay derived events must match");
    }
    #[test] #[ignore] fn bench_before_commit_batch_vs_per_commit() {
        let make_policy = || {
            let p = Policy::new();
            let mut c = Core::new();
            c.fold_line(P);
            for i in 0..16 {
                c.st.apply(&json!({"$":"ThreadCreated","id":format!("t{i}"),"project":"p","title":format!("T{i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":10}));
                c.st.apply(&json!({"$":"TurnChanged","thread":format!("t{i}"),"state":"running","at":11}));
            }
            let _ = p.finish_boot(c, 33, 12);
            p
        };
        let mk_batch = |round: u64| -> Vec<Vec<Value>> {
            (0..8u64).map(|i| vec![
                json!({"$":"MessagePosted","thread":format!("t{i}"),"msg":format!("m-{round}-{i}"),"role":"assistant","text":"a ".repeat(200),"at":100 + round * 10 + i}),
            ]).collect()
        };
        let iters = 200u64;
        let p1 = make_policy();
        let t0 = std::time::Instant::now();
        for r in 0..iters {
            let batch = mk_batch(r);
            for c in batch {
                let kept = c.clone();
                let _ = std::hint::black_box(p1.before_commit(100 + r * 8, c));
                std::hint::black_box(kept);
            }
        }
        let per_commit_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let p2 = make_policy();
        let t1 = std::time::Instant::now();
        for r in 0..iters {
            let mut batch = mk_batch(r);
            std::hint::black_box(p2.before_commit_batch(100 + r * 8, &mut batch));
            std::hint::black_box(batch);
        }
        let batched_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!(
            "BENCH_COMMIT_BATCH (8 commits/batch, 1 state.write vs 8): per_commit+clone={per_commit_us:.1}us -> batched={batched_us:.1}us ({:.2}x)",
            per_commit_us / batched_us.max(0.001)
        );
    }
    #[test]
    fn shared_tick_matches_uncached_with_ownership_and_multiple_wakes() {
        let mut c = Core::new();
        c.fold_line(P);
        c.fold_line(T);
        for e in [
            json!({"$":"ThreadCreated","id":"child","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
            json!({"$":"TurnChanged","thread":"t1","state":"completed","at":5}),
            json!({"$":"SettingSet","key":"settle.personal.minutes","value":"1"}),
            json!({"$":"TaskDelegated","task":"k","parent":"t1","child":"child","depth":1}),
            json!({"$":"ThreadSettled","id":"child","manual":false,"at":9}),
            json!({"$":"TurnQueued","thread":"child","msg":"handoff:x","text":"x"}),
            json!({"$":"TaskStateSet","task":"k","state":"done","summary":"done"}),
            json!({"$":"TaskDelivered","task":"k"}),
            json!({"$":"QueueTaken","thread":"child"}),
            json!({"$":"ThreadSettled","id":"t1","manual":false,"at":10}),
            json!({"$":"WorkSet","thread":"t1","kind":"bg","rows":"job\trunning"}),
            json!({"$":"PendingChanged","thread":"child","count":1}),
            json!({"$":"SettingSet","key":"order.wait.child","value":"1"}),
            json!({"$":"SettingSet","key":"project.dormant.p","value":"on"}),
        ] {
            assert!(c.st.apply(&e), "{e}");
            for now in [64, 65, 1000] {
                assert_eq!(c.tick(now), c.tick_uncached(now), "{e}");
            }
        }
    }

    #[test] #[ignore] fn bench_core_tick_prod_scale() {
        let mut c = Core::new();
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.version","value":"1","at":1}));
        for i in 0..12_000usize {
            let id = format!("t{i:05}");
            let proj = format!("p{:02}", i % 100);
            c.st.apply(&json!({"$":"ThreadCreated","id":id,"project":proj,"title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":100}));
            c.st.apply(&json!({"$":"TurnChanged","thread":id,"state":"completed","at":105}));
            if i < 11_500 {
                c.st.apply(&json!({"$":"ThreadSettled","id":id,"manual":false,"at":200}));
            }
        }
        for i in 0..2_000usize {
            let tid = format!("tk{i:04}");
            let p = format!("t{:05}", i % 100);
            let c_id = format!("t{:05}", 100 + i);
            c.st.apply(&json!({"$":"TaskDelegated","task":tid,"parent":p,"child":c_id,"depth":1,"at":110}));
            c.st.apply(&json!({"$":"TaskStateSet","task":tid,"state":"done","summary":"ok","at":120}));
            c.st.apply(&json!({"$":"TaskDelivered","task":tid,"at":121}));
        }
        for i in 0..160_000usize {
            c.st.settings.insert(format!("tok.1b.t.x{i:06}"), "1/2/3/4/5/6".into());
        }

        assert_eq!(c.st.tasks.len(), 2_000);
        assert_eq!(c.st.ext.delivered.len(), 2_000);
        assert!(c.tick(500).is_empty());
        let iters = 40;
        let mut tick = std::time::Duration::ZERO;
        let mut post = std::time::Duration::ZERO;
        for i in 0..iters {
            c.st.apply(&json!({"$":"SettingSet","key":"liveness.t00001","value":i.to_string(),"at":501}));
            let start = std::time::Instant::now();
            assert!(std::hint::black_box(c.tick(560)).is_empty());
            tick += start.elapsed();
            let start = std::time::Instant::now();
            assert!(std::hint::black_box(autosettle::tick_post(&c.st, 560)).is_empty());
            post += start.elapsed();
        }
        eprintln!("12k threads, 160k settings, 2k tasks, mean over {iters}: tick {:?}, post {:?}", tick / iters, post / iters);
    }

    #[test]
    fn tick_rev_and_told_rev_memo_parity_and_isolation() {
        let mut c = Core::new();
        c.fold_line(P);
        c.fold_line(T);
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.version","value":"1","at":1}));
        c.st.apply(&json!({"$":"SettingSet","key":"settle.personal.minutes","value":"10","at":1}));
        c.st.apply(&json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"hi","at":100}));
        c.st.apply(&json!({"$":"MessagePosted","thread":"t1","msg":"a1","role":"assistant","text":"ok","at":101}));
        c.st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"completed","at":102}));
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.read.t1","value":"a1","at":102}));
        c.st.apply(&json!({"$":"SettingSet","key":"told.k1000-1","value":"1","at":1000}));
        // Prime both TickMemo and ToldMemo (t1 due at 102+600=702).
        assert!(c.tick(500).is_empty());
        let trev0 = c.st.tick_rev;
        let told_rev0 = c.st.told_rev;

        // Non-tick settings and events must NOT bump tick_rev or told_rev.
        for e in [
            json!({"$":"SettingSet","key":"liveness.t1","value":"{\"at\":501}","at":501}),
            json!({"$":"SettingSet","key":"tok.1b.t.t1","value":"1/2/3/4/5/6","at":501}),
            json!({"$":"SettingSet","key":"sidebar.visit.t1","value":"501","at":501}),
            json!({"$":"SettingSet","key":"summary.at.t1","value":"501","at":501}),
            json!({"$":"SettingSet","key":"alert.t1","value":"{\"kind\":\"done\"}","at":501}),
            json!({"$":"ThreadRenamed","id":"t1","title":"New","at":502}),
            json!({"$":"ThreadOrdered","id":"t1","section":"active","key":"a0","at":502}),
            json!({"$":"ModesSet","id":"t1","model":"m","runtime":"auto","interaction":"","at":502}),
        ] {
            assert!(c.st.apply(&e), "{e}");
            assert_eq!(c.st.tick_rev, trev0, "non-tick event bumped tick_rev: {e}");
            assert_eq!(c.st.told_rev, told_rev0, "non-tick event bumped told_rev: {e}");
            assert_eq!(c.tick(600), c.tick_uncached(600), "{e}");
        }
        // Deadline still fires at exact second 702 despite memo.
        let ev702 = c.tick(702);
        assert_eq!(ev702, c.tick_uncached(702));
        assert!(ev702.iter().any(|e| e["$"] == "ThreadSettled" && e["id"] == "t1"), "{ev702:?}");

        // Tick-relevant non-told event bumps tick_rev but NOT told_rev; ToldMemo still fires at exact expiry.
        c.st.apply(&json!({"$":"ThreadSettled","id":"t1","manual":false,"at":702}));
        assert_ne!(c.st.tick_rev, trev0);
        assert_eq!(c.st.told_rev, told_rev0);
        let told_exp = 1000 + turnend::TOLD_KEEP_S;
        assert!(c.tick(told_exp).is_empty());
        assert_eq!(c.tick(told_exp), c.tick_uncached(told_exp));
        let ev_told = c.tick(told_exp + 1);
        assert_eq!(ev_told, c.tick_uncached(told_exp + 1));
        assert!(ev_told.iter().any(|e| e["key"] == "told.k1000-1"), "{ev_told:?}");

        // Adding a told.* setting bumps both tick_rev and told_rev.
        let tr = c.st.tick_rev;
        let tlr = c.st.told_rev;
        c.st.apply(&json!({"$":"SettingSet","key":"told.k2000-1","value":"1","at":2000}));
        assert_ne!(c.st.tick_rev, tr);
        assert_ne!(c.st.told_rev, tlr);
    }

    #[test]
    fn autosettle_fast_path_parity_worker_personal_unread_report_and_trim() {
        let mut c = Core::new();
        c.fold_line(P);
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.version","value":"1","at":1}));
        c.st.apply(&json!({"$":"SettingSet","key":"settle.idle.minutes","value":"10","at":1}));
        for id in ["p_read", "p_unread", "run-w1", "run-cold", "w_launched", "w_secret", "w_parent"] {
            c.st.apply(&json!({"$":"ThreadCreated","id":id,"project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":10}));
            c.st.apply(&json!({"$":"MessagePosted","thread":id,"msg":format!("u-{id}"),"role":"user","text":"work","at":20}));
            c.st.apply(&json!({"$":"MessagePosted","thread":id,"msg":format!("a-{id}"),"role":"assistant","text":"done","at":25}));
            c.st.apply(&json!({"$":"TurnChanged","thread":id,"state":"completed","at":30}));
        }
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.read.p_read","value":"a-p_read","at":31}));
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.audience.run-w1","value":"worker","at":31}));
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.audience.run-cold","value":"worker","at":31}));
        c.st.apply(&json!({"$":"ThreadLaunched","id":"w_launched","by":"p_read","report":true,"at":15}));
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.read.w_launched","value":"a-w_launched","at":31}));
        c.st.apply(&json!({"$":"SettingSet","key":"thread.parent.w_parent","value":"p_read","at":15}));
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.read.w_parent","value":"a-w_parent","at":31}));
        c.st.apply(&json!({"$":"SettingSet","key":"secret.ask.s1","value":"{\"thread\":\"w_secret\"}","at":25}));
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.read.w_secret","value":"a-w_secret","at":31}));
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.quiet.w_parent","value":"100","at":100}));

        // Check parity across all combinations of settle.done and settle.personal.minutes.
        for (done, pmin) in [("off", "0"), ("on", "0"), ("off", "5"), ("on", "5")] {
            c.st.apply(&json!({"$":"SettingSet","key":"settle.done","value":done,"at":35}));
            c.st.apply(&json!({"$":"SettingSet","key":"settle.personal.minutes","value":pmin,"at":35}));
            for now in [300, 330, 629, 630, 699, 700, 1000] {
                assert_eq!(c.tick(now), c.tick_uncached(now), "done={done} pmin={pmin} now={now}");
            }
        }
        // Verify report receipt unblocks w_launched.
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.report.w_launched","value":"35","at":35}));
        assert_eq!(c.tick(1000), c.tick_uncached(1000));
        assert!(c.tick(1000).iter().any(|e| e["id"] == "w_launched"));
        // Verify trim_cold_run_settings keeps PebbleIndex in sync and preserves parity.
        c.st.trim_cold_run_settings(&["run-cold".into()].into_iter().collect());
        assert_eq!(c.tick(1000), c.tick_uncached(1000));
        c.st.rebuild_pebble_index();
        assert_eq!(c.tick(1000), c.tick_uncached(1000));
    }

    #[test] #[ignore] fn bench_core_tick_active_candidates() {
        let mut c = Core::new();
        c.st.apply(&json!({"$":"SettingSet","key":"autosettle.version","value":"1","at":1}));
        for i in 0..12_000usize {
            let id = format!("t{i:05}");
            let proj = format!("p{:02}", i % 100);
            c.st.apply(&json!({"$":"ThreadCreated","id":id,"project":proj,"title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":100}));
            c.st.apply(&json!({"$":"TurnChanged","thread":id,"state":"completed","at":105}));
            // 8,500 active completed unsettled candidates (matching real checkpoint shape), 3,500 settled.
            if i >= 8_500 {
                c.st.apply(&json!({"$":"ThreadSettled","id":id,"manual":false,"at":200}));
            }
        }
        for i in 0..550usize {
            let tid = format!("tk{i:04}");
            let p = format!("t{:05}", i % 100);
            let c_id = format!("t{:05}", 100 + i);
            c.st.apply(&json!({"$":"TaskDelegated","task":tid,"parent":p,"child":c_id,"depth":1,"at":110}));
            c.st.apply(&json!({"$":"TaskStateSet","task":tid,"state":"done","summary":"ok","at":120}));
            c.st.apply(&json!({"$":"TaskDelivered","task":tid,"at":121}));
        }
        for i in 0..2_000usize {
            c.st.apply(&json!({"$":"SettingSet","key":format!("told.k1000-{i}"),"value":"1","at":1000}));
        }
        for i in 0..160_000usize {
            c.st.settings.insert(format!("tok.1b.t.x{i:06}"), "1/2/3/4/5/6".into());
        }
        c.st.rebuild_pebble_index();
        assert!(c.tick(500).is_empty());
        let iters = 40u32;
        let mut miss = std::time::Duration::ZERO;
        let mut hit = std::time::Duration::ZERO;
        for i in 0..iters {
            // Non-tick setting churn (liveness.*): hits TickMemo.
            c.st.apply(&json!({"$":"SettingSet","key":"liveness.t00001","value":i.to_string(),"at":501}));
            let t = std::time::Instant::now();
            assert!(std::hint::black_box(c.tick(560)).is_empty());
            hit += t.elapsed();
            // Tick-relevant churn (autosettle.quiet.*): full tick miss (with ToldMemo hit).
            c.st.apply(&json!({"$":"SettingSet","key":"autosettle.quiet.t00001","value":(501 + i).to_string(),"at":501}));
            let t = std::time::Instant::now();
            assert!(std::hint::black_box(c.tick(560)).is_empty());
            miss += t.elapsed();
        }
        eprintln!(
            "12k threads (8.5k active completed), 160k settings, 550 tasks, 2k told, mean over {iters}: memo_hit={:?}, tick_miss={:?}",
            hit / iters, miss / iters
        );
    }
}

#[cfg(all(test, feature = "memory-bench", target_os = "linux"))]
impl Policy {
    pub(crate) fn census(&self, meter: &crate::memory_meter::Run) {
        let mut g = self.lock();
        let st = &mut g.core.st;
        eprintln!("STATE lean={} ids={}", st.lean, st.entries.values().map(Vec::len).sum::<usize>());
        st.entries = Default::default();
        meter.sample("without_entries");
        st.threads = Default::default();
        meter.sample("without_threads");
        st.ext.sum = Default::default();
        meter.sample("without_sum");
        st.pebble = Default::default();
        meter.sample("without_pebble");
        *st = State::new();
        meter.sample("without_policy");
    }
}
