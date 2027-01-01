//! The threads a bot owns (bots/own.rs), as rows under the bot (docs/BOT-THREADS.md). The hub decides which are listed, in what order and in which
//! words, once for every client: the desktop's `bots` (screen.rs) and `bots.list` (bots/api.rs) carry the same `work`. A row is a thread's row like
//! any other (sections.rs `chat_row`), so each client draws it with the painter it has for a project's threads.
use super::sections::{self, Ctx};
use crate::{bots::own, state::State};
use serde_json::{json, Value};
use std::collections::HashSet;

/// Rows under an open bot before "n more". What asks, works or stopped is always listed.
pub const FEW: usize = 5;
/// The most rows sent at all: the rest is found with the search.
pub const MOST: usize = 60;

/// The key a bot's fold is kept by (`sidebar.fold.<key>`, the setting and the action a project's chevron has): the bot's place.
pub fn fold_key(bot: &str) -> String { match bot.split_once('~') { Some((link, b)) => format!("{link}~{}", own::place(b)), None => own::place(bot) } }
/// Whether `key` is the fold of a bot some state here knows.
pub fn folds(key: &str, known: impl Fn(&str) -> bool) -> bool { own::owner(key).is_some_and(|b| known(&b)) }
/// The session fold that lists all of a bot's threads ("n more").
pub fn all_key(bot: &str) -> String { format!("sec:bot:{bot}") }

/// Asks first, then what works, then a stop the person has not looked at, then the rest.
fn order(st: &State, id: &str, t: &crate::state::Thread, word: &str) -> u8 {
    use crate::state::visible::{abnormal, live, looked_of_thread};
    match word { "needs" => 0, w if live(w) => 1, w if abnormal(w) && !looked_of_thread(st, id, t) => 2, _ => 3 }
}

/// `bot`'s threads in `st`: `{rows, more, all, key, folded, running, needs, failed}`, null when it has none to list. `here`: the hub's own state, where folds
/// are kept (`st` is a linked machine's for a bot over there, `mark` then its marker).
pub fn work(here: &State, st: &State, c: &Ctx, bot: &str, name: &str, mark: &Value) -> Value {
    let key = fold_key(bot);
    let Some(ids) = st.pebble.project_threads(&key) else { return Value::Null };
    let mut ths: Vec<_> = ids.iter().filter_map(|id| {
        let t = st.threads.get(id).filter(|t| !t.deleted && !t.archived)?;
        // a thread one of these launched is its launcher's (its row stands for it), unless it asks for the person
        let word = crate::state::visible::status_of_thread(st, id, t);
        let kid = st.pebble.thread_parent(id).is_some_and(|p| p != id && ids.contains(p) && st.threads.get(p).is_some_and(|x| !x.deleted && !x.archived));
        let put_away = kid || crate::state::visible::settled_of_thread(t) || st.snooze_until.get(id).is_some_and(|u| *u > c.now);
        if st.run_hidden(id) || crate::state::visible::swarm_member(st, id) || word != "needs" && put_away { return None }
        if !c.query.is_empty() && !crate::sidebar::fuzzy_hit(&t.title, c.query) && !crate::sidebar::fuzzy_hit(name, c.query) { return None }
        Some((order(st, id, t, word), id, t))
    }).collect();
    if ths.is_empty() { return Value::Null }
    ths.sort_by(|a, b| a.0.cmp(&b.0).then(b.2.pinned.cmp(&a.2.pinned)).then(b.2.activity.cmp(&a.2.activity)).then(a.1.cmp(b.1)));
    let (needs, running) = (ths.iter().filter(|x| x.0 == 0).count(), ths.iter().filter(|x| x.0 == 1).count());
    // what failed and was not looked at since: a stop the person or a restart made is not news
    let failed = ths.iter().filter(|x| x.0 == 2 && crate::state::visible::status_of_thread(st, x.1, x.2) == "failed").count();
    let all = c.open.contains(&all_key(bot));
    let few = FEW.max(ths.iter().filter(|x| x.0 < 3).count()).min(MOST);
    let folded = c.query.is_empty() && sections::folded_at(here, &key) > 0;
    let more = if folded { 0 } else { ths.len().min(MOST).saturating_sub(few) };
    let rows: Vec<Value> = ths.iter().take(if folded { 0 } else { MOST }).map(|(_, id, t)| row(st, c, id, t, name, mark)).collect();
    json!({"rows": rows, "few": few, "more": more, "all": all, "allKey": all_key(bot), "key": key, "folded": folded, "running": running, "needs": needs, "failed": failed})
}
/// One of a bot's threads as a row: a thread's own, its place the bot's name (no cat: those are the bots', never a thread's).
pub fn row(st: &State, c: &Ctx, id: &str, t: &crate::state::Thread, name: &str, mark: &Value) -> Value {
    let mut r = sections::chat_row(st, c, id, t);
    r["project"] = json!(name); r["chat"] = json!(false); r["owned"] = json!(true); r["mark"] = mark.clone();
    if t.title.is_empty() { r["title"] = json!("New thread") }
    r
}
/// A bot's threads for a client that keeps its own folds of "n more" (`bots.list`).
pub fn listed(here: &State, st: &State, now: u64, bot: &str, name: &str, mark: &Value) -> Value {
    let open = HashSet::new();
    work(here, st, &Ctx { hub: "", now, query: "", open: &open, selected: "" }, bot, name, mark)
}

#[cfg(test)]
#[path = "botwork_tests.rs"]
mod tests;
