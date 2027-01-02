//! Ordering: what the agents call (docs/order.md; 0.14's src/core/order and src/server/orderio). `order_review` is every thread's while Ordering is on,
//! the rest are a buy thread's own (the setting `buy.<thread>`). Ordering off refuses all of them, even for an agent that remembers them from before.
//!
//! The design's fingerprint keeps a review current only while the files are as they were: `.backplane/review.json` keeps it with the verdict.
//!
//! `order_quote` sends nothing itself: it opens the approval card, and only the person's Send (`answered`, from `Agents::answer`) uploads, and only the files they were shown:
//! private copies of them, held against the hashes the hub noted when it asked (settings/order_files.rs).
//! A quote's token is kept in `<home>/orders/<quote>.json` (0600) and nowhere else: the log holds the link as `order:<quote>` and the hub writes the real one only into what it
//! draws for a client (`pay_shown`), so no agent can read it back with thread_read and no log or far thread carries it. On a copy nothing here sends or follows anything.
use crate::agents::{lines::hub_id, now_s, Agents};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io::Write, path::{Path, PathBuf}, sync::Arc, time::Duration};
use crate::plat::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

pub use super::order_view::*;
use super::order_files::Sums;
fn sv<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn fail(m: &str) -> (bool, Value) { (false, json!({"error":m})) }

pub const OFF: &str = "Ordering is off; the person can turn it on in Settings";
pub const NOT_BUY: &str = "only a buy thread has this tool";
const QUOTE_ASKED: &str = "The person is asked on their screen whether to send these files (Send or Not now). End your turn now. Once they send, the files go to the order server and the quote is made (usually 1-2 minutes); the thread shows the person it is on its way, Backplane posts the quote here and you get a message with its total. There is nothing more for them to press: never ask them to send or approve again.";
const STATUS_UNSENT: &str = "The files are not sent yet: Backplane's question whether to send them (Send or Not now) is open on the person's screen. Say so in a line and end your turn; you get a message once they answer.";
const LOST: &str = "The person pressed Send, but Backplane restarted since it asked and no longer has that list of files, so nothing was sent. Call order_quote again with the same folder; they will be asked once more.";
/// The upload went out and no clear answer came. The request carries nothing by which the server could tell a second one from the first.
const UNCLEAR: &str = "The person pressed Send and the files went out, but no clear answer came back, so it is not known whether the order server took them. Backplane did not send them again: the server would not recognise a repeat. If it took them, Backplane cannot look that quote up. A quote is not an order: nothing was ordered or charged. Tell the person so in a line, and call order_quote again only when they ask for a new quote.";
/// The lines the person reads of a Send (i18n/*.msg, `order.note.*`: the clients find a line's message by its English).
const NOTE_LOST: &str = "Not sent: Backplane no longer has the list of files you approved.";
const NOTE_OLD: &str = "Not sent: an earlier Backplane asked you, and it did not note what is in the files. A new question is needed.";
const NOTE_STOPPED: &str = "Not sent: Backplane was stopped after you pressed Send and before the files went out.";
const NOTE_UNREACHED: &str = "Not sent: the order server could not be reached.";
const NOTE_UNCLEAR: &str = "It is not known whether the order server took the files: no clear answer came back. Nothing was ordered or charged. If it did, Backplane cannot look that quote up; ask for a new quote here when you want one.";
const NOTE_NO_CHOICE: &str = "This quote can no longer be chosen from. A new quote is needed.";
const NOTE_CHOICE_UNSENT: &str = "Your choice was not sent: the order server could not be reached. Choose again below.";
const DECLINED: &str = "The person chose not to send the files (Not now). Ask whether anything should change first.";
const COPY_SENDS_NOTHING: &str = "a hub on a copied log (BACKPLANE_COPY=1) sends nothing to the order server";
const ASKED: &str = "Asked on the person's screen. End your turn now: their answer comes as their next message, however long they take.";
/// Order.skipped: a dismissed question, said as the person's message so its agent hears it (silence left the thread waiting).
const ISSUES_KEPT: usize = 8;

// ---- the tools ----

fn prop(desc: &str) -> Value { json!({"type":"string","description":desc}) }
fn def(name: &str, desc: &str, props: Value, required: Value) -> Value { json!({"name":name,"description":desc,"inputSchema":{"type":"object","properties":props,"required":required}}) }
/// Order.review.tool: every thread's agent has this one (a buy thread checks, a review records).
fn review_tool() -> Value {
    def("order_review", "The project's manufacturing review. gate (a buy thread, before exporting): Backplane checks the review and, unless it is current and passed, shows the person why and asks them; answers what it did. check: whether the design (its boards, schematics, models and fab files) was reviewed since it last changed; answers state (none, stale or current), verdict, summary and issues. record: after a manufacturing review, keep its verdict (ok or issues), a one-line summary and the issues, one short line each, with the design as it is now.",
        json!({"action":prop("gate, check or record"),"verdict":prop("record: ok or issues"),"summary":prop("record: one line"),
            "issues":{"type":"array","items":{"type":"string"},"description":"record: what must change, one short line each (\"Shade: walls 0.6 mm, need 0.8\"), at most 8; none when ok."}}), json!(["action"]))
}
fn quote_tool() -> Value {
    def("order_quote", "Get a quote for an exported order: the folder (from this thread's folder, e.g. mfg/20261017-0930) holding manifest.json and the files it lists. Backplane shows the person every file it would send and asks them first, and answers at once: end your turn. Once they send, it uploads the files, waits for the quote (a minute or two), posts it in this thread with a Buy now link and sends you a message with its total and any problems (or that they chose not to send).",
        json!({"dir":prop("The order's folder, from this thread's folder.")}), json!(["dir"]))
}
fn status_tool() -> Value { def("order_status", "Where this thread's last quote or order stands: waiting, quoted (with its total), paid, placed, shipped (with tracking) or delivered.", json!({}), json!([])) }
fn cancel_tool() -> Value {
    def("order_cancel", "Cancel this thread's unpaid order and remove the Order card from the chat (or dismiss a delivered/expired/failed order card). Use when the person clicked Buy it by mistake, changed their mind, or asks to remove the order card.",
        json!({"reason": prop("Optional short reason why the order is being cancelled or dismissed.")}), json!([]))
}
fn ask_tool() -> Value {
    def("order_ask", "Ask the person one question, shown in its own card in the thread on every device: choices they can tap, or with typed a box to type the answer in (where it ships); they may always type their own answer. Answers at once: end your turn, and their answer comes as their next message, however long they take.",
        json!({"question":prop("The question, short and plain."),"options":{"type":"array","items":{"type":"string"},"description":"Two to four short choices, the likely one first; none with typed."},
            "typed":{"type":"boolean","description":"true when the answer is typed (the country it ships to, and for the US its state): the person gets a box with Continue."},"last":prop("With typed: the earlier order's answer (its country's name, or its US state), offered as a quick choice."),
            "pick":{"type":"boolean","description":"true for the list of what would be ordered: options are every board and part (as many as there are), all ticked; the person unticks what to leave out and may type more parts of the project. Their answer says what to order, what to leave out and what they added."}}), json!(["question"]))
}
/// Bots.order.tools: what a thread's agent is shown: none with Ordering off, a buy thread's own only in a buy thread.
pub fn defs(on: bool, buy: bool) -> Vec<Value> {
    if !on { return vec![] }
    let mut v = if buy { vec![quote_tool(), status_tool(), ask_tool(), cancel_tool()] } else { vec![] }; v.push(review_tool()); v
}
pub async fn listed(ag: &Arc<Agents>, thread: &str) -> Vec<Value> { let w = ag.world().await; defs(w.setting("order.enabled") != "off", !w.setting(&format!("buy.{thread}")).is_empty()) }

/// Hub.order.on / Hub.order.k: every order tool's call.
pub async fn call(ag: &Arc<Agents>, thread: &str, name: &str, a: &Value) -> (bool, Value) {
    let (on, buy, cwd) = { let w = ag.world().await; (w.setting("order.enabled") != "off", !w.setting(&format!("buy.{thread}")).is_empty(), w.cwd(thread)) };
    if !on { return fail(OFF) }
    if !buy && name != "order_review" { return fail(NOT_BUY) }
    match name {
        "order_ask" => question(ag, thread, a).await,
        "order_quote" => quote(ag, thread, &cwd, a).await,
        "order_status" => status(ag, thread).await,
        "order_cancel" => cancel_order(ag, thread, a).await,
        "order_review" => match sv(a, "action") {
            "gate" => gate(ag, thread, &cwd).await,
            "record" if crate::copy::on() => fail(crate::copy::HOME_ONLY),
            "record" => record(ag, &cwd, a).await,
            _ => review(&cwd, a).await,
        },
        _ => fail("unknown tool"),
    }
}

// ---- the question ----

/// Order.ask.tool
pub fn ask_tool_name(typed: bool) -> &'static str { if typed { "order_ask.typed" } else { "order_ask" } }
/// The person's answer to the list, as their message: what to order, what to leave out, what they added (the typed text after Continue).
pub fn pick_answer(items: &[&str], off: &[usize], added: &str) -> String {
    let (on, out): (Vec<(usize, &&str)>, Vec<(usize, &&str)>) = items.iter().enumerate().partition(|(i, _)| !off.contains(i));
    let list = |v: &[(usize, &&str)]| v.iter().map(|(_, t)| **t).collect::<Vec<_>>().join("; ");
    let mut t = if on.is_empty() { "Order none of the listed items.".to_string() } else { format!("Order: {}.", list(&on)) };
    if !out.is_empty() { t += &format!(" Leave out: {}.", list(&out)); }
    let added = added.trim(); if !added.is_empty() && !added.eq_ignore_ascii_case("all") { t += &format!(" The person also wrote: {added}"); }
    t
}
/// Order.ask.value: a quick choice "<it> · last time" is sent as <it>.
/// Order.ask.choices: the ask's options, a line each, the earlier answer first and not twice.
pub fn ask_choices(last: &str, options: &[String]) -> String {
    let last = last.trim();
    let rest = options.iter().map(|o| o.trim()).filter(|o| !o.is_empty() && *o != last).map(str::to_string);
    if last.is_empty() { rest.collect::<Vec<_>>().join("\n") } else { std::iter::once(format!("{last}{LAST_MARK}")).chain(rest).collect::<Vec<_>>().join("\n") }
}
/// Hub.answer.order: what the person's answer to an order question posts in its thread, as their message (a dismissed one posts none: agents/tools.rs `put_away`).
pub fn answer_text(answer: &str) -> &str { ask_value(answer.trim()) }

