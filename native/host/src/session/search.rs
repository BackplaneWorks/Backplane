//! Search by what was said: `thread.search {q, thread?, limit?}` finds the messages (the person's and the agents', `MessagePosted`) whose text
//! has every word of `q`, newest first, across every live thread or in one (`thread`). 0.14's Find ("Type a word said in any thread") and the
//! thread menu's "Search in thread". The messages come from the index of what was said (index.rs), never a read of the whole log; titles are the
//! sidebar's rows plus `titles`: every live thread whose title has every word (the sidebar holds only its first page). Answer:
//! `{hits: [{thread, title, project, msg, role, text, at}], more, titles: [{thread, title, project}]}`; `text` is a line around the first word.
//! `thread.find {thread, q}`: find in one thread (Ctrl+F): every message with every word, oldest first, for next and previous (`find_for`).
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Hits per thread across all threads (one thread's own search has no such cap).
const PER_THREAD: usize = 3;

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3130..=0x318F | 0x3400..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF)
}

/// The words of a query, lower case; none for a query shorter than two characters (except a single CJK/Kana/Hangul character). Words in quotes are one: the
/// phrase as it stands, to the end while its second quote is not typed yet. A quote inside a word is a character of it (`"a":"b"`, 5"x7").
pub fn words(q: &str) -> Vec<String> {
    let q = q.trim().to_lowercase().replace(['\u{2018}', '\u{2019}'], "'").replace(['\u{201c}', '\u{201d}', '\u{201e}'], "\"");
    let (mut out, mut rest) = (Vec::new(), q.as_str());
    while !rest.is_empty() {
        let quoted = rest.strip_prefix('"');
        let end = match quoted {
            Some(r) => r.char_indices().find(|(i, c)| *c == '"' && r[i + 1..].chars().next().is_none_or(char::is_whitespace)).map_or(rest.len(), |(i, _)| i + 1),
            None => rest.find(char::is_whitespace).unwrap_or(rest.len()),
        };
        let word = rest[quoted.is_some() as usize..end].split_whitespace().collect::<Vec<_>>().join(" ");
        if !word.is_empty() { out.push(word) }
        rest = rest[end..].strip_prefix('"').filter(|_| quoted.is_some()).unwrap_or(&rest[end..]).trim_start();
    }
    let mut said = out.iter().flat_map(|w| w.chars());
    match (said.next(), said.next()) { (Some(c), None) if !is_cjk(c) => vec![], _ => out }
}
/// Where a word stands in a text on one line, in characters: as `index::has_all` finds it.
fn place_of_word(low: &str, word: &str) -> Option<usize> {
    if let Some(b) = low.find(word) { return Some(low[..b].chars().count()) }
    let (mut plain, mut at) = (String::new(), vec![]);
    for (i, c) in low.chars().enumerate() {
        if matches!(c, '\u{2018}' | '\u{2019}') { plain.push('\'') } else if word.is_ascii() { super::index::plain_letter(c, &mut plain) } else { plain.push(c) }
        at.resize(plain.len(), i);
    }
    plain.find(word).map(|b| at[b])
}

/// A line around the first word: up to 16 characters before it and 110 after (the word stays in view when the line is cut short), on one line, with … where it was cut.
pub fn snippet(text: &str, first: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = flat.to_lowercase();
    let chars: Vec<char> = flat.chars().collect();
    // the word's place in characters (lower-casing can change byte lengths, so count in the lowered text up to the hit)
    let at = place_of_word(&low, first).unwrap_or(0).min(chars.len());
    let (a, b) = (at.saturating_sub(16), (at + 110).min(chars.len()));
    format!("{}{}{}", if a > 0 { "…" } else { "" }, chars[a..b].iter().collect::<String>(), if b < chars.len() { "…" } else { "" })
}

/// Title hits per answer.
const TITLES: usize = 12;
/// The threads (id, title, last activity) whose title has every word, newest first, `n` at most.
pub fn titled<'a>(threads: impl Iterator<Item = (&'a str, &'a str, u64)>, ws: &[String], n: usize) -> Vec<String> {
    if ws.is_empty() { return vec![] }
    let mut v: Vec<(u64, &str)> = threads.filter(|(_, t, _)| { let low = t.to_lowercase(); ws.iter().all(|w| low.contains(w.as_str())) }).map(|(i, _, a)| (a, i)).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    v.into_iter().take(n).map(|(_, i)| i.to_string()).collect()
}

