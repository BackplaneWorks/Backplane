//! Files images and rasterized PDF pages. Fit follows the space left by the
//! wrapping toolbar and the metadata. Manual zoom is independent of that space.
use super::{image_meta_line, viewer};
use crate::{Backplane, i18n::trs, screens::images::{self, Geom, Images, Slot, Zoom}, theme};
use gpui::{prelude::*, *};
use std::{cell::{Cell, OnceCell}, rc::Rc};

#[derive(Default)]
pub(super) struct View {
    owner: String,
    project: String,
    url: String,
    zoom: Zoom,
    drag: Option<Point<Pixels>>,
    frame: Rc<Cell<Option<Frame>>>,
    focus: OnceCell<FocusHandle>,
}

#[derive(Clone, Copy)]
struct Frame {
    bounds: Bounds<Pixels>,
    geom: Geom,
}

impl Frame {
    fn new(bounds: Bounds<Pixels>, (w, h): (u32, u32), scale: f32) -> Option<Self> {
        let area = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if area.0 < 1. || area.1 < 1. { return None }
        Some(Self { bounds, geom: Geom { pic: (w as f32, h as f32), area, actual: 1. / scale.max(0.1) } })
    }

    fn picture(self, zoom: Zoom) -> Bounds<Pixels> {
        let (x, y, w, h) = zoom.rect(&self.geom);
        Bounds::new(self.bounds.origin + point(px(x), px(y)), size(px(w), px(h)))
    }

    /// Record the frame for input. Only the readout and hand cursor depend on
    /// the measurement at render time. The image uses the new bounds at once.
    fn measure(last: &Cell<Option<Frame>>, bounds: Bounds<Pixels>, clip: Bounds<Pixels>, dims: (u32, u32), scale: f32, zoom: Zoom) -> (Option<Bounds<Pixels>>, bool) {
        let next = Self::new(bounds.intersect(&clip), dims, scale);
        let tools = |f: Frame| (zoom.percent(&f.geom), zoom.pannable(&f.geom));
        let changed = last.replace(next).map(tools) != next.map(tools);
        (next.map(|f| f.picture(zoom)), changed)
    }

    fn magnify(self, zoom: Zoom, factor: f32, pointer: Option<Point<Pixels>>) -> Zoom {
        let g = &self.geom;
        let from = zoom.scale(g);
        if !factor.is_finite() || factor <= 0. || factor == 1. { return zoom }
        // Unlike the lightbox, Files lets minus shrink below Fit. A larger
        // popout must never make minus enlarge a manually reduced drawing.
        let k = (from * factor).clamp((g.fit() * 0.25).min(from), 6.);
        if k == from { return zoom }
        let at = pointer.map_or(Point::default(), |p| p - self.bounds.center());
        let (x, y) = zoom.off;
        let r = k / from - 1.;
        let off = (x + (x - f32::from(at.x)) * r, y + (y - f32::from(at.y)) * r);
        Zoom { k, off }.clamped(g)
    }
}

#[derive(Clone, Copy)]
enum Gesture {
    Fit, Zoom(f32, Option<Point<Pixels>>), Pan(Point<Pixels>),
    Down(Point<Pixels>), Drag(Point<Pixels>), Release,
}

fn wheel(e: &ScrollWheelEvent) -> Gesture {
    let d = e.delta.pixel_delta(px(16.));
    // Discrete wheel ticks zoom. A touchpad scroll or Alt+wheel pans.
    if e.modifiers.secondary() || e.modifiers.control ||
        (!e.modifiers.alt && !e.modifiers.shift && d.x == px(0.) && matches!(e.delta, ScrollDelta::Lines(_))) {
        Gesture::Zoom(((f32::from(d.y) * 0.006).exp()).clamp(0.5, 2.), Some(e.position))
    } else if e.modifiers.shift && d.x == px(0.) {
        Gesture::Pan(point(d.y, px(0.)))
    } else {
        Gesture::Pan(d)
    }
}

impl View {
    pub(super) fn show(&mut self, thread: &serde_json::Value, url: &str) {
        // Use the document URL, never a page's temporary PNG or its cache key.
        // Back to Files keeps the zoom unless the owner changes in the meantime.
        if self.url.is_empty() && url.is_empty() { return }
        let owner = thread["id"].as_str().unwrap_or("");
        let project = thread["project"]["id"].as_str().unwrap_or("");
        if self.owner != owner || self.project != project || (!url.is_empty() && self.url != url) {
            let focus = std::mem::take(&mut self.focus);
            *self = Self { owner: owner.into(), project: project.into(), url: url.into(), focus, ..Self::default() };
        } else if url.is_empty() {
            self.drag = None;
        }
    }

