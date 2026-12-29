//! What the person approves is what leaves this computer. The files of an order are the project's own: an agent, KiCad or the person can write
//! them while the question is open. So the hub notes the hash of every file it would send when it asks (`sums`), and on Send it copies them
//! into a private folder of its own and holds the copies against those hashes (`take`). The last checks and the upload read the copies, and
//! nothing reads the order's folder in the project again.
use super::order::{linked, safe};
use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::{self, Read}, path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering}, LazyLock}};

/// A file's path in the order's folder, and its sha256.
pub type Sums = BTreeMap<String, String>;
/// Left free on the disk beside the copies.
const ROOM: u64 = 64 << 20;

/// The first five, and how many more there are.
fn five(v: &[String]) -> String { if v.len() > 5 { format!("{} and {} more", v[..5].join("; "), v.len() - 5) } else { v.join("; ") } }
/// A plain file of the order, opened without following a link and without waiting on a pipe.
fn open(p: &Path) -> io::Result<std::fs::File> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags(crate::plat::fs::O_NOFOLLOW | crate::plat::fs::O_NONBLOCK).open(p)?;
    if f.metadata()?.is_file() { Ok(f) } else { Err(io::Error::other("it is not a plain file")) }
}
fn sum(p: &Path) -> io::Result<String> {
    let (mut f, mut h, mut b) = (open(p)?, Sha256::new(), vec![0; 1 << 16]);
    loop { match f.read(&mut b)? { 0 => return Ok(hex::encode(h.finalize())), n => h.update(&b[..n]) } }
}
/// Why nothing may be sent: the line the person reads (a message of i18n/*.msg, `order.note.*`), and what the agent is told.
#[derive(Debug)]
pub struct No { pub line: String, pub told: String }
/// A file that is not the approved one, and why; or one that cannot be read.
enum Bad { Other(String), Unread(String) }
/// Why the file at `p` in the order's folder is not one to send now; None: a plain file with no link on the way.
fn not_plain(abs: &Path, p: &str) -> Option<Bad> {
    use Bad::{Other, Unread};
    let mut at = abs.to_path_buf(); let mut dir = false;
    for c in p.split('/').filter(|c| !c.is_empty() && *c != ".") {
        at.push(c);
        match std::fs::symlink_metadata(&at) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(Other(format!("{p} is gone"))),
            Err(e) => return Some(Unread(format!("{p} could not be read ({e})"))),
            Ok(m) if m.file_type().is_symlink() => return Some(Other(format!("{p} is a link now"))),
            Ok(m) => dir = !m.is_file(),
        }
    }
    dir.then(|| Other(format!("{p} is no plain file")))
}

/// The hash of every file the question lists, made by the hub from the files themselves. A sha256 the manifest gives has to be that one; where it
/// gives none, the hub's own counts. Err: what the agent is told, and nobody is asked.
pub fn sums(abs: &Path, m: &Value, files: &[String]) -> Result<Sums, String> {
    let (mut out, mut bad, mut unread) = (Sums::new(), vec![], vec![]);
    for p in files {
        match sum(&abs.join(p)) {
            Err(e) => unread.push(format!("{p} ({e})")),
            Ok(s) => {
                let said = match &m["files"][p] { Value::Null => String::new(), Value::String(t) => t.trim().to_ascii_lowercase(), v => v.to_string() };
                if !said.is_empty() && said != s { bad.push(p.clone()) }
                out.insert(p.clone(), s);
            }
        }
    }
    if !unread.is_empty() { return Err(format!("these files could not be read, so nobody was asked and nothing was sent: {}", five(&unread))) }
    if !bad.is_empty() { return Err(format!("the sha256 in manifest.json is not that of the file for: {}. Nobody was asked and nothing was sent. If the files are the right ones, write their sha256 into manifest.json again and call order_quote with the same folder", five(&bad))) }
    Ok(out)
}

/// The private copies of an order being sent; the folder goes with it, however the sending ends.
pub struct Taken { pub dir: PathBuf }
impl Drop for Taken { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); } }

