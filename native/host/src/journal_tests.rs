//! The log's journal (journal.rs) against power cuts, disk errors, other logs and other builds. A power cut is played on copies of the two files: what was synced stays, and of
//! what was not, any part may be there.
use super::*;
use super::journal::{aside_of, path_of, stuck, BLOCK};
use super::archive::CrashPoint;

/// In memory where there is such a folder: thousands of opens, each with its syncs.
pub(super) struct Dir(pub(super) PathBuf);
impl Drop for Dir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
pub(super) fn dir(name: &str) -> Dir {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let base = if cfg!(target_os = "linux") && Path::new("/dev/shm").is_dir() { PathBuf::from("/dev/shm") } else { std::env::temp_dir() };
    let d = base.join(format!("bpt-journal-{name}-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap(); Dir(d)
}
impl Dir { pub(super) fn log(&self) -> PathBuf { self.0.join("events.jsonl") } }

/// A journaled store whose log is synced only when the test says.
pub(super) fn open(p: &Path, blocks: u64) -> Store { let s = Store::open_as(p, |_| Some((blocks, 0))).unwrap(); assert!(live(&s)); s.inner.bell.stop(); s }
pub(super) fn live(s: &Store) -> bool { matches!(s.inner.w.lock().unwrap().journal, Jrn::Live(_)) }
pub(super) fn line(i: usize, pad: usize) -> String { format!("{{\"i\":{i},\"t\":\"é{}\"}}", "x".repeat(pad)) }
pub(super) fn add(s: &Store, want: &mut Vec<String>, pads: &[usize]) { let l: Vec<String> = pads.iter().enumerate().map(|(k, p)| line(want.len() + k, *p)).collect(); s.append_many(&l.iter().map(String::as_str).collect::<Vec<_>>()).unwrap(); want.extend(l); }
#[derive(Clone)]
struct Disk { log: Vec<u8>, jrn: Vec<u8>, synced: usize }
fn disk(s: &Store) -> Disk { let p = &s.inner.path; Disk { log: std::fs::read(p).unwrap(), jrn: std::fs::read(path_of(p)).unwrap(), synced: s.inner.flush.synced() as usize } }
/// What the next start reads from these files. Asked twice: what recovery wrote must stand on its own.
fn after(d: &Dir, log: &[u8], jrn: &[u8]) -> Vec<String> {
    let p = d.log();
    std::fs::write(&p, log).unwrap(); std::fs::write(path_of(&p), jrn).unwrap();
    let s = Store::open(&p).unwrap(); let got = s.all(); drop(s);
    assert!(!path_of(&p).exists() && !aside_of(&p).exists());
    assert_eq!(Store::open(&p).unwrap().all(), got);
    got
}
pub(super) struct Rng(pub(super) u64);
impl Rng { pub(super) fn n(&mut self, n: usize) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 % n.max(1) as u64) as usize } }

#[test]
fn a_cut_at_every_byte_loses_no_acknowledged_line() {
    let (d, c) = (dir("every"), dir("every-c"));
    let s = open(&d.log(), 32); let mut want = vec![];
    add(&s, &mut want, &[10]); s.inner.flush_behind().unwrap();
    for pads in [&[5][..], &[300, 1, 40], &[0], &[700]] { add(&s, &mut want, pads); }
    let now = disk(&s); assert!(now.synced > 0 && now.synced < now.log.len());
    // the log: nothing of it past the last sync is sure
    for n in now.synced..=now.log.len() { assert_eq!(after(&c, &now.log[..n], &now.jrn), want, "log cut at {n}"); }
    // the journal: one more commit, not answered yet, of which the disk has the first n bytes, or only those from n on
    let acked = want.clone(); add(&s, &mut want, &[90, 4300]);
    let then = disk(&s);
    let at = now.jrn.iter().zip(&then.jrn).position(|(a, b)| a != b).unwrap() / BLOCK * BLOCK;
    let end = at + now.jrn[at..].iter().zip(&then.jrn[at..]).rposition(|(a, b)| a != b).unwrap() + 1;
    for n in at..=end {
        for front in [true, false] {
            let mut j = now.jrn.clone();
            if front { j[at..n].copy_from_slice(&then.jrn[at..n]) } else { j[n..end].copy_from_slice(&then.jrn[n..end]) }
            let whole = j[at..end] == then.jrn[at..end];
            let got = after(&c, &now.log[..now.synced], &j);
            assert_eq!(got, if whole { &want[..] } else { &acked[..] }, "journal cut at {n}, front {front}");
        }
    }
    // the same commit's bytes in the log, cut anywhere, with no record of it: whole lines of it may show, never a part of one
    for n in now.log.len()..=then.log.len() {
        let got = after(&c, &then.log[..n], &now.jrn);
        assert!(got.len() >= acked.len() && want.starts_with(&got), "log cut at {n}");
    }
}