    fn apply(&mut self, gesture: Gesture) -> bool {
        // At a pan limit keep tracking the pointer without redrawing the same pixels.
        let before = (self.zoom, self.drag.is_some());
        match (gesture, self.frame.get()) {
            (Gesture::Fit, _) => { self.zoom = Zoom::default(); self.drag = None; }
            (Gesture::Release, _) => self.drag = None,
            (_, None) => return false,
            (Gesture::Zoom(factor, at), Some(f)) => self.zoom = f.magnify(self.zoom.clamped(&f.geom), factor, at),
            (Gesture::Down(p), Some(f)) => self.drag = (self.zoom.pannable(&f.geom) && f.picture(self.zoom).contains(&p)).then_some(p),
            (Gesture::Drag(p), Some(f)) => {
                let Some(from) = self.drag else { return false };
                self.drag = Some(p);
                self.pan(f, p - from);
            }
            (Gesture::Pan(d), Some(f)) => self.pan(f, d),
        }
        before != (self.zoom, self.drag.is_some())
    }

    fn pan(&mut self, frame: Frame, d: Point<Pixels>) {
        self.zoom = self.zoom.clamped(&frame.geom).pan((d.x.into(), d.y.into()), &frame.geom);
    }

    pub(super) fn tools(&self, cx: &Context<Backplane>, light: bool, ready: bool) -> Div {
        let c = |n: &str| theme::color(light, n);
        let focus = self.focus.get().cloned();
        let button = |id: &'static str, label: String, gesture, active: bool| {
            // The reader can choose Fit while the next sheet is drawing.
            let enabled = ready || matches!(gesture, Gesture::Fit);
            let focus = focus.clone();
            viewer::tall(div().id(id)).px_2().border_1()
                .when(active, |d| d.bg(viewer::active_tint_bg(light)).border_color(viewer::active_tint_border(light)).text_color(c("accent")).font_weight(FontWeight::MEDIUM))
                .when(!active, |d| d.border_color(gpui::transparent_black()).text_color(c("dim")))
                .text_size(crate::scale::tpx(11.5)).child(label)
                .when(!enabled, |d| d.opacity(0.35))
                .when(enabled, |d| d.cursor_pointer().hover(|s| if active { s.opacity(0.9) } else { s.bg(c("raise")).text_color(c("text")) }).on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(f) = &focus { window.focus(f); }
                    act(this, gesture, cx);
                })))
        };
        let pct = self.frame.get().filter(|_| ready).map(|f| format!("{}%", self.zoom.percent(&f.geom)));
        div().flex_none().flex().items_center().gap(px(2.)).whitespace_nowrap()
            .child(button("img-zoom-out", "−".into(), Gesture::Zoom(1. / images::STEP, None), false)) // i18n-ok: math minus symbol
            .child(div().w(crate::scale::tpx(36.)).flex().justify_center().text_size(crate::scale::tpx(11.)).text_color(c("dim")).children(pct))
            .child(button("img-zoom-in", "+".into(), Gesture::Zoom(images::STEP, None), false))
            .child(button("img-zoom-fit", trs("Fit"), Gesture::Fit, self.zoom.fitted()))
    }

    pub(super) fn body(&self, cx: &Context<Backplane>, light: bool, images: &Images, key: &str, slot: Slot) -> AnyElement {
        let img = match slot {
            Slot::Ready(img) => img,
            Slot::Loading => return column().p_3().text_color(theme::color(light, "dim")).child(trs("Loading…")).into_any_element(),
            Slot::Failed => return column().p_3().text_color(theme::color(light, "bad")).child(trs("Could not load the file")).into_any_element(),
        };
        let dims = images::dims(&img.bytes);
        let meta = image_meta_line(dims, img.bytes.len() as u64);
        let decoded = images.decoded(key);
        let dims = dims.or_else(|| decoded.as_ref().map(|img| {
            let s = img.size(0);
            (s.width.into(), s.height.into())
        }));
        let (dims, fit) = raster(dims);
        let mut image = gpui::img(decoded.map_or(ImageSource::Image(img), ImageSource::Render))
            .id(SharedString::from(format!("fimg-{key}"))).size_full().object_fit(fit).into_any_element();
        let zoom = self.zoom;
        let frame = self.frame.clone();
        let pannable = frame.get().is_some_and(|f| zoom.pannable(&f.geom));
        let picture = canvas(move |bounds, window, cx| {
            let (rect, changed) = Frame::measure(&frame, bounds, window.content_mask().bounds, dims, window.scale_factor(), zoom);
            if changed { window.request_animation_frame(); }
            let rect = rect?;
            image.prepaint_as_root(rect.origin, rect.size.map(AvailableSpace::Definite), window, cx);
            Some(image)
        }, |_, image, window, cx| { if let Some(mut image) = image { image.paint(window, cx); } }).size_full();

        let focus = self.focus.get_or_init(|| cx.focus_handle()).clone();
        let f_left = focus.clone();
        let f_mid = focus.clone();
        let area = viewport()
            .when(pannable, |d| d.cursor(if self.drag.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                window.focus(&f_left);
                act(this, if e.click_count == 2 { Gesture::Fit } else { Gesture::Down(e.position) }, cx);
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                window.focus(&f_mid);
                act(this, Gesture::Down(e.position), cx);
            }))
            .on_mouse_up(MouseButton::Middle, cx.listener(|this, _, _, cx| act(this, Gesture::Release, cx)))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(|this, _, _, cx| act(this, Gesture::Release, cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                act(this, if matches!(e.pressed_button, Some(MouseButton::Left | MouseButton::Middle)) { Gesture::Drag(e.position) } else { Gesture::Release }, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| act(this, Gesture::Release, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| act(this, Gesture::Release, cx)))
            .on_scroll_wheel(cx.listener(|this, e, _, cx| { cx.stop_propagation(); act(this, wheel(e), cx); }))
            .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| {
                cx.stop_propagation();
                act(this, Gesture::Zoom(crate::viewers::solid::pinch_zoom(e.delta), Some(e.position)), cx);
            }))
            .child(picture);
        column()
            .track_focus(&focus)
            /* i18n-ok: key context */ .key_context("FileImagePreview")
            .on_action(cx.listener(|this, _: &images::ZoomIn, _, cx| act(this, Gesture::Zoom(images::STEP, None), cx)))
            .on_action(cx.listener(|this, _: &images::ZoomOut, _, cx| act(this, Gesture::Zoom(1. / images::STEP, None), cx)))
            .on_action(cx.listener(|this, _: &images::ZoomFit, _, cx| act(this, Gesture::Fit, cx)))
            .child(div().flex_none().px_3().pt_3().text_size(crate::scale::tpx(11.)).text_color(theme::color(light, "dim")).child(meta))
            .child(area).into_any_element()
    }
}

