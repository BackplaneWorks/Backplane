//! The device's settings and the Improvements draft are written on one thread of their own, in the order asked: a rename over an existing file waits for the disk, on a
//! busy one a third of a second, and the window would stand still for it. Only such short writes belong here, none that syncs (waiting_files.rs has its own thread): a
//! hand-off, a change of hub and the end of the window wait until all of it is done.
use std::{path::{Path, PathBuf}, sync::{mpsc, Mutex, OnceLock}};

/// Writes or removes one file; false: it did not work.
type Job = Box<dyn FnOnce() -> bool + Send>;
enum Msg { Do(PathBuf, Job, Option<mpsc::Sender<bool>>), Flush(mpsc::Sender<()>) }
static WRITER: OnceLock<Mutex<mpsc::Sender<Msg>>> = OnceLock::new();

/// Of the writes of one file that wait, only the newest is done; one somebody waits for is always done.
fn work(rx: mpsc::Receiver<Msg>) {
    while let Ok(first) = rx.recv() {
        let all: Vec<Msg> = std::iter::once(first).chain(rx.try_iter()).collect();
        let last: std::collections::HashMap<PathBuf, usize> = all.iter().enumerate().filter_map(|(i, m)| match m { Msg::Do(p, ..) => Some((p.clone(), i)), Msg::Flush(_) => None }).collect();
        for (i, m) in all.into_iter().enumerate() {
            match m {
                Msg::Do(p, _, None) if last[&p] != i => {}
                Msg::Do(_, job, ack) => { let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or(false); if let Some(a) = ack { let _ = a.send(ok); } }
                Msg::Flush(ack) => { let _ = ack.send(()); }
            }
        }
    }
}
/// Handed over; without the thread, done here.
fn send(m: Msg) {
    let tx = WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        if let Err(e) = std::thread::Builder::new().name("small-files".into()).spawn(move || work(rx)) { eprintln!("small files are written by the window: {e}"); }
        Mutex::new(tx)
    });
    let back = tx.lock().unwrap_or_else(|e| e.into_inner()).send(m);
    if let Err(mpsc::SendError(Msg::Do(_, job, ack))) = back { let ok = job(); if let Some(a) = ack { let _ = a.send(ok); } }
}
/// Soon, and after what was asked for before it.
pub fn soon(path: &Path, job: impl FnOnce() -> bool + Send + 'static) { send(Msg::Do(path.to_path_buf(), Box::new(job), None)); }
/// Now: what comes next needs the file. Whether it worked.
pub fn now(path: &Path, job: impl FnOnce() -> bool + Send + 'static) -> bool {
    let (ack, done) = mpsc::channel(); send(Msg::Do(path.to_path_buf(), Box::new(job), Some(ack))); done.recv().unwrap_or(false)
}
/// Waits until all that was asked for is done. Without the thread there is nothing to wait for: the answer's other end is gone, and this returns at once.
pub fn flush() {
    if WRITER.get().is_none() { return }
    let (ack, done) = mpsc::channel(); send(Msg::Flush(ack)); let _ = done.recv();
}

// Files written or removed by the thread that asks: 0 on the window's (tests).
#[cfg(test)] thread_local! { pub static HERE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)] pub fn count() { HERE.with(|n| n.set(n.get() + 1)) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    /// A queue of its own, so nothing else in this program is in it: ten writes that wait become one, one that is waited for is done, and a removal stays the last.
    #[test] fn only_the_newest_of_what_waits_is_written_and_in_order() {
        let (tx, rx) = mpsc::channel(); let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let job = |s: String| -> Job { let l = log.clone(); Box::new(move || { l.lock().unwrap().push(s); true }) };
        for i in 0..10 { tx.send(Msg::Do("a".into(), job(format!("a{i}")), None)).unwrap(); }
        let (ack, done) = mpsc::channel();
        tx.send(Msg::Do("b".into(), job("b0".into()), Some(ack))).unwrap(); tx.send(Msg::Do("b".into(), job("b1".into()), None)).unwrap();
        tx.send(Msg::Do("c".into(), job("c0".into()), None)).unwrap(); tx.send(Msg::Do("c".into(), job("c gone".into()), None)).unwrap();
        drop(tx); work(rx);
        assert_eq!(*log.lock().unwrap(), ["a9", "b0", "b1", "c gone"]); assert_eq!(done.try_recv(), Ok(true));
    }
    #[test] fn a_job_that_panics_is_a_failure_and_the_thread_goes_on() {
        let p = Path::new("small-files-panic"); assert!(!now(p, || panic!("on purpose"))); assert!(!now(p, || false)); assert!(now(p, || true));
    }
}
