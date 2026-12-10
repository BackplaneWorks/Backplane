//! A board's model to the clients: the bare board at once (parse.rs, mesh.rs, in parallel), then each part model as it is ready, the
//! instances of a model in one frame (`plot::part_frame`), after a frame that starts them again (`plot::parts_frame`).
//!
//! Where a part stands is KiCad's own arithmetic (3d-viewer: BOARD_ADAPTER::GetFootprintMatrix, CalcModelMatrix), in its 3D space
//! (mm, x right, y UP, z up): T(x, -y, seat) Rz(angle) [Ry(pi) Rz(pi) on the back] T(offset) Rz(-rz) Ry(-ry) Rx(-rx) S(scale). The wire is
//! 10 um integers in board axes (y down): W = diag(100, -100, 100) from that space, so a model's mesh goes out as W v and its instance as
//! W M W^-1, which takes the mesh's integers to the board model's.
use super::{mesh, parse, Board, Footprint, Shape, Side, P2};
use super::super::{glb::Tri3, plot::Plot, solid};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// What the board's own model is, and what is needed to place its parts.
pub struct Made {
    pub plot: Plot,
    pub board: Board,
    /// the parts' seat on each side: the top of the front copper, the bottom of the back's (mm, z)
    pub seat: (f64, f64),
    pub layers: Vec<super::Layer>,
    /// parse and mesh, ms
    pub ms: (f64, f64),
}

/// A board file's model: a .kicad_pcb's (parse.rs), or an Altium .PcbDoc's (altium/board3d.rs, no KiCad needed; the part models it
/// carries are written into `models`, by content).
pub fn read_board(bytes: &[u8], models: &Path) -> Result<Board, String> {
    if crate::files::altium::is_cfb(bytes) { crate::files::altium::board3d::board(bytes, models) } else { parse::board(bytes) }
}
/// Footprints-only fast path for cached 3D board opens and prewarm: skips tracks, vias, zones, pads, and silkscreen for `.kicad_pcb`.
pub fn read_board_footprints(bytes: &[u8], models: &Path) -> Result<Board, String> {
    if crate::files::altium::is_cfb(bytes) { crate::files::altium::board3d::board(bytes, models) } else { parse::board_footprints(bytes) }
}
/// Where the part models a board carries are written out (the models cache's `embedded`).
fn models_dir() -> PathBuf { super::models::Cache::standard().embedded_dir() }

/// Read the optional companion `<board>.kicad_pcb.backplane.json` carrying rigid-flex board structure.
pub fn companion_bytes(board_path: &Path) -> Option<Vec<u8>> {
    let mut os = board_path.as_os_str().to_os_string();
    os.push(".backplane.json");
    std::fs::read(PathBuf::from(os)).ok()
}

/// The bare board straight from its file: parsed, every layer meshed, as the `solid` the clients draw.
pub fn board_model(bytes: &[u8]) -> Result<Made, String> { board_model_in(bytes, &models_dir()) }
/// `board_model`, a board's own models written into `models`.
pub fn board_model_in(bytes: &[u8], models: &Path) -> Result<Made, String> {
    board_model_with_meta_in(bytes, None, models)
}
/// `board_model_in`, optionally applying companion `<board>.kicad_pcb.backplane.json` rigid-flex regions.
pub fn board_model_with_meta_in(bytes: &[u8], meta: Option<&[u8]>, models: &Path) -> Result<Made, String> {
    let t = Instant::now();
    let mut board = read_board(bytes, models)?;
    if let Some(m) = meta { board.flex_regions = parse::parse_board_structure(m); }
    let parse_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let layers = mesh::layers_within(&board, board_budget(&board));
    let mesh_ms = t.elapsed().as_secs_f64() * 1000.0;
    let tris = super::glbw::tris(&layers);
    let seat = seat_of(&layers, &board);
    Ok(Made { plot: solid::plot(solid::of(&tris)), board, seat, layers, ms: (parse_ms, mesh_ms) })
}

/// The most triangles the board's own model may take: all a board needs, unless it has so many parts with models that they need the room
/// (a board's part models are drawn in the same budget, MOST_TRIS, and what does not fit is boxes).
pub fn board_budget(b: &Board) -> usize {
    let parts = b.footprints.iter().filter(|f| f.models.iter().any(|m| !m.hide && !m.path.trim().is_empty())).count();
    if parts > 150 { mesh::MOST_TRIS_WITH_PARTS } else { mesh::MOST_TRIS }
}
/// `board_model`, kept by the file's content in `dir` across restarts, worktrees and saved versions: the solid and the seat are read back
/// (Thunderscope: 1.7 s to mesh, a few ms to read 6 MB), and only the board's footprints are parsed to plan its parts. A model read back has no
/// `layers` (they make the board's own GLB, kept the first time: `want_layers` says one is needed and nothing is read back then).
pub fn board_model_kept(bytes: &[u8], dir: &Path, want_layers: bool) -> Result<Made, String> { board_model_kept_with_meta_in(bytes, None, dir, want_layers, &models_dir()) }
/// `board_model_kept`, optionally applying companion `<board>.kicad_pcb.backplane.json` rigid-flex regions.
pub fn board_model_kept_with_meta(bytes: &[u8], meta: Option<&[u8]>, dir: &Path, want_layers: bool) -> Result<Made, String> { board_model_kept_with_meta_in(bytes, meta, dir, want_layers, &models_dir()) }
/// `board_model_kept`, a board's own models written into `models`.
pub fn board_model_kept_in(bytes: &[u8], dir: &Path, want_layers: bool, models: &Path) -> Result<Made, String> {
    board_model_kept_with_meta_in(bytes, None, dir, want_layers, models)
}
/// `board_model_kept_in`, with optional companion rigid-flex metadata included in the cache key.
pub fn board_model_kept_with_meta_in(bytes: &[u8], meta: Option<&[u8]>, dir: &Path, want_layers: bool, models: &Path) -> Result<Made, String> {
    // an Altium board's model is the Altium reader's: its version is in the name, so a reader that draws more makes it again
    let reader = if crate::files::altium::is_cfb(bytes) { crate::files::altium::board3d::VERSION } else { "" };
    let meta_tag = match meta {
        Some(m) if !m.is_empty() => format!("-m{:016x}-{}", super::super::plot::mesh_id(m), m.len()),
        _ => String::new(),
    };
    let file = dir.join(format!("board-solid-v6-{reader}{}-{}-{:016x}-{}{meta_tag}.bin", mesh::MOST_TRIS, mesh::MOST_TRIS_WITH_PARTS, super::super::plot::mesh_id(bytes), bytes.len()));
    if !want_layers {
        if let Some((so, seat)) = std::fs::read(&file).ok().and_then(|b| read_kept(&b)) {
            let t = Instant::now();
            let mut board = read_board_footprints(bytes, models)?;
            if let Some(m) = meta { board.flex_regions = parse::parse_board_structure(m); }
            return Ok(Made { plot: solid::plot(Some(so)), board, seat, layers: vec![], ms: (t.elapsed().as_secs_f64() * 1000.0, 0.0) });
        }
    }
    let made = board_model_with_meta_in(bytes, meta, models)?;
    if let Some(so) = &made.plot.solid {
        let _ = std::fs::create_dir_all(dir);
        let tmp = file.with_extension(format!("bin.{}.part", std::process::id()));
        if std::fs::write(&tmp, write_kept(so, made.seat)).is_err() || crate::plat::fs::rename(&tmp, &file).is_err() { let _ = std::fs::remove_file(&tmp); }
        prune_kept(dir, 24);
    }
    Ok(made)
}
fn write_kept(so: &super::super::plot::Solid, seat: (f64, f64)) -> Vec<u8> {
    let mut o = Vec::with_capacity(48 + so.d.len());
    o.extend(b"BPS1"); o.extend(so.n.to_le_bytes()); for v in so.b { o.extend(v.to_le_bytes()) }
    o.extend(seat.0.to_le_bytes()); o.extend(seat.1.to_le_bytes()); o.extend(&so.d);
    o
}
fn read_kept(b: &[u8]) -> Option<(super::super::plot::Solid, (f64, f64))> {
    if b.len() < 48 || &b[..4] != b"BPS1" { return None }
    let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let f = |i: usize| f64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let (n, bx) = (u(4), std::array::from_fn(|k| u(8 + 4 * k)));
    if n == 0 { return None }
    Some((super::super::plot::Solid { n, b: bx, d: b[48..].to_vec(), faces: vec![] }, (f(32), f(40))))
}
/// The newest `keep` kept boards stay.
fn prune_kept(dir: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut fs: Vec<(std::time::SystemTime, PathBuf)> = rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("board-solid-")).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if fs.len() <= keep { return }
    fs.sort(); for (_, p) in &fs[..fs.len() - keep] { let _ = std::fs::remove_file(p); }
}
/// The front seat is the highest point of the front copper (else the laminate's top), the back's the lowest of the back copper.
fn seat_of(layers: &[super::Layer], b: &Board) -> (f64, f64) {
    let z = |name: &str, top: bool| layers.iter().filter(|l| l.name == name).flat_map(|l| l.pos.iter().map(|p| p[2] as f64)).fold(None, |a: Option<f64>, z| Some(match a { None => z, Some(a) => if top { a.max(z) } else { a.min(z) } }));
    let top = z("copper_top", true).or_else(|| z("laminate", true)).unwrap_or(b.stack.thickness);
    let bot = z("copper_bottom", false).or_else(|| z("laminate", false)).unwrap_or(0.0);
    (top, bot)
}

