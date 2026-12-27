//! Asking this machine something through a program that may not be there, or may not answer in time.
use std::{process::{Command, Stdio}, time::{Duration, Instant}};

/// What came of asking for one thing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask<T> {
    Seen(T),
    /// It cannot be seen on this machine: no such program, no such session.
    Not,
    /// The program is there and said no this time.
    Failed,
    /// No answer in time (a busy machine, a program that hangs).
    Late,
}
impl<T> Default for Ask<T> { fn default() -> Ask<T> { Ask::Late } }
impl<T> Ask<T> {
    /// What is known now, `last` having been known before: no answer leaves that as it was (`Late` at the start: nothing is known yet), and so does a failure of what was seen once.
    /// What has only ever failed cannot be seen.
    pub fn after(self, last: Ask<T>) -> Ask<T> { match (self, last) { (Ask::Late, l) => l, (Ask::Failed, Ask::Seen(l)) => Ask::Seen(l), (Ask::Failed, _) => Ask::Not, (now, _) => now } }
    pub fn seen(&self) -> Option<&T> { if let Ask::Seen(t) = self { Some(t) } else { None } }
    pub fn then<U>(self, f: impl FnOnce(T) -> Ask<U>) -> Ask<U> { match self { Ask::Seen(t) => f(t), Ask::Not => Ask::Not, Ask::Failed => Ask::Failed, Ask::Late => Ask::Late } }
    /// Another way to ask, where this one cannot say; not after no answer: that one is there, and may only be slow.
    pub fn or(self, f: impl FnOnce() -> Ask<T>) -> Ask<T> { match self { Ask::Not => f(), Ask::Failed => match f() { Ask::Not => Ask::Failed, o => o }, o => o } }
}

/// What `c` prints. Never longer than `limit`: then it is ended and it is `Late`. Blocking.
pub fn run(mut c: Command, limit: Duration) -> Ask<String> {
    let end = Instant::now() + limit;
    let mut c = match c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() { Ok(c) => c, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ask::Not, Err(_) => return Ask::Failed };
    let Some(mut out) = c.stdout.take() else { return Ask::Failed };
    let (tx, rx) = std::sync::mpsc::channel(); std::thread::spawn(move || { let mut b = vec![]; let _ = std::io::Read::read_to_end(&mut out, &mut b); let _ = tx.send(b); });
    let said = rx.recv_timeout(limit).ok();
    while said.is_some() {
        match c.try_wait() { Ok(Some(s)) => return said.filter(|_| s.success()).map_or(Ask::Failed, |b| Ask::Seen(String::from_utf8_lossy(&b).into_owned())), Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(1)), _ => break }
    }
    // the wait is another thread's: one stuck in the kernel does not end at once
    let _ = c.kill(); std::thread::spawn(move || c.wait()); Ask::Late
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    const STUCK: Duration = Duration::from_secs(120);
    #[test] fn no_answer_leaves_what_was_known() {
        use Ask::*;
        for (now, last, known) in [(Late, Seen(1), Seen(1)), (Late, Late, Late), (Late, Not, Not), (Failed, Seen(1), Seen(1)), (Failed, Late, Not), (Failed, Not, Not), (Not, Seen(1), Not), (Seen(2), Seen(1), Seen(2)), (Seen(2), Not, Seen(2))] { assert_eq!(now.after(last), known, "{now:?} after {last:?}"); }
        assert_eq!((Failed.or(|| Seen(1)), Not.or(|| Failed::<i32>), Failed.or(|| Not::<i32>), Late.or(|| Seen(1)), Seen(2).or(|| Seen(1))), (Seen(1), Failed, Failed, Late, Seen(2)));
    }
    #[cfg(unix)] #[test] fn a_program_answers_or_is_not_there_or_fails_or_hangs() {
        let sh = |s: &str| { let mut c = Command::new("sh"); c.args(["-c", s]); c };
        assert_eq!(run(sh("echo hello"), STUCK), Ask::Seen("hello\n".into()));
        assert_eq!(run(Command::new("backplane-no-such-program"), STUCK), Ask::Not); assert_eq!(run(sh("echo hello; exit 1"), STUCK), Ask::Failed);
        let t0 = Instant::now();
        for hangs in ["exec sleep 600", "exec >&-; exec sleep 600", "sleep 600 & echo hello"] { assert_eq!(run(sh(hangs), Duration::from_millis(100)), Ask::Late, "{hangs}"); }
        assert!(t0.elapsed() < STUCK, "it waited for the program");
    }
}
