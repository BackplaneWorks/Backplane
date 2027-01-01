//! thread_launch: a continuing subthread of the caller (or a top-level thread with `subthread:false`) with its first message.
//! The launcher's reports are `launch_tell`/`report_plan` below. Not done here: reports to a launcher on another machine (Lr.far), a worktree for the new thread (Hub.new.env "auto"), the depth/chain
//! check beyond "same project, launcher alive" (ST.Tree.chain). They are listed in PARITY.md.
use super::{hub_id, lines::s, mcp::fail, now_s, rules, Agents};
use serde_json::{json, Value};
use std::sync::Arc;

impl Agents {
    /// Record a kicked-off thread link on the calling turn's newest interim assistant message
    /// (such as `thread_reply` `say...`) or originating user message so every client shows
    /// clickable pills immediately, even while the turn is still running.
    pub(super) async fn record_launched_link(
        &self,
        caller_thread: &str,
        thread_id: &str,
        title: &str,
        project_id: &str,
        project_name: &str,
        machine: &str,
        at: u64,
    ) {
        let caller = caller_thread.trim();
        let tid = thread_id.trim();
        if caller.is_empty() || tid.is_empty() || crate::net::far::is(caller) {
            return;
        }
        let _guard = self.launch_link_mu.lock().await;
        let rows = {
            let (u_seqs, a_seqs) = {
                let m = self.hub.model().await;
                if !m.threads.contains_key(caller) {
                    return;
                }
                (m.recent_user_seqs(caller), m.recent_assistant_seqs(caller))
            };
            let mut seqs = Vec::with_capacity(u_seqs.len() + a_seqs.len());
            seqs.extend(u_seqs);
            seqs.extend(a_seqs);
            if !seqs.is_empty() {
                seqs.sort_unstable();
                seqs.dedup();
                let ents: Vec<crate::model::Ent> = seqs
                    .into_iter()
                    .map(|seq| crate::model::Ent { seq, ord: seq })
                    .collect();
                crate::model::hydrate_rows(&self.hub.store, &ents, false).unwrap_or_default()
            } else {
                self.hub.tail(caller, 64).await
            }
        };
        let Some((target_msg, reply_to)) = crate::present::launched::pick_target_msg(&rows, caller)
        else {
            return;
        };
        let k = crate::present::launched::key(caller, &target_msg);
        let existing = self.hub.setting(&k).await.unwrap_or_default();
        let rec = crate::present::launched::Record {
            thread_id: tid.to_string(),
            title: title.trim().to_string(),
            project_id: project_id.trim().to_string(),
            project_name: project_name.trim().to_string(),
            machine: machine.trim().to_string(),
            reply_to,
            at,
        };
        let merged = crate::present::launched::merge_record(&existing, rec);
        if merged == existing {
            return;
        }
        self.commit_events(vec![json!({
            "$": "SettingSet",
            "key": k,
            "value": merged,
            "at": at,
        })])
        .await;
    }

