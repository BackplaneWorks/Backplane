//! Browser tab: the hub's newest browser frame for a bot (GET /bots/<id>/screen.jpg, the JPEG the helper wrote), fetched by browser_shots.rs only while the
//! page exists and is shown. A picture is decoded only when its bytes changed, and the page redraws only then, so an idle page costs no repaint.
use gpui::{prelude::*, *};
use super::{browser_shots::{spawn_poller, Asks}, browser_sight::{Sight, HIDDEN}, chrome};
use crate::{i18n::trs, theme};
use std::{cell::Cell, rc::Rc, sync::{atomic::{AtomicBool, Ordering}, Arc}, time::{Duration, Instant}};

pub const POLL_MS: u64 = 700;
pub const MIN_SHOT_GAP_MS: u64 = 66;
pub const MAX_JPEG: u64 = 8 << 20;

/// Whether this Browser tab drives a browser on another machine rather than a local hub beside this window:
/// either connected directly to a non-loopback hub (Tailscale, LAN, Cloud Hub), or viewing a far thread (`<link>~<id>`) on a paired hub.
/// Local embedded CEF only exposes CDP on this machine's loopback, so remote hubs must use the hub's browser directly so agent and user share the same tabs.
pub(crate) fn is_remote_browser(base: &str, owner: &str) -> bool {
    !crate::hubs::is_loopback(base) || owner.contains('~')
}

/// Whether a `bots.browser` `attach` error means the hub could not reach this machine's loopback CEF (e.g. over an SSH port-forward or remote socket).
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
pub(crate) fn is_remote_attach_error(why: &str) -> bool {
    let l = why.to_ascii_lowercase();
    l.contains("only available on the hub's own machine")
        || l.contains("econnrefused")
        || l.contains("connection refused")
        || l.contains("connectionrefused")
        || l.contains("unable to connect")
        || l.contains("connectovercdp")
        || l.contains("fetch failed")
}

/// BGRA RenderImage from JPEG bytes; None when they are not a decodable JPEG.
pub fn decode_jpeg(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    let mut rgba = img.to_rgba8();
    for p in rgba.pixels_mut() { p.0.swap(0, 2); } // gpui's image container holds BGRA
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}

#[cfg_attr(not(feature = "cef"), allow(dead_code))]
pub(crate) fn async_engine_init(windows: bool, external_pump: bool, engine_ready: bool) -> bool { windows && !external_pump && !engine_ready }

#[cfg_attr(not(feature = "cef"), allow(dead_code))]
fn fallback_banner(err: &str) -> (String, String) {
    (format!("embedded browser unavailable: {err}"), format!("Embedded browser unavailable ({err}); showing the hub's frames.")) /* i18n-ok: drawn through trs */
}

#[cfg_attr(not(feature = "cef"), allow(dead_code))]
fn starting_script_reply(op: &str, status: &str, banner: &str) -> serde_json::Value {
    serde_json::json!({
        "ok": op == "report",
        "starting": true,
        "op": op,
        "tabs": 0,
        "status": status,
        "banner": banner,
        "error": if op == "report" { "" } else { "CEF starting" }, // i18n-ok: an e2e answer
    })
}

/// Whether a `404` on `/bots/<owner>/screen.jpg` should ask the hub to open the browser page:
/// immediately on the first poll or right after a hub disconnect/error, otherwise at most once every 5 s.
pub(super) fn should_request_open(disconnected: bool, opened: Option<Instant>, now: Instant) -> bool {
    disconnected || opened.map_or(true, |t| now.saturating_duration_since(t) > Duration::from_secs(5))
}

pub struct BrowserPage { pub tools: Entity<super::browser_tools::BrowserTools>, pub header_owner: Option<WeakEntity<crate::Backplane>>, #[cfg(feature = "cef")] pub cef: Option<Entity<super::cef_page::CefPage>>, cef_starting: bool, #[cfg(feature = "cef")] cef_hub: tokio::sync::mpsc::Sender<crate::hub::Command>, #[cfg(feature = "cef")] cef_owner: String, #[cfg(feature = "cef")] cef_start_url: Option<String>, #[cfg(feature = "cef")] cef_heard: String, #[cfg(feature = "cef")] cef_tx: Option<async_channel::Sender<super::browser_shots::Msg>>, #[cfg(feature = "cef")] poller_rx: Option<std::sync::mpsc::Receiver<()>>, pub(super) bar: Bar, banner: String, pub light: bool, open_error: Option<String>, opening_since: Instant, image: Option<Arc<RenderImage>>, retired: Vec<Arc<RenderImage>>, pub status: String, stop: Arc<AtomicBool>, visible: Arc<AtomicBool>, asks: Arc<Asks>, wake: std::sync::mpsc::SyncSender<()>, hub_at: (String, String), sight: Sight, /// the window is said to be hidden (for the mouse, without a look at the page)
    hidden: Rc<Cell<bool>>, /// the window that the page listens to
    seen_in: Option<(WindowId, [Subscription; 3])> }
