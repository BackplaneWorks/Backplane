//! The browser helper driver: one `backplane-browser` process, started on the first
//! request, spoken to in JSON lines, one persistent Chrome profile at <home>/browser-profile and every page's JPEG frames in <home>/shots.
//! Pages are keyed by an owner (the thread's id here; a bot's id once the bots lane has bots), so each thread's preview_* tools drive a page of their
//! own. The `preview_*` MCP tools (op = the name after `preview_`), `browser.close` (thread.delete closes the thread's page), the helper's frame
//! events (`{"t":"shot","bot":<owner>,"n":N}` to every client) and the take-over rule (while the person drives, the agent's calls wait for the page, are refused
//! after TURN_WAIT and never reach the helper; set by the teach driver through `set_drive`).
//! Bounded: at most MAX_PENDING calls in flight (more answer "busy"), a call waits at most CALL_TIMEOUT, helper lines over MAX_LINE are skipped
//! without being kept (a reply that long fails its call when its id leads the line; otherwise that call waits out CALL_TIMEOUT), the helper's input
//! queue holds 64 lines, at most MAX_OWNERS page owners are remembered. A hub on a copied log (BACKPLANE_COPY=1) starts no helper (its pages and tasks name real sites).
use crate::hub::Hub;
use serde_json::{json, Map, Value};
use std::{collections::HashMap, path::PathBuf, process::Stdio, sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, Arc, OnceLock}, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, sync::{mpsc, oneshot, watch, Mutex}};

pub const MAX_PENDING: usize = 64;
pub const CALL_TIMEOUT: Duration = Duration::from_secs(75);
pub const MAX_LINE: usize = 16 << 20;
pub const MAX_OWNERS: usize = 1024;
/// Pages kept in the info after their helper went away: the info holds 256 keys, for everything the hub says.
pub const MAX_PARKED: usize = 32;
/// Default idle timeout before `backplane-browser` (and its Chrome tree) is shut down when unused (15 minutes).
/// Overridable via `BACKPLANE_BROWSER_IDLE_SECS` (`0` disables idle reaping).
pub const DEFAULT_IDLE_SECS: u64 = 900;
const ACTIVE_WATCH_GRACE: Duration = Duration::from_secs(10);
/// How long an agent's call waits for a page the person has taken over before it is refused.
pub const TURN_WAIT: Duration = Duration::from_secs(45);
/// Teach.refusal: the page is taken over.
pub const REFUSAL: &str = "The person is using the browser. It is yours again 20 seconds after they stop, or as soon as they write or answer in this thread. Call again to go on waiting.";
/// The page is being taught: it ends when the person saves or discards the recording.
pub const REFUSAL_TEACH: &str = "The person is teaching a task in the browser. It is yours again when they finish the recording.";
const NO_HELPER: &str = "the Backplane browser could not start: no backplane-browser helper next to the hub, in ~/.local/share/backplane or on PATH (set BACKPLANE_BROWSER=/path, or build it with scripts/build-browser.sh)";

#[derive(Default)]
struct St { input: Option<mpsc::Sender<String>>, pid: Option<u32>, exited: Option<watch::Receiver<bool>>, last_active: Option<std::time::Instant>, pending: HashMap<u64, oneshot::Sender<String>>, next: u64, gen: u64, drive: HashMap<String, String>, tabs: HashMap<String, String>, /** each owner's last http(s) address: what its page opens again after a helper that went away */ last: HashMap<String, String>, /** when an agent last showed its owner's page (preview_open, preview_navigate), ms: `shown` in the tabs info */ shown: HashMap<String, u64>, /** the owners whose page is said to be parked, oldest first */ parked: std::collections::VecDeque<String>, cast: HashMap<String, std::time::Instant>, far_watchers: HashMap<(String, String), (std::time::Instant, Option<std::time::Instant>)>, downloads: Vec<(String, PathBuf, String)> }
pub struct Browser { hub: Arc<Hub>, st: Mutex<St>, exe: Option<PathBuf>, events: tokio::sync::broadcast::Sender<Value>, idle_ms: AtomicU64, /** the driver of some page changed */ drove: tokio::sync::Notify, pub(crate) shots: Arc<super::shots::Shots> }

static BROWSERS: OnceLock<std::sync::Mutex<HashMap<PathBuf, Arc<Browser>>>> = OnceLock::new();
static STOPPED: AtomicBool = AtomicBool::new(false);
pub fn get(hub: &Hub) -> Option<Arc<Browser>> { BROWSERS.get()?.lock().unwrap().get(&hub.cfg.home).cloned() }

/// Parses `BACKPLANE_BROWSER_IDLE_SECS` into an optional idle duration (`0` disables idle reaping).
pub(crate) fn idle_timeout_from(env_secs: Option<&str>) -> Option<Duration> {
    let secs = env_secs.and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(DEFAULT_IDLE_SECS);
    (secs > 0).then(|| Duration::from_secs(secs))
}

fn default_idle_ms() -> u64 {
    idle_timeout_from(std::env::var("BACKPLANE_BROWSER_IDLE_SECS").ok().as_deref()).map_or(0, |d| d.as_millis() as u64)
}