// Zoom already preserves the aspect ratio. Containing the image again inside
// a pixel-rounded box can pull a long edge away from the pan limit.
fn raster(dims: Option<(u32, u32)>) -> ((u32, u32), ObjectFit) {
    match dims {
        Some(dims) => (dims, ObjectFit::Fill),
        None => ((480, 360), ObjectFit::Contain),
    }
}

fn column() -> Stateful<Div> {
    viewer::main_body(div().id("fm-preview")).flex_1().min_h_0().flex().flex_col().overflow_hidden()
}

fn viewport() -> Stateful<Div> {
    div().id("fm-picture").flex_1().min_h_0().overflow_hidden()
}

fn act(this: &mut Backplane, gesture: Gesture, cx: &mut Context<Backplane>) {
    if this.screens.files.preview.apply(gesture) && !this.screens.parts.notify(Backplane::viewer_part, cx) {
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test] fn fit_uses_the_space_below_wrapped_tools_and_metadata() {
        fn node(tag: &str, mut el: impl Styled, children: Vec<TestLayoutNode>) -> TestLayoutNode {
            let mut style = Style::default();
            style.refine(el.style());
            TestLayoutNode::Container { tag: Some(tag.into()), style, children }
        }
        // The narrow Files panes, then a short popout with larger controls.
        for (w, h, font, dpi) in [(380., 862., 1., 1.), (386., 460., 1., 1.5), (940., 352., 1.6, 2.)] {
            let tool = |width| node("tool", div().flex_none().w(px(width * font)).h(px(24. * font)), vec![]);
            let bar = node("bar", viewer::bar_wrap(false), vec![tool(180.), tool(134.), tool(166.)]);
            let meta = node("meta", div().flex_none().h(px(28. * font)), vec![]);
            let canvas = node("canvas", div().size_full(), vec![]);
            let port = node("port", viewport(), vec![canvas]);
            let body = node("body", column(), vec![meta, port]);
            let root = node("root", div().w(px(w)).h(px(h)).flex().flex_col(), vec![bar, body]);
            let (_, layout) = compute_test_layout(root, size(px(w).into(), px(h).into()), px(16.));
            let bounds = layout["canvas"].bounds;
            assert_eq!(bounds, layout["port"].bounds);
            if w < 400. { assert!(layout["bar"].bounds.size.height >= px(48.)); }
            assert_eq!(bounds.top(), layout["meta"].bounds.bottom());
            assert_eq!(bounds.bottom(), px(h));
            assert_eq!(bounds.size.width, px(w));
            for (iw, ih) in [(1260, 648), (1287, 910), (910, 1287)] {
                let frame = Frame::new(bounds, (iw, ih), dpi).unwrap();
                let rect = frame.picture(Zoom::default());
                assert!(rect.left() >= bounds.left() && rect.top() >= bounds.top());
                assert!(rect.right() <= bounds.right() && rect.bottom() <= bounds.bottom());
                let margins = 2. * images::FIT_MARGIN;
                let k = ((w - margins) / iw as f32).min((f32::from(bounds.size.height) - margins) / ih as f32);
                assert!((rect.size.width - px(iw as f32 * k)).abs() < px(0.01));
                assert!((rect.size.height - px(ih as f32 * k)).abs() < px(0.01));
                assert_eq!(Zoom::default().percent(&frame.geom), (k * dpi * 100.).round() as u32);
            }
        }
    }

    #[test] fn first_paint_uses_the_visible_intersection_and_settles() {
        let frame = Cell::default();
        let bounds = Bounds::new(point(px(50.), px(92.)), size(px(800.), px(600.)));
        let clip = Bounds::new(point(px(120.), px(0.)), size(px(350.), px(300.)));
        let measure = |mask| Frame::measure(&frame, bounds, mask, (910, 1287), 2., Zoom::default());
        let (rect, changed) = measure(clip);
        let rect = rect.unwrap();
        assert!(changed && rect.top() > bounds.top() && rect.bottom() < clip.bottom());
        assert_eq!(rect.center(), bounds.intersect(&clip).center());
        assert_eq!(measure(clip), (Some(rect), false));
        assert_eq!(measure(Bounds::default()), (None, true));
        assert_eq!(measure(Bounds::default()), (None, false));
        assert!(measure(bounds).0.unwrap().size.height > rect.size.height);
    }

    #[test] fn wheel_zoom_anchors_the_pointer_and_respects_both_limits() {
        let bounds = Bounds::new(point(px(300.), px(80.)), size(px(352.), px(192.)));
        let frame = Frame::new(bounds, (2000, 1000), 2.).unwrap();
        let mut view = View::default();
        view.frame.set(Some(frame));
        view.apply(Gesture::Zoom(2., None));
        let position = bounds.center() + point(px(48.), px(16.));
        let mut e = ScrollWheelEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(200.))), ..Default::default() };
        e.modifiers.control = true;
        let under_pointer = |z: Zoom| (position - frame.picture(z).origin) / z.k;
        let before = under_pointer(view.zoom);
        assert!(view.apply(wheel(&e)));
        let delta = under_pointer(view.zoom) - before;
        assert!(delta.x.abs() < px(0.001) && delta.y.abs() < px(0.001));
        assert!(!view.apply(Gesture::Zoom(f32::NAN, None)));
        view.apply(Gesture::Zoom(100., None));
        assert_eq!(view.zoom.k, 6.);
        view.apply(Gesture::Zoom(0.001, None));
        assert_eq!(view.zoom.k, frame.geom.fit() * 0.25);
    }

    #[test] fn drag_and_wheel_reach_both_edges_then_fit_recentres() {
        let bounds = Bounds::new(point(px(120.), px(92.)), size(px(352.), px(192.)));
        let frame = Frame::new(bounds, (2000, 1000), 1.).unwrap();
        let mut view = View::default();
        view.frame.set(Some(frame));
        let p = bounds.center();
        assert!(!view.apply(Gesture::Down(p)));
        assert!(view.apply(Gesture::Zoom(1.25, None))); // from 16%, below the old 25% floor
        assert!((view.zoom.k - 0.2).abs() < 1e-5);
        assert!(view.apply(Gesture::Down(p)));
        assert!(view.apply(Gesture::Drag(p - point(px(80.), px(32.)))));
        assert_eq!(frame.picture(view.zoom).bottom_right(), bounds.bottom_right());
        assert!(view.apply(Gesture::Release));
        assert!(!view.apply(Gesture::Drag(p)));
        let mut e = ScrollWheelEvent { delta: ScrollDelta::Lines(point(0., 4.)), ..Default::default() };
        e.modifiers.shift = true;
        assert!(view.apply(wheel(&e)));
        assert_eq!(frame.picture(view.zoom).left(), bounds.left());
        e.modifiers.shift = false;
        assert!(matches!(wheel(&e), Gesture::Zoom(f, Some(_)) if f > 1.));
        e.modifiers.alt = true;
        assert!(view.apply(wheel(&e)));
        assert_eq!(frame.picture(view.zoom).origin, bounds.origin);
        assert!(view.apply(Gesture::Fit));
        assert_eq!(view.zoom, Zoom::default());
        assert_eq!(frame.picture(view.zoom).center(), p);
        // Returning to the fitted size manually must not re-enable auto-fit.
        view.apply(Gesture::Zoom(1.25, None));
        view.apply(Gesture::Zoom(0.8, None));
        assert!(!view.zoom.fitted() && (view.zoom.k - frame.geom.fit()).abs() < 1e-5);
        view.frame.set(None);
        assert!(view.apply(Gesture::Fit));
        assert!(view.zoom.fitted());
    }

    #[test] fn manual_zoom_survives_another_sheet_or_window_but_not_another_file() {
        let mut view = View::default();
        let thread = serde_json::json!({"id":"hub|t"});
        view.show(&thread, "/img?path=a.pdf");
        assert!(!view.apply(Gesture::Zoom(1.25, None)));
        let area = |w, h| Bounds::new(Point::default(), size(px(w), px(h)));
        view.frame.set(Frame::new(area(352., 240.), (2000, 1000), 1.));
        view.apply(Gesture::Zoom(0.8, None));
        let manual = view.zoom;
        view.show(&thread, "/img?path=a.pdf");
        view.frame.set(Frame::new(area(1200., 960.), (800, 900), 2.));
        assert_eq!(view.zoom, manual);
        view.apply(Gesture::Zoom(0.8, None));
        assert!(view.zoom.k <= manual.k && !view.zoom.fitted());
        view.apply(Gesture::Zoom(1.25, None));
        assert!((view.zoom.k - manual.k * 1.25).abs() < 1e-5);
        view.show(&thread, "/img?path=b.png");
        assert!(view.zoom.fitted() && view.frame.get().is_none());
    }

    #[test] fn same_path_on_another_owner_starts_fitted() {
        let mut view = View::default();
        let bounds = Bounds::new(Point::default(), size(px(352.), px(192.)));
        for (id, project) in [("a|t", "p"), ("a|other", "p"), ("b|other", "p"), ("b|other", "q")] {
            let thread = serde_json::json!({"id":id, "project":{"id":project}});
            view.show(&thread, "/img?path=plan.pdf");
            assert!(view.zoom.fitted() && view.drag.is_none() && view.frame.get().is_none());
            view.frame.set(Frame::new(bounds, (2000, 1000), 1.));
            assert!(view.apply(Gesture::Zoom(2., None)));
            assert!(view.apply(Gesture::Down(bounds.center())));
            view.show(&thread, "/img?path=plan.pdf");
            assert!(!view.zoom.fitted() && view.drag.is_some());
            view.show(&thread, "");
            assert!(!view.zoom.fitted() && view.drag.is_none());
        }
        view.show(&serde_json::json!({"id":"other|t"}), "");
        assert!(view.zoom.fitted() && view.frame.get().is_none());
    }

    #[test] fn display_scale_changes_the_readout_once_and_idle_inputs_do_not_redraw() {
        let mut view = View::default();
        let bounds = Bounds::new(Point::default(), size(px(352.), px(192.)));
        let measure = |v: &View, dpi| Frame::measure(&v.frame, bounds, bounds, (2000, 1000), dpi, v.zoom);
        let (fit, changed) = measure(&view, 1.);
        assert!(changed);
        assert_eq!(fit.unwrap().size, size(px(320.), px(160.)));
        assert_eq!(measure(&view, 2.), (fit, true));
        assert_eq!(view.zoom.percent(&view.frame.get().unwrap().geom), 32);
        assert_eq!(measure(&view, 2.), (fit, false));
        assert!(!view.apply(Gesture::Fit));
        assert!(!view.apply(Gesture::Pan(point(px(0.), px(16.)))));
        assert!(!view.apply(Gesture::Release));
        assert!(view.apply(Gesture::Zoom(2., None)));
        let p = bounds.center();
        assert!(view.apply(Gesture::Down(p)));
        assert!(view.apply(Gesture::Drag(p + point(px(200.), px(0.)))));
        assert!(!view.apply(Gesture::Drag(p + point(px(210.), px(0.)))));
        assert!(view.apply(Gesture::Drag(p + point(px(209.), px(0.)))));
        assert_eq!(view.zoom.off.0, 143.);
        assert!(!measure(&view, 2.).1);
    }
}
