//! A thread's status word and whether the sidebar shows it (docs/ALWAYS-ON.md D11; the sections are present/sections.rs). Pure on the State,
//! so the policy core (state/policy.rs: the look and cut marks) and the binaries that fold a log without the presenter share it.
use crate::shelf::{shelf_of, Shelf};
use crate::state::{State, Turn};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// how long a stop from before the look marks still shows (`looked`), and how recent a project is Active (present/sections.rs)
pub const ACTIVE: u64 = 3 * 86400;
fn get<'a>(st: &'a State, k: &str) -> &'a str { st.settings.get(k).map(String::as_str).unwrap_or("") }
fn num(st: &State, k: &str) -> u64 { get(st, k).parse().unwrap_or(0) }

// ---- one thread ------------------------------------------------------------------------------------------------------------
const ENDED: &str = "\u{1}ended:";
fn bg_lines(v: &str) -> impl Iterator<Item = &str> { v.split('\n').filter(|l| !l.is_empty()) }
fn doing(l: &str) -> &str { l.split('\t').nth(1).unwrap_or("") }
/// Work the thread owns runs after its turn: a background shell, monitor or subagent, a watch, a delegated task not finished, an order waited on.
pub fn owns_work(st: &State, id: &str) -> bool {
    st.pebble.has_active_bg(id)
        || st.pebble.has_active_watch(id)
        || st.pebble.has_active_task(id)
        || st.pebble.has_order_wait(id)
}
/// The person is asked something: an open ask (approval, question, plan, browser), a permission pending, a sign-in or a secret it waits on.
pub fn wants_person(st: &State, id: &str) -> bool {
    st.pebble.has_open_ask(id)
        || st.threads.get(id).map_or(false, |t| t.pending > 0)
        || st.pebble.has_auth_wait(id)
        || st.pebble.has_secret_ask(id)
}
/// `wants_person` when the caller already has `&Thread`, avoiding HashMap lookups via `Thread::pebble_bits`.
#[inline]
pub fn wants_person_of_thread(_st: &State, _id: &str, t: &crate::state::Thread) -> bool {
    t.pending > 0 || (t.pebble_bits & crate::state::PB_WANTS_PERSON) != 0
}
/// Whether a secret request (`secret.ask.<name>` = {thread,...}) waits on the person for this thread (O(1) via PebbleIndex).
pub(crate) fn secret_asks(st: &State, id: &str) -> bool {
    st.pebble.has_secret_ask(id)
}
#[inline]
fn limit_held(st: &State, id: &str) -> bool {
    (!st.queue.is_empty() && st.queue.get(id).map_or(false, |q| q.iter().any(|(m, _)| m.starts_with("fallback:held:")))) || st.pebble.has_provider_resume(id)
}

/// A thread's status word, the one vocabulary of the sidebar and the registry (net/registry.rs stores it for a machine that is off):
/// `needs` (the person is asked), `running`, `limit` (held by a usage limit, it carries on at the reset), `failed`, `cut` (a restart cut its
/// turn), `interrupted`, `monitoring` (its turn is over, work it owns runs), `done` (its last turn completed), `idle`.
/// Ordered: the first that holds is the word.
pub fn status(st: &State, id: &str) -> &'static str {
    let Some(t) = st.threads.get(id) else { return "idle" };
    status_of_thread(st, id, t)
}
/// Precomputed empty-collection flags hoisted outside per-thread loops (`present/sections.rs::facts_here_fast_pre`).
#[derive(Clone, Copy)]
pub struct StateFactsPre {
    pub any_wants_person: bool,
    pub any_limit_held: bool,
    pub has_fallback_held: bool,
    pub has_provider_resume: bool,
    pub any_owns_work: bool,
    pub has_task_parents: bool,
    pub has_live_swarm: bool,
    pub has_runs: bool,
    pub has_pagehost: bool,
}

