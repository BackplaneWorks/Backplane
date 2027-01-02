//! server/plot's actor in Rust: the board, schematic and 3D sources the clients watch (`kicad.watch`), polled every
//! 150 ms while any is watched, each changed file read, the plot sent to each client as the delta against what that client
//! holds. Every source (boards, schematics, sheet trees, info lookups: kicad/plotread.rs; 3D models:
//! kicad/solidread.rs) is read in this process, on blocking threads, at most `READERS` at once and one
//! 3D model at a time.
//! Not ported yet: web stamps. A split view (`kicad.watch` kind "split") watches the schematic, board and 3D model at once (`watch_split`).
use super::{pcb3d, plot::{self, Plot}, plotgen, plotread, project, solid, solidread, stepglb};
use crate::{api::{Caller, Fut, RpcHandler}, hub::{Hub, Pushed}};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex}, time::Duration};

mod selection;

const READERS: usize = 2;
/// The most Mech parts meshed ahead when one is shown.
const WARM_MECH: usize = 24;
const POLL_MS: u64 = 150;
/// A quiet stretch waits longer between looks, up to this (watch.wait.adapt): a view open with nothing happening — the person
/// looking at a finished board — then stats nothing like an agent at work does, and every save lands a change, which resets the
/// pace, so what the person watches moves as fast as while the agent works. The first change after a quiet stretch is seen up to
/// POLL_MAX late once; on a big board the parse costs more than that.
const POLL_MAX: u64 = 600;
/// The most triangles a STEP's streamed batch carries in one part frame (about 16 bytes each: well under the hub's outbox and a phone's
/// socket); a bigger batch is not streamed, the whole model brings it.
const STREAM_PART_TRIS: usize = 300_000;
/// A part frame's placement of a STEP's streamed batch: none (solid::part_mesh is already the model's own integers).
const IDENTITY: [f32; 12] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.];
const KEPT: usize = 16; // sources no client watches are kept (plots included): Src.kept
const VERSIONS_KEPT: usize = 8; // saved versions no view watches: Src.versions.kept
/// How often a view waiting for its project's first board or schematic looks for it (watch.wait.adapt keeps this a second
/// whatever the poll's own pace is).
const WAIT_EVERY: Duration = Duration::from_secs(1);
/// How long the poll waits for the folders it looks at; one that takes longer is left behind until it has answered.
const LOOK: Duration = Duration::from_millis(200);
/// How long a watch waits for its folder in the window's loop, before that goes on without it (`away`).
const HERE: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Stamp { pub(crate) rev: String, ok: bool }
pub fn stamp(path: &str) -> Stamp { stamp_in(path, None) }
pub fn stamp_in(path: &str, root: Option<&std::path::Path>) -> Stamp {
    #[cfg(test)] if let Some(r) = root { crate::files::reach::tests::held(&r.to_string_lossy()) }
    // a Gerber set's folder: its files' stamps (an export rewrites them in place), bounded by project root when provided
    if std::path::Path::new(path).is_dir() { return Stamp { rev: super::gerber::set_stamp_in(std::path::Path::new(path), root), ok: true } }
    // a set compared with its board: both, bounded by project root when provided
    if let Some(r) = path.strip_prefix(super::gerber::CMP) {
        let (a, b) = r.split_once('\n').unwrap_or((r, ""));
        let b_rev = match root {
            Some(rt) => crate::plat::fs::canonicalize(rt).ok().and_then(|cr| super::gerber::canon_in(std::path::Path::new(b), &cr)).map(|cb| stamp(&cb.to_string_lossy()).rev).unwrap_or_default(),
            None => stamp(b).rev,
        };
        return Stamp { rev: format!("{}{}", super::gerber::set_stamp_in(std::path::Path::new(a), root), b_rev), ok: true }
    }
    // an assembly shows its boards: a save of one is a change of it
    if solidread::is_assembly(path) {
        let mut own = file_stamp(path);
        if own.ok { for b in solidread::assembly_boards(path) { own.rev.push_str(&format!("|{}", file_stamp(&b.to_string_lossy()).rev)); } }
        return own
    }
    // A formatting-only project save changes a schematic plot too.
    if path.ends_with(".kicad_sch") {
        if let Some(pro) = plotread::schematic_project(std::path::Path::new(path), root) {
            let mut sheet = file_stamp(path);
            if sheet.ok { sheet.rev.push_str(&format!("|{}", file_stamp(&pro.to_string_lossy()).rev)); }
            return sheet
        }
    }
    file_stamp(path)
}
/// `stamp_in` on a thread that may wait ("": no root).
async fn stamp_apart(path: &str, root: &str) -> Stamp {
    let (f, r) = (path.to_string(), root.to_string());
    crate::files::reach::blocking(move || stamp_in(&f, (!r.is_empty()).then(|| std::path::Path::new(&r)))).await
}
/// Keep both revision checks and a standalone model read on the same blocking worker.
/// A save during conversion must still invalidate the result before publication.
fn stamped_read<T>(file: &str, root: &str, read: impl FnOnce() -> T) -> (Stamp, T, Stamp) {
    let dir = (!root.is_empty()).then(|| std::path::Path::new(root));
    let before = stamp_in(file, dir);
    let result = read();
    (before, result, stamp_in(file, dir))
}
/// A source as the poll looks at it: its key, the read it was at and its file; and what was found there.
type Look = (String, u64, String);
type Found = Vec<(Look, Stamp)>;
/// The stamps of one folder's sources.
fn look_at(root: &str, files: Vec<Look>) -> Found {
    let rt = (!root.is_empty()).then(|| std::path::Path::new(root)); let mut circuit: Option<Stamp> = None;
    files.into_iter().map(|l| {
        let now = if super::tscircuit::is_source(&l.2) { circuit.get_or_insert_with(|| Stamp { rev: super::tscircuit_inputs::revision(std::path::Path::new(root)), ok: true }).clone() } else { stamp_in(&l.2, rt) };
        (l, now)
    }).collect()
}
pub(crate) fn file_stamp(path: &str) -> Stamp {
    use crate::plat::fs::MetadataExt;
    // FS.revision: "dev:ino:size:mtime s:ns:ctime s:ns" (a same-size save within a second still changes it)
    match std::fs::metadata(path) { Ok(m) => Stamp { rev: format!("{}:{}:{}:{}:{}:{}:{}", m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()), ok: true }, Err(_) => Stamp::default() }
}
/// A saved version or a comparison: immutable, read once.
pub fn is_version(path: &str) -> bool { path.starts_with("git\t") || path.starts_with("diff\n") }
pub fn solid_kind(k: u32) -> bool { matches!(k, 2..=4) }
/// The box a refine meshes finer: the sphere at `at` of radius `r`, out to a grid of the next power of two above its size, so views a
/// little apart share one refined mesh (it is cached by the box). Millimetres: x0 y0 z0 x1 y1 z1.
pub fn focus_box(at: [f64; 3], r: f64) -> [f64; 6] {
    let q = (2.0 * r.max(0.01)).log2().ceil().exp2();
    let lo = at.map(|v| ((v - r) / q).floor() * q); let hi = at.map(|v| ((v + r) / q).ceil() * q);
    [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]]
}
/// Whether box `a` lies inside box `b`.
pub fn within(a: [f64; 6], b: [f64; 6]) -> bool { (0..3).all(|k| a[k] >= b[k] && a[k + 3] <= b[k + 3]) }
/// How long a 3D source's first read should take (ms; 0: not worth saying), by the tool that will mesh a STEP not meshed yet:
/// backplane-step2glb about 50 ms and 0.12 s a megabyte (measured 2026-11-11: a 9 MB board 1.2 s, a 5.6 MB assembly 0.7 s), FreeCAD its
/// start (about 2.5 s) and 0.35 s a megabyte (2026-11-09: a 7.4 MB connector 3.3 s, a 10 MB assembly 5.5 s). After that, the last read's time.
pub fn first_estimate(kind: u32, file: &str, tools: &[stepglb::Mesher]) -> u64 {
    if !solidread::is_step(file) || solidread::known(kind, file) > 0 { return 0 }
    let mb = std::fs::metadata(file).map_or(0, |m| m.len()) as f64 / 1048576.0;
    match tools.first() { Some(stepglb::Mesher::Step2glb(_)) => (50.0 + 120.0 * mb) as u64, _ => (2500.0 + 350.0 * mb) as u64 }
}
/// What the hub is doing to make a 3D source's model, in the person's words: `native` a board made here (pcb3d), `cached` a converted model already kept.
pub fn stage_text(kind: u32, file: &str, native: bool, cached: bool, tools: &[stepglb::Mesher]) -> String {
    let path = file.rsplit(['\t', '\n']).next().unwrap_or(file);
    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tool = match tools.first() { Some(stepglb::Mesher::Step2glb(_)) => "OpenCascade", Some(stepglb::Mesher::FreeCad { .. }) => "FreeCAD", None => "" };
    if native { return format!("Making the board's 3D model from {name}…") }
    if cached || solidread::is_other_cad(path) || path.to_ascii_lowercase().ends_with(".glb") { return format!("Reading {name}…") }
    if solidread::is_step(path) { return if tool.is_empty() { format!("Meshing {name}…") } else { format!("Meshing {name} with {tool}…") } }
    if solidread::is_assembly(path) { return format!("Putting the boards of {name} together…") }
    let _ = kind; format!("Exporting the board's 3D model with KiCad (kicad-cli)…")
}
/// Whether a failed plot/3D read (`none`) is retryable by the client (missing files, unsupported formats and permission errors are permanent).
pub fn is_retryable_err(why: &str) -> bool {
    if why.is_empty() || why.starts_with("@bp.file-missing:") { return false }
    let low = why.to_ascii_lowercase();
    !["too large", "too big", "not found", "no such file", "does not exist", "unsupported", "permission denied"].iter().any(|p| low.contains(p))
}
pub fn key(kind: u32, root: &str, path: &str) -> String { format!("{kind}|{root}|{path}") }
/// An Altium board file (.PcbDoc, any case): read by altium/pcb.rs
pub fn is_altium_board(p: &str) -> bool { p.to_ascii_lowercase().ends_with(".pcbdoc") }
// A chunk offer lives only on the request that supplied it. Concurrent,
// split, implicit and early-return watches cannot inherit another offer.
fn kept_chunks(p: &Value) -> std::collections::HashSet<u64> {
    p.get("keptChunks").and_then(Value::as_array).into_iter().flatten()
        .take(4096).filter_map(Value::as_str).filter_map(|h| u64::from_str_radix(h, 16).ok()).collect()
}

pub fn kind_of(name: &str) -> Option<u32> { Some(match name { "board" => 0, "schematic" => 1, "3d" => 2, "3d-bare" => 3, "3d-full" => 4, "board-net" => plotgen::NETCOLOR, _ => return None }) }

/// How long the next poll waits: a change puts the pace back to fast at once (the agent is at work; a source's first stamp is a
/// change, so a fresh watch starts fast); a quiet tick grows it by half, up to POLL_MAX. 150 -> 225 -> 337 -> 505 -> 600.
pub fn next_wait(wait: u64, changed: bool) -> u64 { if changed { POLL_MS } else { (wait * 3 / 2).min(POLL_MAX) } }

#[derive(Default)]
/// `parts`: a board model's part frames so far (the one that starts them first), `stop` its stream's (set when another replaces it)
/// `focus`: a STEP the person zoomed in on, refined around this box (kicad.refine): read at that detail from then on
/// `made_of`: the content `plot` was made from (plotread::read_board), None when it is not known: a save with the same content keeps the plot
/// `index`: a 2D plot's info text until it is in its info file (`write_index`): the picture goes out first, and what is asked of it meanwhile is answered from here
/// `asked`: the person asked for this model past the size limit (kicad.big, "Load it anyway"): read up to `solid::MOST_ASKED` from then on
struct Src { kind: u32, root: String, file: String, stamp: Option<Stamp>, busy: bool, read_gen: u64, plot: Option<Arc<Plot>>, made_of: Option<plotread::Sum>, again: bool, parts: Vec<Arc<Vec<u8>>>, stop: Option<Arc<std::sync::atomic::AtomicBool>>, focus: Option<[f64; 6]>, index: Option<Arc<String>>, asked: bool, /** a STEP's rough first picture, until its model is there (`first_picture`) */ rough: Option<Arc<Plot>> }
/// `kept`: the id (`plot::mesh_id`) of the model the client already holds from an earlier visit; that model is not sent again
/// `parts_at`: how many of its source's part frames this watcher has been sent
/// `late`: its client had no room for the picture, model or parts now (it has not read the last ones yet): `catch_up` sends what is newest then
struct Sub { key: String, held: Vec<plot::Chunk>, mesh: Option<Arc<Plot>>, fresh: bool, plot_id: u64, kept: u64, kept_chunks: std::collections::HashSet<u64>, with_chunk_hashes: bool, parts_at: usize, late: bool, /** the 3D model this client was sent last and how it was written: what a patch is made from (`State::patches`) */ base: Option<(Arc<Plot>, Form)>, /** this client shows the source's rough picture: its model comes next, no part frames over it */ rough: bool }
/// A view opened on a project that has no board or schematic yet ("No schematic in this project yet"): what it asked for, kept so the
/// drawing appears by itself when an agent makes the file (`poll` looks for it; any other watch or a stop by that client ends the wait).
#[derive(Clone, Debug, PartialEq)]
struct Wait { kind: u32, root: String, tree: String }
/// The project's own file a view of `kind` shows ("" while the project has none): its schematic, or its board (the 3D views too).
fn own_file(kind: u32, root: &str) -> String { let f = project::read(root); if kind == 1 { f.sch } else { f.pcb } }
/// A drawing's info text: still in memory, or in its file.
enum Index { Kept(Arc<String>), File(PathBuf) }
impl Index {
    fn read(&self) -> std::io::Result<String> { match self { Index::Kept(t) => Ok(t.to_string()), Index::File(f) => std::fs::read(f).map(|b| String::from_utf8_lossy(&b).into_owned()) } }
    fn text(&self) -> String { self.read().unwrap_or_default() }
}
/// The longest a board's background 3D is put off for its 2D picture while saves keep coming (`pay_warm`).
const WARM_LATEST: Duration = Duration::from_secs(5);
/// A board's own 3D model is made ahead after every save only while its 3D view was on show within this time (it was over half of a save's
/// processor time for people who only look at the board).
const SEEN_3D: Duration = Duration::from_secs(15 * 60);
/// Else once, when the board has been still this long: no save, no agent holding it, and a client still showing it in 2D.
const STILL: Duration = Duration::from_secs(2 * 60);
#[derive(Default)]
/// `writing`: the sources whose info text is being written to its file (one writer each: `write_index`)
/// `warm_owed`: each board whose background 3D waits for its 2D picture, since when; `warm_turns`: one background 3D a board at a time
/// `prewarmed`: each board whose part models were queued for conversion, by the revision it was then (pcb3d::stream::prewarm), and whether its own model was
/// made ahead with them
/// `seen_3d`: the boards whose 3D view was on show within SEEN_3D: None while it is, else when the last client left it
/// `later`: each board whose own model waits until it has been `still` that long: one timer a board
/// `took`: how long the last read of each 3D source's file took (ms), told as the estimate of the next one
/// `mech_warming`: the projects whose Mech parts are being meshed ahead (warm_mech)
/// `places`: the clients that put equal parts at their places themselves (`viewer.watch {places}`: plot::short_frame)
/// `patches`: the clients that take a changed 3D model as a patch of the one they hold (`viewer.watch {patch}`: wire/bytepatch.rs)
/// `packs`: the clients that read packed meshes (`viewer.watch {pack}`: plot::packed_frame)
/// `waiting`: the clients whose view shows "no board/schematic yet", `looking`: the projects being looked at for them
/// `away`: the clients whose view waits for a folder that does not answer, each with the number of that watch
/// `warming`: each board's prewarm converting now, by its file: its stop, set when the board's 3D view starts its own parts (start_parts)
struct State { /** the clients that show a STEP roughly first, then as meshed (`viewer.watch {levels}`), each with the most triangles of the rough one */ levels: HashMap<u64, usize>, /** the clients a `catch_up` waits for, one each */ catching: std::collections::HashSet<u64>, writing: std::collections::HashSet<String>, warm_owed: HashMap<String, (std::time::Instant, bool)>, seen_3d: HashMap<String, Option<std::time::Instant>>, later: HashMap<String, tokio::task::AbortHandle>, still: Duration, warm_turns: HashMap<String, Arc<tokio::sync::Mutex<()>>>, srcs: HashMap<String, Src>, subs: HashMap<u64, Vec<Sub>>, /** per client, the 3D models it stopped watching (key, mesh sent, part frames sent), the newest last, at most LEFT_MODELS: taken up again only when the client says it still holds the model (`keptModels`) */ left: HashMap<u64, Vec<(String, Arc<Plot>, usize)>>, sets: HashMap<u64, Option<String>>, places: std::collections::HashSet<u64>, patches: std::collections::HashSet<u64>, packs: std::collections::HashSet<u64>, sheet_sent: HashMap<(u64, String), (String, String, Stamp)>, waiting: HashMap<u64, Wait>, looking: std::collections::HashSet<String>, away: HashMap<u64, u64>, aways: u64, polling: bool, idle: Vec<String>, prewarmed: HashMap<String, (String, bool)>, took: HashMap<String, u64>, mech_warming: std::collections::HashSet<String>, warming: HashMap<String, Arc<std::sync::atomic::AtomicBool>> }

/// A read that was stopped because nobody watched it any more (`LEFT_ALONE`).
const LEFT: i32 = 4;
/// How long nobody has to look at a STEP being meshed before that is stopped: a page reloading or a switch there and back goes on with it.
const LEFT_ALONE: Duration = if cfg!(test) { Duration::from_millis(600) } else { Duration::from_secs(3) };
impl State { fn form(&self, client: u64) -> Form { Form { short: self.places.contains(&client), pack: self.packs.contains(&client) } } }
/// How a client is sent a 3D model: with its equal parts written once (`short`), its meshes packed (`pack`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Form { short: bool, pack: bool }
/// A patch from the model `from` (as it was sent) to a newer one, as the frame that carries it.
/// `sent`: the form the newer one is in for the client then, which is not `form` when it does not pack.
struct ModelPatch { from: (Arc<Plot>, Form), form: Form, sent: Form, frame: Vec<u8> }
/// A 3D model's frame, its equal parts written once for a client that places them itself (`short`).
fn model_frame(ky: &str, so: &plot::Solid, short: bool) -> Vec<u8> {
    match &so.short { Some(s) if short => plot::short_frame(ky, so, s), _ => plot::solid_frame(ky, so) }
}
/// The packed frames of the models and parts on show, each made once: by the address of what it is made of (a Weak of it holds the
/// address, so no other can have it), `short` and the watch key embedded in the frame. Identical STEP copies can share a plot. None: it does not pack, and goes as it is.
#[derive(Default)]
struct Packs(Mutex<HashMap<(usize, bool, String), (std::sync::Weak<dyn std::any::Any + Send + Sync>, Option<Arc<Vec<u8>>>)>>);
impl Packs {
    fn have<T>(&self, of: &Arc<T>, short: bool, key: &str) -> Option<Arc<Vec<u8>>> { self.0.lock().unwrap().get(&(Arc::as_ptr(of) as usize, short, key.to_owned())).and_then(|p| p.1.clone()) }
    /// Made now unless it is there: a moment's work for a big model, so never under the state's lock.
    fn make<T: Send + Sync + 'static>(&self, of: &Arc<T>, short: bool, key: &str, plain: impl FnOnce() -> Vec<u8>) {
        let k = (Arc::as_ptr(of) as usize, short, key.to_owned());
        if self.0.lock().unwrap().contains_key(&k) { return }
        let made = plot::packed_frame(&plain()).map(Arc::new);
        let any: Arc<dyn std::any::Any + Send + Sync> = of.clone();
        let mut all = self.0.lock().unwrap(); all.retain(|_, p| p.0.strong_count() > 0); all.insert(k, (Arc::downgrade(&any), made));
    }
    fn model(&self, ky: &str, p: &Arc<Plot>, short: bool) { if let Some(so) = &p.solid { self.make(p, short && so.short.is_some(), ky, || model_frame(ky, so, short)) } }
    /// A model in this form, and the form it is in: plain when its packed frame is not made, or it does not pack.
    fn frame(&self, ky: &str, p: &Arc<Plot>, so: &plot::Solid, f: Form) -> (Vec<u8>, Form) {
        match f.pack.then(|| self.have(p, f.short && so.short.is_some(), ky)).flatten() { Some(b) => (b.to_vec(), f), None => (model_frame(ky, so, f.short), Form { pack: false, ..f }) }
    }
}

/// How many 3D models one client stopped watching are remembered as sent (a thread switched away from and back to: the desktop keeps a few).
pub const LEFT_MODELS: usize = 4;
/// The models of `had` this client stopped watching are remembered as sent, the oldest past LEFT_MODELS forgotten.
fn leave_models(left: &mut Vec<(String, Arc<Plot>, usize)>, had: Vec<(String, Arc<Plot>, usize)>) {
    for h in had { left.retain(|l| l.0 != h.0); left.push(h); }
    let over = left.len().saturating_sub(LEFT_MODELS); left.drain(..over);
}
/// What this client was sent of `ky` before it stopped watching it, taken up again when the client still holds that model (`holds`) and the
/// source's model is still the one sent (`now`: its current mesh, None when none is made yet: sent again). Else nothing: everything is sent.
fn take_left(left: &mut Vec<(String, Arc<Plot>, usize)>, ky: &str, holds: bool, now: Option<&[u8]>) -> Option<(Arc<Plot>, usize)> {
    let i = left.iter().position(|l| l.0 == ky)?;
    let (_, mesh, parts_at) = left.remove(i);
    (holds && now.is_some() && now == mesh.solid.as_ref().map(|so| so.d.as_slice())).then_some((mesh, parts_at))
}