async fn open_ask(ag: &Arc<Agents>, thread: &str, tool: &str, detail: &str, options: &str, first: Vec<Value>) {
    let now = now_s(); let id = hub_id("q", now, ag.seq_n());
    let mut ev = first; ev.push(json!({"$":"AskOpened","id":id,"thread":thread,"kind":"input","tool":tool,"detail":detail,"options":options,"at":now}));
    ev.push(ag.pending_ev(thread, 1, "", now).await); ag.commit_events(ev).await;
}
/// Od.question: it parks nothing: the answer is posted in the thread as the person's message, however long they take.
async fn question(ag: &Arc<Agents>, thread: &str, a: &Value) -> (bool, Value) {
    let options: Vec<String> = a["options"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    if a["pick"].as_bool().unwrap_or(false) && !options.is_empty() {
        let items: Vec<String> = options.iter().map(|o| o.trim().replace('\n', " ")).filter(|o| !o.is_empty()).collect();
        open_ask(ag, thread, PICK_TOOL, sv(a, "question"), &items.join("\n"), vec![]).await; return (true, json!(ASKED))
    }
    open_ask(ag, thread, ask_tool_name(a["typed"].as_bool().unwrap_or(false)), sv(a, "question"), &ask_choices(sv(a, "last"), &options), vec![]).await;
    (true, json!(ASKED))
}

// ---- a part the fab has too few of ----

/// Sent with an upload: this hub can ask the person how to go on when parts are short. Without it the order server answers as it always did.
const STOCK_ACCEPTS: &str = "stock-choice";
/// The question the hub itself asks when a quote waits on that choice. Its options are the server's labels, and `STOCK_CHANGE`.
pub const STOCK_TOOL: &str = "order_ask.stock";
pub const STOCK_CHANGE: &str = "Change the part first";
const STOCK_Q: &str = "Part of this order is short of stock. How should it go on?";
const STOCK_CHANGE_SAID: &str = "Change the part first: find one that is in stock, tell me what would change and ask before you change the design. Then get a new quote.";
/// The record's state while its quote waits on the choice: nothing is followed yet.
const CHOOSING: &str = "choosing";
async fn ask_stock(ag: &Arc<Agents>, thread: &str, q: &Value) {
    let options: Vec<&str> = stock_choices(q).into_iter().map(|c| sv(c, "label")).chain([STOCK_CHANGE]).collect();
    open_ask(ag, thread, STOCK_TOOL, STOCK_Q, &options.join("\n"), vec![]).await
}
/// The person answered it (the card is closed). One of the quote's own choices goes to the order server, and the quote it makes is posted.
/// Anything else is their message to the agent.
pub async fn stock_answered(ag: &Arc<Agents>, thread: &str, options: &str, answer: &str) -> Result<(), String> {
    let answer = answer.trim();
    if answer == STOCK_CHANGE || !options.lines().any(|l| l.trim() == answer) {
        return ag.deliver(thread, &hub_id("m", now_s(), ag.seq_n()), if answer == STOCK_CHANGE { STOCK_CHANGE_SAID } else { answer }, None, vec![]).await
    }
    let (ag, thread, answer) = (ag.clone(), thread.to_string(), answer.to_string());
    tokio::spawn(async move { stock_chosen(&ag, &thread, &answer).await }); Ok(())
}
async fn stock_chosen(ag: &Arc<Agents>, thread: &str, label: &str) {
    if crate::copy::on() { return say(ag, thread, "warn", COPY_SENDS_NOTHING).await }
    let home = ag.hub.cfg.home.clone(); let now = now_s();
    let id = serde_json::from_str::<Value>(&ag.hub.setting(&format!("order.quote.{thread}")).await.unwrap_or_default()).map(|v| sv(&v, "id").to_string()).unwrap_or_default();
    let (h2, th) = (home.clone(), thread.to_string());
    let rec = tokio::task::spawn_blocking(move || records(&h2).into_iter().map(|(r, _)| r).find(|r| r.thread == th && r.id == id)).await.ok().flatten();
    let Some(r) = rec else { return tell(ag, thread, NOTE_NO_CHOICE, "The person chose how to go on with the short part, but this thread no longer has that quote. Call order_quote again for a new one.").await };
    // the thread waits on the quote again until it is posted
    ag.commit_events(vec![json!({"$":"SettingSet","key":format!("order.wait.{thread}"),"value":now.to_string(),"at":now})]).await;
    let q = get(&home, &r).await; let ready = sv(&q, "status") == "ready";
    if ready && stock_choices(&q).is_empty() { return quoted(ag, r, q).await } // chosen before, and the answer was lost
    let choice = stock_choices(&q).into_iter().find(|c| sv(c, "label") == label).map(|c| sv(c, "id").to_string());
    let (code, body) = match choice {
        Some(c) if ready => post(&home, &r, "choice", &json!({"choice":c})).await,
        _ if crate::settings::fab::transient(&q) => ("000".into(), String::new()),
        _ => ("409".into(), String::new()),
    };
    if code.starts_with('2') {
        say(ag, thread, "info", &format!("Chosen: {label}")).await;
        return quoted(ag, r, serde_json::from_str(&body).unwrap_or(Value::Null)).await
    }
    if matches!(code.as_bytes(), [b'4', _, _]) && code != "429" {
        return tell(ag, thread, NOTE_NO_CHOICE, "The order server no longer takes the person's choice for this quote (it expired, or a choice was made before). Nothing was ordered or paid. Call order_quote again for a new quote.").await
    }
    // away, busy or restarting: the choice is not lost, the person is asked again
    say(ag, thread, "warn", NOTE_CHOICE_UNSENT).await;
    ag.commit_events(vec![json!({"$":"SettingSet","key":format!("order.wait.{thread}"),"value":"","at":now_s()})]).await;
    open_ask(ag, thread, STOCK_TOOL, STOCK_Q, &ask_stock_again(&q, label), vec![]).await
}
/// The same question once more: the server's choices when it answered, else the one the person pressed.
fn ask_stock_again(q: &Value, label: &str) -> String {
    let mut o: Vec<&str> = stock_choices(q).into_iter().map(|c| sv(c, "label")).collect(); if o.is_empty() { o.push(label) } o.push(STOCK_CHANGE); o.join("\n")
}

// ---- the review ----

/// Order.review.state
pub fn review_state(fp: &str, rec: &Value) -> &'static str { let r = sv(rec, "fingerprint"); if r.is_empty() { "none" } else if r == fp { "current" } else { "stale" } }
/// Order.review.lines: an issues list's strings, trimmed, blank ones left out, at most eight.
fn review_lines(v: &Value) -> Vec<String> { v.as_array().into_iter().flatten().filter_map(Value::as_str).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).take(ISSUES_KEPT).collect() }
/// Order.review.said: what check answers; `why` for a record of a hub that did not note the rules (it cannot tell whether they changed).
pub fn review_said(fp: &str, rec: &Value) -> Value {
    let mut said = json!({"state":review_state(fp, rec),"verdict":sv(rec, "verdict"),"summary":sv(rec, "summary"),"issues":review_lines(&rec["issues"]),"at":rec["at"].as_u64().unwrap_or(0)});
    if said["state"] == "stale" && before_rules(sv(rec, "fingerprint")) { said["why"] = json!("recorded by an earlier Backplane, which did not note the design rules: review once more") }
    said
}
/// Order.review.verdict: ok or issues, nothing else.
fn verdict(v: &str) -> &'static str { if v.trim() == "ok" { "ok" } else { "issues" } }
/// Order.review.rec.with: what record keeps.
pub fn review_rec(fp: &str, a: &Value, at: u64) -> Value { json!({"fingerprint":fp,"verdict":verdict(sv(a, "verdict")),"summary":sv(a, "summary").trim(),"issues":review_lines(&a["issues"]),"at":at}) }
fn review_read(cwd: &Path) -> Value { crate::plat::read_text(cwd.join(".backplane/review.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null) }
fn review_write(cwd: &Path, rec: &Value) -> std::io::Result<()> {
    let d = cwd.join(".backplane"); std::fs::create_dir_all(&d)?; let f = d.join("review.json");
    std::fs::write(&f, format!("{rec}\n"))?; std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644))
}
const CHANGED_SINCE: &str = "The design was saved while it was reviewed, so this record is not of the design as it is now: run the review and record it again.";
/// Od.review: checked or recorded in the thread's folder, off the hub's threads (a design can be large).
async fn review(cwd: &str, a: &Value) -> (bool, Value) {
    if cwd.is_empty() { return fail("this thread has no folder") }
    let (cwd, a, now) = (std::path::PathBuf::from(cwd), a.clone(), now_s());
    let r = tokio::task::spawn_blocking(move || {
        let fp = fingerprint(&cwd);
        if sv(&a, "action") != "record" {
            // by content alone: `rev` is made of file times, which a fresh checkout or a KiCad writing its window settings changes
            return (true, review_said(&fp, &review_read(&cwd)))
        }
        // under the fingerprint of what the run looked at: a save since then leaves the record stale
        let mut rec = review_rec(sv(&a, "fingerprint"), &a, now); let current = review_state(&fp, &rec) == "current";
        rec["rev"] = a["rev"].clone(); // the files its DRC and ERC were of
        // the BOM lines the parts service left open (said when the gate passes; whom that was said to stays while the design is the same)
        if a["parts"].is_object() { rec["parts"] = a["parts"].clone(); let old = review_read(&cwd); if old["fingerprint"] == rec["fingerprint"] && old["told"].is_array() { rec["told"] = old["told"].clone() } }
        match review_write(&cwd, &rec) { Ok(()) => { let mut out = json!({"recorded":true,"verdict":rec["verdict"]}); if !current { out["current"] = json!(false); out["note"] = json!(CHANGED_SINCE) } (true, out) }, Err(_) => fail("the review could not be written") }
    }).await;
    r.unwrap_or_else(|_| fail("the review could not be read"))
}

/// Order.review.record with the design review (review/): the recorded verdict and issues rest on Backplane's own run for the design as
/// it is now (run first, scope "order", when there is none): its must-changes lead the issues and make the verdict "issues" whatever the
/// agent says; the agent's own issues follow (eight at most in all); `.backplane/review.md` is the run's findings with the agent's notes.
pub fn merge_record(run: &Value, a: &Value) -> Value {
    // a DRC or ERC that did not run leads: no order passes on a check nobody made
    let not_run = review_lines(&run["not_run"]);
    let mut issues = not_run.clone(); issues.extend(crate::review::must_lines(run, ISSUES_KEPT - not_run.len()));
    for x in review_lines(&a["issues"]) { if issues.len() >= ISSUES_KEPT { break } if !issues.contains(&x) { issues.push(x) } }
    let verdict = if !not_run.is_empty() || run["verdict"] == "issues" || verdict(sv(a, "verdict")) == "issues" { "issues" } else { "ok" };
    let c = &run["counts"]; let own = sv(a, "summary").trim();
    let mut summary = format!("{}{}{} must change, {} should, {} notes (design review)", own, if own.is_empty() { "" } else { "; " }, c["error"], c["warning"], c["info"]);
    // a review never reads as clean on a DRC that can miss a short: the warning (or what the second opinion ran) in the verdict's words
    let drc = crate::review::drc_note(run); if !drc.is_empty() { summary = format!("{summary}; {drc}") }
    json!({"verdict": verdict, "summary": summary, "issues": issues})
}
async fn record(ag: &Arc<Agents>, cwd: &str, a: &Value) -> (bool, Value) {
    if cwd.is_empty() { return fail("this thread has no folder") }
    let root = std::path::PathBuf::from(cwd);
    let r2 = root.clone();
    // one kept with parts unanswered asks for those again, and for nothing else
    let kept = match tokio::task::spawn_blocking(move || crate::review::current(&r2)).await.ok().flatten() { Some(v) if v["parts"].is_object() => crate::review::parts_again(&ag.hub, &root, &v).await, v => v };
    let run = match kept { Some(v) => v, None => match crate::review::run(&ag.hub, &root, "order").await { Ok(v) => v, Err(e) => return fail(&format!("the design review could not run: {e}")) } };
    let merged = merge_record(&run, a);
    let (ok, mut out) = review(cwd, &json!({"action": "record", "fingerprint": run["fingerprint"], "rev": run["rev"], "parts": run["parts"], "verdict": merged["verdict"], "summary": merged["summary"], "issues": merged["issues"]})).await;
    if ok {
        let (r3, notes, run2) = (root.clone(), sv(a, "summary").to_string(), run.clone());
        let _ = tokio::task::spawn_blocking(move || std::fs::write(r3.join(".backplane/review.md"), crate::review::md(&run2, &notes))).await;
        out["design_review"] = json!({"counts": run["counts"], "verdict": run["verdict"], "must_change": merged["issues"]});
    }
    (ok, out)
}

/// Order.gate: 0 current and passed, 1 none or stale, 2 current with issues.
pub fn gate_kind(said: &Value) -> u8 { if sv(said, "state") != "current" { 1 } else if sv(said, "verdict") == "ok" { 0 } else { 2 } }
fn tidy(x: &str) -> String { let t = x.trim(); t.strip_suffix('.').unwrap_or(t).trim().to_string() }
/// Order.gate.points: the recorded issues, else the summary cut at its semicolons.
pub fn gate_points(summary: &str, issues: &Value) -> Vec<String> {
    let raw: Vec<&str> = issues.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let none = issues.as_array().map_or(true, Vec::is_empty);
    if none { summary.split(';').map(tidy).filter(|x| !x.is_empty()).collect() } else { raw.into_iter().map(tidy).filter(|x| !x.is_empty()).collect() }
}
/// Order.gate.md
pub fn gate_md(said: &Value) -> String {
    let list: String = gate_points(sv(said, "summary"), &said["issues"]).iter().map(|x| format!("- {x}\n")).collect();
    format!("**The manufacturing review found what to fix before ordering:**\n\n{list}\nDetails: `.backplane/review.md`")
}
const GATE_REVIEW_Q: &str = "This design hasn't been checked for manufacturing since it changed. A review finds what a fab would refuse or charge more for.";
const GATE_OLDER_Q: &str = "This design's last review was made by an earlier Backplane, which didn't note the design rules it checked against. Review it once more, so an order doesn't rest on rules that may have changed.";
const GATE_FIX_Q: &str = "Fix these before ordering, or order as it is?";
/// What the person is asked when there is no current review.
fn gate_ask(said: &Value) -> &'static str { if said["why"].is_string() { GATE_OLDER_Q } else { GATE_REVIEW_Q } }
/// Order.gate.said: what the agent hears (Backplane did the asking).
pub fn gate_said(kind: u8) -> &'static str {
    match kind {
        0 => "The manufacturing review is current and passed: go on with the order.",
        1 => "The design has no current manufacturing review: Backplane asked the person \"Review for manufacturing\" or \"Order without a review\". End your turn now; their answer comes as their next message.",
        _ => "The current review found issues: Backplane posted them in this thread and asked the person \"Fix them first\" or \"Order anyway\". Don't repeat them. End your turn now; their answer comes as their next message.",
    }
}
/// The passed review's line about parts not checked, the first time this thread's gate passes on it: which threads were told is kept with the
/// record, so a second look at the same design says nothing and a changed one is said anew.
async fn parts_told(cwd: &str, thread: &str) -> Option<String> {
    let (cwd, thread) = (std::path::PathBuf::from(cwd), thread.to_string());
    tokio::task::spawn_blocking(move || {
        let mut rec = review_read(&cwd); let line = crate::review::parts_line(&rec);
        let mut told: Vec<Value> = rec["told"].as_array().cloned().unwrap_or_default();
        if line.is_empty() || told.iter().any(|t| *t == json!(thread)) { return None }
        told.push(json!(thread)); rec["told"] = json!(told); review_write(&cwd, &rec).ok()?; Some(line)
    }).await.ok().flatten()
}
/// Od.gate.go then Hub.order.gate: the gate is the hub's: it tells the person where the review stands and asks, so an agent cannot skip it.
async fn gate(ag: &Arc<Agents>, thread: &str, cwd: &str) -> (bool, Value) {
    let (ok, said) = review(cwd, &json!({"action":"check"})).await;
    if !ok { return (ok, said) }
    let kind = gate_kind(&said);
    match kind {
        0 => if let Some(line) = parts_told(cwd, thread).await {
            ag.commit_events(vec![json!({"$":"ActivityLogged","thread":thread,"act":hub_id("a", now_s(), ag.seq_n()),"tone":"warn","kind":"order","summary":line,"at":now_s()})]).await
        },
        1 => open_ask(ag, thread, "order_ask", gate_ask(&said), "Review for manufacturing\nOrder without a review", vec![]).await,
        _ => { let now = now_s(); let post = json!({"$":"MessagePosted","thread":thread,"msg":format!("gate:{}", hub_id("q", now, ag.seq_n())),"role":"assistant","text":gate_md(&said),"at":now});
            open_ask(ag, thread, "order_ask", GATE_FIX_Q, "Fix them first\nOrder anyway", vec![post]).await }
    }
    (true, json!(gate_said(kind)))
}

/// A quote id as a file name: the server's word is not trusted to stay inside `<home>/orders`.
pub fn id_ok(id: &str) -> bool { id.starts_with("q_") && id.len() <= 80 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') }
/// Od.pay
fn pay_of(server: &str, qid: &str, token: &str) -> String { format!("{server}/q/{qid}?t={token}") }
#[derive(Clone)]
struct Rec { ledger: Value, id: String, token: String, thread: String, server: String, boards: bool, fingerprint: String, /* the question whose Send made it; empty in an older record */ ask: String }
/// Allowed `options` keys per `fab-spec` kind (matching `deploy/skills/fab-spec/SKILL.md`).
/// Returns `None` for an unrecognized kind so callers do not false-positive on future kinds.
pub fn allowed_fab_options(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "pcb" => &["layers", "thickness_mm", "color", "finish", "copper_oz", "castellated", "gold_fingers", "panelized", "via_fill", "impedance", "impedance_tolerance_pct", "stackup"],
        "flex" => &["layers", "thickness_mm", "coverlay", "stiffener", "emi_shield", "gold_uin", "gold_fingers"],
        "hdi" => &["layers", "thickness_mm", "steps", "laminate", "color", "finish", "via_fill", "castellated", "gold_fingers", "edge_plating"],
        "aluminum" => &["thickness_mm", "color", "finish"],
        "copper_core" => &["thickness_mm", "color"],
        "rogers" => &["thickness_mm", "color", "finish", "gold_uin", "via_fill"],
        "ptfe" => &["thickness_mm", "laminate", "finish", "gold_uin", "via_fill"],
        "3dp" => &["process", "material", "color"],
        "cnc" => &["material", "finish", "tolerance"],
        "sheetmetal" => &["material", "thickness_mm", "finish"],
        _ => return None,
    })
}

/// Option keys present in `options` that the order server will reject for `kind` (sorted).
pub fn unknown_fab_options(kind: &str, options: &Value) -> Vec<String> {
    let Some(allowed) = allowed_fab_options(kind) else { return vec![] };
    let Some(obj) = options.as_object() else { return vec![] };
    let mut bad: Vec<String> = obj.keys().filter(|k| !allowed.contains(&k.as_str())).cloned().collect();
    bad.sort();
    bad
}

/// Rigid-board options the order server learned after the others (#2147). One that does not know them yet refuses the whole order, and only once the
/// person has approved the files: so they are ordered only while the server's own list has them (`offered`).
const LATER_PCB: &[&str] = &["via_fill", "impedance", "impedance_tolerance_pct", "stackup"];
/// Which of those a part asks for. Nearly always none, and the server is then not asked.
pub fn later_options(kind: &str, options: &Value) -> Vec<&'static str> {
    if kind != "pcb" { return vec![] }
    LATER_PCB.iter().copied().filter(|k| !options[*k].is_null()).collect()
}
/// The option keys of a rigid board the order server takes now, from its public list (`GET /v1/catalog`). Nothing of the order is sent. Blocking.
pub fn offered(home: &Path, server: &str) -> Result<Vec<String>, String> {
    if crate::settings::fab::server_host(server).is_none() { return Err("there is no order server to ask".into()) }
    let (code, body) = crate::settings::fab::curl(home, &format!("{server}/v1/catalog"), &["Accept: application/json".into(), crate::settings::fab::version_header()], None);
    let got = crate::settings::fab::est_got(&code, &body);
    if let Some(e) = got["error"].as_str() { return Err(e.to_string()) }
    let list = got["kinds"]["pcb"]["options"].as_array().ok_or("its list of options could not be read")?;
    Ok(list.iter().filter_map(|o| o["key"].as_str().map(str::to_string)).collect())
}
/// What of the manifest's parts the order server does not take yet, as problems. Blocking.
fn not_offered(home: &Path, server: &str, m: &Value) -> Vec<String> {
    let asks: Vec<(&str, Vec<&str>)> = m["parts"].as_array().into_iter().flatten().map(|p| (sv(p, "name"), later_options(sv(p, "kind"), &p["options"]))).filter(|(_, k)| !k.is_empty()).collect();
    if asks.is_empty() { return vec![] }
    match offered(home, server) {
        Err(why) => vec![format!("the order server could not be asked whether it takes {} ({why}): nothing was sent. Try again later", asks[0].1.join(", "))],
        Ok(has) => asks.into_iter().filter_map(|(name, keys)| {
            let no: Vec<&str> = keys.into_iter().filter(|k| !has.iter().any(|h| h == k)).collect();
            (!no.is_empty()).then(|| format!("{name}: the order server does not take {} yet, so nothing was sent. Keep the requirement and contact the fab directly", no.join(", ")))
        }).collect(),
    }
}

/// Whether the order server takes a file of this name. It is the server's own list, kept the same here so the answer comes before the person is asked
/// to send: a Gerber or drill file by its extension (`.gbr`, `.gbrjob`, `.drl`, `.xln`, `.exc`, `.txt`, `.nc`, `.cnc`, and `.g` with one to three
/// letters or digits after it: `.gtl`, `.g2`, `.gm1`, `.gko`, `.gta`, `.gd1`...), or one of `.zip`, `.csv`, `.step`, `.stp`, `.dxf`, `.json`, `.md`.
/// A file the server takes must never be refused here (the order could not be made at all), and one it refuses should be (it would fail after Send).
pub fn is_accepted_order_file(path: &str) -> bool {
    // the extension as the server reads it: of the last path component, and none for a dot file (".gbr" is a name, not an extension)
    let name = path.rsplit('/').next().unwrap_or("");
    let ext = match name.rfind('.') { Some(i) if i > 0 => name[i + 1..].to_ascii_lowercase(), _ => return false };
    if matches!(ext.as_str(), "gbr" | "gbrjob" | "drl" | "xln" | "exc" | "txt" | "nc" | "cnc" | "zip" | "csv" | "step" | "stp" | "dxf" | "json" | "md") { return true }
    ext.strip_prefix('g').is_some_and(|r| (1..=3).contains(&r.len()) && r.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn norm_csv_col(hdr: &[String], names: &[&str]) -> Option<usize> {
    hdr.iter().position(|h| {
        let norm: String = h.trim().to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        names.iter().any(|n| norm == *n)
    })
}
fn is_dnp_cell(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "yes" | "true" | "dnp" | "dnf" | "do not populate" | "not fitted")
}
/// Pre-upload sanity checks on an assembled board's `bom.csv`:
/// - rejects malformed CSV (e.g. unclosed quotes) and invalid non-integer `Quantity` cells
/// - flags duplicate LCSC part numbers split across multiple rows (ungrouped BOMs cause fabs to auto-uncheck rows)
/// - flags BOM rows whose `Quantity` disagrees with the number of designators on that row
/// (BOM vs CPL designator mismatches and DNP marks are checked against the KiCad design in `order_placed.rs`.)
pub fn validate_assembly_bom(part_name: &str, bom_csv: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(bom_rows) = super::order_view::csv_rows(bom_csv) else {
        problems.push(format!("{part_name}: bom.csv is malformed (unclosed quote)."));
        return problems;
    };
    let Some((bom_hdr, bom_data)) = bom_rows.split_first() else { return problems };
    let Some(bom_ref_col) = super::order_view::csv_col(bom_hdr, &super::order_view::REF_COLS) else { return problems };
    let qty_col = norm_csv_col(bom_hdr, &["quantity", "qty"]);
    let lcsc_col = norm_csv_col(bom_hdr, &["lcsc", "lcscpart", "lcscpartnumber", "lcscnumber", "jlcpcbpart"]);
    let dnp_col = norm_csv_col(bom_hdr, &["dnp", "dnf", "donotpopulate", "notfitted"]);

    let mut lcsc_rows: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut qty_bad = Vec::new();
    for (idx, row) in bom_data.iter().enumerate() {
        if dnp_col.and_then(|c| row.get(c)).is_some_and(|v| is_dnp_cell(v)) { continue }
        let refs = super::order_view::csv_refs(row.get(bom_ref_col).map(String::as_str).unwrap_or(""));
        if refs.is_empty() { continue }
        if let Some(q_str) = qty_col.and_then(|c| row.get(c)).map(String::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            match q_str.parse::<usize>() {
                Ok(q) if q == refs.len() => {}
                Ok(q) => qty_bad.push(format!("row {} ({}: qty {} != {} designators)", idx + 2, refs[0], q, refs.len())),
                Err(_) => qty_bad.push(format!("row {} ({}: invalid qty {:?})", idx + 2, refs[0], q_str)),
            }
        }
        if let Some(code) = lcsc_col.and_then(|c| row.get(c)).map(|s| s.trim().to_ascii_uppercase()).filter(|s| s.starts_with('C') && s.len() > 1 && s[1..].chars().all(|c| c.is_ascii_digit())) {
            *lcsc_rows.entry(code).or_insert(0) += 1;
        }
    }
    let dup_lcsc: Vec<String> = lcsc_rows.into_iter().filter(|(_, n)| *n > 1).map(|(c, n)| format!("{c} ({n} rows)")).collect();
    if !dup_lcsc.is_empty() {
        let shown: Vec<&str> = dup_lcsc.iter().take(5).map(String::as_str).collect();
        let more = if dup_lcsc.len() > 5 { format!(" and {} more", dup_lcsc.len() - 5) } else { String::new() };
        problems.push(format!("{part_name}: ungrouped BOM — {} LCSC part(s) appear on multiple rows ({}{more}); group to one row per unique part before quoting.", dup_lcsc.len(), shown.join(", ")));
    }
    if !qty_bad.is_empty() {
        let shown: Vec<&str> = qty_bad.iter().take(5).map(String::as_str).collect();
        problems.push(format!("{part_name}: BOM quantity mismatch on {}", shown.join(", ")));
    }
    problems
}
/// Run `validate_manifest` plus assembled-board BOM grouping/quantity checks on files present inside `abs`.
pub fn validate_manifest_files(abs: &Path, m: &Value, files: &[String]) -> Vec<String> {
    let mut problems = validate_manifest(m, files);
    let is_assembled = |v: &Value| match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) > 0.0,
        Value::String(s) => !matches!(s.trim(), "" | "0"),
        _ => false,
    };
    for p in m["parts"].as_array().into_iter().flatten() {
        if !is_assembled(&p["assemble"]) { continue }
        let bom_rel = p["files"]["bom"].as_str().unwrap_or("");
        if bom_rel.is_empty() || !safe(bom_rel) { continue }
        let name = p["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("Board");
        match crate::plat::read_text(abs.join(bom_rel)) {
            Ok(bom_csv) => problems.extend(validate_assembly_bom(name, &bom_csv)),
            Err(e) => problems.push(format!("{name}: could not read {bom_rel}: {e}")),
        }
    }
    problems
}

