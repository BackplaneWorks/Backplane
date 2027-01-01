//! The program's own pages a draw needs, back in memory before it takes a lock (Linux).
//!
//! On a computer short of memory the kernel drops parts of a program's file it has not run for a while, and all the sooner when swap is full: nothing
//! else is left to take. The next draw then ran into them one page fault at a time, each a wait for the disk, most of them with the state's lock
//! held: 40 to 500 ms for a draw that computes for 3, and every commit waited with it (Jan 2027).
//! So each draw's faults are remembered, in pieces of 64 KB (what the kernel maps around one fault), and a later draw that finds some of those pieces
//! gone asks for them all at once, before it starts. It reads nothing a draw did not need before, and keeps nothing: the kernel may drop it all again.
//! Looked at once a second at most; what a look costs is in the tests' `a_look_is_cheap`.
use std::{fs::File, os::unix::fs::FileExt, sync::{atomic::{AtomicU64, Ordering::Relaxed}, Mutex, OnceLock}, time::Instant};

const PAGE: usize = 4096;
const PIECE: usize = 16 * PAGE;
const EVERY_MS: u64 = 1_000;
/// Since Linux 5.14; refused before that, and then the pages that were asked for come as they are needed.
const MADV_POPULATE_READ: libc::c_int = 22;

struct Program {
    /// this process's page table, as the kernel shows it
    map: File,
    /// the program's read-only parts (code, constants): address and length, in whole pieces as the kernel's faults have them (64 KB at 64 KB)
    parts: Vec<(usize, usize)>,
    /// per piece, over all parts in order: a draw has faulted it in
    needed: Mutex<Vec<bool>>,
    /// the program's disk faults at the last look: none since, and no draw can have needed something new
    faults: AtomicU64,
}
/// None where this cannot be known (no /proc, other page sizes): then nothing is done.
fn open() -> Option<Program> {
    if unsafe { libc::sysconf(libc::_SC_PAGESIZE) } != PAGE as libc::c_long { return None }
    let parts = parts(); if parts.is_empty() { return None }
    let map = File::open("/proc/self/pagemap").ok()?;
    let n = parts.iter().map(|p| p.1.div_ceil(PIECE)).sum();
    Some(Program { map, parts, needed: Mutex::new(vec![false; n]), faults: AtomicU64::new(u64::MAX) })
}
fn program() -> Option<&'static Program> { static P: OnceLock<Option<Program>> = OnceLock::new(); P.get_or_init(open).as_ref() }
/// The read-only loaded parts of the program itself: the first object the loader lists.
fn parts() -> Vec<(usize, usize)> {
    unsafe extern "C" fn first(i: *mut libc::dl_phdr_info, _: libc::size_t, out: *mut libc::c_void) -> libc::c_int {
        // SAFETY: the loader hands a valid object with `dlpi_phnum` headers, and `out` is the Vec below.
        let (i, out) = unsafe { (&*i, &mut *(out as *mut Vec<(usize, usize)>)) };
        for k in 0..i.dlpi_phnum as usize {
            let h = unsafe { &*i.dlpi_phdr.add(k) };
            if h.p_type != libc::PT_LOAD || h.p_flags & libc::PF_W != 0 || h.p_memsz == 0 { continue }
            let a = i.dlpi_addr as usize + h.p_vaddr as usize; let (from, to) = (a & !(PIECE - 1), (a + h.p_memsz as usize).next_multiple_of(PIECE));
            // (two parts may meet inside a piece: it is the first one's)
            let from = from.max(out.last().map_or(0, |p| p.0 + p.1)); if to > from { out.push((from, to - from)) }
        }
        1 // (no other object)
    }
    let mut v: Vec<(usize, usize)> = vec![];
    unsafe { libc::dl_iterate_phdr(Some(first), (&mut v as *mut Vec<(usize, usize)>).cast()); }
    v
}
impl Program {
    /// Per piece: whether any of it is mapped now. With `only`, the others are not looked at, and said to be mapped.
    fn mapped(&self, only: Option<&[bool]>) -> Option<Vec<bool>> {
        const NEAR: usize = 64; // pieces not asked for that are still cheaper to read over than to start again
        let (mut out, mut b, mut base) = (vec![], vec![], 0);
        for &(at, len) in &self.parts {
            let n = len / PIECE; out.resize(base + n, true); let want = |k: usize| only.is_none_or(|o| o[base + k]);
            let mut k = 0;
            while k < n {
                if !want(k) { k += 1; continue }
                let (from, mut to) = (k, k + 1); let mut j = k + 1;
                while j < n && j - to < NEAR { if want(j) { to = j + 1 } j += 1 }
                b.resize((to - from) * PIECE / PAGE * 8, 0u8); self.map.read_exact_at(&mut b, ((at + from * PIECE) / PAGE * 8) as u64).ok()?;
                for (i, p) in b.chunks_exact(PIECE / PAGE * 8).enumerate() { if want(from + i) { out[base + from + i] = p.chunks_exact(8).any(|e| e[7] & 0x80 != 0) } } // (bit 63: present)
                k = to;
            }
            base += n;
        }
        Some(out)
    }
    /// Asks for these pieces all at once, then waits for them.
    fn read(&self, want: &[bool]) {
        let mut runs: Vec<(usize, usize)> = vec![]; let mut k = 0;
        for &(at, len) in &self.parts {
            let mut joined = false;
            for off in (0..len).step_by(PIECE) {
                let w = want[k]; k += 1;
                if w { if joined { runs.last_mut().unwrap().1 += PIECE } else { runs.push((at + off, PIECE)) } }
                joined = w;
            }
        }
        // SAFETY: both only bring in pages of the program's own read-only mapping; a refusal leaves everything as it was.
        for advice in [libc::MADV_WILLNEED, MADV_POPULATE_READ] { for &(a, l) in &runs { unsafe { libc::madvise(a as *mut libc::c_void, l, advice); } } }
    }
}

