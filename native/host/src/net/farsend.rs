//! A person's messages to a thread on another machine that have not reached it yet.
//!
//! A message sent to a local thread goes into the running turn at once (agents: steer). One to a thread elsewhere has to cross a link first. The
//! router takes it here (`hold`), answers the sender at once, and a worker posts each held message to its machine, oldest first per thread. While a
//! message is on its way for longer than `SHOW_AFTER_MS`, or its machine is away, it shows in the thread's queue strip (`rows`) with Edit and Remove;
//! the worker keeps trying an away machine (`backoff_ms`) and the row goes when the owner takes it. A message the owner refuses stays as a row that
//! says why, until the person edits or removes it. Kept in `<home>/far-sends.json`, so a restart of this hub loses none of them.
//! The decisions (`rows`, `outcome`, `due`) are pure and tested; `Outbox` only keeps them.
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// A message on its way shows in the strip once it has waited this long (a quick link shows nothing).
pub const SHOW_AFTER_MS: u64 = 1000;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Held {
    /// the message id (the sender's `msg`, the owner logs it as is)
    pub msg: String,
    /// the thread as this hub names it (`<link>~<id>`)
    pub thread: String,
    pub link: String,
    /// the request's params, ids made the owner's own
    pub p: Value,
    /// when it was held, the next try (ms)
    pub since: u64, pub next: u64,
    pub tries: u32,
    /// "" (not tried yet, or on its way), "away" (the machine could not be reached), "refused" (the owner said no: `why`)
    pub state: String, pub why: String,
    /// Structured refusal code from the refusing hub (e.g. `delivery.failed.not_allowed`), empty for older peers.
    #[serde(default)] pub fail_code: String,
    /// what is posted: `turn.start` (a person's message, `p` its params) or `mcp.call` (an agent's thread_send or thread_launch, or a launch report, `p` {tool, from, args})
    #[serde(default = "turn_start")] pub m: String,
}
fn turn_start() -> String { "turn.start".into() }
impl Held {
    pub fn text(&self) -> &str { self.p["text"].as_str().or_else(|| self.p["args"]["text"].as_str()).or_else(|| self.p["args"]["prompt"].as_str()).unwrap_or("") }
    /// the request body the owner's /far/rpc takes
    pub fn body(&self) -> Value { json!({"id": 0, "m": self.m, "p": self.p}) }
}

/// The wait before trying an away machine again: 1 s, doubling, 5 s at most, so a message goes within seconds of its machine coming back.
pub fn backoff_ms(tries: u32) -> u64 { (1000u64 << tries.saturating_sub(1).min(5)).min(5_000) }

/// What an answer from the owner does to the held message: None (taken: it goes), or the message as it stays.
pub fn outcome(h: &Held, code: u16, body: &str, now: u64) -> Option<Held> {
    let mut h = h.clone();
    let reply: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if code == 200 && reply["ok"] == true { return None }
    h.tries += 1;
    // could not be reached, or busy for now: tried again later. Anything else is the owner's answer, and trying again would get the same one.
    if code == 0 || code == 408 || code == 429 || code >= 500 {
        h.state = "away".into(); h.why = String::new(); h.fail_code = String::new(); h.next = now + backoff_ms(h.tries);
    } else {
        h.state = "refused".into();
        h.fail_code = reply["code"]
            .as_str()
            .or_else(|| reply["body"]["code"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if code == 413 {
                    crate::present::fleet::delivery::DeliveryFailCode::TooLarge.as_str().to_string()
                } else {
                    String::new()
                }
            });
        h.why = if code == 200 || reply.is_object() {
            reply["error"]
                .as_str()
                .or_else(|| reply["body"]["error"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if code == 200 {
                        reply["error"].to_string()
                    } else {
                        body.chars().take(120).collect()
                    }
                })
        } else {
            body.chars().take(120).collect()
        };
        if code == 401 && body.trim() == "bad or stale signature" {
            h.why = "The signature was wrong or too old. Check the clocks on both computers before sending again.".into();
        }
        h.next = u64::MAX;
    }
    Some(h)
}

fn refused_launch(before: &Held, after: &Held) -> Option<(String, Value)> {
    if before.state == "refused" || after.state != "refused" || after.m != "mcp.call" || after.p["tool"] != "thread_launch" {
        return None
    }
    let text = format!("[Backplane] Queued launch {} on {} was refused. {}", after.msg, after.link, after.why);
    Some((after.link.clone(), json!({"to":after.thread, "thread":super::far::id(&after.link, &after.msg),
        "text":text,"providerUnavailable":after.fail_code == "provider_unavailable"})))
}

