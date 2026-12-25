//! The mailroom's MCP tools: what a mail run, a coordinator's
//! back office and (with the mailroom on) any thread may call. What a thread lists follows what it is (`lists`); every call checks again on the state it runs on. Bodies stay in the journal.
//! Not served: `mail` to a room (it is `Bots.mail.room`: the net lane's rooms are not all here), `Bots.call.private`'s relay of notify_person is `notify_relay` below.
use super::{escalate::{disposition_key, disposition_pending}, requests, route::{Ctx, RouteOut, Step}, Origin};
use crate::{agents::mcp::ToolSet, api::Fut, bots::{clock::when_parse, rpc::{now_s, Bots}, sched_text::person_rule, world::World}};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};

type Res = (bool, Value);
fn fail(m: &str) -> Res { (false, json!({"error":m})) }
fn gs<'a>(a: &'a Value, k: &str) -> &'a str { a.get(k).and_then(Value::as_str).unwrap_or("") }

const MAIL: [&str; 7] = ["mail", "mail_list", "mail_read", "mail_search", "mail_tag", "mail_snooze", "mail_done"];
pub(crate) const OWN: [&str; 13] = ["mail", "mail_list", "mail_read", "mail_search", "mail_tag", "mail_snooze", "mail_done", "decide", "escalate", "charter_set", "mail_dispose", "mail_context", "tell_person"];

fn def(name: &str, about: &str, props: Value, req: &[&str]) -> Value { json!({"name":name,"description":about,"inputSchema":{"type":"object","properties":props,"required":req}}) }
fn p(ty: &str, about: &str) -> Value { json!({"type":ty,"description":about}) }
/// Tool.def of a mailroom tool, in words
pub fn tool(name: &str) -> Value {
    match name {
        "mail" => def(name, "Send mail to an address, delivered at once and filed in its conversation.", json!({"to":p("string","thread:<id>, bot:<id> or room:<id>."),"text":p("string","The message."),"conv":p("string","Continue this conversation."),"subject":p("string","Subject for a new conversation."),"want":p("string","fyi or act.")}), &["text"]),
        "mail_list" => def(name, "List your mail conversations, newest first, optionally by status or project.", json!({"bot":p("string","Bot id; * for all mail (bots only)."),"status":p("string","unread, open, snoozed or done."),"project":p("string","Project id."),"n":p("number","Page size."),"skip":p("number","Rows to skip.")}), &[]),
        "mail_read" => def(name, "Read a conversation's message bodies and mark it seen.", json!({"conv":p("string","Conversation id."),"before":p("string","Mail id cursor."),"n":p("number","Page size (default 50).")}), &["conv"]),
        "mail_search" => def(name, "Search mail subjects, participants, tags and newest headers.", json!({"q":p("string","Query."),"bot":p("string","Bot id or *."),"n":p("number","Maximum results.")}), &["q"]),
        "mail_tag" => def(name, "Set your conversation's tags.", json!({"conv":p("string","Conversation id."),"tags":{"type":"array","items":{"type":"string"}}}), &["conv", "tags"]),
        "mail_snooze" => def(name, "Snooze a conversation until a time; the minute tick reopens it unread.", json!({"conv":p("string","Conversation id."),"until":p("number","Unix time in seconds."),"in":p("string","Relative time, e.g. 20m or 2h.")}), &["conv"]),
        "mail_done" => def(name, "Mark a conversation done.", json!({"conv":p("string","Conversation id.")}), &["conv"]),
        "decide" => def(name, "Record a decision and its reason in this run's conversation.", json!({"text":p("string","The decision."),"reason":p("string","Why.")}), &["text", "reason"]),
        "escalate" => def(name, "Privately ask the owning coordinator about a decision, blocker, meaningful completion or uncertain result. Coordinator triage routes even person requests through the owner, never directly alerts. Supply exact input in a coordinator run. key correlates the same exact event/version across reports, rooms and wakes; use a new key for a new result.", json!({"to":p("string","bot or person."),"text":p("string","Contextual assessment and actionable source links."),"input":p("string","Exact current input ID; required for coordinator triage."),"key":p("string","Stable exact event/version, e.g. source ask ID, thread turn ID or artifact commit; not a broad topic.")}), &["to", "text"]),
        "charter_set" => def(name, "Front of house only: replace your mailroom charter.", json!({"text":p("string","The full charter."),"reason":p("string","Why it changed.")}), &["text", "reason"]),
        "mail_dispose" => def(name, "Live Mailroom run only: durably handle ONE exact current notice. done/defer acknowledge a routine status or known hold without completing work or granting permission. reply files FYI to that input's existing local sender, without starting an agent. Pending/unknown replies are never automatically resent. Substantive decisions/escalations and external/product actions retain their existing review.", json!({"input":p("string","Exact current actionable input ID from the run brief or incoming mail heading."),"mode":p("string","done, defer, or reply. This does not mark the conversation or objective complete."),"reason":p("string","Why this notice needs no new action, is already handled, or remains deferred. Required, up to 2000 characters."),"text":p("string","For reply only: internal FYI text, up to 4000 characters. Target and conversation are fixed by the current input.")}), &["input", "mode", "reason"]),
        "mail_context" => def(name, "Read your coordinator's full stored conversation history, including older context beyond the brief. Owner identity is fixed by this live run; no target argument is accepted. With query, search text; before pages older rows by seq; use next from the result. Read-only; never acknowledges mail or answers approvals.", json!({"query":p("string","Text to find, or empty for recent history."),"before":p("integer","Read rows before this seq; zero means newest.")}), &[]),
        "tell_person" => def(name, "The ONLY explicit publication from a private coordinator turn into its original user conversation, and only for what is material: kind landed (merged to main), release (a build or release the person can try now), completed (a finished non-PR deliverable such as a local firmware build, CAD/PDF render, hardware BOM, or local analysis/task, or a finished user-requested thread with no PR/commit/release ref — never intermediate progress turns of recurring software leads), or needs_you (a decision, approval or blocker only the person can resolve). Every tell needs ref, which the hub verifies before anything is told: the pull request merged to main in the last two days (owner/repo#N) or a commit on main (commit:owner/repo@sha) for landed, the published release (release:owner/repo@tag) for release, the finished thread (thread:<id>, local or <link>~<id>) for completed, the ask open in the hub (ask:<id>) for needs_you; the text must name PR/commit/release refs. Without a verified ref nothing is told. The hub also refuses no-change status (nothing landed, nothing for you, nothing to try, unchanged, still waiting or testing, in review, queued, next in line, rebased, corrections), so end silently instead. Write like a crisp push notification: punchy 1-line headline + at most 2 short detail lines. Material tells are collected and go out together as one paced message (the reply's sends_at says when); needs_you goes at once. All ordinary final/commentary text stays private; empty output is successful. Once per owner/event key, with provenance and a told ledger receipt. Never grants approval or completes source work. Target is authenticated owner, never caller supplied.", json!({"text":p("string","Your crisp push-notification message (line 1: punchy headline; lines 2-3: concise details, checks and Next action, with actionable source links). Any file references must be full absolute paths under their project folder, never bare relative paths."),"key":p("string","Stable exact event/version key; repeated calls do not post twice."),"kind":p("string","landed, release, completed or needs_you."),"ref":p("string","What it is about, verified by the hub: owner/repo#N (merged pull request), commit:owner/repo@sha, release:owner/repo@tag, thread:<completed thread id>, or ask:<open ask id>.")}), &["text", "key", "kind", "ref"]),
        _ => Value::Null,
    }
}
fn scope(w: &World, thread: &str) -> String { w.run_bot(thread).map_or_else(|| format!("thread:{thread}"), |b| b.id.clone()) }
/// Mcp.mail.uber
fn mail_uber(w: &World, thread: &str) -> bool { w.uber_is(&scope(w, thread)) }
/// Mcp.tools.for, as names: a thread with none of its own is under "*". A live run counts as running here: its tools are listed as its process starts, before its turn's first line.
pub fn lists(w: &World) -> HashMap<String, Vec<&'static str>> {
    let on = w.setting("mail.on", "off") == "on";
    let mut m: HashMap<String, Vec<&'static str>> = HashMap::new();
    if on { m.insert("*".into(), MAIL.iter().copied().chain(["decide", "escalate", "charter_set"]).collect()); }
    let mut threads: Vec<String> = w.mail.live_runs().map(|r| r.thread.clone()).collect();
    let tt = w.triage_thread(); if !tt.is_empty() { threads.push(tt) }
    for t in threads {
        let run = w.run_of(&t).filter(|r| r.live).is_some(); let private = w.private_is(&t);
        let mut v: Vec<&'static str> = vec![];
        if on { v.extend(MAIL); v.extend(["decide", "escalate", "charter_set"]); if run { v.extend(["mail_dispose", "mail_context"]) } }
        else if mail_uber(w, &t) { v.extend(["mail_list", "mail_read"]); if w.run_is(&t) && !private { v.extend(["decide", "escalate"]) } if run { v.extend(["mail_dispose", "mail_context"]) } }
        else if run { v.extend(["mail_dispose", "mail_context"]) }
        if private { v.extend(["mail_context", "tell_person"]) }
        m.insert(t, v);
    }
    m
}

