//! One-round-trip reads by hashed parts (docs/PHONE-DATA.md, Parts and their hashes): `thread.open` and `shell.sync`.
//! Each part of a screen goes with a short hash of it as sent; a client that holds a part sends its hash back in `have`, and the part is left out. The parts are
//! what the single reads answer (`thread.entries`, `thread.work`, `thread.queue`, `thread.buy`, `viewer.rail`, the lists), read by those same handlers, so a
//! bundled read and its pieces can never disagree.
use super::*;
use sha2::{Digest, Sha256};

/// A part's hash: the first 8 bytes of SHA-256 over its JSON, as hex. Opaque to clients.
/// Streams JSON directly into the hasher without allocating an intermediate `String`.
fn part_hash(v: &impl serde::Serialize) -> String {
    struct HashWriter(Sha256);
    impl std::io::Write for HashWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> { self.0.update(buf); Ok(buf.len()) }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut w = HashWriter(Sha256::new());
    let _ = serde_json::to_writer(&mut w, v);
    hex::encode(&w.0.finalize()[..8])
}
fn held<'a>(have: &'a Value, key: &str) -> Option<&'a str> { have.get(key).and_then(Value::as_str) }
/// A part into a reply: its hash into `h` under `key`, the part itself under `wire` unless the client holds it as it is. Whether it was sent.
fn put(out: &mut serde_json::Map<String, Value>, h: &mut serde_json::Map<String, Value>, have: &Value, key: &str, wire: &str, v: Value) -> bool {
    let x = part_hash(&v); let send = held(have, key) != Some(x.as_str());
    if send { out.insert(wire.into(), v); }
    h.insert(key.into(), json!(x)); send
}

fn take_field(page: &mut Value, key: &str) -> Value {
    page.as_object_mut().and_then(|o| o.remove(key)).unwrap_or(Value::Null)
}

fn take_array(page: &mut Value, key: &str) -> Vec<Value> {
    match take_field(page, key) { Value::Array(rows) => rows, _ => Vec::new() }
}

/// Maximum log delta lines scanned to prove a thread was untouched since `sinceSeq`.
const THREAD_FAST_SCAN_MAX: u64 = 512;

/// `thread.open {thread, limit?, have?, sinceSeq?, epoch?, paras?, system?}` → `{sub, thread?, ids?, entries, next?, work?, queue?, buy?, rail?, h?, seq, epoch, unchanged?, paras?}`:
/// subscribes (as `subscribe {topic:"thread"}`) and answers the newest page and the panels, each part only when the client's hash for it differs.
/// When `epoch` matches `hub.epoch`, `sinceSeq` is valid, the thread is local and idle, and no log line since `sinceSeq` touched `thread`, returns
/// `{sub, seq, epoch, unchanged: true, entries: []}` immediately without re-reading entries or panels.
pub(super) async fn thread_open(hub: &Arc<Hub>, c: &mut Conn, subs: &mut Subs, p: &Value, is_browser: bool) -> Result<Value, Value> {
    let th = s(p, "thread").to_string();
    let is_far = hub.far().map_or(false, |f| f.has(&th));
    let (known, is_running) = {
        let m = hub.model().await;
        match m.threads.get(&th).filter(|t| !t.deleted) {
            Some(t) => (true, t.turn == "running"),
            None => (is_far, false),
        }
    };
    if !known { return Err(err("unknown thread")) }
    if live::asked(p) { live::caught_up(hub, subs.live.seen).await }
    let before_seq = hub.store.len() as u64;
    // Opening a local thread marks its newest reply read (same as view.open), so Recently finished clears Unread across Web/iOS/Android. This reply shows it, and
    // the write follows: the person does not wait for the disk (`Policy::read_now`).
    let read_marked = !is_far && crate::statehost::policy_for(hub).is_some_and(|pol| pol.read_now(&th, crate::hub::now_ms() / 1000, |evs| hub.commit_later(evs)));
    let have = p.get("have").filter(|h| h.is_object()).cloned().unwrap_or(json!({}));
    if !is_far && !is_running && !read_marked
        && p["epoch"].as_str() == Some(hub.epoch.as_str())
        && held(&have, "@thread").is_some()
        && held(&have, "@ids").is_some()
        && held(&have, "@work").is_some()
        && held(&have, "@queue").is_some()
    {
        if let Some(since_seq) = p["sinceSeq"].as_u64() {
            if since_seq <= before_seq && before_seq - since_seq <= THREAD_FAST_SCAN_MAX {
                let untouched = if since_seq == before_seq {
                    true
                } else {
                    match hub.store.range(since_seq as usize, before_seq as usize) {
                        Ok(lines) => !lines.iter().any(|l| {
                            l.contains(&th) || l.contains("\"AskClosed\"") || l.contains("secret.ask") || l.contains(crate::present::suggest::ON)
                        }),
                        Err(_) => false,
                    }
                };
                if untouched {
                    // Verify ephemeral in-memory work/queue state also matches the client's hashes.
                    let w = call(hub, c, "thread.work", &json!({"thread": th}), is_browser).await.unwrap_or(Value::Null);
                    let q = call(hub, c, "thread.queue", &json!({"thread": th}), is_browser).await.unwrap_or(Value::Null);
                    if held(&have, "@work") == Some(part_hash(&w).as_str())
                        && held(&have, "@queue") == Some(part_hash(&q).as_str())
                        && hub.store.len() as u64 == before_seq
                    {
                        subs.next += 1;
                        subs.subs.push((subs.next, Topic::Thread(th.clone())));
                        if hub.store.len() as u64 == before_seq {
                            let mut r = json!({
                                "sub": subs.next,
                                "seq": before_seq,
                                "epoch": hub.epoch,
                                "unchanged": true,
                                "entries": []
                            });
                            if live::asked(p) { r["paras"] = live::begin(hub, &mut subs.live, subs.next, &th).await }
                            return Ok(r);
                        }
                        // An event landed concurrently; drop the speculative sub and fall through to full hash-diff.
                        subs.subs.pop();
                    }
                }
            }
        }
    }
    // The cursor is read before the page, and from the model (a line is in the store a moment before it): a line this reply does not show is after
    // its `seq`. A cursor past a reply the page lacks would answer the next open "unchanged" without it, had the socket dropped before the push.
    let seq = hub.model().await.lines as u64;
    let mut page = entries(hub, &json!({"thread": th, "limit": limit_of(p, 40, 32)})).await?;
    let mut panels = serde_json::Map::new();
    for (key, m) in [("work", "thread.work"), ("queue", "thread.queue"), ("buy", "thread.buy"), ("rail", "viewer.rail")] {
        // a panel this thread has none of (no folder for a rail) is null, never a failed open
        let mut q = json!({"thread": th});
        if key == "rail" && p["system"] == true { q["system"] = json!(true) } // the app has the System page (as `viewer.rail`)
        let v = call(hub, c, m, &q, is_browser).await.unwrap_or(Value::Null);
        panels.insert(key.into(), v);
    }
    // subscribed once the reads are done: the pushes after this are news to what was read
    subs.next += 1; subs.subs.push((subs.next, Topic::Thread(th.clone()))); far_seed(hub, subs, &th);
    // (what this reply says, not what the mirror says by now: a prediction that went during the reads is still pushed)
    if is_far { subs.far_suggest.insert(th.clone(), page["thread"]["suggest"].as_str().unwrap_or("").to_string()); }
    let (mut out, mut h) = (serde_json::Map::new(), serde_json::Map::new());
    out.insert("sub".into(), json!(subs.next));
    if live::asked(p) { out.insert("paras".into(), live::begin(hub, &mut subs.live, subs.next, &th).await); }
    out.insert("seq".into(), json!(seq));
    out.insert("epoch".into(), json!(hub.epoch));
    put(&mut out, &mut h, &have, "@thread", "thread", take_field(&mut page, "thread"));
    let list = take_array(&mut page, "entries");
    let ids = Value::Array(list.iter().map(|e| e["id"].clone()).collect());
    if put(&mut out, &mut h, &have, "@ids", "ids", ids) { out.insert("next".into(), take_field(&mut page, "next")); }
    // an entry's hash rides on the entry (`h`), not in the reply's `h`: the client keeps it with the entry, and a warm open costs no list of them
    let sent: Vec<Value> = list.into_iter().filter_map(|mut e| { let x = part_hash(&e); let id = e["id"].as_str().unwrap_or("").to_string();
        (held(&have, &id) != Some(x.as_str())).then(|| { e["h"] = json!(x); e }) }).collect();
    out.insert("entries".into(), Value::Array(sent));
    for key in ["work", "queue", "buy", "rail"] { let v = panels.remove(key).unwrap_or(Value::Null); put(&mut out, &mut h, &have, &format!("@{key}"), key, v); }
    out.insert("h".into(), Value::Object(h));
    Ok(Value::Object(out))
}

