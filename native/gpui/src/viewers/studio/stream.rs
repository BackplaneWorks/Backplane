//! Composite local renderer frames directly in GPUI on Windows and macOS.
//! This keeps input, clipping and layout in the same window as the editor. The controls round the picture are panel.rs and inspector.rs, what
//! they are set to is state.rs.
use super::*;
use crate::{
    mouse::{Action, Scroll},
    mousecfg,
};

pub(super) const SAVE: u8 = 1;
pub(super) const COPY: u8 = 2;

#[derive(Default)]
pub(super) struct Stream {
    pub image: Option<Arc<RenderImage>>,
    pub(super) bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(super) drag: Option<(Action, Point<Pixels>)>,
    pub png: Option<PathBuf>,
    pub export: Arc<std::sync::atomic::AtomicU8>,
}

impl ChildPane {
    /// Ask for a PNG: Some(true) when it is being made, Some(false) when there is nowhere to put it, None while another is.
    pub(super) fn stream_png(&mut self, action: u8) -> Option<bool> {
        let Some(name) = self.stream.png.as_deref().and_then(Path::to_str).filter(|v| !v.contains(['\n', '\r'])) else { return Some(false) };
        self.stream.export.compare_exchange(0, action, Ordering::Relaxed, Ordering::Relaxed).ok()?;
        Some(self.commands.send(format!("png {name}\n")).is_ok()) // i18n-ok: renderer protocol
    }
    fn movement(&self, op: Scroll, at: Point<Pixels>) {
        let Some(b) = *self.stream.bounds.lock().unwrap() else {
            return;
        };
        let h = f32::from(b.size.height).max(1.);
        let cmd = match op {
            Scroll::Pan { dx, dy } => format!("pan {} {}\n", dx / h, dy / h), // i18n-ok: renderer protocol
            Scroll::Zoom { lines, y, ctrl } => {
                let x = (f32::from(at.x - b.origin.x) - f32::from(b.size.width) * 0.5) / h;
                let v = f32::from(at.y - b.origin.y) / h - 0.5;
                let z = super::super::solid::wheel_zoom(lines.then_some(y), y, ctrl);
                format!("zoom {z} {x} {v}\n") // i18n-ok: renderer protocol
            }
            Scroll::None => return,
        };
        let _ = self.commands.send(cmd);
    }

    /// The picture, and what the mouse does on it. `picking`: the next press says where to focus and moves nothing.
    pub(super) fn surface(&self, picking: bool, cx: &mut Context<Backplane>) -> Div {
        let bounds = self.stream.bounds.clone();
        let commands = self.commands.clone();
        let mut pane = div()
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .when(picking, |d| d.cursor(CursorStyle::Crosshair))
            .child(
                canvas(
                    move |b, w, _| {
                        let mut prior = bounds.lock().unwrap();
                        if prior.as_ref().map(|p| p.size) != Some(b.size) {
                            let width = f32::from(b.size.width);
                            let height = f32::from(b.size.height);
                            if width > 1. && height > 1. {
                                let scale = w.scale_factor().min(2560. / width).min(1600. / height);
                                let _ = commands.send(format!(
                                    "size {:.0} {:.0}\n", // i18n-ok: renderer protocol
                                    width * scale,
                                    height * scale
                                ));
                            }
                        }
                        *prior = Some(b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when_some(self.stream.image.clone(), |d, i| {
                d.child(img(i).absolute().size_full().object_fit(ObjectFit::Contain))
            })
            .on_pinch(cx.listener(|app, e: &PinchEvent, _, cx| {
                let Some(p) = app.screens.studio.child.as_ref() else {
                    return;
                };
                let z = mousecfg::solid()
                    .pinch_factor(super::super::solid::pinch_zoom(e.delta), mousecfg::invert());
                let _ = p.commands.send(format!("zoom {z} 0 0\n")); // i18n-ok: renderer protocol
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, cx| {
                let Some(p) = app.screens.studio.child.as_mut() else {
                    return;
                };
                let Some((action, old)) = p.stream.drag.as_mut() else {
                    return;
                };
                let dx = f32::from(e.position.x - old.x);
                let dy = f32::from(e.position.y - old.y);
                *old = e.position;
                let action = *action;
                match action {
                    Action::Roll => {
                        let _ = p.commands.send(format!("roll {dx}\n")); // i18n-ok: renderer protocol
                    }
                    Action::Rotate => {
                        let _ = p.commands.send(format!("orbit {dx} {dy}\n")); // i18n-ok: renderer protocol
                    }
                    Action::Pan => p.movement(Scroll::Pan { dx, dy }, e.position),
                    Action::Zoom => {
                        let _ = p.commands.send(format!(
                            "zoom {} 0 0\n", // i18n-ok: renderer protocol
                            mousecfg::drag_zoom_factor(dy, mousecfg::invert())
                        ));
                    }
                    _ => {}
                }
                if matches!(action, Action::Rotate | Action::Pan) && app.screens.studio.stage.state.steered() { cx.notify() }
            }))
            .on_scroll_wheel(cx.listener(|app, e: &ScrollWheelEvent, _, cx| {
                let Some(p) = app.screens.studio.child.as_ref() else {
                    return;
                };
                let (lines, x, y) = mousecfg::delta(&e.delta);
                let op = mousecfg::solid().scroll(mousecfg::mods(&e.modifiers), lines, x, y, mousecfg::invert());
                let pans = matches!(op, Scroll::Pan { .. });
                p.movement(op, e.position);
                if pans && app.screens.studio.stage.state.steered() { cx.notify() }
                cx.stop_propagation();
            }));
        for button in mousecfg::BUTTONS {
            let end = |app: &mut Backplane,
                       _: &MouseUpEvent,
                       _: &mut Window,
                       _: &mut Context<Backplane>| {
                if let Some(p) = app.screens.studio.child.as_mut() {
                    p.stream.drag = None
                }
            };
            pane = pane
                .on_mouse_down(
                    button,
                    cx.listener(|app, e: &MouseDownEvent, _, cx| {
                        if app.studio_picked(e, cx) { return }
                        if let Some(p) = app.screens.studio.child.as_mut()
                            && let Some(b) = mousecfg::button(e.button)
                        {
                            p.stream.drag = Some((
                                mousecfg::solid().drag(b, mousecfg::mods(&e.modifiers)),
                                e.position,
                            ));
                        }
                    }),
                )
                .on_mouse_up(button, cx.listener(end))
                .on_mouse_up_out(button, cx.listener(end));
        }
        pane
    }
}

impl Backplane {
    /// A press on the picture while a focus is picked: where it was, as parts of the picture. False: it is an ordinary press.
    fn studio_picked(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let st = &mut self.screens.studio;
        if e.button != MouseButton::Left || !st.stage.state.click_focus { return false }
        let Some(b) = st.child.as_ref().and_then(|p| *p.stream.bounds.lock().unwrap()) else { return false };
        let said = st.stage.state.focus_at((e.position.x - b.origin.x) / b.size.width, (e.position.y - b.origin.y) / b.size.height);
        self.studio_say(said);
        cx.notify();
        true
    }
}
