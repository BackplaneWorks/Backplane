//! What an Inbox row says under its title (the person, 2026-12-01: "it shows me nothing of interest"). A status word alone ("Running", "Needs you",
//! "Done") says nothing the person can act on, so every row of Needs you, Running and Recently finished carries, from what the state already holds:
//! - `detail`: one concrete line. A row that needs the person: what it asks (the ask's own words) or why it stopped. One that runs: the step it is on
//!   and how far along ("Running the hub tests (3/7)"). One that finished: what it did (its summary, else its reply's first line).
//! - `refs`: the pull requests and commits its last reply names, as labels with a link when the project's origin is known.
//! - `checks`: "passed" or "failed" when the reply says how its tests went, else "".
//! - `next`: the line of the reply that asks the person something, else "".
//! Pure: every function reads the state or a text and nothing else, so each client draws the same words (sections.rs puts them on the rows).
use crate::state::State;
use serde_json::{json, Value};
use std::sync::{OnceLock, RwLock};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct EnrichKey {
    h1: u64,
    h2: u64,
    word_is_done_idle: bool,
    origin_len: u32,
    sum_len: u32,
    reply_line_len: u32,
    last_reply_len: u32,
}

#[derive(Clone)]
struct EnrichCached {
    detail: String,
    refs: Vec<Value>,
    next: String,
}

const ENRICH_CACHE_CAP: usize = 4096;

fn enrich_cache() -> &'static RwLock<crate::state::FastMap<EnrichKey, EnrichCached>> {
    static CACHE: OnceLock<RwLock<crate::state::FastMap<EnrichKey, EnrichCached>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(crate::state::FastMap::default()))
}

