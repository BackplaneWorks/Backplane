//! The hub's Rust heap on Linux x64 (glibc): jemalloc. glibc's malloc with two arenas (`tune_allocator`) kept memory low, but every thread of the hub waited
//! in line for the same two locks. jemalloc gives each thread a cache of its own, and gives memory back within a second.
//! C code in this process stays on glibc's malloc, and so does everything in the helper runs of this program (`--sandbox-exec`, `--prefold`, `--mcp-stdio`, ...):
//! they are short, and one that restricts itself must have no thread it did not make.
//! Which of the two it is gets decided once, before main, and holds for the life of the process: a block goes back to the allocator it came from.
//! `BACKPLANE_ALLOCATOR=system` is the way back without a new build; `=jemalloc` gives it to any run of the program, the test runs too.
//! Safe mode (`BACKPLANE_SAFE=1`, what the guard starts a hub with that keeps dying) is on glibc: were jemalloc ever the reason, that start comes up without it.
//! Not on arm64: not measured there, and jemalloc is built for one page size, while arm64 kernels have pages of 4, 16 or 64 KB.
use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use tikv_jemallocator::Jemalloc;

const UNDECIDED: u8 = 0;
const SYSTEM: u8 = 1;
const JEMALLOC: u8 = 2;
static WHICH: AtomicU8 = AtomicU8::new(UNDECIDED);

struct Heap;
#[global_allocator]
static HEAP: Heap = Heap;

/// Two arenas (more held more memory and were no faster); free pages go back after a second, by a thread of jemalloc's own (`begin`).
/// `_RJEM_MALLOC_CONF` in the environment overrides these.
static SETTINGS: &CStr = c"narenas:2,dirty_decay_ms:1000,muzzy_decay_ms:0,max_background_threads:1";
/// jemalloc's `malloc_conf`. jemalloc reads it as the program is loaded, in every run of it, whoever serves the heap: so nothing here may start a thread.
#[export_name = "_rjem_malloc_conf"]
static CONF: Option<&'static c_char> = Some(unsafe { &*SETTINGS.as_ptr() });

/// glibc calls this before main, with main's own arguments.
#[used]
#[link_section = ".init_array"]
static DECIDE: extern "C" fn(c_int, *const *const c_char) = {
    extern "C" fn decide(n: c_int, v: *const *const c_char) {
        let arg = |i: usize| unsafe { CStr::from_ptr(*v.add(i)) };
        let env = |k: &CStr| unsafe { let p = libc::getenv(k.as_ptr()); (!p.is_null()).then(|| CStr::from_ptr(p)) };
        settle(choose((1..n.max(1) as usize).map(arg), env(c"BACKPLANE_ALLOCATOR"), env(c"BACKPLANE_SAFE")));
    }
    decide
};

/// jemalloc for the hub itself (`--home DIR --port N`, which no helper run has both of).
/// `said`: BACKPLANE_ALLOCATOR, which goes first. `safe`: BACKPLANE_SAFE, on when it is "1" (guard.rs `safe`).
fn choose<'a>(args: impl Iterator<Item = &'a CStr>, said: Option<&CStr>, safe: Option<&CStr>) -> u8 {
    if said == Some(c"system") { return SYSTEM }
    if said == Some(c"jemalloc") { return JEMALLOC }
    if safe == Some(c"1") { return SYSTEM }
    let (mut home, mut port) = (false, false);
    for a in args { home |= a == c"--home"; port |= a == c"--port"; }
    if home && port { JEMALLOC } else { SYSTEM }
}

/// The first decision stays, whoever made it.
#[cold]
fn settle(want: u8) -> u8 { match WHICH.compare_exchange(UNDECIDED, want, Relaxed, Relaxed) { Ok(_) => want, Err(was) => was } }

#[inline(always)]
fn je() -> bool { match WHICH.load(Relaxed) { UNDECIDED => settle(SYSTEM) == JEMALLOC, w => w == JEMALLOC } }

