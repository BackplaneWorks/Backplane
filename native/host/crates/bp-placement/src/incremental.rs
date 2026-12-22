//! Per-start scratch. Trial moves only write staging buffers, so rejecting a
//! proposal requires no undo, even when several moved parts share nets.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Cells {
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
}

#[derive(Clone)]
struct Grid {
    origin: P,
    scale: f64,
    cols: usize,
    rows: usize,
    buckets: Vec<Vec<usize>>,
    seen: Vec<u32>,
    epoch: u32,
}

impl Grid {
    fn new(bounds: Rect, count: usize, pitch: f64) -> Self {
        // Clamp stray off-board input to the nearest perimeter cell. No
        // allocation depends on the distance to an unplaced component.
        let size = bounds.size();
        let scale = 1. / pitch.max(size.0.max(size.1) / 128.);
        let cols = (size.0 * scale) as usize + 1;
        let rows = (size.1 * scale) as usize + 1;
        Self {
            origin: bounds.0,
            scale,
            cols,
            rows,
            buckets: vec![vec![]; cols * rows],
            seen: vec![0; count],
            epoch: 0,
        }
    }
    #[inline]
    fn cells(&self, r: Rect) -> Cells {
        let a = (r.0 - self.origin) * self.scale;
        let b = (r.1 - self.origin) * self.scale;
        Cells {
            left: (a.0 as usize).min(self.cols - 1),
            right: (b.0 as usize).min(self.cols - 1),
            top: (a.1 as usize).min(self.rows - 1),
            bottom: (b.1 as usize).min(self.rows - 1),
        }
    }
    fn edit(&mut self, c: Cells, id: usize, insert: bool) {
        for y in c.top..=c.bottom {
            for x in c.left..=c.right {
                let bucket = &mut self.buckets[y * self.cols + x];
                if insert {
                    bucket.push(id)
                } else {
                    let at = bucket.iter().position(|&v| v == id).unwrap();
                    bucket.swap_remove(at);
                }
            }
        }
    }
    #[inline]
    fn any(&mut self, r: Rect, mut test: impl FnMut(usize) -> bool) -> bool {
        let c = self.cells(r);
        if c.left == c.right && c.top == c.bottom {
            return self.buckets[c.top * self.cols + c.left]
                .iter()
                .copied()
                .any(test);
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.seen.fill(0);
            self.epoch = 1;
        }
        for y in c.top..=c.bottom {
            for x in c.left..=c.right {
                for &i in &self.buckets[y * self.cols + x] {
                    if self.seen[i] != self.epoch {
                        self.seen[i] = self.epoch;
                        if test(i) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

// A fanout's four extreme coordinates and the runner-up from a DIFFERENT
// component. Removing one component, even one with many pads, is O(1).
#[derive(Clone, Copy)]
struct Extreme {
    first: (f64, usize),
    second: (f64, usize),
}
impl Extreme {
    fn add(&mut self, v: f64, i: usize) {
        if v > self.first.0 {
            if i != self.first.1 {
                self.second = self.first;
            }
            self.first = (v, i);
        } else if i != self.first.1 && v > self.second.0 {
            self.second = (v, i);
        }
    }
}
fn coords(p: P) -> [f64; 4] {
    [-p.0, p.0, -p.1, p.1]
}
#[derive(Clone)]
struct Fanout([Extreme; 4]);
impl Fanout {
    fn new(net: &Net, x: &[Pose]) -> Self {
        let empty = (f64::NEG_INFINITY, usize::MAX);
        let mut out = Self(
            [Extreme {
                first: empty,
                second: empty,
            }; 4],
        );
        for pin in &net.pins {
            for (e, v) in out.0.iter_mut().zip(coords(pin.at(x))) {
                e.add(v, pin.part)
            }
        }
        out
    }
    fn trial(&self, i: usize, pins: &[Pin], x: &[Pose]) -> f64 {
        let mut b = self.0.map(|e| {
            if e.first.1 == i {
                e.second.0
            } else {
                e.first.0
            }
        });
        for p in pins {
            for (a, v) in b.iter_mut().zip(coords(p.at(x))) {
                *a = a.max(v)
            }
        }
        (b[0] + b[1]) + (b[2] + b[3])
    }
    fn update(&mut self, i: usize, pins: &[Pin], net: &Net, x: &[Pose]) {
        // Only an accepted move retiring a cached extreme can require a
        // replacement from deeper in the ranking.
        if self.0.iter().any(|e| e.first.1 == i || e.second.1 == i) {
            *self = Self::new(net, x);
        } else {
            for pin in pins {
                for (e, v) in self.0.iter_mut().zip(coords(pin.at(x))) {
                    e.add(v, i)
                }
            }
        }
    }
}

#[derive(Clone)]
struct Body {
    rect: Rect,
    envelope: Rect,
    mask: u8,
}
impl Body {
    fn new(b: &Board, i: usize, u: Pose) -> Self {
        let p = &b.parts[i];
        let rect = p.rect.placed(u);
        let envelope = p.keepouts.iter().fold(rect, |r, k| r.union(k.r.placed(u)));
        Self {
            rect,
            envelope,
            mask: b.mask_at(i, u),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Incremental<'a> {
    b: &'a Board,
    bodies: Vec<Body>,
    boxes: Grid,
    lines: Grid,
    traces: Vec<Trace>,
    next: Vec<Trace>,
    fanouts: Vec<Option<Fanout>>,
    // Board::compile groups each net's pins by component.
    ranges: Vec<Vec<(usize, std::ops::Range<usize>)>>,
    changed: Vec<usize>,
    dirty: Vec<bool>,
    // Symmetric adjacency, with multiplicity for multi-edge intersections.
    partners: Vec<Vec<usize>>,
    pending: Vec<(usize, usize)>,
}

fn bounds(l: Line) -> Rect {
    Rect::new(l.0, l.1)
}

impl<'a> Incremental<'a> {
    pub(crate) fn boxes(b: &'a Board, x: &[Pose]) -> Self {
        let bodies: Vec<_> = x
            .iter()
            .enumerate()
            .map(|(i, &u)| Body::new(b, i, u))
            .collect();
        let mut boxes = Grid::new(b.outline.bounds, x.len(), 3.);
        for (i, a) in bodies.iter().enumerate() {
            boxes.edit(boxes.cells(a.envelope), i, true);
        }
        Self {
            b,
            bodies,
            boxes,
            lines: Grid::new(b.outline.bounds, 0, f64::INFINITY),
            traces: vec![],
            next: vec![],
            fanouts: vec![],
            ranges: vec![],
            changed: vec![],
            dirty: vec![],
            partners: vec![],
            pending: vec![],
        }
    }
    pub(crate) fn new(b: &'a Board, x: &[Pose]) -> Self {
        let mut s = Self::boxes(b, x);
        let n = b.nets.len();
        s.lines = Grid::new(b.outline.bounds, n * LIMIT, 4.);
        s.dirty = vec![false; n];
        s.partners = vec![vec![]; n];
        s.next = vec![Trace::default(); n];
        s.ranges = vec![vec![]; x.len()];
        for (k, net) in b.nets.iter().enumerate() {
            s.fanouts
                .push((net.pins.len() > LIMIT).then(|| Fanout::new(net, x)));
            if net.pins.len() > LIMIT {
                let mut start = 0;
                for pins in net.pins.chunk_by(|a, b| a.part == b.part) {
                    s.ranges[pins[0].part].push((k, start..start + pins.len()));
                    start += pins.len();
                }
            }
            let t = net.trace(x);
            for (j, &l) in t.links.iter().enumerate() {
                s.lines.any(bounds(l), |id| {
                    let m = id / LIMIT;
                    if m != k && l.crosses(s.traces[m].links[id % LIMIT]) {
                        s.partners[k].push(m);
                        s.partners[m].push(k);
                    }
                    false
                });
                s.lines.edit(s.lines.cells(bounds(l)), k * LIMIT + j, true);
            }
            s.traces.push(t);
        }
        s
    }
    pub(crate) fn update_box(&mut self, i: usize, u: Pose) {
        let body = Body::new(self.b, i, u);
        let old = self.boxes.cells(self.bodies[i].envelope);
        let new = self.boxes.cells(body.envelope);
        if old != new {
            self.boxes.edit(old, i, false);
            self.boxes.edit(new, i, true);
        }
        self.bodies[i] = body;
    }
    pub(crate) fn query(&mut self, r: Rect, mask: u8, mut f: impl FnMut(usize)) {
        self.boxes.any(r, |j| {
            let body = &self.bodies[j];
            if (body.mask & mask != 0 || !self.b.parts[j].keepouts.is_empty())
                && r.hits(body.envelope)
            {
                f(j)
            }
            false
        });
    }
    pub(crate) fn free(&mut self, i: usize, u: Pose, x: &[Pose], placed: Option<&[bool]>) -> bool {
        let b = self.b;
        let a = Body::new(b, i, u);
        let r = a.rect.grow(b.clearance);
        !self.boxes.any(a.envelope.grow(b.clearance), |j| {
            if i == j || placed.is_some_and(|p| !p[j]) {
                return false;
            }
            let t = &self.bodies[j];
            (a.mask & t.mask != 0 && r.hits(t.rect))
                || ((!b.parts[i].keepouts.is_empty() || !b.parts[j].keepouts.is_empty())
                    && b.conflict(i, u, j, x[j]))
        })
    }
    pub(crate) fn overlap(&mut self, i: usize, u: Pose, x: &[Pose]) -> f64 {
        let b = self.b;
        let a = Body::new(b, i, u);
        let r = a.rect.grow(b.clearance);
        let mut cost = 0.;
        self.boxes.any(a.envelope.grow(b.clearance), |j| {
            if j == i {
                return false;
            }
            let t = &self.bodies[j];
            let d = r.penetration(t.rect);
            if a.mask & t.mask != 0 && d.0 > 0. && d.1 > 0. {
                cost += 0.1 + d.0.min(d.1) + d.0 * d.1;
            } else if (!b.parts[i].keepouts.is_empty() || !b.parts[j].keepouts.is_empty())
                && b.conflict(i, u, j, x[j])
            {
                cost += 1.;
            }
            false
        });
        cost
    }
    pub(crate) fn delta(&mut self, i: usize, x: &[Pose]) -> f64 {
        self.delta_many(&[i], x)
    }
    pub(crate) fn delta_many(&mut self, moved: &[usize], x: &[Pose]) -> f64 {
        self.delta_bounded(moved, x, f64::INFINITY)
    }
    /// A proposal over the acceptance limit can be discarded before visiting
    /// the crossing grid. Only a finite result can be passed to accept_many.
    pub(crate) fn delta_bounded(&mut self, moved: &[usize], x: &[Pose], limit: f64) -> f64 {
        for k in self.changed.drain(..) {
            self.dirty[k] = false;
        }
        self.pending.clear();
        let mut wire = 0.;
        let mut crossings = 0isize;
        for &i in moved {
            for &k in &self.b.parts[i].nets {
                if self.dirty[k] {
                    continue;
                }
                let net = &self.b.nets[k];
                if let (Some(f), [_]) = (&self.fanouts[k], moved) {
                    let range = &self.ranges[i].iter().find(|r| r.0 == k).unwrap().1;
                    self.next[k].length = f.trial(i, &net.pins[range.clone()], x);
                } else {
                    net.fill_trace(x, &mut self.next[k]);
                }
                wire += self.next[k].cost(net) - self.traces[k].cost(net);
                // Edges of the old crossing graph disappear exactly once.
                for &m in &self.partners[k] {
                    if !self.dirty[m] {
                        crossings -= 1;
                    }
                }
                self.dirty[k] = true;
                self.changed.push(k);
            }
        }
        // No new crossing can decrease the objective. Base this bound on
        // the same integer crossing arithmetic as the final delta.
        for (at, &k) in self.changed.iter().enumerate() {
            if wire + 0.32 * (crossings + self.pending.len() as isize) as f64 > limit {
                return f64::INFINITY;
            }
            for &l in &self.next[k].links {
                self.lines.any(bounds(l), |id| {
                    let m = id / LIMIT;
                    if !self.dirty[m] && l.crosses(self.traces[m].links[id % LIMIT]) {
                        self.pending.push((k, m));
                    }
                    false
                });
            }
            // The spatial index still holds old links for all changed nets.
            for &m in &self.changed[..at] {
                for _ in 0..self.next[k].crossings(&self.next[m]) {
                    self.pending.push((k, m));
                }
            }
        }
        wire + 0.32 * (crossings + self.pending.len() as isize) as f64
    }
    pub(crate) fn accept(&mut self, i: usize, x: &[Pose]) {
        self.accept_many(&[i], x);
    }
    pub(crate) fn accept_many(&mut self, moved: &[usize], x: &[Pose]) {
        for &i in moved {
            self.update_box(i, x[i]);
            for (k, r) in &self.ranges[i] {
                let net = &self.b.nets[*k];
                self.fanouts[*k]
                    .as_mut()
                    .unwrap()
                    .update(i, &net.pins[r.clone()], net, x);
            }
        }
        for &k in &self.changed {
            while let Some(m) = self.partners[k].pop() {
                if !self.dirty[m] {
                    self.partners[m].retain(|&v| v != k);
                }
            }
            let old = &mut self.traces[k];
            let new = &mut self.next[k];
            for j in 0..old.links.len().max(new.links.len()) {
                let a = old.links.get(j).map(|&l| self.lines.cells(bounds(l)));
                let b = new.links.get(j).map(|&l| self.lines.cells(bounds(l)));
                if a != b {
                    if let Some(c) = a {
                        self.lines.edit(c, k * LIMIT + j, false)
                    }
                    if let Some(c) = b {
                        self.lines.edit(c, k * LIMIT + j, true)
                    }
                }
            }
            std::mem::swap(old, new);
        }
        for &(k, m) in &self.pending {
            self.partners[k].push(m);
            self.partners[m].push(k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flipped_keepout_crosses_grid_cells_and_blocks_only_its_layer() {
        let pcb = br#"(kicad_pcb
          (gr_rect (start 0 0)(end 40 40)(layer "Edge.Cuts"))
          (footprint "jack" (layer "F.Cu")(at 20 20)(property "Reference" "J1")
            (fp_rect (start -1 -1)(end 1 1)(layer "F.CrtYd"))
            (pad "1" thru_hole circle (at 0 0.5)(size 0.6 0.6)(net "V"))
            (zone (layer "F.Cu")(keepout (footprints not_allowed))
              (polygon (pts (xy -1 9)(xy 1 9)(xy 1 11)(xy -1 11)))))
          (footprint "cap" (layer "F.Cu")(at 10 10)(property "Reference" "C1")
            (fp_rect (start -0.2 -0.2)(end 0.2 0.2)(layer "F.CrtYd"))
            (pad "1" smd rect (at 0 0)(size 0.2 0.2)(net "V"))))"#;
        let b = read(pcb, Spec::default()).unwrap();
        let mut x = b.original();
        let mut idx = Incremental::new(&b, &x);
        for flip in [false, true, false] {
            x[1].flip = flip;
            idx.delta(1, &x);
            idx.accept(1, &x);
            for q in 0..4 {
                x[1].q = q;
                idx.delta(1, &x);
                idx.accept(1, &x);
                for back in [false, true] {
                    for (offset, blocked) in [
                        (P(0., 10.), back == flip),
                        (P(0., 0.5), true),
                        (P(0., -10.), false),
                    ] {
                        let u = Pose {
                            xy: x[1].at(offset),
                            q: 0,
                            flip: back,
                        };
                        assert_eq!(b.conflict(0, u, 1, x[1]), blocked);
                        assert_eq!(idx.free(0, u, &x, None), !blocked);
                        assert_eq!(idx.overlap(0, u, &x) > 0., blocked);
                        assert!(idx.free(0, u, &x, Some(&[true, false])));
                    }
                }
            }
        }
    }

    #[test]
    fn spatial_and_wire_deltas_match_brute_force() {
        let mut pcb =
            String::from("(kicad_pcb (gr_rect (start 0 0)(end 20 20)(layer \"Edge.Cuts\"))");
        for i in 0..24 {
            pcb.push_str(&format!(
                r#"(footprint "res" (layer "F.Cu")(at {} {})(property "Reference" "R{i}")
                (fp_rect (start -1 -0.5)(end 1 0.5)(layer "F.CrtYd"))
                (pad "1" smd rect (at -0.5 0)(size 0.4 0.4)(net "GND"))
                (pad "2" smd rect (at 0.5 0)(size 0.4 0.4)(net "V{}"))
                (pad "3" smd rect (at 0 0.4)(size 0.4 0.4)(net "D{}"))
                (pad "4" smd rect (at 0 -0.4)(size 0.4 0.4)(net "GND")))"#,
                i % 6 * 3,
                i / 6 * 4,
                i % 4,
                i % 12
            ));
        }
        pcb.push(')');
        let b = read(pcb.as_bytes(), Spec::default()).unwrap();
        let mut x = b.original();
        let mut idx = Incremental::new(&b, &x);
        let total = |x: &[Pose]| {
            let mut sum = 0.;
            let mut prior = Vec::new();
            for n in &b.nets {
                let t = n.trace(x);
                sum += t.cost(n);
                for p in &prior {
                    sum += 0.32 * t.crossings(p) as f64;
                }
                prior.push(t);
            }
            sum
        };
        for step in 0..512 {
            let i = step % 24;
            let mut y = x.clone();
            y[i].xy = P((step * 17 % 31) as f64 - 5., (step * 13 % 27) as f64 - 4.);
            y[i].q = (step / 7 % 4) as u8;
            y[i].flip = (step / 11) % 2 == 1;
            let expected = x
                .iter()
                .enumerate()
                .all(|(j, &p)| i == j || !b.conflict(i, y[i], j, p));
            assert_eq!(idx.free(i, y[i], &x, None), expected);
            let ids = [i, (i + 12) % 24];
            let moved = if step % 5 == 0 {
                y[ids[1]].xy = x[i].xy;
                y[ids[1]].flip = !x[ids[1]].flip;
                &ids[..]
            } else {
                &ids[..1]
            };
            let bound = idx.delta_bounded(moved, &y, 0.);
            let d = idx.delta_many(moved, &y);
            assert!(bound == d || (bound.is_infinite() && d > 0.));
            assert!((total(&y) - total(&x) - d).abs() < 1e-9, "step {step}");
            if step % 3 != 1 {
                idx.accept_many(moved, &y);
                x = y;
            }
        }
    }
}