pub struct MailTools(pub Arc<Bots>);
impl ToolSet for MailTools {
    fn list(&self, thread: &str) -> Vec<Value> {
        let l = self.0.mail_lists.read().unwrap();
        l.get(thread).or_else(|| l.get("*")).map_or_else(Vec::new, |v| v.iter().map(|n| tool(n)).collect())
    }
    fn owns(&self, name: &str) -> bool { OWN.contains(&name) }
    fn call<'a>(&'a self, thread: &'a str, name: &'a str, a: &'a Value) -> Fut<'a, Res> { Box::pin(async move { self.0.mail_tool(thread, name, a).await }) }
}

/// Disposition.args: nothing but the four named text fields, a known mode, a reason, a reply with text
fn dispose_args(a: &Value) -> bool {
    let Some(o) = a.as_object() else { return false };
    if !o.iter().all(|(k, v)| ["input", "mode", "reason", "text"].contains(&k.as_str()) && v.is_string()) { return false }
    let (mode, reason, text) = (gs(a, "mode"), gs(a, "reason").trim(), gs(a, "text"));
    ["done", "defer", "reply"].contains(&mode) && !reason.is_empty() && reason.chars().count() <= 2000 && text.chars().count() <= 4000 && (mode != "reply" || !text.trim().is_empty())
}
/// Private.args: only text and key, both given and within their bounds
fn private_args(a: &Value) -> bool {
    let Some(o) = a.as_object() else { return false };
    if !o.iter().all(|(k, v)| ["text", "key", "kind", "ref"].contains(&k.as_str()) && v.is_string()) { return false }
    let (t, k) = (gs(a, "text").trim(), gs(a, "key").trim()); !t.is_empty() && t.chars().count() <= 32000 && !k.is_empty() && k.chars().count() <= 200
}
const SCOPE: &str = "current notice only; no work completion or permission grant";
fn answer(r: &super::mailbox::Run, input: &str, state: &str) -> Value { json!({"input":input,"conv":r.conv,"state":state,"scope":SCOPE}) }
fn receipt(c: &Ctx, r: &super::mailbox::Run, a: &Value) -> Vec<Value> {
    let (input, mode, reason) = (gs(a, "input"), gs(a, "mode"), gs(a, "reason")); let key = disposition_key(&r.thread, input);
    vec![json!({"$":"SettingSet","key":key,"value":super::route::jshow(json!({"bot":r.bot,"conv":r.conv,"input":input,"mode":mode,"reason":reason})),"at":c.now}),
        json!({"$":"ActivityLogged","thread":r.thread,"act":key,"tone":"info","kind":"mail-disposition","summary":format!("{mode} notice {input}: {reason}"),"at":c.now})]
}
/// Mail.target: the thread of a thread: or bot: address
fn target(w: &World, to: &str) -> String { let id = |p: &str| to.strip_prefix(p).map(|x| x.split('/').next().unwrap_or("").to_string()); id("thread:").or_else(|| id("bot:").map(|b| w.bot(&b).map(|x| x.thread.clone()).unwrap_or_default())).unwrap_or_default() }
/// Mcp.dispose
fn dispose(c: &mut Ctx, thread: &str, a: &Value) -> (Res, Step) {
    let Some(r) = c.w.run_of(thread).cloned() else { return (fail("mail_dispose is only available in a live mailroom run"), Step::none()) };
    let input = gs(a, "input"); let owner = c.triage_owner(&r.bot); let done = !c.setting(&disposition_key(&r.thread, input), "").is_empty();
    let valid = (c.disposition_valid(&r, input) || (owner && c.disposition_live(&r) && done)) && dispose_args(a) && !(owner && c.ask_mail(&r.conv, input));
    if !valid { return ((false, json!({"error":"mail_dispose requires a live mailroom run, exact current input, done/defer/reply, and reason; no other fields are allowed. Nothing was handled. Use current_input only; newer arrivals belong to separate runs.","current_input":c.disposition_current(&r),"bound_input":r.mail})), Step::none()) }
    if done { return ((true, answer(&r, input, "already handled")), Step::none()) }
    if !c.setting(&disposition_pending(&r.thread, input), "").is_empty() { return ((true, answer(&r, input, "pending or unknown journal outcome; no resend")), Step::none()) }
    if gs(a, "mode") != "reply" {
        let cs = receipt(c, &r, a); c.replay(&cs); let next = c.disposition_current(&r);
        return ((true, json!({"input":input,"conv":r.conv,"state":"handled","scope":SCOPE,"next_input":next})), Step { cs, outs: vec![] })
    }
    // a reply files FYI only: the worker's inbound funnel would start a new agent turn
    let to = c.w.mail.headers(&r.conv).iter().find(|m| m.id == input).map(|m| m.from.clone()).unwrap_or_default();
    let th = target(c.w, &to);
    if !((to.starts_with("thread:") || to.starts_with("bot:")) && !to.contains('~') && !th.is_empty() && c.f.threads.contains_key(&th)) { return (fail("reply requires the current input's existing local thread or bot sender; use reviewed mail/escalate otherwise"), Step::none()) }
    let cs = vec![json!({"$":"SettingSet","key":disposition_pending(&r.thread, input),"value":"on","at":c.now})]; c.replay(&cs);
    let out = RouteOut::File { o: Origin::new(&format!("thread:{}", r.thread), "run-reply", input), addr: to, text: gs(a, "text").into(), msg: c.id("mail-disposition"), want: "fyi".into(), after: receipt(c, &r, a), conv: r.conv.clone() };
    ((true, answer(&r, input, "pending journal commit")), Step { cs, outs: vec![out] })
}
/// Mcp.run.call: decide and escalate, on the run the thread is
fn run_call(c: &mut Ctx, thread: &str, name: &str, a: &Value) -> (Res, Step) {
    let Some(r) = c.w.mail.run_of(thread).cloned() else { return (fail("This tool is only available in a mailroom run"), Step::none()) };
    if name == "decide" { let st = Bots::run_decide(c, &r, gs(a, "text"), gs(a, "reason")); return ((true, json!({"ok":true})), st) }
    let (to, owner) = (gs(a, "to"), c.triage_owner(&r.bot)); let input = gs(a, "input");
    if !(["bot", "person"].contains(&to) && (!owner || (!input.is_empty() && input == c.disposition_current(&r)))) { return (fail("to must be bot or person; coordinator triage must supply the exact current input ID"), Step::none()) }
    let key = gs(a, "key"); let st = c.run_escalate_topic(owner && !key.is_empty(), &r.bot, &r.conv, if to.is_empty() { "bot" } else { to }, gs(a, "text"), key);
    ((true, json!({"ok":true})), st)
}

