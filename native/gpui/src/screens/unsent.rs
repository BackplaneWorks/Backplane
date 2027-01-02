//! The window's durable outbox: plain chat messages go through here with a client-generated idempotency
//! key (`msg`), persisted to disk (`gpui-unsent.json`). While connected they go out immediately as
//! `turn.start` (or `bots.say` in a bot chat) and show an optimistic bubble with `"Sending…"`; if the
//! hub disconnects or restarts before acknowledging, they stay on disk as `"Queued — retrying"` and
//! automatically resend once the hub reconnects (the hub deduplicates by `msg`, posting once). Permanent
//! refusals stay visible with Retry, Edit, and Dismiss. Pure, apart from the file.
//! A message with files, or one that answers another, is put together here (`compose`), word for word as the hub does it, so it is on the list from the
//! press on. What the hub still puts together (`Command::Send`: a new thread's first message) joins the list as a finished request (`adopt`).
//!
//! Posts to a room have a list of their own in a file of their own (`gpui-unsent-rooms.json`, `open_rooms`): neither list waits for the other, and a
//! window from before it leaves the file alone. The hub answers a post only after it woke every member, which takes many seconds in a big room, so a
//! post is done as soon as the room shows its id (`seen_in_room`) or the hub answered, whichever is first. Each try has a tag of its own (`next_asked`):
//! an answer that comes late is never taken for the next post's.
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::{sync::mpsc, time::{Duration, Instant}};

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    #[serde(default)]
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
    /** a post to this room (its id as the window has it), not a message to a thread */
    #[serde(default, skip_serializing_if = "Option::is_none")] // i18n-ok: a function name for serde
    pub room: Option<String>,
    /** a room post's pictures, by the ids the hub gave them at the upload */
    #[serde(default, skip_serializing_if = "Vec::is_empty")] // i18n-ok: a function name for serde
    pub attachments: Vec<String>,
}