/// The most distinct sources one client's `kicad.watch.set` holds.
pub const MAX_WATCH_SOURCES: usize = 12;
pub struct Plots { gen: std::sync::atomic::AtomicU64, st: Mutex<State>, dir: PathBuf, home: PathBuf, readers: tokio::sync::Semaphore, solid_readers: tokio::sync::Semaphore, solid: tokio::sync::Mutex<()>, /** how many 3D reads wait for `solid`: a model nobody looks at any more gives way to them sooner */ queued: std::sync::atomic::AtomicUsize, /** a test's own meshers */ #[cfg(test)] tools: Mutex<Option<Vec<stepglb::Mesher>>>, wake: Arc<tokio::sync::Notify>, packed: Packs }

fn plots_registry() -> &'static Mutex<HashMap<PathBuf, std::sync::Weak<Plots>>> {
    static R: std::sync::OnceLock<Mutex<HashMap<PathBuf, std::sync::Weak<Plots>>>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

/// Immediately notify the hub's `Plots` watcher that `path` was modified (e.g. after `kicad_edit` save or `embed` save event),
/// bypassing the poll backoff interval so the viewer refreshes in milliseconds.
pub fn notify_changed(hub: &Arc<Hub>, path: &str) {
    let plots = plots_registry().lock().unwrap().get(&hub.cfg.home).and_then(|w| w.upgrade());
    if let Some(p) = plots { p.notify_path(hub, path); }
}

/// The folders `notify_dir` was called for.
#[cfg(test)]
pub static TOLD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Immediately notify the hub's `Plots` watcher that files under `dir` were updated (e.g. after a remote `/far/ws` mirror pull).
pub fn notify_dir(hub: &Arc<Hub>, dir: &std::path::Path) {
    #[cfg(test)] TOLD.lock().unwrap().push(dir.to_path_buf());
    let plots = plots_registry().lock().unwrap().get(&hub.cfg.home).and_then(|w| w.upgrade());
    if let Some(p) = plots { p.notify_under(dir); }
}

fn norm_cmp_path(p: &str) -> String {
    let s = p.replace('\\', "/");
    s.trim_end_matches('/').to_string()
}

impl Plots {
    pub fn new(home: &std::path::Path) -> Arc<Plots> {
        let dir = home.join("plot"); let _ = std::fs::create_dir_all(&dir);
        let plots = Arc::new(Plots { gen: Default::default(), st: Mutex::new(State { still: STILL, ..Default::default() }), dir, home: home.to_path_buf(), readers: tokio::sync::Semaphore::new(READERS), solid_readers: tokio::sync::Semaphore::new(READERS), solid: tokio::sync::Mutex::new(()), queued: Default::default(), #[cfg(test)] tools: Default::default(), wake: Arc::new(tokio::sync::Notify::new()), packed: Packs::default() });
        {
            let mut reg = plots_registry().lock().unwrap();
            if reg.len() > 64 { reg.retain(|_, w| w.strong_count() > 0); }
            reg.insert(home.to_path_buf(), Arc::downgrade(&plots));
        }
        plots
    }

    /// Event-driven immediate refresh for any watched source matching `path` (0ms poll wait).
    /// Also matches hierarchical schematic sub-sheets sharing the same project root or parent directory.
    pub fn notify_path(self: &Arc<Self>, hub: &Arc<Hub>, path: &str) {
        if path.is_empty() { return }
        let target = norm_cmp_path(path);
        let target_is_sch = target.to_ascii_lowercase().ends_with(".kicad_sch");
        let target_dir = target.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let mut checks = vec![];
        {
            let mut st = self.st.lock().unwrap();
            let watched: std::collections::HashSet<String> = st.subs.values().flatten().map(|s| s.key.clone()).collect();
            for (k, s) in st.srcs.iter_mut() {
                if !watched.contains(k) || is_version(&s.file) { continue }
                let sf = norm_cmp_path(&s.file);
                let direct = sf == target || target.starts_with(&format!("{sf}/"));
                let sch_sibling = target_is_sch && s.kind == 1 && {
                    let s_dir = sf.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
                    let s_root = norm_cmp_path(&s.root);
                    (!target_dir.is_empty() && s_dir == target_dir)
                        || (!s_root.is_empty() && (target == s_root || target.starts_with(&format!("{s_root}/"))))
                };
                if !direct && !sch_sibling { continue }
                if s.busy { s.again = true; continue }
                checks.push((k.clone(), s.read_gen, s.file.clone(), s.root.clone()));
            }
        }
        // Stamping can read a whole folder. Recheck the watch after that wait, as the poll does.
        for (k, gen, file, root) in checks {
            let now = stamp_in(&file, (!root.is_empty()).then(|| std::path::Path::new(&root)));
            {
                let st = self.st.lock().unwrap();
                let Some(s) = st.srcs.get(&k) else { continue };
                if s.busy || s.read_gen != gen || s.file != file || s.root != root || s.stamp.as_ref() == Some(&now) { continue }
                if !st.subs.values().flatten().any(|sub| sub.key == k) { continue }
            }
            self.owe_warm(&file, false);
            self.read(hub, &k);
            self.pay_warm(hub, &file, false);
        }
        self.wake.notify_one();
    }

    /// A folder edit (SolidCraft or a mirror pull) already wakes the poll. Let its per-folder
    /// workers check idle sources once. A read in progress still needs a second pass.
    fn notify_under(&self, dir: &std::path::Path) {
        let prefix = norm_cmp_path(&dir.to_string_lossy());
        if prefix.is_empty() { return }
        let prefix_slash = format!("{prefix}/");
        {
            let mut st = self.st.lock().unwrap();
            let watched: std::collections::HashSet<String> = st.subs.values().flatten().map(|s| s.key.clone()).collect();
            for (k, s) in st.srcs.iter_mut() {
                if !s.busy || !watched.contains(k) || is_version(&s.file) { continue }
                let sf = norm_cmp_path(&s.file);
                if sf == prefix || sf.starts_with(&prefix_slash) { s.again = true; }
            }
        }
        self.wake.notify_one();
    }
    /// The info text of the drawing on show for `ky`: from memory until its file is written, so nobody waits for the disk or reads an older one's.
    fn index(&self, st: &State, ky: &str) -> Index { match st.srcs.get(ky).and_then(|s| s.index.clone()) { Some(t) => Index::Kept(t), None => Index::File(self.infos(ky)) } }
    /// `ky`'s info text into its file, behind the picture. One writer a source, and it goes on until the newest text is there: an older one
    /// never lands last. What could not be written (a full disk) stays in memory.
    fn write_index(self: &Arc<Self>, ky: &str) {
        if !self.st.lock().unwrap().writing.insert(ky.to_string()) { return }
        let (me, ky) = (self.clone(), ky.to_string());
        tokio::task::spawn_blocking(move || {
            let f = me.infos(&ky).to_string_lossy().into_owned();
            let mut last: Option<(Arc<String>, bool)> = None;
            loop {
                let t = { let mut st = me.st.lock().unwrap();
                    let now = st.srcs.get(&ky).and_then(|s| s.index.clone());
                    match (now, last.take()) {
                        (Some(n), Some((l, ok))) if Arc::ptr_eq(&n, &l) => { if ok { if let Some(s) = st.srcs.get_mut(&ky) { s.index = None } } st.writing.remove(&ky); return }
                        (Some(n), _) => n,
                        (None, _) => { st.writing.remove(&ky); return }
                    } };
                let ok = plotgen::put_infos(&f, &t);
                last = Some((t, ok));
            }
        });
    }
    fn infos(&self, key: &str) -> PathBuf { self.dir.join(format!("{}.info", stepglb::fnv(key))) }

    /// kicad.watch: kind "board", "schematic", "3d", "3d-bare" or "3d-full" shows it, anything else stops. The client's
    /// other views are dropped; a new plot view may reuse only hashes offered for this watch, a 3D view also
    /// watches the board's plot beside the model. `kept` names the model the client has cached: its key ("" for any of this view's) and id (0: none).
    /// Returns the keys of the plots this view shows, so a client can drop what arrives late for the view it left.
    pub fn watch(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, kind: Option<u32>, root: &str, path: &str, tree: &str, kept: (&str, u64), force: bool) -> Vec<String> {
        self.watch_holding(hub, client, kind, root, path, tree, kept, force, &[], Default::default())
    }
    /// `watch`, with the 3D sources the client says it still holds the models of (`keptModels`): one it was sent before it watched another is
    /// not sent again (its parts neither), while the hub's model is the one it was sent.
    pub fn watch_holding(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, kind: Option<u32>, root: &str, path: &str, tree: &str, kept: (&str, u64), force: bool, holds: &[String], offered: std::collections::HashSet<u64>) -> Vec<String> {
        if !root.is_empty() { crate::present::viewer::refresh_gerber_sets_for_root(root); }
        // A connection that holds a layout's set (`watch_set`) keeps it: a plain watch of this thread (the desktop's follow of a Mech key, a page's own) is
        // folded in as one more member and never drops a sibling, a plain stop is ignored; only the presenter's own leave (`release_set`, before it) clears the set.
        let fold = self.st.lock().unwrap().sets.contains_key(&client);
        let Some(kind) = kind else { if !fold { self.stop(client); } return vec![] };
        let board = |k: u32| if path.is_empty() { own_file(k, root) } else { path.to_string() };
        let file = board(kind);
        if file.is_empty() { // Pv.watch.k none: nothing to show yet; the view waits for the project's file
            if fold { return vec![key(kind, root, path)] }
            self.drop_subs(client);
            { let mut st = self.st.lock().unwrap();
              st.waiting.insert(client, Wait { kind, root: root.to_string(), tree: tree.to_string() });
              if !st.polling { st.polling = true; let me = self.clone(); let hub = hub.clone(); tokio::spawn(async move { me.poll(hub).await }); } }
            let ky = key(kind, root, path);
            hub.push(client, json!({"t":"plot","key":ky,"none": if kind == 1 { "No schematic in this project yet" } else { "No board in this project yet" },"retryable":false}));
            return vec![ky]
        }
        self.st.lock().unwrap().waiting.remove(&client);
        let is_board = file.ends_with(".kicad_pcb"); // Pv.watch.go: only a board's model has a board beside it
        let warm = (!solid_kind(kind)).then(|| if is_board { file.clone() } else { project::read(root).pcb }); // a 3D view converts its parts itself, at full speed
        if let Some(pcb) = &warm { self.owe_warm(pcb, true) }
        if solid_kind(kind) && solidread::is_step(&file) && !is_version(&file) { self.warm_mech(root, &file) }
        let mut views = vec![(kind, key(kind, root, path), file)];
        if solid_kind(kind) && is_board { views.push((0, key(0, root, path), board(0))) }
        let keys: Vec<String> = views.iter().map(|v| v.1.clone()).collect();
        let mut todo = vec![];
        { let mut st = self.st.lock().unwrap();
          // a model this client was already sent for the same source stays sent: a second watch of it (the Mech page's own beside the
          // view's) does not send its frames again; a forced watch (Retry) drops held state and re-reads even with an unchanged stamp
          let mut had: Vec<(String, Arc<Plot>, usize)> = if fold { vec![] } else if force { st.subs.remove(&client); vec![] } else { st.subs.remove(&client).unwrap_or_default().into_iter().filter_map(|s| Some((s.key, s.mesh?, s.parts_at))).collect() };
          for (k, ky, f) in views {
              let (mesh, parts_at) = had.iter().position(|h| h.0 == ky).map(|i| { let h = had.swap_remove(i); (h.1, h.2) })
                  .or_else(|| { if force || !solid_kind(k) { return None }
                      let State { srcs, left, .. } = &mut *st;
                      let now = srcs.get(&ky).and_then(|s| s.plot.as_ref()).and_then(|p| p.solid.as_ref()).map(|so| so.d.as_slice());
                      left.get_mut(&client).and_then(|l| take_left(l, &ky, holds.iter().any(|h| *h == ky), now)) })
                  .map(|(plot, at)| (Some(plot), at)).unwrap_or_default();
              if force && fold { if let Some(v) = st.subs.get_mut(&client) { v.retain(|s| s.key != ky); } }
              let held_already = fold && st.subs.get(&client).is_some_and(|v| v.iter().any(|s| s.key == ky));
              let room = st.subs.get(&client).map_or(0, |v| v.len()) < MAX_WATCH_SOURCES;
              let (kc, wch) = if force { (Default::default(), false) } else { (offered.clone(), true) };
              if !held_already && (!fold || room) { st.subs.entry(client).or_default().push(Sub { key: ky.clone(), held: vec![], mesh, fresh: true, plot_id: 0, kept: if !force && solid_kind(k) && (kept.0.is_empty() || kept.0 == ky) { kept.1 } else { 0 }, kept_chunks: kc, with_chunk_hashes: wch, parts_at, late: false, base: None, rough: false }); }
              else if !held_already { continue }
              let s = st.srcs.entry(ky.clone()).or_insert_with(|| Src { kind: k, root: root.to_string(), file: f.clone(), ..Default::default() });
              s.root = root.to_string();
              s.file = f;
              let rt = (!s.root.is_empty()).then(|| std::path::Path::new(&s.root));
              if force { if !super::tscircuit::is_source(&s.file) { s.plot = None; } s.stamp = None; }
              else if !s.busy && !super::tscircuit::is_source(&s.file) && !is_version(&s.file) && s.stamp.as_ref() != Some(&stamp_in(&s.file, rt)) { s.plot = None } // Pv.fresh: a plot of an older file is not sent
              todo.push(ky);
          }
          // the models this client stopped watching (another thread's page): remembered as sent, for when it comes back to them
          if !had.is_empty() { leave_models(st.left.entry(client).or_default(), had); }
          self.gc(&mut st);
          if !st.polling { st.polling = true; let me = self.clone(); let hub = hub.clone(); tokio::spawn(async move { me.poll(hub).await }); } }
        for ky in todo { self.fan_one(hub, &ky, Some(client)) }
        if let Some(pcb) = &warm { self.pay_warm(hub, pcb, false) }
        if kind == 1 { self.sheets(hub, client, root, path, tree) }
        keys
    }
    /// kicad.watch kind "split": the schematic (`path` is its sheet, "" the root), the board and the board's 3D model at once, each its own
    /// plot (full chunks, no carry: the panes are separate sources) and the 3D model's board plot shared with the board pane.
    /// `board` (absolute, "" the project's own): a board picked in the Boards menu: its file and the schematic beside it are the sources, keyed by their paths.
    pub fn watch_split(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, root: &str, path: &str, tree: &str, board: &str, force: bool, offered: std::collections::HashSet<u64>) -> Vec<String> {
        if !root.is_empty() { crate::present::viewer::refresh_gerber_sets_for_root(root); }
        self.st.lock().unwrap().waiting.remove(&client);
        let f = project::read(root);
        let picked = !board.is_empty();
        let own_sch = if picked && is_altium_board(board) { if board == f.pcb { f.sch.clone() } else { String::new() } } // an Altium board's sheets are its project's
            else if picked { board.strip_suffix(".kicad_pcb").map(|b| format!("{b}.kicad_sch")).filter(|p| std::path::Path::new(p).is_file()).unwrap_or_default() } else { f.sch.clone() };
        let sch = if path.is_empty() { own_sch.clone() } else { path.to_string() };
        let pcb = if picked { board.to_string() } else { f.pcb.clone() };
        let (sch_at, pcb_at) = if picked { (if path.is_empty() { own_sch.as_str() } else { path }, board) } else { (path, "") };
        let mut views: Vec<(u32, String, String)> = vec![];
        if !sch.is_empty() { views.push((1, key(1, root, sch_at), sch.clone())) }
        if !pcb.is_empty() { views.push((0, key(0, root, pcb_at), pcb.clone())); views.push((2, key(2, root, pcb_at), pcb.clone())) }
        let keys: Vec<String> = views.iter().map(|v| v.1.clone()).collect();
        let mut todo = vec![];
        { let mut st = self.st.lock().unwrap();
          // a pane whose source stays (another sheet in the schematic pane: the board and the 3D stay) keeps what this client holds of it: nothing is sent again;
          // a forced watch (Retry) re-reads every source of the Split page even when its subscription exists and its stamp is unchanged
          let fold = st.sets.contains_key(&client);
          let mut old = if fold { vec![] } else { st.subs.remove(&client).unwrap_or_default() };
          for (k, ky, file) in views {
              if fold {
                  if force { if let Some(v) = st.subs.get_mut(&client) { v.retain(|s| s.key != ky); } }
                  let held = st.subs.get(&client).is_some_and(|v| v.iter().any(|s| s.key == ky));
                  if held { continue }
                  if st.subs.get(&client).map_or(0, |v| v.len()) >= MAX_WATCH_SOURCES { continue }
                  st.subs.entry(client).or_default().push(Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: if force { Default::default() } else { offered.clone() }, with_chunk_hashes: !force && !offered.is_empty(), parts_at: 0, late: false, base: None, rough: false });
                  let s = st.srcs.entry(ky.clone()).or_insert_with(|| Src { kind: k, root: root.to_string(), file: file.clone(), ..Default::default() });
                  s.root = root.to_string(); s.file = file;
                  if force { if !super::tscircuit::is_source(&s.file) { s.plot = None; } s.stamp = None; }
                  todo.push(ky); continue
              }
              if !force {
                  if let Some(i) = old.iter().position(|o| o.key == ky) { let o = old.swap_remove(i); st.subs.entry(client).or_default().push(o); continue }
              }
              st.subs.entry(client).or_default().push(Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: if force { Default::default() } else { offered.clone() }, with_chunk_hashes: !force && !offered.is_empty(), parts_at: 0, late: false, base: None, rough: false });
              let s = st.srcs.entry(ky.clone()).or_insert_with(|| Src { kind: k, root: root.to_string(), file: file.clone(), ..Default::default() });
              s.root = root.to_string();
              s.file = file;
              let rt = (!s.root.is_empty()).then(|| std::path::Path::new(&s.root));
              if force { if !super::tscircuit::is_source(&s.file) { s.plot = None; } s.stamp = None; }
              else if !s.busy && !super::tscircuit::is_source(&s.file) && !is_version(&s.file) && s.stamp.as_ref() != Some(&stamp_in(&s.file, rt)) { s.plot = None }
              todo.push(ky);
          }
          self.gc(&mut st);
          if !st.polling { st.polling = true; let me = self.clone(); let hub = hub.clone(); tokio::spawn(async move { me.poll(hub).await }); } }
        for ky in todo { self.fan_one(hub, &ky, Some(client)) }
        let split_tree = if tree.is_empty() && picked { own_sch.as_str() } else { tree };
        if !sch.is_empty() { self.sheets(hub, client, root, path, split_tree) }
        keys
    }
    /// The keys one source of a watch set subscribes: its own, and (a 3D view of a board) the board's plot beside it, as `watch` does.
    pub fn keys_for(kind: u32, root: &str, path: &str) -> Vec<String> {
        let file = if path.is_empty() { own_file(kind, root) } else { path.to_string() };
        if file.is_empty() { return vec![] }
        let mut v = vec![key(kind, root, path)];
        if solid_kind(kind) && file.ends_with(".kicad_pcb") { v.push(key(0, root, path)) }
        v
    }
    /// kicad.watch.set: the client's whole set of sources at once, for a layout of several tiles (each distinct source once: a Split's Board and 3D tiles share
    /// the board's plot). The set is authoritative for the connection: a source that stays keeps what the client holds of it (nothing is sent again: no stop, no
    /// start); one that is gone is dropped. `views`: (kind, path, force) as `kicad.watch` takes them ("" the project's own file; a history source by its wire
    /// path); `force` re-reads that one source (a Retry), the others are left as they are. At most `MAX_WATCH_SOURCES` distinct keys, counted before anything changes.
    pub fn watch_set(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, root: &str, views: &[(u32, String, bool)]) -> Result<(Vec<String>, Vec<String>), &'static str> {
        if !root.is_empty() { crate::present::viewer::refresh_gerber_sets_for_root(root); }
        let mut planned: Vec<(u32, String, String, bool)> = vec![];
        for (kind, path, force) in views {
            for (i, ky) in Self::keys_for(*kind, root, path).into_iter().enumerate() {
                let (k, file) = if i == 0 { (*kind, if path.is_empty() { own_file(*kind, root) } else { path.clone() }) } else { (0, if path.is_empty() { own_file(0, root) } else { path.clone() }) };
                match planned.iter_mut().find(|p| p.1 == ky) { Some(p) => p.3 |= *force, None => planned.push((k, ky, file, *force)) }
            }
        }
        if planned.len() > MAX_WATCH_SOURCES { return Err("too many sources in one layout") }
        if planned.is_empty() { self.drop_subs(client); return Ok((vec![], vec![])) }
        { let mut st = self.st.lock().unwrap(); st.waiting.remove(&client); st.sets.insert(client, crate::session::target_thread(client)); }
        let keys: Vec<String> = planned.iter().map(|p| p.1.clone()).collect();
        let boards: std::collections::BTreeSet<String> = planned.iter().filter(|v| matches!(v.0, 0 | plotgen::NETCOLOR) && !is_version(&v.2) && (v.2.ends_with(".kicad_pcb") || is_altium_board(&v.2))).map(|v| v.2.clone()).collect();
        let mut todo = vec![];
        { let mut st = self.st.lock().unwrap();
          let mut old = st.subs.remove(&client).unwrap_or_default();
          for (k, ky, file, force) in planned {
              if !force {
                  if let Some(i) = old.iter().position(|o| o.key == ky) { let o = old.swap_remove(i); st.subs.entry(client).or_default().push(o); continue }
              }
              st.subs.entry(client).or_default().push(Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0, late: false, base: None, rough: false });
              let s = st.srcs.entry(ky.clone()).or_insert_with(|| Src { kind: k, root: root.to_string(), file: file.clone(), ..Default::default() });
              s.root = root.to_string();
              s.file = file;
              let rt = (!s.root.is_empty()).then(|| std::path::Path::new(&s.root));
              if force { if !super::tscircuit::is_source(&s.file) { s.plot = None; } s.stamp = None; }
              else if !s.busy && !super::tscircuit::is_source(&s.file) && !is_version(&s.file) && s.stamp.as_ref() != Some(&stamp_in(&s.file, rt)) { s.plot = None }
              todo.push(ky);
          }
          self.gc(&mut st);
          // a board shown in a tile: its own model once it has been still, unless it was made ahead already
          for f in boards { let made = st.prewarmed.get(&f).is_some_and(|p| p.1 && p.0 == stamp(&f).rev);
              if !made && !st.later.contains_key(&f) && st.seen_3d.get(&f) != Some(&None) { self.make_later(hub, &mut st, &f) } }
          if !st.polling { st.polling = true; let me = self.clone(); let hub = hub.clone(); tokio::spawn(async move { me.poll(hub).await }); } }
        let fresh = todo.clone();
        for ky in todo { self.fan_one(hub, &ky, Some(client)) }
        Ok((keys, fresh))
    }
    /// The sheet lists a watch set owes its schematic tiles: each tile SLOT (its opaque tile id) that does not yet hold the current list for its source gets one,
    /// and only those: a tile new to a schematic another tile already watches, a source whose file changed since its list was sent, a tile forced by a Retry.
    /// What a slot holds is the source it was made for, the tree root it was read from and the file's stamp; a tile that left the set holds nothing.
    fn deliver_sheets(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, root: &str, list: &[Value]) {
        let own_sch = project::read(root).sch;
        let mut present = std::collections::HashSet::new();
        for src in list {
            let (tile, path, tree) = (src["tile"].as_str().unwrap_or(""), src["path"].as_str().unwrap_or(""), src["tree"].as_str().unwrap_or(""));
            if src["kind"] != "schematic" || is_version(path) || tile.is_empty() { continue }
            present.insert(tile.to_string());
            let file = resolve_tree_file(root, &own_sch, path, tree);
            let stamp = if file.is_empty() { Stamp::default() } else { stamp_in(&file, Some(std::path::Path::new(root))) };
            let want = (key(1, root, path), file.clone(), stamp);
            let held = self.st.lock().unwrap().sheet_sent.get(&(client, tile.to_string())) == Some(&want);
            // (what the slot holds is recorded when the frame has been pushed, not before the tree is read)
            if !held || src["force"] == true { self.sheets_slot(hub, client, root, path, &file, tile.to_string(), Some(((client, tile.to_string()), want))) }
        }
        self.st.lock().unwrap().sheet_sent.retain(|(c, tile), _| *c != client || present.contains(tile));
    }
    /// The keys of the sources this client's watch set holds now (tests, and the hub's accounting).
    #[cfg(test)]
    pub fn watched_keys(&self, client: u64) -> Vec<String> { self.st.lock().unwrap().subs.get(&client).map(|v| v.iter().map(|s| s.key.clone()).collect()).unwrap_or_default() }
    pub fn stop(&self, client: u64) { self.drop_subs(client) }
    /// Whether this client's request says it puts equal parts at their places (`places: true`); each watch says it anew.
    /// The same for `patch: true` (a changed 3D model as a patch of the one it holds).
    /// And for `pack: true` (meshes in meshpack.rs's form).
    /// Never places with BACKPLANE_STEP_FLAT=1: every client then gets the whole mesh, also of a model kept from before.
    pub fn takes_places(&self, client: u64, p: &Value) { self.takes_places_unless(super::stepglb::flat(), client, p) }
    fn takes_places_unless(&self, flat: bool, client: u64, p: &Value) {
        // A local desktop can move the plain frame faster than it can index and unpack it.
        let pack = p.get("pack").and_then(Value::as_bool) == Some(true) && !crate::settings::signin_remote::is_local(client);
        let mut st = self.st.lock().unwrap();
        if p.get("patch").and_then(Value::as_bool) == Some(true) { st.patches.insert(client); } else { st.patches.remove(&client); }
        match p.get("levels").and_then(Value::as_u64) { Some(n) if n > 0 => { st.levels.insert(client, n as usize); } _ => { st.levels.remove(&client); } }
        if pack { st.packs.insert(client); } else { st.packs.remove(&client); }
        if !flat && p.get("places").and_then(Value::as_bool) == Some(true) { st.places.insert(client); } else { st.places.remove(&client); }
    }
    /// The thread a connection's installed set was made for (None: it holds no set).
    pub fn set_thread(&self, client: u64) -> Option<Option<String>> { self.st.lock().unwrap().sets.get(&client).cloned() }
    /// The connection lets its set go (the presenter's leave to one tile, or another thread's page): the next plain watch replaces what it holds as usual.
    pub fn release_set(&self, client: u64) { let mut st = self.st.lock().unwrap(); st.sets.remove(&client); st.sheet_sent.retain(|(c, _), _| *c != client); }
    /// A watch that starts afresh (`fresh`, the phones'): what this client was sent is not taken as held, so the next watch sends its model
    /// and parts again (`kept` still names a model it has). A phone drops the last view's model and parts when it switches views; the hub
    /// keeping them as sent left Split after 3D (and 3D after Split) on a bare board, or on "Loading 3D" until the board changed.
    /// The sources stay (no gc here): the watch that follows takes them up again.
    pub fn forget(&self, client: u64) { let mut st = self.st.lock().unwrap(); st.subs.remove(&client); st.left.remove(&client); st.sets.remove(&client); st.sheet_sent.retain(|(c, _), _| *c != client); }
    fn drop_subs(&self, client: u64) {
        let mut st = self.st.lock().unwrap(); st.subs.remove(&client); st.left.remove(&client); st.sets.remove(&client); st.places.remove(&client); st.patches.remove(&client); st.packs.remove(&client); st.levels.remove(&client); st.sheet_sent.retain(|(c, _), _| *c != client); st.waiting.remove(&client); self.gc(&mut st);
    }
    /// The views waiting for a project's first board or schematic: each whose file is there now is watched as if it had just been opened
    /// (same key, so the client's "none" gives way to the drawing). Each folder is looked at for itself, one look at a time.
    fn look_for_waited(self: &Arc<Self>, hub: &Arc<Hub>) {
        let mut waits: HashMap<String, Vec<(u64, Wait)>> = HashMap::new();
        { let mut st = self.st.lock().unwrap();
          for (c, w) in st.waiting.iter().filter(|(_, w)| !st.looking.contains(&w.root)) { waits.entry(w.root.clone()).or_default().push((*c, w.clone())) }
          st.looking.extend(waits.keys().cloned()); }
        for (root, waits) in waits {
            let (me, hub) = (self.clone(), hub.clone());
            tokio::spawn(async move {
                let look = move || async move { waits.into_iter().filter(|(_, w)| !own_file(w.kind, &w.root).is_empty()).collect::<Vec<_>>() };
                let found = crate::files::reach::apart(&root, look).await.unwrap_or_default();
                me.st.lock().unwrap().looking.remove(&root);
                for (client, w) in found {
                    // still the view this client waits on (it may have opened another, or closed it, while the folders were read)
                    if me.st.lock().unwrap().waiting.get(&client) != Some(&w) { continue }
                    me.watch(&hub, client, Some(w.kind), &w.root, "", &w.tree, ("", 0), false);
                }
            });
        }
    }
    fn gc(&self, st: &mut State) {
        let watched: std::collections::HashSet<String> = st.subs.values().flatten().map(|s| s.key.clone()).collect();
        Self::note_shown(st, &watched);
        let mut keep_idle: Vec<String> = vec![];
        for (limit, versions) in [(KEPT, false), (VERSIONS_KEPT, true)] {
            let mut idle: Vec<String> = st.srcs.iter().filter(|(k, s)| !watched.contains(*k) && is_version(&s.file) == versions).map(|(k, _)| k.clone()).collect();
            idle.sort_by_key(|k| !st.idle.contains(k)); // already idle ones are the older
            let drop = idle.len().saturating_sub(limit);
            for k in idle.iter().take(drop) { if let Some(f) = st.srcs.remove(k).and_then(|s| s.stop) { f.store(true, std::sync::atomic::Ordering::Relaxed) } }
            keep_idle.extend(idle.into_iter().skip(drop));
        }
        st.idle = keep_idle;
    }
    /// Which boards' 3D views are on show, or were lately; and the late models no client's 2D page or tile waits for any more are let go.
    fn note_shown(st: &mut State, watched: &std::collections::HashSet<String>) {
        let on = |st: &State, solid: bool| -> std::collections::HashSet<String> { st.srcs.iter().filter(|(k, s)| watched.contains(*k) && !is_version(&s.file)
            && if solid { solid_kind(s.kind) } else { matches!(s.kind, 0 | plotgen::NETCOLOR) }).map(|(_, s)| s.file.clone()).collect() };
        let (solid, flat) = (on(st, true), on(st, false));
        for f in &solid { st.seen_3d.insert(f.clone(), None); }
        st.seen_3d.retain(|f, left| { if left.is_none() && !solid.contains(f) { *left = Some(std::time::Instant::now()) } left.is_none_or(|t| t.elapsed() < SEEN_3D) });
        // (with its 3D view on show the view makes the model itself)
        st.later.retain(|f, timer| { let keep = flat.contains(f) && !solid.contains(f); if !keep { timer.abort() } keep });
    }
    /// kicad.warm / PWarm: a saved version plotted ahead and kept, no view watching it (scrubbing the history comes back to it at once).
    pub fn warm(self: &Arc<Self>, hub: &Arc<Hub>, kind: u32, root: &str, path: &str) {
        if path.is_empty() || !(kind <= 1 || kind == plotgen::NETCOLOR) { return }
        let ky = key(kind, root, path);
        let need = { let mut st = self.st.lock().unwrap();
            let s = st.srcs.entry(ky.clone()).or_insert_with(|| Src { kind, root: root.to_string(), file: path.to_string(), ..Default::default() });
            let need = s.plot.is_none() && !s.busy; self.gc(&mut st); need };
        if need { self.read(hub, &ky) }
    }

    // Re-send just this connection's subscribed source, even in an unfocused
    // tile. A late recovery must never open a file or replace a newer watch.
    fn resync(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, ky: &str) -> bool {
        {
            let mut st = self.st.lock().unwrap();
            let Some(sub) = st.subs.get_mut(&client).and_then(|v| v.iter_mut().find(|s| s.key == ky)) else { return false };
            match ky.split('|').next() {
                Some("0" | "1" | "5") => {}
                // a 3D model (a patch that did not fit): the whole, and its parts after it
                Some("2" | "3" | "4") => { sub.mesh = None; sub.base = None; sub.kept = 0; sub.parts_at = 0; }
                _ => return false,
            }
            sub.held.clear();
            sub.kept_chunks.clear();
            sub.fresh = true;
            sub.plot_id = 0;
        }
        self.fan_one(hub, ky, Some(client));
        true
    }
    /// Bring watchers of `key` (or just `only`) up to its plot; a source with none yet is read.
    fn fan_one(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, only: Option<u64>) {
        let (plot, need_read, kind, rough) = { let st = self.st.lock().unwrap(); match st.srcs.get(ky) { Some(s) => (s.plot.clone(), s.plot.is_none() && !s.busy, s.kind, s.rough.clone().filter(|_| s.plot.is_none() && s.busy)), None => return } };
        // one that joins while its model is still made: the rough picture that is there already
        if let Some(r) = rough { self.pack_for(ky, &r, only); self.send_rough(hub, ky, &r, only, None); }
        if let Some(p) = plot { self.send_to(hub, ky, &p, only); self.sync_parts(hub, ky, only); self.revision(hub, ky, only); if solid_kind(kind) { self.note(hub, ky, only) } else { self.gerber_note(hub, ky, only) } }
        if need_read { self.read(hub, ky) }
    }
    /// Pv.revision.ready: the exact revision of the file the plot is of, to the watchers (nothing for a version; a late view's comes after its picture).
    fn revision(&self, hub: &Arc<Hub>, ky: &str, only: Option<u64>) {
        self.revision_gen(hub, ky, only, None);
    }
    fn revision_gen(&self, hub: &Arc<Hub>, ky: &str, only: Option<u64>, expected_gen: Option<u64>) -> bool {
        let (rev, who): (String, Vec<u64>) = { let st = self.st.lock().unwrap();
            let Some(src) = st.srcs.get(ky) else { return false };
            if expected_gen.is_some_and(|g| src.read_gen != g) { return false }
            (src.stamp.as_ref().map(|s| s.rev.clone()).unwrap_or_default(),
             st.subs.iter().filter(|(c, v)| only.map_or(true, |o| o == **c) && v.iter().any(|s| s.key == ky && !s.late)).map(|(c, _)| *c).collect()) };
        if rev.is_empty() { return true }
        for c in who { hub.push(c, json!({"t":"plotrevision","key":ky,"revision":rev})); }
        true
    }
    /// Pv.note: a 3D model's note (in its source's info file: the parts with no 3D model on this machine) to its watchers
    fn note(&self, hub: &Arc<Hub>, ky: &str, only: Option<u64>) {
        let text = std::fs::read_to_string(self.infos(ky)).unwrap_or_default();
        let who: Vec<u64> = { let st = self.st.lock().unwrap(); st.subs.iter().filter(|(c, v)| only.map_or(true, |o| o == **c) && v.iter().any(|s| s.key == ky)).map(|(c, _)| *c).collect() };
        for c in who { hub.push(c, json!({"t":"plotnote","key":ky,"text":text.trim()})); }
    }
    /// A Gerber set's note (kicad/gerber: what did not read, file and line) to its watchers; nothing for any other source.
    fn gerber_note(&self, hub: &Arc<Hub>, ky: &str, only: Option<u64>) {
        let file = { let st = self.st.lock().unwrap(); st.srcs.get(ky).map(|s| s.file.clone()).unwrap_or_default() };
        if file.is_empty() || !super::gerber::is_set_path(std::path::Path::new(&file)) { return }
        let text = super::gerber::notes_of(&file).join("\n");
        let who: Vec<u64> = { let st = self.st.lock().unwrap(); st.subs.iter().filter(|(c, v)| only.map_or(true, |o| o == **c) && v.iter().any(|s| s.key == ky)).map(|(c, _)| *c).collect() };
        for c in who { hub.push(c, json!({"t":"plotnote","key":ky,"text":text})); }
    }
    /// A 3D source's loading stage to its watchers: what the hub is doing for it now (`text`, "" when it is done), for how long already
    /// (`ms`) and, when known, about how long it took the last time (`about`, ms; 0 unknown). The window shows the text with the time running.
    /// A frame like a plot's (binary to a window), with neither `mesh`, `none` nor `parts`: a phone that does not know it passes it by.
    fn stage(&self, hub: &Arc<Hub>, ky: &str, text: &str, ms: u64, about: u64) {
        let who: Vec<u64> = { let st = self.st.lock().unwrap(); st.subs.iter().filter(|(_, v)| v.iter().any(|s| s.key == ky && !s.late && (!s.rough || text.is_empty()))).map(|(c, _)| *c).collect() };
        for c in who { hub.push(c, json!({"t":"plot","key":ky,"stage":text,"ms":ms,"about":about})); }
    }
    fn send_to(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, p: &Arc<Plot>, only: Option<u64>) {
        self.send_to_gen(hub, ky, p, only, None);
    }
    /// The packed frame of `p` made for each form its watchers take, before any lock that sends it.
    fn pack_for(&self, ky: &str, p: &Arc<Plot>, only: Option<u64>) {
        if p.solid.is_none() { return }
        let forms: Vec<Form> = { let st = self.st.lock().unwrap(); st.subs.iter().filter(|(c, v)| only.is_none_or(|o| o == **c) && v.iter().any(|s| s.key == ky)).map(|(c, _)| st.form(*c)).filter(|f| f.pack).collect() };
        for f in forms { self.packed.model(ky, p, f.short) }
    }
    /// A part frame, packed when any client reads those; on the thread that made it.
    fn pack_part(&self, f: &Arc<Vec<u8>>) { if !self.st.lock().unwrap().packs.is_empty() { self.packed.make(f, false, "", || f.to_vec()) } }
    /// The patches from the models the watchers of `ky` hold to `p`, for those that take one: each pair once, and not under the state's lock
    /// (it reads both models whole). None for a pair that shares less than half.
    fn model_patches(&self, ky: &str, p: &Arc<Plot>, only: Option<u64>) -> Vec<ModelPatch> {
        let Some(so) = &p.solid else { return vec![] };
        let mut pairs: Vec<((Arc<Plot>, Form), Form)> = vec![];
        { let st = self.st.lock().unwrap();
          for (client, subs) in st.subs.iter().filter(|(c, _)| only.is_none_or(|o| o == **c) && st.patches.contains(*c)) {
              let form = st.form(*client);
              for b in subs.iter().filter(|s| s.key == ky).filter_map(|s| s.base.as_ref()) {
                  if !Arc::ptr_eq(&b.0, p) && !pairs.iter().any(|(h, s)| Arc::ptr_eq(&h.0, &b.0) && h.1 == b.1 && *s == form) { pairs.push((b.clone(), form)) }
              }
          } }
        pairs.into_iter().filter_map(|(from, form)| {
            let had = from.0.solid.as_ref().filter(|h| h.d != so.d)?;
            let (new, sent) = self.packed.frame(ky, p, so, form);
            let frame = crate::wire::bytepatch::model(ky, &self.packed.frame(ky, &from.0, had, from.1).0, &new)?;
            Some(ModelPatch { from, form, sent, frame })
        }).collect()
    }
    /// Publish `p` to watchers of `ky` only if `expected_gen` still matches `Src::read_gen` under `self.st`.
    /// Prevents a late-finishing older render from ever overwriting a newer revision on the client.
    fn send_to_gen(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, p: &Arc<Plot>, only: Option<u64>, expected_gen: Option<u64>) -> bool {
        self.pack_for(ky, p, only);
        let patches = self.model_patches(ky, p, only);
        let (mut gone, mut late) = (vec![], vec![]);
        { let mut st = self.st.lock().unwrap();
          if let Some(g) = expected_gen {
              if st.srcs.get(ky).map_or(true, |s| s.read_gen != g) { return false }
          }
          // finding the patches took a moment: a newer model that came in it goes instead
          let newer = st.srcs.get(ky).and_then(|s| s.plot.clone()).filter(|q| expected_gen.is_none() && !patches.is_empty() && !Arc::ptr_eq(q, p));
          if let Some(newer) = newer {
              drop(st);
              return self.send_to_gen(hub, ky, &newer, only, None);
          }
          let State { subs, places, patches: takes, packs, .. } = &mut *st;
          for (client, subs) in subs.iter_mut() {
              if only.map_or(false, |o| o != *client) { continue }
              for sub in subs.iter_mut().filter(|s| s.key == ky) {
                  let got = if let Some(so) = &p.solid { // Pv.send.solid
                      let same = sub.mesh.as_ref().is_some_and(|prev| Arc::ptr_eq(prev, p) || prev.solid.as_ref().is_some_and(|s| s.d == so.d)) || (sub.kept != 0 && plot::mesh_id(&so.d) == sub.kept); // sent already, or the client's cached model is this one
                      let form = Form { short: places.contains(client), pack: packs.contains(client) };
                      let patch = sub.base.as_ref().filter(|_| takes.contains(client)).and_then(|b| patches.iter().find(|m| Arc::ptr_eq(&m.from.0, &b.0) && m.from.1 == b.1 && m.form == form));
                      let (frame, form) = if same { (vec![], form) } else { patch.map_or_else(|| self.packed.frame(ky, p, so, form), |m| (m.frame.clone(), m.sent)) };
                      let got = if same { Pushed::Sent } else { hub.push_view(*client, frame) };
                      if got == Pushed::Sent {
                          if !same { sub.base = takes.contains(client).then(|| (p.clone(), form)) } // (one it had cached is no base: the hub does not have its frame)
                          sub.mesh = Some(p.clone()); sub.kept = 0; sub.rough = false;
                      }
                      got
                  } else {
                      let rs = if sub.with_chunk_hashes { plot::delta_kept(&p.cs, &sub.held, &sub.kept_chunks) } else { plot::delta(&p.cs, &sub.held) };
                      // A queued picture can still be dropped by the receiver. Give every
                      // actual send a distinct id, even across re-subscriptions to the same sheet.
                      static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                      let quiet = !sub.fresh && plot::quiet(&rs, sub.held.len());
                      let id = if quiet { sub.plot_id } else { NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) };
                      let base = if sub.fresh { "" } else { ky };
                      let got = if quiet { Pushed::Sent } else {
                          hub.push_view(*client, plot::frame_versioned(ky, &family(ky), base, p, &rs, sub.with_chunk_hashes, id, sub.plot_id))
                      };
                      if got == Pushed::Sent {
                          // Only the initial frame may rely on the watch request's advertised
                          // hashes. Later frames can use held indices, but the client may have
                          // evicted any other chunk. Never accumulate unacknowledged hashes.
                          sub.kept_chunks = Default::default();
                          sub.held = p.cs.clone(); sub.fresh = false; sub.plot_id = id;
                      }
                      got
                  };
                  sub.late = got == Pushed::Later;
                  match got { Pushed::Sent => {} Pushed::Later => late.push(*client), Pushed::Gone => gone.push(*client) }
              }
          } }
        for c in gone { self.stop(c) }
        for c in late { self.catch_up(hub, c) }
        true
    }
    /// `client` had no room for a view's frame: once it has read enough, each of its views that is late is sent what is newest by then (the
    /// ones between are never made for it), its parts and its revision after it. One wait a client; it ends with the connection.
    fn catch_up(self: &Arc<Self>, hub: &Arc<Hub>, client: u64) {
        if !self.st.lock().unwrap().catching.insert(client) { return }
        let (me, hub) = (self.clone(), hub.clone());
        tokio::spawn(async move {
            loop {
                let here = hub.room_for_view(client).await;
                let next = { let mut st = me.st.lock().unwrap();
                    let ky = if here { st.subs.get(&client).and_then(|v| v.iter().find(|s| s.late)).map(|s| s.key.clone()) } else { None };
                    match ky {
                        None => { st.catching.remove(&client); return }
                        Some(ky) => { let plot = st.srcs.get(&ky).and_then(|s| s.plot.clone());
                            for s in st.subs.get_mut(&client).into_iter().flatten().filter(|s| s.key == ky) { s.late = false }
                            (ky, plot) }
                    } };
                let (ky, plot) = next;
                if let Some(plot) = plot { me.send_to(&hub, &ky, &plot, Some(client)) } // (none yet: a STEP's first parts)
                me.sync_parts(&hub, &ky, Some(client));
                me.revision(&hub, &ky, Some(client));
            }
        });
    }

    /// Each watcher of `key` (or just `only`) sent the part frames it has not had yet, in order.
    fn sync_parts(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, only: Option<u64>) {
        let (mut gone, mut late) = (vec![], vec![]);
        { let mut st = self.st.lock().unwrap();
          let frames = match st.srcs.get(ky) { Some(s) if !s.parts.is_empty() => s.parts.clone(), _ => return };
          let State { subs, packs, .. } = &mut *st;
          for (client, subs) in subs.iter_mut() {
              if only.map_or(false, |o| o != *client) { continue }
              for sub in subs.iter_mut().filter(|s| s.key == ky && !s.late && !s.rough) { // (a late one: after its model; one with the rough picture is sent the model alone)
                  while sub.parts_at < frames.len() { let f = &frames[sub.parts_at]; let f = packs.contains(client).then(|| self.packed.have(f, false, "")).flatten().unwrap_or_else(|| f.clone()); match hub.push_view(*client, f.to_vec()) { Pushed::Sent => sub.parts_at += 1, Pushed::Later => { sub.late = true; late.push(*client); break } Pushed::Gone => { gone.push(*client); break } } }
              }
          } }
        for c in gone { self.stop(c) }
        for c in late { self.catch_up(hub, c) }
    }
    /// A STEP not meshed yet, opened by a client that takes levels: its rough picture is made beside the reading and meshing (which are most
    /// of the wait, stepfast.rs) and sent when it is ready. Not over a model on show or one the client kept: that has more detail. The flag
    /// ends it (the model is there, or nobody looks any more).
    fn first_picture(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, my_gen: u64, file: &str) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        let most = { let st = self.st.lock().unwrap(); let s = st.srcs.get(ky)?;
            if s.plot.is_some() || s.focus.is_some() { return None }
            st.subs.iter().filter(|(_, v)| v.iter().any(|s| s.key == ky && s.mesh.is_none() && s.kept == 0)).filter_map(|(c, _)| st.levels.get(c).copied()).min()? };
        if !std::fs::metadata(file).is_ok_and(|m| m.len() >= solidread::ROUGH_FROM && solid::fits_asked(m.len(), true, true)) { return None }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (me, hub, ky, file, halt) = (self.clone(), hub.clone(), ky.to_string(), file.to_string(), stop.clone());
        tokio::spawn(async move {
            static TWO: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2); // each takes every core for a moment
            let Ok(_turn) = TWO.acquire().await else { return };
            let _ = tokio::task::spawn_blocking(move || {
                let t = std::time::Instant::now();
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| solidread::rough_plot(&file, most, &halt))) {
                    Ok(Ok(p)) if p.solid.is_some() => {
                        let (p, n) = (Arc::new(p), t.elapsed().as_millis()); let tris = p.solid.as_ref().map_or(0, |s| s.n);
                        me.pack_for(&ky, &p, None);
                        if me.send_rough(&hub, &ky, &p, None, Some(my_gen)) { eprintln!("step: a rough picture of {tris} triangles in {n} ms") }
                    }
                    Ok(Ok(_)) => {} Ok(Err(why)) => if why != "stopped" { eprintln!("step: no rough picture: {why}") }, Err(_) => eprintln!("step: no rough picture: its reader failed"),
                }
            }).await;
        });
        Some(stop)
    }
    /// The rough picture to each watcher of `key` (or just `only`) that takes levels and shows nothing of it yet; whether it may still go out:
    /// never once the model is there, or parts of it are, nor for an older read (`gen`).
    fn send_rough(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, p: &Arc<Plot>, only: Option<u64>, gen: Option<u64>) -> bool {
        let Some(so) = &p.solid else { return false };
        let mut st = self.st.lock().unwrap(); let State { srcs, subs, levels, places, packs, .. } = &mut *st;
        let Some(s) = srcs.get_mut(ky) else { return false };
        if s.plot.is_some() || !s.busy || !s.parts.is_empty() && s.rough.is_none() || gen.is_some_and(|g| g != s.read_gen) { return false }
        s.rough = Some(p.clone());
        for (client, subs) in subs.iter_mut().filter(|(c, _)| only.is_none_or(|o| o == **c) && levels.contains_key(c)) {
            for sub in subs.iter_mut().filter(|s| s.key == ky && s.mesh.is_none() && s.kept == 0 && !s.late && (gen.is_some() || !s.rough)) { // (a changed file's over the last one's)
                let (frame, _) = self.packed.frame(ky, p, so, Form { short: places.contains(client), pack: packs.contains(client) });
                // (a client with no room for it, or gone: the model is what it gets)
                sub.rough = hub.push_view(*client, plot::rough_frame(&frame)) == Pushed::Sent;
            }
        }
        true
    }
    /// Sets `stop` once nobody has watched `key` for LEFT_ALONE (a sixth of it when another model waits); ends when `done` drops.
    fn stop_when_left(self: &Arc<Self>, ky: &str, stop: &Arc<std::sync::atomic::AtomicBool>, done: tokio::sync::oneshot::Receiver<()>) {
        let (me, ky, stop) = (self.clone(), ky.to_string(), stop.clone());
        tokio::spawn(async move {
            let look = async { let mut left: Option<std::time::Instant> = None; loop {
                tokio::time::sleep(LEFT_ALONE / 12).await;
                if me.st.lock().unwrap().subs.values().flatten().any(|s| s.key == ky) { left = None; continue }
                let most = if me.queued.load(std::sync::atomic::Ordering::Relaxed) > 0 { LEFT_ALONE / 6 } else { LEFT_ALONE };
                if left.get_or_insert_with(std::time::Instant::now).elapsed() >= most { return }
            } };
            tokio::select! { _ = done => {} _ = look => stop.store(true, std::sync::atomic::Ordering::Relaxed) }
        });
    }
    /// A STEP's parts stream (`run_native`): a new flag on the source (an older stream of it stops), its held part frames gone.
    fn step_stream(&self, ky: &str) -> Arc<std::sync::atomic::AtomicBool> {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut st = self.st.lock().unwrap();
        if let Some(s) = st.srcs.get_mut(ky) {
            if let Some(old) = s.stop.replace(stop.clone()) { old.store(true, std::sync::atomic::Ordering::Relaxed) }
            s.parts.clear();
        }
        for subs in st.subs.values_mut() { for sub in subs.iter_mut().filter(|s| s.key == ky) { sub.parts_at = 0 } }
        stop
    }
    /// One frame of a STEP's stream onto its source and out to its watchers at once, in order; nothing once the stream is stopped.
    fn stream_frame(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, stop: &std::sync::atomic::AtomicBool, frame: Vec<u8>) {
        let frame = Arc::new(frame); self.pack_part(&frame);
        { let mut st = self.st.lock().unwrap();
          if stop.load(std::sync::atomic::Ordering::Relaxed) { return } // checked under the lock that ends it: no frame lands after the model
          let Some(s) = st.srcs.get_mut(ky) else { return };
          s.parts.push(frame); }
        self.sync_parts(hub, ky, None)
    }
    /// The end of a STEP's stream, before its model goes out: the stream stops and its frames go, so a watcher that comes later gets
    /// the model alone. A board's stream (it starts after its model) is not this.
    fn step_stream_end(&self, ky: &str) {
        let mut st = self.st.lock().unwrap();
        let Some(s) = st.srcs.get_mut(ky) else { return };
        if !solidread::is_step(&s.file) { return }
        if let Some(stop) = s.stop.take() { stop.store(true, std::sync::atomic::Ordering::Relaxed) }
        s.parts.clear();
        for subs in st.subs.values_mut() { for sub in subs.iter_mut().filter(|s| s.key == ky) { sub.parts_at = 0 } }
    }
    /// kicad.refine: a client zoomed in on a STEP it watches, around `at` (the model's millimetres) within `r`. The source is read again
    /// with its solids in that box meshed finer, and the finer model replaces the one on show (same key); a box already refined, or within
    /// the one refined and not much smaller, asks nothing. Err: not a STEP this client watches.
    pub fn refine(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, ky: &str, at: [f64; 3], r: f64) -> Result<bool, &'static str> {
        let b = focus_box(at, r);
        { let mut st = self.st.lock().unwrap();
          if !st.subs.get(&client).map_or(false, |v| v.iter().any(|s| s.key == ky)) { return Err("that model is not on show here") }
          let Some(s) = st.srcs.get_mut(ky) else { return Err("that model is not on show here") };
          if !solid_kind(s.kind) || !solidread::is_step(&s.file) || is_version(&s.file) { return Err("only a STEP part is refined") }
          // FreeCAD meshes a whole file one way: only the native mesher refines a region
          if !matches!(self.meshers().first(), Some(stepglb::Mesher::Step2glb(_))) { return Err("refining needs backplane-step2glb beside the hub") }
          let wide = |b: [f64; 6]| (0..3).map(|k| b[k + 3] - b[k]).fold(0.0, f64::max);
          if s.focus.map_or(false, |f| within(b, f) && wide(b) * 2.0 > wide(f)) { return Ok(false) }
          s.focus = Some(b); }
        self.read(hub, ky);
        Ok(true)
    }
    /// The finer model asked for cannot be had: a later read is as at rest. One is due now when no model is on show yet, or the file is
    /// another than the one shown.
    fn unfocus(&self, ky: &str, tried: Option<[f64; 6]>) {
        let mut st = self.st.lock().unwrap(); let Some(s) = st.srcs.get_mut(ky) else { return };
        if s.focus != tried { return } // another place was asked for meanwhile: that one is read next
        s.focus = None;
        if s.plot.is_none() || s.stamp.as_ref() != Some(&stamp(&s.file)) { s.again = true }
    }
    /// kicad.big: a client asked for a 3D model it watches that was refused for its size ("Load it anyway"). The source is read again up to
    /// `solid::MOST_ASKED`, and stays so while it is watched. Ok(false): it was asked for already. Err: not a 3D model this client watches.
    pub fn ask_big(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, ky: &str) -> Result<bool, &'static str> {
        { let mut st = self.st.lock().unwrap();
          if !st.subs.get(&client).map_or(false, |v| v.iter().any(|s| s.key == ky)) { return Err("that model is not on show here") }
          let Some(s) = st.srcs.get_mut(ky) else { return Err("that model is not on show here") };
          if !solid_kind(s.kind) { return Err("only a 3D model is loaded past its size") }
          if s.asked { return Ok(false) }
          s.asked = true; }
        self.read(hub, ky);
        Ok(true)
    }
    /// A board model's parts, streamed: the plan's frames go onto the source as they are made and out to its watchers. A newer model's
    /// stream stops this one (its flag), and so does the source leaving.
    fn start_parts(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, file: &str, rev: String, made: Arc<(pcb3d::stream::Plan, u64)>) {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        { let mut st = self.st.lock().unwrap();
          let Some(s) = st.srcs.get_mut(ky) else { return };
          if let Some(old) = s.stop.replace(stop.clone()) { old.store(true, std::sync::atomic::Ordering::Relaxed) }
          s.parts.clear();
          for subs in st.subs.values_mut() { for sub in subs.iter_mut().filter(|s| s.key == ky) { sub.parts_at = 0 } }
          // the board's prewarm (one worker, the lowest priority) gives way: this stream converts its models with every worker, and the
          // ones the prewarm is meshing now come from it when done
          if let Some(w) = st.warming.get(file.rsplit(['\t', '\n']).next().unwrap_or(file)) { w.store(true, std::sync::atomic::Ordering::Relaxed) } }
        let (me, hub, ky, file, home) = (self.clone(), hub.clone(), ky.to_string(), file.to_string(), self.home.clone());
        let rt = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let tools = stepglb::machine(&home);
            let cache = pcb3d::models::Cache::standard();
            let emit = |f: Vec<u8>| {
                let f = Arc::new(f); me.pack_part(&f);
                { let mut st = me.st.lock().unwrap();
                  if stop.load(std::sync::atomic::Ordering::Relaxed) { return } // checked under the lock that replaces it: no frame of an old stream lands after a new one starts
                  let Some(s) = st.srcs.get_mut(&ky) else { return };
                  s.parts.push(f); }
                let (me, hub, ky) = (me.clone(), hub.clone(), ky.clone());
                rt.spawn(async move { me.sync_parts(&hub, &ky, None) });
            };
            let t0 = std::time::Instant::now();
            let say = |text: String| { if !stop.load(std::sync::atomic::Ordering::Relaxed) { me.stage(&hub, &ky, &text, t0.elapsed().as_millis() as u64, 0) } };
            let t = pcb3d::stream::parts(&ky, &rev, &made.0, made.1, &cache, &tools, &stop, &emit, &say);
            if !stop.load(std::sync::atomic::Ordering::Relaxed) { me.stage(&hub, &ky, "", t0.elapsed().as_millis() as u64, 0) }
            // a box is either a model not found (unresolved: a variable or file missing) or one that failed to convert: said apart
            let un = &made.0.unresolved;
            let seen = if un.is_empty() { String::new() } else { format!("; not found: {}{}", un.iter().take(3).cloned().collect::<Vec<_>>().join(", "), if un.len() > 3 { format!(" and {} more", un.len() - 3) } else { String::new() }) };
            eprintln!("pcb3d: {} parts: first {} ms, 90% {} ms, all {:.0} ms ({} part frames, {} instances boxed, {} models not found, {} models failed to convert{seen})", file, t.first.map_or("-".into(), |f| format!("{f:.0}")), t.most.map_or("-".into(), |f| format!("{f:.0}")), t.all, t.models, t.boxes, un.len(), t.failed);
        });
    }
    /// A project's board opened (any of its views) or changed: its part models converted in the background, once a revision, so its 3D
    /// view finds them ready. Not for a saved version, nor when kicad-cli makes the 3D models (`viewer.board3d`).
    /// Said before a board's 2D read starts, `pay_warm` after it: on few cores the background 3D took the processor from the picture the
    /// person waits for (21 MB, 4 cores: 2.2 s instead of 0.2).
    /// `opened`: a view of the board opened, not a save.
    fn owe_warm(&self, pcb: &str, opened: bool) { if !pcb.is_empty() { self.st.lock().unwrap().warm_owed.entry(pcb.to_string()).or_insert_with(|| (std::time::Instant::now(), false)).1 |= opened; } }
    /// The background 3D a board is owed, unless its 2D picture is still being made (that read pays it at its end) or was `thrown` away (the
    /// file changed under the read: the next one pays). Saves that keep coming put it off for WARM_LATEST at most.
    fn pay_warm(self: &Arc<Self>, hub: &Arc<Hub>, pcb: &str, thrown: bool) {
        let opened = { let mut st = self.st.lock().unwrap();
          let Some((since, opened)) = st.warm_owed.get(pcb).copied() else { return };
          let drawing = thrown || st.srcs.values().any(|s| s.busy && s.file == pcb && matches!(s.kind, 0 | plotgen::NETCOLOR));
          if drawing && since.elapsed() < WARM_LATEST { return }
          st.warm_owed.remove(pcb); opened };
        self.prewarm(hub, pcb, opened);
    }
    /// The board's own model once it has been still for a while (STILL; an agent that holds the board is still at work on it). A newer save starts the time
    /// again, and it ends with the last client that shows the board (`note_shown`): one timer a board, nothing polled.
    fn make_later(self: &Arc<Self>, hub: &Arc<Hub>, st: &mut State, pcb: &str) {
        let (me, hub, f, still) = (self.clone(), hub.clone(), pcb.to_string(), st.still);
        let timer = tokio::spawn(async move {
            loop {
                tokio::time::sleep(still).await;
                let lock = hub.setting(&format!("lock.{}", super::canonical::doc_lock(&f))).await.unwrap_or_default();
                if crate::agents::lockrec::Lock::read(&lock).holder.is_none() { break }
            }
            if me.st.lock().unwrap().later.remove(&f).is_some() { me.prewarm(&hub, &f, true) }
        });
        if let Some(old) = st.later.insert(pcb.to_string(), timer.abort_handle()) { old.abort() }
    }
    /// `now`: the board's own model too, whether its 3D view was on show lately or not.
    fn prewarm(self: &Arc<Self>, hub: &Arc<Hub>, pcb: &str, now: bool) {
        if !(pcb.ends_with(".kicad_pcb") || is_altium_board(pcb)) || is_version(pcb) { return }
        let rev = stamp(pcb).rev;
        if rev.is_empty() { return }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (turn, now) = { let mut st = self.st.lock().unwrap();
          let now = now || st.seen_3d.get(pcb).is_some_and(|left| left.is_none_or(|t| t.elapsed() < SEEN_3D));
          if st.prewarmed.get(pcb).is_some_and(|p| p.0 == rev && (p.1 || !now)) { return }
          // a 3D view of this board is open: its own stream converts the parts, with every worker (a prewarm's one would hold it back)
          if st.subs.values().flatten().any(|s| solid_kind(s.key.split('|').next().and_then(|k| k.parse().ok()).unwrap_or(0)) && st.srcs.get(&s.key).map_or(false, |x| x.file == pcb)) { return }
          if st.prewarmed.len() > 64 { st.prewarmed.clear() }
          st.prewarmed.insert(pcb.to_string(), (rev, now));
          if !now { self.make_later(hub, &mut st, pcb) } else if let Some(timer) = st.later.remove(pcb) { timer.abort() }
          Self::start_warming(&mut st.warming, pcb, &stop);
          if st.warm_turns.len() > 64 { st.warm_turns.retain(|_, t| Arc::strong_count(t) > 1) }
          (st.warm_turns.entry(pcb.to_string()).or_default().clone(), now) };
        let (me, hub, pcb, home) = (self.clone(), hub.clone(), pcb.to_string(), self.home.clone());
        tokio::spawn(async move {
            if !is_altium_board(&pcb) && !Self::board3d_native(&hub).await { let mut st = me.st.lock().unwrap(); if st.warming.get(&pcb).map_or(false, |w| Arc::ptr_eq(w, &stop)) { st.warming.remove(&pcb); } return }
            let cli = super::ipc::runtime(&hub).await.cli;
            // one a board at a time: the last one, told to stop, ends its step first; of those that waited only the newest runs
            let _turn = turn.lock().await;
            if stop.load(std::sync::atomic::Ordering::Relaxed) { let mut st = me.st.lock().unwrap(); if st.warming.get(&pcb).map_or(false, |w| Arc::ptr_eq(w, &stop)) { st.warming.remove(&pcb); } return }
            let _ = tokio::task::spawn_blocking(move || {
                let bytes = crate::plat::read_file(&pcb).unwrap_or_default();
                // the board's own model too, kept by content, so its first 3D view reads it back instead of meshing it (Thunderscope: 1.5 s);
                // half made it is dropped when a newer save or the 3D view itself comes
                let stopped = || stop.load(std::sync::atomic::Ordering::Relaxed);
                let meta = pcb3d::stream::companion_bytes(std::path::Path::new(&pcb));
                let _ = std::panic::catch_unwind(|| if !now || stopped() {} else { let _ = pcb3d::mesh::unless(&stop, || pcb3d::stream::board_model_saved(&bytes, meta.as_deref())); });
                #[cfg(all(target_os = "linux", target_env = "gnu"))] if now { unsafe { libc::malloc_trim(0); } } // the meshing's memory goes back
                let r = std::panic::catch_unwind(|| pcb3d::stream::prewarm(&bytes, &pcb, &cli, &stepglb::machine(&home), &pcb3d::models::Cache::standard(), &stop));
                { let mut st = me.st.lock().unwrap(); if st.warming.get(&pcb).map_or(false, |w| Arc::ptr_eq(w, &stop)) { st.warming.remove(&pcb); } }
                match r { Ok(Ok((n, fresh, ms))) if fresh > 0 => eprintln!("pcb3d: prewarm {pcb}: {fresh} of {n} part models to convert, {ms:.0} ms{}", if stopped() { " (stopped: its 3D view converts them)" } else { "" }), Ok(Err(e)) => eprintln!("pcb3d: prewarm {pcb}: {e}"), _ => {} }
            }).await;
        });
    }
    /// A board's new prewarm takes its place in `warming`; the one it replaces (an older revision's, still converting) is told to stop, so
    /// rapid saves do not stack conversions, and a 3D view that opens later (start_parts) can still stop the one running.
    fn start_warming(warming: &mut HashMap<String, Arc<std::sync::atomic::AtomicBool>>, pcb: &str, stop: &Arc<std::sync::atomic::AtomicBool>) {
        if let Some(prev) = warming.insert(pcb.to_string(), stop.clone()) { if !Arc::ptr_eq(&prev, stop) { prev.store(true, std::sync::atomic::Ordering::Relaxed) } }
    }
    /// A Mech part shown: the project's other STEP parts (its mech/ folder) meshed ahead, one at a time, at a low priority, so a press on
    /// their chip shows them in a moment instead of after FreeCAD's seconds. A project at a time; parts already meshed are skipped, and at
    /// most WARM_MECH of them (a big library folder is not meshed whole).
    fn warm_mech(self: &Arc<Self>, root: &str, shown: &str) {
        if root.is_empty() || !self.st.lock().unwrap().mech_warming.insert(root.to_string()) { return }
        let (me, root, shown, home) = (self.clone(), root.to_string(), shown.to_string(), self.home.clone());
        tokio::task::spawn_blocking(move || {
            let tools = stepglb::machine(&home);
            let (t, mut n) = (std::time::Instant::now(), 0);
            for rel in crate::present::viewer::mech_parts(&root).into_iter().take(WARM_MECH) {
                let abs = format!("{root}/{rel}");
                if abs == shown || !solidread::is_step(&abs) { continue }
                if solidread::warm(&abs, &tools) { n += 1 }
            }
            if n > 0 { eprintln!("mech: {root}: {n} parts meshed ahead in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0) }
            me.st.lock().unwrap().mech_warming.remove(&root);
        });
    }
    /// Whether a board's 3D model is made here (pcb3d) rather than by kicad-cli: the setting `viewer.board3d` (`native`, the default, or `kicad-cli`).
    async fn board3d_native(hub: &Arc<Hub>) -> bool { hub.setting("viewer.board3d").await.as_deref() != Some("kicad-cli") }
    /// pcb3d: the bare board from its file (a saved version's too), and for a model with parts the plan of its parts, with the note of the
    /// missing ones written.
    async fn run_board3d(&self, hub: &Arc<Hub>, kind: u32, file: &str, ky: &str) -> Option<Result<(Plot, Option<Arc<(pcb3d::stream::Plan, u64)>>), String>> {
        // its model being made ahead gives way: one board is meshed at a time, and the person waits for this one
        if !is_version(file) { if let Some(w) = self.st.lock().unwrap().warming.get(file) { w.store(true, std::sync::atomic::Ordering::Relaxed) } }
        let (f, infos, cli) = (file.to_string(), self.infos(ky), super::ipc::runtime(hub).await.cli);
        tokio::task::spawn_blocking(move || {
            let r = std::panic::catch_unwind(|| {
                let t = std::time::Instant::now();
                let bytes = plotread::version(&f);
                let abs = f.rsplit(['\t', '\n']).next().unwrap_or(&f).to_string();
                // kept by content: a reopened board (after a restart, in another worktree, an old version) is read back, not meshed again
                let meta = if is_version(&f) { None } else { pcb3d::stream::companion_bytes(std::path::Path::new(&abs)) };
                let made = pcb3d::stream::board_model_saved(&bytes, meta.as_deref())?;
                let tris = made.plot.solid.as_ref().map_or(0, |s| s.n as u64);
                eprintln!("pcb3d: {abs} board {:.0} ms (parse {:.0}, mesh {:.0}), {tris} triangles", t.elapsed().as_secs_f64() * 1000.0, made.ms.0, made.ms.1);
                let light = pcb3d::stream::without_note(made.without);
                let plan = if kind == 3 { if !light.is_empty() { plotgen::write_infos(&infos.to_string_lossy(), light) } None } else {
                    let env = pcb3d::models::Env::system((!cli.is_empty()).then(|| std::path::Path::new(&cli)));
                    let dir = pcb3d::stream::board_dir(&abs);
                    let emb = pcb3d::models::embedded(&bytes, &pcb3d::models::Cache::standard().embedded_dir()); // KiCad 9's models inside the board
                    let p = pcb3d::stream::plan(&made.board, made.seat, &|raw: &str| pcb3d::models::resolve_in(raw, &dir, &env, &emb));
                    let words = [light.to_string(), pcb3d::stream::note(&made.board, &p)].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join("; ");
                    plotgen::write_infos(&infos.to_string_lossy(), &words);
                    Some(Arc::new((p, tris)))
                };
                if let Some(why) = pcb3d::stream::too_large(tris) { return Err(why) }
                Ok((made.plot, plan))
            });
            #[cfg(all(target_os = "linux", target_env = "gnu"))] unsafe { libc::malloc_trim(0); }
            r.unwrap_or_else(|_| Err(plotgen::UNREAD.to_string()))
        }).await.ok()
    }

    /// The tools that mesh a STEP on this machine.
    fn meshers(&self) -> Vec<stepglb::Mesher> {
        #[cfg(test)] if let Some(t) = self.tools.lock().unwrap().clone() { return t }
        stepglb::machine(&self.home)
    }
    fn read(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str) {
        let (kind, root, file, asked, my_gen) = { let mut st = self.st.lock().unwrap(); let Some(s) = st.srcs.get_mut(ky) else { return }; if s.busy { s.again = true; return } s.busy = true; s.rough = None; s.read_gen = s.read_gen.wrapping_add(1); (s.kind, s.root.clone(), s.file.clone(), s.asked, s.read_gen) };
        let (me, hub, ky) = (self.clone(), hub.clone(), ky.to_string());
        tokio::spawn(async move {
            // its folder first: a read in one that does not answer would keep one of the few readers' places. The next poll that finds it there reads it
            if let (false, Err(s)) = (root.is_empty(), if root.is_empty() { Ok(true) } else { crate::files::reach::ask(&root).await }) { me.unanswered(&hub, &ky, my_gen, &s.to_string()); return }
            let t0 = std::time::Instant::now();
            let solid3 = solid_kind(kind);
            let about = if solid3 {
                let previous = me.st.lock().unwrap().took.get(&file).copied();
                previous.unwrap_or_else(|| if solidread::is_step(&file) { first_estimate(kind, &file, &me.meshers()) } else { 0 })
            } else { 0 };
            let say = |text: &str| if solid3 { me.stage(&hub, &ky, text, t0.elapsed().as_millis() as u64, about) };
            // Separate 2D (`readers`: schematics, boards, Gerbers) from 3D/Mech (`solid_readers` + `solid`)
            // so slow STEP/SolidCraft conversions never head-of-line block instant 2D schematic/board loads.
            let native3d = solid3 && !file.starts_with("diff\n") && (is_altium_board(&file) || (file.ends_with(".kicad_pcb") && Self::board3d_native(&hub).await));
            // Converted CAD uses a content hash, so a board cache lookup cannot find its GLB.
            let cad = solid3 && !native3d && !is_version(&file) && solidread::is_other_cad(&file);
            let known = if solid3 && !native3d && !cad { solidread::known(kind, &file) } else { 0 };
            let fits = solid::fits_asked(known, solidread::is_step(&file), asked);
            // before the wait for the mesher: what it makes does not need it
            let first = if solid3 && known == 0 && fits && solidread::is_step(&file) && !is_version(&file) { me.first_picture(&hub, &ky, my_gen, &file) } else { None };
            let _one = if solid3 && !native3d && fits {
                let g = match me.solid.try_lock() { Ok(g) => g, Err(_) => { say("Waiting for another 3D model to finish…"); me.queued.fetch_add(1, std::sync::atomic::Ordering::Relaxed); let g = me.solid.lock().await; me.queued.fetch_sub(1, std::sync::atomic::Ordering::Relaxed); g } };
                Some(g)
            } else { None };
            let pool = if solid3 { &me.solid_readers } else { &me.readers };
            if solid3 && pool.available_permits() == 0 { say("Waiting for another drawing to finish…") }
            let _slot = pool.acquire().await.ok();
            if solid3 {
                let tools = if known == 0 && solidread::is_step(&file) { me.meshers() } else { vec![] };
                say(&stage_text(kind, &file, native3d, known > 0, &tools))
            }
            let circuit = super::tscircuit::is_source(&file);
            let circuit_stamp = || {
                let r = PathBuf::from(&root);
                async move { Stamp { rev: tokio::task::spawn_blocking(move || super::tscircuit_inputs::revision(&r)).await.unwrap_or_default(), ok: true } }
            };
            if circuit { tokio::time::sleep(Duration::from_millis(POLL_MS)).await; }
            let mut parts = None;
            let (mut sum, mut kept) = (None, None);
            // Direct GLBs also need no export or STEP refinement. Keep the size
            // refusal and saved-version paths below, as for other solid reads.
            let glb = solid3 && !native3d && !is_version(&file) && file.to_ascii_lowercase().ends_with(".glb");
            let (before, out, after) = if fits && (cad || glb) {
                let (f, dir, infos) = (file.clone(), root.clone(), me.infos(&ky));
                crate::files::reach::blocking(move || stamped_read(&f, &dir, || {
                    let read = || solidread::read_streaming(kind, &f, "", &[], &infos.to_string_lossy(), None, asked, None);
                    Some(match std::panic::catch_unwind(read) {
                        Ok(g) => (g.code, g.text, g.plot),
                        Err(_) => (3, plotgen::UNREAD.to_string(), None),
                    })
                })).await
            } else {
                let before = if circuit { circuit_stamp().await } else if is_version(&file) { Stamp::default() } else { stamp_apart(&file, &root).await };
                // a newer save: the background 3D of the older one is of no use, and gives way to this picture
                if matches!(kind, 0 | plotgen::NETCOLOR) && !is_version(&file) {
                    let rev = stamp_apart(&file, "").await.rev; let st = me.st.lock().unwrap();
                    if st.prewarmed.get(&file).is_none_or(|p| p.0 != rev) { if let Some(w) = st.warming.get(&file) { w.store(true, std::sync::atomic::Ordering::Relaxed) } }
                }
                // a live board's plot on show and the content it was made from; not when its info file is gone (a full read writes that again)
                let board = kind == 0 && plotread::is_live_board(&file);
                let had = if board { let st = me.st.lock().unwrap(); st.srcs.get(&ky).filter(|s| s.index.is_some() || me.infos(&ky).is_file()).and_then(|s| Some((s.made_of?, s.plot.clone()?))) } else { None };
                let out = if super::tscircuit::is_source(&file) {
                    let cli = crate::update::tsci::prepare(&hub, &root).await;
                    match super::tscircuit::artifact(&me.home, &root, &file, &before.rev, kind, &cli).await {
                        Ok(path) if kind == 1 => {
                            tokio::task::spawn_blocking(move || -> Result<_, String> {
                                let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                                let forms = super::sexpr::forms(&bytes).ok_or("Invalid compiled schematic")?;
                                let mut items = plotgen::sch_items(&forms);
                                items.retain(|item| item.key != "page" && item.layer != 0);
                                Ok(plotgen::items_plot(items, 1))
                            }).await.ok().map(|result| match result {
                                Ok((plot, info)) => (0, info, Some(Arc::new(plot))),
                                Err(error) => (3, error, None),
                            })
                        }
                        Ok(path) => me.run_native(&hub, kind, &root, &path.to_string_lossy(), &ky, asked).await,
                        Err(error) => Some((3, error, None)),
                    }
                } else if native3d { me.run_board3d(&hub, kind, &file, &ky).await.map(|r| match r { Ok((p, plan)) => { parts = plan; (0, String::new(), Some(Arc::new(p))) } Err(e) => (3, e, None) }) }
                    else if !fits { Some((3, solid::big_for(known, solidread::is_step(&file), asked), None)) }
                    else if board { me.run_board(&file, had.as_ref().map(|h| h.0)).await.map(|(s, same, r)| { sum = s; if same { kept = had.map(|h| h.1) } (r.0, r.1, r.2.map(Arc::new)) }) }
                    else { me.run_native(&hub, kind, &root, &file, &ky, asked).await };
                let after = if circuit { circuit_stamp().await } else if is_version(&file) { Stamp::default() } else { stamp_apart(&file, &root).await };
                (before, out, after)
            };
            let (code, text, made) = match out { Some((c, t, m)) => if before != after { (2, String::new(), None) } else { (c, t, m) }, None => (1, "cannot run the plot reader".into(), None) };
            if let Some(f) = first { f.store(true, std::sync::atomic::Ordering::Relaxed) }
            // a 2D reader in this process gives its info text with the plot: shown first, written after (write_index)
            let (index, text) = if code == 0 && made.is_some() && !solid3 { (Some(Arc::new(text)), String::new()) } else { (None, text) };
            let mut plot = if code == 0 { kept.or(made) } else { None };
            // Keep `s.busy = true` across publication (`send_to_gen` + `revision_gen`) so no concurrent reader can
            // race into publication and reorder frames; also verify `s.read_gen == my_gen` under `self.st`.
            let stale = { let mut st = me.st.lock().unwrap();
              if let Some(s) = st.srcs.get_mut(&ky) {
                  if s.read_gen != my_gen {
                      true
                  } else {
                      s.stamp = Some(before.clone());
                      s.made_of = if code == 0 { sum } else { None }; // after a read thrown away or failed the next one is made in full
                      let had_warning = s.plot.as_ref().is_some_and(|p| p.warn);
                      if circuit && code == 3 {
                          plot = s.plot.take().map(|mut previous| {
                              let frame = Arc::make_mut(&mut previous);
                              frame.warn = true;
                              frame.note = format!("Showing last successful build\n{}", text.trim());
                              previous
                          });
                      }
                      if code == LEFT { s.stamp = None; s.plot = None } // the next to open it reads it, and is shown nothing older
                      if let Some(p) = &plot {
                          s.plot = Some(p.clone()); s.rough = None;
                          if let Some(t) = &index { s.index = Some(t.clone()) }
                          // An unchanged drawing can gain or lose a compile diagnostic.
                          if circuit && (had_warning || p.warn) {
                              for sub in st.subs.values_mut().flatten().filter(|sub| sub.key == ky) {
                                  sub.fresh = true;
                              }
                          }
                      }
                      false
                  }
              } else { true } };
            if !stale {
                if solid3 {
                    let ms = t0.elapsed().as_millis() as u64;
                    if code == 0 && !is_version(&file) { me.st.lock().unwrap().took.insert(file.clone(), ms); }
                    let mb = plot.as_ref().and_then(|p| p.solid.as_ref()).map_or(0.0, |s| s.d.len() as f64 / 1048576.0);
                    if mb >= 2.0 { say(&format!("Sending the model ({mb:.1} MB)…")) }
                }
                match (&plot, code) {
                    (Some(p), _) => {
                        if solid3 && !me.st.lock().unwrap().packs.is_empty() { let (me, ky, p) = (me.clone(), ky.clone(), p.clone()); let _ = tokio::task::spawn_blocking(move || me.pack_for(&ky, &p, None)).await; } // packed off the runtime's threads
                        me.step_stream_end(&ky); // a STEP's streamed parts: the model replaces them, and no part of them comes after it
                        if me.send_to_gen(&hub, &ky, p, None, Some(my_gen)) {
                            me.revision_gen(&hub, &ky, None, Some(my_gen));
                            if let Some(plan) = parts.take() { me.start_parts(&hub, &ky, &file, before.rev.clone(), plan) }
                        }
                        if index.is_some() { me.write_index(&ky) }
                    }
                    (None, LEFT) => {} // closed while it was meshed: nobody is told, and the next to open it reads it again
                    (None, 0 | 2) => {} // half written or read again: the next poll sees the file change
                    (None, _) => { // Pv.fail: every watcher told why, and holding nothing
                        let why: String = text.trim().chars().take(200).collect();
                        let retryable = is_retryable_err(&why);
                        // a model refused for its size, not asked for yet: `big`, the page offers "Load it anyway" (kicad.big)
                        let mut frame = json!({"t":"plot","key":ky,"none":why,"retryable":retryable});
                        if solid3 && !asked && solid::is_big(&why) { frame["big"] = json!(true) }
                        let mut st = me.st.lock().unwrap(); let mut gone = vec![];
                        if st.srcs.get(&ky).is_some_and(|s| s.read_gen == my_gen) {
                            for (c, subs) in st.subs.iter_mut() { for s in subs.iter_mut().filter(|s| s.key == ky) { s.held.clear(); s.plot_id = 0; s.fresh = true; s.kept_chunks.clear(); let mut frame = frame.clone(); if s.rough { frame["rough"] = json!(true) } /* what it shows stays the rough picture */ if !hub.push(*c, frame) { gone.push(*c) } } }
                        }
                        drop(st); for c in gone { me.stop(c) } }
                }
                if matches!(code, 0 | 2) && (ky.starts_with("2|") || ky.starts_with("3|")) { me.note(&hub, &ky, None) } // Pv.handle PGot
                if solid3 { say("") }
            }
            let again = { let mut st = me.st.lock().unwrap();
              if let Some(s) = st.srcs.get_mut(&ky) {
                  if s.read_gen == my_gen { s.busy = false; }
                  // opened again just as its meshing was stopped
                  std::mem::take(&mut s.again) || code == LEFT && st.subs.values().flatten().any(|s| s.key == ky)
              } else { false } };
            if again { me.read(&hub, &ky) }
            me.pay_warm(&hub, &file, code == 2);
        });
    }
    /// A source whose folder did not answer: a page that shows nothing of it yet has the words, one that shows its picture keeps it.
    fn unanswered(&self, hub: &Arc<Hub>, ky: &str, my_gen: u64, why: &str) {
        let mut st = self.st.lock().unwrap();
        let Some(s) = st.srcs.get_mut(ky).filter(|s| s.read_gen == my_gen) else { return };
        s.busy = false; s.again = false; s.stamp = None;
        if s.plot.is_some() { return }
        for (c, subs) in st.subs.iter() { if subs.iter().any(|s| s.key == ky) { hub.push(*c, json!({"t":"plot","key":ky,"none":why,"retryable":true})); } }
    }
    /// A client's watch in a folder that does not answer: what it showed before is let go, unless `keep` (its layout), and its number, so a later one replaces it.
    fn gone_away(&self, client: u64, keep: bool) -> u64 {
        if !(keep && self.st.lock().unwrap().sets.contains_key(&client)) { self.stop(client) }
        let mut st = self.st.lock().unwrap(); st.aways += 1; let n = st.aways; st.away.insert(client, n); n
    }
    /// Whether that watch is still the client's newest.
    fn still_away(&self, client: u64, n: u64) -> bool { self.st.lock().unwrap().away.get(&client) == Some(&n) }
    /// Read a plot in process and return its status, info text or error
    /// message. A panic in a reader is an unread file, never the hub's end; a big file's memory goes back when it is done.
    async fn run_native(self: &Arc<Self>, hub: &Arc<Hub>, kind: u32, root: &str, file: &str, ky: &str, asked: bool) -> Option<(i32, String, Option<Arc<Plot>>)> {
        let f = file.to_string();
        if solid_kind(kind) {
            let infos = self.infos(ky);
            let assembly = solidread::is_assembly(file);
            if let Some(no) = assembly.then(|| solidread::assembly_refusal(root, file)).flatten() { return Some((3, no, None)) }
            // Only board exports need KiCad. Direct models should not probe
            // the installed board runtime and FreeCAD on every reopen.
            let step = solidread::is_step(file);
            let cli = if assembly { super::ipc::assembly_cli(hub).await }
                else if step || solidread::is_other_cad(file) || file.to_ascii_lowercase().ends_with(".glb") { String::new() }
                else { super::ipc::runtime(hub).await.cli };
            // a STEP not meshed yet streams: its parts go out as they are meshed, its whole model after them replaces them. A refined one
            // (zoomed in on) does not: the model on show stays until the finer one replaces it
            let focus = self.st.lock().unwrap().srcs.get(ky).and_then(|s| s.focus);
            let stream = (focus.is_none() && solidread::is_step(file) && !is_version(file) && solidread::known(kind, file) == 0).then(|| self.step_stream(ky));
            let halt = Arc::new(std::sync::atomic::AtomicBool::new(false)); let (_done, done) = tokio::sync::oneshot::channel();
            if step && !is_version(file) { self.stop_when_left(ky, &halt, done) }
            let (me, hub, ky) = (self.clone(), hub.clone(), ky.to_string());
            return tokio::task::spawn_blocking(move || {
                let i = infos.to_string_lossy().into_owned();
                let tools = if step || assembly { me.meshers() } else { vec![] };
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stepglb::until(&halt, || match &stream {
                    Some(stop) => {
                        let rev = stamp(&f).rev; let (mut done, mut n) = (0u32, 0u32);
                        let emit = |frame: Vec<u8>| me.stream_frame(&hub, &ky, stop, frame);
                        let mut on = |e: solidread::Streamed| match e {
                            solidread::Streamed::Of(of) => emit(plot::parts_frame(&ky, of, &rev)),
                            solidread::Streamed::Part { tris, faces, same, leaves } => {
                                done += leaves;
                                let mut one = |tris: &[_], faces: &[u8], at: &[[f32; 12]]| {
                                    if tris.is_empty() || tris.len() * at.len() > STREAM_PART_TRIS { return } // too big for one frame: the whole model brings it
                                    let (count, mesh) = solid::part_mesh(tris); n += 1;
                                    emit(plot::part_frame_faces(&ky, &format!("step{n}"), count, &mesh, at, &[], done, faces))
                                };
                                one(&tris, &faces, &[IDENTITY]);
                                for s in &same { one(&s.tris, &s.faces, &s.at) }
                            }
                        };
                        solidread::read_streaming(kind, &f, &cli, &tools, &i, None, asked, Some(&mut on))
                    }
                    None => solidread::read_streaming(kind, &f, &cli, &tools, &i, focus, asked, None),
                })));
                // could not be meshed finer, or not within what a model goes out with (all of it would be coarser than at rest): the model
                // on show stays
                let failed = match &r { Ok(g) => g.plot.is_none(), Err(_) => true };
                if focus.is_some() && failed && !halt.load(std::sync::atomic::Ordering::Relaxed) { me.unfocus(&ky, focus); return (2, String::new(), None) }
                match r { Ok(g) if g.plot.is_none() && halt.load(std::sync::atomic::Ordering::Relaxed) => (LEFT, String::new(), None), Ok(g) => (g.code, g.text, g.plot), Err(_) => (3, plotgen::UNREAD.to_string(), None) }
            }).await.ok()
        }
        let root = (!root.is_empty()).then(|| std::path::PathBuf::from(root));
        tokio::task::spawn_blocking(move || {
            let r = std::panic::catch_unwind(|| plotread::read_in(kind, &f, root.as_deref()));
            let o = match r {
                Ok(plotgen::Read::Plot(p, t)) => (0, t, Some(Arc::from(p))),
                Ok(plotgen::Read::Half) => (2, String::new(), None),
                Ok(plotgen::Read::Fail(m)) => (3, m, None),
                Err(_) => (3, plotgen::UNREAD.to_string(), None),
            };
            #[cfg(all(target_os = "linux", target_env = "gnu"))] unsafe { libc::malloc_trim(0); }
            o
        }).await.ok()
    }
    /// A live board's plot, with its info text; `had` is the content the plot on show was made from. The same content again is
    /// neither parsed nor plotted: (its content, true, exit code 0 with no plot).
    async fn run_board(&self, file: &str, had: Option<plotread::Sum>) -> Option<(Option<plotread::Sum>, bool, (i32, String, Option<Plot>))> {
        let f = file.to_string();
        tokio::task::spawn_blocking(move || {
            let o = match std::panic::catch_unwind(|| plotread::read_board(&f, had)) {
                Ok((sum, None)) => (sum, true, (0, String::new(), None)),
                Ok((sum, Some(plotgen::Read::Plot(p, t)))) => (sum, false, (0, t, Some(*p))),
                Ok((_, Some(plotgen::Read::Half))) => (None, false, (2, String::new(), None)),
                Ok((_, Some(plotgen::Read::Fail(m)))) => (None, false, (3, m, None)),
                Err(_) => (None, false, (3, plotgen::UNREAD.to_string(), None)),
            };
            #[cfg(all(target_os = "linux", target_env = "gnu"))] if !o.1 { unsafe { libc::malloc_trim(0); } } // (nothing was built for the same content; the trim waits on every allocating thread)
            o
        }).await.ok()
    }

    async fn poll(self: Arc<Self>, hub: Arc<Hub>) {
        let mut backend_gen = project::backend_gen();
        let mut since_look = Duration::ZERO;
        let mut wait = POLL_MS;
        // the folders being looked at, and whether one was left behind: no lock and no worker waits for a drive that is gone, nor another folder's board
        let mut looks: HashMap<String, (tokio::task::JoinHandle<Found>, bool)> = HashMap::new();
        loop {
            let woken = tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(wait)) => false,
                _ = self.wake.notified() => true,
            };
            if woken {
                wait = POLL_MS;
                since_look = WAIT_EVERY;
            } else {
                since_look += Duration::from_millis(wait);
            }
            if since_look >= WAIT_EVERY { self.look_for_waited(&hub); since_look = Duration::ZERO }
            let gen = project::backend_gen();
            if gen != backend_gen {
                backend_gen = gen;
                let sources: Vec<_> = self.st.lock().unwrap().srcs.iter().filter(|(k, _)| k.ends_with('|'))
                    .map(|(k,s)| (k.clone(), s.kind, s.root.clone())).collect();
                let resolved = tokio::task::spawn_blocking(move || sources.into_iter().map(|(k,kind,root)| (k,own_file(kind,&root))).collect::<Vec<_>>()).await.unwrap_or_default();
                let mut st = self.st.lock().unwrap();
                for (k, file) in resolved { if let Some(s) = st.srcs.get_mut(&k) {
                    if s.file != file { s.file = file; s.stamp = None; s.plot = None; s.again = s.busy; }
                } }
            }
            let mut todo: HashMap<String, Vec<Look>> = HashMap::new();
            { let mut st = self.st.lock().unwrap();
              // clients that went away
              let gone: Vec<u64> = st.subs.keys().chain(st.waiting.keys()).copied().filter(|c| !hub.is_attached(*c)).collect();
              for c in gone { st.subs.remove(&c); st.left.remove(&c); st.sets.remove(&c); st.levels.remove(&c); st.sheet_sent.retain(|(cl, _), _| *cl != c); st.waiting.remove(&c); }
              self.gc(&mut st);
              if st.subs.is_empty() && st.waiting.is_empty() { st.polling = false; return }
              let watched: std::collections::HashSet<String> = st.subs.values().flatten().map(|s| s.key.clone()).collect();
              for (k, s) in st.srcs.iter() {
                  if !watched.contains(k) || s.busy || is_version(&s.file) || looks.contains_key(&s.root) { continue }
                  todo.entry(s.root.clone()).or_default().push((k.clone(), s.read_gen, s.file.clone()))
              } }
            for (root, files) in todo { let r = root.clone(); looks.insert(root, (tokio::task::spawn_blocking(move || look_at(&r, files)), false)); }
            let until = tokio::time::Instant::now() + LOOK;
            let (mut found, mut back): (Found, Vec<String>) = (vec![], vec![]);
            for (root, (look, late)) in looks.iter_mut() {
                if *late && !look.is_finished() { continue }
                match tokio::time::timeout_at(until, look).await { Ok(f) => { found.extend(f.unwrap_or_default()); back.push(root.clone()) } Err(_) => *late = true }
            }
            for r in back { looks.remove(&r); }
            let changed: Vec<String> = { let st = self.st.lock().unwrap();
              // (a source read again meanwhile, or moved to another file, is looked at the next time)
              found.into_iter().filter(|((k, gen, file), now)| st.srcs.get(k).is_some_and(|s| !s.busy && s.read_gen == *gen && s.file == *file && s.stamp.as_ref() != Some(now))).map(|((k, ..), _)| k).collect() };
            // watch.wait.adapt: a quiet tick waits longer, any change back to the fast pace (a source's first stamp is a change,
            // so a fresh watch starts fast and a save during the quiet resets it)
            wait = next_wait(wait, !changed.is_empty());
            for k in changed {
                let file = { let st = self.st.lock().unwrap(); st.srcs.get(&k).map(|s| s.file.clone()).unwrap_or_default() };
                self.owe_warm(&file, false); // a board that changed may use new models
                self.read(&hub, &k);
                self.pay_warm(&hub, &file, false);
            }
        }
    }

    /// Pv.tree: a schematic's sheets (and the boxes a tap on a sheet symbol opens), sent as
    /// `{"t":"sheets", root, slot, gen, rows, boxes, ids, top, refs}`; `gen` only grows (the client takes a reply only if newer).
    fn sheets(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, root: &str, path: &str, tree: &str) { self.sheets_slot(hub, client, root, path, tree, tree_slot(path), None) }
    /// The sheet list of a schematic, pushed as a `sheets` frame whose `slot` the client keys the list by: the single `kicad.watch` keys it by the sheet's path
    /// (`tree_slot`, as ever); a tile of a layout's watch set keys it by its opaque tile id.
    /// `mark`: the record of what the slot holds, made only once the frame has been pushed (a list that could not be read or pushed is owed again).
    fn sheets_slot(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, root: &str, path: &str, tree: &str, slot: String, mark: Option<((u64, String), (String, String, Stamp))>) {
        let gen = self.gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let own_sch = project::read(root).sch;
        if tree.is_empty() && path.is_empty() && own_sch.is_empty() { return }
        let (me, hub, root, path, tree) = (self.clone(), hub.clone(), root.to_string(), path.to_string(), tree.to_string());
        tokio::spawn(async move {
            let file = if tree.is_empty() && !path.is_empty() && !root.is_empty() {
                let (r, p, os) = (root.clone(), path.clone(), own_sch.clone());
                tokio::task::spawn_blocking(move || resolve_tree_file(&r, &os, &p, "")).await.unwrap_or_default()
            } else {
                tree_root(&own_sch, &path, &tree)
            };
            if file.is_empty() { return }
            let (f, r) = (file.clone(), root.clone());
            let Ok(Ok(t)) = tokio::task::spawn_blocking(move || std::panic::catch_unwind(|| plotread::tree_in(&f, &r))).await else { return };
            if hub.push(client, json!({"t":"sheets","root":root,"slot":slot,"gen":gen.to_string(),"rows":t.rows,"boxes":t.boxes,"ids":t.ids,"top":t.top,"refs":t.refs})) { if let Some((k, v)) = mark { me.st.lock().unwrap().sheet_sent.insert(k, v); } }
        });
    }
    /// kicad.probe: the pieces of the chunks this client holds for `key` whose info has `name=value` (a net, a part with all its units, a schematic group),
    /// as (chunk index, piece index): the cross-probe's light.
    pub async fn probe(&self, client: u64, key_: &str, name: &str, value: &str) -> Vec<(usize, usize)> {
        // the pieces held and the text that names them, taken together
        let (sigs, f): (Vec<u32>, _) = { let st = self.st.lock().unwrap(); (st.subs.get(&client).and_then(|v| v.iter().find(|s| s.key == key_)).map(|s| s.held.iter().map(|c| c.sig).collect()).unwrap_or_default(), self.index(&st, key_)) };
        if sigs.is_empty() || name.is_empty() || value.is_empty() { return vec![] }
        // a connection from the other drawing comes as "<its key>\u{1}<group or net>": a schematic group lights the board nets of the pins it holds,
        // a board net the schematic groups holding its pads' pins (each found through the other drawing's info file); on its own drawing, itself
        let other = value.split_once('\u{1}').map(|(k, v)| (k.to_string(), v.to_string()));
        let (of, name, value, key) = (other.as_ref().map(|o| self.index(&self.st.lock().unwrap(), &o.0)), name.to_string(), value.to_string(), key_.to_string());
        let hits = tokio::task::spawn_blocking(move || {
            let t = f.text();
            match (other, of) {
                (Some((src, v)), _) if src == key => plotgen::info_scan_any(&t, &name, &[v]),
                (Some((_, v)), Some(of)) => match name.as_str() {
                    "g" => plotgen::info_scan_any(&t, "net", &plotgen::nets_of_group(&of.text(), &t, &v)),
                    "net" => plotgen::info_scan_any(&t, "g", &plotgen::groups_of_net(&of.text(), &t, &v)),
                    _ => vec![],
                },
                _ => plotgen::info_scan_any(&t, &name, &[value]),
            }
        }).await.unwrap_or_default();
        let set: std::collections::HashMap<u32, Vec<usize>> = hits.into_iter().fold(Default::default(), |mut m, (s, i)| { m.entry(s).or_default().push(i); m });
        let mut out = vec![];
        for (at, sig) in sigs.iter().enumerate() { if let Some(ix) = set.get(sig) { for i in ix { out.push((at, *i)); if out.len() >= 20000 { return out } } } }
        out
    }
    /// kicad.info: what a tapped piece is, of the chunk the phone holds at `at` for `key`.
    pub async fn info(&self, client: u64, key_: &str, at: usize, idx: usize) -> String {
        let (sig, f) = { let st = self.st.lock().unwrap(); (st.subs.get(&client).and_then(|v| v.iter().find(|s| s.key == key_)).and_then(|s| s.held.get(at)).map(|c| c.sig), self.index(&st, key_)) };
        let Some(sig) = sig else { return String::new() };
        tokio::task::spawn_blocking(move || { plotgen::info_find(&f.text(), sig, idx).trim_end().to_string() }).await.unwrap_or_default()
    }
}
/// `kept` of a watch: "<key>\t<model id in hex>", or an older phone's id alone (any of the view's models). A model is skipped only for that key.
pub fn kept_of(k: &str) -> (&str, u64) { let (key, id) = k.rsplit_once('\t').unwrap_or(("", k)); (key, u64::from_str_radix(id, 16).unwrap_or(0)) }
/// Hist.rebase: another live file (abs) in the same commit as version p; abs itself when p is live.
pub fn rebase(p: &str, abs: &str) -> String { if plotread::kind_of(p) == 1 { let f: Vec<&str> = p.split('\t').collect(); format!("git\t{}\t{}\t{}\t{abs}", f.get(1).unwrap_or(&""), f.get(2).unwrap_or(&""), f.get(3).unwrap_or(&"")) } else { abs.to_string() } }
/// Tree.root with Pv.tree.path: the file whose sheets are read (the project's root sheet, or `tree`, in the version shown; the file shown when there is none).
pub fn tree_root(sch: &str, path: &str, tree: &str) -> String {
    let shown = if plotread::kind_of(path) == 2 { "" } else { path };
    let top = if tree.is_empty() { sch } else { tree };
    if top.is_empty() { shown.to_string() } else { rebase(shown, top) }
}
/// Pv.tree.slot: which tree it is: "" the live design's, else "<gitdir>\t<commit>" of the version watched.
pub fn tree_slot(path: &str) -> String { if plotread::kind_of(path) == 1 { let f: Vec<&str> = path.split('\t').collect(); format!("{}\t{}", f.get(1).unwrap_or(&""), f.get(2).unwrap_or(&"")) } else { String::new() } }
/// The live file path underlying a live, `git\t...`, or `diff\n...` watch path.
fn live_path(p: &str) -> &str {
    if let Some(rest) = p.strip_prefix("git\t") { rest.split('\t').nth(3).unwrap_or("") }
    else if let Some(rest) = p.strip_prefix("diff\n") {
        let new = rest.split('\n').nth(1).unwrap_or("");
        new.strip_prefix("git\t").and_then(|x| x.split('\t').nth(3)).unwrap_or(new)
    } else { p }
}
/// Resolve the schematic tree root file for `(root, own_sch, path, tree)`, inferring the owning board's top schematic
/// when `tree` is empty and `path` belongs to a non-default board's hierarchy.
fn resolve_tree_file(root: &str, own_sch: &str, path: &str, tree: &str) -> String {
    if !tree.is_empty() || path.is_empty() || root.is_empty() {
        return tree_root(own_sch, path, tree);
    }
    let rel = crate::present::layout::sanitize_rel(root, live_path(path));
    let inferred = if rel.is_empty() { String::new() } else { crate::present::viewer::owning_top(root, &rel) };
    tree_root(own_sch, path, &inferred)
}
/// Hist.key.family for a live source: "kind|root|path" with the path's family (the live file a version is of).
/// Net-Color board plots (`5|`) share the normal board family (`0|`) so toggling Net-Color preserves the viewer's camera pan & zoom.
pub fn family(ky: &str) -> String {
    let mut it = ky.splitn(3, '|'); let (k, r, p) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
    let k = if k == "5" { "0" } else { k };
    format!("{k}|{r}|{}", live_path(p))
}

