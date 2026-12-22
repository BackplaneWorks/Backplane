//! The Files tab's video player. GPUI has no video decoder, so the hub decodes a project video once (`files.video`, files/scripts/video.sh:
//! its first minute as JPEGs, 8 a second, at most 640 px wide) and the pane plays those frames through `/img` on a timer: Play/Pause,
//! a scrub bar, the time, Restart, and the system player for the full file. A frame is shown only once it has arrived (the timer waits
//! for it, a few ahead are asked for), so a slow link slows the picture instead of skipping it. No ffmpeg, or a linked machine's file:
//! the reply says why and the system player (or Download) is offered.
use super::super::images::{Images, Slot};
use super::super::{attach::Target, viewer};
use super::{act, Do};
use crate::hub::Command;
use crate::i18n::{tf, trs};
use crate::{theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Video {
    pub rel: String,
    pub dir: String,
    pub frames: u32,
    pub fps: u32,
    pub dur_ms: Option<u64>,
    pub capped: bool,
    /// The frame on show (0-based; while it is on its way the newest one before it that arrived is drawn).
    pub at: u32,
    pub playing: bool,
    pub ticking: bool,
    pub err: String,
    pub ready: bool,
    /// The row it was opened from (Open in the system player).
    pub row: usize,
}

pub fn frame_url(v: &Video, i: u32) -> String { format!("/img?path={}", super::super::attach::enc(&format!("{}/f{:05}.jpg", v.dir, i + 1))) }
/// `m:ss` for a time in ms.
pub fn clock(ms: u64) -> String { let s = ms / 1000; format!("{}:{:02}", s / 60, s % 60) }
fn ms_of(v: &Video, i: u32) -> u64 { i as u64 * 1000 / v.fps.max(1) as u64 }

/// Open `rel` (the visible row `row`) in the player: ask the hub for its frames.
pub fn open(this: &mut Backplane, rel: &str, row: usize, cx: &mut Context<Backplane>) {
    this.screens.files.video = Some(Video { rel: rel.to_string(), fps: 8, row, ..Default::default() });
    let mut p = json!({"path": rel}); p["thread"] = json!(super::thread_id(this));
    let _ = this.tx.try_send(Command::Rpc("files.video".into(), super::super::settings::Secret(p), "files-video"));
    cx.notify();
}
pub fn close(this: &mut Backplane, cx: &mut Context<Backplane>) { this.screens.files.video = None; cx.notify(); }

/// The hub's answer: the frames are ready (play from the start) or why not.
pub fn reply(this: &mut Backplane, ok: bool, why: &str, cx: &mut Context<Backplane>) {
    let r: Value = serde_json::from_str(why).unwrap_or(Value::Null);
    let Some(v) = this.screens.files.video.as_mut() else { return };
    if ok && r["path"].as_str().is_some_and(|p| p != v.rel) { return } // an answer about a video no longer on show
    if !ok || r["frames"].as_u64().unwrap_or(0) == 0 { v.err = if ok { trs("This video has no frames to show") } else { trs(why) }; cx.notify(); return }
    v.dir = r["dir"].as_str().unwrap_or("").to_string(); v.frames = r["frames"].as_u64().unwrap_or(0) as u32; v.fps = r["fps"].as_u64().unwrap_or(8).max(1) as u32;
    v.dur_ms = r["durationMs"].as_u64(); v.capped = r["capped"] == true; v.ready = true; v.at = 0;
    play(this, true, cx);
}

/// Play (from the start when at the end) or pause.
pub fn play(this: &mut Backplane, on: bool, cx: &mut Context<Backplane>) {
    let Some(v) = this.screens.files.video.as_mut() else { return };
    if !v.ready { return }
    if on && v.at + 1 >= v.frames { v.at = 0; }
    v.playing = on;
    let start = on && !v.ticking;
    if start { v.ticking = true; }
    cx.notify();
    if start { tick(cx); }
}
pub fn seek(this: &mut Backplane, frac: f32, cx: &mut Context<Backplane>) {
    let Some(v) = this.screens.files.video.as_mut() else { return };
    if !v.ready { return }
    v.at = ((frac.clamp(0., 1.) * v.frames as f32) as u32).min(v.frames.saturating_sub(1));
    cx.notify();
}

/// One step a frame's time apart while playing: the next frame once it has arrived, a few after it asked for.
fn tick(cx: &mut Context<Backplane>) {
    cx.spawn(async move |weak, cx| loop {
        let wait = weak.update(cx, |this, _| this.screens.files.video.as_ref().map_or(125, |v| 1000 / v.fps.max(1) as u64)).unwrap_or(125);
        cx.background_executor().timer(std::time::Duration::from_millis(wait)).await;
        let go = weak.update(cx, |this, cx| {
            let target = this.screens.attacher.target.clone();
            let images = this.screens.images.clone();
            let Some(v) = this.screens.files.video.as_mut() else { return false };
            if !v.playing { v.ticking = false; return false }
            let next = v.at + 1;
            if next >= v.frames { v.playing = false; v.ticking = false; cx.notify(); return false }
            for k in next..(next + 4).min(v.frames) { let _ = images.get(target.as_ref(), &frame_url(v, k)); }
            if !matches!(images.peek(&frame_url(v, next)), Some(Slot::Loading) | None) { v.at = next; cx.notify(); }
            true
        }).unwrap_or(false);
        if !go { break }
    }).detach();
}

/// Each frame (filesui::sync): the frame on show is asked for before the frame's image poll looks (asked only while drawing, nothing
/// would draw again when it arrived).
pub fn sync(this: &mut Backplane) {
    let target = this.screens.attacher.target.clone();
    let Some(v) = this.screens.files.video.as_ref() else { return };
    if v.ready { let _ = this.screens.images.get(target.as_ref(), &frame_url(v, v.at)); }
}

/// The player page: the bar (back to the list, the name, the system player), the picture, the controls.
pub fn page(cx: &mut Context<Backplane>, light: bool, v: &Video, images: &Images, target: Option<&Target>, frame_box: &ScrollHandle, media: &super::super::media_copy::State, actions: AnyElement) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let name = v.rel.rsplit('/').next().unwrap_or(&v.rel).to_string();
    let row = v.row;
    let bar = viewer::bar_wrap(light)
        .child(viewer::tall(div().id("vid-back")).gap_1().px_2().text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text")))
            .child(crate::art::icon("chevron-left", 13., c("dim"))).child(trs("Files")).on_click(cx.listener(|this, _, _, cx| close(this, cx))))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_size(crate::scale::tpx(12.)).child(name.clone()))
        .child(super::super::media_copy::actions(cx, light, media, format!("video-{}",v.rel), v.rel.clone(), name, true))
        .child(viewer::tall(div().id("vid-system")).flex_none().size(crate::scale::tpx(super::super::head::BTN_H)).justify_center().cursor_pointer().hover(|s| s.bg(c("raise")))
            .child(crate::art::icon("external-link", 14., c("dim"))).tooltip(crate::keys::tip(&trs("Open in the system player"), "", light))
            .on_click(cx.listener(move |this, _, w, cx| { if let Some(v) = this.screens.files.video.as_mut() { v.playing = false; } act(this, Do::Reveal(row, true), Some(w), cx) })))
        .child(actions);
    let body: AnyElement = if !v.err.is_empty() {
        div().p_3().flex().flex_col().gap_2().child(div().text_color(c("bad")).child(v.err.clone()))
            .child(div().text_color(c("dim")).text_size(crate::scale::tpx(12.)).child(trs("Open in the system player"))).into_any_element()
    } else if !v.ready {
        div().p_3().text_color(c("dim")).child(trs("Preparing the video…")).into_any_element()
    } else {
        // the frame on show once it has arrived, else the newest one before it that has (never a blank between two frames)
        let _ = images.get(target, &frame_url(v, v.at));
        let ready = (0..=v.at).rev().take(16).find_map(|k| match images.peek(&frame_url(v, k)) { Some(Slot::Ready(img)) => Some((frame_url(v, k), img)), _ => None });
        let pic: AnyElement = match ready {
            Some((url, img)) => {
                // Fit the frame inside the visible box without cropping, keeping its aspect ratio.
                let b = frame_box.bounds().size;
                let (bw, bh) = ((f32::from(b.width) - 16.).max(160.), (f32::from(b.height) - 16.).max(120.));
                let (w, h) = super::super::images::dims(&img.bytes)
                    .map_or((bw, bh), |(iw, ih)| fit_box(iw, ih, bw, bh));
                gpui::img(images.decoded(&url).map_or(ImageSource::Image(img), ImageSource::Render))
                    .id("vid-frame")
                    .w(px(w))
                    .h(px(h))
                    .object_fit(ObjectFit::Contain)
                    .flex_none()
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        let total = v.dur_ms.unwrap_or_else(|| ms_of(v, v.frames));
        let frac = if v.frames > 1 { v.at as f32 / (v.frames - 1) as f32 } else { 0. };
        let playing = v.playing;
        // the scrub bar: 100 pressable steps (a press on one shows that point of the clip), filled up to the frame on show
        let mut scrub = div().id("vid-scrub").flex_1().min_w(px(60.)).h(px(18.)).flex().items_center();
        for k in 0..100u32 {
            let f = k as f32 / 99.;
            scrub = scrub.child(div().id(("vid-step", k as usize)).flex_1().h_full().flex().items_center().cursor_pointer()
                .child(div().w_full().h(px(if (f - frac).abs() < 0.006 { 10. } else { 4. })).bg(c(if f <= frac { "accent" } else { "line" })))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| seek(this, f, cx))));
        }
        let controls = div().flex().items_center().gap_3().px_3().py_2().border_t_1().border_color(c("line")).bg(c("panel"))
            .child(viewer::tall(div().id("vid-play")).flex_none().px_2().gap_1().flex().items_center().border_1().rounded(px(4.)).border_color(c("accent")).bg(c("accent")).text_color(c("on-accent")).cursor_pointer()
                .text_size(crate::scale::tpx(12.)).child(crate::art::icon(if playing { "pause" } else { "play" }, 13., c("on-accent"))).child(if playing { trs("Pause") } else { trs("Play") })
                .on_click(cx.listener(move |this, _, _, cx| play(this, !playing, cx))))
            .child(viewer::tall(div().id("vid-restart")).flex_none().px_2().flex().items_center().border_1().rounded(px(4.)).border_color(c("line")).bg(c("raise")).cursor_pointer()
                .child(crate::art::icon("skip-back", 13., c("text"))).tooltip(crate::keys::tip(&trs("Restart"), "", light))
                .on_click(cx.listener(|this, _, _, cx| { seek(this, 0., cx); play(this, true, cx) })))
            .child(scrub)
            .child(div().flex_none().text_size(crate::scale::tpx(11.)).text_color(c("dim")).font_family("monospace").child(format!("{} / {}", clock(ms_of(v, v.at)), clock(total))));
        let mut col = div().size_full().flex().flex_col().min_h_0()
            .child(div().id("vid-box").flex_1().min_h_0().overflow_hidden().flex().items_center().justify_center().track_scroll(frame_box).bg(gpui::black()).child(pic))
            .child(controls);
        if v.capped { col = col.child(div().px_3().py_1().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("gpui.b.files.video.first", &[("total", clock(total).into())]))); }
        col.into_any_element()
    };
    div().size_full().flex().flex_col().child(bar).child(div().flex_1().min_h_0().flex().flex_col().child(body)).into_any_element()
}

