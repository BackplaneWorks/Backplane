//! Which messages the agent of a thread was given and may not have read yet, kept in the log (`ride.given.<thread>`: their ids; the texts stand in the thread), so that a restart of the hub, or a start that failed, loses none of it.
//!
//! A message is written here in the same commit that puts it in the thread, before the agent's process gets it. It leaves when the agent has surely taken it: something of
//! the agent came after it, and `SURE` has passed (the CLI writes its own session file a little later than its output), or its turn is over. What is still here when the next
//! process input is made goes with that input, whole and in order, whatever starts it: the turn that carries on after a restart, or, days later, the person's next message.
//!
//! It costs no commit of its own: it is one more event in the commit that posts the message, and in whichever commit comes next once it is taken. A hub killed between the two
//! says the message again, which is the side to err on.
//!
//! What each provider can say of "read". Claude Code since 2.1.286 names every message it starts (`command_lifecycle`): exact. An older one, and every other provider
//! (one process a turn, the text in its first input), only shows that it is at work: what started the process counts as taken with its first output, and with an old
//! Claude a message into a running turn stays here until that turn ends. So those may hear a message again they had read, and none is lost.
use super::cmds::Cmds;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Claude Code writes a message to its session file 4 to 89 ms after it says it on its output (2.1.356, 13 messages, 26 Dec 2026): a process killed in between resumes without it.
/// More than twenty times that, for a slow disk: too long says a message twice, too short loses it.
pub const SURE: Duration = Duration::from_secs(2);
/// How much of it is told whole. Above that the newest are, the person's own first, and the others are named.
pub const MAX: usize = 20_000;
/// A thread whose carried-on turn is cut before its agent did anything goes on again only so often: a hub that dies of the turn itself must not start it for ever.
pub const TRIES: u64 = 3;
pub const HEAD: &str = "[Backplane] This came in for you just before your last run was cut short, in case you had not read it yet (oldest first):";

/// Kept under `ride.`, whose values never go to a client (hub.rs `wire_blank`).
pub fn key(th: &str) -> String { format!("ride.given.{th}") }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct One {
    pub id: String, pub by: String, pub text: String,
    /// its text stands in the thread, so the log gets the id alone (a wake's note is nowhere else)
    pub posted: bool,
    /// how many turns were started to give it again
    pub n: u64,
    /// a turn ended well without it (a slash command took its place): it is no leftover of a hub that does not know this list
    pub kept: bool,
    /// an agent wrote it for a thread it launched, though it stands there as the person's first message: only a skill it begins with is meant (skills.rs `Said`)
    pub lead: bool,
}
#[derive(Clone, Debug, Default)]
struct Now { one: One, /** part of the turn that runs: in its input already */ turn: bool, /** that input went to a process */ sent: bool, /** as this Claude command */ uuid: String, /** it was that process's first input */ first: bool, /** when the agent was first heard after it */ heard: Option<Instant>, /** the hub's own words a cut turn goes on with: said anew each time, so never in the log */ words: bool }

