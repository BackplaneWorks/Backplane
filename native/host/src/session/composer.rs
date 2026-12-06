//! The composer's actions in Rust, as pure functions over the request's session (serde Values, no
//! Session type), returning the patch to merge into the session and the commands for the client. `send` always answers: what cannot go says why (`say`) and the draft stays.
//! Ported: `draft`, `send` to a thread or a bot's, attachments, replies, `/btw` `/give` `/secret` `/intent`, the card's Edit (`fab-edit`), a bounded draft's refusal.
//! Commands beyond the hub's own (`send`): `compose` puts text in the composer, `say` shows one line (`tone` "note": not an error).
use serde_json::{json, Map, Value};

#[path = "mention.rs"] pub mod mention;

pub struct ActOut { pub session_patch: Value, pub cmds: Vec<Value> }

/// Att.nonblank: a thread's attachments, one path per line, blank lines gone.
pub fn att_paths(text: &str) -> Vec<String> { text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect() }

/// Rto.block: a reply is kept in the person's message itself, ahead of what they wrote: the quote is counted, never searched for.
pub fn reply_block(id: &str, quote: &str) -> String {
    let q: String = quote.chars().take(2000).collect();
    format!("<in_reply_to msg={id} chars={}>\n{q}\n</in_reply_to>", q.chars().count())
}
/// Rto.of: a message text split into (the message replied to, its quote, the body); None when it has no such block.
pub fn reply_split(text: &str) -> Option<(String, String, String)> {
    let rest = text.strip_prefix("<in_reply_to msg=")?;
    let (id, rest) = rest.split_once(" chars=")?;
    let (n, rest) = rest.split_once(">\n")?;
    let n: usize = n.parse().ok()?;
    let quote: String = rest.chars().take(n).collect();
    if quote.chars().count() != n { return None }
    let after = rest[quote.len()..].strip_prefix("\n</in_reply_to>")?;
    let body = after.strip_prefix("\n\n").unwrap_or_else(|| after.trim_start_matches('\n'));
    Some((id.to_string(), quote, body.to_string()))
}

/// Draft.safe: the thread ids a draft may be kept for (not a scratch key).
fn safe(id: &str) -> bool { !id.is_empty() && !id.starts_with('@') }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn draft_of<'a>(session: &'a Value, key: &str) -> &'a str { session["drafts"][key].as_str().unwrap_or("") }

/// A word typed with a sigil or `/` is a popup in play: the helper's Refs.want / Skills.want decide what that asks for.
#[allow(dead_code)] fn popup_word(text: &str) -> bool { matches!(super::slash::token(text).chars().next(), Some('/' | '$' | '@' | '>' | '%' | '#')) }

/// Ui.act "draft": the selected thread's draft set, the host asked to keep it (Draft.keep).
pub fn draft(hub: &str, session: &Value, value: &str) -> Option<ActOut> {
    let sel = s(session, "sel");
    // A word with a sigil (`@ > % # $ /`) is only text here: its popup rows came from helper (refs/skills fetch), which the GPUI hub does not run; asking it answered
    // PRESENTER_UNAVAILABLE on every keystroke. The slash commands are still offered (fields), the draft is kept as typed.
    let mut cmds = vec![];
    if safe(sel) { cmds.push(json!({"type": "keep", "thread": format!("{hub}|{sel}"), "text": value})) }
    Some(ActOut { session_patch: json!({"drafts": { sel: value }}), cmds })
}

/// The facts of the thread and the setting a send needs, read from the model by the caller.
pub struct SendCtx<'a> { pub hub: &'a str, pub cid: &'a str, pub now_s: u64, pub bot_thread: bool, pub bot: Option<String>, pub binding: Option<String> }

/// Accounts.rpc.params: a request about a thread bound to a named account carries that binding's setting text first (`accountBinding`), any other copy of the key dropped.
pub fn bind(p: Value, binding: Option<&str>) -> Value {
    let Some(b) = binding else { return p };
    let Value::Object(o) = p else { return p };
    if !o.contains_key("thread") { return Value::Object(o) }
    let mut out = Map::new(); out.insert("accountBinding".into(), json!(b));
    for (k, v) in o { if k != "accountBinding" { out.insert(k, v); } }
    Value::Object(out)
}

/// Ui.msg_id: "c" ++ cid ++ now ++ "-" ++ rid.
pub fn msg_id(cid: &str, now_s: u64, rid: u64) -> String { format!("c{cid}{now_s}-{rid}") }

/// One line for the person; nothing else changes, so the draft stays as it is. Every refusal goes this way: a request the hub cannot run is never the person's only answer.
fn say(text: &str) -> ActOut { ActOut { session_patch: json!({}), cmds: vec![json!({"type": "say", "text": text})] } }
/// What the composer holds now: `keep` for the kept copy, `compose` for the box itself.
fn compose(hub: &str, sel: &str, text: &str) -> Vec<Value> { vec![json!({"type": "keep", "thread": format!("{hub}|{sel}"), "text": text}), json!({"type": "compose", "thread": sel, "text": text})] }
/// The composer's own commands, none of them ever a message: `(word, the Send button's label, what it does)`. The clients match a draft against these (`command_is`).
pub const WORDS: [(&str, &str, &str); 8] = [("/btw", "Ask", super::slash::OWN[0].1), ("/give", "Give", super::slash::OWN[1].1), ("/secret", "Send", super::slash::OWN[2].1), ("/intent", "Save", "Save this project's intent"), ("/settle", "Settle", super::slash::OWN[3].1),
    ("/mission", "Mission", super::slash::OWN[4].1), ("/project", "Create", super::slash::OWN[6].1), ("/new-project", "Create", super::slash::OWN[7].1)];
/// The same table as data, for the phones (`hello.commands`) and the desktop (`thread.commands`).
pub fn words() -> Value { Value::Array(WORDS.iter().map(|(w, l, d)| json!({"word": w, "label": l, "desc": d})).collect()) }
/// A draft read as one of the composer's commands, and what follows the word.
#[derive(Debug, PartialEq)] pub enum Word { Btw(String), Give, Secret(String), Intent(String), Settle, Mission(String), Project(String) }
pub fn word_of(draft: &str) -> Option<Word> {
    let rest = |w: &str| draft.trim().get(w.len()..).unwrap_or("").trim().to_string();
    // Sbox.is, Intent.is, Give.is, Btw.is, in the order Ui.send asks them
    if command_is(draft, "/secret") { return Some(Word::Secret(super::slash::token(&rest("/secret")).to_string())) }
    if command_is(draft, "/intent") { return Some(Word::Intent(rest("/intent"))) }
    if command_is(draft, "/give") { return Some(Word::Give) }
    if command_is(draft, "/btw") { return Some(Word::Btw(rest("/btw"))) }
    if command_is(draft, "/settle") { return Some(Word::Settle) }
    if command_is(draft, "/mission") { return Some(Word::Mission(rest("/mission"))) }
    for w in ["/project", "/new-project"] { if command_is(draft, w) { return Some(Word::Project(rest(w))) } }
    None
}

/// `/project <folder> [first message]`: what follows the word, as (the folder, the first message). The folder is the first word, or a "quoted"
/// path with spaces in it; the rest is the new thread's first message. Ok(None): no folder given (the Add project dialog opens instead).
/// The folder itself is taken as `project.new` takes it (commands/fs.rs): a bare name is under the home folder, where the Add project
/// dialog starts (`picker-open`: "~/"), and `~/x` or an absolute path is used as given.
pub fn project_args(rest: &str) -> Result<Option<(String, String)>, String> {
    let rest = rest.trim();
    if rest.is_empty() { return Ok(None) }
    let (path, text) = if let Some(q) = rest.strip_prefix('"') {
        match q.split_once('"') { Some((p, t)) => (p.to_string(), t.trim().to_string()), None => return Err("The folder's closing quote is missing.".into()) }
    } else { match rest.split_once(char::is_whitespace) { Some((p, t)) => (p.to_string(), t.trim().to_string()), None => (rest.to_string(), String::new()) } };
    project_folder_ok(&path)?;
    Ok(Some((path, text)))
}
/// `/project <address> [first message]`: a repository's address (a URL, `git@host:...`, `host.tld/o/r`: never `owner/repo`, which is a folder
/// here) and the rest; None when the first word is no address.
pub fn clone_args(rest: &str) -> Option<(String, String)> {
    let rest = rest.trim();
    let (first, text) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
    crate::commands::clone::parse_address(first).map(|_| (first.to_string(), text.to_string()))
}
/// Np.name: a folder the command can make. Never a control character, a `.` or `..` part; a bare name (no folder before it) holds none of
/// the characters a folder's name cannot have on some system (`< > : " | ? * \`) and is at most 255 bytes.
pub fn project_folder_ok(path: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("{path:?} cannot be a project's folder: {why}."));
    if path.is_empty() { return bad("no name") }
    if path.chars().any(char::is_control) { return bad("it holds a control character") }
    if path.split(['/', '\\']).any(|p| p == "..") { return bad("a path with .. in it") }
    let bare = !path.contains('/') && !path.contains('\\') && !path.starts_with('~');
    if bare {
        if path == "." { return bad("a name, not .") }
        if path.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')) { return bad("a name has none of < > : \" | ? *") }
        if path.len() > 255 { return bad("a name is at most 255 characters") }
    }
    Ok(())
}
/// Bound.refuse: a draft this view holds only bounded is never sent; `marker` starts with its size in bytes. A message's bound is 128 KB.
fn bound_says(marker: &str) -> String {
    let n: u64 = marker.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0);
    format!("This draft is {} KB. A message can be at most 128 KB.", n.div_ceil(1024))
}
pub const BTW_EMPTY: &str = "Type your question after /btw.";
/// Intent.edit: what Edit puts in the composer: `/intent` and the text to change, the template for a project with none.
pub fn intent_edit(intent: &str) -> String { format!("/intent\n{}", if intent.trim().is_empty() { "# Goal\n\n# Parts\n\n# Notes\n" } else { intent }) }

