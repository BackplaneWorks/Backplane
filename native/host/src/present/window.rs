//! A thread page's `window` object, in Rust (src/server/thin-window `Render.window.context`, src/core/fold `Fold.roles.all`,
//! src/core/message-context, src/core/lazy-tools), from the rows `Model::page` reads out of the index: no helper, no fold of the log.
//! Pure: the page (32 display entries plus drawer children + 17 lookahead rows + the counts below/above), the newest entries for an older page, the request. The answer is the
//! object the helper's V returns as `window`. `None`: not ported (body pages, `bodyPages` = 1).
use crate::model::{Page, Row};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// the entry a row draws (T.Row.preview): an activity shows its first 512-byte block
#[derive(Clone, Debug)]
struct E { id: String, msg: bool, role: String, kind: String, text: String, private: bool }

const PREVIEW_BYTES: usize = 512;
// Only the first block is shown. A second block exists exactly when the
// byte length exceeds the limit, even if a character spans the boundary.
fn preview(text: &str) -> &str {
    let mut end = text.len().min(PREVIEW_BYTES);
    while !text.is_char_boundary(end) { end -= 1; }
    &text[..end]
}
/// `bot`: the thread is a bot's conversation, where the hub's reports and notes to the bot draw nothing (`thread::bot_private`)
fn entry_in(r: &Row, bot: bool) -> E { entry_hid(r, bot, &Default::default()) }
/// the same, `backend` the replies of turns that were not the person's (`thread::backend_replies`): left out of a bot's conversation as well
fn entry_hid(r: &Row, bot: bool, backend: &std::collections::HashSet<String>) -> E {
    let msg = r.kind == "msg";
    let private = msg && bot && (super::thread::bot_private(&r.id, &r.role, &r.text) || backend.contains(&r.id));
    E { id: r.id.clone(), msg, role: r.role.clone(), kind: r.akind.clone(), text: if msg { crate::settings::order::pay_shown(&r.text) } else { preview(&r.text).to_owned() }, private }
}

