//! The folders an open Files page shows, watched on disk: an agent (or anything) adding, removing, renaming or growing a file there makes the hub tell every view
//! (`Hub::bump_views` → `view.changed`), so the page asks again and draws the new listing without the person pressing anything. A page registers the folder it drew with
//! the signature of what it drew (`touch`, from present/viewer.rs); a 400 ms poll compares the folder's listing now and, on a difference, bumps once. Entries
//! expire five minutes after the last draw, and at most 32 folders are kept, so a closed panel costs nothing for long.
//!
//! Between changes of the folder itself its names are the same, so a poll then looks only at the entries shown (`Kept`, at most `dir::MAX` of each kind), for a size
//! that changed. That rests on the folder's change time, so only on a local file system known to keep it (`keeps_time`); anywhere else each poll reads the folder.
use crate::hub::Hub;
use super::dir::{self, Shown};
use std::{collections::{hash_map::DefaultHasher, HashMap}, hash::{Hash, Hasher}, path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering}, Arc, LazyLock, Mutex}, time::{Duration, Instant, SystemTime}};

const KEEP: Duration = Duration::from_secs(300);
const MAX: usize = 32;
type Key = (String, String);
/// A change of a folder within the same clock tick as the last one leaves its time as it was. File systems here tick once a second at the coarsest, so a listing is kept
/// only when the folder's last change was longer ago than this as the listing began: any change after it gets another time.
const SETTLED: Duration = Duration::from_secs(2);
/// A folder that takes longer than this to look at rests as long as the look took (at most `REST_MAX`), so a slow disk does not hold a worker all the time.
const SLOW: Duration = Duration::from_millis(200);
const REST_MAX: Duration = Duration::from_secs(5);

/// Which folder it is and when its names last changed (device, inode, change time). The change time, not the modification time: `tar`, `rsync` and `cp -a` set that one back.
type Stamp = (u64, u64, i64, i64);
#[cfg(unix)]
fn stamp(dir: &Path) -> Option<Stamp> { use std::os::unix::fs::MetadataExt; let m = std::fs::symlink_metadata(dir).ok()?; m.is_dir().then(|| (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())) }
#[cfg(not(unix))]
fn stamp(_: &Path) -> Option<Stamp> { None }

/// Whether `dir` is on a local file system known to give a folder a new change time whenever an entry is added, removed or renamed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn keeps_time(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    let mut f = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `c` ends in NUL and `f` is a statfs the call fills when it returns 0.
    if unsafe { libc::statfs(c.as_ptr(), f.as_mut_ptr()) } != 0 { return false }
    let f = unsafe { f.assume_init() };
    #[cfg(target_os = "linux")]
    { matches!(f.f_type as i64 & 0xffff_ffff, 0xEF53 /* ext2-4 */ | 0x9123_683E /* btrfs */ | 0x5846_5342 /* xfs */ | 0x0102_1994 /* tmpfs */ | 0xF2F5_2010 /* f2fs */) }
    #[cfg(target_os = "macos")]
    { let name: Vec<u8> = f.f_fstypename.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect(); f.f_flags & libc::MNT_LOCAL as u32 != 0 && matches!(name.as_slice(), b"apfs" | b"hfs") }
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn keeps_time(_: &Path) -> bool { false }

/// What a folder held when it was last read, good while its stamp stays the same.
struct Kept { dir: PathBuf, stamp: Stamp, shown: Shown, sig: u64 }
impl Kept {
    /// The listing's signature now, from the entries shown alone; None when the folder must be read again.
    fn look(&mut self, dir: &Path) -> Option<u64> {
        if self.dir != dir || stamp(dir) != Some(self.stamp) { return None }
        for e in &self.shown.dirs { if !dir::stat(&e.at(dir)).ok()?.is_dir() { return None } }
        let mut grew = false;
        for (e, size) in &mut self.shown.files {
            let m = dir::stat(&e.at(dir)).ok()?;
            if !m.is_file() { return None }
            if m.len() != *size { *size = m.len(); grew = true; }
        }
        if grew { self.sig = signature(&self.shown.text()); }
        Some(self.sig)
    }
}