/// Intent.borrow, Intent.borrowed: Edit borrows the composer. The conversation's draft is kept once, also when Edit is pressed again before Save.
fn intent_borrow(hub: &str, session: &Value, sel: &str) -> ActOut {
    let d = &session["drafts"]; let current = draft_of(session, sel);
    let text = intent_edit(s(&session["info"], &format!("fab.intent:{sel}")));
    let mut drafts = Map::new(); drafts.insert(sel.to_string(), json!(text));
    if !(s(d, &format!("@intent.edit:{sel}")) == "1" && command_is(current, "/intent")) {
        // a bare `/intent` typed to get here is the command, not a draft to come back to
        drafts.insert(format!("@intent.draft:{sel}"), json!(if word_of(current).is_some() { "" } else { current })); drafts.insert(format!("@intent.edit:{sel}"), json!("1"));
    }
    let mut cmds = compose(hub, sel, &text); cmds.push(json!({"type": "focus", "id": "composer"}));
    ActOut { session_patch: json!({"drafts": drafts}), cmds }
}

/// A command of the composer run: the side question and the secret box leave the composer at once; a hand-off or a save keeps its text until the hub said yes (the reply empties it), so a refusal loses nothing.
fn run(cx: &SendCtx, session: &Value, sel: &str, w: Word) -> ActOut {
    let rid = session["rid"].as_u64().unwrap_or(0);
    let req = |m: &str, p: Value| json!({"type": "send", "hub": cx.hub, "text": json!({"id": rid, "m": m, "p": p}).to_string()});
    match w {
        Word::Btw(q) if q.is_empty() => say(BTW_EMPTY),
        Word::Btw(q) => {
            let mut drafts = Map::new(); drafts.insert(sel.to_string(), json!("")); drafts.insert(format!("@btw:{sel}"), json!(q)); drafts.insert(format!("@btw.a:{sel}"), json!(""));
            let mut cmds = compose(cx.hub, sel, ""); cmds.push(req("thread.btw", json!({"thread": sel, "q": q})));
            ActOut { session_patch: json!({"rid": rid + 1, "drafts": drafts}), cmds }
        }
        // settles the thread (its turn, work, tasks and locks stop with it); the composer is emptied at once
        Word::Settle => { let mut drafts = Map::new(); drafts.insert(sel.to_string(), json!("")); let mut cmds = compose(cx.hub, sel, ""); cmds.push(req("thread.settle", json!({"thread": sel}))); ActOut { session_patch: json!({"rid": rid + 1, "drafts": drafts}), cmds } }
        // opt-in Mission Mode for this thread: `/mission` or `/mission on` turns it on, `/mission off` or `/mission clear` turns it off,
        // and `/mission <brief>` turns it on with an optional starting brief
        Word::Mission(text) => {
            let off = text.eq_ignore_ascii_case("off") || text.eq_ignore_ascii_case("clear");
            let brief = if off || text.eq_ignore_ascii_case("on") { String::new() } else { text };
            let mut drafts = Map::new(); drafts.insert(sel.to_string(), json!(""));
            let mut cmds = compose(cx.hub, sel, ""); cmds.push(req("thread.mission", json!({"thread": sel, "on": !off, "text": brief})));
            ActOut { session_patch: json!({"rid": rid + 1, "drafts": drafts}), cmds }
        }
        Word::Give => ActOut { session_patch: json!({"rid": rid + 1}), cmds: vec![req("bots.give", json!({"thread": sel, "text": draft_of(session, sel).trim()}))] },
        Word::Secret(name) => ActOut { session_patch: json!({"drafts": {sel: "", "@sbox": if name.is_empty() { "+" } else { name.as_str() }, "@sbox.th": sel, "@sbox.err": "", "@f.sname": name}}), cmds: compose(cx.hub, sel, "") },
        // `/intent` alone has nothing to save, and saving nothing would empty the file: it opens the intent to edit
        Word::Intent(body) if body.is_empty() => intent_borrow(cx.hub, session, sel),
        Word::Intent(body) => ActOut { session_patch: json!({"rid": rid + 1}), cmds: vec![req("fab.intent", json!({"thread": sel, "text": body}))] },
        // `/project <repository address> [first message]`: the Add project dialog on Clone from git, at its destination step (commands/clone)
        Word::Project(rest) if clone_args(&rest).is_some() => {
            let (repo, text) = clone_args(&rest).unwrap_or_default();
            // (`@proj.text` empty: the dialog proposes where it goes, present/picker.rs)
            let mut drafts = Map::new(); drafts.insert(sel.to_string(), json!(""));
            for (k, v) in [("@proj.open", "1"), ("@proj.mode", "clone"), ("@proj.text", ""), ("@proj.clone", repo.as_str()), ("@proj.first", text.as_str()), ("@proj.job", ""), ("@proj.err", ""), ("@proj.nothread", ""), ("@menu", "")] { drafts.insert(k.into(), json!(v)); }
            ActOut { session_patch: json!({"drafts": drafts}), cmds: compose(cx.hub, sel, "") }
        }
        Word::Project(rest) => match project_args(&rest) {
            Err(e) => say(&e),
            // `/project` alone: the Add project dialog, as its button opens it (commands/actions.rs `picker-open`); the client focuses its field
            Ok(None) => { let mut drafts = Map::new(); drafts.insert(sel.to_string(), json!("")); for (k, v) in [("@proj.open", "1"), ("@proj.text", "~/"), ("@proj.err", ""), ("@proj.clone", ""), ("@menu", "")] { drafts.insert(k.into(), json!(v)); }
                ActOut { session_patch: json!({"drafts": drafts}), cmds: compose(cx.hub, sel, "") } }
            // made as the dialog's Create makes it (`project.new`), its first thread selected by the reply (Made.want); `empty`: an empty folder that is there is
            // used, one with files in it refused (the client offers Add project on it); `text`: that thread's first message. The draft stays until the reply.
            Ok(Some((path, text))) => {
                let at = format!("{}|{}", s(&session["info"], "local.machine"), s(&session["info"], "local.generation"));
                ActOut { session_patch: json!({"rid": rid + 1, "drafts": {"@want.new": rid.to_string(), "@want.new.at": at}}), cmds: vec![req("project.new", json!({"path": path, "empty": true, "text": text}))] }
            }
        },
    }
}

/// `thread.btw`: the side question of this thread and its answer, until closed (Btw.text).
pub fn btw_json(session: &Value, thread: &str) -> Value {
    let q = s(&session["drafts"], &format!("@btw:{thread}")); if q.is_empty() { return Value::Null }
    let a = s(&session["drafts"], &format!("@btw.a:{thread}"));
    json!({"q": q, "a": if a.is_empty() { "Thinking…" } else { a }})
}
/// Btw.answer: an answer that came back empty says where the model is chosen.
pub fn btw_answer(a: &str) -> String { let a = a.trim(); if a.is_empty() { "No answer came back (Settings, Agents: the model it asks).".into() } else { a.to_string() } }
/// `thread.secretBox`: the masked box of this thread: one opened here (`/secret`), else the first of the agents' requests in it (`asks`: `(name, purpose, thread)`).
/// No value is ever here: the field is the app's own, and Save goes straight to the hub (`secret.set`).
pub fn secret_box(session: &Value, thread: &str, title: &str, asks: &[(String, String, String)]) -> Value {
    let d = &session["drafts"];
    let (open, err) = (s(d, "@sbox"), s(d, "@sbox.err"));
    let pack = |name: &str, purpose: &str, fresh: bool, ask: bool| json!({"name": name, "purpose": purpose, "who": title, "thread": thread, "fresh": fresh, "ask": ask, "err": err,
        "save": format!("{name}\u{1f}{purpose}\u{1f}{thread}")});
    if !open.is_empty() && s(d, "@sbox.th") == thread {
        let asked = asks.iter().find(|(n, ..)| n == open);
        return pack(if open == "+" { "" } else { open }, asked.map_or(s(d, "@f.spurpose"), |a| a.1.as_str()), open == "+", asked.is_some());
    }
    match asks.iter().find(|a| a.2 == thread) { Some((n, p, _)) => pack(n, p, false, true), None => Value::Null }
}

