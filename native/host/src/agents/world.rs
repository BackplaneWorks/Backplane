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
    matches!(tool, "settings_proposal" | "gmail_send" | "order_quote" | "order_ask" | "order_ask.typed" | "order_ask.pick" | "order_ask.stock")
        || tool.ends_with("__gmail_send")
        || tool.ends_with("gmail_send_email")
        || tool.ends_with("__order_quote")
        || tool.ends_with("__order_ask")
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
    /// its newest turn was stopped to go on (`failover`: another account, a reconnect, a wait for a reset), not ended
    #[serde(default)] pub goes_on: bool,
    /// settled and not woken since: nothing the hub does by itself (a report, a wake, a restart) starts it again
    #[serde(default)] pub settled: bool,
    /// Only a manual settle (including Archive) orders the thread's commands and delegated tasks to stop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub manual_settle: bool,
    /// its project was removed while it was there (ProjectRemoved): nothing the hub does by itself starts it, until the person writes to it or a button of theirs starts a turn (`USED`), the project is added again or
    /// it moves to another. Never a bot's own thread, nor one made after the removal
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub off: bool,
    /// its worktree job found no repository to branch (WorktreeSkipped): it runs in the project folder, an improvement thread too
    #[serde(default)] pub wt_skipped: bool,
    /// the thread it is a fork of (ThreadForked), "" for none
    #[serde(default)] pub fork_of: String,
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
pub struct Ask { pub thread: String, pub kind: String, pub tool: String, pub detail: String, pub options: String,
    /** its agent ended its turn on "awaiting person": the answer is a message that wakes the thread, so the card needs nothing in memory and outlives a restart */ #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub wake: bool }

/// Lazily populated `Arc<HashSet<String>>` snapshot of all active project threads (`project == None`)
/// so concurrent `agents.world.read()` callers hit the cache in O(1) with a single `Arc::clone`
/// instead of cloning thousands of thread IDs under lock.
#[derive(Default)]
struct ActivePageCache(std::sync::Mutex<Option<std::sync::Arc<std::collections::HashSet<String>>>>);
impl Clone for ActivePageCache {
    fn clone(&self) -> Self {
        let v = self.0.lock().ok().and_then(|g| g.clone());
        Self(std::sync::Mutex::new(v))
    }
}
impl ActivePageCache {
    #[inline]
    fn invalidate(&mut self) {
        if let Ok(slot) = self.0.get_mut() {
            *slot = None;
        }
    }
    fn get_or_build(
        &self,
        build: impl FnOnce() -> std::collections::HashSet<String>,
    ) -> std::sync::Arc<std::collections::HashSet<String>> {
        if let Ok(g) = self.0.lock() {
            if let Some(ref arc) = *g {
                return std::sync::Arc::clone(arc);
            }
        }
        let built = std::sync::Arc::new(build());
        if let Ok(mut g) = self.0.lock() {
            *g = Some(std::sync::Arc::clone(&built));
        }
        built
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct World { /** a thread's queued hand-overs (`handoff:*`), (msg, text): the conversation a switch or a fork owes the agent, which goes with its next turn */ #[serde(default)] pub handoffs: HashMap<String, Vec<(String, String)>>, pub home: String, pub bots: HashMap<String, (String, String, bool)>, pub rooms: HashMap<String, (String, bool)>, /** the bots' exchange rooms (bots/life.rs): a `#word` never names one */ #[serde(default)] pub eph_rooms: std::collections::HashSet<String>, pub bot_of: HashMap<String, String>, pub said_to: HashMap<String, std::collections::HashSet<String>>, pub reviews: HashMap<String, Vec<(String, String, u64)>>, pub queued: HashMap<String, Vec<String>>, pub parents: HashMap<String, String>, pub td_msgs: std::collections::HashSet<String>, pub launched: HashMap<String, (String, bool)>, pub projects: HashMap<String, (String, bool)>, pub tasks: HashMap<String, Tk>, pub deadlines: std::collections::HashSet<String>, pub asks: HashMap<String, Ask>, pub sessions: std::collections::HashSet<(String, String)>, /** boxed: a table keeps up to half its slots free, and a T is 500 bytes */ pub threads: HashMap<String, Box<T>>, pub roots: HashMap<String, String>, pub st: crate::ckpt::DiskMap, /** each agent's own token basis on a thread ("<thread>|<provider>": `tok.basis.` as that agent last left it): a thread switched Claude → Codex → Claude takes up Claude's running cost where it was, not Codex's totals */ #[serde(default)] pub bases: HashMap<String, String>, /** secondary index of threads with non-empty `bg_live(bg.<th >)` so `bg_waiting()` is O(live) instead of scanning every thread's DiskMap entry under `agents.world` */ #[serde(skip)] pub(crate) bg_live_threads: std::collections::HashSet<String>, /** secondary index of non-empty `bg.<th >` raw strings so `threads_json` never scans `DiskMap` under `agents.world` */ #[serde(skip)] pub(crate) bg_nonempty: HashMap<String, String>, /** secondary index of non-empty `watch.<th >` raw strings so `threads_json` never scans `DiskMap` under `agents.world` */ #[serde(skip)] pub(crate) watch_nonempty: HashMap<String, String>, /** secondary index of all `thread.parent.<th >` overrides (including empty `""` which detaches from `parents`) */ #[serde(skip)] pub(crate) parent_overrides: HashMap<String, String>, /** secondary index of non-idle named locks so `locks_tick`/`locks_extend`/`lock_of` are O(active) instead of scanning every historical lock in `locks.names` */ #[serde(skip)] pub(crate) active_locks: std::collections::HashSet<String>, /** secondary index of threads whose `turn == "running"` so `GET /dev/turns` is O(running) instead of scanning all threads twice */ #[serde(skip)] pub(crate) running_threads: std::collections::HashSet<String>, /** secondary index of live (non-archived, non-deleted) threads whose `turn == "failed"` so `account_retry_failed` is O(failed) instead of scanning all threads */ #[serde(skip)] pub(crate) failed_threads: std::collections::HashSet<String>, /** secondary index of `limit.claude.*` settings so `World::cx` never scans `DiskMap` under `agents.world` */ #[serde(skip)] pub(crate) claude_limits: HashMap<String, String>,     /** secondary index of `rule.*` settings so turn start and `rule_refusal` never scan `DiskMap` under `agents.world` */ #[serde(skip)] pub(crate) rules: HashMap<String, String>,
    /** secondary O(1) slug -> thread_ids index for live non-archived project threads (`refs::find`) */ #[serde(skip)] pub(crate) thread_slug_ready: bool,
    #[serde(skip)] pub(crate) thread_slug_index: HashMap<String, Vec<String>>,
    #[serde(skip)] thread_slug_of: HashMap<String, String>,
    /** secondary O(non_resting_project) index for `Agents::thread_page` (`want_settled == false`) */ #[serde(skip)] pub(crate) non_resting_project_ready: bool,
    #[serde(skip)] pub(crate) non_resting_project_threads: std::collections::HashSet<String>,
    #[serde(skip)] pub(crate) non_resting_by_project: HashMap<String, std::collections::HashSet<String>>,
    #[serde(skip)] non_resting_project_of: HashMap<String, String>,
    #[serde(skip)] pub(crate) resting_project_count: usize,
    #[serde(skip)] active_all_cache: ActivePageCache,
    seen: usize }

const KEYS: &[&str] = &["words.", "sandbox.", "halt.", "limits.", "task.budget.", "quota.stop.", "accounts.inventory", "account.thread.", "account.default.", "account.fallback.", "memory.agent.max", "far.launched.", "text.provider", "text.model", "lock.warning.", "locks.lease.minutes", "carry.wait.", "summary.", "rule.", "watch.", "thread.parent.", "bg.", "wait.", "work.timeout.seconds", "allowance.", "effort.", "speed.", "turn.tier.", "prompt.pick.", "buy.", "kicad.ipc", "order.enabled", "agent.lang", "tz.machine", "agent.thinking", "restart.continue", "restart.retry.", "provider.resume.", "tok.epoch", "tok.recount", "tok.basis.", "turn.speed.", "turn.models.", "limit.claude.", "ride.", "agy.", "session.", "launch.n.", "uber.bot", "bot.mode.", "kicad.main.", "kicad.offer.", "review.ro.", "restore.ask.", "order.pick.", "ask.sel.", "ask.last.", "work.last.", "plan.once.", "plan.ask.once."];
fn tracked(k: &str) -> bool { KEYS.iter().any(|p| k == *p || (p.ends_with('.') && k.starts_with(p))) || k.starts_with("usage.") || k.starts_with("tok.key.") || k.starts_with("harness.") }

/// `thread.used.<th>`: a turn began in a thread that rested since its project was removed (`T.off`), with no new message of the person's: a button started it (`Actor::commit`).
pub const USED: &str = "thread.used.";

pub const CARRY_TEXT: &str = "Backplane restarted while you were working. Continue where you left off.";

/// The providers a message can pick up where a cut turn stopped: each resumes its own session by id (a process per turn), Claude with `--resume`.
pub const CARRIES: [&str; 9] = ["claude", "codex", "grok", "muse", "antigravity", "opencode", "pi", "omp", "deepseek"];
/// A thread that may go on: the setting is on, it is live, has made progress since the last carry, and its agent can resume. One of the process-per-turn providers
/// needs a session to resume: with none the turn was cut before it began, and the note "continue where you left off" would reach an agent that knows nothing of it.
pub fn carry_may(t: &T, restart_continue: &str) -> bool {
    restart_continue != "off" && !t.archived && !t.deleted && !t.settled && !t.carry_text_last && CARRIES.contains(&t.provider.as_str()) && (t.provider == "claude" || !t.session.is_empty())
}
/// Carry.will: a turn the restart cut short carries on when it was running and may go on.
#[cfg(test)]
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
        let changed = if !val.trim().is_empty() {
            self.bg_nonempty.insert(th.to_string(), val.to_string()).is_none()
        } else {
            self.bg_nonempty.remove(th).is_some()
        };
        if changed {
            self.active_all_cache.invalidate();
        }
    }
    fn update_watch_nonempty(&mut self, th: &str, val: &str) {
        let changed = if !val.trim().is_empty() {
            self.watch_nonempty.insert(th.to_string(), val.to_string()).is_none()
        } else {
            self.watch_nonempty.remove(th).is_some()
        };
        if changed {
            self.active_all_cache.invalidate();
        }
    }
    fn rebuild_bg_live(&mut self) {
        self.bg_live_threads.clear();
        self.bg_nonempty.clear();
        self.active_all_cache.invalidate();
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
        self.claude_limits.clear();
        for (k, v) in self.st.entries_with_prefix("limit.claude.") {
            self.claude_limits.insert(k, v);
        }
        self.rules.clear();
        for (k, v) in self.st.entries_with_prefix("rule.") {
            self.rules.insert(k, v);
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
        self.failed_threads.clear();
        for (id, t) in &self.threads {
            if t.turn == "running" {
                self.running_threads.insert(id.clone());
            } else if t.turn == "failed" && !t.archived && !t.deleted {
                self.failed_threads.insert(id.clone());
            }
        }
    }
    /// Thread slug matching `agents::refs::thread_slug` (inlined here so `agents/world.rs` keeps its exact fold inputs).
    fn slug_of_inline(s: &str) -> String {
        let mut out = String::with_capacity(s.len().min(40));
        let mut dash = true;
        for c in s.chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c.to_ascii_lowercase());
                dash = false;
                if out.len() == 40 { break }
            } else if !dash {
                out.push('-');
                dash = true;
                if out.len() == 40 { break }
            }
        }
        while out.ends_with('-') { out.pop(); }
        out
    }
    fn thread_slug_inline(title: &str, id: &str) -> String {
        let s = Self::slug_of_inline(title);
        if s.is_empty() { Self::slug_of_inline(id) } else { s }
    }

    pub(crate) fn rebuild_thread_slug_index(&mut self) {
        self.thread_slug_index.clear();
        self.thread_slug_of.clear();
        for (id, t) in &self.threads {
            if t.project.is_empty() || t.archived || t.deleted { continue }
            let s = Self::thread_slug_inline(&t.title, id);
            self.thread_slug_of.insert(id.clone(), s.clone());
            self.thread_slug_index.entry(s).or_default().push(id.clone());
        }
        self.thread_slug_ready = true;
    }
    fn sync_thread_slug(&mut self, id: &str) {
        if !self.thread_slug_ready { return }
        let want = self.threads.get(id)
            .filter(|t| !t.project.is_empty() && !t.archived && !t.deleted)
            .map(|t| Self::thread_slug_inline(&t.title, id));
        if self.thread_slug_of.get(id) == want.as_ref() {
            return;
        }
        if let Some(old_s) = self.thread_slug_of.remove(id) {
            if let Some(v) = self.thread_slug_index.get_mut(&old_s) {
                if let Some(pos) = v.iter().position(|x| x == id) {
                    v.swap_remove(pos);
                }
                if v.is_empty() {
                    self.thread_slug_index.remove(&old_s);
                }
            }
        }
        if let Some(new_s) = want {
            self.thread_slug_of.insert(id.to_string(), new_s.clone());
            self.thread_slug_index.entry(new_s).or_default().push(id.to_string());
        }
    }
    #[inline]
    fn is_resting_project(t: &T) -> bool {
        !t.deleted && !t.project.is_empty() && (t.settled || t.archived)
    }
    #[inline]
    fn is_non_resting_project(t: &T) -> bool {
        !t.deleted && !t.project.is_empty() && !t.settled && !t.archived
    }
    pub(crate) fn rebuild_non_resting_project_index(&mut self) {
        self.non_resting_project_threads.clear();
        self.non_resting_by_project.clear();
        self.non_resting_project_of.clear();
        self.resting_project_count = 0;
        self.active_all_cache.invalidate();
        for (id, t) in &self.threads {
            if t.deleted || t.project.is_empty() { continue }
            if !t.settled && !t.archived {
                self.non_resting_project_threads.insert(id.clone());
                self.non_resting_by_project
                    .entry(t.project.clone())
                    .or_default()
                    .insert(id.clone());
                self.non_resting_project_of.insert(id.clone(), t.project.clone());
            } else {
                self.resting_project_count += 1;
            }
        }
        self.non_resting_project_ready = true;
    }
    fn sync_project_resting(&mut self, id: &str, was_resting: bool) {
        if !self.non_resting_project_ready { return }
        let (new_proj, now_resting) = match self.threads.get(id) {
            Some(t) => (
                Self::is_non_resting_project(t).then_some(t.project.as_str()),
                Self::is_resting_project(t),
            ),
            None => (None, false),
        };
        let old_proj = self.non_resting_project_of.get(id).map(String::as_str);
        if old_proj != new_proj {
            if let Some(old_p) = self.non_resting_project_of.remove(id) {
                if let Some(set) = self.non_resting_by_project.get_mut(&old_p) {
                    set.remove(id);
                    if set.is_empty() {
                        self.non_resting_by_project.remove(&old_p);
                    }
                }
            }
            if let Some(p) = new_proj {
                self.non_resting_project_threads.insert(id.to_string());
                self.non_resting_by_project
                    .entry(p.to_string())
                    .or_default()
                    .insert(id.to_string());
                self.non_resting_project_of.insert(id.to_string(), p.to_string());
            } else {
                self.non_resting_project_threads.remove(id);
            }
            self.active_all_cache.invalidate();
        } else if self.bg_nonempty.contains_key(id) || self.watch_nonempty.contains_key(id) {
            // A settled/archived/deleted thread with bg/watch rows may have changed `deleted` or `project`.
            self.active_all_cache.invalidate();
        }
        if was_resting != now_resting {
            if now_resting {
                self.resting_project_count += 1;
            } else {
                self.resting_project_count = self.resting_project_count.saturating_sub(1);
            }
        }
    }
    /// O(1) cached (for `project == None`) or O(|active in project| + |bg/watch|) snapshot of
    /// non-resting threads for `Agents::thread_page` when `want_settled == false`, avoiding
    /// scanning 10k+ threads or cloning thousands of thread IDs under `agents.world.read()`.
    pub(crate) fn active_ids_for_page(
        &self,
        project: Option<&str>,
    ) -> (bool, std::sync::Arc<std::collections::HashSet<String>>) {
        static EMPTY: std::sync::OnceLock<std::sync::Arc<std::collections::HashSet<String>>> =
            std::sync::OnceLock::new();
        let empty = || std::sync::Arc::clone(EMPTY.get_or_init(|| std::sync::Arc::new(std::collections::HashSet::new())));

        if self.non_resting_project_ready && project != Some("") {
            if self.resting_project_count == 0 {
                return (false, empty());
            }
            if let Some(p) = project {
                let proj_set = self.non_resting_by_project.get(p);
                let mut active = std::collections::HashSet::with_capacity(
                    proj_set.map_or(0, std::collections::HashSet::len)
                        + self.bg_nonempty.len()
                        + self.watch_nonempty.len(),
                );
                if let Some(set) = proj_set {
                    active.extend(set.iter().cloned());
                }
                for id in self.bg_nonempty.keys().chain(self.watch_nonempty.keys()) {
                    let Some(t) = self.threads.get(id) else { continue };
                    if !t.deleted && t.project == p {
                        active.insert(id.clone());
                    }
                }
                return (true, std::sync::Arc::new(active));
            }
            let cached = self.active_all_cache.get_or_build(|| {
                let mut active = std::collections::HashSet::with_capacity(
                    self.non_resting_project_threads.len()
                        + self.bg_nonempty.len()
                        + self.watch_nonempty.len(),
                );
                active.extend(self.non_resting_project_threads.iter().cloned());
                for id in self.bg_nonempty.keys().chain(self.watch_nonempty.keys()) {
                    let Some(t) = self.threads.get(id) else { continue };
                    if !t.deleted && !t.project.is_empty() {
                        active.insert(id.clone());
                    }
                }
                active
            });
            return (true, cached);
        }
        let mut any_resting = false;
        let mut active = std::collections::HashSet::new();
        for (id, t) in &self.threads {
            if t.deleted || !project.map_or(!t.project.is_empty(), |p| t.project == p) {
                continue;
            }
            if (!t.settled && !t.archived)
                || self.bg_nonempty.contains_key(id.as_str())
                || self.watch_nonempty.contains_key(id.as_str())
            {
                active.insert(id.clone());
            } else {
                any_resting = true;
            }
        }
        (any_resting, std::sync::Arc::new(active))
    }
    pub fn running_count(&self) -> usize { self.running_threads.len() }
    pub fn running_thread_ids(&self) -> impl Iterator<Item = &str> {
        self.running_threads.iter().map(String::as_str)
    }
    pub fn failed_thread_ids(&self) -> impl Iterator<Item = &str> {
        self.failed_threads.iter().map(String::as_str)
    }
    pub fn seen(&self) -> usize { self.seen }
    /// The bot a thread belongs to ("" for a thread that is no bot's).
    pub fn bot(&self, th: &str) -> &str { self.bot_of.get(th).map(String::as_str).unwrap_or("") }
    /// Whether `th` is the chat of a bot that coordinates (bots/own.rs): its own conversation, never a run or a thread it launched.
    pub fn coordinates(&self, th: &str) -> bool {
        let bot = self.bot(th); if bot.is_empty() || !self.bots.get(bot).is_some_and(|b| b.1 == th) { return false }
        crate::state::botplace::coordinates(&self.setting(&crate::state::botplace::mode_key(bot)), *self.setting("uber.bot") == *bot)
    }
    /// The bot a thread is owned by, when its place is a bot and no project: (id, name).
    pub fn place_bot(&self, th: &str) -> Option<(String, String)> {
        let id = crate::state::botplace::owner(&self.threads.get(th)?.project)?;
        let name = self.bots.get(&id).map(|b| b.0.clone()).unwrap_or_default(); Some((id, name))
    }
    /// Whether a delegated child has had, or will have, its task: a message, one waiting in its queue, or words still owed (agents/first.rs)
    pub fn tasks_owed(&self, child: &str) -> bool {
        self.threads.get(child).is_some_and(|t| !t.last_user.is_empty() || !t.newest.is_empty()) || self.queue_waiting(child) || self.st.entries_with_prefix(&super::first::key(child, "")).iter().any(|(_, v)| !v.is_empty())
    }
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
        w.rebuild_thread_slug_index();
        w.rebuild_non_resting_project_index();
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
}