#[test]
fn pages_the_disk_never_got_are_filled_from_the_journal() {
    let (d, c) = (dir("holes"), dir("holes-c"));
    let s = open(&d.log(), 64); let mut want = vec![];
    add(&s, &mut want, &[100]); s.inner.flush_behind().unwrap();
    for _ in 0..5 { add(&s, &mut want, &[3000, 200, 1500]); }
    let now = disk(&s); let pages = now.log.len().div_ceil(BLOCK); assert!(pages <= 8);
    for lost in 0u32..1 << pages {
        let mut log = now.log.clone();
        for p in 0..pages { if lost >> p & 1 == 1 { let (a, b) = ((p * BLOCK).max(now.synced), ((p + 1) * BLOCK).min(log.len())); log[a..b].fill(0); } }
        assert_eq!(after(&c, &log, &now.jrn), want, "pages {lost:b}");
    }
}

#[test]
fn a_torn_commit_over_the_oldest_record_does_not_hide_the_newer_ones() {
    let (d, c) = (dir("over"), dir("over-c")); let s = open(&d.log(), 8); let mut want = vec![];
    for i in 0..7 { add(&s, &mut want, &[100 + i]); if i == 2 { s.inner.flush_behind().unwrap(); let n = s.inner.flush.synced(); s.inner.flush.moved(n); } }
    // the newest whole record must not know of a later sync than the first ones did
    let (d2, c2) = (dir("over2"), dir("over2-c")); let t = open(&d2.log(), 8); let mut w2 = vec![];
    for i in 0..7 { add(&t, &mut w2, &[100 + i]); }
    { let file = File::open(d2.log()).unwrap(); let third = std::fs::read(d2.log()).unwrap().iter().enumerate().filter(|(_, x)| **x == b'\n').nth(2).unwrap().0 as u64 + 1; t.inner.flush.to(&file, t.inner.flush.gen(), third, false, &t.inner.faults).unwrap(); }
    for (s, c, want) in [(&s, &c, &mut want), (&t, &c2, &mut w2)] {
        let (was, acked) = (disk(s), want.clone()); add(s, want, &[500]); assert!(live(s)); let now = disk(s);
        for n in [9, 40, 72, 200] { let mut j = was.jrn.clone(); j[BLOCK..BLOCK + n].copy_from_slice(&now.jrn[BLOCK..BLOCK + n]); assert_ne!(j, now.jrn); assert_eq!(after(c, &was.log[..was.synced], &j), acked, "{n} bytes"); }
    }
}

