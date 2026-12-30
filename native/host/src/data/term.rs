//! Terminals on a phone (feature `terms`; docs/PHONE-DATA.md, Terminals). The hub's own terminals (term/mod.rs): the chat terminals a thread's
//! entries show (`kind:"term"`), the threads' floating shells, and shells a phone opens itself. A data/1 socket holds the hub's token or a paired
//! device's, and every pairing is full access (a linked machine never holds one), so it may type into them as the desktop does.
//! Output comes as pushes on the socket only while the phone watches a terminal (`term.watch`), each saying where its bytes start, so a phone
//! that was away asks for what came after the offset it holds (`term.read`) and gets only that, or a snapshot when that is gone.
use crate::term::{self, emb};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc};

/// Terminals one socket watches at once.
pub const MAX_WATCH: usize = 16;
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn err(m: &str) -> Value { json!(m) }
fn size(p: &Value, k: &str, d: u64) -> u16 { p.get(k).and_then(Value::as_u64).unwrap_or(d).clamp(1, 1000) as u16 }
fn b64(b: &[u8]) -> String { use base64::Engine; base64::engine::general_purpose::STANDARD.encode(b) }
fn unb64(t: &str) -> Option<Vec<u8>> { use base64::Engine; base64::engine::general_purpose::STANDARD.decode(t).ok() }
/// A key a phone may name: a chat terminal's, a shell's, or a thread's own (its id).
fn key_ok(k: &str) -> bool { !k.is_empty() && k.len() <= 256 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b":._-|~".contains(&b)) }
/// A thread's own terminal on a linked machine: its key is the thread's id there (`<link>~<id>`); the shell runs in that thread's folder over there.
fn far_key(k: &str) -> bool { crate::net::far::is(k) && !k.contains(':') }
fn machine_key(key: &str) -> bool {
    key.split_once('~').is_some_and(|(link, local)| !link.is_empty() && crate::term::machine_term_key(local))
}

/// The signed peer viewer owns its ephemeral shells independently.
pub async fn machine_owner(hub: &Arc<Hub>, client: u64, method: &str, p: &Value) -> Result<Value, Value> {
    let t = term::get(hub).ok_or_else(|| err("Terminals are unavailable"))?;
    let cols = size(p, "cols", 80);
    let rows = size(p, "rows", 24);
    let key = if method == "machine.term.new" {
        t.new_machine_shell(client, cols, rows).await.map_err(|e| err(&e))?
    } else if method == "machine.term.signin" {
        t.attach_machine_signin(client, s(p, "provider"), cols, rows).await.map_err(|e| err(&e))?
    } else {
        let key = s(p, "thread");
        if !t.owns_machine_shell(client, key).await { return Err(err("This remote terminal is closed")) }
        key.to_string()
    };
    match method {
        "machine.term.new" | "machine.term.signin" | "machine.term.read" => t.stream_read_owned(&key, p["g"].as_u64().unwrap_or(0), p["from"].as_u64()).await.ok_or_else(|| err("Remote terminal closed")),
        "machine.term.write" => {
            let bytes = if let Some(b) = p["b"].as_str() {
                if b.len() > term::MAX_INPUT.div_ceil(3) * 4 { return Err(err("Too much input")) }
                unb64(b).ok_or_else(|| err("Invalid terminal input"))?
            } else { s(p, "text").as_bytes().to_vec() };
            let n = bytes.len();
            if n > term::MAX_INPUT { return Err(err("Too much input")) }
            if !t.input(&key, bytes).await { return Err(err("Remote shell exited")) }
            Ok(json!({"sent":n}))
        }
        "machine.term.resize" => { t.resize(&key, cols, rows).await; Ok(json!({})) }
        "machine.term.stop" => {
            if crate::term::signin_key_ok(&key) {
                t.detach_machine_shell(client, &key).await;
            } else {
                t.kill(&key).await;
            }
            Ok(json!({}))
        }
        _ => Err(err("Unknown machine terminal action")),
    }
}

