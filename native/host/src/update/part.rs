//! The archive of an update while it is fetched: `builds/.part`, one for a builds folder, kept when a download stops so the next one goes on from it.
//!
//! It belongs to exactly one build (`for`: tag, version, commit, name, address, size and sum, all from the signed manifest); any other build throws it
//! away. The whole file's size and sum are checked after the last byte, as ever, and before anything is unpacked. A file put together from more than one
//! download that does not match is thrown away and fetched once from zero; one fetched in one go that does not match is an error.
//!
//! curl writes to a pipe and this program writes the file, so a download never goes on behind a hub that was killed, and two never write one file.
use super::{Found, Get};
use serde_json::json;
use std::{fs, io::{Read, Write}, path::{Path, PathBuf}, process::{Command, Stdio}, sync::{atomic::{AtomicBool, Ordering::SeqCst}, Mutex}, time::{Duration, Instant}};

/// Under this many bytes a second, over `SLOW_S` seconds, the line counts as dead.
const SLOW: u64 = 1000;
const SLOW_S: u64 = if cfg!(test) { 1 } else { 60 };
/// The longest one pass fetches. It loses nothing: the next one, soon after, looks at the feed, the channel and the settings again and goes on from there.
const LIMIT: Duration = Duration::from_secs(30 * 60);
/// How long after a pass that brought something the next one goes on.
pub const SOON: u64 = 300;
/// The error of a download nobody wants any more (`stop`).
pub const STOPPED: &str = "the download was stopped";
/// How often a download asks whether it is still wanted.
const ASK: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(1) };
/// A download that stopped after at least this much goes on in the same pass; one that brought less waits for the next check.
pub const GAIN: u64 = if cfg!(test) { 1 << 10 } else { 1 << 20 };
const PAUSE: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(2) };

fn dir_of(builds: &Path) -> PathBuf { builds.join("builds/.part") }
fn len(p: &Path) -> u64 { fs::metadata(p).map_or(0, |m| m.len()) }

/// The right to fetch and unpack in this builds folder, one program at a time (a killed one lets go of it).
pub struct Part { dir: PathBuf, lock: fs::File }
// Let go by name, not only by closing: a program another thread is just starting has a copy of the file for a moment, and with it the lock.
impl Drop for Part { fn drop(&mut self) { let _ = self.lock.unlock(); } }
impl Part {
    /// Err when another program has it: nobody waits for a download.
    pub fn take(builds: &Path) -> Result<Part, String> {
        let au = builds.join("app-update"); fs::create_dir_all(&au).map_err(|e| e.to_string())?;
        let l = fs::OpenOptions::new().create(true).truncate(false).write(true).open(au.join("part.lock")).map_err(|e| e.to_string())?;
        l.try_lock().map_err(|_| "this update is being fetched already".to_string())?;
        let p = Part { dir: dir_of(builds), lock: l };
        // what a killed program was unpacking (`.stage-<tag>-<pid>`). One that lives may be a version from before this lock, just about to rename it
        for e in fs::read_dir(builds.join("builds")).into_iter().flatten().flatten() {
            let n = e.file_name(); let n = n.to_string_lossy();
            if n.starts_with(".stage-") && n.rsplit('-').next().and_then(|p| p.parse().ok()).is_some_and(|p: u32| p != std::process::id() && !super::super::alive(p)) { let _ = fs::remove_dir_all(e.path()); }
        }
        Ok(p)
    }
    /// The archive of `f`, whole and with the manifest's size and sum, going on from what is there of it. An error keeps what was fetched so far, unless it is wrong.
    pub fn archive(&self, f: &Found, get: Get) -> Result<PathBuf, String> {
        let id = json!({"tag":f.tag,"version":f.version,"commit":f.commit,"name":f.asset.name,"url":f.url,"size":f.asset.size,"sha256":f.asset.sha256}).to_string();
        if fs::read_to_string(self.dir.join("for")).map_or(true, |x| x != id) {
            self.drop_files(); fs::create_dir_all(&self.dir).and_then(|_| fs::write(self.dir.join("for"), &id)).map_err(|e| e.to_string())?;
        }
        // the unpacker tells the kinds apart by this name, which comes from the verified manifest (rel::archive_name)
        let a = self.dir.join(if f.asset.name.ends_with(".zip") { "archive.zip" } else { "archive.tar.gz" });
        let joined = joined(&a);
        loop {
            if len(&a) > f.asset.size { let _ = fs::remove_file(&a); }
            if len(&a) < f.asset.size { get(&f.url, &a, f.asset.size)?; }
            let why = if len(&a) != f.asset.size { "the download is the wrong size" } else if super::sha256(&a)? != f.asset.sha256 { "the download's checksum does not match" } else { return Ok(a) };
            // `joined` goes with it, so this happens once: what is fetched next is wrong by itself, or was joined again by a line that broke again
            let again = joined.exists() && !self.dir.join("again").exists();
            fs::remove_file(&a).map_err(|e| e.to_string())?; let _ = fs::remove_file(&joined);
            if !again { self.drop_files(); return Err(why.into()) }
            fs::write(self.dir.join("again"), b"").map_err(|e| e.to_string())?;
        }
    }
    pub fn drop_files(&self) { let _ = fs::remove_dir_all(&self.dir); }
}
/// Marks an archive put together from more than one download.
fn joined(a: &Path) -> PathBuf { a.with_file_name("joined") }
/// How many bytes of an archive are here.
pub fn held(builds: &Path) -> u64 { ["archive.zip", "archive.tar.gz"].iter().map(|n| len(&dir_of(builds).join(n))).sum() }
/// There is no newer build, or updates are off: a part of one is of no use. Left alone while another program has it.
pub fn forget(builds: &Path) { if dir_of(builds).exists() { if let Ok(p) = Part::take(builds) { p.drop_files() } } }

