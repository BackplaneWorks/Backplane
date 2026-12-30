//! How a mirror sends the files changed in it to their owner (remote KiCad, remote SolidCraft): many small ones in one request, and as many requests as
//! it takes. A request holds 256 KB; one that named every file was refused whole from about 1,100 on, and each file before it cost a way there and back. One of
//! 1,000 took the owner so long to write that it was sent again, and found its own files there as conflicts.
//!
//! The owner's side is as before: it writes a request's files together or none of them, and a file whose base is no longer what is there is a conflict. So
//! libraries and models go first, in parts, and the design documents (a schematic and its sheets, a board and its project) last and together, as an editor
//! saves them. What a part brought over stays and is recorded, whatever becomes of the next; what did not go is named and stays an edit to send.
//! A small file's bytes are in the request itself, which an owner of before takes as well; larger ones are staged there first (`net/farblob.rs`).
use super::mirrorlist::{rank, Kind};
use crate::{hub::Hub, net::farblob};
use base64::Engine;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet, VecDeque}, path::Path, sync::Arc};

/// What one request may hold, well below the 256 KB it is refused at.
const REQUEST: usize = 180 << 10;
/// And how many files, but for the documents of a save. The owner flushes them all before it answers, and a request without an answer for 20 s is sent again.
const FILES: usize = 64;
/// The largest file whose bytes go in the request. (Of a larger one that was sent before, `farblob::upload` sends only what changed.)
const SMALL: u64 = 32 << 10;
/// The largest file an owner that stages nothing can be sent: alone in a request.
const ALONE: usize = 180 << 10;
/// Files staged at once.
const AT_ONCE: usize = 6;

/// A file changed here: `base` is what the owner had when it was last fetched or sent ("" for a new one).
#[derive(Clone, Debug)]
pub struct Change { pub rel: String, pub base: String, pub sha256: String, pub bytes: u64 }
impl Change {
    fn small(&self) -> bool { (1..=SMALL).contains(&self.bytes) } // (an empty `data` means "staged" to an owner's SolidCraft)
    fn size(&self, data: bool) -> usize { self.rel.len() + 250 + if data { (self.bytes as usize).div_ceil(3) * 4 } else { 0 } }
}
struct Part { files: Vec<Change>, data: bool, together: bool }

/// The requests that carry `files`.
fn parts(files: Vec<Change>) -> VecDeque<Part> {
    let (docs, rest): (Vec<_>, Vec<_>) = files.into_iter().partition(|c| rank(&c.rel) == 0);
    let (small, large): (Vec<_>, Vec<_>) = rest.into_iter().partition(Change::small);
    let docs_fit = docs.iter().all(Change::small) && docs.iter().map(|c| c.size(true)).sum::<usize>() <= REQUEST;
    let mut out = VecDeque::new();
    for (files, data, together) in [(small, true, false), (large, false, false), (docs, docs_fit, true)] {
        let mut sum = REQUEST;
        for c in files {
            sum += c.size(data);
            if sum > REQUEST || !together && out.back().is_some_and(|p: &Part| p.files.len() >= FILES) { sum = c.size(data); out.push_back(Part { files: vec![], data, together }); }
            if let Some(p) = out.back_mut() { p.files.push(c) }
        }
    }
    out
}

/// What became of a push.
#[derive(Default)]
pub struct Sent {
    /// What the owner has now, with its hash.
    pub went: Vec<(String, String)>,
    /// The owner's words on the files that changed there too.
    pub refused: Vec<Value>,
    /// The owner takes nothing now: its files are locked, or in use.
    pub busy: Option<Value>,
    /// What did not go, but for `refused`.
    pub left: Vec<String>,
    why: Option<String>,
}
impl Sent {
    /// Some file did not go for another reason than a conflict or a busy owner; `of` were to go.
    pub fn failed(&self, of: usize) -> Option<String> {
        let why = self.why.as_ref()?; if of < 2 { return Some(why.clone()) }
        let n = self.left.len(); let more = if n > 3 { format!(" and {} more", n - 3) } else { String::new() };
        Some(format!("{n} of {of} files did not go to the other machine ({}{more}): {why}", self.left[..n.min(3)].join(", ")))
    }
    /// Names what did not go in the answer of the tools.
    pub fn tell(&self, answer: &mut Value) { if !self.left.is_empty() { answer["left"] = json!(self.left.len()); answer["leftFiles"] = json!(self.left[..self.left.len().min(50)]); } }
    fn stays(&mut self, files: impl IntoIterator<Item = Change>, why: Option<String>) { self.left.extend(files.into_iter().map(|c| c.rel)); if self.why.is_none() { self.why = why } }
}