#[test]
fn many_laps_cut_at_random() {
    for seed in 1..=60u64 {
        let (d, c) = (dir("laps"), dir("laps-c")); let mut r = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15));
        let s = open(&d.log(), 16 + seed % 20); let mut want = vec![];
        for step in 0..120 {
            let pads: Vec<usize> = (0..1 + r.n(3)).map(|_| { let big = r.n(9) == 0; r.n(if big { 30_000 } else { 2500 }) }).collect();
            let (was, acked) = (disk(&s), want.clone());
            add(&s, &mut want, &pads);
            if r.n(4) == 0 { s.inner.flush_behind().unwrap(); }
            if step % 4 != 0 { continue }
            let now = disk(&s);
            let cut = |r: &mut Rng, d: &Disk| { let mut l = d.log[..d.synced + r.n(d.log.len() - d.synced + 1)].to_vec(); for p in d.synced / BLOCK..l.len().div_ceil(BLOCK) { if r.n(3) == 0 { let (a, b) = ((p * BLOCK).max(d.synced), ((p + 1) * BLOCK).min(l.len())); l[a..b].fill(0); } } l };
            let l = cut(&mut r, &now); assert_eq!(after(&c, &l, &now.jrn), want, "seed {seed} step {step}");
            // the commit in flight: some of its sectors, in any order
            let mut j = was.jrn.clone();
            for k in 0..j.len() / 512 { let x = k * 512..(k + 1) * 512; if r.n(2) == 0 { j[x.clone()].copy_from_slice(&now.jrn[x]); } }
            let l = cut(&mut r, &was); let got = after(&c, &l, &j);
            assert!(got == acked || got == want, "seed {seed} step {step}: {} lines, {} acknowledged, {} written", got.len(), acked.len(), want.len());
        }
        assert!(live(&s), "no commit gave the journal up"); assert_eq!(s.all(), want);
    }
}

#[test]
fn a_failed_journal_falls_back_to_the_log() {
    let d = dir("jfail"); let s = open(&d.log(), 32); let mut want = vec![];
    add(&s, &mut want, &[10, 20]);
    s.inner.faults.set(Faults::JOURNAL); add(&s, &mut want, &[30]);
    assert_eq!(s.inner.flush.synced(), std::fs::metadata(d.log()).unwrap().len(), "the log itself was synced");
    add(&s, &mut want, &[40]); assert!(!live(&s) && !path_of(&d.log()).exists());
    assert_eq!(Store::open(&d.log()).unwrap().all(), want);
}

#[test]
fn a_commit_neither_file_took_is_refused_and_does_not_come_back() {
    let (d, c) = (dir("bothfail"), dir("bothfail-c")); let s = open(&d.log(), 32); let mut want = vec![];
    add(&s, &mut want, &[10, 20]); let before = disk(&s);
    s.inner.faults.set(Faults::JOURNAL | Faults::LOG); stuck::set(&d.log(), stuck::SYNC, 5, 0);
    for _ in 0..3 { assert!(s.append("{\"refused\":1}").is_err()); }
    assert_eq!(s.all(), want); assert_eq!(std::fs::read(d.log()).unwrap(), before.log, "cut back");
    assert_eq!(after(&c, &before.log[..before.synced], &std::fs::read(path_of(&d.log())).unwrap()), want, "the journal stays until the log is synced");
    s.inner.faults.set(0); stuck::clear(&d.log()); add(&s, &mut want, &[5]);
    assert!(!path_of(&d.log()).exists()); assert_eq!(s.all(), want); assert_eq!(Store::open(&d.log()).unwrap().all(), want);
}

#[test]
fn a_record_of_a_refused_commit_goes_before_the_next_write() {
    // the record reached the disk, what came after it failed: as in `append_mirror_batch`
    let (d, c) = (dir("refused"), dir("refused-c")); let s = open(&d.log(), 32); let mut want = vec![]; add(&s, &mut want, &[10]);
    s.inner.faults.set(Faults::REMOVE);
    assert!(s.append_checked(&["{\"refused\":1}"], || anyhow::bail!("no")).is_err());
    assert!(path_of(&d.log()).exists()); assert!(s.append("{\"next\":1}").is_err(), "nothing is written while the record stands");
    assert_eq!(s.all(), want);
    s.inner.faults.set(0); add(&s, &mut want, &[7]); assert!(!path_of(&d.log()).exists());
    assert_eq!(Store::open(&d.log()).unwrap().all(), want); drop(c);
    // and too big for the journal: the log alone had it
    let d = dir("refused-big"); let s = open(&d.log(), 8); let mut want = vec![]; add(&s, &mut want, &[10]);
    assert!(s.append_checked(&[&line(9, 20_000)], || anyhow::bail!("no")).is_err());
    assert!(s.inner.flush.synced() <= s.inner.w.lock().unwrap().size); add(&s, &mut want, &[7]); assert_eq!(Store::open(&d.log()).unwrap().all(), want);
    let (items, events) = (dir("mirror-i"), dir("mirror-e")); let (a, b) = (open(&items.log(), 8), open(&events.log(), 8));
    a.append_mirror_batch(&["{\"a\":1}"], &b, &["{\"b\":1}"]).unwrap(); b.inner.faults.set(Faults::JOURNAL | Faults::LOG);
    assert!(a.append_mirror_batch(&["{\"a\":2}"], &b, &["{\"b\":2}"]).is_err()); b.inner.faults.set(0);
    a.append_mirror_batch(&["{\"a\":3}"], &b, &["{\"b\":3}"]).unwrap();
    assert_eq!(Store::open(&items.log()).unwrap().all(), ["{\"a\":1}", "{\"a\":3}"]); assert_eq!(Store::open(&events.log()).unwrap().all(), ["{\"b\":1}", "{\"b\":3}"]);
}