impl Bots {
    /// Bots.call.private, Bots.call.scoped for notify_person (tool_call_at asks this first; None: its plain path): a back office publishes with tell_person only, a managed thread's
    /// notice goes through the coordinator
    pub async fn notify_relay(self: &Arc<Self>, thread: &str, a: &Value) -> Option<Res> {
        let (private, managed, run) = { let w = self.world_read().await; (w.private_is(thread), w.managed(thread), w.run_of(thread).cloned()) };
        if private { return Some(fail("Private coordinator: use tell_person(text, key, kind, ref) to publish only what is material (landed, release, completed, needs_you, its ref verified by the hub) into the original user conversation. No message was sent and no approval or source input was handled.")) }
        if !managed { return None }
        let (reason, text) = (gs(a, "reason").to_string(), gs(a, "text").to_string());
        let (res, outs) = self.decide_with(&[], |c| match &run {
            Some(r) => { let st = c.run_escalate(&r.bot, &r.conv, "bot", &text); ((true, json!({"ok":true,"note":"escalated privately to the coordinator; no direct person alert"})), st) }
            None => { let (o, tt) = (Origin::new(&c.w.mail_addr(thread), "bot", ""), c.w.triage_thread()); let st = c.operational(o, &tt, &format!("{reason}: {text}"), &c.id("bot-notice"), "act", vec![]); ((true, json!({"ok":true,"note":"queued for coordinator triage; no direct person alert"})), st) }
        }).await;
        self.perform(outs).await; Some(res)
    }
    pub(crate) async fn mail_tool(self: &Arc<Self>, thread: &str, name: &str, a: &Value) -> Res {
        match name {
            "mail_dispose" => {
                let mut extra = vec![thread.to_string()];
                if gs(a, "mode") == "reply" {
                    let input = gs(a, "input");
                    let w = self.world_read().await;
                    if let Some(r) = w.run_of(thread) {
                        if let Some(to) = w.mail.headers(&r.conv).iter().find(|m| m.id == input).map(|m| m.from.as_str()) {
                            let th = target(&w, to);
                            if !th.is_empty() { extra.push(th); }
                        }
                    }
                }
                let (r, outs) = self.decide_with_extra(&[], &extra, |c| dispose(c, thread, a)).await;
                self.perform(outs).await;
                r
            }
            "tell_person" => {
                // Gate.tell: only material tells, collected into one paced message (gate.rs `spacing`; needs_you at once)
                // Gate.verify: the ref is checked by the hub (GitHub, its asks) before the gate; a tell without one is refused in the gate
                let proof: super::gate::Proof = match gs(a, "ref").trim() { "" => None, s => match super::gate::Ref::parse(s) {
                    Ok(r) => {
                        let v = match &r {
                            super::gate::Ref::Thread { id } if { let w = self.world_read().await; w.private_is(id) || w.mail.run_of(id).is_some() || w.chat_is(id) } => {
                                Err("it is an internal mailroom or coordinator thread".into())
                            }
                            _ => super::gate::verify(&self.hub, &r, now_s()).await,
                        };
                        Some((r, v))
                    }
                    Err(why) => return (false, json!({"ok":false,"told":false,"error":why})),
                } };
                let report: Vec<String> = match &proof {
                    Some((super::gate::Ref::Thread { id }, _)) => vec![id.clone()],
                    _ => vec![],
                };
                let extra = vec![thread.to_string()];
                let mut due = 0;
                let (r, outs) = self.decide_with_extra(&report, &extra, |c| {
                    let allowed = c.w.private_is(thread) && c.th(thread).turn == "running" && private_args(a);
                    if !allowed { return ((false, json!({"ok":false,"scope":"Explicit publication to this private coordinator's original conversation only; no approval or source work changed"})), Step::none()) }
                    match c.tell_gate(thread, gs(a, "text").trim(), gs(a, "key").trim(), gs(a, "kind"), &proof) {
                        Err(why) => ((false, json!({"ok":false,"told":false,"error":why})), Step::none()),
                        Ok((st, at)) => { due = at; let sent = at != 0 && at <= c.now;
                            ((true, json!({"ok":true,"told":if sent { "now" } else if at == 0 { "already" } else { "batched" },"sends_at":at,"scope":"Explicit publication to this private coordinator's original conversation only; no approval or source work changed"})), st) }
                    }
                }).await; self.perform(outs).await;
                if due > 0 { self.done_tick().await; self.arm_done_timer().await }
                r
            }
            "decide" | "escalate" | "charter_set" => {
                let on = { let w = self.world_read().await; w.setting("mail.on", "off") == "on" || (mail_uber(&w, thread) && w.run_is(thread)) };
                if !on { return fail("mail is off") }
                if name == "charter_set" { return self.charter_set(thread, a).await }
                let (r, outs) = self.decide_with(&[], |c| run_call(c, thread, name, a)).await; self.perform(outs).await; r
            }
            "mail_context" => self.mail_context(thread, a).await,
            _ => self.mail_box(thread, name, a).await,
        }
    }
    /// Mcp.charter.got: the front of house's own bot; the charter is also written beside its work
    async fn charter_set(&self, thread: &str, a: &Value) -> Res {
        let _tx = self.tx_lock().await;
        let (b, ev) = {
            let w = self.world_read().await; let now = now_s();
            let Some(b) = w.bots.values().find(|b| !b.deleted && b.thread == thread).cloned() else { return fail("charter_set is for the front of house bot only") };
            let ev = [json!({"$":"CharterSet","bot":b.id,"text":gs(a, "text"),"by":"bot","at":now}), json!({"$":"ActivityLogged","thread":b.thread,"act":self.hub_id("charter", now),"tone":"info","kind":"charter","summary":gs(a, "reason"),"at":now})];
            (b, ev)
        };
        if let Err(e) = self.hub.commit_many(&ev).await { return fail(&format!("{e:#}")) }
        drop(_tx);
        let m = self.hub.model().await; let dir = m.threads.get(&b.thread).map(|t| t.worktree.clone()).unwrap_or_default(); drop(m);
        if !dir.is_empty() { let (p, t) = (std::path::Path::new(&dir).join("CHARTER.md"), gs(a, "text").to_string()); let _ = tokio::task::spawn_blocking(move || std::fs::write(p, t)).await; }
        (true, json!({"ok":true}))
    }
    /// Mcp.mail.call: the box itself; with the mailroom off the uberbot still lists and reads its mail
    async fn mail_box(self: &Arc<Self>, thread: &str, name: &str, a: &Value) -> Res {
        let (ok, p, conv_ok) = { let w = self.world_read().await;
            let (uber, sc) = (mail_uber(&w, thread), scope(&w, thread)); let on = w.setting("mail.on", "off") == "on";
            let free = ["mail", "mail_list", "mail_search"].contains(&name);
            let key = if sc.starts_with("thread:") { sc.clone() } else { format!("bot:{sc}") };
            let allowed = uber || w.mail.conv(gs(a, "conv")).parts.contains(&key);
            let gn = |k: &str, d: u64| a.get(k).and_then(Value::as_u64).unwrap_or(d);
            let p = json!({"bot":if uber { a.get("bot").and_then(Value::as_str).unwrap_or(&sc) } else { &sc },"status":gs(a, "status"),"project":gs(a, "project"),"q":gs(a, "q"),"skip":gn("skip", 0),"n":gn("n", gn("limit", 50)),"conv":gs(a, "conv"),"before":gs(a, "before"),"tags":a.get("tags").cloned().unwrap_or(Value::Null)});
            (on || (uber && ["mail_list", "mail_read"].contains(&name)), p, free || allowed) };
        if !(ok && conv_ok) { return fail("mail is off or the conversation is not yours") }
        match name {
            "mail_list" => (true, requests::list(&*self.world_read().await, &p)),
            "mail_search" => (true, requests::find(&*self.world_read().await, &p)),
            "mail_read" => { let r = self.mail_read(&json!(0), &p).await.remove(0); if r["ok"] == true { (true, r["result"].clone()) } else { (false, json!({"error":r["error"]})) } }
            "mail_tag" => { let tags: Vec<&str> = p["tags"].as_array().map(|x| x.iter().filter_map(Value::as_str).collect()).unwrap_or_default(); self.mail_commit(json!({"$":"MailTagged","bot":p["bot"],"conv":p["conv"],"tags":tags.join("\n"),"at":now_s()})).await }
            "mail_snooze" | "mail_done" => { let w = self.world_read().await; let now = now_s(); let sc = scope(&w, thread);
                let until = if name == "mail_done" { 0 } else { match a.get("until").and_then(Value::as_u64).filter(|u| *u > 0) { Some(u) => u, None => { let z = crate::bots::clock::Zones { settings: &w.settings }; when_parse(&format!("in {}", gs(a, "in")), now, &person_rule(&z, now)).unwrap_or(0) } } };
                let c = w.mail.conv(gs(a, "conv")); drop(w);
                self.mail_commit(json!({"$":"MailMarked","bot":sc,"conv":gs(a, "conv"),"status":if name == "mail_done" { "done" } else { "snoozed" },"seen":c.last,"until":until,"at":now})).await }
            "mail" => self.mail_send_tool(thread, a).await,
            _ => fail("unknown tool"),
        }
    }
    async fn mail_commit(&self, e: Value) -> Res { match self.hub.commit(&e).await { Ok(_) => (true, json!({"ok":true})), Err(e) => fail(&format!("{e:#}")) } }
    /// Mail.send from a thread: a bot's thread with the mailroom on gets the mail only; any other is delivered to, through the funnel, then filed in the conversation
    async fn mail_send_tool(self: &Arc<Self>, thread: &str, a: &Value) -> Res {
        let tx = self.tx_lock().await;
        let now = now_s();
        let text = gs(a, "text");
        let (to, conv, th, from, addr, quiet) = {
            let w = self.world_read().await;
            let run = w.mail.run_of(thread).cloned();
            let reply_to = |r: &super::mailbox::Run| w.mail.conv(&r.conv).parts.iter().find(|h| **h != format!("bot:{}", r.bot) && **h != format!("thread:{}", r.thread)).cloned().unwrap_or_default();
            let to = if a.get("to").is_some() { gs(a, "to").to_string() } else { run.as_ref().map(reply_to).unwrap_or_default() };
            let conv = if a.get("conv").is_some() { gs(a, "conv").to_string() } else { run.as_ref().map(|r| r.conv.clone()).unwrap_or_default() };
            if to.starts_with("room:") { return fail("mail to a room is not served here yet; use room_post") }
            let th = target(&w, &to);
            let (from, addr) = (w.mail_addr(thread), w.mail_addr(&th));
            let quiet = w.setting("mail.on", "off") == "on" && w.is_bot_thread(&th);
            (to, conv, th, from, addr, quiet)
        };
        let _ = to;
        if th.is_empty() || !self.hub.model().await.threads.contains_key(&th) { return (true, json!({"ok":true})) } // Mail.send.valid: an unknown target is no step
        let msg = self.hub_id("mail", now);
        let o = Origin::new(&from, "thread", "");
        let cid = if conv.is_empty() { super::route(&o, &addr) } else { conv.clone() };
        let filed = self.file_in_tx(&tx, now, &o, &addr, text, &msg, gs(a, "want"), vec![], &cid).await;
        drop(tx);
        if let Err(e) = filed { return fail(&e) }
        if !quiet { let id = format!("t:{thread}:{msg}"); if let Err(e) = self.inbox_deliver_raw(&th, &id, text, Some((from, "thread".into(), String::new()))).await { return fail(&e) } }
        (true, json!({"ok":true}))
    }
    /// Context.read: the owner's whole conversation, a page at a time; no other thread can be named
    async fn mail_context(&self, caller: &str, a: &Value) -> Res {
        let owner = { let w = self.world_read().await; let live = |t: &str| t == "running";
            let m = self.hub.model().await; let turn = m.threads.get(caller).map(|t| t.turn.clone()).unwrap_or_default(); drop(m);
            if w.private_is(caller) && live(&turn) { w.triage_thread() } else { match w.mail.run_of(caller) { Some(r) if r.live && live(&turn) && w.run_of(caller).is_some() => w.bot(&r.bot).map(|b| b.thread.clone()).unwrap_or_default(), _ => String::new() } } };
        let shape = a.as_object().map_or(a.is_null(), |o| o.iter().all(|(k, v)| (k == "query" && v.is_string()) || (k == "before" && v.is_number())));
        if owner.is_empty() || !shape { return (true, json!({"error":"mail_context requires a live owner-scoped mailroom run and only query/before arguments"})) }
        let q: String = gs(a, "query").chars().take(200).collect::<String>().to_lowercase(); let before = a.get("before").and_then(Value::as_u64).unwrap_or(0);
        // Snapshot the thread's own entries in ONE model.read lock, then run disk/archive reads
        // and text search inside `spawn_blocking` so Tokio async workers are never stalled.
        let snap = { let m = self.hub.model().await; m.own_ents_snap(&owner) };
        let store = self.hub.store.clone();
        let cache = Arc::clone(&self.context_cache);
        let owner_c = owner.clone();
        let q_c = q.clone();
        let res = tokio::task::spawn_blocking(move || {
            let mut ents = snap.read();
            if before > 0 {
                let cut = ents.partition_point(|e| (e.seq as u64) < before);
                ents.truncate(cut);
            }
            context_rows(&store, &cache, &owner_c, &ents, &q_c)
        }).await;
        let Ok(Ok(mut rows)) = res else {
            return (true, json!({"error":"Owner history unavailable; do not infer missing context or acknowledge an important ask. Escalate to the coordinator."}))
        };
        let next = if rows.len() > 20 { rows[19]["seq"].as_u64().unwrap_or(0) } else { 0 }; rows.truncate(20);
        (true, json!({"owner":owner,"link":super::route::ref_uri("thread", &owner),"messages":rows,"next":next}))
    }
}

