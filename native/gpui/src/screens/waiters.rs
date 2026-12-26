//! Linux: the `notify-send --wait` programs, one for each open notification, that say when it is clicked. One thread owns them all: the newest
//! `desk::KEPT` wait, and the system ends them with this thread, so none outlives its window (closed, crashed, or replaced in place by an update).
//! The notification of an ended `notify-send` stays (read in GNOME Shell 42, 46 and 50.1, Plasma 6.8, dunst 1.13, mako 1.10, xfce4-notifyd 0.9.7).
//! Not one D-Bus connection of our own, by GNOME Shell 50.1's js/ui/notificationDaemon.js and its D-Bus proxy: it matches the window's connection
//! to our app and takes all of the app's notifications away when that connection ends, keeps only ten of an app, and tells of a click only the
//! connection that showed the notification. For the same reason it refuses a close from anyone else while that connection lives.
use super::desk::{run_apart, KEPT};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::{net::UnixStream, process::CommandExt}},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{mpsc, Mutex},
    time::{Duration, Instant},
};

/// How long an asked `notify-send` may take to close its notification before the closing command is run beside it.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// How long the window's orderly end waits for notifications that are just being shown.
const STOP_WAIT: Duration = Duration::from_millis(500);

pub enum Said { Shown(String), Clicked }
type Hear = Box<dyn FnMut(Said) + Send>;
enum Ask { Show(Command, Hear), Close(String, Command) }
struct Waiter { child: Child, out: ChildStdout, line: Vec<u8>, id: Option<String>, hear: Hear, closing: Option<(Instant, Command)> }

impl Waiter {
    fn start(mut cmd: Command, hear: Hear) -> Option<Self> {
        // the system ends it with the thread that started it, which is the one that reads it; and SIGINT, which asks it to close, is heard also when the
        // window was started with it ignored (a background job of a shell without job control), which a program run by it would inherit
        unsafe {
            cmd.pre_exec(|| if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 && libc::signal(libc::SIGINT, libc::SIG_DFL) != libc::SIG_ERR { Ok(()) }
                else { Err(std::io::Error::last_os_error()) });
        }
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let out = child.stdout.take()?;
        Some(Self { child, out, line: vec![], id: None, hear, closing: None })
    }
    /// Reads what is there (it is called when there is something); false at the end.
    fn read(&mut self) -> bool {
        let mut b = [0u8; 256];
        let n = match self.out.read(&mut b) { Ok(n) => n, Err(e) => return e.kind() == std::io::ErrorKind::Interrupted };
        for &c in &b[..n] {
            if c != b'\n' { if self.line.len() < 256 { self.line.push(c); } continue }
            let l = String::from_utf8_lossy(&std::mem::take(&mut self.line)).trim().to_string();
            if self.id.is_none() && !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()) { self.id = Some(l.clone()); (self.hear)(Said::Shown(l)); }
            else if l == "default" { (self.hear)(Said::Clicked); } // i18n-ok: freedesktop action id
        }
        n > 0
    }
    /// SIGKILL: its notification stays.
    fn end(mut self) { let _ = self.child.kill(); let _ = self.child.wait(); if let Some((_, cmd)) = self.closing { run_apart(cmd); } }
    /// SIGINT: `notify-send` (0.8 and later) closes its notification itself and ends; an older one just ends, and `cmd` then closes it.
    fn close(&mut self, cmd: Command) { unsafe { libc::kill(self.child.id() as i32, libc::SIGINT); } self.closing = Some((Instant::now() + CLOSE_WAIT, cmd)); }
}

