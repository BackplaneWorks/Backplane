//! What a picture shows of a project's folder, read apart from the picture. A picture is drawn while the hub's state is read-locked, and a folder on a
//! drive that is gone answers nobody (files/reach.rs): one look at it in there and the next change of the state waits, and with it everybody.
//!
//! So a drawing never looks (`kept`): it takes what was read before. What is older than its time is read again behind it, and the views are told when
//! that is something else; what was never read is collected, read once the state is free (`read`), and the picture drawn again. A look still under way
//! after `LATE` is a folder that does not answer: the page says so (`waited`), nobody looks a second time, and the views are told when it is back.
//!
//! A press (a request with an action) is not drawn twice, for an action may be done only once. Its folder is asked before the state is locked, and it
//! looks by itself only when the folder has just answered; in a silent folder it takes what is kept, as a drawing does.
use std::{any::Any, cell::RefCell, collections::HashMap, sync::{Arc, Mutex}, time::{Duration, Instant}};

/// How long a look may take before its page says that the folder does not answer.
pub const LATE: Duration = Duration::from_secs(1);
/// The answers kept of a kind: enough for the pages of many windows, and a folder's largest listing is 4,000 rows.
const CAP: usize = 32;

type Key = (&'static str, String);
type Tell = Arc<dyn Fn() + Send + Sync>;
/// `rev`: a number of the caller's that makes an answer old when it changes (the Files watcher's count).
struct Kept { at: Instant, rev: u64, value: Option<Arc<dyn Any + Send + Sync>>, looking: Option<Instant> }
static KEPT: Mutex<Option<HashMap<Key, Kept>>> = Mutex::new(None);
fn all<R>(f: impl FnOnce(&mut HashMap<Key, Kept>) -> R) -> R { f(KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default)) }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode { /** no action: never looks */ Draw, /** an action, its folder has just answered: looks */ Press, /** an action, its folder does not answer: never looks */ Silent }
struct Now { mode: Mode, tell: Tell, missed: Vec<Look> }
thread_local! { static NOW: RefCell<Option<Now>> = const { RefCell::new(None) }; }
fn mode() -> Option<Mode> { NOW.with(|n| n.borrow().as_ref().map(|n| n.mode)) }

/// This thread draws until it is dropped.
pub struct Drawing(Option<Now>);
impl Drawing {
    pub fn start(mode: Mode, tell: Tell) -> Drawing { Drawing(NOW.with(|n| n.replace(Some(Now { mode, tell, missed: vec![] })))) }
    /// For an answer that is no window's picture (the phones' layout): `answered`, its folder has just answered.
    pub fn alone(answered: bool) -> Drawing { Drawing::start(if answered { Mode::Press } else { Mode::Silent }, Arc::new(|| {})) }
    /// The looks this drawing had to do without.
    pub fn missed(&self) -> Vec<Look> { NOW.with(|n| n.borrow_mut().as_mut().map(|n| std::mem::take(&mut n.missed)).unwrap_or_default()) }
}
impl Drop for Drawing { fn drop(&mut self) { let was = self.0.take(); NOW.with(|n| *n.borrow_mut() = was); } }

/// One look, under way from the moment it is made until it is dropped (also one that panics or has no thread).
pub struct Look { key: Key, began: Instant, f: Option<Box<dyn FnOnce(bool) + Send>> }
impl Look {
    /// `behind`: nobody waits for it, so the views are told of another answer.
    fn go(mut self, behind: bool) { if let Some(f) = self.f.take() { f(behind) } }
}
impl Drop for Look { fn drop(&mut self) { all(|m| if let Some(e) = m.get_mut(&self.key).filter(|e| e.looking == Some(self.began)) { e.looking = None }); } }

/// `look`'s answer about a project's folder for the picture being drawn; None while there is none. `every`: how old it may be. Outside a drawing this
/// is `look` itself.
pub fn kept<T: PartialEq + Clone + Send + Sync + 'static>(what: &'static str, key: &str, every: Duration, look: impl FnOnce() -> T + Send + 'static) -> Option<T> { kept_at(what, key, every, 0, look) }
pub fn kept_at<T: PartialEq + Clone + Send + Sync + 'static>(what: &'static str, key: &str, every: Duration, rev: u64, look: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let k: Key = (what, key.to_string());
    #[cfg(test)] let look = { let key = k.1.clone(); move || { crate::files::reach::tests::held_in(&key); look() } };
    let Some(mode) = mode() else { return Some(look()) };
    if mode == Mode::Press { let v = look(); put(&k, rev, v.clone()); return Some(v) }
    let (value, due, current) = all(|m| {
        let Some(e) = m.get(&k) else { return (None, true, false) };
        (e.value.clone().and_then(|v| v.downcast::<T>().ok()), e.looking.is_none() && (e.value.is_none() || e.rev != rev || e.at.elapsed() >= every), e.rev == rev)
    });
    let value = value.map(|v| (*v).clone());
    if mode == Mode::Silent || !due { return value }
    let Some(look) = begin(k, rev, look) else { return value };
    // (an answer of before the caller's count is no answer, unless the folder stays silent: the next picture has it then)
    if value.is_some() && current { behind(look); return value }
    NOW.with(|n| if let Some(n) = n.borrow_mut().as_mut() { n.missed.push(look) });
    None
}

