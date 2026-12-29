//! The teach and task driver: `bots.browser`, `bots.teach`,
//! `bots.task` requests, the task_* tools, recording events, run folders and the pause ask. The pure rules are task.rs and teach.rs.
//! A "bot" here is the page owner (a thread's id until the bots lane says which threads are a bot's). Tasks are folded from the log's
//! TaskSet/TaskDeleted events (a copy of each goes to <home>/bots/<bot>/tasks/<slug>.json). Bounded: MAX_RUNS runs in memory, MAX_WAITERS parked
//! pauses per thread (not in all), the person's input queued per page (INPUT_QUEUE, MAX_PAGES pages), a run keeps its last 20 folders, the draft file is capped with the draft (200 steps), tool arguments are cut as in .
//! Seams for other lanes: `Driver::set_wake` (the bots lane wakes a bot with a message), `Driver::answered` (the agents lane calls it when an ask of kind
//! browser/tool task_pause is answered), `Driver::info` (for a joining client's info).
use super::{browser::Browser, now_s, task::{self, In, Run}, tasks_fold::TaskFold, teach::{self, Teach, TeachBot}};
use crate::{api::{Caller, Fut, HttpHandler, HttpReply, RpcHandler}, auth::Req, hub::Hub};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, OnceLock}, time::Duration};
use tokio::{sync::{mpsc, oneshot, Mutex}, time::Instant};

pub const MAX_RUNS: usize = 256;
pub const MAX_WAITERS: usize = 16;
pub const KEEP_RUNS: usize = 20;
pub const INPUT_QUEUE: usize = 64;
pub const MAX_PAGES: usize = 1024;
/// How long after the person's last input on a taken-over page the agent drives it again. Long enough to fetch a code or a password from
/// another program. Clients say `takeover` again at most every 2 s while the person works on the page, so it never ends under their hands.
pub const HAND_BACK_AFTER: Duration = Duration::from_secs(20);
/// The most a person's message or answer waits for the page's queued input before it goes on (the release itself still comes).
const SPOKE_WAIT: Duration = Duration::from_secs(1);

pub(crate) struct RunRec { bot: String, slug: String, pub(crate) state: Run }
#[derive(Default)]
pub(crate) struct DState { pub(crate) teach: Teach, pub(crate) runs: HashMap<String, RunRec> }
type Waiters = std::sync::Mutex<HashMap<String, (String, oneshot::Sender<String>)>>;
/// What the person did on a page, in order (one worker per page, so mouse down and up keep their order).
enum Input {
    Action { op: String, p: Value },
    Fit(Value),
    /// `idle`: only when the person has not touched the page for that long.
    HandBack { wake: bool, idle: Option<Duration>, done: oneshot::Sender<()> },
}
pub type Wake = Arc<dyn Fn(&str, String) + Send + Sync>;
pub struct Driver {
    hub: Arc<Hub>,
    pub(crate) br: Arc<Browser>,
    pub(crate) st: Mutex<DState>,
    pub(crate) fold: std::sync::Mutex<TaskFold>,
    sync_lock: Mutex<()>,
    #[cfg(test)]
    pub(crate) sync_scans: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(crate) sync_chunks: std::sync::atomic::AtomicUsize,
    pub(crate) waiters: Waiters,
    queues: std::sync::Mutex<HashMap<String, mpsc::Sender<Input>>>,
    /// When the person last touched each taken-over page. Written under `st`; an entry has one `watch_idle` task, which alone removes it.
    touched: std::sync::Mutex<HashMap<String, Instant>>,
    wake: std::sync::Mutex<Option<Wake>>,
}

static DRIVERS: OnceLock<std::sync::Mutex<HashMap<PathBuf, Arc<Driver>>>> = OnceLock::new();
pub fn get(hub: &Hub) -> Option<Arc<Driver>> { DRIVERS.get()?.lock().unwrap().get(&hub.cfg.home).cloned() }

pub fn start(hub: &Arc<Hub>, br: Arc<Browser>) {
    let fold = TaskFold::load(&hub.store).unwrap_or_default();
    let d = Arc::new(Driver {
        hub: hub.clone(),
        br: br.clone(),
        st: Mutex::new(DState::default()),
        fold: std::sync::Mutex::new(fold),
        sync_lock: Mutex::new(()),
        #[cfg(test)]
        sync_scans: std::sync::atomic::AtomicUsize::new(0),
        #[cfg(test)]
        sync_chunks: std::sync::atomic::AtomicUsize::new(0),
        waiters: Default::default(),
        queues: Default::default(),
        touched: Default::default(),
        wake: Default::default(),
    });
    DRIVERS.get_or_init(Default::default).lock().unwrap().insert(hub.cfg.home.clone(), d.clone());
    {
        let me = d.clone();
        crate::ckpt::register(move |store| {
            if store.path() != me.hub.store.path() { return }
            let snap = me.fold.lock().unwrap_or_else(|e| e.into_inner()).clone();
            snap.save(store);
        });
    }
    hub.register_rpc(Arc::new(Rpc(d.clone())));
    hub.register_http(Arc::new(BotsHttp));
    { let w = d.clone(); tokio::spawn(async move { w.sync().await }); } // the first scan of the log, off any request
    // the helper's recorder steps and shield presses; a recording ends after ten minutes
    let (e, mut ev) = (d.clone(), br.events());
    tokio::spawn(async move { loop { match ev.recv().await { Ok(o) => e.event(&o).await, Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue, Err(_) => break } } });
    let t = d.clone();
    tokio::spawn(async move { let mut iv = tokio::time::interval(std::time::Duration::from_secs(10)); loop { iv.tick().await; t.tick(now_s()).await } });
}

/// Cef.url: a typed address as one to open (http(s) and about:blank/credits as they are; a bare host gets https://, a local one or one with a port http://; "" for what is not an address). A colon after the host is part of the page (wiki/Special:Search).
pub fn cef_url(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || t.chars().any(|c| c.is_whitespace() || c.is_control()) { return String::new() }
    let l = t.to_ascii_lowercase();
    if l == "about:blank" || l == "about:credits" { return l }
    let valid_port = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().map_or(false, |n| n > 0);
    let parse_host_port = |hp: &str| -> Option<(bool, bool)> {
        if hp.is_empty() || hp.contains('\\') || hp.contains('@') { return None }
        if let Some(after) = hp.strip_prefix('[') {
            let (ip_str, rest) = after.split_once(']')?;
            let ip: std::net::Ipv6Addr = ip_str.parse().ok()?;
            let has_port = if rest.is_empty() {
                false
            } else if let Some(p) = rest.strip_prefix(':') {
                if !valid_port(p) { return None }
                true
            } else {
                return None;
            };
            Some((ip.is_loopback() || ip.is_unspecified(), has_port))
        } else {
            if hp.contains('[') || hp.contains(']') { return None }
            let (host, has_port) = match hp.split_once(':') {
                Some((h, p)) => {
                    if h.is_empty() || !valid_port(p) { return None }
                    (h.to_ascii_lowercase(), true)
                }
                None => (hp.to_ascii_lowercase(), false),
            };
            if host.starts_with('.') { return None }
            let local = host == "localhost"
                || host.ends_with(".localhost")
                || host == "0.0.0.0"
                || host.parse::<std::net::Ipv4Addr>().map_or(false, |ip| ip.is_loopback());
            Some((local, has_port))
        }
    };
    if let Some(rest) = l.strip_prefix("http://").or_else(|| l.strip_prefix("https://")) {
        let rest_auth = rest.split(['/', '?', '#']).next().unwrap_or("");
        if rest_auth.contains('\\') { return String::new() }
        let host_port = match rest_auth.split_once('@') {
            Some((_, h)) => h,
            None => rest_auth,
        };
        if parse_host_port(host_port).is_none() { return String::new() }
        return t.into();
    }
    let auth = t.split(['/', '?', '#']).next().unwrap_or("");
    let Some((local, hostport)) = parse_host_port(auth) else { return String::new() };
    format!("{}{t}", if local || hostport { "http://" } else { "https://" })
}
/// Toolbar arguments with the hub's configured start page (`Settings › Browser › Start page`, None for blank).
pub fn toolbar_args_with_home(cmd: &str, o: &Value, home: Option<&str>) -> Value {
    match cmd {
        "navigate" => json!({"url": cef_url(s(o, "url"))}),
        "tabs" => if o.get("new").and_then(Value::as_bool).unwrap_or(false) {
            let url = s(o, "url");
            json!({"new": if url.starts_with("https://") || url.starts_with("http://") {url} else {home.unwrap_or("about:blank")} })
        } else if !s(o, "selectId").is_empty() {
            json!({"selectId": s(o, "selectId")})
        } else {
            json!({"closeId": s(o, "closeId")})
        },
        _ => json!({}),
    }
}
fn ok(id: &Value) -> Vec<Value> { vec![json!({"t":"reply","id":id,"ok":true})] }
fn ok_result(id: &Value, result: Value) -> Vec<Value> {
    if result.is_null() { ok(id) } else { vec![json!({"t":"reply","id":id,"ok":true,"result":result})] }
}
fn err(id: &Value, m: &str) -> Vec<Value> { vec![json!({"t":"reply","id":id,"ok":false,"error":m})] }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }

