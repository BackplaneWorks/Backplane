//! The splash screen (Studio): a picture along the top, what to start under it at the left and the projects last worked in at the right. Up once
//! when the app starts, and again from Help or the logo. It dims nothing and holds nothing up: a click outside it, on its picture, or Esc puts it away.
use super::kit::{one_line, Look};
use crate::{i18n::trs, scale::tpx, string, theme, ui::with_rect, Backplane, Command};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::sync::{Arc, OnceLock};

/// The pictures, a different one each time it opens: the board, and who designed it (screens/splash/CREDITS.md).
const ART: [(&[u8], &str, &str); 4] = [
    (include_bytes!("splash/scope.jpg"), "ThunderScope", "EEVengers"), // i18n-ok: names
    (include_bytes!("splash/fpga.jpg"), "RDIMM DDR5 Tester", "Antmicro"), // i18n-ok: names
    (include_bytes!("splash/caps.jpg"), "RDIMM DDR5 Tester", "Antmicro"), // i18n-ok: names
    (include_bytes!("splash/hub.jpg"), "Isolated USB Hub", "American Embedded"), // i18n-ok: names
];
const NEWS: &str = "https://github.com/BackplaneWorks/Backplane/releases";
const GUIDE: &str = "https://github.com/BackplaneWorks/Backplane/blob/main/docs/onboarding.md";
const WIDE: f32 = 580.;
/// The lettering at the top of the picture: how many times wider than high.
const LOCKUP: f32 = 457. / 96.;
const RECENT: usize = 5;

#[derive(Default)]
pub struct Splash { pub open: bool, /** this start has had its one (or is not to have it) */ pub had: bool, art: Option<usize>, /** KiCad's canvas had been pressed this often when it opened */ pressed: u32 }

fn picture(i: usize) -> Arc<Image> {
    static A: OnceLock<Vec<Arc<Image>>> = OnceLock::new();
    A.get_or_init(|| ART.iter().map(|a| Arc::new(Image::from_bytes(ImageFormat::Jpeg, a.0.to_vec()))).collect())[i].clone()
}
fn lockup() -> Arc<Image> { static A: OnceLock<Arc<Image>> = OnceLock::new(); A.get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("splash/lockup.png").to_vec()))).clone() }

/// The projects last worked in, latest first: the hub's Recent, then the ones the person keeps elsewhere (pinned, in groups), each once.
pub fn recent(data: &Value) -> Vec<&Value> {
    let secs: Vec<&Value> = data["sections"].as_array().into_iter().flatten().filter(|s| s["kind"] == "projects").collect();
    let mut out: Vec<&Value> = Vec::new();
    for first in [true, false] { for s in secs.iter().filter(|s| (s["id"] == "active") == first) { for p in s["rows"].as_array().into_iter().flatten() {
        if p["archived"] != true && !out.iter().any(|o| o["id"] == p["id"]) { out.push(p); }
    } } }
    out.truncate(RECENT); out
}
/// Whether this start gets it now: None while that cannot be told yet.
fn due(data: &Value, wanted: bool) -> Option<bool> {
    if !wanted { return Some(false) }
    if !data["sections"].is_array() { return None }
    Some(!data["tour"].is_object() && !super::migrate::is_up(data))
}
/// After each snapshot.
pub fn sync(app: &mut Backplane, cx: &mut Context<Backplane>) {
    if app.screens.splash.had { return }
    let Some(yes) = due(&app.data, app.local.splash && app.local.editor_shell) else { return };
    app.screens.splash.had = true; if yes { show(app, cx); }
}
fn pressed(app: &Backplane, cx: &App) -> u32 { app.screens.kicad.as_ref().map_or(0, |p| p.read(cx).pressed) }
pub fn show(app: &mut Backplane, cx: &mut Context<Backplane>) {
    let at = pressed(app, cx);
    let s = &mut app.screens.splash;
    let next = s.art.map_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as usize), |i| i + 1);
    s.art = Some(next % ART.len()); s.open = true; s.had = true; s.pressed = at; app.want_focus = true; cx.notify();
}
pub fn close(app: &mut Backplane, cx: &mut Context<Backplane>) -> bool { let was = std::mem::take(&mut app.screens.splash.open); if was { cx.notify(); } was }