// ---- fold ----
fn white(s: &str) -> bool { s.chars().all(|c| matches!(c, ' ' | '\n' | '\r' | '\t')) }
const NOTES: [&str; 4] = ["The quote is posted in this thread. ", "The quote could not be worked out: ", "The files were not taken: ", "The person chose not to send the files (Not now)."];
fn note(x: &str) -> bool { NOTES.iter().any(|h| x.starts_with(&format!("[Backplane] {h}"))) }
/// Fold.blank: a message that shows nothing
fn blank(e: &E) -> bool { (e.msg && (e.private || (e.role == "assistant" && white(&e.text)) || (e.role == "system" && note(&e.text)))) || (!e.msg && (super::thread::quiet_act(&e.role, &e.kind, &e.text) || crate::files::kicad::review::in_card(&e.role, &e.kind, &e.text))) }
const CARRY: &str = "Backplane restarted while you were working. Continue where you left off.";
fn api_err(x: &str) -> bool { x.starts_with("API Error") }
fn told(x: &str) -> bool { x.starts_with(CARRY) }
fn dup(e: &E, p: &str) -> bool {
    if e.msg { return false }
    let restart = e.kind == "restart" && e.text == "Continuing after the restart" && told(p);
    let api = api_err(p) && e.role == "error" && e.kind == "result" && (e.text.trim().is_empty() || e.text.trim() == p.trim());
    restart || api
}
/// Fold.shown
fn shown(es: &[E]) -> Vec<E> {
    let (mut out, mut p) = (Vec::new(), String::new());
    for e in es {
        let b = blank(e);
        if !(b || dup(e, &p)) { out.push(e.clone()) }
        p = if b { p } else if e.msg && e.role == "assistant" { if api_err(&e.text) { e.text.clone() } else { String::new() } }
            else if e.msg && e.role == "user" { if told(&e.text) { e.text.clone() } else { String::new() } } else { String::new() };
    }
    out
}
// (a steer's row folds with the calls around it, as present/thread.rs `tool` has it)
fn tool(e: &E) -> bool { !e.msg && crate::model::fold_member(&e.role, &e.kind) }
#[derive(Clone, Debug, PartialEq)]
enum Role { Show, Head { id: String, open: bool }, In { open: bool } }
/// Fold.roles.go over Fold.groups (no live run: the window is drawn for a settled page)
fn roles(es: &[E], boundary: Option<&str>, open: &dyn Fn(&str) -> bool) -> Vec<Role> {
    let mut out = Vec::new(); let mut i = 0;
    while i < es.len() {
        if tool(&es[i]) {
            let mut j = i + 1; while j < es.len() && tool(&es[j]) && boundary != Some(es[j].id.as_str()) { j += 1 }
            let o = open(&es[i].id) || matches!(out.last(), Some(Role::Head { open: true, .. } | Role::In { open: true }));
            out.push(Role::Head { id: es[i].id.clone(), open: o });
            for _ in i + 1..j { out.push(Role::In { open: o }) }
            i = j;
        } else { out.push(Role::Show); i += 1 }
    }
    out
}
/// Fold.spread: one role per entry; a blank entry is hidden (an In of a shut run), the others take the roles of the entries that show
fn spread(es: &[E], rs: Vec<Role>) -> Vec<Role> {
    let mut it = rs.into_iter(); let mut out = Vec::new();
    for e in es { if blank(e) { out.push(Role::In { open: false }) } else { out.push(it.next().unwrap_or(Role::Show)) } }
    out
}
/// Context.roles.go (no roots): the run's open state is the person's choice, a hidden entry keeps the one before it
fn context_roles(es: &[E], rs: Vec<Role>, open: &dyn Fn(&str) -> bool) -> Vec<Role> {
    let (mut out, mut prev) = (Vec::new(), false);
    for (e, r) in es.iter().zip(rs) {
        let role = match r { Role::Head { id, open: was } => Role::Head { open: was || open(&id), id }, Role::In { open: was } => Role::In { open: if blank(e) { was } else { prev } }, s => s };
        prev = match &role { Role::Head { open, .. } => *open, Role::In { .. } => prev, Role::Show => false };
        out.push(role);
    }
    out
}
/// Context.unit
fn units(es: &[E], rs: &[Role]) -> Vec<String> {
    let mut out = Vec::new();
    for (e, r) in es.iter().zip(rs) {
        match r {
            Role::Show => out.push(e.id.clone()),
            Role::Head { id, open, .. } => { out.push(format!("fold:{id}")); if *open { out.push(e.id.clone()) } }
            Role::In { open } => { if *open { out.push(e.id.clone()) } }
        }
    }
    out
}
/// Context.latest: the newest human prompt and the newest assistant text that shows, newest first in, ids in the order met
fn latest<'a>(newest_first: impl IntoIterator<Item = &'a E>) -> Vec<String> {
    let (mut human, mut agent, mut out) = (false, false, Vec::new());
    for e in newest_first {
        if e.msg && e.role == "user" && !e.private && !human { out.push(e.id.clone()); human = true }
        else if e.msg && e.role == "assistant" && !agent && !blank(e) { out.push(e.id.clone()); agent = true }
        if human && agent { break }
    }
    out
}

/// Whether `r` qualifies as the newest visible `user` (`Some(true)`) or newest visible non-blank `assistant`
/// (`Some(false)`) entry for `Context.latest`, matching `entry_in(r, bot)` + `latest(...)` exactly.
pub(crate) fn latest_context_role(r: &Row, bot: bool) -> Option<bool> {
    if r.kind != "msg" { return None; }
    let e = entry_in(r, bot);
    if e.role == "user" && !e.private {
        Some(true)
    } else if e.role == "assistant" && !blank(&e) {
        Some(false)
    } else {
        None
    }
}
/// Step.base / Hist.seen: the design as it was before a thread's first step is not a row
fn step_base(e: &E) -> bool {
    !e.msg && e.role == "step" && e.text.contains("\"p\":\"\"") && (e.text.contains("\"w\":\"start\"") || !e.text.contains("\"w\":"))
}