/// Search only messages in the current owner snapshot. Anchor blocks at the
/// oldest end so an append changes just the last block. Check every sequence
/// number on a hit: deletion can leave the same endpoints and change the middle.
pub(crate) struct ContextBlock {
    owner: String,
    entries: Box<[crate::model::Ent]>,
    messages: Box<[(usize, Box<str>)]>,
}

// Two generations per hub. The cap fits a ~49k-entry coordinator history
// (about 12 MiB of message text) without retaining activity payloads.
pub(crate) type ContextCache = crate::retained::Cache<(u32, usize), Arc<ContextBlock>, 256, { 16 << 20 }>;

#[derive(serde::Deserialize)]
struct MsgTextEv<'a> {
    #[serde(rename = "$", borrow)]
    t: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    thread: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow)]
    text: Option<std::borrow::Cow<'a, str>>,
}

#[derive(serde::Deserialize)]
struct MsgRowEv<'a> {
    #[serde(rename = "$", borrow)]
    t: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    thread: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow)]
    msg: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow)]
    role: Option<std::borrow::Cow<'a, str>>,
    #[serde(borrow)]
    text: Option<std::borrow::Cow<'a, str>>,
    at: Option<u64>,
}

/// Fast pre-filtered parse of a raw journal line for `MessagePosted` text belonging to `owner`.
/// Skips ~90%+ of `ActivityLogged` lines without JSON parsing and applies `voice_mark::split`
/// for exact parity with `crate::model::parse_row`.
fn parse_msg_text_for_owner(line: &str, owner: &str) -> anyhow::Result<Option<String>> {
    if !line.contains("\"MessagePosted\"") {
        return Ok(None);
    }
    if let Ok(ev) = serde_json::from_str::<MsgTextEv<'_>>(line) {
        if &*ev.t != "MessagePosted" || ev.thread.as_deref().unwrap_or("") != owner {
            return Ok(None);
        }
        let raw = ev.text.as_deref().unwrap_or("");
        let text = match crate::model::voice_mark::split(raw) {
            (t, Some(_)) => t,
            (_, None) => raw.to_string(),
        };
        return Ok(Some(text));
    }
    let v: Value = serde_json::from_str(line)?;
    if v.get("$").and_then(Value::as_str) != Some("MessagePosted")
        || v.get("thread").and_then(Value::as_str).unwrap_or("") != owner
    {
        return Ok(None);
    }
    let raw = v.get("text").and_then(Value::as_str).unwrap_or("");
    let text = match crate::model::voice_mark::split(raw) {
        (t, Some(_)) => t,
        (_, None) => raw.to_string(),
    };
    Ok(Some(text))
}

