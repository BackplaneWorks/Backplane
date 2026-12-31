//! An existing thread joins a swarm (docs/SWARM.md, "Existing threads"): `swarm_create`'s `members: [{thread, role?}]` and `swarm_control add`'s
//! `thread`. The thread stays what it is: its history, its provider session, its folder and its title. It gets a name on the board and the brief, and
//! hears the board as every member does. It leaves (removed, or the swarm over) back to its project's list, with nothing of it lost.
//!
//! **What marks it.** Its member record (`room.member.<room>.thread:<id>`) has `adopted`, when it joined (seconds). The hub's state reads that to list
//! it in its project again once the swarm is over (a thread started for a swarm stays with its swarm).
//!
//! **The brief comes first.** From before the room lists it until its brief is handed over the thread is `joining`: the board gives it nothing. The
//! brief itself is a deferred wake: an idle thread starts a turn with it, a running Claude turn takes it in place, any other running turn is not cut
//! short and has it with its next Backplane tool result or at its end.
use super::{far::gs, rpc::{now_s, Bots}, swarm::{self, ThreadInfo}, world::{Room, World, THREAD}, xswarm};
use crate::net::far as farid;
use crate::agents::first::Words;
use serde_json::{json, Value};
use std::sync::Arc;

/// An existing thread a member spec names: its id here (`<link>~<id>` for one on a linked machine) and what it is.
#[derive(Clone, Debug)]
pub(super) struct Adopted { pub thread: String, pub info: ThreadInfo }
impl Adopted {
    pub fn link(&self) -> Option<String> { farid::is(&self.thread).then(|| farid::link(&self.thread)) }
    /// its board record: the name it was given, its own provider and model, and when it joined
    pub fn meta(&self, name: &str, color: &str, role: &str, now: u64) -> Value {
        json!({"name":name,"color":color,"role":role,"provider":self.info.provider,"model":self.model(),"adopted":now.max(1)})
    }
    pub fn model(&self) -> String { crate::settings::models::sanitize_model_now(&self.info.provider, &self.info.model) }
    /// `"<title>" (<id>)`, as an error names it
    pub fn say(&self) -> String { say(&self.thread, &self.info) }
    /// what its joining commits besides the room: a settled thread is active again
    pub fn wake_ev(&self, now: u64) -> Option<Value> { (self.info.settled && !farid::is(&self.thread)).then(|| json!({"$":"ThreadUnsettled","id":self.thread,"at":now})) }
}
pub(super) fn say(id: &str, i: &ThreadInfo) -> String { if i.title.trim().is_empty() { format!("thread {id}") } else { format!("\"{}\" ({id})", i.title.trim()) } }

pub use crate::state::visible::adopted_at;

/// What an existing thread is told besides the brief every member gets.
pub(super) fn standing(joining: bool) -> &'static str {
    if joining { "\n\nThis is your own thread, now also a member of this swarm. Keep all you know and have done here, your folder and your work: nothing of it is reset. Finish or park the step you are on, read the board, then post what you bring: what you have done and found, what is open, and a claim on any file you are changing." }
    else { "\n\nThis is your own thread, now also a member of this swarm. Keep all you know and have done here, your folder and your work: nothing of it is reset. Finish or park the step you are on, then post what you bring: what you have done and found, what is open, and a claim on any file you are changing." }
}
fn clip(t: &str, n: usize) -> String { let t = t.trim(); if t.chars().count() <= n { t.to_string() } else { format!("{}…", t.chars().take(n).collect::<String>().trim_end()) } }
/// The board so far, for a thread that joins a swarm under way: how it started, the open claims, the newest posts. "" for a board with nothing on it.
pub(super) fn catch_up(room: &str, first: Option<&Value>, claims: &[(String, String, Value)], newest: &[&Value]) -> String {
    let mut s = String::new();
    if let Some(f) = first { s.push_str(&format!("\n- hub ({}): {}", gs(f, "id"), clip(gs(f, "text"), 2000))) }
    for (post, who, c) in claims {
        let files: Vec<&str> = c["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        s.push_str(&format!("\n- open claim ({post}): {who} {} {}", if c["state"] == "held" { "holds" } else { "waits for" }, files.join(", ")));
    }
    for p in newest {
        let tags = p["tags"].as_array().filter(|a| !a.is_empty()).map(|a| format!(" [{}]", a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))).unwrap_or_default();
        s.push_str(&format!("\n- {}{tags} ({}): {}", gs(p, "from"), gs(p, "id"), clip(gs(p, "text"), 400)));
    }
    if s.is_empty() { s } else { format!("\n\nThe board so far:{s}\n(room_read {{room: \"{room}\"}} has it whole.)") }
}

/// A thread between its place in the room and its brief: while this lives the board gives it nothing. However the joining ends, it goes.
pub(super) struct Joining { bots: Arc<Bots>, key: (String, String) }
impl Drop for Joining { fn drop(&mut self) { self.bots.swarm.joining.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.key); } }