/// Prevents new browser helpers from spawning during hub shutdown and closes active stdin channels so helpers begin exiting immediately.
/// Each helper's process group is registered via `agents::proc::watch_group` and terminated in parallel by `agents::proc::shutdown_all()`.
pub fn begin_shutdown() {
    STOPPED.store(true, Relaxed);
    let bs: Vec<Arc<Browser>> = BROWSERS.get().map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect()).unwrap_or_default();
    for b in bs {
        if let Ok(mut st) = b.st.try_lock() {
            st.input = None;
            st.last_active = None;
            for (_, tx) in st.pending.drain() { let _ = tx.send(fail("the browser stopped")); }
        }
    }
}

/// BACKPLANE_BROWSER, else `backplane-browser` beside the hub's binary.
fn helper_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("BACKPLANE_BROWSER") { if !p.is_empty() { return Some(PathBuf::from(p)) } }
    // beside the hub; else the installed one (a dev build ships only the hub and the window); else on PATH
    let name = format!("backplane-browser{}", std::env::consts::EXE_SUFFIX);   // Windows: the .exe
    if let Some(beside) = crate::plat::helper("backplane-browser") { return Some(beside) }
    if let Some(h) = std::env::var_os("HOME") { let p = PathBuf::from(h).join(".local/share/backplane/backplane-browser"); if p.exists() { return Some(p) } }
    std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join(&name)).find(|p| p.is_file()))
}
pub fn fail(m: &str) -> String { json!({"ok":false,"error":m}).to_string() }

const MAX_DOWNLOAD: u64 = 2 << 30;
const MAX_FAR_DOWNLOAD: u64 = 16 << 20;
const DOWNLOADS_KEPT: usize = 32;
/// GET /browser-download?id=: a person's download from the Browser tab (`take_download`), for a window to save in its Downloads. Behind the hub's credential.
/// Supports both local download ids and paired-hub far download ids (`<link>~<id>`).
struct Downloads;
impl crate::api::HttpHandler for Downloads {
    fn routes(&self) -> &'static [&'static str] { &["/browser-download"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a crate::auth::Req) -> crate::api::Fut<'a, crate::api::HttpReply> {
        Box::pin(async move {
            let id = crate::term::driver::decode_owner(&req.param("id"));
            if crate::net::far::is(&id) {
                use base64::Engine;
                let link = crate::net::far::link(&id);
                let local = crate::net::far::local(&id);
                if link.is_empty() || local.is_empty() { return crate::api::HttpReply::text("404 Not Found", "no such download") }
                let (code, body) = hub.far_raw(&link, "browser.download.get", &json!({"id": local})).await;
                if code != 200 { return crate::api::HttpReply::text("404 Not Found", "no such download") }
                let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                if v["ok"] != true { return crate::api::HttpReply::text("404 Not Found", v["error"].as_str().unwrap_or("no such download")) }
                let name = v["result"]["name"].as_str().unwrap_or("download");
                let Some(bytes) = v["result"]["data"].as_str().and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok()) else {
                    return crate::api::HttpReply::text("502 Bad Gateway", "invalid download payload");
                };
                let quoted: String = name.chars().filter(|c| *c != '"' && !c.is_control()).collect();
                return crate::api::HttpReply {
                    status: "200 OK",
                    ctype: "application/octet-stream".into(),
                    extra: format!("Cache-Control: private, no-store\r\nContent-Disposition: attachment; filename=\"{quoted}\"\r\n"),
                    body: bytes,
                };
            }
            let Some(b) = get(hub) else { return crate::api::HttpReply::text("404 Not Found", "no browser") };
            let Some((p, name)) = b.download_path(&id).await else { return crate::api::HttpReply::text("404 Not Found", "no such download") };
            let quoted: String = name.chars().filter(|c| *c != '"' && !c.is_control()).collect();
            let p2 = p.to_string_lossy().into_owned();
            let mut r = tokio::task::spawn_blocking(move || crate::files::serve::send(&p2, "application/octet-stream", "")).await.unwrap_or_else(|_| crate::api::HttpReply::text("500 Internal Server Error", "send failed"));
            r.extra = format!("{}Content-Disposition: attachment; filename=\"{quoted}\"\r\n", r.extra); r
        })
    }
}
pub fn start(hub: &Arc<Hub>) {
    hub.register_http(Arc::new(Downloads));
    let b = Arc::new(Browser { hub: hub.clone(), st: Mutex::new(St::default()), exe: helper_path(), events: tokio::sync::broadcast::channel(256).0, idle_ms: AtomicU64::new(default_idle_ms()), drove: Default::default(), shots: Arc::default() });
    BROWSERS.get_or_init(Default::default).lock().unwrap().insert(hub.cfg.home.clone(), b.clone());
    hub.register_rpc(Arc::new(Close(b.clone())));
    super::driver::start(hub, b);
}