/// False when it is told to stop.
fn turn(asks: &mpsc::Receiver<Ask>, woke: &mut UnixStream, v: &mut Vec<Waiter>) -> bool {
    let fd = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut p: Vec<_> = std::iter::once(fd(woke.as_raw_fd())).chain(v.iter().map(|w| fd(w.out.as_raw_fd()))).collect();
    let next = v.iter().filter_map(|w| w.closing.as_ref()).map(|(at, _)| at.saturating_duration_since(Instant::now()).as_millis() as i32 + 1).min();
    if unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, next.unwrap_or(-1)) } < 0 {
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted { std::thread::sleep(Duration::from_millis(100)); }
        return true;
    }
    if p[0].revents != 0 && !matches!(woke.read(&mut [0; 64]), Ok(1..)) { return false }
    for i in (0..v.len()).rev() { if p[i + 1].revents != 0 && !v[i].read() { v.remove(i).end(); } }
    while let Ok(ask) = asks.try_recv() {
        match ask {
            Ask::Show(cmd, hear) => v.extend(Waiter::start(cmd, hear)),
            Ask::Close(id, cmd) => match v.iter_mut().find(|w| w.id.as_ref() == Some(&id)) { Some(w) => w.close(cmd), None => run_apart(cmd) },
        }
    }
    let now = Instant::now();
    for w in v.iter_mut() { if let Some((_, cmd)) = w.closing.take_if(|(at, _)| *at <= now) { run_apart(cmd); } }
    // only one that has shown its notification (it said the id) may go
    while v.len() > KEPT { let Some(i) = v.iter().position(|w| w.id.is_some()) else { break }; v.remove(i).end(); }
    true
}
/// The thread may not end before the window does, or the programs would with it: a panic while one is heard costs that one line.
fn run(asks: mpsc::Receiver<Ask>, mut woke: UnixStream) {
    let mut v = vec![];
    while std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| turn(&asks, &mut woke, &mut v))).unwrap_or(true) {}
    let end = Instant::now() + STOP_WAIT;
    for w in v.iter_mut() {
        while w.id.is_none() {
            let mut p = libc::pollfd { fd: w.out.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut p, 1, end.saturating_duration_since(Instant::now()).as_millis() as i32) } <= 0 || !w.read() { break }
        }
    }
    for w in v { w.end(); }
}