#[inline]
fn hash_pair_str(h1: &mut u64, h2: &mut u64, s: &str) {
    // Feed length delimiter so field boundaries are unambiguous.
    let len = s.len() as u64;
    *h1 ^= len;
    *h1 = h1.wrapping_mul(0x1000_0000_01b3);
    *h2 = h2.wrapping_mul(0x517c_c1b7_2722_0a95).wrapping_add(len ^ 0x9e37_79b9_7f4a_7c15);
    let bytes = s.as_bytes();
    let mut chunks = bytes.chunks_exact(8);
    for c in &mut chunks {
        let w = u64::from_le_bytes(c.try_into().unwrap());
        *h1 ^= w;
        *h1 = h1.wrapping_mul(0x1000_0000_01b3);
        *h2 = (*h2 ^ w).rotate_left(13).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    for &b in chunks.remainder() {
        *h1 ^= b as u64;
        *h1 = h1.wrapping_mul(0x1000_0000_01b3);
        *h2 = (*h2 ^ (b as u64)).rotate_left(5).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

#[inline]
fn enrich_key(word_is_done_idle: bool, origin: &str, summary: &str, reply_line: &str, last_reply: &str) -> EnrichKey {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4 ^ u64::from(word_is_done_idle);
    hash_pair_str(&mut h1, &mut h2, origin);
    hash_pair_str(&mut h1, &mut h2, summary);
    hash_pair_str(&mut h1, &mut h2, reply_line);
    hash_pair_str(&mut h1, &mut h2, last_reply);
    EnrichKey {
        h1,
        h2,
        word_is_done_idle,
        origin_len: origin.len() as u32,
        sum_len: summary.len() as u32,
        reply_line_len: reply_line.len() as u32,
        last_reply_len: last_reply.len() as u32,
    }
}

/// The longest `detail` and `next` a row carries (a row is one line on the desktop, two on a phone)
pub const LINE: usize = 160;
/// How long a finished thread stays in Recently finished, and how many it lists
pub const RECENT: u64 = 48 * 3600;
pub const RECENT_MAX: usize = 2;
/// The most refs a row carries
const REFS: usize = 3;

fn cut(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > n { format!("{}\u{2026}", s.chars().take(n.saturating_sub(1)).collect::<String>().trim_end()) } else { s }
}
/// A line of a reply without its markdown dress (heading marks, bullets, bold, code ticks).
fn plain(l: &str) -> String { l.trim().trim_start_matches(['#', '*', '-', '>', ' ']).replace("**", "").replace('`', "").trim().to_string() }
/// The first line of substance of a text.
fn first_line(text: &str) -> String { text.lines().map(plain).find(|l| l.chars().any(char::is_alphanumeric)).unwrap_or_default() }

/// The step a thread is on, from its todo list (`todos.<thread>`): the step in progress in its active words ("Running the tests"), and how far along
/// the list is, "(3/7)" (the steps done plus this one, of all). "" when no step is in progress.
pub fn step(todos: &str) -> String {
    let Ok(Value::Array(xs)) = serde_json::from_str::<Value>(todos) else { return String::new() };
    let st = |x: &Value| x["status"].as_str().unwrap_or("").to_string();
    let Some(cur) = xs.iter().find(|x| st(x) == "in_progress") else { return String::new() };
    let words = [cur["form"].as_str().unwrap_or(""), cur["text"].as_str().unwrap_or("")].into_iter().find(|w| !w.trim().is_empty()).unwrap_or("");
    if words.is_empty() { return String::new() }
    let done = xs.iter().filter(|x| st(x) == "completed").count();
    if xs.len() > 1 { format!("{} ({}/{})", cut(words, LINE - 10), done + 1, xs.len()) } else { cut(words, LINE) }
}

/// What the newest open ask of a thread says: an approval names its tool and what it would do, a question its own words.
fn ask_line(st: &State, id: &str) -> String {
    let Some((_, _, kind, tool, detail, options)) = st.ask_data.iter().rev().find(|a| a.1 == id) else { return String::new() };
    let said = first_line(detail);
    if kind == "approval" {
        let tool = tool.trim();
        return cut(&match (tool.is_empty(), said.is_empty()) { (false, false) => format!("{tool}: {said}"), (false, true) => tool.to_string(), _ => said }, LINE)
    }
    if !said.is_empty() { return cut(&said, LINE) }
    // a structured question keeps its words with its choices
    crate::agents::ask::parse_stored(options).map(|s| cut(&if s.header.is_empty() { s.choices.iter().map(|c| c.label.clone()).collect::<Vec<_>>().join(" / ") } else { s.header }, LINE)).unwrap_or_default()
}

/// A row's one concrete line (the module's words). `word` is the thread's status word (sections.rs), "" for a row from another machine's registry.
pub fn detail(st: &State, id: &str, word: &str) -> String {
    let sum = st.ext.sum.get(id);
    let reply = || sum.map(|x| if x.reply_line.trim().is_empty() { first_line(&x.last_reply) } else { plain(&x.reply_line) }).unwrap_or_default();
    let mut kbuf = String::with_capacity(10 + id.len());
    let get_s = |buf: &mut String, pre: &str| -> &str {
        buf.clear();
        buf.push_str(pre);
        buf.push_str(id);
        st.settings.get(buf.as_str()).map(String::as_str).unwrap_or("")
    };
    let get_summary = || -> &str {
        st.pebble.summary(id).unwrap_or("")
    };
    let line = match word {
        "needs" => { let a = ask_line(st, id); if a.is_empty() { next(sum.map_or("", |x| x.last_reply.as_ref())) } else { a } }
        "running" | "monitoring" => { let s = step(get_s(&mut kbuf, "todos.")); if s.is_empty() { reply() } else { s } }
        "done" | "idle" => { let s = get_summary(); if s.trim().is_empty() { reply() } else { s.to_string() } }
        // failed, cut, interrupted, a usage hold: what it last said is why
        _ => reply(),
    };
    let line = if line.trim().is_empty() { let s = get_summary(); if s.trim().is_empty() { reply() } else { s.to_string() } } else { line };
    cut(&line, LINE)
}

fn hex(s: &str) -> bool { (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) && s.bytes().any(|b| b.is_ascii_digit()) && s.bytes().any(|b| b.is_ascii_alphabetic()) }
fn digits(s: &str) -> bool { !s.is_empty() && s.len() <= 7 && s.bytes().all(|b| b.is_ascii_digit()) }
/// An origin as a web address: `github.com/acme/widget` (or a git URL of it) as `https://github.com/acme/widget`, "" when it is not one.
fn web(origin: &str) -> String {
    let o = origin.trim().trim_end_matches('/').trim_end_matches(".git");
    let o = o.strip_prefix("https://").or_else(|| o.strip_prefix("http://")).or_else(|| o.strip_prefix("ssh://git@")).or_else(|| o.strip_prefix("git@")).unwrap_or(o).replacen(':', "/", 1);
    if o.split('/').filter(|p| !p.is_empty()).count() >= 3 && o.contains('.') && !o.contains(' ') { format!("https://{o}") } else { String::new() }
}

/// The pull requests and commits a reply names, in the order it names them, each once: `{label, url}` with `#1437` or a commit's first seven
/// characters as the label. A full link keeps its own address; a bare `#1437`, or a commit named as one ("commit a1b2c3d", `a1b2c3d` in code
/// ticks), links into the project's `origin` when that is a web repository, and has no link ("") otherwise.
pub fn refs(text: &str, origin: &str) -> Vec<Value> {
    if text.is_empty() { return vec![] }
    if !text.contains('#') && !text.contains("http") && !text.contains('@') && !text.bytes().any(|b| b.is_ascii_digit()) {
        return vec![];
    }
    let base = web(origin);
    let mut out: Vec<(String, String)> = vec![];
    let mut add = |label: String, url: String| -> bool {
        match out.iter_mut().find(|x| x.0 == label) { Some(x) => { if x.1.is_empty() { x.1 = url } } None => out.push((label, url)) }
        out.len() >= REFS && out.iter().all(|x| !x.1.is_empty())
    };
    let mut prev: &str = "";
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '"')) {
        let ticked = raw.starts_with('`') && raw.trim_end_matches(['.', ':', '!', '?']).ends_with('`');
        let w = raw.trim_matches(|c: char| matches!(c, '`' | '.' | ':' | '*' | '\'' | '!' | '?'));
        if w.is_empty() { continue }
        let full = if let Some(rest) = w.strip_prefix("https://").or_else(|| w.strip_prefix("http://")) {
            let parts: Vec<&str> = rest.split(['/', '#', '?']).collect();
            if let [_, _, _, kind, n, ..] = parts.as_slice() {
                let url = format!("https://{}", parts[..5].join("/"));
                if matches!(*kind, "pull" | "issues") && digits(n) { add(format!("#{n}"), url) } else if *kind == "commit" && hex(n) { add(n[..7].to_string(), url) } else { false }
            } else {
                false
            }
        } else if let Some(n) = w.strip_prefix('#').filter(|n| digits(n)) {
            add(format!("#{n}"), if base.is_empty() { String::new() } else { format!("{base}/pull/{n}") })
        } else if hex(w) && (ticked || prev.eq_ignore_ascii_case("commit") || prev.eq_ignore_ascii_case("commits") || prev.eq_ignore_ascii_case("sha") || prev.eq_ignore_ascii_case("at")) {
            add(w[..7].to_string(), if base.is_empty() { String::new() } else { format!("{base}/commit/{w}") })
        } else if let Some((_, sha)) = w.rsplit_once('@').filter(|(repo, sha)| repo.contains('/') && hex(sha)) {
            add(sha[..7].to_string(), if base.is_empty() { String::new() } else { format!("{base}/commit/{sha}") })
        } else {
            false
        };
        if full {
            break;
        }
        prev = w;
    }
    out.into_iter().take(REFS).map(|(label, url)| json!({"label": label, "url": url})).collect()
}

const FAILED: &[&str] = &["tests fail", "test fail", "tests are failing", "failing test", "tests did not pass", "tests didn't pass", "gate failed", "build failed", "build fails", "checks failed", "checks fail", "does not compile", "doesn't compile", "ci is red", "ci failed"];
const PASSED: &[&str] = &["tests pass", "test passes", "tests all pass", "all pass", "tests are green", "tests green", "all green", "gate passed", "gate pass", "checks pass", "build passes", "build passed", "ci is green", "ci passed", "verified"];
/// How a reply says its checks went: "failed" when it names a failure, "passed" when it names a pass ("tests pass", "214 passed"), else "".
/// A failure wins: "the gate passed but two tests fail" is not a pass.
pub fn checks(text: &str) -> &'static str {
    let t = text.to_lowercase();
    let counted = |word: &str| t.match_indices(word).any(|(i, _)| { let b = t[..i].trim_end(); b.ends_with(|c: char| c.is_ascii_digit()) && !b.ends_with(" 0") && b != "0" });
    if FAILED.iter().any(|w| t.contains(w)) || counted("failed") { "failed" } else if PASSED.iter().any(|w| t.contains(w)) || counted("passed") { "passed" } else { "" }
}