/// The live threads a search may show: (id → (title, project)), their last activity, and the ones the sidebar never lists (a bot's private run).
async fn live(hub: &Arc<Hub>) -> (HashMap<String, (String, String)>, HashMap<String, String>, HashMap<String, u64>, HashSet<String>) {
    let (meta, projects, activity): (HashMap<String, (String, String)>, HashMap<String, String>, HashMap<String, u64>) = {
        let m = hub.model().await;
        (m.threads.iter().filter(|(_, t)| !t.deleted).map(|(i, t)| (i.clone(), (t.title.clone(), t.project.clone()))).collect(),
         m.projects.iter().map(|(i, p)| (i.clone(), p.title.clone())).collect(),
         m.threads.iter().filter(|(_, t)| !t.deleted).map(|(i, t)| (i.clone(), t.activity.max(t.created))).collect())
    };
    let hidden: HashSet<String> = crate::statehost::policies()
        .and_then(|x| x.with_state(|st| meta.keys().filter(|i| st.run_hidden(i)).cloned().collect::<HashSet<String>>()))
        .unwrap_or_else(|| meta.keys().filter(|i| crate::state::is_mail_run_id(i)).cloned().collect());
    (meta, projects, activity, hidden)
}
fn place(projects: &HashMap<String, String>, pid: &str) -> String { if pid == crate::sidebar::SCRATCH { crate::sidebar::NO_PROJECT.to_string() } else if pid == crate::sidebar::CHATS { crate::sidebar::CHATS_TITLE.to_string() } else { projects.get(pid).cloned().unwrap_or_default() } }

fn place_of(st: &crate::state::State, pid: &str) -> String {
    if pid == crate::sidebar::SCRATCH { crate::sidebar::NO_PROJECT.to_string() }
    else if pid == crate::sidebar::CHATS { crate::sidebar::CHATS_TITLE.to_string() }
    else if let Some(bot) = crate::state::botplace::place_name([st], pid) { bot }
    else { st.projects.get(pid).map(|p| p.title.clone()).unwrap_or_default() }
}

/// The search across every live thread (or one, `thread`), from the index (index.rs): newest first, `limit` hits at most, at most 3 a thread
/// across threads; `more` when it stopped at the limit.
/// Uses `State::pebble` for sub-ms title search and per-hit metadata enrichment without cloning all 7,500+ threads.
pub async fn search_for(hub: &Arc<Hub>, q: &str, thread: &str, limit: usize) -> Value {
    let ws = words(q);
    if ws.is_empty() { return json!({"hits": [], "more": false, "titles": []}) }
    let store = hub.store.clone();
    let (one, ws2) = (thread.to_string(), ws.clone());

    // Fast path: when policy State (with PebbleIndex) is booted:
    // 1. Collect candidate docs under `idx.read()`, then immediately drop `idx.read()` (zero nested locks, zero disk I/O under lock).
    // 2. Filter candidate threads in ONE brief `policies().with_state` read.
    // 3. Verify candidate messages via `store.get()` completely lock-free!
    let has_policies = crate::statehost::policies().and_then(|p| p.with_state(|_| true)).unwrap_or(false);
    if has_policies {
        let (raw_hits, more) = tokio::task::spawn_blocking(move || {
            let idx = super::index::synced(&store);
            let cands = {
                let g = idx.read().unwrap_or_else(|e| e.into_inner());
                g.candidate_docs(&ws2, (!one.is_empty()).then_some(one.as_str()), true)
            };
            // Drop `idx.read()` BEFORE touching `policies()` or `store.get()`!
            let filtered: Vec<super::index::CandidateDoc> = crate::statehost::policies()
                .and_then(|p| p.with_state(|st| {
                    cands.into_iter().filter(|c| st.threads.get(&c.thread).is_some_and(|x| !x.deleted) && !st.run_hidden(&c.thread)).collect()
                }))
                .unwrap_or_default();
            super::index::verify_candidates(&store, &filtered, &ws2, if one.is_empty() { Some(PER_THREAD) } else { None }, limit)
        }).await.unwrap_or_default();

        let (hits, titles) = crate::statehost::policies()
            .and_then(|p| p.with_state(|st| {
                let hits: Vec<Value> = raw_hits.into_iter().map(|h| {
                    let (title, pid) = st.threads.get(&h.thread).map(|t| (t.title.clone(), t.project.clone())).unwrap_or_default();
                    json!({"thread": h.thread, "title": title, "project": place_of(st, &pid), "msg": h.msg, "role": h.role, "text": snippet(&h.text, &ws[0]), "at": h.at})
                }).collect();
                let titles: Vec<Value> = if !thread.is_empty() { vec![] } else {
                    st.pebble.search_titles(&ws, true, TITLES).into_iter().map(|slot| {
                        json!({"thread": slot.id, "title": slot.title, "project": place_of(st, &slot.project)})
                    }).collect()
                };
                (hits, titles)
            }))
            .unwrap_or_default();
        return json!({"hits": hits, "more": more, "titles": titles});
    }

    // Fallback path (unit tests without policy host started)
    let (meta, projects, activity, hidden) = live(hub).await;
    let keep_meta: HashSet<String> = meta.keys().filter(|i| !hidden.contains(*i)).cloned().collect();
    let (hits, more) = tokio::task::spawn_blocking(move || {
        let i = super::index::synced(&store); let i = i.read().unwrap_or_else(|e| e.into_inner());
        let keep = |t: &str| keep_meta.contains(t);
        i.query(&store, &ws2, (!one.is_empty()).then_some(one.as_str()), &keep, if one.is_empty() { Some(PER_THREAD) } else { None }, limit, true)
    }).await.unwrap_or_default();
    let hits: Vec<Value> = hits.into_iter().map(|h| {
        let (title, pid) = meta.get(&h.thread).cloned().unwrap_or_default();
        json!({"thread": h.thread, "title": title, "project": place(&projects, &pid), "msg": h.msg, "role": h.role, "text": snippet(&h.text, &ws[0]), "at": h.at})
    }).collect();
    let titles: Vec<Value> = if !thread.is_empty() { vec![] } else {
        titled(meta.iter().filter(|(i, _)| !hidden.contains(*i)).map(|(i, (t, _))| (i.as_str(), t.as_str(), activity.get(i).copied().unwrap_or(0))), &ws, TITLES)
            .into_iter().map(|i| { let (title, pid) = meta.get(&i).cloned().unwrap_or_default(); json!({"thread": i, "title": title, "project": place(&projects, &pid)}) }).collect()
    };
    json!({"hits": hits, "more": more, "titles": titles})
}

