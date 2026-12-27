//! Linux, opt-in test binaries only. Run a single ignored workload in a fresh process.
//! Counts Rust GlobalAlloc requests including other threads, excluding allocator metadata,
//! C allocations and mmap. A successful realloc charges the new size as allocation traffic.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Meter;
#[global_allocator]
static METER: Meter = Meter;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static HIGH: AtomicUsize = AtomicUsize::new(0);
static REQUESTED: AtomicUsize = AtomicUsize::new(0);

fn charge(n: usize) {
    let live = LIVE.fetch_add(n, Relaxed) + n;
    HIGH.fetch_max(live, Relaxed);
}

unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            REQUESTED.fetch_add(layout.size(), Relaxed);
            charge(layout.size());
        }
        p
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            REQUESTED.fetch_add(layout.size(), Relaxed);
            charge(layout.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(p, layout) };
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, n: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, n) };
        if !q.is_null() {
            REQUESTED.fetch_add(n, Relaxed);
            if n >= layout.size() {
                charge(n - layout.size());
            } else {
                LIVE.fetch_sub(layout.size() - n, Relaxed);
            }
        }
        q
    }
}

#[cfg(test)]
pub struct Run {
    initial: usize,
    traffic: usize,
    start: std::time::Instant,
}

#[cfg(test)]
impl Run {
    pub fn start() -> Self {
        let initial = LIVE.load(Relaxed);
        HIGH.store(initial, Relaxed);
        Self {
            initial,
            traffic: REQUESTED.load(Relaxed),
            start: std::time::Instant::now(),
        }
    }
    pub fn sample(&self, phase: &str) -> usize {
        let live = LIVE.load(Relaxed);
        let retained = live.checked_sub(self.initial).unwrap();
        let peak = HIGH.load(Relaxed) - self.initial;
        let traffic = REQUESTED.load(Relaxed) - self.traffic;
        let elapsed = self.start.elapsed().as_micros();
        let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
        let bytes = |key: &str| {
            let line = rollup
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .unwrap();
            line.split_whitespace()
                .next()
                .unwrap()
                .parse::<usize>()
                .unwrap()
                * 1024
        };
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let field = |k: &str| status.lines().find_map(|s| s.strip_prefix(k))
            .and_then(|v| v.split_whitespace().next()?.parse::<usize>().ok()).unwrap() * 1024;
        let (pss, pss_anon, pss_file, dirty, hwm) = (bytes("Pss:"), bytes("Pss_Anon:"),
            bytes("Pss_File:"), bytes("Private_Dirty:"), field("VmHWM:"));
        let (rss_anon, rss_file, rss_shmem) = (field("RssAnon:"), field("RssFile:"), field("RssShmem:"));
        eprintln!("MEM {phase} initial={} retained={retained} peak={peak} requested={traffic} rss={} anon={} swap={} pss={pss} pss_anon={pss_anon} pss_file={pss_file} private_dirty={dirty} vm_hwm={hwm} rss_anon={rss_anon} rss_file={rss_file} rss_shmem={rss_shmem} elapsed_us={elapsed}",
            self.initial, bytes("Rss:"), bytes("Anonymous:"), bytes("Swap:"));
        retained
    }
}

pub fn live() -> usize {
    LIVE.load(Relaxed)
}
