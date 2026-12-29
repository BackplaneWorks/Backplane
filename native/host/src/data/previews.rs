//! The row previews of many threads at once. They are kept in memory only (`PREVIEWS`), so the first list after a start reads them all from the log.
//! Read thread by thread that was up to 25 rows each and the same compressed frames again and again, on an async worker. Here: only the rows that can
//! hold the preview, all threads' rows sorted into shared reads, off the async workers, and once however many clients ask together.
use super::*;
use crate::model::{Ent, ThreadEntsSnap, ThreadMeta};
use serde::Deserialize;
use std::borrow::Cow;

/// Rows per `get_many`: `Archive::get_many` bounds in-flight unpacked frames to `MAX_UNPACKED = 128` (~32 MiB)
/// and parallelizes frame decodes via rayon, so larger chunks avoid dozens of sequential round-trips on cold start.
const CHUNK: usize = 1024;

#[derive(Deserialize)]
struct PreviewEv<'a> {
    #[serde(rename = "$", borrow)]
    t: Cow<'a, str>,
    #[serde(borrow)]
    role: Option<Cow<'a, str>>,
    #[serde(borrow)]
    text: Option<Cow<'a, str>>,
}

#[inline]
fn preview_from_msg(role: &str, text: &str) -> Option<String> {
    let text_cow: Cow<'_, str> = if text.starts_with(crate::model::voice_mark::OPEN) {
        Cow::Owned(crate::model::voice_mark::split(text).0)
    } else {
        Cow::Borrowed(text)
    };
    if text_cow.trim().is_empty() {
        return None;
    }
    let body = reply_body(role == "user", &text_cow).unwrap_or(&text_cow);
    Some(clip(&shown_text(body), PREVIEW))
}

/// Fast-filter and extract a preview from a raw log line with exact parity to `parse_row` + `message_preview`,
/// without allocating a full `Row` or polluting `store.row_cache`.
/// Returns `Ok(Some(preview))` for non-blank `MessagePosted`, `Ok(None)` for non-message / blank rows,
/// and `Err(())` for invalid JSON lines.
pub(super) fn preview_from_raw(line: &str) -> Result<Option<String>, ()> {
    let s = line.trim();
    if !s.starts_with('{') || !s.ends_with('}') {
        return Err(());
    }
    // O(1) skip for standard compact non-MessagePosted log lines (e.g. giant ActivityLogged tool results).
    if let Some(rest) = s.strip_prefix("{\"$\":\"") {
        if let Some(end) = rest.as_bytes().iter().take(40).position(|&b| b == b'"') {
            let tag = &rest[..end];
            if !tag.is_empty() && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && tag != "MessagePosted" {
                return Ok(None);
            }
        }
    }
    if let Ok(ev) = serde_json::from_str::<PreviewEv<'_>>(s) {
        if ev.t != "MessagePosted" {
            return Ok(None);
        }
        return Ok(preview_from_msg(ev.role.as_deref().unwrap_or(""), ev.text.as_deref().unwrap_or("")));
    }
    let v: Value = serde_json::from_str(s).map_err(|_| ())?;
    if v["$"].as_str().unwrap_or("") != "MessagePosted" {
        return Ok(None);
    }
    Ok(preview_from_msg(
        v.get("role").and_then(Value::as_str).unwrap_or(""),
        v.get("text").and_then(Value::as_str).unwrap_or(""),
    ))
}

/// One thread whose preview is to be read.
pub(super) struct Want { id: String, tip: (usize, u32, usize, u32), ents: ThreadEntsSnap, said: Vec<u32> }
impl Want {
    pub(super) fn new(id: &str, tip: (usize, u32, usize, u32), ents: ThreadEntsSnap, meta: &ThreadMeta) -> Self {
        Self { id: id.to_string(), tip, ents, said: meta.recent_user_seqs.iter().chain(&meta.recent_assistant_seqs).copied().collect() }
    }
}

/// How many of `ents` (newest first) to read: through the newest one known to be a message (`said`), all of them when none is. The rows newer than it are
/// read too: `said` has only what the person and the agent said, and another role's message previews as well.
fn upto(ents: &[Ent], said: &[u32]) -> usize { ents.iter().position(|e| said.contains(&e.seq)).map_or(ents.len(), |i| i + 1) }

