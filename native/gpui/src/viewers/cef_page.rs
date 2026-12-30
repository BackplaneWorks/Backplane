//! The Browser tab on embedded Chromium (feature `cef`): toolbar (back, forward, reload, address, new tab), tab strip, and the page.
//! Windowed (cef.rs): the page is Chromium's own native child window, placed over the pane after every frame gpui draws (`after_frame`: the pane's
//! marker hitbox in the frame just drawn) and hidden while the pane is not drawn or anything drawn later covers it (a popover, a menu, a dialog);
//! the keyboard moves between gpui and Chromium with gpui's focus, and the client's own shortcuts pressed in the page come back to gpui first.
//! Off screen (the fallback): one gpui image repainted from CEF's frames, with the person's mouse, wheel, keys, IME text and focus going to the page. The agent drives the same page
//! over CDP: the engine's loopback port is handed to the hub (`bots.browser` op `attach`), and the person's first click takes the page over
//! (`takeover`, said again while they go on; the hub gives it back once they stop), the semantics of docs/browser-native.md.
use super::signin;
use super::cef::{self, native, Cur, Engine, ImplFileDialogCallback as _, Tab};
use crate::{hub::Command, screens::settings::Secret};
use gpui::{prelude::*, *};
use std::{ops::Range, sync::{Arc, Mutex}};

// A text service can commit without a printable key-down first.
fn commit_bar_text(bar: &mut String, fresh: &mut bool, text: &str) {
    if std::mem::take(fresh) { bar.clear(); }
    bar.push_str(text);
}

#[cfg(test)]
mod address_tests {
    #[test]
    fn first_commit_replaces_the_address_and_the_next_continues_it() {
        let mut bar = String::from("https://example.org/old");
        let mut fresh = true;
        super::commit_bar_text(&mut bar, &mut fresh, "回");
        super::commit_bar_text(&mut bar, &mut fresh, "路");
        assert_eq!(bar, "回路");
        assert!(!fresh);
    }
}

pub struct CefPage {
    popup: Option<cef::Popup>,
    tools: Entity<super::browser_tools::BrowserTools>,
    pub header_owner: Option<WeakEntity<crate::Backplane>>,
    tabs: Vec<Arc<Tab>>, active: usize, focus: FocusHandle, bar_focus: FocusHandle, bar_text: String, bar_edit: bool,
    bounds: Arc<Mutex<Option<Bounds<Pixels>>>>, image: Option<Arc<RenderImage>>, retired: Vec<Arc<RenderImage>>,
    wake: async_channel::Sender<()>, hub: tokio::sync::mpsc::Sender<Command>, owner: String, port: u16,
    pub claim: super::browser::Claim, press_seen: u64, pub light: bool, /** what a new or empty tab opens (the hub's start page) */ pub start: String, fresh: bool, sample: [u8; 3], lat_probe: Option<(std::time::Instant, [u8; 3])>, lat_ms: f64, stats: (u32, u32, usize), buttons: u32, visible: bool, composing: bool, attached: Vec<String>, pub status: String, last_mouse: (i32, i32),
    /// windowed: the client window (None until the first render decides; Some(None): off screen), the pane's marker hitbox in the last frame,
    /// where each tab's child was put (by tab), whether something drawn later covers the pane, gpui keys from the page waiting for a window
    host: Option<Option<native::Host>>, marker: Arc<Mutex<Option<HitboxId>>>, placed: std::collections::HashMap<usize, (Option<native::R>, u64)>, covered: bool,
    from_page: Vec<(std::sync::Weak<Tab>, String, cef::KeyEvent)>, lat_native: Arc<Mutex<f64>>, focus_handoff: super::cef_focus::FocusHandoff, pending_self_blur_seq: Option<u64>, dispatching: Arc<std::sync::atomic::AtomicBool>, subs: Vec<Subscription>,
    /// windowed: the client windows whose frames place the page (the main window, the viewer's own window: screens/detach.rs), and whether
    /// a move between them failed on this platform (the page then says to dock the viewer back instead of drawing over the wrong window)
    watched: Vec<native::Host>, stranded: bool,
    /// what the hub's helper says of the owner's page (screens/browser_reveal.rs), and the tab this page opened by itself with its address
    binding: crate::screens::browser_reveal::Binding, own: Option<(usize, String)>,
    /// the helper this page was attached to went away: the next attach only puts the page back
    again: bool,
    /// Request and tab identities for the initial, automatic attach only.
    first_pending: Option<(u64, u64)>,
    /// a sign-in open in the person's own browser (signin.rs)
    signing: Option<(Arc<signin::Going>, u64)>, // attempt and destination tab id
}