    pub async fn tool_launch(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let caller_thread = thread;
        let launcher = match self.mailroom() { Some(m) if !crate::net::far::is(thread) => m.launcher(thread).await, _ => thread.to_string() }; let thread = launcher.as_str(); // a back office launches as its owner
        let prompt = s(a, "prompt").to_string();
        // `_launch`: the id a linked machine gave a launch it held while this one was away and may post again (its answer lost): started once
        let once = s(a, "_launch"); let once = (crate::net::far::is(thread) && !once.is_empty() && once.len() <= 64 && once.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))).then(|| format!("far.launched.{once}"));
        if let Some(k) = &once { let had = self.world().await.setting(k).to_string(); if !had.is_empty() { return (true, json!({"threadId":had,"state":"started","note":"started already"})) } }
        let (caller, proj, proj_name, default_prov, default_model, scratch_ok) = { let w = self.world().await;
            let c = w.threads.get(thread).cloned();
            let asked = s(a, "project");
            let proj = if !asked.is_empty() { w.project_find(asked).or_else(|| crate::net::registry::local_id(asked)) } else { c.as_ref().map(|c| c.project.clone()) };
            let proj_name = proj.as_deref().and_then(|p| w.projects.get(p)).map(|p| p.0.clone()).unwrap_or_default();
            (c, proj, proj_name, w.setting("agent.provider").to_string(), w.setting("agent.model").to_string(), asked.trim().eq_ignore_ascii_case("scratch")) };
        // a bot that names no project (or itself) starts a thread of its own: its place is the bot, its folder the bot's (bots/own.rs)
        let own = if crate::net::far::is(thread) { None } else { self.own_place(thread, s(a, "project")).await };
        let (proj, proj_name) = match &own { Some((id, name)) => (Some(crate::bots::own::place(id)), name.clone()), None => (proj, proj_name) };
        if scratch_ok { return fail("Scratch is retired: name a project (machine_list), or ask the uberbot") }
        let Some(proj) = proj.filter(|p| !p.is_empty()) else { return fail("name an existing project (project_list shows them)") };
        let own_bot = crate::bots::own::owner(&proj);
        // Mcp.launch.parent: a bot works across the person's projects and has no local parent; it hears from what it launched all the same
        let far_by = crate::net::far::is(thread); // a launcher on another machine has no thread here; it hears from what it launched through launch_report
        let as_bot = match self.mailroom() { Some(m) if !far_by => m.reach(thread, "").await == Some(true), _ => false };
        let parent = if a.get("subthread").and_then(Value::as_bool).unwrap_or(true) && caller.is_some() && !as_bot { thread.to_string() } else { String::new() };
        if !parent.is_empty() { let ok = caller.as_ref().map_or(false, |c| !c.archived && !c.deleted && c.project == proj); if !ok { return fail("A subthread needs its launcher in the same project (maximum depth 64). Use subthread false only for an explicitly requested top-level conversation.") } }
        if !parent.is_empty() && !self.world().await.tree_chain_ok(&parent) { return fail("A subthread needs its launcher in the same project (maximum depth 64). Use subthread false only for an explicitly requested top-level conversation.") } // ST.Tree.chain
        if prompt.trim().is_empty() { return fail("a prompt is needed") }
        let default_prov = crate::settings::models::default_now(&default_prov, &self.world().await.setting("accounts.inventory").to_string());
        let default_prov = if default_prov.is_empty() { "claude".to_string() } else { default_prov };
        // an account names its provider: an account of another one than asked for is refused, and with none asked for it decides
        let asked = if s(a, "provider").is_empty() { if a.get("account").is_some() && !s(a, "account").eq_ignore_ascii_case("default") { String::new() } else { default_prov.clone() } } else { s(a, "provider").to_string() };
        let chosen = match self.account_arg(a, &asked).await { Ok(c) => c, Err(e) => return (false, self.launch_error(a, &asked, e).await) };
        let provider = chosen.as_ref().map(|c| c.provider.clone()).unwrap_or(if asked.is_empty() { default_prov.clone() } else { asked });
        let raw_model = if !s(a, "model").is_empty() { s(a, "model").to_string() } else if s(a, "provider").is_empty() && provider == default_prov { default_model } else { String::new() };
        if provider != "claude" && super::providers::driver(&provider).is_none() { return (false, self.launch_error(a, &provider, format!("{provider} threads are not run by this hub")).await) }
        // a model named loosely ("sol6.2medium") is the one exact id it matches, its trailing word the effort (settings/model_find.rs)
        let (raw_model, effort) = if s(a, "model").is_empty() && s(a, "effort").is_empty() { (raw_model, String::new()) } else {
            match crate::settings::model_find::resolve(&crate::settings::models::info_value(), &provider, if s(a, "model").is_empty() { "" } else { &raw_model }, s(a, "effort")) {
                Ok(f) => (if s(a, "model").is_empty() { raw_model } else { f.model }, f.effort), Err(e) => return (false, self.launch_error(a, &provider, e).await) } };
        let model = crate::settings::models::sanitize_model_now(&provider, &raw_model);
        if let Some(error) = self.launch_check(&provider, &model, chosen.as_ref()).await { return (false, error) }
        let speed = match super::speed::arg(&crate::settings::models::info_value(), &provider, &model, s(a, "speed")) { Ok(m) => m, Err(e) => return fail(&e) };
        let (now, report) = (now_s(), a.get("report").and_then(Value::as_bool).unwrap_or(true));
        let read_only = a.get("read_only").and_then(Value::as_bool).unwrap_or(false);
        let seq = self.seq_n();
        // `_id`: a swarm names its member threads before they start (the room lists them first, so the agent's first tools/list has the room's tools)
        let given = s(a, "_id"); let th = if (2..=64).contains(&given.len()) && given.starts_with('t') && given[1..].chars().all(|c| c.is_ascii_digit() || c == '-') && !self.world().await.threads.contains_key(given) { given.to_string() } else { hub_id("t", now, seq) };
        let title = if s(a, "title").is_empty() { rules::title_of(&prompt) } else { s(a, "title").to_string() };
        let worktree = match &own_bot { Some(b) => match self.own_folder(b, &th).await { Ok(d) => d, Err(e) => return fail(&e) }, None => String::new() };
        let by = if caller.is_some() || far_by { thread.to_string() } else { String::new() }; // Mcp.launch.go: the launcher, parent or not
        let mut ev = vec![json!({"$":"ThreadCreated","id":th,"project":proj,"title":title,"env":"local","branch":"","worktree":worktree,"provider":provider,"model":model,"at":now})];
        ev.extend(self.thread_account(thread, &th, &provider, chosen.as_ref(), now).await);
        if !effort.is_empty() { ev.push(json!({"$":"SettingSet","key":format!("effort.{th}"),"value":effort,"at":now})) }
        if !speed.is_empty() { ev.push(json!({"$":"SettingSet","key":format!("speed.{th}"),"value":speed,"at":now})) }
        if read_only { ev.push(json!({"$":"SettingSet","key":super::review_mode::review_key(&th),"value":super::review_mode::PINNED,"at":now})) }
        if !by.is_empty() { ev.push(json!({"$":"ThreadLaunched","id":th,"by":by,"report":report,"at":now})) }
        if !parent.is_empty() { ev.push(json!({"$":"ThreadParentSet","id":th,"parent":parent,"at":now})); ev.push(json!({"$":"SettingSet","key":format!("thread.tree.{parent}"),"value":"1","at":now})) }
        let mid = hub_id("m", now, seq + 1);
        ev.push(json!({"$":"SettingSet","key":format!("autosettle.seed.{th}"),"value":mid,"at":now}));
        ev.push(super::first::Words::opening(&prompt).ev(&th, &mid, now)); // its words are owed from here on (agents/first.rs)
        if !given.is_empty() { ev.push(super::first::done(super::first::LAUNCH, given, now)) } // a swarm's member: started
        if let Some(k) = once { ev.push(json!({"$":"SettingSet","key":k,"value":th,"at":now})) }
        // started for a message of the person's: they are owed its end (a swarm's member answers to its swarm)
        if report && given.is_empty() && !far_by { if let Some(m) = self.mailroom() { ev.extend(m.loop_open(caller_thread, &th, &title, false).await) } }
        self.commit_events(ev).await;
        if let Err(e) = self.deliver_as("user", &th, &mid, &prompt, None, vec![]).await { if let Some(m) = self.mailroom() { m.loop_drop(&th).await } return fail(&format!("could not start the thread: {e}")) }
        self.record_launched_link(caller_thread, &th, &title, &proj, &proj_name, "", now).await;
        let note = if report && !by.is_empty() { "Its reports will come to you as messages when its turn ends or it asks the person something. End your turn instead of polling." } else { "" };
        let mut v = json!({"threadId":th,"parent":parent,"title":title,"project":proj,"projectName":proj_name,"provider":provider,"account":chosen.map(|c| c.label),"state":"started","note":note});
        if !effort.is_empty() || model != s(a, "model") && !s(a, "model").is_empty() { v["model"] = json!(model); v["effort"] = json!(effort) } // a loose name: what it was taken as
        if !speed.is_empty() { v["speed"] = json!(speed) }
        if read_only { v["readOnly"] = json!(true) }
        // a bot's own thread has no project to name: it says whose it is, and its link
        if let Some(b) = own_bot { v["project"] = json!(""); v["projectName"] = json!(""); v["bot"] = json!(b); v["link"] = json!(format!("backplane://thread/{th}")) }
        (true, v)
    }
    /// A thread tool was used on `about`: when the person is owed that thread's end, the mailroom hears that the bot was shown it, or sent the thread on.
    pub(super) async fn loop_touched(&self, caller: &str, tool: &str, about: &str, ok: bool, body: &Value) {
        if !ok || about.is_empty() || tool == "thread_wait" && body["done"] != true { return }
        if let Some(m) = self.mailroom() { m.loop_touched(caller, tool, about).await }
    }
    /// The bot `thread` works for: its chat, a run of its mail or routines, its back office (id, name).
    pub(super) async fn bot_for(&self, thread: &str) -> Option<(String, String)> {
        match self.mailroom() { Some(m) => m.bot_of(thread).await, None => None }
            .or({ let w = self.world().await; let b = w.bot(thread).to_string(); (!b.is_empty()).then(|| { let n = w.bots.get(&b).map(|x| x.0.clone()).unwrap_or_default(); (b, n) }) })
    }
    /// The bot whose own thread a launch by `thread` makes: (id, name). None when it is no bot's, or names something else.
    pub(super) async fn own_place(&self, thread: &str, asked: &str) -> Option<(String, String)> {
        let (id, name) = self.bot_for(thread).await?;
        // a project of the bot's name is that project
        let is_project = !asked.trim().is_empty() && self.world().await.project_find(asked).is_some();
        (!is_project && crate::bots::own::means_self(asked, &id, &name)).then_some((id, name))
    }
    /// The folder of a bot's own thread, made (bots/own.rs `make`).
    pub(super) async fn own_folder(&self, bot: &str, th: &str) -> Result<String, String> {
        let (home, bot, th) = (self.hub.cfg.home.clone(), bot.to_string(), th.to_string());
        tokio::task::spawn_blocking(move || crate::bots::own::make(&home, &bot, &th)).await.map_err(|e| e.to_string())?.map(|d| d.to_string_lossy().into_owned())
    }
}