const ASKS: &[&str] = &["needs your", "need your", "needs you", "need you to", "your call", "your answer", "your approval", "your ok", "waiting on you", "yours to make", "you decide", "please confirm", "let me know", "should i ", "do you want", "want me to", "shall i "];
/// The line of a reply that asks the person something (a question, "your call", "should I …"): the last one, since a reply ends on what it wants.
/// "" when it asks nothing.
pub fn next(text: &str) -> String {
    for raw in text.lines().rev() {
        let trimmed = raw.trim().trim_start_matches(['#', '*', '-', '>', ' ']).trim();
        if trimmed.is_empty() || !trimmed.chars().any(char::is_alphanumeric) {
            continue;
        }
        let l = if trimmed.contains("**") || trimmed.contains('`') {
            std::borrow::Cow::Owned(trimmed.replace("**", "").replace('`', "").trim().to_string())
        } else {
            std::borrow::Cow::Borrowed(trimmed)
        };
        if !l.chars().any(char::is_alphanumeric) {
            continue;
        }
        if l.ends_with('?') {
            return cut(&l, LINE);
        }
        let t = l.to_lowercase();
        if ASKS.iter().any(|w| t.contains(w)) {
            return cut(&l, LINE);
        }
    }
    String::new()
}

/// Put a thread's words on its row: `detail`, `refs`, `checks`, `next` and its `model`. A row from another machine's registry (no state) gets the
/// empty ones, so every row has the same fields.
pub fn enrich(row: &mut Value, st: Option<&State>, id: &str, word: &str, origin: &str) {
    enrich_inner(row, st, id, word, origin, true);
}
/// Like `enrich`, but omits computing `checks(reply)` (writing `""` directly) for `present/sections.rs`, which always clears `checks`.
pub fn enrich_sections(row: &mut Value, st: Option<&State>, id: &str, word: &str, origin: &str) {
    enrich_inner(row, st, id, word, origin, false);
}
/// Like `enrich_sections`, but omits `detail` and `next` for non-selected failed/stopped rows in `Needs you` (which strip those keys).
pub fn enrich_sections_no_detail(row: &mut Value, st: Option<&State>, id: &str, word: &str, origin: &str) {
    let model = st.and_then(|s| s.threads.get(id)).map_or("", |t| t.model.as_str());
    enrich_sections_no_detail_with_model(row, st, id, word, origin, model);
}
pub fn enrich_sections_no_detail_with_model(row: &mut Value, st: Option<&State>, id: &str, word: &str, origin: &str, model: &str) {
    let settled = !matches!(word, "running" | "monitoring");
    let refs_val = if settled {
        let reply = st.and_then(|s| s.ext.sum.get(id)).map_or("", |x| x.last_reply.as_ref());
        if reply.is_empty() { Value::Array(Vec::new()) } else { json!(refs(reply, origin)) }
    } else {
        Value::Array(Vec::new())
    };
    if let Some(o) = row.as_object_mut() {
        o.insert("refs".into(), refs_val);
        o.insert("checks".into(), Value::String(String::new()));
        o.insert("model".into(), Value::String(model.into()));
    }
}
/// Fast enrichment for `Recently finished` (`concise`) rows: only computes `detail` and `model` (skipping `refs`, `checks`, and `next`, which `concise` discards).
pub fn enrich_concise(row: &mut Value, st: Option<&State>, id: &str, word: &str) {
    let model = st.and_then(|s| s.threads.get(id)).map_or("", |t| t.model.as_str());
    enrich_concise_with_model(row, st, id, word, model);
}
pub fn enrich_concise_with_model(row: &mut Value, st: Option<&State>, id: &str, word: &str, model: &str) {
    if let Some(o) = row.as_object_mut() {
        o.insert("detail".into(), Value::String(st.map_or_else(String::new, |s| detail(s, id, word))));
        o.insert("refs".into(), Value::Array(Vec::new()));
        o.insert("checks".into(), Value::String(String::new()));
        o.insert("next".into(), Value::String(String::new()));
        o.insert("model".into(), Value::String(model.into()));
    }
}
pub(crate) fn enrich_sections_parts(st: Option<&State>, id: &str, word: &str, origin: &str) -> (String, Vec<Value>, String) {
    let sum = st.and_then(|s| s.ext.sum.get(id));
    let reply = sum.map_or("", |x| x.last_reply.as_ref());
    let settled = !matches!(word, "running" | "monitoring");
    if settled && word != "needs" {
        let Some(s) = st else {
            return (String::new(), Vec::new(), String::new());
        };
        let summary = s.pebble.summary(id).unwrap_or("");
        let reply_line = sum.map_or("", |x| x.reply_line.as_str());
        if summary.is_empty() && reply_line.is_empty() && reply.is_empty() {
            return (String::new(), Vec::new(), String::new());
        }
        let word_is_done_idle = matches!(word, "done" | "idle");
        let key = enrich_key(word_is_done_idle, origin, summary, reply_line, reply);
        if let Ok(cache) = enrich_cache().read() {
            if let Some(hit) = cache.get(&key) {
                return (hit.detail.clone(), hit.refs.clone(), hit.next.clone());
            }
        }
        let det = detail(s, id, word);
        let refs_vec = if !reply.is_empty() { refs(reply, origin) } else { Vec::new() };
        let nx = if !reply.is_empty() {
            let n = next(reply);
            if n == det { String::new() } else { n }
        } else {
            String::new()
        };
        if let Ok(mut cache) = enrich_cache().write() {
            if cache.len() >= ENRICH_CACHE_CAP {
                cache.clear();
            }
            cache.insert(key, EnrichCached {
                detail: det.clone(),
                refs: refs_vec.clone(),
                next: nx.clone(),
            });
        }
        return (det, refs_vec, nx);
    }
    let det = st.map_or_else(String::new, |s| detail(s, id, word));
    let refs_vec = if settled && !reply.is_empty() { refs(reply, origin) } else { Vec::new() };
    let nx = if settled && word != "needs" && !reply.is_empty() {
        let n = next(reply);
        if n == det { String::new() } else { n }
    } else {
        String::new()
    };
    (det, refs_vec, nx)
}

