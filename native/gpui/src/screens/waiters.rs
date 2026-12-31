//! Linux: the `notify-send --wait` programs, one for each open notification, that say when it is clicked. One thread owns them all: the newest
//! `desk::KEPT` wait, and the system ends them with this thread, so none outlives its window (closed, crashed, or replaced in place by an update).
//! The notification of an ended `notify-send` stays (read in GNOME Shell 42, 46 and 50.1, Plasma 6.8, dunst 1.13, mako 1.10, xfce4-notifyd 0.9.7).
//! Not one D-Bus connection of our own, by GNOME Shell 50.1's js/ui/notificationDaemon.js and its D-Bus proxy: it matches the window's connection
//! to our app and takes all of the app's notifications away when that connection ends, keeps only ten of an app, and tells of a click only the
//! connection that showed the notification. For the same reason it refuses a close from anyone else while that connection lives.
//! Where `notify-send` cannot tell of a click, `notify_bus.rs` shows the notification over a connection that is not the window's to GNOME Shell.
use super::{desk::{run_apart, KEPT}, notify_bus::Shown};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::{net::UnixStream, process::CommandExt}},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{atomic::{AtomicBool, Ordering::SeqCst}, mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

/// How long an asked `notify-send` may take to close its notification before the closing command is run beside it.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// How long the window's orderly end waits for notifications that are just being shown.
const STOP_WAIT: Duration = Duration::from_millis(500);
/// After a notification could not be shown over the bus (it may have taken seconds), `notify-send` shows them for this long.
const BUS_AGAIN: Duration = Duration::from_secs(60);

pub enum Said { Shown(String), Clicked }
type Hear = Box<dyn FnMut(Said) + Send>;
/// The title and body of one to be shown over the bus; the command shows it when that fails.
pub type Words = (String, String);
enum Ask { Show(Command, Option<Words>, Hear), Close(String, Command) }
enum By { Program { child: Child, out: ChildStdout, line: Vec<u8> }, Bus(Shown) }
struct Waiter { by: By, id: Option<String>, hear: Hear, closing: Option<(Instant, Command)> }

impl Waiter {
    fn start(mut cmd: Command, hear: Hear) -> Option<Self> {
        // the system ends it with the thread that started it, which is the one that reads it; and SIGINT, which asks it to close, is heard also when the
        // window was started with it ignored (a background job of a shell without job control), which a program run by it would inherit
        unsafe {
            cmd.pre_exec(|| if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 && libc::signal(libc::SIGINT, libc::SIG_DFL) != libc::SIG_ERR { Ok(()) }
                else { Err(std::io::Error::last_os_error()) });
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = crate::launch::spawn_helper(&mut cmd).ok()?;
        let out = child.stdout.take()?;
        Some(Self { by: By::Program { child, out, line: vec![] }, id: None, hear, closing: None })
    }
    fn on_the_bus(shown: Shown, mut hear: Hear) -> Self { let id = shown.id(); hear(Said::Shown(id.clone())); Self { by: By::Bus(shown), id: Some(id), hear, closing: None } }
    fn fd(&self) -> i32 { match &self.by { By::Program { out, .. } => out.as_raw_fd(), By::Bus(b) => b.fd() } }
    /// Reads what is there (it is called when there is something); false at the end.
    fn read(&mut self) -> bool {
        let (out, line) = match &mut self.by {
            By::Program { out, line, .. } => (out, line),
            By::Bus(b) => {
                let h = b.read(); if h.closed { self.closing = None; }
                if h.clicked { (self.hear)(Said::Clicked); }
                return !h.closed && !h.lost
            }
        };
        let mut b = [0u8; 256];
        let n = match out.read(&mut b) { Ok(n) => n, Err(e) => return e.kind() == std::io::ErrorKind::Interrupted };
        for &c in &b[..n] {
            if c != b'\n' { if line.len() < 256 { line.push(c); } continue }
            let l = String::from_utf8_lossy(&std::mem::take(line)).trim().to_string();
            if self.id.is_none() && !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()) { self.id = Some(l.clone()); (self.hear)(Said::Shown(l)); }
            else if l == "default" { (self.hear)(Said::Clicked); } // i18n-ok: freedesktop action id
        }
        n > 0
    }
    /// SIGKILL, or the connection's end: its notification stays.
    fn end(mut self) { if let By::Program { child, .. } = &mut self.by { let _ = child.kill(); let _ = child.wait(); } if let Some((_, cmd)) = self.closing { run_apart(cmd); } }
    /// SIGINT: `notify-send` (0.8 and later) closes its notification itself and ends; an older one just ends, and `cmd` then closes it.
    fn close(&mut self, cmd: Command) {
        match &mut self.by { By::Program { child, .. } => unsafe { libc::kill(child.id() as i32, libc::SIGINT); }, By::Bus(b) => b.close() }
        self.closing = Some((Instant::now() + CLOSE_WAIT, cmd));
    }
}

/// The way over the bus, when it may be tried again after a failure, and whether the window is ending: then the bus is not asked any more, so the
/// end waits for the one notification it is being asked for, not for each in line.
struct Bus<F> { show: F, not_before: Option<Instant>, ending: Arc<AtomicBool> }
/// Shows one over the bus, else with `cmd`.
fn start(cmd: Command, words: Option<Words>, hear: Hear, bus: &mut Bus<impl FnMut(&str, &str) -> std::io::Result<Shown>>) -> Option<Waiter> {
    if let Some((title, body)) = words.filter(|_| !bus.ending.load(SeqCst) && bus.not_before.is_none_or(|t| t <= Instant::now())) {
        match (bus.show)(&title, &body) {
            Ok(s) => {
                let mut w = Waiter::on_the_bus(s, hear);
                // what the server said along with its answer has been read, and no `poll` tells of it
                if w.read() { return Some(w) }
                w.end(); return None
            }
            Err(e) => { eprintln!("GPUI_LOG {}", serde_json::json!({"notify_bus": e.to_string()})); bus.not_before = Some(Instant::now() + BUS_AGAIN); }
        }
    }
    Waiter::start(cmd, hear)
}

/// False when it is told to stop.
fn turn(asks: &mpsc::Receiver<Ask>, woke: &mut UnixStream, v: &mut Vec<Waiter>, bus: &mut Bus<impl FnMut(&str, &str) -> std::io::Result<Shown>>) -> bool {
    let fd = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut p: Vec<_> = std::iter::once(fd(woke.as_raw_fd())).chain(v.iter().map(|w| fd(w.fd()))).collect();
    let next = v.iter().filter_map(|w| w.closing.as_ref()).map(|(at, _)| at.saturating_duration_since(Instant::now()).as_millis() as i32 + 1).min();
    if unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, next.unwrap_or(-1)) } < 0 {
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted { std::thread::sleep(Duration::from_millis(100)); }
        return true;
    }
    if p[0].revents != 0 && !matches!(woke.read(&mut [0; 64]), Ok(1..)) { return false }
    for i in (0..v.len()).rev() { if p[i + 1].revents != 0 && !v[i].read() { v.remove(i).end(); } }
    while let Ok(ask) = asks.try_recv() {
        match ask {
            Ask::Show(cmd, words, hear) => v.extend(start(cmd, words, hear, bus)),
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
fn run(asks: mpsc::Receiver<Ask>, mut woke: UnixStream, mut bus: Bus<impl FnMut(&str, &str) -> std::io::Result<Shown>>) {
    let mut v = vec![];
    while std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| turn(&asks, &mut woke, &mut v, &mut bus))).unwrap_or(true) {}
    let end = Instant::now() + STOP_WAIT;
    for w in v.iter_mut() {
        while w.id.is_none() {
            let mut p = libc::pollfd { fd: w.fd(), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut p, 1, end.saturating_duration_since(Instant::now()).as_millis() as i32) } <= 0 || !w.read() { break }
        }
    }
    for w in v { w.end(); }
}