/// Fail-early client validation of `manifest.json` before asking the person to send files:
/// rejects unsupported `parts[*].options` keys and unaccepted file extensions (e.g. `.xlsx`).
pub fn validate_manifest(m: &Value, files: &[String]) -> Vec<String> {
    let mut problems = vec![];
    for p in m["parts"].as_array().into_iter().flatten() {
        let kind = sv(p, "kind");
        let bad = unknown_fab_options(kind, &p["options"]);
        if !bad.is_empty() {
            let allowed = allowed_fab_options(kind).unwrap_or(&[]).join(", ");
            let list = bad.iter().map(|k| format!("unknown option for {kind}: {k}")).collect::<Vec<_>>().join("; ");
            problems.push(format!("{list} (allowed for {kind}: {allowed})."));
        }
    }
    for f in files {
        if !is_accepted_order_file(f) {
            problems.push(format!("file type not accepted: {f} (a quote takes Gerber and drill files, .zip, .csv, .step, .stp, .dxf, .json and .md)"));
        }
    }
    problems
}
/// Whether a manifest's parts hold a board.
pub fn has_board(m: &Value) -> bool { m["parts"].as_array().into_iter().flatten().any(|p| BOARD_KINDS.contains(&p["kind"].as_str().unwrap_or(""))) }
/// Usage: an order counts once, the first time it is seen paid or past it (a pilot's test payment is "pilot", never counted), and only with a board.
pub fn counts_order(last: &str, st: &str, boards: bool) -> bool { let o = |x: &str| matches!(x, "paid" | "placed" | "shipped" | "delivered"); boards && o(st) && !o(last) }
/// Od.keep: the record a quote leaves, the token's one home: 0600 in a 0700 folder.
fn keep(home: &Path, r: &Rec, status: &str) -> std::io::Result<()> {
    let d = home.join("orders"); std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&d)?; std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700))?;
    let (f, tmp) = (d.join(format!("{}.json", r.id)), d.join(format!(".{}.tmp", r.id)));
    let _ = std::fs::remove_file(&tmp);
    let mut body = json!({"id":r.id,"token":r.token,"thread":r.thread,"server":r.server,"status":status,"boards":r.boards});
    if !r.ledger.is_null() { body["ledger"] = r.ledger.clone(); }
    if !r.fingerprint.is_empty() { body["fingerprint"] = json!(r.fingerprint); }
    if !r.ask.is_empty() { body["ask"] = json!(r.ask); }
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(body.to_string().as_bytes())?;
    crate::plat::fs::rename(&tmp, &f)?; if r.ledger.is_null() { PAY.write().unwrap().insert(r.id.clone(), pay_of(&r.server, &r.id, &r.token)); } Ok(())
}
fn rec_of(j: &Value) -> Option<(Rec, String)> { let (id, token) = (sv(j, "id"), sv(j, "token")); if !id_ok(id) || token.is_empty() { return None } Some((Rec { ledger: j["ledger"].clone(), id: id.into(), token: token.into(), thread: sv(j, "thread").into(), server: sv(j, "server").into(), boards: j["boards"].as_bool().unwrap_or(false), fingerprint: sv(j, "fingerprint").into(), ask: sv(j, "ask").into() }, sv(j, "status").to_string())) }
// A watcher keeps its own copy of a receipt. Coordinate it with both cancel
// paths and checkout so a late poll cannot overwrite a durable cancellation.
pub(crate) async fn order_guard(home: &Path, thread: &str) -> tokio::sync::OwnedMutexGuard<()> {
    use std::sync::{LazyLock, Mutex, Weak};
    type Locks = std::collections::HashMap<(PathBuf, String), Weak<tokio::sync::Mutex<()>>>;
    static LOCKS: LazyLock<Mutex<Locks>> = LazyLock::new(Default::default);
    let lock = {
        let mut locks = LOCKS.lock().unwrap();
        locks.retain(|_, v| v.strong_count() > 0);
        let slot = locks.entry((home.to_owned(), thread.to_owned())).or_default();
        slot.upgrade().unwrap_or_else(|| {
            let m = Arc::new(tokio::sync::Mutex::new(()));
            *slot = Arc::downgrade(&m);
            m
        })
    };
    lock.lock_owned().await
}

fn receipt(home: &Path, thread: &str, id: &str) -> Option<(Rec, String)> {
    if !id_ok(id) { return None }
    let bytes = std::fs::read(home.join("orders").join(format!("{id}.json"))).ok()?;
    rec_of(&serde_json::from_slice(&bytes).ok()?).filter(|(r, _)| r.thread == thread && r.id == id)
}

fn cancel_state(st: &str) -> bool {
    matches!(st, "cancelling" | "cancelled" | "cancel_refused")
}

const CANCEL_SAVE: &str = "Could not save the cancellation. Check the order and try again.";
const CANCEL_PENDING: &str = "Cancellation pending. Backplane will retry when the original Enterprise account is connected.";
const CANCEL_REFUSED: &str = "Enterprise did not cancel this order. Check the order and payment status before trying again.";

fn queue_cancel(home: &Path, r: &mut Rec) -> Result<(), &'static str> {
    crate::enterprise::buy_it::enqueue(&mut r.ledger, &r.id, &Value::Null, "cancelled");
    if !r.ledger["pending"].as_array().and_then(|p| p.last()).is_some_and(|v| v["status"] == "cancelled") {
        return Err(CANCEL_SAVE);
    }
    keep(home, r, "cancelling").map_err(|_| CANCEL_SAVE)?;
    PAY.write().unwrap().remove(&r.id);
    Ok(())
}

async fn flush_cancel(home: &Path, r: &mut Rec) -> Result<&'static str, &'static str> {
    use crate::enterprise::buy_it;
    let st = match buy_it::flush(home, &mut r.ledger).await {
        Ok(_) => "cancelled",
        Err(buy_it::OFFLINE | buy_it::SIGN_IN) => "cancelling",
        Err(why) => {
            // This cancellation was explicitly refused. Do not replay it
            // ahead of a later payment or tracking update.
            if let Some(queue) = r.ledger["pending"].as_array_mut() {
                queue.retain(|step| step["status"] != "cancelled");
            }
            r.ledger["error"] = json!(why);
            "cancel_refused"
        }
    };
    keep(home, r, st).map_err(|_| CANCEL_SAVE)?;
    Ok(st)
}

// Publish only for the original card. A later quote in the same thread wins.
async fn show_cancel(hub: &crate::hub::Hub, r: &Rec, st: &str) -> Result<(), &'static str> {
    let thread = &r.thread;
    let key = format!("order.quote.{thread}");
    let mut card: Value = serde_json::from_str(&hub.setting(&key).await.unwrap_or_default()).unwrap_or_default();
    if card["id"] != r.id { return Ok(()) }
    let now = now_s();
    let set = |key: String, value: &str| json!({"$":"SettingSet","key":key,"value":value,"at":now});
    let mut events = Vec::new();
    let message = if st == "cancelled" {
        let src = hub.setting(&format!("buy.{thread}")).await.unwrap_or_default();
        let last = format!("buy.last.{src}");
        if !src.is_empty() && hub.setting(&last).await.as_deref() == Some(thread.as_str()) {
            events.push(set(last, ""));
        }
        events.push(set(format!("buy.{thread}"), ""));
        events.push(set(format!("order.wait.{thread}"), ""));
        events.push(set(key, ""));
        "Order cancelled".to_string()
    } else {
        if card["state"] == st { return Ok(()) }
        card["state"] = json!(st);
        card["payable"] = json!(false);
        events.push(set(key, &card.to_string()));
        if st == "cancelling" { CANCEL_PENDING.into() }
        else { format!("{CANCEL_REFUSED} {}", sv(&r.ledger, "error")) }
    };
    events.push(json!({"$":"ActivityLogged","thread":thread,"act":format!("cancel-{}-{st}-{now}",r.id),
        "tone":if st == "cancel_refused" {"warn"} else {"info"},"kind":"order","summary":message,"at":now}));
    hub.commit_many(&events).await.map_err(|_| CANCEL_SAVE)?;
    Ok(())
}

// This queue must run even when a buy thread has been closed or its watcher
// has stopped. A weak reference lets the hub shut down while offline.
fn retry_cancel(hub: &Arc<crate::hub::Hub>, thread: String, id: String) {
    let weak = Arc::downgrade(hub);
    tokio::spawn(async move {
        let mut delay = 3;
        loop {
            tokio::time::sleep(pace(Duration::from_secs(delay))).await;
            delay = (delay * 2).min(60);
            let Some(hub) = weak.upgrade() else { return };
            let home = &hub.cfg.home;
            let _guard = order_guard(home, &thread).await;
            let Some((mut r, st)) = receipt(home, &thread, &id) else { return };
            if st != "cancelling" { return }
            if let Ok(result) = flush_cancel(home, &mut r).await {
                if result != "cancelling" {
                    let _ = show_cancel(&hub, &r, result).await;
                    return
                }
            }
        }
    });
}

/// Called under order_guard before the RPC or tool clears the buy thread.
/// True leaves the card visible while a durable cancellation awaits a reply.
pub(crate) async fn cancel_receipt(hub: &Arc<crate::hub::Hub>, thread: &str, raw: &str) -> Result<bool, &'static str> {
    let card: Value = serde_json::from_str(raw).unwrap_or_default();
    let id = sv(&card, "id");
    if id.is_empty() || is_terminal_state(sv(&card, "state")) { return Ok(false) }
    let home = &hub.cfg.home;
    let (mut r, st) = receipt(home, thread, id).ok_or("Cannot verify this quote. Check Orders before cancelling.")?;
    if r.ledger.is_null() { return Ok(false) }
    if !can_cancel_state(&st) || !can_cancel_state(sv(&card, "state")) { return Err(CANCEL_REFUSED) }
    if st == "cancelled" { return Ok(false) }
    if st == "cancelling" { return Ok(true) }
    if !r.ledger["terms"].is_object() { return Ok(false) }
    queue_cancel(home, &mut r)?;
    let result = flush_cancel(home, &mut r).await?;
    if result == "cancelled" { return Ok(false) }
    if result == "cancelling" { retry_cancel(hub, thread.to_owned(), r.id.clone()); }
    show_cancel(hub, &r, result).await?;
    if result == "cancel_refused" { return Err(CANCEL_REFUSED) }
    Ok(true)
}

/// Every record, newest first (200 at most, as `Od.resume` read).
fn records(home: &Path) -> Vec<(Rec, String)> {
    let mut fs: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(home.join("orders")).map(|r| r.flatten().filter(|e| { let n = e.file_name().to_string_lossy().to_string(); n.starts_with("q_") && n.ends_with(".json") })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect()).unwrap_or_default();
    fs.sort_by(|a, b| b.0.cmp(&a.0)); fs.truncate(200);
    fs.into_iter().filter_map(|(_, p)| rec_of(&serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()?)).collect()
}

// ---- asking to send ----