async fn machine_call(hub: &Arc<Hub>, client: u64, m: &str, p: &Value) -> Result<Value, Value> {
    let key = s(p, "key");
    let mut q = json!({"thread":key});
    let method = match m {
        "machine.term.new" if !s(p, "on").is_empty() && !s(p, "on").contains('~') => { q = json!({"on":s(p,"on"),"cols":size(p,"cols",80),"rows":size(p,"rows",24)}); m }
        "machine.term.signin" if !s(p, "on").is_empty() && !s(p, "on").contains('~') && !s(p, "provider").is_empty() => {
            q = json!({"on":s(p,"on"),"provider":s(p,"provider"),"cols":size(p,"cols",80),"rows":size(p,"rows",24)}); m
        }
        "term.watch" | "term.read" => {
            q["g"] = p["g"].clone(); q["from"] = p["from"].clone();
            "machine.term.read"
        }
        "term.write" => {
            q["text"] = p["text"].clone(); q["b"] = p["b"].clone();
            "machine.term.write"
        }
        "term.stop" => "machine.term.stop",
        "term.resize" => {
            q["cols"] = json!(size(p, "cols", 80)); q["rows"] = json!(size(p, "rows", 24));
            "machine.term.resize"
        }
        _ => return Err(err("Select a paired machine")),
    };
    let r = hub.far_ask(client, method, &q).await.ok_or_else(|| err("Remote terminal unavailable"))?;
    if r["ok"] != true { return Err(err(r["error"].as_str().unwrap_or("Remote terminal request failed"))) }
    let result = r["result"].clone();
    if matches!(m, "machine.term.new" | "machine.term.signin") {
        let k = s(&result,"key");
        if !machine_key(k) || k.split_once('~').map(|x| x.0) != Some(s(p,"on")) || result["on"] != p["on"] { return Err(err("Unexpected terminal destination")) }
    } else if matches!(m, "term.read" | "term.watch") {
        if s(&result, "key") != key || s(&result, "on") != crate::net::far::link(key) { return Err(err("Unexpected terminal snapshot destination")) }
    }
    Ok(result)
}
/// Requests about such a terminal that wait on the other machine (a phone's socket runs them off its loop; the rest answer from what the socket already holds).
pub fn far_wait(m: &str, p: &Value) -> bool { matches!(m, "machine.term.new" | "machine.term.signin") || (machine_key(s(p,"key")) && matches!(m, "term.read" | "term.write" | "term.resize" | "term.stop")) || matches!(m, "term.new" | "term.write" | "term.resize") && (far_key(s(p, "key")) || far_key(s(p, "thread")) || far_key(s(p, "chat"))) }
/// What a phone is told when it opens or watches a far terminal: nothing yet. The owner's screen arrives as pushes (net/rpc.rs pull loop) and the first one resets it.
fn far_open(key: &str, p: &Value) -> Value { let (c, r) = (size(p, "cols", 80), size(p, "rows", 24)); json!({"key":key,"g":0,"o":0,"state":"running","cols":c,"rows":r,"title":"shell","running":true,"reset":[c, r],"b":""}) }
/// The requests of a far terminal that go to the owner: `term.open`, `term.input` (bytes as numbers) and `term.resize` of its viewer methods (net/farview.rs).
pub async fn far_call(hub: &Arc<Hub>, client: u64, m: &str, p: &Value) -> Result<Value, Value> {
    if matches!(m, "machine.term.new" | "machine.term.signin") || machine_key(s(p, "key")) { return machine_call(hub, client, m, p).await }
    let key = if far_key(s(p, "key")) { s(p, "key") } else if far_key(s(p, "chat")) { s(p, "chat") } else { s(p, "thread") };
    let (q, method) = match m {
        "term.new" => (json!({"thread":key,"cols":size(p, "cols", 80),"rows":size(p, "rows", 24)}), "term.open"),
        "term.resize" => (json!({"thread":key,"cols":size(p, "cols", 80),"rows":size(p, "rows", 24)}), "term.resize"),
        _ => {
            let bs = match p.get("b").and_then(Value::as_str) { Some(b) => unb64(b).ok_or_else(|| err("b is not base64"))?, None => s(p, "text").as_bytes().to_vec() };
            if bs.len() > term::MAX_INPUT { return Err(err("too much at once")) }
            if bs.is_empty() { return Ok(json!({"sent":0})) }
            (json!({"thread":key,"b":bs}), "term.input")
        }
    };
    let n = q["b"].as_array().map_or(0, Vec::len);
    let r = hub.far_ask(client, method, &q).await.ok_or_else(|| err("no such terminal"))?;
    if r["ok"] != true { return Err(r["error"].as_str().map(err).unwrap_or(json!("the other machine did not take it"))) }
    Ok(match m { "term.new" => far_open(key, p), "term.resize" => json!({}), _ => json!({"sent":n}) })
}

