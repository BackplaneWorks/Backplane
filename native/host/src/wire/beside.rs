//! Slow requests of a window beside its connection. The loop that reads them also sends chat, changes and the heartbeat: a request of `LIST`
//! runs as its own task, the loop waits a moment for it and answers in place, as ever; one that takes longer is answered through the client's
//! outbox. Every other request runs in the loop to its end, in the order asked. Only for a window that can take answers in another order (`late=1`).
//! A request comes on the list when it can take long and what it writes was read; `waits` says what it then waits for.
use super::*;
use std::{future::Future, panic::AssertUnwindSafe, sync::Arc};
use tokio::sync::{oneshot, watch, OwnedSemaphorePermit, Semaphore};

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
    /// Writes, but not what the reads show: they need not wait for it.
    Side,
    /// Writes the project's files or its repository.
    Write,
}
use Kind::*;
const LIST: &[(&str, Kind)] = &[
    ("git.act", Write), ("git.hunk", Write), ("git.revert", Write),
    ("review.checks", Side), // runs the project's own checks in its folder, and may ask the person
    ("onboard.connect", Side), // the account it makes and signs in
    ("git.status", Repo), ("git.diff", Repo), ("git.review", Repo), ("history.refs", Repo), ("history.resolve", Repo), ("history.steps", Repo), ("files.git", Repo), ("files.list", Repo),
    ("files.video", Read), ("pdf.page", Read), ("fab.look", Read), ("mgmt.bom.alts", Read), ("mgmt.bom.recheck", Read),
    ("thread.btw", Read), // a side question: no turn sees it and nothing is logged
];
/// Keys and what the window shows wait for nothing.
fn always(m: &str) -> bool { m.starts_with("view.") || m.starts_with("term.") || matches!(m, "" | "ping" | "load.ping" | "machine.term.write" | "machine.term.resize") }
/// Whether a request (None: one the loop runs) waits for the end of an unfinished one asked before it. `apart`: they name two threads, or two projects.
fn waits(new: Option<Kind>, old: Kind, same: bool, apart: bool) -> bool {
    match new {
        None => !apart && matches!(old, Side | Write),
        Some(Write) => matches!(old, Write | Repo) || !apart,
        Some(_) => !apart && (same || old == Write),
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
struct Open { m: &'static str, kind: Kind, thread: String, project: String, push: bool, end: End, net: End }
impl Open {
    fn apart(&self, thread: &str, project: &str) -> bool {
        let two = |a: &str, b: &str| !a.is_empty() && !b.is_empty();
        if two(&self.thread, thread) { self.thread != thread } else { two(&self.project, project) && self.project != project }
    }
}

/// What a running request holds back, and the pushes it goes behind.
struct Hold { end: Option<watch::Sender<()>>, pushes: Vec<End> }
tokio::task_local! { static HOLD: std::cell::RefCell<Hold>; }
/// The running request is done with the files and goes to the network (a push, a pull request): what waits for it goes on, and it waits for the pushes before it.
pub async fn network() {
    let Ok(before) = HOLD.try_with(|h| { let mut h = h.borrow_mut(); h.end = None; std::mem::take(&mut h.pushes) }) else { return };
    ended(before).await
}

/// `f`'s answer to request `id`, also when it panics: nobody else would tell the window, and a pane would wait for ever.
pub async fn answered(id: Value, f: impl Future<Output = Vec<Value>>) -> Vec<Value> {
    use futures_util::FutureExt;
    AssertUnwindSafe(f).catch_unwind().await.unwrap_or_else(|_| vec![json!({"t":"reply","id":id,"ok":false,"error":"Something went wrong inside Backplane, and this was not finished. Try it again."})])
}

pub struct Beside { places: Arc<Semaphore>, left: Duration, reads: Duration, open: Vec<Open> }
impl Beside {
    /// None: every request in the loop, as before (a window that does not say `late=1`, or `BACKPLANE_LATE=0`).
    pub fn of(late: bool) -> Option<Beside> { Self::on(late, std::env::var("BACKPLANE_LATE").ok().as_deref()) }
    fn on(late: bool, set: Option<&str>) -> Option<Beside> { (late && set != Some("0")).then(|| Beside { places: Arc::new(Semaphore::new(MOST)), left: HERE, reads: READS, open: vec![] }) }
    /// The frames to send now for `v`; none when its answer comes through `outbox`.
    pub async fn request(&mut self, hub: &Arc<Hub>, c: &mut Conn, v: &Value, outbox: &hub::Outbox) -> Vec<Value> {
        let (m, p) = (v["m"].as_str().unwrap_or(""), &v["p"]);
        let (thread, project) = (p["thread"].as_str().unwrap_or(""), p["project"].as_str().unwrap_or(""));
        let listed = LIST.iter().find(|l| l.0 == m).copied();
        if listed.is_none() && always(m) { return hub.request(c, v).await }
        self.open.retain(|o| o.net.has_changed().is_ok());
        let (mut before, mut reads) = (vec![], vec![]); let kind = listed.map(|l| l.1);
        for o in self.open.iter().filter(|o| waits(kind, o.kind, o.m == m, o.apart(thread, project))) {
            if kind == Some(Write) && matches!(o.kind, Read | Repo) { reads.push((o.m, o.end.clone())) } else { before.push(o.end.clone()) }
        }
        let Some((m, kind)) = listed else { ended(before).await; return hub.request(c, v).await };
        if self.places.available_permits() == 0 { eprintln!("a window has {MOST} unfinished requests: {m} waits until one ends") }
        let Ok(permit) = self.places.clone().acquire_owned().await else { return vec![] };
        if self.places.available_permits() == MOST - 1 { self.left = HERE } // nothing else is unfinished
        let push = m == "git.act" && matches!(p["action"].as_str(), Some("push" | "create_pr" | "commit_push" | "commit_push_pr"));
        let pushes = self.open.iter().filter(|o| push && o.push && !o.apart(thread, project)).map(|o| o.net.clone()).collect();
        let ((end_tx, end), (net_tx, net)) = (watch::channel(()), watch::channel(()));
        self.open.push(Open { m, kind, thread: thread.into(), project: project.into(), push, end, net });
        let (answer, mut here) = oneshot::channel();
        tokio::spawn(run(hub.clone(), c.asker(), v.clone(), (before, reads, self.reads), Hold { end: Some(end_tx), pushes }, (net_tx, permit), answer));
        let t = tokio::time::Instant::now();
        let out = tokio::time::timeout(self.left, &mut here).await;
        self.left = self.left.saturating_sub(t.elapsed());
        // closed first: an answer sent in this very moment is taken here, one after it goes to the outbox
        let out = match out { Ok(r) => r.ok(), Err(_) => { here.close(); here.try_recv().ok() } };
        let Some(out) = out else { return vec![] };
        hub.asked(c, v, &out, false);
        if outbox.is_empty() { return out }
        for f in out { hub.push(c.client, f); } // behind the late answer that waits there: an older one never comes after a newer one
        vec![]
    }
}
async fn run(hub: Arc<Hub>, mut c: Conn, v: Value, (before, reads, most): (Vec<End>, Vec<(&'static str, End)>, Duration), hold: Hold, _held: (watch::Sender<()>, OwnedSemaphorePermit), answer: oneshot::Sender<Vec<Value>>) {
    // what waits for this one goes on when its answer is on its way, not before
    HOLD.scope(std::cell::RefCell::new(hold), async {
        read(v["m"].as_str().unwrap_or(""), reads, most).await;
        ended(before).await;
        let out = answered(v["id"].clone(), hub.run(&mut c, &v)).await;
        let Err(out) = answer.send(out) else { return };
        if !hub.is_attached(c.client) { return } // the window left: nothing is kept for it
        hub.asked(&c, &v, &out, true);
        for f in out { hub.push(c.client, f); }
    }).await
}

#[cfg(test)]
#[path = "beside_tests.rs"]
mod tests;