/// GPUI keys bot tabs by bot id. Task asks and activity still belong to the invoking thread.
pub fn browser_owner(hub: &Arc<Hub>, thread: &str) -> String {
    crate::bots::api::of(hub).and_then(|b| b.thread_bot(thread)).unwrap_or_else(|| thread.into())
}

impl Driver {
    pub fn set_wake(&self, w: Wake) { *self.wake.lock().unwrap() = Some(w) }
    /// Installs a fallback wake callback only if none is registered yet (e.g. `Agents` before `Bots` takes over).
    pub fn set_default_wake(&self, w: Wake) { let mut g = self.wake.lock().unwrap(); if g.is_none() { *g = Some(w) } }
    fn wake(&self, bot: &str, text: String) { if let Some(w) = self.wake.lock().unwrap().clone() { w(bot, text) } }
    pub(crate) fn dir(&self, bot: &str) -> PathBuf { crate::bots::relocate::root(&self.hub.cfg.home).join(bot).join("tasks") }
    fn safe(bot: &str) -> bool { teach::part_ok(bot, false) }

    /// Fold the log's new TaskSet/TaskDeleted lines (resuming from the `<home>/ckpt/term_tasks.json` checkpoint).
    /// Serialized by `sync_lock` so concurrent callers never launch duplicate full-log scans; reading is on a blocking
    /// thread and does not hold the state lock; a failed read is logged and tried again from the same line next time.
    pub(crate) async fn sync(&self) {
        let _one = self.sync_lock.lock().await;
        loop {
            let from = self.fold.lock().unwrap_or_else(|e| e.into_inner()).seen;
            let store = self.hub.store.clone();
            let n = store.len();
            if from >= n { return }
            #[cfg(test)]
            self.sync_scans.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let r = tokio::task::spawn_blocking(move || TaskFold::scan_range(&store, from, n)).await;
            match r {
                Ok(Ok((evs, chunks))) => {
                    #[cfg(test)]
                    self.sync_chunks.fetch_add(chunks, std::sync::atomic::Ordering::SeqCst);
                    #[cfg(not(test))]
                    let _ = chunks;
                    let mut g = self.fold.lock().unwrap_or_else(|e| e.into_inner());
                    if g.seen != from { continue }
                    for (set, bot, slug, js) in evs { g.apply_event(set, bot, slug, js); }
                    g.seen = n;
                }
                Ok(Err(e)) => { eprintln!("term: could not read the log for tasks: {e}"); return }
                Err(e) => { eprintln!("term: the task scan failed: {e}"); return }
            }
        }
    }
    /// The page's driver, and the three info keys (drive.<bot>, teach.<bot>, teach.draft.<bot>) a joining client gets and connected ones are told; an idle bot's are removed.
    async fn put_drive(&self, b: &TeachBot) {
        self.br.set_drive(&b.bot, &b.drive).await;
        for (k, v) in b.kvs() { if !self.hub.set_info(&k, &v).await { eprintln!("term: info {k} refused (bounded)") } }
        if !b.bot.is_empty() && !crate::net::far::is(&b.bot) {
            let (hub, ann) = (self.hub.clone(), json!({"bot": b.bot, "drive": b.drive}));
            tokio::spawn(async move { hub.far_announce("browser.drive", &ann).await });
        }
    }
    async fn set_teach(&self, g: &mut DState, b: TeachBot) -> bool { let okk = g.teach.put(b.clone()); if okk { self.put_drive(&b).await } okk }

    // ---- whose turn it is on a page ----
    /// The person did something on `bot`'s page: it is theirs (while teaching it already is), and its idle time starts again.
    /// False: too many pages are taken over.
    async fn person_drives(self: &Arc<Self>, g: &mut DState, bot: &str) -> bool {
        let b = g.teach.get(bot);
        if b.drive.is_empty() && !self.set_teach(g, b.takeover()).await { return false }
        self.touch(g, bot);
        true
    }
    /// Restart the idle time of a taken-over page. A page being taught, or the agent's, has none.
    fn touch(self: &Arc<Self>, g: &DState, bot: &str) {
        if g.teach.get(bot).drive != "takeover" { return }
        if self.touched.lock().unwrap().insert(bot.into(), Instant::now()).is_none() {
            let (me, bot) = (self.clone(), bot.to_string());
            tokio::spawn(async move { me.watch_idle(bot).await });
        }
    }
    fn idle_for(&self, bot: &str, idle: Duration) -> bool { self.touched.lock().unwrap().get(bot).map_or(true, |at| at.elapsed() >= idle) }
    /// Sleeps until the person has left the page alone for HAND_BACK_AFTER, then hands it back without a message: an idle thread stays idle,
    /// and a `preview_*` call that waits for the page goes on.
    async fn watch_idle(self: Arc<Self>, bot: String) {
        loop {
            let Some(at) = self.touched.lock().unwrap().get(&bot).copied() else { return };
            tokio::time::sleep_until(at + HAND_BACK_AFTER).await;
            if self.idle_for(&bot, HAND_BACK_AFTER) { self.release(&bot, Some(HAND_BACK_AFTER)).await; }
            let g = self.st.lock().await;
            if g.teach.get(&bot).drive != "takeover" { self.touched.lock().unwrap().remove(&bot); return }
        }
    }
    /// The person wrote in `thread` or answered its question: its page is the agent's again now, not after the idle time.
    pub async fn person_spoke(self: &Arc<Self>, thread: &str) {
        let owner = browser_owner(&self.hub, thread);
        if self.br.drive_of(&owner).await != "takeover" { return }
        let me = self.clone();
        let release = tokio::spawn(async move { me.release(&owner, None).await });
        let _ = tokio::time::timeout(SPOKE_WAIT, release).await;
    }

