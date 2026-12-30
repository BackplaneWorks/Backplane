//! Usage over time on Settings › Accounts: a smooth line for each account in each limit window ("5-hour", "Weekly") and each provider's tokens, over 5 hours, 24 hours
//! or 7 days, and the small line of each window on its account's card (screens/accounts.rs).
//! The hub decides everything drawn (host settings/usage_history.rs `view`): which lines go together, their colours, the ticks, the slopes of the curve, the resets, the
//! pace and its words. This file only draws: a line passes each reading as the Bézier of its two slopes, what has not happened yet is dashed, a stretch with no reading is
//! a gap. The pointer reads every line at one moment; a line's row under the chart shows or hides it.
use super::accounts::Accounts;
use crate::{hub::Command, i18n::{tf, trs}, scale::tpx, string, theme, Backplane};
use gpui::{prelude::*, *};
use lyon::tessellation::LineJoin;
use serde_json::{json, Value};
use std::{cell::Cell, collections::HashSet, rc::Rc, time::{Duration, Instant}};

/// The reply's tag. The page asks again this often while it is up: the hub's own readings are five minutes apart.
pub const TAG: &str = "acct-usage";
const EVERY: Duration = Duration::from_secs(60);

// ---- what the hub sent -----------------------------------------------------------------------------------------------------------------------------

/// A reading: when, how much, the curve's slope there (an hour), and how much of it is of the last hour (a day for a long window).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt { pub t: f64, pub y: f32, pub m: f32, pub d: f32 }
#[derive(Clone, Debug, Default)]
pub struct Seg { pub reset: u64, pub pts: Vec<Pt> }
#[derive(Clone, Debug, Default)]
pub struct Series {
    pub ids: Vec<String>, pub provider: String, pub name: String, pub who: String, pub window: String, pub slot: u8, pub main: bool, pub text: String, pub tone: String, pub resets: String,
    pub pace: String, pub note: String, pub runs_out: bool, pub reset: u64, pub segs: Vec<Seg>, pub resets_at: Vec<f64>, pub proj: Vec<(f64, f32)>,
}
#[derive(Clone, Debug, Default)]
pub struct Group { pub id: String, pub label: String, pub tokens: bool, /** a token reading counts this many seconds around its moment */ pub step: f64, pub max: f32, pub yticks: Vec<(f32, String)>, pub from: f64, pub to: f64, pub xticks: Vec<(f64, String)>, pub series: Vec<Series> }
#[derive(Clone, Debug, Default)]
pub struct Chart { pub now: f64, pub frame: String, pub frames: Vec<String>, pub tz: Vec<(f64, i64)>, pub groups: Vec<Group>, pub hint: String }

/// A `[at, words]` or `[at, value]` pair of the wire.
fn pair(v: &Value) -> Option<(f64, &Value)> { Some((v[0].as_f64()?, v.get(1)?)) }
fn list<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> { v[k].as_array().into_iter().flatten() }