/// The most matches one thread's find answers.
pub const FIND_MAX: usize = 1000;
/// Find in a thread (Ctrl+F, the phones' find): every message of `thread` with every word of `q`, oldest first (the thread's order, for next and
/// previous; past FIND_MAX the newest FIND_MAX), each `{msg, role, at, text}` with `text` a line around the first word, and `total` (more than FIND_MAX: `more`).
pub async fn find_for(hub: &Arc<Hub>, thread: &str, q: &str) -> Value {
    let ws = words(q);
    if ws.is_empty() || thread.is_empty() { return json!({"q": q, "matches": [], "total": 0, "more": false}) }
    let store = hub.store.clone();
    let (one, ws2) = (thread.to_string(), ws.clone());
    let (found, more) = tokio::task::spawn_blocking(move || {
        let i = super::index::synced(&store); let i = i.read().unwrap_or_else(|e| e.into_inner());
        // the newest FIND_MAX when there are more (a find starts at the newest), put back in the thread's order
        let (mut v, more) = i.query(&store, &ws2, Some(one.as_str()), &|_| true, None, FIND_MAX, true); v.reverse(); (v, more)
    }).await.unwrap_or_default();
    let matches: Vec<Value> = found.iter().map(|h| json!({"msg": h.msg, "role": h.role, "at": h.at, "text": snippet(&h.text, &ws[0])})).collect();
    json!({"q": q, "matches": matches, "total": found.len(), "more": more})
}

pub struct Search;
impl RpcHandler for Search {
    fn methods(&self) -> &'static [&'static str] { &["thread.search", "thread.find"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let q = p["q"].as_str().unwrap_or("");
            if q.len() > 256 { return vec![json!({"t":"reply","id":id,"ok":false,"error":"The search is too long."})] }
            let thread = p["thread"].as_str().unwrap_or("");
            let r = if method == "thread.find" { find_for(hub, thread, q).await } else { search_for(hub, q, thread, p["limit"].as_u64().unwrap_or(40).clamp(1, 200) as usize).await };
            vec![json!({"t":"reply","id":id,"ok":true,"result":r})]
        })
    }
}

#[cfg(test)]
mod r124_search_tests {
    use super::words;

    #[test]
    fn single_cjk_character_is_searchable_while_single_latin_is_not() {
        assert_eq!(words("電"), vec!["電"]);
        assert_eq!(words("あ"), vec!["あ"]);
        assert_eq!(words("가"), vec!["가"]);
        assert!(words("a").is_empty());
        assert_eq!(words("ab"), vec!["ab"]);
    }
    #[test]
    fn words_in_quotes_are_one_and_a_quote_inside_a_word_is_its_own() {
        for q in ["\"Purple  lattice\"", "\u{201c}purple lattice\u{201d}", "\"purple lattice"] { assert_eq!(words(q), ["purple lattice"], "{q}"); }
        assert_eq!(words("net \"purple lattice\" board"), ["net", "purple lattice", "board"]);
        assert_eq!(words("\"a\":\"bc\" x"), ["a\":\"bc", "x"]); assert_eq!(words("5\"x7\" it\u{2019}s"), ["5\"x7\"", "it's"]);
        for q in ["\"", "\"\"", "\" \"", "\"a", "\"a\""] { assert!(words(q).is_empty(), "{q}"); }
        assert_eq!(words("\"電"), ["電"]);
    }
    #[test]
    fn a_line_stands_around_the_word_as_it_was_found() {
        let text = format!("{} la R\u{e9}sistance d\u{e9}passe", "mot ".repeat(20));
        assert!(super::snippet(&text, "resistance").ends_with("la R\u{e9}sistance d\u{e9}passe")); assert!(super::snippet(&text, "resistance").chars().count() < 45);
        assert!(super::snippet(&format!("{} it doesn\u{2019}t", "so ".repeat(30)), "doesn't").ends_with("doesn\u{2019}t"));
    }
}

