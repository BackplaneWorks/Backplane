//! What a picture shows of a project's folder, read apart from the picture. A picture is drawn while the hub's state is read-locked, and a folder on a
//! drive that is gone answers nobody (files/reach.rs): one look at it in there and the next change of the state waits, and with it everybody.
//!
//! So a drawing never looks (`kept`): it takes what was read before. What is older than its time is read again behind it, and the views are told when
//! that is something else; what was never read is collected, read once the state is free (`read`), and the picture drawn again.
//!
//! A sleeping disk takes seconds and is no lost one: until `SAY` the page keeps what it had, or shows that it loads. A look still under way then is a
//! folder that does not answer: the page says so (`waited`) and nobody looks a second time. The views are told of a look's end only when somebody was
//! left without an answer or has an older one, and a look that took long rests as long before the next.
//!
//! An action is done once. Edits to the view alone use kept answers and start missing or overdue looks in the background. Other presses
//! ask the folder before the state is locked and look by themselves only when it has just answered. A silent folder uses kept answers.
use std::{any::Any, cell::RefCell, collections::HashMap, sync::{Arc, Mutex}, time::{Duration, Instant}};

/// How long a picture, or a press, waits for the folder in all.
pub const LATE: Duration = Duration::from_secs(1);
/// How long a folder may take before a page says that it does not answer: a sleeping disk starts within it.
pub const SAY: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 10 });
/// A look that took longer than this rests as long as it took (at most `SAY`).
const SLOW: Duration = Duration::from_millis(200);
/// The answers kept of a kind. Whole listings and pages: enough for many windows, and a folder's largest listing is 4,000 rows. The rest is a word or a
/// path, asked for each file of each tile on show.
fn cap(what: &str) -> usize { if matches!(what, "files" | "mech" | "mech-parts" | "file-page" | "gerber-files") { 32 } else { 512 } }

type Key = (&'static str, String);
type Tell = Arc<dyn Fn() + Send + Sync>;
/// `rev`: a number of the caller's that makes an answer old when it changes (the Files watcher's count). `took`: how long the last look did.
/// `owed`: a picture was left without an answer, or says that there is none; `old`: one was drawn with this answer while a look was under way.
/// `woken`: the views are told when a newer `rev` may be read.
struct Kept { at: Instant, took: Duration, rev: u64, value: Option<Arc<dyn Any + Send + Sync>>, looking: Option<Instant>, owed: bool, old: bool, woken: bool }
impl Kept { fn new(rev: u64) -> Kept { Kept { at: Instant::now(), took: Duration::ZERO, rev, value: None, looking: None, owed: false, old: false, woken: false } } }
static KEPT: Mutex<Option<HashMap<Key, Kept>>> = Mutex::new(None);
fn all<R>(f: impl FnOnce(&mut HashMap<Key, Kept>) -> R) -> R { f(KEPT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default)) }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Draw,             // may draw again after reading missing answers
    Cached,           // one pass, even on a miss
    Press,            // the folder has just answered
    Silent(Duration), // how long the folder has not answered
}
/// Only actions whose result is independent of the project files can skip asking the folder.
pub(super) fn for_action(action: &str, ask: impl FnOnce() -> Option<Duration>) -> Mode {
    match action {
        "" => Mode::Draw,
        "draft" | "fold" | "project-fold" | "proj-find-q" | "native-sidebar-page" => Mode::Cached,
        _ => ask().map_or(Mode::Press, Mode::Silent),
    }
}
struct Now { mode: Mode, tell: Option<Tell>, missed: Vec<Look> }
thread_local! { static NOW: RefCell<Option<Now>> = const { RefCell::new(None) }; }
fn mode() -> Option<Mode> { NOW.with(|n| n.borrow().as_ref().map(|n| n.mode)) }

