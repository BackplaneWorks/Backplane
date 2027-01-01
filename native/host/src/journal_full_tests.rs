//! Lines that only the journal has, and a log that cannot be written: a full disk, a failing one, a quota, a file system gone read-only. The store opens, shows every line, takes no commit, and
//! writes them back once it can.
use super::*;
use super::journal::{aside_of, path_of, stuck, BLOCK};
use super::journal_tests::*;
use crate::plat::errno::{EDQUOT, ENOSPC, EROFS};
const EIO: i32 = 5;
const STEPS: [u8; 5] = [stuck::WRITE, stuck::SYNC, stuck::HOME, stuck::REMOVE, stuck::LAST];

/// A home after a power cut: its log on the disk, its journal, and every acknowledged line.
struct Cut { log: Vec<u8>, jrn: Vec<u8>, want: Vec<String>, whole: Vec<u8> }
fn cut() -> Cut {
    let d = dir("fcut"); let s = open(&d.log(), 32); let mut want = vec![];
    add(&s, &mut want, &[100, 30]); s.inner.flush_behind().unwrap();
    for pads in [&[3000][..], &[200, 1500], &[5], &[6000, 1]] { add(&s, &mut want, pads); }
    let whole = std::fs::read(d.log()).unwrap();
    Cut { log: whole[..s.inner.flush.synced() as usize].to_vec(), jrn: std::fs::read(path_of(&d.log())).unwrap(), want, whole }
}
impl Cut { fn put(&self, p: &Path) { std::fs::write(p, &self.log).unwrap(); std::fs::write(path_of(p), &self.jrn).unwrap(); } }
fn ro(p: &Path) -> Vec<String> { Store::open_read_only(p, &crate::ckpt::dir(p), std::time::Duration::ZERO).unwrap().all() }
fn sees(s: &Store, want: &[String], what: &str) {
    assert_eq!(s.all(), want, "{what}"); assert_eq!(s.len(), want.len());
    for (i, l) in want.iter().enumerate() { assert_eq!(&s.get(i).unwrap(), l, "{what}"); }
    let back: Vec<usize> = (0..want.len()).rev().collect(); assert_eq!(s.get_many(&back).unwrap(), want.iter().rev().cloned().collect::<Vec<_>>(), "{what}");
    for i in 1..want.len() { assert_eq!(s.range(i - 1, i + 1).unwrap(), want[i - 1..i + 1], "{what}"); }
}
fn refused(s: &Store, errno: i32, what: &str) {
    let e = s.append("{\"refused\":1}").unwrap_err();
    assert!(e.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(|e| e.raw_os_error() == Some(errno))), "{what}: {e:#}");
}
/// By itself, without a start or a commit.
fn paid(p: &Path, what: &str) { let t = std::time::Instant::now(); while path_of(p).exists() { assert!(t.elapsed().as_secs() < 30, "{what}"); std::thread::sleep(std::time::Duration::from_millis(5)); } }

#[test]
fn a_start_that_cannot_write_the_lines_back_shows_them_all() {
    let k = cut(); let owed = k.whole.len() - k.log.len();
    std::thread::scope(|t| for errno in [ENOSPC, EIO, EDQUOT, EROFS] { let k = &k; t.spawn(move || for step in STEPS {
        for part in if step == stuck::WRITE { vec![0, 1, 700, BLOCK, owed - 1, owed] } else { vec![0] } {
            let what = format!("step {step}, error {errno}, {part} bytes"); let d = dir("full1"); let p = d.log(); k.put(&p); stuck::set(&p, step, errno, part);
            // every start while it lasts
            for _ in 0..3 {
                let s = Store::open(&p).unwrap(); sees(&s, &k.want, &what);
                if step < stuck::LAST { assert_eq!(ro(&p), k.want, "{what}"); assert_eq!(std::fs::read(path_of(&p)).unwrap(), k.jrn, "{what}: kept as it is"); refused(&s, errno, &what); sees(&s, &k.want, &what); }
            }
            let s = Store::open(&p).unwrap(); stuck::clear(&p); paid(&p, &what); sees(&s, &k.want, &what);
            s.append("{\"next\":1}").unwrap(); sees(&s, &[&k.want[..], &["{\"next\":1}".into()]].concat(), &what); drop(s);
            assert_eq!(std::fs::read(&p).unwrap(), [&k.whole[..], b"{\"next\":1}\n"].concat(), "{what}: in order, once"); assert!(!aside_of(&p).exists());
        }
    }); });
}