#[test]
fn what_a_failed_sync_of_the_log_dropped_is_read_from_the_journal_and_written_again() {
    let (d, c) = (dir("lost"), dir("lost-c")); let s = open(&d.log(), 32); let mut want = vec![];
    add(&s, &mut want, &[10]); s.inner.flush_behind().unwrap(); add(&s, &mut want, &[3000, 20]); for i in 0..RECENT_LINES { add(&s, &mut want, &[i]); }
    s.inner.faults.set(Faults::LOG); stuck::set(&d.log(), stuck::SYNC, crate::plat::errno::ENOSPC, 0); assert!(s.inner.flush_behind().is_err());
    // the kernel gave those pages up
    let now = disk(&s); { let f = OpenOptions::new().write(true).open(d.log()).unwrap(); f.write_all_at(&vec![0; now.log.len() - now.synced], now.synced as u64).unwrap(); }
    assert_eq!(s.all(), want); assert_eq!(s.get(1).unwrap(), want[1]); assert_eq!(s.get_many(&[2, 0, 1]).unwrap(), [&want[2][..], &want[0], &want[1]]);
    assert_eq!(after(&c, &now.log[..now.synced], &now.jrn), want);
    // as without a journal: the log cannot be synced, so no commit is taken
    for _ in 0..3 { assert!(s.append("{\"refused\":1}").is_err()); assert!(s.inner.flush_behind().is_err()); assert_eq!(s.all(), want); }
    s.inner.faults.set(0); stuck::clear(&d.log()); s.inner.flush_behind().unwrap();
    assert!(!path_of(&d.log()).exists()); assert_eq!(s.inner.flush.synced(), std::fs::metadata(d.log()).unwrap().len());
    assert_eq!(std::fs::read_to_string(d.log()).unwrap().lines().collect::<Vec<_>>(), want);
    add(&s, &mut want, &[11]); s.settle().unwrap(); assert_eq!(Store::open(&d.log()).unwrap().all(), want);
    // and a new journal once commits went well for a while
    let s = open(&d.log(), 32); s.inner.faults.set(Faults::LOG); add(&s, &mut want, &[1]); assert!(s.inner.flush_behind().is_err()); s.inner.faults.set(0);
    for _ in 0..journal::WARM { add(&s, &mut want, &[1]); assert!(!live(&s)); } s.inner.flush_behind().unwrap(); assert!(live(&s)); add(&s, &mut want, &[1]); assert_eq!(s.all(), want);
}

#[test]
fn a_full_journal_syncs_the_log_itself() {
    let d = dir("full"); let s = open(&d.log(), 8); let mut want = vec![];
    for i in 0..50 { add(&s, &mut want, &[if i % 7 == 0 { 20_000 } else { 100 }]); }
    assert!(live(&s)); let now = disk(&s); let c = dir("full-c"); assert_eq!(after(&c, &now.log[..now.synced], &now.jrn), want);
}