/// Fit `(iw, ih)` inside `(bw, bh)` preserving aspect ratio without cropping.
pub fn fit_box(iw: u32, ih: u32, bw: f32, bh: f32) -> (f32, f32) {
    if iw == 0 || ih == 0 || bw <= 0. || bh <= 0. { return (bw.max(1.), bh.max(1.)); }
    let k = (bw / iw as f32).min(bh / ih as f32);
    ((iw as f32 * k).max(1.), (ih as f32 * k).max(1.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn times_and_frames_read_as_a_player_shows_them() {
        assert_eq!(clock(0), "0:00"); assert_eq!(clock(1_499), "0:01"); assert_eq!(clock(61_000), "1:01");
        let v = Video { dir: "/h/video/v1-1-2".into(), fps: 8, frames: 12, ..Default::default() };
        assert_eq!(frame_url(&v, 0), "/img?path=%2Fh%2Fvideo%2Fv1-1-2%2Ff00001.jpg"); assert_eq!(ms_of(&v, 8), 1000);
    }
    #[test] fn video_frame_fits_inside_viewport_without_cropping() {
        let (w, h) = fit_box(1920, 1080, 640., 400.);
        assert!(w <= 640.01 && h <= 400.01);
        assert!((w / h - 16. / 9.).abs() < 0.01);
        let (pw, ph) = fit_box(1080, 1920, 640., 400.);
        assert!(pw <= 640.01 && ph <= 400.01);
        assert!((ph - 400.).abs() < 0.01);
    }
}