/// (status, body) of a whole HTTP/1.1 response, de-chunked when it says so.
pub fn parse_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    /* i18n-ok: a protocol diagnostic */ let at = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no answer")?;
    let head = String::from_utf8_lossy(&raw[..at]).to_string(); let body = &raw[at + 4..];
    /* i18n-ok: a protocol diagnostic */ let code = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or("bad status line")?;
    if !head.to_ascii_lowercase().contains("transfer-encoding: chunked") { return Ok((code, body.to_vec())) }
    let (mut out, mut rest) = (Vec::new(), body);
    while let Some(i) = rest.windows(2).position(|w| w == b"\r\n") {
        let n = usize::from_str_radix(String::from_utf8_lossy(&rest[..i]).split(';').next().unwrap_or("").trim(), 16).unwrap_or(0);
        let tail = &rest[i + 2..]; if n == 0 || tail.len() < n { break }
        out.extend_from_slice(&tail[..n]); rest = tail[n..].strip_prefix(b"\r\n").unwrap_or(&tail[n..]);
    }
    Ok((code, out))
}
impl BrowserPage {
    /// `base` like http://127.0.0.1:3821 (plain or TLS, as the address says), `owner` the page's owner as the hub names it (a bot's id, or the thread's id
    /// for a thread's page: the host passes `BT.World.page`'s value), `token` the hub token (a Bearer header, never logged). The poller fetches only while
    /// `set_visible(true)`; mount the page with the tab and call `set_visible(false)` when another tab is shown.
    pub fn new(cx: &mut Context<Self>, base: String, owner: String, token: String, hub: tokio::sync::mpsc::Sender<crate::hub::Command>, tabs: &str) -> Self {
        let tools = cx.new(|cx| super::browser_tools::BrowserTools::new(cx, owner.clone(), hub.clone()));
        cx.observe(&tools, |_,_,cx| cx.notify()).detach();
        let hub_tx = hub.clone(); let owner_bar = owner.clone(); let hub_at = (base.clone(), token.clone());
        let use_frames = is_remote_browser(&base, &owner) || crate::screens::browser_reveal::live(tabs);
        let stop = Arc::new(AtomicBool::new(false)); let visible = Arc::new(AtomicBool::new(false)); let vis = visible.clone(); let asks: Arc<Asks> = Arc::default(); // fetches only after set_visible(true)
        let (wake, wake_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let (tx, rx) = async_channel::bounded::<super::browser_shots::Msg>(2); // Ok(None): a good fetch of the frame already shown
        // with the `cef` feature and a usable runtime on a local hub, the page is embedded Chromium (cef_page.rs);
        // for a live page, remote hub or far thread, drive the hub's own browser directly so agent and user share the same tabs and session
        #[cfg(feature = "cef")]
        let (cef, cef_starting, cef_why, cef_note, use_poller) = if use_frames {
            (None, false, String::new(), String::new(), true)
        } else { match super::cef_page::engine_port_ready() {
            Some(Ok(port)) => {
                let o = owner.clone(); let h = hub.clone(); let shelf = tools.clone();
                (Some(cx.new(move |cx| super::cef_page::CefPage::new(cx, o, h, port, shelf))), false, String::new(), String::new(), false)
            }
            Some(Err(e)) => {
                eprintln!("GPUI_LOG {{\"cef\":{}}}", serde_json::Value::String(e.clone()));
                let (why, note) = fallback_banner(&e);
                (None, false, why, note, true)
            }
            None if async_engine_init(cfg!(windows), super::cef::EXTERNAL_PUMP, false) => {
                let (init_tx, init_rx) = async_channel::bounded::<Result<u16, String>>(1);
                let init_tx_err = init_tx.clone();
                if let Err(e) = std::thread::Builder::new().name("cef-init".into()).spawn(move || { let _ = init_tx.try_send(super::cef_page::engine_port()); }) {
                    /* i18n-ok: a technical reason, said inside the translated "embedded browser unavailable" */ let _ = init_tx_err.try_send(Err(format!("could not start CEF init thread: {e}")));
                }
                cx.spawn(async move |weak, cx| {
                    let res = init_rx.recv().await.unwrap_or_else(|_| Err("CEF init thread ended".into())); // i18n-ok: a technical reason, said inside the translated "embedded browser unavailable"
                    let _ = weak.update(cx, |this, cx| {
                        this.cef_starting = false;
                        match res {
                            Ok(port) => {
                                let o = this.cef_owner.clone(); let h = this.cef_hub.clone(); let shelf = this.tools.clone();
                                let page = cx.new(move |cx| super::cef_page::CefPage::new(cx, o, h, port, shelf));
                                let header_owner = this.header_owner.clone();
                                let light = this.light;
                                let (start, heard) = (this.cef_start_url.clone(), this.cef_heard.clone());
                                let vis_now = this.sight.tab_shown();
                                page.update(cx, |p, cx| {
                                    p.header_owner = header_owner;
                                    if p.light != light { p.light = light; }
                                    if let Some(s) = start { p.start = s; }
                                    p.heard(&heard, cx);
                                    p.set_visible(vis_now);
                                    cx.notify();
                                });
                                this.banner.clear();
                                this.status.clear();
                                this.cef = Some(page);
                            }
                            Err(e) => {
                                eprintln!("GPUI_LOG {{\"cef\":{}}}", serde_json::Value::String(e.clone()));
                                let (why, note) = fallback_banner(&e);
                                this.banner = why;
                                this.status = note;
                                this.opening_since = Instant::now();
                                if let (Some(tx), Some(wrx)) = (this.cef_tx.take(), this.poller_rx.take()) {
                                    spawn_poller(this.hub_at.0.clone(), this.cef_owner.clone(), this.hub_at.1.clone(), this.cef_hub.clone(), this.stop.clone(), this.visible.clone(), wrx, this.asks.clone(), tx);
                                }
                            }
                        }
                        cx.notify();
                    });
                }).detach();
                (None, true, String::new(), "Opening the browser…".to_string(), false) /* i18n-ok: drawn through trs */
            }
            None => match super::cef_page::engine_port() {
                Ok(port) => {
                    let o = owner.clone(); let h = hub.clone(); let shelf = tools.clone();
                    (Some(cx.new(move |cx| super::cef_page::CefPage::new(cx, o, h, port, shelf))), false, String::new(), String::new(), false)
                }
                Err(e) => {
                    eprintln!("GPUI_LOG {{\"cef\":{}}}", serde_json::Value::String(e.clone()));
                    let (why, note) = fallback_banner(&e);
                    (None, false, why, note, true)
                }
            }
        } };
        #[cfg(not(feature = "cef"))]
        let (cef_starting, use_poller) = (false, true);
        let _ = use_frames;
        #[cfg(feature = "cef")]
        let (cef_tx, poller_rx) = if use_poller {
            spawn_poller(base, owner.clone(), token, hub_tx.clone(), stop.clone(), vis, wake_rx, asks.clone(), tx);
            (None, None)
        } else {
            (Some(tx), Some(wake_rx))
        };
        #[cfg(not(feature = "cef"))]
        if use_poller { spawn_poller(base, owner.clone(), token, hub_tx.clone(), stop.clone(), vis, wake_rx, asks.clone(), tx); }
        cx.spawn(async move |weak, cx| {
            while let Ok(msg) = rx.recv().await {
                if weak.update(cx, |this, cx| {
                    match msg {
                        Ok(Some((i, ticket))) => { this.bar.ticket = ticket; if let Some(old) = this.image.replace(i) { this.retired.push(old); } this.status.clear(); this.open_error = None; this.bar.offline = false; }
                        Ok(None) => { this.status.clear(); this.open_error = None; this.bar.offline = false; }
                        Err(e) => { this.bar.offline = this.image.is_some(); this.status = e; }
                    }
                    cx.notify();
                }).is_err() { break }
            }
        }).detach();
        #[cfg(feature = "cef")]
        let cef_note2 = cef_note;
        #[cfg(not(feature = "cef"))]
        let cef_note2 = String::new();
        // why this is the hub-frame fallback, said in the tab for as long as it is (never silently a slower browser)
        #[cfg(feature = "cef")]
        let banner = cef_why;
        // a build without CEF draws the hub's frames by design (0.15: macOS and Windows), not a fallback to warn about; Settings > About says which
        #[cfg(not(feature = "cef"))]
        let banner = String::new();
        /* i18n-ok: the status is drawn through trs */ let status = if !cef_note2.is_empty() { cef_note2 } else { "Waiting for the first frame".to_string() };
        BrowserPage { tools, header_owner: None, #[cfg(feature = "cef")] cef, cef_starting, #[cfg(feature = "cef")] cef_hub: hub, #[cfg(feature = "cef")] cef_owner: owner, #[cfg(feature = "cef")] cef_start_url: None, #[cfg(feature = "cef")] cef_heard: String::new(), #[cfg(feature = "cef")] cef_tx, #[cfg(feature = "cef")] poller_rx, bar: Bar::new(cx, hub_tx, owner_bar, wake.clone(), asks.clone()), sight: Sight::new(visible.clone(), asks.clone(), wake.clone()), hidden: Rc::default(), seen_in: None, banner, light: false, open_error: None, opening_since: Instant::now(), image: None, retired: Vec::new(), status, stop, visible, asks, wake, hub_at }
    }
    pub fn take_download(&mut self, event: &serde_json::Value, cx: &mut Context<Self>) {
        self.tools.update(cx, |t,cx|t.receive(&self.hub_at.0,&self.hub_at.1,event,cx));
    }
    /// The helper's `tabs` event for this page (info `browser.tabs.<owner>`): the tab strip and the address of the active tab.
    /// The theme of the window: light or dark (both pages draw from its tokens).
    pub fn header_press(&mut self, action: chrome::Act, w: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "cef")]
        if let Some(page) = &self.cef { page.update(cx, |p, cx| p.act(action, w, cx)); return }
        if self.cef_starting { return }
        self.bar.act(action, w); cx.notify();
    }
    pub fn set_light(&mut self, light: bool, cx: &mut Context<Self>) {
        if self.light != light { self.light = light; cx.notify(); }
        #[cfg(feature = "cef")]
        if let Some(c) = &self.cef { c.update(cx, |p, cx| { if p.light != light { p.light = light; cx.notify(); } }); }
    }
    /// The start page a new or empty tab opens (the hub's `browserStart`, Settings › Browser): only embedded Chromium opens tabs itself.
    pub fn set_start(&mut self, start: &str, cx: &mut Context<Self>) {
        #[cfg(feature = "cef")]
        if let Some(c) = &self.cef { let start = start.to_string(); c.update(cx, |p, _| p.start = start); return }
        #[cfg(feature = "cef")]
        { self.cef_start_url = Some(start.to_string()); }
        #[cfg(not(feature = "cef"))]
        let _ = (start, cx);
    }
    /// The hub refused to open or drive the page (a toolbar or open request answered an error): said in the tab with what to do, until a frame arrives.
    pub fn open_failed(&mut self, why: &str, cx: &mut Context<Self>) { if self.image.is_none() { self.open_error = Some(why.to_string()); cx.notify(); } }
    /// The hub refused a local CEF `attach` because it cannot reach this machine's loopback (e.g. SSH tunnel to a remote hub):
    /// drop the disconnected local CEF and switch cleanly to the hub's live interactive frames.
    pub fn cef_attach_failed(&mut self, why: &str, cx: &mut Context<Self>) {
        #[cfg(feature = "cef")]
        if self.cef.is_some() && is_remote_attach_error(why) {
            eprintln!("GPUI_LOG {{\"cef_remote_fallback\":{}}}", serde_json::Value::String(why.to_string()));
            self.use_frames(cx);
            return;
        }
        let _ = (why, cx);
    }
    #[cfg(feature = "cef")]
    fn use_frames(&mut self, cx: &mut Context<Self>) {
        self.cef = None;
        self.banner.clear();
        self.open_error = None;
        self.opening_since = Instant::now();
        /* i18n-ok: drawn through trs */ self.status = "Waiting for the first frame".to_string();
        if let (Some(tx), Some(wrx)) = (self.cef_tx.take(), self.poller_rx.take()) {
            spawn_poller(self.hub_at.0.clone(), self.cef_owner.clone(), self.hub_at.1.clone(), self.cef_hub.clone(), self.stop.clone(), self.visible.clone(), wrx, self.asks.clone(), tx);
            let _ = self.wake.try_send(());
        }
        cx.notify();
    }
    #[cfg(feature = "cef")]
    pub fn first_answer(&mut self, id: u64, reply: &serde_json::Value, cx: &mut Context<Self>) {
        let Some(page) = &self.cef else { return };
        if !page.update(cx, |p, _| p.first_answer(id, reply)) { return }
        if let Some(live) = reply["result"].get("live") {
            self.bar.set_tabs(&live.to_string());
            self.use_frames(cx);
        } else if reply["ok"] != true {
            self.cef_attach_failed(&crate::hub::rpc_error(reply), cx);
        }
    }
    /// Wake the frame fetcher immediately when the hub pushes `{"t":"shot","bot":...}`.
    pub fn shot_arrived(&self) { if self.visible.load(Ordering::Relaxed) { let _ = self.wake.try_send(()); } }
    fn retry(&mut self, cx: &mut Context<Self>) { self.open_error = None; self.opening_since = Instant::now(); self.bar.rpc(serde_json::json!({"bot": self.bar.owner, "op": "open"})); cx.notify(); }
    pub fn set_tabs(&mut self, text: &str, cx: &mut Context<Self>) {
        self.bar.set_tabs(text);
        #[cfg(feature = "cef")]
        { if let Some(c) = &self.cef { c.update(cx, |p, cx| p.heard(text, cx)); } self.cef_heard = text.to_string(); }
        cx.notify();
    }
    pub fn set_taken(&mut self, taken: bool, cx: &mut Context<Self>) {
        if self.bar.claim.taken != taken { self.bar.claim.taken = taken; cx.notify(); }
        #[cfg(feature = "cef")]
        if let Some(c) = &self.cef { c.update(cx, |p, cx| { if p.claim.taken != taken { p.claim.taken = taken; cx.notify(); } }); }
    }
    pub(crate) fn settled(&self, _cx: &App) -> Option<&'static str> {
        #[cfg(feature = "cef")]
        if let Some(page) = &self.cef { return page.read(_cx).settled(); }
        if self.cef_starting { return None }
        if self.image.is_some() { return Some(if self.status.is_empty() { "ready" } else { "error" }); }
        open_message(&self.open_error, self.opening_since.elapsed()).map(|_| "error")
    }
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        #[cfg(feature = "cef")]
        if let Some(c) = &self.cef { let v = visible; c.update(cx, |p, _| p.set_visible(v)); }
        #[cfg(not(feature = "cef"))]
        let _ = cx;
        self.sight.tab(visible);
    }
    /// Listen to the window the page is drawn in (it may be popped out into another): whether it is hidden, and all that shows that it is seen or used.
    fn watch_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = window.window_handle().window_id();
        if self.seen_in.as_ref().is_some_and(|s| s.0 == id) { return }
        self.seen(); // the one before says nothing about this one
        let hidden = cx.observe_window_hidden(window, |this, window, cx| this.told(window.is_hidden(), cx));
        let active = cx.observe_window_activation(window, |this, window, _| if window.is_window_active() { this.seen() });
        let key = cx.observe_keystrokes(move |this, _, window, _| if window.window_handle().window_id() == id { this.seen() });
        self.seen_in = Some((id, [hidden, active, key]));
        if window.is_hidden() { self.told(true, cx); }
    }
    fn told(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.hidden.set(hidden);
        if self.sight.told(hidden, Instant::now()) {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(HIDDEN).await;
                this.update(cx, |this, _| this.sight.due(Instant::now())).ok();
            }).detach();
        }
    }
    fn seen(&mut self) { if self.hidden.replace(false) { self.sight.seen(); } }
    /// The mouse anywhere in the window: moved, pressed or its wheel turned.
    fn mouse_seen(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (hidden, page) = (self.hidden.clone(), cx.entity().downgrade());
        canvas(|_, _, _| (), move |_, _, window, _| {
            fn on<E: MouseEvent>(window: &mut Window, hidden: Rc<Cell<bool>>, page: WeakEntity<BrowserPage>) {
                window.on_mouse_event(move |_: &E, phase, _, cx| if hidden.get() && phase == DispatchPhase::Capture { page.update(cx, |p, _| p.seen()).ok(); });
            }
            on::<MouseMoveEvent>(window, hidden.clone(), page.clone()); on::<MouseDownEvent>(window, hidden.clone(), page.clone()); on::<ScrollWheelEvent>(window, hidden, page);
        }).absolute().size_0()
    }
    /// Scripted input for the e2e (`{"browser":{"op":...}}` steps), the same for both pages: what the toolbar, the page's mouse, wheel and keys send.
    /// ops: report, goto {url}, back, forward, reload, type {text}, press {key}, scroll {dy}, click {x,y} (thousandths of the page), new_tab, close_tab {index}.
    pub fn script(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) -> serde_json::Value {
        use serde_json::json;
        #[cfg(feature = "cef")]
        if let Some(c) = &self.cef { let mut r = c.update(cx, |p, cx| p.browser_op(v, cx)); r["mode"] = "cef".into(); return r }
        #[cfg(not(feature = "cef"))]
        let _ = cx;
        if self.cef_starting { return starting_script_reply(v["op"].as_str().unwrap_or("report"), &self.status, &self.banner); }
        let op = v["op"].as_str().unwrap_or("report");
        let b = &mut self.bar;
        let r = match op {
            "goto" => { let u = v["url"].as_str().unwrap_or(""); b.toolbar("navigate", json!({"url": u})); json!({"ok": true}) }
            "back" | "forward" | "reload" => { b.toolbar(op, json!({})); json!({"ok": true}) }
            "type" => { b.input(json!({"op": "type", "text": v["text"].as_str().unwrap_or("")})); json!({"ok": true}) }
            "press" => { b.input(json!({"op": "press", "key": v["key"].as_str().unwrap_or("Enter")})); json!({"ok": true}) } // i18n-ok: a key name
            "scroll" => { b.input(json!({"op": "scroll", "dx": 0, "dy": v["dy"].as_f64().unwrap_or(400.0)})); json!({"ok": true}) }
            "click" => { b.input(json!({"op": "click", "x": v["x"].as_u64().unwrap_or(500), "y": v["y"].as_u64().unwrap_or(500)})); json!({"ok": true}) }
            "new_tab" => { b.toolbar("tabs", json!({"new": true})); json!({"ok": true}) }
            "close_tab" => { let i = v["index"].as_u64().unwrap_or(0) as usize; match b.tabs.get(i) { Some(t) => { let id = t.0.clone(); b.toolbar("tabs", json!({"closeId": id})); json!({"ok": true}) } None => json!({"ok": false, "error": "no such tab"}) } } // i18n-ok: an e2e answer
            "report" => json!({"ok": true}),
            /* i18n-ok: an e2e answer */ o => json!({"ok": false, "error": format!("unknown op {o}")}),
        };
        let active = b.tabs.iter().find(|t| t.3).cloned().unwrap_or_default();
        let (frame, lit) = self.image.as_ref().map(|i| { let s = i.size(0); (json!([s.width.0, s.height.0]), i.as_bytes(0).map_or(0, |px| px.chunks(4).step_by(97).filter(|p| p[0] < 240 || p[1] < 240 || p[2] < 240).count())) }).unwrap_or((json!([0, 0]), 0));
        let mut r = r; r["mode"] = "frames".into(); r["op"] = op.into();
        r["url"] = active.2.into(); r["title"] = active.1.into(); r["tabs"] = b.tabs.len().into(); r["frame"] = frame; r["non_white_samples"] = lit.into(); r["status"] = self.status.clone().into(); r["banner"] = self.banner.clone().into();
        r["open_error"] = self.open_error.clone().unwrap_or_default().into();
        r
    }
    /// Give the images back to the atlas (call before dropping the page, with the window).
    /// The embedded Chromium's native windows moved into the client window `window` (the viewer popped out or docked back, screens/detach.rs):
    /// called before the window they are in now closes, which would take its children with it. The off-screen page has nothing to move.
    pub fn move_native(&mut self, _window: &Window, _cx: &mut Context<Self>) {
        #[cfg(feature = "cef")]
        if let Some(page) = &self.cef {
            use raw_window_handle::HasWindowHandle;
            if let Some(h) = HasWindowHandle::window_handle(_window).ok().map(|h| h.as_raw()).and_then(super::cef::native::Host::of) { page.update(_cx, |p, _| p.move_to(h)); }
        }
    }
}
impl Drop for BrowserPage { fn drop(&mut self) { self.stop.store(true, Ordering::SeqCst); self.asks.end(); let _ = self.wake.try_send(()); } }
/// What the empty tab says: what is wrong and what to do about it, never an endless "Opening…".
fn open_message(error: &Option<String>, waited: Duration) -> Option<(String, String)> {
    if let Some(e) = error {
        /* i18n-ok: drawn through trs */ let hint = if e.contains("backplane-browser") { "The hub has no browser helper. Put backplane-browser next to backplane-hub (scripts/build-browser.sh builds it), install Backplane's helper, or set BACKPLANE_BROWSER=/path to it, then press Retry." }
            /* i18n-ok: drawn through trs */ else if e.to_lowercase().contains("chrom") || e.to_lowercase().contains("executable") { "The helper found no Chrome to run. Install Google Chrome (or set BACKPLANE_CHROME=/path), then press Retry." }
            /* i18n-ok: drawn through trs */ else { "Press Retry, or ask the agent to open a page." };
        /* i18n-ok: drawn through trs */ return Some((format!("The browser could not open: {}", e.chars().take(200).collect::<String>()), hint.to_string()));
    }
    /* i18n-ok: drawn through trs */ (waited > Duration::from_secs(8)).then(|| ("The browser has not opened in 8 seconds.".to_string(), "The hub's browser helper may be missing or still starting (it downloads Chrome the first time). Press Retry; if it keeps failing, check that backplane-browser sits next to backplane-hub.".to_string()))
}
/// Over the Browser page a mouse's Back and Forward buttons are the page's own, as its toolbar's two arrows (`mouse.nav` off: nobody's). The
/// press stops here, so the window's own history (screens/navhist.rs) does not move under a web page.
fn page_nav(el: Stateful<Div>, cx: &mut Context<BrowserPage>) -> Stateful<Div> {
    crate::mousecfg::NAV_BUTTONS.into_iter().fold(el, |el, b| el.on_mouse_down(b, cx.listener(move |this, _: &MouseDownEvent, w, cx| {
        cx.stop_propagation();
        if let Some(a) = page_nav_act(b, crate::mousecfg::nav_pages()) { this.header_press(a, w, cx); }
    })))
}
/// What a thumb button does on the page: Back, Forward, or nothing when the buttons are off (or it is no thumb button).
pub fn page_nav_act(b: MouseButton, on: bool) -> Option<chrome::Act> {
    match b { MouseButton::Navigate(NavigationDirection::Back) if on => Some(chrome::Act::Back), MouseButton::Navigate(NavigationDirection::Forward) if on => Some(chrome::Act::Forward), _ => None }
}