/// What each thread's viewer shows, as the client reports it (`viewer.state`): kind, source key, part, sheet, layer, selection; with a counter that moves at every report.
static VIEWER_STATE: std::sync::OnceLock<Mutex<HashMap<String, (u64, u64, Value)>>> = std::sync::OnceLock::new();
fn vs() -> &'static Mutex<HashMap<String, (u64, u64, Value)>> { VIEWER_STATE.get_or_init(Default::default) }
/// A client's viewer.state. A desktop client says whether its pane holds the embedded KiCad (`kicad`) and the frame it shows (`kicadFrame`):
/// kept per window (`pane_key`: its `cid`, the same across a reconnect), so two windows on one hub (two projects' KiCads, two threads) each
/// keep their own and a window that reconnects keeps its own; a report with no `kicad` (a phone, the web, an older client) says nothing of
/// any pane.
pub fn viewer_report_from(client: u64, thread: &str, state: Value) {
    if let Some(k) = state.get("kicad").and_then(Value::as_bool) {
        let key = pane_key(client);
        let mut p = panes().lock().unwrap();
        if k { if p.len() > 64 && !p.contains_key(&key) { p.clear() } p.insert(key, (thread.to_string(), state["kicadFrame"].as_str().unwrap_or("").to_string())); } else { p.remove(&key); }
    }
    let mut m = vs().lock().unwrap(); if m.len() > 512 && !m.contains_key(thread) { m.clear(); } let n = m.get(thread).map_or(0, |x| x.0) + 1; m.insert(thread.to_string(), (n, client, state)); }