    // ---- bots.browser ----
    /// A page owner is a thread the log knows (or, with bots, a live bot): Cef.page.ok.
    async fn known_owner(&self, bot: &str) -> bool { !bot.is_empty() && Self::safe(bot) && (self.hub.model().await.threads.contains_key(bot) || crate::bots::api::chat_thread(&self.hub, bot).await.is_some()) }
    /// bots.browser {bot, op, ...}. None: the reply comes later (a toolbar command's own).
    async fn browser(self: &Arc<Self>, p: &Value, client: u64, gen: &str, id: &Value) -> Option<Result<Value, String>> {
        let bot = s(p, "bot"); let op = s(p, "op");
        let far_call = gen == "far";
        if !self.known_owner(bot).await { return Some(Err("unknown browser owner".into())) }
        let mut g = self.st.lock().await; let b = g.teach.get(bot);
        if op == "toolbar" {
            // explicit person input: take the page over, send the command, and the helper's own reply goes back when it comes
            let cmd = s(p, "command").to_string();
            if !matches!(cmd.as_str(), "navigate" | "back" | "forward" | "reload" | "tabs") { return Some(Err("unsupported browser toolbar command".into())) }
            if !self.person_drives(&mut g, bot).await { return Some(Err("too many pages are taken over".into())) } drop(g);
            let home = if cmd == "tabs" && p.get("new").and_then(Value::as_bool).unwrap_or(false) {
                self.br.home_url().await
            } else {
                None
            };
            let args = toolbar_args_with_home(&cmd, p, home.as_deref());
            if far_call {
                let line: Value = serde_json::from_str(&self.br.ask(bot, &cmd, &args).await).unwrap_or(Value::Null);
                return Some(if line.get("ok").and_then(Value::as_bool).unwrap_or(false) { Ok(line.get("result").cloned().unwrap_or(Value::Null)) } else { Err(s(&line, "error").to_string()) });
            }
            let (me, bot, id) = (self.clone(), bot.to_string(), id.clone());
            tokio::spawn(async move {
                let line: Value = serde_json::from_str(&me.br.ask(&bot, &cmd, &args).await).unwrap_or(Value::Null);
                me.hub.push(client, json!({"t":"reply","id":id,"ok":line.get("ok").and_then(Value::as_bool).unwrap_or(false),"error":s(&line, "error")}));
            });
            return None
        }
        match op {
            // the native client's embedded Chromium: the helper attaches over CDP to its loopback endpoint and drives the tabs the person sees (docs/browser-cef.md)
            "attach" | "detach" | "open" => { // open: the Browser tab asks for the owner's page when it has none yet (an empty tab otherwise says "no browser frame yet" forever)
                if op == "attach" && (far_call || (self.hub.is_attached(client) && !crate::settings::signin_remote::is_local(client))) {
                    return Some(Err("embedded browser attach is only available on the hub's own machine".into()));
                }
                let ep = s(p, "endpoint"); if op == "attach" && !(ep.starts_with("http://127.0.0.1:") || ep.starts_with("http://localhost:")) { return Some(Err("attach needs a loopback endpoint".into())) }
                drop(g);
                if far_call {
                    let line: Value = serde_json::from_str(&self.br.ask(bot, op, p).await).unwrap_or(Value::Null);
                    return Some(if line.get("ok").and_then(Value::as_bool).unwrap_or(false) { Ok(line.get("result").cloned().unwrap_or(Value::Null)) } else { Err(s(&line, "error").to_string()) });
                }
                let (me, bot, id, p, op) = (self.clone(), bot.to_string(), id.clone(), p.clone(), op.to_string());
                tokio::spawn(async move {
                    let line: Value = serde_json::from_str(&me.br.ask(&bot, &op, &p).await).unwrap_or(Value::Null);
                    let mut reply = json!({"t":"reply","id":id,"ok":line["ok"] == true,"error":s(&line, "error")});
                    if op == "attach" && p["preferLive"] == true { reply["result"] = line["result"].clone(); }
                    me.hub.push(client, reply);
                });
                None
            }
            // remote clipboard sync: copy or cut the active selection on the remote page and return its text to the local client
            "copy" | "cut" => {
                if !self.person_drives(&mut g, bot).await { return Some(Err("too many pages are taken over".into())) }
                drop(g);
                if far_call {
                    let line: Value = serde_json::from_str(&self.br.ask(bot, op, &json!({})).await).unwrap_or(Value::Null);
                    return Some(if line.get("ok").and_then(Value::as_bool).unwrap_or(false) { Ok(line.get("result").cloned().unwrap_or(Value::Null)) } else { Err(s(&line, "error").to_string()) });
                }
                let (me, bot, id, op) = (self.clone(), bot.to_string(), id.clone(), op.to_string());
                tokio::spawn(async move {
                    let line: Value = serde_json::from_str(&me.br.ask(&bot, &op, &json!({})).await).unwrap_or(Value::Null);
                    let ok = line.get("ok").and_then(Value::as_bool).unwrap_or(false);
                    me.hub.push(client, json!({"t":"reply","id":id,"ok":ok,"result":line.get("result").cloned().unwrap_or(Value::Null),"error":s(&line, "error")}));
                });
                None
            }
            // the hub-frame fallback fills its pane: the window says how big the pane is and the helper's page takes that size
            "viewport" => {
                let (w, h) = (p.get("width").and_then(Value::as_u64).unwrap_or(0), p.get("height").and_then(Value::as_u64).unwrap_or(0));
                if !(64..=4096).contains(&w) || !(64..=4096).contains(&h) { return Some(Err("viewport needs width and height in 64..4096".into())) }
                if p["mobile"] == true {
                    if b.drive != "takeover" { return Some(Err("take over the browser first".into())) }
                    let args = json!({"width":w,"height":h,"dpr":2,"phone":true});
                    let queued = self.enqueue(bot, Input::Fit(args));
                    return Some(if queued { Ok(Value::Null) } else { Err("browser input queue full".into()) })
                }
                let dpr = p.get("dpr").and_then(Value::as_f64).filter(|d| d.is_finite()).map(|d| d.clamp(1.0, 2.0));
                drop(g);
                let (me, bot) = (self.clone(), bot.to_string());
                tokio::spawn(async move {
                    let mut args = json!({"width": w, "height": h});
                    if let Some(d) = dpr { args["dpr"] = json!(d); }
                    let _ = me.br.ask(&bot, "resize", &args).await;
                });
                Some(Ok(Value::Null))
            }
            "context" => {
                if !self.person_drives(&mut g, bot).await { return Some(Err("too many pages are taken over".into())) }
                drop(g);
                let args = json!({"x":p["x"].as_u64().unwrap_or(0).min(1000),"y":p["y"].as_u64().unwrap_or(0).min(1000),
                    "action":s(p,"action"),"source":s(p,"source")});
                let line: Value = serde_json::from_str(&self.br.ask(bot,"context",&args).await).unwrap_or_default();
                Some(if line["ok"]==true { Ok(line["result"].clone()) } else { Err(s(&line,"error").into()) })
            }
            // also sent again while the person goes on: an embedded page's clicks and keys do not come through here
            "takeover" => Some(if self.person_drives(&mut g, bot).await { Ok(Value::Null) } else { Err("too many pages are taken over".into()) }),
            // no client of this version has a button for it: older apps do, and scripts
            "handback" => {
                if b.drive != "takeover" { return Some(Ok(Value::Null)) }
                // Wait behind the last keystroke, without holding the driver lock.
                let (tx, rx) = oneshot::channel();
                if !self.enqueue(bot, Input::HandBack { wake: true, idle: None, done: tx }) { return Some(Err("browser input queue full".into())) }
                drop(g);
                Some(rx.await.map(|_| Value::Null).map_err(|_| "browser stopped".into()))
            }
            _ => {
                if b.drive.is_empty() { return Some(Err("take over the browser first".into())) }
                self.touch(&g, bot);
                let queued = self.enqueue(bot, Input::Action { op: op.into(), p: p.clone() });
                Some(if queued { Ok(Value::Null) } else { Err("browser input queue full".into()) })
            }
        }
    }
    /// A handoff is the only input that waits for earlier actions to finish.
    fn enqueue(self: &Arc<Self>, bot: &str, i: Input) -> bool {
        let mut q = self.queues.lock().unwrap();
        if !q.contains_key(bot) {
            if q.len() >= MAX_PAGES { return false }
            let (tx, mut rx) = mpsc::channel::<Input>(INPUT_QUEUE); q.insert(bot.to_string(), tx);
            let (me, bot) = (self.clone(), bot.to_string());
            tokio::spawn(async move {
                let mut phone: Option<Value> = None; // the size a phone gave the page
                while let Some(i) = rx.recv().await {
                    match i {
                        Input::Action { op, p } => {
                            if !me.br.agent_drives_ok(&bot).await { me.input(&bot, &op, &p).await }
                        }
                        Input::Fit(args) => {
                            if me.br.drive_of(&bot).await == "takeover" {
                                me.br.ask(&bot, "resize", &args).await;
                                phone = Some(args);
                            }
                        }
                        Input::HandBack { wake, idle, done } => {
                            let still = |d: &Driver| idle.map_or(true, |i| d.idle_for(&bot, i));
                            if !still(&me) { let _ = done.send(()); continue }
                            let fit = phone.take();
                            if fit.is_some() { me.br.ask(&bot, "resize", &json!({"restorePhone":true})).await; }
                            let mut g = me.st.lock().await;
                            let b = g.teach.get(&bot);
                            if !still(&me) {
                                // the person came back while the page took its own size: theirs again
                                drop(g);
                                if let Some(args) = fit { me.br.ask(&bot, "resize", &args).await; phone = Some(args); }
                            } else if b.drive == "takeover" {
                                me.set_teach(&mut g, b.handback()).await;
                                drop(g);
                                if wake {
                                    let tabs = me.br.tabs_of(&bot).await;
                                    me.wake(&bot, teach::handback_msg(tabs.as_deref()));
                                }
                            }
                            let _ = done.send(());
                        }
                    }
                }
            });
        }
        q.get(bot).unwrap().try_send(i).is_ok()
    }
    async fn input(&self, bot: &str, op: &str, p: &Value) {
        if !matches!(op, "click" | "mouse" | "type" | "press" | "scroll" | "navigate" | "back" | "forward" | "reload" | "tabs") { return }
        let pointed = op == "scroll" && p["x"].is_u64() && p["y"].is_u64();
        let (vw, vh) = if pointed || matches!(op, "click" | "mouse") { self.viewport(bot).await } else { (1280, 800) };
        let (x, y) = task::scale(p["x"].as_u64().unwrap_or(0).min(1000), p["y"].as_u64().unwrap_or(0).min(1000), 1000, 1000, vw, vh);
        let num = |k: &str| p.get(k).filter(|v| v.is_number()).cloned();
        let button = match s(p, "button") { b @ ("right" | "middle") => Some(b), _ => None };
        let args = match op {
            "tabs" => {
                let home = if p["new"] == true { self.br.home_url().await } else { None };
                toolbar_args_with_home("tabs", p, home.as_deref())
            }
            "click" => { let mut o = json!({"x":x,"y":y}); if p["secondTap"] == true { o["secondTap"] = json!(true); } if let Some(b) = button { o["button"] = json!(b); } o }
            "mouse" => { let t = s(p, "type"); let mut o = json!({"type": if t == "down" || t == "up" { t } else { "move" }, "x":x, "y":y}); if let Some(b) = button { o["button"] = json!(b); } o }
            "type" => json!({"text": s(p, "text")}), "press" => json!({"key": s(p, "key")}),
            "navigate" => { let u = cef_url(s(p, "url")); if u.is_empty() { return } json!({"url": u}) }
            "scroll" => {
                let mut o = if pointed { json!({"x":x,"y":y}) } else { json!({}) };
                // Deltas in displayed image units. JPEG resolution can differ from CSS width.
                let shown = p["shown"].as_f64().filter(|w| pointed && *w > 0.);
                for k in ["dx", "dy"] {
                    if let Some(v) = num(k) {
                        o[k] = match shown {
                            Some(w) => json!((v.as_f64().unwrap_or(0.) * vw as f64 / w).clamp(-8192., 8192.)),
                            None => v,
                        };
                    }
                }
                o
            }
            _ => json!({}),
        };
        let line = self.br.ask(bot, op, &args).await;
        if line.contains("\"ok\":false") { eprintln!("term: person input {op} on {bot} failed: {}", line.chars().take(300).collect::<String>()); }
    }
    /// The page's size from a status reply (the viewport a click lands in).
    async fn viewport(&self, bot: &str) -> (u64, u64) {
        let l: Value = serde_json::from_str(&self.br.ask(bot, "status", &json!({})).await).unwrap_or(Value::Null); let r = l.get("result").cloned().unwrap_or(Value::Null);
        (r.get("width").and_then(Value::as_u64).unwrap_or(1280), r.get("height").and_then(Value::as_u64).unwrap_or(800))
    }