/// The look as one under way; None when another one is.
fn begin<T: PartialEq + Clone + Send + Sync + 'static>(k: Key, rev: u64, look: impl FnOnce() -> T + Send + 'static) -> Option<Look> {
    let tell = NOW.with(|n| n.borrow().as_ref().map(|n| n.tell.clone()))?;
    let began = Instant::now();
    let mine = all(|m| {
        room(m, &k);
        let e = m.entry(k.clone()).or_insert(Kept { at: began, rev, value: None, looking: None });
        e.looking.is_none() && { e.looking = Some(began); true }
    });
    if !mine { return None }
    // the page says that its folder does not answer without anybody asking for the picture
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        let (k, tell) = (k.clone(), tell.clone());
        h.spawn(async move { tokio::time::sleep(LATE).await; if all(|m| m.get(&k).is_some_and(|e| e.looking == Some(began))) { tell() } });
    }
    let of = k.clone();
    Some(Look { key: k, began, f: Some(Box::new(move |behind| {
        let v = look();
        let other = put(&of, rev, v);
        if (other && behind) || began.elapsed() >= LATE { tell() }
    })) })
}
/// Room for `k`: the oldest answer of its kind goes, never one that is being looked for.
fn room(m: &mut HashMap<Key, Kept>, k: &Key) {
    if !m.contains_key(k) && m.keys().filter(|(w, _)| *w == k.0).count() >= CAP { if let Some(old) = m.iter().filter(|((w, _), e)| *w == k.0 && e.looking.is_none()).min_by_key(|(_, e)| e.at).map(|(k, _)| k.clone()) { m.remove(&old); } }
}
/// Keeps `v`; whether it is another answer than the one before.
fn put<T: PartialEq + Send + Sync + 'static>(k: &Key, rev: u64, v: T) -> bool {
    all(|m| {
        room(m, k);
        let e = m.entry(k.clone()).or_insert(Kept { at: Instant::now(), rev, value: None, looking: None });
        let other = e.value.as_ref().and_then(|o| o.downcast_ref::<T>()).is_none_or(|o| *o != v);
        (e.at, e.rev, e.looking) = (Instant::now(), rev, None);
        if other { e.value = Some(Arc::new(v)); }
        other
    })
}
/// On a thread of its own: one of tokio's would be waited for when the hub ends, and this one may never come back.
fn behind(look: Look) { let _ = std::thread::Builder::new().name("project-look".into()).spawn(move || look.go(true)); }

/// Does the looks, each on its own thread, and waits for them, at most `LATE`: the state is not locked here.
pub fn read(looks: Vec<Look>) {
    let (n, (tx, rx)) = (looks.len(), std::sync::mpsc::channel::<()>());
    for l in looks { let tx = tx.clone(); let _ = std::thread::Builder::new().name("project-look".into()).spawn(move || { l.go(false); let _ = tx.send(()); }); }
    drop(tx);
    let until = Instant::now() + LATE + Duration::from_millis(20);
    for _ in 0..n { if rx.recv_timeout(until.saturating_duration_since(Instant::now())).is_err() && Instant::now() >= until { return } }
}