/// Why a thread may not join `room` ("" for one not made yet), by what this machine's rooms and bots say of it. The caller holds the writer lock from
/// here to its commit, so two swarms cannot both take one thread.
pub(super) fn may_join(w: &World, a: &Adopted, room: &str) -> Result<(), String> {
    let id = a.thread.as_str();
    if w.is_bot_thread(id) || w.run_is(id) || w.run_bot(id).is_some() || w.chat_is(id) { return Err(format!("{} is a bot's thread: it works for its bot and cannot be a swarm's member", a.say())) }
    if let Some(r) = in_swarm(w, id, room) { return Err(format!("{} is already in the swarm \"{}\" (room {}): remove it there or let that swarm end first", a.say(), r.name, r.id)) }
    Ok(())
}
/// The live swarm (active or paused) a thread is in, other than `but`.
pub(super) fn in_swarm<'a>(w: &'a World, thread: &str, but: &str) -> Option<&'a Room> {
    w.member_rooms.get(thread)?.iter().filter(|id| id.as_str() != but).filter_map(|id| w.room(id)).find(|r| r.swarm() && !r.ended())
}
/// A thread keeps its own project, so it joins a swarm of that project only.
pub(super) fn same_project(w: &World, a: &Adopted, project: &str) -> Result<(), String> {
    if a.info.project == project { return Ok(()) }
    let name = |p: &str| w.projects.get(p).map(|x| x.0.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| p.to_string());
    Err(format!("{} works {}, and this swarm is on {}: a thread joins a swarm of its own project", a.say(), if a.info.project.is_empty() { "in no project".into() } else { format!("in {}", name(&a.info.project)) }, name(project)))
}