    // ---- bots.teach ----
    async fn teach(&self, p: &Value) -> Result<Value, String> {
        let bot = s(p, "bot"); let op = s(p, "op"); let now = now_s();
        if !self.known_owner(bot).await { return Err("unknown browser owner".into()) }
        if op == "save" { self.sync().await; }
        let mut g = self.st.lock().await;
        let b = g.teach.get(bot);
        match op {
            "start" => {
                if !b.mode.is_empty() { return Err("Finish the current recording first".into()) }
                let nb = TeachBot::started(bot, now); if !self.set_teach(&mut g, nb).await { return Err("too many pages are taken over".into()) }
                drop(g); let _ = std::fs::remove_file(self.dir(bot).join(".draft.jsonl")); let reply: Value = serde_json::from_str(&self.br.ask(bot, "record", &json!({"on":true})).await).unwrap_or_default();
                if reply["ok"] != true {
                    self.set_teach(&mut *self.st.lock().await, b).await;
                    return Err(format!("Could not start recording. {}", s(&reply, "error")))
                }
                Ok(json!({}))
            }
            "note" | "wait" | "checkpoint" | "edit" => {
                let text = s(p, "text").trim().chars().take(500).collect::<String>();
                let nb = b.annotate(op, p["step"].as_u64().unwrap_or(0), &text)?;
                if op == "edit" {
                    let lines = nb.steps.iter().map(|st| format!("{}\n", task::step_json(st))).collect::<String>();
                    let _ = std::fs::write(self.dir(bot).join(".draft.jsonl"), lines);
                } else { self.draft_add(bot, &nb.last()); }
                self.set_teach(&mut g, nb).await;
                Ok(json!({}))
            }
            "stop" => {
                // The helper flushes the active field before acknowledging stop.
                drop(g);
                self.br.ask(bot, "record", &json!({"on":false})).await;
                let mut g = self.st.lock().await;
                let current = g.teach.get(bot);
                if current.start == b.start { self.set_teach(&mut g, current.stop()).await; }
                Ok(json!({}))
            }
            "discard" => { self.set_teach(&mut g, TeachBot::blank(bot)).await; drop(g); let _ = std::fs::remove_file(self.dir(bot).join(".draft.jsonl")); self.br.ask(bot, "record", &json!({"on":false})).await; Ok(json!({})) }
            "save" => {
                let name = s(p, "name").trim().to_string();
                if name.is_empty() || b.steps.is_empty() { return Err("name the task and record at least one step".into()) }
                let marks: Vec<Value> = p.get("params").and_then(Value::as_array).cloned().unwrap_or_default();
                let t = teach::build(&b, &name, s(p, "description"), &marks, now);
                if t.steps.len() > 200 { return Err("at most 200 steps".into()) }
                let (slug, js) = (t.slug.clone(), task::json(&t).to_string());
                if self.fold.lock().unwrap_or_else(|e| e.into_inner()).tasks.contains_key(&(bot.into(), slug.clone())) { return Err("A task with this name already exists. Choose another name.".into()) }
                self.hub.commit(&json!({"$":"TaskSet","bot":bot,"slug":slug,"json":js,"at":now})).await.map_err(|_| "Could not save task")?;
                self.set_teach(&mut g, TeachBot::blank(bot)).await; drop(g);
                self.sync().await;
                self.copy_task(bot, &slug, &js);
                self.br.ask(bot, "record", &json!({"on":false})).await; let _ = std::fs::remove_file(self.dir(bot).join(".draft.jsonl"));
                self.wake(bot, teach::taught(&name, &t)); Ok(json!({"slug": slug}))
            }
            _ => Err("unknown teach request".into()),
        }
    }
    fn draft_add(&self, bot: &str, line: &str) {
        if line.is_empty() || !Self::safe(bot) { return }
        let d = self.dir(bot); let _ = std::fs::create_dir_all(&d);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(d.join(".draft.jsonl")) { use std::io::Write; let _ = writeln!(f, "{line}"); }
    }

