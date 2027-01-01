//! The Theme panel (Window, Theme): every theme there is, and what the one in force is made of, changed while it is looked at. A change belongs to
//! the theme it was made on and to this device (local.rs `tweaks`); it can be taken back, or kept as a theme file of the person's own (theme.rs).
use super::{docking::R, kit::{self, one_line, Look}, shell::{self, row_of, section}};
use crate::{i18n::{tf, trs}, scale::tpx, theme, ui::with_rect, Backplane};
use gpui::{prelude::*, *};

/// A slider the mouse has hold of: which, and the changes as they were before it.
#[derive(Clone)]
pub struct Slide { key: String, was: theme::Skin }

fn tweaks(app: &Backplane) -> theme::Skin { app.local.tweaks.get(&app.local.theme).cloned().unwrap_or_default() }
/// Drawn again in the theme as it now is.
fn dress(app: &mut Backplane, cx: &mut Context<Backplane>) { app.local.dress(); app.local.apply_icon(); app.ui_epoch += 1; cx.refresh_windows(); cx.notify(); }
fn set(app: &mut Backplane, key: &str, value: &str, cx: &mut Context<Backplane>) { if app.local.set("tweak", &format!("{key}={value}")) { app.screens.shell.said.clear(); dress(app, cx); } } // i18n-ok: a setting's name and value
fn put(app: &mut Backplane, key: &str, value: &str, cx: &mut Context<Backplane>) { set(app, key, value, cx); app.local.save(); }
/// Esc, or the right button, while a slider is held.
pub fn undo(app: &mut Backplane, s: Slide) { if s.was == theme::Skin::default() { app.local.tweaks.remove(&app.local.theme); } else { app.local.tweaks.insert(app.local.theme.clone(), s.was); } app.screens.shell.picked = None; app.local.dress(); app.local.apply_icon(); app.ui_epoch += 1; }
fn hsl(light: bool, token: &str) -> [f32; 3] { let h: Hsla = theme::color(light, token).into(); [h.h, h.s, h.l] }
/// The mouse is at `x` with slider `s` held.
pub fn slid(app: &mut Backplane, s: &Slide, x: f32, cx: &mut Context<Backplane>) {
    let Some(r) = app.screens.shell.slides.borrow().get(&s.key).copied().filter(|r| r.w > 1.) else { return }; let part = ((x - r.x) / r.w).clamp(0., 1.);
    if let Some(n) = s.key.strip_prefix("pick:").and_then(|n| n.parse::<usize>().ok()) {
        let Some((token, mut v)) = app.screens.shell.picked else { return }; v[n] = part; app.screens.shell.picked = Some((token, v));
        let c = theme::code(Hsla { h: v[0], s: v[1], l: v[2], a: 1. }.into()); set(app, &format!("color:{token}"), &c, cx); // i18n-ok: a setting's name
    } else if let Some((k, lo, hi, _)) = theme::DIALS.iter().find(|d| d.0 == s.key) { let v = lo + part * (hi - lo); let v = if matches!(*k, "corners" | "gap") { v.round() } else { v }; set(app, k, &format!("{v:.3}"), cx); }
}
/// A number as a bar filled as far as it goes: dragged, or pressed twice for the theme's own.
fn slider(l: &Look, app: &Backplane, key: String, name: &str, part: f32, shown: String, fill: Background, cx: &mut Context<Backplane>) -> Div {
    let (at, k, k2, k3) = (app.screens.shell.slides.clone(), key.clone(), key.clone(), key.clone());
    row_of(l, name).child(with_rect(super::kit::slide_in(l.light, part, fill).flex_1().min_w_0().id(SharedString::from(format!("theme-{key}"))), move || format!("theme:{k3}")).cursor(CursorStyle::ResizeLeftRight).hover(|s| s.border_color(l.c("accent")))
        .child(canvas(move |b, _, _| { at.borrow_mut().insert(k, R::new(f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))); }, |_, _, _, _| {}).absolute().inset_0())
        .child(div().absolute().inset_0().px(px(8.)).flex().items_center().text_size(tpx(12.)).child(shown))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if e.click_count == 2 && !k2.starts_with("pick:") { put(this, &k2, "", cx); return }
            let s = Slide { key: k2.clone(), was: tweaks(this) }; slid(this, &s, f32::from(e.position.x), cx); shell::hold(this, s); cx.notify();
        })))
}
/// One of a few words.
fn choice(l: &Look, key: &'static str, name: &str, now: &str, of: &[(&str, &str)], cx: &mut Context<Backplane>) -> Div {
    let mut row = div().flex_1().min_w_0().flex().flex_wrap().gap(px(4.)).py(px(2.));
    for (v, label) in of {
        let on = *v == now; let (v, tag) = (v.to_string(), format!("theme:{key}:{v}"));
        row = row.child(kit::choice(l.light, with_rect(div().id(SharedString::from(tag.clone())), move || tag), on).h(l.h(24.)).px(px(9.)).flex().items_center().cursor_pointer().text_size(tpx(12.)).child(one_line(trs(label)).relative())
            .on_click(cx.listener(move |this, _, _, cx| put(this, key, &v, cx))));
    }
    row_of(l, name).child(row)
}