pub fn enrich_sections_with_model(row: &mut Value, st: Option<&State>, id: &str, word: &str, origin: &str, model: &str) {
    enrich_inner_with_model(row, st, id, word, origin, false, Some(model));
}
fn enrich_inner(row: &mut Value, st: Option<&State>, id: &str, word: &str, origin: &str, with_checks: bool) {
    enrich_inner_with_model(row, st, id, word, origin, with_checks, None);
}
fn enrich_inner_with_model(row: &mut Value, st: Option<&State>, id: &str, word: &str, origin: &str, with_checks: bool, pre_model: Option<&str>) {
    let sum = st.and_then(|s| s.ext.sum.get(id));
    let reply = sum.map_or("", |x| x.last_reply.as_ref());
    // what a turn in flight said before it is not how this turn went: links, checks and asks are a finished (or stopped) thread's
    let settled = !matches!(word, "running" | "monitoring");
    let model = pre_model.unwrap_or_else(|| st.and_then(|s| s.threads.get(id)).map_or("", |t| t.model.as_str()));

    // Fast path for non-live, non-needs rows without `checks` (99%+ of rows in `present.sections`,
    // especially when `sidebar.attention` is off): `detail`, `refs`, and `next` are pure functions of
    // `(word_is_done_idle, origin, summary, reply_line, last_reply)`, so we can short-circuit empty rows
    // and reuse cached results across `present.sections` calls with zero stale-data risk.
    if !with_checks && settled && word != "needs" {
        let Some(s) = st else {
            if let Some(o) = row.as_object_mut() {
                o.insert("detail".into(), Value::String(String::new()));
                o.insert("refs".into(), Value::Array(Vec::new()));
                o.insert("checks".into(), Value::String(String::new()));
                o.insert("next".into(), Value::String(String::new()));
                o.insert("model".into(), Value::String(model.into()));
            }
            return;
        };
        let summary = s.pebble.summary(id).unwrap_or("");
        let reply_line = sum.map_or("", |x| x.reply_line.as_str());
        if summary.is_empty() && reply_line.is_empty() && reply.is_empty() {
            if let Some(o) = row.as_object_mut() {
                o.insert("detail".into(), Value::String(String::new()));
                o.insert("refs".into(), Value::Array(Vec::new()));
                o.insert("checks".into(), Value::String(String::new()));
                o.insert("next".into(), Value::String(String::new()));
                o.insert("model".into(), Value::String(model.into()));
            }
            return;
        }
        let word_is_done_idle = matches!(word, "done" | "idle");
        let key = enrich_key(word_is_done_idle, origin, summary, reply_line, reply);
        if let Ok(cache) = enrich_cache().read() {
            if let Some(hit) = cache.get(&key) {
                if let Some(o) = row.as_object_mut() {
                    o.insert("detail".into(), Value::String(hit.detail.clone()));
                    o.insert("refs".into(), Value::Array(hit.refs.clone()));
                    o.insert("checks".into(), Value::String(String::new()));
                    o.insert("next".into(), Value::String(hit.next.clone()));
                    o.insert("model".into(), Value::String(model.into()));
                }
                return;
            }
        }
        let det = detail(s, id, word);
        let refs_vec = if !reply.is_empty() { refs(reply, origin) } else { Vec::new() };
        let nx = if !reply.is_empty() {
            let n = next(reply);
            if n == det { String::new() } else { n }
        } else {
            String::new()
        };
        if let Ok(mut cache) = enrich_cache().write() {
            if cache.len() >= ENRICH_CACHE_CAP {
                cache.clear();
            }
            cache.insert(key, EnrichCached {
                detail: det.clone(),
                refs: refs_vec.clone(),
                next: nx.clone(),
            });
        }
        if let Some(o) = row.as_object_mut() {
            o.insert("detail".into(), Value::String(det));
            o.insert("refs".into(), Value::Array(refs_vec));
            o.insert("checks".into(), Value::String(String::new()));
            o.insert("next".into(), Value::String(nx));
            o.insert("model".into(), Value::String(model.into()));
        }
        return;
    }

    let det = st.map_or_else(String::new, |s| detail(s, id, word));
    let refs_val = if settled && !reply.is_empty() { json!(refs(reply, origin)) } else { Value::Array(Vec::new()) };
    let chk = if with_checks && settled && !reply.is_empty() { checks(reply) } else { "" };
    let nx = if settled && word != "needs" && !reply.is_empty() { next(reply) } else { String::new() };
    let nx = if nx == det { String::new() } else { nx };
    if let Some(o) = row.as_object_mut() {
        o.insert("detail".into(), Value::String(det));
        o.insert("refs".into(), refs_val);
        o.insert("checks".into(), Value::String(chk.into()));
        o.insert("next".into(), Value::String(nx));
        o.insert("model".into(), Value::String(model.into()));
    }
}

