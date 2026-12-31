//! Backplane's own refs after the computer went down hard. git syncs neither a ref nor a loose object to the disk, so the ones written in the
//! last seconds can come back with no bytes, or with only zeros. One such ref under `refs/backplane/` ends every `git fetch` and `gc` of the
//! project, for the person too, and its own number is refused for good ("reference broken").
//!
//! Such a ref is set aside, into `<git dir>/backplane-broken/<time>/`; nothing is deleted. Broken means exactly: the file was read, and is empty
//! or all zeros; or it names an object whose file was, and git has no other copy. git's own gc moves such a ref into `packed-refs` before it
//! fails: git takes it out there again, and its name and id are kept under `packed/`. A file that cannot be read, one with anything else in it, or a
//! ref whose `.lock` is there is left alone. Never touched: a ref outside `refs/backplane/`, HEAD, an index, a work tree. (git gives a file its
//! last name only when it is written, so a short one is no ref being written now.)
use super::{git, reach};
use crate::hub::Hub;
use std::{collections::HashSet, io::{Read, Write}, path::{Path, PathBuf}, sync::Arc};

const OURS: &str = "refs/backplane/";
const ASIDE: &str = "backplane-broken";

#[derive(Debug, Default, PartialEq)]
pub struct Mended { /** the refs set aside */ pub refs: Vec<String>, /** object files set aside */ pub objects: usize, /** refs put back to their last whole commit */ pub back: usize }

/// Once after the hub's start, beside it: every project's repository, one after the other.
pub fn start(hub: &Arc<Hub>) {
    if crate::copy::on() { return }
    let hub = Arc::downgrade(hub);
    tokio::spawn(async move {
        let roots: Vec<PathBuf> = { let Some(h) = hub.upgrade() else { return }; let m = h.model().await; super::share::projects_of(&m).into_iter().map(|p| p.1).collect() };
        let mut seen = HashSet::new();
        for root in roots {
            let root = root.to_string_lossy().into_owned();
            let Ok(Some(d)) = git::dirs_of(&root).await else { continue };
            if seen.insert(d.common.clone()) { let _ = reach::apart(&root.clone(), move || async move { mend(&root, &d.common, None).await }).await; }
        }
    });
}
/// `write` (an update-ref of `reference`), and once more when it failed on a ref the crash broke.
pub async fn again<F: std::future::Future<Output = git::Ran>>(dir: &str, reference: &str, write: impl Fn() -> F) -> git::Ran {
    let r = write().await; if r.code == 0 || !one(dir, reference).await { return r } write().await
}
/// Whether `reference` was broken, and is mended now.
pub async fn one(dir: &str, reference: &str) -> bool {
    if crate::copy::on() || !reference.starts_with(OURS) { return false }
    let Ok(Some(d)) = git::dirs_of(dir).await else { return false };
    !mend(dir, &d.common, Some(reference)).await.refs.is_empty()
}

