//! What the threads running a trace paid for its time (Linux): on the processor, in line for one, or blocked, and the page faults that
//! waited for the disk. A slow step that did nothing unusual is one of these: memory faulted back from swap shows as `majflt` and blocked time, a
//! busy computer as time in the run queue.
//! Measured over each stretch in which a thread has the trace (a poll, the blocking work it was carried into), and summed.
/// Times in ns. `on`: wall time with the trace on a thread; what is in neither `cpu` nor `runq` the thread was blocked for (a fault, a lock, a read).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost { pub on: u64, pub cpu: u64, pub runq: u64, pub majflt: u64, pub minflt: u64 }
impl Cost {
    pub fn blocked(&self) -> u64 { self.on.saturating_sub(self.cpu + self.runq) }
    pub(crate) fn add(&mut self, o: Cost) { self.on += o.on; self.cpu += o.cpu; self.runq += o.runq; self.majflt += o.majflt; self.minflt += o.minflt }
    #[cfg(target_os = "linux")]
    fn since(self, a: Cost) -> Cost { Cost { on: self.on.saturating_sub(a.on), cpu: self.cpu.saturating_sub(a.cpu), runq: self.runq.saturating_sub(a.runq), majflt: self.majflt.saturating_sub(a.majflt), minflt: self.minflt.saturating_sub(a.minflt) } }
}

/// This thread's totals so far. None where the system does not say, or is being torn down.
#[cfg(target_os = "linux")]
pub fn now() -> Option<Cost> {
    use std::os::unix::fs::FileExt;
    // opened once per thread (`thread-self` is settled when it is opened), then only read again
    thread_local! { static SCHED: Option<std::fs::File> = std::fs::File::open("/proc/thread-self/schedstat").ok(); }
    let mut b = [0u8; 96];
    let n = SCHED.try_with(|f| f.as_ref().and_then(|f| f.read_at(&mut b, 0).ok())).ok().flatten()?;
    let runq = std::str::from_utf8(&b[..n]).ok()?.split_whitespace().nth(1)?.parse().ok()?; // "<ns run> <ns in the run queue> <times run>"
    // SAFETY: both only fill the plain struct they are given.
    let (ru, cpu, wall) = unsafe {
        let mut ru: libc::rusage = std::mem::zeroed(); if libc::getrusage(libc::RUSAGE_THREAD, &mut ru) != 0 { return None }
        let clock = |c| { let mut t: libc::timespec = std::mem::zeroed(); libc::clock_gettime(c, &mut t); t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64 };
        (ru, clock(libc::CLOCK_THREAD_CPUTIME_ID), clock(libc::CLOCK_MONOTONIC))
    };
    Some(Cost { on: wall, cpu, runq, majflt: ru.ru_majflt as u64, minflt: ru.ru_minflt as u64 })
}
#[cfg(target_os = "linux")]
pub(crate) fn since(from: Option<Cost>) -> Option<Cost> { let a = from?; Some(now()?.since(a)) }
#[cfg(not(target_os = "linux"))]
pub fn now() -> Option<Cost> { None }
#[cfg(not(target_os = "linux"))]
pub(crate) fn since(_: Option<Cost>) -> Option<Cost> { None }
