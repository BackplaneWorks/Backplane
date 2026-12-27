//! Text typed into a terminal of another machine: every byte once and in order, also when the link breaks in the middle.
//!
//! Asking side (`Typing`): what is typed goes at once while few requests are on the way; what does not fit waits, joined, for the next one. Each
//! request has the name of its run and a number. One without an answer may have arrived or not: it is sent again, for `KEEP`.
//! Owning side (`once`): the numbers of a run are typed one after the other, whatever order they come in; one that comes again is answered, not typed.
//! An owner that does not know the numbers (`peerver::TYPED`) is sent nothing twice: the person is told that text may be missing.
//! When a request fails for good, the text behind it is refused with it: a command with a hole in it would be another command.
use super::{farsync::FarSync, peerver, peerws, rpc};
use crate::hub::Hub;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::{sync::{oneshot, Notify}, time::Instant};

/// Requests of one terminal on the way at once, and their text together (a slow line carries it within `TRY`).
const OUT: usize = 8;
const OUT_TEXT: usize = 128 << 10;
/// The same to an owner without numbers, over the socket and only for short texts: there one can overtake another.
const OUT_OLD: usize = 4;
const SHORT: usize = 1 << 10;
/// The most text in one request: such an owner gets a byte as up to 4 characters (`[27,91,...]`), and a request may have 256 KB.
const JOINED: usize = 60 << 10;
/// The most text that waits for one terminal; more is refused.
const WAIT: usize = 1 << 20;
/// How long a request without an answer is sent again, how long one try is waited for (the poll of a machine this one cannot reach takes 30 s to
/// give up, net/alwayson/tunnel.rs), and the pause before each.
const KEEP: Duration = Duration::from_secs(30);
const TRY: Duration = Duration::from_secs(10);
const AGAIN: Duration = Duration::from_millis(250);
/// A run ends when nothing was typed for this long; its owner knows it for `KNOWN`.
const IDLE: Duration = Duration::from_secs(60);
const KNOWN: Duration = Duration::from_secs(600);
/// How long the owner holds a request whose predecessor is not here yet.
const HOLD: Duration = Duration::from_secs(5);
const LOST: &str = "that machine did not answer: some of what you typed may not have arrived";

/// (client, link, terminal, method)
type Key = (u64, String, String, String);
/// A piece of one text. The text is answered with its last piece: `who` has the id, the length of the whole and where the reply goes.
struct Piece { text: Vec<u8>, first: bool, who: Option<(Value, usize, oneshot::Sender<Value>)> }
/// `out`: the numbers on the way, with their length. `bad`: the reply of a request that failed, until nothing of its run is on the way.
struct Typed { p: Value, run: String, no: u64, numbered: bool, out: BTreeMap<u64, usize>, bad: Option<Value>, wait: VecDeque<Piece>, bytes: usize, used: Instant }
#[derive(Default)]
pub struct Typing(Mutex<HashMap<Key, Typed>>);

/// The bytes a request types into a terminal; None for any other request.
pub fn typed(m: &str, p: &Value) -> Option<Vec<u8>> {
    match m {
        "term.input" => Some(p["b"].as_array()?.iter().take(crate::term::MAX_INPUT).map(|x| x.as_u64().unwrap_or(0) as u8).collect()),
        "machine.term.write" => match p["b"].as_str() { Some(b) => B64.decode(b).ok(), None => Some(p["text"].as_str()?.as_bytes().to_vec()) },
        _ => None,
    }
}
fn refused(why: &str) -> Value { json!({"t":"reply","id":0,"ok":false,"error":why}) }
/// The reply `r` for one of the texts that went together: `n` is its own length.
fn reply(m: &str, r: &Value, (id, n, tx): (Value, usize, oneshot::Sender<Value>)) {
    let mut f = r.clone();
    f["id"] = id;
    if m == "machine.term.write" && f["ok"] == true { f["result"] = json!({"sent": n}) }
    let _ = tx.send(f);
}