pub fn read(v: &str) -> Vec<One> {
    let s = |x: &Value, k: &str| x[k].as_str().unwrap_or("").to_string();
    serde_json::from_str::<Value>(v).ok().and_then(|j| j.as_array().map(|a| a.iter().map(|x| One { id: s(x, "id"), by: s(x, "by"), text: s(x, "text"), posted: x["text"].is_null(), n: x["n"].as_u64().unwrap_or(0), kept: x["k"] == 1, lead: x["l"] == 1 }).collect())).unwrap_or_default()
}
fn show<'a>(xs: impl Iterator<Item = &'a One>) -> String {
    let a: Vec<Value> = xs.map(|o| { let mut v = json!({"id":o.id}); if o.n > 0 { v["n"] = json!(o.n) } if o.kept { v["k"] = json!(1) } if o.lead { v["l"] = json!(1) } if !o.posted { v["by"] = json!(o.by); v["text"] = json!(o.text) } v }).collect();
    if a.is_empty() { String::new() } else { Value::Array(a).to_string() }
}
/// The listed messages with their words, read from the thread; `over`: the thread's last turn ended well. A hub that does not know this list may have run turns since:
/// what the agent has written after is then no news to it. One not found any more is named only.
pub async fn fill(hub: &crate::hub::Hub, th: &str, mut xs: Vec<One>, over: bool) -> Vec<One> {
    if !xs.iter().any(|o| o.posted) { return xs }
    let ents = { let m = hub.model().await; m.tail_ents_snap(th, 4096) }.resolve(); let mut answered = false; let mut old: Vec<String> = vec![]; let mut left: Vec<String> = xs.iter().filter(|o| o.posted).map(|o| o.id.clone()).collect();
    for e in &ents {
        if left.is_empty() { break }
        let at = e.seq as usize; let Ok(l) = hub.store.get(at - 1) else { continue }; if !l.contains("\"MessagePosted\"") { continue }
        let Ok(v) = serde_json::from_str::<Value>(&l) else { continue }; if v["$"] != "MessagePosted" { continue }
        if v["role"] == "assistant" { answered = true; continue }
        let Some(i) = left.iter().position(|id| v["msg"] == id.as_str()) else { continue }; let id = left.remove(i);
        // who it is from is said in the next line (`MessageFrom`)
        let from = hub.store.get(at).ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()).filter(|f| f["$"] == "MessageFrom" && f["msg"] == id.as_str()).map(|f| { let s = |k: &str| f[k].as_str().unwrap_or("").to_string(); (s("from"), s("kind"), s("ref")) });
        if let Some(o) = xs.iter_mut().find(|o| o.id == id) { o.text = v["text"].as_str().unwrap_or("").into(); o.by = by(v["role"].as_str().unwrap_or(""), from.as_ref()); if over && answered && !o.kept { old.push(id) } }
    }
    xs.retain(|o| !old.contains(&o.id) && !(over && !o.kept && left.contains(&o.id))); xs
}
/// The list with one more of Backplane's own words that stand in no thread: they go with whatever starts the next turn, and start none.
pub fn plus(v: &str, id: String, text: String) -> String { let mut xs = read(v); xs.push(One { id, by: "Backplane".into(), text, ..Default::default() }); show(xs.iter()) }
/// Whether a thread's agent is owed something a turn may still be started for.
pub fn owed(v: &str) -> bool { let xs = read(v); !xs.is_empty() && xs.iter().any(|o| o.n < TRIES) }

pub const PERSON: &str = "the person";
/// Who a message is from, in words; `origin` as the thread's `MessageFrom` has it (from, kind, ref).
pub fn by(role: &str, origin: Option<&(String, String, String)>) -> String {
    match origin {
        None => if role == "user" { PERSON.into() } else { "Backplane".into() },
        Some((from, kind, _)) => match (from.as_str(), kind.as_str()) { ("backplane", _) => "Backplane".into(), ("person", "room") => format!("{PERSON}, in a room"), (f, "thread") => format!("thread {f}"), (f, "room") => format!("{f}, in a room"), (f, _) => f.into() },
    }
}

/// Whether the words of `by` may name a skill: the person's (typed in a thread, to a bot or in a room) and a routine's prompt.
fn names(by: &str) -> bool { by.starts_with(PERSON) || by == "person" || by.starts_with("routine:") }

