//! A project's folder may be on a drive that is gone or in a computer that sleeps: whatever asks such a folder waits for as long as it stays away, and
//! nothing can end that wait. So a folder is asked here first, by one thread of its own that nobody else needs, and one at a time for a folder: no hub
//! worker and no lock waits with it. Past `WAIT` the answer is `Silent`; until the thread comes back everybody who asks gets that at once, and once it
//! has come back the folder is asked again. `Silent` is never "not a repository", an empty list or a missing folder.
use std::{any::Any, collections::HashMap, future::Future, path::Path, sync::{Arc, Mutex}, time::{Duration, Instant}};
use tokio::sync::watch;

/// How long a folder may take: a sleeping disk starts and a network drive connects again within it. And shorter than any client waits for a reply (the
/// web 20 s, Android 25 s): the first request would else end in "timed out" there and never have the words.
const WAIT: Duration = Duration::from_secs(15);
/// The reply's code for it: `code` for the desktop's line, `errorCode` for the phones' and the web's (data/mod.rs passes that one on).
pub const CODE: &str = "folder-silent";

/// The folder did not answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Silent(pub String);
impl std::fmt::Display for Silent {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "This project's folder does not answer: {}. Is its drive connected?", self.0) }
}
impl From<Silent> for String { fn from(s: Silent) -> String { s.to_string() } }
impl Silent {
    /// The refusal of a request about `thread`; `result.diff` for a client that shows a failed diff's text (session/pages.rs).
    pub fn reply(&self, id: &serde_json::Value, thread: &str) -> serde_json::Value {
        let t = self.to_string();
        serde_json::json!({"t":"reply","id":id,"ok":false,"error":t,"code":CODE,"errorCode":CODE,"result":{"text":t,"thread":thread,"code":CODE,"folder":self.0}})
    }
}

struct Check { done: watch::Receiver<Option<bool>>, began: Instant }
/// The checks under way, by folder. Held only to look something up: never while a folder is asked.
static CHECKS: Mutex<Option<HashMap<String, Check>>> = Mutex::new(None);
fn checks<T>(f: impl FnOnce(&mut HashMap<String, Check>) -> T) -> T { f(CHECKS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default)) }
/// The check's end, however it ends: the next one asks the folder anew, and those who waited have their answer (a check that could not start: the folder is
/// taken to be there, and the work itself finds out).
struct End(String, watch::Sender<Option<bool>>, bool);
impl Drop for End { fn drop(&mut self) { checks(|m| m.remove(&self.0)); self.1.send_replace(Some(self.2)); } }