// ---- Launch.tell: the launcher hears when a launched thread's turn ends, an ask opens or the agent exits ----
/// Lr.loops: launcher-started turns in a row before the reports stop.
pub const LOOPS: u64 = 20;
/// A report to send: what the launcher is told, and the settings it moves first.
#[derive(Debug, PartialEq)]
pub struct Report { pub to: String, pub text: String, pub before: Vec<Value> }

fn head(id: &str, title: &str) -> String { format!("[Backplane] Launched thread \"{title}\" ({id})") }
/// Lr.word
pub fn word(e: u8, reply: &str) -> &'static str { match e { 1 => if reply.trim().ends_with('?') { "finished its turn and waits for an answer" } else { "completed" }, 2 => "failed", _ => "was interrupted" } }
/// Lr.note: the state and the last reply, whole.
pub fn note(id: &str, title: &str, word: &str, reply: &str) -> String { format!("{} {}{}", head(id, title), word, if reply.trim().is_empty() { ".".to_string() } else { format!(":\n\n{reply}") }) }
/// A failed thread's report: why it failed (the error it ended on, plain words), then its last reply under it.
pub fn with_why(why: &str, reply: &str) -> String { let why = why.trim(); if reply.trim().is_empty() { why.to_string() } else { format!("{why}\n\nIts last reply:\n\n{reply}") } }
/// Lr.ask.note
pub fn ask_note(id: &str, title: &str, ask: &str) -> String { format!("{} needs the person: {}\nIt waits until they answer in that thread.", head(id, title), ask) }
/// Lr.loop.note body (without leading blank line).
pub fn loop_note_body(id: &str) -> String {
    format!("Reports from this thread stop here: it went back and forth with you {LOOPS} times with no word from the person. thread_update {{threadId: {id}, report: true}} starts them again.")
}
/// Lr.loop.note
pub fn loop_note(id: &str) -> String { format!("\n\n{}", loop_note_body(id)) }
/// Strip a trailing `loop_note` appended by `report_plan_to` for `thread` (or its local id on a remote machine),
/// returning `(reply_without_note, Some(warning))` with `thread` as the `threadId` to pass to `thread_update`.
pub fn strip_loop_note<'a>(reply: &'a str, thread: &str) -> (&'a str, Option<String>) {
    let trimmed = reply.trim_end();
    let local = crate::net::far::local(thread);
    for id in [thread, local.as_str()] {
        if id.is_empty() { continue }
        let suffix = loop_note_body(id);
        if let Some(rest) = trimmed.strip_suffix(&suffix) {
            if rest.is_empty() || rest.ends_with("\n\n") || rest.ends_with("\r\n\r\n") {
                return (rest.trim_end(), Some(loop_note_body(thread)));
            }
        }
    }
    (reply, None)
}