#[test]
fn power_cuts_while_the_disk_is_full_lose_nothing() {
    let k = cut(); let owed = k.whole.len() - k.log.len(); let mut r = Rng(77);
    for round in 0..150 {
        let d = dir("full2"); let p = d.log(); k.put(&p);
        for n in 0..4 {
            let part = r.n(owed + 1); stuck::set(&p, [stuck::WRITE, stuck::WRITE, stuck::SYNC, stuck::REMOVE][r.n(4)], ENOSPC, part);
            let s = Store::open(&p).unwrap(); assert_eq!(s.all(), k.want, "round {round}.{n}"); drop(s);
            // of what was written and never synced, any pages
            let mut log = std::fs::read(&p).unwrap(); log.truncate(k.log.len() + r.n(log.len() - k.log.len() + 1));
            for q in k.log.len() / BLOCK..log.len().div_ceil(BLOCK) { if r.n(2) == 0 { let (a, b) = ((q * BLOCK).max(k.log.len()), ((q + 1) * BLOCK).min(log.len())); log[a..b].fill(0); } }
            std::fs::write(&p, log).unwrap(); assert_eq!(ro(&p), k.want, "round {round}.{n}");
        }
        stuck::clear(&p); assert_eq!(Store::open(&p).unwrap().all(), k.want, "round {round}"); assert_eq!(std::fs::read(&p).unwrap(), k.whole); assert!(!path_of(&p).exists());
    }
}

#[test]
fn a_commit_writes_the_lines_back_first() {
    let k = cut(); let d = dir("full3"); let p = d.log(); k.put(&p); stuck::set(&p, stuck::WRITE, ENOSPC, 900);
    let s = Store::open(&p).unwrap(); s.inner.bell.stop(); refused(&s, ENOSPC, ""); stuck::clear(&p);
    assert_eq!(s.append_many(&["{\"next\":1}", "{\"next\":2}"]).unwrap(), k.want.len()); assert!(!path_of(&p).exists());
    assert_eq!(std::fs::read(&p).unwrap(), [&k.whole[..], b"{\"next\":1}\n{\"next\":2}\n"].concat());
    assert_eq!(s.inner.idx.read().unwrap().hot_read.as_ref().unwrap().size().unwrap(), std::fs::metadata(&p).unwrap().len());
}

/// A log with bytes of a commit that was never answered after the lines, and one that a saved index knows.
#[test]
fn what_else_is_in_the_log_stays() {
    let k = cut(); let d = dir("full4"); let p = d.log();
    for (more, lines) in [(&b"{\"half"[..], 0), (b"{\"b\":1}\n", 1), (b"{\"b\":1}\n{\"ha", 1)] {
        k.put(&p); let mut log = k.whole.clone(); log[k.log.len()..].fill(0); log.extend_from_slice(more); std::fs::write(&p, &log).unwrap(); stuck::set(&p, stuck::SYNC, EIO, 0);
        let s = Store::open(&p).unwrap(); assert_eq!(s.all()[..k.want.len()], k.want); assert_eq!(s.len(), k.want.len() + lines); stuck::clear(&p); s.append("{\"c\":1}").unwrap(); let all = s.all(); drop(s);
        assert_eq!(all.last().unwrap(), "{\"c\":1}"); assert_eq!(Store::open(&p).unwrap().all(), all); assert_eq!(std::fs::read(&p).unwrap()[..k.whole.len()], k.whole); std::fs::remove_file(&p).unwrap();
    }
    k.put(&p); stuck::set(&p, stuck::WRITE, ENOSPC, 10);
    let s = Store::open(&p).unwrap(); assert_eq!(s.save_index().unwrap(), k.want.len()); drop(s); sees(&Store::open(&p).unwrap(), &k.want, "with the index"); assert_eq!(ro(&p), k.want);
    stuck::clear(&p); sees(&Store::open(&p).unwrap(), &k.want, "after");
}