/// Fast pre-filtered parse of a raw journal line into the `mail_context` JSON row shape,
/// without touching `Store::row_cache`.
fn parse_msg_row_for_owner(seq: u32, line: &str, owner: &str) -> anyhow::Result<Option<Value>> {
    if !line.contains("\"MessagePosted\"") {
        return Ok(None);
    }
    if let Ok(ev) = serde_json::from_str::<MsgRowEv<'_>>(line) {
        if &*ev.t != "MessagePosted" || ev.thread.as_deref().unwrap_or("") != owner {
            return Ok(None);
        }
        let raw = ev.text.as_deref().unwrap_or("");
        let text = match crate::model::voice_mark::split(raw) {
            (t, Some(_)) => t,
            (_, None) => raw.to_string(),
        };
        return Ok(Some(json!({
            "seq": seq as u64,
            "id": ev.msg.as_deref().unwrap_or(""),
            "role": ev.role.as_deref().unwrap_or(""),
            "text": text,
            "at": ev.at.unwrap_or(0),
        })));
    }
    let v: Value = serde_json::from_str(line)?;
    if v.get("$").and_then(Value::as_str) != Some("MessagePosted")
        || v.get("thread").and_then(Value::as_str).unwrap_or("") != owner
    {
        return Ok(None);
    }
    let raw = v.get("text").and_then(Value::as_str).unwrap_or("");
    let text = match crate::model::voice_mark::split(raw) {
        (t, Some(_)) => t,
        (_, None) => raw.to_string(),
    };
    Ok(Some(json!({
        "seq": seq as u64,
        "id": v.get("msg").and_then(Value::as_str).unwrap_or(""),
        "role": v.get("role").and_then(Value::as_str).unwrap_or(""),
        "text": text,
        "at": v.get("at").and_then(Value::as_u64).unwrap_or(0),
    })))
}