#[derive(Clone, Default)]
pub struct Given { xs: Vec<Now>, /** the value in the log */ saved: String, loaded: bool }
impl Given {
    /// What an earlier hub, or an earlier actor of this thread, left (`v`: the log's value; `xs`: `fill`ed). Once.
    pub fn load(&mut self, v: &str, xs: Vec<One>) { if !std::mem::replace(&mut self.loaded, true) { self.saved = v.to_string(); self.xs = xs.into_iter().map(|one| Now { one, ..Default::default() }).collect() } }
    pub fn loaded(&self) -> bool { self.loaded }
    /// `one` is part of the input about to be made; the same message again counts once.
    pub fn add(&mut self, mut one: One, words: bool) {
        if one.text.trim().is_empty() { return }
        if let Some(i) = self.xs.iter().position(|x| x.one.id == one.id) { one.n = self.xs.remove(i).one.n }
        self.xs.push(Now { one, turn: true, words, ..Default::default() });
    }
    /// A turn starts (its commit): what is left over goes with it.
    pub fn begins(&mut self) { for x in self.xs.iter_mut().filter(|x| !x.turn) { x.one.n += 1 } }
    /// The input made now, with what is left over ahead of it. A slash command is no place for it: it waits for the next.
    pub fn with(&mut self, th: &str, input: String) -> String {
        if input.starts_with('/') { return input }
        let mut left = vec![];
        for x in self.xs.iter_mut().filter(|x| !x.turn) { x.turn = true; if !has(&input, &x.one.text) { left.push(x.one.clone()) } }
        if left.is_empty() { return input }
        let (block, mut paths) = block(th, &left); let (body, own) = super::inputs::split_attachments(&input); paths.extend(own);
        format!("{block}\n\n{body}{}", paths.iter().map(|p| format!("\n[attachment: {p}]")).collect::<String>())
    }
    /// The words of the input about to go out that may name a skill (asked after `with`, before `sent`).
    pub fn typed(&self) -> Vec<super::skills::Said> {
        self.xs.iter().filter(|x| x.turn && !x.sent && !x.words && names(&x.one.by) && x.one.text.contains('$')).map(|x| super::skills::Said { text: super::inputs::split_attachments(&x.one.text).0.to_string(), lead: x.one.lead }).collect()
    }
    /// That input went to the process, as the command `uuid` ("" for a provider that names none).
    pub fn sent(&mut self, uuid: &str, first: bool) { for x in self.xs.iter_mut().filter(|x| x.turn && x.heard.is_none() && (!x.sent || first)) { x.uuid = uuid.into(); x.first = first; x.sent = true } }
    /// The agent did something (Claude: a line of its main agent; `c` is the ledger): what it had taken by then.
    pub fn heard(&mut self, c: Option<&Cmds>) {
        for x in self.xs.iter_mut().filter(|x| x.turn && x.sent && x.heard.is_none()) {
            if match c { Some(c) if c.mode == 1 => !matches!(c.state(&x.uuid), 0 | 1), Some(_) => x.first, None => true } { x.heard = Some(Instant::now()) }
        }
    }
    /// The process is stopped to start again with more (a steer): what it had not taken goes again.
    pub fn again(&mut self) { for x in self.xs.iter_mut().filter(|x| x.sent && x.heard.is_none()) { x.turn = false; x.sent = false; x.first = false } }
    /// The turn is over, as the thread's actor writes it.
    pub fn over(&mut self, state: &str) {
        match state {
            "completed" => { self.xs.retain(|x| !x.turn); for x in &mut self.xs { x.one.kept = true } }
            // the person's Stop: another's unread message waits in the ride (`interrupt`), and the person is told which of theirs were not read
            "interrupted" => self.xs.retain(|x| !x.turn),
            _ => self.xs.retain(|x| !x.turn || x.heard.is_none() && !x.words),
        }
        for x in &mut self.xs { *x = Now { one: std::mem::take(&mut x.one), ..Default::default() } }
    }
    pub fn said(&self) -> String { self.saved.clone() }
    /// The commit with `save`'s value failed: the log still says `v`, and the next one says it again.
    pub fn unsaid(&mut self, v: String) { self.saved = v }
    /// What the log must say now, if it does not say it yet. Asked when something is written anyway.
    pub fn save(&mut self) -> Option<String> {
        if !self.loaded { return None }
        self.xs.retain(|x| x.heard.is_none_or(|t| t.elapsed() < SURE));
        let v = show(self.xs.iter().filter(|x| !x.words).map(|x| &x.one)); if v == self.saved { return None } self.saved = v.clone(); Some(v)
    }
}

/// Whether `input` says `text` already. A short text may stand in it by chance: it must be a paragraph of its own then.
fn has(input: &str, text: &str) -> bool { let (t, i) = (super::inputs::split_attachments(text).0.trim(), super::inputs::split_attachments(input).0.trim()); if t.chars().count() >= 40 { i.contains(t) } else { !t.is_empty() && i.split("\n\n").any(|p| p.trim() == t) } }

