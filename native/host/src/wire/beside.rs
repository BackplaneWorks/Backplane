//! Slow requests of a window beside its connection. The loop that reads them also sends chat, changes and the heartbeat: a request of `LIST`
//! runs as its own task, the loop waits a moment for it and answers in place, as ever; one that takes longer is answered later, by
//! the loop as well (`late`): a slow line slows it down, as ever, and fills no outbox. Every other request runs in the loop to its end, in the order asked. Only for a window that can take answers in another order (`late=1`).
//! A request comes on the list when it can take long and what it writes was read; `waits` says what it then waits for.
use super::*;
use std::{future::Future, panic::AssertUnwindSafe, sync::{Arc, Mutex}};
use tokio::sync::{mpsc, oneshot, watch, OwnedSemaphorePermit, Semaphore};

/// The most requests of a connection that may be unfinished; past it the loop waits for one to end.
const MOST: usize = 32;
/// How long the loop waits for answers in all until every request is finished again: ten slow ones in a row cost it this once.
const HERE: Duration = Duration::from_millis(50);
/// The longest a writer waits for reads that do not end (git on a drive that is gone has no limit of its own); then it goes ahead beside them.
const READS: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// Writes nothing but caches in the hub's own home.
    Read,
    /// A read by git, which may hold the repository's index for a moment (status and diff refresh it): a commit beside it would fail.
    Repo,
    /// A page of Settings or setup that asks another machine: an account being made and signed in, a sign-in, a sync. Seconds, up to a minute. Only what is about the
    /// same part of them waits for it (`part`).
    Side,
    /// A report on the project as it is, seconds to minutes, and what must come after the one before it (a tick writes the checklist that the running check has
    /// read: its report would show the tick gone). Nothing the loop runs waits for it: a page opened, a message sent, a file saved go on.
    Check,
    /// Writes the project's repository, and its files with it.
    Write,
    /// Writes the project's files and asks git nothing (a save, a copy, a rename): what is about the same thread waits for it, another thread's git does not hold it up.
    Files,
    /// A post to a room: answered when every member has been woken, several at a time. Only what is about rooms and bots waits for it (`of_rooms`),
    /// and words to a thread that hears that post (`words`): a member reads them in the order they were sent.
    Post,
    /// A Stop: what it waits for (an agent that is still being started) may take minutes, but what comes after it only has to come after it in its thread's queue
    /// (`in_line`). Until it stands there everything about that thread waits, so a message sent after a Stop is never the one it stops.
    /// So is a message: behind another one it waits until the agent of that one has been started. What the loop runs for its thread waits for its answer, as ever
    /// (`request`): a model, an effort or a mode chosen after it is not for it, and a thread put away after it has it.
    /// So is a comment on the diff: sent, it is a message; kept, edited or taken back, it comes before the message or the review that follows it.
    Line,
    /// Shows something in the open KiCad, which may be busy for half a minute. The last one asked is the one on the screen (`of_shows`), whichever threads they name: a window
    /// has one KiCad before it.
    Show,
}
use Kind::*;
const LIST: &[(&str, Kind)] = &[
    ("git.act", Write), ("git.hunk", Write), ("git.revert", Write), ("project.push", Write), ("thread.restore", Write),
    ("files.op", Files), ("files.tree", Read), // but see `kind_of`
    ("review.checks", Check), // runs the project's own checks in its folder, and may ask the person
    ("review.tick", Check), ("review.release", Check),
    ("review.released", Read), // the releases already made, from the thread's folder
    ("onboard.connect", Side), // the account it makes and signs in
    ("git.status", Repo), ("git.diff", Repo), ("git.review", Repo), ("history.refs", Repo), ("history.resolve", Repo), ("history.steps", Repo), ("files.git", Repo), ("files.list", Repo),
    ("files.video", Read), ("pdf.page", Read), ("fab.look", Read), ("mgmt.bom.alts", Read), ("mgmt.bom.recheck", Read),
    ("project.home", Read), // the window only reads with it; its `op: "intent"` writes the goal and notes, and no window sends that
    ("thread.btw", Read), // a side question: no turn sees it and nothing is logged
    ("bots.post", Post),
    ("turn.interrupt", Line), ("turn.start", Line), ("review.code", Line),
    ("editor.kicad.select", Show), ("kicad.checks.focus", Show),
];
/// What is `Side` with these `op`s or `action`s only: what asks another machine, and what the page asks again meanwhile. Not what takes something away or gives a bot or an agent
/// the use of it (sign out, remove, grant, disconnect): a message sent after that may count on it, so the loop runs it.
const ASIDE: &[(&str, &[&str])] = &[
    ("accounts", &["list", "usage"]), // a thread opened asks for the accounts: that list comes after a sign-in, and the loop would stand still for it
    ("google", &["", "view", "signin", "code", "cancel"]),
    ("enterprise", &["", "status", "policy", "begin", "finish", "set_token", "refresh", "sync_now", "cancel"]),
    ("enterprise.act", &["enterprise-login", "enterprise-login-cancel", "enterprise-token", "enterprise-refresh"]),
    ("mcp.page.act", &["mcp-oauth-start", "mcp-oauth-reauth", "mcp-oauth-cancel"]),
    ("machines.page.act", &["machine-pair", "machine-introduce", "machine-code", "machine-steps-refresh", "machine-steps-check"]), // (the page asks for the last two when it opens)
    // the always-on machine: its delete, a minute or two, ends a machine that no request to this hub counts on; not the move of a bot there
    ("alwayson.act", &["alwayson-login", "alwayson-login-cancel", "alwayson-account", "alwayson-size", "alwayson-dictation", "alwayson-network", "alwayson-make", "alwayson-retry",
        "alwayson-delete", "alwayson-cancel", "alwayson-restart", "alwayson-resize", "alwayson-check", "alwayson-other-pair", "alwayson-other-pick"]),
    ("push.test", &[""]),
];
fn aside(m: &str, p: &Value) -> Option<(&'static str, Kind)> {
    let op = p["op"].as_str().or(p["action"].as_str()).unwrap_or("");
    ASIDE.iter().find(|a| a.0 == m && a.1.contains(&op)).map(|a| (a.0, Side))
}
/// The kind of a listed request: the editor's `load` only reads, and the search of a project's files is git's list of them.
fn kind_of(m: &str, kind: Kind, p: &Value) -> Kind {
    match m { "files.op" if p["op"] == "load" => Read, "files.tree" if p["find"] == true => Repo, _ => kind }
}
/// What must not overtake the waking after a post: the next post, a pause, a stop, a member or a room that goes. Voice and a bot's browser have nothing to do with it.
fn of_rooms(m: &str) -> bool { ["bots.", "swarm.", "room."].iter().any(|p| m.starts_with(p)) && !matches!(m, "bots.voice" | "bots.browser") }
/// What decides what KiCad has on the screen: one after the other. (The editor's own `show`, a switch to another of its pages, runs in the loop.)
fn of_shows(m: &str) -> bool { matches!(m, "editor.kicad.select" | "kicad.checks.focus" | "editor.kicad.show") }
/// What a request of Settings or setup is about; "" what is about nothing of these. In one part everything keeps its order: it must find the account a sign-in makes, and an
/// older view of the page must not be the last to come. Nothing else can tell the two apart: a new account is "disconnected" until the person has signed in at the provider,
/// long after the answer, and until then it is no thread's, no default, and no reason to choose its agent (`models::connected`); a sign-in or a sync also ends without this
/// connection, by the browser's way back or on its own every few hours, beside whatever the window asks.
fn part(m: &str) -> &'static str {
    match m.split('.').next().unwrap_or("") { "accounts" | "onboard" => "accounts", "google" => "google", "mcp" => "mcp", "enterprise" | "machines" | "alwayson" => "machines", "push" if m == "push.test" => "push", _ if m == "settings.backup" => "machines", _ => "" }
}
/// What sends words to the thread it names. A stop does not: it need not wait for a bot that hangs.
fn words(m: &str) -> bool { matches!(m, "turn.start" | "queue.steer" | "queue.resume") }
/// Keys and what the window shows wait for nothing.
fn always(m: &str) -> bool { m.starts_with("view.") || m.starts_with("term.") || matches!(m, "" | "ping" | "load.ping" | "machine.term.write" | "machine.term.resize") }
/// Whether a request (None: one the loop runs) waits for the end of an unfinished one asked before it. `same`: the same method (behind a post: one
/// `of_rooms`; `request` adds the posts that `words` go behind; behind a sign-in: one of its `part`; behind a show: one `of_shows`); `apart`: they name two threads, or two projects.
fn waits(new: Option<Kind>, old: Kind, same: bool, apart: bool) -> bool {
    if matches!(old, Post | Side | Show) { return same }
    if old == Line { return !apart }
    match new {
        None | Some(Line | Show) => !apart && matches!(old, Write | Files), // a Stop and a message as in the loop: they need not wait for a check or a reading
        // git takes the index of a folder, and two threads or projects may share one
        // (not for the checks: the loop waits for a writer, and through it would wait for them)
        Some(Write) => matches!(old, Write | Repo | Files) || !apart && old != Check,
        Some(Repo) => old == Write || !apart && (same || old == Files),
        Some(Post) => !apart && matches!(old, Write | Files), // as in the loop
        Some(Check) => !apart && matches!(old, Check | Write | Files),
        // (a save does not wait for a diff that hangs, as it never did in the loop)
        Some(_) => !apart && (same || matches!(old, Write | Files)),
    }
}