/// Held over a draw: what it faults in is remembered when this goes.
pub struct Draw<'a>(Option<(&'a Program, Vec<bool>)>);
static LAST: AtomicU64 = AtomicU64::new(0);
/// Whether it is time to look again; one caller gets it.
fn due(last: &AtomicU64, now_ms: u64) -> bool { let l = last.load(Relaxed); now_ms >= l + EVERY_MS && last.compare_exchange(l, now_ms, Relaxed, Relaxed).is_ok() }
/// At the start of a draw, with no lock held.
pub fn draw() -> Draw<'static> {
    static T0: OnceLock<Instant> = OnceLock::new();
    if !due(&LAST, T0.get_or_init(Instant::now).elapsed().as_millis() as u64 + EVERY_MS) { return Draw(None) }
    program().map_or(Draw(None), look)
}
/// This program's page faults that read the disk, all its threads.
fn disk_faults() -> u64 { let mut u: libc::rusage = unsafe { std::mem::zeroed() }; unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u); } u.ru_majflt as u64 }
fn look(p: &Program) -> Draw<'_> {
    let needed = p.needed.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(have) = p.mapped(Some(&needed)) else { return Draw(None) };
    let gone: Vec<bool> = have.iter().map(|h| !h).collect(); let any = gone.contains(&true);
    if any { prof!("view.program_pages"); crate::present::screen::may_wait(|| p.read(&gone)) }
    // nothing was gone and nothing came from the disk since the last look: this draw has nothing to teach
    let f = disk_faults(); if p.faults.swap(f, Relaxed) == f && !any { return Draw(None) }
    Draw(p.mapped(None).map(|now| (p, now)))
}
impl Drop for Draw<'_> {
    fn drop(&mut self) {
        let Some((p, before)) = self.0.take() else { return }; let Some(now) = p.mapped(None) else { return };
        for ((n, b), a) in p.needed.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().zip(before).zip(now) { *n |= a && !b }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    /// The next draw looks, however soon it comes.
    #[allow(dead_code)]
    pub(crate) fn look_next() { LAST.store(0, Relaxed) }
    /// No draw looks until `look_next`.
    #[allow(dead_code)]
    pub(crate) fn no_look() { LAST.store(u64::MAX - EVERY_MS, Relaxed) }
    /// Bytes of the program that draws were seen to need.
    #[allow(dead_code)] // (read by the benchmark, which only a dev-profile build has)
    pub(crate) fn needed() -> usize { program().map_or(0, |p| p.needed.lock().unwrap().iter().filter(|n| **n).count() * PIECE) }

    #[test] fn what_a_draw_faulted_in_is_read_back_before_the_next() {
        let p = &open().expect("Linux has a page map"); // (its own memory of what was needed: other tests draw too)
        assert!(p.parts.iter().any(|(a, l)| (*a..a + l).contains(&(draw as *const () as usize))), "the code is in the parts");
        // a stretch of constants nothing else runs through while this test does
        static FAR: [u8; 8 * PIECE] = [7; 8 * PIECE];
        let at = (FAR.as_ptr() as usize).next_multiple_of(PIECE); let n = 4 * PIECE;
        let drop_it = || unsafe { libc::madvise(at as *mut _, n, 21 /* MADV_PAGEOUT */); libc::madvise(at as *mut _, n, libc::MADV_DONTNEED); };
        let mapped = || { let mut b = vec![0u8; n / PAGE * 8]; p.map.read_exact_at(&mut b, (at / PAGE * 8) as u64).unwrap(); b.chunks_exact(8).filter(|e| e[7] & 0x80 != 0).count() };
        drop_it(); assert_eq!(mapped(), 0);
        { let _d = look(p); for i in (0..n).step_by(PAGE) { std::hint::black_box(unsafe { std::ptr::read_volatile((at + i) as *const u8) }); } }
        drop_it(); assert_eq!(mapped(), 0);
        let _d = look(p); assert_eq!(mapped(), n / PAGE, "all of it is back before the draw");
    }
    #[test] fn one_look_a_second() {
        let last = AtomicU64::new(0); let yes: Vec<u64> = (0..5_000).step_by(100).filter(|t| due(&last, *t)).collect();
        assert_eq!(yes, [1_000, 2_000, 3_000, 4_000]);
    }
    #[test] #[ignore = "a measurement: run alone, in an optimized build"] fn a_look_is_cheap() {
        let p = &open().unwrap(); drop(look(p)); p.needed.lock().unwrap().iter_mut().enumerate().for_each(|(k, n)| *n = k / 8 % 8 == 0); drop(look(p)); drop(look(p)); let mut v: Vec<f64> = (0..500).map(|_| { let t = Instant::now(); drop(look(p)); t.elapsed().as_secs_f64() * 1e6 }).collect(); v.sort_by(f64::total_cmp);
        drop(look(p));
        println!("BENCH a look at {} MB of program: p50={:.0} p95={:.0} max={:.0} us", p.parts.iter().map(|p| p.1).sum::<usize>() >> 20, v[250], v[475], v[499]);
    }
}
