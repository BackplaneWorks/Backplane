//! The comment window: Ctrl+; wherever the keyboard is (in Backplane, or in the embedded editor through its reserved chords) opens it over the
//! KiCad pane at once; what is selected (references, pins, nets) and the screenshot fill in when the hub's capture comes back
//! (`editor.kicad.capture`, host kicad/comment.rs). Enter posts it into the pane's thread (`kicad.comment.post`: the hub words it, as for a phone's
//! viewer), Esc cancels; either way the keyboard goes back to KiCad. Square corners, theme colours, like the composer. Comments are hub state:
//! nothing here touches a design file.
use crate::{hub::Command, i18n::trs, screens::{composer::{Composer, ComposerEvent}, settings::Secret}, theme, Backplane as Win};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{sync::{atomic::{AtomicBool, Ordering}, Arc}, time::Instant};

/// The card's size (px).
pub const W: f32 = 440.;
pub const H: f32 = 132.;
/// An Enter before the capture came waits this long for it; then the card says KiCad did not answer and nothing is posted (Enter asks again).
/// A comment never goes without its names and screenshot.
const WAIT_CAPTURE_MS: u64 = 8000;

const THUMB: (f32, f32) = (96., 72.);

fn preview_size((w, h): (u32, u32)) -> (f32, f32) {
    super::images::fit(w, h, THUMB.0, THUMB.1)
}

pub struct KComment {
    pub project: String, pub frame: &'static str, pub thread: String, pub input: Entity<Composer>,
    /// the capture (null until it comes), why it could not be made, and whether Enter is waiting on it (`ask`: which request a timeout belongs to)
    pub cap: Value, pub err: String, pub post_on_capture: bool, pub ask: u32,
    pub posting: Option<(u64, String)>,
    pub opened: Instant, painted: Arc<AtomicBool>,
    /// The window that focused the field. A native pane event has no GPUI
    /// window, so the pane's host takes focus on its first frame.
    focused_in: std::cell::Cell<Option<AnyWindowHandle>>,
}

fn list(c: &Value, k: &str) -> Vec<String> { c["names"][k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect() }
/// What the card says is selected: the references, then pins and nets, at most `max` names and "+n" for the rest; None while the capture is
/// not in. Words are drawn through trs.
pub fn names_line(cap: &Value, max: usize) -> Option<String> {
    if cap.is_null() { return None }
    if cap["empty"] == true { /* i18n-ok: drawn through trs */ return Some(trs("Nothing selected: the area in view")) }
    let mut v = list(cap, "references"); v.extend(list(cap, "pins")); v.extend(list(cap, "nets").into_iter().map(|n| n.trim_start_matches('/').to_string()).filter(|n| !n.is_empty()));
    if v.is_empty() { /* i18n-ok: drawn through trs */ return Some(trs("Nothing selected: the area in view")) }
    let more = v.len().saturating_sub(max); v.truncate(max);
    Some(if more > 0 { format!("{} +{more}", v.join(" · ")) } else { v.join(" · ") }) // i18n-ok: names, and a count
}
/// Where the card goes: over the pane, centred across it and a third of the way down (the selection is usually mid-canvas, so the card keeps
/// off it); in the window's middle when the pane's place is not known. Always whole inside the window.
pub fn place(pane: Option<(f32, f32, f32, f32)>, win: (f32, f32)) -> (f32, f32) {
    let (x, y, w, h) = pane.unwrap_or((0., 0., win.0, win.1));
    let left = (x + (w - W) / 2.).clamp(0., (win.0 - W).max(0.));
    let top = (y + h * 0.18).clamp(0., (win.1 - H).max(0.));
    (left, top)
}
/// What Enter posts (`kicad.comment.post`): the capture's names, items and picture with the note. None before the capture is in (a comment
/// never goes without it) or when there is nothing to say.
pub fn post_params(cap: &Value, note: &str, thread: &str) -> Option<Value> {
    if !cap.is_object() { return None }
    let note = note.trim();
    let has_names = !cap.is_null() && (cap["empty"] == true || ["references", "pins", "nets"].iter().any(|k| !list(cap, k).is_empty()));
    if note.is_empty() && !has_names { return None }
    let mut p = cap.clone();
    p["note"] = json!(note); p["thread"] = json!(thread);
    Some(p)
}

fn ms(t: Instant) -> f64 { (t.elapsed().as_secs_f64() * 1e4).round() / 10. }
pub fn epoch_ms() -> u128 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()) }