/// The charts of a hub's answer; None from a hub that has none (one from before them answers with its accounts).
pub fn parse(v: &Value) -> Option<Chart> {
    v["groups"].as_array()?;
    Some(Chart {
        now: v["now"].as_f64()?, frame: string(v, "frame"), hint: string(v, "hint"),
        frames: list(v, "frames").filter_map(|f| f.as_str().map(str::to_string)).collect(),
        tz: list(v, "tz").filter_map(pair).filter_map(|(t, o)| Some((t, o.as_i64()?))).collect(),
        groups: list(v, "groups").map(|g| {
            let from = g["from"].as_f64().unwrap_or(0.0);
            let words = |k: &str| list(g, k).filter_map(pair).filter_map(|(t, w)| Some((t, w.as_str()?.to_string()))).collect::<Vec<_>>();
            Group {
                id: string(g, "id"), label: string(g, "label"), tokens: g["unit"] == "tokens", step: g["step"].as_f64().unwrap_or(0.0), max: g["max"].as_f64().filter(|m| *m > 0.0).unwrap_or(100.0) as f32,
                yticks: words("yticks").into_iter().map(|(y, w)| (y as f32, w)).collect(), from, to: g["to"].as_f64().unwrap_or(0.0).max(from + 1.0), xticks: words("xticks"),
                series: list(g, "series").map(|s| Series {
                    ids: list(s, "ids").filter_map(|i| i.as_str().map(str::to_string)).collect(), provider: string(s, "provider"), name: string(s, "name"), who: string(s, "who"), window: string(s, "window"),
                    slot: s["slot"].as_u64().unwrap_or(255).min(255) as u8, main: s["main"] == true, text: string(s, "text"), tone: string(s, "tone"), resets: string(s, "resets"), pace: string(s, "pace"),
                    note: string(s, "note"), runs_out: s["out_at"].as_u64().unwrap_or(0) > 0, reset: s["reset"].as_u64().unwrap_or(0),
                    segs: list(s, "segs").map(|g| Seg { reset: g["reset"].as_u64().unwrap_or(0), pts: list(g, "pts").filter_map(|p| Some(Pt { t: from + p[0].as_f64()?, y: p[1].as_f64()? as f32, m: p[2].as_f64()? as f32, d: p[3].as_f64()? as f32 })).collect() }).filter(|g| !g.pts.is_empty()).collect(),
                    resets_at: list(s, "resets_at").filter_map(Value::as_f64).collect(), proj: list(s, "proj").filter_map(pair).filter_map(|(t, y)| Some((t, y.as_f64()? as f32))).collect(),
                }).filter(|s| !s.ids.is_empty()).collect(),
            }
        }).filter(|g| !g.series.is_empty()).collect(),
    })
}
impl Chart {
    /// The hub's zone at a moment, in seconds east of UTC.
    fn zone(&self, t: f64) -> i64 { self.tz.iter().rev().find(|z| t >= z.0).or(self.tz.first()).map_or(0, |z| z.1) }
    fn hm(&self, t: f64) -> String { let s = (t as i64 + self.zone(t)).rem_euclid(86_400); format!("{:02}:{:02}", s / 3600, s % 3600 / 60) }
    /// The chart's words for a moment: "Dec 24 14:35", in the zone the hub's ticks are in.
    /// The end of a step near `t`: steps are even by the hub's clock, so the one a clock change falls in is an hour longer or shorter than the others.
    fn edge(&self, t: f64, step: f64) -> f64 { let (l, step) = (t + self.zone(t) as f64, step.max(1.)); t + (l / step).round() * step - l }
    /// What a count of tokens at `t` is of: its whole step, "Dec 24 14:00 – 15:00"; the running one's up to now.
    fn step_of(&self, step: f64, t: f64) -> String {
        if t >= self.now { let into = (self.now + self.zone(self.now) as f64).rem_euclid(step.max(1.)); return format!("{} – {}", self.clock(self.edge(self.now - into, step)), trs("now")) }
        format!("{} – {}", self.clock(self.edge(t - step / 2., step)), self.hm(self.edge(t + step / 2., step)))
    }
    pub fn clock(&self, t: f64) -> String {
        let l = t as i64 + self.zone(t); let (days, sec) = (l.div_euclid(86_400), l.rem_euclid(86_400));
        let z = days + 719_468; let doe = z.rem_euclid(146_097); let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
        let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 2 } else { mp - 10 });
        /* i18n-ok: the hub's own dates read so */ format!("{} {d} {:02}:{:02}", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m as usize], sec / 3600, sec % 3600 / 60)
    }
    /// The line a card's window draws: its group and series, by the id the card's login and bar make.
    pub fn line(&self, id: &str) -> Option<(&Group, &Series)> { self.groups.iter().find_map(|g| g.series.iter().find(|s| s.ids.iter().any(|i| i == id)).map(|s| (g, s))) }
}
impl Group {
    fn x(&self, t: f64) -> f32 { ((t - self.from) / (self.to - self.from)) as f32 }
    /// How near a line's end or a lone reading the pointer has to be to read it: ten minutes, or the two hundredth of a long chart (a pixel or two). In the middle of a
    /// gap nothing is read.
    fn near(&self) -> f64 { ((self.to - self.from) / 200.0).max(600.0) }
    /// The moment the pointer at `t` reads: tokens are counts of whole steps, so the nearest step's (or the one still running); a window is read anywhere.
    pub fn read(&self, t: f64, now: f64) -> f64 {
        if !self.tokens { return t }
        self.series.iter().flat_map(|s| s.segs.iter().flat_map(|g| g.pts.iter().map(|p| p.t))).chain([now]).min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs())).unwrap_or(t)
    }
}

/// The Bézier handles between two readings: a third of the way along, on each one's slope.
fn handles(a: &Pt, b: &Pt) -> ((f64, f32), (f64, f32)) { let h = (b.t - a.t) / 3.0; ((a.t + h, a.y + a.m * (h / 3600.0) as f32), (b.t - h, b.y - b.m * (h / 3600.0) as f32)) }
/// What a line says at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Said { pub y: f32, pub d: f32, pub reset: u64, pub ahead: bool }
impl Series {
    /// The curve's value at `t` (what it was between two readings), the projection's after the last one; None in a gap, or before the first reading. A lone reading, or
    /// a line's end, is found from `near` seconds away.
    pub fn at(&self, t: f64, near: f64) -> Option<Said> {
        let last = self.segs.last().and_then(|s| s.pts.last()).map(|p| p.t);
        if last.map_or(true, |l| t > l) {
            if let Some(w) = self.proj.windows(2).find(|w| t >= w[0].0 && t <= w[1].0) {
                let f = if w[1].0 > w[0].0 { (t - w[0].0) / (w[1].0 - w[0].0) } else { 1.0 };
                return Some(Said { y: w[0].1 + (w[1].1 - w[0].1) * f as f32, d: 0.0, reset: self.reset, ahead: true })
            }
        }
        for s in &self.segs {
            let i = s.pts.partition_point(|p| p.t <= t);
            if i > 0 && i < s.pts.len() {
                let (a, b) = (&s.pts[i - 1], &s.pts[i]); let h = ((b.t - a.t) / 3600.0) as f32; let u = ((t - a.t) / (b.t - a.t)) as f32; let v = 1.0 - u;
                let y = v * v * v * a.y + 3.0 * v * v * u * (a.y + a.m * h / 3.0) + 3.0 * v * u * u * (b.y - b.m * h / 3.0) + u * u * u * b.y;
                return Some(Said { y, d: if u < 0.5 { a.d } else { b.d }, reset: s.reset, ahead: false })
            }
        }
        self.segs.iter().flat_map(|s| [s.pts.first(), s.pts.last()].into_iter().flatten().map(move |p| (p, s.reset))).filter(|(p, _)| (p.t - t).abs() <= near)
            .min_by(|a, b| (a.0.t - t).abs().total_cmp(&(b.0.t - t).abs())).map(|(p, reset)| Said { y: p.y, d: p.d, reset, ahead: false })
    }
}
/// "1.2M" for a count of tokens, as the hub's axis writes it.
fn human(n: f32) -> String { let r = |x: f32| (x * 10.0).round() / 10.0; if n >= 1e9 { format!("{}B", r(n / 1e9)) } else if n >= 1e6 { format!("{}M", r(n / 1e6)) } else if n >= 1e3 { format!("{}k", r(n / 1e3)) } else { format!("{}", n.round()) } }
fn percent(n: f32) -> String { let r = (n * 10.0).round() / 10.0; if r.fract() == 0.0 || r >= 10.0 { format!("{}%", r.round()) } else { format!("{r:.1}%") } }