/// Ui.act "send": the plain draft of the selected thread sent as `turn.start` (mode "steer": Follow.mode), the draft and its companions emptied, the request kept in the outbox.
/// A draft that is a command of the composer runs as that command. Never None: this is the person pressing Send, and there is no one else to answer them.
pub fn send(cx: &SendCtx, session: &Value) -> Option<ActOut> {
    let sel = s(session, "sel");
    let body = draft_of(session, sel).trim();
    let d = &session["drafts"];
    if !s(d, "@draft.bound").is_empty() { return Some(say(&bound_says(s(d, "@draft.bound")))) }
    // Att.join: what was written, then one `[attachment: path]` line per attachment
    let atts: Vec<String> = att_paths(s(d, &format!("@att:{sel}")));
    let lines = atts.iter().map(|p| format!("[attachment: {p}]")).collect::<Vec<_>>().join("\n");
    let text = if atts.is_empty() { body.to_string() } else if body.is_empty() { lines } else { format!("{body}\n\n{lines}") };
    // Rpl: Reply on a message keeps its id (`@reply:<thread>`) and its text (`@reply.full:<thread>`); the send puts the quote ahead of the body, the clients show only the body
    let (reply_id, reply_full) = (s(d, &format!("@reply:{sel}")), s(d, &format!("@reply.full:{sel}")));
    let text = if !text.is_empty() && !reply_id.is_empty() && !reply_full.is_empty() { format!("{}\n\n{text}", reply_block(reply_id, reply_full)) } else { text };
    let text = text.as_str();
    if text.is_empty() { return Some(ActOut { session_patch: json!({}), cmds: vec![] }) } // Ui.send.k: nothing typed sends nothing
    // no thread open: `/project` and `/new-project` need none (the desktop starts a chat with any other text, screens/projects.rs `no_thread_send`)
    if sel.is_empty() { if let Some(w @ Word::Project(_)) = word_of(body) { return Some(run(cx, session, sel, w)) } }
    if sel.is_empty() || !safe(sel) { return Some(say("Open a thread first: this has nowhere to go yet.")) }
    if let Some(w) = word_of(body) { return Some(run(cx, session, sel, w)) }
    if cx.bot_thread && cx.bot.is_none() { return Some(say("This bot's thread is not ready, so nothing was sent. Your text is still here.")) }
    let rid = session["rid"].as_u64().unwrap_or(0);
    // Rpc.text: {"id":rid,"m":"turn.start","p":{thread,text,msg,mode}} in this key order
    // a bot's thread is talked to as the bot (Bots.say: its wake, its memory, the star count); the thread's account is the bot's own
    let (m, p) = match &cx.bot { Some(b) => ("bots.say", json!({"bot": b, "text": text, "msg": msg_id(cx.cid, cx.now_s, rid)})), None => ("turn.start", bind(json!({"thread": sel, "text": text, "msg": msg_id(cx.cid, cx.now_s, rid), "mode": "steer"}), cx.binding.as_deref())) };
    let request = format!("{{\"id\":{rid},\"m\":\"{m}\",\"p\":{}}}", serde_json::to_string(&p).ok()?);
    let mut drafts = Map::new();
    for k in [sel.to_string(), format!("@att:{sel}"), format!("@reply:{sel}"), format!("@reply.q:{sel}"), format!("@reply.full:{sel}")] { drafts.insert(k, json!("")); }
    // Draft.intent.clear: ordinary text sent over an intent edit ends it
    if s(d, &format!("@intent.edit:{sel}")) == "1" { for k in [format!("@intent.edit:{sel}"), format!("@intent.draft:{sel}")] { drafts.insert(k, json!("")); } }
    let mut outbox = Map::new(); outbox.insert(rid.to_string(), json!(request));
    Some(ActOut {
        session_patch: json!({"rid": rid + 1, "drafts": drafts, "outbox": outbox}),
        cmds: vec![json!({"type": "keep", "thread": format!("{}|{sel}", cx.hub), "text": ""}), json!({"type": "send", "hub": cx.hub, "text": request}), json!({"type": "scroll"})],
    })
}

/// Refs.blank: only spaces and 9..13 (the composer asks this of a pasted draft on every render, stopping at the first other character).
fn blank(t: &str) -> bool { t.chars().all(|c| c == ' ' || ('\u{9}'..='\u{d}').contains(&c)) }

/// Btw.is / Give.is / Intent.is: the draft is the command `w` (`/btw`, `/give`, `/intent`): the word alone (leading and trailing blanks aside), or `w ` / `w\n` first.
pub fn command_is(draft: &str, w: &str) -> bool {
    let lead = draft.trim_start_matches(|c| c == ' ' || ('\u{9}'..='\u{d}').contains(&c));
    (lead.starts_with(w) && blank(&lead[w.len()..])) || draft.starts_with(&format!("{w} ")) || draft.starts_with(&format!("{w}\n"))
}

/// The composer's rows for a slash command being typed at `caret` (Composer.slash: `Slash.local`: the commands whose name starts with what follows the `/`, the first marked): `{name, desc, on}`.
pub fn slash_rows_at(claude: bool, draft: &str, caret: usize) -> Value {
    prof!("slash.rows");
    if !super::slash::typing_at(draft, caret) { return json!([]) }
    let q = super::slash::token_at(draft, caret).strip_prefix('/').unwrap_or("");
    Value::Array(super::slash::cmds(claude, q).iter().enumerate().map(|(i, (n, a))| json!({"name": n, "desc": a, "on": i == 0})).collect())
}

/// The composer's rows for a slash command being typed (caret at end).
pub fn slash_rows(claude: bool, draft: &str) -> Value { slash_rows_at(claude, draft, draft.len()) }

/// Read the composer's per-thread caret offset from `session["drafts"]["@caret:<thread>"]`, defaulting to `draft.len()`.
pub fn caret_of(session: &Value, thread: &str, draft: &str) -> usize {
    if thread.is_empty() { return draft.len() }
    let raw = s(&session["drafts"], &format!("@caret:{thread}"));
    let c = raw.trim().parse::<usize>().unwrap_or(draft.len());
    super::slash::clamp_caret(draft, c)
}

/// Composer.of for the thread view at `caret`: `{draft, skills, send, sendAct}`.
pub fn fields_at(draft: &str, caret: usize, running: bool, attaching: bool, claude: bool, own_skills: &Value, lang: &str) -> Option<Value> {
    if !matches!(lang, "" | "en") { return None }
    // Follow.stop: Stop while a turn runs and nothing is typed or attached
    let stop = running && blank(draft) && !attaching;
    // the command's own word (WORDS: Ask, Give, Save, Settle, Create...), the one the phones read from `hello.commands`
    let label = if stop { "Stop" } else if let Some((_, l, _)) = WORDS.iter().find(|(w, ..)| command_is(draft, w)) { l } else if running { "Steer" } else { "Send" };
    let skills = if super::slash::typing_at(draft, caret) { slash_rows_at(claude, draft, caret) } else { own_skills.clone() };
    Some(json!({"draft": draft, "skills": skills, "send": label, "sendAct": if stop { "interrupt" } else { "send" }}))
}

/// Composer.of for the thread view (caret at end).
pub fn fields(draft: &str, running: bool, attaching: bool, claude: bool, own_skills: &Value, lang: &str) -> Option<Value> {
    fields_at(draft, draft.len(), running, attaching, claude, own_skills, lang)
}

/// What the model knows about the selected thread that a send needs: the presenter implements it over its metadata projection.
/// How many queued rows show above the composer; the rest are counted (0.14's Qu.shown).
pub const QUEUE_SHOWN: usize = 4;
/// The thread's queue above the composer (0.14's Qu.*): the person's messages waiting for the agent (queued while a turn runs, held after a stop or a restart) and
/// handed-over context (a fork's start, a provider switch: it goes with the next message and can only be removed). A row is `{msg, tag, text, buttons}`;
/// a row's buttons are composer actions (`act`): q-steer (Steer into the running turn, else Send it alone), q-edit (back into the draft), q-up, q-remove, and on the
/// first row of an idle thread q-resume (all of them, as one turn). `queue` is the hub's (State.queue), oldest first. Returns the thread's `queue` (the rows) and
/// `queued` (the rows not shown, "2 more", else "").
pub fn queue_json(queue: &[(String, String)], running: bool) -> (Value, Value) {
    let first_line = |t: &str| t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect::<String>();
    let b = |label: &str, action: &str, value: String| json!({"label": label, "action": action, "value": value});
    let mut first_msg = true;
    let rows: Vec<Value> = queue.iter().enumerate().take(QUEUE_SHOWN).map(|(i, (msg, text))| {
        if msg.starts_with("handoff:") {
            let t = text.get(12..).unwrap_or("");
            return json!({"msg": msg, "tag": "Context", "text": format!("{} (goes with the next message)", first_line(t)), "buttons": [b("Remove", "q-remove", msg.clone())]});
        }
        let mut buttons = vec![];
        if first_msg && !running { buttons.push(b("Resume", "q-resume", String::new())) }
        first_msg = false;
        buttons.push(b(if running { "Steer" } else { "Send" }, "q-steer", msg.clone()));
        buttons.push(b("Edit", "q-edit", format!("{msg}\u{1f}{text}")));
        if i > 0 { buttons.push(b("Up", "q-up", format!("{msg}\u{1f}{}", i - 1))) }
        buttons.push(b("Remove", "q-remove", msg.clone()));
        json!({"msg": msg, "tag": if running { "Queued" } else { "Held" }, "text": first_line(text), "buttons": buttons})
    }).collect();
    let more = queue.len().saturating_sub(QUEUE_SHOWN);
    (Value::Array(rows), json!(if more > 0 { format!("{more} more") } else { String::new() }))
}