#[test]
fn a_stop_and_an_archive_wait_for_it() {
    let k = cut(); let d = dir("full5"); let p = d.log(); k.put(&p); stuck::set(&p, stuck::WRITE, ENOSPC, 10); let s = Store::open(&p).unwrap();
    let cfg = CompactConfig { trigger_bytes: 1, hot_target_bytes: 2000, segment_bytes: 4096, frame_bytes: 1024, min_archive_bytes: 1, first_wait_secs: 0 };
    assert!(s.compact(&cfg).is_err()); assert!(s.settle().is_err()); assert!(path_of(&p).exists()); sees(&s, &k.want, "full"); stuck::clear(&p);
    assert!(s.compact(&cfg).unwrap().compacted); assert!(s.archived_lines() > 0 && !path_of(&p).exists()); sees(&s, &k.want, "archived"); drop(s); sees(&Store::open(&p).unwrap(), &k.want, "again");
}

#[test]
fn a_journal_that_cannot_be_set_aside_waits() {
    let (k, d) = (cut(), dir("full6")); let p = d.log(); let other = "{\"other\":1}\n{\"other\":2}\n"; std::fs::write(&p, other).unwrap(); std::fs::write(path_of(&p), &k.jrn).unwrap(); stuck::set(&p, stuck::REMOVE, ENOSPC, 0);
    for _ in 0..2 { let s = Store::open(&p).unwrap(); assert_eq!(s.len(), 2); refused(&s, ENOSPC, ""); assert!(path_of(&p).exists()); }
    let s = Store::open(&p).unwrap(); stuck::clear(&p); paid(&p, "aside"); s.append("{\"other\":3}").unwrap(); drop(s);
    assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("{other}{{\"other\":3}}\n")); assert_eq!(std::fs::read(aside_of(&p)).unwrap(), k.jrn);
}

/// A failed write of the process itself, not an injected one (the other tests' faults are the same call refused).
#[test]
fn a_real_short_write_at_the_start() {
    if !short_write::child() { return }
    let k = cut(); let d = dir("full7"); let p = d.log(); k.put(&p);
    for more in [0, 1, 3000] { let _l = short_write::limit(k.log.len() as u64 + more); let s = Store::open(&p).unwrap(); sees(&s, &k.want, "short"); assert!(s.append("{\"refused\":1}").is_err()); assert_eq!(std::fs::read(path_of(&p)).unwrap(), k.jrn); }
    let l = short_write::limit(k.log.len() as u64 + 9); let s = Store::open(&p).unwrap(); drop(l); paid(&p, "room"); sees(&s, &k.want, "room"); drop(s); assert_eq!(std::fs::read(&p).unwrap(), k.whole);
}

#[test]
fn off_unless_asked_for_and_then_still_put_back() {
    let d = dir("switch"); let p = d.log(); let on = |e: Option<&str>| journal::asked(&p, e.map(std::ffi::OsStr::new));
    assert_eq!([None, Some("1"), Some("0"), Some(""), Some("true")].map(on), [false, true, false, false, false]);
    std::fs::write(journal::switch_of(&p), "").unwrap(); assert_eq!([None, Some("1"), Some("0"), Some("")].map(on), [true, true, false, false]); std::fs::remove_file(journal::switch_of(&p)).unwrap();
    // (nothing in this process asks for it, unless the whole suite is run with it on)
    if std::env::var_os("BACKPLANE_LOG_JOURNAL").is_some() { return }
    let k = cut(); let d = crate::plat::tmp::dir("journal-off"); let p = d.join("events.jsonl"); k.put(&p); // on a real disk where there is one
    let s = Store::open_journaled(&p).unwrap(); assert_eq!(s.all(), k.want); assert!(!path_of(&p).exists());
    for i in 0..journal::WARM + 9 { s.append(&format!("{{\"n\":{i}}}")).unwrap(); }
    assert!(s.inner.w.lock().unwrap().want.is_none() && !live(&s) && !path_of(&p).exists());
}

