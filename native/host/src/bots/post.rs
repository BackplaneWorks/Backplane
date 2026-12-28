//! A post in a room: the post is logged, then every other member here hears it,
//! several at a time, each bot in the order of the log (BotWoke, then the message; `waking.rs`). Used for a person's post (`from` empty) and for a bot's (room_post, bot_send).
use super::{mail::mailbox::room_parts, rpc::{note, Bots}, waking::Wake, world::{World, THREAD}};
use serde_json::{json, Value};

/// the room a post goes to
pub struct RoomRef { pub id: String, pub name: String, pub members: Vec<String> }
/// What is left to do once the world lock is let go: the members to wake and the mail to file
pub struct Pending { wakes: Vec<Wake>, filing: Option<(Vec<String>, String)>, now: u64, sender: String, room: String, mid: String, text: String, from: String,
    /// the member threads that hear it (batched: `swarm::give`), and those among them it is urgent for (the person's post, a mention)
    pub(super) threads: Vec<String>, pub(super) urgent: Vec<String> }
impl Pending {
    /// Only derived deliveries receive instructions, never the person's RoomPosted text.
    pub(super) fn add_person_hint(&mut self, hint: &str) {
        if hint.is_empty() { return }
        for w in &mut self.wakes { w.text.push_str(hint) }
        self.text.push_str(hint);
    }
}
/// How a post is heard and what it carries beyond its text (docs/SWARM.md): `live` false holds it (a guard, a paused room: nobody is woken);
/// `fields` are added to the RoomPosted (tags, reply, mentions, files, thread, held, guard)
pub struct Heard { pub live: bool, pub fields: serde_json::Map<String, Value> }
impl Heard {
    pub fn live() -> Heard { Heard { live: true, fields: Default::default() } }
    pub fn held(why: &str) -> Heard { let mut f = serde_json::Map::new(); f.insert("held".into(), json!(why)); Heard { live: false, fields: f } }
}

/// M.Link.id: a message id that names the thread it came from
pub fn link_id(from: &str, msg: &str) -> String { if from.is_empty() { msg.to_string() } else { format!("t:{from}:{msg}") } }

impl Bots {
    /// Plan `before` (a new room), the post, and who hears it without committing yet so callers can drop `bots.world` before IO.
    /// The caller holds the tx lock from here until the commit: a bot hears its posts in the order they were planned, which is then the log's.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn post_plan(&self, w: &World, now: u64, from: &str, fname: &str, me: &str, room: &RoomRef, text: &str, hop: u64, mid: &str, before: Vec<Value>, heard: Heard) -> (Vec<Value>, Pending) {
        let seq = self.hub.store.len() as u64;
        let mail = w.setting("mail.on", "off") == "on";
        let mut posted = json!({"$":"RoomPosted","id":mid,"room":room.id,"from":fname,"text":text,"hop":hop,"at":now});
        for (k, v) in &heard.fields { posted[k.as_str()] = v.clone() }
        let delivery = self.delivery(&room.id, text, &posted["attachments"]);
        let n = note(fname, &room.id, &room.name, &delivery);
        let mut wakes = vec![];
        // the member threads: every one but the sender, batched; the person's post and a mention are urgent
        let mentioned: Vec<String> = heard.fields.get("mentions").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        let (mut threads, mut urgent) = (vec![], vec![]);
        if heard.live { for m in &room.members { let Some(th) = m.strip_prefix(THREAD) else { continue }; if th == from { continue }
            threads.push(th.to_string()); if from.is_empty() || mentioned.iter().any(|x| x == m) { urgent.push(th.to_string()) } } }
        if !mail && heard.live {
            for (i, m) in room.members.iter().enumerate() {
                if m == me || m.contains('@') { continue } // never its sender; members elsewhere hear it through the net lane
                let Some(b) = w.bot(m).filter(|b| !b.deleted) else { continue };
                if w.triage_owner(&b.id) { continue }
                wakes.push(Wake { bot: b.id.clone(), thread: b.thread.clone(), msg: link_id(from, &format!("m{now}-{seq}.{i}")), text: n.clone(), turn: self.waking.turn(&b.thread) });
            }
        }
        // whom it wakes, with the id of each one's message: a hub that ends before all are woken finds the rest at its next start (`missed.rs`)
        if !wakes.is_empty() { posted["wakes"] = wakes.iter().map(|w| json!([w.bot, w.msg])).collect() }
        let mut ev = before; ev.push(posted);
        // B.Mail.room: with the mailroom on, or the uberbot in the room, the post is also filed once as the room's mail
        let sender = w.mail_sender(from); let ub = w.uber_bot();
        let mut parts = room_parts(&room.members); if !parts.contains(&sender) { parts.insert(0, sender.clone()) }
        let filing = if mail || (!ub.is_empty() && parts.contains(&format!("bot:{ub}"))) { Some((parts, room.name.clone())) } else { None };
        (ev, Pending { wakes, filing, now, sender, room: room.id.clone(), mid: mid.into(), text: delivery, from: from.into(), threads, urgent })
    }
    /// A post's text as its members hear it: with the pictures it carries
    pub(super) fn delivery(&self, room: &str, text: &str, pictures: &Value) -> String {
        let mut d = text.to_owned(); crate::files::room_images::append(&mut d, &self.hub.cfg.home, room, pictures); d
    }
    /// Log `before` (a new room), the post, and decide who hears it. The world lock stays held by the caller until this returns.
    /// `from` is the sender's thread ("" for the person), `fname` its name as the room shows it, `me` its bot id.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn post_decide(&self, w: &World, now: u64, from: &str, fname: &str, me: &str, room: &RoomRef, text: &str, hop: u64, mid: &str, before: Vec<Value>, heard: Heard) -> Result<Pending, String> {
        let (ev, pending) = self.post_plan(w, now, from, fname, me, room, text, hop, mid, before, heard);
        self.hub.commit_many(&ev).await.map_err(|e| format!("{e:#}"))?;
        Ok(pending)
    }
    /// The rest of a post, with the lock let go: the members are woken (`Bots::wake`), then the room mail is filed.
    pub(super) async fn post_finish(&self, p: Pending, hop: u64) {
        if !p.threads.is_empty() { self.give_later(&p.room, &p.threads, &p.urgent, p.now).await }
        self.wake(p.wakes, &p.from, hop, p.now).await;
        if let Some((parts, name)) = p.filing {
            let tx = self.tx_lock().await;
            if let Err(e) = self.file_room_mail_tx(&tx, p.now, &p.sender, &p.room, &p.text, &p.mid, parts, &name).await { eprintln!("bots: could not file a mail: {e}") }
        }
    }
}
