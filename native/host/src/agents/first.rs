//! Words that belong to something just made: a routine that fired, a launched thread, a swarm's member, a new project's first message.
//! They are logged in the same commit as the thing itself (`words.<thread>.<msg>`) and leave the log's open list in the commit that posts them, so a hub that ends
//! between the two still owes them, and its next start delivers them (`first_words`): once, under the id fixed beforehand.
use super::{hub_id, now_s, set, Agents};
use serde_json::{json, Value};
use std::sync::Arc;

pub const PREFIX: &str = "words.";
/// The mailroom's own (bots/routines.rs): filed there, not delivered into a thread here.
pub const MAIL: &str = "mail";
/// A swarm's member not started yet (bots/swarm.rs `launch_owed`): what `thread_launch` was to be asked, under the thread id the room lists.
pub const LAUNCH: &str = "launch";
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
    /// they wait for the thread's running step (`ride_defer`): a swarm's brief to a thread that was there before
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub ride: bool,
    /// typed by the person (a new project's first message): sent the way their Send does
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub person: bool,
}
impl Words {
    pub fn new(text: &str) -> Words { Words { text: text.into(), ..Default::default() } }
    /// What a thread is made for: its first words.
    pub fn opening(text: &str) -> Words { Words { opening: true, ..Words::new(text) } }
    /// The event that goes into the commit that makes `thread` (or fires the routine).
    pub fn ev(&self, thread: &str, msg: &str, now: u64) -> Value { set(key(thread, msg), serde_json::to_string(self).unwrap_or_default(), now) }
}
/// The first words of a thread the commands make (commands/mod.rs), when the hub itself asks for one with them (`_first`: {msg, or pre: what goes before the thread's id, text, origin?, extra?, person?}).
/// `extra` events without a thread are the new thread's own.
pub fn asked(p: &Value, thread: &str, now: u64) -> Option<Value> {
    let f = p.get("_first").filter(|f| f.is_object())?; let text = f["text"].as_str().map(str::trim).filter(|t| !t.is_empty())?;
    let msg = match f["msg"].as_str() { Some(m) => m.to_string(), None => first_id(f["pre"].as_str()?, thread) };
    let extra = f["extra"].as_array().cloned().unwrap_or_default().into_iter().map(|mut e| { if e["thread"] == "" { e["thread"] = json!(thread) } e }).collect();
    Some(Words { origin: serde_json::from_value(f["origin"].clone()).ok().flatten(), extra, person: f["person"] == true, ..Words::opening(text) }.ev(thread, &msg, now))
}
/// The id of a new thread's first message, from the thread's own.
pub fn first_id(pre: &str, thread: &str) -> String { format!("{pre}{}", thread.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>()) }
/// The caller hears that they did not go: they are not said later on their own.
pub async fn drop_words(hub: &Arc<crate::hub::Hub>, thread: &str, msg: &str) { if hub.setting(&key(thread, msg)).await.is_some_and(|v| !v.is_empty()) { let _ = hub.commit(&done(thread, msg, now_s())).await; } }
/// They are said, or will not be.
pub fn done(thread: &str, msg: &str, now: u64) -> Value { set(key(thread, msg), String::new(), now) }

/// Whether the log takes back, later than it owes it, a brief to a thread that was there before: the thread was settled (a move away does that too), archived or deleted, left the
/// room or the room is over. Read backwards from its end to the brief: what was so when the brief was given does not count (a settled thread can be invited on purpose).
fn taken_back(store: &crate::store::Store, th: &str, msg: &str) -> bool {
    let (k, room, member) = (key(th, msg), msg.strip_prefix("room:").and_then(|m| m.split_once(":join:")).map_or("", |m| m.0), format!("thread:{th}"));
    let mut end = store.len();
    while end > 0 {
        let from = end.saturating_sub(2048); let Ok(lines) = store.range(from, end) else { return false }; end = from;
        for l in lines.iter().rev().filter(|l| l.contains(th) || !room.is_empty() && l.contains(room)) {
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            match e["$"].as_str().unwrap_or("") {
                "SettingSet" if e["key"] == k.as_str() && e["value"] != "" => return false,
                "ThreadSettled" | "ThreadDeleted" if e["id"] == th => return true,
                "ThreadArchived" if e["id"] == th && e["archived"] != false => return true,
                "RoomDeleted" if e["id"] == room => return true,
                "RoomSet" if e["id"] == room && (matches!(e["state"].as_str(), Some("stopped" | "done")) || !e["members"].as_str().unwrap_or("").split('\n').any(|m| m == member)) => return true,
                _ => {}
            }
        }
    }
    false
}

impl Agents {
    /// The words the last run of this hub still owed. One start gives each up or delivers it; safe mode and a copy of a log leave them for the next one.
    pub async fn first_words(self: &Arc<Self>) {
        if crate::copy::on() || crate::guard::safe() { return }
        let owed: Vec<(String, String, String)> = { let w = self.world().await; w.st.entries_with_prefix(PREFIX) }.into_iter()
            .filter(|(_, v)| !v.is_empty()).filter_map(|(k, v)| { let (th, msg) = k.strip_prefix(PREFIX)?.split_once('.')?; (th != MAIL && th != LAUNCH).then(|| (th.to_string(), msg.to_string(), v)) }).collect();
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
            (!w.setting(&k).is_empty(), w.threads.get(th).is_some_and(|t| !t.deleted && !t.archived && !t.off && !words.as_ref().is_some_and(|x| x.opening && (t.settled || !t.last_user.is_empty() || w.tasks.values().any(|k| k.child == th && k.terminal())))), w.setting("restart.continue") != "off") };
        if !open { return }
        let back = words.as_ref().is_some_and(|x| x.ride) && { let (s, t, m) = (self.hub.store.clone(), th.to_string(), msg.to_string()); tokio::task::spawn_blocking(move || taken_back(&s, &t, &m)).await.unwrap_or(false) };
        let stopped = self.ends_of(th).presses.load(std::sync::atomic::Ordering::Relaxed) != presses;
        let Some(words) = words.filter(|_| wanted && !stopped && !back) else { return self.commit_events(vec![done(th, msg, now)]).await };
        if !on { // nothing goes on by itself after a restart: they wait in the thread, as a queued message does
            let mut ev = vec![json!({"$":"TurnQueued","thread":th,"msg":msg,"text":words.text,"at":now})]; ev.extend(words.extra); ev.push(done(th, msg, now));
            return self.commit_events(ev).await
        }
        let r = match self.hub.rpc_for("turn.start").filter(|_| words.person) {
            Some(h) => { let who = crate::api::Caller { gen: String::new(), client: 0 };
                let r = h.call(&self.hub, &who, &json!(0), "turn.start", &json!({"thread":th,"text":words.text,"msg":msg})).await.into_iter().next().unwrap_or(Value::Null);
                if r["ok"] == true { Ok(()) } else { Err(r["error"].as_str().unwrap_or("it was not taken").to_string()) } }
            None if words.ride => self.ride_defer(th, msg, &words.text).await,
            None => self.deliver(th, msg, &words.text, words.origin.clone(), words.extra.clone()).await,
        };
        if let Err(e) = r { if self.is_stopped() { return } // (the hub ends again: still owed)
            eprintln!("agents: words owed to {th}: {e}");
            self.commit_events(vec![json!({"$":"ActivityLogged","thread":th,"act":hub_id("w", now, self.seq()),"tone":"error","kind":"error","summary":format!("A message left over from before the restart was not delivered: {e}"),"at":now}), done(th, msg, now)]).await }
    }
}