/// `to`: Lr.dest of the launcher (a launcher elsewhere is not reached: Lr.far); `coordinated`: `to` is one of the uberbot's threads, and an ask reaches it through triage instead (Lr.ask.send)
pub fn report_plan_to(w: &super::world::World, thread: &str, events: &[Value], from: &str, now: u64, to: &str, coordinated: bool) -> Option<Report> {
    let (by, on) = w.launched.get(thread).cloned()?; if !on || by.is_empty() { return None }
    let to = to.to_string();
    if to == thread || (!crate::net::far::is(&to) && !w.threads.contains_key(&to)) { return None }
    if !from.is_empty() && from == by { return None } // a launcher stopping its own thread is not told
    let ask = events.iter().find(|e| e["$"] == "AskOpened" && e["thread"] == thread).map(|e| {
        let (k, tool, d) = (e["kind"].as_str().unwrap_or(""), e["tool"].as_str().unwrap_or(""), e["detail"].as_str().unwrap_or(""));
        format!("{}{}", if tool.is_empty() { k.to_string() } else { format!("{k} ({tool})") }, if d.is_empty() { String::new() } else { format!(": {}", d.chars().take(600).collect::<String>()) }) });
    let title = w.threads.get(thread).map(|t| t.title.clone()).unwrap_or_default();
    if ask.is_some() && coordinated { return None }
    if let Some(a) = ask { return Some(Report { to, text: ask_note(thread, &title, &a), before: vec![setting(format!("autosettle.report.{thread}"), now.to_string(), now)] }) }
    let e = match events.iter().rev().find(|e| e["$"] == "TurnChanged" && e["thread"] == thread).filter(|e| e["failover"] != true).and_then(|e| e["state"].as_str()) { Some("completed") => 1u8, Some("failed") => 2, Some("interrupted") => 3, _ => return None };
    let busy = w.work(thread).0 + w.tasks.values().filter(|k| k.parent == thread && !k.terminal()).count();
    if e == 1 && busy > 0 { return None } // launch_waits_for_work
    if w.said_to.get(thread).map_or(false, |s| s.contains(&to)) { return None } // launch_said_quiet
    let reply = w.threads.get(thread).map(|t| t.last_assistant.clone()).unwrap_or_default();
    // a failure says why first, in plain words (a halt card's: out of memory, out of context), then the last reply
    let why = events.iter().rev().find(|x| x["$"] == "ActivityLogged" && x["thread"] == thread && x["tone"] == "error").and_then(|x| x["summary"].as_str()).map(str::to_string)
        .or_else(|| w.threads.get(thread).map(|t| t.why.clone())).unwrap_or_default();
    let reply = if e == 2 && !why.trim().is_empty() { with_why(&why, &reply) } else { reply };
    let own = !by.is_empty() && w.threads.get(thread).map_or(false, |t| t.last_user.strip_prefix("t:").and_then(|r| r.split(':').next()) == Some(by.as_str()));
    let prev: u64 = w.setting(&format!("launch.n.{thread}")).parse().unwrap_or(0);
    let n = if own { prev + 1 } else { 0 };
    let mut text = note(thread, &title, word(e, &reply), &reply); let mut before = vec![setting(format!("autosettle.report.{thread}"), now.to_string(), now)];
    if n >= LOOPS { before.insert(0, json!({"$":"ThreadLaunched","id":thread,"by":by,"report":false,"at":now})); before.insert(0, setting(format!("launch.n.{thread}"), "0".into(), now)); text.push_str(&loop_note(thread)) }
    else if n != prev { before.insert(0, setting(format!("launch.n.{thread}"), n.to_string(), now)) }
    Some(Report { to, text, before })
}
fn setting(k: String, v: String, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }

