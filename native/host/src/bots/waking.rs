//! The members of a room are woken together for a post, [`PLACES`] at a time, and yet each bot hears its posts in the order of the log.
//! Every bot has its own line: a post takes its turn there while it is planned (under the tx lock, which is held until the post is in the log),
//! and its waking starts once the ones before it for that bot are over. Bots do not wait for each other, so one that hangs keeps back only itself.
use super::rpc::{Bots, Inbox};
use crate::hub::Hub;
use serde_json::json;
use std::{collections::HashMap, future::Future, sync::{Arc, Mutex}, time::Duration};
use tokio::{sync::{watch, Semaphore}, time::timeout};

/// how many bots are woken at the same time: each may start an agent
pub(super) const PLACES: usize = 8;
/// a waking that takes longer gives its place to the next bot, and goes on without one
const PLACE_FOR: Duration = Duration::from_secs(10);
/// a waking that takes longer no longer keeps back its bot's next post, which would else never be heard. Longer than a thread waits for its worktree (60 s)
const TURN_FOR: Duration = Duration::from_secs(120);
/// the post's sender is answered after this at the latest; the wakings go on
const ANSWER_IN: Duration = Duration::from_secs(10);

/// closed once the waking is over, or was never begun (nothing is ever sent)
type End = watch::Receiver<()>;
fn open(e: &End) -> bool { e.has_changed().is_ok() }

/// One bot's turn to hear one post
pub(super) struct Turn { before: Vec<End>, _end: watch::Sender<()> }
/// A bot to wake with a post: its message, and its turn
pub(super) struct Wake { pub bot: String, pub thread: String, pub msg: String, pub text: String, pub turn: Turn }

pub(super) struct Waking { lines: Mutex<HashMap<String, Vec<End>>>, places: Arc<Semaphore> }
impl Default for Waking { fn default() -> Self { Waking { lines: Default::default(), places: Arc::new(Semaphore::new(PLACES)) } } }
impl Waking {
    /// The next turn of the bot with this thread, after all that are not over. A turn that is dropped (the post could not be logged) is over.
    pub(super) fn turn(&self, thread: &str) -> Turn {
        let mut lines = self.lines.lock().unwrap();
        lines.retain(|_, l| { l.retain(open); !l.is_empty() });
        let line = lines.entry(thread.to_string()).or_default();
        let before = line.clone(); let (_end, end) = watch::channel(()); line.push(end);
        Turn { before, _end }
    }
    /// Is a bot being woken, or about to be?
    fn busy(&self, thread: &str) -> bool { self.lines.lock().unwrap().get(thread).is_some_and(|l| l.iter().any(open)) }
}

/// `f`, whose place is given back when it is over or has taken `PLACE_FOR`. Until then the windows are told less often (wire/gather.rs).
async fn placed(hub: &Hub, places: Arc<Semaphore>, f: impl Future<Output = ()>) {
    let place = (places.acquire_owned().await, hub.news.underway());
    tokio::pin!(f);
    if timeout(PLACE_FOR, &mut f).await.is_err() { drop(place); f.await }
}

async fn wake_one(hub: Arc<Hub>, inbox: Arc<dyn Inbox>, places: Arc<Semaphore>, w: Wake, from: String, hop: u64, now: u64) {
    let Wake { bot, thread, msg, text, turn: Turn { before, _end } } = w;
    let _ = timeout(TURN_FOR, async { for mut e in before { while e.changed().await.is_ok() {} } }).await;
    placed(&hub, places, async {
        if hub.commit(&json!({"$":"BotWoke","bot":bot,"hop":hop,"at":now})).await.is_err() { return }
        let o = super::mail::classify(&from, &msg, false, &text);
        let _ = inbox.deliver(&thread, &msg, &text, Some((o.from, o.kind, o.r#ref))).await;
    }).await;
}

impl Bots {
    /// Wakes the bots of one post: each is logged as woken and hears it. Returns when all have, or after `ANSWER_IN`.
    /// `from`: the sender's thread. A bot that posts while it is itself being woken is answered at once: the others' wakings may be waiting for its own.
    pub(super) async fn wake(&self, wakes: Vec<Wake>, from: &str, hop: u64, now: u64) {
        let itself_woken = !from.is_empty() && self.waking.busy(from);
        let all: Vec<_> = wakes.into_iter().map(|w| tokio::spawn(wake_one(self.hub.clone(), self.inbox.clone(), self.waking.places.clone(), w, from.to_string(), hop, now))).collect();
        if !itself_woken { let _ = timeout(ANSWER_IN, futures_util::future::join_all(all)).await; }
    }
}