const DIAL_NAMES: [(&str, &str); 7] = [("contrast", "Contrast"), ("surface", "Brightness"), ("depth", "Depth"), ("corners", "Corners"), ("gap", "Spacing"), ("density", "Row height"), ("edge", "Lit edges")]; // i18n-ok: drawn through trs

pub fn panel(app: &mut Backplane, l: &Look, cx: &mut Context<Backplane>) -> AnyElement {
    let mut col = div().id("theme-panel").flex_1().min_h_0().overflow_y_scroll().pb(px(12.)).flex().flex_col();
    // the themes
    col = col.child(section(l, trs("Themes"), String::new()));
    let mut tiles = div().flex_none().p(px(8.)).flex().flex_wrap().gap(px(6.));
    for (id, name) in theme::list() {
        let on = app.local.theme == id; let [page, card, accent] = theme::preview(&id, l.light); let own = id.starts_with("file:"); let tag = format!("theme:use:{id}"); // i18n-ok: an id
        tiles = tiles.child(with_rect(div().id(SharedString::from(tag.clone())), move || tag).w(tpx(98.)).flex_none().rounded(l.r(3.)).overflow_hidden().border_1().border_color(l.c(if on { "accent" } else { "line" })).cursor_pointer().hover(|s| s.border_color(l.c("accent")))
            .child(div().h(tpx(26.)).bg(page).p(px(4.)).flex().gap(px(4.)).child(div().flex_1().h_full().bg(card)).child(div().w(tpx(16.)).h_full().bg(accent)))
            .child(div().h(tpx(22.)).px(px(6.)).flex().items_center().bg(l.c("raise")).text_size(tpx(12.)).text_color(l.c(if on { "text" } else { "dim" })).child(one_line(if own { name } else { trs(&name) })))
            .on_click(cx.listener(move |this, _, _, cx| { this.screens.shell.picked = None; this.screens.shell.said.clear(); this.local_press("theme", &id, cx); })));
    }
    col = col.child(tiles);
    for (f, why) in theme::broken().into_iter().take(4) { col = col.child(div().px(px(12.)).pb(px(6.)).text_size(tpx(12.)).text_color(l.c("bad")).child(format!("{f}: {why}"))); } // i18n-ok: a file and what its reader said
    // what it is made of
    col = col.child(section(l, trs("Shape"), String::new())).child(div().h(px(5.)));
    for (k, name) in DIAL_NAMES {
        let Some((_, lo, hi, _)) = theme::DIALS.iter().find(|d| d.0 == k).copied() else { continue }; let v = theme::dial(k);
        let shown = match k { "corners" | "gap" => format!("{v:.0} px"), "surface" => format!("{:+.0}%", v * 100.), _ => format!("{:.0}%", v * 100.) }; // i18n-ok: numbers
        col = col.child(slider(l, app, k.into(), name, (v - lo) / (hi - lo), shown, l.part(), cx));
    }
    let word = |k: &str, d: &str| Some(theme::word(k)).filter(|w| !w.is_empty()).unwrap_or(d.into());
    col = col.child(choice(l, "tabs", "Tabs", &word("tabs", "raised"), &[("raised", "Raised"), ("underline", "Underlined")], cx)); // i18n-ok: drawn through trs
    let faces: Vec<(&str, &str)> = [("Roboto", "Roboto"), ("DINish", "DIN"), ("JetBrains Mono", "Mono"), (".SystemUIFont", "System")].to_vec(); // i18n-ok: font names
    col = col.child(choice(l, "font", "Text font", app.local.face().as_ref(), &faces, cx)); // i18n-ok: drawn through trs
    let mut heads = vec![("text", "As the text")]; heads.extend(faces); // i18n-ok: drawn through trs
    col = col.child(choice(l, "heads", "Headings", &word("heads", "text"), &heads, cx)); // i18n-ok: drawn through trs
    if !l.light { col = col.child(choice(l, "board", "Board colours", &word("board", "classic"), &[("studio", "Vivid"), ("classic", "Classic")], cx)); } // i18n-ok: drawn through trs
    // its colours
    col = col.child(div().h(px(6.))).child(section(l, trs("Colours"), String::new())).child(div().h(px(5.)));
    let mut dots = div().flex_1().flex().flex_wrap().gap(px(5.)); let now = theme::active_accent_rgb(l.light);
    for (id, name, hex) in theme::ACCENTS {
        let rgb: Hsla = rgb(hex).into();
        let on = if app.local.accent.is_empty() && !tweaks(app).colors.contains_key("accent") { id == "orange" } else { now == hex };
        dots = dots.child(with_rect(div().id(SharedString::from(format!("theme-accent-{id}"))), move || format!("theme:accent:{name}")).size(tpx(20.)).rounded(l.r(3.)).bg(rgb).border_2().border_color(if on { l.c("text") } else { rgb }).cursor_pointer().tooltip(crate::keys::tip(name, "", l.light))
            .on_click(cx.listener(move |this, _, _, cx| { this.screens.shell.picked = None; this.local_press("accent", id, cx) })));
    }
    col = col.child(row_of(l, "Accent").child(dots)); // i18n-ok: drawn through trs
    // app icon
    col = col.child(div().h(px(6.))).child(section(l, trs("App icon"), String::new()));
    let mut icons = div().flex_none().p(px(8.)).flex().flex_wrap().gap(px(6.));
    for (id, name) in crate::appicon::ICONS {
        let on = app.local.app_icon == id;
        let spec = crate::appicon::resolve(id, app.local.editor_shell, now);
        let tag = format!("theme:icon:{id}");
        icons = icons.child(with_rect(div().id(SharedString::from(tag.clone())), move || tag).w(tpx(76.)).flex_none().rounded(l.r(3.)).overflow_hidden().border_1().border_color(l.c(if on { "accent" } else { "line" })).cursor_pointer().hover(|s| s.border_color(l.c("accent")))
            .child(div().h(tpx(38.)).bg(l.c("bg")).flex().items_center().justify_center().child(crate::appicon::preview(spec, 28.)))
            .child(div().h(tpx(20.)).px(px(4.)).flex().items_center().justify_center().bg(l.c("raise")).text_size(tpx(11.)).text_color(l.c(if on { "text" } else { "dim" })).child(one_line(trs(name))))
            .on_click(cx.listener(move |this, _, _, cx| this.local_press("app-icon", id, cx))));
    }
    col = col.child(icons);
    let changed = tweaks(app); let picked = app.screens.shell.picked;
    for (token, name) in theme::EDITABLE {
        let c = theme::color(l.light, token); let open = picked.is_some_and(|p| p.0 == token); let light = l.light; let mine = changed.colors.contains_key(token);
        col = col.child(with_rect(div().id(SharedString::from(format!("theme-c-{token}"))), move || format!("theme:color:{token}")).flex_none().h(l.h(26.)).px(px(12.)).flex().items_center().gap(px(9.)).cursor_pointer().when(open, |d| d.relative().bg(l.row()).children(l.row_bar())).when(!open, |d| d.hover(|s| s.bg(l.shade("panel", 0.06))))
            .child(div().size(tpx(14.)).flex_none().rounded(l.r(2.)).bg(c).border_1().border_color(l.c("line"))).child(one_line(trs(name)).flex_1()).when(mine, |d| d.child(div().size(px(5.)).rounded_full().bg(l.c("accent"))))
            .child(div().flex_none().font(crate::art::mono_font()).text_size(tpx(11.)).text_color(l.c("dim")).child(theme::code(c)))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| { let s = &mut this.screens.shell; if e.click_count() == 2 { s.picked = None; put(this, &format!("color:{token}"), "", cx); return } s.picked = if s.picked.is_some_and(|p| p.0 == token) { None } else { Some((token, hsl(light, token))) }; cx.notify(); }))); // i18n-ok: a setting's name
        if let Some((_, v)) = picked.filter(|_| open) {
            let at = |h, s, b| Hsla { h, s, l: b, a: 1. }; let whole = |a: Hsla, b: Hsla| linear_gradient(90., linear_color_stop(a, 0.), linear_color_stop(b, 1.));
            for (n, name, shown, fill) in [(0, "Hue", format!("{:.0}°", v[0] * 360.), whole(at(v[0], 0.6, 0.35), at(v[0], 0.8, 0.45))), (1, "Saturation", format!("{:.0}%", v[1] * 100.), whole(at(v[0], 0., 0.4), at(v[0], v[1], 0.4))), (2, "Lightness", format!("{:.0}%", v[2] * 100.), whole(at(v[0], v[1], 0.), at(v[0], v[1], v[2].min(0.6))))] { col = col.child(slider(l, app, format!("pick:{n}"), name, v[n], shown, fill, cx)); } // i18n-ok: drawn through trs
        }
    }
    // kept or taken back
    let any = changed != theme::Skin::default(); let own = app.local.theme.starts_with("file:"); // i18n-ok: an id
    let act = |id: &'static str, label: &str, on: bool, cx: &mut Context<Backplane>| l.key(with_rect(div().id(id), move || format!("theme:{id}")), false).h(l.h(26.)).px(px(10.)).flex().items_center().when(!on, |d| d.opacity(0.45)).when(on, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| pressed(this, id, cx)))).child(one_line(trs(label)).relative());
    let mut foot = div().flex_none().p(px(8.)).border_t_1().border_color(l.c("rule")).flex().flex_wrap().gap(px(6.)).child(act("reset", "Undo changes", any, cx)); // i18n-ok: drawn through trs
    if own { foot = foot.child(act("update", "Save", any, cx)); } // i18n-ok: drawn through trs
    foot = foot.child(act("save", "Save as new", true, cx)).child(act("folder", "Theme files", true, cx)); // i18n-ok: drawn through trs
    let said = app.screens.shell.said.clone();
    div().size_full().flex().flex_col().child(col).when(!said.is_empty(), |d| d.child(div().flex_none().px(px(12.)).py(px(6.)).text_size(tpx(12.)).text_color(l.c("dim")).child(said))).child(foot).into_any_element()
}
fn pressed(app: &mut Backplane, what: &str, cx: &mut Context<Backplane>) {
    app.screens.shell.picked = None; app.screens.shell.said.clear();
    match what {
        "reset" => { app.local.set("theme-reset", ""); app.local.save(); }
        "save" | "update" => match theme::save(&app.local.theme, &tweaks(app), what == "update") {
            // the file holds the changes now: the theme they were made on is as it was
            Ok(id) => { app.local.set("theme-reset", ""); app.local.set("theme", &id); app.local.save(); let f = format!("{}.json", id.trim_start_matches("file:")); app.screens.shell.said = tf("gpui.theme.saved", &[("file", f.into())]); } // i18n-ok: a file's name
            Err(e) => app.screens.shell.said = e,
        },
        "folder" => if let Some(d) = theme::dir() { let _ = std::fs::create_dir_all(&d); cx.reveal_path(&d); app.screens.shell.said = d.display().to_string(); },
        _ => {}
    }
    dress(app, cx);
}