/// This thread draws until it is dropped.
pub struct Drawing(Option<Now>);
impl Drawing {
    pub fn start(mode: Mode, tell: Tell) -> Drawing { Drawing::of(mode, Some(tell)) }
    /// For an answer that is no window's picture (the phones' layout), so nobody is told later: `answered`, its folder has just answered; else it has
    /// what is kept, and no look is made for it.
    pub fn alone(answered: bool) -> Drawing { Drawing::of(if answered { Mode::Press } else { Mode::Silent(Duration::ZERO) }, None) }
    fn of(mode: Mode, tell: Option<Tell>) -> Drawing { Drawing(NOW.with(|n| n.replace(Some(Now { mode, tell, missed: vec![] })))) }
    /// The looks this drawing had to do without.
    pub fn missed(&self) -> Vec<Look> { NOW.with(|n| n.borrow_mut().as_mut().map(|n| std::mem::take(&mut n.missed)).unwrap_or_default()) }
}
impl Drop for Drawing { fn drop(&mut self) { let was = self.0.take(); NOW.with(|n| *n.borrow_mut() = was); } }

/// One look, under way from the moment it is made until it is dropped (also one that panics or has no thread).
pub struct Look { key: Key, began: Instant, f: Option<Box<dyn FnOnce() + Send>> }
impl Look { fn go(mut self) { if let Some(f) = self.f.take() { f() } } }
impl Drop for Look { fn drop(&mut self) { all(|m| if let Some(e) = m.get_mut(&self.key).filter(|e| e.looking == Some(self.began)) { e.looking = None }); } }

/// `look`'s answer about a project's folder for the picture being drawn; None while there is none. `every`: how old it may be. Outside a drawing this
/// is `look` itself.
pub fn kept<T: PartialEq + Clone + Send + Sync + 'static>(what: &'static str, key: &str, every: Duration, look: impl FnOnce() -> T + Send + 'static) -> Option<T> { kept_at(what, key, every, 0, look) }
pub fn kept_at<T: PartialEq + Clone + Send + Sync + 'static>(what: &'static str, key: &str, every: Duration, rev: u64, look: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let k: Key = (what, key.to_string());
    #[cfg(test)] let look = { let key = k.1.clone(); move || { crate::files::reach::tests::held_in(&key); look() } };
    let Some(mode) = mode() else { return Some(look()) };
    if mode == Mode::Press { let t = Instant::now(); let v = look(); put(&k, rev, v.clone(), t.elapsed(), None); return Some(v) }
    let silent = matches!(mode, Mode::Silent(_));
    let can_wait = mode == Mode::Draw;
    // (value, whether to look now, whether the picture may wait for that, when a newer count may be read)
    let (value, due, waits, wake) = all(|m| {
        let Some(e) = m.get_mut(&k) else { return (None, true, can_wait, None) };
        let value = e.value.clone().and_then(|v| v.downcast::<T>().ok());
        if e.looking.is_some() { if value.is_some() { e.old = true } else { e.owed = true } return (value, false, false, None) }
        if value.is_none() { return (None, true, can_wait, None) }
        let (age, rest) = (e.at.elapsed(), if e.took > SLOW { e.took.min(SAY) } else { Duration::ZERO });
        if silent || age >= rest && (e.rev != rev || age >= every) { return (value, true, can_wait && e.rev != rev && e.took < LATE, None) }
        let wake = (e.rev != rev && !e.woken).then(|| rest.saturating_sub(age)); if wake.is_some() { e.woken = true }
        (value, false, false, wake)
    });
    if let Some(rest) = wake { wake_after(k.clone(), rest) }
    let value = value.map(|v| (*v).clone());
    if !due { return value }
    let Some(look) = begin(k, rev, look) else { return value };
    // (an answer of before the caller's count is no answer, unless the folder takes long: the next picture has it then)
    if waits { NOW.with(|n| if let Some(n) = n.borrow_mut().as_mut() { n.missed.push(look) }); return None }
    // A one-pass view keeps even a listing from before a watcher change until its replacement is ready.
    all(|m| if let Some(e) = m.get_mut(&look.key) { if silent || value.is_none() { e.owed = true } else { e.old = true } });
    behind(look); value
}