/// Od.safe: a path from the order's folder that stays inside it, plain characters only (no `"`, `\`, `;`: they end up in curl's config).
pub fn safe(p: &str) -> bool { !p.is_empty() && !crate::plat::fs::is_abs(p) && !p.contains("..") && p.chars().all(|c| c as u32 >= 32 && !matches!(c, '"' | '\\' | ';' | '\u{7f}')) }
/// A link anywhere on the way: a link named like a design file could carry any file of the person's out, under a name they would approve.
pub(super) fn linked(cwd: &Path, dir: &str) -> bool {
    fn below(d: &Path) -> bool { std::fs::read_dir(d).map_or(false, |r| r.flatten().any(|e| e.file_type().map_or(true, |t| t.is_symlink() || (t.is_dir() && below(&e.path()))))) }
    let mut p = cwd.to_path_buf();
    for c in dir.split('/').filter(|c| !c.is_empty() && *c != ".") { p.push(c); if std::fs::symlink_metadata(&p).map_or(true, |m| m.file_type().is_symlink()) { return true } }
    below(&p)
}
fn sha(b: &[u8]) -> String { hex::encode(Sha256::digest(b)) }
/// Order.ask.detail: what the person approves before anything is sent: how many files, from where, to where they ship, and each file (the first 40).
/// `says`: what the person should know of this package first, a line each.
pub fn ask_detail(dir: &str, m: &Value, ps: &[String], server: &str, says: &[String]) -> String {
    let parts: Vec<String> = m["parts"].as_array().into_iter().flatten().map(|p| {
        let qty = match &p["qty"] { Value::Null => "1".to_string(), Value::String(s) => s.clone(), v => v.to_string() };
        let name = p["name"].as_str().unwrap_or("?"); let asm = match &p["assemble"] { Value::Null => String::new(), Value::String(s) => s.clone(), v => v.to_string() };
        if asm.is_empty() || asm == "0" { format!("{name} ×{qty}") } else { format!("{name} ×{qty} ({asm} assembled)") } }).collect();
    let n = ps.len(); let mut list: String = ps.iter().take(40).map(|p| format!("\n{p}")).collect(); if n > 40 { list.push_str("\n…") }
    let to = match (m["ship_to"].as_str().unwrap_or("?"), m["ship_region"].as_str().map(str::trim).filter(|r| !r.is_empty())) { (c, Some(r)) => format!("{c} ({r})"), (c, None) => c.to_string() };
    let says: String = says.iter().map(|l| format!("\n{l}\n")).collect();
    format!("Send {n} {} from {dir} to Backplane's quote service ({})? They are kept only to make what you order.\nShips to {to} · {}\n{says}{list}", if n == 1 { "file" } else { "files" }, crate::settings::fab::server_label(server), parts.join(", "))
}
/// The manifest's files (`"files": {path: sha256}`), when the folder may be sent.
fn sendable(cwd: &Path, dir: &str) -> Option<(Value, Vec<String>, String)> {
    let abs = cwd.join(dir); let bytes = crate::plat::read_file(abs.join("manifest.json")).ok()?; let m: Value = serde_json::from_slice(&bytes).ok()?;
    let ps: Vec<String> = m["files"].as_object()?.keys().cloned().collect();
    (safe(dir) && !ps.is_empty() && ps.iter().all(|p| safe(p) && abs.join(p).is_file()) && !linked(cwd, dir)).then(|| (m, ps, sha(&bytes)))
}
/// Order.finish: every board of the manifest says its finish before the person is asked: the one the agent wrote (the person's or the fab
/// file's choice) stays; else KiCad's, from the job file exported with its gerbers (or, for a one-board order, the project's board stackup);
/// else lead-free HASL. The order server's own default was leaded HASL, and a board whose KiCad said no finish went out with it.
/// The manifest is rewritten only when a finish was added; the person approves (and the server gets) the manifest as it is then.
pub fn fill_finish(cwd: &Path, dir: &str) {
    let abs = cwd.join(dir); let f = abs.join("manifest.json");
    if !safe(dir) || std::fs::symlink_metadata(&f).map_or(true, |m| !m.is_file()) { return }
    let Some(mut m) = std::fs::read(&f).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return };
    let boards = m["parts"].as_array().into_iter().flatten().filter(|p| crate::fab::finish::takes(p["kind"].as_str().unwrap_or(""))).count();
    let project = || { let pcb = crate::files::kicad::project::read(&crate::files::kicad::canonical::design_root(&cwd.to_string_lossy())).pcb; (!pcb.is_empty()).then(|| crate::fab::finish::of_pcb(Path::new(&pcb))).flatten() };
    let mut changed = false;
    for p in m["parts"].as_array_mut().into_iter().flatten() {
        let kind = p["kind"].as_str().unwrap_or("").to_string(); if !crate::fab::finish::takes(&kind) { continue }
        let gerbers = p["files"]["gerbers"].as_str().filter(|g| safe(g)).map(|g| abs.join(g));
        let kicad = gerbers.and_then(|g| crate::fab::finish::of_gerbers(&g)).or_else(|| if boards == 1 { project() } else { None });
        if let Some(o) = crate::fab::finish::fill(&kind, &p["options"], kicad) { p["options"] = o; changed = true }
    }
    if changed { if let Ok(t) = serde_json::to_string_pretty(&m) { let tmp = abs.join(".manifest.json.tmp"); if std::fs::write(&tmp, t + "\n").is_ok() { let _ = crate::plat::fs::rename(&tmp, &f); } } }
}
/// The boards' specs for the card (Order.specs) from the manifest that was sent, each assembled board's sides from its positions file.
pub fn specs(abs: &Path, m: &Value) -> Value {
    specs_of(m, &|p: &Value| p["files"]["positions"].as_str().filter(|x| safe(x)).and_then(|x| crate::plat::read_text(abs.join(x)).ok()).map_or(String::new(), |t| sides_in_csv(&t).to_string()))
}
/// What the person is deciding on: the folder, the files as listed, the manifest they saw, each file's hash (`sums`, None from an earlier
/// Backplane), and the design fingerprint when quoted.
pub struct Asked { account: Value, thread: String, cwd: PathBuf, dir: String, files: Vec<String>, manifest: String, sums: Option<Sums>, server: String, fingerprint: String }
/// Od.asked: the approval is kept on disk too (`<home>/orders/ask-<id>.json`, 0600), so a hub restarted (or updated) while the person looks at the files
/// keeps the card and its Send still sends exactly what they saw. Nothing secret is in it: the folder, the file names, the hashes of the manifest and the files, the server.
fn asked_path(home: &Path, ask: &str) -> Option<PathBuf> { (ask.len() <= 80 && !ask.is_empty() && ask.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| home.join("orders").join(format!("ask-{ask}.json"))) }
fn asked_keep(home: &Path, ask: &str, q: &Asked) -> std::io::Result<()> {
    let Some(f) = asked_path(home, ask) else { return Ok(()) }; let d = home.join("orders"); std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&d)?;
    let mut body = json!({"account":q.account,"thread":q.thread,"cwd":q.cwd.to_string_lossy(),"dir":q.dir,"files":q.files,"manifest":q.manifest,"server":q.server});
    if let Some(s) = &q.sums { body["sums"] = json!(s); }
    if !q.fingerprint.is_empty() { body["fingerprint"] = json!(q.fingerprint); }
    let j = body.to_string();
    let tmp = d.join(format!(".ask-{ask}.tmp")); let _ = std::fs::remove_file(&tmp);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(j.as_bytes())?; crate::plat::fs::rename(&tmp, &f)
}
fn asked_read(home: &Path, ask: &str) -> Option<Asked> {
    let j: Value = serde_json::from_str(&std::fs::read_to_string(asked_path(home, ask)?).ok()?).ok()?;
    let files: Vec<String> = j["files"].as_array()?.iter().filter_map(Value::as_str).map(str::to_string).collect();
    let sums = serde_json::from_value::<Sums>(j["sums"].clone()).ok().filter(|s| s.len() == files.len() && files.iter().all(|f| s.contains_key(f)));
    Some(Asked { account: j["account"].clone(), thread: sv(&j, "thread").into(), cwd: PathBuf::from(sv(&j, "cwd")), dir: sv(&j, "dir").into(), files, manifest: sv(&j, "manifest").into(), sums, server: sv(&j, "server").into(), fingerprint: sv(&j, "fingerprint").into() })
}
/// Where the record of a Send is while it runs: `ask-<id>.json` moves there when the person presses Send and is removed when they were told what
/// came of it. What a stopped hub left there it tells at its next start (`cut_off`).
fn sending_path(home: &Path, ask: &str) -> Option<PathBuf> { asked_path(home, ask).map(|p| p.with_file_name(format!("send-{ask}.json"))) }
/// The files are about to go out: from here on a stopped hub does not know whether they arrived.
fn sending(home: &Path, ask: &str, q: &Asked) -> std::io::Result<()> {
    let Some(f) = sending_path(home, ask) else { return Ok(()) }; let d = home.join("orders"); std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&d)?;
    let tmp = d.join(format!(".send-{ask}.tmp")); let _ = std::fs::remove_file(&tmp);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(json!({"thread":q.thread,"uploading":true}).to_string().as_bytes())?; crate::plat::fs::rename(&tmp, &f)
}
fn sent_off(home: &Path, ask: &str) { if let Some(f) = sending_path(home, ask) { let _ = std::fs::remove_file(f); } }
/// The question's record, for one answer only. Outer None: another answer took it (a second tap, another app). Inner None: there is no record.
pub fn claim(ag: &Agents, ask: &str, answer: &str) -> Option<Option<Asked>> {
    let home = &ag.hub.cfg.home; let mut all = ag.order_asks.lock().unwrap(); // held over the file too: two answers at once must not find one record each
    let mem = match all.insert(ask.to_string(), None) { Some(None) => return None, Some(q) => q, None => None };
    let disk = asked_read(home, ask);
    if let Some(f) = asked_path(home, ask).filter(|_| answer == "accept") { // (any other answer's file goes once that answer is kept, `answered`)
        if !sending_path(home, ask).is_some_and(|to| crate::plat::fs::rename(&f, &to).is_ok()) { let _ = std::fs::remove_file(&f); }
    }
    Some(mem.or(disk))
}
/// The answer that took the record (`claim`) could not be kept: its card stays open, so the record is there again for the next one.
pub fn unclaim(ag: &Agents, ask: &str, got: Option<Asked>) {
    let home = &ag.hub.cfg.home; let mut all = ag.order_asks.lock().unwrap();
    if let (Some(from), Some(to)) = (sending_path(home, ask), asked_path(home, ask)) { if from.exists() { let _ = crate::plat::fs::rename(&from, &to); } }
    match got { Some(q) => { all.insert(ask.to_string(), Some(q)); } None => { all.remove(ask); } }
}
fn asked_off(home: &Path, ask: &str) { if let Some(f) = asked_path(home, ask) { let _ = std::fs::remove_file(f); } }
/// The question went without an answer (its order was cancelled, its agent retired): nothing of it is kept.
pub fn dropped(ag: &Agents, ask: &str) { let _ = claim(ag, ask, ""); asked_off(&ag.hub.cfg.home, ask); }
/// At the hub's start: a Send that an earlier run did not finish. Its card is closed, so the person is told; one whose card is still open was
/// stopped before the answer was kept, and can be pressed again.
async fn cut_off(ag: &Arc<Agents>) {
    let home = ag.hub.cfg.home.clone(); let open: Vec<String> = ag.world().await.asks.keys().cloned().collect();
    for e in std::fs::read_dir(home.join("orders")).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned(); let Some(ask) = n.strip_prefix("send-").and_then(|n| n.strip_suffix(".json")) else { continue };
        if ag.order_asks.lock().unwrap().contains_key(ask) { continue } // this run's own
        let j: Value = std::fs::read(e.path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null); let th = sv(&j, "thread");
        // (stopped just after the server's answer: the quote of this very Send is on record and followed, `resume`; another of the thread says nothing)
        if j["uploading"] == true && records(&home).iter().any(|(r, _)| r.ask == ask) {}
        else if j["uploading"] == true { tell(ag, th, NOTE_UNCLEAR, UNCLEAR).await }
        else if open.iter().any(|o| o == ask) { if let Some(f) = asked_path(&home, ask) { let _ = crate::plat::fs::rename(&e.path(), &f); } continue }
        else if !th.is_empty() { tell(ag, th, NOTE_STOPPED, &format!("The person pressed Send, but Backplane was stopped before the files went out, so nothing was sent.{ASK_AGAIN}")).await }
        let _ = std::fs::remove_file(e.path());
    }
}
/// Rec.asks: an order's approval stays open across a restart, as its questions do (its Send is kept on disk).
pub fn survives_restart(tool: &str) -> bool { tool.starts_with("order_ask") || tool == "order_quote" }
/// Od.quote: reads the manifest, refuses what must not go, and asks. It never waits on the person (an MCP call held open dies), and nothing leaves here.
async fn quote(ag: &Arc<Agents>, thread: &str, cwd: &str, a: &Value) -> (bool, Value) {
    if crate::copy::on() { return fail(COPY_SENDS_NOTHING) }
    let dir = sv(a, "dir").trim().to_string(); let root = PathBuf::from(cwd);
    let (d2, r2) = (dir.clone(), root.clone());
    let design = PathBuf::from(crate::files::kicad::canonical::design_root(cwd)); let d3 = design.clone();
    let got = tokio::task::spawn_blocking(move || {
        sendable(&r2, &d2)?; fill_finish(&r2, &d2);
        let (m, ps, h) = sendable(&r2, &d2)?;
        // noted before anything else looks at the files: what is checked and shown from here on is what these hashes say, or it is not sent
        let sums = super::order_files::sums(&r2.join(&d2), &m, &ps);
        let fp = if d3.is_dir() { let fp = design_print(&d3); seed_fingerprint(&d3, &fp); fp } else { String::new() };
        Some((m, ps, h, sums, fp))
    }).await.ok().flatten();
    let Some((m, files, manifest, sums, fp)) = got else { return fail(&format!("no manifest.json with files to send in {dir} (paths must stay inside the folder, plain characters only, and the folder must hold plain files, no links)")) };
    let mut problems = validate_manifest_files(&root.join(&dir), &m, &files);
    let sums = sums.map_err(|e| problems.push(e)).ok();
    if !problems.is_empty() { return fail(&problems.join(" | ")) }
    let server = crate::settings::fab::server_of(&ag.hub.setting("order.server").await.unwrap_or_default());
    if server.is_empty() { return fail("the order server setting is not a usable address (https, or http to this machine only): nothing was sent") }
    let (d2, o2, m2) = (design.clone(), root.join(&dir), m.clone());
    let wrong = tokio::task::spawn_blocking(move || super::order_package::numbers(&d2, &o2, &m2)).await.unwrap_or_default();
    if !wrong.is_empty() { return fail(&format!("{}. Nobody was asked and nothing was sent. Correct manifest.json and call order_quote again", wrong.join(" | "))) }
    let (h2, s2, m2) = (ag.hub.cfg.home.clone(), server.clone(), m.clone());
    let lacks = tokio::task::spawn_blocking(move || not_offered(&h2, &s2, &m2)).await.unwrap_or_else(|_| vec!["the board options could not be checked: nothing was sent".into()]);
    if !lacks.is_empty() { return fail(&lacks.join(" | ")) }
    let placed = placed(ag, &root, &root.join(&dir), &m).await;
    if !placed.stops.is_empty() { return fail(&placed.stops.join(" | ")) }
    let says: Vec<String> = [unsaved(ag, &design, &root.join(&dir), &m).await].into_iter().filter(|l| !l.is_empty()).collect();
    let now = now_s(); let ask = hub_id("q", now, ag.seq_n()); let mut detail = ask_detail(&dir, &m, &files, &server, &says);
    let account = crate::enterprise::buy_it::account(&ag.hub.cfg.home);
    if !account.is_null() {
        detail.push_str(&format!("\nAlso share the files, price and tracking with Enterprise ({}) for approval before checkout. Enterprise accepts up to 200 files, 5 MB each and 5.8 MB combined.", sv(&account, "org")));
    }
    let open: Vec<String> = ag.world().await.asks.keys().cloned().collect();
    let asked = Asked { account, thread: thread.into(), cwd: root, dir, files, manifest, sums, server, fingerprint: fp }; let _ = asked_keep(&ag.hub.cfg.home, &ask, &asked);
    { let mut q = ag.order_asks.lock().unwrap(); q.retain(|k, v| v.is_none() || open.contains(k)); /* (a taken one stays marked for this run) */ q.insert(ask.clone(), Some(asked)); }
    let pend = ag.pending_ev(thread, 1, "", now).await;
    ag.commit_events(vec![json!({"$":"AskOpened","id":ask,"thread":thread,"kind":"approval","tool":"order_quote","detail":detail,"options":"","at":now}), pend]).await;
    (true, if placed.notes.is_empty() { json!(QUOTE_ASKED) } else { json!(format!("{QUOTE_ASKED} Tell the person in a line: {}.", placed.notes.join("; "))) })
}
/// The question's line about edits that KiCad holds and has not saved, of the projects this order is made from.
async fn unsaved(ag: &Arc<Agents>, design: &Path, order: &Path, m: &Value) -> String {
    let (d, o, m) = (design.to_path_buf(), order.to_path_buf(), m.clone()); let mut docs = vec![];
    for pro in tokio::task::spawn_blocking(move || super::order_package::projects(&d, &o, &m)).await.unwrap_or_default() {
        let pro = pro.to_string_lossy().into_owned();
        // (a KiCad that does not answer is named by its project, as one that says it has edits)
        docs.extend(tokio::time::timeout(Duration::from_secs(5), crate::files::export10::unsaved(&ag.hub, &pro)).await.unwrap_or_else(|_| vec![Path::new(&pro).file_name().map_or(pro.clone(), |n| n.to_string_lossy().into_owned())]));
    }
    super::order_package::unsaved_line(&docs)
}
/// The placement files and parts lists of the order in `order` against the design's do-not-populate parts (settings/order_placed.rs).
async fn placed(ag: &Arc<Agents>, cwd: &Path, order: &Path, m: &Value) -> super::order_placed::Said {
    if !super::order_placed::applies(m) { return Default::default() }
    let cli = crate::files::kicad::ipc::runtime(&ag.hub).await.cli;
    let (home, order, m) = (ag.hub.cfg.home.clone(), order.to_path_buf(), m.clone());
    let root = PathBuf::from(crate::files::kicad::canonical::design_root(&cwd.to_string_lossy()));
    tokio::task::spawn_blocking(move || super::order_placed::check_with(&cli, super::order_placed::LIMIT, &home, &root, &order, &m)).await
        .unwrap_or_else(|_| super::order_placed::Said { stops: vec!["the check of the do-not-populate parts failed, so nothing was sent".into()], notes: vec![] })
}
/// Od.wait: the person answered the files' approval, and this answer has its record (`claim`). Send uploads; Not now tells the agent.
pub fn answered(ag: &Arc<Agents>, ask: &str, thread: &str, answer: &str, got: Option<Asked>) {
    if answer != "accept" { asked_off(&ag.hub.cfg.home, ask); }
    let Some(q) = got else {
        // an approval from before a restart whose list was not kept (an older hub's): the person's Send is not lost on the agent
        if answer == "accept" && !thread.is_empty() { let (ag, th) = (ag.clone(), thread.to_string()); tokio::spawn(async move { tell(&ag, &th, NOTE_LOST, LOST).await }); }
        return
    };
    let (ag, ask, answer) = (ag.clone(), ask.to_string(), answer.to_string());
    tokio::spawn(async move { match answer.as_str() { "accept" => go(&ag, &ask, q).await, "decline" | "deny" | "session" => wake(&ag, &q.thread, DECLINED).await, _ => {} } });
}

// ---- sending and following ----

fn heads(install: &str) -> Vec<String> { vec![format!("X-Backplane-Install: {install}"), crate::settings::fab::version_header(), "Accept: application/json".into(), format!("X-Backplane-Accepts: {STOCK_ACCEPTS}")] }
/// Od.upload: one multipart request from the folder of the private copies, by the checked relative paths; its URL and headers in a 0600 config, never on the command line.
fn upload(home: &Path, server: &str, install: &str, dir: &Path, ps: &[String]) -> Went {
    let q = crate::settings::webhook::q; let sec = home.join("secrets");
    if std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&sec).is_err() { return Went::No("the upload could not be prepared".into()) }
    if crate::settings::fab::server_host(server).is_none() { return Went::No("the order server is not a usable address: nothing was sent".into()) }
    let nonce = format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())); let (cfg, out) = (sec.join(format!("o-{nonce}.curl")), sec.join(format!("o-{nonce}.out")));
    let mut c = format!("url = {}\n", q(&format!("{server}/v1/quotes"))); for h in heads(install) { c.push_str(&format!("header = {}\n", q(&h))) }
    c.push_str(&format!("form = {}\n", q("manifest=<manifest.json"))); for p in ps { c.push_str(&format!("form = {}\n", q(&format!("file=@\"{p}\";filename=\"{p}\"")))) }
    c.push_str(&format!("output = {}\nwrite-out = \"%{{size_upload}} %{{http_code}}\"\n", q(&out.to_string_lossy())));
    let wrote = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&cfg).and_then(|mut f| f.write_all(c.as_bytes()));
    let ran = wrote.and_then(|_| crate::proc::std_cmd(crate::proc::Kind::Net, "curl").args(["-sS", "--max-time", "300"]).args(crate::settings::fab::order_proto(server)).args(["-K"]).arg(&cfg).current_dir(dir).output());
    let body = std::fs::read_to_string(&out).unwrap_or_default(); let _ = std::fs::remove_file(&cfg); let _ = std::fs::remove_file(&out);
    match ran { Ok(o) => went(&String::from_utf8_lossy(&o.stdout), &body), Err(e) => Went::No(format!("the upload could not be started ({e})")) }
}
/// What became of an upload. Only an answer that says so is a yes or a no.
#[derive(Debug, PartialEq)]
enum Went { Yes { id: String, token: String }, No(String), Unreached, Unclear }
/// From curl's own line ("<bytes of the body sent> <http code>") and the server's answer. Nothing of the body gone and no answer: the server was not
/// reached. Something gone and no answer, a server error, or a yes without a quote in it: it may have the files.
fn went(line: &str, body: &str) -> Went {
    let mut w = line.split_whitespace(); let (sent, code) = (w.next().unwrap_or(""), w.next().unwrap_or(""));
    match code.as_bytes() {
        [b'2', _, _] => { let v: Value = serde_json::from_str(body).unwrap_or(Value::Null); let (id, token) = (sv(&v, "id"), sv(&v, "token")); if token.is_empty() || !id_ok(id) { Went::Unclear } else { Went::Yes { id: id.into(), token: token.into() } } }
        [b'3' | b'4', _, _] => Went::No(crate::settings::fab::est_got(code, body)["error"].as_str().unwrap_or("no reason given").to_string()),
        b"000" if sent == "0" => Went::Unreached,
        _ => Went::Unclear,
    }
}
async fn get(home: &Path, r: &Rec) -> Value {
    let (home, r) = (home.to_path_buf(), r.clone());
    tokio::task::spawn_blocking(move || { let hs = [format!("Authorization: Bearer {}", r.token), format!("X-Backplane-Install: {}", crate::settings::fab::install_id(&home)), crate::settings::fab::version_header()];
        let (c, b) = crate::settings::fab::curl(&home, &format!("{}/v1/quotes/{}", r.server, r.id), &hs, None); crate::settings::fab::est_got(&c, &b) }).await.unwrap_or(Value::Null)
}
/// One JSON request about a quote, by its token: curl's code and the answer.
async fn post(home: &Path, r: &Rec, what: &str, body: &Value) -> (String, String) {
    let (home, r, url, body) = (home.to_path_buf(), r.clone(), format!("{}/v1/quotes/{}/{what}", r.server, r.id), body.to_string());
    tokio::task::spawn_blocking(move || {
        let hs = [format!("Authorization: Bearer {}", r.token), format!("X-Backplane-Install: {}", crate::settings::fab::install_id(&home)), crate::settings::fab::version_header(), "Content-Type: application/json".into(), "Accept: application/json".into()];
        crate::settings::fab::curl(&home, &url, &hs, Some(&body))
    }).await.unwrap_or(("000".into(), String::new()))
}
/// Hub.order.wake: the agent hears what came of it as a system note (the conversation hides it), and a quote on its way no longer is.
async fn wake(ag: &Arc<Agents>, thread: &str, text: &str) {
    let now = now_s(); let key = format!("order.wait.{thread}"); let waiting = !ag.hub.setting(&key).await.unwrap_or_default().is_empty();
    let unwait: Vec<Value> = if waiting { vec![json!({"$":"SettingSet","key":key,"value":"","at":now})] } else { vec![] };
    if ag.deliver_as("system", thread, &hub_id("m", now, ag.seq_n()), &format!("[Backplane] {text}"), None, unwait.clone()).await.is_err() && !unwait.is_empty() { ag.commit_events(unwait).await }
}
// A priced quote is not authorization to pay it. The same explanation
// goes to the card and agent, including when restoring a saved quote.
fn approval_notice<'a>(q: &Value, r: &'a Rec) -> Option<&'a str> {
    if r.ledger.is_null() || !payable(q) || !matches!(state(q).as_str(), "ready" | "quoted") {
        return None
    }
    match sv(&r.ledger, "state") {
        "cancelled" => return Some("Enterprise cancelled this order."),
        "rejected" | "declined" => return Some("Enterprise declined this order."),
        _ => {}
    }
    let error = sv(&r.ledger, "error");
    if !error.is_empty() { return Some(error) }
    if pay_link(&r.id).is_some() { return None }
    Some("Waiting for approval. An approver in your organization needs to approve this order before you can pay.")
}

