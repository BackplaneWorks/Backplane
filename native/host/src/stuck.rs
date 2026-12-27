//! Slow or stuck: whether a start that is late (guard.rs `Late`) shows any sign of work. Its own signs are the log lines folded for it and the marks it passes; but it also reads and
//! copies files, parses checkpoints and waits for programs, which moves neither. So the kernel is asked about this process too: a thread that ran or waited for a CPU, one held in a
//! disk read, a program still running. They are the whole hub's, so they can only make a stuck start look slow, never a slow one stuck. Where they cannot be had (macOS, Windows, a
//! home on FUSE, whose held reads do not show) nothing is ever called stuck and the full time is waited, as before.
use std::{collections::HashMap, path::Path};

/// A thread that ran, or stood in line for a CPU, this long since the last base was at work. The base is taken anew every BASE_TICKS: an idle hub's threads stay far below it.
const WORK_NS: u64 = 300_000_000;
const BASE_TICKS: u64 = 10;

/// What the kernel says of this process now.
pub struct Look { /** by thread: ns on a CPU and in line for one */ pub ran: HashMap<u32, u64>, /** a thread is held by the disk, or a program it started runs */ pub waits: bool }

/// Counts the looks, a second or more apart, at which nothing had moved. Looks and not seconds: a hub that was stopped, slept or got no CPU did not look, and that time says nothing of its start.
pub struct Still { looks: u64, seen: u64, base: HashMap<u32, u64>, age: u64 }
impl Still {
    pub fn new(seen: u64, now: Option<Look>) -> Still { Still { looks: 0, seen, base: now.map(|l| l.ran).unwrap_or_default(), age: 0 } }
    /// How many looks in a row found nothing moving. `seen`: the start's own count of what it did.
    pub fn look(&mut self, seen: u64, now: Option<Look>) -> u64 {
        let Some(l) = now else { self.looks = 0; self.seen = seen; return 0 };
        let ran = l.ran.iter().any(|(t, n)| n.saturating_sub(self.base.get(t).copied().unwrap_or(0)) >= WORK_NS);
        self.age += 1; if ran || self.age >= BASE_TICKS { self.base = l.ran; self.age = 0; }
        if ran || l.waits || seen != self.seen { self.looks = 0; self.seen = seen } else { self.looks += 1 }
        self.looks
    }
}

/// None: it cannot be told here.
#[cfg(target_os = "linux")]
pub fn look(home: &Path) -> Option<Look> {
    if on_fuse(home)? { return None }
    let state = |stat: &str| stat.rfind(')').and_then(|i| stat[i + 1..].trim_start().chars().next()); // (the name before it may hold anything)
    let mut l = Look { ran: HashMap::new(), waits: false };
    for t in std::fs::read_dir("/proc/self/task").ok()?.flatten() {
        let Some(id) = t.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue }; let d = t.path();
        let get = |f: &str| match std::fs::read_to_string(d.join(f)) { Ok(s) => Some(s), Err(_) if !d.exists() => Some(String::new()), Err(_) => None }; // a thread that ended meanwhile says nothing
        let (stat, sched, kids) = (get("stat")?, get("schedstat")?, get("children")?);
        l.ran.insert(id, sched.split_whitespace().take(2).filter_map(|n| n.parse::<u64>().ok()).sum());
        l.waits |= state(&stat) == Some('D') || kids.split_whitespace().any(|k| std::fs::read_to_string(format!("/proc/{k}/stat")).is_ok_and(|s| !matches!(state(&s), Some('Z' | 'X'))));
    }
    Some(l)
}
#[cfg(not(target_os = "linux"))]
pub fn look(_home: &Path) -> Option<Look> { None }

#[cfg(target_os = "linux")]
fn on_fuse(p: &Path) -> Option<bool> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?; let mut f = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `c` ends in NUL and `f` is a statfs the call fills when it returns 0.
    if unsafe { libc::statfs(c.as_ptr(), f.as_mut_ptr()) } != 0 { return None }
    Some(unsafe { f.assume_init() }.f_type as i64 == 0x6573_5546)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(ran: &[(u32, u64)], waits: bool) -> Option<Look> { Some(Look { ran: ran.iter().copied().collect(), waits }) }
    const MS: u64 = 1_000_000;

    #[test] fn only_a_start_with_no_sign_of_work_stands_still() {
        let mut s = Still::new(5, at(&[(1, 900 * MS)], false));
        for n in 1..=200 { assert_eq!(s.look(5, at(&[(1, 900 * MS + n * 10 * MS)], false)), n, "an idle hub's threads (1 % of a CPU) are no work") }
        assert_eq!(s.look(6, at(&[(1, 0)], false)), 0, "its own count moved"); assert_eq!(s.look(6, at(&[(1, 0)], false)), 1);
        assert_eq!(s.look(6, at(&[(1, 0)], true)), 0, "the disk holds a read, or a program runs"); assert_eq!(s.look(6, at(&[(1, 0)], false)), 1);
        assert_eq!(s.look(6, at(&[(1, 0), (2, 400 * MS)], false)), 0, "a new thread at work"); assert_eq!(s.look(6, at(&[(1, 0), (2, 400 * MS)], false)), 1);
        assert_eq!(s.look(6, None), 0, "nothing to be told: never still");
    }
    #[test] fn a_thread_that_gets_little_of_a_loaded_cpu_is_at_work() {
        let mut s = Still::new(0, at(&[(1, 0)], false)); // 5 % of a CPU a second
        let most = (1..=100).map(|n| s.look(0, at(&[(1, n * 50 * MS)], false))).max().unwrap(); assert!(most < 10, "{most}");
    }
    /// ns this thread has run.
    #[cfg(target_os = "linux")]
    fn own_cpu() -> u64 {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `t` is a timespec the call fills.
        assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) }, 0); t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
    }
    #[cfg(target_os = "linux")]
    #[test] fn the_kernel_shows_work_and_a_program_that_runs() {
        let d = crate::plat::tmp::dir("stuck"); let (say, said) = std::sync::mpsc::channel(); let (go, gone) = std::sync::mpsc::channel::<()>();
        // One thread, by its number, alive at both looks: the kernel gives the number of a thread that ended to another, and other tests' threads run too.
        let t = std::thread::spawn(move || { say.send(unsafe { libc::syscall(libc::SYS_gettid) } as u32).unwrap(); gone.recv().unwrap();
            // until it has had that much of a CPU by its own clock: time in which the whole program is held (a page read back from swap) is not its work
            let t0 = own_cpu(); while own_cpu() - t0 < WORK_NS + 100 * MS { std::hint::spin_loop() } say.send(0).unwrap(); let _ = gone.recv(); });
        let id = said.recv().unwrap(); let a = look(&d).expect("this machine tells"); go.send(()).unwrap(); said.recv().unwrap(); let b = look(&d).unwrap(); drop(go); t.join().unwrap();
        assert!(b.ran[&id] - a.ran[&id] >= WORK_NS, "{} ns", b.ran[&id] - a.ran[&id]);
        let mut c = std::process::Command::new("sleep").arg("30").spawn().unwrap(); assert!(look(&d).unwrap().waits); let _ = c.kill(); let _ = c.wait();
    }
}
