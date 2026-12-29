//! A program that starts and then says nothing for ever. On 29 Dec 2026 six Codex turns did, after a restart of the computer: Codex reads the saved sign-in of an MCP server
//! from the desktop's password store, the store did not answer, and Codex waits for it without end (measured with 0.179: a store that says "locked" does not hold it up, one that
//! is silent does). The threads showed "working" for 50 to 80 minutes.
//!
//! Such a start is ended and made once more with the same message (`Actor::start_look`). Only for a provider whose program speaks before it asks a model anything
//! (`Driver::speaks_first`), so that no first line means no request was made: nothing is said twice. And only when both hold: no line for LIMIT, and no work seen at the last looks.
//! Of 56,386 Codex starts in 30 days the median began after 1.7 s, 99.9 % within 130 s and the slowest after 631 s, on a computer that was out of memory.
use std::time::{Duration, Instant};

/// Without a first line for this long. `BACKPLANE_HUNG_START_S` sets another; 0 turns it off.
const LIMIT: Duration = Duration::from_secs(900);
/// So many looks in a row, LIMIT / 90 apart (10 s), that found no work: about two minutes. (A test has no time for them.)
const LOOKS: u32 = if cfg!(test) { 2 } else { 12 };
/// Less processor time than this between the first and the last of them is none: a hung Codex takes under 10 ms in 20 s.
const WORK_MS: u64 = 300;

pub fn limit() -> Duration { std::env::var("BACKPLANE_HUNG_START_S").ok().and_then(|s| s.parse().ok()).map_or(LIMIT, Duration::from_secs) }

/// What the kernel says of a program and all it started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look { pub cpu_ms: u64, /** a thread runs, waits for a processor or is held by the disk */ pub busy: bool, pub pids: Vec<u32> }

/// A start whose program has not said anything yet.
pub struct Start { at: Instant, next: Instant, looks: u32, base: Look, /** the run was a steer of the running turn: the second start is made the same way */ pub steering: bool, /** this is the second start */ pub second: bool }
impl Start {
    pub fn new(now: Instant, steering: bool, second: bool) -> Start { Start { at: now, next: now, looks: 0, base: Look::default(), steering, second } }
    /// Whether it hangs. Looks are counted, not seconds: a hub that was itself held up did not look, and that time says nothing of the program.
    pub fn hung(&mut self, now: Instant, limit: Duration, look: impl FnOnce() -> Option<Look>) -> bool {
        let every = limit / 90; let past = now.saturating_duration_since(self.at);
        if limit.is_zero() || now < self.next || past + every * LOOKS < limit { return false }
        self.next = now + every;
        let Some(l) = look() else { self.looks = 0; return false }; // it cannot be told here: never hung
        if self.looks == 0 || l.busy || l.pids != self.base.pids || l.cpu_ms.saturating_sub(self.base.cpu_ms) >= WORK_MS { self.looks = u32::from(!l.busy); self.base = l; return false }
        self.looks += 1; self.looks > LOOKS && past >= limit
    }
    pub fn minutes(&self) -> u64 { (self.at.elapsed().as_secs() + 30) / 60 }
}

/// None: it cannot be told here (macOS, Windows), or the program is gone.
#[cfg(target_os = "linux")]
pub fn look(pid: u32) -> Option<Look> {
    let ticks = match unsafe { libc::sysconf(libc::_SC_CLK_TCK) } { n if n > 0 => n as u64, _ => return None }; // SAFETY: reads a constant of the system
    let (mut l, mut todo, mut cpu) = (Look::default(), vec![pid], 0);
    while let Some(p) = todo.pop() {
        if l.pids.contains(&p) { continue }
        // after the name, which may hold anything: state is field 3, utime and stime 14 and 15 (they keep the time of threads that ended)
        let after = |s: &str| s.rfind(')').map(|i| s[i + 1..].split_whitespace().map(String::from).collect::<Vec<_>>());
        let Some(f) = std::fs::read_to_string(format!("/proc/{p}/stat")).ok().and_then(|s| after(&s)) else { if p == pid { return None } l.busy = true; continue }; // a child that ended just now: something moves
        cpu += [11, 12].iter().filter_map(|i| f.get(*i)?.parse::<u64>().ok()).sum::<u64>(); l.pids.push(p);
        for t in std::fs::read_dir(format!("/proc/{p}/task")).ok()?.flatten() {
            let get = |n: &str| std::fs::read_to_string(t.path().join(n)).unwrap_or_default();
            l.busy |= after(&get("stat")).is_some_and(|f| matches!(f.first().map(String::as_str), Some("R" | "D")));
            todo.extend(get("children").split_whitespace().filter_map(|k| k.parse::<u32>().ok()));
        }
    }
    l.cpu_ms = cpu * 1000 / ticks; l.pids.sort_unstable(); Some(l)
}
#[cfg(not(target_os = "linux"))]
pub fn look(_pid: u32) -> Option<Look> { None }