impl StateFactsPre {
    pub fn of(st: &State) -> Self {
        let has_fallback_held = !st.queue.is_empty()
            && st.queue.values().any(|q| q.iter().any(|(m, _)| m.starts_with("fallback:held:")));
        let has_provider_resume = st.pebble.has_any_provider_resume();
        let has_live_swarm = !st.swarm_of.is_empty()
            && st.rooms_nav.values().any(|r| r.swarm_live());
        Self {
            any_wants_person: st.pebble.has_any_open_ask()
                || st.pebble.has_any_auth_wait()
                || st.pebble.has_any_secret_ask(),
            any_limit_held: has_fallback_held || has_provider_resume,
            has_fallback_held,
            has_provider_resume,
            any_owns_work: st.pebble.has_any_active_bg()
                || st.pebble.has_any_active_watch()
                || st.pebble.has_any_active_task()
                || st.pebble.has_any_order_wait(),
            has_task_parents: st.pebble.has_any_task_parent(),
            has_live_swarm,
            has_runs: !st.runs.is_empty(),
            has_pagehost: st.pebble.has_any_pagehost(),
        }
    }
}

/// Zero-hash-lookup status computed solely from `Thread` fields + synced `Thread::pebble_bits`.
#[inline]
pub fn status_of_thread_bits(t: &crate::state::Thread) -> &'static str {
    use crate::state::{PB_CARRY_WAIT, PB_LIMIT_HELD, PB_OWNS_WORK, PB_SIDEBAR_CUT, PB_WANTS_PERSON};
    if t.deleted { return "idle" }
    let bits = t.pebble_bits;
    if t.pending > 0 || (bits & PB_WANTS_PERSON) != 0 { return "needs" }
    if (bits & PB_LIMIT_HELD) != 0 { return "limit" }
    match t.turn {
        Turn::Running => return "running",
        Turn::Failed => return "failed",
        Turn::Interrupted => {
            if (bits & PB_CARRY_WAIT) != 0 { return "running" }
            if (bits & PB_SIDEBAR_CUT) != 0 { return "cut" }
            return "interrupted";
        }
        Turn::Completed | Turn::Idle => {}
    }
    if (bits & PB_OWNS_WORK) != 0 { return "monitoring" }
    if t.turn == Turn::Completed { "done" } else { "idle" }
}

/// `status` when the caller already has `&Thread` and hoisted `StateFactsPre`: zero hash lookups via `Thread::pebble_bits`.
#[inline]
pub fn status_of_thread_pre(_st: &State, _id: &str, t: &crate::state::Thread, _pre: &StateFactsPre) -> &'static str {
    status_of_thread_bits(t)
}

/// `status` when the caller already has `&Thread`: zero hash lookups via `Thread::pebble_bits`.
#[inline]
pub fn status_of_thread(_st: &State, _id: &str, t: &crate::state::Thread) -> &'static str {
    status_of_thread_bits(t)
}

/// Slow reference oracle for `status_of_thread` (reads `PebbleIndex` and `queue` directly), used by parity tests.
#[cfg(test)]
pub(crate) fn status_of_thread_slow(st: &State, id: &str, t: &crate::state::Thread) -> &'static str {
    if t.deleted { return "idle" }
    if t.pending > 0 || st.pebble.has_open_ask(id) || st.pebble.has_auth_wait(id) || st.pebble.has_secret_ask(id) { return "needs" }
    if limit_held(st, id) { return "limit" }
    if t.turn == Turn::Running || (t.turn == Turn::Interrupted && st.pebble.has_carry_wait(id)) { return "running" }
    match t.turn {
        Turn::Failed => return "failed",
        Turn::Interrupted if st.pebble.has_sidebar_cut(id) => return "cut",
        Turn::Interrupted => return "interrupted",
        _ => {}
    }
    if owns_work(st, id) { return "monitoring" }
    if t.turn == Turn::Completed { "done" } else { "idle" }
}
/// A word that is a stop the person has not chosen: it shows until they look at the thread or settle it.
pub fn abnormal(word: &str) -> bool { matches!(word, "failed" | "cut" | "interrupted") }
/// A word that always shows.
pub fn live(word: &str) -> bool { matches!(word, "needs" | "running" | "limit" | "monitoring") }
/// What Needs you lists: the person is asked, or a stop of one of the person's own threads (`own`) not looked at, written to or settled since.
pub fn needs_you(word: &str, own: bool, looked: bool, settled: bool) -> bool { word == "needs" || (abnormal(word) && own && !looked && !settled) }

