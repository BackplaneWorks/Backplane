//! Rectangle queries only on a plot already subscribed to by this socket.
//! Decode the same delta streams as Plot.swift, outside the plot actor lock.
use super::{json, plot, plotgen, HashMap, Plots, Value};
use std::collections::BTreeSet;
type Reply = Result<Value, &'static str>;
type Rect = [f64; 4];
type Point = [f64; 2];
const LIMIT: usize = 2048;

pub(super) async fn query(plots: &Plots, client: u64, key: &str, mech: bool, p: &Value) -> Reply {
    let mut rect = [0.; 4];
    for (v, k) in rect.iter_mut().zip(["min_x", "min_y", "max_x", "max_y"]) {
        *v = p[k]
            .as_f64()
            .filter(|x| x.is_finite() && x.abs() < 1e9)
            .ok_or("Invalid selection")?;
    }
    if rect[0] > rect[2] || rect[1] > rect[3] {
        return Err("Inverted selection");
    }
    let layers = match p.get("layer_bits") {
        None => u32::MAX,
        Some(v) => v
            .as_u64()
            .and_then(|n| n.try_into().ok())
            .ok_or("Invalid layer mask")?,
    };
    let mut matrix = [0.; 16];
    if mech {
        let m = p["camera_pose"]
            .as_array()
            .filter(|m| m.len() == 16)
            .ok_or("Missing camera matrix")?;
        for (x, v) in matrix.iter_mut().zip(m) {
            *x = v
                .as_f64()
                .filter(|v| v.is_finite() && v.abs() < 1e20)
                .ok_or("Invalid matrix")?
        }
        if matrix.iter().skip(3).step_by(4).all(|&x| x == 0.) {
            return Err("Invalid projection");
        }
    }
    let (drawing, index, sheet, generation) = {
        let st = plots.st.lock().unwrap();
        let sub = st
            .subs
            .get(&client)
            .and_then(|s| s.iter().find(|s| s.key == key))
            .ok_or("Watch this view first")?;
        let src = st.srcs.get(key).ok_or("No source")?;
        if sub.late
            || p.get("plot_id")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| u64::from_str_radix(v.as_str()?, 16).ok())
                })
                .is_some_and(|id| id != sub.plot_id)
        {
            return Err("View changed");
        }
        let sheet = if src.kind == 1 {
            std::path::Path::new(&src.file)
                .strip_prefix(&src.root)
                .ok()
                .map(|s| s.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default()
        } else {
            String::new()
        };
        (
            src.plot.clone().ok_or("View loading")?,
            plots.index(&st, key),
            sheet,
            src.read_gen,
        )
    };
    let _permit = plots.readers.acquire().await.map_err(|_| "Viewer closed")?;
    let original = drawing.clone();
    let result = tokio::task::spawn_blocking(move || {
        if mech {
            return mesh(drawing.solid.as_ref().ok_or("No mesh")?, matrix, rect);
        }
        if drawing.solid.is_some() {
            return Err("Expected a drawing");
        }
        drawing_hits(&drawing.cs, &index.text(), rect, layers, &sheet)
    })
    .await
    .map_err(|_| "Selection failed")?;
    // An intervening save can replace both geometry and the on-disk info
    // index while a heavy query is running. Never pair two revisions.
    let st = plots.st.lock().unwrap();
    if !st.srcs.get(key).is_some_and(|s| {
        s.read_gen == generation
            && s.plot
                .as_ref()
                .is_some_and(|p| std::sync::Arc::ptr_eq(&original, p))
    }) {
        return Err("View changed");
    }
    result
}

struct Stream<'a>(&'a [u8]);
impl Stream<'_> {
    fn next(&mut self) -> Result<u32, &'static str> {
        let mut z = 0;
        for shift in (0..32).step_by(7) {
            let (&b, rest) = self.0.split_first().ok_or("Incomplete geometry")?;
            self.0 = rest;
            z |= ((b & 127) as u32) << shift;
            if b < 128 {
                return Ok(z);
            }
        }
        Err("Invalid geometry")
    }
    fn point<const N: usize>(&mut self, prev: &mut [i32; N]) -> Result<[i32; N], &'static str> {
        for x in prev.iter_mut() {
            let z = self.next()?;
            *x = x.wrapping_add(((z >> 1) as i32) ^ -((z & 1) as i32))
        }
        Ok(*prev)
    }
}

fn extent(points: &[Point], radius: f64) -> Rect {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in points {
        for i in 0..2 {
            b[i] = b[i].min(p[i] - radius);
            b[i + 2] = b[i + 2].max(p[i] + radius);
        }
    }
    b
}