fn place(home: &Path) -> PathBuf { home.join("cache").join("order-send") }
/// This run of the hub, in the names of its folders: a process id comes again after a restart.
static RUN: LazyLock<String> = LazyLock::new(|| format!("{:x}-{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()), std::process::id()));
/// At the hub's start: the copies an earlier run left (it was ended while it sent) are removed.
pub fn clear(home: &Path) {
    for e in std::fs::read_dir(place(home)).into_iter().flatten().flatten() {
        if !e.file_name().to_string_lossy().starts_with(RUN.as_str()) { let _ = std::fs::remove_dir_all(e.path()); }
    }
}
fn folder(home: &Path) -> io::Result<Taken> {
    static N: AtomicU64 = AtomicU64::new(0);
    let base = place(home); std::fs::DirBuilder::new().mode(0o700).recursive(true).create(&base)?;
    let dir = base.join(format!("{}-{}", *RUN, N.fetch_add(1, Ordering::Relaxed)));
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?; Ok(Taken { dir })
}
/// Copies one file and holds the copy against `want`. Ok(Some): it is not the approved one; Err: the copy could not be made.
fn copy(abs: &Path, to: &Path, p: &str, want: &str) -> Result<Option<Bad>, String> {
    if let Some(why) = not_plain(abs, p) { return Ok(Some(why)) }
    let mut from = match open(&abs.join(p)) { Ok(f) => f, Err(e) => return Ok(Some(Bad::Unread(format!("{p} could not be read ({e})")))) };
    let made = || -> io::Result<String> {
        let at = to.join(p); if let Some(d) = at.parent() { std::fs::DirBuilder::new().mode(0o700).recursive(true).create(d)?; }
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&at)?;
        // (one byte more than it has now: a file that grows without end is a changed file, not a full disk)
        let most = from.metadata()?.len().saturating_add(1); io::copy(&mut Read::by_ref(&mut from).take(most), &mut out)?;
        drop(out); sum(&at)
    }();
    match made { Ok(s) if s == want => Ok(None), Ok(_) => Ok(Some(Bad::Other(format!("{p} has changed")))), Err(e) => Err(format!("the private copy of {p} could not be made ({e})")) }
}
/// The line for files that could not be read or copied.
fn uncopied(why: &str) -> String { format!("Not sent: a file could not be copied for sending: {why}.") }
/// The line for files that are not the approved ones.
fn changed(dir: &str, names: &[&str]) -> String {
    let shown = names[..names.len().min(5)].join(", ");
    if names.len() > 5 { format!("Not sent: in {dir} these files are no longer as you approved them: {shown} and {} more.", names.len() - 5) } else { format!("Not sent: in {dir} these files are no longer as you approved them: {shown}.") }
}
/// Copies the approved files into a private folder and holds the copies against what the person was asked about: `manifest` is the hash of
/// manifest.json, `sums` that of each file. Err: why nothing may be sent. `free`: the free bytes on the disk of a folder, where the system says it.
pub fn take(home: &Path, cwd: &Path, dir: &str, manifest: &str, sums: &Sums, free: &dyn Fn(&Path) -> Option<u64>) -> Result<Taken, No> {
    let no = |why: String| No { line: uncopied(&why), told: why };
    if !safe(dir) || sums.is_empty() || !sums.keys().all(|p| safe(p)) { return Err(no("the list of files is not one that may be sent".into())) }
    let abs = cwd.join(dir); let all = || std::iter::once(("manifest.json", manifest)).chain(sums.iter().map(|(p, s)| (p.as_str(), s.as_str())).filter(|(p, _)| *p != "manifest.json"));
    let need: u64 = all().filter_map(|(p, _)| std::fs::symlink_metadata(abs.join(p)).ok()).map(|m| m.len()).sum();
    if let Some(has) = free(home).filter(|has| *has < need.saturating_add(ROOM)) {
        let why = format!("there is not enough space on the disk for a private copy of the files ({} MB needed, {} MB free)", need.saturating_add(ROOM).div_ceil(1 << 20), has >> 20);
        return Err(No { line: format!("Not sent: {why}."), told: why })
    }
    let to = folder(home).map_err(|e| no(format!("the private folder for the files could not be made ({e})")))?;
    let (mut other, mut whys, mut unread) = (vec![], vec![], vec![]);
    for (p, want) in all() { match copy(&abs, &to.dir, p, want).map_err(no)? { Some(Bad::Other(w)) => { other.push(p); whys.push(w) } Some(Bad::Unread(w)) => unread.push(w), None => {} } }
    if !other.is_empty() { whys.extend(unread); return Err(No { line: changed(dir, &other), told: format!("the files in {dir} are not the ones the person was asked about: {}", five(&whys)) }) }
    if !unread.is_empty() { return Err(no(five(&unread))) }
    if linked(cwd, dir) { return Err(no(format!("{dir} is or holds a link now"))) }
    Ok(to)
}

#[cfg(test)]
#[path = "order_files_tests.rs"]
mod tests;
