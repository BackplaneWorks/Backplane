//! The cat lounge: a secret room under a bot's Settings (a faint paw at the page's very end, `paw`) where every bot is a cat and the cursor pets them.
//!
//! `Room` is the whole simulation and is pure: where each cat sits, strolls and naps, and what a stroke does. The web client has the same one
//! (web/src/cat-lounge-model.ts): a number changed here is changed there. Room units are 960 x 540, a cat's `y` its feet.
//! `Lounge` is the view: its own entity, so a step of it notifies only itself. It asks for a frame only while it is drawn, and `keep` lets it
//! go the moment its page is not on show, so a closed lounge costs nothing.
use crate::{art, i18n::{t, tf, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::{cell::Cell, rc::Rc, sync::Arc, time::Instant};

pub const ROOM_W: f32 = 960.; pub const ROOM_H: f32 = 540.;
/// Where the wall meets the floor.
const HORIZON: f32 = 300.;
/// The cushion a cat may nap in, and the light on the floor under the window.
const BED: (f32, f32) = (770., 420.); const SUN: (f32, f32) = (300., 420.);

/// Joy (0..1) from which a cat's eyes smile, and from which it purrs.
pub const HAPPY: f32 = 0.12; pub const PURR: f32 = 0.7;
/// Seconds a cat stays as glad as it is after a stroke, then how much joy it loses a second.
const GLOW: f32 = 0.8; const FADE: f32 = 0.3;
/// A pointer that was silent this long, or that is this far from where it was, came from elsewhere: it did not stroke its way here.
const GAP_S: f32 = 0.4; const GAP_D: f32 = 260.;
const HEART_S: f32 = 1.5; const HEARTS: usize = 48;

#[derive(Clone, Debug, PartialEq)]
pub struct Who { pub id: String, pub name: String, pub look: u64, pub color: String }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act { Sit, Walk(f32, f32), Nap }
#[derive(Clone, Debug)]
pub struct Cat {
    pub who: Who, pub x: f32, pub y: f32, pub act: Act,
    /** when what it does now is over (s) */ until: f32,
    /** 0..1: raised by strokes, faded by time */ pub joy: f32,
    /** how far it was stroked since its last heart */ stroked: f32, pub pets: u32, last: f32,
    /** eased: degrees toward the hand, 0..1 how much it has noticed the hand, and where its pupils look */ pub lean: f32, pub perk: f32, pub gaze: (f32, f32), /** eased: 0 sitting up, 1 flopped down for a nap */ pub loaf: f32, phase: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Heart { pub x: f32, pub y: f32, pub born: f32, pub sway: f32, pub spark: bool }
pub struct Room { pub cats: Vec<Cat>, pub hearts: Vec<Heart>, /** a cat's side at the front of the room */ pub size: f32, pub t: f32, pub pets: u32, hand: Option<(f32, f32)>, hand_at: f32, rng: u32, /** the system asks for less motion */ still: bool }

/// Where `n` cats sit and how big they are, the first spot the one on the rug. Up to eight have a place of their own in the room; more sit in rows.
pub fn spots(n: usize) -> (f32, Vec<(f32, f32)>) {
    const OWN: [(f32, f32); 8] = [(480., 492.), BED, SUN, (170., 505.), (660., 512.), (590., 370.), (150., 376.), (872., 514.)];
    if n <= OWN.len() { return (match n { 0 | 1 => 156., 2 | 3 => 128., _ => 106. }, OWN[..n].to_vec()) }
    let rows = match n { 0..=21 => 3, 22..=44 => 4, 45..=90 => 5, _ => 6 };
    let cols = n.div_ceil(rows); let pitch = (ROOM_W - 60.) / (cols as f32 + 0.5);
    let mut out = Vec::with_capacity(n);
    for r in 0..rows { // from the front row back, every other row half a cat over
        let m = cols.min(n - out.len()); let shift = if r % 2 == 1 { pitch / 2. } else { 0. };
        for i in 0..m { out.push((ROOM_W / 2. - pitch / 4. + shift + (i as f32 - (m as f32 - 1.) / 2.) * pitch, 516. - r as f32 * 156. / (rows as f32 - 1.))); }
    }
    let far = |p: &(f32, f32)| (p.0 - ROOM_W / 2.).abs() + (516. - p.1) * 4.;
    out.sort_by(|a, b| far(a).total_cmp(&far(b)));
    ((pitch * 0.96).clamp(22., 100.), out)
}
/// The hand's pull on one axis: 0 at rest, 1 at `reach` and past it.
fn pull(d: f32, reach: f32) -> f32 { (d / reach).clamp(-1., 1.) }

impl Room {
    /// The room with these cats, the first one (the bot whose Settings this is) on the rug.
    pub fn new(who: Vec<Who>, still: bool) -> Room {
        let (size, spots) = spots(who.len());
        let mut r = Room { cats: vec![], hearts: vec![], size, t: 0., pets: 0, hand: None, hand_at: -9., rng: 0x2545_f491, still };
        for (i, w) in who.into_iter().enumerate() {
            let (x, y) = spots[i]; let until = 5. + 9. * r.random();
            let nap = i > 0 && (spots[i] == BED || r.random() < 0.1);
            r.cats.push(Cat { who: w, x, y, act: if nap { Act::Nap } else { Act::Sit }, until: if nap { until + 12. } else { until }, joy: 0., stroked: 0., pets: 0, last: -9., lean: 0., perk: 0., gaze: (0., 0.), loaf: nap as u8 as f32, phase: i as f32 * 1.7 });
        }
        r
    }
    /// xorshift: the same room every time it opens, no dependency for a game.
    fn random(&mut self) -> f32 { let mut x = self.rng; x ^= x << 13; x ^= x >> 17; x ^= x << 5; self.rng = x; (x >> 8) as f32 / (1u32 << 24) as f32 }
    /// A cat's side where it stands: a little smaller at the back.
    pub fn size_at(&self, y: f32) -> f32 { self.size * (0.86 + 0.14 * ((y - 350.) / 166.).clamp(0., 1.)) }
    /// The cat under a point, the nearest one to the viewer when two overlap.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.cats.iter().enumerate().filter(|(_, c)| { let s = self.size_at(c.y); (x - c.x).abs() <= s * 0.4 && y <= c.y + s * 0.03 && y >= c.y - s * 0.9 })
            .max_by(|a, b| a.1.y.total_cmp(&b.1.y)).map(|(i, _)| i)
    }
    /// The hand moved to a point, a button `held` or not. What of its way lies on a cat strokes that cat; a hand that rests, or that turns up
    /// somewhere (it left the window, the events stopped), strokes nothing. Returns whether a cat felt it.
    pub fn stroke(&mut self, x: f32, y: f32, held: bool) -> bool {
        let from = self.hand.filter(|_| self.t - self.hand_at <= GAP_S);
        self.hand = Some((x, y)); self.hand_at = self.t;
        let Some((x0, y0)) = from else { return false };
        let d = (x - x0).hypot(y - y0);
        if d < 0.4 || d > GAP_D { return false }
        let n = (d / 6.).ceil() as usize; let mut felt = false;
        for k in 0..n {
            let u = (k as f32 + 0.5) / n as f32;
            if let Some(i) = self.hit(x0 + (x - x0) * u, y0 + (y - y0) * u) { self.pet(i, d / n as f32 * if held { 1.4 } else { 1. }); felt = true; }
        }
        felt
    }
    /// A press on a cat: one pat, worth a short stroke. Returns whether there was a cat.
    pub fn pat(&mut self, x: f32, y: f32) -> bool {
        self.hand = Some((x, y)); self.hand_at = self.t;
        let Some(i) = self.hit(x, y) else { return false };
        let d = self.size * 0.56; self.pet(i, d); true
    }
    /// The hand left the room.
    pub fn leave(&mut self) { self.hand = None; }
    fn pet(&mut self, i: usize, d: f32) {
        let (size, now) = (self.size, self.t);
        let c = &mut self.cats[i];
        c.joy = (c.joy + d / (size * 2.2)).min(1.); c.stroked += d; c.last = now;
        // a cat that is stroked stops where it is; a sleeping one wakes once it is glad enough
        match c.act { Act::Walk(..) => { c.act = Act::Sit; } Act::Nap if c.joy > 0.45 => c.act = Act::Sit, _ => {} }
        c.until = c.until.max(now + 5.);
        while self.cats[i].stroked >= size * 0.55 {
            let (a, b) = (self.random(), self.random());
            let c = &mut self.cats[i]; c.stroked -= size * 0.55; c.pets += 1; self.pets += 1;
            let h = Heart { x: c.x + (a - 0.5) * size * 0.6, y: c.y - size * (0.72 + 0.2 * b), born: now, sway: a * 6.3, spark: c.pets % 4 == 0 };
            if self.hearts.len() >= HEARTS { self.hearts.remove(0); }
            self.hearts.push(h);
        }
    }
    /// `dt` seconds go by.
    pub fn tick(&mut self, dt: f32) {
        let dt = dt.clamp(0., 0.1); self.t += dt; let now = self.t;
        self.hearts.retain(|h| now - h.born < HEART_S);
        let ease = |k: f32| 1. - (-dt * k).exp();
        for i in 0..self.cats.len() {
            let size = self.size_at(self.cats[i].y); let hand = self.hand;
            let c = &mut self.cats[i];
            if now - c.last > GLOW { c.joy = (c.joy - FADE * dt).max(0.); }
            let awake = c.act != Act::Nap;
            let (mut lean, mut perk, mut gaze) = (0., 0., (0., 0.));
            if let Some((hx, hy)) = hand {
                let (dx, dy) = (hx - c.x, hy - (c.y - size * 0.55)); let far = dx.hypot(dy) / size;
                if awake && far < 3.2 { gaze = (1.1 * pull(dx, size), 0.9 * pull(dy, size)); }
                if awake && far < 1.5 { perk = 1.; lean = 2.5 * pull(dx, size); }
                lean += 7. * c.joy * pull(dx, size * 0.4);
            }
            c.lean += (lean - c.lean) * ease(9.); c.perk += (perk - c.perk) * ease(7.); c.loaf += (if awake { -c.loaf } else { 1. - c.loaf }) * ease(5.);
            c.gaze.0 += (gaze.0 - c.gaze.0) * ease(12.); c.gaze.1 += (gaze.1 - c.gaze.1) * ease(12.);
            if let Act::Walk(tx, ty) = c.act {
                let (dx, dy) = (tx - c.x, ty - c.y); let d = dx.hypot(dy); let step = 74. * dt;
                if d <= step { c.x = tx; c.y = ty; let nap = (tx, ty) == BED || (tx, ty) == SUN; c.act = if nap { Act::Nap } else { Act::Sit }; let r = self.random(); self.cats[i].until = now + if nap { 14. + 10. * r } else { 6. + 8. * r }; }
                else { c.x += dx / d * step; c.y += dy / d * step; }
            } else if now >= c.until && c.joy <= HAPPY { self.next(i); }
        }
    }
    /// What a cat does once it is done with what it did: a stroll to a free spot, a nap, or a while longer where it is. In a crowd nobody strolls.
    fn next(&mut self, i: usize) {
        let (r, wait) = (self.random(), 6. + 8. * self.random()); let now = self.t;
        let was = self.cats[i].act; self.cats[i].until = now + wait; self.cats[i].act = Act::Sit;
        if was != Act::Nap && r > 0.75 { self.cats[i].act = Act::Nap; self.cats[i].until += 8.; return }
        if self.still || self.cats.len() > 8 || r > 0.55 { return }
        let all = spots(8).1; let k = (self.random() * all.len() as f32) as usize; let to = all[k.min(all.len() - 1)];
        let taken = self.cats.iter().enumerate().any(|(j, c)| { let at = if let Act::Walk(x, y) = c.act { (x, y) } else { (c.x, c.y) }; j != i && (at.0 - to.0).hypot((at.1 - to.1) * 1.4) < self.size * 0.95 });
        if !taken && (self.cats[i].x, self.cats[i].y) != to { self.cats[i].act = Act::Walk(to.0, to.1); }
    }
    /// The gladdest cat, while one is happy.
    pub fn gladdest(&self) -> Option<&Cat> { self.cats.iter().filter(|c| c.joy > HAPPY).max_by(|a, b| a.last.total_cmp(&b.last).then(a.joy.total_cmp(&b.joy))) }
    /// How a cat is drawn now: what is done to its rig, on the rig's own breathing, blinks and ear flicks.
    pub fn fx(&self, c: &Cat) -> art::Fx {
        let t = self.t + c.phase; let mut fx = art::Fx { lean: c.lean, gaze: c.gaze, smile: c.joy > HAPPY, ..art::Fx::NONE };
        fx.sx = 1. + 0.08 * c.loaf; fx.sy = 1. + 0.045 * c.perk * (1. - c.joy) - 0.15 * c.loaf;
        if self.still { return fx }
        fx.sy += if c.act == Act::Nap { 0.022 * (t * 1.4).sin() } else { 0.01 * (t * 2.1).sin() };
        fx.dx = 0.38 * c.joy * (t * 41.).sin(); fx.tail = 9. * c.joy * (t * 3.4).sin();
        if let Act::Walk(tx, _) = c.act { let s = (t * 8.5).sin(); fx.dy = -3.2 * s.abs(); fx.lean += 2.5 * s + if tx > c.x { 2. } else { -2. }; }
        fx
    }
}

/// The room's cats from the hub's screen: every bot of the sidebar, the one whose Settings are open first (even when the list lacks it).
pub fn who(data: &Value) -> Vec<Who> {
    let one = |b: &Value| Who { id: string(b, "id"), name: string(b, "name"), look: b["look"].as_u64().unwrap_or_else(|| crate::cat::look_of(&string(b, "name"))), color: string(b, "color") };
    // a sidebar row's id is `<hub>|<bot>`, the page's is the bot's own
    let bare = |id: &str| id.rsplit_once('|').map_or(id, |(_, b)| b).to_string();
    let me = one(&data["bot"]); let mut all: Vec<Who> = data["bots"].as_array().into_iter().flatten().map(one).filter(|w| !w.id.is_empty() && bare(&w.id) != bare(&me.id)).collect();
    if !me.id.is_empty() { all.insert(0, me); }
    all
}

pub struct Lounge { root: WeakEntity<Backplane>, bot: String, light: bool, room: Room, /** each cat's rig awake and asleep, read once */ rigs: Vec<[Option<Arc<art::Rig>>; 2]>, last: Instant, area: Rc<Cell<Bounds<Pixels>>> }
impl Lounge {
    fn new(root: WeakEntity<Backplane>, bot: String, light: bool, who: Vec<Who>) -> Lounge {
        let mut l = Lounge { root, bot, light, room: Room::new(vec![], false), rigs: vec![], last: Instant::now(), area: Rc::default() };
        l.fill(who); l
    }
    fn fill(&mut self, who: Vec<Who>) {
        let mut cats = art::Cats::new();
        self.rigs = who.iter().map(|w| ["idle", "sleep"].map(|m| cats.rig(w.look, m, &w.color))).collect();
        self.room = Room::new(who, crate::plat::reduce_motion());
    }
    /// A point of the window in room units.
    fn at(&self, p: Point<Pixels>) -> (f32, f32) { let v = View::of(self.area.get()); ((f32::from(p.x) - v.x) / v.s, (f32::from(p.y) - v.y) / v.s) }
}

/// The room on the screen: it is shown whole, its wall and floor going on to the pane's edges.
#[derive(Clone, Copy)]
struct View { x: f32, y: f32, s: f32, b: Bounds<Pixels> }
impl View {
    fn of(b: Bounds<Pixels>) -> View {
        let (w, h) = (f32::from(b.size.width).max(1.), f32::from(b.size.height).max(1.)); let s = (w / ROOM_W).min(h / ROOM_H);
        View { x: f32::from(b.origin.x) + (w - ROOM_W * s) / 2., y: f32::from(b.origin.y) + (h - ROOM_H * s) * 0.6, s, b }
    }
    fn p(&self, x: f32, y: f32) -> Point<Pixels> { point(px(self.x + x * self.s), px(self.y + y * self.s)) }
    fn quad(&self, w: &mut Window, x: f32, y: f32, dx: f32, dy: f32, c: impl Into<Background>) { w.paint_quad(fill(Bounds { origin: self.p(x, y), size: size(px(dx * self.s), px(dy * self.s)) }, c)); }
    /// From one side of the pane to the other.
    fn band(&self, w: &mut Window, y0: f32, y1: f32, c: Rgba) { let (a, b) = (self.p(0., y0).y.max(self.b.top()), self.p(0., y1).y.min(self.b.bottom())); if b > a { w.paint_quad(fill(Bounds::from_corners(point(self.b.left(), a), point(self.b.right(), b)), c)); } }
    fn shape(&self, w: &mut Window, c: impl Into<Background>, pts: &[(f32, f32)]) { let mut p = PathBuilder::fill(); p.move_to(self.p(pts[0].0, pts[0].1)); for q in &pts[1..] { p.line_to(self.p(q.0, q.1)); } p.close(); if let Ok(p) = p.build() { w.paint_path(p, c); } }
    /// The part of an ellipse from angle `a` to `b` (turns of 1, clockwise from the right), closed; a line of `line` wide when one is given.
    fn round(&self, w: &mut Window, c: Rgba, (cx, cy): (f32, f32), (rx, ry): (f32, f32), (a, b): (f32, f32), line: Option<f32>) {
        let mut p = match line { Some(l) => PathBuilder::stroke(px((l * self.s).max(1.))), None => PathBuilder::fill() };
        for i in 0..=40 { let t = (a + (b - a) * i as f32 / 40.) * std::f32::consts::TAU; let q = self.p(cx + rx * t.cos(), cy + ry * t.sin()); if i == 0 { p.move_to(q) } else { p.line_to(q) } }
        if line.is_none() { p.close(); }
        if let Ok(p) = p.build() { w.paint_path(p, c); }
    }
    fn oval(&self, w: &mut Window, c: Rgba, at: (f32, f32), r: (f32, f32)) { self.round(w, c, at, r, (0., 1.), None) }
}
fn mix(a: Rgba, b: Rgba, k: f32) -> Rgba { Rgba { r: a.r + (b.r - a.r) * k, g: a.g + (b.g - a.g) * k, b: a.b + (b.b - a.b) * k, a: 1. } }
fn faded(c: Rgba, a: f32) -> Rgba { Rgba { a, ..c } }

/// The room's colours: the theme's own surfaces, warmed.
struct Paint { wall: Rgba, floor: Rgba, seam: Rgba, base: Rgba, wood: Rgba, rug: Rgba, rug_in: Rgba, bed: Rgba, bed_in: Rgba, cloth: Rgba, leaf: Rgba, pot: Rgba, text: Rgba, panel: Rgba, love: Rgba, spark: Rgba }
impl Paint {
    fn of(light: bool) -> Paint {
        let c = |n: &str| theme::color(light, n); let k = if light { 1. } else { 0.8 };
        let floor = mix(c("raise"), rgb(0xb98352), 0.3 * k);
        Paint { wall: mix(c("panel"), rgb(0xd8a46c), 0.09), floor, seam: mix(floor, c("text"), 0.07), base: mix(floor, c("text"), 0.16), wood: mix(c("raise"), rgb(0x9a6a40), 0.6 * k), rug: mix(floor, rgb(0xc4635a), 0.5 * k), rug_in: mix(floor, rgb(0xe9b08a), 0.5 * k),
            bed: mix(c("raise"), rgb(0x5f86a8), 0.55 * k), bed_in: mix(c("raise"), rgb(0xf0e2cb), 0.6 * k), cloth: mix(c("panel"), rgb(0xc98a6a), 0.5 * k), leaf: mix(c("raise"), rgb(0x4f9a68), 0.75 * k), pot: mix(c("raise"), rgb(0xc27250), 0.7 * k),
            text: c("text"), panel: c("panel"), love: rgb(0xef6f91), spark: rgb(if light { 0xe0a52e } else { 0xf3cc6a }) }
    }
}
/// A paw in a box of side `r` round `c`: the secret's sign, and the picture on its wall.
fn paint_paw(w: &mut Window, c: Point<Pixels>, r: f32, col: Rgba) {
    let v = View { x: f32::from(c.x), y: f32::from(c.y), s: r / 24., b: Bounds::default() };
    v.shape(w, col, &[(0., -0.5), (2.6, 0.3), (5.2, 3.4), (6.4, 6.6), (5., 9.), (2.4, 9.2), (0., 8.4), (-2.4, 9.2), (-5., 9.), (-6.4, 6.6), (-5.2, 3.4), (-2.6, 0.3)]);
    for (x, y) in [(-7.8, -1.2), (-3., -6.2), (3., -6.2), (7.8, -1.2)] { v.oval(w, col, (x, y), (2.1, 2.9)); }
}
fn paint_heart(w: &mut Window, v: &View, x: f32, y: f32, r: f32, c: Rgba) {
    let q = |a: f32, b: f32| v.p(x + a * r, y + b * r); let mut p = PathBuilder::fill();
    p.move_to(q(0., 0.9)); p.cubic_bezier_to(q(0., -0.35), q(-1.5, -0.1), q(-0.75, -1.25)); p.cubic_bezier_to(q(0., 0.9), q(0.75, -1.25), q(1.5, -0.1)); p.close();
    if let Ok(p) = p.build() { w.paint_path(p, c); }
}
/// The room without its cats.
fn paint_room(w: &mut Window, v: &View, k: &Paint, light: bool) {
    let far = 4000.;
    v.band(w, -far, HORIZON, k.wall); v.band(w, HORIZON, ROOM_H + far, k.floor); v.band(w, HORIZON - 9., HORIZON, k.base);
    for y in [330., 372., 428., 500., 590., 700.] { v.band(w, y, y + 1.6, k.seam); }
    // the window, the sky as the theme's hour has it, and what it throws on the floor
    let (sky, low, lit) = if light { (rgb(0xaed8f2), rgb(0xf3f1df), faded(rgb(0xffe3a0), 0.42)) } else { (rgb(0x16213c), rgb(0x35466e), faded(rgb(0x9fb8ea), 0.10)) };
    v.quad(w, 208., 58., 184., 164., k.wood); v.quad(w, 216., 66., 168., 148., linear_gradient(180., linear_color_stop(sky, 0.), linear_color_stop(low, 1.)));
    if light { v.oval(w, rgb(0xfff4c9), (342., 104.), (17., 17.)); for (x, y, r) in [(246., 124., 13.), (264., 116., 17.), (284., 125., 12.)] { v.oval(w, rgba(0xffffffd0), (x, y), (r, r * 0.66)); } }
    else { v.oval(w, rgb(0xf0ead2), (342., 104.), (15., 15.)); v.oval(w, mix(sky, low, 0.25), (349., 99.), (12.5, 12.5)); for (x, y) in [(240., 92.), (268., 134.), (304., 84.), (356., 158.), (232., 170.)] { v.quad(w, x, y, 2.6, 2.6, rgba(0xffffffb0)); } }
    v.quad(w, 297., 66., 6., 148., k.wood); v.quad(w, 216., 137., 168., 5., k.wood); v.quad(w, 198., 222., 204., 10., k.wood);
    for x in [190., 382.] { v.quad(w, x, 48., 28., 182., k.cloth); v.quad(w, x + 8., 48., 2., 182., faded(k.text, 0.08)); v.quad(w, x + 18., 48., 2., 182., faded(k.text, 0.08)); }
    v.quad(w, 180., 44., 240., 6., k.base);
    v.shape(w, lit, &[(214., HORIZON), (386., HORIZON), (420., 462.), (170., 462.)]);
    // the picture, the shelf with its books and a plant
    v.quad(w, 470., 92., 76., 76., k.wood); v.quad(w, 476., 98., 64., 64., k.bed_in); paint_paw(w, v.p(508., 129.), 46. * v.s, mix(k.bed_in, k.pot, 0.8));
    v.quad(w, 610., 168., 190., 8., k.wood); v.quad(w, 628., 176., 5., 14., k.base); v.quad(w, 777., 176., 5., 14., k.base);
    for (x, h, bw, c) in [(626., 46., 12., k.rug), (640., 54., 10., k.bed), (652., 40., 14., k.leaf), (668., 50., 9., k.cloth), (679., 44., 12., k.pot)] { v.quad(w, x, 168. - h, bw, h, c); v.quad(w, x, 168. - h + 7., bw, 2., faded(k.text, 0.16)); }
    v.shape(w, k.pot, &[(742., 146.), (772., 146.), (768., 168.), (746., 168.)]);
    for (x, y, rx, ry) in [(757., 134., 6., 15.), (745., 139., 12., 6.), (770., 139., 12., 6.), (778., 156., 5., 12.)] { v.oval(w, k.leaf, (x, y), (rx, ry)); }
    // the scratching post, its rope wound round
    v.oval(w, faded(rgb(0), 0.14), (66., 366.), (48., 12.)); v.oval(w, k.wood, (66., 362.), (44., 11.)); v.quad(w, 55., 196., 22., 166., k.bed_in);
    for i in 0..15 { v.quad(w, 55., 201. + i as f32 * 10.6, 22., 2., faded(k.pot, 0.55)); }
    v.quad(w, 30., 186., 72., 11., k.wood); v.quad(w, 92., 197., 1.6, 26., k.base); v.oval(w, k.love, (92.8, 228.), (6., 6.));
    // the big plant
    v.oval(w, faded(rgb(0), 0.14), (905., 352.), (36., 8.));
    for (a, len) in [(-62f32, 88.), (-34., 112.), (-8., 124.), (20., 116.), (50., 92.)] { let (s, c) = a.to_radians().sin_cos(); let (tx, ty) = (905. + s * len, 306. - c * len); let (nx, ny) = (c * 13., s * 13.); let (mx, my) = (905. + s * len * 0.55, 306. - c * len * 0.55);
        let mut p = PathBuilder::fill(); p.move_to(v.p(905., 306.)); p.curve_to(v.p(tx, ty), v.p(mx + nx * 1.7, my + ny * 1.7)); p.curve_to(v.p(905., 306.), v.p(mx - nx * 1.7, my - ny * 1.7)); p.close(); if let Ok(p) = p.build() { w.paint_path(p, mix(k.leaf, k.wall, (a.abs() / 62.) * 0.22)); } }
    v.shape(w, k.pot, &[(877., 304.), (933., 304.), (925., 350.), (885., 350.)]); v.quad(w, 873., 300., 64., 10., mix(k.pot, k.text, 0.1));
    // the rug, a ball of yarn, the cushion
    v.oval(w, k.rug, (480., 486.), (252., 47.)); v.round(w, k.rug_in, (480., 486.), (232., 40.), (0., 1.), Some(3.)); v.oval(w, mix(k.rug, k.rug_in, 0.35), (480., 486.), (160., 26.));
    v.round(w, k.love, (372., 528.), (46., 7.), (0.05, 0.45), Some(1.6)); v.oval(w, k.love, (348., 522.), (12., 12.)); for r in [4., 8.] { v.round(w, mix(k.love, k.text, 0.25), (348., 522.), (12., r), (0.52, 0.98), Some(1.2)); }
    v.oval(w, faded(rgb(0), 0.16), (BED.0, BED.1 + 9.), (90., 21.)); v.oval(w, k.bed, (BED.0, BED.1), (84., 23.)); v.oval(w, k.bed_in, (BED.0, BED.1 - 3.), (69., 15.));
}
/// The cushion's near edge, over the cat in it.
fn paint_rim(w: &mut Window, v: &View, k: &Paint) {
    let mut p = PathBuilder::fill(); let arc = |a: f32, r: (f32, f32), dy: f32| { let t = a * std::f32::consts::PI; v.p(BED.0 + r.0 * t.cos(), BED.1 + dy + r.1 * t.sin()) };
    for i in 0..=30 { let q = arc(i as f32 / 30., (84., 25.), 0.); if i == 0 { p.move_to(q) } else { p.line_to(q) } }
    for i in (0..=30).rev() { p.line_to(arc(i as f32 / 30., (70., 10.), 0.)); }
    p.close(); if let Ok(p) = p.build() { w.paint_path(p, mix(k.bed, k.text, 0.06)); }
}

impl Lounge {
    fn paint(&self, b: Bounds<Pixels>, w: &mut Window, cx: &mut App) {
        let (v, k, room) = (View::of(b), Paint::of(self.light), &self.room);
        paint_room(w, &v, &k, self.light);
        let mut order: Vec<usize> = (0..room.cats.len()).collect(); order.sort_by(|a, b| room.cats[*a].y.total_cmp(&room.cats[*b].y));
        let mut rim = false;
        for &i in &order {
            let c = &room.cats[i];
            if !rim && c.y > BED.1 + 1. { paint_rim(w, &v, &k); rim = true; }
            let (s, fx) = (room.size_at(c.y), room.fx(c));
            v.oval(w, faded(rgb(0), 0.15), (c.x + 1., c.y - 1.), (s * 0.3, s * 0.055));
            let Some(rig) = self.rigs.get(i).and_then(|r| r[(c.act == Act::Nap && c.joy <= HAPPY) as usize].as_ref()) else { continue };
            let at = Bounds { origin: v.p(c.x - s / 2., c.y - s * 62. / 64.), size: size(px(s * v.s), px(s * v.s)) };
            art::report(&format!("lounge:{}", c.who.id), at, w.scale_factor());
            art::paint_cat_fx(w, at, rig, if room.still { 0. } else { (room.t + c.phase) * 1000. }, s * v.s, 1., fx);
            // purrs: two waves off each side
            if c.joy > PURR && !room.still { for j in 0..2 { let u = (room.t * 1.3 + j as f32 * 0.5).fract(); let r = s * (0.42 + 0.2 * u); let col = faded(k.love, 0.5 * (1. - u) * ((c.joy - PURR) / (1. - PURR)).min(1.)); for (a, z) in [(-0.07, 0.07), (0.43, 0.57)] { v.round(w, col, (c.x, c.y - s * 0.42), (r, r), (a, z), Some(2.2)); } } }
        }
        if !rim { paint_rim(w, &v, &k); }
        for h in &room.hearts {
            let u = (room.t - h.born) / HEART_S; let (x, y) = if room.still { (h.x, h.y) } else { (h.x + 7. * (h.sway + u * 5.).sin(), h.y - 58. * u * (2. - u)) };
            let (a, r) = ((1. - u).min(u * 8.).clamp(0., 1.), (room.size * 0.075).clamp(5., 10.) * (0.7 + 0.5 * (u * 4.).min(1.)));
            if h.spark { let c = faded(k.spark, a); v.shape(w, c, &[(x, y - r * 1.3), (x + r * 0.3, y - r * 0.3), (x + r * 1.3, y), (x + r * 0.3, y + r * 0.3), (x, y + r * 1.3), (x - r * 0.3, y + r * 0.3), (x - r * 1.3, y), (x - r * 0.3, y - r * 0.3)]); } else { paint_heart(w, &v, x, y, r, faded(k.love, a)); }
        }
        // names under the cats; in a crowd only the one under the hand and the happy ones
        let under = room.hand.and_then(|(x, y)| room.hit(x, y)); let fs = crate::scale::tpx(11.);
        for &i in &order {
            let c = &room.cats[i]; let hot = under == Some(i) || c.joy > HAPPY;
            if room.cats.len() > 8 && !hot { continue }
            let name: String = { let n = crate::streamer::shown(&c.who.name); if n.chars().count() > 18 { n.chars().take(17).chain(['…']).collect() } else { n } };
            let run = TextRun { len: name.len(), font: w.text_style().font(), color: faded(k.text, if hot { 1. } else { 0.72 }).into(), background_color: None, underline: None, strikethrough: None };
            let line = w.text_system().shape_line(name.into(), fs, &[run], None);
            let (p, h) = (v.p(c.x, c.y + 5.), fs * 1.35); let o = point((p.x - line.width / 2.).clamp(b.left() + px(4.), (b.right() - line.width - px(4.)).max(b.left() + px(4.))), p.y.min(b.bottom() - h - px(1.)));
            w.paint_quad(fill(Bounds { origin: point(o.x - px(4.), o.y), size: size(line.width + px(8.), h) }, faded(k.panel, if hot { 0.92 } else { 0.62 })));
            let _ = line.paint(o, h, w, cx);
        }
    }
}
impl Render for Lounge {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let light = self.light; let c = |n: &str| theme::color(light, n);
        let now = Instant::now(); self.room.tick((now - self.last).as_secs_f32()); self.last = now;
        // every frame while the person is here, a few a second while the window is behind another
        if window.is_window_active() { window.request_animation_frame(); }
        else { cx.spawn_in(window, async move |this, cx| { cx.background_executor().timer(art::CAT_STEP).await; let _ = this.update(cx, |_, cx| cx.notify()); }).detach(); }
        let says = match self.room.gladdest() {
            Some(g) => tf(if g.joy > PURR { "cat.lounge.purrs" } else { "cat.lounge.likes" }, &[("name", crate::streamer::shown(&g.who.name).into())]),
            None if self.room.pets == 0 => t("cat.lounge.hint"), None => String::new() };
        /* i18n-ok: a ctl id */ let back = crate::ui::with_rect(div().id("lounge-back"), || "ui:Lounge back".to_string()).flex().items_center().gap_1().px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1().border_color(c("line")).bg(c("raise")).hover(|s| s.bg(c("panel")))
            .child(crate::ui::ic(light, "chevron-left", 13., "dim")).child(trs("Back")).on_click({ let root = self.root.clone(); move |_, _, cx| { let _ = root.update(cx, |b, cx| { escape(b, cx); }); } });
        let pets = self.room.pets;
        let (me, area) = (cx.entity(), self.area.clone());
        div().id("cat-lounge").size_full().flex().flex_col().bg(c("bg")).text_color(c("text"))
            .child(div().flex_shrink_0().h(crate::scale::tpx(40.)).px_3().flex().items_center().gap_3().border_b_1().border_color(c("line")).child(back)
                .child(div().font_weight(FontWeight::BOLD).whitespace_nowrap().child(t("cat.lounge.title")))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(says))
                .children((pets > 0).then(|| div().flex_shrink_0().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(tf("cat.lounge.pets", &[("n", (pets as u64).into())])))))
            .child(div().id("cat-room").flex_1().min_h_0().relative().overflow_hidden().cursor(CursorStyle::PointingHand)
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, _| { let (x, y) = this.at(e.position); this.room.stroke(x, y, e.pressed_button == Some(MouseButton::Left)); }))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, _| { let (x, y) = this.at(e.position); this.room.pat(x, y); }))
                .on_hover(cx.listener(|this, over: &bool, _, _| if !*over { this.room.leave() }))
                .child(canvas(move |b, _, _| area.set(b), move |b, _, window, cx| window.with_content_mask(Some(ContentMask { bounds: b }), |window| me.update(cx, |l, cx| l.paint(b, window, cx)))).absolute().inset_0().size_full()))
    }
}