impl Win {
    /// Ctrl+; in Backplane: the window opens now over the pane; pressed again while it is open, nothing.
    pub fn kcomment_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screens.kcomment.is_some() { return }
        if !self.kcomment_open(Some(window), cx) { cx.propagate() }
    }
    /// Opens the window (the capture fills it in when it comes): from the key in Backplane (`window`), or from the pane's event when KiCad handed
    /// the chord back (the keyboard goes to the field at the next frame). False when no editor is on show.
    pub fn kcomment_open(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) -> bool { self.kcomment_open_on(None, window, cx) }
    /// `on`: the frame it is about, when that is known better than from the pane's tab.
    pub fn kcomment_open_on(&mut self, on: Option<&'static str>, window: Option<&mut Window>, cx: &mut Context<Self>) -> bool {
        if self.screens.kcomment.is_some() { return true }
        let Some(p) = on.and_then(|k| self.kicad_pane_of(k)).map(|(p, _)| p).or_else(|| self.screens.kicad.clone()) else { eprintln!("GPUI_LOG {}", json!({"kcomment": "no-pane"})); return false };
        let Some((project, frame)) = p.read(cx).comment_target() else { eprintln!("GPUI_LOG {}", json!({"kcomment": "no-editor"})); return false };
        let frame = on.unwrap_or(frame);
        let thread = self.data["thread"]["id"].as_str().unwrap_or("").rsplit('|').next().unwrap_or("").to_string();
        let light = self.light();
        let input = cx.new(|cx| { let mut c = Composer::with_context(cx, "AskInput"); c.light = light; /* i18n-ok: drawn through trs by the composer */ c.set_placeholder("Comment"); c });
        cx.subscribe(&input, |this, _, e: &ComposerEvent, cx| if matches!(e, ComposerEvent::Submit) { this.kcomment_post(cx) }).detach();
        let focused_in = window.map(|w| { w.focus(&input.focus_handle(cx)); w.window_handle() });
        p.update(cx, |p, cx| { p.hold_keys(true); cx.notify(); });
        let _ = self.tx.try_send(Command::Rpc("editor.kicad.capture".into(), Secret(json!({"project": project, "frame": frame})), "kicad"));
        eprintln!("GPUI_LOG {}", json!({"kcomment": "open", "frame": frame, "at_ms": epoch_ms() as u64}));
        self.screens.kcomment = Some(KComment { project, frame, thread, input, cap: Value::Null, err: String::new(), post_on_capture: false, ask: 0, posting: None, opened: Instant::now(), painted: Arc::default(), focused_in: focused_in.into() });
        cx.notify();
        eprintln!("GPUI_LOG {}", json!({"kcomment": "opened", "at_ms": epoch_ms() as u64}));
        true
    }
    /// The hub's answer to the capture or to a post.
    pub fn kcomment_reply(&mut self, method: &str, reply: Value, cx: &mut Context<Self>) {
        let why = if reply["ok"] == true { String::new() } else { crate::hub::rpc_error(&reply) };
        if method == "kicad.comment.post" {
            if let Some(k) = self.screens.kcomment.as_mut() {
                if let Some((_, sent)) = k.posting.take() {
                    if reply["ok"] == true && k.input.read(cx).content.as_ref() == sent {
                        return self.kcomment_close(cx)
                    }
                }
            }
            if !why.is_empty() { self.note = crate::i18n::tf("gpui.kcomment.not.posted", &[("why", trs(&why).into())]); }
            return cx.notify()
        }
        let Some(k) = self.screens.kcomment.as_mut() else { return };
        if !k.cap.is_null() { return }
        if why.is_empty() { k.cap = reply["result"].clone(); k.err.clear(); } else { k.err = why; k.post_on_capture = false; }
        eprintln!("GPUI_LOG {}", json!({"kcomment": "capture", "ms": ms(k.opened), "hub_ms": reply["result"]["ms"], "capture_only": reply["result"]["capture_only"], "ok": k.err.is_empty(),
            "references": reply["result"]["names"]["references"], "image": !reply["result"]["image"].as_str().unwrap_or("").is_empty()}));
        if k.post_on_capture && !k.cap.is_null() { self.kcomment_post(cx) }
        cx.notify();
    }
    /// Enter: after the hub takes these words the window shuts, the keyboard back to KiCad. Before the capture is in, it waits for it (a moment at most).
    pub fn kcomment_post(&mut self, cx: &mut Context<Self>) {
        let Some(k) = self.screens.kcomment.as_mut() else { return };
        if k.posting.is_some() { return }
        let note = k.input.read(cx).content.to_string();
        if k.cap.is_null() {
            if k.post_on_capture { return } // already waiting: the capture posts it
            if !k.err.is_empty() { // it failed or timed out: Enter asks KiCad again
                k.err.clear();
                let _ = self.tx.try_send(Command::Rpc("editor.kicad.capture".into(), Secret(json!({"project": k.project, "frame": k.frame})), "kicad"));
            }
            k.post_on_capture = true; k.ask += 1;
            let ask = k.ask;
            eprintln!("GPUI_LOG {}", json!({"kcomment": "waiting", "ms": ms(k.opened), "ask": ask}));
            cx.spawn(async move |w, cx| { cx.background_executor().timer(std::time::Duration::from_millis(WAIT_CAPTURE_MS)).await;
                let _ = w.update(cx, |w, cx| if let Some(k) = w.screens.kcomment.as_mut().filter(|k| k.post_on_capture && k.ask == ask && k.cap.is_null()) {
                    k.post_on_capture = false; k.err = "timeout".into(); /* i18n-ok: a flag, never drawn */
                    eprintln!("GPUI_LOG {}", json!({"kcomment": "timeout", "ms": ms(k.opened), "ask": ask})); cx.notify();
                }); }).detach();
            return cx.notify()
        }
        let Some(p) = post_params(&k.cap, &note, &k.thread) else { return };
        if k.thread.is_empty() { self.note = trs("A comment from KiCad needs an open thread."); return cx.notify() }
        eprintln!("GPUI_LOG {}", json!({"kcomment": "post", "ms": ms(k.opened), "note_chars": note.chars().count(), "references": p["names"]["references"], "image": p["image"]}));
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0x6b63 << 48);
        let tag = NEXT.fetch_add(1, Ordering::Relaxed);
        if self.tx.try_send(Command::Ask("kicad.comment.post".into(), p, tag)).is_ok() {
            k.posting = Some((tag, note));
        } else { self.note = trs("The hub is not reachable. Try again."); }
        cx.notify();
    }
    /// Shut (Esc, or after a post): the keyboard back to the editor.
    pub fn kcomment_close(&mut self, cx: &mut Context<Self>) {
        let Some(k) = self.screens.kcomment.take() else { return };
        if let Some((p, _)) = self.kicad_pane_of(k.frame) { p.update(cx, |p, cx| p.give_keys(cx)); }
        eprintln!("GPUI_LOG {}", json!({"kcomment": "closed"}));
        cx.notify();
    }
    /// Esc: true when it shut the window.
    pub fn kcomment_escape(&mut self, cx: &mut Context<Self>) -> bool { let open = self.screens.kcomment.is_some(); if open { self.kcomment_close(cx) } open }
}