/// W.Cursor.write
fn cursor(epoch: &str, target: &Value, query: &str, before: u64) -> String {
    format!("{{\"version\":1,\"epoch\":{},\"target\":{},\"query\":{},\"before\":\"{}\"}}", json!(epoch), target, json!(query), before)
}

/// The `fold:<id>` choices of the request: the session's info, then a `fold` action's own
pub(super) fn fold_choice(p: &Value, id: &str) -> bool {
    fold_choice_with_session(p, &p["session"], id)
}
pub(super) fn fold_choice_with_session(p: &Value, session: &Value, id: &str) -> bool {
    let key = format!("fold:{id}");
    if p["action"] == "fold" {
        let v = p["value"].as_str().unwrap_or("");
        if !id.is_empty() && v.get(1..) == Some(id) { return v.starts_with('1') }
    }
    session["info"][&key].as_str() == Some("1")
}

/// The window of the page `before` (0: the newest) of `thread`. `ctx` is the thread's newest entries, newest first, for a page that is not the newest.
/// `bot`: the thread is a bot's conversation (the uberbot's chat): what the hub hands the bot is left out (`thread::bot_private`).
#[allow(dead_code)] // used by screen-audit
pub fn window(page: &Page, ctx: &[Row], epoch: &str, before: u64, p: &Value) -> Option<Value> { window_in(page, ctx, epoch, before, p, false) }
pub fn window_in(page: &Page, ctx: &[Row], epoch: &str, _before: u64, p: &Value, bot: bool) -> Option<Value> {
    if p["bodyPages"].as_u64() == Some(1) { return None }
    let by: HashMap<u64, &Row> = page.rows.iter().map(|r| (r.ord, r)).collect();
    let ids = &page.ids;
    let backend = if bot { 
        // what this thread sent into another is a row of its page too, and no input of its own
        let own = page.rows.iter().find(|r| r.src.is_empty()).map(|r| r.thread.as_str());
        let mut rs: Vec<&Row> = page.rows.iter().filter(|r| own.is_none_or(|t| r.thread == t)).collect(); rs.sort_by_key(|r| r.seq);
        super::thread::backend_replies(rs.into_iter().map(super::thread::turn_row), super::thread::Turnk { backend: p["backendBefore"] == true, ..Default::default() })
     } else { Default::default() };
    let ents: Vec<(u64, E)> = ids.iter().rev().filter_map(|id| by.get(id).map(|r| (r.ord, entry_hid(r, bot, &backend)))).collect(); // oldest first
    let open = |id: &str| fold_choice(p, id);
    // Overlap by half a conversation page. Never page backward one tool at a time.
    let mid = if page.display.is_some() {
        ents.iter().rev().filter(|(_, e)| !tool(e)).nth(15).map(|(ord, _)| *ord)
    } else {
        ids.get(15).copied()
    }.or_else(|| ids.last().copied()).unwrap_or(0);
    let context = if ctx.is_empty() { latest(ents.iter().rev().map(|(_, e)| e)) }
        else { latest(&ctx.iter().map(|r| entry_in(r, bot)).collect::<Vec<_>>()) };
    let es: Vec<E> = ents.into_iter().map(|(_, e)| e).filter(|e| !step_base(e)).collect();
    let rs = context_roles(&es, spread(&es, roles(&shown(&es), page.fold_boundary(), &open)), &open);
    let messages: Vec<String> = es.iter().filter(|e| e.msg && matches!(e.role.as_str(), "user" | "assistant") && !blank(e)).map(|e| e.id.clone()).collect();
    // the counts: the rows the page holds older / newer than the window's ids, plus what the store omitted
    let (first, last) = (ids.first().copied(), ids.last().copied());
    let older_rows = |than: u64| page.rows.iter().filter(|r| r.ord < than).count() as u64;
    let newer_rows = |than: u64| page.rows.iter().filter(|r| r.ord > than).count() as u64;
    let remaining = last.map_or(0, |l| older_rows(l) + page.below);
    let newer = first.map_or(0, |f| newer_rows(f) + page.above);
    let has_older = last.map_or(false, |l| older_rows(l) > 0);
    let target = &p["target"];
    let older = if has_older { cursor(epoch, target, "", mid) } else { String::new() };
    let a = &p["anchor"];
    let anchor = if a["id"].as_str().map_or(false, |s| s.len() <= 1024) && a["offset"].as_u64().is_some() { json!({"id": a["id"], "offset": a["offset"]}) } else { json!({"id": "", "offset": 0}) };
    let partial: Vec<Value> = ids.iter().filter_map(|id| by.get(id).copied()).filter(|r| r.kind != "msg" && r.text.len() > PREVIEW_BYTES)
        .map(|r| json!({"id": r.id, "version": r.ord.to_string(), "cursor": cursor(epoch, target, &format!("message:{}", r.ord), 1), "hasMore": true, "complete": false, "reason": "byte-limit"})).collect();
    let mut w = Map::new();
    w.insert("ids".into(), Value::Array(ids.iter().map(|id| Value::String(id.to_string())).collect())); w.insert("anchor".into(), anchor); w.insert("older".into(), json!(older)); w.insert("olderNext".into(), json!(""));
    w.insert("hasMore".into(), json!(has_older)); w.insert("remaining".into(), json!(remaining)); w.insert("newer".into(), json!(newer));
    w.insert("total".into(), json!(remaining + ids.len() as u64 + newer)); w.insert("partial".into(), json!(partial));
    w.insert("historyUnits".into(), json!(units(&es, &rs))); w.insert("messageIds".into(), json!(messages)); w.insert("contextMessages".into(), json!(context));
    if let Some(d) = &page.display {
        w.insert("remaining".into(), json!(d.remaining));
        w.insert("newer".into(), json!(d.newer));
        w.insert("total".into(), json!(d.total));
    }
    Some(Value::Object(w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::{DisplayCounts, Model}, store::Store};
    #[test] fn activity_preview_borrows_one_complete_block() {
        for n in 508..=513 {
            for tail in ["", "a", "é", "行", "🚀"] {
                let text = format!("{}{tail}", "a".repeat(n));
                let first = preview(&text);
                let expected = if text.len() <= 512 { text.len() } else { n.min(512) };
                assert_eq!(first, &text[..expected]);
                assert_eq!(first.len() < text.len(), text.len() > PREVIEW_BYTES);
            }
        }
        let long = "🚀".repeat(262144);
        let first = preview(&long);
        assert_eq!(first.len(), 512);
        assert_eq!(first.as_ptr(), long.as_ptr());
    }
    #[test] fn fold_choices_respect_utf8_boundaries() {
        let mut p = json!({"action":"fold","value":"🚀行","session":{"info":{"fold:行":"1"}}});
        assert!(fold_choice(&p, "行"));
        p["value"] = json!("0行");
        assert!(!fold_choice(&p, "行"));
    }
    #[test] fn context_stops_after_the_latest_visible_pair() {
        let msg = |id: &str, role: &str, private| E { id: id.into(), msg: true, role: role.into(),
            kind: String::new(), text: "hello".into(), private };
        let rows = [msg("older", "user", false), msg("ask", "user", false),
            msg("internal", "user", true), msg("reply", "assistant", false)];
        let mut visits = 0;
        let ids = latest(rows.iter().rev().inspect(|_| visits += 1));
        assert_eq!(ids, ["reply", "ask"]);
        assert_eq!(visits, 3);
    }
    #[test] fn display_page_keeps_messages_and_fold_identity_across_checkpoint_and_append() {
        let p = crate::plat::tmp::file("model", "folds.jsonl");
        let mut log = String::new();
        for i in 1..=40 {
            log.push_str(&format!(r#"{{"$":"MessagePosted","thread":"t","msg":"m{i}","role":"user","text":"hello","at":{i}}}
"#));
        }
        for i in 1..=80 {
            let (tone, kind) = match i { 2 => ("step", "design"), 3 => ("info", "steer"), 4 | 5 => ("thinking", "thinking"), _ => ("tool", "shell") };
            log.push_str(&format!(r#"{{"$":"ActivityLogged","thread":"t","act":"a{i}","tone":"{tone}","kind":"{kind}","summary":"read","at":100}}
"#));
        }
        std::fs::write(&p, log).unwrap();
        let store = Store::open(&p).unwrap();
        let model = Model::build(&store).unwrap();
        let (_, initial) = model.display_snap("t", 0).pick(32);
        assert_eq!(initial.ids.len(), 112);
        assert_eq!(initial.ids.last(), Some(&9));
        assert_eq!(initial.display, Some(DisplayCounts { remaining: 8, newer: 0, total: 40 }));
        assert!(model.save(&store).unwrap());
        let mut reopened = Model::open(&store).unwrap();
        let line = r#"{"$":"ActivityLogged","thread":"t","act":"a81","tone":"tool","kind":"shell","summary":"read"}"#;
        store.append(line).unwrap();
        reopened.apply_line(121, line);
        let (_, next) = reopened.display_snap("t", 0).pick(32);
        assert_eq!(next.ids[1..], initial.ids);
        assert_eq!(next.display, initial.display);
        let (_, older) = reopened.display_snap("t", 25).pick(32);
        assert_eq!(older.display, Some(DisplayCounts { remaining: 0, newer: 16, total: 40 }));
        assert_eq!(older.ids.len(), 24);
        let page = Model::hydrate_page(&store, next).unwrap();
        let win = window(&page, &[], "epoch", 0, &json!({"target":{}})).unwrap();
        assert_eq!(win["total"], 40);
        assert_eq!(win["remaining"], 8);
        assert_eq!(win["historyUnits"].as_array().unwrap().last().unwrap(), "fold:a1");
        assert_eq!(win["messageIds"].as_array().unwrap().len(), 32);
    }

    /// Bot.private (Nov 10, Bub's chat on the phone): in a bot's conversation a launched thread's report is no message of the window; elsewhere it is
    #[test] fn a_bots_window_leaves_out_what_the_hub_hands_the_bot() {
        let m = |ord: u64, id: &str, role: &str, text: &str| Row { seq: ord, ord, id: id.into(), thread: "bub".into(), src: String::new(), kind: "msg", role: role.into(), akind: String::new(), text: text.into(), at: 1700000000 + ord };
        let report = "[Backplane] Launched thread \"Always-on hub\" (t9) completed:\n\nBub: the prep is done.\n\n**Prep**\n- `bp-hub` is up";
        let rows = vec![m(1, "u1", "user", "move the hub to the Boat"), m(2, "a1", "assistant", "On it."), m(3, "t:t9:lr-r1", "user", report),
            m(4, "n1", "system", "[Backplane] Watched work \"build\" ended: exit 0"), m(5, "a2", "assistant", "The Boat is ready; say GO.")];
        let page = Page { display: None, ids: (1..=5).rev().collect(), below: 0, above: 0, rows };
        let ids = |w: &Value| w["messageIds"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect::<Vec<_>>();
        let bot = window_in(&page, &[], "e", 0, &json!({"target":{}}), true).unwrap();
        assert_eq!(ids(&bot), ["u1", "a1"], "the reply to the report is private too (Bot.backend): {bot}");
        assert_eq!(bot["contextMessages"], json!(["a1", "u1"]), "the person's prompt is theirs, not the report");
        let plain = window_in(&page, &[], "e", 0, &json!({"target":{}}), false).unwrap();
        assert_eq!(ids(&plain), ["u1", "a1", "t:t9:lr-r1", "a2"], "a thread that is no bot's keeps its reports");
    }
}
