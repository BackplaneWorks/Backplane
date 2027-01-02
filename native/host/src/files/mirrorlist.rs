//! The list of a design folder's files that its mirror on another machine compares with (remote KiCad, remote SolidCraft).
//!
//! The owner's answer holds a limited number of files. When the folder has more, the list is cut, and says so (`cut`, `found`): a file that is not in a cut
//! list is not a file that is gone. The mirror asks for each file it holds that the list leaves out by name (`names`), and only what the owner says of that
//! file counts. An owner of before says nothing: a list of exactly the limit is taken as cut, a file nobody edited here is left as it is, and for the others
//! the file itself is asked for. This side's own list is never cut: it is not sent anywhere.
//! What the owner cannot read is not gone either: its list is cut then too, and asked by name it says `unsure`. And a list with no file at all removes
//! nothing: a drive that is not there looks like an emptied project.
use crate::{hub::Hub, net::farblob};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::Metadata,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub rel: String,
    pub sha256: String,
    pub bytes: u64,
    pub mtime: u64,
}

/// One editor's mirror: its name in the requests, the most files one answer lists, the largest file, the largest one that
/// is fetched in one answer, which files it keeps and how one is hashed.
pub struct Kind { pub name: &'static str, pub max: usize, pub max_file: u64, pub whole: u64, pub takes: fn(&str) -> bool, pub hash: fn(&Path, &Metadata) -> Option<String> }

/// Which files a cut list keeps: the design documents first, then libraries and models, then outputs and the rest.
pub fn rank(rel: &str) -> u8 {
    const DOCS: &[&str] = &[".kicad_pcb", ".kicad_sch", ".kicad_pro", ".kicad_prl", ".kicad_dru", ".kicad_wks", ".kicad_mbsch", ".kicad_mbasm", ".sc", ".solidcraft", ".prjpcb", ".pcbdoc", ".schdoc", ".outjob", ".prjpcbstructure", ".fab.json", ".backplane.json"];
    const MODELS: &[&str] = &[".kicad_sym", ".kicad_mod", ".schlib", ".pcblib", ".intlib", ".step", ".stp", ".stpx", ".stpz", ".stepz", ".step.gz", ".stp.gz", ".osd", ".iges", ".igs", ".stl", ".3mf", ".obj", ".glb"];
    let low = rel.to_ascii_lowercase(); let (dirs, name) = low.rsplit_once('/').unwrap_or(("", &low));
    if DOCS.iter().any(|x| name.ends_with(x)) || matches!(name, "fp-lib-table" | "sym-lib-table" | "design-rules") { return 0 }
    if dirs.split('/').any(|d| d == "mfg") { return 2 }
    if MODELS.iter().any(|x| name.ends_with(x)) || dirs.split('/').any(|d| d.ends_with(".pretty") || d.ends_with(".3dshapes")) { 1 } else { 2 }
}

fn skipped(folder: &str) -> bool { matches!(folder, ".git" | "target" | "node_modules" | "copies") || folder.ends_with("-backups") }

/// Whether an error leaves open what is there: anything but "it is not there".
fn unread(e: &std::io::Error) -> bool { !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) }
/// What was read; else `whole` is no longer true, unless it is just not there.
fn known<T>(r: std::io::Result<T>, whole: &mut bool) -> Option<T> { r.map_err(|e| *whole &= !unread(&e)).ok() }