fn is_id(s: &str) -> bool { matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit()) }
/// A plain file that is empty or begins with nothing but zeros: neither a ref nor an object ever does. Not one that cannot be read.
fn dead(p: &Path) -> bool {
    let Ok(m) = std::fs::symlink_metadata(p) else { return false };
    let mut b = [1u8; 64];
    m.is_file() && (m.len() == 0 || std::fs::File::open(p).and_then(|mut f| f.read(&mut b)).is_ok_and(|n| n > 0 && b[..n].iter().all(|x| *x == 0)))
}
/// The names in `dir` that are folders (or files), links not followed.
fn names(dir: &Path, folders: bool) -> Vec<String> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| if folders { t.is_dir() } else { t.is_file() })).filter_map(|e| e.file_name().into_string().ok()).collect()
}
/// The loose objects in `dir` (`objects`): their ids. A file git is still writing (`tmp_obj_...`) is none.
fn objects(dir: &Path) -> Vec<String> {
    names(dir, true).into_iter().filter(|a| a.len() == 2).flat_map(|a| names(&dir.join(&a), false).into_iter().map(move |b| format!("{a}{b}"))).filter(|id| is_id(id)).collect()
}
fn at(id: &str) -> String { format!("objects/{}/{}", &id[..2], &id[2..]) }
fn refs(common: &Path, under: &str, out: &mut Vec<String>) {
    let dir = common.join(under);
    out.extend(names(&dir, false).into_iter().filter(|n| !n.ends_with(".lock")).map(|n| format!("{under}{n}")));
    for n in names(&dir, true) { refs(common, &format!("{under}{n}/"), out) }
}
fn aside(common: &Path, to: &Path, name: &str) -> bool {
    let to = to.join(name); if to.symlink_metadata().is_ok() { return false }
    to.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) && std::fs::rename(common.join(name), to).is_ok()
}
/// `aside` for a ref, under git's own lock for it and only while it still says `was`.
fn ref_aside(common: &Path, to: &Path, name: &str, was: &[u8]) -> bool {
    let lock = common.join(format!("{name}.lock"));
    if std::fs::File::create_new(&lock).is_err() { return false }
    let done = std::fs::read(common.join(name)).is_ok_and(|now| now == was) && aside(common, to, name);
    let _ = std::fs::remove_file(&lock); done
}
/// What git says of each id: its type, "missing", or "" when it did not say.
async fn kinds(dir: &str, ids: &[String]) -> Vec<String> {
    if ids.is_empty() { return vec![] }
    let r = git::proc_in("git", &["cat-file", "--batch-check=%(objectname) %(objecttype)"], dir, &[("GIT_NO_LAZY_FETCH", "1")], format!("{}\n", ids.join("\n")).as_bytes()).await;
    ids.iter().map(|id| r.raw().lines().find_map(|l| l.strip_prefix(id.as_str())?.strip_prefix(' ')).unwrap_or("").to_string()).collect()
}

