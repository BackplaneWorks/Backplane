//! The window's durable outbox: plain chat messages go through here with a client-generated idempotency
//! key (`msg`), persisted to disk (`gpui-unsent.json`). While connected they go out immediately as
//! `turn.start` (or `bots.say` in a bot chat) and show an optimistic bubble with `"Sending…"`; if the
//! hub disconnects or restarts before acknowledging, they stay on disk as `"Queued — retrying"` and
//! automatically resend once the hub reconnects (the hub deduplicates by `msg`, posting once). Permanent
//! refusals stay visible with Retry, Edit, and Dismiss. Pure, apart from the file.
//! A message with files, or one that answers another, is put together by the hub (`Command::Send`): the finished request joins the list (`adopt`).
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    pub thread: String,
    pub text: String,
    pub msg: String,
    /** on its way: its answer is awaited */
    #[serde(default)]
    pub out: bool,
    /** the hub said no */
    #[serde(default)]
    pub why: String,
    /** dictated: what the hub tells the agent of it (voice/mark.rs on the hub) */
    #[serde(default)]
    pub voice: Option<Value>,
    /** bot id when sent inside a bot's chat (dispatched as `bots.say` unless voice metadata is present) */
    #[serde(default)]
    pub bot: Option<String>,
}

#[derive(Default)]
pub struct Unsent {
    pub items: Vec<Item>,
    path: Option<PathBuf>,
    seq: u64,
    /** the connection has its hub's greeting (requests go out) */
    pub live: bool,
}
/// The tag an Ask for an unsent message carries (above every other screen's).
pub const TAG: u64 = 0xF0_0000_0000;
/// Entry id prefix for optimistic bubbles backed by the durable outbox.
pub const LOCAL_PREFIX: &str = "local-unsent-";

/// Match an outbox item's thread key against an open thread id (tolerating raw vs `<hub>|<id>` forms).
pub fn thread_matches(item_thread: &str, open_thread: &str) -> bool {
    if item_thread.is_empty() || open_thread.is_empty() { return false; }
    if item_thread == open_thread { return true; }
    if item_thread.contains('|') && open_thread.contains('|') { return false; }
    fn raw(s: &str) -> &str { s.rsplit('|').next().unwrap_or("") }
    let (a, b) = (raw(item_thread), raw(open_thread));
    !a.is_empty() && a == b
}

