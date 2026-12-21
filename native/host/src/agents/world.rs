//! The slice of the read model the agent rules look at, folded from the log by this module alone
//! (threads' provider/model/modes/session/turn/worktree, the settings these rules read). Kept by catching up
//! from the store: `sync` reads the lines it has not seen. Bounded by threads and the few setting keys, not by the log.
use super::lines::{num, Cx};
use crate::store::Store;
use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;

/// Detect whether a prompt, thread title, or `.backplane/intent.md` indicates hardware, PCB,
/// schematic, KiCad, enclosure, mechanical 3D CAD, BOM, or electronics design work.
/// Uses ASCII word-boundary matching so pure software prompts stay lean.
pub fn has_hardware_intent(text: &str) -> bool {
    if text.trim().is_empty() { return false }
    let lower = text.to_ascii_lowercase();

    // Multi-word / file-extension / punctuated signals
    const PHRASES: &[&str] = &[
        ".kicad_pro", ".kicad_pcb", ".kicad_sch", ".kicad_mod", ".kicad_sym", ".prjpcb",
        ".fcstd", ".step", ".stp", ".stl", ".3mf",
        "bill of materials", "circuit board", "printed circuit", "hardware design",
        "hardware requirements", "mechanical cad", "parametric cad", "solid model",
        "cad model", "3d cad", "3d print", "3d-print", "3d printable", "injection mold",
        "sheet metal", "solder mask", "via stitching", "differential pair", "impedance control",
        "copper pour", "ground plane", "power rail", "power rails", "voltage regulator",
        "buck converter", "boost converter", "crystal oscillator", "rf matching",
        "esd protection", "tvs diode", "usb-c pd", "usb pd", "battery-powered",
        "battery powered", "battery charger", "pick and place", "pick-and-place",
        "mounting hole", "mounting holes", "snap-fit", "breakout board", "carrier board",
        "dev board", "devboard", "sensor board", "voice console", "2-layer", "4-layer",
        "6-layer", "8-layer", "step file", "sot-23", "li-po", "li-ion", "op-amp",
    ];
    if PHRASES.iter().any(|p| lower.contains(p)) {
        return true;
    }

    // Single-token signals checked on ASCII alphanumeric word boundaries.
    const STRONG_TOKENS: &[&str] = &[
        "kicad", "kistack", "pcb", "pcbs", "pcba", "schematic", "schematics", "gerber", "gerbers",
        "netlist", "footprint", "footprints", "silkscreen", "soldermask", "stackup", "altium",
        "tscircuit", "jlcpcb", "pcbway", "oshpark", "digikey", "mouser", "lcsc", "pcbparts",
        "solidcraft", "freecad", "cadquery", "openscad", "sendcutsend", "bom", "drc", "erc",
        "enclosure", "enclosures", "chassis", "standoff", "standoffs", "bezel", "gasket",
        "mcu", "microcontroller", "microcontrollers", "qfn", "bga", "lga", "lqfp", "tqfp",
        "soic", "wlcsp", "dfn", "0402", "0603", "0805", "pinout", "pinouts", "decoupling",
        "lipo", "pmic", "ldo", "mosfet", "mosfets", "opamp", "antenna", "antennas",
        "breadboard", "perfboard", "mainboard", "motherboard", "daughterboard", "electronics",
        "datasheet", "datasheets", "mpn", "mpns", "smt", "smd", "tht", "reflow", "stencil",
        "fpga", "cpld", "asic", "stm32", "esp32", "rp2040", "rp2350", "atmega", "attiny",
        "cnc",
    ];
    // Prefix-matched silicon families (e.g. nrf54lm20b, nrf9151, stm32h7, esp32s3)
    const SILICON_PREFIXES: &[&str] = &["nrf52", "nrf53", "nrf54", "nrf91", "stm32", "esp32"];

    let mut weak_hits = 0u8;
    const WEAK_TOKENS: &[&str] = &[
        "i2c", "spi", "uart", "i2s", "gpio", "swd", "jtag", "handheld", "housing",
        "bracket", "hardware", "battery", "inductor", "capacitor", "resistor", "diode",
        "transistor", "regulator", "connector", "header", "oscillator", "sensor",
    ];

    for tok in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if tok.is_empty() { continue }
        if STRONG_TOKENS.contains(&tok) || SILICON_PREFIXES.iter().any(|p| tok.starts_with(p)) {
            return true;
        }
        if WEAK_TOKENS.contains(&tok) {
            weak_hits = weak_hits.saturating_add(1);
            if weak_hits >= 2 {
                return true;
            }
        }
    }
    false
}