#[test]
fn a_journal_of_another_log_is_kept_and_not_used() {
    let (a, b) = (dir("foreign-a"), dir("foreign-b")); let (sa, sb) = (open(&a.log(), 32), open(&b.log(), 32)); let (mut wa, mut wb) = (vec![], vec![]);
    add(&sa, &mut wa, &[10, 500]); add(&sb, &mut wb, &[11, 700, 9000]);
    for s in [&sa, &sb] { s.inner.flush_behind().unwrap(); }
    add(&sa, &mut wa, &[40]); add(&sb, &mut wb, &[50]);
    let (da, db) = (disk(&sa), disk(&sb));
    let c = dir("foreign-c"); let p = c.log();
    let mut old = da.log[..da.synced / 2].to_vec(); old.truncate(old.iter().rposition(|x| *x == b'\n').map_or(0, |n| n + 1));
    for (log, jrn, what) in [(&da.log, &db.jrn, "another home's"), (&db.log, &da.jrn, "another home's, longer"), (&old, &da.jrn, "an older copy of the log"), (&vec![], &da.jrn, "no log")] {
        std::fs::write(&p, log).unwrap(); std::fs::write(path_of(&p), jrn).unwrap();
        let s = Store::open(&p).unwrap(); let n = log.iter().filter(|x| **x == b'\n').count();
        assert_eq!((s.len(), &std::fs::read(&p).unwrap()), (n, log), "{what}"); assert!(!path_of(&p).exists()); assert_eq!(&std::fs::read(aside_of(&p)).unwrap(), jrn);
    }
    // a header this build does not know, and one never finished
    std::fs::write(&p, &da.log).unwrap(); let mut j = da.jrn.clone(); j[6] = b'2'; std::fs::write(path_of(&p), &j).unwrap(); std::fs::remove_file(aside_of(&p)).unwrap();
    assert_eq!(Store::open(&p).unwrap().all(), wa); assert!(aside_of(&p).exists());
    assert_eq!({ std::fs::remove_file(aside_of(&p)).unwrap(); after(&c, &da.log, &[0; 100]) }, wa);
    // the log copied alone
    std::fs::write(&p, &da.log).unwrap(); assert_eq!(Store::open(&p).unwrap().all(), wa);
}

#[test]
fn an_older_build_that_wrote_after_an_unclean_end() {
    let d = dir("older"); let s = open(&d.log(), 32); let mut want = vec![]; add(&s, &mut want, &[10]); s.inner.flush_behind().unwrap(); add(&s, &mut want, &[20]); add(&s, &mut want, &[30]); let now = disk(&s);
    let c = dir("older-c"); let p = c.log(); let old = "{\"old\":1}";
    let older = |log: &[u8]| { let mut l = log.to_vec(); if l.last() != Some(&b'\n') { l.push(b'\n'); } l.extend_from_slice(old.as_bytes()); l.push(b'\n'); l };
    // the hub was killed: the log was whole, and both writers' lines stay
    let mut both = want.clone(); both.push(old.into()); assert_eq!(after(&c, &older(&now.log), &now.jrn), both);
    // the power went, and the older build wrote where the lost lines were: its lines stay, the journal is kept aside
    // (only the last newline missing: the older build's repair puts that very byte back, and the log is whole)
    assert_eq!(after(&c, &older(&now.log[..now.log.len() - 1]), &now.jrn), both);
    for n in now.synced..now.log.len() - 1 {
        let log = older(&now.log[..n]); std::fs::write(&p, &log).unwrap(); std::fs::write(path_of(&p), &now.jrn).unwrap();
        let got = Store::open(&p).unwrap().all(); assert_eq!(got.last().unwrap(), old, "cut at {n}"); assert_eq!(std::fs::read(&p).unwrap(), log);
        assert_eq!(std::fs::read(aside_of(&p)).unwrap(), now.jrn); std::fs::remove_file(aside_of(&p)).unwrap();
    }
}