/// How long a request waits for a folder before whoever asked is told: as in `waited`, longer than a folder that is there takes.
const TOLD: Duration = Duration::from_secs(1);
fn told_after(_dir: &str) -> Duration { #[cfg(test)] if tests::silent(_dir) { return Duration::from_millis(300) } TOLD }
/// `waits`: the folders it waits for just now (a request may ask two at once); told with the first and the last.
struct Tell { waits: std::sync::atomic::AtomicUsize, f: Box<dyn Fn(bool) + Send + Sync> }
tokio::task_local! { static TELL: Arc<Tell>; }
/// `f`, a request of somebody who sees it wait: `tell(true)` once it has waited for a folder for a while, and `tell(false)` as soon as it waits for that no
/// more, however that ends. Nothing else it waits for (a push over a slow line) is ever told so.
pub async fn telling<F: Future>(tell: impl Fn(bool) + Send + Sync + 'static, f: F) -> F::Output { TELL.scope(Arc::new(Tell { waits: 0.into(), f: Box::new(tell) }), f).await }
struct Told(Arc<Tell>);
impl Told { fn new(t: Arc<Tell>) -> Told { if t.waits.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 { (t.f)(true) } Told(t) } }
impl Drop for Told { fn drop(&mut self) { if self.0.waits.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 { (self.0.f)(false) } } }

/// Whether `dir` is a folder, or that it does not answer.
pub async fn ask(dir: &str) -> Result<bool, Silent> { ask_for(dir, WAIT).await }
/// `ask` for somebody who cannot wait that long (a window's own loop): `Silent` after `most`, while the check goes on.
pub async fn ask_for(dir: &str, most: Duration) -> Result<bool, Silent> {
    let (mut done, began) = begin(dir);
    let left = most_wait(dir).saturating_sub(began.elapsed()).min(most);
    if left.is_zero() { return Err(Silent(dir.to_string())) }
    let until = tokio::time::Instant::now() + left;
    let _told = match TELL.try_with(Clone::clone) { Err(_) => None, Ok(tell) => {
        let soon = tokio::time::Instant::now() + told_after(dir).saturating_sub(began.elapsed());
        if soon >= until || tokio::time::timeout_at(soon, done.wait_for(Option::is_some)).await.is_ok() { None } else { Some(Told::new(tell)) }
    } };
    let r = match tokio::time::timeout_at(until, done.wait_for(Option::is_some)).await { Ok(Ok(v)) => Ok(*v == Some(true)), _ => Err(Silent(dir.to_string())) }; r
}
/// How long `ask_here` waits for somebody who only wants to show what is known.
pub const GLANCE: Duration = Duration::from_millis(250);
/// `ask` on a thread that may wait and has no runtime to wait with (a window's press, present/offdisk.rs): `Silent` once the folder has been waited for
/// for `most`, whoever began it.
pub fn ask_here(dir: &str, most: Duration) -> Result<bool, Silent> {
    let (done, began) = begin(dir); let most = most_wait(dir).min(most);
    loop {
        if let Some(there) = *done.borrow() { return Ok(there) }
        let took = began.elapsed(); if took >= most { return Err(Silent(dir.to_string())) }
        std::thread::sleep(if took < Duration::from_millis(2) { Duration::from_micros(50) } else { Duration::from_millis(2) });
    }
}
fn most_wait(_dir: &str) -> Duration { #[cfg(test)] if tests::silent(_dir) { return tests::WAIT } WAIT }
/// The check of `dir` that is under way, or a new one.
fn begin(dir: &str) -> (watch::Receiver<Option<bool>>, Instant) {
    let (done, began, mine) = checks(|m| {
        if let Some(c) = m.get(dir) { return (c.done.clone(), c.began, None) }
        let ((tx, done), began) = (watch::channel(None), Instant::now());
        m.insert(dir.to_string(), Check { done: done.clone(), began }); (done, began, Some(End(dir.to_string(), tx, true)))
    });
    // a thread of its own and not one of tokio's: whatever ends a runtime waits for those, and this one may never come back
    if let Some(mut end) = mine { let _ = std::thread::Builder::new().name("folder".into()).stack_size(128 << 10).spawn(move || { #[cfg(test)] tests::held(&end.0); end.2 = Path::new(&end.0).is_dir(); drop(end); }); }
    (done, began)
}
/// That `dir` is being waited for, longer than a folder that is there takes. Starts no check and waits for none.
pub fn waited(dir: &str) -> Option<Silent> { checks(|m| m.get(dir).is_some_and(|c| c.began.elapsed() > Duration::from_secs(1))).then(|| Silent(dir.to_string())) }
/// How long the check of `dir` that is under way has been, if there is one.
pub fn since(dir: &str) -> Option<Duration> { checks(|m| m.get(dir).map(|c| c.began.elapsed())) }
/// `f` on a thread that may wait: for code that asks a folder directly. Only after `ask` said the folder answers.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(f).await { Ok(t) => t, Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()), Err(_) => std::future::pending().await } // (the hub ends)
}
/// All of `f`'s work about `dir` once the folder has answered, on a thread that may wait: git's helpers look at files directly between their gits, and
/// a drive that goes in the middle then holds that thread and no hub worker.
pub async fn apart<T: Send + 'static, F: Future<Output = T>>(dir: &str, f: impl FnOnce() -> F + Send + 'static) -> Result<T, Silent> {
    ask(dir).await?;
    let h = tokio::runtime::Handle::current(); let (tx, done) = tokio::sync::oneshot::channel();
    // a thread of its own here too (see `begin`): `f` waits for its gits with the runtime's own watch. A runtime that ends in the middle stops that watch first and
    // then waits for tokio's threads: neither ever ended, and a test that was over held its whole suite.
    std::thread::Builder::new().name("folder-work".into()).spawn(move || { let _ = tx.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.block_on(f())))); }).expect("a thread for a folder's work");
    match done.await { Ok(Ok(t)) => Ok(t), Ok(Err(p)) => std::panic::resume_unwind(p), Err(_) => std::future::pending().await } // (the hub ends)
}
/// `canonical::design_root` of a folder that answers.
pub async fn design_root(dir: &str) -> Result<String, Silent> {
    use super::kicad::canonical;
    // Every viewer watch checks reachability. Only a worktree can need a
    // second thread to look for a hardware project in its main checkout.
    if canonical::split_worktree(dir).is_none() {
        ask(dir).await?;
        return Ok(dir.to_owned())
    }
    let d = dir.to_owned();
    apart(dir, move || async move { canonical::design_root(&d) }).await
}

/// How long somebody waits for a look at a folder who can go on with what was seen there last (`known`).
pub const SOON: Duration = Duration::from_millis(250);
type Of = (&'static str, String);
/// What was seen in a folder last, and the look under way: whether it is over, and since when.
struct Known { value: Option<Arc<dyn Any + Send + Sync>>, looking: Option<(watch::Receiver<bool>, Instant)>, used: Instant }
static KNOWN: Mutex<Option<HashMap<Of, Known>>> = Mutex::new(None);
fn all_known<R>(f: impl FnOnce(&mut HashMap<Of, Known>) -> R) -> R { f(KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default)) }
/// The look's end, however it ends.
struct Over(Of, watch::Sender<bool>);
impl Drop for Over { fn drop(&mut self) { all_known(|m| if let Some(k) = m.get_mut(&self.0) { k.looking = None }); self.1.send_replace(true); } }

/// `look`'s answer about `dir` for work that must go on without the folder (an agent's tool list, which is made before every tool): looked for anew on a
/// thread of its own, one at a time for a folder and `what`, and waited for `most` from its beginning. Past that the answer is what was seen last, or None
/// if nothing ever was; the look goes on behind it, and until it is over everybody has that answer at once.
pub async fn known<T: Clone + Send + Sync + 'static>(what: &'static str, dir: &str, most: Duration, look: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let of: Of = (what, dir.to_string());
    let (mut over, began, mine) = all_known(|m| {
        if !m.contains_key(&of) && m.len() >= 256 { if let Some(old) = m.iter().filter(|(_, k)| k.looking.is_none()).min_by_key(|(_, k)| k.used).map(|(o, _)| o.clone()) { m.remove(&old); } }
        let now = Instant::now(); let k = m.entry(of.clone()).or_insert_with(|| Known { value: None, looking: None, used: now }); k.used = now;
        if let Some((over, began)) = &k.looking { return (over.clone(), *began, None) }
        let (tx, over) = watch::channel(false); k.looking = Some((over.clone(), now)); (over, now, Some(Over(of.clone(), tx)))
    });
    if let Some(end) = mine { let _ = std::thread::Builder::new().name("folder-look".into()).spawn(move || {
        #[cfg(test)] tests::held_in(&end.0.1);
        let v: Arc<dyn Any + Send + Sync> = Arc::new(look()); all_known(|m| if let Some(k) = m.get_mut(&end.0) { k.value = Some(v) }); drop(end);
    }); }
    let left = most.saturating_sub(began.elapsed());
    if !left.is_zero() { let _ = tokio::time::timeout(left, over.wait_for(|o| *o)).await; }
    all_known(|m| m.get(&of).and_then(|k| k.value.clone())).and_then(|v| v.downcast_ref::<T>().cloned())
}

#[cfg(test)]
pub mod tests;