/// Tools that must NEVER be auto-approved by a session grant, timebox grant, mailroom charter,
/// or `focus.enabled == off`: every invocation requires an explicit per-message human click.
pub fn never_auto_approve(tool: &str) -> bool {
    matches!(tool, "gmail_send")
        || tool.ends_with("__gmail_send")
        || tool.ends_with("gmail_send_email")
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct T {
    pub act: u64, pub project: String, pub provider: String, pub model: String, pub session: String, pub worktree: String,
    pub runtime: String, pub interaction: String, pub turn: String, pub archived: bool, pub deleted: bool,
    pub title: String, pub last_user: String, pub newest: String, pub carry_text_last: bool,
    pub env: String, pub branch: String, pub last_assistant: String,
    /// whether this thread has ever had an assistant message (survives clearing `last_assistant` on settle/archive/delete for snapguard)
    #[serde(default)] pub has_assistant: bool,
    /// the plain words of the error the newest turn ended on (a halt card's: what ran out and why), "" once a turn runs again: a failed child's
    /// report to its parent or bot says it (Task.note, Lr.note)
    #[serde(default)] pub why: String,
    /// when the running turn began (the turn that is running now): a restart carries on the oldest first. 0 from a checkpoint older than this field: they go by id
    #[serde(default)] pub running_at: u64,
    /// settled and not woken since: nothing the hub does by itself (a report, a wake, a restart) starts it again
    #[serde(default)] pub settled: bool,
    /// its worktree job found no repository to branch (WorktreeSkipped): it runs in the project folder, an improvement thread too
    #[serde(default)] pub wt_skipped: bool,
    /// accumulated estimated spend in nano-dollars from TurnUsage events (for optional per-task budgets, agents/budget.rs)
    #[serde(default)] pub spent_nano: u64,
    /// latched once any user message or title on this thread indicates hardware/PCB/schematic/CAD work
    #[serde(default)] pub hardware_intent: bool,
}

/// A delegated task: its state is one of queued, running, done, failed, cancelled; a terminal state sticks (TaskState.next).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Tk { pub parent: String, pub child: String, pub depth: u64, pub state: String, pub summary: String, pub delivered: bool, pub provider: String, pub model: String }
impl Tk { pub fn terminal(&self) -> bool { matches!(self.state.as_str(), "done" | "failed" | "cancelled") } }

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Ask { pub thread: String, pub kind: String, pub tool: String, pub detail: String, pub options: String }

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct World { /** a thread's queued hand-overs (`handoff:*`), (msg, text): the conversation a switch or a fork owes the agent, which goes with its next turn */ #[serde(default)] pub handoffs: HashMap<String, Vec<(String, String)>>, pub home: String, pub bots: HashMap<String, (String, String, bool)>, pub rooms: HashMap<String, (String, bool)>, /** the bots' exchange rooms (bots/life.rs): a `#word` never names one */ #[serde(default)] pub eph_rooms: std::collections::HashSet<String>, pub bot_of: HashMap<String, String>, pub said_to: HashMap<String, std::collections::HashSet<String>>, pub reviews: HashMap<String, Vec<(String, String, u64)>>, pub queued: HashMap<String, Vec<String>>, pub parents: HashMap<String, String>, pub td_msgs: std::collections::HashSet<String>, pub launched: HashMap<String, (String, bool)>, pub projects: HashMap<String, (String, bool)>, pub tasks: HashMap<String, Tk>, pub deadlines: std::collections::HashSet<String>, pub asks: HashMap<String, Ask>, pub sessions: std::collections::HashSet<(String, String)>, pub threads: HashMap<String, T>, pub roots: HashMap<String, String>, pub st: crate::ckpt::DiskMap, /** each agent's own token basis on a thread ("<thread>|<provider>": `tok.basis.` as that agent last left it): a thread switched Claude → Codex → Claude takes up Claude's running cost where it was, not Codex's totals */ #[serde(default)] pub bases: HashMap<String, String>, /** secondary index of threads with non-empty `bg_live(bg.<th >)` so `bg_waiting()` is O(live) instead of scanning every thread's DiskMap entry under `agents.world` */ #[serde(skip)] pub(crate) bg_live_threads: std::collections::HashSet<String>, /** secondary index of non-empty `bg.<th >` raw strings so `threads_json` never scans `DiskMap` under `agents.world` */ #[serde(skip)] pub(crate) bg_nonempty: HashMap<String, String>, /** secondary index of non-empty `watch.<th >` raw strings so `threads_json` never scans `DiskMap` under `agents.world` */ #[serde(skip)] pub(crate) watch_nonempty: HashMap<String, String>, /** secondary index of all `thread.parent.<th >` overrides (including empty `""` which detaches from `parents`) */ #[serde(skip)] pub(crate) parent_overrides: HashMap<String, String>, /** secondary index of non-idle named locks so `locks_tick`/`locks_extend`/`lock_of` are O(active) instead of scanning every historical lock in `locks.names` */ #[serde(skip)] pub(crate) active_locks: std::collections::HashSet<String>, /** secondary index of threads whose `turn == "running"` so `GET /dev/turns` is O(running) instead of scanning all threads twice */ #[serde(skip)] pub(crate) running_threads: std::collections::HashSet<String>, seen: usize }

const KEYS: &[&str] = &["sandbox.", "halt.", "limits.", "task.budget.", "quota.stop.", "accounts.inventory", "account.thread.", "memory.agent.max", "far.launched.", "text.provider", "text.model", "lock.warning.", "locks.lease.minutes", "carry.wait.", "summary.", "rule.", "watch.", "thread.parent.", "bg.", "wait.", "work.timeout.seconds", "allowance.", "effort.", "speed.", "turn.tier.", "buy.", "kicad.ipc", "order.enabled", "agent.lang", "tz.machine", "agent.thinking", "restart.continue", "tok.epoch", "tok.recount", "tok.basis.", "turn.speed.", "turn.models.", "limit.claude.", "ride.", "agy.", "session.", "launch.n.", "uber.bot", "kicad.main.", "kicad.offer.", "review.ro.", "restore.ask.", "order.pick.", "ask.sel.", "plan.once.", "plan.ask.once."];
fn tracked(k: &str) -> bool { KEYS.iter().any(|p| k == *p || (p.ends_with('.') && k.starts_with(p))) || k.starts_with("usage.") || k.starts_with("tok.key.") || k.starts_with("harness.") }

pub const CARRY_TEXT: &str = "Backplane restarted while you were working. Continue where you left off.";

/// The providers a message can pick up where a cut turn stopped: each resumes its own session by id (a process per turn), Claude with `--resume`.
pub const CARRIES: [&str; 8] = ["claude", "codex", "grok", "muse", "antigravity", "opencode", "pi", "omp"];
/// A thread that may go on: the setting is on, it is live, has made progress since the last carry, and its agent can resume. One of the process-per-turn providers
/// needs a session to resume: with none the turn was cut before it began, and the note "continue where you left off" would reach an agent that knows nothing of it.
pub fn carry_may(t: &T, restart_continue: &str) -> bool {
    restart_continue != "off" && !t.archived && !t.deleted && !t.settled && !t.carry_text_last && CARRIES.contains(&t.provider.as_str()) && (t.provider == "claude" || !t.session.is_empty())
}
/// Carry.will: a turn the restart cut short carries on when it was running and may go on.
pub fn carry_will(t: &T, restart_continue: &str) -> bool { t.turn == "running" && carry_may(t, restart_continue) }
/// The background work (a shell, a subagent) a thread's agent left running after its turn ended, by title: it lives in the agent's process, so a
/// restart of the hub stops it, and the agent, told it would hear when it ends, waits forever unless it is told.
pub fn bg_live(bg: &str) -> Vec<String> { super::bg::lines(bg).iter().filter(|l| !super::bg::ended(l)).map(|l| super::bg::work_title(l)).collect() }
/// The words a thread whose background work a restart stopped goes on with (`carry_on`).
pub fn bg_lost_text(titles: &[String]) -> String {
    let list = titles.iter().map(|t| format!("\u{201C}{}\u{201D}", t.chars().take(120).collect::<String>())).collect::<Vec<_>>().join(", ");
    format!("{CARRY_BG} {list}. Nothing more will come from it: run what is still needed again (for a job longer than a few minutes, Backplane's work_run, which survives a restart and says when it ends), then carry on.")
}
pub const CARRY_BG: &str = "[Backplane] Backplane restarted after your turn ended, and that stopped the background work you were waiting for:";

impl World {
    /// Threads at rest whose agent still has background work running (`bg_live`): what a restart would stop.
    /// O(live_bg_threads) via `bg_live_threads` index instead of scanning all threads in `DiskMap`.
    pub fn bg_waiting(&self) -> Vec<String> {
        let mut v: Vec<String> = self.bg_live_threads.iter()
            .filter(|th| self.threads.get(th.as_str()).is_some_and(|t| t.turn != "running"))
            .cloned()
            .collect();
        v.sort();
        v
    }
    fn update_bg_live(&mut self, th: &str, val: &str) {
        if !bg_live(val).is_empty() {
            self.bg_live_threads.insert(th.to_string());
        } else {
            self.bg_live_threads.remove(th);
        }
    }
    fn update_bg_nonempty(&mut self, th: &str, val: &str) {
        if !val.trim().is_empty() {
            self.bg_nonempty.insert(th.to_string(), val.to_string());
        } else {
            self.bg_nonempty.remove(th);
        }
    }
    fn update_watch_nonempty(&mut self, th: &str, val: &str) {
        if !val.trim().is_empty() {
            self.watch_nonempty.insert(th.to_string(), val.to_string());
        } else {
            self.watch_nonempty.remove(th);
        }
    }
    fn rebuild_bg_live(&mut self) {
        self.bg_live_threads.clear();
        self.bg_nonempty.clear();
        for (k, v) in self.st.entries_with_prefix("bg.") {
            if let Some(th) = k.strip_prefix("bg.") {
                if !bg_live(&v).is_empty() {
                    self.bg_live_threads.insert(th.to_string());
                }
                if !v.trim().is_empty() {
                    self.bg_nonempty.insert(th.to_string(), v);
                }
            }
        }
    }
    pub(crate) fn rebuild_work_and_parent_indexes(&mut self) {
        self.rebuild_bg_live();
        self.watch_nonempty.clear();
        for (k, v) in self.st.entries_with_prefix("watch.") {
            if let Some(th) = k.strip_prefix("watch.") {
                if !v.trim().is_empty() {
                    self.watch_nonempty.insert(th.to_string(), v);
                }
            }
        }
        self.parent_overrides.clear();
        for (k, v) in self.st.entries_with_prefix("thread.parent.") {
            if let Some(th) = k.strip_prefix("thread.parent.") {
                self.parent_overrides.insert(th.to_string(), v);
            }
        }
    }
    fn update_active_lock(&mut self, name: &str, val: &str) {
        if !super::lockrec::Lock::read(val).idle() {
            self.active_locks.insert(name.to_string());
        } else {
            self.active_locks.remove(name);
        }
    }
    pub(crate) fn rebuild_active_locks(&mut self) {
        self.active_locks.clear();
        for name in super::bg::lines(&self.setting("locks.names")) {
            if !super::lockrec::Lock::read(&self.setting(&format!("lock.{name}"))).idle() {
                self.active_locks.insert(name);
            }
        }
    }
    pub fn active_lock_names(&self) -> impl Iterator<Item = &str> {
        self.active_locks.iter().map(String::as_str)
    }
    pub(crate) fn rebuild_running_threads(&mut self) {
        self.running_threads.clear();
        for (id, t) in &self.threads {
            if t.turn == "running" {
                self.running_threads.insert(id.clone());
            }
        }
    }
    pub fn running_count(&self) -> usize { self.running_threads.len() }
    pub fn running_thread_ids(&self) -> impl Iterator<Item = &str> {
        self.running_threads.iter().map(String::as_str)
    }
    pub fn seen(&self) -> usize { self.seen }
    /// The bot a thread belongs to ("" for a thread that is no bot's).
    pub fn bot(&self, th: &str) -> &str { self.bot_of.get(th).map(String::as_str).unwrap_or("") }
    pub fn setting(&self, k: &str) -> std::borrow::Cow<'_, str> { self.st.get(k).unwrap_or(std::borrow::Cow::Borrowed("")) }

    /// Catch up with the store (whole lines past what was seen). A cheap substring test skips lines no rule reads.
    fn ckpt_path(store: &Store) -> std::path::PathBuf { crate::ckpt::dir(store.path()).join("agents.json") }
    /// The saved world (ckpt/agents.json) when it is of this log; `sync` folds what is past it.
    pub fn load(store: &Store) -> Option<World> {
        let mut w: World = crate::ckpt::load_json(&Self::ckpt_path(store), store, crate::ckpt::stamps::AGENTS, |w: &World| w.seen)?;
        crate::ckpt::saved("agents", w.seen);
        if crate::ckpt::check_on() { let (s, n, a) = (store.clone(), w.seen, serde_json::to_value(&w).unwrap_or_default()); std::thread::spawn(move || { let mut f = World::default(); let _ = f.sync_to(&s, n); crate::ckpt::check("agents world", a, serde_json::to_value(&f).unwrap_or_default()) }); }
        if w.st.len() > 2_000 { let _ = w.st.compact_to(&crate::ckpt::dir(store.path()).join("agents_st.bin")); }
        w.rebuild_work_and_parent_indexes();
        w.rebuild_active_locks();
        w.rebuild_running_threads();
        Some(w)
    }
    /// Save what is folded (the log lines `seen` covers, which the caller's `sync` has just brought up to date).
    pub fn save(&self, store: &Store) { if crate::ckpt::due("agents", self.seen) { crate::ckpt::save_json(&Self::ckpt_path(store), store, self.seen, crate::ckpt::stamps::AGENTS, self); crate::ckpt::saved("agents", self.seen) } }
    /// Advance `ckpt/agents.json` off-lock by loading the existing on-disk checkpoint,
    /// folding only the tail lines up to `target_lines`, and saving atomically.
    /// Returns `true` if a valid checkpoint was found on disk (and advanced if needed),
    /// or `false` if no valid checkpoint exists on disk (caller falls back to an in-memory snapshot).
    pub fn advance_checkpoint(store: &Store, home: &str, target_lines: usize) -> bool {
        let Some(mut w) = crate::ckpt::load_json::<World>(
            &Self::ckpt_path(store),
            store,
            crate::ckpt::stamps::AGENTS,
            |w: &World| w.seen,
        ) else {
            return false;
        };
        w.home = home.to_string();
        let target = target_lines.min(store.len());
        if w.seen < target {
            if let Err(e) = w.sync_to(store, target) {
                eprintln!("checkpoint: agents advance fold failed: {e:#}");
                return false;
            }
        }
        w.save(store);
        true
    }
    pub fn sync(&mut self, store: &Store) -> Result<()> { self.sync_to(store, store.len()) }
    /// Fold lines pre-read outside `agents.world` starting at 0-based `from`.
    pub fn apply_preloaded(&mut self, store: &Store, from: usize, lines: &[String]) {
        let end = from + lines.len();
        if self.seen < from || self.seen >= end { return }
        let skip = self.seen - from;
        for (i, l) in lines[skip..].iter().enumerate() {
            store.fold(self.seen + i, l, |l| self.apply(l));
        }
        self.seen = end;
    }
    pub fn sync_to(&mut self, store: &Store, total: usize) -> Result<()> {
        while self.seen < total {
            let b = (self.seen + 4096).min(total);
            let from = self.seen; for (i, l) in store.range(from, b)?.iter().enumerate() { store.fold(from + i, l, |l| self.apply(l)) }
            self.seen = b;
        }
        Ok(())
    }

    pub fn apply(&mut self, line: &str) {
        let Some(t) = crate::session::event_type(line) else { return };
        const READ: &[&str] = &["WorktreeSkipped", "ThreadSettled", "ThreadUnsettled", "ThreadWoke", "LockChanged", "BotSet", "BotDeleted", "RoomSet", "RoomDeleted", "TurnQueued", "QueueTaken", "QueueRemoved", "QueueTakenOne", "ThreadParentSet", "ProjectRemoved", "ThreadLaunched", "TaskDelegated", "TaskStateSet", "TaskDelivered", "WorkSet", "AskOpened", "AskClosed", "ThreadRenamed", "ThreadProjectSet", "ProjectCreated", "ThreadCreated", "WorktreeSet", "ProviderSet", "ModesSet", "SessionSet", "TurnChanged", "MessagePosted", "ActivityLogged", "UsageSet", "SettingSet", "TurnUsage", "ThreadArchived", "ThreadDeleted", "ThreadForked", "QueueTaken", "TurnQueued", "ThreadWoke"];
        if !READ.contains(&t) { return }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let g = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        if let Some(x) = self.threads.get_mut(&g("thread")) { x.act = x.act.max(v.get("at").and_then(Value::as_u64).unwrap_or(0)) } // Refs.t.act: the thread's newest event
        match t {
            "ProjectCreated" => { self.roots.insert(g("id"), g("root")); self.projects.insert(g("id"), (g("title"), false)); }
            "TurnQueued" => { let (th, m) = (g("thread"), g("msg")); if m.starts_with("handoff:") { self.handoffs.entry(th.clone()).or_default().push((m.clone(), g("text"))) } self.queued.entry(th).or_default().push(m) }
            "QueueTaken" => { let th = g("thread"); self.queued.remove(&th); self.handoffs.remove(&th); }
            "QueueRemoved" | "QueueTakenOne" => { let m = g("msg"); if let Some(q) = self.queued.get_mut(&g("thread")) { q.retain(|x| *x != m) } if let Some(q) = self.handoffs.get_mut(&g("thread")) { q.retain(|x| x.0 != m) } }
            "ThreadParentSet" => { let id = g("id"); let parent = g("parent"); self.parents.insert(id.clone(), parent.clone()); self.parent_overrides.insert(id.clone(), parent.clone()); self.st.insert(format!("thread.parent.{id}"), parent); } // the newest move wins over an older thread.parent setting (Tree.raw reads the setting first)
            "ProjectRemoved" => if let Some(p) = self.projects.get_mut(&g("id")) { p.1 = true },
            "BotSet" => { let th = g("thread"); if !th.is_empty() { self.bot_of.insert(th.clone(), g("id")); } let old = self.bots.get(&g("id")).cloned(); let (name, thread, _) = old.unwrap_or_default(); self.bots.insert(g("id"), (if g("name").is_empty() { name } else { g("name") }, if th.is_empty() { thread } else { th }, false)); }
            "BotDeleted" => { let e = self.bots.entry(g("id")).or_default(); e.2 = true; }
            "RoomSet" => { let id = g("id"); let gone = self.rooms.get(&id).map_or(true, |r| r.1); let e = self.rooms.entry(id.clone()).or_default(); if !g("name").is_empty() { e.0 = g("name") } e.1 = false;
                match v.get("ephemeral").and_then(Value::as_bool) { Some(true) => { self.eph_rooms.insert(id); } Some(false) => { self.eph_rooms.remove(&id); } None => if gone { self.eph_rooms.remove(&id); } } }
            "RoomDeleted" => { let e = self.rooms.entry(g("id")).or_default(); e.1 = true; }
            "ThreadLaunched" => { self.launched.insert(g("id"), (g("by"), v.get("report").and_then(Value::as_bool).unwrap_or(true))); }
            "TaskDelegated" => { self.tasks.insert(g("task"), Tk { parent: g("parent"), child: g("child"), depth: v.get("depth").and_then(Value::as_u64).unwrap_or(0), state: "queued".into(), provider: g("provider"), model: g("model"), ..Default::default() }); }
            "TaskStateSet" => if let Some(k) = self.tasks.get_mut(&g("task")) { if !k.terminal() { k.state = g("state") } k.summary = g("summary") }, // Task.step: a terminal state sticks; the summary is replaced
            "TaskDelivered" => if let Some(k) = self.tasks.get_mut(&g("task")) { k.delivered = true },
            "ThreadCreated" => { let id = g("id"); let title = g("title"); let hw = has_hardware_intent(&title); self.running_threads.remove(&id); self.threads.insert(id, T { act: v.get("at").and_then(Value::as_u64).unwrap_or(0), project: g("project"), title, provider: g("provider"), model: g("model"), worktree: g("worktree"), env: g("env"), branch: g("branch"), runtime: "full-access".into(), interaction: "default".into(), turn: "idle".into(), hardware_intent: hw, ..Default::default() }); }
            "WorktreeSet" => if let Some(x) = self.threads.get_mut(&g("id")) { x.worktree = g("worktree"); x.wt_skipped = false },
            "WorktreeSkipped" => if let Some(x) = self.threads.get_mut(&g("id")) { x.worktree.clear(); x.wt_skipped = true },
            "ProviderSet" => { // State.switch.n: the old provider's session is kept as `session.<th>.<old>` and the new provider's is taken
                let th = g("id");
                if let Some(x) = self.threads.get_mut(&th) {
                    self.st.insert(format!("session.{th}.{}", x.provider), x.session.clone());
                    x.session = self.st.get(&format!("session.{th}.{}", g("provider"))).map(|v| v.into_owned()).unwrap_or_default();
                    x.provider = g("provider"); x.model = g("model");
                }
            }
            "ModesSet" => if let Some(x) = self.threads.get_mut(&g("id")) { x.runtime = g("runtime"); x.interaction = g("interaction"); x.model = g("model") },
            "SessionSet" => if let Some(x) = self.threads.get_mut(&g("id")) { x.session = g("session") },
            "ThreadRenamed" => if let Some(x) = self.threads.get_mut(&g("id")) { let title = g("title"); if has_hardware_intent(&title) { x.hardware_intent = true; } x.title = title },
            "ThreadProjectSet" => if let Some(x) = self.threads.get_mut(&g("id")) { x.project = g("project"); x.env = "local".into(); x.branch.clear(); x.worktree.clear(); x.wt_skipped = false; x.session.clear(); },
            "AskOpened" => { self.asks.insert(g("id"), Ask { thread: g("thread"), kind: g("kind"), tool: g("tool"), detail: g("detail"), options: g("options") }); }
            "AskClosed" => if let Some(a) = self.asks.remove(&g("id")) { if a.kind == "approval" && g("answer") == "session" && !never_auto_approve(&a.tool) { self.sessions.insert((a.thread, a.tool)); } },
            // an archive is read as a manual settle (state/mod.rs says why); what the thread held goes as before, until it is brought back
            "ThreadArchived" => if let Some(x) = self.threads.get_mut(&g("id")) { x.archived = v.get("archived").and_then(Value::as_bool).unwrap_or(false); if x.archived { x.settled = true; x.last_assistant = String::new(); } },
            "ThreadDeleted" => if let Some(x) = self.threads.get_mut(&g("id")) { x.deleted = true; x.last_assistant = String::new(); },
            "ThreadSettled" => if let Some(x) = self.threads.get_mut(&g("id")) { x.settled = true; x.last_assistant = String::new(); },
            "ThreadUnsettled" | "ThreadWoke" => if let Some(x) = self.threads.get_mut(&g("id")) { x.settled = false; x.archived = false },
            "TurnChanged" => { let th = g("thread"); if let Some(x) = self.threads.get_mut(&th) { let st = g("state"); if st == "running" && x.turn != "running" { x.running_at = v.get("at").and_then(Value::as_u64).unwrap_or(0); x.why.clear() } if st == "running" { self.running_threads.insert(th); } else { self.running_threads.remove(&th); } x.turn = st } },
            "MessagePosted" => if let Some(x) = self.threads.get_mut(&g("thread")) {
                x.newest = g("msg");
                if v.get("role").and_then(Value::as_str) == Some("user") { // Lr.said: what a thread has written to others since its newest user message
                    let (th, from) = (g("thread"), g("msg").strip_prefix("t:").and_then(|r| r.split(':').next()).unwrap_or("").to_string());
                    self.said_to.remove(&th);
                    if !from.is_empty() && from != th && !g("msg").contains(":lr-") { self.said_to.entry(from).or_default().insert(th); }
                }
                if g("msg").contains(":td-") { self.td_msgs.insert(g("msg")); } // Task.holds: the task results a thread already holds
                if v.get("role").and_then(Value::as_str) == Some("assistant") { x.has_assistant = true; x.last_assistant = g("text").chars().take(2000).collect(); } // Task.last
                x.carry_text_last = v.get("role").and_then(Value::as_str) == Some("user") && g("text").starts_with(CARRY_TEXT);
                if v.get("role").and_then(Value::as_str) == Some("user") {
                    x.last_user = g("msg");
                    if !x.hardware_intent && has_hardware_intent(&g("text")) {
                        x.hardware_intent = true;
                    }
                }
            },
            "ActivityLogged" => if let Some(x) = self.threads.get_mut(&g("thread")) {
                if g("tone") == "review" { self.reviews.entry(g("thread")).or_default().push((g("kind"), g("summary"), v.get("at").and_then(Value::as_u64).unwrap_or(0))) } // Idx.review: a thread's review ops, in order
                if g("tone") == "error" && !matches!(g("kind").as_str(), "restart") { x.why = g("summary").chars().take(600).collect() }
                x.newest = g("act"); if !matches!(g("kind").as_str(), "restart" | "account-start") { x.carry_text_last = false } },
            "UsageSet" => { let k = format!("usage.{}", g("thread")); let old = self.setting(&k).to_string(); let (u, w) = (v.get("used").and_then(Value::as_u64).unwrap_or(0), v.get("window").and_then(Value::as_u64).unwrap_or(0));
                let keep = |new: u64, old: u64| if new == 0 { old } else { new };
                let ps: Vec<u64> = old.split('/').map(num).collect(); self.st.insert(k, format!("{}/{}", keep(u, *ps.first().unwrap_or(&0)), keep(w, *ps.get(1).unwrap_or(&0)))); }
            "TurnUsage" => {
                let th = g("thread");
                if let Some(x) = self.threads.get_mut(&th) {
                    x.spent_nano = x.spent_nano.saturating_add(v.get("cost").and_then(Value::as_u64).unwrap_or(0));
                }
                self.st.insert(format!("tok.key.{th}"), g("key"));
                self.st.insert(format!("tok.basis.{th}"), g("basis"));
                // a turn's own usage (ACP's) says no basis and leaves the agent's as it was
                if !g("basis").is_empty() { self.bases.insert(format!("{th}|{}", g("provider")), g("basis")); }
            }
            "LockChanged" => { let n = g("name"); let val = v.get("lock").map(Value::to_string).unwrap_or_default(); self.update_active_lock(&n, &val); self.st.insert(format!("lock.{n}"), val); let names = self.setting("locks.names").into_owned(); if !names.split('\n').any(|l| l == n) { let all = if names.is_empty() { n } else { format!("{names}\n{n}") }; self.st.insert("locks.names".into(), all); } }
            "WorkSet" => if g("kind") == "bg" || g("kind") == "watch" {
                let (kind, th, rows) = (g("kind"), g("thread"), g("rows"));
                if kind == "bg" {
                    self.update_bg_live(&th, &rows);
                    self.update_bg_nonempty(&th, &rows);
                } else {
                    self.update_watch_nonempty(&th, &rows);
                }
                self.st.insert(format!("{kind}.{th}"), rows);
            },
            "SettingSet" => { let k = g("key"); let val = g("value"); if tracked(&k) { self.st.insert(k.clone(), val.clone()); }
                if let Some(th) = k.strip_prefix("bg.") {
                    self.update_bg_live(th, &val);
                    self.update_bg_nonempty(th, &val);
                } else if let Some(th) = k.strip_prefix("watch.") {
                    self.update_watch_nonempty(th, &val);
                } else if let Some(th) = k.strip_prefix("thread.parent.") {
                    self.parent_overrides.insert(th.to_string(), val.clone());
                }
                // a new session's basis (lines.rs `init`, codex.rs thread.started) is the agent's that runs the thread now
                if let Some(th) = k.strip_prefix("tok.basis.") { if let Some(t) = self.threads.get(th) { self.bases.insert(format!("{th}|{}", t.provider), val); } } if k.starts_with("work.deadline.") { if g("value").is_empty() { self.deadlines.remove(&k); } else { self.deadlines.insert(k); } } }
            _ => {}
        }
    }

    /// Where a thread's agent works: its worktree, else its project's folder (Hub.cwd).
    /// Task.depth: how deep a thread's delegation chain is (0 for a thread nobody delegated).
    pub fn depth(&self, th: &str) -> u64 { self.tasks.values().find(|k| k.child == th).map_or(0, |k| k.depth) }
    /// Mcp.project.find: a live project by id or name (any case).
    pub fn project_find(&self, name: &str) -> Option<String> {
        let n = name.trim().to_lowercase(); if n.is_empty() { return None }
        self.projects.iter().find(|(id, (title, removed))| !*removed && (id.to_lowercase() == n || title.to_lowercase() == n)).map(|(id, _)| id.clone())
    }
    /// Queue.waiting: a real message waits (handed-over context alone never starts a turn).
    pub fn queue_waiting(&self, th: &str) -> bool { self.queued.get(th).map_or(false, |q| q.iter().any(|m| !m.starts_with("handoff:"))) }
    /// Tree.raw: a thread's parent as saved (the setting thread.parent.<id> overrides; empty is detached).
    pub fn tree_raw(&self, id: &str) -> String { let k = format!("thread.parent.{id}"); if let Some(v) = self.st.get(&k) { v.into_owned() } else { self.parents.get(id).cloned().unwrap_or_default() } }
    /// Tree.chain(63, raw(parent), parent): the launcher's ancestry ends within 63 steps and never returns to it.
    pub fn tree_chain_ok(&self, launcher: &str) -> bool {
        let mut cur = self.tree_raw(launcher);
        for _ in 0..63 { if cur.is_empty() { return true } if cur == launcher { return false } cur = self.tree_raw(&cur) }
        cur.is_empty()
    }
    /// Work.ready: the thread has no running work of its own (background or watched rows, tasks it delegated that still run).
    pub fn ready(&self, th: &str) -> bool { self.work(th).0 == 0 && !self.queue_waiting(th) && !self.tasks.values().any(|k| k.parent == th && !k.terminal()) }
    pub fn cwd(&self, th: &str) -> String {
        let Some(t) = self.threads.get(th) else { return String::new() };
        // a bot's own thread works in `<home>/bots/<bot>`, whatever a WorktreeSet once said (never a folder made elsewhere)
        if let Some(b) = self.bot_of.get(th) { if !self.home.is_empty() && crate::bots::rpc::safe_id(b) && self.bots.get(b).map_or(false, |x| x.1 == th) { let d = crate::bots::relocate::root(std::path::Path::new(&self.home)).join(b); let _ = std::fs::create_dir_all(&d); return d.to_string_lossy().into_owned() } }
        // a hardware thread works in the main checkout for its design files; its worktree has its code (agents/design.rs)
        if !t.worktree.is_empty() && self.setting(&format!("kicad.main.{th}")) == "on" { let r = self.roots.get(&t.project).cloned().unwrap_or_default(); if !r.is_empty() { return r } }
        if !t.worktree.is_empty() { t.worktree.clone() } else { self.roots.get(&t.project).cloned().unwrap_or_default() }
    }
    /// Work.busy (without delegated tasks, which this module does not run): the thread's background and watched rows, ended ones included
    /// (their outcome is still owed), and what they are called.
    pub fn work(&self, th: &str) -> (usize, Vec<String>) {
        let rows: Vec<String> = super::bg::lines(&self.setting(&format!("bg.{th}"))).into_iter().chain(super::bg::lines(&self.setting(&format!("watch.{th}")))).collect();
        (rows.len(), rows.iter().map(|l| super::bg::work_title(l)).collect())
    }
    pub fn running(&self, th: &str) -> bool { self.threads.get(th).map_or(false, |t| t.turn == "running") }
    pub fn spent_nano(&self, th: &str) -> u64 { self.threads.get(th).map_or(0, |t| t.spent_nano) }

    /// The thread's slice for `Cx`.
    pub fn cx(&self, th: &str) -> Cx {
        let u = self.setting(&format!("usage.{th}")); let ps: Vec<u64> = u.split('/').map(num).collect();
        let t = self.threads.get(th).cloned().unwrap_or_default();
        Cx { thread: th.into(), running: t.turn == "running", session: t.session, model: t.model, think: self.setting("agent.thinking") == "on",
            used: *ps.first().unwrap_or(&0), window: *ps.get(1).unwrap_or(&0),
            tok_basis: self.bases.get(&format!("{th}|{}", t.provider)).cloned().unwrap_or_default(), tok_key: self.setting(&format!("tok.key.{th}")).into(), speed: self.setting(&format!("turn.speed.{th}")).into(),
            models: self.setting(&format!("turn.models.{th}")).into(), tok_epoch_set: !self.setting("tok.epoch").is_empty(), tok_recount_set: !self.setting("tok.recount").is_empty(),
            bg: super::bg::lines(&self.setting(&format!("bg.{th}"))), bg_text: self.setting(&format!("bg.{th}")).to_string(),
            deadlines: self.deadlines.iter().filter(|k| k.starts_with(&format!("work.deadline.{th}."))).cloned().collect(), timeout_setting: self.setting("work.timeout.seconds").to_string(), allowance: self.setting("allowance.claude").to_string(), default_account: true,
            limits: self.st.entries_with_prefix("limit.claude.").into_iter().collect(), seq: 0, fg_subs: Default::default(), live: vec![], live_v: String::new(), tier: self.setting(&format!("turn.tier.{th}")).into(), tier_want: String::new(), tier_why: String::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn th(turn: &str) -> T { T { turn: turn.into(), provider: "claude".into(), ..Default::default() } }
    // the GPUI "send is dropped" report: a hand-written log (json.dumps puts a space after the colon) must fold like a compact one, as Model does
    #[test] fn a_spaced_log_line_folds_like_a_compact_one() {
        let mut w = World::default();
        for l in [r#"{"$": "ProjectCreated", "id": "p1", "title": "ecc", "root": "/r", "at": 1}"#, r#"{"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "T", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": 1}"#] { w.apply(l) }
        assert!(w.threads.contains_key("t1"), "turn.start for t1 would be answered unknown thread otherwise");
        assert_eq!(w.threads["t1"].provider, "claude");
    }
    #[test] fn a_provider_switch_keeps_each_providers_session_a_b_a() { // State.switch.n
        let mut w = World::default();
        for l in [r#"{"$":"ThreadCreated","id":"t","project":"p","title":"T","provider":"claude","model":"","at":1}"#, r#"{"$":"SessionSet","id":"t","session":"S-claude","at":2}"#,
                  r#"{"$":"ProviderSet","id":"t","provider":"codex","model":"m","at":3}"#] { w.apply(l) }
        assert_eq!(w.threads["t"].session, "", "a provider never seen has no session: the new one starts fresh");
        w.apply(r#"{"$":"SessionSet","id":"t","session":"S-codex","at":4}"#);
        w.apply(r#"{"$":"ProviderSet","id":"t","provider":"claude","model":"","at":5}"#);
        assert_eq!((w.threads["t"].provider.as_str(), w.threads["t"].session.as_str()), ("claude", "S-claude"), "coming back resumes the first session");
        w.apply(r#"{"$":"ProviderSet","id":"t","provider":"codex","model":"m","at":6}"#);
        assert_eq!(w.threads["t"].session, "S-codex"); assert_eq!(w.setting("session.t.claude"), "S-claude");
    }
    // a thread run by Claude, then Codex, then Claude again: each agent takes up its own running totals, never the other's
    #[test] fn each_agent_keeps_its_own_token_basis_across_a_switch() {
        let mut w = World::default();
        for l in [r#"{"$":"ThreadCreated","id":"t","project":"p","title":"T","provider":"claude","model":"","at":1}"#,
                  r#"{"$":"SettingSet","key":"tok.basis.t","value":"c:0","at":2}"#,
                  r#"{"$":"TurnUsage","thread":"t","provider":"claude","model":"opus","key":"u1","input":1,"cread":0,"cwrite":0,"output":1,"reasoning":0,"cost":500,"known":"irwoc","basis":"c:500","at":3}"#,
                  r#"{"$":"ProviderSet","id":"t","provider":"codex","model":"m","at":4}"#,
                  r#"{"$":"SettingSet","key":"tok.basis.t","value":"x:S1:0/0/0/0/0","at":5}"#,
                  r#"{"$":"TurnUsage","thread":"t","provider":"codex","model":"m","key":"x:S1:9/1","input":9,"cread":0,"cwrite":0,"output":1,"reasoning":0,"cost":0,"known":"irwo","basis":"x:S1:9/0/0/1/0/0","at":6}"#,
                  r#"{"$":"ProviderSet","id":"t","provider":"antigravity","model":"gemini-4-neon","at":7}"#,
                  r#"{"$":"TurnUsage","thread":"t","provider":"antigravity","model":"gemini-4-neon","key":"t:A:8:5/1","input":5,"cread":0,"cwrite":0,"output":1,"reasoning":0,"cost":30,"known":"irwoce","at":8}"#,
                  r#"{"$":"ProviderSet","id":"t","provider":"claude","model":"","at":9}"#] { w.apply(l) }
        assert_eq!(w.cx("t").tok_basis, "c:500", "back on Claude: its session's cost so far, so the next result counts only its own turn");
        w.apply(r#"{"$":"ProviderSet","id":"t","provider":"codex","model":"m","at":10}"#);
        assert_eq!(w.cx("t").tok_basis, "x:S1:9/0/0/1/0/0", "back on Codex: its session's totals");
        assert_eq!(w.spent_nano("t"), 530, "spend counts every agent's turns");
    }
    #[test] fn a_turn_reads_its_threads_speed() { assert!(tracked("speed.t1") && tracked("turn.tier.t1"), "the speed dial's setting reaches the turn (agents/speed.rs)"); }
    #[test] fn carry_continues() { assert!(carry_will(&th("running"), "")); assert!(carry_will(&th("running"), "on")); }
    #[test] fn a_hardware_thread_works_in_the_main_checkout_and_its_offer_is_remembered() {
        assert!(tracked("kicad.main.t1") && tracked("kicad.offer.t1"));
        let mut w = World::default();
        w.roots.insert("p1".into(), "/r".into());
        w.threads.insert("t1".into(), T { project: "p1".into(), worktree: "/r/.backplane/worktrees/b".into(), ..Default::default() });
        assert_eq!(w.cwd("t1"), "/r/.backplane/worktrees/b", "an older worktree thread stays where it is");
        w.st.insert("kicad.main.t1".into(), "on".into());
        assert_eq!(w.cwd("t1"), "/r", "design files on main: the thread works in the main checkout");
    }
    #[test] fn carry_leaves_idle() { for s in ["completed", "idle", "failed", "interrupted"] { assert!(!carry_will(&th(s), "on")) } }
    #[test] fn carry_every_provider_that_resumes() {
        for p in CARRIES { let mut t = th("running"); t.provider = p.into(); t.session = "S".into(); assert!(carry_will(&t, "on"), "{p}"); if p != "claude" { assert!(super::super::providers::driver(p).is_some(), "{p} is run here"); t.session.clear(); assert!(!carry_will(&t, "on"), "{p} has nothing to resume") } }
        let mut t = th("running"); t.provider = "nonesuch".into(); t.session = "S".into(); assert!(!carry_will(&t, "on"));
    }
    #[test] fn background_work_left_running_is_named() {
        assert_eq!(bg_live(&format!("b1\tmeasuring\tc1\tRail widths\tshell\n{}", super::super::bg::line("b2", &format!("{}completed", super::super::bg::ENDED)))), ["Rail widths"]);
        assert!(bg_live("").is_empty());
        let t = bg_lost_text(&["Rail widths".into()]); assert!(t.starts_with(CARRY_BG) && t.contains("\u{201C}Rail widths\u{201D}") && t.contains("work_run"), "{t}");
    }
    #[test] fn carry_off_nothing() { assert!(!carry_will(&th("running"), "off")); }
    #[test] fn carry_once() { let mut t = th("running"); t.carry_text_last = true; assert!(!carry_will(&t, "on")); }
    #[test] fn carry_skips_archived() { let mut t = th("running"); t.archived = true; assert!(!carry_will(&t, "on")); t.archived = false; t.deleted = true; assert!(!carry_will(&t, "on")); }
    // law carry_twice_once: carrying on twice in a row carries on once (the second restart finds the continue message newest, past the restart note)
    #[test] fn carry_twice_once() {
        let mut w = World::default();
        for l in [r#"{"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#, r#"{"$":"MessagePosted","thread":"t","msg":"m","role":"user","text":"go","at":3}"#, r#"{"$":"TurnChanged","thread":"t","state":"running","at":3}"#] { w.apply(l) }
        assert!(carry_will(&w.threads["t"], "on"));
        for l in [format!(r#"{{"$":"MessagePosted","thread":"t","msg":"c","role":"user","text":"{} x","at":4}}"#, CARRY_TEXT), r#"{"$":"ActivityLogged","thread":"t","act":"r","tone":"info","kind":"restart","summary":"Continuing","at":4}"#.to_string()] { w.apply(&l) }
        assert!(!carry_will(&w.threads["t"], "on"));
    }
    #[test] fn a_thread_is_folded_from_its_events() {
        let mut w = World::default();
        for l in [r#"{"$":"ProjectCreated","id":"p","title":"x","root":"/r","at":1}"#, r#"{"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#,
            r#"{"$":"TurnChanged","thread":"t","state":"running","at":3}"#, r#"{"$":"SessionSet","id":"t","session":"S","at":3}"#, r#"{"$":"UsageSet","thread":"t","used":5,"window":0,"at":3}"#, r#"{"$":"UsageSet","thread":"t","used":0,"window":9,"at":3}"#] { w.apply(l) }
        assert_eq!(w.cwd("t"), "/r"); assert!(w.running("t")); let c = w.cx("t"); assert_eq!((c.session.as_str(), c.used, c.window), ("S", 5, 9));
    }
    #[test] fn unread_event_kinds_are_skipped_without_parsing() { let mut w = World::default(); w.apply(r#"{"$":"RoomPosted","x":1}"#); w.apply("not json"); assert!(w.threads.is_empty()); }
    #[test] fn a_bots_thread_always_works_in_the_homes_bots_folder() {
        let home = crate::plat::tmp::uncreated("botcwd");
        let mut w = World::default(); w.home = home.to_string_lossy().into_owned();
        w.apply(r#"{"$":"ThreadCreated","id":"t","project":"","title":"Bub","provider":"claude","model":"","worktree":"","at":1}"#);
        w.apply(r#"{"$":"BotSet","id":"bub","name":"Bub","thread":"t","look":1,"persona":"","at":2}"#);
        w.apply(r#"{"$":"WorktreeSet","id":"t","branch":"","worktree":"/elsewhere/lanes/bub","at":3}"#);
        assert_eq!(w.cwd("t"), home.join("bots").join("bub").to_string_lossy()); assert!(home.join("bots/bub").is_dir());
    }
    #[test] fn thread_project_set_moves_chat_and_clears_worktree_and_session() {
        let mut w = World::default();
        for l in [
            r#"{"$":"ProjectCreated","id":"p1","title":"P","root":"/r","at":1}"#,
            r#"{"$":"ThreadCreated","id":"c1","project":"chats","title":"Quick","env":"local","branch":"","worktree":"/home/u/chats/c1","provider":"claude","model":"","at":2}"#,
            r#"{"$":"SessionSet","id":"c1","session":"S1","at":3}"#,
        ] { w.apply(l); }
        assert_eq!(w.cwd("c1"), "/home/u/chats/c1");
        w.apply(r#"{"$":"ThreadProjectSet","id":"c1","project":"p1","at":4}"#);
        assert_eq!(w.threads["c1"].project, "p1");
        assert_eq!(w.threads["c1"].worktree, "");
        assert_eq!(w.threads["c1"].session, "");
        assert_eq!(w.cwd("c1"), "/r");
    }
    #[test] fn bg_waiting_10k_threads_diskmap_parity_and_bench() {
        let dir = crate::plat::tmp::dir("world-bg-waiting-10k");
        let s = Store::open(&dir.join("events.jsonl")).unwrap();
        let mut lines = Vec::with_capacity(20_010);
        for i in 0..10_000u64 {
            lines.push(serde_json::json!({"$":"ThreadCreated","id":format!("t-{i:05}"),"project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1 + i}).to_string());
            lines.push(serde_json::json!({"$":"SettingSet","key":format!("usage.t-{i:05}"),"value":"100/200000","at":1 + i}).to_string());
        }
        // Only 2 threads have live bg work (1 resting, 1 running); 1 has ended bg work.
        lines.push(serde_json::json!({"$":"WorkSet","kind":"bg","thread":"t-00042","rows":"b1\tmeasuring\tc1\tBuild\tshell","at":20_001}).to_string());
        lines.push(serde_json::json!({"$":"WorkSet","kind":"bg","thread":"t-05000","rows":"b2\trunning\tc2\tTest\tshell","at":20_002}).to_string());
        lines.push(serde_json::json!({"$":"TurnChanged","thread":"t-05000","state":"running","at":20_003}).to_string());
        lines.push(serde_json::json!({"$":"WorkSet","kind":"bg","thread":"t-09999","rows":super::super::bg::line("b3", &format!("{}completed", super::super::bg::ENDED)),"at":20_004}).to_string());
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        s.append_many(&refs).unwrap();

        let mut w = World::default();
        w.sync(&s).unwrap();
        // Compact DiskMap as World::load does in production
        w.st.compact_to(&dir.join("agents_st.bin")).unwrap();
        w.rebuild_bg_live();

        // Baseline: old full-threads DiskMap scan
        let t_old = std::time::Instant::now();
        let mut old_v: Vec<String> = w.threads.iter()
            .filter(|(th, t)| t.turn != "running" && !bg_live(&w.setting(&format!("bg.{th}"))).is_empty())
            .map(|(th, _)| th.clone())
            .collect();
        old_v.sort();
        let old_ms = t_old.elapsed().as_secs_f64() * 1000.0;

        // New: O(live_bg_threads) indexed bg_waiting()
        let t_new = std::time::Instant::now();
        let new_v = w.bg_waiting();
        let new_ms = t_new.elapsed().as_secs_f64() * 1000.0;

        assert_eq!(new_v, vec!["t-00042".to_string()]);
        assert_eq!(new_v, old_v);

        // Clearing bg work removes it from the index
        w.apply(&serde_json::json!({"$":"WorkSet","kind":"bg","thread":"t-00042","rows":"","at":20_010}).to_string());
        assert!(w.bg_waiting().is_empty());

        eprintln!(
            "PERF_BG_WAITING_10K (10,000 threads, compacted DiskMap): old_scan={old_ms:.3}ms | new_indexed={new_ms:.4}ms ({:.1}x)",
            old_ms / new_ms.max(0.0001)
        );
    }
    #[test] fn active_locks_and_running_threads_10k_parity_and_bench() {
        use super::super::lockrec::{Lock, Party};
        let dir = crate::plat::tmp::dir("world-locks-running-10k");
        let s = Store::open(&dir.join("events.jsonl")).unwrap();
        let mut lines = Vec::with_capacity(11_000);
        for i in 0..10_000u64 {
            lines.push(serde_json::json!({"$":"ThreadCreated","id":format!("t-{i:05}"),"project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1 + i}).to_string());
        }
        // 3 running threads out of 10,000
        for id in ["t-00010", "t-04321", "t-09990"] {
            lines.push(serde_json::json!({"$":"TurnChanged","thread":id,"state":"running","at":20_000}).to_string());
        }
        // 500 historical idle locks + 2 active locks (1 held, 1 with holder+waiter)
        let idle = Lock::default();
        for i in 0..500u64 {
            let name = format!("hist-lock-{i:04}");
            let mut held = Lock::default();
            held.acquire(Party { id: format!("t-{i:05}"), kind: "thread".into(), thread: format!("t-{i:05}"), note: "n".into(), since: 100, lease: 200 });
            lines.push(serde_json::json!({"$":"LockChanged","name":name,"lock":held.json(),"at":20_001 + i}).to_string());
            lines.push(serde_json::json!({"$":"LockChanged","name":name,"lock":idle.json(),"at":21_001 + i}).to_string());
        }
        let mut active1 = Lock::default();
        active1.acquire(Party { id: "t-00010".into(), kind: "thread".into(), thread: "t-00010".into(), note: "build".into(), since: 30_000, lease: 31_200 });
        active1.ready = true;
        let mut active2 = Lock::default();
        active2.acquire(Party { id: "pid:999".into(), kind: "client".into(), thread: String::new(), note: "land".into(), since: 30_001, lease: 30_091 });
        active2.acquire(Party { id: "t-04321".into(), kind: "thread".into(), thread: "t-04321".into(), note: "wait".into(), since: 30_002, lease: 0 });
        lines.push(serde_json::json!({"$":"LockChanged","name":"live-build","lock":active1.json(),"at":30_000}).to_string());
        lines.push(serde_json::json!({"$":"LockChanged","name":"live-land","lock":active2.json(),"at":30_001}).to_string());

        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        s.append_many(&refs).unwrap();

        let mut w = World::default();
        w.sync(&s).unwrap();
        w.st.compact_to(&dir.join("agents_st.bin")).unwrap();
        w.rebuild_active_locks();
        w.rebuild_running_threads();

        // Parity: active locks vs full scan
        let mut old_locks: Vec<(String, Lock)> = super::super::bg::lines(&w.setting("locks.names"))
            .into_iter()
            .filter_map(|name| { let l = Lock::read(&w.setting(&format!("lock.{name}"))); (!l.idle()).then_some((name, l)) })
            .collect();
        old_locks.sort_by(|a, b| a.0.cmp(&b.0));

        let mut new_locks: Vec<(String, Lock)> = w.active_lock_names()
            .filter_map(|name| { let l = Lock::read(&w.setting(&format!("lock.{name}"))); (!l.idle()).then_some((name.to_string(), l)) })
            .collect();
        new_locks.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(new_locks, old_locks);
        assert_eq!(new_locks.len(), 2);

        // Parity: running threads vs full scan
        let old_running_n = w.threads.values().filter(|t| t.turn == "running").count();
        let mut old_running_ids: Vec<&str> = w.threads.iter().filter(|(_, t)| t.turn == "running").map(|(id, _)| id.as_str()).collect();
        old_running_ids.sort();
        let mut new_running_ids: Vec<&str> = w.running_thread_ids().collect();
        new_running_ids.sort();
        assert_eq!(w.running_count(), old_running_n);
        assert_eq!(new_running_ids, old_running_ids);
        assert_eq!(w.running_count(), 3);

        // Benchmark: 50 iterations of locks_tick snapshot
        let iters = 50usize;
        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            let mut out = Vec::new();
            for name in super::super::bg::lines(&w.setting("locks.names")) {
                let l = Lock::read(&w.setting(&format!("lock.{name}")));
                if !l.idle() { out.push((name, l)); }
            }
            std::hint::black_box(out);
        }
        let old_lock_us = t_old.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t_new = std::time::Instant::now();
        for _ in 0..iters {
            let mut out = Vec::new();
            for name in w.active_lock_names() {
                let l = Lock::read(&w.setting(&format!("lock.{name}")));
                if !l.idle() { out.push((name.to_string(), l)); }
            }
            std::hint::black_box(out);
        }
        let new_lock_us = t_new.elapsed().as_secs_f64() * 1e6 / iters as f64;

        // Benchmark: 200 iterations of devturns running scan
        let diters = 200usize;
        let t_dold = std::time::Instant::now();
        for _ in 0..diters {
            let n = w.threads.values().filter(|t| t.turn == "running").count();
            let wt = w.threads.iter().filter(|(_, t)| t.turn == "running").count();
            std::hint::black_box((n, wt));
        }
        let old_dev_us = t_dold.elapsed().as_secs_f64() * 1e6 / diters as f64;

        let t_dnew = std::time::Instant::now();
        for _ in 0..diters {
            let n = w.running_count();
            let wt = w.running_thread_ids().count();
            std::hint::black_box((n, wt));
        }
        let new_dev_us = t_dnew.elapsed().as_secs_f64() * 1e6 / diters as f64;

        // Mutating live state keeps both indices in sync
        w.apply(&serde_json::json!({"$":"LockChanged","name":"live-build","lock":idle.json(),"at":30_010}).to_string());
        assert_eq!(w.active_lock_names().count(), 1);
        w.apply(&serde_json::json!({"$":"TurnChanged","thread":"t-00010","state":"completed","at":30_011}).to_string());
        assert_eq!(w.running_count(), 2);

        eprintln!(
            "PERF_WORLD_LOCKS_DEVTURNS (10k threads, 500 idle + 2 active locks, compacted DiskMap):\n  locks_tick snapshot: old={old_lock_us:.1}us -> new={new_lock_us:.2}us ({:.1}x)\n  devturns scan:       old={old_dev_us:.1}us -> new={new_dev_us:.2}us ({:.1}x)",
            old_lock_us / new_lock_us.max(0.01),
            old_dev_us / new_dev_us.max(0.01),
        );
    }

    #[test]
    fn threads_json_indexed_12k_parity_and_bench() {
        let dir = crate::plat::tmp::dir("world-threads-json-12k");
        let mut w = World::default();
        // 12,212 threads + ~160k settings in compacted DiskMap (matching live agents_st.bin scale)
        w.apply(&serde_json::json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/r/p1","at":1}).to_string());
        for i in 0..12_212u64 {
            let tid = format!("t-{i:05}");
            w.apply(&serde_json::json!({"$":"ThreadCreated","id":tid,"project":"p1","title":format!("Thread {i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"opus","at":10 + i}).to_string());
            for k in 0..12u64 {
                w.st.insert(format!("usage.{tid}.k{k:02}"), format!("{i}/200000/padding-realistic-setting-value-{k}"));
            }
            if i >= 200 && i < 6_200 {
                // Historical cleared bg/watch + historical thread.parent keys (matching live agents_st.bin)
                w.st.insert(format!("bg.{tid}"), String::new());
                w.st.insert(format!("watch.{tid}"), String::new());
                if i % 2 == 0 {
                    w.st.insert(format!("thread.parent.{tid}"), format!("t-{:05}", i - 1));
                }
            }
        }
        // Parent links: t-00001 -> t-00000 via ThreadParentSet; t-00002 -> t-00000 then detached via SettingSet ""
        w.apply(&serde_json::json!({"$":"ThreadParentSet","id":"t-00001","parent":"t-00000","at":20_000}).to_string());
        w.apply(&serde_json::json!({"$":"ThreadParentSet","id":"t-00002","parent":"t-00000","at":20_001}).to_string());
        w.apply(&serde_json::json!({"$":"SettingSet","key":"thread.parent.t-00002","value":"","at":20_002}).to_string());
        // Active bg and watch work + cleared bg work
        w.apply(&serde_json::json!({"$":"WorkSet","kind":"bg","thread":"t-00010","rows":"b1\trunning\tc1\tCargo build\tshell","at":20_010}).to_string());
        w.apply(&serde_json::json!({"$":"WorkSet","kind":"watch","thread":"t-00010","rows":"w1\twatching\tc2\tPR checks\twatch","at":20_011}).to_string());
        w.apply(&serde_json::json!({"$":"WorkSet","kind":"bg","thread":"t-00011","rows":"b2\trunning\tc3\tTemp\tshell","at":20_012}).to_string());
        w.apply(&serde_json::json!({"$":"WorkSet","kind":"bg","thread":"t-00011","rows":"","at":20_013}).to_string());
        w.apply(&serde_json::json!({"$":"AskOpened","id":"a1","thread":"t-00012","kind":"input","tool":"ask_user","detail":"?","options":"","at":20_014}).to_string());

        // Simulate checkpoint reload: compact DiskMap to disk and rebuild secondary indexes
        w.st.compact_to(&dir.join("agents_st.bin")).unwrap();
        w.rebuild_work_and_parent_indexes();
        assert_eq!(w.bg_nonempty.len(), 1);
        assert_eq!(w.watch_nonempty.len(), 1);
        assert_eq!(w.parent_overrides.get("t-00001").map(String::as_str), Some("t-00000"));
        assert_eq!(w.parent_overrides.get("t-00002").map(String::as_str), Some(""));

        let sample_ids: Vec<String> = (0..200u64).map(|i| format!("t-{i:05}")).collect();

        // Reference (old) path: 3 full DiskMap prefix scans + work parsing while holding lock
        let run_old = |w: &World| -> Vec<serde_json::Value> {
            let mut asks_flags: HashMap<&str, (bool, bool)> = HashMap::new();
            for a in w.asks.values() {
                let e = asks_flags.entry(a.thread.as_str()).or_insert((false, false));
                if a.kind == "approval" { e.0 = true; }
                else if matches!(a.kind.as_str(), "input" | "plan" | "browser") { e.1 = true; }
            }
            let bg_map: HashMap<String, String> = w.st.entries_with_prefix("bg.")
                .into_iter().filter_map(|(k, v)| k.strip_prefix("bg.").map(|t| (t.to_string(), v))).collect();
            let watch_map: HashMap<String, String> = w.st.entries_with_prefix("watch.")
                .into_iter().filter_map(|(k, v)| k.strip_prefix("watch.").map(|t| (t.to_string(), v))).collect();
            let parent_ov: HashMap<String, String> = w.st.entries_with_prefix("thread.parent.")
                .into_iter().filter_map(|(k, v)| k.strip_prefix("thread.parent.").map(|t| (t.to_string(), v))).collect();
            let mut out = Vec::with_capacity(sample_ids.len());
            for id in &sample_ids {
                let wt = w.threads.get(id);
                let self_live = wt.is_some_and(|x| !x.deleted);
                let p_ref = parent_ov.get(id).or_else(|| w.parents.get(id)).map(String::as_str).unwrap_or("");
                let parent = if !p_ref.is_empty() && p_ref != id && self_live && w.threads.get(p_ref).is_some_and(|x| !x.deleted && x.project == "p1") { p_ref.to_string() } else { String::new() };
                let (busy, titles) = match (bg_map.get(id), watch_map.get(id)) {
                    (None, None) => (0, Vec::new()),
                    (bg, watch) => {
                        let work_rows: Vec<String> = super::super::bg::lines(bg.map(String::as_str).unwrap_or(""))
                            .into_iter().chain(super::super::bg::lines(watch.map(String::as_str).unwrap_or(""))).collect();
                        let b = work_rows.len();
                        let ti = work_rows.iter().map(|l| super::super::bg::work_title(l)).collect();
                        (b, ti)
                    }
                };
                let (ha, hi) = asks_flags.get(id.as_str()).copied().unwrap_or((false, false));
                let phase = if ha { "approval" } else if hi { "input" } else if busy > 0 { "monitoring" } else { "idle" };
                out.push(serde_json::json!({"id":id,"parent":parent,"phase":phase,"waiting":busy,"work":titles}));
            }
            out
        };

        // New path: O(1) indexed lock-hold snapshot + off-lock work parsing
        let run_new = |w: &World| -> (std::time::Duration, Vec<serde_json::Value>) {
            let t_lock = std::time::Instant::now();
            let mut asks_flags: HashMap<&str, (bool, bool)> = HashMap::new();
            for a in w.asks.values() {
                let e = asks_flags.entry(a.thread.as_str()).or_insert((false, false));
                if a.kind == "approval" { e.0 = true; }
                else if matches!(a.kind.as_str(), "input" | "plan" | "browser") { e.1 = true; }
            }
            let has_bg = !w.bg_nonempty.is_empty();
            let has_watch = !w.watch_nonempty.is_empty();
            let has_parent_ov = !w.parent_overrides.is_empty();
            let mut snaps = Vec::with_capacity(sample_ids.len());
            for id in &sample_ids {
                let wt = w.threads.get(id);
                let self_live = wt.is_some_and(|x| !x.deleted);
                let p_ref = if !has_parent_ov {
                    w.parents.get(id).map(String::as_str).unwrap_or("")
                } else {
                    w.parent_overrides.get(id).or_else(|| w.parents.get(id)).map(String::as_str).unwrap_or("")
                };
                let parent = if !p_ref.is_empty() && p_ref != id && self_live && w.threads.get(p_ref).is_some_and(|x| !x.deleted && x.project == "p1") { p_ref.to_string() } else { String::new() };
                let bg_raw = if has_bg { w.bg_nonempty.get(id).cloned() } else { None };
                let watch_raw = if has_watch { w.watch_nonempty.get(id).cloned() } else { None };
                let (ha, hi) = asks_flags.get(id.as_str()).copied().unwrap_or((false, false));
                snaps.push((parent, ha, hi, bg_raw, watch_raw));
            }
            let lock_dur = t_lock.elapsed();
            let mut out = Vec::with_capacity(sample_ids.len());
            for (id, (parent, ha, hi, bg_raw, watch_raw)) in sample_ids.iter().zip(snaps) {
                let (busy, titles) = match (bg_raw.as_deref(), watch_raw.as_deref()) {
                    (None, None) => (0, Vec::new()),
                    (bg, watch) => {
                        let work_rows: Vec<String> = super::super::bg::lines(bg.unwrap_or(""))
                            .into_iter().chain(super::super::bg::lines(watch.unwrap_or(""))).collect();
                        let b = work_rows.len();
                        let ti = work_rows.iter().map(|l| super::super::bg::work_title(l)).collect();
                        (b, ti)
                    }
                };
                let phase = if ha { "approval" } else if hi { "input" } else if busy > 0 { "monitoring" } else { "idle" };
                out.push(serde_json::json!({"id":id,"parent":parent,"phase":phase,"waiting":busy,"work":titles}));
            }
            (lock_dur, out)
        };

        let old_out = run_old(&w);
        let (_, new_out) = run_new(&w);
        assert_eq!(serde_json::Value::Array(new_out.clone()).to_string(), serde_json::Value::Array(old_out).to_string(), "indexed threads_json must match legacy byte-for-byte");
        assert_eq!(new_out[1]["parent"], "t-00000");
        assert_eq!(new_out[2]["parent"], "", "empty thread.parent.<id> must detach parent");
        assert_eq!(new_out[10]["phase"], "monitoring");
        assert_eq!(new_out[10]["waiting"], 2);
        assert_eq!(new_out[11]["waiting"], 0);
        assert_eq!(new_out[12]["phase"], "input");

        let iters = 20usize;
        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(run_old(&w));
        }
        let old_ms = t_old.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let mut new_lock_total = std::time::Duration::ZERO;
        let t_new = std::time::Instant::now();
        for _ in 0..iters {
            let (ld, out) = run_new(&w);
            new_lock_total += ld;
            std::hint::black_box(out);
        }
        let new_total_ms = t_new.elapsed().as_secs_f64() * 1e3 / iters as f64;
        let new_lock_ms = new_lock_total.as_secs_f64() * 1e3 / iters as f64;
        eprintln!(
            "PERF_THREADS_JSON_12K (12212 threads, {} settings in compacted DiskMap, 200 rows): old_lock_hold={old_ms:.3}ms -> new_lock_hold={new_lock_ms:.4}ms (total={new_total_ms:.4}ms, {:.1}x faster lock hold)",
            w.st.len(),
            old_ms / new_lock_ms.max(0.0001),
        );
    }
}
