//! How a mirror brings the files of a design folder from its owner (remote KiCad, remote SolidCraft): many small ones in one answer, large ones alone.
//!
//! A design folder is mostly small files, and one request a file costs a whole way there and back each. `<kind>.blobs` names many files and answers with those
//! that are there, small, and still what the list said; the rest is asked for alone, as everything is from an owner of before. An answer grows while the line
//! is quick and shrinks when it is slow, so that on a slow line it is here before the request gives up.
use super::mirrorlist::{self, Entry, Kind};
use crate::{hub::Hub, net::farblob};
use base64::Engine;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};

/// Requests under way at once.
const AT_ONCE: usize = 6;
/// The largest file that comes with others.
const SMALL: u64 = 64 << 10;
/// The bytes of the files one request asks for: the first ones, and the least and the most. (More is not quicker, and both hubs hold each answer several times.)
const FIRST: u64 = 128 << 10;
const LEAST: u64 = 64 << 10;
const MOST: u64 = 256 << 10;
/// The most an owner puts in one answer, whatever is asked.
const ANSWER: u64 = 1 << 20;
/// The names in one request, which may have 256 KB.
const NAMES: usize = 180 << 10;
/// Files written at once. Each is flushed to the disk before it gets its name, and a flush can wait for what other programs write. Flushes that wait
/// together cost about as much as one, so the more at once, the fewer waits in a row.
pub const WRITES: usize = 64;

fn b64() -> base64::engine::GeneralPurpose { base64::engine::general_purpose::STANDARD }

/// The owner's answer to `<kind>.blobs`: of the files asked for, those that are there, small and unchanged.
pub fn answer(root: &Path, kind: &Kind, p: &Value) -> Result<Value, String> {
    #[cfg(test)] if mirrorlist::tests::is_before(root) { return Err("unknown remote method".into()) }
    let (mut files, mut sum) = (Vec::new(), 0);
    for f in p["files"].as_array().ok_or("files array required")? {
        let (Some(rel), Some(sha)) = (f["rel"].as_str(), f["sha256"].as_str()) else { continue };
        #[cfg(test)] if tests::left(rel) { continue }
        let Ok(Some((_, path, meta))) = mirrorlist::found(root, kind, rel) else { continue };
        if meta.len() > SMALL { continue }
        if sum + meta.len() > ANSWER { break }
        let Ok(bytes) = std::fs::read(&path) else { continue };
        if bytes.len() as u64 > SMALL || farblob::sha256_hex(&bytes) != sha { continue }
        sum += bytes.len() as u64;
        files.push(json!({"rel": rel, "data": b64().encode(bytes)}));
    }
    Ok(json!({"files": files}))
}

/// Files that are here. The next request of the same turn waits until `taken` is dropped, so no more than a few answers are held at once.
pub struct Got { pub files: Vec<(Entry, Vec<u8>)>, pub taken: oneshot::Sender<()> }

struct Queue { small: VecDeque<Entry>, alone: VecDeque<Entry>, size: u64, many: bool }
impl Queue {
    fn next(&mut self) -> Vec<Entry> {
        let (mut out, mut sum, mut names) = (Vec::new(), 0, 0);
        while let Some(e) = self.small.front() {
            sum += e.bytes; names += e.rel.len() + 100;
            if !out.is_empty() && (!self.many || sum > self.size || names > NAMES) { break }
            out.extend(self.small.pop_front());
        }
        if out.is_empty() { out.extend(self.alone.pop_front()) }
        out
    }
}

