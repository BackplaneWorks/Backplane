//! The mailroom's MCP tools: what a mail run, a coordinator's
//! back office and (with the mailroom on) any thread may call. What a thread lists follows what it is (`lists`); every call checks again on the state it runs on. Bodies stay in the journal.
//! Not served: `mail` to a room (it is `Bots.mail.room`: the net lane's rooms are not all here), `Bots.call.private`'s relay of notify_person is `notify_relay` below.
use super::{escalate::{disposition_key, disposition_pending}, requests, route::{Ctx, RouteOut, Step}, Origin};
use crate::{agents::mcp::{always_load, ToolSet}, api::Fut, bots::{clock::when_parse, far::gs, rpc::{now_s, Bots}, sched_text::person_rule, world::World}};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};

type Res = (bool, Value);
fn fail(m: &str) -> Res { (false, json!({"error":m})) }

const MAIL: [&str; 7] = ["mail", "mail_list", "mail_read", "mail_search", "mail_tag", "mail_snooze", "mail_done"];
pub(crate) const OWN: [&str; 14] = ["mail", "mail_list", "mail_read", "mail_search", "mail_tag", "mail_snooze", "mail_done", "decide", "escalate", "charter_set", "mail_dispose", "mail_context", "tell_person", "close_loop"];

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
        "escalate" => def(name, "Privately ask the owning coordinator about a decision, blocker, meaningful completion or uncertain result. Coordinator triage routes even person requests through the owner, never directly alerts. Supply exact input in a coordinator run; that also settles the input, so no mail_dispose after it. key correlates the same exact event/version across reports, rooms and wakes; use a new key for a new result.", json!({"to":p("string","bot or person."),"text":p("string","Contextual assessment and actionable source links."),"input":p("string","Exact current input ID; required for coordinator triage."),"key":p("string","Stable exact event/version, e.g. source ask ID, thread turn ID or artifact commit; not a broad topic.")}), &["to", "text"]),
        "charter_set" => def(name, "Front of house only: replace your mailroom charter.", json!({"text":p("string","The full charter."),"reason":p("string","Why it changed.")}), &["text", "reason"]),
        "mail_dispose" => def(name, "Live Mailroom run only: durably handle ONE exact current notice. Takes exactly {input, mode, reason}, and text with reply; no other key (there is no status, action or disposition). mode done/defer acknowledges a routine status or known hold without completing work or granting permission. reply files FYI to that input's existing local sender, without starting an agent. An input you escalated is already settled: do not dispose of it too. Pending/unknown replies are never automatically resent. Substantive decisions/escalations and external/product actions retain their existing review.", json!({"input":p("string","Exact current actionable input ID from the run brief or incoming mail heading."),"mode":p("string","done, defer, or reply. This does not mark the conversation or objective complete."),"reason":p("string","Why this notice needs no new action, is already handled, or remains deferred. Required, up to 2000 characters."),"text":p("string","For reply only: internal FYI text, up to 4000 characters. Target and conversation are fixed by the current input.")}), &["input", "mode", "reason"]),
        "mail_context" => def(name, "Read your coordinator's full stored conversation history, including older context beyond the brief. Owner identity is fixed by this live run; no target argument is accepted. With query, search text; before pages older rows by seq; use next from the result. Read-only; never acknowledges mail or answers approvals.", json!({"query":p("string","Text to find, or empty for recent history."),"before":p("integer","Read rows before this seq; zero means newest.")}), &[]),
        "close_loop" => def(name, "From your back office: tell the person how a thread you started for them ended. They get it once, in your conversation, as the reply to the message that asked for it. Refused while the thread is at work.", json!({"thread":p("string","The thread's id."),"outcome":p("string","done, failed, stopped, or blocked (only the person can move it on)."),"text":p("string","What the person reads: the result first, in one to four short lines, with links to what landed and plainly what was not done."),"said":p("string","Instead of text: the id of your own message in the conversation that already told them.")}), &["thread", "outcome"]),
        "tell_person" => def(name, "The ONLY explicit publication from a private coordinator turn into its original user conversation, and only for what is material: kind landed (merged to main), release (a build or release the person can try now), completed (a finished non-PR deliverable such as a local firmware build, CAD/PDF render, hardware BOM, or local analysis/task, or a finished user-requested thread with no PR/commit/release ref — never intermediate progress turns of recurring software leads), or needs_you (a decision, approval or blocker only the person can resolve). Every tell needs ref, which the hub verifies before anything is told: the pull request merged to main in the last two days (owner/repo#N) or a commit on main (commit:owner/repo@sha) for landed, the published release (release:owner/repo@tag) for release, the finished thread (thread:<id>, local or <link>~<id>) for completed, the ask open in the hub (ask:<id>) for needs_you; the text must name PR/commit/release refs. Without a verified ref nothing is told. The hub also refuses no-change status (nothing landed, nothing for you, nothing to try, unchanged, still waiting or testing, in review, queued, next in line, rebased, corrections), so end silently instead. Write like a crisp push notification: punchy 1-line headline + at most 2 short detail lines. Material tells are collected and go out together as one paced message (the reply's sends_at says when); needs_you goes at once. All ordinary final/commentary text stays private; empty output is successful. Once per owner/event key, with provenance and a told ledger receipt. Never grants approval or completes source work. Target is authenticated owner, never caller supplied.", json!({"text":p("string","Your crisp push-notification message (line 1: punchy headline; lines 2-3: concise details, checks and Next action, with actionable source links). Any file references must be full absolute paths under their project folder, never bare relative paths."),"key":p("string","Stable exact event/version key; repeated calls do not post twice."),"kind":p("string","landed, release, completed or needs_you."),"ref":p("string","What it is about, verified by the hub: owner/repo#N (merged pull request), commit:owner/repo@sha, release:owner/repo@tag, thread:<completed thread id>, or ask:<open ask id>.")}), &["text", "key", "kind", "ref"]),
        _ => Value::Null,
    }
}
/// Off-lock snapshot of thread identity & bot metadata from `World` so `mail_box`, `mail_tool`,
/// and `mail_send_tool` resolve `mail.on`, `uber.bot`, `private_is`, `run_of`, and `scope` with
/// zero `DiskMap` preads under `bots.world`.
struct ThreadScopeSnap {
    settings: crate::ckpt::DiskMap,
    raw_run: Option<super::mailbox::Run>,
    bot_for_thread: Option<String>,
    live_bots: std::collections::HashMap<String, String>,
    conv_parts: Vec<String>,
    conv_last: u64,
}
impl ThreadScopeSnap {
    fn from_world(w: &World, thread: &str, conv: &str) -> Self {
        let live_bots: std::collections::HashMap<String, String> = w.bots.values()
            .filter(|b| !b.deleted)
            .map(|b| (b.id.clone(), b.thread.clone()))
            .collect();
        let bot_for_thread = w.bots.values().find(|b| !b.deleted && b.thread == thread).map(|b| b.id.clone());
        let raw_run = w.mail.run_of(thread).cloned();
        let (conv_parts, conv_last) = if conv.is_empty() {
            (Vec::new(), 0)
        } else {
            let c = w.mail.conv(conv);
            (c.parts, c.last)
        };
        Self { settings: w.settings.clone(), raw_run, bot_for_thread, live_bots, conv_parts, conv_last }
    }
    fn resolve(&self, thread: &str) -> (bool, bool, String, bool) {
        let on = self.settings.get("mail.on").as_deref() == Some("on");
        let (ub, ub_is_triage_owner) = super::run::resolve_uber_off_lock(&self.settings, &self.live_bots);
        let uber_is = |bot: &str| !bot.is_empty() && !bot.contains('~') && ub == bot;
        let private_owner = |th: &str| -> String {
            let Some(rest) = th.strip_prefix("mailcoord-") else { return String::new() };
            let bot = self.settings.get(&format!("mail.private.owner.{th}")).map(|v| v.into_owned()).unwrap_or_default();
            if uber_is(&bot) && rest.strip_prefix(bot.as_str()).is_some_and(|r| r.starts_with('-')) { bot } else { String::new() }
        };
        let priv_owner = private_owner(thread);
        let priv_is = !priv_owner.is_empty();
        let run_ok = self.raw_run.as_ref().filter(|r| {
            (on || (ub_is_triage_owner && r.bot == ub)) && private_owner(&r.thread).is_empty()
        });
        let run_bot_id: Option<&str> = if let Some(r) = run_ok {
            self.live_bots.contains_key(&r.bot).then_some(r.bot.as_str())
        } else if priv_is {
            self.live_bots.contains_key(&priv_owner).then_some(priv_owner.as_str())
        } else {
            self.bot_for_thread.as_deref()
        };
        let sc = run_bot_id.map_or_else(|| format!("thread:{thread}"), str::to_string);
        let uber = uber_is(&sc);
        let run_is = priv_is || run_ok.is_some();
        (on, uber, sc, run_is)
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
        if private { v.extend(["mail_context", "tell_person", "close_loop"]) }
        m.insert(t, v);
    }
    m
}