// Exact segment vs rounded rectangle (a stroked segment has circular caps).
fn stroke(a: Point, b: Point, r: f64, q: Rect) -> bool {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len = d[0] * d[0] + d[1] * d[1];
    for p in [a, b] {
        if (p[0] - p[0].clamp(q[0], q[2])).powi(2) + (p[1] - p[1].clamp(q[1], q[3])).powi(2)
            <= r * r
        {
            return true;
        }
    }
    if len == 0. {
        return false;
    }
    for i in 0..2 {
        for x in [q[i], q[i + 2]] {
            let t = (x - a[i]) / d[i];
            if (0.0..=1.).contains(&t) && (q[1 - i]..=q[3 - i]).contains(&(a[1 - i] + t * d[1 - i]))
            {
                return true;
            }
        }
    }
    for x in [q[0], q[2]] {
        for y in [q[1], q[3]] {
            let t = (((x - a[0]) * d[0] + (y - a[1]) * d[1]) / len).clamp(0., 1.);
            if (x - a[0] - t * d[0]).powi(2) + (y - a[1] - t * d[1]).powi(2) <= r * r {
                return true;
            }
        }
    }
    false
}
fn intersects(pts: &[Point], fill: bool, r: f64, q: Rect) -> bool {
    let Some(&last) = pts.last() else {
        return false;
    };
    let mut a = if fill { last } else { pts[0] };
    let mut winding = 0;
    for &b in pts {
        if stroke(a, b, r, q) {
            return true;
        }
        if fill
            && (a[1] > q[1]) != (b[1] > q[1])
            && q[0] < a[0] + (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1])
        {
            winding += if b[1] > a[1] { 1 } else { -1 };
        }
        a = b;
    }
    winding != 0
}
fn drawing_hits(chunks: &[plot::Chunk], text: &str, rect: Rect, layers: u32, sheet: &str) -> Reply {
    let q = rect.map(|x| x * 1000.);
    let infos: HashMap<_, _> = plotgen::info_all(text)
        .into_iter()
        .map(|(s, i, t)| ((s, i), t))
        .collect();
    let mut hits = vec![];
    let mut matches = BTreeSet::new();
    let [mut refs, mut nets, mut pins, mut tracks, mut vias, mut symbols, mut labels] =
        std::array::from_fn(|_| BTreeSet::<String>::new());
    let mut truncated = false;
    let mut pts = vec![];
    let mut remaining = 512 * 1024;
    'chunks: for (at, c) in chunks.iter().enumerate() {
        if c.layer < 32 && layers & (1 << c.layer) == 0 {
            continue;
        }
        let mut stream = Stream(&c.d);
        let mut prev = [0; 2];
        let r = if c.mode == 0 {
            0.
        } else {
            c.width as f64 * 0.5
        };
        let mut piece = 0;
        while !stream.0.is_empty() {
            let idx = stream.next()? as usize;
            let count = if c.mode == 2 { 1 } else { stream.next()? };
            pts.clear();
            for _ in 0..count {
                pts.push(stream.point(&mut prev)?.map(f64::from))
            }
            piece += 1;
            let b = extent(&pts, r);
            if b[0] > q[2]
                || b[1] > q[3]
                || b[2] < q[0]
                || b[3] < q[1]
                || !intersects(&pts, c.mode == 0, r, q)
            {
                continue;
            }
            let info = infos.get(&(c.sig, idx)).copied().unwrap_or("");
            if hits.len() >= LIMIT || info.len() > remaining {
                truncated = true;
                break 'chunks;
            }
            remaining -= info.len();
            let head = info.split(';').next().unwrap_or("");
            let field = |k| plotgen::field(info, k).filter(|s| !s.is_empty());
            if let Some(v) = field("ref").or_else(|| field("symbol")) {
                refs.insert(v.into());
                if head == "symbol" || field("symbol").is_some() {
                    symbols.insert(v.into());
                }
            }
            if let Some(v) = field("net") {
                nets.insert(v.into());
            }
            if let Some((rf, pin)) = plotgen::pin_of(info) {
                pins.insert(format!("{rf}.{pin}"));
            }
            if head.ends_with("label") {
                if let Some(v) = field("text") {
                    labels.insert(v.into());
                    nets.insert(v.into());
                }
            }
            let id = format!("{at}:{}", piece - 1);
            // A via's annulus and drill have distinct plot pieces, but
            // are a single edit target at the same centre.
            let mm = |[x, y]: Point| format!("({:.3},{:.3})", x / 1000., y / 1000.);
            if head == "track" || head == "wire" {
                let middle = if pts.len() > 2 {
                    format!(" via {}", mm(pts[pts.len() / 2]))
                } else {
                    String::new()
                };
                tracks.insert(format!(
                    "{}{} to {} mm {info}",
                    mm(pts[0]),
                    middle,
                    mm(pts[pts.len() - 1])
                ));
            }
            if head == "via" {
                vias.insert(format!("{} mm {info}", mm(pts[0])));
            }
            matches.insert([at, idx]);
            hits.push(json!({"at":at,"idx":idx,"piece":piece-1,"id":id,"layer":c.layer,"info":info,"bounds_mm":b.map(|v|v/1000.)}));
        }
    }
    Ok(
        json!({"matches":matches,"hits":hits,"bounds_mm":rect,"sheet_path":sheet,"refs":refs,"nets":nets,"pins":pins,"symbols":symbols,"labels":labels,"tracks":tracks,"vias":vias,"truncated":truncated}),
    )
}