struct Waiters { asks: mpsc::Sender<Ask>, wake: UnixStream, ending: Arc<AtomicBool>, thread: std::thread::JoinHandle<()> }
impl Waiters {
    fn start() -> std::io::Result<Self> { Self::start_with(Shown::show) }
    fn start_with(show: impl FnMut(&str, &str) -> std::io::Result<Shown> + Send + 'static) -> std::io::Result<Self> {
        let (wake, woke) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (asks, got) = mpsc::channel();
        let ending = Arc::new(AtomicBool::new(false)); let bus = Bus { show, not_before: None, ending: ending.clone() };
        let thread = std::thread::Builder::new().name("notify".into()).spawn(move || run(got, woke, bus))?; // i18n-ok: a thread's name
        Ok(Self { asks, wake, ending, thread })
    }
    fn ask(&mut self, a: Ask) { if self.asks.send(a).is_ok() { let _ = self.wake.write(&[1]); } }
    fn show(&mut self, cmd: Command, words: Option<Words>, hear: impl FnMut(Said) + Send + 'static) { self.ask(Ask::Show(cmd, words, Box::new(hear))); }
    fn stop(self) { self.ending.store(true, SeqCst); drop(self.wake); let _ = self.thread.join(); }
    fn close(&mut self, id: String, cmd: Command) { self.ask(Ask::Close(id, cmd)); }
}

static ALL: Mutex<Option<Waiters>> = Mutex::new(None);
/// Runs `cmd`, a `notify-send --print-id --wait`; `hear` learns the id and the click, on the waiters' thread.
/// With `words` the bus is tried first, and `cmd` is one that cannot wait.
pub fn show(cmd: Command, words: Option<Words>, hear: impl FnMut(Said) + Send + 'static) {
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    if all.is_none() { *all = Waiters::start().ok(); }
    match all.as_mut() { Some(w) => w.show(cmd, words, hear), None => run_apart(cmd) }
}
/// Closes notification `id`: its waiter first, if there is one, then `cmd`.
pub fn close(id: String, cmd: Command) {
    match ALL.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { Some(w) => w.close(id, cmd), None => run_apart(cmd) }
}

/// The window's orderly end, and before it is replaced in place: the waiters end and are reaped, their notifications stay.
pub fn stop() { let w = ALL.lock().unwrap_or_else(|e| e.into_inner()).take(); if let Some(w) = w { w.stop(); } }

#[cfg(test)]
mod tests {
    use super::{super::notify_bus::signal, *};
    fn sh(s: &str) -> Command { let mut c = Command::new("sh"); c.args(["-c", s]); c }
    fn pid_of(w: &Waiter) -> u32 { match &w.by { By::Program { child, .. } => child.id(), By::Bus(_) => 0 } }
    fn alive(pid: &str) -> bool { std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z ")) }
    fn until(what: &str, f: impl Fn() -> bool) { let t = Instant::now(); while !f() { assert!(t.elapsed() < Duration::from_secs(20), "{what}"); std::thread::sleep(Duration::from_millis(5)); } }
    /// `n` waiters that say their own pid as the notification's id, in order.
    fn shown(w: &mut Waiters, n: usize) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        (0..n).map(|_| { let tx = tx.clone(); w.show(sh("echo $$; exec sleep 600"), None, move |s| if let Said::Shown(id) = s { let _ = tx.send(id); }); rx.recv_timeout(Duration::from_secs(20)).unwrap() }).collect()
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
        let pid = std::thread::spawn(|| { let w = Waiter::start(sh("exec sleep 600"), Box::new(|_| {})).unwrap(); let p = pid_of(&w).to_string(); assert!(alive(&p)); std::mem::forget(w); p }).join().unwrap();
        until("it ends", || !alive(&pid));
    }
    #[test] fn an_orderly_end_lets_a_notification_be_shown_first() {
        let mut w = Waiters::start().unwrap(); let (tx, rx) = mpsc::channel();
        w.show(sh("sleep 0.2; echo 7; exec sleep 600"), None, move |s| if let Said::Shown(id) = s { let _ = tx.send(id); });
        std::thread::sleep(Duration::from_millis(50)); w.stop();
        assert_eq!(rx.try_recv().as_deref(), Ok("7"));
    }
    #[test] fn one_that_has_not_shown_its_notification_is_not_ended() {
        let mut w = Waiters::start().unwrap();
        let d = crate::tmp::dir("waiters");
        for i in 0..5 { let f = d.join(i.to_string()); w.show(sh(&format!("echo $$ > {0}.new; mv {0}.new {0}; exec sleep 600", f.display())), None, |_| {}); }
        let pid = |i: usize| std::fs::read_to_string(d.join(i.to_string())).map(|s| s.trim().to_string());
        until("the silent ones run", || (0..5).all(|i| pid(i).is_ok()));
        let ids = shown(&mut w, KEPT);
        until("shown ones make room", || ids[..5].iter().all(|p| !alive(p)));
        assert!((0..5).all(|i| alive(&pid(i).unwrap())), "the silent ones still run");
    }
    #[test] fn a_panic_while_one_is_heard_ends_neither_the_thread_nor_the_others() {
        let mut w = Waiters::start().unwrap(); let before = shown(&mut w, 2);
        w.show(sh("echo 7; sleep 600"), None, |_| panic!("on purpose"));
        let after = shown(&mut w, 1);
        std::thread::sleep(Duration::from_millis(100));
        assert!(before.iter().chain(&after).all(|p| alive(p)));
    }
    #[test] fn a_click_is_heard() {
        let mut w = Waiters::start().unwrap(); let (tx, rx) = mpsc::channel();
        w.show(sh("echo 7; echo default"), None, move |s| { let _ = tx.send(match s { Said::Shown(id) => id, Said::Clicked => "click".into() }); });
        assert_eq!((rx.recv_timeout(Duration::from_secs(20)).unwrap(), rx.recv_timeout(Duration::from_secs(20)).unwrap()), ("7".into(), "click".into()));
    }
    #[test] fn what_the_bus_does_not_show_notify_send_shows() {
        let tried = Arc::new(Mutex::new(0)); let t = tried.clone();
        let mut bus = Bus { show: move |a: &str, b: &str| { assert_eq!((a, b), ("title", "body")); *t.lock().unwrap() += 1; Err(std::io::ErrorKind::TimedOut.into()) }, not_before: None, ending: Default::default() };
        let words = || Some(("title".to_string(), "body".to_string()));
        for i in 0..2 {
            let (tx, rx) = mpsc::channel(); let hear: Hear = Box::new(move |s| if let Said::Shown(id) = s { let _ = tx.send(id); });
            let mut w = start(sh("echo 7"), words(), hear, &mut bus).unwrap();
            while w.read() {}
            w.end(); assert_eq!(rx.try_recv().as_deref(), Ok("7"), "{i}");
        }
        assert_eq!(*tried.lock().unwrap(), 1, "a bus that failed is left alone for a while");
        bus.not_before = Some(Instant::now());
        start(sh("echo 7"), words(), Box::new(|_| {}), &mut bus).unwrap().end();
        assert_eq!(*tried.lock().unwrap(), 2);
    }
    #[test] fn the_end_waits_for_one_answer_of_a_slow_bus_not_for_each_in_line() {
        let (asked, was_asked) = mpsc::channel(); let (go, wait) = mpsc::channel::<()>();
        let mut w = Waiters::start_with(move |title, _| { let _ = asked.send(title.to_string()); let _ = wait.recv(); Ok(Shown::stand_in(vec![]).0) }).unwrap();
        let (tx, rx) = mpsc::channel();
        for i in 0..4 { let tx = tx.clone(); w.show(sh(&format!("echo 1{i}")), Some((i.to_string(), String::new())), move |s| if let Said::Shown(id) = s { let _ = tx.send(id); }); }
        assert_eq!(was_asked.recv_timeout(Duration::from_secs(20)).as_deref(), Ok("0"));
        let ending = w.ending.clone(); let end = std::thread::spawn(move || w.stop());
        until("it is told to end", || ending.load(SeqCst));
        drop(go); end.join().unwrap(); // the bus answers now, and would answer each other one at once
        assert_eq!(was_asked.try_iter().count(), 0, "the bus was asked once");
        let mut ids: Vec<String> = rx.try_iter().collect(); ids.sort();
        assert_eq!(ids, ["11", "12", "13", "7"], "one by the bus, the rest by the command");
    }
    #[test] fn what_the_bus_said_with_its_answer_is_heard_at_once() {
        let click = signal("ActionInvoked", ":1.2", 7, Some("default")); let closed = signal("NotificationClosed", ":1.2", 7, None);
        for (said, want, ends) in [(closed.clone(), "7", true), ([click.clone(), closed].concat(), "7 click", true), (click, "7 click", false)] {
            let (server, its) = mpsc::channel(); let mut said = Some(said);
            let mut w = Waiters::start_with(move |_, _| { let (s, end) = Shown::stand_in(said.take().unwrap()); let _ = server.send(end); Ok(s) }).unwrap();
            let heard = Arc::new(Mutex::new(vec![])); let h = heard.clone();
            w.show(sh("exit 1"), Some(Default::default()), move |s| h.lock().unwrap().push(match s { Said::Shown(id) => id, Said::Clicked => "click".into() }));
            let mut end = its.recv_timeout(Duration::from_secs(20)).unwrap();
            until("all is heard", || heard.lock().unwrap().join(" ") == want);
            shown(&mut w, 1); // another turn: nothing is heard twice
            assert_eq!(heard.lock().unwrap().join(" "), want);
            end.set_read_timeout(Some(Duration::from_millis(if ends { 20_000 } else { 100 }))).unwrap();
            assert_eq!(matches!(end.read(&mut [0; 1]), Ok(0)), ends, "a closed one is let go, an open one is kept");
            w.stop();
        }
    }
    /// What the closing command finds of a waiter that does `does`.
    fn closed(does: &str) -> String {
        let mut w = Waiters::start().unwrap(); let (tx, rx) = mpsc::channel();
        w.show(sh(&format!("echo $$; {does}")), None, move |s| if let Said::Shown(id) = s { let _ = tx.send(id); });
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
    #[test] fn a_waiter_forks_outside_vulkan_driver_changes() {
        let o = crate::screens::size_matrix::child("screens::waiters::tests::driver_fork_handler", &crate::tmp::dir("waiters-driver")).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
    #[test] #[ignore = "registers a process-wide handler, run in isolation by a_waiter_forks_outside_vulkan_driver_changes"]
    fn driver_fork_handler() {
        use std::sync::{atomic::{AtomicBool, Ordering}, TryLockError};
        static GUARDED: AtomicBool = AtomicBool::new(false);
        // Stand in for the driver's prepare callback. No other thread uses Vulkan in this child.
        unsafe extern "C" fn prepare() {
            GUARDED.store(matches!(blade_graphics::VULKAN_LOADER.try_write(), Err(TryLockError::WouldBlock)), Ordering::SeqCst);
        }
        assert_eq!(unsafe { libc::pthread_atfork(Some(prepare), None, None) }, 0);
        Waiter::start(sh("exit 0"), Box::new(|_| {})).unwrap().end();
        assert!(GUARDED.load(Ordering::SeqCst), "the driver could unload during the waiter fork");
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