/// A message's text without the lines at its end that name its files, and those files.
pub fn split(text: &str) -> (&str, Vec<&str>) {
    let (mut body, mut files) = (text, Vec::new());
    while let Some((rest, path)) = body.trim_end().strip_suffix(']').and_then(|t| t.rsplit_once("[attachment: ")).filter(|(r, p)| (r.is_empty() || r.ends_with('\n')) && !p.contains('\n')) {
        files.insert(0, path); body = rest.trim_end();
    }
    (body, files)
}
/// What is drawn of it: also without the quote it answers; the files as the hub's chips.
pub fn shown(text: &str) -> (&str, Vec<Value>) {
    let (body, files) = split(text);
    let body = body.strip_prefix("<in_reply_to msg=").and_then(|t| t.split_once("\n</in_reply_to>")).map_or(body, |(_, b)| b.trim_start());
    let chip = |p: &str| {
        let base = p.rsplit(['/', '\\']).next().unwrap_or(p);
        let image = matches!(super::attach::ext_of_name(base).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp");
        json!({"label": base.split_once('-').map_or(base, |(_, l)| l), "path": p, "image": image, "url": super::images::uploaded_url(p)})
    };
    (body, files.into_iter().map(chip).collect())
}

impl Unsent {
    pub fn open(path: PathBuf) -> Self {
        let mut items: Vec<Item> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for i in &mut items { i.out = false } // what was on its way when the window closed goes again (the hub posts one id once)
        Self { items, path: Some(path), seq: 0, live: false }
    }
    fn save(&self) {
        if let Some(p) = &self.path {
            let tmp = p.with_extension("json.tmp");
            let bytes = serde_json::to_vec(&self.items).unwrap_or_default();
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, p);
            } else {
                let _ = std::fs::write(p, &bytes);
            }
        }
    }
    /// Keep a message for `thread`; its id is made here and kept for every try.
    pub fn push(&mut self, thread: &str, text: &str, now_ms: u64) -> String {
        self.push_bot(thread, None, text, now_ms)
    }
    /// Keep a message for `thread` (optionally in a bot's chat); its id is made here and kept for every try.
    pub fn push_bot(&mut self, thread: &str, bot: Option<&str>, text: &str, now_ms: u64) -> String {
        self.seq += 1;
        let msg = format!("u{now_ms}-{}", self.seq);
        let bot = bot.filter(|b| !b.is_empty()).map(str::to_string);
        self.items.push(Item { thread: thread.into(), text: text.into(), msg: msg.clone(), out: false, why: String::new(), voice: None, bot });
        self.save();
        msg
    }
    /// The same for a dictated message: it goes with what the hub tells the agent of it.
    pub fn push_voice(&mut self, thread: &str, text: &str, now_ms: u64, voice: Value) -> String {
        let m = self.push(thread, text, now_ms);
        if let Some(i) = self.items.last_mut() { i.voice = Some(voice); }
        self.save();
        m
    }
    /// Keep a message the hub has put together, under the id it gave it.
    pub fn adopt(&mut self, item: Item) {
        if self.items.iter().any(|x| x.msg == item.msg) { return; }
        self.items.push(item);
        self.save();
    }
    /// Edit or Remove: out of the outbox; its text.
    pub fn remove(&mut self, msg: &str) -> Option<String> {
        let i = self.items.iter().position(|x| x.msg == msg)?;
        let t = self.items.remove(i).text;
        self.save();
        Some(t)
    }
    /// Retry a previously refused item: clears its refusal so `next()` sends it again with the same `msg` id.
    pub fn retry(&mut self, msg: &str) -> bool {
        let Some(i) = self.items.iter_mut().find(|x| x.msg == msg) else { return false };
        i.why.clear();
        i.out = false;
        self.save();
        true
    }
    /// The next to send now (connected): the oldest not refused, when none is on its way. It is marked on its way.
    pub fn next(&mut self) -> Option<Item> {
        if self.items.iter().any(|x| x.out) { return None; }
        let i = self.items.iter_mut().find(|x| x.why.is_empty())?;
        i.out = true;
        let r = i.clone();
        self.save();
        Some(r)
    }
    /// The hub's answer to `msg`: taken (it goes), or refused (it stays with why, for the person to retry, edit or dismiss).
    pub fn answered(&mut self, msg: &str, ok: bool, why: &str) -> Option<Item> {
        let i = self.items.iter().position(|x| x.msg == msg)?;
        let out = if ok {
            Some(self.items.remove(i))
        } else {
            self.items[i].out = false;
            self.items[i].why = if why.is_empty() { "refused".into() } else { why.into() };
            None
        };
        self.save();
        out
    }
    /// The answer to the one on its way.
    pub fn answered_out(&mut self, ok: bool, why: &str) {
        let _ = self.answered_out_item(ok, why);
    }
    /// The answer to the one on its way, returning the acknowledged item when `ok` is true.
    pub fn answered_out_item(&mut self, ok: bool, why: &str) -> Option<Item> {
        let m = self.items.iter().find(|x| x.out).map(|x| x.msg.clone())?;
        self.answered(&m, ok, why)
    }
    /// Drop any outbox items for `thread` whose `msg` id has already landed in the hub's entries
    /// (e.g. committed right before a restart before the RPC reply arrived).
    pub fn ack_seen(&mut self, thread: &str, entries: &[Value]) -> bool {
        if self.items.is_empty() || thread.is_empty() { return false; }
        let hub_ids: HashSet<&str> = entries.iter().filter_map(|e| e["id"].as_str()).collect();
        if hub_ids.is_empty() { return false; }
        let before = self.items.len();
        self.items.retain(|x| !(thread_matches(&x.thread, thread) && hub_ids.contains(x.msg.as_str())));
        let changed = self.items.len() != before;
        if changed { self.save(); }
        changed
    }
    /// The connection went (or the hub announced a restart): what was on its way waits and goes again on reconnect.
    pub fn lost(&mut self) {
        self.live = false;
        let mut changed = false;
        for i in &mut self.items {
            if i.out { i.out = false; changed = true; }
        }
        if changed { self.save(); }
    }
    /// Synthetic optimistic timeline entries for this thread's active outbox items not yet in `hub_ids`.
    /// Every entry carries an explicit `localState` (`"sending"`, `"queued"`, or `"failed"`) so no
    /// un-ACKed message ever renders as silently delivered.
    pub fn bubble_entries(&self, thread: &str, hub_ids: &HashSet<&str>) -> Vec<Value> {
        self.items.iter()
            .filter(|x| thread_matches(&x.thread, thread) && !hub_ids.contains(x.msg.as_str()))
            .map(|x| {
                let state = if !x.why.is_empty() {
                    "failed"
                } else if self.live && x.out {
                    "sending"
                } else {
                    "queued"
                };
                let (text, files) = shown(&x.text);
                json!({
                    "id": format!("{LOCAL_PREFIX}{}", x.msg),
                    "kind": "user",
                    "text": text,
                    "stamp": "",
                    "blocks": [],
                    "attachments": files,
                    "localMsg": x.msg,
                    "localState": state,
                    "localWhy": x.why,
                })
            })
            .collect()
    }
    /// Strip any previous `local-unsent-*` entries from `entries` and append the current outbox bubbles
    /// for `thread`, deduplicating against any real hub entry with the same `msg` id.
    pub fn merge_into_entries(&self, mut entries: Vec<Value>, thread: &str) -> Vec<Value> {
        entries.retain(|e| !e["id"].as_str().is_some_and(|id| id.starts_with(LOCAL_PREFIX)));
        let hub_ids: HashSet<&str> = entries.iter().filter_map(|e| e["id"].as_str()).collect();
        let bubbles = self.bubble_entries(thread, &hub_ids);
        entries.extend(bubbles);
        entries
    }
    /// The strip's rows for a thread, in the hub's row shape (screens/queue.rs): tag Unsent (or Refused, with why),
    /// Retry (on Refused), Edit and Remove of this window's own (`u-retry`, `u-edit`, `u-remove`).
    /// Items actively in flight while connected (`live && out && why.is_empty()`) are shown on their timeline
    /// bubble as `"Sending…"` rather than flashing the composer strip.
    pub fn rows(&self, thread: &str) -> Vec<Value> {
        let first = |t: &str| {
            let (body, files) = shown(t);
            let names = || files.iter().filter_map(|f| f["label"].as_str()).collect::<Vec<_>>().join(", ");
            body.lines().map(str::trim).find(|l| !l.is_empty()).map_or_else(names, str::to_string).chars().take(200).collect::<String>()
        };
        self.items.iter()
            .filter(|x| thread_matches(&x.thread, thread) && !(self.live && x.out && x.why.is_empty()))
            .map(|x| {
                let refused = !x.why.is_empty();
                let mut buttons = Vec::new();
                if refused {
                    buttons.push(json!({"label": "Retry", "action": "u-retry", "value": x.msg})); /* i18n-ok: button label drawn through trs */
                }
                buttons.push(json!({"label": "Edit", "action": "u-edit", "value": x.msg})); /* i18n-ok: button label drawn through trs */
                buttons.push(json!({"label": "Remove", "action": "u-remove", "value": x.msg})); /* i18n-ok: button label drawn through trs */
                json!({
                    "msg": x.msg,
                    "tag": if refused { "Refused" /* i18n-ok: a tag value the unsent card translates */ } else { "Unsent" },
                    "text": if refused { format!("{} ({})", first(&x.text), x.why) } else { first(&x.text) },
                    "buttons": buttons,
                })
            })
            .collect()
    }
    /// The RPC method for sending `i`: `bots.say` in a local bot chat (when not carrying voice metadata), else `turn.start` (far bots `<link>~<id>` go via `turn.start` to their `<link>~<thread>`).
    pub fn method(i: &Item) -> &'static str {
        if i.bot.as_deref().is_some_and(|b| !b.is_empty() && !b.contains('~')) && i.voice.is_none() { "bots.say" } else { "turn.start" }
    }
    /// The request that sends one (as the composer's Send does: mode steer, into a running turn at once).
    /// (`thread` is the window's key, `<hub>|<id>`: the hub is asked about its own id.)
    pub fn request(i: &Item) -> Value {
        if Self::method(i) == "bots.say" {
            return json!({"bot": i.bot.as_deref().unwrap_or(""), "text": i.text, "msg": i.msg});
        }
        let mut r = json!({"thread": i.thread.rsplit('|').next().unwrap_or(""), "text": i.text, "msg": i.msg, "mode": "steer"});
        if let Some(v) = &i.voice { r["voice"] = v.clone(); }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn unsent_messages_wait_show_and_go_one_at_a_time_in_order() {
        let dir = crate::tmp::dir("unsent"); let f = dir.join("u.json");
        let mut u = Unsent::open(f.clone());
        let a = u.push("h|t1", "first\nmore", 5); let b = u.push("h|t1", "second", 5); let c = u.push("t2", "other", 5);
        let r = u.rows("h|t1"); assert_eq!(r.len(), 2); assert_eq!((r[0]["tag"].as_str(), r[0]["text"].as_str()), (Some("Unsent"), Some("first")));
        assert_eq!(r[1]["buttons"], json!([{"label":"Edit","action":"u-edit","value":b},{"label":"Remove","action":"u-remove","value":b}]));
        assert_eq!(u.remove(&b).as_deref(), Some("second"), "Edit and Remove take it out; Edit puts this back in the draft");
        let n = u.next().unwrap(); assert_eq!(n.msg, a); assert_eq!(Unsent::method(&n), "turn.start"); assert_eq!(Unsent::request(&n), json!({"thread":"t1","text":"first\nmore","msg":a,"mode":"steer"}));
        assert!(u.next().is_none(), "one at a time");
        u.lost(); assert_eq!(u.next().unwrap().msg, a, "a send cut off goes again, with the same id");
        u.answered(&a, true, ""); assert_eq!(u.next().unwrap().msg, c);
        u.answered(&c, false, "unknown thread"); assert_eq!(u.rows("t2")[0]["text"], "other (unknown thread)"); assert!(u.next().is_none(), "a refused one is not sent again");
        assert_eq!(u.rows("t2")[0]["buttons"][0]["action"], "u-retry", "refused row offers Retry");
        let again = Unsent::open(f); assert_eq!(again.items.len(), 1, "kept on disk"); assert_eq!(again.items[0].why, "unknown thread");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test] fn a_message_with_files_waits_with_them_and_comes_back_with_them() {
        let dir = crate::tmp::dir("unsent-files"); let f = dir.join("u.json"); let mut u = Unsent::open(f.clone());
        let item = |msg: &str, text: &str| Item { thread: "t1".into(), text: text.into(), msg: msg.into(), out: false, why: String::new(), voice: None, bot: None };
        let only = "[attachment: /a/k1-one.png]\n[attachment: /a/k2-two b.pdf]";
        u.adopt(item("c1", &format!("look\n\n{only}"))); u.adopt(item("c1", "twice")); u.adopt(item("c2", only));
        let mut u = Unsent::open(f); assert_eq!(u.items.len(), 2, "kept on disk, an id once");
        let b = u.bubble_entries("h|t1", &HashSet::new());
        assert_eq!((b[0]["text"].as_str(), b[1]["text"].as_str()), (Some("look"), Some("")));
        assert_eq!(b[1]["attachments"][0], json!({"label": "one.png", "path": "/a/k1-one.png", "image": true, "url": "/img?path=/a/k1-one.png"}));
        assert_eq!((&b[1]["attachments"][1]["label"], &b[1]["attachments"][1]["image"]), (&json!("two b.pdf"), &json!(false)));
        assert_eq!(u.rows("t1")[1]["text"], "one.png, two b.pdf", "a message of pictures only has a row that says something");
        let sent = u.next().unwrap(); assert_eq!(Unsent::request(&sent), json!({"thread": "t1", "text": format!("look\n\n{only}"), "msg": "c1", "mode": "steer"}));
        let back = u.remove("c2").unwrap(); assert_eq!(split(&back), ("", vec!["/a/k1-one.png", "/a/k2-two b.pdf"]), "Edit: both go above the box again");
        assert_eq!(split("a [attachment: /x] b\n"), ("a [attachment: /x] b\n", vec![])); assert_eq!(split("a [attachment: /x]").1.len(), 0, "not a line of its own");
        assert_eq!(shown("<in_reply_to msg=m chars=3>\nold\n</in_reply_to>\n\nnew\n\n[attachment: /x.png]").0, "new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test] fn bot_chat_uses_bots_say_and_survives_restart_with_dedup() {
        let dir = crate::tmp::dir("unsent-bot"); let f = dir.join("u.json");
        let mut u = Unsent::open(f.clone());
        u.live = true;
        let msg = u.push_bot("http://127.0.0.1:3797|t1", Some("b1"), "hello bot", 42);
        let sending = u.next().unwrap();
        assert_eq!(Unsent::method(&sending), "bots.say");
        assert_eq!(Unsent::request(&sending), json!({"bot":"b1","text":"hello bot","msg":msg}));
        // While connected and in flight: bubble shows "sending", queue strip does not flash
        let b1 = u.bubble_entries("http://127.0.0.1:3797|t1", &HashSet::new());
        assert_eq!(b1.len(), 1);
        assert_eq!(b1[0]["localState"], "sending");
        assert!(u.rows("http://127.0.0.1:3797|t1").is_empty());
        // Hub disconnects / restarts mid-send: flips to "queued", persisted to disk
        u.lost();
        let b2 = u.bubble_entries("t1", &HashSet::new());
        assert_eq!(b2[0]["localState"], "queued");
        assert_eq!(u.rows("t1").len(), 1);
        // Reopened after restart: still queued with same idempotency key and bot id
        let mut reopened = Unsent::open(f);
        reopened.live = true;
        let resent = reopened.next().unwrap();
        assert_eq!(resent.msg, msg);
        assert_eq!(Unsent::method(&resent), "bots.say");
        let far_bot = Item { bot: Some("p9~b1".into()), thread: "h|p9~t1".into(), ..resent.clone() };
        assert_eq!(Unsent::method(&far_bot), "turn.start", "far bot chats must use turn.start so they ride the far outbox");
        assert_eq!(Unsent::request(&far_bot)["thread"], "p9~t1");
        // If hub already committed the message before restarting, ack_seen clears it and bubble_entries deduplicates
        let entries = vec![json!({"id": msg, "kind": "user", "text": "hello bot", "stamp": "14:33"})];
        assert!(reopened.ack_seen("t1", &entries));
        assert!(reopened.items.is_empty());
        // Refusal + explicit Retry
        let m2 = reopened.push_bot("h|t1", Some("b1"), "try again", 43);
        let _ = reopened.next().unwrap();
        reopened.answered(&m2, false, "provider offline");
        let b3 = reopened.bubble_entries("h|t1", &HashSet::new());
        assert_eq!(b3[0]["localState"], "failed");
        assert_eq!(b3[0]["localWhy"], "provider offline");
        assert!(reopened.retry(&m2));
        assert_eq!(reopened.next().unwrap().msg, m2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
