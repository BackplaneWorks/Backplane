//! Markup lives beside each plot's camera. Only finished marks go to the hub.
use super::{
    composer::{Composer, ComposerEvent},
    plot::View,
    plotview::PlotView,
    settings::Secret,
};
use crate::{
    hub::Command,
    i18n::{tf, trs},
    theme,
    viewers::layers::Masks,
    Backplane,
};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
type Pt = [f32; 2];
const TOOLS: [&str; 7] = ["Arrow", "Pen", "Ellipse", "Box", "Polygon", "Pin", "Pan"]; // i18n-ok: protocol values, translated at display
const INTENTS: [&str; 5] = ["Issue", "Keepout", "Placement", "Pour", "Corridor"]; // i18n-ok: protocol values, translated at display
const COLORS: [u32; 5] = [0xff636b, 0xffce54, 0x48e6c4, 0x78baff, 0xce96ff];
#[derive(Clone, serde::Serialize)]
struct Mark {
    tool: &'static str,
    intent: &'static str,
    color: u32,
    stroke_px: f32,
    points: Vec<Pt>,
    #[serde(skip)]
    label: Option<Entity<Composer>>,
}
#[derive(Default)]
pub struct State {
    pub open: bool,
    key: String,
    tool: usize,
    intent: usize,
    color: usize,
    width: usize,
    moving: Option<usize>,
    drag_from: Option<Pt>,
    marks: Vec<Mark>,
    undo: Vec<Vec<Mark>>,
    redo: Vec<Vec<Mark>>,
    draft: Option<Mark>,
    input: Option<Entity<Composer>>,
    sending: bool,
    /// The number of the send on its way: its answer carries it, and settles no other sheet's marks.
    sent: u64,
    preview: bool,
    inspecting: bool,
    hits: Vec<String>,
    camera_style: Option<(Masks, bool)>,
    down: bool,
    error: String,
}
impl State {
    pub fn matches(&self, key: &str) -> bool {
        self.key == key
    }
    /// The connection dropped: no answer comes any more. The marks stay, to be sent again.
    pub fn cut(&mut self) {
        self.sending = false;
        self.inspecting = false;
    }
    /// The hub's answer, when it is to this drawing's send: false when it is another's.
    fn answered(&mut self, r: &Value) -> bool {
        if !self.sending || r["asked"]["sent"].as_u64() != Some(self.sent) {
            return false;
        }
        if r["ok"] != true {
            self.sending = false;
            self.error = crate::hub::rpc_error(r);
        } else if self.inspecting {
            self.hits = r["result"]["summaries"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|h| h.as_str().unwrap_or("").to_string())
                .collect();
            self.cut();
        } else {
            *self = State::default()
        }
        true
    }
    pub fn shortcut(&mut self, e: &KeyDownEvent) -> bool {
        if !self.open
            || self.sending
            || self.down
            || e.keystroke.modifiers.control
            || e.keystroke.modifiers.platform
        {
            return false;
        }
        match e.keystroke.key.as_str() {
            "escape" => {
                if self.moving.take().is_some() {
                    return true;
                }
                if self.draft.take().is_none() {
                    self.open = false
                }
            }
            "enter"
                if self
                    .draft
                    .as_ref()
                    .is_some_and(|m| m.tool == "Polygon" && m.points.len() >= 3) =>
            {
                self.finish()
            }
            k if self.draft.is_none() => {
                if let Ok(i @ 1..=7) = k.parse::<usize>() {
                    self.moving = None;
                    self.tool = i - 1
                } else {
                    return false;
                }
            }
            _ => return false,
        }
        true
    }
    fn finish(&mut self) {
        if let Some(m) = self.draft.take() {
            self.undo.push(self.marks.clone());
            self.redo.clear();
            self.preview = false;
            self.hits.clear();
            self.marks.push(m)
        }
    }
    pub fn paint(&self, window: &mut Window, v: View, b: Bounds<Pixels>, cx: &mut App) {
        if !self.open {
            return;
        }
        let (w, h) = (b.size.width.into(), b.size.height.into());
        let at = |[x, y]: Pt| b.origin + point(px(x), px(y));
        let path_line = |window: &mut Window,
                         p: &[Pt],
                         color: u32,
                         width: f32,
                         closed: bool,
                         dash: Option<f32>| {
            let mut path = if let Some(length) = dash {
                PathBuilder::stroke(px(width)).dash_array(&[px(length), px(5.)])
            } else if width == 0. {
                PathBuilder::fill()
            } else {
                PathBuilder::stroke(px(width))
            };
            path.move_to(at(p[0]));
            for q in &p[1..] {
                path.line_to(at(*q))
            }
            if closed {
                path.close()
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, rgba(color))
            }
        };
        let line = |window: &mut Window, p: &[Pt], color, width, closed| {
            path_line(window, p, color, width, closed, None)
        };
        let circle = |x: f32, y: f32, rx: f32, ry: f32| {
            (0..96)
                .map(|i| {
                    let (s, c) = (i as f32 * std::f32::consts::TAU / 96.).sin_cos();
                    [x + rx * c, y + ry * s]
                })
                .collect::<Vec<_>>()
        };
        let mut n = 0;
        let mut labels = Vec::new();
        let mut occupied = Vec::new();
        for m in self.marks.iter().chain(&self.draft) {
            let mut p = m
                .points
                .iter()
                .map(|[x, y]| {
                    let (a, b) = v.to_px(x * 1000., y * 1000., w, h);
                    [a, b]
                })
                .collect::<Vec<_>>();
            let [x, y] = p[0];
            let [u, z] = *p.last().unwrap();
            let ink = (m.color << 8) | 255;
            let closed = matches!(m.tool, "Box" | "Ellipse" | "Polygon"); // i18n-ok: protocol values, translated at display
            if let Some(field) = &m.label {
                let text = field.read(cx).content.chars().take(18).collect::<String>();
                if !text.is_empty() {
                    labels.push((x, y, text, m.color));
                }
            }
            match m.tool {
                "Pin" => {
                    n += 1;
                    occupied.push((x - 15., y - 15., 30.));
                    let disk = circle(x, y, 13., 13.);
                    line(window, &disk, ink, 0., true);
                    line(window, &disk, 0x101722ff, 2., true);
                    let center = at([x, y]);
                    super::mgmt_plan_canvas::paint_shaped_text(
                        window,
                        cx,
                        &n.to_string(),
                        15.,
                        rgb(0x101722).into(),
                        center.x.into(),
                        center.y.into(),
                        true,
                    );
                    continue;
                }
                "Box" => p = vec![[x, y], [u, y], [u, z], [x, z]],
                "Ellipse" => p = circle((x + u) / 2., (y + z) / 2., (u - x) / 2., (z - y) / 2.),
                "Arrow" => {
                    let a = (y - z).atan2(x - u);
                    for t in [a - 0.48, a + 0.48] {
                        p.push([u + 15. * t.cos(), z + 15. * t.sin()]);
                        p.push([u, z]);
                    }
                }
                _ => {}
            }
            if closed && p.len() >= 3 {
                line(
                    window,
                    &p,
                    (m.color << 8) | if m.intent == "Issue" { 12 } else { 31 },
                    0.,
                    true,
                )
            }
            if p.len() == 1 {
                line(window, &circle(x, y, 3., 3.), ink, 0., true)
            } else {
                if m.intent == "Corridor" {
                    line(window, &p, (m.color << 8) | 72, 18., closed)
                }
                let dash = match (closed, m.intent) {
                    (true, "Keepout") => Some(3.), // i18n-ok: protocol values, translated at display
                    (true, "Placement") => Some(10.), // i18n-ok: protocol values, translated at display
                    _ => None,
                };
                path_line(window, &p, 0x101722ff, m.stroke_px + 2.4, closed, dash);
                path_line(window, &p, ink, m.stroke_px, closed, dash)
            }
        }
        for (x, y, text, color) in labels {
            let width = text.chars().count() as f32 * 8. + 12.;
            let Some((left, y)) = [
                (x + 18., y),
                (x - width - 18., y),
                (x - width / 2., y - 28.),
                (x - width / 2., y + 28.),
            ]
            .into_iter()
            .find(|&(l, t)| {
                l >= 0.
                    && l + width <= w
                    && t >= 10.
                    && t + 10. <= h
                    && !occupied.iter().any(|&(a, b, d)| {
                        l < a + d + 2. && l + width + 2. > a && t + 12. > b && t - 12. < b + 30.
                    })
            }) else {
                continue;
            };
            occupied.push((left, y - 10., width));
            line(
                window,
                &[
                    [left, y - 10.],
                    [left + width, y - 10.],
                    [left + width, y + 10.],
                    [left, y + 10.],
                ],
                0x101722ff,
                0.,
                true,
            );
            let center = at([left + width / 2., y]);
            super::mgmt_plan_canvas::paint_shaped_text(
                window,
                cx,
                &text,
                12.,
                rgb(color).into(),
                center.x.into(),
                center.y.into(),
                true,
            );
        }
    }
}
pub fn pointer(pv: &mut PlotView, pos: Point<Pixels>, step: u8) -> bool {
    let s = &mut pv.markup;
    let (Some(v), Some(b)) = (pv.view, pv.bounds) else {
        return false;
    };
    if !s.open
        || (s.moving.is_none() && TOOLS[s.tool] == "Pan")
        || s.sending
        || step != 0 && !s.down
    {
        return false;
    }
    let local = pos - b.origin;
    let (x, y) = v.to_plot(
        local.x.into(),
        local.y.into(),
        b.size.width.into(),
        b.size.height.into(),
    );
    let p = [x / 1000., y / 1000.];
    if let Some(i) = s.moving {
        if step == 0 {
            s.down = true;
            s.drag_from = Some(p);
            s.undo.push(s.marks.clone());
            s.redo.clear();
        }
        if let (Some([a, b]), Some(prev)) = (s.drag_from, s.undo.last()) {
            s.marks[i].points = prev[i]
                .points
                .iter()
                .map(|[x, y]| [x + (p[0] - a), y + (p[1] - b)])
                .collect();
        }
        if step == 2 {
            s.down = false;
            s.moving = None;
            s.drag_from = None;
        }
        return true;
    }
    if step == 0 {
        s.down = true;
        let m = s.draft.get_or_insert(Mark {
            tool: TOOLS[s.tool],
            intent: INTENTS[s.intent],
            color: COLORS[s.color],
            stroke_px: [2.6, 4.5, 1.5][s.width],
            points: vec![],
            label: None,
        });
        m.points.push(p);
    }
    if let Some(m) = &mut s.draft {
        match m.tool {
            "Pen" => {
                let [a, b] = *m.points.last().unwrap();
                if (a - p[0]).hypot(b - p[1]) * v.scale * 1000. >= 1.5 {
                    m.points.push(p)
                }
            }
            "Polygon" | "Pin" => {}
            _ => {
                m.points.truncate(1);
                m.points.push(p)
            }
        }
    }
    if step == 2 {
        s.down = false;
        if TOOLS[s.tool] != "Polygon" {
            s.finish()
        }
    }
    true
}
fn send(app: &mut Backplane, slot: usize, preview: bool, cx: &mut Context<Backplane>) {
    if app.screens.plots.mounted().any(|p| p.markup.sending) {
        return;
    }
    let thread = app.data["thread"]["id"]
        .as_str()
        .unwrap_or("")
        .rsplit('|')
        .next()
        .unwrap_or("");
    let pv = app.screens.pv(slot);
    let (Some(v), Some(b)) = (pv.view, pv.bounds) else {
        return;
    };
    let s = &mut pv.markup;
    if s.marks.is_empty() || s.draft.is_some() || !s.open {
        return;
    }
    let Some(input) = &s.input else { return };
    let Some((masks, light)) = s.camera_style else {
        return;
    };
    let labels = s
        .marks
        .iter()
        .map(|m| {
            m.label
                .as_ref()
                .map(|l| l.read(cx).content.to_string())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    static SENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    s.sent = SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let p = json!({"sent":s.sent,"preview":preview,"labels":labels,"thread":thread,"key":s.key,"note":input.read(cx).content.to_string(),"marks":s.marks,
 "center":[v.cx/1000.,v.cy/1000.],"scale":v.scale*1000.,"size":[f32::from(b.size.width),f32::from(b.size.height)],
 "off":masks.off,"dim":masks.dim,"lift":masks.lift,"light":light});
    s.error.clear();
    s.inspecting = preview;
    s.sending = app
        .tx
        .try_send(Command::Rpc("kicad.redline".into(), Secret(p), "kicad"))
        .is_ok();
    if !s.sending {
        s.error = trs("Could not send markup").to_string()
    }
    cx.notify()
}
pub fn reply(app: &mut Backplane, r: Value, cx: &mut Context<Backplane>) {
    if !app.screens.plots.mounted().any(|pv| pv.markup.answered(&r)) && r["ok"] != true {
        app.error = late(&r)
    }
    cx.notify()
}
/// A refusal whose sheet is no longer on show, with that sheet's name.
fn late(r: &Value) -> String {
    let key = r["asked"]["key"].as_str().unwrap_or("");
    let sheet = key.rsplit(['/', '\\', '|']).find(|p| !p.is_empty()).unwrap_or("");
    format!("{sheet}: {}", trs(&crate::hub::rpc_error(r))) // i18n-ok: a file name and translated words
}
fn note_input(slot: usize, cx: &mut Context<Backplane>) -> Entity<Composer> {
    let input = cx.new(|cx| {
        let mut c = Composer::with_context(cx, "AskInput");
        c.set_placeholder(&trs("Describe the change…"));
        c
    });
    cx.subscribe(&input, move |app, _, event: &ComposerEvent, cx| {
        if matches!(event, ComposerEvent::Submit) {
            send(app, slot, false, cx)
        }
    })
    .detach();
    input
}
pub fn open_saved(pv: &mut PlotView, key: &str, cx: &mut Context<Backplane>) {
    if !pv.markup.matches(key) {
        pv.markup = State {
            key: key.into(),
            ..Default::default()
        };
    }
    pv.card = None;
    pv.picked = None;
    pv.markup.open = true;
    pv.markup.input.get_or_insert_with(|| note_input(0, cx));
}
pub fn toolbar(
    cx: &mut Context<Backplane>,
    slot: usize,
    pv: &mut PlotView,
    light: bool,
    key: &str,
    masks: Masks,
) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let s = &mut pv.markup;
    if s.key != key {
        *s = State {
            key: key.into(),
            ..Default::default()
        }
    }
    s.camera_style = Some((masks, light));
    if s.preview {
        for m in &mut s.marks {
            m.label.get_or_insert_with(|| {
                cx.new(|cx| {
                    let mut field = Composer::with_context(cx, "AskInput");
                    field.set_placeholder(&trs("Label"));
                    field
                })
            });
        }
    }
    let mut row = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap_1()
        .p_1()
        .bg(c("panel"))
        .text_color(c("text"))
        .text_size(crate::scale::tpx(12.));
    let btn =
        |cx: &mut Context<Backplane>, name: String, id: usize, active: bool, enabled: bool| {
            let enabled = enabled && !s.sending && !s.down;
            let icon = match id {
                0 => "↗",
                1 => "✎",
                2 => "○",
                3 => "□",
                4 => "⬠",
                12 => "↶",
                13 => "↷",
                _ => name.as_str(),
            };
            let key = if id <= 6 {
                (id + 1).to_string()
            } else if id == 15 {
                trs("Enter")
            } else {
                String::new()
            };
            div()
                .id(("markup", slot * 1000 + id))
                .tooltip(crate::keys::tip(&name, &key, light))
                .flex_none()
                .px_2()
                .py_1()
                .border_1()
                .border_color(c(if active { "accent" } else { "line" }))
                .bg(c(if active { "raise" } else { "bg" }))
                .text_color(if (20..24).contains(&id) {
                    rgb(COLORS[id - 20])
                } else {
                    c(if active { "accent" } else { "text" })
                })
                .when(id <= 4 || matches!(id, 12 | 13), |d| {
                    d.text_size(px(16.)).w(px(32.)).flex().justify_center() // a mark in a fixed box
                })
                .child(icon.to_owned())
                .when(!enabled, |d| d.opacity(0.45))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.border_color(c("accent")))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            if id == 17 {
                                return send(app, slot, false, cx);
                            }
                            let pv = app.screens.pv(slot);
                            let s = &mut pv.markup;
                            s.moving = None;
                            if matches!(id, 12..=14) {
                                s.preview = false;
                                s.hits.clear();
                            }
                            match id {
                                0..=6 => s.tool = id,
                                10 => {
                                    s.open = !s.open;
                                    pv.card = None;
                                    pv.picked = None;
                                    if s.open && s.input.is_none() {
                                        let input = note_input(slot, cx);
                                        window.focus(&input.focus_handle(cx));
                                        s.input = Some(input);
                                    }
                                }
                                11 => {
                                    s.intent = (s.intent + 1) % INTENTS.len();
                                    s.color = s.intent
                                }
                                12 => {
                                    if let Some(m) = &mut s.draft {
                                        m.points.pop();
                                        if m.points.is_empty() {
                                            s.draft = None
                                        }
                                    } else if let Some(prev) = s.undo.pop() {
                                        s.redo.push(std::mem::replace(&mut s.marks, prev))
                                    }
                                }
                                13 => {
                                    if let Some(next) = s.redo.pop() {
                                        s.undo.push(std::mem::replace(&mut s.marks, next))
                                    }
                                }
                                14 => {
                                    s.undo.push(std::mem::take(&mut s.marks));
                                    s.draft = None;
                                    s.redo.clear()
                                }
                                15 => s.finish(),
                                16 => {
                                    s.preview = !s.preview;
                                    if s.preview {
                                        send(app, slot, true, cx);
                                        return;
                                    }
                                }
                                18 => s.width = (s.width + 1) % 3,
                                200..=298 if id - 200 < s.marks.len() => {
                                    s.moving = Some(id - 200);
                                    s.preview = false;
                                    s.hits.clear();
                                }
                                100..=198 if id - 100 < s.marks.len() => {
                                    s.undo.push(s.marks.clone());
                                    s.marks.remove(id - 100);
                                    s.redo.clear();
                                    if id - 100 < s.hits.len() {
                                        s.hits.remove(id - 100);
                                    }
                                }
                                20..=23 => s.color = id - 20,
                                _ => {}
                            }
                            cx.notify()
                        }))
                })
        };
    row = row.child(btn(
        cx,
        if s.open {
            trs("Close")
        } else if s.marks.is_empty() {
            trs("✎  Mark up")
        } else {
            trs("Resume markup")
        },
        10,
        false,
        true,
    ));
    if !s.open {
        return row.into_any_element();
    }
    let poly = s.draft.as_ref().filter(|m| m.tool == "Polygon");
    for (i, name) in TOOLS.iter().enumerate() {
        row = row.child(btn(cx, trs(name), i, s.tool == i, poly.is_none()))
    }
    if let Some(m) = poly {
        row = row.child(btn(
            cx,
            trs("Finish polygon"),
            15,
            true,
            m.points.len() >= 3,
        ))
    }
    row = row.child(btn(cx, trs(INTENTS[s.intent]), 11, true, poly.is_none()));
    row = row.child(btn(
        cx,
        [trs("Medium"), trs("Bold"), trs("Fine")][s.width].clone(),
        18,
        false,
        poly.is_none(),
    ));
    for i in 0..4 {
        row = row.child(btn(cx, "●".into(), 20 + i, s.color == i, poly.is_none()))
    }
    row = row
        .child(btn(
            cx,
            trs("Undo"),
            12,
            false,
            !s.undo.is_empty() || poly.is_some(),
        ))
        .child(btn(
            cx,
            trs("Redo"),
            13,
            false,
            !s.redo.is_empty() && poly.is_none(),
        ))
        .child(btn(
            cx,
            trs("Clear"),
            14,
            false,
            !s.marks.is_empty() || poly.is_some(),
        ));
    let preview = if s.preview && !s.marks.is_empty() {
        let mut rows = div()
            .id(("markup-review", slot))
            .max_h(px(136.))
            .overflow_y_scroll()
            .px_2()
            .py_1()
            .bg(c("bg"));
        let mut number = 0;
        for (index, m) in s.marks.iter().enumerate() {
            let label = if m.tool == "Pin" {
                number += 1;
                format!("{} {number}", trs(m.tool)) // i18n-ok: localized labels, number or SI unit
            } else {
                trs(m.tool)
            };
            let pts = m
                .points
                .iter()
                .take(3)
                .map(|[x, y]| format!("{x:.2}, {y:.2}"))
                .collect::<Vec<_>>()
                .join(" → ");
            let more = if m.points.len() > 3 {
                tf("gpui.redline.points", &[("n", m.points.len().into())])
            } else {
                String::new()
            };
            rows = rows.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .text_color(rgb(m.color))
                            .child(format!("{label} · {}", trs(m.intent))), // i18n-ok: localized labels, number or SI unit
                    )
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(85.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(
                                s.hits
                                    .get(index)
                                    .filter(|h| !h.is_empty())
                                    .cloned()
                                    .unwrap_or_else(|| format!("{pts}{more} mm")), // i18n-ok: localized labels, number or SI unit
                            ),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .min_h(px(24.))
                            .px_1()
                            .bg(c("panel"))
                            .children(m.label.clone()),
                    )
                    .child(btn(cx, trs("Move"), 200 + index, false, s.draft.is_none()))
                    .child(btn(cx, trs("Delete"), 100 + index, false, true)),
            );
        }
        Some(rows)
    } else {
        None
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .bg(c("panel"))
        .text_color(c("text"))
        .text_size(crate::scale::tpx(12.))
        .child(row)
        .children(preview)
        .child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .p_1()
                .flex_wrap()
                .child(btn(cx, trs("Review"), 16, s.preview, !s.marks.is_empty()))
                .child(if let Some(i) = s.moving {
                    tf(
                        "gpui.redline.drag",
                        &[("tool", trs(s.marks[i].tool).into())],
                    )
                } else if s.error.is_empty() {
                    tf("gpui.redline.count", &[("n", s.marks.len().into())])
                } else {
                    s.error.clone()
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(130.))
                        .min_h(px(28.))
                        .px_2()
                        .py_1()
                        .bg(c("bg"))
                        .children(s.input.clone()),
                )
                .child(btn(
                    cx,
                    if s.sending && s.inspecting {
                        trs("Checking…")
                    } else if s.sending {
                        trs("Sending…")
                    } else {
                        trs("Send to thread")
                    },
                    17,
                    true,
                    !s.marks.is_empty() && s.draft.is_none(),
                )),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn an_answer_settles_only_the_send_it_is_for() {
        let on = |key: &str, sent| State { key: key.into(), sent, sending: true, open: true, ..Default::default() };
        let asked = crate::hub::asked_for("kicad.redline", &json!({"key": "1|/p|/p/psu.kicad_sch", "sent": 7, "marks": []}));
        let no = json!({"ok": false, "error": "Render failed", "asked": asked});
        let (mut other, mut mine) = (on("1|/p|/p/mcu.kicad_sch", 8), on("1|/p|/p/psu.kicad_sch", 7));
        assert!(!other.answered(&no));
        assert!(other.sending && other.error.is_empty(), "the other sheet's send goes on");
        assert!(mine.answered(&no));
        assert!(!mine.sending && mine.open && mine.error == "Render failed", "the marks stay");
        // the sheet was left before the refusal came: said with its name
        assert!(late(&no).starts_with("psu.kicad_sch: "));
        // a cut connection ends the wait, and an answer that still comes takes nothing away
        mine.sending = true;
        mine.cut();
        assert!(!mine.sending && !mine.answered(&json!({"ok": true, "asked": no["asked"]})) && mine.open);
        assert!(other.answered(&json!({"ok": true, "asked": {"sent": 8}})) && !other.open, "taken: the marks are done");
    }
    #[test]
    fn markup_keeps_mm_after_zoom() {
        let mut pv = PlotView::default();
        pv.markup.open = true;
        pv.view = Some(View {
            cx: 100000.,
            cy: 80000.,
            scale: 0.01,
        });
        pv.bounds = Some(Bounds::new(
            point(px(70.), px(20.)),
            size(px(400.), px(300.)),
        ));
        assert!(pointer(&mut pv, point(px(270.), px(170.)), 0));
        pv.view.as_mut().unwrap().scale = 0.02;
        assert!(pointer(&mut pv, point(px(310.), px(150.)), 2));
        assert_eq!(pv.markup.marks[0].points, vec![[100., 80.], [102., 79.]]);
        assert_eq!(pv.markup.undo.len(), 1);
        pv.markup.moving = Some(0);
        assert!(pointer(&mut pv, point(px(270.), px(170.)), 0));
        assert!(pointer(&mut pv, point(px(290.), px(210.)), 2));
        assert_eq!(pv.markup.marks[0].points, vec![[101., 82.], [103., 81.]]);
        assert_eq!(pv.markup.undo.last().unwrap()[0].points[0], [100., 80.]);
    }
}
