//! The bots world folded from the log: src/core/bot `World` and `M.State.world`, for the events a
//! bots request reads. Only this lane reads it; the presenter folds the same events for the screens.
use crate::store::Store;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
/// `look`: the cat shown (0..72); `auto`: it is the name's (no look picked); `color`: the fur's, "#rrggbb" or "" (bots/catrig.rs `of_event`).
pub struct Bot { pub id: String, pub name: String, pub thread: String, pub look: u64, #[serde(default)] pub auto: bool, #[serde(default)] pub color: String, pub persona: String, pub created: u64, pub deleted: bool }
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Room { pub id: String, pub name: String, pub members: Vec<String>, pub created: u64, pub deleted: bool,
    /// made by a bot for one exchange (bot_send, room_create): listed to nobody, kept out of the person's screens and the bots' context (`life`)
    #[serde(default)] pub ephemeral: bool,
    /// an ephemeral room whose exchange is over (the conversation cap, or a day idle): kept in the log, read only by id
    #[serde(default)] pub closed: bool,
    /// the room's newest change or post (the idle clock of an ephemeral room)
    #[serde(default)] pub last: u64,
    /// "" for a plain room, "swarm" for a swarm (docs/SWARM.md); the swarm's project, goal and starter (a thread, "" for the person)
    #[serde(default)] pub kind: String, #[serde(default)] pub project: String, #[serde(default)] pub goal: String, #[serde(default)] pub by: String,
    /// "" (active), paused, stopped or done, and why a room is paused (a guard's word, or person)
    #[serde(default)] pub state: String, #[serde(default)] pub reason: String,
    #[serde(default)] pub budget: super::gate::Budget }
impl Room {
    /// a room shown and listed: the person's own and the role rooms, not a bots' exchange
    pub fn listed(&self) -> bool { !self.deleted && !self.ephemeral }
    /// a room that can still be posted in
    pub fn live(&self) -> bool { !self.deleted && !self.closed }
    pub fn swarm(&self) -> bool { self.kind == "swarm" }
    /// posts wake nobody: paused by a guard or the person, or a swarm that is over
    pub fn paused(&self) -> bool { !self.state.is_empty() }
    /// a swarm that is over (stopped, or done with a synthesis)
    pub fn ended(&self) -> bool { self.state == "stopped" || self.state == "done" }
    /// the member threads (`thread:<id>`), in the room's order
    pub fn threads(&self) -> Vec<String> { self.members.iter().filter_map(|m| m.strip_prefix(THREAD).map(str::to_string)).collect() }
    /// the RoomSet that writes this room again with `f` applied (every field given, so nothing is left to "keep")
    pub fn set_ev(&self, now: u64, f: impl FnOnce(&mut Room)) -> Value {
        let mut r = self.clone(); f(&mut r);
        serde_json::json!({"$":"RoomSet","id":r.id,"name":r.name,"members":r.members.join("\n"),"ephemeral":r.ephemeral,"closed":r.closed,"kind":r.kind,"project":r.project,"goal":r.goal,"by":r.by,"state":r.state,"reason":r.reason,"budget":r.budget,"at":now})
    }
}
/// a thread as a room member: `thread:<id>`
pub const THREAD: &str = "thread:";
/// A RoomSet's life (ephemeral, closed): `state::room_life`
pub use crate::state::room_life as life;
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mem { pub bot: String, pub key: String, pub kind: String, pub text: String, pub tags: String, pub created: u64, pub updated: u64, #[serde(default)] pub pinned: bool, #[serde(default)] pub scope: String }
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Routine { pub id: String, pub bot: String, pub name: String, pub cron: String, pub prompt: String, pub on: bool, pub last: u64, pub created: u64, pub deleted: bool,
    pub once: u64, pub tz: String, pub kind: String, pub done: bool, pub slot: u64,
    /// Earliest instant excluded by a changed schedule. Not a run.
    #[serde(default)] pub after: u64,
    /// the bot whose tool planned it; empty when the person did (see push::Source)
    #[serde(default)] pub by: String }
/// A phone's push token (DeviceRegistered, DevicePrefs). A phone registers on every connect, so a checkpoint from before this field fills in by itself.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Device { #[serde(default)] pub installation: String, #[serde(default)] pub hub_key: String, pub token: String, pub platform: String, pub kind: String, pub env: String, pub bundle: String, pub mute: bool, /* a Focus on this phone hides names: what is sent to it is redacted, and to no other */ #[serde(default)] pub private: bool, #[serde(default)] pub registered_at: u64, #[serde(default)] pub name: String }
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Hook { pub id: String, pub bot: String, pub name: String, pub created: u64, pub revoked: bool, pub last: u64, pub count: u64 }
/// BT.Hops
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Hops { pub now: u64, pub wait: u64, pub held: bool }
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Peer { pub id: String, pub name: String, pub url: String, pub created: u64, pub revoked: bool }

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct World {
    pub bots: HashMap<String, Bot>, pub rooms: HashMap<String, Room>, post_ids: HashSet<String>,
    pub mems: HashMap<String, Mem>, pub spaces: HashMap<String, String>, pub pages: HashMap<String, (String, u64)>,
    pub routines: HashMap<String, Routine>, pub hooks: HashMap<String, Hook>, pub peers: HashMap<String, Peer>,
    #[serde(default)] pub devices: HashMap<String, Device>,
    /// only the settings a bots request reads (SETTINGS): a log of a million lines holds hundreds of thousands of keys
    pub settings: crate::ckpt::DiskMap,
    /// message id filed in a bot's thread -> its 1-based log line (Hub.has_msg; Rto.resolve reads the text from the log)
    #[serde(with = "crate::ckpt::pairs")] msgs: HashMap<(String, String), usize>, bot_threads: HashSet<String>,
    /// the uberbot's ops and registers, folded by the state lane's fold (UberOp, UberSet, machine.id, uber.offer, uber.link.*): only those lines reach it
    pub ub: crate::state::State,
    /// the mailroom (ML.Box)
    pub mail: super::mail::mailbox::Box,
    /// a bot's conversation depth (Hops: the hop of the turn it runs, the lowest waiting, and whether messages wait)
    pub hops: HashMap<String, Hops>,
    /// a bot thread's turn state, and the asks open on it (Bots.status)
    pub turns: HashMap<String, String>, pub asks: HashMap<String, (String, String, bool)>,
    /// a room's posts as log lines (1-based), oldest first: the text is read from the log when a tool asks
    pub room_lines: HashMap<String, Vec<usize>>,
    /// `RoomPostDeleted` lines not yet taken out of `room_lines`: (room, post id, the delete's own line). The posts are held as log lines, so the
    /// post's line is found in the log right after the line is applied (`sync_to`, which has the store). Never saved.
    #[serde(skip)] room_dead: Vec<(String, String, usize)>,
    /// what the guards read of a room's newest posts (gate::keep of them), oldest first
    #[serde(default)] pub room_meta: HashMap<String, std::collections::VecDeque<super::gate::PostMeta>>,
    /// a room's use against its budget: member posts, member turns started, member tokens (since the room was made; a turn that began after a swarm was over is not its)
    #[serde(default)] pub room_used: HashMap<String, super::gate::Budget>,
    /// the rooms a thread is a member of (`thread:<id>` members), and each member thread's turn state
    #[serde(default)] pub member_rooms: HashMap<String, Vec<String>>, #[serde(default)] pub member_turns: HashMap<String, String>,
    /// the swarms of a member thread that were over when its running (or newest) turn began: that turn is none of theirs. A swarm that ends during a turn
    /// is not among them, so it still gets the tokens told after its synthesis. A thread with none is left out.
    #[serde(default)] turn_over: HashMap<String, Vec<String>>,
    /// projects (id -> title, root, removed): project_list
    pub projects: std::collections::BTreeMap<String, (String, String, bool)>,
    /// a project's disposition, next action, goal and the line its newest finished turn left (ProjectStateSet): the index, project_list
    #[serde(default)] pub project_state: std::collections::BTreeMap<String, super::projstate::ProjectState>,
    /// a bot thread's latest ModesSet (runtime, interaction, model); none: full-access, default
    pub modes: HashMap<String, (String, String, String)>,
    /// an ask's tool and detail (Run.asks)
    pub ask_text: HashMap<String, (String, String)>,
    /// a launched thread's launcher (M.Launch.by): the thread that launched it, "" for a launch with no thread behind it
    pub launched: HashMap<String, String>,
    /// the open loops (bots/mail/loops.rs): a thread started for a message of the person's, whose end they have not been told -> its record
    #[serde(default)] pub loops: HashMap<String, String>,
    /// a bot thread's room turn (Room.answer): the room the person's newest message came from ("" for any other message), the room the running turn
    /// was asked in, and the log line (1-based) of that turn's newest reply. A turn that ends with a room still owed posts its reply there.
    #[serde(default)] pub room_turns: HashMap<String, (String, String, usize)>,
    /// what the mailroom owes after a step (Run.after, Run.fallback), in log order: taken by `Bots::after_steps`, and only for lines folded after the start
    #[serde(skip)] pub steps: Vec<StepEnd>,
    /// a thread's memory tree (bots/recall): where each written line is in the log, and its view as last kept
    #[serde(default)] pub recall: HashMap<String, super::recall::kept::Kept>,
    /// V2 has its own numbering. Never reinterpret a V1 pointer or view.
    #[serde(default)] pub recall_v2: HashMap<String, super::recall::kept::Kept>,
    /// Executive Focus & Chief-of-Staff state (opt-in extension of the uberbot)
    #[serde(default)] pub focus: super::focus::FocusState,
    /// Bitmask set by `apply` whenever an event is folded that could change one of the caches
    /// updated by `Bots::refresh_threads` (`DIRTY_THREADS`, `DIRTY_MAIL_LISTS`, `DIRTY_RECALL`,
    /// `DIRTY_SWARM_MEMBERS`). Lets `bots.world.sync` refresh only the affected cache(s).
    #[serde(skip)] dirty_mask: u8,
    /// Incremental in-memory set of thread IDs whose `recall.thread.<id>` setting is `"on"`.
    /// Seeded once on checkpoint load (or first sync) and maintained O(1) in `apply` so
    /// `recall::on_threads` never scans `DiskMap` during `bots.world.sync`.
    #[serde(skip)] recall_thread_on: HashSet<String>,
    #[serde(skip)] recall_threads_seeded: bool,
    /// Incremental in-memory map of `mail.private.owner.<thread>` -> owner bot id.
    /// Seeded once on checkpoint load / startup and maintained O(1) in `apply` so
    /// `private_owner`/`private_is` never probe `DiskMap` or allocate under `bots.world`.
    #[serde(skip)] private_owners: HashMap<String, String>,
    #[serde(skip)] private_owners_seeded: bool,
    seen: usize, line: usize,
}
pub(crate) const DIRTY_THREADS: u8 = 1 << 0;
pub(crate) const DIRTY_MAIL_LISTS: u8 = 1 << 1;
pub(crate) const DIRTY_RECALL: u8 = 1 << 2;
pub(crate) const DIRTY_SWARM_MEMBERS: u8 = 1 << 3;
pub(crate) const DIRTY_ALL: u8 = DIRTY_THREADS | DIRTY_MAIL_LISTS | DIRTY_RECALL | DIRTY_SWARM_MEMBERS;
/// A line the mailroom answers once it is in the log. A step answers inside the step, on the state before it;
/// here the line is noted as it folds, with what that state knew (the run live when its turn ended), and answered right after.
#[derive(Clone, Debug, PartialEq)]
pub enum StepEnd {
    /// a turn left running: `run` is the run that was live on the thread until this line
    Turn { thread: String, state: String, run: Option<super::mail::mailbox::Run> },
    Ask { id: String, thread: String, tool: String, detail: String },
    Fallback { thread: String, run: Option<super::mail::mailbox::Run> },
    /// a bot's turn ended that the person asked for in a room, and the bot posted nothing there: `line` is its last reply in the log (1-based)
    RoomReply { thread: String, room: String, line: usize },
}
/// the settings the bots lane reads: the new bot's provider and model, the mail switch, the uberbot
pub const SETTINGS: [&str; 10] = ["lang", "agent.provider", "agent.model", "mail.on", "uber.bot", "uber.uid", "person.tz", "person.tz.device", "tz.machine", "limits.budgets"];
fn uber_setting(k: &str) -> bool { k == "machine.id" || k == "uber.offer" || k.starts_with("uber.link.") }
/// whether a setting key is held: the list above and the zone rules the hub resolved (`tz.rule.<name>`)
/// plus the families the mailroom's routing reads (run.*, triage.*, owner.mail.id.*, mail.private.*, the task board, told.*, the text model).
/// `owner.mail.local.*` and `owner.mail.pending.*` are read from `Hub::model()`/`Store` on demand and never held here.
fn kept(k: &str) -> bool { SETTINGS.contains(&k) || ["room.", "tz.rule.", "run.", "triage.", "owner.mail.id.", "mail.private.", "board.", "told.", "text.", "recall.", "focus.", "bot.deleting.", "bot.mode.", "words.mail.", "words.launch."].iter().any(|p| k.starts_with(p)) }

fn s<'a>(e: &'a Value, k: &str) -> &'a str { e.get(k).and_then(Value::as_str).unwrap_or("") }
fn n(e: &Value, k: &str) -> u64 { e.get(k).and_then(Value::as_u64).unwrap_or(0) }
fn b(e: &Value, k: &str) -> bool { e.get(k).and_then(Value::as_bool).unwrap_or(false) }

/// Room.members.of: one member per line, empty lines dropped
pub fn members_of(m: &str) -> Vec<String> { m.split('\n').filter(|x| !x.is_empty()).map(str::to_string).collect() }
/// What the guards read of a RoomPosted: who (a member thread, a bot by name, "" the person, `hub` a guard's own post), the tags, the start of the text
pub fn post_meta(e: &Value) -> super::gate::PostMeta {
    let (from, th) = (s(e, "from"), s(e, "thread"));
    let member = if e["guard"] == true { "hub".to_string() } else if !th.is_empty() { format!("{THREAD}{th}") } else if from == "you" { String::new() } else { from.to_lowercase() };
    let tags = e["tags"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let text = s(e, "text");
    super::gate::PostMeta { id: s(e, "id").into(), member, tags, text: text.chars().take(super::gate::TEXT).collect(), at: n(e, "at"), held: !s(e, "held").is_empty() || text.starts_with("[held:") }
}
/// Mem.at
pub fn mem_at(bot: &str, key: &str) -> String { format!("{bot}/{key}") }

impl World {
    pub fn seen(&self) -> usize { self.seen }
    pub(crate) fn take_dirty_mask(&mut self) -> u8 { std::mem::replace(&mut self.dirty_mask, 0) }
    pub(crate) fn clear_threads_dirty(&mut self) { self.dirty_mask = 0; }
    /// Populate `recall_thread_on` once from `settings.entries_with_prefix("recall.thread.")`.
    pub(crate) fn seed_recall_threads(&mut self) {
        self.recall_thread_on = self.settings
            .entries_with_prefix("recall.thread.")
            .into_iter()
            .filter(|(_, v)| v == "on")
            .map(|(k, _)| k["recall.thread.".len()..].to_string())
            .collect();
        self.recall_threads_seeded = true;
    }
    /// Seed `recall_thread_on` if not yet seeded (O(1) no-op on empty or already-seeded worlds).
    pub(crate) fn ensure_recall_threads_seeded(&mut self) {
        if !self.recall_threads_seeded {
            if self.settings.is_empty() {
                self.recall_threads_seeded = true;
            } else {
                self.seed_recall_threads();
            }
        }
    }
    pub(crate) fn recall_thread_on_cached(&self) -> Option<&HashSet<String>> {
        self.recall_threads_seeded.then_some(&self.recall_thread_on)
    }
    /// Populate `private_owners` once from `settings.entries_with_prefix("mail.private.owner.")`.
    pub(crate) fn seed_private_owners(&mut self) {
        self.private_owners = self.settings
            .entries_with_prefix("mail.private.owner.")
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k["mail.private.owner.".len()..].to_string(), v))
            .collect();
        self.private_owners_seeded = true;
    }
    /// Seed `private_owners` if not yet seeded (O(1) no-op on empty or already-seeded worlds).
    pub(crate) fn ensure_private_owners_seeded(&mut self) {
        if !self.private_owners_seeded {
            if self.settings.is_empty() {
                self.private_owners_seeded = true;
            } else {
                self.seed_private_owners();
            }
        }
    }
    pub fn bot(&self, id: &str) -> Option<&Bot> { self.bots.get(id) }
    /// Bots.live: made and not deleted
    pub fn live(&self, id: &str) -> bool { self.bots.get(id).map_or(false, |b| !b.deleted) }
    /// World.find.name (any case among live bots)
    pub fn named(&self, name: &str) -> Option<&Bot> { let l = name.to_lowercase(); self.bots.values().find(|b| !b.deleted && b.name.to_lowercase() == l) }
    pub fn room(&self, id: &str) -> Option<&Room> { self.rooms.get(id).filter(|r| !r.deleted) }
    pub fn has_post(&self, id: &str) -> bool { self.post_ids.contains(id) }
    pub fn has_msg(&self, thread: &str, msg: &str) -> bool { self.msgs.contains_key(&(thread.to_string(), msg.to_string())) }
    /// the log line (1-based) of a message filed in a bot's thread
    pub fn msg_line(&self, thread: &str, msg: &str) -> Option<usize> { self.msgs.get(&(thread.to_string(), msg.to_string())).copied() }
    /// M.Setting.get: a stored "" stays "" (only the families Setting.blank_gone names are removed by an empty value, and none is read here)
    pub fn setting(&self, k: &str, d: &str) -> String { self.settings.get(k).map(|v| v.into_owned()).unwrap_or_else(|| d.to_string()) }
    /// Uber.is: the uberbot of this machine
    pub fn uber_is(&self, bot: &str) -> bool { !bot.is_empty() && !bot.contains('~') && self.settings.get("uber.bot").map_or(false, |b| b.as_ref() == bot) && self.live(bot) }
    /// Uber.bot: the uberbot's bot id, "" when none or gone
    pub fn uber_bot(&self) -> String { let b = self.settings.get("uber.bot").map(|v| v.into_owned()).unwrap_or_default(); if self.uber_is(&b) { b } else { String::new() } }
    /// Triage.owner: the uberbot, with a thread
    pub fn triage_owner(&self, bot: &str) -> bool { self.uber_is(bot) && self.bots.get(bot).map_or(false, |b| !b.thread.is_empty()) }
    pub fn lines_seen(&self) -> usize { self.seen }
    // ---- the uberbot's registers ----
    fn ubs(&self, k: &str) -> String { self.ub.settings.get(k).cloned().unwrap_or_default() }
    /// Ub.uid, Ub.me
    pub fn uid(&self) -> String { self.ubs("uber.uid") }
    pub fn me(&self) -> String { self.ubs("machine.id") }
    /// Ub.on: this machine has an id and an uberbot of its own to sync
    pub fn ub_on(&self) -> bool { !self.me().is_empty() && !self.uid().is_empty() && self.bots.get(&self.ubs("uber.bot")).map_or(false, |b| !b.deleted) }
    /// Ub.vv.of: the highest op of an origin this machine has
    pub fn vv(&self, uid: &str, origin: &str) -> u64 { self.ubs(&format!("uber.vv.{uid}.{origin}")).parse().unwrap_or(0) }
    pub fn hlc(&self, uid: &str) -> String { self.ubs(&format!("uber.hlc.{uid}")) }
    /// a register's op (JSON text), "" when it has none
    pub fn reg(&self, uid: &str, key: &str) -> String { self.ubs(&format!("uber.r.{uid}.{key}")) }
    /// Ub.lease: (holder, term)
    pub fn lease(&self) -> (String, u64) { let v: Value = serde_json::from_str(&self.reg(&self.uid(), "lease")).unwrap_or(Value::Null); (v["holder"].as_str().unwrap_or("").to_string(), v["term"].as_u64().unwrap_or(0)) }
    /// Build a `LeaseGuard` for `uid` from the replicated `uber.r.<uid>.lease` register,
    /// honouring `Offered`, `revoked`, `update.probation` (law I12), and `CLOCK_BOOTTIME` expiry.
    pub fn lease_guard_for(&self, uid: &str) -> super::lease::LeaseGuard {
        let mut g = super::lease::LeaseGuard::new(self.me());
        if self.setting("update.probation", "") == "on" {
            g.set_probation(true);
        }
        let raw = self.reg(uid, "lease");
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            let holder = v["holder"].as_str().unwrap_or("").to_string();
            if !holder.is_empty() {
                let term = v["term"].as_u64().unwrap_or(0);
                let state = match v["state"].as_str() {
                    Some("offered") => super::ident::LeaseState::Offered,
                    _ => super::ident::LeaseState::Held,
                };
                let arbiter = match v["arbiter"].as_str() {
                    Some("control_plane") => super::lease::Arbiter::ControlPlane,
                    _ => super::lease::Arbiter::Person,
                };
                let rec = super::lease::LeaseRecord {
                    bid: super::ident::BotId::new(uid),
                    holder,
                    term,
                    state,
                    from: v["from"].as_str().unwrap_or("").to_string(),
                    why: v["why"].as_str().unwrap_or("").to_string(),
                    arbiter,
                    granted_boot_ms: v["granted_boot_ms"].as_u64().unwrap_or(0),
                    ttl_ms: v["ttl_ms"].as_u64().unwrap_or(super::lease::DEFAULT_LEASE_TTL_MS),
                    margin_ms: v["margin_ms"].as_u64().unwrap_or(super::lease::DEFAULT_FENCE_MARGIN_MS),
                    revoked: v["revoked"].as_bool().unwrap_or(false),
                };
                g.apply_replicated(rec);
            }
        }
        g
    }
    /// Ub.holder.me: this machine holds the conversation (and with no lease yet, the only machine there is does).
    /// Enforces `LeaseGuard` (law I3 `Offered`, law I12 `no_claim_on_probation`, `revoked`, and `CLOCK_BOOTTIME` fencing).
    pub fn holder_me(&self) -> bool {
        let uid = self.uid();
        let h = self.lease().0;
        if h.is_empty() {
            return self.setting("update.probation", "") != "on";
        }
        let g = self.lease_guard_for(&uid);
        g.may_act(&super::ident::BotId::new(uid), super::lease::boot_time_ms()).is_ok()
    }
    /// Ub.pin: where a routine (global id) is pinned
    pub fn pin(&self, gid: &str) -> String { let v: Value = serde_json::from_str(&self.reg(&self.uid(), &format!("routine:{gid}"))).unwrap_or(Value::Null); v["pin"].as_str().unwrap_or("").to_string() }

    /// Ub.bound.thread: the thread a machine's replica of the uberbot is bound to
    pub fn bound_thread(&self, machine: &str) -> String { let v: Value = serde_json::from_str(&self.reg(&self.uid(), &format!("bind:{machine}"))).unwrap_or(Value::Null); v["thread"].as_str().unwrap_or("").to_string() }
    /// Ub.link: the link a machine was reached over
    pub fn ub_link(&self, machine: &str) -> String { self.ubs(&format!("uber.link.{}.{machine}", self.uid())) }
    /// Ub.thread.far: the uberbot's thread on a machine as the mirror here names it ("" when not known)
    fn thread_far(&self, machine: &str) -> String { let (l, t) = (self.ub_link(machine), self.bound_thread(machine)); if l.is_empty() || t.is_empty() { String::new() } else { format!("{l}~{t}") } }
    /// Triage.thread: the uberbot's thread here, "" when there is none
    pub fn triage_thread(&self) -> String { self.bots.get(&self.uber_bot()).map(|b| b.thread.clone()).unwrap_or_default() }
    /// Ub.chat: the thread that holds the uberbot's conversation now: here while this machine holds the lease or no other machine's thread is known
    pub fn ub_chat(&self) -> String { let far = self.thread_far(&self.lease().0); if self.holder_me() || far.is_empty() { self.triage_thread() } else { far } }
    /// Ub.chat.is: one of the uberbot's threads: its own, or a replica's elsewhere
    pub fn chat_is(&self, sel: &str) -> bool {
        if sel.is_empty() { return false }
        self.triage_thread() == sel || self.ubs(&format!("uber.origins.{}", self.uid())).split(' ').any(|m| !m.is_empty() && self.thread_far(m) == sel)
    }
    /// Lr.dest: where a report for `by` goes: the thread that holds the uberbot's conversation when `by` is one of its threads, else `by`
    pub fn lr_dest(&self, by: &str) -> String { if self.chat_is(by) { let c = self.ub_chat(); if c.is_empty() { by.to_string() } else { c } } else { by.to_string() } }
    /// Private.owner: the coordinator a back-office thread belongs to, "" for any other thread
    pub fn private_owner(&self, thread: &str) -> String {
        let Some(rest) = thread.strip_prefix("mailcoord-") else { return String::new() };
        if self.private_owners_seeded {
            match self.private_owners.get(thread) {
                Some(bot)
                    if self.uber_is(bot)
                        && rest.strip_prefix(bot.as_str()).is_some_and(|r| r.starts_with('-')) =>
                {
                    bot.clone()
                }
                _ => String::new(),
            }
        } else {
            let bot = self.setting(&format!("mail.private.owner.{thread}"), "");
            if self.uber_is(&bot)
                && rest.strip_prefix(bot.as_str()).is_some_and(|r| r.starts_with('-'))
            {
                bot
            } else {
                String::new()
            }
        }
    }
    pub fn private_is(&self, thread: &str) -> bool {
        let Some(rest) = thread.strip_prefix("mailcoord-") else { return false };
        if self.private_owners_seeded {
            self.private_owners.get(thread).is_some_and(|bot| {
                self.uber_is(bot)
                    && rest.strip_prefix(bot.as_str()).is_some_and(|r| r.starts_with('-'))
            })
        } else {
            !self.private_owner(thread).is_empty()
        }
    }
    /// Run.of: a mail run that still counts (Runs.gate: the mailroom is on or the bot is the owner, and it is no back office)
    pub fn run_of(&self, thread: &str) -> Option<&super::mail::mailbox::Run> { self.mail.run_of(thread).filter(|r| (self.setting("mail.on", "off") == "on" || self.triage_owner(&r.bot)) && !self.private_is(&r.thread)) }
    /// Run.is
    pub fn run_is(&self, thread: &str) -> bool { self.private_is(thread) || self.run_of(thread).is_some() }
    /// Run.bot: the bot a thread works for: a run's and a back office's owner, else the thread's own bot
    pub fn run_bot(&self, thread: &str) -> Option<&Bot> {
        if let Some(r) = self.run_of(thread) { return self.bots.get(&r.bot).filter(|b| !b.deleted) }
        if self.private_is(thread) { return self.bots.get(&self.private_owner(thread)).filter(|b| !b.deleted) }
        self.bots.values().find(|b| !b.deleted && b.thread == thread)
    }
    /// Triage.is: a run of the owner's triage
    pub fn triage_is(&self, thread: &str) -> bool { self.mail.run_of(thread).map_or(false, |r| self.triage_owner(&r.bot) && !self.private_is(&r.thread)) }
    /// Triage.managed: work the coordinator answers for: its triage and back office, another bot's thread, a thread it (or its triage) launched
    pub fn managed(&self, thread: &str) -> bool {
        let (tt, by) = (self.triage_thread(), self.launched.get(thread).cloned().unwrap_or_default());
        self.triage_is(thread) || self.private_is(thread) || (!tt.is_empty() && self.bot_threads.contains(thread) && thread != tt) || (!by.is_empty() && (by == tt || self.triage_is(&by)))
    }
    pub fn is_bot_thread(&self, thread: &str) -> bool { self.bot_threads.contains(thread) }
    /// A peer reports on the board. Keep counting it after synthesis or stop, since
    /// the room can close before the peer that posted its last message ends its turn.
    /// An existing thread that joined (bots/adopt.rs) is its own again once the swarm is over.
    pub fn swarm_member(&self, thread: &str) -> bool {
        self.member_rooms.get(thread).is_some_and(|rooms| rooms.iter().any(|id| self.room(id).is_some_and(|r| r.swarm() && (!r.ended() || crate::state::visible::adopted_at(&self.setting(&format!("room.member.{id}.{THREAD}{thread}"), "")) == 0))))
    }

    fn ckpt_path(store: &Store) -> std::path::PathBuf { crate::ckpt::dir(store.path()).join("bots.json") }
    /// The saved world (ckpt/bots.json) when it is of this log; `sync` folds what is past it.
    pub fn load(store: &Store) -> Option<World> {
        let mut w: World = crate::ckpt::load_json(&Self::ckpt_path(store), store, crate::ckpt::stamps::BOTS, |w: &World| w.seen)?;
        crate::ckpt::saved("bots", w.seen);
        if crate::ckpt::check_on() { let (s, n, a) = (store.clone(), w.seen, serde_json::to_value(&w).unwrap_or_default()); std::thread::spawn(move || { let mut f = World::default(); let _ = f.sync_to(&s, n); crate::ckpt::check("bots world", a, serde_json::to_value(&f).unwrap_or_default()) }); }
        if w.settings.len() > 2_000 { let _ = w.settings.compact_to(&crate::ckpt::dir(store.path()).join("bots_settings.bin")); }
        w.seed_recall_threads();
        w.seed_private_owners();
        w.mail.rebuild_indexes();
        Some(w)
    }
    /// Save what is folded (the log lines `seen` covers, which the caller's `sync` has just brought up to date).
    pub fn save(&self, store: &Store) { if crate::ckpt::due("bots", self.seen) { crate::ckpt::save_json(&Self::ckpt_path(store), store, self.seen, crate::ckpt::stamps::BOTS, self); crate::ckpt::saved("bots", self.seen) } }
    /// Advance `ckpt/bots.json` off-lock by loading the existing on-disk checkpoint,
    /// folding only the tail lines up to `target_lines`, and saving atomically.
    /// Returns `true` if a valid checkpoint was found on disk (and advanced if needed),
    /// or `false` if no valid checkpoint exists on disk (caller falls back to an in-memory snapshot).
    pub fn advance_checkpoint(store: &Store, target_lines: usize) -> bool {
        let Some(mut w) = crate::ckpt::load_json::<World>(
            &Self::ckpt_path(store),
            store,
            crate::ckpt::stamps::BOTS,
            |w: &World| w.seen,
        ) else {
            return false;
        };
        let target = target_lines.min(store.len());
        if w.seen < target {
            if let Err(e) = w.sync_to(store, target) {
                eprintln!("checkpoint: bots advance fold failed: {e:#}");
                return false;
            }
            w.steps.clear();
            w.clear_threads_dirty();
        }
        // (`bots_settings.bin` is not written here: it is the live world's own overflow file, made at its start; this copy is dropped below)
        w.save(store);
        true
    }
}

/// A log line pre-parsed strictly off-lock so `bots.world.write()` avoids `serde_json::from_str`.
pub struct PreparsedBotLine {
    pub raw: String,
    pub parsed: Option<(&'static str, Value)>,
}

impl World {
    /// Returns the static event name if `bots::World` folds this event type.
    #[inline]
    pub fn world_event_name(t: &str) -> Option<&'static str> {
        Some(match t {
            "RecallNotedV2" => "RecallNotedV2",
            "RecallViewV2" => "RecallViewV2",
            "RecallNoted" => "RecallNoted",
            "RecallView" => "RecallView",
            "TurnUsage" => "TurnUsage",
            "MessageFrom" => "MessageFrom",
            "DeviceRegistered" => "DeviceRegistered",
            "DeviceDropped" => "DeviceDropped",
            "DevicePrefs" => "DevicePrefs",
            "ThreadLaunched" => "ThreadLaunched",
            "ActivityLogged" => "ActivityLogged",
            "RunSet" => "RunSet",
            "CharterSet" => "CharterSet",
            "DecisionLogged" => "DecisionLogged",
            "ModesSet" => "ModesSet",
            "BotSet" => "BotSet",
            "BotDeleted" => "BotDeleted",
            "RoomSet" => "RoomSet",
            "RoomDeleted" => "RoomDeleted",
            "RoomPosted" => "RoomPosted",
            "HookSet" => "HookSet",
            "HookHit" => "HookHit",
            "RoutineSet" => "RoutineSet",
            "RoutineDeleted" => "RoutineDeleted",
            "RoutineFired" => "RoutineFired",
            "MemorySaved" => "MemorySaved",
            "MemoryForgot" => "MemoryForgot",
            "SpaceSet" => "SpaceSet",
            "SpacePageSet" => "SpacePageSet",
            "PeerSet" => "PeerSet",
            "RoutinePlan" => "RoutinePlan",
            "RoutineSlot" => "RoutineSlot",
            "RoutineDone" => "RoutineDone",
            "SettingSet" => "SettingSet",
            "MessagePosted" => "MessagePosted",
            "ThreadCreated" => "ThreadCreated",
            "TaskSet" => "TaskSet",
            "UberSet" => "UberSet",
            "UberOp" => "UberOp",
            "ConvSet" => "ConvSet",
            "MailPosted" => "MailPosted",
            "MailMarked" => "MailMarked",
            "MailTagged" => "MailTagged",
            "TurnChanged" => "TurnChanged",
            "AskOpened" => "AskOpened",
            "AskClosed" => "AskClosed",
            "QueueTaken" => "QueueTaken",
            "BotWoke" => "BotWoke",
            "ProjectCreated" => "ProjectCreated",
            "ProjectRemoved" => "ProjectRemoved",
            "MessageDeleted" => "MessageDeleted",
            "RoomPostDeleted" => "RoomPostDeleted",
            "FocusPillarSet" => "FocusPillarSet",
            "FocusDecisionSet" => "FocusDecisionSet",
            "FocusDecisionActed" => "FocusDecisionActed",
            "FocusCommitmentSet" => "FocusCommitmentSet",
            "FocusCommitmentActed" => "FocusCommitmentActed",
            "FocusBriefLogged" => "FocusBriefLogged",
            "FocusOvernightLaunched" => "FocusOvernightLaunched",
            "FocusCalendarBlockLogged" => "FocusCalendarBlockLogged",
            "ProjectStateSet" => "ProjectStateSet",
            _ => return None,
        })
    }

