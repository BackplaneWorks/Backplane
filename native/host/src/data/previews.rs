//! The row previews of many threads at once. They are kept in memory (`PREVIEWS`) and, across a start, in a file (previewfile.rs); without one the first
//! list reads them all from the log. Read thread by thread that was up to 25 rows each and the same compressed frames again and again, on an async worker. Here: only the rows that can
//! hold the preview, all threads' rows sorted into shared reads, off the async workers, and once however many clients ask together.
use super::*;
use crate::model::{Ent, ThreadEntsSnap, ThreadMeta};
use previewtext::preview_from_raw;

/// Rows per `get_many`: `Archive::get_many` bounds in-flight unpacked frames to `MAX_UNPACKED = 128` (~32 MiB)
/// and parallelizes frame decodes via rayon, so larger chunks avoid dozens of sequential round-trips on cold start.
const CHUNK: usize = 1024;

/// A preview as it was read, and where.
#[derive(Clone, Debug, Default)]
pub(crate) struct Kept {
    /// `Model::tip` of the thread then
    tip: (usize, u32, usize, u32),
    preview: String,
    /// how many of the thread's entries were newer than the message the preview is of; `None`: no message with words was on the page
    newer: Option<usize>,
    /// every entry looked at could be read, so a later reading may go on from here
    whole: bool,
    /// the log's quarantined lines then (`Store::quarantine_count`): one more may be the message itself
    held: usize,
}
impl Kept {
    /// One from the saved file: good for its own tip only, the thread's next entry has the page read.
    pub(super) fn of(tip: (usize, u32, usize, u32), preview: String) -> Self { Self { tip, preview, ..Default::default() } }
    pub(super) fn row(&self) -> ((usize, u32, usize, u32), &str) { (self.tip, &self.preview) }
    pub(super) fn at(&self, tip: (usize, u32, usize, u32)) -> Option<String> { (self.tip == tip).then(|| self.preview.clone()) }
    /// How many of `page` (the thread's newest page at `tip`, newest first) came after this was read, when what is older on it is as it was: the entries
    /// in the thread grew by just those. A message taken out since (`Model::settle`) makes the two differ, and the page is read anew.
    fn since(&self, tip: (usize, u32, usize, u32), held: usize, page: &[Ent]) -> Option<usize> {
        let n = page.iter().take_while(|e| e.seq > self.tip.1.max(self.tip.3)).count();
        (self.whole && self.held == held && tip.0 + tip.2 == self.tip.0 + self.tip.2 + n).then_some(n)
    }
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
/// Of a thread read before, only the entries since are looked at: tool calls come between two lists, and the message before them is most often in the
/// compressed part of the log.
pub(super) fn read(store: &crate::store::Store, wants: Vec<Want>) -> Vec<(String, String)> {
    /// `passed`: how many newer entries of the thread had no words
    struct Open { at: usize, ents: Vec<Ent>, said: Vec<u32>, passed: usize }
    // (a preview kept until now is the answer when the entries since have no words, `newer` counted on)
    let mut out: Vec<(String, Kept)> = {
        let kept = PREVIEWS.lock().unwrap();
        let mut key = (store.path().to_path_buf(), String::new());
        wants.iter().map(|w| { key.1.clone_from(&w.id); (w.id.clone(), kept.get(&key).cloned().unwrap_or_default()) }).collect()
    };
    let held = store.quarantine_count(); // (before the reading: one quarantined during it counts as later)
    let mut open: Vec<Open> = Vec::with_capacity(wants.len());
    for (at, w) in wants.into_iter().enumerate() {
        let mut ents = w.ents.resolve().page_picks(0, 8).picks;
        let k = &mut out[at].1;
        let since = k.since(w.tip, held, &ents);
        let newer = since.and_then(|n| k.newer.map(|m| m + n)).filter(|m| *m < ents.len());
        if newer.is_none() { k.preview = String::new() }
        *k = Kept { tip: w.tip, preview: std::mem::take(&mut k.preview), newer, whole: true, held };
        if let Some(n) = since { ents.truncate(n) }
        open.push(Open { at, ents, said: w.said, passed: 0 });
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
            let k = &mut out[o.at].1;
            for (i, e) in o.ents[..n].iter().enumerate() {
                if bad.contains(&e.seq) { *k = Kept { tip: k.tip, ..Default::default() }; return false }
                if let Some(p) = words.get(&e.seq) { (k.preview, k.newer) = (p.clone(), Some(o.passed + i)); return false }
            }
            o.passed += n;
            o.ents.drain(..n);
            !o.ents.is_empty()
        });
    }
    let mut c = PREVIEWS.lock().unwrap();
    out.into_iter().map(|(id, k)| { let p = k.preview.clone(); c.insert((store.path().to_path_buf(), id.clone()), k); (id, p) }).collect()
}