impl Typing {
    /// Whether text for this terminal is on the way: what is typed meanwhile goes behind it, also when the machine is away for a moment.
    pub fn under_way(&self, client: u64, link: &str, m: &str, p: &Value) -> bool {
        let key = (client, link.to_string(), p["thread"].as_str().unwrap_or("").to_string(), m.to_string());
        self.0.lock().unwrap().get(&key).is_some_and(|t| !t.out.is_empty() && t.bad.is_none())
    }
    /// The line is gone: what waits or is on the way for this terminal is refused with `why`, not sent again.
    pub fn lose(&self, client: u64, link: &str, thread: &str, why: &str) {
        for ((c, l, t, m), e) in self.0.lock().unwrap().iter_mut() {
            if (*c, l.as_str(), t.as_str()) != (client, link, thread) { continue }
            if !e.out.is_empty() { e.bad = Some(refused(why)) }
            e.bytes = 0;
            for w in e.wait.drain(..).filter_map(|w| w.who) { reply(m, &refused(why), w) }
        }
    }
    /// Type `bytes` after everything typed before. `p`: the parameters as the owner takes them. The reply comes on the receiver.
    pub fn add(self: &Arc<Self>, sync: &Arc<FarSync>, hub: &Arc<Hub>, client: u64, link: &str, id: Value, m: &str, mut p: Value, bytes: Vec<u8>) -> oneshot::Receiver<Value> {
        let (tx, rx) = oneshot::channel();
        if let Some(o) = p.as_object_mut() { for k in ["b", "text", "on"] { o.remove(k); } }
        let key = (client, link.to_string(), p["thread"].as_str().unwrap_or("").to_string(), m.to_string());
        {
            let mut g = self.0.lock().unwrap();
            g.retain(|_, t| !t.out.is_empty() || t.used.elapsed() < IDLE);
            let t = g.entry(key.clone()).or_insert_with(|| Typed { p, run: String::new(), no: 0, numbered: false, out: BTreeMap::new(), bad: None, wait: VecDeque::new(), bytes: 0, used: Instant::now() });
            if t.bytes + bytes.len() > WAIT { reply(m, &refused("too much text is waiting for that machine"), (id, 0, tx)); return rx }
            t.bytes += bytes.len();
            let mut who = Some((id, bytes.len(), tx));
            // (`max(1)`: an empty text is a request too)
            for at in (0..bytes.len().max(1)).step_by(JOINED) {
                let to = bytes.len().min(at + JOINED);
                t.wait.push_back(Piece { text: bytes[at..to].to_vec(), first: at == 0, who: if to == bytes.len() { who.take() } else { None } });
            }
        }
        self.next(sync, hub, &key);
        rx
    }
    /// Send what waits, as far as there is room.
    fn next(self: &Arc<Self>, sync: &Arc<FarSync>, hub: &Arc<Hub>, key: &Key) {
        let (client, l, _, m) = key;
        let numbered = peerver::has_feature(&hub.cfg.home, l, peerver::TYPED);
        let mut g = self.0.lock().unwrap();
        let Some(t) = g.get_mut(key) else { return };
        if let Some(r) = &t.bad {
            t.bytes = 0;
            for w in t.wait.drain(..).filter_map(|w| w.who) { reply(m, r, w) }
        }
        while !t.wait.is_empty() {
            if t.out.is_empty() && (t.run.is_empty() || t.numbered != numbered) { (t.run, t.no, t.numbered) = (hex::encode(super::pairing::urandom(12)), 0, numbered) }
            let (mut some, mut n) = (0, 0);
            for w in &t.wait { if some > 0 && n + w.text.len() > JOINED { break } n += w.text.len(); some += 1 }
            let room = t.out.is_empty() || t.numbered == numbered && if numbered { t.out.len() < OUT && t.out.values().sum::<usize>() + n <= OUT_TEXT } else { t.out.len() < OUT_OLD && n <= SHORT && t.out.values().all(|n| *n <= SHORT) && peerws::connected(&hub.cfg.home, l) };
            if !room { return }
            let pieces: Vec<Piece> = t.wait.drain(..some).collect();
            t.bytes -= n;
            let no = t.no;
            t.no += 1;
            t.out.insert(no, n);
            let text = pieces.iter().flat_map(|w| &w.text).copied().collect::<Vec<u8>>();
            let mut p = t.p.clone();
            p["b"] = if numbered || m != "term.input" { json!(B64.encode(&text)) } else { json!(text) };
            let mut call = json!({"sub": client, "m": m, "p": p});
            if numbered { call["run"] = json!(t.run); call["no"] = json!(no) }
            let body = json!({"id": 0, "m": "viewer.call", "p": call}).to_string();
            tokio::spawn(self.clone().deliver(sync.clone(), hub.clone(), key.clone(), no, numbered, body, pieces));
        }
    }
    async fn deliver(self: Arc<Self>, sync: Arc<FarSync>, hub: Arc<Hub>, key: Key, no: u64, numbered: bool, body: String, pieces: Vec<Piece>) {
        let (_, l, _, m) = &key;
        let began = Instant::now();
        let r = loop {
            // (every number below this one was answered before this try left)
            let floor = self.0.lock().unwrap().get(&key).and_then(|t| t.out.first_key_value().map(|(n, _)| *n)).unwrap_or(no);
            let (code, text) = if numbered {
                let (s, h, l, b) = (sync.clone(), hub.clone(), l.clone(), body.clone());
                // (on a task: a try that is given up still ends in its own way)
                match tokio::time::timeout(TRY, tokio::spawn(async move { rpc::post(&s, &h, &l, &b).await })).await { Ok(Ok(r)) => r, _ => Default::default() }
            } else { rpc::post_once(&sync, &hub, l, &body).await };
            let want = serde_json::from_str::<Value>(&text).ok().filter(|_| code == 200).and_then(|v| v["want"].as_u64());
            if !rpc::unavailable(code) && want.is_none() { break rpc::answered(&sync, m, &Value::Null, l, code, &text) }
            if !numbered || began.elapsed() > KEEP { break refused(LOST) }
            {
                let g = self.0.lock().unwrap();
                let Some(t) = g.get(&key) else { break refused(LOST) };
                if let Some(b) = &t.bad { break b.clone() }
                // (it wants one that it had answered already: it started anew and does not know this run)
                if want.is_some_and(|w| w < floor) { break refused(LOST) }
            }
            tokio::time::sleep(AGAIN).await;
        };
        {
            let mut g = self.0.lock().unwrap();
            let Some(t) = g.get_mut(&key) else { return };
            t.out.remove(&no);
            t.used = Instant::now();
            if r["ok"] != true && t.bad.is_none() { t.bad = Some(r.clone()) }
            // (a text that began in a request before this one has a hole when that one failed)
            let mut before = true;
            for w in pieces {
                before &= !w.first;
                if let Some(who) = w.who { reply(m, t.bad.as_ref().filter(|_| before).unwrap_or(&r), who) }
            }
        }
        self.next(&sync, &hub, &key);
        let mut g = self.0.lock().unwrap();
        if let Some(t) = g.get_mut(&key) { if t.out.is_empty() && t.bad.take().is_some() { t.run.clear() } }
    }
}