    // ---- tasks ----
    /// TaskSet: logged, folded, and copied to <home>/bots/<bot>/tasks/<slug>.json (a plain id and slug only).
    pub async fn set_task(&self, bot: &str, slug: &str, js: &str, now: u64) {
        let _ = self.hub.commit(&json!({"$":"TaskSet","bot":bot,"slug":slug,"json":js,"at":now})).await;
        self.sync().await;
        self.copy_task(bot, slug, js);
    }
    fn copy_task(&self, bot: &str, slug: &str, js: &str) {
        if Self::safe(bot) && teach::part_ok(slug, false) { let d = self.dir(bot); let _ = std::fs::create_dir_all(&d); let _ = std::fs::write(d.join(format!("{slug}.json")), js); }
    }
    async fn task_rpc(&self, p: &Value) -> Result<Value, String> {
        let bot = s(p, "bot"); let slug = task::slug(s(p, "slug")); let now = now_s();
        match s(p, "op") {
            "delete" => { let _ = self.hub.commit(&json!({"$":"TaskDeleted","bot":bot,"slug":slug,"at":now})).await; self.sync().await; let _g = self.st.lock().await; if Self::safe(bot) && teach::part_ok(&slug, false) { let _ = std::fs::remove_file(self.dir(bot).join(format!("{slug}.json"))); } Ok(json!({})) }
            "run" => {
                let t = { self.sync().await; self.fold.lock().unwrap_or_else(|e| e.into_inner()).tasks.get(&(bot.to_string(), slug.clone())).cloned() };
                if t.is_none() { return Err("no such task".into()) }
                let params = match p.get("params") { Some(v) if v.is_object() => serde_json::to_string(v).unwrap_or_default(), _ => "{}".into() };
                self.wake(bot, teach::run_msg(&slug, &params)); Ok(json!({}))
            }
            _ => Err("unknown task op".into()),
        }
    }

    /// The Tasks tab's data (MBots.tasks.tab): the bot's tasks by name with how the last run went, and its newest runs (at most 8).
    pub async fn tasks_view(&self, bot: &str) -> Value {
        self.sync().await; let g = self.st.lock().await;
        let n = |r: &str| r.rsplit('-').next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        let mut runs: Vec<(&String, &RunRec)> = g.runs.iter().filter(|(_, r)| r.bot == bot).collect(); runs.sort_by(|a, b| n(b.0).cmp(&n(a.0)));
        let word = |r: &RunRec| match &r.state { Run::Running(_) => "running".to_string(), Run::Waiting { .. } => "waiting".into(), Run::Person(_) => "you drive".into(), Run::Ended(s) => s.clone() };
        let mut ts: Vec<task::Task> = self.fold.lock().unwrap_or_else(|e| e.into_inner()).tasks.iter().filter(|((b, _), _)| b == bot).filter_map(|(_, j)| task::read(j)).collect();
        ts.sort_by(|a, b| task::first_name(a).to_lowercase().cmp(&task::first_name(b).to_lowercase()));
        let items: Vec<Value> = ts.iter().map(|t| {
            let last = runs.iter().find(|(_, r)| r.slug == t.slug).map(|(_, r)| word(r)).unwrap_or_default();
            json!({"slug":t.slug,"name":task::first_name(t),"desc":t.description,"last":last,"params":t.params.iter().map(|p| json!({"name":p.name,"label":if p.label.is_empty() { &p.name } else { &p.label },"example":p.example})).collect::<Vec<_>>()})
        }).collect();
        json!({"items":items,"runs":runs.iter().take(8).map(|(id, r)| json!({"run":id,"slug":r.slug,"status":word(r)})).collect::<Vec<_>>()})
    }

    // ---- recorder events, expiry ----
    async fn event(self: &Arc<Self>, o: &Value) {
        let page = s(o, "page").to_string();
        match s(o, "event") {
            "record" => {
                let mut g = self.st.lock().await; let b = g.teach.get(&page);
                if b.recording() {
                    let mut nb = b.add(&o["step"]);
                    let full = nb.steps.len() >= teach::MAX_STEPS;
                    if full { nb = nb.stop(); }
                    self.draft_add(&page, &nb.last());
                    self.set_teach(&mut g, nb).await;
                    drop(g);
                    if full { self.br.ask(&page, "record", &json!({"on":false})).await; }
                }
            }
            "shield-click" => { let mut g = self.st.lock().await; self.person_drives(&mut g, &page).await; }
            // input in the page itself (a wheel in the embedded browser reaches no client): the person's while they have it, else the agent's own
            "activity" => { let g = self.st.lock().await; self.touch(&g, &page); }
            _ => {}
        }
    }
    pub async fn tick(&self, now: u64) {
        let stopped: Vec<String> = { let mut g = self.st.lock().await; let ex = g.teach.expired(now); for bot in &ex { let nb = g.teach.get(bot).stop(); self.set_teach(&mut g, nb).await; } ex };
        // the helper is asked with the lock dropped: a stuck helper holds nothing else up
        for bot in stopped { self.br.ask(&bot, "record", &json!({"on":false})).await; }
    }

    // ---- the pause answer (the agents lane calls this when the ask is answered) ----
    pub(crate) fn cancel_pauses(&self, thread: Option<&str>) {
        self.waiters.lock().unwrap().retain(|_, (th, _)| thread.is_some_and(|t| t != th));
    }
    pub async fn answered(&self, ask: &str, answer: &str) -> bool {
        let w = self.waiters.lock().unwrap().remove(ask); match w { Some((_, tx)) => { let _ = tx.send(answer.to_string()); true } None => false }
    }
    /// The page goes back to the agent, behind the person's queued input, with no message: whoever waits for it goes on by itself.
    /// `idle`: only if the person has still not touched it for that long.
    async fn release(self: &Arc<Self>, bot: &str, idle: Option<Duration>) {
        if self.st.lock().await.teach.get(bot).drive != "takeover" { return }
        let sender = self.queues.lock().unwrap().get(bot).cloned();
        if let Some(sender) = sender {
            let (done, rx) = oneshot::channel();
            if sender.send(Input::HandBack { wake: false, idle, done }).await.is_ok() && rx.await.is_ok() { return }
        }
        let mut g = self.st.lock().await;
        let b = g.teach.get(bot);
        if b.drive == "takeover" && idle.map_or(true, |i| self.idle_for(bot, i)) { self.set_teach(&mut g, b.handback()).await; }
    }