struct Waiters { asks: mpsc::Sender<Ask>, wake: UnixStream, thread: std::thread::JoinHandle<()> }
impl Waiters {
    fn start() -> std::io::Result<Self> {
        let (wake, woke) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (asks, got) = mpsc::channel();
        let thread = std::thread::Builder::new().name("notify".into()).spawn(move || run(got, woke))?; // i18n-ok: a thread's name
        Ok(Self { asks, wake, thread })
    }
    fn ask(&mut self, a: Ask) { if self.asks.send(a).is_ok() { let _ = self.wake.write(&[1]); } }
    fn show(&mut self, cmd: Command, hear: impl FnMut(Said) + Send + 'static) { self.ask(Ask::Show(cmd, Box::new(hear))); }
    fn stop(self) { drop(self.wake); let _ = self.thread.join(); }
    fn close(&mut self, id: String, cmd: Command) { self.ask(Ask::Close(id, cmd)); }
}

static ALL: Mutex<Option<Waiters>> = Mutex::new(None);
/// Runs `cmd`, a `notify-send --print-id --wait`; `hear` learns the id and the click, on the waiters' thread.
pub fn show(cmd: Command, hear: impl FnMut(Said) + Send + 'static) {
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    if all.is_none() { *all = Waiters::start().ok(); }
    match all.as_mut() { Some(w) => w.show(cmd, hear), None => run_apart(cmd) }
}
/// Closes notification `id`: its waiter first, if there is one, then `cmd`.
pub fn close(id: String, cmd: Command) {
    match ALL.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { Some(w) => w.close(id, cmd), None => run_apart(cmd) }
}

/// The window's orderly end, and before it is replaced in place: the waiters end and are reaped, their notifications stay.
pub fn stop() { let w = ALL.lock().unwrap_or_else(|e| e.into_inner()).take(); if let Some(w) = w { w.stop(); } }

#[cfg(test)]
mod tests {
    use super::*;
    fn sh(s: &str) -> Command { let mut c = Command::new("sh"); c.args(["-c", s]); c }
    fn alive(pid: &str) -> bool { std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z ")) }
    fn until(what: &str, f: impl Fn() -> bool) { let t = Instant::now(); while !f() { assert!(t.elapsed() < Duration::from_secs(20), "{what}"); std::thread::sleep(Duration::from_millis(5)); } }
    /// `n` waiters that say their own pid as the notification's id, in order.
    fn shown(w: &mut Waiters, n: usize) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        (0..n).map(|_| { let tx = tx.clone(); w.show(sh("echo $$; exec sleep 600"), move |s| if let Said::Shown(id) = s { let _ = tx.send(id); }); rx.recv_timeout(Duration::from_secs(20)).unwrap() }).collect()
    }
    #[test] fn only_the_newest_wait_and_all_end_with_their_thread() {
        let mut w = Waiters::start().unwrap();
        let ids = shown(&mut w, KEPT + 5); assert_eq!(ids.len(), KEPT + 5);
        until("the oldest five end", || ids[..5].iter().all(|p| !alive(p)));
        assert!(ids[5..].iter().all(|p| alive(p)), "the newest wait");
        w.stop();
        assert!(ids.iter().all(|p| !std::path::Path::new("/proc").join(p).exists()), "stopped and reaped");
    }
    #[test] fn a_waiter_ends_with_its_thread_though_nothing_ends_it() {
        let pid = std::thread::spawn(|| { let w = Waiter::start(sh("exec sleep 600"), Box::new(|_| {})).unwrap(); let p = w.child.id().to_string(); assert!(alive(&p)); std::mem::forget(w); p }).join().unwrap();
        until("it ends", || !alive(&pid));
    }
    #[test] fn an_orderly_end_lets_a_notification_be_shown_first() {
        let mut w = Waiters::start().unwrap(); let (tx, rx) = mpsc::channel();
        w.show(sh("sleep 0.2; echo 7; exec sleep 600"), move |s| if let Said::Shown(id) = s { let _ = tx.send(id); });
        std::thread::sleep(Duration::from_millis(50)); w.stop();
        assert_eq!(rx.try_recv().as_deref(), Ok("7"));
    }
    #[test] fn one_that_has_not_shown_its_notification_is_not_ended() {
        let mut w = Waiters::start().unwrap();
        let d = crate::tmp::dir("waiters");
        for i in 0..5 { let f = d.join(i.to_string()); w.show(sh(&format!("echo $$ > {0}.new; mv {0}.new {0}; exec sleep 600", f.display())), |_| {}); }
        let pid = |i: usize| std::fs::read_to_string(d.join(i.to_string())).map(|s| s.trim().to_string());
        until("the silent ones run", || (0..5).all(|i| pid(i).is_ok()));
        let ids = shown(&mut w, KEPT);
        until("shown ones make room", || ids[..5].iter().all(|p| !alive(p)));
        assert!((0..5).all(|i| alive(&pid(i).unwrap())), "the silent ones still run");
    }
    #[test] fn a_panic_while_one_is_heard_ends_neither_the_thread_nor_the_others() {
        let mut w = Waiters::start().unwrap(); let before = shown(&mut w, 2);
        w.show(sh("echo 7; sleep 600"), |_| panic!("on purpose"));
        let after = shown(&mut w, 1);
        std::thread::sleep(Duration::from_millis(100));
        assert!(before.iter().chain(&after).all(|p| alive(p)));
    }
    #[test] fn a_click_is_heard() {
        let mut w = Waiters::start().unwrap(); let (tx, rx) = mpsc::channel();
        w.show(sh("echo 7; echo default"), move |s| { let _ = tx.send(match s { Said::Shown(id) => id, Said::Clicked => "click".into() }); });
        assert_eq!((rx.recv_timeout(Duration::from_secs(20)).unwrap(), rx.recv_timeout(Duration::from_secs(20)).unwrap()), ("7".into(), "click".into()));
    }
    /// What the closing command finds of a waiter that does `does`.
    fn closed(does: &str) -> String {
        let mut w = Waiters::start().unwrap(); let (tx, rx) = mpsc::channel();
        w.show(sh(&format!("echo $$; {does}")), move |s| if let Said::Shown(id) = s { let _ = tx.send(id); });
        let id = rx.recv_timeout(Duration::from_secs(20)).unwrap(); let d = crate::tmp::dir("waiters-close"); let f = d.join("ran");
        std::thread::sleep(Duration::from_millis(200)); // the shell sets its trap after it said the id
        w.close(id.clone(), sh(&format!("if [ -e /proc/{id} ]; then echo alive; else echo gone; fi > {0}.new; mv {0}.new {0}", f.display())));
        until("the closing command ran", || f.exists());
        std::fs::read_to_string(&f).unwrap().trim().to_string()
    }
    /// The closing command runs once the waiter has ended; beside a waiter that does not end, after a while (as before there was an owner).
    #[test] fn a_close_asks_the_waiter_first() {
        assert_eq!(closed("exec sleep 600"), "gone");
        assert_eq!(closed("trap '' INT; while :; do sleep 1; done"), "alive");
    }
    #[test] fn a_close_is_heard_though_the_window_was_started_with_sigint_ignored() {
        let o = crate::screens::size_matrix::child("screens::waiters::tests::closed_with_sigint_ignored", &crate::tmp::dir("waiters-ignored")).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
    #[test] #[ignore = "ignores SIGINT: a_close_is_heard_though_the_window_was_started_with_sigint_ignored runs it in a process of its own"]
    fn closed_with_sigint_ignored() {
        assert_ne!(unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) }, libc::SIG_ERR);
        assert_eq!(closed("exec sleep 600"), "gone");
    }
}