fn started_launch(h: &Held, body: &str) -> Option<(String, Value)> {
    if h.m != "mcp.call" || h.p["tool"] != "thread_launch" { return None }
    let r: Value = serde_json::from_str(body).ok()?; let r = &r["body"];
    let thread = r["threadId"].as_str().filter(|t| !t.is_empty())?;
    Some((h.link.clone(), json!({"launch":h.msg,"thread":thread,"title":r["title"]})))
}

/// The messages to post now: per thread, its oldest one that is not refused, when its time has come and it is not on its way already.
pub fn due(items: &[Held], now: u64, busy: &[String]) -> Vec<Held> {
    let mut seen: Vec<&str> = vec![];
    let mut out = vec![];
    for h in items {
        if h.state == "refused" || seen.contains(&h.thread.as_str()) { continue }
        seen.push(&h.thread);
        // A retry cannot be farther away than the largest backoff, even on disk.
        if (h.next <= now || h.next - now > backoff_ms(u32::MAX)) && !busy.contains(&h.msg) { out.push(h.clone()) }
    }
    out
}

/// Classify a refusal into a closed `DeliveryFailCode`.
/// Prefers the structured `fail_code` sent by the refusing hub; word-matching is kept ONLY
/// as a narrow fallback for older peers (`too large` / `removed`) and defaults to generic
/// `Rejected` (never guesses `NotAllowed` from English prose).
pub fn classify_refusal(fail_code: &str, why: &str) -> crate::present::fleet::delivery::DeliveryFailCode {
    use crate::present::fleet::delivery::DeliveryFailCode;
    if let Some(code) = DeliveryFailCode::from_wire(fail_code) {
        return code;
    }
    let w = why.to_ascii_lowercase();
    if w.contains("too large") || w.contains("size limit") {
        DeliveryFailCode::TooLarge
    } else if w.contains("unknown bot") || w.contains("no such bot") {
        DeliveryFailCode::BotRemoved
    } else {
        DeliveryFailCode::Rejected
    }
}