fn context_rows(
    store: &crate::store::Store,
    cache: &std::sync::Mutex<ContextCache>,
    owner: &str,
    ents: &[crate::model::Ent],
    q: &str,
) -> anyhow::Result<Vec<Value>> {
    let mut rows = Vec::new();
    let mut matches = Vec::new();
    if !q.is_empty() {
        let generation = store.quarantine_count();
        let chunks: Vec<&[crate::model::Ent]> = ents.chunks(512).collect();
        let mut prefetched: HashMap<usize, Arc<ContextBlock>> = HashMap::new();
        let mut batch_chunks = 1usize;
        let mut ci = chunks.len();
        while ci > 0 {
            let idx = ci - 1;
            let chunk = chunks[idx];
            let block = if let Some(b) = prefetched.remove(&idx) {
                b
            } else {
                let key = (chunk[0].seq, generation);
                let hit = cache.lock().unwrap().get(key)
                    .filter(|b| b.owner == owner && b.entries.starts_with(chunk));
                if let Some(b) = hit {
                    b
                } else {
                    // Batch consecutive/nearby missing 512-entry chunks progressively (1 -> 4 -> 16 chunks = 512 -> 2048 -> 8192 entries)
                    // into a single `store.get_many` call without polluting `Store::row_cache`.
                    let mut miss_chunks: Vec<usize> = Vec::with_capacity(batch_chunks);
                    {
                        let mut guard = cache.lock().unwrap();
                        let mut probe = ci;
                        while probe > 0 && miss_chunks.len() < batch_chunks {
                            let pi = probe - 1;
                            probe -= 1;
                            if prefetched.contains_key(&pi) { continue; }
                            let pc = chunks[pi];
                            let pk = (pc[0].seq, generation);
                            if guard.get(pk).is_some_and(|b| b.owner == owner && b.entries.starts_with(pc)) {
                                continue;
                            }
                            miss_chunks.push(pi);
                        }
                    }
                    batch_chunks = (batch_chunks * 4).min(16);
                    let total_ents: usize = miss_chunks.iter().map(|&pi| chunks[pi].len()).sum();
                    let mut line_idxs: Vec<usize> = Vec::with_capacity(total_ents);
                    for &pi in &miss_chunks {
                        for e in chunks[pi] {
                            line_idxs.push(e.seq as usize - 1);
                        }
                    }
                    let raw_lines = store.get_many(&line_idxs)?;
                    let mut line_iter = raw_lines.into_iter();
                    let mut to_put: Vec<((u32, usize), Arc<ContextBlock>, usize)> = Vec::with_capacity(miss_chunks.len());
                    for pi in miss_chunks {
                        let pc = chunks[pi];
                        let mut msgs: Vec<(usize, Box<str>)> = Vec::new();
                        for i in 0..pc.len() {
                            let line = line_iter.next().unwrap_or_default();
                            if let Some(text) = parse_msg_text_for_owner(&line, owner)? {
                                msgs.push((i, text.to_lowercase().into_boxed_str()));
                            }
                        }
                        let messages: Box<[_]> = msgs.into_boxed_slice();
                        let bytes = 128 + owner.len() + std::mem::size_of_val(pc)
                            + std::mem::size_of_val(messages.as_ref())
                            + messages.iter().map(|(_, text)| text.len() + 16).sum::<usize>();
                        let b = Arc::new(ContextBlock { owner: owner.into(), entries: pc.into(), messages });
                        to_put.push(((pc[0].seq, generation), Arc::clone(&b), bytes));
                        prefetched.insert(pi, b);
                    }
                    {
                        let mut guard = cache.lock().unwrap();
                        for (k, b, bytes) in to_put {
                            guard.put(k, b, bytes);
                        }
                    }
                    prefetched.remove(&idx).unwrap()
                }
            };
            for (i, text) in block.messages.iter().rev() {
                if *i < chunk.len() && text.contains(q) && matches.last() != Some(&chunk[*i]) {
                    matches.push(chunk[*i]);
                    if matches.len() == 21 { break }
                }
            }
            if matches.len() == 21 { break }
            ci -= 1;
        }
        matches.reverse();
    }
    // A search hydrates at most 21 results in one batch. Keep the cheaper
    // progressive tail read for an unfiltered page — both read raw lines via
    // `store.get_many` without polluting `Store::row_cache`.
    let ents = if q.is_empty() { ents } else { &matches };
    let mut end = ents.len();
    let mut size = 64;
    while rows.len() < 21 && end > 0 {
        let start = end.saturating_sub(size);
        let chunk: Vec<_> = ents[start..end].iter().rev().copied().collect();
        end = start;
        size = (size * 4).min(512);
        let line_idxs: Vec<usize> = chunk.iter().map(|e| e.seq as usize - 1).collect();
        for (e, line) in chunk.iter().zip(store.get_many(&line_idxs)?) {
            if let Some(row) = parse_msg_row_for_owner(e.seq, &line, owner)? {
                if !rows.iter().any(|x: &Value| x["seq"] == row["seq"]) {
                    rows.push(row);
                    if rows.len() == 21 { break }
                }
            }
        }
    }
    Ok(rows)
}