/// A log line pre-parsed strictly off-lock so `agents.world.write()` never runs `serde_json::from_str`.
pub struct PreparsedLine {
    pub raw: String,
    pub parsed: Option<(&'static str, Value)>,
}

impl World {
    /// Returns the static event name if `agents::World` folds this event type.
    #[inline]
    pub fn world_event_name(t: &str) -> Option<&'static str> {
        Some(match t {
            "WorktreeSkipped" => "WorktreeSkipped",
            "ThreadSettled" => "ThreadSettled",
            "ThreadUnsettled" => "ThreadUnsettled",
            "ThreadWoke" => "ThreadWoke",
            "LockChanged" => "LockChanged",
            "BotSet" => "BotSet",
            "BotDeleted" => "BotDeleted",
            "UberSet" => "UberSet",
            "RoomSet" => "RoomSet",
            "RoomDeleted" => "RoomDeleted",
            "TurnQueued" => "TurnQueued",
            "QueueTaken" => "QueueTaken",
            "QueueRemoved" => "QueueRemoved",
            "QueueTakenOne" => "QueueTakenOne",
            "ThreadParentSet" => "ThreadParentSet",
            "ProjectRemoved" => "ProjectRemoved",
            "ThreadLaunched" => "ThreadLaunched",
            "TaskDelegated" => "TaskDelegated",
            "TaskStateSet" => "TaskStateSet",
            "TaskDelivered" => "TaskDelivered",
            "WorkSet" => "WorkSet",
            "AskOpened" => "AskOpened",
            "AskClosed" => "AskClosed",
            "ThreadRenamed" => "ThreadRenamed",
            "ThreadProjectSet" => "ThreadProjectSet",
            "ProjectCreated" => "ProjectCreated",
            "ThreadCreated" => "ThreadCreated",
            "WorktreeSet" => "WorktreeSet",
            "ProviderSet" => "ProviderSet",
            "ModesSet" => "ModesSet",
            "SessionSet" => "SessionSet",
            "TurnChanged" => "TurnChanged",
            "MessagePosted" => "MessagePosted",
            "ActivityLogged" => "ActivityLogged",
            "UsageSet" => "UsageSet",
            "SettingSet" => "SettingSet",
            "TurnUsage" => "TurnUsage",
            "ThreadArchived" => "ThreadArchived",
            "ThreadDeleted" => "ThreadDeleted",
            "ThreadForked" => "ThreadForked",
            _ => return None,
        })
    }