/// Each thread's preview: the newest message with words among its newest page (`Model::page`, 8 rows and the lookahead). Kept in `PREVIEWS`.
pub(super) fn read(store: &crate::store::Store, wants: Vec<Want>) -> Vec<(String, String)> {
    struct Open { at: usize, ents: Vec<Ent>, said: Vec<u32> }
    let mut out: Vec<((usize, u32, usize, u32), String, String)> = Vec::with_capacity(wants.len());
    let mut open: Vec<Open> = Vec::with_capacity(wants.len());
    for (at, w) in wants.into_iter().enumerate() {
        open.push(Open { at, ents: w.ents.resolve().page_picks(0, 8).picks, said: w.said });
        out.push((w.tip, w.id, String::new()));
    }
    open.retain(|o| !o.ents.is_empty());
    while !open.is_empty() {
        let mut need: Vec<Ent> = open.iter().flat_map(|o| &o.ents[..upto(&o.ents, &o.said)]).copied().collect();
        need.sort_unstable_by_key(|e| e.seq);
        need.dedup_by_key(|e| e.seq);
        let mut words: HashMap<u32, String> = HashMap::new();
        let mut bad: HashSet<u32> = HashSet::new();
        // Check `store.row_cache` read-only first so warm timeline rows need no I/O, and never insert
        // preview-only rows into `row_cache` (avoids evicting hot timeline rows on cold start).
        let cached_batch = store.cached_rows_batch(&need, true);
        let mut misses: Vec<Ent> = Vec::new();
        for (&e, cached) in need.iter().zip(cached_batch.into_iter()) {
            if let Some(r) = cached {
                if r.kind == "msg" && !r.text.trim().is_empty() {
                    words.insert(e.seq, message_preview(&r));
                }
            } else {
                misses.push(e);
            }
        }
        for c in misses.chunks(CHUNK) {
            let idxs: Vec<usize> = c.iter().map(|e| e.seq as usize - 1).collect();
            match store.get_many(&idxs) {
                Ok(lines) => {
                    for (e, line) in c.iter().zip(lines) {
                        match preview_from_raw(&line) {
                            Ok(Some(p)) => { words.insert(e.seq, p); }
                            Ok(None) => {}
                            Err(()) => { bad.insert(e.seq); }
                        }
                    }
                }
                // a row that cannot be read costs its own threads their preview, not the rest of the chunk
                Err(_) => {
                    for e in c {
                        match store.get(e.seq as usize - 1).ok().and_then(|l| preview_from_raw(&l).ok()) {
                            Some(Some(p)) => { words.insert(e.seq, p); }
                            Some(None) => {}
                            None => { bad.insert(e.seq); }
                        }
                    }
                }
            }
        }
        open.retain_mut(|o| {
            let n = upto(&o.ents, &o.said);
            for e in &o.ents[..n] {
                if bad.contains(&e.seq) { return false }
                if let Some(p) = words.get(&e.seq) { out[o.at].2 = p.clone(); return false }
            }
            o.ents.drain(..n);
            !o.ents.is_empty()
        });
    }
    let mut c = PREVIEWS.lock().unwrap();
    out.into_iter().map(|(tip, id, p)| { c.insert((store.path().to_path_buf(), id.clone()), (tip, p.clone())); (id, p) }).collect()
}

/// Gives every one of `snaps` its preview. One fill at a time: clients that reconnect together after a restart wait for the first one's and find it
/// kept. The reading goes on when its asker hangs up, so the phone that comes back finds it done as well.
pub(super) async fn fill(hub: &Arc<Hub>, snaps: &mut HashMap<String, ThreadSnap>) {
    static ONE: std::sync::LazyLock<Arc<tokio::sync::Mutex<()>>> = std::sync::LazyLock::new(Default::default);
    if snaps.values().all(|s| s.preview.is_some()) { return }
    let one = ONE.clone().lock_owned().await;
    let mut wants = vec![];
    {
        let kept = PREVIEWS.lock().unwrap();
        for (id, s) in snaps.iter_mut().filter(|(_, s)| s.preview.is_none()) {
            s.preview = kept.get(&(hub.store.path().to_path_buf(), id.clone())).filter(|(t, _)| *t == s.tip).map(|(_, p)| p.clone());
            if s.preview.is_none() { if let Some(e) = s.preview_snap.take() { wants.push(Want::new(id, s.tip, e, &s.meta)) } }
        }
    }
    if wants.is_empty() { return }
    let h = hub.clone();
    let got = tokio::task::spawn_blocking(move || { let _one = one; prof!("data.previews"); read(&h.store, wants) }).await.unwrap_or_default();
    for (id, p) in got { if let Some(s) = snaps.get_mut(&id) { s.preview = Some(p) } }
}

/// After a whole list: drops the previews of threads it no longer has, once the table is past 20,000 and twice the list (so two clients whose lists
/// differ do not take turns). What is listed stays, however many: clearing it all made every list of a larger account read the log again. Between two
/// lists the table grows by at most one entry per thread.
pub(super) fn trim(path: &std::path::Path, listed: &HashMap<String, ThreadSnap>) {
    let mut c = PREVIEWS.lock().unwrap();
    if c.len() > (2 * listed.len()).max(20_000) { c.retain(|(p, id), _| p != path || listed.contains_key(id)); c.shrink_to_fit(); }
}