// ---- placement ------------------------------------------------------------------------------------------------------------
type M = [[f64; 4]; 3];
const I: M = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
fn mul(a: &M, b: &M) -> M {
    let mut o = [[0.0; 4]; 3];
    for r in 0..3 { for c in 0..4 { o[r][c] = (0..3).map(|k| a[r][k] * b[k][c]).sum::<f64>() + if c == 3 { a[r][3] } else { 0.0 }; } }
    o
}
fn tr(x: f64, y: f64, z: f64) -> M { [[1.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, y], [0.0, 0.0, 1.0, z]] }
fn sc(x: f64, y: f64, z: f64) -> M { [[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, z, 0.0]] }
/// a turn of `deg` about axis 0 (x), 1 (y) or 2 (z), right-handed as glm::rotate
fn rot(axis: usize, deg: f64) -> M {
    let (s, c) = deg.to_radians().sin_cos();
    match axis {
        0 => [[1.0, 0.0, 0.0, 0.0], [0.0, c, -s, 0.0], [0.0, s, c, 0.0]],
        1 => [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]],
        _ => [[c, -s, 0.0, 0.0], [s, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
    }
}
/// GetFootprintMatrix: the footprint in KiCad's 3D space (mm, y up)
fn footprint_matrix(fp: &Footprint, seat: (f64, f64)) -> M {
    let back = fp.side == Side::Bottom;
    let mut m = mul(&tr(fp.at.x, -fp.at.y, if back { seat.1 } else { seat.0 }), &rot(2, fp.rot));
    if back { m = mul(&mul(&m, &rot(1, 180.0)), &rot(2, 180.0)); }
    m
}
/// CalcModelMatrix
fn model_matrix(m: &super::ModelRef) -> M {
    let [ox, oy, oz] = m.offset; let [rx, ry, rz] = m.rotate; let [sx, sy, sz] = m.scale;
    mul(&mul(&mul(&mul(&tr(ox, oy, oz), &rot(2, -rz)), &rot(1, -ry)), &rot(0, -rx)), &sc(sx, sy, sz))
}
/// W M W^-1 as the wire's 12 floats: W = diag(100, -100, 100), so rows and columns 1 change sign and the translation is in 10 um
fn wire(m: &M) -> [f32; 12] {
    let s = [1.0, -1.0, 1.0];
    let mut o = [0f32; 12];
    for r in 0..3 { for c in 0..3 { o[4 * r + c] = (s[r] * s[c] * m[r][c]) as f32; } o[4 * r + 3] = (s[r] * 100.0 * m[r][3]) as f32; }
    o
}
/// A model's place on the board, as the wire's affine from the model's integers (W v) to the board model's.
pub fn instance(fp: &Footprint, m: &super::ModelRef, seat: (f64, f64)) -> [f32; 12] { wire(&mul(&footprint_matrix(fp, seat), &model_matrix(m))) }
/// A model's triangles (mm, its own frame: KiCad's 3D space) as the wire's integers W v: (n, bytes).
pub fn encode_model(ts: &[Tri3]) -> (u32, Vec<u8>) {
    let q = |v: f32| (v as f64 * 100.0).round() as i32;
    encode(ts.iter().map(|t| ([q(t.a[0]), -q(t.a[1]), q(t.a[2]), q(t.b[0]), -q(t.b[1]), q(t.b[2]), q(t.c[0]), -q(t.c[1]), q(t.c[2])], t.color)))
}
fn zig(d: u32) -> u32 { (d << 1) ^ 0u32.wrapping_sub(d >> 31) }
fn num(o: &mut Vec<u8>, mut z: u32) { while z >= 128 { o.push((z & 127) as u8 | 128); z >>= 7 } o.push(z as u8) }
/// Triangles of integers in the `mesh` format (solid.rs `of`): the colour XOR the one before, then each corner's deltas, zigzag varints.
pub fn encode(ts: impl Iterator<Item = ([i32; 9], u32)>) -> (u32, Vec<u8>) {
    let cap = ts.size_hint().0.saturating_mul(14).min(64 << 20);
    let (mut d, mut n, mut c, mut p) = (Vec::with_capacity(cap), 0u32, 0u32, [0u32; 3]);
    for (t, color) in ts {
        num(&mut d, color ^ c); c = color; n += 1;
        for k in 0..3 { for a in 0..3 { let v = t[3 * k + a] as u32; num(&mut d, zig(v.wrapping_sub(p[a]))); p[a] = v; } }
    }
    (n, d)
}

// ---- what is to come ------------------------------------------------------------------------------------------------------
/// One model file and every place it stands.
#[derive(Clone, Debug, PartialEq)]
/// `boxes`: each instance's box, drawn instead when the model will not convert
pub struct Use { pub path: PathBuf, pub refs: Vec<String>, pub at: Vec<[f32; 12]>, pub boxes: Vec<Option<[f32; 12]>> }
#[derive(Clone, Debug, Default, PartialEq)]
/// `unresolved`: each model reference no file was found for (a variable not set, a file not there), once, as the board names it: a box
/// for that reason, not because its model failed to convert.
pub struct Plan { pub uses: Vec<Use>, pub boxes: Vec<(String, [f32; 12])>, pub of: u32, pub unresolved: Vec<String> }

/// The box a part with no model is drawn as: its physical fab outline's (else courtyard's) extent on the board, this tall.
pub const BOX_HIGH: f64 = 1.0;
fn extent(shapes: &[Shape]) -> Option<(P2, P2)> {
    let mut lo = P2::new(f64::MAX, f64::MAX); let mut hi = P2::new(f64::MIN, f64::MIN);
    let mut put = |p: P2, r: f64| { lo.x = lo.x.min(p.x - r); lo.y = lo.y.min(p.y - r); hi.x = hi.x.max(p.x + r); hi.y = hi.y.max(p.y + r); };
    for s in shapes { match s {
        Shape::Seg { a, b, .. } => { put(*a, 0.0); put(*b, 0.0) }
        Shape::Arc { a, m, b, .. } => { put(*a, 0.0); put(*m, 0.0); put(*b, 0.0) }
        Shape::Circle { c, r, .. } => put(*c, *r),
        Shape::Poly { pts, .. } => for p in pts { put(*p, 0.0) },
        Shape::Rect { c, w, h, rot, .. } => { let (s, k) = rot.to_radians().sin_cos(); let (hw, hh) = (w / 2.0, h / 2.0); for (x, y) in [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)] { put(P2::new(c.x + x * k + y * s, c.y + y * k - x * s), 0.0) } }
    } }
    (hi.x > lo.x && hi.y > lo.y).then_some((lo, hi))
}
/// The unit box's instance for a footprint: the box model is the cube of 0..1000 integers, so its instance scales it to the extent.
/// Prefers `fp.fab` (actual physical body outline) over `fp.courtyard` (keepout margin) so fallback packages sit cleanly on their pads,
/// while clamping against `fp.courtyard` so stray/oversized fab strokes can never produce a giant block.
fn box_at(fp: &Footprint, seat: (f64, f64)) -> Option<[f32; 12]> {
    let fab = extent(&fp.fab);
    let crt = extent(&fp.courtyard);
    let (lo, hi) = match (fab, crt) {
        (Some((fl, fh)), Some((cl, ch))) => {
            let (fw, fhh) = (fh.x - fl.x, fh.y - fl.y);
            let (cw, chh) = (ch.x - cl.x, ch.y - cl.y);
            // Physical body outline must not significantly exceed the footprint courtyard.
            if fw > cw * 1.15 || fhh > chh * 1.15 { (cl, ch) } else { (fl, fh) }
        }
        (Some(f), None) => f,
        (None, Some(c)) => c,
        (None, None) => return None,
    };
    let h = BOX_HIGH.min((hi.x - lo.x).min(hi.y - lo.y).max(0.3));
    let (z0, dz) = if fp.side == Side::Bottom { (seat.1 - h, h) } else { (seat.0, h) };
    // integers 0..1000 to 10 um wire units: x' = lo.x*100 + x (hi-lo)*100/1000; the wire's y is the board's y
    let k = |a: f64| (a * 0.1) as f32;
    Some([k(hi.x - lo.x), 0.0, 0.0, (lo.x * 100.0) as f32, 0.0, k(hi.y - lo.y), 0.0, (lo.y * 100.0) as f32, 0.0, 0.0, k(dz), (z0 * 100.0) as f32])
}
/// Whether a footprint with no `(model ...)` at all represents a real physical electronic component (IC, crystal, diode,
/// transistor, passive) with an explicit `F.Fab`/`B.Fab` body outline — excluding test pads, fiducials, holes, copper features, and DNP.
fn is_unmodeled_component(fp: &Footprint) -> bool {
    if fp.dnp || fp.fab.is_empty() || fp.value.trim().is_empty() { return false }
    let r = fp.reference.trim();
    let alpha_len = r.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
    if alpha_len == 0 || alpha_len == r.len() { return false }
    if !r[alpha_len..].bytes().next().is_some_and(|b| b.is_ascii_digit()) { return false }
    let prefix = r[..alpha_len].to_ascii_uppercase();
    matches!(prefix.as_str(), "U" | "IC" | "Y" | "X" | "XT" | "D" | "LED" | "Q" | "R" | "C" | "L" | "FB" | "F" | "SW" | "BT")
}
/// The box model: a cube 0..1000 on each axis, sleek two-tone dark matte IC epoxy so fallback bodies blend naturally on the PCB.
pub fn box_model() -> (u32, Vec<u8>) {
    let (o, l) = (0, 1000);
    let v = |x: i32, y: i32, z: i32| [x * l + o, y * l + o, z * l + o];
    let quad = |a: [i32; 3], b: [i32; 3], c: [i32; 3], d: [i32; 3], col: u32| [([a, b, c], col), ([a, c, d], col)];
    let (top_col, side_col) = (0x202328u32, 0x15171bu32);
    let faces = [
        quad(v(0, 0, 0), v(0, 1, 0), v(1, 1, 0), v(1, 0, 0), side_col),
        quad(v(0, 0, 1), v(1, 0, 1), v(1, 1, 1), v(0, 1, 1), top_col),
        quad(v(0, 0, 0), v(1, 0, 0), v(1, 0, 1), v(0, 0, 1), side_col),
        quad(v(0, 1, 0), v(0, 1, 1), v(1, 1, 1), v(1, 1, 0), side_col),
        quad(v(0, 0, 0), v(0, 0, 1), v(0, 1, 1), v(0, 1, 0), side_col),
        quad(v(1, 0, 0), v(1, 1, 0), v(1, 1, 1), v(1, 0, 1), side_col),
    ];
    encode(faces.iter().flatten().map(|(t, col)| ([t[0][0], t[0][1], t[0][2], t[1][0], t[1][1], t[1][2], t[2][0], t[2][1], t[2][2]], *col)))
}
/// The box model's id on the wire (a model's id starting `b` is a box).
pub const BOX_ID: &str = "b000000000000001";