/// Project a held outgoing message into a keyed `DeliveryView` (same `[{k, v, as?}]` contract as
/// `present::fleet::delivery`).
pub fn delivery_for_held(h: &Held, home_name: &str) -> crate::present::fleet::delivery::DeliveryView {
    use crate::present::fleet::delivery::{delivery_of, DeliveryFacts, DeliveryStage};
    let stage = match h.state.as_str() {
        "away" => DeliveryStage::HomeAsleep {
            home_name: home_name.to_string(),
        },
        "refused" => DeliveryStage::FailedToSend {
            reason: classify_refusal(&h.fail_code, &h.why),
        },
        _ => DeliveryStage::QueuedOnDevice {
            device: "computer".to_string(),
        },
    };
    let bot_name = h.p["bot"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(home_name)
        .to_string();
    delivery_of(&DeliveryFacts {
        message_id: h.msg.clone(),
        bot_name,
        stage,
    })
}

/// The thread's queue-strip rows for what has not reached its machine (the shape of session/composer.rs `queue_json`): oldest first, a message on its way
/// only once it has waited `SHOW_AFTER_MS`. Tags: Sending (on its way), Unsent (its machine is away; it goes when it is back), Refused (with why).
/// Buttons: Edit (`o-edit`, `<msg>\u{1f}<text>`: out of here and back into the draft) and Remove (`o-remove`, `<msg>`).
/// Each row also carries a keyed `delivery` (`DeliveryView`) for localized client rendering.
#[cfg(test)]
pub fn rows(items: &[Held], thread: &str, now: u64) -> Vec<Value> {
    rows_with_names(items, thread, now, &|link| link.to_string())
}

/// Like `rows`, resolving each held message's `link` to its friendly machine name for `delivery`.
pub fn rows_with_names(items: &[Held], thread: &str, now: u64, name_of: &dyn Fn(&str) -> String) -> Vec<Value> {
    let first_line = |t: &str| t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect::<String>();
    let b = |label: &str, action: &str, value: String| json!({"label": label, "action": action, "value": value});
    visible(items, now).into_iter().filter(|h| h.thread == thread).map(|h| {
        let (tag, text) = match h.state.as_str() {
            "away" => ("Unsent", first_line(h.text())),
            "refused" => ("Refused", format!("{} ({})", first_line(h.text()), h.why)),
            _ => ("Sending", first_line(h.text())),
        };
        let home_name = name_of(&h.link);
        let delivery = delivery_for_held(h, &home_name);
        json!({
            "msg": h.msg,
            "tag": tag,
            "text": text,
            "delivery": delivery,
            "buttons": [
                b("Edit", "o-edit", format!("{}\u{1f}{}", h.msg, h.text())),
                b("Remove", "o-remove", h.msg.clone()),
            ]
        })
    }).collect()
}

/// What the strip shows: a message that has waited `SHOW_AFTER_MS` or could not go, and every later one of its thread (they wait behind it).
fn visible(items: &[Held], now: u64) -> Vec<&Held> {
    let mut behind: Vec<&str> = vec![];
    items.iter().filter(|h| {
        let show = behind.contains(&h.thread.as_str()) || h.state != "" || now.saturating_sub(h.since) >= SHOW_AFTER_MS;
        if show { behind.push(&h.thread) } show
    }).collect()
}

/// The held messages, kept on disk.
pub struct Outbox { path: Option<PathBuf>, items: Mutex<Kept>, returned: Mutex<Vec<Returned>>, pub kick: tokio::sync::Notify }
/// A person's message whose machine was removed before it went: its thread is gone from here, so the Machines page keeps the text until the person has
/// seen it. In `<home>/far-returned.json`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Returned { pub msg: String, /** the machine */ pub name: String, /** the thread */ pub title: String, pub text: String }
/// Whether the person wrote this one (not an agent's send, a report or a thread on its move).
fn persons(h: &Held) -> bool { matches!(h.m.as_str(), "turn.start" | "home.deliver" | "bots.post") && !h.text().trim().is_empty() }
/// The messages, and under the same lock which of them are on their way to their machine now, and which of those the person asked to take out meanwhile.
#[derive(Default)] struct Kept { v: Vec<Held>, busy: Vec<String>, wanted: Vec<String>, grace: Vec<(String, std::time::Instant)> }
/// How long a message the person wanted out while it was on its way stays here before it is tried again, so that asking again finds it.
const WANTED_MS: u64 = 15_000;
pub const ON_ITS_WAY: &str = "It is on its way to its machine. Try again in a moment.";
/// A message on its way to its machine: nobody takes it out until this is dropped (also when the sending task ends early).
pub struct Trip { out: Arc<Outbox>, pub item: Held }
impl Drop for Trip {
    fn drop(&mut self) {
        { let mut g = self.out.items.lock().unwrap_or_else(|e| e.into_inner()); let k = &mut *g; let msg = &self.item.msg;
          k.busy.retain(|m| m != msg);
          if k.wanted.contains(msg) { k.wanted.retain(|m| m != msg); if k.v.iter().any(|h| h.msg == *msg) { k.grace.push((msg.clone(), std::time::Instant::now())); } } }
        self.out.kick.notify_one();
    }
}
impl Outbox {
    pub fn open(path: Option<PathBuf>) -> Arc<Outbox> {
        let items = path.as_ref().and_then(|p| crate::kept::or_aside(p, |b| serde_json::from_slice::<Vec<Held>>(b).ok())).unwrap_or_default();
        let returned = path.as_ref().and_then(|p| crate::kept::or_aside(&returned_file(p), |b| serde_json::from_slice::<Vec<Returned>>(b).ok())).unwrap_or_default();
        Arc::new(Outbox { path, items: Mutex::new(Kept { v: items, ..Default::default() }), returned: Mutex::new(returned), kick: tokio::sync::Notify::new() })
    }
    fn save(&self, items: &[Held]) -> Result<(), &'static str> { self.path.as_ref().map_or(Ok(()), |p| write(p, items)) }
    /// Everything that waits for `link`, which is no longer linked: out of the queue, the person's own texts kept in `returned` first. What is on its way
    /// this moment stays for the next call. Nothing changes when it cannot be saved.
    pub fn give_back(&self, link: &str, name: &str, title: &dyn Fn(&str) -> String) -> Result<Vec<Held>, &'static str> {
        let mut g = self.items.lock().unwrap(); let k = &mut *g;
        let out = |h: &Held| h.link == link && !k.busy.contains(&h.msg);
        let (gone, stay): (Vec<Held>, Vec<Held>) = k.v.iter().cloned().partition(out);
        if gone.is_empty() { return Ok(gone) }
        let mut r = self.returned.lock().unwrap(); let mut all = r.clone();
        for h in gone.iter().filter(|h| persons(h)) { if !all.iter().any(|x| x.msg == h.msg) { all.push(Returned { msg: h.msg.clone(), name: name.into(), title: title(&h.thread), text: h.text().into() }) } }
        if all.len() != r.len() { if let Some(p) = &self.path { write(&returned_file(p), &all)? } *r = all }
        self.save(&stay)?;
        k.v = stay;
        super::bump_enrich_state(); Ok(gone)
    }
    pub fn returned(&self) -> Vec<Returned> { self.returned.lock().unwrap().clone() }
    /// The person has seen it.
    pub fn seen_returned(&self, msg: &str) -> Result<(), &'static str> {
        let mut r = self.returned.lock().unwrap(); let left: Vec<Returned> = r.iter().filter(|x| x.msg != msg).cloned().collect();
        if let Some(p) = &self.path { write(&returned_file(p), &left)? }
        *r = left; Ok(())
    }
    /// How many of the person's messages wait for `link`.
    pub fn waiting(&self, link: &str) -> usize { self.items.lock().unwrap().v.iter().filter(|h| h.link == link && persons(h)).count() }
    fn links(&self) -> Vec<String> { let mut v: Vec<String> = self.items.lock().unwrap().v.iter().map(|h| h.link.clone()).collect(); v.sort(); v.dedup(); v }
    /// Hold a message for `thread` (an id elsewhere) behind `link`; `p` the params as the owner takes them. A message held already (the same id) is held once.
    pub fn hold(&self, thread: &str, link: &str, p: Value, now: u64) -> Result<(), &'static str> { let msg = p["msg"].as_str().unwrap_or("").to_string(); self.hold_m(thread, link, "turn.start", &msg, p, now) }
    /// Hold any request for `link` under the id `msg` (an agent's thread_send, a launch report: `mcp.call`).
    pub fn hold_m(&self, thread: &str, link: &str, m: &str, msg: &str, p: Value, now: u64) -> Result<(), &'static str> {
        {
            let mut g = self.items.lock().unwrap();
            if !g.v.iter().any(|h| h.msg == msg) {
                g.v.push(Held { msg: msg.into(), thread: thread.into(), link: link.into(), p, since: now, next: now, tries: 0, state: String::new(), why: String::new(), fail_code: String::new(), m: m.into() });
                if let Err(e) = self.save(&g.v) { g.v.pop(); return Err(e) }
                super::bump_enrich_state();
            }
        }
        self.kick.notify_one();
        Ok(())
    }
    /// Take a held message out (Edit, Remove): its text, or why not (it was delivered meanwhile, or is being delivered: its machine may have it already).
    pub fn remove(&self, thread: &str, msg: &str) -> Result<String, &'static str> {
        let mut g = self.items.lock().unwrap(); let k = &mut *g;
        let Some(i) = k.v.iter().position(|h| h.thread == thread && h.msg == msg) else { return Err("it reached its machine already") };
        if k.busy.iter().any(|m| m == msg) { if !k.wanted.iter().any(|m| m == msg) { k.wanted.push(msg.into()) } return Err(ON_ITS_WAY) }
        let h = k.v.remove(i);
        if let Err(e) = self.save(&k.v) { k.v.insert(i, h); return Err(e) }
        super::bump_enrich_state(); Ok(h.text().to_string())
    }
    /// Nobody wants it any more, whether or not it is on its way now (a move that was cancelled: net/threadmove.rs).
    pub fn forget(&self, msg: &str) {
        let mut g = self.items.lock().unwrap(); let n = g.v.len(); g.v.retain(|h| h.msg != msg);
        if g.v.len() != n { if let Err(e) = self.save(&g.v) { eprintln!("outbox: {e}") } super::bump_enrich_state(); }
    }
    /// The messages to post now (`due`), each on its way from here until its `Trip` is dropped.
    pub fn take_due(self: &Arc<Self>, now: u64) -> Vec<Trip> {
        let mut g = self.items.lock().unwrap(); let k = &mut *g;
        // A request to remove an in-flight message has a separate, local grace period.
        k.grace.retain(|(_, at)| at.elapsed().as_millis() < WANTED_MS as u128);
        let mut items = due(&k.v, now, &k.busy);
        items.retain(|h| !k.grace.iter().any(|(msg, _)| msg == &h.msg));
        k.busy.extend(items.iter().map(|h| h.msg.clone())); drop(g);
        items.into_iter().map(|item| Trip { out: self.clone(), item }).collect()
    }
    /// The owner's answer to a post of `msg`.
    pub fn answered(&self, msg: &str, code: u16, body: &str, now: u64) {
        let mut delivered: Option<Held> = None;
        let mut refused = None;
        {
            let mut g = self.items.lock().unwrap(); let v = &mut g.v;
            let Some(i) = v.iter().position(|h| h.msg == msg) else { return };
            match outcome(&v[i], code, body, now) {
                None => { delivered = Some(v.remove(i)); }
                Some(h) => {
                    refused = refused_launch(&v[i], &h);
                    v[i] = h;
                }
            }
            if let Err(e) = self.save(v) { eprintln!("outbox: {e}") }
            super::bump_enrich_state();
        }
        // The original MCP call returned "queued". A terminal refusal has no remote
        // child to report it, so deliver the owner's answer through our launch inbox.
        if let Some((link, args)) = refused {
            if let Some(mcp) = HUB.get().and_then(|m| m.lock().ok()?.upgrade()).and_then(|h| h.far_mcp()) {
                tokio::spawn(async move { let _ = mcp.serve(&link, "", "launch_report", &args).await; });
            }
        }
        // a launch that waited here has its thread now: a loop that was opened on the launch goes on with it (bots/mail/loops.rs)
        if let Some((link, args)) = delivered.as_ref().and_then(|h| started_launch(h, body)) {
            if let Some(mcp) = HUB.get().and_then(|m| m.lock().ok()?.upgrade()).and_then(|h| h.far_mcp()) {
                tokio::spawn(async move { let _ = mcp.serve(&link, "", "launch_started", &args).await; });
            }
        }
        if let Some(h) = delivered {
            if h.m == "home.thread_adopt" {
                if let Some(hub) = HUB.get().and_then(|m| m.lock().ok()?.upgrade()) {
                    let body = body.to_string();
                    tokio::spawn(async move {
                        super::threadmove::finalize_from_outbox(hub, h.thread, h.link, h.msg, h.p, body).await;
                    });
                }
            }
        }
    }
    pub fn items(&self) -> Vec<Held> { self.items.lock().unwrap().v.clone() }
    #[cfg(test)]
    pub fn rows(&self, thread: &str, now: u64) -> Vec<Value> { rows(&self.items.lock().unwrap().v, thread, now) }
    /// The threads that have a row now (what the strip shows changes when this does).
    pub fn shown(&self, now: u64) -> Vec<(String, String, String)> {
        visible(&self.items.lock().unwrap().v, now).into_iter().map(|h| (h.thread.clone(), h.msg.clone(), h.state.clone())).collect()
    }
}