// Clip in homogeneous space, including Metal's 0 <= z <= w. Crossing
// triangles count even if every vertex is outside the marquee.
fn through(tri: [[f32; 3]; 3], m: &[f64; 16], q: Rect) -> bool {
    let mut poly = [[0.; 4]; 12];
    for (i, [x, y, z]) in tri.into_iter().enumerate() {
        poly[i] = std::array::from_fn(|j| {
            m[j] * x as f64 + m[j + 4] * y as f64 + m[j + 8] * z as f64 + m[j + 12]
        });
    }
    let mut n = 3;
    for plane in 0..6 {
        let dist = |[x, y, z, w]: [f64; 4]| match plane {
            0 => x - q[0] * w,
            1 => q[2] * w - x,
            2 => y - q[1] * w,
            3 => q[3] * w - y,
            4 => z,
            _ => w - z,
        };
        let mut out = [[0.; 4]; 12];
        let mut count = 0;
        let mut a = poly[n - 1];
        for &b in &poly[..n] {
            let (u, v) = (dist(a), dist(b));
            if (u >= 0.) != (v >= 0.) {
                out[count] = std::array::from_fn(|j| a[j] + (b[j] - a[j]) * (u / (u - v)));
                count += 1;
            }
            if v >= 0. {
                out[count] = b;
                count += 1
            }
            a = b;
        }
        if count == 0 {
            return false;
        }
        poly = out;
        n = count;
    }
    poly[..n].iter().any(|p| p[3] > 0.)
}