pub struct MailTools(pub Arc<Bots>);
impl ToolSet for MailTools {
    fn list(&self, thread: &str) -> Vec<Value> {
        let l = self.0.mail_lists.read().unwrap();
        let mut v: Vec<Value> = l.get(thread).or_else(|| l.get("*")).map_or_else(Vec::new, |v| v.iter().map(|n| tool(n)).collect());
        // only a live mail run lists `mail_dispose`, and nearly every one ends in one of these three: loaded up front, it has no request that only searches for them
        if v.iter().any(|t| t["name"] == "mail_dispose") { for n in ["mail_dispose", "decide", "escalate"] { always_load(&mut v, n) } }
        v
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
    // an escalation settles its input: disposing of it too is what agents did most (92 refusals), and nothing is left to do
    if owner && !done && dispose_args(a) && c.disposition_live(&r) && !c.setting(&Ctx::triage_key(&r.bot, input), "").is_empty() { return ((true, answer(&r, input, "already settled by your escalation; nothing more to file")), Step::none()) }
    // the right input with a wrong key or mode: say which, the call is one edit away
    if c.disposition_valid(&r, input) && !dispose_args(a) {
        let got = a.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default();
        return ((false, json!({"error":format!("mail_dispose takes input, mode (done, defer or reply), reason, and text with reply; you sent {got}. Nothing was handled: send it again with those keys."),"current_input":input,"bound_input":r.mail})), Step::none())
    }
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
    let mut said = json!({"ok":true}); if owner { said["note"] = json!("This input is settled by the escalation. Do not call mail_dispose for it.") }
    ((true, said), st)
}

impl Bots {
    // The answer is planned before the event write. Only a committed decision can say "handled".
    async fn decide_tool(self: &Arc<Self>, report: &[String], extra: &[String], f: impl FnOnce(&mut Ctx) -> (Res, Step)) -> (Res, Vec<RouteOut>) {
        match self.decide_recorded(report, extra, &[], true, now_s(), None, f).await {
            (reply, Some(outs)) => (reply, outs),
            (_, None) => (fail("Could not commit the mail action. Check the current input and retry if it is still pending."), vec![]),
        }
    }
    /// Bots.call.private, Bots.call.scoped for notify_person (tool_call_at asks this first; None: its plain path): a back office publishes with tell_person only, a managed thread's
    /// notice goes through the coordinator
    pub async fn notify_relay(self: &Arc<Self>, thread: &str, a: &Value) -> Option<Res> {
        let (private, managed, run) = { let w = self.world_read().await; (w.private_is(thread), w.managed(thread), w.run_of(thread).cloned()) };
        if private { return Some(fail("Private coordinator: use tell_person(text, key, kind, ref) to publish only what is material (landed, release, completed, needs_you, its ref verified by the hub) into the original user conversation. No message was sent and no approval or source input was handled.")) }
        if !managed { return None }
        let (reason, text) = (gs(a, "reason").to_string(), gs(a, "text").to_string());
        let (res, outs) = self.decide_tool(&[], &[], |c| match &run {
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
                let (r, outs) = self.decide_tool(&[], &extra, |c| dispose(c, thread, a)).await;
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
                let (r, outs) = self.decide_tool(&report, &extra, |c| {
                    let allowed = c.w.private_is(thread) && c.th(thread).turn == "running" && private_args(a);
                    if !allowed { return ((false, json!({"ok":false,"scope":"Explicit publication to this private coordinator's original conversation only; no approval or source work changed"})), Step::none()) }
                    if let Some(why) = c.loop_tells(thread, gs(a, "kind"), &proof) { return ((false, json!({"ok":false,"told":false,"error":why})), Step::none()) }
                    match c.tell_gate(thread, gs(a, "text").trim(), gs(a, "key").trim(), gs(a, "kind"), &proof) {
                        Err(why) => ((false, json!({"ok":false,"told":false,"error":why})), Step::none()),
                        Ok((st, at)) => { due = at; let sent = at != 0 && at <= c.now;
                            ((true, json!({"ok":true,"told":if sent { "now" } else if at == 0 { "already" } else { "batched" },"sends_at":at,"scope":"Explicit publication to this private coordinator's original conversation only; no approval or source work changed"})), st) }
                    }
                }).await; self.perform(outs).await;
                if r.0 && due > 0 { self.done_tick().await; self.arm_done_timer().await }
                r
            }
            "close_loop" => self.close_loop_tool(thread, a).await,
            "decide" | "escalate" | "charter_set" => {
                let snap = { let w = self.world_read().await; ThreadScopeSnap::from_world(&w, thread, "") };
                let (mail_on, uber, _, run_is) = snap.resolve(thread);
                let on = mail_on || (uber && run_is);
                if !on { return fail("mail is off") }
                if name == "charter_set" { return self.charter_set(thread, a).await }
                let (r, outs) = self.decide_tool(&[], &[], |c| run_call(c, thread, name, a)).await; self.perform(outs).await; r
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
        let conv_arg = gs(a, "conv");
        let free = ["mail", "mail_list", "mail_search"].contains(&name);
        let snap = {
            let w = self.world_read().await;
            ThreadScopeSnap::from_world(&w, thread, if free { "" } else { conv_arg })
        };
        let (on, uber, sc, _) = snap.resolve(thread);
        let key = if sc.starts_with("thread:") { sc.clone() } else { format!("bot:{sc}") };
        let allowed = uber || snap.conv_parts.contains(&key);
        let gn = |k: &str, d: u64| a.get(k).and_then(Value::as_u64).unwrap_or(d);
        let p = json!({"bot":if uber { a.get("bot").and_then(Value::as_str).unwrap_or(&sc) } else { &sc },"status":gs(a, "status"),"project":gs(a, "project"),"q":gs(a, "q"),"skip":gn("skip", 0),"n":gn("n", gn("limit", 50)),"conv":conv_arg,"before":gs(a, "before"),"tags":a.get("tags").cloned().unwrap_or(Value::Null)});
        let ok = on || (uber && ["mail_list", "mail_read"].contains(&name));
        if !(ok && (free || allowed)) { return fail("mail is off or the conversation is not yours") }
        match name {
            "mail_list" => {
                let page = { requests::list_page(&*self.world_read().await, &p) };
                (true, requests::list_json(page))
            }
            "mail_search" => {
                let page = { requests::find_page(&*self.world_read().await, &p) };
                (true, requests::find_json(page))
            }
            "mail_read" => { let r = self.mail_read(&json!(0), &p).await.remove(0); if r["ok"] == true { (true, r["result"].clone()) } else { (false, json!({"error":r["error"]})) } }
            "mail_tag" => { let tags: Vec<&str> = p["tags"].as_array().map(|x| x.iter().filter_map(Value::as_str).collect()).unwrap_or_default(); self.mail_commit(json!({"$":"MailTagged","bot":p["bot"],"conv":p["conv"],"tags":tags.join("\n"),"at":now_s()})).await }
            "mail_snooze" | "mail_done" => {
                let now = now_s();
                let until = if name == "mail_done" { 0 } else {
                    match a.get("until").and_then(Value::as_u64).filter(|u| *u > 0) {
                        Some(u) => u,
                        None => {
                            let z = crate::bots::clock::Zones { settings: &snap.settings };
                            when_parse(&format!("in {}", gs(a, "in")), now, &person_rule(&z, now)).unwrap_or(0)
                        }
                    }
                };
                self.mail_commit(json!({"$":"MailMarked","bot":sc,"conv":conv_arg,"status":if name == "mail_done" { "done" } else { "snoozed" },"seen":snap.conv_last,"until":until,"at":now})).await
            }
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
        let (to, conv, th, from, addr, is_bot_th, settings) = {
            let w = self.world_read().await;
            let run = w.mail.run_of(thread).cloned();
            let reply_to = |r: &super::mailbox::Run| w.mail.conv(&r.conv).parts.iter().find(|h| **h != format!("bot:{}", r.bot) && **h != format!("thread:{}", r.thread)).cloned().unwrap_or_default();
            let to = if a.get("to").is_some() { gs(a, "to").to_string() } else { run.as_ref().map(reply_to).unwrap_or_default() };
            let conv = if a.get("conv").is_some() { gs(a, "conv").to_string() } else { run.as_ref().map(|r| r.conv.clone()).unwrap_or_default() };
            if to.starts_with("room:") { return fail("mail to a room is not served here yet; use room_post") }
            let th = target(&w, &to);
            let (from, addr) = (w.mail_addr(thread), w.mail_addr(&th));
            let is_bot_th = w.is_bot_thread(&th);
            (to, conv, th, from, addr, is_bot_th, w.settings.clone())
        };
        let quiet = is_bot_th && settings.get("mail.on").as_deref() == Some("on");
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
        // Read `caller`'s turn state from `model.read()` and drop it BEFORE acquiring `bots.world`
        // so we never nest `model.read()` inside `bots.world` (lock-order inversion).
        let live = {
            let m = self.hub.model().await;
            m.threads.get(caller).is_some_and(|t| t.turn == "running")
        };
        let owner = if !live {
            String::new()
        } else {
            let w = self.world_read().await;
            if w.private_is(caller) {
                w.triage_thread()
            } else {
                match w.mail.run_of(caller) {
                    Some(r) if r.live && w.run_of(caller).is_some() => {
                        w.bot(&r.bot).map(|b| b.thread.clone()).unwrap_or_default()
                    }
                    _ => String::new(),
                }
            }
        };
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
    fn thread_scope_snap_matches_world_helpers_and_list_find_parity() {
        let mut w = World::default();
        w.apply("BotSet", &json!({"id":"bub","name":"Bub","thread":"tb","at":1}));
        w.apply("BotSet", &json!({"id":"dev","name":"Dev","thread":"td","at":1}));
        w.apply("SettingSet", &json!({"key":"uber.bot","value":"bub","at":1}));
        w.apply("SettingSet", &json!({"key":"mail.on","value":"on","at":1}));
        w.apply("SettingSet", &json!({"key":"mail.private.owner.mailcoord-bub-1","value":"bub","at":1}));
        w.apply("RunSet", &json!({"thread":"run-1","bot":"bub","conv":"c1","mail":"m1","at":1}));
        w.apply("RunSet", &json!({"thread":"run-2","bot":"dev","conv":"c2","mail":"m2","at":1}));
        w.apply("RunSet", &json!({"thread":"mailcoord-bub-1","bot":"bub","conv":"c3","mail":"m3","at":1}));

        for th in ["tb", "td", "run-1", "run-2", "mailcoord-bub-1", "mailcoord-other-1", "user-th"] {
            let snap = ThreadScopeSnap::from_world(&w, th, "c1");
            let (on, uber, sc, run_is) = snap.resolve(th);
            assert_eq!(on, w.setting("mail.on", "off") == "on", "on({th})");
            assert_eq!(uber, mail_uber(&w, th), "uber({th})");
            assert_eq!(sc, scope(&w, th), "scope({th})");
            assert_eq!(run_is, w.run_is(th), "run_is({th})");
        }

        // Mail list/find split-lock helpers must produce identical JSON to requests::list/find.
        for i in 0..50u64 {
            w.apply("MailFiled", &json!({
                "conv": {"id": format!("c{i:03}"), "subject": format!("Subject {i}"), "kind": "thread", "parts": ["bot:bub", "person"], "project": "p1", "tags": ["t"], "made": 100 + i, "last": 100 + i, "n": 1},
                "mail": {"id": format!("m{i:03}"), "conv": format!("c{i:03}"), "from": "person", "to": "bot:bub", "kind": "thread", "ref": "", "want": "act", "head": format!("Hello {i}"), "size": 10, "at": 100 + i},
                "at": 100 + i
            }));
        }
        let lp = json!({"bot":"bub","status":"","project":"","skip":5,"n":20});
        assert_eq!(requests::list_json(requests::list_page(&w, &lp)), requests::list(&w, &lp));
        let fp = json!({"bot":"bub","q":"subject 1","n":15});
        assert_eq!(requests::find_json(requests::find_page(&w, &fp)), requests::find(&w, &fp));
    }

    #[test]
    #[ignore]
    fn perf_bench_mail_box_lock_hold_2k_convs_117k_settings() {
        use std::time::Instant;
        let dir = crate::plat::tmp::dir("bench-mail-box");
        let mut w = World::default();
        w.apply("BotSet", &json!({"id":"bub","name":"Bub","thread":"tb","at":1}));
        w.apply("RunSet", &json!({"thread":"run-1","bot":"bub","conv":"c0001","mail":"m0001","at":1}));
        let mut map = std::collections::BTreeMap::new();
        map.insert("uber.bot".to_string(), "bub".to_string());
        map.insert("mail.on".to_string(), "on".to_string());
        for i in 0..115_000u32 {
            map.insert(format!("z.pad.{i:06}"), format!("v{i}"));
        }
        for i in 0..2000u64 {
            w.apply("MailFiled", &json!({
                "conv": {"id": format!("c{i:04}"), "subject": format!("Conversation {i} hardware review"), "kind": "thread", "parts": ["bot:bub", "person"], "project": "p1", "tags": ["hw"], "made": 1000 + i, "last": 1000 + i, "n": 3},
                "mail": {"id": format!("m{i:04}"), "conv": format!("c{i:04}"), "from": "person", "to": "bot:bub", "kind": "thread", "ref": "", "want": "act", "head": format!("Body summary {i}"), "size": 24, "at": 1000 + i},
                "at": 1000 + i
            }));
        }
        let mut dm = crate::ckpt::DiskMap::default();
        for (k, v) in map { dm.insert(k, v); }
        let dm_path = dir.join("settings.bin");
        dm.compact_to(&dm_path).unwrap();
        w.settings = dm;

        let p = json!({"bot":"bub","status":"","project":"","skip":0,"n":50});
        let iters = 30;
        let t0 = Instant::now();
        for _ in 0..iters {
            // BEFORE: under bots.world: mail_uber + scope + setting("mail.on") + requests::list (JSON under lock)
            let uber = mail_uber(&w, "run-1");
            let sc = scope(&w, "run-1");
            let on = w.setting("mail.on", "off") == "on";
            let res = requests::list(&w, &p);
            std::hint::black_box((uber, sc, on, res));
        }
        let before_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = Instant::now();
        for _ in 0..iters {
            // AFTER: under bots.world: ThreadScopeSnap::from_world + requests::list_page (no DiskMap, no JSON under lock)
            let snap = ThreadScopeSnap::from_world(&w, "run-1", "");
            let page = requests::list_page(&w, &p);
            std::hint::black_box((snap, page));
        }
        let after_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH mail_box bots.world hold (2,000 convs, 117k DiskMap settings):\n\
             - BEFORE (DiskMap + JSON under lock):     {before_ms:.3} ms\n\
             - AFTER  (zero DiskMap, JSON off-lock):   {after_ms:.3} ms ({:.1}x faster)",
            before_ms / after_ms.max(0.0001),
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

}