/// Every file of `root` the mirror keeps, by name, and whether every folder could be read. No file is opened, and the disk is asked about those files only, not about each file of the project.
pub fn walk(root: &Path, kind: &Kind) -> (Vec<(String, PathBuf, Metadata)>, bool) {
    let (mut out, mut whole) = (Vec::new(), true);
    let Ok(root) = crate::plat::fs::canonicalize(root) else { return (out, false) };
    let mut stack = vec![(root, String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Some(rd) = known(std::fs::read_dir(&dir), &mut whole) else { continue };
        #[cfg(test)] let rd = tests::breaks_off(&dir, rd);
        for ent in rd {
            // (a network drive that goes away in the middle of a folder says so here, not when the folder is opened)
            let Some(ent) = known(ent, &mut whole) else { continue };
            let name = ent.file_name().to_string_lossy().into_owned();
            if skipped(&name) { continue }
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let Some(what) = known(ent.file_type(), &mut whole) else { continue };
            if what.is_dir() {
                let path = ent.path();
                if !name.starts_with('.') && !crate::plat::tcc_protected_dir(&path) { stack.push((path, rel)) }
            } else if what.is_file() && (kind.takes)(&rel) {
                let path = ent.path();
                if let Some(meta) = known(std::fs::symlink_metadata(&path), &mut whole) { if meta.is_file() {
                    if meta.len() > kind.max_file { whole = false } else { out.push((rel, path, meta)) }
                } }
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    (out, whole)
}

/// The one file `rel`, if `walk` would find it: not under a folder it skips, nor behind a link. Err: it cannot be told.
pub fn found(root: &Path, kind: &Kind, rel: &str) -> Result<Option<(String, PathBuf, Metadata)>, ()> {
    if !(kind.takes)(rel) { return Ok(None) }
    let (mut path, mut dirs) = (root.to_path_buf(), rel.split('/').peekable());
    while let Some(part) = dirs.next() {
        path.push(part); if skipped(part) { return Ok(None) }
        let meta = match std::fs::symlink_metadata(&path) { Ok(m) => m, Err(e) if unread(&e) => return Err(()), Err(_) => return Ok(None) };
        if dirs.peek().is_none() {
            if meta.is_file() && meta.len() > kind.max_file { return Err(()) }
            return Ok(meta.is_file().then(|| (rel.to_string(), path, meta)))
        }
        if part.starts_with('.') || !meta.is_dir() { return Ok(None) }
    }
    Ok(None)
}

/// The files with their hashes, and the names of those that are there and cannot be read.
fn hashed(files: Vec<(String, PathBuf, Metadata)>, kind: &Kind) -> (Vec<Entry>, Vec<String>) {
    let mut unsure = Vec::new();
    let list = files.into_iter().filter_map(|(rel, path, meta)| {
        let Some(sha256) = (kind.hash)(&path, &meta) else { if std::fs::symlink_metadata(&path).map_or_else(|e| unread(&e), |_| true) { unsure.push(rel) } return None };
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        Some(Entry { rel, sha256, bytes: meta.len(), mtime })
    }).collect();
    (list, unsure)
}

/// All of `root`: what a mirror knows of itself.
pub fn all(root: &Path, kind: &Kind) -> Vec<Entry> { hashed(walk(root, kind).0, kind).0 }

/// How many files one list of `_root` holds: a test may set fewer, so that going over it does not take thousands of files.
fn most(_root: &Path, kind: &Kind) -> usize { #[cfg(test)] if let Some(n) = tests::fewer(_root) { return n } kind.max }
/// The files of `root` one list holds, how many there are, and whether every folder could be read.
pub fn listed(root: &Path, kind: &Kind) -> (Vec<(String, PathBuf, Metadata)>, usize, bool) {
    let (mut files, whole) = walk(root, kind); let (found, max) = (files.len(), most(root, kind));
    if found > max { files.sort_by_cached_key(|f| (rank(&f.0), f.0.clone())); files.truncate(max); files.sort_by(|a, b| a.0.cmp(&b.0)); }
    (files, found, whole)
}

/// The reply that carries `answer`. A folder that cannot be opened is an error, never an empty list: the mirror would remove everything.
pub fn reply(list: Result<Result<Value, String>, tokio::task::JoinError>) -> Value {
    match list.unwrap_or_else(|_| Err("the files of the project could not be listed".into())) { Ok(v) => json!({"t":"reply","ok":true,"result":v}), Err(e) => json!({"t":"reply","ok":false,"error":e}) }
}
/// The owner's answer to `<kind>.manifest`: the files, or with `names` those of them that are there.
pub fn answer(root: &Path, kind: &Kind, p: &Value) -> Result<Value, String> {
    #[cfg(test)] if let Some(v) = tests::as_before(root, kind) { return Ok(v) }
    std::fs::read_dir(root).map_err(|e| format!("the project's folder cannot be opened on that machine: {e}"))?;
    if let Some(names) = p["names"].as_array() {
        let (mut files, mut lost) = (vec![], vec![]);
        for rel in names.iter().filter_map(Value::as_str) { match found(root, kind, rel) { Ok(f) => files.extend(f), Err(()) => lost.push(rel.to_string()) } }
        let (files, unsure) = hashed(files, kind); lost.extend(unsure);
        return Ok(json!({"root": root.to_string_lossy(), "files": files, "unsure": lost}))
    }
    let (files, found, whole) = listed(root, kind); let (files, unsure) = hashed(files, kind);
    Ok(json!({"root": root.to_string_lossy(), "files": files, "cut": found > most(root, kind) || !whole || !unsure.is_empty(), "found": found}))
}

/// A mirror that does not have every file: how many are here, and of how many (0: the owner did not say); or `empty`: the owner's folder has none at all.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Short { pub here: usize, pub of: usize, #[serde(default)] pub empty: bool }
impl Short {
    /// For the answers of the tools and the log.
    pub fn say(&self) -> String {
        if self.empty { return format!("The folder of this project is empty on the other machine. The {} files here stay as they are.", self.here) }
        let n = if self.of > 0 { format!("Only {} of the {} files of this project are here.", self.here, self.of) } else { format!("Only the first {} files of this project are here; there may be more on the other machine.", self.here) };
        format!("{n} A file that is not here is not gone: it is on the other machine.")
    }
    pub fn tell(short: Option<Short>, answer: &mut Value) {
        let Some(s) = short else { return };
        if s.empty { answer["empty"] = json!(true); answer["here"] = json!(s.here); answer["note"] = json!(s.say()); return }
        answer["cut"] = json!(true); answer["here"] = json!(s.here); answer["found"] = if s.of > 0 { json!(s.of) } else { Value::Null }; answer["note"] = json!(s.say());
    }
}
static SHORT: LazyLock<Mutex<HashMap<PathBuf, Option<Short>>>> = LazyLock::new(Default::default);
/// What the last pull into `dir` left out; `read` looks in the mirror's record, once after a start.
pub fn short_of(dir: &Path, read: impl FnOnce() -> Option<Short>) -> Option<Short> {
    if let Some(s) = SHORT.lock().unwrap().get(dir) { return *s }
    let s = read(); SHORT.lock().unwrap().insert(dir.to_path_buf(), s); s
}

/// What the owner has, as far as this mirror needs to know.
#[derive(Default)]
pub struct Owner {
    pub files: BTreeMap<String, Entry>,
    /// Files of the mirror the owner's list says nothing about: nothing is concluded, and nothing done to them or their record.
    pub unsure: BTreeSet<String>,
    cut: bool,
    empty: bool,
    /// (None: an owner of before does not say)
    found: Option<usize>,
}
impl Owner {
    /// What is left out once the pull is done, `here` files being in the record; and, when that is new, it is kept and said in the log.
    pub fn short(&self, dir: &Path, here: usize, before: Option<Short>) -> Option<Short> {
        let s = (self.empty || self.cut && self.found.is_none_or(|n| here < n)).then_some(Short { here, of: self.found.unwrap_or(0), empty: self.empty });
        SHORT.lock().unwrap().insert(dir.to_path_buf(), s);
        if let Some(s) = s.filter(|s| before != Some(*s)) { eprintln!("mirror: {}", s.say()) }
        s
    }
}

/// The most bytes of names in one question (a request holds 256 KB).
const NAMES: usize = 100 << 10;

/// The owner's list `first`, completed: when it is cut, the owner is asked for what it says of each file in the mirror that it leaves out. `asked` are the
/// files in conflict and, with `discard`, all of them: there the owner's word is needed even of a file made here.
pub async fn complete(hub: &Arc<Hub>, link: &str, project: &str, kind: &Kind, first: &Value, bases: &BTreeMap<String, String>, local: &BTreeMap<String, String>, asked: &HashSet<String>, discard: bool) -> Result<Owner, String> {
    let read = |v: &Value| serde_json::from_value::<Vec<Entry>>(v["files"].clone()).map_err(|e| e.to_string());
    let list = read(first)?; let told = first["cut"].as_bool();
    let mut own = Owner { cut: told.unwrap_or(list.len() >= most(Path::new(first["root"].as_str().unwrap_or("")), kind)), found: first["found"].as_u64().map(|n| n as usize), ..Default::default() };
    own.files = list.into_iter().map(|e| (e.rel.clone(), e)).collect();
    if !own.cut {
        if own.files.is_empty() && !bases.is_empty() { own.empty = true; own.unsure = bases.keys().cloned().collect(); }
        return Ok(own)
    }
    let out: BTreeSet<&String> = bases.keys().chain(local.keys()).filter(|r| !own.files.contains_key(*r)).collect();
    if told.is_some() {
        let mut parts: Vec<(usize, Vec<&String>)> = vec![];
        for rel in out { match parts.last_mut() { Some((n, p)) if *n + rel.len() < NAMES => { *n += rel.len() + 8; p.push(rel) } _ => parts.push((rel.len(), vec![rel])) } }
        for (_, names) in parts {
            let v = farblob::ask(hub, link, &format!("{}.manifest", kind.name), &json!({"project": project, "names": names})).await?;
            own.files.extend(read(&v)?.into_iter().map(|e| (e.rel.clone(), e)));
            own.unsure.extend(v["unsure"].as_array().into_iter().flatten().filter_map(|r| r.as_str().map(String::from)));
        }
        return Ok(own)
    }
    let mut unsure = BTreeSet::new();
    for rel in out {
        let (base, here) = (bases.get(rel), local.get(rel));
        if base == here { unsure.insert(rel.clone()); }
        else if base.is_some() || discard || asked.contains(rel) { if let Some(e) = one(hub, link, project, kind, rel).await? { own.files.insert(rel.clone(), e); } }
        // a file made here goes to the owner without a base, and the owner refuses it if it has one of that name
    }
    own.unsure = unsure;
    Ok(own)
}

/// One file as an owner of before has it, from its pieces; None: it is not there.
async fn one(hub: &Arc<Hub>, link: &str, project: &str, kind: &Kind, rel: &str) -> Result<Option<Entry>, String> {
    let (mut at, mut h) = (0u64, Sha256::new());
    loop {
        let v = match farblob::ask(hub, link, &format!("{}.blob", kind.name), &json!({"project": project, "rel": rel, "at": at, "len": farblob::PIECE})).await {
            Ok(v) => v,
            Err(e) if at == 0 && (e == "file not found" || e == "file unavailable or too large") => return Ok(None),
            Err(e) => return Err(format!("The other machine did not say which version of {rel} it has: {e}")),
        };
        let part = base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
        h.update(&part); at += part.len() as u64;
        let size = v["size"].as_u64().unwrap_or(at);
        if at >= size { return Ok(Some(Entry { rel: rel.into(), sha256: hex::encode(h.finalize()), bytes: size, mtime: 0 })) }
        if part.is_empty() { return Err(format!("{rel} changed while it was read")) }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[test]
    fn too_large_to_transfer_is_not_a_deletion() {
        let root = crate::plat::tmp::dir("mirror-limit");
        let kind = Kind { max_file: 4, ..crate::files::kicad::remote::LIST };
        std::fs::write(root.join("a.kicad_pcb"), "12345").unwrap();
        std::fs::write(root.join("b.kicad_pcb"), "1234").unwrap();
        let first = answer(&root, &kind, &json!({})).unwrap();
        assert_eq!(first["cut"], true);
        assert_eq!(first["files"][0]["rel"], "b.kicad_pcb");
        let names = answer(&root, &kind, &json!({"names":["a.kicad_pcb","gone.kicad_pcb"]})).unwrap();
        assert_eq!(names["unsure"], json!(["a.kicad_pcb"]));
    }
    /// The folders with a limit of their own (`most`).
    static FEWER: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(Vec::new());
    pub fn fewer(root: &Path) -> Option<usize> { let real = crate::plat::fs::canonicalize(root).ok(); FEWER.lock().unwrap().iter().find(|(r, _)| r == root || Some(r) == real.as_ref()).map(|(_, n)| *n) }
    /// Project folders whose hub answers as one of before: the last named folders first, cut without a word, and it does not know `names`.
    static BEFORE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    pub fn is_before(root: &Path) -> bool {
        let real = crate::plat::fs::canonicalize(root).ok(); // (a Mac's temp folder is behind a link)
        BEFORE.lock().unwrap().iter().any(|r| r == root || Some(r) == real.as_ref())
    }
    pub fn before(own: &Path) { BEFORE.lock().unwrap().extend([own.to_path_buf(), PathBuf::from(own.to_string_lossy().trim_start_matches(r"\\?\"))]) }
    pub fn as_before(root: &Path, kind: &Kind) -> Option<Value> {
        if !is_before(root) { return None }
        let mut files = walk(root, kind).0;
        // in a folder its own files come first, then its folders, the last named first
        let key = |rel: &str| { let mut p: Vec<&str> = rel.split('/').collect(); let name = p.pop().unwrap().to_string(); (p.iter().map(|d| d.bytes().map(|b| 255 - b).chain([255]).collect::<Vec<u8>>()).collect::<Vec<_>>(), name) };
        files.sort_by_cached_key(|f| key(&f.0)); files.truncate(most(root, kind)); files.sort_by(|a, b| a.0.cmp(&b.0));
        Some(json!({"root": root.to_string_lossy(), "files": hashed(files, kind).0}))
    }
    /// Folders whose listing ends with an error after one name.
    static BREAKS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    pub fn breaks_off(dir: &Path, rd: std::fs::ReadDir) -> Box<dyn Iterator<Item = std::io::Result<std::fs::DirEntry>>> {
        if BREAKS.lock().unwrap().iter().any(|b| b == dir) { Box::new(rd.take(1).chain([Err(std::io::Error::other("the drive went away"))])) } else { Box::new(rd) }
    }
    fn put(root: &Path, rel: &str, text: &str) { let p = root.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, text).unwrap() }
    pub fn tree(root: &Path, kind: &Kind) -> BTreeMap<String, String> { all(root, kind).into_iter().map(|e| (e.rel, e.sha256)).collect() }
    /// Exactly `n` files in `root`, by adding or removing `lib/f…`, and the owner's hash of the files.
    pub fn fill(root: &Path, kind: &Kind, ext: &str, n: usize) {
        let have = walk(root, kind).0; let mut lib: Vec<_> = have.iter().filter(|f| f.0.starts_with("lib/f")).map(|f| f.0.clone()).collect();
        for _ in n..have.len() { std::fs::remove_file(root.join(lib.pop().unwrap())).unwrap() }
        let next = lib.last().map_or(0, |l| l[5..10].parse::<usize>().unwrap() + 1);
        for i in 0..n.saturating_sub(have.len()) { put(root, &format!("lib/f{:05}.{ext}", next + i), &format!("part {i}")) }
        assert_eq!(walk(root, kind).0.len(), n);
    }
    fn conflicts(v: &Value) -> Vec<&str> { v["conflicts"].as_array().unwrap().iter().map(|c| c["rel"].as_str().unwrap()).collect() }

    /// What the two editors' lists hold: the test below runs with fewer.
    #[test] fn the_lists_hold_what_they_held() { assert_eq!((crate::files::kicad::remote::LIST.max, crate::solidcraft::remote::LIST.max), (2048, 1024)) }
    /// What one list holds in the test below.
    pub const LIMIT: usize = 200;
    /// A project around and over the limit, for both editors, with an owner of now and one of before. `pull(true)` is "take the owner's version", `push(label)`
    /// sends, with a label as a copy. Whatever a cut list leaves out is neither removed nor forgotten, and an edit of it reaches the owner or stays a conflict.
    pub async fn more_files_than_a_list_holds<P, S>(own: &Path, here: &Path, kind: &Kind, doc: &str, part: &str, old: bool, pull: impl Fn(bool) -> P, push: impl Fn(&'static str) -> S)
    where P: std::future::Future<Output = Result<Value, String>>, S: std::future::Future<Output = Result<Value, String>> {
        let own = &crate::plat::fs::canonicalize(own).unwrap(); let max = LIMIT; FEWER.lock().unwrap().push((own.clone(), max)); let read = |root: &Path, rel: &str| std::fs::read_to_string(root.join(rel)).ok();
        if old { before(own) }
        let docs: Vec<String> = ["a", "b", "c", "d"].iter().map(|n| format!("boards/{n}.{doc}")).collect();
        for d in &docs { put(own, d, "document") }

        // exactly the limit: all of it is here, and nothing is said but by an owner that cannot say
        fill(own, kind, part, max); let v = pull(false).await.unwrap();
        assert_eq!((tree(here, kind), v["cut"].clone(), v["found"].clone()), (tree(own, kind), if old { json!(true) } else { Value::Null }, Value::Null), "{:?}", v["note"]);
        // one more, named before the others: none of those here is taken away
        put(own, &format!("lib/0.{part}"), "new"); let before = tree(here, kind); let v = pull(false).await.unwrap();
        assert!(before.iter().all(|(rel, sha)| tree(here, kind).get(rel) == Some(sha)), "{:?}", v["removed"]);
        if !old { assert_eq!((tree(here, kind), v["cut"].is_null()), (tree(own, kind), true), "all of one more than a list holds") }

        // more over the limit: the files the list leaves out, of those here
        for i in 1..9 { put(own, &format!("lib/0{i}.{part}"), "new") }
        let v = pull(false).await.unwrap(); let listed: HashSet<String> = answer(own, kind, &json!({})).unwrap()["files"].as_array().unwrap().iter().map(|f| f["rel"].as_str().unwrap().to_string()).collect();
        assert_eq!(listed.len(), max); let out: Vec<String> = tree(here, kind).into_keys().filter(|r| !listed.contains(r)).collect();
        assert!(out.len() >= 4, "{out:?}"); if old { assert!(docs.iter().all(|d| out.contains(d)), "{out:?}") } else { assert!(docs.iter().all(|d| listed.contains(d)), "documents first") }
        assert!(docs.iter().all(|d| here.join(d).is_file()), "{v}"); assert!(conflicts(&v).is_empty(), "{v}");
        let (a, b, c, d) = (&out[0], &out[1], &out[2], &out[3]);

        // an edit of one: it waits, is sent, and is the owner's then
        put(here, a, "mine"); let v = pull(false).await.unwrap(); assert_eq!((read(here, a).as_deref(), conflicts(&v).len()), (Some("mine"), 0), "{v}");
        let was = tree(own, kind); let v = push("").await.unwrap(); assert_eq!((v["pushed"].as_u64(), read(own, a).as_deref()), (Some(1), Some("mine")), "{v}");
        assert_eq!(tree(own, kind).iter().filter(|(rel, sha)| was.get(*rel) != Some(sha)).count(), 1, "only that file");

        // both changed one: a conflict, and still one at every later pull; the owner's stays; a copy arrives; and "take the owner's version" does
        put(here, b, "mine"); put(own, b, "theirs");
        for i in 0..3 { let v = pull(false).await.unwrap(); assert_eq!((conflicts(&v), read(here, b).as_deref()), (vec![b.as_str()], Some("mine")), "pull {i}: {v}"); }
        let _ = push("").await; assert_eq!(read(own, b).as_deref(), Some("theirs"));
        push("kept").await.unwrap(); assert_eq!(read(own, &format!("copies/kept/{b}")).as_deref(), Some("mine"));
        let v = pull(false).await.unwrap(); assert_eq!(conflicts(&v), [b.as_str()], "{v}");
        let v = pull(true).await.unwrap(); assert_eq!((read(here, b).as_deref(), conflicts(&v).len()), (Some("theirs"), 0), "{v}");
        for (rel, sha) in tree(here, kind) { assert_eq!(tree_one(own, kind, &rel), Some(sha), "{rel}: as the owner has it") }

        // removed at the owner: gone here when the owner can say so, and never one with an edit
        std::fs::remove_file(own.join(c)).unwrap(); std::fs::remove_file(own.join(d)).unwrap(); put(here, d, "mine");
        let v = pull(false).await.unwrap(); assert_eq!((here.join(c).exists(), read(here, d).as_deref(), conflicts(&v)), (old, Some("mine"), vec![d.as_str()]), "{v}");
        let v = pull(true).await.unwrap(); assert_eq!((here.join(d).exists(), conflicts(&v).len()), (false, 0), "{v}");

        // files made here, over the limit: every one is sent
        fill(own, kind, part, max + 9); pull(false).await.unwrap();
        for i in 0..3 { put(here, &format!("0new/{i}.{part}"), &format!("made here {i}")) } put(here, &docs[3], "mine too");
        let v = push("").await.unwrap(); assert_eq!(v["pushed"], 4, "{v}"); assert_eq!((read(own, &docs[3]).as_deref(), read(own, &format!("0new/2.{part}")).as_deref()), (Some("mine too"), Some("made here 2")));

        // the owner cannot open its folder: an error, and the mirror stays as it is (an owner of before answered with an empty list)
        #[cfg(unix)] if !old {
            use std::os::unix::fs::PermissionsExt; let mode = |m| std::fs::set_permissions(own, std::fs::Permissions::from_mode(m)).unwrap(); let before = tree(here, kind);
            mode(0o000); let shut = std::fs::read_dir(own).is_err(); let r = pull(false).await; mode(0o755);
            if shut { assert!(r.unwrap_err().contains("cannot be opened")); assert_eq!(tree(here, kind), before) }
        }

        // under the limit again: the same files on both sides, and nothing more to say
        fill(own, kind, part, max - 3); let v = pull(false).await.unwrap();
        assert_eq!((tree(here, kind), v["cut"].is_null(), conflicts(&v).len()), (tree(own, kind), true, 0), "{v}");

        // a folder, and a file, the owner cannot read: neither is gone, and an edit there stays a conflict
        #[cfg(unix)] if !old {
            use std::os::unix::fs::PermissionsExt; let mode = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
            let e = format!("lib/f00000.{part}"); if !own.join(&e).is_file() { put(own, &e, "part"); pull(false).await.unwrap(); }
            put(own, &e, "theirs"); put(here, &e, "mine"); let v = pull(false).await.unwrap(); assert_eq!(conflicts(&v), [e.as_str()]); let before = tree(here, kind);
            for (what, m, back) in [(own.join("lib"), 0o000, 0o755), (own.join("lib"), 0o600, 0o755), (own.join(&docs[0]), 0o000, 0o644)] {
                mode(&what, m); let shut = std::fs::read(if what.is_dir() { own.join(&e) } else { what.clone() }).is_err(); let v = pull(false).await; mode(&what, back);
                if shut { let v = v.unwrap(); assert_eq!((tree(here, kind) == before, v["cut"].is_null(), conflicts(&v)), (true, true, vec![e.as_str()]), "{} {m:o}: {v}", what.display()) }
            }
            // the folder opens, and reading it breaks off after the first name
            BREAKS.lock().unwrap().push(own.join("lib")); let v = pull(false).await; BREAKS.lock().unwrap().retain(|b| *b != own.join("lib")); let v = v.unwrap();
            assert_eq!((tree(here, kind) == before, v["cut"].is_null(), conflicts(&v)), (true, true, vec![e.as_str()]), "{v}");
            pull(true).await.unwrap(); assert_eq!(read(here, &e).as_deref(), Some("theirs"));
        }

        // the owner's folder has no file at all (a drive that is not there): nothing is removed, also not by "take the owner's version", and it is said
        let away = crate::plat::tmp::dir("mirrorlist-away"); let before = tree(here, kind); let to = |a: &Path, b: &Path| for e in std::fs::read_dir(a).unwrap().flatten() { std::fs::rename(e.path(), b.join(e.file_name())).unwrap() };
        to(own, &away);
        for discard in [false, true] {
            let v = pull(discard).await.unwrap(); assert_eq!((tree(here, kind) == before, v["empty"].clone(), v["here"].as_u64(), v["removed"].as_u64().unwrap_or(0)), (true, json!(true), Some(before.len() as u64), 0), "{:?}", v["note"]);
            assert!(v["note"].as_str().unwrap().contains("is empty on the other machine"), "{v}");
        }
        let e = before.keys().next().unwrap(); put(here, e, "drawn meanwhile"); let _ = push("").await; pull(false).await.unwrap(); assert_eq!(read(here, e).as_deref(), Some("drawn meanwhile"));
        for e in std::fs::read_dir(own).unwrap().flatten() { panic!("written into the empty folder: {:?}", e.path()) } to(&away, own);
        let v = pull(false).await.unwrap(); assert!(v["empty"].is_null() && conflicts(&v).is_empty(), "{v}"); push("").await.unwrap(); assert_eq!(tree(here, kind), tree(own, kind));

        // a first pull over the limit: the documents are here, and it is said how many of how many
        fill(own, kind, part, max + 52); for e in std::fs::read_dir(here).unwrap().flatten() { if e.path().is_dir() { std::fs::remove_dir_all(e.path()).unwrap() } else { std::fs::remove_file(e.path()).unwrap() } }
        let v = pull(false).await.unwrap(); assert_eq!((v["cut"].clone(), v["here"].as_u64()), (json!(true), Some(max as u64)), "{:?}", v["note"]);
        if !old { assert!(docs.iter().all(|d| here.join(d).is_file())); assert_eq!(v["found"].as_u64(), Some(max as u64 + 52)); assert!(v["note"].as_str().unwrap().starts_with(&format!("Only {max} of the {} files", max + 52)), "{v}") } else { assert!(v["found"].is_null()) }
        assert_eq!(short_of(here, || None).map(|s| s.here), Some(max));
        BEFORE.lock().unwrap().retain(|r| r != own); FEWER.lock().unwrap().retain(|(r, _)| r != own);
    }
    fn tree_one(root: &Path, kind: &Kind, rel: &str) -> Option<String> { let p = root.join(rel); (kind.hash)(&p, &std::fs::metadata(&p).ok()?) }

    #[test] fn a_file_asked_for_by_name_is_one_the_list_could_hold() {
        let d = crate::plat::tmp::dir("mirrorlist-names"); let kind = &crate::files::kicad::remote::LIST;
        for rel in ["a.kicad_pcb", "boards/b.kicad_sch", ".hid/c.kicad_sch", "copies/x/d.kicad_sch", "node_modules/e.kicad_sch", "x-backups/f.kicad_sch", "boards/notes.txt"] { put(&d, rel, "x") }
        #[cfg(unix)] { std::os::unix::fs::symlink(d.join("boards"), d.join("link")).unwrap(); std::os::unix::fs::symlink(d.join("a.kicad_pcb"), d.join("l.kicad_pcb")).unwrap(); }
        let names = ["a.kicad_pcb", "boards/b.kicad_sch", ".hid/c.kicad_sch", "copies/x/d.kicad_sch", "node_modules/e.kicad_sch", "x-backups/f.kicad_sch", "boards/notes.txt", "link/b.kicad_sch", "l.kicad_pcb", "../a.kicad_pcb", "gone.kicad_sch", "boards"];
        let rels = |v: Value| v["files"].as_array().unwrap().iter().map(|f| f["rel"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(rels(answer(&d, kind, &json!({"names": names})).unwrap()), ["a.kicad_pcb", "boards/b.kicad_sch"]);
        assert_eq!(rels(answer(&d, kind, &json!({})).unwrap()), ["a.kicad_pcb", "boards/b.kicad_sch"]);
    }

    #[test] fn documents_come_before_libraries_and_outputs_last() {
        for rel in ["a.kicad_pcb", "boards/x/a.kicad_sch", "a.kicad_pro", "a.kicad_dru", "fp-lib-table", "arm/arm.sc", "mfg/panel.kicad_pcb", ".backplane.json", "B.PcbDoc"] { assert_eq!(rank(rel), 0, "{rel}") }
        for rel in ["lib/a.pretty/R1.kicad_mod", "a.kicad_sym", "mech/case.step", "x.3dshapes/a.wrl", "a.stl"] { assert_eq!(rank(rel), 1, "{rel}") }
        for rel in ["mfg/a.gbr", "mfg/a.step", "mech/notes.pdf"] { assert_eq!(rank(rel), 2, "{rel}") }
    }
}