#[derive(Default)]
pub struct Unsent {
    pub items: Vec<Item>,
    path: Option<PathBuf>,
    /** the ids this window has seen in its file (rooms: the writer's thread has them) */
    seen: HashSet<String>,
    dirty: bool, // chat list that could not be saved yet
    seq: u64,
    /** the addresses of the other hubs this window knows (`hubs::others`): a message written for one of them is not sent to this one */
    pub others: Vec<String>,
    /** the connection has its hub's greeting (requests go out) */
    pub live: bool,
    /// Answers belong to this hub's connection too. Their words live in the drafts file.
    pub(super) answers: Vec<super::asks::Pending>,
    /** rooms: the file is written by its own thread */
    writer: Option<mpsc::Sender<Write>>,
    /** rooms: what was asked on this connection and is not answered yet: the tag and the post's id */
    asked: Vec<(u64, String)>,
    /** rooms: posts the hub took that no picture of the room has shown yet */
    landed: Vec<(Item, Instant)>,
}
enum Write { File(Vec<Item>), Flush(mpsc::Sender<()>) }
/// The tags of room posts: this and up, one for each try.
pub const ROOM_TAG: u64 = 0xF2_0000_0000;
pub fn is_room_tag(tag: u64) -> bool { (ROOM_TAG..ROOM_TAG + (1 << 32)).contains(&tag) }
/// A post the hub took stays drawn this long at most when no picture shows it (a post deleted at once, a room that moved on).
const LANDED_FOR: Duration = Duration::from_secs(20);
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
/// The message as the hub's composer puts it together (session/composer.rs there): the quote it answers (the message's id and its text), the words, a line a file.
pub fn compose(words: &str, files: &[String], answers: Option<(&str, &str)>) -> String {
    let quote = answers.filter(|(id, full)| !id.is_empty() && !full.is_empty()).map(|(id, full)| {
        let q: String = full.chars().take(2000).collect();
        format!("<in_reply_to msg={id} chars={}>\n{q}\n</in_reply_to>", q.chars().count()) // i18n-ok: the block the hub and the agents read
    });
    let lines = files.iter().map(|p| format!("[attachment: {p}]")).collect::<Vec<_>>().join("\n"); // i18n-ok: the line that names a file
    quote.into_iter().chain([words.trim().to_string(), lines]).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n")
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

impl Item {
    /// Whether its thread or room is one of these hubs' (the window's key names the hub: `http://<host:port>|<id>`). An address nobody knows any
    /// more is not theirs: a hub that moved to another address still gets what was written for it.
    fn of_any(&self, hubs: &[String]) -> bool {
        self.room.as_deref().unwrap_or(&self.thread).rsplit_once('|').is_some_and(|(h, _)| hubs.contains(&crate::pairing::host_port(h).0))
    }
    /// Its text; for a room post of pictures only, their numbers.
    fn words(&self) -> String {
        if !self.text.is_empty() || self.attachments.is_empty() { return self.text.clone(); }
        let image = crate::i18n::trs("Image");
        (1..=self.attachments.len()).map(|n| format!("{image} {n}")).collect::<Vec<_>>().join(", ") // i18n-ok: the translated word and a number
    }
}

/// A hub's two lists: messages, and posts to rooms.
pub const FILES: [&str; 2] = ["gpui-unsent.json", "gpui-unsent-rooms.json"];
/// The file `name` of the hub whose drafts are in `drafts` (`<hub>.gpui-drafts.json`, or `gpui-drafts.json` beside this computer's own hub).
pub fn beside(drafts: &Path, name: &str) -> PathBuf {
    let of = drafts.file_name().and_then(|f| f.to_str()).and_then(|f| f.strip_suffix("gpui-drafts.json")).unwrap_or("");
    drafts.with_file_name(format!("{of}{name}"))
}
/// Windows before this one kept the lists of all paired hubs in one file of the folder `hubs`. Each item goes to the file of the hub it names (`hubs`:
/// address and credential); one that names none of them to the hub in use (`here`), which is where it would have been sent. An old file is removed only
/// when every item of it is in its new place. When a hub's own file is there and cannot be read, nothing is written and nothing removed.
pub fn to_their_hubs(folder: &Path, hubs: &[(String, PathBuf)], here: &Path) {
    let read = |p: &Path| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Vec<Item>>(&b).ok());
    for name in FILES {
        let old = folder.join(name);
        let Some(items) = read(&old) else { continue };
        let mut to: std::collections::BTreeMap<PathBuf, Vec<Item>> = Default::default();
        for i in items {
            let credential = hubs.iter().find(|(a, _)| i.of_any(std::slice::from_ref(a))).map_or(here, |(_, c)| c.as_path());
            to.entry(super::place::beside_credential(credential, name)).or_default().push(i);
        }
        if to.contains_key(&old) { continue }
        // all are read before the first is written: a list divided by half would bring back what was sent since
        let own = |f: &Path| match std::fs::read(f) { Ok(b) => serde_json::from_slice::<Vec<Item>>(&b).ok(), Err(e) => (e.kind() == std::io::ErrorKind::NotFound).then(Vec::new) };
        let Some(lists) = to.into_iter().map(|(f, more)| own(&f).map(|list| (f, list, more))).collect::<Option<Vec<_>>>() else { continue };
        let all = lists.into_iter().all(|(file, mut list, more)| {
            let new: Vec<Item> = more.iter().filter(|m| !list.iter().any(|x| x.msg == m.msg)).cloned().collect();
            list.splice(0..0, new); // they are the older ones
            write_private(&file, &serde_json::to_vec(&list).unwrap_or_default());
            read(&file).is_some_and(|l| more.iter().all(|m| l.iter().any(|x| x.msg == m.msg)))
        });
        if all { let _ = std::fs::remove_file(&old); }
    }
}
/// Through a temp file only the person can read, so a crash never leaves half a list.
fn write_private(path: &Path, bytes: &[u8]) -> bool {
    use std::io::Write;
    let tmp = crate::keepfile::temp(path);
    let mut o = std::fs::OpenOptions::new(); o.write(true).create(true).truncate(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
    o.open(&tmp).and_then(|mut f| f.write_all(bytes)).is_ok() && crate::plat::make_private(&tmp).is_ok() && std::fs::rename(tmp, path).is_ok()
}
/// This window's list (`mine`) on what the file has now (None: no file). An item of the file this window never saw is another window's and stays; one it saw
/// and has no more is done, and goes; one of its own that it saw there and the file has no more was sent or taken back in another window, and is not put back.
fn merged(file: Option<Vec<Item>>, mine: &[Item], seen: &HashSet<String>) -> Vec<Item> {
    let Some(file) = file else { return mine.to_vec() };
    let of = |l: &[Item], id: &str| l.iter().find(|x| x.msg == id).cloned();
    let new: Vec<Item> = mine.iter().filter(|m| !seen.contains(&m.msg) && of(&file, &m.msg).is_none()).cloned().collect();
    file.iter().filter_map(|f| of(mine, &f.msg).or_else(|| (!seen.contains(&f.msg)).then(|| f.clone()))).chain(new).collect()
}
fn put(path: &Path, mine: &[Item], seen: &mut HashSet<String>) -> bool {
    let _lock = crate::keepfile::locked(path);
    let all = merged(crate::keepfile::read(path, u64::MAX), mine, seen);
    let Ok(bytes) = serde_json::to_vec(&all) else { return false };
    if !crate::keepfile::may_write(path) || !write_private(path, &bytes) { return false }
    seen.extend(mine.iter().map(|i| i.msg.clone()));
    true
}

impl Unsent {
    pub fn open(path: PathBuf) -> Self {
        let mut items: Vec<Item> = crate::keepfile::read(&path, u64::MAX);
        for i in &mut items { i.out = false } // what was on its way when the window closed goes again (the hub posts one id once)
        Self { seen: items.iter().map(|i| i.msg.clone()).collect(), items, path: Some(path), ..Self::default() }
    }
    /// The list of room posts. Its file is written off the calling thread: Send must not wait for the disk.
    pub fn open_rooms(path: PathBuf) -> Self {
        let mut u = Self::open(path.clone());
        u.items.retain(|i| i.room.is_some());
        let (tx, rx) = mpsc::channel(); let mut seen = std::mem::take(&mut u.seen);
        std::thread::spawn(move || {
            // Keep a failed snapshot for flush. A newer list always supersedes it.
            let mut list = None;
            while let Ok(first) = rx.recv() {
                let mut acks = Vec::new();
                for w in std::iter::once(first).chain(rx.try_iter()) {
                    match w { Write::File(l) => list = Some(l), Write::Flush(a) => acks.push(a) }
                }
                if list.as_deref().is_some_and(|l| put(&path, l, &mut seen)) { list = None; }
                for a in acks { let _ = a.send(()); }
            }
        });
        u.writer = Some(tx);
        u
    }
    /// Retry a failed save on close or hub switch. Wait up to a second for the room writer.
    pub fn flush(&mut self) {
        if self.dirty { self.save(); }
        let (a, r) = mpsc::channel();
        if self.writer.as_ref().is_some_and(|w| w.send(Write::Flush(a)).is_ok()) { let _ = r.recv_timeout(Duration::from_secs(1)); }
    }
    fn save(&mut self) {
        if let Some(w) = &self.writer { let _ = w.send(Write::File(self.items.clone())); return; }
        if let Some(p) = &self.path { self.dirty = !put(p, &self.items, &mut self.seen); }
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
        self.items.push(Item { thread: thread.into(), text: text.into(), msg: msg.clone(), bot, ..Item::default() });
        self.save();
        msg
    }
    /// Keep a post for `room`, with the pictures above its box.
    pub fn push_room(&mut self, room: &str, text: &str, attachments: Vec<String>, now_ms: u64) -> String {
        self.seq += 1;
        let msg = format!("r{now_ms}-{}", self.seq);
        self.items.push(Item { room: Some(room.into()), text: text.into(), msg: msg.clone(), attachments, ..Item::default() });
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
    pub fn remove(&mut self, msg: &str) -> Option<String> { self.take(msg).map(|i| i.text) }
    /// The same, the whole of it.
    pub fn take(&mut self, msg: &str) -> Option<Item> {
        let i = self.items.iter().position(|x| x.msg == msg)?;
        let item = self.items.remove(i);
        self.save();
        Some(item)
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
        let others = &self.others;
        let i = self.items.iter_mut().find(|x| x.why.is_empty() && !x.of_any(others))?;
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
    /// The next room post to send, with the tag its answer comes back under.
    pub fn next_asked(&mut self) -> Option<(u64, Item)> {
        let i = self.next()?;
        self.seq += 1;
        let tag = ROOM_TAG + (self.seq & 0xffff_ffff);
        self.asked.push((tag, i.msg.clone()));
        Some((tag, i))
    }
    /// It could not be handed over: it waits for the next occasion.
    pub fn not_asked(&mut self, tag: u64) {
        let Some(n) = self.asked.iter().position(|a| a.0 == tag) else { return };
        let msg = self.asked.remove(n).1;
        if let Some(i) = self.items.iter_mut().find(|x| x.msg == msg) { i.out = false; self.save(); }
    }
    /// The hub's answer to a room post. A post the room already shows is done, whatever is answered.
    pub fn answered_asked(&mut self, tag: u64, ok: bool, why: &str) {
        let Some(n) = self.asked.iter().position(|a| a.0 == tag) else { return };
        let msg = self.asked.remove(n).1;
        if let Some(done) = self.answered(&msg, ok, why) { self.landed.push((done, Instant::now())); }
    }
    /// The ids `room` shows now: posts of this list among them are done. True when one was still in the list, so the next can go. (A swarm that
    /// lives on another machine puts the machine's name before the id.)
    pub fn seen_in_room(&mut self, room: &str, ids: &HashSet<&str>) -> bool {
        if self.items.is_empty() && self.landed.is_empty() { return false; }
        let shown = |x: &Item| x.room.as_deref().is_some_and(|r| thread_matches(r, room)) && ids.iter().any(|id| id.strip_suffix(x.msg.as_str()).is_some_and(|p| p.is_empty() || p.ends_with('.')));
        self.landed.retain(|(x, at)| at.elapsed() < LANDED_FOR && !shown(x));
        let before = self.items.len();
        self.items.retain(|x| !shown(x));
        let done = self.items.len() != before;
        if done { self.save(); }
        done
    }
    /// The posts of this list for `room`, as rows of its page, after the hub's own.
    pub fn room_posts(&self, room: &str) -> Vec<Value> {
        let here = |x: &&Item| x.room.as_deref().is_some_and(|r| thread_matches(r, room));
        self.landed.iter().map(|l| &l.0).filter(here).map(|x| (x, true)).chain(self.items.iter().filter(here).map(|x| (x, false))).map(|(x, landed)| {
            let state = if !x.why.is_empty() { crate::i18n::tf("send.failed.why", &[("why", crate::i18n::trs(&x.why).into())]) }
                else if landed || self.live { crate::i18n::trs("Sending…") } else { crate::i18n::t("send.queued.retrying") };
            json!({"id": format!("{LOCAL_PREFIX}{}", x.msg), "from": "you", "text": x.words(), "ago": state, "mine": true, "guard": false, "blocks": []})
        }).collect()
    }
    /// This list's posts at the end of an open room's page, and the ones that wait above its box. A post the hub's picture has is done: true when
    /// the next can go. (Looked up, never indexed: `bot["swarm"]["posts"]` on a plain room would make a swarm of it.)
    pub fn into_room(&mut self, bot: &mut Value) -> bool {
        let room = crate::string(bot, "id");
        let at = if bot.pointer("/swarm/posts").is_some_and(Value::is_array) { "/swarm/posts" } else { "/posts" };
        let Some(posts) = bot.pointer_mut(at).and_then(Value::as_array_mut) else { return false };
        posts.retain(|p| !p["id"].as_str().is_some_and(|id| id.starts_with(LOCAL_PREFIX)));
        let ids = posts.iter().filter_map(|p| p["id"].as_str()).collect();
        let done = self.seen_in_room(&room, &ids);
        posts.extend(self.room_posts(&room));
        bot["unsentRows"] = Value::Array(self.room_rows(&room));
        done
    }
    /// The answer to the one on its way.
    #[cfg(test)]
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
        for answer in &mut self.answers { answer.tag = None; }
        self.asked.clear();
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
    pub fn rows(&self, thread: &str) -> Vec<Value> { self.rows_of(|x| thread_matches(&x.thread, thread) && !(self.live && x.out && x.why.is_empty())) }
    /// `rows` beside a timeline that draws `entries`: a message waiting there with its own Edit and Dismiss has no second line over the box.
    pub fn rows_beside(&self, thread: &str, entries: &Value) -> Vec<Value> {
        let drawn: HashSet<&str> = entries.as_array().into_iter().flatten().filter_map(|e| e["id"].as_str()?.strip_prefix(LOCAL_PREFIX)).collect();
        let mut rows = self.rows(thread);
        rows.retain(|r| r["tag"] != "Unsent" || !r["msg"].as_str().is_some_and(|m| drawn.contains(m)));
        rows
    }
    /// The same for a room: what is refused, and all of them while there is no hub.
    pub fn room_rows(&self, room: &str) -> Vec<Value> { self.rows_of(|x| x.room.as_deref().is_some_and(|r| thread_matches(r, room)) && !(self.live && x.why.is_empty())) }
    fn rows_of(&self, wanted: impl Fn(&Item) -> bool) -> Vec<Value> {
        let first = |t: &str| {
            let (body, files) = shown(t);
            let names = || files.iter().filter_map(|f| f["label"].as_str()).collect::<Vec<_>>().join(", ");
            body.lines().map(str::trim).find(|l| !l.is_empty()).map_or_else(names, str::to_string).chars().take(200).collect::<String>()
        };
        self.items.iter()
            .filter(|x| wanted(x))
            .map(|x| {
                let words = first(&x.words());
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
                    "text": if refused { format!("{words} ({})", x.why) } else { words }, // i18n-ok: the person's words and the reason, no words of ours
                    "buttons": buttons,
                })
            })
            .collect()
    }
    /// The RPC method for sending `i`: `bots.say` in a local bot chat (when not carrying voice metadata), else `turn.start` (far bots `<link>~<id>` go via `turn.start` to their `<link>~<thread>`).
    pub fn method(i: &Item) -> &'static str {
        if i.room.is_some() { return "bots.post"; }
        if i.bot.as_deref().is_some_and(|b| !b.is_empty() && !b.contains('~')) && i.voice.is_none() { "bots.say" } else { "turn.start" }
    }
    /// The request that sends one (as the composer's Send does: mode steer, into a running turn at once).
    /// (`thread` is the window's key, `<hub>|<id>`: the hub is asked about its own id.)
    pub fn request(i: &Item) -> Value {
        if let Some(room) = &i.room {
            let mut r = json!({"room": super::attach::raw_id(room), "text": i.text, "msg": i.msg});
            if !i.attachments.is_empty() { r["attachments"] = i.attachments.iter().map(|id| json!({"id": id})).collect(); }
            return r;
        }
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
    #[test]
    fn short_write_retries_only_the_latest_unsent_list_at_flush() {
        for room in [false, true] {
            let dir = crate::tmp::dir("unsent-full");
            let file = dir.join("out.json");
            let tmp = crate::keepfile::temp(&file);
            let mut u = if room { Unsent::open_rooms(file.clone()) } else { Unsent::open(file.clone()) };
            let push = |u: &mut Unsent, words: &str| if room {
                u.push_room("room", words, vec![], 1)
            } else { u.push("thread", words, 1) };
            let saved = || Unsent::open(file.clone()).items.into_iter().map(|i| i.text).collect::<Vec<_>>();
            push(&mut u, "one");
            u.flush();
            std::fs::create_dir(&tmp).unwrap(); // refuse all writes to the temporary file
            let removed = push(&mut u, "two");
            u.flush();
            u.remove(&removed);
            push(&mut u, "three");
            u.flush();
            assert_eq!(saved(), ["one"]);
            std::fs::remove_dir(&tmp).unwrap();
            u.flush();
            assert_eq!(saved(), ["one", "three"]);
        }
    }

    #[test] fn a_message_is_put_together_as_the_hub_does_it() {
        let f = |p: &[&str]| p.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        assert_eq!(compose(" hi ", &f(&["/a b.png", "/c.pdf"]), None), "hi\n\n[attachment: /a b.png]\n[attachment: /c.pdf]"); // i18n-ok: test
        assert_eq!(compose("", &f(&["/a.png"]), None), "[attachment: /a.png]"); // i18n-ok: test
        assert_eq!(compose("ok", &[], Some(("m7", "hi there"))), "<in_reply_to msg=m7 chars=8>\nhi there\n</in_reply_to>\n\nok"); // i18n-ok: test
        assert!(compose("ok", &[], Some(("m7", &"é".repeat(2100)))).starts_with("<in_reply_to msg=m7 chars=2000>\n")); // i18n-ok: test
        let whole = compose("ok", &f(&["/a.png", "/b.png"]), Some(("m7", "q"))); let (words, files) = shown(&whole); assert_eq!((words, files.len()), ("ok", 2));
    }
    use core::prelude::v1::test;
    #[test] fn unsent_messages_wait_show_and_go_one_at_a_time_in_order() {
        let dir = crate::tmp::dir("unsent"); let f = dir.join("u.json");
        let mut u = Unsent::open(f.clone());
        let a = u.push("h|t1", "first\nmore", 5); let b = u.push("h|t1", "second", 5); let c = u.push("t2", "other", 5);
        let r = u.rows("h|t1"); assert_eq!(r.len(), 2); assert_eq!((r[0]["tag"].as_str(), r[0]["text"].as_str()), (Some("Unsent"), Some("first")));
        assert_eq!(r[1]["buttons"], json!([{"label":"Edit","action":"u-edit","value":b},{"label":"Remove","action":"u-remove","value":b}]));
        let bubbles = json!(u.merge_into_entries(vec![], "h|t1")); assert!(u.rows_beside("h|t1", &bubbles).is_empty(), "drawn in the talk: not a second time over the box");
        assert_eq!(u.rows_beside("h|t1", &Value::Null), r, "a talk not drawn yet: over the box");
        assert_eq!(u.remove(&b).as_deref(), Some("second"), "Edit and Remove take it out; Edit puts this back in the draft");
        let n = u.next().unwrap(); assert_eq!(n.msg, a); assert_eq!(Unsent::method(&n), "turn.start"); assert_eq!(Unsent::request(&n), json!({"thread":"t1","text":"first\nmore","msg":a,"mode":"steer"}));
        assert!(u.next().is_none(), "one at a time");
        u.lost(); assert_eq!(u.next().unwrap().msg, a, "a send cut off goes again, with the same id");
        u.answered(&a, true, ""); assert_eq!(u.next().unwrap().msg, c);
        u.answered(&c, false, "unknown thread"); assert_eq!(u.rows("t2")[0]["text"], "other (unknown thread)"); assert!(u.next().is_none(), "a refused one is not sent again");
        assert_eq!(u.rows("t2")[0]["buttons"][0]["action"], "u-retry", "refused row offers Retry");
        assert_eq!(u.rows_beside("t2", &json!(u.merge_into_entries(vec![], "t2"))), u.rows("t2"), "a refused one keeps its row");
        let again = Unsent::open(f); assert_eq!(again.items.len(), 1, "kept on disk"); assert_eq!(again.items[0].why, "unknown thread");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test] fn a_message_for_another_hub_stays_and_does_not_hold_up_this_hubs() {
        let dir = crate::tmp::dir("unsent-other"); let mut u = Unsent::open(dir.join("u.json"));
        let a = u.push("http://10.0.0.1:3799|ta", "for A", 5); let room = u.push_room("http://10.0.0.1:3799|ra", "post for A", vec![], 5);
        let b = u.push("http://10.0.0.2:3799|tb", "for B", 5); let moved = u.push("http://10.0.0.9:3799|tb", "B under an address it had", 5); let bare = u.push("tb", "no hub named", 5);
        u.others = vec!["10.0.0.1:3799".into()];
        let sent: Vec<String> = std::iter::from_fn(|| { let i = u.next()?; u.answered(&i.msg, true, ""); Some(i.msg) }).collect();
        assert_eq!(sent, [b, moved, bare]);
        assert_eq!(u.items.iter().map(|i| (i.msg.as_str(), i.why.as_str())).collect::<Vec<_>>(), [(a.as_str(), ""), (room.as_str(), "")], "they wait, and nobody refused them");
        assert_eq!(u.rows("http://10.0.0.1:3799|ta")[0]["tag"], "Unsent");
        u.others = vec!["10.0.0.2:3799".into()];
        assert_eq!(u.next().unwrap().msg, a, "back on A it goes by itself");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test] fn the_list_all_paired_hubs_shared_goes_to_their_own() {
        let d = crate::tmp::dir("unsent-split"); let hubs = d.join("hubs"); std::fs::create_dir_all(&hubs).unwrap(); let (a, b) = (hubs.join("a.token"), hubs.join("b.token"));
        let mut old = Unsent::open(hubs.join(FILES[0]));
        old.push("http://10.0.0.1:3799|ta", "for A", 1); old.push("http://10.0.0.2:3799|tb", "for B", 2); old.push("http://10.0.0.9:3799|tx", "nobody knows it", 3);
        Unsent::open(hubs.join(FILES[1])).push_room("r1", "a post", vec![], 4);
        let of = |c: &Path, n: usize| Unsent::open(super::super::place::beside_credential(c, FILES[n])).items.iter().map(|i| i.text.clone()).collect::<Vec<_>>();
        Unsent::open(super::super::place::beside_credential(&b, FILES[0])).push("tb", "newer", 9);
        let list = [("10.0.0.1:3799".to_string(), a.clone()), ("10.0.0.2:3799".to_string(), b.clone())];
        for _ in 0..2 { to_their_hubs(&hubs, &list, &a); } // (the second time there is nothing to do)
        assert_eq!((of(&a, 0), of(&b, 0)), (vec!["for A".to_string(), "nobody knows it".into()], vec!["for B".to_string(), "newer".into()])); // i18n-ok: test
        assert_eq!((of(&a, 1), of(&b, 1).len()), (vec!["a post".to_string()], 0)); // i18n-ok: test
        assert!(FILES.iter().all(|n| !hubs.join(n).exists()));
        assert_eq!(beside(&hubs.join("a.gpui-drafts.json"), FILES[1]), super::super::place::beside_credential(&a, FILES[1]));
        assert_eq!(beside(&d.join("gpui-drafts.json"), FILES[0]), d.join(FILES[0]));
    }
    #[test] fn a_damaged_list_of_a_hub_is_left_alone_and_so_is_the_shared_one() {
        let d = crate::tmp::dir("unsent-split-bad"); let hubs = d.join("hubs"); std::fs::create_dir_all(&hubs).unwrap(); let (a, b) = (hubs.join("a.token"), hubs.join("b.token"));
        let mut old = Unsent::open(hubs.join(FILES[0])); old.push("http://10.0.0.1:3799|ta", "for A", 1); old.push("http://10.0.0.2:3799|tb", "for B", 2);
        let shared = std::fs::read(hubs.join(FILES[0])).unwrap();
        let of = |c: &Path| super::super::place::beside_credential(c, FILES[0]); std::fs::write(of(&b), b"[{\"text\":\"cut o").unwrap();
        let list = [("10.0.0.1:3799".to_string(), a.clone()), ("10.0.0.2:3799".to_string(), b.clone())];
        to_their_hubs(&hubs, &list, &a);
        assert_eq!(std::fs::read(of(&b)).unwrap(), b"[{\"text\":\"cut o"); assert_eq!(std::fs::read(hubs.join(FILES[0])).unwrap(), shared); assert!(!of(&a).exists());
        std::fs::remove_file(of(&b)).unwrap(); to_their_hubs(&hubs, &list, &a);
        assert!(of(&a).exists() && of(&b).exists() && !hubs.join(FILES[0]).exists());
    }
    #[test] fn pictures_go_with_their_message_to_its_hubs_own_list() {
        let d = crate::tmp::dir("unsent-split-files"); let hubs = d.join("hubs"); std::fs::create_dir_all(&hubs).unwrap(); let (a, b) = (hubs.join("a.token"), hubs.join("b.token"));
        let whole = compose("look", &["/a/k1-red.png".into(), "/a/k2-blue.png".into()], Some(("m7", "one\ntwo")));
        Unsent::open(hubs.join(FILES[0])).push("http://10.0.0.2:3799|tb", &whole, 1);
        Unsent::open(hubs.join(FILES[1])).push_room("http://10.0.0.2:3799|rb", "", vec!["k3.png".into()], 2);
        to_their_hubs(&hubs, &[("10.0.0.2:3799".to_string(), b.clone())], &a);
        let of = |n: usize| Unsent::open(super::super::place::beside_credential(&b, FILES[n])).items.remove(0);
        assert_eq!((of(0).text, of(1).attachments), (whole, vec!["k3.png".to_string()]));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn two_windows_keep_each_others_messages_and_bring_none_back() {
        let dir = crate::tmp::dir("unsent-two"); let f = dir.join("u.json"); let r = dir.join("r.json");
        let on = |f: &Path| Unsent::open(f.into()).items.into_iter().map(|i| i.text).collect::<Vec<_>>();
        Unsent::open(f.clone()).push("t1", "before", 1);
        let (mut a, mut b) = (Unsent::open(f.clone()), Unsent::open(f.clone()));
        a.push("t1", "first", 2); let second = b.push("t2", "second", 3); assert_eq!(on(&f), ["before", "first", "second"]);
        // sent in one: the other still has it in its list, and does not put it back
        let old = a.items[0].msg.clone(); a.answered(&old, true, ""); assert_eq!(on(&f), ["first", "second"]);
        let third = b.push("t2", "third", 4); assert_eq!(b.items.len(), 3); assert_eq!(on(&f), ["first", "second", "third"]);
        b.answered(&old, true, ""); b.answered(&second, true, ""); b.remove(&third); assert_eq!(on(&f), ["first"]);
        // rooms: the same, by the thread that writes them
        let (mut a, mut b) = (Unsent::open_rooms(r.clone()), Unsent::open_rooms(r.clone()));
        let one = a.push_room("r1", "one", vec![], 5); a.flush(); b.push_room("r1", "two", vec![], 6); b.flush(); assert_eq!(on(&r), ["one", "two"]);
        a.take(&one); a.flush(); assert_eq!(on(&r), ["two"]);
    }
    #[test] fn a_list_that_is_gone_damaged_or_not_readable_loses_nothing_of_either() {
        let dir = crate::tmp::dir("unsent-kept"); let f = dir.join("u.json"); let bad = "[{\"text\":\"cut o";
        let on = |f: &Path| Unsent::open(f.into()).items.into_iter().map(|i| i.text).collect::<Vec<_>>();
        std::fs::write(&f, bad).unwrap(); let mut u = Unsent::open(f.clone()); u.push("t", "one", 1);
        assert_eq!(on(&f), ["one"]); assert_eq!(std::fs::read_to_string(crate::keepfile::kept_as(&f)).unwrap(), bad);
        std::fs::remove_file(&f).unwrap(); u.push("t", "two", 2); assert_eq!(on(&f), ["one", "two"], "no file says nothing about what was sent");
        let there = std::fs::read(&f).unwrap(); let g = dir.join("g.json"); std::fs::create_dir(&g).unwrap();
        let mut u = Unsent::open(g.clone()); u.push("t", "three", 3); assert!(g.is_dir()); assert_eq!(u.items.len(), 1);
        std::fs::remove_dir(&g).unwrap(); std::fs::write(&g, there).unwrap(); u.push("t", "four", 4); assert_eq!(on(&g), ["one", "two", "three", "four"]);
    }
    #[test] fn a_message_with_files_waits_with_them_and_comes_back_with_them() {
        let dir = crate::tmp::dir("unsent-files"); let f = dir.join("u.json"); let mut u = Unsent::open(f.clone());
        let item = |msg: &str, text: &str| Item { thread: "t1".into(), text: text.into(), msg: msg.into(), ..Item::default() };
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

    #[test] fn room_posts_go_in_order_and_are_done_when_the_room_shows_them_or_the_hub_answers() {
        let dir = crate::tmp::dir("unsent-rooms"); let f = dir.join("r.json");
        let mut u = Unsent::open_rooms(f.clone());
        let a = u.push_room("h|r1", "one", vec![], 5); let b = u.push_room("h|r1", "", vec!["x.png".into(), "y.png".into()], 5); let c = u.push_room("r2", "three", vec![], 5);
        // without a hub all of them wait, in the room they are for; and they are in the file
        assert_eq!(u.room_rows("r1").len(), 2); assert_eq!(u.room_posts("r1").len(), 2); assert_eq!(u.room_posts("r2").len(), 1); assert!(u.room_posts("r3").is_empty());
        assert_eq!(u.room_rows("r1")[1]["text"], "Image 1, Image 2", "pictures only: a row that says something");
        u.flush(); let mut u = Unsent::open_rooms(f.clone()); assert_eq!(u.items.len(), 3, "a new window has them");
        u.live = true; assert!(u.room_rows("r1").is_empty(), "on their way: the room's own rows say so");
        let (ta, i) = u.next_asked().unwrap(); assert_eq!((Unsent::method(&i), Unsent::request(&i)), ("bots.post", json!({"room": "r1", "text": "one", "msg": a})));
        assert!(is_room_tag(ta) && !is_room_tag(TAG)); assert!(u.next_asked().is_none(), "one at a time");
        // the room shows it before the hub answers: the next goes, and the late answer (a refusal even) is not the next one's
        assert!(!u.seen_in_room("r2", &HashSet::from([a.as_str()])), "another room"); assert!(u.seen_in_room("h|r1", &HashSet::from(["p0", a.as_str()])));
        let (tb, i) = u.next_asked().unwrap(); assert_eq!(Unsent::request(&i), json!({"room": "r1", "text": "", "msg": b, "attachments": [{"id": "x.png"}, {"id": "y.png"}]}));
        u.answered_asked(ta, false, "late"); assert!(u.items.iter().all(|x| x.why.is_empty())); assert!(u.next_asked().is_none(), "b is still on its way");
        // answered before the room shows it: it stays drawn until the room does, also under a linked machine's name
        u.answered_asked(tb, true, ""); assert_eq!(u.items.len(), 1); assert_eq!(u.room_posts("r1").len(), 1);
        let far = format!("pm1.{b}"); assert!(!u.seen_in_room("r1", &HashSet::from([far.as_str()])), "nothing more to send for it"); assert!(u.room_posts("r1").is_empty());
        // refused: it stays with why, and waits for the person; the ones after it do not
        let (tc, _) = u.next_asked().unwrap(); u.answered_asked(tc, false, "no such room"); assert!(u.next_asked().is_none());
        assert_eq!(u.room_rows("r2")[0]["buttons"][0]["action"], "u-retry"); assert_eq!(u.room_rows("r2")[0]["text"], "three (no such room)");
        assert!(u.retry(&c)); assert_eq!(u.next_asked().unwrap().1.msg, c, "under the id it had");
        assert_eq!(u.take(&c).unwrap().text, "three"); u.flush(); assert!(Unsent::open_rooms(f).items.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn a_post_shown_at_once_leaves_a_plain_room_a_plain_room() {
        let dir = crate::tmp::dir("unsent-rooms-page"); let mut u = Unsent::open_rooms(dir.join("r.json")); u.live = true;
        let a = u.push_room("r1", "hello", vec![], 5); u.push_room("s1", "go on", vec![], 5);
        let mut room = json!({"kind": "room", "id": "r1", "posts": [{"id": "p1"}]});
        assert!(!u.into_room(&mut room)); assert!(!u.into_room(&mut room), "twice: still there once");
        assert!(room.get("swarm").is_none(), "{room}"); assert_eq!(room["posts"].as_array().unwrap().len(), 2); assert_eq!((&room["posts"][1]["text"], &room["posts"][1]["mine"]), (&json!("hello"), &json!(true)));
        // the hub's own row for it came: it takes the place of this window's
        let mut took = json!({"kind": "room", "id": "r1", "posts": [{"id": "p1"}, {"id": a}]});
        assert!(u.into_room(&mut took)); assert_eq!(took["posts"], json!([{"id": "p1"}, {"id": a}]));
        let mut swarm = json!({"kind": "room", "id": "s1", "swarm": {"posts": []}});
        u.into_room(&mut swarm); assert_eq!(swarm["swarm"]["posts"][0]["text"], "go on"); assert!(swarm.get("posts").is_none());
        // a room whose posts are not there yet: nothing is made up
        let mut bare = json!({"kind": "room", "id": "s1"}); let was = bare.clone(); assert!(!u.into_room(&mut bare)); assert_eq!(bare, was);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn a_room_post_cut_off_goes_again_and_an_id_that_only_ends_alike_is_not_it() {
        let dir = crate::tmp::dir("unsent-rooms-cut"); let mut u = Unsent::open_rooms(dir.join("r.json")); u.live = true;
        let a = u.push_room("r1", "one", vec![], 5); let (old, _) = u.next_asked().unwrap();
        u.lost(); assert!(u.next_asked().is_some_and(|(t, i)| i.msg == a && t != old));
        u.answered_asked(old, true, ""); assert_eq!(u.items.len(), 1, "the old connection's tag means nothing now");
        let other = format!("9{a}"); assert!(!u.seen_in_room("r1", &HashSet::from([other.as_str()])));
        let (t, _) = { u.lost(); u.next_asked().unwrap() }; u.not_asked(t); assert_eq!(u.next_asked().unwrap().1.msg, a, "not handed over: again");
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
#[cfg(all(test, target_os = "linux"))]
mod silent_tests {
    use crate::{hub::{Command, Event}, screens::unsent::{split, Unsent}, Backplane};
    use gpui::*; use serde_json::{json, Value}; use core::prelude::v1::test;
    #[test] fn a_message_with_a_picture_is_kept_when_the_line_goes_silent() {
        let o = crate::screens::size_matrix::child("screens::unsent::silent_tests::sent_on_a_silent_line", &crate::tmp::dir("silent-line-home")).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }
    fn picture(files: &[&str], replying: Value) -> Event {
        let listed: Vec<Value> = files.iter().map(|p| json!({"path": p, "name": "a.png", "image": true})).collect();
        Event::Picture(json!({"shown": {"thread": {"id": "t1", "entries": [], "attaching": listed, "replying": replying}}}), Default::default())
    }
    /// The hub takes every request and answers none: what was sent is on the disk, in order, and goes once each when a hub answers again.
    #[test]
    #[ignore = "opens a window: a_message_with_a_picture_is_kept_when_the_line_goes_silent runs it in a home of its own"] // i18n-ok: test
    fn sent_on_a_silent_line() {
        gpui::enable_headless_windows();
        let dir = crate::tmp::dir("silent-line"); let (token, list) = (dir.join("unused"), dir.join("unsent.json"));
        Application::headless().run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), move |w, cx| cx.new(|cx| {
                let mut a = crate::screens::text_bounds::test_app(w, cx, token); (a.pair, a.usable) = (None, true); a
            })).unwrap();
            window.update(cx, |a, _, cx| {
                let (tx, mut rx) = tokio::sync::mpsc::channel(256); a.tx = tx;
                a.screens.unsent = Unsent::open(list.clone()); a.screens.unsent.live = true;
                a.status = "Connected".into(); a.selected = "t1".into(); // i18n-ok: test
                let press = |a: &mut Backplane, text: &str, cx: &mut Context<Backplane>| {
                    a.input.update(cx, |i, cx| i.set(text.into(), cx)); a.do_send(cx);
                    assert_eq!(a.input.read(cx).content.as_str(), "", "it left the box"); // i18n-ok: test
                };
                let kept = |list: &std::path::Path| Unsent::open(list.into()).items.into_iter().map(|i| i.text).collect::<Vec<_>>();
                a.receive(picture(&["/a.png"], Value::Null), cx);
                // The PDF has finished uploading but the view has not listed it yet.
                let pdf = || crate::screens::image_tokens::Batch {
                    thread: "t1".into(), at: 0, draft: String::new(), going: Default::default(), lost: Default::default(),
                    paths: std::sync::Arc::new(std::sync::Mutex::new(vec!["/file.pdf".into()])),
                };
                a.screens.attacher.batches.push(pdf());
                press(a, "look", cx);
                a.receive(Event::Data("attach-lost", json!("/file.pdf")), cx);
                assert!(a.screens.attacher.batches.is_empty());
                assert_eq!(kept(&list), ["look\n\n[attachment: /a.png]"], "words and picture are on the disk at the press"); // i18n-ok: test
                assert_eq!(a.data["thread"]["attaching"], json!([]), "the picture went with it"); // i18n-ok: test
                a.receive(picture(&["/a.png"], Value::Null), cx); // an answer from before the press still lists it
                press(a, "and this", cx); // i18n-ok: test
                a.receive(picture(&["/b.png", "/c.png"], json!({"id": "m7", "text": "one", "full": "one\ntwo"})), cx);
                press(a, "", cx);
                a.receive(picture(&[], json!({"id": "m7", "text": "one", "full": "one\ntwo"})), cx);
                press(a, "last", cx);
                let all = ["look\n\n[attachment: /a.png]", "and this", // i18n-ok: test
                    "<in_reply_to msg=m7 chars=7>\none\ntwo\n</in_reply_to>\n\n[attachment: /b.png]\n[attachment: /c.png]", "last"]; // i18n-ok: test
                assert_eq!(kept(&list), all);
                let rows: Vec<String> = a.data["thread"]["entries"].as_array().unwrap().iter().filter(|e| e["kind"] == "user").map(|e| e["localState"].as_str().unwrap_or("").into()).collect();
                assert_eq!(rows, ["sending", "queued", "queued", "queued"], "all four are shown as waiting"); // i18n-ok: test
                // the window finds out: nothing is lost, nothing is back in the box
                a.receive(Event::Error("gone".into()), cx);
                assert_eq!(a.input.read(cx).content.as_str(), ""); assert_eq!(kept(&list), all);
                // a restart, and a hub that answers: each once, in order
                let (mut again, mut went) = (Unsent::open(list.clone()), vec![]);
                while let Some(i) = again.next() { went.push(split(&i.text).0.to_string()); again.answered(&i.msg, true, ""); }
                assert_eq!(went.len(), 4); assert_eq!((went[0].as_str(), went[1].as_str(), went[3].as_str()), ("look", "and this", "last")); // i18n-ok: test
                let (mut asked, mut composed) = (0, 0);
                while let Ok(c) = rx.try_recv() { match c { Command::Ask(m, ..) if m == "turn.start" => asked += 1, Command::Send(_) => composed += 1, _ => {} } }
                assert_eq!((asked, composed), (1, 0), "one is on its way, and none waits for the hub to put it together"); // i18n-ok: test
                a.status = "Connected".into();
                a.receive(picture(&[], Value::Null), cx);
                a.screens.attacher.batches.push(pdf());
                let launch = "/spawn demo opus check";
                a.input.update(cx, |i, cx| i.set(launch.into(), cx));
                a.do_send(cx);
                assert!(a.screens.projects.launching.is_none());
                a.receive(Event::Picture(json!({"shown":{"thread":{"id":"t1","entries":[],
                    "attaching":[{"path":"/file.pdf","image":false}]}}}), Default::default()), cx);
                assert_eq!(a.input.read(cx).content.as_str(), launch);
                a.do_send(cx);
                assert!(a.screens.projects.launching.is_some());
                assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|cmd| matches!(cmd,
                    Command::Rpc(_, p, "composer-launch") if p.0["text"] == "/spawn demo opus check\n\n[attachment: /file.pdf]")));
            }).unwrap();
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
}