/// The secret's door at the very end of a bot's Settings: a paw too faint to notice, that warms up under the cursor.
pub fn paw(cx: &mut Context<Backplane>, light: bool, bot: &str) -> AnyElement {
    let (bot, rest, hot) = (bot.to_string(), theme::color(light, "faint"), theme::color(light, "accent"));
    let ink = |c: Rgba| canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, w: &mut Window, _| paint_paw(w, b.center(), f32::from(b.size.width) * 0.8, c)).absolute().inset_0().size_full();
    /* i18n-ok: a ctl id */ div().w_full().flex_grow().flex_shrink_0().pt(px(44.)).pb(px(6.)).flex().items_end().justify_center().child(crate::ui::with_rect(div().id("bot-secret").group("bot-secret"), || "ui:Secret".to_string()).relative().size(px(26.)).cursor_pointer()
        .tooltip(crate::keys::tip(&t("cat.lounge.call"), "", light))
        .child(div().absolute().inset_0().opacity(0.34).group_hover("bot-secret", |s| s.opacity(0.)).child(ink(rest)))
        .child(div().absolute().inset_0().opacity(0.).group_hover("bot-secret", |s| s.opacity(0.9)).child(ink(hot)))
        .on_click(cx.listener(move |this, _, _, cx| open(this, &bot, cx)))).into_any_element()
}
/// Into the lounge, from the Settings of `bot`.
pub fn open(this: &mut Backplane, bot: &str, cx: &mut Context<Backplane>) {
    let (root, light, who) = (cx.weak_entity(), this.light(), who(&this.data)); let bot = bot.to_string();
    this.screens.lounge = Some(cx.new(|_| Lounge::new(root, bot, light, who))); cx.notify();
}
/// Whether the lounge opened from `bot`'s Settings still belongs on the page the hub's screen shows.
fn stays(data: &Value, bot: &str) -> bool { data["bot"]["kind"] == "bot" && data["bot"]["tab"] == "settings" && data["bot"]["id"] == bot }
/// Before each draw of the window: a lounge whose page was left is let go (its frames stop with it), one that stays has the bots there are now.
pub fn keep(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let Some(l) = this.screens.lounge.clone() else { return };
    if !stays(&this.data, &l.read(cx).bot) { this.screens.lounge = None; return }
    let (now, light) = (who(&this.data), this.light());
    l.update(cx, |l, _| { l.light = light; if l.room.cats.len() != now.len() || !l.room.cats.iter().map(|c| &c.who).eq(now.iter()) { let pets = l.room.pets; l.fill(now); l.room.pets = pets; } });
}
/// Back, or Escape: out of the lounge to the Settings it was opened from. False when it was not open.
pub fn escape(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool { let was = this.screens.lounge.take().is_some(); if was { cx.notify(); } was }

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    fn cats(n: usize) -> Vec<Who> { (0..n).map(|i| Who { id: format!("b{i}"), name: format!("Cat {i}"), look: i as u64 * 7 % 72, color: String::new() }).collect() }
    /// A hand going to and fro over a cat's back for `s` seconds, 60 steps a second.
    fn rub(r: &mut Room, i: usize, s: f32) {
        for k in 0..(s * 60.) as usize { let c = &r.cats[i]; let (x, y) = (c.x + (k as f32 * 0.12).sin() * r.size * 0.3, c.y - r.size * 0.45); r.stroke(x, y, false); r.tick(1. / 60.); }
    }

    #[test] fn every_number_of_bots_has_its_own_place_inside_the_room() {
        for n in 1..=120 {
            let (size, at) = spots(n); assert_eq!(at.len(), n);
            assert_eq!(Room::new(cats(n), false).cats.len(), n);
            for (i, a) in at.iter().enumerate() {
                assert!(a.0 - size * 0.4 >= 0. && a.0 + size * 0.4 <= ROOM_W && a.1 <= ROOM_H && a.1 >= HORIZON, "{n}: {a:?} of size {size}");
                for b in &at[i + 1..] { assert!((a.0 - b.0).abs() > size * 0.4 || (a.1 - b.1).abs() > size * 0.25, "{n}: {a:?} and {b:?} are one heap at size {size}"); }
            }
            assert!((at[0].0 - 480.).abs() < 90. && at[0].1 > 480., "{n}: the bot whose room it is sits in front: {:?}", at[0]);
        }
    }
    #[test] fn a_stroke_makes_a_cat_happy_then_purr_and_it_fades() {
        let mut r = Room::new(cats(3), false);
        rub(&mut r, 0, 0.5); assert!(r.cats[0].joy > HAPPY && r.fx(&r.cats[0]).smile, "{}", r.cats[0].joy);
        rub(&mut r, 0, 2.5);
        assert!(r.cats[0].joy > PURR && r.cats[0].pets > 3 && !r.hearts.is_empty(), "{} {}", r.cats[0].joy, r.cats[0].pets);
        assert_eq!((r.pets, r.cats[1].pets, r.gladdest().map(|c| c.who.id.as_str())), (r.cats[0].pets, 0, Some("b0")));
        r.leave(); for _ in 0..60 * 6 { r.tick(1. / 60.); }
        assert!(r.cats[0].joy == 0. && r.hearts.is_empty() && !r.fx(&r.cats[0]).smile);
    }
    #[test] fn only_movement_over_a_cat_is_a_stroke() {
        let mut r = Room::new(cats(1), false); let (x, y) = (r.cats[0].x, r.cats[0].y - 60.);
        for _ in 0..120 { r.stroke(x, y, false); r.tick(1. / 60.); }
        assert_eq!(r.cats[0].joy, 0., "a hand at rest");
        for k in 0..60 { r.stroke(60. + k as f32, 120., false); r.tick(1. / 60.); }
        assert_eq!(r.cats[0].joy, 0., "the wall is no cat");
        r.leave(); r.stroke(x - 40., y, false); assert!(!r.stroke(x - 40., y, false), "arriving on a cat");
        for _ in 0..60 { r.tick(1. / 60.); }
        assert!(!r.stroke(x + 40., y, false), "a move after a silence came from elsewhere");
        assert!(r.stroke(x, y, false) && r.cats[0].joy > 0.);
        // one fast sweep across the cat counts for the part that lay on it
        let mut r = Room::new(cats(1), false); r.stroke(x - 120., y, false); assert!(r.stroke(x + 120., y, false));
        let on = r.cats[0].joy * r.size * 2.2; assert!(on > r.size * 0.7 && on < r.size * 0.95, "{on}");
    }
    #[test] fn a_press_pats_and_a_held_stroke_counts_for_more() {
        let mut r = Room::new(cats(2), false); let (x, y) = (r.cats[0].x, r.cats[0].y - 60.);
        assert!(r.pat(x, y) && r.cats[0].pets == 1 && r.hearts.len() == 1 && r.cats[0].joy > HAPPY); assert!(!r.pat(20., 20.));
        let joy = |held| { let mut r = Room::new(cats(1), false); r.stroke(x - 20., y, held); r.stroke(x + 20., y, held); r.cats[0].joy };
        assert!(joy(true) > joy(false) && joy(false) > 0.);
    }
    #[test] fn a_napping_cat_wakes_when_petted_and_a_walking_one_stops() {
        let mut r = Room::new(cats(2), false); assert_eq!(r.cats[1].act, Act::Nap, "one is in the cushion from the start");
        rub(&mut r, 1, 2.); assert_eq!(r.cats[1].act, Act::Sit);
        r.cats[0].act = Act::Walk(200., 500.); rub(&mut r, 0, 0.3); assert_eq!(r.cats[0].act, Act::Sit);
    }
    #[test] fn left_alone_the_cats_stroll_and_nap_inside_the_room_and_apart() {
        let mut r = Room::new(cats(5), false); let (mut walked, mut napped) = (false, false);
        for _ in 0..60 * 240 { r.tick(1. / 60.); for c in &r.cats { walked |= matches!(c.act, Act::Walk(..)); napped |= c.act == Act::Nap; assert!((60. ..900.).contains(&c.x) && (350. ..530.).contains(&c.y)); } }
        assert!(walked && napped);
        let mut still = Room::new(cats(5), true); let at: Vec<_> = still.cats.iter().map(|c| c.x).collect();
        for _ in 0..60 * 120 { still.tick(1. / 60.); }
        assert_eq!(still.cats.iter().map(|c| c.x).collect::<Vec<_>>(), at, "less motion: nobody strolls");
    }
    #[test] fn the_cats_are_the_bots_with_this_one_first() {
        let d = json!({"bot":{"kind":"bot","id":"b2","tab":"settings","name":"Moss","look":9,"color":"#6fd3a0"},"bots":[{"id":"h1|b1","name":"Bub","look":3,"color":"","uber":true},{"id":"h1|b2","name":"Moss","look":9,"color":"#6fd3a0"},{"id":"h1|b3","name":"Pixel","look":20,"color":""}]});
        assert_eq!(who(&d).iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), ["Moss", "Bub", "Pixel"]); assert_eq!(who(&d)[0].color, "#6fd3a0");
        assert_eq!(who(&json!({"bot":{"id":"b9","name":"Solo"}})).len(), 1, "a bot the list lacks is still in its own room");
        assert!(stays(&d, "b2") && !stays(&d, "b1") && !stays(&json!({"bot":{"kind":"bot","id":"b2","tab":"memory"}}), "b2") && !stays(&Value::Null, "b2"));
    }

    #[cfg(target_os = "linux")] #[test] fn the_paw_opens_a_room_that_is_petted_drawn_and_let_go() {
        let tmp = crate::tmp::dir("cat-lounge-home");
        let o = crate::screens::size_matrix::child("screens::catlounge::tests::lounge_in_a_window", &tmp).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[cfg(target_os = "linux")] #[test] #[ignore = "opens a window: the_paw_opens_a_room_that_is_petted_drawn_and_let_go runs it in a home of its own"]
    fn lounge_in_a_window() {
        gpui::enable_headless_windows(); art::enable_rects();
        let token = crate::tmp::dir("cat-lounge").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = crate::screens::text_bounds::test_app(w, cx, token); (a.pair, a.usable, a.sidebar_open) = (None, true, true); a
            })).unwrap();
            cx.spawn(async move |cx| {
                let any: AnyWindowHandle = window.into();
                let frame = |cx: &mut AsyncApp| any.update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                let click = |cx: &mut AsyncApp, id: &str| {
                    let r = *art::ctl_rects().get(id).unwrap_or_else(|| panic!("{id} is drawn: {:?}", art::ctl_rects().keys()));
                    any.update(cx, |_, w, cx| { let s = w.scale_factor(); let position = point(px((r[0] + r[2] / 2.) / s), px((r[1] + r[3] / 2.) / s));
                        w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, ..Default::default() }), cx);
                        w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { position, button: MouseButton::Left, click_count: 1, ..Default::default() }), cx);
                        w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { position, button: MouseButton::Left, click_count: 1, ..Default::default() }), cx); }).unwrap();
                };
                for n in [1usize, 2, 7, 12, 40] {
                    window.update(cx, |a, _, cx| {
                        let bots: Vec<Value> = (0..n).map(|i| json!({"id":format!("h1|b{i}"),"name":format!("Cat {i}"),"look":i * 5 % 72,"color":if i % 3 == 1 { "#6fb3f2" } else { "" },"uber":i == 0,"mood":"idle"})).collect();
                        a.data = json!({"projects":[],"bots":bots,"bot":{"kind":"bot","id":"b0","name":"Cat 0","look":0,"color":"","tab":"settings","tabs":[{"id":"chat","label":"Chat"},{"id":"settings","label":"Settings"}],"persona":"","created":"today"}});
                        cx.notify();
                    }).unwrap();
                    frame(cx); frame(cx);
                    assert!(window.update(cx, |a, _, _| a.screens.lounge.is_none()).unwrap());
                    // at the foot of the pane, however little is above it
                    let foot = { let r = art::ctl_rects()["ui:Secret"]; let s = any.update(cx, |_, w, _| w.scale_factor()).unwrap(); (r[1] + r[3]) / s };
                    assert!(foot > 850. && foot <= 900., "the paw ends at {foot} of 900");
                    click(cx, "ui:Secret"); frame(cx);
                    let room = window.update(cx, |a, _, _| a.screens.lounge.clone()).unwrap().expect("the paw opens it");
                    assert_eq!(room.read_with(cx, |l, _| (l.room.cats.len(), l.rigs.iter().all(|r| r.iter().all(Option::is_some)))).unwrap(), (n, true));
                    // the hand goes to and fro over the first cat, through the window's own events
                    for k in 0..40 {
                        any.update(cx, |_, w, cx| {
                            let l = room.read(cx); let v = View::of(l.area.get()); let c = &l.room.cats[0]; let position = v.p(c.x + (k as f32 * 0.6).sin() * l.room.size * 0.3, c.y - l.room.size * 0.4);
                            w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, ..Default::default() }), cx);
                        }).unwrap();
                        cx.background_executor().timer(std::time::Duration::from_millis(8)).await; frame(cx);
                    }
                    let (joy, pets, hearts) = room.read_with(cx, |l, _| (l.room.cats[0].joy, l.room.pets, l.room.hearts.len())).unwrap();
                    assert!(joy > HAPPY && pets > 0 && hearts > 0, "{n} cats: joy {joy}, {pets} pets, {hearts} hearts");
                    // out by Escape, by Back, or by another tab: nothing is kept, so nothing asks for a frame
                    let gone = room.downgrade(); drop(room);
                    match n { 1 => window.update(cx, |a, w, cx| a.close_popup(&crate::ClosePopup, w, cx)).unwrap(), 2 => click(cx, "ui:Lounge back"), _ => window.update(cx, |a, _, cx| { a.data["bot"]["tab"] = json!("status"); cx.notify(); }).unwrap() }
                    frame(cx); frame(cx);
                    assert!(window.update(cx, |a, _, _| a.screens.lounge.is_none()).unwrap(), "{n}: left"); assert!(gone.upgrade().is_none(), "{n}: the room is dropped");
                    if n <= 2 { assert_eq!(window.update(cx, |a, _, _| a.data["bot"]["tab"].clone()).unwrap(), "settings", "back in Settings"); }
                }
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
    }
}