impl Render for BrowserPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prof!("ui.viewer.browser");
        for old in self.retired.drain(..) { let _ = window.drop_image(old); } // a painted RenderImage stays in the atlas until it is dropped
        #[cfg(feature = "cef")]
        if let Some(c) = &self.cef { return page_nav(div().id("browser-page").size_full(), cx).child(c.clone()).into_any_element(); }
        self.watch_window(window, cx);
        let c = |n: &str| theme::color(self.light, n);
        let status = self.status.clone();
        if self.cef_starting {
            return page_nav(div().id("browser-page").size_full(), cx).child(
                div().id("browser-view").size_full().bg(c("bg")).flex().flex_col().items_center().justify_center().gap_3().px_6().text_size(crate::scale::tpx(13.)).text_color(c("dim"))
                    .child(div().max_w(px(480.)).child(trs(&status)))
            ).into_any_element();
        }
        let size = self.image.as_ref().and_then(|i| { let s = i.size(0); Some((s.width.0 as f32, s.height.0 as f32)) });
        let content = match &self.image {
            // a dead hub must not look like a live, frozen page: the status shows over the last frame
            Some(i) => div().id("browser-view").size_full().relative().bg(c("bg")).child(img(i.clone()).size_full().object_fit(ObjectFit::Contain))
                .when(!status.is_empty(), |d| d.child(div().absolute().bottom_2().left_2().px_2().py_1().text_size(crate::scale::tpx(12.)).bg(c("panel")).border_1().border_color(c("line")).text_color(c("bad")).child(trs(&status)))).into_any_element(),
            None => {
                let said = open_message(&self.open_error, self.opening_since.elapsed());
                let waiting = said.is_none() && status == "Opening the browser…";
                let line = said.as_ref().map(|m| m.0.clone()).unwrap_or_else(|| status.clone());
                div().id("browser-view").size_full().bg(c("bg")).flex().flex_col().items_center().justify_center().gap_3().px_6().text_size(crate::scale::tpx(13.)).text_color(c("dim"))
                    .child(div().max_w(px(480.)).text_color(c(if said.is_some() { "text" } else { "dim" })).child(trs(&line)))
                    .children(said.as_ref().map(|m| div().max_w(px(480.)).text_size(crate::scale::tpx(12.)).child(trs(&m.1))))
                    .children(said.is_some().then(|| div().id("browser-retry").px_4().py_1().cursor_pointer().border_1().border_color(c("line")).bg(c("raise")).text_color(c("text")).hover(|s| s.border_color(c("accent"))).child(trs("Retry"))
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx)))))
                    .when(waiting, |d| d.child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("starting the hub's browser…"))))
                    .into_any_element()
            }
        };
        let light = self.light;
        let opening = size.is_none() && matches!(status.as_str(), "Opening the browser…" | "Waiting for the first frame") && open_message(&self.open_error, self.opening_since.elapsed()).is_none(); // i18n-ok: state comparison only, rendered via trs above
        let bar = self.bar.render(&self.tools, self.header_owner.as_ref(), light, size, content, window, cx);
        let banner = (!self.banner.is_empty()).then(|| {
            let text = trs(&self.banner);
            div().id("browser-notice").absolute().left_2().right_2().bottom_2().occlude()
                .flex().items_center().px_2().gap_2().bg(c("panel")).border_1().border_color(c("line"))
                .text_size(crate::scale::tpx(12.)).text_color(c("warn")).tooltip(crate::keys::tip_raw(&text, "", light))
                .child(div().flex_1().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis().child(text))
                .child(div().id("browser-dismiss").size(px(24.)).flex().items_center().justify_center()
                    .cursor_pointer().hover(|s| s.bg(c("raise"))).tooltip(crate::keys::tip(&trs("Dismiss"), "", light))
                    .child(crate::art::icon("x", 13., c("text")))
                    .on_click(cx.listener(|this, _, _, cx| { this.banner.clear(); cx.notify(); })))
        });
        page_nav(div().id("browser-page").relative().size_full(), cx).child(self.mouse_seen(cx)).child(bar).children(banner)
            .when(opening, |d| d.child(div().absolute().top(crate::scale::tpx(30.)).left_0().w_full().h(px(2.)).bg(c("accent"))))
            .into_any_element()
    }
}

