//! The studio's controls down the right side: three tabs of sections, each a few sliders, choices or the board's parts.
use super::{panel::*, state::*, *};
use crate::{
    input::TextInput,
    scale::tpx,
    screens::kit::{self, Look, one_line},
    ui::with_rect,
};
use std::rc::Rc;

const TABS: [(&str, &str); 3] = [("Light", "Lighting & Exposure"), ("Surface", "Board & Optics"), ("Inspect", "Parts, Cutaway & Export")]; // i18n-ok: drawn through trs
/// The sections that are only sliders, by the tab they are in.
#[rustfmt::skip]
const LIGHT: [(&str, &[&str]); 3] = [
    ("Environment", &["env", "rotation"]), ("Key Light", &["key"]), ("Image", &["exposure", "ao", "samples"]), // i18n-ok: drawn through trs
];
#[rustfmt::skip]
const SURFACE: [(&str, &[&str]); 3] = [
    ("Soldermask", &["opacity"]), ("Micro-Surface", &["relief", "coat", "rough"]), ("Optics", &["focal", "aperture", "focusOffset"]), // i18n-ok: drawn through trs
];
#[rustfmt::skip]
const CUTS: [(&str, &str, &str, &str); 3] = [
    ("clipX", "X / Width", "minX", "maxX"), ("clipY", "Y / Depth", "minY", "maxY"), ("clipZ", "Z / Height", "minZ", "maxZ"), // i18n-ok: drawn through trs
];
/// The most rows of the part list that show at once.
const ROWS: usize = 8;

fn paint(code: &str) -> Rgba { rgb(u32::from_str_radix(code.trim_start_matches('#'), 16).unwrap_or(0xffffff)) }
/// A name, and beside it what it is set with.
fn row(l: &Look, name: &str) -> Div {
    div().flex_none().min_h(l.h(27.)).px(px(10.)).flex().items_center().gap(px(9.)).child(div().flex_none().w(tpx(86.)).text_color(l.c("dim")).child(one_line(trs(name)).w_full().text_right()))
}
fn note(l: &Look, words: &str) -> Div { div().px(px(10.)).py(px(4.)).text_color(l.c("faint")).whitespace_normal().child(trs(words)) }
impl Backplane {
    /// The two fields there are, made once.
    pub(super) fn studio_fields(&mut self, cx: &mut Context<Self>) {
        if self.screens.studio.stage.search.is_some() { return }
        let hint: SharedString = trs(SEARCH).into();
        let search = cx.new(|cx| TextInput::new(cx).hint(hint).field());
        cx.observe(&search, |app, f, cx| {
            let now = f.read(cx).content.to_string();
            let s = &mut app.screens.studio.stage.state;
            if s.part_filter != now { s.part_filter = now; cx.notify(); }
        }).detach();
        let code = cx.new(|cx| TextInput::new(cx).hint("#rrggbb".into()).field());
        // a whole colour typed is worn at once
        cx.observe(&code, |app, f, cx| {
            let now = f.read(cx).content.to_string();
            let said = app.screens.studio.stage.state.set_tint(&now);
            if said.is_some() { app.studio_say(said); cx.notify(); }
        }).detach();
        (self.screens.studio.stage.search, self.screens.studio.stage.code) = (Some(search), Some(code));
    }

