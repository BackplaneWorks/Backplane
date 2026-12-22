//! Read-only adapter for saved boards. No live IPC or board writer in this crate.
use super::*;
use bp_kicad_core::{
    board::prop,
    sexpr::{forms, parse, Sx},
};
use std::f64::consts::TAU;

fn num(x: &Sx, i: usize) -> Result<f64, String> {
    x.arg(i)
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("invalid {} argument {i}", x.name()))
}
fn point(x: &Sx) -> Result<P, String> {
    Ok(P(num(x, 0)?, num(x, 1)?))
}
fn polygon(x: &Sx) -> Result<Vec<P>, String> {
    let pts = x
        .get("pts")
        .args()
        .iter()
        .map(|p| {
            if p.name() == "xy" {
                point(p)
            } else {
                Err("unsupported polygon segment".into())
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if pts.len() < 3 {
        return Err("short polygon".into());
    }
    Ok(pts)
}
// Chord error <= 0.005 mm. Reserve that distance on both convex and concave arcs.
fn curve(c: P, a: P, sweep: f64) -> Vec<P> {
    let n = (sweep.abs() * (a.dist(c) / 0.04).sqrt()).ceil().max(4.) as usize;
    (0..=n)
        .map(|i| c + (a - c).rotate((-sweep * i as f64 / n as f64).to_degrees()))
        .collect()
}
fn shape(x: &Sx) -> Result<(Vec<P>, bool), String> {
    match x.name().split_once('_').map(|t| t.1) {
        Some("poly") => Ok((polygon(x)?, true)),
        Some("circle") => Ok((
            curve(point(x.get("center"))?, point(x.get("end"))?, TAU),
            false,
        )),
        Some("rect") => Ok((
            Rect::new(point(x.get("start"))?, point(x.get("end"))?)
                .corners()
                .to_vec(),
            true,
        )),
        Some("line") => Ok((vec![point(x.get("start"))?, point(x.get("end"))?], false)),
        Some("arc") => {
            let a = point(x.get("start"))?;
            let u = point(x.get("mid"))? - a;
            let v = point(x.get("end"))? - a;
            let det = 2. * (u.0 * v.1 - u.1 * v.0);
            if det.abs() < 1e-12 {
                return Err("degenerate arc".into());
            }
            let c = a + P(u.sq() * v.1 - v.sq() * u.1, v.sq() * u.0 - u.sq() * v.0) * (1. / det);
            let angle = |p: P| (p.1 - c.1).atan2(p.0 - c.0);
            let delta = (angle(a + v) - angle(a)).rem_euclid(TAU);
            Ok((
                curve(c, a, if det > 0. { delta } else { delta - TAU }),
                false,
            ))
        }
        _ => Err(format!("unsupported geometry {}", x.name())),
    }
}
fn keepouts(f: &Sx, angle: f64) -> Result<Vec<Obstacle>, String> {
    let mut out = vec![];
    for z in f.all("zone") {
        let k = z.get("keepout");
        if k.attr("footprints") != "not_allowed" && k.attr("pads") != "not_allowed" {
            continue;
        }
        let mut mask = 0;
        for layer in z
            .get("layers")
            .args()
            .iter()
            .map(Sx::text)
            .chain([z.attr("layer")])
        {
            mask |= match layer {
                "F.Cu" => 1,
                "B.Cu" => 2,
                "*.Cu" | "F&B.Cu" => 3,
                _ => 0,
            };
        }
        for poly in z.all("polygon") {
            let r = Rect::bounds(polygon(poly)?.into_iter().map(|p| p.rotate(angle))).unwrap();
            out.push(Obstacle { mask, r });
        }
    }
    Ok(out)
}

fn footprint(f: &Sx) -> Result<Part, String> {
    let name = prop(f, "Reference").to_owned();
    let t = f.get("transform");
    let (xy, angle) = if t.name() == "transform" {
        if t.get("scale").name() == "scale" && point(t.get("scale"))? != P(1., 1.) {
            return Err(format!("scaled {name}"));
        }
        (point(t.get("translate"))?, num(t.get("rotate"), 0)?)
    } else {
        let a = f.get("at");
        (point(a)?, if a.arg(2).is_empty() { 0. } else { num(a, 2)? })
    };
    let side = match f.attr("layer") {
        "F.Cu" => 1,
        "B.Cu" => 2,
        _ => return Err(format!("invalid side {name}")),
    };
    let mut mask = side;
    let mut points = vec![];
    let mut round = false;
    for g in f.args() {
        if g.attr("layer") == "Edge.Cuts" {
            return Err(format!("footprint edge on {name}"));
        }
        if !g.attr("layer").ends_with(".CrtYd") {
            continue;
        }
        mask |= if g.attr("layer") == "B.CrtYd" { 2 } else { 1 };
        round |= matches!(g.name(), "fp_arc" | "fp_circle");
        points.extend(shape(g)?.0.into_iter().map(|p| p.rotate(angle)));
    }
    let fallback = points.is_empty();
    let mut pads = vec![];
    let mut keepouts = keepouts(f, angle)?;
    for p in f.all("pad") {
        let at = p.get("at");
        let offset = point(at)?.rotate(angle);
        let deg = if at.arg(2).is_empty() {
            0.
        } else {
            num(at, 2)?
        };
        let half = point(p.get("size"))? * 0.5;
        let center = offset
            + if p.get("offset").name() == "offset" {
                point(p.get("offset"))?.rotate(deg)
            } else {
                P::default()
            };
        let corners = Rect(half * (-1.), half)
            .corners()
            .map(|p| center + p.rotate(deg));
        points.extend(corners);
        if p.arg(1).contains("thru_hole") && mask != 3 {
            keepouts.push(Obstacle {
                mask: 3 - side,
                r: Rect::bounds(corners.into_iter()).unwrap().grow(0.1),
            });
        }
        let net = p.get("net");
        pads.push(Pad {
            id: p.arg(0).to_owned(),
            net: if net.arg(1).is_empty() {
                net.arg(0)
            } else {
                net.arg(1)
            }
            .to_owned(),
            offset,
        });
    }
    let rect = Rect::bounds(points.into_iter())
        .ok_or_else(|| format!("no pad or courtyard for {name}"))?
        .grow(if fallback {
            0.15
        } else if round {
            0.005
        } else {
            0.
        });
    let fixed = f.attr("locked") == "yes" || f.args().iter().any(|v| v.text() == "locked");
    Ok(Part {
        uuid: f.attr("uuid").to_owned(),
        name,
        side,
        mask,
        rect,
        xy,
        angle,
        pads,
        fallback,
        fixed,
        keepouts,
        power: false,
        zone: None,
        anchor: None,
        nets: vec![],
        rules: vec![],
    })
}

pub fn read(bytes: &[u8], spec: Spec) -> Result<Board, String> {
    let mut edges = vec![];
    let mut margin = 0.;
    let mut parts = vec![];
    let mut obstacles = vec![];
    let mut copper = Map::new();
    for form in forms(bytes).ok_or("incomplete file")? {
        // Track artwork too. Net-assigned polygons can short new placements
        // even after the usual track and via rip-up.
        for kind in ["segment", "via", "arc"] {
            if form
                .strip_prefix(b"(")
                .and_then(|t| t.strip_prefix(kind.as_bytes()))
                .and_then(|t| t.first())
                .is_some_and(u8::is_ascii_whitespace)
            {
                *copper.entry(kind.to_owned()).or_default() += 1;
            }
        }
        if ![b"(footprint" as &[u8], b"(gr_", b"(zone"]
            .iter()
            .any(|prefix| form.starts_with(prefix))
        {
            continue;
        }
        let x = parse(form);
        if x.name().starts_with("gr_") && x.attr("layer").ends_with(".Cu") {
            *copper.entry(x.name().to_owned()).or_default() += 1;
        }
        match x.name() {
            "footprint" => parts.push(footprint(&x)?),
            "zone" => {
                if x.get("keepout").name() != "keepout" {
                    *copper.entry("zone".to_owned()).or_default() += 1;
                }
                obstacles.extend(keepouts(&x, 0.)?)
            }
            "gr_text" | "gr_text_box" => (),
            _ if x.attr("layer") == "Edge.Cuts" => {
                let (mut pts, closed) = shape(&x)?;
                if matches!(x.name(), "gr_arc" | "gr_circle") {
                    margin = 0.005
                }
                if closed {
                    pts.push(pts[0])
                }
                edges.extend(pts.windows(2).map(|w| Line(w[0], w[1])));
            }
            _ => (),
        }
    }
    parts.sort_by(|a, b| a.name.cmp(&b.name));
    let mut board = Board::compile(parts, Outline::new(edges, margin)?, obstacles, spec)?;
    board.ignored_copper = copper;
    Ok(board)
}