fn root(parents: &mut [usize], mut i: usize) -> usize {
    while parents[i] != i {
        parents[i] = parents[parents[i]];
        i = parents[i]
    }
    i
}
#[derive(Default)]
struct Component {
    count: usize,
    sum: [f64; 3],
    color: u32,
    hit: bool,
}
fn mesh(s: &plot::Solid, m: [f64; 16], q: Rect) -> Reply {
    let n = s.n as usize;
    if n > (64 << 20) / 84 {
        return Err("Model exceeds phone limit");
    }
    // Match PlotMesh.extractBodies before it repacks triangles. The original
    // triangle order is also the only order in which the face runs are valid.
    let bodies = n <= 200_000;
    let mut parents: Vec<_> = (0..if bodies { n } else { 0 }).collect();
    let mut owners = HashMap::new();
    let mut triangles = vec![];
    let mut faces = BTreeSet::new();
    let (mut verts, mut runs) = (Stream(&s.d), Stream(&s.faces));
    let (mut color, mut prev, mut end, mut face) = (0, [0; 3], 0, 0usize);
    let mut truncated = !bodies && s.faces.is_empty();
    for i in 0..n {
        color ^= verts.next()?;
        let rgb = color & 0xffffff;
        let mut tri = [[0f32; 3]; 3];
        for p in &mut tri {
            *p = verts.point(&mut prev)?.map(|x| x as f32 * 10.);
            if bodies {
                let owner = *owners.entry((p.map(|x| x as i32), rgb)).or_insert(i);
                let a = root(&mut parents, owner);
                let b = root(&mut parents, i);
                parents[b] = a;
            }
        }
        if i == end && !runs.0.is_empty() {
            end += runs.next()? as usize;
            face += 1;
        }
        let hit = through(tri, &m, q);
        if hit && i < end {
            if faces.len() < LIMIT || faces.contains(&(face - 1)) {
                faces.insert(face - 1);
            } else {
                truncated = true;
            }
        }
        if bodies {
            triangles.push((tri, rgb, hit));
        }
    }
    let mut groups = std::collections::BTreeMap::<usize, Component>::new();
    for (i, (tri, color, hit)) in triangles.into_iter().enumerate() {
        let g = groups.entry(root(&mut parents, i)).or_default();
        g.hit |= hit;
        g.color = color;
        g.count += 1;
        for j in 0..3 {
            g.sum[j] += (tri[0][j] + tri[1][j] + tri[2][j]) as f64 / 3.;
        }
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by(|a, b| {
        b.count.cmp(&a.count).then_with(|| {
            for j in 0..3 {
                let d = a.sum[j] / a.count as f64 - b.sum[j] / b.count as f64;
                if d.abs() > 1. {
                    return d.total_cmp(&0.);
                }
            }
            a.color.cmp(&b.color)
        })
    });
    let ids: BTreeSet<_> = groups
        .iter()
        .enumerate()
        .filter_map(|(i, g)| g.hit.then_some(i.min(23)))
        .collect();
    Ok(
        json!({"hit_bodies":ids,"hit_faces":faces,"truncated":truncated,"mesh_id":format!("{:016x}",plot::mesh_id(&s.d))}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_window_crossing_caps_and_concavity() {
        let q = [0., 0., 1., 1.];
        assert!(!stroke([-1., 1.], [1., -1.5], 0.1, q));
        assert!(stroke([-2., 0.5], [2., 0.5], 0., q));
        assert!(!stroke([-1., -1.], [-1., -1.], 1.1, q));
        assert!(stroke([-1., -1.], [-1., -1.], 1.5, q));
        let l = [
            [-2., -2.],
            [2., -2.],
            [2., -1.],
            [-1., -1.],
            [-1., 2.],
            [-2., 2.],
        ];
        assert!(!intersects(&l, true, 0., q));
        assert!(intersects(&l, true, 0., [-1.8, 0., -1.2, 1.]));
    }
    #[test]
    fn labels_pins_and_repeated_info_are_resolved_by_index() {
        let c = plot::Chunk {
            sig: 8,
            layer: 4,
            color: 0,
            alpha: 255,
            mode: 2,
            width: 20,
            d: vec![0, 0, 0, 1, 2, 2, 0, 2, 2],
            info: String::new(),
        };
        let info = "pin 7;symbol=U3A\0global label;text=VDD\0";
        let r = drawing_hits(
            &[c],
            &format!("8 {} {info}\n", info.chars().count()),
            [-1., -1., 1., 1.],
            16,
            "logic.kicad_sch",
        )
        .unwrap();
        assert_eq!(r["refs"], json!(["U3A"]));
        assert_eq!(r["pins"], json!(["U3.7"]));
        assert_eq!(r["symbols"], json!(["U3A"]));
        assert_eq!(r["labels"], json!(["VDD"]));
        assert_eq!(r["hits"][2]["idx"], 0);
        assert_eq!(r["hits"][2]["piece"], 2);
        assert_eq!(r["matches"], json!([[0, 0], [0, 1]]));
        assert_eq!(r["sheet_path"], "logic.kicad_sch");
    }
    const ID: [f64; 16] = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    #[test]
    fn frustum_clips_crossings_and_rejects_behind_camera() {
        let q = [-0.1, -0.1, 0.1, 0.1];
        let tri = [[-1., -1., 0.5], [1., -1., 0.5], [0., 1., 0.5]];
        assert!(through(tri, &ID, q));
        let mut m = ID;
        m[14] = -1.;
        assert!(!through(tri, &m, q));
        m[14] = 1.;
        assert!(!through(tri, &m, q));
        m[15] = -1.;
        assert!(!through(tri, &m, q));
    }
    #[test]
    fn mesh_hit_uses_original_face_order_and_sorted_body_order() {
        let s = plot::Solid {
            n: 2,
            b: [0; 6],
            d: vec![0, 8, 0, 0, 2, 0, 0, 1, 2, 0, 0, 15, 1, 0, 2, 0, 0, 1, 2, 0],
            faces: vec![1, 1],
            short: None,
            without: "",
        };
        let mut m = ID;
        m[0] = 0.01;
        m[5] = 0.01;
        let r = mesh(&s, m, [-0.5, -0.1, -0.3, 0.1]).unwrap();
        assert_eq!(r["hit_faces"], json!([1]));
        assert_eq!(r["hit_bodies"], json!([0]));
    }
}