const SHELL_SNAP_CHUNK: usize = 64;
const SHELL_THREAD_CHUNK: usize = 512;

async fn shell_snaps(hub: &Hub, all_ids: &[String]) -> HashMap<String, ThreadSnap> {
    let cached_previews = ThreadSnap::snapshot_previews(hub.store.path(), all_ids.iter().map(String::as_str));
    let mut snaps = HashMap::with_capacity(all_ids.len());
    // A change between reads can otherwise show only the second of two renames.
    // Retry once. If writes keep coming, finish in bounded groups. The connection
    // subscribed before capture and will send those changes after this reply.
    'retry: for attempt in 0..2 {
        snaps.clear();
        let mut lines = None;
        for (i, chunk) in all_ids.chunks(SHELL_SNAP_CHUNK).enumerate() {
            if i > 0 { tokio::task::yield_now().await; }
            let g = hub.model().await;
            if attempt == 0 && lines.is_some_and(|n| n != g.lines) { continue 'retry }
            lines = Some(g.lines);
            ThreadSnap::capture_many_with_previews_into(&g, chunk.iter().map(String::as_str), &cached_previews, &mut snaps);
        }
        break;
    }
    snaps
}

async fn shell_local_raw(hub: &Hub, proj_ids: &[String]) -> Vec<(String, u32, u64)> {
    if proj_ids.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(String, u32, u64)> = Vec::new();
    // Bound every `model.read` hold to at most `SHELL_THREAD_CHUNK` threads so a large
    // project never holds `model.read` across 10k+ threads. Retry chunked up to twice if
    // project membership changes mid-scan; if membership keeps racing, finish chunked
    // and deduplicate by thread ID (the connection's `lists` subscription delivers any
    // concurrent moves immediately after this reply).
    'retry: for attempt in 0..3 {
        out.clear();
        let mut seen: Option<std::collections::HashSet<String>> = (attempt == 2).then(std::collections::HashSet::new);
        let mut membership = None;
        let mut pidx: usize = 0;
        // Take groups from the end. A swap_remove can then move a previously
        // read ID into the unread prefix (deduplicated below), never the reverse.
        let mut before = usize::MAX;
        let mut chunk_i: usize = 0;
        while pidx < proj_ids.len() {
            if chunk_i > 0 {
                tokio::task::yield_now().await;
            }
            chunk_i += 1;
            let g = hub.model().await;
            if attempt < 2 && membership.is_some_and(|n| n != g.membership_seq) {
                continue 'retry;
            }
            membership = Some(g.membership_seq);
            let mut budget = SHELL_THREAD_CHUNK;
            while pidx < proj_ids.len() && budget > 0 {
                let pid = &proj_ids[pidx];
                if pid.is_empty() || pid == crate::sidebar::SCRATCH {
                    pidx += 1;
                    before = usize::MAX;
                    continue;
                }
                let Some(bucket) = g.threads_by_project.get(pid.as_str()) else {
                    pidx += 1;
                    before = usize::MAX;
                    continue;
                };
                let slice = bucket.as_slice();
                let end = before.min(slice.len());
                before = end.saturating_sub(budget);
                budget -= end - before;
                for id in &slice[before..end] {
                    if crate::state::is_mail_run_id(id) {
                        continue;
                    }
                    let Some(t) = g.threads.get(id.as_str()) else {
                        continue;
                    };
                    if t.deleted || t.archived {
                        continue;
                    }
                    if let Some(ref mut s) = seen {
                        if !s.insert(id.clone()) {
                            continue;
                        }
                    }
                    out.push((id.clone(), pidx as u32, ms(t.activity.max(t.created))));
                }
                if before == 0 {
                    pidx += 1;
                    before = usize::MAX;
                }
            }
        }
        break;
    }
    out
}