/// Every footprint's models, grouped by the file they resolve to (`resolve`: a reference to a file, None when it is missing). A part
/// whose every shown model is missing is a box; a real physical component with no model entry at all and a fab outline also gets a
/// compact fab-sized body so populated SMD pads are not left empty.
pub fn plan(b: &Board, seat: (f64, f64), resolve: &dyn Fn(&str) -> Option<PathBuf>) -> Plan {
    let mut p = Plan::default();
    let mut at: std::collections::HashMap<PathBuf, usize> = Default::default();
    let mut memo: std::collections::HashMap<String, Option<PathBuf>> = Default::default();
    for fp in &b.footprints {
        let shown: Vec<&super::ModelRef> = fp.models.iter().filter(|m| !m.hide && !m.path.trim().is_empty()).collect();
        if shown.is_empty() {
            if fp.models.is_empty() && is_unmodeled_component(fp) {
                if let Some(a) = box_at(fp, seat) {
                    p.boxes.push((fp.reference.clone(), a)); p.of += 1;
                }
            }
            continue
        }
        let mut any = false;
        for m in shown {
            let Some(path) = memo.entry(m.path.clone()).or_insert_with(|| { let r = resolve(&m.path); if r.is_none() { p.unresolved.push(m.path.trim().to_string()) } r }).clone() else { continue };
            any = true;
            let i = *at.entry(path.clone()).or_insert_with(|| { p.uses.push(Use { path, refs: vec![], at: vec![], boxes: vec![] }); p.uses.len() - 1 });
            p.uses[i].refs.push(fp.reference.clone()); p.uses[i].at.push(instance(fp, m, seat)); p.uses[i].boxes.push(box_at(fp, seat)); p.of += 1;
        }
        if !any { if let Some(a) = box_at(fp, seat) { p.boxes.push((fp.reference.clone(), a)); p.of += 1; } }
    }
    p
}
/// What a prewarm converts: every shown model of the board's footprints that resolves, as (content key, file), each once.
pub fn model_jobs(b: &Board, resolve: &dyn Fn(&str) -> Option<PathBuf>) -> Vec<(String, PathBuf)> {
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for m in b.footprints.iter().flat_map(|f| &f.models).filter(|m| !m.hide && !m.path.trim().is_empty()) {
        if !seen.insert(m.path.clone()) { continue }
        let Some(p) = resolve(&m.path) else { continue };
        if let Ok(k) = super::models::key(&p) { if !out.iter().any(|(x, _): &(String, PathBuf)| *x == k) { out.push((k, p)) } }
    }
    out
}
/// A board's part models into the models cache, in the background (one FreeCAD at the lowest priority, its start-up paid once for the
/// batch), so that its 3D view later finds them converted. Blocking; returns (models, converted now, ms). `stop`: the board's 3D view
/// opened and converts them itself, with every worker (the models not started yet are let go at once).
pub fn prewarm(bytes: &[u8], path: &str, kicad_cli: &str, tools: &[super::super::stepglb::Mesher], cache: &super::models::Cache, stop: &std::sync::atomic::AtomicBool) -> Result<(usize, usize, f64), String> {
    let t = Instant::now();
    let b = read_board_footprints(bytes, &cache.embedded_dir())?;
    let env = super::models::Env::system((!kicad_cli.is_empty()).then(|| Path::new(kicad_cli)));
    let dir = board_dir(path);
    let emb = super::models::embedded(bytes, &cache.embedded_dir());
    let jobs = model_jobs(&b, &|raw: &str| super::models::resolve_in(raw, &dir, &env, &emb));
    let (n, fresh) = (jobs.len(), jobs.iter().filter(|(k, _)| cache.lookup(k).is_none()).count());
    if fresh > 0 { super::models::convert_with(super::models::Opts::background(), cache, jobs, tools, stop, &|_: &str, _| {}) }
    Ok((n, fresh, t.elapsed().as_secs_f64() * 1000.0))
}