/// The store before this one is gone but for its lock: a thread of it, or a child it was starting, still has the file open.
#[test]
fn a_lock_nobody_writes_behind_does_not_stop_a_start() {
    let k = cut(); let d = dir("held"); let p = d.log(); k.put(&p);
    let hold = || { let f = OpenOptions::new().read(true).write(true).open(path_of(&p)).unwrap(); assert!(crate::plat::hub::lock(&f)); f };
    let f = hold(); let t = std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(300)); drop(f) });
    sees(&Store::open(&p).unwrap(), &k.want, "let go in time"); t.join().unwrap(); assert!(!path_of(&p).exists()); assert_eq!(std::fs::read(&p).unwrap(), k.whole);
    k.put(&p); let f = hold(); stuck::set(&p, stuck::WRITE, ENOSPC, 7); let s = Store::open(&p).unwrap(); sees(&s, &k.want, "never let go, full"); refused(&s, ENOSPC, "held"); stuck::clear(&p);
    paid(&p, "held"); sees(&s, &k.want, "never let go"); drop((s, f)); assert_eq!(std::fs::read(&p).unwrap(), k.whole);
}

#[cfg(target_os = "linux")]
mod room {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    fn room(p: &Path) -> u64 { let m = std::fs::metadata(p).unwrap(); m.blocks() * 512 - m.len().min(m.blocks() * 512) }
    /// Every commit only the journal has, has its blocks in the log.
    #[test]
    fn the_log_has_the_blocks_for_what_only_the_journal_has() {
        let d = dir("room"); let p = d.log(); let s = open(&p, 32); let mut want = vec![]; let ring = 32 * BLOCK as u64; let (mut alone, mut by_log) = (0, 0);
        for i in 0..900 {
            add(&s, &mut want, &[2000]); let m = std::fs::metadata(&p).unwrap(); assert_eq!(m.len(), s.inner.w.lock().unwrap().size, "its length is its lines'");
            if s.inner.flush.synced() < m.len() { alone += 1; assert!(s.inner.w.lock().unwrap().reserved >= m.len()); } else { by_log += 1; }
            if i % 20 == 0 { s.inner.flush_behind().unwrap(); assert!(room(&p) >= ring, "{} at {i}", room(&p)); }
        }
        assert!(alone > 800, "{alone} {by_log}"); assert!(live(&s));
        // none left: each commit syncs the log, as without a journal
        s.inner.w.lock().unwrap().reserved = 0; for _ in 0..5 { add(&s, &mut want, &[10]); assert_eq!(s.inner.flush.synced(), std::fs::metadata(&p).unwrap().len()); }
        s.inner.flush_behind().unwrap(); add(&s, &mut want, &[10]); assert!(s.inner.flush.synced() < std::fs::metadata(&p).unwrap().len());
        // a write that is cut back gives them away, and an archive's new log has none
        assert!(s.append_checked(&["{}"], || anyhow::bail!("no")).is_err()); assert_eq!(s.inner.w.lock().unwrap().reserved, 0); drop(s);
        let s = open(&p, 32); let cfg = CompactConfig { trigger_bytes: 1, hot_target_bytes: 2000, segment_bytes: 1 << 20, frame_bytes: 1 << 16, min_archive_bytes: 1, first_wait_secs: 0 };
        assert!(s.compact(&cfg).unwrap().compacted); assert_eq!(s.inner.w.lock().unwrap().reserved, 0);
        add(&s, &mut want, &[10]); assert_eq!(s.inner.flush.synced(), std::fs::metadata(&p).unwrap().len()); s.inner.flush_behind().unwrap(); assert!(room(&p) >= ring);
        add(&s, &mut want, &[10]); assert!(s.inner.flush.synced() < std::fs::metadata(&p).unwrap().len());
        s.settle().unwrap(); assert!(room(&p) < BLOCK as u64, "a clean stop gives them back"); assert_eq!(s.all(), want); drop(s); assert_eq!(Store::open(&p).unwrap().all(), want);
    }
}