/// Mends the repository `common` (`dir` is in it): all of Backplane's refs and the loose objects, or `only` one ref and what it names.
async fn mend(dir: &str, common: &str, only: Option<&str>) -> Mended {
    let common = PathBuf::from(common); let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_millis());
    let to = common.join(ASIDE).join(now.to_string());
    let (c, t, one) = (common.clone(), to.clone(), only.map(str::to_string));
    // (a ref's name, what its file says, and the lost object it names)
    let (moved, lost, found) = reach::blocking(move || {
        let mut all = vec![]; match &one { Some(r) => all.push(r.clone()), None => if c.join(OURS).symlink_metadata().is_ok_and(|m| m.is_dir()) { refs(&c, OURS, &mut all) } }
        let said: Vec<(String, Vec<u8>, String)> = all.into_iter().filter_map(|r| {
            let p = c.join(&r); if !p.symlink_metadata().is_ok_and(|m| m.is_file()) { return None }
            let b = std::fs::read(p).ok()?; let id = std::str::from_utf8(&b).map_or("", str::trim).to_string(); Some((r, b, id))
        }).collect();
        let look = if one.is_some() { said.iter().map(|x| x.2.clone()).filter(|id| is_id(id)).collect() } else { objects(&c.join("objects")) };
        let moved = look.iter().filter(|id| dead(&c.join(at(id))) && aside(&c, &t, &at(id))).count();
        // those set aside earlier too: a hub that ended in between left the ref
        let lost: HashSet<String> = names(&c.join(ASIDE), true).iter().flat_map(|n| objects(&c.join(ASIDE).join(n).join("objects"))).collect();
        let found: Vec<_> = said.into_iter().filter(|(_, b, id)| b.iter().all(|x| *x == 0) || lost.contains(id)).collect();
        (moved, lost, found)
    }).await;
    let named: Vec<String> = found.iter().map(|x| x.2.clone()).filter(|id| is_id(id)).collect();
    let gone = missing(dir, named).await;
    let mut m = Mended { objects: moved, ..Default::default() };
    for (name, was, id) in found {
        if is_id(&id) && !gone.contains(&id) { continue } // in a pack too, or written again since
        let (c, t, n) = (common.clone(), to.clone(), name.clone());
        if !reach::blocking(move || ref_aside(&c, &t, &n, &was)).await { continue }
        if back(dir, &common, &name).await { m.back += 1 }
        m.refs.push(name);
    }
    // (only now: a loose ref lies over the packed one. Nothing was ever lost here: not read)
    if !lost.is_empty() {
        let (c, one) = (common.clone(), only.map(str::to_string));
        let found = reach::blocking(move || packed(&c, &lost, one.as_deref())).await;
        let gone = missing(dir, found.iter().map(|x| x.1.clone()).collect()).await;
        for (name, id) in found {
            if !gone.contains(&id) { continue }
            let (c, t, n, i) = (common.clone(), to.clone(), name.clone(), id.clone());
            if !reach::blocking(move || note(&c, &t, &n, &i)).await { continue }
            // git takes its lock, writes every other line again as it is, and refuses when the ref says something else by now
            let whole = last_whole(dir, &common, &name).await.0;
            let done = match &whole { Some(w) => update(dir, &[&name, w, &id]).await, None => update(dir, &["-d", &name, &id]).await };
            if !done { let (t, n) = (to.clone(), name.clone()); reach::blocking(move || unnote(&t, &n)).await; continue }
            if whole.is_some() { m.back += 1 }
            if !m.refs.contains(&name) { m.refs.push(name) }
        }
    }
    if m != Mended::default() { let _ = writeln!(std::io::stderr(), "files: after a crash, set {} broken refs of Backplane and {} empty objects aside in {} ({} refs back at their last whole commit)", m.refs.len(), m.objects, to.display(), m.back); }
    m
}
/// Those of `ids` git says it has nowhere.
async fn missing(dir: &str, mut ids: Vec<String>) -> HashSet<String> {
    ids.sort(); ids.dedup(); kinds(dir, &ids).await.into_iter().zip(ids).filter(|(k, _)| k == "missing").map(|x| x.1).collect()
}
/// Backplane's refs (or `only` one) that `packed-refs` has on a `lost` object, with no loose ref over them: name and id.
fn packed(common: &Path, lost: &HashSet<String>, only: Option<&str>) -> Vec<(String, String)> {
    let text = std::fs::read(common.join("packed-refs")).unwrap_or_default();
    text.split(|b| *b == b'\n').filter_map(|l| {
        let (id, name) = std::str::from_utf8(l).ok()?.split_once(' ')?;
        let ours = name.starts_with(OURS) && only.map_or(true, |o| o == name) && lost.contains(id);
        (ours && common.join(name).symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)).then(|| (name.to_string(), id.to_string()))
    }).collect()
}
/// Keeps a packed ref's id under its name, and its log, which goes with the ref.
fn note(common: &Path, to: &Path, name: &str, id: &str) -> bool {
    let (p, l) = (to.join("packed").join(name), to.join("logs").join(name)); let log = common.join("logs").join(name);
    let folder = |p: &Path| p.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok());
    folder(&p) && std::fs::write(&p, format!("{id}\n")).is_ok() && (!log.is_file() || folder(&l) && std::fs::copy(&log, &l).is_ok())
}
/// `note` taken back, with the folders it leaves empty.
fn unnote(to: &Path, name: &str) {
    for p in [to.join("packed").join(name), to.join("logs").join(name)] {
        let _ = std::fs::remove_file(&p);
        for d in p.ancestors().skip(1).take_while(|d| d.starts_with(to)) { if std::fs::remove_dir(d).is_err() { break } }
    }
}
async fn update(dir: &str, args: &[&str]) -> bool {
    const WHO: [(&str, &str); 2] = [("GIT_COMMITTER_NAME", "Backplane"), ("GIT_COMMITTER_EMAIL", "backplane@localhost")];
    let a: Vec<&str> = ["update-ref"].iter().chain(args).copied().collect(); git::proc("git", &a, dir, &WHO).await.code == 0
}
/// The last commit in a ref's log that git has, and every id the log names.
async fn last_whole(dir: &str, common: &Path, name: &str) -> (Option<String>, Vec<String>) {
    let log = common.join("logs").join(name);
    let text = reach::blocking(move || std::fs::read(log).unwrap_or_default()).await; let text = String::from_utf8_lossy(&text);
    let ids: Vec<String> = text.lines().rev().filter_map(|l| l.split(' ').nth(1)).filter(|id| is_id(id)).map(str::to_string).collect();
    let near = &ids[..ids.len().min(50)];
    (kinds(dir, near).await.iter().position(|k| k == "commit").map(|n| near[n].clone()), ids)
}
/// A ref with a log (design commits, one on the other) goes back to the last commit in it that git has: without a ref what it recorded would be
/// dropped in time. Over an older value in `packed-refs` only when the log has that one too.
async fn back(dir: &str, common: &Path, name: &str) -> bool {
    let (Some(id), log) = last_whole(dir, common, name).await else { return false };
    let now = git::proc_ro("git", &["rev-parse", "-q", "--verify", name], dir, &[]).await.answer().to_string();
    if now == id || !now.is_empty() && !log.contains(&now) { return false }
    let old = if now.is_empty() { "0".repeat(id.len()) } else { now }; update(dir, &[name, &id, &old]).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::mend_tests::{cut, g, object, repo, sh};
    fn all(d: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        fn walk(p: &Path, out: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) { for e in std::fs::read_dir(p).unwrap().flatten() { let p = e.path(); if e.file_type().unwrap().is_dir() { walk(&p, out) } else { let b = std::fs::read(&p).unwrap_or_default(); out.insert(p, b); } } }
        let mut m = Default::default(); walk(d, &mut m); m
    }
    fn made(d: &Path, r: &str, text: &str) -> String {
        std::fs::write(d.join("a.txt"), text).unwrap(); g(d, &["add", "a.txt"]); let t = g(d, &["write-tree"]); g(d, &["reset", "-q"]);
        let c = g(d, &["commit-tree", "-m", text, "-p", "HEAD", &t]); g(d, &["update-ref", r, &c]); c
    }
    async fn run(d: &Path) -> Mended { mend(&d.to_string_lossy(), &d.join(".git").to_string_lossy(), None).await }
    const R: &str = "refs/backplane/snapshots/dGg/2";

    #[tokio::test] async fn fetch_and_gc_work_again_after_each_kind_of_loss() {
        for (what, refs, objects) in [("ref", 1, 0), ("zeros", 1, 0), ("ref and commit", 1, 1), ("commit", 1, 1), ("commit of zeros", 1, 1), ("commit, ref left by a hub that ended", 1, 0), ("commit, no ref", 0, 1)] {
            let (_t, d, _) = repo("mend-kinds"); let first = made(&d, "refs/backplane/snapshots/dGg/1", "s1"); let c = made(&d, R, "s2"); let at_ref = d.join(".git").join(R);
            match what { "ref" => cut(&at_ref, b""), "zeros" => cut(&at_ref, &[0; 41]), "ref and commit" => { cut(&at_ref, b""); cut(&object(&d, &c), b"") } "commit" => cut(&object(&d, &c), b""),
                "commit of zeros" => cut(&object(&d, &c), &[0; 150]), "commit, no ref" => { std::fs::remove_file(&at_ref).unwrap(); cut(&object(&d, &c), b"") }
                _ => { let to = d.join(".git").join(ASIDE).join("1").join(at(&c)); std::fs::create_dir_all(to.parent().unwrap()).unwrap(); cut(&object(&d, &c), b""); std::fs::rename(object(&d, &c), to).unwrap() } }
            assert!(!sh(&d, &["gc", "-q"]).0, "{what}: the fault itself");
            let m = run(&d).await; assert_eq!((m.refs.len(), m.objects, m.back), (refs, objects, 0), "{what}");
            g(&d, &["fetch", "-q"]); g(&d, &["gc", "-q"]); assert_eq!(g(&d, &["rev-parse", "refs/backplane/snapshots/dGg/1"]), first, "{what}");
            assert_eq!(all(&d.join(".git").join(ASIDE)).len(), refs + 1.max(objects) - usize::from(what == "ref" || what == "zeros"), "{what}: kept"); assert_eq!(run(&d).await, Mended::default(), "{what}: once");
        }
    }
    /// The same faults in everything that is not Backplane's: not one byte of it changes. Nor does a ref of its own that is not surely broken.
    #[tokio::test] async fn nothing_of_the_persons_is_touched() {
        let (_t, d, _) = repo("mend-foreign"); let gd = d.join(".git"); let c = made(&d, R, "s2");
        for r in ["refs/heads/x", "refs/tags/x", "refs/remotes/origin/x", "refs/stash", "refs/backplanes/x", "refs/notes/backplane/x"] { let p = gd.join(r); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "").unwrap() }
        let ours = |n: &str, b: &[u8]| std::fs::write(gd.join("refs/backplane/snapshots/dGg").join(n), b).unwrap();
        ours("7", b""); ours("7.lock", b""); ours("8", b"half a na"); ours("9", b"ref: refs/heads/main\n"); ours("10", format!("{}\n", "1".repeat(40)).as_bytes());
        std::fs::write(gd.join("objects").join(&c[..2]).join("tmp_obj_x1"), "").unwrap(); std::fs::write(gd.join("index.lock"), "").unwrap();
        #[cfg(unix)] { let out = d.join("elsewhere"); std::fs::create_dir(&out).unwrap(); std::fs::write(out.join("1"), "").unwrap(); std::os::unix::fs::symlink(&out, gd.join("refs/backplane/linked")).unwrap();
            use std::os::unix::fs::PermissionsExt; ours("11", &[0; 41]); std::fs::set_permissions(gd.join("refs/backplane/snapshots/dGg/11"), PermissionsExt::from_mode(0)).unwrap(); }
        let was = all(&d); assert_eq!(run(&d).await, Mended::default()); assert_eq!(all(&d), was);
        for r in ["HEAD", "refs/heads/x", "refs/stash"] { assert!(!one(&d.to_string_lossy(), r).await) } assert_eq!(all(&d), was);
        // the person's own last commit lost: only the empty object file moves, their branch keeps its name for it
        let head = g(&d, &["rev-parse", "HEAD"]); cut(&object(&d, &head), b""); let was = all(&d); let m = run(&d).await; assert_eq!((m.refs, m.objects), (vec![], 1));
        let mut now = all(&d); now.retain(|p, _| !p.starts_with(gd.join(ASIDE))); let mut want = was; want.remove(&object(&d, &head)); assert_eq!(now, want);
    }
    /// Packed refs pointing to a lost commit (from an earlier pack-refs or a pre-2.56 gc that packed refs before failing). Every line of `packed-refs` that is not Backplane's stays as it was.
    #[tokio::test] async fn refs_a_failed_gc_has_packed_already_go_too() {
        for held in [false, true] {
            let (_t, d, top) = repo("mend-gc"); let gd = d.join(".git"); let r = |n: u32| format!("refs/backplane/snapshots/dGg/{n}"); const LOG: &str = "refs/backplane/design/main"; const GONE: &str = "refs/backplane/design/gone";
            let whole = made(&d, &r(1), "s1"); let lost = made(&d, &r(2), "s2"); for n in [3, 4] { g(&d, &["update-ref", &r(n), &lost]); }
            g(&d, &["update-ref", "--create-reflog", LOG, &whole]); g(&d, &["update-ref", LOG, &lost]); g(&d, &["update-ref", "--create-reflog", GONE, &lost]);
            let theirs = made(&d, "refs/heads/theirs", "their own"); g(&d, &["tag", "same", &lost]); g(&d, &["tag", "-a", "-m", "t", "v1"]); g(&d, &["update-ref", &r(5), &whole]);
            // Git 2.56+ validates new OIDs in pack-refs and aborts before writing packed-refs when an object is already empty, so pack while whole, then empty the loose objects.
            g(&d, &["pack-refs", "--all", "--prune"]);
            for c in [&lost, &theirs] { cut(&object(&d, c), b"") }
            assert!(!sh(&d, &["gc", "-q"]).0); let file = gd.join("packed-refs"); let read = || std::fs::read_to_string(&file).unwrap();
            let was = read(); assert_eq!(was.matches(&lost).count(), 6, "gc packed them, or this proves nothing: {was}"); assert!(was.contains("\n^") && was.contains(&theirs));
            // a whole loose ref over a lost packed one, and a broken loose one over a whole packed one
            g(&d, &["update-ref", &r(4), &whole]); cut(&gd.join(r(5)), b"");
            if held {
                std::fs::write(gd.join("packed-refs.lock"), "").unwrap(); let m = run(&d).await; assert_eq!((m.refs, m.objects, m.back), (vec![r(5), LOG.to_string()], 2, 1));
                assert_eq!(read(), was); assert!(!all(&gd.join(ASIDE)).keys().any(|p| p.ends_with(r(2)) || p.ends_with(GONE))); std::fs::remove_file(gd.join("packed-refs.lock")).unwrap();
                let m = run(&d).await; assert_eq!((m.refs, m.objects, m.back), (vec![GONE.to_string(), r(2), r(3)], 0, 0));
            } else { let m = run(&d).await; assert_eq!((m.refs, m.objects, m.back), (vec![r(5), GONE.to_string(), LOG.to_string(), r(2), r(3)], 2, 1)) }
            let gone = [r(2), r(3), GONE.to_string()]; let want: Vec<&str> = was.lines().filter(|l| !gone.iter().any(|n| l.ends_with(&format!(" {n}")))).collect();
            assert_eq!(read().lines().collect::<Vec<_>>(), want); for x in &gone { assert!(!sh(&d, &["rev-parse", "-q", "--verify", x]).0) }
            for x in [&r(1), &r(4), &r(5), LOG] { assert_eq!(g(&d, &["rev-parse", x]), whole, "{x}") } for (x, id) in [("refs/heads/theirs", &theirs), ("refs/tags/same", &lost)] { assert_eq!(&g(&d, &["rev-parse", x]), id) }
            let kept = all(&gd.join(ASIDE)); for x in &gone { assert!(kept.iter().any(|(p, b)| p.ends_with(Path::new("packed").join(x)) && *b == format!("{lost}\n").as_bytes()), "{x}") }
            assert!(kept.keys().any(|p| p.ends_with(Path::new("logs").join(GONE)))); assert_eq!(run(&d).await, Mended::default());
            // without the person's two, all is well again
            g(&d, &["update-ref", "-d", "refs/heads/theirs"]); g(&d, &["update-ref", "-d", "refs/tags/same"]); g(&d, &["fetch", "-q"]); g(&d, &["gc", "-q"]);
            assert!(!one(&top, &r(1)).await);
        }
    }
    #[tokio::test] async fn a_log_newer_than_the_packed_value_is_gone_back_to() {
        let (_t, d, _) = repo("mend-log"); const L: &str = "refs/backplane/design/main"; let ids: Vec<String> = ["d0", "d1", "d2"].iter().enumerate().map(|(n, x)| {
            let c = made(&d, "refs/heads/tmp", x); g(&d, &["update-ref", "--create-reflog", L, &c]); if n == 0 { g(&d, &["pack-refs", "--all"]); } c }).collect();
        cut(&object(&d, &ids[2]), b""); cut(&d.join(".git").join(L), b""); g(&d, &["update-ref", "refs/heads/tmp", "HEAD"]);
        let m = run(&d).await; assert_eq!((m.refs.len(), m.back), (1, 1)); assert_eq!(g(&d, &["rev-parse", L]), ids[1]);
    }
    #[tokio::test] async fn a_ref_whose_commit_is_in_a_pack_too_stays() {
        let (_t, d, _) = repo("mend-packed"); let c = made(&d, R, "s2"); g(&d, &["repack", "-aq"]); cut(&object(&d, &c), b"");
        let m = run(&d).await; assert_eq!((m.refs.len(), m.objects), (0, 1)); assert_eq!(g(&d, &["cat-file", "-t", R]), "commit"); g(&d, &["fetch", "-q"]);
    }
    #[tokio::test] async fn a_whole_repository_starts_no_git() {
        let (_t, d, top) = repo("mend-whole"); for n in 0..5 { made(&d, &format!("refs/backplane/snapshots/dGg/{n}"), &n.to_string()); }
        let n = git::started(&top); assert_eq!(run(&d).await, Mended::default()); assert_eq!(git::started(&top), n); assert!(!d.join(".git").join(ASIDE).exists());
    }
    /// By hand: BP_MEND_DIR=<repository> prints how long the look takes there. It must have nothing broken.
    #[tokio::test] #[ignore] async fn how_long_the_look_takes() {
        let d = PathBuf::from(std::env::var("BP_MEND_DIR").unwrap()); for _ in 0..5 { let t = std::time::Instant::now(); let m = run(&d).await; println!("look: {:?} {m:?}", t.elapsed()); }
    }
}