/// The look as one under way; None when another one is, or nobody could be told of its end.
fn begin<T: PartialEq + Clone + Send + Sync + 'static>(k: Key, rev: u64, look: impl FnOnce() -> T + Send + 'static) -> Option<Look> {
    let tell = NOW.with(|n| n.borrow().as_ref().and_then(|n| n.tell.clone()))?;
    let began = Instant::now();
    let mine = all(|m| {
        room(m, &k);
        let e = m.entry(k.clone()).or_insert_with(|| Kept::new(rev));
        e.looking.is_none() && { e.looking = Some(began); true }
    });
    if !mine { return None }
    // the page says that its folder does not answer without anybody asking for the picture
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        let (k, tell) = (k.clone(), tell.clone());
        h.spawn(async move { tokio::time::sleep(SAY).await; if all(|m| m.get_mut(&k).filter(|e| e.looking == Some(began)).map(|e| e.owed = true).is_some()) { tell() } });
    }
    let of = k.clone();
    Some(Look { key: k, began, f: Some(Box::new(move || { let v = look(); if put(&of, rev, v, began.elapsed(), Some(began)) { tell() } })) })
}
/// The views are told when the rest of a slow folder is over: its count has changed meanwhile.
fn wake_after(k: Key, rest: Duration) {
    let (Some(tell), Ok(h)) = (NOW.with(|n| n.borrow().as_ref().and_then(|n| n.tell.clone())), tokio::runtime::Handle::try_current()) else { return };
    h.spawn(async move { tokio::time::sleep(rest).await; if all(|m| m.get_mut(&k).is_some_and(|e| std::mem::take(&mut e.woken))) { tell() } });
}
/// Room for `k`: the oldest answer of its kind goes, never one that is being looked for.
fn room(m: &mut HashMap<Key, Kept>, k: &Key) {
    if !m.contains_key(k) && m.keys().filter(|(w, _)| *w == k.0).count() >= cap(k.0) { if let Some(old) = m.iter().filter(|((w, _), e)| *w == k.0 && e.looking.is_none()).min_by_key(|(_, e)| e.at).map(|(k, _)| k.clone()) { m.remove(&old); } }
}
/// Keeps `v`. `look`: the beginning of the look it comes from, None for a press's own. Whether the views are to be told: a picture was left without an
/// answer, or has another one.
fn put<T: PartialEq + Send + Sync + 'static>(k: &Key, rev: u64, v: T, took: Duration, look: Option<Instant>) -> bool {
    all(|m| {
        room(m, k);
        let e = m.entry(k.clone()).or_insert_with(|| Kept::new(rev));
        // (a press has read it meanwhile: this look is the older one)
        let newest = look.is_none() || e.looking == look;
        let other = newest && e.value.as_ref().and_then(|o| o.downcast_ref::<T>()).is_none_or(|o| *o != v);
        if newest { (e.at, e.took, e.rev, e.looking, e.woken) = (Instant::now(), took, rev, None, false); }
        if other { e.value = Some(Arc::new(v)); }
        // (what a press has read is told by the look that was under way, when it ends)
        if look.is_none() { e.owed |= other && e.old; return false }
        std::mem::take(&mut e.owed) | (std::mem::take(&mut e.old) && other)
    })
}
/// On a thread of its own, not one of tokio's: this one may never come back, and whatever ends a runtime waits for those.
fn behind(look: Look) { let _ = std::thread::Builder::new().name("project-look".into()).spawn(move || look.go()); }

/// Does the looks, each on its own thread, and waits for them until `until`: the state is not locked here.
pub fn read(looks: Vec<Look>, until: Instant) {
    let (n, (tx, rx)) = (looks.len(), std::sync::mpsc::channel::<()>());
    for l in looks { let tx = tx.clone(); let _ = std::thread::Builder::new().name("project-look".into()).spawn(move || { l.go(); let _ = tx.send(()); }); }
    drop(tx);
    for _ in 0..n { if rx.recv_timeout(until.saturating_duration_since(Instant::now())).is_err() { return } }
}
/// Does the looks for a picture that went without them: the views are told when they are done.
pub fn later(looks: Vec<Look>) { for l in looks { all(|m| if let Some(e) = m.get_mut(&l.key) { e.owed = true }); behind(l) } }