    /// The mouse is at `x` with a slider held.
    fn studio_slid(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let st = &mut self.screens.studio.stage;
        let Some(d) = st.state.drag else { return };
        let Some(b) = st.sliders.borrow().get(d.key).copied().filter(|b| b.size.width > px(1.)) else { return };
        let said = st.state.slide(d.key, (x - b.origin.x) / b.size.width);
        if said.is_some() { self.studio_say(said); cx.notify(); }
    }
    fn studio_let_go(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.screens.studio.stage;
        st.held.set(false);
        if st.state.drag.take().is_some() { cx.notify(); }
    }
    /// The slider that is held goes back to where it was. False: none is.
    pub(super) fn studio_undo_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let st = &mut self.screens.studio.stage;
        st.held.set(false);
        let Some(d) = st.state.drag.take() else { return false };
        let said = st.state.put_raw(d.key, d.was);
        self.studio_say(said);
        cx.notify();
        true
    }
    /// What the mouse does while it holds a slider, wherever it goes.
    pub(super) fn studio_grip(&self, cx: &mut Context<Self>) -> AnyElement {
        let (held, me) = (self.screens.studio.stage.held.clone(), cx.entity().downgrade());
        canvas(|_, _, _| {}, move |_, _, window, _| {
            if held.get() { window.set_window_cursor_style(CursorStyle::ResizeLeftRight); }
            let (h, m) = (held.clone(), me.clone());
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || !h.get() { return }
                // (the button came up outside every window)
                let up = e.pressed_button != Some(MouseButton::Left);
                let _ = m.update(cx, |app, cx| if up { app.studio_let_go(cx) } else { app.studio_slid(e.position.x, cx) });
                cx.stop_propagation();
            });
            let (h, m) = (held.clone(), me.clone());
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left && h.get() { let _ = m.update(cx, |app, cx| app.studio_let_go(cx)); }
            });
            window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || e.button != MouseButton::Right || !held.get() { return }
                let _ = me.update(cx, |app, cx| app.studio_undo_drag(cx));
                cx.stop_propagation();
            });
        }).absolute().size_0().into_any_element()
    }

    /// A number as a bar filled as far as it goes: dragged, or pressed twice for its own default.
    fn studio_slider(&self, cx: &mut Context<Self>, l: &Look, key: &'static str) -> Div {
        let st = &self.screens.studio.stage;
        let (d, at, accent) = (dial_of(key), st.sliders.clone(), l.c("accent"));
        let now = st.state.drag.is_some_and(|d| d.key == key);
        row(l, d.name).child(with_rect(kit::slide(l.light, st.state.part(key)).flex_1().min_w_0().id(SharedString::from(format!("studio-s-{key}"))), move || format!("studio:slider:{key}"))
            .cursor(CursorStyle::ResizeLeftRight).when(now, |s| s.border_color(accent))
            .child(canvas(move |b, _, _| { at.borrow_mut().insert(key, b); }, |_, _, _, _| {}).absolute().inset_0())
            .child(div().absolute().inset_0().px(px(8.)).flex().items_center().justify_end().font(crate::art::mono_font()).text_size(tpx(11.)).text_color(l.c("text")).child(st.state.shown(key)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |app, e: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                let st = &mut app.screens.studio.stage;
                if let Some((f, _)) = &st.keys { f.focus(w); }
                if e.click_count == 2 {
                    st.held.set(false);
                    st.state.drag = None;
                    let said = st.state.reset(key);
                    app.studio_say(said);
                    cx.notify();
                    return;
                }
                st.state.drag = Some(Drag { key, was: st.state.number(key) });
                st.held.set(true);
                app.studio_slid(e.position.x, cx);
                cx.notify();
            })))
    }

    /// A section with its head, which folds it. None of `rows` is made while it is folded.
    fn studio_section(&self, cx: &mut Context<Self>, l: &Look, name: &'static str, rows: impl FnOnce(&Self, &mut Context<Self>) -> Vec<AnyElement>) -> Div {
        let shut = self.screens.studio.stage.state.collapsed_sections.contains(name);
        let coat = l.head();
        let mut head = with_rect(div().id(SharedString::from(format!("studio-h-{name}"))), move || format!("studio:section:{name}")).relative().flex_none().h(l.h(25.)).px(px(8.)).flex().items_center().gap(px(5.)).cursor_pointer().bg(l.sect()).border_t_1().border_color(l.seam());
        head.style().refine(&coat.base);
        let head = head.children(coat.marks).child(l.ic(if shut { "chevron-right" } else { "chevron-down" }, 12., "dim")).child(one_line(trs(name)).map(crate::theme::heads).font_weight(FontWeight::BOLD).text_color(l.c("text")))
            .on_click(press(cx, Act::Fold(name)));
        let d = div().flex_none().w_full().flex().flex_col().child(head);
        if shut { d } else { d.child(div().py(px(5.)).flex().flex_col().children(rows(self, cx))) }
    }

    /// One of the colours the mask can be given.
    fn studio_swatch(&self, cx: &mut Context<Self>, l: &Look, code: &'static str) -> AnyElement {
        let on = self.screens.studio.stage.state.tint == code;
        with_rect(div().id(SharedString::from(format!("studio-t-{code}"))), move || format!("studio:tint:{code}")).flex_none().size(tpx(17.)).rounded(l.r(2.)).bg(paint(code)).border_1().border_color(l.c(if on { "accent" } else { "line" })).cursor_pointer()
            .when(on, |d| d.border_2()).hover(|s| s.border_color(l.c("accent"))).tooltip(crate::keys::tip_raw(&if code == TINTS[0] { trs(OWN_COLOUR) } else { code.to_string() }, "", l.light)).on_click(press(cx, Act::Tint(code))).into_any_element()
    }
    fn studio_finishes(&self, cx: &mut Context<Self>, l: &Look) -> Vec<AnyElement> {
        let s = &self.screens.studio.stage.state;
        let mut grid = div().px(px(10.)).pb(px(5.)).flex().flex_wrap().gap(px(4.));
        for (n, (name, code, ..)) in FINISHES.into_iter().enumerate() {
            let on = s.finish == n;
            let code = if n == CUSTOM { s.tint.as_str() } else { code };
            grid = grid.child(kit::choice(l.light, with_rect(div().id(("studio-finish", n)), move || format!("studio:finish:{n}")), on).flex_grow().flex_basis(relative(0.44)).min_w_0().h(l.h(24.)).px(px(6.)).flex().items_center().gap(px(6.)).cursor_pointer()
                .child(div().relative().flex_none().size(tpx(12.)).rounded(l.r(2.)).bg(paint(code)).border_1().border_color(l.c("line"))).child(one_line(trs(name)).relative()).on_click(press(cx, Act::Finish(n))));
        }
        let tints = TINTS.into_iter().map(|c| self.studio_swatch(cx, l, c)).collect::<Vec<_>>();
        vec![
            grid.into_any_element(),
            row(l, "Mask Tint").child(div().flex_1().min_w_0().flex().flex_wrap().gap(px(4.)).children(tints)).into_any_element(), // i18n-ok: drawn through trs
            div().flex_none().min_h(l.h(27.)).px(px(10.)).flex().items_center().gap(px(9.)).child(div().flex_none().w(tpx(86.)).flex().justify_end().child(div().size(tpx(17.)).rounded(l.r(2.)).bg(paint(&s.tint)).border_1().border_color(l.c("line"))))
                .child(l.well(with_rect(div(), || "studio:code".into())).flex_1().min_w_0().h(l.h(22.)).px(px(7.)).flex().items_center().font(crate::art::mono_font()).text_size(tpx(11.)).text_color(l.c("text")).children(self.screens.studio.stage.code.clone()).when(self.screens.studio.stage.state.finish != CUSTOM, |d| d.text_color(l.c("dim")))).into_any_element(),
        ]
    }

    fn studio_parts(&self, cx: &mut Context<Self>, l: &Look) -> Vec<AnyElement> {
        let st = &self.screens.studio.stage;
        let s = &st.state;
        if s.meta.as_ref().is_none_or(|m| m.parts.is_empty()) { return vec![note(l, "No parts listed for this board").into_any_element()] } // i18n-ok: drawn through trs
        let listed = s.listed();
        let mut sides = kit::track(l.light);
        for (side, name) in [(Side::All, "All"), (Side::Top, "Top"), (Side::Bottom, "Bottom")] { // i18n-ok: drawn through trs
            sides = sides.child(kit::segment(l.light, with_rect(div().id(name), move || format!("studio:side:{name}")), s.part_side == side).h(l.h(20.)).px(px(8.)).flex().items_center().child(trs(name)).on_click(press(cx, Act::SidePick(side))));
        }
        let mut v = vec![
            div().px(px(10.)).pb(px(5.)).flex().items_center().gap(px(6.)).child(sides)
                .child(l.well(with_rect(div(), || "studio:search".into())).flex_1().min_w_0().h(l.h(24.)).px(px(7.)).flex().items_center().text_color(l.c("text")).children(st.search.clone())).into_any_element(),
        ];
        let (n, high, light, ids) = (listed.len(), l.h(20.), l.light, Rc::new(listed));
        if n == 0 { v.push(note(l, "No parts match").into_any_element()); } // i18n-ok: drawn through trs
        else {
            let list = uniform_list("studio-parts", n, cx.processor(move |app: &mut Self, range: std::ops::Range<usize>, _, cx| {
                let l = Look::of(light);
                let s = &app.screens.studio.stage.state;
                let Some(meta) = &s.meta else { return vec![] };
                range.filter_map(|i| ids.get(i).copied()).filter_map(|i| Some((i, meta.parts.get(i)?))).map(|(i, p)| {
                    let (on, over, name) = (s.selected_part == Some(i), l.shade("panel", 0.08), p.name.clone());
                    with_rect(div().id(("studio-part", i)), move || format!("studio:part:{name}")).relative().w_full().h(high).px(px(8.)).flex().items_center().gap(px(8.)).cursor_pointer().font(crate::art::mono_font()).text_size(tpx(11.))
                        .when(on, |d| d.bg(l.row()).children(l.row_bar())).when(!on, |d| d.hover(move |s| s.bg(over)))
                        .child(one_line(p.name.clone()).flex_none().w(tpx(48.)).text_color(l.c("text"))).child(one_line(p.value.clone()).flex_1().text_color(l.c(if on { "text" } else { "dim" })))
                        .on_click(cx.listener(move |app, e: &ClickEvent, _, cx| {
                            // pressed twice: looked at
                            if e.click_count() == 2 { app.screens.studio.stage.state.selected_part = Some(i); app.studio_act(Act::FocusPart, cx) } else { app.studio_act(Act::Part(i), cx) }
                        })).into_any_element()
                }).collect::<Vec<_>>()
            })).size_full();
            // its wheel is its own, not the column's round it
            v.push(l.well(with_rect(div(), || "studio:parts".into())).mx(px(10.)).h(high * n.min(ROWS) as f32 + px(2.)).overflow_hidden().on_scroll_wheel(|_, _, cx| cx.stop_propagation()).child(list).into_any_element());
        }
        let Some(p) = s.selected() else {
            v.push(note(l, "Select a part to see it").into_any_element()); // i18n-ok: drawn through trs
            return v;
        };
        let what = [p.layer.as_str(), p.mount.as_str(), if p.dnp { "DNP" } else { "" }].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" / "); // i18n-ok: the word on the drawing
        let place = format!("{:.2}, {:.2} mm   {:.1}°", p.x, p.y, p.rot); // i18n-ok: units
        v.push(with_rect(div(), || "studio:detail".into()).mx(px(10.)).mt(px(6.)).flex().flex_col().gap(px(1.)).font(crate::art::mono_font()).text_size(tpx(11.)).text_color(l.c("dim"))
            .child(one_line(format!("{}  {}", p.name, p.value)).text_color(l.c("text"))).children([p.footprint.clone(), what, place].into_iter().filter(|t| !t.is_empty()).map(one_line)).into_any_element());
        v.push(kit::plain(l.light, with_rect(div().id("studio-focus"), || "studio:focus".into())).mx(px(10.)).mt(px(6.)).h(l.h(26.)).flex().items_center().justify_center().gap(px(6.)).cursor_pointer()
            .child(l.ic("camera", 13., "text")).child(div().relative().child(trs(FOCUS))).on_click(press(cx, Act::FocusPart)).into_any_element());
        v
    }

    /// Something that is on or not, with its name.
    fn studio_check(&self, cx: &mut Context<Self>, l: &Look, key: &'static str, name: &str) -> AnyElement {
        with_rect(div().id(SharedString::from(format!("studio-c-{key}"))), move || format!("studio:check:{key}")).flex_none().h(l.h(26.)).px(px(10.)).flex().items_center().gap(px(8.)).cursor_pointer().text_color(l.c("text"))
            .child(kit::tick(l.light, self.screens.studio.stage.state.flag(key))).child(one_line(trs(name))).on_click(press(cx, Act::Flag(key))).into_any_element()
    }
    fn studio_cuts(&self, cx: &mut Context<Self>, l: &Look) -> Vec<AnyElement> {
        let mut v = Vec::new();
        for (key, name, lo, hi) in CUTS {
            v.push(self.studio_check(cx, l, key, name));
            if self.screens.studio.stage.state.flag(key) { v.extend([lo, hi].map(|k| self.studio_slider(cx, l, k).into_any_element())); }
        }
        v
    }
    fn studio_export(&self, cx: &mut Context<Self>, l: &Look) -> Vec<AnyElement> {
        let now = self.screens.studio.stage.state.resolution;
        let mut sizes = kit::track(l.light).mx(px(10.)).mb(px(3.));
        for (n, size) in RESOLUTIONS.into_iter().enumerate() {
            sizes = sizes.child(kit::segment(l.light, with_rect(div().id(("studio-size", n)), move || format!("studio:size:{n}")), now == n).flex_1().min_w_0().h(l.h(22.)).flex().items_center().justify_center().text_size(tpx(11.)).child(one_line(size)).on_click(press(cx, Act::Choose("resolution", n))));
        }
        vec![
            sizes.into_any_element(),
            self.studio_check(cx, l, "transparent", "Transparent Background"), // i18n-ok: drawn through trs
            kit::call(l.light, with_rect(div().id("studio-export"), || "studio:export".into())).mx(px(10.)).mt(px(3.)).h(l.h(28.)).flex().items_center().justify_center().gap(px(6.)).cursor_pointer()
                .child(l.ic("download", 13., "on-accent")).child(div().relative().child(trs(EXPORT))).on_click(press(cx, Act::Save)).into_any_element(),
        ]
    }

    /// The panel; its place and size are the caller's.
    pub(super) fn studio_inspector(&self, cx: &mut Context<Self>, l: &Look) -> Div {
        let tab = self.screens.studio.stage.state.inspector_tab.min(2);
        let mut tabs = kit::track(l.light).mx(px(8.)).my(px(6.));
        for (n, (name, _)) in TABS.into_iter().enumerate() {
            tabs = tabs.child(kit::segment(l.light, with_rect(div().id(("studio-tab", n)), move || format!("studio:tab:{n}")), tab == n).flex_1().min_w_0().h(l.h(22.)).flex().items_center().justify_center().child(one_line(trs(name))).on_click(press(cx, Act::Tab(n))));
        }
        let head = div().flex_none().h(l.h(28.)).pl(px(10.)).pr(px(4.)).flex().items_center().gap(px(8.)).bg(l.strip()).border_b_1().border_color(l.c("rule"))
            .child(one_line(trs("Inspector").to_uppercase()).flex_none().map(crate::theme::heads).font_weight(FontWeight::BOLD).text_color(l.c("text"))).child(one_line(trs(TABS[tab].1)).flex_1().text_size(tpx(11.)).text_color(l.c("faint")))
            .child(kit::quiet(l.light, with_rect(div().id("studio-shut"), || "studio:shut".into())).flex_none().size(l.h(22.)).flex().items_center().justify_center().cursor_pointer().child(l.ic("x", 13., "dim")).on_click(press(cx, Act::Inspector)));
        let mut body = div().id(("studio-inspector-body", tab)).flex_1().min_h_0().overflow_y_scroll().pb(px(10.)).flex().flex_col();
        let sliders = |app: &Self, cx: &mut Context<Self>, keys: &[&'static str]| keys.iter().map(|k| app.studio_slider(cx, l, k).into_any_element()).collect::<Vec<_>>();
        match tab {
            0 => for (name, keys) in LIGHT { body = body.child(self.studio_section(cx, l, name, |app, cx| sliders(app, cx, keys))); },
            1 => for (n, (name, keys)) in SURFACE.into_iter().enumerate() {
                body = body.child(self.studio_section(cx, l, name, |app, cx| { let mut v = if n == 0 { app.studio_finishes(cx, l) } else { vec![] }; v.extend(sliders(app, cx, keys)); v }));
            },
            _ => {
                body = body.child(self.studio_section(cx, l, "Components", |app, cx| app.studio_parts(cx, l))) // i18n-ok: drawn through trs
                    .child(self.studio_section(cx, l, "Cross-Section", |app, cx| app.studio_cuts(cx, l))) // i18n-ok: drawn through trs
                    .child(self.studio_section(cx, l, "Export PNG", |app, cx| app.studio_export(cx, l))); // i18n-ok: drawn through trs
            }
        }
        with_rect(div(), || "studio:inspector".into()).occlude().flex().flex_col().overflow_hidden().bg(l.floor()).border_color(l.c("rule")).child(head).child(tabs).child(body)
    }
}
const SEARCH: &str = "Filter parts"; // i18n-ok: drawn through trs
const FOCUS: &str = "Focus Camera"; // i18n-ok: drawn through trs
const EXPORT: &str = "Super-sampled Export"; // i18n-ok: drawn through trs
const OWN_COLOUR: &str = "The board's own colour"; // i18n-ok: drawn through trs