fn returned_file(sends: &std::path::Path) -> PathBuf { sends.with_file_name("far-returned.json") }
fn write<T: serde::Serialize>(p: &std::path::Path, v: &[T]) -> Result<(), &'static str> {
    const ERROR: &str = "Could not save the outgoing queue. Check disk space and try again.";
    let bytes = serde_json::to_vec(v).map_err(|_| ERROR)?;
    crate::ckpt::write_atomic(p, &[&bytes]).map_err(|_| ERROR)
}
/// `link` was removed: what waited for it goes nowhere any more. The person's texts are listed on the Machines page, and a thread here that sent
/// something or was to move there is told so.
pub async fn unlinked(hub: &Arc<crate::hub::Hub>, out: &Arc<Outbox>, link: &str, name: &str) {
    // (read now: the machine's threads leave this hub with it)
    let titles: Titles = out.items().into_iter().filter(|h| h.link == link).map(|h| { let t = hub.mirrors().title(link, &h.thread); (h.thread, t) }).collect();
    super::threadmove::unlinked(hub, out, link, name).await;
    if take_back(hub, out, link, name, &titles).await { return }
    // one is being sent this moment: it is over within seconds, and comes back then
    let (hub, out, link, name) = (hub.clone(), out.clone(), link.to_string(), name.to_string());
    tokio::spawn(async move { for _ in 0..120 { tokio::time::sleep(std::time::Duration::from_secs(1)).await; if take_back(&hub, &out, &link, &name, &titles).await { return } } });
}
type Titles = std::collections::HashMap<String, String>;
/// One pass of `unlinked`. Whether nothing is left to come back for (what could not be saved is tried again by `unlinked_all`).
async fn take_back(hub: &Arc<crate::hub::Hub>, out: &Outbox, link: &str, name: &str, titles: &Titles) -> bool {
    let gone = match out.give_back(link, name, &|th| titles.get(th).cloned().unwrap_or_default()) { Ok(v) => v, Err(e) => { eprintln!("outbox: {e}"); return true } };
    let at = now_ms() / 1000;
    for (n, h) in gone.iter().enumerate() {
        let (thread, summary) = match h.m.as_str() {
            "home.thread_adopt" => (h.thread.as_str(), format!("The move to {name} was cancelled: it is no longer linked. This thread stays here.")),
            "mcp.call" => (h.p["from"].as_str().unwrap_or(""), format!("What was sent to {name} did not go: it is no longer linked.")),
            _ => continue,
        };
        // (an agent that waits for the thread it started there is told as for any refusal)
        let refused = refused_launch(h, &Held { state: "refused".into(), why: format!("{name} is no longer linked."), ..h.clone() });
        if let (Some((link, args)), Some(mcp)) = (refused, hub.far_mcp()) { tokio::spawn(async move { let _ = mcp.serve(&link, "", "launch_report", &args).await; }); }
        if thread.is_empty() || !hub.model().await.threads.contains_key(thread) { continue }
        let _ = hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("ul{at}-{n}-{}", h.msg),"tone":"warn","kind":"handoff","summary":summary,"at":at})).await;
    }
    if !gone.is_empty() { eprintln!("outbox: {} waiting for a machine no longer linked, taken out", gone.len()); hub.bump_views() }
    !out.items().iter().any(|h| h.link == link)
}
/// The same for every link that is over by another road (an invitation taken back, a deleted Cloud VM), or was before this hub started.
pub async fn unlinked_all(hub: &Arc<crate::hub::Hub>, table: &super::peers::PeerTable) {
    let Some(out) = global() else { return };
    for l in out.links() {
        if let Some(name) = table.with(|t| t.gone(&l).then(|| t.peer(&l).map_or(String::new(), |r| r.name.clone()))) { unlinked(hub, out, &l, if name.is_empty() { "a removed machine" } else { &name }).await }
    }
}

