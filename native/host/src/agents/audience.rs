//! Whose a bot's replies are (#3950), written down when the input comes, by the one who knows whether it joins a turn.
//!
//! A bot answers the person in its chat, and answers the hub, its workers and other bots in turns of its own, whose words no client shows
//! (`present::thread::backend_replies`). The rows alone do not tell a worker's report that joined the person's turn from one that began a turn: after the bot had said
//! "checking", both are an input behind a reply. So an input nobody typed says whose the replies after it are (`personTurn`), and so does the act of a turn that begins with
//! what waited. The person's own message needs nothing: what follows it is theirs.
use super::*;
use crate::present::thread as pt;
use lines::s;

/// The hub's own word that a cut turn goes on: it begins no turn of its own, whatever state the thread was left in.
fn goes_on(text: &str) -> bool {
    use crate::settings::driver as d;
    text.starts_with(world::CARRY_TEXT) || [ACCOUNT_RETRY_TEXT, halt::RESUME_TEXT, d::RESUME_TEXT, d::RETRY_TEXT, d::EARLY_TEXT, d::SIGNIN_TEXT].iter().any(|t| text.starts_with(t))
}

/// Whose a turn is that begins with what waited. The person's, when their answer to a card is in it; else the bot's own: a report, another bot, a room, the mailroom.
/// None when it holds only the hub's word that a card was lost in a restart: that goes on with what the card was for.
pub(super) fn rides_for(ride: &str) -> Option<bool> {
    let ids: Vec<String> = codex::ride_read(ride).into_iter().map(|x| x.0).collect();
    if ids.iter().any(|i| ["answer-", "secret-", "prompt-"].iter().any(|p| i.starts_with(p))) { return Some(true) }
    ids.iter().any(|i| !i.starts_with(LOST) || i.starts_with("lost:mailcoord-")).then_some(false)
}

/// The act of `ev` that says whose the turn is
pub(super) fn mark_of(ev: &[Value]) -> Option<Value> { ev.iter().find(|e| e["$"] == "ActivityLogged" && e["personTurn"].is_boolean()).cloned() }

impl Actor {
    async fn is_bot(&mut self) -> bool { !self.ag.world().await.bot(&self.th).is_empty() }
    /// The turn being written is the person's, as the log says it.
    async fn persons(&mut self) -> bool { !crate::data::bot_turn_before(&self.ag.hub, &self.th, usize::MAX).await.backend }
    /// `posted`, about to be logged, says whose the replies after it are. `joins`: a turn runs, and this changes nothing about whose it is.
    pub(super) async fn audience(&mut self, posted: &mut Value, joins: bool) {
        let (id, role, text) = (s(posted, "msg"), s(posted, "role"), s(posted, "text"));
        if !pt::input_backend(id, role, text) || !self.is_bot().await { return }
        let person = (joins || goes_on(text)) && self.persons().await;
        posted["personTurn"] = json!(person);
    }
    /// What waited goes to Claude as the one line `msg`: whose that is, for when Claude begins it as a command of its own.
    pub(super) fn rides_as(&mut self, msg: &str, ride: &str) {
        if self.arrive.rode.len() >= RECENT { self.arrive.rode.clear() }
        if let Some(p) = rides_for(ride) { self.arrive.rode.insert(msg.into(), p); }
    }
    /// What the steer's row in the thread says of a message: nothing of one that the bot's chat leaves out.
    pub(super) async fn steer_row(&mut self, msg: &str, role: &str, text: &str) -> String { if pt::hidden(true, msg, role, text) && self.is_bot().await { String::new() } else { text.into() } }
    /// The commit that began a turn failed and the turn runs all the same: whose it is goes ahead of all that is written next.
    pub(super) fn owe_mark(&mut self, mark: Option<Value>) { if let Some(m) = mark { self.output_owed.rows.push(m); self.drain = Some(self.ag.draining.clone()); } }
    /// The word that what follows is private is not stored yet (the disk is full): nothing of it is streamed until it is.
    pub(super) fn hushed(&self) -> bool { self.output_owed.rows.iter().any(|e| e["personTurn"] == false) }
    /// A turn begins with `ride`: whose it is stands on the act that says so.
    pub(super) async fn ride_audience(&mut self, ride: &str, ev: &mut [Value]) {
        let Some(person) = rides_for(ride) else { return }; if !self.is_bot().await { return }
        if let Some(act) = ev.iter_mut().find(|e| e["$"] == "ActivityLogged" && e["kind"] == "ride") { act["personTurn"] = json!(person); }
    }
    /// Claude takes a message into the running turn, or, when that was at its last words, begins it as a command of its own after them. The hub's turn runs on through both;
    /// only the command's start tells them apart. After a Stop, one that Claude had already taken can start a turn by itself. Before the ledger sees the line: the act that says whose what follows is, when that changes.
    pub(super) async fn own_command(&mut self, v: &Value, at: u64) -> Option<Value> {
        let u = s(v, "command_uuid");
        if v["type"] != "command_lifecycle" || v["state"] != "started" || !(if self.cx.running { self.cmds.state(u) == 1 && !self.cmds.started() && !self.cmds.wake } else { self.cmds.has(u) }) || !self.is_bot().await { return None }
        let (_, msg, text) = self.sent.iter().find(|x| x.0 == u)?.clone();
        if goes_on(&text) { return None }
        // (the mail that went with a message waits under that message's command, and is not it)
        let auto = self.arrive.held.iter().chain(&self.arrive.first).any(|x| x.0 == u && x.1 == msg) || self.arrive.withdrawn.iter().any(|x| x.0 == u && x.1 == msg);
        let person = self.arrive.rode.get(&msg).copied().unwrap_or(!auto && !pt::input_backend(&msg, "user", &text));
        if person == self.persons().await { return None }
        Some(json!({"$":"ActivityLogged","thread":self.th,"act":format!("ride:{msg}"),"tone":"info","kind":"ride","summary":"Delivered with a new turn: 1 waiting message(s)","personTurn":person,"at":at}))
    }
}
