//! The finished paragraphs of a reply still being written (../paras.rs), for a thread subscription that asks (`paras: 1`; feature "paras",
//! docs/PHONE-DATA.md, Paragraphs of a reply being written). One that does not ask gets no word of them.
//!
//! What a client holds is followed here row by row. A push adds to a row (`append`), and the push that brings a reply's message says which rows
//! still show (`paras`), so the client changes both in one step. A row leaves with the log line that took it (`Paras::left`), whatever the
//! hub has read since: a socket that is behind keeps the row until its message is in the same push.
use super::*;
use tokio::time::Instant;

/// One push per thread in this long. The first paragraph after a pause goes at once.
pub(super) const PACE: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct Live {
    /// the subscriptions that asked: the thread, and the rows (id, text) its client holds, oldest first
    held: HashMap<u64, (String, Vec<(String, String)>)>,
    /// the threads with something to send, and when
    due: HashMap<String, Instant>,
    last: HashMap<String, Instant>,
    /// the log lines this socket has read
    pub seen: usize,
}
impl Live {
    pub fn any(&self) -> bool { !self.held.is_empty() }
    pub fn drop_sub(&mut self, sub: u64) {
        self.held.remove(&sub);
        let held = &self.held; let asked = |th: &String| held.values().any(|(t, _)| t == th);
        self.due.retain(|t, _| asked(t)); self.last.retain(|t, _| asked(t));
    }
    /// `th` has more to show, or less. None: which one is not known (the notices came faster than they were read).
    pub fn grew(&mut self, th: Option<&str>) {
        let now = Instant::now();
        for (t, _) in self.held.values().filter(|(t, _)| th.map_or(true, |x| x == t)) {
            let at = self.last.get(t).map_or(now, |l| (*l + PACE).max(now));
            self.due.entry(t.clone()).or_insert(at);
        }
    }
    /// Until a thread's next push is due; for ever when none is.
    pub async fn wait(&self) {
        match self.due.values().min() { Some(at) => tokio::time::sleep_until(*at).await, None => std::future::pending().await }
    }
    fn trim(hub: &Hub, rows: &mut Vec<(String, String)>, upto: usize) -> bool {
        let n = rows.len(); if n > 0 { hub.paras.left(rows, upto as u64); } rows.len() < n
    }
    /// For the push of an assistant message, log line `seq`: the rows that still show beside it. None: this subscription did not ask.
    pub fn beside(&mut self, hub: &Hub, sub: u64, seq: usize) -> Option<Value> {
        let (_, rows) = self.held.get_mut(&sub)?; Self::trim(hub, rows, seq); Some(ids(rows))
    }
    /// After a batch of log lines: the rows that went without a message (the turn ended, the text was thrown away).
    pub fn gone(&mut self, hub: &Hub, upto: usize) -> Vec<Value> {
        self.held.iter_mut().filter_map(|(sub, (th, rows))| Self::trim(hub, rows, upto).then(|| d(*sub, "paras", json!({"thread":th,"ids":ids(rows)})))).collect()
    }
    /// The pushes of the threads that are due: one for each subscription. A second row that changed waits for the next.
    pub async fn pushes(&mut self, hub: &Hub) -> Vec<Value> {
        let now = Instant::now(); let mut out = vec![];
        let due: Vec<String> = self.due.iter().filter(|(_, at)| **at <= now).map(|(t, _)| t.clone()).collect();
        for th in due {
            self.due.remove(&th); let (mut sent, mut more) = (false, false);
            let shown = shown(hub, &th).await;
            for (sub, (_, rows)) in self.held.iter_mut().filter(|(_, (t, _))| *t == th) {
                let gone = Self::trim(hub, rows, self.seen);
                let moved: Vec<_> = shown.iter().filter(|(id, text)| !rows.iter().any(|(x, had)| x == id && had == text)).collect();
                let mut body = json!({"thread":th});
                if let Some((id, text)) = moved.first() {
                    body["id"] = json!(id);
                    match rows.iter_mut().find(|(x, _)| x == id) {
                        Some((_, had)) => {
                            match text.strip_prefix(had.as_str()) { Some(new) => body["append"] = json!(new), None => body["text"] = json!(text) } // (masking changed what was sent)
                            *had = text.clone();
                        }
                        None => { body["text"] = json!(text); rows.push((id.clone(), text.clone())); }
                    }
                    more |= moved.len() > 1;
                } else if !gone { continue }
                if gone { body["ids"] = ids(rows); }
                out.push(d(*sub, "paras", body)); sent = true;
            }
            if sent { self.last.insert(th.clone(), now); }
            if more { self.due.insert(th, now + PACE); }
        }
        out
    }
}
pub(super) fn wire(rows: &[(String, String)]) -> Value { rows.iter().map(|(id, text)| json!({"id":id,"text":text})).collect() }
fn ids(rows: &[(String, String)]) -> Value { rows.iter().map(|(id, _)| json!(id)).collect() }

/// What `th` shows now, as its message will read. Nothing of a turn a bot has with itself: its reply is `agentOnly`.
async fn shown(hub: &Hub, th: &str) -> Vec<(String, String)> { shown_in(hub, th, bot_chat(th)).await }
pub(super) async fn shown_in(hub: &Hub, th: &str, bot: bool) -> Vec<(String, String)> { said_in(hub, th, bot, hub.paras.shown(th)).await }
/// `rows` of `Paras::shown`, as they may leave the hub. Not to be called with the model locked.
pub(super) async fn said_in(hub: &Hub, th: &str, bot: bool, mut rows: Vec<(String, String)>) -> Vec<(String, String)> {
    if rows.is_empty() || (bot && bot_turn_before(hub, th, usize::MAX).await.backend) { return vec![] }
    for (_, text) in &mut rows { *text = crate::settings::order::pay_shown(text); }
    rows
}
pub(super) fn asked(p: &Value) -> bool { p["paras"] == json!(1) }
/// Before a page is read for a subscription that asks: the lines this socket has passed are in the model, so a message is in the page or still to be pushed.
pub(super) async fn caught_up(hub: &Hub, seen: usize) {
    let end = Instant::now() + Duration::from_secs(2);
    while (hub.model().await.lines as usize) < seen && Instant::now() < end { tokio::time::sleep(Duration::from_millis(1)).await }
}
/// `sub` of thread `th` asked: what it is answered, and holds from now on. Read after the page: a row gone meanwhile is a message this socket pushes next.
pub(super) async fn begin(hub: &Hub, live: &mut Live, sub: u64, th: &str) -> Value {
    let rows = shown(hub, th).await;
    let out = wire(&rows);
    live.held.insert(sub, (th.to_string(), rows)); out
}