fn quote_for(q: &Value, r: &Rec) -> String {
    if approval_notice(q, r).is_some() { quote_md_with_payment(q, false) } else { quote_md(q) }
}

fn said_for(q: &Value, r: &Rec) -> Value {
    let mut answer = said(q);
    if let Some(note) = approval_notice(q, r) { answer["note"] = json!(note); }
    answer
}

/// Hub.order.quoted: the quote for the card, by Order.sum.keeps; the same again writes nothing.
/// Preserves the kept design fingerprint across status-polling refreshes for the same quote id.
fn sum_for(q: &Value, r: &Rec) -> String {
    let mut s = q.clone();
    s["id"] = json!(r.id);
    if !r.fingerprint.is_empty() { s["fingerprint"] = json!(r.fingerprint); }
    let summary = sum(&s);
    let Some(note) = approval_notice(q, r) else { return summary };
    let mut card: Value = serde_json::from_str(&summary).expect("serialized quote summary");
    card["approval"] = json!(note);
    card["payable"] = json!(false);
    card["label"] = json!("");
    card.to_string()
}
/// Whether `thread` is still an active buy thread (`buy.<thread>` non-empty).
async fn buy_active(ag: &Arc<Agents>, thread: &str) -> bool {
    !ag.hub.setting(&format!("buy.{thread}")).await.unwrap_or_default().is_empty()
}
async fn card_set(ag: &Arc<Agents>, thread: &str, s: &str, id: &str, fresh: bool) {
    if !buy_active(ag, thread).await { return }
    let key = format!("order.quote.{thread}"); let cur = ag.hub.setting(&key).await.unwrap_or_default();
    if !sum_keeps(fresh, &cur, id) { return }
    let next = if !fresh {
        if let (Ok(mut nv), Ok(cv)) = (serde_json::from_str::<Value>(s), serde_json::from_str::<Value>(&cur)) {
            if sv(&nv, "fingerprint").is_empty() && sv(&cv, "id") == id && !sv(&cv, "fingerprint").is_empty() {
                nv["fingerprint"] = cv["fingerprint"].clone();
                nv.to_string()
            } else { s.to_string() }
        } else { s.to_string() }
    } else { s.to_string() };
    if cur != next { ag.commit_events(vec![json!({"$":"SettingSet","key":key,"value":next,"at":now_s()})]).await }
}
/// Hub.order.note: an order's progress in its thread, with its note alert.
async fn progress(ag: &Arc<Agents>, r: &Rec, st: &str, tracking: &str) {
    // the step the order is on, for the sidebar: a placed order is a wait on the fab nobody has to set (present/sections.rs `order_wait`)
    let mark = json!({"$":"SettingSet","key":format!("order.state.{}", r.thread),"value":format!("{st}|{}", now_s()),"at":now_s()});
    let text = status_text(st, tracking); if text.is_empty() { ag.commit_events(vec![mark]).await; return }
    let (now, key) = (now_s(), format!("o:{}:{st}", r.id)); let ping = status_note(st, tracking);
    let mut ev = vec![mark, json!({"$":"MessagePosted","thread":r.thread,"msg":key,"role":"assistant","text":text,"at":now})];
    if !ping.is_empty() { let (n, prev) = (ag.hub.setting("notify.settled").await.unwrap_or_default(), ag.hub.setting(&format!("alert.{}", r.thread)).await.unwrap_or_default());
        ev.extend(crate::state::fam::turnend::order_note(&n, &prev, ag.seq_n(), now, &r.thread, &key, &ping)); }
    ag.commit_events(ev).await;
}
#[cfg(test)] const TICK: Duration = Duration::from_millis(40);
#[cfg(not(test))] const TICK: Duration = Duration::from_secs(3);
#[cfg(test)] fn pace(_: Duration) -> Duration { TICK }
#[cfg(not(test))] fn pace(d: Duration) -> Duration { d }
fn queue_order(r: &mut Rec, q: &Value) {
    if r.ledger.is_null() { return }
    let st = state(q);
    let stage = match st.as_str() {
        "ready" | "quoted" if payable(q) => "quoted",
        "paid" | "placed" | "shipped" | "delivered" | "refunded" => st.as_str(),
        "expired" | "failed" | "gone" if r.ledger["terms"].is_object() => st.as_str(),
        _ => return,
    };
    crate::enterprise::buy_it::enqueue(&mut r.ledger, &r.id, q, stage);
}

fn pending_sync(r: &Rec) -> bool { r.ledger["pending"].get(0).is_some() }

async fn sync_order(ag: &Arc<Agents>, r: &mut Rec, st: &str) {
    if !pending_sync(r) { return }
    PAY.write().unwrap().remove(&r.id);
    let home = &ag.hub.cfg.home;
    let _ = keep(home, r, st);
    match crate::enterprise::buy_it::flush(home, &mut r.ledger).await {
        Ok(allowed) => {
            r.ledger["error"] = Value::Null;
            if allowed && matches!(st, "quoting" | "quoted" | "ready") {
                PAY.write().unwrap().insert(r.id.clone(), pay_of(&r.server, &r.id, &r.token));
            }
        }
        Err(reason) => {
            if r.ledger["error"] != reason { say(ag, &r.thread, "info", reason).await; }
            r.ledger["error"] = json!(reason);
        }
    }
    let _ = keep(home, r, st);
}

async fn redraw_approval(ag: &Arc<Agents>, r: &mut Rec, q: &Value, st: &str) {
    if r.ledger.is_null() || !matches!(st, "ready" | "quoted") || !payable(q) { return }
    let summary = sum_for(q, r);
    card_set(ag, &r.thread, &summary, &r.id, false).await;
    if approval_notice(q, r).is_some() {
        if r.ledger["waited"] == true { return }
        r.ledger["waited"] = json!(true);
    } else if r.ledger["waited"] == true && r.ledger["approvalNotified"] != true {
        let current = ag.hub.setting(&format!("order.quote.{}", r.thread)).await.unwrap_or_default();
        if !serde_json::from_str::<Value>(&current).is_ok_and(|v| v["id"] == r.id && v["payable"] == true) { return }
        ag.commit_events(vec![json!({"$":"MessagePosted","thread":r.thread,
            "msg":format!("o:{}:approved",r.id),"role":"assistant",
            "text":"Your organization approved this order. You can now pay from the order card.","at":now_s()})]).await;
        r.ledger["approvalNotified"] = json!(true);
    } else { return }
    let _ = keep(&ag.hub.cfg.home, r, st);
}

// A stale ready quote after a refused cancellation must not reopen
// checkout. Continue following the actual order, including its tracking.
fn follow_after_cancel(last: &str, next: &str) -> bool {
    last != "cancel_refused" || matches!(next, "paid" | "placed" | "shipped" | "delivered" | "refunded" | "pilot")
}