/// What a row does (the splash is away by then).
fn go(app: &mut Backplane, act: &str, window: &mut Window, cx: &mut Context<Backplane>) {
    close(app, cx);
    match act {
        "new" => app.new_project(cx),
        "clone" => { app.new_project(cx); let _ = app.tx.try_send(Command::Action("proj-mode".into(), "clone".into())); }
        "chat" => app.new_chat(cx),
        "more" => super::shell::press(app, "ui:palette", window, cx),
        "news" => cx.open_url(NEWS), "guide" => cx.open_url(GUIDE),
        _ => if let Some(id) = act.strip_prefix("open:") { open(app, id, cx) }
    }
}
/// A project, where its work was left: its latest thread with the board on show, or its own page when it has neither.
fn open(app: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    let Some(p) = super::sections::projects(&app.data).into_iter().find(|p| string(p, "id") == id) else { return };
    let (board, thread) = (p["hasBoard"] == true, string(&p["threads"][0], "id"));
    if thread.is_empty() { return app.open_project(id.rsplit('|').next().unwrap_or(id).to_string(), cx) }
    if board { app.screens.projects.view_edit = Some((thread.rsplit('|').next().unwrap_or("").to_string(), "board")); }
    app.select_id(thread, cx);
}

/// Before each frame: KiCad's canvas is a window of its own, so a click outside the splash may have gone to it.
pub fn frame(app: &mut Backplane, cx: &App) { if app.screens.splash.open && pressed(app, cx) != app.screens.splash.pressed { app.screens.splash.open = false; } }
pub fn view(app: &Backplane, window: &Window, cx: &mut Context<Backplane>) -> Option<AnyElement> {
    let s = &app.screens.splash; if !s.open { return None }
    let l = Look::of(app.light()); let room = window.viewport_size();
    // (as wide as it likes, never more than most of the window, and its picture twice as wide as high)
    let wide = f32::from(tpx(WIDE)).min(f32::from(room.width) * 0.9).min(f32::from(room.height) * 0.95); let (_, board, by) = ART[s.art.unwrap_or(0)];
    let round = l.r(5.); let white = |a: f32| hsla(0., 0., 1., a); let dark = |a: f32| hsla(0., 0., 0., a);
    let row = |act: String, icon: &'static str, words: String, end: String| {
        let id = act.clone();
        with_rect(div().id(SharedString::from(format!("splash-{act}"))), move || format!("splash:{id}")).h(l.h(27.)).px(px(8.)).flex().items_center().gap(px(9.)).rounded(l.r(3.)).cursor_pointer()
            .hover(|d| d.bg(l.c("raise"))).child(l.ic(icon, 15., "dim")).child(one_line(words).flex_1()).when(!end.is_empty(), |d| d.child(div().flex_none().text_size(tpx(11.)).text_color(l.c("faint")).child(end)))
            .on_click(cx.listener(move |this, _, w, cx| go(this, &act, w, cx)))
    };
    let head = |t: String| div().h(l.h(24.)).px(px(8.)).flex().items_center().text_size(tpx(11.5)).text_color(l.c("faint")).child(t);
    let col = || div().flex_1().min_w_0().flex().flex_col();
    let art = div().id("splash-art").relative().flex_none().w_full().h(px(wide / 2.)).rounded_t(round).overflow_hidden().bg(dark(1.)).cursor_pointer()
        .child(img(ImageSource::Image(picture(s.art.unwrap_or(0)))).size_full().rounded_t(round).object_fit(ObjectFit::Cover))
        // the words' own shade at each end of the picture
        .child(div().absolute().top_0().left_0().right_0().h(relative(0.34)).rounded_t(round).bg(linear_gradient(180., linear_color_stop(dark(0.62), 0.), linear_color_stop(dark(0.), 1.))))
        .child(div().absolute().bottom_0().left_0().right_0().h(relative(0.3)).bg(linear_gradient(0., linear_color_stop(dark(0.88), 0.), linear_color_stop(dark(0.), 1.))))
        .child(img(ImageSource::Image(lockup())).absolute().top(tpx(16.)).left(tpx(18.)).h(tpx(24.)).w(tpx(24. * LOCKUP)))
        .child(div().absolute().top(tpx(19.)).right(tpx(18.)).text_size(tpx(13.)).text_color(white(0.92)).child(crate::build_version::VERSION))
        .child(div().absolute().bottom(tpx(11.)).left(tpx(18.)).flex().flex_col().text_size(tpx(11.5)).text_color(white(0.72))
            .child(div().text_color(white(0.95)).child(board)).child(by))
        .on_click(cx.listener(|this, _, _, cx| { close(this, cx); }));
    let mut left = col().child(head(trs("New")))
        .child(row("new".into(), "folder-plus", trs("New project…"), String::new()))
        .child(row("clone".into(), "folder-down", trs("Clone from git"), String::new()))
        .child(row("chat".into(), "message-square", trs("New chat"), String::new()));
    left = left.child(div().flex_1());
    let mut right = col(); let seen = recent(&app.data);
    if seen.is_empty() { right = right.child(head(trs("Getting started"))).child(row("guide".into(), "book", trs("Documentation"), String::new())); }
    else {
        right = right.child(head(trs("Recent projects")));
        for p in &seen { right = right.child(row(format!("open:{}", string(p, "id")), if p["hasBoard"] == true { "circuit-board" } else { "folder" }, crate::streamer::project_shown(&string(p, "title")), string(p, "age"))); }
        right = right.child(row("more".into(), "search", trs("More…"), String::new()));
    }
    let foot = div().flex().gap(px(14.)).px(px(12.)).py(px(8.)).border_t_1().border_color(l.c("line"))
        .child(col().child(row("news".into(), "external-link", trs("What's new"), String::new()))).child(col().child(if seen.is_empty() { div().into_any_element() } else { row("guide".into(), "book", trs("Documentation"), String::new()).into_any_element() }));
    let card = with_rect(div().id("splash"), || "splash".into()).w(px(wide)).flex().flex_col().rounded(round).bg(l.c("panel")).border_1().border_color(l.seam()).shadow_2xl().occlude().map(theme::heads).text_size(tpx(13.)).text_color(l.c("text"))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(art).child(div().flex().gap(px(14.)).px(px(12.)).pt(px(10.)).pb(px(10.)).child(left).child(right)).child(foot);
    Some(div().id("splash-back").absolute().top_0().left_0().size_full().flex().items_center().justify_center().occlude()
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| { close(this, cx); })).on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| { close(this, cx); }))
        .child(card).into_any_element())
}