// ---- the page's state ------------------------------------------------------------------------------------------------------------------------------

#[derive(Default)]
pub struct Usage {
    pub chart: Option<Rc<Chart>>,
    /// the range and the group the person picked ("": the hub's first)
    frame: String, group: String,
    /// lines shown or hidden against what they start as (a model's extra window starts hidden)
    flipped: HashSet<String>,
    /// where the pointer reads the chart: a share of its width, on a whole pixel
    hover: Option<f32>,
    /// the row the pointer is on: its line stands out
    focus: Option<String>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    asked: Option<Instant>, looping: bool, waiting: bool,
}
impl Usage {
    fn group(&self) -> Option<&Group> { let g = &self.chart.as_ref()?.groups; g.iter().find(|g| g.id == self.group).or(g.first()) }
    fn on(&self, s: &Series) -> bool { s.main != self.flipped.contains(&s.ids[0]) }
    fn stay(&mut self) { self.waiting = false; if let Some(c) = &self.chart { self.frame = c.frame.clone() } }
}
fn ask(this: &mut Backplane) {
    let u = &mut this.screens.acct.usage;
    let frame = if u.frame.is_empty() { "24h" } else { u.frame.as_str() };
    let p = json!({"op": "usage", "frame": frame});
    u.asked = Some(Instant::now()); u.waiting = this.tx.try_send(Command::Rpc("accounts".into(), super::settings::Secret(p), TAG)).is_ok();
    if !u.waiting { u.stay() }
}
pub(super) fn showing(this: &Backplane) -> bool { let ui = &this.screens.settings_ui; super::settings::is_open(this) && (ui.accounts || matches!(ui.page.as_str(), "accounts" | "usage")) }
/// The accounts arrived: while their page is up the charts are asked for, now and every minute.
pub fn follow(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if !showing(this) { return }
    if this.screens.acct.usage.asked.map_or(true, |a| a.elapsed() > Duration::from_secs(15)) { ask(this) }
    if std::mem::replace(&mut this.screens.acct.usage.looping, true) { return }
    cx.spawn(async move |me, cx| {
        loop {
            cx.background_executor().timer(EVERY).await;
            let on = me.update(cx, |this, _| { let on = showing(this); if on { ask(this) } else { this.screens.acct.usage.looping = false } on });
            if !matches!(on, Ok(true)) { break }
        }
    }).detach();
}
pub fn got(this: &mut Backplane, v: Value, cx: &mut Context<Backplane>) {
    let u = &mut this.screens.acct.usage;
    // an answer for a range the person has since left is not drawn over the one they wait for
    if !u.frame.is_empty() && v["frame"].as_str().is_some_and(|f| f != u.frame) { return }
    u.waiting = false; u.chart = parse(&v).map(Rc::new); cx.notify();
    // a hub that has just started is still reading its history: the line it has is a moment's, the rest is there soon
    if v["filling"] == true { cx.spawn(async move |me, cx| { cx.background_executor().timer(Duration::from_secs(2)).await; let _ = me.update(cx, |this, _| if showing(this) { ask(this) }); }).detach(); }
}
/// The hub did not answer: the last charts stay, and so does the range they are of (a range that could not be read is not lit over another's lines).
pub fn failed(this: &mut Backplane) { this.screens.acct.usage.stay() }

// ---- drawing ---------------------------------------------------------------------------------------------------------------------------------------

/// A line's colour: its slot's, or the neutral one of an account past the last slot.
pub fn tint(light: bool, slot: u8) -> Rgba { theme::color(light, match slot { 0 => "series-1", 1 => "series-2", 2 => "series-3", 3 => "series-4", 4 => "series-5", 5 => "series-6", _ => "dim" }) }
fn faded(c: Rgba, a: f32) -> Rgba { Rgba { a: c.a * a, ..c } }
fn stroke(w: f32) -> PathBuilder { PathBuilder::stroke(px(w)).with_style(PathStyle::Stroke(StrokeOptions::default().with_line_width(w).with_line_join(LineJoin::Round).with_tolerance(0.05))) }
fn dot(w: &mut Window, at: Point<Pixels>, r: f32, color: Rgba) { w.paint_quad(fill(Bounds::new(point(at.x - px(r), at.y - px(r)), size(px(r * 2.), px(r * 2.))), color).corner_radii(px(r))) }

/// How a line is drawn: its opacity, its width, how strong the wash under it is, and whether its end carries a dot.
#[derive(Clone, Copy)]
struct Look { alpha: f32, width: f32, wash: f32, end: bool }