/// Whether the folder this answer comes from does not answer.
pub fn waited(what: &'static str, key: &str) -> bool {
    mode() == Some(Mode::Silent) || mode().is_some() && all(|m| m.get(&(what, key.to_string())).and_then(|e| e.looking).is_some_and(|t| t.elapsed() >= LATE))
}
/// Whether this thread may look itself (no drawing, or a press whose folder has answered).
pub fn looks() -> bool { !matches!(mode(), Some(Mode::Draw | Mode::Silent)) }
/// Whether the file is there; a file nobody could look at yet counts as there, so a page never says that it is gone.
pub fn is_file(path: &str) -> bool { let p = path.to_string(); kept("there", path, LATE, move || std::path::Path::new(&p).is_file()).unwrap_or(true) }
/// The words for a folder that does not answer.
pub fn words(root: &str) -> String { crate::files::reach::Silent(root.to_string()).to_string() }

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    fn told() -> (Arc<AtomicUsize>, Tell) { let n = Arc::new(AtomicUsize::new(0)); let m = n.clone(); (n, Arc::new(move || { m.fetch_add(1, SeqCst); })) }
    fn until(what: &str, f: impl Fn() -> bool) { let t = Instant::now(); while !f() { assert!(t.elapsed() < Duration::from_secs(20), "{what}"); std::thread::sleep(Duration::from_millis(2)) } }

    /// A drawing never looks itself: without an answer it goes on without one, the look is done after it, and what is old is read again behind it.
    #[test] fn a_drawing_takes_what_was_read_and_never_looks() {
        let (n, tell) = told(); let me = std::thread::current().id(); let looks = Arc::new(AtomicUsize::new(0));
        let look = |v: u32| { let l = looks.clone(); move || { assert_ne!(std::thread::current().id(), me, "looked while drawing"); l.fetch_add(1, SeqCst); v } };
        let d = Drawing::start(Mode::Draw, tell);
        assert_eq!(kept("t-draw", "a", Duration::from_secs(60), look(1)), None);
        assert_eq!(kept("t-draw", "a", Duration::from_secs(60), look(9)), None, "one look at a time"); let m = d.missed(); assert_eq!(m.len(), 1);
        read(m); assert_eq!(kept("t-draw", "a", Duration::from_secs(60), look(9)), Some(1)); assert!(d.missed().is_empty()); assert_eq!((looks.load(SeqCst), n.load(SeqCst)), (1, 0), "the picture is drawn again anyway");
        // old: the picture has what there is, and the views are told of another answer only
        assert_eq!(kept("t-draw", "a", Duration::ZERO, look(1)), Some(1)); until("read behind the picture", || looks.load(SeqCst) == 2 && !all(|m| m[&("t-draw", "a".to_string())].looking.is_some())); assert_eq!(n.load(SeqCst), 0);
        assert_eq!(kept("t-draw", "a", Duration::ZERO, look(2)), Some(1)); until("told", || n.load(SeqCst) == 1); assert_eq!(kept("t-draw", "a", Duration::from_secs(60), look(9)), Some(2));
        // another count of the caller's: no answer until it is read again
        assert_eq!(kept_at("t-draw", "a", Duration::from_secs(60), 5, look(3)), None); read(d.missed()); assert_eq!(kept_at("t-draw", "a", Duration::from_secs(60), 5, look(9)), Some(3));
        drop(d); let own = Arc::new(AtomicUsize::new(0)); let o = own.clone(); assert_eq!(kept("t-draw", "a", Duration::from_secs(60), move || { o.fetch_add(1, SeqCst); 7u32 }), Some(7)); assert_eq!(own.load(SeqCst), 1, "outside a drawing it looks");
    }

    /// A look that does not come back: the drawing waits for it once, at most `LATE`, says so from then on without another look, and is told when it is back.
    #[test] fn a_look_that_does_not_come_back_is_said_and_not_repeated() {
        let (n, tell) = told(); let gate = Arc::new(Mutex::new(())); let shut = gate.lock().unwrap(); let looks = Arc::new(AtomicUsize::new(0));
        let look = || { let (g, l) = (gate.clone(), looks.clone()); move || { l.fetch_add(1, SeqCst); drop(g.lock().unwrap_or_else(|e| e.into_inner())); 4u32 } };
        let d = Drawing::start(Mode::Draw, tell);
        assert_eq!(kept("t-late", "a", Duration::ZERO, look()), None); assert!(!waited("t-late", "a"));
        let t = Instant::now(); read(d.missed()); assert!(t.elapsed() >= LATE);
        for _ in 0..20 { assert_eq!(kept("t-late", "a", Duration::ZERO, look()), None); assert!(waited("t-late", "a") && d.missed().is_empty()); }
        assert_eq!(looks.load(SeqCst), 1); drop(shut); until("told when it is back", || n.load(SeqCst) == 1);
        assert_eq!(kept("t-late", "a", Duration::from_secs(60), look()), Some(4)); assert!(!waited("t-late", "a"));
    }

    /// A press looks itself when its folder has answered, and in a silent folder takes what is kept.
    #[test] fn a_press_looks_only_when_its_folder_answered() {
        let (_n, tell) = told();
        { let d = Drawing::start(Mode::Press, tell.clone()); assert_eq!(kept("t-press", "a", Duration::from_secs(60), || 1u32), Some(1)); assert_eq!(kept("t-press", "a", Duration::from_secs(60), || 2u32), Some(2)); assert!(d.missed().is_empty()); }
        let d = Drawing::start(Mode::Silent, tell); let no = || -> u32 { panic!("looked in a silent folder") };
        assert_eq!(kept("t-press", "a", Duration::ZERO, no), Some(2)); assert_eq!(kept("t-press", "b", Duration::ZERO, no), None); assert!(waited("t-press", "a") && d.missed().is_empty());
    }
}
