//! Recover rejected steps on the reachable boundary only after A* fails.
use super::*;
use serde_json::json;

pub(super) fn obstacle(b: &Board, i: usize, layer: usize) -> Value {
    let it = &b.items[i];
    let kind = match it.kind {
        Kind::Pad => "pad",
        Kind::Via => "via",
        Kind::Track => "track",
        Kind::Hole | Kind::LaserHole => "hole",
        Kind::Edge => "edge",
        Kind::KeepVias | Kind::KeepTracks => "keepout",
    };
    let mut row = json!({"kind":kind, "id":b.ids.get(i).map(|s| s.as_ref()).filter(|s| !s.is_empty()),
        "layer":b.layers[layer], "net":it.net});
    if it.kind == Kind::Pad {
        row["ref"] = json!(it.of.0);
        row["pad"] = json!(it.of.1);
    }
    row
}

pub(super) fn failure(
    b: &Board,
    net: &str,
    opts: &Opts,
    gr: &Grid,
    cost: &[f32],
    own: &[usize],
    roots: &[usize],
    estimate: impl Fn(P) -> f32,
    route: u64,
    no_start: bool,
    exhausted: bool,
) -> Value {
    let expired = || {
        opts.deadline
            .is_some_and(|d| std::time::Instant::now() >= d)
    };
    let n = gr.nx * gr.ny;
    let mut frontier = vec![false; gr.block.len()];
    let mut closest = f32::MAX;
    let mut at = Value::Null;
    let mut escaped = false;
    for (lc, states) in cost.chunks_exact(8).enumerate() {
        if lc % 4096 == 0 && expired() {
            return Value::Null;
        }
        if route & (1 << (lc / n)) == 0 {
            continue;
        }
        let id = gr.own[lc];
        let source = id != 0 && roots[id as usize - 1] == roots[0];
        if no_start {
            if !source {
                continue;
            }
            frontier[lc] = true;
        } else {
            if !states.iter().any(|v| *v < f32::MAX) {
                continue;
            }
            escaped |= !source;
            let c = lc % n;
            for (dx, dy) in DIRS {
                let x = (c % gr.nx) as i32 + dx;
                let y = (c / gr.nx) as i32 + dy;
                if x < 0 || x >= gr.nx as i32 || y < 0 || y >= gr.ny as i32 {
                    continue;
                }
                let j = lc - c + y as usize * gr.nx + x as usize;
                if gr.block[j] & TRACK != 0 {
                    frontier[j] = true;
                }
            }
        }
        let p = gr.at(lc % n);
        let d = estimate(p);
        if d < closest {
            closest = d;
            at = json!({"at":[p.0,p.1],"layer":b.layers[lc/n]});
        }
    }
    let clr = b.net_clearance(net);
    let mut hits = vec![];
    for (i, it) in b.items.iter().enumerate() {
        if i % 128 == 0 && expired() {
            return Value::Null;
        }
        if it.net == net || it.kind == Kind::KeepVias {
            continue;
        }
        let need = b.clr(clr, it) + opts.width / 2.;
        let (x0, y0, x1, y1) = gr.cells(it.shape.bbox(), need + gr.g);
        let mut best = f32::MAX;
        let mut hit = None;
        for l in 0..gr.nl {
            if it.layers & route & (1 << l) == 0 {
                continue;
            }
            for y in y0..=y1 {
                if y % 64 == 0 && expired() {
                    return Value::Null;
                }
                for x in x0..=x1 {
                    let c = y * gr.nx + x;
                    if !frontier[l * n + c] {
                        continue;
                    }
                    let p = gr.at(c);
                    let deficit = need - it.shape.dist_on(p, 1 << l);
                    let d = estimate(p);
                    if deficit > -0.75 * gr.g && d < best {
                        best = d;
                        hit = Some((l, p, deficit.max(0.)));
                    }
                }
            }
        }
        if let Some((l, p, deficit)) = hit {
            let mut row = obstacle(b, i, l);
            row["at"] = json!([p.0, p.1]);
            row["deficit_mm"] = json!(deficit);
            hits.push((best, row));
        }
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut seen = std::collections::HashSet::new();
    let blockers: Vec<_> = hits
        .into_iter()
        .map(|(_, row)| row)
        .filter(|r| r["id"].is_null() || seen.insert(r["id"].clone()))
        .take(3)
        .collect();
    let isolated =
        roots.iter().filter(|r| **r == roots[0]).count() == 1 && b.items[own[0]].kind == Kind::Pad;
    json!({"frontier":at,"blockers":blockers,"pad_escape_impossible":isolated && exhausted && !escaped && !at.is_null()})
}