/// The request's arguments with "page" set to this owner. Tool arguments cannot reach another owner's page, claim to be the person, or
/// choose the op or the id (`id` picks the pending slot a reply goes to; `op`, and for an agent `type`/`method` the helper falls back to, pick what
/// runs). The hub's own calls (the person's mouse events carry a `type`) keep `type` and `method`; `op` is always set, so they pick nothing.
pub fn paged(owner: &str, args: &Value, agent: bool) -> Map<String, Value> {
    let mut m: Map<String, Value> = args.as_object().map(|o| o.iter().filter(|(k, _)| !(matches!(k.as_str(), "page" | "__desktopActor" | "id" | "op") || (agent && matches!(k.as_str(), "type" | "method")))).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    m.insert("page".into(), owner.into()); m
}

impl Browser {
    /// The helper's reply line for `op` on `owner`'s page ("" is the shared page).
    pub async fn ask(self: &Arc<Self>, owner: &str, op: &str, args: &Value) -> String { self.ask_as(owner, op, args, false).await }
    /// `agent`: the call is an agent's, and is refused (never sent) if the person has the page now: checked under the same lock that sends it.
    pub async fn ask_as(self: &Arc<Self>, owner: &str, op: &str, args: &Value, agent: bool) -> String {
        if crate::copy::on() { return fail(&crate::copy::refusal("the browser helper")) }
        // an open with no address (an agent's preview_open, a Browser tab with no page yet) shows the owner's last page, else the start page, on
        // a new or blank page; an attach whose tab is an untouched start page takes the last page over (tools/browser `handedOver`)
        let with_home;
        let args = if (op == "open" && args.get("url").and_then(Value::as_str).map_or(true, |u| u.trim().is_empty()))
            || (op == "attach" && args["preferLive"] == true && args["start"] == true) {
            with_home = with_home_url(args, self.landing(owner).await.as_deref()); &with_home
        } else if op == "attach" {
            let last = self.st.lock().await.last.get(owner).cloned();
            with_home = with_home_url(args, last.as_deref()); &with_home
        } else { args };
        // If a previous helper is still exiting after an idle reap or stop, wait OUTSIDE `self.st` so the dying helper's
        // stdout reader can never block on `st` in `me.line()`, and Chrome releases its profile SingletonLock before respawning.
        let prev_exit = {
            let st = self.st.lock().await;
            if st.input.is_none() { st.exited.as_ref().filter(|rx| !*rx.borrow()).cloned() } else { None }
        };
        if let Some(mut rx) = prev_exit {
            let _ = tokio::time::timeout(Duration::from_secs(3), rx.wait_for(|&done| done)).await;
        }
        let (id, rx) = {
            let mut st = self.st.lock().await;
            if agent { match st.drive.get(owner).map_or("", String::as_str) { "" => {} "teach" => return fail(REFUSAL_TEACH), _ => return fail(REFUSAL) } }
            if st.pending.len() >= MAX_PENDING { return fail("the browser is busy: too many calls are waiting") }
            if st.input.is_none() { match self.spawn(&mut st).await { Some(i) => st.input = Some(i), None => return fail(NO_HELPER) } }
            st.last_active = Some(std::time::Instant::now());
            st.next += 1; let id = st.next; let (tx, rx) = oneshot::channel(); st.pending.insert(id, tx);
            let mut o = Map::new(); o.insert("id".into(), id.into()); o.insert("op".into(), op.into()); for (k, v) in paged(owner, args, agent) { o.insert(k, v); }
            let line = Value::Object(o).to_string();
            if st.input.as_ref().unwrap().try_send(line).is_err() { st.pending.remove(&id); st.input = None; return fail("the browser is busy") }
            (id, rx)
        };
        match tokio::time::timeout(CALL_TIMEOUT, rx).await {
            Ok(Ok(line)) => line,
            Ok(Err(_)) => fail("the browser stopped"),
            Err(_) => { self.st.lock().await.pending.remove(&id); fail("the browser did not answer in time") }
        }
    }

    /// Whether the browser helper is completely idle (no in-flight calls, no active teach/takeover drive,
    /// no active screencast/remote watcher, and elapsed >= `idle`) and safe to reap.
    fn can_reap_idle(st: &St, now: std::time::Instant, idle: Duration) -> bool {
        st.input.is_some()
            && st.pending.is_empty()
            && st.drive.values().all(|m| m.is_empty())
            && st.cast.values().all(|t| now.saturating_duration_since(*t) >= ACTIVE_WATCH_GRACE)
            && st.far_watchers.values().all(|(seen, _)| now.saturating_duration_since(*seen) >= ACTIVE_WATCH_GRACE)
            && st.last_active.is_some_and(|t| now.saturating_duration_since(t) >= idle)
    }

    /// Every client (and the paired machines) is told an owner's tabs, "" for none.
    async fn tell_tabs(&self, page: &str, tabs: &str) {
        if !self.hub.set_info(&format!("browser.tabs.{page}"), tabs).await { eprintln!("term: info browser.tabs.{page} refused (bounded)") }
        if !page.is_empty() && !crate::net::far::is(page) {
            let (hub, ann) = (self.hub.clone(), json!({"bot": page, "tabs": tabs}));
            tokio::spawn(async move { hub.far_announce("browser.tabs", &ann).await });
        }
    }
    /// The helper is gone, and its pages with it. One an agent showed stays known (`parked`): the person asked to act on it still finds it, and
    /// opening it loads its address again (`last`).
    async fn clear_tabs_info(&self, cleared: Vec<(String, String)>) {
        for (page, tabs) in cleared {
            let tabs = parked(&tabs);
            let gone = if tabs.is_empty() { None } else {
                let mut st = self.st.lock().await;
                st.parked.retain(|p| *p != page); st.parked.push_back(page.clone());
                if st.parked.len() > MAX_PARKED { st.parked.pop_front() } else { None }
            };
            if let Some(old) = gone { self.tell_tabs(&old, "").await }
            self.tell_tabs(&page, &tabs).await
        }
    }
    /// The owner had a web page and has none in the helper now (a new helper, or the first since its page was parked).
    async fn asleep(&self, owner: &str) -> bool {
        let st = self.st.lock().await;
        let none = |t: &String| serde_json::from_str::<Value>(t).is_ok_and(|t| t["tabs"].as_array().is_none_or(Vec::is_empty));
        st.last.contains_key(owner) && st.tabs.get(owner).is_none_or(none) && st.drive.get(owner).is_none_or(|m| m.is_empty())
    }
    /// An agent shows its owner's page: the tabs info says when (`shown`), so that a window that comes to the thread later opens its Browser too.
    pub(crate) async fn note_shown(&self, owner: &str) {
        let tabs = {
            let mut st = self.st.lock().await;
            if st.drive.get(owner).is_some_and(|m| !m.is_empty()) { return } // the person has the page: the call is refused, and shows nothing
            let n = st.shown.get(owner).map_or(0, |n| n + 1).max(crate::hub::now_ms());
            if !st.shown.contains_key(owner) && st.shown.len() >= MAX_OWNERS { return }
            st.shown.insert(owner.into(), n);
            let Some(t) = st.tabs.get_mut(owner) else { return }; // its first tabs event carries it
            *t = with_shown(t, n); t.clone()
        };
        self.tell_tabs(owner, &tabs).await;
    }
    /// What a new or blank page of `owner` opens: the page it had, else the start page.
    async fn landing(&self, owner: &str) -> Option<String> {
        let last = self.st.lock().await.last.get(owner).cloned();
        if last.is_some() { last } else { self.home_url().await }
    }

    /// Gracefully stops the running helper (and its Chrome process group).
    /// If `expected_gen` is given, only stops that generation. If `only_if_idle` is given, re-checks `can_reap_idle`
    /// atomically under the same `st` lock so a concurrent `ask_as`/`set_drive`/`watch`/`note_far_watcher` is never killed mid-call.
    /// Keeps the PID registered with `agents::proc::watch_group` until the waiter task reaps `child.wait()` so a hub stop mid-grace still kills it.
    async fn stop_helper_inner(&self, expected_gen: Option<u64>, only_if_idle: Option<Duration>) -> bool {
        let (pid, cleared) = {
            let mut st = self.st.lock().await;
            if expected_gen.is_some_and(|g| st.gen != g) { return false }
            if let Some(idle) = only_if_idle {
                if !Browser::can_reap_idle(&st, std::time::Instant::now(), idle) { return false }
            }
            st.input = None;
            st.last_active = None;
            for (_, tx) in st.pending.drain() { let _ = tx.send(fail("the browser stopped")); }
            let pid = st.pid.take();
            let cleared: Vec<(String, String)> = if pid.is_some() {
                let _ = self.events.send(json!({"event":"helper-exit"}));
                st.tabs.drain().collect()
            } else {
                Vec::new()
            };
            (pid, cleared)
        };
        if !cleared.is_empty() { self.clear_tabs_info(cleared).await; }
        if let Some(p) = pid {
            crate::agents::proc::terminate(p, Duration::from_secs(2));
            return true;
        }
        false
    }

    /// Gracefully stops the running helper (and its Chrome process group). If `expected_gen` is given, only stops that generation.
    #[cfg(all(test, unix))]
    pub async fn stop_helper(&self, expected_gen: Option<u64>) -> bool {
        self.stop_helper_inner(expected_gen, None).await
    }

    #[cfg(all(test, unix))]
    pub(crate) fn set_idle_timeout_for_test(&self, d: Duration) { self.idle_ms.store(d.as_millis() as u64, Relaxed); }

    /// Start the helper and the tasks that read and write it.
    async fn spawn(self: &Arc<Self>, st: &mut St) -> Option<mpsc::Sender<String>> {
        if STOPPED.load(Relaxed) { return None }
        let exe = self.exe.clone()?; let home = &self.hub.cfg.home;
        let _ = std::fs::create_dir_all(home.join("shots"));
        let make = |wrap: Option<Vec<String>>| {
            let mut c = crate::proc::tokio_cmd_in(crate::proc::Kind::Browser, &exe, wrap);
            c.args(["--profile".into(), home.join("browser-profile").to_string_lossy().into_owned(), "--jpeg-dir".into(), home.join("shots").to_string_lossy().into_owned()])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
            // Own process group + PDEATHSIG (Linux) / Job Object (Windows) / reaper (macOS) so `backplane-browser`
            // and all Chromium helper children terminate together on idle reap, hub stop, or crash (#2258).
            crate::plat::proc::agent_group(&mut c);
            c
        };
        let mut child = crate::memscope::spawn(crate::memscope::wrap_helper("browser"), crate::memscope::Evidence::Assume, make).ok()?; // unscoped again when its scope fails
        let (mut stdin, stdout) = (child.stdin.take()?, child.stdout.take()?);
        let pid = child.id().unwrap_or(0);
        if pid > 0 {
            crate::plat::proc::adopt(pid, true);
            crate::agents::proc::watch_group(pid);
        }
        let (exited_tx, exited_rx) = watch::channel(false);
        st.gen += 1; let gen = st.gen;
        st.pid = (pid > 0).then_some(pid);
        st.exited = Some(exited_rx);
        st.last_active = Some(std::time::Instant::now());
        let (tx, mut rx) = mpsc::channel::<String>(64);
        tokio::spawn(async move { while let Some(l) = rx.recv().await { if stdin.write_all(l.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() || stdin.flush().await.is_err() { break } } });
        // Idle reaper: shuts down the helper + Chrome tree after `idle_ms` with no calls, drive, or watchers.
        let idle_ms = self.idle_ms.load(Relaxed);
        if idle_ms > 0 {
            let me_idle = Arc::downgrade(self);
            tokio::spawn(async move {
                let idle = Duration::from_millis(idle_ms);
                let poll = idle.min(Duration::from_secs(30)).max(Duration::from_millis(50));
                loop {
                    tokio::time::sleep(poll).await;
                    let Some(me) = me_idle.upgrade() else { break };
                    let keep_watching = {
                        let st = me.st.lock().await;
                        st.gen == gen && st.input.is_some()
                    };
                    if !keep_watching { break }
                    if me.stop_helper_inner(Some(gen), Some(idle)).await {
                        break;
                    }
                }
            });
        }
        let me = self.clone();
        tokio::spawn(async move {
            let mut rd = BufReader::new(stdout); let mut buf = Vec::new();
            loop {
                buf.clear();
                // a line is read up to MAX_LINE; a longer one is skipped to its end
                let n = match (&mut rd).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf).await { Ok(n) => n, Err(_) => 0 };
                if n == 0 { break }
                if buf.len() > MAX_LINE && buf.last() != Some(&b'\n') {
                    me.too_long(&buf[..256.min(buf.len())]).await; buf.clear();
                    // the rest of the line is dropped as it is read, never kept
                    loop { let (used, done) = match rd.fill_buf().await { Ok(b) if !b.is_empty() => match b.iter().position(|&c| c == b'\n') { Some(i) => (i + 1, true), None => (b.len(), false) }, _ => (0, true) }; rd.consume(used); if done { break } }
                    continue
                }
                if let Ok(line) = std::str::from_utf8(&buf) { me.line(line.trim_end()).await }
            }
            let _ = child.wait().await;
            if pid > 0 {
                crate::plat::proc::kill_group(pid, crate::plat::proc::KILL);
                crate::agents::proc::unwatch_group(pid);
            }
            let _ = exited_tx.send(true);
            let cleared: Vec<(String, String)> = {
                let mut st = me.st.lock().await;
                if st.gen == gen {
                    let notify = st.pid.take().is_some();
                    st.input = None;
                    st.last_active = None;
                    for (_, tx) in st.pending.drain() { let _ = tx.send(fail("the browser stopped")); }
                    if notify { let _ = me.events.send(json!({"event":"helper-exit"})); }
                    st.tabs.drain().collect()
                } else {
                    Vec::new()
                }
            };
            me.clear_tabs_info(cleared).await;
        });
        Some(tx)
    }

    /// A reply too long to keep: if its id leads the line, fail that call at once.
    async fn too_long(&self, head: &[u8]) {
        let h = String::from_utf8_lossy(head); let Some(rest) = h.trim_start().strip_prefix("{\"id\":") else { return };
        if let Ok(id) = rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>() { if let Some(tx) = self.st.lock().await.pending.remove(&id) { let _ = tx.send(fail("the browser's answer was too large")); } }
    }

    /// A line from the helper: a reply (by id), or an event: a page's frame (`shot` to every client), `tabs` (the `browser.tabs.<page>` info),
    /// and record, navigated, load, shield-click, activity, engine to the teach driver.
    pub(crate) async fn line(&self, text: &str) {
        let Ok(o) = serde_json::from_str::<Value>(text) else { return };
        if let Some(ev) = o.get("event").and_then(Value::as_str) {
            let page = o.get("page").and_then(Value::as_str).unwrap_or("");
            match ev {
                "frame" => if o.get("page").is_some() {
                    let n = o.get("n").cloned().unwrap_or(json!(0));
                    self.shots.arrived(page);
                    self.hub.push_all(&json!({"t":"shot","bot":page,"n":n}));
                    let links: Vec<String> = {
                        let mut st = self.st.lock().await;
                        let now = std::time::Instant::now();
                        st.far_watchers.retain(|_, (seen, _)| now.duration_since(*seen) < Duration::from_secs(5));
                        let mut out = Vec::new();
                        for ((p, link), (_, last)) in st.far_watchers.iter_mut() {
                            if p == page && last.map_or(true, |t| now.duration_since(t) >= Duration::from_millis(80)) {
                                *last = Some(now);
                                out.push(link.clone());
                            }
                        }
                        out
                    };
                    for link in links {
                        crate::net::peerws::send_json(&self.hub.cfg.home, &link, &json!({"k":"browser_shot","bot":page,"n":n}));
                    }
                },
                "tabs" => {
                    let (serialized, changed) = {
                        let mut st = self.st.lock().await;
                        let serialized = match st.shown.get(page) { Some(n) => with_shown(&o.to_string(), *n), None => o.to_string() };
                        match active_url(&o) {
                            Some(u) => if st.last.contains_key(page) || st.last.len() < MAX_OWNERS { st.last.insert(page.to_string(), u); },
                            // the person shut its last tab: that page is done with (a desktop that quit takes its own tabs along: they are not)
                            None => if o["tabs"].as_array().is_some_and(Vec::is_empty) && st.drive.get(page).is_some_and(|m| !m.is_empty())
                                && st.tabs.get(page).and_then(|t| serde_json::from_str::<Value>(t).ok()).is_some_and(|t| t["external"] != true) { st.last.remove(page); },
                        }
                        st.parked.retain(|p| p != page);
                        let same = st.tabs.get(page).is_some_and(|prev| prev == &serialized);
                        if st.tabs.contains_key(page) || st.tabs.len() < MAX_OWNERS { st.tabs.insert(page.to_string(), serialized.clone()); }
                        (serialized, !same)
                    };
                    if !self.hub.set_info(&format!("browser.tabs.{page}"), &serialized).await { eprintln!("term: info browser.tabs.{page} refused (bounded)") }
                    if changed && !page.is_empty() && !crate::net::far::is(page) {
                        let (hub, ann) = (self.hub.clone(), json!({"bot": page, "tabs": serialized}));
                        tokio::spawn(async move { hub.far_announce("browser.tabs", &ann).await });
                    }
                }
                "record" | "navigated" | "load" | "shield-click" | "activity" | "engine" => {
                    self.st.lock().await.last_active = Some(std::time::Instant::now());
                    let _ = self.events.send(o.clone());
                }
                "download" => {
                    self.st.lock().await.last_active = Some(std::time::Instant::now());
                    self.take_download(page, &o).await;
                }
                _ => {}
            }
            return
        }
        if let Some(id) = o.get("id").and_then(Value::as_u64) {
            let tx = {
                let mut st = self.st.lock().await;
                st.last_active = Some(std::time::Instant::now());
                st.pending.remove(&id)
            };
            if let Some(tx) = tx { let _ = tx.send(text.to_string()); }
        }
    }

    /// The person's download from the helper (`download`: page, name, path, bytes): the file moves into `<home>/browser-downloads/<id>/`, a window that shows
    /// the page is told (`browser.download`) and fetches it from `/browser-download?id=` into its Downloads. The newest DOWNLOADS_KEPT are kept.
    async fn take_download(&self, page: &str, o: &Value) {
        let name = o.get("name").and_then(Value::as_str).unwrap_or("download").to_string();
        if let Some(e) = o.get("error").and_then(Value::as_str) {
            self.hub.push_all(&json!({"t":"browser.download","bot":page,"name":name,"error":e}));
            if !page.is_empty() && !crate::net::far::is(page) {
                let (hub, ann) = (self.hub.clone(), json!({"bot": page, "name": name, "error": e}));
                tokio::spawn(async move { hub.far_announce("browser.download", &ann).await });
            }
            return;
        }
        let src = PathBuf::from(o.get("path").and_then(Value::as_str).unwrap_or(""));
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = format!("d{}-{}", crate::hub::now_ms(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let url = o["url"].as_str().filter(|s| s.len() < 16384 && s.starts_with("http")).unwrap_or("");
        let safe: String = name.chars().map(|c| if c == '/' || c == '\\' || c.is_control() || c == ':' { '_' } else { c }).collect();
        let dir = self.hub.cfg.home.join("browser-downloads").join(&id); let dest = dir.join(if safe.trim_matches('.').is_empty() { "download".into() } else { safe });
        let moved = std::fs::metadata(&src).map_or(false, |m| m.is_file() && m.len() <= MAX_DOWNLOAD) && std::fs::create_dir_all(&dir).is_ok()
            && (std::fs::rename(&src, &dest).is_ok() || (std::fs::copy(&src, &dest).is_ok() && std::fs::remove_file(&src).map_or(true, |_| true)));
        if !moved {
            let _ = std::fs::remove_dir_all(&dir);
            self.hub.push_all(&json!({"t":"browser.download","bot":page,"name":name,"error":"the download could not be kept"}));
            if !page.is_empty() && !crate::net::far::is(page) {
                let (hub, ann) = (self.hub.clone(), json!({"bot": page, "name": name, "error": "the download could not be kept"}));
                tokio::spawn(async move { hub.far_announce("browser.download", &ann).await });
            }
            return;
        }
        let bytes = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
        { let mut st = self.st.lock().await; st.downloads.push((id.clone(), dest, name.clone()));
          while st.downloads.len() > DOWNLOADS_KEPT { let (_, p, _) = st.downloads.remove(0); if let Some(d) = p.parent() { let _ = std::fs::remove_dir_all(d); } } }
        self.hub.push_all(&json!({"t":"browser.download","bot":page,"id":id,"name":name,"bytes":bytes,"url":url}));
        if !page.is_empty() && !crate::net::far::is(page) {
            let (hub, ann) = (self.hub.clone(), json!({"bot": page, "id": id, "name": name, "bytes": bytes,"url":url}));
            tokio::spawn(async move { hub.far_announce("browser.download", &ann).await });
        }
    }
    pub async fn download_path(&self, id: &str) -> Option<(PathBuf, String)> { self.st.lock().await.downloads.iter().find(|(i, _, _)| i == id).map(|(_, p, n)| (p.clone(), n.clone())) }
    /// Read a kept download as base64 for paired-hub `/far/rpc` `browser.download.get`, bounded by `MAX_FAR_DOWNLOAD`.
    pub async fn download_far_payload(&self, id: &str) -> Result<(String, String, u64), String> {
        use base64::Engine;
        let Some((path, name)) = self.download_path(id).await else { return Err("no such download".into()) };
        let res = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
            let m = std::fs::metadata(&path).map_err(|_| "no such download".to_string())?;
            if m.len() > MAX_FAR_DOWNLOAD { return Err(format!("download exceeds {} MiB remote limit", MAX_FAR_DOWNLOAD >> 20)) }
            std::fs::read(&path).map_err(|_| "download could not be read".to_string())
        }).await.map_err(|_| "download read failed".to_string())??;
        let len = res.len() as u64;
        Ok((name, base64::engine::general_purpose::STANDARD.encode(res), len))
    }

    /// A client that shows this page (a phone with its Browser tab open: `screen.jpg` is its poll) holds a lease: the helper screencasts for a few seconds from the
    /// last request. Without a request nothing is cast and no JPEG is encoded (the native window draws its own page and never asks). At most one `cast` a second per page.
    /// The start page a new or empty page opens (Settings › Browser › Start page), None for a blank one.
    pub async fn home_url(&self) -> Option<String> { crate::settings::browser_start::home(&self.hub.setting(crate::settings::browser_start::KEY).await.unwrap_or_default()) }
    /// Lease `owner`'s page so that its pictures come. False when nobody did in the last LEASE_MS: its newest picture may then be long out of date.
    pub async fn watch(self: &Arc<Self>, owner: &str) -> bool {
        const LEASE_MS: u64 = 2500;
        let watched = { let mut st = self.st.lock().await; let now = std::time::Instant::now();
          st.last_active = Some(now);
          let since = st.cast.get(owner).map(|t| now.duration_since(*t));
          if since.is_some_and(|d| d < Duration::from_secs(1)) { return true }
          if st.cast.len() >= MAX_OWNERS { st.cast.clear() } st.cast.insert(owner.to_string(), now); since.is_some_and(|d| d < Duration::from_millis(LEASE_MS)) };
        let (me, o) = (self.clone(), owner.to_string());
        // a phone's first look at a page that has none yet opens the owner's last page, else the start page (the helper does it once, on a page with no tabs)
        let home = self.landing(owner).await;
        tokio::spawn(async move { let _ = me.ask(&o, "cast", &with_home_url(&json!({"ms": LEASE_MS}), home.as_deref())).await; });
        watched
    }
    #[cfg(test)] pub(crate) async fn leased_ago(&self, owner: &str, ago: Duration) { self.st.lock().await.cast.insert(owner.to_string(), std::time::Instant::now().checked_sub(ago).unwrap()); }
    /// Who drives an owner's page: "" (the agent), "teach" or "takeover" (docs/teach.md `drive.<bot>`).
    /// Past MAX_OWNERS owners a new mode is refused (false) and the caller must not hand the page over; an existing owner's can always change.
    pub async fn set_drive(&self, owner: &str, mode: &str) -> bool {
        let done = self.put_drive(owner, mode).await;
        self.drove.notify_waiters();
        done
    }
    /// Waits, TURN_WAIT at most, until the person no longer has `owner`'s page taken over. A page being taught is not waited for.
    pub async fn wait_turn(&self, owner: &str) {
        let _ = tokio::time::timeout(TURN_WAIT, async {
            loop {
                let changed = self.drove.notified();
                tokio::pin!(changed);
                changed.as_mut().enable(); // before the look, so that a change right after it is not missed
                if self.drive_of(owner).await != "takeover" { return }
                changed.await;
            }
        }).await;
    }
    async fn put_drive(&self, owner: &str, mode: &str) -> bool {
        let mut st = self.st.lock().await;
        st.last_active = Some(std::time::Instant::now());
        if mode.is_empty() { st.drive.remove(owner); true } else if st.drive.contains_key(owner) || st.drive.len() < MAX_OWNERS { st.drive.insert(owner.into(), mode.into()); true } else { false }
    }
    /// Helper events about pages for the teach driver: record, navigated, load, shield-click, activity, engine, helper-exit (tabs also go to clients).
    pub fn events(&self) -> tokio::sync::broadcast::Receiver<Value> { self.events.subscribe() }
    /// Whether the agent may use `owner`'s page now (tests and the teach driver).
    pub async fn agent_drives_ok(&self, owner: &str) -> bool { self.st.lock().await.drive.get(owner).map_or(true, |m| m.is_empty()) }
    /// Current drive state for `owner` ("", "takeover", or "teach").
    pub async fn drive_of(&self, owner: &str) -> String { self.st.lock().await.drive.get(owner).cloned().unwrap_or_default() }
    /// Record a remote linked hub watching `owner`'s browser frames (5 s lease) so `frame` events push 0-RTT `browser_shot` notifications over `/far/ws`.
    pub async fn note_far_watcher(&self, owner: &str, link: &str) {
        if owner.is_empty() || link.is_empty() { return }
        let mut st = self.st.lock().await;
        let now = std::time::Instant::now();
        st.last_active = Some(now);
        st.far_watchers.retain(|_, (seen, _)| now.duration_since(*seen) < Duration::from_secs(5));
        if st.far_watchers.len() < MAX_OWNERS {
            let entry = st.far_watchers.entry((owner.to_string(), link.to_string())).or_insert((now, None));
            entry.0 = now;
        }
    }
    /// The latest `tabs` event of a page (what `browser.tabs.<page>` info carries).
    pub async fn tabs_of(&self, page: &str) -> Option<String> { self.st.lock().await.tabs.get(page).cloned() }
    }

/// The address of a tabs event's active tab, when it is a web page.
fn active_url(tabs: &Value) -> Option<String> {
    let u = tabs["tabs"].as_array()?.iter().find(|t| t["active"] == true)?["url"].as_str()?;
    ((u.starts_with("https://") || u.starts_with("http://")) && u.len() <= 8192).then(|| u.to_string())
}
/// The tabs info with when an agent last showed the page.
fn with_shown(tabs: &str, n: u64) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(tabs) else { return tabs.into() };
    if v.is_object() { v["shown"] = json!(n); }
    v.to_string()
}
/// The tabs info of a page whose helper is gone: that one tab, marked `parked`, when an agent showed it and it is a web page; else "".
fn parked(tabs: &str) -> String {
    let v = serde_json::from_str::<Value>(tabs).unwrap_or_default();
    let (Some(shown), Some(url)) = (v["shown"].as_u64(), active_url(&v)) else { return String::new() };
    let tab = v["tabs"].as_array().and_then(|t| t.iter().find(|t| t["active"] == true)).cloned().unwrap_or_default();
    json!({"event": "tabs", "page": v["page"], "url": url, "tabs": [tab], "shown": shown, "parked": true}).to_string()
}

