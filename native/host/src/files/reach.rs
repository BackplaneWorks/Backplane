//! A project's folder may be on a drive that is gone or in a computer that sleeps: whatever asks such a folder waits for as long as it stays away, and
//! nothing can end that wait. So a folder is asked here first, by one thread of its own that nobody else needs, and one at a time for a folder: no hub
//! worker and no lock waits with it. Past `WAIT` the answer is `Silent`; until the thread comes back everybody who asks gets that at once, and once it
//! has come back the folder is asked again. `Silent` is never "not a repository", an empty list or a missing folder.
use std::{collections::HashMap, future::Future, path::Path, sync::Mutex, time::{Duration, Instant}};
use tokio::sync::watch;

/// How long a folder may take: a sleeping disk starts and a network drive connects again within it. And shorter than any client waits for a reply (the
/// web 20 s, Android 25 s): the first request would else end in "timed out" there and never have the words.
const WAIT: Duration = Duration::from_secs(15);
/// The reply's `code` for it.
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
        serde_json::json!({"t":"reply","id":id,"ok":false,"error":t,"code":CODE,"result":{"text":t,"thread":thread,"code":CODE,"folder":self.0}})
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

/// Whether `dir` is a folder, or that it does not answer.
pub async fn ask(dir: &str) -> Result<bool, Silent> { ask_for(dir, WAIT).await }
/// `ask` for somebody who cannot wait that long (a window's own loop): `Silent` after `most`, while the check goes on.
pub async fn ask_for(dir: &str, most: Duration) -> Result<bool, Silent> {
    let (mut done, began) = begin(dir);
    let left = most_wait(dir).saturating_sub(began.elapsed()).min(most);
    if left.is_zero() { return Err(Silent(dir.to_string())) }
    let r = match tokio::time::timeout(left, done.wait_for(Option::is_some)).await { Ok(Ok(v)) => Ok(*v == Some(true)), _ => Err(Silent(dir.to_string())) }; r
}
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
    if let Some(mut end) = mine { let _ = std::thread::Builder::new().name("folder".into()).stack_size(128 << 10).spawn(move || { #[cfg(test)] tests::held(&end.0); end.2 = Path::new(&end.0).is_dir(); }); }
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
    let h = tokio::runtime::Handle::current();
    Ok(blocking(move || h.block_on(f())).await)
}
/// `canonical::design_root` of a folder that answers.
pub async fn design_root(dir: &str) -> Result<String, Silent> { let d = dir.to_string(); apart(dir, move || async move { super::kicad::canonical::design_root(&d) }).await }

#[cfg(test)]
pub mod tests;