/// `shell.sync {have?, settled?=25, open?, sinceSeq?, epoch?}` → `{projects?, threads?, sections?, removed?, h?, sub, seq, epoch, unchanged?}`:
/// the sidebar in one reply, and a `lists` subscription. Per project its active and pinned threads and its newest `settled` settled ones; an idle child
/// (a subagent, a subthread) only with its parent listed. A project goes again, with all of its listed threads, only when the hash of the two together
/// differs from the client's (`have["p:<id>"]`); `removed` names the held projects that are gone.
/// When `epoch` matches `hub.epoch`, `sinceSeq == store.len()`, there are no linked far machines, and `@sections`/`@open` match, returns
/// `{sub, seq, epoch, unchanged: true}` immediately without re-scanning projects, threads, or sidebar sections.
pub(super) async fn shell_sync(hub: &Arc<Hub>, c: &mut Conn, subs: &mut Subs, p: &Value, is_browser: bool) -> Result<Value, Value> {
    let have = p.get("have").filter(|h| h.is_object()).cloned().unwrap_or(json!({}));
    let settled_n = p["settled"].as_u64().map_or(25, |n| (n as usize).clamp(1, 200));
    let mut sec_q = json!({});
    if p.get("open").is_some_and(Value::is_array) { sec_q["open"] = p["open"].clone(); }
    if p["machine"].as_str().is_some_and(|m| !m.is_empty()) { sec_q["machine"] = p["machine"].clone(); }
    let open_hash = part_hash(&json!([sec_q, settled_n]));
    let cur_seq = hub.model().await.lines as u64; // (not the store's length: the rows below are the model's, which has a line a moment later)
    if hub.far().is_none()
        && p["epoch"].as_str() == Some(hub.epoch.as_str())
        && p["sinceSeq"].as_u64() == Some(cur_seq)
        && held(&have, "@sections").is_some()
        && held(&have, "@open") == Some(open_hash.as_str())
    {
        let any_running = {
            let m = hub.model().await;
            m.active_turns
                .iter()
                .any(|id| m.threads.get(id).is_some_and(|t| !t.deleted && t.turn == "running"))
        };
        if !any_running && hub.store.len() as u64 == cur_seq {
            subs.next += 1;
            subs.subs.push((subs.next, Topic::Lists));
            if hub.store.len() as u64 == cur_seq {
                return Ok(json!({
                    "sub": subs.next,
                    "seq": cur_seq,
                    "epoch": hub.epoch,
                    "unchanged": true
                }));
            }
            subs.subs.pop();
        }
    }
    let mut projects: Vec<Value> = vec![]; let mut before = Value::Null;
    loop { // every project, a page at a time
        let mut q = json!({"limit": 200}); if !before.is_null() { q["before"] = before; }
        let mut r = call(hub, c, "projects.list", &q, is_browser).await?;
        projects.extend(take_array(&mut r, "projects"));
        before = take_field(&mut r, "next"); if before.is_null() || projects.len() > 2000 { break }
    }
    let sections = call(hub, c, "sidebar.sections", &sec_q, is_browser).await.unwrap_or(Value::Null);
    subs.next += 1; subs.subs.push((subs.next, Topic::Lists));

    // Pre-index the non-empty requested project IDs BEFORE acquiring `model.read` so we skip every
    // projectless, scratch, removed, or unlisted thread without cloning its ID (also makes `home.at`
    // moved-thread filtering unnecessary since `projects` only carries non-empty project IDs).
    let mut proj_ids: Vec<String> = Vec::with_capacity(projects.len());
    let mut proj_idx: HashMap<String, u32> = HashMap::with_capacity(projects.len());
    for pr in &projects {
        if let Some(id) = pr["id"].as_str().filter(|id| !id.is_empty()) {
            if !proj_idx.contains_key(id) {
                let idx = proj_ids.len() as u32;
                proj_ids.push(id.to_string());
                proj_idx.insert(id.to_string(), idx);
            }
        }
    }

    let local_raw: Vec<(String, u32, u64)> = shell_local_raw(hub, &proj_ids).await;

    // Collect local active/settled thread keys per requested project in one state pass, moving `id`
    // out of `local_raw` (zero duplicate String clones under `state.read`).
    let mut local_by_idx: Vec<(Vec<(u64, String)>, Vec<(u64, String)>)> = (0..proj_ids.len()).map(|_| (Vec::new(), Vec::new())).collect();
    if !local_raw.is_empty() {
        let mut local_raw_opt = Some(local_raw);
        let mut collect_local = |st: Option<&crate::state::State>| {
            let Some(raw) = local_raw_opt.take() else { return };
            for (id, pidx, act_ms) in raw {
                if st.is_some_and(|s| s.run_hidden(&id)) { continue }
                let (_, settled, settled_at) = st.and_then(|s| s.threads.get(&id)).map(shelf_flags).unwrap_or((false, false, 0));
                let entry = &mut local_by_idx[pidx as usize];
                if settled {
                    entry.1.push((settled_at, id));
                } else {
                    entry.0.push((act_ms, id));
                }
            }
        };
        if crate::statehost::with_state_of(hub, |st| collect_local(Some(st)))
            .or_else(|| crate::statehost::policies().and_then(|pol| pol.with_state(|st| collect_local(Some(st)))))
            .is_none()
        {
            collect_local(None);
        }
    }
    let mut local_by_proj: HashMap<String, (Vec<(u64, String)>, Vec<(u64, String)>)> =
        proj_ids.into_iter().zip(local_by_idx).collect();

    let (join, mut far_by_proj) = with_far(hub, "", |far, un, _| (un.far.clone(), machines::thread_keys_by_project(far, "", un.far, false)));

    let mut per_project: Vec<(Value, String, Vec<String>)> = Vec::with_capacity(projects.len());
    let mut all_ids: Vec<String> = Vec::new();
    let mut all_seen: HashSet<String> = HashSet::new();
    for pr in projects {
        let id = pr["id"].as_str().unwrap_or("").to_string(); if id.is_empty() { continue }
        let (mut active, mut settled) = local_by_proj.remove(&id).unwrap_or_default();
        if let Some((fa, fs)) = far_by_proj.remove(&id) {
            active.extend(fa);
            settled.extend(fs);
        }
        active.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        active.truncate(200);
        settled.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        settled.truncate(settled_n);
        let mut ids: Vec<String> = Vec::with_capacity(active.len() + settled.len());
        for (_, tid) in active.into_iter().chain(settled.into_iter()) {
            if all_seen.insert(tid.clone()) { all_ids.push(tid.clone()); }
            ids.push(tid);
        }
        per_project.push((pr, id, ids));
    }

    let mut snaps = shell_snaps(hub, &all_ids).await;
    previews::fill(hub, &mut snaps).await;
    previews::trim(hub.store.path(), &snaps);
    let asks = open_ask_counts(hub);
    let built = thread_rows_batch_from_snaps(hub, &snaps, &all_ids, &asks, &join);

    let (mut out, mut h) = (serde_json::Map::new(), serde_json::Map::new());
    let (mut rows, mut threads, mut seen) = (vec![], vec![], HashSet::new());
    for (pr, id, ids) in per_project {
        let mut ts: Vec<Value> = ids.iter().filter_map(|tid| built.get(tid).cloned()).collect();
        let listed: HashSet<String> = ts.iter().filter_map(|t| t["id"].as_str().map(str::to_string)).collect();
        // an idle child whose parent is not listed would stand alone among the project's threads: it comes with its parent's shelf
        ts.retain(|t| { let parent = t["parent"].as_str().unwrap_or(""); parent.is_empty() || listed.contains(parent) || t["state"] != "idle" || t["pinned"] == true });
        let key = format!("p:{id}"); seen.insert(key.clone());
        let x = part_hash(&(&pr, &ts));
        if held(&have, &key) != Some(x.as_str()) { rows.push(pr); threads.extend(ts); }
        h.insert(key, json!(x));
    }
    if !rows.is_empty() { out.insert("projects".into(), Value::Array(rows)); out.insert("threads".into(), Value::Array(threads)); }
    let gone: Vec<Value> = have.as_object().into_iter().flatten().filter_map(|(k, _)| k.strip_prefix("p:").filter(|_| !seen.contains(k)).map(|i| json!(i))).collect();
    if !gone.is_empty() { out.insert("removed".into(), Value::Array(gone)); }
    put(&mut out, &mut h, &have, "@sections", "sections", sections);
    h.insert("@open".into(), json!(open_hash));
    out.insert("h".into(), Value::Object(h));
    out.insert("sub".into(), json!(subs.next));
    // A later write might be absent from the sections or project list already read.
    out.insert("seq".into(), json!(cur_seq));
    out.insert("epoch".into(), json!(hub.epoch));
    Ok(Value::Object(out))
}