/// Whether the folder this answer comes from does not answer: it has been waited for longer than a sleeping disk takes.
pub fn waited(what: &'static str, key: &str) -> bool {
    match mode() { None | Some(Mode::Press) => return false, Some(Mode::Silent(so_long)) if so_long >= SAY => return true, _ => {} }
    all(|m| m.get(&(what, key.to_string())).and_then(|e| e.looking).is_some_and(|t| t.elapsed() >= SAY))
}
/// Whom to tell of what a drawing had to do without, for a place that has its own way to read it.
pub fn teller() -> Option<Tell> { NOW.with(|n| n.borrow().as_ref().and_then(|n| n.tell.clone())) }
/// Whether this thread may look itself (no drawing, or a press whose folder has answered).
pub fn looks() -> bool { matches!(mode(), None | Some(Mode::Press)) }
/// Whether the file is there; a file nobody could look at yet counts as there, so a page never says that it is gone.
pub fn is_file(path: &str) -> bool { let p = path.to_string(); kept("there", path, LATE, move || std::path::Path::new(&p).is_file()).unwrap_or(true) }
/// The words for a folder that does not answer.
pub fn words(root: &str) -> String { crate::files::reach::Silent(root.to_string()).to_string() }

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    const LONG: Duration = Duration::from_secs(60);
    fn told() -> (Arc<AtomicUsize>, Tell) { let n = Arc::new(AtomicUsize::new(0)); let m = n.clone(); (n, Arc::new(move || { m.fetch_add(1, SeqCst); })) }
    fn until(what: &str, f: impl Fn() -> bool) { let t = Instant::now(); while !f() { assert!(t.elapsed() < Duration::from_secs(20), "{what}"); std::thread::sleep(Duration::from_millis(2)) } }
    fn looking(what: &'static str) -> bool { all(|m| m[&(what, "a".to_string())].looking.is_some()) }
    fn soon() -> Instant { Instant::now() + LATE }

    /// A drawing never looks itself: without an answer it goes on without one, the look is done after it, and what is old is read again behind it.
    #[test] fn a_drawing_takes_what_was_read_and_never_looks() {
        let (n, tell) = told(); let me = std::thread::current().id(); let looks = Arc::new(AtomicUsize::new(0));
        let look = |v: u32| { let l = looks.clone(); move || { assert_ne!(std::thread::current().id(), me, "looked while drawing"); l.fetch_add(1, SeqCst); v } };
        let d = Drawing::start(Mode::Draw, tell);
        assert_eq!(kept("t-draw", "a", LONG, look(1)), None); let m = d.missed(); assert_eq!(m.len(), 1);
        read(m, soon()); until("read", || !looking("t-draw")); assert_eq!(kept("t-draw", "a", LONG, look(9)), Some(1)); assert!(d.missed().is_empty()); assert_eq!((looks.load(SeqCst), n.load(SeqCst)), (1, 0), "the picture is drawn again anyway");
        // old: the picture has what there is, and the views are told of another answer only
        assert_eq!(kept("t-draw", "a", Duration::ZERO, look(1)), Some(1)); until("read behind the picture", || looks.load(SeqCst) == 2 && !looking("t-draw")); assert_eq!(n.load(SeqCst), 0);
        assert_eq!(kept("t-draw", "a", Duration::ZERO, look(2)), Some(1)); until("told", || n.load(SeqCst) == 1); assert_eq!(kept("t-draw", "a", LONG, look(9)), Some(2));
        // another count of the caller's: no answer until it is read again
        assert_eq!(kept_at("t-draw", "a", LONG, 5, look(3)), None); read(d.missed(), soon()); until("read", || !looking("t-draw")); assert_eq!(kept_at("t-draw", "a", LONG, 5, look(9)), Some(3));
        drop(d); let own = Arc::new(AtomicUsize::new(0)); let o = own.clone(); assert_eq!(kept("t-draw", "a", LONG, move || { o.fetch_add(1, SeqCst); 7u32 }), Some(7)); assert_eq!(own.load(SeqCst), 1, "outside a drawing it looks");
    }

    /// A look that does not come back: the picture waits for it once, shows that it loads until `SAY`, then the words, without another look, and is told when it is back.
    #[test] fn a_look_that_does_not_come_back_is_said_and_not_repeated() {
        let (n, tell) = told(); let gate = Arc::new(Mutex::new(())); let shut = gate.lock().unwrap(); let looks = Arc::new(AtomicUsize::new(0));
        let look = || { let (g, l) = (gate.clone(), looks.clone()); move || { l.fetch_add(1, SeqCst); drop(g.lock().unwrap_or_else(|e| e.into_inner())); 4u32 } };
        let d = Drawing::start(Mode::Draw, tell); let t0 = Instant::now();
        assert_eq!(kept("t-late", "a", Duration::ZERO, look()), None); read(d.missed(), soon()); assert!(t0.elapsed() >= LATE);
        while t0.elapsed() < SAY + LATE { let t = t0.elapsed(); assert_eq!(kept("t-late", "a", Duration::ZERO, look()), None); assert!(d.missed().is_empty()); let w = waited("t-late", "a"); assert!(if t >= SAY { w } else { !w || t0.elapsed() >= SAY }, "{t:?} {w}"); std::thread::sleep(Duration::from_millis(20)) }
        assert_eq!((looks.load(SeqCst), n.load(SeqCst)), (1, 0)); drop(shut); until("told when it is back", || n.load(SeqCst) == 1);
        assert_eq!(kept("t-late", "a", LONG, look()), Some(4)); assert!(!waited("t-late", "a"));
    }

    /// A disk that needs 2 s for each look, its page drawn all the time for 10 s: once there the listing never goes away and never has the words, the folder
    /// rests between two looks, and the views are told once, for the first picture had nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_slow_folder_keeps_its_listing_and_tells_nobody() {
        let (n, tell) = told(); let looks = Arc::new(AtomicUsize::new(0)); let l = looks.clone();
        tokio::task::spawn_blocking(move || {
            let look = || { let l = l.clone(); move || { l.fetch_add(1, SeqCst); std::thread::sleep(Duration::from_secs(2)); 4u32 } };
            let (t0, mut had) = (Instant::now(), false);
            while t0.elapsed() < Duration::from_secs(10) {
                let d = Drawing::start(Mode::Draw, tell.clone()); let v = kept("t-slow", "a", Duration::from_millis(250), look()); assert!(!waited("t-slow", "a"));
                let m = d.missed(); if !m.is_empty() { read(m, soon()) }
                assert!(v == Some(4) || !had, "the listing went away"); had |= v.is_some(); std::thread::sleep(Duration::from_millis(20));
            }
            assert!(had);
        }).await.unwrap();
        assert_eq!(n.load(SeqCst), 1); let looks = looks.load(SeqCst); assert!((2..=3).contains(&looks), "{looks} looks");
        // a count that changes while it rests: the page keeps what it has and is told once the folder may be read again
        let (n, tell) = told(); let t = tell.clone(); let slow = || { std::thread::sleep(LATE); 5u32 };
        tokio::task::spawn_blocking(move || { let d = Drawing::start(Mode::Draw, t); assert_eq!(kept("t-rest", "a", LONG, slow), None); read(d.missed(), soon() + LATE);
            for _ in 0..3 { assert_eq!(kept_at("t-rest", "a", LONG, 1, slow), Some(5)); } assert!(d.missed().is_empty() && !looking("t-rest")); }).await.unwrap();
        let t = Instant::now(); while n.load(SeqCst) == 0 { assert!(t.elapsed() < Duration::from_secs(20)); tokio::time::sleep(Duration::from_millis(5)).await }
        tokio::task::spawn_blocking(move || { let _d = Drawing::start(Mode::Draw, tell); assert_eq!(kept_at("t-rest", "a", LONG, 1, slow), Some(5)); assert!(looking("t-rest"), "read behind the picture") }).await.unwrap();
    }

    #[test]
    fn editing_a_warm_view_skips_the_folder_but_a_file_press_still_looks() {
        let (_, tell) = told();
        let calls = Arc::new(AtomicUsize::new(0));
        let look = || { let c = calls.clone(); move || { c.fetch_add(1, SeqCst); true } };
        { let _d = Drawing::start(Mode::Press, tell.clone()); assert_eq!(kept("t-edit", "a", LONG, look()), Some(true)); }
        calls.store(0, SeqCst);
        for action in std::iter::repeat_n("draft", 12).chain(["fold", "project-fold", "proj-find-q", "native-sidebar-page"]) {
            let d = Drawing::start(for_action(action, || panic!("asked the folder for {action}")), tell.clone());
            assert!(!looks());
            assert_eq!(kept("t-edit", "a", LONG, look()), Some(true));
            assert!(d.missed().is_empty());
        }
        assert_eq!(calls.load(SeqCst), 0);
        for action in ["fm-open", "mech-refresh", "view", "view-board", "system-board", "unknown"] {
            let _d = Drawing::start(for_action(action, || None), tell.clone());
            assert!(looks());
            assert_eq!(kept("t-edit", "a", LONG, look()), Some(true));
            assert_eq!(for_action(action, || Some(SAY)), Mode::Silent(SAY));
        }
        assert_eq!(calls.load(SeqCst), 6);
    }

    #[test]
    fn cached_actions_never_replay_on_a_miss_or_a_changed_listing() {
        for (action, what) in [("draft", "t-draft"), ("project-fold", "t-project-fold")] {
            check_cached_action(action, what);
        }
    }

    fn check_cached_action(action: &str, what: &'static str) {
        let (n, tell) = told();
        let me = std::thread::current().id();
        let d = Drawing::start(for_action(action, || panic!("folder probe for {action}")), tell);
        let look = |v: u32| move || { assert_ne!(me, std::thread::current().id()); v };
        assert_eq!(kept(what, "a", LONG, look(1)), None);
        assert!(d.missed().is_empty());
        until("first answer", || n.load(SeqCst) == 1);
        assert_eq!(kept_at(what, "a", LONG, 1, look(2)), Some(1));
        assert!(d.missed().is_empty());
        until("watcher change", || n.load(SeqCst) == 2);
        assert_eq!(kept_at(what, "a", Duration::ZERO, 1, look(3)), Some(2));
        until("aged answer", || n.load(SeqCst) == 3);
        assert_eq!(kept_at(what, "a", LONG, 1, look(4)), Some(3));
    }

    /// A press looks itself when its folder has answered. In a silent folder it takes what is kept, one look is made behind it, and the page is told of its end.
    #[test] fn a_press_looks_only_when_its_folder_answered() {
        let (n, tell) = told(); let me = std::thread::current().id();
        { let d = Drawing::start(Mode::Press, tell.clone()); assert_eq!(kept("t-press", "a", LONG, || 1u32), Some(1)); assert_eq!(kept("t-press", "a", LONG, || 2u32), Some(2)); assert!(d.missed().is_empty() && !waited("t-press", "a")); }
        let look = move || { assert_ne!(std::thread::current().id(), me, "looked under the lock"); 2u32 };
        { let d = Drawing::start(Mode::Silent(SAY), tell.clone()); assert_eq!(kept("t-press", "a", LONG, look), Some(2)); assert!(waited("t-press", "a") && d.missed().is_empty()); until("told", || n.load(SeqCst) == 1); }
        { let _d = Drawing::start(Mode::Silent(LATE), tell); assert_eq!(kept("t-press", "a", LONG, look), Some(2)); assert!(!waited("t-press", "a"), "a sleeping disk is no lost one"); until("told", || n.load(SeqCst) == 2); }
        let _d = Drawing::alone(false); let no = || -> u32 { panic!("nobody could be told") }; assert_eq!((kept("t-press", "a", LONG, no), kept("t-press", "b", LONG, no)), (Some(2), None));
    }

    /// Yes and no are kept for many files at once, so a window of many tiles does not push out another's.
    #[test] fn many_files_are_kept() {
        let (_n, tell) = told(); let d = Drawing::start(Mode::Press, tell); for i in 0..200 { kept("t-many", &i.to_string(), LONG, || true); } drop(d);
        let (_n, tell) = told(); let d = Drawing::start(Mode::Draw, tell); for i in 0..200 { assert_eq!(kept("t-many", &i.to_string(), LONG, || false), Some(true)); } assert!(d.missed().is_empty());
    }
}