impl Bots {
    /// The existing thread a member spec names with `thread`, as an id here: `self` is the caller's own; a row's id may carry its hub (`<hub>|<id>`);
    /// `machine` with a bare id is that machine's thread. None: the spec is a new member's.
    pub(super) fn adopt_id(&self, by: &str, m: &Value) -> Result<Option<String>, String> {
        let word = match m.get("thread") { None | Some(Value::Null) => return Ok(None), Some(Value::String(s)) => s.trim(), Some(_) => return Err("thread is a thread's id (thread_list shows them)".into()) };
        if word.is_empty() { return Ok(None) }
        let word = word.rsplit('|').next().unwrap_or(""); let word = word.strip_prefix(THREAD).unwrap_or(word);
        let id: &str = if word.eq_ignore_ascii_case("self") { if by.is_empty() { return Err("thread: \"self\" is for a thread that calls this itself: give the thread's id".into()) } by } else { word };
        if id.is_empty() || id.contains(char::is_whitespace) { return Err(format!("\"{word}\" is no thread id (thread_list shows them)")) }
        let link = self.member_machine(m)?;
        if !farid::is(id) { return Ok(Some(match link { Some(l) => farid::id(&l, id), None => id.to_string() })) }
        let own = farid::link(id);
        if link.is_some_and(|l| l != own) { return Err(format!("{id} is not a thread of the machine named: leave machine out, the id says where it runs")) }
        if !self.machines().iter().any(|x| x.0 == own) && self.x_link_away(&own).is_none() { return Err(format!("no linked machine has the link {own} ({id})")) }
        Ok(Some(id.to_string()))
    }
    /// A member spec's existing thread and what it is, asked of its own machine. None: a new member's spec. Called with no lock held.
    /// `room`: the swarm it is to join ("" for one not made yet); being in that one already is no refusal.
    pub(super) async fn adopt_spec(&self, by: &str, m: &Value, room: &str) -> Result<Option<Adopted>, String> {
        let Some(thread) = self.adopt_id(by, m)? else { return Ok(None) };
        let a = if farid::is(&thread) { let link = farid::link(&thread); let info = self.x_look(&link, &farid::local(&thread), room).await.map_err(|e| format!("{thread} on {}: {e}", self.x_machine(&link)))?; Adopted { thread, info } }
            else { self.adopt_local(by, &thread).await? };
        // it keeps the agent it has: one asked to be another is a mistake to say, not to take silently
        let want = gs(m, "provider"); if !want.is_empty() && !want.eq_ignore_ascii_case(&a.info.provider) { return Err(format!("{} runs on {}, not {want}: an existing thread keeps its agent (leave provider and model out)", a.say(), a.info.provider)) }
        Ok(Some(a))
    }
    /// A thread of this machine that `by` ("" for the person) may put in a swarm: there, not archived, and one `by` could write to.
    pub(super) async fn adopt_local(&self, by: &str, thread: &str) -> Result<Adopted, String> {
        let Some(info) = self.inbox.info(thread).await else { return Err(format!("there is no thread {thread} (thread_list shows them; one on another machine is <link>~<id>)")) };
        if info.gone { return Err(format!("{} is archived or deleted: unarchive it before it joins a swarm", say(thread, &info))) }
        if !by.is_empty() && by != thread && !self.inbox.reaches(by, thread).await { return Err(format!("{} is not in this project: a thread can add only the threads it could write to", say(thread, &info))) }
        Ok(Adopted { thread: thread.to_string(), info })
    }
    /// Marks a thread as joining (before the commit that lists it in the room).
    pub(super) fn joining(self: &Arc<Self>, room: &str, thread: &str) -> Joining {
        let key = (room.to_string(), thread.to_string()); self.swarm.joining.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone()); Joining { bots: self.clone(), key }
    }
    /// Its brief's id and the event that owes it (agents/first.rs), for the commit that puts it into the room: the hub may end before it has it.
    pub(super) fn brief_owed(&self, room: &str, thread: &str, prompt: &str, now: u64) -> (String, Value) {
        let id = format!("room:{room}:join:{}", self.id("j", now)); let ev = Words { ride: true, ..Words::new(prompt) }.ev(thread, &id, now); (id, ev)
    }
    /// Hands a thread that just joined its brief, then what the board said meanwhile.
    pub(super) async fn onboard(self: &Arc<Self>, j: Joining, id: &str, prompt: &str) -> Result<(), String> {
        let (room, th) = j.key.clone();
        let r = self.inbox_defer(&th, id, prompt).await; drop(j); r?;
        let paused = { let w = self.world_read().await; w.room(&room).map_or(true, Room::paused) };
        if !paused { self.give_later(&room, std::slice::from_ref(&th), &[], now_s()).await }
        Ok(())
    }
    /// The board so far, for a thread joining `r` (read before it joins: what comes after reaches it as wakes).
    pub(super) async fn board_so_far(&self, r: &Room) -> String {
        let (lines, claims) = { let w = self.world_read().await;
            let claims: Vec<(String, String, Value)> = swarm::claims_of(&w, &r.id).into_iter().map(|(p, c)| { let th = gs(&c, "thread").to_string(); let nm = swarm::member_name(&w, &r.id, &format!("{THREAD}{th}"));
                (p, xswarm::label(&nm, &if farid::is(&th) { self.x_machine(&farid::link(&th)) } else { String::new() }), c) }).collect();
            (w.room_lines.get(&r.id).cloned().unwrap_or_default(), claims) };
        let first = self.read_room_events_async(&lines[..lines.len().min(1)], 1, "").await;
        let recent = self.read_room_events_async(&lines, 40, "").await;
        let mut newest: Vec<&Value> = recent.iter().rev().map(|(_, e)| e.as_ref()).filter(|e| e["guard"] != true).take(8).collect(); newest.reverse();
        catch_up(&r.id, first.first().map(|(_, e)| e.as_ref()).filter(|e| e["guard"] == true), &claims, &newest)
    }
    /// Whether the thread that started a swarm is told of its pauses and its end as its starter: not while it works in another live swarm. One that is a
    /// member of this very swarm is: the board wakes nobody with either.
    pub(super) async fn starter_hears(&self, r: &Room) -> bool { !r.by.is_empty() && { let w = self.world_read().await; in_swarm(&w, &r.by, &r.id).is_none() } }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_member_record_says_when_an_existing_thread_joined() {
        assert_eq!(adopted_at(r#"{"name":"opus","adopted":17}"#), 17);
        assert_eq!((adopted_at(r#"{"name":"opus"}"#), adopted_at(""), adopted_at(r#"{"name":"\"adopted\""}"#)), (0, 0, 0));
        let a = Adopted { thread: "t1".into(), info: ThreadInfo { provider: "claude".into(), settled: true, ..Default::default() } };
        assert_eq!(adopted_at(&a.meta("opus", "#fff", "", 9).to_string()), 9);
        assert_eq!(a.wake_ev(9).unwrap()["$"], "ThreadUnsettled");
        assert!(Adopted { thread: "L1~t1".into(), ..a }.wake_ev(9).is_none(), "its own machine wakes it");
    }
    #[test] fn the_board_so_far_names_the_start_the_claims_and_the_newest_posts() {
        assert_eq!(catch_up("r1", None, &[], &[]), "");
        let (start, long) = (json!({"id":"p0","from":"hub","text":"Swarm started by you with opus.","guard":true}), json!({"id":"p1","from":"opus","text":"x".repeat(900),"tags":["idea"]}));
        let s = catch_up("r1", Some(&start), &[("p2".into(), "codex@Desk".into(), json!({"files":["a.rs","b.rs"],"state":"waiting"}))], &[&long]);
        assert!(s.contains("Swarm started by you with opus.") && s.contains("(p2): codex@Desk waits for a.rs, b.rs") && s.contains("- opus [idea] (p1): xxx") && s.contains("…\n(room_read {room: \"r1\"}"), "{s}");
        assert!(s.len() < 800, "a long post is clipped: {}", s.len());
    }
}