/// The key of a connection's window: its desktop client's `cid` (said at its view.open, kept across reconnects: embed's registry, #1379),
/// else the connection itself (`c<id>`: a client with no cid, a test).
pub fn pane_key(client: u64) -> String { super::embed::client_cid(client).unwrap_or_else(|| format!("c{client}")) }
/// Per window (`pane_key`): the thread whose page holds that window's embedded KiCad, and the frame it shows.
fn panes() -> &'static Mutex<HashMap<String, (String, String)>> { static P: std::sync::OnceLock<Mutex<HashMap<String, (String, String)>>> = std::sync::OnceLock::new(); P.get_or_init(Default::default) }
/// A connection went away (Hub::detach): a window known only by its connection holds nothing now. A window with a cid keeps its entry: it
/// may come back on another connection (a reconnect), and whether it holds the pane is read through its latest connection (embed `pane_key`).
pub fn client_gone(client: u64) { panes().lock().unwrap().remove(&format!("c{client}")); }
/// The KiCad frame window `key`'s pane shows when that window's page is `thread`'s and holds the embedded KiCad (its viewer.state's `kicad`
/// and `kicadFrame`; KiCad's session is the project's, shared by its threads, so only the window can say which thread's page holds it).
/// None otherwise: another thread's page, a page with no KiCad, or a window that never said (a phone, the web).
pub fn pane_frame_of(key: &str, thread: &str) -> Option<String> {
    panes().lock().unwrap().get(key).filter(|(t, _)| !thread.is_empty() && t == thread).map(|(_, f)| f.clone())
}
/// (report counter, state) of a thread's viewer; (0, null) before any report.
pub fn viewer_state(thread: &str) -> (u64, Value) { let (n, _, s) = viewer_snapshot(thread); (n, s) }
/// (report counter, the client that made the report, its state) of a thread's viewer: ONE snapshot under one lock, so a picture is never paired with
/// another client's acknowledgement (an agent's show is read back from the session whose report this is).
pub fn viewer_snapshot(thread: &str) -> (u64, u64, Value) { vs().lock().unwrap().get(thread).cloned().unwrap_or((0, 0, Value::Null)) }