#[cfg(test)]
mod context_tests {
    use super::*;
    use crate::{model::{Ent, Model}, store::Store};

    // Previous progressive scan, including activity hydration and the 21st
    // result used to decide whether to offer another page.
    fn scan(store: &Store, ents: &[Ent], q: &str) -> Vec<Value> {
        let mut rows = vec![];
        let mut end = ents.len();
        let mut size = 64;
        while end > 0 {
            let start = end.saturating_sub(size);
            let chunk: Vec<_> = ents[start..end].iter().rev().copied().collect();
            for r in crate::model::hydrate_rows(store, &chunk, true).unwrap() {
                if r.kind == "msg" && r.thread == "owner" && r.text.to_lowercase().contains(q) {
                    rows.push(json!({"seq":r.seq,"id":r.id,"role":r.role,"text":r.text,"at":r.at}));
                    if rows.len() == 21 { return rows }
                }
            }
            size = (size * 4).min(512);
            end = start;
        }
        rows
    }

    fn history(dir: &std::path::Path, n: usize) -> Store {
        let path = dir.join("events.jsonl");
        let mut log = String::new();
        let body = "ordinary text ".repeat(38);
        for i in 0..n {
            let row = if i % 9 < 4 {
                json!({"$":"MessagePosted","thread":"owner","msg":format!("m{i}"),"at":i,"role":"user","text":format!("Café {i} {body}")})
            } else {
                json!({"$":"ActivityLogged","thread":"owner","act":format!("a{i}"),"tone":"tool","kind":"tool","summary":"activity only","at":i})
            };
            log.push_str(&row.to_string());
            log.push('\n');
        }
        std::fs::write(&path, log).unwrap();
        Store::open(&path).unwrap()
    }