/// A subagent's view by parts (feature `subview`, `parts:1`): `{thread, key, head?, ids?, entries, h}` against the parts `have` holds. `head` is the view without its
/// entries, `ids` its entries' ids oldest → newest, `entries` those new or changed (each with its `h`). `held` is updated to what the client holds after this.
pub fn sub_parts(thread: &str, key: &str, view: &Value, held: &mut HashMap<String, String>) -> Value {
    let have = Value::Object(held.iter().map(|(k, v)| (k.clone(), json!(v))).collect());
    let (mut out, mut h) = (serde_json::Map::new(), serde_json::Map::new());
    out.insert("thread".into(), json!(thread)); out.insert("key".into(), json!(key));
    let mut head = view.clone(); let list = take_array(&mut head, "entries");
    put(&mut out, &mut h, &have, "@head", "head", head);
    put(&mut out, &mut h, &have, "@ids", "ids", Value::Array(list.iter().map(|e| e["id"].clone()).collect()));
    let mut sent = vec![]; let mut now: HashMap<String, String> = h.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect();
    for mut e in list {
        let x = part_hash(&e); let id = e["id"].as_str().unwrap_or("").to_string();
        if held.get(&id) != Some(&x) { e["h"] = json!(x); sent.push(e); }
        now.insert(id, x);
    }
    out.insert("entries".into(), Value::Array(sent)); out.insert("h".into(), Value::Object(h));
    *held = now; Value::Object(out)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_project_hash_matches_materialized_json() {
        let project = json!({"name":"α","id":"p"});
        for rows in [vec![], vec![json!({"id":"a","info":[null,true,"\n"]}), json!({"id":"b","n":1.25})]] {
            let old = json!([project, rows]);
            let pair = (&project, &rows);
            assert_eq!(serde_json::to_vec(&pair).unwrap(), serde_json::to_vec(&old).unwrap());
            assert_eq!(part_hash(&pair), part_hash(&old));
        }
    }

    #[test]
    fn owned_pages_keep_order_and_cursor_with_missing_arrays() {
        let mut projects = vec![];
        for (mut page, next) in [
            (json!({"projects":[1,2],"next":"a"}), json!("a")),
            (json!({"next":"b"}), json!("b")),
            (json!({"projects":false,"next":"c"}), json!("c")),
            (json!({"projects":[3]}), Value::Null),
        ] {
            projects.extend(take_array(&mut page, "projects"));
            assert_eq!(take_field(&mut page, "next"), next);
        }
        assert_eq!(Value::Array(projects), json!([1,2,3]));
        let mut page = json!({"thread":{"id":"t"},"next":42});
        assert_eq!(take_field(&mut page, "thread"), json!({"id":"t"}));
        assert!(take_array(&mut page, "entries").is_empty());
        assert_eq!(take_field(&mut page, "next"), json!(42));
    }

    #[test]
    fn sub_parts_preserves_cold_and_held_reply_bytes() {
        let view = json!({"title":"T","entries":[{"id":"a","text":"hello"}],"next":7});
        let head = json!({"title":"T","next":7});
        let hashes = json!({"@head":part_hash(&head),"@ids":part_hash(&json!(["a"]))});
        let cold = json!({"thread":"t","key":"k","head":head,"ids":["a"],
            "entries":[{"id":"a","text":"hello","h":part_hash(&view["entries"][0])}],"h":hashes});
        let warm = json!({"thread":"t","key":"k","entries":[],"h":hashes});
        let mut held = HashMap::new();
        for expected in [cold, warm] {
            let actual = sub_parts("t", "k", &view, &mut held);
            assert_eq!(serde_json::to_vec(&actual).unwrap(), serde_json::to_vec(&expected).unwrap());
        }
    }

    #[test]
    fn shell_sync_capture_many_and_project_intern_parity_and_bench() {
        let now = 1_798_534_800u64;
        let mut m = crate::model::Model::default();
        for p in 0..115usize {
            let pid = format!("p_{p:03}");
            m.projects.insert(pid.clone(), crate::model::ProjectMeta {
                title: format!("Project {p}"),
                root: format!("/w/p_{p:03}"),
                removed: false,
            });
        }
        let mut all_ids = Vec::with_capacity(3000);
        for i in 0..16_000usize {
            let tid = format!("t_{i:05}");
            let pid = if i < 20 { String::new() } else { format!("p_{:03}", i % 115) };
            m.threads.insert(tid.clone(), crate::model::ThreadMeta {
                project: pid,
                title: format!("Thread {i}"),
                created: now - (i as u64) * 10,
                activity: now - (i as u64) * 5,
                ..Default::default()
            });
            if i < 3000 {
                all_ids.push(tid);
            }
        }
        let store_path = std::path::PathBuf::from("/bp-test-shell-sync-parity.jsonl");
        {
            let mut c = PREVIEWS.lock().unwrap();
            for (idx, id) in all_ids.iter().enumerate() {
                if idx < 2500 {
                    c.insert((store_path.clone(), id.clone()), (m.tip(id), format!("Preview {idx}")));
                } else if idx < 2750 {
                    // Stale tip: must miss cache and fall back to preview_snap.
                    c.insert((store_path.clone(), id.clone()), ((999, 1, 0, 0), format!("Stale {idx}")));
                }
            }
        }

        // 1. Parity: capture_many_with_previews vs per-id ThreadSnap::capture
        let cached_previews = ThreadSnap::snapshot_previews(&store_path, all_ids.iter().map(String::as_str));
        let fast_snaps = ThreadSnap::capture_many_with_previews(&m, all_ids.iter().map(String::as_str), &cached_previews);
        let mut ref_snaps = HashMap::new();
        for id in &all_ids {
            if let Some(s) = ThreadSnap::capture(&store_path, &m, id) {
                ref_snaps.insert(id.clone(), s);
            }
        }
        assert_eq!(fast_snaps.len(), ref_snaps.len());
        for id in &all_ids {
            let a = &fast_snaps[id];
            let b = &ref_snaps[id];
            assert_eq!(a.tip, b.tip);
            assert_eq!(a.preview, b.preview);
            assert_eq!(a.preview_snap.is_some(), b.preview_snap.is_some());
        }

        // 2. Parity: project-interned model scan + post-lock moved_thread filter vs inline moved_thread
        let at = json!({"link": "lnk1", "name": "far"}).to_string();
        let far_has: HashSet<String> = (0..10).map(|i| crate::net::far::id("lnk1", &format!("t_{i:05}"))).collect();
        let moved_ref = |id: &str, project: &str| {
            crate::net::homemove::moved_thread(&at, id, Some(project), &|x| far_has.contains(x)).is_some()
        };
        let t_scan_before = std::time::Instant::now();
        let mut ref_raw: Vec<(String, String, u64)> = m.threads.iter()
            .filter(|(id, t)| !t.deleted && !t.archived && t.project != crate::sidebar::SCRATCH && !crate::state::is_mail_run_id(id) && !moved_ref(id, &t.project))
            .map(|(id, t)| (id.clone(), t.project.clone(), ms(t.activity.max(t.created))))
            .collect();
        let scan_before_ms = t_scan_before.elapsed().as_secs_f64() * 1000.0;

        let home_move_link: Option<String> = serde_json::from_str::<Value>(&at).ok()
            .and_then(|v| v.get("link").and_then(Value::as_str).filter(|l| !l.is_empty()).map(str::to_string));
        let t_scan_after = std::time::Instant::now();
        let mut proj_intern: Vec<String> = Vec::with_capacity(m.projects.len() + 2);
        let mut proj_idx: HashMap<&str, u32> = HashMap::with_capacity(m.projects.len() + 2);
        let mut fast_raw: Vec<(String, u32, u64)> = Vec::with_capacity(m.threads.len());
        for (id, t) in &m.threads {
            if t.deleted || t.archived || t.project == crate::sidebar::SCRATCH || crate::state::is_mail_run_id(id) {
                continue;
            }
            let pidx = match proj_idx.get(t.project.as_str()) {
                Some(&idx) => idx,
                None => {
                    let idx = proj_intern.len() as u32;
                    proj_intern.push(t.project.clone());
                    proj_idx.insert(t.project.as_str(), idx);
                    idx
                }
            };
            fast_raw.push((id.clone(), pidx, ms(t.activity.max(t.created))));
        }
        let scan_after_lock_ms = t_scan_after.elapsed().as_secs_f64() * 1000.0;
        if let Some(link) = home_move_link.as_deref() {
            if let Some(empty_idx) = proj_intern.iter().position(|p| p.is_empty()).map(|i| i as u32) {
                fast_raw.retain(|(id, pidx, _)| {
                    if *pidx != empty_idx || id.is_empty() || crate::net::far::is(id) {
                        return true;
                    }
                    !far_has.contains(&crate::net::far::id(link, id))
                });
            }
        }
        let mut fast_expanded: Vec<(String, String, u64)> = fast_raw.into_iter().map(|(id, pi, a)| (id, proj_intern[pi as usize].clone(), a)).collect();
        ref_raw.sort();
        fast_expanded.sort();
        assert_eq!(fast_expanded, ref_raw);

        // 3. Benchmark: model.read lock-hold for capture_many (3k threads)
        let t_cap_before = std::time::Instant::now();
        let mut before_map = HashMap::new();
        for id in &all_ids {
            if let Some(s) = ThreadSnap::capture(&store_path, &m, id) {
                before_map.insert(id.clone(), s);
            }
        }
        let cap_before_ms = t_cap_before.elapsed().as_secs_f64() * 1000.0;
        std::hint::black_box(&before_map);

        let snap_pre = ThreadSnap::snapshot_previews(&store_path, all_ids.iter().map(String::as_str));
        let t_cap_after = std::time::Instant::now();
        let after_map = ThreadSnap::capture_many_with_previews(&m, all_ids.iter().map(String::as_str), &snap_pre);
        let cap_after_lock_ms = t_cap_after.elapsed().as_secs_f64() * 1000.0;
        std::hint::black_box(&after_map);

        eprintln!(
            "BENCH shell_sync model.read (16k scan + 3k capture): scan {scan_before_ms:.3}ms -> {scan_after_lock_ms:.3}ms ({:.2}x), capture {cap_before_ms:.3}ms -> {cap_after_lock_ms:.3}ms ({:.2}x)",
            scan_before_ms / scan_after_lock_ms.max(0.001),
            cap_before_ms / cap_after_lock_ms.max(0.001),
        );

        // Clean up test entries from global PREVIEWS.
        PREVIEWS.lock().unwrap().retain(|(p, _), _| *p != store_path);
    }

    #[tokio::test]
    async fn shell_sync_chunked_capture_and_row_batch_parity() {
        let dir = crate::plat::tmp::dir("shell-sync-chunked-parity");
        let hub = Hub::start(
            crate::hub::Cfg { home: dir.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let mut batch = vec![
            json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/tmp/p1","at":1}),
            json!({"$":"ProjectCreated","id":"p2","title":"P2","root":"/tmp/p2","at":2}),
        ];
        // > 512 threads so both chunked capture_many_with_previews_into and ThreadRowBatch::build exercise >= 3 chunks
        let mut all_ids = Vec::with_capacity(620);
        for i in 0..600usize {
            let pid = if i % 2 == 0 { "p1" } else { "p2" };
            let tid = format!("t-{i:04}");
            batch.push(json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("T{i}"),"provider":"claude","model":"opus","at":10 + i as u64}));
            all_ids.push(format!("t-{i:04}"));
        }
        // Duplicate IDs across chunk boundaries must deduplicate identically.
        all_ids.push("t-0000".into());
        all_ids.push("t-0300".into());
        // Projectless threads must be skipped by project-filtered scan.
        for i in 0..50usize {
            batch.push(json!({"$":"ThreadCreated","id":format!("r-{i:04}"),"project":"","title":"Run","provider":"claude","at":1000 + i as u64}));
        }
        hub.commit_many(&batch).await.unwrap();

        let cached_previews = ThreadSnap::snapshot_previews(hub.store.path(), all_ids.iter().map(String::as_str));
        let whole = {
            let g = hub.model().await;
            ThreadSnap::capture_many_with_previews(&g, all_ids.iter().map(String::as_str), &cached_previews)
        };
        let chunked = shell_snaps(&hub, &all_ids).await;
        assert_eq!(chunked.len(), 600);
        assert_eq!(whole.len(), chunked.len());
        for id in &all_ids {
            assert_eq!(whole[id].tip, chunked[id].tip);
            assert_eq!(whole[id].meta.title, chunked[id].meta.title);
        }

        // The first read yields between groups. Rename two threads together while the reader is away.
        let read = shell_snaps(&hub, &all_ids);
        tokio::pin!(read);
        tokio::select! { biased; _ = &mut read => panic!("expected a yield"), _ = std::future::ready(()) => {} }
        hub.commit_many(&[
            json!({"$":"ThreadRenamed","id":"t-0000","title":"First","at":2000}),
            json!({"$":"ThreadRenamed","id":"t-0599","title":"Last","at":2000}),
        ]).await.unwrap();
        let current = read.await;
        assert_eq!(current["t-0599"].meta.title, "Last");
        assert_eq!(current["t-0000"].meta.title, "First");

        // Two writes on successive passes must still leave room for a writer after 256 rows.
        // All changes during shell.sync go to its list subscription after the reply.
        let start = hub.store.len();
        let mut subs = Subs::default();
        subs.subs.push((1, Topic::Lists));
        let read = shell_snaps(&hub, &all_ids);
        tokio::pin!(read);
        for title in ["Again", "Latest"] {
            tokio::select! { biased; _ = &mut read => panic!("expected a yield"), _ = std::future::ready(()) => {} }
            hub.commit(&json!({"$":"ThreadRenamed","id":"t-0000","title":title,"at":2001})).await.unwrap();
        }
        tokio::select! { biased; _ = &mut read => panic!("read the whole list in one go"), _ = std::future::ready(()) => {} }
        let initial = read.await;
        assert_eq!(initial.len(), 600);
        let changes = hub.store.range(start, hub.store.len()).unwrap();
        let updates = deltas(&hub, start, &changes, &mut subs).await;
        assert!(updates.iter().any(|d| d["thread"]["id"] == "t-0000" && d["thread"]["title"] == "Latest"));

        // Verify ThreadRowBatch::build across >256 IDs (3 chunks) with duplicates.
        let built = ThreadRowBatch::build(&hub, &all_ids);
        // When statehost is active in this hub, every thread gets a row; when absent (bare Hub::start), empty map.
        if crate::statehost::policy_for(&hub).is_some() {
            assert_eq!(built.rows.len(), 600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn shell_local_raw_chunked_parity_and_concurrent_retry() {
        let dir = crate::plat::tmp::dir("shell-local-raw-parity");
        let hub = Hub::start(
            crate::hub::Cfg { home: dir.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let mut batch = Vec::new();
        let mut proj_ids = Vec::new();
        for p in 0..40usize {
            let pid = format!("p-{p:02}");
            batch.push(json!({"$":"ProjectCreated","id":pid,"title":format!("P{p}"),"root":format!("/w/{pid}"),"at":1}));
            proj_ids.push(pid);
        }
        proj_ids.push(crate::sidebar::SCRATCH.to_string());
        for i in 0..1_200usize {
            let pid = if i % 25 == 0 {
                String::new()
            } else if i % 23 == 0 {
                crate::sidebar::SCRATCH.to_string()
            } else if i < 650 && i % 40 != 39 && i != 2 {
                // Force a mega-project bucket > SHELL_THREAD_CHUNK (512) to test mid-bucket chunking.
                "p-00".to_string()
            } else {
                format!("p-{:02}", i % 40)
            };
            let tid = if i % 19 == 0 {
                format!("run-{i}")
            } else if i % 29 == 0 {
                format!("mailcoord-b-{i}")
            } else {
                format!("t-{i:04}")
            };
            batch.push(json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("T{i}"),"at":100 + i as u64}));
            if i % 17 == 0 {
                batch.push(json!({"$":"ThreadDeleted","id":tid,"at":1000 + i as u64}));
            }
        }
        hub.commit_many(&batch).await.unwrap();

        // Mark one thread archived directly and rebuild indexes to verify archived exclusion too.
        {
            let mut m = hub.model.write().await;
            m.threads.get_mut("t-0001").unwrap().archived = true;
            m.rebuild_secondary_indexes();
        }

        let proj_idx: HashMap<&str, u32> = proj_ids.iter().enumerate().map(|(i, p)| (p.as_str(), i as u32)).collect();
        let mut expected: Vec<(String, u32, u64)> = {
            let g = hub.model().await;
            g.threads
                .iter()
                .filter_map(|(id, t)| {
                    if t.deleted || t.archived || t.project.is_empty() || t.project == crate::sidebar::SCRATCH || crate::state::is_mail_run_id(id) {
                        return None;
                    }
                    let &pidx = proj_idx.get(t.project.as_str())?;
                    Some((id.clone(), pidx, ms(t.activity.max(t.created))))
                })
                .collect()
        };
        let mut got = shell_local_raw(&hub, &proj_ids).await;
        expected.sort();
        got.sort();
        assert_eq!(got, expected);

        // Verify retry on concurrent write between chunks: thread moved from p-39 to p-00 while reader yielded.
        let read = shell_local_raw(&hub, &proj_ids);
        tokio::pin!(read);
        tokio::select! { biased; _ = &mut read => panic!("expected chunk yield"), _ = std::future::ready(()) => {} }
        hub.commit(&json!({"$":"ThreadProjectSet","id":"t-0039","project":"p-00","at":2000})).await.unwrap();
        let after = read.await;
        assert!(after.iter().any(|(id, pidx, _)| id == "t-0039" && *pidx == 0));
        assert!(!after.iter().any(|(id, pidx, _)| id == "t-0039" && *pidx == 39));

        // A second change during the retry moves one thread out of the group
        // already read and another into it. Neither may disappear or occur twice.
        let read = shell_local_raw(&hub, &proj_ids);
        tokio::pin!(read);
        tokio::select! { biased; _ = &mut read => panic!("expected chunk yield"), _ = std::future::ready(()) => {} }
        hub.commit(&json!({"$":"ThreadProjectSet","id":"t-0039","project":"p-39","at":2001})).await.unwrap();
        tokio::select! { biased; _ = &mut read => panic!("expected retry yield"), _ = std::future::ready(()) => {} }
        hub.commit_many(&[
            json!({"$":"ThreadProjectSet","id":"t-0002","project":"p-38","at":2002}),
            json!({"$":"ThreadProjectSet","id":"t-0039","project":"p-02","at":2003}),
        ]).await.unwrap();
        let mut moved: Vec<_> = read.await.into_iter()
            .filter(|(id, _, _)| id == "t-0002" || id == "t-0039")
            .map(|(id, idx, _)| (id, idx)).collect();
        moved.sort();
        assert_eq!(moved, [("t-0002".to_string(), 38), ("t-0039".to_string(), 2)]);

        // On the last try move the first ID out, swapping the newest into its slot.
        // That newest thread never moves, so no later push will put it back.
        hub.commit(&json!({"$":"ThreadCreated","id":"unchanged","project":"p-00","title":"Most recent","at":2004})).await.unwrap();
        let first = hub.model().await.threads_by_project["p-00"].as_slice()[0].clone();
        let read = shell_local_raw(&hub, &proj_ids);
        tokio::pin!(read);
        tokio::select! { biased; _ = &mut read => panic!("expected chunk yield 1"), _ = std::future::ready(()) => {} }
        hub.commit(&json!({"$":"ThreadProjectSet","id":"t-0039","project":"p-39","at":2004})).await.unwrap();
        tokio::select! { biased; _ = &mut read => panic!("expected chunk yield 2"), _ = std::future::ready(()) => {} }
        hub.commit(&json!({"$":"ThreadProjectSet","id":"t-0039","project":"p-00","at":2005})).await.unwrap();
        tokio::select! { biased; _ = &mut read => panic!("expected chunk yield 3"), _ = std::future::ready(()) => {} }
        hub.commit_many(&[
            json!({"$":"ThreadProjectSet","id":"t-0039","project":"p-39","at":2006}),
            json!({"$":"ThreadProjectSet","id":first,"project":"p-39","at":2006}),
        ]).await.unwrap();
        let deduped = read.await;
        assert!(deduped.iter().any(|(id, idx, _)| id == "unchanged" && *idx == 0), "newest thread which never moved was lost");
        let uniq: std::collections::HashSet<&str> = deduped.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(uniq.len(), deduped.len(), "final chunked attempt must never emit duplicate thread IDs");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Run with: `scripts/cargo-q test --release --offline perf_bench_shell_sync_16k -- --ignored --nocapture`
    #[test]
    #[ignore = "perf microbenchmark; run with --ignored --nocapture"]
    fn perf_bench_shell_sync_16k() {
        let mut m = crate::model::Model::default();
        let n_projects = 117usize;
        let n_threads = 16_265usize;
        let mut proj_ids = Vec::with_capacity(n_projects);
        let mut proj_idx = HashMap::with_capacity(n_projects);
        for p in 0..n_projects {
            let pid = format!("p-{p:03}");
            proj_ids.push(pid.clone());
            proj_idx.insert(pid, p as u32);
        }
        for i in 0..n_threads {
            let id = format!("t-{i:05}");
            let turn = if i < 6 { "running" } else { "completed" };
            // Realistic skewed distribution: 10,000 threads in p-000 + 6,265 across 116 other projects.
            let proj = if i < 10_000 {
                "p-000".to_string()
            } else {
                format!("p-{:03}", 1 + (i - 10_000) % (n_projects - 1))
            };
            m.threads.insert(id, crate::model::ThreadMeta {
                project: proj,
                title: format!("Thread {i}"),
                turn: turn.into(),
                created: 1_700_000_000 - i as u64,
                activity: 1_700_000_000 - i as u64,
                ..Default::default()
            });
        }
        m.rebuild_secondary_indexes();

        let iters = 30;
        // BEFORE: project-chunked (16 projects => first chunk scans 10,000+ threads in one model.read hold)
        let mut old_max_chunk_ms = 0.0f64;
        for _ in 0..iters {
            for (chunk_i, chunk) in proj_ids.chunks(16).enumerate() {
                let base_pidx = (chunk_i * 16) as u32;
                let tc = std::time::Instant::now();
                let mut out = Vec::new();
                for (offset, pid) in chunk.iter().enumerate() {
                    let pidx = base_pidx + offset as u32;
                    if let Some(tids) = m.threads_by_project.get(pid.as_str()) {
                        for id in tids {
                            if crate::state::is_mail_run_id(id) { continue }
                            if let Some(t) = m.threads.get(id.as_str()) {
                                if !t.deleted && !t.archived {
                                    out.push((id.clone(), pidx, ms(t.activity.max(t.created))));
                                }
                            }
                        }
                    }
                }
                std::hint::black_box(out);
                old_max_chunk_ms = old_max_chunk_ms.max(tc.elapsed().as_secs_f64() * 1000.0);
            }
        }

        // AFTER: thread-bounded chunking (at most SHELL_THREAD_CHUNK = 512 threads per model.read hold)
        let mut new_max_chunk_ms = 0.0f64;
        let mut total_chunks = 0usize;
        for _ in 0..iters {
            let mut pidx = 0usize;
            let mut before = usize::MAX;
            total_chunks = 0;
            while pidx < proj_ids.len() {
                total_chunks += 1;
                let tc = std::time::Instant::now();
                let mut budget = SHELL_THREAD_CHUNK;
                let mut out = Vec::with_capacity(SHELL_THREAD_CHUNK);
                while pidx < proj_ids.len() && budget > 0 {
                    let pid = &proj_ids[pidx];
                    let Some(bucket) = m.threads_by_project.get(pid.as_str()) else { pidx += 1; before = usize::MAX; continue };
                    let slice = bucket.as_slice();
                    let end = before.min(slice.len());
                    before = end.saturating_sub(budget);
                    budget -= end - before;
                    for id in &slice[before..end] {
                        if crate::state::is_mail_run_id(id) { continue }
                        if let Some(t) = m.threads.get(id.as_str()) {
                            if !t.deleted && !t.archived {
                                out.push((id.clone(), pidx as u32, ms(t.activity.max(t.created))));
                            }
                        }
                    }
                    if before == 0 { pidx += 1; before = usize::MAX; }
                }
                std::hint::black_box(out);
                new_max_chunk_ms = new_max_chunk_ms.max(tc.elapsed().as_secs_f64() * 1000.0);
            }
        }
        eprintln!(
            "BENCH shell_local_raw (16,265 threads, 10k in p-000, 117 projects):\n\
             - max single model.read hold (16-proj chunk vs 512-thread chunk): {old_max_chunk_ms:.3} ms -> {new_max_chunk_ms:.3} ms ({:.1}x lower max hold across {total_chunks} chunks)",
            old_max_chunk_ms / new_max_chunk_ms.max(0.0001),
        );
    }
}