/// The words for them, and the pictures and files that go with those told whole.
fn block(th: &str, xs: &[One]) -> (String, Vec<String>) {
    let size = |o: &One| o.text.chars().count(); let mut whole = vec![false; xs.len()]; let mut room = MAX;
    let order: Vec<usize> = [true, false].iter().flat_map(|p| (0..xs.len()).rev().filter(move |i| xs[*i].by.starts_with(PERSON) == *p)).collect();
    for (k, i) in order.into_iter().enumerate() { if !xs[i].text.is_empty() && (k == 0 || size(&xs[i]) <= room) { whole[i] = true; room = room.saturating_sub(size(&xs[i])) } }
    let (mut out, mut paths) = (HEAD.to_string(), vec![]);
    for (o, w) in xs.iter().zip(whole) {
        let (body, ps) = super::inputs::split_attachments(&o.text);
        if o.text.is_empty() { out += &format!("\n\n--- a message that is no longer near the end of the thread; thread_read with threadId {th} has it."); continue }
        if !w { out += &format!("\n\n--- from {}: {} characters, not repeated here; thread_read with threadId {th} has it. It begins: {}", o.by, size(o), body.trim().chars().take(120).collect::<String>().replace('\n', " ")); continue }
        out += &format!("\n\n--- from {}{}:\n{}", o.by, match ps.len() { 0 => String::new(), 1 => ", with 1 attachment".into(), n => format!(", with {n} attachments") }, body.trim_end()); paths.extend(ps);
    }
    (out + "\n---", paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lc(c: &Cmds, u: &str, st: &str) -> Cmds { c.see(&json!({"type":"command_lifecycle","command_uuid":u,"state":st})) }
    fn ids(g: &Given) -> Vec<String> { g.xs.iter().map(|x| x.one.id.clone()).collect() }
    fn late(g: &mut Given) { for x in &mut g.xs { if x.heard.is_some() { x.heard = Instant::now().checked_sub(SURE) } } }
    fn cut(g: &mut Given) -> Given { let _ = g.save(); let had: Vec<One> = g.xs.iter().filter(|x| !x.words).map(|x| x.one.clone()).collect(); let mut n = Given::default(); n.load(&g.saved, had); n }
    fn new() -> Given { let mut g = Given::default(); g.load("", vec![]); g }
    fn one(id: &str, by: &str, text: &str) -> One { One { id: id.into(), by: by.into(), text: text.into(), posted: true, ..Default::default() } }

    #[test] fn a_message_stays_until_the_agent_was_heard_after_it() {
        let mut g = new(); g.add(one("m1", PERSON, "number one"), false); assert_eq!(g.with("t", "number one".into()), "number one");
        let c = Cmds::new().accept("u1").sent("u1"); g.sent("u1", true); let c = lc(&c, "u1", "queued");
        g.heard(Some(&c)); late(&mut g); assert_eq!(g.save().as_deref(), Some(r#"[{"id":"m1"}]"#), "not started; the log has the id alone");
        let c = lc(&c, "u1", "started"); g.heard(Some(&c)); assert_eq!(g.save(), None, "heard, but its session file may not have it yet");
        g.add(one("m2", "thread t2", "second"), false); let c = c.accept("u2").sent("u2"); g.sent("u2", false); g.heard(Some(&c)); late(&mut g);
        assert_eq!(g.save().as_deref(), Some(r#"[{"id":"m2"}]"#), "queued behind the turn: not read");
        let t = cut(&mut g).with("t", "go on".into()); assert!(t.starts_with(HEAD) && t.ends_with("--- from thread t2:\nsecond\n---\n\ngo on") && !t.contains("number one"), "{t}");
    }
    #[test] fn a_turn_cut_again_and_again_says_it_again_until_it_is_taken() {
        let mut g = new(); g.add(one("m", PERSON, "do it"), false);
        for n in 0..5 { g = cut(&mut g); assert_eq!(owed(&g.saved), n < TRIES); g.begins(); let t = g.with("t", "go on".into()); assert_eq!(t.matches("do it").count(), 1, "{n}"); assert_eq!(g.with("t", "x".into()), "x", "once in one turn"); g.sent("", true); }
        g.heard(None); late(&mut g); assert_eq!(g.save().as_deref(), Some("")); assert!(!owed(""));
    }
    #[test] fn a_turns_end_lets_go_what_it_had_and_a_failed_one_keeps_what_was_not_taken() {
        let made = || { let mut g = new(); g.add(one("a", "x", "one"), false); g.sent("", true); g.heard(None); g.add(one("b", "x", "two"), false); g.add(one("c", "x", "Backplane restarted"), true); g };
        for (st, left) in [("completed", vec![]), ("interrupted", vec![]), ("failed", vec!["b"])] { let mut g = made(); g.over(st); assert_eq!(ids(&g), left, "{st}") }
        let mut g = made(); g.over("failed"); assert_eq!(g.with("t", "/compact".into()), "/compact"); g.over("completed"); assert_eq!(g.save().as_deref(), Some(r#"[{"id":"b","k":1}]"#)); assert!(g.with("t", "next".into()).contains("two"));
        g.over("failed"); assert_eq!(g.with("t", "two".into()), "two", "sent again in the same words: not twice in one text");
    }
    #[test] fn a_steer_gives_again_what_the_stopped_process_had_not_taken() {
        let mut g = new(); g.add(one("a", PERSON, "one"), false); g.sent("", true); g.again(); g.add(one("b", PERSON, "two"), false); let t = g.with("t", "two".into()); assert!(t.contains("one") && t.matches("two").count() == 1, "{t}");
        g.sent("", true); g.heard(None); g.again(); assert_eq!(g.with("t", "three".into()), "three");
    }
    #[test] fn an_older_claude_names_nothing_so_only_what_started_it_counts_as_taken() {
        let c = Cmds { mode: 2, ..Cmds::new() }; let mut g = new(); g.add(one("a", PERSON, "one"), false); g.sent("u1", true); g.add(one("b", PERSON, "two"), false); g.sent("u2", false);
        g.heard(Some(&c)); late(&mut g); g.save(); assert_eq!(ids(&g), ["b"]); g.over("completed"); assert!(ids(&g).is_empty());
    }
    #[test] fn above_the_limit_the_persons_and_the_newest_are_whole_and_pictures_come_last() {
        let big = |c: &str| c.repeat(9_000); let mut g = Given::default(); g.load("", vec![one("1", PERSON, &format!("{}\n[attachment: /a/p.png]", big("p"))), one("2", "thread t2", &big("q")), one("3", "thread t3", &big("r")), one("4", "", "")]);
        let t = g.with("t9", "go on\n[attachment: /a/own.png]".into());
        assert!(t.contains(&big("p")) && t.contains(&big("r")) && !t.contains(&big("q")) && t.contains("9000 characters, not repeated here; thread_read with threadId t9") && t.contains("no longer near the end"), "{}", t.len());
        assert!(t.find("ppp") < t.find("qqq") && t.find("qqq") < t.find("rrr") && t.ends_with("go on\n[attachment: /a/p.png]\n[attachment: /a/own.png]") && t.contains("the person, with 1 attachment:"));
        let long = "x".repeat(MAX + 5); let mut g = Given::default(); g.load("", vec![one("1", PERSON, &long)]); assert!(g.with("t", "go".into()).contains(&long), "the newest is always whole");
    }
    /// Whose words may name a skill, in the input about to go out alone; a launch prompt stays one over a restart.
    #[test] fn the_persons_words_and_a_routines_may_name_a_skill_and_nobody_elses() {
        let mut g = new(); for (id, by) in [("1", PERSON), ("2", "the person, in a room"), ("3", "routine:daily"), ("4", "thread t2"), ("5", "bot:b1, in a room"), ("6", "hook:h"), ("7", "Backplane")] { g.add(one(id, by, &format!("$x {id}")), false) }
        g.add(one("8", PERSON, "no skill"), false); g.add(One { lead: true, ..one("9", PERSON, "$x 9") }, false);
        let says = |g: &Given| g.typed().into_iter().map(|s| (s.text, s.lead)).collect::<Vec<_>>(); let all = [("$x 1", false), ("$x 2", false), ("$x 3", false), ("$x 9", true)].map(|(t, l)| (t.to_string(), l));
        assert_eq!(says(&g), all); let mut g = cut(&mut g); assert!(read(&g.saved).iter().all(|o| o.lead == (o.id == "9"))); assert!(says(&g).is_empty(), "not in this input yet"); g.with("t", "go on".into()); assert_eq!(says(&g), all);
        g.sent("u", true); assert!(says(&g).is_empty());
    }
    #[test] fn a_note_that_stands_in_no_thread_keeps_its_words_in_the_log() {
        let o = One { id: "w1".into(), by: "Backplane".into(), text: "lock granted".into(), n: 2, ..Default::default() }; let v = show([&o].into_iter()); assert_eq!(read(&v), [o]);
    }
}