/// Bring `files`; each comes once, or an error for it. Dropping the receiver ends it.
pub fn bring(hub: &Arc<Hub>, kind: &'static Kind, link: &str, project: &str, files: Vec<Entry>) -> mpsc::Receiver<Result<Got, String>> {
    let (small, alone) = files.into_iter().partition(|e| e.bytes <= SMALL);
    let queue = Arc::new(Mutex::new(Queue { small, alone, size: FIRST, many: true }));
    let (tx, rx) = mpsc::channel(1);
    for _ in 0..AT_ONCE {
        let (hub, link, project, queue, tx) = (hub.clone(), link.to_string(), project.to_string(), queue.clone(), tx.clone());
        tokio::spawn(async move {
            while !tx.is_closed() {
                let mut turn = queue.lock().unwrap().next();
                let files = match turn.len() {
                    0 => break,
                    1 => { let e = turn.remove(0); one(&hub, kind, &link, &project, &e).await.map(|b| vec![(e, b)]) }
                    _ => {
                        let at = Instant::now(); let got = many(&hub, kind, &link, &project, &mut turn).await; let took = at.elapsed();
                        let mut q = queue.lock().unwrap();
                        if got.is_err() { q.many = false }
                        if took > Duration::from_secs(2) { q.size = (q.size / 2).max(LEAST) } else if took < Duration::from_millis(500) { q.size = (q.size * 2).min(MOST) }
                        // what did not come is asked for alone, and that says why
                        q.alone.extend(turn);
                        Ok(got.unwrap_or_default())
                    }
                };
                let (taken, wait) = oneshot::channel();
                if files.as_ref().is_ok_and(Vec::is_empty) { continue }
                if tx.send(files.map(|files| Got { files, taken })).await.is_err() { break }
                let _ = wait.await;
            }
        });
    }
    rx
}

/// Many files in one answer; those that came leave `turn`.
async fn many(hub: &Arc<Hub>, kind: &Kind, link: &str, project: &str, turn: &mut Vec<Entry>) -> Result<Vec<(Entry, Vec<u8>)>, String> {
    #[cfg(test)] tests::asked(&hub.cfg.home, 1, 0);
    let ask: Vec<Value> = turn.iter().map(|e| json!({"rel": e.rel, "sha256": e.sha256})).collect();
    let r = farblob::ask(hub, link, &format!("{}.blobs", kind.name), &json!({"project": project, "files": ask})).await?;
    let mut came: HashMap<&str, Vec<u8>> = r["files"].as_array().into_iter().flatten()
        .filter_map(|f| Some((f["rel"].as_str()?, b64().decode(f["data"].as_str()?).ok()?))).collect();
    let mut out = Vec::new();
    for e in std::mem::take(turn) {
        match came.remove(e.rel.as_str()) { Some(b) if farblob::sha256_hex(&b) == e.sha256 => out.push((e, b)), _ => turn.push(e) }
    }
    Ok(out)
}

/// One file: up to `kind.whole` bytes in one answer, a larger one (or one that did not come so) in pieces.
async fn one(hub: &Arc<Hub>, kind: &Kind, link: &str, project: &str, e: &Entry) -> Result<Vec<u8>, String> {
    #[cfg(test)] tests::asked(&hub.cfg.home, 0, 1);
    let (m, p) = (format!("{}.blob", kind.name), json!({"project": project, "rel": e.rel, "sha256": e.sha256}));
    if e.bytes <= kind.whole {
        if let Ok(r) = farblob::ask(hub, link, &m, &p).await {
            let raw = b64().decode(r["data"].as_str().unwrap_or("")).map_err(|why| format!("fetch {}: {why}", e.rel))?;
            return if farblob::sha256_hex(&raw) == e.sha256 { Ok(raw) } else { Err(format!("fetch {}: file changed during sync", e.rel)) }
        }
    }
    farblob::download(hub, link, &m, &p, &e.sha256, e.bytes).await.map_err(|why| format!("fetch {}: {why}", e.rel))
}

/// How many files the pull into a folder has written, and of how many.
static FAR: LazyLock<Mutex<HashMap<PathBuf, (usize, usize)>>> = LazyLock::new(Default::default);
/// Counts one pull's files; the count goes when the pull ends, however it ends.
pub struct Count(PathBuf);
impl Count {
    pub fn new(dir: &Path, of: usize) -> Self { FAR.lock().unwrap().insert(dir.to_path_buf(), (0, of)); Count(dir.to_path_buf()) }
    pub fn add(&self, n: usize) { if let Some(c) = FAR.lock().unwrap().get_mut(&self.0) { c.0 += n } }
    /// An error unless every file was counted: one that did not come and said nothing must not pass for a whole pull.
    pub fn whole(&self) -> Result<(), String> { match FAR.lock().unwrap().get(&self.0) { Some((n, of)) if n < of => Err(format!("only {n} of {of} files came")), _ => Ok(()) } }
}
impl Drop for Count { fn drop(&mut self) { FAR.lock().unwrap().remove(&self.0); } }