struct Folder { drawn: Instant, sig: u64, kept: Option<Kept>, rest_until: Option<Instant> }
struct Watch {
    folders: Mutex<HashMap<Key, Folder>>,
    active: tokio::sync::Notify,
    generation: AtomicU64,
    /// `keeps_time`, `SETTLED` and `SLOW`, but in tests
    keeps_time: fn(&Path) -> bool,
    settled: Duration,
    slow: Duration,
}
impl Default for Watch { fn default() -> Self { Watch { folders: Mutex::default(), active: Default::default(), generation: AtomicU64::new(0), keeps_time, settled: SETTLED, slow: SLOW } } }
static WATCHED: LazyLock<Watch> = LazyLock::new(Default::default);

/// Monotonic generation bumped whenever `poll()` observes a changed folder listing.
pub fn generation() -> u64 { WATCHED.generation.load(Ordering::Relaxed) }

pub fn signature(listing: &str) -> u64 { let mut h = DefaultHasher::new(); listing.hash(&mut h); h.finish() }
/// A view drew `dir` of `root` showing a listing with this signature.
pub fn touch(root: &str, dir: &str, sig: u64) {
    WATCHED.touch(root, dir, sig);
}
/// Tests only: forget every folder of `root` (a test's folder is removed when it ends, and its listing would then differ from what a page drew, which another test's poll would count).
#[cfg(test)] pub fn forget_root(root: &str) { WATCHED.folders.lock().unwrap().retain(|(r, _), _| r != root); }

impl Watch {
    // Register under the insertion lock. notify_waiters reaches a Notified even
    // if the first touch races ahead of its first poll.
    fn idle(&self) -> Option<tokio::sync::futures::Notified<'_>> {
        let folders = self.folders.lock().unwrap();
        folders.is_empty().then(|| self.active.notified())
    }

    fn touch(&self, root: &str, dir: &str, sig: u64) {
        let mut w = self.folders.lock().unwrap();
        let first = w.is_empty();
        if w.len() >= MAX && !w.contains_key(&(root.to_string(), dir.to_string())) { if let Some(old) = w.iter().min_by_key(|(_, v)| v.drawn).map(|(k, _)| k.clone()) { w.remove(&old); } }
        let f = w.entry((root.to_string(), dir.to_string())).or_insert_with(|| Folder { drawn: Instant::now(), sig, kept: None, rest_until: None });
        (f.drawn, f.sig) = (Instant::now(), sig);
        if first { self.active.notify_waiters(); }
    }

    /// One poll: the folders whose listing differs from what was last drawn or seen (their signature is replaced, so each change is reported once), expired ones dropped.
    #[cfg(test)] fn poll(&self) -> usize { self.roots().iter().map(|r| self.poll_root(r)).sum() }
    /// The projects with a folder on show.
    fn roots(&self) -> std::collections::BTreeSet<String> { let mut w = self.folders.lock().unwrap(); w.retain(|_, f| f.drawn.elapsed() < KEEP); w.keys().map(|(r, _)| r.clone()).collect() }
    fn poll_root(&self, root: &str) -> usize {
        let due: Vec<(Key, u64, Option<Kept>)> = { let mut w = self.folders.lock().unwrap(); let now = Instant::now(); w.iter_mut().filter(|((r, _), f)| r == root && f.rest_until.is_none_or(|t| t <= now)).map(|(k, f)| (k.clone(), f.sig, f.kept.take())).collect() };
        let mut changed = 0;
        for (key, sig, kept) in due {
            let began = Instant::now();
            let (now, kept) = self.look(Path::new(&key.0), &key.1, kept);
            let rest = rest_after(began.elapsed(), self.slow);
            if let Some(f) = self.folders.lock().unwrap().get_mut(&key) {
                f.kept = kept; f.rest_until = rest.map(|r| Instant::now() + r);
                if now != sig { f.sig = now; changed += 1; }
            }
        }
        if changed > 0 { self.generation.fetch_add(1, Ordering::Relaxed); }
        changed
    }

    /// The signature of `rel`'s listing now, and what may be kept of it for the next poll.
    fn look(&self, root: &Path, rel: &str, kept: Option<Kept>) -> (u64, Option<Kept>) {
        let Some(dir) = super::fm::contained(root, rel) else { return (signature(""), None) };
        if let Some(mut k) = kept { if let Some(sig) = k.look(&dir) { return (sig, Some(k)) } }
        let (began, before) = (file_clock(), stamp(&dir));
        let Ok(shown) = dir::read(&dir) else { return (signature(""), None) };
        let sig = signature(&shown.text());
        let good = |s: &Stamp| !shown.unsure && stamp(&dir) == Some(*s) && settled(s, began, self.settled) && (self.keeps_time)(&dir);
        let stamp = before.filter(good);
        (sig, stamp.map(|stamp| Kept { dir, stamp, shown, sig }))
    }
}