impl CefPage {
    pub fn new(cx: &mut Context<Self>, owner: String, hub: tokio::sync::mpsc::Sender<Command>, port: u16, tools: Entity<super::browser_tools::BrowserTools>) -> Self {
        cx.observe(&tools, |_,_,cx| cx.notify()).detach();
        if cef::EXTERNAL_PUMP { drive_pump(cx); }
        let (wake, rx) = async_channel::bounded::<()>(1);
        cx.spawn(async move |weak, cx| {
            while rx.recv().await.is_ok() {
                if weak.update(cx, |this, cx| this.pump(cx)).is_err() { break }
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await; // at most ~60 repaints a second
            }
        }).detach();
        CefPage { signing: None, popup: None, tools, header_owner: None, tabs: Vec::new(), active: 0, focus: cx.focus_handle(), bar_focus: cx.focus_handle(), bar_text: String::new(), bar_edit: false, bounds: Arc::default(), image: None, retired: Vec::new(), wake, hub, owner, port, claim: Default::default(), press_seen: 0, light: false, start: "about:blank".into(), fresh: false, sample: [0; 3], lat_probe: None, lat_ms: -1.0, buttons: 0, visible: false, composing: false, attached: Vec::new(), status: String::new(), stats: (0, 0, 0), last_mouse: (0, 0),
            host: None, marker: Arc::default(), placed: Default::default(), covered: false, from_page: Vec::new(), lat_native: Arc::new(Mutex::new(-1.0)), focus_handoff: super::cef_focus::FocusHandoff::new(), pending_self_blur_seq: None, dispatching: Arc::default(), subs: Vec::new(), watched: Vec::new(), stranded: false, binding: Default::default(), own: None, again: false, first_pending: None }
    }
    pub(super) fn settled(&self) -> Option<&'static str> {
        let tab = self.tab()?;
        let state = tab.st.lock().unwrap();
        if !state.load_error.is_empty() { return Some("error"); }
        if state.loading || state.url.is_empty() { return None; }
        let shown = if tab.windowed() {
            self.placed.get(&(Arc::as_ptr(tab) as usize)).is_some_and(|(rect, handle)| rect.is_some() && *handle != 0)
        } else { self.image.is_some() };
        shown.then_some("ready")
    }
    fn windowed(&self) -> bool { matches!(self.host, Some(Some(_))) }
    /// First render: windowed when the client's window can be Chromium's parent and BACKPLANE_CEF_OSR is not set, else off screen; said in the log.
    fn decide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use raw_window_handle::HasWindowHandle;
        let raw = HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw());
        let host = raw.and_then(native::Host::of);
        let why = if std::env::var_os("BACKPLANE_CEF_OSR").is_some_and(|v| !v.is_empty() && v != "0") { "BACKPLANE_CEF_OSR is set" } else if host.is_none() { "the window cannot parent a native child (Wayland?)" } else { "" }; // i18n-ok: the log says why (never on screen)
        let host = if why.is_empty() { host } else { None };
        eprintln!("GPUI_LOG {{\"cef_mode\":\"{}\",\"why\":{},\"host\":\"{:?}\"}}", if host.is_some() { "windowed" } else { "offscreen" }, serde_json::Value::String(why.into()), host);
        self.host = Some(host);
        if let Some(h) = host { self.watch(h, window, cx); }
    }
    /// windowed: the client window of this frame as CEF's parent names it
    fn host_of(window: &Window) -> Option<native::Host> { use raw_window_handle::HasWindowHandle; HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw()).and_then(native::Host::of) }
    /// windowed: `window`'s frames place the page and its focus moves the keyboard (once per window)
    fn watch(&mut self, h: native::Host, window: &mut Window, cx: &mut Context<Self>) {
        if self.watched.contains(&h) { return }
        self.watched.push(h);
        let weak = cx.entity().downgrade();
        window.on_frame_drawn(move |window, cx| weak.update(cx, |this, cx| this.after_frame(window, cx)).is_ok());
        // the keyboard follows gpui's focus: onto the page, Chromium's window has it; off the page (only while this window is the active one,
        // so another program's never is taken), the client's window has it again
        self.subs.push(cx.on_focus(&self.focus, window, |this, _, _| {
            this.pending_self_blur_seq = None;
            this.focus_handoff.on_host_focus();
            if let Some(t) = this.tab() { t.give_keyboard(true); }
        }));
        self.subs.push(cx.on_blur(&self.focus, window, |this, window, cx| {
            let self_blur = this.pending_self_blur_seq.take();
            if window.is_window_active() {
                if let Some(plan_seq) = self_blur {
                    if let Some(t) = this.tab().cloned()
                        && let Some(press_seq) = native::fresh_press_seq_after(t.outer(), plan_seq)
                        && this.focus_handoff.recover_click_after_yank(t.focus_id, press_seq)
                    {
                        window.focus(&this.focus);
                        this.bar_edit = false;
                        t.give_keyboard(true);
                        this.take_over();
                        let weak = cx.entity().downgrade();
                        window.defer(cx, move |window, cx| {
                            window.refresh();
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                        return;
                    }
                    this.focus_handoff.on_host_blur(plan_seq);
                    for t in &this.tabs { native::clear_press_up_to(t.outer(), plan_seq); }
                } else {
                    let outers: Vec<u64> = this.tabs.iter().map(|t| t.outer()).collect();
                    let seq = native::clear_presses(&outers);
                    this.focus_handoff.on_host_blur(seq);
                    if let Some(t) = this.tab().cloned() {
                        t.yank_keyboard_up_to(seq);
                        if let Some(press_seq) = native::fresh_press_seq_after(t.outer(), seq)
                            && this.focus_handoff.recover_click_after_yank(t.focus_id, press_seq)
                        {
                            window.focus(&this.focus);
                            this.bar_edit = false;
                            t.give_keyboard(true);
                            this.take_over();
                            let weak = cx.entity().downgrade();
                            window.defer(cx, move |window, cx| {
                                window.refresh();
                                let _ = weak.update(cx, |_, cx| cx.notify());
                            });
                        }
                    }
                }
            }
        }));
        self.subs.push(cx.observe_window_activation(window, |this, window, _| { if !window.is_window_active() { this.on_window_deactivate(); } }));
    }
    /// windowed: every tab moved into the client window `to` (the viewer popped out into its own window, or docked back: screens/detach.rs),
    /// placed there by that window's next frame. Called before the window it leaves closes, whose children would go with it.
    pub fn move_to(&mut self, to: native::Host) {
        let Some(Some(now)) = self.host else { return };
        if now == to { return }
        let ok = self.tabs.iter().all(|t| t.rehost(to));
        eprintln!("GPUI_LOG {}", serde_json::json!({"cef_move": format!("{to:?}"), "ok": ok}));
        self.stranded = !ok; self.host = Some(Some(to)); self.placed.clear(); self.covered = false;
    }
    fn on_window_deactivate(&mut self) {
        self.pending_self_blur_seq = None;
        let outers: Vec<u64> = self.tabs.iter().map(|t| t.outer()).collect();
        self.focus_handoff.on_window_deactivate(native::clear_presses(&outers));
    }
    /// windowed, after every frame gpui drew: each tab's child over the pane (the active one, when the pane was drawn and nothing drawn later covers
    /// it) or hidden (the rest). A sliver under 12 px (a splitter's grip at the pane's edge) does not count as covering.
    fn after_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // a window the page is not in now (the viewer left it for its own window, or came back) places nothing
        if Self::host_of(window) != self.host.flatten() { return }
        if self.stranded { for t in &self.tabs { if t.outer() != 0 { t.place(None); } } self.placed.clear(); return }
        let seen = self.marker.lock().unwrap().and_then(|id| window.hitbox_drawn_after(id));
        let over = seen.as_ref().map_or(false, |(_, o)| o.iter().any(|b| f32::from(b.size.width) >= 12. && f32::from(b.size.height) >= 12.));
        if over != self.covered { self.covered = over; cx.notify(); }
        let scale = if cfg!(target_os = "macos") { 1.0 } else { window.scale_factor() };
        let at = seen.filter(|_| !over).map(|(b, _)| native::R { x: (f32::from(b.origin.x) * scale).round() as i32, y: (f32::from(b.origin.y) * scale).round() as i32,
            w: (f32::from(b.size.width) * scale).round() as i32, h: (f32::from(b.size.height) * scale).round() as i32 }).filter(|r| r.w > 0 && r.h > 0);
        for (i, t) in self.tabs.iter().enumerate() {
            if t.outer() == 0 { continue }
            let want = if i == self.active { at } else { None };
            let key = Arc::as_ptr(t) as usize;
            // (again once Chromium's own window exists: the first placement may have found only the container)
            if self.placed.get(&key) != Some(&(want, t.native())) { t.place(want); self.placed.insert(key, (want, t.native())); }
        }
        self.placed.retain(|k, _| self.tabs.iter().any(|t| Arc::as_ptr(t) as usize == *k));
    }
    fn tab(&self) -> Option<&Arc<Tab>> { self.tabs.get(self.active) }
    fn new_tab(&mut self, url: &str, cx: &mut Context<Self>) {
        let (w, h) = self.bounds.lock().unwrap().map(|b| (f32::from(b.size.width) as u32, f32::from(b.size.height) as u32)).unwrap_or((900, 600));
        let t = Tab::open(url, w, h, 1.0, self.wake.clone(), self.host.flatten());
        self.tabs.push(t); self.active = self.tabs.len() - 1; self.image = None; self.bar_text = url.to_string(); self.bar_edit = false; cx.notify();
    }
    /// A tab this page opens by itself: until the person uses it, the agent's page goes on in it (tools/browser `handedOver`).
    fn own_tab(&mut self, url: &str, cx: &mut Context<Self>) {
        self.new_tab(url, cx);
        self.own = self.tab().map(|t| (Arc::as_ptr(t) as usize, url.to_string()));
    }
    /// The hub's tabs info for this owner. A helper that started again, with a page of its own for the agent: that page opens here, and is attached.
    pub fn heard(&mut self, tabs: &str, cx: &mut Context<Self>) {
        use crate::screens::browser_reveal::Heard;
        let here = self.tab().map(|t| t.st.lock().unwrap().url.clone());
        match self.binding.heard(tabs) {
            Heard::Open(url) if !self.claim.taken && here.as_deref().is_some_and(|u| u != url) => self.own_tab(&url, cx),
            Heard::Open(_) | Heard::Again if here.is_some() => { self.again = true; self.attached.clear(); self.attach(); }
            _ => {}
        }
    }
    fn rpc(&self, params: serde_json::Value) { let _ = self.hub.try_send(Command::Rpc("bots.browser".into(), Secret(params), "cef")); }
    /// Register the engine's CDP endpoint with the hub for this owner (the hub's helper attaches to the tabs named here), again when the tab set changes.
    fn attach(&mut self) {
        let Some(t) = self.tab() else { return };
        // A URL or DevTools target update can wake us before the first reply.
        // Do not let a second, ordinary attach supersede the live-page check.
        if self.first_pending.is_some_and(|(_, tab)| tab == t.focus_id) { return }
        let id = t.id.load(std::sync::atomic::Ordering::Relaxed); if id == 0 { return }
        let (url, tab) = (t.st.lock().unwrap().url.clone(), Arc::as_ptr(t) as usize);
        let Some(target) = t.target() else { return }; // (its answer wakes the page)
        let key = format!("{id}|{target}|{url}"); if self.attached.last() == Some(&key) { return }
        let first = self.attached.is_empty() && !self.again && self.own.as_ref().is_some_and(|(k, _)| *k == tab);
        self.attached.push(key);
        let targets = self.tabs.iter().map(|t| t.st.lock().unwrap().url.clone()).collect::<Vec<_>>();
        let own = self.own.as_ref().filter(|(k, _)| *k == tab && !self.claim.taken && (first || !self.binding.bound())).map(|(_, u)| u.clone());
        let again = std::mem::take(&mut self.again);
        let mut args = serde_json::json!({"bot": self.owner, "op": "attach", "target": target, "start": own.is_some(), "seed": own, "again": again, "endpoint": format!("http://127.0.0.1:{}", self.port), "active": self.active, "urls": targets});
        if first && own.is_some() {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x6273000000000000);
            let tag = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            args["preferLive"] = true.into();
            self.first_pending = Some((tag, self.tabs[self.active].focus_id));
            if self.hub.try_send(Command::Ask("bots.browser".into(), args, tag)).is_err() {
                self.first_pending = None;
                self.attached.pop();
                if !self.hub.is_closed() { let _ = self.wake.try_send(()); }
            }
        } else { self.rpc(args); }
    }
    /// A late answer must never replace a tab the person has since chosen.
    pub(super) fn first_answer(&mut self, id: u64, reply: &serde_json::Value) -> bool {
        let Some((tag, tab)) = self.first_pending else { return false };
        if tag != id { return false }
        self.first_pending = None;
        let Some(t) = self.tab() else { return false };
        if t.focus_id != tab || self.tabs.len() != 1 { return false }
        if self.claim.taken || reply["result"].get("live").is_none() { let _ = self.wake.try_send(()); }
        if self.claim.taken { return false }
        // Standalone CEF still works with an older hub or without a helper.
        if reply["result"].is_null() && !super::browser::is_remote_attach_error(&crate::hub::rpc_error(reply))
            && t.st.lock().unwrap().url == "about:blank" && self.start != "about:blank" {
            t.navigate(&self.start);
        }
        true
    }
    /// OSR has no native dialog: gpui's path picker answers CEF's file dialog.
    fn file_dialog(&mut self, d: cef::Dialog, cx: &mut Context<Self>) {
        // test hook (no portal on a bare Xvfb): answer with this file instead of asking the person
        if let Some(f) = std::env::var_os("BACKPLANE_CEF_TEST_FILE").filter(|f| !f.is_empty()) { let mut l = cef::CefStringList::new(); l.append(&f.to_string_lossy()); d.cb.cont(Some(&mut l)); return }
        let rx: std::pin::Pin<Box<dyn std::future::Future<Output = Option<Vec<std::path::PathBuf>>>>> = if d.save {
            let r = cx.prompt_for_new_path(&crate::plat::user_home().unwrap_or_default(), None);
            Box::pin(async move { r.await.ok().and_then(|r| r.ok()).flatten().map(|p| vec![p]) })
        } else {
            let r = cx.prompt_for_paths(PathPromptOptions { files: !d.folder, directories: d.folder, multiple: d.multiple, prompt: None });
            Box::pin(async move { r.await.ok().and_then(|r| r.ok()).flatten() })
        };
        let cb = d.cb;
        cx.spawn(async move |_, _| {
            let paths = rx.await;
            match paths { Some(p) if !p.is_empty() => { let mut l = cef::CefStringList::new(); for x in p { l.append(&x.to_string_lossy()); } cb.cont(Some(&mut l)); } _ => cb.cancel() }
        }).detach();
    }
    /// Whether the person's input takes the page over; input in a page they have already starts the hub's idle time again.
    fn drain_focus_events(&mut self) -> bool {
        let (mut person, mut input) = (false, false);
        let active_id = self.tab().map(|t| t.focus_id);
        for t in &self.tabs {
            let mut st = t.st.lock().unwrap();
            let ev = super::cef_focus::TabFocusEvents {
                click_seq: std::mem::take(&mut st.click_seq),
                key_seq: std::mem::take(&mut st.key_seq),
                got_focus_seq: std::mem::take(&mut st.got_focus_seq),
                took_focus_seq: std::mem::take(&mut st.took_focus_seq),
            };
            input |= Some(t.focus_id) == active_id && (ev.click_seq > 0 || ev.key_seq > 0);
            if self.focus_handoff.on_pump_tab(t.focus_id, ev, Some(t.focus_id) == active_id) {
                person = true;
            }
        }
        // a press in a page that has the keyboard already brings no focus callback, only its own wake
        if let Some(seq) = self.tab().and_then(|t| native::fresh_press_seq_after(t.outer(), self.press_seen)) { self.press_seen = seq; input = true; }
        if input { self.go_on(); }
        person
    }
    /// Frames, popups, closed tabs, address changes: everything CEF's callbacks left for the main thread.
    fn pump(&mut self, cx: &mut Context<Self>) {
        let person = self.drain_focus_events();
        let (mut popups, mut dialogs) = (Vec::new(), Vec::new());
        let mut requests=Vec::new();
        let mut transfers=Vec::new();
        for t in &self.tabs {
            let mut st = t.st.lock().unwrap();
            popups.append(&mut st.popup_tabs);
            dialogs.append(&mut st.dialogs);
            transfers.append(&mut st.transfers);
            requests.extend(st.requests.drain(..).map(|r|(t.clone(),r)));
            self.from_page.extend(st.keys.drain(..).map(|(ks, e)| (Arc::downgrade(t), ks, e)));
        }
        for item in transfers { self.tools.update(cx,|tools,cx|tools.put(item.into_transfer(),cx)); }
        for (tab,request) in requests {
            match request {
                cef::Request::Popup(menu)=>self.popup=Some(menu),
                cef::Request::Open(url)=>self.new_tab(&url,cx),
                cef::Request::SignIn(url)=>if self.tab().is_some_and(|t| Arc::ptr_eq(t, &tab)) { self.sign_in(&url,cx); },
                cef::Request::Clipboard(s)=>cx.write_to_clipboard(ClipboardItem::new_string(s)),
                cef::Request::Image(bytes)=>cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png,bytes))),
                cef::Request::Error(e)=>self.status=e,
                cef::Request::Save(url)=>{
                    let name=super::downloads::safe_name(url.split(['?','#']).next().unwrap_or("").rsplit('/').next().unwrap_or(""));
                    let picker=cx.prompt_for_new_path(&super::downloads::downloads_folder(),Some(&name));
                    cx.spawn(async move |_,_| {
                        if let Ok(Ok(Some(path)))=picker.await { tab.save_as(url,path); }
                    }).detach();
                }
                cef::Request::Page(html)=>{
                    let picker=cx.prompt_for_new_path(&super::downloads::downloads_folder(),Some("page.html"));
                    cx.spawn(async move |this,cx|{
                        if let Ok(Ok(Some(path)))=picker.await {
                            let result=cx.background_executor().spawn(async move{ std::fs::write(path,html) }).await;
                            if let Err(e)=result {let _=this.update(cx,|p,cx|{p.status=e.to_string();cx.notify();});}
                        }
                    }).detach();
                }
            }
        }
        for t in popups { self.tabs.push(t); self.active = self.tabs.len() - 1; self.image = None; self.bar_edit = false; }
        for d in dialogs { self.file_dialog(d, cx); }
        if person { self.take_over(); }
        let before = self.tabs.len();
        let act = self.tabs.get(self.active).cloned();
        self.tabs.retain(|t| !t.st.lock().unwrap().closed);
        if self.tabs.len() != before && self.signing.as_ref().is_some_and(|(_, id)| !self.tabs.iter().any(|t| t.focus_id == *id)) {
            self.signing = None;
        }
        if self.tabs.len() != before { self.active = act.and_then(|a| self.tabs.iter().position(|t| Arc::ptr_eq(t, &a))).unwrap_or(self.tabs.len().saturating_sub(1)); self.image = None; }
        if self.tabs.is_empty() && self.host.is_some() { self.new_tab(&self.start.clone(), cx); }
        if let Some(t) = self.tab().cloned() {
            if let Some(f) = t.take_frame() {
                // the probe pixel (page x,y 350,350, a square the bench page flips on click) and a resize probe: how long from the input to a painted frame that shows it
                let px = |x: u32, y: u32| -> [u8; 3] { let i = ((y.min(f.h.saturating_sub(1)) * f.w + x.min(f.w.saturating_sub(1))) * 4) as usize; f.bgra.get(i..i + 3).map_or([0; 3], |p| [p[0], p[1], p[2]]) };
                self.sample = px(350, 350);
                if let Some((t0, old)) = self.lat_probe { if self.sample != old { self.lat_ms = t0.elapsed().as_secs_f64() * 1e3; self.lat_probe = None; } }
                self.stats = (f.w, f.h, f.bgra.chunks(4).step_by(97).filter(|p| p[0] < 240 || p[1] < 240 || p[2] < 240).count()); if let Some(buf) = image::RgbaImage::from_raw(f.w, f.h, f.bgra) { // CEF paints BGRA, which is what gpui's RenderImage holds
                if let Some(old) = self.image.replace(Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))) { self.retired.push(old); } } }
            if !self.bar_edit { let u = t.st.lock().unwrap().url.clone(); if u != self.bar_text { self.bar_text = u; } }
            if t.ready() { self.attach(); }
        }
        cx.notify();
    }
    pub fn set_visible(&mut self, v: bool) {
        if self.visible != v { self.visible = v; if let Some(t) = self.tab() { t.hidden(!v); } }
    }
    fn local(&self, p: Point<Pixels>) -> (i32, i32) {
        let o = self.bounds.lock().unwrap().map(|b| b.origin).unwrap_or_default();
        (f32::from(p.x - o.x) as i32, f32::from(p.y - o.y) as i32)
    }
    fn mods(m: &Modifiers, buttons: u32) -> u32 { cef::flags(m.shift, m.control, m.alt, false, false, false) | if m.platform { cef::COMMAND } else { 0 } | buttons }
    fn take_over(&mut self) { if self.claim.due(std::time::Instant::now()) { self.rpc(serde_json::json!({"bot": self.owner, "op": "takeover"})); } }
    /// The person goes on with a page they have (a press, a key, a wheel, the toolbar): the hub's idle time starts again. Takes nothing over by itself.
    fn go_on(&mut self) { if self.claim.taken { self.take_over(); } }
    /// The page back to the agent at once (the e2e's `handback` step: a person has no button for it, the hub does it when they stop).
    /// windowed: the keyboard goes back to the client via render (gated by window activity), so an inactive window never steals OS focus
    fn hand_back(&mut self, cx: &mut Context<Self>) {
        if self.claim.taken {
            self.claim.taken = false;
            self.rpc(serde_json::json!({"bot": self.owner, "op": "handback"}));
            if self.windowed() {
                let origin = self.tab().map(|t| t.focus_id);
                let outers: Vec<u64> = self.tabs.iter().map(|t| t.outer()).collect();
                self.focus_handoff.request_blur(origin, native::clear_presses(&outers));
            }
            cx.notify();
        }
    }
    /// Signs in to the site of `url` in the person's own browser and brings the site's session back (signin.rs). Google's own sites just open there.
    fn sign_in(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.tab().cloned() else { return };
        if self.signing.is_some() { return }
        if signin::host(url).is_none_or(|h| signin::google(&h)) {
            let here = tab.st.lock().unwrap().url.clone(); cx.open_url(if url.is_empty() { &here } else { url });
            self.status = "Google's own sites stay in your browser".into(); cx.notify(); return; // i18n-ok: drawn through trs
        }
        let Some(b) = signin::installed() else {
            cx.open_url(url); self.status = "To bring a sign-in back here, install Chrome, Edge, Brave or Chromium".into(); cx.notify(); return; // i18n-ok: drawn through trs
        };
        self.take_over();
        // Google's page in a window of its own: the page that opened it is the one that gets the session
        let (refused, opener) = { let st = tab.st.lock().unwrap(); (signin::refuses(&st.url), st.opener.upgrade()) };
        let dest = opener.filter(|o| refused && self.tabs.iter().any(|t| Arc::ptr_eq(t, o))).unwrap_or_else(|| tab.clone());
        let before = dest.st.lock().unwrap().url.clone();
        let (going, done) = signin::start(b, url.to_string(), self.port, dest.target().unwrap_or_default());
        let going = Arc::new(going);
        let pending = Arc::downgrade(&going);
        self.signing = Some((going, dest.focus_id)); self.status.clear(); cx.notify();
        cx.spawn(async move |this, cx| {
            let r = done.recv().await.unwrap_or(Err(signin::Failed::Engine));
            let _ = this.update(cx, |this, cx| {
                // Cancel or closing the destination drops this attempt. Leave any newer one alone.
                let Some(g) = pending.upgrade() else { return };
                this.signing = None;
                cx.notify();
                if dest.st.lock().unwrap().closed { return }
                let name = g.name;
                eprintln!("GPUI_LOG {}", serde_json::json!({"cef_signin": match &r { Ok((n, _)) => format!("{n} cookies"), Err(e) => format!("{e:?}") }}));
                match r {
                    Ok((n, page)) => {
                        let current = dest.st.lock().unwrap().url.clone();
                        let selected = this.tab().is_some_and(|t| Arc::ptr_eq(t, &tab));
                        match signin::on_return(&before, &current, &g.base, selected) {
                            signin::Return::Open { focus } => {
                                dest.navigate(&page);
                                let _ = g.opened.send(());
                                // Leave a popup alone if the person has put it to another use.
                                let popup = !Arc::ptr_eq(&dest, &tab) && {
                                    let st = tab.st.lock().unwrap();
                                    !st.closed && signin::refuses(&st.url)
                                };
                                if focus && (popup || Arc::ptr_eq(&dest, &tab)) {
                                    if let Some(i) = this.tabs.iter().position(|t| Arc::ptr_eq(t, &dest)) { this.active = i; this.image = None; }
                                }
                                if popup { tab.close(); }
                            }
                            signin::Return::Stay => this.status = format!("Signed in to {}. You can open the page now.", g.base), // i18n-ok: drawn through trs
                        }
                        if n == 0 { this.status = format!("No sign-in came back from {name}"); } // i18n-ok: drawn through trs
                    }
                    Err(signin::Failed::Cancelled) => {}
                    Err(signin::Failed::NoWindow) => this.status = format!("{name} did not open. Close any sign-in window still open and try again"), // i18n-ok: drawn through trs
                    Err(signin::Failed::Engine) => this.status = "The sign-in could not be brought here. Try again".into(), // i18n-ok: drawn through trs
                }
            });
        }).detach();
    }
    /// The line over the page while its sign-in belongs in the person's own browser: what to do, and the one button.
    fn sign_in_line(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = |n: &str| crate::theme::color(self.light, n);
        let cancel = self.signing.as_ref().map(|(g, _)| Arc::downgrade(g));
        let (text, label) = if let Some((g, _)) = &self.signing {
            (format!("Sign in to {} in the {} window, then close it", g.base, g.name), "Cancel".to_string()) // i18n-ok: drawn through trs
        } else {
            let st = self.tab()?.st.lock().unwrap();
            if !signin::refuses(&st.url) { return None }
            let own = st.site.is_empty() || signin::host(&st.site).is_some_and(|h| signin::google(&h));
            let label = match signin::installed_once() { Some(b) if !own => format!("Sign in with {}", b.name), _ => "Open in your browser".into() }; // i18n-ok: drawn through trs
            ("Google does not allow signing in here".to_string(), label) // i18n-ok: drawn through trs
        };
        Some(div().id("cef-signin").flex_none().min_w_0().h(crate::scale::tpx(30.)).px_2().gap_2().bg(c("panel")).border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("text")).flex().items_center()
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(crate::i18n::trs(&text)))
            .child(div().id("cef-signin-go").flex_none().px_2().py(px(2.)).border_1().border_color(c("line")).text_color(c("accent")).cursor_pointer().hover(|s| s.bg(c("raise"))).child(crate::i18n::trs(&label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(request) = &cancel {
                        if request.upgrade().is_some() { this.signing = None; cx.notify(); }
                        return;
                    }
                    let site = this.tab().map(|t| t.st.lock().unwrap().site.clone()).unwrap_or_default();
                    this.sign_in(&site, cx);
                })))
            .into_any_element())
    }
    fn go(&mut self, cx: &mut Context<Self>) {
        let raw = self.bar_text.trim().to_string(); if raw.is_empty() { return }
        let url = if raw.contains("://") || raw.starts_with("about:") || raw.starts_with("file:") { raw } else if raw.contains(' ') || !raw.contains('.') && !raw.starts_with("localhost") { super::chrome::search_url(&raw) } else if raw.starts_with("localhost") || raw.starts_with("127.") { format!("http://{raw}") } else { format!("https://{raw}") };
        self.take_over(); if let Some(t) = self.tab() { t.navigate(&url); }
        self.bar_edit = false; cx.notify();
    }
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke; let m = &k.modifiers;
        if k.key=="escape" && self.popup.take().is_some() { cx.stop_propagation(); cx.notify(); return }
        if self.bar_focus.is_focused(window) {
            // the address is selected when the field is entered: the first thing typed replaces it
            if (m.control || m.platform) && k.key == "l" { self.act(super::chrome::Act::FocusBar, window, cx); cx.stop_propagation(); return }
            if self.fresh && !matches!(k.key.as_str(), "enter" | "escape" | "left" | "right" | "tab" | "home" | "end" | "pageup" | "pagedown") && !(m.control && k.key != "v" && k.key != "a") { self.bar_text.clear(); self.fresh = false; }
            match k.key.as_str() {
                "enter" => self.go(cx),
                "escape" => { self.bar_edit = false; window.focus(&self.focus); }
                "backspace" => { self.bar_text.pop(); self.bar_edit = true; }
                "v" if m.control || m.platform => { if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) { self.bar_text.push_str(t.lines().next().unwrap_or("")); self.bar_edit = true; } }
                "a" if m.control || m.platform => { self.bar_text.clear(); self.bar_edit = true; }
                _ => if let Some(c) = &k.key_char { if !m.control && !m.platform { self.bar_text.push_str(c); self.bar_edit = true; } },
            }
            cx.stop_propagation(); cx.notify(); return;
        }
        let Some(t) = self.tab().cloned() else { return };
        if k.key == "f12" || ((m.control || m.platform) && m.shift && k.key == "i") { t.devtools(); cx.stop_propagation(); return }
        if self.windowed() && (m.control || m.platform) && !m.alt && !m.shift && k.key == "l" { self.act(super::chrome::Act::FocusBar, window, cx); cx.stop_propagation(); return }
        // windowed: a chord the page passed to the client: the client's bindings have it (and the page gets it back when none does)
        if self.windowed() && self.dispatching.load(std::sync::atomic::Ordering::Relaxed) { return }
        // windowed with the keyboard on the client's window while the page has gpui's focus: the page takes the keyboard, with this key
        if self.windowed() { t.give_keyboard(true); }
        self.take_over();
        let mods = Self::mods(m, 0);
        if (m.control || m.platform) && !m.alt {
            let cmd = match k.key.as_str() { "c" => "copy", "x" => "cut", "v" => "paste", "a" => "all", "z" if m.shift => "redo", "z" => "undo", "y" => "redo", "l" => { self.act(super::chrome::Act::FocusBar, window, cx); cx.stop_propagation(); return } , _ => "" };
            if !cmd.is_empty() { t.edit(cmd); cx.stop_propagation(); return }
        }
        if let Some(vk) = cef::vk(&k.key) {
            t.key(0, mods, vk, vk, vk as u16);
            if let Some(c) = &k.key_char { if !(m.control || m.platform) { for u in c.encode_utf16() { t.key(2, mods, vk, vk, u); } } }
            else if k.key == "enter" { t.key(2, mods, 13, 13, 13); }
        } else if let Some(c) = &k.key_char { for u in c.encode_utf16() { t.key(2, mods, 0, 0, u); } }
        cx.stop_propagation();
    }
    fn key_up(&mut self, e: &KeyUpEvent, window: &mut Window) {
        if self.bar_focus.is_focused(window) { return }
        if let (Some(t), Some(vk)) = (self.tab(), cef::vk(&e.keystroke.key)) { t.key(1, Self::mods(&e.keystroke.modifiers, 0), vk, vk, vk as u16); }
    }
    pub(super) fn act(&mut self, a: super::chrome::Act, window: &mut Window, cx: &mut Context<Self>) {
        use super::chrome::Act::*;
        self.go_on();
        match a {
            Back => { if let Some(t) = self.tab() { t.back(); } } Forward => { if let Some(t) = self.tab() { t.forward(); } }
            Reload => { if let Some(t) = self.tab() { if t.st.lock().unwrap().loading { t.stop() } else { t.reload() } } }
            NewTab => { self.new_tab(&self.start.clone(), cx); window.focus(&self.bar_focus); self.bar_edit = true; self.bar_text.clear(); }
            Select(i) => { if let Some(i) = tab_index(&self.tabs, &i) { self.active = i; self.image = None; if let Some(t) = self.tab() { t.hidden(false); t.resize(1, 1, 1.0); } } cx.notify(); }
            Close(i) => { if let Some(t) = tab_index(&self.tabs, &i).and_then(|i| self.tabs.get(i)) { t.close(); } }
            FocusBar => { window.focus(&self.bar_focus); self.bar_edit = true; self.bar_text = self.tab().map(|t| t.st.lock().unwrap().url.clone()).unwrap_or_default(); self.fresh = true; cx.notify(); }
        }
    }
}