/// A part model's id on the wire: 16 hex digits of its cache key (or of its path, when it has none).
pub fn part_id(key: &str) -> String { let h = super::super::plot::mesh_id(key.as_bytes()); format!("{h:016x}") }

/// The board's folder: KIPRJMOD.
pub fn board_dir(path: &str) -> PathBuf { Path::new(path).parent().map(Path::to_path_buf).unwrap_or_default() }

/// Where a board's own GLB is kept: the models cache, by the board's path and exact revision.
pub fn glb_path(path: &str, rev: &str) -> PathBuf {
    let rev: String = rev.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '.' }).collect();
    PathBuf::from(super::super::stepglb::cache_file(&format!("board-native-v5-{:08x}.{rev}.glb", super::super::stepglb::fnv(path))))
}
/// The board's GLB into the cache (through a staged file and a rename), its older revisions removed: one a board.
pub fn keep_glb(layers: &[super::Layer], name: &str, path: &str, rev: &str) {
    let out = glb_path(path, rev);
    if super::super::stepglb::have(&out.to_string_lossy()) { return }
    let Some(dir) = out.parent() else { return }; let _ = std::fs::create_dir_all(dir);
    let bytes = super::glbw::glb(layers, name);
    if bytes.is_empty() { return }
    let stage = out.with_extension(format!("glb.{}.part", std::process::id()));
    if std::fs::write(&stage, &bytes).is_err() || crate::plat::fs::rename(&stage, &out).is_err() { let _ = std::fs::remove_file(&stage); return }
    let prefix = format!("board-native-v5-{:08x}.", super::super::stepglb::fnv(path));
    let own = out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Ok(rd) = std::fs::read_dir(dir) { for e in rd.flatten() { let n = e.file_name().to_string_lossy().into_owned(); if n.starts_with(&prefix) && n.ends_with(".glb") && n != own { let _ = std::fs::remove_file(e.path()); } } }
}

/// The note a model with missing parts carries (as kicad-cli's log made it): "" when every part has its model. It names a model file that
/// was not found (the first one; a variable not set says which), so a missing library is not taken for a failed conversion.
pub fn missing_note(p: &Plan) -> String {
    let n = p.boxes.len();
    if n == 0 { return String::new() }
    let first = p.unresolved.first().map_or(String::new(), |u| format!("; not found: {}{}", u.chars().take(160).collect::<String>(), match p.unresolved.len() { 1 => String::new(), k => format!(" and {} more", k - 1) }));
    format!("{n} {} no 3D model on the hub's machine (KiCad's 3D library is not installed there, or the paths are wrong): {} shown as a box{first}", if n == 1 { "part has" } else { "parts have" }, if n == 1 { "it is" } else { "they are" })
}

/// The note for a board with parts and not one 3D model among them (`missing_note` otherwise): the view says why no part comes, rather
/// than leaving the person waiting for them. An Altium board seen 2026-11-18 had 11 bodies in Altium that its save did not keep.
pub fn note(b: &Board, p: &Plan) -> String {
    let n = b.footprints.len();
    if p.of == 0 && n > 0 { return if n == 1 { "The board's one part has no 3D model in the saved board file, so none is drawn".into() } else { format!("None of the board's {n} parts has a 3D model in the saved board file, so none is drawn") } }
    missing_note(p)
}

/// The most triangles a model's parts may add (the phones refuse a model of over (64 << 20) / 84 triangles, board and parts together):
/// past it a part is drawn as its box.
pub const MOST_TRIS: u64 = (64 << 20) / 84 - 40_000;
/// A part model this big is thinned (solid::thin) before it goes out.
const THIN_OVER: usize = 8000;

/// How long the parts took, from the stream's start (ms), and what came. `most`: when nine parts in ten were placed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Times { pub first: Option<f64>, pub most: Option<f64>, pub all: f64, pub models: usize, pub boxes: usize, pub failed: usize }