    pub async fn task_block(&self, owner: &str) -> String {
        if !Self::safe(owner) { return String::new() }
        // The startup fold and each successful save/delete refresh the task index.
        // Avoid scanning unrelated events on every prompt and tools/list request.
        if self.fold.lock().unwrap_or_else(|e| e.into_inner()).seen == 0 { self.sync().await; }
        let mut rows: Vec<_> = self.fold.lock().unwrap_or_else(|e| e.into_inner()).tasks.iter().filter(|((id, _), _)| id == owner)
            .map(|((_, slug), js)| (slug.clone(), js.clone())).collect();
        rows.sort();
        teach::block(&rows)
    }

    // ---- the task_* tools ----
    pub async fn tool(self: &Arc<Self>, thread: &str, name: &str, a: &Value) -> (bool, Value) {
        let owner = browser_owner(&self.hub, thread); let bot = owner.as_str(); let now = now_s(); let fail = |m: &str| (false, json!({"error": m}));
        match name {
            "task_list" => { self.sync().await; let mut rows: Vec<(String, String)> = self.fold.lock().unwrap_or_else(|e| e.into_inner()).tasks.iter().filter(|((b, _), _)| b == bot).map(|((_, sl), j)| (sl.clone(), j.clone())).collect(); rows.sort();
                (true, Value::Array(rows.iter().map(|(sl, j)| match task::read(j) { Some(t) => json!({"slug":sl,"name":t.name,"description":t.description,"params":t.params.iter().map(|p| p.name.clone()).collect::<Vec<_>>()}), None => json!({"slug":sl,"name":sl}) }).collect())) }
            "task_get" => { self.sync().await; match self.fold.lock().unwrap_or_else(|e| e.into_inner()).tasks.get(&(bot.to_string(), task::slug(s(a, "slug")))).and_then(|j| serde_json::from_str::<Value>(j).ok()) { Some(j) => (true, j), None => fail("no such task: task_list shows yours") } }
            "task_save" => {
                let slug = task::slug(if s(a, "slug").trim().is_empty() { s(a, "name") } else { s(a, "slug") });
                let existing = { self.sync().await; self.fold.lock().unwrap_or_else(|e| e.into_inner()).tasks.get(&(bot.to_string(), slug.clone())).cloned() };
                match teach::save(existing.as_deref(), a, now) { Ok((sl, js)) => { self.set_task(bot, &sl, &js, now).await; (true, json!({"ok":true,"slug":sl})) } Err(e) => fail(&e) }
            }
            "task_delete" => { let _ = self.task_rpc(&json!({"bot":bot,"op":"delete","slug":s(a, "slug")})).await; (true, Value::String(format!("deleted {}", task::slug(s(a, "slug"))))) }
            "task_run" => self.run(thread, a, now).await,
            "task_step" => self.step(thread, a, now).await,
            "task_pause" => self.pause(thread, a, now).await,
            "task_end" => self.end(thread, a, now).await,
            _ => fail("unknown tool"),
        }
    }
    pub(crate) fn run_dir(&self, bot: &str, run: &str) -> PathBuf { crate::bots::relocate::root(&self.hub.cfg.home).join(bot).join(teach::run_dir(run)) }
    async fn run(&self, thread: &str, a: &Value, now: u64) -> (bool, Value) {
        let owner = browser_owner(&self.hub, thread); let bot = owner.as_str(); let slug = task::slug(s(a, "slug")); let fail = |m: &str| (false, json!({"error": m}));
        if !Self::safe(bot) { return fail("no bot") }
        let js = { self.sync().await; self.fold.lock().unwrap_or_else(|e| e.into_inner()).tasks.get(&(bot.to_string(), slug.clone())).cloned() };
        let Some(js) = js else { return fail("no such task: task_list shows yours") };
        let Some(t) = task::read(&js) else { return fail("that task is damaged: save it again with task_save") };
        let ps = a.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
        let filled = match task::fill(&t, &ps) { Ok(f) => f, Err(e) => return fail(&e) };
        let run = teach::run_id(&slug, now);
        { let mut g = self.st.lock().await; if g.runs.len() >= MAX_RUNS { let old: Vec<String> = g.runs.iter().filter(|(_, r)| matches!(r.state, Run::Ended(_))).map(|(k, _)| k.clone()).collect(); for k in old { g.runs.remove(&k); } }
          if g.runs.len() >= MAX_RUNS { return fail("too many task runs are open") } g.runs.insert(run.clone(), RunRec { bot: bot.into(), slug: slug.clone(), state: Run::Running(0) }); }
        let _ = std::fs::create_dir_all(self.run_dir(bot, &run));
        let _ = self.hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("task:{run}"),"tone":"task","kind":"task","summary":teach::act_text(&slug, &run, "running", 0, "", &[]),"at":now})).await;
        (true, json!({"run": run, "plan": teach::plan(&filled)}))
    }
    async fn step(&self, thread: &str, a: &Value, now: u64) -> (bool, Value) {
        let owner = browser_owner(&self.hub, thread); let bot = owner.as_str(); let run = s(a, "run");
        if !teach::run_ok(run) || !Self::safe(bot) { return (false, json!({"error":"no such run"})) }
        let n = a.get("n").and_then(Value::as_u64).unwrap_or(0); let shot = a.get("shot").and_then(Value::as_bool).unwrap_or(false); let dir = self.run_dir(bot, run); let _ = std::fs::create_dir_all(&dir);
        append(&dir.join("log.jsonl"), &json!({"n":n,"ok":a.get("ok").and_then(Value::as_bool).unwrap_or(true),"note":s(a, "note").chars().take(500).collect::<String>(),"shot": if shot { teach::step_file(n) } else { String::new() },"at":now}).to_string());
        { let mut g = self.st.lock().await; if let Some(r) = g.runs.get_mut(run) { r.state = task::step(&r.state, &In::Advance); } }
        if shot { self.br.ask(bot, "screenshot", &json!({"path": dir.join(teach::step_file(n)).to_string_lossy(), "fullPage": false})).await; }
        (true, json!({"ok":true,"shot": if shot { format!("/bots/{bot}/tasks/shot?run={run}&f={}", teach::step_file(n)) } else { String::new() }}))
    }
    async fn pause(self: &Arc<Self>, thread: &str, a: &Value, now: u64) -> (bool, Value) {
        let owner = browser_owner(&self.hub, thread); let bot = owner.as_str(); let run = s(a, "run");
        if !teach::run_ok(run) || !Self::safe(bot) { return (false, json!({"error":"no such run"})) }
        let (n, kind, risky) = (a.get("n").and_then(Value::as_u64).unwrap_or(now), if s(a, "kind").is_empty() { "stuck" } else { s(a, "kind") }, a.get("risky").and_then(Value::as_bool).unwrap_or(false));
        let question: String = s(a, "question").chars().take(300).collect(); let dir = self.run_dir(bot, run); let _ = std::fs::create_dir_all(&dir);
        self.br.ask(bot, "screenshot", &json!({"path": dir.join(teach::pause_file(n)).to_string_lossy(), "fullPage": false})).await;
        let publishing = match crate::agents::mcp::publishing().await {
            Ok(guard) => guard,
            Err(e) => return (false, json!({"error":e})),
        };
        let ask = format!("q{now}-{}", self.hub.store.len()); let (tx, rx) = oneshot::channel();
        // parked: at most MAX_WAITERS per thread; the guard takes it out again however this future ends (an agent stopped, its connection gone)
        { let mut w = self.waiters.lock().unwrap(); if w.values().filter(|(t, _)| t == thread).count() >= MAX_WAITERS { return (false, json!({"error":"too many questions are waiting for the person"})) } w.insert(ask.clone(), (thread.to_string(), tx)); }
        let _guard = WaiterGuard { d: self, ask: ask.clone() };
        { let mut g = self.st.lock().await; if let Some(r) = g.runs.get_mut(run) { r.state = task::step(&r.state, &In::Pause { kind: kind.into(), risky }); } }
        // the ask and the thread's pending count go out together (Hub.step's Pend.fix), so the thread reads as waiting on the person
        let pend = self.hub.model().await.threads.get(thread).map_or(0, |t| t.pending) + 1;
        let slug = teach::run_slug(run);
        if self.hub.commit_many(&[json!({"$":"AskOpened","id":ask,"thread":thread,"kind":"browser","tool":"task_pause","detail":teach::pause_detail(bot, run, &slug, n, kind, &question, risky),"options":teach::pause_options(risky),"at":now}),
            json!({"$":"PendingChanged","thread":thread,"count":pend,"at":now})]).await.is_err() { return (false, json!({"error":"could not ask the person"})) }
        drop(publishing);
        crate::agents::mcp::waiting_for_person(&ask);
        let Ok(answer) = rx.await else { return (false, json!({"error":"Task cancelled"})) };
        if answer.is_empty() || answer == "stop" { crate::agents::mcp::dismissed() }
        { let mut g = self.st.lock().await; if let Some(r) = g.runs.get_mut(run) { r.state = task::step(&r.state, &In::Answer(answer.clone())); } }
        self.release(bot, None).await; // a paused task goes on from its answer: never also wake a second turn
        (true, Value::String(teach::pause_reply(&answer)))
    }
    async fn end(&self, thread: &str, a: &Value, now: u64) -> (bool, Value) {
        let owner = browser_owner(&self.hub, thread); let bot = owner.as_str(); let run = s(a, "run");
        if !teach::run_ok(run) || !Self::safe(bot) { return (false, json!({"error":"no such run"})) }
        let (status, summary) = (if s(a, "status").is_empty() { "ok" } else { s(a, "status") }, s(a, "summary").to_string()); let dir = self.run_dir(bot, run);
        append(&dir.join("log.jsonl"), &json!({"end":true,"status":status,"summary":summary.chars().take(500).collect::<String>(),"at":now}).to_string());
        // the oldest runs are pruned (the newest KEEP_RUNS stay), then the final Act with the log's length and the pictures
        if let Some(parent) = dir.parent() { prune(parent, KEEP_RUNS) }
        let n = std::fs::read_to_string(dir.join("log.jsonl")).map(|t| t.lines().count() as u64).unwrap_or(0);
        let mut shots: Vec<String> = std::fs::read_dir(&dir).map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|f| f.ends_with(".jpg") && teach::file_ok(f)).collect()).unwrap_or_default(); shots.sort();
        let urls: Vec<String> = shots.iter().map(|f| format!("/bots/{bot}/tasks/shot?run={run}&f={f}")).collect();
        let _ = self.hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("task:{run}.end"),"tone":"task","kind":"task","summary":teach::act_text(&teach::run_slug(run), run, status, n, &summary, &urls),"at":now})).await;
        { let mut g = self.st.lock().await; if let Some(r) = g.runs.get_mut(run) { r.state = task::step(&r.state, &In::Finish(status.into())); } }
        (true, Value::String("run ended".into()))
    }
}
/// Takes a parked pause out when the tool's future ends or is dropped.
struct WaiterGuard<'a> { d: &'a Driver, ask: String }
impl Drop for WaiterGuard<'_> { fn drop(&mut self) { self.d.waiters.lock().unwrap().remove(&self.ask); } }
fn append(path: &std::path::Path, line: &str) { if let Some(d) = path.parent() { let _ = std::fs::create_dir_all(d); } if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) { use std::io::Write; let _ = writeln!(f, "{line}"); } }
/// Keep the newest `keep` entries of a folder (by modification time); remove the rest.
fn prune(dir: &std::path::Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut es: Vec<(std::time::SystemTime, PathBuf)> = rd.filter_map(|e| e.ok()).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect(); es.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in es.into_iter().skip(keep) { let _ = std::fs::remove_dir_all(p); }
}