/// One line in `b`: the wash under it, the curve of each stretch, and what is still ahead of it dashed.
fn paint_line(w: &mut Window, b: Bounds<Pixels>, g: &Group, s: &Series, color: Rgba, ring: Rgba, k: Look) {
    let at = |t: f64, y: f32| point(b.left() + b.size.width * g.x(t), b.bottom() - b.size.height * (y / g.max).clamp(0.0, 1.0));
    for seg in &s.segs {
        let (Some(first), Some(last)) = (seg.pts.first(), seg.pts.last()) else { continue };
        let along = |p: &mut PathBuilder| for q in seg.pts.windows(2) { let (c1, c2) = handles(&q[0], &q[1]); p.cubic_bezier_to(at(q[1].t, q[1].y), at(c1.0, c1.1), at(c2.0, c2.1)); };
        if seg.pts.len() == 1 { dot(w, at(first.t, first.y), k.width, faded(color, k.alpha)); continue }
        if k.wash > 0.0 {
            let mut p = PathBuilder::fill(); p.move_to(point(at(first.t, 0.).x, b.bottom())); p.line_to(at(first.t, first.y)); along(&mut p); p.line_to(point(at(last.t, 0.).x, b.bottom())); p.close();
            // the wash fades by height over the whole chart, not over this stretch: a low stretch is as faint as the foot of a high one
            let top = seg.pts.iter().fold(0f32, |m, p| m.max(p.y)) / g.max;
            if let Ok(p) = p.build() { w.paint_path(p, linear_gradient(180., linear_color_stop(faded(color, k.wash * k.alpha * (0.25 + 0.75 * top)), 0.), linear_color_stop(faded(color, 0.), 1.))) }
        }
        let mut p = stroke(k.width); p.move_to(at(first.t, first.y)); along(&mut p);
        if let Ok(p) = p.build() { w.paint_path(p, faded(color, k.alpha)) }
    }
    if s.proj.len() > 1 {
        let mut p = PathBuilder::stroke(px((k.width * 0.75).max(1.))).dash_array(&[px(4.), px(4.)]);
        for (i, q) in s.proj.iter().enumerate() { if i == 0 { p.move_to(at(q.0, q.1)) } else { p.line_to(at(q.0, q.1)) } }
        if let Ok(p) = p.build() { w.paint_path(p, faded(color, k.alpha * 0.75)) }
    }
    if let (true, Some(l)) = (k.end, s.segs.last().and_then(|g| g.pts.last())) { let q = at(l.t, l.y); dot(w, q, 6., ring); dot(w, q, 4., faded(color, k.alpha)); }
}

/// The line of one window on its account's card: the chart's own line with no axes, 100% its top.
pub fn spark(light: bool, u: &Usage, id: &str) -> Option<AnyElement> {
    let chart = u.chart.clone()?; let (g, s) = chart.line(id)?; let (slot, main) = (s.slot, s.main);
    if s.segs.is_empty() { return None }
    let (gi, si) = (chart.groups.iter().position(|x| x.id == g.id)?, g.series.iter().position(|x| x.ids == s.ids)?);
    let (color, line, ring) = (tint(light, slot), theme::color(light, "line"), theme::color(light, "panel"));
    Some(canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, w, _| {
        let g = &chart.groups[gi];
        w.paint_quad(fill(Bounds::new(point(b.left(), b.bottom() - px(1.)), size(b.size.width, px(1.))), line));
        // the end's dot and a line at 100% keep their whole width inside the box
        let b = Bounds::new(point(b.left(), b.top() + px(4.)), size(b.size.width - px(4.), b.size.height - px(5.)));
        paint_line(w, b, g, &g.series[si], color, ring, Look { alpha: if main { 1. } else { 0.7 }, width: 1.5, wash: 0.28, end: false });
        if let Some(l) = g.series[si].segs.last().and_then(|x| x.pts.last()) { let q = point(b.left() + b.size.width * g.x(l.t), b.bottom() - b.size.height * (l.y / g.max).clamp(0., 1.)); dot(w, q, 2.5, color); }
    }).w_full().h(tpx(26.)).into_any_element())
}

/// A row of joined choices, as Settings draws them.
fn choices(cx: &mut Context<Backplane>, light: bool, id: &'static str, items: Vec<(String, String)>, lit: &str, pick: impl Fn(&mut Usage, String) -> bool + Copy + 'static) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().flex().flex_wrap().items_center().max_w_full().bg(c("bg")).border_1().border_color(c("line")).children(items.into_iter().enumerate().map(|(i, (key, label))| {
        let on = key == lit;
        let b = div().id(SharedString::from(format!("{id}-{key}"))).px(tpx(10.)).py(px(4.)).text_size(tpx(12.)).whitespace_nowrap().cursor_pointer().when(i > 0, |d| d.border_l_1().border_color(c("line")));
        let b = if on { b.bg(c("raise")).text_color(c("text")).font_weight(FontWeight::SEMIBOLD) } else { b.text_color(c("dim")).hover(|s| s.bg(c("raise")).text_color(c("text"))) };
        let b = if crate::art::rects_on() { let n = format!("btn:{id}:{key}"); b.relative().child(crate::art::probe_rect(n.clone())).child(canvas(|_, _, _| (), move |r: Bounds<Pixels>, _, w: &mut Window, _| crate::art::report(&n, r, w.scale_factor())).absolute().top_0().left_0().size_full()) } else { b };
        b.child(label).on_click(cx.listener(move |this, _, _, cx| { if pick(&mut this.screens.acct.usage, key.clone()) { ask(this) } cx.notify(); }))
    }).collect::<Vec<_>>()).into_any_element()
}
/// Text centred on a point of an axis: a box of no width whose words stand out of it both ways.
fn on_point(d: Div, words: Div) -> Div { d.absolute().w(px(0.)).flex().justify_center().child(words.flex_shrink_0().whitespace_nowrap()) }
/// A line's name: "Claude", the account it is of, and the window when it is not its group's own.
fn names(g: &Group, s: &Series) -> (String, String) {
    let mut more = vec![]; if !s.who.is_empty() { more.push(crate::streamer::shown(&s.who)) }
    if !s.window.is_empty() && !g.tokens && (!s.main || g.series.iter().filter(|x| x.main && x.provider == s.provider && x.who == s.who && x.name == s.name).count() > 1) { more.push(trs(&s.window)) }
    (trs(&s.name), more.join(" · "))
}