/// Something that ends when its other half is dropped, however that happens.
type End = watch::Receiver<()>;
async fn ended(e: Vec<End>) { for mut e in e { while e.changed().await.is_ok() {} } }
/// The reads before the writer `m` have ended, or `most` is over.
async fn read(m: &str, reads: Vec<(&'static str, End)>, most: Duration) {
    let until = tokio::time::Instant::now() + most; let mut left = vec![];
    for (r, e) in reads { if tokio::time::timeout_at(until, ended(vec![e])).await.is_err() { left.push(r) } }
    if !left.is_empty() { eprintln!("{m} waited {} s for {} and goes ahead", most.as_secs(), left.join(", ")) }
}
/// An unfinished request.
struct Open { m: &'static str, kind: Kind, room: String, thread: String, project: String, push: bool, end: End, net: End }
impl Open {
    fn apart(&self, thread: &str, project: &str) -> bool {
        let two = |a: &str, b: &str| !a.is_empty() && !b.is_empty();
        if two(&self.thread, thread) { self.thread != thread } else { two(&self.project, project) && self.project != project }
    }
}

/// What a running request holds back, and the pushes it goes behind.
struct Hold { kind: Kind, end: Option<watch::Sender<()>>, pushes: Vec<End> }
tokio::task_local! { static HOLD: Arc<Mutex<Hold>>; }
fn hold<R>(f: impl FnOnce(&mut Hold) -> R) -> Option<R> { HOLD.try_with(|h| f(&mut h.lock().unwrap_or_else(|e| e.into_inner()))).ok() }
/// `f`, to be run in a task or on a thread of its own: there too it is this request, and `in_line` and `network` find what it holds back.
pub fn same<F: Future>(f: F) -> impl Future<Output = F::Output> { let h = HOLD.try_with(Arc::clone).ok(); async move { match h { Some(h) => HOLD.scope(h, f).await, None => f.await } } }
/// The running request is done with the files and goes to the network (a push, a pull request): what waits for it goes on, and it waits for the pushes before it.
pub async fn network() {
    let Some(before) = hold(|h| { h.end = None; std::mem::take(&mut h.pushes) }) else { return };
    ended(before).await
}

/// The running request stands in its thread's queue: what comes after it there may go on, its own answer comes later.
/// (Only a request that is there for that: a post to a room puts messages in queues too, and holds until every member has it.)
pub fn in_line() { hold(|h| if h.kind == Line { h.end = None }); }

/// `f`'s answer to request `id`, also when it panics: nobody else would tell the window, and a pane would wait for ever.
pub async fn answered(id: Value, f: impl Future<Output = Vec<Value>>) -> Vec<Value> {
    use futures_util::FutureExt;
    AssertUnwindSafe(f).catch_unwind().await.unwrap_or_else(|_| vec![json!({"t":"reply","id":id,"ok":false,"error":"Something went wrong inside Backplane, and this was not finished. Try it again."})])
}

/// A late answer, with the place its request keeps until the loop takes it: at most `MOST` lie here.
type Late = (Vec<Value>, OwnedSemaphorePermit);
pub struct Beside { places: Arc<Semaphore>, left: Duration, reads: Duration, open: Vec<Open>, tell: mpsc::UnboundedSender<Late>, late: mpsc::UnboundedReceiver<Late> }
/// The next late answer; the loop sends it.
pub async fn late(b: &mut Option<Beside>) -> Vec<Value> {
    if let Some(b) = b { if let Some((f, _)) = b.late.recv().await { return f } }
    std::future::pending().await
}
impl Beside {
    /// None: every request in the loop, as before (a window that does not say `late=1`, or `BACKPLANE_LATE=0`).
    pub fn of(late: bool) -> Option<Beside> { Self::on(late, std::env::var("BACKPLANE_LATE").ok().as_deref()) }
    fn on(late: bool, set: Option<&str>) -> Option<Beside> {
        if !late || set == Some("0") { return None }
        let (tell, late) = mpsc::unbounded_channel();
        Some(Beside { places: Arc::new(Semaphore::new(MOST)), left: HERE, reads: READS, open: vec![], tell, late })
    }
    /// The late answers that are there.
    fn came(&mut self) -> Vec<Value> { let mut all = vec![]; while let Ok((f, _)) = self.late.try_recv() { all.extend(f) } all }
    /// The frames to send now: late answers first, then that to `v`, if it is there.
    pub async fn request(&mut self, hub: &Arc<Hub>, c: &mut Conn, v: &Value) -> Vec<Value> {
        let (m, p) = (v["m"].as_str().unwrap_or(""), &v["p"]);
        let (thread, project) = (p["thread"].as_str().unwrap_or(""), p["project"].as_str().unwrap_or(""));
        let listed = LIST.iter().find(|l| l.0 == m).map(|l| (l.0, kind_of(m, l.1, p))).or_else(|| aside(m, p));
        if listed.is_none() && always(m) { return hub.request(c, v).await }
        self.open.retain(|o| o.net.has_changed().is_ok());
        let (mut before, mut reads) = (vec![], vec![]); let kind = listed.map(|l| l.1);
        if words(m) && !thread.is_empty() { if let Some(bots) = hub.rpc_for("bots.post") {
            for o in self.open.iter().filter(|o| o.kind == Post) { if bots.hears(&o.room, thread).await { before.push(o.end.clone()) } }
        } }
        // what may change the thread, or would undo its files as the turn begins, waits for the answer to a message: that has read by then how the thread stood
        let whole = kind.is_none() || m == "thread.restore";
        for o in self.open.iter().filter(|o| waits(kind, o.kind, match o.kind { Post => of_rooms(m), Side => part(m) == part(o.m), Show => of_shows(m), _ => o.m == m }, o.apart(thread, project))) {
            if kind == Some(Write) && matches!(o.kind, Read | Repo) { reads.push((o.m, o.end.clone())) }
            else if whole && matches!(o.m, "turn.start" | "review.code") && o.thread == thread { before.push(o.net.clone()) }
            else { before.push(o.end.clone()) }
        }
        let Some((m, kind)) = listed else {
            ended(before).await;
            let out = hub.request(c, v).await;
            let mut all = self.came(); all.extend(out); return all
        };
        let mut all = vec![];
        if self.places.available_permits() == 0 { eprintln!("a window has {MOST} unfinished requests: {m} waits until one ends") }
        let permit = loop {
            // an answer that lies here has a place too, and nobody but this loop takes it
            tokio::select! { p = self.places.clone().acquire_owned() => match p { Ok(p) => break p, Err(_) => return all }, Some((f, _)) = self.late.recv() => all.extend(f) }
        };
        if self.places.available_permits() == MOST - 1 { self.left = HERE } // nothing else is unfinished
        let push = m == "project.push" || m == "git.act" && matches!(p["action"].as_str(), Some("push" | "create_pr" | "commit_push" | "commit_push_pr"));
        // of one thread: a pull request right behind a push finds the branch. All others go by `git::push_lock`, which a hanging push of another repository does not hold
        let pushes = self.open.iter().filter(|o| push && o.push && o.thread == thread && o.project == project).map(|o| o.net.clone()).collect();
        let ((end_tx, end), (net_tx, net)) = (watch::channel(()), watch::channel(()));
        self.open.push(Open { m, kind, room: p["room"].as_str().unwrap_or("").into(), thread: thread.into(), project: project.into(), push, end, net });
        let (answer, mut here) = oneshot::channel();
        tokio::spawn(run(hub.clone(), c.asker(), v.clone(), (before, reads, self.reads), Hold { kind, end: Some(end_tx), pushes }, (net_tx, permit), (answer, self.tell.clone())));
        let t = tokio::time::Instant::now();
        let out = tokio::time::timeout(self.left, &mut here).await;
        self.left = self.left.saturating_sub(t.elapsed());
        // closed first: an answer sent in this very moment is taken here, one after it comes late
        let out = match out { Ok(r) => r.ok(), Err(_) => { here.close(); here.try_recv().ok() } };
        all.extend(self.came()); // before this one: an older answer never comes after a newer one
        if let Some(out) = out { hub.asked(c, v, &out, false); all.extend(out) }
        all
    }
}
async fn run(hub: Arc<Hub>, mut c: Conn, v: Value, (before, reads, most): (Vec<End>, Vec<(&'static str, End)>, Duration), hold: Hold, (_net, permit): (watch::Sender<()>, OwnedSemaphorePermit), (answer, tell): (oneshot::Sender<Vec<Value>>, mpsc::UnboundedSender<Late>)) {
    // what waits for this one goes on when its answer is on its way, not before
    HOLD.scope(Arc::new(Mutex::new(hold)), async {
        read(v["m"].as_str().unwrap_or(""), reads, most).await;
        ended(before).await;
        let out = answered(v["id"].clone(), hub.run(&mut c, &v)).await;
        let Err(out) = answer.send(out) else { return };
        if !hub.is_attached(c.client) { return } // the window left: nothing is kept for it
        hub.asked(&c, &v, &out, true);
        let _ = tell.send((out, permit));
    }).await
}

#[cfg(test)]
#[path = "beside_tests.rs"]
mod tests;