fn media_err(status: &'static str, msg: &str) -> HttpReply {
    HttpReply {
        status,
        ctype: "text/plain; charset=utf-8".into(),
        extra: format!("Cache-Control: private, no-store\r\n{}", crate::files::serve::MEDIA_SECURITY_HEADERS),
        body: msg.as_bytes().to_vec(),
    }
}

/// GET /bots/<id>/tasks/shot?run=<run>&n=<n> (or &f=<file>): a picture of a task run (a pause's, or a step's), only from that bot's own tasks folder; the
/// bot, run and file names are plain (no / or ..). None: not this route. The hub already checked the pairing token.
pub async fn tasks_http(hub: &Arc<Hub>, req: &Req) -> Option<HttpReply> {
    let route = req.route(); let rest = route.strip_prefix("/bots/")?;
    if let Some(owner) = rest.strip_suffix("/screen.jpg") { return Some(screen(hub, owner).await) }
    let bot = rest.strip_suffix("/tasks/shot")?;
    let nf = || Some(media_err("404 Not Found", "no such picture"));
    let (run, f) = (crate::files::fm::from_uri(&req.param("run")), crate::files::fm::from_uri(&req.param("f")));
    let file = if f.is_empty() { teach::pause_file(req.param("n").parse().unwrap_or(0)) } else { f };
    if !teach::part_ok(bot, false) || !teach::run_ok(&run) || !teach::file_ok(&file) { return nf() }
    let path = crate::bots::relocate::root(&hub.cfg.home).join(bot).join(teach::run_dir(&run)).join(&file);
    match tokio::task::spawn_blocking(move || { let m = std::fs::metadata(&path).ok()?; if m.len() > 8 << 20 { return None } std::fs::read(&path).ok() }).await.ok().flatten() {
        Some(b) => Some(HttpReply { status: "200 OK", ctype: (if file.ends_with(".png") { "image/png" } else { "image/jpeg" }).into(), extra: format!("Cache-Control: private, no-cache\r\n{}", crate::files::serve::MEDIA_SECURITY_HEADERS), body: b }), None => nf(),
    }
}
/// Decode `%7E`/`%7e` in a browser owner path segment so far owners (`<link>~<id>`) work whether raw or percent-encoded.
pub(crate) fn decode_owner(raw: &str) -> String { raw.replace("%7E", "~").replace("%7e", "~") }

fn shot_path(hub: &Hub, owner: &str) -> PathBuf {
    let file: String = owner.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    hub.cfg.home.join("shots").join(format!("{file}.jpg"))
}
/// The page's newest picture as it is on disk now.
pub(crate) async fn shot_file(hub: &Hub, owner: &str) -> Option<Vec<u8>> {
    let path = shot_path(hub, owner);
    tokio::task::spawn_blocking(move || { let m = std::fs::metadata(&path).ok()?; if m.len() > 8 << 20 { return None } std::fs::read(&path).ok() }).await.ok().flatten()
}
pub(crate) async fn screen_bytes(hub: &Arc<Hub>, owner: &str) -> Option<Vec<u8>> {
    let path = shot_path(hub, owner);
    // this request is the viewer's lease (no request, no frames); the first one waits briefly for the frame the lease makes
    if let Some(b) = super::browser::get(hub) { b.watch(owner).await; }
    for _ in 0..20 { if path.exists() { break } tokio::time::sleep(std::time::Duration::from_millis(100)).await; }
    shot_file(hub, owner).await
}