/// The card over the pane, when the window is open.
pub fn view(w: &Win, cx: &mut Context<Win>, light: bool, window: &mut Window) -> Option<AnyElement> {
    let k = w.screens.kcomment.as_ref()?;
    // Only one window can register the field's input handler. A shortcut in
    // GPUI stays where it was pressed. A chord from KiCad follows its pane,
    // including when the viewer or the editor has a window of its own.
    let at = w.kicad_pane_of(k.frame);
    let editor = at.as_ref().map_or_else(|| w.kicad_home(), |(_, window)| *window);
    let owner = k.focused_in.get().filter(|h| *h == w.script_window || Some(*h) == w.screens.detach.window || Some(*h) == w.screens.kicad_window || w.screens.kicad_parts.iter().any(|p| p.window == *h)).unwrap_or(editor);
    if window.window_handle() != owner { return None }
    let focus = k.input.focus_handle(cx);
    if k.focused_in.replace(Some(owner)) != Some(owner) {
        window.focus(&focus);
        eprintln!("GPUI_LOG {}", json!({"kcomment": "rendered", "at_ms": epoch_ms() as u64}));
    }
    let win = window.viewport_size();
    let c = |n: &str| theme::color(light, n);
    let pane = at.as_ref().map(|(p, _)| p).filter(|_| owner == editor).and_then(|p| p.read(cx).at_px).map(|b| (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)));
    let (x, y) = place(pane, (f32::from(win.width), f32::from(win.height)));
    let (line, tone) = match names_line(&k.cap, 8) {
        Some(l) => (l, "text"),
        None if k.err == "timeout" => (trs("KiCad did not send the selection. Enter asks again · Esc cancels"), "bad"),
        None if !k.err.is_empty() => (trs("KiCad could not say what is selected. Enter asks again · Esc cancels"), "bad"),
        None if k.post_on_capture => (trs("Waiting for KiCad's selection… the comment posts when it comes"), "faint"),
        None => (trs("Reading the selection…"), "faint"),
    };
    let img = k.cap["image"].as_str().filter(|s| !s.is_empty()).map(|p| format!("/img?path={}", super::attach::enc(p)));
    // the picture's box is there from the first frame (a quiet empty square until the capture's screenshot comes), so nothing moves when it does
    let pic = img.and_then(|u| match w.screens.images.get(w.screens.attacher.target.as_ref(), &u) { super::images::Slot::Ready(im) => Some(im), _ => None });
    // GPUI applies the image aspect ratio during layout, before ObjectFit. A portrait
    // laid out at the full box width would put the bottom of the selection outside it.
    let thumb = div().w(px(THUMB.0)).h(px(THUMB.1)).flex_none().flex().items_center().justify_center().overflow_hidden().bg(c("raise"))
        .children(pic.map(|im| {
            let (width, height) = super::images::dims(&im.bytes).map(preview_size).unwrap_or(THUMB);
            gpui::img(ImageSource::Image(im)).flex_none().w(px(width)).h(px(height)).object_fit(ObjectFit::Contain)
        }));
    let (opened, painted) = (k.opened, k.painted.clone());
    let card = div().id("kcomment").key_context("KComment").absolute().left(px(x)).top(px(y)).w(px(W)).flex().flex_col().gap_2().p_3()
        .bg(c("panel")).border_1().border_color(c("accent")).text_color(c("text")).text_size(crate::scale::tpx(13.)).occlude()
        .on_action(cx.listener(|this, _: &crate::ClosePopup, _, cx| this.kcomment_close(cx)))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| { window.focus(&focus); cx.stop_propagation(); })
        // the first paint after the key: how long the window took to appear (and where it is, for the e2e)
        .child(canvas(|_, _, _| (), move |b, _, w, _| { if !painted.swap(true, Ordering::Relaxed) { eprintln!("GPUI_LOG {}", json!({"kcomment": "painted", "ms": ms(opened), "at_ms": epoch_ms() as u64})); } crate::art::report("kcomment", b, w.scale_factor()); }).absolute().size_full())
        .child(div().id("kcomment-names").h(px(16.)).text_size(crate::scale::tpx(12.)).text_color(c(tone)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(line))
        .child(div().flex().gap_2().items_start().child(thumb)
            .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                .child(div().min_h(crate::scale::tpx(52.)).px_2().py_1().bg(c("bg")).border_1().border_color(c("line")).child(k.input.clone()))
                .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("Enter posts to the thread · Esc cancels")))));
    Some(card.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn the_preview_fits_both_ends_of_the_selection() {
        assert_eq!(preview_size((400, 800)), (36., 72.));
        assert_eq!(preview_size((800, 400)), (96., 48.));
        assert_eq!(preview_size((800, 800)), (72., 72.));
    }
    #[test] fn enter_posts_the_capture_with_the_note_never_the_note_alone() {
        let cap = json!({"project": "/p/a.kicad_pro", "frame": "FK_PCB", "names": {"references": ["U3"]}, "image": "/h/kicad-comments/a-c1.png", "note": ""});
        let p = post_params(&cap, " move it ", "t1").unwrap();
        assert_eq!((p["note"].as_str(), p["thread"].as_str(), p["names"]["references"][0].as_str(), p["image"].as_str()), (Some("move it"), Some("t1"), Some("U3"), Some("/h/kicad-comments/a-c1.png")));
        assert!(post_params(&cap, "", "t1").is_some(), "the names alone are a comment");
        assert!(post_params(&Value::Null, "why so wide?", "t1").is_none(), "never the note without its capture");
        assert!(post_params(&json!({"names": {}}), "", "t1").is_none(), "nothing to say");
    }
}

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r154_comment, |a, cx, rx| {
    let input = cx.new(|cx| Composer::with_context(cx, "AskInput"));
    input.update(cx, |i,cx| i.set("mine".into(),cx));
    a.screens.kcomment = Some(KComment {
        project: "p".into(), frame: "board", thread: "t1".into(), input,
        cap: json!({}), err: String::new(), post_on_capture: false, ask: 0, posting: None,
        opened: Instant::now(), painted: Arc::default(), focused_in: None.into(),
    });
    a.kcomment_post(cx);
    assert!(rx.try_recv().is_ok());
    a.kcomment_reply("kicad.comment.post", json!({"ok":false,"error":"busy"}), cx);
    assert_eq!(a.screens.kcomment.as_ref().unwrap().input.read(cx).content.as_ref(), "mine");
    a.kcomment_post(cx);
    let field = a.screens.kcomment.as_ref().unwrap().input.clone();
    field.update(cx, |i,cx| i.set("later".into(),cx));
    a.kcomment_reply("kicad.comment.post", json!({"ok":true}), cx);
    assert_eq!(a.screens.kcomment.as_ref().unwrap().input.read(cx).content.as_ref(), "later");
    a.kcomment_post(cx);
    a.kcomment_reply("kicad.comment.post", json!({"ok":true}), cx);
    assert!(a.screens.kcomment.is_none());
});
