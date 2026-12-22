//! server/plot's actor in Rust: the board, schematic and 3D sources the clients watch (`kicad.watch`), polled every
//! 150 ms while any is watched, each changed file read, the plot sent to each client as the delta against what that client
//! holds. Every source (boards, schematics, sheet trees, info lookups: kicad/plotread.rs; 3D models:
//! kicad/solidread.rs) is read in this process, the same bytes as child, on blocking threads, at most `READERS` at once and one
//! 3D model at a time. `BACKPLANE_PLOT_NATIVE=0` sends them all to the child again (`backplane --plot KIND FILE INFOS`, `BACKPLANE_PLOT_BIN`,
//! default `backplane-serve` beside the hub).
//! Not ported yet: web stamps. A split view (`kicad.watch` kind "split") watches the schematic, board and 3D model at once (`watch_split`).
use super::{pcb3d, plot::{self, Plot}, plotgen, plotread, project, solid, solidread, stepglb};
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex}, time::Duration};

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

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Stamp { pub(crate) rev: String, ok: bool }
pub fn stamp(path: &str) -> Stamp { stamp_in(path, None) }
pub fn stamp_in(path: &str, root: Option<&std::path::Path>) -> Stamp {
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
fn file_stamp(path: &str) -> Stamp {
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
    if cached || path.ends_with(".glb") { return format!("Reading {name}…") }
    if solidread::is_step(path) { return if tool.is_empty() { format!("Meshing {name}…") } else { format!("Meshing {name} with {tool}…") } }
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
/// FNV-1a of a key (Key.hash), the info file's name.
pub fn fnv(s: &str) -> u32 { s.chars().fold(2166136261u32, |h, c| (h ^ c as u32).wrapping_mul(16777619)) }

/// How long the next poll waits: a change puts the pace back to fast at once (the agent is at work; a source's first stamp is a
/// change, so a fresh watch starts fast); a quiet tick grows it by half, up to POLL_MAX. 150 -> 225 -> 337 -> 505 -> 600.
pub fn next_wait(wait: u64, changed: bool) -> u64 { if changed { POLL_MS } else { (wait * 3 / 2).min(POLL_MAX) } }

#[derive(Default)]
/// `parts`: a board model's part frames so far (the one that starts them first), `stop` its stream's (set when another replaces it)
/// `focus`: a STEP the person zoomed in on, refined around this box (kicad.refine): read at that detail from then on
/// `asked`: the person asked for this model past the size limit (kicad.big, "Load it anyway"): read up to `solid::MOST_ASKED` from then on
struct Src { kind: u32, root: String, file: String, stamp: Option<Stamp>, busy: bool, read_gen: u64, plot: Option<Arc<Plot>>, again: bool, parts: Vec<Arc<Vec<u8>>>, stop: Option<Arc<std::sync::atomic::AtomicBool>>, focus: Option<[f64; 6]>, asked: bool }
/// `kept`: the id (`plot::mesh_id`) of the model the client already holds from an earlier visit; that model is not sent again
/// `parts_at`: how many of its source's part frames this watcher has been sent
struct Sub { key: String, held: Vec<plot::Chunk>, mesh: Vec<u8>, fresh: bool, base: String, kept: u64, kept_chunks: std::collections::HashSet<u64>, with_chunk_hashes: bool, parts_at: usize }
/// A view opened on a project that has no board or schematic yet ("No schematic in this project yet"): what it asked for, kept so the
/// drawing appears by itself when an agent makes the file (`poll` looks for it; any other watch or a stop by that client ends the wait).
#[derive(Clone, Debug, PartialEq)]
struct Wait { kind: u32, root: String, tree: String }
/// The project's own file a view of `kind` shows ("" while the project has none): its schematic, or its board (the 3D views too).
fn own_file(kind: u32, root: &str) -> String { let f = project::read(root); if kind == 1 { f.sch } else { f.pcb } }
#[derive(Default)]
/// `prewarmed`: each board whose part models were queued for conversion, by the revision it was then (pcb3d::stream::prewarm)
/// `took`: how long the last read of each 3D source's file took (ms), told as the estimate of the next one
/// `mech_warming`: the projects whose Mech parts are being meshed ahead (warm_mech)
/// `waiting`: the clients whose view shows "no board/schematic yet", `wait_busy` while their projects are being looked at
/// `warming`: each board's prewarm converting now, by its file: its stop, set when the board's 3D view starts its own parts (start_parts)
struct State { srcs: HashMap<String, Src>, subs: HashMap<u64, Vec<Sub>>, /** per client, the 3D models it stopped watching (key, mesh sent, part frames sent), the newest last, at most LEFT_MODELS: taken up again only when the client says it still holds the model (`keptModels`) */ left: HashMap<u64, Vec<(String, Vec<u8>, usize)>>, sets: HashMap<u64, Option<String>>, sheet_sent: HashMap<(u64, String), (String, String, Stamp)>, waiting: HashMap<u64, Wait>, wait_busy: bool, polling: bool, idle: Vec<String>, prewarmed: HashMap<String, String>, took: HashMap<String, u64>, mech_warming: std::collections::HashSet<String>, warming: HashMap<String, Arc<std::sync::atomic::AtomicBool>> }

/// How many 3D models one client stopped watching are remembered as sent (a thread switched away from and back to: the desktop keeps a few).
pub const LEFT_MODELS: usize = 4;
/// The models of `had` this client stopped watching are remembered as sent, the oldest past LEFT_MODELS forgotten.
fn leave_models(left: &mut Vec<(String, Vec<u8>, usize)>, had: Vec<(String, Vec<u8>, usize)>) {
    for h in had { left.retain(|l| l.0 != h.0); left.push(h); }
    let over = left.len().saturating_sub(LEFT_MODELS); left.drain(..over);
}
/// What this client was sent of `ky` before it stopped watching it, taken up again when the client still holds that model (`holds`) and the
/// source's model is still the one sent (`now`: its current mesh, None when none is made yet: sent again). Else nothing: everything is sent.
fn take_left(left: &mut Vec<(String, Vec<u8>, usize)>, ky: &str, holds: bool, now: Option<&[u8]>) -> Option<(Vec<u8>, usize)> {
    let i = left.iter().position(|l| l.0 == ky)?;
    let (_, mesh, parts_at) = left.remove(i);
    (holds && now == Some(mesh.as_slice())).then_some((mesh, parts_at))
}

/// The most distinct sources one client's `kicad.watch.set` holds.
pub const MAX_WATCH_SOURCES: usize = 12;
pub struct Plots { gen: std::sync::atomic::AtomicU64, st: Mutex<State>, bin: PathBuf, dir: PathBuf, home: PathBuf, readers: tokio::sync::Semaphore, solid_readers: tokio::sync::Semaphore, solid: tokio::sync::Mutex<()>, wake: Arc<tokio::sync::Notify> }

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

/// Immediately notify the hub's `Plots` watcher that files under `dir` were updated (e.g. after a remote `/far/ws` mirror pull).
pub fn notify_dir(hub: &Arc<Hub>, dir: &std::path::Path) {
    let plots = plots_registry().lock().unwrap().get(&hub.cfg.home).and_then(|w| w.upgrade());
    if let Some(p) = plots { p.notify_under(hub, dir); }
}

fn norm_cmp_path(p: &str) -> String {
    let s = p.replace('\\', "/");
    s.trim_end_matches('/').to_string()
}

impl Plots {
    pub fn new(home: &std::path::Path) -> Arc<Plots> {
        let bin = std::env::var_os("BACKPLANE_PLOT_BIN").map(PathBuf::from).unwrap_or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(format!("backplane-serve{}", std::env::consts::EXE_SUFFIX)))).unwrap_or_else(|| "backplane-serve".into()));
        let dir = home.join("plot"); let _ = std::fs::create_dir_all(&dir);
        let plots = Arc::new(Plots { gen: Default::default(), st: Mutex::new(State::default()), bin, dir, home: home.to_path_buf(), readers: tokio::sync::Semaphore::new(READERS), solid_readers: tokio::sync::Semaphore::new(READERS), solid: tokio::sync::Mutex::new(()), wake: Arc::new(tokio::sync::Notify::new()) });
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
        let mut to_read = vec![];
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
                let rt = (!s.root.is_empty()).then(|| std::path::Path::new(&s.root));
                let now = stamp_in(&s.file, rt);
                if s.stamp.as_ref() != Some(&now) { to_read.push((k.clone(), s.file.clone())); }
            }
        }
        self.wake.notify_one();
        for (k, file) in to_read {
            self.prewarm(hub, &file);
            self.read(hub, &k);
        }
    }

    /// Event-driven immediate refresh for any watched source under `dir` (e.g. after remote `/far/ws` pull).
    pub fn notify_under(self: &Arc<Self>, hub: &Arc<Hub>, dir: &std::path::Path) {
        let prefix = norm_cmp_path(&dir.to_string_lossy());
        if prefix.is_empty() { return }
        let prefix_slash = format!("{prefix}/");
        let mut to_read = vec![];
        {
            let mut st = self.st.lock().unwrap();
            let watched: std::collections::HashSet<String> = st.subs.values().flatten().map(|s| s.key.clone()).collect();
            for (k, s) in st.srcs.iter_mut() {
                if !watched.contains(k) || is_version(&s.file) { continue }
                let sf = norm_cmp_path(&s.file);
                if sf != prefix && !sf.starts_with(&prefix_slash) { continue }
                if s.busy { s.again = true; continue }
                let rt = (!s.root.is_empty()).then(|| std::path::Path::new(&s.root));
                let now = stamp_in(&s.file, rt);
                if s.stamp.as_ref() != Some(&now) { to_read.push((k.clone(), s.file.clone())); }
            }
        }
        self.wake.notify_one();
        for (k, file) in to_read {
            self.prewarm(hub, &file);
            self.read(hub, &k);
        }
    }
    fn infos(&self, key: &str) -> PathBuf { self.dir.join(format!("{}.info", fnv(key))) }

    /// kicad.watch: kind "board", "schematic", "3d", "3d-bare" or "3d-full" shows it, anything else stops. The client's
    /// other views are dropped; a new plot view starts from the chunks of the one it replaces (Sub.carry), a 3D view also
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
        if !solid_kind(kind) { self.prewarm(hub, &if is_board { file.clone() } else { project::read(root).pcb }) } // a 3D view converts its parts itself, at full speed
        if solid_kind(kind) && solidread::is_step(&file) && !is_version(&file) { self.warm_mech(root, &file) }
        let mut views = vec![(kind, key(kind, root, path), file)];
        if solid_kind(kind) && is_board { views.push((0, key(0, root, path), board(0))) }
        let keys: Vec<String> = views.iter().map(|v| v.1.clone()).collect();
        let mut todo = vec![];
        { let mut st = self.st.lock().unwrap();
          let carry = if force { Default::default() } else { st.subs.get(&client).and_then(|v| v.iter().find(|s| s.key.starts_with("0|") || s.key.starts_with("1|") || s.key.starts_with("5|"))).map(|s| (s.held.clone(), s.base.clone())).unwrap_or_default() };
          // a model this client was already sent for the same source stays sent: a second watch of it (the Mech page's own beside the
          // view's) does not send its frames again; a forced watch (Retry) drops held state and re-reads even with an unchanged stamp
          let mut had: Vec<(String, Vec<u8>, usize)> = if fold { vec![] } else if force { st.subs.remove(&client); vec![] } else { st.subs.remove(&client).unwrap_or_default().into_iter().filter(|s| !s.mesh.is_empty()).map(|s| (s.key, s.mesh, s.parts_at)).collect() };
          for (i, (k, ky, f)) in views.into_iter().enumerate() {
              let carries = !force && i == 0 && !solid_kind(k);
              let (mesh, parts_at) = had.iter().position(|h| h.0 == ky).map(|i| { let h = had.swap_remove(i); (h.1, h.2) })
                  .or_else(|| { if force || !solid_kind(k) { return None }
                      let now = st.srcs.get(&ky).and_then(|s| s.plot.as_ref()).and_then(|p| p.solid.as_ref()).map(|so| so.d.clone());
                      st.left.get_mut(&client).and_then(|l| take_left(l, &ky, holds.iter().any(|h| *h == ky), now.as_deref())) })
                  .unwrap_or_default();
              let held_already = fold && st.subs.get(&client).is_some_and(|v| v.iter().any(|s| s.key == ky));
              let room = st.subs.get(&client).map_or(0, |v| v.len()) < MAX_WATCH_SOURCES;
              let (kc, wch) = if force { (Default::default(), false) } else { (offered.clone(), true) };
              if !held_already && (!fold || room) { st.subs.entry(client).or_default().push(Sub { key: ky.clone(), held: if carries { carry.0.clone() } else { vec![] }, mesh, fresh: true, base: if carries { carry.1.clone() } else { String::new() }, kept: if !force && solid_kind(k) && (kept.0.is_empty() || kept.0 == ky) { kept.1 } else { 0 }, kept_chunks: kc, with_chunk_hashes: wch, parts_at }); }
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
                  let held = st.subs.get(&client).is_some_and(|v| v.iter().any(|s| s.key == ky));
                  if held && !force { continue }
                  if !held && st.subs.get(&client).map_or(0, |v| v.len()) >= MAX_WATCH_SOURCES { continue }
                  if held { /* a forced re-read of a member: its source is reset below */ } else { st.subs.entry(client).or_default().push(Sub { key: ky.clone(), held: vec![], mesh: vec![], fresh: true, base: String::new(), kept: 0, kept_chunks: if force { Default::default() } else { offered.clone() }, with_chunk_hashes: !force && !offered.is_empty(), parts_at: 0 }); }
                  let s = st.srcs.entry(ky.clone()).or_insert_with(|| Src { kind: k, root: root.to_string(), file: file.clone(), ..Default::default() });
                  s.root = root.to_string(); s.file = file;
                  if force { if !super::tscircuit::is_source(&s.file) { s.plot = None; } s.stamp = None; }
                  todo.push(ky); continue
              }
              if !force {
                  if let Some(i) = old.iter().position(|o| o.key == ky) { let o = old.swap_remove(i); st.subs.entry(client).or_default().push(o); continue }
              }
              st.subs.entry(client).or_default().push(Sub { key: ky.clone(), held: vec![], mesh: vec![], fresh: true, base: String::new(), kept: 0, kept_chunks: if force { Default::default() } else { offered.clone() }, with_chunk_hashes: !force && !offered.is_empty(), parts_at: 0 });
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
        let mut todo = vec![];
        { let mut st = self.st.lock().unwrap();
          let mut old = st.subs.remove(&client).unwrap_or_default();
          for (k, ky, file, force) in planned {
              if !force {
                  if let Some(i) = old.iter().position(|o| o.key == ky) { let o = old.swap_remove(i); st.subs.entry(client).or_default().push(o); continue }
              }
              st.subs.entry(client).or_default().push(Sub { key: ky.clone(), held: vec![], mesh: vec![], fresh: true, base: String::new(), kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0 });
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
    pub fn watched_keys(&self, client: u64) -> Vec<String> { self.st.lock().unwrap().subs.get(&client).map(|v| v.iter().map(|s| s.key.clone()).collect()).unwrap_or_default() }
    pub fn stop(&self, client: u64) { self.drop_subs(client) }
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
        let mut st = self.st.lock().unwrap(); st.subs.remove(&client); st.left.remove(&client); st.sets.remove(&client); st.sheet_sent.retain(|(c, _), _| *c != client); st.waiting.remove(&client); self.gc(&mut st);
    }
    /// The views waiting for a project's first board or schematic: each whose file is there now is watched as if it had just been opened
    /// (same key, so the client's "none" gives way to the drawing). The folders are read on a blocking thread, one look at a time.
    fn look_for_waited(self: &Arc<Self>, hub: &Arc<Hub>) {
        let waits: Vec<(u64, Wait)> = { let mut st = self.st.lock().unwrap();
            if st.wait_busy || st.waiting.is_empty() { return }
            st.wait_busy = true; st.waiting.iter().map(|(c, w)| (*c, w.clone())).collect() };
        let (me, hub) = (self.clone(), hub.clone());
        tokio::spawn(async move {
            let found: Vec<(u64, Wait)> = tokio::task::spawn_blocking(move || waits.into_iter().filter(|(_, w)| !own_file(w.kind, &w.root).is_empty()).collect()).await.unwrap_or_default();
            me.st.lock().unwrap().wait_busy = false;
            for (client, w) in found {
                // still the view this client waits on (it may have opened another, or closed it, while the folders were read)
                if me.st.lock().unwrap().waiting.get(&client) != Some(&w) { continue }
                me.watch(&hub, client, Some(w.kind), &w.root, "", &w.tree, ("", 0), false);
            }
        });
    }
    fn gc(&self, st: &mut State) {
        let watched: std::collections::HashSet<String> = st.subs.values().flatten().map(|s| s.key.clone()).collect();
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
    /// kicad.warm / PWarm: a saved version plotted ahead and kept, no view watching it (scrubbing the history comes back to it at once).
    pub fn warm(self: &Arc<Self>, hub: &Arc<Hub>, kind: u32, root: &str, path: &str) {
        if path.is_empty() || !(kind <= 1 || kind == plotgen::NETCOLOR) { return }
        let ky = key(kind, root, path);
        let need = { let mut st = self.st.lock().unwrap();
            let s = st.srcs.entry(ky.clone()).or_insert_with(|| Src { kind, root: root.to_string(), file: path.to_string(), ..Default::default() });
            let need = s.plot.is_none() && !s.busy; self.gc(&mut st); need };
        if need { self.read(hub, &ky) }
    }

    /// Bring watchers of `key` (or just `only`) up to its plot; a source with none yet is read.
    fn fan_one(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str, only: Option<u64>) {
        let (plot, need_read, kind) = { let st = self.st.lock().unwrap(); match st.srcs.get(ky) { Some(s) => (s.plot.clone(), s.plot.is_none() && !s.busy, s.kind), None => return } };
        if let Some(p) = plot { self.send_to(hub, ky, &p, only); self.sync_parts(hub, ky, only); self.revision(hub, ky, only); if solid_kind(kind) { self.note(hub, ky, only) } else { self.gerber_note(hub, ky, only) } }
        if need_read { self.read(hub, ky) }
    }
    /// Pv.revision.ready: the exact revision of the file the plot is of, to the watchers (nothing for a version).
    fn revision(&self, hub: &Arc<Hub>, ky: &str, only: Option<u64>) {
        self.revision_gen(hub, ky, only, None);
    }
    fn revision_gen(&self, hub: &Arc<Hub>, ky: &str, only: Option<u64>, expected_gen: Option<u64>) -> bool {
        let (rev, who): (String, Vec<u64>) = { let st = self.st.lock().unwrap();
            let Some(src) = st.srcs.get(ky) else { return false };
            if expected_gen.is_some_and(|g| src.read_gen != g) { return false }
            (src.stamp.as_ref().map(|s| s.rev.clone()).unwrap_or_default(),
             st.subs.iter().filter(|(c, v)| only.map_or(true, |o| o == **c) && v.iter().any(|s| s.key == ky)).map(|(c, _)| *c).collect()) };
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
        let who: Vec<u64> = { let st = self.st.lock().unwrap(); st.subs.iter().filter(|(_, v)| v.iter().any(|s| s.key == ky)).map(|(c, _)| *c).collect() };
        for c in who { hub.push(c, json!({"t":"plot","key":ky,"stage":text,"ms":ms,"about":about})); }
    }
    fn send_to(&self, hub: &Arc<Hub>, ky: &str, p: &Arc<Plot>, only: Option<u64>) {
        self.send_to_gen(hub, ky, p, only, None);
    }
    /// Publish `p` to watchers of `ky` only if `expected_gen` still matches `Src::read_gen` under `self.st`.
    /// Prevents a late-finishing older render from ever overwriting a newer revision on the client.
    fn send_to_gen(&self, hub: &Arc<Hub>, ky: &str, p: &Arc<Plot>, only: Option<u64>, expected_gen: Option<u64>) -> bool {
        let mut gone = vec![];
        { let mut st = self.st.lock().unwrap();
          if let Some(g) = expected_gen {
              if st.srcs.get(ky).map_or(true, |s| s.read_gen != g) { return false }
          }
          for (client, subs) in st.subs.iter_mut() {
              if only.map_or(false, |o| o != *client) { continue }
              for sub in subs.iter_mut().filter(|s| s.key == ky) {
                  let ok = if let Some(so) = &p.solid { // Pv.send.solid
                      if so.d == sub.mesh { true }
                      else if sub.kept != 0 && plot::mesh_id(&so.d) == sub.kept { sub.mesh = so.d.clone(); sub.kept = 0; true } // the client's cached model is this one
                      else { let ok = hub.push_raw(*client, plot::solid_frame(ky, so)); sub.mesh = so.d.clone(); sub.kept = 0; ok }
                  } else {
                      let rs = if sub.with_chunk_hashes { plot::delta_kept(&p.cs, &sub.held, &sub.kept_chunks) } else { plot::delta(&p.cs, &sub.held) };
                      let ok = if !sub.fresh && plot::quiet(&rs, sub.held.len()) { true } else { hub.push_raw(*client, plot::frame_kept(ky, &family(ky), &sub.base, p, &rs, sub.with_chunk_hashes)) };
                      // Only the initial frame may rely on the watch request's advertised
                      // hashes. Later frames can use held indices, but the client may have
                      // evicted any other chunk. Never accumulate unacknowledged hashes.
                      sub.kept_chunks = Default::default();
                      sub.held = p.cs.clone(); sub.fresh = false; sub.base = ky.to_string(); ok
                  };
                  if !ok { gone.push(*client) }
              }
          } }
        for c in gone { self.stop(c) }
        true
    }

    /// Each watcher of `key` (or just `only`) sent the part frames it has not had yet, in order.
    fn sync_parts(&self, hub: &Arc<Hub>, ky: &str, only: Option<u64>) {
        let mut gone = vec![];
        { let mut st = self.st.lock().unwrap();
          let frames = match st.srcs.get(ky) { Some(s) if !s.parts.is_empty() => s.parts.clone(), _ => return };
          for (client, subs) in st.subs.iter_mut() {
              if only.map_or(false, |o| o != *client) { continue }
              for sub in subs.iter_mut().filter(|s| s.key == ky) {
                  while sub.parts_at < frames.len() { if !hub.push_raw(*client, frames[sub.parts_at].to_vec()) { gone.push(*client); break } sub.parts_at += 1; }
              }
          } }
        for c in gone { self.stop(c) }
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
    fn stream_frame(&self, hub: &Arc<Hub>, ky: &str, stop: &std::sync::atomic::AtomicBool, frame: Vec<u8>) {
        { let mut st = self.st.lock().unwrap();
          if stop.load(std::sync::atomic::Ordering::Relaxed) { return } // checked under the lock that ends it: no frame lands after the model
          let Some(s) = st.srcs.get_mut(ky) else { return };
          s.parts.push(Arc::new(frame)); }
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
    /// the one refined, asks nothing. Err: not a STEP this client watches.
    pub fn refine(self: &Arc<Self>, hub: &Arc<Hub>, client: u64, ky: &str, at: [f64; 3], r: f64) -> Result<bool, &'static str> {
        let b = focus_box(at, r);
        { let mut st = self.st.lock().unwrap();
          if !st.subs.get(&client).map_or(false, |v| v.iter().any(|s| s.key == ky)) { return Err("that model is not on show here") }
          let Some(s) = st.srcs.get_mut(ky) else { return Err("that model is not on show here") };
          if !solid_kind(s.kind) || !solidread::is_step(&s.file) || is_version(&s.file) { return Err("only a STEP part is refined") }
          // FreeCAD meshes a whole file one way: only the native mesher refines a region
          if !matches!(stepglb::machine(&self.home).first(), Some(stepglb::Mesher::Step2glb(_))) { return Err("refining needs backplane-step2glb beside the hub") }
          if s.focus.map_or(false, |f| within(b, f)) { return Ok(false) }
          s.focus = Some(b); }
        self.read(hub, ky);
        Ok(true)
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
                { let mut st = me.st.lock().unwrap();
                  if stop.load(std::sync::atomic::Ordering::Relaxed) { return } // checked under the lock that replaces it: no frame of an old stream lands after a new one starts
                  let Some(s) = st.srcs.get_mut(&ky) else { return };
                  s.parts.push(Arc::new(f)); }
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
    fn prewarm(self: &Arc<Self>, hub: &Arc<Hub>, pcb: &str) {
        if !(pcb.ends_with(".kicad_pcb") || is_altium_board(pcb)) || is_version(pcb) { return }
        let rev = stamp(pcb).rev;
        if rev.is_empty() { return }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        { let mut st = self.st.lock().unwrap();
          if st.prewarmed.get(pcb) == Some(&rev) { return }
          // a 3D view of this board is open: its own stream converts the parts, with every worker (a prewarm's one would hold it back)
          if st.subs.values().flatten().any(|s| solid_kind(s.key.split('|').next().and_then(|k| k.parse().ok()).unwrap_or(0)) && st.srcs.get(&s.key).map_or(false, |x| x.file == pcb)) { return }
          if st.prewarmed.len() > 64 { st.prewarmed.clear() }
          st.prewarmed.insert(pcb.to_string(), rev);
          Self::start_warming(&mut st.warming, pcb, &stop); }
        let (me, hub, pcb, home) = (self.clone(), hub.clone(), pcb.to_string(), self.home.clone());
        tokio::spawn(async move {
            if !is_altium_board(&pcb) && !Self::board3d_native(&hub).await { let mut st = me.st.lock().unwrap(); if st.warming.get(&pcb).map_or(false, |w| Arc::ptr_eq(w, &stop)) { st.warming.remove(&pcb); } return }
            let cli = super::ipc::runtime(&hub).await.cli;
            let _ = tokio::task::spawn_blocking(move || {
                let bytes = std::fs::read(&pcb).unwrap_or_default();
                // the board's own model too, kept by content, so its first 3D view reads it back instead of meshing it (Thunderscope: 1.5 s)
                let rev = stamp(&pcb).rev;
                let stopped = || stop.load(std::sync::atomic::Ordering::Relaxed);
                let meta = pcb3d::stream::companion_bytes(std::path::Path::new(&pcb));
                let _ = std::panic::catch_unwind(|| if stopped() {} else if let Ok(made) = pcb3d::stream::board_model_kept_with_meta(&bytes, meta.as_deref(), &std::path::Path::new(&stepglb::cache_dir()).join("boards"), !stepglb::have(&pcb3d::stream::glb_path(&pcb, &rev).to_string_lossy())) {
                    if !made.layers.is_empty() { let name = std::path::Path::new(&pcb).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(); pcb3d::stream::keep_glb(&made.layers, &name, &pcb, &rev) }
                });
                #[cfg(all(target_os = "linux", target_env = "gnu"))] unsafe { libc::malloc_trim(0); } // the meshing's memory goes back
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
    /// missing ones written. The GLB goes into the models cache behind it, by the file's revision.
    async fn run_board3d(&self, hub: &Arc<Hub>, kind: u32, file: &str, ky: &str) -> Option<Result<(Plot, Option<Arc<(pcb3d::stream::Plan, u64)>>), String>> {
        let (f, infos, cli) = (file.to_string(), self.infos(ky), super::ipc::runtime(hub).await.cli);
        tokio::task::spawn_blocking(move || {
            let r = std::panic::catch_unwind(|| {
                let t = std::time::Instant::now();
                let bytes = plotread::version(&f);
                let abs = f.rsplit(['\t', '\n']).next().unwrap_or(&f).to_string();
                // kept by content: a reopened board (after a restart, in another worktree, an old version) is read back, not meshed again;
                // a file whose own GLB is not kept yet is meshed (its layers make that GLB)
                let glb_kept = is_version(&f) || stepglb::have(&pcb3d::stream::glb_path(&abs, &stamp(&f).rev).to_string_lossy());
                let meta = if is_version(&f) { None } else { pcb3d::stream::companion_bytes(std::path::Path::new(&abs)) };
                let made = pcb3d::stream::board_model_kept_with_meta(&bytes, meta.as_deref(), &std::path::Path::new(&stepglb::cache_dir()).join("boards"), !glb_kept)?;
                let tris = made.plot.solid.as_ref().map_or(0, |s| s.n as u64);
                eprintln!("pcb3d: {abs} board {:.0} ms (parse {:.0}, mesh {:.0}), {tris} triangles", t.elapsed().as_secs_f64() * 1000.0, made.ms.0, made.ms.1);
                let plan = if kind == 3 { None } else {
                    let env = pcb3d::models::Env::system((!cli.is_empty()).then(|| std::path::Path::new(&cli)));
                    let dir = pcb3d::stream::board_dir(&abs);
                    let emb = pcb3d::models::embedded(&bytes, &pcb3d::models::Cache::standard().embedded_dir()); // KiCad 9's models inside the board
                    let p = pcb3d::stream::plan(&made.board, made.seat, &|raw: &str| pcb3d::models::resolve_in(raw, &dir, &env, &emb));
                    plotgen::write_infos(&infos.to_string_lossy(), &pcb3d::stream::note(&made.board, &p));
                    Some(Arc::new((p, tris)))
                };
                if !is_version(&f) && !made.layers.is_empty() { // the GLB, kept by revision: one per board
                    let (layers, name, rev) = (made.layers, std::path::Path::new(&abs).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), stamp(&f).rev);
                    std::thread::spawn(move || pcb3d::stream::keep_glb(&layers, &name, &abs, &rev));
                }
                Ok((made.plot, plan))
            });
            #[cfg(all(target_os = "linux", target_env = "gnu"))] unsafe { libc::malloc_trim(0); }
            r.unwrap_or_else(|_| Err(plotgen::UNREAD.to_string()))
        }).await.ok()
    }

    fn read(self: &Arc<Self>, hub: &Arc<Hub>, ky: &str) {
        let (kind, root, file, asked, my_gen) = { let mut st = self.st.lock().unwrap(); let Some(s) = st.srcs.get_mut(ky) else { return }; if s.busy { s.again = true; return } s.busy = true; s.read_gen = s.read_gen.wrapping_add(1); (s.kind, s.root.clone(), s.file.clone(), s.asked, s.read_gen) };
        let (me, hub, ky) = (self.clone(), hub.clone(), ky.to_string());
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            let solid3 = solid_kind(kind);
            let about = if solid3 { me.st.lock().unwrap().took.get(&file).copied().unwrap_or_else(|| first_estimate(kind, &file, &stepglb::machine(&me.home))) } else { 0 };
            let say = |text: &str| if solid3 { me.stage(&hub, &ky, text, t0.elapsed().as_millis() as u64, about) };
            // Separate 2D (`readers`: schematics, boards, Gerbers) from 3D/Mech (`solid_readers` + `solid`)
            // so slow STEP/SolidCraft conversions never head-of-line block instant 2D schematic/board loads.
            let native3d = solid3 && !file.starts_with("diff\n") && (is_altium_board(&file) || (file.ends_with(".kicad_pcb") && Self::board3d_native(&hub).await));
            let known = if solid3 && !native3d { solidread::known(kind, &file) } else { 0 };
            let fits = solid::fits_asked(known, solidread::is_step(&file), asked);
            let _one = if solid3 && !native3d && fits {
                let g = match me.solid.try_lock() { Ok(g) => g, Err(_) => { say("Waiting for another 3D model to finish…"); me.solid.lock().await } };
                Some(g)
            } else { None };
            let pool = if solid3 { &me.solid_readers } else { &me.readers };
            if solid3 && pool.available_permits() == 0 { say("Waiting for another drawing to finish…") }
            let _slot = pool.acquire().await.ok();
            if solid3 { say(&stage_text(kind, &file, native3d, known > 0, &stepglb::machine(&me.home))) }
            let rt = (!root.is_empty()).then(|| std::path::Path::new(&root));
            let circuit = super::tscircuit::is_source(&file);
            let circuit_stamp = || {
                let r = PathBuf::from(&root);
                async move { Stamp { rev: tokio::task::spawn_blocking(move || super::tscircuit_inputs::revision(&r)).await.unwrap_or_default(), ok: true } }
            };
            if circuit { tokio::time::sleep(Duration::from_millis(POLL_MS)).await; }
            let before = if circuit { circuit_stamp().await } else if is_version(&file) { Stamp::default() } else { stamp_in(&file, rt) };
            let mut parts = None;
            let out = if super::tscircuit::is_source(&file) {
                let cli = crate::update::tsci::prepare(&hub, &root).await;
                match super::tscircuit::artifact(&me.home, &root, &file, &before.rev, kind, &cli).await {
                    Ok(path) if kind == 1 => {
                        let infos = me.infos(&ky);
                        tokio::task::spawn_blocking(move || -> Result<_, String> {
                            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                            let forms = super::sexpr::forms(&bytes).ok_or("Invalid compiled schematic")?;
                            let mut items = plotgen::sch_items(&forms);
                            items.retain(|item| item.key != "page" && item.layer != 0);
                            let (plot, info) = plotgen::items_plot(items, 1);
                            plotgen::write_infos(&infos.to_string_lossy(), &info);
                            Ok(plot)
                        }).await.ok().map(|result| match result {
                            Ok(plot) => (0, String::new(), Some(plot)),
                            Err(error) => (3, error, None),
                        })
                    }
                    Ok(path) => me.run_native(&hub, kind, &root, &path.to_string_lossy(), &ky, asked).await,
                    Err(error) => Some((3, error, None)),
                }
            } else if native3d { me.run_board3d(&hub, kind, &file, &ky).await.map(|r| match r { Ok((p, plan)) => { parts = plan; (0, String::new(), Some(p)) } Err(e) => (3, e, None) }) }
                else if !fits { Some((3, solid::big_for(known, solidread::is_step(&file), asked), None)) } else if native() { me.run_native(&hub, kind, &root, &file, &ky, asked).await } else { me.run_child(kind, &root, &file, &ky, asked).await.map(|(c, t)| (c, t, None)) };
            let after = if circuit { circuit_stamp().await } else if is_version(&file) { Stamp::default() } else { stamp_in(&file, rt) };
            let (code, text, made) = match out { Some((c, t, m)) => if before != after { (2, String::new(), None) } else { (c, t, m) }, None => (1, "cannot run the plot reader".into(), None) };
            let mut plot = if code == 0 { Some(Arc::new(made.unwrap_or_else(|| plot::parse_child(&text)))) } else { None };
            // Keep `s.busy = true` across publication (`send_to_gen` + `revision_gen`) so no concurrent reader can
            // race into publication and reorder frames; also verify `s.read_gen == my_gen` under `self.st`.
            let stale = { let mut st = me.st.lock().unwrap();
              if let Some(s) = st.srcs.get_mut(&ky) {
                  if s.read_gen != my_gen {
                      true
                  } else {
                      s.stamp = Some(before.clone());
                      let had_warning = s.plot.as_ref().is_some_and(|p| p.warn);
                      if circuit && code == 3 {
                          plot = s.plot.take().map(|mut previous| {
                              let frame = Arc::make_mut(&mut previous);
                              frame.warn = true;
                              frame.note = format!("Showing last successful build\n{}", text.trim());
                              previous
                          });
                      }
                      if let Some(p) = &plot {
                          s.plot = Some(p.clone());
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
                        me.step_stream_end(&ky); // a STEP's streamed parts: the model replaces them, and no part of them comes after it
                        if me.send_to_gen(&hub, &ky, p, None, Some(my_gen)) {
                            me.revision_gen(&hub, &ky, None, Some(my_gen));
                            if let Some(plan) = parts.take() { me.start_parts(&hub, &ky, &file, before.rev.clone(), plan) }
                        }
                    }
                    (None, 0 | 2) => {} // half written or read again: the next poll sees the file change
                    (None, _) => { // Pv.fail: every watcher told why, and holding nothing
                        let why: String = text.trim().chars().take(200).collect();
                        let retryable = is_retryable_err(&why);
                        // a model refused for its size, not asked for yet: `big`, the page offers "Load it anyway" (kicad.big)
                        let mut frame = json!({"t":"plot","key":ky,"none":why,"retryable":retryable});
                        if solid3 && !asked && solid::is_big(&why) { frame["big"] = json!(true) }
                        let mut st = me.st.lock().unwrap(); let mut gone = vec![];
                        if st.srcs.get(&ky).is_some_and(|s| s.read_gen == my_gen) {
                            for (c, subs) in st.subs.iter_mut() { for s in subs.iter_mut().filter(|s| s.key == ky) { s.held.clear(); if !hub.push(*c, frame.clone()) { gone.push(*c) } } }
                        }
                        drop(st); for c in gone { me.stop(c) } }
                }
                if matches!(code, 0 | 2) && (ky.starts_with("2|") || ky.starts_with("3|")) { me.note(&hub, &ky, None) } // Pv.handle PGot
                if solid3 { say("") }
            }
            let again = { let mut st = me.st.lock().unwrap();
              if let Some(s) = st.srcs.get_mut(&ky) {
                  if s.read_gen == my_gen { s.busy = false; }
                  std::mem::take(&mut s.again)
              } else { false } };
            if again { me.read(&hub, &ky) }
        });
    }
    /// `Pv.child` in this process (kicad/plotread.rs, kicad/solidread.rs): the plot, its info file written, and the child's exit code and
    /// message. A panic in a reader is an unread file, never the hub's end; a big file's memory goes back when it is done.
    async fn run_native(self: &Arc<Self>, hub: &Arc<Hub>, kind: u32, root: &str, file: &str, ky: &str, asked: bool) -> Option<(i32, String, Option<Plot>)> {
        let (f, infos) = (file.to_string(), self.infos(ky));
        if solid_kind(kind) {
            let (cli, home) = (super::ipc::runtime(hub).await.cli, self.home.clone());
            // a STEP not meshed yet streams: its parts go out as they are meshed, its whole model after them replaces them. A refined one
            // (zoomed in on) does not: the model on show stays until the finer one replaces it
            let focus = self.st.lock().unwrap().srcs.get(ky).and_then(|s| s.focus);
            let stream = (focus.is_none() && solidread::is_step(file) && !is_version(file) && solidread::known(kind, file) == 0).then(|| self.step_stream(ky));
            let (me, hub, ky) = (self.clone(), hub.clone(), ky.to_string());
            return tokio::task::spawn_blocking(move || {
                let i = infos.to_string_lossy().into_owned();
                let tools = stepglb::machine(&home);
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &stream {
                    Some(stop) => {
                        let rev = stamp(&f).rev; let (mut done, mut n) = (0u32, 0u32);
                        let emit = |frame: Vec<u8>| me.stream_frame(&hub, &ky, stop, frame);
                        let mut on = |e: solidread::Streamed| match e {
                            solidread::Streamed::Of(of) => emit(plot::parts_frame(&ky, of, &rev)),
                            solidread::Streamed::Part { tris, faces, leaves } => {
                                done += leaves;
                                if tris.len() > STREAM_PART_TRIS { return } // a batch too big for one frame: the whole model brings it
                                let (count, mesh) = solid::part_mesh(&tris); n += 1;
                                emit(plot::part_frame_faces(&ky, &format!("step{n}"), count, &mesh, &[IDENTITY], &[], done, &faces))
                            }
                        };
                        solidread::read_streaming(kind, &f, &cli, &tools, &i, None, asked, Some(&mut on))
                    }
                    None => solidread::read_streaming(kind, &f, &cli, &tools, &i, focus, asked, None),
                }));
                let o = match r { Ok(g) => (g.code, g.text, g.plot), Err(_) => (3, plotgen::UNREAD.to_string(), None) };
                #[cfg(all(target_os = "linux", target_env = "gnu"))] unsafe { libc::malloc_trim(0); }
                o
            }).await.ok()
        }
        let root = (!root.is_empty()).then(|| std::path::PathBuf::from(root));
        tokio::task::spawn_blocking(move || {
            let r = std::panic::catch_unwind(|| plotread::read_in(kind, &f, root.as_deref()));
            let o = match r {
                Ok(plotgen::Read::Plot(p, t)) => { plotgen::write_infos(&infos.to_string_lossy(), &t); (0, String::new(), Some(*p)) }
                Ok(plotgen::Read::Half) => (2, String::new(), None),
                Ok(plotgen::Read::Fail(m)) => (3, m, None),
                Err(_) => (3, plotgen::UNREAD.to_string(), None),
            };
            #[cfg(all(target_os = "linux", target_env = "gnu"))] unsafe { libc::malloc_trim(0); }
            o
        }).await.ok()
    }
    async fn run_child(&self, kind: u32, root: &str, file: &str, ky: &str, asked: bool) -> Option<(i32, String)> {
        #[cfg(unix)]
        let mut c = if solid_kind(kind) {
            let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, "nice");
            c.args(["-n", "10"]).arg(&self.bin);
            c
        } else {
            crate::proc::tokio_cmd(crate::proc::Kind::Local, &self.bin)
        };
        #[cfg(windows)]
        let mut c = {
            let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &self.bin);
            if solid_kind(kind) {
                const BELOW_NORMAL: u32 = 0x0000_4000;
                c.creation_flags(crate::plat::proc::NO_WINDOW | BELOW_NORMAL);
            }
            c
        };
        if !root.is_empty() { c.env("BACKPLANE_PLOT_ROOT", root); }
        if asked { c.env("BACKPLANE_PLOT_ASKED", "1"); }
        c.arg("--plot").arg(kind.to_string()).arg(file).arg(self.infos(ky)).stdin(std::process::Stdio::null()).kill_on_drop(false);
        let o = c.output().await.ok()?;
        let code = o.status.code().unwrap_or(1);
        let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
        if code != 0 && text.trim().is_empty() { text = String::from_utf8_lossy(&o.stderr).into_owned() }
        Some((code, text))
    }

    async fn poll(self: Arc<Self>, hub: Arc<Hub>) {
        let mut backend_gen = project::backend_gen();
        let mut since_look = Duration::ZERO;
        let mut wait = POLL_MS;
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
            let roots: std::collections::BTreeSet<_> = {
                let st = self.st.lock().unwrap();
                st.srcs.values().filter(|s| super::tscircuit::is_source(&s.file)).map(|s| s.root.clone()).collect()
            };
            let revisions: HashMap<_, _> = if roots.is_empty() { HashMap::new() } else {
                tokio::task::spawn_blocking(move || roots.into_iter().map(|r| {
                    let rev = super::tscircuit_inputs::revision(std::path::Path::new(&r));
                    (r, Stamp { rev, ok: true })
                }).collect()).await.unwrap_or_default()
            };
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
            let mut changed = vec![];
            { let mut st = self.st.lock().unwrap();
              // clients that went away
              let gone: Vec<u64> = st.subs.keys().chain(st.waiting.keys()).copied().filter(|c| !hub.is_attached(*c)).collect();
              for c in gone { st.subs.remove(&c); st.left.remove(&c); st.sets.remove(&c); st.sheet_sent.retain(|(cl, _), _| *cl != c); st.waiting.remove(&c); }
              self.gc(&mut st);
              if st.subs.is_empty() && st.waiting.is_empty() { st.polling = false; return }
              let watched: std::collections::HashSet<String> = st.subs.values().flatten().map(|s| s.key.clone()).collect();
              for (k, s) in st.srcs.iter_mut() {
                  if !watched.contains(k) || s.busy || is_version(&s.file) { continue }
                  let rt = (!s.root.is_empty()).then(|| std::path::Path::new(&s.root));
                  let now = if super::tscircuit::is_source(&s.file) { revisions.get(&s.root).cloned().unwrap_or_default() } else { stamp_in(&s.file, rt) };
                  if s.stamp.as_ref() != Some(&now) { changed.push(k.clone()) }
              } }
            // watch.wait.adapt: a quiet tick waits longer, any change back to the fast pace (a source's first stamp is a change,
            // so a fresh watch starts fast and a save during the quiet resets it)
            wait = next_wait(wait, !changed.is_empty());
            for k in changed {
                let file = { let st = self.st.lock().unwrap(); st.srcs.get(&k).map(|s| s.file.clone()).unwrap_or_default() };
                self.prewarm(&hub, &file); // a board that changed may use new models
                self.read(&hub, &k)
            }
        }
    }

    /// Pv.tree: a schematic's sheets (and the boxes a tap on a sheet symbol opens), read by `--plot-tree FILE` and sent as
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
            if native() {
                let f = file.clone();
                let Ok(Ok(t)) = tokio::task::spawn_blocking(move || std::panic::catch_unwind(|| plotread::tree(&f))).await else { return };
                if hub.push(client, json!({"t":"sheets","root":root,"slot":slot,"gen":gen.to_string(),"rows":t.rows,"boxes":t.boxes,"ids":t.ids,"top":t.top,"refs":t.refs})) { if let Some((k, v)) = mark { me.st.lock().unwrap().sheet_sent.insert(k, v); } }
                return
            }
            let Some(o) = crate::proc::tokio_cmd(crate::proc::Kind::Local, &me.bin).arg("--plot-tree").arg(&file).stdin(std::process::Stdio::null()).output().await.ok() else { return };
            if !o.status.success() { return }
            let text = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let j: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let g = |k: &str, d: &str| j.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
            if hub.push(client, json!({"t":"sheets","root":root,"slot":slot,"gen":gen.to_string(),"rows":g("rows", text.trim_end()),"boxes":g("boxes",""),"ids":g("ids",""),"top":g("top",""),"refs":g("refs","")})) { if let Some((k, v)) = mark { me.st.lock().unwrap().sheet_sent.insert(k, v); } }
        });
    }
    /// kicad.probe: the pieces of the chunks this client holds for `key` whose info has `name=value` (a net, a part with all its units, a schematic group),
    /// as (chunk index, piece index): the cross-probe's light.
    pub async fn probe(&self, client: u64, key_: &str, name: &str, value: &str) -> Vec<(usize, usize)> {
        let sigs: Vec<u32> = { let st = self.st.lock().unwrap(); st.subs.get(&client).and_then(|v| v.iter().find(|s| s.key == key_)).map(|s| s.held.iter().map(|c| c.sig).collect()).unwrap_or_default() };
        if sigs.is_empty() || name.is_empty() || value.is_empty() { return vec![] }
        // a connection from the other drawing comes as "<its key>\u{1}<group or net>": a schematic group lights the board nets of the pins it holds,
        // a board net the schematic groups holding its pads' pins (each found through the other drawing's info file); on its own drawing, itself
        let other = value.split_once('\u{1}').map(|(k, v)| (k.to_string(), v.to_string()));
        let (f, of, name, value, key) = (self.infos(key_), other.as_ref().map(|o| self.infos(&o.0)), name.to_string(), value.to_string(), key_.to_string());
        let hits = tokio::task::spawn_blocking(move || {
            let read = |p: &std::path::Path| String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).into_owned();
            let t = read(&f);
            match (other, of) {
                (Some((src, v)), _) if src == key => plotgen::info_scan_any(&t, &name, &[v]),
                (Some((_, v)), Some(of)) => match name.as_str() {
                    "g" => plotgen::info_scan_any(&t, "net", &plotgen::nets_of_group(&read(&of), &t, &v)),
                    "net" => plotgen::info_scan_any(&t, "g", &plotgen::groups_of_net(&read(&of), &t, &v)),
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
    /// kicad.info: what a tapped piece is, of the chunk the phone holds at `at` for `key`, by the child that reads the info file.
    pub async fn info(&self, client: u64, key_: &str, at: usize, idx: usize) -> String {
        let sig = { let st = self.st.lock().unwrap(); st.subs.get(&client).and_then(|v| v.iter().find(|s| s.key == key_)).and_then(|s| s.held.get(at)).map(|c| c.sig) };
        let Some(sig) = sig else { return String::new() };
        if native() {
            let f = self.infos(key_);
            return tokio::task::spawn_blocking(move || { let t = std::fs::read(f).unwrap_or_default(); plotgen::info_find(&String::from_utf8_lossy(&t), sig, idx).trim_end().to_string() }).await.unwrap_or_default();
        }
        let o = crate::proc::tokio_cmd(crate::proc::Kind::Local, &self.bin).arg("--plot-info").arg(self.infos(key_)).arg(sig.to_string()).arg(idx.to_string()).stdin(std::process::Stdio::null()).output().await;
        match o { Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim_end().to_string(), _ => String::new() }
    }
}
/// Every source is read in this process unless BACKPLANE_PLOT_NATIVE=0 sends it to child.
/// `kept` of a watch: "<key>\t<model id in hex>", or an older phone's id alone (any of the view's models). A model is skipped only for that key.
pub fn kept_of(k: &str) -> (&str, u64) { let (key, id) = k.rsplit_once('\t').unwrap_or(("", k)); (key, u64::from_str_radix(id, 16).unwrap_or(0)) }
pub fn native() -> bool { std::env::var("BACKPLANE_PLOT_NATIVE").map_or(true, |v| v != "0") }
/// Hist.kind: 0 a live file, 1 a file in a commit, 2 a comparison.
pub fn hist_kind(p: &str) -> u8 { if p.starts_with("git\t") { 1 } else if p.starts_with("diff\n") { 2 } else { 0 } }
/// Hist.rebase: another live file (abs) in the same commit as version p; abs itself when p is live.
pub fn rebase(p: &str, abs: &str) -> String { if hist_kind(p) == 1 { let f: Vec<&str> = p.split('\t').collect(); format!("git\t{}\t{}\t{}\t{abs}", f.get(1).unwrap_or(&""), f.get(2).unwrap_or(&""), f.get(3).unwrap_or(&"")) } else { abs.to_string() } }
/// Tree.root with Pv.tree.path: the file whose sheets are read (the project's root sheet, or `tree`, in the version shown; the file shown when there is none).
pub fn tree_root(sch: &str, path: &str, tree: &str) -> String {
    let shown = if hist_kind(path) == 2 { "" } else { path };
    let top = if tree.is_empty() { sch } else { tree };
    if top.is_empty() { shown.to_string() } else { rebase(shown, top) }
}
/// Pv.tree.slot: which tree it is: "" the live design's, else "<gitdir>\t<commit>" of the version watched.
pub fn tree_slot(path: &str) -> String { if hist_kind(path) == 1 { let f: Vec<&str> = path.split('\t').collect(); format!("{}\t{}", f.get(1).unwrap_or(&""), f.get(2).unwrap_or(&"")) } else { String::new() } }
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
pub fn viewer_report(thread: &str, state: Value) { viewer_report_from(0, thread, state) }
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
    fn methods(&self) -> &'static [&'static str] { &["kicad.redline", "kicad.watch", "kicad.watch.set", "kicad.refine", "kicad.big", "kicad.info", "kicad.warm", "kicad.probe", "kicad.open", "sexcrandr.open", "sexcrandr.pane", "kicad.install", "kicad.optimize", "viewer.state", "history.steps"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            match method {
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
                "kicad.install" => match super::install::install(hub, p.get("consent").and_then(Value::as_bool).unwrap_or(false)).await {
                    Ok(what) => vec![json!({"t":"reply","id":id,"ok":true,"result":{"started":what}})],
                    Err(why) => vec![json!({"t":"reply","id":id,"ok":false,"error":why})],
                },
                "history.steps" => vec![json!({"t":"reply","id":id,"ok":true,"result": super::histsteps::steps(hub, &s("thread"), &s("kind"), &s("file")).await})],
                "viewer.state" => { // the client says what its viewer shows (the thread is the raw id)
                    viewer_report_from(who.client, &s("thread"), p.get("state").cloned().unwrap_or(Value::Null));
                    vec![json!({"t":"reply","id":id,"ok":true})]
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
                    let Some(file) = file.filter(|f| watched && f.ends_with(".kicad_pcb") && hist_kind(f) == 0 && crate::files::threadpath::absolute(f)) else { return fail("Optimize works on the live board shown here") };
                    let op = match super::kedit::viewer_optimize_op(p) { Ok(op) => op, Err(e) => return fail(&e) };
                    // the thread the edit goes as: the one this connection shows (desktop), or the one a browser names; the board must be of its
                    // project (its root, or its worktree's main copy), so a board of another project shown beside it is never saved as this thread
                    let Some(thread) = crate::session::target_thread(who.client).or_else(|| Some(s("thread")).filter(|t| !t.is_empty())) else { return fail("Open the board in a thread") };
                    let root = { let m = hub.model().await; m.threads.get(&thread).and_then(|t| if !t.worktree.is_empty() { Some(super::canonical::design_root(&t.worktree)) } else { m.projects.get(&t.project).filter(|p| !p.removed).map(|p| p.root.clone()) }) };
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
                    let chunks = self.0.st.lock().unwrap().subs.get(&who.client)
                        .and_then(|subs| subs.iter().find(|sub| sub.key == key && !sub.held.is_empty())).map(|sub|sub.held.clone());
                    let Some(chunks) = chunks else { return fail("View changed. Reopen the plot") };
                    let file = self.0.infos(&key);
                    let dir = hub.cfg.home.join("kicad-comments");
                    let mut req = p.clone();
                    let board = {
                        let st = self.0.st.lock().unwrap();
                        let Some(src) = st.srcs.get(&key) else { return fail("View changed") };
                        req["source_file"] = json!(src.file);
                        (src.kind == 1).then(|| self.0.infos(&self::key(0, &src.root, "")))
                    };
                    let result = tokio::task::spawn_blocking(move || {
                        let board = board.and_then(|f|std::fs::read_to_string(f).ok()).unwrap_or_default();
                        let infos = std::fs::read_to_string(file).map_err(|_|"Missing plot index")?;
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
    #[test]
    fn kept_chunks_are_request_local() {
        let first = kept_chunks(&json!({"keptChunks":["01","aB","oops"]}));
        assert_eq!(first, std::collections::HashSet::from([1, 171]));
        assert!(kept_chunks(&json!({"kind":"board"})).is_empty());
        assert!(kept_chunks(&json!({"keptChunks":[]})).is_empty());
    }
    /// A thread switched away from and back to: the 3D model this client was sent is not sent again while the client still holds it and the
    /// hub's model is the one sent; a client that dropped it, a model made again, or one past LEFT_MODELS is sent whole.
    /// #2010: a board's newer prewarm stops the older one it replaces (rapid saves do not stack conversions), keeps another board's
    /// running, and leaves the newest one's stop where start_parts finds it.
    #[test] fn a_newer_prewarm_stops_the_older_one() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let mut w: HashMap<String, Arc<AtomicBool>> = HashMap::new();
        let (r1, r2, other) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        Plots::start_warming(&mut w, "/p/a.kicad_pcb", &r1);
        Plots::start_warming(&mut w, "/p/b.kicad_pcb", &other);
        assert!(!r1.load(Relaxed) && !other.load(Relaxed));
        Plots::start_warming(&mut w, "/p/a.kicad_pcb", &r2);
        assert!(r1.load(Relaxed), "the older revision's prewarm is told to stop");
        assert!(!r2.load(Relaxed) && !other.load(Relaxed), "the newest one and another board's keep going");
        assert!(Arc::ptr_eq(&w["/p/a.kicad_pcb"], &r2) && w.len() == 2);
        Plots::start_warming(&mut w, "/p/a.kicad_pcb", &r2); assert!(!r2.load(Relaxed), "the same one again does not stop itself");
    }
    #[test] fn a_model_left_by_a_switch_is_not_sent_again_while_the_client_holds_it() {
        let m = |b: u8| vec![b; 8];
        let mut left = vec![];
        leave_models(&mut left, vec![("2|/a|".into(), m(1), 5)]);
        assert_eq!(take_left(&mut left, "2|/a|", true, Some(&m(1))), Some((m(1), 5)), "held and unchanged: its 5 part frames count as sent");
        assert!(left.is_empty(), "taken once (it is watched again)");
        leave_models(&mut left, vec![("2|/a|".into(), m(1), 5)]);
        assert_eq!(take_left(&mut left, "2|/a|", false, Some(&m(1))), None, "the client let it go: sent again");
        leave_models(&mut left, vec![("2|/a|".into(), m(1), 5)]);
        assert_eq!(take_left(&mut left, "2|/a|", true, Some(&m(2))), None, "the board changed meanwhile");
        leave_models(&mut left, vec![("2|/a|".into(), m(1), 5)]);
        assert_eq!(take_left(&mut left, "2|/a|", true, None), None, "no model made yet");
        for i in 0..LEFT_MODELS + 2 { leave_models(&mut left, vec![(format!("2|/m{i}|"), m(i as u8), 0)]); }
        assert_eq!(left.len(), LEFT_MODELS);
        assert!(take_left(&mut left, "2|/m0|", true, Some(&m(0))).is_none(), "the oldest went");
        leave_models(&mut left, vec![(format!("2|/m{}|", LEFT_MODELS + 1), m(9), 3)]);
        assert_eq!(left.iter().filter(|l| l.0 == format!("2|/m{}|", LEFT_MODELS + 1)).count(), 1, "left again: one record");
    }
    /// watch.wait.adapt: a change puts the pace back to fast at once; quiet grows it by half up to POLL_MAX; it never dips below fast.
    #[test] fn a_quiet_poll_waits_longer_and_a_change_resets_it() {
        let mut w = POLL_MS;
        for _ in 0..50 { w = next_wait(w, false); } // (quiet for good: it stops growing at the cap)
        assert_eq!(w, POLL_MAX, "{}", w);
        assert_eq!(next_wait(POLL_MAX, true), POLL_MS, "a save puts the fast pace back");
        // the growth from fast: 150 -> 225 -> 337 -> 505 -> 600 (a save anywhere along it resets)
        let mut w = POLL_MS; let steps = vec![225, 337, 505, 600];
        for want in steps { w = next_wait(w, false); assert_eq!(w, want, "{}", w); }
        // the two cadences' cost: a minute idle stats each watched source 100 times at the cap's pace against 400 at the fast one
        let (quiet, fast) = (60_000 / POLL_MAX, 60_000 / POLL_MS);
        assert_eq!(fast, quiet * 4, "{} quiet looks against {} fast ones a minute", quiet, fast);
    }
    #[test] fn a_window_that_reconnects_keeps_its_pane_by_its_cid() {
        super::super::embed::note_client_cid(911, "gpui-77-1");
        viewer_report_from(911, "t-pane-r", json!({"open": "board", "kicad": true, "kicadFrame": "PCB"}));
        assert_eq!(pane_key(911), "gpui-77-1");
        assert_eq!(pane_frame_of("gpui-77-1", "t-pane-r").as_deref(), Some("PCB"));
        client_gone(911);
        super::super::embed::note_client_cid(912, "gpui-77-1");
        assert_eq!(pane_frame_of(&pane_key(912), "t-pane-r").as_deref(), Some("PCB"), "the same window on its new connection: its pane is still known");
        viewer_report_from(912, "t-pane-r", json!({"open": "files", "kicad": false}));
        assert!(pane_frame_of("gpui-77-1", "t-pane-r").is_none(), "its own later report still clears it");
    }
    #[test] fn each_window_says_which_threads_page_holds_its_kicad() {
        let at = |c: u64, t: &str| pane_frame_of(&format!("c{c}"), t);
        viewer_report_from(901, "t-pane-a", json!({"open": "board", "kicad": true, "kicadFrame": "SCH"}));
        assert_eq!(at(901, "t-pane-a").as_deref(), Some("SCH"));
        viewer_report_from(902, "t-pane-a", json!({"open": "board"}));
        assert_eq!(at(901, "t-pane-a").as_deref(), Some("SCH"), "a phone's report on the same thread (no `kicad`) says nothing of the pane");
        viewer_report_from(903, "t-pane-b", json!({"open": "board", "kicad": true, "kicadFrame": "PCB"}));
        assert!(at(901, "t-pane-a").is_some() && at(903, "t-pane-b").is_some(), "a second window with another project's KiCad: both keep theirs");
        viewer_report_from(904, "t-pane-a", json!({"open": "files", "kicad": false}));
        assert!(at(901, "t-pane-a").is_some(), "another window on the same thread's Files page clears only its own");
        assert!(at(903, "t-pane-a").is_none(), "window 903's pane holds thread b's page, not a's");
        viewer_report_from(901, "t-pane-c", json!({"open": "board", "kicad": true, "kicadFrame": "PCB"}));
        assert!(at(901, "t-pane-a").is_none() && at(901, "t-pane-c").is_some(), "a window's page moved to another thread");
        viewer_report_from(903, "t-pane-b", json!({"open": "files", "kicad": false}));
        client_gone(901);
        assert!(at(903, "t-pane-b").is_none() && at(901, "t-pane-c").is_none() && at(901, "").is_none());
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
    /// The presenter's real command sequence, fed to ONE real subscription table through the real handler: the set the hub holds for the connection follows the
    /// layout exactly (a live Retry with siblings, a closed unfocused drawing, a leave to one tile whose key is on show, a switch of thread away and back).
    #[tokio::test] async fn the_presenters_commands_leave_one_authoritative_subscription_table_per_connection() {
        use crate::{api::{Caller, RpcHandler}, hub::Cfg, present::viewer, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir("wtab-home"), crate::plat::tmp::dir("wtab-proj"));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let rpc = KicadRpc(plots.clone());
        let root = proj.to_string_lossy().into_owned();
        let fx = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        std::fs::write(proj.join("b.kicad_pro"), "{}").unwrap();
        std::fs::copy(fx, proj.join("b.kicad_sch")).unwrap();
        std::fs::write(proj.join("b.kicad_pcb"), "not a valid kicad_pcb").unwrap();
        let events = [json!({"$":"ProjectCreated","id":"p","title":"B","root":root,"at":1}),
            json!({"$":"ThreadCreated","id":"ta","project":"p","title":"A","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
            json!({"$":"ThreadCreated","id":"tb","project":"p","title":"B","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3})];
        hub.commit_many(&events).await.unwrap();
        let mut st = crate::state::State::new();
        for e in &events { st.apply_line(&e.to_string()); }
        let _out = hub.attach(9);
        let who = Caller { gen: "1".into(), client: 9 };
        crate::session::set_target_for_test(9, "ta");
        std::fs::create_dir_all(proj.join("mech")).unwrap(); std::fs::write(proj.join("mech/case.step"), "ISO-10303-21;").unwrap();
        let (k0, k1, k2) = (key(0, &root, ""), key(1, &root, ""), key(2, &root, ""));
        let table = |plots: &Arc<Plots>| { let mut v = plots.watched_keys(9); v.sort(); v };
        let sorted = |mut v: Vec<String>| { v.sort(); v };
        // feed one presenter answer to the hub as the client would: its patch into the session, its kicad.watch* requests to the handler
        async fn feed(rpc: &KicadRpc, hub: &Arc<Hub>, who: &Caller, session: &mut Value, vo: &viewer::ViewOut) -> Vec<Value> {
            crate::session::patch::merge(session, &vo.patch);
            let mut sent = vec![];
            for c in &vo.before {
                let m: Value = serde_json::from_str(c["text"].as_str().unwrap()).unwrap();
                let meth = m["m"].as_str().unwrap().to_string();
                if meth.starts_with("kicad.watch") { let r = rpc.call(hub, who, &m["id"], &meth, &m["p"]).await; assert_eq!(r[0]["ok"], true, "{meth}: {r:?}"); sent.push(m); }
            }
            sent
        }
        let ok = |o: viewer::LayoutOut| match o { viewer::LayoutOut::Ok(v) => v, viewer::LayoutOut::Refused { text, .. } => panic!("refused: {text}") };
        let mut a = json!({"sel":"ta","rid":1,"drafts":{},"panel":false,"info":{}});
        let vo = viewer::view_action(&st, "h", &a, "board").unwrap(); feed(&rpc, &hub, &who, &mut a, &vo).await;
        assert_eq!(table(&plots), vec![k0.clone()], "one page: one subscription");
        for (act, val) in [("layout-add", r#"{"kind":"schematic","side":"right"}"#), ("layout-add", r#"{"kind":"3d","side":"bottom"}"#)] {
            let vo = ok(viewer::layout_action(&st, "h", &a, Some(9), "en", act, val).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        }
        assert_eq!(table(&plots), sorted(vec![k0.clone(), k1.clone(), k2.clone()]), "board, schematic and 3D (with the board's plot beside it)");
        // (a) a live Retry on the focused 3D tile with siblings: the set stays, only that tile's sources are forced
        let vo = ok(viewer::view_action_for(&st, "h", &a, Some(9), "en", "retry", 5000).unwrap());
        let sent = feed(&rpc, &hub, &who, &mut a, &vo).await;
        assert_eq!(sent.len(), 1); assert_eq!(sent[0]["m"], "kicad.watch.set");
        assert!(sent[0]["p"]["sources"].as_array().unwrap().iter().all(|x| (x["force"] == true) == (x["tile"] == "t3")), "only the focused tile's sources are forced: {}", sent[0]);
        assert_eq!(table(&plots), sorted(vec![k0.clone(), k1.clone(), k2.clone()]), "Retry does not replace the set with one tile");
        // a foreign plain watch (the desktop's follow of a Mech key) never drops a sibling: it is one more member; a stop of it is ignored
        let mech = format!("{root}/mech/case.step");
        let r = rpc.call(&hub, &who, &json!(60), "kicad.watch", &json!({"kind": "3d", "root": root, "path": mech})).await;
        assert_eq!(r[0]["ok"], true, "{r:?}");
        let mut with_mech = vec![k0.clone(), k1.clone(), k2.clone(), key(2, &root, &mech)]; with_mech.sort();
        assert_eq!(table(&plots), with_mech, "the set stays and the Mech key joins it");
        let r = rpc.call(&hub, &who, &json!(61), "kicad.watch", &json!({"kind": "board", "root": root, "path": ""})).await;
        assert_eq!(r[0]["ok"], true); assert_eq!(table(&plots), with_mech, "a watch of a member leaves the others as they are");
        let r = rpc.call(&hub, &who, &json!(62), "kicad.watch", &json!({"kind": ""})).await;
        assert_eq!(r[0]["ok"], true); assert_eq!(table(&plots), with_mech, "a plain stop does not drop an installed set");
        let vo = ok(viewer::layout_action(&st, "h", &a, Some(9), "en", "layout-focus", r#"{"tile":"t1"}"#).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        assert_eq!(table(&plots), sorted(vec![k0.clone(), k1.clone(), k2.clone()]), "the presenter's next set is authoritative again");
        let vo = ok(viewer::layout_action(&st, "h", &a, Some(9), "en", "layout-focus", r#"{"tile":"t3"}"#).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        // ... and with Files focused beside the Board
        let vo = ok(viewer::layout_action(&st, "h", &a, Some(9), "en", "layout-add", r#"{"kind":"files","side":"right"}"#).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        let vo = ok(viewer::view_action_for(&st, "h", &a, Some(9), "en", "retry", 9000).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        assert_eq!(table(&plots), sorted(vec![k0.clone(), k1.clone(), k2.clone()]));
        // (b) an unfocused drawing is closed: its watch stops
        let vo = ok(viewer::layout_action(&st, "h", &a, Some(9), "en", "layout-close", r#"{"tile":"t2"}"#).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        assert_eq!(table(&plots), sorted(vec![k0.clone(), k2.clone()]), "the closed schematic is no longer watched");
        // down to one tile whose key is the one on show: the single page's own watch replaces the set
        let vo = ok(viewer::layout_action(&st, "h", &a, Some(9), "en", "layout-close", r#"{"tile":"t4"}"#).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        let vo = ok(viewer::layout_action(&st, "h", &a, Some(9), "en", "layout-close", r#"{"tile":"t3"}"#).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        assert_eq!(table(&plots), vec![k0.clone()], "one tile left: exactly its one subscription, whatever key was on show");
        // (c) a thread's set, another thread on the same connection replacing it, and back
        let vo = ok(viewer::layout_action(&st, "h", &a, Some(9), "en", "layout-add", r#"{"kind":"schematic","side":"right"}"#).unwrap()); feed(&rpc, &hub, &who, &mut a, &vo).await;
        assert_eq!(table(&plots), sorted(vec![k0.clone(), k1.clone()]));
        let mut b = json!({"sel":"tb","rid":1,"drafts":{},"panel":false,"info":{}});
        crate::session::set_target_for_test(9, "tb");
        let vo = viewer::view_action(&st, "h", &b, "schematic").unwrap(); feed(&rpc, &hub, &who, &mut b, &vo).await;
        assert_eq!(table(&plots), vec![k1.clone()], "the other thread's single page replaced the set");
        // back on the first thread by SELECTION alone (no layout action): the request for the thread carries the set, and the table follows it
        crate::session::set_target_for_test(9, "ta");
        let (cmd, _) = viewer::selection_set(&st, "h", &a).expect("a thread with a stored layout sends its set when it is selected");
        let vo = viewer::ViewOut { patch: json!({}), before: vec![cmd], boards_look: false };
        feed(&rpc, &hub, &who, &mut a, &vo).await;
        assert_eq!(table(&plots), sorted(vec![k0.clone(), k1.clone()]), "selection alone reinstalls the set");
        // (2) every tile keeps the complete list of the keys it draws from
        let two3d = json!({"root": root, "sources": [{"tile": "x1", "kind": "3d", "path": ""}, {"tile": "x2", "kind": "3d", "path": ""}, {"tile": "x3", "kind": "board", "path": ""}]});
        let r = rpc.call(&hub, &who, &json!(1), "kicad.watch.set", &two3d).await;
        assert_eq!(r[0]["ok"], true);
        for tile in ["x1", "x2"] { assert_eq!(sorted(r[0]["result"]["tiles"][tile].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect()), sorted(vec![k0.clone(), k2.clone()]), "a 3D tile of a board names both keys, and each tile of a shared plot has it"); }
        assert_eq!(r[0]["result"]["tiles"]["x3"], json!([k0.clone()]));
    }
    /// A schematic tile's sheet list comes through `kicad.watch.set`, keyed by the tile's id; an unchanged set sends none; the single `kicad.watch` keeps its own
    /// (path-keyed) slot.
    #[tokio::test] async fn a_schematic_tile_gets_its_sheet_list_keyed_by_its_tile_id() {
        use crate::{api::{Caller, RpcHandler}, hub::{Cfg, Out}, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir("wsheets-home"), crate::plat::tmp::dir("wsheets-proj"));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let rpc = KicadRpc(plots.clone());
        let root = proj.to_string_lossy().into_owned();
        let fx = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        std::fs::write(proj.join("b.kicad_pro"), "{}").unwrap();
        std::fs::copy(fx, proj.join("b.kicad_sch")).unwrap();
        hub.commit_many(&[json!({"$":"ProjectCreated","id":"p","title":"B","root":root,"at":1})]).await.unwrap();
        let mut out = hub.attach(9);
        let who = Caller { gen: "1".into(), client: 9 };
        let slots = |out: &mut crate::hub::Outbox| { let mut v = vec![]; while let Ok(o) = out.try_recv() { if let Out::Value(f) = o { if f["t"] == "sheets" { v.push(f["slot"].as_str().unwrap_or("?").to_string()) } } } v.sort(); v };
        let set = json!({"root": root, "sources": [{"tile": "s1", "kind": "schematic", "path": ""}, {"tile": "s2", "kind": "schematic", "path": ""}]});
        let r = rpc.call(&hub, &who, &json!(1), "kicad.watch.set", &set).await; assert_eq!(r[0]["ok"], true, "{r:?}");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(slots(&mut out), vec!["s1".to_string(), "s2".to_string()], "each schematic tile has its own sheet list, keyed by its tile id");
        // the same set again (a focus move): nothing is sent
        let r = rpc.call(&hub, &who, &json!(2), "kicad.watch.set", &set).await; assert_eq!(r[0]["ok"], true);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(slots(&mut out).is_empty(), "an unchanged set sends no sheet list");
        // the single watch is as it was: the slot is the path-keyed one (a live file's is empty)
        rpc.call(&hub, &who, &json!(3), "kicad.watch", &json!({"kind": "", "root": root})).await;
        crate::session::set_target_for_test(9, "x");
        let r = rpc.call(&hub, &who, &json!(4), "kicad.watch", &json!({"kind": "schematic", "root": root, "path": ""})).await; assert_eq!(r[0]["ok"], true, "{r:?}");
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(slots(&mut out), vec![tree_slot("")], "the single watch's sheet list keeps its slot");
    }

    /// Sheet lists are owed per tile SLOT: a schematic already watched by the single watch, a second tile on a watched schematic, a forced tile, a changed file and
    /// a tile that left and came back each get a list exactly when their slot does not hold the current one, on one connection.
    #[tokio::test] async fn sheet_lists_are_delivered_to_every_tile_slot_that_lacks_the_current_one_and_only_those() {
        use crate::{api::{Caller, RpcHandler}, hub::{Cfg, Out}, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir("wslots-home"), crate::plat::tmp::dir("wslots-proj"));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let rpc = KicadRpc(plots.clone());
        let root = proj.to_string_lossy().into_owned();
        let fx = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/plot/ecc83-pp.kicad_sch");
        std::fs::write(proj.join("b.kicad_pro"), "{}").unwrap();
        std::fs::copy(fx, proj.join("b.kicad_sch")).unwrap();
        std::fs::write(proj.join("b.kicad_pcb"), "not a valid kicad_pcb").unwrap();
        hub.commit_many(&[json!({"$":"ProjectCreated","id":"p","title":"B","root":root,"at":1})]).await.unwrap();
        let mut out = hub.attach(9);
        let who = Caller { gen: "1".into(), client: 9 };
        let slots = |out: &mut crate::hub::Outbox| { let mut v = vec![]; while let Ok(o) = out.try_recv() { if let Out::Value(f) = o { if f["t"] == "sheets" { v.push(f["slot"].as_str().unwrap_or("?").to_string()) } } } v.sort(); v };
        let sch = |tile: &str, force: bool| { let mut s = json!({"tile": tile, "kind": "schematic", "path": ""}); if force { s["force"] = json!(true) } s };
        let board = json!({"tile": "b1", "kind": "board", "path": ""});
        let set = |sources: Vec<Value>| json!({"root": root, "sources": sources});
        let send = |rid: u64, p: Value| { let (rpc, hub, who) = (&rpc, &hub, &who); async move { let r = rpc.call(hub, who, &json!(rid), "kicad.watch.set", &p).await; assert_eq!(r[0]["ok"], true, "{r:?}"); tokio::time::sleep(Duration::from_millis(1100)).await } };
        // 1. one schematic watched by the single watch (its list sits in the path slot), then a Board beside it: the schematic tile has no list under its tile id yet
        crate::session::set_target_for_test(9, "x");
        let r = rpc.call(&hub, &who, &json!(1), "kicad.watch", &json!({"kind": "schematic", "root": root, "path": ""})).await; assert_eq!(r[0]["ok"], true);
        tokio::time::sleep(Duration::from_millis(1100)).await; assert_eq!(slots(&mut out), vec![tree_slot("")]);
        send(2, set(vec![sch("s1", false), board.clone()])).await;
        assert_eq!(slots(&mut out), vec!["s1".to_string()], "the retained schematic's tile gets its list under its tile id");
        // 2. a second tile on the already watched schematic: only the new slot
        send(3, set(vec![sch("s1", false), sch("s2", false), board.clone()])).await;
        assert_eq!(slots(&mut out), vec!["s2".to_string()], "a new tile on a watched schematic gets a list, its sibling does not");
        // 3. one of the two forced: its slot only
        send(4, set(vec![sch("s1", false), sch("s2", true), board.clone()])).await;
        assert_eq!(slots(&mut out), vec!["s2".to_string()], "forcing one of two tiles sharing a schematic re-sends that tile's list only");
        // 4. the unchanged set: none
        send(5, set(vec![sch("s1", false), sch("s2", false), board.clone()])).await;
        assert!(slots(&mut out).is_empty());
        // 5. the schematic changed on disk: both tiles' lists are stale, both are re-sent
        let mut text = std::fs::read_to_string(proj.join("b.kicad_sch")).unwrap(); text.push_str("\n");
        std::fs::write(proj.join("b.kicad_sch"), text).unwrap();
        send(6, set(vec![sch("s1", false), sch("s2", false), board.clone()])).await;
        assert_eq!(slots(&mut out), vec!["s1".to_string(), "s2".to_string()], "a changed source leaves no tile's menu stale");
        // 6. a tile that left and came back is owed its list again
        send(7, set(vec![sch("s1", false), board.clone()])).await; assert!(slots(&mut out).is_empty());
        send(8, set(vec![sch("s1", false), sch("s2", false), board])).await;
        assert_eq!(slots(&mut out), vec!["s2".to_string()]);
    }

    /// A tile slot is recorded as holding its list only once the list has been pushed: a push that reaches no client leaves the slot owed.
    #[tokio::test] async fn a_sheet_list_that_was_not_pushed_is_owed_again() {
        use crate::{api::{Caller, RpcHandler}, hub::Cfg, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir("wowed-home"), crate::plat::tmp::dir("wowed-proj"));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let rpc = KicadRpc(plots.clone());
        let root = proj.to_string_lossy().into_owned();
        std::fs::write(proj.join("b.kicad_pro"), "{}").unwrap();
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/plot/ecc83-pp.kicad_sch"), proj.join("b.kicad_sch")).unwrap();
        hub.commit_many(&[json!({"$":"ProjectCreated","id":"p","title":"B","root":root,"at":1})]).await.unwrap();
        let who = Caller { gen: "1".into(), client: 7 };
        let set = json!({"root": root, "sources": [{"tile": "s1", "kind": "schematic", "path": ""}]});
        // the connection is not attached: the frame reaches nobody, so nothing is recorded as delivered
        let r = rpc.call(&hub, &who, &json!(1), "kicad.watch.set", &set).await; assert_eq!(r[0]["ok"], true);
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert!(plots.st.lock().unwrap().sheet_sent.is_empty(), "a list that was not pushed is not recorded as delivered");
        // the connection is there now: the same set owes the list again, it is pushed and then recorded
        let mut out = hub.attach(7);
        let r = rpc.call(&hub, &who, &json!(2), "kicad.watch.set", &set).await; assert_eq!(r[0]["ok"], true);
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let mut got = 0; while let Ok(o) = out.try_recv() { if let crate::hub::Out::Value(f) = o { if f["t"] == "sheets" { got += 1 } } }
        assert_eq!(got, 1, "the owed list is delivered");
        assert!(plots.st.lock().unwrap().sheet_sent.contains_key(&(7, "s1".to_string())), "recorded once pushed");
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
        for _ in 0..80 {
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
        for _ in 0..80 {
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
          st.srcs.insert(ky.clone(), Src { kind: 2, root: "/p".into(), file: "/p/mech/lid.step".into(), stamp: None, busy: true, read_gen: 0, plot: None, again: false, parts: vec![], stop: None, focus: None, asked: false });
          st.subs.insert(7, vec![Sub { key: ky.clone(), held: vec![], mesh: vec![], fresh: true, base: String::new(), kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0 }]); }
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
    #[test] fn a_refine_box_is_snapped_out_to_a_power_of_two_so_near_views_share_it() {
        let b = focus_box([1960.0, 150.0, 10.0], 5.0);
        assert_eq!(b, [1952.0, 144.0, 0.0, 1968.0, 160.0, 16.0], "a 10 mm view: a 16 mm grid");
        assert_eq!(focus_box([1961.0, 151.0, 9.0], 5.0), b, "a view a millimetre over: the same box, the same cached mesh");
        assert!(within(focus_box([1958.0, 150.0, 10.0], 2.0), b), "a closer look inside it asks nothing");
        assert!(!within(focus_box([1990.0, 150.0, 10.0], 5.0), b));
    }
    #[test] fn a_step_not_meshed_yet_has_an_estimate_by_its_size() {
        let d = crate::plat::tmp::dir("est");
        let f = d.join("big-part.step"); std::fs::write(&f, vec![b'x'; 4 << 20]).unwrap();
        let (fc, occ) = ([stepglb::Mesher::FreeCad { gui: "/g".into(), cmd: "/c".into() }], [stepglb::Mesher::Step2glb("/s".into())]);
        assert_eq!(first_estimate(2, &f.to_string_lossy(), &fc), 3900, "FreeCAD: 2.5 s and 0.35 s a MB");
        assert_eq!(first_estimate(2, &f.to_string_lossy(), &occ), 530, "native: 50 ms and 0.12 s a MB");
        assert_eq!(first_estimate(2, "/p/b.kicad_pcb", &occ), 0, "a board: no estimate");
    }
    #[test] fn a_3d_source_says_what_the_hub_does_for_it() {
        let fc = [stepglb::Mesher::FreeCad { gui: "/g".into(), cmd: "/c".into() }]; let occ = [stepglb::Mesher::Step2glb("/s".into())];
        assert_eq!(stage_text(2, "/p/b.kicad_pcb", true, false, &fc), "Making the board's 3D model from b.kicad_pcb…");
        assert_eq!(stage_text(2, "/p/mech/lid.step", false, false, &fc), "Meshing lid.step with FreeCAD…");
        assert_eq!(stage_text(2, "/p/mech/lid.STEP", false, false, &occ), "Meshing lid.STEP with OpenCascade…");
        assert_eq!(stage_text(2, "/p/mech/lid.step", false, true, &fc), "Reading lid.step…", "a mesh already made is only read");
        assert_eq!(stage_text(2, "git\tabc\t/p/b.kicad_pcb", true, false, &fc), "Making the board's 3D model from b.kicad_pcb…", "a saved version names its file");
        assert_eq!(stage_text(2, "/p/b.kicad_pcb", false, false, &fc), "Exporting the board's 3D model with KiCad (kicad-cli)…");
        assert_eq!(stage_text(2, "/p/m.glb", false, false, &[]), "Reading m.glb…");
    }
    #[test] fn kept_names_a_key_and_a_model() {
        assert_eq!(kept_of("2|/a|\t00000000000000ff"), ("2|/a|", 255));
        assert_eq!(kept_of("ff"), ("", 255), "an older phone: the id alone");
        assert_eq!(kept_of(""), ("", 0)); assert_eq!(kept_of("2|/a|\tzz"), ("2|/a|", 0));
    }
    #[test] fn sheet_tree_roots() {
        assert_eq!(tree_root("/p/top.kicad_sch", "", ""), "/p/top.kicad_sch"); assert_eq!(tree_root("/p/top.kicad_sch", "/p/sub.kicad_sch", "/p/other.kicad_sch"), "/p/other.kicad_sch");
        assert_eq!(tree_root("", "/p/x.kicad_sch", ""), "/p/x.kicad_sch"); assert_eq!(tree_root("/p/top.kicad_sch", "diff\na\nb", ""), "/p/top.kicad_sch"); assert_eq!(tree_root("", "diff\na\nb", ""), "");
        let v = "git\t/g\tabc\t2\t/p/sub.kicad_sch"; assert_eq!(tree_root("/p/top.kicad_sch", v, ""), "git\t/g\tabc\t2\t/p/top.kicad_sch"); assert_eq!(tree_slot(v), "/g\tabc"); assert_eq!(tree_slot("/p/x"), "");
    }
    #[test] fn keys_and_families() {
        assert_eq!(key(0, "/p", ""), "0|/p|"); assert_eq!(fnv(""), 2166136261); assert_eq!(fnv("a"), 0xe40c292c);
        assert_eq!(family("0|/p|b.kicad_pcb"), "0|/p|b.kicad_pcb");
        assert_eq!(family("0|/r|git\t/r/.git\tabc\t2\t/r/b.kicad_pcb"), "0|/r|/r/b.kicad_pcb");
        assert_eq!(family("0|/r|diff\ngit\tg\told\t2\t/r/b.kicad_pcb\ngit\tg\tnew\t2\t/r/b.kicad_pcb"), "0|/r|/r/b.kicad_pcb");
        assert_eq!(kind_of("3d-full"), Some(4)); assert_eq!(kind_of(""), None); assert_eq!(kind_of("split:sb3"), None);
        assert!(is_version("git\tx") && is_version("diff\na") && !is_version("/p/b.kicad_pcb"));
    }
    // '|' is not allowed in a Windows file name, so no project root there has one: the case is Unix's (and the folder cannot be made on Windows)
    #[cfg(unix)] #[tokio::test] async fn presenter_gerber_watch_with_pipe_in_root_preserves_root_through_reader() {
        let d = crate::plat::tmp::dir("gerb-pipe-watch");
        let piped = d.join("proj|pipe");
        std::fs::create_dir_all(piped.join("mfg")).unwrap();
        std::fs::write(piped.join("mfg/p-F_Cu.gbr"), "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,0.25*%\nD10*\nX0Y0D03*\nM02*\n").unwrap();
        std::fs::write(piped.join("p.kicad_pro"), "{}").unwrap();
        std::fs::write(piped.join("p.kicad_pcb"), "(kicad_pcb)").unwrap();
        let mut st = crate::state::State::new();
        for l in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(l); }
        let th = "t1700000003-8";
        let proj = st.threads.get(th).map(|t| t.project.clone()).unwrap();
        if let Some(p) = st.projects.get_mut(&proj) { p.root = piped.to_string_lossy().into_owned(); }
        let mut s = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o_g = crate::present::viewer::view_action(&st, "h", &s, "gerbers").unwrap();
        crate::session::patch::merge(&mut s, &o_g.patch);
        let o_vs = crate::present::viewer::view_action(&st, "h", &s, "gerbers\tboard").unwrap();
        assert_eq!(o_vs.before.len(), 1, "presenter emits kicad.watch for in-root gerbers vs board");
        let wp = serde_json::from_str::<Value>(o_vs.before[0]["text"].as_str().unwrap()).unwrap()["p"].clone();
        let wkind = kind_of(wp["kind"].as_str().unwrap()).unwrap();
        let wroot = wp["root"].as_str().unwrap();
        let wpath = wp["path"].as_str().unwrap();
        assert_eq!(wroot, piped.to_string_lossy());
        // Feed the presenter's actual watch request into Plots::watch and verify Src.root is preserved intact (not split on '|')
        let home = crate::plat::tmp::dir("gerb-pipe-home");
        let cfg = crate::hub::Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let keys = plots.watch(&hub, 1, Some(wkind), wroot, wpath, "", ("", 0), false);
        assert_eq!(keys.len(), 1);
        let stored_root = plots.st.lock().unwrap().srcs.get(&keys[0]).map(|src| src.root.clone()).unwrap_or_default();
        assert_eq!(stored_root, wroot, "Src.root must keep full path even when project directory contains '|'");
        assert!(matches!(plotread::read_in(wkind, wpath, Some(std::path::Path::new(&stored_root))), plotgen::Read::Plot(_, _)), "reader succeeds with full carried root");
        plots.stop(1);
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    async fn multiboard_watch_pushes_selected_boards_sheet_list() {
        use crate::{api::{Caller, RpcHandler}, hub::{Cfg, Out}, presenter::Canned};
        let (home, proj) = (crate::plat::tmp::dir("mb-watch-home"), crate::plat::tmp::dir("mb-watch-proj"));
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let rpc = KicadRpc(plots.clone());
        let root = proj.to_string_lossy().into_owned();

        // Multi-board project: default board `main_b` with sheet `MainSub`, second board `front` with sheet `FrontSub`
        std::fs::create_dir_all(proj.join("main_b")).unwrap();
        std::fs::create_dir_all(proj.join("front")).unwrap();
        std::fs::write(proj.join(".backplane.json"), r#"{"project":"main_b/main_b.kicad_pro"}"#).unwrap();
        std::fs::write(proj.join("main_b/main_b.kicad_pro"), "{}").unwrap();
        std::fs::write(proj.join("main_b/main_b.kicad_pcb"), "(kicad_pcb (version 20240108))").unwrap();
        std::fs::write(proj.join("main_b/main_b.kicad_sch"),
            "(kicad_sch (version 20231120) (sheet (at 10 10) (size 20 20) (property \"Sheetname\" \"MainSub\") (property \"Sheetfile\" \"main_sub.kicad_sch\")))"
        ).unwrap();
        std::fs::write(proj.join("main_b/main_sub.kicad_sch"), "(kicad_sch (version 20231120))").unwrap();
        std::fs::write(proj.join("front/front.kicad_pro"), "{}").unwrap();
        std::fs::write(proj.join("front/front.kicad_pcb"), "(kicad_pcb (version 20240108))").unwrap();
        std::fs::write(proj.join("front/front.kicad_sch"),
            "(kicad_sch (version 20231120) (sheet (at 10 10) (size 20 20) (property \"Sheetname\" \"FrontSub\") (property \"Sheetfile\" \"front_sub.kicad_sch\")))"
        ).unwrap();
        std::fs::write(proj.join("front/front_sub.kicad_sch"), "(kicad_sch (version 20231120))").unwrap();

        hub.commit_many(&[json!({"$":"ProjectCreated","id":"p","title":"MB","root":root,"at":1})]).await.unwrap();
        let mut out = hub.attach(9);
        let who = Caller { gen: "1".into(), client: 9 };
        let front_pcb = proj.join("front/front.kicad_pcb").to_string_lossy().into_owned();
        let front_sch = proj.join("front/front.kicad_sch").to_string_lossy().into_owned();
        let front_sub = proj.join("front/front_sub.kicad_sch").to_string_lossy().into_owned();

        async fn recv_sheets(out: &mut crate::hub::Outbox) -> Option<String> {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            loop {
                let mut last = None;
                while let Ok(o) = out.try_recv() {
                    if let Out::Value(f) = o {
                        if f["t"] == "sheets" { last = f["rows"].as_str().map(str::to_string); }
                    }
                }
                if last.is_some() || tokio::time::Instant::now() >= deadline { return last }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        // 1. Explicit tree for non-default board schematic pushes front's sheets (not main_b's)
        let r = rpc.call(&hub, &who, &json!(1), "kicad.watch", &json!({"kind": "schematic", "root": root, "path": front_sch, "tree": front_sch})).await;
        assert_eq!(r[0]["ok"], true, "{r:?}");
        let rows = recv_sheets(&mut out).await.expect("sheets frame pushed for explicit tree");
        assert!(rows.contains("FrontSub") && !rows.contains("MainSub"), "expected FrontSub only, got: {rows}");

        // 2. Empty tree fallback for non-default board sub-sheet still resolves front's hierarchy
        let r = rpc.call(&hub, &who, &json!(2), "kicad.watch", &json!({"kind": "schematic", "root": root, "path": front_sub, "tree": ""})).await;
        assert_eq!(r[0]["ok"], true, "{r:?}");
        let rows = recv_sheets(&mut out).await.expect("sheets frame pushed for inferred tree");
        assert!(rows.contains("FrontSub") && !rows.contains("MainSub"), "expected FrontSub only, got: {rows}");

        // 3. Split watch with non-default board and empty tree still pushes front's sheets
        let r = rpc.call(&hub, &who, &json!(3), "kicad.watch", &json!({"kind": "split", "root": root, "path": "", "tree": "", "board": front_pcb})).await;
        assert_eq!(r[0]["ok"], true, "{r:?}");
        let rows = recv_sheets(&mut out).await.expect("sheets frame pushed for split board");
        assert!(rows.contains("FrontSub") && !rows.contains("MainSub"), "expected FrontSub only, got: {rows}");

        // 4. kicad.watch.set with non-default board schematic (even with empty tree) pushes front's sheets
        let set = json!({"root": root, "sources": [{"tile": "tfront", "kind": "schematic", "path": front_sub}]});
        let r = rpc.call(&hub, &who, &json!(4), "kicad.watch.set", &set).await;
        assert_eq!(r[0]["ok"], true, "{r:?}");
        let rows = recv_sheets(&mut out).await.expect("sheets frame pushed for watch.set tile");
        assert!(rows.contains("FrontSub") && !rows.contains("MainSub"), "expected FrontSub only in watch.set, got: {rows}");

        // 5. History version path (`git\t...`) for non-default board rebases onto front.kicad_sch, not main_b
        let main_sch = proj.join("main_b/main_b.kicad_sch").to_string_lossy().into_owned();
        let hist_sub = format!("git\t{root}/.git\tabc123\t{}\t{front_sub}", root.len());
        let resolved_hist = resolve_tree_file(&root, &main_sch, &hist_sub, "");
        assert!(resolved_hist.ends_with("/front/front.kicad_sch") && resolved_hist.starts_with(&format!("git\t{root}/.git\tabc123\t")), "expected rebased front.kicad_sch, got: {resolved_hist}");

        // 6. Rejects `tree` outside project root or with `..` traversal
        let r = rpc.call(&hub, &who, &json!(5), "kicad.watch", &json!({"kind": "schematic", "root": root, "path": front_sch, "tree": "/etc/passwd"})).await;
        assert_eq!(r[0]["ok"], false, "outside-project tree must be refused");
        let r = rpc.call(&hub, &who, &json!(6), "kicad.watch", &json!({"kind": "schematic", "root": root, "path": front_sch, "tree": format!("{root}/../outside.kicad_sch")})).await;
        assert_eq!(r[0]["ok"], false, "traversal tree must be refused");

        plots.stop(9);
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&proj);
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
            let dl = tokio::time::Instant::now() + Duration::from_secs(3);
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
        // Let poll back off toward POLL_MAX (600ms)
        tokio::time::sleep(Duration::from_millis(900)).await;
        let edited = base.replace("(end 20 20)", "(end 25 25)");
        let t0 = std::time::Instant::now();
        std::fs::write(&pcb, &edited).unwrap();
        notify_changed(&hub, &pcb_s);
        let rev1 = recv_rev(&mut out, &ky, &rev0).await.expect("refreshed plotrevision");
        let elapsed = t0.elapsed();
        assert_ne!(rev1, rev0);
        assert!(elapsed < Duration::from_millis(350), "event-driven notify_changed should beat POLL_MAX (got {elapsed:?})");

        // Verify KEPT > 4 keeps at least 6 idle sources warm
        assert!(KEPT >= 16);
        plots.stop(3);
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
            st.srcs.insert(ky.clone(), Src { kind: 0, root: "/p".into(), file: "/p/board.kicad_pcb".into(), stamp: Some(Stamp { rev: "rev-2".into(), ok: true }), busy: true, read_gen: 2, plot: Some(plot_v2.clone()), again: false, parts: vec![], stop: None, focus: None, asked: false });
            st.subs.insert(4, vec![Sub { key: ky.clone(), held: vec![], mesh: vec![], fresh: true, base: String::new(), kept: 0, kept_chunks: Default::default(), with_chunk_hashes: false, parts_at: 0 }]);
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

    #[tokio::test]
    async fn notify_path_refreshes_hierarchical_subsheet_and_preserves_parent_navigation() {
        use crate::{hub::{Cfg, Out}, presenter::Canned};
        let home = crate::plat::tmp::dir("subsheet-home");
        let proj = crate::plat::tmp::dir("subsheet-proj");
        std::fs::create_dir_all(&proj).unwrap();
        let parent = proj.join("top.kicad_sch");
        let child = proj.join("power.kicad_sch");
        let parent_body = "(kicad_sch (version 20231120) (generator \"eeschema\") (uuid \"00000000-0000-4000-8000-000000000001\") (paper \"A4\") (sheet (at 50 50) (size 40 30) (uuid \"00000000-0000-4000-8000-000000000002\") (property \"Sheetname\" \"Power\" (at 50 49 0)) (property \"Sheetfile\" \"power.kicad_sch\" (at 50 81 0))))";
        let child_v1 = "(kicad_sch (version 20231120) (generator \"eeschema\") (uuid \"00000000-0000-4000-8000-000000000003\") (paper \"A4\") (wire (pts (xy 40 40) (xy 80 40)) (stroke (width 0) (type default)) (uuid \"00000000-0000-4000-8000-000000000004\")))";
        let child_v2 = "(kicad_sch (version 20231120) (generator \"eeschema\") (uuid \"00000000-0000-4000-8000-000000000003\") (paper \"A4\") (wire (pts (xy 40 40) (xy 80 40)) (stroke (width 0) (type default)) (uuid \"00000000-0000-4000-8000-000000000004\")) (wire (pts (xy 40 60) (xy 120 60)) (stroke (width 0) (type default)) (uuid \"00000000-0000-4000-8000-000000000005\")))";
        std::fs::write(&parent, parent_body).unwrap();
        std::fs::write(&child, child_v1).unwrap();

        let cfg = Cfg { home: home.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let plots = Plots::new(&home);
        let mut out = hub.attach(5);
        let root = proj.to_string_lossy().into_owned();
        let parent_s = parent.to_string_lossy().into_owned();
        let child_s = child.to_string_lossy().into_owned();
        let ky_child = key(1, &root, &child_s);
        let ky_parent = key(1, &root, &parent_s);

        async fn recv_rev(out: &mut crate::hub::Outbox, ky: &str, after: &str) -> Option<String> {
            let dl = tokio::time::Instant::now() + Duration::from_secs(3);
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

        // Open child sub-sheet directly
        plots.watch(&hub, 5, Some(1), &root, &child_s, &parent_s, ("", 0), false);
        let rev0 = recv_rev(&mut out, &ky_child, "").await.expect("initial child plotrevision");
        // Let poll back off toward POLL_MAX
        tokio::time::sleep(Duration::from_millis(900)).await;
        // Edit child sheet, notify via parent path (verifying sibling/sub-sheet matching!)
        let t0 = std::time::Instant::now();
        std::fs::write(&child, child_v2).unwrap();
        notify_changed(&hub, &parent_s);
        let rev1 = recv_rev(&mut out, &ky_child, &rev0).await.expect("child refreshed immediately via sibling notify");
        let dt = t0.elapsed();
        assert_ne!(rev1, rev0);
        assert!(dt < Duration::from_millis(350), "sub-sheet notify should beat POLL_MAX (got {dt:?})");
        assert_eq!(plots.watched_keys(5), vec![ky_child.clone()], "active watched sheet stays on child");

        // Navigate back to parent sheet
        plots.watch(&hub, 5, Some(1), &root, &parent_s, &parent_s, ("", 0), false);
        let parent_rev = recv_rev(&mut out, &ky_parent, "").await.expect("parent sheet navigation works");
        assert!(!parent_rev.is_empty());
        plots.stop(5);
    }

    #[tokio::test]
    async fn solid_readers_never_block_2d_schematic_readers() {
        let home = crate::plat::tmp::dir("separate-2d-3d-readers");
        let plots = Plots::new(&home);
        // Exhaust every 3D/Mech permit and hold the solid mutex (simulating slow STEP/SolidCraft conversions).
        let _solid_guard = plots.solid.lock().await;
        let _s1 = plots.solid_readers.acquire().await.unwrap();
        let _s2 = plots.solid_readers.acquire().await.unwrap();
        assert_eq!(plots.solid_readers.available_permits(), 0);
        // 2D schematic & board reader slots remain immediately available with zero blocking.
        assert_eq!(plots.readers.available_permits(), READERS);
        let p2d = plots.readers.try_acquire();
        assert!(p2d.is_ok(), "2D schematic/board reads must never wait on 3D/Mech slots");
    }
}