/// The hub's outbox (one hub per process; the presenter and the phones' data read it from here).
static GLOBAL: OnceLock<Arc<Outbox>> = OnceLock::new();
static HUB: OnceLock<Mutex<Weak<crate::hub::Hub>>> = OnceLock::new();
pub fn global() -> Option<&'static Arc<Outbox>> { GLOBAL.get() }
pub fn set_global(o: Arc<Outbox>) -> Arc<Outbox> { GLOBAL.get_or_init(|| o).clone() }
/// Bind the live hub so `rows_now` resolves friendly machine names into `delivery.args`.
pub fn bind_hub(hub: &Arc<crate::hub::Hub>) {
    let slot = HUB.get_or_init(|| Mutex::new(Weak::new()));
    *slot.lock().unwrap() = Arc::downgrade(hub);
}
/// The rows for a thread from the hub's outbox (none when no machine is linked).
pub fn rows_now(thread: &str) -> Vec<Value> {
    if !super::far::is(thread) { return vec![] }
    let names: Vec<(String, String)> = HUB
        .get()
        .and_then(|m| m.lock().ok()?.upgrade())
        .map(|h| h.mirrors().names())
        .unwrap_or_default();
    global()
        .map(|o| {
            rows_with_names(&o.items(), thread, now_ms(), &|link| {
                names
                    .iter()
                    .find(|(l, _)| l == link)
                    .map(|(_, n)| n.clone())
                    .unwrap_or_else(|| link.to_string())
            })
        })
        .unwrap_or_default()
}
pub fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) }