pub struct KicadRpc(pub Arc<Plots>);
impl KicadRpc {
    /// A watch in a folder that does not answer in time (this runs in the window's loop): the page loads, has the words once a sleeping disk would have
    /// started, and what was asked for as soon as the folder is back, unless the client watches something else by then. None: the folder answers, or it is not the hub's to ask, or the watch is a stop.
    async fn away(&self, hub: &Arc<Hub>, who: &Caller, id: &Value, method: &str, p: &Value) -> Option<Vec<Value>> {
        let (client, set) = (who.client, method == "kicad.watch.set");
        self.0.st.lock().unwrap().away.remove(&client);
        if !set && p["kind"].as_str().unwrap_or("").is_empty() { return None }
        let dir = super::folder_of(hub, p).await?;
        let words = crate::files::reach::ask_for(&dir, HERE).await.err()?.to_string();
        let root = p["root"].as_str().unwrap_or("");
        let of = |src: &Value| -> Vec<String> {
            let (kind, path) = (src["kind"].as_str().unwrap_or(""), src["path"].as_str().unwrap_or(""));
            if kind == "split" { return [1, 0, 2].map(|k| key(k, root, if k == 1 { path } else { src["board"].as_str().unwrap_or("") })).to_vec() }
            kind_of(kind).map_or(vec![], |k| if solid_kind(k) { vec![key(k, root, path), key(0, root, path)] } else { vec![key(k, root, path)] })
        };
        let mut tiles = serde_json::Map::new(); let mut keys: Vec<String> = vec![];
        if set { for src in p["sources"].as_array().into_iter().flatten().take(crate::present::layout::MAX_TILES * 2) {
            let ks = of(src); if let Some(t) = tiles.entry(src["tile"].as_str().unwrap_or("").to_string()).or_insert_with(|| json!([])).as_array_mut() { t.extend(ks.iter().map(|k| json!(k))) } keys.extend(ks) } }
        else { keys = of(p) }
        keys.sort(); keys.dedup();
        let n = self.0.gone_away(client, !set);
        let reply = json!({"t":"reply","id":id,"ok":true,"result": if set { json!({"tiles":tiles}) } else { json!({"keys":keys}) }});
        let (me, hub, who, method, again) = (KicadRpc(self.0.clone()), hub.clone(), Caller { gen: who.gen.clone(), client }, method.to_string(), p.clone());
        tokio::spawn(async move {
            let left = crate::present::offdisk::SAY.saturating_sub(crate::files::reach::since(&dir).unwrap_or_default());
            if crate::files::reach::ask_for(&dir, left).await.is_err() && me.0.still_away(client, n) { for k in &keys { hub.push(client, json!({"t":"plot","key":k,"none":words,"retryable":true})); } }
            while crate::files::reach::ask(&dir).await.is_err() {
                tokio::time::sleep(WAIT_EVERY).await;
                if !hub.is_attached(client) { me.0.st.lock().unwrap().away.remove(&client); }
                if !me.0.still_away(client, n) { return }
            }
            if me.0.still_away(client, n) { me.call(&hub, &who, &Value::Null, &method, &again).await; }
        });
        Some(vec![reply])
    }
}
/// Whether `board` sits strictly inside `root` without `..` traversal or NUL bytes, accepting `/` and `\` separators on Windows.
pub fn board_under_root(root: &str, board: &str) -> bool {
    let r = root.replace('\\', "/");
    let r = r.trim_end_matches('/');
    let b = board.replace('\\', "/");
    if r.is_empty() || b.contains('\0') || b.split('/').any(|x| x == "..") { return false }
    let prefix = format!("{r}/");
    if cfg!(windows) { b.len() > prefix.len() && b.is_char_boundary(prefix.len()) && b[..prefix.len()].eq_ignore_ascii_case(&prefix) } else { b.starts_with(&prefix) }
}

