//! The policy core: one lean copy of the fold and the decisions made on it. It advances inside the hub's `Transform::before_commit` (on the
//! writer, after the secret mask, in commit order), so it is always at the log's head and what a batch derives (quiet marks, message
//! metadata) joins that batch. The Ticker and `Auto.read` take the same short lock. `before_commit` does no IO and no await: it folds and decides.
//! Pure of the hub, so it is tested here.
use super::autosettle;
use super::json::gnat;
use super::summary;
use super::turnend;
use super::watchdog;
use crate::lockorder::{held, Lock};
use crate::state::State;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{RwLock, RwLockWriteGuard};

/// Settings the lean copy keeps: what the policies read (autosettle, liveness, wakes, locks, launches, the star ledger, told/alert/summary
/// records) and nothing that grows with the log for its own sake (`stopped.<msg>`, `failed.<msg>`, token totals, uber op lines, session and
/// seen counts...). A policy that starts reading another family adds its prefix here.
const KEEP: &[&str] = &["settle.", "autosettle.", "launch.", "launched.", "thread.parent.", "bg.", "watch.", "order.wait.", "order.state.", "wake.", "wakes.", "lock.", "locks.",
    "secret.ask.", "liveness.", "star.nudge.", "restart.retry", "provider.resume.", "thread.config.hold.", "watchdog.", "alert.", "summary.", "notify.", "push.webhook", "told.", "project.dormant.",
    "order.enabled", "order.estimates", "focus.", "account.default.", "account.thread.", "account.chosen.", "account.limit.", "fallback.outage.", "peer.own.", "allowance.", "sidebar.pin.", "sidebar.visit.", "sidebar.fold.", "sidebar.folder.", "sidebar.keys.moved.", "sidebar.archived.", "sidebar.wait.", "sidebar.swept", "sidebar.group.", "sidebar.hide.", "sidebar.pagehost.", "sidebar.looked.", "sidebar.unread.", "sidebar.cut.", "sidebar.swarm.", "auth.wait.", "carry.wait.", "room.need.", "room.member.", "accounts.inventory", "fork.", "usage.", "effort.", "speed.", "buy."]; // fork.<id>: the source thread id, a thread screen's "back" button; the action dispatcher's facts (Fab.at / Fab.want, Accounts.named): tiny values, one account key per thread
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
    // The desktop question card reads the selected indices until the ask closes.
    if k.starts_with("ask.sel.") { return true }
    // the to-do panel reads the thread's list and whether it shows (small); the merge base (`todos.base.`) stays out
    if k.starts_with("todos.") && !k.starts_with("todos.base.") { return true }
    // The GPUI recent root and existing sidebar read only bounded navigation settings.
    // a home move (net/homemove.rs): the uberbot's row says where it is going, a moved chat is drawn from its new home,
    // reclaim epoch/record keep post-reclaim status live, and `machine.steps.hide.*` hides dismissed set-up lists in GPUI Settings → Machines.
    if ["home.moving", "home.at", "home.reclaim_epoch", "home.reclaim_record", "uber.uid", "alwayson.boat", "machine.stays_on"].contains(&k) || k.starts_with("machine.steps.hide.") { return true }
    // Settings, Machines says whether the bot may run builds and tools on each paired machine (net/machinespage.rs `tools_allowed`): the
    // person's answers and the gate. Without them the desktop said "allowed" whatever the answer, and offered no Allow.
    if k.starts_with("bot.tools.") { return true }
    if ["ui.theme", "privacy.streamer", "sidebar.view", "sidebar.groups", "sidebar.attention", "sidebar.tabs", "sidebar.pane.shut", "sidebar.pane.size", "mail.on", "uber.bot", "order.enabled", "order.estimates", "import.v014.ack", "enterprise.policy", "enterprise.seat_tier"].contains(&k)
        || ["thread.tree.", "project.icon.", "project.color.", "project.pick.", "project.link.", "buy.", "order.quote.", "order.specs.", "order.pick.", "plan.once.", "review.ro.", "mail.private.owner.", "mail.push.", "account.thread."].iter().any(|p| k.starts_with(p)) { return true }
    // the Context panel's readings (present/tokstats.rs): one short string a thread, and the epoch that names the thread totals' key; a provider's day (`.dv.`, Settings › Accounts)
    if ["tok.epoch", "tok.recount"].contains(&k) || ["turn.last.", "turn.speed.", "turn.models.", "turn.live.", "turn.tier.", "suggest."].iter().any(|p| k.starts_with(p)) || (k.starts_with("tok.") && [".t.", ".td.", ".tr.", ".tm.", ".bl.", ".bm.", ".dv."].iter().any(|p| k.starts_with(&format!("tok{p}")) || k.contains(p))) { return true }
    // the Settings pages' values (present/settings.rs): short strings, one per control
    if ["web.enabled", "settle.idle.minutes", "settle.personal.minutes", "settle.done", "restart.continue", "thread.env", "agent.provider", "agent.model", "models.favorites", "telemetry.share", "telemetry.usage.asked", "telemetry.asked", "telemetry.usage.generation", "telemetry.choice.revision", "telemetry.reset", "telemetry.notice", "onboard.usage", "update.channel", "update.silent.app", "update.silent.providers", "update.silent.peers", "text.provider", "text.model", "kicad.path", "freecad.path", "solidcraft.path", "kicad.ipc", "kicad.engine", "labs.kicad_code", "eda.backend", "tscircuit.path", "viewer.board3d", "viewer.mech", "plan.routing", "fallback.chain", "fallback.on", "fallback.add.provider", "fallback.add.model", "recall.bots", "browser.start"].contains(&k) || ["push.webhook.", "notify.", "tz.rule.", "eda.project."].iter().any(|p| k.starts_with(p)) { return true }
    // Settings, Voice (voice/page.rs, drawn by present/settings.rs from this copy): the engine, the model and the microphone, and the dictionary's
    // entries and learned fixes (a short line each, a removed one is gone, `blank_gone`). Without them every choice there looked unchosen (matrix S09).
    // a move whose answer is out (net/threadmove.rs), one short line a thread: its menu offers to cancel it
    if k.starts_with("thread.moving.") { return true }
    if k.starts_with("mouse.") { return true }
    if ["voice.engine", "voice.model", "voice.device"].contains(&k) || k.starts_with("voice.e.") || k.starts_with("voice.l.") { return true }
    // The page's other switches and choices (voice/always.rs, eot.rs, cmds.rs): a word, a number or a line the person typed. Each by its name, never `voice.` as a whole: a key or a record
    // that grows must not come in with them. Without them the page said Always on is Off while the microphone was open, and its switch could only turn it on again.
    if ["voice.auto_send", "voice.always", "voice.always.words", "voice.always.ms", "voice.always.speaker", "voice.always.pause.call", "voice.always.pause.lock", "voice.always.pause.away", "voice.always.target", "voice.always.ignore",
        "voice.eot", "voice.eot.jev", "voice.eot.model", "voice.eot.threshold", "voice.eot.learned",
        "voice.cmd.send", "voice.cmd.scratch", "voice.cmd.newline", "voice.cmd.cancel", "voice.cmd.auto"].contains(&k) { return true }
    // Three more choices of one word each (present/settings.rs, agents/quota.rs, present/design_mode.rs): the tray icon, the subagents' effort, what opens a design. Without them
    // the pages said On, Inherit and Auto whatever was chosen, and the tray's switch could not put it back on.
    if ["tray.enabled", "task.effort.default", "viewer.designMode", "agent.suggest"].contains(&k) { return true }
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
    // which of the person's messages a bot's message answers (present/replyref.rs), one short line a closed loop: the thread view draws the quote from it
    if k.starts_with(crate::present::replyref::PREFIX) { return true }
    if k.starts_with("limits.") { return true } // master switch for hub-enforced budgets and limits (agents/budget.rs; on by default)
    if k.starts_with("task.budget.") { return true } // optional per-task / per-thread spend budget (agents/budget.rs; off by default)
    if k.starts_with("quota.stop.") { return true } // optional unattended usage-window stop threshold (agents/quota.rs; off by default)
    // Settings, Agents, Sandbox (present/settings.rs `sandbox`) and a thread's shield before its agent starts (present/thread.rs): the profile, the
    // network switch and the folder lists, global and per project (a word, or at most 32 short lines each). Without them the page showed Off whatever was set.
    if k.starts_with("sandbox.") { return true }
    // pcbparts, Code Mode, and whether a project's agents add tool servers and scripted skills without asking: a word each. The card of a settings
    // proposal compares them with what it was made against (settings/registry.rs `now`): dropped here, it would say they had changed
    if k == "mcp.pcbparts" || k == "harness.code_run" || k.starts_with("mcp.agents.") || k.starts_with("skills.agents.") { return true }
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
        "account.chosen.",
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
        "launched.",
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
struct TickMemos { auto: Option<TickMemo>, told: Option<ToldMemo> }