/// The rows a thread's strip shows ahead of its queue that the hub's state does not hold: a thread elsewhere's messages that have not reached its machine
/// (net/farsend.rs registers its `rows_now` at startup; nothing when no machine can be linked).
pub static UNSENT: std::sync::OnceLock<fn(&str) -> Vec<Value>> = std::sync::OnceLock::new();
pub fn unsent_rows(thread: &str) -> Vec<Value> { UNSENT.get().map(|f| f(thread)).unwrap_or_default() }

pub trait Facts { fn bot_thread(&self, thread: &str) -> bool; /// the bot whose thread this is
    fn bot_of(&self, _thread: &str) -> Option<String> { None } fn account_params(&self, thread: &str) -> bool; /// the thread's named account binding, as its setting text (Accounts.owner); None when it has none (Accounts.named)
    fn account_binding(&self, _thread: &str) -> Option<String> { None }
    /// the thread's provider ("claude" when unknown)
    fn provider_of(&self, _thread: &str) -> String { "claude".into() }
    /// the newest message the person typed in the thread, whole (Retry.last); None when there is none
    fn last_person_text(&self, _thread: &str) -> Option<String> { None } }

/// The composer's actions as the presenter's action table calls them: `params` is the object the hub builds for a view request (`session`, `action`, `value`, `cid`, `hub`,
/// `now` in milliseconds). `draft`, `send` and `send-alt` (the other follow-up mode: Follow.mode answers "steer" for both); everything else, and every case not ported, is None.
pub fn act(params: &Value, facts: &dyn Facts) -> Option<ActOut> {
    let (session, hub) = (&params["session"], s(params, "hub"));
    match s(params, "action") {
        "draft" => draft(hub, session, s(params, "value")),
        // a queued row's buttons (queue_json): each a queue request about the open thread; Edit also puts the message back in the draft, after what is there
        "q-steer" | "q-remove" | "q-up" | "q-edit" | "q-resume" | "o-edit" | "o-remove" => {
            let sel = s(session, "sel"); if !safe(sel) { return None }
            let v = s(params, "value"); let (msg, rest) = v.split_once('\u{1f}').unwrap_or((v, ""));
            if msg.is_empty() && s(params, "action") != "q-resume" { return None }
            let (m, p) = match s(params, "action") {
                "q-steer" => ("queue.steer", json!({"thread": sel, "msg": msg})),
                "q-up" => ("queue.move", json!({"thread": sel, "msg": msg, "to": rest.parse::<u64>().ok()?})),
                "q-resume" => ("queue.resume", json!({"thread": sel})),
                // a message that has not reached the thread's machine (net/farsend.rs): taken out here, never asked of that machine
                "o-edit" | "o-remove" => ("outbox.remove", json!({"of": sel, "msg": msg})),
                _ => ("queue.remove", json!({"thread": sel, "msg": msg})),
            };
            let rid = session["rid"].as_u64().unwrap_or(0);
            let mut patch = json!({"rid": rid + 1});
            let mut cmds = vec![];
            if matches!(s(params, "action"), "q-edit" | "o-edit") {
                let text = rest;
                let d = draft_of(session, sel); let merged = if d.trim().is_empty() { text.to_string() } else { format!("{d}\n\n{text}") };
                patch["drafts"] = json!({ sel: merged });
                cmds.push(json!({"type": "keep", "thread": format!("{hub}|{sel}"), "text": merged})); cmds.push(json!({"type": "focus", "id": "composer"}));
            }
            cmds.push(json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": m, "p": p}).to_string()}));
            Some(ActOut { session_patch: patch, cmds })
        }
        // a popup row chosen (a reference, a `/command` or a `$skill`): the word being typed at `@caret:<sel>` becomes the row's word
        "skill" => {
            let sel = s(session, "sel"); let word = s(params, "value");
            if !safe(sel) { return None }
            if word.is_empty() { return Some(ActOut { session_patch: json!({}), cmds: vec![] }) } // Skills.pick found no row: nothing to complete (Ui.skill.k), and not an error
            let d = draft_of(session, sel);
            let caret = caret_of(session, sel, d);
            let caret_key = format!("@caret:{sel}");
            // the install row: choosing it asks (the draft's word becomes `$install?<url>`, whose row confirms); the confirm sends the install and drops the word
            if let Some(url) = word.strip_prefix("$install:") {
                let (text, next) = mention::complete_at(d, caret, &format!("$install?{url}"));
                let text = text.trim_end().to_string();
                let next = next.min(text.len());
                return Some(ActOut { session_patch: json!({"drafts": { sel: text, caret_key: next.to_string() }}), cmds: vec![json!({"type": "keep", "thread": format!("{hub}|{sel}"), "text": text})] });
            }
            if let Some((url, replace)) = word.strip_prefix("$install!").map(|u| (u, false)).or_else(|| word.strip_prefix("$replace!").map(|u| (u, true))) {
                let (ts, te) = mention::token_range_at(d, caret);
                let before = d[..ts].trim_end();
                let after = d[te..].trim_start();
                let text = if after.is_empty() { before.to_string() } else if before.is_empty() { after.to_string() } else { format!("{before} {after}") };
                let next = before.len().min(text.len());
                let req = json!({"id": session["rid"].as_u64().unwrap_or(0), "m": "skill.install", "p": {"url": url, "provider": facts.provider_of(sel), "replace": replace}});
                return Some(ActOut { session_patch: json!({"rid": session["rid"].as_u64().unwrap_or(0) + 1, "drafts": { sel: text, caret_key: next.to_string() }}), cmds: vec![json!({"type": "keep", "thread": format!("{hub}|{sel}"), "text": text}), json!({"type": "send", "hub": hub, "text": req.to_string()})] });
            }
            let (text, next) = mention::complete_at(d, caret, word);
            Some(ActOut { session_patch: json!({"drafts": { sel: text, caret_key: next.to_string() }}), cmds: vec![json!({"type": "keep", "thread": format!("{hub}|{sel}"), "text": text})] })
        }
        // Reply on a message: `<id>\u{1f}<its text>`; the composer shows the first line until reply-drop or the next send
        "reply" => {
            let sel = s(session, "sel");
            let (id, full) = s(params, "value").split_once('\u{1f}')?;
            if !safe(sel) || id.is_empty() || full.trim().is_empty() { return None }
            let first = full.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
            Some(ActOut { session_patch: json!({"drafts": {format!("@reply:{sel}"): id, format!("@reply.q:{sel}"): first, format!("@reply.full:{sel}"): full}}), cmds: vec![json!({"type": "focus", "id": "composer"})] })
        }
        "reply-drop" => {
            let sel = s(session, "sel"); if !safe(sel) { return None }
            Some(ActOut { session_patch: json!({"drafts": {format!("@reply:{sel}"): "", format!("@reply.q:{sel}"): "", format!("@reply.full:{sel}"): ""}}), cmds: vec![] })
        }
        // Esc on a popup (Ui.skill_close): the popup stays shut for this draft; the draft it was shut on is remembered (`@sk.off`), another edit opens it again
        "skill-close" => {
            let sel = s(session, "sel"); if !safe(sel) { return None }
            Some(ActOut { session_patch: json!({"drafts": {"@sk.off": draft_of(session, sel)}}), cmds: vec![] })
        }
        // the card above the composer put away (Btw.close)
        "btw-close" => {
            let sel = s(session, "sel"); if !safe(sel) { return None }
            Some(ActOut { session_patch: json!({"drafts": {format!("@btw:{sel}"): "", format!("@btw.a:{sel}"): ""}}), cmds: vec![] })
        }
        // the project card's Edit: the intent in the composer (Fab.act 1)
        "fab-edit" => { let sel = s(session, "sel"); if !safe(sel) { return None } Some(intent_borrow(hub, session, sel)) }
        // the secret box (Sbox.act). No action carries a value: Save is the app's own request, and these only open, shut and say why
        "secret-open-here" => {
            let sel = s(session, "sel"); if !safe(sel) { return None }
            let name = s(params, "value");
            Some(ActOut { session_patch: json!({"drafts": {"@sbox": if name.is_empty() { "+" } else { name }, "@sbox.th": sel, "@sbox.err": "", "@f.sname": name}}), cmds: vec![] })
        }
        "secret-shut" | "secret-sent" => Some(ActOut { session_patch: json!({"drafts": {"@sbox": "", "@sbox.th": "", "@sbox.err": "", "@f.sname": "", "@f.spurpose": ""}}), cmds: vec![] }),
        "secret-err" => Some(ActOut { session_patch: json!({"drafts": {"@sbox.err": s(params, "value")}}), cmds: vec![] }),
        "secret-dismiss" => {
            let rid = session["rid"].as_u64().unwrap_or(0);
            Some(ActOut { session_patch: json!({"rid": rid + 1, "drafts": {"@sbox": "", "@sbox.th": "", "@sbox.err": "", "@f.sname": ""}}),
                cmds: vec![json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "secret.dismiss", "p": {"name": s(params, "value")}}).to_string()})] })
        }
        // Retry (the head's button on a failed turn, 0.14's Retry.dispatch): the person's newest message there sent again, as `turn.start` marked `retry`
        // (a re-delivery, not a new prompt: the star nudge does not count it); a bot's thread is talked to as the bot, as Send does
        "retry" => {
            let sel = s(session, "sel"); if !safe(sel) { return None }
            let Some(text) = facts.last_person_text(sel).filter(|t| !t.trim().is_empty()) else { return Some(say("There is no message of yours in this thread to send again.")) };
            let rid = session["rid"].as_u64().unwrap_or(0);
            let msg = msg_id(s(params, "cid"), params["now"].as_u64().unwrap_or(0) / 1000, rid);
            let (m, p) = match facts.bot_of(sel) { Some(b) => ("bots.say", json!({"bot": b, "text": text, "msg": msg})), None => ("turn.start", bind(json!({"thread": sel, "text": text, "msg": msg, "mode": "steer", "retry": true}), facts.account_binding(sel).as_deref())) };
            let request = format!("{{\"id\":{rid},\"m\":\"{m}\",\"p\":{}}}", serde_json::to_string(&p).ok()?);
            let mut outbox = Map::new(); outbox.insert(rid.to_string(), json!(request));
            Some(ActOut { session_patch: json!({"rid": rid + 1, "outbox": outbox}), cmds: vec![json!({"type": "send", "hub": hub, "text": request}), json!({"type": "scroll"})] })
        }
        // the review bar's button (#1305): review mode off ("false", Allow edits) or back on ("true"), as the hub's `thread.review`
        "review-set" => {
            let sel = s(session, "sel"); if !safe(sel) { return None }
            let on = match s(params, "value") { "true" => true, "false" => false, _ => return None };
            let rid = session["rid"].as_u64().unwrap_or(0);
            let req = json!({"id": rid, "m": "thread.review", "p": {"thread": sel, "on": on}});
            Some(ActOut { session_patch: json!({"rid": rid + 1}), cmds: vec![json!({"type": "send", "hub": hub, "text": req.to_string()})] })
        }
        // a halt card's action (agents/halt.rs): `<act>|<do>` for the open thread, as the hub's `thread.halt`
        "halt" => {
            let sel = s(session, "sel"); if !safe(sel) { return None }
            let (act, what) = s(params, "value").split_once('|')?; if act.is_empty() || what.is_empty() { return None }
            let rid = session["rid"].as_u64().unwrap_or(0);
            let req = json!({"id": rid, "m": "thread.halt", "p": {"thread": sel, "act": act, "do": what}});
            Some(ActOut { session_patch: json!({"rid": rid + 1}), cmds: vec![json!({"type": "send", "hub": hub, "text": req.to_string()}), json!({"type": "scroll"})] })
        }
        "send" | "send-alt" => {
            let sel = s(session, "sel");
            send(&SendCtx { hub, cid: s(params, "cid"), now_s: params["now"].as_u64().unwrap_or(0) / 1000, bot_thread: facts.bot_thread(sel), bot: facts.bot_of(sel), binding: facts.account_binding(sel) }, session)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test] fn the_queue_shows_what_waits_with_its_buttons_and_counts_the_rest() {
        let q: Vec<(String, String)> = [("handoff:1", "[handed over]\nforked from x"), ("m1", "first ask\nmore"), ("m2", "second"), ("m3", "3"), ("m4", "4"), ("m5", "5")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let (rows, more) = queue_json(&q, false);
        let rows = rows.as_array().unwrap(); assert_eq!(rows.len(), QUEUE_SHOWN); assert_eq!(more, "2 more");
        let acts = |r: &Value| r["buttons"].as_array().unwrap().iter().map(|b| b["action"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!((rows[0]["tag"].as_str(), acts(&rows[0])), (Some("Context"), vec!["q-remove".to_string()]), "handed-over context can only be removed");
        assert!(rows[0]["text"].as_str().unwrap().ends_with("(goes with the next message)"));
        assert_eq!((rows[1]["tag"].as_str(), rows[1]["text"].as_str()), (Some("Held"), Some("first ask")));
        assert_eq!(acts(&rows[1]), ["q-resume", "q-steer", "q-edit", "q-up", "q-remove"], "the first message of an idle thread resumes them all"); assert_eq!(rows[1]["buttons"][1]["label"], "Send");
        assert_eq!(acts(&rows[2]), ["q-steer", "q-edit", "q-up", "q-remove"]); assert_eq!(rows[2]["buttons"][2]["value"], "m2\u{1f}1", "up: one place earlier");
        assert_eq!(rows[1]["buttons"][2]["value"], "m1\u{1f}first ask\nmore", "edit carries the whole text");
        let (rows, more) = queue_json(&q[1..3], true); assert_eq!(more, ""); assert_eq!((rows[0]["tag"].as_str(), rows[0]["buttons"][0]["label"].as_str()), (Some("Queued"), Some("Steer")), "while the turn runs: Steer, no Resume");
        assert_eq!(acts(&rows[0]), ["q-steer", "q-edit", "q-remove"], "the first has no Up");
        assert_eq!(queue_json(&[], false), (json!([]), json!("")));
    }
    #[test] fn a_queued_rows_buttons_are_queue_requests_and_edit_fills_the_draft() {
        struct Plain; impl Facts for Plain { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { false } }
        let s = json!({"sel": "t1", "rid": 5, "drafts": {"t1": "mine"}, "info": {}});
        let p = |a: &str, v: &str| json!({"session": s, "action": a, "value": v, "hub": "h"});
        let req = |o: &ActOut| serde_json::from_str::<Value>(o.cmds.last().unwrap()["text"].as_str().unwrap()).unwrap();
        let o = act(&p("q-steer", "m1"), &Plain).unwrap(); assert_eq!(req(&o), json!({"id": 5, "m": "queue.steer", "p": {"thread": "t1", "msg": "m1"}})); assert_eq!(o.session_patch["rid"], 6);
        assert_eq!(req(&act(&p("q-remove", "m1"), &Plain).unwrap())["m"], "queue.remove");
        assert_eq!(req(&act(&p("q-up", "m2\u{1f}0"), &Plain).unwrap())["p"], json!({"thread": "t1", "msg": "m2", "to": 0}));
        assert_eq!(req(&act(&p("q-resume", ""), &Plain).unwrap()), json!({"id": 5, "m": "queue.resume", "p": {"thread": "t1"}}));
        let o = act(&p("q-edit", "m1\u{1f}queued words"), &Plain).unwrap();
        assert_eq!(req(&o)["m"], "queue.remove"); assert_eq!(o.session_patch["drafts"]["t1"], "mine\n\nqueued words", "after what is in the draft");
        assert!(act(&p("q-steer", ""), &Plain).is_none()); assert!(act(&p("q-up", "m2\u{1f}x"), &Plain).is_none());
        // a message not yet at the thread's machine (net/farsend.rs): out of this hub's outbox, `of` so it is never sent on to that machine
        assert_eq!(req(&act(&p("o-remove", "m3"), &Plain).unwrap()), json!({"id": 5, "m": "outbox.remove", "p": {"of": "t1", "msg": "m3"}}));
        let o = act(&p("o-edit", "m3\u{1f}unsent words"), &Plain).unwrap();
        assert_eq!(req(&o)["m"], "outbox.remove"); assert_eq!(o.session_patch["drafts"]["t1"], "mine\n\nunsent words");
    }
    #[test] fn a_halt_cards_button_asks_the_hub_for_its_action() {
        struct Plain; impl Facts for Plain { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { false } }
        let p = |v: &str| json!({"session": {"sel": "t1", "rid": 3, "drafts": {}, "info": {}}, "action": "halt", "value": v, "hub": "h"});
        let o = act(&p("oom5-1|resume"), &Plain).unwrap();
        assert_eq!(serde_json::from_str::<Value>(o.cmds[0]["text"].as_str().unwrap()).unwrap(), json!({"id": 3, "m": "thread.halt", "p": {"thread": "t1", "act": "oom5-1", "do": "resume"}}));
        assert_eq!(o.session_patch["rid"], 4); assert!(act(&p("nobar"), &Plain).is_none()); assert!(act(&p("|resume"), &Plain).is_none());
    }
    #[test] fn the_review_bars_button_asks_the_hub_to_switch_review_mode() {
        struct Plain; impl Facts for Plain { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { false } }
        let p = |v: &str| json!({"session": {"sel": "t1", "rid": 3, "drafts": {}, "info": {}}, "action": "review-set", "value": v, "hub": "h"});
        let req = |v: &str| serde_json::from_str::<Value>(act(&p(v), &Plain).unwrap().cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(req("false"), json!({"id": 3, "m": "thread.review", "p": {"thread": "t1", "on": false}}));
        assert_eq!(req("true")["p"]["on"], true); assert!(act(&p("maybe"), &Plain).is_none());
    }
    #[test] fn a_reply_is_a_counted_block_the_clients_take_apart() {
        let b = reply_block("m1", "line one\nline two");
        let msg = format!("{b}\n\nmy answer");
        assert_eq!(reply_split(&msg), Some(("m1".into(), "line one\nline two".into(), "my answer".into())));
        assert_eq!(reply_split("plain"), None);
        assert_eq!(reply_split("<in_reply_to msg=m1 chars=99>\nshort\n</in_reply_to>\n\nx"), None, "a quote shorter than it says is not a block");
        let b = send(&SendCtx { hub: "h", cid: "c", now_s: 1, bot_thread: true, bot: Some("b1".into()), binding: None }, &json!({"sel": "t1", "rid": 2, "drafts": {"t1": "hi"}, "info": {}})).unwrap();
        assert!(b.cmds[1]["text"].as_str().unwrap().contains("\"m\":\"bots.say\"") && b.cmds[1]["text"].as_str().unwrap().contains("\"bot\":\"b1\""), "{:?}", b.cmds[1]);
        let cx = SendCtx { hub: "h", cid: "c", now_s: 1, bot_thread: false, bot: None, binding: None };
        let s = json!({"sel": "t1", "rid": 2, "drafts": {"t1": "ok", "@reply:t1": "m7", "@reply.q:t1": "hi", "@reply.full:t1": "hi there"}, "info": {}});
        let o = send(&cx, &s).unwrap();
        assert!(o.cmds[1]["text"].as_str().unwrap().contains(r"<in_reply_to msg=m7 chars=8>\nhi there\n</in_reply_to>\n\nok"), "{:?}", o.cmds[1]);
        assert_eq!(o.session_patch["drafts"]["@reply:t1"], "");
        let p = |a: &str, v: &str| json!({"session": s, "action": a, "value": v, "hub": "h"});
        struct Plain; impl Facts for Plain { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { false } }
        let r = act(&p("reply", "m9\u{1f}first\nsecond"), &Plain).unwrap();
        assert_eq!((r.session_patch["drafts"]["@reply:t1"].as_str(), r.session_patch["drafts"]["@reply.q:t1"].as_str()), (Some("m9"), Some("first")));
        assert_eq!(act(&p("reply-drop", ""), &Plain).unwrap().session_patch["drafts"]["@reply.full:t1"], "");
    }
    use super::*;
    // recorded by the JS hub (parity-960s/recA session-gpui): select, draft "hello parity", send
    fn session() -> Value { json!({"sel": "t1700000002-3", "rid": 2, "drafts": {"t1700000002-3": "hello parity", "@boot": ""}, "info": {}}) }
    #[test] fn a_plain_draft_is_kept_and_set() {
        let o = draft("http://127.0.0.1:3820", &session(), "hello parity").unwrap();
        assert_eq!(o.cmds, vec![json!({"type": "keep", "thread": "http://127.0.0.1:3820|t1700000002-3", "text": "hello parity"})]);
        assert_eq!(o.session_patch, json!({"drafts": {"t1700000002-3": "hello parity"}}));
    }
    #[test] fn a_scratch_selection_is_not_kept() { assert!(draft("h", &json!({"sel": "@x"}), "a").unwrap().cmds.is_empty()) }
    #[test] fn a_sigil_word_is_kept_like_any_text() {
        for v in ["/gi", "hi $sk", "see @bo", "to >th", "in %pr", "post #ro", "a ^b"] { assert!(draft("h", &session(), v).is_some(), "{v}") }
    }
    fn sent_method(o: &ActOut) -> Option<(String, Value)> {
        o.cmds.iter().find(|c| c["type"] == "send").map(|c| { let r: Value = serde_json::from_str(c["text"].as_str().unwrap()).unwrap(); (r["m"].as_str().unwrap().to_string(), r["p"].clone()) })
    }
    fn says(o: &ActOut) -> &str { o.cmds.iter().find(|c| c["type"] == "say").and_then(|c| c["text"].as_str()).unwrap_or("") }
    const T: &str = "t1700000002-3";
    fn cx() -> SendCtx<'static> { SendCtx { hub: "h", cid: "c", now_s: 1, bot_thread: false, bot: None, binding: None } }
    fn with(d: &str) -> Value { json!({"sel": T, "rid": 2, "drafts": {T: d}, "info": {}}) }
    #[test] fn the_composers_words_are_read_from_the_draft() {
        assert_eq!(word_of("/btw  why now \n"), Some(Word::Btw("why now".into()))); assert_eq!(word_of("/btw"), Some(Word::Btw("".into())));
        assert_eq!(word_of("/settle"), Some(Word::Settle)); assert_eq!(word_of(" /settle \n"), Some(Word::Settle)); assert_eq!(word_of("/settled"), None);
        assert_eq!(word_of("/give >x note"), Some(Word::Give)); assert_eq!(word_of("/secret"), Some(Word::Secret("".into()))); assert_eq!(word_of("/secret github-token"), Some(Word::Secret("github-token".into())));
        assert_eq!(word_of("/intent\n# Goal\nlamp"), Some(Word::Intent("# Goal\nlamp".into()))); assert_eq!(word_of("/compact"), None); assert_eq!(word_of("hi /btw"), None); assert_eq!(word_of("/btwx"), None);
    }
    #[test] fn slash_mission_toggles_and_takes_an_optional_brief() {
        assert_eq!(word_of("/mission"), Some(Word::Mission("".into())));
        assert_eq!(word_of("/mission Build a 4-layer board"), Some(Word::Mission("Build a 4-layer board".into())));
        assert_eq!(word_of("/missions"), None);
        for d in ["/mission", "/mission on", "/mission ON"] {
            let o = send(&cx(), &with(d)).unwrap();
            let (m, p) = sent_method(&o).unwrap();
            assert_eq!((m.as_str(), p["thread"].as_str(), p["on"].as_bool(), p["text"].as_str()), ("thread.mission", Some(T), Some(true), Some("")), "{d}");
            assert_eq!(o.session_patch["drafts"][T], "");
        }
        for d in ["/mission off", "/mission clear", "/mission OFF"] {
            let o = send(&cx(), &with(d)).unwrap();
            let (m, p) = sent_method(&o).unwrap();
            assert_eq!((m.as_str(), p["on"].as_bool(), p["text"].as_str()), ("thread.mission", Some(false), Some("")), "{d}");
        }
        let o = send(&cx(), &with("/mission 4-layer sensor board")).unwrap();
        let (m, p) = sent_method(&o).unwrap();
        assert_eq!((m.as_str(), p["on"].as_bool(), p["text"].as_str()), ("thread.mission", Some(true), Some("4-layer sensor board")));
        assert!(words().as_array().unwrap().iter().any(|w| w["word"] == "/mission" && w["label"] == "Mission"));
    }
    // `/project <address>`: Add project on Clone from git, at its destination step, the rest kept as the first message; owner/repo stays a folder
    #[test] fn slash_project_with_an_address_opens_clone_from_git() {
        if crate::commands::clone::parse_address("https://github.com/o/kit").is_none() { return } // screen-audit's build has no clone module (its stub takes no address)
        assert_eq!(clone_args("https://github.com/o/kit.git lay it out"), Some(("https://github.com/o/kit.git".into(), "lay it out".into())));
        assert_eq!(clone_args("git@github.com:o/kit.git"), Some(("git@github.com:o/kit.git".into(), "".into())));
        assert_eq!(clone_args("o/kit"), None); assert_eq!(clone_args("~/x hi"), None);
        let o = send(&cx(), &with("/project https://github.com/o/kit go")).unwrap(); let d = &o.session_patch["drafts"];
        assert_eq!((d["@proj.open"].as_str(), d["@proj.mode"].as_str(), d["@proj.clone"].as_str(), d["@proj.first"].as_str(), d[T].as_str()), (Some("1"), Some("clone"), Some("https://github.com/o/kit"), Some("go"), Some("")));
        assert!(o.cmds.iter().all(|c| c["type"] != "send"), "nothing is cloned until the person says where");
    }
    #[test] fn slash_project_reads_its_folder_and_first_message() {
        assert_eq!(word_of("/project ~/x Build a sensor puck"), Some(Word::Project("~/x Build a sensor puck".into()))); assert_eq!(word_of("/new-project puck"), Some(Word::Project("puck".into())));
        assert_eq!(word_of("/project"), Some(Word::Project("".into()))); assert_eq!(word_of("/projects"), None);
        assert_eq!(project_args(""), Ok(None));
        assert_eq!(project_args("~/x Build a sensor puck"), Ok(Some(("~/x".into(), "Build a sensor puck".into()))));
        assert_eq!(project_args("puck"), Ok(Some(("puck".into(), "".into()))));
        assert_eq!(project_args("/srv/boards/puck\nfirst line\nsecond"), Ok(Some(("/srv/boards/puck".into(), "first line\nsecond".into()))));
        assert_eq!(project_args("\"~/My Boards/puck\" go"), Ok(Some(("~/My Boards/puck".into(), "go".into()))));
        assert!(project_args("\"~/open").unwrap_err().contains("quote"));
        for bad in ["..", ".", "a:b", "x?", "~/a/../b", "a*"] { assert!(project_args(bad).is_err(), "{bad}") }
        assert!(project_args(&"n".repeat(256)).is_err()); assert!(project_args("C:\\work\\puck").is_ok(), "a Windows path keeps its colon");
    }
    #[test] fn slash_project_makes_the_project_or_opens_add_project() {
        let o = send(&cx(), &with("/project ~/x Build a sensor puck")).unwrap();
        let (m, p) = sent_method(&o).unwrap(); assert_eq!(m, "project.new"); assert_eq!(p, json!({"path": "~/x", "empty": true, "text": "Build a sensor puck"}));
        assert_eq!(o.session_patch["drafts"]["@want.new"], "2", "the reply's thread is selected"); assert!(o.session_patch["drafts"].get(T).is_none(), "the draft stays until the hub says yes");
        let o = send(&cx(), &with("/project")).unwrap(); let d = &o.session_patch["drafts"];
        assert!(sent_method(&o).is_none()); assert_eq!((d["@proj.open"].as_str(), d["@proj.text"].as_str(), d[T].as_str()), (Some("1"), Some("~/"), Some("")), "the Add project dialog, as its button opens it");
        let o = send(&cx(), &with("/new-project ..")).unwrap(); assert!(sent_method(&o).is_none()); assert!(says(&o).contains("cannot be a project's folder"), "{}", says(&o));
        assert!(words().as_array().unwrap().iter().any(|w| w["word"] == "/project" && w["label"] == "Create"));
        assert_eq!(fields("/project ~/x go", true, false, false, &json!([]), "").unwrap()["send"], "Create", "the button says what Send does");
        assert_eq!(slash_rows(false, "/pro")[0]["name"], "/project");
    }
    #[test] fn a_side_question_goes_to_the_hub_and_never_to_the_thread() {
        let o = send(&cx(), &with("/btw why")).unwrap();
        let (m, p) = sent_method(&o).unwrap(); assert_eq!((m.as_str(), p["q"].as_str(), p["thread"].as_str()), ("thread.btw", Some("why"), Some(T)));
        assert_eq!(o.session_patch["drafts"][format!("@btw:{T}")], "why"); assert_eq!(o.session_patch["drafts"][T], "", "the draft goes with it");
        assert!(o.cmds.iter().any(|c| c["type"] == "compose" && c["text"] == ""), "the box is emptied now, not when the answer comes");
        assert_eq!(btw_json(&json!({"drafts": {format!("@btw:{T}"): "why", format!("@btw.a:{T}"): ""}}), T), json!({"q": "why", "a": "Thinking…"}));
        assert_eq!(btw_json(&json!({"drafts": {format!("@btw:{T}"): "why", format!("@btw.a:{T}"): "because"}}), T)["a"], "because"); assert_eq!(btw_json(&json!({"drafts": {}}), T), Value::Null);
        assert!(btw_answer("  ").contains("Settings, Agents")); assert_eq!(btw_answer(" a "), "a");
    }
    #[test] fn a_refused_command_says_why_and_keeps_the_draft() {
        for (draft, says_) in [("/btw", BTW_EMPTY)] {
            let o = send(&cx(), &with(draft)).unwrap();
            assert_eq!(says(&o), says_); assert_eq!(o.session_patch, json!({}), "nothing changes, so the draft stays"); assert!(sent_method(&o).is_none());
        }
        let mut b = with("long"); b["drafts"]["@draft.bound"] = json!("200000 abc");
        let o = send(&cx(), &b).unwrap(); assert_eq!(says(&o), "This draft is 196 KB. A message can be at most 128 KB."); assert_eq!(o.session_patch, json!({}));
        let o = send(&SendCtx { bot_thread: true, ..cx() }, &session()).unwrap(); assert!(says(&o).contains("nothing was sent")); assert_eq!(o.session_patch, json!({}));
        let o = send(&cx(), &json!({"sel": "", "rid": 2, "drafts": {"": "hi"}})).unwrap(); assert!(!says(&o).is_empty());
    }
    #[test] fn give_keeps_its_text_until_the_hub_took_it() {
        let o = send(&cx(), &with("/give >x see this")).unwrap();
        let (m, p) = sent_method(&o).unwrap(); assert_eq!((m.as_str(), p["text"].as_str()), ("bots.give", Some("/give >x see this")));
        assert!(o.session_patch["drafts"].is_null() && o.cmds.len() == 1, "a refusal must find the text still there");
    }
    #[test] fn secret_opens_the_box_and_sends_nothing() {
        let o = send(&cx(), &with("/settle")).unwrap(); let (m, p) = sent_method(&o).unwrap(); assert_eq!((m.as_str(), p["thread"].as_str()), ("thread.settle", Some("t1700000002-3")));
        let o = send(&cx(), &with("/secret gh")).unwrap(); assert!(sent_method(&o).is_none());
        let mut s = with(""); crate::session::patch::merge(&mut s, &o.session_patch);
        let b = secret_box(&s, T, "A thread", &[]);
        assert_eq!((b["name"].as_str(), b["fresh"].as_bool(), b["who"].as_str(), b["save"].as_str()), (Some("gh"), Some(false), Some("A thread"), Some(format!("gh\u{1f}\u{1f}{T}").as_str())));
        assert_eq!(secret_box(&s, "other", "x", &[]), Value::Null, "only in the thread it was opened in");
        let s = with(""); let o = send(&cx(), &with("/secret")).unwrap(); let mut s2 = s.clone(); crate::session::patch::merge(&mut s2, &o.session_patch); assert_eq!(secret_box(&s2, T, "t", &[])["fresh"], true);
        let asks = [("db".to_string(), "the database".to_string(), T.to_string())];
        let a = secret_box(&s, T, "t", &asks); assert_eq!((a["name"].as_str(), a["purpose"].as_str(), a["ask"].as_bool()), (Some("db"), Some("the database"), Some(true)), "an agent's request shows by itself");
    }
    #[test] fn an_intent_is_saved_through_its_request_and_edit_borrows_the_composer() {
        let o = send(&cx(), &with("/intent # Goal\nlamp")).unwrap();
        let (m, p) = sent_method(&o).unwrap(); assert_eq!((m.as_str(), p["text"].as_str()), ("fab.intent", Some("# Goal\nlamp")));
        assert!(o.session_patch["drafts"].is_null(), "the text stays until the hub wrote it");
        let mut s = with("half a thought"); s["info"] = json!({format!("fab.intent:{T}"): "# Goal\nlamp"});
        let e = act(&json!({"session": s, "action": "fab-edit", "value": "", "hub": "h"}), &Plain).unwrap();
        assert_eq!(e.session_patch["drafts"][T], "/intent\n# Goal\nlamp"); assert_eq!(e.session_patch["drafts"][format!("@intent.draft:{T}")], "half a thought"); assert_eq!(e.session_patch["drafts"][format!("@intent.edit:{T}")], "1");
        assert!(e.cmds.iter().any(|c| c["type"] == "compose" && c["text"] == "/intent\n# Goal\nlamp"));
        // Edit again before Save keeps the conversation's draft it kept the first time
        let mut s2 = s.clone(); crate::session::patch::merge(&mut s2, &e.session_patch);
        let again = act(&json!({"session": s2, "action": "fab-edit", "value": "", "hub": "h"}), &Plain).unwrap(); assert!(again.session_patch["drafts"].get(format!("@intent.draft:{T}")).is_none());
        // `/intent` alone saves nothing: emptying a project's intent takes more than a word
        let bare = send(&cx(), &with("/intent")).unwrap(); assert!(sent_method(&bare).is_none()); assert_eq!(bare.session_patch["drafts"][T], intent_edit("")); assert_eq!(bare.session_patch["drafts"][format!("@intent.draft:{T}")], "");
        // ordinary text sent over an abandoned edit ends it
        let mut o = with("just chat"); o["drafts"][format!("@intent.edit:{T}")] = json!("1"); o["drafts"][format!("@intent.draft:{T}")] = json!("old");
        let p = send(&cx(), &o).unwrap(); assert_eq!(sent_method(&p).unwrap().0, "turn.start"); assert_eq!(p.session_patch["drafts"][format!("@intent.edit:{T}")], ""); assert_eq!(p.session_patch["drafts"][format!("@intent.draft:{T}")], "");
    }
    #[test] fn other_slash_words_are_messages() { assert_eq!(sent_method(&send(&cx(), &with("/compact")).unwrap()).unwrap().0, "turn.start"); assert_eq!(sent_method(&send(&cx(), &with("see @bot %proj")).unwrap()).unwrap().0, "turn.start"); }
    #[test] fn send_is_what_the_js_hub_answered() {
        let cx = SendCtx { hub: "http://127.0.0.1:3820", cid: "parity-gpui", now_s: 1793864523, bot_thread: false, bot: None, binding: None };
        let o = send(&cx, &session()).unwrap();
        assert_eq!(o.cmds, vec![
            json!({"type": "keep", "thread": "http://127.0.0.1:3820|t1700000002-3", "text": ""}),
            json!({"type": "send", "hub": "http://127.0.0.1:3820", "text": "{\"id\":2,\"m\":\"turn.start\",\"p\":{\"thread\":\"t1700000002-3\",\"text\":\"hello parity\",\"msg\":\"cparity-gpui1793864523-2\",\"mode\":\"steer\"}}"}),
            json!({"type": "scroll"})]);
        let p = &o.session_patch;
        assert_eq!(p["rid"], json!(3));
        assert_eq!(p["drafts"], json!({"t1700000002-3": "", "@att:t1700000002-3": "", "@reply:t1700000002-3": "", "@reply.q:t1700000002-3": "", "@reply.full:t1700000002-3": ""}));
        assert_eq!(p["outbox"]["2"], o.cmds[1]["text"]);
    }
    #[test] fn command_words_are_the_drafts_first_word_alone() {
        assert!(command_is("/btw", "/btw") && command_is("  /btw  \n", "/btw") && command_is("/btw why", "/btw") && command_is("/btw\nwhy", "/btw"));
        assert!(!command_is("/btwx", "/btw") && !command_is("hi /btw", "/btw") && !command_is("/btw\twhy", "/btw") && !command_is("", "/btw"));
    }
    #[test] fn the_send_button_follows_the_draft() {
        let f = |d: &str, run: bool, att: bool| fields(d, run, att, true, &json!([]), "en").unwrap();
        assert_eq!((f("hi", false, false)["send"].as_str(), f("hi", false, false)["sendAct"].as_str()), (Some("Send"), Some("send")));
        assert_eq!(f("hi", true, false)["send"], json!("Steer"));
        assert_eq!((f("", true, false)["send"].as_str(), f("  ", true, false)["sendAct"].as_str()), (Some("Stop"), Some("interrupt")));
        assert_eq!(f("", true, true)["send"], json!("Steer"), "attaching: not blank for the button");
        assert_eq!((f("/btw q", false, false)["send"].as_str(), f("/give >t", false, false)["send"].as_str(), f("/intent x", true, false)["send"].as_str()), (Some("Ask"), Some("Give"), Some("Save")));
        assert!(fields("hi", false, false, true, &json!([]), "ja").is_none(), "another language is the helper's");
    }
    #[test] fn a_slash_being_typed_offers_its_commands_the_first_marked() {
        let r = slash_rows(true, "/c");
        assert_eq!(r, json!([{"name": "/compact", "desc": "Summarize the conversation to free context", "on": true}, {"name": "/context", "desc": "Show what fills the context window", "on": false}]));
        assert_eq!(slash_rows(false, "/")[0]["name"], json!("/btw"));
        assert_eq!(slash_rows(true, "/give >a"), json!([]));
        let own = json!([{"name": "x", "desc": "", "on": true}]);
        assert_eq!(fields("hello", false, false, false, &own, "en").unwrap()["skills"], own);
        assert_eq!(fields("/b", false, false, false, &own, "en").unwrap()["skills"][0]["name"], json!("/btw"));
    }
    struct Plain;
    impl Facts for Plain { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { false } }
    struct Bot;
    impl Facts for Bot { fn bot_thread(&self, _: &str) -> bool { true } fn account_params(&self, _: &str) -> bool { false } }
    struct Said;
    impl Facts for Said { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { false } fn last_person_text(&self, t: &str) -> Option<String> { (t == "t1").then(|| "check the LDO\n\nand the bulk caps".into()) } }
    #[test] fn retry_sends_the_persons_newest_message_again_marked_as_a_retry() {
        let p = |sel: &str| json!({"session": {"sel": sel, "rid": 7, "drafts": {"t1": "half typed"}}, "action": "retry", "value": "", "cid": "c", "hub": "h", "now": 5000u64});
        let o = act(&p("t1"), &Said).unwrap();
        let (m, body) = sent_method(&o).unwrap();
        assert_eq!((m.as_str(), body["thread"].as_str(), body["text"].as_str(), body["retry"].as_bool()), ("turn.start", Some("t1"), Some("check the LDO\n\nand the bulk caps"), Some(true)));
        assert_eq!(o.session_patch["rid"], 8); assert!(o.session_patch.get("drafts").is_none(), "the draft being typed is left alone");
        assert!(says(&act(&p("t2"), &Said).unwrap()).contains("no message of yours"), "nothing to send again: it says so");
        assert!(says(&act(&p("t1"), &Plain).unwrap()).contains("no message of yours"));
    }
    #[test] fn an_install_link_is_asked_about_before_it_is_sent() {
        let sess = |d: &str| json!({"sel": "t1", "rid": 4, "drafts": {"t1": d}});
        let p = |d: &str, w: &str| json!({"hub": "h", "action": "skill", "value": w, "session": sess(d)});
        let a = act(&p("see $https://x.org/a/unslop/SKILL.md", "$install:https://x.org/a/unslop/SKILL.md"), &Plain).unwrap();
        assert_eq!(a.session_patch["drafts"]["t1"], "see $install?https://x.org/a/unslop/SKILL.md"); assert!(a.cmds.iter().all(|c| c["type"] != "send"), "nothing is fetched before the confirm");
        let b = act(&p("see $install?https://x.org/a/unslop/SKILL.md", "$install!https://x.org/a/unslop/SKILL.md"), &Plain).unwrap();
        assert_eq!(b.session_patch["drafts"]["t1"], "see"); let send = b.cmds.iter().find(|c| c["type"] == "send").expect("the install request");
        let req: Value = serde_json::from_str(send["text"].as_str().unwrap()).unwrap(); assert_eq!((req["m"].as_str(), req["p"]["url"].as_str(), req["p"]["provider"].as_str()), (Some("skill.install"), Some("https://x.org/a/unslop/SKILL.md"), Some("claude")));
    }
    #[test] fn the_action_table_routes_draft_send_and_send_alt_only() {
        let p = |a: &str, v: &str| json!({"session": session(), "action": a, "value": v, "cid": "parity-gpui", "hub": "http://127.0.0.1:3820", "now": 1793864523123u64});
        assert_eq!(act(&p("draft", "hello parity"), &Plain).unwrap().cmds.len(), 1);
        let send_o = act(&p("send", ""), &Plain).unwrap();
        assert_eq!(send_o.cmds[1]["text"].as_str().unwrap().contains("\"msg\":\"cparity-gpui1793864523-2\""), true, "now is milliseconds in the params, seconds in the msg id");
        assert_eq!(act(&p("send-alt", ""), &Plain).unwrap().cmds, send_o.cmds, "Follow.mode answers steer for both");
        assert!(says(&act(&p("send", ""), &Bot).unwrap()).contains("nothing was sent"), "a bot's thread with no bot says so");
        for a in ["select", "row-pin", "interrupt", ""] { assert!(act(&p(a, "x"), &Plain).is_none(), "{a}") }
    }
    #[test] fn a_project_word_runs_with_no_thread_open_and_an_unsafe_selection_keeps_the_draft() {
        let o = send(&cx(), &json!({"sel": "", "rid": 2, "drafts": {"": "/new-project puck"}, "info": {}})).unwrap();
        assert_eq!(sent_method(&o).unwrap().0, "project.new", "made as from a thread");
        let o = send(&cx(), &json!({"sel": "", "rid": 2, "drafts": {"": "/project"}, "info": {}})).unwrap();
        assert_eq!(o.session_patch["drafts"]["@proj.open"], "1", "the Add project dialog");
        let o = send(&cx(), &json!({"sel": "@x", "rid": 2, "drafts": {"@x": "hi"}, "info": {}})).unwrap();
        assert!(says(&o).contains("nowhere to go")); assert_eq!(o.session_patch, json!({}), "the draft stays");
    }
    #[test] fn skill_action_completes_mid_draft_at_caret_and_updates_caret() {
        let sess = json!({"sel": "t1", "rid": 4, "drafts": {"t1": "@bob %ro >fix", "@caret:t1": "8", "@caret:t2": "3"}});
        let p = json!({"hub": "h", "action": "skill", "value": "%rocket-lab", "session": sess});
        let o = act(&p, &Plain).unwrap();
        assert_eq!(o.session_patch["drafts"]["t1"], "@bob %rocket-lab >fix");
        assert_eq!(o.session_patch["drafts"]["@caret:t1"], "17");
        assert_eq!(caret_of(&sess, "t2", "@bob %ro >fix"), 3);
        assert_eq!(caret_of(&sess, "t3", "@bob %ro >fix"), 13, "other threads without @caret default to draft.len()");
    }
    #[test] fn send_always_answers() {
        let cx = SendCtx { hub: "h", cid: "c", now_s: 1, bot_thread: false, bot: None, binding: None };
        let with = |k: &str, v: &str| { let mut s = session(); s["drafts"][k] = json!(v); s };
        let blank = send(&cx, &with("t1700000002-3", "   ")).unwrap(); assert!(blank.cmds.is_empty(), "blank sends nothing and says nothing");
        assert!(send(&cx, &with("@att:t1700000002-3", "a")).is_some(), "attachments");
        assert!(send(&cx, &with("@reply:t1700000002-3", "m1")).is_some(), "a reply with no quote kept sends as plain text");
    }
}
