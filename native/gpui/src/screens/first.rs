//! The window before there is a hub: choose its home, or connect to a hub on another machine. When a hub answers, this view gives the window to `Backplane`.
//! `auto`: a home is known already (a later launch, or `BACKPLANE_HOME`), so it only says it is starting the hub.
use super::composer::{Composer, ComposerEvent};
use crate::{hub::Config, i18n::{tf, trs}, launch, theme, Backplane};
use gpui::{prelude::*, *};
use std::{path::PathBuf, time::Instant};

pub struct First {
    config: Config, started: Instant, light: bool,
    default_home: String, old: Option<PathBuf>,
    path: Entity<Composer>, addr: Entity<Composer>, code: Entity<Composer>,
    focus: FocusHandle, want_focus: Option<&'static str>, _subs: Vec<Subscription>,
    busy: String, error: String, other: bool,
}

/// Pressing Enter in the remote address box connects at once when it holds a pairing link with a secret; otherwise it advances to the short code box.
pub fn addr_enter_connects(text: &str) -> bool { launch::parse_hub(text).and_then(|(_, s)| s).is_some() }

/// Words a person reads before a hub exists; every_word below checks them with the same rules as setup.
/* i18n-ok: drawn through trs */ const TITLE: &str = "Where should Backplane keep your data?";
/* i18n-ok: drawn through trs */ const INTRO: &str = "Backplane keeps your threads, settings and keys in one folder on this computer. A background program, the hub, runs your agents from that folder. It keeps running when you close this window, so agents finish their work. The folder below is a good choice.";
/* i18n-ok: drawn through trs */ const USE: &str = "Use this folder";
/* i18n-ok: drawn through trs */ const PICK: &str = "Choose a folder";
/* i18n-ok: drawn through trs */ const OTHER: &str = "Connect to a hub on another computer";
/* i18n-ok: drawn through trs */ const OTHER_NOTE: &str = "A hub is the Backplane program on another computer. On that computer, open Settings, Devices, Add a device. Paste its pairing link here, or type its address and short code. Each code works once, for ten minutes.";
/* i18n-ok: drawn through trs */ const CONNECT: &str = "Connect";
/* i18n-ok: drawn through trs */ const BACK: &str = "Back";
/* i18n-ok: drawn through trs */ const HAS_DATA: &str = "This folder already has a hub's data. Backplane opens it as it is.";
/* i18n-ok: drawn through trs */ const OLD_NOTE: &str = "Backplane 0.14 data is in that folder. This version only reads it. Once the hub starts, setup offers to copy your projects, threads and bots into the folder you choose here.";
const GUIDE: &str = "https://github.com/BackplaneWorks/Backplane/blob/main/docs/onboarding.md";