/// Nothing is said of a pull that is over before this.
const QUIET: Duration = Duration::from_secs(2);
/// While what is returned lives, `say` gets how far the pull into `dir` is, from two seconds on and then twice a second; and None at the end, if it was told anything.
pub fn tell<F, Fut>(dir: PathBuf, say: F) -> oneshot::Sender<()>
where F: Fn(Option<(usize, usize)>) -> Fut + Send + 'static, Fut: Future<Output = ()> + Send {
    let (keep, mut end) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let (mut wait, mut last) = (QUIET, None);
        while tokio::time::timeout(wait, &mut end).await.is_err() {
            wait = Duration::from_millis(500);
            let far = FAR.lock().unwrap().get(&dir).copied();
            if far.is_some() && far != last { last = far; say(far).await }
        }
        if last.is_some() { say(None).await }
    });
    keep
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;
    /// Per mirror's hub: requests for many files, requests for one.
    pub static ASKED: Mutex<Vec<(PathBuf, usize, usize)>> = Mutex::new(Vec::new());
    /// Names an owner leaves out of its answer, as it does with a file that changed after the list was made.
    static LEFT: Mutex<Vec<String>> = Mutex::new(Vec::new());
    pub fn left(rel: &str) -> bool { LEFT.lock().unwrap().iter().any(|l| l == rel) }
    pub fn asked(home: &Path, many: usize, one: usize) {
        let mut a = ASKED.lock().unwrap();
        match a.iter_mut().find(|x| x.0 == home) { Some(x) => { x.1 += many; x.2 += one } None => a.push((home.to_path_buf(), many, one)) }
    }
    fn took(home: &Path) -> (usize, usize) { let mut a = ASKED.lock().unwrap(); a.iter().position(|x| x.0 == home).map_or((0, 0), |i| { let x = a.remove(i); (x.1, x.2) }) }

    /// A first pull of a few hundred files, from an owner of now and one of before: the same files on both sides, and how many requests it took.
    pub async fn small_files_come_together<P>(home: &Path, own: &Path, here: &Path, kind: &Kind, part: &str, pull: impl Fn() -> P)
    where P: Future<Output = Result<Value, String>> {
        let own = &crate::plat::fs::canonicalize(own).unwrap(); let tree = |root: &Path| mirrorlist::all(root, kind).into_iter().map(|e| (e.rel, e.sha256)).collect::<BTreeSet<_>>();
        std::fs::create_dir_all(own.join("lib/größe 部品")).unwrap(); let put = |rel: String, n: usize| std::fs::write(own.join(rel), (0..n).map(|i| (i % 251) as u8).collect::<Vec<_>>()).unwrap();
        for i in 0..300 { put(format!("lib/{}f{i}.{part}", if i % 3 == 0 { "größe 部品/" } else { "" }), i * 7) } // (the first is empty)
        put(format!("lib/most.{part}"), SMALL as usize); put(format!("lib/more.{part}"), SMALL as usize + 1); put(format!("lib/large.{part}"), 300 << 10);
        let gone = || for e in std::fs::read_dir(here).into_iter().flatten().flatten() { if e.path().is_dir() { std::fs::remove_dir_all(e.path()).unwrap() } else { std::fs::remove_file(e.path()).unwrap() } };
        let left = [format!("lib/f1.{part}"), format!("lib/größe 部品/f3.{part}")];

        gone(); took(home); let v = pull().await.unwrap(); let all = tree(own); let n = all.len();
        assert_eq!((tree(here) == all, v["pulled"].as_u64()), (true, Some(n as u64)), "{:?}", v["conflicts"]);
        let (many, one) = took(home); assert!((1..=8).contains(&many) && one <= 4, "{n} files: {many} requests for many, {one} for one");
        let v = pull().await.unwrap(); assert_eq!((v["pulled"].as_u64(), took(home)), (Some(0), (0, 0)), "nothing changed, nothing asked");

        // what an answer leaves out is asked for alone
        LEFT.lock().unwrap().extend(left.clone()); gone(); pull().await.unwrap(); LEFT.lock().unwrap().retain(|l| !left.contains(l)); // (the other editor's test has its own)
        let (_, also) = took(home); assert_eq!((tree(here) == all, also >= 3), (true, true), "{also}");

        // an owner of before does not know the request: each file alone, as before, and it is not asked again and again
        mirrorlist::tests::before(own); gone(); let v = pull().await.unwrap();
        let (many, one) = took(home); assert_eq!((tree(here) == all, v["pulled"].as_u64(), many <= AT_ONCE, one), (true, Some(n as u64), true, n), "{many}");
    }

    #[test] fn an_owner_gives_only_the_small_files_of_the_design_that_are_as_the_list_said() {
        let d = crate::plat::tmp::dir("mirrorfetch-answer"); let kind = &crate::files::kicad::remote::LIST;
        for (rel, n) in [("a.kicad_sch", 5), ("lib/b.kicad_mod", SMALL as usize), ("big.kicad_mod", SMALL as usize + 1), (".git/c.kicad_mod", 5), ("notes.zip", 5)] { let p = d.join("p").join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, vec![b'x'; n]).unwrap() }
        std::fs::write(d.join("out.kicad_mod"), b"xxxxx").unwrap();
        #[cfg(unix)] std::os::unix::fs::symlink(d.join("out.kicad_mod"), d.join("p/link.kicad_mod")).unwrap();
        let sha = |n: usize| farblob::sha256_hex(&vec![b'x'; n]); let small = SMALL as usize;
        let ask = |fs: &[(&str, String)]| { let v = answer(&d.join("p"), kind, &json!({"files": fs.iter().map(|(r, s)| json!({"rel": r, "sha256": s})).collect::<Vec<_>>()})).unwrap(); v["files"].as_array().unwrap().iter().map(|f| f["rel"].as_str().unwrap().to_string()).collect::<Vec<_>>() };
        assert_eq!(ask(&[("a.kicad_sch", sha(5)), ("lib/b.kicad_mod", sha(small)), ("big.kicad_mod", sha(small + 1)), (".git/c.kicad_mod", sha(5)), ("notes.zip", sha(5)), ("link.kicad_mod", sha(5)),
            ("../out.kicad_mod", sha(5)), ("lib/../a.kicad_sch", sha(5)), ("gone.kicad_mod", sha(5))]), ["a.kicad_sch", "lib/b.kicad_mod"]);
        assert!(ask(&[("a.kicad_sch", sha(6))]).is_empty(), "changed since the list");
        // never more than the most, whatever is asked
        assert_eq!(ask(&vec![("lib/b.kicad_mod", sha(small)); 50]).len() as u64, ANSWER / SMALL);
        assert!(answer(&d.join("p"), kind, &json!({})).is_err());
    }

    #[test] fn a_turn_holds_what_fits_and_a_large_file_comes_alone() {
        let e = |rel: &str, bytes| Entry { rel: rel.into(), sha256: String::new(), bytes, mtime: 0 };
        let mut q = Queue { small: (0..10).map(|i| e(&format!("s{i}"), 30 << 10)).collect(), alone: [e("large", 9 << 20)].into(), size: 64 << 10, many: true };
        assert_eq!(q.next().len(), 2); q.size = MOST; assert_eq!(q.next().len(), 8); assert_eq!(q.next()[0].rel, "large"); assert!(q.next().is_empty());
        q.small = (0..5000).map(|i| e(&format!("{i}{}", "n".repeat(100)), 0)).collect(); let n = q.next().len(); assert!((500..1200).contains(&n), "{n} names in a request of 256 KB");
        q.many = false; assert_eq!(q.next().len(), 1);
    }

    #[tokio::test] async fn a_long_pull_says_how_far_it_is_and_a_short_one_nothing() {
        let d = crate::plat::tmp::dir("mirrorfetch-tell"); let said: Arc<Mutex<Vec<Option<(usize, usize)>>>> = Default::default();
        let start = || { let s = said.clone(); tell(d.to_path_buf(), move |far| { s.lock().unwrap().push(far); async {} }) };
        { let _t = start(); let c = Count::new(&d, 9); c.add(8); assert!(c.whole().unwrap_err().contains("8 of 9")); c.add(1); assert_eq!(c.whole(), Ok(())); }
        tokio::time::sleep(Duration::from_millis(100)).await; assert!(said.lock().unwrap().is_empty());
        let t = start(); { let c = Count::new(&d, 9); c.add(2); tokio::time::sleep(QUIET + Duration::from_millis(300)).await; c.add(3); tokio::time::sleep(Duration::from_millis(1300)).await; }
        drop(t); tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*said.lock().unwrap(), [Some((2, 9)), Some((5, 9)), None]);
    }
}