/// The thread of a project's terminals: those of its threads and its own shells.
async fn in_project(hub: &Hub, project: &str, t: &Value) -> bool {
    let k = s(t, "key");
    if let Some(r) = k.strip_prefix("s:") { return r.split(':').next() == Some(project) }
    let th = term::thread_of(k); hub.model().await.threads.get(th).map_or(false, |x| x.project == project)
}

/// A chat a phone may open the shell of (`term.new {chat}`): a live thread here (a project's, a bot's chat, the uberbot's), or `room:<id>` of a
/// room here. The room is read before the model (one lock at a time, as term::cwd does).
async fn chat_known(hub: &Arc<Hub>, chat: &str) -> bool {
    if let Some(room) = chat.strip_prefix("room:") {
        return match crate::bots::api::of(hub) { Some(b) => !room.is_empty() && b.world_read().await.room(room).is_some(), None => false }
    }
    hub.model().await.threads.get(chat).map_or(false, |t| !t.deleted)
}

/// The requests; None: not one of these. `watch` is the socket's set of watched keys.
pub async fn call(hub: &Arc<Hub>, client: u64, watch: &mut HashSet<String>, m: &str, p: &Value) -> Option<Result<Value, Value>> {
    if matches!(m, "machine.term.new" | "machine.term.signin") { return Some(machine_call(hub, client, m, p).await) }
    if m == "term.new" && (p.get("on").is_some() || p.get("link").is_some()) { return Some(Err(err("Use machine.term.new for remote shells"))) }
    if machine_key(s(p,"key")) && m == "term.watch" {
        let key = s(p,"key");
        if !watch.contains(key) && watch.len() >= MAX_WATCH { return Some(Err(err("Watching too many terminals"))) }
        let result = machine_call(hub, client, m, p).await;
        if result.is_ok() { watch.insert(key.to_owned()); }
        return Some(result)
    }
    if !matches!(m, "term.list" | "term.read" | "term.watch" | "term.unwatch" | "term.write" | "term.resize" | "term.new" | "term.stop") { return None }
    if ["key", "chat", "thread"].iter().any(|field| term::machine_id(s(p, field)).is_some()) { return Some(Err(err("Use the paired terminal connection"))) }
    // a far thread's terminal: what the phone holds of it is only what the owner pushed, so a read or watch answers with a reset and the pushes fill it
    if far_key(s(p, "key")) && matches!(m, "term.read" | "term.watch" | "term.unwatch") && key_ok(s(p, "key")) {
        let key = s(p, "key");
        if m == "term.unwatch" { watch.remove(key); return Some(Ok(json!({}))) }
        if m == "term.watch" { if !watch.contains(key) && watch.len() >= MAX_WATCH { return Some(Err(err("watching too many terminals"))) } watch.insert(key.to_string()); }
        return Some(Ok(far_open(key, p)))
    }
    if far_wait(m, p) { return Some(far_call(hub, client, m, p).await) }
    if m == "term.list" && crate::net::far::is(s(p, "thread")) { return Some(Ok(json!({"terms":[]}))) }
    let Some(t) = term::get(hub) else { return Some(Err(err("terminals are not available"))) };
    let key = s(p, "key");
    if !matches!(m, "term.list" | "term.new") && !key_ok(key) { return Some(Err(err("no such terminal"))) }
    Some(match m {
        "term.list" => {
            let (project, thread) = (s(p, "project"), s(p, "thread"));
            let mut out = vec![];
            for x in t.list("").await {
                if !thread.is_empty() && term::thread_of(s(&x, "key")) != thread { continue }
                if !project.is_empty() && !in_project(hub, project, &x).await { continue }
                out.push(x);
            }
            Ok(json!({"terms":out}))
        }
        // a phone that holds run `g` up to `from` asks for what it lacks; `watch` also streams it from then on
        "term.read" | "term.watch" => {
            let (g, from) = (p.get("g").and_then(Value::as_u64).unwrap_or(0), p.get("from").and_then(Value::as_u64));
            match t.stream_read(key, g, from).await {
                None => Err(err("no such terminal")),
                Some(r) => {
                    if m == "term.watch" { if !watch.contains(key) && watch.len() >= MAX_WATCH { return Some(Err(err("watching too many terminals"))) } watch.insert(key.to_string()); }
                    Ok(r)
                }
            }
        }
        "term.unwatch" => { watch.remove(key); Ok(json!({})) }
        "term.write" => {
            let bs = match p.get("b").and_then(Value::as_str) { Some(b) => match unb64(b) { Some(x) => x, None => return Some(Err(err("b is not base64"))) }, None => s(p, "text").as_bytes().to_vec() };
            if bs.len() > term::MAX_INPUT { return Some(Err(err("too much at once"))) }
            if bs.is_empty() { return Some(Ok(json!({"sent":0}))) }
            let n = bs.len();
            if t.input(key, bs).await { Ok(json!({"sent":n})) } else { Err(err("the terminal is not running")) }
        }
        "term.resize" => {
            if !t.read_known(key).await { return Some(Err(err("no such terminal"))) }
            t.resize(key, size(p, "cols", 80), size(p, "rows", 24)).await; Ok(json!({}))
        }
        "term.stop" => { if !t.read_known(key).await { return Some(Err(err("no such terminal"))) } t.kill(key).await; Ok(json!({})) }
        // a chat's own shell (feature termChat): the one the desktop's term.open shows for that chat, under the chat's key
        "term.new" if p.get("chat").is_some() => {
            let chat = s(p, "chat");
            if !key_ok(chat) || !chat_known(hub, chat).await { return Some(Err(err("unknown chat"))) }
            let do_watch = p.get("watch").and_then(Value::as_bool) == Some(true);
            if do_watch && !watch.contains(chat) && watch.len() >= MAX_WATCH {
                return Some(Err(err("watching too many terminals")));
            }
            t.open_shell(chat, size(p, "cols", 80), size(p, "rows", 24)).await;
            let mut r = t.stream_read(chat, 0, None).await.unwrap_or_else(|| json!({"key":chat}));
            if do_watch {
                watch.insert(chat.to_string());
                r["watched"] = json!(true);
            }
            Ok(r)
        }
        "term.new" => {
            let do_watch = p.get("watch").and_then(Value::as_bool) == Some(true);
            if do_watch && watch.len() >= MAX_WATCH {
                return Some(Err(err("watching too many terminals")));
            }
            let (project, thread) = (s(p, "project"), s(p, "thread"));
            let (pk, cwd) = if !thread.is_empty() {
                let pk = hub.model().await.threads.get(thread).map(|x| x.project.clone());
                let Some(pk) = pk else { return Some(Err(err("unknown thread"))) };
                (pk, t.cwd(thread).await)
            } else if !project.is_empty() {
                let root = hub.model().await.projects.get(project).filter(|x| !x.removed).map(|x| x.root.clone());
                let Some(root) = root else { return Some(Err(err("unknown project"))) };
                (project.to_string(), root)
            } else { (String::new(), crate::plat::dirs::home_or_empty()) };
            match t.new_shell(&pk, &cwd, size(p, "cols", 80), size(p, "rows", 24)).await {
                Ok(k) => {
                    let mut r = t.stream_read(&k, 0, None).await.unwrap_or_else(|| json!({"key":k}));
                    if do_watch {
                        watch.insert(k);
                        r["watched"] = json!(true);
                    }
                    Ok(r)
                }
                Err(e) => Err(json!(e)),
            }
        }
        _ => Err(err("unknown method")),
    })
}

/// A hub `term` frame as the push a watching socket gets: `{t:"d", k:"term", key, g?, o?, b (base64), reset?, state?}` (None: not watched).
pub fn push_of(watch: &HashSet<String>, f: &Value) -> Option<Value> {
    if s(f, "t") != "term" { return None }
    let key = s(f, "thread"); if !watch.contains(key) { return None }
    let b = term::frame::output(f);
    let mut o = json!({"t":"d","k":"term","key":key,"b":b64(&b)});
    for k in ["g", "o", "reset", "state"] { if let Some(x) = f.get(k) { o[k] = x.clone() } }
    Some(o)
}

/// The entry a chat terminal's ActivityLogged is, for a phone: `{id, kind:"term", at, term:{key, id, title, cols, rows, cmd}}`.
pub fn entry(thread: &str, id: &str, summary: &str, at: u64) -> Value {
    let sm = emb::parse_summary(summary);
    json!({"id":id,"kind":"term","text":sm.title,"at":at,"term":{"key":emb::key(thread, id),"id":id,"title":sm.title,"cols":sm.cols,"rows":sm.rows,"cmd":sm.cmd}})
}