    #[test]
    fn mail_context_search_matches_scan_across_pages_and_edits() {
        let dir = crate::plat::tmp::dir("mail-context-search");
        let store = history(&dir, 1150);
        let cache = Default::default();
        let mut model = Model::build(&store).unwrap();
        let check = |m: &Model, end: usize, q: &str| {
            let entries = m.own_ents_snap("owner").read();
            let entries = &entries[..end.min(entries.len())];
            let got = context_rows(&store, &cache, "owner", entries, q).unwrap();
            assert_eq!(got, scan(&store, entries, q), "end={end} query={q}");
            got
        };
        for q in ["", "café", "activity only", "fé 1 ", "no such text"] {
            for end in [1150, 1044, 512, 511, 0] { check(&model, end, q); }
        }
        let entries = model.own_ents_snap("owner").read();
        assert!(context_rows(&store, &cache, "other", &entries, "café").unwrap().is_empty());
        assert_eq!(check(&model, 1150, "fé 1 ").len(), 1);
        for event in [
            json!({"$":"MessageDeleted","thread":"owner","msg":"m1","at":1151}),
            json!({"$":"MessagePosted","thread":"owner","msg":"new","role":"user","text":"CAFÉ new","at":1152}),
        ] {
            let line = event.to_string();
            store.append(&line).unwrap();
            model.apply_line(store.len() as u32, &line);
            model.settle(&store);
        }
        assert!(check(&model, 1150, "fé 1 ").is_empty());
        assert_eq!(check(&model, 1150, "café")[0]["id"], "new");
        store.quarantine(0, &store.get(0).unwrap());
        assert!(check(&model, 1150, "fé 0 ").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mail_context_spaced_json_voice_mark_batched_calls_and_pagination() {
        let dir = crate::plat::tmp::dir("mail-context-parity");
        let path = dir.join("events.jsonl");
        let mut log = String::new();
        let vm = crate::model::voice_mark::Meta { via: "eot".into(), stt: "parakeet-v2".into(), conf: Some(0.91), doubt: vec!["PA0".into()], edited: false };
        // Build 6,000 entries: 90% ActivityLogged, 10% MessagePosted including spaced JSON and voice-marked messages.
        for i in 0..6000usize {
            if i == 123 {
                // Spaced JSON with hand-written whitespace
                log.push_str(&format!("{{ \"$\" : \"MessagePosted\" , \"thread\" : \"owner\" , \"msg\" : \"m{i}\" , \"role\" : \"user\" , \"text\" : \"Spaced needle {i}\" , \"at\" : {i} }}\n"));
            } else if i == 456 {
                let wrapped = crate::model::voice_mark::wrap("Spoken needle PA0", &vm);
                let row = json!({"$":"MessagePosted","thread":"owner","msg":format!("m{i}"),"role":"user","text":wrapped,"at":i});
                log.push_str(&row.to_string());
                log.push('\n');
            } else if i % 10 == 0 {
                let row = json!({"$":"MessagePosted","thread":"owner","msg":format!("m{i}"),"role":"assistant","text":format!("msg body {i}"),"at":i});
                log.push_str(&row.to_string());
                log.push('\n');
            } else {
                // Include an activity whose summary mentions "MessagePosted" to ensure no false positives.
                let summary = if i == 777 { "mentions \"MessagePosted\" in summary" } else { "activity noise" };
                let row = json!({"$":"ActivityLogged","thread":"owner","act":format!("a{i}"),"tone":"tool","kind":"tool","summary":summary,"at":i});
                log.push_str(&row.to_string());
                log.push('\n');
            }
        }
        std::fs::write(&path, log).unwrap();
        let store = Store::open(&path).unwrap();
        let mut model = Model::build(&store).unwrap();
        let cache = std::sync::Mutex::new(ContextCache::default());
        let ents = model.own_ents_snap("owner").read();

        // Deep cold search for a non-existent term: progressive batching (1 -> 4 -> 16 chunks)
        // must finish 12 chunks in <= 3 `store.get_many` calls instead of 12.
        store.reset_get_many_calls();
        let none = context_rows(&store, &cache, "owner", &ents, "absolutely-no-match").unwrap();
        assert!(none.is_empty());
        let cold_calls = store.get_many_calls();
        assert!(cold_calls <= 3, "expected <= 3 batched store.get_many calls for 12 chunks, got {cold_calls}");

        // Warm search hits ContextCache -> 0 `store.get_many` calls for search, 1 for final hydration of matches.
        store.reset_get_many_calls();
        let spaced = context_rows(&store, &cache, "owner", &ents, "spaced needle").unwrap();
        assert!(store.get_many_calls() <= 1, "warm search must only hydrate <= 1 batch of matches, got {}", store.get_many_calls());
        assert_eq!(spaced, scan(&store, &ents, "spaced needle"));
        assert_eq!(spaced.len(), 1);
        assert_eq!(spaced[0]["id"], "m123");

        // Voice-marked message strips wrapper metadata identically to `parse_row`.
        let voice = context_rows(&store, &cache, "owner", &ents, "spoken needle").unwrap();
        assert_eq!(voice, scan(&store, &ents, "spoken needle"));
        assert_eq!(voice.len(), 1);
        assert_eq!(voice[0]["text"], "Spoken needle PA0");
        // Wrapper text ("voice_message") must NOT match after voice_mark::split!
        assert!(context_rows(&store, &cache, "owner", &ents, "voice_message").unwrap().is_empty());

        // Activity mentioning "MessagePosted" must not be treated as a message.
        assert!(context_rows(&store, &cache, "owner", &ents, "mentions \"messageposted\"").unwrap().is_empty());

        // Unfiltered pagination with `before` matches `scan`.
        let page1 = context_rows(&store, &cache, "owner", &ents, "").unwrap();
        assert_eq!(page1, scan(&store, &ents, ""));
        assert_eq!(page1.len(), 21);
        let before = page1[19]["seq"].as_u64().unwrap();
        let cut = ents.partition_point(|e| (e.seq as u64) < before);
        let page2 = context_rows(&store, &cache, "owner", &ents[..cut], "").unwrap();
        assert_eq!(page2, scan(&store, &ents[..cut], ""));

        // Mid-chunk deletion invalidates the affected chunk cleanly.
        let del = json!({"$":"MessageDeleted","thread":"owner","msg":"m123","at":6001}).to_string();
        store.append(&del).unwrap();
        model.apply_line(store.len() as u32, &del);
        model.settle(&store);
        let ents2 = model.own_ents_snap("owner").read();
        assert!(context_rows(&store, &cache, "owner", &ents2, "spaced needle").unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn bench_mail_context_50k_zstd() {
        let dir = crate::plat::tmp::dir("bench-mail-context-50k");
        let path = dir.join("events.jsonl");
        let mut log = String::with_capacity(16 * 1024 * 1024);
        let act_pad = "tool output payload ".repeat(12);
        let msg_pad = "coordinator discussion body ".repeat(10);
        for i in 0..50_000usize {
            let row = if i % 10 == 0 {
                json!({"$":"MessagePosted","thread":"owner","msg":format!("m{i}"),"role":"assistant","text":format!("msg {i} {msg_pad}"),"at":i})
            } else {
                json!({"$":"ActivityLogged","thread":"owner","act":format!("a{i}"),"tone":"tool","kind":"tool","summary":format!("act {i} {act_pad}"),"at":i})
            };
            log.push_str(&row.to_string());
            log.push('\n');
        }
        std::fs::write(&path, &log).unwrap();
        let store = Store::open(&path).unwrap();
        // Compact into zstd archive segments like live production.
        let cfg = crate::store::CompactConfig {
            trigger_bytes: 1,
            hot_target_bytes: 64 * 1024,
            segment_bytes: 2 * 1024 * 1024,
            frame_bytes: 256 * 1024,
            min_archive_bytes: 64 * 1024,
        };
        let rep = store.compact(&cfg).unwrap();
        assert!(rep.compacted, "bench fixture must be zstd-compacted");
        let model = Model::build(&store).unwrap();
        let ents = model.own_ents_snap("owner").read();

        // Baseline: old 512-entry `hydrate_rows` loop (unmatched deep scan).
        store.reset_get_many_calls();
        let t0 = std::time::Instant::now();
        let mut old_hits = 0usize;
        for chunk in ents.chunks(512).rev() {
            for r in crate::model::hydrate_rows(&store, chunk, true).unwrap() {
                if r.kind == "msg" && r.thread == "owner" && r.text.to_lowercase().contains("no-such-term") {
                    old_hits += 1;
                }
            }
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let old_calls = store.get_many_calls();
        assert_eq!(old_hits, 0);

        // New: batched pre-filtered `context_rows` (cold).
        let store2 = Store::open(&path).unwrap();
        let cache = std::sync::Mutex::new(ContextCache::default());
        store2.reset_get_many_calls();
        let t1 = std::time::Instant::now();
        let res = context_rows(&store2, &cache, "owner", &ents, "no-such-term").unwrap();
        let new_cold_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let new_cold_calls = store2.get_many_calls();
        assert!(res.is_empty());

        // New: warm cache repeat.
        store2.reset_get_many_calls();
        let t2 = std::time::Instant::now();
        let res2 = context_rows(&store2, &cache, "owner", &ents, "no-such-term").unwrap();
        let new_warm_ms = t2.elapsed().as_secs_f64() * 1000.0;
        let new_warm_calls = store2.get_many_calls();
        assert!(res2.is_empty());

        eprintln!(
            "BENCH mail_context 50k zstd ({} segs, {} archived): OLD={:.2}ms ({} get_many) | NEW_COLD={:.2}ms ({} get_many, {:.2}x) | NEW_WARM={:.2}ms ({} get_many)",
            rep.segments_written, rep.lines_archived, old_ms, old_calls, new_cold_ms, new_cold_calls, old_ms / new_cold_ms, new_warm_ms, new_warm_calls
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

}