/// Windows: the windows under the client's (the report's diagnosis of a windowed page); elsewhere none.
fn hwnds(t: &Tab) -> Vec<String> { #[cfg(windows)] { t.host.map(native::tree).unwrap_or_default() } #[cfg(not(windows))] { let _ = t; Vec::new() } }
fn cursor_of(c: Cur) -> CursorStyle {
    match c { Cur::Hand => CursorStyle::PointingHand, Cur::IBeam => CursorStyle::IBeam, Cur::Cross => CursorStyle::Crosshair, Cur::Move => CursorStyle::ClosedHand, Cur::ResizeH => CursorStyle::ResizeLeftRight, Cur::ResizeV => CursorStyle::ResizeUpDown,
        Cur::ResizeNwse => CursorStyle::ResizeUpLeftDownRight, Cur::ResizeNesw => CursorStyle::ResizeUpRightDownLeft, Cur::NotAllowed => CursorStyle::OperationNotAllowed, _ => CursorStyle::Arrow }
}

// A popup can become active between Chromium handing us a chord and GPUI declining it.
fn key_origin(origin: &std::sync::Weak<Tab>) -> Option<Arc<Tab>> {
    origin.upgrade().filter(|t| !t.st.lock().unwrap().closed)
}

#[cfg(test)]
mod key_tests {
    use std::sync::Arc;
    #[test]
    fn unclaimed_chord_returns_to_its_live_page_only() {
        let (wake, _) = async_channel::bounded(1);
        let page = super::Tab::detached("", 1, 1, 1., wake.clone(), None);
        let origin = Arc::downgrade(&page);
        let popup = super::Tab::detached("", 1, 1, 1., wake, None);
        assert!(!Arc::ptr_eq(&super::key_origin(&origin).unwrap(), &popup));
        page.st.lock().unwrap().closed = true;
        assert!(super::key_origin(&origin).is_none());
        drop(page);
        assert!(super::key_origin(&origin).is_none());
    }
}

impl Render for CefPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.retired.drain(..) { let _ = window.drop_image(old); }
        if self.host.is_none() { self.decide(window, cx); }
        // drawn in another client window now (the viewer popped out into its own, or docked back): the tabs move there and that window's frames place them
        if let (Some(Some(now)), Some(here)) = (self.host, Self::host_of(window)) {
            if now != here { self.move_to(here); }
            self.watch(here, window, cx);
        }
        if self.tabs.is_empty() { let first = self.binding.first(); self.own_tab(&first, cx); }
        if self.drain_focus_events() { self.take_over(); }
        let active_id = self.tab().map(|t| t.focus_id);
        let page_focused = self.focus.is_focused(window);
        let window_active = window.is_window_active();
        if window_active
            && let Some(cutoff) = self.focus_handoff.pending_press_cutoff_for_active(active_id, page_focused)
            && let Some(t) = self.tab().cloned()
            && let Some(press_seq) = native::fresh_press_seq_after(t.outer(), cutoff)
            && self.focus_handoff.on_pending_click(t.focus_id, press_seq)
        {
            self.take_over();
        }
        let plan = self.focus_handoff.take_render_plan(active_id, page_focused, window_active);
        match plan.gpui {
            super::cef_focus::GpuiFocusChange::FocusPage => { self.pending_self_blur_seq = None; window.focus(&self.focus); self.bar_edit = false; }
            super::cef_focus::GpuiFocusChange::BlurPage => { self.pending_self_blur_seq = window.is_window_active().then_some(plan.blur_cutoff_seq); window.blur(); }
            super::cef_focus::GpuiFocusChange::None => {}
        }
        for y in &plan.release_cef_only {
            if let Some(t) = self.tabs.iter().find(|t| t.focus_id == y.tab) {
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", serde_json::json!({"cef_release_bg": true})); }
                t.release_cef_focus_up_to(y.cutoff_seq);
            }
        }
        if !plan.yank_to_host.is_empty() {
            let mut yanked_any = false;
            for y in &plan.yank_to_host {
                if let Some(t) = self.tabs.iter().find(|t| t.focus_id == y.tab) {
                    if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", serde_json::json!({"cef_yank": true})); }
                    t.yank_keyboard_up_to(y.cutoff_seq);
                    yanked_any = true;
                }
            }
            if !yanked_any
                && (plan.active_blur_or_yank_cutoff(active_id).is_some() || active_id.is_none())
                && let Some(Some(host)) = self.host
            {
                native::focus_host(host, 0);
            }
        }
        if let Some(tab_id) = plan.restore_active
            && let Some(t) = self.tabs.iter().find(|t| t.focus_id == tab_id)
        {
            t.give_keyboard(true);
        }
        if window.is_window_active()
            && let Some(cutoff) = plan.recovery_cutoff_for_active(active_id, self.focus_handoff.recovery_floor_seq())
            && let Some(t) = self.tab().cloned()
            && let Some(press_seq) = native::fresh_press_seq_after(t.outer(), cutoff)
            && self.focus_handoff.recover_click_after_yank(t.focus_id, press_seq)
        {
            self.pending_self_blur_seq = None;
            window.focus(&self.focus);
            self.bar_edit = false;
            t.give_keyboard(true);
            self.take_over();
        }
        if !self.from_page.is_empty() {
            let keys = std::mem::take(&mut self.from_page); let flag = self.dispatching.clone();
            window.defer(cx, move |window, cx| for (origin, ks, e) in keys {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
                let done = Keystroke::parse(&ks).map_or(false, |k| window.dispatch_keystroke(k, cx));
                flag.store(false, std::sync::atomic::Ordering::Relaxed);
                eprintln!("GPUI_LOG {{\"cef_key\":{},\"client_took\":{done}}}", serde_json::Value::String(ks));
                if !done { if let Some(t) = key_origin(&origin) { t.reinject(&e); } }
            });
        }
        let windowed = self.windowed(); let covered = self.covered; let marker = self.marker.clone();
        let me = cx.entity();
        let (back, fwd, loading, title, err) = self.tab().map(|t| { let s = t.st.lock().unwrap(); (s.back, s.forward, s.loading, s.title.clone(), s.load_error.clone()) }).unwrap_or_default();
        let cursor = self.tab().map(|t| t.cursor()).unwrap_or(Cur::Default);
        let bar_focused = self.bar_focus.is_focused(window); let status = self.status.clone();
        let bounds = self.bounds.clone(); let tab_for_size = self.tab().cloned();
        let focus = self.focus.clone();
        let tabs: Vec<super::chrome::TabView> = self.tabs.iter().enumerate().map(|(i, t)| { let st = t.st.lock().unwrap(); super::chrome::TabView { id: t.focus_id.to_string(), title: st.title.clone(), url: st.url.clone(), active: i == self.active } }).collect();
        let cur_url = self.tab().map(|t| t.st.lock().unwrap().url.clone()).unwrap_or_default();
        let value = if bar_focused && self.bar_edit { self.bar_text.clone() } else if cur_url == "about:blank" { String::new() } else { cur_url };
        let (header, strip) = super::chrome::render(&self.tools, self.header_owner.as_ref(), &tabs, super::chrome::NavIn { light: self.light, value, focused: bar_focused, taken: self.claim.taken, have: !self.tabs.is_empty(), loading, can_back: back, can_forward: fwd, bar_focus: &self.bar_focus }, window, cx,
            |this: &mut CefPage, a, w, cx| this.act(a, w, cx), |this, e, w, cx| this.key_down(e, w, cx));
        let c = |n: &str| crate::theme::color(self.light, n);
        // A native Chromium child covers overlays. Never shrink the address
        // or push handoff out of reach for a long download/error message.
        let notice = (windowed && (!err.is_empty() || !status.is_empty())).then(|| {
            let text = crate::i18n::trs(if err.is_empty() { &status } else { &err });
            div().id("cef-notice").flex_none().min_w_0().bg(c("panel")).px_2().text_size(crate::scale::tpx(12.))
                .overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c(if err.is_empty() { "text" } else { "bad" }))
                .tooltip(crate::keys::tip_raw(&text, "", self.light)).flex().items_center()
                .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().child(text))
                .when(err.is_empty(), |d| d.child(div().id("cef-dismiss").size(px(22.)).cursor_pointer()
                    .tooltip(crate::keys::tip(&crate::i18n::trs("Dismiss"), "", self.light))
                    .flex().items_center().justify_center().child(crate::art::icon("x", 13., c("text")))
                    .on_click(cx.listener(|this, _, _, cx| { this.status.clear(); cx.notify(); }))))
        });
        let sign_in = self.sign_in_line(cx);
        div().id("cef-page").size_full().flex().flex_col().bg(c("bg")).child(header).child(strip).child(self.tools.clone()).children(notice).children(sign_in)
            .child(div().id("cef-view").flex_1().relative().overflow_hidden().cursor(cursor_of(cursor)).track_focus(&focus)
                .child(canvas(move |b, window, _| {
                    *bounds.lock().unwrap() = Some(b);
                    // windowed: where the pane is in this frame (after_frame puts Chromium's window there); a hitbox, so a cached replay keeps it
                    if windowed { *marker.lock().unwrap() = Some(window.insert_hitbox(b, HitboxBehavior::Normal).id); }
                    if let Some(t) = &tab_for_size { let (w, h) = (f32::from(b.size.width) as u32, f32::from(b.size.height) as u32); if t.size() != (w.max(1), h.max(1)) { t.resize(w, h, window.scale_factor()); } }
                    b
                }, move |b, _, window, cx| { window.handle_input(&focus, ElementInputHandler::new(b, me), cx); }).absolute().size_full())
                .children(self.image.clone().map(|i| img(i).absolute().size_full().object_fit(ObjectFit::Fill)))
                .when(windowed && self.stranded, |d| d.child(div().absolute().inset_0().flex().items_center().justify_center().text_color(rgb(0x8a93a3)).child(crate::i18n::trs("This browser cannot move between windows here. Dock the viewer back to use it."))))
                .when(windowed && covered && !title.is_empty(), |d| d.child(div().absolute().top_2().left_2().text_color(rgb(0x8a93a3)).child(title.clone())))
                .when(!windowed && !err.is_empty(), |d| d.child(div().absolute().top_2().left_2().px_2().py_1().text_size(crate::scale::tpx(12.)).bg(rgb(0x1a1e25)).text_color(rgb(0xf06a6a)).child(crate::i18n::trs(&err))))
                .when(!windowed && !status.is_empty(), |d| d.child(div().absolute().bottom_2().left_2().px_2().py_1().text_size(crate::scale::tpx(12.)).bg(rgb(0x1a1e25)).text_color(rgb(0xd7dbe3)).child(crate::i18n::trs(&status))))
                .when(!windowed && self.image.is_none() && !title.is_empty(), |d| d.child(div().absolute().top_2().left_2().text_color(rgb(0x8a93a3)).child(title)))
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, _| { let (x, y) = this.local(e.position); this.last_mouse = (x, y); if let Some(t) = this.tab() { t.mouse_move(x, y, Self::mods(&e.modifiers, this.buttons), false); } }))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, w, cx| this.mouse(e, 0, w, cx)))
                .on_mouse_down(MouseButton::Middle, cx.listener(|this, e: &MouseDownEvent, w, cx| this.mouse(e, 1, w, cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, w, cx| this.mouse(e, 2, w, cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, _| this.mouse_up(e, 0)))
                .on_mouse_up(MouseButton::Middle, cx.listener(|this, e: &MouseUpEvent, _, _| this.mouse_up(e, 1)))
                .on_mouse_up(MouseButton::Right, cx.listener(|this, e: &MouseUpEvent, _, _| this.mouse_up(e, 2)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, _| this.mouse_up(e, 0)))
                .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, _| {
                    let (x, y) = this.local(e.position);
                    let (dx, dy) = match e.delta { ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)), ScrollDelta::Lines(l) => (l.x * 40.0, l.y * 40.0) };
                    this.go_on();
                    if let Some(t) = this.tab() { t.wheel(x, y, Self::mods(&e.modifiers, 0), dx as i32, dy as i32); }
                }))
                .key_context("CefPage Viewer").on_key_down(cx.listener(|this, e, w, cx| this.key_down(e, w, cx)))
                .on_key_up(cx.listener(|this, e, w, _| this.key_up(e, w))))
            .children(self.popup.as_ref().map(|menu|{
                let origin=self.bounds.lock().unwrap().map(|b|b.origin).unwrap_or_default();
                let at=point(origin.x+px(menu.x as f32),origin.y+px(menu.y as f32));
                super::browser_menu::popup(at,menu.labels.clone(),self.light,window,cx,|this,idx,cx|{
                    if let (Some(menu),Some(i))=(this.popup.take(),idx){menu.choose(i);}
                    cx.notify();
                })
            }))
    }
}
impl CefPage {
    /// Scripted input for the e2e (`{"cef":{...}}` steps): goto, click at view-local logical px, type, handback, report. Answers the JSON the metric carries.
    pub fn script(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) -> serde_json::Value {
        use serde_json::json;
        let Some(t) = self.tab().cloned() else { return json!({"ok": false, "error": "no tab"}) }; // i18n-ok: an e2e answer
        if let Some(i) = v["tab"].as_u64() { if (i as usize) < self.tabs.len() { self.active = i as usize; self.image = None; if let Some(t) = self.tab() { t.hidden(false); } } cx.notify(); return json!({"ok": true, "tab": i}) }
        if let Some(u) = v["goto"].as_str() { t.navigate(u); return json!({"ok": true, "goto": u}) }
        if let Some(u) = v["signin"].as_str() { self.sign_in(u, cx); return json!({"ok": true, "signin": self.signing.is_some()}) }
        if v["back"].as_bool() == Some(true) { t.back(); return json!({"ok": true, "back": true}) }
        if v["forward"].as_bool() == Some(true) { t.forward(); return json!({"ok": true, "forward": true}) }
        if let Some(a) = v["click"].as_array() {
            let (x, y) = (a.first().and_then(|n| n.as_f64()).unwrap_or(0.) as i32, a.get(1).and_then(|n| n.as_f64()).unwrap_or(0.) as i32);
            self.take_over(); t.focus(true); t.mouse_move(x, y, 0, false); t.mouse_click(x, y, 16, 0, false, 1); t.mouse_click(x, y, 0, 0, true, 1); return json!({"ok": true, "click": [x, y]})
        }
        if let Some(text) = v["type"].as_str() { self.take_over(); for c in text.chars() { if let Some(vk) = cef::vk(&c.to_string()) { t.key(0, 0, vk, vk, vk as u16); } let mut b = [0u16; 2]; for u in c.encode_utf16(&mut b) { t.key(2, 0, 0, 0, *u); } } return json!({"ok": true, "typed": text}) }
        if v["latency"].as_bool() == Some(true) && t.windowed() { t.probe_click(350, 350, self.lat_native.clone()); return json!({"ok": true, "latency": "probing"}) }
        if v["latency"].as_bool() == Some(true) { self.lat_ms = -1.0; self.lat_probe = Some((std::time::Instant::now(), self.sample)); t.mouse_move(350, 350, 0, false); t.mouse_click(350, 350, 16, 0, false, 1); t.mouse_click(350, 350, 0, 0, true, 1); return json!({"ok": true, "latency": "probing"}) }
        if v["handback"].as_bool() == Some(true) { self.hand_back(cx); return json!({"ok": true}) }
        // windowed: what Chromium's own window shows (its size, and its pixels read back from the window system)
        // (Windows and macOS: a GPU-composited child's pixels cannot be read back here, -1; the e2e checks the screen instead)
        let (w, h, lit) = if t.windowed() { native::geometry(t.native()).map_or((0, 0, 0i64), |(r, _)| (r.w as u32, r.h as u32, if cfg!(target_os = "linux") { native::painted(t.native()) as i64 } else { -1 })) } else { let (w, h, l) = self.stats; (w, h, l as i64) };
        let s = t.st.lock().unwrap();
        json!({"ok": true, "url": s.url, "title": s.title, "loading": s.loading, "frame": [w, h], "non_white_samples": lit, "taken": self.claim.taken, "paints": t.paints.load(std::sync::atomic::Ordering::Relaxed), "click_to_pixel_ms": if t.windowed() { *self.lat_native.lock().unwrap() } else { self.lat_ms }, "resize_to_frame_ms": t.resize_ms(), "view_x": self.bounds.lock().unwrap().map_or(0., |b| f32::from(b.origin.x)), "view_y": self.bounds.lock().unwrap().map_or(0., |b| f32::from(b.origin.y)), "tabs": self.tabs.len(), "cdp_port": self.port, "pumped": cef::pumped(), "windowed": self.windowed(), "covered": self.covered, "active": self.active,
            "hwnds": hwnds(&t),
            "natives": self.tabs.iter().map(|t| native::geometry(t.outer()).map_or(serde_json::Value::Null, |(r, on)| json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h, "shown": on}))).collect::<Vec<_>>(),
            "native": if t.windowed() { native::geometry(t.outer()).map_or(serde_json::Value::Null, |(r, on)| json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h, "shown": on, "painted": native::painted(t.native())})) } else { serde_json::Value::Null }})
    }
    /// The `{"browser":{"op":...}}` step on embedded Chromium (BrowserPage::script names the ops); answers the same report as the frame page.
    pub fn browser_op(&mut self, v: &serde_json::Value, cx: &mut Context<Self>) -> serde_json::Value {
        use serde_json::json;
        let op = v["op"].as_str().unwrap_or("report");
        let r = match (op, self.tab().cloned()) {
            ("new_tab", _) => { let u = v["url"].as_str().map_or_else(|| self.start.clone(), str::to_string); self.new_tab(&u, cx); json!({"ok": true}) }
            ("close_tab", _) => match self.tabs.get(v["index"].as_u64().unwrap_or(0) as usize) { Some(t) => { t.close(); json!({"ok": true}) } None => json!({"ok": false, "error": "no such tab"}) }, // i18n-ok: an e2e answer
            ("report", _) => json!({"ok": true}),
            /* i18n-ok: an e2e answer */ (_, None) => json!({"ok": false, "error": "no tab"}),
            ("goto", Some(t)) => { self.take_over(); t.navigate(v["url"].as_str().unwrap_or("about:blank")); json!({"ok": true}) }
            ("back", Some(t)) => { t.back(); json!({"ok": true}) }
            ("forward", Some(t)) => { t.forward(); json!({"ok": true}) }
            ("reload", Some(t)) => { t.reload(); json!({"ok": true}) }
            ("type", Some(t)) if t.windowed() => { self.take_over(); let u = t.st.lock().unwrap().url.clone(); cef::cdp(self.port, u, vec![serde_json::json!({"method": "Input.insertText", "params": {"text": v["text"].as_str().unwrap_or("")}})]); json!({"ok": true}) } // i18n-ok: CDP method names (test ops)
            ("press", Some(t)) if t.windowed() => { self.take_over(); let u = t.st.lock().unwrap().url.clone(); let k = v["key"].as_str().unwrap_or("Enter").to_string(); // i18n-ok: a CDP key name
                let vk = cef::vk(&k.to_lowercase()).unwrap_or(0); let text = if k == "Enter" { "\r" } else { "" };
                cef::cdp(self.port, u, vec![json!({"method": "Input.dispatchKeyEvent", "params": {"type": "keyDown", "key": k, "windowsVirtualKeyCode": vk, "text": text}}), json!({"method": "Input.dispatchKeyEvent", "params": {"type": "keyUp", "key": k, "windowsVirtualKeyCode": vk}})]); json!({"ok": true}) } // i18n-ok: CDP method names (test ops)
            ("type", Some(t)) => { self.take_over(); t.focus(true); for c in v["text"].as_str().unwrap_or("").chars() { if let Some(vk) = cef::vk(&c.to_string()) { t.key(0, 0, vk, vk, vk as u16); } let mut b = [0u16; 2]; for u in c.encode_utf16(&mut b) { t.key(2, 0, 0, 0, *u); } if let Some(vk) = cef::vk(&c.to_string()) { t.key(1, 0, vk, vk, vk as u16); } } json!({"ok": true}) }
            /* i18n-ok: key names and an e2e answer */ ("press", Some(t)) => { self.take_over(); let k = match v["key"].as_str().unwrap_or("Enter") { "Enter" => "enter", "Backspace" => "backspace", "Tab" => "tab", "Escape" => "escape", k => k }; match cef::vk(k) { Some(vk) => { t.key(0, 0, vk, vk, vk as u16); if vk == 13 { t.key(2, 0, 13, 13, 13); } t.key(1, 0, vk, vk, vk as u16); json!({"ok": true}) } None => json!({"ok": false, "error": "no key code"}) } }
            ("scroll", Some(t)) if t.windowed() => { self.take_over(); let u = t.st.lock().unwrap().url.clone(); let (w, h) = t.size();
                cef::cdp(self.port, u, vec![json!({"method": "Input.dispatchMouseEvent", "params": {"type": "mouseWheel", "x": w / 2, "y": h / 2, "deltaX": 0, "deltaY": v["dy"].as_f64().unwrap_or(400.0)}})]); json!({"ok": true}) } // i18n-ok: a CDP method name (test op)
            ("scroll", Some(t)) => { self.take_over(); let (w, h) = t.size(); t.mouse_move(w as i32 / 2, h as i32 / 2, 0, false); t.wheel(w as i32 / 2, h as i32 / 2, 0, 0, -(v["dy"].as_f64().unwrap_or(400.0) as i32)); json!({"ok": true}) }
            ("click", Some(t)) => { let (w, h) = t.size(); let (x, y) = ((v["x"].as_u64().unwrap_or(500) as u32 * w / 1000) as i32, (v["y"].as_u64().unwrap_or(500) as u32 * h / 1000) as i32);
                self.take_over(); t.focus(true); t.mouse_move(x, y, 0, false); t.mouse_click(x, y, 16, 0, false, 1); t.mouse_click(x, y, 0, 0, true, 1); json!({"ok": true, "at": [x, y]}) }
            /* i18n-ok: an e2e answer */ (o, _) => json!({"ok": false, "error": format!("unknown op {o}")}),
        };
        let mut r = r; r["op"] = op.into();
        let (w, h, lit) = match self.tab() { Some(t) if t.windowed() => native::geometry(t.native()).map_or((0, 0, 0i64), |(r, _)| (r.w as u32, r.h as u32, if cfg!(target_os = "linux") { native::painted(t.native()) as i64 } else { -1 })), _ => { let (w, h, l) = self.stats; (w, h, l as i64) } };
        if let Some(t) = self.tab() { let s = t.st.lock().unwrap(); r["url"] = s.url.clone().into(); r["title"] = s.title.clone().into(); r["loading"] = s.loading.into(); r["load_error"] = s.load_error.clone().into(); }
        r["tabs"] = self.tabs.len().into(); r["frame"] = json!([w, h]); r["non_white_samples"] = lit.into(); r["status"] = self.status.clone().into();
        r
    }
    fn mouse(&mut self, e: &MouseDownEvent, b: u8, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus); self.bar_edit = false; self.take_over();
        self.buttons |= 1 << (4 + b); let (x, y) = self.local(e.position);
        if let Some(t) = self.tab() { t.focus(true); t.mouse_click(x, y, Self::mods(&e.modifiers, self.buttons), b, false, e.click_count as i32); }
        cx.notify();
    }
    fn mouse_up(&mut self, e: &MouseUpEvent, b: u8) {
        let (x, y) = self.local(e.position); self.buttons &= !(1 << (4 + b));
        if let Some(t) = self.tab() { t.mouse_click(x, y, Self::mods(&e.modifiers, self.buttons), b, true, e.click_count as i32); }
    }
}
fn tab_index(tabs: &[Arc<Tab>], id: &str) -> Option<usize> {
    let id = id.parse::<u64>().ok()?;
    tabs.iter().position(|t| t.focus_id == id)
}