/// Every part of the plan to `emit`, in order: the frame that starts them, the boxes, then each model the moment it is converted
/// (models::convert, cached by content). Blocks until all are out or `stop` is set. `board_tris`: what the board itself already uses.
#[allow(clippy::too_many_arguments)]
/// `say`: what is happening, in the person's words, as it changes (the window shows it while the parts come).
pub fn parts(key: &str, rev: &str, plan: &Plan, board_tris: u64, cache: &super::models::Cache, tools: &[super::super::stepglb::Mesher], stop: &std::sync::atomic::AtomicBool, emit: &(dyn Fn(Vec<u8>) + Sync), say: &(dyn Fn(String) + Sync)) -> Times {
    use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
    let t0 = Instant::now();
    let (done, budget, first, most) = (AtomicU32::new(0), AtomicU64::new(MOST_TRIS.saturating_sub(board_tris)), std::sync::Mutex::new(None::<f64>), std::sync::Mutex::new(None::<f64>));
    let placed = |d: u32| { let ms = t0.elapsed().as_secs_f64() * 1000.0; first.lock().unwrap().get_or_insert(ms); if d as u64 * 10 >= plan.of as u64 * 9 { most.lock().unwrap().get_or_insert(ms); } };
    let (models, failed, boxed) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(plan.boxes.len()));
    emit(super::super::plot::parts_frame(key, plan.of, rev));
    let (bn, bm) = box_model();
    let boxes = |refs: Vec<String>, at: Vec<[f32; 12]>| {
        if at.is_empty() { return }
        let d = done.fetch_add(at.len() as u32, Relaxed) + at.len() as u32;
        emit(super::super::plot::part_frame(key, BOX_ID, bn, &bm, &at, &refs, d));
        placed(d);
    };
    boxes(plan.boxes.iter().map(|b| b.0.clone()).collect(), plan.boxes.iter().map(|b| b.1).collect());
    // each file's content key; a file that cannot be read is a box
    let mut by_key: std::collections::HashMap<String, Vec<usize>> = Default::default();
    let mut jobs = vec![];
    for (i, u) in plan.uses.iter().enumerate() {
        match super::models::key(&u.path) {
            Ok(k) => { if !by_key.contains_key(&k) { jobs.push((k.clone(), u.path.clone())) } by_key.entry(k).or_default().push(i) }
            Err(_) => { failed.fetch_add(1, Relaxed); boxed.fetch_add(u.at.len(), Relaxed); boxes(u.refs.clone(), u.boxes.iter().flatten().copied().collect()) }
        }
    }
    // smallest file first, as the misses are converted (models::queue): the models already kept come in the same order as a first open's,
    // so the room the parts share goes the same way every time (largest first boxed 604 of MOP_Layout's 681 parts on a first open and 129
    // on the next; smallest first 9 to 34)
    jobs.sort_by_key(|(_, p): &(String, PathBuf)| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0));
    let fall_back = |u: &Use| { boxed.fetch_add(u.at.len(), Relaxed); boxes(u.refs.clone(), u.boxes.iter().flatten().copied().collect()) };
    // the models not converted yet: they take seconds each, the rest milliseconds
    let fresh: std::collections::HashSet<String> = jobs.iter().filter(|j| cache.lookup(&j.0).is_none()).map(|j| j.0.clone()).collect();
    let tool = match tools.first() { Some(super::super::stepglb::Mesher::Step2glb(_)) => "OpenCascade", _ => "FreeCAD" };
    let (made, of) = (AtomicUsize::new(0), plan.of);
    let tell = |made: usize| {
        let d = done.load(Relaxed);
        say(if fresh.is_empty() || made >= fresh.len() { format!("Placing parts: {d} of {of}") } else { format!("Converting 3D models with {tool}: {made} of {} · {d} of {of} parts placed", fresh.len()) });
    };
    tell(0);
    super::models::convert(cache, jobs, tools, stop, |k: &str, r: Result<PathBuf, String>| {
        if stop.load(Relaxed) { return }
        let made = if fresh.contains(k) { made.fetch_add(1, Relaxed) + 1 } else { made.load(Relaxed) };
        struct Tell<'a>(&'a (dyn Fn(usize) + Sync), usize);
        impl Drop for Tell<'_> { fn drop(&mut self) { (self.0)(self.1) } }
        let _tell = Tell(&tell, made); // after this model's frames, whichever way out
        let Some(ix) = by_key.get(k) else { return };
        let tris = r.ok().and_then(|p| std::fs::read(p).ok()).and_then(|b| super::super::glb::tris(&b).ok()).filter(|t| !t.is_empty());
        let Some(mut ts) = tris else { failed.fetch_add(1, Relaxed); for &i in ix { fall_back(&plan.uses[i]) } return };
        if ts.len() > THIN_OVER { ts = solid::thin(ts) }
        let (n, mesh) = encode_model(&ts);
        let id = part_id(k);
        for &i in ix {
            let u = &plan.uses[i];
            let k = u.at.len() as u64;
            // as fine as fits: a part never takes more than a third of what is left, coarser copies before boxes (too many triangles for a phone)
            let mut pick = None;
            for (lod, cells) in [(0u32, 0.0f32), (1, 120.0), (2, 40.0), (3, 15.0)] {
                let (n, mesh) = if lod == 0 { (n, mesh.clone()) } else { encode_model(&solid::thin_by(ts.clone(), cells)) };
                let cost = n as u64 * k;
                let fits = budget.fetch_update(Relaxed, Relaxed, |b| (cost <= b && (lod == 3 || cost * 3 <= b)).then(|| b - cost)).is_ok();
                if fits && n > 0 { pick = Some((lod, n, mesh)); break }
            }
            let Some((lod, n, mesh)) = pick else { fall_back(u); continue };
            let id = if lod == 0 { id.clone() } else { format!("{id}~{lod}") };
            let d = done.fetch_add(u.at.len() as u32, Relaxed) + u.at.len() as u32;
            emit(super::super::plot::part_frame(key, &id, n, &mesh, &u.at, &u.refs, d));
            models.fetch_add(1, Relaxed);
            placed(d);
        }
    });
    let (first, most) = (*first.lock().unwrap(), *most.lock().unwrap());
    Times { first, most, all: t0.elapsed().as_secs_f64() * 1000.0, models: models.into_inner(), boxes: boxed.into_inner(), failed: failed.into_inner() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::ModelRef;
    fn fp(x: f64, y: f64, rot: f64, side: Side) -> Footprint {
        Footprint { reference: "R1".into(), value: String::new(), name: String::new(), at: P2::new(x, y), rot, side, models: vec![], courtyard: vec![Shape::Poly { pts: vec![P2::new(x - 1.0, y - 0.5), P2::new(x + 1.0, y - 0.5), P2::new(x + 1.0, y + 0.5), P2::new(x - 1.0, y + 0.5)], w: 0.05, fill: false }], fab: vec![], dnp: false }
    }
    fn mr(path: &str) -> ModelRef { ModelRef { path: path.into(), offset: [0.0; 3], scale: [1.0; 3], rotate: [0.0; 3], hide: false, opacity: 1.0 } }
    /// a model point (mm, KiCad 3D space) through an instance to the board model's integers
    fn place(a: &[f32; 12], v: [f64; 3]) -> [f64; 3] {
        let w = [v[0] * 100.0, -v[1] * 100.0, v[2] * 100.0];
        std::array::from_fn(|r| a[4 * r] as f64 * w[0] + a[4 * r + 1] as f64 * w[1] + a[4 * r + 2] as f64 * w[2] + a[4 * r + 3] as f64)
    }
    fn near(a: [f64; 3], b: [f64; 3]) -> bool { (0..3).all(|k| (a[k] - b[k]).abs() < 0.01) }
    #[test] fn a_front_part_stands_on_the_copper_at_its_place_turned_as_kicad_turns_it() {
        let seat = (1.635, -0.035);
        // KiCad's model +x at the footprint's place; at 90 degrees counter-clockwise on screen it points up the screen: board -y
        let a = instance(&fp(10.0, 20.0, 0.0, Side::Top), &mr("m"), seat);
        assert!(near(place(&a, [0.0, 0.0, 0.0]), [1000.0, 2000.0, 163.5]));
        assert!(near(place(&a, [1.0, 0.0, 0.0]), [1100.0, 2000.0, 163.5]));
        assert!(near(place(&a, [0.0, 1.0, 0.0]), [1000.0, 1900.0, 163.5]), "the model's +y is the board's -y (up the screen)");
        let a = instance(&fp(10.0, 20.0, 90.0, Side::Top), &mr("m"), seat);
        assert!(near(place(&a, [1.0, 0.0, 0.0]), [1000.0, 1900.0, 163.5]), "{:?}", place(&a, [1.0, 0.0, 0.0]));
        assert!(near(place(&a, [0.0, 0.0, 1.0]), [1000.0, 2000.0, 263.5]), "up is up");
    }
    #[test] fn a_back_part_hangs_under_the_board_mirrored() {
        let a = instance(&fp(10.0, 20.0, 0.0, Side::Bottom), &mr("m"), (1.635, -0.035));
        assert!(near(place(&a, [0.0, 0.0, 1.0]), [1000.0, 2000.0, -103.5]), "its top points down: {:?}", place(&a, [0.0, 0.0, 1.0]));
        // Ry(pi) Rz(pi) = diag(1, -1, -1): x stays, the model's y flips
        assert!(near(place(&a, [1.0, 0.0, 0.0]), [1100.0, 2000.0, -3.5]));
        assert!(near(place(&a, [0.0, 1.0, 0.0]), [1000.0, 2100.0, -3.5]));
    }
    #[test] fn a_models_offset_rotation_and_scale_come_before_the_footprints() {
        let mut m = mr("m"); m.offset = [1.0, 0.0, 0.5]; m.rotate = [0.0, 0.0, 90.0]; m.scale = [2.0, 2.0, 2.0];
        let a = instance(&fp(0.0, 0.0, 0.0, Side::Top), &m, (0.0, 0.0));
        // Rz(-90) takes +x to -y (KiCad space), then x2, then the offset: (1, -2, 0.5) mm, the board's y is the negative of that
        assert!(near(place(&a, [1.0, 0.0, 0.0]), [100.0, 200.0, 50.0]), "{:?}", place(&a, [1.0, 0.0, 0.0]));
    }
    #[test] fn parts_group_by_file_and_a_missing_model_is_a_box_over_the_courtyard() {
        let mut b = Board::default();
        let mut r1 = fp(10.0, 10.0, 0.0, Side::Top); r1.models = vec![mr("${KICAD10_3DMODEL_DIR}/R.step")];
        let mut r2 = fp(20.0, 10.0, 0.0, Side::Top); r2.reference = "R2".into(); r2.models = vec![mr("${KICAD10_3DMODEL_DIR}/R.step")];
        let mut u1 = fp(30.0, 10.0, 0.0, Side::Bottom); u1.reference = "U1".into(); u1.models = vec![mr("gone.step")];
        let mut tp = fp(40.0, 10.0, 0.0, Side::Top); tp.reference = "TP1".into(); // no model: nothing
        let mut h = fp(50.0, 10.0, 0.0, Side::Top); h.reference = "H1".into(); let mut hidden = mr("x.step"); hidden.hide = true; h.models = vec![hidden];
        b.footprints = vec![r1, r2, u1, tp, h];
        let p = plan(&b, (1.6, 0.0), &|s: &str| s.ends_with("R.step").then(|| PathBuf::from("/lib/R.step")));
        assert_eq!(p.of, 3); assert_eq!(p.uses.len(), 1); assert_eq!(p.uses[0].refs, vec!["R1", "R2"]);
        assert_eq!(p.boxes.len(), 1); assert_eq!(p.boxes[0].0, "U1");
        assert_eq!(p.unresolved, ["gone.step"], "a model not found is said apart from one that failed to convert");
        assert!(missing_note(&p).ends_with("shown as a box; not found: gone.step"), "{}", missing_note(&p));
        // the board's every reference resolved: nothing unresolved, whatever later fails to convert
        assert!(plan(&b, (1.6, 0.0), &|_: &str| Some(PathBuf::from("/lib/any.step"))).unresolved.is_empty());
        // the box spans the courtyard (29..31, 9.5..10.5) and hangs 1 mm under the back
        let a = p.boxes[0].1; let corner = |x: f64, y: f64, z: f64| std::array::from_fn::<f64, 3, _>(|r| a[4 * r] as f64 * x + a[4 * r + 1] as f64 * y + a[4 * r + 2] as f64 * z + a[4 * r + 3] as f64);
        assert!(near(corner(0.0, 0.0, 0.0), [2900.0, 950.0, -100.0]) && near(corner(1000.0, 1000.0, 1000.0), [3100.0, 1050.0, 0.0]), "{:?} {:?}", corner(0.0, 0.0, 0.0), corner(1000.0, 1000.0, 1000.0));
        let (n, d) = box_model(); assert_eq!(n, 12); assert!(d.len() >= 120);
    }
    #[test] fn fallback_box_prefers_fab_outline_and_populates_unmodeled_real_components() {
        let mut b = Board::default();
        // U1 has a smaller physical fab outline (2x1 mm) inside a larger courtyard (4x3 mm) and NO model entry.
        let mut u1 = fp(10.0, 10.0, 0.0, Side::Top);
        u1.reference = "U1".into();
        u1.value = "MCP73832".into();
        u1.courtyard = vec![Shape::Rect { c: P2::new(10.0, 10.0), w: 4.0, h: 3.0, rot: 0.0, r: 0.0, chamfer: 0.0, chamfer_corners: 0 }];
        u1.fab = vec![Shape::Rect { c: P2::new(10.0, 10.0), w: 2.0, h: 1.0, rot: 0.0, r: 0.0, chamfer: 0.0, chamfer_corners: 0 }];
        // Y1 crystal with no model entry
        let mut y1 = u1.clone(); y1.reference = "Y1".into(); y1.value = "12MHz".into();
        // DNP component and test point / polygon must NOT be boxed
        let mut dnp = u1.clone(); dnp.reference = "U2".into(); dnp.dnp = true;
        let mut tp = u1.clone(); tp.reference = "TP1".into(); tp.value = "GND".into();
        let mut poly = u1.clone(); poly.reference = "POLY".into(); poly.value = "POLY".into();
        b.footprints = vec![u1, y1, dnp, tp, poly];
        let p = plan(&b, (1.6, 0.0), &|_: &str| None);
        let refs: Vec<&str> = p.boxes.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(refs, vec!["U1", "Y1"]);
        // U1's box uses the 2x1 mm fab outline (9..11, 9.5..10.5), NOT the 4x3 mm courtyard
        let a = p.boxes[0].1;
        let corner = |x: f64, y: f64, z: f64| std::array::from_fn::<f64, 3, _>(|r| a[4 * r] as f64 * x + a[4 * r + 1] as f64 * y + a[4 * r + 2] as f64 * z + a[4 * r + 3] as f64);
        assert!(near(corner(0.0, 0.0, 0.0), [900.0, 950.0, 160.0]) && near(corner(1000.0, 1000.0, 1000.0), [1100.0, 1050.0, 260.0]));

        // Oversized fab shapes (e.g. stray graphics larger than courtyard) fall back to the courtyard
        let mut u_big = fp(20.0, 20.0, 0.0, Side::Top);
        u_big.reference = "U9".into(); u_big.value = "IC".into();
        u_big.courtyard = vec![Shape::Rect { c: P2::new(20.0, 20.0), w: 4.0, h: 4.0, rot: 0.0, r: 0.0, chamfer: 0.0, chamfer_corners: 0 }];
        u_big.fab = vec![Shape::Rect { c: P2::new(20.0, 20.0), w: 25.0, h: 2.0, rot: 0.0, r: 0.0, chamfer: 0.0, chamfer_corners: 0 }];
        let p2 = plan(&Board { footprints: vec![u_big], ..Board::default() }, (1.6, 0.0), &|_: &str| None);
        let a2 = p2.boxes[0].1;
        let c2 = |x: f64, y: f64, z: f64| std::array::from_fn::<f64, 3, _>(|r| a2[4 * r] as f64 * x + a2[4 * r + 1] as f64 * y + a2[4 * r + 2] as f64 * z + a2[4 * r + 3] as f64);
        assert!(near(c2(0.0, 0.0, 0.0), [1800.0, 1800.0, 160.0]) && near(c2(1000.0, 1000.0, 1000.0), [2200.0, 2200.0, 260.0]));

        // Parsing a real KiCad footprint whose Value/Datasheet text sits on B.Fab must NOT inflate fp.fab
        let pcb = r#"(kicad_pcb (version 20240108)
            (footprint "lib:QFN40" (layer "B.Cu") (at 50 50)
                (property "Reference" "U6" (at 0 -4 0) (layer "B.SilkS") (effects (font (size 1 1) (thickness 0.15))))
                (property "Value" "PN7150B0HN_SUPER_LONG_VALUE_STRING_25MM" (at 0 0 0) (layer "B.Fab") (effects (font (size 1 1) (thickness 0.15))))
                (property "Datasheet" "https://www.nxp.com/docs/en/data-sheet/PN7150.pdf" (at 0 0 0) (layer "B.Fab") (effects (font (size 1 1) (thickness 0.15))))
                (fp_rect (start -3 -3) (end 3 3) (stroke (width 0.1)) (layer "B.Fab"))
                (fp_rect (start -3.5 -3.5) (end 3.5 3.5) (stroke (width 0.05)) (layer "B.CrtYd"))
            )
        )"#;
        let parsed = super::super::parse::board(pcb.as_bytes()).unwrap();
        let (lo, hi) = extent(&parsed.footprints[0].fab).expect("geometric B.Fab rect kept");
        assert!((hi.x - lo.x - 6.0).abs() < 0.05 && (hi.y - lo.y - 6.0).abs() < 0.05, "text must not inflate fab extent: {lo:?}..{hi:?}");
    }
    #[test] fn the_parts_say_how_far_they_are() {
        let mut u1 = fp(30.0, 10.0, 0.0, Side::Top); u1.models = vec![mr("gone.step")];
        let b = Board { footprints: vec![u1], ..Board::default() };
        let p = plan(&b, (1.6, 0.0), &|_: &str| None);
        let said = std::sync::Mutex::new(vec![]);
        let cd = crate::plat::tmp::uncreated("said");
        let cache = super::super::models::Cache::new(cd.to_path_buf());
        parts("2|/r|", "", &p, 0, &cache, &[], &std::sync::atomic::AtomicBool::new(false), &|_f: Vec<u8>| {}, &|t: String| said.lock().unwrap().push(t));
        assert_eq!(said.into_inner().unwrap(), vec!["Placing parts: 1 of 1".to_string()], "a box is placed at once, nothing to convert");
    }
    #[test] fn a_board_whose_parts_have_no_model_says_so() {
        let b = Board { footprints: vec![fp(1.0, 1.0, 0.0, Side::Top), fp(5.0, 1.0, 0.0, Side::Top)], ..Board::default() };
        let p = plan(&b, (1.6, 0.0), &|_: &str| None);
        assert_eq!(note(&b, &p), "None of the board's 2 parts has a 3D model in the saved board file, so none is drawn");
        assert_eq!(note(&Board::default(), &plan(&Board::default(), (1.6, 0.0), &|_: &str| None)), "", "no parts: nothing to say");
        let mut m = b.clone(); m.footprints[0].models = vec![mr("gone.step")];
        let p = plan(&m, (1.6, 0.0), &|_: &str| None);
        assert_eq!(note(&m, &p), missing_note(&p), "a part with a model not found: the missing note");
    }
    #[test] fn a_board_with_many_parts_leaves_them_room() {
        let mut b = Board::default();
        b.footprints = (0..151).map(|i| { let mut f = fp(i as f64, 0.0, 0.0, Side::Top); f.models = vec![mr("R.step")]; f }).collect();
        assert_eq!(board_budget(&b), super::super::mesh::MOST_TRIS_WITH_PARTS);
        b.footprints.truncate(150); assert_eq!(board_budget(&b), super::super::mesh::MOST_TRIS);
    }
    #[test] fn a_board_model_is_kept_by_content_and_read_back_the_same() {
        let d = crate::plat::tmp::uncreated("kept");
        let bytes = b"(kicad_pcb (general (thickness 1.6)) (gr_rect (start 0 0) (end 20 10) (layer \"Edge.Cuts\") (width 0.1)))".to_vec();
        let a = board_model_kept(&bytes, &d, false).unwrap(); assert!(!a.layers.is_empty(), "made the first time");
        let b = board_model_kept(&bytes, &d, false).unwrap(); assert!(b.layers.is_empty(), "read back");
        assert_eq!((a.plot.solid, a.seat), (b.plot.solid, b.seat));
        assert!(!board_model_kept(&bytes, &d, true).unwrap().layers.is_empty(), "made again when its layers are wanted");
        let mut other = bytes.clone(); other.extend(b" "); assert!(!board_model_kept(&other, &d, false).unwrap().layers.is_empty(), "another content is another model");
    }
    #[test] fn kept_board_cache_hit_plans_identical_parts() {
        let d = crate::plat::tmp::uncreated("kept-plan");
        let bytes = b"(kicad_pcb (general (thickness 1.6)) (gr_rect (start 0 0) (end 20 10) (layer \"Edge.Cuts\") (width 0.1)) (segment (start 1 1) (end 5 5) (width 0.25) (layer \"F.Cu\")) (footprint \"R_0603\" (layer \"F.Cu\") (at 10 5 90) (property \"Reference\" \"R1\" (at 0 -1) (layer \"F.SilkS\") (effects (font (size 1 1)))) (fp_rect (start -1 -0.5) (end 1 0.5) (layer \"F.CrtYd\") (width 0.05)) (model \"R.step\" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))) (footprint \"U_QFN\" (layer \"B.Cu\") (at 15 5 0) (property \"Reference\" \"U1\") (fp_rect (start -2 -2) (end 2 2) (layer \"B.Fab\") (width 0.1)) (model \"missing.step\" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0)))))".to_vec();
        let cold = board_model_kept(&bytes, &d, false).unwrap(); assert!(!cold.layers.is_empty());
        let warm = board_model_kept(&bytes, &d, false).unwrap(); assert!(warm.layers.is_empty());
        let resolve = |s: &str| s.ends_with("R.step").then(|| PathBuf::from("/lib/R.step"));
        let p_cold = plan(&cold.board, cold.seat, &resolve);
        let p_warm = plan(&warm.board, warm.seat, &resolve);
        assert_eq!(p_warm, p_cold);
        assert_eq!(note(&warm.board, &p_warm), note(&cold.board, &p_cold));
        assert_eq!(p_warm.uses.len(), 1);
        assert_eq!(p_warm.boxes.len(), 1);
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test] fn a_model_encodes_as_the_boards_mesh_does() {
        let t = [Tri3 { a: [0.01, 0.02, 0.03], b: [1.0, 0.0, 0.0], c: [0.0, 1.0, 0.0], color: 0xff0000 }];
        let (n, d) = encode_model(&t); assert_eq!(n, 1);
        let mut ints = vec![]; let (mut z, mut s) = (0u32, 0); for b in &d { z |= ((b & 127) as u32) << s; s += 7; if b & 128 == 0 { ints.push(z); z = 0; s = 0 } }
        let un = |z: u32| ((z >> 1) as i32) ^ -((z & 1) as i32);
        assert_eq!(ints[0], 0xff0000); assert_eq!((un(ints[1]), un(ints[2]), un(ints[3])), (1, -2, 3), "mm to 10 um, y turned to the board's");
    }
    /// A board's model in words: what each layer is (triangles, the area its upward faces cover), the model's extent, the seats, the plan.
    fn summary(path: &Path) -> String {
        let made = board_model(&std::fs::read(path).unwrap()).unwrap();
        let mut o = String::new();
        for l in &made.layers {
            let up: f64 = l.idx.chunks_exact(3).map(|t| { let (a, b, c) = (l.pos[t[0] as usize], l.pos[t[1] as usize], l.pos[t[2] as usize]);
                ((b[0] - a[0]) as f64 * (c[1] - a[1]) as f64 - (c[0] - a[0]) as f64 * (b[1] - a[1]) as f64).abs() / 2.0 * if a[2] == b[2] && b[2] == c[2] { 1.0 } else { 0.0 } }).sum();
            o += &format!("{} {:08x} tris {} area {:.2}\n", l.name, l.color, l.tris(), up);
        }
        let so = made.plot.solid.as_ref().unwrap();
        o += &format!("solid {} box {:?}\nseat {:.3} {:.3}\n", so.n, so.b.map(|v| v as i32), made.seat.0, made.seat.1);
        let p = plan(&made.board, made.seat, &|raw: &str| Some(PathBuf::from(raw)));
        o += &format!("parts {} files {} boxes {} footprints {}\n", p.of, p.uses.len(), p.boxes.len(), made.board.footprints.len());
        o
    }
    /// Golden: the fixture boards' models as they were made when checked (test/pcb3d/golden/*.txt). A change to the mesher that moves
    /// any of it fails here: look at the difference, and write the new ones with BACKPLANE_GOLDEN_UPDATE=1 when it is meant.
    #[test] fn fixture_boards_make_the_models_they_made() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for name in ["ecc83-pp", "microwave"] {
            let got = summary(&root.join(format!("test/files/fixtures/plot/{name}.kicad_pcb")));
            let gold = root.join(format!("test/pcb3d/golden/{name}.txt"));
            if std::env::var("BACKPLANE_GOLDEN_UPDATE").is_ok() { std::fs::create_dir_all(gold.parent().unwrap()).unwrap(); std::fs::write(&gold, &got).unwrap(); continue }
            let want = std::fs::read_to_string(&gold).unwrap_or_default().replace("\r\n", "\n"); // a Windows checkout has the goldens with CRLF
            assert_eq!(got, want, "{name}: the model differs from {} (BACKPLANE_GOLDEN_UPDATE=1 writes it)", gold.display());
        }
    }
    /// The whole pipeline on real boards, as the hub runs it, with kicad-cli's times beside it to compare. Opt in:
    /// BACKPLANE_TEST_BOARD=<a.kicad_pcb>:<b.kicad_pcb> [BACKPLANE_KICAD_CLI=<kicad-cli>] cargo test --release pcb3d::stream::tests::bench -- --ignored --nocapture
    /// Prints: time to the first board (read, parse, mesh, the solid), then the parts cold (an empty models cache) and warm.
    #[test] #[ignore] fn bench() {
        let Ok(list) = std::env::var("BACKPLANE_TEST_BOARD") else { eprintln!("skipped: no BACKPLANE_TEST_BOARD"); return };
        let cli = std::env::var("BACKPLANE_KICAD_CLI").ok();
        let home = crate::plat::tmp::uncreated("pcb3d-bench");
        let tools = super::super::super::stepglb::machine(&home);
        for path in list.split(':').filter(|p| !p.is_empty()) {
            let t = Instant::now();
            let bytes = std::fs::read(path).unwrap();
            let made = board_model(&bytes).unwrap();
            let first = t.elapsed().as_secs_f64() * 1000.0;
            let so = made.plot.solid.as_ref().expect("a model");
            let frame = super::super::super::plot::solid_frame("2|/r|", so);
            let per: Vec<String> = made.layers.iter().map(|l| format!("{} {}", l.name, l.tris())).collect();
            eprintln!("{path}\n  first board {first:.1} ms (parse {:.1}, mesh {:.1}), {} triangles, frame {} KB\n  layers: {}", made.ms.0, made.ms.1, so.n, frame.len() >> 10, per.join(", "));
            let env = super::super::models::Env::system(cli.as_deref().map(Path::new));
            let dir = board_dir(path);
            let tp = Instant::now();
            let emb = super::super::models::embedded(&bytes, &super::super::models::Cache::standard().embedded_dir());
            let plan = plan(&made.board, made.seat, &|raw: &str| super::super::models::resolve_in(raw, &dir, &env, &emb));
            eprintln!("  plan {:.1} ms: {} instances, {} files, {} boxes", tp.elapsed().as_secs_f64() * 1000.0, plan.of, plan.uses.len(), plan.boxes.len());
            let cold = super::super::models::Cache::new(home.join(format!("cold-{}", super::super::super::stepglb::fnv(path))));
            for (name, cache) in [("cold", &cold), ("warm", &cold)] {
                let (frames, bytes_out) = (std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));
                let stop = std::sync::atomic::AtomicBool::new(false);
                let t = parts("2|/r|", "rev", &plan, so.n as u64, cache, &tools, &stop, &|f: Vec<u8>| { frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed); bytes_out.fetch_add(f.len(), std::sync::atomic::Ordering::Relaxed); }, &|_| {});
                eprintln!("  parts {name}: first {} ms, 90% {} ms, all {:.0} ms; {} frames, {} KB; {} part frames, {} boxed, {} failed; to all parts from the start {:.0} ms",
                    t.first.map_or("-".into(), |f| format!("{f:.0}")), t.most.map_or("-".into(), |f| format!("{f:.0}")), t.all, frames.into_inner(), bytes_out.into_inner() >> 10, t.models, t.boxes, t.failed, first + tp.elapsed().as_secs_f64() * 1000.0);
            }
            if let Some(cli) = &cli {
                let out = home.join("kicad.glb"); let _ = std::fs::create_dir_all(&home);
                for bare in [true, false] {
                    let t = Instant::now();
                    let o = crate::proc::std_cmd(crate::proc::Kind::Local, cli).args(super::super::super::solidread::flags(bare, false, &out.to_string_lossy(), path)).output().unwrap();
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    let b = std::fs::read(&out).unwrap_or_default();
                    let t2 = Instant::now(); let n = super::super::super::solidread::plot_of(&b, false).ok().and_then(|p| p.solid).map_or(0, |s| s.n);
                    eprintln!("  kicad-cli {}: export {ms:.0} ms (exit {}), to the solid {:.0} ms more, {n} triangles", if bare { "bare" } else { "with parts" }, o.status.code().unwrap_or(-1), t2.elapsed().as_secs_f64() * 1000.0);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// For test/pcb3d/compare.py: the board's GLB as made here and where every part stands (each instance's extent in board axes, mm), from
    /// a warm models cache (run `bench` first). BACKPLANE_TEST_BOARD=<boards> BACKPLANE_PCB3D_DUMP=<dir> cargo test pcb3d::stream::tests::dump -- --ignored
    #[test] #[ignore] fn dump() {
        let (Ok(list), Ok(out)) = (std::env::var("BACKPLANE_TEST_BOARD"), std::env::var("BACKPLANE_PCB3D_DUMP")) else { eprintln!("skipped"); return };
        let out = PathBuf::from(out); std::fs::create_dir_all(&out).unwrap();
        let env = super::super::models::Env::system(std::env::var("BACKPLANE_KICAD_CLI").ok().as_deref().map(Path::new));
        let cache = super::super::models::Cache::standard();
        for path in list.split(':').filter(|p| !p.is_empty()) {
            let stem = Path::new(path).file_stem().unwrap().to_string_lossy().into_owned();
            let made = board_model(&std::fs::read(path).unwrap()).unwrap();
            std::fs::write(out.join(format!("{stem}.native.glb")), super::super::glbw::glb(&made.layers, &stem)).unwrap();
            let dir = board_dir(path);
            let emb = super::super::models::embedded(&std::fs::read(path).unwrap_or_default(), &super::super::models::Cache::standard().embedded_dir());
            let plan = plan(&made.board, made.seat, &|raw: &str| super::super::models::resolve_in(raw, &dir, &env, &emb));
            let td = crate::plat::tmp::dir("pcb3d-dump");
            let tools = super::super::super::stepglb::machine(&td);
            parts("2|/r|", "", &plan, 0, &cache, &tools, &std::sync::atomic::AtomicBool::new(false), &|_f: Vec<u8>| {}, &|_| {}); // the cache warm, every model converted
            let side: std::collections::HashMap<&str, &str> = made.board.footprints.iter().map(|f| (f.reference.as_str(), if f.side == Side::Bottom { "B" } else { "F" })).collect();
            let ext = |ts: &[[i32; 9]], a: &[f32; 12]| {
                let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
                for t in ts { for k in 0..3 { let v = [t[3 * k] as f64, t[3 * k + 1] as f64, t[3 * k + 2] as f64];
                    for r in 0..3 { let w = (a[4 * r] as f64 * v[0] + a[4 * r + 1] as f64 * v[1] + a[4 * r + 2] as f64 * v[2] + a[4 * r + 3] as f64) * 0.01; lo[r] = lo[r].min(w); hi[r] = hi[r].max(w); } } }
                [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]]
            };
            let mut rows = vec![];
            for u in &plan.uses {
                let Ok(k) = super::super::models::key(&u.path) else { continue };
                let Some(Ok(g)) = cache.lookup(&k) else { continue };
                let ts = super::super::super::glb::tris(&std::fs::read(g).unwrap()).unwrap();
                let q = |v: f32| (v as f64 * 100.0).round() as i32;
                let ints: Vec<[i32; 9]> = ts.iter().map(|t| [q(t.a[0]), -q(t.a[1]), q(t.a[2]), q(t.b[0]), -q(t.b[1]), q(t.b[2]), q(t.c[0]), -q(t.c[1]), q(t.c[2])]).collect();
                for (r, a) in u.refs.iter().zip(&u.at) { rows.push(serde_json::json!({"ref": r, "side": side.get(r.as_str()).copied().unwrap_or("?"), "box": ext(&ints, a), "model": u.path.to_string_lossy()})); }
            }
            let cube: Vec<[i32; 9]> = vec![[0, 0, 0, 1000, 1000, 1000, 0, 0, 0]];
            for (r, a) in &plan.boxes { rows.push(serde_json::json!({"ref": r, "side": side.get(r.as_str()).copied().unwrap_or("?"), "box": ext(&cube, a), "model": "box"})); }
            std::fs::write(out.join(format!("{stem}.parts.json")), serde_json::to_string_pretty(&rows).unwrap()).unwrap();
            eprintln!("{stem}: {} parts placed", rows.len());
        }
    }

}