#[test]
fn a_read_only_store_writes_nothing_and_never_misses_a_commit() {
    let ro = |p: &Path| Store::open_read_only(p, &crate::ckpt::dir(p), std::time::Duration::ZERO);
    let d = dir("ro"); let s = open(&d.log(), 32); let mut want = vec![]; add(&s, &mut want, &[10]); s.inner.flush_behind().unwrap(); add(&s, &mut want, &[20, 30]);
    assert_eq!(ro(&d.log()).unwrap().all(), want, "beside a hub that is alive"); let now = disk(&s);
    let c = dir("ro-c"); let p = c.log(); std::fs::write(&p, &now.log[..now.synced]).unwrap(); std::fs::write(path_of(&p), &now.jrn).unwrap();
    assert_eq!(ro(&p).unwrap().all(), want, "what only the journal has"); assert_eq!((std::fs::read(&p).unwrap(), std::fs::read(path_of(&p)).unwrap()), (now.log[..now.synced].to_vec(), now.jrn.clone())); assert_eq!(std::fs::read_dir(&c.0).unwrap().count(), 2);
    drop(Store::open(&p).unwrap()); assert_eq!(ro(&p).unwrap().all(), want);
}

#[test]
fn another_store_on_a_log_in_use_leaves_its_journal_alone() {
    let d = dir("two"); let s = open(&d.log(), 32); let mut want = vec![]; add(&s, &mut want, &[10]);
    let t = Store::open_as(&d.log(), |_| Some((32, 0))).unwrap(); assert!(!live(&t)); assert_eq!(t.all(), want); drop(t);
    assert!(path_of(&d.log()).exists() && live(&s)); add(&s, &mut want, &[20]); let now = disk(&s); assert_eq!(after(&dir("two-c"), &now.log[..now.synced], &now.jrn), want);
}

#[test]
fn a_clean_stop_leaves_the_log_alone_and_whole() {
    let d = dir("clean"); let s = open(&d.log(), 32); let mut want = vec![]; add(&s, &mut want, &[10]);
    s.settle().unwrap(); assert!(!path_of(&d.log()).exists()); assert_eq!(s.inner.flush.synced(), std::fs::metadata(d.log()).unwrap().len());
    add(&s, &mut want, &[20]); s.settle().unwrap(); assert_eq!(s.all(), want); drop(s);
    let s = open(&d.log(), 32); add(&s, &mut want, &[30]); drop(s);
    assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 1); assert_eq!(std::fs::read_to_string(d.log()).unwrap().lines().collect::<Vec<_>>(), want);
}

#[test]
fn the_log_is_synced_behind_the_commits() {
    let d = dir("behind"); let s = Store::open_as(&d.log(), |_| Some((32, 0))).unwrap(); s.append("{\"a\":1}").unwrap();
    let t = std::time::Instant::now(); let size = std::fs::metadata(d.log()).unwrap().len();
    while s.inner.flush.synced() < size { assert!(t.elapsed().as_secs() < 30); std::thread::sleep(std::time::Duration::from_millis(20)); }
    let weak = Arc::downgrade(&s.inner); drop(s); let t = std::time::Instant::now();
    while weak.strong_count() > 0 { assert!(t.elapsed().as_secs() < 30); std::thread::sleep(std::time::Duration::from_millis(5)); }
    assert!(!path_of(&d.log()).exists());
}

#[test]
fn the_journal_is_made_behind_the_first_commits() {
    let d = dir("warm"); let s = Store::open_as(&d.log(), |_| Some((32, 5))).unwrap(); let mut want = vec![];
    for _ in 0..4 { add(&s, &mut want, &[10]); } assert!(!live(&s) && !path_of(&d.log()).exists(), "a store that hardly writes has none");
    add(&s, &mut want, &[10]); let t = std::time::Instant::now();
    while !live(&s) { assert!(t.elapsed().as_secs() < 30); add(&s, &mut want, &[20]); std::thread::sleep(std::time::Duration::from_millis(1)); }
    s.inner.bell.stop(); for i in 0..9 { add(&s, &mut want, &[30 + i]); let now = disk(&s); assert_eq!(after(&dir("warm-c"), &now.log[..now.synced], &now.jrn), want); }
    assert_eq!(s.all(), want); drop(s); assert_eq!(Store::open(&d.log()).unwrap().all(), want);
    // stopped before its turn came: none is made afterwards
    let s = Store::open_as(&d.log(), |_| Some((32, 1))).unwrap(); s.settle().unwrap(); add(&s, &mut want, &[1]); s.inner.start_journal(); assert!(!live(&s) && !path_of(&d.log()).exists());
    // the log cannot be synced just then: no journal, no commit lost
    let s2 = dir("warm-2"); let s = Store::open_as(&s2.log(), |_| Some((32, 1))).unwrap(); s.inner.bell.stop(); s.append("{\"a\":1}").unwrap(); s.inner.w.lock().unwrap().rollback = true; s.inner.start_journal();
    assert!(!live(&s) && !path_of(&s2.log()).exists()); s.append("{\"a\":2}").unwrap(); assert_eq!(s.len(), 2);
}