/// A thread of the person's: one they started, or one a thread of theirs launched for them. Not a bot's chat or run, a mail run or its coordination,
/// a routine's run, a delegated child (its stop is its parent's to handle), or a thread a bot launched: backend chatter never shows. A bot's
/// failure shows once, as its bot row's state.
pub fn own(st: &State, id: &str) -> bool {
    let uber = st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|t| !t.is_empty());
    let mut kbuf = String::with_capacity(8 + id.len());
    own_fast(st, id, uber, &mut kbuf)
}

/// Fast `own` reusing a caller-provided scratch key buffer and precomputed `uber` bot thread.
pub fn own_fast(st: &State, id: &str, uber: Option<&str>, _kbuf: &mut String) -> bool {
    let bot = |th: &str| st.pebble.is_bot_thread(th) || (!st.runs.is_empty() && st.runs.contains_key(th));
    let backend = |th: &str| bot(th) || st.run_hidden(th) || th.starts_with("run") || th.starts_with("mailcoord-");
    if backend(id) || (!st.swarm_of.is_empty() && st.swarm_of.contains_key(id)) || st.pebble.is_task_child(id) { return false }
    // launched by another thread (`launch.<t>` = kind + launcher): the person's when its launcher is
    // the uberbot's chat works for the person: what it launches is theirs (a lane of a lead, a thread asked for); any other bot's is backend work
    let by = st.pebble.launch_parent(id);
    by.is_empty() || by == id || Some(by) == uber || !backend(by)
}

/// The person opened the thread after it last moved (the mark is written by `look`, at a viewer's view.open).
/// Every stop that exists when this build first runs (`sidebar.looked.since`, written once at that start, agents/groupname.rs) counts as seen: an
/// upgrade starts with an empty Needs you, and the threads stay on their project pages. A message the person sends moves the thread on (it runs,
/// then is done), so it leaves too.
pub fn looked(st: &State, id: &str) -> bool {
    st.threads.get(id).map_or(false, |t| looked_of_thread(st, id, t))
}
#[inline]
pub fn looked_of_thread(st: &State, id: &str, t: &crate::state::Thread) -> bool {
    let l = st.pebble.looked_at(id); let since = st.pebble.looked_since();
    (l > 0 && l >= t.activity) || (since > 0 && t.activity < since)
}
pub fn settled(st: &State, id: &str) -> bool { st.threads.get(id).map_or(false, settled_of_thread) }
#[inline]
pub fn settled_of_thread(t: &crate::state::Thread) -> bool { shelf_of(t) == Shelf::Settled || t.archived }

/// A member of a live swarm (active or paused): its swarm's row stands for it. A member of one that is over is a thread like any other again, so an ask it
/// still has open is never hidden.
pub fn swarm_member(st: &State, id: &str) -> bool { st.swarm_of.get(id).and_then(|r| st.rooms_nav.get(r)).map_or(false, |r| r.swarm_live()) }
/// D11 for a thread of a live state: whether the sidebar shows it.
pub fn visible(st: &State, id: &str) -> bool {
    let Some(t) = st.threads.get(id) else { return false };
    if t.deleted || st.run_hidden(id) { return false }
    // a swarm's member is no row of its own: its swarm's row stands for it, and says when a member asks the person (present/sections.rs)
    if swarm_member(st, id) { return false }
    let w = status(st, id);
    // never hidden: what asks the person, whatever else is true of it (settled, archived, snoozed)
    if w == "needs" { return true }
    if t.archived { return false }
    t.pinned || live(w) || owns_work(st, id) || (abnormal(w) && own(st, id) && !looked(st, id) && !settled(st, id))
}
/// D11 for a row the registry holds (its machine is off): its word and pin alone. The look mark and the launcher are over there, so a stop
/// is listed under its project (dimmed) but never put in Needs you; an ask is.
pub fn visible_word(word: &str, pinned: bool) -> bool { pinned || live(word) || abnormal(word) }