    #[inline]
    fn skip_stateless(t: &str, line: &str) -> bool {
        if t == "SettingSet" {
            // Most settings are irrelevant. Check the key once instead of scanning
            // entire transcripts for every prefix. Leave unusual layouts, escapes
            // and duplicate keys to the normal JSON decoder.
            if let Some((key, rest)) = line.strip_prefix(r#"{"$":"SettingSet","key":""#).and_then(|s| s.split_once('"')) {
                if !key.contains('\\') && !kept(key) && !uber_setting(key) && !key.starts_with(super::mail::LOOP_OPEN) && !rest.contains(r#""key""#) {
                    return true;
                }
            }
        }
        if t == "ActivityLogged" && !line.contains("fallback-blocked") {
            return true;
        }
        false
    }

    /// Cheap off-lock estimate of whether `preparse_lines` will parse `line`.
    #[inline]
    pub fn may_parse_line(
        line: &str,
        known_bot_threads: &HashSet<String>,
        known_swarm_members: &HashSet<String>,
    ) -> bool {
        let Some(t) = crate::session::event_type(line).and_then(Self::world_event_name) else { return false };
        if Self::skip_stateless(t, line) {
            return false;
        }
        match t {
            "MessagePosted" => {
                if line.contains("\"role\":\"user\"") { return true }
                let th = line.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
                known_bot_threads.contains(th)
            }
            "ModesSet" => {
                let th = line.split_once("\"id\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
                known_bot_threads.contains(th)
            }
            "MessageFrom" => {
                let th = line.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
                known_bot_threads.contains(th)
            }
            "TurnChanged" | "QueueTaken" => {
                let end = t == "TurnChanged" && (line.contains("\"state\":\"completed\"") || line.contains("\"state\":\"failed\""));
                if end { return true }
                let th = line.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
                known_bot_threads.contains(th) || known_swarm_members.contains(th)
            }
            "TurnUsage" => {
                let th = line.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
                known_swarm_members.contains(th)
            }
            _ => true,
        }
    }

    /// Pre-parse relevant log lines strictly OFF-LOCK before acquiring `bots.world.write()`.
    pub fn preparse_lines(
        lines: Vec<String>,
        known_bot_threads: &HashSet<String>,
        known_swarm_members: &HashSet<String>,
    ) -> Vec<PreparsedBotLine> {
        let mut bot_threads = known_bot_threads.clone();
        let mut out = Vec::with_capacity(lines.len());
        for raw in lines {
            let Some(t) = crate::session::event_type(&raw).and_then(Self::world_event_name) else {
                out.push(PreparsedBotLine { raw, parsed: None });
                continue;
            };
            if Self::skip_stateless(t, &raw) {
                out.push(PreparsedBotLine { raw, parsed: None });
                continue;
            }
            let parse_now = match t {
                "BotSet" => true,
                "MessagePosted" => {
                    raw.contains("\"role\":\"user\"")
                        || raw.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).is_some_and(|th| bot_threads.contains(th))
                }
                "ModesSet" => {
                    raw.split_once("\"id\":\"").and_then(|(_, r)| r.split('"').next()).is_some_and(|th| bot_threads.contains(th))
                }
                "MessageFrom" => {
                    raw.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).is_some_and(|th| bot_threads.contains(th))
                }
                "TurnChanged" | "QueueTaken" => {
                    let end = t == "TurnChanged" && (raw.contains("\"state\":\"completed\"") || raw.contains("\"state\":\"failed\""));
                    end || raw.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).is_some_and(|th| bot_threads.contains(th) || known_swarm_members.contains(th))
                }
                "TurnUsage" => {
                    raw.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).is_some_and(|th| known_swarm_members.contains(th))
                }
                _ => true,
            };
            let parsed = if parse_now {
                serde_json::from_str::<Value>(&raw).ok().map(|v| {
                    if t == "BotSet" {
                        let th = s(&v, "thread");
                        if !th.is_empty() {
                            bot_threads.insert(th.to_string());
                        }
                    }
                    (t, v)
                })
            } else {
                None
            };
            out.push(PreparsedBotLine { raw, parsed });
        }
        out
    }

    #[inline]
    fn should_apply_line(&self, t: &str, line: &str) -> bool {
        if Self::skip_stateless(t, line) {
            return false;
        }
        if t == "TurnChanged" || t == "QueueTaken" {
            let th = line.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
            // Triage.thread.end & projindex::noted: any thread's end updates its project's last_state (and is the uberbot's news once there is one; rare lines); every other turn line only matters for bots and runs
            let end = t == "TurnChanged" && (line.contains("\"state\":\"completed\"") || line.contains("\"state\":\"failed\""));
            if !end && !self.bot_threads.contains(th) && self.mail.run_of(th).is_none() && !self.member_rooms.contains_key(th) { return false }
        }
        if t == "TurnUsage" {
            let th = line.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
            if !self.member_rooms.contains_key(th) { return false }
        }
        if t == "ModesSet" {
            let th = line.split_once("\"id\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
            if !self.bot_threads.contains(th) { return false }
        }
        if t == "MessagePosted" {
            let th = line.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
            if !self.bot_threads.contains(th) && !line.contains("\"role\":\"user\"") { return false }
        }
        if t == "MessageFrom" {
            let th = line.split_once("\"thread\":\"").and_then(|(_, r)| r.split('"').next()).unwrap_or("");
            if !self.bot_threads.contains(th) { return false }
        }
        true
    }

    /// Fold pre-parsed lines starting at 0-based `from` under `bots.world.write()` without JSON parsing on pre-parsed entries.
    pub fn apply_preparsed(&mut self, store: &Store, from: usize, items: &[PreparsedBotLine]) {
        let end = from + items.len();
        if self.seen < from || self.seen >= end { return }
        let skip = self.seen - from;
        for (i, item) in items[skip..].iter().enumerate() {
            let at = self.seen + i;
            self.line = at + 1;
            let parsed = item.parsed.as_ref();
            store.fold(at, &item.raw, |l| self.apply_preparsed_line(l, parsed));
            if !self.room_dead.is_empty() { self.settle_rooms(store) }
        }
        self.seen = end;
    }

    fn apply_preparsed_line(&mut self, line: &str, parsed: Option<&(&'static str, Value)>) {
        let Some(t) = parsed.map(|(t, _)| *t).or_else(|| crate::session::event_type(line).and_then(Self::world_event_name)) else { return };
        if !self.should_apply_line(t, line) {
            return;
        }
        if let Some((_, v)) = parsed {
            self.apply(t, v);
        } else if let Ok(e) = serde_json::from_str::<Value>(line) {
            self.apply(t, &e);
        }
    }
}

impl World {
    pub fn sync(&mut self, store: &Store) -> anyhow::Result<()> { self.sync_to(store, store.len()) }
    /// Fold lines pre-read outside `bots.world` starting at 0-based `from`.
    pub fn apply_preloaded(&mut self, store: &Store, from: usize, lines: &[String]) {
        let end = from + lines.len();
        if self.seen < from || self.seen >= end { return }
        let skip = self.seen - from;
        for (i, l) in lines[skip..].iter().enumerate() {
            let at = self.seen + i;
            self.line = at + 1;
            store.fold(at, l, |l| self.apply_line(l));
            if !self.room_dead.is_empty() { self.settle_rooms(store) }
        }
        self.seen = end;
    }
    pub fn sync_to(&mut self, store: &Store, total: usize) -> anyhow::Result<()> {
        while self.seen < total {
            let end = (self.seen + 4096).min(total);
            for (i, l) in store.range(self.seen, end)?.iter().enumerate() { self.line = self.seen + i + 1; let at = self.seen + i; store.fold(at, l, |l| self.apply_line(l)); if !self.room_dead.is_empty() { self.settle_rooms(store) } }
            self.seen = end;
        }
        Ok(())
    }
    /// A deleted room post (`RoomPostDeleted`, session/msgdel.rs) leaves the room's lines: no page, `room_read`, swarm board or mail header reads it again.
    /// The line stays in the log, and the id stays taken (`has_post`), so the same post sent again is still the same post.
    fn settle_rooms(&mut self, store: &Store) {
        for (room, id, at) in std::mem::take(&mut self.room_dead) {
            let needle = serde_json::to_string(&id).unwrap_or_default();
            let Some(lines) = self.room_lines.get_mut(&room) else { continue };
            lines.retain(|l| *l >= at || !store.get(*l - 1).ok().filter(|raw| raw.contains(&needle)).and_then(|raw| serde_json::from_str::<Value>(&raw).ok()).map_or(false, |e| s(&e, "$") == "RoomPosted" && s(&e, "id") == id));
        }
    }
    /// Fold line `line` (1-based) of another store: a linked machine's mirror (net/farstore.rs), renamed to `<link>~<id>`, whose room posts
    /// are read back from that store by the number. Nothing there is acted on: what a step would owe is dropped.
    pub fn apply_numbered(&mut self, line: usize, text: &str) { self.line = line; self.apply_line(text); self.seen = self.seen.max(line); self.steps.clear(); }
    pub fn apply_line(&mut self, line: &str) {
        let Some(t) = crate::session::event_type(line).and_then(Self::world_event_name) else { return };
        if !self.should_apply_line(t, line) { return; }
        if let Ok(e) = serde_json::from_str::<Value>(line) { self.apply(t, &e) }
    }
    fn routine_mut(&mut self, id: &str) -> &mut Routine {
        self.routines.entry(id.to_string()).or_insert_with(|| Routine { id: id.into(), bot: String::new(), name: String::new(), cron: String::new(), prompt: String::new(), on: false, last: 0, created: 0, deleted: true,
            once: 0, tz: String::new(), kind: String::new(), done: false, slot: 0, after: 0, by: String::new() })
    }
    pub fn apply(&mut self, t: &str, e: &Value) {
        let id = s(e, "id").to_string(); let at = n(e, "at");
        match t {
            "BotSet" => {
                let old = self.bots.get(&id).cloned();
                let (created, deleted, th) = old.map_or((0, true, String::new()), |o| (o.created, o.deleted, o.thread));
                let thread = if s(e, "thread").is_empty() { th } else { s(e, "thread").to_string() };
                self.bot_threads.insert(thread.clone());
                self.mail.bot_named(&id, s(e, "name"));
                let (look, auto, color) = super::catrig::of_event(e);
                self.bots.insert(id.clone(), Bot { id, name: s(e, "name").into(), thread, look, auto, color, persona: s(e, "persona").into(), created: if deleted { at } else { created }, deleted: false });
                self.dirty_mask |= DIRTY_THREADS | DIRTY_MAIL_LISTS | DIRTY_RECALL;
            }
            "BotDeleted" => { self.mail.bot_deleted(&id); if let Some(x) = self.bots.get_mut(&id) { x.deleted = true } else { self.bots.insert(id.clone(), Bot { id, name: String::new(), thread: String::new(), look: 0, auto: false, color: String::new(), persona: String::new(), created: 0, deleted: true }); } self.dirty_mask |= DIRTY_THREADS | DIRTY_MAIL_LISTS | DIRTY_RECALL; }
            "RoomSet" => {
                let old = self.rooms.get(&id).cloned().filter(|r| !r.deleted);
                let (created, was) = old.as_ref().map_or((at, (false, false)), |r| (r.created, (r.ephemeral, r.closed)));
                let (ephemeral, closed) = life(e, was);
                self.mail.room_set(&id, s(e, "name"), s(e, "members"), at);
                // the swarm's fields: one left out keeps what the room had (a line from before them, a linked machine's copy)
                let keep = |k: &str, o: Option<&String>| e.get(k).and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| o.cloned().unwrap_or_default());
                let o = old.as_ref();
                let budget = e.get("budget").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_else(|| o.map(|r| r.budget).unwrap_or_default());
                let room = Room { id: id.clone(), name: s(e, "name").into(), members: members_of(s(e, "members")), created, deleted: false, ephemeral, closed, last: at,
                    kind: keep("kind", o.map(|r| &r.kind)), project: keep("project", o.map(|r| &r.project)), goal: keep("goal", o.map(|r| &r.goal)), by: keep("by", o.map(|r| &r.by)),
                    state: keep("state", o.map(|r| &r.state)), reason: keep("reason", o.map(|r| &r.reason)), budget };
                let membership_or_life_changed = o.map_or(true, |prev| prev.members != room.members || prev.live() != room.live());
                if membership_or_life_changed {
                    for th in o.map(|r| r.threads()).unwrap_or_default() { if let Some(v) = self.member_rooms.get_mut(&th) { v.retain(|x| x != &id); if v.is_empty() { self.member_rooms.remove(&th); } } }
                    for th in room.threads() { let v = self.member_rooms.entry(th).or_default(); if !v.contains(&id) { v.push(id.clone()) } }
                    self.dirty_mask |= DIRTY_SWARM_MEMBERS;
                }
                self.rooms.insert(id, room);
            }
            "RoomDeleted" => { if let Some(r) = self.rooms.get_mut(&id) { r.deleted = true; for th in r.threads() { if let Some(v) = self.member_rooms.get_mut(&th) { v.retain(|x| x != &id); if v.is_empty() { self.member_rooms.remove(&th); } } } }
                else { self.rooms.insert(id.clone(), Room { id, name: String::new(), members: vec![], created: 0, deleted: true, ephemeral: false, closed: false, last: 0, kind: String::new(), project: String::new(), goal: String::new(), by: String::new(), state: String::new(), reason: String::new(), budget: Default::default() }); } self.dirty_mask |= DIRTY_SWARM_MEMBERS; }
            "ProjectCreated" => { self.projects.insert(id, (s(e, "title").into(), s(e, "root").into(), false)); }
            "ProjectRemoved" => { if let Some(p) = self.projects.get_mut(&id) { p.2 = true } }
            "ProjectStateSet" => { self.project_state.entry(id).or_default().apply(e); }
            // a turn stopped only to change accounts (settings/driver.rs, `failover`) goes on at once on the next one: it has not ended, and its run stays live, so the
            // restarted session lists its mailroom tools again (Nov 10: every run that failed over came back without mail_dispose, decide or escalate)
            // the room a turn owes its reply to is owed by the turn that goes on
            "TurnChanged" if e["failover"] == true => { if let Some(rt) = self.room_turns.get_mut(s(e, "thread")) { if rt.0.is_empty() { rt.0 = rt.1.clone() } } }
            "TurnChanged" => { let (st, th) = (s(e, "state"), s(e, "thread"));
                let run = self.mail.run_of(th).filter(|r| r.live).cloned();
                let run_was_live = run.is_some();
                if st != "running" { self.steps.push(StepEnd::Turn { thread: th.into(), state: st.into(), run }) }
                if ["completed", "failed", "interrupted"].contains(&st) {
                    self.mail.run_end(th);
                    if run_was_live { self.dirty_mask |= DIRTY_THREADS | DIRTY_MAIL_LISTS; }
                }
                // Room.answer: the turn that starts is owed to the room its message came from; one that completes with the room still owed posts its reply there
                if let Some(rt) = self.room_turns.get_mut(th) {
                    if st == "running" { rt.1 = std::mem::take(&mut rt.0); rt.2 = 0 }
                    else { let (room, line) = (std::mem::take(&mut rt.1), rt.2); if st == "completed" && !room.is_empty() && line > 0 { self.steps.push(StepEnd::RoomReply { thread: th.into(), room, line }) } }
                }
                if let Some(rs) = self.member_rooms.get(th) { self.member_turns.insert(th.into(), st.into());
                    if st == "running" {
                        let (over, live): (Vec<&String>, Vec<&String>) = rs.iter().partition(|r| self.rooms.get(*r).is_some_and(Room::ended));
                        for r in live { self.room_used.entry(r.clone()).or_default().turns += 1 }
                        // still running: the same turn goes on (after a change of accounts), and what was over when it began stays as noted
                        if self.turns.get(th).map(String::as_str) != Some("running") {
                            if over.is_empty() { self.turn_over.remove(th); } else { self.turn_over.insert(th.into(), over.into_iter().cloned().collect()); }
                        }
                    } }
                self.turns.insert(th.into(), st.into()); }
            "TurnUsage" => { if let Some(rs) = self.member_rooms.get(s(e, "thread")) { let t = ["input", "output", "cwrite", "reasoning"].iter().map(|k| n(e, k)).sum::<u64>();
                let over = self.turn_over.get(s(e, "thread"));
                for r in rs { if !(self.rooms.get(r).is_some_and(Room::ended) && over.is_some_and(|o| o.contains(r))) { self.room_used.entry(r.clone()).or_default().tokens += t } } } }
            "ThreadLaunched" => { self.launched.insert(id, s(e, "by").into()); }
            "ActivityLogged" => { if s(e, "kind") == "fallback-blocked" { let th = s(e, "thread"); self.steps.push(StepEnd::Fallback { thread: th.into(), run: self.mail.run_of(th).filter(|r| r.live).cloned() }) } }
            "RunSet" => { self.mail.run_set(s(e, "thread"), s(e, "bot"), s(e, "conv"), s(e, "mail"), at); self.dirty_mask |= DIRTY_THREADS | DIRTY_MAIL_LISTS; }
            "CharterSet" => { self.mail.charter_set(s(e, "bot"), s(e, "text")); }
            "DecisionLogged" => { self.mail.decision(super::mail::mailbox::Decision { id, bot: s(e, "bot").into(), conv: s(e, "conv").into(), run: s(e, "run").into(), text: s(e, "text").into(), reason: s(e, "reason").into(), at }); }
            "ModesSet" => { self.modes.insert(id, (s(e, "runtime").into(), s(e, "interaction").into(), s(e, "model").into())); }
            "QueueTaken" => { let th = s(e, "thread"); if let Some(b) = self.bots.values().find(|b| !b.deleted && b.thread == th).map(|b| b.id.clone()) { let c = self.hops.entry(b).or_default(); *c = if c.held { Hops { now: c.wait, wait: 0, held: false } } else { Hops { now: c.now, wait: 0, held: false } } } }
            "AskOpened" => {
                let tool = s(e, "tool");
                // Personal sign-in can only be handled at the source or in Settings.
                // Keep the thread waiting, but omit it from triage and bot live-state prompts.
                if !tool.starts_with("mcp_oauth:") {
                    self.ask_text.insert(id.clone(), (tool.into(), s(e, "detail").into()));
                    self.steps.push(StepEnd::Ask { id: id.clone(), thread: s(e, "thread").into(), tool: tool.into(), detail: s(e, "detail").into() });
                }
                self.asks.insert(id.clone(), (s(e, "thread").into(), s(e, "kind").into(), true));
            }
            "AskClosed" => { if let Some(a) = self.asks.get_mut(&id) { a.2 = false } }
            "BotWoke" => { let bot = s(e, "bot").to_string(); let busy = self.bots.get(&bot).map_or(false, |b| self.turns.get(&b.thread).map_or(false, |t| t == "running")); let h = n(e, "hop");
                let c = self.hops.entry(bot).or_default(); *c = if busy { Hops { now: c.now, wait: if c.held { c.wait.min(h) } else { h }, held: true } } else { Hops { now: h, wait: 0, held: false } }; }
            // the person deleted a post or a message (session/msgdel.rs): the room's page and the guards' newest posts lose it; a bot thread's message is no longer one to answer
            "RoomPostDeleted" => { let (room, id) = (s(e, "room").to_string(), s(e, "id").to_string());
                if let Some(m) = self.room_meta.get_mut(&room) { m.retain(|p| p.id != id) }
                self.room_dead.push((room, id, self.line)); }
            "MessageDeleted" => { self.recall_v2.remove(s(e, "thread")); self.msgs.remove(&(s(e, "thread").to_string(), s(e, "msg").to_string())); }
            "RoomPosted" => {
                // Room.answer: a bot that posted in the room it was asked in has answered there itself
                if !self.room_turns.is_empty() {
                    if let (Some(room), Some(th)) = (self.rooms.get(s(e, "room")).map(|r| r.name.to_lowercase()), self.named(s(e, "from")).map(|b| b.thread.clone())) { if let Some(rt) = self.room_turns.get_mut(&th) { if rt.1.to_lowercase() == room { rt.1.clear() } } }
                }
                if let Some(r) = self.rooms.get_mut(s(e, "room")) { r.last = r.last.max(at) }
                { let meta = post_meta(e); if !meta.person() && !meta.hub() { self.room_used.entry(s(e, "room").to_string()).or_default().posts += 1 }
                  let keep = super::gate::keep(self.rooms.get(s(e, "room")).filter(|r| r.swarm()).map_or(0, |r| r.members.len()));
                  let q = self.room_meta.entry(s(e, "room").to_string()).or_default(); q.push_back(meta); while q.len() > keep { q.pop_front(); } }
                self.room_lines.entry(s(e, "room").to_string()).or_default().push(self.line); if self.settings.get("mail.on").map_or(true, |v| v.as_ref() != "on") { self.mail.room_post(&id, s(e, "room"), s(e, "from"), s(e, "text"), at); } self.post_ids.insert(id); }
            "ConvSet" => { self.mail.conv_set(&id, s(e, "subject"), s(e, "kind"), super::mail::mailbox::lines_of(s(e, "parts")), s(e, "project"), super::mail::mailbox::lines_of(s(e, "tags")), at); }
            "MailPosted" => { self.mail.mail(super::mail::Hdr { id, conv: s(e, "conv").into(), from: s(e, "from").into(), to: s(e, "to").into(), kind: s(e, "kind").into(), r#ref: s(e, "ref").into(), want: s(e, "want").into(), head: s(e, "head").into(), size: n(e, "size"), at }); }
            "MailMarked" => { self.mail.marked(s(e, "bot"), s(e, "conv"), s(e, "status"), n(e, "seen"), n(e, "until")); }
            "MailTagged" => { self.mail.tagged(s(e, "bot"), s(e, "conv"), super::mail::mailbox::lines_of(s(e, "tags"))); }
            "HookSet" => {
                let old = self.hooks.get(&id).cloned();
                let (bot, name) = (if s(e, "bot").is_empty() { old.as_ref().map(|o| o.bot.clone()).unwrap_or_default() } else { s(e, "bot").into() },
                                   if s(e, "name").is_empty() { old.as_ref().map(|o| o.name.clone()).unwrap_or_default() } else { s(e, "name").into() });
                let (created, last, count) = old.map_or((at, 0, 0), |o| (if o.revoked { at } else { o.created }, o.last, o.count));
                self.hooks.insert(id.clone(), Hook { id, bot, name, created, revoked: b(e, "revoked"), last, count });
            }
            "HookHit" => { if let Some(h) = self.hooks.get_mut(&id) { h.last = at; h.count += 1 } }
            "RoutineSet" => {
                let old = self.routines.get(&id).cloned();
                let after = old.as_ref().map_or(0, |r| r.after);
                let (was_on, deleted, last, created, bot, once, tz, kind, done, slot, by) = old.map_or((false, true, 0, 0, String::new(), 0, String::new(), String::new(), false, 0, String::new()),
                    |o| (o.on, o.deleted, o.last, o.created, o.bot, o.once, o.tz, o.kind, o.done, o.slot, o.by));
                let was = was_on && !deleted; let on = b(e, "on");
                let nb = if s(e, "bot").is_empty() { bot } else { s(e, "bot").into() };
                self.routines.insert(id.clone(), Routine { id, bot: nb, name: s(e, "name").into(), cron: s(e, "cron").into(), prompt: s(e, "prompt").into(), on,
                    last: if !was && on { at } else { last }, created: if deleted { at } else { created }, deleted: false, once, tz, kind, done, after: if was { after } else { 0 }, slot: if !was && on { 0 } else { slot }, by });
            }
            "RoutineDeleted" => { self.routine_mut(&id).deleted = true }
            "RoutineFired" => { self.routine_mut(&id).last = at }
            "RoutinePlan" => { let r = self.routine_mut(&id); r.once = n(e, "once"); r.tz = s(e, "tz").into(); r.kind = s(e, "kind").into(); r.by = s(e, "by").into(); r.done = false;
                // Old logs lack both fields and keep their original scheduling semantics.
                if e["keepSlot"] != true { r.slot = 0; r.after = n(e, "after"); }
            }
            "DeviceRegistered" => { let t = s(e, "token").to_string(); let mute = self.devices.get(&t).map_or(false, |d| d.mute); let registered_at = e["at"].as_u64().unwrap_or(0); let name = s(e, "name").to_string(); let installation = s(e, "installation").to_owned();
                let mut mute = mute;
                let private = self.devices.get(&t).is_some_and(|d| d.private) || (!installation.is_empty() && self.devices.values().any(|d| d.private && d.installation == installation));
                if !installation.is_empty() {
                    self.devices.retain(|_, old| {
                        let same = old.installation == installation && old.kind == s(e,"kind") && old.platform == s(e,"platform") && old.bundle == s(e,"bundle");
                        if same { mute |= old.mute; }
                        !same
                    });
                }
                self.devices.insert(t.clone(), Device { installation, hub_key:s(e,"hubKey").to_owned(), token: t, platform: s(e, "platform").into(), kind: s(e, "kind").into(), env: s(e, "env").into(), bundle: s(e, "bundle").into(), mute, private, registered_at, name }); }
            "DeviceDropped" => { self.devices.remove(s(e, "token")); }
            "DevicePrefs" => {
                let (token, installation) = (s(e, "token"), s(e, "installation"));
                if let (Some(d), Some(m)) = (self.devices.get_mut(token), e["mute"].as_bool()) { d.mute = m }
                // every token of the phone: its alerts and its Live Activities
                if let Some(p) = e["private"].as_bool() { for d in self.devices.values_mut().filter(|d| d.token == token || (!installation.is_empty() && d.installation == installation)) { d.private = p } }
            }
            "RoutineSlot" => { self.routine_mut(&id).slot = n(e, "slot") }
            "RoutineDone" => { self.routine_mut(&id).done = true }
            "MemorySaved" => {
                let (bot, key) = (s(e, "bot"), s(e, "key")); let k = mem_at(bot, key);
                let old = self.mems.get(&k);
                let created = old.map_or(0, |m| m.created);
                let pinned = e["pinned"].as_bool().unwrap_or_else(|| old.is_some_and(|m| m.pinned));
                let scope = e["scope"].as_str().or_else(|| old.map(|m| m.scope.as_str())).unwrap_or_default().to_owned();
                self.mems.insert(k, Mem { pinned, scope, bot: bot.into(), key: key.into(), kind: s(e, "kind").into(), text: s(e, "text").into(), tags: s(e, "tags").into(), created: if created == 0 { at } else { created }, updated: at });
            }
            "RecallNotedV2" => { let line = self.line; self.recall_v2.entry(s(e, "thread").to_string()).or_default().noted(line, e) }
            "RecallViewV2" => { self.recall_v2.entry(s(e, "thread").to_string()).or_default().viewed(e) }
            "RecallNoted" => { let line = self.line; self.recall.entry(s(e, "thread").to_string()).or_default().noted(line, e) }
            "RecallView" => { self.recall.entry(s(e, "thread").to_string()).or_default().viewed(e) }
            "MemoryForgot" => { self.mems.remove(&mem_at(s(e, "bot"), s(e, "key"))); }
            "SpaceSet" => { self.spaces.insert(s(e, "bot").into(), s(e, "spec").into()); }
            "SpacePageSet" => { self.pages.insert(s(e, "bot").into(), (s(e, "html").into(), at)); }
            "PeerSet" => {
                let old = self.peers.get(&id).cloned();
                let (name, url) = (if s(e, "name").is_empty() { old.as_ref().map(|o| o.name.clone()).unwrap_or_default() } else { s(e, "name").into() },
                                   if s(e, "url").is_empty() { old.as_ref().map(|o| o.url.clone()).unwrap_or_default() } else { s(e, "url").into() });
                self.peers.insert(id.clone(), Peer { id, name, url, created: old.map_or(at, |o| if o.revoked { at } else { o.created }), revoked: b(e, "revoked") });
            }
            "UberSet" => { self.settings.insert("uber.bot".into(), s(e, "bot").into()); self.settings.insert("uber.uid".into(), s(e, "uid").into()); self.ub.apply(e); self.dirty_mask |= DIRTY_THREADS | DIRTY_MAIL_LISTS; }
            "UberOp" => { self.ub.apply(e); self.dirty_mask |= DIRTY_THREADS | DIRTY_MAIL_LISTS; }
            "SettingSet" => {
                if !self.recall_threads_seeded && self.settings.is_empty() {
                    self.recall_threads_seeded = true;
                }
                if !self.private_owners_seeded && self.settings.is_empty() {
                    self.private_owners_seeded = true;
                }
                let k = s(e, "key");
                if k == "mail.on" || k == "uber.bot" || k == "uber.uid" || k.starts_with("mail.private.owner.") {
                    self.dirty_mask |= DIRTY_THREADS | DIRTY_MAIL_LISTS;
                }
                if k == "recall.bots" || k.starts_with("recall.bot.") || k.starts_with("recall.thread.") {
                    self.dirty_mask |= DIRTY_RECALL;
                }
                if let Some(th) = k.strip_prefix(super::mail::LOOP_OPEN) { if s(e, "value").is_empty() { self.loops.remove(th); } else { self.loops.insert(th.into(), s(e, "value").into()); } }
                if uber_setting(k) { self.ub.apply(e); }
                if kept(k) {
                    let v = s(e, "value");
                    if let Some(tid) = k.strip_prefix("recall.thread.") {
                        if v == "on" {
                            self.recall_thread_on.insert(tid.to_string());
                        } else {
                            self.recall_thread_on.remove(tid);
                        }
                    } else if let Some(tid) = k.strip_prefix("mail.private.owner.") {
                        if v.is_empty() {
                            self.private_owners.remove(tid);
                        } else {
                            self.private_owners.insert(tid.to_string(), v.to_string());
                        }
                    }
                    if !v.is_empty() {
                        // Once a private mailroom lane has published (`said`) or been handed over (`handed`),
                        // its escalation `mail.private.note.<lane>` is never read again (escalate.rs `private_lost`).
                        if let Some(lane) = k.strip_prefix("mail.private.said.").or_else(|| k.strip_prefix("mail.private.handed.")) {
                            self.settings.remove(&format!("mail.private.note.{lane}"));
                        }
                    }
                    if v.is_empty() && (k.starts_with("owner.mail.id.") || k.starts_with("mail.private.") || k.starts_with("run.") || k.starts_with("triage.") || k.starts_with("words.")) {
                        self.settings.remove(k);
                    } else {
                        self.settings.insert(k.into(), v.into());
                        // Bound the projection on replay as well as on new deliveries.
                        if let Some((bot, _)) = k.strip_prefix("triage.audit.").and_then(|s| s.split_once('.')) {
                            let mut keys = self.settings.keys_with_prefix(&format!("triage.audit.{bot}."));
                            if keys.len() > 32 {
                                keys.sort_unstable();
                                for key in &keys[..keys.len()-32] { self.settings.remove(key); }
                            }
                        }
                    }
                }
            }
            "MessagePosted" => {
                let th = s(e, "thread");
                if self.mail.run_of(th).is_none() && !self.triage_is(th) && !self.private_is(th) {
                    self.focus.apply_event(e);
                }
                if self.bot_threads.contains(th) { self.msgs.insert((th.into(), s(e, "msg").into()), self.line);
                // Room.answer: a new message is from no room until its MessageFrom says so; a reply is the running turn's newest
                match s(e, "role") { "user" => { if let Some(rt) = self.room_turns.get_mut(th) { rt.0.clear() } } "assistant" => { if let Some(rt) = self.room_turns.get_mut(th) { if !rt.1.is_empty() && !s(e, "text").trim().is_empty() { rt.2 = self.line } } } _ => {} } } }
            "FocusPillarSet" | "FocusDecisionSet" | "FocusDecisionActed" | "FocusCommitmentSet" | "FocusCommitmentActed" | "FocusBriefLogged" | "FocusOvernightLaunched" | "FocusCalendarBlockLogged" => {
                self.focus.apply_event(e);
            }
            "MessageFrom" => { if s(e, "kind") == "room" && s(e, "from") == "person" && !s(e, "ref").is_empty() { self.room_turns.entry(s(e, "thread").into()).or_default().0 = s(e, "ref").into() } }
            _ => {}
        }
    }
}

#[cfg(test)]
mod private_owner_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn private_owner_in_memory_index_and_checkpoint_parity() {
        let mut w = World::default();
        w.apply("BotSet", &json!({"id":"ub1","name":"Bub","thread":"t-bub","at":1}));
        w.apply("UberSet", &json!({"bot":"ub1","uid":"u1","at":2}));
        w.apply("SettingSet", &json!({"key":"mail.private.owner.mailcoord-ub1-lane1","value":"ub1","at":3}));
        w.apply("SettingSet", &json!({"key":"mail.private.owner.mailcoord-other-lane2","value":"other","at":4}));
        w.apply("SettingSet", &json!({"key":"mail.private.owner.t-normal","value":"ub1","at":5}));

        assert_eq!(w.private_owner("mailcoord-ub1-lane1"), "ub1");
        assert!(w.private_is("mailcoord-ub1-lane1"));
        assert_eq!(w.private_owner("mailcoord-other-lane2"), "");
        assert!(!w.private_is("mailcoord-other-lane2"));
        assert_eq!(w.private_owner("t-normal"), "");
        assert!(!w.private_is("t-normal"));
        assert_eq!(w.private_owner("mailcoord-ub1-missing"), "");
        assert!(!w.private_is("mailcoord-ub1-missing"));

        // Deserialized checkpoint (private_owners_seeded = false) matches both before and after seed_private_owners()
        let raw = serde_json::to_string(&w).unwrap();
        let mut w2: World = serde_json::from_str(&raw).unwrap();
        assert!(!w2.private_owners_seeded);
        assert_eq!(w2.private_owner("mailcoord-ub1-lane1"), "ub1");
        assert!(w2.private_is("mailcoord-ub1-lane1"));
        assert!(!w2.private_is("t-normal"));
        w2.seed_private_owners();
        assert!(w2.private_owners_seeded);
        assert_eq!(w2.private_owner("mailcoord-ub1-lane1"), "ub1");
        assert!(w2.private_is("mailcoord-ub1-lane1"));

        // Clearing mail.private.owner.* removes from in-memory index
        w2.apply("SettingSet", &json!({"key":"mail.private.owner.mailcoord-ub1-lane1","value":"","at":6}));
        assert_eq!(w2.private_owner("mailcoord-ub1-lane1"), "");
        assert!(!w2.private_is("mailcoord-ub1-lane1"));
    }

    #[test]
    fn a_checkpoint_round_leaves_the_live_settings_file_alone() {
        let d = crate::plat::tmp::dir("bots-ckpt-settings");
        let p = d.join("events.jsonl");
        let set = |i: usize, v: &str| json!({"$":"SettingSet","key":format!("told.key-{i:05}"),"value":v,"at":1}).to_string() + "\n";
        std::fs::write(&p, (0..2_500).map(|i| set(i, "old")).collect::<String>()).unwrap();
        let store = Store::open(&p).unwrap();
        let mut w = World::default(); w.sync(&store).unwrap();
        crate::ckpt::save_json(&World::ckpt_path(&store), &store, w.seen, crate::ckpt::stamps::BOTS, &w);
        let bin = crate::ckpt::dir(store.path()).join("bots_settings.bin");
        let live = World::load(&store).unwrap(); // the start: the live world reads its settings from the file
        assert!(live.settings.is_compacted());
        let made = std::fs::read(&bin).unwrap();
        let tail: Vec<String> = (0..5_100).map(|i| set(i % 100, "new").trim_end().to_string()).collect(); // enough for a round to be due
        store.append_many(&tail.iter().map(String::as_str).collect::<Vec<_>>()).unwrap();
        std::fs::remove_file(&bin).unwrap(); // (the live world keeps its open handle)
        let ck = World::ckpt_path(&store); let before = std::fs::read(&ck).unwrap();
        for _ in 0..100 { // when a round is due is counted for the whole process: another test's world, loaded or saved at this moment, puts it off
            crate::ckpt::saved("bots", 0); assert!(World::advance_checkpoint(&store, store.len()));
            if std::fs::read(&ck).unwrap() != before { break }
        }
        assert!(!bin.exists(), "a round writes bots.json only, not the settings a second time");
        std::fs::write(&bin, made).unwrap();
        assert_eq!(live.setting("told.key-00007", ""), "old", "the live world still reads what it had");
        let again = World::load(&store).unwrap();
        assert_eq!((again.seen, again.settings.len(), again.setting("told.key-00007", "").as_str(), again.setting("told.key-02499", "").as_str()), (7_600, 2_500, "new", "old"));
    }

    #[test]
    #[ignore]
    fn bench_private_owner_14k_threads() {
        let tmp = crate::plat::tmp::dir("bench-bots-priv");
        let mut w = World::default();
        w.apply("BotSet", &json!({"id":"ub1","name":"Bub","thread":"t-bub","at":1}));
        w.apply("UberSet", &json!({"bot":"ub1","uid":"u1","at":2}));
        // Seed 2,500 settings and compact DiskMap (matches production >2k DiskMap)
        for i in 0..2500 {
            w.apply("SettingSet", &json!({"key":format!("told.key-{i:05}"),"value":"1","at":10}));
        }
        for i in 0..50 {
            w.apply("SettingSet", &json!({"key":format!("mail.private.owner.mailcoord-ub1-{i}"),"value":"ub1","at":11}));
        }
        let bin = tmp.join("bots_settings.bin");
        w.settings.compact_to(&bin).unwrap();
        w.seed_private_owners();

        let mut threads: Vec<String> = (0..13_912).map(|i| format!("t1700000000-{i}")).collect();
        for i in 0..50 {
            threads.push(format!("mailcoord-ub1-{i}"));
        }

        // Baseline: old implementation (DiskMap probe + format! on every thread)
        let old_private_is = |w: &World, thread: &str| -> bool {
            let bot = w.setting(&format!("mail.private.owner.{thread}"), "");
            w.uber_is(&bot) && thread.starts_with(&format!("mailcoord-{bot}-"))
        };

        let iters = 20;
        let t0 = std::time::Instant::now();
        let mut old_hits = 0usize;
        for _ in 0..iters {
            for th in &threads {
                if old_private_is(&w, th) { old_hits += 1; }
            }
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = std::time::Instant::now();
        let mut new_hits = 0usize;
        for _ in 0..iters {
            for th in &threads {
                if w.private_is(th) { new_hits += 1; }
            }
        }
        let new_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        assert_eq!(old_hits, new_hits);
        assert_eq!(new_hits, 50 * iters);
        eprintln!(
            "BENCH bots::World::private_is (13,962 threads, compacted DiskMap): before={old_ms:.3} ms, after={new_ms:.4} ms ({:.1}x faster)",
            old_ms / new_ms.max(0.0001)
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bots_world_preparsed_parity_and_bench() {
        use std::time::Instant;
        let tmp = crate::plat::tmp::dir("bots-world-preparse");
        let store = Store::open(&tmp.join("log.jsonl")).unwrap();
        let big_body = "y".repeat(32 * 1024);
        let mut raw_lines: Vec<String> = vec![
            json!({"$":"BotSet","id":"b1","name":"Bub","thread":"t_bot","at":1}).to_string(),
            json!({"$":"UberSet","bot":"b1","uid":"u1","at":2}).to_string(),
            json!({"$":"RoomSet","id":"rm1","name":"Board","members":"bot:b1\nthread:t_sw1","kind":"swarm","state":"running","at":3}).to_string(),
            json!({"$":"RoomPosted","room":"rm1","id":"rp1","from":"b1","text":"hello room","at":4}).to_string(),
            json!({"$":"RoomPosted","room":"rm1","id":"rp2","from":"b1","text":"keep me","at":5}).to_string(),
            json!({"$":"RoomPostDeleted","room":"rm1","id":"rp1","at":6}).to_string(),
            json!({"$":"SettingSet","key":"mail.on","value":"on","at":7}).to_string(),
            json!({"$":"SettingSet","key":"unrelated.ignored.key","value":"val","at":8}).to_string(),
            json!({"$":"ModesSet","id":"t_bot","runtime":"full-access","interaction":"default","model":"opus","at":9}).to_string(),
            json!({"$":"ModesSet","id":"t_other","runtime":"full-access","interaction":"default","model":"opus","at":10}).to_string(),
            json!({"$":"MessageFrom","thread":"t_bot","kind":"room","from":"person","ref":"rm1","at":11}).to_string(),
            json!({"$":"TurnChanged","thread":"t_bot","state":"running","at":12}).to_string(),
            json!({"$":"TurnChanged","thread":"t_sw1","state":"completed","at":13}).to_string(),
            json!({"$":"TurnUsage","thread":"t_sw1","input":100,"output":50,"at":14}).to_string(),
            json!({"$":"ActivityLogged","thread":"t_bot","kind":"fallback-blocked","detail":"x","at":15}).to_string(),
            json!({"$":"ActivityLogged","thread":"t_other","kind":"tool","detail":"ignored","at":16}).to_string(),
            json!({"$":"MessagePosted","thread":"t_other","msg":"m_ign","role":"assistant","text":"ignored","at":17}).to_string(),
        ];
        for i in 0..200usize {
            if i % 3 == 0 {
                raw_lines.push(json!({"$":"MessagePosted","thread":"t_other","msg":format!("mu{i}"),"role":"user","text":big_body,"at":100 + i as u64}).to_string());
            } else if i % 3 == 1 {
                raw_lines.push(json!({"$":"MessagePosted","thread":"t_bot","msg":format!("mb{i}"),"role":"assistant","text":big_body,"at":100 + i as u64}).to_string());
            } else {
                raw_lines.push(json!({"$":"RoomPosted","room":"rm1","id":format!("rpb{i}"),"from":"b1","text":big_body,"at":100 + i as u64}).to_string());
            }
        }
        let refs: Vec<&str> = raw_lines.iter().map(String::as_str).collect();
        store.append_many(&refs).unwrap();

        // Parity: sync_to vs preparse_lines (even with empty known sets, testing BotSet tracking + fallback!) + chunked apply_preparsed
        let mut w_ref = World::default();
        w_ref.sync_to(&store, store.len()).unwrap();

        let lines = store.range(0, store.len()).unwrap();
        let empty = HashSet::new();
        let items = World::preparse_lines(lines, &empty, &empty);
        let mut w_pre = World::default();
        for (chunk_idx, chunk) in items.chunks(64).enumerate() {
            w_pre.apply_preparsed(&store, chunk_idx * 64, chunk);
        }
        let mut v_pre = serde_json::to_value(&w_pre).unwrap();
        let mut v_ref = serde_json::to_value(&w_ref).unwrap();
        // Normalize HashSet/HashMap-backed arrays (`post_ids`, `bot_threads`, `msgs`, `mail.ids`) whose JSON order depends on RandomState.
        for v in [&mut v_pre, &mut v_ref] {
            for key in ["post_ids", "bot_threads", "msgs"] {
                if let Some(arr) = v.get_mut(key).and_then(Value::as_array_mut) {
                    arr.sort_by_cached_key(|x| x.to_string());
                }
            }
            if let Some(arr) = v.get_mut("mail").and_then(|m| m.get_mut("ids")).and_then(Value::as_array_mut) {
                arr.sort_by_cached_key(|x| x.to_string());
            }
        }
        assert_eq!(
            v_pre, v_ref,
            "bots::World apply_preparsed must match sync_to exactly (including settle_rooms)"
        );

        // Microbenchmark: write-lock hold time for 200 large (32 KiB) MessagePosted/RoomPosted lines
        let iters = 10usize;
        let lines = store.range(0, store.len()).unwrap();
        let t_before = Instant::now();
        for _ in 0..iters {
            let mut w = World::default();
            w.apply_preloaded(&store, 0, &lines);
            std::hint::black_box(w.lines_seen());
        }
        let before_ms = t_before.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let mut known_bots = HashSet::new();
        known_bots.insert("t_bot".to_string());
        let mut known_sw = HashSet::new();
        known_sw.insert("t_sw1".to_string());
        let items = World::preparse_lines(lines, &known_bots, &known_sw);
        let t_after = Instant::now();
        for _ in 0..iters {
            let mut w = World::default();
            w.apply_preparsed(&store, 0, &items);
            std::hint::black_box(w.lines_seen());
        }
        let after_ms = t_after.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BENCH bots.world.write hold (200x 32KiB MessagePosted/RoomPosted): before={before_ms:.3}ms -> after={after_ms:.4}ms ({:.1}x)",
            before_ms / after_ms.max(0.0001)
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