/// What the owner knows of a run: the number that is typed next, or the reply that ended it.
#[derive(Default)]
struct Run { st: tokio::sync::Mutex<(u64, Option<Value>)>, bell: Notify }
/// Do `act` for number `no` of `run` when its turn is there, once. A number that came already is answered.
pub async fn once<F: std::future::Future<Output = Value>>(link: &str, run: &str, no: u64, act: F) -> Value {
    static RUNS: LazyLock<Mutex<HashMap<(String, String), (Arc<Run>, Instant)>>> = LazyLock::new(Default::default);
    let end = Instant::now() + HOLD;
    let r = {
        let mut g = RUNS.lock().unwrap();
        g.retain(|_, (_, used)| used.elapsed() < KNOWN);
        let e = g.entry((link.to_string(), run.to_string())).or_insert_with(|| (Default::default(), end));
        e.1 = Instant::now();
        e.0.clone()
    };
    loop {
        let bell = r.bell.notified();
        tokio::pin!(bell);
        bell.as_mut().enable();
        let next = {
            let mut s = r.st.lock().await;
            if let Some(b) = &s.1 { return b.clone() }
            if no < s.0 { return json!({"t":"reply","ok":true,"had":true}) }
            if no == s.0 {
                let a = act.await;
                if a["ok"] == true { s.0 += 1 } else { s.1 = Some(a.clone()) }
                r.bell.notify_waiters();
                return a
            }
            s.0
        };
        if tokio::time::timeout_at(end, bell).await.is_err() { return json!({"t":"reply","ok":false,"want":next,"error":"text before it is missing"}) }
    }
}