extern "C" { #[link_name = "_rjem_mallctl"] fn mallctl(name: *const c_char, old: *mut c_void, len: *mut usize, new: *mut c_void, n: usize) -> c_int; }

/// Starts the thread that gives free pages back: jemalloc does it on its own only while the program keeps allocating, so a hub that goes quiet would
/// keep them. Only the hub itself comes to call this (`run`), never a helper run.
pub fn begin() {
    if !je() { return }
    let mut on = true;
    let e = unsafe { mallctl(c"background_thread".as_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), (&mut on as *mut bool).cast(), size_of::<bool>()) };
    if e != 0 { eprintln!("backplane-hub: jemalloc's own thread did not start ({}): freed memory goes back only while the hub works", std::io::Error::from_raw_os_error(e)); }
}

pub fn name() -> &'static str { if je() { "jemalloc" } else { "the system's" } }

// Never inlined: with link-time optimisation the choice was copied to every place that allocates, 10 MB of code.
unsafe impl GlobalAlloc for Heap {
    #[inline(never)] unsafe fn alloc(&self, l: Layout) -> *mut u8 { if je() { Jemalloc.alloc(l) } else { System.alloc(l) } }
    #[inline(never)] unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 { if je() { Jemalloc.alloc_zeroed(l) } else { System.alloc_zeroed(l) } }
    #[inline(never)] unsafe fn dealloc(&self, p: *mut u8, l: Layout) { if je() { Jemalloc.dealloc(p, l) } else { System.dealloc(p, l) } }
    #[inline(never)] unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 { if je() { Jemalloc.realloc(p, l, n) } else { System.realloc(p, l, n) } }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picks(args: &[&CStr], said: Option<&CStr>) -> u8 { choose(args.iter().copied(), said, None) }

    #[test]
    fn only_the_hub_itself_gets_jemalloc() {
        let hub = [c"--home", c"/h", c"--port", c"3799", c"--no-tailscale", c"--foreground"];
        assert_eq!(picks(&hub, None), JEMALLOC);
        assert_eq!(picks(&hub, Some(c"anything else")), JEMALLOC);
        assert_eq!(picks(&hub, Some(c"system")), SYSTEM);
        assert_eq!(picks(&[], Some(c"jemalloc")), JEMALLOC);
        let safe = |said, safe| choose(hub.iter().copied(), said, Some(safe));
        assert_eq!(safe(None, c"1"), SYSTEM);
        assert_eq!(safe(Some(c"jemalloc"), c"1"), JEMALLOC);
        for off in [c"0", c""] { assert_eq!(safe(None, off), JEMALLOC, "{off:?}"); }
        for helper in [&[c"--prefold", c"--home", c"/h", c"--check"][..], &[c"--sandbox-exec", c"job", c"--", c"claude"], &[c"--mcp-stdio"], &[c"--agent-reaper"], &[c"--render", c"a.step"], &[]] {
            assert_eq!(picks(helper, None), SYSTEM, "{helper:?}");
        }
    }

    /// The decision is made before main, and the settings are the ones jemalloc really runs with: a misspelt one it only complains about.
    #[test]
    fn decided_before_main_and_the_settings_hold() {
        fn read<T: Default>(name: &CStr) -> T {
            let (mut v, mut n) = (T::default(), size_of::<T>());
            assert_eq!(unsafe { mallctl(name.as_ptr(), (&mut v as *mut T).cast(), &mut n, std::ptr::null_mut(), 0) }, 0, "{name:?}");
            v
        }
        let forced = std::env::var_os("BACKPLANE_ALLOCATOR").is_some_and(|v| v == "jemalloc");
        assert_eq!(WHICH.load(Relaxed), if forced { JEMALLOC } else { SYSTEM }, "a test run is not a hub");
        assert_eq!(read::<libc::c_uint>(c"opt.narenas"), 2);
        assert_eq!(read::<isize>(c"opt.dirty_decay_ms"), 1000);
        assert_eq!(read::<isize>(c"opt.muzzy_decay_ms"), 0);
        assert!(!read::<bool>(c"background_thread"), "a run that is not the hub has a thread of jemalloc's");
        assert_eq!(read::<usize>(c"opt.max_background_threads"), 1);
    }
}