/// `args` with `homeUrl` set to the start page (left out for a blank one): the helper opens it only on a page that is new or blank.
pub fn with_home_url(args: &Value, home: Option<&str>) -> Value {
    let mut a = args.clone();
    if let (Some(o), Some(h)) = (a.as_object_mut(), home) { o.insert("homeUrl".into(), h.into()); }
    a
}

/// Preview.content: the helper's reply as an MCP result's content blocks: the result as text, a screenshot as an image block; an error is
/// one text block and the call is flagged.
pub fn content(line: &str) -> (bool, Vec<Value>) {
    let o: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    if o.get("ok").and_then(Value::as_bool) != Some(true) { return (false, vec![json!({"type":"text","text":o.get("error").and_then(Value::as_str).unwrap_or("browser error")})]) }
    let mut r = o.get("result").cloned().unwrap_or(Value::Null);
    let shot = r.get("screenshot").cloned().unwrap_or(Value::Null);
    if let Some(m) = r.as_object_mut() { m.remove("screenshot"); }
    let mut blocks = vec![json!({"type":"text","text":r.to_string()})];
    let data = shot.get("data").and_then(Value::as_str).unwrap_or("");
    if !data.is_empty() { blocks.push(json!({"type":"image","data":data,"mimeType":shot.get("mimeType").and_then(Value::as_str).unwrap_or("image/png")})) }
    (true, blocks)
}