/// Events a viewer's view.open of a thread adds (state/policy.rs `read`): the look mark, only for a thread whose stop it settles the sidebar for.
pub fn look(st: &State, id: &str, now: u64) -> Vec<Value> {
    let Some(t) = st.threads.get(id) else { return vec![] };
    if !abnormal(status(st, id)) || !own(st, id) || num(st, &format!("sidebar.looked.{id}")) >= t.activity.max(1) { return vec![] }
    vec![json!({"$":"SettingSet","key":format!("sidebar.looked.{id}"),"value":now.max(t.activity).to_string(),"at":now})]
}
/// A visit is written at most once in ten minutes for a project (`sidebar.visit.<project id>`): the bench orders by it, and a log line for
/// every thread opened would be noise.
pub fn visit_due(st: &State, project: &str, now: u64) -> bool { !project.is_empty() && project != "scratch" && project != "chats" /* sidebar::SCRATCH / CHATS: the chats with no project */ && num(st, &format!("sidebar.visit.{project}")) + 600 <= now }
/// Events a viewer's view.open of a thread adds for the bench (state/policy.rs `read`): the person was in its project now.
pub fn visit(st: &State, id: &str, now: u64) -> Vec<Value> {
    let Some(t) = st.threads.get(id) else { return vec![] };
    if !visit_due(st, &t.project, now) { return vec![] }
    vec![json!({"$":"SettingSet","key":format!("sidebar.visit.{}", t.project),"value":now.to_string(),"at":now})]
}
/// What a committed change leaves for the sidebar (state/policy.rs `derive`): a turn that starts ends a restart's cut mark.
pub fn meta(st: &State, e: &Value) -> Vec<Value> {
    if e["$"] != "TurnChanged" || e["state"] != "running" { return vec![] }
    let th = e["thread"].as_str().unwrap_or("");
    if th.is_empty() || get(st, &format!("sidebar.cut.{th}")).is_empty() { return vec![] }
    vec![json!({"$":"SettingSet","key":format!("sidebar.cut.{th}"),"value":"","at":e["at"].as_u64().unwrap_or(0)})]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_all_bits_and_status_parity(st: &State, label: &str) {
        let pre = StateFactsPre::of(st);
        for (id, t) in &st.threads {
            let expected_bits = st.compute_pebble_bits(id);
            assert_eq!(t.pebble_bits, expected_bits, "[{label}] pebble_bits mismatch for thread {id}: got {:#06x}, expected {:#06x}", t.pebble_bits, expected_bits);
            let fast = status_of_thread_pre(st, id, t, &pre);
            let direct = status_of_thread(st, id, t);
            let slow = status_of_thread_slow(st, id, t);
            assert_eq!(fast, slow, "[{label}] status_of_thread_pre mismatch for {id}: fast={fast}, slow={slow}");
            assert_eq!(direct, slow, "[{label}] status_of_thread mismatch for {id}: direct={direct}, slow={slow}");
            let wp_fast = wants_person_of_thread(st, id, t);
            let wp_slow = wants_person(st, id);
            assert_eq!(wp_fast, wp_slow, "[{label}] wants_person mismatch for {id}: fast={wp_fast}, slow={wp_slow}");
        }
    }

    #[test] fn owns_work_tracks_active_tasks_and_updates_when_terminal() {
        let mut st = State::new();
        st.apply(&json!({"$":"TaskDelegated","task":"k1","parent":"t1","child":"c1","at":1}));
        assert!(owns_work(&st, "t1"));
        assert!(!owns_work(&st, "t2"));
        st.apply(&json!({"$":"TaskStateSet","task":"k1","state":"done","summary":"ok","at":2}));
        assert!(!owns_work(&st, "t1"));
    }

    #[test]
    fn pebble_bits_parity_across_all_edge_cases_and_rebuild() {
        let mut st = State::new();
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/work/p1","at":1}));

        // 1. Out-of-order events BEFORE ThreadCreated (hydrate on ThreadCreated + thread_mut)
        st.apply(&json!({"$":"AskOpened","id":"ask-pre","thread":"t-pre","kind":"question","tool":"","detail":"hi","options":"","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"auth.wait.t-pre","value":"claude","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"secret.ask.s1","value":r#"{"thread":"t-pre"}"#,"at":2}));
        st.apply(&json!({"$":"TurnQueued","thread":"t-pre","msg":"fallback:held:1","text":"hi","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"provider.resume.t-pre","value":"100","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"carry.wait.t-pre","value":"1","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.cut.t-pre","value":"1","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"bg.t-pre","value":"b1\trunning","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"watch.t-pre","value":"w1\twatching","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"order.wait.t-pre","value":"ord1","at":2}));
        st.apply(&json!({"$":"SettingSet","key":"sidebar.pagehost.t-pre","value":"1","at":2}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk-pre-p","parent":"t-pre","child":"t-pre-child","depth":1,"at":2}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk-pre-c","parent":"t-parent","child":"t-pre","depth":1,"at":2}));
        st.apply(&json!({"$":"RoomSet","id":"sw-pre","name":"Swarm","kind":"swarm","project":"p1","state":"active","members":"thread:t-pre","at":2}));
        st.apply(&json!({"$":"RunSet","thread":"t-pre","bot":"b1","conv":"mail:1","mail":"m1","at":2}));
        st.apply(&json!({"$":"ThreadSnoozed","id":"t-pre","until":9999,"at":2}));

        // Now create t-pre: every single bit must be hydrated! (t-parent not created yet so PB_NON_BOT_TASK_CHILD is still 0)
        st.apply(&json!({"$":"ThreadCreated","id":"t-pre","project":"p1","title":"Pre","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3}));
        assert_eq!(st.threads["t-pre"].pebble_bits, 0xFFFF | crate::state::PB_LIVE_SWARM_MEMBER, "all 16 base bits + PB_LIVE_SWARM_MEMBER must hydrate on out-of-order ThreadCreated");
        assert_all_bits_and_status_parity(&st, "out-of-order-created");
        // Now create t-parent out-of-order: t-pre must gain PB_NON_BOT_TASK_CHILD!
        st.apply(&json!({"$":"ThreadCreated","id":"t-parent","project":"p1","title":"Par","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3}));
        assert_eq!(st.threads["t-pre"].pebble_bits, 0x3_FFFF, "all 18 pebble_bits must be set once parent exists");
        assert_all_bits_and_status_parity(&st, "out-of-order-parent-created");

        // Also test thread_mut hydration when TurnChanged arrives before ThreadCreated
        st.apply(&json!({"$":"SettingSet","key":"auth.wait.t-blank","value":"1","at":3}));
        st.apply(&json!({"$":"TurnChanged","thread":"t-blank","state":"completed","at":4}));
        assert_ne!(st.threads["t-blank"].pebble_bits & crate::state::PB_AUTH_WAIT, 0);
        assert_all_bits_and_status_parity(&st, "thread-mut-blank");

        // 2. Normal threads testing each bit set + clear + multi-entry edge cases
        for id in ["t1", "t2", "t3", "t-bot", "t-child"] {
            st.apply(&json!({"$":"ThreadCreated","id":id,"project":"p1","title":id,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":10}));
            st.apply(&json!({"$":"TurnChanged","thread":id,"state":"completed","at":11}));
        }
        assert_eq!(st.threads["t1"].pebble_bits, 0);
        assert_all_bits_and_status_parity(&st, "clean-threads");

        // AskOpened / AskClosed (two asks on t1, reassign ask2 to t2, close both)
        st.apply(&json!({"$":"AskOpened","id":"a1","thread":"t1","kind":"question","tool":"","detail":"q1","options":"","at":12}));
        st.apply(&json!({"$":"AskOpened","id":"a2","thread":"t1","kind":"approval","tool":"sh","detail":"q2","options":"","at":13}));
        assert_eq!(status(&st, "t1"), "needs");
        assert_all_bits_and_status_parity(&st, "two-asks-t1");
        st.apply(&json!({"$":"AskOpened","id":"a2","thread":"t2","kind":"approval","tool":"sh","detail":"q2","options":"","at":14}));
        assert_eq!(status(&st, "t1"), "needs");
        assert_eq!(status(&st, "t2"), "needs");
        assert_all_bits_and_status_parity(&st, "ask-reassigned");
        st.apply(&json!({"$":"AskClosed","id":"a1","at":15}));
        assert_eq!(status(&st, "t1"), "done");
        assert_eq!(status(&st, "t2"), "needs");
        st.apply(&json!({"$":"AskClosed","id":"a2","at":16}));
        assert_eq!(status(&st, "t2"), "done");
        assert_all_bits_and_status_parity(&st, "asks-closed");

        // auth.wait. and secret.ask. (including reassignment and multiple secrets)
        st.apply(&json!({"$":"SettingSet","key":"auth.wait.t1","value":"codex","at":17}));
        assert_eq!(status(&st, "t1"), "needs");
        assert_all_bits_and_status_parity(&st, "auth-wait-on");
        st.apply(&json!({"$":"SettingSet","key":"auth.wait.t1","value":"","at":18}));
        assert_eq!(status(&st, "t1"), "done");
        assert_all_bits_and_status_parity(&st, "auth-wait-off");

        st.apply(&json!({"$":"SettingSet","key":"secret.ask.k1","value":r#"{"thread":"t1"}"#,"at":19}));
        st.apply(&json!({"$":"SettingSet","key":"secret.ask.k2","value":r#"{"thread":"t1"}"#,"at":20}));
        assert_eq!(status(&st, "t1"), "needs");
        st.apply(&json!({"$":"SettingSet","key":"secret.ask.k2","value":r#"{"thread":"t2"}"#,"at":21}));
        assert_eq!(status(&st, "t1"), "needs");
        assert_eq!(status(&st, "t2"), "needs");
        assert_all_bits_and_status_parity(&st, "secret-reassigned");
        st.apply(&json!({"$":"SettingSet","key":"secret.ask.k1","value":"","at":22}));
        st.apply(&json!({"$":"SettingSet","key":"secret.ask.k2","value":"","at":23}));
        assert_eq!(status(&st, "t1"), "done");
        assert_eq!(status(&st, "t2"), "done");
        assert_all_bits_and_status_parity(&st, "secret-cleared");

        // fallback:held: via TurnQueued / QueueRemoved / QueueTakenOne / QueueTaken
        st.apply(&json!({"$":"TurnQueued","thread":"t1","msg":"m-normal","text":"hi","at":24}));
        assert_eq!(status(&st, "t1"), "done");
        st.apply(&json!({"$":"TurnQueued","thread":"t1","msg":"fallback:held:1","text":"h1","at":25}));
        st.apply(&json!({"$":"TurnQueued","thread":"t1","msg":"fallback:held:2","text":"h2","at":26}));
        assert_eq!(status(&st, "t1"), "limit");
        assert_all_bits_and_status_parity(&st, "fallback-held-two");
        st.apply(&json!({"$":"QueueRemoved","thread":"t1","msg":"fallback:held:1","at":27}));
        assert_eq!(status(&st, "t1"), "limit");
        assert_all_bits_and_status_parity(&st, "fallback-held-one-left");
        st.apply(&json!({"$":"QueueTakenOne","thread":"t1","msg":"fallback:held:2","at":28}));
        assert_eq!(status(&st, "t1"), "done");
        assert_all_bits_and_status_parity(&st, "fallback-held-cleared-one");
        st.apply(&json!({"$":"TurnQueued","thread":"t1","msg":"fallback:held:3","text":"h3","at":29}));
        assert_eq!(status(&st, "t1"), "limit");
        st.apply(&json!({"$":"QueueTaken","thread":"t1","at":30}));
        assert_eq!(status(&st, "t1"), "done");
        assert_all_bits_and_status_parity(&st, "fallback-held-queue-taken");

        // provider.resume.
        st.apply(&json!({"$":"SettingSet","key":"provider.resume.t1","value":"999","at":31}));
        assert_eq!(status(&st, "t1"), "limit");
        assert_all_bits_and_status_parity(&st, "provider-resume-on");
        st.apply(&json!({"$":"SettingSet","key":"provider.resume.t1","value":"","at":32}));
        assert_eq!(status(&st, "t1"), "done");

        // carry.wait. and sidebar.cut. on Interrupted thread
        st.apply(&json!({"$":"TurnChanged","thread":"t2","state":"interrupted","at":33}));
        assert_eq!(status(&st, "t2"), "interrupted");
        st.apply(&json!({"$":"SettingSet","key":"sidebar.cut.t2","value":"1","at":34}));
        assert_eq!(status(&st, "t2"), "cut");
        assert_all_bits_and_status_parity(&st, "sidebar-cut");
        st.apply(&json!({"$":"SettingSet","key":"carry.wait.t2","value":"1","at":35}));
        assert_eq!(status(&st, "t2"), "running");
        assert_all_bits_and_status_parity(&st, "carry-wait-beats-cut");
        st.apply(&json!({"$":"SettingSet","key":"carry.wait.t2","value":"","at":36}));
        assert_eq!(status(&st, "t2"), "cut");
        st.apply(&json!({"$":"SettingSet","key":"sidebar.cut.t2","value":"","at":37}));
        assert_eq!(status(&st, "t2"), "interrupted");
        st.apply(&json!({"$":"TurnChanged","thread":"t2","state":"completed","at":38}));
        assert_all_bits_and_status_parity(&st, "carry-cut-cleared");

        // bg., watch., order.wait.
        st.apply(&json!({"$":"SettingSet","key":"bg.t1","value":"b1\trunning","at":39}));
        assert_eq!(status(&st, "t1"), "monitoring");
        st.apply(&json!({"$":"SettingSet","key":"bg.t1","value":"b1\t\u{1}ended:0","at":40}));
        assert_eq!(status(&st, "t1"), "done");
        st.apply(&json!({"$":"SettingSet","key":"watch.t1","value":"w1\twatching","at":41}));
        assert_eq!(status(&st, "t1"), "monitoring");
        st.apply(&json!({"$":"SettingSet","key":"watch.t1","value":"w1\t\u{1}ended:done","at":42}));
        assert_eq!(status(&st, "t1"), "done");
        st.apply(&json!({"$":"SettingSet","key":"order.wait.t1","value":"ord","at":43}));
        assert_eq!(status(&st, "t1"), "monitoring");
        st.apply(&json!({"$":"SettingSet","key":"order.wait.t1","value":"","at":44}));
        assert_eq!(status(&st, "t1"), "done");
        assert_all_bits_and_status_parity(&st, "bg-watch-order");

        // tasks + bot_threads interaction
        st.apply(&json!({"$":"BotSet","id":"b1","name":"Bot1","thread":"t-bot","at":45}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk1","parent":"t-bot","child":"t-child","depth":1,"at":46}));
        assert_eq!(status(&st, "t-bot"), "monitoring");
        assert_ne!(st.threads["t-child"].pebble_bits & crate::state::PB_TASK_CHILD, 0);
        assert!(!st.pebble.has_non_bot_task_parent("t-child", &st), "bot parent must not hide child");
        st.apply(&json!({"$":"BotDeleted","id":"b1","at":47}));
        assert!(st.pebble.has_non_bot_task_parent("t-child", &st), "after BotDeleted, parent is non-bot");
        st.apply(&json!({"$":"TaskStateSet","task":"tk1","state":"done","summary":"ok","at":48}));
        assert_eq!(status(&st, "t-bot"), "done");
        assert_all_bits_and_status_parity(&st, "tasks-and-bots");

        // swarm_of (RoomSet add/remove/done + RoomDeleted) and runs + snooze + pagehost
        st.apply(&json!({"$":"RoomSet","id":"sw1","name":"Sw","kind":"swarm","project":"p1","state":"active","members":"thread:t3","at":49}));
        assert_ne!(st.threads["t3"].pebble_bits & crate::state::PB_SWARM_MEMBER, 0);
        assert_ne!(st.threads["t3"].pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER, 0);
        st.apply(&json!({"$":"RoomSet","id":"sw1","name":"Sw","kind":"swarm","project":"p1","state":"done","members":"thread:t3","at":50}));
        assert!(!swarm_member(&st, "t3"), "ended swarm member is not live");
        assert_ne!(st.threads["t3"].pebble_bits & crate::state::PB_SWARM_MEMBER, 0);
        assert_eq!(st.threads["t3"].pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER, 0);
        st.apply(&json!({"$":"RoomDeleted","id":"sw1","at":51}));
        assert_eq!(st.threads["t3"].pebble_bits & crate::state::PB_SWARM_MEMBER, 0);
        assert_eq!(st.threads["t3"].pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER, 0);
        st.apply(&json!({"$":"RunSet","thread":"t3","bot":"b1","conv":"mail:2","mail":"m2","at":52}));
        assert_ne!(st.threads["t3"].pebble_bits & crate::state::PB_RUN, 0);
        st.apply(&json!({"$":"ThreadSnoozed","id":"t3","until":1000,"at":53}));
        assert_ne!(st.threads["t3"].pebble_bits & crate::state::PB_SNOOZE, 0);
        st.apply(&json!({"$":"ThreadSnoozed","id":"t3","until":0,"at":54}));
        assert_eq!(st.threads["t3"].pebble_bits & crate::state::PB_SNOOZE, 0);
        assert_all_bits_and_status_parity(&st, "swarm-run-snooze");

        // 3. rebuild_pebble_index() must produce identical pebble_bits for every thread
        let bits_before: HashMap<String, u32> = st.threads.iter().map(|(k, t)| (k.clone(), t.pebble_bits)).collect();
        for t in st.threads.values_mut() { t.pebble_bits = 0xAAAA_AAAA; }
        st.rebuild_pebble_index();
        for (id, prev) in bits_before {
            assert_eq!(st.threads[&id].pebble_bits, prev, "rebuild_pebble_index mismatch for {id}");
        }
        assert_all_bits_and_status_parity(&st, "after-rebuild");
    }

    #[test]
    fn perf_9k_live_flags_pebble_bits_bench() {
        let base_s: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        for p in 0..90usize {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("P{p}"),"root":format!("/work/p{p}"),"at":base_s - 86400 * 30}));
            for j in 0..100usize {
                let idx = p * 100 + j;
                let tid = format!("t{idx}");
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("T {idx}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":base_s - 1000 - idx as u64}));
                if j < 85 {
                    st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"completed","at":base_s - 900 - idx as u64}));
                }
            }
        }
        // Enable EVERY live-hub flag so slow path executes all 9-11 hash probes per thread:
        st.apply(&json!({"$":"AskOpened","id":"a1","thread":"t0","kind":"question","tool":"","detail":"q","options":"","at":base_s}));
        st.apply(&json!({"$":"SettingSet","key":"auth.wait.t1","value":"claude","at":base_s}));
        st.apply(&json!({"$":"SettingSet","key":"secret.ask.s1","value":r#"{"thread":"t2"}"#,"at":base_s}));
        st.apply(&json!({"$":"TurnQueued","thread":"t3","msg":"fallback:held:1","text":"h","at":base_s}));
        st.apply(&json!({"$":"SettingSet","key":"provider.resume.t4","value":"100","at":base_s}));
        st.apply(&json!({"$":"SettingSet","key":"bg.t5","value":"b1\trunning","at":base_s}));
        st.apply(&json!({"$":"SettingSet","key":"watch.t6","value":"w1\twatching","at":base_s}));
        st.apply(&json!({"$":"SettingSet","key":"order.wait.t7","value":"ord","at":base_s}));
        st.apply(&json!({"$":"TaskDelegated","task":"tk1","parent":"t8","child":"t9","depth":1,"at":base_s}));
        st.apply(&json!({"$":"RoomSet","id":"sw1","name":"Sw","kind":"swarm","project":"p0","state":"active","members":"thread:t10","at":base_s}));
        st.apply(&json!({"$":"RunSet","thread":"t11","bot":"b0","conv":"mail:1","mail":"m1","at":base_s}));
        st.apply(&json!({"$":"ThreadSnoozed","id":"t12","until":base_s + 3600,"at":base_s}));

        let pre = StateFactsPre::of(&st);
        assert!(pre.any_wants_person && pre.any_limit_held && pre.any_owns_work && pre.has_task_parents && pre.has_live_swarm && pre.has_runs);

        let pairs: Vec<(&str, &crate::state::Thread)> = st.threads.iter().map(|(k, v)| (k.as_str(), v)).collect();
        let iters = 50usize;
        let t0 = std::time::Instant::now();
        let mut slow_hits = 0usize;
        for _ in 0..iters {
            for &(id, t) in &pairs {
                if status_of_thread_slow(&st, id, t) == "done" { slow_hits += 1; }
            }
        }
        let slow_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = std::time::Instant::now();
        let mut fast_hits = 0usize;
        for _ in 0..iters {
            for &(id, t) in &pairs {
                if status_of_thread_pre(&st, id, t, &pre) == "done" { fast_hits += 1; }
            }
        }
        let fast_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        assert_eq!(slow_hits, fast_hits);
        eprintln!("PERF_LIVE_FLAGS_9K ({} threads): status_slow={slow_ms:.3}ms vs status_bits={fast_ms:.3}ms ({:.1}x faster)", pairs.len(), slow_ms / fast_ms.max(0.0001));
    }
}