/// The page's chart: what to draw and over how long in one row, the lines, and a row for each with its reading, pace and reset. None until the hub sent one.
pub fn card(cx: &mut Context<Backplane>, light: bool, st: &Accounts, avail: f32) -> Option<AnyElement> {
    let u = &st.usage; let chart = u.chart.clone()?; let g = u.group()?; let gi = chart.groups.iter().position(|x| x.id == g.id)?;
    let c = |n: &str| theme::color(light, n);
    let k = crate::scale::s(); let inner = (avail - 34.).max(80.);
    let lit = if u.frame.is_empty() { chart.frame.clone() } else { u.frame.clone() };
    let head = div().flex().flex_wrap().items_center().justify_between().gap_2()
        .child(choices(cx, light, "usage-group", chart.groups.iter().map(|g| (g.id.clone(), trs(&g.label))).collect(), &g.id, |u, id| { u.group = id; u.hover = None; u.focus = None; false }))
        .child(choices(cx, light, "usage-frame", chart.frames.iter().map(|f| (f.clone(), trs(f))).collect(), &lit, |u, id| { let new = u.frame != id; u.frame = id; u.hover = None; new }));
    // a chart too small for a box over it: the rows under it say what the moment was, as on a phone
    let narrow = inner < 430. * k;
    // ---- the plot
    let gutter = tpx(if g.tokens { 44. } else { 36. }); let plot_w = inner - f32::from(gutter);
    let shown: Vec<bool> = g.series.iter().map(|s| u.on(s)).collect(); let n = shown.iter().filter(|s| **s).count();
    let focus = u.focus.clone().filter(|f| g.series.iter().zip(&shown).any(|(s, on)| *on && s.ids[0] == *f));
    let looks: Vec<Option<Look>> = g.series.iter().zip(&shown).map(|(s, on)| on.then(|| {
        let lit = focus.as_ref().map(|f| *f == s.ids[0]);
        Look { alpha: match lit { Some(false) => 0.22, _ if !s.main => 0.7, _ => 1. }, width: if s.main { 2. } else { 1.5 }, wash: match lit { Some(true) => 0.26, Some(false) => 0., None if n == 1 => 0.26, None if n <= 3 => 0.14, None => 0.09 }, end: true }
    })).collect();
    let hover_t = u.hover.filter(|_| n > 0).map(|f| g.read(g.from + (g.to - g.from) * f as f64, chart.now)); let hover = hover_t.map(|t| g.x(t));
    let near = g.near();
    let said: Vec<(usize, Said)> = hover_t.map(|t| g.series.iter().enumerate().filter(|(i, _)| shown[*i]).filter_map(|(i, s)| Some((i, s.at(t, near)?))).collect()).unwrap_or_default();
    let paint = {
        let (chart, cell, looks, focus, said) = (chart.clone(), u.bounds.clone(), looks.clone(), focus.clone(), said.clone());
        let (line, rule, panel, raise, dim) = (c("line"), c("rule"), c("panel"), c("raise"), c("dim"));
        let colors: Vec<Rgba> = g.series.iter().map(|s| tint(light, s.slot)).collect();
        canvas(move |b, _, _| cell.set(b), move |b: Bounds<Pixels>, _, w, _| {
            let g = &chart.groups[gi]; let (x, y) = (|t: f64| b.left() + b.size.width * g.x(t), |v: f32| b.bottom() - b.size.height * (v / g.max));
            let now = x(chart.now);
            w.paint_quad(fill(Bounds::from_corners(point(now, b.top()), b.bottom_right()), faded(raise, 0.5)));
            for (v, _) in &g.yticks { w.paint_quad(fill(Bounds::new(point(b.left(), y(*v).round()), size(b.size.width, px(1.))), if *v == 0. { rule } else { line })) }
            w.paint_quad(fill(Bounds::new(point(now.round(), b.top()), size(px(1.), b.size.height)), rule));
            // each reset: a dashed line in the account's colour while they are few, a mark on the time axis when they would hatch the chart
            for (i, s) in g.series.iter().enumerate() {
                let Some(k) = looks[i] else { continue }; if focus.as_ref().is_some_and(|f| *f != s.ids[0]) { continue }
                let many = s.resets_at.len() > 8 || (n > 2 && focus.is_none());
                for t in s.resets_at.iter().copied().chain((s.reset > 0 && s.reset as f64 <= g.to).then_some(s.reset as f64)) {
                    let mut p = PathBuilder::stroke(px(1.)).dash_array(&[px(2.), px(3.)]); let at = x(t).round() + px(0.5);
                    if many { w.paint_quad(fill(Bounds::new(point(at - px(1.), b.bottom() - px(6.)), size(px(2.), px(6.))), faded(colors[i], 0.8 * k.alpha))); continue }
                    p.move_to(point(at, b.top())); p.line_to(point(at, b.bottom())); if let Ok(p) = p.build() { w.paint_path(p, faded(colors[i], 0.55 * k.alpha)) }
                }
            }
            // the line that stands out is drawn last
            let mut order: Vec<usize> = (0..g.series.len()).filter(|i| looks[*i].is_some()).collect(); order.sort_by_key(|i| focus.as_deref() == Some(g.series[*i].ids[0].as_str()));
            for i in order { if let Some(k) = looks[i] { paint_line(w, b, g, &g.series[i], colors[i], panel, k) } }
            if let Some(f) = hover {
                let at = b.left() + b.size.width * f; w.paint_quad(fill(Bounds::new(point(at.round(), b.top()), size(px(1.), b.size.height)), dim));
                for (i, v) in &said { let q = point(at, y(v.y.clamp(0., g.max))); dot(w, q, 6., panel); dot(w, q, 4., colors[*i]); }
            }
        }).absolute().top_0().left_0().size_full()
    };
    let h = tpx(if avail < 460. { 168. } else { 208. });
    let mut plot = div().id("usage-plot").relative().flex_1().min_w_0().h(h).cursor_crosshair().child(paint).when(crate::art::rects_on(), |d| d.child(crate::art::probe_rect("usage-plot".into())))
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let u = &mut this.screens.acct.usage; let b = u.bounds.get(); if b.size.width <= px(0.) { return }
            let at = Some((f32::from(e.position.x - b.left()).round() / f32::from(b.size.width)).clamp(0., 1.));
            if u.hover != at { u.hover = at; cx.notify(); }
        }))
        .on_hover(cx.listener(|this, over: &bool, _, cx| if !*over && this.screens.acct.usage.hover.take().is_some() { cx.notify() }));
    if let (Some(f), Some(t), false) = (hover, hover_t, said.is_empty()) { plot = plot.child(tip(light, &chart, g, f, t, if narrow { &[] } else { &said }, plot_w)); }
    // the axes' words: as many as have room, "now" before a tick it would touch
    let axis = |d: Div| d.text_size(tpx(10.5)).text_color(c("faint"));
    let ys = div().relative().w(gutter).h(h).flex_shrink_0().children(g.yticks.iter().map(|(v, w)| div().absolute().left_0().right(px(8.)).top(relative(1. - v / g.max)).h(px(0.)).flex().items_center().justify_end().child(axis(div()).flex_shrink_0().whitespace_nowrap().child(w.clone()))));
    let wide = g.xticks.iter().map(|x| x.1.chars().count()).max().unwrap_or(5) as f32 * 6.6 * k + 14.; let gap = if g.xticks.len() > 1 { g.x(g.xticks[1].0) - g.x(g.xticks[0].0) } else { 1. } * plot_w;
    let every = (wide / gap.max(1.)).ceil().max(1.) as usize; let now = g.x(chart.now);
    let nticks = g.xticks.len();
    let xs = div().relative().ml(gutter).h(tpx(20.)).children(g.xticks.iter().enumerate().filter(|(i, (t, _))| (nticks - 1 - i) % every == 0 && ((g.x(*t) - now) * plot_w).abs() > (wide + 30. * k) / 2. && g.x(*t) * plot_w + wide / 2. < plot_w + 16.)
        .map(|(_, (t, w))| on_point(axis(div()).left(relative(g.x(*t))).top(px(6.)), div().child(w.clone()))))
        .child(on_point(axis(div()).left(relative(now)).top(px(6.)).text_color(c("dim")), div().child(trs("now"))));
    let body = div().flex().flex_col_reverse().when(!u.frame.is_empty() && u.frame != chart.frame, |d| d.opacity(0.5)).child(xs).child(div().flex().child(ys).child(plot)); // drawn from the foot up, so the pointer's box is over the words and rows under it
    // ---- a row for each line: the key that shows or hides it, its reading, its pace and its reset
    let rows = g.series.iter().enumerate().map(|(i, s)| {
        let (id, on) = (s.ids[0].clone(), shown[i]); let color = tint(light, s.slot); let (name, more) = names(g, s);
        let read = hover_t.filter(|_| narrow && on).map(|t| (t, said.iter().find(|x| x.0 == i).map(|x| &x.1)));
        let tone = if read.is_none() && (s.runs_out || matches!(s.tone.as_str(), "warn" | "bad")) { super::accounts::bar_color(&s.tone) } else { "text" };
        let text = match read { None => s.text.clone(), Some((_, None)) => "–".into(), Some((_, Some(v))) => reading(g, v) };
        let said = match read { None => [s.pace.as_str(), s.resets.as_str()].into_iter().filter(|x| !x.is_empty()).map(trs).collect::<Vec<_>>().join(" · "), Some((t, v)) => format!("{} ", v.map_or(String::new(), |v| facts_of(g, v, t))) };
        let who = div().flex().items_center().gap_2().min_w_0().flex_1()
            .child(div().w(px(14.)).h(px(if s.main { 3. } else { 2. })).flex_shrink_0().bg(if on { color } else { c("line") })).child(super::picker::logo(&s.provider))
            .child(div().flex_shrink_0().whitespace_nowrap().child(name)).when(!more.is_empty(), |d| d.child(div().min_w_0().truncate().text_color(c("dim")).child(more)));
        let value = div().flex_shrink_0().whitespace_nowrap().font_weight(FontWeight::SEMIBOLD).text_color(c(tone)).child(text);
        let facts = |d: Div| d.text_color(c("dim")).child(said.clone());
        let note = (!s.note.is_empty()).then(|| div().when(read.is_some(), |d| d.opacity(0.)).text_size(tpx(11.)).text_color(c(if s.runs_out { "warn" } else { "faint" })).child(trs(&s.note)));
        let mut row = div().id(SharedString::from(format!("usage-line-{i}"))).flex().flex_col().gap(px(2.)).px_2().py(px(6.)).text_size(tpx(12.)).cursor_pointer().when(!on, |d| d.opacity(0.55)).hover(|s| s.bg(c("raise")));
        if narrow {
            row = row.child(div().flex().items_center().gap_3().child(who).child(value));
            if !said.is_empty() { row = row.child(facts(div()).text_size(tpx(11.)).pl(px(22.))) }
        } else {
            row = row.child(div().flex().items_center().gap_3().child(who).when(!said.is_empty(), |d| d.child(facts(div().flex_shrink_0().whitespace_nowrap()))).child(value.min_w(tpx(48.)).flex().justify_end()));
        }
        let hid = id.clone();
        row.children(note.map(|n| n.pl(px(22.)))).on_click(cx.listener(move |this, _, _, cx| { let f = &mut this.screens.acct.usage.flipped; if !f.remove(&id) { f.insert(id.clone()); } cx.notify(); }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| { let f = &mut this.screens.acct.usage.focus; if *over { *f = Some(hid.clone()) } else if f.as_deref() == Some(&hid) { *f = None } cx.notify(); }))
    }).collect::<Vec<_>>();
    Some(div().flex().flex_col_reverse().gap_3().p_4().mb_3().border_1().border_color(c("line")).bg(c("panel"))
        .when(!chart.hint.is_empty(), |d| d.child(div().text_size(tpx(11.)).text_color(c("faint")).child(trs(&chart.hint))))
        .child(div().flex().flex_col().mx(px(-8.)).children(rows)).child(body).child(head).into_any_element())
}