impl Agents {
    /// Launch.tell for the events just committed about `thread`: the report goes to the launcher as a message from the thread (kind "launch"), one per end.
    pub async fn launch_tell(self: &Arc<Self>, thread: &str, events: &[Value], from: &str) {
        let Some((by, began)) = ({ let w = self.world().await; w.launched.get(thread).map(|x| (x.0.clone(), w.threads.get(thread).map_or(0, |t| t.running_at))) }) else { return };
        // an existing thread that joined a swarm (bots/adopt.rs) is woken by its peers' posts: while it is there the turns begun since then are the swarm's,
        // whose starter hears its end. The turn that was running when it joined is still reported, and so is anything it asks the person.
        let joined = crate::statehost::with_state_of(&self.hub, |st| crate::state::visible::joined_at(st, thread)).unwrap_or(0);
        if joined > 0 && began >= joined && !events.iter().any(|e| e["$"] == "AskOpened") { return }
        let far_by = crate::net::far::is(&by);
        let (to, coordinated) = if far_by { (by.clone(), false) } else { match self.mailroom() { Some(m) => { let to = m.dest(&by).await; let c = m.chat_is(&to).await; (to, c) } None => (by, false) } };
        let plan = { let w = self.world().await; report_plan_to(&w, thread, events, from, now_s(), &to, coordinated) };
        let Some(r) = plan else { return };
        if far_by { // the launcher is on another machine: its settings move here, the report goes there
            if !r.before.is_empty() { self.commit_events(r.before.clone()).await }
            self.send_far_report(thread, &r.to, &r.text, false); return
        }
        let msg = format!("t:{thread}:lr-{}", hub_id("r", now_s(), self.seq_n()));
        let _ = self.inbound("user", &r.to, &msg, &r.text, (thread.to_string(), "launch".into(), String::new()), r.before).await;
    }
}