/// Gives every one of `snaps` its preview. One fill at a time: clients that reconnect together after a restart wait for the first one's and find it
/// kept. The reading goes on when its asker hangs up, so the phone that comes back finds it done as well.
pub(super) async fn fill(hub: &Arc<Hub>, snaps: &mut HashMap<String, ThreadSnap>) {
    static ONE: std::sync::LazyLock<Arc<tokio::sync::Mutex<()>>> = std::sync::LazyLock::new(Default::default);
    if snaps.values().all(|s| s.preview.is_some()) { return }
    let one = ONE.clone().lock_owned().await;
    { let h = hub.clone(); let _ = tokio::task::spawn_blocking(move || previewfile::load(&h)).await; }
    let mut wants = vec![];
    {
        let kept = PREVIEWS.lock().unwrap();
        for (id, s) in snaps.iter_mut().filter(|(_, s)| s.preview.is_none()) {
            s.preview = kept.get(&(hub.store.path().to_path_buf(), id.clone())).and_then(|k| k.at(s.tip));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Model;
    use crate::store::Store;

    fn append_ev(store: &Store, m: &mut Model, ev: Value) {
        let line = serde_json::to_string(&ev).unwrap();
        store.append(&line).unwrap();
        let seq = store.len() as u32;
        m.apply_line(seq, &line);
    }

    /// The preview as the lists get it, and how many times the log was asked for it.
    fn listed(store: &Store, m: &Model, id: &str) -> (String, usize) {
        let s = ThreadSnap::capture(store.path(), m, id).unwrap();
        if let Some(p) = s.preview { return (p, 0) }
        store.reset_get_many_calls();
        (read(store, vec![Want::new(id, s.tip, s.preview_snap.unwrap(), &s.meta)]).remove(0).1, store.get_many_calls())
    }
    /// The same from the log alone, whatever was kept (which stays).
    fn anew(store: &Store, m: &Model, id: &str) -> String {
        let key = (store.path().to_path_buf(), id.to_string());
        let kept = PREVIEWS.lock().unwrap().remove(&key);
        let p = listed(store, m, id).0;
        let mut c = PREVIEWS.lock().unwrap();
        match kept { Some(k) => c.insert(key, k), None => c.remove(&key) };
        p
    }

    /// A preview carried on from the one kept is the one read anew, after each entry, for every way a thread's newest message can come and go.
    #[test]
    fn a_preview_carried_on_is_the_one_read_anew() {
        let dir = crate::plat::tmp::dir("previews-carried");
        let store = Store::open(&dir.path().join("events.jsonl")).unwrap();
        let mut m = Model::default();
        append_ev(&store, &mut m, json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/home/user/p1","at":1}));
        for t in ["a", "b"] { append_ev(&store, &mut m, json!({"$":"ThreadCreated","id":t,"project":"p1","title":t,"at":2})); }
        let mark = crate::model::voice_mark::Meta { via: "eot".into(), stt: "parakeet-v2".into(), conf: Some(0.95), doubt: vec![], edited: false };
        let (say, voice) = (|id: &str, role: &str, text: &str| json!({"$":"MessagePosted","thread":"a","msg":id,"role":role,"text":text,"at":10}), |t: &str| crate::model::voice_mark::wrap(t, &mark));
        let act = |i: usize| json!({"$":"ActivityLogged","thread":"a","act":format!("x{i}"),"tone":"tool","kind":"Bash","summary":"ls","at":11});
        let gone = |id: &str| json!({"$":"MessageDeleted","thread":"a","msg":id,"at":12});
        let mut steps = vec![act(0), say("m1", "user", "first"), act(1), say("m2", "assistant", "second"), say("m3", "assistant", " \n\t "), say("m4", "user", "\u{a0}"), act(2),
            say("m5", "system", "a notice"), gone("m5"), act(3), say("v1", "user", &voice("spoken")), say("v2", "user", &voice("  ")), gone("m2"), act(4), gone("v1"), act(5), act(6),
            json!({"$":"MessagePosted","thread":"b","msg":"t:a:s1","role":"user","text":"sent to b","at":13}), act(7), say("m6", "user", "gone at once"), gone("m6"), say("m6", "user", "said again")];
        steps.extend((8..40).map(act)); // (until the message is off the page, and on)
        steps.extend([say("m7", "assistant", "after a long run"), act(40), gone("m7"), act(41)]);
        // listed after every entry, and after every second, third and seventh, so that the entries since come in all mixes
        for every in [1, 2, 3, 7, 30] {
            PREVIEWS.lock().unwrap().retain(|(p, _), _| p != store.path());
            let mut at = 0;
            for ev in &steps {
                let mut ev = ev.clone(); // (ids of its own in each pass)
                if let Some(id) = ev["msg"].as_str().map(|i| format!("{i}-{every}")) { ev["msg"] = json!(id) }
                append_ev(&store, &mut m, ev.clone()); m.settle(&store); at += 1;
                if at % every == 0 { for t in ["a", "b"] { assert_eq!(listed(&store, &m, t).0, anew(&store, &m, t), "thread {t}, each {every}, after {ev}"); } }
            }
        }
    }

    /// Between two lists only the new entries are read: the kept message's own line is not asked for, and a line that cannot be read is tried again.
    #[test]
    fn only_the_entries_since_are_read() {
        let dir = crate::plat::tmp::dir("previews-since");
        let store = Store::open(&dir.path().join("events.jsonl")).unwrap();
        let mut m = Model::default();
        append_ev(&store, &mut m, json!({"$":"ThreadCreated","id":"a","project":"p1","title":"a","at":2}));
        append_ev(&store, &mut m, json!({"$":"MessagePosted","thread":"a","msg":"m1","role":"assistant","text":"the message","at":3}));
        assert_eq!(listed(&store, &m, "a"), ("the message".into(), 1));
        assert_eq!(listed(&store, &m, "a"), ("the message".into(), 0));
        // (the kept words are changed by hand: they come back only if the message's line is not read again)
        let key = (store.path().to_path_buf(), "a".to_string());
        PREVIEWS.lock().unwrap().get_mut(&key).unwrap().preview = "kept".into();
        for i in 0..24 {
            append_ev(&store, &mut m, json!({"$":"ActivityLogged","thread":"a","act":format!("x{i}"),"tone":"tool","kind":"Bash","summary":"ls","at":4}));
            assert_eq!(listed(&store, &m, "a").0, "kept", "{i}");
        }
        append_ev(&store, &mut m, json!({"$":"ActivityLogged","thread":"a","act":"x24","tone":"tool","kind":"Bash","summary":"ls","at":4}));
        assert_eq!(listed(&store, &m, "a").0, "", "the message is off the page");
        PREVIEWS.lock().unwrap().insert(key.clone(), Kept::of(m.tip("a"), String::new()));
        append_ev(&store, &mut m, json!({"$":"MessagePosted","thread":"a","msg":"m2","role":"user","text":"  ","at":5}));
        assert_eq!(listed(&store, &m, "a").0, anew(&store, &m, "a")); assert!(PREVIEWS.lock().unwrap()[&key].whole);
    }

    /// A message's line that is quarantined after it was read is not shown on by the entries that follow it.
    #[test]
    fn a_quarantined_line_is_not_carried_on() {
        let dir = crate::plat::tmp::dir("previews-held");
        let store = Store::open(&dir.path().join("events.jsonl")).unwrap();
        let mut m = Model::default();
        append_ev(&store, &mut m, json!({"$":"ThreadCreated","id":"a","project":"p1","title":"a","at":2}));
        append_ev(&store, &mut m, json!({"$":"MessagePosted","thread":"a","msg":"m1","role":"assistant","text":"held later","at":3}));
        assert_eq!(listed(&store, &m, "a").0, "held later");
        store.quarantine(1, &store.get(1).unwrap());
        append_ev(&store, &mut m, json!({"$":"ActivityLogged","thread":"a","act":"x","tone":"tool","kind":"Bash","summary":"ls","at":4}));
        assert_eq!(listed(&store, &m, "a").0, anew(&store, &m, "a"));
        assert_ne!(listed(&store, &m, "a").0, "held later");
    }

    /// What the previews of a list cost after 500 of 16,377 threads had a tool call, with the older lines in compressed frames and the last messages of
    /// different threads far apart, as on a hub that has run a while. Both ways are measured in turn in one process: the thread's page read
    /// anew (as it was), and only its entries since the last list.
    #[test]
    #[ignore]
    fn bench_previews_16k_threads_churn() {
        const HOT: usize = 500;
        let dir = crate::plat::tmp::dir("bench-previews-16k");
        let log = dir.path().join("events.jsonl");
        let n = 16_377usize;
        let mut text = String::from("{\"$\":\"ProjectCreated\",\"id\":\"p0\",\"title\":\"P0\",\"root\":\"/home/user/p0\",\"at\":1}\n");
        let mut x = 7u64;
        let mut words = |n: usize| -> String { (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; format!("{:x} ", x >> 40) }).collect() };
        for i in 0..n {
            for ev in [json!({"$":"ThreadCreated","id":format!("t{i}"),"project":"p0","title":format!("t{i}"),"at":10 + i}),
                json!({"$":"ActivityLogged","thread":format!("t{i}"),"act":format!("o{i}"),"tone":"tool","kind":"Read","summary":words(900),"at":20 + i}),
                json!({"$":"MessagePosted","thread":format!("t{i}"),"msg":format!("m{i}"),"role":"assistant","text":format!("Summary {i}: {}", words(60)),"at":20 + i})] { text.push_str(&ev.to_string()); text.push('\n'); }
        }
        std::fs::write(&log, &text).unwrap(); drop(text);
        let store = Store::open(&log).unwrap();
        store.compact(&crate::store::archive::CompactConfig { trigger_bytes: 1, hot_target_bytes: 0, min_archive_bytes: 1, ..Default::default() }).unwrap();
        let mut m = Model::build(&store).unwrap();
        let all: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let list = |m: &Model, store: &Store, page_anew: bool| -> (HashMap<String, String>, f64, f64, usize) {
            let t = std::time::Instant::now();
            let kept = ThreadSnap::snapshot_previews(store.path(), all.iter().map(String::as_str));
            if page_anew { for k in PREVIEWS.lock().unwrap().values_mut() { k.whole = false; } }
            let snaps = ThreadSnap::capture_many_with_previews(m, all.iter().map(String::as_str), &kept);
            let (mut got, mut wants) = (HashMap::new(), vec![]);
            for (id, s) in snaps { match s.preview { Some(p) => { got.insert(id, p); } None => wants.push(Want::new(&id, s.tip, s.preview_snap.unwrap(), &s.meta)) } }
            let (reads, r) = (wants.len(), std::time::Instant::now());
            if reads > 0 { got.extend(read(store, wants)); }
            (got, t.elapsed().as_secs_f64() * 1e3, if reads > 0 { r.elapsed().as_secs_f64() * 1e3 } else { 0.0 }, reads)
        };
        assert_eq!(list(&m, &store, false).3, n);
        let (mut runs, mut at) = ([vec![], vec![]], 100_000u64);
        for round in 0..22 {
            for i in 0..HOT { at += 1; append_ev(&store, &mut m, json!({"$":"ActivityLogged","thread":all[i * (n / HOT)],"act":format!("a{round}_{i}"),"tone":"tool","kind":"Bash","summary":"ls","at":at})); }
            let kept = PREVIEWS.lock().unwrap().clone();
            let first = round % 2; // (neither way is always the second)
            let mut shown = vec![];
            for way in [first, 1 - first] {
                *PREVIEWS.lock().unwrap() = kept.clone();
                let cold = Store::open(&log).unwrap(); // no frame is in memory: on a live hub other readers push them out
                let (got, all_ms, read_ms, reads) = list(&m, &cold, way == 0);
                runs[way].push((all_ms, read_ms, reads)); shown.push(got);
            }
            assert_eq!(shown[0], shown[1]);
            if round == 20 { break } // (within the 25 entries a preview is looked for in)
        }
        for (way, what) in ["the page anew", "the entries since"].iter().enumerate() {
            let mid = |f: &dyn Fn(&(f64, f64, usize)) -> f64| { let mut v: Vec<f64> = runs[way].iter().map(f).collect(); v.sort_by(f64::total_cmp); (v[v.len() / 2], v[v.len() - 1]) };
            let (l, r) = (mid(&|x| x.0), mid(&|x| x.1));
            eprintln!("BENCH1 {what}: reading the log {:.2} ms (slowest {:.2}) for {} previews; the whole list {:.2} ms (slowest {:.2})", r.0, r.1, runs[way][0].2, l.0, l.1);
        }
    }
}