/// `/far/rpc` `browser.screen {bot}` on the owning hub: leases the screencast, records the remote watcher for 0-RTT `browser_shot` pushes,
/// and returns the newest JPEG frame (base64) alongside the page's latest `tabs` and `drive` metadata.
pub async fn far_screen(hub: &Arc<Hub>, link: &str, bot: &str) -> Value {
    use base64::Engine;
    if !teach::part_ok(bot, false) || !hub.model().await.threads.contains_key(bot) {
        return json!({"t":"reply","ok":false,"error":"unknown browser owner"});
    }
    let (tabs, drive) = if let Some(b) = super::browser::get(hub) {
        b.note_far_watcher(bot, link).await;
        (b.tabs_of(bot).await.unwrap_or_default(), b.drive_of(bot).await)
    } else { (String::new(), String::new()) };
    match screen_bytes(hub, bot).await {
        Some(bytes) => {
            let tabs = if tabs.is_empty() { match super::browser::get(hub) { Some(b) => b.tabs_of(bot).await.unwrap_or_default(), None => String::new() } } else { tabs };
            json!({"t":"reply","ok":true,"result":{"jpeg": base64::engine::general_purpose::STANDARD.encode(bytes), "tabs": tabs, "drive": drive}})
        }
        None => json!({"t":"reply","ok":false,"error":"no screen yet","result":{"tabs": tabs, "drive": drive}}),
    }
}

/// `/far/rpc` `browser.download.get {id}` on the owning hub: returns the kept download bytes as base64.
pub async fn far_download_get(hub: &Arc<Hub>, id: &str) -> Value {
    if id.is_empty() { return json!({"t":"reply","ok":false,"error":"missing download id"}); }
    let Some(b) = super::browser::get(hub) else { return json!({"t":"reply","ok":false,"error":"no browser"}); };
    match b.download_far_payload(id).await {
        Ok((name, data, bytes)) => json!({"t":"reply","ok":true,"result":{"name":name,"data":data,"bytes":bytes}}),
        Err(e) => json!({"t":"reply","ok":false,"error":e}),
    }
}

/// `/far/rpc` `browser.download` announcement received on a paired hub: rewrites `bot` and `id` under `<link>~...` and forwards to local clients.
pub fn far_download_event(hub: &Arc<Hub>, link: &str, p: &Value) -> Value {
    let bot = p["bot"].as_str().unwrap_or("");
    if bot.is_empty() || crate::net::far::is(bot) || !teach::part_ok(bot, false) {
        return json!({"t":"reply","ok":true});
    }
    let far_bot = crate::net::far::id(link, bot);
    let name = p["name"].as_str().unwrap_or("download");
    if let Some(err) = p["error"].as_str().filter(|e| !e.is_empty()) {
        hub.push_all(&json!({"t":"browser.download","bot":far_bot,"name":name,"error":err}));
    } else if let Some(id) = p["id"].as_str().filter(|i| !i.is_empty()) {
        let far_id = crate::net::far::id(link, id);
        let bytes = p["bytes"].as_u64().unwrap_or(0);
        hub.push_all(&json!({"t":"browser.download","bot":far_bot,"id":far_id,"name":name,"bytes":bytes,"url":p["url"]}));
    }
    json!({"t":"reply","ok":true})
}

/// GET /bots/<id>/screen.jpg: the page's newest browser frame as the helper wrote it (`<home>/shots/<owner>.jpg`; an owner's file name keeps [A-Za-z0-9_-], the
/// rest becomes '_'), never cached. For a far owner (`<link>~<id>`), proxies `browser.screen` from the owning machine.
/// The Browser tab of every client shows it, a new one announced by `{"t":"shot","bot":<owner>,"n":N}`. 404 "no screen yet".
/// With `?newer=N&c=<asker>` it is a question held until there is a newer picture (shots.rs, answered before this).
async fn screen(hub: &Arc<Hub>, owner: &str) -> HttpReply {
    use base64::Engine;
    let owner = decode_owner(owner);
    if crate::net::far::is(&owner) {
        let link = crate::net::far::link(&owner);
        let local = crate::net::far::local(&owner);
        if link.is_empty() || !teach::part_ok(&local, false) { return media_err("404 Not Found", "no such bot") }
        let (code, body) = match tokio::time::timeout(std::time::Duration::from_secs(4), hub.far_raw(&link, "browser.screen", &json!({"bot": local}))).await {
            Ok(r) => r,
            Err(_) => return media_err("504 Gateway Timeout", "remote hub unreachable"),
        };
        if code != 200 {
            return match code {
                502 => media_err("502 Bad Gateway", "remote hub unreachable"),
                504 => media_err("504 Gateway Timeout", "remote hub unreachable"),
                0 | 503 => media_err("503 Service Unavailable", "remote hub offline"),
                _ => media_err("404 Not Found", "no screen yet"),
            };
        }
        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        if let Some(tabs) = v["result"]["tabs"].as_str() {
            let _ = hub.set_info(&format!("browser.tabs.{owner}"), tabs).await;
        }
        if let Some(drive) = v["result"]["drive"].as_str() {
            if matches!(drive, "" | "takeover" | "teach") {
                let _ = hub.set_info(&format!("drive.{owner}"), drive).await;
            }
        }
        if v["ok"] == true {
            if let Some(b) = v["result"]["jpeg"].as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()) {
                return HttpReply { status: "200 OK", ctype: "image/jpeg".into(), extra: format!("Cache-Control: private, no-store\r\n{}", crate::files::serve::MEDIA_SECURITY_HEADERS), body: b };
            }
        }
        return media_err("404 Not Found", "no screen yet");
    }
    if !teach::part_ok(&owner, false) { return media_err("404 Not Found", "no such bot") }
    match screen_bytes(hub, &owner).await {
        Some(b) => HttpReply { status: "200 OK", ctype: "image/jpeg".into(), extra: format!("Cache-Control: private, no-store\r\n{}", crate::files::serve::MEDIA_SECURITY_HEADERS), body: b },
        None => media_err("404 Not Found", "no screen yet"),
    }
}
/// The one "/bots" route this lane serves. The bots lane's own `/bots` handler replaces this one and must call `tasks_http` first.
struct BotsHttp;
impl HttpHandler for BotsHttp {
    fn routes(&self) -> &'static [&'static str] { &["/bots"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> { Box::pin(async move { match tasks_http(hub, req).await { Some(r) => r, None => HttpReply::text("404 Not Found", "not found") } }) }
}

struct Rpc(Arc<Driver>);
impl RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] { &["bots.browser", "bots.teach", "bots.task"] }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            match method {
                "bots.browser" => match self.0.browser(p, who.client, &who.gen, id).await { Some(Ok(v)) => ok_result(id, v), Some(Err(e)) => err(id, &e), None => vec![] },
                "bots.teach" => match self.0.teach(p).await { Ok(_) => ok(id), Err(e) => err(id, &e) },
                _ => match self.0.task_rpc(p).await { Ok(_) => ok(id), Err(e) => err(id, &e) },
            }
        })
    }
}

#[cfg(test)]
mod tests;