fn copy(from: &Path, to: &Path) { std::fs::create_dir_all(to).unwrap(); for e in std::fs::read_dir(from).unwrap().flatten() { let t = to.join(e.file_name()); if e.path().is_dir() { copy(&e.path(), &t) } else { std::fs::copy(e.path(), t).unwrap(); } } }
#[test]
fn a_cutover_cut_anywhere_keeps_every_line() {
    let cfg = CompactConfig { trigger_bytes: 8 << 10, hot_target_bytes: 4 << 10, segment_bytes: 6 << 10, frame_bytes: 2 << 10, min_archive_bytes: 2 << 10, first_wait_secs: 0 };
    for cp in [None, Some(CrashPoint::AfterSegmentsBeforePending), Some(CrashPoint::AfterPendingBeforeHotSwap), Some(CrashPoint::FailStepARename), Some(CrashPoint::AfterHotSwapBeforeManifestSwap), Some(CrashPoint::AfterManifestSwapBeforePendingRemove), Some(CrashPoint::FailReopen)] {
        let d = dir("cut"); let s = open(&d.log(), 64); let mut want = vec![];
        for _ in 0..60 { add(&s, &mut want, &[150, 90]); }
        assert_eq!(s.compact_with_fault(&cfg, cp).is_err(), cp.is_some(), "{cp:?}");
        let power = |s: &Store, want: &[String], what: &str| {
            let c = dir("cut-c"); copy(&d.0, &c.0); let p = c.log(); let log = std::fs::read(&p).unwrap();
            std::fs::write(&p, &log[..s.inner.flush.synced() as usize]).unwrap();
            assert_eq!(Store::open(&p).unwrap().all(), want, "{cp:?} {what}"); assert!(!aside_of(&p).exists(), "{cp:?} {what}");
        };
        power(&s, &want, "at the cut");
        if cp == Some(CrashPoint::AfterPendingBeforeHotSwap) { continue } // only a dead process stops there
        for i in 0..20 { add(&s, &mut want, &[200]); power(&s, &want, &format!("{i} commits later")); }
        assert!(live(&s)); assert_eq!(s.all(), want);
        s.compact(&cfg).unwrap(); add(&s, &mut want, &[1]); power(&s, &want, "after the next one"); drop(s);
        assert_eq!(Store::open(&d.log()).unwrap().all(), want);
    }
}

#[test]
fn a_cutover_waits_until_the_journal_can_be_emptied() {
    let cfg = CompactConfig { trigger_bytes: 1, hot_target_bytes: 2000, segment_bytes: 4096, frame_bytes: 1024, min_archive_bytes: 1, first_wait_secs: 0 };
    for bits in [Faults::LOG, Faults::JOURNAL | Faults::REMOVE] {
        let d = dir("cutfail"); let s = open(&d.log(), 64); let mut want = vec![]; for _ in 0..40 { add(&s, &mut want, &[150]); }
        s.inner.faults.set(bits); stuck::set(&d.log(), stuck::SYNC, 5, 0);
        for _ in 0..2 { assert!(s.compact(&cfg).is_err()); assert!(s.append("{}").is_err()); assert_eq!(s.archived_lines(), 0); assert_eq!(s.all(), want); assert!(path_of(&d.log()).exists()); }
        s.inner.faults.set(0); stuck::clear(&d.log()); add(&s, &mut want, &[1]); assert!(s.compact(&cfg).unwrap().compacted); add(&s, &mut want, &[2]); assert_eq!(s.all(), want); drop(s); assert_eq!(Store::open(&d.log()).unwrap().all(), want);
    }
}