/// Send `files` of the mirror `dir`. `ask` is the rest of the request. `went` gets what arrived after each part, to record it.
pub async fn send(hub: &Arc<Hub>, kind: &Kind, link: &str, dir: &Path, ask: &Value, files: Vec<Change>, mut went: impl FnMut(&[(String, String)])) -> Sent {
    let (method, mut out, mut todo) = (format!("{}.push", kind.name), Sent::default(), parts(files));
    'parts: while let Some(part) = todo.pop_front() {
        let together = part.together;
        let (mut items, alone) = ready(hub, link, dir, part, &mut out).await;
        for c in alone { todo.push_front(Part { files: vec![c], data: true, together: false }) }
        while !items.is_empty() {
            let mut p = ask.clone(); p["files"] = items.iter().map(|i| i.1.clone()).collect();
            let answer = hub.far_raw(link, &method, &p);
            #[cfg(test)] let answer = tests::through(dir, &p, answer);
            let (code, body) = answer.await;
            let mut rest = std::mem::take(&mut items);
            if code != 200 { out.stays(rest.into_iter().map(|i| i.0), Some(format!("remote push failed ({code})"))); break 'parts } // the machine is away
            let reply: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let mut here = vec![];
            if reply["ok"] == true {
                let wrote: HashSet<&str> = reply["result"]["written"].as_array().into_iter().flatten().filter_map(|w| w["rel"].as_str()).collect();
                let (there, not): (Vec<_>, Vec<_>) = rest.into_iter().partition(|i| wrote.contains(i.0.rel.as_str()));
                here.extend(there.into_iter().map(|i| (i.0.rel, i.0.sha256)));
                if !not.is_empty() { out.stays(not.into_iter().map(|i| i.0), Some("the other machine did not write them".into())) }
            } else if reply["error"] == "locked" || matches!(reply["reason"].as_str(), Some("unsaved agent edit" | "agent session busy" | "embedded editor busy")) {
                out.stays(rest.into_iter().map(|i| i.0), None); out.busy = Some(reply); break 'parts
            } else if let Some(said) = reply["conflict"].as_array().filter(|c| !c.is_empty()) {
                let said: HashMap<&str, &Value> = said.iter().filter_map(|c| Some((c["rel"].as_str()?, c))).collect(); let (all, before) = (rest.len(), out.refused.len());
                rest.retain(|(c, _)| match said.get(c.rel.as_str()) {
                    None => true,
                    // an earlier push whose answer never came did arrive
                    Some(v) if v["remoteSha256"] == json!(c.sha256) => { here.push((c.rel.clone(), c.sha256.clone())); false }
                    Some(v) => { out.refused.push((*v).clone()); false }
                });
                // the owner wrote nothing of this part. The others of it go again, but not the rest of a save whose document is in conflict
                if together && out.refused.len() > before { out.stays(rest.into_iter().map(|i| i.0), None) }
                else if rest.len() == all { out.stays(rest.into_iter().map(|i| i.0), Some("conflict".into())) } else { items = rest }
            } else {
                let why = reply["error"].as_str().unwrap_or("push refused").to_string();
                out.stays(rest.into_iter().map(|i| i.0), Some(why));
            }
            if !here.is_empty() { went(&here); out.went.extend(here) }
        }
    }
    out.stays(todo.into_iter().flat_map(|p| p.files), None);
    out
}