/// Fetch the rest of `url` into `out` (`size` bytes in all), going on from what it holds. `curl` makes the program with these arguments; `free`: the bytes
/// free on that disk; `stop`: asked now and then, true ends it (`STOPPED`) and keeps what is there. A server that will not go on from there is asked once for the whole file.
pub fn fetch(curl: &dyn Fn(Vec<String>) -> Command, https: bool, agent: &str, url: &str, out: &Path, size: u64, free: &dyn Fn() -> Option<u64>, stop: &(dyn Fn() -> bool + Sync)) -> Result<(), String> {
    let end = Instant::now() + LIMIT; let head = out.with_file_name("head"); let mut whole = false;
    loop {
        if stop() { return Err(STOPPED.into()) }
        let have = len(out);
        // the archive and what it unpacks to (about 2.3 times as much): said before anything is fetched, not found out at the end every hour
        let need = size.saturating_sub(have) + size / 2 * 5;
        if let Some(f) = free().filter(|f| *f < need) { return Err(format!("not enough free space for the update: it needs about {} MB, and {} MB is free", need / 1_000_000 + 1, f / 1_000_000)) }
        let mut a = super::curl_args(https, size, agent);
        let more = [("--max-time", end.saturating_duration_since(Instant::now()).as_secs().max(1).to_string()), ("--connect-timeout", "60".into()), ("--speed-limit", SLOW.to_string()), ("--speed-time", SLOW_S.to_string())];
        for (k, v) in more { a.extend([k.to_string(), v]); } // (curl takes the last --max-time)
        if have > 0 { a.extend(["-C".into(), have.to_string()]); }
        let _ = fs::remove_file(&head);
        let mut c = curl(a); c.arg("-D").arg(&head).arg("--").arg(url).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let code = pump(c, out, have, size, stop)?;
        let (now, status) = (len(out), last_status(&fs::read_to_string(&head).unwrap_or_default())); let _ = fs::remove_file(&head);
        // 33, 36: the server or curl cannot go on from there; 416: there is nothing from there on (curl calls that done)
        if have > 0 && now == have && (matches!(code, 33 | 36) || status == 416) {
            if whole { return Err("the release's server sends no whole file".into()) }
            whole = true; fs::remove_file(out).map_err(|e| e.to_string())?; continue
        }
        if stop() { return Err(STOPPED.into()) }
        if code == 0 { return Ok(()) } // whether it is all of it, and right, is the caller's check
        if now >= have + GAIN && Instant::now() < end { std::thread::sleep(PAUSE); continue }
        return Err(if now == 0 { format!("could not reach the release feed (curl {code})") } else { format!("the download stopped at {} of {} MB and goes on from there at the next check (curl {code})", now / 1_000_000, size / 1_000_000) })
    }
}
/// The status of the last answer in curl's dumped headers (there is one for each redirect).
fn last_status(h: &str) -> u16 { h.lines().rev().find(|l| l.starts_with("HTTP/")).and_then(|l| l.split(' ').nth(1)?.parse().ok()).unwrap_or(0) }
/// Run `c` and append what it prints to `out`, never past `size`, until `stop`. curl's exit code.
fn pump(mut c: Command, out: &Path, have: u64, size: u64, stop: &(dyn Fn() -> bool + Sync)) -> Result<i32, String> {
    let mut f = fs::OpenOptions::new().create(true).append(true).open(out).map_err(|e| e.to_string())?;
    let mut child = c.spawn().map_err(|e| format!("curl: {e}"))?;
    let (mut o, mut b, mut at) = (child.stdout.take().ok_or("curl: no output")?, vec![0u8; 1 << 16], have);
    let (child, over) = (Mutex::new(child), AtomicBool::new(false));
    // (a read waits as long as the line is silent, so another thread asks)
    let r = std::thread::scope(|s| { let t = s.spawn(|| while !over.load(SeqCst) { if stop() { let _ = child.lock().unwrap().kill(); break } std::thread::park_timeout(ASK) }); let r = loop {
        let n = match o.read(&mut b) { Ok(0) => break Ok(()), Ok(n) => n, Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue, Err(e) => break Err(e.to_string()) };
        if at == have && have > 0 { if let Err(e) = fs::write(joined(out), b"") { break Err(e.to_string()) } }
        at += n as u64;
        if at > size { break Err("the download is larger than its manifest says".into()) }
        if let Err(e) = f.write_all(&b[..n]) { break Err(if e.kind() == std::io::ErrorKind::StorageFull { "the disk is full: free some space for the update".into() } else { e.to_string() }) }
    }; over.store(true, SeqCst); t.thread().unpark(); r });
    let mut child = child.into_inner().unwrap(); if r.is_err() { let _ = child.kill(); }
    let code = child.wait().map_err(|e| e.to_string())?.code().unwrap_or(-1); drop(f);
    // too large: wrong from the start. No room: it must not be what fills the disk (the next try is refused before it fetches anything)
    if r.is_err() { let _ = fs::remove_file(out); }
    r.map(|_| code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Asset;
    use sha2::{Digest, Sha256};
    use std::{net::TcpListener, sync::Arc};

    /// How the server answers, request by request (the last one from there on): the bytes it has, whether it knows ranges, a status instead, and where it
    /// stops: `cut` closes there, `hang` says nothing more.
    #[derive(Clone)] struct Way { body: Vec<u8>, ranges: bool, status: u16, cut: Option<usize>, hang: bool }
    fn way(b: &[u8]) -> Way { Way { body: b.to_vec(), ranges: true, status: 0, cut: None, hang: false } }
    /// Its address and, for each request, where it was asked to start.
    fn serve(ways: Vec<Way>) -> (String, Arc<Mutex<Vec<u64>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap(); let u = format!("http://{}/a.tar.gz", l.local_addr().unwrap()); let asked: Arc<Mutex<Vec<u64>>> = Default::default(); let a = asked.clone();
        std::thread::spawn(move || for s in l.incoming() {
            let Ok(mut s) = s else { return }; let mut q = vec![]; let mut b = [0u8; 2048];
            while !q.windows(4).any(|w| w == b"\r\n\r\n") { match s.read(&mut b) { Ok(n) if n > 0 => q.extend_from_slice(&b[..n]), _ => break } }
            let q = String::from_utf8_lossy(&q).to_lowercase(); let from: u64 = q.split("range: bytes=").nth(1).and_then(|x| x.split('-').next()?.parse().ok()).unwrap_or(0);
            let w = { let mut a = a.lock().unwrap(); a.push(from); ways[(a.len() - 1).min(ways.len() - 1)].clone() };
            if w.status != 0 && (w.status != 416 || from > 0) { let _ = write!(s, "HTTP/1.1 {} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", w.status); continue }
            let at = if w.ranges { from as usize } else { 0 }; let n = w.body.len();
            let _ = if at > 0 { write!(s, "HTTP/1.1 206 X\r\nContent-Range: bytes {at}-{}/{n}\r\n", n - 1) } else { write!(s, "HTTP/1.1 200 OK\r\n") };
            let _ = write!(s, "Content-Length: {}\r\nConnection: close\r\n\r\n", n - at);
            let _ = s.write_all(&w.body[at..w.cut.unwrap_or(n).clamp(at, n)]); let _ = s.flush();
            if w.hang { std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(20)); drop(s) }); }
        });
        (u, asked)
    }
    fn data(k: u8) -> Vec<u8> { (0..300_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8 ^ k).collect() }
    fn found(url: &str, b: &[u8]) -> Found { Found { tag: "v9.0.0".into(), asset: Asset { name: "a.tar.gz".into(), sha256: hex::encode(Sha256::digest(b)), size: b.len() as u64 }, url: url.into(), version: "9.0.0".into(), commit: "c".into() } }
    fn get(url: &str, out: &Path, size: u64) -> Result<(), String> { fetch(&|a| { let mut c = Command::new("curl"); c.args(a).env("no_proxy", "127.0.0.1"); c }, false, "t", url, out, size, &|| None, &|| false) }
    struct Rig { d: crate::plat::tmp::TempDir }
    impl Rig {
        fn new(t: &str) -> Rig { let d = crate::plat::tmp::dir(&format!("part-{t}")); fs::create_dir_all(d.join("builds")).unwrap(); Rig { d } }
        /// One pass, as `stage` makes it; the bytes it ended with.
        fn pass(&self, f: &Found) -> Result<Vec<u8>, String> { let p = Part::take(&self.d)?; p.archive(f, &get).map(|a| fs::read(a).unwrap()) }
        fn part(&self) -> u64 { len(&self.d.join("builds/.part/archive.tar.gz")) }
        /// A first part of `n` bytes of `b`, left by an earlier pass.
        fn left(&self, f: &Found, b: &[u8], n: usize) { let p = Part::take(&self.d).unwrap(); let _ = p.archive(f, &|_, o, _| { fs::write(o, &b[..n]).unwrap(); Err("stopped".into()) }); }
    }

    #[test] fn a_download_that_stopped_goes_on_where_it_was() {
        let b = data(0); let r = Rig::new("on");
        // it dies away twice (the second time in the same pass, which goes on by itself), and the server is gone for a while
        let mut stop = way(&b); stop.cut = Some(100_000); stop.hang = true; let mut stop2 = way(&b); stop2.cut = Some(200_000); let mut gone = way(&b); gone.status = 503;
        let (u, asked) = serve(vec![stop, stop2, gone.clone(), gone, way(&b)]); let f = found(&u, &b);
        let e = r.pass(&f).unwrap_err(); assert!(e.contains("goes on from there"), "{e}"); assert_eq!(r.part(), 200_000, "what was fetched stays");
        let e = r.pass(&f).unwrap_err(); assert!(e.contains("curl 22"), "{e}"); assert_eq!(r.part(), 200_000, "a server in trouble costs nothing of it");
        assert_eq!(r.pass(&f).unwrap(), b); assert_eq!(*asked.lock().unwrap(), [0, 100_000, 200_000, 200_000, 200_000], "no byte is asked for twice");
    }
    #[test] fn a_download_nobody_wants_ends_at_once_and_keeps_its_part() {
        let b = data(0); let r = Rig::new("stop"); let mut silent = way(&b); silent.cut = Some(100_000); silent.hang = true; let (u, asked) = serve(vec![silent, way(&b)]); let f = found(&u, &b);
        let off = AtomicBool::new(false); let get2 = |url: &str, out: &Path, size: u64| fetch(&|a| { let mut c = Command::new("curl"); c.args(a).env("no_proxy", "127.0.0.1"); c }, false, "t", url, out, size, &|| None, &|| { if len(out) >= 100_000 { off.store(true, SeqCst) } off.load(SeqCst) });
        let p = Part::take(&r.d).unwrap(); assert_eq!(p.archive(&f, &get2).unwrap_err(), STOPPED); assert_eq!((held(&r.d), asked.lock().unwrap().len()), (100_000, 1), "no second request");
        assert_eq!(p.archive(&f, &get2).unwrap_err(), STOPPED); assert_eq!(asked.lock().unwrap().len(), 1, "nor one that begins unwanted"); drop(p);
        assert_eq!(r.pass(&f).unwrap(), b); assert_eq!(*asked.lock().unwrap(), [0, 100_000]);
    }
    #[test] fn a_server_that_does_not_go_on_from_there_is_asked_once_for_the_whole() {
        let b = data(0); let mut plain = way(&b); plain.ranges = false; let mut no = way(&b); no.status = 416;
        for (t, w) in [("plain", plain), ("416", no)] {
            let r = Rig::new(t); let (u, asked) = serve(vec![w]); let f = found(&u, &b); r.left(&f, &b, 70_000);
            assert_eq!(r.pass(&f).unwrap(), b, "{t}"); assert_eq!(*asked.lock().unwrap(), [70_000, 0], "{t}");
        }
    }
    #[test] fn a_wrong_file_is_thrown_away_and_fetched_from_zero_once() {
        let (b, other) = (data(0), data(1));
        // the part is of another file (it was changed there, or the disk spoiled it)
        let r = Rig::new("changed"); let (u, asked) = serve(vec![way(&b)]); let f = found(&u, &b); r.left(&f, &other, 70_000);
        assert_eq!(r.pass(&f).unwrap(), b); assert_eq!(*asked.lock().unwrap(), [70_000, 0]);
        // the server has another file now: once more from zero, then an error, and nothing is kept
        let r = Rig::new("wrong"); let (u, asked) = serve(vec![way(&other)]); let f = found(&u, &b); r.left(&f, &b, 70_000);
        assert!(r.pass(&f).unwrap_err().contains("checksum")); assert_eq!(*asked.lock().unwrap(), [70_000, 0], "no loop"); assert!(!dir_of(&r.d).exists());
        // fetched in one go and wrong: no second try
        assert!(r.pass(&f).unwrap_err().contains("checksum")); assert_eq!(asked.lock().unwrap().len(), 3);
        // more than the manifest says is never written
        let mut long = b.clone(); long.push(1); let r = Rig::new("long"); let (u, _) = serve(vec![way(&long)]); assert!(r.pass(&found(&u, &b)).is_err()); assert!(r.part() <= b.len() as u64);
    }
    #[test] fn a_part_is_for_one_build_and_there_is_one_part() {
        let (b, new) = (data(0), data(1)); let r = Rig::new("one"); let (u, asked) = serve(vec![way(&new)]); r.left(&found(&u, &b), &b, 70_000);
        let mut f = found(&u, &new); f.tag = "v9.0.1".into(); assert_eq!(r.pass(&f).unwrap(), new); assert_eq!(*asked.lock().unwrap(), [0], "another build starts from zero");
        assert_eq!(fs::read_dir(r.d.join("builds")).unwrap().count(), 1);
        forget(&r.d); assert_eq!(fs::read_dir(r.d.join("builds")).unwrap().count(), 0, "no newer build: gone");
    }
    #[test] fn one_program_at_a_time_and_a_killed_ones_scratch_goes() {
        let r = Rig::new("lock"); let prog = || Command::new(std::env::current_exe().unwrap()).arg("--list").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut gone = prog(); let _ = gone.stdout.take().unwrap().read_to_end(&mut vec![]); gone.wait().unwrap();
        let mut lives = prog(); // (not waited for yet, so its pid is taken whether it has ended or not)
        let at = |pid: u32| r.d.join(format!("builds/.stage-v1-beta.2-{pid}")); for p in [gone.id(), lives.id()] { fs::create_dir_all(at(p).join("build")).unwrap(); } fs::create_dir_all(r.d.join("builds/v1")).unwrap();
        let p = Part::take(&r.d).unwrap(); assert!(!at(gone.id()).exists() && r.d.join("builds/v1").exists());
        assert!(cfg!(windows) || at(lives.id()).exists(), "a program from before the lock may be about to rename it"); let _ = lives.kill(); let _ = lives.wait();
        fs::create_dir_all(dir_of(&r.d)).unwrap(); assert!(Part::take(&r.d).err().unwrap().contains("already")); forget(&r.d); assert!(dir_of(&r.d).exists(), "not while it is used");
        drop(p); forget(&r.d); assert!(!dir_of(&r.d).exists());
    }
    #[test] fn a_full_disk_is_said_before_anything_is_fetched() {
        let r = Rig::new("full"); let out = r.d.join("a");
        let e = fetch(&|_| panic!("nothing is fetched"), false, "t", "http://127.0.0.1:1/a", &out, 100_000_000, &|| Some(340_000_000), &|| false).unwrap_err();
        assert_eq!(e, "not enough free space for the update: it needs about 351 MB, and 340 MB is free"); assert!(!out.exists());
    }
}
