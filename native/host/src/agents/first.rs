//! Words that belong to something just made: a routine that fired, a launched thread, a swarm's member, a new project's first message.
//! They are logged in the same commit as the thing itself (`words.<thread>.<msg>`) and leave the log's open list in the commit that posts them, so a hub that ends
//! between the two still owes them, and its next start delivers them (`first_words`): once, under the id fixed beforehand.
use super::{hub_id, now_s, set, Agents};
use serde_json::{json, Value};
use std::sync::Arc;

pub const PREFIX: &str = "words.";
/// The mailroom's own (bots/routines.rs): filed there, not delivered into a thread here.
pub const MAIL: &str = "mail";
pub fn key(thread: &str, msg: &str) -> String { format!("{PREFIX}{thread}.{msg}") }

/// What is owed to `thread` as the message `msg`.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Words {
    pub text: String,
    pub origin: Option<(String, String, String)>,
    /// logged with the message
    #[serde(skip_serializing_if = "Vec::is_empty")] pub extra: Vec<Value>,
    /// the thread was made for these words: once it has others (the person typed them again) or is settled, they are not said any more
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub opening: bool,
    /// typed by the person (a new project's first message): sent the way their Send does
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub person: bool,
}
impl Words {
    pub fn new(text: &str) -> Words { Words { text: text.into(), ..Default::default() } }
    /// The event that goes into the commit that makes `thread` (or fires the routine).
    pub fn ev(&self, thread: &str, msg: &str, now: u64) -> Value { set(key(thread, msg), serde_json::to_string(self).unwrap_or_default(), now) }
}
/// They are said, or will not be.
pub fn done(thread: &str, msg: &str, now: u64) -> Value { set(key(thread, msg), String::new(), now) }

impl Agents {
    /// The words the last run of this hub still owed. One start gives each up or delivers it; safe mode and a copy of a log leave them for the next one.
    pub async fn first_words(self: &Arc<Self>) {
        if crate::copy::on() || crate::guard::safe() { return }
        let owed: Vec<(String, String, String)> = { let w = self.world().await; w.st.entries_with_prefix(PREFIX) }.into_iter()
            .filter(|(_, v)| !v.is_empty()).filter_map(|(k, v)| { let (th, msg) = k.strip_prefix(PREFIX)?.split_once('.')?; (th != MAIL).then(|| (th.to_string(), msg.to_string(), v)) }).collect();
        if owed.is_empty() { return }
        // a Stop pressed from here on is the person's word against them
        let owed: Vec<_> = owed.into_iter().map(|(th, msg, v)| { let presses = self.ends_of(&th).presses.load(std::sync::atomic::Ordering::Relaxed); (th, msg, v, presses) }).collect();
        let me = Arc::downgrade(self); let hold = crate::guard::carry_wait();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(hold)).await;
            for (th, msg, v, presses) in owed {
                let Some(ag) = me.upgrade() else { return }; if ag.carry_gone.load(std::sync::atomic::Ordering::Relaxed) { return }
                ag.first_say(&th, &msg, &v, presses).await
            }
        });
    }
    async fn first_say(self: &Arc<Self>, th: &str, msg: &str, v: &str, presses: u64) {
        let now = now_s(); let k = key(th, msg);
        let words: Option<Words> = serde_json::from_str(v).ok();
        let (open, wanted, on) = { let w = self.world().await;
            (!w.setting(&k).is_empty(), w.threads.get(th).is_some_and(|t| !t.deleted && !t.archived && !t.off && !words.as_ref().is_some_and(|x| x.opening && (t.settled || !t.last_user.is_empty()))), w.setting("restart.continue") != "off") };
        if !open { return }
        let stopped = self.ends_of(th).presses.load(std::sync::atomic::Ordering::Relaxed) != presses;
        let Some(words) = words.filter(|_| wanted && !stopped) else { return self.commit_events(vec![done(th, msg, now)]).await };
        if !on { // nothing goes on by itself after a restart: they wait in the thread, as a queued message does
            let mut ev = vec![json!({"$":"TurnQueued","thread":th,"msg":msg,"text":words.text,"at":now})]; ev.extend(words.extra); ev.push(done(th, msg, now));
            return self.commit_events(ev).await
        }
        let r = match self.hub.rpc_for("turn.start").filter(|_| words.person) {
            Some(h) => { let who = crate::api::Caller { gen: String::new(), client: 0 };
                let r = h.call(&self.hub, &who, &json!(0), "turn.start", &json!({"thread":th,"text":words.text,"msg":msg})).await.into_iter().next().unwrap_or(Value::Null);
                if r["ok"] == true { Ok(()) } else { Err(r["error"].as_str().unwrap_or("it was not taken").to_string()) } }
            None => self.deliver(th, msg, &words.text, words.origin.clone(), words.extra.clone()).await,
        };
        if let Err(e) = r { if self.is_stopped() { return } // (the hub ends again: still owed)
            eprintln!("agents: words owed to {th}: {e}");
            self.commit_events(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("w", now, self.seq()),"tone":"error","kind":"error","summary":format!("A message left over from before the restart was not delivered: {e}"),"at":now}), done(th, msg, now)]).await }
    }
}