impl RpcHandler for KicadRpc {
    fn methods(&self) -> &'static [&'static str] { &["kicad.redline", "kicad.watch", "kicad.watch.set", "kicad.refine", "kicad.big", "kicad.resync", "kicad.box_select", "kicad.mech_select", "kicad.info", "kicad.warm", "kicad.probe", "kicad.open", "sexcrandr.open", "sexcrandr.pane", "kicad.install", "kicad.install.cancel", "kicad.optimize", "viewer.state", "history.steps"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            if matches!(method, "kicad.watch" | "kicad.watch.set") { if let Some(r) = self.away(hub, who, id, method, p).await { return r } }
            match method {
                "kicad.resync" => {
                    let sent = self.0.resync(hub, who.client, &s("key"));
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"subscribed":sent}})]
                }
                "kicad.watch" => {
                    let (kind, root, path, tree) = (s("kind"), s("root"), s("path"), s("tree"));
                    // PR #960: an active request with neither an absolute root nor an absolute source has no folder and is refused (Hub.folder.out Watch)
                    if !kind.is_empty() && !(crate::files::threadpath::absolute(&root) || crate::files::threadpath::absolute(&path)) { return vec![crate::files::threadpath::refusal(id)] }
                    if !kind.is_empty() && !super::known_root(hub, &root, &path).await { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that folder is not in this project"})] }
                    if !kind.is_empty() && !tree.is_empty() && !super::known_root(hub, &root, &tree).await { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that folder is not in this project"})] }
                    // kept: "<key>\t<id>" (an older phone sends the id alone)
                    let k = s("kept");
                    // (a board picked in the Boards menu must be a file of this folder)
                    let board = s("board"); if !board.is_empty() && !((board.ends_with(".kicad_pcb") || is_altium_board(&board)) && board_under_root(&root, &board)) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that board is not in this project"})] }
                    let force = p.get("force").and_then(Value::as_bool) == Some(true);
                    if p.get("fresh").and_then(Value::as_bool) == Some(true) { self.0.forget(who.client) }
                    // a connection's set is let go by the presenter's leave to one tile, or when the connection shows another thread; any other plain watch is folded into it
                    if let Some(set_for) = self.0.set_thread(who.client) {
                        if p.get("leave").and_then(Value::as_bool) == Some(true) || set_for != crate::session::target_thread(who.client) { self.0.release_set(who.client) }
                    }
                    self.0.takes_places(who.client, p);
                    let ticket = crate::session::begin_watch(who.client);
                    let keys = if kind == "split" { self.0.watch_split(hub, who.client, &root, &path, &tree, &board, force, kept_chunks(p)) }
                    else {
                        // keptModels: the 3D sources whose models the client still holds (the desktop's few kept 3D pages)
                        let holds: Vec<String> = p.get("keptModels").and_then(Value::as_array).into_iter().flatten().take(16).filter_map(|v| v.as_str().map(str::to_string)).collect();
                        self.0.watch_holding(hub, who.client, kind_of(&kind), &root, &path, &tree, kept_of(&k), force, &holds, kept_chunks(p))
                    };
                    if crate::session::finish_watch(who.client, ticket, p) { hub.bump_views(); }
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"keys":keys}})]
                }
                // a layout of several tiles: the client's whole set of sources at once (each distinct source once; one that stays is not restarted); every tile is named
                // by its opaque id, and a thread of another machine's request carries `on` as for kicad.watch
                "kicad.watch.set" => {
                    let root = s("root");
                    if !(crate::files::threadpath::absolute(&root)) { return vec![crate::files::threadpath::refusal(id)] }
                    if !super::known_root(hub, &root, "").await { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that folder is not in this project"})] }
                    let Some(list) = p.get("sources").and_then(Value::as_array) else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"sources are a list"})] };
                    if list.len() > crate::present::layout::MAX_TILES * 2 { return vec![json!({"t":"reply","id":id,"ok":false,"error":"too many tiles"})] }
                    let mut views = vec![]; let mut tiles: serde_json::Map<String, Value> = serde_json::Map::new();
                    for src in list {
                        let (tile, kind, path) = (src["tile"].as_str().unwrap_or(""), src["kind"].as_str().unwrap_or(""), src["path"].as_str().unwrap_or("").to_string());
                        let Some(k) = kind_of(kind).filter(|k| *k <= 2 || *k == plotgen::NETCOLOR) else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"a tile watches a board, a schematic or a 3D model"})] };
                        if tile.is_empty() || tile.len() > 32 { return vec![json!({"t":"reply","id":id,"ok":false,"error":"a tile has an id"})] }
                        let tree = src["tree"].as_str().unwrap_or("");
                        if !tree.is_empty() && !super::known_root(hub, &root, tree).await { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that folder is not in this project"})] }
                        if !path.is_empty() && !super::known_root(hub, &root, &path).await { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that folder is not in this project"})] }
                        // every tile keeps the COMPLETE list of the keys it draws from (a 3D tile of a board has two; a plot shared by tiles is each one's)
                        let entry = tiles.entry(tile.to_string()).or_insert_with(|| json!([]));
                        for ky in Plots::keys_for(k, &root, &path) { if !entry.as_array().unwrap().iter().any(|x| x == &json!(ky)) { entry.as_array_mut().unwrap().push(json!(ky)) } }
                        views.push((k, path, src["force"].as_bool() == Some(true)));
                    }
                    self.0.takes_places(who.client, p);
                    match self.0.watch_set(hub, who.client, &root, &views) {
                        Ok(_) => {
                            // a schematic tile's sheet list, keyed by its tile id, for each tile slot that does not hold the current one
                            self.0.deliver_sheets(hub, who.client, &root, list);
                            vec![json!({"t":"reply","id":id,"ok":true,"result":{"tiles":tiles}})]
                        }
                        Err(why) => vec![json!({"t":"reply","id":id,"ok":false,"error":why})],
                    }
                }
                // the client zoomed in on a STEP: its solids there meshed finer, the model replaced when they are (Plots::refine)
                "kicad.refine" => {
                    let n = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|x| x.is_finite());
                    let at = p.get("at").and_then(Value::as_array).map(|a| a.iter().map(|v| n(Some(v))).collect::<Option<Vec<f64>>>()).flatten();
                    let (Some(at), Some(r)) = (at.filter(|a| a.len() == 3), n(p.get("r")).filter(|r| *r > 0.0)) else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"refine takes at [x, y, z] and r"})] };
                    match self.0.refine(hub, who.client, &s("key"), [at[0], at[1], at[2]], r) {
                        Ok(started) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"started":started}})],
                        Err(why) => vec![json!({"t":"reply","id":id,"ok":false,"error":why})],
                    }
                }
                // "Load it anyway": a 3D model refused for its size, read past the limit (Plots::ask_big)
                "kicad.big" => match self.0.ask_big(hub, who.client, &s("key")) {
                    Ok(started) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"started":started}})],
                    Err(why) => vec![json!({"t":"reply","id":id,"ok":false,"error":why})],
                },
                "kicad.warm" => { // the saved versions before and after a step, plotted ahead
                    let (kind, root) = (s("kind"), s("root"));
                    let k = kind_of(&kind).filter(|k| *k <= 1 || *k == plotgen::NETCOLOR).unwrap_or(0);
                    for path in [s("before"), s("after")] {
                        if path.is_empty() || !super::known_root(hub, &root, &path).await { continue }
                        self.0.warm(hub, k, &root, &path);
                    }
                    vec![json!({"t":"reply","id":id,"ok":true})]
                }
                // Open in KiCad: the thread's design in the desktop KiCad (kicad/open.rs); the reply and a line in the thread say how it went
                "kicad.open" => match super::open::open(hub, &s("thread"), &s("key")).await {
                    Ok(what) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"opened":what}})],
                    Err(why) => vec![json!({"t":"reply","id":id,"ok":false,"error":why})],
                },
                "sexcrandr.pane" if p["action"] == "scene" => { crate::agents::sexcrandr::pane::scene_later(hub, who.client, id, p); vec![] }
                "sexcrandr.pane" => match crate::agents::sexcrandr::pane::request(hub, who.client, p).await {
                    Ok(result) => vec![json!({"t":"reply","id":id,"ok":true,"result":result})],
                    Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e.to_string()})],
                },
                // Open in SexyRendr: native wgpu-native + Dear ImGui companion PCB studio window
                "sexcrandr.open" => match crate::agents::sexcrandr::open_viewer(hub, &s("thread"), &s("key")).await {
                    Ok(what) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"opened":what}})],
                    Err(why) => vec![json!({"t":"reply","id":id,"ok":false,"error":why})],
                },
                // Install KiCad (Settings > CAD): refused, or started; how it goes is the info key `kicad.install` (kicad/install.rs)
                "kicad.install" => match super::install::install_version(hub, p.get("consent").and_then(Value::as_bool).unwrap_or(false), p.get("version").and_then(Value::as_str)).await {
                    Ok(what) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"started":what}})],
                    Err(why) => vec![json!({"t":"reply","id":id,"ok":false,"error":why})],
                },
                "kicad.install.cancel" => {
                    let cancelled = super::install::cancel(hub).await;
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"cancelled":cancelled}})]
                }
                "history.steps" => vec![json!({"t":"reply","id":id,"ok":true,"result": super::histsteps::steps(hub, &s("thread"), &s("kind"), &s("file")).await})],
                "viewer.state" => { // the client says what its viewer shows (the thread is the raw id)
                    viewer_report_from(who.client, &s("thread"), p.get("state").cloned().unwrap_or(Value::Null));
                    vec![json!({"t":"reply","id":id,"ok":true})]
                }
                "kicad.box_select" | "kicad.mech_select" => {
                    match selection::query(&self.0, who.client, &s("key"), method == "kicad.mech_select", p).await {
                        Ok(v) => vec![json!({"t":"reply","id":id,"ok":true,"result":v})],
                        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    }
                }
                "kicad.probe" => {
                    let m = self.0.probe(who.client, &s("key"), &s("name"), &s("value")).await;
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"matches": m.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>()}})]
                }
                // #2016 the board viewer's Optimize tracks: KiCad's optimizer on the picked track's line (or its net), on the live board this client
                // watches, through kicad_edit as the thread it shows (its one-writer lock; the pours refilled and the board saved after)
                "kicad.optimize" => {
                    let fail = |e: &str| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
                    let key = s("key");
                    let watched = self.0.st.lock().unwrap().subs.get(&who.client).is_some_and(|subs| subs.iter().any(|sub| sub.key == key));
                    let file = self.0.st.lock().unwrap().srcs.get(&key).filter(|src| src.kind == 0).map(|src| src.file.clone());
                    let Some(file) = file.filter(|f| watched && f.ends_with(".kicad_pcb") && plotread::kind_of(f) == 0 && crate::files::threadpath::absolute(f)) else { return fail("Optimize works on the live board shown here") };
                    let op = match super::kedit::viewer_optimize_op(p) { Ok(op) => op, Err(e) => return fail(&e) };
                    // the thread the edit goes as: the one this connection shows (desktop), or the one a browser names; the board must be of its
                    // project (its root, or its worktree's main copy), so a board of another project shown beside it is never saved as this thread
                    let Some(thread) = crate::session::target_thread(who.client).or_else(|| Some(s("thread")).filter(|t| !t.is_empty())) else { return fail("Open the board in a thread") };
                    let root_raw = {
                        let m = hub.model().await;
                        m.threads.get(&thread).and_then(|t| {
                            if !t.worktree.is_empty() {
                                Some((true, t.worktree.clone()))
                            } else {
                                m.projects.get(&t.project).filter(|p| !p.removed).map(|p| (false, p.root.clone()))
                            }
                        })
                    };
                    let root = root_raw.map(|(is_wt, r)| if is_wt { super::canonical::design_root(&r) } else { r });
                    if !root.is_some_and(|r| !r.is_empty() && super::is_under(&file, &r)) { return fail("That board is not of this thread's project") }
                    let Some(ag) = super::bomedit::agents() else { return fail("The hub's agents are not running") };
                    let (ok, r) = ag.tool_kicad_edit(&thread, &json!({"path": file, "ops": [op], "message": "Optimize tracks", "show": false, "person_seen": true, "check": false})).await;
                    if !ok { return fail(r["error"].as_str().unwrap_or("Optimize failed")) }
                    // optimized in KiCad but the pours or the save did not follow: said, never a success
                    if let Some(e) = r["refill_error"].as_str().or(r["not_saved"].as_str()) { return fail(e) }
                    vec![json!({"t":"reply","id":id,"ok":true,"result": r["results"][0].clone()})]
                }
                "kicad.redline" => {
                    let fail = |e: &str| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
                    let key = s("key");
                    if s("thread").is_empty() || !matches!(key.split('|').next(), Some("0" | "1" | "5")) {
                        return fail("Open a board or schematic in a thread")
                    }
                    let Ok(_slot) = self.0.readers.try_acquire() else {return fail("Plot reader busy. Try again")};
                    let (chunks, file) = { let st = self.0.st.lock().unwrap(); (st.subs.get(&who.client)
                        .and_then(|subs| subs.iter().find(|sub| sub.key == key && !sub.held.is_empty())).map(|sub|sub.held.clone()), self.0.index(&st, &key)) };
                    let Some(chunks) = chunks else { return fail("View changed. Reopen the plot") };
                    let dir = hub.cfg.home.join("kicad-comments");
                    let mut req = p.clone();
                    let board = {
                        let st = self.0.st.lock().unwrap();
                        let Some(src) = st.srcs.get(&key) else { return fail("View changed") };
                        req["source_file"] = json!(src.file);
                        (src.kind == 1).then(|| self.0.index(&st, &self::key(0, &src.root, "")))
                    };
                    let result = tokio::task::spawn_blocking(move || {
                        let board = board.map(|f| f.text()).unwrap_or_default();
                        let infos = file.read().map_err(|_|"Missing plot index")?;
                        super::redline::render(req, chunks, &infos, &board, dir)
                    }).await;
                    let comment = match result {Ok(Ok(c)) => c, Ok(Err(e))=>return fail(e), _=>return fail("Render failed")};
                    if p["preview"]==true{return vec![json!({"t":"reply","id":id,"ok":true,"result":comment})]}
                    let Some(handler) = hub.rpc_for("kicad.comment.post") else {return fail("Comments unavailable")};
                    drop(_slot);
                    // Poll the turn on its own task. The nested data/viewer/comment/agent
                    // futures otherwise exhaust a debug Tokio worker's stack.
                    let caller = Caller { gen: who.gen.clone(), client: who.client };
                    let (hub, call_id) = (hub.clone(), id.clone());
                    tokio::spawn(async move {
                        handler.call(&hub, &caller, &call_id, "kicad.comment.post", &comment).await
                    }).await.unwrap_or_else(|_|fail("Could not post markup"))
                }
                _ => { // kicad.info
                    let num = |k: &str| p.get(k).map(|v| v.as_u64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).unwrap_or(0)).unwrap_or(0) as usize;
                    let text = self.0.info(who.client, &s("key"), num("at"), num("idx")).await;
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"info":text}})]
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_save_during_a_standalone_model_read_changes_its_stamp() {
        let d = crate::plat::tmp::dir("cad-read");
        let f = d.join("part.sc");
        std::fs::write(&f, "first").unwrap();
        let (before, _, after) = stamped_read(&f.to_string_lossy(), &d.to_string_lossy(), || std::fs::write(&f, "updated").unwrap());
        assert_ne!(before, after);
        let (next, _, unchanged) = stamped_read(&f.to_string_lossy(), &d.to_string_lossy(), || ());
        assert_eq!(after, next);
        assert_eq!(next, unchanged);
        assert_eq!(stage_text(2, "part.sc", false, false, &[]), "Reading part.sc…");
    }

    /// A person opens the Schematic view of a new, empty project and an agent then makes the schematic: the view said "No schematic in
    /// this project yet" and stayed so until it was closed and opened again. The view now waits, and the drawing arrives by itself.
    #[tokio::test] async fn a_view_opened_before_the_projects_first_schematic_gets_it_when_it_appears() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir("wait-home"), crate::plat::tmp::dir("wait-proj"));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let root = proj.to_string_lossy().into_owned();
        let mut out = hub.attach(7);
        let keys = plots.watch(&hub, 7, Some(1), &root, "", "", ("", 0), false);
        assert_eq!(keys, vec![key(1, &root, "")]);
        match out.try_recv() { Ok(Out::Value(v)) => assert_eq!(v["none"], "No schematic in this project yet"), _ => panic!("the empty view is told so") }
        assert_eq!(plots.st.lock().unwrap().waiting.get(&7), Some(&Wait { kind: 1, root: root.clone(), tree: String::new() }));
        // the agent writes the project: the drawing comes without another request, under the key the view already shows
        let fx = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        std::fs::create_dir_all(proj.join("boards/lamp")).unwrap();
        std::fs::write(proj.join("boards/lamp/lamp.kicad_pro"), "{}").unwrap();
        std::fs::copy(fx, proj.join("boards/lamp/lamp.kicad_sch")).unwrap();
        let mut got = false;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            while let Ok(o) = out.try_recv() { if let Out::Raw(b) = o { if b.windows(4).any(|w| w == b"plot") { got = true } } }
            if got { break }
        }
        assert!(got, "the schematic's plot reached the waiting view");
        assert!(plots.st.lock().unwrap().waiting.is_empty(), "the wait is over");
        // a view that is closed, or replaced by another, waits no more
        std::fs::remove_file(proj.join("boards/lamp/lamp.kicad_sch")).unwrap();
        plots.watch(&hub, 7, Some(1), &root, "", "", ("", 0), false); assert_eq!(plots.st.lock().unwrap().waiting.len(), 1);
        plots.stop(7); assert!(plots.st.lock().unwrap().waiting.is_empty());
        plots.watch(&hub, 7, Some(0), &root, "", "", ("", 0), false); assert_eq!(plots.st.lock().unwrap().waiting.get(&7).map(|w| w.kind), Some(0), "a board view waits for the board");
        plots.watch(&hub, 7, None, "", "", "", ("", 0), false); assert!(plots.st.lock().unwrap().waiting.is_empty());
        let _ = std::fs::remove_dir_all(&home); let _ = std::fs::remove_dir_all(&proj);
    }
    /// A layout's watch set: each distinct source once, a source that stays is not restarted (no frames, no stop and start), one that is gone is dropped,
    /// the set is bounded.
    #[tokio::test] async fn a_watch_set_holds_each_distinct_source_once_and_a_focus_move_sends_nothing() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir("wset-home"), crate::plat::tmp::dir("wset-proj"));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let root = proj.to_string_lossy().into_owned();
        let fx = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        std::fs::write(proj.join("b.kicad_pro"), "{}").unwrap();
        std::fs::copy(fx, proj.join("b.kicad_sch")).unwrap();
        std::fs::write(proj.join("b.kicad_pcb"), "not a valid kicad_pcb").unwrap();
        let mut out = hub.attach(9);
        let views = vec![(1u32, String::new(), false), (0, String::new(), false), (1, String::new(), false), (0, String::new(), false)];
        let keys = plots.watch_set(&hub, 9, &root, &views).unwrap().0;
        assert_eq!(keys.len(), 2, "two tiles drawing the same two sources: each watched once: {keys:?}");
        assert_eq!(plots.watched_keys(9).len(), 2);
        // the frames of the start arrive; then a focus move (the same set again) sends nothing
        tokio::time::sleep(Duration::from_millis(600)).await;
        while out.try_recv().is_ok() {}
        let again = plots.watch_set(&hub, 9, &root, &views).unwrap().0;
        assert_eq!(again, keys);
        tokio::time::sleep(Duration::from_millis(400)).await;
        let mut frames = 0; while let Ok(o) = out.try_recv() { if let Out::Value(v) = o { if v["t"] == "plot" { frames += 1 } } }
        assert_eq!(frames, 0, "an unchanged set sends no frame: no stop, no start");
        // a source that is gone is dropped, the one that stays is kept
        plots.watch_set(&hub, 9, &root, &[(1, String::new(), false)]).unwrap();
        assert_eq!(plots.watched_keys(9), vec![key(1, &root, "")]);
        // nothing at all stops them
        plots.watch_set(&hub, 9, &root, &[]).unwrap();
        assert!(plots.watched_keys(9).is_empty());
        // bounded
        let many: Vec<(u32, String, bool)> = (0..=MAX_WATCH_SOURCES).map(|i| (1u32, format!("{root}/s{i}.kicad_sch"), false)).collect();
        for i in 0..=MAX_WATCH_SOURCES { std::fs::write(proj.join(format!("s{i}.kicad_sch")), "(kicad_sch)").unwrap(); }
        assert!(plots.watch_set(&hub, 9, &root, &many).is_err(), "more than MAX_WATCH_SOURCES sources are refused");
        assert!(plots.watched_keys(9).is_empty(), "a refused set changes nothing");
    }

    #[tokio::test] async fn a_forced_split_watch_re_reads_a_failed_unchanged_source_and_keeps_siblings() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir("fsplit-home"), crate::plat::tmp::dir("fsplit-proj"));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let root = proj.to_string_lossy().into_owned();
        let fx = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        std::fs::write(proj.join("b.kicad_pro"), "{}").unwrap();
        std::fs::copy(fx, proj.join("b.kicad_sch")).unwrap();
        // Corrupt board file: 3D pane fails with a none frame; file stamp stays unchanged across Retry
        std::fs::write(proj.join("b.kicad_pcb"), "not a valid kicad_pcb").unwrap();
        let mut out = hub.attach(9);
        let keys = plots.watch_split(&hub, 9, &root, "", "", "", false, Default::default());
        assert_eq!(keys.len(), 3, "split subscribes to schematic, board, and 3d");
        let solid_key = key(2, &root, "");
        let mut first_fail = false;
        for _ in 0..600 { // up to 30 s: a read takes long on a busy computer
            tokio::time::sleep(Duration::from_millis(50)).await;
            while let Ok(o) = out.try_recv() {
                if let Out::Value(v) = o {
                    if v["key"] == solid_key && v.get("none").is_some() { first_fail = true; }
                }
            }
            if first_fail { break }
        }
        assert!(first_fail, "initial Split watch produced a none frame for the failed 3D source");
        // Drain any remaining frames from the first watch
        tokio::time::sleep(Duration::from_millis(100)).await;
        while out.try_recv().is_ok() {}
        // Non-forced watch with unchanged file does nothing; forced watch re-reads the failed unchanged source and keeps all 3 panes subscribed
        plots.watch_split(&hub, 9, &root, "", "", "", true, Default::default());
        let mut second_fail = false;
        for _ in 0..600 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            while let Ok(o) = out.try_recv() {
                if let Out::Value(v) = o {
                    if v["key"] == solid_key && v.get("none").is_some() { second_fail = true; }
                }
            }
            if second_fail { break }
        }
        assert!(second_fail, "forced Split watch performed a second read of the unchanged failed source");
        let sub_keys: Vec<String> = plots.st.lock().unwrap().subs.get(&9).map(|v| v.iter().map(|s| s.key.clone()).collect()).unwrap_or_default();
        assert_eq!(sub_keys, keys, "all three Split panes remain subscribed after forced retry");
        plots.stop(9);
        let _ = std::fs::remove_dir_all(&home); let _ = std::fs::remove_dir_all(&proj);
    }
    /// A model whose equal parts are written once goes so to the client that asks for it (`places`) and whole to any other; both hold the
    /// same model afterwards, by the id either names it with.
    #[tokio::test] async fn equal_parts_go_once_only_to_a_client_that_places_them() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let home = crate::plat::tmp::dir("places");
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home); let ky = "2|/p/mech/rack.step|".to_string();
        let (n, d) = solid::part_mesh(&[super::super::glb::Tri3 { a: [0.0; 3], b: [0.1, 0.0, 0.0], c: [0.0, 0.0, 0.1], color: 7 }]);
        let mut same: Vec<u8> = [n, 50, d.len() as u32, 0].iter().flat_map(|w| w.to_le_bytes()).collect();
        for k in 0..50 { let mut m = IDENTITY; m[3] = k as f32 * 500.0; same.extend(m.iter().flat_map(|x| x.to_le_bytes())) }
        same.extend(&d);
        let short = plot::Short { same, ..Default::default() };
        let (n, d, faces) = plot::unfold(&short, 100).unwrap();
        let so = plot::Solid { n, b: plot::mesh_box(n, &d).unwrap(), d, faces, without: "", short: Some(Box::new(short.clone())) };
        let p = Arc::new(solid::plot(Some(so.clone())));
        let (mut old, mut new) = (hub.attach(7), hub.attach(8));
        let sub = |kept| Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0, late: false, base: None, rough: false };
        let watch = |kept| { let mut st = plots.st.lock().unwrap(); for c in [7, 8] { st.subs.insert(c, vec![sub(kept)]); } };
        let raw = |out: &mut crate::hub::Outbox| { let mut v = vec![]; while let Ok(o) = out.try_recv() { if let Out::Raw(b) = o { v.push(b.to_vec()) } } v };
        plots.takes_places(7, &json!({})); plots.takes_places(8, &json!({"places": true}));
        watch(0); plots.send_to(&hub, &ky, &p, None);
        assert_eq!(raw(&mut old), [plot::solid_frame(&ky, &so)], "a client that never heard of it");
        assert_eq!(raw(&mut new), [plot::short_frame(&ky, &so, &short)]);
        plots.send_to(&hub, &ky, &p, None);
        assert!(raw(&mut old).is_empty() && raw(&mut new).is_empty(), "sent once");
        watch(plot::mesh_id(&so.d)); plots.send_to(&hub, &ky, &p, None);
        assert!(raw(&mut old).is_empty() && raw(&mut new).is_empty(), "named by its id: held already");
        plots.send_to(&hub, &ky, &p, None);
        assert!(raw(&mut old).is_empty() && raw(&mut new).is_empty(), "and still held the next time");
        plots.takes_places(8, &json!({})); watch(0); plots.send_to(&hub, &ky, &p, None);
        assert_eq!(raw(&mut new), [plot::solid_frame(&ky, &so)], "each watch says it anew");
        plots.takes_places_unless(true, 8, &json!({"places": true})); watch(0); plots.send_to(&hub, &ky, &p, None);
        assert_eq!(raw(&mut new), [plot::solid_frame(&ky, &so)], "BACKPLANE_STEP_FLAT=1");
        plots.takes_places(8, &json!({"places": true})); plots.stop(8);
        assert!(plots.st.lock().unwrap().places.is_empty(), "nothing kept of a client that left");
    }
    /// A client that reads packed meshes is sent the model and its parts so, one that does not as before; a change of it is a patch between
    /// packed frames, and one whose mesh does not pack goes as it is.
    #[tokio::test] async fn a_client_that_reads_packed_meshes_is_sent_them() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let home = crate::plat::tmp::dir("packs");
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home); let ky = "2|/p/mech/plate.step|".to_string();
        let model = |bump: usize| {
            let h = |i: usize, j: usize| if (i, j) == (bump, bump) { 0.002 } else { ((i * 7919 + j * 104729) % 97) as f32 * 1e-5 }; let at = |i: usize, j: usize| [i as f32 * 0.001, h(i, j), j as f32 * 0.0013];
            let ts: Vec<_> = (0..40).flat_map(|j| (0..40).flat_map(move |i| [[(i, j), (i + 1, j), (i + 1, j + 1)], [(i, j), (i + 1, j + 1), (i, j + 1)]])).map(|t| { let [a, b, c] = t.map(|(i, j)| at(i, j)); super::super::glb::Tri3 { a, b, c, color: 7 } }).collect();
            Arc::new(solid::plot(solid::of(&ts)))
        };
        let (a, b) = (model(3), model(30));
        let whole = |p: &Arc<Plot>| plot::solid_frame(&ky, p.solid.as_ref().unwrap()); let packed = |p: &Arc<Plot>| plot::packed_frame(&whole(p)).unwrap();
        assert!(packed(&a).len() * 2 < whole(&a).len());
        let copy = "2|/p|/p/mech/copy.step";
        plots.packed.model(&ky, &a, false);
        plots.packed.model(copy, &a, false);
        let second = plot::solid_frame(copy, a.solid.as_ref().unwrap());
        assert_eq!(*plots.packed.have(&a, false, copy).unwrap(), plot::packed_frame(&second).unwrap());
        assert_eq!(*plots.packed.have(&a, false, &ky).unwrap(), packed(&a));
        let (mut old, mut new) = (hub.attach(7), hub.attach(8));
        let raw = |out: &mut crate::hub::Outbox| { let mut v = vec![]; while let Ok(o) = out.try_recv() { if let Out::Raw(b) = o { v.push(b.to_vec()) } } v };
        { let mut st = plots.st.lock().unwrap(); st.srcs.insert(ky.clone(), Src { kind: 2, file: "/p/mech/plate.step".into(), plot: Some(a.clone()), ..Default::default() });
          for c in [7, 8] { st.subs.insert(c, vec![Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0, late: false, base: None, rough: false }]); } }
        let local = u64::MAX - 112;
        crate::settings::signin_remote::note_local(local);
        plots.takes_places(local, &json!({"pack": true}));
        crate::settings::signin_remote::forget(local);
        assert!(!plots.st.lock().unwrap().form(local).pack);
        plots.takes_places(7, &json!({"patch": true})); plots.takes_places(8, &json!({"patch": true, "pack": true}));
        let so = a.solid.as_ref().unwrap(); let part = plot::part_frame("2|k", "step1", so.n, &so.d, &[IDENTITY], &[], 1);
        plots.stream_frame(&hub, &ky, &std::sync::atomic::AtomicBool::new(false), part.clone());
        assert_eq!(raw(&mut old), [part.clone()]); assert_eq!(raw(&mut new), [plot::packed_frame(&part).unwrap()]);
        plots.step_stream_end(&ky); plots.send_to(&hub, &ky, &a, None);
        assert_eq!(raw(&mut old), [whole(&a)], "a client that never heard of it"); assert_eq!(raw(&mut new), [packed(&a)]);
        plots.st.lock().unwrap().srcs.get_mut(&ky).unwrap().plot = Some(b.clone()); plots.send_to(&hub, &ky, &b, None);
        let patch = |x: Vec<u8>, y: Vec<u8>| crate::wire::bytepatch::model(&ky, &x, &y).unwrap_or(y);
        assert_eq!(raw(&mut old), [patch(whole(&a), whole(&b))]); assert_eq!(raw(&mut new), [patch(packed(&a), packed(&b))]);
        let odd = Arc::new(solid::plot(Some(plot::Solid { n: 1, b: [0; 6], d: vec![3; 100_000], faces: vec![], without: "", short: None })));
        plots.st.lock().unwrap().srcs.get_mut(&ky).unwrap().plot = Some(odd.clone()); plots.send_to(&hub, &ky, &odd, None);
        assert_eq!(raw(&mut new), [patch(packed(&b), whole(&odd))], "not a mesh: as it is");
        assert_eq!(plots.st.lock().unwrap().subs[&8][0].base.as_ref().unwrap().1, Form::default(), "and known to be held so");
        assert!(plots.resync(&hub, 8, &ky)); assert_eq!(raw(&mut new), [whole(&odd)]);
        plots.st.lock().unwrap().srcs.get_mut(&ky).unwrap().plot = Some(a.clone()); plots.send_to(&hub, &ky, &a, None);
        assert_eq!(raw(&mut new), [patch(whole(&odd), packed(&a))]);
        drop((a, b)); plots.stop(8);
        assert!(plots.st.lock().unwrap().packs.is_empty(), "nothing kept of a client that left");
    }
    /// A changed model goes as a patch of the one before to the client that takes patches, as itself to the other; a client whose patch did
    /// not fit is sent the whole on `kicad.resync`, its parts after it, and patches again from there.
    #[tokio::test] async fn a_changed_model_goes_as_a_patch_of_the_one_sent() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let home = crate::plat::tmp::dir("modelpatch");
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home); let ky = "2|/p/a.kicad_pcb|".to_string();
        let model = |moved: usize| {
            let mut d: Vec<u8> = (0..40_000u32).flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()).collect();
            d[moved..moved + 30].fill(1);
            Arc::new(solid::plot(Some(plot::Solid { n: 40, b: [0, 0, 0, 9, 9, 9], d, faces: vec![], without: "", short: None })))
        };
        let whole = |p: &Arc<Plot>| plot::solid_frame(&ky, p.solid.as_ref().unwrap());
        let (mut old, mut new) = (hub.attach(7), hub.attach(8));
        { let mut st = plots.st.lock().unwrap();
          st.srcs.insert(ky.clone(), Src { kind: 2, parts: vec![Arc::new(b"part".to_vec())], ..Default::default() });
          for c in [7, 8] { st.subs.insert(c, vec![Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 1, late: false, base: None, rough: false }]); } }
        let raw = |out: &mut crate::hub::Outbox| { let mut v = vec![]; while let Ok(o) = out.try_recv() { if let Out::Raw(b) = o { v.push(b.to_vec()) } } v };
        let send = |p: &Arc<Plot>| { plots.st.lock().unwrap().srcs.get_mut(&ky).unwrap().plot = Some(p.clone()); plots.send_to(&hub, &ky, p, None); };
        plots.takes_places(7, &json!({})); plots.takes_places(8, &json!({"patch": true}));
        let (a, b, c) = (model(1000), model(50_000), model(90_000));
        send(&a);
        assert_eq!(raw(&mut old), [whole(&a)]); assert_eq!(raw(&mut new), [whole(&a)], "nothing held yet: the whole");
        send(&b);
        assert_eq!(raw(&mut old), [whole(&b)], "a client that never heard of it");
        let patch = crate::wire::bytepatch::model(&ky, &whole(&a), &whole(&b)).unwrap();
        assert!(patch.len() < 500, "{}", patch.len());
        assert_eq!(raw(&mut new), [patch]);
        send(&b);
        assert!(raw(&mut old).is_empty() && raw(&mut new).is_empty(), "sent once");
        assert!(plots.resync(&hub, 8, &ky));
        assert_eq!(raw(&mut new), [whole(&b), b"part".to_vec()], "a patch that did not fit: the whole, then its parts");
        assert!(raw(&mut old).is_empty());
        send(&c);
        assert_eq!(raw(&mut new), [crate::wire::bytepatch::model(&ky, &whole(&b), &whole(&c)).unwrap()]);
        raw(&mut old);
        // an older plot whose turn comes late: what is newest goes
        plots.st.lock().unwrap().srcs.get_mut(&ky).unwrap().plot = Some(b.clone()); plots.send_to(&hub, &ky, &a, Some(8));
        assert_eq!(raw(&mut new), [crate::wire::bytepatch::model(&ky, &whole(&c), &whole(&b)).unwrap()]);
        // nothing alike: the whole
        let other = Arc::new(solid::plot(Some(plot::Solid { n: 1, b: [0; 6], d: vec![3; 100_000], faces: vec![], without: "", short: None })));
        send(&other);
        assert_eq!(raw(&mut new), [whole(&other)]);
        plots.takes_places(8, &json!({})); send(&b);
        assert_eq!(raw(&mut new), [whole(&b)], "each watch says it anew");
        assert!(plots.st.lock().unwrap().subs[&8][0].base.is_none(), "and nothing is kept for it");
        plots.takes_places(8, &json!({"patch": true})); plots.stop(8);
        assert!(plots.st.lock().unwrap().patches.is_empty(), "nothing kept of a client that left");
    }
    /// A STEP streaming its parts: each frame goes out as it is made; once its model is sent no frame of the stream follows it, and a
    /// view that comes later is sent the model alone. A newer stream of the source stops an older one.
    #[tokio::test] async fn a_steps_streamed_parts_never_come_after_its_model() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let home = crate::plat::tmp::dir("stepstream");
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home); let ky = "2|/p/mech/lid.step|".to_string();
        let mut out = hub.attach(7);
        { let mut st = plots.st.lock().unwrap();
          st.srcs.insert(ky.clone(), Src { kind: 2, root: "/p".into(), file: "/p/mech/lid.step".into(), stamp: None, busy: true, read_gen: 0, plot: None, made_of: None, again: false, parts: vec![], stop: None, focus: None, index: None, asked: false, rough: None });
          st.subs.insert(7, vec![Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0, late: false, base: None, rough: false }]); }
        let raw = |out: &mut crate::hub::Outbox| { let mut v = vec![]; while let Ok(o) = out.try_recv() { if let Out::Raw(b) = o { v.push(String::from_utf8_lossy(&b).into_owned()) } } v };
        let old = plots.step_stream(&ky);
        let stop = plots.step_stream(&ky);
        assert!(old.load(std::sync::atomic::Ordering::Relaxed), "a newer stream stops the older");
        plots.stream_frame(&hub, &ky, &old, b"stale".to_vec());
        plots.stream_frame(&hub, &ky, &stop, b"part 1".to_vec()); plots.stream_frame(&hub, &ky, &stop, b"part 2".to_vec());
        assert_eq!(raw(&mut out), ["part 1", "part 2"], "each frame out at once, in order; the stopped stream's never");
        plots.step_stream_end(&ky);
        plots.stream_frame(&hub, &ky, &stop, b"late part".to_vec());
        assert!(raw(&mut out).is_empty(), "nothing of the stream after its end (the model goes next)");
        assert!(plots.st.lock().unwrap().srcs[&ky].parts.is_empty(), "a later view is sent the model alone");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A hub with one STEP past ROUGH_FROM and a stand-in mesher (`tool`, a shell script's body, `$2` the GLB it writes), watched by `who`:
    /// each a client and what its watch says.
    #[cfg(unix)] async fn step_hub(tag: &str, tool: &str, who: &[(u64, Value)]) -> (Arc<Hub>, Arc<Plots>, String, Vec<crate::hub::Outbox>, [crate::plat::tmp::TempDir; 2]) {
        use crate::{hub::Cfg, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir(&format!("{tag}-home")), crate::plat::tmp::dir(&format!("{tag}-proj")));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        // (its own content each time: the models cache goes by it)
        let mut b = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/mesh/bracket.step")).unwrap();
        b.extend(format!("\n/* {tag} {} */", std::process::id()).bytes()); b.resize(solidread::ROUGH_FROM as usize + 1, b'\n');
        let file = proj.join("lid.step"); std::fs::write(&file, b).unwrap();
        let exe = home.join("mesher"); crate::plat::tmp::exe(&exe, format!("#!/bin/sh\n{tool}\n"));
        *plots.tools.lock().unwrap() = Some(vec![stepglb::Mesher::Step2glb(exe.to_string_lossy().into())]);
        let (root, path) = (proj.to_string_lossy().into_owned(), file.to_string_lossy().into_owned());
        let outs = who.iter().map(|(c, _)| hub.attach(*c)).collect();
        let mut ky = String::new();
        for (c, p) in who { plots.takes_places(*c, p); ky = plots.watch(&hub, *c, Some(2), &root, &path, "", ("", 0), false).remove(0); }
        (hub, plots, ky, outs, [home, proj])
    }
    /// What a client is sent of its model until `end` says so: "rough" and "model" for the whole models, "parts", a failure's words.
    #[cfg(unix)] async fn levels_seen(out: &mut crate::hub::Outbox, end: impl Fn(&str) -> bool) -> Vec<String> {
        use crate::hub::Out;
        let mut seen: Vec<String> = vec![]; let t = std::time::Instant::now();
        let has = |b: &[u8], k: &str| b.windows(k.len()).any(|w| w == k.as_bytes());
        while t.elapsed() < Duration::from_secs(30) {
            let word = match out.try_recv() {
                Ok(Out::Raw(b)) if has(&b, "fpart") || has(&b, "dpart") => "parts".to_string(),
                Ok(Out::Raw(b)) if has(&b, "dmesh") => if b.ends_with(b"\x65level\x00") { "rough".into() } else { "model".into() },
                Ok(Out::Value(v)) if v["none"].is_string() => if v["rough"] == true { "failed, rough stays".into() } else { "failed".into() },
                Ok(_) => continue,
                Err(_) => { tokio::time::sleep(Duration::from_millis(10)).await; continue }
            };
            let last = end(&word); seen.push(word); if last { break }
        }
        seen
    }
    /// A STEP's levels come in order, and only to a client that asked for them: the rough picture, then the model, and never the rough one
    /// again. One that joins while the model is made has the rough picture at once.
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_step_comes_roughly_first_and_then_as_meshed() {
        let held = crate::plat::tmp::dir("levels-glb"); let glb = held.join("m.glb"); std::fs::write(&glb, solidread::tests::two_bodies()).unwrap();
        let ask = json!({"places": true, "levels": 9000});
        let go = glb.with_extension("go");
        let tool = format!("until [ -e {0} ]; do sleep 0.05; done; cp {1} \"$2\"", crate::plat::fs::script_path(&go), crate::plat::fs::script_path(&glb));
        let (hub, plots, ky, mut outs, _dirs) = step_hub("levels", &tool, &[(7, ask.clone()), (8, json!({"places": true}))]).await;
        assert_eq!(levels_seen(&mut outs[0], |w| w == "rough").await, ["rough"]);
        let src = |plots: &Plots| { let st = plots.st.lock().unwrap(); let s = &st.srcs[&ky]; (s.plot.is_some(), s.rough.is_some(), s.root.clone(), s.file.clone()) };
        let (model, rough, root, file) = src(&plots);
        assert!(!model && rough, "nothing is measured on the rough one: the source has no model yet");
        assert!(selection::query(&plots, 7, &ky, true, &json!({"camera_pose": [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1], "min_x": -1, "max_x": 1, "min_y": -1, "max_y": 1})).await.map_or(true, |v| v["hit_bodies"].as_array().is_none_or(|a| a.is_empty())), "nor picked");
        let mut late = hub.attach(9); plots.takes_places(9, &ask); plots.watch(&hub, 9, Some(2), &root, &file, "", ("", 0), false);
        assert_eq!(levels_seen(&mut late, |w| w == "rough").await, ["rough"]);
        std::fs::write(&go, "").unwrap();
        for out in [&mut outs[0], &mut late] { assert_eq!(levels_seen(out, |w| w == "model").await, ["model"]) }
        assert_eq!(levels_seen(&mut outs[1], |w| w == "model").await, ["model"], "a client that never heard of levels");
        let p = { let st = plots.st.lock().unwrap(); assert!(st.srcs[&ky].rough.is_none()); st.srcs[&ky].plot.clone().unwrap() };
        assert!(!plots.send_rough(&hub, &ky, &p, None, None), "never after the model");
        let mut next = hub.attach(10); plots.takes_places(10, &ask); plots.watch(&hub, 10, Some(2), &root, &file, "", ("", 0), false);
        assert_eq!(levels_seen(&mut next, |w| w == "model").await, ["model"], "a model that is there opens as it is");
    }
    /// The finer level fails: the client that shows the rough picture is told that it stays, the other that there is none.
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_failed_model_leaves_the_rough_picture() {
        let (_hub, plots, ky, mut outs, _dirs) = step_hub("levelfail", "sleep 2; echo no; exit 3", &[(7, json!({"levels": 9000})), (8, json!({}))]).await;
        assert_eq!(levels_seen(&mut outs[0], |w| w.starts_with("failed")).await, ["rough", "failed, rough stays"]);
        assert_eq!(levels_seen(&mut outs[1], |w| w.starts_with("failed")).await, ["failed"]);
        assert!(plots.st.lock().unwrap().srcs[&ky].plot.is_none());
    }
    /// Zoomed in, the finer model takes the place of the one on show; one that cannot be made, or has more triangles than a model goes out
    /// with, leaves it there with no word, and the next place is asked for as ever.
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_finer_model_that_fails_leaves_the_one_on_show() {
        let held = crate::plat::tmp::dir("finer-glb"); let path = |n: &str| crate::plat::fs::script_path(&held.join(n));
        std::fs::write(held.join("m.glb"), solidread::tests::two_bodies()).unwrap(); std::fs::write(held.join("big.glb"), solidread::tests::past_most()).unwrap(); std::fs::write(held.join("finer.glb"), solidread::tests::three_bodies()).unwrap();
        // at rest the model; then, by the turn: fails, too big, a finer one
        let tool = format!("case \"$*\" in *--fine*) echo x >> {0}; case $(wc -l < {0}) in *1) exit 3;; *2) cp {1} \"$2\";; *) cp {3} \"$2\";; esac;; *) cp {2} \"$2\";; esac", path("turns"), path("big.glb"), path("m.glb"), path("finer.glb"));
        let (hub, plots, ky, mut outs, _dirs) = step_hub("finer", &tool, &[(7, json!({"places": true}))]).await;
        assert_eq!(levels_seen(&mut outs[0], |w| w == "model").await, ["model"]);
        let src = |plots: &Plots| { let st = plots.st.lock().unwrap(); let s = &st.srcs[&ky]; (s.busy, s.focus, s.plot.clone()) };
        soon("the model is settled", || !src(&plots).0).await;
        let shown = src(&plots).2.unwrap();
        for (turn, at) in [[0.0; 3], [100.0; 3]].into_iter().enumerate() {
            assert_eq!(plots.refine(&hub, 7, &ky, at, 1.0), Ok(true));
            soon("the finer one was tried", || { let (busy, focus, _) = src(&plots); !busy && focus.is_none() }).await;
            assert_eq!(std::fs::read_to_string(held.join("turns")).unwrap().lines().count(), turn + 1);
            assert!(Arc::ptr_eq(&shown, &src(&plots).2.unwrap()), "the one on show stays");
        }
        assert_eq!(plots.refine(&hub, 7, &ky, [200.0; 3], 1.0), Ok(true));
        assert_eq!(levels_seen(&mut outs[0], |w| w != "parts").await, ["model"], "nothing was said of the two before");
        soon("it is settled", || !src(&plots).0).await;
        assert_eq!(plots.refine(&hub, 7, &ky, [200.0; 3], 0.9), Ok(false), "near enough to the one refined");
        assert_eq!(plots.refine(&hub, 7, &ky, [200.0; 3], 0.1), Ok(true), "much closer");
    }
    #[cfg(unix)] async fn soon(what: &str, ok: impl Fn() -> bool) { let t = std::time::Instant::now(); while !ok() { assert!(t.elapsed() < Duration::from_secs(20), "{what}"); tokio::time::sleep(Duration::from_millis(20)).await } }
    /// The file is closed: its mesher is stopped soon after, and the next to open it has it meshed again.
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn closing_a_step_stops_its_meshing() {
        let pids = crate::plat::tmp::dir("levelstop-pid"); let pid = pids.join("pid");
        let (hub, plots, ky, mut outs, dirs) = step_hub("levelstop", &format!("echo $$ >> {}; exec sleep 60", crate::plat::fs::script_path(&pid)), &[(7, json!({"levels": 9000}))]).await;
        assert_eq!(levels_seen(&mut outs[0], |w| w == "rough").await, ["rough"]);
        let begun = || std::fs::read_to_string(&pid).map_or(0, |t| t.lines().count());
        soon("meshing began", || begun() == 1).await;
        let n: i32 = std::fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
        let t = std::time::Instant::now(); plots.stop(7);
        soon("the mesher ended", move || unsafe { libc::kill(n, 0) } != 0).await;
        assert!(t.elapsed() >= LEFT_ALONE && t.elapsed() < LEFT_ALONE + Duration::from_secs(10), "{:?}", t.elapsed());
        let file = dirs[1].join("lid.step").to_string_lossy().into_owned(); let mut out = hub.attach(8); plots.takes_places(8, &json!({"levels": 9000}));
        plots.watch(&hub, 8, Some(2), &dirs[1].to_string_lossy(), &file, "", ("", 0), false);
        assert_eq!(levels_seen(&mut out, |w| w == "rough").await, ["rough"]);
        soon("it is meshed again", || begun() == 2).await;
        plots.stop(8); let _ = ky;
        let n: i32 = std::fs::read_to_string(&pid).unwrap().lines().last().unwrap().parse().unwrap();
        soon("and that one ends too", move || unsafe { libc::kill(n, 0) } != 0).await;
    }

    #[tokio::test]
    async fn notify_changed_refreshes_immediately_and_keeps_warm_sources() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let home = crate::plat::tmp::dir("notify-home");
        let proj = crate::plat::tmp::dir("notify-proj");
        std::fs::create_dir_all(&proj).unwrap();
        let pcb = proj.join("board.kicad_pcb");
        let base = "(kicad_pcb (version 20240108) (generator \"pcbnew\") (layers (0 \"F.Cu\" signal) (37 \"F.SilkS\" user) (44 \"Edge.Cuts\" user)) (gr_rect (start 0 0) (end 20 20) (stroke (width 0.15) (type solid)) (fill none) (layer \"Edge.Cuts\")))";
        std::fs::write(&pcb, base).unwrap();

        let cfg = Cfg { home: home.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let mut out = hub.attach(3);
        let root = proj.to_string_lossy().into_owned();
        let pcb_s = pcb.to_string_lossy().into_owned();
        let ky = key(0, &root, &pcb_s);
        plots.watch(&hub, 3, Some(0), &root, &pcb_s, "", ("", 0), false);

        async fn recv_rev(out: &mut crate::hub::Outbox, ky: &str, after: &str) -> Option<String> {
            let dl = tokio::time::Instant::now() + Duration::from_secs(30);
            while tokio::time::Instant::now() < dl {
                if let Ok(Some(Out::Value(v))) = tokio::time::timeout(Duration::from_millis(50), out.recv()).await {
                    if v["t"] == "plotrevision" && v["key"] == ky {
                        let r = v["revision"].as_str().unwrap_or("").to_string();
                        if !r.is_empty() && r != after { return Some(r) }
                    }
                }
            }
            None
        }

        let rev0 = recv_rev(&mut out, &ky, "").await.expect("initial plotrevision");
        // The read holds `busy` until just after it publishes.
        let dl = tokio::time::Instant::now() + Duration::from_secs(30);
        while plots.st.lock().unwrap().srcs[&ky].busy {
            assert!(tokio::time::Instant::now() < dl, "the first read never finished");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let gen0 = plots.st.lock().unwrap().srcs[&ky].read_gen;
        let edited = base.replace("(end 20 20)", "(end 25 25)");
        std::fs::write(&pcb, &edited).unwrap();
        notify_changed(&hub, &pcb_s);
        // No await since the write and one test thread: the poll cannot have run, so only notify_changed can have
        // started this read. How long the read then takes is up to the machine, so it is not timed.
        {
            let st = plots.st.lock().unwrap();
            let s = &st.srcs[&ky];
            assert!(s.busy && s.read_gen == gen0.wrapping_add(1), "notify_changed starts the read itself, without the poll");
        }
        let rev1 = recv_rev(&mut out, &ky, &rev0).await.expect("refreshed plotrevision");
        assert_ne!(rev1, rev0);

        // Verify KEPT > 4 keeps at least 6 idle sources warm
        assert!(KEPT >= 16);
        plots.stop(3);
    }

    #[tokio::test]
    async fn plot_ids_follow_actual_sends_and_resync_is_per_subscription() {
        use crate::hub::Out;
        let (hub, plots, _home, _proj) = a_hub("plot-resync").await;
        let mut out = hub.attach(4);
        let _other = hub.attach(5);
        let sheet = key(1, "/p", "a.kicad_sch");
        let board = key(0, "/p", "");
        let c = plot::Chunk { sig: 1, layer: 0, color: 0, alpha: 255, mode: 1, width: 1, d: vec![], info: String::new() };
        let picture = |n| Arc::new(Plot { cs: vec![c.clone(); n], b: Default::default(), thick: 1, solid: None, edge: Default::default(), note: String::new(), warn: false });
        let sub = |k: &String| Sub { key: k.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: [plot::chunk_id(&c)].into(), with_chunk_hashes: true, parts_at: 0, late: false, base: None, rough: false };
        {
            let mut st = plots.st.lock().unwrap();
            for client in [4,5] { st.subs.insert(client, vec![sub(&sheet), sub(&board)]); }
            st.srcs.insert(sheet.clone(), Src { kind: 1, plot: Some(picture(1025)), ..Default::default() });
        }
        let id = |client, i: usize| plots.st.lock().unwrap().subs[&client][i].plot_id;
        plots.send_to(&hub, &sheet, &picture(1), None);
        let first = id(4,0);
        assert_ne!(first, id(5,0));
        plots.send_to(&hub, &sheet, &picture(1), None);
        assert_eq!(first, id(4,0), "quiet frame did not advance the base");
        plots.send_to(&hub, &board, &picture(1), None);
        let sibling = id(4,1);
        plots.send_to(&hub, &sheet, &picture(2), None);
        let other = id(5,0);
        let mut next = || loop { if let Out::Raw(b) = out.try_recv().unwrap() { break b } };
        for _ in 0..2 { assert!(crate::cbor::decode(&next()).unwrap()["cs"][0].is_string()); }
        let delta = crate::cbor::decode(&next()).unwrap();
        assert_eq!(delta["baseId"], format!("{first:016x}"));
        assert_eq!(delta["cs"], json!([0,0]));
        assert!(!plots.resync(&hub, 4, "1|/p|left.kicad_sch"));
        assert!(plots.resync(&hub, 4, &sheet));
        let full = next();
        assert_eq!(full, plot::frame_versioned(&sheet, &family(&sheet), "", &picture(1025), &plot::delta(&picture(1025).cs, &[]), true, id(4,0), 0));
        assert_eq!((id(5,0), id(4,1)), (other, sibling));
    }

    #[tokio::test]
    async fn stale_generation_cannot_publish_over_newer_revision() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let home = crate::plat::tmp::dir("stale-gen-home");
        let cfg = Cfg { home: home.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let mut out = hub.attach(4);
        let ky = key(0, "/p", "/p/board.kicad_pcb");
        let plot_v1 = Arc::new(Plot { cs: vec![plot::Chunk { sig: 111, layer: 0, color: 1, alpha: 255, mode: 1, width: 100, d: vec![1, 2, 3], info: String::new() }], b: plot::Rect::default(), thick: 1600, solid: None, edge: plot::Rect::default(), note: String::new(), warn: false });
        let plot_v2 = Arc::new(Plot { cs: vec![plot::Chunk { sig: 222, layer: 0, color: 2, alpha: 255, mode: 1, width: 200, d: vec![4, 5, 6], info: String::new() }], b: plot::Rect::default(), thick: 1600, solid: None, edge: plot::Rect::default(), note: String::new(), warn: false });
        {
            let mut st = plots.st.lock().unwrap();
            st.srcs.insert(ky.clone(), Src { kind: 0, root: "/p".into(), file: "/p/board.kicad_pcb".into(), stamp: Some(Stamp { rev: "rev-2".into(), ok: true }), busy: true, read_gen: 2, plot: Some(plot_v2.clone()), made_of: None, again: false, parts: vec![], stop: None, focus: None, index: None, asked: false, rough: None });
            st.subs.insert(4, vec![Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0, late: false, base: None, rough: false }]);
        }
        // Forced interleaving: gen=2 publishes first, then late gen=1 attempts to publish over it.
        assert!(plots.send_to_gen(&hub, &ky, &plot_v2, None, Some(2)), "current gen=2 must publish");
        assert!(plots.revision_gen(&hub, &ky, None, Some(2)), "current gen=2 revision must publish");
        assert!(!plots.send_to_gen(&hub, &ky, &plot_v1, None, Some(1)), "stale gen=1 plot must be dropped");
        assert!(!plots.revision_gen(&hub, &ky, None, Some(1)), "stale gen=1 revision must be dropped");

        let mut raw_count = 0usize;
        let mut revs = Vec::new();
        while let Ok(o) = out.try_recv() {
            match o {
                Out::Raw(_) => raw_count += 1,
                Out::Value(v) if v["t"] == "plotrevision" => revs.push(v["revision"].as_str().unwrap_or("").to_string()),
                _ => {}
            }
        }
        assert_eq!(raw_count, 1, "only gen=2 plot frame must reach client");
        assert_eq!(revs, vec!["rev-2".to_string()], "only gen=2 revision must reach client");
        plots.stop(4);
    }

    /// Saves while a client still reads the first model: it keeps its connection, never gets the ones between, and then the newest, its parts
    /// and its revision after it. A client that goes meanwhile is forgotten.
    #[tokio::test] async fn a_slow_reader_gets_the_newest_model_when_it_has_read_the_last_one() {
        use crate::hub::Out;
        let (hub, plots, _home, _proj) = a_hub("slow-model").await; hub.set_outbox_max(10_000);
        let ky = key(2, "/p", "");
        let model = |v: u8, n: usize| Arc::new(Plot { cs: vec![], b: plot::Rect::default(), thick: 1600, solid: Some(plot::Solid { n: 1, b: [0; 6], d: vec![v; n], faces: vec![], without: "", short: None }), edge: plot::Rect::default(), note: String::new(), warn: false });
        let watch = |c: u64| { let mut st = plots.st.lock().unwrap();
            st.subs.insert(c, vec![Sub { key: ky.clone(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0, late: false, base: None, rough: false }]); };
        plots.st.lock().unwrap().srcs.insert(ky.clone(), Src { kind: 2, root: "/p".into(), file: "/p/b.kicad_pcb".into(), stamp: Some(Stamp { rev: "r1".into(), ok: true }), busy: true, read_gen: 1, plot: None, made_of: None, again: false, parts: vec![], stop: None, focus: None, index: None, asked: false, rough: None });
        let show = |v: u8, n: usize| { let p = model(v, n);
            { let mut st = plots.st.lock().unwrap(); let s = st.srcs.get_mut(&ky).unwrap(); s.plot = Some(p.clone()); s.stamp = Some(Stamp { rev: format!("r{v}"), ok: true }); s.parts = vec![Arc::new(vec![100 + v; 5])]; for s in st.subs.values_mut().flatten() { s.parts_at = 0 } }
            plots.send_to_gen(&hub, &ky, &p, None, None); plots.revision(&hub, &ky, None); plots.sync_parts(&hub, &ky, None) };
        let (mut slow, mut quick, gone) = (hub.attach(1), hub.attach(2), hub.attach(3)); for c in 1..=3 { watch(c) }
        assert!(hub.push_raw(1, vec![9; 3000])); // the 2D picture, unread
        let read = |o: &mut crate::hub::Outbox, got: &mut Vec<String>| while let Ok(x) = o.try_recv() { got.push(match x {
            Out::Raw(b) if b.len() > 10_000 => format!("model {}", b[b.len() - 1]), Out::Raw(b) if b.len() == 5 => format!("parts of {}", b[0] - 100), Out::Raw(_) => "picture".into(),
            Out::Value(v) => v["revision"].as_str().unwrap_or("?").to_string(), Out::Close => "close".into() }) };
        let (mut got, mut all) = (vec![], vec![]);
        for v in 1..=4 { show(v, 20_000 + v as usize); read(&mut quick, &mut all); }
        assert_eq!(all, ["model 1", "r1", "parts of 1", "model 2", "r2", "parts of 2", "model 3", "r3", "parts of 3", "model 4", "r4", "parts of 4"], "who reads gets each");
        assert!(hub.is_attached(1), "a model that does not fit does not end the connection");
        assert!(hub.push(1, json!({"t":"x","revision":"small"})), "and small frames go on");
        drop(gone); hub.detach(3); plots.stop(3);
        for _ in 0..200 { read(&mut slow, &mut got); if got.last().is_some_and(|x| x == "r4") { break } tokio::time::sleep(Duration::from_millis(10)).await }
        assert_eq!(got, ["picture", "model 1", "r1", "parts of 1", "small", "model 4", "parts of 4", "r4"]);
        for _ in 0..200 { if plots.st.lock().unwrap().catching.is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await }
        assert!(plots.st.lock().unwrap().catching.is_empty(), "nobody is waited for any more");
    }

    /// 24,000 random sequences of saves of one or two 3D views, among messages that must arrive, to clients that read fast, slowly, in bursts or
    /// never. While the outbox of before would still have the client it gets the same frames in the same order; none is ended that that would have
    /// kept; messages arrive whole and in order; what lies unread is the budget and one frame at most; nobody is waited for once all is read, and
    /// a client that was late ends with the newest model, its parts and its revision after it.
    #[tokio::test] async fn random_saves_reach_every_reader_and_end_with_the_newest() {
        use crate::hub::{frame_bytes, queue_model::*, Out, Outbox};
        let (hub, plots, _home, _proj) = a_hub("random-views").await;
        const KEYS: [&str; 2] = ["2|/p|", "2|/q|"];
        struct C { id: u64, o: Outbox, how: Reads, old: Old, same: std::collections::VecDeque<usize>, sent: std::collections::VecDeque<u32>, seen: [(u8, usize, bool); 2] }
        // what a frame is: (its view, "m"odel / "p"art / "r"evision / "." a message, its number, its bytes)
        fn of(x: Out) -> (usize, char, u32, usize) { match x {
            Out::Raw(b) => { let e = &b[b.len() - 8..]; (e[0] as usize, e[1] as char, u32::from_le_bytes(e[4..].try_into().unwrap()), b.len()) }
            Out::Value(v) => (KEYS.iter().position(|k| v["key"] == **k).unwrap(), 'r', v["revision"].as_str().unwrap()[1..].parse().unwrap(), frame_bytes(&v)), Out::Close => panic!("close") } }
        let bytes = |key: usize, kind: char, no: u32, n: usize| { let mut b = vec![0u8; n.max(8)]; let l = b.len(); b[l - 8] = key as u8; b[l - 7] = kind as u8; b[l - 4..].copy_from_slice(&no.to_le_bytes()); b };
        let (mut id, mut kept, mut both, mut lates) = (1000u64, [0usize; 2], 0, 0);
        for seed in 0..24_000u64 {
            let mut r = Rng(seed ^ 0xb0a2d); let max = 1600 + r.below(3200); hub.set_outbox_max(max);
            let keys = 1 + r.below(2);
            { let mut st = plots.st.lock().unwrap(); st.srcs.clear(); st.subs.clear();
              for k in &KEYS[..keys] { st.srcs.insert(k.to_string(), Src { kind: 2, busy: true, ..Default::default() }); } }
            let mut cs: Vec<C> = (0..1 + r.below(3)).map(|_| { id += 1; C { id, o: hub.attach(id), how: Reads::any(&mut r), old: Old::default(), same: Default::default(), sent: Default::default(), seen: [(0, 0, false); 2] } }).collect();
            for c in &cs { plots.st.lock().unwrap().subs.insert(c.id, KEYS[..keys].iter().map(|k| Sub { key: k.to_string(), held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0, late: false, base: None, rough: false }).collect()); }
            let mut newest = [(0u32, 0usize); 2]; // a view's last save and its number of parts
            for step in 0..24 {
                if r.below(10) < 4 { // a message that must arrive
                    let (n, to) = (r.size(max, max / 2), r.below(cs.len())); let c = &mut cs[to]; let had = !c.old.over;
                    let took = hub.push_raw(c.id, bytes(0, '.', step, n)); c.old.must(n, max);
                    if took { c.sent.push_back(step) } if had && !c.old.over { assert!(took, "seed {seed}"); c.same.push_back(n) }
                    if had && c.old.over { if hub.is_attached(c.id) { kept[0] += 1 } else { both += 1 } }
                } else { // a save: the model, its revision, its parts, in the order `run` sends them
                    let (k, no) = (r.below(keys), step + 1); let parts: Vec<Arc<Vec<u8>>> = (0..r.below(4)).map(|_| Arc::new(bytes(k, 'p', no, r.size(max, max)))).collect(); newest[k] = (no, parts.len());
                    let p = Arc::new(Plot { cs: vec![], b: plot::Rect::default(), thick: 1600, solid: Some(plot::Solid { n: 1, b: [0; 6], d: bytes(k, 'm', no, r.size(max, 3 * max)), faces: vec![], without: "", short: None }), edge: plot::Rect::default(), note: String::new(), warn: false });
                    let rev = format!("r{no}");
                    { let mut st = plots.st.lock().unwrap(); let s = st.srcs.get_mut(KEYS[k]).unwrap(); s.plot = Some(p.clone()); s.stamp = Some(Stamp { rev: rev.clone(), ok: true }); s.parts = parts.clone(); for s in st.subs.values_mut().flatten().filter(|s| s.key == KEYS[k]) { s.parts_at = 0 } }
                    plots.send_to(&hub, KEYS[k], &p, None); plots.revision(&hub, KEYS[k], None); plots.sync_parts(&hub, KEYS[k], None);
                    let sizes: Vec<usize> = [plot::solid_frame(KEYS[k], p.solid.as_ref().unwrap()).len(), frame_bytes(&json!({"t":"plotrevision","key":KEYS[k],"revision":rev}))].into_iter().chain(parts.iter().map(|p| p.len())).collect();
                    for c in &mut cs { if c.old.over { continue } for &n in &sizes { if c.old.must(n, max) { c.same.push_back(n) } else { if hub.is_attached(c.id) { kept[1] += 1 } else { both += 1 } break } } }
                }
                for c in &mut cs {
                    assert!(hub.is_attached(c.id) || c.old.over, "seed {seed} step {step}: ended, and was not before");
                    let (n, mut lay, mut most) = (c.how.at(step as usize), 0, 0);
                    for _ in 0..n { let Ok(x) = c.o.try_recv() else { break }; let x = of(x); lay += x.3; most = most.max(x.3); take(c, x, seed) }
                    if n > 1 { assert!(lay <= max + most, "seed {seed}: {lay} bytes lay unread, the budget is {max}") }
                }
                for _ in 0..2 { tokio::task::yield_now().await } // who waits for room
            }
            fn take(c: &mut C, x: (usize, char, u32, usize), seed: u64) {
                if let Some(n) = c.same.pop_front() { assert_eq!(n, x.3, "seed {seed}: the frames of before, in their order"); if !c.old.over { c.old.held -= n } }
                match x.1 { '.' => assert_eq!(c.sent.pop_front(), Some(x.2), "seed {seed}: messages whole and in order"),
                    'm' => { assert!(x.2 as u8 >= c.seen[x.0].0, "seed {seed}: never an older one"); c.seen[x.0] = (x.2 as u8, 0, false) }
                    'p' => { assert_eq!(x.2 as u8, c.seen[x.0].0, "seed {seed}: parts of the model before them"); c.seen[x.0].1 += 1 }
                    _ => { assert_eq!(x.2 as u8, c.seen[x.0].0, "seed {seed}: the revision of the model before it"); c.seen[x.0].2 = true } }
            }
            for c in &mut cs {
                if c.how == Reads::Never && r.below(2) == 0 { hub.detach(c.id); plots.stop(c.id); for _ in 0..3 { tokio::task::yield_now().await } } // it goes without having read
                else {
                    if plots.st.lock().unwrap().catching.contains(&c.id) { lates += 1 }
                    let mut quiet = 0; while quiet < 4 { quiet += 1; while let Ok(x) = c.o.try_recv() { quiet = 0; take(c, of(x), seed) } tokio::task::yield_now().await }
                    assert!(c.sent.is_empty(), "seed {seed}: a message taken did not arrive");
                    if hub.is_attached(c.id) { for k in 0..keys { let (no, parts) = newest[k]; assert_eq!(c.seen[k], (no as u8, parts, no > 0), "seed {seed}: the newest model, all its parts, its revision") } hub.detach(c.id); plots.stop(c.id); }
                }
                assert!(!plots.st.lock().unwrap().catching.contains(&c.id), "seed {seed}: nobody is waited for");
            }
        }
        assert!(kept[0] > 500 && kept[1] > 1000 && both > 500 && lates > 1000, "all of it was tried");
        println!("QUEUE views: ended before and kept now: {} at a message, {} at a view's frame; ended by both {both}; late at the end {lates}", kept[0], kept[1]);
    }

    const BOARD: &str = "(kicad_pcb (version 20240108) (generator \"pcbnew\") (layers (0 \"F.Cu\" signal) (37 \"F.SilkS\" user) (44 \"Edge.Cuts\" user)) (net 0 \"\") (net 1 \"GND\") (gr_rect (start 0 0) (end 20 20) (stroke (width 0.15) (type solid)) (fill none) (layer \"Edge.Cuts\")) (segment (start 2 2) (end 9 9) (width 0.25) (layer \"F.Cu\") (net 1)))";
    async fn a_hub(name: &str) -> (Arc<Hub>, Arc<Plots>, crate::plat::tmp::TempDir, crate::plat::tmp::TempDir) {
        use crate::{hub::Cfg, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir(&format!("{name}-home")), crate::plat::tmp::dir(&format!("{name}-proj")));
        std::fs::create_dir_all(&proj).unwrap();
        let cfg = Cfg { home: home.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        (hub, plots, home, proj)
    }
    /// A save as KiCad makes it: a new file put in the old one's place. Waits until the source was read at that file's revision.
    async fn save_and_wait(hub: &Arc<Hub>, plots: &Arc<Plots>, ky: &str, file: &std::path::Path, text: &str) {
        let tmp = file.with_extension("tmp"); std::fs::write(&tmp, text).unwrap(); std::fs::rename(&tmp, file).unwrap();
        let f = file.to_string_lossy().into_owned(); let now = stamp(&f);
        notify_changed(hub, &f);
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(25)).await;
            if plots.st.lock().unwrap().srcs.get(ky).is_some_and(|s| !s.busy && s.stamp.as_ref() == Some(&now)) { return }
        }
        panic!("the save was not read");
    }
    /// Until `ky`'s info text is in its file.
    async fn written(plots: &Plots, ky: &str) {
        for _ in 0..400 { { let st = plots.st.lock().unwrap(); if st.srcs[ky].index.is_none() && !st.writing.contains(ky) { return } } tokio::time::sleep(Duration::from_millis(25)).await; }
        panic!("the info file was not written");
    }
    /// A click on the first piece of every chunk `client` holds, against what the board on disk says of the same picture.
    async fn clicks_are_right(plots: &Plots, client: u64, ky: &str, f: &str) {
        let plotgen::Read::Plot(want, text) = plotread::read(0, f) else { panic!() };
        let held: Vec<u32> = plots.st.lock().unwrap().subs[&client].iter().find(|s| s.key == ky).unwrap().held.iter().map(|c| c.sig).collect();
        assert_eq!(held, want.cs.iter().map(|c| c.sig).collect::<Vec<_>>(), "the picture sent is this save's");
        assert_eq!(plotgen::lines(&plot_now(plots, ky)), plotgen::lines(&want));
        let mut some = false;
        for (at, sig) in held.iter().enumerate() {
            let said = tokio::time::timeout(Duration::from_secs(5), plots.info(client, ky, at, 0)).await.expect("a click never waits for the disk");
            assert_eq!(said, plotgen::info_find(&text, *sig, 0).trim_end()); some |= !said.is_empty();
        }
        assert!(some);
    }
    /// The board with its one net named `net`.
    fn named(net: &str) -> String { BOARD.replace("GND", net) }
    /// A pipe where an info file is written: the write hangs until this is dropped (also by a test that fails, which would hang with it).
    #[cfg(unix)] struct Stuck(PathBuf);
    #[cfg(unix)] impl Drop for Stuck { fn drop(&mut self) { let p = self.0.clone(); std::thread::spawn(move || { let _ = std::fs::read(p); }); } }
    #[cfg(unix)] fn stuck(plots: &Plots, ky: &str) -> Stuck {
        let new = PathBuf::from(format!("{}.new", plots.infos(ky).to_string_lossy()));
        let c = std::ffi::CString::new(new.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0); Stuck(new)
    }
    /// The disk hangs while the info file is written: the picture is out all the same, a click and a net's light are answered from this
    /// save's text (never the older file's), also after a second save, for another board and in a hub started again; the newest text lands last.
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn a_picture_and_its_clicks_do_not_wait_for_the_info_file() {
        let (hub, plots, home, proj) = a_hub("info-late").await;
        let (pcb, pcb2) = (proj.join("b.kicad_pcb"), proj.join("c.kicad_pcb")); for p in [&pcb, &pcb2] { std::fs::write(p, named("OLD")).unwrap() }
        let s = |p: &PathBuf| p.to_string_lossy().into_owned(); let (root, f, f2) = (s(&proj.to_path_buf()), s(&pcb), s(&pcb2));
        let (ky, ky2) = (key(0, &root, &f), key(0, &root, &f2));
        let (_a, _b) = (hub.attach(1), hub.attach(2));
        plots.watch(&hub, 1, Some(0), &root, &f, "", ("", 0), false); plots.watch(&hub, 2, Some(0), &root, &f2, "", ("", 0), false);
        for (k, p) in [(&ky, &pcb), (&ky2, &pcb2)] { save_and_wait(&hub, &plots, k, p, &named("OLD")).await; written(&plots, k).await }
        let pipe = stuck(&plots, &ky);
        for net in ["ONE", "TWO"] { // two saves in a row
            save_and_wait(&hub, &plots, &ky, &pcb, &named(net)).await;
            assert!(std::fs::read_to_string(plots.infos(&ky)).unwrap().contains("OLD"), "the file is still the older save's");
            clicks_are_right(&plots, 1, &ky, &f).await;
            assert!(!plots.probe(1, &ky, "net", net).await.is_empty()); assert!(plots.probe(1, &ky, "net", "OLD").await.is_empty());
        }
        // another board meanwhile: its own text, and its file written
        save_and_wait(&hub, &plots, &ky2, &pcb2, &named("THREE")).await; written(&plots, &ky2).await;
        clicks_are_right(&plots, 2, &ky2, &f2).await; clicks_are_right(&plots, 1, &ky, &f).await;
        // the hub killed here and started again: the older file is there, and is not what a click gets
        { let again = Plots::new(&home); let _c = hub.attach(3);
          again.st.lock().unwrap().writing.insert(ky.clone()); // (its own write has not begun: the pipe has the first one's)
          again.watch(&hub, 3, Some(0), &root, &f, "", ("", 0), false);
          for _ in 0..200 { tokio::time::sleep(Duration::from_millis(25)).await; let st = again.st.lock().unwrap(); if !st.srcs[&ky].busy && st.srcs[&ky].plot.is_some() { break } }
          clicks_are_right(&again, 3, &ky, &f).await; again.stop(3);
          drop(pipe); written(&plots, &ky).await; }
        for _ in 0..400 { if !std::fs::read_to_string(plots.infos(&ky)).unwrap_or_default().contains("OLD") { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let last = std::fs::read_to_string(plots.infos(&ky)).unwrap(); assert!(last.contains("TWO") && !last.contains("ONE"), "the newest text lands last");
        clicks_are_right(&plots, 1, &ky, &f).await;
        plots.stop(1); plots.stop(2);
        let _ = std::fs::remove_dir_all(&home); let _ = std::fs::remove_dir_all(&proj);
    }
    /// The info file cannot be written (a full disk): the picture and its clicks are right, and the next save writes it.
    #[tokio::test(flavor = "multi_thread")] async fn an_info_file_that_cannot_be_written_costs_no_click() {
        let (hub, plots, home, proj) = a_hub("info-fails").await;
        let pcb = proj.join("b.kicad_pcb"); std::fs::write(&pcb, "").unwrap(); let (root, f) = (proj.to_string_lossy().into_owned(), pcb.to_string_lossy().into_owned());
        let ky = key(0, &root, &f); let _a = hub.attach(1);
        plots.watch(&hub, 1, Some(0), &root, &f, "", ("", 0), false);
        save_and_wait(&hub, &plots, &ky, &pcb, &named("OLD")).await; written(&plots, &ky).await;
        let new = PathBuf::from(format!("{}.new", plots.infos(&ky).to_string_lossy())); std::fs::create_dir(&new).unwrap();
        for net in ["ONE", "TWO", "TWO"] {
            save_and_wait(&hub, &plots, &ky, &pcb, &named(net)).await;
            for _ in 0..200 { if !plots.st.lock().unwrap().writing.contains(&ky) { break } tokio::time::sleep(Duration::from_millis(10)).await; }
            assert!(plots.st.lock().unwrap().srcs[&ky].index.is_some(), "kept in memory: it is nowhere else");
            clicks_are_right(&plots, 1, &ky, &f).await;
        }
        std::fs::remove_dir(&new).unwrap();
        save_and_wait(&hub, &plots, &ky, &pcb, &named("THREE")).await; written(&plots, &ky).await;
        assert!(std::fs::read_to_string(plots.infos(&ky)).unwrap().contains("THREE"));
        clicks_are_right(&plots, 1, &ky, &f).await;
        plots.stop(1);
        let _ = std::fs::remove_dir_all(&home); let _ = std::fs::remove_dir_all(&proj);
    }
    /// The background 3D of a board starts when its 2D picture is out, not beside it; a newer save drops the older one's; and saves that
    /// keep coming cannot put it off for more than WARM_LATEST.
    #[tokio::test(flavor = "multi_thread")] async fn a_boards_background_3d_starts_after_its_picture() {
        let (hub, plots, home, proj) = a_hub("warm-after").await;
        let pcb = proj.join("b.kicad_pcb"); let text = |n: &str| named(&format!("{n}{}", std::process::id())); std::fs::write(&pcb, text("W")).unwrap();
        let (root, f) = (proj.to_string_lossy().into_owned(), pcb.to_string_lossy().into_owned());
        let ky = key(0, &root, &f); let mut a = hub.attach(1);
        let meshed = |t: &str| pcb3d::stream::MESHED.lock().unwrap().iter().any(|b| b == t.as_bytes());
        let held = plots.readers.acquire_many(READERS as u32).await.unwrap(); // the 2D readers are busy: the picture is not made yet
        plots.watch(&hub, 1, Some(0), &root, &f, "", ("", 0), false);
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(!meshed(&text("W")), "no 3D while the picture is waited for"); assert_eq!(came(&mut a).0, 0);
        drop(held);
        for _ in 0..400 { if meshed(&text("W")) { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        assert!(meshed(&text("W")), "it runs after it"); assert_eq!(came(&mut a).0, 1);
        // the older save's, still at work, is told to stop when the newer save is read
        for _ in 0..400 { if plots.st.lock().unwrap().warming.is_empty() { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let old = Arc::new(std::sync::atomic::AtomicBool::new(false)); plots.st.lock().unwrap().warming.insert(f.clone(), old.clone());
        plots.st.lock().unwrap().seen_3d.insert(f.clone(), Some(std::time::Instant::now())); // its 3D view was on show a moment ago: after every save
        save_and_wait(&hub, &plots, &ky, &pcb, &text("X")).await;
        assert!(old.load(std::sync::atomic::Ordering::Relaxed));
        for _ in 0..400 { if meshed(&text("X")) { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        assert!(meshed(&text("X")));
        // a read always under way: put off, but not for ever
        let owed = |s: u64| { let mut st = plots.st.lock().unwrap(); st.srcs.get_mut(&ky).unwrap().busy = true; st.warm_owed.insert(f.clone(), (std::time::Instant::now() - Duration::from_secs(s), false)); };
        owed(0); plots.pay_warm(&hub, &f, false); assert!(plots.st.lock().unwrap().warm_owed.contains_key(&f));
        owed(WARM_LATEST.as_secs() + 1); plots.pay_warm(&hub, &f, false); assert!(!plots.st.lock().unwrap().warm_owed.contains_key(&f));
        plots.st.lock().unwrap().srcs.get_mut(&ky).unwrap().busy = false;
        plots.stop(1);
        let _ = std::fs::remove_dir_all(&home); let _ = std::fs::remove_dir_all(&proj);
    }
    /// A board whose 3D view nobody looked at lately: its own model is not made after every save but once, when the board has been still for a while, no agent
    /// holds it and a client still shows it. With its 3D view on show within SEEN_3D it is made after every save.
    #[tokio::test(flavor = "multi_thread")] async fn a_boards_3d_is_made_after_every_save_only_while_somebody_looks_at_it() {
        let (hub, plots, home, proj) = a_hub("late-3d").await;
        let pcb = proj.join("b.kicad_pcb"); let text = |n: &str| named(&format!("{n}{}", std::process::id())); std::fs::write(&pcb, text("OPEN")).unwrap();
        let (root, f) = (proj.to_string_lossy().into_owned(), pcb.to_string_lossy().into_owned()); let ky = key(0, &root, &f);
        let _a = hub.attach(1); let _b = hub.attach(2);
        let meshed = |t: &str| pcb3d::stream::MESHED.lock().unwrap().iter().filter(|b| *b == t.as_bytes()).count();
        async fn soon(f: impl Fn() -> bool) -> bool { for _ in 0..800 { if f() { return true } tokio::time::sleep(Duration::from_millis(25)).await; } false }
        let timer = || plots.st.lock().unwrap().later.contains_key(&f);
        plots.st.lock().unwrap().still = Duration::from_secs(3600);
        plots.watch(&hub, 1, Some(0), &root, &f, "", ("", 0), false);
        assert!(soon(|| meshed(&text("OPEN")) == 1).await, "made when the board opens"); assert!(!timer());
        // saves in a row: one timer, nothing made; an agent holding the board keeps it from being made; then once, of the last save
        let lock = format!("lock.{}", super::super::canonical::doc_lock(&f));
        let held = |v: &str| { let (hub, e) = (hub.clone(), json!({"$":"SettingSet","key":lock,"value":v,"at":1})); async move { hub.commit(&e).await.unwrap(); } };
        held(&json!({"holder":{"id":"x","kind":"turn","thread":"t","note":"","since":1,"lease":0},"waiters":[],"ready":true}).to_string()).await;
        for n in ["S1", "S2", "S3"] { save_and_wait(&hub, &plots, &ky, &pcb, &text(n)).await; assert!(soon(timer).await) }
        plots.st.lock().unwrap().still = Duration::from_millis(300);
        save_and_wait(&hub, &plots, &ky, &pcb, &text("S4")).await;
        tokio::time::sleep(Duration::from_millis(1200)).await; assert_eq!(meshed(&text("S4")), 0, "an agent is at work on it");
        held("").await;
        assert!(soon(|| meshed(&text("S4")) == 1).await, "still: made once"); assert!(soon(|| !timer()).await);
        assert_eq!(["S1", "S2", "S3"].map(|n| meshed(&text(n))), [0; 3], "not after every save");
        // another client looks at its 3D view (which makes the model itself), then leaves it: after every save, at once
        plots.st.lock().unwrap().still = Duration::from_secs(3600);
        plots.watch(&hub, 2, Some(3), &root, &f, "", ("", 0), false);
        assert_eq!(plots.st.lock().unwrap().seen_3d.get(&f), Some(&None), "on show");
        assert!(soon(|| plots.st.lock().unwrap().srcs.get(&key(3, &root, &f)).is_some_and(|s| !s.busy && s.plot.is_some())).await, "its picture came");
        plots.stop(2); assert!(matches!(plots.st.lock().unwrap().seen_3d.get(&f), Some(Some(_))), "left now");
        save_and_wait(&hub, &plots, &ky, &pcb, &text("L1")).await;
        assert!(soon(|| meshed(&text("L1")) == 1).await, "at once: {}", meshed(&text("L1"))); assert!(!timer());
        // longer ago than SEEN_3D: late again; and the timer goes with the last client that shows the board
        if let Some(long) = std::time::Instant::now().checked_sub(SEEN_3D + Duration::from_secs(1)) {
            plots.st.lock().unwrap().seen_3d.insert(f.clone(), Some(long));
            save_and_wait(&hub, &plots, &ky, &pcb, &text("L2")).await;
            assert!(soon(timer).await); assert_eq!(meshed(&text("L2")), 0);
            plots.stop(1); assert!(!timer(), "nobody shows it");
            // shown again, in a tile: it waits for its time there too
            plots.watch_set(&hub, 1, &root, &[(0, f.clone(), false)]).unwrap(); assert!(timer());
        }
        plots.stop(1); assert!(!timer());
        let _ = std::fs::remove_dir_all(&home); let _ = std::fs::remove_dir_all(&proj);
    }
    fn plot_now(plots: &Plots, ky: &str) -> Arc<Plot> { plots.st.lock().unwrap().srcs[ky].plot.clone().expect("a plot") }
    /// The frames that came, as (plots, "none"s, revisions).
    fn came(out: &mut crate::hub::Outbox) -> (usize, usize, Vec<String>) {
        use crate::hub::Out;
        let (mut p, mut n, mut r) = (0, 0, vec![]);
        while let Ok(o) = out.try_recv() { match o {
            Out::Raw(_) => p += 1,
            Out::Value(v) if v["t"] == "plotrevision" => r.push(v["revision"].as_str().unwrap_or("").to_string()),
            Out::Value(v) if v.get("none").is_some() => n += 1,
            _ => {}
        } }
        (p, n, r)
    }
    async fn comes(out: &mut crate::hub::Outbox, what: impl Fn(&(usize, usize, Vec<String>)) -> bool) -> bool { for _ in 0..400 { if what(&came(out)) { return true } tokio::time::sleep(Duration::from_millis(25)).await; } false }
    // Install a watch without starting the poll. Only the edit notification can ask the folder.
    async fn edit_on_missing_drive(directory: bool) {
        use crate::files::reach::tests::{asked, silence};
        let (hub, plots, _home, dir) = a_hub(if directory { "edit-dir" } else { "edit-file" }).await;
        let root = dir.to_string_lossy().into_owned();
        let file = dir.join("part.step").to_string_lossy().into_owned();
        let key = key(2, &root, &file);
        let before = stamp(&file);
        {
            let mut st = plots.st.lock().unwrap();
            st.srcs.insert(key.clone(), Src { kind: 2, root: root.clone(), file: file.clone(), stamp: Some(before), ..Default::default() });
            st.subs.insert(7, vec![Sub { key, held: vec![], mesh: None, fresh: true, plot_id: 0, kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0, late: false, base: None, rough: false }]);
        }
        let quiet = silence(&root);
        let folder = dir.to_path_buf();
        let editor = tokio::task::spawn_blocking(move || {
            if directory { notify_dir(&hub, &folder) } else { notify_changed(&hub, &file) }
        });
        let until = tokio::time::Instant::now() + Duration::from_secs(5);
        while !editor.is_finished() && asked(&root) == 0 && tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let free = plots.st.try_lock().is_ok();
        let checks = asked(&root);
        drop(quiet);
        editor.await.unwrap();
        assert!(free, "a drive that stopped answering held the shared viewer lock (checks = {checks})");
        assert_eq!(checks, usize::from(!directory), "only a direct file save needs an immediate check");
        tokio::time::timeout(Duration::from_secs(1), plots.wake.notified()).await.expect("wake the poll");
        if directory {
            plots.st.lock().unwrap().srcs.values_mut().next().unwrap().busy = true;
            plots.notify_under(&dir);
            assert!(plots.st.lock().unwrap().srcs.values().next().unwrap().again);
        }
    }

    #[tokio::test] async fn edit_notification_on_a_silent_folder() { edit_on_missing_drive(true).await }
    #[tokio::test] async fn edit_notification_on_a_silent_file() { edit_on_missing_drive(false).await }

    /// Two boards on show, then the drive of one goes: the other's saves are still drawn. The lost one keeps its picture, and its last save is drawn once it is back.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_board_whose_drive_went_stops_no_other_board() {
        let (hub, plots, _home, x) = a_hub("board-away").await; let y = crate::plat::tmp::dir("board-near");
        let (rx, ry) = (x.to_string_lossy().into_owned(), y.to_string_lossy().into_owned()); let (fx, fy) = (x.join("b.kicad_pcb"), y.join("b.kicad_pcb"));
        for f in [&fx, &fy] { std::fs::write(f, BOARD).unwrap() }
        let (mut a, mut b) = (hub.attach(1), hub.attach(2));
        plots.watch(&hub, 1, Some(0), &rx, &fx.to_string_lossy(), "", ("", 0), false); plots.watch(&hub, 2, Some(0), &ry, &fy.to_string_lossy(), "", ("", 0), false);
        assert!(comes(&mut a, |c| c.0 > 0).await && comes(&mut b, |c| c.0 > 0).await);
        let quiet = crate::files::reach::tests::silence(&rx); tokio::time::sleep(Duration::from_millis(POLL_MAX * 2)).await; // the poll is at it by now
        std::fs::write(&fx, named("LOST")).unwrap(); came(&mut a);
        for net in ["ONE", "TWO"] { std::fs::write(&fy, named(net)).unwrap(); assert!(comes(&mut b, |c| c.0 > 0).await, "{net}: the other board's save") }
        assert_eq!(came(&mut a), (0, 0, vec![]), "it shows what it showed");
        drop(quiet); assert!(comes(&mut a, |c| c.0 > 0).await, "its last save, now that it is back");
        plots.stop(1); plots.stop(2);
    }
    /// A watch in a folder that does not answer: its page has the words after a while and the board once the folder is back, one that shows something else by then has not.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_watch_in_a_silent_folder_says_so_and_brings_the_board_when_it_is_back() {
        let (hub, plots, _home, x) = a_hub("watch-away").await; let root = x.to_string_lossy().into_owned(); let pcb = x.join("b.kicad_pcb"); std::fs::write(&pcb, BOARD).unwrap();
        let f = pcb.to_string_lossy().into_owned(); let ky = key(0, &root, &f); hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"x","root":root,"at":1})).await.unwrap();
        let (mut a, mut b, mut c) = (hub.attach(1), hub.attach(2), hub.attach(3)); let rpc = KicadRpc(plots.clone());
        let ask = |client: u64, m: &'static str, p: Value| { let (hub, rpc) = (hub.clone(), KicadRpc(rpc.0.clone())); async move { rpc.call(&hub, &Caller { gen: "g".into(), client }, &json!(5), m, &p).await.remove(0) } };
        let quiet = crate::files::reach::tests::silence(&root); let t0 = std::time::Instant::now();
        let one = json!({"kind":"board","root":root,"path":f});
        let (r1, r2, r3) = tokio::join!(ask(1, "kicad.watch", one.clone()), ask(2, "kicad.watch", one), ask(3, "kicad.watch.set", json!({"root":root,"sources":[{"tile":"t1","kind":"board","path":f}]})));
        assert!(t0.elapsed() < crate::files::reach::tests::WAIT, "{:?}", t0.elapsed());
        assert_eq!((&r1["result"]["keys"], &r2["result"]["keys"], &r3["result"]["tiles"]["t1"]), (&json!([ky]), &json!([ky]), &json!([ky])));
        for o in [&mut a, &mut b, &mut c] { let mut said = vec![]; for _ in 0..800 { while let Ok(x) = o.try_recv() { if let crate::hub::Out::Value(v) = x { said.push(v) } } if !said.is_empty() { break } tokio::time::sleep(Duration::from_millis(25)).await }
            assert!(said.len() == 1 && said[0]["key"] == ky && said[0]["retryable"] == true && said[0]["none"].as_str().unwrap().contains("does not answer"), "{said:?}"); }
        assert_eq!(ask(2, "kicad.watch", json!({"kind":""})).await["ok"], true); // the second page was left
        drop(quiet); assert!(comes(&mut a, |c| c.0 > 0).await && comes(&mut c, |c| c.0 > 0).await, "the board, unasked");
        assert_eq!(came(&mut b).0, 0); plots.stop(1); plots.stop(3);
    }
    /// The editor's and the checks' requests have the words and do not run; those of another folder, and those that need none, go on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn the_editors_requests_ask_their_folder_first() {
        let (hub, _plots, _home, x) = a_hub("editor-away").await; let y = crate::plat::tmp::dir("editor-near"); let (rx, ry) = (x.to_string_lossy().into_owned(), y.to_string_lossy().into_owned());
        for (id, r) in [("p1", &rx), ("p2", &ry)] { hub.commit(&json!({"$":"ProjectCreated","id":id,"title":id,"root":r,"at":1})).await.unwrap(); }
        hub.commit(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"t","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})).await.unwrap();
        let quiet = crate::files::reach::tests::silence(&rx); let hub = &hub;
        let asks = |m: &'static str, p: Value| async move { super::super::silent(hub, m, &p).await };
        for (m, p) in [("editor.kicad.attach", json!({"project":format!("{rx}/b.kicad_pro")})), ("mgmt.bom.edit", json!({"project":rx})), ("kicad.open", json!({"thread":"t1","key":""})), ("kicad.redline", json!({"thread":"","key":format!("0|{rx}|")}))] {
            assert_eq!(asks(m, p).await, Some(crate::files::reach::Silent(rx.clone())), "{m}") }
        let n = crate::files::reach::tests::asked(&rx); assert_eq!(asks("editor.kicad.touched", json!({"project":rx})).await, Some(crate::files::reach::Silent(rx.clone())), "a check is waited for");
        assert_eq!(asks("editor.kicad.touched", json!({"project":ry})).await, None); assert_eq!((crate::files::reach::tests::asked(&rx), crate::files::reach::tests::asked(&ry)), (n, 0), "it started none");
        for far in [json!({"project":"L1~p1"}), json!({"thread":"L1~t1","project":rx}), json!({"project":rx,"on":"L1"}), json!({"project":rx,"remote":{"link":"L1","project":"p1"}})] { assert_eq!(asks("editor.kicad.attach", far.clone()).await, None, "{far}") }
        for (m, p) in [("editor.kicad.attach", json!({"project":format!("{ry}/b.kicad_pro")})), ("kicad.info", json!({"key":format!("0|{rx}|")})), ("files.list", json!({"thread":"t1"})), ("editor.kicad.attach", json!({"project":"/nobody/knows.kicad_pro"}))] {
            assert_eq!(asks(m, p).await, None, "{m}") }
        // a local folder whose path contains "~" (e.g. Windows 8.3 RUNNER~1 or my~board) is still guarded, not treated as a far id
        let tilde = crate::plat::tmp::dir("editor-my~board"); let rt = tilde.to_string_lossy().into_owned();
        hub.commit(&json!({"$":"ProjectCreated","id":"p3","title":"p3","root":rt,"at":3})).await.unwrap();
        let qt = crate::files::reach::tests::silence(&rt);
        assert_eq!(asks("editor.kicad.attach", json!({"project":format!("{rt}/b.kicad_pro")})).await, Some(crate::files::reach::Silent(rt.clone())), "tilde path");
        assert_eq!(asks("mgmt.bom.edit", json!({"project":rt})).await, Some(crate::files::reach::Silent(rt.clone())), "tilde bom");
        drop(qt);
        drop(quiet); while crate::files::reach::ask(&rx).await.is_err() { tokio::time::sleep(Duration::from_millis(5)).await } assert_eq!(asks("mgmt.watch", json!({"project":rx})).await, None);
        // what it costs a request whose folder is there: BP_REACH_ROUNDS=2000 with --nocapture says it
        let rounds: usize = std::env::var("BP_REACH_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(100); let one = json!({"project":format!("{ry}/b.kicad_pro")});
        for m in ["mgmt.watch", "editor.kicad.touched", "kicad.info"] { let mut t = vec![]; for _ in 0..rounds { let t0 = std::time::Instant::now(); assert_eq!(super::super::silent(hub, m, &one).await, None); t.push(t0.elapsed()) } t.sort(); eprintln!("SILENT {m}: median {:?}, 95 % {:?}", t[t.len() / 2], t[t.len() * 95 / 100]) }
    }
    /// Two projects' boards are open and the drive of one goes. The parts list looks who has a KiCad open every second, under a lock all projects share: it waited
    /// there for the lost drive, and each look at the other board then took a worker of the hub for good, /hello's too.
    #[test] fn an_open_board_whose_drive_went_leaves_the_other_board_and_the_hub() {
        use super::super::{bompanel, checkrun, embed, mgmt};
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let (hub, _plots, _home, x) = rt.block_on(a_hub("open-away")); let y = crate::plat::tmp::dir("open-near");
        let (rx, ry) = (x.to_string_lossy().into_owned(), y.to_string_lossy().into_owned());
        for (id, d) in [("p1", &x), ("p2", &y)] {
            std::fs::write(d.join("b.kicad_pcb"), BOARD).unwrap(); std::fs::write(d.join("b.kicad_pro"), "{}").unwrap();
            rt.block_on(hub.commit(&json!({"$":"ProjectCreated","id":id,"title":id,"root":d.to_string_lossy(),"at":1}))).unwrap();
        }
        rt.block_on(async { bompanel::start(&hub); mgmt::register(Arc::new(checkrun::ChecksPanel)); mgmt::register(Arc::new(crate::plan::panel::PlanPanel)); });
        // each asked on a worker, as a request is, and waited for here: a hub with no worker left cannot keep this test's time
        let on_hub = |f: Fut<'static, bool>| { let (tx, done) = std::sync::mpsc::channel(); rt.spawn(async move { let _ = tx.send(f.await); }); done.recv_timeout(Duration::from_secs(1)) };
        let look = |r: &str| { let (hub, p) = (hub.clone(), json!({"project": format!("{r}/b.kicad_pro")}));
            on_hub(Box::pin(async move { mgmt::MgmtRpc.call(&hub, &Caller { gen: "g".into(), client: 1 }, &json!(5), "mgmt.watch", &p).await[0]["ok"] == true })) };
        assert_eq!((look(&rx), look(&ry)), (Ok(true), Ok(true)));
        std::thread::sleep(Duration::from_millis(300)); // both are open
        let quiet = crate::files::reach::tests::silence(&rx); std::thread::sleep(Duration::from_millis(1500)); // the parts list has looked again by now
        for i in 1..=20 {
            assert_eq!(look(&ry), Ok(true), "look {i} at the other board");
            assert_eq!(on_hub(Box::pin(async { true })), Ok(true), "the hub itself after look {i}");
        }
        // asked on a thread of its own: this one lets the drive go, so it must not wait for it
        let (tx, named) = std::sync::mpsc::channel(); let lost = format!("{rx}/b.kicad_pro"); std::thread::spawn(move || { let _ = tx.send(embed::gui_route(&lost).is_none()); });
        assert_eq!(named.recv_timeout(Duration::from_millis(500)), Ok(true), "the lost one's name is what it was");
        drop(quiet); rt.block_on(async { while crate::files::reach::ask(&rx).await.is_err() { tokio::time::sleep(Duration::from_millis(5)).await } });
        assert_eq!(look(&rx), Ok(true), "and the lost one once it is back");
        rt.shutdown_timeout(Duration::from_secs(5));
    }
    /// A path's name: found through a link, today's wherever the disk answers, kept while its drive is away, and the path itself where none was ever found.
    #[cfg(unix)] #[test] fn a_files_name_is_kept_while_its_drive_is_away() {
        use super::super::canonical::{folder_of, name_of, same_file};
        let t = crate::plat::tmp::dir("name-away"); let (real, link) = (t.join("real"), t.join("link")); std::fs::create_dir(&real).unwrap(); std::os::unix::fs::symlink(&real, &link).unwrap();
        let (dir, p) = (link.to_string_lossy().into_owned(), link.join("b.kicad_pro").to_string_lossy().into_owned()); std::fs::write(&p, "{}").unwrap();
        assert_eq!(name_of(&p), same_file(&p)); assert_ne!(name_of(&p), p);
        assert_eq!((folder_of(&p), folder_of(&dir)), (&*dir, &*dir));
        // the link is pointed elsewhere: the first look after a pause has the new name
        let (was, moved) = (same_file(&p), t.join("moved")); std::fs::create_dir(&moved).unwrap(); std::fs::remove_file(&link).unwrap(); std::os::unix::fs::symlink(&moved, &link).unwrap(); std::fs::write(&p, "{}").unwrap();
        std::thread::sleep(Duration::from_millis(2100)); assert_ne!(same_file(&p), was); assert_eq!(name_of(&p), same_file(&p), "not the name of before");
        let quiet = crate::files::reach::tests::silence(&dir); std::thread::sleep(Duration::from_millis(2100)); // old enough to be asked anew
        let t0 = std::time::Instant::now(); for _ in 0..100 { assert_eq!(name_of(&p), same_file(&p)) } assert!(t0.elapsed() < Duration::from_millis(600), "waited for once: {:?}", t0.elapsed());
        let new = link.join("c.kicad_pro").to_string_lossy().into_owned(); let t0 = std::time::Instant::now(); assert_eq!(name_of(&new), new); assert_eq!(name_of(&new), new);
        assert!(t0.elapsed() < Duration::from_millis(600), "waited for once: {:?}", t0.elapsed());
        drop(quiet); for _ in 0..200 { if name_of(&new) == same_file(&new) { return } std::thread::sleep(Duration::from_millis(10)) } panic!("the name is found once the drive is back");
    }
    /// A save that changes nothing in the board makes no plot, and says its new revision; anything that could change the picture still does.
    #[tokio::test] async fn a_board_saved_unchanged_is_not_plotted_again_and_a_changed_one_is() {
        let (hub, plots, home, proj) = a_hub("same-save").await;
        let pcb = proj.join("b.kicad_pcb"); std::fs::write(&pcb, "").unwrap(); let (root, f) = (proj.to_string_lossy().into_owned(), pcb.to_string_lossy().into_owned());
        let ky = key(0, &root, &f);
        let (mut a, mut b) = (hub.attach(1), hub.attach(2));
        plots.watch(&hub, 1, Some(0), &root, &f, "", ("", 0), false);
        save_and_wait(&hub, &plots, &ky, &pcb, BOARD).await;
        let first = plot_now(&plots, &ky); came(&mut a);
        for _ in 0..3 {
            save_and_wait(&hub, &plots, &ky, &pcb, BOARD).await;
            assert!(Arc::ptr_eq(&first, &plot_now(&plots, &ky)), "the same content: plotted once, not again");
            assert_eq!(came(&mut a), (0, 0, vec![stamp(&f).rev]), "only the new revision is said");
        }
        // a view opened after such a save gets the whole plot
        plots.watch(&hub, 2, Some(0), &root, &f, "", ("", 0), false);
        let (p, n, r) = came(&mut b); assert_eq!((p, n, r), (1, 0, vec![stamp(&f).rev]));
        // a change, then the earlier content back: each reaches both views
        let moved = BOARD.replace("(end 9 9)", "(end 9 8)");
        for text in [moved.as_str(), BOARD] {
            save_and_wait(&hub, &plots, &ky, &pcb, text).await;
            let plotgen::Read::Plot(want, _) = plotread::read(0, &f) else { panic!() };
            assert_eq!(plotgen::lines(&plot_now(&plots, &ky)), plotgen::lines(&want));
            assert_eq!((came(&mut a).0, came(&mut b).0), (1, 1));
        }
        // cut short, then whole again: drawn again in full, its info file too
        save_and_wait(&hub, &plots, &ky, &pcb, &BOARD[..BOARD.len() / 2]).await;
        let info = plots.infos(&ky); std::fs::write(&info, "stale").unwrap();
        save_and_wait(&hub, &plots, &ky, &pcb, BOARD).await;
        written(&plots, &ky).await; assert_ne!(std::fs::read_to_string(&info).unwrap(), "stale");
        assert_eq!(plotgen::lines(&plot_now(&plots, &ky)), plotgen::lines(&first));
        // the info file gone: a save writes it again, the same content or not
        std::fs::remove_file(&info).unwrap();
        save_and_wait(&hub, &plots, &ky, &pcb, BOARD).await; written(&plots, &ky).await; assert!(info.is_file());
        // deleted: both views are told; the same content back: both are sent the drawing again
        came(&mut a); came(&mut b);
        std::fs::remove_file(&pcb).unwrap();
        for _ in 0..200 { tokio::time::sleep(Duration::from_millis(25)).await; if plots.st.lock().unwrap().srcs[&ky].stamp == Some(Stamp::default()) { break } }
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!((came(&mut a).1, came(&mut b).1), (1, 1));
        save_and_wait(&hub, &plots, &ky, &pcb, BOARD).await;
        assert_eq!((came(&mut a).0, came(&mut b).0), (1, 1));
        // Retry reads and plots, whatever the content
        let held = plot_now(&plots, &ky);
        plots.watch(&hub, 1, Some(0), &root, &f, "", ("", 0), true);
        for _ in 0..200 { tokio::time::sleep(Duration::from_millis(25)).await; let st = plots.st.lock().unwrap(); if !st.srcs[&ky].busy && st.srcs[&ky].plot.is_some() { break } }
        assert!(!Arc::ptr_eq(&held, &plot_now(&plots, &ky)));
        plots.stop(1); plots.stop(2);
        let _ = std::fs::remove_dir_all(&home); let _ = std::fs::remove_dir_all(&proj);
    }
    /// The net-colour view also draws the project file's colours: the same board saved again takes them up.
    #[tokio::test] async fn a_net_colour_view_follows_its_project_file_when_the_same_board_is_saved() {
        let (hub, plots, home, proj) = a_hub("same-net").await;
        let pcb = proj.join("b.kicad_pcb"); std::fs::write(&pcb, "").unwrap(); let (root, f) = (proj.to_string_lossy().into_owned(), pcb.to_string_lossy().into_owned());
        // (a net's own colour is drawn on its filled shapes)
        let board = format!("{} (zone (net 1) (net_name \"GND\") (layer \"F.Cu\") (filled_polygon (layer \"F.Cu\") (pts (xy 1 1) (xy 8 1) (xy 8 8)))))", BOARD.strip_suffix(')').unwrap());
        let ky = key(plotgen::NETCOLOR, &root, &f);
        let _a = hub.attach(1);
        plots.watch(&hub, 1, Some(plotgen::NETCOLOR), &root, &f, "", ("", 0), false);
        save_and_wait(&hub, &plots, &ky, &pcb, &board).await;
        let first = plotgen::lines(&plot_now(&plots, &ky));
        std::fs::write(proj.join("b.kicad_pro"), r#"{"net_settings":{"net_colors":{"GND":"rgb(1, 2, 3)"}}}"#).unwrap();
        save_and_wait(&hub, &plots, &ky, &pcb, &board).await;
        assert!(first != plotgen::lines(&plot_now(&plots, &ky)));
        plots.stop(1);
        let _ = std::fs::remove_dir_all(&home); let _ = std::fs::remove_dir_all(&proj);
    }
}