/// `outbox.remove {of, msg}` → `{text}`: Edit and Remove on a row of the strip. Hub-local: `of` (the thread) is not a key the far router renames, so this never
/// goes to the thread's machine, which has never seen the message.
pub struct Rpc(pub Arc<Outbox>);
impl crate::api::RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] { &["outbox.remove"] }
    fn call<'a>(&'a self, _hub: &'a Arc<crate::hub::Hub>, _w: &'a crate::api::Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let r = self.0.remove(p["of"].as_str().unwrap_or(""), p["msg"].as_str().unwrap_or(""));
            self.0.kick.notify_one();
            vec![match r { Ok(text) => json!({"t":"reply","id":id,"ok":true,"result":{"text":text}}), Err(why) => json!({"t":"reply","id":id,"ok":false,"error":why}) }]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn r128_away_after_clock_correction() {
        for skew in [180_000, 3_600_000, 86_400_000] {
            let dir = crate::plat::tmp::dir("far-clock");
            let file = dir.join("held.json");
            let o = Outbox::open(Some(file.clone()));
            let now = 1_800_000_000_000;
            let ahead = now + skew;
            for msg in ["first", "second"] {
                o.hold("L~t", "L", json!({"thread":"t","msg":msg,"text":"hello"}), ahead).unwrap();
            }
            let trip = o.take_due(ahead);
            o.answered("first", 0, "", ahead);
            drop(trip);
            assert!(o.take_due(ahead + 999).is_empty());
            drop(o);
            let o = Outbox::open(Some(file));
            let first = o.take_due(now);
            assert_eq!(first.len(), 1);
            assert_eq!(first[0].item.msg, "first");
            assert!(o.take_due(now).is_empty());
            o.answered("first", 200, r#"{"ok":true}"#, now);
            drop(first);
            assert_eq!(o.take_due(now)[0].item.msg, "second");
        }
    }

    #[test]
    fn r128_clock_refusal_keeps_words_for_resend() {
        let o = Outbox::open(None);
        let now = 1_800_000_000_000;
        for skew in [3600, 86400] {
            let put = |text: &str| o.hold("L~t", "L", json!({"thread":"t","msg":"m","text":text}), now).unwrap();
            put("words");
            let trip = o.take_due(now);
            assert_eq!(trip.len(), 1);
            assert!(!crate::net::sign::fresh(now / 1000 + skew, now / 1000));
            o.answered("m", 401, "bad or stale signature", now);
            drop(trip);
            assert!(rows(&o.items(), "L~t", now)[0]["text"].as_str().unwrap().contains("clock"));
            let text = o.remove("L~t", "m").unwrap();
            assert_eq!(text, "words");
            assert!(crate::net::sign::fresh(now / 1000, now / 1000));
            put(&text);
            let trip = o.take_due(now);
            assert_eq!(trip.len(), 1);
            o.answered("m", 200, r#"{"ok":true}"#, now);
            drop(trip);
            assert!(o.items().is_empty());
        }
    }

    fn h(msg: &str, th: &str, since: u64) -> Held { Held { msg: msg.into(), thread: th.into(), link: "L".into(), p: json!({"thread": "t", "text": format!("hello {msg}\nmore"), "msg": msg}), since, next: since, tries: 0, state: String::new(), why: String::new(), fail_code: String::new(), m: "turn.start".into() } }
    #[test] fn taken_goes_refused_stays_with_why_and_busy_or_down_is_tried_again() {
        let a = h("m1", "L~t", 0);
        assert_eq!(outcome(&a, 200, r#"{"t":"reply","ok":true}"#, 5), None);
        let r = outcome(&a, 200, r#"{"t":"reply","ok":false,"error":"unknown thread"}"#, 5).unwrap(); assert_eq!((r.state.as_str(), r.why.as_str(), r.next), ("refused", "unknown thread", u64::MAX));
        assert_eq!(rows(&[r], "L~t", 5)[0]["text"], "hello m1 (unknown thread)");
        assert_eq!(outcome(&a, 403, "threads are shared with the owner's own machines", 5).unwrap().state, "refused");
        for c in [0, 502, 503, 429, 408] { assert_eq!(outcome(&a, c, "", 5).unwrap().state, "away", "{c}") }
        assert_eq!((backoff_ms(1), backoff_ms(2), backoff_ms(3), backoff_ms(4), backoff_ms(40)), (1000, 2000, 4000, 5000, 5000));
    }
    #[test] fn what_waits_for_a_removed_machine_leaves_the_queue_and_the_persons_texts_are_kept() {
        let dir = crate::plat::tmp::dir("farsend-back"); let f = dir.join("far-sends.json");
        let o = Outbox::open(Some(f.clone()));
        let put = |th: &str, link: &str, m: &str, msg: &str, p: Value| o.hold_m(th, link, m, msg, p, 1).unwrap();
        put("L~t", "L", "turn.start", "m1", json!({"thread":"t","text":"one"})); put("L~u", "L", "turn.start", "m2", json!({"thread":"u","text":"two"}));
        put("M~t", "M", "turn.start", "m3", json!({"thread":"t","text":"other machine"})); put("L~t", "L", "mcp.call", "a1", json!({"tool":"thread_send","from":"t9","args":{"text":"an agent's"}}));
        assert_eq!((o.waiting("L"), o.waiting("M")), (2, 1));
        let trips = o.take_due(5); assert!(trips.iter().any(|t| t.item.msg == "m1"));
        let ids = |v: Vec<Held>| v.iter().map(|h| h.msg.clone()).collect::<Vec<_>>();
        assert_eq!(ids(o.give_back("L", "box", &|t| format!("title of {t}")).unwrap()), ["a1"], "m1 and m2 are on their way: not touched");
        drop(trips);
        assert_eq!(ids(o.give_back("L", "box", &|t| format!("title of {t}")).unwrap()), ["m1", "m2"]);
        assert!(o.give_back("L", "box", &|_| String::new()).unwrap().is_empty());
        let again = Outbox::open(Some(f.clone()));
        assert_eq!(ids(again.items()), ["m3"], "the other machine's still waits, also after a restart");
        let r = again.returned();
        assert_eq!(r.iter().map(|x| (x.name.as_str(), x.title.as_str(), x.text.as_str())).collect::<Vec<_>>(), [("box", "title of L~t", "one"), ("box", "title of L~u", "two")]);
        again.seen_returned("m1").unwrap();
        assert_eq!(Outbox::open(Some(f)).returned().len(), 1);
    }
    #[test] fn each_thread_sends_its_oldest_first_and_a_refused_one_does_not_block_the_rest() {
        let (a, b, c) = (h("m1", "L~t", 0), h("m2", "L~t", 0), h("m3", "L~u", 0));
        let d = due(&[a.clone(), b.clone(), c.clone()], 10, &[]); assert_eq!(d.iter().map(|x| x.msg.as_str()).collect::<Vec<_>>(), vec!["m1", "m3"]);
        assert_eq!(due(&[a.clone(), b.clone()], 10, &["m1".into()]).len(), 0, "the first is on its way: the second waits behind it");
        let mut later = a.clone(); later.next = 50; assert!(due(&[later, b.clone()], 10, &[]).is_empty(), "an away machine is tried again when its time comes");
        let mut no = a; no.state = "refused".into(); assert_eq!(due(&[no, b], 10, &[])[0].msg, "m2");
    }
    #[test] fn the_outbox_keeps_its_messages_across_a_restart_and_holds_one_id_once() {
        let dir = crate::plat::tmp::dir("farsend"); let f = dir.join("far-sends.json");
        let o = Outbox::open(Some(f.clone()));
        o.hold("L~t", "L", json!({"thread": "t", "text": "one", "msg": "m1"}), 1).unwrap(); o.hold("L~t", "L", json!({"thread": "t", "text": "one", "msg": "m1"}), 2).unwrap();
        o.hold("L~t", "L", json!({"thread": "t", "text": "two", "msg": "m2"}), 3).unwrap();
        o.answered("m1", 0, "", 4);
        let again = Outbox::open(Some(f.clone())); let items = again.items();
        assert_eq!(items.iter().map(|h| (h.msg.as_str(), h.state.as_str())).collect::<Vec<_>>(), vec![("m1", "away"), ("m2", "")]);
        assert_eq!(again.remove("L~t", "m2").as_deref(), Ok("two")); assert_eq!(again.remove("L~t", "m2"), Err("it reached its machine already"));
        again.answered("m1", 200, r#"{"ok":true}"#, 9); assert!(Outbox::open(Some(f)).items().is_empty());
    }
    #[test] fn a_message_on_its_way_is_not_taken_out_and_can_be_once_it_came_back() {
        let o = Outbox::open(None); let n = now_ms(); let msgs = |v: &[Trip]| v.iter().map(|t| t.item.msg.clone()).collect::<Vec<_>>();
        for m in ["m1", "m2"] { o.hold("L~t", "L", json!({"thread": "t", "text": m, "msg": m}), n).unwrap() }
        let trip = o.take_due(n); assert_eq!(msgs(&trip), ["m1"]); assert!(o.take_due(n).is_empty(), "one at a time");
        assert_eq!(o.remove("L~t", "m1"), Err(ON_ITS_WAY)); assert_eq!(o.items().len(), 2, "it stays: its machine may run it");
        assert_eq!(o.remove("L~t", "m2").as_deref(), Ok("m2"), "one that waits behind it goes as before");
        // its machine was not there: not tried again at once, so asking again takes it out
        o.answered("m1", 0, "", now_ms()); drop(trip); assert!(o.take_due(n + 86_400_000).is_empty(), "a clock jump cannot cancel the grace period");
        assert!(o.take_due(n + 6_000).is_empty()); assert_eq!(o.remove("L~t", "m1").as_deref(), Ok("m1"));
        // nobody asked: tried again as ever; a sender that ends without an answer leaves nothing stuck
        o.hold("L~t", "L", json!({"thread": "t", "text": "x", "msg": "m3"}), n).unwrap(); let trip = o.take_due(n); o.answered("m3", 0, "", n); drop(trip); assert_eq!(o.items()[0].next, n + 1000);
        drop(o.take_due(n + 1000)); assert_eq!(msgs(&o.take_due(n + 1000)), ["m3"]);
        // taken by its machine while the person asked: gone, and said so
        let trip = o.take_due(n + 1000); assert_eq!(o.remove("L~t", "m3"), Err(ON_ITS_WAY)); o.answered("m3", 200, r#"{"ok":true}"#, n); drop(trip); assert_eq!(o.remove("L~t", "m3"), Err("it reached its machine already"));
    }
    #[test] fn a_file_that_cannot_be_read_is_kept_beside_the_new_one() {
        let dir = crate::plat::tmp::dir("farsend-bad"); let f = dir.join("far-sends.json"); std::fs::write(&f, b"[{\"msg\":\"m1\"").unwrap();
        let o = Outbox::open(Some(f.clone())); assert!(o.items().is_empty()); o.hold("L~t", "L", json!({"thread": "t", "text": "new", "msg": "m2"}), 1).unwrap();
        assert_eq!(Outbox::open(Some(f)).items().len(), 1); assert_eq!(crate::kept::aside(&dir), [("far-sends.json".to_string(), b"[{\"msg\":\"m1\"".to_vec())]);
    }
}