/// Od.watch: one look every minute while unpaid, every ten after; a change is said once in the buy thread and kept in the record.
async fn watch(ag: Arc<Agents>, mut r: Rec, mut last: String) {
    let home = ag.hub.cfg.home.clone();
    for _ in 0..9000 {
        tokio::time::sleep(pace(every(&last))).await;
        let _guard = order_guard(&home, &r.thread).await;
        if !r.ledger.is_null() {
            if let Some((saved, st)) = receipt(&home, &r.thread, &r.id) {
                match st.as_str() {
                    "cancelled" => return,
                    "cancelling" => continue,
                    "cancel_refused" => { r = saved; last = st; }
                    _ => {}
                }
            }
        }
        if !buy_active(&ag, &r.thread).await { return }
        if done(&last) {
            sync_order(&ag, &mut r, &last).await;
            if !pending_sync(&r) { return }
            continue
        }
        let q = get(&home, &r).await; let st = state(&q);
        if !follow_after_cancel(&last, &st) { continue }
        if st.is_empty() { sync_order(&ag, &mut r, &last).await; continue } // no answer: the server may be away; ask again
        if !buy_active(&ag, &r.thread).await { return }
        queue_order(&mut r, &q);
        // the card first, then the step's message: whoever reads the message finds the card already at that step
        if st != last && counts_order(&last, &st, r.boards) { crate::settings::telemetry_usage::bump(crate::settings::telemetry_usage::BOARDS_ORDERED, 1) }
        if st != last { card_set(&ag, &r.thread, &sum_for(&q, &r), &r.id, false).await; progress(&ag, &r, &st, sv(&q["order"], "tracking")).await; let _ = keep(&home, &r, &st); last = st.clone(); }
        sync_order(&ag, &mut r, &last).await;
        redraw_approval(&ag, &mut r, &q, &last).await;
        if done(&st) && !pending_sync(&r) { return }
    }
}
/// Od.quoted: post it, keep it for the card, tell the agent, and follow it.
async fn quoted(ag: &Arc<Agents>, mut r: Rec, q: Value) {
    let _guard = order_guard(&ag.hub.cfg.home, &r.thread).await;
    if !buy_active(ag, &r.thread).await { return }
    if sv(&q, "status").is_empty() { return wake(ag, &r.thread, &format!("The quote could not be worked out: {}.", q["error"].as_str().unwrap_or("no answer from the order server"))).await }
    if !r.ledger.is_null() && payable(&q) {
        queue_order(&mut r, &q);
        sync_order(ag, &mut r, "quoting").await;
        if approval_notice(&q, &r).is_some() { r.ledger["waited"] = json!(true); }
    }
    let md = quote_for(&q, &r);
    let choosing = !stock_choices(&q).is_empty();
    // what is short is its own message: the quote the choice makes comes after it
    if !md.trim().is_empty() { ag.commit_events(vec![json!({"$":"MessagePosted","thread":r.thread,"msg":format!("q:{}{}", r.id, if choosing { ":short" } else { "" }),"role":"assistant","text":md,"at":now_s()})]).await }
    card_set(ag, &r.thread, &sum_for(&q, &r), &r.id, true).await;
    let _ = keep(&ag.hub.cfg.home, &r, if choosing { CHOOSING } else { "quoted" });
    if choosing { ask_stock(ag, &r.thread, &q).await; return wake(ag, &r.thread, &format!("{}", said_for(&q, &r))).await }
    // a quote the server could not work out has nothing posted: the agent hears why, and the card says it (state "failed")
    wake(ag, &r.thread, &if sv(&q, "status") == "failed" { format!("The quote could not be worked out. {}", said_for(&q, &r)) } else { format!("The quote is posted in this thread. {}", said_for(&q, &r)) }).await;
    tokio::spawn(watch(ag.clone(), r, "quoted".into()));
}
/// Od.poll then Od.quoted: until it is worked out. A moment the server cannot be reached does not end it; only the time does, and a quote that slow is still posted when it comes.
async fn poll(ag: Arc<Agents>, r: Rec) {
    let home = ag.hub.cfg.home.clone();
    for i in 0..600 {
        tokio::time::sleep(if i < 60 { TICK } else { TICK * 10 }).await;
        if !buy_active(&ag, &r.thread).await { return }
        let q = get(&home, &r).await;
        if pending(&q) || crate::settings::fab::transient(&q) { continue } // busy (429), restarting (5xx) or away: the quote is not lost
        return quoted(&ag, r, q).await
    }
    if !buy_active(&ag, &r.thread).await { return }
    wake(&ag, &r.thread, "The quote could not be worked out: the order server did not finish it in time; ask order_status in a few minutes.").await
}
/// A line in the thread that the person reads: what became of their Send. `warn`: the clients show it in the person's language.
async fn say(ag: &Arc<Agents>, thread: &str, tone: &str, text: &str) {
    let now = now_s(); ag.commit_events(vec![json!({"$":"ActivityLogged","thread":thread,"act":hub_id("k", now, ag.seq_n()),"tone":tone,"kind":"order","summary":text,"at":now})]).await
}
/// The person pressed Send and it did not end in a quote on its way: they read `line`, and the agent is told, with what to do.
async fn tell(ag: &Arc<Agents>, thread: &str, line: &str, agent: &str) { say(ag, thread, "warn", line).await; wake(ag, thread, agent).await }
const ASK_AGAIN: &str = " Call order_quote again with the folder that is to be sent; the person is asked once more.";
/// Od.go: the person said yes. The thread waits on the quote from here until the agent is told what came of it.
async fn go(ag: &Arc<Agents>, ask: &str, q: Asked) {
    let home = ag.hub.cfg.home.clone(); let now = now_s(); let th = q.thread.clone();
    ag.commit_events(vec![json!({"$":"SettingSet","key":format!("order.wait.{th}"),"value":now.to_string(),"at":now})]).await;
    let r = match send(ag, ask, &q).await {
        Ok(r) => r,
        Err((line, agent)) => { tell(ag, &th, &line, &agent).await; return sent_off(&home, ask) }
    };
    say(ag, &th, "info", &format!("Sent for a quote: {} {} from {}", q.files.len(), if q.files.len() == 1 { "file" } else { "files" }, q.dir)).await;
    poll(ag.clone(), r).await;
}
/// The upload itself, of private copies. Err: the person's line and the agent's.
async fn send(ag: &Arc<Agents>, ask: &str, q: &Asked) -> Result<Rec, (String, String)> {
    let home = ag.hub.cfg.home.clone(); let th = &q.thread;
    let no = |line: String, why: &str, next: &str| (line, format!("The person pressed Send, but nothing was sent: {why}.{next}"));
    let Some(sums) = q.sums.clone() else { return Err(no(NOTE_OLD.into(), "the question was opened by an earlier Backplane, which did not note what is in the files", ASK_AGAIN)) };
    // the approval covers what the person saw: private copies of it, held against the hashes noted when they were asked
    let (h2, cwd, dir, seen) = (home.clone(), q.cwd.clone(), q.dir.clone(), q.manifest.clone());
    let taken = tokio::task::spawn_blocking(move || super::order_files::take(&h2, &cwd, &dir, &seen, &sums, &crate::files::kicad::install::free_bytes)).await
        .unwrap_or_else(|_| Err(super::order_files::No { line: "Not sent: a file could not be copied for sending: the copy failed.".into(), told: "the private copy of the files failed".into() })).map_err(|e| no(e.line, &e.told, ASK_AGAIN))?;
    // from here on only the copies are read: the design may have been saved since, and the checks may be newer than the question
    let found = |why: &str| format!("Not sent: the last check of the files found a problem: {}.", why.trim_end_matches('.'));
    let Some(m) = std::fs::read(taken.dir.join("manifest.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { let why = "manifest.json could not be read"; return Err(no(found(why), why, ASK_AGAIN)) };
    let mut stops = validate_manifest_files(&taken.dir, &m, &q.files);
    if stops.is_empty() { stops = placed(ag, &q.cwd, &taken.dir, &m).await.stops }
    if !stops.is_empty() { let why = stops.join(" | "); return Err(no(found(&why), &why, "")) }
    let ledger = crate::enterprise::buy_it::prepare(&q.account, &taken.dir, &q.files, &m)
        .map_err(|e| no(format!("Not sent: {e}"), &e, ""))?;
    // noted before the first byte goes: a hub stopped from here on cannot say that nothing was sent
    if let Err(e) = sending(&home, ask, q) { let why = format!("the note that the files are being sent could not be written ({e})"); return Err(no(format!("Not sent: a file could not be copied for sending: {why}."), &why, ASK_AGAIN)) }
    let (h2, s2, files) = (home.clone(), q.server.clone(), q.files.clone());
    // the boards' specs as sent, for the card's last step: the person checks them before Buy now
    let (up, sp, boards) = tokio::task::spawn_blocking(move || {
        let up = upload(&h2, &s2, &crate::settings::fab::install_id(&h2), &taken.dir, &files); (up, specs(&taken.dir, &m), has_board(&m))
    }).await.unwrap_or((Went::Unclear, json!([]), false));
    let (id, token) = match up {
        Went::Yes { id, token } => (id, token),
        Went::Unclear => return Err((NOTE_UNCLEAR.into(), UNCLEAR.into())),
        Went::Unreached => return Err((NOTE_UNREACHED.into(), format!("The files were not taken: {}.", crate::settings::fab::UNREACHABLE))),
        Went::No(why) => return Err((format!("Not sent for a quote: the order server did not take the files: {}.", why.trim_end_matches('.')), format!("The files were not taken: {why}."))),
    };
    let fp = if !q.fingerprint.is_empty() {
        q.fingerprint.clone()
    } else {
        let design = PathBuf::from(crate::files::kicad::canonical::design_root(&q.cwd.to_string_lossy()));
        tokio::task::spawn_blocking(move || if design.is_dir() { let fp = design_print(&design); seed_fingerprint(&design, &fp); fp } else { String::new() }).await.unwrap_or_default()
    };
    // the quote's own record takes over from the note
    let r = Rec { ledger, id, token, thread: th.clone(), server: q.server.clone(), boards, fingerprint: fp, ask: ask.into() }; if keep(&home, &r, "quoting").is_ok() { sent_off(&home, ask) }
    ag.commit_events(vec![json!({"$":"SettingSet","key":format!("order.specs.{th}"),"value":sp.to_string(),"at":now_s()})]).await;
    Ok(r)
}
/// Od.status.now: from the thread first: a quote being made is never called unpayable.
async fn status(ag: &Arc<Agents>, thread: &str) -> (bool, Value) {
    let files = ag.world().await.asks.values().any(|a| a.thread == thread && a.tool == "order_quote");
    if files { return (true, json!(STATUS_UNSENT)) }
    if !ag.hub.setting(&format!("order.wait.{thread}")).await.unwrap_or_default().is_empty() { return (true, json!(STATUS_SENT)) }
    let home = ag.hub.cfg.home.clone();
    let Some((r, st)) = records(&home).into_iter().find(|(r, _)| r.thread == thread) else { return (true, json!("no quote yet in this thread")) };
    if crate::copy::on() { return fail(COPY_SENDS_NOTHING) }
    if st == "cancelling" { return (true, json!(CANCEL_PENDING)) }
    if st == "cancel_refused" { return (true, json!(CANCEL_REFUSED)) }
    (true, json!(said_for(&get(&home, &r).await, &r).to_string()))
}

/// Cancel an unpaid order (or dismiss a terminal order card) directly from the buy thread's agent.
async fn cancel_order(ag: &Arc<Agents>, thread: &str, a: &Value) -> (bool, Value) {
    if crate::copy::on() { return fail(crate::copy::HOME_ONLY) }
    let _guard = order_guard(&ag.hub.cfg.home, thread).await;
    let src = ag.hub.setting(&format!("buy.{thread}")).await.unwrap_or_default();
    if src.is_empty() { return fail("no active order on this thread") }
    let quote_raw = ag.hub.setting(&format!("order.quote.{thread}")).await.unwrap_or_default();
    let q: Value = serde_json::from_str(&quote_raw).unwrap_or(Value::Null);
    let qstate = sv(&q, "state");
    if !can_cancel_state(qstate) {
        return fail("Cannot cancel an order that has already been paid or placed");
    }
    match cancel_receipt(&ag.hub, thread, &quote_raw).await {
        Ok(true) => return (true, json!({"cancelled":false,"pending":true,"summary":CANCEL_PENDING})),
        Err(why) => return fail(why),
        Ok(false) => {}
    }
    let last = ag.hub.setting(&format!("buy.last.{src}")).await.unwrap_or_default();
    let now = now_s();
    let mut ev = vec![
        json!({"$":"SettingSet","key":format!("buy.{thread}"),"value":"","at":now}),
        json!({"$":"SettingSet","key":format!("order.wait.{thread}"),"value":"","at":now}),
        json!({"$":"SettingSet","key":format!("order.quote.{thread}"),"value":"","at":now}),
    ];
    if last == thread {
        ev.push(json!({"$":"SettingSet","key":format!("buy.last.{src}"),"value":"","at":now}));
    }
    let open_order_asks: Vec<(String, String)> = {
        let w = ag.world().await;
        w.asks.iter()
            .filter(|(_, ask)| ask.thread == thread && (ask.tool.starts_with("order_ask") || ask.tool == "order_quote"))
            .map(|(id, ask)| (id.clone(), ask.tool.clone()))
            .collect()
    };
    let closed_asks = open_order_asks.len();
    for (aid, tool) in &open_order_asks {
        if tool == "order_quote" { dropped(ag, aid) } // a Send that comes at this moment finds nothing
        ev.push(json!({"$":"AskClosed","id":aid,"answer":"cancelled","at":now}));
        if tool == PICK_TOOL {
            ev.push(json!({"$":"SettingSet","key":pick_key(aid),"value":"","at":now}));
        }
        ev.push(ag.pending_ev(thread, 0, aid, now).await);
    }
    let reason = sv(a, "reason").trim();
    let base = if is_terminal_state(qstate) { "Order dismissed" } else { "Order cancelled" };
    let summary = if reason.is_empty() { base.to_string() } else { format!("{base}: {reason}") };
    ev.push(json!({"$":"ActivityLogged","thread":thread,"act":hub_id("k", now, ag.seq_n()),"tone":"info","kind":"order","summary":summary,"at":now}));
    ag.commit_events(ev).await;
    (true, json!({"cancelled": true, "closed_asks": closed_asks, "summary": summary}))
}
/// Od.resume: at start, every order not done is followed again, and a quote the hub was getting is waited on and posted. On a copy: nothing, not even the links.
pub fn resume(ag: Arc<Agents>) {
    if crate::copy::on() { return }
    let home = ag.hub.cfg.home.clone(); super::order_files::clear(&home);
    tokio::spawn(async move {
        cut_off(&ag).await;
        for (saved, _) in records(&home) {
            let _guard = order_guard(&home, &saved.thread).await;
            let Some((mut r, st)) = receipt(&home, &saved.thread, &saved.id) else { continue };
            if cancel_state(&st) {
                let _ = show_cancel(&ag.hub, &r, &st).await;
                if st == "cancelled" { continue }
                if st == "cancelling" {
                    retry_cancel(&ag.hub, r.thread.clone(), r.id.clone());
                    tokio::spawn(watch(ag.clone(), r, st));
                    continue
                }
            }
            if r.ledger.is_null() { PAY.write().unwrap().insert(r.id.clone(), pay_of(&r.server, &r.id, &r.token)); }
            if done(&st) {
                if pending_sync(&r) { tokio::spawn(watch(ag.clone(), r, st)); }
                continue
            }
            if st == CHOOSING { // its question is still open and it is followed once answered; one answered as the hub stopped (the thread still waits) goes on
                if ag.hub.setting(&format!("order.wait.{}", r.thread)).await.unwrap_or_default().is_empty() { continue }
                tokio::spawn(poll(ag.clone(), r)); continue
            }
            if st == "quoting" { let now = now_s(); ag.commit_events(vec![json!({"$":"SettingSet","key":format!("order.wait.{}", r.thread),"value":now.to_string(),"at":now})]).await; tokio::spawn(poll(ag.clone(), r)); continue }
            // its card is filled from a first look whatever its state (one missed stays on Details while its reply has Buy now), and a step it took
            // while the hub was away is said now, not a watch's pause later (paid, placed or shipped could otherwise wait ten minutes for its message)
            let q = get(&home, &r).await; let now = state(&q);
            if !follow_after_cancel(&st, &now) {
                tokio::spawn(watch(ag.clone(), r, st));
                continue
            }
            queue_order(&mut r, &q);
            if !now.is_empty() { card_set(&ag, &r.thread, &sum_for(&q, &r), &r.id, false).await }
            let st = if now.is_empty() || now == st { st } else { progress(&ag, &r, &now, sv(&q["order"], "tracking")).await; let _ = keep(&home, &r, &now); now };
            sync_order(&ag, &mut r, &st).await;
            redraw_approval(&ag, &mut r, &q, &st).await;
            if done(&st) && !pending_sync(&r) { continue }
            tokio::spawn(watch(ag.clone(), r, st));
        }
    });
}

// ---- notes for manufacturing, sent before the pay link opens ----

/// The notes as the order server keeps them: line ends made plain, trimmed; Err when longer than it takes.
pub fn notes_text(raw: &str) -> Result<String, String> {
    let t = raw.replace("\r\n", "\n").trim().to_string();
    if t.chars().count() > NOTES_MAX { return Err(format!("Notes can be at most {NOTES_MAX} characters.")) }
    Ok(t)
}
/// Why the order server did not take the notes, in the person's words.
pub fn notes_refused(code: &str, body: &str) -> String {
    let said = serde_json::from_str::<Value>(body).ok().and_then(|v| v["detail"].as_str().or(v["error"].as_str()).map(str::to_string)).filter(|s| !s.trim().is_empty());
    let why = match code {
        "000" => crate::settings::fab::UNREACHABLE.to_string(),
        "409" => "this quote is already paid, so its notes can no longer change".to_string(),
        _ => said.unwrap_or_else(|| format!("the order server said {code}")),
    };
    format!("Your notes were not sent, so checkout did not open: {why}.")
}
/// `order.notes {thread, notes}`: Buy now with notes. The notes go to the order server first (`POST /v1/quotes/<id>/notes` with the quote's
/// token); only once it has them does the answer carry the pay link for the client to open. A failure answers why and no link, so notes
/// are never lost on the way to a payment. Empty notes send nothing and answer the link.
async fn notes(hub: &Arc<crate::hub::Hub>, p: &Value) -> Result<Value, String> {
    if crate::copy::on() { return Err(COPY_SENDS_NOTHING.into()) }
    let thread = sv(p, "thread"); let text = notes_text(sv(p, "notes"))?;
    let home = &hub.cfg.home;
    let _guard = order_guard(home, thread).await;
    let sum: Value = serde_json::from_str(&hub.setting(&format!("order.quote.{thread}")).await.unwrap_or_default()).unwrap_or_default();
    let (mut r, st) = receipt(home, thread, sv(&sum, "id")).ok_or("This thread has no quote to pay.")?;
    if cancel_state(&st) { return Err("Checkout is closed for this cancellation. Check Orders.".into()) }
    if !r.ledger.is_null() {
        let q = get(&home, &r).await;
        queue_order(&mut r, &q);
        if !payable(&q) || !crate::enterprise::buy_it::flush(&home, &mut r.ledger).await.map_err(str::to_owned)? {
            return Err("Enterprise must confirm approval before checkout.".into());
        }
    }
    let link = pay_of(&r.server, &r.id, &r.token);
    if text.is_empty() { return Ok(json!({"pay": link, "notes": false})) }
    let (code, out) = post(&home, &r, "notes", &json!({"notes": text})).await;
    if code.starts_with('2') { Ok(json!({"pay": link, "notes": true})) } else { Err(notes_refused(&code, &out)) }
}
pub struct OrderRpc;
impl crate::api::RpcHandler for OrderRpc {
    fn methods(&self) -> &'static [&'static str] { &["order.notes"] }
    fn call<'a>(&'a self, hub: &'a Arc<crate::hub::Hub>, _who: &'a crate::api::Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move { vec![match notes(hub, p).await { Ok(r) => json!({"t":"reply","id":id,"ok":true,"result":r}), Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e}) }] })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn only_a_clear_answer_to_an_upload_is_a_yes_or_a_no() {
        let no = |s: &str| Went::No(s.into());
        assert_eq!(went("900 202", r#"{"id":"q_1","token":"t"}"#), Went::Yes { id: "q_1".into(), token: "t".into() });
        // the server said no: its own reason, and never "not known"
        for code in ["400", "401", "403", "409", "413", "422", "429"] { assert_eq!(went(&format!("900 {code}"), r#"{"error":"unknown file type"}"#), no("unknown file type"), "{code}"); }
        assert_eq!(went("0 413", "<html>too large</html>"), no("the order server said 413")); assert_eq!(went("900 302", ""), no("the order server said 302"));
        // it may have the files
        for (line, body) in [("900 000", ""), ("900 500", r#"{"error":"x"}"#), ("900 502", ""), ("900 504", ""), ("900 202", ""), ("900 200", "<html>"), ("900 202", r#"{"id":"q_1"}"#), ("900 202", r#"{"id":"../x","token":"t"}"#), ("", "")] { assert_eq!(went(line, body), Went::Unclear, "{line:?} {body:?}"); }
        assert_eq!(went("0 000", ""), Went::Unreached);
    }
    const JOB: &str = r#"{"GeneralSpecs":{"LayerNumber":2,"BoardThickness":1.6,"Finish":"None"}}"#;
    fn man(d: &Path, parts: Value) { put(d.join("mfg/1/manifest.json"), &json!({"spec":1,"ship_to":"JP","parts":parts,"files":{"a/gerbers/a-F_Cu.gbr":"h"}}).to_string()); put(d.join("mfg/1/a/gerbers/a-F_Cu.gbr"), "g") }
    fn finish_of(d: &Path, i: usize) -> Value { serde_json::from_str::<Value>(&std::fs::read_to_string(d.join("mfg/1/manifest.json")).unwrap()).unwrap()["parts"][i]["options"]["finish"].clone() }
    #[test] fn a_board_never_goes_leaded_unless_kicad_or_a_choice_says_so() {
        // the customer's case: KiCad's job file says "None", the manifest no finish: lead-free, not the server's leaded default
        let d = tmp("fin-none"); man(&d, json!([{"name":"Main","kind":"pcb","qty":5,"options":{"layers":2},"files":{"gerbers":"a/gerbers"}}])); put(d.join("mfg/1/a/gerbers/a-job.gbrjob"), JOB);
        fill_finish(&d, "mfg/1"); assert_eq!(finish_of(&d, 0), "hasl_lead_free"); assert!(sendable(&d, "mfg/1").is_some(), "the rewritten manifest still sends");
        let d = tmp("fin-kicad"); man(&d, json!([{"name":"Main","kind":"pcb","qty":5,"files":{"gerbers":"a/gerbers"}}])); put(d.join("mfg/1/a/gerbers/a-job.gbrjob"), &JOB.replace("None", "HAL SnPb"));
        fill_finish(&d, "mfg/1"); assert_eq!(finish_of(&d, 0), "hasl", "KiCad said leaded: it is what the designer chose");
        let d = tmp("fin-chosen"); man(&d, json!([{"name":"Main","kind":"pcb","qty":5,"options":{"finish":"enig"},"files":{"gerbers":"a/gerbers"}},{"name":"Case","kind":"3dp","qty":1}])); put(d.join("mfg/1/a/gerbers/a-job.gbrjob"), &JOB.replace("None", "HAL SnPb"));
        let before = std::fs::read_to_string(d.join("mfg/1/manifest.json")).unwrap(); fill_finish(&d, "mfg/1");
        assert_eq!(std::fs::read_to_string(d.join("mfg/1/manifest.json")).unwrap(), before, "a chosen finish wins and nothing is rewritten");
        let d = tmp("fin-agent"); man(&d, json!([{"name":"Main","kind":"pcb","qty":5,"options":{"finish":"hasl"},"files":{"gerbers":"a/gerbers"}}])); put(d.join("mfg/1/a/gerbers/a-job.gbrjob"), JOB);
        fill_finish(&d, "mfg/1"); assert_eq!(finish_of(&d, 0), "hasl_lead_free", "an agent's plain hasl is lead-free unless KiCad says leaded");
    }
    // #2147: via fill, impedance control and the stackup are shown before paying; the standard build shows none of them
    #[test] fn a_rigid_boards_vias_impedance_and_stackup_are_on_the_card() {
        let rows = |o: Value| { let sp = specs_of(&json!({"parts":[{"name":"RF","kind":"pcb","qty":5,"options":o}]}), &|_| String::new());
            sp[0]["rows"].as_array().unwrap().iter().map(|r| format!("{}={}", r["label"].as_str().unwrap(), r["value"].as_str().unwrap())).collect::<Vec<_>>().join("; ") };
        let rf = rows(json!({"layers":4,"via_fill":"epoxy_filled","impedance":50,"stackup":"XX04161H-7628"}));
        assert!(rf.contains("Vias=Epoxy filled and capped") && rf.contains("Impedance control=50 Ω ±10%") && rf.contains("Stackup=04161H-7628"), "{rf}");
        let plain = rows(json!({"layers":4})); assert!(!plain.contains("Vias") && !plain.contains("Impedance") && !plain.contains("Stackup"), "{plain}");
    }
    #[test] fn a_paid_board_order_counts_once_and_nothing_else_does() {
        assert!(counts_order("quoted", "paid", true) && counts_order("quoted", "shipped", true), "first seen paid, or later when polling missed paid");
        assert!(!counts_order("paid", "placed", true) && !counts_order("quoted", "pilot", true) && !counts_order("quoted", "expired", true) && !counts_order("quoted", "paid", false));
        assert!(has_board(&serde_json::json!({"parts":[{"kind":"3dp"},{"kind":"flex"}]})) && !has_board(&serde_json::json!({"parts":[{"kind":"cnc"}]})));
    }
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("order-{n}")) }
    fn put(p: std::path::PathBuf, t: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap() }
    #[test] fn a_review_is_current_only_for_the_design_it_saw() {
        assert_eq!(review_state("a", &Value::Null), "none"); assert_eq!(review_state("a", &json!({"fingerprint":"a"})), "current"); assert_eq!(review_state("b", &json!({"fingerprint":"a"})), "stale");
        let rec = review_rec("fp", &json!({"verdict":" ok ","summary":"  fine  ","issues":["  a  ","",7,"b"]}), 9);
        assert_eq!(rec, json!({"fingerprint":"fp","verdict":"ok","summary":"fine","issues":["a","b"],"at":9}));
        assert_eq!(review_rec("fp", &json!({"verdict":"bad"}), 9)["verdict"], "issues", "a verdict is ok or issues, nothing else");
        let many: Vec<String> = (0..12).map(|i| format!("i{i}")).collect(); assert_eq!(review_rec("fp", &json!({"issues":many}), 1)["issues"].as_array().unwrap().len(), 8);
        assert_eq!(review_said("fp", &rec), json!({"state":"current","verdict":"ok","summary":"fine","issues":["a","b"],"at":9}));
        assert_eq!(review_said("x", &json!({"fingerprint":"old","verdict":"ok","summary":"s","at":3}))["issues"], json!([]), "a review kept by 0.14 has no issues key");
    }
    const PRO: &str = r#"{"board":{"design_settings":{"rules":{"min_clearance":0.2,"min_track_width":0.15},"rule_severities":{"clearance":"error"},"drc_exclusions":["a|1","b|2"],"track_widths":[0.2]},"layer_presets":[],"viewports":[]},"net_settings":{"classes":[{"name":"Default","clearance":0.2,"pcb_color":"red"}],"net_colors":null,"netclass_assignments":{"meta":["Default"]}},"erc":{"rule_severities":{"pin_not_driven":"error"},"erc_exclusions":[]},"pcbnew":{"last_paths":{"step":""}},"text_variables":{"meta":"1"}}"#;
    #[test] fn a_review_goes_stale_with_the_rules_it_was_checked_against() {
        let d = tmp("rules"); let at = |f: &str| d.join(f);
        put(at("a.kicad_pcb"), "(kicad_pcb)"); put(at("a.kicad_pro"), PRO); put(at("a.kicad_dru"), "(version 1)");
        let (rec, quoted) = (review_rec(&fingerprint(&d), &json!({"verdict":"ok"}), 1), design_print(&d));
        let state = || review_state(&fingerprint(&d), &rec);
        assert_eq!(state(), "current");
        // what decides DRC and ERC: stale
        for (a, b, what) in [("\"min_clearance\":0.2", "\"min_clearance\":0.1", "a minimum"), ("\"clearance\":\"error\"", "\"clearance\":\"ignore\"", "a severity"), ("\"b|2\"", "\"b|2\",\"c|3\"", "an exclusion"),
            ("\"clearance\":0.2,\"pcb", "\"clearance\":0.3,\"pcb", "a net class"), ("\"pin_not_driven\":\"error\"", "\"pin_not_driven\":\"ignore\"", "an ERC severity"), ("{\"meta\":[\"Default\"]}", "{\"meta\":[\"HV\"]}", "a net's class, whatever the net's name"), ("\"meta\":\"1\"", "\"meta\":\"2\"", "a text variable, whatever its name"),
            ("\"min_track_width\":0.15", "\"min_track_width\":0.15,\"new_in_a_later_kicad\":1", "a rule not known here")] {
            assert_eq!(PRO.matches(a).count(), 1, "{what}"); put(at("a.kicad_pro"), &PRO.replace(a, b)); assert_eq!(state(), "stale", "{what}");
        }
        // what KiCad keeps there for its windows, and the order it wrote things in: not
        for (a, b, what) in [("\"viewports\":[]", "\"viewports\":[{\"name\":\"v\"}]", "a viewport"), ("\"step\":\"\"", "\"step\":\"out/a.step\"", "a last path"), ("\"track_widths\":[0.2]", "\"track_widths\":[0.2,0.5]", "a pick list"), ("\"red\"", "\"blue\"", "a colour"),
            ("[\"a|1\",\"b|2\"]", "[\"b|2\",\"a|1\"]", "the exclusions' order"), ("\"min_clearance\":0.2,\"min_track_width\":0.15", "\"min_track_width\": 0.15, \"min_clearance\": 0.20", "the keys' order and how a number is written")] {
            assert_eq!(PRO.matches(a).count(), 1, "{what}"); put(at("a.kicad_pro"), &PRO.replace(a, b)); assert_eq!(state(), "current", "{what}");
        }
        put(at("a.kicad_pro"), PRO); put(at("a.kicad_dru"), "(version 1)(rule x)"); assert_eq!(state(), "stale", "a custom rule"); put(at("a.kicad_dru"), "(version 1)");
        put(at("mfg/1/a.kicad_dru"), "x"); put(at("mfg/1/gerbers.zip"), "x"); assert_eq!(state(), "current", "an order's own export does not end the review it asked for");
        std::fs::remove_file(at("a.kicad_dru")).unwrap(); assert_eq!(state(), "stale", "the custom rules taken away");
        assert_eq!(design_print(&d), quoted, "a quote is for what is made: rules do not make it old");
        put(at("a.kicad_pro"), "not json"); let a = fingerprint(&d); put(at("a.kicad_pro"), "not json."); assert_ne!(a, fingerprint(&d), "unreadable counts whole");
    }
    #[test] fn a_quote_kept_by_an_older_hub_still_holds() {
        let d = tmp("quoted"); put(d.join("a.kicad_pcb"), "(kicad_pcb)"); put(d.join("sub/b.kicad_sch"), "(kicad_sch)"); put(d.join("a.kicad_pro"), PRO);
        use sha2::Digest; let old = hex::encode(sha2::Sha256::digest(b"./a.kicad_pcb\n(kicad_pcb)./sub/b.kicad_sch\n(kicad_sch)"))[..32].to_string();
        assert_eq!(design_print(&d), old); assert_eq!(cached_fingerprint(&d), old);
    }
    #[test] fn a_review_of_an_older_hub_is_asked_for_again_and_says_why() {
        let d = tmp("older"); put(d.join("a.kicad_pcb"), "(kicad_pcb)");
        let older = review_said(&fingerprint(&d), &json!({"fingerprint":design_print(&d),"verdict":"ok","summary":"s","at":3}));
        assert_eq!((gate_kind(&older), gate_ask(&older)), (1, GATE_OLDER_Q), "{older}");
        let rec = review_rec(&fingerprint(&d), &json!({"verdict":"ok"}), 3); assert_eq!(gate_kind(&review_said(&fingerprint(&d), &rec)), 0);
        put(d.join("a.kicad_pcb"), "(kicad_pcb 2)"); let changed = review_said(&fingerprint(&d), &rec); assert_eq!((gate_kind(&changed), gate_ask(&changed)), (1, GATE_REVIEW_Q));
        assert_eq!(gate_ask(&review_said("2:x", &Value::Null)), GATE_REVIEW_Q, "never reviewed");
    }
    fn ready(pilot: bool) -> Value { json!({"id":"q_1","status":"ready","pilot":pilot,"quote":{"total":112.4,"lead_days":9,"pay_label":"Buy now · $112.40","markdown":"| a | b |","problems":[],"warnings":["w"],"shipping":{"ddp":true}}}) }
    #[test] fn a_quote_says_what_it_covers_and_its_link_never_holds_the_token() {
        let q = ready(false); assert!(payable(&q) && !pending(&q)); assert_eq!(state(&q), "ready");
        assert_eq!(quote_md(&q), "| a | b |\n\nIncludes import VAT and duties: nothing to pay on delivery.\n\n[Buy now · $112.40](order:q_1)");
        let mut unav = ready(false); unav["quote"]["unavailable"] = json!(["R1 (A1): sourcing is unavailable right now"]);
        assert!(!payable(&unav) && unavailable(&unav), "parts that could not be priced are not payable, and are not problems");
        assert!(!quote_md(&unav).contains("Buy now ·") && !quote_md(&unav).contains("order:q_1"), "no Buy now link");
        let n = said(&unav)["note"].as_str().unwrap().to_string(); assert!(n.contains("do NOT say they cannot be bought") && said(&unav)["problems"] == json!([]) && said(&unav)["unavailable"][0].as_str().unwrap().contains("unavailable"));
        let c = card("L", false, false, false, false, &sum(&unav), ""); assert_eq!(c["line"], UNAVAILABLE_LINE); assert_eq!(c["requote"], true); assert_eq!(c["pay"], "");
        assert_eq!(c["requote_text"], REQUOTE_UNAVAILABLE_TEXT);
        let c = card("L", false, false, false, false, &sum(&ready(false)), ""); assert!(c.get("requote").is_none());
        let c = card("L", false, false, false, false, &sum(&{ let mut b = ready(false); b["quote"]["problems"] = json!(["x"]); b }), ""); assert!(c.get("requote").is_none(), "a real problem is not a re-quote");
        let mut bad = ready(false); bad["quote"]["problems"] = json!(["No price for Germany"]); bad["quote"]["shipping"]["ddp"] = json!(false); assert!(!payable(&bad));
        assert_eq!(quote_md(&bad), "| a | b |\n\nExcludes customs: the courier will contact you to pay any duties and taxes before delivery.", "no link for a quote that cannot be paid");
        assert!(said(&bad)["note"].as_str().unwrap().contains("NO Buy now link")); assert!(said(&json!({"status":"analysing"}))["note"].as_str().unwrap().contains("being made"), "a quote still being made is never called unpayable");
        let t = said(&q).to_string(); assert!(!t.contains("order:") && !t.contains("?t="));
        assert_eq!(total_of("Buy now · $5.00", &json!(9)), "$5.00"); assert_eq!(total_of("", &json!(9)), "$9"); assert_eq!(total_of("", &Value::Null), "");
    }
    #[test] fn a_pilots_payment_is_no_order_and_alerts_no_one() {
        let mut q = ready(true); q["order"] = json!({"status":"paid"}); assert_eq!(state(&q), "pilot"); assert!(done("pilot")); assert_eq!(status_note("pilot", ""), ""); assert!(status_text("pilot", "").contains("your card was not charged"));
        let mut q = ready(false); q["order"] = json!({"status":"cancelled"}); assert_eq!(state(&q), "ready", "a checkout that expired unpaid is no order");
        q["order"] = json!({"status":"shipped"}); assert_eq!(state(&q), "shipped"); assert_eq!(status_note("shipped", "T1"), "Shipped. Tracking: T1"); assert_eq!(status_text("shipped", ""), "**Shipped.**");
        assert_eq!(status_note("expired", ""), "", "Expired alerts no one"); assert!(!status_text("expired", "").is_empty());
        assert_eq!(every("ready"), Duration::from_secs(60)); assert_eq!(every("placed"), Duration::from_secs(600));
    }
    #[test] fn a_quote_turns_stale_when_the_design_fingerprint_changes() {
        let r = Rec { ledger: Value::Null, id: "q_stale".into(), token: "tok".into(), thread: "t".into(), server: "http://s".into(), boards: true, fingerprint: "fp_before".into(), ask: String::new() };
        PAY.write().unwrap().insert(r.id.clone(), pay_of(&r.server, &r.id, &r.token));
        let mut q = ready(false);
        let s = sum_for(&q, &r);
        assert!(quote_needs_fingerprint(&s));
        // Matching fingerprint: fresh quote, no stale flag, no requote.
        let fresh = card("Lamp", false, false, false, false, &s, "fp_before");
        assert!(fresh.get("stale").is_none() && fresh.get("requote").is_none());
        assert_eq!(fresh["line"], "Quoted. Buy now to place the order.");
        assert_eq!(fresh["pay"], "http://s/q/q_stale?t=tok");
        // Different fingerprint: marked stale, offers Re-quote while keeping Buy now available.
        let stale = card("Lamp", false, false, false, false, &s, "fp_after");
        assert_eq!(stale["stale"], true);
        assert_eq!(stale["requote"], true);
        assert_eq!(stale["requote_text"], REQUOTE_STALE_TEXT);
        assert_eq!(stale["line"], STALE_LINE);
        assert_eq!(stale["pay"], "http://s/q/q_stale?t=tok", "Buy now stays available after Re-quote");
        // Empty current fingerprint (e.g. missing folder): never falsely stale.
        let unknown = card("Lamp", false, false, false, false, &s, "");
        assert!(unknown.get("stale").is_none() && unknown.get("requote").is_none());
        // Already paid/placed/expired: never stale and no disk check needed.
        q["order"] = json!({"status": "paid"});
        let paid_s = sum_for(&q, &r);
        assert!(!quote_needs_fingerprint(&paid_s));
        let paid = card("Lamp", false, false, false, false, &paid_s, "fp_after");
        assert!(paid.get("stale").is_none() && paid.get("requote").is_none());
        // Re-exporting / waiting / open order question: not stale while those are active.
        assert!(card("Lamp", true, false, false, false, &s, "fp_after").get("stale").is_none());
        assert!(card("Lamp", false, true, false, false, &s, "fp_after").get("stale").is_none());
        assert!(card("Lamp", false, false, true, false, &s, "fp_after").get("stale").is_none());
        // Expired and failed quotes are dismissable, not cancellable (no destructive Cancel confirm needed).
        let mut exp = ready(false); exp["status"] = json!("expired");
        let exp_c = card("Lamp", false, false, false, false, &sum(&exp), "");
        assert_eq!(exp_c["dismissable"], true);
        assert!(exp_c.get("cancellable").is_none(), "expired quote should dismiss without cancel confirm: {exp_c}");
        // Cached fingerprint updates when TTL expires and returns empty for nonexistent dirs.
        let d = tmp("stale-cache");
        put(d.join("board.kicad_pcb"), "(kicad_pcb v1)");
        let fp1 = cached_fingerprint_with(&d, Duration::ZERO);
        assert_eq!(fp1, design_print(&d));
        assert_eq!(cached_fingerprint_with(&d, Duration::from_secs(60)), fp1);
        put(d.join("board.kicad_pcb"), "(kicad_pcb v2)");
        let fp2 = cached_fingerprint_with(&d, Duration::ZERO);
        assert_ne!(fp2, fp1);
        assert_eq!(fp2, design_print(&d));
        assert_eq!(cached_fingerprint(&d.join("does-not-exist")), "");
    }
    #[test] fn the_real_link_is_only_in_what_is_drawn() {
        PAY.write().unwrap().insert("q_shown".into(), "http://s/q/q_shown?t=tok".into());
        assert_eq!(pay_shown("a\n\n[Buy now · $1](order:q_shown) b"), "a\n\n[Buy now · $1](http://s/q/q_shown?t=tok) b"); assert_eq!(pay_shown("[x](order:q_none)"), "[x](order:q_none)", "unknown stays inert"); assert_eq!(pay_shown("plain (order:q_shown)"), "plain (order:q_shown)");
    }
    #[test] fn only_plain_paths_and_plain_files_are_sent() {
        for p in ["a.zip", "main/gerbers.zip", "with space.csv"] { assert!(safe(p), "{p}") }
        for p in ["", "/etc/passwd", "../x", "a/../../b", "a\"b", "a\\b", "a;b", "a\nb", "a\u{7f}"] { assert!(!safe(p), "{p:?}") }
        let r = tmp("send"); let f = "mfg/1/a.zip"; put(r.join(f), "z"); let m = json!({"ship_to":"Germany","parts":[{"name":"Main","qty":5,"assemble":2}],"files":{"a.zip":"h"}}); put(r.join("mfg/1/manifest.json"), &m.to_string());
        let (_, ps, h) = sendable(&r, "mfg/1").unwrap(); assert_eq!(ps, ["a.zip"]); assert_eq!(h.len(), 64);
        assert_eq!(ask_detail("mfg/1", &m, &ps, crate::settings::fab::DEFAULT_SERVER, &[]), "Send 1 file from mfg/1 to Backplane's quote service (2.29.106.88)? They are kept only to make what you order.\nShips to Germany · Main ×5 (2 assembled)\n\na.zip");
        let us = json!({"ship_to":"US","ship_region":"GA","parts":[{"name":"Main","qty":5}],"files":{"a.zip":"h"}}); assert!(ask_detail("mfg/1", &us, &ps, "https://evil.example", &[]).contains("(evil.example, NOT Backplane's built-in"), "the real host is named and flagged"); assert!(ask_detail("mfg/1", &us, &ps, "https://evil.example", &[]).contains("\nShips to US (GA) · Main ×5\n"), "the state it ships to is shown with the country");
        assert!(sendable(&r, "mfg/../mfg/1").is_none()); assert!(sendable(&r, "mfg/2").is_none(), "no manifest");
        crate::plat::fs::symlink("/etc/passwd", r.join("mfg/1/b.zip")).unwrap(); assert!(sendable(&r, "mfg/1").is_none(), "a folder holding a link is refused, listed or not"); std::fs::remove_file(r.join("mfg/1/b.zip")).unwrap();
        let o = tmp("elsewhere"); put(o.join("3/manifest.json"), &m.to_string()); put(o.join("3/a.zip"), "z"); crate::plat::fs::symlink(&o, r.join("linked")).unwrap(); assert!(sendable(&r, "linked/3").is_none(), "nor a link on the way there");
        put(r.join("mfg/4/manifest.json"), r#"{"files":{"gone.zip":"h"}}"#); assert!(sendable(&r, "mfg/4").is_none(), "a listed file that is not there"); put(r.join("mfg/5/manifest.json"), r#"{"files":{}}"#); assert!(sendable(&r, "mfg/5").is_none());
    }
    #[test]
    fn buy_it_approval_card_message_and_agent_agree_across_restart() {
        let home = tmp("enterprise-approval");
        let mut q = ready(false);
        q["id"] = json!("q_approval_card");
        let mut r = Rec { ledger: Value::Null, id:"q_approval_card".into(),token:"mock".into(),
            thread:"t".into(),server:"http://localhost".into(),boards:false,
            fingerprint:String::new(),ask:String::new() };
        let draw = |r: &Rec| card("Board", false, false, false, false, &sum_for(&q, r), "");
        assert_eq!(quote_for(&q, &r), quote_md(&q));
        assert_eq!(said_for(&q, &r), said(&q));
        assert_eq!(sum_for(&q, &r), sum(&q));
        assert!(quote_for(&q, &r).contains("order:q_approval_card"));

        for (state, error, expected) in [
            ("pending_approval", "", "Waiting for approval"),
            ("pending_approval", crate::enterprise::buy_it::OFFLINE, "unavailable"),
            ("rejected", "", "declined"),
            ("cancelled", "", "cancelled"),
        ] {
            r.ledger = json!({"state":state,"error":error,"waited":true});
            keep(&home, &r, "quoted").unwrap();
            let restored = receipt(&home, "t", &r.id).unwrap().0;
            for rec in [&r, &restored] {
                let view = draw(rec);
                assert!(sv(&view, "line").contains(expected), "{view}");
                assert_eq!(view["pay"], "");
                assert_eq!(view["label"], "");
                assert!(!quote_for(&q, rec).contains("order:q_"));
                assert!(!quote_for(&q, rec).contains("Buy now"));
                assert!(sv(&said_for(&q, rec), "note").contains(expected));
            }
        }
        r.ledger = json!({"state":"ordered","waited":true});
        keep(&home, &r, "quoted").unwrap();
        let restored = receipt(&home, "t", &r.id).unwrap().0;
        assert_eq!(draw(&restored)["pay"], "", "a saved approval is not a fresh checkout");
        PAY.write().unwrap().insert(r.id.clone(), "fixture-link".into());
        assert_eq!(draw(&restored)["pay"], "fixture-link");
        assert!(sv(&draw(&restored), "line").contains("Buy now"));
        PAY.write().unwrap().remove(&r.id);
    }

    fn cancel_server(home: &Path, steps: &'static [(&str, u16, &str)]) -> std::thread::JoinHandle<()> {
        use crate::enterprise::{write_secrets, Secrets};
        use std::io::{BufRead, BufReader, Read};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let login = Secrets {
            url: format!("http://{}", listener.local_addr().unwrap()),
            email: "buyer@example.com".into(), org_slug: "example".into(),
            token: "fixture".into(), ..Default::default()
        };
        write_secrets(home, &login).unwrap();
        std::thread::spawn(move || {
            for &(expected, code, state) in steps {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&socket);
                let mut length = 0;
                for line in Read::by_ref(&mut reader).lines() {
                    let line = line.unwrap();
                    if line.is_empty() { break }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse::<usize>().unwrap();
                    }
                }
                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).unwrap();
                let receipt: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(receipt["status"], expected);
                assert_eq!(receipt["totalCents"], 11240);
                assert!(receipt.get("token").is_none());
                let body = json!({"state":state,"canPay":state == "ordered" && expected == "quoted"}).to_string();
                write!(socket, "HTTP/1.1 {code} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        })
    }

    async fn cancel_hub(home: &Path) -> Arc<crate::hub::Hub> {
        use crate::{hub::{Cfg, Hub}, presenter::Canned};
        let hub = Hub::start(Cfg {
            home: home.to_owned(), version: "0.18.0".into(), commit: "c".into(),
            listen: "x".into(), os: "linux".into(), arch: "x64".into(),
        }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        crate::commands::start(hub.clone());
        hub
    }

    fn pending_quote(home: &Path, id: &str) -> Rec {
        let mut r = Rec {
            ledger: json!({"account":crate::enterprise::buy_it::account(home),
                "request":{"title":"Part","quantity":1,"files":[]}}),
            id:id.into(), token:"fixture".into(), thread:"t".into(), server:"http://localhost".into(),
            boards:false, fingerprint:String::new(), ask:String::new()
        };
        queue_order(&mut r, &ready(false));
        r
    }

    #[tokio::test]
    async fn buy_it_cancel_rpc_offline_keeps_the_pending_card() {
        let home = tmp("cancel-rpc");
        let hub = cancel_hub(&home).await;
        let server = cancel_server(&home, &[("quoted", 503, "")]);
        crate::enterprise::policy::set_for_test(&home, &[]);
        let r = pending_quote(&home, "q_rpc_cancel");
        keep(&home, &r, "quoted").unwrap();
        let quote = json!({"id":r.id,"state":"quoted","payable":true}).to_string();
        hub.commit_many(&[
            json!({"$":"ProjectCreated","id":"p","title":"Part","root":home.to_path_buf(),"at":1}),
            json!({"$":"ThreadCreated","id":"t","project":"p","title":"Buy","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
            json!({"$":"SettingSet","key":"buy.t","value":"source","at":3}),
            json!({"$":"SettingSet","key":"order.quote.t","value":quote,"at":4}),
        ]).await.unwrap();
        let from = hub.store.len();
        let (mut conn, _) = hub.connect(true);
        let out = hub.request(&mut conn, &json!({"id":7,"m":"order.cancel","p":{"thread":"t"}})).await;
        assert_eq!(out[0]["ok"], true, "{out:?}");
        assert_eq!(out[0]["cancelled"], false);
        assert_eq!(out[0]["pending"], true);
        let sum = hub.setting("order.quote.t").await.unwrap();
        let view = card("Part", false, false, false, false, &sum, "");
        assert!(sv(&view, "line").starts_with("Cancellation pending"), "{view}");
        assert_eq!(view["pay"], "");
        assert_eq!(hub.setting("buy.t").await.as_deref(), Some("source"));
        let events = hub.store.range(from, hub.store.len()).unwrap();
        assert!(events.iter().any(|line| line.contains("Cancellation pending")));
        assert!(!events.iter().any(|line| line.contains("Order cancelled")));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !server.is_finished() { tokio::time::sleep(TICK).await }
        }).await.unwrap();
        server.join().unwrap();
    }

    #[tokio::test]
    async fn buy_it_cancel_beats_queued_checkout_and_stale_watcher() {
        let home = tmp("cancel-stale");
        let hub = cancel_hub(&home).await;
        let ag = Agents::start_with(hub, crate::agents::proc::Cli::standin(&home)).await.unwrap();
        let server = cancel_server(&home, &[("quoted", 200, "ordered"), ("cancelled", 200, "cancelled")]);
        let mut r = pending_quote(&home, "q_stale_cancel");
        let stale = r.clone();
        ag.hub.commit(&json!({"$":"SettingSet","key":"buy.t","value":"source","at":1})).await.unwrap();
        queue_cancel(&home, &mut r).unwrap();
        assert_eq!(flush_cancel(&home, &mut r).await, Ok("cancelled"));
        assert!(pay_link(&r.id).is_none());
        tokio::time::timeout(Duration::from_secs(5), watch(ag, stale, "quoted".into())).await.unwrap();
        assert!(pay_link(&r.id).is_none());
        assert_eq!(receipt(&home, "t", &r.id).unwrap().1, "cancelled");
        server.join().unwrap();
    }

    #[tokio::test]
    async fn buy_it_cancel_restart_replays_cancellation_saved_while_quoting() {
        let home = tmp("cancel-quoting");
        let server = cancel_server(&home, &[("quoted", 200, "pending_approval"), ("cancelled", 200, "cancelled")]);
        let id = "q_restart_cancel";
        let mut r = pending_quote(&home, id);
        keep(&home, &r, "quoting").unwrap();
        queue_cancel(&home, &mut r).unwrap();
        drop(r);
        let hub = cancel_hub(&home).await;
        let ag = Agents::start_with(hub, crate::agents::proc::Cli::standin(&home)).await.unwrap();
        resume(ag);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let (saved, st) = receipt(&home, "t", id).unwrap();
                if st == "cancelled" {
                    assert!(!pending_sync(&saved));
                    break
                }
                tokio::time::sleep(TICK).await;
            }
        }).await.unwrap();
        server.join().unwrap();
    }

    #[tokio::test]
    async fn buy_it_cancel_online_offline_restart_and_refusal() {
        let home = tmp("enterprise-cancel");
        let server = cancel_server(&home, &[
            ("quoted", 200, "pending_approval"),
            ("cancelled", 200, "cancelled"),
            ("quoted", 503, ""),
            ("quoted", 200, "pending_approval"),
            ("cancelled", 200, "cancelled"),
            ("cancelled", 409, "ordered"),
            ("cancelled", 200, "ordered"),
        ]);
        let mut r = pending_quote(&home, "q_cancel_test");
        PAY.write().unwrap().insert(r.id.clone(), "fixture-link".into());
        queue_cancel(&home, &mut r).unwrap();
        assert!(pay_link(&r.id).is_none());
        assert_eq!(flush_cancel(&home, &mut r).await, Ok("cancelled"));
        assert!(!pending_sync(&r));

        r.id = "q_offline_cancel".into();
        queue_order(&mut r, &ready(false));
        queue_cancel(&home, &mut r).unwrap();
        assert_eq!(flush_cancel(&home, &mut r).await, Ok("cancelling"));
        drop(r);
        let (mut saved, st) = receipt(&home, "t", "q_offline_cancel").unwrap();
        assert_eq!(st, "cancelling");
        assert_eq!(saved.ledger["pending"][0]["status"], "quoted");
        assert_eq!(saved.ledger["pending"][1]["status"], "cancelled");
        assert_eq!(flush_cancel(&home, &mut saved).await, Ok("cancelled"));
        assert!(!pending_sync(&saved));

        saved.id = "q_paid_elsewhere".into();
        for restart in [false, true] {
            queue_cancel(&home, &mut saved).unwrap();
            assert_eq!(flush_cancel(&home, &mut saved).await, Ok("cancel_refused"));
            let (disk, mut last) = receipt(&home, "t", &saved.id).unwrap();
            assert_eq!(last, "cancel_refused");
            let mut active = if restart { disk } else { saved.clone() };
            assert!(!pending_sync(&active));
            assert!(pay_link(&active.id).is_none());
            assert!(!follow_after_cancel(&last, "ready"));
            for stage in ["paid", "shipped"] {
                let q = json!({"order":{"status":stage,"tracking":"T1"}});
                assert!(follow_after_cancel(&last, &state(&q)));
                queue_order(&mut active, &q);
                last = state(&q);
                keep(&home, &active, &last).unwrap();
                let summary: Value = serde_json::from_str(&sum_for(&q, &active)).unwrap();
                assert_eq!(summary["state"], stage);
                assert_eq!(summary["tracking"], "T1");
            }
            let (disk, last) = receipt(&home, "t", &active.id).unwrap();
            assert_eq!(last, "shipped");
            assert_eq!(disk.ledger["pending"][0]["status"], "paid");
            assert_eq!(disk.ledger["pending"][1]["status"], "shipped");
        }
        server.join().unwrap();
    }

    #[tokio::test]
    async fn buy_it_offline_progress_survives_restart_including_the_final_stage() {
        let home = tmp("enterprise-progress");
        let mut r = Rec { ledger: json!({"request":{"title":"Part","quantity":3,"files":[]}}),
            id:"q_progress".into(),token:"mock".into(),thread:"t".into(),server:"http://s".into(),
            boards:false,fingerprint:String::new(),ask:String::new() };
        let mut q = ready(false);
        queue_order(&mut r, &q);
        for stage in ["paid", "placed", "shipped", "shipped", "delivered"] {
            q = json!({"order":{"status":stage,"tracking":"T1"}});
            queue_order(&mut r, &q);
            assert!(crate::enterprise::buy_it::flush(&home, &mut r.ledger).await.is_err());
            keep(&home, &r, stage).unwrap();
        }
        let (rec, st) = records(&home).pop().unwrap();
        assert_eq!(st, "delivered");
        assert!(pending_sync(&rec));
        assert!(pay_link(&rec.id).is_none());
        let pending = rec.ledger["pending"].as_array().unwrap();
        assert_eq!(pending.iter().map(|v| sv(v,"status")).collect::<Vec<_>>(),
                   ["quoted","paid","placed","shipped","delivered"]);
        assert_eq!(pending[4]["totalCents"], 11240);
    }
    #[test] fn a_record_is_private_and_a_server_id_cannot_leave_the_folder() {
        for id in ["../x", "q_../x", "q_a/b", "x", "", "q_a.b"] { assert!(!id_ok(id), "{id}") } assert!(id_ok("q_Ab-1_c"));
        let h = tmp("rec"); let r = Rec { ledger: Value::Null, id: "q_rec".into(), token: "tok".into(), thread: "t1".into(), server: "http://s".into(), boards: false, fingerprint: String::new(), ask: String::new() }; keep(&h, &r, "quoting").unwrap();
        let f = h.join("orders/q_rec.json"); assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600), 0o600); assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(h.join("orders")).unwrap().permissions().mode() & 0o777, 0o700), 0o700);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), r#"{"id":"q_rec","token":"tok","thread":"t1","server":"http://s","status":"quoting","boards":false}"#, "the shape fab.look's search and 0.14's records have (and whether it holds a board, for the usage count)");
        keep(&h, &r, "quoted").unwrap(); let v = records(&h); assert_eq!((v.len(), v[0].1.as_str()), (1, "quoted")); assert_eq!(pay_link("q_rec").unwrap(), "http://s/q/q_rec?t=tok");
        std::fs::write(h.join("orders/q_bad.json"), r#"{"id":"../../x","token":"t"}"#).unwrap(); assert_eq!(records(&h).len(), 1, "a record with a bad id is not followed");
        let r_fp = Rec { ledger: Value::Null, id: "q_recfp".into(), token: "tok2".into(), thread: "t1".into(), server: "http://s".into(), boards: true, fingerprint: "abc123".into(), ask: "q1-1".into() };
        keep(&h, &r_fp, "quoted").unwrap();
        let got_fp = records(&h).into_iter().find(|(x, _)| x.id == "q_recfp").unwrap().0;
        assert_eq!((got_fp.fingerprint.as_str(), got_fp.ask.as_str()), ("abc123", "q1-1"), "design fingerprint and question persist in the quote record");
    }
    #[test] fn validate_manifest_catches_unsupported_pcb_options_and_xlsx_files_early() {
        assert!(unknown_fab_options("pcb", &json!({"layers": 4, "thickness_mm": 1.6, "finish": "enig", "castellated": true, "panelized": true})).is_empty());
        assert!(unknown_fab_options("hdi", &json!({"layers": 6, "via_fill": "epoxy_filled", "steps": 2})).is_empty());
        assert_eq!(
            unknown_fab_options("pcb", &json!({"layers": 4, "via_fill": "epoxy_filled", "impedance": 50, "impedance_tolerance_pct": 10, "stackup": "example", "back_drill": true, "blind_vias": true})),
            vec!["back_drill", "blind_vias"]
        );
        assert!(is_accepted_order_file("main/gerbers/board-F_Cu.gtl"));
        assert!(is_accepted_order_file("main/gerbers/board-In1_Cu.g1"));
        assert!(is_accepted_order_file("main/gerbers/board-Edge_Cuts.gm1"));
        assert!(is_accepted_order_file("main/gerbers/board-PTH.drl"));
        assert!(is_accepted_order_file("main/bom.csv"));
        assert!(is_accepted_order_file("main/gerbers.zip"));
        assert!(!is_accepted_order_file("main/gerbers/Required_impedance_control.xlsx"));
        assert!(!is_accepted_order_file("main/notes.pdf"));
        // the order server's list, name for name (its `is_gerber` and `OTHER_EXT`): what it takes is never refused here, what it refuses is
        for ok in ["b.gbr", "b.gbrjob", "b.GTL", "b.gbl", "b.gto", "b.gbo", "b.gts", "b.gbs", "b.gtp", "b.gbp", "b.gko", "b.gml", "b.gta", "b.gba", "b.gd1", "b.gg1", "b.gpt", "b.gpb", "b.g2", "b.g30", "b.gp1", "b.gm16",
            "b.drl", "b.xln", "b.exc", "drill.txt", "b.nc", "b.cnc", "g.zip", "bom.csv", "p.step", "p.STP", "p.dxf", "overprint-print-review.json", "README.md", "a.b/c.gtl"] { assert!(is_accepted_order_file(&format!("main/{ok}")), "{ok}") }
        for bad in ["p.stl", "p.3mf", "p.obj", "p.iges", "p.igs", "b.pos", "b.bom", "b.cpl", "b.xy", "b.mnt", "b.mnb", "f.xlsx", "n.pdf", "run.sh", "b.g", "b.gabcd", "b.g-1", "b.gé", "noext", ".gbr", "a.gtl/noext", "b.fcbo", "b.fcts"] { assert!(!is_accepted_order_file(&format!("main/{bad}")), "{bad}") }

        // #2147: a rigid board carries via fill, impedance control and a stackup; an option the server doesn't know still fails early
        let ok = json!({"parts": [{"name": "Main", "kind": "pcb", "options": {"layers": 4, "via_fill": "epoxy_filled", "impedance": 50, "impedance_tolerance_pct": 10, "stackup": "example"}}]});
        assert!(validate_manifest(&ok, &["main/gerbers/board-F_Cu.gtl".into()]).is_empty());
        let bad = json!({"parts": [{"name": "Main", "kind": "pcb", "options": {"layers": 4, "via_fill": "epoxy_filled", "back_drill": true}}]});
        let probs = validate_manifest(&bad, &["main/gerbers/board-F_Cu.gtl".into(), "main/gerbers/Required_impedance_control.xlsx".into()]);
        assert_eq!(probs.len(), 2, "{probs:?}");
        assert!(probs[0].contains("unknown option for pcb: back_drill") && !probs[0].contains("unknown option for pcb: via_fill"), "{}", probs[0]);
        assert!(probs[1].contains("file type not accepted") && probs[1].contains("Required_impedance_control.xlsx"), "{}", probs[1]);
    }

    #[test] fn validate_assembly_bom_catches_ungrouped_lcsc_and_qty_mismatch() {
        let good_bom = "Designator,Quantity,Value,Footprint,MPN,Manufacturer,LCSC\n\"R1, R2\",2,10k,R_0402,RC0402,Yageo,C25744\nU1,1,MCU,QFN-32,RP2350,Raspberry Pi,C12345\n";
        assert!(validate_assembly_bom("Main", good_bom).is_empty());

        // Range syntax expanded cleanly by csv_refs
        let range_bom = "Designator,Quantity,Value,LCSC\nR1-R3,3,10k,C25744\n";
        assert!(validate_assembly_bom("Main", range_bom).is_empty());

        // Ungrouped BOM: same LCSC C25744 split across two rows
        let ungrouped = "Designator,Quantity,Value,Footprint,LCSC\nR1,1,10k,R_0402,C25744\nR2,1,10k,R_0402,C25744\nU1,1,MCU,QFN-32,C12345\n";
        let p_dup = validate_assembly_bom("Main", ungrouped);
        assert_eq!(p_dup.len(), 1, "{p_dup:?}");
        assert!(p_dup[0].contains("ungrouped BOM") && p_dup[0].contains("C25744"), "{}", p_dup[0]);

        // Qty mismatch caught while DNP rows are ignored
        let bad_qty = "Designator,Quantity,Value,LCSC,DNP\n\"R1, R2\",3,10k,C25744,\nTP1,2,TP,C25744,yes\n";
        let p_mis = validate_assembly_bom("Main", bad_qty);
        assert_eq!(p_mis.len(), 1, "{p_mis:?}");
        assert!(p_mis[0].contains("quantity mismatch") && !p_mis[0].contains("TP1"), "{p_mis:?}");
    }
}