#[cfg(test)] mod tests {
    use super::{due, recent, ART}; use serde_json::json;
    #[test] fn the_latest_projects_come_first_and_once() {
        let d = json!({"sections": [{"id": "pinned", "kind": "projects", "rows": [{"id": "h|a"}, {"id": "h|b"}]}, {"id": "recent", "kind": "threads", "rows": [{"id": "h|t"}]},
            {"id": "active", "kind": "projects", "rows": [{"id": "h|c"}, {"id": "h|a"}, {"id": "h|x", "archived": true}]}, {"id": "g", "kind": "projects", "rows": [{"id": "h|d"}, {"id": "h|e"}, {"id": "h|f"}]}]});
        assert_eq!(recent(&d).iter().map(|p| p["id"].as_str().unwrap()).collect::<Vec<_>>(), ["h|c", "h|a", "h|b", "h|d", "h|e"]);
        assert!(recent(&json!({})).is_empty());
    }
    #[test] fn it_waits_for_the_hub_and_stays_out_of_the_way_of_setup() {
        assert_eq!(due(&json!({}), true), None);
        assert_eq!(due(&json!({"sections": []}), true), Some(true));
        assert_eq!(due(&json!({"sections": []}), false), Some(false));
        assert_eq!(due(&json!({"sections": [], "tour": {"step": 1}}), true), Some(false));
        assert_eq!(due(&json!({"sections": [], "migrate": {}}), true), Some(false));
    }
    #[test] fn every_picture_is_a_jpeg_twice_as_wide_as_high() {
        for a in ART { let i = image::load_from_memory(a.0).unwrap(); assert_eq!(i.width(), i.height() * 2, "{}", a.1); }
    }
}
