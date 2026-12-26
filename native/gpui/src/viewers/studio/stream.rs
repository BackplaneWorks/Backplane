//! Composite local renderer frames directly in GPUI on Windows and macOS.
//! This keeps input, clipping and layout in the same window as the editor.
use super::*;
use crate::{
    mouse::{Action, Scroll},
    mousecfg,
};
use std::io::Read;

pub(super) const SAVE: u8 = 1;
pub(super) const COPY: u8 = 2;

#[derive(Default)]
pub(super) struct Stream {
    pub image: Option<Arc<RenderImage>>,
    pub(super) bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(super) drag: Option<(Action, Point<Pixels>)>,
    pub png: Option<PathBuf>,
    pub export: Arc<std::sync::atomic::AtomicU8>,
    pub dof: bool,
    pub mat: bool,
    pub light: bool,
    pub realtime: bool,
    pub exposure: i32,
    pub aperture: i32,
}

pub(super) fn read_frame(header: &str, reader: &mut impl Read) -> Option<Vec<u8>> {
    let len = header.split_whitespace().nth(1)?.parse::<usize>().ok()?;
    if !(1..=16 * 1024 * 1024).contains(&len) {
        return None;
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

impl ChildPane {
    pub(super) fn stream_action(&mut self, action: &str) {
        let cmd = match action {
            "export" | "copy" => {
                let Some(name) = self
                    .stream
                    .png
                    .as_deref()
                    .and_then(Path::to_str)
                    .filter(|v| !v.contains(['\n', '\r']))
                else {
                    return;
                };
                let action = if action == "copy" { COPY } else { SAVE };
                if self
                    .stream
                    .export
                    .compare_exchange(0, action, Ordering::Relaxed, Ordering::Relaxed)
                    .is_err()
                {
                    return;
                }
                format!("png {name}") // i18n-ok: renderer protocol
            }
            "ortho" => format!("set ortho {}", u8::from(!self.ortho)), // i18n-ok: renderer protocol
            "inspector" => {
                self.inspector = !self.inspector;
                return;
            }
            "light" | "dark" => {
                self.stream.light = action == "light";
                format!("background {}", u8::from(self.stream.light)) // i18n-ok: renderer protocol
            }
            "realtime" | "trace" => {
                self.stream.realtime = action == "realtime";
                format!("set realtime {}", u8::from(self.stream.realtime)) // i18n-ok: renderer protocol
            }
            "mat" => {
                self.stream.mat = !self.stream.mat;
                format!("set mat {}", u8::from(self.stream.mat)) // i18n-ok: renderer protocol
            }
            "ev-" | "ev+" => {
                self.stream.exposure =
                    (self.stream.exposure + if action == "ev+" { 1 } else { -1 }).clamp(-40, 40);
                format!("exposure {:.1}", self.stream.exposure as f32 / 10.) // i18n-ok: renderer protocol
            }
            "f-" | "f+" => {
                self.stream.aperture =
                    (self.stream.aperture + if action == "f+" { 1 } else { -1 }).clamp(14, 320);
                format!("aperture {:.1}", self.stream.aperture as f32 / 10.) // i18n-ok: renderer protocol
            }
            "dof" => {
                self.stream.dof = !self.stream.dof;
                format!("set dof {}", u8::from(self.stream.dof)) // i18n-ok: renderer protocol
            }
            "fit" => "fit".into(),
            shot if SHOTS.contains(&shot) => format!("shot {shot}"), // i18n-ok: renderer protocol
            _ => return,
        };
        let _ = self.commands.send(format!("{cmd}\n"));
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

    pub(super) fn surface(&self, cx: &mut Context<Backplane>) -> Div {
        let bounds = self.stream.bounds.clone();
        let commands = self.commands.clone();
        let mut pane = div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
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
            .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, _| {
                let Some(p) = app.screens.studio.child.as_mut() else {
                    return;
                };
                let Some((action, old)) = p.stream.drag.as_mut() else {
                    return;
                };
                let dx = f32::from(e.position.x - old.x);
                let dy = f32::from(e.position.y - old.y);
                *old = e.position;
                match *action {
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
            }))
            .on_scroll_wheel(cx.listener(|app, e: &ScrollWheelEvent, _, cx| {
                let Some(p) = app.screens.studio.child.as_ref() else {
                    return;
                };
                let (lines, x, y) = mousecfg::delta(&e.delta);
                p.movement(
                    mousecfg::solid().scroll(
                        mousecfg::mods(&e.modifiers),
                        lines,
                        x,
                        y,
                        mousecfg::invert(),
                    ),
                    e.position,
                );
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
                    cx.listener(|app, e: &MouseDownEvent, _, _| {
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