    /// Pre-parse relevant log lines strictly OFF-LOCK before acquiring `agents.world.write()`.
    pub fn preparse_lines(lines: Vec<String>) -> Vec<PreparsedLine> {
        let mut out = Vec::with_capacity(lines.len());
        for raw in lines {
            let parsed = crate::session::event_type(&raw)
                .and_then(Self::world_event_name)
                .and_then(|t| serde_json::from_str::<Value>(&raw).ok().map(|v| (t, v)));
            out.push(PreparsedLine { raw, parsed });
        }
        out
    }

    /// Fold pre-parsed lines starting at 0-based `from` under `agents.world.write()` without JSON parsing.
    pub fn apply_preparsed(&mut self, store: &Store, from: usize, items: &[PreparsedLine]) {
        let end = from + items.len();
        if self.seen < from || self.seen >= end { return }
        let skip = self.seen - from;
        for (i, item) in items[skip..].iter().enumerate() {
            let parsed = item.parsed.as_ref();
            store.fold(self.seen + i, &item.raw, |_| {
                if let Some((t, v)) = parsed {
                    self.apply_parsed(t, v);
                }
            });
        }
        self.seen = end;
    }
}

impl World {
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
        let Some(t) = crate::session::event_type(line).and_then(Self::world_event_name) else { return };
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        self.apply_parsed(t, &v);
    }

    pub fn apply_parsed(&mut self, t: &str, v: &Value) {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        if let Some(th) = v.get("thread").and_then(Value::as_str).filter(|th| !th.is_empty()) {
            if let Some(x) = self.threads.get_mut(th) {
                x.act = x.act.max(v.get("at").and_then(Value::as_u64).unwrap_or(0)); // Refs.t.act: the thread's newest event
            }
        }
        match t {
            "ProjectCreated" => { let id = s("id").to_string(); if self.projects.get(&id).is_some_and(|p| p.1) { for t in self.threads.values_mut() { if t.project == id { t.off = false } } } self.roots.insert(id.clone(), s("root").to_string()); self.projects.insert(id, (s("title").to_string(), false)); }
            "TurnQueued" => { let th = s("thread").to_string(); let m = s("msg").to_string(); if m.starts_with("handoff:") { self.handoffs.entry(th.clone()).or_default().push((m.clone(), s("text").to_string())) } self.queued.entry(th).or_default().push(m) }
            "QueueTaken" => { let th = s("thread"); self.queued.remove(th); self.handoffs.remove(th); }
            "QueueRemoved" | "QueueTakenOne" => { let th = s("thread"); let m = s("msg"); if let Some(q) = self.queued.get_mut(th) { q.retain(|x| x != m) } if let Some(q) = self.handoffs.get_mut(th) { q.retain(|x| x.0 != m) } }
            "ThreadParentSet" => { let id = s("id").to_string(); let parent = s("parent").to_string(); self.parents.insert(id.clone(), parent.clone()); self.parent_overrides.insert(id.clone(), parent.clone()); self.st.insert(format!("thread.parent.{id}"), parent); } // the newest move wins over an older thread.parent setting (Tree.raw reads the setting first)
            "ProjectRemoved" => { let id = s("id"); if let Some(p) = self.projects.get_mut(id) { p.1 = true } let bots = &self.bot_of; for (th, t) in self.threads.iter_mut() { if t.project == id && !bots.contains_key(th) { t.off = true } } }
            "BotSet" => { let id = s("id").to_string(); let th = s("thread"); let nm = s("name"); if !th.is_empty() { self.bot_of.insert(th.to_string(), id.clone()); } let old = self.bots.get(&id).cloned(); let (name, thread, _) = old.unwrap_or_default(); self.bots.insert(id, (if nm.is_empty() { name } else { nm.to_string() }, if th.is_empty() { thread } else { th.to_string() }, false)); }
            "BotDeleted" => { let e = self.bots.entry(s("id").to_string()).or_default(); e.2 = true; }
            // which bot is the uberbot: it coordinates (`coordinates`), and its threads are carried on first (`Agents::priority`)
            "UberSet" => { self.st.insert("uber.bot".to_string(), s("bot").to_string()); }
            "RoomSet" => { let id = s("id").to_string(); let nm = s("name"); let gone = self.rooms.get(&id).map_or(true, |r| r.1); let e = self.rooms.entry(id.clone()).or_default(); if !nm.is_empty() { e.0 = nm.to_string() } e.1 = false;
                match v.get("ephemeral").and_then(Value::as_bool) { Some(true) => { self.eph_rooms.insert(id); } Some(false) => { self.eph_rooms.remove(&id); } None => if gone { self.eph_rooms.remove(&id); } } }
            "RoomDeleted" => { let e = self.rooms.entry(s("id").to_string()).or_default(); e.1 = true; }
            "ThreadLaunched" => { self.launched.insert(s("id").to_string(), (s("by").to_string(), v.get("report").and_then(Value::as_bool).unwrap_or(true))); }
            "TaskDelegated" => { self.tasks.insert(s("task").to_string(), Tk { parent: s("parent").to_string(), child: s("child").to_string(), depth: v.get("depth").and_then(Value::as_u64).unwrap_or(0), state: "queued".into(), provider: s("provider").to_string(), model: s("model").to_string(), ..Default::default() }); }
            "TaskStateSet" => if let Some(k) = self.tasks.get_mut(s("task")) { if !k.terminal() { k.state = s("state").to_string() } k.summary = s("summary").to_string() }, // Task.step: a terminal state sticks; the summary is replaced
            "TaskDelivered" => if let Some(k) = self.tasks.get_mut(s("task")) { k.delivered = true },
            "ThreadCreated" => { if self.threads.is_empty() { self.thread_slug_ready = true; self.non_resting_project_ready = true; } let id = s("id").to_string(); let title = s("title").to_string(); let hw = has_hardware_intent(&title); let was_resting = self.threads.get(&id).is_some_and(|t| Self::is_resting_project(t)); self.running_threads.remove(&id); self.failed_threads.remove(&id); self.threads.insert(id.clone(), T { act: v.get("at").and_then(Value::as_u64).unwrap_or(0), project: s("project").to_string(), title, provider: s("provider").to_string(), model: s("model").to_string(), worktree: s("worktree").to_string(), env: s("env").to_string(), branch: s("branch").to_string(), runtime: "full-access".into(), interaction: "default".into(), turn: "idle".into(), hardware_intent: hw, ..Default::default() }.into()); self.sync_thread_slug(&id); self.sync_project_resting(&id, was_resting); }
            "WorktreeSet" => if let Some(x) = self.threads.get_mut(s("id")) { x.worktree = s("worktree").to_string(); x.wt_skipped = false },
            "ThreadForked" => if let Some(x) = self.threads.get_mut(s("id")) { x.fork_of = s("source").to_string() },
            "WorktreeSkipped" => if let Some(x) = self.threads.get_mut(s("id")) { x.worktree.clear(); x.wt_skipped = true },
            "ProviderSet" => { // State.switch.n: the old provider's session is kept as `session.<th>.<old>` and the new provider's is taken
                let th = s("id");
                if let Some(x) = self.threads.get_mut(th) {
                    let prov = s("provider");
                    self.st.insert(format!("session.{th}.{}", x.provider), x.session.clone());
                    x.session = self.st.get(&format!("session.{th}.{prov}")).map(|v| v.into_owned()).unwrap_or_default();
                    x.provider = prov.to_string(); x.model = s("model").to_string();
                }
            }
            "ModesSet" => if let Some(x) = self.threads.get_mut(s("id")) { x.runtime = s("runtime").to_string(); x.interaction = s("interaction").to_string(); x.model = s("model").to_string() },
            "SessionSet" => if let Some(x) = self.threads.get_mut(s("id")) { x.session = s("session").to_string() },
            "ThreadRenamed" => { let id = s("id"); if let Some(x) = self.threads.get_mut(id) { let title = s("title"); if has_hardware_intent(title) { x.hardware_intent = true; } x.title = title.to_string(); self.sync_thread_slug(id); } },
            "ThreadProjectSet" => { let id = s("id"); if let Some(x) = self.threads.get_mut(id) { x.off = false; let was_resting = Self::is_resting_project(x); x.project = s("project").to_string(); x.env = "local".into(); x.branch.clear(); x.worktree.clear(); x.wt_skipped = false; x.session.clear(); self.sync_thread_slug(id); self.sync_project_resting(id, was_resting); } },
            "AskOpened" => { self.asks.insert(s("id").to_string(), Ask { thread: s("thread").to_string(), kind: s("kind").to_string(), tool: s("tool").to_string(), detail: s("detail").to_string(), options: s("options").to_string(), wake: v["wake"] == true }); }
            "AskClosed" => if let Some(a) = self.asks.remove(s("id")) { if a.kind == "approval" && s("answer") == "session" && !never_auto_approve(&a.tool) { self.sessions.insert((a.thread, a.tool)); } },
            // an archive is read as a manual settle (state/mod.rs says why); what the thread held goes as before, until it is brought back
            "ThreadArchived" => { let id = s("id"); if let Some(x) = self.threads.get_mut(id) { let was_resting = Self::is_resting_project(x); x.archived = v.get("archived").and_then(Value::as_bool).unwrap_or(false); if x.archived { x.settled = true; x.last_assistant = String::new(); self.failed_threads.remove(id); } else if x.turn == "failed" && !x.deleted { self.failed_threads.insert(id.to_string()); } self.sync_thread_slug(id); self.sync_project_resting(id, was_resting); } },
            "ThreadDeleted" => { let id = s("id"); if let Some(x) = self.threads.get_mut(id) { let was_resting = Self::is_resting_project(x); x.deleted = true; x.last_assistant = String::new(); self.failed_threads.remove(id); self.sync_thread_slug(id); self.sync_project_resting(id, was_resting); } },
            "ThreadSettled" => { let id = s("id"); if let Some(x) = self.threads.get_mut(id) { let was_resting = Self::is_resting_project(x); x.settled = true; x.manual_settle = v["manual"] == true; x.last_assistant = String::new(); self.sync_project_resting(id, was_resting); } },
            "ThreadUnsettled" | "ThreadWoke" => { let id = s("id"); if let Some(x) = self.threads.get_mut(id) { let was_resting = Self::is_resting_project(x); x.settled = false; x.manual_settle = false; x.archived = false; if x.turn == "failed" && !x.deleted { self.failed_threads.insert(id.to_string()); } self.sync_project_resting(id, was_resting); } },
            "TurnChanged" => { let th = s("thread"); if let Some(x) = self.threads.get_mut(th) { let st = s("state"); if st == "running" && x.turn != "running" { x.manual_settle = false; x.running_at = v.get("at").and_then(Value::as_u64).unwrap_or(0); x.why.clear() } if st == "running" { self.running_threads.insert(th.to_string()); } else { self.running_threads.remove(th); } if st == "failed" && !x.archived && !x.deleted { self.failed_threads.insert(th.to_string()); } else { self.failed_threads.remove(th); } x.goes_on = st == "interrupted" && v.get("failover").and_then(Value::as_bool).unwrap_or(false); x.turn = st.to_string() } },
            "MessagePosted" => { let th = s("thread"); if let Some(x) = self.threads.get_mut(th) {
                let msg = s("msg");
                let role = s("role");
                let text = s("text");
                x.newest = msg.to_string();
                if role == "user" { // Lr.said: what a thread has written to others since its newest user message
                    let from = msg.strip_prefix("t:").and_then(|r| r.split(':').next()).unwrap_or("");
                    self.said_to.remove(th);
                    if !from.is_empty() && from != th && !msg.contains(":lr-") { self.said_to.entry(from.to_string()).or_default().insert(th.to_string()); }
                }
                if msg.contains(":td-") { self.td_msgs.insert(msg.to_string()); } // Task.holds: the task results a thread already holds
                if role == "assistant" { x.has_assistant = true; x.last_assistant = text.chars().take(2000).collect(); } // Task.last
                x.carry_text_last = role == "user" && text.starts_with(CARRY_TEXT);
                if role == "user" {
                    x.last_user = msg.to_string();
                    if !msg.starts_with("t:") && !x.carry_text_last { x.off = false } // the person's own: it is in use again
                    if !x.hardware_intent && has_hardware_intent(text) {
                        x.hardware_intent = true;
                    }
                }
            } },
            "ActivityLogged" => { let th = s("thread"); if let Some(x) = self.threads.get_mut(th) {
                let tone = s("tone");
                let kind = s("kind");
                if tone == "review" { self.reviews.entry(th.to_string()).or_default().push((kind.to_string(), s("summary").to_string(), v.get("at").and_then(Value::as_u64).unwrap_or(0))) } // Idx.review: a thread's review ops, in order
                if tone == "error" && !matches!(kind, "restart") { x.why = s("summary").chars().take(600).collect() }
                x.newest = s("act").to_string(); if !matches!(kind, "restart" | "account-start") { x.carry_text_last = false } } },
            "UsageSet" => { let k = format!("usage.{}", s("thread")); let old = self.setting(&k).into_owned(); let (u, w) = (v.get("used").and_then(Value::as_u64).unwrap_or(0), v.get("window").and_then(Value::as_u64).unwrap_or(0));
                let keep = |new: u64, old: u64| if new == 0 { old } else { new };
                let mut ps = old.split('/').map(num);
                let u0 = ps.next().unwrap_or(0);
                let w0 = ps.next().unwrap_or(0);
                self.st.insert(k, format!("{}/{}", keep(u, u0), keep(w, w0))); }
            "TurnUsage" => {
                let th = s("thread");
                if let Some(x) = self.threads.get_mut(th) {
                    x.spent_nano = x.spent_nano.saturating_add(v.get("cost").and_then(Value::as_u64).unwrap_or(0));
                }
                let basis = s("basis");
                self.st.insert(format!("tok.key.{th}"), s("key").to_string());
                self.st.insert(format!("tok.basis.{th}"), basis.to_string());
                // a turn's own usage (ACP's) says no basis and leaves the agent's as it was
                if !basis.is_empty() { self.bases.insert(format!("{th}|{}", s("provider")), basis.to_string()); }
            }
            "LockChanged" => { let n = s("name"); let val = v.get("lock").map(Value::to_string).unwrap_or_default(); self.update_active_lock(n, &val); self.st.insert(format!("lock.{n}"), val); let names = self.setting("locks.names").into_owned(); if !names.split('\n').any(|l| l == n) { let all = if names.is_empty() { n.to_string() } else { format!("{names}\n{n}") }; self.st.insert("locks.names".into(), all); } }
            "WorkSet" => { let kind = s("kind"); if kind == "bg" || kind == "watch" {
                let th = s("thread");
                let rows = s("rows");
                if kind == "bg" {
                    self.update_bg_live(th, rows);
                    self.update_bg_nonempty(th, rows);
                } else {
                    self.update_watch_nonempty(th, rows);
                }
                self.st.insert(format!("{kind}.{th}"), rows.to_string());
            } },
            "SettingSet" => {
                let k = s("key");
                if let Some(t) = k.strip_prefix(USED).and_then(|th| self.threads.get_mut(th)) { t.off = false }
                if tracked(k) {
                    let val = s("value");
                    if let Some(th) = k.strip_prefix("bg.") {
                        self.update_bg_live(th, val);
                        self.update_bg_nonempty(th, val);
                    } else if let Some(th) = k.strip_prefix("watch.") {
                        self.update_watch_nonempty(th, val);
                    } else if let Some(th) = k.strip_prefix("thread.parent.") {
                        self.parent_overrides.insert(th.to_string(), val.to_string());
                    } else if k.starts_with("limit.claude.") {
                        self.claude_limits.insert(k.to_string(), val.to_string());
                    } else if k.starts_with("rule.") {
                        self.rules.insert(k.to_string(), val.to_string());
                    } else if let Some(th) = k.strip_prefix("tok.basis.") {
                        // a new session's basis (lines.rs `init`, codex.rs thread.started) is the agent's that runs the thread now
                        if let Some(t) = self.threads.get(th) { self.bases.insert(format!("{th}|{}", t.provider), val.to_string()); }
                    }
                    // (words that are said, agents/first.rs: nobody asks for them again)
                    if val.is_empty() && k.starts_with("words.") { self.st.remove(k) } else { self.st.insert(k.to_string(), val.to_string()); }
                } else if k.starts_with("work.deadline.") {
                    if s("value").is_empty() { self.deadlines.remove(k); } else { self.deadlines.insert(k.to_string()); }
                }
            }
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
    pub(super) fn delegate_waiting(&self, th: &str) -> bool {
        self.threads.get(th).is_some_and(|t| t.turn == "completed")
            && self.tasks.values().any(|k| k.child == th && !k.terminal())
    }
    /// Work.ready also accounts for cards that outlive the provider turn.
    pub fn ready(&self, th: &str) -> bool {
        self.work(th).0 == 0 && !self.queue_waiting(th)
            && !self.asks.values().any(|ask| ask.thread == th)
            && !self.tasks.values().any(|k| k.parent == th && !k.terminal())
    }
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
        let rows: Vec<String> = super::bg::lines(&self.setting(&format!("bg.{th}"))).into_iter().chain(super::bg::lines(&self.setting(&format!("watch.{th}"))).into_iter().filter(|l| super::bg::doing(l).strip_prefix(super::bg::ENDED).map_or(true, |x| x == "unknown"))).collect(); // a watched job whose end is being told is over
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
            limits: self.claude_limits.clone(), seq: 0, fg_subs: Default::default(), commands: Default::default(), live: vec![], live_v: String::new(), tier: self.setting(&format!("turn.tier.{th}")).into(), tier_want: String::new(), tier_why: String::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn th(turn: &str) -> T { T { turn: turn.into(), provider: "claude".into(), ..Default::default() } }
    #[test] fn a_new_turn_or_wake_retires_the_manual_stop() {
        let mut w = World::default();
        w.threads.insert("t".into(), th("idle").into());
        for next in [r#"{"$":"ThreadWoke","id":"t"}"#, r#"{"$":"ThreadUnsettled","id":"t"}"#,
                     r#"{"$":"TurnChanged","thread":"t","state":"running"}"#] {
            w.apply(r#"{"$":"ThreadSettled","id":"t","manual":true}"#);
            assert!(w.threads["t"].manual_settle);
            w.apply(next);
            assert!(!w.threads["t"].manual_settle);
        }
    }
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
    #[test] fn carry_continues() { assert!(carry_will(&th("running"), "")); assert!(carry_will(&th("running"), "on")); }
    #[test] fn carry_once() { let mut t = th("running"); t.carry_text_last = true; assert!(!carry_will(&t, "on")); }
    // law carry_twice_once: carrying on twice in a row carries on once (the second restart finds the continue message newest, past the restart note)
    #[test] fn carry_twice_once() {
        let mut w = World::default();
        for l in [r#"{"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#, r#"{"$":"MessagePosted","thread":"t","msg":"m","role":"user","text":"go","at":3}"#, r#"{"$":"TurnChanged","thread":"t","state":"running","at":3}"#] { w.apply(l) }
        assert!(carry_will(&w.threads["t"], "on"));
        for l in [format!(r#"{{"$":"MessagePosted","thread":"t","msg":"c","role":"user","text":"{} x","at":4}}"#, CARRY_TEXT), r#"{"$":"ActivityLogged","thread":"t","act":"r","tone":"info","kind":"restart","summary":"Continuing","at":4}"#.to_string()] { w.apply(&l) }
        assert!(!carry_will(&w.threads["t"], "on"));
    }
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

    #[test]
    fn active_ids_for_page_matches_bruteforce_across_all_transitions() {
        let mut w = World::default();
        let evs = [
            // Empty-project mail runs (unsettled and settled)
            r#"{"$":"ThreadCreated","id":"run-1","project":"","title":"R1","at":1}"#,
            r#"{"$":"ThreadCreated","id":"mailcoord-1","project":"","title":"MC1","at":1}"#,
            r#"{"$":"ThreadCreated","id":"custom-empty","project":"","title":"CE","at":1}"#,
            r#"{"$":"ThreadSettled","id":"custom-empty","at":2}"#,
            // Project p1: active, settled, archived, deleted, settled-with-bg, settled-with-watch, woke, moved
            r#"{"$":"ThreadCreated","id":"t-p1-act","project":"p1","title":"A","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t-p1-set","project":"p1","title":"S","at":1}"#,
            r#"{"$":"ThreadSettled","id":"t-p1-set","at":2}"#,
            r#"{"$":"ThreadCreated","id":"t-p1-arch","project":"p1","title":"AR","at":1}"#,
            r#"{"$":"ThreadArchived","id":"t-p1-arch","archived":true,"at":2}"#,
            r#"{"$":"ThreadCreated","id":"t-p1-del","project":"p1","title":"D","at":1}"#,
            r#"{"$":"ThreadDeleted","id":"t-p1-del","at":2}"#,
            r#"{"$":"ThreadCreated","id":"t-p1-bg","project":"p1","title":"BG","at":1}"#,
            r#"{"$":"ThreadSettled","id":"t-p1-bg","at":2}"#,
            r#"{"$":"WorkSet","thread":"t-p1-bg","kind":"bg","rows":"job1\trunning","at":3}"#,
            r#"{"$":"ThreadCreated","id":"t-p1-watch","project":"p1","title":"W","at":1}"#,
            r#"{"$":"ThreadSettled","id":"t-p1-watch","at":2}"#,
            r#"{"$":"WorkSet","thread":"t-p1-watch","kind":"watch","rows":"w1\trunning","at":3}"#,
            r#"{"$":"ThreadCreated","id":"t-p1-woke","project":"p1","title":"WK","at":1}"#,
            r#"{"$":"ThreadSettled","id":"t-p1-woke","at":2}"#,
            r#"{"$":"ThreadWoke","id":"t-p1-woke","at":3}"#,
            r#"{"$":"ThreadCreated","id":"t-moved","project":"p1","title":"M","at":1}"#,
            r#"{"$":"ThreadSettled","id":"t-moved","at":2}"#,
            r#"{"$":"ThreadProjectSet","id":"t-moved","project":"p2","at":3}"#,
            // Project p2: only active threads (no resting in p2 except t-moved)
            r#"{"$":"ThreadCreated","id":"t-p2-act","project":"p2","title":"P2A","at":1}"#,
            // Project p3: only active, zero resting
            r#"{"$":"ThreadCreated","id":"t-p3-act","project":"p3","title":"P3A","at":1}"#,
        ];
        for l in evs { w.apply(l); }

        let ref_retain = |world: &World, caller: &str, project: Option<&str>| -> (Vec<String>, usize) {
            let mut hits: Vec<&String> = world.threads.iter()
                .filter(|(id, t)| {
                    !t.deleted
                        && project.map_or(!t.project.is_empty(), |p| t.project == p)
                        && (!caller.is_empty() || !crate::state::is_mail_run_id(id))
                })
                .map(|(id, _)| id)
                .collect();
            let matched = hits.len();
            let mut any_resting = false;
            let mut active = std::collections::HashSet::new();
            for (id, t) in &world.threads {
                if !project.map_or(true, |p| t.project == p) { continue }
                if (!t.settled && !t.archived)
                    || world.bg_nonempty.contains_key(id.as_str())
                    || world.watch_nonempty.contains_key(id.as_str())
                {
                    active.insert(id.as_str());
                } else {
                    any_resting = true;
                }
            }
            if any_resting {
                hits.retain(|id| active.contains(id.as_str()));
            }
            let hidden = matched - hits.len();
            let mut out: Vec<String> = hits.into_iter().cloned().collect();
            out.sort();
            (out, hidden)
        };

        let opt_retain = |world: &World, caller: &str, project: Option<&str>| -> (Vec<String>, usize) {
            let mut hits: Vec<&String> = world.threads.iter()
                .filter(|(id, t)| {
                    !t.deleted
                        && project.map_or(!t.project.is_empty(), |p| t.project == p)
                        && (!caller.is_empty() || !crate::state::is_mail_run_id(id))
                })
                .map(|(id, _)| id)
                .collect();
            let matched = hits.len();
            let (has_resting, active_ids) = world.active_ids_for_page(project);
            if has_resting {
                hits.retain(|id| active_ids.contains(*id));
            }
            let hidden = matched - hits.len();
            let mut out: Vec<String> = hits.into_iter().cloned().collect();
            out.sort();
            (out, hidden)
        };

        let check = |label: &str, world: &World| {
            for caller in ["", "bot-run", "t-p1-act"] {
                for project in [None, Some("p1"), Some("p2"), Some("p3"), Some("p-none"), Some("")] {
                    assert_eq!(
                        opt_retain(world, caller, project),
                        ref_retain(world, caller, project),
                        "{label}: mismatch caller={caller} project={project:?}"
                    );
                }
            }
        };

        check("incremental", &w);

        // Serde round-trip + rebuild
        let raw = serde_json::to_string(&w).unwrap();
        let mut w2: World = serde_json::from_str(&raw).unwrap();
        w2.rebuild_work_and_parent_indexes();
        check("post-serde-no-rebuild", &w2);
        w2.rebuild_non_resting_project_index();
        check("post-serde-rebuilt", &w2);
    }

    #[test]
    #[ignore = "production-scale microbenchmark"]
    fn bench_active_ids_for_page_prod_scale() {
        let mut w = World::default();
        // 14,755 threads: 9,988 empty-project mail runs, 4,500 settled project threads, 267 active project threads
        for i in 0..9988u64 {
            w.apply(&format!(r#"{{"$":"ThreadCreated","id":"run-{i}","project":"","title":"R","at":1}}"#));
        }
        for i in 0..4500u64 {
            let p = format!("p{}", i % 10);
            w.apply(&format!(r#"{{"$":"ThreadCreated","id":"ts-{i}","project":"{p}","title":"S","at":1}}"#));
            w.apply(&format!(r#"{{"$":"ThreadSettled","id":"ts-{i}","at":2}}"#));
        }
        for i in 0..267u64 {
            let p = format!("p{}", i % 10);
            w.apply(&format!(r#"{{"$":"ThreadCreated","id":"ta-{i}","project":"{p}","title":"A","at":1}}"#));
        }
        for i in 0..5u64 {
            w.apply(&format!(r#"{{"$":"WorkSet","thread":"ts-{i}","kind":"bg","rows":"j\trunning","at":3}}"#));
        }
        assert_eq!(w.threads.len(), 14_755);

        let iters = 200;
        let t0 = std::time::Instant::now();
        let mut ref_cnt = 0usize;
        for _ in 0..iters {
            let mut active = std::collections::HashSet::new();
            for (id, t) in &w.threads {
                if (!t.settled && !t.archived)
                    || w.bg_nonempty.contains_key(id.as_str())
                    || w.watch_nonempty.contains_key(id.as_str())
                {
                    active.insert(id.clone());
                }
            }
            ref_cnt += active.len();
        }
        let d_ref = t0.elapsed();

        let t1 = std::time::Instant::now();
        let mut opt_cnt = 0usize;
        for _ in 0..iters {
            let (_, active) = w.active_ids_for_page(None);
            opt_cnt += active.len();
        }
        let d_opt = t1.elapsed();
        assert_eq!(ref_cnt, (9988 + 267 + 5) * iters);
        assert_eq!(opt_cnt, (267 + 5) * iters);

        eprintln!(
            "BENCH active_ids_for_page (14755 threads, 9988 mail runs, 267 active): ref={:.2}us/op opt={:.2}us/op speedup={:.1}x",
            d_ref.as_secs_f64() * 1e6 / iters as f64,
            d_opt.as_secs_f64() * 1e6 / iters as f64,
            d_ref.as_secs_f64() / d_opt.as_secs_f64().max(1e-9),
        );
    }

    #[test]
    fn active_ids_for_page_cache_invalidation_and_per_project() {
        let mut w = World::default();
        for l in [
            r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"A","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t2","project":"p1","title":"S","at":1}"#,
            r#"{"$":"ThreadSettled","id":"t2","at":2}"#,
            r#"{"$":"ThreadCreated","id":"t3","project":"p2","title":"B","at":1}"#,
            r#"{"$":"ThreadCreated","id":"t4","project":"p1","title":"S2","at":1}"#,
            r#"{"$":"ThreadSettled","id":"t4","at":2}"#,
        ] {
            w.apply(l);
        }
        // Repeated `project == None` reads hit the cached `Arc` (same pointer).
        let (r1, a1) = w.active_ids_for_page(None);
        let (r2, a2) = w.active_ids_for_page(None);
        assert!(r1 && r2);
        assert!(std::sync::Arc::ptr_eq(&a1, &a2), "unfiltered active set must be cached as Arc");
        assert!(a1.contains("t1") && a1.contains("t3") && !a1.contains("t2"));

        // Per-project query returns only that project's active threads.
        let (_, p1_set) = w.active_ids_for_page(Some("p1"));
        assert!(p1_set.contains("t1") && !p1_set.contains("t2") && !p1_set.contains("t3"));

        // Adding bg work on settled thread t2 invalidates cache and includes t2.
        w.apply(r#"{"$":"WorkSet","thread":"t2","kind":"bg","rows":"j1\trunning","at":3}"#);
        let (_, a3) = w.active_ids_for_page(None);
        assert!(!std::sync::Arc::ptr_eq(&a1, &a3));
        assert!(a3.contains("t2"));
        let (_, p1_bg) = w.active_ids_for_page(Some("p1"));
        assert!(p1_bg.contains("t2"));

        // Deleting settled thread with bg work invalidates cache and removes t2.
        w.apply(r#"{"$":"ThreadDeleted","id":"t2","at":4}"#);
        let (_, a4) = w.active_ids_for_page(None);
        assert!(!a4.contains("t2"));
        let (_, p1_del) = w.active_ids_for_page(Some("p1"));
        assert!(!p1_del.contains("t2"));

        // Moving active thread t3 from p2 -> p1 updates both `non_resting_by_project` and cache.
        w.apply(r#"{"$":"ThreadProjectSet","id":"t3","project":"p1","at":5}"#);
        let (_, p1_moved) = w.active_ids_for_page(Some("p1"));
        let (_, p2_moved) = w.active_ids_for_page(Some("p2"));
        assert!(p1_moved.contains("t3") && !p2_moved.contains("t3"));
    }

    #[test]
    #[ignore = "production-scale microbenchmark"]
    fn bench_active_ids_for_page_4386_active_scale() {
        let mut w = World::default();
        // 16,197 threads: 4,386 active project threads across 20 projects, 6,000 settled, 5,811 mail runs
        for i in 0..5811u64 {
            w.apply(&format!(r#"{{"$":"ThreadCreated","id":"run-{i}","project":"","title":"R","at":1}}"#));
        }
        for i in 0..6000u64 {
            let p = format!("p{}", i % 20);
            w.apply(&format!(r#"{{"$":"ThreadCreated","id":"ts-{i}","project":"{p}","title":"S","at":1}}"#));
            w.apply(&format!(r#"{{"$":"ThreadSettled","id":"ts-{i}","at":2}}"#));
        }
        for i in 0..4386u64 {
            let p = format!("p{}", i % 20);
            w.apply(&format!(r#"{{"$":"ThreadCreated","id":"ta-{i}","project":"{p}","title":"A","at":1}}"#));
        }
        assert_eq!(w.threads.len(), 16_197);
        assert_eq!(w.non_resting_project_threads.len(), 4_386);

        let iters = 200;
        // 1. project == None: old (clone 4,386 strings) vs new (Arc::clone cache hit)
        let t0 = std::time::Instant::now();
        let mut old_all = 0usize;
        for _ in 0..iters {
            let mut active = std::collections::HashSet::with_capacity(w.non_resting_project_threads.len());
            for id in &w.non_resting_project_threads { active.insert(id.clone()); }
            old_all += active.len();
        }
        let d_old_all = t0.elapsed();

        let _ = w.active_ids_for_page(None); // warm cache
        let t1 = std::time::Instant::now();
        let mut new_all = 0usize;
        for _ in 0..iters {
            let (_, active) = w.active_ids_for_page(None);
            new_all += active.len();
        }
        let d_new_all = t1.elapsed();
        assert_eq!(old_all, 4386 * iters);
        assert_eq!(new_all, 4386 * iters);

        // 2. project == Some("p0"): old (scan all 4,386 + probe threads) vs new (per-project index)
        let t2 = std::time::Instant::now();
        let mut old_p0 = 0usize;
        for _ in 0..iters {
            let mut active = std::collections::HashSet::with_capacity(32);
            for id in &w.non_resting_project_threads {
                if w.threads.get(id).is_some_and(|t| t.project == "p0") {
                    active.insert(id.clone());
                }
            }
            old_p0 += active.len();
        }
        let d_old_p0 = t2.elapsed();

        let t3 = std::time::Instant::now();
        let mut new_p0 = 0usize;
        for _ in 0..iters {
            let (_, active) = w.active_ids_for_page(Some("p0"));
            new_p0 += active.len();
        }
        let d_new_p0 = t3.elapsed();
        assert_eq!(old_p0, new_p0);

        eprintln!(
            "BENCH active_ids_for_page (16197 threads, 4386 active): None ref={:.2}us/op opt={:.3}us/op speedup={:.1}x | Some(p0) ref={:.2}us/op opt={:.2}us/op speedup={:.1}x",
            d_old_all.as_secs_f64() * 1e6 / iters as f64,
            d_new_all.as_secs_f64() * 1e6 / iters as f64,
            d_old_all.as_secs_f64() / d_new_all.as_secs_f64().max(1e-9),
            d_old_p0.as_secs_f64() * 1e6 / iters as f64,
            d_new_p0.as_secs_f64() * 1e6 / iters as f64,
            d_old_p0.as_secs_f64() / d_new_p0.as_secs_f64().max(1e-9),
        );
    }

    #[test]
    fn never_auto_approve_blocks_order_quote_and_ask_tools() {
        for t in [
            "gmail_send",
            "order_quote",
            "order_ask",
            "order_ask.typed",
            "order_ask.pick",
            "order_ask.stock",
            "mcp__backplane__order_quote",
            "mcp__backplane__order_ask",
        ] {
            assert!(never_auto_approve(t), "{t} must never auto-approve");
        }
        for ok in ["order_review", "order_status", "order_cancel", "design_review"] {
            assert!(!never_auto_approve(ok), "{ok} should not be in never_auto_approve");
        }
    }

    #[test]
    fn agents_world_preparsed_parity_and_bench() {
        use serde_json::json;
        use std::time::Instant;
        let dir = crate::plat::tmp::dir("agents-world-preparse");
        let store = Store::open(&dir.join("log.jsonl")).unwrap();
        let big_body = "x".repeat(32 * 1024);
        let mut raw_lines: Vec<String> = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"Demo","root":"/home/user/demo","at":1}).to_string(),
            json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"One","provider":"claude","model":"opus","at":2}).to_string(),
            json!({"$":"BotSet","id":"b1","name":"Bot","thread":"t_bot","at":3}).to_string(),
            json!({"$":"RoomSet","id":"r1","name":"Swarm","ephemeral":true,"at":4}).to_string(),
            json!({"$":"TaskDelegated","task":"tk1","parent":"t1","child":"t2","depth":1,"provider":"claude","model":"sonnet","at":5}).to_string(),
            json!({"$":"SettingSet","key":"summary.t1","value":"ok","at":6}).to_string(),
            json!({"$":"UnrelatedEvent","foo":"bar","at":7}).to_string(),
        ];
        for i in 0..200usize {
            if i % 2 == 0 {
                raw_lines.push(json!({"$":"MessagePosted","thread":"t1","msg":format!("m{i}"),"role":"assistant","text":big_body,"at":100 + i as u64}).to_string());
            } else {
                raw_lines.push(json!({"$":"ActivityLogged","thread":"t1","kind":"tool","detail":big_body,"at":100 + i as u64}).to_string());
            }
        }
        let refs: Vec<&str> = raw_lines.iter().map(String::as_str).collect();
        store.append_many(&refs).unwrap();

        // Parity: sync_to vs preparse_lines + chunked apply_preparsed
        let mut w_ref = World::default();
        w_ref.sync_to(&store, store.len()).unwrap();

        let lines = store.range(0, store.len()).unwrap();
        let items = World::preparse_lines(lines);
        let mut w_pre = World::default();
        for (chunk_idx, chunk) in items.chunks(64).enumerate() {
            w_pre.apply_preparsed(&store, chunk_idx * 64, chunk);
        }
        assert_eq!(
            serde_json::to_value(&w_pre).unwrap(),
            serde_json::to_value(&w_ref).unwrap(),
            "agents::World apply_preparsed must match sync_to exactly"
        );

        // Microbenchmark: write-lock hold time for 200 large (32 KiB) MessagePosted/ActivityLogged lines
        let iters = 10usize;
        let lines = store.range(0, store.len()).unwrap();
        let t_before = Instant::now();
        for _ in 0..iters {
            let mut w = World::default();
            w.apply_preloaded(&store, 0, &lines);
            std::hint::black_box(w.seen());
        }
        let before_ms = t_before.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let items = World::preparse_lines(lines);
        let t_after = Instant::now();
        for _ in 0..iters {
            let mut w = World::default();
            w.apply_preparsed(&store, 0, &items);
            std::hint::black_box(w.seen());
        }
        let after_ms = t_after.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BENCH agents.world.write hold (200x 32KiB MessagePosted/ActivityLogged): before={before_ms:.3}ms -> after={after_ms:.4}ms ({:.1}x)",
            before_ms / after_ms.max(0.0001)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

}
