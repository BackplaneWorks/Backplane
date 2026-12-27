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
    /// what was meshed, for the tests that look at each layer (a model read back has none)
    #[cfg(test)] pub layers: Vec<super::Layer>,
    /// parse and mesh, ms
    pub ms: (f64, f64),
    /// what `plot` is without, because the board is so large
    pub without: Without,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Without { Nothing, Lettering, Silkscreen }
/// The most triangles the apps take for one model (their own constant, in each of them): one over it is refused there.
pub const APPS_TRIS: usize = (64 << 20) / 84;
/// A board over APPS_TRIS even at the coarsest detail: its silkscreen lettering is left out, or all of the silkscreen when which strokes are letters is not known.
fn lighter(b: &Board) -> (Board, Without) {
    let mut o = b.clone();
    if b.lettering.is_empty() { o.silk.clear(); return (o, Without::Silkscreen) }
    for r in b.lettering.iter().rev() { o.silk.drain(r.clone()); }
    o.lettering.clear();
    (o, Without::Lettering)
}
/// What the apps draw of a board meshed as `layers`: all of it, or, when that is over `most`, the board made lighter.
fn plot_for(b: &Board, layers: &[super::Layer], budget: usize, most: usize) -> (Plot, Without) {
    let plot = |ls: &[super::Layer]| solid::plot(solid::of(&super::glbw::tris(ls)));
    let whole = plot(layers);
    if b.silk.is_empty() || whole.solid.as_ref().is_none_or(|s| s.n as usize <= most) { return (whole, Without::Nothing) }
    let (light, without) = lighter(b);
    let mut p = plot(&mesh::layers_within(&light, budget));
    if let Some(s) = p.solid.as_mut() { s.without = word(without) }
    (p, without)
}
/// What the apps are told of it (the model's `without`), for them to say in the person's language.
fn word(w: Without) -> &'static str { match w { Without::Nothing => "", Without::Lettering => "lettering", Without::Silkscreen => "silkscreen" } }
/// What the 3D view says of a board drawn without something ("" for one drawn whole).
pub fn without_note(w: Without) -> &'static str {
    match w { Without::Nothing => "", Without::Lettering => "This board is very large: its lettering is left out in 3D", Without::Silkscreen => "This board is very large: its silkscreen is left out in 3D" }
}
/// Why a board of `n` triangles is not sent: None when the apps take it.
pub fn too_large(n: u64) -> Option<String> {
    (n > APPS_TRIS as u64).then(|| format!("This board is too large to show in 3D: it needs {n} triangles, and the apps take at most {APPS_TRIS}"))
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
#[cfg(test)]
pub fn board_model(bytes: &[u8]) -> Result<Made, String> { board_model_in(bytes, &models_dir()) }
/// `board_model`, a board's own models written into `models`.
#[cfg(test)]
pub fn board_model_in(bytes: &[u8], models: &Path) -> Result<Made, String> {
    board_model_with_meta_in(bytes, None, models)
}
/// Every board meshed, for the tests that count them.
#[cfg(test)] pub static MESHED: std::sync::Mutex<Vec<Vec<u8>>> = std::sync::Mutex::new(vec![]);
/// `board_model_in`, optionally applying companion `<board>.kicad_pcb.backplane.json` rigid-flex regions.
pub fn board_model_with_meta_in(bytes: &[u8], meta: Option<&[u8]>, models: &Path) -> Result<Made, String> {
    #[cfg(test)] MESHED.lock().unwrap().push(bytes.to_vec());
    let t = Instant::now();
    let mut board = read_board(bytes, models)?;
    if let Some(m) = meta { board.flex_regions = parse::parse_board_structure(m); }
    let parse_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let layers = mesh::layers_within(&board, board_budget(&board));
    let (plot, without) = plot_for(&board, &layers, board_budget(&board), APPS_TRIS);
    let mesh_ms = t.elapsed().as_secs_f64() * 1000.0;
    let seat = seat_of(&layers, &board);
    Ok(Made { plot, board, seat, #[cfg(test)] layers, ms: (parse_ms, mesh_ms), without })
}

/// The most triangles the board's own model may take: all a board needs, unless it has so many parts with models that they need the room
/// (a board's part models are drawn in the same budget, MOST_TRIS, and what does not fit is boxes).
pub fn board_budget(b: &Board) -> usize {
    let parts = b.footprints.iter().filter(|f| f.models.iter().any(|m| !m.hide && !m.path.trim().is_empty())).count();
    if parts > 150 { mesh::MOST_TRIS_WITH_PARTS } else { mesh::MOST_TRIS }
}
/// `board_model` for a board's file, with its companion `<board>.kicad_pcb.backplane.json` rigid-flex regions, kept by content across restarts,
/// worktrees and saved versions: the solid and the seat are read back (Thunderscope: 1.7 s to mesh, a few ms to read 6 MB), and only the
/// board's footprints are parsed to plan its parts.
pub fn board_model_saved(bytes: &[u8], meta: Option<&[u8]>) -> Result<Made, String> {
    board_model_saved_in(bytes, meta, &Path::new(&super::super::stepglb::cache_dir()).join("boards"), &models_dir())
}
/// What a board's own model is made of, as a name: the file's content, its companion's and the reader's limits. A save that changes nothing keeps it.
pub fn content_key(bytes: &[u8], meta: Option<&[u8]>) -> String {
    // an Altium board's model is the Altium reader's: its version is in the name, so a reader that draws more makes it again
    let reader = if crate::files::altium::is_cfb(bytes) { crate::files::altium::board3d::VERSION } else { "" };
    let meta_tag = match meta {
        Some(m) if !m.is_empty() => format!("-m{:016x}-{}", super::super::plot::mesh_id(m), m.len()),
        _ => String::new(),
    };
    format!("{reader}{}-{}-{:016x}-{}{meta_tag}", mesh::MOST_TRIS, mesh::MOST_TRIS_WITH_PARTS, super::super::plot::mesh_id(bytes), bytes.len())
}
/// `board_model_saved`, kept in `dir`, a board's own models written into `models`.
fn board_model_saved_in(bytes: &[u8], meta: Option<&[u8]>, dir: &Path, models: &Path) -> Result<Made, String> {
    let file = dir.join(format!("board-solid-v6-{}.bin", content_key(bytes, meta)));
    if let Some((so, seat, without)) = std::fs::read(&file).ok().and_then(|b| read_kept(&b)) {
        let t = Instant::now();
        let mut board = read_board_footprints(bytes, models)?;
        if let Some(m) = meta { board.flex_regions = parse::parse_board_structure(m); }
        return Ok(Made { plot: solid::plot(Some(so)), board, seat, #[cfg(test)] layers: vec![], ms: (t.elapsed().as_secs_f64() * 1000.0, 0.0), without });
    }
    let made = board_model_with_meta_in(bytes, meta, models)?;
    if let Some(so) = &made.plot.solid {
        let _ = std::fs::create_dir_all(dir);
        let tmp = file.with_extension(format!("bin.{}.part", std::process::id()));
        if std::fs::write(&tmp, write_kept(so, made.seat, made.without)).is_err() || crate::plat::fs::rename(&tmp, &file).is_err() { let _ = std::fs::remove_file(&tmp); }
        prune_kept(dir, 24);
    }
    Ok(made)
}
fn write_kept(so: &super::super::plot::Solid, seat: (f64, f64), without: Without) -> Vec<u8> {
    let mut o = Vec::with_capacity(48 + so.d.len());
    o.extend(match without { Without::Nothing => b"BPS1", Without::Lettering => b"BPS2", Without::Silkscreen => b"BPS3" }); o.extend(so.n.to_le_bytes()); for v in so.b { o.extend(v.to_le_bytes()) }
    o.extend(seat.0.to_le_bytes()); o.extend(seat.1.to_le_bytes()); o.extend(&so.d);
    o
}
fn read_kept(b: &[u8]) -> Option<(super::super::plot::Solid, (f64, f64), Without)> {
    if b.len() < 48 { return None }
    let without = match &b[..4] { b"BPS1" => Without::Nothing, b"BPS2" => Without::Lettering, b"BPS3" => Without::Silkscreen, _ => return None };
    let u = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let f = |i: usize| f64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let (n, bx) = (u(4), std::array::from_fn(|k| u(8 + 4 * k)));
    // (one kept whole by an older hub that no app takes is made again)
    if n == 0 || (without == Without::Nothing && n as usize > APPS_TRIS) { return None }
    Some((super::super::plot::Solid { n, b: bx, d: b[48..].to_vec(), faces: vec![], without: word(without), short: None }, (f(32), f(40)), without))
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

/// A GLB earlier versions wrote of a board after its saves, which nothing read: `board-native-v<1..5>-<the board's path, 8 hex>.<revision>.glb`.
/// (The revision is letters, digits and dots, and empty when the board's times could not be read.)
fn is_old_glb(name: &str) -> bool {
    let Some((v, rest)) = name.strip_prefix("board-native-v").and_then(|r| r.strip_suffix(".glb")).and_then(|r| r.split_once('-')) else { return false };
    let Some((board, rev)) = rest.split_once('.') else { return false };
    matches!(v, "1" | "2" | "3" | "4" | "5") && board.len() == 8 && board.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
        && rev.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.')
}
/// Takes those files out of the models cache `dir`: plain files directly in it, no link and no folder, nothing else there; a few hundred at a
/// time with a `pause` between. One that cannot be removed stays. How many went, and their bytes.
pub fn drop_old_glbs(dir: &Path, pause: std::time::Duration) -> (usize, u64) {
    let old: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_str().is_some_and(is_old_glb) && e.file_type().is_ok_and(|t| t.is_file())).map(|e| e.path()).collect();
    let (mut n, mut bytes) = (0, 0);
    for (k, some) in old.chunks(300).enumerate() {
        if k > 0 { std::thread::sleep(pause) }
        for f in some { let size = std::fs::symlink_metadata(f).map_or(0, |m| m.len()); if std::fs::remove_file(f).is_ok() { n += 1; bytes += size } }
    }
    (n, bytes)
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
pub const MOST_TRIS: u64 = APPS_TRIS as u64 - 40_000;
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
                let fits = budget.try_update(Relaxed, Relaxed, |b| (cost <= b && (lod == 3 || cost * 3 <= b)).then(|| b - cost)).is_ok();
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

    /// A board over what the apps take is drawn without its lettering (the outlines stay), or without its silkscreen when the letters are not known; one
    /// within it is drawn whole. Kept models say which, and one an older hub kept that no app takes is made again.
    #[test] fn a_board_too_large_for_the_apps_loses_its_lettering_and_nothing_else() {
        let b = super::super::parse::board(br#"(kicad_pcb (version 20240108) (general (thickness 1.6)) (gr_rect (start 0 0) (end 40 20) (layer "Edge.Cuts"))
            (gr_line (start 1 1) (end 9 1) (stroke (width 0.12)) (layer "F.SilkS"))
            (gr_text "MAINBOARD" (at 20 10) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))
            (gr_line (start 1 2) (end 9 2) (stroke (width 0.12)) (layer "B.SilkS"))
            (gr_text "REV A" (at 20 14) (layer "B.SilkS") (effects (font (size 1 1) (thickness 0.15)))))"#).unwrap();
        assert_eq!(b.lettering.len(), 2);
        let (light, w) = lighter(&b); assert_eq!((light.silk.len(), w), (2, Without::Lettering));
        assert!(light.silk.iter().all(|(_, s)| matches!(s, super::super::Shape::Seg { w, .. } if *w == 0.12)), "{:?}", light.silk);
        let (none, w) = lighter(&Board { lettering: vec![], ..b.clone() }); assert_eq!((none.silk.len(), w), (0, Without::Silkscreen));
        let layers = mesh::layers_within(&b, mesh::MOST_TRIS); let bytes = |p: &Plot| { let s = p.solid.as_ref().unwrap(); (s.n, s.d.clone()) };
        let whole = solid::plot(solid::of(&super::super::glbw::tris(&layers))); let n = bytes(&whole).0 as usize;
        let (same, w) = plot_for(&b, &layers, mesh::MOST_TRIS, n); assert_eq!((bytes(&same), w), (bytes(&whole), Without::Nothing));
        let (less, w) = plot_for(&b, &layers, mesh::MOST_TRIS, n - 1); assert_eq!(w, Without::Lettering); assert!(bytes(&less).0 < bytes(&whole).0);
        // the apps are told on the model itself, also when it is read back; a board drawn whole says nothing
        let told = |p: &Plot| p.solid.as_ref().unwrap().without; assert_eq!((told(&whole), told(&less)), ("", "lettering"));
        assert_eq!(bytes(&less), bytes(&solid::plot(solid::of(&super::super::glbw::tris(&mesh::layers(&light))))));
        for w in [Without::Nothing, Without::Lettering, Without::Silkscreen] { assert_eq!(read_kept(&write_kept(less.solid.as_ref().unwrap(), (1.0, 2.0), w)).unwrap().2, w); }
        assert_eq!(read_kept(&write_kept(less.solid.as_ref().unwrap(), (1.0, 2.0), Without::Silkscreen)).unwrap().0.without, "silkscreen");
        let mut big = less.solid.clone().unwrap(); big.n = APPS_TRIS as u32 + 1;
        assert!(read_kept(&write_kept(&big, (1.0, 2.0), Without::Nothing)).is_none()); assert!(read_kept(&write_kept(&big, (1.0, 2.0), Without::Lettering)).is_some());
        assert_eq!(too_large(APPS_TRIS as u64), None);
        assert_eq!(too_large(1_000_000).unwrap(), "This board is too large to show in 3D: it needs 1000000 triangles, and the apps take at most 798915");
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

    /// The files nothing reads go, all of them and only those: every near miss in the models cache stays.
    #[test] fn only_the_old_board_glbs_are_taken_away() {
        let td = crate::plat::tmp::dir("pcb3d-old-glb"); let none = std::time::Duration::ZERO;
        let mut old: Vec<String> = ["board-native-v5-0a1b2c3d.180000.60000.00ff.12.glb", "board-native-v4-50c6ce53.66306.654.30.17.14.17.14.glb", "board-native-v2-0a1b2c3e.x.glb",
            "board-native-v3-0a1b2c3d.1.glb", "board-native-v1-0a1b2c3d.1.glb", "board-native-v2-0a1b2c3e..glb"].map(String::from).to_vec();
        old.extend((0..700).map(|k| format!("board-native-v5-{k:08x}.7.glb"))); // more than one go
        let stay = ["board-0a1b2c3d.glb", "part-12.glb", "sc-1.glb", "my-board-native-v5-0a1b2c3d.1.glb", "xboard-native-v5-0a1b2c3d.1.glb", "board-solid-v5-0a1b2c3d.1.glb",
            "board-native-v6-0a1b2c3d.1.glb", "board-native-v55-0a1b2c3d.1.glb", "board-native-v0-0a1b2c3d.1.glb", "board-native-v-0a1b2c3d.1.glb", "board-native-0a1b2c3d.1.glb",
            "board-native-v5-0a1b2c3.1.glb", "board-native-v5-0a1b2c3dd.1.glb", "board-native-v5-0a1b2c3g.1.glb", "board-native-v5-0A1B2C3D.1.glb", "board-native-v5-0a1b2c3d.glb",
            "board-native-v5-0a1b2c3d.1-2.glb", "board-native-v5-0a1b2c3d.1 (copy).glb", "board-native-v5-0a1b2c3d.1.glb.7.part", "board-native-v5-0a1b2c3d.1.glb.bak", "board-native-v5-0a1b2c3d.1.glb~"];
        for f in old.iter().map(String::as_str).chain(stay) { std::fs::write(td.join(f), "12345").unwrap() }
        let folder = "board-native-v5-0a1b2c3f.1.glb";
        for d in ["boards", folder] { std::fs::create_dir(td.join(d)).unwrap(); std::fs::write(td.join(d).join(&old[0]), "1").unwrap() }
        #[allow(unused_mut)] let mut want: Vec<&str> = stay.into_iter().chain(["boards", folder]).collect();
        // a link with such a name stays, and so does what it leads to
        let far = crate::plat::tmp::dir("pcb3d-old-glb-far"); std::fs::write(far.join(&old[1]), "1").unwrap();
        #[cfg(unix)] for (l, to) in [("board-native-v5-0a1b2c40.1.glb", far.join(&old[1])), ("board-native-v5-0a1b2c41.1.glb", far.to_path_buf())] { std::os::unix::fs::symlink(to, td.join(l)).unwrap(); want.push(l) }
        assert_eq!(drop_old_glbs(&td, none), (old.len(), 5 * old.len() as u64));
        let mut left: Vec<String> = std::fs::read_dir(&td).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(); left.sort(); want.sort();
        assert_eq!(left, want);
        assert!(td.join("boards").join(&old[0]).exists() && td.join(folder).join(&old[0]).exists() && far.join(&old[1]).exists());
        assert_eq!((drop_old_glbs(&td, none), drop_old_glbs(&td.join("none"), none)), ((0, 0), (0, 0)));
        for d in [&td, &far] { let _ = std::fs::remove_dir_all(d); }
    }

    /// A save that changes nothing gives the file new times: its model is read back, not meshed. Its companion file or the board changed,
    /// or its kept file gone: meshed.
    #[test] fn a_board_saved_unchanged_is_not_meshed_again() {
        let td = crate::plat::tmp::dir("pcb3d-same"); let pcb = td.join("b.kicad_pcb"); let path = pcb.to_string_lossy().into_owned();
        // content no other test meshes: MESHED is every test's
        let text = format!("(kicad_pcb (version 20240108) (generator \"{path}\") (layers (0 \"F.Cu\" signal) (44 \"Edge.Cuts\" user)) (gr_rect (start 0 0) (end 20 20) (stroke (width 0.15) (type solid)) (fill none) (layer \"Edge.Cuts\")))");
        let save = |t: &str, meta: Option<&[u8]>| {
            let tmp = pcb.with_extension("tmp"); std::fs::write(&tmp, t).unwrap(); std::fs::rename(&tmp, &pcb).unwrap();
            let n = || MESHED.lock().unwrap().iter().filter(|b| b.windows(path.len()).any(|w| w == path.as_bytes())).count();
            let before = n();
            let made = board_model_saved_in(&std::fs::read(&pcb).unwrap(), meta, &td.join("boards"), &td.join("models")).unwrap();
            (n() - before, made.plot.solid.unwrap().d, made.seat)
        };
        let first = save(&text, None); assert_eq!(first.0, 1);
        for _ in 0..3 { let again = save(&text, None); assert_eq!((again.0, &again.1, again.2), (0, &first.1, first.2)) }
        assert_eq!(save(&text, Some(b"{}")).0, 1, "its companion file is part of the model");
        let wide = save(&text.replace("(end 20 20)", "(end 25 20)"), None); assert!(wide.0 == 1 && wide.1 != first.1);
        // nothing but the kept model is written for a board: no file beside it that nobody reads
        let kept: Vec<String> = std::fs::read_dir(&td).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != "b.kicad_pcb").collect();
        assert_eq!(kept, ["boards"]);
        assert!(std::fs::read_dir(td.join("boards")).unwrap().flatten().all(|e| e.file_name().to_string_lossy().starts_with("board-solid-v6-")));
        std::fs::remove_dir_all(td.join("boards")).unwrap(); assert_eq!(save(&text, None).0, 1, "its kept solid is gone");
    }
}