/// A key on the page as the helper takes it: a character typed, or a named key pressed. Space is typed: gpui names it "space" with no
/// character on Windows, and it was dropped there.
pub fn page_input(key: &str, key_char: Option<&str>) -> Option<serde_json::Value> {
    match key_char {
        Some(c) if !c.is_empty() && key != "enter" => Some(serde_json::json!({"op": "type", "text": c})),
        _ if key == "space" => Some(serde_json::json!({"op": "type", "text": " "})),
        _ => {
            /* i18n-ok: the helper's key names */ let k = match key { "enter" => "Enter", "backspace" => "Backspace", "tab" => "Tab", "escape" => "Escape", "left" => "ArrowLeft", "right" => "ArrowRight", "up" => "ArrowUp", "down" => "ArrowDown", "delete" => "Delete", "home" => "Home", "end" => "End", "pageup" => "PageUp", "pagedown" => "PageDown", _ => "" };
            (!k.is_empty()).then(|| serde_json::json!({"op": "press", "key": k}))
        }
    }
}
/// Editing shortcuts (Cmd/Ctrl + A/C/X/Z/Y) translated to Playwright's platform-neutral `ControlOrMeta+...` key press.
pub fn page_shortcut(key: &str, shift: bool) -> Option<serde_json::Value> {
    /* i18n-ok: Playwright key chords */ let k = match key { "a" => "ControlOrMeta+a", "c" => "ControlOrMeta+c", "x" => "ControlOrMeta+x", "z" if shift => "Shift+ControlOrMeta+z", "z" => "ControlOrMeta+z", "y" => "ControlOrMeta+y", _ => "" };
    (!k.is_empty()).then(|| serde_json::json!({"op": "press", "key": k}))
}
/// Whether the person has the page, as far as this window knows, and when it last said so to the hub. The hub gives the page back to the agent after a time
/// without the person's input, and the input in an embedded page never passes through it: so `takeover` is said again while they go on, AGAIN apart at most.
/// The first input after a pause then also comes with one, whatever the hub did meanwhile.
#[derive(Default)]
pub struct Claim { pub taken: bool, said: Option<Instant> }
impl Claim {
    pub const AGAIN: Duration = Duration::from_secs(2);
    /// The person did something on the page: whether to say `takeover` (and it counts as said).
    pub fn due(&mut self, now: Instant) -> bool {
        let due = !self.taken || self.said.is_none_or(|t| now.duration_since(t) >= Self::AGAIN);
        if due { self.said(now); }
        due
    }
    /// The hub was told, by `takeover` or by a command that takes the page over itself.
    pub fn said(&mut self, now: Instant) { self.taken = true; self.said = Some(now); }
}
/// The normal browser chrome over the hub's frames: back, forward, reload, an address field, tabs (select, close, new) and the person's mouse, wheel and keys on the page.
/// Everything goes to the hub as `bots.browser` (the toolbar commands and the person's input; the first one takes the page over from the agent, and the hub
/// returns it once the person leaves it alone, or writes in the thread), the tabs come back as the helper's `tabs` event (info `browser.tabs.<owner>`).
pub struct Bar { pub(super) hub: tokio::sync::mpsc::Sender<crate::hub::Command>, pub(super) owner: String, wake: std::sync::mpsc::SyncSender<()>, asks: Arc<Asks>, /// of the picture that the next frame draws (browser_shots.rs)
    ticket: u64, tabs: Vec<(String, String, String, bool)>, pub(super) url: String, text: String, edit: bool, pub(super) claim: Claim, offline: bool, fresh: bool,
    pub(super) context:super::frame_menu::ContextState, dragging: bool, last_drag: (u32, u32), last_drag_at: Option<Instant>,
    focus: FocusHandle, bar_focus: FocusHandle, bounds: Arc<std::sync::Mutex<Option<Bounds<Pixels>>>>, image: (f32, f32), sent_view: (u32, u32, u16), sent_at: Option<Instant> }