/// What holds it up, if that can be seen: the desktop's password store (Secret Service), asked only whether it is locked. Nothing is unlocked and no secret is read.
#[cfg(target_os = "linux")]
pub async fn store_says() -> Option<&'static str> {
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, "busctl");
    c.args(["--user", "get-property", "org.freedesktop.secrets", "/org/freedesktop/secrets/collection/login", "org.freedesktop.Secret.Collection", "Locked"]).stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(3), c.output()).await { Err(_) => Some(SILENT), Ok(Ok(o)) => store_words(&String::from_utf8_lossy(&o.stdout)), Ok(Err(_)) => None }
}
#[cfg(not(target_os = "linux"))]
pub async fn store_says() -> Option<&'static str> { None }
#[cfg(any(target_os = "linux", test))]
const SILENT: &str = "The desktop's password store does not answer, which can hold it up.";
#[cfg(any(target_os = "linux", test))]
fn store_words(out: &str) -> Option<&'static str> { (out.trim() == "b true").then_some("The desktop's password store is locked, which may hold it up: unlock it by signing in to the desktop.") }

fn mins(n: u64) -> String { if n <= 1 { "a minute".into() } else { format!("{n} minutes") } }
pub fn again_say(cli: &str, n: u64, store: Option<&str>) -> String {
    format!("{cli} gave no sign of life for {} after it started, so it was ended and started again with the same message.{} This time it does not ask the password store: MCP servers you signed in to with {cli} itself may be missing in this turn.", mins(n), store.map(|s| format!(" {s}")).unwrap_or_default())
}
pub fn over_say(cli: &str, n: u64, store: Option<&str>) -> String {
    format!("{cli} was started twice and gave no sign of life either time (the second time for {}), so this turn was ended.{} Your message was not answered: send it again to retry.", mins(n), store.map(|s| format!(" {s}")).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(cpu_ms: u64, busy: bool, pids: &[u32]) -> Option<Look> { Some(Look { cpu_ms, busy, pids: pids.to_vec() }) }
    /// Looks once a second for `secs`; when it was called hung, if it was.
    fn watch(secs: u64, f: impl Fn(u64) -> Option<Look>) -> (Option<u64>, u32) {
        let t0 = Instant::now(); let mut s = Start::new(t0, false, false); let asked = std::cell::Cell::new(0);
        for n in 0..secs { if s.hung(t0 + Duration::from_secs(n), LIMIT, || { asked.set(asked.get() + 1); f(n) }) { return (Some(n), asked.get()) } }
        (None, asked.get())
    }
    #[test] fn only_a_start_that_is_late_and_still_is_hung() {
        let (when, asked) = watch(5000, |_| at(700, false, &[1])); let when = when.expect("still for ever");
        assert!((900..=920).contains(&when), "{when}"); assert!(asked <= LOOKS + 2, "no look before it is late: {asked}");
        assert_eq!(watch(899, |_| at(700, false, &[1])).0, None, "not before the limit: the slowest healthy start took 631 s");
        assert_eq!(watch(5000, |n| at(n * 31, false, &[1])).0, None, "3 % of a processor is work");
        assert_eq!(watch(5000, |_| at(700, true, &[1])).0, None, "held by the disk, or in line for a processor");
        assert_eq!(watch(5000, |n| at(700, false, &[1, n as u32 + 2])).0, None, "it starts other programs");
        assert_eq!(watch(5000, |_| None).0, None, "it cannot be told here");
        let late = watch(5000, |n| at(if n < 2000 { n * 100 } else { 200_000 }, false, &[1])).0.expect("still after 2000 s of work"); assert!(late >= 2000 + u64::from(LOOKS) * 10 - 10, "{late}");
    }
    #[test] fn zero_turns_it_off() { let t = Instant::now(); let mut s = Start::new(t, false, false); for n in 0..100 { assert!(!s.hung(t + LIMIT * n, Duration::ZERO, || at(0, false, &[1]))) } }
    #[test] fn only_a_locked_store_is_called_locked() { assert!(store_words("b true\n").unwrap().contains("locked")); assert_eq!(store_words("b false\n"), None); assert_eq!(store_words(""), None); assert!(again_say("Codex", 15, Some(SILENT)).contains("15 minutes")); }
    #[cfg(target_os = "linux")]
    #[test] fn the_kernel_tells_a_sleeper_from_a_worker_below_it() {
        let run = |s: &str| std::process::Command::new("sh").args(["-c", s]).spawn().unwrap();
        let (mut still, mut works) = (run("sleep 60; :"), run("sh -c 'while :; do :; done'; :")); std::thread::sleep(Duration::from_millis(500));
        let (a, b) = (look(still.id()).unwrap(), look(works.id()).unwrap()); std::thread::sleep(Duration::from_secs(1)); let (a2, b2) = (look(still.id()).unwrap(), look(works.id()).unwrap());
        for p in a2.pids.iter().chain(&b2.pids) { unsafe { libc::kill(*p as i32, libc::SIGKILL); } } let _ = (still.wait(), works.wait()); // SAFETY: our own children
        assert_eq!((a.pids.len(), a2.busy, a2.cpu_ms - a.cpu_ms), (2, false, 0), "{a:?} {a2:?}"); assert_eq!(b.pids.len(), 2); assert!(b2.busy || b2.cpu_ms > b.cpu_ms, "{b:?} {b2:?}");
        assert_eq!(look(u32::MAX - 1), None);
    }
}