/// A `preview_*` tool call by the agent of `thread`: the body is `{"$content":[blocks]}` (see tools.rs).
pub async fn preview(hub: &Arc<Hub>, thread: &str, name: &str, args: &Value) -> (bool, Value) {
    let blocks = |ok: bool, b: Vec<Value>| (ok, json!({ "$content": b }));
    let Some(b) = get(hub) else { return blocks(false, vec![json!({"type":"text","text":"no browser in this Backplane"})]) };
    let owner = super::driver::browser_owner(hub, thread);
    // the person has the page: the call waits for it, and is refused only when they go on for long
    b.wait_turn(&owner).await;
    // preview_open / preview_navigate bring the Browser tab forward in the thread's viewer, as their turn comes (and on paired machines); not while the
    // person still has the page, as the call is refused
    if matches!(name, "preview_open" | "preview_navigate") && b.drive_of(&owner).await.is_empty()
        // (nor in the place of a model the person is looking at)
        && crate::present::viewer::show_waits("browser", "", "", &crate::files::kicad::watch::viewer_state(thread).1).is_none() {
        hub.push_all(&json!({"t":"view","thread":thread,"kind":"browser","path":""}));
        let (h, ann) = (hub.clone(), json!({"thread": thread, "path": "", "kind": "browser"}));
        tokio::spawn(async move { h.far_announce("viewer.show", &ann).await });
    }
    if matches!(name, "preview_open" | "preview_navigate") { b.note_shown(&owner).await }
    // the agent goes on with a page whose helper went away: that page, not a blank one, is what it looks at or clicks in
    else if name != "preview_status" && b.asleep(&owner).await {
        let (ok, bl) = content(&b.ask_as(&owner, "open", &json!({}), true).await); if !ok { return blocks(ok, bl) }
    }
    let line = b.ask_as(&owner, &name[8..], args, true).await;
    let (ok, bl) = content(&line); blocks(ok, bl)
}