/// Whether a thread is listed in Recently finished: its turn completed (`done`) within RECENT. One the person settled is still listed (settling
/// puts a row away from the sidebar, it does not say the result was read), a delegated child is not (its parent reports it).
pub fn is_recent(word: &str, activity: u64, now: u64, kid: bool) -> bool { word == "done" && !kid && now.saturating_sub(activity) <= RECENT }

static AGENDA: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
/// The Inbox's Reminders & tasks as the bots' ticker last read them (bots/ledger.rs `agenda_refresh`): the presenter is a function of the state, and
/// the reminders and the task board are the bots' world and the log's. Rows: `{id, kind: "reminder"|"task", title, when, status, project, owner, nav}`
/// (`status`: a reminder's "due" or "", a task's doing, blocked or todo; `nav`: the thread a press opens, "" for none).
pub fn agenda() -> Vec<Value> { AGENDA.lock().map(|g| g.clone()).unwrap_or_default() }
pub fn agenda_set(rows: Vec<Value>) { if let Ok(mut g) = AGENDA.lock() { *g = rows } }
/// The agenda as a section, null when there is nothing on it or the person searches for something its rows do not say. `q` qualifies a thread id.
/// Folded by default so non-due tasks do not fill the narrow sidebar; opens when the person saved it open, while searching, or whenever a reminder is due now.
pub fn agenda_section(rows: Vec<Value>, query: &str, open_saved: bool, q: impl Fn(&str) -> String) -> Value {
    let hit = |r: &Value| query.is_empty() || ["title", "project"].iter().any(|k| crate::sidebar::fuzzy_hit(r[*k].as_str().unwrap_or(""), query));
    let rows: Vec<Value> = rows.into_iter().filter(hit).map(|mut r| { let nav = r["nav"].as_str().unwrap_or("").to_string(); if !nav.is_empty() { r["nav"] = json!(q(&nav)); } r }).collect();
    if rows.is_empty() { return Value::Null }
    let has_due = rows.iter().any(|r| r["kind"] == "reminder" && r["status"] == "due");
    let open = open_saved || !query.is_empty() || has_due;
    let count = rows.len();
    json!({"id":"agenda","kind":"agenda","title":"Reminders & tasks","count":count,"fold":true,"open":open,"toggle":"sec:agenda","rows":if open { rows } else { vec![] }})
}

/// A live swarm's line: the member that worked last and the step it is on ("fable-ux: Writing the tests (2/5)"). `members` are its threads.
pub fn swarm_detail(st: &State, members: &[String]) -> String {
    let mut ms: Vec<(&String, &crate::state::Thread)> = members.iter().filter_map(|id| st.threads.get(id).map(|t| (id, t))).collect();
    ms.sort_by(|a, b| (b.1.turn == crate::state::Turn::Running).cmp(&(a.1.turn == crate::state::Turn::Running)).then(b.1.activity.cmp(&a.1.activity)));
    for (id, t) in ms {
        let word = if t.turn == crate::state::Turn::Running { "running" } else { "done" };
        let d = detail(st, id, word);
        if d.is_empty() { continue }
        let name = t.title.split(" \u{b7} ").next().unwrap_or("").trim();
        return cut(&if name.is_empty() { d } else { format!("{name}: {d}") }, LINE)
    }
    String::new()
}