impl First {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, config: Config, started: Instant, auto: Option<PathBuf>) -> Self {
        let input = |hint: &str, cx: &mut Context<Self>| { let hint = hint.to_string(); cx.new(move |cx| { let mut c = Composer::with_context(cx, "AskInput"); c.set_placeholder(&hint); c }) };
        let default_home = launch::default_here().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let path = input("Folder", cx); let addr = input("Pairing link or address", cx); let code = input("Short code", cx);
        path.update(cx, |p, cx| p.set(default_home.clone(), cx));
        cx.observe(&path, |_, _, cx| cx.notify()).detach();
        let focus = cx.focus_handle();
        let mut subs = Vec::new();
        for e in [&path, &addr, &code] {
            let h = e.focus_handle(cx);
            subs.push(cx.on_focus_in(&h, window, |_, _, cx| cx.notify()));
            subs.push(cx.on_focus_out(&h, window, |_, _, _, cx| cx.notify()));
        }
        subs.push(cx.subscribe_in(&path, window, |this, _, ev: &ComposerEvent, window, cx| {
            if matches!(ev, ComposerEvent::Submit) && this.busy.is_empty() { this.press_use(window, cx); }
        }));
        subs.push(cx.subscribe_in(&addr, window, |this, _, ev: &ComposerEvent, window, cx| {
            if matches!(ev, ComposerEvent::Submit) && this.busy.is_empty() {
                if addr_enter_connects(&this.addr.read(cx).content.to_string()) { this.press_connect(window, cx); }
                else { this.want_focus = Some("code"); cx.notify(); }
            }
        }));
        subs.push(cx.subscribe_in(&code, window, |this, _, ev: &ComposerEvent, window, cx| {
            if matches!(ev, ComposerEvent::Submit) && this.busy.is_empty() { this.press_connect(window, cx); }
        }));
        let light = config.theme.as_deref() == Some("light");
        let old = launch::user_home().and_then(|u| launch::old_home(&u));
        let mut me = Self { config, started, light, default_home, old, path, addr, code, focus, want_focus: auto.is_none().then_some("path"), _subs: subs, busy: String::new(), error: String::new(), other: false };
        if let Some(home) = auto { me.start(home, window, cx); }
        me
    }
    fn hand_over(config: Config, started: Instant, url: String, token: PathBuf, window: &mut Window, cx: &mut App) {
        let mut c = config; c.hub = url.replacen("http://", "ws://", 1); c.token_file = token; c.pending = false;
        window.replace_root(cx, |window, cx| Backplane::new(window, cx, c, started));
    }
    fn start(&mut self, home: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = tf("gpui.first.starting", &[("home", home.display().to_string().into())]); self.error.clear();
        let (config, started) = (self.config.clone(), self.started);
        cx.spawn_in(window, async move |this, cx| {
            let h = home.clone();
            let got = cx.background_executor().spawn(async move { launch::ensure_hub(&h) }).await;
            match got {
                Ok((url, token)) => { let saved = launch::save(&launch::Saved { home: home.to_string_lossy().into_owned(), ..Default::default() }); eprintln!("GPUI_LOG {}", serde_json::json!({"launch_saved": saved.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default(), "path": launch::saved_path()})); let _ = cx.update(|window, cx| Self::hand_over(config, started, url, token, window, cx)); }
                Err(e) => { let _ = this.update(cx, |t, cx| { t.busy.clear(); t.error = format!("{e:#}"); cx.notify(); }); }
            }
        }).detach();
        cx.notify();
    }
    fn press_use(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.path.read(cx).content.to_string();
        let why = launch::home_problem(&text, self.old.as_deref());
        if !why.is_empty() { self.error = trs(why); cx.notify(); return }
        self.start(PathBuf::from(text.trim()), window, cx);
    }
    fn press_pick(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await { if let Some(p) = paths.first() { let t = p.to_string_lossy().into_owned(); let _ = this.update(cx, |me, cx| { me.path.update(cx, |i, cx| i.set(t, cx)); cx.notify(); }); } }
        }).detach();
    }
    fn press_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, typed) = (self.addr.read(cx).content.to_string(), self.code.read(cx).content.to_string());
        let Some((addr, secret)) = launch::parse_hub(&text) else { self.error = trs("Give the other computer's address, for example desktop.example.ts.net:3800."); cx.notify(); return };
        let code = secret.unwrap_or(typed);
        if code.trim().is_empty() { self.error = trs("Type the short code from the other computer."); cx.notify(); return }
        self.busy = tf("gpui.first.pairing", &[("addr", addr.as_str().into())]); self.error.clear();
        // a paired credential: when the hub later refuses it (revoked in its Devices), the window says so and offers pairing again (hub.rs `refused`)
        let (config, started) = (Config { paired: true, ..self.config.clone() }, self.started);
        cx.spawn_in(window, async move |this, cx| {
            let got = cx.background_executor().spawn(async move { launch::pair(&addr, &code) }).await;
            match got {
                Ok((url, token)) => { let _ = launch::save(&launch::Saved { url: url.clone(), token_file: token.to_string_lossy().into_owned(), ..Default::default() }); let _ = cx.update(|window, cx| Self::hand_over(config, started, url, token, window, cx)); }
                Err(e) => { let _ = this.update(cx, |t, cx| { t.busy.clear(); t.error = format!("{e:#}"); cx.notify(); }); }
            }
        }).detach();
        cx.notify();
    }
}