/// The entries of one request, staged where they are to be; and the files to send alone, to an owner that stages nothing. A file that is no longer what
/// was listed is left for the next look.
async fn ready(hub: &Arc<Hub>, link: &str, dir: &Path, part: Part, out: &mut Sent) -> (Vec<(Change, Value)>, Vec<Change>) {
    use futures_util::StreamExt;
    let data = part.data;
    let before = out.left.len();
    let mut got = futures_util::stream::iter(part.files.into_iter().map(|c| { let path = dir.join(&c.rel); async move {
        let bytes = match tokio::task::spawn_blocking(move || std::fs::read(path)).await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string())) { Ok(b) => b, Err(e) => return (c, Err(e)) };
        if farblob::sha256_hex(&bytes) != c.sha256 { return (c, Ok(None)) }
        let mut item = json!({"rel": c.rel, "baseSha256": c.base, "sha256": c.sha256});
        if data { item["data"] = json!(base64::engine::general_purpose::STANDARD.encode(&bytes)); return (c, Ok(Some(Ok(item)))) }
        let up = farblob::upload(hub, link, &bytes).await;
        #[cfg(test)] let up = if tests::stages_nothing(dir) { Err("unknown remote method".into()) } else { up };
        match up {
            Ok(_) => (c, Ok(Some(Ok(item)))),
            Err(_) if (1..=ALONE).contains(&bytes.len()) => (c, Ok(Some(Err(())))),
            Err(e) => { let e = format!("send {}: {e}", c.rel); (c, Err(e)) }
        }
    }})).buffered(AT_ONCE);
    let (mut items, mut alone) = (vec![], vec![]);
    while let Some((c, r)) = got.next().await {
        match r { Ok(None) => out.stays([c], Some("file changed while sending".into())), Ok(Some(Ok(item))) => items.push((c, item)), Ok(Some(Err(()))) => alone.push(c), Err(e) => out.stays([c], Some(e)) }
    }
    if part.together && out.left.len() != before {
        out.stays(items.drain(..).map(|(c, _)| c).chain(alone.drain(..)), None);
    }
    (items, alone)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*; use crate::files::{mirrorlist, syncsafe};
    use std::{collections::BTreeMap, future::Future, path::PathBuf, sync::Mutex};

    /// What happens to a request instead of an answer.
    #[derive(Clone)]
    enum Fate { Away, Lost, Says(Value) }
    /// Per mirror: the number of files in each request, and what becomes of which.
    static SEEN: Mutex<BTreeMap<PathBuf, (Vec<usize>, Vec<(usize, Fate)>)>> = Mutex::new(BTreeMap::new());
    static OLD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    pub fn stages_nothing(dir: &Path) -> bool { OLD.lock().unwrap().iter().any(|d| d == dir) }
    pub async fn through(dir: &Path, p: &Value, answer: impl Future<Output = (u16, String)>) -> (u16, String) {
        assert!(p.to_string().len() < 200 << 10, "a request is refused at 256 KB");
        let fate = { let mut g = SEEN.lock().unwrap(); let (seen, fates) = g.entry(dir.to_path_buf()).or_default(); seen.push(p["files"].as_array().unwrap().len()); let n = seen.len() - 1; fates.iter().find(|f| f.0 == n).map(|f| f.1.clone()) };
        match fate { None => answer.await, Some(Fate::Away) => (0, String::new()), Some(Fate::Lost) => { answer.await; (504, String::new()) } Some(Fate::Says(v)) => (200, v.to_string()) }
    }
    fn seen(dir: &Path) -> Vec<usize> { SEEN.lock().unwrap().remove(dir).unwrap_or_default().0 }
    fn fated(dir: &Path, n: usize, f: Fate) { SEEN.lock().unwrap().insert(dir.to_path_buf(), (vec![], vec![(n, f)])); }

    /// What is tried, each in a project of its own.
    #[derive(Clone, Copy, PartialEq)]
    pub enum Case { Many, Fails, Killed, Edited }
    /// Pushes of many files, for both editors: `doc` and `part` are the endings of a design document and of a library's file.
    pub async fn many_files<P, S>(case: Case, own: &Path, here: &Path, kind: &Kind, doc: &str, part: &str, busy: Value, pull: impl Fn() -> P, push: impl Fn() -> S)
    where P: Future<Output = Result<Value, String>>, S: Future<Output = Result<Value, String>> {
        let tree = |root: &Path| mirrorlist::all(root, kind).into_iter().map(|e| (e.rel, e.sha256)).collect::<BTreeMap<_, _>>();
        let put = |root: &Path, rel: &str, b: &str| { let p = root.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b).unwrap() };
        let lib = |i: usize| format!("lib/größe {}/f{i}.{part}", i % 7); let (d1, d2) = (format!("top.{doc}"), format!("sheet.{doc}"));
        let n = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0) as usize;
        pull().await.unwrap(); seen(here);

        if case == Case::Many {
            // more than one request ever named: all of them go, a document last, and nothing is sent twice
            for i in 0..1200 { put(here, &lib(i), &format!("one {i}")) } put(here, &d1, "one"); put(here, &format!("lib/large.{part}"), &"l".repeat(300 << 10)); put(here, &format!("lib/empty.{part}"), "");
            let v = push().await.unwrap(); let sent = seen(here);
            assert_eq!((n(&v, "pushed"), v["conflict"] == true, tree(own) == tree(here)), (1203, false, true), "{sent:?}");
            assert!(sent.len() <= 22 && sent.iter().all(|n| *n <= FILES) && sent.last() == Some(&1), "{sent:?}");
            assert_eq!((n(&push().await.unwrap(), "pushed"), seen(here).len()), (0, 0));

            // one file changed there too: it alone is the conflict, all others go
            for i in 0..100 { put(here, &lib(i), &format!("two {i}")) } put(own, &lib(7), "theirs");
            let v = push().await.unwrap(); seen(here);
            assert_eq!((n(&v, "pushed"), v["conflict"] == true, v["conflicts"].as_array().unwrap().len(), v["conflicts"][0]["rel"].as_str()), (99, true, 1, Some(lib(7).as_str())), "{v}");
            assert_eq!((std::fs::read_to_string(own.join(lib(7))).unwrap(), std::fs::read_to_string(own.join(lib(8))).unwrap()), ("theirs".into(), "two 8".into()));
            put(here, &lib(7), "theirs"); pull().await.unwrap();

            // a save of two documents, one of which changed there: neither is written, as before, and what stays is said
            put(here, &d2, "one"); push().await.unwrap();
            put(here, &d1, "mine"); put(here, &d2, "mine"); put(here, &lib(1), "mine"); put(own, &d2, "theirs"); let v = push().await.unwrap(); seen(here);
            assert_eq!((n(&v, "pushed"), n(&v, "left"), v["leftFiles"][0].as_str(), v["conflicts"][0]["rel"].as_str()), (1, 1, Some(d1.as_str()), Some(d2.as_str())), "{v}");
            assert_eq!((std::fs::read_to_string(own.join(&d1)).unwrap(), std::fs::read_to_string(own.join(&d2)).unwrap()), ("one".into(), "theirs".into()));
            put(here, &d2, "theirs"); pull().await.unwrap(); push().await.unwrap(); seen(here); assert!(tree(own) == tree(here));
        }

        // four parts: 64, 64 and 12 files, and a document
        const LIB: usize = 2 * FILES + 12;
        if case == Case::Fails {
            // the third part fails: what went stays there and is recorded, the others are named and go with the next push, without a conflict. A request that never
            // arrives, one whose answer is lost, and an owner that refuses a part (then the parts after it go all the same)
            for (round, fate) in [Fate::Away, Fate::Lost, Fate::Says(json!({"ok": false, "error": "write lib: no space"}))].into_iter().enumerate() {
                for i in 0..LIB { put(here, &lib(i), &format!("round {round} {i}")) } put(here, &d1, &format!("round {round}"));
                fated(here, 2, fate); let why = push().await.unwrap_err(); let sent = seen(here); let missing = tree(here).iter().filter(|(k, v)| tree(own).get(*k) != Some(*v)).count();
                let (named, gone) = match round { 0 => (13, 13), 1 => (13, 1), _ => (12, 12) };
                assert!(why.starts_with(&format!("{named} of {} files did not go to the other machine (", LIB + 1)) && missing == gone, "round {round}: {why}, {missing} missing, {sent:?}");
                assert_eq!(sent, if round == 2 { vec![FILES, FILES, 12, 1] } else { vec![FILES, FILES, 12] });
                let v = push().await.unwrap(); seen(here); assert_eq!((n(&v, "pushed"), v["conflict"] == true, tree(own) == tree(here)), (named, false, true), "round {round}: {v}");
            }

            // the owner's files get locked, or in use, on the way: what went is recorded, the rest waits, and no conflict stays
            for i in 0..LIB { put(here, &lib(i), &format!("busy {i}")) }
            fated(here, 1, Fate::Says(busy)); let v = push().await.unwrap(); seen(here);
            assert_eq!((n(&v, "pushed"), n(&v, "left"), v["locked"] == true || v["retry"] == true), (FILES, LIB - FILES, true), "{v}");
            let v = push().await.unwrap(); seen(here); assert_eq!((n(&v, "pushed"), v["conflict"] == true, tree(own) == tree(here)), (LIB - FILES, false, true), "{v}");

            // an owner that stages nothing: what fits goes with others or alone, what does not is named
            OLD.lock().unwrap().push(here.to_path_buf());
            for (rel, n) in [("s1", 9), ("s2", 9), ("m1", 100 << 10), ("m2", 100 << 10), ("big", 300 << 10)] { put(here, &format!("old/{rel}.{part}"), &"o".repeat(n)) }
            let why = push().await.unwrap_err(); let mut sent = seen(here); sent.sort(); assert_eq!(sent, [1, 1, 2], "{why}"); assert!(why.starts_with("1 of 5") && why.contains("old/big"), "{why}");
            OLD.lock().unwrap().retain(|d| d != here); push().await.unwrap(); seen(here); assert!(tree(own) == tree(here));
        }

        if case == Case::Edited {
            // a file is saved on the owner while a push that found it unchanged is being written: it is kept and is the conflict, and the others go
            for i in 0..20 { put(here, &lib(i), &format!("before {i}")) } put(here, &d1, "before"); put(here, &d2, "before"); push().await.unwrap(); seen(here);
            for i in 0..20 { put(here, &lib(i), &format!("mine {i}")) }
            syncsafe::tests::EDITS.lock().unwrap().push((own.to_path_buf(), own.join(lib(6)), "theirs")); let v = push().await.unwrap(); seen(here);
            assert_eq!((n(&v, "pushed"), v["conflict"] == true, v["conflicts"].as_array().unwrap().len(), v["conflicts"][0]["rel"].as_str()), (19, true, 1, Some(lib(6).as_str())), "{v}");
            assert_eq!((std::fs::read_to_string(own.join(lib(6))).unwrap(), std::fs::read_to_string(own.join(lib(13))).unwrap()), ("theirs".into(), "mine 13".into()));
            put(here, &lib(6), "theirs"); pull().await.unwrap();
            // one of a save's two documents: neither is written
            put(here, &d1, "mine"); put(here, &d2, "mine");
            syncsafe::tests::EDITS.lock().unwrap().push((own.to_path_buf(), own.join(&d1), "theirs")); let v = push().await.unwrap(); seen(here);
            assert_eq!((n(&v, "pushed"), v["conflicts"][0]["rel"].as_str()), (0, Some(d1.as_str())), "{v}");
            assert_eq!((std::fs::read_to_string(own.join(&d1)).unwrap(), std::fs::read_to_string(own.join(&d2)).unwrap()), ("theirs".into(), "before".into()));
        }

        if case == Case::Killed {
            // killed, or cut off with the power, at any step: whatever the record says then, all that arrived is seen as arrived, and the rest goes
            for i in 0..LIB { put(here, &lib(i), &format!("before {i}")) } put(here, &d1, "before"); push().await.unwrap();
            let d = crate::plat::tmp::dir("mirrorpush-killed"); syncsafe::tests::copy(own, &d.join("own"));
            for i in 0..LIB { put(here, &lib(i), &format!("killed {i}")) } put(here, &d1, "killed");
            let steps = syncsafe::tests::killed_at_each_step(here, &d.join("steps"), &push).await; seen(here); syncsafe::tests::copy(own, &d.join("after")); assert!(steps.len() >= 6, "{}", steps.len());
            for (i, step) in steps.iter().enumerate() { for owner in ["own", "after"] { for first in [true, false] {
                if owner == "own" && i > 0 { continue } // (from the first record on, the owner has what it names)
                syncsafe::tests::put_back(step, here); syncsafe::tests::put_back(&d.join(owner), own);
                if first { let v = pull().await.unwrap(); assert_eq!(v["conflicts"], json!([]), "killed at {i}, {owner}") }
                let v = push().await.unwrap(); seen(here); assert!(v["conflict"] != true && tree(own) == tree(here) && std::fs::read_to_string(own.join(&d1)).unwrap() == "killed", "killed at {i}, {owner}, pull first {first}: {v}");
            } } }
        }
    }

    #[tokio::test]
    async fn a_sheet_changed_after_listing_holds_the_whole_request() {
        let d = crate::plat::tmp::dir("mirror-save-set");
        let hub = Hub::start(crate::hub::Cfg {
            home: d.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(),
            listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into(),
        }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let files = ["top.kicad_sch", "sheet.kicad_sch"].into_iter().map(|rel| {
            std::fs::write(d.join(rel), "one").unwrap();
            Change { rel: rel.into(), bytes: 3, sha256: farblob::sha256_hex(b"one"), base: String::new() }
        }).collect();
        std::fs::write(d.join("sheet.kicad_sch"), "two").unwrap();
        let mut out = Sent::default();
        let (items, alone) = ready(&hub, "link", &d, parts(files).pop_front().unwrap(), &mut out).await;
        assert!(items.is_empty() && alone.is_empty());
        assert_eq!(out.left.len(), 2);
        assert!(out.failed(2).unwrap().contains("sheet.kicad_sch"));
    }

    #[test] fn a_request_holds_what_fits_and_a_saves_documents_stay_together() {
        let c = |rel: &str, bytes| Change { rel: rel.into(), base: String::new(), sha256: "0".repeat(64), bytes };
        let shape = |f: Vec<Change>| parts(f).into_iter().map(|p| (p.files.len(), p.data, p.together)).collect::<Vec<_>>();
        assert_eq!(shape(vec![c("a.kicad_pcb", 9 << 20), c("a.kicad_pro", 9), c("l/b.kicad_mod", 9)]), [(1, true, false), (2, false, true)], "a board that is staged takes its project with it");
        assert_eq!(shape((0..30).map(|i| c(&format!("{i}.kicad_sch"), 30 << 10)).collect()), [(30, false, true)], "too much for one request: staged, and named in one");
        assert_eq!(shape((0..10).map(|i| c(&format!("{i}.step"), 30 << 10)).collect()), [(4, true, false), (4, true, false), (2, true, false)]);
        assert_eq!(shape((0..130).map(|i| c(&format!("{i}.step"), 1)).collect()), [(64, true, false), (64, true, false), (2, true, false)]);
        assert_eq!(shape(vec![c("a.step", 0), c("b.step", 40 << 10)]), [(2, false, false)], "an empty one and a larger one are staged");
        assert!(parts(vec![]).is_empty());
    }
}
