//! The sidebar's sections (docs/ALWAYS-ON.md section 8, D11 and D12), drawn the same by GPUI and the phones. Built on the merged project
//! rows (present/merged.rs, one row per project key across machines); this file decides only what shows where.
//!
//! D11, a thread's visibility: it shows while it is running (or monitoring work it owns), needs the person (an ask, an approval, a question,
//! a sign-in), or stopped abnormally (failed, interrupted, cut by a restart or held by a usage limit) until the person looks at it or settles it.
//! A pinned thread always shows. Everything else is reachable from the project page and Ctrl+K (`jump`), never from the sidebar.
//!
//! D12 as revised 2026-11-23 (docs/ALWAYS-ON.md): Bub; Needs you; Running (every project's, one list); Snoozed (folded); Pinned projects; Recent (id
//! `active`: the BENCH projects the person was in last, `sidebar.visit.<project id>`); the person's groups; All projects (the rest, folded); Quiet.
//! Every thread row says its status as a word (`label`, `tone`), can be snoozed (`snooze`) and, stopped, settled in one press (`settle`).
//! Before that: Bub; Needs you (every machine, gone when empty); Pinned projects; Active (a visible thread or activity in the last
//! ACTIVE days, newest first); Groups (the rest, by git owner then folder, named by Haiku or the person, folded by default); Quiet (nothing for
//! QUIET, folded, never deleted, searchable); Archived (the projects the person put away, folded, last). The automatic groups are a setting, off by default (`sidebar.groups`, `groups_on`): without them
//! the rest stays in Active, and only a group the person made is a section.
//!
//! Settings this hub keeps (all short, all in the lean copy): `sidebar.pin.<key>` (a pinned project: when), `sidebar.group.of.<key>` (a project
//! the person moved: its group id), `sidebar.group.name.<gid>` (the person's name for a group), `sidebar.group.pick.<gid>` (Haiku's,
//! agents/groupname.rs), `sidebar.looked.<thread>` (when the person last opened a thread that stopped abnormally), `sidebar.cut.<thread>` (a
//! restart cut its turn; cleared when a turn starts), `sidebar.fold.<key>` (the person folded a project row: when; its threads are not listed under
//! it, its counts still are, and a thread of it that needs the person is still in Needs you).
use super::merged::{MergedProject, MergedThread};
use crate::state::{State, Turn};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

pub use crate::state::visible::ACTIVE;
pub const QUIET: u64 = 14 * 86400;
/// thread rows under one project row in the sidebar (the rest are counted, and on the project page)
const UNDER: usize = 8;
/// rows of the project page's Recent and Done lists, and of the Ctrl+K list
const PAGE: usize = 60;
const JUMP: usize = 600;
/// Extra headroom kept in `CachedProjFacts::r3_jump_cands` so incremental patching can remove
/// threads that transition into `special` (e.g. start running) without triggering a full rescan.
const JUMP_CACHE_CAP: usize = JUMP + 16;
/// projects in Recent (the bench): the ones the person was in last. The rest are one fold below, All projects.
pub const BENCH: usize = 8;

// the status vocabulary and D11's rule are the state's own (state/visible.rs: the digest and probe binaries fold the look and cut marks too)
pub use crate::state::visible::*;
fn get<'a>(st: &'a State, k: &str) -> &'a str { st.settings.get(k).map(String::as_str).unwrap_or("") }
fn num(st: &State, k: &str) -> u64 { get(st, k).parse().unwrap_or(0) }

/// One thread's facts as the sections read them, from its live state or from the registry's row.
pub struct Th<'a> { t: &'a MergedThread<'a>, word: &'static str, show: bool, needs: bool, kid: bool, settled: bool }
/// An archived thread is gone from every list unless it asks the person (Needs you shows it, so the ask is never hidden).
#[inline]
fn listed(f: &Th) -> bool { (!f.t.archived || f.word == "needs") && !f.t.src.is_some_and(|st| page_host_quiet_of(st, &f.t.id, f.t.thread)) }
#[inline]
fn listed_pre(f: &Th, has_pagehost: bool) -> bool {
    (!f.t.archived || f.word == "needs")
        && (!has_pagehost || !f.t.src.is_some_and(|st| page_host_quiet_of(st, &f.t.id, f.t.thread)))
}
/// A thread a project's page made only to carry its panes (`sidebar.pagehost.<id>`: a rail press on the page of a project with no thread,
/// `viewer.rail {project, ensure}` and the desktop's page) and that nobody has written in yet: it is in no list, so looking at a project's
/// files leaves no "New thread" row behind. Its first message makes it a thread like any other.
pub fn page_host_quiet(st: &State, id: &str) -> bool {
    page_host_quiet_of(st, id, st.threads.get(id))
}
#[inline]
fn page_host_quiet_of(_st: &State, _id: &str, th: Option<&crate::state::Thread>) -> bool {
    th.is_some_and(|t| (t.pebble_bits & crate::state::PB_PAGEHOST) != 0 && t.activity == t.created && t.pending == 0 && matches!(t.turn, Turn::Idle))
}
fn word_of(s: &str) -> &'static str {
    match s { "needs" => "needs", "running" => "running", "limit" => "limit", "failed" => "failed", "cut" => "cut", "interrupted" => "interrupted", "monitoring" => "monitoring", "done" => "done", _ => "idle" }
}
/// Another machine's thread as the sections believe it (D11 for a mirror): a machine that is away or off runs nothing the person can see, so its
/// live words (running, monitoring, a usage hold) are not believed; and what it last said is believed for ACTIVE only: a thread there quiet for
/// longer leaves the sidebar and Needs you, as a local one settles out of them (it stays on the project page and in Ctrl+K). This machine's own
/// threads are never touched. Pure.
pub fn far_word(word: &'static str, away: bool, quiet_for: u64) -> &'static str {
    if quiet_for > ACTIVE && word != "done" { return "idle" }
    if away && matches!(word, "running" | "monitoring" | "limit") { return "idle" }
    word
}
/// When the person hid another machine's thread here (`sidebar.hide.<id>`, s; 0 for never). Hide is this machine's: it asks nothing of that
/// machine (which may be away), and the thread comes back by itself when anything new happens there (its activity passes the mark).
pub fn hidden_at(st: &State, id: &str) -> u64 { num(st, &format!("sidebar.hide.{id}")) }
fn facts<'a>(st: &State, p: &MergedProject, t: &'a MergedThread<'a>, now: u64) -> Th<'a> {
    let mut f = facts_here(t);
    if !t.machine.is_empty() {
        let away = p.machines.iter().any(|m| m["name"].as_str() == Some(t.machine.as_ref()) && m["dim"] == true);
        let hid = hidden_at(st, &t.id) >= t.activity.max(1);
        let w = if hid { "idle" } else { far_word(f.word, away, now.saturating_sub(t.activity)) };
        if w != f.word { f.word = w; f.show = visible_word(w, t.pinned); f.needs = false; }
    }
    f
}
/// `facts` without local `sidebar.hide.*` suppression (for Ctrl+K `jump`, where a hidden far thread is still found), without allocating a dummy `State::new()`.
fn facts_unhidden<'a>(p: &MergedProject, t: &'a MergedThread<'a>, now: u64) -> Th<'a> {
    let mut f = facts_here(t);
    if !t.machine.is_empty() {
        let away = p.machines.iter().any(|m| m["name"].as_str() == Some(t.machine.as_ref()) && m["dim"] == true);
        let w = far_word(f.word, away, now.saturating_sub(t.activity));
        if w != f.word { f.word = w; f.show = visible_word(w, t.pinned); f.needs = false; }
    }
    f
}
fn facts_here<'a>(t: &'a MergedThread<'a>) -> Th<'a> {
    let uber = t.src.and_then(|st| st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty()));
    let mut kbuf = String::with_capacity(48);
    facts_here_fast(t, uber, &mut kbuf)
}
#[inline]
fn facts_here_fast_pre<'a>(t: &'a MergedThread<'a>, uber: Option<&str>, pre: Option<&StateFactsPre>, kbuf: &mut String) -> Th<'a> {
    match t.src {
        Some(st) => {
            let th_opt = t.thread.or_else(|| st.threads.get(t.id.as_ref()));
            let Some(th) = th_opt else {
                return Th { t, word: "idle", show: false, needs: false, kid: false, settled: false };
            };
            let bits = th.pebble_bits;
            // Zero-hash-lookup fast path for completed/idle threads and settled failed/interrupted threads
            // (including delegated task children and ended-swarm members).
            const FAST_NON_PLAIN: u32 = crate::state::PB_WANTS_PERSON
                | crate::state::PB_LIMIT_HELD
                | crate::state::PB_OWNS_WORK
                | crate::state::PB_CARRY_WAIT
                | crate::state::PB_SIDEBAR_CUT
                | crate::state::PB_LIVE_SWARM_MEMBER
                | crate::state::PB_RUN;
            if (bits & FAST_NON_PLAIN) == 0 && th.pending == 0 && !th.deleted && !th.pinned {
                match th.turn {
                    Turn::Completed | Turn::Idle => {
                        let w = if th.turn == Turn::Completed { "done" } else { "idle" };
                        return Th {
                            t,
                            word: w,
                            show: false,
                            needs: false,
                            kid: (bits & crate::state::PB_NON_BOT_TASK_CHILD) != 0,
                            settled: settled_of_thread(th),
                        };
                    }
                    Turn::Failed | Turn::Interrupted if settled_of_thread(th) => {
                        let w = if th.turn == Turn::Failed { "failed" } else { "interrupted" };
                        return Th {
                            t,
                            word: w,
                            show: false,
                            needs: false,
                            kid: (bits & crate::state::PB_NON_BOT_TASK_CHILD) != 0,
                            settled: true,
                        };
                    }
                    _ => {}
                }
            }
            let id = t.id.as_ref();
            let w = match pre {
                Some(p) => status_of_thread_pre(st, id, th, p),
                None => status_of_thread(st, id, th),
            };
            let se = settled_of_thread(th);
            // a delegated child hangs under its parent: it is listed alone when it asks the person, or when it is live
            // (`running`/`monitoring`/`limit`) while none of its parent threads is currently live or pinned in the sidebar
            // (so a project never displays "N running" with zero reachable rows).
            let mut kid = (bits & crate::state::PB_NON_BOT_TASK_CHILD) != 0;
            // member of a live swarm (zero-hash via PB_LIVE_SWARM_MEMBER; its live swarm's row carries it)
            let member = (bits & crate::state::PB_LIVE_SWARM_MEMBER) != 0;
            let run_hidden = (bits & crate::state::PB_RUN) != 0 || crate::state::is_mail_run_id(id);
            if kid && !member && live(w) {
                let parent_visible = st.pebble.task_parents_of(id).is_some_and(|parents| {
                    parents.values().any(|pid| {
                        let Some(pt) = st.threads.get(pid) else { return false };
                        if pt.deleted || pt.archived { return false }
                        let pbits = pt.pebble_bits;
                        if (pbits & crate::state::PB_RUN) != 0 || crate::state::is_mail_run_id(pid) { return false }
                        if pt.pinned { return true }
                        let pw = match pre {
                            Some(p) => status_of_thread_pre(st, pid, pt, p),
                            None => status_of_thread(st, pid, pt),
                        };
                        live(pw)
                    })
                });
                if !parent_visible {
                    kid = false;
                }
            }
            // Fast path for plain `done`/`idle` threads: neither abnormal nor live.
            if w == "done" || w == "idle" {
                let show = !member && !th.deleted && !th.archived && th.pinned && !run_hidden;
                return Th { t, word: w, show, needs: false, kid: kid || member, settled: se };
            }
            let abnormal_w = crate::state::visible::abnormal(w);
            let lk = if abnormal_w && !se { looked_of_thread(st, id, th) } else { false };
            let is_own = if abnormal_w && !lk && !se { crate::state::visible::own_fast(st, id, uber, kbuf) } else { false };
            let show = if member || th.deleted { false }
                else if w == "needs" { !run_hidden }
                else if th.archived { false }
                else if th.pinned || live(w) || (abnormal_w && is_own) { !run_hidden }
                else { false };
            Th { t, word: w, show, needs: !member && needs_you(w, is_own, lk, se), kid: kid || member, settled: se }
        }
        None => { let w = word_of(&t.status); Th { t, word: w, show: visible_word(w, t.pinned), needs: w == "needs", kid: false, settled: w == "done" || w == "idle" } }
    }
}
#[inline]
fn facts_here_fast<'a>(t: &'a MergedThread<'a>, uber: Option<&str>, kbuf: &mut String) -> Th<'a> {
    facts_here_fast_pre(t, uber, None, kbuf)
}

/// The words a row says beside its title (one wording on every client).
pub fn say(word: &str) -> &'static str {
    match word { "needs" => "Needs you", "running" => "Running", "limit" => "Waiting for a usage reset", "failed" => "Failed", "cut" => "Cut by a restart",
        "interrupted" => "Stopped", "monitoring" => "Working in the background", "done" => "Done", _ => "" }
}
/// The dot's word of the older rows (signal.rs `name`), so every client's existing thread row draws a section's row as it is.
fn dot_word(word: &str) -> &'static str {
    match word { "needs" => "blocked", "running" => "active", "limit" | "monitoring" => "waiting", "failed" => "failed", "cut" | "interrupted" => "stopped", "done" => "finished", _ => "inactive" }
}
fn turn_word(word: &str) -> &'static str { match word { "running" => "run", "failed" => "fail", "cut" | "interrupted" => "stop", _ => "idle" } }
/// What a Needs you row wants: approval, question, sign-in, failed, stopped.
fn want(t: &MergedThread, word: &str) -> &'static str {
    match t.src {
        Some(st) if word == "needs" => {
            if st.ask_data.iter().any(|a| a.1 == t.id.as_ref() && a.2 == "approval") || t.thread.or_else(|| st.threads.get(t.id.as_ref())).map_or(false, |x| x.pending > 0) { "approval" }
            else if st.pebble.has_open_ask(&t.id) { "question" } else { "sign-in" }
        }
        _ => match word { "needs" => "question", "failed" => "failed", "cut" | "interrupted" => "stopped", _ => "" },
    }
}
fn mark_of(p: &MergedProject, machine: &str) -> Value {
    if machine.is_empty() { return Value::Null }
    p.machines.iter().find(|m| m["name"] == machine).cloned().unwrap_or_else(|| crate::mirror::mark_of(machine, false))
}
fn mark_short<'a>(p: &'a MergedProject, machine: &str) -> Cow<'a, str> {
    if machine.is_empty() { return Cow::Borrowed("") }
    if let Some(m) = p.machines.iter().find(|m| m["name"].as_str() == Some(machine)) {
        return Cow::Borrowed(m["short"].as_str().unwrap_or(""));
    }
    Cow::Owned(crate::mirror::mark_of(machine, false)["short"].as_str().unwrap_or("").to_string())
}
/// A qualified id as the window keys rows (`<hub>|<id>`); the phones' (`hub` ""), the id alone.
fn qid(hub: &str, id: &str) -> String { if hub.is_empty() { id.to_string() } else { format!("{hub}|{id}") } }
fn thread_row_with_peering(hub: &str, now: u64, p: &MergedProject, f: &Th, folders: &[TaskFolder], folder_id: &str, peering_live: Option<&[(String, String)]>) -> Value {
    thread_row_inner(hub, now, p, f, None, folders, folder_id, false, false, peering_live, None)
}
fn thread_row_with_pre_move(hub: &str, now: u64, p: &MergedProject, f: &Th, folders: &[TaskFolder], folder_id: &str, pre_move: &ProjectMoveTargets<'_>) -> Value {
    thread_row_inner(hub, now, p, f, None, folders, folder_id, false, false, None, Some(pre_move))
}
fn thread_row_needs_with_peering(hub: &str, now: u64, p: &MergedProject, f: &Th, selected: &str, peering_live: Option<&[(String, String)]>) -> Value {
    let wn = want(f.t, f.word);
    let skip_detail_next = matches!(wn, "failed" | "stopped") && (selected.is_empty() || f.t.id.as_ref() != selected);
    thread_row_inner(hub, now, p, f, Some(wn), &[], "", false, skip_detail_next, peering_live, None)
}
fn thread_row_concise_with(hub: &str, now: u64, p: &MergedProject, f: &Th, peering_live: Option<&[(String, String)]>) -> Value {
    thread_row_inner(hub, now, p, f, None, &[], "", true, false, peering_live, None)
}
fn thread_row(hub: &str, now: u64, p: &MergedProject, f: &Th) -> Value {
    thread_row_inner(hub, now, p, f, None, &[], "", false, false, None, None)
}
fn thread_row_inner(hub: &str, now: u64, p: &MergedProject, f: &Th, pre_wn: Option<&'static str>, folders: &[TaskFolder], folder_id: &str, for_concise: bool, skip_detail_next: bool, peering_live: Option<&[(String, String)]>, pre_move: Option<&ProjectMoveTargets<'_>>) -> Value {
    use std::sync::OnceLock;
    static ROW_TMPL_FULL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static ROW_TMPL_NO_DETAIL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    let t = f.t; let off = t.src.is_none();
    let th_ref = t.thread.or_else(|| t.src.and_then(|s| s.threads.get(t.id.as_ref())));
    let provider = th_ref.map_or("", |x| x.provider.as_str());
    let model = th_ref.map_or("", |x| x.model.as_str());
    let wn = pre_wn.unwrap_or_else(|| want(t, f.word));
    let (lbl, tone) = badge(f.word, wn);
    let q = qid(hub, &t.id);
    let hide = if t.machine.is_empty() { String::new() } else { q.clone() };
    let lead = if hide.is_empty() { Value::Array(Vec::new()) } else { json!([{"label":"Hide","action":"thread-hide","value":&hide,"tone":"settle","options":[]}]) };
    let base_map = |full: bool| {
        let mut m = serde_json::Map::with_capacity(if full { 34 } else { 32 });
        m.insert("id".into(), Value::String(String::new()));
        m.insert("title".into(), Value::String(String::new()));
        m.insert("provider".into(), Value::String(String::new()));
        m.insert("word".into(), Value::String(String::new()));
        m.insert("say".into(), Value::String(String::new()));
        m.insert("want".into(), Value::String(String::new()));
        m.insert("status".into(), Value::String(String::new()));
        m.insert("state".into(), Value::String(String::new()));
        m.insert("depth".into(), json!(0));
        m.insert("children".into(), json!(0));
        m.insert("expanded".into(), Value::Bool(false));
        m.insert("agents".into(), Value::String(String::new()));
        m.insert("ago".into(), Value::String(String::new()));
        m.insert("activity".into(), json!(0));
        m.insert("pinned".into(), Value::Bool(false));
        m.insert("machine".into(), Value::String(String::new()));
        m.insert("mark".into(), Value::Null);
        m.insert("project".into(), Value::String(String::new()));
        m.insert("projectKey".into(), Value::String(String::new()));
        m.insert("off".into(), Value::Bool(false));
        m.insert("nav".into(), Value::String(String::new()));
        m.insert("hide".into(), Value::String(String::new()));
        m.insert("lead".into(), Value::Array(Vec::new()));
        m.insert("label".into(), Value::String(String::new()));
        m.insert("tone".into(), Value::String(String::new()));
        m.insert("glyph".into(), Value::String(String::new()));
        m.insert("snooze".into(), Value::Array(Vec::new()));
        m.insert("settle".into(), Value::String(String::new()));
        m.insert("menu".into(), Value::Array(Vec::new()));
        if full {
            m.insert("detail".into(), Value::String(String::new()));
            m.insert("refs".into(), Value::Array(Vec::new()));
            m.insert("checks".into(), Value::String(String::new()));
            m.insert("next".into(), Value::String(String::new()));
            m.insert("model".into(), Value::String(String::new()));
        } else {
            m.insert("refs".into(), Value::Array(Vec::new()));
            m.insert("checks".into(), Value::String(String::new()));
            m.insert("model".into(), Value::String(String::new()));
        }
        m
    };
    let mut rm = if skip_detail_next {
        ROW_TMPL_NO_DETAIL.get_or_init(|| base_map(false)).clone()
    } else {
        ROW_TMPL_FULL.get_or_init(|| base_map(true)).clone()
    };
    {
        let mut it = rm.values_mut();
        *it.next().unwrap() = Value::String(q.clone());
        *it.next().unwrap() = Value::String(if t.title.is_empty() { "New thread".into() } else { t.title.as_ref().into() });
        *it.next().unwrap() = Value::String(provider.into());
        *it.next().unwrap() = Value::String(f.word.into());
        *it.next().unwrap() = Value::String(say(f.word).into());
        *it.next().unwrap() = Value::String(wn.into());
        *it.next().unwrap() = Value::String(dot_word(f.word).into());
        *it.next().unwrap() = Value::String(turn_word(f.word).into());
        let _ = it.next(); // depth 0
        let _ = it.next(); // children 0
        let _ = it.next(); // expanded false
        let _ = it.next(); // agents ""
        *it.next().unwrap() = Value::String(crate::sidebar::ago(now, t.activity));
        *it.next().unwrap() = json!(t.activity);
        *it.next().unwrap() = Value::Bool(t.pinned);
        *it.next().unwrap() = Value::String(t.machine.as_ref().into());
        *it.next().unwrap() = mark_of(p, &t.machine);
        *it.next().unwrap() = Value::String(p.name.as_ref().into());
        *it.next().unwrap() = Value::String(p.key.as_ref().into());
        *it.next().unwrap() = Value::Bool(off);
        *it.next().unwrap() = Value::String(if off { String::new() } else { q.clone() });
        *it.next().unwrap() = Value::String(hide);
        *it.next().unwrap() = lead;
        *it.next().unwrap() = Value::String(lbl.into());
        *it.next().unwrap() = Value::String(tone.into());
        *it.next().unwrap() = Value::String(glyph(f.word, wn).into());
        *it.next().unwrap() = snooze_of_q(&q, f);
        *it.next().unwrap() = Value::String(settle_of_q(&q, f));
        *it.next().unwrap() = thread_menu_for_q(&q, f, p, folders, folder_id, peering_live, pre_move);
        if for_concise {
            let det = t.src.map_or_else(String::new, |s| super::home::detail(s, &t.id, f.word));
            if !det.is_empty() { *it.next().unwrap() = Value::String(det); } else { let _ = it.next(); }
            let _ = it.next(); // refs []
            let _ = it.next(); // checks ""
            let _ = it.next(); // next ""
            if !model.is_empty() { *it.next().unwrap() = Value::String(model.into()); }
        } else if skip_detail_next {
            let settled = !matches!(f.word, "running" | "monitoring");
            if settled {
                let reply = t.src.and_then(|s| s.ext.sum.get(t.id.as_ref())).map_or("", |x| x.last_reply.as_ref());
                if !reply.is_empty() { *it.next().unwrap() = Value::Array(super::home::refs(reply, &p.origin)); } else { let _ = it.next(); }
            } else {
                let _ = it.next();
            }
            let _ = it.next(); // checks ""
            if !model.is_empty() { *it.next().unwrap() = Value::String(model.into()); }
        } else {
            let (det, refs_vec, nx) = super::home::enrich_sections_parts(t.src, &t.id, f.word, &p.origin);
            if !det.is_empty() { *it.next().unwrap() = Value::String(det); } else { let _ = it.next(); }
            if !refs_vec.is_empty() { *it.next().unwrap() = Value::Array(refs_vec); } else { let _ = it.next(); }
            let _ = it.next(); // checks ""
            if !nx.is_empty() { *it.next().unwrap() = Value::String(nx); } else { let _ = it.next(); }
            if !model.is_empty() { *it.next().unwrap() = Value::String(model.into()); }
        }
    }
    let mut row = Value::Object(rm);
    if !folder_id.is_empty() { row["folder"] = Value::String(folder_id.into()); }
    row
}
/// Attach a project's badge (`icon`, `color`, `css`) and raw id (`projectId`) to a Focus row so every client draws the project's mark and links to its page.
fn with_project_mark(mut r: Value, p: &MergedProject) -> Value {
    if let Some(o) = r.as_object_mut() {
        o.insert("icon".into(), Value::String(p.icon.to_string()));
        o.insert("color".into(), Value::String(p.color.as_ref().into()));
        o.insert("css".into(), Value::String(p.css.to_string()));
        o.insert("projectId".into(), Value::String(pid_of(p)));
    }
    r
}
/// A row's status as a word and its tone (`bad`, `run`, `wait`, `ok`): every client draws it as a label beside the title, where a coloured dot
/// alone said almost nothing at a glance (the person, 2026-11-23). ("", "") for a thread with nothing to say (idle).
/// "Waiting" is not one of them: that word is the Waiting section's (a project that waits on the world, `Wait`), so work a thread left running
/// behind its turn is "Background" and a turn held for a usage reset is "Limit".
pub fn badge(word: &str, want: &str) -> (&'static str, &'static str) {
    match (word, want) {
        ("needs", "approval") => ("Approve", "bad"), ("needs", "sign-in") => ("Sign in", "bad"), ("needs", _) => ("Input", "bad"),
        ("failed", _) => ("Failed", "bad"), ("cut" | "interrupted", _) => ("Stopped", "bad"),
        ("running", _) => ("Working", "run"), ("monitoring", _) => ("Background", "wait"), ("limit", _) => ("Limit", "wait"), ("done", _) => ("Done", "ok"),
        _ => ("", ""),
    }
}
/// A row's status glyph (`glyph`): the icon every client draws at the row's start, in its `tone`'s colour, so what a row is (asks, works,
/// finished, failed, waits) reads at a glance without the words (the person, 2026-12-03: "what is this without the icons?"). Names are the
/// desktop's icon set (assets/icons.json); the web and the phones map each to their own. `circle`: a thread with nothing to say.
pub fn glyph(word: &str, want: &str) -> &'static str {
    match (word, want) {
        ("needs", "approval") => "circle-alert", ("needs", "sign-in") => "user", ("needs", _) => "message-square",
        ("failed", _) => "circle-x", ("cut" | "interrupted", _) => "circle-pause",
        ("running", _) => "circle-play", ("monitoring", _) => "radio", ("limit", _) => "clock", ("done", _) => "",
        _ => "circle",
    }
}
/// A section head's glyph (`glyph`): what kind of list it is, beside its title.
pub fn section_glyph(id: &str) -> &'static str {
    match id {
        "needs" => "circle-alert", "running" => "circle-play", "waiting" => "clock", "recent" => "", "agenda" => "bell", "stale" => "archive",
        "chats" => "message-square", "pinned" => "pin", "active" => "history", "all" => "layers", "quiet" => "moon",
        _ if id.starts_with("group:") => "folder",
        _ => "",
    }
}
/// The fold of a section that is open unless the person shut it (`sec:<id>.shut`): Needs you, Running, Chats, Pinned and Recent. Every head
/// of the sidebar folds (the person, 2026-12-03: "I can't collapse stuff?"); these start open, the others (`sec:<id>`) start shut.
pub fn shut_key(id: &str) -> String { format!("sec:{id}.shut") }
const SHUTS: [&str; 5] = ["needs", "running", "chats", "pinned", "active"];
/// Make a listed section foldable with `shut_key`: its head keeps its count, its rows go while it is shut (a search opens it).
fn shuttable(mut s: Value, c: &Ctx) -> Value {
    let id = text_of(&s, "id").to_string();
    if s["rows"].as_array().map_or(true, |r| r.is_empty()) { return s }
    let open = !c.open.contains(&shut_key(&id)) || !c.query.is_empty();
    s["fold"] = json!(true); s["open"] = json!(open); s["toggle"] = json!(shut_key(&id));
    if !open { s["rows"] = json!([]); }
    s
}
/// A finished row as Recently finished lists it: two lines (its title; its status, project and age). What it did is its tip (`tip`, without a
/// "Thread summary:" lead-in), not a third line of commit hashes, pull requests and summary (the person, 2026-12-03: "an unreadable wall").
fn concise(mut r: Value) -> Value {
    let tip = clean_summary(text_of(&r, "detail"));
    if let Some(o) = r.as_object_mut() { for k in ["detail", "next"] { o.remove(k); } o.insert("refs".into(), json!([])); o.insert("tip".into(), json!(tip)); }
    r
}
/// A summary line without the lead-in a model writes before it ("Thread summary:", "Summary:").
pub fn clean_summary(s: &str) -> String {
    let t = s.trim();
    for lead in ["Thread summary:", "thread summary:", "Summary:", "summary:", "TL;DR:"] { if let Some(r) = t.strip_prefix(lead) { return r.trim().to_string() } }
    t.to_string()
}
/// Whether a thread is snoozed now (`ThreadSnoozed`, state `snooze_until`): a thread of this machine, until its time. An open ask is never
/// snoozed away (it is answered); a new turn or ask wakes the thread (commands/plan.rs).
fn snoozed(f: &Th, now: u64) -> bool { f.word != "needs" && f.t.machine.is_empty() && snooze_end(f) > now }
#[inline]
fn snooze_end(f: &Th) -> u64 {
    if f.t.thread.is_some_and(|t| (t.pebble_bits & crate::state::PB_SNOOZE) == 0) {
        return 0;
    }
    f.t.src.and_then(|s| if s.snooze_until.is_empty() { None } else { s.snooze_until.get(f.t.id.as_ref()).copied() }).unwrap_or(0)
}
/// The spans a row can be snoozed for (action `row-snooze`, each option's value): a thread of this machine with no open ask. Empty for any other.
fn snooze_of_q(q: &str, f: &Th) -> Value {
    use std::sync::OnceLock;
    static OPT_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    let t = f.t;
    if !t.machine.is_empty() || t.src.is_none() || t.archived || f.word == "needs" { return Value::Array(Vec::new()) }
    let tmpl = OPT_TMPL.get_or_init(|| {
        let mut m = serde_json::Map::with_capacity(2);
        m.insert("label".into(), Value::String(String::new()));
        m.insert("value".into(), Value::String(String::new()));
        m
    });
    let opt = |label: &str, suf: &str| {
        let mut v = String::with_capacity(q.len() + suf.len());
        v.push_str(q);
        v.push_str(suf);
        let mut m = tmpl.clone();
        let mut it = m.values_mut();
        *it.next().unwrap() = Value::String(label.into());
        *it.next().unwrap() = Value::String(v);
        Value::Object(m)
    };
    Value::Array(vec![opt("1 hour", "|1h"), opt("Tomorrow", "|tomorrow"), opt("1 week", "|1w")])
}
/// The thread a row settles in one press (its id; "" for none): a thread of this machine that stopped and asks nothing. One that runs is not settled
/// from under its turn, and an open ask is answered, not put away.
fn settle_of_q(q: &str, f: &Th) -> String {
    let t = f.t;
    if !t.machine.is_empty() || t.src.is_none() || t.archived || f.settled || live(f.word) || f.word == "needs" { return String::new() }
    q.to_string()
}
/// Machines a thread in `p` can move to (`row-move-machine` submenu items):
/// - local thread -> every paired remote machine in `p` (with `<link>~<id>`), tagging offline ones with a note
/// - remote thread -> this machine (`@here`) if `p.here.is_some()`, plus any other paired remote machine in `p`
fn peering_live_targets() -> Vec<(String, String)> {
    crate::net::start::peering().map_or_else(Vec::new, |peering| {
        peering.table.with(|pt| {
            pt.live()
                .into_iter()
                .filter(|r| pt.verified(&r.id) && !pt.sync_off(&r.name))
                .map(|r| (r.id, r.name))
                .collect()
        })
    })
}


fn move_machine_targets_q(q: &str, p: &MergedProject, t: &MergedThread, peering_live: Option<&[(String, String)]>) -> Vec<Value> {
    if t.src.is_none() || t.archived { return vec![] }
    let mut out = vec![];
    // For a remote thread, offer "Move here" (`@here`) when this machine also has the project.
    // Moving a remote thread to a third machine is done from its owning machine.
    if !t.machine.is_empty() {
        if p.here.is_some() {
            let here_label = p.machines.iter().find(|m| m["here"] == true).and_then(|m| m["name"].as_str()).filter(|s| !s.is_empty()).unwrap_or("This machine");
            out.push(json!({"id":"machine","label":format!("{here_label} (here)"),"action":"row-move-machine","value":format!("{q}\u{1f}@here")}));
        }
        return out;
    }
    let mut seen_links: Vec<&str> = Vec::new();
    for (m_name, pid) in p.ids.iter() {
        if m_name.is_empty() { continue }
        let Some((link, _)) = pid.split_once('~') else { continue };
        seen_links.push(link);
        let dim = p.machines.iter().find(|m| m["name"].as_str() == Some(m_name.as_str())).map_or(false, |m| m["dim"] == true);
        let mut item = json!({"id":"machine","label":m_name,"action":"row-move-machine","value":format!("{q}\u{1f}{link}")});
        if dim { item["note"] = json!("Offline — will queue until back"); }
        out.push(item);
    }
    // Plug-and-play: also include verified paired machines immediately after pairing (before watch_origins' 60s tick merges p.ids).
    if let Some(live) = peering_live {
        for (link, m_name) in live {
            if !seen_links.contains(&link.as_str()) {
                out.push(json!({"id":"machine","label":m_name,"action":"row-move-machine","value":format!("{q}\u{1f}{link}")}));
            }
        }
    } else if let Some(peering) = crate::net::start::peering() {
        let extra: Vec<(String, String)> = peering.table.with(|pt| {
            pt.live()
                .into_iter()
                .filter(|r| pt.verified(&r.id) && !pt.sync_off(&r.name) && !seen_links.contains(&r.id.as_str()))
                .map(|r| (r.id, r.name))
                .collect()
        });
        for (link, m_name) in extra {
            out.push(json!({"id":"machine","label":m_name,"action":"row-move-machine","value":format!("{q}\u{1f}{link}")}));
        }
    }
    out
}

/// Precomputed per-project remote move targets (computed once per `project_row` instead of scanning
/// `p.ids`, `p.machines`, and `peering_live` on every thread row).
struct ProjectMoveTargets<'a> {
    /// Label for "Move here" on remote threads (`Some("<here_label> (here)")` when `p.here.is_some()`).
    remote_here_label: Option<String>,
    /// Targets for local threads: `(label, link, dim)`.
    local_targets: Vec<(&'a str, &'a str, bool)>,
}

impl<'a> ProjectMoveTargets<'a> {
    fn of(p: &'a MergedProject<'a>, peering_live: &'a [(String, String)]) -> Self {
        let remote_here_label = p.here.as_ref().map(|_| {
            let here_label = p.machines.iter()
                .find(|m| m["here"] == true)
                .and_then(|m| m["name"].as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("This machine");
            format!("{here_label} (here)")
        });
        let mut seen_links: Vec<&str> = Vec::new();
        let mut local_targets: Vec<(&'a str, &'a str, bool)> = Vec::new();
        for (m_name, pid) in p.ids.iter() {
            if m_name.is_empty() { continue }
            let Some((link, _)) = pid.split_once('~') else { continue };
            seen_links.push(link);
            let dim = p.machines.iter().find(|m| m["name"].as_str() == Some(m_name.as_str())).map_or(false, |m| m["dim"] == true);
            local_targets.push((m_name.as_str(), link, dim));
        }
        for (link, m_name) in peering_live {
            if !seen_links.contains(&link.as_str()) {
                local_targets.push((m_name.as_str(), link.as_str(), false));
            }
        }
        Self { remote_here_label, local_targets }
    }

    fn build_for_q(&self, q: &str, t: &MergedThread) -> Vec<Value> {
        use std::sync::OnceLock;
        static MACH_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        static MACH_DIM_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        if t.src.is_none() || t.archived { return Vec::new() }
        let mk_item = |label: &str, suffix: &str, dim: bool| -> Value {
            let mut val = String::with_capacity(q.len() + 1 + suffix.len());
            val.push_str(q);
            val.push('\u{1f}');
            val.push_str(suffix);
            if dim {
                let mut m = MACH_DIM_TMPL.get_or_init(|| {
                    let mut m = serde_json::Map::with_capacity(5);
                    m.insert("id".into(), Value::String("machine".into()));
                    m.insert("label".into(), Value::String(String::new()));
                    m.insert("action".into(), Value::String("row-move-machine".into()));
                    m.insert("value".into(), Value::String(String::new()));
                    m.insert("note".into(), Value::String("Offline — will queue until back".into()));
                    m
                }).clone();
                let mut it = m.values_mut();
                let _ = it.next(); // id
                *it.next().unwrap() = Value::String(label.into()); // label
                let _ = it.next(); // action
                *it.next().unwrap() = Value::String(val); // value
                let _ = it.next(); // note
                Value::Object(m)
            } else {
                let mut m = MACH_TMPL.get_or_init(|| {
                    let mut m = serde_json::Map::with_capacity(4);
                    m.insert("id".into(), Value::String("machine".into()));
                    m.insert("label".into(), Value::String(String::new()));
                    m.insert("action".into(), Value::String("row-move-machine".into()));
                    m.insert("value".into(), Value::String(String::new()));
                    m
                }).clone();
                let mut it = m.values_mut();
                let _ = it.next(); // id
                *it.next().unwrap() = Value::String(label.into()); // label
                let _ = it.next(); // action
                *it.next().unwrap() = Value::String(val); // value
                Value::Object(m)
            }
        };
        if !t.machine.is_empty() {
            return match &self.remote_here_label {
                Some(lbl) => vec![mk_item(lbl, "@here", false)],
                None => Vec::new(),
            };
        }
        if self.local_targets.is_empty() { return Vec::new() }
        self.local_targets.iter().map(|&(label, link, dim)| mk_item(label, link, dim)).collect()
    }
}


fn thread_menu_for_q(q: &str, f: &Th, p: &MergedProject, folders: &[TaskFolder], folder_id: &str, peering_live: Option<&[(String, String)]>, pre_move: Option<&ProjectMoveTargets<'_>>) -> Value {
    use std::sync::OnceLock;
    static MOVE_SUB_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    let mut v = thread_menu_vec_q(q, f, &p.key, folders, folder_id);
    let mut targets = match pre_move {
        Some(pm) => pm.build_for_q(q, f.t),
        None => move_machine_targets_q(q, p, f.t, peering_live),
    };
    // a move whose machine has not answered (net/threadmove.rs): the way out of it
    if let Some(m) = f.t.src.filter(|_| f.t.machine.is_empty()).and_then(|st| st.settings.get(&crate::net::threadmove::moving_key(&f.t.id))).and_then(|v| serde_json::from_str::<Value>(&v).ok()).filter(|m| m["name"].is_string()) {
        targets.push(json!({"id":"machine","label":format!("Cancel the move to {}", m["name"].as_str().unwrap_or("")),"action":"row-move-machine","value":format!("{q}\u{1f}@cancel")}));
    }
    if !targets.is_empty() {
        let mut m = MOVE_SUB_TMPL.get_or_init(|| {
            let mut m = serde_json::Map::with_capacity(5);
            m.insert("id".into(), Value::String("move_machine".into()));
            m.insert("label".into(), Value::String("Move to machine\u{2026}".into()));
            m.insert("action".into(), Value::String(String::new()));
            m.insert("value".into(), Value::String(String::new()));
            m.insert("sub".into(), Value::Array(Vec::new()));
            m
        }).clone();
        let mut it = m.values_mut();
        let _ = it.next(); // id
        let _ = it.next(); // label
        let _ = it.next(); // action
        let _ = it.next(); // value
        *it.next().unwrap() = Value::Array(targets); // sub
        v.push(Value::Object(m));
    }
    Value::Array(v)
}


fn thread_menu_vec_q(q: &str, f: &Th, project_key: &str, folders: &[TaskFolder], folder_id: &str) -> Vec<Value> {
    use std::sync::OnceLock;
    static ITEM_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    let t = f.t;
    if !t.machine.is_empty() || t.src.is_none() || t.archived { return Vec::new() }
    let tmpl = ITEM_TMPL.get_or_init(|| {
        let mut m = serde_json::Map::with_capacity(4);
        m.insert("id".into(), Value::String(String::new()));
        m.insert("label".into(), Value::String(String::new()));
        m.insert("action".into(), Value::String(String::new()));
        m.insert("value".into(), Value::String(String::new()));
        m
    });
    let it = |id: &str, label: &str| {
        let mut action = String::with_capacity(4 + id.len());
        action.push_str("row-");
        action.push_str(id);
        let mut m = tmpl.clone();
        let mut iter = m.values_mut();
        *iter.next().unwrap() = Value::String(id.into());
        *iter.next().unwrap() = Value::String(label.into());
        *iter.next().unwrap() = Value::String(action);
        *iter.next().unwrap() = Value::String(q.to_string());
        Value::Object(m)
    };
    let mut v = Vec::with_capacity(3);
    v.push(if t.pinned { it("unpin", "Unpin") } else { it("pin", "Pin") });
    v.push(if f.settled { it("unsettle", "Unsettle") } else { it("settle", "Settle") });
    if !t.pinned && !project_key.is_empty() && !folders.is_empty() {
        let mut sub: Vec<Value> = folders.iter().filter(|fld| fld.id != folder_id)
            .map(|fld| json!({"id":"folder","label":fld.title,"action":"thread-file","value":format!("{q}\u{1f}{}", fld.id)}))
            .collect();
        sub.push(json!({"id":"new-folder","label":"New folder\u{2026}","action":"folder-new-start","value":format!("{project_key}\u{1f}{}", t.id)}));
        v.push(json!({"id":"file","label":"Move to folder\u{2026}","action":"","value":"","sub":sub}));
        if !folder_id.is_empty() {
            v.push(json!({"id":"unfile","label":"Remove from folder","action":"thread-file","value":format!("{q}\u{1f}")}));
        }
    }
    v
}

// ---- sidebar task folders ---------------------------------------------------------------------------------------------------
/// Settings prefixes for per-project task folders in the sidebar:
/// - `sidebar.folder.def.<fid>` = `{"p":"<projectKey>","at":<ts>}` (empty when deleted)
/// - `sidebar.folder.name.<fid>` = folder display title (trimmed, max 40 chars)
/// - `sidebar.folder.of.<threadId>` = `<fid>` (empty when unfiled)
/// - `sidebar.folder.fold.<fid>` = `<ts>` (non-zero when collapsed; empty when open)
pub const FOLDER_DEF: &str = "sidebar.folder.def.";
pub const FOLDER_NAME: &str = "sidebar.folder.name.";
pub const FOLDER_OF: &str = "sidebar.folder.of.";
pub const FOLDER_FOLD: &str = "sidebar.folder.fold.";
pub const FOLDER_TITLE_MAX: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskFolder {
    pub id: String,
    pub project: String,
    pub title: String,
    pub at: u64,
}

/// Clean a folder title: trim whitespace and cap at 40 characters.
pub fn clean_folder_title(raw: &str) -> String { raw.trim().chars().take(FOLDER_TITLE_MAX).collect() }

/// Look up a live task folder by id. Returns `None` if missing, blank (deleted), or malformed.
pub fn folder_get(st: &State, fid: &str) -> Option<TaskFolder> {
    if fid.is_empty() { return None }
    let raw = get(st, &format!("{FOLDER_DEF}{fid}"));
    if raw.is_empty() { return None }
    let v: Value = serde_json::from_str(raw).ok()?;
    let project = v["p"].as_str().unwrap_or("").to_string();
    if project.is_empty() { return None }
    let at = v["at"].as_u64().unwrap_or(0);
    let name = clean_folder_title(get(st, &format!("{FOLDER_NAME}{fid}")));
    let title = if name.is_empty() { "New folder".to_string() } else { name };
    Some(TaskFolder { id: fid.to_string(), project, title, at })
}

/// All live task folders belonging to `project_key`, ordered by creation time then id.
#[cfg(test)]
pub fn folders_of(st: &State, project_key: &str) -> Vec<TaskFolder> {
    if project_key.is_empty() { return vec![] }
    folders_by_project(st).remove(project_key).unwrap_or_default()
}
/// Every live task folder by its project, each list as `folders_of` orders it. One pass over the settings for a whole sidebar (`build`): a pass
/// per project row walked every setting of the home once per project, two thirds of each desktop view (Dec 2026: 60 projects, 150 ms a view,
/// all of it under the policies' lock that every commit and every other window's view waits on).
pub fn folders_by_project(st: &State) -> HashMap<String, Vec<TaskFolder>> {
    let mut by: HashMap<String, Vec<TaskFolder>> = HashMap::new();
    for f in st.settings_prefix(FOLDER_DEF).filter_map(|(k, _)| k.strip_prefix(FOLDER_DEF)).filter_map(|fid| folder_get(st, fid)) { by.entry(f.project.clone()).or_default().push(f); }
    for v in by.values_mut() { v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id))); }
    by
}

/// When a task folder was collapsed (`sidebar.folder.fold.<fid>`), 0 for open.
pub fn folder_folded_at(st: &State, fid: &str) -> u64 { num(st, &format!("{FOLDER_FOLD}{fid}")) }

/// The live folder id a thread is filed in for `project_key`, or `""` if unfiled, deleted, or belonging to a different project.
#[cfg(test)]
pub fn thread_folder(st: &State, tid: &str, project_key: &str) -> String {
    let fid = get(st, &format!("{FOLDER_OF}{tid}"));
    if fid.is_empty() { return String::new() }
    match folder_get(st, fid) {
        Some(f) if f.project == project_key => f.id,
        _ => String::new(),
    }
}

/// Settings to create a new task folder (and optionally file `thread_to_file` into it). Blank title defaults to `"New folder"`.
pub fn new_folder_sets(st: &State, project_key: &str, title: &str, now: u64, thread_to_file: Option<&str>) -> Option<(String, Vec<(String, String)>)> {
    if project_key.is_empty() { return None }
    let clean = clean_folder_title(title);
    let name = if clean.is_empty() { "New folder".to_string() } else { clean };
    let mut fid = format!("f{now}");
    let mut n = 1u32;
    while !get(st, &format!("{FOLDER_DEF}{fid}")).is_empty() {
        fid = format!("f{now}-{n}");
        n += 1;
    }
    let mut sets = vec![
        (format!("{FOLDER_DEF}{fid}"), json!({"p": project_key, "at": now}).to_string()),
        (format!("{FOLDER_NAME}{fid}"), name),
    ];
    if let Some(tid) = thread_to_file.filter(|t| !t.is_empty()) {
        sets.push((format!("{FOLDER_OF}{tid}"), fid.clone()));
    }
    Some((fid, sets))
}

/// Settings to create a new task folder from a stateless action (`commands/actions.rs` `rename-save` for `"folder-new"`).
/// Uses a deterministic hash of `(project_key, title, salt)` plus wall-clock `at` so ids never collide.
pub fn new_folder_sets_stateless(project_key: &str, title: &str, salt: u64, thread_to_file: Option<&str>) -> Option<Vec<(String, String)>> {
    if project_key.is_empty() { return None }
    let clean = clean_folder_title(title);
    let name = if clean.is_empty() { "New folder".to_string() } else { clean };
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in project_key.as_bytes().iter().chain(b"\x1f").chain(name.as_bytes()).chain(&salt.to_le_bytes()) {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let fid = format!("f{at}-{:06x}", h & 0xff_ffff);
    let mut sets = vec![
        (format!("{FOLDER_DEF}{fid}"), json!({"p": project_key, "at": at}).to_string()),
        (format!("{FOLDER_NAME}{fid}"), name),
    ];
    if let Some(tid) = thread_to_file.filter(|t| !t.is_empty()) {
        sets.push((format!("{FOLDER_OF}{tid}"), fid));
    }
    Some(sets)
}

/// Settings to delete a task folder: clears its def, name, fold, and unfiles any threads currently pointing to it.
pub fn delete_folder_sets(st: &State, fid: &str) -> Option<Vec<(String, String)>> {
    folder_get(st, fid)?;
    let mut sets = vec![
        (format!("{FOLDER_DEF}{fid}"), String::new()),
        (format!("{FOLDER_NAME}{fid}"), String::new()),
        (format!("{FOLDER_FOLD}{fid}"), String::new()),
    ];
    let unfiled: Vec<String> = st.settings_prefix(FOLDER_OF)
        .filter(|(_, v)| v.as_str() == fid)
        .map(|(k, _)| k.clone())
        .collect();
    for k in unfiled { sets.push((k, String::new())); }
    Some(sets)
}
/// Where a pinned thread stands under its project: the pins first, in the order they were pinned (a thread of this machine by its pin's time,
/// one the registry holds after them), then the rest as they came (newest first).
fn pin_rank(f: &Th) -> (u8, u64) {
    if !f.t.pinned { return (1, 0) }
    (0, f.t.thread.or_else(|| f.t.src.and_then(|s| s.threads.get(f.t.id.as_ref()))).map_or(u64::MAX, |x| x.pinned_at))
}

// ---- groups -----------------------------------------------------------------------------------------------------------------
/// A project's automatic group: its git owner (`owner:github.com/acme`), else its folder's parent (`folder:/home/h/Documents/Acme`), with the
/// raw label (owner, folder name) a name is made from. A folder right in a home (this machine's, or any `/home/<who>`, `/Users/<who>`,
/// `C:\Users\<who>` a linked machine names) is the one personal group, `folder:~`.
pub fn auto_group(origin: &str, folder: &str) -> (String, String) {
    let parts: Vec<&str> = origin.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 3 { return (format!("owner:{}/{}", parts[0], parts[1].to_lowercase()), parts[1].to_string()) }
    let parent = std::path::Path::new(folder.trim_end_matches(['/', '\\'])).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    let home = crate::plat::dirs::home_or_empty();
    if parent.is_empty() || parent == "/" || (!home.is_empty() && parent == home) || a_home(&parent) { return ("folder:~".into(), "Personal".into()) }
    let base = std::path::Path::new(&parent).file_name().map(|b| b.to_string_lossy().to_string()).unwrap_or_default();
    (format!("folder:{parent}"), base)
}
/// A home folder on any machine: `/home/<who>`, `/Users/<who>`, `C:\Users\<who>`.
fn a_home(dir: &str) -> bool {
    let d = dir.replace('\\', "/"); let d = d.trim_end_matches('/');
    let parts: Vec<&str> = d.split('/').collect();
    match parts.as_slice() { ["", "home" | "Users", who] => !who.is_empty(), [drive, u, who] => drive.len() == 2 && drive.ends_with(':') && u.eq_ignore_ascii_case("users") && !who.is_empty(), _ => false }
}
/// Whether projects are grouped by themselves (Settings, Appearance, "Group projects": `sidebar.groups` = on). Off unless the person turns it
/// on: the projects that are neither active nor quiet then stay in the one list, and only a group the person made (Move to group) is a section.
pub fn groups_on(st: &State) -> bool { get(st, GROUPS) == "on" }
pub const GROUPS: &str = "sidebar.groups";
/// A project's group as kept: the person's move, else its automatic one when groups are on, else none (""). Groups of one name are one group (`Groups::id`).
fn group_raw(st: &State, p: &MergedProject) -> String {
    let moved = get(st, &format!("sidebar.group.of.{}", p.key));
    if !moved.is_empty() { moved.to_string() } else if groups_on(st) { auto_group(&p.origin, &p.folder).0 } else { String::new() }
}
/// A group's name: the person's, else Haiku's, else the raw label.
pub fn group_name(st: &State, gid: &str, raw: &str) -> String {
    let n = get(st, &format!("sidebar.group.name.{gid}")); if !n.is_empty() { return n.to_string() }
    auto_name(st, gid, raw)
}
/// A group's name before the person names it: Haiku's, else the raw label, else its id's last word.
fn auto_name(st: &State, gid: &str, raw: &str) -> String {
    let n = get(st, &format!("sidebar.group.pick.{gid}")); if !n.is_empty() { return n.to_string() }
    if !raw.is_empty() { return raw.to_string() }
    gid.split_once(':').map_or(gid, |(_, r)| r).rsplit('/').next().unwrap_or(gid).to_string()
}
fn fold_name(n: &str) -> String { n.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase() }

/// The groups as the person sees them: each name once. Group ids come from where a project lives (its git owner, its folder's parent, a
/// linked machine's paths) and Haiku names each on its own, so `owner:github.com/acme`, `owner:github.com/acme-inc` and `folder:/home/h/Acme`
/// can all be "Acme", and every folder of a person's own work "Personal". Ids of one name (Haiku's or the person's) are one group, whose id is
/// the smallest of them; a move kept on any of them lands in it, so nothing is rewritten and no assignment is lost.
/// Zero-allocation wrapper over `PebbleIndex`'s incrementally-maintained sparse `sidebar.*` setting indexes,
/// eliminating per-project `format!` allocations and 265k-entry `BTreeMap` prefix scans on every `present.sections`.
struct SidebarLookups<'a> {
    st: &'a State,
    groups_enabled: bool,
}
impl<'a> SidebarLookups<'a> {
    #[inline]
    fn of(st: &'a State) -> Self {
        Self { st, groups_enabled: groups_on(st) }
    }
    #[inline] fn wait(&self, key: &str) -> &str { self.st.pebble.sidebar_wait(key).unwrap_or("") }
    #[inline] fn pinned_at(&self, key: &str) -> u64 { self.st.pebble.sidebar_pin(key) }
    #[inline] fn archived_at(&self, key: &str) -> u64 { self.st.pebble.sidebar_archived(key) }
    #[inline] fn made_quiet(&self, p: &MergedProject) -> bool { let at = self.archived_at(&p.key); at > 0 && p.last_activity <= at }
    #[inline] fn is_quiet(&self, p: &MergedProject, now: u64) -> bool { self.made_quiet(p) || p.last_activity.saturating_add(QUIET) <= now }
    #[inline] fn visited_at(&self, p: &MergedProject) -> u64 {
        p.here.as_deref().map_or(0, |id| self.st.pebble.sidebar_visit(id))
    }
    #[inline] fn bench_rank(&self, p: &MergedProject) -> u64 { match self.visited_at(p) { 0 => p.last_activity, v => v } }
    #[inline] fn folded_at(&self, key: &str) -> u64 { self.st.pebble.sidebar_fold(key) }
    #[inline] fn group_of_is_empty(&self) -> bool { self.st.pebble.sidebar_group_of_is_empty() }
    #[inline] fn group_raw(&self, p: &MergedProject) -> String {
        if let Some(moved) = self.st.pebble.sidebar_group_of(p.key.as_ref()) {
            moved.to_string()
        } else if self.groups_enabled {
            auto_group(&p.origin, &p.folder).0
        } else {
            String::new()
        }
    }
}

pub struct Groups { canon: HashMap<String, String>, names: HashMap<String, String>, members: HashMap<String, Vec<String>> }
impl Groups {
    pub fn of(st: &State, rows: &[MergedProject]) -> Groups {
        let lookups = SidebarLookups::of(st);
        Self::of_with(st, rows, &lookups)
    }
    fn of_with(st: &State, rows: &[MergedProject], lookups: &SidebarLookups<'_>) -> Groups {
        if !lookups.groups_enabled && lookups.group_of_is_empty() {
            return Groups { canon: HashMap::new(), names: HashMap::new(), members: HashMap::new() };
        }
        // every id in use, with the first raw label a member gives it
        let mut ids: Vec<(String, String)> = vec![];
        for p in rows {
            let gid = lookups.group_raw(p);
            if gid.is_empty() { continue } // (in no group: groups are off and the person moved it nowhere)
            let (auto, raw) = auto_group(&p.origin, &p.folder);
            let raw = if auto == gid { raw } else { String::new() };
            match ids.iter_mut().find(|x| x.0 == gid) { Some(x) => { if x.1.is_empty() { x.1 = raw } } None => ids.push((gid, raw)) }
        }
        ids.sort();
        let n = ids.len();
        let mut up: Vec<usize> = (0..n).collect();
        fn root(up: &mut [usize], i: usize) -> usize { let mut i = i; while up[i] != i { up[i] = up[up[i]]; i = up[i]; } i }
        fn join(up: &mut [usize], a: usize, b: usize) { let (a, b) = (root(up, a), root(up, b)); if a != b { up[a.max(b)] = a.min(b); } }
        let group_picks: crate::state::FastMap<&str, &str> = st.settings_prefix("sidebar.group.pick.")
            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("sidebar.group.pick.").map(|id| (id, v.as_str()))).flatten())
            .collect();
        let group_names: crate::state::FastMap<&str, &str> = st.settings_prefix("sidebar.group.name.")
            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix("sidebar.group.name.").map(|id| (id, v.as_str()))).flatten())
            .collect();
        let auto_name_fast = |gid: &str, raw: &str| -> String {
            if let Some(&n) = group_picks.get(gid) { return n.to_string() }
            if !raw.is_empty() { return raw.to_string() }
            gid.split_once(':').map_or(gid, |(_, r)| r).rsplit('/').next().unwrap_or(gid).to_string()
        };
        // one automatic name, one group
        let autos: Vec<String> = ids.iter().map(|(g, r)| fold_name(&auto_name_fast(g, r))).collect();
        for i in 0..n { for j in 0..i { if autos[i] == autos[j] { join(&mut up, i, j); } } }
        // a group's name: the person's name on its first id that has one, else the automatic name of its first id
        let named = |up: &mut Vec<usize>| -> Vec<String> {
            let mut by: HashMap<usize, String> = HashMap::new();
            for i in 0..n { let r = root(up, i); if let Some(&own) = group_names.get(ids[i].0.as_str()) { if !by.contains_key(&r) { by.insert(r, own.to_string()); } } }
            (0..n).map(|i| { let r = root(up, i); by.get(&r).cloned().unwrap_or_else(|| auto_name_fast(&ids[r].0, &ids[r].1)) }).collect()
        };
        // the person named two groups alike (or one like another's automatic name): one group
        let first = named(&mut up);
        for i in 0..n { for j in 0..i { if fold_name(&first[i]) == fold_name(&first[j]) { join(&mut up, i, j); } } }
        let shown = named(&mut up);
        let (mut canon, mut names, mut members): (HashMap<String, String>, HashMap<String, String>, HashMap<String, Vec<String>>) = Default::default();
        for i in 0..n {
            let c = ids[root(&mut up, i)].0.clone();
            canon.insert(ids[i].0.clone(), c.clone()); names.insert(c.clone(), shown[i].clone()); members.entry(c).or_default().push(ids[i].0.clone());
        }
        Groups { canon, names, members }
    }
    /// The group a kept id is in (an id no project uses is its own).
    pub fn id(&self, raw: &str) -> String { self.canon.get(raw).cloned().unwrap_or_else(|| raw.to_string()) }
    /// A project's group ("" for none).
    pub fn of_project(&self, st: &State, p: &MergedProject) -> String { let g = group_raw(st, p); if g.is_empty() { g } else { self.id(&g) } }
    fn of_project_with(&self, p: &MergedProject, lookups: &SidebarLookups<'_>) -> String {
        if !lookups.groups_enabled && lookups.group_of_is_empty() { return String::new() }
        let g = lookups.group_raw(p);
        if g.is_empty() { g } else { self.id(&g) }
    }
    pub fn name(&self, st: &State, gid: &str) -> String { self.names.get(&self.id(gid)).cloned().unwrap_or_else(|| group_name(st, gid, "")) }
    /// The ids merged into a group (its own first).
    pub fn members(&self, gid: &str) -> Vec<String> { self.members.get(&self.id(gid)).cloned().unwrap_or_else(|| vec![gid.to_string()]) }
    /// Every group once, by name: (id, name).
    pub fn list(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = self.names.iter().map(|(g, n)| (g.clone(), n.clone())).collect();
        v.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0))); v
    }
}
/// The groups that want a name from Haiku: (gid, raw label, member names and origins), none named by the person or picked already.
pub fn groups_due(st: &State, rows: &[MergedProject]) -> Vec<(String, String, Vec<String>)> {
    let mut by: Vec<(String, String, Vec<String>)> = vec![];
    for p in rows {
        let gid = group_raw(st, p);
        if gid.is_empty() { continue }
        if gid.starts_with("custom:") || !get(st, &format!("sidebar.group.name.{gid}")).is_empty() || !get(st, &format!("sidebar.group.pick.{gid}")).is_empty() { continue }
        let raw = auto_group(&p.origin, &p.folder).1;
        let line = if p.origin.is_empty() { format!("{} ({})", p.name, p.folder) } else { format!("{} ({})", p.name, p.origin) };
        match by.iter_mut().find(|g| g.0 == gid) { Some(g) => { if g.2.len() < 12 { g.2.push(line) } } None => by.push((gid, raw, vec![line])) }
    }
    by
}
/// A new group by its name, with a project in it: the settings it writes (`custom:<slug>`; a name another group has joins that group).
pub fn new_group_sets(key: &str, name: &str) -> Option<Vec<(String, String)>> {
    let name: String = name.trim().chars().take(40).collect(); if key.is_empty() || name.is_empty() { return None }
    let slug: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let gid = format!("custom:{slug}");
    Some(vec![(format!("sidebar.group.of.{key}"), gid.clone()), (format!("sidebar.group.name.{gid}"), name)])
}
/// A project the person made quiet (its menu's Make quiet; the setting kept its old name, `sidebar.archived.<key>`: when): in Quiet with the
/// projects nothing happened in for QUIET, until something new happens in it or the person brings it back (Back to Active). A thread of it
/// that needs the person is still in Needs you. Nothing of it is deleted or stopped. (Archive and Quiet were two sections for one wish, the
/// person said on 2026-11-15: "archive is kinda useless if we have quiet anyway. let's just make them the same".)
fn archived_at(st: &State, key: &str) -> u64 { num(st, &format!("sidebar.archived.{key}")) }
/// Whether a project is in Quiet: made quiet with nothing new since, or nothing for QUIET
fn made_quiet(st: &State, p: &MergedProject) -> bool { let at = archived_at(st, &p.key); at > 0 && p.last_activity <= at }
fn is_quiet(st: &State, p: &MergedProject, now: u64) -> bool { made_quiet(st, p) || p.last_activity.saturating_add(QUIET) <= now }

/// A project row's menu (right click on the desktop, long press on the phones), the same on every client: each item an `id` the clients know,
/// its words, the hub action and value GPUI sends; Move to group is a submenu of the other groups and New group…; Remove asks first
/// (`confirm`) and only takes the project off Backplane's list (`project.remove`: its folder and files stay). A project only on linked
/// machines has no Rename, Badge, Open folder or Remove here.
pub fn project_menu(st: &State, p: &MergedProject, gid: &str, groups: &Groups, now: u64) -> Value {
    let glist = groups.list();
    project_menu_with_wait(st, p, gid, &glist, now, wait_for(st, p).as_ref(), None)
}
fn project_menu_with_wait(st: &State, p: &MergedProject, gid: &str, groups_list: &[(String, String)], now: u64, wait: Option<&Wait>, lookups: Option<&SidebarLookups<'_>>) -> Value {
    use std::sync::OnceLock;
    static MENU_IT_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    static MENU_SUB_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
    let key = &p.key; let pid = pid_of(p);
    let pinned = lookups.map_or_else(|| pinned_at(st, key), |l| l.pinned_at(key)) > 0;
    let it = |id: &str, label: &str, action: &str, value: &str| -> Value {
        let mut m = MENU_IT_TMPL.get_or_init(|| {
            let mut m = serde_json::Map::with_capacity(4);
            m.insert("id".into(), Value::String(String::new()));
            m.insert("label".into(), Value::String(String::new()));
            m.insert("action".into(), Value::String(String::new()));
            m.insert("value".into(), Value::String(String::new()));
            m
        }).clone();
        let mut iter = m.values_mut();
        *iter.next().unwrap() = Value::String(id.into());
        *iter.next().unwrap() = Value::String(label.into());
        *iter.next().unwrap() = Value::String(action.into());
        *iter.next().unwrap() = Value::String(value.into());
        Value::Object(m)
    };
    let it_sub = |id: &str, label: &str, sub: Vec<Value>| -> Value {
        let mut m = MENU_SUB_TMPL.get_or_init(|| {
            let mut m = serde_json::Map::with_capacity(5);
            m.insert("id".into(), Value::String(String::new()));
            m.insert("label".into(), Value::String(String::new()));
            m.insert("action".into(), Value::String(String::new()));
            m.insert("value".into(), Value::String(String::new()));
            m.insert("sub".into(), Value::Array(Vec::new()));
            m
        }).clone();
        let mut iter = m.values_mut();
        *iter.next().unwrap() = Value::String(id.into());
        *iter.next().unwrap() = Value::String(label.into());
        let _ = iter.next(); // action ""
        let _ = iter.next(); // value ""
        *iter.next().unwrap() = Value::Array(sub);
        Value::Object(m)
    };
    let mut v = Vec::with_capacity(11);
    v.push(it("pin", if pinned { "Unpin project" } else { "Pin project" }, "project-pin", key));
    v.push(it("swarm", "New swarm", "swarm-new", &pid));
    v.push(it("new-folder", "New folder\u{2026}", "folder-new-start", key));
    if let Some(here) = &p.here {
        v.push(it("rename", "Rename", "proj-rename", here));
        v.push(it("badge", "Badge", "look", here));
        if !p.folder.is_empty() { v.push(it("open", "Open folder", "open-folder", &p.folder)); }
    }
    let mut sub: Vec<Value> = Vec::with_capacity(groups_list.len() + 2);
    if !gid.is_empty() && !lookups.map_or_else(|| groups_on(st), |l| l.groups_enabled) {
        sub.push(it("group", "No group", "group-move", &format!("{key}\u{1f}")));
    }
    for (g, n) in groups_list {
        if g != gid { sub.push(it("group", n, "group-move", &format!("{key}\u{1f}{g}"))); }
    }
    sub.push(it("new-group", "New group\u{2026}", "group-new-start", key));
    v.push(it_sub("move", "Move to group", sub));
    // Waiting on › (what it waits on in the world); on a project that waits: Resume, and Check back in › to put off when it asks
    match wait {
        None => v.push(it_sub("wait", "Waiting on", WAITS.iter().map(|w| it("wait-on", if w.0 == "other" { "Something else" } else { w.1 }, "project-wait", &format!("{key}\u{1f}{}", w.0))).collect())),
        Some(_) => {
            v.push(it("resume", "Resume", "project-wait", &format!("{key}\u{1f}")));
            v.push(it_sub("wait-more", "Check back in", WAIT_MORE.iter().map(|m| it("wait-more", m.1, "project-wait", &format!("{key}\u{1f}{}", m.0))).collect()));
        }
    }
    // Make quiet (Back to Active on one the person made quiet); one quiet by itself has neither
    let mq = lookups.map_or_else(|| made_quiet(st, p), |l| l.made_quiet(p));
    let iq = lookups.map_or_else(|| is_quiet(st, p, now), |l| l.is_quiet(p, now));
    if mq { v.push(it("quiet", "Back to Active", "project-archive", key)) } else if !iq { v.push(it("quiet", "Make quiet", "project-archive", key)) }
    if let Some(here) = &p.here { let mut r = it("remove", "Remove project", "proj-remove", here); r["confirm"] = Value::Bool(true); v.push(r); }
    Value::Array(v)
}

// ---- a project's lifecycle: waiting on the world, its age, ready to settle (2026-12-03) ------------------------------------------------
/// A hardware project waits for days or weeks on something no agent does (boards at the fab, parts in the post, a print, a client's review, a
/// bench test). Such a project is neither running nor quiet: `sidebar.wait.<key>` = `<on>|<since>|<until>` puts it in the Waiting section,
/// saying what it waits on and when to look again; at `until` it asks in Needs you ("Boards arrived?") with the answers in the row.
/// It ends when the person resumes it (the menu, the row's bell, the Needs you row), never by itself: other work in the project (firmware
/// while the boards are made) does not mean the boards came.
pub const WAIT: &str = "sidebar.wait.";
/// What a project can wait on: (id, the row's word, the default days until it asks, what it asks then).
pub const WAITS: [(&str, &str, u64, &str); 6] = [("fab", "Fab", 7, "Boards arrived?"), ("parts", "Parts", 5, "Parts arrived?"), ("print", "Print", 1, "Print done?"),
    ("review", "Review", 3, "Review back?"), ("test", "Bench", 2, "Bench test: your move"), ("other", "Other", 7, "Still waiting?")];
/// The spans a wait can be put off by, from the Needs you row and the menu: (value, words, seconds).
pub const WAIT_MORE: [(&str, &str, u64); 3] = [("+3d", "3 days", 3 * 86400), ("+1w", "1 week", 7 * 86400), ("+2w", "2 weeks", 14 * 86400)];
/// A project row says its age from here on (a row of forty "2h" is noise; "3w" on four rows is the point).
pub const AGE_FROM: u64 = 86400;
/// A project nothing happened in for this long, with nothing running, asked or waited on, is ready to settle (Make quiet in one press).
pub const SETTLE_AFTER: u64 = 7 * 86400;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wait { pub on: &'static str, pub since: u64, pub until: u64 }
impl Wait {
    fn kind(&self) -> (&'static str, &'static str, u64, &'static str) { WAITS.iter().copied().find(|w| w.0 == self.on).unwrap_or(WAITS[5]) }
    pub fn tag(&self) -> &'static str { self.kind().1 }
    pub fn asks(&self) -> &'static str { self.kind().3 }
    pub fn due(&self, now: u64) -> bool { self.until > 0 && self.until <= now }
    /// When it asks, as the row says it: "in 3d", "today", "due" once it has, "" for a wait with no date.
    pub fn when(&self, now: u64) -> String {
        if self.until == 0 { String::new() } else if self.due(now) { "due".into() } else if self.until - now < 86400 { "today".into() } else { format!("in {}", span(self.until - now)) }
    }
    fn value(&self) -> String { format!("{}|{}|{}", self.on, self.since, self.until) }
}
/// The wait a setting's value holds (`<on>|<since>|<until>`), None for none or one that does not read.
pub fn wait_parse(v: &str) -> Option<Wait> {
    let mut it = v.split('|');
    let on = WAITS.iter().find(|w| Some(w.0) == it.clone().next())?.0; it.next();
    let since = it.next()?.parse().ok()?; let until = it.next()?.parse().ok()?;
    Some(Wait { on, since, until })
}
pub const ORDER_MADE: u64 = 10 * 86400;
pub const ORDER_SHIPPED: u64 = 5 * 86400;
pub fn order_wait(state: &str, at: u64) -> Option<Wait> {
    let until = match state { "paid" | "placed" => at.saturating_add(ORDER_MADE), "shipped" => at.saturating_add(ORDER_SHIPPED), "delivered" => at, _ => return None };
    Some(Wait { on: "fab", since: at, until })
}
/// A thread that does nothing but watch its order (`order.wait.<thread>`, no shell, watch or subagent of its own) with no step recorded yet
/// (`order.state.<thread>`) is an order all the same: its project waits on the fab since the thread last moved, as a placed one does. So a
/// quiet "Order rev B: 10 boards" is in Waiting as Fab, with no tag, and not in Running for a week.
fn order_of(p: &MergedProject) -> Option<Wait> {
    if let Some((s, _)) = &p.settings_of {
        // Fast path: single-state project with no order.state.* or order.wait.* at all.
        if p.here.is_some() && !s.pebble.has_any_order_signal() && (p.ids.len() <= 1 || p.threads.iter().all(|t| !t.machine.is_empty() || t.src.map_or(true, |ts| std::ptr::eq(ts, *s)))) {
            return None;
        }
    }
    p.threads.iter().filter(|t| t.machine.is_empty()).filter_map(|t| { let st = t.src?;
        if !st.pebble.has_any_order_signal() { return None }
        if let Some(v) = st.pebble.order_state(&t.id) {
            if let Some((state, at)) = v.split_once('|') { return order_wait(state, at.parse().ok()?) }
        }
        let watches_only = st.pebble.has_order_wait(&t.id) && !st.pebble.has_nonempty_bg(&t.id) && !st.pebble.has_nonempty_watch(&t.id)
            && !st.pebble.has_any_task(&t.id) && !t.archived && t.activity > 0;
        watches_only.then(|| Wait { on: "fab", since: t.activity, until: t.activity.saturating_add(ORDER_MADE) })
    }).max_by_key(|w| w.since)
}
/// Whether all a thread does is wait on its order (`order.wait.<thread>`, no turn, shell, watch or subagent of its own).
fn order_only(f: &Th) -> bool {
    let Some(st) = f.t.src else { return false };
    f.word == "monitoring" && !get(st, &format!("order.wait.{}", f.t.id)).is_empty() && get(st, &format!("bg.{}", f.t.id)).is_empty() && get(st, &format!("watch.{}", f.t.id)).is_empty()
        && !st.pebble.has_any_task(&f.t.id)
}
fn wait_for_with_order(lookups: &SidebarLookups<'_>, p: &MergedProject, order_wait_opt: Option<Wait>) -> Option<Wait> {
    let raw = lookups.wait(p.key.as_ref());
    if !raw.is_empty() {
        if let Some(w) = wait_parse(raw) { return Some(w) }
    }
    let w = order_wait_opt?;
    let off: u64 = raw.strip_prefix("off|").and_then(|r| r.split('|').next()).and_then(|x| x.parse().ok()).unwrap_or(0);
    (w.since > off).then_some(w)
}
/// What a project waits on: the wait the person set, else its order's (unless they resumed it since: `off|<when>|0`).
fn wait_for_with(lookups: &SidebarLookups<'_>, p: &MergedProject, any_order_signal: bool) -> Option<Wait> {
    let raw = lookups.wait(p.key.as_ref());
    if !raw.is_empty() {
        if let Some(w) = wait_parse(raw) { return Some(w) }
    }
    if !any_order_signal { return None }
    let off: u64 = raw.strip_prefix("off|").and_then(|r| r.split('|').next()).and_then(|x| x.parse().ok()).unwrap_or(0);
    order_of(p).filter(|w| w.since > off)
}
pub fn wait_for(st: &State, p: &MergedProject) -> Option<Wait> {
    let raw = get(st, &format!("{WAIT}{}", p.key));
    if let Some(w) = wait_parse(raw) { return Some(w) }
    let off: u64 = raw.strip_prefix("off|").and_then(|r| r.split('|').next()).and_then(|x| x.parse().ok()).unwrap_or(0);
    order_of(p).filter(|w| w.since > off)
}
/// A span in the row's short words: days to two weeks, then weeks, then months ("9d", "5w", "4mo").
pub fn span(s: u64) -> String { let d = s / 86400; if d < 14 { format!("{}d", d.max(1)) } else if d < 70 { format!("{}w", d / 7) } else { format!("{}mo", d / 30) } }
/// A project row's age: how long since anything happened in it, "" while that is under AGE_FROM (or never).
pub fn age(now: u64, last: u64) -> String { let s = now.saturating_sub(last); if last == 0 || s < AGE_FROM { String::new() } else { span(s) } }
/// What `project-wait` writes for `<key>\u{1f}<what>`: a kind of WAITS starts the wait (asking after its default days), "" ends it, a span of
/// WAIT_MORE puts off when it asks (an order's wait becomes the person's own then). None for anything else (and for a span on a project that does not wait).
pub fn wait_sets(st: &State, p: &MergedProject, what: &str, now: u64) -> Option<Vec<(String, String)>> {
    let key = &p.key; let k = format!("{WAIT}{key}");
    // Resume: the wait ends; one that came from an order is marked resumed, so the same order does not start it again
    if what.is_empty() { return Some(vec![(k, if order_of(p).is_some() { format!("off|{now}|0") } else { String::new() })]) }
    if let Some(m) = WAIT_MORE.iter().find(|m| m.0 == what) { let mut w = wait_for(st, p)?; w.until = now.saturating_add(m.2); return Some(vec![(k, w.value())]) }
    let kind = WAITS.iter().find(|w| w.0 == what)?;
    // a project that waits is not also put away or folded out of sight: the wait is where it is found
    Some(vec![(k, Wait { on: kind.0, since: now, until: now.saturating_add(kind.2 * 86400) }.value()), (format!("sidebar.archived.{key}"), String::new())])
}
/// A wait that is due, as its row of Needs you: the project by its name, what it waited on as its label, the question as its line and the
/// answers in the row (`actions`: Resume, or ask again in three days). A press on the row opens the project's page (`page`).
fn wait_due_row(c: &Ctx, p: &MergedProject, w: &Wait) -> Value {
    let act = |label: &str, what: &str| json!({"label":label,"action":"project-wait","value":format!("{}\u{1f}{what}", p.key)});
    json!({"id":format!("wait:{}", qid(c.hub, &pid_of(p))),"kind":"wait","title":p.name,"project":p.name,"projectKey":p.key,"nav":"","page":qid(c.hub, &pid_of(p)),
        "icon":p.icon,"color":p.color,"css":p.css,
        "waitOn":w.on,"waitTag":w.tag(),"waitSince":span(c.now.saturating_sub(w.since)),"waitWhen":w.when(c.now),"waitOver":true,"until":w.until,
        "label":w.tag(),"tone":"wait","glyph":"clock","word":"needs","want":"check","status":"waiting","state":"idle","detail":w.asks(),"ago":span(c.now.saturating_sub(w.since)),
        "actions":[act("Resume", ""), act("+3d", "+3d")]})
}
/// The last sweep (`projects-settle`): `sidebar.swept` = `<when>\u{1f}<key>\u{1f}<key>…`, its keys while it can still be undone.
pub const SWEPT: &str = "sidebar.swept";
pub const SWEEP_UNDO: u64 = 600;
fn swept(st: &State, now: u64) -> Option<Vec<String>> {
    let v = get(st, SWEPT); let mut it = v.split('\u{1f}'); let at: u64 = it.next()?.parse().ok()?;
    (at.saturating_add(SWEEP_UNDO) > now).then(|| it.filter(|k| !k.is_empty()).map(String::from).collect())
}
/// The names of the projects of these keys, by name, apart by ", " (what a sweep takes, in its button's tip).
fn names_of(rows: &[MergedProject], keys: &[String]) -> String { let mut n: Vec<&str> = rows.iter().filter(|p| keys.iter().any(|k| k.as_str() == p.key.as_ref())).map(|p| p.name.as_ref()).collect(); n.sort_by_key(|x| x.to_lowercase()); n.join(", ") }
/// When the list of unread results began in this home, for one that comes from a version without it (`begin_unread`): what finished before was on no such
/// list, so it is not on this one. Not a read mark for each thread: those also decide what settles by itself (state/autosettle.rs), and a home has thousands.
pub const UNREAD_SINCE: &str = "sidebar.unread.since";
/// At a start, before `prompts::grandfather_existing_pairs`: its mark came in the same release as the list (0.17.0) and every start since writes it, so a home
/// without it has never run a version that had the list. A home with it keeps its list as it is.
pub async fn begin_unread(hub: &std::sync::Arc<crate::hub::Hub>) {
    if !hub.setting(super::fleet::prompts::BOT_TOOLS_GATE_KEY).await.unwrap_or_default().is_empty() || !hub.setting(UNREAD_SINCE).await.unwrap_or_default().is_empty() { return }
    let at = crate::hub::now_ms() / 1000;
    if let Err(e) = hub.commit(&serde_json::json!({"$":"SettingSet","key":UNREAD_SINCE,"value":at.to_string(),"at":at})).await { eprintln!("sidebar: the unread list's start was not written: {e:#}"); }
}
/// Whether the person has not read a finished thread's newest reply (the settle clock's own mark, state/autosettle.rs `read`): a thread of
/// this machine that is theirs. Recently finished lists these first and keeps them past its two days.
fn unread(f: &Th) -> bool {
    let uber = f.t.src.and_then(|st| st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|t| !t.is_empty()));
    let mut kbuf = String::with_capacity(64);
    unread_fast(f, uber, &mut kbuf)
}

/// Fast `unread` check using `PebbleIndex::is_autosettle_unread` (O(1) HashSet lookup instead of two 100k BTreeMap lookups),
/// reusing a scratch key buffer and precomputed `uber` thread.
fn unread_fast(f: &Th, uber: Option<&str>, _kbuf: &mut String) -> bool {
    let Some(st) = f.t.src else { return false };
    if !f.t.machine.is_empty() || f.word != "done" || f.kid { return false }
    let id = f.t.id.as_ref();
    if !st.pebble.is_autosettle_unread(id) {
        return false;
    }
    if f.t.activity < num(st, UNREAD_SINCE) { return false }
    if st.pebble.is_bot_thread(id) || (!st.runs.is_empty() && st.runs.contains_key(id)) || st.run_hidden(id)
        || id.starts_with("run") || id.starts_with("mailcoord-")
        || (!st.swarm_of.is_empty() && st.swarm_of.contains_key(id)) || st.pebble.is_task_child(id)
    {
        return false;
    }
    // Check `own` launcher rule only for the rare unread candidates (O(1) via PebbleIndex).
    let by = st.pebble.launch_parent(id);
    by.is_empty() || by == id || Some(by) == uber
        || !(st.pebble.is_bot_thread(by) || (!st.runs.is_empty() && st.runs.contains_key(by)) || st.run_hidden(by) || by.starts_with("run") || by.starts_with("mailcoord-"))
}
/// Unread's press, on every client: finished results, notifications and the app's badge at once (`push.mark_all_read`, push/mod.rs).
fn mark_all_read() -> Value { json!({"label":"Mark all as read","action":MARK_ALL_READ,"value":"*","hint":"Mark all results and notifications as read"}) }
/// The press is one method of the hub, not a list of settings: `act` does not know it, its callers send `push.mark_all_read`.
pub const MARK_ALL_READ: &str = "mark-all-read";
/// How long an unread result stays in Recently finished (a read one leaves after home::RECENT), and how many rows the section lists.
pub const UNREAD_KEEP: u64 = 14 * 86400;
/// The unread results a folded Recently finished still lists (its head says how many there are)
pub const RECENT_FOLDED: usize = 3;
/// The rows of Needs you, Running and Waiting under which a shut New results still lists its first results (`build`).
pub const FOCUS_ROOM: usize = 10;

// ---- the sections ---------------------------------------------------------------------------------------------------------
pub struct Ctx<'a> {
    pub hub: &'a str, pub now: u64, pub query: &'a str,
    /// the section folds the person opened (`sec:<id>`), and the selected thread (its project is never folded away)
    pub open: &'a HashSet<String>, pub selected: &'a str,
}
/// The project id a client opens a row by: this machine's, else the first copy's (`<link>~<id>` on a linked machine).
fn pid_of(p: &MergedProject) -> String { pid_str_of(p).to_string() }
#[inline]
fn pid_str_of<'a>(p: &'a MergedProject<'a>) -> &'a str {
    p.here.as_deref().unwrap_or_else(|| p.ids.first().map(|x| x.1.as_str()).unwrap_or(""))
}
fn hit(text: &str, q: &str) -> bool { q.is_empty() || crate::sidebar::fuzzy_hit(text, q) }
fn pinned_at(st: &State, key: &str) -> u64 { num(st, &format!("sidebar.pin.{key}")) }
/// When the person folded a project row (`sidebar.fold.<key>`), 0 for open.
pub fn folded_at(st: &State, key: &str) -> u64 { num(st, &format!("sidebar.fold.{key}")) }

struct SwarmEntry { row: Value, word: &'static str, settled: bool }

/// A swarm's members on other machines: how many, and the row's words for it: "2 on Desk", "1 on Desk, 1 on Attic", or for a copy of another
/// machine's swarm "home: Bench". A machine is named as the project's copies name it (`MergedProject::ids`), else "another machine".
pub(crate) fn swarm_spans(s: &State, p: &MergedProject, room: &str, threads: &[String]) -> (usize, String) {
    let name_of = |link: &str| p.ids.iter().find(|(m, id)| !m.is_empty() && id.split_once('~').map_or(false, |(l, _)| l == link)).map(|(m, _)| m.clone()).unwrap_or_else(|| "another machine".to_string());
    let far: Vec<&str> = threads.iter().filter_map(|t| t.split_once('~').map(|(l, _)| l)).collect();
    if let Some(home) = s.settings.get(&format!("room.home.{room}")).filter(|h| !h.is_empty()) { return (far.len(), format!("home: {}", name_of(home))) }
    let mut by: Vec<(String, usize)> = vec![];
    for l in &far { let n = name_of(l); match by.iter_mut().find(|x| x.0 == n) { Some(x) => x.1 += 1, None => by.push((n, 1)) } }
    (far.len(), by.iter().map(|(n, k)| format!("{k} on {n}")).collect::<Vec<_>>().join(", "))
}

fn swarm_menu(hub: &str, room: &str, state: &str, word: &str, settled: bool, asking: bool) -> Value {
    let mut items = vec![];
    if !settled && word != "running" && !asking {
        items.push(json!({"id":"settle","label":"Settle","action":"swarm-settle","value":qid(hub, room)}));
    }
    if state == "paused" {
        items.push(json!({"id":"resume","label":"Resume","action":"swarm-need","value":format!("{room}\u{1f}resume\u{1f}")}));
    } else if state == "active" {
        items.push(json!({"id":"pause","label":"Pause","action":"swarm-need","value":format!("{room}\u{1f}pause\u{1f}")}));
    }
    items.push(json!({"id":"stop","label":"Stop swarm","action":"swarm-need","value":format!("{room}\u{1f}stop\u{1f}"),"confirm":true}));
    json!(items)
}

struct EndedSwarmEntry {
    room: Box<str>,
    last: u64,
    is_done: bool,
}

struct EndedSwarmIndex {
    /// `project_id -> ended swarms` sorted by `(last desc, room desc)`.
    by_proj: crate::state::FastMap<Box<str>, Vec<EndedSwarmEntry>>,
    max_last: u64,
    max_done_last: u64,
}

const ENDED_SWARM_INDEX_CAP: usize = 16;

fn ended_swarm_index_cache() -> &'static std::sync::Mutex<Vec<((usize, u64, u64), std::sync::Arc<EndedSwarmIndex>)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<((usize, u64, u64), std::sync::Arc<EndedSwarmIndex>)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn ended_swarm_index_for(s: &State) -> Option<std::sync::Arc<EndedSwarmIndex>> {
    if s.pebble.ended_swarm_ids().next().is_none() {
        return None;
    }
    let key = (s as *const State as usize, s.state_id.0, s.rooms_rev);
    if let Ok(mut g) = ended_swarm_index_cache().lock() {
        if let Some(pos) = g.iter().position(|(k, _)| *k == key) {
            let last = g.len() - 1;
            if pos != last {
                let e = g.remove(pos);
                g.push(e);
            }
            return Some(std::sync::Arc::clone(&g.last().unwrap().1));
        }
    }
    let mut by_proj_tmp: crate::state::FastMap<&str, Vec<EndedSwarmEntry>> = Default::default();
    let mut max_last: u64 = 0;
    let mut max_done_last: u64 = 0;
    for rid in s.pebble.ended_swarm_ids() {
        if let Some((room, nav)) = s.rooms_nav.get_key_value(rid) {
            if !nav.swarm_live() && nav.swarm() {
                let is_done = nav.state == "done";
                if nav.last > max_last { max_last = nav.last; }
                if is_done && nav.last > max_done_last { max_done_last = nav.last; }
                by_proj_tmp.entry(nav.project.as_str()).or_default().push(EndedSwarmEntry {
                    room: room.as_str().into(),
                    last: nav.last,
                    is_done,
                });
            }
        }
    }
    if by_proj_tmp.is_empty() {
        return None;
    }
    let mut by_proj: crate::state::FastMap<Box<str>, Vec<EndedSwarmEntry>> =
        crate::state::FastMap::with_capacity_and_hasher(by_proj_tmp.len(), Default::default());
    for (proj, mut v) in by_proj_tmp {
        v.sort_unstable_by(|a, b| b.last.cmp(&a.last).then_with(|| b.room.cmp(&a.room)));
        by_proj.insert(proj.into(), v);
    }
    let idx = std::sync::Arc::new(EndedSwarmIndex { by_proj, max_last, max_done_last });
    if let Ok(mut g) = ended_swarm_index_cache().lock() {
        g.retain(|(k, _)| k.0 != key.0 || k.1 != key.1);
        while g.len() >= ENDED_SWARM_INDEX_CAP {
            g.remove(0);
        }
        g.push((key, std::sync::Arc::clone(&idx)));
    }
    Some(idx)
}

/// Precomputed live and ended swarm index across all unique `State`s referenced by `rows`,
/// avoiding repeated `sidebar::live_swarms` + `rooms_nav` scans per project.
struct SwarmCache<'a> {
    states: Vec<&'a State>,
    has_room_home: Vec<bool>,
    live_by_state_proj: crate::state::FastMap<(usize, &'a str), Vec<(&'a String, &'a crate::state::RoomNav, crate::sidebar::SwarmRow)>>,
    ended_indices: Vec<Option<std::sync::Arc<EndedSwarmIndex>>>,
    max_ended_last: u64,
    max_done_ended_last: u64,
    /// The plain rooms that belong to one project (`State::room_project`), by state and project.
    rooms_by_state_proj: crate::state::FastMap<(usize, &'a str), Vec<(&'a String, &'a crate::state::RoomNav)>>,
}

/// A plain room under its project (`projects` rows' `rooms`, the project page's `rooms`).
#[derive(Clone, Copy)]
struct RoomRef<'a> { machine: &'a str, room: &'a String, nav: &'a crate::state::RoomNav, /** another room of the project has its name */ dup: bool }

impl RoomRef<'_> {
    /// Its row: the Crew list's (present/screen.rs `room_rows`) with its project. A room has no turn of its own, so it says no state: a member
    /// thread at work is counted on the project's row as any thread is.
    fn materialize(&self, p: &MergedProject<'_>, c: &Ctx) -> Value {
        let name = super::screen::room_name(self.room, self.nav, self.dup);
        json!({"id": qid(c.hub, self.room), "kind": "room", "name": name, "title": name, "members": self.nav.members, "nav": format!("@room:{}", self.room),
            "machine": self.machine, "mark": mark_of(p, self.machine), "menu": super::screen::room_menu(self.room, self.machine.is_empty()),
            "delete": self.machine.is_empty(), "project": p.name, "projectKey": p.key, "off": false})
    }
}
/// The rooms' part of a project row's signature: `sig` as it was with none.
fn rooms_sig(sig: (u64, u64), rooms: &[RoomRef<'_>]) -> (u64, u64) {
    let (mut h1, mut h2) = sig;
    for r in rooms {
        hash_str_pair(&mut h1, &mut h2, r.room);
        hash_str_pair(&mut h1, &mut h2, r.machine);
        hash_str_pair(&mut h1, &mut h2, &r.nav.name);
        hash_u64_pair(&mut h1, &mut h2, r.nav.members as u64 * 2 + u64::from(r.dup));
    }
    (h1, h2)
}

/// Lazy borrowed reference to a live swarm inside `SwarmCache`, avoiding eager 30-field JSON,
/// `swarm_detail`, `swarm_menu`, and `swarm_spans` work for swarms that are settled, folded, or only in `jump`.
#[derive(Clone, Copy)]
struct SwarmRef<'a> {
    s: &'a State,
    check_home: bool,
    machine: &'a str,
    room: &'a String,
    nav: &'a crate::state::RoomNav,
    l: &'a crate::sidebar::SwarmRow,
}

impl<'a> SwarmRef<'a> {
    #[inline] fn word(&self) -> &'static str { self.l.word }
    #[inline] fn settled(&self) -> bool { self.l.settled }
    #[inline] fn activity(&self) -> u64 { self.l.activity }
    #[inline] fn title(&self) -> &'a str { self.l.title.as_str() }
    #[inline] fn want_str(&self) -> &'static str {
        match self.l.need.as_ref().map(|n| n.why) {
            Some("sign-in") => "sign-in",
            Some("failed") => "failed",
            Some(_) => "question",
            None => "",
        }
    }

    fn materialize(&self, p: &MergedProject<'_>, c: &Ctx) -> Value {
        use std::sync::OnceLock;
        static SWARM_ROW_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        let (s, machine, room, nav, l) = (self.s, self.machine, self.room, self.nav, self.l);
        let word = l.word;
        let state_str = if nav.state.is_empty() { "active" } else { nav.state.as_str() };
        let want_str = self.want_str();
        let (label, tone) = badge(word, want_str);
        let settle = if machine.is_empty() && !l.settled && word != "running" && !l.asking { qid(c.hub, room) } else { String::new() };
        let menu = if machine.is_empty() { swarm_menu(c.hub, room, state_str, word, l.settled, l.asking) } else { Value::Array(Vec::new()) };
        let (remote, spans) = if !self.check_home && !nav.threads.iter().any(|t| t.contains('~')) {
            (0usize, String::new())
        } else {
            swarm_spans(s, p, room, &nav.threads)
        };
        let mut m = SWARM_ROW_TMPL.get_or_init(|| {
            let mut m = serde_json::Map::with_capacity(28);
            m.insert("remote".into(), json!(0));
            m.insert("spans".into(), Value::String(String::new()));
            m.insert("id".into(), Value::String(String::new()));
            m.insert("name".into(), Value::String(String::new()));
            m.insert("state".into(), Value::String(String::new()));
            m.insert("members".into(), json!(0));
            m.insert("working".into(), json!(0));
            m.insert("monitoring".into(), Value::Bool(false));
            m.insert("settled".into(), Value::Bool(false));
            m.insert("ago".into(), Value::String(String::new()));
            m.insert("nav".into(), Value::String(String::new()));
            m.insert("kind".into(), Value::String("swarm".into()));
            m.insert("word".into(), Value::String(String::new()));
            m.insert("title".into(), Value::String(String::new()));
            m.insert("detail".into(), Value::String(String::new()));
            m.insert("say".into(), Value::String(String::new()));
            m.insert("need".into(), Value::Null);
            m.insert("want".into(), Value::String(String::new()));
            m.insert("label".into(), Value::String(String::new()));
            m.insert("tone".into(), Value::String(String::new()));
            m.insert("status".into(), Value::String(String::new()));
            m.insert("glyph".into(), Value::String("layers".into()));
            m.insert("settle".into(), Value::String(String::new()));
            m.insert("menu".into(), Value::Array(Vec::new()));
            m.insert("machine".into(), Value::String(String::new()));
            m.insert("mark".into(), Value::Null);
            m.insert("project".into(), Value::String(String::new()));
            m.insert("projectKey".into(), Value::String(String::new()));
            m.insert("off".into(), Value::Bool(false));
            m.insert("activity".into(), json!(0));
            m
        }).clone();
        {
            let mut it = m.values_mut();
            *it.next().unwrap() = json!(remote);
            if !spans.is_empty() { *it.next().unwrap() = Value::String(spans); } else { let _ = it.next(); }
            *it.next().unwrap() = Value::String(qid(c.hub, room));
            *it.next().unwrap() = Value::String(nav.name.clone());
            *it.next().unwrap() = Value::String(state_str.into());
            *it.next().unwrap() = json!(nav.threads.len());
            *it.next().unwrap() = json!(l.working);
            *it.next().unwrap() = Value::Bool(l.monitoring);
            *it.next().unwrap() = Value::Bool(l.settled);
            *it.next().unwrap() = Value::String(crate::sidebar::ago(c.now, nav.last));
            *it.next().unwrap() = Value::String(format!("@room:{room}"));
            let _ = it.next(); // kind "swarm"
            *it.next().unwrap() = Value::String(word.into());
            *it.next().unwrap() = Value::String(l.title.clone());
            *it.next().unwrap() = Value::String(super::home::swarm_detail(s, &nav.threads));
            *it.next().unwrap() = Value::String(l.need.as_ref().map_or_else(|| say(word).to_string(), |n| n.line.clone()));
            if let Some(n) = l.need.as_ref() {
                let pre = if c.hub.is_empty() { String::new() } else { format!("{}|", c.hub) };
                *it.next().unwrap() = n.json(&pre, room);
            } else {
                let _ = it.next();
            }
            if !want_str.is_empty() { *it.next().unwrap() = Value::String(want_str.into()); } else { let _ = it.next(); }
            if !label.is_empty() { *it.next().unwrap() = Value::String(label.into()); } else { let _ = it.next(); }
            if !tone.is_empty() { *it.next().unwrap() = Value::String(tone.into()); } else { let _ = it.next(); }
            *it.next().unwrap() = Value::String(dot_word(word).into());
            let _ = it.next(); // glyph "layers"
            if !settle.is_empty() { *it.next().unwrap() = Value::String(settle); } else { let _ = it.next(); }
            *it.next().unwrap() = menu;
            if !machine.is_empty() { *it.next().unwrap() = Value::String(machine.to_string()); } else { let _ = it.next(); }
            *it.next().unwrap() = mark_of(p, machine);
            *it.next().unwrap() = Value::String(p.name.as_ref().into());
            *it.next().unwrap() = Value::String(p.key.as_ref().into());
            let _ = it.next(); // off false
            *it.next().unwrap() = json!(l.activity);
        }
        Value::Object(m)
    }
}

impl<'a> SwarmCache<'a> {
    fn new(rows: &'a [MergedProject<'a>]) -> Self {
        let mut unique: Vec<&'a State> = vec![];
        for p in rows {
            if let Some((s, _)) = &p.settings_of {
                if !unique.iter().any(|x| std::ptr::eq(*x, *s)) { unique.push(*s); }
            }
            if p.ids.len() > 1 || p.settings_of.is_none() {
                for t in &p.threads {
                    if let Some(s) = t.src {
                        if !unique.iter().any(|x| std::ptr::eq(*x, s)) { unique.push(s); }
                    }
                }
            }
        }
        Self::from_states(unique)
    }

    fn from_states(unique: Vec<&'a State>) -> Self {
        Self::from_states_for(unique, true, 0)
    }

    fn from_states_for(unique: Vec<&'a State>, _need_all_ended: bool, _now: u64) -> Self {
        let mut live_by_state_proj: crate::state::FastMap<(usize, &'a str), Vec<(&'a String, &'a crate::state::RoomNav, crate::sidebar::SwarmRow)>> = Default::default();
        let mut has_room_home = Vec::with_capacity(unique.len());
        let mut ended_indices = Vec::with_capacity(unique.len());
        let mut max_ended_last: u64 = 0;
        let mut max_done_ended_last: u64 = 0;
        for s in &unique {
            let s = *s;
            let ptr = s as *const State as usize;
            let has_live_swarm = s.pebble.has_live_swarm();
            has_room_home.push(has_live_swarm && s.settings_prefix("room.home.").next().is_some());
            if has_live_swarm {
                for l in crate::sidebar::live_swarms(s) {
                    if let Some((room, nav)) = s.rooms_nav.get_key_value(&l.id) {
                        if nav.swarm_live() {
                            live_by_state_proj.entry((ptr, nav.project.as_str())).or_default().push((room, nav, l));
                        }
                    }
                }
            }
            let eidx = ended_swarm_index_for(s);
            if let Some(ref idx) = eidx {
                if idx.max_last > max_ended_last { max_ended_last = idx.max_last; }
                if idx.max_done_last > max_done_ended_last { max_done_ended_last = idx.max_done_last; }
            }
            ended_indices.push(eidx);
        }
        for v in live_by_state_proj.values_mut() {
            v.sort_by(|a, b| b.1.created.cmp(&a.1.created).then(b.0.cmp(a.0)));
        }
        let mut rooms_by_state_proj: crate::state::FastMap<(usize, &'a str), Vec<(&'a String, &'a crate::state::RoomNav)>> = Default::default();
        for s in &unique {
            let s: &'a State = s;
            for (id, r) in s.rooms_nav.iter().filter(|(id, r)| r.listed(id)) {
                // (a room kept on both machines is this hub's, as in the Crew list)
                if id.contains('~') && unique.iter().any(|x| x.rooms_nav.contains_key(&crate::net::far::local(id))) { continue }
                if let Some(pid) = s.room_project(r) { rooms_by_state_proj.entry((s as *const State as usize, pid)).or_default().push((id, r)); }
            }
        }
        for v in rooms_by_state_proj.values_mut() { v.sort_by_key(|x| x.0); }
        Self { states: unique, has_room_home, live_by_state_proj, ended_indices, max_ended_last, max_done_ended_last, rooms_by_state_proj }
    }

    /// The plain rooms of `p`, every copy's.
    fn rooms_of<'b>(&'b self, p: &'b MergedProject<'a>) -> Vec<RoomRef<'b>> {
        if self.rooms_by_state_proj.is_empty() { return vec![] }
        let mut out: Vec<RoomRef<'b>> = vec![];
        for s in &self.states { for (machine, pid) in p.ids.iter() {
            for (room, nav) in self.rooms_by_state_proj.get(&(*s as *const State as usize, pid.as_str())).into_iter().flatten() { out.push(RoomRef { machine: machine.as_str(), room, nav, dup: false }); }
        } }
        for i in 0..out.len() { out[i].dup = out.iter().enumerate().any(|(j, x)| j != i && x.nav.name.eq_ignore_ascii_case(&out[i].nav.name)); }
        out
    }

    fn for_each_swarm_ref_of<'b>(&'b self, p: &'b MergedProject<'a>, mut f: impl FnMut(SwarmRef<'b>)) {
        if self.live_by_state_proj.is_empty() { return }
        for (si, &s) in self.states.iter().enumerate() {
            let ptr = s as *const State as usize;
            let check_home = self.has_room_home[si];
            for (machine, pid) in p.ids.iter() {
                let Some(rooms) = self.live_by_state_proj.get(&(ptr, pid.as_str())) else { continue };
                if !s.projects.contains_key(pid.as_str()) { continue }
                for (room, nav, l) in rooms {
                    f(SwarmRef { s, check_home, machine: machine.as_str(), room, nav, l });
                }
            }
        }
    }

    fn swarm_refs_of<'b>(&'b self, p: &'b MergedProject<'a>) -> Vec<SwarmRef<'b>> {
        if self.live_by_state_proj.is_empty() { return vec![] }
        let mut out = vec![];
        self.for_each_swarm_ref_of(p, |sr| out.push(sr));
        out
    }

    /// O(1) total count of ended swarms for `p` across all states in `self` (no `rooms_nav` lookups).
    fn ended_swarm_count(&self, p: &'a MergedProject<'a>) -> usize {
        if self.max_ended_last == 0 {
            return 0;
        }
        let mut count = 0usize;
        for (si, &s) in self.states.iter().enumerate() {
            let Some(ref idx) = self.ended_indices[si] else { continue };
            for (_, pid) in p.ids.iter() {
                if !s.projects.contains_key(pid.as_str()) { continue }
                if let Some(entries) = idx.by_proj.get(pid.as_str()) {
                    count += entries.len();
                }
            }
        }
        count
    }

    /// Count all ended swarms of `p` while only looking up `rooms_nav` for at most `keep` rows.
    fn visit_ended_swarms_capped(
        &self,
        p: &'a MergedProject<'a>,
        mut keep: usize,
        mut f: impl FnMut(&'a State, &'a str, &'a String, &'a crate::state::RoomNav),
    ) -> usize {
        if self.max_ended_last == 0 {
            return 0;
        }
        let mut total = 0usize;
        for (si, &s) in self.states.iter().enumerate() {
            let Some(ref idx) = self.ended_indices[si] else { continue };
            for (machine, pid) in p.ids.iter() {
                if !s.projects.contains_key(pid.as_str()) { continue }
                let Some(entries) = idx.by_proj.get(pid.as_str()) else { continue };
                total += entries.len();
                if keep > 0 {
                    for e in entries {
                        if keep == 0 { break }
                        if let Some((room, nav)) = s.rooms_nav.get_key_value(e.room.as_ref()) {
                            f(s, machine, room, nav);
                            keep -= 1;
                        }
                    }
                }
            }
        }
        total
    }

    /// Signature of ended swarms for `p` used by `PROJECT_PAGE_CACHE` (unaffected by unrelated projects' rooms).
    fn ended_swarms_sig(&self, p: &'a MergedProject<'a>, done_keep: usize) -> u64 {
        if self.max_ended_last == 0 {
            return 0;
        }
        let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
        let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
        let mut rem = done_keep;
        for (si, &s) in self.states.iter().enumerate() {
            let Some(ref idx) = self.ended_indices[si] else { continue };
            for (machine, pid) in p.ids.iter() {
                if !s.projects.contains_key(pid.as_str()) { continue }
                let Some(entries) = idx.by_proj.get(pid.as_str()) else { continue };
                hash_u64_pair(&mut h1, &mut h2, si as u64);
                hash_str_pair(&mut h1, &mut h2, machine);
                hash_str_pair(&mut h1, &mut h2, pid);
                hash_u64_pair(&mut h1, &mut h2, entries.len() as u64);
                if rem > 0 {
                    for e in entries {
                        if rem == 0 { break }
                        hash_str_pair(&mut h1, &mut h2, e.room.as_ref());
                        hash_u64_pair(&mut h1, &mut h2, e.last);
                        hash_u64_pair(&mut h1, &mut h2, u64::from(e.is_done));
                        if let Some(nav) = s.rooms_nav.get(e.room.as_ref()) {
                            hash_str_pair(&mut h1, &mut h2, &nav.name);
                            hash_str_pair(&mut h1, &mut h2, &nav.state);
                            hash_u64_pair(&mut h1, &mut h2, nav.threads.len() as u64);
                            for tid in &nav.threads {
                                hash_str_pair(&mut h1, &mut h2, tid);
                            }
                        }
                        rem -= 1;
                    }
                }
            }
        }
        h1 ^ h2.rotate_left(17)
    }

    fn for_each_ended_swarm_since(
        &self,
        p: &'a MergedProject<'a>,
        min_last: u64,
        only_done: bool,
        mut f: impl FnMut(&'a State, &'a str, &'a String, &'a crate::state::RoomNav),
    ) {
        let cap = if only_done { self.max_done_ended_last } else { self.max_ended_last };
        if cap == 0 && min_last > 0 { return }
        if min_last > 0 && cap < min_last { return }
        for (si, &s) in self.states.iter().enumerate() {
            let Some(ref idx) = self.ended_indices[si] else { continue };
            let st_cap = if only_done { idx.max_done_last } else { idx.max_last };
            if min_last > 0 && st_cap < min_last { continue }
            for (machine, pid) in p.ids.iter() {
                let Some(entries) = idx.by_proj.get(pid.as_str()) else { continue };
                if !s.projects.contains_key(pid.as_str()) { continue }
                for e in entries {
                    if min_last > 0 && e.last < min_last { break }
                    if only_done && !e.is_done { continue }
                    if let Some((room, nav)) = s.rooms_nav.get_key_value(e.room.as_ref()) {
                        f(s, machine, room, nav);
                    }
                }
            }
        }
    }
}

/// A project's live swarms (docs/SWARM.md) as rows, every copy's: `sidebar::swarm_rows`' shape (the clients' swarm rows draw it) with the sections'
/// fields: `kind` "swarm", `word` (`sidebar::live_swarms`; `needs` too when a member waits on the person), `want`, `title`, `project`, its machine.
fn swarms_of(p: &MergedProject, c: &Ctx) -> Vec<SwarmEntry> {
    let mut states: Vec<&State> = p.threads.iter().filter_map(|t| t.src).collect();
    if let Some((s, _)) = &p.settings_of { states.push(s); }
    states.dedup_by(|a, b| std::ptr::eq(*a, *b));
    let mut seen: Vec<*const State> = vec![]; let mut out = vec![];
    for s in states {
        if seen.contains(&(s as *const State)) { continue } seen.push(s as *const State);
        let live = crate::sidebar::live_swarms(s);
        for (machine, pid) in p.ids.iter().filter(|(_, pid)| s.projects.contains_key(pid.as_str())) {
            let mut rooms: Vec<(&String, &crate::state::RoomNav)> = s.rooms_nav.iter().filter(|(_, r)| r.swarm_live() && r.project == *pid).collect();
            rooms.sort_by(|a, b| b.1.created.cmp(&a.1.created).then(b.0.cmp(a.0)));
            for (room, nav) in rooms {
                let Some(l) = live.iter().find(|l| l.id == *room) else { continue };
                let word = l.word;
                let state_str = if nav.state.is_empty() { "active" } else { nav.state.as_str() };
                let want_str = match l.need.as_ref().map(|n| n.why) { Some("sign-in") => "sign-in", Some("failed") => "failed", Some(_) => "question", None => "" };
                let (label, tone) = badge(word, want_str);
                let settle = if machine.is_empty() && !l.settled && word != "running" && !l.asking { qid(c.hub, room) } else { String::new() };
                let menu = if machine.is_empty() { swarm_menu(c.hub, room, state_str, word, l.settled, l.asking) } else { json!([]) };
                // a swarm that spans machines (bots/xswarm.rs): how many members run elsewhere and on which machines, or (a copy) the machine it runs on
                let (remote, spans) = swarm_spans(s, p, room, &nav.threads);
                let r = json!({
                    "remote": remote, "spans": spans,
                    "id": qid(c.hub, room), "name": nav.name, "state": state_str, "members": nav.threads.len(),
                    "working": l.working, "monitoring": l.monitoring, "settled": l.settled,
                    "ago": crate::sidebar::ago(c.now, nav.last), "nav": format!("@room:{room}"),
                    "kind": "swarm", "word": word, "title": l.title, "detail": super::home::swarm_detail(s, &nav.threads),
                    "say": l.need.as_ref().map_or_else(|| say(word).to_string(), |n| n.line.clone()),
                    "need": l.need.as_ref().map_or(Value::Null, |n| n.json(&if c.hub.is_empty() { String::new() } else { format!("{}|", c.hub) }, room)),
                    "want": want_str, "label": label, "tone": tone, "status": dot_word(word), "glyph": "layers",
                    "settle": settle, "menu": menu,
                    "machine": machine, "mark": mark_of(p, machine),
                    "project": p.name, "projectKey": p.key, "off": false, "activity": l.activity
                });
                out.push(SwarmEntry { row: r, word, settled: l.settled });
            }
        }
    }
    out
}

/// Finished (`done` / `stopped`) swarms of a project for Project Page `Done` and Ctrl+K (`jump`), newest first.
fn ended_swarm_row(p: &MergedProject, s: &State, machine: &str, room: &str, nav: &crate::state::RoomNav, c: &Ctx) -> Value {
    let done = nav.state == "done";
    let (word, say_w, label, tone, status) = if done { ("done", "Done", "Done", "ok", "finished") } else { ("idle", "Stopped", "Stopped", "", "inactive") };
    json!({
        "id": qid(c.hub, room), "name": nav.name, "state": nav.state, "members": nav.threads.len(),
        "working": 0, "monitoring": false, "settled": true,
        "ago": crate::sidebar::ago(c.now, nav.last), "nav": format!("@room:{room}"),
        "kind": "swarm", "word": word, "title": nav.name, "say": say_w, "detail": super::home::swarm_detail(s, &nav.threads),
        "need": Value::Null, "want": "", "label": label, "tone": tone, "status": status, "glyph": if done { "circle-check" } else { "layers" },
        "settle": "", "menu": [],
        "machine": machine, "mark": mark_of(p, machine),
        "project": p.name, "projectKey": p.key, "off": false, "activity": nav.last
    })
}

fn for_each_ended_swarm_of<'a>(p: &'a MergedProject<'a>, mut f: impl FnMut(&'a State, &'a str, &'a String, &'a crate::state::RoomNav)) {
    let mut states: Vec<&'a State> = p.threads.iter().filter_map(|t| t.src).collect();
    if let Some((s, _)) = &p.settings_of { states.push(s); }
    states.dedup_by(|a, b| std::ptr::eq(*a, *b));
    let mut seen: Vec<*const State> = vec![];
    for s in states {
        if seen.contains(&(s as *const State)) { continue } seen.push(s as *const State);
        for (machine, pid) in p.ids.iter().filter(|(_, pid)| s.projects.contains_key(pid.as_str())) {
            let mut rooms: Vec<(&String, &crate::state::RoomNav)> = s.rooms_nav.iter().filter(|(_, r)| r.swarm() && !r.swarm_live() && r.project == *pid).collect();
            rooms.sort_by(|a, b| b.1.last.cmp(&a.1.last).then(b.0.cmp(a.0)));
            for (room, nav) in rooms {
                f(s, machine, room, nav);
            }
        }
    }
}
fn text_of<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }

/// Whether the sidebar lists only the threads that need attention (Settings, Appearance, "Only threads that need attention": `sidebar.attention`,
/// on unless the person turns it off; #1186). On: under each project its pins and the one thread that runs or wants a look (D11). Off: every
/// thread of the project the person has not put away stays listed, as in 0.15, pins first, then the newest. Needs you is the same either way.
pub fn attention_only(st: &State) -> bool { get(st, ATTENTION) != "off" }
pub const ATTENTION: &str = "sidebar.attention";
/// Whether the person explicitly unsettled this thread (`Override::ForcedActive`), keeping it in the active list even if its turn completed.
fn forced_active(f: &Th) -> bool {
    f.t.thread.or_else(|| f.t.src.and_then(|s| s.threads.get(f.t.id.as_ref()))).map_or(false, |x| x.override_ == crate::state::Override::ForcedActive)
}
/// Whether a project's thread belongs in its collapsed-by-default `Done (N)` fold (when `sidebar.attention` is off):
/// completed (`done`) and settled threads collapse unless pinned, live (`running`/`monitoring`/`limit`/`needs`), or explicitly unsettled (`ForcedActive`).
fn is_done_fold(f: &Th) -> bool {
    !f.t.pinned && !live(f.word) && !forced_active(f) && (f.word == "done" || f.settled)
}

#[derive(Clone, Copy)]
struct ProjRowBaseMeta {
    base_valid_until: u64,
    running_base: usize,
    needs_base: usize,
    under_base: usize,
    folded: bool,
    listed_total: usize,
    was_quiet: bool,
    was_made_quiet: bool,
}

/// One project row: the merged row (`merged::row_json`) with its counts and its visible threads (Needs you's are not repeated under it).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn project_row(st: &State, c: &Ctx, p: &MergedProject, ths: &[Th], sw: &[SwarmRef<'_>], wait: Option<&Wait>, gid: &str, groups_list: &[(String, String)], folders: &HashMap<String, Vec<TaskFolder>>, folder_of_thread: &HashMap<&str, &str>, peering_live: Option<&[(String, String)]>, lookups: &SidebarLookups<'_>, any_active_snooze: bool, pflags: Option<&ProjFlags>, is_held: bool) -> Value {
    project_row_with_vu(st, c, p, ths, sw, &[], wait, gid, groups_list, folders, folder_of_thread, peering_live, lookups, any_active_snooze, pflags, is_held, None, None, None, None)
}

#[allow(clippy::too_many_arguments)]
fn project_row_with_vu(st: &State, c: &Ctx, p: &MergedProject, ths: &[Th], sw: &[SwarmRef<'_>], rooms: &[RoomRef<'_>], wait: Option<&Wait>, gid: &str, groups_list: &[(String, String)], folders: &HashMap<String, Vec<TaskFolder>>, folder_of_thread: &HashMap<&str, &str>, peering_live: Option<&[(String, String)]>, lookups: &SidebarLookups<'_>, any_active_snooze: bool, pflags: Option<&ProjFlags>, is_held: bool, mut vu_out: Option<&mut u64>, listed_total_override: Option<usize>, mut base_meta_out: Option<&mut ProjRowBaseMeta>, query_matcher: Option<&crate::sidebar::QueryMatcher>) -> Value {
    let mut base_vu_acc = u64::MAX;
    let mut swarm_vu_acc = u64::MAX;
    let track_vu = vu_out.is_some();
    if track_vu {
        if p.last_activity > 0 {
            let t1 = sec_day_next_change(c.now, p.last_activity);
            if t1 > c.now && t1 < base_vu_acc { base_vu_acc = t1; }
            let t2 = p.last_activity.saturating_add(QUIET);
            if t2 > c.now && t2 < base_vu_acc { base_vu_acc = t2; }
        }
        let vis = lookups.visited_at(p);
        if vis > 0 {
            let tv = vis.saturating_add(QUIET);
            if tv > c.now && tv < base_vu_acc { base_vu_acc = tv; }
        }
        for x in sw {
            if x.nav.last > 0 {
                let t1 = sec_ago_next_change(c.now, x.nav.last);
                if t1 > c.now && t1 < swarm_vu_acc { swarm_vu_acc = t1; }
            }
            let t2 = x.activity().saturating_add(crate::sidebar::SWARM_STALE);
            if t2 > c.now && t2 < swarm_vu_acc { swarm_vu_acc = t2; }
        }
    }
    let mut r = match pflags {
        Some(pf) => super::merged::row_json_with_count_cap(p, pf.unarchived_count, 38),
        None => super::merged::row_json_with_count_cap(p, p.threads.iter().filter(|t| !t.archived).count(), 38),
    };
    // what runs: a turn running (one that also asks the person counts here and in Needs you), work it owns, a turn held for a reset
    let running = if !any_active_snooze {
        match pflags {
            Some(pf) => pf.running_count_unsnoozed,
            None => ths.iter().filter(|f| matches!(f.word, "running" | "monitoring" | "limit") || (f.word == "needs" && f.t.thread.or_else(|| f.t.src.and_then(|s| s.threads.get(f.t.id.as_ref()))).map_or(false, |x| x.turn == Turn::Running))).count(),
        }
    } else if pflags.is_some_and(|pf| pf.running_count_unsnoozed == 0) {
        0
    } else {
        ths.iter().filter(|f| !snoozed(f, c.now)).filter(|f| matches!(f.word, "running" | "monitoring" | "limit") || (f.word == "needs" && f.t.thread.or_else(|| f.t.src.and_then(|s| s.threads.get(f.t.id.as_ref()))).map_or(false, |x| x.turn == Turn::Running))).count()
    };
    let needs = if !any_active_snooze {
        match pflags {
            Some(pf) => pf.needs_count_unsnoozed,
            None => ths.iter().filter(|f| f.needs).count(),
        }
    } else if pflags.is_some_and(|pf| !pf.has_needs) {
        0
    } else if let Some(pf) = pflags {
        pf.special_indices.iter().map(|&idx| &ths[idx as usize]).filter(|f| f.needs && !snoozed(f, c.now)).count()
    } else {
        ths.iter().filter(|f| f.needs && !snoozed(f, c.now)).count()
    };
    let q = c.query;
    let every = !attention_only(st);
    let on_show = |f: &Th| !c.selected.is_empty() && f.t.id == c.selected;
    let sw_unfolded: Vec<&SwarmRef<'_>> = sw.iter().filter(|x| !x.settled() && (x.word() == "running" || (x.word() == "idle" && c.now.saturating_sub(x.activity()) < crate::sidebar::SWARM_STALE))).collect();
    // Filed non-pinned threads are grouped into their folder; in attention-only mode, a filed thread that needs the person
    // still appears in the top-level `Needs you` section (so asks are never hidden) as well as inside its folder.
    let proj_folders: &[TaskFolder] = if p.key.is_empty() { &[] } else { folders.get(p.key.as_ref()).map_or(&[], Vec::as_slice) };
    let mut by_folder: HashMap<&str, Vec<&Th>> = HashMap::new();
    let mut filed_ids: HashSet<&str> = HashSet::new();
    if q.is_empty() && !proj_folders.is_empty() && !folder_of_thread.is_empty() {
        for f in ths.iter().filter(|f| !f.kid && !f.t.archived && !f.t.pinned) {
            if let Some(&fid) = folder_of_thread.get(f.t.id.as_ref()) {
                if proj_folders.iter().any(|pf| pf.id == fid) {
                    filed_ids.insert(f.t.id.as_ref());
                    by_folder.entry(fid).or_default().push(f);
                }
            }
        }
    }
    let has_selected_in_folder = by_folder.values().any(|v| v.iter().any(|f| on_show(f)));
    let vu_cell = std::cell::Cell::new(base_vu_acc);
    let pre_move_opt = peering_live.map(|pl| ProjectMoveTargets::of(p, pl));
    let render_proj_row = |f: &Th, folder_id: &str| -> Value {
        if track_vu && f.t.activity > 0 {
            let t = sec_ago_next_change(c.now, f.t.activity);
            if t > c.now && t < vu_cell.get() {
                vu_cell.set(t);
            }
        }
        match &pre_move_opt {
            Some(pm) => thread_row_with_pre_move(c.hub, c.now, p, f, proj_folders, folder_id, pm),
            None => thread_row_with_peering(c.hub, c.now, p, f, proj_folders, folder_id, peering_live),
        }
    };
    let (rows, done_rows, done_count, done_open, done_toggle, folded, under) = if every && q.is_empty() {
        // Settings' "Only threads that need attention" off: active threads stay directly under the project, while completed (`done`)
        // and settled threads collapse into a collapsed-by-default `Done (N)` fold under the project.
        let done_toggle = format!("proj-done:{}", p.key);
        let done_open_req = c.open.contains(&done_toggle);
        let has_selected = has_selected_in_folder
            || if c.selected.is_empty() {
                false
            } else if let Some(pf) = pflags {
                pf.selected_idx.is_some_and(|idx| !filed_ids.contains(ths[idx as usize].t.id.as_ref()))
            } else {
                ths.iter().any(|f| on_show(f) && !filed_ids.contains(f.t.id.as_ref()))
            };
        let folded = lookups.folded_at(&p.key) > 0 && !has_selected;
        let sel_special = pflags.is_some_and(|pf| {
            pf.selected_idx.is_some_and(|sidx| {
                let sf = &ths[sidx as usize];
                sf.kid || sf.t.archived || (!done_open_req && is_done_fold(sf))
            })
        });
        let (rows, done_rows, under_active, done_total) = if let Some(pf) = pflags.filter(|_| proj_folders.is_empty() && !sel_special) {
            if folded {
                (Vec::new(), Vec::new(), pf.every_active_count.min(PAGE), pf.every_done_count)
            } else {
                let under_active = pf.every_active_count.min(PAGE);
                let mut rows: Vec<Value> = Vec::with_capacity(under_active);
                if pf.every_pinned_active.len() > 1 {
                    let mut pinned_active: Vec<&Th> = pf.every_pinned_active.iter().map(|&idx| &ths[idx as usize]).collect();
                    pinned_active.sort_by_key(|f| pin_rank(f));
                    for f in pinned_active.iter().take(under_active) {
                        rows.push(render_proj_row(f, ""));
                    }
                } else {
                    for &idx in pf.every_pinned_active.iter().take(under_active) {
                        rows.push(render_proj_row(&ths[idx as usize], ""));
                    }
                }
                let unpinned_take = under_active.saturating_sub(pf.every_pinned_active.len());
                for &idx in pf.every_unpinned_active.iter().take(unpinned_take) {
                    rows.push(render_proj_row(&ths[idx as usize], ""));
                }
                let done_rows: Vec<Value> = if done_open_req && pf.every_done_count > 0 {
                    pf.every_done_indices.iter().map(|&idx| render_proj_row(&ths[idx as usize], "")).collect()
                } else {
                    Vec::new()
                };
                (rows, done_rows, under_active, pf.every_done_count)
            }
        } else if folded {
            let mut active_count: usize = 0;
            let mut done_total: usize = 0;
            for f in ths.iter() {
                if !((!f.kid && !f.t.archived) || on_show(f)) { continue }
                if !filed_ids.is_empty() && filed_ids.contains(f.t.id.as_ref()) { continue }
                if is_done_fold(f) {
                    if on_show(f) && !done_open_req { active_count += 1; } else { done_total += 1; }
                } else {
                    active_count += 1;
                }
            }
            (Vec::new(), Vec::new(), active_count.min(PAGE), done_total)
        } else {
            let mut pinned_active: Vec<&Th> = Vec::new();
            let mut unpinned_active: Vec<&Th> = Vec::with_capacity(PAGE.min(ths.len()));
            let mut active_total: usize = 0;
            let mut done_ths: Vec<&Th> = if done_open_req { Vec::with_capacity(PAGE.min(ths.len())) } else { Vec::new() };
            let mut done_total: usize = 0;
            for f in ths.iter() {
                if !((!f.kid && !f.t.archived) || on_show(f)) { continue }
                if !filed_ids.is_empty() && filed_ids.contains(f.t.id.as_ref()) { continue }
                if is_done_fold(f) {
                    if on_show(f) && !done_open_req {
                        active_total += 1;
                        if f.t.pinned {
                            pinned_active.push(f);
                        } else if unpinned_active.len() < PAGE {
                            unpinned_active.push(f);
                        }
                    } else {
                        done_total += 1;
                        if done_open_req && done_ths.len() < PAGE {
                            done_ths.push(f);
                        }
                    }
                } else {
                    active_total += 1;
                    if f.t.pinned {
                        pinned_active.push(f);
                    } else if unpinned_active.len() < PAGE {
                        unpinned_active.push(f);
                    }
                }
            }
            if pinned_active.len() > 1 {
                pinned_active.sort_by_key(|f| pin_rank(f));
            }
            let under_active = active_total.min(PAGE);
            let unpinned_take = under_active.saturating_sub(pinned_active.len());
            let mut rows: Vec<Value> = Vec::with_capacity(under_active);
            for f in pinned_active.iter().take(under_active) {
                rows.push(render_proj_row(f, ""));
            }
            for f in unpinned_active.iter().take(unpinned_take) {
                rows.push(render_proj_row(f, ""));
            }
            let done_rows: Vec<Value> = if done_open_req && done_total > 0 {
                done_ths.iter().map(|f| render_proj_row(f, "")).collect()
            } else {
                Vec::new()
            };
            (rows, done_rows, under_active, done_total)
        };
        let done_count = if folded { 0 } else { done_total };
        let done_open = !folded && done_total > 0 && done_open_req;
        let under = under_active + done_total + sw_unfolded.len() + rooms.len() + proj_folders.len();
        (rows, done_rows, done_count, done_open, if done_count > 0 { done_toggle } else { String::new() }, folded, under)
    } else {
        let mut shown: Vec<&Th> = if q.is_empty() {
            if let Some(pf) = pflags {
                if !is_held && pf.special_count == 0 {
                    Vec::new()
                } else {
                    let mut v: Vec<&Th> = Vec::with_capacity(pf.special_indices.len() + usize::from(pf.selected_idx.is_some()));
                    let mut saw_sel = false;
                    for &idx in &pf.special_indices {
                        if pf.selected_idx == Some(idx) { saw_sel = true; }
                        let f = &ths[idx as usize];
                        if filed_ids.contains(f.t.id.as_ref()) { continue }
                        let snz = any_active_snooze && snoozed(f, c.now);
                        if (!f.needs || snz) && ((f.show && !f.kid && !snz) || on_show(f)) {
                            v.push(f);
                        }
                    }
                    if !saw_sel {
                        if let Some(sidx) = pf.selected_idx {
                            let f = &ths[sidx as usize];
                            if !filed_ids.contains(f.t.id.as_ref()) {
                                let snz = any_active_snooze && snoozed(f, c.now);
                                if !f.needs || snz {
                                    v.push(f);
                                }
                            }
                        }
                    }
                    v
                }
            } else {
                ths.iter().filter(|f| {
                    if filed_ids.contains(f.t.id.as_ref()) { return false }
                    let snz = any_active_snooze && snoozed(f, c.now);
                    (!f.needs || snz) && ((f.show && !f.kid && !snz) || on_show(f))
                }).collect()
            }
        } else if let Some(qm) = query_matcher {
            ths.iter().filter(|f| qm.matches(&f.t.title)).collect()
        } else {
            ths.iter().filter(|f| crate::sidebar::word_hit(&f.t.title, q)).collect()
        };
        // a pinned thread is a fixed row of its project: first, where it was pinned, whatever runs or stops below it (and never cut by UNDER)
        if q.is_empty() { shown.sort_by_key(|f| pin_rank(f)); }
        // At most its two pins and one other: the one on show, else the newest stop that still wants a look (the person, 2026-11-15: "the
        // max number of threads viewable under a project are 2 pinned plus one active"); since 2026-12-03 their chevron folds them away as every other list does
        if q.is_empty() && !every {
            let mut other: Vec<&Th> = shown.iter().filter(|f| !f.t.pinned).copied().collect();
            // what runs is a row of Running (`build`), not repeated here: under a project, its pins, the thread on show, else its newest stop
            other.retain(|f| !live(f.word) || on_show(f));
            other.sort_by_key(|f| (f.t.id != c.selected, std::cmp::Reverse(f.t.activity)));
            let pins: Vec<&Th> = shown.iter().filter(|f| f.t.pinned).take(crate::commands::plan::PINS).copied().collect();
            shown = pins.into_iter().chain(other.into_iter().take(1)).collect();
        }
        let under_threads = shown.len().min(if every { PAGE } else { UNDER });
        // its chevron folds these few rows away too (the person, 2026-12-03: every row with something under it folds); the thread on show stays
        let has_selected = has_selected_in_folder || shown.iter().take(under_threads).any(|f| on_show(f));
        let folded = q.is_empty() && lookups.folded_at(&p.key) > 0 && !has_selected;
        let under = if q.is_empty() { under_threads + sw_unfolded.len() + rooms.len() + proj_folders.len() } else { 0 };
        let rows: Vec<Value> = if folded { vec![] } else { shown.iter().take(under_threads).map(|f| render_proj_row(f, "")).collect() };
        (rows, vec![], 0, false, String::new(), folded, under)
    };
    let folders_json: Vec<Value> = if q.is_empty() && !folded && !proj_folders.is_empty() {
        proj_folders.iter().map(|fld| {
            let mut fths: Vec<&Th> = by_folder.remove(fld.id.as_str()).unwrap_or_default();
            fths.sort_by_key(|f| (is_done_fold(f), std::cmp::Reverse(f.t.activity)));
            let open = folder_folded_at(st, &fld.id) == 0;
            let capped: Vec<&Th> = fths.into_iter().take(PAGE).collect();
            let count = capped.len();
            let render_row = |f: &&Th| {
                let mut row = render_proj_row(f, &fld.id);
                if is_done_fold(f) { row["faded"] = json!(true); }
                row
            };
            // When collapsed and holding the selected thread, keep open: false (chevron-right, count unchanged)
            // while still exposing just the selected row so the open thread is never hidden.
            let frows: Vec<Value> = if open {
                capped.iter().map(render_row).collect()
            } else {
                capped.iter().filter(|f| on_show(f)).map(render_row).collect()
            };
            let menu = json!([
                {"id":"rename","label":"Rename folder","action":"folder-rename-start","value":fld.id},
                {"id":"fold","label":if open { "Collapse" } else { "Expand" },"action":"folder-fold","value":fld.id},
                {"id":"delete","label":"Delete folder","action":"folder-delete","value":fld.id,"note":"Threads move back to the project"},
            ]);
            let mut folder = json!({
                "id": fld.id,
                "title": fld.title,
                "project": p.key,
                "count": count,
                "open": open,
                "toggle": fld.id,
                "fold": "folder-fold",
            });
            folder["threads"] = Value::Array(frows);
            folder["menu"] = menu;
            folder
        }).collect()
    } else {
        vec![]
    };
    let rows = if is_held && !rows.is_empty() { nest_on_show(c, p, ths, rows) } else { rows };
    let rows_len = rows.len();
    let done_rows_len = done_rows.len();
    let folder_shown: usize = folders_json.iter().map(|f| f["threads"].as_array().map_or(0, Vec::len)).sum();
    let live: Vec<Value> = if !q.is_empty() {
        sw.iter().filter(|x| !x.settled() && (hit(&p.name, q) || hit(x.title(), q))).map(|x| x.materialize(p, c)).collect()
    } else if folded {
        // folded, its swarms and rooms go with its threads; what runs or asks in them stays in the row's own counts (`running`, `needsCount`)
        vec![]
    } else {
        sw_unfolded.iter().map(|x| x.materialize(p, c)).collect()
    };
    let room_rows: Vec<Value> = rooms.iter().filter(|x| if q.is_empty() { !folded } else { hit(&p.name, q) || hit(&x.nav.name, q) }).map(|x| x.materialize(p, c)).collect();
    let has_board = p.here.is_some() && hardware(&p.folder);
    let fold_active = q.is_empty() && under > 0;
    let mark_val = if p.here.is_none() && (folded || rows_len == 0) {
        let mut on: Vec<&str> = p.ids.iter().map(|(m, _)| m.as_ref()).collect(); on.sort_unstable(); on.dedup();
        if let [m] = on[..] { Some(mark_of(p, m)) } else { None }
    } else {
        None
    };
    let running_total = running + sw.iter().filter(|x| !x.settled() && x.word() == "running").count();
    let needs_total = needs + sw.iter().filter(|x| !x.settled() && matches!(x.word(), "needs" | "failed")).count();
    let menu_val = project_menu_with_wait(st, p, gid, groups_list, c.now, wait, Some(lookups));
    let off_val = !p.machines.is_empty() && p.machines.iter().all(|m| m["dim"] == true);
    let dots_val = Value::Array(p.machines.iter().map(|m| {
        use std::sync::OnceLock;
        static DOT_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        let mut dm = DOT_TMPL.get_or_init(|| {
            let mut dm = serde_json::Map::with_capacity(5);
            dm.insert("name".into(), Value::Null);
            dm.insert("short".into(), Value::Null);
            dm.insert("here".into(), Value::Null);
            dm.insert("dim".into(), Value::Null);
            dm.insert("note".into(), Value::Null);
            dm
        }).clone();
        let mut it = dm.values_mut();
        *it.next().unwrap() = m["name"].clone();
        *it.next().unwrap() = m["short"].clone();
        *it.next().unwrap() = m["here"].clone();
        *it.next().unwrap() = m["dim"].clone();
        *it.next().unwrap() = m["note"].clone();
        Value::Object(dm)
    }).collect());
    let made_quiet_val = lookups.made_quiet(p);
    let is_quiet_val = lookups.is_quiet(p, c.now);
    let listed_total_val = listed_total_override.unwrap_or(ths.len());
    if let Some(o) = r.as_object_mut() {
        o.insert("id".into(), Value::String(qid(c.hub, &pid_of(p))));
        o.insert("title".into(), Value::String(p.name.as_ref().into()));
        o.insert("pinned".into(), Value::Bool(lookups.pinned_at(&p.key) > 0));
        o.insert("threads".into(), Value::Array(rows));
        if !folders_json.is_empty() {
            o.insert("folders".into(), Value::Array(folders_json));
        }
        if done_count > 0 {
            o.insert("done".into(), Value::Array(done_rows));
            o.insert("doneCount".into(), Value::from(done_count));
            o.insert("doneOpen".into(), Value::Bool(done_open));
            o.insert("doneToggle".into(), Value::String(done_toggle));
        }
        o.insert("more".into(), Value::from(listed_total_val.saturating_sub(rows_len + done_rows_len + folder_shown)));
        o.insert("rest".into(), Value::from(0u64));
        o.insert("running".into(), Value::from(running_total));
        o.insert("needsCount".into(), Value::from(needs_total));
        o.insert("hasBoard".into(), Value::Bool(has_board));
        o.insert("hasSchematic".into(), Value::Bool(has_board));
        if fold_active {
            o.insert("fold".into(), Value::String("project-fold".into()));
            o.insert("folded".into(), Value::Bool(folded));
            o.insert("under".into(), Value::from(under));
        } else {
            o.insert("fold".into(), Value::String(String::new()));
            o.insert("folded".into(), Value::Bool(false));
            o.insert("under".into(), Value::from(0u64));
        }
        if let Some(mv) = mark_val {
            o.insert("mark".into(), mv);
        }
        o.insert("swarms".into(), Value::Array(live));
        o.insert("rooms".into(), Value::Array(room_rows));
        o.insert("group".into(), Value::String(gid.into()));
        o.insert("archived".into(), Value::Bool(made_quiet_val));
        o.insert("quiet".into(), Value::Bool(is_quiet_val));
        o.insert("age".into(), Value::String(age(c.now, p.last_activity)));
        if let Some(w) = wait.filter(|w| !w.due(c.now)) {
            o.insert("waitTag".into(), Value::String(w.tag().into()));
            o.insert("waitWhen".into(), Value::String(w.when(c.now)));
            o.insert("waitOver".into(), Value::Bool(w.due(c.now)));
            o.insert("wake".into(), Value::String(format!("{}\u{1f}", p.key)));
        }
        o.insert("menu".into(), menu_val);
        o.insert("nav".into(), Value::String(p.key.as_ref().into()));
        o.insert("off".into(), Value::Bool(off_val));
        o.insert("dots".into(), dots_val);
    }
    let final_base_vu = vu_cell.get();
    if let Some(vu) = vu_out.as_deref_mut() {
        *vu = (*vu).min(final_base_vu.min(swarm_vu_acc));
    }
    if let Some(bm) = base_meta_out.as_deref_mut() {
        bm.base_valid_until = bm.base_valid_until.min(final_base_vu);
        bm.running_base = running;
        bm.needs_base = needs;
        bm.under_base = if q.is_empty() { under.saturating_sub(sw_unfolded.len() + rooms.len()) } else { under };
        bm.folded = folded;
        bm.listed_total = listed_total_val;
        bm.was_quiet = is_quiet_val;
        bm.was_made_quiet = made_quiet_val;
    }
    r
}
/// A subthread on show (New subthread opens on one, still empty) is listed one step in, right under its parent's row; the parent's row is
/// added when the project's few fixed rows do not have it. Without that it read as a stray top-level thread, or (before it was opened) not
/// at all. Other subthreads stay as they were.
fn nest_on_show(c: &Ctx, p: &MergedProject, ths: &[Th], mut rows: Vec<Value>) -> Vec<Value> {
    let Some(f) = ths.iter().find(|f| !c.selected.is_empty() && f.t.id == c.selected) else { return rows };
    let Some(st) = f.t.src else { return rows };
    let par = crate::sidebar::shown_parent(st, c.selected);
    let Some(pf) = ths.iter().find(|x| !par.is_empty() && x.t.id == par) else { return rows };
    let (sel, pid) = (json!(qid(c.hub, c.selected)), json!(qid(c.hub, par)));
    let Some(i) = rows.iter().position(|r| r["id"] == sel) else { return rows };
    let mut child = rows.remove(i);
    child["depth"] = json!(1);
    let at = match rows.iter().position(|r| r["id"] == pid) { Some(j) => j + 1, None => { let j = i.min(rows.len()); rows.insert(j, thread_row(c.hub, c.now, p, pf)); j + 1 } };
    rows.insert(at, child);
    rows
}
const HW_TTL: std::time::Duration = std::time::Duration::from_secs(300);
fn hw_cache() -> &'static std::sync::RwLock<HashMap<String, (std::time::Instant, bool)>> {
    static HW: std::sync::OnceLock<std::sync::RwLock<HashMap<String, (std::time::Instant, bool)>>> = std::sync::OnceLock::new();
    HW.get_or_init(Default::default)
}
fn hw_pending() -> &'static std::sync::Mutex<HashSet<String>> {
    static PENDING: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    PENDING.get_or_init(Default::default)
}
fn hw_callbacks() -> &'static std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>> {
    static CBS: std::sync::OnceLock<std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>> = std::sync::OnceLock::new();
    CBS.get_or_init(Default::default)
}
/// Monotonic generation bumped whenever a project's cached `hardware(folder)` flag changes from
/// its cold-miss default (`false`) or previous cached value.
static HW_CACHE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn hw_cache_gen() -> u64 { HW_CACHE_GEN.load(std::sync::atomic::Ordering::Relaxed) }

std::thread_local! {
    static NONBLOCKING_HW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// While held on the presenter thread, `hardware(folder)` never runs synchronous disk walks on a
/// cold cache miss; it queues the folder onto the coalesced background worker and returns `false`.
pub struct NonblockingHwGuard(bool);
impl NonblockingHwGuard {
    pub fn enter() -> Self { Self(NONBLOCKING_HW.with(|c| c.replace(true))) }
}
impl Drop for NonblockingHwGuard {
    fn drop(&mut self) { NONBLOCKING_HW.with(|c| c.set(self.0)); }
}
pub(crate) fn is_nonblocking_hw() -> bool { NONBLOCKING_HW.with(|c| c.get()) }
/// True while a full-project-list `warm_hardware_cache_async` sweep is queued or running.
/// While set, `hardware()` serves stale cached entries immediately with zero mutex locks and zero `spawn_blocking` calls.
static HW_WARM_ALL_INFLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// True while the single coalesced background hardware-refresh worker is running.
static HW_WORKER_INFLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
static HW_SPAWN_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Return all non-empty project roots not yet present in `hw_cache()`, so callers can pre-warm them off `state.read`.
pub fn missing_hardware_roots<'a>(roots: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let m = hw_cache().read().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::new();
    for r in roots {
        if !r.is_empty() && !m.contains_key(r) {
            out.push(r.to_string());
        }
    }
    out
}
/// Whether any cached hardware-folder entry is past its 300s TTL and should be refreshed in the background.
pub fn hardware_cache_due() -> bool {
    if HW_WARM_ALL_INFLIGHT.load(std::sync::atomic::Ordering::Acquire)
        || HW_WORKER_INFLIGHT.load(std::sync::atomic::Ordering::Acquire)
    {
        return false;
    }
    let m = hw_cache().read().unwrap_or_else(|e| e.into_inner());
    m.values().any(|(at, _)| at.elapsed() >= HW_TTL)
}
/// Refresh expired (or missing) `hardware(folder)` entries outside `state.read` so `present.sections` never stalls on disk I/O.
/// Returns `true` iff any entry changed from its cold-miss default (`false`) or previous cached value.
fn warm_hardware_cache_inner(roots: &[String]) -> bool {
    let due: Vec<String> = {
        let m = hw_cache().read().unwrap_or_else(|e| e.into_inner());
        roots.iter()
            .filter(|r| !r.is_empty() && m.get(r.as_str()).map_or(true, |(at, _)| at.elapsed() >= HW_TTL))
            .cloned()
            .collect()
    };
    if due.is_empty() { return false; }
    let updates: Vec<(String, bool)> = due.into_iter()
        .map(|folder| { let v = crate::files::kicad::canonical::hardware(&folder); (folder, v) })
        .collect();
    let now = std::time::Instant::now();
    let mut changed = false;
    {
        let mut m = hw_cache().write().unwrap_or_else(|e| e.into_inner());
        for (folder, v) in updates {
            let prev = m.insert(folder, (now, v));
            if prev.map_or(v, |(_, old)| old != v) { changed = true; }
        }
    }
    if changed {
        HW_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    changed
}
/// Spawn at most one coalesced background worker to drain `hw_pending()` sequentially, preventing a
/// thundering herd of N concurrent `spawn_blocking` OS threads when `HW_TTL` expires.
fn kick_hw_worker() {
    if HW_WORKER_INFLIGHT.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_err() {
        return;
    }
    #[cfg(test)]
    HW_SPAWN_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            HW_WARM_ALL_INFLIGHT.store(false, std::sync::atomic::Ordering::Release);
            HW_WORKER_INFLIGHT.store(false, std::sync::atomic::Ordering::Release);
        }
    }
    let work = move || {
        let mut _guard = Some(Reset);
        let mut any_changed = false;
        loop {
            let batch: Vec<String> = {
                let mut p = hw_pending().lock().unwrap_or_else(|e| e.into_inner());
                p.drain().collect()
            };
            if batch.is_empty() {
                drop(_guard.take());
                let more = !hw_pending().lock().unwrap_or_else(|e| e.into_inner()).is_empty();
                if more && HW_WORKER_INFLIGHT.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_ok() {
                    _guard = Some(Reset);
                    continue;
                }
                break;
            }
            if warm_hardware_cache_inner(&batch) { any_changed = true; }
        }
        let cbs: Vec<Box<dyn FnOnce() + Send>> = {
            let mut g = hw_callbacks().lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *g)
        };
        if any_changed {
            for cb in cbs { cb(); }
        }
    };
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn_blocking(work);
    } else {
        std::thread::spawn(work);
    }
}
/// Non-blocking single-flight warmer for cold-miss hardware roots: queues them on the coalesced
/// background worker and invokes `on_changed` when any newly discovered project is a hardware project.
pub fn warm_missing_hardware_async_then(roots: Vec<String>, on_changed: impl FnOnce() + Send + 'static) {
    if roots.is_empty() { return }
    {
        let mut p = hw_pending().lock().unwrap_or_else(|e| e.into_inner());
        for r in roots {
            if !r.is_empty() { p.insert(r); }
        }
    }
    {
        let mut cbs = hw_callbacks().lock().unwrap_or_else(|e| e.into_inner());
        if cbs.len() < 8 { cbs.push(Box::new(on_changed)); }
    }
    kick_hw_worker();
}
/// Stale-while-revalidate background refresh of `hardware(folder)` for `roots`, coalesced onto a single
/// background worker and guarded by `HW_WARM_ALL_INFLIGHT`.
pub fn warm_hardware_cache_async(roots: Vec<String>) {
    warm_hardware_cache_async_then(roots, || {});
}
/// Like `warm_hardware_cache_async`, invoking `on_changed` when any refreshed hardware flag changed.
pub fn warm_hardware_cache_async_then(roots: Vec<String>, on_changed: impl FnOnce() + Send + 'static) {
    if roots.is_empty() { return }
    if HW_WARM_ALL_INFLIGHT.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Acquire).is_err() {
        return;
    }
    {
        let mut p = hw_pending().lock().unwrap_or_else(|e| e.into_inner());
        for r in roots {
            if !r.is_empty() {
                p.insert(r);
            }
        }
    }
    {
        let mut cbs = hw_callbacks().lock().unwrap_or_else(|e| e.into_inner());
        if cbs.len() < 8 { cbs.push(Box::new(on_changed)); }
    }
    kick_hw_worker();
}
/// `kicad::canonical::hardware` of a project's folder, remembered for five minutes: the sidebar asks for every project at every picture.
/// On TTL expiry, serves the stale cached value immediately and coalesces any refresh onto a single background worker
/// (or skips queuing completely when `HW_WARM_ALL_INFLIGHT` is already running) so `present.sections` never blocks `state.read`
/// or triggers a `spawn_blocking` thundering herd.
fn hardware(folder: &str) -> bool {
    if folder.is_empty() { return false }
    let m = hw_cache();
    if let Some((at, v)) = m.read().unwrap_or_else(|e| e.into_inner()).get(folder).copied() {
        if at.elapsed() < HW_TTL {
            return v;
        }
        if !HW_WARM_ALL_INFLIGHT.load(std::sync::atomic::Ordering::Acquire) {
            hw_pending().lock().unwrap_or_else(|e| e.into_inner()).insert(folder.to_string());
            kick_hw_worker();
        }
        return v;
    }
    if NONBLOCKING_HW.with(|nb| nb.get()) {
        hw_pending().lock().unwrap_or_else(|e| e.into_inner()).insert(folder.to_string());
        kick_hw_worker();
        return false;
    }
    let v = crate::files::kicad::canonical::hardware(folder);
    let prev = m.write().unwrap_or_else(|e| e.into_inner()).insert(folder.to_string(), (std::time::Instant::now(), v));
    if prev.map_or(v, |(_, old)| old != v) {
        HW_CACHE_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    v
}
// json! serializes embedded Values again. Move the finished rows, including their menus.
fn thread_section(id: &str, title: &str, rows: Vec<Value>) -> Value {
    let mut section = json!({"id":id,"kind":"threads","title":title,"count":rows.len()});
    section["rows"] = Value::Array(rows);
    section
}

fn fold_section(id: &str, title: &str, rows: Vec<Value>, c: &Ctx, extra: Value) -> Value {
    let sel_id = json!(qid(c.hub, c.selected));
    let has_sel = |r: &Value, k: &str| r[k].as_array().map_or(false, |t| t.iter().any(|x| x["id"] == sel_id));
    let open = c.open.contains(&format!("sec:{id}")) || !c.query.is_empty() || rows.iter().any(|r| has_sel(r, "threads") || has_sel(r, "done"));
    let mut s = json!({"id":id,"kind":"projects","title":title,"count":rows.len(),"fold":true,"open":open,"toggle":format!("sec:{id}")});
    s["rows"] = Value::Array(if open { rows } else { vec![] });
    if let (Some(o), Some(x)) = (s.as_object_mut(), extra.as_object()) { for (k, v) in x { o.insert(k.clone(), v.clone()); } }
    s
}

fn sorted_move_projects(st: &State) -> Vec<(&str, &str)> {
    let mut ps: Vec<(&str, &str, String)> = st.projects.iter()
        .filter(|(id, p)| !p.removed && id.as_str() != crate::sidebar::SCRATCH && !crate::sidebar::is_chats(id) && !p.root.is_empty())
        .map(|(id, p)| (id.as_str(), p.title.as_str(), p.title.to_lowercase())).collect();
    ps.sort_unstable_by(|a, b| a.2.cmp(&b.2).then(a.0.cmp(b.0)));
    ps.into_iter().map(|(id, title, _)| (id, title)).collect()
}


fn move_project_templates(move_projects: &[(&str, &str)]) -> Vec<serde_json::Map<String, Value>> {
    move_projects.iter().map(|(_, title)| {
        let mut m = serde_json::Map::with_capacity(4);
        m.insert("id".into(), Value::String("project".into()));
        m.insert("label".into(), Value::String((*title).into()));
        m.insert("action".into(), Value::String("row-move-project".into()));
        m.insert("value".into(), Value::String(String::new()));
        m
    }).collect()
}

/// A thread of no project as a row, with a thread row's own words and menu (its place is the caller's to name: a bot's thread, present/botwork.rs).
pub(super) fn chat_row(st: &State, c: &Ctx, id: &str, t: &crate::state::Thread) -> Value { chat_row_with_projects(st, c, id, t, &[], None) }
/// The threads of no project here: Quick Chats (no place of their own), then every bot's own threads with the bot's name.
fn free_threads<'a>(st: &'a State) -> impl Iterator<Item = (&'a String, &'a crate::state::Thread, Option<&'a str>)> {
    let of = move |key: &str| st.pebble.project_threads(key).into_iter().flatten().filter_map(move |id| Some((id, st.threads.get(id)?)));
    of(crate::sidebar::CHATS).map(|(id, t)| (id, t, None))
        .chain(st.bots_nav.iter().filter(|(b, _)| !b.contains('~')).flat_map(move |(b, nav)| of(&crate::state::botplace::place(b)).map(move |(id, t)| (id, t, Some(nav.name.as_str())))))
}
fn chat_row_with_projects(st: &State, c: &Ctx, id: &str, t: &crate::state::Thread, move_projects: &[(&str, &str)], move_tmpls: Option<&[serde_json::Map<String, Value>]>) -> Value {
    let w = status_of_thread(st, id, t);
    let mt = MergedThread { machine: Cow::Borrowed(""), id: Cow::Borrowed(id), title: Cow::Borrowed(t.title.as_str()), activity: t.activity, pinned: t.pinned, archived: t.archived, src: Some(st), thread: Some(t), status: Cow::Borrowed("") };
    let wn = want(&mt, w);
    let q = qid(c.hub, id);
    let se = settled_of_thread(t);
    let (lbl, tone) = badge(w, wn);
    let mut menu = vec![
        if t.pinned { json!({"id":"unpin","label":"Unpin","action":"row-unpin","value":q}) } else { json!({"id":"pin","label":"Pin","action":"row-pin","value":q}) },
        if se { json!({"id":"unsettle","label":"Unsettle","action":"row-unsettle","value":q}) } else { json!({"id":"settle","label":"Settle","action":"row-settle","value":q}) },
    ];
    if !move_projects.is_empty() {
        let targets: Vec<Value> = if let Some(tmpls) = move_tmpls {
            move_projects.iter().zip(tmpls).map(|((pid, _), tmpl)| {
                let mut val = String::with_capacity(q.len() + 1 + pid.len());
                val.push_str(&q);
                val.push('\u{1f}');
                val.push_str(pid);
                let mut m = tmpl.clone();
                if let Some(v) = m.values_mut().next_back() {
                    *v = Value::String(val);
                }
                Value::Object(m)
            }).collect()
        } else {
            move_projects.iter().map(|(pid, title)| {
                let mut val = String::with_capacity(q.len() + 1 + pid.len());
                val.push_str(&q);
                val.push('\u{1f}');
                val.push_str(pid);
                let mut m = serde_json::Map::with_capacity(4);
                m.insert("id".into(), Value::String("project".into()));
                m.insert("label".into(), Value::String((*title).into()));
                m.insert("action".into(), Value::String("row-move-project".into()));
                m.insert("value".into(), Value::String(val));
                Value::Object(m)
            }).collect()
        };
        menu.push(json!({"id":"move","label":"Move to project\u{2026}","action":"","value":"","sub":targets}));
    }
    let snooze = if t.archived || w == "needs" { json!([]) } else {
        json!([{"label":"1 hour","value":format!("{q}|1h")},{"label":"Tomorrow","value":format!("{q}|tomorrow")},{"label":"1 week","value":format!("{q}|1w")}])
    };
    let settle = if t.archived || se || live(w) || w == "needs" { String::new() } else { q.clone() };
    let mut r = json!({
        "id": q, "title": if t.title.is_empty() { "New chat" } else { t.title.as_str() }, "provider": t.provider,
        "word": w, "say": say(w), "want": wn, "status": dot_word(w), "state": turn_word(w),
        "depth": 0, "children": 0, "expanded": false, "agents": "",
        "ago": crate::sidebar::ago(c.now, t.activity), "activity": t.activity, "pinned": t.pinned,
        "machine": "", "mark": Value::Null, "project": crate::sidebar::CHATS_TITLE, "projectKey": "",
        "chat": true, "canChild": false, "off": false, "nav": q, "hide": "", "lead": [],
        "label": lbl, "tone": tone, "glyph": glyph(w, wn), "snooze": snooze, "settle": settle, "menu": menu,
    });
    super::home::enrich_sections(&mut r, Some(st), id, w, "");
    r
}

/// The sections, top to bottom. `bub` is the uberbot's sidebar row (screen.rs `bots`), or null.
pub fn build(st: &State, rows: &[MergedProject], bub: &Value, c: &Ctx) -> Value {
    build_and_jump_cached_with_groups(st, rows, bub, c, Some(Value::Null), Some(Value::Null)).0
}

/// The sections of one machine, when the sidebar's switcher has one picked (`pick`: "@here", or a linked machine's name): the projects it has a
/// copy of with its own threads, and none of another machine's asks or chats.
pub fn build_picked(st: &State, rows: &[MergedProject], bub: &Value, c: &Ctx, pick: &str) -> Value {
    let on = |machine: &str| if pick == "@here" { machine.is_empty() } else { machine == pick };
    let picked: Vec<MergedProject> = rows.iter().filter(|p| p.ids.iter().any(|(m, _)| on(m))).map(|p| {
        let mut p = p.clone();
        p.threads.retain(|t| on(&t.machine));
        p
    }).collect();
    let mut sections = build(st, &picked, bub, c);
    // one machine's work: no row says which
    for r in sections.as_array_mut().into_iter().flatten().filter(|s| s["kind"] == "projects").filter_map(|s| s["rows"].as_array_mut()).flatten() { r["mark"] = Value::Null; }
    // (asks and chats outside those projects come from the machines' whole states, not from `rows`)
    for s in sections.as_array_mut().into_iter().flatten() {
        if s["kind"] != "threads" { continue }
        let Some(rows) = s["rows"].as_array_mut() else { continue };
        let before = rows.len();
        rows.retain(|r| on(text_of(r, "machine")));
        let gone = (before - rows.len()) as u64;
        if gone > 0 { s["count"] = json!(s["count"].as_u64().unwrap_or(0).saturating_sub(gone)); }
    }
    if let Some(a) = sections.as_array_mut() { a.retain(|s| s["kind"] != "threads" || s["count"].as_u64() != Some(0)); }
    sections
}

/// Earliest `now` timestamp at which `jump` could change without any state/mirror/registry mutation
/// (only an away linked machine's thread crossing the 900s stale threshold in `far_word`).
/// Returns `u64::MAX` when no away thread is within 900s of `now`.
pub fn jump_valid_until(rows: &[MergedProject], now: u64) -> u64 {
    let mut until = u64::MAX;
    for p in rows {
        let has_away = p.machines.iter().any(|m| m["dim"] == true);
        if !has_away { continue; }
        for t in &p.threads {
            if t.machine.is_empty() { continue; }
            let away = p.machines.iter().any(|m| m["name"].as_str() == Some(t.machine.as_ref()) && m["dim"] == true);
            if away {
                let thresh = t.activity.saturating_add(900);
                if now < thresh {
                    until = until.min(thresh);
                }
            }
        }
    }
    until
}

/// Combined `build` + `jump` sharing a single `SwarmCache`, `swarms_by_proj`, and a single pass of `facts_here` over all threads.
#[cfg(test)]
pub fn build_and_jump(st: &State, rows: &[MergedProject], bub: &Value, c: &Ctx) -> (Value, Value) {
    build_and_jump_cached(st, rows, bub, c, None)
}

/// Like `build_and_jump`, but skips recomputing `jump` when `cached_jump` is supplied (already verified valid for the same state/mirrors/hub/now).
#[cfg(test)]
pub fn build_and_jump_cached(st: &State, rows: &[MergedProject], bub: &Value, c: &Ctx, cached_jump: Option<Value>) -> (Value, Value) {
    let (s, j, _) = build_and_jump_cached_with_groups(st, rows, bub, c, cached_jump, Some(Value::Null));
    (s, j)
}

/// Contiguous flat table of per-project `Th` facts (1 heap allocation instead of N per-project `Vec<Th>`).
struct FactsTable<'a> {
    flat: Vec<Th<'a>>,
    ranges: Vec<(usize, usize)>,
}
impl<'a> FactsTable<'a> {
    #[inline]
    fn get(&self, pi: usize) -> &[Th<'a>] {
        let (s, e) = self.ranges[pi];
        &self.flat[s..e]
    }
}

struct ProjFlags {
    has_needs: bool,
    has_running: bool,
    has_shows_unsnoozed: bool,
    special_count: usize,
    running_count_unsnoozed: usize,
    needs_count_unsnoozed: usize,
    selected_idx: Option<u32>,
    /// Indices into `facts_build[pi]` where `f.needs || f.show` so `jump`, `needs`, `running`,
    /// `snoozed`, and `project_row` can visit only special threads in O(special_count).
    special_indices: Vec<u32>,
    /// Maximum `t.activity` among listed threads in `facts_build[pi]`.
    max_activity: u64,
    /// Whether `facts_build[pi]` is ordered by `t.activity` descending (always true from `merged_projects`).
    threads_desc: bool,
    unarchived_count: usize,
    /// Precomputed `sidebar.attention = off` (`every == true`) counts & top-`PAGE` indices
    /// accumulated during Loop 1 so `project_row` avoids a second full scan of `ths`.
    every_active_count: usize,
    every_done_count: usize,
    every_pinned_active: Vec<u32>,
    every_unpinned_active: Vec<u32>,
    every_done_indices: Vec<u32>,
}
impl Default for ProjFlags {
    fn default() -> Self {
        Self {
            has_needs: false,
            has_running: false,
            has_shows_unsnoozed: false,
            special_count: 0,
            running_count_unsnoozed: 0,
            needs_count_unsnoozed: 0,
            selected_idx: None,
            special_indices: Vec::new(),
            max_activity: 0,
            threads_desc: true,
            unarchived_count: 0,
            every_active_count: 0,
            every_done_count: 0,
            every_pinned_active: Vec::new(),
            every_unpinned_active: Vec::new(),
            every_done_indices: Vec::new(),
        }
    }
}

#[inline]
fn sec_ago_next_change(now: u64, at: u64) -> u64 {
    let s = now.saturating_sub(at);
    if s < 60 {
        at.saturating_add(60)
    } else if s < 3600 {
        at.saturating_add((s / 60 + 1) * 60)
    } else if s < 86400 {
        at.saturating_add((s / 3600 + 1) * 3600)
    } else {
        at.saturating_add((s / 86400 + 1) * 86400)
    }
}

#[inline]
fn sec_day_next_change(now: u64, at: u64) -> u64 {
    let s = now.saturating_sub(at);
    at.saturating_add((s / 86400 + 1) * 86400)
}

#[derive(Clone, PartialEq, Eq)]
struct ProjRowScopeKey {
    st_ptr: usize,
    state_id: u64,
    proj_sidebar_global_rev: u64,
    hub: String,
    every: bool,
    hw_gen: u64,
    peering_live: Vec<(String, String)>,
}

struct CachedProjRow {
    row_ver: u64,
    proj_rev: u64,
    last_activity: u64,
    fold_requested: bool,
    done_open_req: bool,
    sw_sig: (u64, u64),
    selected: String,
    running_count: usize,
    machines_sig: u64,
    far_rev_sig: u64,
    valid_from: u64,
    valid_until: u64,
    base_valid_until: u64,
    running_base: usize,
    needs_base: usize,
    under_base: usize,
    folded: bool,
    listed_total: usize,
    was_quiet: bool,
    was_made_quiet: bool,
    value: Value,
}

/// Per-project signature of only the remote peer(s) and remote project ID(s) referenced by `p.ids`.
/// Returns `Some(0)` for local-only projects (zero invalidation on peer updates).
/// Returns `None` if any peer referenced by `p.ids` has an active snooze (disabling caching for that project only).
#[inline]
fn project_far_rev_sig(p: &MergedProject, far: &[(String, &State)], far_snooze: &[bool]) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    if !p.ids.iter().any(|(m, _)| !m.is_empty()) {
        return Some(0);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (machine, rpid) in p.ids.iter() {
        if machine.is_empty() {
            continue;
        }
        if let Some((far_idx, (_, fs))) = far.iter().enumerate().find(|(_, (m, _))| m == machine) {
            if far_snooze.get(far_idx).copied().unwrap_or(false) {
                return None;
            }
            1u8.hash(&mut h);
            far_idx.hash(&mut h);
            (*fs as *const State as usize).hash(&mut h);
            fs.state_id.0.hash(&mut h);
            fs.proj_sidebar_rev(rpid).hash(&mut h);
            fs.proj_sidebar_global_rev.hash(&mut h);
        } else {
            0u8.hash(&mut h);
            machine.hash(&mut h);
            rpid.hash(&mut h);
        }
    }
    Some(h.finish())
}

/// Like `project_far_rev_sig`, reading remote peers from `states.iter().skip(1)` (`(&State, &str)`).
#[inline]
fn project_far_rev_sig_states(p: &MergedProject, states: &[(&State, &str)], states_snooze: &[bool]) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    if !p.ids.iter().any(|(m, _)| !m.is_empty()) {
        return Some(0);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (machine, rpid) in p.ids.iter() {
        if machine.is_empty() {
            continue;
        }
        if let Some((s_idx, (fs, _))) = states.iter().enumerate().skip(1).find(|(_, (_, m))| *m == machine.as_str()) {
            if states_snooze.get(s_idx).copied().unwrap_or(false) {
                return None;
            }
            1u8.hash(&mut h);
            s_idx.hash(&mut h);
            (*fs as *const State as usize).hash(&mut h);
            fs.state_id.0.hash(&mut h);
            fs.proj_sidebar_rev(rpid).hash(&mut h);
            fs.proj_sidebar_global_rev.hash(&mut h);
        } else {
            0u8.hash(&mut h);
            machine.hash(&mut h);
            rpid.hash(&mut h);
        }
    }
    Some(h.finish())
}

#[inline]
fn machines_and_ids_sig(p: &MergedProject) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.ids.len().hash(&mut h);
    for (m, id) in p.ids.iter() {
        m.hash(&mut h);
        id.hash(&mut h);
    }
    p.machines.len().hash(&mut h);
    for m in p.machines.iter() {
        m["name"].as_str().unwrap_or("").hash(&mut h);
        m["short"].as_str().unwrap_or("").hash(&mut h);
        m["dim"].as_bool().unwrap_or(false).hash(&mut h);
        m["color"].as_str().unwrap_or("").hash(&mut h);
    }
    h.finish()
}

const PROJ_ROW_CACHE_MAX: usize = 512;
const PROJ_ROW_CACHE_SCOPES: usize = 4;
const PROJ_ROW_CACHE_TOTAL_MAX: usize = 1024;
const PROJ_SECTION_CACHE_MAX: usize = 64;

static NEXT_PROJ_ROW_VER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[inline]
fn next_proj_row_ver() -> u64 {
    NEXT_PROJ_ROW_VER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

#[derive(Clone, PartialEq, Eq)]
struct ProjSectionHeaderKey {
    title: String,
    count: usize,
    open_flag: bool,
    held_selected: String,
    extra_kind: u8,
    extra_keys: Vec<String>,
    extra_names: String,
}

struct CachedProjSection {
    header: ProjSectionHeaderKey,
    row_keys: Vec<(u64, bool)>,
    value: std::sync::Arc<Value>,
}

struct ProjRowCacheScope {
    key: ProjRowScopeKey,
    rows: crate::state::FastMap<String, CachedProjRow>,
    sections: crate::state::FastMap<String, CachedProjSection>,
}

#[cfg(test)]
fn proj_row_cache() -> &'static std::sync::Mutex<Vec<ProjRowCacheScope>> {
    thread_local!(static CACHE: &'static std::sync::Mutex<Vec<ProjRowCacheScope>> = Box::leak(Box::default())); // each test has its own: see `other_tests_draw`
    CACHE.with(|c| *c)
}
#[cfg(not(test))]
fn proj_row_cache() -> &'static std::sync::Mutex<Vec<ProjRowCacheScope>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<ProjRowCacheScope>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// Release the hot `ProjRowCache` tier (called by `crate::retained::release_buffers()` / `trim_when_idle()`).
#[cfg(any(all(target_os = "linux", target_env = "gnu"), test))]
pub(crate) fn release_hot_proj_row_cache() {
    let old = {
        let mut g = proj_row_cache().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *g)
    };
    drop(old);
    let old_ended = {
        let mut g = ended_swarm_index_cache().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *g)
    };
    drop(old_ended);
    let old_pages = {
        let mut g = project_page_cache().lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *g)
    };
    drop(old_pages);
}

/// Cached base project page returned by `build_and_jump_cached_with_page*_shared`.
/// `base_id` stays identical across hits so `screen.rs` hits `hydrated_ppage` and `delta.rs` skips `projectPage` in O(1).
pub struct CachedPageOut {
    pub base_id: u64,
    pub value: std::sync::Arc<Value>,
    pub valid_until: u64,
}

/// Reserved non-zero ID namespace for `PROJECT_PAGE_CACHE` (disjoint from `screen.rs`'s `NEXT_CACHE_ID`).
const PAGE_CACHE_ID_START: u64 = 1 << 62;
const NULL_PAGE_CACHE_ID: u64 = PAGE_CACHE_ID_START;
static NEXT_PAGE_CACHE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(PAGE_CACHE_ID_START + 1);

#[inline]
fn next_page_cache_id() -> u64 {
    NEXT_PAGE_CACHE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn null_page_arc() -> std::sync::Arc<Value> {
    static NULL_ARC: std::sync::OnceLock<std::sync::Arc<Value>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(NULL_ARC.get_or_init(|| std::sync::Arc::new(Value::Null)))
}

const PROJECT_PAGE_CACHE_CAP: usize = 16;

#[derive(Clone, PartialEq, Eq)]
struct ProjectPageFastKey {
    st_ptr: usize,
    state_id: u64,
    proj_sidebar_global_rev: u64,
    project_key: String,
    proj_rev: u64,
    last_activity: u64,
    thread_count: usize,
    far_rev_sig: u64,
    machines_sig: u64,
    proj_meta_sig: u64,
    pinned_at: u64,
    archived_at: u64,
    folder_gone: bool,
    done_open: bool,
    older_open: bool,
    hub: String,
    skip_usage: bool,
    usage_global_rev: u64,
    usage_proj_rev: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct ProjectPageLateKey {
    sw_sig: (u64, u64),
    ended_swarms_sig: u64,
    wait_sig: u64,
    groups_sig: u64,
}

struct CachedProjectPage {
    fast: ProjectPageFastKey,
    late: ProjectPageLateKey,
    base_id: u64,
    valid_from: u64,
    valid_until: u64,
    value: std::sync::Arc<Value>,
}

fn project_page_cache() -> &'static std::sync::Mutex<Vec<std::sync::Arc<CachedProjectPage>>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<std::sync::Arc<CachedProjectPage>>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

#[inline]
fn proj_meta_sig(p: &MergedProject) -> u64 {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    hash_str_pair(&mut h1, &mut h2, p.name.as_ref());
    hash_str_pair(&mut h1, &mut h2, p.origin.as_ref());
    hash_str_pair(&mut h1, &mut h2, p.folder.as_ref());
    hash_str_pair(&mut h1, &mut h2, p.here.as_deref().unwrap_or(""));
    hash_str_pair(&mut h1, &mut h2, p.icon);
    hash_str_pair(&mut h1, &mut h2, p.color.as_ref());
    hash_str_pair(&mut h1, &mut h2, p.css);
    h1 ^ h2.rotate_left(17)
}

fn project_page_fast_key(
    st: &State,
    far: &[(String, &State)],
    far_snooze: &[bool],
    p: &MergedProject,
    has_remote_projects: bool,
    thread_count: usize,
    done_open: bool,
    c: &Ctx,
    skip_usage: bool,
) -> Option<ProjectPageFastKey> {
    if p.key.is_empty() {
        return None;
    }
    let local_only = facts_local_only(p, has_remote_projects);
    if !local_only && far.is_empty() {
        return None;
    }
    let far_rev_sig = if local_only {
        0
    } else {
        project_far_rev_sig(p, far, far_snooze)?
    };
    let proj_rev = p.here.as_deref().map_or(0, |pid| st.proj_sidebar_rev(pid));
    let (usage_global_rev, usage_proj_rev) = if skip_usage {
        (0, 0)
    } else {
        (st.usage_global_rev, p.here.as_deref().map_or(0, |pid| st.usage_proj_rev(pid)))
    };
    Some(ProjectPageFastKey {
        st_ptr: st as *const State as usize,
        state_id: st.state_id.0,
        proj_sidebar_global_rev: st.proj_sidebar_global_rev,
        project_key: p.key.as_ref().to_string(),
        proj_rev,
        last_activity: p.last_activity,
        thread_count,
        far_rev_sig,
        machines_sig: if local_only { 0 } else { machines_and_ids_sig(p) },
        proj_meta_sig: proj_meta_sig(p),
        pinned_at: st.pebble.sidebar_pin(&p.key),
        archived_at: st.pebble.sidebar_archived(&p.key),
        folder_gone: !folder_gone(p).is_empty(),
        done_open,
        older_open: c.open.contains("page-older"),
        hub: c.hub.to_string(),
        skip_usage,
        usage_global_rev,
        usage_proj_rev,
    })
}

fn page_swarm_refs_sig(sw: &[SwarmRef<'_>]) -> Option<(u64, u64)> {
    let (mut h1, mut h2) = swarm_refs_sig(sw)?;
    if sw.is_empty() {
        return Some((h1, h2));
    }
    for x in sw {
        for tid in &x.nav.threads {
            if let Some(t) = x.s.threads.get(tid.as_str()) {
                let turn_tag: u64 = match t.turn {
                    Turn::Idle => 0,
                    Turn::Running => 1,
                    Turn::Completed => 2,
                    Turn::Interrupted => 3,
                    Turn::Failed => 4,
                };
                hash_u64_pair(&mut h1, &mut h2, turn_tag);
                hash_u64_pair(&mut h1, &mut h2, u64::from(t.pinned));
                hash_u64_pair(&mut h1, &mut h2, u64::from(t.archived));
                hash_u64_pair(&mut h1, &mut h2, t.pending as u64);
                hash_u64_pair(&mut h1, &mut h2, t.pebble_bits as u64);
            }
        }
    }
    Some((h1, h2))
}

fn project_page_late_key(
    st: &State,
    p: &MergedProject,
    live_swarms: &[SwarmRef<'_>],
    swarm_cache: &SwarmCache<'_>,
    all: &Groups,
    groups_list: &[(String, String)],
    lookups: &SidebarLookups<'_>,
    wait: Option<&Wait>,
    done_keep: usize,
) -> Option<ProjectPageLateKey> {
    let sw_sig = rooms_sig(page_swarm_refs_sig(live_swarms)?, &swarm_cache.rooms_of(p));
    let ended_swarms_sig = swarm_cache.ended_swarms_sig(p, done_keep);
    let wait_sig = match wait {
        None => 0,
        Some(w) => {
            let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
            let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
            hash_str_pair(&mut h1, &mut h2, w.on);
            hash_u64_pair(&mut h1, &mut h2, w.since);
            hash_u64_pair(&mut h1, &mut h2, w.until);
            (h1 ^ h2.rotate_left(17)) | 1
        }
    };
    let groups_sig = {
        let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
        let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
        hash_u64_pair(&mut h1, &mut h2, u64::from(lookups.groups_enabled));
        let gid = all.of_project_with(p, lookups);
        hash_str_pair(&mut h1, &mut h2, &gid);
        let gname = all.name(st, &gid);
        hash_str_pair(&mut h1, &mut h2, &gname);
        hash_u64_pair(&mut h1, &mut h2, groups_list.len() as u64);
        for (g, n) in groups_list {
            hash_str_pair(&mut h1, &mut h2, g);
            hash_str_pair(&mut h1, &mut h2, n);
        }
        h1 ^ h2.rotate_left(17)
    };
    Some(ProjectPageLateKey { sw_sig, ended_swarms_sig, wait_sig, groups_sig })
}

#[derive(Clone, PartialEq, Eq)]
struct ProjFactsScopeKey {
    st_ptr: usize,
    state_id: u64,
    proj_sidebar_global_rev: u64,
    every: bool,
}

#[derive(Clone)]
struct CachedJumpCand {
    activity: u64,
    id: Box<str>,
    label: Box<str>,
    word: &'static str,
    machine: Box<str>,
    off: bool,
}

#[derive(Clone)]
struct CachedRemoteThread {
    state_idx: Option<u16>,
    machine: String,
    status: String,
    title: String,
    activity: u64,
    pinned: bool,
    archived: bool,
    word: &'static str,
    show: bool,
    needs: bool,
    kid: bool,
    settled: bool,
}

#[derive(Clone)]
struct CachedProjFacts {
    proj_rev: u64,
    proj_join_rev: u64,
    last_activity: u64,
    thread_count: usize,
    machines_sig: u64,
    far_rev_sig: u64,
    far_valid_until: u64,
    has_needs: bool,
    has_running: bool,
    /// `has_shows_unsnoozed` excluding live swarm members (which are overlaid in O(|live_swarm|)).
    base_has_shows_unsnoozed: bool,
    special_count: usize,
    /// `running_count_unsnoozed` excluding live swarm members.
    base_running_count_unsnoozed: usize,
    needs_count_unsnoozed: usize,
    /// `max_activity` excluding live swarm members (and thread ID holding that max, for O(1) monotonic patch checks).
    base_max_activity: u64,
    base_max_tid: String,
    /// Total listed threads excluding live swarm members.
    base_listed_count: usize,
    threads_desc: bool,
    unarchived_count: usize,
    every_active_count: usize,
    every_done_count: usize,
    /// Thread IDs of special threads (`f.needs || f.show`), invariant to `p.threads` sort order.
    special_thread_ids: Vec<String>,
    /// Non-live-swarm, non-special threads with `running`/`monitoring`/`limit` word (usually empty).
    non_special_running_ids: Vec<String>,
    /// Thread IDs of threads with `PB_LIVE_SWARM_MEMBER`, invariant to `p.threads` sort order.
    live_swarm_thread_ids: Vec<String>,
    /// Thread IDs for `every` mode (`sidebar.attention = off`): pinned active, top-`PAGE` unpinned active, top-`PAGE` done.
    every_pinned_thread_ids: Vec<String>,
    every_unpinned_thread_ids: Vec<String>,
    every_done_thread_ids: Vec<String>,
    /// Pre-filtered, descending-sorted top-`JUMP_CACHE_CAP` non-special rank-3 jump candidates (excluding live swarm members).
    r3_jump_cands: Vec<std::sync::Arc<CachedJumpCand>>,
    /// True when `r3_jump_cands` contains every non-special, non-live-swarm listed thread of this project (no truncation).
    r3_jump_complete: bool,
    /// Pre-filtered, descending-sorted unread `Recently finished` candidates `(activity, thread_id)`.
    unread_recent_cands: Vec<(u64, String)>,
    /// Pre-filtered, descending-sorted read `done` `Recently finished` candidates `(activity, thread_id)`.
    done_recent_cands: Vec<(u64, String)>,
    /// Remote thread metadata for any remote threads referenced by `special`/`every`/`recent` lists (empty for local-only projects).
    remote_threads: crate::state::FastMap<String, CachedRemoteThread>,
    /// Timestamp `c.now` when `unread_recent_cands` / `done_recent_cands` were filtered so hits stay exact if time moves backwards.
    recent_built_at: u64,
    /// Cached `order_of(p)` result for this project (pure, time-independent).
    order_wait: Option<Wait>,
}

const PROJ_FACTS_CACHE_MAX: usize = 512;
const PROJ_FACTS_CACHE_SCOPES: usize = 4;

struct CachedProjFactsSlot {
    proj_rev: u64,
    facts: std::sync::Arc<CachedProjFacts>,
}

struct ProjFactsCacheScope {
    key: ProjFactsScopeKey,
    rows: crate::state::FastMap<String, CachedProjFactsSlot>,
}

#[cfg(test)]
fn proj_facts_cache() -> &'static std::sync::Mutex<Vec<ProjFactsCacheScope>> {
    thread_local!(static CACHE: &'static std::sync::Mutex<Vec<ProjFactsCacheScope>> = Box::leak(Box::default())); // each test has its own
    CACHE.with(|c| *c)
}
#[cfg(not(test))]
fn proj_facts_cache() -> &'static std::sync::Mutex<Vec<ProjFactsCacheScope>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<ProjFactsCacheScope>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Compact pre-materialized `jump` row produced on `state.read` so the 600 `serde_json::Map`
/// allocations can run off `state.read` inside `finish_deferred_pack`.
#[derive(PartialEq, Eq)]
pub struct JumpPending {
    hub: String,
    items: Vec<JumpItem>,
}

#[derive(PartialEq, Eq, Hash)]
enum JumpItem {
    Chat {
        label: Box<str>,
        word: &'static str,
        want: &'static str,
        id: Box<str>,
    },
    Project {
        label: Box<str>,
        place: Box<str>,
        key: Box<str>,
        pid: Box<str>,
    },
    Swarm {
        label: Box<str>,
        place: Box<str>,
        room: Box<str>,
        word: &'static str,
        status: &'static str,
        want: &'static str,
    },
    Thread {
        label: Box<str>,
        place: Box<str>,
        word: &'static str,
        want: &'static str,
        id: Box<str>,
        off: bool,
    },
}

pub enum JumpOut {
    Ready(Value),
    Pending(JumpPending),
}

/// Optional lazy-hydration source passed by `build_and_jump_cached_with_page_lazy` when
/// `CachedMerged::hydrate_lazy` deferred `p.threads` for unchanged local-only projects.
#[derive(Clone, Copy)]
pub struct LazySource<'a> {
    pub cm: &'a super::merged::CachedMerged,
    pub deferred: &'a [Option<usize>],
}

struct ThOwned<'a> {
    t: MergedThread<'a>,
    word: &'static str,
    show: bool,
    needs: bool,
    kid: bool,
    settled: bool,
}
impl<'a> ThOwned<'a> {
    #[inline]
    fn as_th(&self) -> Th<'_> {
        Th { t: &self.t, word: self.word, show: self.show, needs: self.needs, kid: self.kid, settled: self.settled }
    }
}

struct DeferredFacts<'a> {
    /// Per-project: `true` if Loop 1 was skipped via `ProjFactsCache` (`fb_ranges[pi]` is empty).
    deferred: Vec<bool>,
    /// Per-project: shared `CachedProjFacts` handle for deferred projects (zero-copy Arc hit).
    cached_facts: Vec<Option<std::sync::Arc<CachedProjFacts>>>,
    /// Per-project: materialized special threads (`f.needs || f.show`) for deferred projects.
    special_ths: Vec<Vec<ThOwned<'a>>>,
    /// Per-project: total listed thread count for deferred projects.
    listed_counts: Vec<usize>,
    /// Materialized selected thread `(pi, ThOwned)` when `c.selected` landed in a deferred project.
    selected_th: Option<(usize, ThOwned<'a>)>,
    /// Per-project: cached `order_of(p)` for deferred projects (`Some(w)` if deferred).
    order_waits: Vec<Option<Option<Wait>>>,
    /// Per-project: earliest `far_word` expiry timestamp (`u64::MAX` when no remote live threads).
    far_valid_untils: Vec<u64>,
    /// Optional lazy hydration source.
    lazy: Option<LazySource<'a>>,
    /// Remote peer states (when passed via `build_and_jump_cached_with_page_lazy_far`).
    far: &'a [(String, &'a State)],
    uber_local: Option<&'a str>,
    pre_local: StateFactsPre,
}

#[inline]
fn hydrate_cached_th_by_id<'a>(
    st: &'a State,
    far: &'a [(String, &'a State)],
    hit: &CachedProjFacts,
    tid: &str,
    uber_local: Option<&str>,
    pre_local: &StateFactsPre,
    kbuf: &mut String,
) -> Option<ThOwned<'a>> {
    if !hit.remote_threads.is_empty() {
        if let Some(rt) = hit.remote_threads.get(tid) {
            let src = rt.state_idx.and_then(|idx| far.get(idx as usize).map(|(_, s)| *s));
            let thread = src.and_then(|s| s.threads.get(tid));
            return Some(ThOwned {
                t: MergedThread {
                    machine: Cow::Owned(rt.machine.clone()),
                    id: Cow::Owned(tid.to_string()),
                    title: Cow::Owned(rt.title.clone()),
                    activity: rt.activity,
                    pinned: rt.pinned,
                    archived: rt.archived,
                    src,
                    thread,
                    status: Cow::Owned(rt.status.clone()),
                },
                word: rt.word,
                show: rt.show,
                needs: rt.needs,
                kid: rt.kid,
                settled: rt.settled,
            });
        }
    }
    hydrate_local_th_by_id(st, tid, uber_local, pre_local, kbuf)
}

#[inline]
fn hydrate_local_th_by_id<'a>(
    st: &'a State,
    tid: &str,
    uber_local: Option<&str>,
    pre_local: &StateFactsPre,
    kbuf: &mut String,
) -> Option<ThOwned<'a>> {
    let (k, t) = st.threads.get_key_value(tid)?;
    let mt = MergedThread {
        machine: Cow::Borrowed(""),
        id: Cow::Borrowed(k.as_str()),
        title: Cow::Borrowed(t.title.as_str()),
        activity: t.activity.max(t.created),
        pinned: t.pinned,
        archived: t.archived,
        src: Some(st),
        thread: Some(t),
        status: Cow::Borrowed(""),
    };
    let (word, show, needs, kid, settled) = {
        let f = facts_here_fast_pre(&mt, uber_local, Some(pre_local), kbuf);
        (f.word, f.show, f.needs, f.kid, f.settled)
    };
    Some(ThOwned { t: mt, word, show, needs, kid, settled })
}

/// Hydrate a single `CachedMergedThread` into a `ThOwned` (applying `far_word` and `hidden_at`
/// for remote threads) and verify `listed_pre`. Only called for the tiny fraction of threads
/// whose title matches the query.
fn hydrate_cached_merged_thread_for_query<'a>(
    st: &'a State,
    df: &DeferredFacts<'a>,
    p: &MergedProject<'a>,
    cm: &'a super::merged::CachedMerged,
    cp: &'a super::merged::CachedMergedProject,
    ct: &super::merged::CachedMergedThread,
    now: u64,
    kbuf: &mut String,
) -> Option<ThOwned<'a>> {
    let tid = cp.thread_id_of(ct);
    let mt = match ct.state_idx {
        Some(0) => {
            let (k, t) = st.threads.get_key_value(tid)?;
            MergedThread {
                machine: Cow::Borrowed(""),
                id: Cow::Borrowed(k.as_str()),
                title: Cow::Borrowed(t.title.as_str()),
                activity: t.activity.max(t.created),
                pinned: t.pinned,
                archived: t.archived,
                src: Some(st),
                thread: Some(t),
                status: Cow::Borrowed(""),
            }
        }
        Some(idx) => {
            let (m_name, rs) = df.far.get((idx - 1) as usize)?;
            let (k, t) = rs.threads.get_key_value(tid)?;
            MergedThread {
                machine: Cow::Borrowed(m_name.as_str()),
                id: Cow::Borrowed(k.as_str()),
                title: Cow::Borrowed(t.title.as_str()),
                activity: t.activity.max(t.created),
                pinned: t.pinned,
                archived: t.archived,
                src: Some(*rs),
                thread: Some(t),
                status: Cow::Borrowed(""),
            }
        }
        None => {
            let mach = cm.machines_table.get(ct.machine_idx as usize).map(String::as_str).unwrap_or("");
            let stat = cm.status_table.get(ct.status_idx as usize).map(String::as_str).unwrap_or("");
            MergedThread {
                machine: Cow::Borrowed(mach),
                id: Cow::Borrowed(tid),
                title: Cow::Borrowed(cp.offline_title_of(ct)),
                activity: ct.activity,
                pinned: ct.pinned,
                archived: ct.archived,
                src: None,
                thread: None,
                status: Cow::Borrowed(stat),
            }
        }
    };
    let (word, show, needs, kid, settled, listed_ok) = {
        let mut f = if mt.src.is_some_and(|s| std::ptr::eq(s, st)) {
            facts_here_fast_pre(&mt, df.uber_local, Some(&df.pre_local), kbuf)
        } else {
            facts_here(&mt)
        };
        if !mt.machine.is_empty() {
            let away = p.machines.iter().any(|m| m["name"].as_str() == Some(mt.machine.as_ref()) && m["dim"] == true);
            let hid = hidden_at(st, &mt.id) >= mt.activity.max(1);
            let w = if hid { "idle" } else { far_word(f.word, away, now.saturating_sub(mt.activity)) };
            if w != f.word {
                f.word = w;
                f.show = visible_word(w, mt.pinned);
                f.needs = false;
            }
        }
        let ok = if mt.src.is_some_and(|s| std::ptr::eq(s, st)) {
            listed_pre(&f, df.pre_local.has_pagehost)
        } else {
            listed(&f)
        };
        (f.word, f.show, f.needs, f.kid, f.settled, ok)
    };
    listed_ok.then_some(ThOwned { t: mt, word, show, needs, kid, settled })
}

/// Zero-allocation check whether any listed thread of a deferred project matches `q` via `word_hit`.
#[cfg(test)]
fn deferred_project_any_word_hit<'a>(
    st: &'a State,
    df: &DeferredFacts<'a>,
    pi: usize,
    p: &MergedProject<'a>,
    q: &str,
    now: u64,
) -> bool {
    let mut kbuf = String::with_capacity(48);
    if p.threads.is_empty() {
        if let Some(ls) = df.lazy {
            if let Some(cm_idx) = ls.deferred[pi] {
                let cp = &ls.cm.projects[cm_idx];
                for ct in &cp.threads {
                    let title: &str = match ct.state_idx {
                        Some(0) => match st.threads.get(cp.thread_id_of(ct)) {
                            Some(t) => t.title.as_str(),
                            None => continue,
                        },
                        Some(idx) => match df.far.get((idx - 1) as usize).and_then(|(_, rs)| rs.threads.get(cp.thread_id_of(ct))) {
                            Some(t) => t.title.as_str(),
                            None => continue,
                        },
                        None => cp.offline_title_of(ct),
                    };
                    if !crate::sidebar::word_hit(title, q) { continue }
                    if hydrate_cached_merged_thread_for_query(st, df, p, ls.cm, cp, ct, now, &mut kbuf).is_some() {
                        return true;
                    }
                }
                return false;
            }
        }
    }
    for mt in &p.threads {
        if !crate::sidebar::word_hit(mt.title.as_ref(), q) { continue }
        let f = facts(st, p, mt, now);
        if listed(&f) {
            return true;
        }
    }
    false
}

/// Return up to `limit` listed threads of a deferred project whose title matches `qm` (single pass,
/// reusable across both project filtering and row rendering without a second scan).
fn hydrate_deferred_query_matches_base<'a>(
    st: &'a State,
    df: &DeferredFacts<'a>,
    pi: usize,
    p: &MergedProject<'a>,
    qm: &crate::sidebar::QueryMatcher,
    now: u64,
    limit: usize,
) -> Vec<ThOwned<'a>> {
    let mut out: Vec<ThOwned<'a>> = Vec::with_capacity(limit.min(16));
    let mut kbuf = String::with_capacity(48);
    if p.threads.is_empty() {
        if let Some(ls) = df.lazy {
            if let Some(cm_idx) = ls.deferred[pi] {
                let cp = &ls.cm.projects[cm_idx];
                // A deferred project keeps its membership and peer order. Local
                // activity can still change, including live swarm turns that
                // don't advance the project revision (see CachedMerged::hydrate_lazy_all).
                let mut changed = cp.here.as_deref()
                    .and_then(|pid| st.proj_dirty_threads_since(pid, cp.proj_sidebar_rev))
                    .unwrap_or_default();
                for &i in &cp.live_swarm_indices {
                    let ct = &cp.threads[i as usize];
                    let id = cp.thread_id_of(ct);
                    if ct.state_idx == Some(0) && st.threads.get(id).is_some_and(|t| t.activity.max(t.created) != ct.activity) {
                        changed.push(id);
                    }
                }
                changed.sort_unstable();
                changed.dedup();
                // The first limit unchanged matches suffice even when a thread moved down.
                for ct in &cp.threads {
                    if out.len() >= limit { break }
                    if !changed.is_empty() && ct.state_idx == Some(0) && changed.binary_search(&cp.thread_id_of(ct)).is_ok() {
                        continue;
                    }
                    let title: &str = match ct.state_idx {
                        Some(0) => match st.threads.get(cp.thread_id_of(ct)) {
                            Some(t) => t.title.as_str(),
                            None => continue,
                        },
                        Some(idx) => match df.far.get((idx - 1) as usize).and_then(|(_, rs)| rs.threads.get(cp.thread_id_of(ct))) {
                            Some(t) => t.title.as_str(),
                            None => continue,
                        },
                        None => cp.offline_title_of(ct),
                    };
                    if !qm.matches(title) { continue }
                    if let Some(to) = hydrate_cached_merged_thread_for_query(st, df, p, ls.cm, cp, ct, now, &mut kbuf) {
                        out.push(to);
                    }
                }
                if !changed.is_empty() {
                    // Merge matches from anywhere in the saved order before applying the cutoff.
                    for id in changed {
                        let Some(t) = st.threads.get(id) else { continue };
                        if t.deleted || t.pebble_bits & crate::state::PB_RUN != 0 || crate::state::is_mail_run_id(id)
                            || !qm.matches(&t.title) { continue }
                        if let Some(to) = hydrate_local_th_by_id(st, id, df.uber_local, &df.pre_local, &mut kbuf) {
                            if listed_pre(&to.as_th(), df.pre_local.has_pagehost) { out.push(to); }
                        }
                    }
                    out.sort_unstable_by(|a, b| b.t.activity.cmp(&a.t.activity).then_with(|| a.t.id.cmp(&b.t.id)));
                    out.truncate(limit);
                }
            }
        }
    } else {
        for mt in &p.threads {
            if out.len() >= limit { break }
            if !qm.matches(mt.title.as_ref()) { continue }
            let f = facts(st, p, mt, now);
            if listed(&f) {
                let cloned_mt = MergedThread {
                    machine: match &mt.machine { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                    id: match &mt.id { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                    title: match &mt.title { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                    activity: mt.activity,
                    pinned: mt.pinned,
                    archived: mt.archived,
                    src: mt.src,
                    thread: mt.thread,
                    status: match &mt.status { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                };
                out.push(ThOwned { t: cloned_mt, word: f.word, show: f.show, needs: f.needs, kid: f.kid, settled: f.settled });
            }
        }
    }
    out
}

/// Appends `shown_parent(st, selected)` when `is_held` and `selected` is among `out` (for `nest_on_show`).
fn append_selected_parent_if_held<'a>(
    st: &'a State,
    df: &DeferredFacts<'a>,
    out: &mut Vec<ThOwned<'a>>,
    is_held: bool,
    selected: &str,
) {
    if is_held && !selected.is_empty() && out.iter().any(|x| x.t.id.as_ref() == selected) {
        let par = crate::sidebar::shown_parent(st, selected);
        if !par.is_empty() && !out.iter().any(|x| x.t.id.as_ref() == par) {
            let mut kbuf = String::with_capacity(48);
            if let Some(to) = hydrate_local_th_by_id(st, par, df.uber_local, &df.pre_local, &mut kbuf) {
                if listed_pre(&to.as_th(), df.pre_local.has_pagehost) {
                    out.push(to);
                }
            }
        }
    }
}

/// Hydrate only the listed threads of a deferred project whose title matches `q` via `word_hit`
/// (capped at `limit`, plus `shown_parent(st, selected)` when `is_held` for `nest_on_show`).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn hydrate_deferred_query_matches<'a>(
    st: &'a State,
    df: &DeferredFacts<'a>,
    pi: usize,
    p: &MergedProject<'a>,
    q: &str,
    now: u64,
    limit: usize,
    is_held: bool,
    selected: &str,
) -> Vec<ThOwned<'a>> {
    let qm = crate::sidebar::QueryMatcher::new(q);
    let mut out = hydrate_deferred_query_matches_base(st, df, pi, p, &qm, now, limit);
    append_selected_parent_if_held(st, df, &mut out, is_held, selected);
    out
}

fn build_local_project_facts<'a>(
    threads: &'a [MergedThread<'a>],
    uber_local: Option<&str>,
    pre_local: &StateFactsPre,
    every_mode: bool,
    selected: &str,
) -> (Vec<Th<'a>>, ProjFlags) {
    let mut ths: Vec<Th<'a>> = Vec::with_capacity(threads.len());
    let mut pf = ProjFlags::default();
    let mut prev_act = u64::MAX;
    let has_pagehost = pre_local.has_pagehost;
    let has_sel = !selected.is_empty();
    let mut kbuf = String::with_capacity(48);
    for t in threads {
        if !t.archived { pf.unarchived_count += 1; }
        let unhid = facts_here_fast_pre(t, uber_local, Some(pre_local), &mut kbuf);
        if listed_pre(&unhid, has_pagehost) {
            let idx = ths.len() as u32;
            if unhid.needs || unhid.show || matches!(unhid.word, "running" | "monitoring" | "limit") {
                if unhid.needs { pf.has_needs = true; pf.needs_count_unsnoozed += 1; }
                if matches!(unhid.word, "running" | "monitoring" | "limit")
                    || (unhid.word == "needs" && unhid.t.thread.or_else(|| unhid.t.src.and_then(|s| s.threads.get(unhid.t.id.as_ref()))).map_or(false, |x| x.turn == Turn::Running))
                {
                    pf.running_count_unsnoozed += 1;
                }
                if !unhid.needs && unhid.show && !unhid.kid && live(unhid.word) { pf.has_running = true; }
                if (unhid.show && !unhid.kid) || unhid.needs || matches!(unhid.word, "running" | "monitoring" | "limit") { pf.has_shows_unsnoozed = true; }
                if unhid.needs || unhid.show {
                    pf.special_count += 1;
                    pf.special_indices.push(idx);
                }
            }
            if every_mode && !unhid.kid && !unhid.t.archived {
                if is_done_fold(&unhid) {
                    pf.every_done_count += 1;
                    if pf.every_done_indices.len() < PAGE {
                        pf.every_done_indices.push(idx);
                    }
                } else {
                    pf.every_active_count += 1;
                    if unhid.t.pinned {
                        pf.every_pinned_active.push(idx);
                    } else if pf.every_unpinned_active.len() < PAGE {
                        pf.every_unpinned_active.push(idx);
                    }
                }
            }
            if has_sel && pf.selected_idx.is_none() && unhid.t.id == selected {
                pf.selected_idx = Some(idx);
            }
            let act = unhid.t.activity;
            if act > pf.max_activity { pf.max_activity = act; }
            if act > prev_act { pf.threads_desc = false; }
            prev_act = act;
            ths.push(unhid);
        }
    }
    (ths, pf)
}

#[cfg(test)]
std::thread_local! {
    static PROJ_ROW_CACHE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn proj_row_cache_disabled() -> bool {
    PROJ_ROW_CACHE_DISABLED.with(|c| c.get())
}

#[cfg(test)]
static PROJ_ROW_SWARM_PATCH_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
pub(crate) fn proj_row_swarm_patch_hits() -> u64 {
    PROJ_ROW_SWARM_PATCH_HITS.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
static PROJ_SECTION_CACHE_HITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
pub(crate) fn proj_section_cache_hits() -> u64 {
    PROJ_SECTION_CACHE_HITS.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn set_proj_row_cache_disabled(disabled: bool) {
    PROJ_ROW_CACHE_DISABLED.with(|c| c.set(disabled));
}

#[derive(Clone, PartialEq, Eq)]
struct GroupsCacheKey {
    st_ptr: usize,
    state_id: u64,
    proj_sidebar_global_rev: u64,
    groups_enabled: bool,
    rows_sig: u64,
}

const GROUPS_CACHE_CAP: usize = 4;

struct GroupsCacheEntry {
    key: GroupsCacheKey,
    groups: std::sync::Arc<Groups>,
    list: std::sync::Arc<Vec<(String, String)>>,
}

fn groups_cache() -> &'static std::sync::Mutex<Vec<GroupsCacheEntry>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<GroupsCacheEntry>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn groups_rows_sig(rows: &[MergedProject]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rows.len().hash(&mut h);
    for p in rows {
        p.key.as_ref().hash(&mut h);
        p.origin.as_ref().hash(&mut h);
        p.folder.as_ref().hash(&mut h);
    }
    h.finish()
}

fn groups_cached(
    st: &State,
    rows: &[MergedProject],
    lookups: &SidebarLookups<'_>,
) -> (std::sync::Arc<Groups>, std::sync::Arc<Vec<(String, String)>>) {
    if !lookups.groups_enabled && lookups.group_of_is_empty() {
        static EMPTY_G: std::sync::OnceLock<std::sync::Arc<Groups>> = std::sync::OnceLock::new();
        static EMPTY_L: std::sync::OnceLock<std::sync::Arc<Vec<(String, String)>>> = std::sync::OnceLock::new();
        let g = EMPTY_G.get_or_init(|| std::sync::Arc::new(Groups {
            canon: HashMap::new(),
            names: HashMap::new(),
            members: HashMap::new(),
        }));
        let l = EMPTY_L.get_or_init(|| std::sync::Arc::new(Vec::new()));
        return (std::sync::Arc::clone(g), std::sync::Arc::clone(l));
    }
    let key = GroupsCacheKey {
        st_ptr: st as *const State as usize,
        state_id: st.state_id.0,
        proj_sidebar_global_rev: st.proj_sidebar_global_rev,
        groups_enabled: lookups.groups_enabled,
        rows_sig: groups_rows_sig(rows),
    };
    if let Ok(mut g) = groups_cache().lock() {
        if let Some(pos) = g.iter().position(|e| e.key == key) {
            let last = g.len() - 1;
            if pos != last {
                let e = g.remove(pos);
                g.push(e);
            }
            let e = g.last().unwrap();
            return (std::sync::Arc::clone(&e.groups), std::sync::Arc::clone(&e.list));
        }
    }
    let built = std::sync::Arc::new(Groups::of_with(st, rows, lookups));
    let list = std::sync::Arc::new(built.list());
    if let Ok(mut g) = groups_cache().lock() {
        if let Some(stale) = g.iter().position(|e| e.key.st_ptr == key.st_ptr && e.key.state_id == key.state_id) {
            g.remove(stale);
        }
        while g.len() >= GROUPS_CACHE_CAP {
            g.remove(0);
        }
        g.push(GroupsCacheEntry {
            key,
            groups: std::sync::Arc::clone(&built),
            list: std::sync::Arc::clone(&list),
        });
    }
    (built, list)
}

#[cfg(test)]
pub(crate) fn clear_proj_row_cache() {
    if let Ok(mut g) = proj_row_cache().lock() {
        g.clear();
    }
    if let Ok(mut g) = proj_facts_cache().lock() {
        g.clear();
    }
    if let Ok(mut g) = project_page_cache().lock() {
        g.clear();
    }
    if let Ok(mut g) = groups_cache().lock() {
        g.clear();
    }
}

#[cfg(test)]
pub(crate) fn proj_row_cache_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn hash_u64_pair(h1: &mut u64, h2: &mut u64, v: u64) {
    *h1 ^= v;
    *h1 = h1.wrapping_mul(0x1000_0000_01b3);
    *h2 = (*h2 ^ v).rotate_left(13).wrapping_mul(0x9e37_79b9_7f4a_7c15);
}

#[inline]
fn hash_str_pair(h1: &mut u64, h2: &mut u64, s: &str) {
    hash_u64_pair(h1, h2, s.len() as u64);
    for chunk in s.as_bytes().chunks(8) {
        let mut buf = [0u8; 8];
        buf[..chunk.len()].copy_from_slice(chunk);
        hash_u64_pair(h1, h2, u64::from_le_bytes(buf));
    }
}

fn swarm_refs_sig(sw: &[SwarmRef<'_>]) -> Option<(u64, u64)> {
    if sw.is_empty() {
        return Some((0, 0));
    }
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mut kbuf = String::with_capacity(32);
    hash_u64_pair(&mut h1, &mut h2, sw.len() as u64);
    for x in sw {
        if x.check_home || x.nav.threads.iter().any(|t| t.contains('~')) {
            return None;
        }
        hash_str_pair(&mut h1, &mut h2, x.room);
        hash_str_pair(&mut h1, &mut h2, x.machine);
        hash_str_pair(&mut h1, &mut h2, x.word());
        hash_u64_pair(&mut h1, &mut h2, u64::from(x.settled()));
        hash_u64_pair(&mut h1, &mut h2, x.activity());
        hash_u64_pair(&mut h1, &mut h2, x.l.working as u64);
        hash_u64_pair(&mut h1, &mut h2, u64::from(x.l.monitoring));
        hash_u64_pair(&mut h1, &mut h2, u64::from(x.l.asking));
        hash_str_pair(&mut h1, &mut h2, &x.l.title);
        hash_str_pair(&mut h1, &mut h2, &x.nav.name);
        hash_str_pair(&mut h1, &mut h2, &x.nav.state);
        hash_u64_pair(&mut h1, &mut h2, x.nav.last);
        hash_u64_pair(&mut h1, &mut h2, x.nav.threads.len() as u64);
        if let Some(n) = &x.l.need {
            hash_str_pair(&mut h1, &mut h2, n.why);
            hash_str_pair(&mut h1, &mut h2, &n.line);
        } else {
            hash_u64_pair(&mut h1, &mut h2, 0xff);
        }
        // Hash raw member inputs read by `home::swarm_detail` without allocating strings or sorting.
        for tid in &x.nav.threads {
            hash_str_pair(&mut h1, &mut h2, tid);
            if let Some(t) = x.s.threads.get(tid.as_str()) {
                let running = t.turn == Turn::Running;
                hash_u64_pair(&mut h1, &mut h2, u64::from(running));
                hash_u64_pair(&mut h1, &mut h2, t.activity);
                hash_str_pair(&mut h1, &mut h2, &t.title);
                if let Some(sum) = x.s.ext.sum.get(tid.as_str()) {
                    hash_str_pair(&mut h1, &mut h2, &sum.reply_line);
                    hash_str_pair(&mut h1, &mut h2, &sum.last_reply);
                } else {
                    hash_u64_pair(&mut h1, &mut h2, 0xee);
                }
                if let Some(s) = x.s.pebble.summary(tid.as_str()) {
                    hash_str_pair(&mut h1, &mut h2, s);
                } else {
                    hash_u64_pair(&mut h1, &mut h2, 0xed);
                }
                if running {
                    kbuf.clear();
                    kbuf.push_str("todos.");
                    kbuf.push_str(tid);
                    if let Some(td) = x.s.settings.get(kbuf.as_str()) {
                        hash_str_pair(&mut h1, &mut h2, td);
                    } else {
                        hash_u64_pair(&mut h1, &mut h2, 0xec);
                    }
                }
            } else {
                hash_u64_pair(&mut h1, &mut h2, 0xfe);
            }
        }
    }
    Some((h1, h2))
}

/// Combined `build` + `jump` + `move_targets` sharing `facts_here`, `SwarmCache`, `swarms_by_proj`, and `Groups::of`.
/// Skips recomputing `jump` and/or `groups_to` when supplied from cache.
pub fn build_and_jump_cached_with_groups(
    st: &State,
    rows: &[MergedProject],
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
) -> (Value, Value, Value) {
    let (s, j, g, _) = build_and_jump_cached_with_chats(st, rows, bub, c, cached_jump, cached_groups_to, None);
    (s, j, g)
}

/// Like `build_and_jump_cached_with_groups`, plus optional cached Quick Chats section (`Some(Value::Null)`
/// means "known empty", `Some(obj)` means the cached section object, `None` means compute and return it).
pub fn build_and_jump_cached_with_chats(
    st: &State,
    rows: &[MergedProject],
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<Value>,
) -> (Value, Value, Value, Option<Value>) {
    let (s, j, g, ch, _) = build_and_jump_cached_with_page(st, rows, bub, c, cached_jump, cached_groups_to, cached_chats, None);
    (s, j, g, ch)
}

fn finalize_section(mut x: Value, c: &Ctx) -> Value {
    let id = text_of(&x, "id").to_string();
    let t = tab_of(&id);
    if !t.is_empty() { x["tab"] = json!(t); }
    if SHUTS.contains(&id.as_str()) { x = shuttable(x, c); }
    let g = section_glyph(&id);
    if !g.is_empty() { x["glyph"] = json!(g); }
    x
}

#[inline]
fn sections_arcs_to_value(arcs: Vec<std::sync::Arc<Value>>) -> Value {
    Value::Array(arcs.into_iter().map(std::sync::Arc::unwrap_or_clone).collect())
}

#[inline]
fn chats_opt_to_arc(cached_chats: Option<Value>, c: &Ctx) -> Option<std::sync::Arc<Value>> {
    cached_chats.map(|v| {
        if v.is_object() && v.get("tab").is_none() {
            std::sync::Arc::new(finalize_section(v, c))
        } else {
            std::sync::Arc::new(v)
        }
    })
}

/// Like `build_and_jump_cached_with_chats`, plus an optional project page request `Some((project_key, done_open))`
/// built in the same pass reusing `facts_build`, `SwarmCache`, `swarms_by_proj`, `Groups`, and `SidebarLookups`.
#[allow(clippy::too_many_arguments)]
pub fn build_and_jump_cached_with_page(
    st: &State,
    rows: &[MergedProject],
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<Value>,
    page_req: Option<(&str, bool)>,
) -> (Value, Value, Value, Option<Value>, Option<Value>) {
    let look = look_up_facts(st, &[], rows, None, c, page_req, false);
    let (s, j, g, ch, pg) = build_and_jump_cached_with_page_inner(st, &[], rows, bub, c, cached_jump, cached_groups_to, chats_opt_to_arc(cached_chats, c), page_req, false, false, None, look);
    let jv = match j { JumpOut::Ready(v) => v, JumpOut::Pending(p) => p.into_value() };
    (sections_arcs_to_value(s), jv, g, ch.map(std::sync::Arc::unwrap_or_clone), pg.map(|p| (*p.value).clone()))
}

#[allow(clippy::too_many_arguments)]
pub fn build_and_jump_cached_with_page_deferred_far_arcs<'a>(
    st: &'a State,
    far: &'a [(String, &'a State)],
    rows: &'a [MergedProject<'a>],
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<std::sync::Arc<Value>>,
    page_req: Option<(&str, bool)>,
    defer_jump: bool,
) -> (Vec<std::sync::Arc<Value>>, JumpOut, Value, Option<std::sync::Arc<Value>>, Option<CachedPageOut>) {
    let look = look_up_facts(st, far, rows, None, c, page_req, true);
    build_and_jump_cached_with_page_inner(st, far, rows, bub, c, cached_jump, cached_groups_to, cached_chats, page_req, true, defer_jump, None, look)
}

/// What one build found in `proj_facts_cache`. The cache is looked into once per build and the hits are copied out: a project whose threads were
/// left out because of a hit is drawn from that hit, whatever another build does to the cache meanwhile.
struct FactsLook<'a> {
    /// This build may use the cache and store into it.
    eligible: bool,
    key: ProjFactsScopeKey,
    /// Local projects that currently have at least one active snoozed thread (`until > c.now`).
    /// Only these projects skip `ProjFactsCache` / `ProjRowCache`; all other projects stay cached.
    local_snoozed_projs: crate::state::FastSet<&'a str>,
    /// Per-peer active snooze flags (parallel to `far`).
    far_snooze: Vec<bool>,
    /// Per project of `rows`.
    hits: Vec<Option<std::sync::Arc<CachedProjFacts>>>,
    /// Optional `PROJECT_PAGE_CACHE` candidate matching the fast key for `page_req`.
    page_cand: Option<(usize, std::sync::Arc<CachedProjectPage>)>,
    /// Computed `ProjectPageFastKey` for `page_req` when eligible (reused for storing on miss).
    page_fast_key: Option<(usize, ProjectPageFastKey)>,
}

/// Facts are kept only for a project that is on this machine alone (`has_remote_projects`: some project of the list is on another one too).
#[inline]
fn facts_local_only(p: &MergedProject, has_remote_projects: bool) -> bool {
    !has_remote_projects || (p.ids.len() == 1 && p.here.is_some())
}

fn any_remote_project(rows: &[MergedProject]) -> bool {
    rows.iter().any(|p| p.ids.iter().any(|(m, _)| !m.is_empty()))
}

/// Incrementally patch an existing `CachedProjFacts` when only tracked single-thread local mutations
/// occurred since `entry.proj_rev` (e.g. `TurnChanged`, `MessagePosted`, `summary.*`, `todos.*`, `AskOpened`,
/// `AskClosed`, `ThreadSettled`, `autosettle.*` in a 5,000-thread hot project). Returns `None` on any
/// opaque/structural/edge case so callers fall back seamlessly to full hydrate + Loop 1.
#[allow(clippy::too_many_arguments)]
fn try_patch_proj_facts(
    entry: &std::sync::Arc<CachedProjFacts>,
    entry_proj_rev: u64,
    st: &State,
    far: &[(String, &State)],
    p: &MergedProject,
    pid: &str,
    proj_rev: u64,
    tcount: usize,
    msig: u64,
    far_rev_sig: u64,
    now: u64,
    every: bool,
) -> Option<std::sync::Arc<CachedProjFacts>> {
    if every
        || entry.proj_join_rev != st.proj_join_rev(pid)
        || entry.thread_count != tcount
        || entry.machines_sig != msig
        || entry.far_rev_sig != far_rev_sig
        || now < entry.recent_built_at
        || now >= entry.far_valid_until
    {
        return None;
    }
    let dirty = st.proj_dirty_threads_since(pid, entry_proj_rev)?;
    if dirty.is_empty() {
        return None;
    }
    const UNSAFE_BITS: u32 = crate::state::PB_PAGEHOST
        | crate::state::PB_ORDER_WAIT
        | crate::state::PB_LIVE_SWARM_MEMBER
        | crate::state::PB_SNOOZE
        | crate::state::PB_RUN;
    const UNSAFE_SWARM_BITS: u32 = UNSAFE_BITS & !crate::state::PB_LIVE_SWARM_MEMBER;
    let mut base_max_activity = entry.base_max_activity;
    let mut base_max_tid_opt: Option<String> = None;
    let mut non_swarm_dirty: Vec<&str> = Vec::new();
    for &tid in &dirty {
        if crate::state::is_mail_run_id(tid) {
            return None;
        }
        let th = st.threads.get(tid)?;
        if th.project != pid || th.deleted || th.archived {
            return None;
        }
        if entry.live_swarm_thread_ids.iter().any(|x| x == tid) {
            // Live swarm members are excluded from `base_*`, `special_thread_ids`,
            // `r3_jump_cands`, `unread_recent_cands`, and `done_recent_cands`, and overlaid
            // dynamically on every read in `build_and_jump_cached_with_page_inner`.
            if (th.pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER) == 0
                || (th.pebble_bits & UNSAFE_SWARM_BITS) != 0
            {
                return None;
            }
            continue;
        }
        if (th.pebble_bits & UNSAFE_BITS) != 0 {
            return None;
        }
        let act = th.activity.max(th.created);
        if tid == entry.base_max_tid.as_str() && act < entry.base_max_activity {
            return None;
        }
        if act > base_max_activity {
            base_max_activity = act;
            base_max_tid_opt = Some(tid.to_string());
        }
        non_swarm_dirty.push(tid);
    }
    if non_swarm_dirty.is_empty() {
        // Every dirty thread was an already-tracked live swarm member: reuse the `Arc<CachedProjFacts>`
        // directly with zero clones or re-hydration (caller updates the slot's `proj_rev`).
        return Some(std::sync::Arc::clone(entry));
    }
    let base_max_tid = base_max_tid_opt.unwrap_or_else(|| entry.base_max_tid.clone());
    let uber_local = st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
    let pre_local = StateFactsPre::of(st);
    let mut kbuf = String::with_capacity(48);
    let mut rkbuf = String::with_capacity(48);
    let has_unread = st.pebble.has_any_autosettle_unread() || far.iter().any(|(_, s)| s.pebble.has_any_autosettle_unread());
    let has_swarms_local = !st.swarm_of.is_empty();

    // Candidate union: all previously special / non-special-running threads + non-swarm dirty local threads.
    let mut cand_ids: Vec<&str> = Vec::with_capacity(
        entry.special_thread_ids.len() + entry.non_special_running_ids.len() + non_swarm_dirty.len(),
    );
    for id in &entry.special_thread_ids {
        let s = id.as_str();
        if !cand_ids.contains(&s) { cand_ids.push(s); }
    }
    for id in &entry.non_special_running_ids {
        let s = id.as_str();
        if !cand_ids.contains(&s) { cand_ids.push(s); }
    }
    for &id in &non_swarm_dirty {
        if !cand_ids.contains(&id) { cand_ids.push(id); }
    }

    let mut has_needs = false;
    let mut has_running = false;
    let mut base_has_shows_unsnoozed = false;
    let mut base_running_count_unsnoozed = 0usize;
    let mut needs_count_unsnoozed = 0usize;
    let mut special_pairs: Vec<(u64, String)> = Vec::with_capacity(cand_ids.len());
    let mut non_special_running_ids: Vec<String> = Vec::new();
    let mut r3_jump_cands = entry.r3_jump_cands.clone();
    let mut unread_recent_cands = entry.unread_recent_cands.clone();
    let mut done_recent_cands = entry.done_recent_cands.clone();

    let cmp_jc = |a: &(u64, &str), b: &(u64, &str)| b.0.cmp(&a.0).then_with(|| b.1.cmp(a.1));

    for cid in cand_ids {
        let is_remote = !entry.remote_threads.is_empty() && entry.remote_threads.contains_key(cid);
        let to = hydrate_cached_th_by_id(st, far, entry, cid, uber_local, &pre_local, &mut kbuf)?;
        let f = to.as_th();
        if !is_remote && !listed_pre(&f, pre_local.has_pagehost) {
            return None;
        }
        if f.needs {
            has_needs = true;
            needs_count_unsnoozed += 1;
        }
        let is_run = matches!(f.word, "running" | "monitoring" | "limit")
            || (f.word == "needs" && f.t.thread.or_else(|| f.t.src.and_then(|s| s.threads.get(cid))).map_or(false, |x| x.turn == Turn::Running));
        if is_run {
            base_running_count_unsnoozed += 1;
        }
        if !f.needs && f.show && !f.kid && live(f.word) {
            has_running = true;
        }
        if (f.show && !f.kid) || f.needs || matches!(f.word, "running" | "monitoring" | "limit") {
            base_has_shows_unsnoozed = true;
        }
        if f.needs || f.show {
            special_pairs.push((f.t.activity, cid.to_string()));
        } else if matches!(f.word, "running" | "monitoring" | "limit") {
            non_special_running_ids.push(cid.to_string());
        }

        // Only local threads in `cand_ids` can have changed since `entry` was built.
        if !is_remote {
            let prev_r3_act = r3_jump_cands.iter().find(|c| c.id.as_ref() == cid).map(|c| c.activity);
            if prev_r3_act.is_some() {
                r3_jump_cands.retain(|c| c.id.as_ref() != cid);
            }
            if !f.needs && !f.show {
                let act = f.t.activity;
                let label = if f.t.title.is_empty() { "New thread" } else { f.t.title.as_ref() };
                if !entry.r3_jump_complete && prev_r3_act.is_some_and(|pa| act < pa) {
                    return None;
                }
                let fits = entry.r3_jump_complete
                    || r3_jump_cands.len() < JUMP_CACHE_CAP
                    || r3_jump_cands.last().is_none_or(|last| cmp_jc(&(act, label), &(last.activity, last.label.as_ref())) != std::cmp::Ordering::Greater);
                if fits {
                    let pos = r3_jump_cands.partition_point(|c| cmp_jc(&(c.activity, c.label.as_ref()), &(act, label)) == std::cmp::Ordering::Less);
                    // An equal jump key has no unique insertion point. Rebuild this project
                    // so a rename cannot move a thread ahead of its peers in Ctrl+K.
                    if r3_jump_cands.get(pos).is_some_and(|c| c.activity == act && c.label.as_ref() == label) {
                        return None;
                    }
                    r3_jump_cands.insert(pos, std::sync::Arc::new(CachedJumpCand {
                        activity: act,
                        id: cid.into(),
                        label: label.into(),
                        word: f.word,
                        machine: "".into(),
                        off: false,
                    }));
                    if r3_jump_cands.len() > JUMP_CACHE_CAP {
                        r3_jump_cands.truncate(JUMP_CACHE_CAP);
                    }
                }
            }
            unread_recent_cands.retain(|(_, id)| id != cid);
            done_recent_cands.retain(|(_, id)| id != cid);
            if !f.t.archived {
                let age = now.saturating_sub(f.t.activity);
                if age <= UNREAD_KEEP || age <= super::home::RECENT {
                    let is_sw_member = f.t.thread.map_or_else(
                        || has_swarms_local && st.swarm_of.contains_key(cid),
                        |th| (th.pebble_bits & crate::state::PB_SWARM_MEMBER) != 0,
                    );
                    if !is_sw_member {
                        if has_unread && age <= UNREAD_KEEP && unread_fast(&f, uber_local, &mut rkbuf) {
                            let pos = unread_recent_cands.partition_point(|(a, _)| *a > f.t.activity);
                            unread_recent_cands.insert(pos, (f.t.activity, cid.to_string()));
                        } else if !f.kid && f.word == "done" && age <= super::home::RECENT {
                            let pos = done_recent_cands.partition_point(|(a, _)| *a > f.t.activity);
                            done_recent_cands.insert(pos, (f.t.activity, cid.to_string()));
                        }
                    }
                }
            }
        }
    }

    if !entry.r3_jump_complete && r3_jump_cands.len() < JUMP {
        return None;
    }

    special_pairs.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let special_thread_ids: Vec<String> = special_pairs.into_iter().map(|(_, id)| id).collect();
    let special_count = special_thread_ids.len();
    let last_activity = if entry.live_swarm_thread_ids.is_empty() {
        p.last_activity
    } else {
        base_max_activity
    };
    Some(std::sync::Arc::new(CachedProjFacts {
        proj_rev,
        proj_join_rev: entry.proj_join_rev,
        last_activity,
        thread_count: entry.thread_count,
        machines_sig: entry.machines_sig,
        far_rev_sig: entry.far_rev_sig,
        far_valid_until: entry.far_valid_until,
        has_needs,
        has_running,
        base_has_shows_unsnoozed,
        special_count,
        base_running_count_unsnoozed,
        needs_count_unsnoozed,
        base_max_activity,
        base_max_tid,
        base_listed_count: entry.base_listed_count,
        threads_desc: entry.threads_desc,
        unarchived_count: entry.unarchived_count,
        every_active_count: 0,
        every_done_count: 0,
        special_thread_ids,
        non_special_running_ids,
        live_swarm_thread_ids: entry.live_swarm_thread_ids.clone(),
        every_pinned_thread_ids: Vec::new(),
        every_unpinned_thread_ids: Vec::new(),
        every_done_thread_ids: Vec::new(),
        r3_jump_cands,
        r3_jump_complete: entry.r3_jump_complete,
        unread_recent_cands,
        done_recent_cands,
        remote_threads: entry.remote_threads.clone(),
        recent_built_at: entry.recent_built_at,
        order_wait: entry.order_wait.clone(),
    }))
}

fn look_up_facts<'a>(
    st: &'a State,
    far: &[(String, &State)],
    rows: &[MergedProject],
    lazy: Option<LazySource>,
    c: &Ctx,
    page_req: Option<(&str, bool)>,
    skip_usage: bool,
) -> FactsLook<'a> {
    let mut local_snoozed_projs: crate::state::FastSet<&'a str> = Default::default();
    if !st.snooze_until.is_empty() {
        for (tid, &u) in &st.snooze_until {
            if u > c.now {
                if let Some(t) = st.threads.get(tid) {
                    local_snoozed_projs.insert(t.project.as_str());
                }
            }
        }
    }
    let far_snooze: Vec<bool> = far.iter()
        .map(|(_, s)| !s.snooze_until.is_empty() && s.snooze_until.values().any(|&u| u > c.now))
        .collect();
    #[cfg(test)]
    let eligible = !proj_row_cache_disabled();
    #[cfg(not(test))]
    let eligible = true;
    let key = ProjFactsScopeKey {
        st_ptr: st as *const State as usize,
        state_id: st.state_id.0,
        proj_sidebar_global_rev: st.proj_sidebar_global_rev,
        every: !attention_only(st),
    };
    let mut hits: Vec<Option<std::sync::Arc<CachedProjFacts>>> = vec![None; rows.len()];
    let mut page_cand: Option<(usize, std::sync::Arc<CachedProjectPage>)> = None;
    let mut page_fast_key: Option<(usize, ProjectPageFastKey)> = None;
    let page_key = page_req.map(|(k, _)| k);
    if eligible {
        let has_remote_projects = any_remote_project(rows);
        // Phase 1: check `PROJECT_PAGE_CACHE` for `page_req` before `ProjFactsCache`.
        // When `PROJECT_PAGE_CACHE` has a fast-key hit, `ProjFactsCache` may ALSO hit for `page_key`,
        // skipping `hydrate_project_threads` and Loop 1 for the viewed project's ~5k threads.
        if let Some((pk, done_open)) = page_req {
            if let Some(pi) = rows.iter().position(|p| p.key == pk) {
                let p = &rows[pi];
                let page_has_local_snooze = p.here.as_deref().is_some_and(|pid| local_snoozed_projs.contains(pid));
                let tcount = match lazy.and_then(|ls| ls.deferred[pi].map(|ci| ls.cm.projects[ci].threads.len())) {
                    Some(n) if p.threads.is_empty() => n,
                    _ => p.threads.len(),
                };
                if !page_has_local_snooze {
                if let Some(fkey) = project_page_fast_key(st, far, &far_snooze, p, has_remote_projects, tcount, done_open, c, skip_usage) {
                    if let Ok(mut pg) = project_page_cache().lock() {
                        if let Some(pos) = pg.iter().position(|e| {
                            e.fast == fkey && c.now >= e.valid_from && c.now < e.valid_until
                        }) {
                            let last = pg.len() - 1;
                            if pos != last {
                                let e = pg.remove(pos);
                                pg.push(e);
                            }
                            page_cand = Some((pi, std::sync::Arc::clone(pg.last().unwrap())));
                        }
                    }
                    page_fast_key = Some((pi, fkey));
                }
                }
            }
        }
        let page_can_hit_facts = page_cand.is_some();
        let mut patch_cands: Vec<(usize, String, u64, u64, usize, u64, u64, std::sync::Arc<CachedProjFacts>)> = Vec::new();
        if let Ok(mut g) = proj_facts_cache().lock() {
            if let Some(pos) = g.iter().position(|sc| sc.key == key) {
                let last = g.len() - 1;
                if pos != last {
                    let sc = g.remove(pos);
                    g.push(sc);
                }
                let sc = g.last().unwrap();
                for (pi, p) in rows.iter().enumerate() {
                    if (!page_can_hit_facts && page_key.is_some_and(|pk| p.key == pk)) || p.key.is_empty() { continue }
                    if p.here.as_deref().is_some_and(|pid| local_snoozed_projs.contains(pid)) { continue }
                    let local_only = facts_local_only(p, has_remote_projects);
                    if !local_only && far.is_empty() { continue }
                    let Some(slot) = sc.rows.get(p.key.as_ref()) else { continue };
                    let entry = &slot.facts;
                    let far_rev_sig = if local_only {
                        0
                    } else {
                        let Some(sig) = project_far_rev_sig(p, far, &far_snooze) else { continue };
                        sig
                    };
                    if entry.far_rev_sig != far_rev_sig { continue }
                    let proj_rev = p.here.as_deref().map_or(0, |pid| st.proj_sidebar_rev(pid));
                    let tcount = match lazy.and_then(|ls| ls.deferred[pi].map(|ci| ls.cm.projects[ci].threads.len())) {
                        Some(n) if p.threads.is_empty() => n,
                        _ => p.threads.len(),
                    };
                    let act_ok = if entry.live_swarm_thread_ids.is_empty() {
                        entry.last_activity == p.last_activity
                    } else {
                        p.last_activity >= entry.last_activity
                    };
                    let msig = if local_only { 0 } else { machines_and_ids_sig(p) };
                    if slot.proj_rev == proj_rev
                        && act_ok
                        && entry.thread_count == tcount
                        && entry.machines_sig == msig
                        && c.now >= entry.recent_built_at
                        && c.now < entry.far_valid_until
                    {
                        hits[pi] = Some(std::sync::Arc::clone(entry));
                    } else if !key.every
                        && slot.proj_rev != proj_rev
                        && entry.thread_count == tcount
                        && entry.machines_sig == msig
                        && c.now >= entry.recent_built_at
                        && c.now < entry.far_valid_until
                    {
                        if let Some(pid) = p.here.as_deref() {
                            if entry.proj_join_rev == st.proj_join_rev(pid) {
                                patch_cands.push((pi, pid.to_string(), slot.proj_rev, proj_rev, tcount, msig, far_rev_sig, std::sync::Arc::clone(entry)));
                            }
                        }
                    }
                }
            } else {
                if let Some(stale) = g.iter().position(|sc| {
                    sc.key.st_ptr == key.st_ptr
                        && sc.key.state_id == key.state_id
                        && sc.key.every == key.every
                }) {
                    g.remove(stale);
                }
                while g.len() >= PROJ_FACTS_CACHE_SCOPES {
                    g.remove(0);
                }
                g.push(ProjFactsCacheScope { key: key.clone(), rows: crate::state::FastMap::default() });
            }
        }
        if !patch_cands.is_empty() {
            let mut patched_to_store: Vec<(String, CachedProjFactsSlot)> = Vec::new();
            for (pi, pid, entry_proj_rev, proj_rev, tcount, msig, far_rev_sig, entry) in patch_cands {
                let p = &rows[pi];
                if let Some(arc) = try_patch_proj_facts(&entry, entry_proj_rev, st, far, p, &pid, proj_rev, tcount, msig, far_rev_sig, c.now, key.every) {
                    hits[pi] = Some(std::sync::Arc::clone(&arc));
                    patched_to_store.push((p.key.to_string(), CachedProjFactsSlot { proj_rev, facts: arc }));
                }
            }
            if !patched_to_store.is_empty() {
                if let Ok(mut g) = proj_facts_cache().lock() {
                    if let Some(sc) = g.iter_mut().rev().find(|sc| sc.key == key) {
                        for (k, v) in patched_to_store {
                            sc.rows.insert(k, v);
                        }
                    }
                }
            }
        }
    }
    FactsLook { eligible, key, local_snoozed_projs, far_snooze, hits, page_cand, page_fast_key }
}

#[cfg(test)]
thread_local! {
    /// What a test does to the facts cache after a lazy build has looked into it and before it draws (another build at the same time).
    static AFTER_FACTS_LOOK: std::cell::Cell<Option<fn()>> = const { std::cell::Cell::new(None) };
}

/// Like `build_and_jump_cached_with_page`, accepting lazily-hydrated `rows` from `CachedMerged::hydrate_lazy`
/// so unchanged local-only projects hitting `ProjFactsCache` + `ProjRowCache` never hydrate their `Vec<MergedThread>`.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn build_and_jump_cached_with_page_lazy<'a>(
    st: &'a State,
    rows: &mut [MergedProject<'a>],
    lazy: LazySource<'a>,
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<Value>,
    page_req: Option<(&str, bool)>,
) -> (Value, Value, Value, Option<Value>, Option<Value>) {
    build_and_jump_cached_with_page_lazy_far(st, &[], rows, lazy, bub, c, cached_jump, cached_groups_to, cached_chats, page_req)
}

/// Like `build_and_jump_cached_with_page_lazy`, also accepting `far` peer states so paired/multi-machine
/// projects deferred by `CachedMerged::hydrate_lazy_all` hit `ProjFactsCache` + `ProjRowCache` without hydrating.
#[allow(clippy::too_many_arguments)]
pub fn build_and_jump_cached_with_page_lazy_far<'a>(
    st: &'a State,
    far: &'a [(String, &'a State)],
    rows: &mut [MergedProject<'a>],
    lazy: LazySource<'a>,
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<Value>,
    page_req: Option<(&str, bool)>,
) -> (Value, Value, Value, Option<Value>, Option<Value>) {
    let (s, j, g, ch, pg) = build_and_jump_cached_with_page_lazy_far_impl(st, far, rows, lazy, bub, c, cached_jump, cached_groups_to, chats_opt_to_arc(cached_chats, c), page_req, false, false);
    let jv = match j { JumpOut::Ready(v) => v, JumpOut::Pending(p) => p.into_value() };
    (sections_arcs_to_value(s), jv, g, ch.map(std::sync::Arc::unwrap_or_clone), pg.map(|p| (*p.value).clone()))
}

/// Like `build_and_jump_cached_with_page_lazy_far`, returning a shared `CachedPageOut` (stable `base_id`, `Arc<Value>`, `valid_until`)
/// and skipping `project_usage` on misses because `screen.rs::hydrate_project_page_cached` overwrites `project.usage`.
#[allow(clippy::too_many_arguments)]
pub fn build_and_jump_cached_with_page_lazy_far_shared<'a>(
    st: &'a State,
    far: &'a [(String, &'a State)],
    rows: &mut [MergedProject<'a>],
    lazy: LazySource<'a>,
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<Value>,
    page_req: Option<(&str, bool)>,
) -> (Value, Value, Value, Option<Value>, Option<CachedPageOut>) {
    let (s, j, g, ch, pg) = build_and_jump_cached_with_page_lazy_far_impl(st, far, rows, lazy, bub, c, cached_jump, cached_groups_to, chats_opt_to_arc(cached_chats, c), page_req, true, false);
    let jv = match j { JumpOut::Ready(v) => v, JumpOut::Pending(p) => p.into_value() };
    (sections_arcs_to_value(s), jv, g, ch.map(std::sync::Arc::unwrap_or_clone), pg)
}

/// Like `build_and_jump_cached_with_page_lazy_far_shared`, optionally returning `JumpOut::Pending(JumpPending)`
/// when `defer_jump` is true and `cached_jump` is `None` so 600-item `serde_json::Map` materialization runs off `state.read`.
#[allow(clippy::too_many_arguments)]
pub fn build_and_jump_cached_with_page_lazy_far_deferred<'a>(
    st: &'a State,
    far: &'a [(String, &'a State)],
    rows: &mut [MergedProject<'a>],
    lazy: LazySource<'a>,
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<Value>,
    page_req: Option<(&str, bool)>,
    defer_jump: bool,
) -> (Value, JumpOut, Value, Option<Value>, Option<CachedPageOut>) {
    let (s, j, g, ch, pg) = build_and_jump_cached_with_page_lazy_far_impl(st, far, rows, lazy, bub, c, cached_jump, cached_groups_to, chats_opt_to_arc(cached_chats, c), page_req, true, defer_jump);
    (sections_arcs_to_value(s), j, g, ch.map(std::sync::Arc::unwrap_or_clone), pg)
}

/// Like `build_and_jump_cached_with_page_lazy_far_deferred`, returning `Vec<Arc<Value>>` directly
/// so unchanged sections share `Arc<Value>` pointers straight into `Packed::new_pending_array`
/// without deep JSON comparison in `present.unified.pack`.
#[allow(clippy::too_many_arguments)]
pub fn build_and_jump_cached_with_page_lazy_far_deferred_arcs<'a>(
    st: &'a State,
    far: &'a [(String, &'a State)],
    rows: &mut [MergedProject<'a>],
    lazy: LazySource<'a>,
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<std::sync::Arc<Value>>,
    page_req: Option<(&str, bool)>,
    defer_jump: bool,
) -> (Vec<std::sync::Arc<Value>>, JumpOut, Value, Option<std::sync::Arc<Value>>, Option<CachedPageOut>) {
    build_and_jump_cached_with_page_lazy_far_impl(st, far, rows, lazy, bub, c, cached_jump, cached_groups_to, cached_chats, page_req, true, defer_jump)
}

#[allow(clippy::too_many_arguments)]
fn build_and_jump_cached_with_page_lazy_far_impl<'a>(
    st: &'a State,
    far: &'a [(String, &'a State)],
    rows: &mut [MergedProject<'a>],
    lazy: LazySource<'a>,
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<std::sync::Arc<Value>>,
    page_req: Option<(&str, bool)>,
    skip_usage: bool,
    defer_jump: bool,
) -> (Vec<std::sync::Arc<Value>>, JumpOut, Value, Option<std::sync::Arc<Value>>, Option<CachedPageOut>) {
    // Hydrate every deferred project without a hit (query, snooze, uncached page_req target, cold or changed entry);
    // the ones with a hit stay empty and are drawn from it.
    let look = {
        prof!("present.sections.hydrate");
        let look = look_up_facts(st, far, rows, Some(lazy), c, page_req, skip_usage);
        for (pi, cm_idx) in lazy.deferred.iter().enumerate() {
            if let (Some(cm_idx), None) = (cm_idx, &look.hits[pi]) {
                rows[pi].threads = lazy.cm.hydrate_project_threads(*cm_idx, st, far);
            }
        }
        look
    };
    #[cfg(test)]
    if let Some(f) = AFTER_FACTS_LOOK.with(|h| h.get()) { f() }
    build_and_jump_cached_with_page_inner(st, far, rows, bub, c, cached_jump, cached_groups_to, cached_chats, page_req, skip_usage, defer_jump, Some(lazy), look)
}

#[allow(clippy::too_many_arguments)]
fn build_and_jump_cached_with_page_inner<'a>(
    st: &'a State,
    far: &'a [(String, &'a State)],
    rows: &'a [MergedProject<'a>],
    bub: &Value,
    c: &Ctx,
    cached_jump: Option<Value>,
    cached_groups_to: Option<Value>,
    cached_chats: Option<std::sync::Arc<Value>>,
    page_req: Option<(&str, bool)>,
    skip_usage: bool,
    defer_jump: bool,
    lazy: Option<LazySource<'a>>,
    look: FactsLook<'a>,
) -> (Vec<std::sync::Arc<Value>>, JumpOut, Value, Option<std::sync::Arc<Value>>, Option<CachedPageOut>) {
    let need_jump = cached_jump.is_none();
    let need_groups = cached_groups_to.is_none();
    let (sections, built_groups_to, built_chats, built_page, facts_build, facts_flags, facts_jump_overrides, deferred_facts, swarm_cache) = {
        prof!("present.sections");
        let has_remote_projects = any_remote_project(rows);
        let mut hidden_map_opt: Option<crate::state::FastMap<&str, u64>> = None;
        let uber_local = st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
        let pre_local = StateFactsPre::of(st);
        let mut remote_pres: Vec<(&State, StateFactsPre, Option<&str>)> = Vec::new();
        let mut kbuf = String::with_capacity(48);
        let has_sel = !c.selected.is_empty();
        let every_mode = !attention_only(st);
        let sel_proj_local = if has_sel { st.threads.get(c.selected).map(|t| t.project.as_str()) } else { None };
        let FactsLook { eligible: facts_cache_eligible, key: fscope_key, local_snoozed_projs, far_snooze, hits: mut cached_hits, page_cand, page_fast_key } = look;
        let total_threads: usize = rows.iter().enumerate().map(|(pi, p)| if cached_hits[pi].is_some() { 0 } else { p.threads.len() }).sum();
        let mut fb_flat: Vec<Th> = Vec::with_capacity(total_threads);
        let mut fb_ranges: Vec<(usize, usize)> = Vec::with_capacity(rows.len());
        let mut fflags: Vec<ProjFlags> = Vec::with_capacity(rows.len());
        let mut fj_overrides: HashMap<usize, Vec<Th>> = HashMap::new();
        let mut deferred_vec: Vec<bool> = vec![false; rows.len()];
        let mut cached_facts: Vec<Option<std::sync::Arc<CachedProjFacts>>> = vec![None; rows.len()];
        let mut special_ths: Vec<Vec<ThOwned<'a>>> = (0..rows.len()).map(|_| Vec::new()).collect();
        let mut listed_counts: Vec<usize> = vec![0; rows.len()];
        let mut selected_th: Option<(usize, ThOwned<'a>)> = None;
        let mut order_waits: Vec<Option<Option<Wait>>> = vec![None; rows.len()];
        let mut far_valid_untils: Vec<u64> = vec![u64::MAX; rows.len()];
        let mut facts_to_store: Vec<(String, std::sync::Arc<CachedProjFacts>)> = Vec::new();
        let has_any_order_local = st.pebble.has_any_order_signal();
        let has_any_order_all = has_any_order_local || far.iter().any(|(_, s)| s.pebble.has_any_order_signal());
        let has_unread_local = st.pebble.has_any_autosettle_unread();
        let has_unread_all = has_unread_local || far.iter().any(|(_, s)| s.pebble.has_any_autosettle_unread());
        let has_swarms_local = !st.swarm_of.is_empty();
        for (pi, p) in rows.iter().enumerate() {
            let start_off = fb_flat.len();
            if let Some(hit) = cached_hits[pi].take() {
                deferred_vec[pi] = true;
                order_waits[pi] = Some(hit.order_wait.clone());
                far_valid_untils[pi] = hit.far_valid_until;
                if !hit.special_thread_ids.is_empty() {
                    let mut sths = Vec::with_capacity(hit.special_thread_ids.len());
                    for tid in &hit.special_thread_ids {
                        if let Some(to) = hydrate_cached_th_by_id(st, far, &hit, tid, uber_local, &pre_local, &mut kbuf) {
                            sths.push(to);
                        }
                    }
                    special_ths[pi] = sths;
                }
                // Overlay live swarm members in O(|live_swarm_thread_ids|).
                let mut running_count_unsnoozed = hit.base_running_count_unsnoozed;
                let mut has_shows_unsnoozed = hit.base_has_shows_unsnoozed;
                let mut max_activity = hit.base_max_activity;
                let mut listed_count = hit.base_listed_count;
                let has_pagehost = pre_local.has_pagehost;
                for tid in &hit.live_swarm_thread_ids {
                    if let Some(to) = hydrate_local_th_by_id(st, tid, uber_local, &pre_local, &mut kbuf) {
                        let f = to.as_th();
                        if listed_pre(&f, has_pagehost) {
                            listed_count += 1;
                            if matches!(f.word, "running" | "monitoring" | "limit")
                                || (f.word == "needs" && to.t.thread.map_or(false, |x| x.turn == Turn::Running))
                            {
                                running_count_unsnoozed += 1;
                            }
                            if matches!(f.word, "running" | "monitoring" | "limit") {
                                has_shows_unsnoozed = true;
                            }
                            if to.t.activity > max_activity {
                                max_activity = to.t.activity;
                            }
                        }
                    }
                }
                listed_counts[pi] = listed_count;
                // Resolve `c.selected` in O(1) when this deferred project holds it.
                let mut selected_idx = None;
                let check_sel = has_sel && sel_proj_local.is_some() && p.here.as_deref() == sel_proj_local;
                if check_sel {
                    if let Some((k, t)) = st.threads.get_key_value(c.selected) {
                        if p.here.as_deref() == Some(t.project.as_str())
                            && !t.deleted
                            && (t.pebble_bits & crate::state::PB_RUN) == 0
                            && !crate::state::is_mail_run_id(k)
                        {
                            if let Some(to) = hydrate_local_th_by_id(st, k, uber_local, &pre_local, &mut kbuf) {
                                if listed_pre(&to.as_th(), has_pagehost) {
                                    selected_idx = Some(u32::MAX);
                                    selected_th = Some((pi, to));
                                }
                            }
                        }
                    }
                } else if has_sel && !far.is_empty() && p.ids.iter().any(|(m, _)| !m.is_empty()) {
                    for (m_name, rs) in far {
                        if let Some((k, t)) = rs.threads.get_key_value(c.selected) {
                            if !t.deleted
                                && (t.pebble_bits & crate::state::PB_RUN) == 0
                                && !crate::state::is_mail_run_id(k)
                                && p.ids.iter().any(|(pm, pid)| pm == m_name && pid == &t.project)
                            {
                                let (ru, rp) = if let Some(&(_, rp, ru)) = remote_pres.iter().find(|(ptr, _, _)| std::ptr::eq(*ptr, *rs)) {
                                    (ru, rp)
                                } else {
                                    let rp = StateFactsPre::of(rs);
                                    let ru = rs.bots_nav.get(get(rs, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
                                    remote_pres.push((*rs, rp, ru));
                                    (ru, rp)
                                };
                                let mt = MergedThread {
                                    machine: Cow::Borrowed(m_name.as_str()),
                                    id: Cow::Borrowed(k.as_str()),
                                    title: Cow::Borrowed(t.title.as_str()),
                                    activity: t.activity.max(t.created),
                                    pinned: t.pinned,
                                    archived: t.archived,
                                    src: Some(*rs),
                                    thread: Some(t),
                                    status: Cow::Borrowed(""),
                                };
                                let mut unhid = facts_here_fast_pre(&mt, ru, Some(&rp), &mut kbuf);
                                let away = p.machines.iter().any(|mm| mm["dim"] == true && mm["name"].as_str() == Some(m_name.as_str()));
                                let w_unhid = far_word(unhid.word, away, c.now.saturating_sub(mt.activity));
                                if w_unhid != unhid.word {
                                    unhid.word = w_unhid;
                                    unhid.show = visible_word(w_unhid, mt.pinned);
                                    unhid.needs = false;
                                }
                                let hmap = hidden_map_opt.get_or_insert_with(|| {
                                    st.settings_prefix("sidebar.hide.")
                                        .filter_map(|(hk, hv)| hk.strip_prefix("sidebar.hide.").and_then(|id| hv.parse::<u64>().ok().filter(|&at| at > 0).map(|at| (id, at))))
                                        .collect()
                                });
                                if !hmap.is_empty() && hmap.get(k.as_str()).copied().unwrap_or(0) >= mt.activity.max(1) && unhid.word != "idle" {
                                    unhid.word = "idle";
                                    unhid.show = visible_word("idle", mt.pinned);
                                    unhid.needs = false;
                                }
                                if listed_pre(&unhid, rp.has_pagehost) {
                                    let (word, show, needs, kid, settled) = (unhid.word, unhid.show, unhid.needs, unhid.kid, unhid.settled);
                                    selected_idx = Some(u32::MAX);
                                    selected_th = Some((pi, ThOwned { t: mt, word, show, needs, kid, settled }));
                                }
                                break;
                            }
                        }
                    }
                }
                let pf = ProjFlags {
                    has_needs: hit.has_needs,
                    has_running: hit.has_running,
                    has_shows_unsnoozed,
                    special_count: hit.special_count,
                    running_count_unsnoozed,
                    needs_count_unsnoozed: hit.needs_count_unsnoozed,
                    selected_idx,
                    special_indices: Vec::new(),
                    max_activity,
                    threads_desc: hit.threads_desc,
                    unarchived_count: hit.unarchived_count,
                    every_active_count: hit.every_active_count,
                    every_done_count: hit.every_done_count,
                    every_pinned_active: Vec::new(),
                    every_unpinned_active: Vec::new(),
                    every_done_indices: Vec::new(),
                };
                cached_facts[pi] = Some(hit);
                fb_ranges.push((start_off, start_off));
                fflags.push(pf);
                continue;
            }
            let mut pf = ProjFlags::default();
            let mut prev_act = u64::MAX;
            let local_only = facts_local_only(p, has_remote_projects);
            let proj_has_local_snooze = p.here.as_deref().is_some_and(|pid| local_snoozed_projs.contains(pid));
            if local_only {
                let has_pagehost = pre_local.has_pagehost;
                let check_sel = has_sel && sel_proj_local.is_some() && p.here.as_deref() == sel_proj_local;
                let can_store = facts_cache_eligible && !proj_has_local_snooze && p.here.is_some();
                let mut live_swarm_thread_ids: Vec<String> = Vec::new();
                let mut special_thread_ids: Vec<String> = Vec::new();
                let mut non_special_running_ids: Vec<String> = Vec::new();
                let mut every_pinned_thread_ids: Vec<String> = Vec::new();
                let mut every_unpinned_thread_ids: Vec<String> = Vec::new();
                let mut every_done_thread_ids: Vec<String> = Vec::new();
                let mut r3_jump_raw: Vec<(u64, &str, &str, &'static str)> = Vec::new();
                let mut r3_min_act: u64 = 0;
                let mut r3_overflowed = false;
                let mut unread_recent_raw: Vec<(u64, &str)> = Vec::new();
                let mut done_recent_raw: Vec<(u64, &str)> = Vec::new();
                let mut base_running_count_unsnoozed = 0usize;
                let mut base_has_shows_unsnoozed = false;
                let mut base_max_activity = 0u64;
                let mut base_max_tid: &str = "";
                let mut base_listed_count = 0usize;
                let mut rkbuf = String::with_capacity(48);
                for t in &p.threads {
                    if !t.archived { pf.unarchived_count += 1; }
                    let is_live_sw = can_store
                        && t.thread.or_else(|| st.threads.get(t.id.as_ref())).is_some_and(|th| (th.pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER) != 0);
                    if is_live_sw {
                        live_swarm_thread_ids.push(t.id.as_ref().to_string());
                    }
                    let unhid = facts_here_fast_pre(t, uber_local, Some(&pre_local), &mut kbuf);
                    if listed_pre(&unhid, has_pagehost) {
                        let idx = (fb_flat.len() - start_off) as u32;
                        if can_store && !is_live_sw {
                            base_listed_count += 1;
                            if unhid.t.activity > base_max_activity {
                                base_max_activity = unhid.t.activity;
                                base_max_tid = t.id.as_ref();
                            }
                            if !unhid.needs && !unhid.show {
                                if !pf.threads_desc || r3_jump_raw.len() < JUMP_CACHE_CAP || unhid.t.activity >= r3_min_act {
                                    let label = if unhid.t.title.is_empty() { "New thread" } else { unhid.t.title.as_ref() };
                                    r3_jump_raw.push((unhid.t.activity, t.id.as_ref(), label, unhid.word));
                                    if pf.threads_desc && r3_jump_raw.len() == JUMP_CACHE_CAP {
                                        r3_min_act = unhid.t.activity;
                                    }
                                } else {
                                    r3_overflowed = true;
                                }
                            }
                        }
                        if can_store && !unhid.t.archived {
                            let age = c.now.saturating_sub(unhid.t.activity);
                            if age <= UNREAD_KEEP || age <= super::home::RECENT {
                                let is_sw_member = t.thread.map_or_else(
                                    || has_swarms_local && st.swarm_of.contains_key(t.id.as_ref()),
                                    |th| (th.pebble_bits & crate::state::PB_SWARM_MEMBER) != 0,
                                );
                                if !is_sw_member {
                                    if has_unread_local && age <= UNREAD_KEEP && unread_fast(&unhid, uber_local, &mut rkbuf) {
                                        unread_recent_raw.push((unhid.t.activity, t.id.as_ref()));
                                    } else if !unhid.kid && unhid.word == "done" && age <= super::home::RECENT {
                                        done_recent_raw.push((unhid.t.activity, t.id.as_ref()));
                                    }
                                }
                            }
                        }
                        if unhid.needs || unhid.show || matches!(unhid.word, "running" | "monitoring" | "limit") {
                            if unhid.needs { pf.has_needs = true; pf.needs_count_unsnoozed += 1; }
                            if matches!(unhid.word, "running" | "monitoring" | "limit")
                                || (unhid.word == "needs" && unhid.t.thread.or_else(|| unhid.t.src.and_then(|s| s.threads.get(unhid.t.id.as_ref()))).map_or(false, |x| x.turn == Turn::Running))
                            {
                                pf.running_count_unsnoozed += 1;
                                if can_store && !is_live_sw { base_running_count_unsnoozed += 1; }
                            }
                            if !unhid.needs && unhid.show && !unhid.kid && live(unhid.word) { pf.has_running = true; }
                            if (unhid.show && !unhid.kid) || unhid.needs || matches!(unhid.word, "running" | "monitoring" | "limit") {
                                pf.has_shows_unsnoozed = true;
                                if can_store && !is_live_sw { base_has_shows_unsnoozed = true; }
                            }
                            if unhid.needs || unhid.show {
                                pf.special_count += 1;
                                pf.special_indices.push(idx);
                                if can_store {
                                    special_thread_ids.push(t.id.as_ref().to_string());
                                }
                            } else if can_store && !is_live_sw {
                                non_special_running_ids.push(t.id.as_ref().to_string());
                            }
                        }
                        if every_mode && !unhid.kid && !unhid.t.archived {
                            if is_done_fold(&unhid) {
                                pf.every_done_count += 1;
                                if pf.every_done_indices.len() < PAGE {
                                    pf.every_done_indices.push(idx);
                                    if can_store { every_done_thread_ids.push(t.id.as_ref().to_string()); }
                                }
                            } else {
                                pf.every_active_count += 1;
                                if unhid.t.pinned {
                                    pf.every_pinned_active.push(idx);
                                    if can_store { every_pinned_thread_ids.push(t.id.as_ref().to_string()); }
                                } else if pf.every_unpinned_active.len() < PAGE {
                                    pf.every_unpinned_active.push(idx);
                                    if can_store { every_unpinned_thread_ids.push(t.id.as_ref().to_string()); }
                                }
                            }
                        }
                        if check_sel && pf.selected_idx.is_none() && unhid.t.id == c.selected {
                            pf.selected_idx = Some(idx);
                        }
                        let act = unhid.t.activity;
                        if act > pf.max_activity { pf.max_activity = act; }
                        if act > prev_act { pf.threads_desc = false; }
                        prev_act = act;
                        fb_flat.push(unhid);
                    }
                }
                if can_store && !p.key.is_empty() {
                    if let Some(pid) = p.here.as_deref() {
                        let ow = if has_any_order_local { order_of(p) } else { None };
                        order_waits[pi] = Some(ow.clone());
                        let cached_last_activity = if live_swarm_thread_ids.is_empty() {
                            p.last_activity
                        } else {
                            base_max_activity
                        };
                        let cmp_jc = |a: &(u64, &str, &str, &'static str), b: &(u64, &str, &str, &'static str)| {
                            b.0.cmp(&a.0).then_with(|| b.2.cmp(a.2))
                        };
                        if r3_jump_raw.len() > JUMP_CACHE_CAP {
                            r3_overflowed = true;
                            r3_jump_raw.select_nth_unstable_by(JUMP_CACHE_CAP, cmp_jc);
                            r3_jump_raw.truncate(JUMP_CACHE_CAP);
                        }
                        r3_jump_raw.sort_unstable_by(cmp_jc);
                        let r3_jump_cands: Vec<std::sync::Arc<CachedJumpCand>> = r3_jump_raw.into_iter().map(|(activity, id, label, word)| std::sync::Arc::new(CachedJumpCand {
                            activity,
                            id: id.into(),
                            label: label.into(),
                            word,
                            machine: "".into(),
                            off: false,
                        })).collect();
                        if !pf.threads_desc {
                            unread_recent_raw.sort_unstable_by(|a, b| b.0.cmp(&a.0));
                            done_recent_raw.sort_unstable_by(|a, b| b.0.cmp(&a.0));
                        }
                        let unread_recent_cands: Vec<(u64, String)> = unread_recent_raw.into_iter().map(|(a, id)| (a, id.to_string())).collect();
                        let done_recent_cands: Vec<(u64, String)> = done_recent_raw.into_iter().map(|(a, id)| (a, id.to_string())).collect();
                        facts_to_store.push((p.key.to_string(), std::sync::Arc::new(CachedProjFacts {
                            proj_rev: st.proj_sidebar_rev(pid),
                            proj_join_rev: st.proj_join_rev(pid),
                            last_activity: cached_last_activity,
                            thread_count: p.threads.len(),
                            machines_sig: 0,
                            far_rev_sig: 0,
                            far_valid_until: u64::MAX,
                            has_needs: pf.has_needs,
                            has_running: pf.has_running,
                            base_has_shows_unsnoozed,
                            special_count: pf.special_count,
                            base_running_count_unsnoozed,
                            needs_count_unsnoozed: pf.needs_count_unsnoozed,
                            base_max_activity,
                            base_max_tid: base_max_tid.to_string(),
                            base_listed_count,
                            threads_desc: pf.threads_desc,
                            unarchived_count: pf.unarchived_count,
                            every_active_count: pf.every_active_count,
                            every_done_count: pf.every_done_count,
                            special_thread_ids,
                            non_special_running_ids,
                            live_swarm_thread_ids,
                            every_pinned_thread_ids,
                            every_unpinned_thread_ids,
                            every_done_thread_ids,
                            r3_jump_cands,
                            r3_jump_complete: !r3_overflowed,
                            unread_recent_cands,
                            done_recent_cands,
                            remote_threads: crate::state::FastMap::default(),
                            recent_built_at: c.now,
                            order_wait: ow,
                        })));
                    }
                }
                fb_ranges.push((start_off, fb_flat.len()));
                fflags.push(pf);
                continue;
            }
            let mut j_vec: Option<Vec<Th>> = None;
            let away_machines: Vec<&str> = if has_remote_projects && p.machines.iter().any(|m| m["dim"] == true) {
                p.machines.iter().filter(|m| m["dim"] == true).filter_map(|m| m["name"].as_str()).collect()
            } else {
                Vec::new()
            };
            let hidden_map = hidden_map_opt.get_or_insert_with(|| {
                st.settings_prefix("sidebar.hide.")
                    .filter_map(|(k, v)| k.strip_prefix("sidebar.hide.").and_then(|id| v.parse::<u64>().ok().filter(|&at| at > 0).map(|at| (id, at))))
                    .collect()
            });
            let paired_far_rev_sig = if facts_cache_eligible && !proj_has_local_snooze && !far.is_empty() && !p.key.is_empty() {
                project_far_rev_sig(p, far, &far_snooze)
            } else {
                None
            };
            let can_store_paired = paired_far_rev_sig.is_some();
            let mut far_vu: u64 = u64::MAX;
            let mut live_swarm_thread_ids: Vec<String> = Vec::new();
            let mut special_thread_ids: Vec<String> = Vec::new();
            let mut non_special_running_ids: Vec<String> = Vec::new();
            let mut every_pinned_thread_ids: Vec<String> = Vec::new();
            let mut every_unpinned_thread_ids: Vec<String> = Vec::new();
            let mut every_done_thread_ids: Vec<String> = Vec::new();
            let mut r3_jump_raw: Vec<(u64, &str, &str, &'static str, &str, bool)> = Vec::new();
            let mut r3_min_act: u64 = 0;
            let mut r3_overflowed = false;
            let mut unread_recent_raw: Vec<(u64, &str)> = Vec::new();
            let mut done_recent_raw: Vec<(u64, &str)> = Vec::new();
            let mut remote_threads: crate::state::FastMap<String, CachedRemoteThread> = crate::state::FastMap::default();
            let mut base_running_count_unsnoozed = 0usize;
            let mut base_has_shows_unsnoozed = false;
            let mut base_max_activity = 0u64;
            let mut base_max_tid: &str = "";
            let mut base_listed_count = 0usize;
            let mut rkbuf = String::with_capacity(48);
            let record_remote = |remote_threads: &mut crate::state::FastMap<String, CachedRemoteThread>, b: &Th<'_>| {
                if !b.t.machine.is_empty() && !remote_threads.contains_key(b.t.id.as_ref()) {
                    let state_idx = b.t.src.and_then(|rs| far.iter().position(|(_, fs)| std::ptr::eq(*fs, rs)).map(|i| i as u16));
                    remote_threads.insert(b.t.id.as_ref().to_string(), CachedRemoteThread {
                        state_idx,
                        machine: b.t.machine.as_ref().to_string(),
                        status: b.t.status.as_ref().to_string(),
                        title: b.t.title.as_ref().to_string(),
                        activity: b.t.activity,
                        pinned: b.t.pinned,
                        archived: b.t.archived,
                        word: b.word,
                        show: b.show,
                        needs: b.needs,
                        kid: b.kid,
                        settled: b.settled,
                    });
                }
            };
            for t in &p.threads {
                if !t.archived { pf.unarchived_count += 1; }
                let is_local_th = t.machine.is_empty() && t.src.is_some_and(|ts| std::ptr::eq(ts, st));
                let is_live_sw = can_store_paired
                    && is_local_th
                    && t.thread.or_else(|| st.threads.get(t.id.as_ref())).is_some_and(|th| (th.pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER) != 0);
                if is_live_sw {
                    live_swarm_thread_ids.push(t.id.as_ref().to_string());
                }
                let (uber, pre_opt) = match t.src {
                    Some(ts) if std::ptr::eq(ts, st) => (uber_local, Some(pre_local)),
                    Some(ts) => {
                        if let Some(&(_, rp, ru)) = remote_pres.iter().find(|(p, _, _)| std::ptr::eq(*p, ts)) {
                            (ru, Some(rp))
                        } else {
                            let rp = StateFactsPre::of(ts);
                            let ru = ts.bots_nav.get(get(ts, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
                            remote_pres.push((ts, rp, ru));
                            (ru, Some(rp))
                        }
                    }
                    None => (None, None),
                };
                let has_pagehost = pre_opt.map_or(false, |p| p.has_pagehost);
                let mut unhid = facts_here_fast_pre(t, uber, pre_opt.as_ref(), &mut kbuf);
                if !t.machine.is_empty() {
                    let away = !away_machines.is_empty() && away_machines.contains(&t.machine.as_ref());
                    let w_unhid = far_word(unhid.word, away, c.now.saturating_sub(t.activity));
                    if !matches!(w_unhid, "done" | "idle") {
                        let exp = t.activity.saturating_add(ACTIVE).saturating_add(1);
                        if exp > c.now && exp < far_vu {
                            far_vu = exp;
                        }
                    }
                    if w_unhid != unhid.word {
                        unhid.word = w_unhid;
                        unhid.show = visible_word(w_unhid, t.pinned);
                        unhid.needs = false;
                    }
                    let hid = !hidden_map.is_empty() && hidden_map.get(t.id.as_ref()).copied().unwrap_or(0) >= t.activity.max(1);
                    let b_th = if hid && unhid.word != "idle" {
                        if need_jump && j_vec.is_none() {
                            let mut jv = Vec::with_capacity(p.threads.len());
                            for prev in &fb_flat[start_off..] { jv.push(Th { t: prev.t, word: prev.word, show: prev.show, needs: prev.needs, kid: prev.kid, settled: prev.settled }); }
                            j_vec = Some(jv);
                        }
                        Th { t, word: "idle", show: visible_word("idle", t.pinned), needs: false, kid: unhid.kid, settled: unhid.settled }
                    } else {
                        Th { t: unhid.t, word: unhid.word, show: unhid.show, needs: unhid.needs, kid: unhid.kid, settled: unhid.settled }
                    };
                    if listed_pre(&b_th, has_pagehost) {
                        let idx = (fb_flat.len() - start_off) as u32;
                        if can_store_paired {
                            base_listed_count += 1;
                            if b_th.t.activity > base_max_activity {
                                base_max_activity = b_th.t.activity;
                                base_max_tid = t.id.as_ref();
                            }
                            if !b_th.needs && !b_th.show {
                                if !pf.threads_desc || r3_jump_raw.len() < JUMP_CACHE_CAP || b_th.t.activity >= r3_min_act {
                                    let label = if b_th.t.title.is_empty() { "New thread" } else { b_th.t.title.as_ref() };
                                    r3_jump_raw.push((b_th.t.activity, t.id.as_ref(), label, b_th.word, b_th.t.machine.as_ref(), b_th.t.src.is_none()));
                                    if pf.threads_desc && r3_jump_raw.len() == JUMP_CACHE_CAP {
                                        r3_min_act = b_th.t.activity;
                                    }
                                } else {
                                    r3_overflowed = true;
                                }
                            }
                            if !b_th.t.archived {
                                let age = c.now.saturating_sub(b_th.t.activity);
                                if age <= UNREAD_KEEP || age <= super::home::RECENT {
                                    let is_sw_member = t.thread.map_or_else(
                                        || has_swarms_local && st.swarm_of.contains_key(t.id.as_ref()),
                                        |th| (th.pebble_bits & crate::state::PB_SWARM_MEMBER) != 0,
                                    );
                                    if !is_sw_member {
                                        if has_unread_all && age <= UNREAD_KEEP && unread_fast(&b_th, uber_local, &mut rkbuf) {
                                            record_remote(&mut remote_threads, &b_th);
                                            unread_recent_raw.push((b_th.t.activity, t.id.as_ref()));
                                        } else if !b_th.kid && b_th.word == "done" && age <= super::home::RECENT {
                                            record_remote(&mut remote_threads, &b_th);
                                            done_recent_raw.push((b_th.t.activity, t.id.as_ref()));
                                        }
                                    }
                                }
                            }
                        }
                        if b_th.needs { pf.has_needs = true; pf.needs_count_unsnoozed += 1; }
                        if matches!(b_th.word, "running" | "monitoring" | "limit")
                            || (b_th.word == "needs" && b_th.t.thread.or_else(|| b_th.t.src.and_then(|s| s.threads.get(b_th.t.id.as_ref()))).map_or(false, |x| x.turn == Turn::Running))
                        {
                            pf.running_count_unsnoozed += 1;
                            if can_store_paired { base_running_count_unsnoozed += 1; }
                        }
                        if !b_th.needs && b_th.show && !b_th.kid && live(b_th.word) { pf.has_running = true; }
                        if (b_th.show && !b_th.kid) || b_th.needs || matches!(b_th.word, "running" | "monitoring" | "limit") {
                            pf.has_shows_unsnoozed = true;
                            if can_store_paired { base_has_shows_unsnoozed = true; }
                        }
                        if b_th.needs || b_th.show {
                            pf.special_count += 1;
                            pf.special_indices.push(idx);
                            if can_store_paired {
                                record_remote(&mut remote_threads, &b_th);
                                special_thread_ids.push(t.id.as_ref().to_string());
                            }
                        } else if can_store_paired && matches!(b_th.word, "running" | "monitoring" | "limit") {
                            record_remote(&mut remote_threads, &b_th);
                            non_special_running_ids.push(t.id.as_ref().to_string());
                        }
                        if every_mode && !b_th.kid && !b_th.t.archived {
                            if is_done_fold(&b_th) {
                                pf.every_done_count += 1;
                                if pf.every_done_indices.len() < PAGE {
                                    pf.every_done_indices.push(idx);
                                    if can_store_paired {
                                        record_remote(&mut remote_threads, &b_th);
                                        every_done_thread_ids.push(t.id.as_ref().to_string());
                                    }
                                }
                            } else {
                                pf.every_active_count += 1;
                                if b_th.t.pinned {
                                    pf.every_pinned_active.push(idx);
                                    if can_store_paired {
                                        record_remote(&mut remote_threads, &b_th);
                                        every_pinned_thread_ids.push(t.id.as_ref().to_string());
                                    }
                                } else if pf.every_unpinned_active.len() < PAGE {
                                    pf.every_unpinned_active.push(idx);
                                    if can_store_paired {
                                        record_remote(&mut remote_threads, &b_th);
                                        every_unpinned_thread_ids.push(t.id.as_ref().to_string());
                                    }
                                }
                            }
                        }
                        if has_sel && pf.selected_idx.is_none() && b_th.t.id == c.selected {
                            pf.selected_idx = Some(idx);
                        }
                        let act = b_th.t.activity;
                        if act > pf.max_activity { pf.max_activity = act; }
                        if act > prev_act { pf.threads_desc = false; }
                        prev_act = act;
                        fb_flat.push(b_th);
                    }
                    if let Some(jv) = j_vec.as_mut() {
                        if listed_pre(&unhid, has_pagehost) { jv.push(unhid); }
                    }
                } else if listed_pre(&unhid, has_pagehost) {
                    if let Some(jv) = j_vec.as_mut() {
                        jv.push(Th { t: unhid.t, word: unhid.word, show: unhid.show, needs: unhid.needs, kid: unhid.kid, settled: unhid.settled });
                    }
                    let idx = (fb_flat.len() - start_off) as u32;
                    if can_store_paired && !is_live_sw {
                        base_listed_count += 1;
                        if unhid.t.activity > base_max_activity {
                            base_max_activity = unhid.t.activity;
                            base_max_tid = t.id.as_ref();
                        }
                        if !unhid.needs && !unhid.show {
                            if !pf.threads_desc || r3_jump_raw.len() < JUMP_CACHE_CAP || unhid.t.activity >= r3_min_act {
                                let label = if unhid.t.title.is_empty() { "New thread" } else { unhid.t.title.as_ref() };
                                r3_jump_raw.push((unhid.t.activity, t.id.as_ref(), label, unhid.word, "", false));
                                if pf.threads_desc && r3_jump_raw.len() == JUMP_CACHE_CAP {
                                    r3_min_act = unhid.t.activity;
                                }
                            } else {
                                r3_overflowed = true;
                            }
                        }
                    }
                    if can_store_paired && !unhid.t.archived {
                        let age = c.now.saturating_sub(unhid.t.activity);
                        if age <= UNREAD_KEEP || age <= super::home::RECENT {
                            let is_sw_member = t.thread.map_or_else(
                                || has_swarms_local && st.swarm_of.contains_key(t.id.as_ref()),
                                |th| (th.pebble_bits & crate::state::PB_SWARM_MEMBER) != 0,
                            );
                            if !is_sw_member {
                                if has_unread_all && age <= UNREAD_KEEP && unread_fast(&unhid, uber_local, &mut rkbuf) {
                                    unread_recent_raw.push((unhid.t.activity, t.id.as_ref()));
                                } else if !unhid.kid && unhid.word == "done" && age <= super::home::RECENT {
                                    done_recent_raw.push((unhid.t.activity, t.id.as_ref()));
                                }
                            }
                        }
                    }
                    // Fast path for the 99%+ plain done/idle/settled threads: skip all 5 special/running flag checks.
                    if unhid.needs || unhid.show || matches!(unhid.word, "running" | "monitoring" | "limit") {
                        if unhid.needs { pf.has_needs = true; pf.needs_count_unsnoozed += 1; }
                        if matches!(unhid.word, "running" | "monitoring" | "limit")
                            || (unhid.word == "needs" && unhid.t.thread.or_else(|| unhid.t.src.and_then(|s| s.threads.get(unhid.t.id.as_ref()))).map_or(false, |x| x.turn == Turn::Running))
                        {
                            pf.running_count_unsnoozed += 1;
                            if can_store_paired && !is_live_sw { base_running_count_unsnoozed += 1; }
                        }
                        if !unhid.needs && unhid.show && !unhid.kid && live(unhid.word) { pf.has_running = true; }
                        if (unhid.show && !unhid.kid) || unhid.needs || matches!(unhid.word, "running" | "monitoring" | "limit") {
                            pf.has_shows_unsnoozed = true;
                            if can_store_paired && !is_live_sw { base_has_shows_unsnoozed = true; }
                        }
                        if unhid.needs || unhid.show {
                            pf.special_count += 1;
                            pf.special_indices.push(idx);
                            if can_store_paired { special_thread_ids.push(t.id.as_ref().to_string()); }
                        } else if can_store_paired && !is_live_sw {
                            non_special_running_ids.push(t.id.as_ref().to_string());
                        }
                    }
                    if every_mode && !unhid.kid && !unhid.t.archived {
                        if is_done_fold(&unhid) {
                            pf.every_done_count += 1;
                            if pf.every_done_indices.len() < PAGE {
                                pf.every_done_indices.push(idx);
                                if can_store_paired { every_done_thread_ids.push(t.id.as_ref().to_string()); }
                            }
                        } else {
                            pf.every_active_count += 1;
                            if unhid.t.pinned {
                                pf.every_pinned_active.push(idx);
                                if can_store_paired { every_pinned_thread_ids.push(t.id.as_ref().to_string()); }
                            } else if pf.every_unpinned_active.len() < PAGE {
                                pf.every_unpinned_active.push(idx);
                                if can_store_paired { every_unpinned_thread_ids.push(t.id.as_ref().to_string()); }
                            }
                        }
                    }
                    if has_sel && pf.selected_idx.is_none() && unhid.t.id == c.selected {
                        pf.selected_idx = Some(idx);
                    }
                    let act = unhid.t.activity;
                    if act > pf.max_activity { pf.max_activity = act; }
                    if act > prev_act { pf.threads_desc = false; }
                    prev_act = act;
                    fb_flat.push(unhid);
                }
            }
            far_valid_untils[pi] = far_vu;
            if can_store_paired && j_vec.is_none() {
                let ow = if has_any_order_all { order_of(p) } else { None };
                order_waits[pi] = Some(ow.clone());
                let cached_last_activity = if live_swarm_thread_ids.is_empty() {
                    p.last_activity
                } else {
                    base_max_activity
                };
                let cmp_jc = |a: &(u64, &str, &str, &'static str, &str, bool), b: &(u64, &str, &str, &'static str, &str, bool)| {
                    b.0.cmp(&a.0).then_with(|| b.2.cmp(a.2))
                };
                if r3_jump_raw.len() > JUMP_CACHE_CAP {
                    r3_overflowed = true;
                    r3_jump_raw.select_nth_unstable_by(JUMP_CACHE_CAP, cmp_jc);
                    r3_jump_raw.truncate(JUMP_CACHE_CAP);
                }
                r3_jump_raw.sort_unstable_by(cmp_jc);
                let r3_jump_cands: Vec<std::sync::Arc<CachedJumpCand>> = r3_jump_raw.into_iter().map(|(activity, id, label, word, machine, off)| std::sync::Arc::new(CachedJumpCand {
                    activity,
                    id: id.into(),
                    label: label.into(),
                    word,
                    machine: machine.into(),
                    off,
                })).collect();
                if !pf.threads_desc {
                    unread_recent_raw.sort_unstable_by(|a, b| b.0.cmp(&a.0));
                    done_recent_raw.sort_unstable_by(|a, b| b.0.cmp(&a.0));
                }
                let unread_recent_cands: Vec<(u64, String)> = unread_recent_raw.into_iter().map(|(a, id)| (a, id.to_string())).collect();
                let done_recent_cands: Vec<(u64, String)> = done_recent_raw.into_iter().map(|(a, id)| (a, id.to_string())).collect();
                facts_to_store.push((p.key.to_string(), std::sync::Arc::new(CachedProjFacts {
                    proj_rev: p.here.as_deref().map_or(0, |pid| st.proj_sidebar_rev(pid)),
                    proj_join_rev: p.here.as_deref().map_or(0, |pid| st.proj_join_rev(pid)),
                    last_activity: cached_last_activity,
                    thread_count: p.threads.len(),
                    machines_sig: machines_and_ids_sig(p),
                    far_rev_sig: paired_far_rev_sig.unwrap_or(0),
                    far_valid_until: far_vu,
                    has_needs: pf.has_needs,
                    has_running: pf.has_running,
                    base_has_shows_unsnoozed,
                    special_count: pf.special_count,
                    base_running_count_unsnoozed,
                    needs_count_unsnoozed: pf.needs_count_unsnoozed,
                    base_max_activity,
                    base_max_tid: base_max_tid.to_string(),
                    base_listed_count,
                    threads_desc: pf.threads_desc,
                    unarchived_count: pf.unarchived_count,
                    every_active_count: pf.every_active_count,
                    every_done_count: pf.every_done_count,
                    special_thread_ids,
                    non_special_running_ids,
                    live_swarm_thread_ids,
                    every_pinned_thread_ids,
                    every_unpinned_thread_ids,
                    every_done_thread_ids,
                    r3_jump_cands,
                    r3_jump_complete: !r3_overflowed,
                    unread_recent_cands,
                    done_recent_cands,
                    remote_threads,
                    recent_built_at: c.now,
                    order_wait: ow,
                })));
            }
            fb_ranges.push((start_off, fb_flat.len()));
            fflags.push(pf);
            if let Some(jv) = j_vec { fj_overrides.insert(pi, jv); }
        }
        if !facts_to_store.is_empty() {
            if let Ok(mut g) = proj_facts_cache().lock() {
                if let Some(sc) = g.iter_mut().rev().find(|sc| sc.key == fscope_key) {
                    if sc.rows.len() + facts_to_store.len() > PROJ_FACTS_CACHE_MAX {
                        sc.rows.clear();
                    }
                    for (k, v) in facts_to_store {
                        let proj_rev = v.proj_rev;
                        sc.rows.insert(k, CachedProjFactsSlot { proj_rev, facts: v });
                    }
                }
            }
        }
        let fb = FactsTable { flat: fb_flat, ranges: fb_ranges };
        let df = DeferredFacts {
            deferred: deferred_vec,
            cached_facts,
            special_ths,
            listed_counts,
            selected_th,
            order_waits,
            far_valid_untils,
            lazy,
            far,
            uber_local,
            pre_local,
        };
        let mut unique_states: Vec<&State> = Vec::with_capacity(1 + far.len() + remote_pres.len());
        unique_states.push(st);
        for (_, fs) in far {
            if !unique_states.iter().any(|x| std::ptr::eq(*x, *fs)) {
                unique_states.push(*fs);
            }
        }
        for (rs, _, _) in &remote_pres {
            if !unique_states.iter().any(|x| std::ptr::eq(*x, *rs)) {
                unique_states.push(*rs);
            }
        }
        for p in rows {
            if let Some((s, _)) = &p.settings_of {
                if !unique_states.iter().any(|x| std::ptr::eq(*x, *s)) {
                    unique_states.push(*s);
                }
            }
        }
        let sc = SwarmCache::from_states_for(unique_states, need_jump || page_req.is_some(), c.now);
        let (sections, built_groups_to, built_chats, built_page) = {
            let sbp: Vec<Vec<SwarmRef<'_>>> = rows.iter().map(|p| sc.swarm_refs_of(p)).collect();
            build_with_deferred(
                st,
                rows,
                bub,
                c,
                &fb,
                Some(&fflags),
                Some(&df),
                &pre_local,
                &sc,
                &sbp,
                need_groups,
                cached_chats,
                page_req,
                skip_usage,
                page_cand,
                page_fast_key,
            )
        };
        (sections, built_groups_to, built_chats, built_page, fb, fflags, fj_overrides, df, sc)
    };
    let jump_out = match cached_jump {
        Some(j) => JumpOut::Ready(j),
        None => {
            prof!("present.jump");
            let pending = jump_pending_inner(st, rows, c, Some((&facts_build, &facts_jump_overrides, Some(&facts_flags))), Some(&deferred_facts), &swarm_cache);
            if defer_jump {
                JumpOut::Pending(pending)
            } else {
                JumpOut::Ready(pending.into_value())
            }
        }
    };
    let groups_to_val = match cached_groups_to {
        Some(g) => g,
        None => built_groups_to.unwrap_or_else(|| move_targets(st, rows)),
    };
    (sections, jump_out, groups_to_val, built_chats, built_page)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn build_with(st: &State, rows: &[MergedProject], bub: &Value, c: &Ctx, facts_of: &FactsTable<'_>, facts_flags: Option<&[ProjFlags]>, pre_local: &StateFactsPre, swarm_cache: &SwarmCache, swarms_by_proj: &[Vec<SwarmRef<'_>>], want_groups_to: bool, cached_chats: Option<Value>, page_req: Option<(&str, bool)>) -> (Value, Option<Value>, Option<Value>, Option<CachedPageOut>) {
    let (s, g, ch, pg) = build_with_deferred(st, rows, bub, c, facts_of, facts_flags, None, pre_local, swarm_cache, swarms_by_proj, want_groups_to, chats_opt_to_arc(cached_chats, c), page_req, false, None, None);
    (sections_arcs_to_value(s), g, ch.map(std::sync::Arc::unwrap_or_clone), pg)
}

#[allow(clippy::too_many_arguments)]
fn build_with_deferred<'a>(
    st: &'a State,
    rows: &'a [MergedProject<'a>],
    bub: &Value,
    c: &Ctx,
    facts_of: &FactsTable<'a>,
    facts_flags: Option<&[ProjFlags]>,
    deferred_facts: Option<&DeferredFacts<'a>>,
    pre_local: &StateFactsPre,
    swarm_cache: &SwarmCache<'a>,
    swarms_by_proj: &[Vec<SwarmRef<'a>>],
    want_groups_to: bool,
    cached_chats: Option<std::sync::Arc<Value>>,
    page_req: Option<(&str, bool)>,
    skip_usage: bool,
    page_cand: Option<(usize, std::sync::Arc<CachedProjectPage>)>,
    page_fast_key: Option<(usize, ProjectPageFastKey)>,
) -> (Vec<std::sync::Arc<Value>>, Option<Value>, Option<std::sync::Arc<Value>>, Option<CachedPageOut>) {
    let peering_live = peering_live_targets();
    let mut move_projs_cache: Option<(Vec<(&str, &str)>, Vec<serde_json::Map<String, Value>>)> = None;
    let lookups = SidebarLookups::of(st);
    let mut out: Vec<std::sync::Arc<Value>> = vec![];
    if bub.is_object() { out.push(std::sync::Arc::new(finalize_section(json!({"id":"bub","kind":"bub","title":"","rows":[bub]}), c))); }
    // Collect unique (State, machine) pairs without scanning all 9k threads when no remote machines exist.
    let mut states: Vec<(&State, &str)> = vec![(st, "")];
    if let Some(df) = deferred_facts {
        for (m, s) in df.far {
            if !states.iter().any(|(x, _)| std::ptr::eq(*x, *s)) {
                states.push((*s, m.as_str()));
            }
        }
    }
    for p in rows {
        if !p.ids.iter().any(|(m, _)| !m.is_empty()) { continue }
        let mut missing_remote = p.ids.iter()
            .filter(|(m, _)| !m.is_empty() && !states.iter().any(|(_, sm)| *sm == m.as_str()))
            .count();
        if missing_remote == 0 { continue }
        for t in &p.threads {
            if !t.machine.is_empty() {
                if let Some(s) = t.src {
                    if !states.iter().any(|(x, _)| std::ptr::eq(*x, s)) {
                        states.push((s, t.machine.as_ref()));
                        missing_remote = missing_remote.saturating_sub(1);
                        if missing_remote == 0 { break }
                    }
                }
            }
        }
    }
    let any_order_signal = states.iter().any(|(s, _)| s.pebble.has_any_order_signal());
    let waits_by_proj: Vec<Option<Wait>> = rows.iter().enumerate().map(|(pi, p)| {
        if let Some(ow) = deferred_facts.and_then(|df| df.order_waits[pi].as_ref()) {
            wait_for_with_order(&lookups, p, ow.clone())
        } else {
            wait_for_with(&lookups, p, any_order_signal)
        }
    }).collect();
    let states_snooze: Vec<bool> = states.iter()
        .map(|(s, _)| !s.snooze_until.is_empty() && s.snooze_until.values().any(|&u| u > c.now))
        .collect();
    let any_active_snooze_local = states_snooze[0];
    let any_active_snooze = states_snooze.iter().any(|&b| b);
    let mut local_snoozed_projs: crate::state::FastSet<&str> = Default::default();
    if any_active_snooze_local {
        for (tid, &u) in &st.snooze_until {
            if u > c.now {
                if let Some(t) = st.threads.get(tid) {
                    local_snoozed_projs.insert(t.project.as_str());
                }
            }
        }
    }
    // Needs you: every machine's, approvals first, then questions, then stops, newest first within each
    let mut needs: Vec<(u8, u64, Value)> = vec![];
    for (pi, p) in rows.iter().enumerate() {
        let ths = facts_of.get(pi);
        if let Some(ff) = facts_flags {
            if !ff[pi].has_needs { continue }
            if let Some(df) = deferred_facts.filter(|df| df.deferred[pi]) {
                for to in &df.special_ths[pi] {
                    let f = to.as_th();
                    if !f.needs || (any_active_snooze && snoozed(&f, c.now)) { continue }
                    if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                    let r = with_project_mark(thread_row_needs_with_peering(c.hub, c.now, p, &f, c.selected, Some(&peering_live)), p);
                    let rank = match r["want"].as_str().unwrap_or("") { "approval" => 0, "question" | "sign-in" => 1, "failed" => 2, _ => 3 };
                    needs.push((rank, f.t.activity, r));
                }
            } else {
                for &idx in &ff[pi].special_indices {
                    let f = &ths[idx as usize];
                    if !f.needs || (any_active_snooze && snoozed(f, c.now)) { continue }
                    if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                    let r = with_project_mark(thread_row_needs_with_peering(c.hub, c.now, p, f, c.selected, Some(&peering_live)), p);
                    let rank = match r["want"].as_str().unwrap_or("") { "approval" => 0, "question" | "sign-in" => 1, "failed" => 2, _ => 3 };
                    needs.push((rank, f.t.activity, r));
                }
            }
        } else {
            for f in ths.iter().filter(|f| f.needs && (!any_active_snooze || !snoozed(f, c.now))) {
                if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                let r = with_project_mark(thread_row_needs_with_peering(c.hub, c.now, p, f, c.selected, Some(&peering_live)), p);
                let rank = match r["want"].as_str().unwrap_or("") { "approval" => 0, "question" | "sign-in" => 1, "failed" => 2, _ => 3 };
                needs.push((rank, f.t.activity, r));
            }
        }
    }
    // a live swarm that waits on the person (a guard paused it, a member asks) or whose member failed: in Needs you, opening its page
    for (p, sw) in rows.iter().zip(swarms_by_proj) { for x in sw { if x.settled() || !matches!(x.word(), "needs" | "failed") { continue }
        if !c.query.is_empty() && !hit(x.title(), c.query) && !hit(&p.name, c.query) { continue }
        needs.push((if x.word() == "needs" { 1 } else { 2 }, x.activity(), with_project_mark(x.materialize(p, c), p))); } }
    // an ask outside every project (a bot's chat, a room's run, a scratch chat; a linked machine's too) is in Needs you like any other (a swarm's member is
    // not: its swarm's row says what it asks, swarm_need.rs)
    {
      let mut local_proj_idx: Option<HashMap<&str, usize>> = None;
      let mut remote_proj_idx: Option<HashMap<(&str, &str), usize>> = None;
      for &(s, machine) in &states { // (another machine's ask is believed for ACTIVE, as `far_word` has it)
      for id in s.pebble.attention_candidates() {
          let Some(t) = s.threads.get(id) else { continue };
          if t.deleted || s.run_hidden(id) || crate::state::visible::swarm_member(s, id) || !wants_person(s, id) || !(machine.is_empty() || (far_word("needs", false, c.now.saturating_sub(t.activity)) == "needs" && hidden_at(st, id) < t.activity.max(1))) { continue }
          let is_listed = if machine.is_empty() {
              let idx = local_proj_idx.get_or_insert_with(|| {
                  rows.iter().enumerate().filter_map(|(i, p)| p.here.as_deref().map(|h| (h, i))).collect()
              });
              idx.get(t.project.as_str()).is_some_and(|&pi| {
                  if rows[pi].threads.is_empty() {
                      if let Some(ls) = deferred_facts.and_then(|df| df.lazy) {
                          if let Some(cm_idx) = ls.deferred[pi] {
                              let cp = &ls.cm.projects[cm_idx];
                              return cp.threads.iter().any(|ct| cp.thread_id_of(ct) == id);
                          }
                      }
                  }
                  rows[pi].threads.iter().any(|mt| mt.id.as_ref() == id)
              })
          } else {
              let idx = remote_proj_idx.get_or_insert_with(|| {
                  let mut m = HashMap::new();
                  for (i, p) in rows.iter().enumerate() {
                      for (mach, pid) in p.ids.iter() { m.insert((mach.as_str(), pid.as_str()), i); }
                  }
                  m
              });
              idx.get(&(machine, t.project.as_str())).is_some_and(|&pi| {
                  if rows[pi].threads.is_empty() {
                      if let Some(ls) = deferred_facts.and_then(|df| df.lazy) {
                          if let Some(cm_idx) = ls.deferred[pi] {
                              let cp = &ls.cm.projects[cm_idx];
                              return cp.threads.iter().any(|ct| cp.thread_id_of(ct) == id);
                          }
                      }
                  }
                  rows[pi].threads.iter().any(|mt| mt.id.as_ref() == id)
              })
          };
          if is_listed { continue }
          let is_chat = t.project == crate::sidebar::CHATS;
          let place = if is_chat { crate::sidebar::CHATS_TITLE.to_string() } else if let Some(name) = crate::state::botplace::place_name([s], &t.project) { name } else { s.pebble.bot_of_thread(id).and_then(|bid| s.bots_nav.get(bid)).map(|b| b.name.clone()).unwrap_or_else(|| crate::sidebar::NO_PROJECT.into()) };
          if !c.query.is_empty() && !hit(&t.title, c.query) && !hit(&place, c.query) { continue }
          if is_chat && machine.is_empty() { let (mp, tmpls) = move_projs_cache.get_or_insert_with(|| { let p = sorted_move_projects(st); let t = move_project_templates(&p); (p, t) }); needs.push((if want(&MergedThread { machine: Cow::Borrowed(""), id: Cow::Borrowed(id), title: Cow::Borrowed(t.title.as_str()), activity: t.activity, pinned: t.pinned, archived: t.archived, src: Some(s), thread: Some(t), status: Cow::Borrowed("") }, "needs") == "approval" { 0 } else { 1 }, t.activity, chat_row_with_projects(s, c, id, t, mp, Some(tmpls)))); continue }
          let mt = MergedThread { machine: Cow::Borrowed(machine), id: Cow::Borrowed(id), title: Cow::Borrowed(t.title.as_str()), activity: t.activity, pinned: t.pinned, archived: t.archived, src: Some(s), thread: Some(t), status: Cow::Borrowed("") };
          let w = want(&mt, "needs");
          let mark = rows.iter().find(|p| p.machines.iter().any(|m| m["name"] == machine)).map_or_else(|| if machine.is_empty() { Value::Null } else { crate::mirror::mark_of(machine, false) }, |p| mark_of(p, machine));
          let mut r = json!({"id":qid(c.hub,id),"title":t.title,"provider":t.provider,"word":"needs","say":say("needs"),"want":w,"status":"blocked","state":"idle","depth":0,"children":0,"expanded":false,"agents":"",
              "ago":crate::sidebar::ago(c.now,t.activity),"activity":t.activity,"pinned":t.pinned,"machine":machine,"mark":mark,"project":place,"projectKey":"","chat":is_chat,"off":false,"nav":qid(c.hub,id),"glyph":glyph("needs",w)});
          super::home::enrich_sections(&mut r, Some(s), id, "needs", "");
          needs.push((if w == "approval" { 0 } else { 1 }, t.activity, r));
      } } }
    // a wait that is due asks last (an approval, a question and a stop come first): the longest overdue first
    for (p, wait) in rows.iter().zip(&waits_by_proj) { if let Some(w) = wait.as_ref().filter(|w| w.due(c.now)) {
        if !c.query.is_empty() && !hit(&p.name, c.query) { continue }
        needs.push((4, u64::MAX - w.until, wait_due_row(c, p, w))); } }
    needs.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    // a stop's row is two lines like an ask's (its title, then its label, project and age): why it stopped is said once it is the thread on
    // show. Seven rows of three lines pushed everything that waits off the first screen
    { let sel = json!(qid(c.hub, c.selected));
      for (_, _, r) in needs.iter_mut() { if matches!(r["want"].as_str(), Some("failed" | "stopped")) && (c.selected.is_empty() || r["id"] != sel) { if let Some(o) = r.as_object_mut() { o.remove("detail"); o.remove("next"); } } } }
    if !needs.is_empty() { out.push(std::sync::Arc::new(finalize_section(thread_section("needs", "Needs you", needs.into_iter().map(|x| x.2).collect()), c))); }
    // Running: what works now, every project's in one list (the newest first), each row naming its project. With every thread listed
    // (`sidebar.attention` off) they stay under their projects, as before
    let uber = st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|t| !t.is_empty());
    if attention_only(st) {
        let mut running: Vec<(u64, Value)> = vec![];
        for (pi, (p, (sw, wait))) in rows.iter().zip(swarms_by_proj.iter().zip(&waits_by_proj)).enumerate() {
            let ths = facts_of.get(pi);
            let waits = wait.is_some();
            if let Some(ff) = facts_flags {
                if ff[pi].has_running {
                    if let Some(df) = deferred_facts.filter(|df| df.deferred[pi]) {
                        for to in &df.special_ths[pi] {
                            let f = to.as_th();
                            if f.needs || !f.show || f.kid || !live(f.word) || (any_active_snooze && snoozed(&f, c.now)) { continue }
                            if waits && order_only(&f) { continue }
                            if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                            running.push((f.t.activity, with_project_mark(thread_row_with_peering(c.hub, c.now, p, &f, &[], "", Some(&peering_live)), p)));
                        }
                    } else {
                        for &idx in &ff[pi].special_indices {
                            let f = &ths[idx as usize];
                            if f.needs || !f.show || f.kid || !live(f.word) || (any_active_snooze && snoozed(f, c.now)) { continue }
                            if waits && order_only(f) { continue }
                            if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                            running.push((f.t.activity, with_project_mark(thread_row_with_peering(c.hub, c.now, p, f, &[], "", Some(&peering_live)), p)));
                        }
                    }
                }
            } else {
                for f in ths.iter().filter(|f| !f.needs && f.show && !f.kid && live(f.word) && (!any_active_snooze || !snoozed(f, c.now))) {
                    // a thread that only watches its order while the project waits on the fab: the project's row of Waiting stands for it
                    if waits && order_only(f) { continue }
                    if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                    running.push((f.t.activity, with_project_mark(thread_row_with_peering(c.hub, c.now, p, f, &[], "", Some(&peering_live)), p)));
                }
            }
            for x in sw { if x.settled() || x.word() != "running" { continue }
                if !c.query.is_empty() && !hit(x.title(), c.query) && !hit(&p.name, c.query) { continue }
                running.push((x.activity(), with_project_mark(x.materialize(p, c), p))); }
        }
        for (id, t, of_bot) in free_threads(st) {
            let bits = t.pebble_bits;
            if t.deleted || t.archived || st.run_hidden_fast(id, pre_local.has_runs) || ((bits & crate::state::PB_SWARM_MEMBER) != 0 && crate::state::visible::swarm_member(st, id)) { continue }
            let w = status_of_thread_pre(st, id, t, pre_local);
            if w == "needs" || !live(w) || uber == Some(id.as_str()) { continue }
            if any_active_snooze && (bits & crate::state::PB_SNOOZE) != 0 && st.snooze_until.get(id).copied().unwrap_or(0) > c.now { continue }
            if !c.query.is_empty() && !hit(&t.title, c.query) && !hit(of_bot.unwrap_or(crate::sidebar::CHATS_TITLE), c.query) { continue }
            if let Some(name) = of_bot { running.push((t.activity, super::botwork::row(st, c, id, t, name, &Value::Null))); continue }
            let (mp, tmpls) = move_projs_cache.get_or_insert_with(|| { let p = sorted_move_projects(st); let t = move_project_templates(&p); (p, t) });
            running.push((t.activity, chat_row_with_projects(st, c, id, t, mp, Some(tmpls))));
        }
        running.sort_by(|a, b| b.0.cmp(&a.0));
        if !running.is_empty() { out.push(std::sync::Arc::new(finalize_section(thread_section("running", "Running", running.into_iter().map(|x| x.1).collect()), c))); }
    }
    // Recently finished: what completed in the last two days, newest first, each row saying what it did (present/home.rs). The person reads results
    // here without opening every thread; a row leaves by age, not by being settled. Swarm members stay rolled up under their parent swarm, and the
    // section folds by default so finished rows do not crowd active work in the narrow sidebar.
    let mut recent_peek: Vec<Value> = vec![];
    { enum RecentItem<'a> {
          Thread { p: &'a MergedProject<'a>, f: &'a Th<'a>, unread: bool },
          LocalCachedId { p: &'a MergedProject<'a>, pi: usize, id: &'a str, unread: bool },
          Swarm { p: &'a MergedProject<'a>, s: &'a State, machine: &'a str, room: &'a str, nav: &'a crate::state::RoomNav },
          Chat { id: &'a str, t: &'a crate::state::Thread, of_bot: Option<&'a str> },
      }
      let mut recent: Vec<(u64, bool, RecentItem)> = vec![];
      let has_swarms = !st.swarm_of.is_empty();
      let has_unread = states.iter().any(|(s, _)| s.pebble.has_any_autosettle_unread());
      let mut kbuf = String::with_capacity(64);
      let max_recent_age = if has_unread { UNREAD_KEEP } else { super::home::RECENT };
      for (pi, p) in rows.iter().enumerate() {
          if c.now.saturating_sub(p.last_activity) <= max_recent_age {
              if let Some(cached) = deferred_facts.filter(|df| df.deferred[pi]).and_then(|df| df.cached_facts[pi].as_deref()) {
                  let q_empty = c.query.is_empty();
                  let p_hit = !q_empty && hit(&p.name, c.query);
                  if has_unread {
                      for &(act, ref tid) in &cached.unread_recent_cands {
                          if c.now.saturating_sub(act) > UNREAD_KEEP { break }
                          if !q_empty && !p_hit {
                              let title = st.threads.get(tid.as_str()).map(|t| t.title.as_str())
                                  .or_else(|| cached.remote_threads.get(tid.as_str()).map(|rt| rt.title.as_str()))
                                  .unwrap_or("");
                              if !hit(title, c.query) { continue }
                          }
                          recent.push((act.saturating_add(1 << 40), true, RecentItem::LocalCachedId { p, pi, id: tid.as_str(), unread: true }));
                      }
                  }
                  for &(act, ref tid) in &cached.done_recent_cands {
                      if c.now.saturating_sub(act) > super::home::RECENT { break }
                      if !q_empty && !p_hit {
                          let title = st.threads.get(tid.as_str()).map(|t| t.title.as_str())
                              .or_else(|| cached.remote_threads.get(tid.as_str()).map(|rt| rt.title.as_str()))
                              .unwrap_or("");
                          if !hit(title, c.query) { continue }
                      }
                      recent.push((act, false, RecentItem::LocalCachedId { p, pi, id: tid.as_str(), unread: false }));
                  }
              } else {
                  let ths = facts_of.get(pi);
                  for f in ths {
                      // `p.threads` (and thus `ths`) is sorted by `activity` descending: once older than max_recent_age, no remaining thread can be unread or recent.
                      let age = c.now.saturating_sub(f.t.activity);
                      if age > max_recent_age { break }
                      if f.t.archived
                          || (any_active_snooze && snoozed(f, c.now))
                          || f.t.thread.map_or_else(|| has_swarms && st.swarm_of.contains_key(f.t.id.as_ref()), |t| (t.pebble_bits & crate::state::PB_SWARM_MEMBER) != 0)
                      { continue }
                      // a result the person has not read stays (UNREAD_KEEP) and is listed first; a read one leaves after two days
                      let un = has_unread && unread_fast(f, uber, &mut kbuf);
                      if !un && !super::home::is_recent(f.word, f.t.activity, c.now, f.kid) { continue }
                      if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                      recent.push((f.t.activity.saturating_add(if un { 1 << 40 } else { 0 }), un, RecentItem::Thread { p, f, unread: un }));
                  }
              }
          }
          // Keep references until after filtering and paging. A closed section
          // never needs to sort every finished swarm's members or build its JSON.
          let recent_min_last = c.now.saturating_sub(super::home::RECENT);
          swarm_cache.for_each_ended_swarm_since(p, recent_min_last, true, |s, machine, room, nav| {
              if !c.query.is_empty() && !hit(&nav.name, c.query) && !hit(&p.name, c.query) { return }
              recent.push((nav.last, false, RecentItem::Swarm { p, s, machine, room, nav }));
          });
      }
      for (id, t, of_bot) in free_threads(st) {
          if c.now.saturating_sub(t.activity) > super::home::RECENT { continue }
          let bits = t.pebble_bits;
          if t.deleted || t.archived || st.run_hidden_fast(id, pre_local.has_runs) || ((bits & crate::state::PB_SWARM_MEMBER) != 0 && crate::state::visible::swarm_member(st, id)) { continue }
          if !super::home::is_recent(status_of_thread_pre(st, id, t, pre_local), t.activity, c.now, false)
              || (any_active_snooze && (bits & crate::state::PB_SNOOZE) != 0 && st.snooze_until.get(id).copied().unwrap_or(0) > c.now)
          { continue }
          if !c.query.is_empty() && !hit(&t.title, c.query) && !hit(of_bot.unwrap_or(crate::sidebar::CHATS_TITLE), c.query) { continue }
          recent.push((t.activity, false, RecentItem::Chat { id: id.as_str(), t, of_bot }));
      }
      if !recent.is_empty() {
          // folded, it still lists what the person has not read (a result waiting for a look is theirs to act on); the read ones are behind the fold
          let open = c.open.contains("sec:recent") || !c.query.is_empty();
          let un = recent.iter().filter(|x| x.1).count();
          let n = recent.len();
          let mut materialize = |item: RecentItem| -> Value {
              match item {
                  RecentItem::Thread { p, f, unread: is_un } => {
                      let mut r = concise(with_project_mark(thread_row_concise_with(c.hub, c.now, p, f, Some(&peering_live)), p));
                      if is_un { r["unread"] = json!(true); r["label"] = json!("Unread"); }
                      r
                  }
                  RecentItem::LocalCachedId { p, pi, id, unread: is_un } => {
                      let mut fkbuf = String::with_capacity(48);
                      let f = if let Some((df, hit)) = deferred_facts.and_then(|df| df.cached_facts[pi].as_deref().map(|h| (df, h))) {
                          hydrate_cached_th_by_id(st, df.far, hit, id, uber, pre_local, &mut fkbuf)
                      } else {
                          hydrate_local_th_by_id(st, id, uber, pre_local, &mut fkbuf)
                      };
                      let Some(f) = f else { return Value::Null };
                      let ft = f.as_th();
                      let mut r = concise(with_project_mark(thread_row_concise_with(c.hub, c.now, p, &ft, Some(&peering_live)), p));
                      if is_un { r["unread"] = json!(true); r["label"] = json!("Unread"); }
                      r
                  }
                  RecentItem::Swarm { p, s, machine, room, nav } => concise(with_project_mark(json!({
                        "id": qid(c.hub, room), "name": nav.name, "state": nav.state, "members": nav.threads.len(),
                        "working": 0, "monitoring": false, "settled": true,
                        "ago": crate::sidebar::ago(c.now, nav.last), "nav": format!("@room:{room}"),
                        "kind": "swarm", "word": "done", "title": nav.name, "say": "Done", "detail": super::home::swarm_detail(s, &nav.threads),
                        "need": Value::Null, "want": "", "label": "Done", "tone": "ok", "status": "finished", "glyph": "circle-check",
                        "settle": "", "menu": [],
                        "machine": machine, "mark": mark_of(p, machine),
                        "project": p.name, "projectKey": p.key, "off": false, "activity": nav.last
                    }), p)),
                  RecentItem::Chat { id, t, of_bot: Some(name) } => concise(super::botwork::row(st, c, id, t, name, &Value::Null)),
                  RecentItem::Chat { id, t, of_bot: None } => { let (mp, tmpls) = move_projs_cache.get_or_insert_with(|| { let p = sorted_move_projects(st); let t = move_project_templates(&p); (p, t) }); concise(chat_row_with_projects(st, c, id, t, mp, Some(tmpls))) }
              }
          };
          let shown: Vec<Value> = if open {
              if recent.len() > PAGE {
                  recent.select_nth_unstable_by(PAGE, |a, b| b.0.cmp(&a.0));
                  recent.truncate(PAGE);
              }
              recent.sort_by(|a, b| b.0.cmp(&a.0));
              recent.into_iter().map(|x| materialize(x.2)).collect()
          } else if un == 0 {
              vec![]
          } else {
              let mut unread_only: Vec<_> = recent.into_iter().filter(|x| x.1).collect();
              if unread_only.len() > RECENT_FOLDED {
                  unread_only.select_nth_unstable_by(RECENT_FOLDED, |a, b| b.0.cmp(&a.0));
                  unread_only.truncate(RECENT_FOLDED);
              }
              unread_only.sort_by(|a, b| b.0.cmp(&a.0));
              unread_only.into_iter().map(|x| { let mut r = materialize(x.2); if let Some(o) = r.as_object_mut() { for k in ["detail", "next"] { o.remove(k); } } r }).collect()
          };
          // shut with something unread it is "Unread n" (n unread, the first RECENT_FOLDED listed and `more` saying how many are behind
          // it); open, or with nothing unread, "Recently finished n" (without repeating "<n> unread" when every row is unread)
          let news = !open && un > 0;
          let shown = if news { recent_peek = shown; vec![] } else { shown };
          let more = 0;
          let mut sec = json!({"id":"recent","kind":"threads","title":if news { "Unread" } else { "Recently finished" },"count":if news { un } else { n },"fold":true,"open":open,"toggle":"sec:recent",
              "summary":if open && un > 0 && un < n { format!("{un} unread") } else if news { recent_peek.iter().map(|r| text_of(r, "title")).collect::<Vec<_>>().join(", ") } else { String::new() },"summaryTone":if open && un > 0 && un < n { "ok" } else { "" },"more":more});
          sec["rows"] = Value::Array(shown);
          if (un > 0 || st.push_badge > 0) && c.query.is_empty() { sec["headAction"] = mark_all_read(); }
          out.push(std::sync::Arc::new(finalize_section(sec, c)));
      } else if st.push_badge > 0 && c.query.is_empty() {
          // nothing finished lately, but the badge still counts notifications: Unread is one line with its press
          out.push(std::sync::Arc::new(finalize_section(json!({"id":"recent","kind":"note","title":"Unread","count":st.push_badge,"rows":[],"headAction":mark_all_read()}), c)));
      } }
    // Reminders & tasks: what is coming up (the reminders set, the open items of the task board), as the bots' ticker last read them
    { let a = super::home::agenda_section(super::home::agenda(), c.query, c.open.contains("sec:agenda"), |t| qid(c.hub, t)); if !a.is_null() { out.push(std::sync::Arc::new(finalize_section(a, c))); } }
    // Snoozed: what the person put off (a stop, or work they do not want to watch), soonest to wake first. They are rows of Waiting (below, with
    // the projects that wait on the world): one place for everything that is neither the person's move nor an agent's
    let snoozed_rows: Vec<Value> = if !any_active_snooze {
        vec![]
    } else {
      let mut snz: Vec<(u64, Value)> = vec![];
      for (pi, p) in rows.iter().enumerate() {
          let ths = facts_of.get(pi);
          if let Some(ff) = facts_flags {
              for &idx in &ff[pi].special_indices {
                  let f = &ths[idx as usize];
                  if !snoozed(f, c.now) || f.kid { continue }
                  if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                  let mut r = with_project_mark(thread_row_with_peering(c.hub, c.now, p, f, &[], "", Some(&peering_live)), p); let until = snooze_end(f);
                  r["wake"] = json!(format!("{}|off", qid(c.hub, &f.t.id))); r["until"] = json!(until); r["ago"] = json!(crate::sidebar::ago(until, c.now)); r["status"] = json!("snoozed"); r["glyph"] = json!("clock"); r["tone"] = json!(""); r["want"] = json!(""); r["label"] = json!(""); r["snooze"] = json!([]); r["settle"] = json!("");
                  snz.push((until, r));
              }
          } else {
              for f in ths.iter().filter(|f| snoozed(f, c.now) && !f.kid && (f.show || f.needs)) {
                  if !c.query.is_empty() && !hit(&f.t.title, c.query) && !hit(&p.name, c.query) { continue }
                  let mut r = with_project_mark(thread_row_with_peering(c.hub, c.now, p, f, &[], "", Some(&peering_live)), p); let until = snooze_end(f);
                  r["wake"] = json!(format!("{}|off", qid(c.hub, &f.t.id))); r["until"] = json!(until); r["ago"] = json!(crate::sidebar::ago(until, c.now)); r["status"] = json!("snoozed"); r["glyph"] = json!("clock"); r["tone"] = json!(""); r["want"] = json!(""); r["label"] = json!(""); r["snooze"] = json!([]); r["settle"] = json!("");
                  snz.push((until, r));
              }
          }
      }
      for (id, t, of_bot) in free_threads(st) {
        if t.deleted || t.archived || st.run_hidden(id) || crate::state::visible::swarm_member(st, id) { continue }
          let until = st.snooze_until.get(id).copied().unwrap_or(0);
          if until <= c.now || status(st, id) == "needs" { continue }
          if !c.query.is_empty() && !hit(&t.title, c.query) && !hit(of_bot.unwrap_or(crate::sidebar::CHATS_TITLE), c.query) { continue }
          let mut r = if let Some(name) = of_bot { super::botwork::row(st, c, id, t, name, &Value::Null) } else {
              let (mp, tmpls) = move_projs_cache.get_or_insert_with(|| { let p = sorted_move_projects(st); let t = move_project_templates(&p); (p, t) });
              chat_row_with_projects(st, c, id, t, mp, Some(tmpls)) };
          r["wake"] = json!(format!("{}|off", qid(c.hub, id))); r["until"] = json!(until); r["ago"] = json!(crate::sidebar::ago(until, c.now)); r["status"] = json!("snoozed"); r["glyph"] = json!("clock"); r["tone"] = json!(""); r["want"] = json!(""); r["label"] = json!(""); r["snooze"] = json!([]); r["settle"] = json!("");
          snz.push((until, r));
      }
      snz.sort_by(|a, b| a.0.cmp(&b.0));
      snz.into_iter().map(|x| x.1).collect()
    };
    let query_matcher = (!c.query.is_empty()).then(|| crate::sidebar::QueryMatcher::new(c.query));
    // Quick Chats (project-free threads): active unsettled chats (plus pinned or currently open), newest first; search includes settled chats too; omitted when empty
    let mut built_chats: Option<std::sync::Arc<Value>> = None;
    if let Some(cc) = cached_chats {
        if !cc.is_null() {
            out.push(cc);
        }
    } else {
        let mut chats: Vec<(&str, &crate::state::Thread)> = st.pebble.project_threads(crate::sidebar::CHATS).into_iter().flatten()
            .filter_map(|id| st.threads.get(id).map(|t| (id.as_str(), t)))
            .filter(|(id, t)| {
                let bits = t.pebble_bits;
                !t.deleted && !t.archived && !st.run_hidden_fast(id, pre_local.has_runs)
                    && !((bits & crate::state::PB_SWARM_MEMBER) != 0 && crate::state::visible::swarm_member(st, id))
            })
            .filter(|(id, t)| {
                if let Some(qm) = query_matcher.as_ref() {
                    qm.matches(&t.title) || (qm.matches("New chat") && t.title.is_empty())
                } else {
                    if settled_of_thread(t) && !t.pinned && *id != c.selected { return false }
                    if any_active_snooze && (t.pebble_bits & crate::state::PB_SNOOZE) != 0 {
                        let until = st.snooze_until.get(*id).copied().unwrap_or(0);
                        if until > c.now && status_of_thread_pre(st, id, t, pre_local) != "needs" { return false }
                    }
                    true
                }
            })
            .collect();
        chats.sort_by(|(ia, a), (ib, b)| {
            b.pinned.cmp(&a.pinned)
                .then_with(|| if a.pinned && b.pinned { a.pinned_at.cmp(&b.pinned_at) } else { std::cmp::Ordering::Equal })
                .then_with(|| b.activity.max(b.created).cmp(&a.activity.max(a.created)))
                .then_with(|| ia.cmp(ib))
        });
        if !chats.is_empty() {
            let (move_projs, tmpls) = move_projs_cache.get_or_insert_with(|| { let p = sorted_move_projects(st); let t = move_project_templates(&p); (p, t) });
            let rows: Vec<Value> = chats.into_iter().map(|(id, t)| chat_row_with_projects(st, c, id, t, move_projs, Some(tmpls))).collect();
            let sec = std::sync::Arc::new(finalize_section(thread_section("chats", crate::sidebar::CHATS_TITLE, rows), c));
            if c.query.is_empty() {
                built_chats = Some(std::sync::Arc::clone(&sec));
            }
            out.push(sec);
        } else if c.query.is_empty() {
            built_chats = Some(std::sync::Arc::new(Value::Null));
        }
    }
    // the projects: pinned, the bench (Recent), by group, all the rest, quiet.
    // Classify projects first and materialize full `project_row` JSON lazily only for open sections
    // (or when searching / containing the selected thread), skipping ~60 folded projects in All/Quiet/Groups.
    struct ProjItem<'a> {
        pi: usize,
        p: &'a MergedProject<'a>,
        ths: &'a [Th<'a>],
        sw: &'a [SwarmRef<'a>],
        rooms: Vec<RoomRef<'a>>,
        wait: Option<&'a Wait>,
        gid: String,
        settle_ready: bool,
        pflags: Option<&'a ProjFlags>,
    }
    let (all_arc, groups_list_arc) = groups_cached(st, rows, &lookups);
    let all = all_arc.as_ref();
    let groups_list = groups_list_arc.as_slice();
    let folders = folders_by_project(st);
    let folder_of_thread: HashMap<&str, &str> = if folders.is_empty() {
        HashMap::new()
    } else {
        st.settings_prefix(FOLDER_OF)
            .filter_map(|(k, v)| (!v.is_empty()).then(|| k.strip_prefix(FOLDER_OF).map(|tid| (tid, v.as_str()))).flatten())
            .collect()
    };
    let held: String = if c.selected.is_empty() {
        String::new()
    } else if let Some(ff) = facts_flags {
        rows.iter().zip(ff)
            .find(|(_, pf)| pf.selected_idx.is_some())
            .map(|(p, _)| p.key.to_string())
            .unwrap_or_default()
    } else if let Some(sel_proj) = st.threads.get(c.selected).map(|t| t.project.as_str()) {
        rows.iter().enumerate()
            .find(|(pi, p)| p.here.as_deref() == Some(sel_proj) && facts_of.get(*pi).iter().any(|f| f.t.id == c.selected))
            .map(|(_, p)| p.key.to_string())
            .unwrap_or_default()
    } else {
        rows.iter().enumerate().find(|(pi, _)| facts_of.get(*pi).iter().any(|f| f.t.id == c.selected)).map(|(_, p)| p.key.to_string()).unwrap_or_default()
    };
    let every_mode = !attention_only(st);
    #[cfg(test)]
    let cache_eligible = c.query.is_empty() && !proj_row_cache_disabled();
    #[cfg(not(test))]
    let cache_eligible = c.query.is_empty();
    let proj_scope_key = cache_eligible.then(|| {
        ProjRowScopeKey {
            st_ptr: st as *const State as usize,
            state_id: st.state_id.0,
            proj_sidebar_global_rev: st.proj_sidebar_global_rev,
            hub: c.hub.to_string(),
            every: every_mode,
            hw_gen: hw_cache_gen(),
            peering_live: peering_live.clone(),
        }
    });
    let scope_warm_for_call = if let Some(skey) = proj_scope_key.as_ref() {
        if let Ok(mut g) = proj_row_cache().lock() {
            if let Some(pos) = g.iter().position(|sc| sc.key == *skey) {
                let last = g.len() - 1;
                if pos != last {
                    let sc = g.remove(pos);
                    g.push(sc);
                }
                true
            } else {
                // 2-hit scope admission (once per `build_with`): arm the new scope without
                // deep-cloning rows on the first cold pass so global misses never regress.
                // Replace any stale scope for the same `(st_ptr, state_id, hub)` first so
                // `hub: ""` (`data.sidebar.sections`) and `hub: "local"` (`rpc.view.update`)
                // stay warm side by side without evicting each other.
                if let Some(stale) = g.iter().position(|sc| {
                    sc.key.st_ptr == skey.st_ptr
                        && sc.key.state_id == skey.state_id
                        && sc.key.hub == skey.hub
                }) {
                    g.remove(stale);
                }
                while g.len() >= PROJ_ROW_CACHE_SCOPES {
                    g.remove(0);
                }
                g.push(ProjRowCacheScope { key: skey.clone(), rows: crate::state::FastMap::default(), sections: crate::state::FastMap::default() });
                false
            }
        } else {
            false
        }
    } else {
        false
    };
    let apply_settle_ready = |row: &mut Value, it: &ProjItem<'_>| {
        if it.settle_ready {
            row["settleReady"] = json!(true);
            row["settle"] = json!(it.p.key);
            row["settleAction"] = json!("project-archive");
        }
    };
    let query_limit = if every_mode { PAGE } else { UNDER };
    let deferred_query_cache: std::cell::RefCell<crate::state::FastMap<usize, Vec<ThOwned<'_>>>> = Default::default();
    let render_item_with_vu = |it: &ProjItem<'_>, is_held: bool, vu_out: Option<&mut u64>, base_meta_out: Option<&mut ProjRowBaseMeta>| -> Value {
        if let Some(df) = deferred_facts.filter(|df| df.deferred[it.pi]) {
            let no_folders = folders.get(it.p.key.as_ref()).map_or(true, Vec::is_empty) || folder_of_thread.is_empty();
            let sel_th_opt = if is_held {
                df.selected_th.as_ref().filter(|(spi, _)| *spi == it.pi).map(|(_, to)| to)
            } else {
                None
            };
            let every_sel_special = every_mode && sel_th_opt.is_some_and(|sel| {
                let done_open_req = !c.open.is_empty() && c.open.contains(&format!("proj-done:{}", it.p.key));
                sel.kid || sel.t.archived || (!done_open_req && is_done_fold(&sel.as_th()))
            });
            let proj_snooze = if it.p.ids.len() == 1 && it.p.here.is_some() {
                it.p.here.as_deref().is_some_and(|pid| local_snoozed_projs.contains(pid))
            } else {
                any_active_snooze
            };
            // look_up_facts already rejects snoozes here and on contributing peers.
            // A snooze elsewhere must not send remote matches to the local-only fallback.
            if let Some(qm) = query_matcher.as_ref() {
                // Fast query path for deferred projects: reuse bounded matches memoized during
                // the project-filter pass (O(1), zero second scan) or scan once if project/room/swarm matched.
                let mut matched_owned = deferred_query_cache
                    .borrow_mut()
                    .remove(&it.pi)
                    .unwrap_or_else(|| hydrate_deferred_query_matches_base(st, df, it.pi, it.p, qm, c.now, query_limit));
                append_selected_parent_if_held(st, df, &mut matched_owned, is_held, c.selected);
                let mini_ths: Vec<Th<'_>> = matched_owned.iter().map(ThOwned::as_th).collect();
                return project_row_with_vu(
                    st, c, it.p, &mini_ths, it.sw, &it.rooms, it.wait, &it.gid, groups_list, &folders, &folder_of_thread,
                    Some(&peering_live), &lookups, false, it.pflags, is_held, vu_out, Some(df.listed_counts[it.pi]), base_meta_out, Some(qm),
                );
            }
            if c.query.is_empty() && !proj_snooze && (no_folders || !every_mode) && !every_sel_special {
                if let Some(base_pf) = it.pflags {
                    let mut fkbuf = String::with_capacity(48);
                    let mut mini_owned: Vec<ThOwned<'_>> = Vec::with_capacity(df.special_ths[it.pi].len() + if every_mode { PAGE * 2 + 4 } else { 4 });
                    let mut id_to_idx: crate::state::FastMap<String, u32> = Default::default();
                    fn push_th<'b>(mini_owned: &mut Vec<ThOwned<'b>>, id_to_idx: &mut crate::state::FastMap<String, u32>, to: ThOwned<'b>) -> u32 {
                        if let Some(&existing) = id_to_idx.get(to.t.id.as_ref()) {
                            return existing;
                        }
                        let idx = mini_owned.len() as u32;
                        id_to_idx.insert(to.t.id.as_ref().to_string(), idx);
                        mini_owned.push(to);
                        idx
                    }
                    let mut pf_mini = ProjFlags {
                        has_needs: base_pf.has_needs,
                        has_running: base_pf.has_running,
                        has_shows_unsnoozed: base_pf.has_shows_unsnoozed,
                        special_count: base_pf.special_count,
                        running_count_unsnoozed: base_pf.running_count_unsnoozed,
                        needs_count_unsnoozed: base_pf.needs_count_unsnoozed,
                        selected_idx: None,
                        special_indices: Vec::with_capacity(df.special_ths[it.pi].len()),
                        max_activity: base_pf.max_activity,
                        threads_desc: base_pf.threads_desc,
                        unarchived_count: base_pf.unarchived_count,
                        every_active_count: base_pf.every_active_count,
                        every_done_count: base_pf.every_done_count,
                        every_pinned_active: Vec::new(),
                        every_unpinned_active: Vec::new(),
                        every_done_indices: Vec::new(),
                    };
                    for to in &df.special_ths[it.pi] {
                        let clone_to = ThOwned {
                            t: MergedThread {
                                machine: match &to.t.machine { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                                id: match &to.t.id { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                                title: match &to.t.title { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                                activity: to.t.activity,
                                pinned: to.t.pinned,
                                archived: to.t.archived,
                                src: to.t.src,
                                thread: to.t.thread,
                                status: match &to.t.status { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                            },
                            word: to.word,
                            show: to.show,
                            needs: to.needs,
                            kid: to.kid,
                            settled: to.settled,
                        };
                        let idx = push_th(&mut mini_owned, &mut id_to_idx, clone_to);
                        pf_mini.special_indices.push(idx);
                    }
                    // When this project has task folders (in attention-only mode), hydrate ONLY the
                    // threads filed into those folders instead of re-hydrating all 5,000 project threads.
                    if !no_folders {
                        if let Some(proj_folders) = folders.get(it.p.key.as_ref()) {
                            let mut filed_cands: Vec<(u64, &str)> = Vec::new();
                            for (&tid, &fid) in &folder_of_thread {
                                if !proj_folders.iter().any(|pf| pf.id == fid) { continue }
                                if id_to_idx.contains_key(tid) { continue }
                                if let Some(t) = st.threads.get(tid) {
                                    if it.p.here.as_deref() == Some(t.project.as_str())
                                        && !t.deleted
                                        && !t.archived
                                        && !t.pinned
                                        && (t.pebble_bits & crate::state::PB_RUN) == 0
                                        && !crate::state::is_mail_run_id(tid)
                                    {
                                        filed_cands.push((t.activity.max(t.created), tid));
                                    }
                                }
                            }
                            filed_cands.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
                            for (_, tid) in filed_cands {
                                if let Some(to) = hydrate_local_th_by_id(st, tid, df.uber_local, &df.pre_local, &mut fkbuf) {
                                    if listed_pre(&to.as_th(), df.pre_local.has_pagehost) {
                                        push_th(&mut mini_owned, &mut id_to_idx, to);
                                    }
                                }
                            }
                        }
                    }
                    if every_mode {
                        if let Some(hit) = df.cached_facts[it.pi].as_deref() {
                            let ep = &hit.every_pinned_thread_ids;
                            let eu = &hit.every_unpinned_thread_ids;
                            let ed = &hit.every_done_thread_ids;
                            pf_mini.every_pinned_active.reserve(ep.len());
                            for tid in ep {
                                if let Some(to) = hydrate_cached_th_by_id(st, df.far, hit, tid, df.uber_local, &df.pre_local, &mut fkbuf) {
                                    let idx = push_th(&mut mini_owned, &mut id_to_idx, to);
                                    pf_mini.every_pinned_active.push(idx);
                                }
                            }
                            pf_mini.every_unpinned_active.reserve(eu.len());
                            for tid in eu {
                                if let Some(to) = hydrate_cached_th_by_id(st, df.far, hit, tid, df.uber_local, &df.pre_local, &mut fkbuf) {
                                    let idx = push_th(&mut mini_owned, &mut id_to_idx, to);
                                    pf_mini.every_unpinned_active.push(idx);
                                }
                            }
                            let done_open_req = !c.open.is_empty() && c.open.contains(&format!("proj-done:{}", it.p.key));
                            if done_open_req {
                                pf_mini.every_done_indices.reserve(ed.len());
                                for tid in ed {
                                    if let Some(to) = hydrate_cached_th_by_id(st, df.far, hit, tid, df.uber_local, &df.pre_local, &mut fkbuf) {
                                        let idx = push_th(&mut mini_owned, &mut id_to_idx, to);
                                        pf_mini.every_done_indices.push(idx);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(sel) = sel_th_opt {
                        let clone_sel = ThOwned {
                            t: MergedThread {
                                machine: match &sel.t.machine { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                                id: match &sel.t.id { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                                title: match &sel.t.title { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                                activity: sel.t.activity,
                                pinned: sel.t.pinned,
                                archived: sel.t.archived,
                                src: sel.t.src,
                                thread: sel.t.thread,
                                status: match &sel.t.status { Cow::Borrowed(s) => Cow::Borrowed(*s), Cow::Owned(s) => Cow::Owned(s.clone()) },
                            },
                            word: sel.word,
                            show: sel.show,
                            needs: sel.needs,
                            kid: sel.kid,
                            settled: sel.settled,
                        };
                        let sidx = push_th(&mut mini_owned, &mut id_to_idx, clone_sel);
                        pf_mini.selected_idx = Some(sidx);
                        // Ensure `nest_on_show` can find the parent thread in O(1) if `c.selected` is a subthread.
                        let par = crate::sidebar::shown_parent(st, c.selected);
                        if !par.is_empty() && !id_to_idx.contains_key(par) {
                            if let Some((pk, pt)) = st.threads.get_key_value(par) {
                                if it.p.here.as_deref() == Some(pt.project.as_str())
                                    && !pt.deleted
                                    && (pt.pebble_bits & crate::state::PB_RUN) == 0
                                    && !crate::state::is_mail_run_id(pk)
                                {
                                    let mt = MergedThread {
                                        machine: Cow::Borrowed(""),
                                        id: Cow::Borrowed(pk.as_str()),
                                        title: Cow::Borrowed(pt.title.as_str()),
                                        activity: pt.activity.max(pt.created),
                                        pinned: pt.pinned,
                                        archived: pt.archived,
                                        src: Some(st),
                                        thread: Some(pt),
                                        status: Cow::Borrowed(""),
                                    };
                                    let (listed, word, show, needs, kid, settled) = {
                                        let f = facts_here_fast_pre(&mt, df.uber_local, Some(&df.pre_local), &mut fkbuf);
                                        (listed_pre(&f, df.pre_local.has_pagehost), f.word, f.show, f.needs, f.kid, f.settled)
                                    };
                                    if listed {
                                        push_th(&mut mini_owned, &mut id_to_idx, ThOwned { t: mt, word, show, needs, kid, settled });
                                    }
                                }
                            }
                        }
                    }
                    let mini_ths: Vec<Th<'_>> = mini_owned.iter().map(ThOwned::as_th).collect();
                    return project_row_with_vu(
                        st, c, it.p, &mini_ths, it.sw, &it.rooms, it.wait, &it.gid, groups_list, &folders, &folder_of_thread,
                        Some(&peering_live), &lookups, proj_snooze, Some(&pf_mini), is_held, vu_out, Some(df.listed_counts[it.pi]), base_meta_out, query_matcher.as_ref(),
                    );
                }
            }
            if it.p.threads.is_empty() {
                if let Some(ls) = df.lazy {
                    if let Some(cm_idx) = ls.deferred[it.pi] {
                        let owned_threads = ls.cm.hydrate_local_project_threads(cm_idx, st);
                        let (ths_local, pf_local) = build_local_project_facts(&owned_threads, df.uber_local, &df.pre_local, every_mode, c.selected);
                        return project_row_with_vu(
                            st, c, it.p, &ths_local, it.sw, &it.rooms, it.wait, &it.gid, groups_list, &folders, &folder_of_thread,
                            Some(&peering_live), &lookups, proj_snooze, Some(&pf_local), is_held, vu_out, None, base_meta_out, query_matcher.as_ref(),
                        );
                    }
                }
            }
            let (ths_local, pf_local) = build_local_project_facts(&it.p.threads, df.uber_local, &df.pre_local, every_mode, c.selected);
            return project_row_with_vu(
                st, c, it.p, &ths_local, it.sw, &it.rooms, it.wait, &it.gid, groups_list, &folders, &folder_of_thread,
                Some(&peering_live), &lookups, proj_snooze, Some(&pf_local), is_held, vu_out, None, base_meta_out, query_matcher.as_ref(),
            );
        }
        project_row_with_vu(
            st, c, it.p, it.ths, it.sw, &it.rooms, it.wait, &it.gid, groups_list, &folders, &folder_of_thread,
            Some(&peering_live), &lookups, any_active_snooze, it.pflags, is_held, vu_out, None, base_meta_out, query_matcher.as_ref(),
        )
    };
    let build_proj_section = |sec_id: &str, items: &[&ProjItem<'_>], header: ProjSectionHeaderKey, build_value: &mut dyn FnMut(Vec<Value>) -> Value| -> std::sync::Arc<Value> {
        let Some(skey) = proj_scope_key.as_ref().filter(|_| scope_warm_for_call) else {
            let rows_vec: Vec<Value> = items.iter().map(|it| {
                let is_held = !held.is_empty() && it.p.key == held;
                let mut row = render_item_with_vu(it, is_held, None, None);
                apply_settle_ready(&mut row, it);
                row
            }).collect();
            return std::sync::Arc::new(finalize_section(build_value(rows_vec), c));
        };
        if items.is_empty() {
            if let Ok(g) = proj_row_cache().lock() {
                if let Some(sc) = g.iter().rev().find(|sc| sc.key == *skey) {
                    if let Some(csec) = sc.sections.get(sec_id) {
                        if csec.header == header && csec.row_keys.is_empty() {
                            #[cfg(test)]
                            PROJ_SECTION_CACHE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            return std::sync::Arc::clone(&csec.value);
                        }
                    }
                }
            }
            let sec_arc = std::sync::Arc::new(finalize_section(build_value(Vec::new()), c));
            if let Ok(mut g) = proj_row_cache().lock() {
                if let Some(sc) = g.iter_mut().rev().find(|sc| sc.key == *skey) {
                    if sc.sections.len() >= PROJ_SECTION_CACHE_MAX && !sc.sections.contains_key(sec_id) {
                        sc.sections.clear();
                    }
                    sc.sections.insert(sec_id.to_string(), CachedProjSection {
                        header,
                        row_keys: Vec::new(),
                        value: std::sync::Arc::clone(&sec_arc),
                    });
                }
            }
            return sec_arc;
        }
        struct SlotMeta {
            proj_rev: u64,
            done_open_req: bool,
            sw_sig: (u64, u64),
            selected: String,
            running_count: usize,
            machines_sig: u64,
            far_rev_sig: u64,
            listed_total: usize,
            is_quiet: bool,
            made_quiet: bool,
        }
        let mut metas: Vec<Option<SlotMeta>> = Vec::with_capacity(items.len());
        let mut any_cacheable = false;
        let mut all_cacheable = true;
        let mut done_kbuf = String::with_capacity(32);
        for it in items {
            let is_held = !held.is_empty() && it.p.key == held;
            let proj_has_local_snooze = it.p.here.as_deref().is_some_and(|pid| local_snoozed_projs.contains(pid));
            let cacheable = it.wait.is_none() && !it.p.key.is_empty() && !proj_has_local_snooze;
            let meta = cacheable.then(|| {
                let done_open_req = if every_mode && !c.open.is_empty() {
                    done_kbuf.clear();
                    done_kbuf.push_str("proj-done:");
                    done_kbuf.push_str(it.p.key.as_ref());
                    c.open.contains(done_kbuf.as_str())
                } else {
                    false
                };
                let sw_sig = rooms_sig(swarm_refs_sig(it.sw)?, &it.rooms);
                let proj_rev = it.p.here.as_deref().map_or(0, |pid| st.proj_sidebar_rev(pid));
                let local_only_row = it.p.ids.len() == 1 && it.p.machines.len() <= 1 && it.p.here.is_some();
                let far_rev_sig = if local_only_row {
                    0
                } else {
                    project_far_rev_sig_states(it.p, &states, &states_snooze)?
                };
                let machines_sig = if local_only_row {
                    0
                } else {
                    machines_and_ids_sig(it.p)
                };
                let listed_total = deferred_facts
                    .filter(|df| df.deferred[it.pi])
                    .map_or(it.ths.len(), |df| df.listed_counts[it.pi]);
                Some(SlotMeta {
                    proj_rev,
                    done_open_req,
                    sw_sig,
                    selected: if is_held { c.selected.to_string() } else { String::new() },
                    running_count: it.pflags.map_or(0, |pf| pf.running_count_unsnoozed),
                    machines_sig,
                    far_rev_sig,
                    listed_total,
                    is_quiet: lookups.is_quiet(it.p, c.now),
                    made_quiet: lookups.made_quiet(it.p),
                })
            }).flatten();
            if meta.is_some() { any_cacheable = true; } else { all_cacheable = false; }
            metas.push(meta);
        }
        let mut out_rows: Vec<Option<Value>> = (0..items.len()).map(|_| None).collect();
        let mut row_vers: Vec<u64> = vec![0; items.len()];
        let mut to_store: Vec<(String, CachedProjRow)> = Vec::new();
        if any_cacheable {
            if let Ok(mut g) = proj_row_cache().lock() {
                if let Some(sc) = g.iter_mut().rev().find(|sc| sc.key == *skey) {
                    let mut all_hit = all_cacheable;
                    for (i, (it, meta_opt)) in items.iter().zip(&metas).enumerate() {
                        let Some(meta) = meta_opt else {
                            all_hit = false;
                            continue;
                        };
                        if let Some(entry) = sc.rows.get_mut(it.p.key.as_ref()) {
                            if entry.proj_rev == meta.proj_rev
                                && entry.fold_requested == (lookups.folded_at(&it.p.key) > 0)
                                && entry.done_open_req == meta.done_open_req
                                && entry.selected == meta.selected
                                && entry.machines_sig == meta.machines_sig
                                && entry.far_rev_sig == meta.far_rev_sig
                                && c.now >= entry.valid_from
                            {
                                if entry.running_count == meta.running_count
                                    && entry.last_activity == it.p.last_activity
                                    && entry.sw_sig == meta.sw_sig
                                    && c.now < entry.valid_until
                                {
                                    row_vers[i] = entry.row_ver;
                                    continue;
                                } else if c.now < entry.base_valid_until
                                    && entry.listed_total == meta.listed_total
                                    && entry.was_quiet == meta.is_quiet
                                    && entry.was_made_quiet == meta.made_quiet
                                    && (meta.selected.is_empty()
                                        || !st.threads.get(meta.selected.as_str()).is_some_and(|t| {
                                            (t.pebble_bits & crate::state::PB_LIVE_SWARM_MEMBER) != 0
                                        }))
                                {
                                    // Swarm-only or `last_activity`-only change: patch the cached project row
                                    // in place instead of rebuilding all thread rows, menus, and move targets.
                                    #[cfg(test)]
                                    PROJ_ROW_SWARM_PATCH_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    let mut sw_vu = u64::MAX;
                                    let mut sw_running = 0usize;
                                    let mut sw_needs = 0usize;
                                    let mut sw_unfolded_len = 0usize;
                                    let mut live: Vec<Value> = Vec::new();
                                    for x in it.sw {
                                        if x.nav.last > 0 {
                                            let t1 = sec_ago_next_change(c.now, x.nav.last);
                                            if t1 > c.now && t1 < sw_vu { sw_vu = t1; }
                                        }
                                        let t2 = x.activity().saturating_add(crate::sidebar::SWARM_STALE);
                                        if t2 > c.now && t2 < sw_vu { sw_vu = t2; }
                                        if !x.settled() {
                                            let w = x.word();
                                            if w == "running" { sw_running += 1; }
                                            if matches!(w, "needs" | "failed") { sw_needs += 1; }
                                            let is_unfolded = w == "running" || (w == "idle" && c.now.saturating_sub(x.activity()) < crate::sidebar::SWARM_STALE);
                                            if is_unfolded { sw_unfolded_len += 1; }
                                            if is_unfolded && !entry.folded { live.push(x.materialize(it.p, c)); }
                                        }
                                    }
                                    let mut new_base_vu = entry.base_valid_until;
                                    if entry.last_activity != it.p.last_activity && it.p.last_activity > 0 {
                                        let t1 = sec_day_next_change(c.now, it.p.last_activity);
                                        if t1 > c.now && t1 < new_base_vu { new_base_vu = t1; }
                                        let t2 = it.p.last_activity.saturating_add(QUIET);
                                        if t2 > c.now && t2 < new_base_vu { new_base_vu = t2; }
                                    }
                                    if let Some(o) = entry.value.as_object_mut() {
                                        o.insert("swarms".into(), Value::Array(live));
                                        o.insert("rooms".into(), Value::Array(if entry.folded { vec![] } else { it.rooms.iter().map(|x| x.materialize(it.p, c)).collect() }));
                                        o.insert("running".into(), Value::from(meta.running_count + sw_running));
                                        o.insert("needsCount".into(), Value::from(entry.needs_base + sw_needs));
                                        let under = entry.under_base + sw_unfolded_len + it.rooms.len();
                                        if under > 0 {
                                            o.insert("fold".into(), Value::String("project-fold".into()));
                                            o.insert("folded".into(), Value::Bool(entry.folded));
                                            o.insert("under".into(), Value::from(under));
                                        } else {
                                            o.insert("fold".into(), Value::String(String::new()));
                                            o.insert("folded".into(), Value::Bool(false));
                                            o.insert("under".into(), Value::from(0u64));
                                        }
                                        if entry.last_activity != it.p.last_activity {
                                            o.insert("lastActivity".into(), json!(it.p.last_activity));
                                            o.insert("age".into(), Value::String(age(c.now, it.p.last_activity)));
                                        }
                                    }
                                    entry.row_ver = next_proj_row_ver();
                                    entry.last_activity = it.p.last_activity;
                                    entry.sw_sig = meta.sw_sig;
                                    entry.running_count = meta.running_count;
                                    entry.running_base = meta.running_count;
                                    entry.valid_from = c.now;
                                    entry.valid_until = new_base_vu.min(sw_vu);
                                    entry.base_valid_until = new_base_vu;
                                    row_vers[i] = entry.row_ver;
                                    continue;
                                }
                            }
                        }
                        all_hit = false;
                    }
                    if all_hit {
                        if let Some(csec) = sc.sections.get(sec_id) {
                            if csec.header == header
                                && csec.row_keys.len() == items.len()
                                && csec.row_keys.iter().enumerate().all(|(i, &(rv, sr))| rv == row_vers[i] && sr == items[i].settle_ready)
                            {
                                #[cfg(test)]
                                PROJ_SECTION_CACHE_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                return std::sync::Arc::clone(&csec.value);
                            }
                        }
                    }
                    // Section miss: clone only the cache-hit project rows of this section.
                    for (i, it) in items.iter().enumerate() {
                        if row_vers[i] != 0 {
                            if let Some(entry) = sc.rows.get(it.p.key.as_ref()) {
                                let mut row = entry.value.clone();
                                apply_settle_ready(&mut row, it);
                                out_rows[i] = Some(row);
                            } else {
                                row_vers[i] = 0;
                            }
                        }
                    }
                }
            }
        }
        for (i, (it, meta_opt)) in items.iter().zip(&metas).enumerate() {
            if out_rows[i].is_some() { continue; }
            let is_held = !held.is_empty() && it.p.key == held;
            let far_vu = deferred_facts.map_or(u64::MAX, |df| df.far_valid_untils[it.pi]);
            let mut vu = far_vu;
            let mut base_meta = ProjRowBaseMeta {
                base_valid_until: far_vu,
                running_base: 0,
                needs_base: 0,
                under_base: 0,
                folded: false,
                listed_total: 0,
                was_quiet: false,
                was_made_quiet: false,
            };
            let mut row = render_item_with_vu(it, is_held, meta_opt.as_ref().map(|_| &mut vu), meta_opt.as_ref().map(|_| &mut base_meta));
            if let Some(meta) = meta_opt {
                let ver = next_proj_row_ver();
                row_vers[i] = ver;
                to_store.push((it.p.key.to_string(), CachedProjRow {
                    row_ver: ver,
                    proj_rev: meta.proj_rev,
                    last_activity: it.p.last_activity,
                    fold_requested: lookups.folded_at(&it.p.key) > 0,
                    done_open_req: meta.done_open_req,
                    sw_sig: meta.sw_sig,
                    selected: meta.selected.clone(),
                    running_count: meta.running_count,
                    machines_sig: meta.machines_sig,
                    far_rev_sig: meta.far_rev_sig,
                    valid_from: c.now,
                    valid_until: vu,
                    base_valid_until: base_meta.base_valid_until,
                    running_base: base_meta.running_base,
                    needs_base: base_meta.needs_base,
                    under_base: base_meta.under_base,
                    folded: base_meta.folded,
                    listed_total: base_meta.listed_total,
                    was_quiet: base_meta.was_quiet,
                    was_made_quiet: base_meta.was_made_quiet,
                    value: row.clone(),
                }));
            }
            apply_settle_ready(&mut row, it);
            out_rows[i] = Some(row);
        }
        let rows_vec: Vec<Value> = out_rows.into_iter().map(|r| r.unwrap()).collect();
        let sec_arc = std::sync::Arc::new(finalize_section(build_value(rows_vec), c));
        let can_cache_sec = all_cacheable && row_vers.iter().all(|&v| v != 0);
        if !to_store.is_empty() || can_cache_sec {
            if let Ok(mut g) = proj_row_cache().lock() {
                if let Some(sc) = g.iter_mut().rev().find(|sc| sc.key == *skey) {
                    if !to_store.is_empty() {
                        if sc.rows.len() + to_store.len() > PROJ_ROW_CACHE_MAX {
                            sc.rows.clear();
                            sc.sections.clear();
                        }
                        for (k, v) in to_store {
                            sc.rows.insert(k, v);
                        }
                    }
                    if can_cache_sec {
                        if sc.sections.len() >= PROJ_SECTION_CACHE_MAX && !sc.sections.contains_key(sec_id) {
                            sc.sections.clear();
                        }
                        let row_keys: Vec<(u64, bool)> = row_vers.iter().zip(items.iter()).map(|(&rv, it)| (rv, it.settle_ready)).collect();
                        sc.sections.insert(sec_id.to_string(), CachedProjSection {
                            header,
                            row_keys,
                            value: std::sync::Arc::clone(&sec_arc),
                        });
                    }
                }
                let mut total: usize = g.iter().map(|sc| sc.rows.len()).sum();
                while g.len() > 1 && total > PROJ_ROW_CACHE_TOTAL_MAX {
                    total -= g.remove(0).rows.len();
                }
            }
        }
        sec_arc
    };
    let materialize_waiting = |it: &ProjItem<'_>| -> Value {
        let is_held = !held.is_empty() && it.p.key == held;
        let mut row = render_item_with_vu(it, is_held, None, None);
        apply_settle_ready(&mut row, it);
        row
    };
    let (mut pinned, mut active, mut quiet): (Vec<(u64, ProjItem)>, Vec<(u64, ProjItem)>, Vec<ProjItem>) = (vec![], vec![], vec![]);
    let mut waiting: Vec<(u64, Value)> = vec![];
    let mut rest: Vec<(String, ProjItem)> = vec![];
    let mut groups: Vec<(String, String, Vec<ProjItem>)> = vec![];
    for (pi, (p, (sw, wait))) in rows.iter().zip(swarms_by_proj.iter().zip(&waits_by_proj)).enumerate() {
        let ths = facts_of.get(pi);
        let rooms = swarm_cache.rooms_of(p);
        if let Some(qm) = query_matcher.as_ref() {
            if !hit(&p.name, c.query) && sw.is_empty() && !rooms.iter().any(|r| hit(&r.nav.name, c.query)) {
                let has_thread_hit = if let Some(df) = deferred_facts.filter(|df| df.deferred[pi]) {
                    let matched = hydrate_deferred_query_matches_base(st, df, pi, p, qm, c.now, query_limit);
                    let any = !matched.is_empty();
                    if any {
                        deferred_query_cache.borrow_mut().insert(pi, matched);
                    }
                    any
                } else {
                    ths.iter().any(|f| qm.matches(&f.t.title))
                };
                if !has_thread_hit { continue }
            }
        }
        let gid = all.of_project_with(p, &lookups);
        let wait_ref = wait.as_ref();
        let pin = lookups.pinned_at(&p.key);
        let has_unfolded_sw = sw.iter().any(|x| !x.settled() && (x.word() == "running" || (x.word() == "idle" && c.now.saturating_sub(x.activity()) < crate::sidebar::SWARM_STALE)));
        let shows = has_unfolded_sw
            || wait_ref.is_some_and(|w| w.due(c.now))
            || match (facts_flags, any_active_snooze) {
                (Some(ff), false) => ff[pi].has_shows_unsnoozed,
                (Some(ff), true) if !ff[pi].has_shows_unsnoozed => false,
                _ => ths.iter().any(|f| (!any_active_snooze || !snoozed(f, c.now)) && ((f.show && !f.kid) || f.needs || matches!(f.word, "running" | "monitoring" | "limit"))),
            };
        let settle_ready = !shows && pin == 0 && wait_ref.is_none() && !lookups.is_quiet(p, c.now) && p.last_activity > 0 && p.last_activity.saturating_add(SETTLE_AFTER) <= c.now && lookups.visited_at(p).saturating_add(ACTIVE) <= c.now;
        let item = ProjItem { pi, p, ths, sw: sw.as_slice(), rooms, wait: wait_ref, gid, settle_ready, pflags: facts_flags.map(|ff| &ff[pi]) };
        if pin > 0 { pinned.push((pin, item)); continue }
        // a project that waits on the world is in Waiting, the soonest to ask first (one with no date last, the longest wait first); it stays
        // there while the person is in it, so no row moves under the pointer. One whose wait is due has left it: its row of Needs you is the
        // one place that says so, and the project itself is on the bench (it has something for the person)
        if let Some(w) = wait_ref.filter(|w| !w.due(c.now) || !c.query.is_empty()) {
            let mut row = materialize_waiting(&item);
            row["kind"] = json!("project");
            // one line each: nothing is listed under a project that waits but the thread on show (what runs or asks in it is in Running and Needs you)
            let sel = json!(qid(c.hub, c.selected));
            if let Some(t) = row["threads"].as_array_mut() { t.retain(|x| x["id"] == sel); }
            for k in ["folders", "done", "swarms", "rooms"] { if row[k].is_array() { row[k] = json!([]); } }
            row["running"] = json!(0); row["needsCount"] = json!(0);
            row["doneCount"] = json!(0); row["fold"] = json!(""); row["folded"] = json!(false); row["under"] = json!(0);
            waiting.push((if w.until == 0 { u64::MAX - (c.now.saturating_sub(w.since)).min(1 << 40) } else { w.until }, row));
            continue
        }
        // made quiet: in Quiet at once, until something new happens in it (its asks are in Needs you all the same; the section opens by
        // itself while the open thread is listed under it, `fold_section`)
        if lookups.made_quiet(p) { quiet.push(item); continue }
        // the project of the open thread is always on the bench (the person is in it now)
        if p.key == held { active.push((u64::MAX, item)); continue }
        let br = lookups.bench_rank(p);
        if !shows && br.saturating_add(QUIET) <= c.now && p.last_activity.saturating_add(QUIET) <= c.now { quiet.push(item); continue }
        // a project of a group the person made (or of the automatic groups, when on) is in its group
        // (one with something to show, or one the person was in within ACTIVE, is on the bench all the same)
        if item.gid.is_empty() || shows || br.saturating_add(ACTIVE) > c.now { active.push((br, item)); continue }
        let gid_key = item.gid.clone();
        match groups.iter_mut().find(|g| g.0 == gid_key) { Some(g) => g.2.push(item), None => { let name = all.name(st, &gid_key); groups.push((gid_key, name, vec![item])) } }
    }
    pinned.sort_by(|a, b| a.0.cmp(&b.0));
    active.sort_by(|a, b| b.0.cmp(&a.0));
    if !pinned.is_empty() {
        let refs: Vec<&ProjItem<'_>> = pinned.iter().map(|(_, it)| it).collect();
        let header = ProjSectionHeaderKey {
            title: "Pinned".into(),
            count: refs.len(),
            open_flag: !c.open.contains("sec:pinned.shut"),
            held_selected: String::new(),
            extra_kind: 0,
            extra_keys: Vec::new(),
            extra_names: String::new(),
        };
        let mut build = |pinned_rows: Vec<Value>| {
            let mut s = json!({"id":"pinned","kind":"projects","title":"Pinned","count":pinned_rows.len()});
            s["rows"] = Value::Array(pinned_rows);
            s
        };
        out.push(build_proj_section("pinned", &refs, header, &mut build));
    }
    // the bench holds BENCH: the rest fold into All projects, by name (a search lists every hit where it is)
    for (_, item) in active.split_off(active.len().min(BENCH)) { rest.push((item.p.name.to_lowercase(), item)); }
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    // which projects are on the bench follows the person's visits; where each stands on it does not: by name, so opening a thread of another
    // project moves no row under the pointer and a project is found where it was
    active.sort_by_cached_key(|a| a.1.p.name.to_lowercase());
    // Waiting, above the projects: open unless the person shut it (`sec:waiting.shut`); its head says what asks next ("Fab · in 3d": its parts are apart by " · ", each a phrase a client translates), so
    // a shut one still says when to look
    waiting.sort_by(|a, b| a.0.cmp(&b.0));
    if !waiting.is_empty() || !snoozed_rows.is_empty() {
        let has_sel = { let sel = json!(qid(c.hub, c.selected)); waiting.iter().any(|(_, r)| ["threads", "done"].iter().any(|k| r[*k].as_array().map_or(false, |t| t.iter().any(|x| x["id"] == sel)))) };
        let open = !c.open.contains("sec:waiting.shut") || !c.query.is_empty() || has_sel;
        let summary = { waiting.iter().find(|(_, r)| !text_of(r, "waitWhen").is_empty()).map(|(_, r)| format!("{} \u{b7} {}", text_of(r, "title"), text_of(r, "waitWhen"))).unwrap_or_default() };
        let n = waiting.len() + snoozed_rows.len();
        let rows: Vec<Value> = if open { waiting.into_iter().map(|x| x.1).chain(snoozed_rows).collect() } else { vec![] };
        let mut s = json!({"id":"waiting","kind":"waiting","title":"Waiting","count":n,"fold":true,"open":open,"toggle":"sec:waiting.shut","summary":summary,"summaryTone":""});
        s["rows"] = Value::Array(rows);
        out.push(std::sync::Arc::new(finalize_section(s, c)));
    }
    // Recent's head sweeps what is ready to settle on it in one press (each goes to Quiet, and comes back by Back to Active or anything new)
    let ready: Vec<String> = active.iter().filter(|(_, it)| it.settle_ready).map(|(_, it)| it.p.key.to_string()).collect();
    let ready_names: String = if !ready.is_empty() && c.query.is_empty() { names_of(rows, &ready) } else { String::new() };
    let active_refs: Vec<&ProjItem<'_>> = active.iter().map(|(_, it)| it).collect();
    {
        let header = ProjSectionHeaderKey {
            title: "Recent".into(),
            count: active_refs.len(),
            open_flag: !c.open.contains("sec:active.shut"),
            held_selected: String::new(),
            extra_kind: 1,
            extra_keys: if c.query.is_empty() { ready.clone() } else { Vec::new() },
            extra_names: ready_names.clone(),
        };
        let mut build = |active_rows: Vec<Value>| {
            let mut recent_sec = json!({"id":"active","kind":"projects","title":"Recent","count":active_rows.len()});
            recent_sec["rows"] = Value::Array(active_rows);
            if !ready.is_empty() && c.query.is_empty() {
                recent_sec["headAction"] = json!({"label":format!("Settle {}", ready.len()),"action":"projects-settle","value":ready.join("\u{1f}"),"hint":"Nothing for a week: move to Quiet","names":ready_names});
            }
            recent_sec
        };
        out.push(build_proj_section("active", &active_refs, header, &mut build));
    }
    let fold_closed = |id: &str, title: &str, count: usize, extra: Value| -> Value {
        let mut s = json!({"id":id,"kind":"projects","title":title,"count":count,"fold":true,"open":false,"toggle":format!("sec:{id}"),"rows":[]});
        if let (Some(o), Some(x)) = (s.as_object_mut(), extra.as_object()) { for (k, v) in x { o.insert(k.clone(), v.clone()); } }
        s
    };
    groups.sort_by_cached_key(|a| a.1.to_lowercase());
    for (gid, name, rs) in groups {
        let sec_id = format!("group:{gid}");
        let open_flag = c.open.contains(&format!("sec:{sec_id}"));
        let need_rows = open_flag || !c.query.is_empty() || (!held.is_empty() && rs.iter().any(|it| it.p.key == held));
        let extra = json!({"group":gid,"rename":true});
        let header = ProjSectionHeaderKey {
            title: name.clone(),
            count: rs.len(),
            open_flag,
            held_selected: if need_rows && !open_flag { c.selected.to_string() } else { String::new() },
            extra_kind: 2,
            extra_keys: vec![gid],
            extra_names: String::new(),
        };
        if need_rows {
            let refs: Vec<&ProjItem<'_>> = rs.iter().collect();
            let mut build = |rows_vec: Vec<Value>| fold_section(&sec_id, &name, rows_vec, c, extra.clone());
            out.push(build_proj_section(&sec_id, &refs, header, &mut build));
        } else {
            let count = rs.len();
            let mut build = |_rows_vec: Vec<Value>| fold_closed(&sec_id, &name, count, extra.clone());
            out.push(build_proj_section(&sec_id, &[], header, &mut build));
        }
    }
    if !rest.is_empty() {
        // All projects says how many of its rows are ready to settle, and settles them in one press (shut, it would otherwise hide what is old)
        let idle: Vec<String> = rest.iter().filter(|(_, it)| it.settle_ready).map(|(_, it)| it.p.key.to_string()).collect();
        let idle_names: String = if !idle.is_empty() && c.query.is_empty() { names_of(rows, &idle) } else { String::new() };
        let extra = if idle.is_empty() || !c.query.is_empty() { json!({}) } else { json!({"summary":format!("{} idle", idle.len()),"headAction":{"label":format!("Settle {}", idle.len()),"action":"projects-settle","value":idle.join("\u{1f}"),"hint":"Nothing for a week: move to Quiet","names":idle_names}}) };
        let open_flag = c.open.contains("sec:all");
        let need_rows = open_flag || !c.query.is_empty() || (!held.is_empty() && rest.iter().any(|(_, it)| it.p.key == held));
        let header = ProjSectionHeaderKey {
            title: "All projects".into(),
            count: rest.len(),
            open_flag,
            held_selected: if need_rows && !open_flag { c.selected.to_string() } else { String::new() },
            extra_kind: 3,
            extra_keys: if c.query.is_empty() { idle } else { Vec::new() },
            extra_names: idle_names,
        };
        if need_rows {
            let refs: Vec<&ProjItem<'_>> = rest.iter().map(|(_, it)| it).collect();
            let mut build = |rows_vec: Vec<Value>| fold_section("all", "All projects", rows_vec, c, extra.clone());
            out.push(build_proj_section("all", &refs, header, &mut build));
        } else {
            let count = rest.len();
            let mut build = |_rows_vec: Vec<Value>| fold_closed("all", "All projects", count, extra.clone());
            out.push(build_proj_section("all", &[], header, &mut build));
        }
    }
    if !quiet.is_empty() {
        let mut extra = json!({"hint":"Nothing for two weeks, or made quiet","summary":"nothing for 2w"});
        let mut back_keys: Vec<String> = Vec::new();
        let mut back_names: String = String::new();
        // what the last sweep settled comes back in one press, for SWEEP_UNDO after it
        if let Some(keys) = swept(st, c.now) {
            let back: Vec<String> = keys.into_iter().filter(|k| rows.iter().any(|p| p.key.as_ref() == k.as_str() && made_quiet(st, p))).collect();
            if !back.is_empty() && c.query.is_empty() {
                back_names = names_of(rows, &back);
                extra["headAction"] = json!({"label":format!("Undo {}", back.len()),"action":"projects-unsettle","value":back.join("\u{1f}"),"hint":"Bring back what Settle moved here","names":back_names,"icon":"undo"});
                back_keys = back;
            }
        }
        let open_flag = c.open.contains("sec:quiet");
        let need_rows = open_flag || !c.query.is_empty() || (!held.is_empty() && quiet.iter().any(|it| it.p.key == held));
        let header = ProjSectionHeaderKey {
            title: "Quiet".into(),
            count: quiet.len(),
            open_flag,
            held_selected: if need_rows && !open_flag { c.selected.to_string() } else { String::new() },
            extra_kind: 4,
            extra_keys: back_keys,
            extra_names: back_names,
        };
        if need_rows {
            let refs: Vec<&ProjItem<'_>> = quiet.iter().collect();
            let mut build = |rows_vec: Vec<Value>| fold_section("quiet", "Quiet", rows_vec, c, extra.clone());
            out.push(build_proj_section("quiet", &refs, header, &mut build));
        } else {
            let count = quiet.len();
            let mut build = |_rows_vec: Vec<Value>| fold_closed("quiet", "Quiet", count, extra.clone());
            out.push(build_proj_section("quiet", &[], header, &mut build));
        }
    }
    // the order is by whose move it is: the person's (Needs you), the agents' (Running), the world's (Waiting), then what can be read at leisure
    if let Some(i) = out.iter().position(|x| x["id"] == "waiting") {
        let w = out.remove(i);
        let at = out.iter().rposition(|x| matches!(x["id"].as_str(), Some("bub" | "needs" | "running"))).map_or(0, |j| j + 1);
        out.insert(at, w);
    }
    // a calm Focus has room: with FOCUS_ROOM rows or fewer in Needs you, Running and Waiting, a shut New results lists its first unread
    // results (RECENT_FOLDED, one line each) and says how many more; a full one keeps it to its head's one line, so Focus stays one screen
    if !recent_peek.is_empty() {
        let busy: usize = out.iter().filter(|x| matches!(x["id"].as_str(), Some("needs" | "running" | "waiting"))).map(|x| x["rows"].as_array().map_or(0, Vec::len)).sum();
        if busy <= FOCUS_ROOM { if let Some(r) = out.iter_mut().find(|x| x["id"] == "recent") {
            let rm = std::sync::Arc::make_mut(r);
            let n = rm["count"].as_u64().unwrap_or(0) as usize;
            rm["more"] = json!(n.saturating_sub(recent_peek.len())); rm["summary"] = json!(""); rm["rows"] = Value::Array(recent_peek); } }
    }
    let groups_to = want_groups_to.then(|| move_targets_from(all));
    let built_page: Option<CachedPageOut> = page_req.map(|(page_key, done_open)| {
        prof!("present.sections.page");
        match rows.iter().position(|p| p.key == page_key) {
            Some(pi) => {
                let p = &rows[pi];
                let older_open = c.open.contains("page-older");
                let done_keep = if !done_open { 0 } else if older_open { PAGE + JUMP } else { PAGE };
                let can_use_cache = c.query.is_empty()
                    && !p.here.as_deref().is_some_and(|pid| local_snoozed_projs.contains(pid))
                    && !states_snooze.iter().skip(1).any(|&b| b)
                    && {
                        #[cfg(test)]
                        { !proj_row_cache_disabled() }
                        #[cfg(not(test))]
                        { true }
                    };
                let late_key = if can_use_cache {
                    project_page_late_key(st, p, &swarms_by_proj[pi], swarm_cache, all, groups_list, &lookups, waits_by_proj[pi].as_ref(), done_keep)
                } else {
                    None
                };
                // Phase 2: verify the late key against the Phase 1 `PROJECT_PAGE_CACHE` candidate.
                if let (Some((cand_pi, cand)), Some(ref lk)) = (page_cand.as_ref(), late_key.as_ref()) {
                    if *cand_pi == pi && cand.late == **lk {
                        return CachedPageOut {
                            base_id: cand.base_id,
                            value: std::sync::Arc::clone(&cand.value),
                            valid_until: cand.valid_until,
                        };
                    }
                }
                let far_vu = deferred_facts.map_or(u64::MAX, |df| df.far_valid_untils[pi]);
                let unarchived_count = facts_flags.map(|ff| ff[pi].unarchived_count);
                let is_deferred = deferred_facts.is_some_and(|df| df.deferred[pi]);
                let (val, valid_until) = if is_deferred {
                    // Late key missed after Phase 1 skipped thread hydration: hydrate `p.threads` on demand.
                    let hydrated_threads: Option<Vec<MergedThread<'a>>> = if p.threads.is_empty() {
                        deferred_facts.and_then(|df| {
                            df.lazy.and_then(|ls| ls.deferred[pi].map(|cm_idx| ls.cm.hydrate_project_threads(cm_idx, st, df.far)))
                        })
                    } else {
                        None
                    };
                    let threads_slice: &[MergedThread<'a>] = hydrated_threads.as_deref().unwrap_or(&p.threads);
                    let ths = build_page_ths_for_threads(st, p, threads_slice, c);
                    let uc = unarchived_count.unwrap_or_else(|| threads_slice.iter().filter(|t| !t.archived).count());
                    page_with_inner(
                        st,
                        p,
                        &ths,
                        uc,
                        &swarms_by_proj[pi],
                        swarm_cache,
                        all,
                        groups_list,
                        &lookups,
                        waits_by_proj[pi].as_ref(),
                        c,
                        done_open,
                        skip_usage,
                        far_vu,
                    )
                } else {
                    let uc = unarchived_count.unwrap_or_else(|| p.threads.iter().filter(|t| !t.archived).count());
                    page_with_inner(
                        st,
                        p,
                        facts_of.get(pi),
                        uc,
                        &swarms_by_proj[pi],
                        swarm_cache,
                        all,
                        groups_list,
                        &lookups,
                        waits_by_proj[pi].as_ref(),
                        c,
                        done_open,
                        skip_usage,
                        far_vu,
                    )
                };
                let base_id = next_page_cache_id();
                let arc = std::sync::Arc::new(val);
                if let (Some((fkey_pi, fkey)), Some(lk)) = (page_fast_key, late_key) {
                    if fkey_pi == pi && c.now < valid_until {
                        let entry = std::sync::Arc::new(CachedProjectPage {
                            fast: fkey,
                            late: lk,
                            base_id,
                            valid_from: c.now,
                            valid_until,
                            value: std::sync::Arc::clone(&arc),
                        });
                        if let Ok(mut pg) = project_page_cache().lock() {
                            pg.retain(|e| !(e.fast.st_ptr == entry.fast.st_ptr
                                && e.fast.state_id == entry.fast.state_id
                                && e.fast.project_key == entry.fast.project_key
                                && e.fast.done_open == entry.fast.done_open
                                && e.fast.older_open == entry.fast.older_open
                                && e.fast.hub == entry.fast.hub
                                && e.fast.skip_usage == entry.fast.skip_usage));
                            while pg.len() >= PROJECT_PAGE_CACHE_CAP {
                                pg.remove(0);
                            }
                            pg.push(entry);
                        }
                    }
                }
                CachedPageOut { base_id, value: arc, valid_until }
            }
            None => CachedPageOut { base_id: NULL_PAGE_CACHE_ID, value: null_page_arc(), valid_until: u64::MAX },
        }
    });
    (out, groups_to, built_chats, built_page)
}

/// The sidebar's tab a section is under: Focus holds whose move it is (the person's, the agents', the world's, what finished, what is idle),
/// Projects the places (pinned, the bench, groups, all, quiet, chats). Bub is in neither: the crew has its own tab.
pub fn tab_of(id: &str) -> &'static str { match id { "bub" => "", "needs" | "running" | "waiting" | "recent" | "agenda" | "stale" => "focus", _ => "projects" } }
/// The sidebar's tabs order setting (`sidebar.tabs`: comma-separated `focus`, `projects`, `crew`).
pub const SIDE_TABS: &str = "sidebar.tabs";
pub const DEFAULT_TABS: [&str; 3] = ["crew", "focus", "projects"];
/// The panes the person folded to their headers (`sidebar.pane.shut`: comma-separated ids) and the open panes' height weights
/// (`sidebar.pane.size`: `crew=20,focus=40,projects=40`). The sidebar stacks the three as panes, each with its own scroll.
pub const PANE_SHUT: &str = "sidebar.pane.shut";
pub const PANE_SIZE: &str = "sidebar.pane.size";
/// A pane's weight when the person set none: the crew is a short list, the other two share the rest.
pub fn pane_default(id: &str) -> u64 { if id == "crew" { 20 } else { 40 } }
/// The weights of `raw` (`id=n,...`): each known pane once, 1 to 10000 (a client may send pixel heights), the ones it leaves out at `pane_default`.
pub fn parse_pane_sizes(raw: &str) -> Vec<(&'static str, u64)> {
    DEFAULT_TABS.iter().map(|&id| {
        let n = raw.split(',').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| k.trim() == id).and_then(|(_, v)| v.trim().parse::<u64>().ok());
        (id, n.map_or(pane_default(id), |n| n.clamp(1, 10000)))
    }).collect()
}
/// The folded panes of `raw`, each known id once.
pub fn parse_pane_shut(raw: &str) -> Vec<&'static str> { DEFAULT_TABS.iter().copied().filter(|d| raw.split(',').any(|p| p.trim() == *d)).collect() }
/// Normalize a comma-separated tab order string to the 3 unique valid tab ids, filling any missing ones in default order.
pub fn parse_tab_order(raw: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::with_capacity(3);
    for part in raw.split(',').map(|s| s.trim()) {
        if let Some(&id) = DEFAULT_TABS.iter().find(|&&d| d == part) {
            if !out.contains(&id) { out.push(id); }
        }
    }
    for &d in &DEFAULT_TABS { if !out.contains(&d) { out.push(d); } }
    out
}
/// The saved pane order for this hub (`sidebar.tabs`), defaulting to `["crew", "focus", "projects"]`.
pub fn tab_order(st: &State) -> Vec<&'static str> { parse_tab_order(get(st, SIDE_TABS)) }
fn tabs_with_order_iter<'a, I>(sections: I, crew_asks: u64, order: &[&str]) -> Value
where
    I: Iterator<Item = &'a Value> + Clone,
{
    let n = |id: &str| sections.clone().find(|s| s["id"] == id).map_or(0, |s| s["count"].as_u64().unwrap_or(0));
    let (needs, running) = (n("needs"), n("running"));
    let projects: u64 = sections.clone().filter(|s| s["kind"] == "projects").map(|s| s["count"].as_u64().unwrap_or(0)).sum::<u64>()
        + sections.filter(|s| s["kind"] == "waiting").flat_map(|s| s["rows"].as_array().into_iter().flatten()).filter(|r| r["kind"] == "project").count() as u64;
    let tab = |id: &str| match id {
        "focus" => json!({"id":"focus","title":"Focus","count":if needs > 0 { needs } else { running },"tone":if needs > 0 { "bad" } else if running > 0 { "run" } else { "" }}),
        "projects" => json!({"id":"projects","title":"Projects","count":projects,"tone":""}),
        _ => json!({"id":"crew","title":"Crew","count":crew_asks,"tone":if crew_asks > 0 { "bad" } else { "" }}),
    };
    json!(order.iter().map(|id| tab(id)).collect::<Vec<_>>())
}
fn tabs_with_order(sections: &Value, crew_asks: u64, order: &[&str]) -> Value {
    tabs_with_order_iter(sections.as_array().into_iter().flatten(), crew_asks, order)
}
/// The sidebar's panes in the person's saved order (`sidebar.tabs`, default Crew, Focus, Projects), each saying whether it is open (`open`)
/// and its share of the sidebar's height among the open ones (`size`, a weight).
pub fn tabs_for(st: &State, sections: &Value, crew_asks: u64) -> Value {
    let mut v = tabs_with_order(sections, crew_asks, &tab_order(st));
    let (shut, sizes) = (parse_pane_shut(get(st, PANE_SHUT)), parse_pane_sizes(get(st, PANE_SIZE)));
    for t in v.as_array_mut().into_iter().flatten() {
        let id = text_of(t, "id").to_string();
        t["open"] = json!(!shut.contains(&id.as_str()));
        t["size"] = json!(sizes.iter().find(|x| x.0 == id).map_or(pane_default(&id), |x| x.1));
    }
    v
}
/// Like `tabs_for`, borrowing `&[Arc<Value>]` directly without materializing a `Value::Array`.
pub fn tabs_for_arcs(st: &State, sections: &[std::sync::Arc<Value>], crew_asks: u64) -> Value {
    let mut v = tabs_with_order_iter(sections.iter().map(std::sync::Arc::as_ref), crew_asks, &tab_order(st));
    let (shut, sizes) = (parse_pane_shut(get(st, PANE_SHUT)), parse_pane_sizes(get(st, PANE_SIZE)));
    for t in v.as_array_mut().into_iter().flatten() {
        let id = text_of(t, "id").to_string();
        t["open"] = json!(!shut.contains(&id.as_str()));
        t["size"] = json!(sizes.iter().find(|x| x.0 == id).map_or(pane_default(&id), |x| x.1));
    }
    v
}

fn move_targets_from(all: &Groups) -> Value {
    Value::Array(all.list().into_iter().map(|(g, n)| json!({"value":g,"label":n})).collect())
}

/// Every group once, by name (`Groups`): what an older client's menu lists to move a project to. A row's own `menu` leaves out its group.
pub fn move_targets(st: &State, rows: &[MergedProject]) -> Value {
    move_targets_from(&Groups::of(st, rows))
}

// ---- a project's page -----------------------------------------------------------------------------------------------------
/// A project's page: running, then needs you, then recent, then done behind "Done (n)". `done_open`: the person opened Done.
/// The page's red line when this machine's folder of the project is not there (moved, deleted, a drive not mounted); "" otherwise.
/// Only this machine's folder is checked; a copy of a log (root "/") and Chats have none to lose.
pub fn folder_gone(p: &MergedProject) -> &'static str {
    let gone = p.here.as_deref().is_some_and(|id| id != crate::sidebar::CHATS)
        && !crate::copy::on()
        && std::path::Path::new(p.folder.as_ref()).is_absolute()
        && crate::data::folder_gone_cached(&p.folder, is_nonblocking_hw());
    if gone { "This folder is gone." } else { "" }
}

/// Build `Vec<Th>` for a single project's threads (used by on-demand fallback when `PROJECT_PAGE_CACHE`
/// misses its late key after Phase 1 skipped thread hydration).
fn build_page_ths_for_threads<'a>(
    st: &'a State,
    p: &'a MergedProject<'a>,
    threads: &'a [MergedThread<'a>],
    c: &Ctx,
) -> Vec<Th<'a>> {
    let has_remote = threads.iter().any(|t| !t.machine.is_empty());
    let hidden_map: HashMap<&str, u64> = if has_remote {
        st.settings_prefix("sidebar.hide.")
            .filter_map(|(k, v)| k.strip_prefix("sidebar.hide.").and_then(|id| v.parse::<u64>().ok().filter(|&at| at > 0).map(|at| (id, at))))
            .collect()
    } else {
        HashMap::new()
    };
    let has_away = has_remote && p.machines.iter().any(|m| m["dim"] == true);
    let uber_local = st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
    let pre_local = StateFactsPre::of(st);
    let mut remote_pres: Vec<(*const State, StateFactsPre, Option<&str>)> = Vec::new();
    let mut kbuf = String::with_capacity(48);
    let mut ths: Vec<Th<'a>> = Vec::with_capacity(threads.len());
    for t in threads {
        let (uber, pre_opt) = match t.src {
            Some(ts) if std::ptr::eq(ts, st) => (uber_local, Some(pre_local)),
            Some(ts) => {
                let ptr = ts as *const State;
                if let Some(&(_, rp, ru)) = remote_pres.iter().find(|(p, _, _)| *p == ptr) {
                    (ru, Some(rp))
                } else {
                    let rp = StateFactsPre::of(ts);
                    let ru = ts.bots_nav.get(get(ts, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
                    remote_pres.push((ptr, rp, ru));
                    (ru, Some(rp))
                }
            }
            None => (None, None),
        };
        let mut f = facts_here_fast_pre(t, uber, pre_opt.as_ref(), &mut kbuf);
        if !t.machine.is_empty() {
            let away = has_away && p.machines.iter().any(|m| m["name"].as_str() == Some(t.machine.as_ref()) && m["dim"] == true);
            let hid = !hidden_map.is_empty() && hidden_map.get(t.id.as_ref()).copied().unwrap_or(0) >= t.activity.max(1);
            let w = if hid { "idle" } else { far_word(f.word, away, c.now.saturating_sub(t.activity)) };
            if w != f.word {
                f.word = w;
                f.show = visible_word(w, t.pinned);
                f.needs = false;
            }
        }
        let has_pagehost = pre_opt.map_or(false, |pr| pr.has_pagehost);
        if listed_pre(&f, has_pagehost) {
            ths.push(f);
        }
    }
    ths
}

#[allow(clippy::too_many_arguments)]
fn page_with_inner<'a>(
    st: &State,
    p: &'a MergedProject<'a>,
    ths: &[Th<'a>],
    unarchived_count: usize,
    live_swarms: &[SwarmRef<'_>],
    swarm_cache: &SwarmCache<'a>,
    all: &Groups,
    groups_list: &[(String, String)],
    lookups: &SidebarLookups<'_>,
    wait: Option<&Wait>,
    c: &Ctx,
    done_open: bool,
    skip_usage: bool,
    far_valid_until: u64,
) -> (Value, u64) {
    let older_open = c.open.contains("page-older");
    let done_keep = if !done_open { 0 } else if older_open { PAGE + JUMP } else { PAGE };
    let (mut running, mut needs, mut recent, mut done) = (vec![], vec![], vec![], vec![]);
    let mut done_total = 0usize;
    let mut valid_until = far_valid_until;
    #[inline]
    fn cap_vu(now: u64, until: &mut u64, t: u64) {
        if t > now && t < *until { *until = t; }
    }
    for x in live_swarms {
        let mut materialized = false;
        if x.settled() {
            done_total += 1;
            if done.len() < done_keep {
                done.push(x.materialize(p, c));
                materialized = true;
            }
        } else if x.word() == "running" {
            running.push(x.materialize(p, c));
            materialized = true;
        } else if matches!(x.word(), "needs" | "failed") {
            needs.push(x.materialize(p, c));
            materialized = true;
        } else if recent.len() < PAGE {
            recent.push(x.materialize(p, c));
            materialized = true;
        }
        if materialized {
            if x.nav.last > 0 { cap_vu(c.now, &mut valid_until, sec_ago_next_change(c.now, x.nav.last)); }
            let act = x.activity();
            if act > 0 { cap_vu(c.now, &mut valid_until, sec_ago_next_change(c.now, act)); }
        }
    }
    if done_keep == 0 {
        done_total += swarm_cache.ended_swarm_count(p);
    } else {
        let rem = done_keep.saturating_sub(done.len());
        done_total += swarm_cache.visit_ended_swarms_capped(p, rem, |s, machine, room, nav| {
            done.push(ended_swarm_row(p, s, machine, room, nav, c));
            if nav.last > 0 { cap_vu(c.now, &mut valid_until, sec_ago_next_change(c.now, nav.last)); }
        });
    }
    for f in ths {
        if f.needs {
            needs.push(thread_row(c.hub, c.now, p, f));
            if f.t.activity > 0 { cap_vu(c.now, &mut valid_until, sec_ago_next_change(c.now, f.t.activity)); }
        } else if matches!(f.word, "running" | "monitoring" | "limit") {
            running.push(thread_row(c.hub, c.now, p, f));
            if f.t.activity > 0 { cap_vu(c.now, &mut valid_until, sec_ago_next_change(c.now, f.t.activity)); }
        } else if f.settled || (f.word == "done" && !f.show) {
            done_total += 1;
            if done.len() < done_keep {
                done.push(thread_row(c.hub, c.now, p, f));
                if f.t.activity > 0 { cap_vu(c.now, &mut valid_until, sec_ago_next_change(c.now, f.t.activity)); }
            }
        } else if recent.len() < PAGE {
            recent.push(thread_row(c.hub, c.now, p, f));
            if f.t.activity > 0 { cap_vu(c.now, &mut valid_until, sec_ago_next_change(c.now, f.t.activity)); }
        }
    }
    let quiet_at = p.last_activity.saturating_add(QUIET);
    cap_vu(c.now, &mut valid_until, quiet_at);
    let gid = all.of_project_with(p, lookups);
    // Done lists its newest PAGE rows; the rest are behind "Older (m)" under it (`page-older`), so a long project hides none of its threads
    let n = done_total; recent.truncate(PAGE); done.truncate(PAGE + JUMP);
    let older: Vec<Value> = if done.len() > PAGE { done.split_off(PAGE) } else { vec![] };
    let m = n.saturating_sub(PAGE);
    let mut head = super::merged::row_json_with_count(p, unarchived_count);
    head["pinned"] = json!(lookups.pinned_at(&p.key) > 0);
    head["group"] = json!(gid);
    head["groupName"] = json!(all.name(st, &gid));
    head["menu"] = project_menu_with_wait(st, p, &gid, groups_list, c.now, wait, Some(lookups));
    head["newThread"] = json!(p.here.clone().unwrap_or_default());
    // what a client's page head draws (the shape of a sidebar project row): its id here, else on the newest machine
    head["id"] = json!(qid(c.hub, &pid_of(p))); head["title"] = json!(p.name); head["root"] = json!(p.folder); head["nav"] = json!(p.key);
    head["gone"] = json!(folder_gone(p));
    // what the project's threads cost, all of them (present/keys.rs `project_usage`): the page's chip and its panel.
    // `screen.rs` sets `skip_usage = true` because `hydrate_project_page_cached` immediately overwrites `project.usage` in place.
    head["usage"] = if skip_usage { Value::Null } else { super::keys::project_usage(st, p.here.as_deref().unwrap_or("")) };
    let with_rows = |mut section: Value, rows: Vec<Value>| {
        section["rows"] = Value::Array(rows);
        section
    };
    let mut sections = vec![
        with_rows(json!({"id":"running","title":"Running"}), running),
        with_rows(json!({"id":"needs","title":"Needs you"}), needs),
        with_rows(json!({"id":"recent","title":"Recent"}), recent),
        with_rows(json!({"id":"done","title":format!("Done ({n})"),"count":n,"fold":true,"open":done_open,"toggle":"page-done"}), done),
    ];
    if m > 0 {
        sections.push(with_rows(json!({"id":"older","title":format!("Older ({m})"),"count":if done_open { m } else { 0 },"fold":true,"open":older_open,"toggle":"page-older"}), older));
    }
    let mut page = json!({"key":p.key});
    page["project"] = head;
    page["sections"] = Value::Array(sections);
    // (its plain rooms: a list of its own, so a client that does not know them draws the page as before)
    page["rooms"] = Value::Array(swarm_cache.rooms_of(p).iter().map(|x| x.materialize(p, c)).collect());
    page["moveTo"] = move_targets_from(all);
    (page, valid_until)
}

pub fn page(st: &State, rows: &[MergedProject], key: &str, c: &Ctx, done_open: bool) -> Value {
    prof!("present.sections.page");
    let Some(p) = rows.iter().find(|p| p.key == key) else { return Value::Null };
    let has_remote = p.threads.iter().any(|t| !t.machine.is_empty());
    let hidden_map: HashMap<&str, u64> = if has_remote {
        st.settings_prefix("sidebar.hide.")
            .filter_map(|(k, v)| k.strip_prefix("sidebar.hide.").and_then(|id| v.parse::<u64>().ok().filter(|&at| at > 0).map(|at| (id, at))))
            .collect()
    } else {
        HashMap::new()
    };
    let has_away = has_remote && p.machines.iter().any(|m| m["dim"] == true);
    let uber_local = st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
    let pre_local = StateFactsPre::of(st);
    let mut remote_pres: Vec<(*const State, StateFactsPre, Option<&str>)> = Vec::new();
    let mut kbuf = String::with_capacity(48);
    let mut ths: Vec<Th> = Vec::with_capacity(p.threads.len());
    for t in &p.threads {
        let (uber, pre_opt) = match t.src {
            Some(ts) if std::ptr::eq(ts, st) => (uber_local, Some(pre_local)),
            Some(ts) => {
                let ptr = ts as *const State;
                if let Some(&(_, rp, ru)) = remote_pres.iter().find(|(p, _, _)| *p == ptr) {
                    (ru, Some(rp))
                } else {
                    let rp = StateFactsPre::of(ts);
                    let ru = ts.bots_nav.get(get(ts, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
                    remote_pres.push((ptr, rp, ru));
                    (ru, Some(rp))
                }
            }
            None => (None, None),
        };
        let mut f = facts_here_fast_pre(t, uber, pre_opt.as_ref(), &mut kbuf);
        if !t.machine.is_empty() {
            let away = has_away && p.machines.iter().any(|m| m["name"].as_str() == Some(t.machine.as_ref()) && m["dim"] == true);
            let hid = !hidden_map.is_empty() && hidden_map.get(t.id.as_ref()).copied().unwrap_or(0) >= t.activity.max(1);
            let w = if hid { "idle" } else { far_word(f.word, away, c.now.saturating_sub(t.activity)) };
            if w != f.word {
                f.word = w;
                f.show = visible_word(w, t.pinned);
                f.needs = false;
            }
        }
        let has_pagehost = pre_opt.map_or(false, |pr| pr.has_pagehost);
        if listed_pre(&f, has_pagehost) {
            ths.push(f);
        }
    }
    let older_open = c.open.contains("page-older");
    let done_keep = if !done_open { 0 } else if older_open { PAGE + JUMP } else { PAGE };
    let (mut running, mut needs, mut recent, mut done) = (vec![], vec![], vec![], vec![]);
    for x in swarms_of(p, c) {
        if x.settled { done.push(x.row) }
        else if x.word == "running" { running.push(x.row) }
        else if matches!(x.word, "needs" | "failed") { needs.push(x.row) }
        else { recent.push(x.row) }
    }
    let mut done_total = done.len();
    if done.len() > done_keep { done.truncate(done_keep); }
    for_each_ended_swarm_of(p, |s, machine, room, nav| {
        done_total += 1;
        if done.len() < done_keep {
            done.push(ended_swarm_row(p, s, machine, room, nav, c));
        }
    });
    for f in &ths {
        if f.needs {
            needs.push(thread_row(c.hub, c.now, p, f));
        } else if matches!(f.word, "running" | "monitoring" | "limit") {
            running.push(thread_row(c.hub, c.now, p, f));
        } else if f.settled || (f.word == "done" && !f.show) {
            done_total += 1;
            if done.len() < done_keep {
                done.push(thread_row(c.hub, c.now, p, f));
            }
        } else if recent.len() < PAGE {
            recent.push(thread_row(c.hub, c.now, p, f));
        }
    }
    let all = Groups::of(st, rows); let gid = all.of_project(st, p);
    // Done lists its newest PAGE rows; the rest are behind "Older (m)" under it (`page-older`), so a long project hides none of its threads
    let n = done_total; recent.truncate(PAGE); done.truncate(PAGE + JUMP);
    let older: Vec<Value> = if done.len() > PAGE { done.split_off(PAGE) } else { vec![] };
    let m = n.saturating_sub(PAGE);
    let mut head = super::merged::row_json(p);
    head["pinned"] = json!(pinned_at(st, &p.key) > 0); head["group"] = json!(gid); head["groupName"] = json!(all.name(st, &gid)); head["menu"] = project_menu(st, p, &gid, &all, c.now);
    head["newThread"] = json!(p.here.clone().unwrap_or_default());
    // what a client's page head draws (the shape of a sidebar project row): its id here, else on the newest machine
    head["id"] = json!(qid(c.hub, &pid_of(p))); head["title"] = json!(p.name); head["root"] = json!(p.folder); head["nav"] = json!(p.key);
    head["gone"] = json!(folder_gone(p));
    // what the project's threads cost, all of them (present/keys.rs `project_usage`): the page's chip and its panel
    head["usage"] = super::keys::project_usage(st, p.here.as_deref().unwrap_or(""));
    let with_rows = |mut section: Value, rows: Vec<Value>| {
        section["rows"] = Value::Array(rows);
        section
    };
    let mut sections = vec![
        with_rows(json!({"id":"running","title":"Running"}), running),
        with_rows(json!({"id":"needs","title":"Needs you"}), needs),
        with_rows(json!({"id":"recent","title":"Recent"}), recent),
        with_rows(json!({"id":"done","title":format!("Done ({n})"),"count":n,"fold":true,"open":done_open,"toggle":"page-done"}), done),
    ];
    if m > 0 {
        sections.push(with_rows(json!({"id":"older","title":format!("Older ({m})"),"count":if done_open { m } else { 0 },"fold":true,"open":older_open,"toggle":"page-older"}), older));
    }
    let mut page = json!({"key":p.key});
    page["project"] = head;
    page["sections"] = Value::Array(sections);
    page["rooms"] = Value::Array(SwarmCache::new(std::slice::from_ref(p)).rooms_of(p).iter().map(|x| x.materialize(p, c)).collect());
    page["moveTo"] = move_targets_from(&all);
    page
}

// ---- Ctrl+K ---------------------------------------------------------------------------------------------------------------
/// Every project, Quick Chat, and thread on every machine (the registry's too), for the palette: projects open their page, threads open (one whose machine
/// is off says so and opens nothing). What needs the person first, then the newest. Bounded.
pub fn jump(st: &State, rows: &[MergedProject], c: &Ctx) -> Value {
    let swarm_cache = SwarmCache::new(rows);
    jump_with(st, rows, c, None, &swarm_cache)
}

#[cfg(test)]
fn jump_with_overrides<'a>(st: &'a State, rows: &'a [MergedProject<'a>], c: &Ctx, base_facts: &FactsTable<'a>, overrides: &HashMap<usize, Vec<Th<'a>>>, facts_flags: Option<&[ProjFlags]>, swarm_cache: &SwarmCache<'a>) -> Value {
    jump_with_inner(st, rows, c, Some((base_facts, overrides, facts_flags)), None, swarm_cache)
}
fn jump_with<'a>(st: &'a State, rows: &'a [MergedProject<'a>], c: &Ctx, pre_facts: Option<&FactsTable<'a>>, swarm_cache: &SwarmCache<'a>) -> Value {
    let empty = HashMap::new();
    jump_with_inner(st, rows, c, pre_facts.map(|pf| (pf, &empty, None)), None, swarm_cache)
}
fn jump_with_inner<'a, 'b>(st: &'a State, rows: &'a [MergedProject<'a>], c: &Ctx, pre_facts: Option<(&FactsTable<'a>, &HashMap<usize, Vec<Th<'a>>>, Option<&[ProjFlags]>)>, deferred_facts: Option<&'b DeferredFacts<'a>>, swarm_cache: &'b SwarmCache<'a>) -> Value
where 'a: 'b
{
    jump_pending_inner(st, rows, c, pre_facts, deferred_facts, swarm_cache).into_value()
}

fn jump_pending_inner<'a, 'b>(st: &'a State, rows: &'a [MergedProject<'a>], c: &Ctx, pre_facts: Option<(&FactsTable<'a>, &HashMap<usize, Vec<Th<'a>>>, Option<&[ProjFlags]>)>, deferred_facts: Option<&'b DeferredFacts<'a>>, swarm_cache: &'b SwarmCache<'a>) -> JumpPending
where 'a: 'b
{
    enum JumpKind<'a, 'b> {
        Chat { id: &'a str, word: &'static str, t: &'a crate::state::Thread },
        Project(&'a MergedProject<'a>),
        LiveSwarm { p: &'a MergedProject<'a>, entry: SwarmRef<'b> },
        EndedSwarm { p: &'a MergedProject<'a>, room: &'a str, nav: &'a crate::state::RoomNav },
        Thread { p: &'a MergedProject<'a>, t: &'b MergedThread<'a>, word: &'static str },
        ThreadOwned { p: &'a MergedProject<'a>, t: MergedThread<'a>, word: &'static str },
        LocalCached { p: &'a MergedProject<'a>, id: &'b str, word: &'static str, machine: &'b str, off: bool },
    }
    struct JumpCand<'a, 'b> {
        rank: u8,
        activity: u64,
        label: &'b str,
        label_owned: Option<String>,
        kind: JumpKind<'a, 'b>,
    }
    impl<'a, 'b> JumpCand<'a, 'b> {
        #[inline]
        fn label_str(&self) -> &str {
            self.label_owned.as_deref().unwrap_or(self.label)
        }
    }
    let cmp = |a: &JumpCand, b: &JumpCand| {
        a.rank.cmp(&b.rank).then(b.activity.cmp(&a.activity)).then(b.label_str().cmp(a.label_str()))
    };
    let cmp_r3 = |a: &JumpCand, b: &JumpCand| {
        b.activity.cmp(&a.activity).then(b.label_str().cmp(a.label_str()))
    };
    let mut top_cands: Vec<JumpCand<'a, 'b>> = Vec::with_capacity(rows.len() + 128);
    let mut r3_cands: Vec<JumpCand<'a, 'b>> = Vec::with_capacity(JUMP * 2);
    let mut cutoff_activity: u64 = 0;
    macro_rules! push_cand {
        ($cand:expr) => {{
            let cand = $cand;
            if cand.rank < 3 {
                top_cands.push(cand);
            } else {
                let need3 = JUMP.saturating_sub(top_cands.len());
                if need3 > 0 && cand.activity >= cutoff_activity {
                    r3_cands.push(cand);
                    if cutoff_activity == 0 && r3_cands.len() == need3 {
                        cutoff_activity = r3_cands.iter().map(|c| c.activity).min().unwrap_or(0);
                    } else if r3_cands.len() >= need3 + 64 {
                        r3_cands.select_nth_unstable_by(need3 - 1, cmp_r3);
                        cutoff_activity = r3_cands[need3 - 1].activity;
                        r3_cands.truncate(need3);
                    }
                }
            }
        }};
    }
    // Push all projects (rank 2) before scanning chats/threads so `top_cands.len()` reflects all project slots immediately
    // and keeps `need3` / `cutoff_activity` tight from the start.
    for p in rows {
        top_cands.push(JumpCand { rank: 2, activity: 0, label: p.name.as_ref(), label_owned: None, kind: JumpKind::Project(p) });
    }
    let pre_local = deferred_facts.map(|df| df.pre_local).unwrap_or_else(|| StateFactsPre::of(st));
    const CHAT_FAST_NON_PLAIN: u32 = crate::state::PB_WANTS_PERSON
        | crate::state::PB_LIMIT_HELD
        | crate::state::PB_OWNS_WORK
        | crate::state::PB_CARRY_WAIT
        | crate::state::PB_SIDEBAR_CUT
        | crate::state::PB_SWARM_MEMBER
        | crate::state::PB_RUN;
    let mut deferred_r3_chats: Vec<(u64, &'a str, &'a crate::state::Thread, &'static str)> = Vec::new();
    for (id, t, _) in free_threads(st) {
        let bits = t.pebble_bits;
        if t.deleted
            || t.archived
            || (bits & crate::state::PB_RUN) != 0
            || st.run_hidden_fast(id, pre_local.has_runs)
            || ((bits & crate::state::PB_SWARM_MEMBER) != 0 && crate::state::visible::swarm_member(st, id))
        {
            continue
        }
        let act = t.activity.max(t.created);
        let se = settled_of_thread(t);
        if (bits & CHAT_FAST_NON_PLAIN) == 0 && t.pending == 0 && !t.pinned && se && matches!(t.turn, Turn::Completed | Turn::Idle) {
            if top_cands.len() < JUMP && act >= cutoff_activity {
                let w = if t.turn == Turn::Completed { "done" } else { "idle" };
                deferred_r3_chats.push((act, id.as_str(), t, w));
            }
            continue
        }
        let w = status_of_thread_pre(st, id, t, &pre_local);
        let rank = if w == "needs" {
            0
        } else if !se || t.pinned || live(w) || (bits & crate::state::PB_OWNS_WORK) != 0 || (abnormal(w) && !looked_of_thread(st, id, t) && own(st, id)) {
            1
        } else {
            3
        };
        if rank == 3 {
            if top_cands.len() < JUMP && act >= cutoff_activity {
                deferred_r3_chats.push((act, id.as_str(), t, w));
            }
            continue
        }
        let label = if t.title.is_empty() { "New chat" } else { t.title.as_str() };
        push_cand!(JumpCand { rank, activity: act, label, label_owned: None, kind: JumpKind::Chat { id: id.as_str(), word: w, t } });
    }
    // Pass 1 (when `pre_facts` + `ProjFlags` are available): collect all live swarms, override projects,
    // and O(special_count) special threads first so `top_cands.len()` (and `need3`) is finalized before
    // any rank-3 thread scan begins.
    if let Some((pf, ov, Some(ff))) = pre_facts {
        for (pi, p) in rows.iter().enumerate() {
            swarm_cache.for_each_swarm_ref_of(p, |x| {
                let rank = if !x.settled() && matches!(x.word(), "needs" | "failed") { 0 } else if !x.settled() && x.word() == "running" { 1 } else { 3 };
                push_cand!(JumpCand { rank, activity: x.activity(), label: x.title(), label_owned: None, kind: JumpKind::LiveSwarm { p, entry: x } });
            });
            if let Some(list) = ov.get(&pi) {
                for f in list {
                    let t = f.t;
                    if f.needs || f.show {
                        let rank = if f.needs { 0 } else { 1 };
                        let label = if t.title.is_empty() { "New thread" } else { t.title.as_ref() };
                        top_cands.push(JumpCand { rank, activity: t.activity, label, label_owned: None, kind: JumpKind::Thread { p, t, word: f.word } });
                    } else if top_cands.len() < JUMP && t.activity >= cutoff_activity {
                        let label = if t.title.is_empty() { "New thread" } else { t.title.as_ref() };
                        push_cand!(JumpCand { rank: 3, activity: t.activity, label, label_owned: None, kind: JumpKind::Thread { p, t, word: f.word } });
                    }
                }
            } else if let Some(df) = deferred_facts.filter(|df| df.deferred[pi]) {
                for to in &df.special_ths[pi] {
                    let t = &to.t;
                    let rank = if to.needs { 0 } else { 1 };
                    let label = if t.title.is_empty() { "New thread" } else { t.title.as_ref() };
                    top_cands.push(JumpCand { rank, activity: t.activity, label, label_owned: None, kind: JumpKind::Thread { p, t, word: to.word } });
                }
            } else if !ff[pi].special_indices.is_empty() {
                let list = pf.get(pi);
                for &idx in &ff[pi].special_indices {
                    let f = &list[idx as usize];
                    let t = f.t;
                    let rank = if f.needs { 0 } else { 1 };
                    let label = if t.title.is_empty() { "New thread" } else { t.title.as_ref() };
                    top_cands.push(JumpCand { rank, activity: t.activity, label, label_owned: None, kind: JumpKind::Thread { p, t, word: f.word } });
                }
            }
        }
        // Pass 2: only if rank-3 slots remain (`top_cands.len() < JUMP`), scan non-special threads
        // in descending `max_activity` project order so `cutoff_activity` rises immediately and
        // remaining older projects break in O(1); then scan ended swarms (only projects that have them).
        let need3 = JUMP.saturating_sub(top_cands.len());
        if need3 > 0 {
            if r3_cands.len() > need3 {
                r3_cands.select_nth_unstable_by(need3 - 1, cmp_r3);
                cutoff_activity = r3_cands[need3 - 1].activity;
                r3_cands.truncate(need3);
            } else if r3_cands.len() == need3 && cutoff_activity == 0 {
                cutoff_activity = r3_cands.iter().map(|c| c.activity).min().unwrap_or(0);
            }
            let mut proj_order: Vec<usize> = (0..rows.len()).filter(|&pi| !ov.contains_key(&pi) && ff[pi].max_activity >= cutoff_activity).collect();
            proj_order.sort_unstable_by(|&a, &b| ff[b].max_activity.cmp(&ff[a].max_activity));
            let mut fkbuf = String::with_capacity(48);
            for pi in proj_order {
                let pflags = &ff[pi];
                if pflags.max_activity < cutoff_activity { break }
                let p = &rows[pi];
                let desc = pflags.threads_desc;
                if let Some(df) = deferred_facts.filter(|df| df.deferred[pi]) {
                    if let Some(hit) = df.cached_facts[pi].as_deref() {
                        let has_pagehost = df.pre_local.has_pagehost;
                        for tid in &hit.live_swarm_thread_ids {
                            let Some((k, t)) = st.threads.get_key_value(tid.as_str()) else { continue };
                            let act = t.activity.max(t.created);
                            if act < cutoff_activity { continue }
                            let mt = MergedThread {
                                machine: Cow::Borrowed(""),
                                id: Cow::Borrowed(k.as_str()),
                                title: Cow::Borrowed(t.title.as_str()),
                                activity: act,
                                pinned: t.pinned,
                                archived: t.archived,
                                src: Some(st),
                                thread: Some(t),
                                status: Cow::Borrowed(""),
                            };
                            let word = {
                                let f = facts_here_fast_pre(&mt, df.uber_local, Some(&df.pre_local), &mut fkbuf);
                                if !listed_pre(&f, has_pagehost) || f.needs || f.show { continue }
                                f.word
                            };
                            let label: &'a str = if t.title.is_empty() { "New thread" } else { t.title.as_str() };
                            push_cand!(JumpCand { rank: 3, activity: act, label, label_owned: None, kind: JumpKind::ThreadOwned { p, t: mt, word } });
                        }
                        for cand in hit.r3_jump_cands.iter().take(JUMP) {
                            if cand.activity < cutoff_activity { break }
                            push_cand!(JumpCand {
                                rank: 3,
                                activity: cand.activity,
                                label: cand.label.as_ref(),
                                label_owned: None,
                                kind: JumpKind::LocalCached { p, id: cand.id.as_ref(), word: cand.word, machine: cand.machine.as_ref(), off: cand.off },
                            });
                        }
                    }
                } else {
                    for f in pf.get(pi) {
                        if f.needs || f.show { continue }
                        let t = f.t;
                        if t.activity < cutoff_activity {
                            if desc { break }
                            continue
                        }
                        let label = if t.title.is_empty() { "New thread" } else { t.title.as_ref() };
                        push_cand!(JumpCand { rank: 3, activity: t.activity, label, label_owned: None, kind: JumpKind::Thread { p, t, word: f.word } });
                    }
                }
            }
            if swarm_cache.max_ended_last >= cutoff_activity {
                for p in rows {
                    swarm_cache.for_each_ended_swarm_since(p, cutoff_activity, false, |_, _, room, nav| {
                        push_cand!(JumpCand { rank: 3, activity: nav.last, label: nav.name.as_str(), label_owned: None, kind: JumpKind::EndedSwarm { p, room: room.as_str(), nav } });
                    });
                }
            }
            for (act, id, t, w) in deferred_r3_chats {
                if act >= cutoff_activity {
                    let label = if t.title.is_empty() { "New chat" } else { t.title.as_str() };
                    push_cand!(JumpCand { rank: 3, activity: act, label, label_owned: None, kind: JumpKind::Chat { id, word: w, t } });
                }
            }
        }
    } else {
        for (act, id, t, w) in deferred_r3_chats {
            if top_cands.len() < JUMP && act >= cutoff_activity {
                let label = if t.title.is_empty() { "New chat" } else { t.title.as_str() };
                push_cand!(JumpCand { rank: 3, activity: act, label, label_owned: None, kind: JumpKind::Chat { id, word: w, t } });
            }
        }
        for (pi, p) in rows.iter().enumerate() {
            swarm_cache.for_each_swarm_ref_of(p, |x| {
                let rank = if !x.settled() && matches!(x.word(), "needs" | "failed") { 0 } else if !x.settled() && x.word() == "running" { 1 } else { 3 };
                push_cand!(JumpCand { rank, activity: x.activity(), label: x.title(), label_owned: None, kind: JumpKind::LiveSwarm { p, entry: x } });
            });
            if top_cands.len() < JUMP && swarm_cache.max_ended_last >= cutoff_activity {
                swarm_cache.for_each_ended_swarm_since(p, cutoff_activity, false, |_, _, room, nav| {
                    push_cand!(JumpCand { rank: 3, activity: nav.last, label: nav.name.as_str(), label_owned: None, kind: JumpKind::EndedSwarm { p, room: room.as_str(), nav } });
                });
            }
            if let Some((pf, ov, _)) = pre_facts {
                let list = ov.get(&pi).map(Vec::as_slice).unwrap_or_else(|| pf.get(pi));
                for f in list {
                    let t = f.t;
                    if f.needs || f.show {
                        let rank = if f.needs { 0 } else { 1 };
                        let label = if t.title.is_empty() { "New thread" } else { t.title.as_ref() };
                        top_cands.push(JumpCand { rank, activity: t.activity, label, label_owned: None, kind: JumpKind::Thread { p, t, word: f.word } });
                    } else {
                        if top_cands.len() >= JUMP || t.activity < cutoff_activity {
                            continue
                        }
                        let label = if t.title.is_empty() { "New thread" } else { t.title.as_ref() };
                        push_cand!(JumpCand { rank: 3, activity: t.activity, label, label_owned: None, kind: JumpKind::Thread { p, t, word: f.word } });
                    }
                }
            } else {
                for t in &p.threads {
                    let f = facts_unhidden(p, t, c.now);
                    if !listed(&f) { continue }
                    let rank = if f.needs { 0 } else if f.show { 1 } else { 3 };
                    if rank == 3 && t.activity < cutoff_activity { continue }
                    let label = if t.title.is_empty() { "New thread" } else { t.title.as_ref() };
                    push_cand!(JumpCand { rank, activity: t.activity, label, label_owned: None, kind: JumpKind::Thread { p, t, word: f.word } });
                }
            }
        }
    }
    let need3 = JUMP.saturating_sub(top_cands.len());
    if r3_cands.len() > need3 {
        if need3 > 0 {
            r3_cands.select_nth_unstable_by(need3, cmp_r3);
        }
        r3_cands.truncate(need3);
    }
    let mut cands = top_cands;
    cands.extend(r3_cands);
    if cands.len() > JUMP {
        cands.select_nth_unstable_by(JUMP, cmp);
        cands.truncate(JUMP);
    }
    cands.sort_by(cmp);
    let local_approvals: crate::state::FastSet<&str> = if st.ask_data.is_empty() {
        crate::state::FastSet::default()
    } else {
        st.ask_data.iter().filter(|a| a.2 == "approval").map(|a| a.1.as_str()).collect()
    };
    let mut remote_approvals: Vec<(*const State, crate::state::FastSet<String>)> = Vec::new();
    let mut want_fast = |t: &MergedThread<'_>, word: &str| -> &'static str {
        if word != "needs" {
            return match word { "failed" => "failed", "cut" | "interrupted" => "stopped", _ => "" };
        }
        match t.src {
            Some(ts) if std::ptr::eq(ts, st) => {
                if local_approvals.contains(t.id.as_ref()) || t.thread.or_else(|| ts.threads.get(t.id.as_ref())).map_or(false, |x| x.pending > 0) {
                    "approval"
                } else if ts.pebble.has_open_ask(&t.id) {
                    "question"
                } else {
                    "sign-in"
                }
            }
            Some(ts) => {
                let ptr = ts as *const State;
                let has_app = if ts.ask_data.is_empty() {
                    false
                } else if let Some((_, set)) = remote_approvals.iter().find(|(p, _)| *p == ptr) {
                    set.contains(t.id.as_ref())
                } else {
                    let set: crate::state::FastSet<String> = ts.ask_data.iter().filter(|a| a.2 == "approval").map(|a| a.1.clone()).collect();
                    let hit = set.contains(t.id.as_ref());
                    remote_approvals.push((ptr, set));
                    hit
                };
                if has_app || t.thread.or_else(|| ts.threads.get(t.id.as_ref())).map_or(false, |x| x.pending > 0) {
                    "approval"
                } else if ts.pebble.has_open_ask(&t.id) {
                    "question"
                } else {
                    "sign-in"
                }
            }
            None => "question",
        }
    };
    let items: Vec<JumpItem> = cands.into_iter().map(|item| match item.kind {
        JumpKind::Chat { id, word, t } => {
            let mt = MergedThread { machine: Cow::Borrowed(""), id: Cow::Borrowed(id), title: Cow::Borrowed(t.title.as_str()), activity: t.activity, pinned: t.pinned, archived: t.archived, src: Some(st), thread: Some(t), status: Cow::Borrowed("") };
            let wn = want_fast(&mt, word);
            JumpItem::Chat {
                label: item.label.into(),
                word,
                want: wn,
                id: id.into(),
            }
        }
        JumpKind::Project(p) => {
            let mut place = String::new();
            for (i, mk) in p.machines.iter().filter_map(|m| m["short"].as_str()).enumerate() {
                if i > 0 { place.push_str(" · "); }
                place.push_str(mk);
            }
            JumpItem::Project {
                label: p.name.as_ref().into(),
                place: place.into_boxed_str(),
                key: p.key.as_ref().into(),
                pid: pid_str_of(p).into(),
            }
        }
        JumpKind::LiveSwarm { p, entry } => JumpItem::Swarm {
            label: entry.title().into(),
            place: p.name.as_ref().into(),
            room: entry.room.as_str().into(),
            word: entry.word(),
            status: dot_word(entry.word()),
            want: entry.want_str(),
        },
        JumpKind::EndedSwarm { p, room, nav } => {
            let done = nav.state == "done";
            let (word, status) = if done { ("done", "finished") } else { ("idle", "inactive") };
            JumpItem::Swarm {
                label: nav.name.as_str().into(),
                place: p.name.as_ref().into(),
                room: room.into(),
                word,
                status,
                want: "",
            }
        }
        JumpKind::Thread { p, t, word } => {
            let place: Box<str> = match &t.src {
                Some(_) if t.machine.is_empty() => p.name.as_ref().into(),
                _ => {
                    let sh = mark_short(p, &t.machine);
                    let mut s = String::with_capacity(p.name.len() + 5 + sh.len());
                    s.push_str(&p.name);
                    s.push_str(" · ");
                    s.push_str(&sh);
                    s.into_boxed_str()
                }
            };
            let wn = want_fast(t, word);
            JumpItem::Thread {
                label: item.label.into(),
                place,
                word,
                want: wn,
                id: t.id.as_ref().into(),
                off: t.src.is_none(),
            }
        }
        JumpKind::ThreadOwned { p, t, word } => {
            let wn = want_fast(&t, word);
            JumpItem::Thread {
                label: item.label.into(),
                place: p.name.as_ref().into(),
                word,
                want: wn,
                id: t.id.as_ref().into(),
                off: false,
            }
        }
        JumpKind::LocalCached { p, id, word, machine, off } => {
            let place: Box<str> = if machine.is_empty() && !off {
                p.name.as_ref().into()
            } else {
                let sh = mark_short(p, machine);
                let mut s = String::with_capacity(p.name.len() + 5 + sh.len());
                s.push_str(&p.name);
                s.push_str(" · ");
                s.push_str(&sh);
                s.into_boxed_str()
            };
            let wn = if word != "needs" {
                match word { "failed" => "failed", "cut" | "interrupted" => "stopped", _ => "" }
            } else if let Some(t) = st.threads.get(id) {
                let mt = MergedThread {
                    machine: Cow::Borrowed(""),
                    id: Cow::Borrowed(id),
                    title: Cow::Borrowed(t.title.as_str()),
                    activity: t.activity.max(t.created),
                    pinned: t.pinned,
                    archived: t.archived,
                    src: Some(st),
                    thread: Some(t),
                    status: Cow::Borrowed(""),
                };
                want_fast(&mt, word)
            } else {
                "question"
            };
            JumpItem::Thread {
                label: item.label.into(),
                place,
                word,
                want: wn,
                id: id.into(),
                off,
            }
        }
    }).collect();
    JumpPending { hub: c.hub.to_string(), items }
}

impl JumpPending {
    fn item_to_value(hub_prefix: &str, item: &JumpItem) -> Value {
        use std::sync::OnceLock;
        static JUMP_SWARM_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        static JUMP_CHAT_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        static JUMP_PROJ_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        static JUMP_THREAD_TMPL: OnceLock<serde_json::Map<String, Value>> = OnceLock::new();
        let qid_fast = |id: &str| -> String {
            if hub_prefix.is_empty() {
                id.to_string()
            } else {
                let mut s = String::with_capacity(hub_prefix.len() + id.len());
                s.push_str(hub_prefix);
                s.push_str(id);
                s
            }
        };
        match item {
            JumpItem::Chat { label, word, want, id } => {
                let mut m = JUMP_CHAT_TMPL.get_or_init(|| {
                    let mut m = serde_json::Map::with_capacity(11);
                    m.insert("kind".into(), Value::String("thread".into()));
                    m.insert("label".into(), Value::String(String::new()));
                    m.insert("place".into(), Value::String(crate::sidebar::CHATS_TITLE.into()));
                    m.insert("chat".into(), Value::Bool(true));
                    m.insert("word".into(), Value::String(String::new()));
                    m.insert("status".into(), Value::String(String::new()));
                    m.insert("state".into(), Value::String(String::new()));
                    m.insert("want".into(), Value::String(String::new()));
                    m.insert("action".into(), Value::String("select".into()));
                    m.insert("value".into(), Value::String(String::new()));
                    m.insert("off".into(), Value::Bool(false));
                    m
                }).clone();
                let mut it = m.values_mut();
                let _ = it.next(); // kind "thread"
                *it.next().unwrap() = Value::String(label.as_ref().to_string());
                let _ = it.next(); // place CHATS_TITLE
                let _ = it.next(); // chat true
                *it.next().unwrap() = Value::String((*word).into());
                *it.next().unwrap() = Value::String(dot_word(word).into());
                *it.next().unwrap() = Value::String(turn_word(word).into());
                *it.next().unwrap() = Value::String((*want).into());
                let _ = it.next(); // action "select"
                *it.next().unwrap() = Value::String(qid_fast(id));
                Value::Object(m)
            }
            JumpItem::Project { label, place, key, pid } => {
                let mut m = JUMP_PROJ_TMPL.get_or_init(|| {
                    let mut m = serde_json::Map::with_capacity(6);
                    m.insert("kind".into(), Value::String("project".into()));
                    m.insert("label".into(), Value::String(String::new()));
                    m.insert("place".into(), Value::String(String::new()));
                    m.insert("action".into(), Value::String("project-page".into()));
                    m.insert("value".into(), Value::String(String::new()));
                    m.insert("pid".into(), Value::String(String::new()));
                    m
                }).clone();
                let mut it = m.values_mut();
                let _ = it.next(); // kind "project"
                *it.next().unwrap() = Value::String(label.as_ref().to_string());
                *it.next().unwrap() = Value::String(place.as_ref().to_string());
                let _ = it.next(); // action "project-page"
                *it.next().unwrap() = Value::String(key.as_ref().to_string());
                *it.next().unwrap() = Value::String(pid.as_ref().to_string());
                Value::Object(m)
            }
            JumpItem::Swarm { label, place, room, word, status, want } => {
                let mut m = JUMP_SWARM_TMPL.get_or_init(|| {
                    let mut m = serde_json::Map::with_capacity(8);
                    m.insert("kind".into(), Value::String("swarm".into()));
                    m.insert("label".into(), Value::String(String::new()));
                    m.insert("place".into(), Value::String(String::new()));
                    m.insert("action".into(), Value::String("room".into()));
                    m.insert("value".into(), Value::String(String::new()));
                    m.insert("word".into(), Value::String(String::new()));
                    m.insert("status".into(), Value::String(String::new()));
                    m.insert("want".into(), Value::String(String::new()));
                    m
                }).clone();
                let mut it = m.values_mut();
                let _ = it.next(); // kind "swarm"
                *it.next().unwrap() = Value::String(label.as_ref().to_string());
                *it.next().unwrap() = Value::String(place.as_ref().to_string());
                let _ = it.next(); // action "room"
                *it.next().unwrap() = Value::String(qid_fast(room));
                *it.next().unwrap() = Value::String((*word).into());
                *it.next().unwrap() = Value::String((*status).into());
                if !want.is_empty() { *it.next().unwrap() = Value::String((*want).into()); }
                Value::Object(m)
            }
            JumpItem::Thread { label, place, word, want, id, off } => {
                let mut m = JUMP_THREAD_TMPL.get_or_init(|| {
                    let mut m = serde_json::Map::with_capacity(10);
                    m.insert("kind".into(), Value::String("thread".into()));
                    m.insert("label".into(), Value::String(String::new()));
                    m.insert("place".into(), Value::String(String::new()));
                    m.insert("word".into(), Value::String(String::new()));
                    m.insert("status".into(), Value::String(String::new()));
                    m.insert("state".into(), Value::String(String::new()));
                    m.insert("want".into(), Value::String(String::new()));
                    m.insert("action".into(), Value::String("select".into()));
                    m.insert("value".into(), Value::String(String::new()));
                    m.insert("off".into(), Value::Bool(false));
                    m
                }).clone();
                let mut it = m.values_mut();
                let _ = it.next(); // kind "thread"
                *it.next().unwrap() = Value::String(label.as_ref().to_string());
                *it.next().unwrap() = Value::String(place.as_ref().to_string());
                *it.next().unwrap() = Value::String((*word).into());
                *it.next().unwrap() = Value::String(dot_word(word).into());
                *it.next().unwrap() = Value::String(turn_word(word).into());
                if !want.is_empty() { *it.next().unwrap() = Value::String((*want).into()); } else { let _ = it.next(); }
                let act_slot = it.next().unwrap();
                if *off { *act_slot = Value::String(String::new()); }
                *it.next().unwrap() = Value::String(qid_fast(id));
                if *off { *it.next().unwrap() = Value::Bool(true); }
                Value::Object(m)
            }
        }
    }

    /// Materialize into `Vec<Arc<Value>>`, reusing `Arc::clone` from `prev` for every
    /// unchanged `JumpItem` (positional fast path first, then lazy `FastMap` for shifted items).
    pub fn to_arc_values_incremental(
        &self,
        prev: Option<(&JumpPending, &[std::sync::Arc<Value>])>,
    ) -> Vec<std::sync::Arc<Value>> {
        let hub_prefix = if self.hub.is_empty() { String::new() } else { format!("{}|", self.hub) };
        let Some((prev_jp, prev_arr)) = prev.filter(|(p, arr)| p.hub == self.hub && p.items.len() == arr.len()) else {
            return self.items.iter()
                .map(|item| std::sync::Arc::new(Self::item_to_value(&hub_prefix, item)))
                .collect();
        };
        let mut prev_map: Option<crate::state::FastMap<&JumpItem, usize>> = None;
        let mut out = Vec::with_capacity(self.items.len());
        for (i, item) in self.items.iter().enumerate() {
            if prev_jp.items.get(i) == Some(item) {
                out.push(std::sync::Arc::clone(&prev_arr[i]));
                continue;
            }
            let map = prev_map.get_or_insert_with(|| {
                let mut m: crate::state::FastMap<&JumpItem, usize> =
                    crate::state::FastMap::with_capacity_and_hasher(prev_jp.items.len(), Default::default());
                for (pi, pitem) in prev_jp.items.iter().enumerate() {
                    m.entry(pitem).or_insert(pi);
                }
                m
            });
            if let Some(&old_idx) = map.get(item) {
                out.push(std::sync::Arc::clone(&prev_arr[old_idx]));
            } else {
                out.push(std::sync::Arc::new(Self::item_to_value(&hub_prefix, item)));
            }
        }
        out
    }

    pub fn into_value(self) -> Value {
        let hub_prefix = if self.hub.is_empty() { String::new() } else { format!("{}|", self.hub) };
        let out: Vec<Value> = self.items.iter()
            .map(|item| Self::item_to_value(&hub_prefix, item))
            .collect();
        Value::Array(out)
    }
}

/// What a sidebar action of the sections does to the session and which settings it writes (`setting.set` sends). None: not one of these.
pub struct Act { pub open_toggle: Option<String>, pub page: Option<String>, pub sets: Vec<(String, String)>, pub clear: Vec<String>, pub drafts: Vec<(String, String)> }
fn fold_action(st: &State, key: &str, now: u64) -> Act {
    let value = if folded_at(st, key) > 0 { String::new() } else { now.max(1).to_string() };
    Act { sets: vec![(format!("sidebar.fold.{key}"), value)], open_toggle: None, page: None, clear: vec![], drafts: vec![] }
}

/// A chevron only needs key membership. Reuse the same merged names as the picture
/// without visiting any threads or probing the project roots again.
pub fn cached_project_fold(st: &State, cm: &super::merged::CachedMerged, key: &str, now: u64) -> Option<Act> {
    (cm.projects.iter().any(|p| p.key == key) || super::botwork::folds(key, |b| st.bots_nav.contains_key(b) || crate::net::far::is(b))).then(|| fold_action(st, key, now))
}

pub fn act(st: &State, rows: &[MergedProject], action: &str, value: &str, drafts: &Value, now: u64) -> Option<Act> {
    let none = || Act { open_toggle: None, page: None, sets: vec![], clear: vec![], drafts: vec![] };
    let known = |key: &str| rows.iter().any(|p| p.key == key);
    match action {
        // a section's fold (Groups, Quiet, Archived, Recently finished, Reminders & tasks), per-project Done (n), and the project page's Done (n) / Older (m)
        "side-section" => { if !(value.starts_with("sec:group:") || value.starts_with("sec:bot:") || value == "sec:quiet" || value == "sec:all" || value == "sec:snoozed" || value == "sec:waiting.shut" || value == "sec:recent" || value == "sec:agenda" || SHUTS.iter().any(|id| value == shut_key(id)) || value == "sec:archived" || value == "page-done" || value == "page-older" || value.strip_prefix("proj-done:").is_some_and(known)) { return None } Some(Act { open_toggle: Some(value.into()), ..none() }) }
        "project-page" => { if !value.is_empty() && !known(value) { return None }
            // opening a project's page is a visit: it comes to the top of the bench (`bench_rank`)
            let sets = rows.iter().find(|p| p.key == value).and_then(|p| p.here.as_ref()).filter(|id| crate::state::visible::visit_due(st, id, now)).map(|id| vec![(format!("sidebar.visit.{id}"), now.to_string())]).unwrap_or_default();
            Some(Act { page: Some(value.into()), sets, ..none() }) }
        // another machine's thread, hidden here until something new happens there (`hidden_at`); a local thread has Settle and Archive
        "thread-hide" => {
            let id = value.rsplit_once('|').map_or(value, |(_, r)| r);
            if !crate::net::far::is(id) || !rows.iter().any(|p| p.threads.iter().any(|t| t.id == id && !t.machine.is_empty())) { return None }
            Some(Act { sets: vec![(format!("sidebar.hide.{id}"), now.to_string())], ..none() })
        }
        // settle an idle/paused swarm out of the sidebar (`sidebar.swarm.settled.<room>`): a newer post, active turn, or open ask brings it back
        "swarm-settle" => {
            let room = value.rsplit_once('|').map_or(value, |(_, r)| r);
            let r = st.rooms_nav.get(room).filter(|r| r.swarm_live())?;
            Some(Act { sets: vec![(format!("sidebar.swarm.settled.{room}"), now.max(r.last).to_string())], ..none() })
        }
        // a project row's chevron: fold its threads away, or unfold them (kept per project in the hub, so every client and restart agrees)
        // (a bot's threads fold by the same press: its key is the bot's place, present/botwork.rs)
        "project-fold" => (known(value) || super::botwork::folds(value, |_| true)).then(|| fold_action(st, value, now)),
        // (pinning an archived project brings it back: a pin is the opposite of putting it away)
        "project-pin" => { if !known(value) { return None } let on = pinned_at(st, value) > 0;
            let mut sets = vec![(format!("sidebar.pin.{value}"), if on { String::new() } else { now.to_string() })];
            if !on && archived_at(st, value) > 0 { sets.push((format!("sidebar.archived.{value}"), String::new())); }
            Some(Act { sets, ..none() }) }
        // a group's name, from its rename field (`@f.group.<gid>`); an empty name gives the group back its automatic one
        "group-rename" => {
            // "<gid>\u{1f}<name>" (the phones), else the field `@f.group.<gid>`
            let (gid, name) = match value.split_once('\u{1f}') { Some((g, n)) => (g, n.to_string()), None => (value, drafts[format!("@f.group.{value}")].as_str().unwrap_or("").to_string()) };
            let name = name.trim().chars().take(40).collect::<String>();
            if gid.is_empty() { return None }
            // a merged group's name goes on each of its ids, so it stays one group under the new name
            let sets = Groups::of(st, rows).members(gid).into_iter().map(|g| (format!("sidebar.group.name.{g}"), name.clone())).collect();
            Some(Act { sets, clear: vec![format!("@f.group.{gid}")], ..none() })
        }
        // GPUI's Rename group: the hub's rename bar (kind "group"; commands/actions.rs `rename-save` writes the name)
        "group-rename-start" => {
            if value.is_empty() { return None }
            let all = Groups::of(st, rows); let gid = all.id(value); let name = all.name(st, &gid);
            Some(Act { drafts: vec![("@ren".into(), gid), ("@ren.kind".into(), "group".into()), ("@ren.inline".into(), String::new()), ("@ren.owner".into(), String::new()), ("@f.title".into(), name)], ..none() })
        }
        // a project moved: "<key>\u{1f}<gid>", or "<key>\u{1f}+<new group's name>"; "<key>\u{1f}" puts it back in its automatic group
        "group-move" => {
            let (key, to) = value.split_once('\u{1f}')?; if !known(key) { return None }
            if let Some(name) = to.strip_prefix('+') { return Some(Act { sets: new_group_sets(key, name)?, ..none() }) }
            let to = if to.is_empty() { String::new() } else { Groups::of(st, rows).id(to) };
            Some(Act { sets: vec![(format!("sidebar.group.of.{key}"), to)], ..none() })
        }
        // New group… (GPUI): the rename bar asks its name (kind "group-new"; commands/actions.rs `rename-save` moves the project into it)
        "group-new-start" => {
            if !known(value) { return None }
            Some(Act { drafts: vec![("@ren".into(), value.into()), ("@ren.kind".into(), "group-new".into()), ("@ren.inline".into(), String::new()), ("@ren.owner".into(), String::new()), ("@f.title".into(), String::new())], ..none() })
        }
        // Make quiet: the project goes to Quiet (and is unpinned) until something new happens in it or Back to Active; nothing of it is deleted
        "project-archive" => {
            if !known(value) { return None }
            if rows.iter().find(|p| p.key == value).map_or(false, |p| made_quiet(st, p)) { return Some(Act { sets: vec![(format!("sidebar.archived.{value}"), String::new())], ..none() }) }
            Some(Act { sets: vec![(format!("sidebar.archived.{value}"), now.to_string()), (format!("sidebar.pin.{value}"), String::new())], ..none() })
        }
        // Waiting on (`<key>\u{1f}<kind>`), Resume (`<key>\u{1f}`), Check back in (`<key>\u{1f}+3d`): `wait_sets`
        "project-wait" => { let (key, what) = value.split_once('\u{1f}')?; let p = rows.iter().find(|p| p.key == key)?; Some(Act { sets: wait_sets(st, p, what, now)?, ..none() }) }
        // Recent's Settle n: each project named goes to Quiet as Make quiet puts it (one already quiet, pinned or waiting is left alone)
        "projects-settle" => {
            let sets: Vec<(String, String)> = value.split('\u{1f}').filter_map(|k| rows.iter().find(|p| p.key == k)).filter(|p| !made_quiet(st, p) && pinned_at(st, &p.key) == 0 && wait_for(st, p).is_none())
                .map(|p| (format!("sidebar.archived.{}", p.key), now.to_string())).collect();
            if sets.is_empty() { return None }
            // what it took, so Quiet's head can bring it back (Undo n) for SWEEP_UNDO
            let mark = format!("{now}\u{1f}{}", sets.iter().map(|x| x.0["sidebar.archived.".len()..].to_string()).collect::<Vec<_>>().join("\u{1f}"));
            let mut sets = sets; sets.push((SWEPT.to_string(), mark));
            Some(Act { sets, ..none() })
        }
        // Undo n (Quiet's head): the projects the last sweep made quiet come back
        "projects-unsettle" => {
            let mut sets: Vec<(String, String)> = value.split('\u{1f}').filter_map(|k| rows.iter().find(|p| p.key == k)).filter(|p| made_quiet(st, p)).map(|p| (format!("sidebar.archived.{}", p.key), String::new())).collect();
            if sets.is_empty() { return None } sets.push((SWEPT.to_string(), String::new()));
            Some(Act { sets, ..none() })
        }
        // Every unread finished thread's newest reply as read ("*" = all unread, or explicit ids): `push.mark_all_read` takes its threads from here, and a
        // client that still holds the head action of an older hub (Mark all read) sends it itself
        "recent-read-all" => {
            let mut sets = vec![];
            let mut seen = HashSet::new();
            let mark = |tid: &str, sets: &mut Vec<(String, String)>, seen: &mut HashSet<String>| {
                if !seen.insert(tid.to_string()) { return }
                let out = { let o = get(st, &format!("autosettle.output.{tid}")); if o.is_empty() { st.ext.sum.get(tid).map_or("", |s| s.output.as_str()) } else { o } };
                if !out.is_empty() && out != get(st, &format!("autosettle.read.{tid}")) {
                    sets.push((format!("autosettle.read.{tid}"), out.to_string()));
                }
            };
            if value == "*" {
                for p in rows {
                    for t in &p.threads {
                        if t.archived || !t.machine.is_empty() || st.swarm_of.contains_key(t.id.as_ref()) { continue }
                        let f = facts(st, p, t, now);
                        if listed(&f) && !snoozed(&f, now) && now.saturating_sub(f.t.activity) <= UNREAD_KEEP && unread(&f) {
                            mark(&f.t.id, &mut sets, &mut seen);
                        }
                    }
                }
            } else {
                for raw in value.split('\u{1f}').filter(|s| !s.is_empty()) {
                    let tid = raw.rsplit('|').next().unwrap_or(raw);
                    mark(tid, &mut sets, &mut seen);
                }
            }
            if sets.is_empty() { return None }
            Some(Act { sets, ..none() })
        }
        // Save reordered sidebar tabs (`crew,focus,projects`, synced across clients)
        // Fold or unfold a pane of the sidebar (`<id>`), on every client
        "pane-fold" => {
            let id = DEFAULT_TABS.iter().copied().find(|d| *d == value)?;
            let mut shut = parse_pane_shut(get(st, PANE_SHUT));
            if let Some(i) = shut.iter().position(|x| *x == id) { shut.remove(i); } else { shut.push(id); }
            Some(Act { sets: vec![(PANE_SHUT.to_string(), shut.join(","))], ..none() })
        }
        // The panes' height weights after a divider was dragged (`crew=25,focus=45,projects=30`)
        "pane-size" => {
            if !value.contains('=') { return None }
            Some(Act { sets: vec![(PANE_SIZE.to_string(), parse_pane_sizes(value).iter().map(|(k, n)| format!("{k}={n}")).collect::<Vec<_>>().join(","))], ..none() })
        }
        "tabs-order" => {
            let ord = parse_tab_order(value);
            Some(Act { sets: vec![(SIDE_TABS.to_string(), ord.join(","))], ..none() })
        }
        // Task folders: create directly (`<projectKey>\u{1f}<title>` or `<projectKey>\u{1f}<title>\u{1f}<threadId>`)
        "folder-new" => {
            let mut parts = value.split('\u{1f}');
            let key = parts.next().unwrap_or("");
            let title = parts.next().unwrap_or("");
            let tid = parts.next().map(|s| s.rsplit_once('|').map_or(s, |(_, r)| r)).filter(|s| !s.is_empty());
            if !known(key) { return None }
            let (_, sets) = new_folder_sets(st, key, title, now, tid)?;
            Some(Act { sets, ..none() })
        }
        // Task folders (GPUI): open the rename bar to name a new folder (`<projectKey>` or `<projectKey>\u{1f}<threadId>`)
        "folder-new-start" => {
            let (key, tid) = value.split_once('\u{1f}').unwrap_or((value, ""));
            if !known(key) { return None }
            let raw_tid = tid.rsplit_once('|').map_or(tid, |(_, r)| r);
            Some(Act { drafts: vec![("@ren".into(), key.into()), ("@ren.kind".into(), "folder-new".into()), ("@ren.inline".into(), String::new()), ("@ren.owner".into(), raw_tid.into()), ("@f.title".into(), String::new())], ..none() })
        }
        // Task folders: rename directly (`<fid>\u{1f}<title>`); blank title is a no-op
        "folder-rename" => {
            let (fid, raw_title) = value.split_once('\u{1f}')?;
            folder_get(st, fid)?;
            let name = clean_folder_title(raw_title);
            if name.is_empty() { return Some(none()) }
            Some(Act { sets: vec![(format!("{FOLDER_NAME}{fid}"), name)], ..none() })
        }
        // Task folders (GPUI): open inline/bar rename on a folder (`<fid>`)
        "folder-rename-start" => {
            let fld = folder_get(st, value)?;
            Some(Act { drafts: vec![("@ren".into(), fld.id), ("@ren.kind".into(), "folder".into()), ("@ren.inline".into(), String::new()), ("@ren.owner".into(), String::new()), ("@f.title".into(), fld.title)], ..none() })
        }
        // Task folders: delete folder (non-destructive; its threads return to top-level)
        "folder-delete" => {
            let sets = delete_folder_sets(st, value)?;
            Some(Act { sets, ..none() })
        }
        // Task folders: collapse or expand a folder (persisted in hub settings)
        "folder-fold" => {
            folder_get(st, value)?;
            let on = folder_folded_at(st, value) > 0;
            Some(Act { sets: vec![(format!("{FOLDER_FOLD}{value}"), if on { String::new() } else { now.max(1).to_string() })], ..none() })
        }
        // Task folders: file a thread into a folder (`<threadId>\u{1f}<fid>`) or unfile (`<threadId>\u{1f}`).
        // Dropping onto a collapsed folder auto-opens it so the thread is immediately visible.
        "thread-file" => {
            let (raw_th, fid) = value.split_once('\u{1f}')?;
            let tid = raw_th.rsplit_once('|').map_or(raw_th, |(_, r)| r);
            if tid.is_empty() { return None }
            let proj = rows.iter().find(|p| p.threads.iter().any(|t| t.id == tid && t.machine.is_empty() && !t.archived && !t.pinned))?;
            let mut sets = vec![];
            if !fid.is_empty() {
                let fld = folder_get(st, fid)?;
                if fld.project != proj.key { return None }
                sets.push((format!("{FOLDER_OF}{tid}"), fld.id.clone()));
                if folder_folded_at(st, &fld.id) > 0 {
                    sets.push((format!("{FOLDER_FOLD}{}", fld.id), String::new()));
                }
            } else {
                sets.push((format!("{FOLDER_OF}{tid}"), String::new()));
            }
            Some(Act { sets, ..none() })
        }
        _ => None,
    }
}

/// The open folds of the session (`open.sec:*`, `open.proj-done:*`, `open.page-done` and `open.page-older`).
pub fn opened(session: &Value) -> HashSet<String> {
    session["open"].as_object().into_iter().flatten().filter(|(k, v)| (k.starts_with("sec:") || k.starts_with("proj-done:") || *k == "page-done" || *k == "page-older") && v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect()
}
/// A count of each section's rows by id, for tests and the e2e (what the person would see at a glance).
#[cfg(test)]
pub fn census(sections: &Value) -> HashMap<String, usize> {
    sections.as_array().into_iter().flatten().map(|s| (s["id"].as_str().unwrap_or("").to_string(), s["count"].as_u64().unwrap_or(s["rows"].as_array().map_or(0, |r| r.len() as u64)) as usize)).collect()
}

#[cfg(test)]
pub(crate) fn profile_sections_phases(st: &State, rows: &[MergedProject], c: &Ctx, iters: usize) {
    use std::time::Instant;
    let mut t_facts = 0.0f64;
    let mut t_swarm_cache_false = 0.0f64;
    let mut t_swarm_cache_true = 0.0f64;
    let mut t_sbp = 0.0f64;
    let mut t_build_with = 0.0f64;
    let mut t_build_with_cc = 0.0f64;
    let mut t_build_with_all_open = 0.0f64;
    let mut t_jump = 0.0f64;
    let mut t_proj_row_unfolded_p0 = 0.0f64;
    let mut t_proj_row_folded = 0.0f64;
    let mut open_all = c.open.clone();
    open_all.insert("sec:all".to_string());
    let c_all = Ctx { open: &open_all, ..*c };

    for _ in 0..iters {
        let t0 = Instant::now();
        let uber_local = st.bots_nav.get(get(st, "uber.bot")).map(|b| b.thread.as_str()).filter(|x| !x.is_empty());
        let pre_local = StateFactsPre::of(st);
        let mut kbuf = String::with_capacity(48);
        let total_threads: usize = rows.iter().map(|p| p.threads.len()).sum();
        let mut fb_flat: Vec<Th> = Vec::with_capacity(total_threads);
        let mut fb_ranges: Vec<(usize, usize)> = Vec::with_capacity(rows.len());
        let mut fflags: Vec<ProjFlags> = Vec::with_capacity(rows.len());
        let has_sel = !c.selected.is_empty();
        let every_mode = !attention_only(st);
        let sel_proj_local = if has_sel { st.threads.get(c.selected).map(|t| t.project.as_str()) } else { None };
        for p in rows {
            let start_off = fb_flat.len();
            let mut pf = ProjFlags::default();
            let mut prev_act = u64::MAX;
            let has_pagehost = pre_local.has_pagehost;
            let check_sel = has_sel && sel_proj_local.is_some() && p.here.as_deref() == sel_proj_local;
            for t in &p.threads {
                if !t.archived { pf.unarchived_count += 1; }
                let unhid = facts_here_fast_pre(t, uber_local, Some(&pre_local), &mut kbuf);
                if listed_pre(&unhid, has_pagehost) {
                    let idx = (fb_flat.len() - start_off) as u32;
                    if unhid.needs || unhid.show || matches!(unhid.word, "running" | "monitoring" | "limit") {
                        if unhid.needs { pf.has_needs = true; pf.needs_count_unsnoozed += 1; }
                        if matches!(unhid.word, "running" | "monitoring" | "limit")
                            || (unhid.word == "needs" && unhid.t.thread.or_else(|| unhid.t.src.and_then(|s| s.threads.get(unhid.t.id.as_ref()))).map_or(false, |x| x.turn == Turn::Running))
                        {
                            pf.running_count_unsnoozed += 1;
                        }
                        if !unhid.needs && unhid.show && !unhid.kid && live(unhid.word) { pf.has_running = true; }
                        if (unhid.show && !unhid.kid) || unhid.needs || matches!(unhid.word, "running" | "monitoring" | "limit") { pf.has_shows_unsnoozed = true; }
                        if unhid.needs || unhid.show {
                            pf.special_count += 1;
                            pf.special_indices.push(idx);
                        }
                    }
                    if every_mode && !unhid.kid && !unhid.t.archived {
                        if is_done_fold(&unhid) {
                            pf.every_done_count += 1;
                            if pf.every_done_indices.len() < PAGE {
                                pf.every_done_indices.push(idx);
                            }
                        } else {
                            pf.every_active_count += 1;
                            if unhid.t.pinned {
                                pf.every_pinned_active.push(idx);
                            } else if pf.every_unpinned_active.len() < PAGE {
                                pf.every_unpinned_active.push(idx);
                            }
                        }
                    }
                    if check_sel && pf.selected_idx.is_none() && unhid.t.id == c.selected {
                        pf.selected_idx = Some(idx);
                    }
                    let act = unhid.t.activity;
                    if act > pf.max_activity { pf.max_activity = act; }
                    if act > prev_act { pf.threads_desc = false; }
                    prev_act = act;
                    fb_flat.push(unhid);
                }
            }
            fb_ranges.push((start_off, fb_flat.len()));
            fflags.push(pf);
        }
        let fb = FactsTable { flat: fb_flat, ranges: fb_ranges };
        t_facts += t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let sc_false = SwarmCache::from_states_for(vec![st], false, c.now);
        t_swarm_cache_false += t1.elapsed().as_secs_f64() * 1000.0;

        let t2 = Instant::now();
        let sc_true = SwarmCache::from_states_for(vec![st], true, c.now);
        t_swarm_cache_true += t2.elapsed().as_secs_f64() * 1000.0;

        let t3 = Instant::now();
        let sbp: Vec<Vec<SwarmRef<'_>>> = rows.iter().map(|p| sc_false.swarm_refs_of(p)).collect();
        t_sbp += t3.elapsed().as_secs_f64() * 1000.0;

        let t4 = Instant::now();
        let (sec_built, _, chats_built, _) = std::hint::black_box(build_with(st, rows, &Value::Null, c, &fb, Some(&fflags), &pre_local, &sc_false, &sbp, false, None, None));
        t_build_with += t4.elapsed().as_secs_f64() * 1000.0;

        let t4b = Instant::now();
        let _ = std::hint::black_box(build_with(st, rows, &Value::Null, c, &fb, Some(&fflags), &pre_local, &sc_false, &sbp, false, chats_built.clone(), None));
        t_build_with_cc += t4b.elapsed().as_secs_f64() * 1000.0;

        let t4c = Instant::now();
        let _ = std::hint::black_box(build_with(st, rows, &Value::Null, &c_all, &fb, Some(&fflags), &pre_local, &sc_false, &sbp, false, chats_built, None));
        t_build_with_all_open += t4c.elapsed().as_secs_f64() * 1000.0;
        let _ = sec_built;

        let t5 = Instant::now();
        let empty_ov = HashMap::new();
        let _ = std::hint::black_box(jump_with_overrides(st, rows, c, &fb, &empty_ov, Some(&fflags), &sc_true));
        t_jump += t5.elapsed().as_secs_f64() * 1000.0;

        // Time single project_row on unfolded p000 (2383 threads) and a folded bench project
        let lookups = SidebarLookups::of(st);
        let folders = folders_by_project(st);
        let fot = HashMap::new();
        let peering = peering_live_targets();
        let t6 = Instant::now();
        let _ = std::hint::black_box(project_row(st, c, &rows[0], fb.get(0), &sbp[0], None, "", &[], &folders, &fot, Some(&peering), &lookups, false, Some(&fflags[0]), true));
        t_proj_row_unfolded_p0 += t6.elapsed().as_secs_f64() * 1000.0;

        if let Some(fi) = rows.iter().position(|p| lookups.folded_at(&p.key) > 0) {
            let t7 = Instant::now();
            let _ = std::hint::black_box(project_row(st, c, &rows[fi], fb.get(fi), &sbp[fi], None, "", &[], &folders, &fot, Some(&peering), &lookups, false, Some(&fflags[fi]), false));
            t_proj_row_folded += t7.elapsed().as_secs_f64() * 1000.0;
        }
    }
    let d = iters as f64;
    eprintln!(
        "  [sections sub-phases]\n    \
         Loop 1 (facts_here_fast_pre)      = {:.3}ms\n    \
         SwarmCache (need_all_ended=false) = {:.3}ms\n    \
         SwarmCache (need_all_ended=true)  = {:.3}ms\n    \
         swarms_by_proj                    = {:.3}ms\n    \
         build_with (chats uncached)       = {:.3}ms\n    \
         build_with (chats cached)         = {:.3}ms\n    \
         build_with (sec:all open)         = {:.3}ms\n    \
         jump_with_overrides               = {:.3}ms\n    \
         project_row (p000 unfolded 2383t) = {:.3}ms\n    \
         project_row (1 folded bench proj) = {:.3}ms",
        t_facts / d, t_swarm_cache_false / d, t_swarm_cache_true / d,
        t_sbp / d, t_build_with / d, t_build_with_cc / d, t_build_with_all_open / d, t_jump / d,
        t_proj_row_unfolded_p0 / d, t_proj_row_folded / d,
    );
}

#[cfg(test)]
#[path = "sections_tests.rs"]
mod tests;