impl Render for First {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.busy.is_empty() {
            if let Some(target) = self.want_focus.take() {
                let h = match target { "addr" => self.addr.focus_handle(cx), "code" => self.code.focus_handle(cx), _ => self.path.focus_handle(cx) };
                window.focus(&h);
            }
        }
        let light = self.light; let c = |n: &str| theme::color(light, n);
        let button = |id: &'static str, label: &str, primary: bool| {
            let d = div().id(id).h(crate::scale::tpx(32.)).px_4().flex().items_center().text_size(crate::scale::tpx(13.)).cursor_pointer().whitespace_nowrap();
            report_rect((if primary { d.bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::SEMIBOLD).hover(|s| s.opacity(0.9)) } else { d.bg(c("raise")).border_1().border_color(c("line")).hover(|s| s.bg(c("line"))) }).child(trs(label)), id)
        };
        let field = |id: &'static str, e: &Entity<Composer>| {
            let h = e.focus_handle(cx);
            let focused = h.is_focused(window);
            div().id(id).h(crate::scale::tpx(34.)).px_3().flex().items_center().bg(c("bg")).border_1().border_color(c(if focused { "accent" } else { "line" })).cursor_text()
                .on_mouse_down(MouseButton::Left, move |_, window, cx| { window.focus(&h); cx.stop_propagation(); })
                .child(e.clone())
        };
        let mut col = div().flex().flex_col().gap_4().w(px(620.)).max_w_full().p_6().bg(c("panel")).border_1().border_color(c("rule"));
        if !self.busy.is_empty() {
            col = col.child(div().pl_3().py_2().border_l_2().border_color(c("accent")).bg(c("bg")).text_size(crate::scale::tpx(13.)).child(self.busy.clone()));
        } else if self.other {
            col = col.child(div().flex().flex_col().gap_2()
                    .child(div().text_size(crate::scale::tpx(20.)).font_weight(FontWeight::BOLD).child(trs(OTHER)))
                    .child(div().text_size(crate::scale::tpx(13.)).text_color(c("dim")).line_height(crate::scale::tpx(20.)).child(trs(OTHER_NOTE))))
                .child(div().flex().flex_col().gap_2().child(field("first-addr", &self.addr)).child(field("first-code", &self.code)))
                .child(div().flex().flex_wrap().gap_2().pt_1().child(button("first-connect", CONNECT, true).on_click(cx.listener(|t, _, w, cx| t.press_connect(w, cx)))).child(button("first-back", BACK, false).on_click(cx.listener(|t, _, _, cx| { t.other = false; t.error.clear(); t.want_focus = Some("path"); cx.notify(); }))));
        } else {
            let typed = self.path.read(cx).content.to_string();
            col = col.child(div().flex().flex_col().gap_2()
                    .child(div().text_size(crate::scale::tpx(20.)).font_weight(FontWeight::BOLD).child(trs(TITLE)))
                    .child(div().text_size(crate::scale::tpx(13.)).text_color(c("dim")).line_height(crate::scale::tpx(20.)).child(trs(INTRO))))
                .child(field("first-path", &self.path));
            if launch::has_data(std::path::Path::new(typed.trim())) { col = col.child(div().pl_3().py_1().border_l_2().border_color(c("ok")).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(trs(HAS_DATA))); }
            /* i18n-ok: drawn through trs */ if let Some(o) = &self.old { col = col.child(div().flex().flex_col().gap_2().p_3().bg(c("bg")).border_1().border_color(c("line")).child(div().text_size(crate::scale::tpx(12.)).child(o.to_string_lossy().into_owned())).child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).line_height(crate::scale::tpx(18.)).child(trs(OLD_NOTE))).child(div().flex().child(button("first-guide", "Install guide", false).on_click(cx.listener(|_, _, _, cx| cx.open_url(GUIDE)))))); }
            col = col.child(div().flex().flex_wrap().gap_2().pt_1().child(button("first-use", USE, true).on_click(cx.listener(|t, _, w, cx| t.press_use(w, cx)))).child(button("first-pick", PICK, false).on_click(cx.listener(|t, _, _, cx| t.press_pick(cx)))).child(button("first-other", OTHER, false).on_click(cx.listener(|t, _, _, cx| { t.other = true; t.error.clear(); t.want_focus = Some("addr"); cx.notify(); }))));
            let _ = &self.default_home;
        }
        if !self.error.is_empty() { col = col.child(div().px_3().py_2().border_l_2().border_color(c("bad")).bg(c("bg")).text_size(crate::scale::tpx(12.)).text_color(c("bad")).child(self.error.clone())); }
        div().id("first").size_full().flex().items_center().justify_center().px_6().py_6().bg(c("bg")).text_color(c("text")).track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if !this.busy.is_empty() || !this.other { return }
                let m = &e.keystroke.modifiers;
                if e.keystroke.key == "tab" && !m.control && !m.alt && !m.platform {
                    let next = if this.addr.focus_handle(cx).is_focused(window) { this.code.focus_handle(cx) } else { this.addr.focus_handle(cx) };
                    window.focus(&next); cx.stop_propagation(); cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if !this.busy.is_empty() || e.keystroke.modifiers.modified() { return }
                match e.keystroke.key.as_str() {
                    "escape" if this.other => { this.other = false; this.error.clear(); this.want_focus = Some("path"); cx.stop_propagation(); cx.notify(); }
                    "enter" => { if this.other { this.press_connect(window, cx) } else { this.press_use(window, cx) } }
                    _ => {}
                }
            }))
            .child(col)
    }
}

/// With BACKPLANE_GPUI_RECTS=1, a button logs its rectangle as a GPUI_RECT line (test/onboarding/pos.py reads it). This window has no script runner of its own.
fn report_rect(e: Stateful<Div>, id: &'static str) -> Stateful<Div> {
    if !crate::art::rects_on() { return e }
    e.relative().child(canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(id, b, w.scale_factor())).absolute().top_0().left_0().size_full())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn every_word_follows_unslop() {
        for t in [TITLE, INTRO, USE, PICK, OTHER, OTHER_NOTE, CONNECT, BACK, HAS_DATA, OLD_NOTE] {
            assert!(!t.contains(['\u{2014}', '\u{2013}', '!', '(']), "{t}");
            for s in t.split(". ") { assert!(s.split_whitespace().count() <= 40, "{s}"); }
        }
    }
    #[test] fn enter_in_address_connects_a_pairing_link_and_moves_to_code_for_a_bare_address() {
        assert!(addr_enter_connects("http://desktop.example.ts.net:3800/pair#invite=SECRET"));
        assert!(!addr_enter_connects("desktop.example.ts.net:3800"));
        assert!(!addr_enter_connects(""));
    }
}