struct Close(Arc<Browser>);
impl crate::api::RpcHandler for Close {
    fn methods(&self) -> &'static [&'static str] { &["browser.close"] }
    /// thread.delete closes the thread's page (BotJob.close). No events; a missing helper is fine.
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, _who: &'a crate::api::Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let t = p.get("thread").and_then(Value::as_str).unwrap_or("");
            if !t.is_empty() && self.0.st.lock().await.input.is_some() { let _ = self.0.ask(t, "close", &json!({})).await; }
            self.0.shots.gone(t);
            self.0.set_drive(t, "").await; { let mut st = self.0.st.lock().await; st.tabs.remove(t); st.last.remove(t); st.shown.remove(t); st.parked.retain(|p| p != t); } self.0.hub.set_info(&format!("browser.tabs.{t}"), "").await;
            if !t.is_empty() && !crate::net::far::is(t) {
                let (hub, ann_tabs, ann_drive) = (self.0.hub.clone(), json!({"bot": t, "tabs": ""}), json!({"bot": t, "drive": ""}));
                tokio::spawn(async move {
                    hub.far_announce("browser.tabs", &ann_tabs).await;
                    hub.far_announce("browser.drive", &ann_drive).await;
                });
            }
            vec![json!({"t":"reply","id":id,"ok":true})]
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