/// A line's value at a moment: "62%", "≈62%" ahead of now, "1.2M".
fn reading(g: &Group, v: &Said) -> String { if g.tokens { human(v.y) } else { format!("{}{}", if v.ahead { "≈" } else { "" }, percent(v.y)) } }
/// What a moment adds to it: how much of it the hour (or the day) before it added, and how long its window still had.
fn facts_of(g: &Group, v: &Said, t: f64) -> String {
    let short = g.id.parse::<u64>().is_ok_and(|m| m > 0 && m <= 1440); let mut facts = vec![];
    if g.tokens { if !v.ahead && v.d >= 1. { facts.push(tf("gpui.usage.turns", &[("n", (v.d.round() as u64).into())])) } }
    else {
        if !v.ahead && v.d.abs() >= 0.1 { facts.push(tf(if short { "gpui.usage.hour" } else { "gpui.usage.day" }, &[("d", format!("{}{}", if v.d > 0. { "+" } else { "-" }, percent(v.d.abs())).into())])) }
        if v.reset as f64 > t { facts.push(tf("gpui.combo.resets", &[("when", super::accounts::resets_in(v.reset, t as u64).into())])) }
    }
    facts.join(" · ")
}
/// The pointer's box: the moment, then each line's value there and its [`facts_of`]; the moment alone when the rows read the lines (`said` empty).
fn tip(light: bool, chart: &Chart, g: &Group, f: f32, t: f64, said: &[(usize, Said)], plot_w: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let ahead = t > chart.now;
    let when = if g.tokens { chart.step_of(g.step, t) } else { chart.clock(t) };
    let head = div().flex().gap_2().text_color(c("dim")).child(when).when(ahead, |d| d.child(trs("at this pace")));
    let rows = said.iter().map(|(i, v)| {
        let s = &g.series[*i]; let (name, more) = names(g, s);
        let facts = facts_of(g, v, t);
        div().flex().flex_col().child(div().flex().items_center().gap_2()
            .child(div().w(px(12.)).h(px(2.)).flex_shrink_0().bg(tint(light, s.slot))).child(div().flex_shrink_0().font_weight(FontWeight::BOLD).child(reading(g, v)))
            .child(div().min_w_0().truncate().text_color(c("dim")).child(if more.is_empty() { name } else { format!("{name} · {more}") }))) // i18n-ok: a provider's name and whose account it is
            .when(!facts.is_empty(), |d| d.child(div().pl(px(20.)).text_size(tpx(10.5)).text_color(c("faint")).child(facts)))
    }).collect::<Vec<_>>();
    // on the side of the line with room, and never wider than that
    let left = f > 0.5; let room = (if left { f } else { 1. - f } * plot_w - 14.).max(60.); let w = room.min(344. * crate::scale::s());
    let d = div().absolute().top(px(4.)).when(!said.is_empty(), |d| d.w(px(w))).max_w(px(w)).flex().flex_col().gap(px(5.)).px_3().py_2().bg(c("bg")).border_1().border_color(c("rule")).shadow_md().text_size(tpx(11.5)).line_height(relative(1.4)).text_color(c("text")).child(head).children(rows);
    (if left { d.right(relative(1. - f)).mr(px(12.)) } else { d.left(relative(f)).ml(px(12.)) }).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{human, parse, percent, Chart, Said, Usage}; // not `*`: gpui's own `test` would come with it
    use serde_json::{json, Value};
    fn wire() -> Value {
        json!({"now":18_000,"frame":"5h","frames":["5h","24h","7d"],"tz":[[0,-18_000]],"hint":"","groups":[{"id":"300","label":"5-hour","unit":"%","max":100,"yticks":[[0,"0%"],[100,"100%"]],"from":0,"to":20_000,"xticks":[[3600,"20:00"]],
            "series":[{"id":"a/300","ids":["a/300","b/300"],"provider":"claude","name":"Claude","who":"a@example.com","slot":1,"main":true,"text":"40%","tone":"ok","reset":19_000,"resets":"resets in 17m","pace":"","note":"","out_at":0,
                "segs":[{"reset":7200,"pts":[[0,10.0,0.0,0.0],[3600,30.0,20.0,20.0],[7200,50.0,20.0,40.0]]},{"reset":19_000,"pts":[[9000,40.0,0.0,40.0]]}],"resets_at":[7200],"proj":[[9000,40.0],[19_000,60.0]]},
                {"id":"a/300.opus","ids":["a/300.opus"],"provider":"claude","name":"Claude","who":"a@example.com","window":"5h opus","slot":1,"main":false,"segs":[]}]}]})
    }
    #[test] fn a_hub_without_charts_draws_none() { assert!(parse(&json!({"profiles":[],"people":[]})).is_none()); assert!(parse(&json!({"now":1,"groups":[]})).unwrap().groups.is_empty()); }
    #[test] fn a_line_is_read_between_its_readings_at_its_lone_ones_and_ahead_but_not_in_a_gap() {
        let c = parse(&wire()).unwrap(); let s = &c.groups[0].series[0];
        assert_eq!(s.at(3600., 1.).unwrap(), Said { y: 30., d: 20., reset: 7200, ahead: false });
        assert!((s.at(5400., 1.).unwrap().y - 40.).abs() < 0.01, "even slopes are a straight line");
        assert!(s.at(1800., 1.).unwrap().y > 10. && s.at(1800., 1.).unwrap().y < 20., "eases out of a flat start");
        assert_eq!(s.at(8100., 60.), None, "nothing was read there");
        assert_eq!(s.at(9040., 60.).map(|s| s.ahead), Some(true)); assert_eq!(s.at(8950., 60.).unwrap().y, 40.);
        assert!((s.at(14_000., 60.).unwrap().y - 50.).abs() < 0.01); assert_eq!(s.at(19_500., 60.), None);
    }
    #[test] fn a_card_finds_its_line_by_either_login_of_the_account() { let c = parse(&wire()).unwrap(); assert_eq!(c.line("b/300").unwrap().1.ids[0], "a/300"); assert!(c.line("c/300").is_none()); }
    #[test] fn a_models_own_window_starts_hidden_and_a_press_turns_either_over() {
        let c = parse(&wire()).unwrap(); let mut u = Usage::default(); let s = c.groups[0].series.clone();
        assert!(u.on(&s[0]) && !u.on(&s[1])); u.flipped.insert(s[0].ids[0].clone()); u.flipped.insert(s[1].ids[0].clone()); assert!(!u.on(&s[0]) && u.on(&s[1]));
    }
    #[test] fn a_range_that_could_not_be_read_is_not_lit_over_anothers_lines() {
        let mut u = Usage { chart: parse(&wire()).map(std::rc::Rc::new), frame: "7d".into(), waiting: true, ..Default::default() }; u.stay(); assert_eq!((u.frame.as_str(), u.waiting), ("5h", false));
    }
    #[test] fn the_middle_of_a_gap_reads_nothing_on_a_long_chart_too() {
        let mut g = parse(&wire()).unwrap().groups[0].clone(); assert_eq!(g.near(), 600.); g.to = 7. * 86_400.; assert_eq!(g.near(), 3024.);
        let week = parse(&json!({"now":604_800,"frame":"7d","groups":[{"id":"300","from":0,"to":604_800,"series":[{"ids":["a"],"segs":[{"reset":0,"pts":[[0,1.0,0.0,0.0],[7200,2.0,0.0,0.0]]},{"reset":0,"pts":[[14_400,3.0,0.0,0.0],[21_600,3.0,0.0,0.0]]}]}]}]})).unwrap(); let g = &week.groups[0];
        assert_eq!(g.series[0].at(10_800., g.near()), None, "an hour from either side of a two-hour gap"); assert!(g.series[0].at(8000., g.near()).is_some());
    }
    #[test] fn the_moment_is_the_hubs_zones() {
        let c = Chart { tz: vec![(0., 0)], ..Default::default() }; assert_eq!(c.clock(1_798_124_100.), "Dec 24 14:55"); assert_eq!(c.clock(951_782_400.), "Feb 29 00:00");
        let c = Chart { tz: vec![(0., -14_400), (1000., -18_000)], ..Default::default() }; assert_eq!((c.clock(999.), c.clock(1000.)), ("Dec 31 20:16".into(), "Dec 31 19:16".into()));
        // a step of six hours by the clock is seven long from midnight on the first of November in New York
        let c = |now: f64| Chart { now, tz: vec![(0., -14_400), (1_793_512_800., -18_000)], ..Default::default() };
        assert_eq!((c(1_793_600_000.).step_of(21_600., 1_793_518_200.), c(1_793_527_200.).step_of(21_600., 1_793_527_200.)), ("Nov 1 00:00 – 06:00".into(), "Nov 1 00:00 – now".into()));
        let c = Chart { now: 18_000., tz: vec![(0., -18_000)], ..Default::default() }; assert_eq!((c.step_of(900., 15_750.), c.step_of(900., 18_000.)), ("Dec 31 23:15 – 23:30".into(), "Jan 1 00:00 – now".into()));
    }
    #[test] fn values_read_short() { assert_eq!((percent(7.25), percent(62.4), percent(100.), human(1_234_567.), human(940.)), ("7.3%".into(), "62%".into(), "100%".into(), "1.2M".into(), "940".into())); }
}