/// The clock changes are stamped with. Linux takes a clock that moves once per tick, and a busy virtual machine can hold a tick back: against the finer wall clock a
/// change could then look old while the next one still gets the same time.
#[cfg(target_os = "linux")]
fn file_clock() -> SystemTime {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` is a timespec the call fills when it returns 0.
    if unsafe { libc::clock_gettime(libc::CLOCK_REALTIME_COARSE, &mut t) } != 0 { return SystemTime::UNIX_EPOCH } // nothing is settled then
    SystemTime::UNIX_EPOCH + Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}
#[cfg(not(target_os = "linux"))]
fn file_clock() -> SystemTime { SystemTime::now() }

/// Whether the folder's last change was more than `by` before `now`; false for a time in the future.
fn settled(s: &Stamp, now: SystemTime, by: Duration) -> bool {
    let Ok(now) = now.duration_since(SystemTime::UNIX_EPOCH) else { return false };
    now.checked_sub(by).is_some_and(|t| (s.2, s.3) < (t.as_secs() as i64, t.subsec_nanos() as i64))
}
fn rest_after(took: Duration, slow: Duration) -> Option<Duration> { (took > slow).then(|| took.min(REST_MAX)) }

/// The projects whose folder has not answered for longer than a sleeping disk takes.
static AWAY: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());
/// Whether the folder of the project at `root` does not answer the poll.
pub fn away(root: &str) -> bool { AWAY.lock().unwrap_or_else(|e| e.into_inner()).contains(root) }

pub fn start(hub: Arc<Hub>) {
    tokio::spawn(async move {
        // the looks that take long, each with its beginning: a project's folder that does not answer holds up no other's, and is not looked at a second
        // time meanwhile
        let mut late: HashMap<String, (tokio::sync::oneshot::Receiver<usize>, Instant)> = HashMap::new();
        loop {
            while let Some(wake) = WATCHED.idle() { wake.await; }
            let mut tick = tokio::time::interval(Duration::from_millis(400));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                for r in WATCHED.roots() { late.entry(r.clone()).or_insert_with(|| (poll_apart(r), Instant::now())); }
                let until = tokio::time::Instant::now() + SLOW; let mut changed = 0;
                for (r, (mut look, began)) in std::mem::take(&mut late) {
                    match tokio::time::timeout_at(until, &mut look).await {
                        // (its page has the words, and is drawn again)
                        Ok(n) => changed += n.unwrap_or(0) + usize::from(AWAY.lock().unwrap_or_else(|e| e.into_inner()).remove(&r)),
                        // the page is drawn again, and says that its folder does not answer
                        Err(_) => { if began.elapsed() >= crate::present::offdisk::SAY && AWAY.lock().unwrap_or_else(|e| e.into_inner()).insert(r.clone()) { changed += 1; } late.insert(r, (look, began)); }
                    }
                }
                if changed > 0 { hub.bump_views(); }
                if late.is_empty() && WATCHED.folders.lock().unwrap().is_empty() { break }
            }
        }
    });
}
/// One poll of a project's folders on a thread of its own: not one of tokio's, for it may never come back.
fn poll_apart(root: String) -> tokio::sync::oneshot::Receiver<usize> {
    let (tx, done) = tokio::sync::oneshot::channel();
    let _ = std::thread::Builder::new().name("folder-poll".into()).spawn(move || { #[cfg(test)] super::reach::tests::held(&root); let _ = tx.send(WATCHED.poll_root(&root)); });
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn first_touch_before_wait_is_polled_is_not_lost() {
        let watch = Watch::default();
        let wake = watch.idle().unwrap();
        watch.touch("project", "", 0);
        assert!(wake.now_or_never().is_some());
        assert!(watch.idle().is_none());
    }

    /// A watch that behaves the same however busy the machine is: a look that takes long there gives no rest (one poll would then see nothing), and a folder is still
    /// as soon as the files' own clock has passed its last change (`wait_still`), not after some time of ours.
    fn steady() -> Watch { Watch { settled: Duration::ZERO, slow: Duration::MAX, ..Default::default() } }
    fn wait_still(dir: &Path) { while std::fs::canonicalize(dir).ok().and_then(|d| stamp(&d)).is_some_and(|s| !settled(&s, file_clock(), Duration::ZERO)) { std::thread::sleep(Duration::from_millis(1)); } }

    #[test]
    fn expiry_parks_and_reactivation_reports_external_change_once() {
        let watch = steady();
        let dir = crate::plat::tmp::dir("files-watch");
        let root = dir.to_str().unwrap();
        let sig = signature(&crate::files::dir::list(&dir, "").unwrap());
        watch.touch(root, "", sig);
        watch.folders.lock().unwrap().values_mut().next().unwrap().drawn -= KEEP;
        assert_eq!(watch.poll(), 0);
        let wake = watch.idle().unwrap();
        watch.touch(root, "", sig);
        assert!(wake.now_or_never().is_some());
        assert_eq!(watch.poll(), 0);
        assert_eq!(watch.generation.load(Ordering::Relaxed), 0);
        std::fs::write(dir.join("added"), "new").unwrap();
        assert_eq!(watch.poll(), 1);
        assert_eq!(watch.poll(), 0);
        assert_eq!(watch.generation.load(Ordering::Relaxed), 1);
    }

    fn counts() -> (usize, usize) { use crate::files::dir::tests::{READS, STATS}; (STATS.with(|n| n.replace(0)), READS.with(|n| n.replace(0))) }

    /// A round costs what it can show, not what the folder holds: 5,000 files are 2,000 looks, and an unchanged folder's names are not read again.
    #[test]
    fn a_round_looks_only_at_what_is_shown() {
        let watch = Watch { keeps_time: |_| true, ..steady() };
        let dir = crate::plat::tmp::dir("files-watch-count");
        for i in 0..5000 { std::fs::write(dir.join(format!("f{i:04}")), "").unwrap(); }
        wait_still(&dir);
        let sig = signature(&crate::files::dir::list(&dir, "").unwrap());
        watch.touch(dir.to_str().unwrap(), "", sig);
        counts();
        assert_eq!(watch.poll(), 0);
        assert_eq!(counts(), (dir::MAX, 1), "the first round reads the folder, and stats only what is shown");
        for _ in 0..3 { assert_eq!(watch.poll(), 0); }
        let (stats, reads) = counts();
        assert_eq!(stats, 3 * dir::MAX);
        if cfg!(unix) { assert_eq!(reads, 0, "an unchanged folder is not read again"); }
        // a shown file grows: one change; one past the shown 2,000 grows: none; one is added: read again, one change
        std::fs::write(dir.join("f0000"), "grown").unwrap(); assert_eq!((watch.poll(), watch.poll()), (1, 0));
        std::fs::write(dir.join("f4999"), "grown").unwrap(); assert_eq!(watch.poll(), 0);
        std::fs::write(dir.join("a"), "").unwrap(); assert_eq!((watch.poll(), watch.poll()), (1, 0));
    }

    /// One name the listing has to write differently (a tab, a line break, a byte that is no text) does not make every round read the whole folder.
    #[cfg(unix)]
    #[test]
    fn a_folder_with_an_unusual_name_is_kept_as_well() {
        use std::os::unix::ffi::OsStrExt;
        let watch = Watch { keeps_time: |_| true, ..steady() };
        let dir = crate::plat::tmp::dir("files-watch-odd");
        for n in ["a", "t\tab", "t\\tab", "n\nl"] { std::fs::write(dir.join(n), "").unwrap(); }
        std::fs::create_dir(dir.join("d\tir")).unwrap();
        let _ = std::fs::write(dir.join(std::ffi::OsStr::from_bytes(b"u\xff")), ""); // (a Mac's disk takes no such name)
        wait_still(&dir);
        watch.touch(dir.to_str().unwrap(), "", signature(&crate::files::dir::list(&dir, "").unwrap()));
        assert_eq!(watch.poll(), 0); counts();
        for _ in 0..3 { assert_eq!(watch.poll(), 0); }
        assert_eq!(counts().1, 0, "the unchanged folder is not read again");
        // two files shown with the same letters: each is looked at by its own name
        for n in ["t\tab", "t\\tab"] {
            std::fs::write(dir.join(n), "grown").unwrap();
            assert_eq!((watch.poll(), watch.poll(), counts().1), (1, 0, 0), "{n:?}");
        }
        std::fs::remove_file(dir.join("n\nl")).unwrap(); assert_eq!((watch.poll(), watch.poll()), (1, 0));
    }

    #[test]
    fn a_slow_look_rests_as_long_as_it_took() {
        let ms = Duration::from_millis;
        assert_eq!([ms(3), ms(200), ms(900), ms(60_000)].map(|t| rest_after(t, SLOW)), [None, None, Some(ms(900)), Some(REST_MAX)]);
        let watch = Watch::default();
        let dir = crate::plat::tmp::dir("files-watch-rest");
        watch.touch(dir.to_str().unwrap(), "", 1);
        let until = |t| watch.folders.lock().unwrap().values_mut().next().unwrap().rest_until = Some(t);
        until(Instant::now() + ms(60_000)); assert_eq!(watch.poll(), 0, "resting: not looked at");
        until(Instant::now()); assert_eq!(watch.poll(), 1);
    }

    #[test]
    fn a_folder_changed_just_now_is_not_kept() {
        let at = |ms: u64| SystemTime::UNIX_EPOCH + Duration::from_millis(ms);
        let s = (1, 1, 100, 500_000_000);
        assert!(!settled(&s, at(100_500), SETTLED) && !settled(&s, at(102_500), SETTLED) && settled(&s, at(102_501), SETTLED));
        assert!(!settled(&s, at(90_000), SETTLED), "a clock set back");
    }

    /// The listing as it was made before `Kept`: every entry looked at, every time.
    #[cfg(unix)]
    fn list_before(root: &Path, rel: &str) -> String {
        let Some(dir) = crate::files::fm::contained(root, rel) else { return String::new() };
        let Ok(rd) = std::fs::read_dir(&dir) else { return String::new() };
        let mut names: Vec<std::ffi::OsString> = rd.filter_map(|e| e.ok().map(|e| e.file_name())).collect();
        names.sort_by(|a, b| a.to_string_lossy().encode_utf16().cmp(b.to_string_lossy().encode_utf16()));
        let (mut dirs, mut files, mut nd, mut nf) = (String::new(), String::new(), 0, 0);
        for n in &names {
            let name = &dir::said(n).0;
            if name.starts_with('.') || (name.starts_with('~') && name.ends_with(".lck")) { continue }
            let Ok(lm) = std::fs::symlink_metadata(dir.join(n)) else { continue };
            if lm.is_dir() { if nd < dir::MAX { dirs.push_str(&format!("d\t0\t{name}\n")); nd += 1 } }
            else if lm.is_file() && nf < dir::MAX { files.push_str(&format!("f\t{}\t{name}\n", lm.len())); nf += 1 }
        }
        dirs + &files
    }

    /// The same random changes seen by the poll and by the one before it: the same signature and the same number of bumps after every step.
    #[cfg(unix)]
    #[test]
    fn random_changes_are_seen_as_before() {
        use std::{fs, os::unix::{ffi::OsStringExt, fs::{symlink, PermissionsExt}}};
        let run = |seed: u64| {
            let (mut from_kept, mut kept_bumps, mut bumps) = (0, 0, 0);
            let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let mut rnd = move |n: usize| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 16) as usize % n };
            let base = crate::plat::tmp::dir(&format!("files-watch-rnd{seed}"));
            let (root, d) = (base.join("p"), base.join("p/out"));
            fs::create_dir_all(&d).unwrap(); fs::create_dir_all(base.join("else")).unwrap();
            // every third run starts at the edge of what is shown, folders or files
            if seed % 3 == 0 { for i in 0..dir::MAX - 3 { let p = d.join(format!("m{i:05}")); if seed % 2 == 0 { fs::create_dir(p).unwrap() } else { fs::write(p, "").unwrap() } } }
            // a seventh run on a file system whose times are not trusted
            let watch = Watch { keeps_time: if seed % 7 == 0 { |_| false } else { |_| true }, ..steady() };
            let r = root.to_str().unwrap();
            let mut sig = signature(&list_before(&root, "out")); watch.touch(r, "out", sig);
            for step in 0..if seed % 3 == 0 { 20 } else { 120 } {
                // half the steps start from a folder that has been still for a while, so the change meets what was kept of it
                if rnd(2) == 0 { wait_still(&d); let now = signature(&list_before(&root, "out")); assert_eq!(watch.poll(), usize::from(now != sig), "seed {seed} step {step}: a still folder"); sig = now; }
                let name = |k: usize| -> std::ffi::OsString { match k { 0..=9 => format!("a{k}").into(), 10..=17 => format!("z{k}").into(), 18 => ".hidden".into(), 19 => "~b.kicad_pcb.lck".into(), 20 => "tab\there".into(), 21 => "\u{ff5e}".into(), 22 => "\u{1f600}".into(), 23 => std::ffi::OsString::from_vec(vec![b'x', 0xff]), _ => format!("m{:05}", k - 24).into() } };
                let (a, b) = (d.join(name(rnd(30))), d.join(name(rnd(30))));
                let gone = |p: &Path| { if p.is_dir() && !p.is_symlink() { let _ = fs::remove_dir_all(p); } else { let _ = fs::remove_file(p); } };
                for _ in 0..1 + rnd(2) { match rnd(18) {
                    0 | 1 => { let _ = fs::write(&a, "x".repeat(rnd(4))); }
                    2 | 15..=17 => { use std::io::Write; if let Ok(mut f) = fs::OpenOptions::new().append(true).open(&a) { let _ = f.write_all(b"more"); } }
                    3 => gone(&a),
                    4 => { let _ = fs::rename(&a, &b); }
                    5 => { let _ = fs::create_dir(&a); }
                    6 => { let _ = symlink(if rnd(2) == 0 { "a1" } else { "/etc" }, &a); }
                    7 => { let was = fs::metadata(&d).and_then(|m| m.modified()); gone(&a); let _ = fs::write(&b, "same time"); if let (Ok(t), Ok(f)) = (was, fs::File::open(&d)) { let _ = f.set_modified(t); } } // as tar and rsync do
                    8 => { let _ = fs::write(base.join("p/tmp"), "yy"); let _ = fs::rename(base.join("p/tmp"), &a); }
                    9 => { gone(&a); let _ = fs::create_dir(&a); }
                    10 if rnd(3) == 0 => { let _ = fs::rename(&d, base.join("p/away")); }
                    10 => { let _ = fs::rename(base.join("p/away"), &d); }
                    11 if rnd(3) == 0 => { let _ = fs::rename(&d, base.join("p/away")); let _ = symlink(if rnd(2) == 0 { "away" } else { "../else" }, &d); }
                    11 => { if d.is_symlink() { let _ = fs::remove_file(&d); let _ = fs::rename(base.join("p/away"), &d); } }
                    12 => { if d.is_dir() { let _ = fs::set_permissions(&d, fs::Permissions::from_mode([0o755, 0o444, 0o000][rnd(3)])); } }
                    13 => { sig = rnd(9) as u64; watch.touch(r, "out", sig); } // a page drew something older
                    _ => {} // nothing changed
                } }
                counts();
                let now = signature(&list_before(&root, "out")); let want = usize::from(now != sig); sig = now;
                assert_eq!(watch.poll(), want, "seed {seed} step {step}");
                let unread = counts().1 == 0 && d.is_dir() && now != signature("");
                bumps += want; from_kept += usize::from(unread); kept_bumps += usize::from(unread) * want;
                assert_eq!(watch.folders.lock().unwrap().values().next().unwrap().sig, sig, "seed {seed} step {step}");
                assert_eq!(crate::files::dir::list(&root, "out").unwrap_or_default(), list_before(&root, "out"), "seed {seed} step {step}");
                if d.is_dir() && rnd(2) == 0 { let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o755)); }
            }
            let _ = fs::set_permissions(&d, fs::Permissions::from_mode(0o755)); let _ = fs::set_permissions(base.join("p/away"), fs::Permissions::from_mode(0o755));
            (from_kept, kept_bumps, bumps)
        };
        let all: Vec<_> = std::thread::scope(|t| { let runs: Vec<_> = (1..=12).map(|seed| t.spawn(move || run(seed))).collect(); runs.into_iter().map(|r| r.join().unwrap()).collect() });
        let (from_kept, kept_bumps, bumps) = all.iter().fold((0, 0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2));
        eprintln!("polls answered from what was kept: {from_kept} ({kept_bumps} with a change), changes in all: {bumps}");
        assert!(from_kept > 100 && kept_bumps > 20 && bumps > 300, "both ways were tried: {from_kept} {kept_bumps} {bumps}");
    }
}