/// No room for the journal: the store works as it did without one.
#[cfg(unix)]
#[test]
fn a_disk_with_no_room_for_the_journal() {
    if !short_write::child() { return }
    let d = dir("noroom"); let _l = short_write::limit(64 << 10);
    let s = Store::open_as(&d.log(), |_| Some((64, 0))).unwrap(); assert!(!live(&s) && !path_of(&d.log()).exists());
    s.append("{\"a\":1}").unwrap(); assert_eq!(Store::open(&d.log()).unwrap().len(), 1);
}
/// Nor for the log: the commit is refused, and the journal goes on once there is room.
#[cfg(unix)]
#[test]
fn a_disk_that_is_full_refuses_the_commit_alone() {
    if !short_write::child() { return }
    let d = dir("nolog"); let s = open(&d.log(), 32); let mut want = vec![]; add(&s, &mut want, &[100]);
    { let _l = short_write::limit(std::fs::metadata(d.log()).unwrap().len() + 50); assert!(s.append(&line(1, 500)).is_err()); }
    assert!(live(&s)); add(&s, &mut want, &[200]); let now = disk(&s); assert_eq!(after(&dir("nolog-c"), &now.log[..now.synced], &now.jrn), want);
}

/// Before and after on one disk: `BACKPLANE_LOG_JOURNAL=1 BP_JOURNAL_BENCH=<folder on it> [BP_JOURNAL_BENCH_SECS=40] cargo test journal_bench -- --ignored --nocapture`. Turns of 2 s, so neither side meets the other's syncs.
#[test]
#[ignore]
fn journal_bench() {
    let base = PathBuf::from(std::env::var("BP_JOURNAL_BENCH").unwrap()); let secs: u64 = std::env::var("BP_JOURNAL_BENCH_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(40);
    let d = Dir(base.join(format!("bpt-journal-bench-{}", std::process::id()))); std::fs::create_dir_all(d.0.join("a")).unwrap(); std::fs::create_dir_all(d.0.join("b")).unwrap();
    let (a, b) = (Store::open(&d.0.join("a/events.jsonl")).unwrap(), Store::open_as(&d.0.join("b/events.jsonl"), |f| journal::wanted(&d.0.join("b/events.jsonl"), f).map(|w| (w.0, 0))).unwrap()); assert!(live(&b), "not on ext4, or not run with BACKPLANE_LOG_JOURNAL=1?");
    let (mut t, mut r) = ([vec![], vec![]], Rng(std::process::id() as u64 + 1)); let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut side = r.n(2);
    while std::time::Instant::now() < end {
        let s = [&a, &b][side]; let turn = std::time::Instant::now();
        while turn.elapsed().as_secs() < 2 {
            let l: Vec<String> = (0..1 + r.n(3)).map(|i| line(i, 300 + r.n(1500))).collect(); let l: Vec<&str> = l.iter().map(String::as_str).collect();
            let at = std::time::Instant::now(); s.append_many(&l).unwrap(); t[side].push(at.elapsed().as_secs_f64() * 1e3);
            std::thread::sleep(std::time::Duration::from_millis(r.n(10) as u64));
        }
        // what one side left to sync is not the other's to wait for
        s.inner.flush_behind().unwrap(); side = 1 - side;
    }
    for (name, v) in ["before", "after "].iter().zip(&mut t) { v.sort_by(f64::total_cmp); let q = |p: f64| v[((v.len() - 1) as f64 * p) as usize]; println!("BENCH {name} n={} p50 {:.2} p95 {:.2} p99 {:.2} max {:.1} ms", v.len(), q(0.5), q(0.95), q(0.99), q(1.0)); }
}