/// What `Core::derive` makes of a batch, in log order (see there)
pub struct Derived { pub end: Vec<Value>, pub after: Vec<Value> }
pub struct Core { pub st: State, tick_memo: std::sync::Mutex<TickMemos> }
impl Core {
    pub fn new() -> Core { let mut st = State::new(); st.lean = true; Core { st, tick_memo: std::sync::Mutex::new(TickMemos::default()) } }
    pub fn from_state(st: State) -> Core { Core { st, tick_memo: std::sync::Mutex::new(TickMemos::default()) } }
    /// The log's line `at` (from 0). `State::seq` is the log's count, so a line that is no event, or a quarantined one, counts as well: a message is found
    /// again by it (session/resend.rs). Every fold of a log comes through here, whole or from a checkpoint on, and they all give the same.
    pub fn fold_line(&mut self, at: usize, l: &str) { self.st.seq = at as u64; self.st.apply_line(l); self.st.seq = at as u64 + 1; }
    /// The next line of a log that is made up in a test.
    #[cfg(test)] pub fn fold_next(&mut self, l: &str) { self.fold_line(self.st.seq as usize, l) }
    /// The open settings proposals a batch makes out of date, closed in that same batch with their threads' counts (settings/proposal.rs `invalidate`): here,
    /// where every write passes, so no writer of a setting can leave one open against a value that is gone. Judged against the state before the batch.
    fn stale_proposals(&self, core: &[Value], now: u64) -> Vec<Value> {
        use crate::settings::proposal as p;
        let open: Vec<(&str, &str)> = self.st.ask_data.iter().filter(|a| a.3 == p::TOOL).map(|a| (a.0.as_str(), a.5.as_str())).collect();
        if open.is_empty() { return vec![] }
        let root = |id: &str| self.st.projects.get(id).filter(|p| !p.removed).map(|p| p.root.clone());
        let mut out = p::invalidate(core, &open, &root, now);
        if out.is_empty() { return out }
        // the threads' other asks, less what this batch closes itself, plus what it opens
        let asks: Vec<(String, String)> = self.st.ask_data.iter().map(|a| (a.0.clone(), a.1.clone())).filter(|(id, _)| !core.iter().any(|e| e["$"] == "AskClosed" && e["id"] == id.as_str()))
            .chain(core.iter().filter(|e| e["$"] == "AskOpened").map(|e| (super::json::gstr(e, "id", "").to_string(), super::json::gstr(e, "thread", "").to_string()))).collect();
        let pending = p::pending_after(&asks, &out, now);
        out.extend(pending); out
    }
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
        let stale = self.stale_proposals(core, now);
        let mut meta = vec![];
        for (i, e) in core.iter().enumerate() {
            self.st.seq = seq_before + i as u64; // its own line: what the changes before it add stands after the whole step in the log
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
        for x in asks.iter().chain(&told).chain(&quiet).chain(&reopen).chain(&stale) { self.st.apply(x); }
        let after = live.into_iter().chain(asks).chain(told).chain(quiet).chain(meta).chain(reopen).chain(stale).collect();
        // Sum.out: a thread whose end stamped its summary clock is asked for, over the state after the whole step
        let sum_asks = summary::asked(&end).into_iter().map(|id| { let input = summary::thread_input_of(&self.st, &id); (id, input) }).collect();
        (end, after, sum_asks)
    }
    /// fold a batch and return what the policies add to it. Judged against the state before the batch, as Hub.step does. The parts are in
    /// log order: `core` (the batch without a failed end's marks), `end` (the summary clock and alert record of a marked end), `marks` (that
    /// failed end's `failed.<msg>`, which writes after the alert), then `after`: liveness records, told marks, quiet marks, message metadata.
    pub fn derive(&mut self, events: &[Value]) -> Derived {
        let (core, marks) = turnend::split_fail_marks(events);
        let (end, after, _asks) = self.derive_parts(events, &core, &marks);
        Derived { end, after }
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
    pub fn tick(&self, now_s: u64) -> Vec<Value> {
        let (sid, tick_rev, told_rev) = (self.st.state_id.0, self.st.tick_rev, self.st.told_rev);
        let (mut auto_hit, mut told_hit) = (false, false);
        if let Ok(g) = self.tick_memo.lock() {
            if let Some(m) = g.auto {
                if m.state_id == sid && m.tick_rev == tick_rev && now_s < m.next_due_s {
                    auto_hit = true;
                }
            }
            if let Some(tm) = g.told {
                if tm.state_id == sid && tm.told_rev == told_rev && now_s < tm.next_due_s {
                    told_hit = true;
                }
            }
        }
        if auto_hit && told_hit {
            return vec![];
        }
        let (auto_ev, input_ev) = if auto_hit {
            (Vec::new(), Vec::new())
        } else {
            let (ae, auto_due) = autosettle::tick_with_due(&self.st, now_s);
            let ie = turnend::input_prune(&self.st, now_s);
            if ae.is_empty() && ie.is_empty() {
                if let Ok(mut g) = self.tick_memo.lock() {
                    g.auto = Some(TickMemo { state_id: sid, tick_rev, next_due_s: auto_due });
                }
            }
            (ae, ie)
        };
        let told_ev = if told_hit {
            Vec::new()
        } else {
            let (te, told_due) = turnend::told_prune_with_due(&self.st, now_s);
            if te.is_empty() {
                if let Ok(mut g) = self.tick_memo.lock() {
                    g.told = Some(ToldMemo { state_id: sid, told_rev, next_due_s: told_due });
                }
            }
            te
        };
        if auto_ev.is_empty() && told_ev.is_empty() && input_ev.is_empty() {
            return Vec::new();
        }
        let mut v = auto_ev;
        v.extend(told_ev);
        v.extend(input_ev);
        v
    }
}

struct Inner {
    core: Core,
    /// while the log is being folded (at start, and again after a failed commit): the batches `before_commit` saw, with their first line
    booting: Option<Vec<(u64, Vec<Value>)>>,
}
fn event_invalidates_line_fresh(e: &Value) -> bool {
    match super::json::gstr(e, "$", "") {
        "SettingSet" => {
            let k = super::json::gstr(e, "key", "");
            if k.starts_with("liveness.") {
                let v = super::json::gstr(e, "value", "");
                if v.is_empty() { return true }
                let l = super::liveness::read(v);
                l.nudged > 0 || l.last == 0
            } else {
                k == "locks.lease.minutes"
                    || k.starts_with("launch.")
                    || k.starts_with("bg.")
                    || k.starts_with("watch.")
                    || k.starts_with("order.wait.")
                    || k.starts_with("thread.config.hold.")
                    || k.starts_with("provider.resume.")
            }
        }
        "TaskDelegated" | "TaskStateSet" | "TurnChanged" | "AskOpened" | "AskClosed" | "LockChanged" => true,
        _ => false,
    }
}

/// The policies behind one short lock. `before_commit` is the writer's call; `tick` and `read` are the ticker's and the viewers'.
/// A read-write lock: the windows' views (`with_state`, the whole sidebar of every desktop and phone window) only read, so they draw side by
/// side and wait only for a commit, never for each other (Dec 2026: behind a mutex, four windows made each switch of Bub, a swarm or a thread
/// wait 0.7 to 2 s, as every agent's event moved every window to ask for its view again).
pub struct Policy {
    inner: RwLock<Inner>,
    poisoned: AtomicBool,
    booted: AtomicBool,
    passive: AtomicBool,
    no_outward: AtomicBool,
    enrich_rev: std::sync::atomic::AtomicU64,
    bots_meta_rev: std::sync::atomic::AtomicU64,
    sidebar_rev: std::sync::atomic::AtomicU64,
    jump_rev: std::sync::atomic::AtomicU64,
    state_rev: std::sync::atomic::AtomicU64,
    join_rev: std::sync::atomic::AtomicU64,
    proj_usage_rev: std::sync::atomic::AtomicU64,
    line_gen: std::sync::atomic::AtomicU64,
    line_fresh: std::sync::Mutex<std::collections::HashMap<String, (u64, u64)>>,
}
impl Policy {
    pub fn new() -> Policy {
        Policy {
            inner: RwLock::new(Inner { core: Core::new(), booting: Some(vec![]) }),
            poisoned: AtomicBool::new(false),
            booted: AtomicBool::new(false),
            passive: AtomicBool::new(std::env::var("BACKPLANE_PASSIVE").map_or(false, |v| v == "1")),
            no_outward: AtomicBool::new(false),
            enrich_rev: std::sync::atomic::AtomicU64::new(0),
            bots_meta_rev: std::sync::atomic::AtomicU64::new(0),
            sidebar_rev: std::sync::atomic::AtomicU64::new(0),
            jump_rev: std::sync::atomic::AtomicU64::new(0),
            state_rev: std::sync::atomic::AtomicU64::new(0),
            join_rev: std::sync::atomic::AtomicU64::new(0),
            proj_usage_rev: std::sync::atomic::AtomicU64::new(0),
            line_gen: std::sync::atomic::AtomicU64::new(1),
            line_fresh: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }
    fn bump_line_gen(&self) { self.line_gen.fetch_add(1, Ordering::Release); }
    fn sync_revs(&self, st: &State) {
        self.sidebar_rev.store(st.sidebar_rev, Ordering::Release);
        self.jump_rev.store(st.jump_rev, Ordering::Release);
        self.state_rev.store(st.rev, Ordering::Release);
        self.join_rev.store(st.join_rev, Ordering::Release);
        self.proj_usage_rev.store(st.proj_usage_rev, Ordering::Release);
        self.enrich_rev.store(st.enrich_rev.wrapping_add(1), Ordering::Release);
        self.bots_meta_rev.store(st.bots_meta_rev.wrapping_add(1), Ordering::Release);
    }
    fn clear_revs(&self) {
        self.enrich_rev.store(0, Ordering::Release);
        self.bots_meta_rev.store(0, Ordering::Release);
        self.sidebar_rev.store(0, Ordering::Release);
        self.jump_rev.store(0, Ordering::Release);
        self.state_rev.store(0, Ordering::Release);
        self.join_rev.store(0, Ordering::Release);
        self.proj_usage_rev.store(0, Ordering::Release);
    }
    /// Lock-free revision counter for `view.enrich` caching (0 while booting, non-zero once booted and bumped on enrich-affecting events).
    pub fn enrich_rev(&self) -> u64 { self.enrich_rev.load(Ordering::Acquire) }
    /// Tightly-scoped lock-free revision counter for `bots::api::view_meta` (0 while booting; bumped only on
    /// `BotSet`, `BotDeleted`, `UberSet`, `UberOp`, `uber.bot`, `uber.uid`, and `uber.r.*.memx:*`).
    pub fn bots_meta_rev(&self) -> u64 { self.bots_meta_rev.load(Ordering::Acquire) }
    /// Lock-free `(sidebar_rev, jump_rev, state_rev)` snapshot (`None` while booting or resyncing).
    pub fn state_revs(&self) -> Option<(u64, u64, u64)> {
        if !self.booted.load(Ordering::Acquire) { return None }
        let sr = self.sidebar_rev.load(Ordering::Acquire);
        let jr = self.jump_rev.load(Ordering::Acquire);
        let rv = self.state_rev.load(Ordering::Acquire);
        if !self.booted.load(Ordering::Acquire) { return None }
        Some((sr, jr, rv))
    }
    /// Lock-free `(join_rev, proj_usage_rev)` snapshot (`None` while booting or resyncing).
    pub fn join_and_usage_revs(&self) -> Option<(u64, u64)> {
        if !self.booted.load(Ordering::Acquire) { return None }
        let jr = self.join_rev.load(Ordering::Acquire);
        let ur = self.proj_usage_rev.load(Ordering::Acquire);
        if !self.booted.load(Ordering::Acquire) { return None }
        Some((jr, ur))
    }
    /// Read-only presentation over the same committed state the policies use. The closure must do no IO.
    /// The linked machines' states, when it needs them too, are taken before this one (lockorder.rs).
    #[track_caller]
    pub fn with_state<R>(&self, f: impl FnOnce(&State) -> R) -> Option<R> {
        let g = self.shared();
        if g.booting.is_some() { None } else { Some(f(&g.core.st)) }
    }
    /// The lock, even after a panic inside it: the copy may be half-folded then, so it is flagged and the host folds the log again
    /// (`take_poisoned`); until that finishes the policies decide nothing, and a later batch never panics on the poisoned lock.
    #[track_caller]
    fn lock(&self) -> impl std::ops::DerefMut<Target = Inner> + '_ { held(Lock::State, self, || self.write()) }
    /// `lock`, for one who has said that this thread holds it.
    fn write(&self) -> impl std::ops::DerefMut<Target = Inner> + '_ {
        prof_lock!("state.write", self.inner.write().unwrap_or_else(|p| {
            self.poisoned.store(true, Ordering::SeqCst);
            self.booted.store(false, Ordering::Release);
            self.bump_line_gen();
            self.inner.clear_poison(); // the flag, not the lock, remembers it from here
            let mut g: RwLockWriteGuard<'_, Inner> = p.into_inner(); g.booting = Some(vec![]); g
        }))
    }
    /// The lock for reading (views, the ticker, a provider line): readers hold it together. Poisoned (a writer panicked), the write side
    /// flags it and starts the refold first, as `lock` does.
    #[track_caller]
    fn shared(&self) -> impl std::ops::Deref<Target = Inner> + '_ {
        held(Lock::State, self, || prof_lock!("state.read", match self.inner.read() { Ok(g) => g, Err(p) => { drop(p); drop(self.write()); self.inner.read().unwrap_or_else(|p| p.into_inner()) } }))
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
    pub fn booted(&self) -> bool { self.booted.load(Ordering::Acquire) }
    pub fn take_poisoned(&self) -> bool { self.poisoned.swap(false, Ordering::SeqCst) }
    /// The batch about to be written: the batch plus what the policies derive from it. While the log is being folded the batch is
    /// remembered (and returned as it came); `finish_boot` derives for it afterwards.
    #[cfg(test)]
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
        let mut inv_line = false;
        for evs in commits.iter_mut() {
            if evs.is_empty() { continue }
            g.core.st.seq = seq.saturating_sub(1); // the log's count, whatever joined the state ahead of its line (`read_now`, `summary_done`): a message is found again by it
            if let Some(buf) = g.booting.as_mut() {
                buf.push((seq, evs.clone()));
                turnend::strip_marks(evs);
                seq += evs.len() as u64;
                continue;
            }
            let asks = g.core.derive_into(evs);
            turnend::strip_marks(evs);
            if !inv_line && evs.iter().any(event_invalidates_line_fresh) { inv_line = true; }
            derived_any = true;
            all_asks.extend(asks);
            seq += evs.len() as u64;
        }
        if derived_any {
            self.sync_revs(&g.core.st);
            if inv_line { self.bump_line_gen(); }
        }
        all_asks
    }
    /// Sum.got: the writer's answer for a thread (`kind` "thread") or project: the events to commit and, for a thread whose project is due, the
    /// project's summary to ask for next (project, input). Judged against the state now.
    pub fn summary_done(&self, kind: &str, id: &str, text: &str, now_s: u64) -> (Vec<Value>, Option<(String, String)>) {
        let mut g = self.lock();
        if g.booting.is_some() { return (vec![], None) }
        let (ev, next) = if kind == "project" { (summary::project_done(now_s, id, text), None) } else { summary::thread_done(&g.core.st, now_s, id, text) };
        let at = g.core.st.seq; for e in &ev { g.core.st.apply(e); } g.core.st.seq = at; // (they are in no line yet)
        self.sync_revs(&g.core.st);
        (ev, next.map(|n| (n.project, n.input)))
    }
    /// A batch returned by `before_commit` could not be written. The copy now holds marks the log lacks: fold the log again. True when the
    /// caller must start that fold (`begin_resync` was needed).
    pub fn commit_failed(&self, first_seq: u64) -> bool {
        let mut g = self.lock();
        if let Some(buf) = g.booting.as_mut() { buf.retain(|(s, _)| *s < first_seq); return false } // the writer calls this once with the batch's base: nothing at or past it was written
        g.booting = Some(vec![]);
        self.booted.store(false, Ordering::Release);
        self.bump_line_gen();
        self.clear_revs();
        true
    }
    /// The 0.14 import wrote these lines (no transform saw them): they join the state the views read, and nothing is derived from them (they are history, not
    /// news). While the start's own fold runs they are kept for it like any batch.
    /// The lock is taken per 100 events, so a client's batch waits behind one slice, not the chunk. Answers the longest it held the lock (ms).
    pub fn fold_quiet(&self, first_seq: u64, events: Vec<Value>) -> u64 {
        { let mut g = self.lock(); if let Some(buf) = g.booting.as_mut() { buf.push((first_seq, events)); return 0 } }
        let (mut most, mut line) = (0, first_seq);
        for slice in events.chunks(100) {
            let t = std::time::Instant::now(); let mut g = self.lock();
            if let Some(buf) = g.booting.as_mut() { buf.push((first_seq, slice.to_vec())); continue } // (a refold began meanwhile: it replays these)
            for e in slice { g.core.st.seq = line.saturating_sub(1); g.core.st.apply(e); line += 1; }
            self.sync_revs(&g.core.st);
            self.bump_line_gen();
            drop(g); most = most.max(t.elapsed().as_millis() as u64);
        }
        most
    }
    /// The 0.14 import is about to write lines no transform sees: hold every batch from now on, as a start does, until `finish_boot` folds the
    /// log again. False when a fold is already pending (its own `finish_boot` covers the import too).
    #[cfg(test)]
    pub fn begin_refold(&self) -> bool {
        let mut g = self.lock();
        if g.booting.is_some() { return false }
        g.booting = Some(vec![]);
        self.booted.store(false, Ordering::Release);
        self.bump_line_gen();
        self.clear_revs();
        true
    }
    /// The log through line `len` was folded into `core` (read AFTER the transform was registered): install it, replay the batches seen
    /// since past `len`, and return the events they derive (to be committed by the caller).
    pub fn finish_boot(&self, core: Core, len: u64, now_s: u64) -> Vec<Value> {
        let mut g = self.lock();
        g.core = core;
        let held = g.booting.take().unwrap_or_default();
        let mut derived = vec![];
        for (seq, evs) in held {
            if evs.is_empty() || seq + evs.len() as u64 - 1 <= len { continue } // already inside the folded log
            g.core.st.seq = seq.saturating_sub(1);
            let d = g.core.derive(&evs);
            derived.extend(d.end); derived.extend(d.after); // the batch itself is already in the log, and so are its marks
        }
        // Hub.autosettle.upgrade (Hub.recover.v): once at start, after the log is folded; nothing at version 1. On a fresh home it sets the version.
        derived.extend(autosettle::upgrade(&g.core.st, now_s));
        self.sync_revs(&g.core.st);
        self.booted.store(true, Ordering::Release);
        self.bump_line_gen();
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
    /// Watchdog.line for a pre-classified `why` string: uses a bounded per-thread 5-second freshness
    /// cache so repeated streaming batches within the precision window return `vec![]` without taking `state.read`.
    pub fn line_why(&self, thread: &str, now_s: u64, why: &str) -> Vec<Value> {
        if !self.booted() { return vec![] }
        let cur_gen = self.line_gen.load(Ordering::Acquire);
        if let Ok(cache) = self.line_fresh.lock() {
            if let Some(&(eg, next_due_s)) = cache.get(thread) {
                if eg == cur_gen && now_s < next_due_s {
                    return vec![];
                }
            }
        }
        let g = self.shared();
        if g.booting.is_some() { return vec![] }
        let (evs, next_due) = watchdog::line_with_why_due(&g.core.st, now_s, thread, why);
        let snap_gen = self.line_gen.load(Ordering::Acquire);
        drop(g);
        if evs.is_empty() {
            if let Some(due) = next_due {
                if let Ok(mut cache) = self.line_fresh.lock() {
                    if cache.len() >= 512 && !cache.contains_key(thread) {
                        cache.retain(|_, (eg, _)| *eg == snap_gen);
                        if cache.len() >= 512 { cache.clear(); }
                    }
                    cache.insert(thread.to_string(), (snap_gen, due));
                }
            }
        }
        evs
    }
    /// Watchdog.line for one provider line of a thread's agent: the events that move its liveness record (to be committed by the caller)
    pub fn line(&self, thread: &str, now_s: u64, o: &Value) -> Vec<Value> {
        if let Some(why) = watchdog::line_why(o) {
            return self.line_why(thread, now_s, why);
        }
        if !watchdog::is_progress(o) || !self.booted() { return vec![] }
        let g = self.shared();
        if g.booting.is_some() { vec![] } else { watchdog::line(&g.core.st, now_s, thread, o) }
    }
    pub fn read(&self, thread: &str, now_s: u64) -> Vec<Value> {
        let g = self.shared();
        if g.booting.is_some() { vec![] } else { Self::marks(&g.core.st, thread, now_s) }
    }
    fn marks(st: &State, thread: &str, now_s: u64) -> Vec<Value> {
        let mut v = autosettle::read(st, thread, now_s); v.extend(crate::state::visible::look(st, thread, now_s)); v.extend(crate::state::visible::visit(st, thread, now_s)); v
    }
    /// The person opened the thread: `read`'s marks are in this state when it returns, and `send` put them in the writer's queue. True when there were any.
    /// Nobody waits for the write (a busy disk takes seconds). Both under one lock, so the queue has the marks in the order the state took them, each behind the
    /// answer it names: the writer's own fold of them, later, changes nothing. `send` must not wait. A write that fails has the log folded again
    /// (`commit_failed`), and the thread is unread again.
    pub fn read_now(&self, thread: &str, now_s: u64, send: impl FnOnce(Vec<Value>)) -> bool {
        if self.read(thread, now_s).is_empty() { return false } // (most opens: the shared lock is enough)
        let mut g = self.lock();
        if g.booting.is_some() { return false }
        let v = Self::marks(&g.core.st, thread, now_s);
        if v.is_empty() { return false }
        let at = g.core.st.seq; for e in &v { g.core.st.apply(e); } g.core.st.seq = at; // (they are in no line yet)
        self.sync_revs(&g.core.st);
        send(v); true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn msg(th: &str, id: &str, role: &str, at: u64) -> Value { json!({"$":"MessagePosted","thread":th,"msg":id,"role":role,"text":"hello","at":at}) }
    const P: &str = r#"{"$":"ProjectCreated","id":"p","title":"p","root":"/r","at":1}"#;
    const T: &str = r#"{"$":"ThreadCreated","id":"t1","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}"#;
    /// The state's count is the log's: lines that are no event count, last or in between, and a fold that goes on from a saved one gives what one fold of all gives.
    #[test] fn a_line_that_is_no_event_counts_in_every_fold() {
        let said = msg("t1", "u1", "user", 10).to_string();
        let log = ["not json", P, T, r#"{"$":"NobodyKnowsThis","at":3}"#, "", said.as_str(), "not json"];
        let fold = |mut c: Core, from: usize| { for (i, l) in log.iter().enumerate().skip(from) { c.fold_line(i, l) } c };
        let whole = fold(Core::new(), 0); let sum = &whole.st.ext.sum["t1"];
        assert_eq!((whole.st.seq, sum.person_id.as_str(), sum.last_person_seq), (7, "u1", 6));
        for cut in 1..log.len() {
            let mut c = Core::new(); for (i, l) in log[..cut].iter().enumerate() { c.fold_line(i, l) }
            assert_eq!(c.st.seq, cut as u64);
            let mut saved: crate::state::State = serde_json::from_value(serde_json::to_value(&c.st).unwrap()).unwrap(); saved.rebuild_pebble_index(); // (as `load_state` does)
            assert_eq!(serde_json::to_value(&fold(Core::from_state(saved), cut).st).unwrap(), serde_json::to_value(&whole.st).unwrap(), "cut at {cut}");
        }
    }
    fn booted() -> Policy { let p = Policy::new(); let mut c = Core::new(); c.fold_next(P); c.fold_next(T); assert!(p.finish_boot(c, 2, 1000).iter().all(|e| e["key"] == "autosettle.version")); p }
    fn keys(evs: &[Value]) -> Vec<String> { evs.iter().filter_map(|e| e["key"].as_str().map(String::from)).collect() }
    fn unread(p: &Policy) -> bool { p.with_state(|st| st.pebble.is_autosettle_unread("t1")).unwrap() }
    /// Two opens with a new answer between them, and the writer takes everything in only afterwards: the thread stays read.
    #[test] fn an_older_read_mark_taken_in_late_does_not_hide_a_newer_one() {
        let p = booted(); let sent = std::cell::RefCell::new(vec![]);
        let open = |at| p.read_now("t1", at, |v| sent.borrow_mut().push(v));
        p.before_commit(3, vec![msg("t1", "a", "assistant", 10)]); assert!(unread(&p));
        assert!(open(11)); assert!(!unread(&p), "read at once, before any write");
        assert!(!open(12), "read already: nothing more to write"); assert_eq!(sent.borrow().len(), 1);
        // the new answer goes into the queue behind the first mark; the writer takes both in, in that order, then the second open's
        p.before_commit_batch(5, &mut [sent.borrow()[0].clone(), vec![msg("t1", "b", "assistant", 13)]]); assert!(unread(&p), "a new answer is not covered by the mark of the one before");
        assert!(open(14)); assert!(!unread(&p));
        p.before_commit(9, sent.borrow()[1].clone()); assert!(!unread(&p));
        let marks: Vec<String> = sent.borrow().iter().flatten().filter(|e| e["key"] == "autosettle.read.t1").map(|e| e["value"].as_str().unwrap().into()).collect(); assert_eq!(marks, ["a", "b"]);
        assert!(!open(15));
    }
    /// The same mark taken in twice, at the open and by the writer, leaves the state and what is derived from it as once.
    #[test] fn a_read_mark_taken_in_twice_changes_nothing() {
        let (once, twice) = (booted(), booted());
        for p in [&once, &twice] { p.before_commit(3, vec![msg("t1", "a", "assistant", 10), json!({"$":"TurnChanged","thread":"t1","turn":"r","state":"completed","at":11})]); }
        let evs = once.read("t1", 12); let mut sent = vec![]; assert!(twice.read_now("t1", 12, |v| sent = v)); assert_eq!(evs, sent);
        assert_eq!(once.before_commit(9, evs), twice.before_commit(9, sent), "the writer adds the same lines");
        let all = |p: &Policy| p.with_state(|st| st.settings_prefix("").map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>()).unwrap(); assert_eq!(all(&once), all(&twice));
        // the time to settle counts from the thread's last sign of life, not from the mark
        for at in [12, 11 + 14 * 60, 11 + 61 * 60, 11 + 24 * 3600] { assert_eq!(once.tick(at), twice.tick(at), "at {at}"); }
    }
    /// A write that failed: the log, folded again, does not have the mark, and the next open writes it.
    #[test] fn a_read_mark_whose_write_failed_is_unread_again() {
        let p = booted(); p.before_commit(3, vec![msg("t1", "a", "assistant", 10)]);
        let mut sent = vec![]; assert!(p.read_now("t1", 11, |v| sent = v)); assert!(!unread(&p));
        p.before_commit(5, sent); assert!(p.commit_failed(5));
        assert!(!p.read_now("t1", 12, |_| panic!("the state is being folded")), "nothing is marked meanwhile, as before");
        let mut c = Core::new(); c.fold_next(P); c.fold_next(T); c.fold_next(&msg("t1", "a", "assistant", 10).to_string());
        p.finish_boot(c, 3, 13); assert!(unread(&p)); assert!(p.read_now("t1", 14, |_| ())); assert!(!unread(&p));
    }

    #[test] fn lean_keeps_what_policies_read_and_drops_what_grows() {
        for k in ["sidebar.hide.L~t1", "sidebar.fold.k1", "todos.t1", "todos.visible.t1", "text.provider", "text.model", "kicad.path", "kicad.ipc", "fallback.chain", "fallback.on", "fallback.add.provider", "fallback.add.model", "autosettle.quiet.t1", "liveness.t1", "wake.w1", "lock.merge", "launch.t2", "alert.t1", "told.k1-1", "settle.done", "launch.input.t1", "fallback.input.t1", "order.enabled", "order.estimates", "recall.bots", "account.thread.t1.claude", "files.max.mb", "person.tz", "tz.machine", "think", "permissions.default", "effort:t1", "wait.t1", "stop.t1", "fail.t1", "speed.t1", "turn.tier.t1"] { assert!(lean_keeps(k), "{k}"); }
        for k in ["tz.rule.Europe/Helsinki", "tz.rule.Pacific/Auckland"] { assert!(lean_keeps(k), "{k}: the thread view reads the person's zone rule, without it every time stamp is dropped"); }
        for k in ["allowance.claude", "allowance.codex", "accounts.inventory"] { assert!(lean_keeps(k), "{k}: the composer's limits chip reads it"); }
        for k in ["rule.r1", "board.b1"] { assert!(lean_keeps(k), "{k}: Settings, Rules and task board lists it"); }
        for k in ["room.need.r1", "room.member.r1.thread:t1", "sidebar.swarm.settled.r1"] { assert!(lean_keeps(k), "{k}: a swarm's Needs you row and settle mark (present/swarm_need.rs, sidebar.rs)"); }
        assert!(lean_keeps("models.favorites"), "the thread view and data/1 picker read favorite models from it");
        for k in ["bot.tools.p1", "bot.tools.gate.v1"] { assert!(lean_keeps(k), "{k}: Settings, Machines draws the bot's tools row from it"); }
        assert!(lean_keeps("plan.routing"), "Settings › Editors draws the Plan before routing switch from it");
        assert!(lean_keeps("halt.t1.oom5-1"), "the thread view draws a halt card from it");
        assert!(lean_keeps_full("reply.msg.t1/tell:5"), "the thread view draws what a bot's message answers from it");
        assert!(lean_keeps("review.ro.t1"), "the thread view draws the review bar from it (#1305)");
        assert!(lean_keeps("limits.budgets"), "limits.budgets: master budgets/limits toggle");
        assert!(lean_keeps("sandbox.profile") && lean_keeps_full("sandbox.project.p1.rw") && lean_keeps_prefix_full("sandbox."), "Settings, Agents, Sandbox and the thread shield read the policy from it");
        for k in ["task.budget.default_usd", "task.budget.thread.t1", "task.budget.paused.t1"] { assert!(lean_keeps(k), "{k}: optional per-task budget setting and pause prompt"); }
        for k in ["quota.stop.five_hour_pct", "quota.stop.weekly_pct", "quota.stop.override.t1", "quota.stop.paused.t1"] { assert!(lean_keeps(k), "{k}: optional unattended usage-window stop setting and pause prompt"); }
        for k in ["focus.enabled", "focus.rhythm", "focus.solo_calendar"] { assert!(lean_keeps(k), "{k}: opt-in Executive Focus / Chief-of-Staff settings"); }
        for k in ["voice.engine", "voice.model", "voice.device", "voice.e.kicad", "voice.l.jason"] { assert!(lean_keeps(k), "{k}: Settings, Voice shows it"); }
        for k in ["voice.key", "voice.eot.key", "voice.print", "voice.eot.last", "voice.eot.test", "voice.anything.new"] { assert!(!lean_keeps(k), "{k}: only the voice settings named one by one come in"); }
        for k in ["tok.dv.2026-11-19|grok", "tok.1b.dv.2026-11-19|pi"] { assert!(lean_keeps(k), "{k}: Settings › Accounts says what a provider without a usage reading ran today (provider_usage.rs)"); }
        for k in ["tok.t.t1", "tok.1b.t.t1", "tok.1b.tm.t1", "turn.last.t1", "turn.speed.t1", "turn.models.t1", "turn.live.t1", "tok.epoch", "tok.recount"] { assert!(lean_keeps(k), "{k}"); }
        for k in ["onboard.step", "onboard.skipped", "onboard.seen", "onboard.done", "onboard.checks", "onboard.usage", "freecad.path"] { assert!(lean_keeps(k), "{k}: setup reads it, and without it every press forgets the last"); }
        for k in ["alwayson.choice", "alwayson.other", "alwayson.boat", "machine.stays_on", "uber.uid"] { assert!(lean_keeps(k), "{k}: setup/presence/home enrichment reads it from lean state"); }
        for k in ["enterprise.policy", "enterprise.seat_tier"] { assert!(lean_keeps(k), "{k}: presenters read enterprise policy and seat tier from lean state"); }
        for (pre, sample) in [
            ("account.chosen.", "account.chosen.t1.claude"),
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
    #[test] fn batches_seen_while_booting_are_replayed_past_the_folded_log() {
        let p = Policy::new();
        // lines 1-2 are in the log the boot read (len 2); batches at 3 and 4 were transformed meanwhile, one of them already inside len
        assert_eq!(p.before_commit(2, vec![msg("t1", "inside", "assistant", 5)]).len(), 1, "returned as it came while booting");
        assert_eq!(p.before_commit(3, vec![msg("t1", "a1", "assistant", 10)]).len(), 1);
        assert!(p.tick(100).is_empty() && p.read("t1", 100).is_empty(), "nothing is decided while booting");
        let mut c = Core::new(); c.fold_next(P); c.fold_next(T);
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
        let mut c = Core::new(); c.fold_next(P); c.fold_next(T);
        assert!(p.finish_boot(c, 2, 1000).iter().all(|e| e["key"] == "autosettle.version"), "the failed batch is gone from the buffer");
    }
    #[test] fn a_failed_batch_with_several_buffered_commits_forgets_all_of_them() {
        // the writer's batch held three commits (seq 3, 4, 5) and calls commit_failed once with its base, 3; an earlier commit (2) was written
        let p = Policy::new();
        for (s, id) in [(2u64, "w"), (3, "x"), (4, "y"), (5, "z")] { let _ = p.before_commit(s, vec![msg("t1", id, "assistant", 10 + s)]); }
        assert!(!p.commit_failed(3), "still booting: just forget");
        let mut c = Core::new(); c.fold_next(P); c.fold_next(T);
        let derived = p.finish_boot(c, 1, 1000);
        let outs: Vec<&str> = derived.iter().filter(|e| e["key"].as_str() == Some("autosettle.output.t1")).map(|e| e["value"].as_str().unwrap()).collect();
        assert_eq!(outs, vec!["w"], "only the commit before the failed base is replayed; x, y, z were never written");
    }
    #[test] fn a_turns_end_writes_the_clock_the_alert_and_the_told_mark_before_the_quiet_marks() {
        let p = Policy::new(); let mut c = Core::new();
        for l in [P, T, r#"{"$":"MessagePosted","thread":"t1","msg":"mu1","role":"user","text":"do it","at":5}"#,
                  r#"{"$":"MessagePosted","thread":"t1","msg":"ma1","role":"assistant","text":"Done.\nmore","at":6}"#, r#"{"$":"TurnChanged","thread":"t1","state":"running","at":7}"#] { c.fold_next(l); }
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
    fn ended_world() -> Policy {
        let p = Policy::new(); let mut c = Core::new();
        for l in [P, T, r#"{"$":"MessagePosted","thread":"t1","msg":"mu1","role":"user","text":"do it","at":5}"#,
                  r#"{"$":"MessagePosted","thread":"t1","msg":"ma1","role":"assistant","text":"Done.","at":6}"#, r#"{"$":"TurnChanged","thread":"t1","state":"running","at":7}"#] { c.fold_next(l); }
        assert!(p.finish_boot(c, 5, 1000).iter().all(|e| e["key"] == "autosettle.version")); p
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
    #[test]
    fn line_why_freshness_cache_parity_and_invalidation() {
        let p = Policy::new();
        assert!(!p.booted(), "AtomicBool booted must be false before finish_boot");
        let text_line = json!({"type":"stream_event","event":{"delta":{"text":"hi"}}});
        let think_line = json!({"type":"stream_event","event":{"delta":{"thinking":"hmm"}}});
        let ping_line = json!({"type":"system","subtype":"init"});
        assert!(p.line("t1", 100, &text_line).is_empty(), "returns empty while booting");

        let mut c = Core::new();
        c.fold_next(P);
        c.fold_next(T);
        c.st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"running","at":50}));
        let _ = p.finish_boot(c, 3, 100);
        assert!(p.booted(), "AtomicBool booted must be true after finish_boot");

        // Non-output lines short-circuit via pure watchdog::line_why before locking.
        assert_eq!(watchdog::line_why(&ping_line), None);
        assert_eq!(watchdog::line_why(&think_line), Some("agent thinking"));
        assert_eq!(watchdog::line_why(&text_line), Some("agent tool or stream output"));
        assert!(p.line("t1", 100, &ping_line).is_empty());

        // First real output emits liveness.t1 at t=100.
        let ev100 = p.line("t1", 100, &text_line);
        assert_eq!(ev100.len(), 1);
        assert_eq!(ev100[0]["key"], "liveness.t1");
        let gen0 = p.line_gen.load(Ordering::Acquire);
        // Normal forward-progress liveness.t1 commit must NOT bump line_gen.
        p.before_commit(4, ev100);
        assert_eq!(p.line_gen.load(Ordering::Acquire), gen0, "normal forward-progress liveness write must not invalidate line_gen");

        // Inside 5s window [100..105): first call populates cache, subsequent calls hit cache with 0 state.read.
        for now in 100..105 {
            assert!(p.line_why("t1", now, "agent tool or stream output").is_empty(), "inside 5s window at {now}");
            assert!(p.line("t1", now, &text_line).is_empty());
        }
        assert!(p.line_fresh.lock().unwrap().contains_key("t1"), "t1 must be cached in line_fresh");

        // Exact boundary t=105 fires!
        let ev105 = p.line_why("t1", 105, "agent tool or stream output");
        assert_eq!(ev105.len(), 1);
        assert!(ev105[0]["value"].as_str().unwrap().contains(r#""last":105"#));
        p.before_commit(5, ev105);
        // Prime cache for [105..110).
        assert!(p.line_why("t1", 106, "agent tool or stream output").is_empty());

        // Nudged episode (nudged > 0) MUST invalidate line_gen and fire immediately inside [105..110)!
        let gen_before_nudge = p.line_gen.load(Ordering::Acquire);
        p.before_commit(6, vec![json!({"$":"SettingSet","key":"liveness.t1","value":r#"{"last":105,"nudged":106,"stalled":true,"reported":false,"reason":"r"}"#,"at":106})]);
        assert_ne!(p.line_gen.load(Ordering::Acquire), gen_before_nudge, "nudged liveness write must bump line_gen");
        let ev_nudge_clear = p.line_why("t1", 107, "agent tool or stream output");
        assert_eq!(ev_nudge_clear.len(), 1, "open episode must end immediately even inside 5s window");
        p.before_commit(7, ev_nudge_clear);
        assert!(p.line_why("t1", 108, "agent tool or stream output").is_empty());

        // Clearing liveness.t1 (empty value) MUST invalidate line_gen and fire immediately!
        let g1 = p.line_gen.load(Ordering::Acquire);
        p.before_commit(8, vec![json!({"$":"SettingSet","key":"liveness.t1","value":"","at":108})]);
        assert_ne!(p.line_gen.load(Ordering::Acquire), g1);
        assert_eq!(p.line_why("t1", 108, "agent tool or stream output").len(), 1);

        // Verify all mutating event families bump line_gen.
        let mutating = [
            json!({"$":"SettingSet","key":"locks.lease.minutes","value":"10","at":110}),
            json!({"$":"SettingSet","key":"launch.t1","value":"xt2","at":110}),
            json!({"$":"SettingSet","key":"bg.t1","value":"k\tdesc","at":110}),
            json!({"$":"SettingSet","key":"watch.t1","value":"w1","at":110}),
            json!({"$":"SettingSet","key":"order.wait.t1","value":"1","at":110}),
            json!({"$":"SettingSet","key":"thread.config.hold.t1","value":"on","at":110}),
            json!({"$":"SettingSet","key":"provider.resume.t1","value":"120","at":110}),
            json!({"$":"TaskDelegated","task":"k1","parent":"t2","child":"t1","depth":1,"provider":"claude","model":"","at":110}),
            json!({"$":"TaskStateSet","task":"k1","state":"done","summary":""}),
            json!({"$":"TurnChanged","thread":"t1","state":"completed","at":110}),
            json!({"$":"AskOpened","id":"q1","thread":"t1","kind":"approval","tool":"Bash","detail":"x","options":""}),
            json!({"$":"AskClosed","id":"q1","answer":"y","at":110}),
            json!({"$":"LockChanged","name":"merge","lock":{"holder":{"id":"a","kind":"thread","thread":"t1","note":"","since":1,"lease":5},"waiters":[],"ready":false},"at":110}),
        ];
        let mut seq = 9u64;
        for ev in mutating {
            let before = p.line_gen.load(Ordering::Acquire);
            p.before_commit(seq, vec![ev.clone()]);
            seq += 1;
            assert_ne!(p.line_gen.load(Ordering::Acquire), before, "event must bump line_gen: {ev}");
        }

        // begin_refold / commit_failed flip booted back to false and bump line_gen.
        let g_ref = p.line_gen.load(Ordering::Acquire);
        assert!(p.begin_refold());
        assert!(p.with_state(|_| ()).is_none(), "no view is drawn from a state being folded: a thread not in it yet would be called gone");
        assert!(!p.booted());
        assert_ne!(p.line_gen.load(Ordering::Acquire), g_ref);
        assert!(p.line_why("t1", 200, "agent tool or stream output").is_empty());
        let mut c2 = Core::new();
        c2.fold_next(P);
        c2.fold_next(T);
        let _ = p.finish_boot(c2, 2, 200);
        assert!(p.booted());
        let g_cf = p.line_gen.load(Ordering::Acquire);
        assert!(p.commit_failed(99));
        assert!(!p.booted());
        assert_ne!(p.line_gen.load(Ordering::Acquire), g_cf);
    }

    #[test]
    fn a_line_moments_after_another_changes_nothing() {
        let p = booted();
        let text_line = json!({"type":"stream_event","event":{"delta":{"text":"chunk"}}});
        let ev = p.line("t1", 1000, &text_line);
        p.before_commit(3, ev);
        // Prime freshness cache for [1000..1005).
        assert!(p.line_why("t1", 1001, "agent tool or stream output").is_empty());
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