impl Bar {
    fn new(cx: &mut Context<BrowserPage>, hub: tokio::sync::mpsc::Sender<crate::hub::Command>, owner: String, wake: std::sync::mpsc::SyncSender<()>, asks: Arc<Asks>) -> Self {
        Bar { context:Default::default(), hub, owner, wake, asks, ticket: 0, tabs: Vec::new(), url: String::new(), text: String::new(), edit: false, claim: Claim::default(), offline: false, fresh: false, dragging: false, last_drag: (0, 0), last_drag_at: None, focus: cx.focus_handle(), bar_focus: cx.focus_handle(), bounds: Arc::default(), image: (1.0, 1.0), sent_view: (0, 0, 0), sent_at: None }
    }
    fn rpc(&self, p: serde_json::Value) { self.rpc_tag(p, "browser"); }
    fn rpc_tag(&self, p: serde_json::Value, tag: &'static str) { let _ = self.hub.try_send(crate::hub::Command::Rpc("bots.browser".into(), crate::screens::settings::Secret(p), tag)); let _ = self.wake.try_send(()); }
    pub(super) fn toolbar(&mut self, command: &str, extra: serde_json::Value) {
        if self.offline { return }
        self.asks.act();
        let mut p = serde_json::json!({"bot": self.owner, "op": "toolbar", "command": command}); if let (Some(o), Some(e)) = (p.as_object_mut(), extra.as_object()) { for (k, v) in e { o.insert(k.clone(), v.clone()); } }
        self.claim.said(Instant::now()); self.rpc(p);
    }
    fn take_over(&mut self) { if self.claim.due(Instant::now()) { self.rpc(serde_json::json!({"bot": self.owner, "op": "takeover"})); } }
    pub(super) fn input(&mut self, p: serde_json::Value) { if self.offline { return } self.asks.act(); self.take_over(); let mut p = p; p["bot"] = self.owner.clone().into(); self.rpc(p); }
    pub fn set_tabs(&mut self, text: &str) {
        eprintln!("GPUI_LOG {{\"browser_tabs\":{}}}", serde_json::Value::String(text.chars().take(600).collect()));
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { self.tabs.clear(); return };
        self.tabs = v["tabs"].as_array().into_iter().flatten().map(|t| (t["id"].as_str().unwrap_or("").to_string(), t["title"].as_str().unwrap_or("").to_string(), t["url"].as_str().unwrap_or("").to_string(), t["active"].as_bool().unwrap_or(false))).collect();
        self.url = v["url"].as_str().unwrap_or("").to_string(); if !self.edit { self.text = self.url.clone(); }
    }
    /// 0..1000 over the shown frame, which the view letterboxes (Contain); None outside the frame.
    fn thousandths(&self, p: Point<Pixels>) -> Option<(u32, u32)> {
        let b = (*self.bounds.lock().unwrap())?; let (iw, ih) = self.image; let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
        let k = (bw / iw).min(bh / ih); let (w, h) = (iw * k, ih * k); let (ox, oy) = ((bw - w) / 2.0, (bh - h) / 2.0);
        let (x, y) = (f32::from(p.x - b.origin.x) - ox, f32::from(p.y - b.origin.y) - oy);
        (x >= 0.0 && y >= 0.0 && x <= w && y <= h).then(|| ((x / w * 1000.0) as u32, (y / h * 1000.0) as u32))
    }
    fn act(&mut self, a: chrome::Act, window: &mut Window) {
        if self.offline { return }
        use chrome::Act::*;
        match a {
            Back => self.toolbar("back", serde_json::json!({})), Forward => self.toolbar("forward", serde_json::json!({})), Reload => self.toolbar("reload", serde_json::json!({})),
            NewTab => { self.toolbar("tabs", serde_json::json!({"new": true})); self.text.clear(); self.edit = true; self.fresh = false; window.focus(&self.bar_focus); }
            Select(id) => self.toolbar("tabs", serde_json::json!({"selectId": id})), Close(id) => self.toolbar("tabs", serde_json::json!({"closeId": id})),
            FocusBar => { window.focus(&self.bar_focus); self.text = self.url.clone(); self.edit = true; self.fresh = true; }
        }
    }
    fn go(&mut self) {
        let t = self.text.trim().to_string(); if t.is_empty() { return }
        let t = if t.contains(' ') || (!t.contains('.') && !t.contains(':') && !t.starts_with("localhost")) { format!("https://www.google.com/search?q={}", t.replace(' ', "+")) } else { t };
        self.toolbar("navigate", serde_json::json!({"url": t})); self.edit = false;
    }
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<BrowserPage>) {
        if self.offline { cx.stop_propagation(); return }
        let k = &e.keystroke; let m = &k.modifiers;
        if k.key=="escape" && self.context.close() { cx.notify();cx.stop_propagation();return }
        if self.bar_focus.is_focused(window) {
            // the address is selected when the field is entered: the first thing typed replaces it
            if (m.control || m.platform) && k.key == "l" { self.act(chrome::Act::FocusBar, window); cx.notify(); cx.stop_propagation(); return }
            if self.fresh && !matches!(k.key.as_str(), "enter" | "escape" | "left" | "right" | "tab" | "home" | "end" | "pageup" | "pagedown") && !(m.control && k.key != "v" && k.key != "a") { self.text.clear(); self.fresh = false; }
            match k.key.as_str() {
                "enter" => self.go(), "escape" => { self.edit = false; self.text = self.url.clone(); window.focus(&self.focus); }
                "backspace" => { self.text.pop(); self.edit = true; }
                "v" if m.control || m.platform => { if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) { self.text.push_str(t.lines().next().unwrap_or("")); self.edit = true; } }
                "a" if m.control || m.platform => { self.text.clear(); self.edit = true; }
                _ => if let Some(c) = &k.key_char { if !m.control && !m.platform { self.text.push_str(c); self.edit = true; } },
            }
            cx.stop_propagation(); return;
        }
        if (m.control || m.platform) && k.key == "l" { self.act(chrome::Act::FocusBar, window); cx.notify(); cx.stop_propagation(); return }
        if m.alt && !m.control && !m.platform && !m.shift && matches!(k.key.as_str(), "left" | "right") {   // the page's own Back and Forward, as in any browser
            self.act(if k.key == "left" { chrome::Act::Back } else { chrome::Act::Forward }, window); cx.stop_propagation(); return
        }
        if (m.control || m.platform) && !m.alt {
            if k.key == "v" {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()).filter(|t| !t.is_empty()) {
                    self.input(serde_json::json!({"op": "type", "text": t}));
                }
                cx.stop_propagation();
                return;
            }
            if k.key == "c" || k.key == "x" {
                let op = if k.key == "c" { "copy" } else { "cut" };
                self.take_over();
                self.rpc_tag(serde_json::json!({"bot": self.owner, "op": op}), "browser-clip");
                cx.stop_propagation();
                return;
            }
            if let Some(v) = page_shortcut(&k.key, m.shift) {
                self.input(v);
                cx.stop_propagation();
            }
            return;
        }
        if let Some(v) = page_input(&k.key, k.key_char.as_deref()) { self.input(v); }
        cx.stop_propagation();
    }
    fn render(&mut self, tools: &Entity<super::browser_tools::BrowserTools>, owner: Option<&WeakEntity<crate::Backplane>>, light: bool, size: Option<(f32, f32)>, content: AnyElement, window: &mut Window, cx: &mut Context<BrowserPage>) -> AnyElement {
        if let Some(s) = size { self.image = s; }
        // the page fills its pane: when the pane's size or scale changed (and not more than ~3 times a second) the helper's page is given that size
        if let Some(b) = *self.bounds.lock().unwrap() {
            let (w, h) = (f32::from(b.size.width) as u32, f32::from(b.size.height) as u32);
            let dpr = window.scale_factor().clamp(1.0, 2.0);
            let dpr_q = (dpr * 100.0).round() as u16;
            let moved = (w as i64 - self.sent_view.0 as i64).abs() > 8 || (h as i64 - self.sent_view.1 as i64).abs() > 8 || dpr_q != self.sent_view.2;
            if moved && w >= 64 && h >= 64 && self.sent_at.map_or(true, |t| t.elapsed() > Duration::from_millis(300)) {
                self.sent_view = (w, h, dpr_q); self.sent_at = Some(Instant::now());
                self.rpc(serde_json::json!({"bot": self.owner, "op": "viewport", "width": w, "height": h, "dpr": dpr}));
            }
        }
        let c = |n: &str| theme::color(light, n);
        let focused = self.bar_focus.is_focused(window); let bounds = self.bounds.clone(); let (asks, ticket) = (self.asks.clone(), self.ticket);
        let tabs: Vec<chrome::TabView> = self.tabs.iter().map(|(id, title, url, on)| chrome::TabView { id: id.clone(), title: title.clone(), url: url.clone(), active: *on }).collect();
        let value = if focused && self.edit { self.text.clone() } else { self.url.clone() };
        let (header, strip) = chrome::render(tools, owner, &tabs, chrome::NavIn { light, value, focused, taken: self.claim.taken && !self.offline, have: !self.tabs.is_empty() && !self.offline, loading: false, can_back: !self.offline, can_forward: !self.offline, bar_focus: &self.bar_focus }, window, cx,
            |this: &mut BrowserPage, a, w, cx| { this.bar.act(a, w); cx.notify(); }, |this, e, w, cx| { this.bar.key(e, w, cx); cx.notify(); });
        if crate::streamer::is_on() {
            return div().size_full().flex().flex_col().bg(c("bg")).child(header).child(strip)
                .child(div().flex_1().flex().items_center().justify_center().text_color(c("dim"))
                    .child(crate::i18n::t("gpui.streamer.cover"))).into_any_element();
        }
        let view = div().id("browser-frame").flex_1().relative().overflow_hidden().track_focus(&self.focus)
            .child(canvas(move |b, _, _| { *bounds.lock().unwrap() = Some(b); b }, move |_, _, _, cx| {
                // told when this draw is over and on the screen, not in the middle of it
                if asks.undrawn(ticket) { cx.spawn(async move |_| asks.drawn(ticket)).detach(); }
            }).absolute().size_full())
            .child(content)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, w, cx| {
                w.focus(&this.bar.focus); this.bar.edit = false;
                if let Some((x, y)) = this.bar.thousandths(e.position) {
                    this.bar.dragging = true; this.bar.last_drag = (x, y); this.bar.last_drag_at = Some(Instant::now());
                    this.bar.input(serde_json::json!({"op": "mouse", "type": "down", "x": x, "y": y}));
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, w, cx| {
                w.focus(&this.bar.focus); this.bar.edit = false;
                if let Some((x, y)) = this.bar.thousandths(e.position) {
                    this.show_context(e.position,x,y,cx);
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, _| {
                if !this.bar.dragging { return }
                if let Some((x, y)) = this.bar.thousandths(e.position) {
                    let moved = (x as i64 - this.bar.last_drag.0 as i64).abs() >= 3 || (y as i64 - this.bar.last_drag.1 as i64).abs() >= 3;
                    if moved && this.bar.last_drag_at.map_or(true, |t| t.elapsed() >= Duration::from_millis(30)) {
                        this.bar.last_drag = (x, y); this.bar.last_drag_at = Some(Instant::now());
                        this.bar.input(serde_json::json!({"op": "mouse", "type": "move", "x": x, "y": y}));
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, _| {
                if !this.bar.dragging { return }
                this.bar.dragging = false;
                let (x, y) = this.bar.thousandths(e.position).unwrap_or(this.bar.last_drag);
                this.bar.input(serde_json::json!({"op": "mouse", "type": "up", "x": x, "y": y}));
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, _| {
                if !this.bar.dragging { return }
                this.bar.dragging = false;
                let (x, y) = this.bar.thousandths(e.position).unwrap_or(this.bar.last_drag);
                this.bar.input(serde_json::json!({"op": "mouse", "type": "up", "x": x, "y": y}));
            }))
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, _| { let dy = match e.delta { ScrollDelta::Pixels(p) => -f32::from(p.y), ScrollDelta::Lines(l) => -l.y * 40.0 }; let dx = match e.delta { ScrollDelta::Pixels(p) => -f32::from(p.x), ScrollDelta::Lines(l) => -l.x * 40.0 }; this.bar.input(serde_json::json!({"op": "scroll", "dx": dx, "dy": dy})); }))
            .key_context("BrowserView Viewer").on_key_down(cx.listener(|this, e, w, cx| this.bar.key(e, w, cx)));
        div().size_full().flex().flex_col().bg(c("bg")).child(header).child(strip).child(tools.clone()).child(crate::screens::viewer::main_body(view)).children(self.context.render(light,window,cx)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    /// A page between the window's own keys and a message box: what the box gets is what a person's typing lost.
    #[cfg(target_os = "linux")]
    struct Desk { page: gpui::Entity<super::BrowserPage>, focus: gpui::FocusHandle, typed: String, did: Vec<&'static str>, app: gpui::Entity<crate::Backplane> }
    #[cfg(target_os = "linux")]
    impl gpui::Render for Desk {
        fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
            use {crate::keys::*, crate::{FindInThreadKey, SelectAllKey}};
            let mut el = gpui::div().size_full().flex().flex_col().key_context("Backplane").child(self.page.clone());
            macro_rules! did { ($($a:ident),*) => { $( el = el.on_action(cx.listener(|this, _: &$a, _, _| this.did.push(stringify!($a)))); )* } }
            el = el.on_action(cx.listener(|this, e: &crate::ClosePopup, w, cx| this.app.update(cx, |a, cx| a.close_popup(e, w, cx))));   // Esc: the app's real handler
            did!(FindInThreadKey, TextBigger, TextSmaller, TextReset, CycleLayers, RenameThread, GoBack, GoForward, TimelinePageUp, TimelinePageDown);
            el
                .on_action(cx.listener(|this, _: &FocusComposer, w, cx| if w.context_stack().iter().any(|k| k.contains("Viewer")) { cx.propagate() } else { w.focus(&this.focus) }))
                .on_action(cx.listener(|this, _: &SelectAllKey, w, _| w.focus(&this.focus)))
                .child(gpui::div().h(gpui::px(40.)).track_focus(&self.focus).key_context("Composer").on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, _| this.typed.push_str(&e.keystroke.key))))
        }
    }
    #[cfg(target_os = "linux")]
    #[test] fn the_address_field_and_the_page_keep_what_is_typed() {
        let tmp = crate::tmp::dir("browser-keys-home");
        let o = crate::screens::size_matrix::child("viewers::browser::tests::typing_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: the_address_field_and_the_page_keep_what_is_typed runs it in a home of its own"]
    fn typing_in_a_window() {
        use gpui::AppContext as _;
        // a hang fails, it does not hold the machine that runs the tests
        std::thread::spawn(|| { std::thread::sleep(std::time::Duration::from_secs(60)); eprintln!("still running after 60 s"); std::process::exit(1) });
        gpui::enable_headless_windows();
        gpui::Application::headless().with_assets(crate::art::Assets).run(|cx| {
            crate::art::load_fonts(cx);
            crate::keys::bind_all(cx, &Default::default());
            let (tx, mut rx) = tokio::sync::mpsc::channel(64);
            let token = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("token"); std::fs::write(&token, "tok").unwrap();
            let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| {
                // a hub on another machine: its pictures, never the engine
                let page = cx.new(|cx| super::BrowserPage::new(cx, "http://192.0.2.1:9".into(), "t1".into(), "tok".into(), tx, ""));
                let app = cx.new(|cx| { let mut a = crate::screens::text_bounds::test_app(w, cx, token); a.pair = None; a.usable = true; a });
                Desk { page, focus: cx.focus_handle(), typed: String::new(), did: vec![], app }
            })).unwrap();
            let any: gpui::AnyWindowHandle = window.into();
            let page = window.update(cx, |d, _, _| d.page.clone()).unwrap();
            let mut sent = |cx: &mut gpui::App, bar: bool, keys: &[&str]| -> Vec<serde_json::Value> {
                any.update(cx, |_, w, cx| {
                    w.draw(cx).clear();
                    let at = { let b = &page.read(cx).bar; if bar { b.bar_focus.clone() } else { b.focus.clone() } };
                    w.focus(&at);
                    for k in keys { w.draw(cx).clear(); w.dispatch_keystroke(gpui::Keystroke::parse(k).unwrap(), cx); }
                }).unwrap();
                let mut out = vec![];
                while let Ok(c) = rx.try_recv() { if let crate::hub::Command::Rpc(m, p, _) = c { if m == "bots.browser" && p.0["op"] != "viewport" { out.push(p.0); } } }
                out
            };
            let got = sent(cx, true, &["ctrl-a", "a", "b", "/", "c", "d", "enter"]);
            assert_eq!(got.last().map(|p| p["url"].clone()), Some("https://www.google.com/search?q=ab/cd".into()), "{got:?}");
            let got = sent(cx, false, &["ctrl-a", "/", "home", "pagedown"]);
            let got: Vec<_> = got.iter().filter(|p| p["op"] != "takeover").map(|p| p["key"].as_str().or(p["text"].as_str()).unwrap_or("").to_string()).collect();
            assert_eq!(got, ["ControlOrMeta+a", "/", "Home", "PageDown"], "the page's own keys");
            assert_eq!(window.read(cx).unwrap().typed, "", "nothing reaches the message box");
            // every key that a browser or the app could want, with the keyboard on the page and in the address field: who gets it (none is dead that did something before)
            let mut who = |cx: &mut gpui::App, bar: bool, key: &str| -> String {
                window.update(cx, |d, _, cx| { d.did.clear(); d.page.update(cx, |p, _| { p.bar.url = "http://u/".into(); p.bar.text = "old".into(); p.bar.edit = true; p.bar.fresh = false; }); }).unwrap();
                let got = sent(cx, bar, &[key]);
                window.update(cx, |d, w, cx| {
                    assert_eq!(d.typed, "", "{key} in the message box");
                    if let [a] = d.did[..] { assert!(got.is_empty(), "{key} twice: {got:?}"); return format!("app {a}") }
                    let b = &d.page.read(cx).bar;
                    if let Some(p) = got.last() { return format!("page {}", ["command", "key", "text"].iter().find_map(|k| p[*k].as_str()).unwrap_or("?")) }
                    if b.bar_focus.is_focused(w) { format!("field {}{}", b.text, if b.fresh { " selected" } else { "" }) } else if bar && b.focus.is_focused(w) { "to the page".into() } else { "nothing".into() }
                }).unwrap()
            };
            for (key, page, field) in [
                ("/", "page /", "field old/"), ("ctrl-a", "page ControlOrMeta+a", "field "), ("ctrl-l", "field http://u/ selected", "field http://u/ selected"), ("escape", "page Escape", "to the page"),
                ("home", "page Home", "field old"), ("end", "page End", "field old"), ("pageup", "page PageUp", "field old"), ("pagedown", "page PageDown", "field old"),
                ("alt-left", "page back", "app GoBack"), ("alt-right", "page forward", "app GoForward"),
                ("ctrl-=", "app TextBigger", "app TextBigger"), ("ctrl-+", "app TextBigger", "app TextBigger"), ("ctrl--", "app TextSmaller", "app TextSmaller"), ("ctrl-0", "app TextReset", "app TextReset"),
                ("ctrl-f", "app FindInThreadKey", "app FindInThreadKey"), ("ctrl-h", "app CycleLayers", "app CycleLayers"), ("f2", "app RenameThread", "app RenameThread"),
            ] { assert_eq!((who(cx, false, key).as_str(), who(cx, true, key).as_str()), (page, field), "{key}"); }
            crate::quit_later(cx);   // a quit before the loop runs is forgotten, and the test never ends
        });
    }
    #[cfg(target_os = "linux")]
    #[test] fn an_announced_picture_draws_only_its_own_pane_and_only_once_it_is_here() {
        let tmp = crate::tmp::dir("browser-quiet-home");
        let o = crate::screens::size_matrix::child("viewers::browser::tests::announcements_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: an_announced_picture_draws_only_its_own_pane_and_only_once_it_is_here runs it in a home of its own"]
    fn announcements_in_a_window() {
        use gpui::AppContext as _;
        use std::{cell::Cell, io::{Read, Write}, rc::Rc, sync::{atomic::{AtomicU32, Ordering::SeqCst}, Arc}, time::Duration};
        std::thread::spawn(|| { std::thread::sleep(Duration::from_secs(60)); eprintln!("still running after 60 s"); std::process::exit(1) });
        // the hub's newest picture, told apart by its width
        let wide = Arc::new(AtomicU32::new(40)); let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let at = l.local_addr().unwrap().to_string();
        let w = wide.clone(); std::thread::spawn(move || for s in l.incoming() {
            let mut s = s.unwrap(); let mut b = [0u8; 2048]; let _ = s.read(&mut b); let n = w.load(SeqCst); let mut jpg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut jpg).encode(&vec![90u8; n as usize * 30 * 3], n, 30, image::ExtendedColorType::Rgb8).unwrap();
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", jpg.len()); let _ = s.write_all(&jpg);
        });
        gpui::enable_headless_windows();
        gpui::Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            let token = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("token"); std::fs::write(&token, "tok").unwrap();
            // a thread of a linked machine: the hub's pictures, never the engine
            let show = |a: &mut crate::Backplane, open: &str, cx: &mut gpui::Context<crate::Backplane>| a.receive(crate::hub::Event::Picture(serde_json::json!({"shown": {"thread": {"id": "m~t1", "viewer": {"open": open}}}}), Default::default()), cx);
            let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| {
                let mut a = crate::screens::text_bounds::test_app(w, cx, token); (a.pair, a.usable) = (None, true);
                a.screens.attacher.target = Some(crate::screens::attach::Target { addr: at, token: "tok".into(), tls: false });
                show(&mut a, "", cx); a
            })).unwrap();
            cx.spawn(async move |cx| {
                let any: gpui::AnyWindowHandle = window.into();
                let draw = |cx: &mut gpui::AsyncApp| any.update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                let rest = async |cx: &mut gpui::AsyncApp, n: usize| for _ in 0..n { cx.background_executor().timer(Duration::from_millis(20)).await; draw(cx); };
                let (root, pane) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
                let r = root.clone(); window.update(cx, |_, _, cx| cx.observe_self(move |_, _| r.set(r.get() + 1)).detach()).unwrap();
                // how often the window and the pane ask to be drawn for `n` announcements of `owner`'s page; nothing else runs in between
                let told = |cx: &mut gpui::AsyncApp, owner: &str, n: u64| { let was = (root.get(), pane.get());
                    for i in 0..n { window.update(cx, |a, _, cx| a.receive(crate::hub::Event::BrowserShot(owner.into(), i), cx)).unwrap(); } (root.get() - was.0, pane.get() - was.1) };
                rest(cx, 10).await;
                assert!(window.update(cx, |a, _, _| a.screens.browser.is_none()).unwrap());
                assert_eq!((told(cx, "m~t1", 30), told(cx, "m~t2", 30)), ((0, 0), (0, 0)), "no browser pane: an announcement draws nothing");
                window.update(cx, |a, _, cx| show(a, "browser", cx)).unwrap(); draw(cx);
                let page = window.update(cx, |a, _, _| a.screens.browser.clone()).unwrap().expect("the pane is open").1;
                let p = pane.clone(); cx.update(|cx| cx.observe(&page, move |_, _| p.set(p.get() + 1)).detach()).unwrap();
                let shown = |cx: &mut gpui::AsyncApp| page.read_with(cx, |p, _| p.image.as_ref().map_or(0, |i| i.size(0).width.0)).unwrap();
                for _ in 0..250 { if shown(cx) == 40 { break } rest(cx, 1).await; } assert_eq!(shown(cx), 40, "the first picture comes");
                rest(cx, 40).await;
                assert_eq!(told(cx, "m~t2", 30), (0, 0), "another thread's page draws nothing here");
                // this thread's: the announcement draws nothing, each picture draws its pane once, and the last one stays
                for n in 41..46u32 {
                    wide.store(n, SeqCst); let before = pane.get();
                    assert_eq!(told(cx, "m~t1", 1), (0, 0), "the announcement itself");
                    for _ in 0..250 { if shown(cx) == n as i32 { break } rest(cx, 1).await; } assert_eq!(shown(cx), n as i32, "the announced picture comes");
                    assert_eq!(pane.get() - before, 1, "and draws its pane once");
                }
                rest(cx, 50).await; assert_eq!(shown(cx), 45);
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }
    /// A person's download fetched from the hub lands in the folder under its name, then under a name not taken; a refusal is said.
    #[test] fn takeover_is_said_first_then_again_while_the_person_goes_on_and_after_a_hand_back() {
        use super::Claim; use std::time::{Duration, Instant};
        let (mut c, t) = (Claim::default(), Instant::now()); let ms = Duration::from_millis(1);
        assert!(c.due(t) && c.taken); assert!(!c.due(t + Claim::AGAIN - ms), "not with every key");
        assert!(c.due(t + Claim::AGAIN)); assert!(!c.due(t + Claim::AGAIN + ms));
        c.taken = false; assert!(c.due(t + Claim::AGAIN + ms), "the hub gave it back");
        c.said(t + Claim::AGAIN * 2); assert!(!c.due(t + Claim::AGAIN * 2 + ms), "a toolbar command said it");
    }
    #[test] fn a_download_from_the_hub_lands_under_a_name_not_taken() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || for s in l.incoming().take(3) { let mut s = s.unwrap(); let mut b = [0u8; 2048]; let n = s.read(&mut b).unwrap(); let req = String::from_utf8_lossy(&b[..n]).to_string();
            let (st, body) = if req.contains("id=good") && req.contains("Bearer tok") { ("200 OK", "%PDF bytes") } else { ("404 Not Found", "no") };
            let _ = write!(s, "HTTP/1.1 {st}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()); });
        let d = crate::tmp::uncreated("hubdl");
        use crate::viewers::downloads::{fetch, Event, Source};
        let source = Source { addr: format!("127.0.0.1:{port}"), tls: false, token: "tok".into() };
        let save = |id: &str, name: &str| {
            let mut last = None;
            fetch(&source, &format!("/browser-download?id={id}"), &d, name, Default::default(), &Default::default(), |item| last = Some(item));
            last.unwrap()
        };
        assert!(matches!(save("good","report.pdf"),Event::Done{path,..} if path == d.join("report.pdf")));
        assert_eq!(std::fs::read(d.join("report.pdf")).unwrap(), b"%PDF bytes");
        assert!(matches!(save("good","report.pdf"),Event::Done{path,..} if path == d.join("report (2).pdf")));
        assert!(matches!(save("gone","x.bin"),Event::Failed{..}));
        assert!(!d.join("x.bin").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_frame_answer_is_read_whole_or_de_chunked() {
        let whole = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n\xff\xd8\x00".to_vec();
        assert_eq!(super::parse_response(&whole).unwrap(), (200, vec![0xff, 0xd8, 0]));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n\xff\xd8\r\n1\r\n\x00\r\n0\r\n\r\n".to_vec();
        assert_eq!(super::parse_response(&chunked).unwrap(), (200, vec![0xff, 0xd8, 0]));
        assert_eq!(super::parse_response(b"HTTP/1.1 404 Not Found\r\n\r\n").unwrap().0, 404);
        assert!(super::parse_response(b"nonsense").is_err());
    }
    // not `use super::*`: that glob brings gpui's own `test` attribute macro into scope and #[test] then expands into itself
    
    #[test] fn cef_engine_init_is_off_ui_thread_only_on_windows_without_external_pump_when_uninitialized() {
        assert!(super::async_engine_init(true, false, false));
        assert!(!super::async_engine_init(true, false, true));
        assert!(!super::async_engine_init(true, true, false));
        assert!(!super::async_engine_init(true, true, true));
        assert!(!super::async_engine_init(false, false, false));
        let (why, note) = super::fallback_banner("missing");
        assert!(why.contains("missing") && note.contains("missing"));
        let rep = super::starting_script_reply("report", "Opening the browser…", "");
        assert_eq!(rep["ok"], true);
        assert_eq!(rep["starting"], true);
        assert!(rep.get("mode").is_none());
        assert_eq!(rep["tabs"], 0);
        let nav = super::starting_script_reply("goto", "Opening the browser…", "");
        assert_eq!(nav["ok"], false);
        assert_eq!(nav["starting"], true);
    }
    #[test] fn remote_hub_and_far_threads_use_hub_frames_instead_of_local_cef() {
        assert!(!super::is_remote_browser("http://127.0.0.1:3797", "t1"));
        assert!(!super::is_remote_browser("http://localhost:3797", "t1"));
        assert!(!super::is_remote_browser("http://[::1]:3797", "t1"));
        assert!(super::is_remote_browser("https://linux-box.tail9e0cf2.ts.net", "t1"), "remote HTTPS hub must not spawn disconnected local CEF");
        assert!(super::is_remote_browser("http://192.168.1.50:3797", "t1"), "remote LAN hub must not spawn disconnected local CEF");
        assert!(super::is_remote_browser("http://127.0.0.1:3797", "pf4b0f8e~t1"), "paired far thread must drive remote hub browser");
    }
    #[test] fn repeated_404_polls_throttle_open_requests_until_5s_or_hub_disconnect() {
        let t0 = std::time::Instant::now();
        assert!(super::should_request_open(false, None, t0), "first 404 opens immediately");
        assert!(!super::should_request_open(false, Some(t0), t0 + std::time::Duration::from_millis(700)), "subsequent 404s within 5 s must not spam open");
        assert!(!super::should_request_open(false, Some(t0), t0 + std::time::Duration::from_secs(5)), "still throttled at exactly 5 s");
        assert!(super::should_request_open(false, Some(t0), t0 + std::time::Duration::from_millis(5001)), "retries once after >5 s");
        assert!(super::should_request_open(true, Some(t0), t0 + std::time::Duration::from_millis(200)), "hub disconnect bypasses the 5 s wait on reconnect");
    }
}