#[cfg(test)]
mod tab_tests {
    #[test]
    fn a_press_follows_its_tab_when_an_earlier_one_closes() {
        let (wake, _) = async_channel::bounded(1);
        let mut tabs: Vec<_> = (0..3).map(|_| super::Tab::detached("", 1, 1, 1., wake.clone(), None)).collect();
        let id = tabs[1].focus_id.to_string();
        tabs.remove(0);
        assert_eq!(super::tab_index(&tabs, &id), Some(0));
        tabs.remove(0);
        assert_eq!(super::tab_index(&tabs, &id), None);
    }
}

/// The page going away (its thread left, the window closing) closes its browsers: CEF's client holds each `Tab`, and the `Tab` holds its browser, so
/// nothing else would, and every renderer the page ran would stay alive until the process quits.
impl Drop for CefPage { fn drop(&mut self) { for t in self.tabs.drain(..) { t.close(); } } }
impl EntityInputHandler for CefPage {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> { None }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> { Some(UTF16Selection { range: 0..0, reversed: false }) }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> { self.composing.then_some(0..1) }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) { if self.composing { self.composing = false; if let Some(t) = self.tab() { t.ime_cancel(); } } }
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composing = false;
        if self.bar_focus.is_focused(window) { commit_bar_text(&mut self.bar_text, &mut self.fresh, text); self.bar_edit = true; cx.notify(); return }
        if let Some(t) = self.tab() { t.ime_commit(text); }
    }
    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, window: &mut Window, _: &mut Context<Self>) {
        if self.bar_focus.is_focused(window) { return }
        self.composing = !text.is_empty(); if let Some(t) = self.tab() { t.ime_compose(text); }
    }
    fn bounds_for_range(&mut self, _: Range<usize>, element_bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(element_bounds.origin + point(px(self.last_mouse.0 as f32), px(self.last_mouse.1 as f32)), size(px(1.), px(18.))))
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { None }
}
/// macOS: CEF's work runs on gpui's main thread (cef.rs `PUMP`), once for the process, for as long as it runs, the way CEF's own cefclient pumps it:
/// at the time CEF asks for (`on_schedule_message_pump_work`), and otherwise at least every 1/30 s, because CEF does not ask for all of its work
/// (with only its requests the pump ran twice and the page never loaded). This wakes the main thread, it draws nothing: a frame is drawn only
/// when CEF paints one.
fn drive_pump<T: 'static>(cx: &mut Context<T>) {
    static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ON.swap(true, std::sync::atomic::Ordering::SeqCst) { return }
    const MAX: std::time::Duration = std::time::Duration::from_millis(33);
    let rx = cef::pump_requests(); let ex = cx.background_executor().clone();
    cx.spawn(async move |_, _| {
        use futures_util::future::{select, Either};
        let mut due = std::time::Instant::now();
        loop {
            let wait = due.saturating_duration_since(std::time::Instant::now());
            if !wait.is_zero() {
                match select(std::pin::pin!(rx.recv()), std::pin::pin!(ex.timer(wait))).await {
                    Either::Left((Ok(d), _)) => { let n = std::time::Instant::now() + std::time::Duration::from_millis(d.max(0) as u64).min(MAX); if n < due { due = n; } continue }
                    Either::Left((Err(_), _)) => return,
                    Either::Right(_) => {}
                }
            }
            cef::pump_work();
            due = std::time::Instant::now() + MAX;
            while let Ok(d) = rx.try_recv() { due = due.min(std::time::Instant::now() + std::time::Duration::from_millis(d.max(0) as u64)); }
        }
    }).detach();
}
pub fn engine_port_ready() -> Option<Result<u16, String>> { Engine::try_get().map(|r| match r { Ok(e) => Ok(e.cdp_port), Err(e) => Err(e.clone()) }) }
pub fn engine_port() -> Result<u16, String> { match Engine::get() { Ok(e) => Ok(e.cdp_port), Err(e) => Err(e.clone()) } }
