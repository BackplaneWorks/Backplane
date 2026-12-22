//! The viewer panel beside a thread, for the pages the GPUI desktop reads from `thread.viewer`: Board, Schematic and 3D,
//! with the plot itself riding its own channel (`kicad.watch`). Pure functions over the session and `State`. `None`: a case not ported (a project with several boards, a
//! version, a project home, a thread elsewhere). The Files tab is drawn here: the listing is read in-process (`files::dir`), not asked of the hub. Diff and Review are session/pages.rs's. Keys GPUI does not read (`hist`, `bg`, `look`...) keep the idle template.
use crate::{session::{pages, patch}, state::State};
use serde_json::{json, Value};

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn jstr(x: &str) -> String { serde_json::to_string(x).unwrap_or_else(|_| "\"\"".into()) }
fn circuit_source(path: &str) -> bool { path.ends_with(".tsx") || path.rsplit(['/', '\\']).next() == Some("circuit.json") }
fn drawing(kind: &str) -> bool { matches!(kind, "board" | "schematic" | "3d" | "split" | "mech") }

/// Mech's listing: every SolidCraft CAD/3D file under the root's source folders (`mech/`, `cad/`, `extra/`) and build folders
/// (`build/`, `out/`, `dist/`), as paths from the root, in the catalog's order: assemblies, sub-assemblies, parts, models, broken
/// designs, then exports and build outputs (solidcraft/catalog.rs reads each design's links to tell them apart).
pub fn mech_parts(root: &str) -> Vec<String> { crate::solidcraft::catalog::scan_arc(root).rels() }
fn stem(p: &str) -> String { let f = p.rsplit('/').next().unwrap_or(p); f.rsplit_once('.').map_or(f, |x| x.0).to_string() }
/// Mech.is_asm / Mech.default for a listing with no catalog (another machine's): an assembly by its name ("assembl" in it or ending "-asm"), else the first.
fn default_part(ps: &[String]) -> Option<&String> {
    ps.iter().find(|p| { let n = stem(p).to_ascii_lowercase(); n.contains("assembl") || n.ends_with("-asm") }).or_else(|| ps.first())
}
/// The project's own choice of the file Mech opens on (`.backplane.json` `"mech"`, a path from the root).
pub fn mech_primary(root: &str) -> String {
    if root.is_empty() { return String::new() }
    std::fs::read_to_string(format!("{root}/.backplane.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.get("mech").and_then(Value::as_str).map(str::to_string)).unwrap_or_default()
}
fn read_mech_manifest(root: &str, far: bool) -> Value {
    let manifest = std::path::Path::new(root).join(".backplane.json");
    (!far && !root.is_empty() && manifest.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() <= 8 << 20))
        .then(|| std::fs::read_to_string(manifest).ok())
        .flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_default()
}
fn manifest_stamp(root: &str) -> Option<(u64, i128)> {
    if root.is_empty() { return None }
    let m = std::fs::symlink_metadata(std::path::Path::new(root).join(".backplane.json")).ok()?;
    if !m.is_file() { return None }
    let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128);
    Some((m.len(), t))
}
fn mech_pick_with(c: &crate::solidcraft::catalog::Catalog, primary: &str, ps: &[String], chosen: &str) -> Option<String> {
    if let Some(p) = ps.iter().find(|p| p.as_str() == chosen) { return Some(p.clone()) }
    if let Some(p) = ps.iter().find(|p| !primary.is_empty() && p.as_str() == primary) { return Some(p.clone()) }
    if let Some(top) = c.default_rel("").filter(|r| c.get(r).is_some_and(|e| e.role == crate::solidcraft::catalog::Role::Assembly) && ps.contains(r)) { return Some(top) }
    use crate::solidcraft::catalog::Role;
    let own: Vec<String> = ps.iter().filter(|p| !matches!(c.get(p).map(|e| e.role), Some(Role::Export | Role::Variant | Role::Broken))).cloned().collect();
    default_part(&own).or_else(|| default_part(ps)).cloned()
}
/// The file on show here: the one chosen while the listing still has it; else the project's primary; else the top-level assembly the
/// catalog finds holding the most (from the designs' links); else a file named like an assembly, skipping exports, build outputs and
/// broken designs; else the first. Never a file the listing does not have.
pub fn mech_pick(root: &str, ps: &[String], chosen: &str) -> Option<String> {
    if let Some(p) = ps.iter().find(|p| p.as_str() == chosen) { return Some(p.clone()) }
    let c = crate::solidcraft::catalog::scan_arc(root);
    let primary = mech_primary(root);
    mech_pick_with(&c, &primary, ps, chosen)
}
fn mech_back_with(m: &mut Value, c: &crate::solidcraft::catalog::Catalog, ps: &[String], prev: &str) {
    if m["role"] != "broken" || prev.is_empty() || m["rel"] == prev || !ps.iter().any(|p| p == prev) { return }
    if c.get(prev).is_some_and(|e| e.role == crate::solidcraft::catalog::Role::Broken) { return }
    m["back"] = json!({"value": prev, "label": stem(prev)});
}
/// The part on show: the one chosen (`@mech.part:<thread>`) while the listing still has it, else the default.
/// The Mech page's picture of the project's CAD files (`viewer.mech`, and `mech.catalog` for Web and the phones): every file as a
/// row saying what it is in words and by icon (`role`, `kind`, `icon`, `group`, `note`), the groups in the picker's order (exports and
/// build outputs folded), and for the file on show its kind, the way down to it from its top-level assembly (`trail`), the files it
/// links (`links`, each `ok`, `stale` or `missing`) and the designs that use it (`usedBy`). A design that does not open says so in `err`
/// with the file and the reason. `single`: one file, so the picker has nothing to offer.
/// A design that does not open: the way back (`back`: the file shown before it, when that one is still listed and opens).
pub fn mech_back(m: &mut Value, root: &str, ps: &[String], prev: &str) {
    if m["role"] != "broken" || prev.is_empty() || m["rel"] == prev || !ps.iter().any(|p| p == prev) { return }
    let c = crate::solidcraft::catalog::scan_arc(root);
    mech_back_with(m, &c, ps, prev);
}
fn mech_json_with(root: &str, sel: &str, c: &crate::solidcraft::catalog::Catalog, config: &Value, ps: &[String], chosen: &str) -> Value {
    use crate::solidcraft::catalog::{self, Role};
    let primary_raw = config.get("mech").and_then(Value::as_str).unwrap_or("");
    let cur = mech_pick_with(c, primary_raw, ps, chosen);
    // The shelf is a projection of the catalog, never a new file source.
    // Unknown paths in a project manifest cannot add files or grant access.
    let extra: std::collections::HashSet<&str> = config["mechShow"].as_array().into_iter()
        .flatten().filter_map(Value::as_str).take(128).collect();
    let primary = config["mech"].as_str().filter(|v| ps.iter().any(|p| p == v));
    let assembly = |p:&str| c.get(p).is_some_and(|e| e.role == Role::Assembly);
    let fallback = if primary.is_none() && !ps.iter().any(|p| assembly(p)) {
        mech_pick_with(c, primary_raw, ps, "")
    } else { None };
    let row = |p: &str| -> Value {
        let mut r = match c.get(p) { Some(e) => catalog::entry_json(c, e), None => {
            let label = stem(p); json!({"value": p, "label": label, "file": crate::files::fm::last(p), "dir": p.rsplit_once('/').map_or("", |x| x.0), "role": "file", "kind": "File", "icon": "box", "group": "Files", "note": "", "error": "", "links": [], "usedBy": [], "exportOf": "", "instances": 0, "bytes": 0}) } };
        let o = r.as_object_mut().unwrap();
        o.insert("onShelf".into(), json!(assembly(p) || primary == Some(p) || extra.contains(p) || fallback.as_deref() == Some(p)));
        o.insert("on".into(), json!(cur.as_deref() == Some(p))); o.insert("folded".into(), json!(c.get(p).is_some_and(|e| e.role.folded())));
        o.insert("down".into(), json!(down_url(sel, p, false))); o.insert("downName".into(), json!(crate::files::fm::last(p)));
        r
    };
    // each part downloads as its file (files/share.rs streams `/files/get`, ranged, to a client on any machine)
    let chips: Vec<Value> = ps.iter().map(|p| row(p)).collect();
    let mut groups = catalog::groups_json(c);
    let unlisted = ps.iter().filter(|p| c.get(p).is_none()).count();
    if unlisted > 0 { groups.insert(0, json!({"label": "Files", "role": "file", "folded": false, "count": unlisted})); }
    let (say, note) = if root.is_empty() { ("Loading…", "") }
        else if sel.contains('~') && ps.is_empty() { ("No parts in its mech/ folder on that machine yet.", "") }
        else if ps.is_empty() { ("No mechanical parts in this project yet", "Ask an agent to model one, or add a STEP file to mech/.") }
        else { ("", "") };
    let e = cur.as_deref().and_then(|p| c.get(p));
    let named = |p: &str| { let r = c.get(p); json!({"value": p, "label": stem(p), "role": r.map_or("missing", |e| e.role.key()), "kind": r.map_or("Missing", |e| e.role.label()), "icon": r.map_or("circle-x", |e| e.role.icon())}) };
    let err = match e { Some(e) if e.role == Role::Broken => format!("Cannot open {}: {}", e.rel, e.error), _ => String::new() };
    json!({"say": say, "note": note, "parts": chips, "rel": cur.clone().unwrap_or_default(), "busy": false, "render": "Create renders", "err": err,
        "name": cur.as_deref().map(stem).unwrap_or_default(), "path": cur.as_deref().map(|p| abs_of(root, p)).unwrap_or_default(), "shots": [], "empty": "",
        "down": cur.as_deref().map(|p| down_url(sel, p, false)).unwrap_or_default(), "downName": cur.as_deref().map(crate::files::fm::last).unwrap_or_default(),
        "role": e.map_or("file", |e| e.role.key()), "kind": e.map_or("File", |e| e.role.label()), "icon": e.map_or("box", |e| e.role.icon()), "info": e.map(|e| e.note()).unwrap_or_default(),
        "trail": cur.as_deref().map(|p| c.trail(p).iter().map(|t| named(t)).collect::<Vec<_>>()).unwrap_or_default(),
        "links": e.map(|e| catalog::entry_json(c, e)["links"].clone()).unwrap_or(json!([])),
        "usedBy": e.map(|e| e.used_by.iter().map(|u| named(u)).collect::<Vec<_>>()).unwrap_or_default(),
        "exportOf": e.map(|e| e.export_of.clone()).unwrap_or_default(),
        "groups": groups, "summary": catalog::summary(c), "single": ps.len() == 1, "truncated": c.truncated})
}
pub fn mech_json(root: &str, sel: &str, ps: &[String], chosen: &str) -> Value {
    let far = sel.contains('~');
    let empty;
    let c_arc;
    let c: &crate::solidcraft::catalog::Catalog = if far {
        empty = crate::solidcraft::catalog::Catalog::default();
        &empty
    } else {
        c_arc = crate::solidcraft::catalog::scan_arc(root);
        &c_arc
    };
    let config = read_mech_manifest(root, far);
    mech_json_with(root, sel, c, &config, ps, chosen)
}
/// Deferred `shown.thread.viewer.mech` (and any `shown.thread.viewer.tiles.<id>.mech` sharing the
/// exact same value) held as an `Arc<Value>` with a monotonic ID so `present.timeline` avoids
/// deep-cloning 1,800+ CAD entries and `view.delta` skips unchanged `viewer.mech` in O(1).
#[derive(Clone, Debug)]
pub struct DeferredViewerMech {
    pub id: u64,
    pub value: std::sync::Arc<Value>,
    pub tile_ids: Vec<String>,
}

const MECH_CACHE_CAP: usize = 16;
static NEXT_MECH_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[derive(Clone, PartialEq, Eq)]
enum MechCacheKey {
    Local {
        cat_gen: u64,
        root: String,
        sel: String,
        chosen: String,
        prev: String,
        manifest: Option<(u64, i128)>,
        extra_chosen: bool,
    },
    Far {
        root: String,
        sel: String,
        ps: Vec<String>,
        chosen: String,
        prev: String,
    },
}

#[derive(Clone)]
struct CachedMech {
    key: MechCacheKey,
    mech_id: u64,
    want: String,
    rel: String,
    has_parts: bool,
    rel_in_parts: bool,
    value: std::sync::Arc<Value>,
}

fn mech_page_cache() -> &'static std::sync::Mutex<Vec<CachedMech>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<CachedMech>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

fn cached_mech_page(root: &str, sel: &str, chosen: &str, prev: &str) -> CachedMech {
    let far = sel.contains('~');
    let (key, cat_opt, far_ps) = if far {
        let ps = parts_of(root, sel, chosen);
        (
            MechCacheKey::Far {
                root: root.to_string(),
                sel: sel.to_string(),
                ps: ps.clone(),
                chosen: chosen.to_string(),
                prev: prev.to_string(),
            },
            None,
            Some(ps),
        )
    } else {
        let (cat_gen, cat) = crate::solidcraft::catalog::scan_arc_swr(root);
        let extra_chosen = !chosen.is_empty()
            && is_model(chosen)
            && cat.get(chosen).is_none()
            && std::path::Path::new(&abs_of(root, chosen)).is_file();
        (
            MechCacheKey::Local {
                cat_gen,
                root: root.to_string(),
                sel: sel.to_string(),
                chosen: chosen.to_string(),
                prev: prev.to_string(),
                manifest: manifest_stamp(root),
                extra_chosen,
            },
            Some(cat),
            None,
        )
    };
    {
        let mut g = mech_page_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = g.iter().position(|e| e.key == key) {
            if pos > 0 {
                let item = g.remove(pos);
                g.insert(0, item);
            }
            return g[0].clone();
        }
    }
    let empty;
    let (c, ps): (&crate::solidcraft::catalog::Catalog, Vec<String>) = if let Some(ref cat) = cat_opt {
        let mut ps = cat.rels();
        if matches!(key, MechCacheKey::Local { extra_chosen: true, .. }) {
            ps.insert(0, chosen.to_string());
        }
        (cat.as_ref(), ps)
    } else {
        empty = crate::solidcraft::catalog::Catalog::default();
        (&empty, far_ps.unwrap_or_default())
    };
    let config = read_mech_manifest(root, far);
    let primary_raw = config.get("mech").and_then(Value::as_str).unwrap_or("");
    let (want, _) = mech_want_with(root, c, primary_raw, &ps, chosen);
    let mut m = mech_json_with(root, sel, c, &config, &ps, chosen);
    mech_back_with(&mut m, c, &ps, prev);
    let rel = s(&m, "rel").to_string();
    let has_parts = !ps.is_empty();
    let rel_in_parts = !rel.is_empty() && ps.iter().any(|p| p == &rel);
    let mech_id = NEXT_MECH_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let built = CachedMech {
        key,
        mech_id,
        want,
        rel,
        has_parts,
        rel_in_parts,
        value: std::sync::Arc::new(m),
    };
    let mut g = mech_page_cache().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = g.iter().position(|e| e.key == built.key) {
        g.remove(pos);
    }
    g.insert(0, built.clone());
    if g.len() > MECH_CACHE_CAP {
        g.truncate(MECH_CACHE_CAP);
    }
    built
}
/// A model's path as Mech keeps it: from the root with `/` when it is under the root (either separator, as Windows writes it), else as given (absolute).
pub fn rel_in(root: &str, p: &str) -> String {
    if root.is_empty() { return p.to_string() }
    let (r, q) = (root.replace('\\', "/"), p.replace('\\', "/"));
    let r = r.trim_end_matches('/');
    let eq = |a: &str, b: &str| if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b };
    match q.get(..r.len()) { Some(head) if eq(head, r) && q[r.len()..].starts_with('/') => q[r.len() + 1..].to_string(), _ => p.to_string() }
}
/// A file Mech / SolidCraft draws: .step, .stp, .sc, .solidcraft, .iges, .igs, .stl, .3mf, .obj, .glb, any case.
pub fn is_model(p: &str) -> bool { crate::files::fm::is_cad(p) }
fn abs_of(root: &str, rel: &str) -> String { if crate::plat::fs::is_abs(rel) { rel.to_string() } else { format!("{root}/{rel}") } }
/// viewer_show's check before it answers (the client's `shown` decides the page from the same kind and path): why this cannot be shown, None
/// when it can. A model for Mech must be a CAD/3D file that is there; a kind the viewer has no page for is refused, never acknowledged
/// while another part is drawn. A relative path is from one of `roots` (the thread's design folder and its own).
pub fn show_refusal(kind: &str, path: &str, roots: &[String]) -> Option<String> {
    let l = path.to_ascii_lowercase();
    let there = || if crate::plat::fs::is_abs(path) { std::path::Path::new(path).is_file() } else { roots.iter().any(|r| !r.is_empty() && std::path::Path::new(r).join(path).is_file()) };
    match kind {
        "mech" if path.is_empty() => None,
        "mech" | "3d" if is_model(path) => (!there()).then(|| format!("no such file: {path} (Mech shows a CAD or 3D model file that exists)")),
        "mech" => Some(format!("Mech shows CAD/3D files (.step, .stp, .sc, .solidcraft, .iges, .stl, .3mf, .obj, .glb), not {path}")),
        "board" | "pcb" | "schematic" | "sch" | "3d" | "split" | "browser" | "files" | "review" | "gerbers" => None,
        "" if is_model(path) => (!there()).then(|| format!("no such file: {path}")),
        "" if circuit_source(&l) || l.ends_with(".kicad_pcb") || l.ends_with(".kicad_sch") || l.ends_with(".pcbdoc") || l.ends_with(".schdoc") => None,
        "" => Some(format!("the viewer has no page for {path}: give a kind (board, schematic, 3d, mech, files) or a .kicad_pcb, .kicad_sch, .sc, .step or .glb")),
        k => Some(format!("unknown viewer kind {k:?} (board, schematic, 3d, mech, split, files, review)")),
    }
}
/// The source a Mech page asks the hub for: the part as a 3D model ("" with no part).
/// A project's parts: listed from its folder here; a project on another machine from that machine's listing of its `mech/` (net/farfiles.rs:
/// the first draw has none yet, the next has them), with the part an agent showed kept even before then. Here too a model asked for
/// outside `mech/` (a board's GLB in build/, a vendor STEP anywhere) is kept first while it is there: viewer_show shows what it names (issue 1102).
pub fn parts_of(root: &str, sel: &str, chosen: &str) -> Vec<String> {
    if !sel.contains('~') {
        let mut ps = mech_parts(root);
        if !chosen.is_empty() && is_model(chosen) && !ps.iter().any(|p| p == chosen) && std::path::Path::new(&abs_of(root, chosen)).is_file() { ps.insert(0, chosen.to_string()) }
        return ps
    }
    let mut ps = match crate::net::farfiles::listing(sel, "mech") { Some(Ok(t)) => parts_in_listing(&t), _ => vec![] };
    if !chosen.is_empty() && !ps.iter().any(|p| p == chosen) { ps.insert(0, chosen.to_string()) }
    ps
}
/// The models in a `files::dir::list` listing of `mech/` (its files, not its folders), as `mech/<name>`, in byte order.
fn parts_in_listing(t: &str) -> Vec<String> {
    let mut v: Vec<String> = t.lines().filter_map(|l| { let mut it = l.splitn(3, '\t'); let (k, _, n) = (it.next()?, it.next()?, it.next()?);
        (k != "d" && !n.starts_with('.') && is_model(n)).then(|| format!("mech/{n}")) }).collect();
    v.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes())); v
}
fn mech_want_with(root: &str, c: &crate::solidcraft::catalog::Catalog, primary: &str, ps: &[String], chosen: &str) -> (String, String) {
    match mech_pick_with(c, primary, ps, chosen) { Some(p) if !root.is_empty() => { let a = abs_of(root, &p); (format!("2|{root}|{a}"), a) }, _ => (String::new(), String::new()) }
}
fn mech_want(root: &str, ps: &[String], chosen: &str) -> (String, String) {
    match mech_pick(root, ps, chosen) { Some(p) if !root.is_empty() => { let a = abs_of(root, &p); (format!("2|{root}|{a}"), a) }, _ => (String::new(), String::new()) }
}
/// a kind this panel can show: a drawing, or the Browser (the page rides the browser helper, not `kicad.watch`)
fn shows(kind: &str) -> bool { drawing(kind) || kind == "browser" || files_kind(kind) }
/// The Files tab and what it opened: the folder, or an image, a PDF or a text note
fn files_kind(kind: &str) -> bool { matches!(kind, "files" | "image" | "pdf" | "text") }

/// Ui.root: the thread's worktree, else its project's folder; a hardware project's design is
/// always shown from its main checkout (kicad/canonical.rs `design_root`), whichever worktree the thread has
/// The tab the rail's Review opens on: Checks while its badge counts failing checks (the press follows the signal), else the tab
/// it was left on (`@rp.last`, session/pages.rs), else the BOM.
fn review_page(session: &Value, sel: &str, root: &str) -> &'static str {
    if !sel.contains('~') && cached_resolve_pro(root).is_some_and(|pro| crate::files::kicad::checkrun::open_findings_for_pro(&pro).0 > 0) {
        return "checks";
    }
    review_tab(s(&session["drafts"], &format!("@rp.last:{sel}")))
}
fn review_tab(last: &str) -> &'static str { match last { "checks" => "checks", "comments" => "comments", "release" => "release", _ => "bom" } }
pub(super) fn root_of(st: &State, sel: &str) -> String {
    let Some(t) = st.threads.get(sel) else { return String::new() };
    if !t.worktree.is_empty() { return crate::files::kicad::canonical::design_root(&t.worktree) }
    st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default()
}
/// View.key: the source a plot carries ("" with no root or no drawing kind)
fn key(kind: &str, root: &str) -> String {
    if root.is_empty() { return String::new() }
    match kind { "board" => format!("0|{root}|"), "board-net" => format!("5|{root}|"), "schematic" => format!("1|{root}|"), "3d" => format!("2|{root}|"), "split" => format!("split|{root}|"), _ => String::new() }
}
fn board_watch_kind(d: &Value, gerbers: bool) -> &'static str {
    if !gerbers && s(d, "@view.netcolor") == "1" { "board-net" } else { "board" }
}

/// A pure case this port draws: no hierarchy of boards, no history, no Review page behind it (a file opened from the Files tab is `@view.file`)
fn simple(st: &State, session: &Value, sel: &str) -> bool {
    let (d, info) = (&session["drafts"], &session["info"]);
    // (Diff and Review, which pages.rs draws, may be on show: a drawing or a close puts them away)
    let own = !pages::kind_of(session, sel).is_empty();
    !sel.is_empty() && !sel.starts_with("project-home-") && !sel.starts_with('@') && st.threads.contains_key(sel)
        && s(d, "@view.bare").is_empty()
        && (own || (s(info, &format!("view.path:{sel}")).is_empty() && s(info, &format!("view.kind:{sel}")).is_empty()))
}

pub struct ViewOut {
    /// the session patch (drafts, rid)
    pub patch: Value,
    /// the commands before the project card's look (`kicad.watch`)
    pub before: Vec<Value>,
    /// the project's boards are asked for after it (`boards.list`) when the viewer opens on a drawing from anything else
    pub boards_look: bool,
}

/// The board the person picked in the Boards menu (`@view.board:<thread>`, a path from the project's folder), kept across Board, Schematic, 3D and Split and
/// across closing the viewer (0.14 kept the board picked, Bd.id): "" for the project's own. A path that leaves the folder is no choice.
fn chosen_board(d: &Value, sel: &str, root: &str) -> String {
    let b = viewer_identity::relative(root, s(d, &format!("@view.board:{sel}"))).unwrap_or_default();
    if b.is_empty() || b.contains("..") || b.starts_with('/') || !(b.ends_with(".kicad_pcb") || b.to_ascii_lowercase().ends_with(".pcbdoc")) { String::new() } else { b.to_string() }
}
fn schematic_for_board(board: &str) -> String {
    board.strip_suffix(".kicad_pcb").map(|stem| format!("{stem}.kicad_sch")).unwrap_or_default()
}

/// The file a page of `kind` shows for the board `rel` (its schematic beside it on the Schematic page); "" for none.
fn board_file(kind: &str, root: &str, rel: &str) -> String {
    if rel.is_empty() || root.is_empty() { return String::new() }
    let abs = format!("{root}/{rel}");
    match kind { "schematic" => schematic_for_board(&abs), "board" | "3d" | "split" => abs, _ => String::new() }
}
/// The root schematic for a `kicad.watch` `tree` field: the selected non-default board's schematic when one is picked,
/// else the owning top-level schematic of `file` when it belongs to another board's hierarchy ("" for the project's default board).
fn watch_tree(kind: &str, root: &str, chosen: &str, file: &str, linked: bool) -> String {
    if !matches!(kind, "schematic" | "split") { return String::new() }
    if !chosen.is_empty() { return board_file("schematic", root, chosen) }
    if !linked && !file.is_empty() {
        let mut rel = super::layout::sanitize_rel(root, file);
        if rel.is_empty() {
            if let Ok(canon) = std::fs::canonicalize(root) {
                let s = canon.to_string_lossy();
                let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
                rel = super::layout::sanitize_rel(clean, file);
            }
        }
        return owning_top(root, &rel);
    }
    String::new()
}

/// Minimum interval (ms) between accepted `"retry"` actions in one session (1 s spam guard).
pub const RETRY_COOLDOWN_MS: u64 = 1000;
/// Pure spam guard: whether a `"retry"` at `now_ms` is allowed given the session's last retry timestamp (`@view.retry.at`).
pub fn retry_allowed(last_ms: u64, now_ms: u64) -> bool {
    now_ms == 0 || last_ms == 0 || now_ms.saturating_sub(last_ms) >= RETRY_COOLDOWN_MS
}

/// The `view` action for a drawing kind, or "" to close (the phones' idempotent `view`).
/// `"retry"` re-sends the current page's complete `kicad.watch` with `force: true` (including Split's board/sheet and a far thread's `on`), rate-limited to once per second per session.
pub fn view_action(st: &State, hub: &str, session: &Value, kind: &str) -> Option<ViewOut> {
    prof!("present.viewer.action");
    view_action_at(st, hub, session, kind, 0)
}
pub fn view_action_at(st: &State, hub: &str, session: &Value, kind: &str, now_ms: u64) -> Option<ViewOut> {
    match view_action_for(st, hub, session, None, "en", kind, now_ms)? {
        LayoutOut::Ok(o) => Some(o),
        LayoutOut::Refused { .. } => None,
    }
}
/// Session-aware `view` action (rail press, close, Split, retry) applying the hub's KiCad guard
/// on every mutation path and returning localized catalog refusals when blocked.
pub fn view_action_for(
    st: &State,
    hub: &str,
    session: &Value,
    client_id: Option<u64>,
    locale: &str,
    kind: &str,
    now_ms: u64,
) -> Option<LayoutOut> {
    let sel = s(session, "sel");
    let d = &session["drafts"];
    let force_retry = kind == "retry";
    let stored = parse_stored_layout(d, sel);
    // Retry on a stored versioned/unresolved focused tile MUST go through commit_layout's version
    // resolver — NEVER fall through to main's live board/schematic watch path.
    if force_retry {
        if let Some(cur_layout) = &stored {
            if cur_layout.tiles().len() >= 2 || cur_layout.focus.as_deref().and_then(|id| cur_layout.tile(id)).is_some_and(is_tile_versioned) {
                let last_ms: u64 = s(d, "@view.retry.at").parse().unwrap_or(0);
                if !retry_allowed(last_ms, now_ms) {
                    return Some(LayoutOut::Ok(ViewOut { patch: json!({}), before: vec![], boards_look: false }));
                }
                let linked = sel.contains('~');
                let eff_root = if linked {
                    st.threads.get(sel).map(|t| if !t.worktree.is_empty() { t.worktree.clone() } else { st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default() }).unwrap_or_default()
                } else {
                    root_of(st, sel)
                };
                let mut vo = commit_layout_force(st, hub, session, sel, &eff_root, cur_layout, false, true, client_id.unwrap_or(0));
                if now_ms > 0 {
                    if let Some(dm) = vo.patch["drafts"].as_object_mut() {
                        dm.insert("@view.retry.at".into(), json!(now_ms.to_string()));
                    }
                }
                return Some(LayoutOut::Ok(vo));
            }
        }
    }
    let raw_value = kind;
    // "retry": re-watch whatever page is currently open through the same presenter path
    let (kind, part) = if force_retry {
        if !simple(st, session, sel) { return None }
        let cur = s(d, &format!("@view:{sel}"));
        if cur.is_empty() { return Some(LayoutOut::Ok(ViewOut { patch: json!({}), before: vec![], boards_look: false })) }
        if cur == "board" && s(d, &format!("@view.gerbers:{sel}")) == "1" {
            let f = s(d, &format!("@view.file:{sel}"));
            if f.starts_with(crate::files::kicad::gerber::CMP) || f.starts_with("noboard\n") { ("gerbers", "board") } else { ("gerbers", "") }
        } else { (cur, "") }
    } else {
        // "mech\t<part>": an agent's viewer_show of a model opens Mech on that part (a path from the project's root, or absolute under it)
        kind.split_once('\t').unwrap_or((kind, ""))
    };
    // Gerbers: the Board page drawing the project's fab output (its newest set under mfg/: kicad/gerber), the page marked as theirs
    let gerbers = kind == "gerbers";
    // "gerbers\tboard": the set on show compared with its board (kicad/gerber/compare.rs); "gerbers\t" (or none) the set alone
    let gerbers_vs_board = gerbers && part == "board";
    let kind = if gerbers { "board" } else { kind };
    if !(shows(kind) || kind.is_empty() || kind == "review") { return None }

    let linked = sel.contains('~');
    let eff_root = if linked {
        st.threads.get(sel).map(|t| if !t.worktree.is_empty() { t.worktree.clone() } else { st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default() }).unwrap_or_default()
    } else {
        root_of(st, sel)
    };
    // Multi-tile / versioned stored layout mode: guard ALL transitions (including kind == "split")
    // by the hub's KiCad runtime before any mutation or fallback.
    if !force_retry {
        if let Some(cur_layout) = &stored {
            let picked_abs = board_file("board", &eff_root, &chosen_board(d, sel, &eff_root));
            let guard = hub_kicad_guard(cur_layout, &eff_root, &picked_abs, client_id, None, None, linked);
            let locked_ref = guard.locked.as_deref();
            if kind == "split" {
                if locked_ref.is_some() {
                    let r = super::layout::Refusal::Locked;
                    return Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) });
                }
                // Unlocked Split press from a stored layout falls through to main's Split writer and clears `@view.layout:<sel>`.
            } else {
                let next_res = if kind.is_empty() {
                    let fid = cur_layout.focus.as_deref().unwrap_or("");
                    super::layout::close(cur_layout, fid, locked_ref)
                } else {
                    let target_kind = if gerbers {
                        super::layout::PageKind::Gerbers
                    } else {
                        super::layout::PageKind::from_page_str(kind).unwrap_or(super::layout::PageKind::Board)
                    };
                    let src = if !part.is_empty() && !gerbers_vs_board {
                        super::layout::sanitize_rel(&eff_root, part)
                    } else {
                        String::new()
                    };
                    if !part.is_empty() && !gerbers_vs_board {
                        super::layout::viewer_show(cur_layout, target_kind, src, locked_ref)
                    } else {
                        super::layout::rail_press(cur_layout, target_kind, src, |_| true, locked_ref)
                    }
                };
                return Some(match next_res {
                    Err(r) => LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) },
                    Ok(next_layout) => commit_checked(st, hub, session, sel, &eff_root, &next_layout, false, client_id.unwrap_or(0), locale),
                });
            }
        } else if client_id.is_some() {
            // Single-tile / legacy mode: check hub KiCad guard only when a holder's dialog locks the open tile,
            // establishing that any allowed same-kind press preserves the locked tile's content.
            let open = legacy_open(session, sel);
            if !open.is_empty() {
                let picked_board = chosen_board(d, sel, &eff_root);
                let cur_derived = super::layout::derive_layout(&super::layout::DeriveInput {
                    root: &eff_root, open, diff_on: pages::diff_on(session, sel),
                    gerbers: s(d, &format!("@view.gerbers:{sel}")) == "1",
                    file: s(d, &format!("@view.file:{sel}")), sheet: s(d, &format!("@view.sheet:{sel}")),
                    picked_board: &picked_board, ..Default::default()
                });
                let picked_abs = board_file("board", &eff_root, &picked_board);
                let guard = hub_kicad_guard(&cur_derived, &eff_root, &picked_abs, client_id, None, None, linked);
                if let Some(lid) = guard.locked.as_deref() {
                    if let Some(locked_tile) = cur_derived.tile(lid) {
                        let target_kind = if kind.is_empty() { None } else if gerbers { Some(super::layout::PageKind::Gerbers) } else { super::layout::PageKind::from_page_str(kind) };
                        let preserves_content = cur_derived.tiles().len() == 1
                            && Some(locked_tile.kind) == target_kind
                            && kind != "split"
                            && part.is_empty()
                            && locked_tile.version.is_none()
                            && locked_tile.overlay.is_none();
                        if !preserves_content {
                            let r = super::layout::Refusal::Locked;
                            return Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) });
                        }
                    }
                }
            }
        }
    }

    let mut vo = legacy_view_inner(st, hub, session, raw_value, now_ms, false)?;
    if !force_retry && stored.is_some() {
        if let Some(dm) = vo.patch["drafts"].as_object_mut() {
            dm.insert(format!("@view.layout:{sel}"), json!(""));
        }
    }
    Some(LayoutOut::Ok(vo))
}

/// Main's exact legacy single-page / idle / Split `view` writer, shared by `view_action_for` (when no
/// stored layout exists) and `commit_layout` (when leaving multi-tile mode down to 0 or 1 tile).
fn legacy_view_inner(st: &State, hub: &str, session: &Value, kind: &str, now_ms: u64, no_files_toggle: bool) -> Option<ViewOut> {
    let sel = s(session, "sel");
    let d = &session["drafts"];
    let force_retry = kind == "retry";
    // RESUME (selection_watch): the page on show watched again as Retry builds it (its board, sheet, Gerbers set, far `on`), but only when that is not
    // what the connection watches already, never forced (the hub's kept plot is sent, not re-read) and never rate-limited
    let again = force_retry || kind == RESUME;
    let (kind, part) = if again {
        if !simple(st, session, sel) { return None }
        let cur = s(d, &format!("@view:{sel}"));
        if cur.is_empty() { return Some(ViewOut { patch: json!({}), before: vec![], boards_look: false }) }
        if cur == "board" && s(d, &format!("@view.gerbers:{sel}")) == "1" {
            let f = s(d, &format!("@view.file:{sel}"));
            if f.starts_with(crate::files::kicad::gerber::CMP) || f.starts_with("noboard\n") { ("gerbers", "board") } else { ("gerbers", "") }
        } else { (cur, "") }
    } else {
        kind.split_once('\t').unwrap_or((kind, ""))
    };
    let gerbers = kind == "gerbers";
    let gerbers_vs_board = gerbers && part == "board";
    let kind = if gerbers { "board" } else { kind };
    if !(shows(kind) || kind.is_empty() || kind == "review") { return None }
    if kind == "review" {
        if sel.is_empty() || sel.contains('~') || sel.starts_with("project-home-") || sel.starts_with('@') || !st.threads.contains_key(sel) || !s(&session["drafts"], &format!("@view.file:{sel}")).is_empty() { return None }
        let root = root_of(st, sel);
        let (patch, before) = pages::open_review(session, hub, sel, review_page(session, sel, &root), has_management(&root));
        return Some(ViewOut { patch, before, boards_look: false });
    }
    if !simple(st, session, sel) { return None }
    let prev = s(d, &format!("@view:{sel}"));
    if !(prev.is_empty() || shows(prev)) { return None }
    // Files pressed while the Files tab is on show closes it (every other press opens its kind, and "" closes): the hub decides, never the button
    let kind = if !again && !no_files_toggle && kind == "files" && files_kind(prev) { "" } else { kind };
    let root = root_of(st, sel);
    // what the hub is asked to watch: the kind and path View.ask sends (Mech's part is a 3D model; a split watches three sources)
    // Mech opened from the rail (no part named) shows the part chosen last in this thread, as it was left
    let kept_part = s(d, &format!("@mech.part:{sel}")).to_string();
    let part = if kind == "mech" && part.is_empty() { kept_part.as_str() } else { part };
    let kept_sheet = if again { s(d, &format!("@view.sheet:{sel}")).to_string() } else { String::new() };
    // (a board picked in the Boards menu stays the one shown on Board, Schematic, 3D and Split: its file is the source)
    let chosen = chosen_board(d, sel, &root);
    let mut gerbers_no_board = false;
    let picked = if gerbers {
        use crate::files::kicad::gerber as g;
        // the set on show (a set or a file opened from Files), else the project's newest; none yet opens the empty Gerbers page instead of refusing the press
        let shown = s(d, &format!("@view.file:{sel}"));
        let shown_set = shown.strip_prefix("noboard\n").unwrap_or(shown);
        let set = if s(d, &format!("@view.gerbers:{sel}")) == "1" && !shown_set.is_empty() { Some(g::set_of(shown_set).to_string()) } else { g::default_set(std::path::Path::new(&root)).map(|p| p.to_string_lossy().into_owned()) };
        match set {
            Some(set) if gerbers_vs_board => match g::board_for_watch(std::path::Path::new(&set), std::path::Path::new(&root)) {
                Some(b) => g::cmp_path(&set, &b.to_string_lossy()),
                None => { gerbers_no_board = true; format!("noboard\n{set}") }
            },
            Some(set) => set,
            None => String::new(),
        }
    }
        else if matches!(kind, "board" | "schematic" | "3d" | "split") { board_file(kind, &root, &chosen) } else { String::new() };
    let (want, wkind, wpath, board) = if kind == "mech" { let part = rel_in(&root, part); let ps = parts_of(&root, sel, &part); let (w, a) = mech_want(&root, &ps, &part); let k = if w.is_empty() { "" } else { "3d" }; (w, k.to_string(), a, String::new()) }
        else if gerbers && (picked.is_empty() || gerbers_no_board) { (String::new(), String::new(), String::new(), String::new()) }
        else { let wk = if kind == "board" && !gerbers { board_watch_kind(d, false) } else { kind };
            let base = key(wk, &root);
            // (Split watches its three sources from the board: the path stays its schematic's sheet, "" the root)
            if kind == "split" {
                let want = if base.is_empty() { base } else if kept_sheet.is_empty() { format!("{base}{picked}") } else { format!("{base}{picked}|{kept_sheet}") };
                (want, kind.to_string(), kept_sheet.clone(), picked.clone())
            } else {
                let p = if kind == "schematic" && !kept_sheet.is_empty() { kept_sheet.clone() } else { picked.clone() };
                let want = if base.is_empty() { base } else { format!("{base}{p}") };
                (want, wk.to_string(), p, String::new())
            }
        };
    if force_retry {
        let last_ms: u64 = s(d, "@view.retry.at").parse().unwrap_or(0);
        if !retry_allowed(last_ms, now_ms) {
            return Some(ViewOut { patch: json!({}), before: vec![], boards_look: false });
        }
    }
    let at = s(d, "@view.at");
    let mut rid = session["rid"].as_u64().unwrap_or(0);
    let mut before = Vec::new();
    let mut drafts = serde_json::Map::new();
    drafts.insert(format!("@view.file:{sel}"), json!(if kind == "split" { "" } else { picked.as_str() })); drafts.insert(format!("@view:{sel}"), json!(kind));
    drafts.insert(format!("@view.gerbers:{sel}"), json!(if gerbers { "1" } else { "" }));
    // vs board starts on one layer's differences (F.Cu, the others dimmed) unless a layer is already in focus: the list picks another
    if gerbers_vs_board && !gerbers_no_board && !Focus::read(s(d, "@view.focus.board")).on() { drafts.insert("@view.focus.board".into(), json!(Focus { active: 12, mode: 1 }.show())); }
    if !again { drafts.insert(format!("@view.sheet:{sel}"), json!("")); }
    if kind == "mech" { drafts.insert(format!("@mech.part:{sel}"), json!(rel_in(&root, part))); } // another page leaves Mech's choice as it is
    for k in ["@pick", "@card", "@pick.rid"] { drafts.insert(k.into(), json!("")); }
    if want != at || (force_retry && !want.is_empty()) {
        // View.ask: the kind, the root, the path ("" for the project's own file) and the board tree ("")
        // a thread of another machine (`<link>~<id>`, drawn from that machine's mirror: its root is a folder over there): the watch goes to it (`on`)
        let on = if sel.contains('~') { format!(",\"on\":{}", jstr(sel.split('~').next().unwrap_or(""))) } else { String::new() };
        let bd = if board.is_empty() { String::new() } else { format!(",\"board\":{}", jstr(&board)) };
        let fc = if force_retry { ",\"force\":true" } else { "" };
        let tree = if want.is_empty() { String::new() } else { watch_tree(&wkind, &root, &chosen, &wpath, sel.contains('~')) };
        let p = format!("{{\"kind\":{},\"root\":{},\"path\":{},\"tree\":{}{bd}{on}{fc}}}", jstr(if want.is_empty() { "" } else { &wkind }), jstr(&root), jstr(&wpath), jstr(&tree));
        before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
        rid += 1; drafts.insert("@view.at".into(), json!(want));
        if force_retry && now_ms > 0 { drafts.insert("@view.retry.at".into(), json!(now_ms.to_string())); }
    }
    let mut out = json!({"rid": rid, "drafts": drafts});
    patch::merge(&mut out, &pages::leave(session, sel));
    Some(ViewOut { patch: out, before, boards_look: !again && drawing(kind) && kind != "mech" && !drawing(prev) })
}

/// The `kind` legacy_view_inner takes for selection_watch (never a kind a client can send: it starts with a control character).
const RESUME: &str = "\u{1}resume";
/// A thread selected (not the one this session drew last) whose page on show is a single drawing (Board, Schematic, 3D, Split, Mech, Gerbers): its watch,
/// when the connection watches anything else. The connection holds ONE watch, the last thread's; without this the page waited for a frame that was
/// never asked for ("Loading the schematic…", then Retry) or drew the last thread's source when the two shared a key. A stored layout of several
/// tiles is `selection_set`'s; a versioned tile, Diff or Review on show, or a page that is not a drawing sends nothing. None: nothing to send.
pub fn selection_watch(st: &State, hub: &str, session: &Value) -> Option<ViewOut> {
    let sel = s(session, "sel");
    if sel.is_empty() || !drawing(s(&session["drafts"], &format!("@view:{sel}"))) { return None }
    if !pages::kind_of(session, sel).is_empty() || pages::diff_on(session, sel) { return None }
    if parse_stored_layout(&session["drafts"], sel).is_some_and(|l| l.tiles().len() >= 2 || l.focus.as_deref().and_then(|id| l.tile(id)).is_some_and(is_tile_versioned)) { return None }
    let o = legacy_view_inner(st, hub, session, RESUME, 0, false)?;
    (!o.before.is_empty()).then_some(o)
}

/// Where the hub keeps a board's probe (0.14's Probe.key "probe:<root>|<board>"): the board picked, else the project's own; the same for every page of it.
fn probe_key(session: &Value, sel: &str, root: &str) -> String {
    let b = chosen_board(&session["drafts"], sel, root);
    let b = if b.is_empty() { s(&session["info"], &format!("fab.board:{sel}")).to_string() } else { b };
    format!("probe:{root}|{b}")
}
/// The probe kept for the board on show ("" none): the tapped piece as kicad.info's text ("title;k=v;...").
fn probe_of(st: &State, session: &Value, sel: &str, root: &str) -> String { st.settings.get(&probe_key(session, sel, root)).cloned().unwrap_or_default() }
/// `view-probe <info>`: a piece tapped on any page (or "" for none): kept as the hub's setting for this board, so Board, Schematic, Split and every
/// opening (and the phones) light it again. Only a clear is accepted off a drawing page. Probe text is one line, at most 2000 bytes.
pub fn probe_action(st: &State, hub: &str, session: &Value, value: &str) -> Option<Vec<Value>> {
    let sel = s(session, "sel");
    if !simple(st, session, sel) { return None }
    if !value.is_empty() && !matches!(s(&session["drafts"], &format!("@view:{sel}")), "board" | "schematic" | "3d" | "split") { return None }
    if value.len() > 2000 || value.contains('\n') { return None }
    let root = root_of(st, sel); if root.is_empty() { return None }
    let key = probe_key(session, sel, &root);
    if st.settings.get(&key).map(String::as_str).unwrap_or("") == value { return Some(vec![]) }
    let rid = session["rid"].as_u64().unwrap_or(0);
    Some(vec![json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "setting.set", "p": {"key": key, "value": value}}).to_string()})])
}

/// When an empty Gerbers page is open and fab files appear on disk, start its `kicad.watch` from the presenter and record `@view.at` so closing always stops it.
pub fn sync_gerbers(st: &State, hub: &str, session: &mut Value, cmds: &mut Vec<Value>) {
    let sel = s(session, "sel").to_string();
    if sel.is_empty() || sel.contains('~') { return }
    let d = &session["drafts"];
    if s(d, &format!("@view:{sel}")) != "board" || s(d, &format!("@view.gerbers:{sel}")) != "1" || !s(d, &format!("@view.file:{sel}")).is_empty() { return }
    let root = root_of(st, &sel);
    if root.is_empty() { return }
    let Some(set) = crate::files::kicad::gerber::default_set(std::path::Path::new(&root)) else { return };
    let set_s = set.to_string_lossy().into_owned();
    let want = format!("{}{set_s}", key("board", &root));
    let at = s(d, "@view.at").to_string();
    if let Some(m) = session["drafts"].as_object_mut() { m.insert(format!("@view.file:{sel}"), json!(set_s)); }
    if want != at {
        let rid = session["rid"].as_u64().unwrap_or(0);
        let p = format!("{{\"kind\":\"board\",\"root\":{},\"path\":{},\"tree\":\"\"}}", jstr(&root), jstr(&set_s));
        cmds.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
        session["rid"] = json!(rid + 1);
        if let Some(m) = session["drafts"].as_object_mut() { m.insert("@view.at".into(), json!(want)); }
    }
}

/// Settings opened: the viewer beside the thread shuts (0.14's Settings.viewer.shut), its watch stopped, Diff or Review put away; the board picked stays.
/// The patch and the commands; an empty patch with nothing open.
pub fn shut(hub: &str, session: &Value) -> (Value, Vec<Value>) {
    let sel = s(session, "sel"); let d = &session["drafts"];
    if sel.is_empty() { return (json!({}), vec![]) }
    let mut out = json!({});
    if !s(d, &format!("@view:{sel}")).is_empty() {
        let mut drafts = serde_json::Map::new();
        // what was open, so closing Settings brings it back (`reopen`): this thread, its page kind, its file and sheet
        drafts.insert("@view.was".into(), json!(format!("{sel}\u{1f}{}", s(d, &format!("@view:{sel}")))));
        drafts.insert("@view.was.file".into(), json!(s(d, &format!("@view.file:{sel}"))));
        drafts.insert("@view.was.sheet".into(), json!(s(d, &format!("@view.sheet:{sel}"))));
        for k in ["@view", "@view.file", "@view.sheet"] { drafts.insert(format!("{k}:{sel}"), json!("")); }
        for k in ["@pick", "@card", "@pick.rid"] { drafts.insert(k.into(), json!("")); }
        out = json!({"drafts": drafts});
    }
    let mut before = vec![];
    if !s(d, "@view.at").is_empty() {
        let rid = session["rid"].as_u64().unwrap_or(0);
        before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{{\"kind\":\"\",\"root\":\"\",\"path\":\"\",\"tree\":\"\"}}}}")}));
        patch::merge(&mut out, &json!({"rid": rid + 1, "drafts": {"@view.at": ""}}));
    }
    patch::merge(&mut out, &pages::leave(session, sel));
    (out, before)
}

/// Settings just closed: the viewer page its opening shut (`shut`'s `@view.was`) opens again as a rail press would, if the same thread is on
/// show and nothing was opened beside it meanwhile. The `@view.was*` drafts are cleared either way. None when there is nothing to bring back.
pub fn reopen(st: &State, hub: &str, session: &Value) -> Option<ViewOut> {
    let d = &session["drafts"];
    let was = s(d, "@view.was"); if was.is_empty() { return None }
    let clear = json!({"drafts": {"@view.was": "", "@view.was.file": "", "@view.was.sheet": ""}});
    let sel = s(session, "sel");
    let (th, kind) = was.split_once('\u{1f}').unwrap_or(("", ""));
    if th != sel || kind.is_empty() || !s(d, &format!("@view:{sel}")).is_empty() { return Some(ViewOut { patch: clear.clone(), before: vec![], boards_look: false }) }
    let mut s1 = session.clone();
    crate::session::patch::merge(&mut s1, &json!({"drafts": {format!("@view.file:{sel}"): s(d, "@view.was.file"), format!("@view.sheet:{sel}"): s(d, "@view.was.sheet")}}));
    let Some(mut o) = view_action(st, hub, &s1, kind) else { return Some(ViewOut { patch: clear.clone(), before: vec![], boards_look: false }) };
    let mut p = json!({"drafts": {format!("@view.file:{sel}"): s(d, "@view.was.file"), format!("@view.sheet:{sel}"): s(d, "@view.was.sheet")}});
    crate::session::patch::merge(&mut p, &o.patch); crate::session::patch::merge(&mut p, &clear); o.patch = p;
    Some(o)
}

/// The Board, Schematic or 3D page on show was watched from a folder that is no longer the thread's (`@view.at`'s root against `root_of`):
/// the watch again, as the page's Retry sends it, so the page is drawn from where it is shown now. A project becomes hardware under an open
/// page (its first `.kicad_pro`), and `design_root` then shows it from the main checkout instead of the thread's worktree: the page's key
/// moved to the main folder, no watch was sent for it, and the page said "Loading the board…" for ever (Windows QA F2, 0.17). Once: the
/// retry's watch writes the new key to `@view.at`. None when nothing moved (every other picture), on a far thread (its root is the
/// owner's), and on Gerbers, Split and Mech, whose watches are not keyed `<kind>|<root>|`.
pub fn rewatch_moved(st: &State, hub: &str, session: &Value) -> Option<ViewOut> {
    let sel = s(session, "sel");
    if sel.is_empty() || sel.contains('~') { return None }
    let d = &session["drafts"];
    let digit = match s(d, &format!("@view:{sel}")) { "board" => "0", "schematic" => "1", "3d" => "2", _ => return None };
    if s(d, &format!("@view.gerbers:{sel}")) == "1" { return None }
    let mut at = s(d, "@view.at").splitn(3, '|');
    let (Some(k), Some(was)) = (at.next(), at.next()) else { return None };
    if k != digit || was.is_empty() { return None }
    let root = root_of(st, sel);
    if !moved_root(was, &root) { return None }
    view_action(st, hub, session, "retry")
}
/// Whether a page watched from `was` is now shown from `now`: another folder, however its separators are written.
pub fn moved_root(was: &str, now: &str) -> bool {
    let n = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_string();
    !now.is_empty() && n(was) != n(now)
}

/// The project's boards as the Boards menu lists them (View.board.rows): two or more, the one on show marked, the project's own marked as the default. None for one board or none.
fn boards_menu(session: &Value, sel: &str, root: &str) -> Option<Value> {
    let list: Vec<&str> = s(&session["info"], &format!("fab.boards:{sel}")).lines().filter(|l| !l.trim().is_empty()).collect();
    if list.len() < 2 { return None }
    let own = s(&session["info"], &format!("fab.board:{sel}"));
    let chosen = chosen_board(&session["drafts"], sel, root);
    let on_abs = s(&session["drafts"], &format!("@view.file:{sel}"));
    let on = if !chosen.is_empty() { chosen } else if !on_abs.is_empty() && on_abs.ends_with(".kicad_pcb") { on_abs.strip_prefix(&format!("{root}/")).unwrap_or(on_abs).to_string() } else { own.to_string() };
    // nothing known of the board on show (the project's own not read yet): no row is lit and the picker says "Select board". It lit the first
    // board by name, which was not the board the page drew (Nov 16: "it shows a board other than the one picked there on top")
    Some(Value::Array(list.iter().map(|p| json!({"label": p.strip_suffix(".kicad_pcb").unwrap_or(p), "value": p, "on": **p == *on, "default": !own.is_empty() && *p == own})).collect()))
}
/// `view-board <path from the root>`: another of the project's boards on the Board, Schematic, 3D or Split page (its schematic is the one beside it), kept as the
/// thread's board (`@view.board`) for the other pages and the next opening; watched as the Files tab watches a file.
pub fn board_action(st: &State, hub: &str, session: &Value, rel: &str) -> Option<ViewOut> {
    match board_action_for(st, hub, session, None, "en", rel)? {
        LayoutOut::Ok(v) => Some(v),
        LayoutOut::Refused { .. } => None,
    }
}
pub fn board_action_for(st: &State, hub: &str, session: &Value, client_id: Option<u64>, locale: &str, rel: &str) -> Option<LayoutOut> {
    let sel = s(session, "sel"); let d = &session["drafts"];
    if !simple(st, session, sel) { return None }
    let kind = s(d, &format!("@view:{sel}"));
    if !matches!(kind, "board" | "schematic" | "3d" | "split") { return None }
    if !s(&session["info"], &format!("fab.boards:{sel}")).lines().any(|l| l == rel) { return None }
    let root = root_of(st, sel); if root.is_empty() { return None }
    let linked = sel.contains('~');
    // the project's own board is no choice: the pages follow the project again (its file may be renamed or moved)
    let own = s(&session["info"], &format!("fab.board:{sel}")) == rel;
    let picked_abs = board_file("board", &root, &chosen_board(d, sel, &root));
    // Multi-tile / stored layout mode: guard with hub KiCad runtime and update the stored focused tile through `commit_layout`.
    if let Some(cur_layout) = parse_stored_layout(d, sel) {
        let guard = hub_kicad_guard(&cur_layout, &root, &picked_abs, client_id, None, None, linked);
        if let Some(fid) = cur_layout.focus.as_deref() {
            if let Some(ft) = cur_layout.tile(fid) {
                let new_src = match ft.kind {
                    super::layout::PageKind::Board | super::layout::PageKind::Solid3d => rel.to_string(),
                    super::layout::PageKind::Schematic => {
                        let sch_abs = board_file("schematic", &root, rel);
                        if !sch_abs.is_empty() && std::path::Path::new(&sch_abs).is_file() {
                            super::layout::sanitize_rel(&root, &sch_abs)
                        } else {
                            String::new()
                        }
                    }
                    _ => ft.source.clone(),
                };
                return Some(match super::layout::retarget(&cur_layout, fid, ft.kind, new_src, guard.locked.as_deref()) {
                    Err(r) => LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) },
                    Ok(mut next) => {
                        if let Some(r) = &mut next.root {
                            set_tile_explicit(r, fid, !own);
                        }
                        // the same preflight as adding a tile: the RESULTING layout's tiles and distinct subscriptions, before anything is recorded or sent
                        if let Err(r) = limits_ok(&next, &root, linked) { return Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) }) }
                        let mut vo = commit_layout(st, hub, session, sel, &root, &next, false, client_id.unwrap_or(0));
                        if let Some(dm) = vo.patch["drafts"].as_object_mut() {
                            dm.insert(format!("@view.board:{sel}"), json!(if own { "" } else { rel }));
                        }
                        LayoutOut::Ok(vo)
                    }
                });
            }
        }
    } else if client_id.is_some() {
        // Single-tile / legacy mode: refuse changing the locked design document while a holder's dialog is open.
        let picked_board = chosen_board(d, sel, &root);
        let cur_derived = super::layout::derive_layout(&super::layout::DeriveInput {
            root: &root, open: legacy_open(session, sel), diff_on: pages::diff_on(session, sel),
            gerbers: s(d, &format!("@view.gerbers:{sel}")) == "1",
            file: s(d, &format!("@view.file:{sel}")), sheet: s(d, &format!("@view.sheet:{sel}")),
            picked_board: &picked_board, ..Default::default()
        });
        let guard = hub_kicad_guard(&cur_derived, &root, &picked_abs, client_id, None, None, linked);
        if let Some(lid) = guard.locked.as_deref() {
            if let Some(lt) = cur_derived.tile(lid) {
                let target_src = match lt.kind {
                    super::layout::PageKind::Schematic => super::layout::sanitize_rel(&root, &board_file("schematic", &root, rel)),
                    _ => rel.to_string(),
                };
                if lt.source != target_src {
                    let r = super::layout::Refusal::Locked;
                    return Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) });
                }
            }
        }
    }
    let file = board_file(kind, &root, rel); if file.is_empty() { return None }
    let wkind = if kind == "board" { board_watch_kind(d, false) } else { kind };
    let want = if kind == "split" { format!("split|{root}|{file}") } else { format!("{}{file}", key(wkind, &root)) };
    let mut rid = session["rid"].as_u64().unwrap_or(0); let mut before = vec![]; let mut drafts = serde_json::Map::new();
    drafts.insert(format!("@view.board:{sel}"), json!(if own { "" } else { rel }));
    drafts.insert(format!("@view.file:{sel}"), json!(if kind == "split" { "" } else { file.as_str() })); drafts.insert(format!("@view.sheet:{sel}"), json!(""));
    for k in ["@pick", "@card", "@pick.rid"] { drafts.insert(k.into(), json!("")); }
    if want != s(d, "@view.at") {
        let tree = watch_tree(kind, &root, if own { "" } else { rel }, &file, sel.contains('~'));
        let p = if kind == "split" { format!("{{\"kind\":\"split\",\"root\":{},\"path\":\"\",\"tree\":{},\"board\":{}}}", jstr(&root), jstr(&tree), jstr(&file)) }
            else { format!("{{\"kind\":{},\"root\":{},\"path\":{},\"tree\":{}}}", jstr(wkind), jstr(&root), jstr(&file), jstr(&tree)) };
        before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
        rid += 1; drafts.insert("@view.at".into(), json!(want));
    }
    Some(LayoutOut::Ok(ViewOut { patch: json!({"rid": rid, "drafts": drafts}), before, boards_look: false }))
}
/// `view-boards`: the Boards menu opened, so the project's boards are read again (0.14's data-on-open "board-list"): a board added or renamed since shows at once.
pub fn boards_look(st: &State, hub: &str, session: &Value) -> Option<Vec<Value>> {
    let sel = s(session, "sel");
    if !simple(st, session, sel) || !matches!(s(&session["drafts"], &format!("@view:{sel}")), "board" | "schematic" | "3d" | "split") { return None }
    let rid = session["rid"].as_u64().unwrap_or(0);
    Some(vec![json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"boards.list\",\"p\":{{\"thread\":{}}}}}", jstr(sel))})])
}

/// `mech-part <path from the root>`: another part on the Mech page, watched as a 3D model (Mpage.part.k). None off the Mech page; `refresh` ("mech-refresh") lists again and follows the listing.
pub fn mech_action(st: &State, hub: &str, session: &Value, rel: &str, refresh: bool) -> Option<ViewOut> {
    let sel = s(session, "sel");
    if !simple(st, session, sel) || s(&session["drafts"], &format!("@view:{sel}")) != "mech" { return None }
    let root = root_of(st, sel);
    let rel = rel_in(&root, rel); let rel = rel.as_str(); // viewer_show names a part by its absolute path
    let chosen = if refresh { s(&session["drafts"], &format!("@mech.part:{sel}")) } else { rel };
    let ps = parts_of(&root, sel, chosen);
    let (want, abs) = mech_want(&root, &ps, chosen);
    let mut rid = session["rid"].as_u64().unwrap_or(0); let mut before = vec![]; let mut drafts = serde_json::Map::new();
    if !refresh {
        // the file shown until now, for "Back to …" when the new one does not open
        let was = s(&session["drafts"], &format!("@mech.part:{sel}"));
        let was = if was.is_empty() { mech_pick(&root, &ps, "").unwrap_or_default() } else { was.to_string() };
        if !was.is_empty() && was != rel { drafts.insert(format!("@mech.prev:{sel}"), json!(was)); }
        drafts.insert(format!("@mech.part:{sel}"), json!(rel));
    }
    if want != s(&session["drafts"], "@view.at") {
        let p = format!("{{\"kind\":{},\"root\":{},\"path\":{},\"tree\":\"\"}}", jstr(if want.is_empty() { "" } else { "3d" }), jstr(&root), jstr(&abs));
        before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
        rid += 1; drafts.insert("@view.at".into(), json!(want));
    }
    Some(ViewOut { patch: json!({"rid": rid, "drafts": drafts}), before, boards_look: false })
}


/// core/layers's focus (KiCad's high contrast): one active layer and how the others show (0 as they are, 1 dimmed, 2 hidden), kept per kind as "<active>|<mode>".
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Focus { pub active: u32, pub mode: u32 }
const NONE: u32 = 255;
impl Focus {
    pub fn read(t: &str) -> Focus { let mut p = t.split('|'); let a = p.next().and_then(|x| x.parse().ok()).unwrap_or(NONE); let m = p.next().and_then(|x| x.parse::<u32>().ok()).unwrap_or(0).min(2); if t.contains('|') { Focus { active: a, mode: m } } else { Focus { active: NONE, mode: 0 } } }
    pub fn show(&self) -> String { format!("{}|{}", self.active, self.mode) }
    pub fn on(&self) -> bool { self.mode > 0 && self.active != NONE }
}
fn bit(l: u32) -> u32 { 1u32 << l.min(31) }
fn kept(sch: bool, f: Focus) -> u32 {
    let copper = !sch && (5..=12).contains(&f.active);
    bit(f.active) | if copper { bit(13) | bit(23) | bit(24) } else { 0 } | if sch { 0 } else { bit(22) } | bit(26) | bit(27) | bit(28)
}
/// Lyr.masks: the layers not drawn and those drawn dimmed, from the person's own hidden layers and the focus.
pub fn masks(sch: bool, off: u32, f: Focus) -> (u32, u32) {
    if !f.on() { return (off, 0) }
    let rest = 536870911u32 & !kept(sch, f); let act = !bit(f.active);
    if f.mode == 1 { (off & act, rest & !off) } else { ((off | rest) & act, 0) }
}
/// Lyr.pick: a layer's name makes it the active one and the others dim; again puts every layer back.
pub fn pick(f: Focus, l: u32) -> Focus { if f.on() && f.active == l { Focus { active: l, mode: 0 } } else { Focus { active: l, mode: if f.mode == 0 { 1 } else { f.mode } } } }
/// Lyr.first by what the plot draws: the first layer in the list's order with art on it (`present`, a bit each, 0 when the plot is not known), else front copper or the schematic's first layer.
fn first_art(sch: bool, present: u32) -> u32 {
    first_art_kind(if sch { "schematic" } else { "board" }, present)
}
fn first_art_kind(kind: &str, present: u32) -> u32 {
    let has = |l: &u32| present & bit(*l) != 0;
    let first = match kind {
        "schematic" => (0..SCH_LAYERS.len() as u32).find(has),
        "gerbers" => GERBER_LAYERS.iter().chain(GERBER_MORE.iter()).map(|x| x.0).find(has),
        _ => BOARD_LAYERS.iter().map(|x| x.0).find(has),
    };
    first.unwrap_or(if kind == "schematic" { 0 } else { 12 })
}
fn set_mode_kind(kind: &str, f: Focus, mode: u32, present: u32) -> Focus {
    let bare = f.active == NONE || (present != 0 && present & bit(f.active) == 0);
    Focus { active: if bare { first_art_kind(kind, present) } else { f.active }, mode: mode.min(2) }
}
/// Lyr.set: All / Dim / Only (the first layer with art is active when none is, or when the one kept has no art on this plot).
pub fn set_mode(sch: bool, f: Focus, mode: u32, present: u32) -> Focus {
    set_mode_kind(if sch { "schematic" } else { "board" }, f, mode, present)
}
/// Lyr.cycle: Ctrl+H, as in KiCad: the layers other than the active one as they are, dimmed, hidden, and around again.
pub fn cycle(sch: bool, f: Focus, present: u32) -> Focus { set_mode(sch, f, if f.mode == 2 { 0 } else { f.mode + 1 }, present) }
/// A layer action's value and, after a space, the layers the plot on show has (`view-layer-mode`, `view-layer-cycle`): ("2", bits); a value without them is the value and 0.
fn with_art(value: &str) -> (&str, u32) {
    match value.rsplit_once(' ').map(|(a, b)| (a, b.parse::<u32>())) { Some((a, Ok(bits))) => (a.trim(), bits), _ => (value.trim(), 0) }
}
/// Rv.bits: the layers a comparison's marks keep to, the active one and those kept with it (0 when no layer stands out, and always on a schematic).
pub fn compare_bits(sch: bool, f: Focus) -> u32 { if f.on() && !sch { kept(sch, f) } else { 0 } }

/// view-layer (hide or show a layer), view-layer-pick (the active layer), view-layer-mode (All/Dim/Only), view-layer-cycle (Ctrl+H), view-layers-reset (every layer as it is by default, no focus)
/// on the Board or Schematic page: the session patch, None elsewhere. On Split, whose panes show each kind as its tab does, Ctrl+H acts on the pane `value` names ("schematic", else the board).
pub fn layer_action(st: &State, session: &Value, action: &str, value: &str) -> Option<Value> {
    let sel = s(session, "sel"); let d = &session["drafts"]; let (value, present) = with_art(value);
    let kind = match s(d, &format!("@view:{sel}")) { "split" if action == "view-layer-cycle" => if value == "schematic" { "schematic" } else { "board" }, k => k };
    if !simple(st, session, sel) || !matches!(kind, "board" | "schematic") { return None }
    let sch = kind == "schematic"; let v: u32 = value.trim().parse().unwrap_or(if action == "view-layer" { 31 } else { NONE });
    let (offk, fk) = (format!("@view.off.{kind}"), format!("@view.focus.{kind}"));
    let mut dr = serde_json::Map::new();
    match action {
        "view-layer" => { let off: u32 = s(d, &offk).parse().unwrap_or(0); dr.insert(offk, json!((off ^ bit(v)).to_string())); }
        "view-layer-pick" => { dr.insert(fk.clone(), json!(pick(Focus::read(s(d, &fk)), v).show())); }
        "view-layer-mode" => { dr.insert(fk.clone(), json!(set_mode(sch, Focus::read(s(d, &fk)), if value.trim().parse::<u32>().is_ok() { v } else { 0 }, present).show())); }
        "view-layer-cycle" => { dr.insert(fk.clone(), json!(cycle(sch, Focus::read(s(d, &fk)), present).show())); }
        "view-layers-reset" => { dr.insert(offk, json!("")); dr.insert(fk, json!("")); }
        _ => return None,
    }
    for k in ["@pick", "@card", "@pick.rid"] { dr.insert(k.into(), json!("")); }
    Some(json!({"drafts": dr}))
}

/// `view-net-color`: toggle Cadence Allegro-style Net-Color / PDN view mode on the Board page (`@view.netcolor`, `"board-net"` vs `"board"`).
/// Safe no-op on non-Board or Gerber pages so a stray hotkey press never refuses the view.
pub fn net_color_action(st: &State, hub: &str, session: &Value) -> Option<ViewOut> {
    let sel = s(session, "sel");
    if !simple(st, session, sel) { return None }
    let d = &session["drafts"];
    let next_on = s(d, "@view.netcolor") != "1";
    let next_val = if next_on { "1" } else { "" };
    let root = root_of(st, sel);
    if root.is_empty() { return Some(ViewOut { patch: json!({}), before: vec![], boards_look: false }); }

    // Stored multi-tile layout: re-emit `kicad.watch.set` with updated board-net / board kind if any non-Gerber Board tile is present.
    if let Some(cur_layout) = parse_stored_layout(d, sel) {
        if cur_layout.tiles().len() >= 2 {
            let has_board = cur_layout.tiles().iter().any(|t| t.kind == super::layout::PageKind::Board && t.overlay.is_none() && t.version.is_none());
            if !has_board { return Some(ViewOut { patch: json!({}), before: vec![], boards_look: false }); }
            let mut s2 = session.clone();
            s2["drafts"]["@view.netcolor"] = json!(next_val);
            let mut vo = commit_layout(st, hub, &s2, sel, &root, &cur_layout, false, 0);
            if let Some(dm) = vo.patch["drafts"].as_object_mut() {
                dm.insert("@view.netcolor".into(), json!(next_val));
            } else {
                vo.patch["drafts"] = json!({"@view.netcolor": next_val});
            }
            return Some(vo);
        }
    }

    // Single-pane Board page (never Gerbers).
    let kind = s(d, &format!("@view:{sel}"));
    let gerbers = s(d, &format!("@view.gerbers:{sel}")) == "1";
    if kind != "board" || gerbers {
        return Some(ViewOut { patch: json!({}), before: vec![], boards_look: false });
    }
    let file = {
        let f = s(d, &format!("@view.file:{sel}"));
        if !f.is_empty() { f.to_string() } else { board_file("board", &root, &chosen_board(d, sel, &root)) }
    };
    let wkind = if next_on { "board-net" } else { "board" };
    let want = format!("{}{file}", key(wkind, &root));
    let mut rid = session["rid"].as_u64().unwrap_or(0);
    let mut before = vec![];
    let mut drafts = serde_json::Map::new();
    drafts.insert("@view.netcolor".into(), json!(next_val));
    if want != s(d, "@view.at") {
        let on = if sel.contains('~') { format!(",\"on\":{}", jstr(sel.split('~').next().unwrap_or(""))) } else { String::new() };
        let p = format!("{{\"kind\":{},\"root\":{},\"path\":{},\"tree\":\"\"{on}}}", jstr(wkind), jstr(&root), jstr(&file));
        before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
        rid += 1;
        drafts.insert("@view.at".into(), json!(want));
    }
    Some(ViewOut { patch: json!({"rid": rid, "drafts": drafts}), before, boards_look: false })
}

/// `view-sheet <file>`: the schematic page (or Split's schematic pane) shows another sheet of the design (its file, absolute; "" the root sheet), watched like
/// the root (`View.ask` with the sheet as the path; Split watches its three sources again with that sheet).
pub fn sheet_action(st: &State, hub: &str, session: &Value, file: &str) -> Option<ViewOut> {
    match sheet_action_for(st, hub, session, None, "en", file)? {
        LayoutOut::Ok(v) => Some(v),
        LayoutOut::Refused { .. } => None,
    }
}
pub fn sheet_action_for(st: &State, hub: &str, session: &Value, client_id: Option<u64>, locale: &str, file: &str) -> Option<LayoutOut> {
    let sel = s(session, "sel"); let d = &session["drafts"];
    let kind = s(d, &format!("@view:{sel}"));
    if !simple(st, session, sel) || !matches!(kind, "schematic" | "split") { return None }
    let root = root_of(st, sel);
    if !file.is_empty() && !(file.starts_with(&format!("{root}/")) && (file.ends_with(".kicad_sch") || file.to_ascii_lowercase().ends_with(".schdoc")) && !file.contains("..")) { return None }
    let linked = sel.contains('~');
    let picked_board = chosen_board(d, sel, &root);
    let picked_abs = board_file("board", &root, &picked_board);
    // Multi-tile / stored layout mode: guard with hub KiCad runtime; target focused Schematic leaf,
    // or in stored Split target its Schematic leaf even when a non-Schematic leaf is focused.
    if let Some(cur_layout) = parse_stored_layout(d, sel) {
        let target_id = cur_layout.focus.as_deref()
            .filter(|fid| cur_layout.tile(fid).is_some_and(|t| t.kind == super::layout::PageKind::Schematic))
            .map(str::to_string)
            .or_else(|| {
                if kind == "split" || is_exact_split_preset(&cur_layout) {
                    cur_layout.tiles().into_iter().find(|t| t.kind == super::layout::PageKind::Schematic).map(|t| t.id.clone())
                } else {
                    None
                }
            });
        if let Some(tid) = target_id {
            let guard = hub_kicad_guard(&cur_layout, &root, &picked_abs, client_id, None, None, linked);
            let rel = if file.is_empty() { String::new() } else { super::layout::sanitize_rel(&root, file) };
            return Some(match super::layout::retarget(&cur_layout, &tid, super::layout::PageKind::Schematic, rel, guard.locked.as_deref()) {
                Err(r) => LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) },
                Ok(mut next) => {
                    if let Some(r) = &mut next.root {
                        set_tile_explicit(r, &tid, !file.is_empty());
                    }
                    if let Err(r) = limits_ok(&next, &root, linked) { return Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) }) }
                    LayoutOut::Ok(commit_layout(st, hub, session, sel, &root, &next, false, client_id.unwrap_or(0)))
                }
            });
        }
    } else if client_id.is_some() {
        let cur_derived = super::layout::derive_layout(&super::layout::DeriveInput {
            root: &root, open: legacy_open(session, sel), diff_on: pages::diff_on(session, sel),
            gerbers: s(d, &format!("@view.gerbers:{sel}")) == "1",
            file: s(d, &format!("@view.file:{sel}")), sheet: s(d, &format!("@view.sheet:{sel}")),
            picked_board: &picked_board, ..Default::default()
        });
        let guard = hub_kicad_guard(&cur_derived, &root, &picked_abs, client_id, None, None, linked);
        if let Some(lid) = guard.locked.as_deref() {
            if let Some(lt) = cur_derived.tile(lid) {
                let target_rel = if file.is_empty() { String::new() } else { super::layout::sanitize_rel(&root, file) };
                if lt.kind == super::layout::PageKind::Schematic && lt.source != target_rel {
                    let r = super::layout::Refusal::Locked;
                    return Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) });
                }
            }
        }
    }
    let board = if kind == "split" { board_file("split", &root, &picked_board) } else { String::new() };
    let want = if kind == "split" { format!("split|{root}|{board}|{file}") } else { format!("1|{root}|{file}") };
    let mut rid = session["rid"].as_u64().unwrap_or(0); let mut before = vec![]; let mut drafts = serde_json::Map::new();
    drafts.insert(format!("@view.sheet:{sel}"), json!(file));
    for k in ["@pick", "@card", "@pick.rid"] { drafts.insert(k.into(), json!("")); }
    if want != s(d, "@view.at") {
        let tree = watch_tree(kind, &root, &picked_board, file, sel.contains('~'));
        let p = if kind == "split" { let bd = if board.is_empty() { String::new() } else { format!(",\"board\":{}", jstr(&board)) }; format!("{{\"kind\":\"split\",\"root\":{},\"path\":{},\"tree\":{}{bd}}}", jstr(&root), jstr(file), jstr(&tree)) }
            else { format!("{{\"kind\":\"schematic\",\"root\":{},\"path\":{},\"tree\":{}}}", jstr(&root), jstr(file), jstr(&tree)) };
        before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
        rid += 1; drafts.insert("@view.at".into(), json!(want));
    }
    Some(LayoutOut::Ok(ViewOut { patch: json!({"rid": rid, "drafts": drafts}), before, boards_look: false }))
}

pub(crate) const BOARD_LAYERS: [(u32, &str); 17] = [(12, "F.Cu"), (11, "In1.Cu"), (10, "In2.Cu"), (9, "In3.Cu"), (8, "In4.Cu"), (7, "In5.Cu"), (6, "In6.Cu"), (5, "B.Cu"), (13, "Pads"), (23, "Vias"), (24, "Holes"),
    (16, "F.Silkscreen"), (3, "B.Silkscreen"), (19, "User.Drawings"), (20, "User.Comments"), (22, "Edge.Cuts"), (21, "Margin")];
/// A Gerber set's layers (kicad/gerber, plotgen's look_gerber): the board's, and the fab layers a board view leaves out.
const GERBER_LAYERS: [(u32, &str); 18] = [(12, "F.Cu"), (11, "In1.Cu"), (10, "In2.Cu"), (9, "In3.Cu"), (8, "In4.Cu"), (7, "In5.Cu"), (6, "In6.Cu"), (5, "B.Cu"), (24, "Drills"),
    (14, "F.Mask"), (4, "B.Mask"), (15, "F.Paste"), (2, "B.Paste"), (16, "F.Silkscreen"), (3, "B.Silkscreen"), (17, "F.Courtyard"), (1, "B.Courtyard"), (22, "Edge.Cuts")];
const GERBER_MORE: [(u32, &str); 3] = [(18, "F.Fab"), (0, "B.Fab"), (19, "User.Drawings")];
/// A comparison's marks (Look.names); a plot has them only while it compares.
const MARK_LAYERS: [(u32, &str); 3] = [(26, "Removed"), (27, "Changed"), (28, "Added")];
pub(crate) const SCH_LAYERS: [&str; 24] = ["page", "sheet fill", "body fill", "sheet", "graphic", "note", "body", "pin", "pin name", "pin number", "field", "field other", "bus", "bus entry", "wire", "no connect",
    "junction", "label", "global label", "hier label", "sheet name", "sheet file", "sheet pin", "dnp"];

#[derive(Default)]
struct ShownGerbers {
    path: String,
    made_at: Option<u64>,
    has: Option<bool>,
}

/// One drawing page, including the source facts from its GerbView listing.
fn page(template: &Value, kind: &str, root: &str, drafts: &Value, sel: &str, sources: &RailSources, shown: &mut ShownGerbers) -> Value {
    // View.key.at: a schematic's sheet is part of its source key
    let sheet = if kind == "schematic" && !sel.is_empty() { s(drafts, &format!("@view.sheet:{sel}")) } else { "" };
    // a file opened from the Files tab is the source's path ("" for the project's own)
    let file = if !sel.is_empty() && matches!(kind, "board" | "schematic" | "3d") { s(drafts, &format!("@view.file:{sel}")) } else { "" };
    let is_gerbers = kind == "board" && !sel.is_empty() && s(drafts, &format!("@view.gerbers:{sel}")) == "1";
    let net_color = kind == "board" && !is_gerbers && s(drafts, "@view.netcolor") == "1";
    let k = format!("{}{}", key(if net_color { "board-net" } else { kind }, root), if file.is_empty() { sheet } else { file });
    let mut v = template.clone();
    let Some(o) = v.as_object_mut() else { return v };
    o.insert("open".into(), json!(kind)); o.insert("key".into(), json!(k));
    if net_color { o.insert("netColor".into(), json!(true)); }
    // whether the project has fab output for a Gerbers tab (phones list the tab only then; the desktop's rail has it always)
    if matches!(kind, "board" | "schematic" | "3d") && !root.is_empty() { o.insert("hasGerbers".into(), json!(sources.gerbers)); }
    // the Board page drawing a Gerber set (kicad/gerber): the rail lights Gerbers, the layer list is the set's
    let mut k = k;
    if kind == "board" && !sel.is_empty() && s(drafts, &format!("@view.gerbers:{sel}")) == "1" {
        o.insert("gerbers".into(), json!(true));
        let no_board = file.starts_with("noboard\n");
        let raw_file = file.strip_prefix("noboard\n").unwrap_or(file);
        // compared with its board, or not (the bar's toggle)
        o.insert("gerbersVsBoard".into(), json!(no_board || raw_file.starts_with(crate::files::kicad::gerber::CMP)));
        // what "Open in GerbView" opens (the set's job, else its files): the desktop offers it where its KiCad has GerbView in process
        let set = crate::files::kicad::gerber::set_of(raw_file);
        let set = if set.is_empty() { sources.newest.as_ref().map(|(p, _)| p.clone()) }
            else { viewer_identity::relative(root, set).map(|rel| std::path::Path::new(root).join(rel)) };
        if no_board {
            k.clear();
            o.insert("key".into(), json!(""));
            o.insert("empty".into(), json!("No board to compare these Gerbers against."));
            o.insert("emptyNext".into(), json!("Add a board to this project to compare them."));
        } else if set.is_none() {
            k.clear();
            o.insert("key".into(), json!(""));
            o.insert("empty".into(), json!("No Gerber files in this project yet"));
            o.insert("emptyNext".into(), json!("Ask an agent to export fabrication files into mfg/."));
        } else if file.is_empty() {
            // fab files appeared on disk while the empty Gerbers page was open: key the page to the new Gerber set (never the plain board)
            let s_path = set.as_ref().unwrap().to_string_lossy().into_owned();
            k = format!("{}{s_path}", key("board", root));
            o.insert("key".into(), json!(k));
        }
        let mut files = Vec::new();
        if let Some(p) = set {
            shown.path = p.to_string_lossy().into_owned();
            if !sel.contains('~') && !root.is_empty() {
                let time = sources.newest.as_ref().filter(|(path, _)| path == &p).map(|(_, t)| *t);
                (files, shown.made_at) = cached_shown_gerber_set(root, &p, time);
            }
        }
        shown.has = (!sel.contains('~') && !root.is_empty()).then_some(!files.is_empty());
        o.insert("gerberFiles".into(), json!(files));
    }
    // View.layers: a 3D view draws the board's layers on its faces
    o.insert("layers".into(), json!(if kind == "3d" { if file.is_empty() { key("board", root) } else { String::new() } } else { k }));
    // View.masks / View.lmode / View.lhead: what the person hid, the focus, and what the canvas draws from them
    let draws = matches!(kind, "board" | "schematic");
    let off: u32 = if draws { s(drafts, &format!("@view.off.{kind}")).parse().unwrap_or(0) } else { 0 };
    let f = if draws { Focus::read(s(drafts, &format!("@view.focus.{kind}"))) } else { Focus { active: NONE, mode: 0 } };
    layer_fields(o, kind, off, f);
    if o.get("gerbers") == Some(&json!(true)) {
        // compared with its board: each layer's differences in its row ("F.Cu · 154"), from the last comparison of this set
        let counts = if file.starts_with(crate::files::kicad::gerber::CMP) { crate::files::kicad::gerber::counts_of(crate::files::kicad::gerber::set_of(file)) } else { vec![] };
        let named = |n: &str| { let c = counts.iter().find(|c| c.0 == n || (n == "Drills" && c.0 == "Drills")); match c { Some((_, a, b)) => format!("{n} · {}", a + b), None => n.to_string() } };
        let rows: Vec<Value> = GERBER_LAYERS.iter().chain(GERBER_MORE.iter()).map(|(n, name)| json!({"layer": n, "name": named(name), "on": off & bit(*n) == 0, "active": f.on() && f.active == *n})).collect();
        o.insert("layerList".into(), Value::Array(rows));
        if f.on() { if let Some((_, nm)) = GERBER_LAYERS.iter().chain(GERBER_MORE.iter()).find(|(n, _)| *n == f.active) { o.insert("layerHead".into(), json!(format!("Layer: {nm}"))); } }
    }
    v
}

/// What a page's Layers menu and canvas are drawn from, for the desktop's picture and the phones' `viewer.layers` alike.
fn layer_fields(o: &mut serde_json::Map<String, Value>, kind: &str, off: u32, f: Focus) {
    o.insert("layerModes".into(), json!(matches!(kind, "board" | "gerbers")));
    let sch = kind == "schematic"; let draws = matches!(kind, "board" | "schematic" | "gerbers");
    let (moff, mdim) = masks(sch, off, f);
    let row = |n: u32, name: &str| json!({"layer": n, "name": name, "on": off & bit(n) == 0, "active": f.on() && f.active == n});
    let rows: Vec<Value> = match kind {
        "board" => BOARD_LAYERS.iter().map(|(n, name)| row(*n, name)).collect(),
        "gerbers" => GERBER_LAYERS.iter().chain(GERBER_MORE.iter()).map(|(n, name)| row(*n, name)).collect(),
        "schematic" => SCH_LAYERS.iter().enumerate().map(|(n, name)| row(n as u32, name)).collect(),
        _ => vec![],
    };
    // Lyr.order lists a comparison's marks after the kind's own; which plot compares is the client's, so they ride apart and show when the plot has them
    let marks: Vec<Value> = if draws { MARK_LAYERS.iter().map(|(n, name)| row(*n, name)).collect() } else { vec![] };
    o.insert("layerMarks".into(), Value::Array(marks));
    o.insert("layerList".into(), Value::Array(rows));
    o.insert("off".into(), json!(moff)); o.insert("dim".into(), json!(mdim)); o.insert("lift".into(), json!(if f.on() { f.active } else { NONE }));
    o.insert("layerMode".into(), json!(if f.on() { f.mode } else { 0 }));
    // Side.list's reset: offered while anything differs from the default; Rv.bits: what a comparison on this page keeps its marks to
    o.insert("layerReset".into(), json!(off != 0 || f.on()));
    o.insert("layerBits".into(), json!(compare_bits(sch, f)));
    if f.on() {
        let nm = if sch { SCH_LAYERS.get(f.active as usize).map(|x| x.to_string()) }
            else if kind == "gerbers" { GERBER_LAYERS.iter().chain(GERBER_MORE.iter()).find(|(n, _)| *n == f.active).map(|(_, x)| x.to_string()) }
            else { BOARD_LAYERS.iter().find(|(n, _)| *n == f.active).map(|(_, x)| x.to_string()) };
        let nm = nm.or_else(|| MARK_LAYERS.iter().find(|(n, _)| *n == f.active).map(|(_, x)| x.to_string()));
        if let Some(nm) = nm { o.insert("layerHead".into(), json!(format!("Layer: {nm}"))); }
    }
}

/// `viewer.layers`: the phones keep `off` (what the person hid) and `focus` ("<active>|<mode>") and hold no rule: this answers what a press does to them and what to draw.
/// `action`: "" (as they are), toggle, pick, mode, cycle or reset; `present`: the layers the plot on show has, a bit each. None for another kind or action.
pub fn layer_reply(kind: &str, present: u32, off: u32, focus: &str, action: &str, value: &str) -> Option<Value> {
    if !matches!(kind, "board" | "schematic" | "gerbers") { return None }
    let (mut off, mut f) = (off, Focus::read(focus)); let v = value.trim().parse::<u32>();
    match action {
        "" => {}
        "toggle" => off ^= bit(v.ok().filter(|l| *l < 31)?),
        "pick" => f = pick(f, v.ok()?),
        "mode" => f = set_mode_kind(kind, f, v.ok()?, present),
        "cycle" => f = set_mode_kind(kind, f, if f.mode == 2 { 0 } else { f.mode + 1 }, present),
        "reset" => { off = 0; f = Focus { active: NONE, mode: 0 }; }
        _ => return None,
    }
    let mut o = serde_json::Map::new(); o.insert("own".into(), json!(off)); o.insert("focus".into(), json!(f.show())); o.insert("layerHead".into(), json!("Layers"));
    layer_fields(&mut o, kind, off, f);
    Some(Value::Object(o))
}

/// The versions a comparison may take, from `history.refs`' lines (kind, label, commit), as the desktop lists them.
pub fn ref_rows(refs: &str) -> Vec<(String, String, String)> {
    // a turn's snapshot (files/snapshot.rs, refs.sh `snap`): "Before turn N", the newest few first so they are not cut off
    let snap = |l: &str| { let f: Vec<&str> = l.split('\t').collect(); (f.len() >= 3 && f[0] == "snap" && !f[2].is_empty()).then(|| ("snap".to_string(), format!("Before turn {}", f[1].rsplit('/').next().unwrap_or("")), f[2].to_string())) };
    let snaps: Vec<_> = refs.lines().filter_map(snap).take(10).collect();
    let rest = refs.lines().filter_map(|l| { let f: Vec<&str> = l.split('\t').collect(); if f.len() < 3 || f[2].is_empty() || !matches!(f[0], "head" | "base" | "branch" | "tag" | "commit") { return None } Some((f[0].to_string(), f[1].to_string(), f[2].to_string())) });
    snaps.into_iter().chain(rest).take(60).collect()
}
/// core/hist's comparison of `file` with `commit`: "diff\n<the version>\n<the live file>", then `bits`, the layers its marks keep to (0 every layer). None for a file outside `top`.
pub fn compare_path(git: &str, top: &str, commit: &str, file: &str, bits: u32) -> Option<String> {
    let rel = file.strip_prefix(&format!("{top}/"))?;
    let old = format!("git\t{git}\t{commit}\t{}\t{top}/{rel}", top.chars().count());
    Some(if bits == 0 { format!("diff\n{old}\n{file}") } else { format!("diff\n{old}\n{file}\n{bits}") })
}


// ------------------------------------------------------------------ the Files tab

fn pct(s: &str, slash: bool) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || (slash && b == b'/') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
/// Fm.size: a file's size as a person reads it.
pub fn size_text(n: u64) -> String {
    let tenths = |unit: u64, name: &str| format!("{}.{} {name}", n / unit, (n % unit) / (unit / 10));
    if n < 1024 { format!("{n} B") } else if n < 1 << 20 { format!("{} KB", (n + 512) / 1024) } else if n < 1 << 30 { tenths(1 << 20, "MB") } else { tenths(1 << 30, "GB") }
}
fn icon_of(kind: &str) -> &'static str {
    match kind { "folder" => "folder", "board" => "circuit-board", "schematic" => "cpu", "3d" => "box", "image" => "image", "pdf" => "file-text", _ => "file" }
}
/// Fm.zip.name: `<folder or project title>.zip`, nothing a file system refuses in the name.
pub fn zip_name(title: &str, dir: &str) -> String {
    let base = if dir.is_empty() { title } else { crate::files::fm::last(dir) };
    let c: String = base.chars().map(|c| if (c as u32) < 32 || "/\\:?*<>|\"".contains(c) { '_' } else { c }).collect();
    format!("{}.zip", if c.is_empty() || c == "." || c == ".." { "project" } else { &c })
}
fn down_url(thread: &str, rel: &str, folder: bool) -> String {
    if thread.is_empty() || crate::files::ops::zip_within(rel) { return String::new() }
    format!("/files/{}?thread={}&path={}", if folder { "zip" } else { "get" }, pct(thread, false), pct(rel, true))
}
/// The listing of a folder as Files.rows: folders first, then files, each row the view action it takes. `Err` is the words the page shows instead.
pub fn file_rows(root: &str, thread: &str, dir: &str) -> Result<Vec<Value>, String> {
    if root.is_empty() { return Err("This thread has no project folder.".into()) }
    let text = crate::files::dir::list(std::path::Path::new(root), dir).map_err(|e| e.to_string())?;
    Ok(rows_of(&text, thread, dir))
}
/// A project file as a search result row: as the listing draws it, its folder in place of its size (files.tree `find`).
pub(crate) fn found_row(thread: &str, rel: &str) -> Value {
    use crate::files::fm;
    let (n, kind) = (fm::last(rel), fm::preview(fm::last(rel)));
    json!({"label": n, "action": if kind.is_empty() { "" } else { "fm-open" }, "value": rel, "detail": fm::parent(rel), "kind": kind, "icon": icon_of(kind), "down": down_url(thread, rel, false), "downName": n})
}
pub(crate) fn rows_of(text: &str, thread: &str, dir: &str) -> Vec<Value> {
    use crate::files::fm;
    text.lines().filter_map(|l| {
        let mut it = l.splitn(3, '\t'); let (k, size, n) = (it.next()?, it.next()?.parse::<u64>().unwrap_or(0), it.next()?);
        let value = fm::join(dir, n);
        Some(if k == "d" {
            json!({"label": n, "action": "fm-cd", "value": value, "detail": "", "kind": "folder", "icon": "folder", "down": down_url(thread, &value, true), "downName": zip_name("", &value)})
        } else {
            let kind = fm::preview(n);
            json!({"label": n, "action": if kind.is_empty() { "" } else { "fm-open" }, "value": value, "detail": size_text(size), "kind": kind, "icon": icon_of(kind), "down": down_url(thread, &value, false), "downName": n})
        })
    }).collect()
}
/// Fm.trail: the project, then each folder down to the one on show.
pub fn files_trail(dir: &str) -> Vec<Value> { files_trail_at(json!({"label": "Project", "action": "fm-cd", "value": ""}), dir) }
/// The Files trail's first crumb names the folder listed (Windows QA F6, 0.17): "Project" when it is the project's own folder (its main
/// checkout); a thread's worktree is that thread's copy, called by the thread's name (`literal`: a name, never translated) or, with none,
/// "This thread's copy". The folder listed stays the thread's own (files/mod.rs `pane_root`, #2350); only what it is called follows it.
pub fn files_root_crumb(root: &str, thread_title: &str) -> Value {
    if !root.replace('\\', "/").contains("/.backplane/worktrees/") { return json!({"label": "Project", "action": "fm-cd", "value": ""}) }
    let title = thread_title.trim();
    if title.is_empty() { json!({"label": "This thread's copy", "action": "fm-cd", "value": ""}) } else { json!({"label": title, "action": "fm-cd", "value": "", "literal": true}) }
}
/// The first crumb the page's Files listing has (what its folder is called), else "Project".
pub fn page_root_crumb(viewer: &Value) -> Value { viewer["files"]["trail"].get(0).filter(|c| c["value"] == "").cloned().unwrap_or_else(|| json!({"label": "Project", "action": "fm-cd", "value": ""})) }
/// The trail under a first crumb (`files_root_crumb`, or the page's own: a tile and the header reuse the listing's).
pub fn files_trail_at(first: Value, dir: &str) -> Vec<Value> {
    let mut v = vec![first]; let mut at = String::new();
    for p in dir.split('/').filter(|p| !p.is_empty()) { at = crate::files::fm::join(&at, p); v.push(json!({"label": p, "action": "fm-cd", "value": at})); }
    v
}
fn project_title(st: &State, sel: &str) -> String { st.threads.get(sel).and_then(|t| st.projects.get(&t.project)).map(|p| p.title.clone()).unwrap_or_default() }
const FILES_DIR_CACHE_CAP: usize = 32;
const FILES_DIR_TTL: std::time::Duration = std::time::Duration::from_secs(2);
const FILES_DIR_TOUCH_MIN: std::time::Duration = std::time::Duration::from_secs(30);
const FILES_DIR_STAMP_MIN: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 0 } else { 250 });

struct CachedFilesDir {
    listing: String,
    sig: u64,
    mfg: bool,
    dir_mtime: Option<std::time::SystemTime>,
    root_mtime: Option<std::time::SystemTime>,
    watch_gen: u64,
    at: std::time::Instant,
    checked: std::time::Instant,
    touched_at: std::time::Instant,
    rows_for_sel: Option<(String, std::sync::Arc<Vec<Value>>)>,
}

fn files_dir_cache() -> &'static std::sync::Mutex<std::collections::HashMap<(String, String), CachedFilesDir>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<(String, String), CachedFilesDir>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn files_dir_target(root: &str, dir: &str) -> std::path::PathBuf {
    let base = std::path::Path::new(root);
    if dir.is_empty() { base.to_path_buf() } else { base.join(dir) }
}

fn cached_files_dir_local(root: &str, sel: &str, dir: &str) -> Result<(Vec<Value>, bool), String> {
    let key = (root.to_string(), dir.to_string());
    let wgen = crate::files::watch_dir::generation();
    let target = files_dir_target(root, dir);
    let root_path = std::path::Path::new(root);

    let hit = {
        let mut g = files_dir_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = g.get_mut(&key) {
            if entry.watch_gen == wgen && entry.at.elapsed() < FILES_DIR_TTL {
                if entry.checked.elapsed() < FILES_DIR_STAMP_MIN {
                    let need_touch = entry.touched_at.elapsed() >= FILES_DIR_TOUCH_MIN;
                    if need_touch { entry.touched_at = std::time::Instant::now(); }
                    let rows = match &entry.rows_for_sel {
                        Some((s, r)) if s == sel => Some(std::sync::Arc::clone(r)),
                        _ => None,
                    };
                    Some((entry.listing.clone(), entry.sig, entry.mfg, rows, need_touch, None))
                } else {
                    Some((
                        entry.listing.clone(),
                        entry.sig,
                        entry.mfg,
                        entry.rows_for_sel.as_ref().filter(|(s, _)| s == sel).map(|(_, r)| std::sync::Arc::clone(r)),
                        entry.touched_at.elapsed() >= FILES_DIR_TOUCH_MIN,
                        Some((entry.dir_mtime, entry.root_mtime, entry.at)),
                    ))
                }
            } else {
                None
            }
        } else {
            None
        }
    };

    if let Some((listing, sig, mfg, rows_opt, need_touch, stamp_check)) = hit {
        let valid = match stamp_check {
            None => true,
            Some((dm, rm, at)) => {
                let cur_dm = path_mtime(&target);
                let cur_rm = if dir.is_empty() { cur_dm } else { path_mtime(root_path) };
                if cur_dm == dm && cur_rm == rm {
                    let mut g = files_dir_cache().lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(e) = g.get_mut(&key) {
                        if e.at == at {
                            e.checked = std::time::Instant::now();
                            if need_touch { e.touched_at = std::time::Instant::now(); }
                        }
                    }
                    true
                } else {
                    false
                }
            }
        };
        if valid {
            if need_touch {
                crate::files::watch_dir::touch(root, dir, sig);
            }
            let rows = match rows_opt {
                Some(r) => (*r).clone(),
                None => {
                    let built = std::sync::Arc::new(rows_of(&listing, sel, dir));
                    let mut g = files_dir_cache().lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(e) = g.get_mut(&key) {
                        e.rows_for_sel = Some((sel.to_string(), std::sync::Arc::clone(&built)));
                    }
                    (*built).clone()
                }
            };
            return Ok((rows, mfg));
        }
    }

    let listing = crate::files::dir::list(root_path, dir)
        .map_err(|e| crate::plat::privacy_block(root).unwrap_or_else(|| e.to_string()))?;
    let sig = crate::files::watch_dir::signature(&listing);
    crate::files::watch_dir::touch(root, dir, sig);
    let mfg = dir != "mfg" && root_path.join("mfg").is_dir();
    let dir_mtime = path_mtime(&target);
    let root_mtime = if dir.is_empty() { dir_mtime } else { path_mtime(root_path) };
    let built_rows = std::sync::Arc::new(rows_of(&listing, sel, dir));
    let out_rows = (*built_rows).clone();
    let now = std::time::Instant::now();
    {
        let mut g = files_dir_cache().lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= FILES_DIR_CACHE_CAP && !g.contains_key(&key) {
            if let Some(oldest) = g.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone()) {
                g.remove(&oldest);
            }
        }
        g.insert(key, CachedFilesDir {
            listing,
            sig,
            mfg,
            dir_mtime,
            root_mtime,
            watch_gen: wgen,
            at: now,
            checked: now,
            touched_at: now,
            rows_for_sel: Some((sel.to_string(), built_rows)),
        });
    }
    Ok((out_rows, mfg))
}

/// The Files page: trail, rows, the folder's zip (Files.json).
fn files_page(st: &State, root: &str, sel: &str, dir: &str) -> Value {
    // the folder is watched on disk while this page shows it (files/watch_dir.rs): a change there makes the hub tell the views to draw it again
    // a project on another machine (`<link>~<id>`): its folder is listed there and the listing comes over (net/farfiles.rs); its files download through here
    let far = sel.contains('~');
    let trail = if far { files_trail(dir) } else { files_trail_at(files_root_crumb(root, &st.threads.get(sel).map(|t| t.title.clone()).unwrap_or_default()), dir) };
    let (mut rows, err, mfg) = if far {
        match crate::net::farfiles::listing(sel, dir) {
            Some(Ok(t)) => (rows_of(&t, sel, dir), String::new(), false),
            Some(Err(e)) => (vec![], e, false),
            None => return json!({"trail": trail, "rows": [], "ready": false, "error": "", "zip": "", "zipName": ""}),
        }
    } else if root.is_empty() {
        (vec![], "This thread has no project folder.".to_string(), false)
    } else {
        match cached_files_dir_local(root, sel, dir) {
            Ok((r, m)) => (r, String::new(), m),
            Err(e) => (vec![], e, dir != "mfg" && std::path::Path::new(root).join("mfg").is_dir()),
        }
    };
    // a file of another machine downloads through this hub (files/share.rs streams it over the link, piece by piece); a folder's zip does not
    if far { for r in rows.iter_mut() { if r["kind"] == "folder" { r["down"] = json!(""); } } }
    let mut listing = json!({"trail": trail, "rows": rows, "ready": true, "error": err, "zip": if far { String::new() } else { down_url(sel, dir, true) }, "zipName": zip_name(&project_title(st, sel), dir), "mfg": if mfg { "mfg" } else { "" }});
    // the folder on this machine the rows are in: the desktop drags a row out as that file (a linked machine's rows have none here)
    if !far && !root.is_empty() { listing["localRoot"] = json!(root); }
    listing
}
const MD_FILE_CACHE_CAP: usize = 16;
fn md_file_cache() -> &'static std::sync::Mutex<Vec<((String, i128, u64), std::sync::Arc<Vec<Value>>)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<((String, i128, u64), std::sync::Arc<Vec<Value>>)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// File.json: an opened image, PDF or note: its name, its kind, where the hub serves it (`/img` takes an absolute path).
fn file_page(kind: &str, abs: &str) -> Value {
    let name = crate::files::fm::last(abs);
    let mut v = json!({"name": name, "kind": kind, "url": format!("/img?path={}", pct(abs, true))});
    // a Markdown note is sent as a document's nodes (md/doc.rs: GitHub's Markdown, its pictures beside it), so the clients draw it rendered; plain text stays the client's to fetch
    let l = abs.to_ascii_lowercase();
    if kind == "text" && (l.ends_with(".md") || l.ends_with(".markdown")) {
        if let Ok(meta) = std::fs::metadata(abs) {
            let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128);
            let key = (abs.to_string(), mtime, meta.len());
            let cached = {
                let mut g = md_file_cache().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(pos) = g.iter().position(|(k, _)| k == &key) {
                    if pos > 0 {
                        let item = g.remove(pos);
                        g.insert(0, item);
                    }
                    Some(std::sync::Arc::clone(&g[0].1))
                } else {
                    None
                }
            };
            if let Some(blocks) = cached {
                v["blocks"] = Value::Array((*blocks).clone());
            } else {
                use std::io::Read;
                let mut b = Vec::new();
                if std::fs::File::open(abs).map(|f| f.take(256 << 10).read_to_end(&mut b)).is_ok() {
                    let base = crate::md::doc::Base::for_file(std::path::Path::new(abs));
                    let blocks = std::sync::Arc::new(crate::md::nodes_json(&crate::md::doc::render(&String::from_utf8_lossy(&b), &base)));
                    {
                        let mut g = md_file_cache().lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(pos) = g.iter().position(|(k, _)| k == &key) { g.remove(pos); }
                        g.insert(0, (key, std::sync::Arc::clone(&blocks)));
                        if g.len() > MD_FILE_CACHE_CAP { g.truncate(MD_FILE_CACHE_CAP); }
                    }
                    v["blocks"] = Value::Array((*blocks).clone());
                }
            }
        }
    }
    v
}

/// `fm`, `fm-cd`, `fm-up`, `fm-open` (Fm.act): the Files page on a folder, or an opened file. None for a path outside the project or a case not ported; a file the tab does not preview changes nothing.
pub fn files_action(st: &State, hub: &str, session: &Value, action: &str, value: &str) -> Option<ViewOut> {
    use crate::files::fm;
    let sel = s(session, "sel");
    if !simple(st, session, sel) { return None }
    let d = &session["drafts"]; let prev = s(d, &format!("@view:{sel}"));
    if !(prev.is_empty() || shows(prev)) { return None }
    let root = root_of(st, sel); if root.is_empty() { return None }
    let cur = s(d, &format!("@files.dir:{sel}")).to_string();
    let (kind, dir, file): (String, String, String) = match action {
        "fm" => ("files".into(), cur, String::new()),
        "fm-up" => ("files".into(), fm::parent(&cur), String::new()),
        "fm-cd" => { if !fm::files_safe(value) { return None } ("files".into(), value.to_string(), String::new()) }
        _ => { // fm-open
            if value.is_empty() || !fm::files_safe(value) { return None }
            let k = fm::preview(fm::last(value));
            if k.is_empty() { return Some(ViewOut { patch: json!({}), before: vec![], boards_look: false }) }
            // a project on another machine: the file is there (its path there; a drawing is made there, an image or note is copied here to show)
            if sel.contains('~') { (k.into(), fm::parent(value), format!("{}/{value}", root.trim_end_matches('/'))) } else {
            // the file must be a plain file inside the project, as the listing shows them
            let abs = fm::contained(std::path::Path::new(&root), &fm::parent(value))?.join(fm::last(value));
            if !std::fs::symlink_metadata(&abs).map_or(false, |m| m.is_file()) { return None }
            (k.into(), fm::parent(value), abs.to_string_lossy().into_owned()) }
        }
    };
    let is_fab = kind == "board" && crate::files::kicad::gerber::is_fab_file(fm::last(value));
    let net_board = kind == "board" && !is_fab && s(d, "@view.netcolor") == "1";
    let n = match kind.as_str() { "board" if net_board => "5", "board" => "0", "schematic" => "1", "3d" => "2", _ => "" };
    let want = if n.is_empty() { String::new() } else { format!("{n}|{root}|{file}") };
    let wkind = match kind.as_str() { "board" if net_board => "board-net", "board" | "schematic" | "3d" => kind.as_str(), _ => "" };
    let at = s(d, "@view.at");
    let mut rid = session["rid"].as_u64().unwrap_or(0); let mut before = vec![]; let mut drafts = serde_json::Map::new();
    // Clicking a CAD/3D file from the Files tab opens the SolidCraft/Mech pane on that part (not KiCad PCB 3D),
    // while still emitting `kicad.watch` with `kind: "3d"` so mobile/web viewers keep working.
    let (view_kind, view_file, mech_part) = if kind == "3d" {
        ("mech", "", rel_in(&root, &file))
    } else {
        (kind.as_str(), file.as_str(), String::new())
    };
    drafts.insert(format!("@view:{sel}"), json!(view_kind)); drafts.insert(format!("@view.file:{sel}"), json!(view_file)); drafts.insert(format!("@files.dir:{sel}"), json!(dir));
    drafts.insert(format!("@view.gerbers:{sel}"), json!(if kind == "board" && crate::files::kicad::gerber::is_fab_file(fm::last(value)) { "1" } else { "" }));
    drafts.insert(format!("@view.sheet:{sel}"), json!("")); drafts.insert(format!("@mech.part:{sel}"), json!(mech_part));
    for k in ["@pick", "@card", "@pick.rid"] { drafts.insert(k.into(), json!("")); }
    if want != at {
        let on = if sel.contains('~') { format!(",\"on\":{}", jstr(sel.split('~').next().unwrap_or(""))) } else { String::new() };
        let tree = watch_tree(wkind, &root, "", &file, sel.contains('~'));
        let p = format!("{{\"kind\":{},\"root\":{},\"path\":{},\"tree\":{}{on}}}", jstr(wkind), jstr(&root), jstr(&file), jstr(&tree));
        before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
        rid += 1; drafts.insert("@view.at".into(), json!(want));
    }
    Some(ViewOut { patch: json!({"rid": rid, "drafts": drafts}), before, boards_look: false })
}

use super::rail;

#[derive(Clone, Default)]
pub struct RailSources {
    pub board: bool,
    pub schematic: bool,
    pub mech: bool,
    pub gerbers: bool,
    pub altium: bool,
    pub pro: String,
    pub pcb: String,
    pub sch: String,
    pub gerber_set: String,
    has_project_sch: bool,
    docs: Value,
    root_sheet: String,
    newest: Option<(std::path::PathBuf, std::time::SystemTime)>,
    backends: crate::files::kicad::project::Backends,
}

const ROOT_SCAN_TTL: std::time::Duration = std::time::Duration::from_secs(5);
const ROOT_SCAN_CAP: usize = 256;

#[derive(Clone, PartialEq, Eq)]
struct RootStamp {
    mtimes: [Option<std::time::SystemTime>; 10],
    extra: Vec<(std::path::PathBuf, Option<std::time::SystemTime>)>,
}

/// How often a cached root is re-stamped at most. Every picture of a thread with a viewer asks for its root's sources; the stamp is
/// 10+ `stat` calls, cheap on Linux and slow on Windows (Defender, network folders), so a burst of pictures shares one stamp.
/// Tests stamp on every call, so a file written by a test is seen by its next picture.
const ROOT_STAMP_MIN: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 0 } else { 250 });

#[cfg(test)]
thread_local!(static ROOT_STAMP_STATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn path_mtime(p: &std::path::Path) -> Option<std::time::SystemTime> {
    #[cfg(test)]
    ROOT_STAMP_STATS.with(|c| c.set(c.get() + 1));
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok())
}

fn root_stamp(root: &str, extra_dirs: &[std::path::PathBuf]) -> RootStamp {
    let base = std::path::Path::new(root);
    let mtimes = [
        path_mtime(base),
        path_mtime(&base.join(".backplane.json")),
        path_mtime(&base.join("mech")),
        path_mtime(&base.join("cad")),
        path_mtime(&base.join("extra")),
        path_mtime(&base.join("build")),
        path_mtime(&base.join("out")),
        path_mtime(&base.join("dist")),
        path_mtime(&base.join("gerbers")),
        path_mtime(&base.join("fab")),
    ];
    let extra = extra_dirs.iter().map(|p| (p.clone(), path_mtime(p))).collect();
    RootStamp { mtimes, extra }
}

#[derive(Clone, Default)]
struct RootScan {
    files: crate::files::kicad::project::Files,
    newest: Option<(std::path::PathBuf, std::time::SystemTime)>,
    mech: bool,
    has_project_sch: bool,
    backends: crate::files::kicad::project::Backends,
}

static ROOT_SCAN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct CachedRootScan {
    gen: u64,
    scan: RootScan,
    backend_gen: u64,
    stamp: RootStamp,
    extra_dirs: Vec<std::path::PathBuf>,
    at: std::time::Instant,
    /// when the stamp was last compared with the disk (ROOT_STAMP_MIN)
    checked: std::time::Instant,
    refreshing: bool,
}

fn root_scan_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, CachedRootScan>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, CachedRootScan>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn root_scan_inflight() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static INFLIGHT: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    INFLIGHT.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

std::thread_local! {
    static NONBLOCKING_ROOT_SCAN: std::cell::RefCell<Option<std::sync::Arc<dyn Fn() + Send + Sync>>> = const { std::cell::RefCell::new(None) };
}

/// While active on the presenter thread (`state.read` held), `cached_root_scan` never blocks on
/// synchronous directory walks or `fs::metadata` stamp checks: cold misses and stale-stamp checks
/// run on a background thread and invoke `on_warm` when the cache entry is populated.
pub(super) struct NonblockingRootScanGuard(Option<std::sync::Arc<dyn Fn() + Send + Sync>>);
impl NonblockingRootScanGuard {
    pub(super) fn enter_with(on_warm: std::sync::Arc<dyn Fn() + Send + Sync>) -> Self {
        let prev = NONBLOCKING_ROOT_SCAN.with(|c| c.replace(Some(on_warm)));
        Self(prev)
    }
}
impl Drop for NonblockingRootScanGuard {
    fn drop(&mut self) {
        let prev = self.0.take();
        NONBLOCKING_ROOT_SCAN.with(|c| { *c.borrow_mut() = prev; });
    }
}

pub(super) fn root_scan_cached(root: &str) -> bool {
    if root.is_empty() { return true; }
    let bgen = crate::files::kicad::project::backend_gen();
    let g = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
    g.get(root).is_some_and(|e| e.backend_gen == bgen)
}

pub(super) fn warm_root_scan_async_then(root: String, on_warm: impl FnOnce() + Send + 'static) {
    if root.is_empty() { return; }
    {
        let mut inflight = root_scan_inflight().lock().unwrap_or_else(|e| e.into_inner());
        if !inflight.insert(root.clone()) {
            return;
        }
    }
    struct ClearInflight(String);
    impl Drop for ClearInflight {
        fn drop(&mut self) {
            root_scan_inflight().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        }
    }
    let root_for_err = root.clone();
    let spawned = std::thread::Builder::new().name("viewer-sources-warm".into()).spawn(move || {
        let _clear = ClearInflight(root.clone());
        let fresh = scan_root_uncached(&root);
        {
            let mut guard = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
            if guard.len() >= ROOT_SCAN_CAP && !guard.contains_key(&root) {
                if let Some(oldest) = guard.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone()) {
                    guard.remove(&oldest);
                }
            }
            guard.insert(root, fresh);
        }
        on_warm();
    });
    if spawned.is_err() {
        root_scan_inflight().lock().unwrap_or_else(|e| e.into_inner()).remove(&root_for_err);
    }
}

fn extra_dirs_for(root: &str, files: &crate::files::kicad::project::Files, newest: &Option<(std::path::PathBuf, std::time::SystemTime)>) -> Vec<std::path::PathBuf> {
    let base = std::path::Path::new(root);
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    for p in [&files.pro, &files.pcb, &files.sch] {
        if !p.is_empty() {
            if let Some(parent) = std::path::Path::new(p).parent() {
                if parent != base && !dirs.iter().any(|d| d == parent) {
                    dirs.push(parent.to_path_buf());
                }
            }
        }
    }
    if let Some((np, _)) = newest {
        if !dirs.iter().any(|d| d == np) {
            dirs.push(np.clone());
        }
        if let Some(parent) = np.parent() {
            if parent != base && !dirs.iter().any(|d| d == parent) {
                dirs.push(parent.to_path_buf());
            }
        }
    }
    dirs
}

fn scan_root_uncached(root: &str) -> CachedRootScan {
    let bgen = crate::files::kicad::project::backend_gen();
    let files = crate::files::kicad::project::read(root);
    let newest = crate::files::kicad::gerber::newest_set(std::path::Path::new(root))
        .map(|(rel, time)| (std::path::Path::new(root).join(rel), time));
    let mech = crate::solidcraft::catalog::has_any_cad(root);
    let has_project_sch = std::path::Path::new(root).is_absolute()
        && !files.pro.is_empty()
        && !files.sch.is_empty()
        && std::path::Path::new(&files.sch).is_file();
    let backends = crate::files::kicad::project::backends(root);
    let extra_dirs = extra_dirs_for(root, &files, &newest);
    let stamp = root_stamp(root, &extra_dirs);
    CachedRootScan {
        gen: ROOT_SCAN_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        scan: RootScan { files, newest, mech, has_project_sch, backends },
        backend_gen: bgen,
        stamp,
        extra_dirs,
        at: std::time::Instant::now(),
        checked: std::time::Instant::now(),
        refreshing: false,
    }
}

fn cached_root_scan(root: &str) -> RootScan { cached_root_scan_every(root, ROOT_STAMP_MIN) }

/// Install a background scan result only if the cache still holds the exact entry (`expected_gen`) that
/// kicked off the refresh. If `forget_root_scan`, `clear_rail_sources_cache`, or a newer synchronous scan
/// replaced or removed the entry while the refresh was in flight, discard the stale result.
fn install_root_refresh(cache: &mut std::collections::HashMap<String, CachedRootScan>, root: String, expected_gen: u64, fresh: CachedRootScan) -> bool {
    if cache.get(&root).is_some_and(|e| e.gen == expected_gen && e.refreshing) {
        cache.insert(root, fresh);
        true
    } else {
        false
    }
}

fn spawn_root_refresh(root: &str, expected_gen: u64) {
    let root_owned = root.to_string();
    // a scan that panics, or no thread to be had: the entry must not stay `refreshing` for good, or it would serve this scan until
    // the hub restarts
    struct Unmark(Option<(String, u64)>);
    impl Drop for Unmark {
        fn drop(&mut self) {
            let Some((root, expected_gen)) = self.0.take() else { return };
            if let Some(e) = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner()).get_mut(&root) {
                if e.gen == expected_gen { e.refreshing = false; }
            }
        }
    }
    let spawned = std::thread::Builder::new().name("viewer-sources-refresh".into()).spawn(move || {
        let mut unmark = Unmark(Some((root_owned.clone(), expected_gen)));
        let fresh = scan_root_uncached(&root_owned);
        let mut g = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
        install_root_refresh(&mut g, root_owned, expected_gen, fresh);
        unmark.0 = None;
    });
    if spawned.is_err() { drop(Unmark(Some((root.to_string(), expected_gen)))); }
}

/// What a hit on `entry` owes the disk: `None` nothing (a refresh is under way, or it was stamped within `stamp_min`), `Some(None)` a
/// refresh (older than ROOT_SCAN_TTL; the entry is marked), `Some(Some(..))` a comparison of its stamp, made by the caller outside the lock.
fn root_scan_due(entry: &mut CachedRootScan, stamp_min: std::time::Duration) -> Option<Option<(RootStamp, Vec<std::path::PathBuf>, u64)>> {
    if entry.refreshing { return None }
    if entry.at.elapsed() >= ROOT_SCAN_TTL { entry.refreshing = true; return Some(None) }
    if entry.checked.elapsed() < stamp_min { return None }
    entry.checked = std::time::Instant::now();
    Some(Some((entry.stamp.clone(), entry.extra_dirs.clone(), entry.gen)))
}

/// The root's cached scan, refreshed behind the caller when it is older than ROOT_SCAN_TTL or its stamp no longer matches the disk.
/// The stamp is compared at most once per `stamp_min`, and outside the cache's lock: the `stat` calls of one root (slow on a
/// network folder) never hold up the pictures of the others.
fn cached_root_scan_every(root: &str, stamp_min: std::time::Duration) -> RootScan {
    let bgen = crate::files::kicad::project::backend_gen();
    let hit = {
        let mut guard = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
        match guard.get_mut(root) {
            Some(entry) if entry.backend_gen == bgen => match root_scan_due(entry, stamp_min) {
                None => return entry.scan.clone(),
                Some(check) => Some((entry.scan.clone(), entry.gen, check)),
            },
            _ => None,
        }
    };
    let nb_cb = NONBLOCKING_ROOT_SCAN.with(|c| c.borrow().clone());
    if let Some((scan, entry_gen, check)) = hit {
        match check {
            None => spawn_root_refresh(root, entry_gen),
            Some((stamp, extra_dirs, expected_gen)) => {
                if nb_cb.is_some() {
                    // Offload `root_stamp` metadata checks off `state.read`.
                    let root_owned = root.to_string();
                    let _ = std::thread::Builder::new().name("viewer-sources-stamp".into()).spawn(move || {
                        if stamp != root_stamp(&root_owned, &extra_dirs) {
                            let should_refresh = {
                                let mut guard = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
                                match guard.get_mut(&root_owned) {
                                    Some(entry) if entry.gen == expected_gen && !entry.refreshing => {
                                        entry.refreshing = true;
                                        true
                                    }
                                    _ => false,
                                }
                            };
                            if should_refresh {
                                let fresh = scan_root_uncached(&root_owned);
                                let mut g = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
                                install_root_refresh(&mut g, root_owned, expected_gen, fresh);
                            }
                        }
                    });
                } else if stamp != root_stamp(root, &extra_dirs) {
                    let refresh = {
                        // the entry this stamp was read from may have been replaced meanwhile (a refresh, forget_root_scan)
                        let mut guard = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
                        match guard.get_mut(root) {
                            Some(entry) if entry.gen == expected_gen && !entry.refreshing => { entry.refreshing = true; Some(expected_gen) }
                            _ => None,
                        }
                    };
                    if let Some(expected_gen) = refresh { spawn_root_refresh(root, expected_gen); }
                }
            }
        }
        return scan;
    }
    if let Some(cb) = nb_cb {
        warm_root_scan_async_then(root.to_string(), move || cb());
        return RootScan::default();
    }
    let fresh = scan_root_uncached(root);
    let scan = fresh.scan.clone();
    let mut guard = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= ROOT_SCAN_CAP && !guard.contains_key(root) {
        if let Some(oldest) = guard.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone()) {
            guard.remove(&oldest);
        }
    }
    guard.insert(root.to_string(), fresh);
    scan
}

#[cfg(test)]
pub(crate) fn clear_rail_sources_cache() {
    root_scan_cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
    resolve_pro_cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
    files_dir_cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
    shown_gerber_cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
pub(crate) fn forget_root_scan(root: &str) {
    root_scan_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(root);
    resolve_pro_cache().lock().unwrap_or_else(|e| e.into_inner()).retain(|k, _| !k.starts_with(root));
    files_dir_cache().lock().unwrap_or_else(|e| e.into_inner()).retain(|(r, _), _| r != root);
    shown_gerber_cache().lock().unwrap_or_else(|e| e.into_inner()).retain(|(r, _), _| r != root);
}

pub(crate) fn cached_project_files(root: &str) -> crate::files::kicad::project::Files {
    if root.is_empty() {
        return crate::files::kicad::project::read(root);
    }
    cached_root_scan(root).files
}

const RESOLVE_PRO_CAP: usize = 64;
const RESOLVE_PRO_TTL: std::time::Duration = std::time::Duration::from_secs(5);
const RESOLVE_PRO_STAMP_MIN: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 0 } else { 250 });

struct CachedResolvePro {
    pro: Option<String>,
    parent_dir: std::path::PathBuf,
    parent_mtime: Option<std::time::SystemTime>,
    at: std::time::Instant,
    checked: std::time::Instant,
}

fn resolve_pro_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, CachedResolvePro>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, CachedResolvePro>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

const SHOWN_GERBER_CAP: usize = 16;
const SHOWN_GERBER_TTL: std::time::Duration = std::time::Duration::from_secs(5);
const SHOWN_GERBER_STAMP_MIN: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 0 } else { 250 });

struct CachedShownGerber {
    files: Vec<String>,
    made_at: Option<u64>,
    set_mtime: Option<std::time::SystemTime>,
    newest: Option<std::time::SystemTime>,
    at: std::time::Instant,
    checked: std::time::Instant,
}

fn shown_gerber_cache() -> &'static std::sync::Mutex<std::collections::HashMap<(String, String), CachedShownGerber>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<(String, String), CachedShownGerber>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn cached_shown_gerber_set(root: &str, set: &std::path::Path, newest: Option<std::time::SystemTime>) -> (Vec<String>, Option<u64>) {
    let key = (root.to_string(), set.to_string_lossy().into_owned());
    let hit = {
        let mut g = shown_gerber_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = g.get_mut(&key) {
            if e.newest == newest && e.at.elapsed() < SHOWN_GERBER_TTL {
                if e.checked.elapsed() < SHOWN_GERBER_STAMP_MIN {
                    Some((e.files.clone(), e.made_at, None))
                } else {
                    Some((e.files.clone(), e.made_at, Some((e.set_mtime, e.at))))
                }
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some((files, made_at, check)) = hit {
        let valid = match check {
            None => true,
            Some((sm, at)) => {
                if path_mtime(set) == sm {
                    let mut g = shown_gerber_cache().lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(e) = g.get_mut(&key) {
                        if e.at == at { e.checked = std::time::Instant::now(); }
                    }
                    true
                } else {
                    false
                }
            }
        };
        if valid {
            return (files, made_at);
        }
    }
    let (files, made_at) = crate::files::kicad::gerber::shown_set(std::path::Path::new(root), set, newest);
    let set_mtime = path_mtime(set);
    let now = std::time::Instant::now();
    let mut g = shown_gerber_cache().lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= SHOWN_GERBER_CAP && !g.contains_key(&key) {
        if let Some(oldest) = g.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone()) {
            g.remove(&oldest);
        }
    }
    g.insert(key, CachedShownGerber {
        files: files.clone(),
        made_at,
        set_mtime,
        newest,
        at: now,
        checked: now,
    });
    (files, made_at)
}

fn cached_resolve_pro(path: &str) -> Option<String> {
    if path.trim().is_empty() {
        return None;
    }
    let p = std::path::Path::new(path);
    if !p.is_absolute() {
        return crate::files::kicad::embed::resolve_pro(path).ok();
    }
    // Check file-path cache first (avoids even a `stat` / `is_dir()` on repeated calls for `.kicad_pcb` etc.)
    let hit = {
        let mut g = resolve_pro_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = g.get_mut(path) {
            if e.at.elapsed() < RESOLVE_PRO_TTL {
                if e.checked.elapsed() < RESOLVE_PRO_STAMP_MIN {
                    Some((e.pro.clone(), None))
                } else {
                    Some((e.pro.clone(), Some((e.parent_dir.clone(), e.parent_mtime, e.at))))
                }
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some((pro, check)) = hit {
        let valid = match check {
            None => true,
            Some((dir, pm, at)) => {
                if path_mtime(&dir) == pm {
                    let mut g = resolve_pro_cache().lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(e) = g.get_mut(path) {
                        if e.at == at { e.checked = std::time::Instant::now(); }
                    }
                    true
                } else {
                    false
                }
            }
        };
        if valid {
            return pro;
        }
    }
    if p.is_dir() {
        let pro = cached_project_files(&crate::files::kicad::canonical::design_root(path)).pro;
        return (!pro.is_empty()).then_some(pro);
    }
    let pro = crate::files::kicad::embed::resolve_pro(path).ok();
    let parent_dir = p.parent().map(std::path::Path::to_path_buf).unwrap_or_else(|| p.to_path_buf());
    let parent_mtime = path_mtime(&parent_dir);
    let now = std::time::Instant::now();
    {
        let mut g = resolve_pro_cache().lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= RESOLVE_PRO_CAP && !g.contains_key(path) {
            if let Some(oldest) = g.iter().min_by_key(|(_, v)| v.at).map(|(k, _)| k.clone()) {
                g.remove(&oldest);
            }
        }
        g.insert(path.to_string(), CachedResolvePro {
            pro: pro.clone(),
            parent_dir,
            parent_mtime,
            at: now,
            checked: now,
        });
    }
    pro
}

pub fn rail_sources(root: &str) -> RailSources {
    prof!("present.viewer.sources");
    rail_sources_for(root, "", "", "", "")
}

// A history watch names a render request. The selected working document still
// supplies the rail, management panels and embedded-editor availability.
fn working_file(file: &str) -> &str {
    if file.starts_with("git\t") || file.starts_with("diff\n") { "" } else { file }
}

fn rail_sources_for(root: &str, selected: &str, kind: &str, file: &str, sheet: &str) -> RailSources {
    use std::path::Path;
    if root.is_empty() { return RailSources::default(); }
    let RootScan { files, newest, mech, has_project_sch, backends } = cached_root_scan(root);
    let file = working_file(file);
    let board_path = if matches!(kind,"board"|"3d") && !file.is_empty() { file } else if selected.is_empty() { &files.pcb } else { selected };
    let root_sheet = if selected.is_empty() || files.sch.to_ascii_lowercase().ends_with(".schdoc") {
        files.sch.clone()
    } else { schematic_for_board(selected) };
    let sheet_path = if matches!(kind, "schematic"|"split") && !sheet.is_empty() { sheet }
        else if kind == "schematic" && !file.is_empty() { file } else { &root_sheet };
    let doc = |path| {
        let rel = viewer_identity::relative(root,path).unwrap_or_default();
        let exists = !rel.is_empty() && Path::new(root).join(&rel).is_file();
        (rel, exists)
    };
    let (pcb, board) = doc(board_path);
    let (sch, schematic) = doc(sheet_path);
    let gerber_set = newest.as_ref().map(|(path, _)| path.to_string_lossy().into_owned()).unwrap_or_default();
    let docs = json!({"board":pcb, "hasBoard":board, "sheet":sch, "hasSheet":schematic});
    let has_project_sch = if selected.is_empty() && sheet.is_empty() && file.is_empty() {
        !files.pro.is_empty() && schematic
    } else {
        has_project_sch
    };
    RailSources {
        board, schematic, docs, root_sheet,
        mech, gerbers: newest.is_some(), newest,
        altium: crate::files::kicad::project::is_altium(&files),
        pro: files.pro, pcb: files.pcb, sch: files.sch, gerber_set, has_project_sch,
        backends,
    }
}

/// Whether a Split sub-pane (`"schematic"`, `"board"`, `"3d"`) has no local source file to draw: `(empty, next)` when missing, `None` when present or on a far machine.
#[cfg(test)]
fn split_pane_empty(kind: &str, root: &str, picked_board: &str, sheet: &str, far: bool) -> Option<(&'static str, &'static str)> {
    if far || root.is_empty() { return None }
    pane_empty(kind, &rail_sources_for(root, picked_board, "split", "", sheet))
}

fn pane_empty(kind: &str, sources: &RailSources) -> Option<(&'static str, &'static str)> {
    match kind {
        "schematic" if !sources.schematic => Some(("No schematic in this project yet", "Ask an agent to draw one.")),
        "board" | "3d" if !sources.board => Some(("No board in this project yet", "Ask an agent to lay one out.")),
        _ => None,
    }
}

/// `thread.viewer`: the idle template with the page the thread's viewer has open. None for a page not ported.
pub fn viewer_json(st: &State, template: &Value, session: &Value) -> Option<Value> {
    viewer_json_with_defer(st, template, session, false).map(|(v, _)| v)
}

/// Like `viewer_json`, but when `defer_mech` is true and the Mech page is open, elides `viewer.mech`
/// (and any `viewer.tiles.<id>.mech` sharing the same object) as `Value::Null` placeholders and
/// returns `Some(DeferredViewerMech)` backed by the cached `Arc<Value>`.
pub fn viewer_json_with_defer(st: &State, template: &Value, session: &Value, defer_mech: bool) -> Option<(Value, Option<DeferredViewerMech>)> {
    let sel = s(session, "sel");
    // the rail's Simulation entry (desktop: KiCad's Simulator in the pane), whatever page is on show: the frame it opens, where this
    // hub's KiCad embeds it and the thread's project has a schematic (kicad/embed.rs rail_simulation); absent otherwise, and for
    // another machine's thread (nothing to embed here)
    let root = root_of(st, sel);
    let local = !sel.is_empty() && !sel.contains('~');
    let drafts = &session["drafts"];
    let draft = |key: &str| s(drafts, &format!("{key}:{sel}"));
    let kind = if draft("@view.gerbers") == "1" { "gerbers" } else { draft("@view") };
    let sources = std::cell::LazyCell::new(|| if local {
        rail_sources_for(&root, &chosen_board(drafts, sel, &root), kind, draft("@view.file"), draft("@view.sheet"))
    } else { RailSources::default() });
    let mut shown = ShownGerbers::default();
    let (mut v, cached_mech) = viewer_page(st, template, session, &root, || &*sources, &mut shown, defer_mech)?;
    let mut deferred_mech_tiles: Vec<String> = Vec::new();
    // Follow agent: the thread's setting and the last edit's focus (the phones read the same; kicad/follow.rs)
    if !sel.is_empty() && !sel.contains('~') && v["open"].as_str().is_some_and(|o| matches!(o, "board" | "schematic" | "split")) {
        if let Some(o) = v.as_object_mut() { o.insert("follow".into(), crate::files::kicad::follow::picture(sel)); }
    }
    if local {
        if (sources.board || sources.schematic) && !sources.altium && matches!(s(&v, "open"), "review" | "board" | "schematic" | "3d" | "split") {
            let picked = board_file("board", &root, &chosen_board(&session["drafts"], sel, &root));
            let versions = if v["open"] == "review" { s(&session["drafts"], &format!("@rp.versions:{sel}")) } else { "" };
            v["designPanels"] = if picked.is_empty() && !sources.pro.is_empty() {
                panel_scope(&sources.pro, versions)
            } else {
                design_panels(if picked.is_empty() { &root } else { &picked }, versions)
            };
        }
        if v["open"] == "review" && !sources.schematic && v["review"]["tabs"].as_array().is_some_and(|tabs| tabs.iter().any(|t| t["page"] == "bom" && t["on"] == true))
            && s(&session["drafts"], &format!("@rp.versions:{sel}")).is_empty() {
            v["review"]["empty"] = json!({"title":"Nothing to review yet", "next":"Add a schematic to see its parts here."});
        }
        if sources.altium { v["cad"] = json!("altium"); }
        else if circuit_source(&sources.pcb) || circuit_source(&sources.sch) { v["cad"] = json!("tscircuit"); }
        if !root.is_empty() {
            let eb = &sources.backends;
            if eb.available.len() > 1 {
                v["edaBackends"] = json!(eb.available);
                v["edaActive"] = json!(eb.active);
            }
        }
        if let Some(f) = crate::files::kicad::embed::rail_simulation_for(sources.has_project_sch) { if let Some(o) = v.as_object_mut() { o.insert("simFrame".into(), json!(f)); } }
    }
    // A restored template can already show the default set before the thread has a page draft.
    if local && v["gerbers"] == true && shown.has.is_none() && !root.is_empty() {
        shown.has = Some(sources.gerbers);
        if let Some((path, time)) = &sources.newest {
            shown.path = path.to_string_lossy().into_owned();
            shown.made_at = time.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
        }
    }
    // `viewer.layout` + `viewer.tiles`: per-session layout (`@view.layout:<sel>`) parsed once per
    // picture, falling back to derivation from legacy single-page / Split drafts. Zero extra
    // filesystem discovery; linked-machine threads use mirrored values only.
    let mut active_layout = super::layout::Layout::empty();
    let mut had_stored_layout = false;
    if !sel.is_empty() {
        let linked = sel.contains('~');
        let (eff_root_local, default_pcb, default_sch, default_gerber_set) = if local {
            (root.as_str(), sources.pcb.as_str(), sources.sch.as_str(), sources.gerber_set.as_str())
        } else { ("", "", "", "") };
        let linked_root = if linked {
            st.threads.get(sel).map(|t| {
                if !t.worktree.is_empty() { t.worktree.clone() }
                else { st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default() }
            }).unwrap_or_default()
        } else {
            String::new()
        };
        let eff_root = if linked { linked_root.as_str() } else { eff_root_local };
        let drafts = &session["drafts"];
        let picked_board = chosen_board(drafts, sel, eff_root);
        let open = s(&v, "open");
        let picked_sch = if picked_board.is_empty() {
            String::new()
        } else if linked {
            schematic_for_board(&picked_board)
        } else if open == "split" {
            v["panes"].as_array().and_then(|ps| ps.first()).and_then(|sch_pane| {
                if sch_pane["empty"].as_str().is_some_and(|e| !e.is_empty()) {
                    return None;
                }
                let k = sch_pane["key"].as_str().unwrap_or("");
                let prefix = format!("1|{eff_root}|");
                k.strip_prefix(&prefix).filter(|p| !p.is_empty()).map(str::to_string)
            }).unwrap_or_default()
        } else if open == "schematic" {
            let k = v["key"].as_str().unwrap_or("");
            let prefix = format!("1|{eff_root}|");
            if v["empty"].as_str().is_some_and(|e| !e.is_empty()) {
                String::new()
            } else {
                k.strip_prefix(&prefix).filter(|p| !p.is_empty()).map(str::to_string).unwrap_or_default()
            }
        } else {
            String::new()
        };
        if let Some(stored) = parse_stored_layout(drafts, sel) {
            had_stored_layout = true;
            active_layout = stored;
        } else {
            active_layout = super::layout::derive_layout(&super::layout::DeriveInput {
                root: eff_root,
                open,
                diff_on: pages::diff_on(session, sel),
                gerbers: v["gerbers"] == true,
                gerbers_vs_board: v["gerbersVsBoard"] == true,
                file: s(drafts, &format!("@view.file:{sel}")),
                sheet: s(drafts, &format!("@view.sheet:{sel}")),
                picked_board: &picked_board,
                picked_sch: &picked_sch,
                mech_rel: cached_mech.as_ref().map(|m| m.rel.as_str()).unwrap_or_else(|| s(&v["mech"], "rel")),
                files_dir: s(drafts, &format!("@files.dir:{sel}")),
                default_pcb,
                default_sch,
                default_gerber_set,
            });
        }
        v["showToken"] = json!(true); // this hub answers an agent show's token (`view-show`): a desktop without it sends plain `view`
        v["layout"] = serde_json::to_value(&active_layout).unwrap_or(Value::Null);
        if is_tiled(&active_layout, had_stored_layout) {
            v["tiled"] = json!(true);
            // Supply the same child minima used by layout-resize for a local pointer preview.
            let mut limits = serde_json::Map::new();
            if let Some(root) = &active_layout.root { split_limits(root, &mut limits); }
            v["splitLimits"] = Value::Object(limits);
        }
        let src_ref = local.then_some(&*sources);
        let mech_ctx = cached_mech.as_ref().map(|cm| (cm, defer_mech));
        v["tiles"] = build_tiles_picture(&active_layout, eff_root, &v, drafts, src_ref, &shown, linked, mech_ctx, &mut deferred_mech_tiles);
        if had_stored_layout {
            for tile in active_layout.tiles() {
                let row = &mut v["tiles"][&tile.id];
                match tile.kind {
                    super::layout::PageKind::Files => {
                        let mut listing = files_page(st, eff_root, sel, &tile.source);
                        listing["dir"] = json!(tile.source);
                        row["files"] = listing;
                    }
                    super::layout::PageKind::Review => {
                        row["review"] = pages::tile_review(session, sel, &tile.source);
                    }
                    super::layout::PageKind::Diff => { row["diff"] = pages::tile_diff(session, sel); }
                    _ => {}
                }
            }
        }
        // If a stored layout's focused tile is versioned/unresolved, never let top-level legacy `key`/`layers`
        // fall back to live default artwork or expose `.git`/repo paths.
        if had_stored_layout {
            if let Some(fid) = active_layout.focus.as_deref() {
                if active_layout.tile(fid).is_some_and(is_tile_versioned) {
                    if let Some(to) = v["tiles"].get(fid).cloned() {
                        v["key"] = to["key"].clone();
                        v["layers"] = to["layers"].clone();
                        if let Some(err) = to.get("error") {
                            v["error"] = err.clone();
                        }
                    }
                }
            }
        }
    }
    if local {
        let selected = v["choices"].as_array().and_then(|rows| rows.iter().find(|r| r["on"] == true)).and_then(|r| r["value"].as_str());
        let focused_kind = active_layout
            .focus
            .as_deref()
            .and_then(|fid| active_layout.tile(fid))
            .map(|t| {
                if t.kind == super::layout::PageKind::Board
                    && t.overlay.as_ref().is_some_and(|o| o.kind == super::layout::PageKind::Gerbers)
                {
                    "gerbers"
                } else {
                    t.kind.as_str()
                }
            });
        let page = if had_stored_layout {
            focused_kind.unwrap_or("")
        } else if v["gerbers"] == true {
            "gerbers"
        } else {
            selected.unwrap_or_else(|| s(&v, "open"))
        };
        let present: Vec<&str> = active_layout.tiles().iter().map(|t| {
            if t.kind == super::layout::PageKind::Board
                && t.overlay.as_ref().is_some_and(|o| o.kind == super::layout::PageKind::Gerbers)
            {
                "gerbers"
            } else {
                t.kind.as_str()
            }
        }).collect();
        let no_project = st.threads.get(sel).is_some_and(|t| t.project == crate::sidebar::CHATS);
        let mech_has_parts = cached_mech.as_ref().map_or_else(
            || v["mech"]["parts"].as_array().is_some_and(|p| !p.is_empty()),
            |m| m.has_parts,
        );
        let input = rail::RailInput {
            board: !no_project && sources.board, schematic: !no_project && sources.schematic,
            mech: !no_project && (sources.mech || mech_has_parts),
            gerbers: !no_project && v["hasGerbers"].as_bool().unwrap_or(sources.gerbers),
            simulation: !no_project && v["simFrame"].is_string(), altium: !no_project && sources.altium,
            no_project, page, diff: !no_project && pages::diff_on(session, sel),
            present: &present,
            findings: if !no_project && (sources.board || sources.schematic) { crate::files::kicad::checkrun::open_findings_for_pro(&sources.pro) } else { (0, false) },
        };
        let has = json!({"board":input.board, "schematic":input.schematic, "mech":input.mech, "gerbers":input.gerbers});
        let rail_val = rail::rail(input);
        v["rail"] = rail_val;
        v["has"] = has;
    }
    if let identity @ Value::Object(_) = header_identity(st, session, &v, &root, &sources, &shown, cached_mech.as_ref()) { v["identity"] = identity; }
    let deferred = if defer_mech {
        cached_mech.map(|cm| DeferredViewerMech {
            id: cm.mech_id,
            value: cm.value,
            tile_ids: deferred_mech_tiles,
        })
    } else {
        None
    };
    Some((v, deferred))
}
#[path="viewer_identity.rs"]
mod viewer_identity;

/// Gather source facts for the page, then format them without filesystem access.
fn header_identity(st: &State, session: &Value, viewer: &Value, root: &str, rail: &RailSources, shown: &ShownGerbers, cached_mech: Option<&CachedMech>) -> Value {
    let sel = s(session,"sel");
    let gerbers = viewer["gerbers"] == true;
    let page = if pages::diff_on(session,sel) { "diff" } else if gerbers { "gerbers" } else { s(viewer,"open") };
    if page.is_empty() { return Value::Null }
    let far = sel.contains('~');
    let draft = |key: &str| s(&session["drafts"],&format!("{key}:{sel}"));
    let file = working_file(draft("@view.file"));
    let sheet = draft("@view.sheet");
    let selected = chosen_board(&session["drafts"], sel, &root);
    let context = super::identity_context::facts(st, session, sel, &rail.docs);
    let docs = if far { &context } else { &rail.docs };
    let root_sheet = if !far { rail.root_sheet.clone() } else if selected.is_empty() { s(docs,"sheet").to_owned() } else {
        schematic_for_board(&selected)
    };
    let mut board: &str = if selected.is_empty() { s(docs,"board") } else { &selected };
    let mut schematic = root_sheet.as_str();
    if !file.is_empty() {
        match page { "board"|"3d"=>board=file, "schematic"=>schematic=file, _=>{} }
    }
    if !sheet.is_empty() { schematic=sheet; }
    let history = !gerbers && matches!(page, "board" | "schematic" | "3d" | "diff");
    let historical = if history { s(&context,"historyRel") } else { "" };
    if !historical.is_empty() {
        match page { "board" | "3d" => board = historical, "schematic" => schematic = historical, _ => {} }
    }
    let sources = viewer_identity::Sources { root:&root, board, schematic, root_sheet:&root_sheet,
        has_board:docs["hasBoard"].as_bool(), has_sheet:docs["hasSheet"].as_bool(), has_set:shown.has,
        file, sheet, directory:draft("@files.dir"), set:&shown.path, made_at:shown.made_at,
        mech_rel: cached_mech.map(|m| m.rel.as_str()).unwrap_or_else(|| s(&viewer["mech"], "rel")) };
    let mut id = viewer_identity::identity(page,viewer,&sources,&|rel| {
        if !historical.is_empty() && historical == rel { return Some(true) }
        if page == "gerbers" { return shown.has }
        if docs["board"] == rel { return docs["hasBoard"].as_bool() }
        if docs["sheet"] == rel { return docs["hasSheet"].as_bool() }
        if far { return super::identity_context::far_exists(sel,rel) }
        if page == "mech" {
            if let Some(cm) = cached_mech {
                if cm.rel == rel { return Some(cm.rel_in_parts) }
                return Some(cm.value["parts"].as_array()?.iter().any(|p| p["value"] == rel));
            }
            return Some(viewer["mech"]["parts"].as_array()?.iter().any(|p| p["value"] == rel))
        }
        if page == "files" { return (viewer["files"]["ready"] == true).then(|| viewer["files"]["error"] == "") }
        // fm-open checked the local file when it selected this preview.
        if matches!(page, "text" | "image" | "pdf") { return Some(viewer["file"]["name"].is_string()) }
        None
    });
    if history && !s(&context,"version").is_empty() { id["version"] = context["version"].clone(); }
    if history && context["comparison"].is_object() {
        let pair = &context["comparison"];
        id["scope"] = json!(format!("{} → {}",s(pair,"from"),s(pair,"to")));
    }
    if page == "browser" {
        for (value,field) in [("browserTitle","title"),("browserUrl","url")] {
            if !s(&context,value).is_empty() { id[field] = context[value].clone(); }
        }
    }
    id
}

/// Outcome of a `layout-*` or `viewer_show_action` call.
pub enum LayoutOut {
    Ok(ViewOut),
    Refused {
        code: &'static str,
        key: &'static str,
        text: &'static str,
    },
}

/// An agent's show (`viewer_show`): the hub issues a token with the push; a desktop that knows the protocol (the picture says `showToken`) answers
/// `view-show` with the kind, the full source path and the token UNCHANGED, and nothing is inferred for any other answer: a plain `view` is always
/// main's `view`.
///
/// A token is applied at most once per session (a client), only while it is its thread's newest show (a newer show supersedes it) and for
/// `TOKEN_LIFE` after it was issued; several sessions on a thread may each apply one broadcast once. The table is bounded.
#[derive(Clone, Debug, PartialEq)]
pub enum ShowOutcome { Pending, Applied, Refused(String) }
struct ShowRec { thread: String, kind: String, path: String, issued: std::time::Instant, applied_by: std::collections::HashSet<u64>, outcomes: std::collections::HashMap<u64, ShowOutcome>, resolved: std::collections::HashMap<u64, (String, String)> }
struct Shows { next: u64, recs: std::collections::BTreeMap<u64, ShowRec>, newest: std::collections::HashMap<String, u64> }
/// How long a pushed show can still be applied.
pub const TOKEN_LIFE: std::time::Duration = std::time::Duration::from_secs(20);
/// Tests share this one table (about 100 tokens across the hub's tests): a test that issues many must use a `Shows` of its own (as
/// `bounded_len_for_test` does), or it evicts the tokens tests running beside it have just applied.
const TOKEN_MAX: usize = 128;
/// Tests: the show table is the process's, and a test that floods it (the bound) evicts another's tokens mid-test. The flooding test holds this
/// alone; every test that issues shows holds it shared (they still run beside each other).
#[cfg(test)] pub(crate) static SHOWS_TEST_LOCK: std::sync::RwLock<()> = std::sync::RwLock::new(());
#[cfg(test)] pub(crate) fn shows_shared() -> std::sync::RwLockReadGuard<'static, ()> { SHOWS_TEST_LOCK.read().unwrap_or_else(|e| e.into_inner()) }
#[cfg(test)] pub(crate) fn shows_alone() -> std::sync::RwLockWriteGuard<'static, ()> { SHOWS_TEST_LOCK.write().unwrap_or_else(|e| e.into_inner()) }
fn shows_map() -> &'static std::sync::Mutex<Shows> {
    static MAP: std::sync::OnceLock<std::sync::Mutex<Shows>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| std::sync::Mutex::new(Shows::new()))
}
impl Shows {
    fn new() -> Self { Shows { next: 1, recs: Default::default(), newest: Default::default() } }
    /// A record for a show of `kind`/`path` to `thread` (its number), the thread's newest; the table stays bounded.
    fn issue(&mut self, thread: &str, kind: &str, path: &str, at: std::time::Instant) -> u64 {
        let n = self.next; self.next += 1;
        self.recs.insert(n, ShowRec { thread: thread.into(), kind: kind.into(), path: path.into(), issued: at, applied_by: Default::default(), outcomes: Default::default(), resolved: Default::default() });
        self.newest.insert(thread.to_string(), n);
        // bounded: what expired goes, then the oldest beyond the cap
        let now = std::time::Instant::now();
        let dead: Vec<u64> = self.recs.iter().filter(|(_, r)| now.duration_since(r.issued) > TOKEN_LIFE * 3).map(|(k, _)| *k).collect();
        for k in dead { self.recs.remove(&k); }
        while self.recs.len() > TOKEN_MAX { let first = *self.recs.keys().next().unwrap(); self.recs.remove(&first); }
        let live: std::collections::HashSet<u64> = self.recs.keys().copied().collect();
        self.newest.retain(|_, n| live.contains(n));
        n
    }
}
fn token_id(token: &str) -> Option<u64> { token.strip_prefix("show-")?.parse().ok() }
/// A token for a push of `kind`/`path` to `thread`; it supersedes the thread's earlier shows.
pub fn issue_show(thread: &str, kind: &str, path: &str) -> String { issue_show_at(thread, kind, path, std::time::Instant::now()) }
fn issue_show_at(thread: &str, kind: &str, path: &str, at: std::time::Instant) -> String {
    let n = shows_map().lock().unwrap_or_else(|e| e.into_inner()).issue(thread, kind, path, at);
    format!("show-{n}")
}
/// A refusal any session recorded for the token (its reason), if there is one: the agent is told it whatever else was seen.
pub fn show_refusal_of(token: &str) -> Option<String> {
    let m = shows_map().lock().unwrap_or_else(|e| e.into_inner());
    token_id(token).and_then(|n| m.recs.get(&n)).and_then(|r| r.outcomes.values().find_map(|o| if let ShowOutcome::Refused(w) = o { Some(w.clone()) } else { None }))
}
/// The board and schematic a session resolved an agent's Split show to (what it applied; the read-back checks those).
pub fn show_resolved(token: &str, client: u64) -> Option<(String, String)> {
    let m = shows_map().lock().unwrap_or_else(|e| e.into_inner());
    token_id(token).and_then(|n| m.recs.get(&n)).and_then(|r| r.resolved.get(&client).cloned())
}
/// Whether `client` applied the token (it has an outcome from that session, and it was not a refusal).
pub fn show_applied_by(token: &str, client: u64) -> bool {
    let m = shows_map().lock().unwrap_or_else(|e| e.into_inner());
    token_id(token).and_then(|n| m.recs.get(&n)).is_some_and(|r| r.outcomes.get(&client) == Some(&ShowOutcome::Applied))
}
/// Whether `session` (a client) may apply `token` now, and if so mark it applied: the hub's, for this thread with this kind and path, the thread's
/// newest, unexpired, and not applied by this session before.
fn take_token(token: &str, thread: &str, kind: &str, path: &str, session: u64, now: std::time::Instant) -> bool {
    let mut m = shows_map().lock().unwrap_or_else(|e| e.into_inner());
    let Some(n) = token_id(token) else { return false };
    if m.newest.get(thread) != Some(&n) { return false }
    let Some(r) = m.recs.get_mut(&n) else { return false };
    if r.thread != thread || r.kind != kind || r.path != path || now.duration_since(r.issued) > TOKEN_LIFE || r.applied_by.contains(&session) { return false }
    r.applied_by.insert(session);
    true
}
/// The outcome of `session`'s answer (kept per session: a refusal by one is never hidden by another's success).
fn record_outcome(token: &str, session: u64, out: ShowOutcome) {
    let mut m = shows_map().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = token_id(token).and_then(|n| m.recs.get_mut(&n)) { r.outcomes.insert(session, out); }
}
/// (tests) a desktop's refusal of a token, as `view_show_token` records it.
#[cfg(test)]
pub fn test_refuse(token: &str, session: u64, why: &str) { record_outcome(token, session, ShowOutcome::Refused(why.into())) }
/// (tests) a token issued at a given time.
#[cfg(test)]
pub fn issue_show_at_for_test(thread: &str, kind: &str, path: &str, at: std::time::Instant) -> String { issue_show_at(thread, kind, path, at) }
/// (tests) how many records a table of its own holds after `n` shows to as many threads: the bound, checked without flooding the shared table
/// (400 shows there evicted the tokens other tests running at the same time had just applied).
#[cfg(test)]
pub fn bounded_len_for_test(n: usize) -> usize {
    let mut m = Shows::new(); let now = std::time::Instant::now();
    for i in 0..n { m.issue(&format!("tb{i}"), "files", "", now); }
    m.recs.len()
}
/// (tests) a desktop's answer applying a token.
#[cfg(test)]
pub fn test_applied(token: &str, session: u64) { record_outcome(token, session, ShowOutcome::Applied) }
/// The frame the hub pushes to every desktop for an agent's show.
pub fn show_push(thread: &str, kind: &str, shown: &str) -> Value {
    json!({"t":"view","thread":thread,"path":shown,"kind":kind,"token":issue_show(thread, kind, shown)})
}
/// `view-show` with a token: the token is checked against the raw tuple it was issued for, then the page the NORMALIZED kind names is shown
/// with the source the path names (never a close, never the project's default in place of the named file); the outcome is kept for the agent's
/// read-back (a refusal says why).
pub fn view_show_token(st: &State, hub: &str, session: &Value, client_id: Option<u64>, locale: &str, kind: &str, path: &str, token: &str) -> Option<LayoutOut> {
    view_show_token_at(st, hub, session, client_id, locale, kind, path, token, std::time::Instant::now())
}
fn view_show_token_at(st: &State, hub: &str, session: &Value, client_id: Option<u64>, locale: &str, kind: &str, path: &str, token: &str, now: std::time::Instant) -> Option<LayoutOut> {
    let sel = s(session, "sel");
    if !take_token(token, sel, kind, path, client_id.unwrap_or(0), now) { return Some(LayoutOut::Ok(ViewOut { patch: json!({}), before: vec![], boards_look: false })) }
    let who = client_id.unwrap_or(0);
    let out = viewer_show_action(st, hub, session, client_id, locale, kind, path);
    match &out {
        Some(LayoutOut::Ok(_)) => {
            record_outcome(token, who, ShowOutcome::Applied);
            if show_kind(kind, path) == "split" {
                let (root, linked) = (if sel.contains('~') { st.threads.get(sel).map(|t| if !t.worktree.is_empty() { t.worktree.clone() } else { st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default() }).unwrap_or_default() } else { root_of(st, sel) }, sel.contains('~'));
                let pair = split_sources(session, &root, linked, path);
                let mut m = shows_map().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(r) = token_id(token).and_then(|n| m.recs.get_mut(&n)) { r.resolved.insert(who, pair); }
            }
        }
        Some(LayoutOut::Refused { text, .. }) => record_outcome(token, who, ShowOutcome::Refused(text.to_string())),
        None => {}
    }
    out
}
/// The viewer page an agent's show names (`kind` and `path` as the tool took them).
pub fn show_kind(kind: &str, path: &str) -> String {
    let l = path.to_ascii_lowercase();
    let model = is_model(path);
    match kind {
        "board" | "pcb" => "board",
        "schematic" | "sch" => "schematic",
        "3d" if model => "mech",
        "" if circuit_source(&l) || l.ends_with(".kicad_pcb") || l.ends_with(".pcbdoc") => "board",
        "" if l.ends_with(".kicad_sch") || l.ends_with(".schdoc") => "schematic",
        "" if model => "mech",
        k => k,
    }.to_string()
}
/// The project's own board, schematic and newest Gerber set (absolute; "" for none): what a show or a report with no source stands for.
#[derive(Clone, Debug, Default)]
pub struct ShowDefaults { pub root: String, pub pcb: String, pub sch: String, pub set: String }
/// What a show asks of the viewer: the page and its source (an absolute file; a Mech part's path from the root; a Files folder from the root;
/// "" for a page with no source). A named file the Files tab previews is the page `file` (the preview kinds), not `files`.
#[derive(Clone, Debug, PartialEq)]
pub struct ShowWant { pub kind: String, pub source: String }
fn trim_end(p: &str) -> String { p.trim_end_matches('/').to_string() }
/// The percent-decoded `path=` of a preview's `/img?path=` url.
fn url_path(url: &str) -> String {
    let q = url.split_once("path=").map_or("", |x| x.1).split('&').next().unwrap_or("");
    let b = q.as_bytes(); let mut out = Vec::new(); let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() { if let Ok(v) = u8::from_str_radix(&q[i + 1..i + 3], 16) { out.push(v); i += 3; continue } }
        out.push(b[i]); i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
pub fn show_want(kind: &str, shown: &str, root: &str, d: &ShowDefaults) -> ShowWant {
    let mut nk = show_kind(kind, shown);
    let l = shown.to_ascii_lowercase();
    let pcb = circuit_source(&l) || l.ends_with(".kicad_pcb") || l.ends_with(".pcbdoc");
    let sch = circuit_source(&l) || l.ends_with(".kicad_sch") || l.ends_with(".schdoc");
    let source = match nk.as_str() {
        "board" | "3d" | "split" => if pcb { trim_end(&abs_of(root, shown)) } else { d.pcb.clone() },
        "schematic" => if sch { trim_end(&abs_of(root, shown)) } else { d.sch.clone() },
        "mech" => rel_in(root, shown),
        "gerbers" => if shown.is_empty() { d.set.clone() } else { trim_end(&abs_of(root, shown)) },
        "files" | "image" | "pdf" | "text" => {
            if shown.is_empty() { nk = "files".into(); String::new() }
            else if crate::files::fm::preview(crate::files::fm::last(shown)).is_empty() { nk = "files".into(); rel_in(root, shown) }
            else { nk = "file".into(); trim_end(&abs_of(root, shown)) }
        }
        _ => String::new(),
    };
    ShowWant { kind: nk, source }
}
/// Whether the page a client reports (`viewer.state`: `open`, `key`, `part`, `gerbers`, Split's `panes`, Files' `dir` and a preview's `file`) is exactly
/// the one `want` names: the page, and its source compared whole (a key with no path is the project's own file, resolved to its name first). Already
/// showing counts. A report with no page, no key or an empty one never matches a page that has a source; only Browser and Review, and Files with no
/// folder named, match by page alone.
/// A path in one shape for comparing: `/` for `\`, no trailing `/`.
fn norm_path(p: &str) -> String { p.replace('\\', "/").trim_end_matches('/').to_string() }
/// Two paths name the same file as the hub compares them: the same text in one separator shape, and on Windows without regard to case (the project's own file
/// comes from the platform's `Path::join`, a path an agent names or the viewer draws may come with `/`). (From #1473, the agent-show lane's.)
fn path_eq(a: &str, b: &str) -> bool { let (a, b) = (norm_path(a), norm_path(b)); if cfg!(windows) { a.eq_ignore_ascii_case(&b) } else { a == b } }
pub fn show_settled(want: &ShowWant, report: &Value, d: &ShowDefaults) -> bool { show_settled_with(want, report, d, None) }
/// `show_settled`, with the board and schematic the session resolved a Split show to (else the board asked and its sibling).
pub fn show_settled_with(want: &ShowWant, report: &Value, d: &ShowDefaults, resolved: Option<&(String, String)>) -> bool {
    let open = report["open"].as_str().or_else(|| report["kind"].as_str()).unwrap_or("");
    let gerbers = report["gerbers"] == true;
    let kind_ok = match want.kind.as_str() {
        "gerbers" => open == "board" && gerbers,
        "board" => open == "board" && !gerbers,
        "file" => matches!(open, "image" | "pdf" | "text"),
        // no folder named: any Files-family page (a preview that was already open is the show's no-op)
        "files" if want.source.is_empty() => matches!(open, "files" | "image" | "pdf" | "text"),
        // a stored layout reports its tiles, and its page is the focused tile's: Split is read off the tiles
        "split" if report["tiles"].is_array() => true,
        k => !open.is_empty() && open == k,
    };
    if !kind_ok { return false }
    let path_of = |key: &str| -> Option<String> { let mut it = key.splitn(3, '|'); it.next()?; it.next()?; it.next().map(str::to_string) };
    let key_path = || -> Option<String> { path_of(report["key"].as_str().filter(|k| !k.is_empty())?) };
    let default_of = |kind: &str| match kind { "schematic" => d.sch.as_str(), "gerbers" => d.set.as_str(), _ => d.pcb.as_str() };
    let resolve_path = |p: Option<String>, kind: &str| -> Option<String> { let p = p?; Some(if p.is_empty() { default_of(kind).to_string() } else { trim_end(&p) }) };
    match want.kind.as_str() {
        "board" | "3d" | "schematic" | "gerbers" => {
            if want.source.is_empty() { return false }
            resolve_path(key_path(), &want.kind).is_some_and(|have| !have.is_empty() && path_eq(&have, &want.source))
        }
        // Split settles on the board its panes draw: the pane keyed `0|`, not the Split's own key
        "split" => {
            if want.source.is_empty() { return false }
            // a stored layout is reported by its tiles ("kind\tsource", the source from the project's root): it holds the Board (and Schematic) asked for
            if let Some(tiles) = report["tiles"].as_array() {
                // the tiles the desktop reports are the VISIBLE ones ("kind\tsource"): the Board asked for and the Schematic that is its sibling
                let rel = rel_in(&d.root, &want.source);
                let (board, sch) = resolved.cloned().unwrap_or_else(|| (rel.clone(), if rel.is_empty() { String::new() } else { schematic_for_board(&rel) }));
                let board = if board.is_empty() { rel } else { board };
                let has = |kind: &str, src: &str| tiles.iter().filter_map(Value::as_str).any(|t| t.split_once('\t').is_some_and(|(k, s)| k == kind && (src.is_empty() || path_eq(s, src))));
                return has("board", &board) && has("schematic", &sch);
            }
            let pane = report["panes"].as_array().and_then(|ps| ps.iter().filter_map(Value::as_str).find(|k| k.starts_with("0|")));
            resolve_path(pane.and_then(path_of), "board").is_some_and(|have| !have.is_empty() && path_eq(&have, &want.source))
        }
        "mech" => report["part"].as_str().is_some_and(|p| !p.is_empty() && p == want.source),
        "files" => want.source.is_empty() || report["dir"].as_str().is_some_and(|d| path_eq(d, &want.source)),
        "file" => report["file"].as_str().filter(|u| !u.is_empty()).is_some_and(|u| path_eq(&url_path(u), &want.source)),
        _ => true,
    }
}

/// Cached Gerber-set member availability resolved when layout or watch changes (never during picture rendering): (root, set) -> (has members, when it was last
/// resolved). Bounded: at most `GERBER_PER_ROOT` entries a project and `GERBER_TOTAL` in all, the least recently resolved leaving first, the sets some live
/// session's layout names (`refs`: per owner, the sets its layout holds) last of all; a referenced set that has to go is resolved again when it is next needed.
const GERBER_PER_ROOT: usize = 16;
const GERBER_TOTAL: usize = 256;
const GERBER_OWNERS: usize = 256;
struct GerberCache { seq: u64, map: std::collections::HashMap<(String, String), (bool, u64)>, refs: std::collections::BTreeMap<(u64, String), (u64, std::collections::BTreeSet<String>)> }
fn gerber_set_state() -> &'static std::sync::Mutex<GerberCache> {
    static MAP: std::sync::OnceLock<std::sync::Mutex<GerberCache>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| std::sync::Mutex::new(GerberCache { seq: 0, map: Default::default(), refs: Default::default() }))
}
fn gerber_referenced(c: &GerberCache, root: &str, set: &str) -> bool { c.refs.iter().any(|((_, r), (_, sets))| r == root && sets.contains(set)) }
/// The keys to drop to bring `keys` to `keep` entries: the unreferenced, oldest first, then the referenced, oldest first.
fn gerber_victims(c: &GerberCache, mut keys: Vec<(String, String)>, keep: usize) -> Vec<(String, String)> {
    if keys.len() <= keep { return vec![] }
    keys.sort_by_key(|k| (gerber_referenced(c, &k.0, &k.1), c.map.get(k).map_or(0, |v| v.1)));
    let n = keys.len() - keep;
    keys.into_iter().take(n).collect()
}
fn gerber_put(c: &mut GerberCache, root: &str, rel: &str, ok: bool) {
    c.seq += 1;
    let at = c.seq;
    c.map.insert((root.to_string(), rel.to_string()), (ok, at));
    // a project's own bound, then the whole
    let mine: Vec<(String, String)> = c.map.keys().filter(|(r, _)| r == root).cloned().collect();
    // (a project's bound grows with the live layouts that name its sets: each holds at most MAX_TILES of them, so what live layouts need is never over the bound)
    let owners = c.refs.keys().filter(|(_, r)| r == root).count();
    let per_root = GERBER_PER_ROOT.max(owners * super::layout::MAX_TILES).min(GERBER_TOTAL);
    for k in gerber_victims(c, mine, per_root) { c.map.remove(&k); }
    let all: Vec<(String, String)> = c.map.keys().cloned().collect();
    for k in gerber_victims(c, all, GERBER_TOTAL) { c.map.remove(&k); }
}
fn has_gerber_members(root: &str, set_rel: &str) -> bool {
    if root.is_empty() || set_rel.is_empty() { return false; }
    let root_p = std::path::Path::new(root);
    crate::files::fm::contained(root_p, set_rel)
        .is_some_and(|p| !crate::files::kicad::gerber::set_files_in(&p, Some(root_p)).is_empty())
}
/// The Gerber sets of the tiles of a layout (root-relative).
fn layout_gerber_sets(layout: &super::layout::Layout) -> std::collections::BTreeSet<String> {
    use super::layout::PageKind;
    layout.tiles().into_iter().filter_map(|tile| {
        let is_gvb = tile.kind == PageKind::Board && tile.overlay.as_ref().is_some_and(|ov| ov.kind == PageKind::Gerbers);
        let set_rel = if is_gvb { tile.overlay.as_ref().map(|ov| ov.source.as_str()).unwrap_or("") } else if tile.kind == PageKind::Gerbers { tile.source.as_str() } else { "" };
        (!set_rel.is_empty()).then(|| set_rel.to_string())
    }).collect()
}
/// Resolve contained Gerber members for the Gerber tiles of `owner`'s layout and keep the results in state; the owner's references are what its layout names now
/// (another session's sets are never dropped for it).
pub fn refresh_gerber_sets_for(owner: u64, root: &str, layout: &super::layout::Layout) {
    if root.is_empty() { return; }
    let sets = layout_gerber_sets(layout);
    let updates: Vec<(String, bool)> = sets.iter().map(|r| (r.clone(), has_gerber_members(root, r))).collect();
    let mut c = gerber_set_state().lock().unwrap_or_else(|e| e.into_inner());
    c.seq += 1;
    let at = c.seq;
    if sets.is_empty() { c.refs.remove(&(owner, root.to_string())); } else { c.refs.insert((owner, root.to_string()), (at, sets)); }
    while c.refs.len() > GERBER_OWNERS { let oldest = c.refs.iter().min_by_key(|(_, v)| v.0).map(|(k, _)| k.clone()); if let Some(k) = oldest { c.refs.remove(&k); } else { break } }
    for (rel, ok) in &updates { gerber_put(&mut c, root, rel, *ok); }
}
/// `refresh_gerber_sets_for` for an owner that is not a session (tests).
pub fn refresh_gerber_sets(root: &str, layout: &super::layout::Layout) { refresh_gerber_sets_for(0, root, layout) }
/// Re-check all tracked Gerber sets under `root` when a watch updates.
pub fn refresh_gerber_sets_for_root(root: &str) {
    if root.is_empty() { return; }
    let keys: Vec<String> = {
        let c = gerber_set_state().lock().unwrap_or_else(|e| e.into_inner());
        c.map.keys().filter(|(r, _)| r == root).map(|(_, rel)| rel.clone()).collect()
    };
    if keys.is_empty() { return; }
    let updates: Vec<(String, bool)> = keys.into_iter().map(|rel| { let ok = has_gerber_members(root, &rel); (rel, ok) }).collect();
    let mut c = gerber_set_state().lock().unwrap_or_else(|e| e.into_inner());
    for (rel, ok) in &updates { gerber_put(&mut c, root, rel, *ok); }
}
/// Whether the set has Gerber members: from the cache, else resolved now and kept (a referenced set the caps dropped is never answered by the project's
/// availability as a whole).
fn gerber_set_resolved(root: &str, set_rel: &str) -> bool {
    if let Some(ok) = cached_gerber_set_exists(root, set_rel) { return ok }
    let ok = has_gerber_members(root, set_rel);
    let mut c = gerber_set_state().lock().unwrap_or_else(|e| e.into_inner());
    gerber_put(&mut c, root, set_rel, ok);
    ok
}
fn cached_gerber_set_exists(root: &str, set_rel: &str) -> Option<bool> {
    let c = gerber_set_state().lock().unwrap_or_else(|e| e.into_inner());
    c.map.get(&(root.to_string(), set_rel.to_string())).map(|(ok, _)| *ok)
}

/// Real legacy open page: reads `@view:<sel>`, falling back to `info["view.kind:<sel>"] == "review"`
/// because `pages::open_review` stores Review in `info` with `@view:<sel>` cleared.
fn legacy_open<'a>(session: &'a Value, sel: &str) -> &'a str {
    let d_open = s(&session["drafts"], &format!("@view:{sel}"));
    if !d_open.is_empty() {
        d_open
    } else if s(&session["info"], &format!("view.kind:{sel}")) == "review" {
        "review"
    } else {
        ""
    }
}

fn is_tile_versioned(t: &super::layout::Tile) -> bool {
    t.unresolved_version
        || t.version.is_some()
        || t.overlay.as_ref().is_some_and(|ov| ov.version.is_some())
}

/// Root-relative / opaque tile plot key that NEVER exposes absolute paths, `.git` dirs, or repo tops.
fn opaque_tile_key(tile: &super::layout::Tile, root: &str) -> String {
    let rel = super::layout::sanitize_rel(root, &tile.source);
    let prefix = if is_tile_versioned(tile) { "hist" } else { "tile" };
    let base = if let Some(v) = &tile.version {
        format!("{prefix}:{}:{}:{}:{}", tile.kind.as_str(), v.source_id, v.id, rel)
    } else if tile.unresolved_version {
        format!("{prefix}:{}:unresolved:{}", tile.kind.as_str(), rel)
    } else {
        format!("{prefix}:{}:{}", tile.kind.as_str(), rel)
    };
    if let Some(ov) = &tile.overlay {
        let ov_rel = super::layout::sanitize_rel(root, &ov.source);
        let ov_ver = ov.version.as_ref().map(|v| format!("{}:{}", v.source_id, v.id)).unwrap_or_else(|| "live".into());
        format!("{base}:ov:{}:{}:{}", ov.kind.as_str(), ov_ver, ov_rel)
    } else {
        base
    }
}

/// Whether a session is in multi-tile mode: its STORED layout holds two or more tiles. Everything in the picture that depends on it (`viewer.tiled`, the split limits,
/// the design strip's condition) derives from this one predicate.
pub fn is_tiled(layout: &super::layout::Layout, stored: bool) -> bool { stored && layout.tiles().len() >= 2 }

/// Parse `@view.layout:<sel>` when it holds a multi-tile layout (`>= 2` tiles) OR a single
/// versioned/unresolved tile (so historical error identity survives handoff and never reverts to live artwork).
fn parse_stored_layout(drafts: &Value, sel: &str) -> Option<super::layout::Layout> {
    let raw = s(drafts, &format!("@view.layout:{sel}"));
    if raw.is_empty() {
        return None;
    }
    let l = serde_json::from_str::<super::layout::Layout>(raw).ok()?;
    let ts = l.tiles();
    let keep = ts.len() >= 2 || (ts.len() == 1 && ts.iter().all(|t| is_tile_versioned(t)));
    keep.then_some(l)
}

fn set_tile_explicit(node: &mut super::layout::Node, target: &str, explicit: bool) {
    match node {
        super::layout::Node::Tile(t) if t.id == target => t.explicit = explicit,
        super::layout::Node::Tile(_) => {}
        super::layout::Node::Split { a, b, .. } => {
            set_tile_explicit(a, target, explicit);
            set_tile_explicit(b, target, explicit);
        }
    }
}

fn is_exact_split_preset(layout: &super::layout::Layout) -> bool {
    use super::layout::{Axis, Node, PageKind};
    let Some(Node::Split { axis: Axis::Row, a, b, .. }) = &layout.root else {
        return false;
    };
    let Node::Tile(sch) = a.as_ref() else {
        return false;
    };
    let Node::Split { axis: Axis::Col, a: pcb_node, b: solid_node, .. } = b.as_ref() else {
        return false;
    };
    let (Node::Tile(pcb), Node::Tile(solid)) = (pcb_node.as_ref(), solid_node.as_ref()) else {
        return false;
    };
    sch.kind == PageKind::Schematic
        && pcb.kind == PageKind::Board
        && solid.kind == PageKind::Solid3d
        && sch.version.is_none()
        && sch.overlay.is_none()
        && pcb.version.is_none()
        && pcb.overlay.is_none()
        && solid.version.is_none()
        && solid.overlay.is_none()
        && pcb.source == solid.source
}

/// Resolve the hub's KiCad guard for this session on `root`/`picked_board_abs` ONLY from live
/// `embed` runtime state for this project (never from request-session `info`). No holder → no lock;
/// a dialog of another project does not lock this one.
fn hub_kicad_guard(
    layout: &super::layout::Layout,
    root: &str,
    picked_board_abs: &str,
    client_id: Option<u64>,
    client_locked: Option<&str>,
    client_kicad_tile: Option<&str>,
    linked: bool,
) -> super::layout::KicadGuard {
    let (hub_rt, hub_dialog_open) = if !linked && !root.is_empty() {
        let rt = crate::files::kicad::embed::runtime_picture(root, picked_board_abs);
        let pro = if picked_board_abs.is_empty() {
            cached_resolve_pro(root)
        } else {
            cached_resolve_pro(picked_board_abs)
        };
        let dlg = pro
            .as_deref()
            .map(crate::files::kicad::embed::session_state)
            .is_some_and(|st| st["dialogs"].as_array().is_some_and(|ds| !ds.is_empty()));
        (Some(rt), dlg)
    } else {
        (None, false)
    };
    super::layout::resolve_kicad_guard(
        layout,
        hub_rt.as_ref(),
        hub_dialog_open,
        client_id,
        client_locked,
        client_kicad_tile,
    )
}

/// Build a project-scoped `VersionSourceMap` for `root` (`.git` and `.backplane/history.git`).
fn project_version_resolver(root: &str) -> super::layout::VersionSourceMap {
    let mut map = super::layout::VersionSourceMap::new();
    let top = root.trim_end_matches('/');
    if !top.is_empty() {
        map.register(format!("{top}/.git"), top);
        map.register(format!("{top}/.backplane/history.git"), top);
    }
    map
}

/// The ONE writer for per-session `@view.layout:<sel>`, its legacy `@view:<sel>` projection,
/// Diff/Review `pages.rs` transitions, and the focused tile's `kicad.watch` transition + `@view.at`.
///
/// When `geometry_only` is `true` (`layout-resize`, `layout-maximize`, `layout-restore`, or a
/// structural move/swap that keeps the focused tile identical), emits ZERO watch commands and
/// does NOT call `pages::leave` (so resizing with Diff or Review up never dismisses it).
fn commit_layout(st: &State, hub: &str, session: &Value, sel: &str, root: &str, next: &super::layout::Layout, geometry_only: bool, owner: u64) -> ViewOut {
    commit_layout_force(st, hub, session, sel, root, next, geometry_only, false, owner)
}

/// `commit_layout` that, when `force` (a Retry), sends the focused tile's watch even when its key is already the one on show, with `force:true`
/// (the hub re-reads a failed unchanged source), as main's Retry does for a live page. A leave to one tile leaves nothing of the layout's
/// pages behind: whichever writer made the single page, the file, sheet and Gerber drafts it did not set are cleared.
fn commit_layout_force(st: &State, hub: &str, session: &Value, sel: &str, root: &str, next: &super::layout::Layout, geometry_only: bool, force: bool, owner: u64) -> ViewOut {
    let had_stored = !s(&session["drafts"], &format!("@view.layout:{sel}")).is_empty();
    let prev_multi = parse_stored_layout(&session["drafts"], sel).is_some_and(|l| l.tiles().len() >= 2);
    let ts = next.tiles();
    let multi = ts.len() >= 2;
    let keep_stored = multi || (ts.len() == 1 && ts.iter().all(|t| is_tile_versioned(t)));
    let linked = sel.contains('~');
    // Leaving several tiles: the connection still holds the layout's set, whatever single page is left. The page's own watch (or stop) must go out even
    // when its key is the one on show, so the core is told nothing is on show (a value no key equals).
    let leaving = prev_multi && !multi && !geometry_only;
    let marked;
    let sref = if leaving {
        marked = { let mut s2 = session.clone(); s2["drafts"]["@view.at"] = json!(format!("0|{root}|\u{0}set")); s2 };
        &marked
    } else { session };
    let mut vo = commit_layout_core(st, hub, sref, sel, root, next, geometry_only, force && !multi);
    // the page's own watch (or stop) that lets the set go is marked: the hub clears a connection's set for it and for nothing else
    if leaving {
        for c in vo.before.iter_mut() {
            let Some(mut m) = c["text"].as_str().and_then(|x| serde_json::from_str::<Value>(x).ok()) else { continue };
            if m["m"] == "kicad.watch" { m["p"]["leave"] = json!(true); c["text"] = json!(m.to_string()); }
        }
    }
    if had_stored && !geometry_only && !keep_stored {
        let mut dm = vo.patch.get("drafts").and_then(Value::as_object).cloned().unwrap_or_default();
        for k in ["@view.file", "@view.sheet", "@view.gerbers"] {
            let key = format!("{k}:{sel}");
            if !dm.contains_key(&key) && !s(&session["drafts"], &key).is_empty() { dm.insert(key, json!("")); }
        }
        if !dm.is_empty() { vo.patch["drafts"] = Value::Object(dm); }
    }
    // A layout of several tiles watches every source it draws through `kicad.watch.set`, which the hub holds authoritatively for the connection: each change of
    // the layout sends the whole set (the hub keeps what stays, stops what is no longer named, and re-reads only the sources marked `force`: a Retry's, the focused
    // tile's); the focused tile's own single watch is not sent (it would replace the set). A focus move that leaves the sources as they are therefore changes
    // nothing on the hub: no stop, no start. Only a stored layout of several tiles gets here, which no shipped client enters: a single tile keeps main's one
    // `kicad.watch`.
    if multi && !geometry_only && !root.is_empty() {
        vo.before.retain(|c| !c["text"].as_str().is_some_and(|x| x.contains("\"m\":\"kicad.watch\"")));
        let net_color = s(&session["drafts"], "@view.netcolor") == "1";
        let sources = watch_sources_net(next, root, linked, force, net_color);
        let mut rid = vo.patch["rid"].as_u64().unwrap_or_else(|| session["rid"].as_u64().unwrap_or(0));
        let mut p = json!({"root": root, "sources": sources});
        if linked { p["on"] = json!(sel.split('~').next().unwrap_or("")); }
        vo.before.push(json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "kicad.watch.set", "p": p}).to_string()}));
        rid += 1; vo.patch["rid"] = json!(rid);
    }
    // The project's layout is remembered: written when a layout of several tiles changes, cleared when the person closes down to one tile or when what can be
    // remembered of it is fewer than two tiles (a hub setting `layout:<root>`, the project's, shared by every client of this hub). Opaque, root-relative tiles
    // only; a tile that cannot be resolved is left out.
    if !linked && !root.is_empty() {
        let key = memory_key(root);
        let have = st.settings.get(&key).map(String::as_str).unwrap_or("");
        let want = if multi { Some(memory_value(next, root).unwrap_or_default()) } else if prev_multi { Some(String::new()) } else { None };
        if let Some(w) = want {
            if w != have {
                let rid = vo.patch["rid"].as_u64().unwrap_or_else(|| session["rid"].as_u64().unwrap_or(0));
                vo.before.push(json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "setting.set", "p": {"key": key, "value": w}}).to_string()}));
                vo.patch["rid"] = json!(rid + 1);
            }
        }
    }
    // the Gerber sets this connection's layout names (the cache keeps them while it does)
    if !linked && !root.is_empty() { refresh_gerber_sets_for(owner, root, next); }
    vo
}

/// `commit_layout` after the limits: a layout with more distinct sources than a session's watch set holds is refused with its own reason, before anything is
/// recorded or sent (the number of tiles is bounded by `layout::add`, with its own reason).
fn commit_checked(st: &State, hub: &str, session: &Value, sel: &str, root: &str, next: &super::layout::Layout, geometry_only: bool, owner: u64, locale: &str) -> LayoutOut {
    if let Err(r) = limits_ok(next, root, sel.contains('~')) { return LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) } }
    LayoutOut::Ok(commit_layout(st, hub, session, sel, root, next, geometry_only, owner))
}
/// Tiles and sources are counted apart: at most `MAX_TILES` tiles (`layout::add`) and `MAX_WATCH_SOURCES` distinct subscriptions (a 3D tile of a board is two).
fn limits_ok(l: &super::layout::Layout, root: &str, linked: bool) -> Result<(), super::layout::Refusal> {
    if l.tiles().len() > super::layout::MAX_TILES { return Err(super::layout::Refusal::TooManyTiles) }
    if l.tiles().len() >= 2 && !root.is_empty() {
        let mut keys = std::collections::BTreeSet::new();
        for e in watch_sources(l, root, linked, false) {
            let kind = match e["kind"].as_str() { Some("board") => 0, Some("board-net") => 5, Some("schematic") => 1, _ => 2 };
            for k in crate::files::kicad::watch::Plots::keys_for(kind, root, e["path"].as_str().unwrap_or("")) { keys.insert(k); }
        }
        if keys.len() > crate::files::kicad::watch::MAX_WATCH_SOURCES { return Err(super::layout::Refusal::TooManySources) }
    }
    Ok(())
}

/// The hub setting that holds a project's remembered layout.
pub fn memory_key(root: &str) -> String { format!("layout:{}", root.trim_end_matches('/')) }

/// The remembered form of a layout: tiles with root-relative sources (and versioned tiles by source id and commit), an unresolved tile left out; None when
/// fewer than two tiles would be left.
fn memory_value(l: &super::layout::Layout, root: &str) -> Option<String> {
    let mut out = l.clone();
    if out.tiles().len() > super::layout::MAX_TILES { return None }
    let resolver = project_version_resolver(root);
    let budget = probe_budget();
    for t in l.tiles() {
        if t.unresolved_version || !tile_resolvable(root, t, &resolver, &budget) {
            out = super::layout::close(&out, &t.id, None).ok()?;
        }
    }
    // (what is remembered is the arrangement: a focus move or a maximize is not a change of it)
    out.maximized = None;
    out.focus = out.tiles().first().map(|t| t.id.clone());
    (out.tiles().len() >= 2).then(|| serde_json::to_string(&out).ok()).flatten()
}

/// The layout a project remembers, checked again now: every versioned tile must resolve in this project, an invalid layout or one with fewer than two
/// tiles left applies nothing.
fn memory_layout(st: &State, root: &str) -> Option<super::layout::Layout> {
    let raw = st.settings.get(&memory_key(root))?;
    let mut l: super::layout::Layout = serde_json::from_str(raw).ok()?;
    // (the bound first: nothing is resolved, no git is started, for a layout that could not be applied anyway)
    if l.tiles().len() < 2 || l.tiles().len() > super::layout::MAX_TILES { return None }
    super::layout::check_invariants(&l).ok()?;
    let resolver = project_version_resolver(root);
    let budget = probe_budget(); // the operation's one budget: past it the rest count as unresolved
    // every tile must resolve NOW: a live drawing's file exists (a Gerber set has members, a folder is there), a version's revision holds the file; the rest are left out
    for t in l.tiles().into_iter().cloned().collect::<Vec<_>>() {
        if t.unresolved_version || !tile_resolvable(root, &t, &resolver, &budget) {
            l = super::layout::close(&l, &t.id, None).ok()?;
        }
    }
    (l.tiles().len() >= 2 && l.tiles().len() <= super::layout::MAX_TILES).then_some(l)
}

/// Whether a remembered tile can be drawn now. A default source (empty) is the project's actual file for the page, which must exist; a version resolves its
/// repository first and then the revision must hold the file (the default's name when none is named).
fn tile_resolvable(root: &str, t: &super::layout::Tile, resolver: &super::layout::VersionSourceMap, budget: &crate::files::rv::ProbeBudget) -> bool {
    use super::layout::{PageKind, VersionResolver};
    let root_p = std::path::Path::new(root);
    let own = cached_project_files(root);
    // the project's own file for a page (relative to the root; "" when it has none)
    let default_rel = |kind: PageKind| -> String {
        let abs = match kind { PageKind::Board | PageKind::Solid3d => own.pcb.clone(), PageKind::Schematic | PageKind::Simulation => own.sch.clone(),
            PageKind::Gerbers => crate::files::kicad::gerber::default_set(root_p).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(), _ => String::new() };
        if abs.is_empty() { String::new() } else { super::layout::sanitize_rel(root, &abs) }
    };
    let needs_default = |kind: PageKind| matches!(kind, PageKind::Board | PageKind::Solid3d | PageKind::Schematic | PageKind::Simulation | PageKind::Gerbers);
    let live = |kind: PageKind, src: &str| -> bool {
        let src = if src.is_empty() && needs_default(kind) { default_rel(kind) } else { src.to_string() };
        if src.is_empty() { return !needs_default(kind) }
        let Some(p) = crate::files::fm::contained(root_p, &src) else { return false };
        match kind { PageKind::Files => p.is_dir(), PageKind::Gerbers => !crate::files::kicad::gerber::set_files_in(&p, Some(root_p)).is_empty(), _ => p.is_file() }
    };
    let version = |kind: PageKind, v: &super::layout::TileVersion, rel: &str| -> bool {
        let Some(src) = resolver.resolve(&v.source_id) else { return false };
        let rel = if rel.is_empty() { default_rel(kind) } else { rel.to_string() };
        !rel.is_empty() && crate::files::rv::version_has_file_in(budget, &src.git_dir, &v.id, &rel)
    };
    let base = match &t.version { Some(v) => version(t.kind, v, &t.source), None => live(t.kind, &t.source) };
    let ov = t.overlay.as_ref().map_or(true, |ov| match &ov.version { Some(v) => version(ov.kind, v, &ov.source), None => live(ov.kind, &ov.source) });
    base && ov
}

// (sheet owner lookup, below)
/// The sheet files a schematic's text names (`(property "Sheetfile" "x.kicad_sch"`, or `"Sheet file"` in older files).
fn sheet_files(text: &str) -> Vec<String> {
    let mut out = vec![];
    for key in ["\"Sheetfile\"", "\"Sheet file\""] {
        let mut rest = text;
        while let Some(i) = rest.find(key) {
            rest = &rest[i + key.len()..];
            let Some(j) = rest.find('"') else { break };
            let after = &rest[j + 1..];
            let Some(k) = after.find('"') else { break };
            out.push(after[..k].to_string());
            rest = &after[k..];
        }
    }
    out
}
/// A path in one shape for comparing: `/`, no `./` steps.
fn lexical(p: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    let slashed = p.replace('\\', "/");
    for seg in slashed.split('/') { match seg { "." => {} ".." => { parts.pop(); } s => parts.push(s) } }
    parts.join("/")
}
/// Every schematic file in the hierarchy under `top` (itself included) that lies inside the project: at most 64 files and 6 levels, read as text. A child named
/// outside the project folder (`../x`, a symlink out) is skipped and never read.
fn hierarchy_of(top: &str, root: &str) -> std::collections::BTreeSet<String> {
    let mut seen = std::collections::BTreeSet::new();
    let Ok(root_c) = std::fs::canonicalize(root) else { return seen };
    let mut todo = vec![(lexical(top), 0usize)];
    while let Some((f, depth)) = todo.pop() {
        if seen.len() >= 64 || seen.contains(&f) { continue }
        if !std::fs::canonicalize(&f).is_ok_and(|c| c.starts_with(&root_c)) { continue }
        seen.insert(f.clone());
        if depth >= 6 { continue }
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let dir = f.rsplit_once('/').map_or("", |x| x.0).to_string();
        for child in sheet_files(&text) { todo.push((lexical(&format!("{dir}/{child}")), depth + 1)); }
    }
    seen
}
/// The top-level schematic whose hierarchy holds `rel` (a root-relative sheet): "" when it is the project's own hierarchy (the default sheet menu), else the
/// absolute top-level file: the sheet itself when a board stands beside it, else another top-level of the project that names it.
pub(crate) fn owning_top(root: &str, rel: &str) -> String {
    if rel.is_empty() || root.is_empty() { return String::new() }
    let abs = lexical(&format!("{}/{rel}", root.trim_end_matches(['/', '\\'])));
    let own = lexical(&cached_project_files(root).sch);
    if abs == own || (!own.is_empty() && hierarchy_of(&own, root).contains(&abs)) { return String::new() }
    let beside = |f: &str| f.strip_suffix(".kicad_sch").is_some_and(|stem| std::path::Path::new(&format!("{stem}.kicad_pcb")).is_file());
    if beside(&abs) { return abs }
    // another top-level schematic of the project (one with a board beside it), looked for a few folders deep
    let mut stack = vec![(root.trim_end_matches(['/', '\\']).to_string(), 0usize)];
    let mut looked = 0;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            looked += 1; if looked > 400 { return String::new() }
            let name = e.file_name().to_string_lossy().into_owned();
            let path = lexical(&format!("{dir}/{name}"));
            if e.file_type().is_ok_and(|t| t.is_dir()) { if depth < 3 && !name.starts_with('.') && !crate::plat::tcc_protected_dir(std::path::Path::new(&path)) { stack.push((path, depth + 1)); } continue }
            if name.ends_with(".kicad_sch") && beside(&path) && path != own && hierarchy_of(&path, root).contains(&abs) { return path }
        }
    }
    String::new()
}

/// The sources a layout of several tiles watches, every tile's (an unresolved historical tile has none, and never falls back to live artwork), each named by
/// its opaque tile id; a source several tiles draw is listed for each of them (the hub subscribes it once and answers each tile with the keys it draws from).
/// `force` marks the focused tile's sources: a Retry re-reads those only. A default source's path is "" and a named one's the file, as one `kicad.watch` carries it.
pub(crate) fn watch_sources(l: &super::layout::Layout, root: &str, linked: bool, force: bool) -> Vec<Value> {
    watch_sources_net(l, root, linked, force, false)
}
fn watch_sources_net(l: &super::layout::Layout, root: &str, linked: bool, force: bool, net_color: bool) -> Vec<Value> {
    let (pcb, sch) = if linked { (String::new(), String::new()) } else { let f = cached_project_files(root); (f.pcb, f.sch) };
    let ctx = super::layout::WatchContext { root: root.to_string(), default_pcb: pcb, default_sch: sch };
    let resolver = project_version_resolver(root);
    let mut out = vec![];
    for t in l.tiles() {
        let Ok(single) = super::layout::Layout::single(t.clone()) else { continue };
        let Ok(specs) = super::layout::plan_watches(&single, &ctx, &resolver) else { continue };
        let focused = force && l.focus.as_deref() == Some(t.id.as_str());
        let tile_net = net_color && t.kind == super::layout::PageKind::Board && t.overlay.is_none() && t.version.is_none();
        for sp in specs {
            let kind = match sp.kind { 0 if tile_net => "board-net", 0 => "board", 1 => "schematic", 2 => "3d", _ => continue };
            let mut e = json!({"tile": t.id, "kind": kind, "path": sp.path});
            if focused { e["force"] = json!(true); }
            // a schematic tile's sheet menu is read from the hierarchy its sheet belongs to: the owning top-level schematic rides with the source ("" the project's own)
            if kind == "schematic" && !linked && t.version.is_none() && t.overlay.is_none() {
                let top = owning_top(root, &t.source);
                if !top.is_empty() { e["tree"] = json!(top); }
            }
            out.push(e);
        }
    }
    out
}

fn commit_layout_core(
    st: &State,
    hub: &str,
    session: &Value,
    sel: &str,
    root: &str,
    next: &super::layout::Layout,
    geometry_only: bool,
    force: bool,
) -> ViewOut {
    use super::layout::{OverlayMode, PageKind};
    let d = &session["drafts"];
    let mut drafts = serde_json::Map::new();
    let mut rid = session["rid"].as_u64().unwrap_or(0);
    let mut before = Vec::new();
    let abs = |rel: &str| if rel.is_empty() || root.is_empty() { String::new() } else { format!("{}/{rel}", root.trim_end_matches('/')) };


    if next.is_empty() {
        if let Some(mut vo) = legacy_view_inner(st, hub, session, "", 0, true) {
            if !s(d, &format!("@view.layout:{sel}")).is_empty() {
                if let Some(dm) = vo.patch["drafts"].as_object_mut() {
                    dm.insert(format!("@view.layout:{sel}"), json!(""));
                }
            }
            return vo;
        }
        if !s(d, &format!("@view.layout:{sel}")).is_empty() {
            drafts.insert(format!("@view.layout:{sel}"), json!(""));
        }
        drafts.insert(format!("@view:{sel}"), json!(""));
        drafts.insert(format!("@view.file:{sel}"), json!(""));
        drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
        drafts.insert(format!("@view.sheet:{sel}"), json!(""));
        for k in ["@pick", "@card", "@pick.rid"] { drafts.insert(k.into(), json!("")); }
        let at = s(d, "@view.at");
        if !at.is_empty() {
            let on = if sel.contains('~') { format!(",\"on\":{}", jstr(sel.split('~').next().unwrap_or(""))) } else { String::new() };
            let p = format!("{{\"kind\":\"\",\"root\":{},\"path\":\"\",\"tree\":\"\"{on}}}", jstr(root));
            before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
            rid += 1;
            drafts.insert("@view.at".into(), json!(""));
        }
        let mut patch = json!({"rid": rid, "drafts": drafts});
        patch::merge(&mut patch, &pages::leave(session, sel));
        return ViewOut { patch, before, boards_look: false };
    }

    // Stored layout exists while the session has >= 2 tiles OR a single versioned/unresolved tile
    // (so a surviving historical/unresolved tile never drops back to live default artwork).
    let ts_all = next.tiles();
    let keep_stored = ts_all.len() >= 2 || (ts_all.len() == 1 && ts_all.iter().all(|t| is_tile_versioned(t)));
    if keep_stored {
        drafts.insert(format!("@view.layout:{sel}"), json!(serde_json::to_string(next).unwrap_or_default()));
    } else if !s(d, &format!("@view.layout:{sel}")).is_empty() {
        drafts.insert(format!("@view.layout:{sel}"), json!(""));
    }
    if geometry_only {
        return ViewOut { patch: json!({"rid": rid, "drafts": drafts}), before: vec![], boards_look: false };
    }

    // Leaving multi-tile mode down to a single non-versioned tile delegates to main's own `view`
    // writer (clearing `@view.layout:<sel>` and leaving zero stale `@view.file`/`@view.sheet`/`@view.gerbers`).
    if !keep_stored && ts_all.len() == 1 {
        let ft = ts_all[0];
        if ft.kind != PageKind::Diff && !ft.explicit {
            let legacy_arg = match ft.kind {
                PageKind::Board if ft.overlay.as_ref().is_some_and(|o| o.kind == PageKind::Gerbers) => "gerbers\tboard".to_string(),
                PageKind::Gerbers => "gerbers".to_string(),
                PageKind::Mech if !ft.source.is_empty() => format!("mech\t{}", ft.source),
                PageKind::Mech => "mech".to_string(),
                PageKind::Files => "files".to_string(),
                k => k.as_str().to_string(),
            };
            if let Some(mut vo) = legacy_view_inner(st, hub, session, &legacy_arg, 0, true) {
                if let Some(dm) = vo.patch["drafts"].as_object_mut() {
                    if !s(d, &format!("@view.layout:{sel}")).is_empty() {
                        dm.insert(format!("@view.layout:{sel}"), json!(""));
                    }
                    if ft.kind == PageKind::Files && !ft.source.is_empty() {
                        let preview_k = crate::files::fm::preview(crate::files::fm::last(&ft.source));
                        if !preview_k.is_empty() {
                            dm.insert(format!("@view:{sel}"), json!(preview_k));
                            dm.insert(format!("@view.file:{sel}"), json!(abs(&ft.source)));
                            dm.insert(format!("@files.dir:{sel}"), json!(crate::files::fm::parent(&ft.source)));
                        } else {
                            dm.insert(format!("@files.dir:{sel}"), json!(ft.source));
                        }
                    }
                }
                return vo;
            }
        }
    }

    for k in ["@pick", "@card", "@pick.rid"] { drafts.insert(k.into(), json!("")); }

    // 1. Exact Split preset
    if is_exact_split_preset(next) {
        let ts = next.tiles();
        let (sch_t, pcb_t) = (ts[0], ts[1]);
        let sheet_abs = if sch_t.explicit && !sch_t.source.is_empty() { abs(&sch_t.source) } else { String::new() };
        let board_abs = if pcb_t.explicit && !pcb_t.source.is_empty() { abs(&pcb_t.source) } else { String::new() };
        drafts.insert(format!("@view:{sel}"), json!("split"));
        drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
        drafts.insert(format!("@view.file:{sel}"), json!(""));
        drafts.insert(format!("@view.sheet:{sel}"), json!(sheet_abs));
        if pcb_t.explicit && !pcb_t.source.is_empty() {
            drafts.insert(format!("@view.board:{sel}"), json!(pcb_t.source));
        }
        let base = key("split", root);
        let want = if base.is_empty() { base } else if sheet_abs.is_empty() { format!("{base}{board_abs}") } else { format!("{base}{board_abs}|{sheet_abs}") };
        let at = s(d, "@view.at");
        if want != at {
            let on = if sel.contains('~') { format!(",\"on\":{}", jstr(sel.split('~').next().unwrap_or(""))) } else { String::new() };
            let bd = if board_abs.is_empty() { String::new() } else { format!(",\"board\":{}", jstr(&board_abs)) };
            let own = s(&session["info"], &format!("fab.board:{sel}")) == pcb_t.source;
            let chosen_split = if pcb_t.explicit && !pcb_t.source.is_empty() && !own { pcb_t.source.as_str() } else { "" };
            let tree = watch_tree("split", root, chosen_split, &sheet_abs, sel.contains('~'));
            let p = format!("{{\"kind\":{},\"root\":{},\"path\":{},\"tree\":{}{bd}{on}}}", jstr(if want.is_empty() { "" } else { "split" }), jstr(root), jstr(&sheet_abs), jstr(&tree));
            before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
            rid += 1;
            drafts.insert("@view.at".into(), json!(want));
        }
        let mut patch = json!({"rid": rid, "drafts": drafts});
        patch::merge(&mut patch, &pages::leave(session, sel));
        return ViewOut { patch, before, boards_look: false };
    }

    let Some(ft) = next.focus.as_deref().and_then(|id| next.tile(id)).or_else(|| next.tiles().into_iter().next()) else {
        return ViewOut { patch: json!({"rid": rid, "drafts": drafts}), before, boards_look: false };
    };

    // 2. Review & Diff pages (pages.rs state) enter through the same writer with at most ONE watch stop
    // and clear any stale file/sheet/Gerber drafts.
    if ft.kind == PageKind::Review {
        let (mut p_rev, rev_cmds) = pages::open_review(session, hub, sel, review_page(session, sel, root), !sel.contains('~') && has_management(root));
        if let Some(pd) = p_rev["drafts"].as_object_mut() {
            pd.insert(format!("@view.file:{sel}"), json!(""));
            pd.insert(format!("@view.sheet:{sel}"), json!(""));
            pd.insert(format!("@view.gerbers:{sel}"), json!(""));
            if keep_stored {
                pd.insert(format!("@view.layout:{sel}"), json!(serde_json::to_string(next).unwrap_or_default()));
            } else if !s(d, &format!("@view.layout:{sel}")).is_empty() {
                pd.insert(format!("@view.layout:{sel}"), json!(""));
            }
        }
        return ViewOut { patch: p_rev, before: rev_cmds, boards_look: false };
    }
    if ft.kind == PageKind::Diff {
        drafts.insert(format!("@view:{sel}"), json!(""));
        drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
        drafts.insert(format!("@view.file:{sel}"), json!(""));
        drafts.insert(format!("@view.sheet:{sel}"), json!(""));
        let at = s(d, "@view.at");
        if !at.is_empty() {
            let on = if sel.contains('~') { format!(",\"on\":{}", jstr(sel.split('~').next().unwrap_or(""))) } else { String::new() };
            let p = format!("{{\"kind\":\"\",\"root\":{},\"path\":\"\",\"tree\":\"\"{on}}}", jstr(root));
            before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
            rid += 1;
            drafts.insert("@view.at".into(), json!(""));
        }
        let patch = json!({
            "rid": rid,
            "panel": true,
            "info": { format!("view.kind:{sel}"): "diff", format!("panel:{sel}"): "1" },
            "drafts": drafts
        });
        return ViewOut { patch, before, boards_look: false };
    }

    // 3. Versioned or unresolved focused tile MUST go through the version resolver — NEVER watches live artwork.
    let is_versioned = ft.unresolved_version
        || ft.version.is_some()
        || ft.overlay.as_ref().is_some_and(|ov| ov.version.is_some());
    if is_versioned {
        let resolver = project_version_resolver(root);
        let watch_ctx = super::layout::WatchContext {
            root: root.to_string(),
            default_pcb: String::new(),
            default_sch: String::new(),
        };
        let resolved = super::layout::Layout::single(ft.clone())
            .ok()
            .and_then(|l| super::layout::plan_watches(&l, &watch_ctx, &resolver).ok())
            .and_then(|specs| specs.into_iter().next());
        let (want, wkind, wpath) = match resolved {
            Some(sp) => {
                let wk = match sp.kind { 0 => "board", 1 => "schematic", 2 => "3d", _ => "" };
                (sp.key, wk, sp.path)
            }
            None => (String::new(), "", String::new()),
        };
        drafts.insert(format!("@view:{sel}"), json!(ft.kind.as_str()));
        drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
        drafts.insert(format!("@view.sheet:{sel}"), json!(""));
        drafts.insert(format!("@view.file:{sel}"), json!(wpath));
        let at = s(d, "@view.at");
        if want != at || (force && !want.is_empty()) {
            let on = if sel.contains('~') { format!(",\"on\":{}", jstr(sel.split('~').next().unwrap_or(""))) } else { String::new() };
            let fc = if force { ",\"force\":true" } else { "" };
            let tree = if want.is_empty() { String::new() } else { watch_tree(wkind, root, "", &abs(&ft.source), sel.contains('~')) };
            let p = format!("{{\"kind\":{},\"root\":{},\"path\":{},\"tree\":{}{on}{fc}}}", jstr(if want.is_empty() { "" } else { wkind }), jstr(root), jstr(&wpath), jstr(&tree));
            before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
            rid += 1;
            drafts.insert("@view.at".into(), json!(want));
        }
        let mut patch = json!({"rid": rid, "drafts": drafts});
        patch::merge(&mut patch, &pages::leave(session, sel));
        return ViewOut { patch, before, boards_look: false };
    }

    // 3. Drawings, Gerbers, Mech, Files, Browser, Simulation
    let (want, wkind, wpath): (String, &str, String) = match ft.kind {
        PageKind::Board if ft.overlay.as_ref().is_some_and(|o| o.kind == PageKind::Gerbers) => {
            let ov = ft.overlay.as_ref().unwrap();
            let set_abs = abs(&ov.source);
            let board_abs = abs(&ft.source);
            let (file, w, wk, wp) = match ov.mode {
                OverlayMode::Diff => {
                    if board_abs.is_empty() {
                        (if set_abs.is_empty() { String::new() } else { format!("noboard\n{set_abs}") }, String::new(), "", String::new())
                    } else {
                        let cmp = crate::files::kicad::gerber::cmp_path(&set_abs, &board_abs);
                        (cmp.clone(), format!("0|{root}|{cmp}"), "board", cmp)
                    }
                }
                OverlayMode::Old => (set_abs.clone(), if set_abs.is_empty() { String::new() } else { format!("0|{root}|{set_abs}") }, if set_abs.is_empty() { "" } else { "board" }, set_abs),
                OverlayMode::New => {
                    let wp = if ft.explicit { board_abs.clone() } else { String::new() };
                    (wp.clone(), format!("0|{root}|{wp}"), "board", wp)
                }
            };
            drafts.insert(format!("@view:{sel}"), json!("board"));
            drafts.insert(format!("@view.gerbers:{sel}"), json!("1"));
            drafts.insert(format!("@view.file:{sel}"), json!(file));
            drafts.insert(format!("@view.sheet:{sel}"), json!(""));
            (w, wk, wp)
        }
        PageKind::Gerbers => {
            let set_abs = abs(&ft.source);
            drafts.insert(format!("@view:{sel}"), json!("board"));
            drafts.insert(format!("@view.gerbers:{sel}"), json!("1"));
            drafts.insert(format!("@view.file:{sel}"), json!(set_abs));
            drafts.insert(format!("@view.sheet:{sel}"), json!(""));
            if set_abs.is_empty() || root.is_empty() {
                (String::new(), "", String::new())
            } else {
                (format!("0|{root}|{set_abs}"), "board", set_abs)
            }
        }
        PageKind::Mech => {
            let ps = parts_of(root, sel, &ft.source);
            let (w, a) = mech_want(root, &ps, &ft.source);
            drafts.insert(format!("@view:{sel}"), json!("mech"));
            drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
            drafts.insert(format!("@view.file:{sel}"), json!(""));
            drafts.insert(format!("@view.sheet:{sel}"), json!(""));
            drafts.insert(format!("@mech.part:{sel}"), json!(ft.source));
            (w.clone(), if w.is_empty() { "" } else { "3d" }, a)
        }
        PageKind::Files => {
            let preview_k = if !ft.source.is_empty() { crate::files::fm::preview(crate::files::fm::last(&ft.source)) } else { "" };
            drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
            drafts.insert(format!("@view.sheet:{sel}"), json!(""));
            if !preview_k.is_empty() {
                drafts.insert(format!("@view:{sel}"), json!(preview_k));
                drafts.insert(format!("@view.file:{sel}"), json!(abs(&ft.source)));
                drafts.insert(format!("@files.dir:{sel}"), json!(crate::files::fm::parent(&ft.source)));
            } else {
                drafts.insert(format!("@view:{sel}"), json!("files"));
                drafts.insert(format!("@files.dir:{sel}"), json!(ft.source));
                drafts.insert(format!("@view.file:{sel}"), json!(""));
            }
            (String::new(), "", String::new())
        }
        PageKind::Schematic => {
            let wp = if ft.explicit { abs(&ft.source) } else { String::new() };
            drafts.insert(format!("@view:{sel}"), json!("schematic"));
            drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
            drafts.insert(format!("@view.sheet:{sel}"), json!(wp));
            drafts.insert(format!("@view.file:{sel}"), json!(""));
            let w = if root.is_empty() { String::new() } else { format!("1|{root}|{wp}") };
            (w.clone(), if w.is_empty() { "" } else { "schematic" }, wp)
        }
        PageKind::Board => {
            let wp = if ft.explicit { abs(&ft.source) } else { String::new() };
            let bk = board_watch_kind(d, false);
            let kp = if bk == "board-net" { "5" } else { "0" };
            drafts.insert(format!("@view:{sel}"), json!("board"));
            drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
            drafts.insert(format!("@view.file:{sel}"), json!(wp));
            drafts.insert(format!("@view.sheet:{sel}"), json!(""));
            let w = if root.is_empty() { String::new() } else { format!("{kp}|{root}|{wp}") };
            (w.clone(), if w.is_empty() { "" } else { bk }, wp)
        }
        PageKind::Solid3d => {
            let wp = if ft.explicit { abs(&ft.source) } else { String::new() };
            drafts.insert(format!("@view:{sel}"), json!("3d"));
            drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
            drafts.insert(format!("@view.file:{sel}"), json!(wp));
            drafts.insert(format!("@view.sheet:{sel}"), json!(""));
            let w = if root.is_empty() { String::new() } else { format!("2|{root}|{wp}") };
            (w.clone(), if w.is_empty() { "" } else { "3d" }, wp)
        }
        k => {
            drafts.insert(format!("@view:{sel}"), json!(k.as_str()));
            drafts.insert(format!("@view.gerbers:{sel}"), json!(""));
            drafts.insert(format!("@view.file:{sel}"), json!(""));
            drafts.insert(format!("@view.sheet:{sel}"), json!(""));
            (String::new(), "", String::new())
        }
    };

    let at = s(d, "@view.at");
    if want != at {
        let on = if sel.contains('~') { format!(",\"on\":{}", jstr(sel.split('~').next().unwrap_or(""))) } else { String::new() };
        let tree = if want.is_empty() { String::new() } else { watch_tree(wkind, root, "", &abs(&ft.source), sel.contains('~')) };
        let p = format!("{{\"kind\":{},\"root\":{},\"path\":{},\"tree\":{}{on}}}", jstr(if want.is_empty() { "" } else { wkind }), jstr(root), jstr(&wpath), jstr(&tree));
        before.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"kicad.watch\",\"p\":{p}}}")}));
        rid += 1;
        drafts.insert("@view.at".into(), json!(want));
    }
    let mut patch = json!({"rid": rid, "drafts": drafts});
    patch::merge(&mut patch, &pages::leave(session, sel));
    ViewOut { patch, before, boards_look: false }
}

/// Build the per-tile `identity` object by reusing `viewer_identity::identity` (PR #1411)
/// with already-known tile & project facts (zero filesystem access).
fn tile_identity(
    tile: &super::layout::Tile,
    root: &str,
    viewer: &Value,
    sources: Option<&RailSources>,
    shown: &ShownGerbers,
    source_missing: bool,
    mech_rel: &str,
) -> Value {
    use super::layout::PageKind;
    let is_gvb = tile.kind == PageKind::Board
        && tile.overlay.as_ref().is_some_and(|o| o.kind == PageKind::Gerbers);
    let page = if is_gvb { "gerbers" } else { tile.kind.as_str() };
    let rel = if is_gvb {
        tile.overlay.as_ref().map(|o| o.source.as_str()).unwrap_or("")
    } else {
        tile.source.as_str()
    };
    let root_sheet = sources.map(|s| s.root_sheet.as_str()).unwrap_or("");
    let made_at = shown.made_at.or_else(|| {
        sources
            .and_then(|s| s.newest.as_ref())
            .and_then(|(_, t)| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
    });
    let id_sources = viewer_identity::Sources {
        root,
        board: if matches!(page, "board" | "3d") { rel } else { "" },
        schematic: if matches!(page, "schematic" | "simulation") { rel } else { "" },
        file: if matches!(page, "image" | "pdf" | "text") { rel } else { "" },
        sheet: if page == "schematic" && tile.explicit { rel } else { "" },
        directory: if page == "files" { rel } else { "" },
        root_sheet,
        has_board: sources.map(|s| s.board),
        has_sheet: sources.map(|s| s.schematic),
        has_set: if source_missing && page == "gerbers" { Some(false) } else { shown.has.or_else(|| sources.map(|s| s.gerbers)) },
        set: if page == "gerbers" { rel } else { "" },
        made_at: if source_missing { None } else { made_at },
        mech_rel,
    };
    let mut id = viewer_identity::identity(page, viewer, &id_sources, &|r| {
        if r.is_empty() || source_missing { return Some(false) }
        if tile.version.is_some() { return Some(true) }
        if let Some(src) = sources {
            if page == "gerbers" { return Some(src.gerbers && !source_missing) }
            if src.docs["board"] == r { return src.docs["hasBoard"].as_bool() }
            if src.docs["sheet"] == r { return src.docs["hasSheet"].as_bool() }
        }
        Some(true)
    });
    if let Some(ver) = &tile.version {
        id["version"] = json!(ver.label);
        // the version a tile shows is named in its identity (the header reads "Board · file · <label>"), a Compare of two versions as the pair, as Review's does
        id["scope"] = json!(ver.label);
    }
    if let Some(ov) = &tile.overlay {
        // a Compare reads as the pair, a side with no version being the live file (as Review's history reads "Working copy")
        if ov.version.is_some() || tile.version.is_some() {
            let side = |v: &Option<super::layout::TileVersion>| v.as_ref().map_or("Working copy".to_string(), |v| v.label.clone());
            id["scope"] = json!(format!("{} → {}", side(&ov.version), side(&tile.version)));
        }
    }
    id
}

fn split_limits(node: &super::layout::Node, limits: &mut serde_json::Map<String, Value>) {
    use super::layout::{default_min_for, subtree_min, Node};
    if let Node::Split { id, a, b, .. } = node {
        let minimum = default_min_for(None);
        limits.insert(id.clone(), json!([subtree_min(a, &minimum), subtree_min(b, &minimum)]));
        split_limits(a, limits);
        split_limits(b, limits);
    }
}

/// Build `viewer.tiles`: per-tile map keyed by `TileId` carrying today's page values plus `identity`
/// (from `viewer_identity::identity`).
///
/// - Versioned tiles and history overlays resolve through `layout::plan_watches` + `VersionSourceMap`;
///   an unresolved or malformed version renders as the tile's error state (`error`, `key: ""`), never live artwork.
/// - Vanished Gerber sets show the Gerbers empty state and `identity.missing = true`.
/// - Unfocused Mech and Files tiles carry their own `rel`/`dir` without leaking new absolute paths
///   (plot `key` strings keep today's existing `kind|root|path` wire format).
fn build_tiles_picture(
    layout: &super::layout::Layout,
    root: &str,
    viewer: &Value,
    drafts: &Value,
    sources: Option<&RailSources>,
    shown: &ShownGerbers,
    linked: bool,
    mech_ctx: Option<(&CachedMech, bool)>,
    deferred_mech_tiles: &mut Vec<String>,
) -> Value {
    use super::layout::{self, PageKind};
    let mut map = serde_json::Map::new();
    let probe = s(viewer, "probe");
    let default_pcb = sources.map(|s| s.pcb.as_str()).unwrap_or("");
    let default_sch = sources.map(|s| s.sch.as_str()).unwrap_or("");
    let default_gerber_rel = sources.map(|s| layout::sanitize_rel(root, &s.gerber_set)).unwrap_or_default();
    let watch_ctx = layout::WatchContext {
        root: root.to_string(),
        default_pcb: default_pcb.to_string(),
        default_sch: default_sch.to_string(),
    };
    let resolver = project_version_resolver(root);

    for tile in layout.tiles() {
        let mut o = serde_json::Map::new();
        o.insert("id".into(), json!(tile.id));
        o.insert("kind".into(), json!(tile.kind.as_str()));
        o.insert("source".into(), json!(tile.source));
        if let Some(v) = &tile.version {
            o.insert("version".into(), serde_json::to_value(v).unwrap_or(Value::Null));
        }
        if let Some(ov) = &tile.overlay {
            o.insert("overlay".into(), serde_json::to_value(ov).unwrap_or(Value::Null));
        }
        let is_gvb = tile.kind == PageKind::Board
            && tile.overlay.as_ref().is_some_and(|ov| ov.kind == PageKind::Gerbers);
        let is_gerbers = tile.kind == PageKind::Gerbers || is_gvb;
        let is_versioned = tile.unresolved_version
            || tile.version.is_some()
            || tile.overlay.as_ref().is_some_and(|ov| ov.version.is_some());

        // A Gerber set is "vanished" ONLY when state (resolved on layout/watch change via contained
        // Gerber member listing — zero filesystem calls here) says it has no Gerber members left.
        let gerber_vanished = !linked && is_gerbers && sources.is_some_and(|src| {
            let set_rel = if is_gvb {
                tile.overlay.as_ref().map(|ov| ov.source.as_str()).unwrap_or("")
            } else {
                tile.source.as_str()
            };
            if set_rel.is_empty() {
                !src.gerbers
            } else if let Some(ok) = cached_gerber_set_exists(root, set_rel) {
                !ok
            } else if set_rel == default_gerber_rel {
                !src.gerbers
            } else {
                !gerber_set_resolved(root, set_rel)
            }
        });
        let explicit_missing = !linked && tile.explicit && !tile.source.is_empty() && sources.is_some_and(|src| {
            match tile.kind {
                PageKind::Board | PageKind::Solid3d => src.docs["board"] == tile.source && src.docs["hasBoard"] == false,
                PageKind::Schematic => src.docs["sheet"] == tile.source && src.docs["hasSheet"] == false,
                _ => false,
            }
        });
        let source_missing = gerber_vanished || explicit_missing;
        let is_focused = layout.focus.as_deref() == Some(tile.id.as_str());

        let mut version_error = false;
        let plot_key = if is_versioned {
            if let Ok(single) = layout::Layout::single(tile.clone()) {
                match layout::plan_watches(&single, &watch_ctx, &resolver) {
                    Ok(specs) if specs.first().is_some_and(|sp| !sp.key.is_empty()) => opaque_tile_key(tile, root),
                    _ => {
                        version_error = true;
                        String::new()
                    }
                }
            } else {
                version_error = true;
                String::new()
            }
        } else if source_missing {
            String::new()
        } else if is_focused {
            // Only the focused non-historical tile may carry what the legacy picture already carried.
            s(viewer, "key").to_string()
        } else {
            // Unfocused tiles NEVER expose absolute filenames, `.git` dirs, or repo tops.
            opaque_tile_key(tile, root)
        };

        if version_error {
            o.insert("error".into(), json!("Unresolved version"));
        }
        o.insert("key".into(), json!(plot_key));
        let layers_key = if tile.kind == PageKind::Solid3d {
            if version_error || source_missing { String::new() }
            else if is_focused && !is_versioned { s(viewer, "layers").to_string() }
            else if is_versioned { opaque_tile_key(&layout::Tile { kind: PageKind::Board, ..tile.clone() }, root) }
            else { format!("tile:board:{}", layout::sanitize_rel(root, &tile.source)) }
        } else {
            plot_key.clone()
        };
        o.insert("layers".into(), json!(layers_key));

        if matches!(tile.kind, PageKind::Board | PageKind::Schematic | PageKind::Solid3d | PageKind::Gerbers) {
            o.insert("probe".into(), json!(probe));
        }
        if matches!(tile.kind, PageKind::Board | PageKind::Schematic | PageKind::Gerbers) {
            let lkind = if tile.kind == PageKind::Schematic { "schematic" } else { "board" };
            let off: u32 = s(drafts, &format!("@view.off.{lkind}")).parse().unwrap_or(0);
            let f = Focus::read(s(drafts, &format!("@view.focus.{lkind}")));
            layer_fields(&mut o, if is_gerbers { "gerbers" } else { lkind }, off, f);
            if is_gerbers {
                o.insert("gerbers".into(), json!(true));
                o.insert("gerbersVsBoard".into(), json!(is_gvb));
            } else if tile.kind == PageKind::Board {
                o.insert("gerbers".into(), json!(false));
                if s(drafts, "@view.netcolor") == "1" {
                    o.insert("netColor".into(), json!(true));
                }
            }
        }
        if tile.kind == PageKind::Mech {
            let matches_viewer_mech = if let Some((cm, _)) = mech_ctx {
                cm.rel == tile.source
            } else {
                viewer["mech"].is_object() && s(&viewer["mech"], "rel") == tile.source
            };
            if matches_viewer_mech {
                if let Some((cm, defer)) = mech_ctx {
                    if defer {
                        o.insert("mech".into(), Value::Null);
                        deferred_mech_tiles.push(tile.id.clone());
                    } else {
                        o.insert("mech".into(), (*cm.value).clone());
                    }
                } else {
                    o.insert("mech".into(), viewer["mech"].clone());
                }
            } else {
                o.insert("mech".into(), json!({"rel": tile.source, "name": stem(&tile.source)}));
            }
        }
        if tile.kind == PageKind::Files {
            if viewer["files"].is_object() && s(&viewer["files"], "dir") == tile.source {
                o.insert("files".into(), viewer["files"].clone());
            } else {
                o.insert("files".into(), json!({"dir": tile.source, "trail": files_trail_at(page_root_crumb(viewer), &tile.source)}));
            }
        }
        if !linked {
            if gerber_vanished {
                o.insert("empty".into(), json!("No Gerber files in this project yet"));
                o.insert("emptyNext".into(), json!("Ask an agent to export fabrication files into mfg/."));
            } else if let Some(src) = sources {
                match tile.kind {
                    PageKind::Board if !is_gvb && !src.board && tile.source.is_empty() => {
                        o.insert("empty".into(), json!("No board in this project yet"));
                        o.insert("emptyNext".into(), json!("Ask an agent to lay one out."));
                    }
                    PageKind::Board if is_gvb && tile.source.is_empty() => {
                        o.insert("empty".into(), json!("No board to compare these Gerbers against."));
                        o.insert("emptyNext".into(), json!("Add a board to this project to compare them."));
                    }
                    PageKind::Schematic if !src.schematic && tile.source.is_empty() => {
                        o.insert("empty".into(), json!("No schematic in this project yet"));
                        o.insert("emptyNext".into(), json!("Ask an agent to draw one."));
                    }
                    PageKind::Solid3d if !src.board && tile.source.is_empty() => {
                        o.insert("empty".into(), json!("No board in this project yet"));
                        o.insert("emptyNext".into(), json!("Ask an agent to lay one out."));
                    }
                    PageKind::Gerbers if !src.gerbers && tile.source.is_empty() => {
                        o.insert("empty".into(), json!("No Gerber files in this project yet"));
                        o.insert("emptyNext".into(), json!("Ask an agent to export fabrication files into mfg/."));
                    }
                    _ => {}
                }
            }
        }
        let tile_mech_rel = mech_ctx.map(|(cm, _)| cm.rel.as_str()).unwrap_or_else(|| s(&viewer["mech"], "rel"));
        o.insert("identity".into(), tile_identity(tile, root, viewer, sources, shown, source_missing, tile_mech_rel));
        map.insert(tile.id.clone(), Value::Object(o));
    }
    Value::Object(map)
}

fn parse_side(s: &str) -> Option<super::layout::Side> {
    match s.to_ascii_lowercase().as_str() {
        "left" => Some(super::layout::Side::Left),
        "right" => Some(super::layout::Side::Right),
        "top" => Some(super::layout::Side::Top),
        "bottom" => Some(super::layout::Side::Bottom),
        _ => None,
    }
}

fn parse_overlay_mode(s: &str) -> Option<super::layout::OverlayMode> {
    match s.to_ascii_lowercase().as_str() {
        "old" => Some(super::layout::OverlayMode::Old),
        "diff" => Some(super::layout::OverlayMode::Diff),
        "new" => Some(super::layout::OverlayMode::New),
        _ => None,
    }
}

thread_local! { static OP_BUDGET: std::cell::RefCell<Option<std::sync::Arc<crate::files::rv::ProbeBudget>>> = const { std::cell::RefCell::new(None) }; }
/// The git-probe budget of the operation under way (a restore, a version change): ONE deadline through every check it makes, however many functions make them.
/// Outside an operation each caller has a budget of its own.
fn probe_budget() -> std::sync::Arc<crate::files::rv::ProbeBudget> {
    OP_BUDGET.with(|b| b.borrow().clone()).unwrap_or_else(|| std::sync::Arc::new(crate::files::rv::ProbeBudget::new(crate::files::rv::PROBE_BUDGET)))
}
/// Run `f` as one operation with one probe budget (nested, it joins the one already running).
fn with_probe_budget<R>(f: impl FnOnce() -> R) -> R {
    let had = OP_BUDGET.with(|b| b.borrow().is_some());
    if !had { OP_BUDGET.with(|b| *b.borrow_mut() = Some(std::sync::Arc::new(crate::files::rv::ProbeBudget::new(crate::files::rv::PROBE_BUDGET)))); }
    let r = f();
    if !had { OP_BUDGET.with(|b| *b.borrow_mut() = None); }
    r
}

/// Every version a layout names (a tile's, or an overlay's) resolves in this project: the repository id is the hub's, and the revision holds the source
/// (the project's own file for a page when none is named). The probe has a deadline; a version it cannot confirm is unresolved.
fn check_versions(l: &super::layout::Layout, root: &str, linked: bool) -> Result<(), super::layout::Refusal> {
    use super::layout::{PageKind, Refusal, VersionResolver};
    let versioned = l.tiles().iter().any(|t| t.version.is_some() || t.overlay.as_ref().is_some_and(|o| o.version.is_some()));
    // a version the hub cannot check (a thread of another machine, a thread with no folder) is refused, never taken on trust
    if (linked || root.is_empty()) && versioned { return Err(Refusal::UnresolvedVersion) }
    if linked || root.is_empty() { return Ok(()) }
    let resolver = project_version_resolver(root);
    let budget = probe_budget();
    let own = cached_project_files(root);
    let rel_for = |kind: PageKind, src: &str| -> String {
        if !src.is_empty() { return src.to_string() }
        let abs = match kind { PageKind::Board | PageKind::Solid3d => own.pcb.clone(), PageKind::Schematic | PageKind::Simulation => own.sch.clone(), _ => String::new() };
        if abs.is_empty() { String::new() } else { super::layout::sanitize_rel(root, &abs) }
    };
    let probe = |v: &super::layout::TileVersion, kind: PageKind, src: &str| -> Result<(), Refusal> {
        let Some(vs) = resolver.resolve(&v.source_id) else { return Err(Refusal::UnresolvedVersion) };
        let rel = rel_for(kind, src);
        if rel.is_empty() || !crate::files::rv::version_has_file_in(&budget, &vs.git_dir, &v.id, &rel) { return Err(Refusal::UnresolvedVersion) }
        Ok(())
    };
    for t in l.tiles() {
        if let Some(v) = &t.version { probe(v, t.kind, &t.source)? }
        if let Some(ov) = &t.overlay { if let Some(v) = &ov.version { probe(v, ov.kind, if ov.source.is_empty() { &t.source } else { &ov.source })? } }
    }
    Ok(())
}

/// The set command for a thread just selected (or returned to) on a connection: the stored layout of several tiles, whole, so the hub's table follows the thread
/// shown (another thread's page may have replaced it meanwhile). None: no such layout. The session's request id is advanced.
pub fn selection_set(st: &State, hub: &str, session: &Value) -> Option<(Value, u64)> {
    let sel = s(session, "sel");
    if sel.is_empty() || !st.threads.contains_key(sel) { return None }
    let l = parse_stored_layout(&session["drafts"], sel).filter(|l| l.tiles().len() >= 2)?;
    let linked = sel.contains('~');
    let root = if linked {
        st.threads.get(sel).map(|t| if !t.worktree.is_empty() { t.worktree.clone() } else { st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default() }).unwrap_or_default()
    } else { root_of(st, sel) };
    if root.is_empty() { return None }
    let rid = session["rid"].as_u64().unwrap_or(0);
    let net_color = s(&session["drafts"], "@view.netcolor") == "1";
    let mut p = json!({"root": root, "sources": watch_sources_net(&l, &root, linked, false, net_color)});
    if linked { p["on"] = json!(sel.split('~').next().unwrap_or("")); }
    Some((json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "kicad.watch.set", "p": p}).to_string()}), rid + 1))
}

/// The remembered layout of the session's project, applied through `commit_layout` (every guard, one writer). `explicit`: the person asked (`layout-restore-saved`),
/// whatever is open; else it is the by-itself return: only for a thread of this machine with nothing open in this session (no page, no stored layout, no Diff or
/// Review). Never starts KiCad: it only sets the layout and its watches. None: nothing to apply.
pub fn apply_memory(st: &State, hub: &str, session: &Value, client_id: Option<u64>, locale: &str, explicit: bool) -> Option<LayoutOut> {
    with_probe_budget(|| apply_memory_inner(st, hub, session, client_id, locale, explicit))
}
fn apply_memory_inner(st: &State, hub: &str, session: &Value, client_id: Option<u64>, locale: &str, explicit: bool) -> Option<LayoutOut> {
    let sel = s(session, "sel");
    if sel.is_empty() || sel.contains('~') || !st.threads.contains_key(sel) { return None }
    let root = root_of(st, sel);
    if root.is_empty() { return None }
    let d = &session["drafts"];
    let open = legacy_open(session, sel);
    if !explicit && (!open.is_empty() || parse_stored_layout(d, sel).is_some() || pages::diff_on(session, sel) || !s(d, "@view.bare").is_empty()) { return None }
    let mem = memory_layout(st, &root)?;
    if explicit {
        // under a KiCad holder's dialog the layout in use does not change
        let cur = parse_stored_layout(d, sel).unwrap_or_else(|| super::layout::derive_layout(&super::layout::DeriveInput {
            root: &root, open, diff_on: pages::diff_on(session, sel), gerbers: s(d, &format!("@view.gerbers:{sel}")) == "1",
            file: s(d, &format!("@view.file:{sel}")), sheet: s(d, &format!("@view.sheet:{sel}")), picked_board: &chosen_board(d, sel, &root), ..Default::default() }));
        let picked_abs = board_file("board", &root, &chosen_board(d, sel, &root));
        if hub_kicad_guard(&cur, &root, &picked_abs, client_id, None, None, false).locked.is_some() {
            let r = super::layout::Refusal::Locked;
            return Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) });
        }
    }
    Some(commit_checked(st, hub, session, sel, &root, &mem, false, client_id.unwrap_or(0), locale))
}

/// `layout-forget`: the project's remembered layout is cleared.
fn forget_memory(st: &State, hub: &str, session: &Value) -> Option<LayoutOut> {
    let sel = s(session, "sel");
    if sel.is_empty() || sel.contains('~') || !st.threads.contains_key(sel) { return None }
    let root = root_of(st, sel);
    if root.is_empty() { return None }
    let key = memory_key(&root);
    if st.settings.get(&key).is_none_or(|v| v.is_empty()) { return Some(LayoutOut::Ok(ViewOut { patch: json!({}), before: vec![], boards_look: false })) }
    let rid = session["rid"].as_u64().unwrap_or(0);
    Some(LayoutOut::Ok(ViewOut { patch: json!({"rid": rid + 1}), before: vec![json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "setting.set", "p": {"key": key, "value": ""}}).to_string()})], boards_look: false }))
}

/// Thin hub action handler over `present::layout` pure operations (per-session `@view.layout:<sel>`).
///
/// Handles: `layout-add`, `layout-close`, `layout-focus`, `layout-resize`, `layout-swap`,
/// `layout-move`, `layout-overlay`, `layout-unsplit`, `layout-maximize`, `layout-restore`, and the project's memory: `layout-restore-saved`, `layout-forget`.
/// Every malformed JSON, kind, side, mode, or field returns `LayoutOut::Refused` (`invalidInput`)
/// localized for `locale` with layout, drafts, and watches untouched.
/// `layout-resize` is geometry-only (never changes watches and never dismisses Diff/Review).
pub fn layout_action(st: &State, hub: &str, session: &Value, client_id: Option<u64>, locale: &str, action: &str, value: &str) -> Option<LayoutOut> {
    prof!("present.viewer.layout");
    with_probe_budget(|| layout_action_inner(st, hub, session, client_id, locale, action, value))
}
fn layout_action_inner(
    st: &State,
    hub: &str,
    session: &Value,
    client_id: Option<u64>,
    locale: &str,
    action: &str,
    value: &str,
) -> Option<LayoutOut> {
    use super::layout::{self, Overlay, PageKind, Refusal, Tile, TileVersion};
    let sel = s(session, "sel");
    if sel.is_empty() || !st.threads.contains_key(sel) {
        return None;
    }
    let refuse = |r: Refusal| Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) });

    let payload: Value = if value.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str::<Value>(value) {
            Ok(v) if v.is_object() => v,
            _ => return refuse(Refusal::InvalidInput),
        }
    };
    // the project's remembered layout: restored on the person's word, or forgotten (named so it cannot be taken for maximize's `layout-restore`)
    if action == "layout-restore-saved" { return apply_memory(st, hub, session, client_id, locale, true).or_else(|| refuse(Refusal::NotFound)) }
    if action == "layout-forget" { return forget_memory(st, hub, session) }
    let linked = sel.contains('~');
    let root = if linked {
        st.threads.get(sel).map(|t| if !t.worktree.is_empty() { t.worktree.clone() } else { st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default() }).unwrap_or_default()
    } else {
        root_of(st, sel)
    };
    let drafts = &session["drafts"];
    let picked_board = chosen_board(drafts, sel, &root);
    let sources = if linked { RailSources::default() } else { rail_sources_for(&root, &picked_board, s(drafts, &format!("@view:{sel}")), s(drafts, &format!("@view.file:{sel}")), s(drafts, &format!("@view.sheet:{sel}"))) };
    let cur = parse_stored_layout(drafts, sel).unwrap_or_else(|| {
        let picked_sch = if picked_board.is_empty() {
            String::new()
        } else if linked {
            schematic_for_board(&picked_board)
        } else if sources.docs["hasSheet"] != true {
            String::new()
        } else {
            sources.root_sheet.clone()
        };
        layout::derive_layout(&layout::DeriveInput {
            root: &root,
            open: legacy_open(session, sel),
            diff_on: pages::diff_on(session, sel),
            gerbers: s(drafts, &format!("@view.gerbers:{sel}")) == "1",
            gerbers_vs_board: {
                let f = s(drafts, &format!("@view.file:{sel}"));
                f.starts_with(crate::files::kicad::gerber::CMP) || f.starts_with("noboard\n")
            },
            file: s(drafts, &format!("@view.file:{sel}")),
            sheet: s(drafts, &format!("@view.sheet:{sel}")),
            picked_board: &picked_board,
            picked_sch: &picked_sch,
            mech_rel: s(drafts, &format!("@mech.part:{sel}")),
            files_dir: s(drafts, &format!("@files.dir:{sel}")),
            default_pcb: &sources.pcb,
            default_sch: &sources.sch,
            default_gerber_set: &sources.gerber_set,
        })
    });

    let picked_abs = board_file("board", &root, &picked_board);
    let guard = hub_kicad_guard(
        &cur,
        &root,
        &picked_abs,
        client_id,
        payload["locked"].as_str(),
        payload["kicadTile"].as_str(),
        linked,
    );
    let locked_ref = guard.locked.as_deref();
    let kicad_tile_ref = guard.kicad_tile.as_deref();

    let mut geometry_only = false;
    let res = match action {
        "layout-add" => {
            let Some(kind) = payload["kind"].as_str().and_then(PageKind::from_page_str) else {
                return refuse(Refusal::InvalidInput);
            };
            let side = match payload.get("side") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_str().and_then(parse_side) {
                    Some(s) => Some(s),
                    None => return refuse(Refusal::InvalidInput),
                },
            };
            let target = match payload.get("target") {
                None | Some(Value::Null) => None,
                Some(v) => match v.as_str() {
                    Some(s) if !s.is_empty() => Some(s),
                    Some(_) => None,
                    None => return refuse(Refusal::InvalidInput),
                },
            };
            let explicit_source = match payload.get("source") {
                None | Some(Value::Null) => "",
                Some(v) => match v.as_str() {
                    Some(s) => s,
                    None => return refuse(Refusal::InvalidInput),
                },
            };
            let source = if !explicit_source.is_empty() {
                explicit_source.to_string()
            } else {
                match kind {
                    PageKind::Board | PageKind::Solid3d => layout::sanitize_rel(&root, &sources.pcb),
                    PageKind::Schematic | PageKind::Simulation => layout::sanitize_rel(&root, &sources.sch),
                    PageKind::Gerbers => layout::sanitize_rel(&root, &sources.gerber_set),
                    _ => String::new(),
                }
            };
            let version: Option<TileVersion> = match payload.get("version") {
                None | Some(Value::Null) => None,
                Some(v) => match serde_json::from_value(v.clone()) {
                    Ok(ver) => Some(ver),
                    Err(_) => return refuse(Refusal::InvalidInput),
                },
            };
            let tile = Tile {
                id: cur.next_tile_id(),
                kind,
                source,
                explicit: !explicit_source.is_empty(),
                version,
                unresolved_version: false,
                overlay: None,
            };
            let bounds = match payload.get("bounds") {
                None => None,
                Some(v) => match serde_json::from_value::<[f32; 2]>(v.clone()) {
                    Ok([w,h]) if w.is_finite() && h.is_finite() && w > 0. && h > 0. => Some((w,h)),
                    _ => return refuse(Refusal::InvalidInput),
                },
            };
            layout::add_in_bounds(&cur, target, side, tile, bounds, guard.client_has_kicad, kicad_tile_ref, locked_ref)
        }
        "layout-close" => {
            let Some(tile) = payload["tile"].as_str().filter(|s| !s.is_empty()) else {
                return refuse(Refusal::InvalidInput);
            };
            layout::close(&cur, tile, locked_ref)
        }
        "layout-focus" => {
            let Some(tile) = payload["tile"].as_str().filter(|s| !s.is_empty()) else {
                return refuse(Refusal::InvalidInput);
            };
            layout::focus_tile(&cur, tile, locked_ref)
        }
        "layout-resize" => {
            geometry_only = true;
            let Some(split) = payload["split"].as_str().filter(|s| !s.is_empty()) else {
                return refuse(Refusal::InvalidInput);
            };
            let Some(ratio) = payload["ratio"].as_f64().map(|r| r as f32) else {
                return refuse(Refusal::InvalidInput);
            };
            let Some(bounds) = payload["bounds"].as_array().and_then(|a| {
                if a.len() == 2 { Some((a[0].as_f64()? as f32, a[1].as_f64()? as f32)) } else { None }
            }) else {
                return refuse(Refusal::InvalidInput);
            };
            layout::resize(&cur, split, ratio, bounds, layout::default_min_for(kicad_tile_ref), locked_ref)
        }
        "layout-swap" => {
            let (Some(a), Some(b)) = (payload["a"].as_str().filter(|s| !s.is_empty()), payload["b"].as_str().filter(|s| !s.is_empty())) else {
                return refuse(Refusal::InvalidInput);
            };
            geometry_only = true; // swap preserves focus id and tile payload
            layout::swap(&cur, a, b, locked_ref)
        }
        "layout-move" => {
            let (Some(tile), Some(target)) = (payload["tile"].as_str().filter(|s| !s.is_empty()), payload["target"].as_str().filter(|s| !s.is_empty())) else {
                return refuse(Refusal::InvalidInput);
            };
            let side = match payload.get("side") {
                None | Some(Value::Null) => layout::Side::Right,
                Some(v) => match v.as_str().and_then(parse_side) {
                    Some(s) => s,
                    None => return refuse(Refusal::InvalidInput),
                },
            };
            let prev_focus = cur.focus.clone();
            let r = layout::move_tile(&cur, tile, target, side, locked_ref);
            if let Ok(ref next) = r {
                geometry_only = next.focus == prev_focus;
            }
            r
        }
        // history per tile: the tile shows `version` of its own source (or its live file again, `null`); Compare is `layout-overlay`
        "layout-version" => {
            let Some(tile) = payload["tile"].as_str().filter(|s| !s.is_empty()) else { return refuse(Refusal::InvalidInput) };
            // a request names the version it wants: only an explicit `null` returns the tile to its live file (a missing property is not that)
            let version: Option<TileVersion> = match payload.get("version") {
                None => return refuse(Refusal::InvalidInput),
                Some(Value::Null) => None,
                Some(v) => match serde_json::from_value(v.clone()) { Ok(ver) => Some(ver), Err(_) => return refuse(Refusal::InvalidInput) },
            };
            layout::set_version(&cur, tile, version, locked_ref)
        }
        "layout-overlay" => {
            let Some(base) = payload["base"].as_str().or_else(|| payload["a"].as_str()).filter(|s| !s.is_empty()) else {
                return refuse(Refusal::InvalidInput);
            };
            let mode = match payload.get("mode") {
                None | Some(Value::Null) => layout::OverlayMode::Diff,
                Some(v) => match v.as_str().and_then(parse_overlay_mode) {
                    Some(m) => m,
                    None => return refuse(Refusal::InvalidInput),
                },
            };
            let ov_val = payload.get("overlay").or_else(|| payload.get("b"));
            match ov_val {
                Some(Value::String(ov_tile)) if !ov_tile.is_empty() => {
                    layout::merge_overlay(&cur, base, ov_tile.as_str(), mode, None, None, None, locked_ref)
                }
                Some(Value::Object(_)) => match serde_json::from_value::<Overlay>(ov_val.unwrap().clone()) {
                    Ok(ov) => layout::overlay(&cur, base, Some(ov), locked_ref),
                    Err(_) => return refuse(Refusal::InvalidInput),
                },
                Some(Value::Null) => layout::overlay(&cur, base, None, locked_ref),
                _ => return refuse(Refusal::InvalidInput),
            }
        }
        "layout-unsplit" => {
            let Some(tile) = payload["tile"].as_str().filter(|s| !s.is_empty()) else {
                return refuse(Refusal::InvalidInput);
            };
            let side = match payload.get("side") {
                None | Some(Value::Null) => layout::Side::Right,
                Some(v) => match v.as_str().and_then(parse_side) {
                    Some(s) => s,
                    None => return refuse(Refusal::InvalidInput),
                },
            };
            layout::split_overlay(&cur, tile, side, None, locked_ref).map(|o| o.layout)
        }
        "layout-maximize" => {
            let Some(tile) = payload["tile"].as_str().filter(|s| !s.is_empty()) else {
                return refuse(Refusal::InvalidInput);
            };
            let prev_focus = cur.focus.clone();
            let r = layout::maximize(&cur, tile, locked_ref);
            if let Ok(ref next) = r {
                geometry_only = next.focus == prev_focus;
            }
            r
        }
        "layout-restore" => {
            geometry_only = true;
            layout::restore(&cur, locked_ref)
        }
        _ => return None,
    };

    match res {
        Err(r) => refuse(r),
        Ok(next) => {
            // a version (a tile's own, or either side of a Compare) must resolve in this project, and its revision must hold the file, before anything is recorded
            if matches!(action, "layout-version" | "layout-overlay") {
                if let Err(r) = check_versions(&next, &root, linked) { return refuse(r) }
            }
            Some(commit_checked(st, hub, session, sel, &root, &next, geometry_only, client_id.unwrap_or(0), locale))
        }
    }
}

/// The board and schematic (root-relative) an agent's Split show means: the board it names, else the session's current pick, else the project's own;
/// the schematic is that board's sibling (the project's own schematic for the project's own board). The mutation and the read-back use the same pair.
pub fn split_sources(session: &Value, root: &str, linked: bool, path: &str) -> (String, String) {
    let sel = s(session, "sel");
    let l = path.to_ascii_lowercase();
    let named = if circuit_source(&l) || l.ends_with(".kicad_pcb") || l.ends_with(".pcbdoc") { super::layout::sanitize_rel(root, path) } else { String::new() };
    let pick = if named.is_empty() { chosen_board(&session["drafts"], sel, root) } else { named };
    if !pick.is_empty() { let sch = schematic_for_board(&pick); return (pick, sch) }
    if linked || root.is_empty() { return (String::new(), String::new()) }
    let f = cached_project_files(root);
    (super::layout::sanitize_rel(root, &f.pcb), super::layout::sanitize_rel(root, &f.sch))
}

/// Under a KiCad holder's dialog a show may only re-show the locked tile: the only tile, the page the show names, and the source it names (an
/// empty requested source is never "the same": it would stand for whatever the page's default is).
pub fn show_preserves_locked(cur: &super::layout::Layout, locked_id: &str, pk: Option<super::layout::PageKind>, rel: &str) -> bool {
    let Some(lt) = cur.tile(locked_id) else { return true };
    cur.tiles().len() == 1 && Some(lt.kind) == pk && lt.version.is_none() && lt.overlay.is_none() && !rel.is_empty() && rel == lt.source
}

/// Route an agent's idempotent `viewer_show(kind, path)` (`view-show` action):
/// - In multi-tile mode: routes through `layout::viewer_show` (focus or retarget, NEVER closes).
/// - In legacy single-tile/idle mode: idempotently opens/updates the requested page/source (NEVER closes
///   even if `kind` is already focused, including `"files"`).
pub fn viewer_show_action(
    st: &State,
    hub: &str,
    session: &Value,
    client_id: Option<u64>,
    locale: &str,
    kind: &str,
    path: &str,
) -> Option<LayoutOut> {
    use super::layout::{self, PageKind};
    let sel = s(session, "sel");
    if sel.is_empty() || !st.threads.contains_key(sel) {
        return None;
    }
    // the page the NORMALIZED kind names ("" with a board path is Board, "3d" with a model is Mech)
    let nk = show_kind(kind, path);
    let pk = PageKind::from_page_str(&nk);
    let linked = sel.contains('~');
    let root = if linked {
        st.threads.get(sel).map(|t| if !t.worktree.is_empty() { t.worktree.clone() } else { st.projects.get(&t.project).map(|p| p.root.clone()).unwrap_or_default() }).unwrap_or_default()
    } else {
        root_of(st, sel)
    };
    let drafts = &session["drafts"];
    let rel = layout::sanitize_rel(&root, path);
    if let Some(cur) = parse_stored_layout(drafts, sel) {
        let picked_abs = board_file("board", &root, &chosen_board(drafts, sel, &root));
        let guard = hub_kicad_guard(&cur, &root, &picked_abs, client_id, None, None, linked);
        // Split is not a tile kind: over a stored layout an agent's Split show never discards the person's tiles. A layout already holding the
        // Board and the Schematic of that source is focused on its Board; otherwise the missing one is added beside; else it is refused with why.
        if nk == "split" {
            let (board, sch) = split_sources(session, &root, linked, path);
            return Some(match layout::show_split(&cur, &board, &sch, guard.client_has_kicad, guard.locked.as_deref()) {
                Err(r) => LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) },
                Ok(next) => commit_checked(st, hub, session, sel, &root, &next, false, client_id.unwrap_or(0), locale),
            });
        }
        let Some(pk) = pk else { return None };
        return Some(match layout::viewer_show(&cur, pk, rel, guard.locked.as_deref()) {
            Err(r) => LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) },
            Ok(next) => commit_checked(st, hub, session, sel, &root, &next, false, client_id.unwrap_or(0), locale),
        });
    }
    // Legacy single-tile / idle mode: guard the CURRENT open tile (NOT the requested tile),
    // and check exact kind + source preservation before allowing during a dialog.
    let picked_board = chosen_board(drafts, sel, &root);
    let picked_abs = board_file("board", &root, &picked_board);
    if client_id.is_some() {
        let open = legacy_open(session, sel);
        if !open.is_empty() {
            let cur_derived = layout::derive_layout(&layout::DeriveInput {
                root: &root,
                open,
                diff_on: pages::diff_on(session, sel),
                gerbers: s(drafts, &format!("@view.gerbers:{sel}")) == "1",
                file: s(drafts, &format!("@view.file:{sel}")),
                sheet: s(drafts, &format!("@view.sheet:{sel}")),
                picked_board: &picked_board,
                ..Default::default()
            });
            let guard = hub_kicad_guard(&cur_derived, &root, &picked_abs, client_id, None, None, linked);
            if let Some(lid) = guard.locked.as_deref() {
                if !show_preserves_locked(&cur_derived, lid, pk, &rel) {
                    let r = layout::Refusal::Locked;
                    return Some(LayoutOut::Refused { code: r.code(), key: r.i18n_key(), text: r.text_for(locale) });
                }
            }
        }
    }
    let prev = s(drafts, &format!("@view:{sel}"));
    if pk == Some(PageKind::Files) && files_kind(prev) && path.is_empty() {
        return Some(LayoutOut::Ok(ViewOut { patch: json!({}), before: vec![], boards_look: false }));
    }
    // main's own `view` writer, without Files' toggle (a show never closes), on the page the normalized kind names and the source the path names:
    // another board is the picked board (as the Boards menu leaves it), a Gerber set is the set on show, a part is Mech's, a sheet is the schematic's sheet
    let named_file = matches!(pk, Some(PageKind::Files)) && !path.is_empty();
    if !named_file {
        let l = path.to_ascii_lowercase();
        let pcb_path = circuit_source(&l) || l.ends_with(".kicad_pcb") || l.ends_with(".pcbdoc");
        let sch_path = circuit_source(&l) || l.ends_with(".kicad_sch") || l.ends_with(".schdoc");
        let abs = if path.is_empty() { String::new() } else { trim_end(&abs_of(&root, path)) };
        let mut base = session.clone();
        let mut extra = serde_json::Map::new();
        let mut owned = false; // (a linked thread: the schematic is the one its owning board shows)
        match nk.as_str() {
            "board" | "3d" | "split" if pcb_path && !rel.is_empty() => {
                let own = s(&session["info"], &format!("fab.board:{sel}")) == rel;
                extra.insert(format!("@view.board:{sel}"), json!(if own { "" } else { rel.as_str() }));
            }
            // the schematic shown owns its board: the pick is that board (the project's own is no pick), whatever board was picked before
            "schematic" if sch_path && !rel.is_empty() => {
                let owner = rel.strip_suffix(".kicad_sch").map(|s| format!("{s}.kicad_pcb"));
                let own_board = s(&session["info"], &format!("fab.board:{sel}"));
                // the board that owns the schematic: a file of this folder, or (a thread of another machine) one of that project's boards as listed
                let boards = s(&session["info"], &format!("fab.boards:{sel}"));
                let known = |o: &str| if linked { boards.lines().any(|l| l == o) } else { std::path::Path::new(&abs_of(&root, o)).is_file() };
                // only a top-level schematic selects its owner; a child sheet (no board owns it) leaves the pick as the person's own sheet action does
                if let Some(o) = owner.filter(|o| known(o)) {
                    owned = linked;
                    extra.insert(format!("@view.board:{sel}"), json!(if o == own_board { String::new() } else { o }));
                }
            }
            "gerbers" if !abs.is_empty() => {
                extra.insert(format!("@view.gerbers:{sel}"), json!("1"));
                extra.insert(format!("@view.file:{sel}"), json!(abs));
            }
            _ => {}
        }
        if !extra.is_empty() { patch::merge(&mut base, &json!({"drafts": extra.clone()})); }
        let wire = match pk {
            Some(PageKind::Mech) if !path.is_empty() => format!("mech\t{path}"),
            Some(k) => k.as_str().to_string(),
            None => nk.clone(),
        };
        if let Some(mut vo) = legacy_view_inner(st, hub, &base, &wire, 0, true) {
            if let Some(dm) = vo.patch["drafts"].as_object_mut() { for (k, v) in &extra { dm.entry(k.clone()).or_insert(v.clone()); } }
            // a named sheet other than the schematic the picked board shows is the schematic's sheet (main's `sheet_action`, guarded the same way);
            // on a thread of another machine the sheet goes to that machine (`on`)
            if nk == "schematic" && sch_path {
                let shown = vo.patch["drafts"][format!("@view.file:{sel}")].as_str().unwrap_or("").to_string();
                let shown = if shown.is_empty() { if linked { String::new() } else { cached_project_files(&root).sch } } else { shown };
                if abs != shown && !owned {
                    let mut after = base.clone(); patch::merge(&mut after, &vo.patch);
                    match sheet_action_for(st, hub, &after, client_id, locale, &abs) {
                        Some(LayoutOut::Ok(v2)) => {
                            patch::merge(&mut vo.patch, &v2.patch);
                            for mut c in v2.before {
                                if linked {
                                    if let Some(txt) = c["text"].as_str().and_then(|x| serde_json::from_str::<Value>(x).ok()) {
                                        let mut m = txt; m["p"]["on"] = json!(sel.split('~').next().unwrap_or(""));
                                        c["text"] = json!(m.to_string());
                                    }
                                }
                                vo.before.push(c);
                            }
                        }
                        Some(refused @ LayoutOut::Refused { .. }) => return Some(refused),
                        None => {}
                    }
                }
            }
            return Some(LayoutOut::Ok(vo));
        }
    }
    let single = layout::Layout::single(layout::Tile {
        id: "t1".into(),
        kind: pk?,
        source: rel,
        explicit: !path.is_empty(),
        version: None,
        unresolved_version: false,
        overlay: None,
    }).ok()?;
    Some(LayoutOut::Ok(commit_layout(st, hub, session, sel, &root, &single, false, client_id.unwrap_or(0))))
}

/// Choose the surface for this connection and the document the frame would open.
pub fn surface(st: &State, viewer: &Value, params: &Value, thread: &str) -> Value {
    surface_with_session(st, viewer, params, &params["session"], thread)
}
pub fn surface_with_session(st: &State, viewer: &Value, params: &Value, session: &Value, thread: &str) -> Value {
    use super::design_mode::*;
    let page = s(viewer, "open");
    let linked = thread.contains('~');
    let document = if !matches!(page, "board" | "schematic") || viewer["gerbers"] == true || pages::diff_on(session, thread) {
        Document::OtherPage
    } else if viewer["has"][page].as_bool().is_none() {
        Document::Unknown
    } else {
        let present = !linked && viewer["has"][page] == true;
        if present { Document::Present } else { Document::Missing }
    };
    design_mode(Input {
        desktop: params["designDesktop"].as_u64(), linked, altium: viewer["cad"] == "altium", document,
        platform: Platform::host(), preference: Preference::read(st.settings.get(SETTING).map_or("", String::as_str)),
        visit: Visit::Normal, runtime: runtime_from_picture(&viewer["runtime"]), visit_started_after_stop: false,
        frame: match page { "board" => Some(Frame::Board), "schematic" => Some(Frame::Schematic), _ => None },
    }, AUTO_PLATFORMS)
}

#[cfg(test)]
#[test]
fn frame_switch_preserves_design_mode_and_unknown_documents_stay_distinct() {
    let st = State::new();
    for page in ["board", "schematic"] {
        for (has, why) in [(json!({"board":true,"schematic":true}), "runtimeUnknown"), (Value::Null, "documentUnknown"),
            (json!({"board":false,"schematic":false}), "missingDocument")] {
            assert_eq!(surface(&st, &json!({"open":page,"has":has}), &json!({"designDesktop":2}), "thread"),
                json!({"want":"viewer","why":why}));
        }
    }
}

pub(crate) fn has_management(root: &str) -> bool {
    let files = cached_project_files(root);
    !root.is_empty() && !crate::files::kicad::project::is_altium(&files)
        && [files.pcb, files.sch].iter().any(|p| std::path::Path::new(p).is_file())
}

/// Both doors name the same live management publication. A comparison's BOM is
/// a read-only report whose two labels come from the versions sent to review.bom.
pub(crate) fn design_panels(project: &str, versions: &str) -> Value {
    let Some(project) = cached_resolve_pro(project) else { return Value::Null };
    panel_scope(&project, versions)
}

fn panel_scope(project: &str, versions: &str) -> Value {
    let mut panels = json!({"bom":{"project":project,"title":"review.bom.working","refresh":"mgmt.refresh"}, "checks":{"project":project,"title":"review.checks.of","refresh":"kicad.checks.run"}});
    if let Some((old, new)) = versions.split_once('\n') {
        let revision = |source: &str| source.strip_prefix("git\t").and_then(|s| s.split('\t').nth(1))
            .map(|sha| sha.chars().take(8).collect::<String>()).unwrap_or_default();
        panels["bom"]["title"] = json!("review.bom.change");
        panels["bom"]["refresh"] = json!("rv-run");
        panels["bom"]["versions"] = json!([revision(old), revision(new)]);
    }
    panels
}
fn viewer_page<'a>(st: &State, template: &Value, session: &Value, root: &str, sources: impl FnOnce() -> &'a RailSources, shown: &mut ShownGerbers, defer_mech: bool) -> Option<(Value, Option<CachedMech>)> {
    let sel = s(session, "sel");
    let kind = s(&session["drafts"], &format!("@view:{sel}"));
    // a panel the helper opened (Diff, Files, Mech, Review: view.kind/view.path in the info, panel on) is the helper's page, not an idle viewer
    let info = &session["info"];
    // Diff and Review are pages.rs's: the thread carries their object beside the viewer
    match pages::kind_of(session, sel) {
        "diff" => return Some((template.clone(), None)),
        "review" => {
            let mut v = template.clone(); let o = v.as_object_mut()?;
            o.insert("open".into(), json!("review")); o.insert("review".into(), pages::review_json(session, sel));
            let chips: Vec<Value> = [("Board", "board"), ("Schematic", "schematic"), ("3D", "3d"), ("Mech", "mech"), ("Files", "files"), ("Review", "review")].iter().map(|(l, val)| json!({"label": l, "value": val, "on": *val == "review"})).collect();
            o.insert("choices".into(), Value::Array(chips));
            return Some((v, None));
        }
        _ => {}
    }
    // (the session's `panel` alone is no page: it stays on from another thread's Diff when a new thread is made or another one picked, and this thread has nothing open)
    if !s(info, &format!("view.kind:{sel}")).is_empty() || !s(info, &format!("view.path:{sel}")).is_empty() { return None }
    if kind.is_empty() { return Some((template.clone(), None)) }
    if !shows(kind) || !simple(st, session, sel) { return None }
    let sources = sources();
    let mut cached_mech: Option<CachedMech> = None;
    let mut v = match kind {
        // Mech: the part on show as a 3D model (View.want: "2|<root>|<abs part>"), the parts as chips (Mech.json)
        "mech" => {
            let chosen = s(&session["drafts"], &format!("@mech.part:{sel}"));
            let prev = s(&session["drafts"], &format!("@mech.prev:{sel}"));
            let cm = cached_mech_page(root, sel, chosen, prev);
            let mut v = template.clone(); let o = v.as_object_mut()?;
            o.insert("open".into(), json!("mech")); o.insert("key".into(), json!(cm.want));
            o.insert("mech".into(), if defer_mech { Value::Null } else { (*cm.value).clone() });
            cached_mech = Some(cm);
            v
        }
        // Split (Split.*): the schematic, the board and its 3D model, each a page of its own
        "split" => {
            let mut v = template.clone(); let o = v.as_object_mut()?;
            o.insert("open".into(), json!("split")); o.insert("key".into(), json!(key("split", root)));
            // a board picked in the Boards menu: each pane's source is that board's file (its schematic beside it), as kicad.watch's split keys them
            let chosen = chosen_board(&session["drafts"], sel, root);
            let picked = board_file("board", root, &chosen);
            // a sheet opened in the schematic pane is its source (`view-sheet`)
            let sheet = s(&session["drafts"], &format!("@view.sheet:{sel}")).to_string();
            let far = sel.contains('~');
            o.insert("panes".into(), Value::Array(["schematic", "board", "3d"].iter().map(|k| { let mut p = page(template, k, root, &session["drafts"], "", sources, shown);
                if !picked.is_empty() { let f = if *k == "schematic" { board_file("schematic", root, &chosen) } else { picked.clone() }; let kk = format!("{}{f}", key(k, root));
                    if *k != "3d" { p["layers"] = json!(kk); } else { p["layers"] = json!(""); } p["key"] = json!(kk); }
                if *k == "schematic" && !sheet.is_empty() { let kk = format!("{}{sheet}", key("schematic", root)); p["key"] = json!(kk); p["layers"] = json!(kk); }
                if let Some((empty, next)) = (!far && !root.is_empty()).then(|| pane_empty(k, sources)).flatten() {
                    p["empty"] = json!(empty);
                    p["emptyNext"] = json!(next);
                }
                p }).collect()));
            if let Some(b) = boards_menu(session, sel, root) { o.insert("boards".into(), b); }
            v
        }
        // Files: the folder on show, or an image, a PDF or a note opened from it (Fm.tab: they belong to Files)
        "files" => {
            let mut v = template.clone(); let o = v.as_object_mut()?;
            o.insert("open".into(), json!("files")); o.insert("key".into(), json!(""));
            o.insert("files".into(), files_page(st, root, sel, s(&session["drafts"], &format!("@files.dir:{sel}"))));
            v
        }
        "image" | "pdf" | "text" => {
            let mut v = template.clone(); let o = v.as_object_mut()?;
            o.insert("open".into(), json!(kind)); o.insert("key".into(), json!(""));
            let f = s(&session["drafts"], &format!("@view.file:{sel}"));
            // a file of a project on another machine is shown from this machine's copy of it (net/farfiles.rs)
            let page = if sel.contains('~') {
                let rel = f.strip_prefix(&format!("{}/", root.trim_end_matches('/'))).unwrap_or("");
                match crate::net::farfiles::copy(sel, rel) { Some(Ok(local)) => { let mut p = file_page(kind, &local); p["name"] = json!(crate::files::fm::last(rel)); p }, Some(Err(e)) => json!({"name": crate::files::fm::last(rel), "kind": kind, "url": "", "error": e}), None => json!({"name": crate::files::fm::last(rel), "kind": kind, "url": "", "loading": true}) }
            } else { file_page(kind, f) };
            let mut page = page;
            // the file's path in the project: the editor loads and saves by it (the folder on show may not be the file's own)
            if let Some(rel) = f.strip_prefix(&format!("{}/", root.trim_end_matches('/'))) { page["rel"] = json!(rel.replace('\\', "/")); }
            o.insert("file".into(), page);
            v
        }
        _ => { let mut v = page(template, kind, root, &session["drafts"], sel, sources, shown); if matches!(kind, "board" | "schematic" | "3d") { if let Some(b) = boards_menu(session, sel, root) { v["boards"] = b; } } v }
    };
    // the folder the Boards menu's paths are from (0.14's "Folder: <root>")
    if v["boards"].is_array() { v["boardsRoot"] = json!(root); }
    // the probe kept for this board, on the page and on each of Split's panes (each canvas lights it on its own source)
    if matches!(kind, "board" | "schematic" | "3d" | "split") {
        let pr = probe_of(st, session, sel, root);
        if let Some(ps) = v["panes"].as_array_mut() { for p in ps.iter_mut() { p["probe"] = json!(pr); } }
        v["probe"] = json!(pr);
    }
    let tab = if matches!(kind, "image" | "pdf" | "text") { "files" } else if v["gerbers"] == true { "gerbers" } else { kind };
    // (Gerbers is a chip while it is on show: a project's fab output, when there is some, is the Board page's file)
    let chips: Vec<Value> = [("Board", "board"), ("Schematic", "schematic"), ("3D", "3d"), ("Gerbers", "gerbers"), ("Mech", "mech"), ("Files", "files"), ("Review", "review")].iter()
        .filter(|(_, val)| *val != "gerbers" || tab == "gerbers").map(|(l, val)| json!({"label": l, "value": val, "on": *val == tab})).collect();
    v.as_object_mut()?.insert("choices".into(), Value::Array(chips));
    Some((v, cached_mech))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_limits_follow_the_hub_minimum_at_the_stored_ratio() {
        let leaf = |id| json!({"type":"tile","id":id,"kind":"board"});
        let node = serde_json::from_value(json!({"type":"split","id":"outer","axis":"row","ratio":0.5,
            "a":leaf("left"), "b":{"type":"split","id":"inner","axis":"col","ratio":0.25,
            "a":leaf("top"), "b":leaf("bottom")}})).unwrap();
        let mut limits = serde_json::Map::new();
        split_limits(&node,&mut limits);
        let m = super::super::layout::MIN_TILE_PX;
        assert_eq!(limits["outer"],json!([[m,m],[m,(m+super::super::layout::SPLIT_GUTTER_PX/2.)*4.]]));
        assert_eq!(limits["inner"],json!([[m,m],[m,m]]));
    }

    /// Thread switch with viewers open: two threads of one project, one on Board and one on Schematic. The connection holds ONE watch (the last
    /// thread's), so selecting the other thread watches its page again, unforced (the hub's kept plot is sent), its sheet kept; selecting it again
    /// with that watch in place sends nothing; Diff or Review on show, a closed viewer and a stored layout of several tiles send nothing.
    #[test] fn a_thread_selected_with_a_single_page_open_watches_that_page_again() {
        let _shows = shows_shared();
        let d = crate::plat::tmp::dir("selection-watch");
        let root = d.to_string_lossy().replace('\\', "/");
        std::fs::write(format!("{root}/a.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(format!("{root}/a.kicad_sch"), "(kicad_sch)").unwrap();
        std::fs::write(format!("{root}/a.kicad_pro"), "{}").unwrap();
        let mut st = State::new();
        st.apply_line(&json!({"$":"ProjectCreated","id":"p","title":"Board","root":root,"at":1}).to_string());
        for t in ["ta", "tb"] { st.apply_line(&json!({"$":"ThreadCreated","id":t,"project":"p","title":t,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string()); }
        let r = root_of(&st, "tb");
        let watches = |o: &ViewOut| o.before.iter().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).filter(|m| m["m"] == "kicad.watch").map(|m| m["p"].clone()).collect::<Vec<_>>();
        // ta drew its board last; tb (Schematic, on a sub-sheet) is selected
        let mut sess = json!({"sel":"tb","rid":7,"drafts":{"@view:ta":"board","@view:tb":"schematic","@view.sheet:tb":"sub.kicad_sch","@view.at":format!("0|{r}|")},"panel":false,"info":{}});
        let o = selection_watch(&st, "h", &sess).expect("tb's schematic is watched");
        let w = watches(&o);
        assert_eq!(w.len(), 1, "{:?}", o.before);
        assert_eq!((w[0]["kind"].as_str(), w[0]["root"].as_str(), w[0]["path"].as_str()), (Some("schematic"), Some(r.as_str()), Some("sub.kicad_sch")));
        assert!(w[0].get("force").is_none(), "a switch is no Retry: the kept plot is sent, not re-read");
        assert!(!o.boards_look);
        crate::session::patch::merge(&mut sess, &o.patch);
        assert_eq!(sess["drafts"]["@view.at"], format!("1|{r}|sub.kicad_sch"));
        assert_eq!(sess["drafts"]["@view.sheet:tb"], "sub.kicad_sch", "the sheet on show stays");
        assert_eq!(sess["rid"], 8);
        assert!(selection_watch(&st, "h", &sess).is_none(), "already watched: nothing more");
        // back to ta: its board again
        sess["sel"] = json!("ta");
        let w = watches(&selection_watch(&st, "h", &sess).expect("ta's board"));
        assert_eq!((w[0]["kind"].as_str(), w[0]["path"].as_str()), (Some("board"), Some("")));
        // nothing open, Diff or Review over the page, a layout of several tiles: not this function's
        let mut none = sess.clone(); none["drafts"]["@view:ta"] = json!("");
        assert!(selection_watch(&st, "h", &none).is_none());
        let mut files = sess.clone(); files["drafts"]["@view:ta"] = json!("files");
        assert!(selection_watch(&st, "h", &files).is_none(), "Files draws no plot");
        let mut diff = sess.clone(); diff["info"]["view.kind:ta"] = json!("diff");
        assert!(selection_watch(&st, "h", &diff).is_none());
        let two = json!({"version":1,"root":{"type":"split","id":"s1","axis":"row","ratio":0.5,"a":{"type":"tile","id":"x1","kind":"board","source":""},"b":{"type":"tile","id":"x2","kind":"schematic","source":""}},"focus":"x1","maximized":null});
        assert_eq!(parse_stored_layout(&json!({"@view.layout:ta": two.to_string()}), "ta").map(|l| l.tiles().len()), Some(2), "the fixture is a stored layout");
        let mut tiled = sess.clone(); tiled["drafts"]["@view.layout:ta"] = json!(two.to_string());
        assert!(selection_watch(&st, "h", &tiled).is_none(), "selection_set's");
    }

    /// Windows QA F2 (0.17): a thread's worktree board was on show (watched as `0|<worktree>|<file>`); the project then got its `.kicad_pro`,
    /// became hardware, and `root_of` moved to the main checkout. The page is watched again from there, once, as its Retry would; nothing
    /// moved, a Gerbers page and a far thread send nothing.
    #[test] fn a_page_whose_root_moved_to_the_main_checkout_is_watched_again_once() {
        let _shows = shows_shared();
        let d = crate::plat::tmp::dir("rewatch-moved");
        let main = d.to_string_lossy().replace('\\', "/");
        let wt = format!("{main}/.backplane/worktrees/lane");
        std::fs::create_dir_all(format!("{wt}/boards/b")).unwrap();
        std::fs::write(format!("{wt}/boards/b/b.kicad_pcb"), "(kicad_pcb)").unwrap();
        let mut st = State::new();
        st.apply_line(&json!({"$":"ProjectCreated","id":"p","title":"Board","root":main,"at":1}).to_string());
        st.apply_line(&json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"lane","worktree":wt,"provider":"claude","model":"","at":2}).to_string());
        let file = format!("{wt}/boards/b/b.kicad_pcb");
        let sess = json!({"sel":"t","rid":5,"drafts":{"@view:t":"board","@view.file:t":file,"@view.at":format!("0|{wt}|{file}")},"panel":false,"info":{}});
        // not hardware yet: shown from the worktree, as watched
        assert!(rewatch_moved(&st, "h", &sess).is_none(), "nothing moved");
        // the project's first .kicad_pro, in the main checkout: hardware (hardware_cached keeps a reading 10 s, so a second folder)
        let st2 = { let mut s = State::new();
            let main2 = format!("{main}2"); let wt2 = format!("{main2}/.backplane/worktrees/lane");
            for base in [main2.clone(), wt2.clone()] { std::fs::create_dir_all(format!("{base}/boards/b")).unwrap(); std::fs::write(format!("{base}/boards/b/b.kicad_pcb"), "(kicad_pcb)").unwrap(); }
            std::fs::write(format!("{main2}/boards/b/b.kicad_pro"), "{}").unwrap();
            s.apply_line(&json!({"$":"ProjectCreated","id":"p","title":"Board","root":main2,"at":1}).to_string());
            s.apply_line(&json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"lane","worktree":wt2,"provider":"claude","model":"","at":2}).to_string());
            (s, main2, wt2) };
        let (st2, main2, wt2) = st2;
        assert_eq!(root_of(&st2, "t"), main2, "a hardware project's design is shown from its main checkout");
        let file2 = format!("{wt2}/boards/b/b.kicad_pcb");
        let mut sess2 = json!({"sel":"t","rid":5,"drafts":{"@view:t":"board","@view.file:t":file2,"@view.at":format!("0|{wt2}|{file2}")},"panel":false,"info":{}});
        let o = rewatch_moved(&st2, "h", &sess2).expect("the moved page is watched again");
        let w: Vec<Value> = o.before.iter().filter_map(|c| serde_json::from_str::<Value>(c["text"].as_str()?).ok()).filter(|m| m["m"] == "kicad.watch").collect();
        assert_eq!(w.len(), 1, "{:?}", o.before);
        assert_eq!((w[0]["p"]["kind"].as_str(), w[0]["p"]["root"].as_str(), w[0]["p"]["force"].as_bool()), (Some("board"), Some(main2.as_str()), Some(true)));
        crate::session::patch::merge(&mut sess2, &o.patch);
        assert_eq!(sess2["drafts"]["@view.at"], format!("0|{main2}|"));
        assert!(rewatch_moved(&st2, "h", &sess2).is_none(), "once: the new key is the one watched");
        // a Gerbers page and a far thread are left alone
        let mut g = sess2.clone(); g["drafts"]["@view.at"] = json!(format!("0|{wt2}|")); g["drafts"]["@view.gerbers:t"] = json!("1");
        assert!(rewatch_moved(&st2, "h", &g).is_none());
        let far = json!({"sel":"peer~t","rid":5,"drafts":{"@view:peer~t":"board","@view.at":format!("0|{wt2}|")},"panel":false,"info":{}});
        assert!(rewatch_moved(&st2, "h", &far).is_none());
        // Windows spellings of one folder are no move
        assert!(!moved_root(r"E:\p\first-board", "E:/p/first-board/") && moved_root(r"E:\p\first-board\.backplane\worktrees\w", "E:/p/first-board"));
        let _ = std::fs::remove_dir_all(&d); let _ = std::fs::remove_dir_all(&main2);
    }
    fn fx() -> Value { serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/panel.json"))).unwrap() }
    fn state() -> (State, String) {
        let mut st = State::new();
        for l in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(l); }
        (st, "t1700000003-8".into())
    }
    /// The Gerber set cache is bounded, never drops a set a live session's layout names while unreferenced entries can go instead, one session's refresh never
    /// removes another's, and a referenced set the caps did drop is resolved again, not answered by the project as a whole.
    #[test] fn the_gerber_set_cache_is_bounded_and_keeps_what_live_layouts_name() {
        use super::super::layout::{Layout, PageKind, Tile};
        let gerbers = |src: &str| Layout::single(Tile { id: "t1".into(), kind: PageKind::Gerbers, source: src.into(), explicit: true, version: None, unresolved_version: false, overlay: None }).unwrap();
        let d = crate::plat::tmp::dir("gcache");
        let root = d.to_string_lossy().into_owned();
        for set in ["a", "b"] { std::fs::create_dir_all(d.join(format!("mfg/{set}"))).unwrap(); std::fs::write(d.join(format!("mfg/{set}/x-F_Cu.gbr")), "%FSLAX46Y46*%M02*").unwrap(); }
        // two sessions of one project: B's refresh does not remove A's set, below every limit
        refresh_gerber_sets_for(701, &root, &gerbers("mfg/a"));
        refresh_gerber_sets_for(702, &root, &gerbers("mfg/b"));
        assert_eq!(cached_gerber_set_exists(&root, "mfg/a"), Some(true), "session A's set stays when session B refreshes its own");
        assert_eq!(cached_gerber_set_exists(&root, "mfg/b"), Some(true));
        // past the project's bound the unreferenced entries go first, oldest first; the referenced stay
        { let mut c = gerber_set_state().lock().unwrap(); for i in 0..(GERBER_PER_ROOT + 5) { gerber_put(&mut c, &root, &format!("mfg/old{i}"), true); } }
        assert_eq!(cached_gerber_set_exists(&root, "mfg/old0"), None, "the oldest unreferenced entry is gone");
        assert_eq!(cached_gerber_set_exists(&root, "mfg/a"), Some(true), "a set a live layout names is kept while others can go");
        assert_eq!(cached_gerber_set_exists(&root, "mfg/b"), Some(true));
        // the whole cache is bounded too
        { let mut c = gerber_set_state().lock().unwrap(); for i in 0..(GERBER_TOTAL + 10) { gerber_put(&mut c, &format!("/p/evict-total-{i}"), "mfg/a", false); } }
        let total = gerber_set_state().lock().unwrap().map.len();
        assert!(total <= GERBER_TOTAL, "the whole cache is bounded: {total}");
        assert_eq!(cached_gerber_set_exists(&format!("/p/evict-total-{}", GERBER_TOTAL + 9), "mfg/a"), Some(false));
        // a referenced set the caps had to drop is resolved again, never the project's availability as a whole
        { let mut c = gerber_set_state().lock().unwrap(); c.map.remove(&(root.clone(), "mfg/a".to_string())); }
        assert_eq!(cached_gerber_set_exists(&root, "mfg/a"), None);
        assert!(gerber_set_resolved(&root, "mfg/a"), "resolved on demand");
        assert!(!gerber_set_resolved(&root, "mfg/never-there"), "a set with no members is not 'available' because the project has some");
        // an owner whose layout no longer names the set releases it
        refresh_gerber_sets_for(701, &root, &Layout::empty());
        let c = gerber_set_state().lock().unwrap();
        assert!(!gerber_referenced(&c, &root, "mfg/a") && gerber_referenced(&c, &root, "mfg/b"));
    }
    /// Within the 8-tile limit live layouts cannot thrash the cache: four sessions of one project each drawing eight distinct sets (32, past the 16 a project gets
    /// by default) keep every set they name.
    #[test] fn live_layouts_of_one_project_never_lose_the_gerber_sets_they_name() {
        use super::super::layout::{Layout, PageKind, Tile, MAX_TILES};
        let d = crate::plat::tmp::dir("gthrash");
        let root = d.to_string_lossy().into_owned();
        let mut owners = vec![];
        for o in 0..4u64 {
            let mut l: Option<Layout> = None;
            for i in 0..MAX_TILES {
                let set = format!("mfg/o{o}s{i}");
                std::fs::create_dir_all(d.join(&set)).unwrap(); std::fs::write(d.join(format!("{set}/x-F_Cu.gbr")), "%FSLAX46Y46*%M02*").unwrap();
                let tile = Tile { id: format!("t{}", i + 1), kind: PageKind::Gerbers, source: set, explicit: true, version: None, unresolved_version: false, overlay: None };
                l = Some(match l { None => Layout::single(tile).unwrap(), Some(l) => super::super::layout::add(&l, None, super::super::layout::Side::Right, tile, false, None).unwrap() });
            }
            owners.push((700 + o, l.unwrap()));
        }
        for (o, l) in &owners { refresh_gerber_sets_for(*o, &root, l); }
        for o in 0..4u64 { for i in 0..MAX_TILES { assert_eq!(cached_gerber_set_exists(&root, &format!("mfg/o{o}s{i}")), Some(true), "set o{o}s{i} is named by a live layout"); } }
        // other entries are what goes first when the bound is reached
        { let mut c = gerber_set_state().lock().unwrap(); for i in 0..40 { gerber_put(&mut c, &root, &format!("mfg/other{i}"), true); } }
        assert_eq!(cached_gerber_set_exists(&root, "mfg/o0s0"), Some(true));
        assert_eq!(cached_gerber_set_exists(&root, "mfg/o3s7"), Some(true));
    }
    /// A child sheet named outside the project folder is never read; one budget serves a whole operation.
    #[test] fn the_hierarchy_walk_stays_inside_the_project_and_an_operation_has_one_probe_budget() {
        let outer = crate::plat::tmp::dir("hier-outer");
        let (root, outside) = (outer.join("proj"), outer.join("outside"));
        std::fs::create_dir_all(&root).unwrap(); std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("top.kicad_sch"), "(kicad_sch (sheet (property \"Sheetfile\" \"in.kicad_sch\")) (sheet (property \"Sheetfile\" \"../outside/out.kicad_sch\")))").unwrap();
        std::fs::write(root.join("in.kicad_sch"), "(kicad_sch)").unwrap();
        std::fs::write(outside.join("out.kicad_sch"), "(kicad_sch)").unwrap();
        let r = root.to_string_lossy().into_owned();
        let seen = hierarchy_of(&format!("{r}/top.kicad_sch"), &r);
        assert!(seen.iter().any(|f| f.ends_with("/in.kicad_sch")), "{seen:?}");
        assert!(seen.iter().all(|f| !f.contains("outside")), "a child outside the project is skipped: {seen:?}");
        let (a, b) = with_probe_budget(|| (probe_budget(), probe_budget()));
        assert!(std::sync::Arc::ptr_eq(&a, &b), "the checks of one operation share one deadline");
        assert!(!std::sync::Arc::ptr_eq(&probe_budget(), &probe_budget()), "outside an operation each caller has its own");
    }
    #[test]
    fn empty_gerbers_page_has_a_lit_rail_entry_until_closed() {
        let (st, th) = state();
        let session = json!({"sel":th});
        let template = json!({"open":"board", "gerbers":true, "hasGerbers":false});
        let v = viewer_json(&st, &template, &session).unwrap();
        let rows = v["rail"].as_array().unwrap();
        assert!(rows.iter().any(|r| r["id"] == "gerbers" && r["state"] == "on"));
        assert_eq!(rows.iter().filter(|r| r["state"] == "on").count(), 1);
        let closed = viewer_json(&st, &json!({"open":"", "hasGerbers":false}), &session).unwrap();
        assert!(closed["rail"].as_array().unwrap().iter().all(|r| r["id"] != "gerbers"));
    }
    #[test] fn the_threads_browser_is_a_page_with_nothing_to_watch() {
        let (st, th) = state();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let session = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o = view_action(&st, "h", &session, "browser").unwrap();
        assert!(o.before.is_empty() && !o.boards_look, "no kicad.watch for a page of frames");
        assert_eq!(o.patch["drafts"][format!("@view:{th}")], json!("browser"));
        let mut s2 = session.clone(); crate::session::patch::merge(&mut s2, &o.patch);
        let v = viewer_json(&st, &template, &s2).unwrap();
        assert_eq!((v["open"].clone(), v["key"].clone()), (json!("browser"), json!("")));
        // from a board: the watch is stopped
        let board = json!({"sel": th, "rid": 5, "drafts": {format!("@view:{th}"): "board", "@view.at": "0|/tmp/soak2|"}, "open": {}, "adding": false, "panel": false, "info": {}});
        assert_eq!(view_action(&st, "h", &board, "browser").unwrap().before.len(), 1);
    }
    /// A thread of another machine (drawn from its mirror, `<link>~<id>`; its project's folder is a folder over there): the viewer opens, and the watch goes to that machine.
    #[test] fn a_thread_of_another_machine_opens_the_viewer_and_its_watch_goes_there() {
        let mut st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"L~p1","title":"Board","root":"/desk/board","at":1}"#, r#"{"$":"ThreadCreated","id":"L~t1","project":"L~p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#] { st.apply_line(l); }
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let session = json!({"sel": "L~t1", "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o = view_action(&st, "h", &session, "board").expect("a far thread opens the viewer");
        let w: Value = serde_json::from_str(o.before[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((w["m"].as_str(), w["p"]["on"].as_str(), w["p"]["root"].as_str(), w["p"]["kind"].as_str()), (Some("kicad.watch"), Some("L"), Some("/desk/board"), Some("board")));
        let mut s2 = session.clone(); crate::session::patch::merge(&mut s2, &o.patch);
        let v = viewer_json(&st, &template, &s2).expect("and draws it");
        assert_eq!((v["open"].as_str(), v["key"].as_str()), (Some("board"), Some("0|/desk/board|")));
        assert!(v.get("rail").is_none() && v.get("has").is_none(), "linked project files are on the other machine");
        // this machine's own thread asks for no machine
        let (mine, th) = state(); let own = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        assert!(!view_action(&mine, "h", &own, "board").unwrap().before[0]["text"].as_str().unwrap().contains("\"on\""));
    }
    #[test] fn a_part_an_agent_showed_on_another_machine_opens_in_mech_there() {
        let mut st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"L~p1","title":"Board","root":"/desk/board","at":1}"#, r#"{"$":"ThreadCreated","id":"L~t1","project":"L~p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#] { st.apply_line(l); }
        let session = json!({"sel": "L~t1", "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o = view_action(&st, "h", &session, "mech\t/desk/board/mech/a.step").unwrap();
        let w: Value = serde_json::from_str(o.before[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((w["p"]["kind"].as_str(), w["p"]["path"].as_str(), w["p"]["on"].as_str()), (Some("3d"), Some("/desk/board/mech/a.step"), Some("L")));
    }
    #[test] fn another_machines_parts_and_files_come_from_its_listing() {
        assert_eq!(parts_in_listing("d\t0\told\nf\t10\tb.STEP\nf\t3\tnotes.md\nf\t9\ta.glb\nf\t1\t.hidden.step\n"), ["mech/a.glb", "mech/b.STEP"]);
        let mut st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"L~p1","title":"Board","root":"/desk/board","at":1}"#, r#"{"$":"ThreadCreated","id":"L~t1","project":"L~p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#] { st.apply_line(l); }
        // (no machine answers in a test: the page waits for the listing, and offers no download from this machine)
        let f = files_page(&st, "/desk/board", "L~t1", "");
        assert_eq!((f["ready"].as_bool(), f["zip"].as_str(), f["error"].as_str()), (Some(false), Some(""), Some("")));
        assert_eq!(parts_of("/desk/board", "L~t1", "mech/x.step"), ["mech/x.step"], "a part an agent showed is kept before the listing comes");
    }
    #[test] fn a_panel_the_helper_opened_is_not_drawn_as_an_idle_viewer() {
        let (st, th) = state();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let idle = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        assert!(viewer_json(&st, &template, &idle).is_some(), "nothing open: the idle template");
        let mut diff = idle.clone(); diff["panel"] = json!(true); diff["info"] = json!({format!("view.kind:{th}"): "diff"});
        assert!(viewer_json(&st, &template, &diff).is_some(), "Diff on show is pages.rs's: the thread carries its diff beside the viewer");
        let mut kind = idle.clone(); kind["info"] = json!({format!("view.kind:{th}"): "mech"});
        assert!(viewer_json(&st, &template, &kind).is_none(), "a view.kind in the info alone is the helper's too");
        // Diff open on another thread leaves the session's panel on: this thread, with nothing of its own open, is still drawn (a new thread made from the + after Diff was refused)
        let mut other = idle.clone(); other["panel"] = json!(true); other["info"] = json!({"view.kind:t-other": "diff", "panel:t-other": "1"});
        assert_eq!(viewer_json(&st, &template, &other), viewer_json(&st, &template, &idle), "the panel left on by another thread: the idle viewer");
        let mut board = other.clone(); board["drafts"] = json!({format!("@view:{th}"): "board", "@view.at": "0|/tmp/soak2|"});
        assert!(viewer_json(&st, &template, &board).is_some(), "and its own drawing is drawn");
    }
    /// Follow agent (issue 1229): an agent's saved kicad_edit in a thread with Follow on is a focus (page, sheet, box) in the viewer's picture; not with it
    /// off or paused, and a person's pause and resume are the thread's own state, the same for every client.
    #[test] fn an_agents_edit_is_a_focus_in_the_viewer_picture_only_while_following() {
        use crate::files::kicad::follow;
        let (st, th) = state();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let o = view_action(&st, "h", &json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}}), "board").unwrap();
        let mut session = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}}); crate::session::patch::merge(&mut session, &o.patch);
        let edit = json!({"saved": "/p/b.kicad_pcb", "results": [{"routed": [{"net": "+3V3", "length": 9.0, "vias": 0, "layers": ["F.Cu"], "box": [10.0, 20.0, 30.0, 24.0]}]}]});
        let pic = |s: &Value| viewer_json(&st, &template, s).unwrap()["follow"].clone();
        assert_eq!(pic(&session)["on"], json!(false), "off until the person turns it on");
        assert!(follow::record(&th, "/p/b.kicad_pcb", "/p/b.kicad_sch", &edit).is_none());
        assert_eq!(pic(&session)["focus"], Value::Null, "off: no focus in the picture");
        follow::act(&th, "on");
        follow::record(&th, "/p/b.kicad_pcb", "/p/b.kicad_sch", &edit).expect("on");
        let p = pic(&session);
        assert_eq!((p["on"].clone(), p["seq"].clone(), p["focus"]["page"].clone(), p["focus"]["sheet"].clone(), p["focus"]["net"].clone()), (json!(true), json!(1), json!("board"), json!(""), json!("+3V3")));
        assert_eq!(p["focus"]["box"].as_array().map(|b| b.len()), Some(4));
        follow::act(&th, "pause");
        assert!(follow::record(&th, "/p/b.kicad_pcb", "/p/b.kicad_sch", &edit).is_none(), "paused: nothing new");
        let p = pic(&session); assert_eq!((p["paused"].clone(), p["seq"].clone()), (json!(true), json!(1)));
        follow::act(&th, "resume");
        follow::record(&th, "/p/b.kicad_sch", "/p/b.kicad_sch", &json!({"results": [{"updated": [{"ref": "U5", "at": [1.0, 2.0]}]}]})).expect("resumed");
        let p = pic(&session); assert_eq!((p["seq"].clone(), p["focus"]["page"].clone()), (json!(2), json!("schematic")));
        follow::act(&th, "off");
    }
    #[test] fn the_view_action_and_the_viewer_of_board_schematic_and_3d_are_the_helpers() {
        let (st, th) = state(); let f = fx();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        for kind in ["board", "schematic", "3d"] {
            let want = &f[kind];
            let session = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
            let o = view_action(&st, "h", &session, kind).unwrap();
            assert_eq!(o.before, want["cmds"].as_array().unwrap()[..1].to_vec(), "{kind}: kicad.watch");
            assert!(o.boards_look, "{kind}");
            for (k, v) in want["drafts"].as_object().unwrap() { if k != "@fab.at" { assert_eq!(&o.patch["drafts"][k], v, "{kind}: {k}"); } }
            // the viewer on the session the action answered
            let mut s2 = session.clone(); crate::session::patch::merge(&mut s2, &o.patch);
            let got = viewer_json(&st, &template, &s2).unwrap();
            for (k, v) in want["viewer"].as_object().unwrap() { assert_eq!(got.get(k), Some(v), "{kind}: viewer.{k}"); }
        }
        // closing sends the stop, and a second open of the same kind sends nothing
        let s_open = json!({"sel": th, "rid": 5, "drafts": {"@view:t1700000003-8": "board", "@view.at": "0|/tmp/soak2|"}, "open": {}, "adding": false, "panel": false, "info": {}});
        assert!(view_action(&st, "h", &s_open, "board").unwrap().before.is_empty());
        let close = view_action(&st, "h", &s_open, "").unwrap();
        assert_eq!(close.before.len(), 1); assert!(!close.boards_look);
        assert!(close.before[0]["text"].as_str().unwrap().contains("\"kind\":\"\""));
        // Files is ported: opening it from a board stops the watch (a drawing's source is not the folder's), and Review is ported (session/pages.rs)
        let f = view_action(&st, "h", &s_open, "files").unwrap();
        assert_eq!(f.before.len(), 1); assert!(f.before[0]["text"].as_str().unwrap().contains("\"kind\":\"\"")); assert!(!f.boards_look);
        assert_eq!(f.patch["drafts"][format!("@view:{th}")], "files");
        assert!(view_action(&st, "h", &s_open, "review").is_some(), "Review is drawn from the session (session/pages.rs)");
    }


    fn files_world(tag: &str) -> (State, String, crate::plat::tmp::TempDir) {
        let d = crate::plat::tmp::canonical(&format!("fm-pres-{tag}")); std::fs::create_dir_all(d.join("docs/deep")).unwrap(); std::fs::create_dir_all(d.join("mech")).unwrap();
        for (f, c) in [("notes.md", "# n"), ("a.kicad_pcb", "(kicad_pcb)"), ("pic.png", "x"), ("doc.pdf", "x"), ("m.step", "x"), ("plain.bin", "x"), ("docs/a.txt", "a"), (".env", "k"), ("docs/server.key", "k")] { std::fs::write(d.join(f), c).unwrap(); }
        let mut st = State::new(); for l in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(l); }
        let th = "t1700000003-8".to_string(); let proj = st.threads.get(&th).map(|t| t.project.clone()).unwrap();
        if let Some(p) = st.projects.get_mut(&proj) { p.root = d.to_string_lossy().into_owned(); p.title = "My: Board".into(); }
        (st, th, d)
    }
    /// Windows QA F6 (0.17): "Files · Project" listed the onboarding thread's worktree. The folder listed stays the thread's own; the trail's
    /// first crumb says which it is: "Project" for the project's main checkout, the thread's name (or "This thread's copy") for its worktree.
    #[test] fn the_files_trail_names_the_main_checkout_project_and_a_worktree_the_threads_copy() {
        let (mut st, th, d) = files_world("scope"); let main = d.to_string_lossy().into_owned();
        let wt = d.join(".backplane").join("worktrees").join("w1"); std::fs::create_dir_all(wt.join("boards")).unwrap();
        let wt = wt.to_string_lossy().into_owned();
        assert_eq!(files_page(&st, &main, &th, "")["trail"][0], json!({"label":"Project","action":"fm-cd","value":""}), "the main checkout is the project");
        st.threads.get_mut(&th).unwrap().title = "Amp layout".into();
        let f = files_page(&st, &wt, &th, "boards");
        assert_eq!(f["trail"][0], json!({"label":"Amp layout","action":"fm-cd","value":"","literal":true}), "a worktree is the thread's copy, by its name");
        assert_eq!(f["trail"][1]["label"], "boards");
        st.threads.get_mut(&th).unwrap().title = " ".into();
        assert_eq!(files_page(&st, &wt, &th, "")["trail"][0]["label"], "This thread's copy", "no name");
        assert_eq!(files_root_crumb(r"E:\p\first-board\.backplane\worktrees\w1", "New thread")["label"], "New thread", "Windows spelling");
        assert_eq!(files_root_crumb(r"E:\p\first-board", "New thread")["label"], "Project");
        // the header and a tile name the folder as the listing does
        let viewer = json!({"files": {"trail": [files_root_crumb(&wt, "Amp layout")]}});
        assert_eq!(page_root_crumb(&viewer)["label"], "Amp layout"); assert_eq!(page_root_crumb(&json!({}))["label"], "Project");
    }
    #[test] fn pressing_files_while_files_is_on_show_closes_it() {
        let (st, th, d) = files_world("toggle");
        let mut s1 = sess(&th, json!({}));
        let o = view_action(&st, "h", &s1, "files").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(s1["drafts"][format!("@view:{th}")], json!("files"), "the first press opens");
        let o = view_action(&st, "h", &s1, "files").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(s1["drafts"][format!("@view:{th}")], json!(""), "the second press closes");
        let o = view_action(&st, "h", &s1, "files").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(s1["drafts"][format!("@view:{th}")], json!("files"), "and the next opens again");
        let o = view_action(&st, "h", &s1, "board").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(s1["drafts"][format!("@view:{th}")], json!("board"), "another tab is never a toggle");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_project_with_several_boards_lists_them_and_a_pick_watches_that_board() {
        let (st, th, d) = files_world("boards"); let root = d.to_string_lossy().into_owned();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let mut s1 = sess(&th, json!({})); let o = view_action(&st, "h", &s1, "board").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert!(viewer_json(&st, &template, &s1).unwrap().get("boards").is_none(), "one board: no menu");
        crate::session::patch::merge(&mut s1, &json!({"info": {format!("fab.boards:{th}"): "a/a.kicad_pcb\nb/b.kicad_pcb", format!("fab.board:{th}"): "b/b.kicad_pcb"}}));
        let mut unknown = s1.clone(); crate::session::patch::merge(&mut unknown, &json!({"info": {format!("fab.board:{th}"): ""}}));
        let u = viewer_json(&st, &template, &unknown).unwrap()["boards"].clone();
        assert!(u.as_array().unwrap().iter().all(|r| r["on"] == false), "the board on show not known yet: none is lit (the first by name was not the one drawn): {u}");
        let b = viewer_json(&st, &template, &s1).unwrap()["boards"].clone();
        assert_eq!((b[0]["on"].as_bool(), b[1]["on"].as_bool(), b[1]["label"].as_str()), (Some(false), Some(true), Some("b/b")));
        assert!(board_action(&st, "h", &s1, "c/c.kicad_pcb").is_none(), "only a listed board");
        let o = board_action(&st, "h", &s1, "a/a.kicad_pcb").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(sent(&o.before[0])["path"], json!(format!("{root}/a/a.kicad_pcb")), "{:?}", o.before);
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["boards"][0]["on"], true);
        let _ = std::fs::remove_dir_all(&d);
    }
    /// a command's request params (the JSON text it sends), so paths compare as values whatever the platform's separators
    fn sent(c: &Value) -> Value { serde_json::from_str::<Value>(c["text"].as_str().unwrap_or("")).unwrap_or(Value::Null)["p"].clone() }
    #[test] fn a_picked_board_stays_across_board_schematic_3d_split_and_reopening() {
        let (st, th, d) = files_world("keep"); let root = d.to_string_lossy().into_owned();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let mut s1 = sess(&th, json!({})); let o = view_action(&st, "h", &s1, "board").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        crate::session::patch::merge(&mut s1, &json!({"info": {format!("fab.boards:{th}"): "a/a.kicad_pcb\nb/b.kicad_pcb", format!("fab.board:{th}"): "b/b.kicad_pcb"}}));
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["boards"][1]["default"], true, "the project's own board is marked");
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["boardsRoot"], json!(root));
        let o = board_action(&st, "h", &s1, "a/a.kicad_pcb").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let o = view_action(&st, "h", &s1, "schematic").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(sent(&o.before[0])["path"], json!(format!("{root}/a/a.kicad_sch")), "{:?}", o.before);
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["boards"][0]["on"], true, "the schematic page names the board picked");
        let o = view_action(&st, "h", &s1, "split").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(sent(&o.before[0])["board"], json!(format!("{root}/a/a.kicad_pcb")), "{:?}", o.before);
        let v = viewer_json(&st, &template, &s1).unwrap();
        assert_eq!(v["panes"][1]["key"], json!(format!("0|{root}|{root}/a/a.kicad_pcb"))); assert_eq!(v["panes"][0]["key"], json!(format!("1|{root}|{root}/a/a.kicad_sch")));
        assert_eq!(v["boards"][0]["on"], true, "Split has the Boards menu too");
        let o = view_action(&st, "h", &s1, "").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let o = view_action(&st, "h", &s1, "3d").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(sent(&o.before[0])["path"], json!(format!("{root}/a/a.kicad_pcb")), "closed and opened again: still the board picked");
        // the project's own board picked again: no choice kept, the pages follow the project
        let o = board_action(&st, "h", &s1, "b/b.kicad_pcb").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(s1["drafts"][format!("@view.board:{th}")], json!(""));
        assert!(boards_look(&st, "h", &s1).unwrap()[0]["text"].as_str().unwrap().contains("boards.list"));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn opening_settings_shuts_the_viewer_and_keeps_the_board_picked() {
        let (st, th, d) = files_world("shut");
        let mut s1 = sess(&th, json!({})); let o = view_action(&st, "h", &s1, "board").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        crate::session::patch::merge(&mut s1, &json!({"drafts": {format!("@view.board:{th}"): "a/a.kicad_pcb"}}));
        let (p, c) = shut("h", &s1); crate::session::patch::merge(&mut s1, &p);
        assert_eq!(s1["drafts"][format!("@view:{th}")], json!("")); assert_eq!(s1["drafts"]["@view.at"], json!(""));
        assert!(c[0]["text"].as_str().unwrap().contains("\"kind\":\"\""), "the watch stops");
        assert_eq!(s1["drafts"][format!("@view.board:{th}")], json!("a/a.kicad_pcb"));
        assert!(shut("h", &s1).1.is_empty(), "nothing open: nothing sent");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn closing_settings_brings_back_the_viewer_it_shut() {
        let (st, th, d) = files_world("reopen");
        let mut s1 = sess(&th, json!({})); let o = view_action(&st, "h", &s1, "board").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let (p, _) = shut("h", &s1); crate::session::patch::merge(&mut s1, &p);
        assert_eq!(s1["drafts"][format!("@view:{th}")], json!("")); assert_eq!(s1["drafts"]["@view.was"], json!(format!("{th}\u{1f}board")));
        // closed: the board again, its watch asked for, the record gone
        let mut back = s1.clone(); let o = reopen(&st, "h", &back).unwrap(); crate::session::patch::merge(&mut back, &o.patch);
        assert_eq!(back["drafts"][format!("@view:{th}")], json!("board")); assert_eq!(back["drafts"]["@view.was"], json!(""));
        assert!(o.before.iter().any(|c| c["text"].as_str().map_or(false, |t| t.contains("kicad.watch"))), "the watch starts again: {:?}", o.before);
        assert!(reopen(&st, "h", &back).is_none(), "nothing recorded: nothing to do");
        // another thread on show by then, or a viewer opened meanwhile: nothing reopens, the record goes
        let mut other = s1.clone(); other["sel"] = json!("t-other");
        let o = reopen(&st, "h", &other).unwrap(); assert_eq!(o.patch["drafts"]["@view.was"], json!("")); assert!(o.patch["drafts"].get(format!("@view:{th}")).is_none() && o.before.is_empty());
        let mut opened = s1.clone(); opened["drafts"][format!("@view:{th}")] = json!("schematic");
        let o = reopen(&st, "h", &opened).unwrap(); assert!(o.patch["drafts"].get(format!("@view:{th}")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_probe_is_kept_per_board_and_shown_on_every_page_of_it() {
        let (mut st, th, d) = files_world("probe"); let root = d.to_string_lossy().into_owned();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let mut s1 = sess(&th, json!({})); let o = view_action(&st, "h", &s1, "board").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let c = probe_action(&st, "h", &s1, "fp;ref=C5;value=1u").unwrap();
        assert_eq!(sent(&c[0])["key"], json!(format!("probe:{root}|")), "{c:?}");
        st.settings.insert(format!("probe:{root}|"), "fp;ref=C5;value=1u".into());
        let closed = sess(&th, json!({}));
        assert!(probe_action(&st, "linked", &closed, "fp;ref=C5").is_none());
        let clear = probe_action(&st, "linked", &closed, "").unwrap();
        assert_eq!(clear.len(), 1);
        assert_eq!(clear[0]["hub"], "linked");
        assert_eq!(sent(&clear[0]), json!({"key": format!("probe:{root}|"), "value": ""}));
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["probe"], "fp;ref=C5;value=1u");
        assert!(probe_action(&st, "h", &s1, "fp;ref=C5;value=1u").unwrap().is_empty(), "the same probe again sends nothing");
        let o = view_action(&st, "h", &s1, "split").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["panes"][0]["probe"], "fp;ref=C5;value=1u", "Split's panes light it too");
        // another board picked: its own probe (none yet)
        crate::session::patch::merge(&mut s1, &json!({"drafts": {format!("@view.board:{th}"): "a/a.kicad_pcb"}}));
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["probe"], "");
        assert!(probe_action(&st, "h", &s1, "two\nlines").is_none());
        assert!(crate::state::fam::policy::lean_keeps(&format!("probe:{root}|a/a.kicad_pcb")), "the presenter's lean copy keeps the probe");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn splits_schematic_pane_opens_another_sheet() {
        let (st, th, d) = files_world("split-sheet"); let root = d.to_string_lossy().into_owned();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let mut s1 = sess(&th, json!({})); let o = view_action(&st, "h", &s1, "split").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let sub = format!("{root}/power.kicad_sch");
        let o = sheet_action(&st, "h", &s1, &sub).unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let p = sent(&o.before[0]); assert_eq!((p["kind"].as_str(), p["path"].as_str()), (Some("split"), Some(sub.as_str())), "{p}");
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["panes"][0]["key"], json!(format!("1|{root}|{sub}")));
        let o = sheet_action(&st, "h", &s1, "").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["panes"][0]["key"], json!(format!("1|{root}|")), "back to the root sheet");
        let alt = format!("{root}/Power.SchDoc"); // an Altium sheet is a sheet too
        let o = sheet_action(&st, "h", &s1, &alt).unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(viewer_json(&st, &template, &s1).unwrap()["panes"][0]["key"], json!(format!("1|{root}|{alt}")));
        assert!(sheet_action(&st, "h", &s1, &format!("{root}/notes.txt")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
    fn sess(th: &str, drafts: Value) -> Value { json!({"sel": th, "rid": 1, "drafts": drafts, "open": {}, "adding": false, "panel": false, "info": {}}) }
    #[test] fn the_files_page_lists_rows_trail_and_downloads_as_core_fm_does() {
        let (st, th, d) = files_world("rows"); let root = d.to_string_lossy().into_owned();
        let rows = file_rows(&root, &th, "").unwrap();
        let by = |n: &str| rows.iter().find(|r| r["label"] == n).unwrap().clone();
        assert_eq!(rows[0]["label"], "docs"); assert_eq!(rows[1]["label"], "mech"); // folders first
        assert_eq!((by("docs")["action"].as_str(), by("docs")["kind"].as_str(), by("docs")["icon"].as_str()), (Some("fm-cd"), Some("folder"), Some("folder")));
        assert_eq!((by("notes.md")["action"].as_str(), by("notes.md")["kind"].as_str(), by("notes.md")["detail"].as_str()), (Some("fm-open"), Some("text"), Some("3 B")));
        assert_eq!(by("a.kicad_pcb")["kind"], "board"); assert_eq!(by("a.kicad_pcb")["icon"], "circuit-board"); assert_eq!(by("m.step")["kind"], "3d"); assert_eq!(by("pic.png")["icon"], "image"); assert_eq!(by("doc.pdf")["icon"], "file-text");
        assert_eq!((by("plain.bin")["action"].as_str(), by("plain.bin")["icon"].as_str()), (Some(""), Some("file")), "a file the tab cannot show is listed only");
        assert!(rows.iter().all(|r| r["label"] != ".env"), "dotfiles are not listed");
        assert_eq!(by("notes.md")["down"], format!("/files/get?thread={th}&path=notes.md")); assert_eq!(by("docs")["down"], format!("/files/zip?thread={th}&path=docs")); assert_eq!(by("docs")["downName"], "docs.zip");
        let sub = file_rows(&root, &th, "docs").unwrap();
        assert_eq!(sub.iter().map(|r| r["label"].as_str().unwrap()).collect::<Vec<_>>(), ["deep", "a.txt", "server.key"]);
        assert_eq!(sub[2]["down"], "", "a download never serves what a zip leaves out"); assert_eq!(sub[1]["value"], "docs/a.txt");
        assert_eq!(files_trail("docs/deep"), vec![json!({"label":"Project","action":"fm-cd","value":""}), json!({"label":"docs","action":"fm-cd","value":"docs"}), json!({"label":"deep","action":"fm-cd","value":"docs/deep"})]);
        assert_eq!(zip_name("My: Board", ""), "My_ Board.zip"); assert_eq!(zip_name("", ".."), "project.zip"); assert_eq!(files_page(&st, &root, &th, "")["zipName"], "My_ Board.zip");
        assert_eq!(size_text(1023), "1023 B"); assert_eq!(size_text(1024), "1 KB"); assert_eq!(size_text(1536), "2 KB"); assert_eq!(size_text(5 << 20), "5.0 MB"); assert_eq!(size_text(3 << 30), "3.0 GB");
        assert!(file_rows(&root, &th, "../x").is_err() && file_rows("", &th, "").is_err() && file_rows(&root, &th, "nope").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn fm_actions_walk_folders_open_files_and_refuse_escapes() {
        let (st, th, d) = files_world("act"); let root = d.to_string_lossy().into_owned();
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let run = |sess: &Value, a: &str, v: &str| files_action(&st, "h", sess, a, v);
        let mut s1 = sess(&th, json!({})); let o = run(&s1, "fm-cd", "docs").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        assert_eq!(s1["drafts"][format!("@files.dir:{th}")], "docs"); assert_eq!(s1["drafts"][format!("@view:{th}")], "files");
        let v = viewer_json(&st, &template, &s1).unwrap();
        assert_eq!(v["open"], "files"); assert_eq!(v["files"]["trail"].as_array().unwrap().len(), 2); assert!(v["files"]["rows"].as_array().unwrap().iter().any(|r| r["label"] == "a.txt"));
        assert_eq!(v["choices"].as_array().unwrap().iter().find(|c| c["on"] == true).unwrap()["value"], "files");
        let o = run(&s1, "fm-up", "").unwrap(); crate::session::patch::merge(&mut s1, &o.patch); assert_eq!(s1["drafts"][format!("@files.dir:{th}")], "");
        assert!(run(&s1, "fm-cd", "..").is_none() && run(&s1, "fm-cd", "/etc").is_none() && run(&s1, "fm-open", "../x.png").is_none() && run(&s1, "fm-open", "nope.png").is_none());
        // a board opens in the Board viewer on its own file, and the hub is asked to watch that path
        let join = |n: &str| std::path::Path::new(&root).join(n).to_string_lossy().into_owned();
        let o = run(&s1, "fm-open", "a.kicad_pcb").unwrap(); let mut s2 = s1.clone(); crate::session::patch::merge(&mut s2, &o.patch);
        let p = sent(&o.before[0]); assert_eq!((p["kind"].as_str(), p["path"].as_str()), (Some("board"), Some(join("a.kicad_pcb").as_str())), "{p}");
        let v = viewer_json(&st, &template, &s2).unwrap(); assert_eq!(v["open"], "board"); assert_eq!(v["key"], format!("0|{root}|{}", join("a.kicad_pcb")));
        // a CAD/3D file opens in the Mech/SolidCraft viewer on that part, and watches it as "3d"
        let o = run(&s1, "fm-open", "m.step").unwrap(); let mut sm = s1.clone(); crate::session::patch::merge(&mut sm, &o.patch);
        let pm = sent(&o.before[0]); assert_eq!((pm["kind"].as_str(), pm["path"].as_str()), (Some("3d"), Some(join("m.step").as_str())), "{pm}");
        let vm = viewer_json(&st, &template, &sm).unwrap(); assert_eq!(vm["open"], "mech"); assert_eq!(vm["mech"]["rel"], "m.step"); assert_eq!(vm["key"], format!("2|{root}|{root}/m.step"), "the key spells the part with / on every platform (viewer.rs abs_of)");
        // an image, a PDF and a note open as a file page of the Files tab; the watch is stopped
        for (n, k) in [("pic.png", "image"), ("doc.pdf", "pdf"), ("notes.md", "text")] {
            let o = run(&s2, "fm-open", n).unwrap(); let mut s3 = s2.clone(); crate::session::patch::merge(&mut s3, &o.patch);
            assert!(o.before[0]["text"].as_str().unwrap().contains("\"kind\":\"\""), "{n}");
            let v = viewer_json(&st, &template, &s3).unwrap(); assert_eq!(v["open"], k); assert_eq!(v["file"]["name"], n); assert_eq!(v["file"]["kind"], k);
            assert_eq!(v["file"]["url"], format!("/img?path={}", pct(&join(n), true)));
            assert_eq!(v["choices"].as_array().unwrap().iter().find(|c| c["on"] == true).unwrap()["value"], "files", "{n}: Files stays lit");
            // back to the folder (fm), and from there another tab
            let o = run(&s3, "fm", "").unwrap(); let mut s4 = s3.clone(); crate::session::patch::merge(&mut s4, &o.patch); assert_eq!(viewer_json(&st, &template, &s4).unwrap()["open"], "files");
            let o = view_action(&st, "h", &s3, "board").unwrap(); let mut s5 = s3.clone(); crate::session::patch::merge(&mut s5, &o.patch); assert_eq!(viewer_json(&st, &template, &s5).unwrap()["key"], format!("0|{root}|"), "a tab press shows the project's own board again");
        }
        // a Markdown note carries its rendered nodes; a plain note does not
        std::fs::write(d.join("read.txt"), "plain").unwrap();
        let o = run(&s2, "fm-open", "notes.md").unwrap(); let mut s3 = s2.clone(); crate::session::patch::merge(&mut s3, &o.patch);
        let blocks = viewer_json(&st, &template, &s3).unwrap()["file"]["blocks"].clone(); assert!(blocks.as_array().map_or(false, |b| !b.is_empty()), "{blocks}"); assert!(blocks.to_string().contains("\"tag\":\"h"), "a heading node: {blocks}");
        let o = run(&s2, "fm-open", "read.txt").unwrap(); let mut s3 = s2.clone(); crate::session::patch::merge(&mut s3, &o.patch); assert!(viewer_json(&st, &template, &s3).unwrap()["file"].get("blocks").is_none());
        // a file the tab cannot show changes nothing
        let o = run(&s1, "fm-open", "plain.bin").unwrap(); assert!(o.before.is_empty() && o.patch == json!({}));
        // Mech and Browser keep working beside it
        assert!(view_action(&st, "h", &s1, "mech").is_some() && view_action(&st, "h", &s1, "browser").is_some());
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn mech_shelf_is_independent_of_the_selected_part_and_never_extends_access() {
        let d = crate::plat::tmp::dir("mech-shelf");
        std::fs::write(d.join(".backplane.json"), r#"{"mech":"machine.step","mechShow":["head.step","../secret.step"]}"#).unwrap();
        let ps = vec!["machine.step".into(), "head.step".into(), "bolt.step".into()];
        let m = mech_json(d.to_str().unwrap(), "t", &ps, "bolt.step");
        assert_eq!(m["rel"],"bolt.step");
        let p = m["parts"].as_array().unwrap();
        assert_eq!(p.len(), 3);
        assert!(p[0]["onShelf"] == true && p[1]["onShelf"] == true && p[2]["onShelf"] == false);
    }

    #[test] fn mech_lists_models_picks_the_assembly_and_watches_the_part_as_3d() {
        let d = crate::plat::tmp::dir("mech");
        std::fs::create_dir_all(d.join("mech/sub")).unwrap();
        for f in ["mech/bracket.step", "mech/main-assembly.stp", "mech/sub/lid.glb", "mech/case.sc", "mech/plate.stl", "mech/notes.txt", "mech/.hidden.step"] { std::fs::write(d.join(f), "x").unwrap(); }
        let root = d.to_string_lossy().into_owned(); let ps = mech_parts(&root);
        assert_eq!(ps, vec!["mech/bracket.step", "mech/main-assembly.stp", "mech/plate.stl", "mech/sub/lid.glb", "mech/case.sc"], "models, then the design that does not open");
        assert_eq!(mech_pick(&root, &ps, "").as_deref(), Some("mech/main-assembly.stp"), "with no design that links others, a file named as the assembly is the default");
        assert_eq!(mech_pick(&root, &ps, "mech/sub/lid.glb").as_deref(), Some("mech/sub/lid.glb"));
        assert_eq!(mech_pick(&root, &ps, "mech/gone.step").as_deref(), Some("mech/main-assembly.stp"), "a part no longer listed falls back");
        let (want, abs) = mech_want(&root, &ps, "mech/bracket.step");
        assert_eq!(want, format!("2|{root}|{root}/mech/bracket.step")); assert_eq!(abs, format!("{root}/mech/bracket.step"));
        assert_eq!(mech_want(&root, &[], ""), (String::new(), String::new()));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn mech_reads_assemblies_from_their_links_and_says_what_is_on_show() {
        use crate::solidcraft::catalog::tests::design;
        let d = crate::plat::tmp::dir("mech-cat"); let root = d.to_string_lossy().into_owned();
        design(&d.join("mech/plate.sc"), &[], 0); design(&d.join("mech/arm.sc"), &[("plate.sc", "")], 2);
        design(&d.join("mech/zz_robot.sc"), &[("arm.sc", ""), ("lost.sc", "")], 5);
        design(&d.join("build/v1/zz_robot.sc"), &[("../../mech/arm.sc", "")], 1);
        std::fs::write(d.join("mech/plate.step"), "ISO").unwrap(); std::fs::write(d.join("mech/bad.sc"), "{ nope").unwrap();
        let ps = mech_parts(&root);
        assert_eq!(ps, ["mech/zz_robot.sc", "mech/arm.sc", "mech/plate.sc", "mech/bad.sc", "mech/plate.step", "build/v1/zz_robot.sc"]);
        assert_eq!(mech_pick(&root, &ps, "").as_deref(), Some("mech/zz_robot.sc"), "the top-level assembly, found from its links, not its name");
        std::fs::write(d.join(".backplane.json"), r#"{"mech":"mech/arm.sc"}"#).unwrap();
        assert_eq!(mech_pick(&root, &ps, "").as_deref(), Some("mech/arm.sc"), "the project's own primary wins");
        assert_eq!(mech_pick(&root, &ps, "mech/plate.sc").as_deref(), Some("mech/plate.sc"), "a choice wins over both");
        let m = mech_json(&root, "t1", &ps, "mech/plate.sc");
        assert_eq!((m["rel"].as_str(), m["kind"].as_str(), m["icon"].as_str()), (Some("mech/plate.sc"), Some("Part"), Some("box")));
        let trail: Vec<&str> = m["trail"].as_array().unwrap().iter().map(|t| t["value"].as_str().unwrap()).collect();
        assert_eq!(trail, ["mech/zz_robot.sc", "mech/arm.sc", "mech/plate.sc"], "back up to the parent assembly");
        assert_eq!(m["usedBy"][0]["value"], "mech/arm.sc");
        let groups: Vec<&str> = m["groups"].as_array().unwrap().iter().map(|g| g["label"].as_str().unwrap()).collect();
        assert_eq!(groups, ["Assemblies", "Sub-assemblies", "Parts", "Cannot open", "Exports", "Build outputs"]);
        let on: Vec<&str> = m["parts"].as_array().unwrap().iter().filter(|p| p["on"] == true).map(|p| p["value"].as_str().unwrap()).collect(); assert_eq!(on, ["mech/plate.sc"]);
        assert_eq!(m["parts"][4]["folded"], true, "exports are out of the way");
        let top = mech_json(&root, "t1", &ps, "mech/zz_robot.sc");
        let links: Vec<(&str, &str)> = top["links"].as_array().unwrap().iter().map(|l| (l["value"].as_str().unwrap(), l["state"].as_str().unwrap())).collect();
        assert_eq!(links, [("mech/arm.sc", "ok"), ("mech/lost.sc", "missing")]);
        assert_eq!(top["kind"], "Assembly"); assert!(top["info"].as_str().unwrap().contains("1 missing"));
        let mut bad = mech_json(&root, "t1", &ps, "mech/bad.sc");
        mech_back(&mut bad, &root, &ps, "mech/plate.sc"); assert_eq!(bad["back"]["value"], "mech/plate.sc", "the way back to the file shown before");
        let mut good = mech_json(&root, "t1", &ps, "mech/arm.sc"); mech_back(&mut good, &root, &ps, "mech/plate.sc"); assert!(good.get("back").is_none(), "only a design that does not open offers it");
        assert!(bad["err"].as_str().unwrap().starts_with("Cannot open mech/bad.sc: document.json line 1"), "{}", bad["err"]);
        assert_eq!(bad["parts"].as_array().unwrap().len(), 6, "the picker stays whole beside a broken file");
        let one = crate::plat::tmp::dir("mech-one"); design(&one.join("mech/solo.sc"), &[], 0); let r1 = one.to_string_lossy().into_owned();
        let m1 = mech_json(&r1, "t1", &mech_parts(&r1), ""); assert_eq!((m1["single"].as_bool(), m1["rel"].as_str()), (Some(true), Some("mech/solo.sc")));
        let none = crate::plat::tmp::dir("mech-none"); let r0 = none.to_string_lossy().into_owned();
        let m0 = mech_json(&r0, "t1", &mech_parts(&r0), ""); assert_eq!(m0["say"], "No mechanical parts in this project yet"); assert_eq!(m0["rel"], "");
    }
    #[test] fn split_is_three_pages_and_a_key_of_its_own() {
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let p = page(&template, "schematic", "/p", &json!({}), "", &RailSources::default(), &mut ShownGerbers::default()); assert_eq!(p["key"], "1|/p|");
        assert_eq!(page(&template, "3d", "/p", &json!({}), "", &RailSources::default(), &mut ShownGerbers::default())["layers"], "0|/p|");
        assert_eq!(key("split", "/p"), "split|/p|"); assert_eq!(key("split", ""), "");
    }

    #[test] fn layer_focus_masks_pick_and_modes_follow_core_layers() {
        let f = Focus::read("12|1");
        assert_eq!(masks(false, 0, f), (0, 536870911 & !kept(false, f)), "dim: the rest drawn at a quarter, nothing hidden");
        let only = Focus::read("12|2"); let (off, dim) = masks(false, 0, only); assert_eq!(dim, 0); assert_eq!(off & bit(12), 0, "the active layer is never hidden"); assert!(off & bit(5) != 0);
        assert_eq!(masks(false, 4, Focus::read("")), (4, 0), "no focus: only the person's own");
        assert_eq!(pick(Focus::read(""), 5), Focus { active: 5, mode: 1 }); assert_eq!(pick(Focus { active: 5, mode: 1 }, 5), Focus { active: 5, mode: 0 }, "again puts all back");
        assert_eq!(set_mode(false, Focus::read(""), 2, 0), Focus { active: 12, mode: 2 }); assert_eq!(set_mode(true, Focus::read(""), 1, 0).active, 0);
        assert_eq!(Focus::read("7|2").show(), "7|2"); assert!(!Focus::read("7|0").on());
    }

    #[test] fn ctrl_h_cycles_the_others_as_they_are_dimmed_hidden_and_around_again() {
        let a = cycle(false, Focus::read(""), 0); assert_eq!(a, Focus { active: 12, mode: 1 }, "no active layer: front copper, dimmed");
        let b = cycle(false, a, 0); assert_eq!(b, Focus { active: 12, mode: 2 });
        let c = cycle(false, b, 0); assert_eq!(c, Focus { active: 12, mode: 0 }); assert!(!c.on(), "every layer as it was");
        assert_eq!(cycle(false, c, 0), a, "and around again");
        assert_eq!(cycle(true, Focus::read(""), 0), Focus { active: 0, mode: 1 }, "a schematic starts at its first layer");
        assert_eq!(cycle(false, pick(Focus::read(""), 5), 0), Focus { active: 5, mode: 2 }, "a picked layer stays the active one");
        let (off, _) = masks(false, bit(5), Focus { active: 5, mode: 2 }); assert_eq!(off & bit(5), 0, "the active layer shows though the person hid it");
    }

    #[test] fn the_focus_starts_on_the_first_layer_with_art() {
        let no_front = bit(5) | bit(13) | bit(16) | bit(22); let both = no_front | bit(12);
        assert_eq!(cycle(false, Focus::read(""), no_front).active, 5, "no F.Cu art: B.Cu, the next in the list's order");
        assert_eq!(cycle(false, Focus::read(""), both).active, 12, "F.Cu has art: it stays first");
        assert_eq!(cycle(false, Focus::read(""), bit(16) | bit(22)).active, 16, "no copper at all: the first layer that has art");
        assert_eq!(set_mode(false, Focus::read(""), 2, no_front), Focus { active: 5, mode: 2 }, "All/Dim/Only start there too");
        assert_eq!(cycle(false, Focus::read("12|0"), no_front).active, 5, "a focus left on a layer this plot lacks starts over");
        assert_eq!(cycle(false, Focus::read("16|1"), no_front), Focus { active: 16, mode: 2 }, "the active layer stays while it has art");
        assert_eq!(pick(Focus::read(""), 12).active, 12, "a pick is the person's, as in core/layers");
        assert_eq!(cycle(true, Focus::read(""), bit(6) | bit(14)).active, 6, "a schematic's first layer with art");
        assert_eq!(first_art(false, bit(26)), 12, "marks alone name no layer of the list");
    }
    #[test] fn an_action_carries_the_plots_layers_after_a_space() {
        assert_eq!(with_art("2 4128"), ("2", 4128)); assert_eq!(with_art(" 32"), ("", 32)); assert_eq!(with_art("schematic 32"), ("schematic", 32));
        assert_eq!(with_art("2"), ("2", 0)); assert_eq!(with_art(""), ("", 0)); assert_eq!(with_art("schematic"), ("schematic", 0));
    }
    #[test] fn a_phone_asks_the_hub_what_a_press_does() {
        let art = bit(5) | bit(13) | bit(22);
        let r = layer_reply("board", art, 0, "", "cycle", "").unwrap();
        assert_eq!((r["focus"].as_str(), r["layerMode"].as_u64(), r["layerHead"].as_str(), r["lift"].as_u64()), (Some("5|1"), Some(1), Some("Layer: B.Cu"), Some(5)));
        assert_eq!(r["layerReset"], true); assert!(r["dim"].as_u64().unwrap() & bit(16) as u64 != 0 && r["dim"].as_u64().unwrap() & bit(13) as u64 == 0, "pads stay with copper, as on the desktop");
        assert_eq!(r["layerBits"], kept(false, Focus::read("5|1")));
        let h = layer_reply("board", art, 0, "5|1", "mode", "2").unwrap(); assert!(h["off"].as_u64().unwrap() & bit(16) as u64 != 0); assert_eq!(h["dim"], 0);
        let t = layer_reply("board", art, 0, "", "toggle", "16").unwrap(); assert_eq!(t["own"], bit(16)); assert_eq!(t["off"], bit(16)); assert_eq!(t["layerHead"], "Layers");
        let p = layer_reply("board", art, 0, "", "pick", "5").unwrap(); assert_eq!(p["focus"], "5|1");
        let z = layer_reply("board", art, bit(16), "5|2", "reset", "").unwrap(); assert_eq!((z["own"].as_u64(), z["focus"].as_str(), z["layerReset"].as_bool(), z["off"].as_u64()), (Some(0), Some("255|0"), Some(false), Some(0)));
        assert_eq!(layer_reply("board", art, 0, "5|1", "", "").unwrap()["focus"], "5|1", "no action: as they are");
        assert_eq!(layer_reply("schematic", bit(6), 0, "", "cycle", "").unwrap()["layerModes"], false);
        assert!(layer_reply("3d", 0, 0, "", "cycle", "").is_none()); assert!(layer_reply("board", 0, 0, "", "nope", "").is_none()); assert!(layer_reply("board", 0, 0, "", "toggle", "x").is_none());
    }
    #[test] fn a_phones_comparison_is_the_desktops_path_with_its_layers() {
        assert_eq!(compare_path("/p/.git", "/p", "abc", "/p/b.kicad_pcb", 0).unwrap(), "diff\ngit\t/p/.git\tabc\t2\t/p/b.kicad_pcb\n/p/b.kicad_pcb");
        assert_eq!(compare_path("/p/.git", "/p", "abc", "/p/b.kicad_pcb", 4096).unwrap(), "diff\ngit\t/p/.git\tabc\t2\t/p/b.kicad_pcb\n/p/b.kicad_pcb\n4096");
        assert!(compare_path("/p/.git", "/p", "abc", "/x/b.kicad_pcb", 0).is_none(), "a file outside the top folder");
        assert_eq!(ref_rows("head\tHEAD\tabc\nnope\tX\tdef\nbranch\tmain\t\ncommit\tfirst\tdef"), [("head".to_string(), "HEAD".to_string(), "abc".to_string()), ("commit".to_string(), "first".to_string(), "def".to_string())]);
    }
    #[test] fn a_comparison_keeps_to_the_active_layer_on_a_board_only() {
        assert_eq!(compare_bits(false, Focus::read("")), 0); assert_eq!(compare_bits(false, Focus::read("12|0")), 0, "no layer stands out");
        let b = compare_bits(false, Focus::read("12|1")); assert_eq!(b, kept(false, Focus::read("12|1"))); assert!(b & bit(12) != 0 && b & bit(23) != 0 && b & bit(5) == 0);
        assert_eq!(compare_bits(true, Focus::read("3|1")), 0, "a schematic's comparison marks every layer");
    }

    #[test] fn the_layer_page_says_what_can_be_reset_and_keeps_the_marks_apart() {
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let p = |d: Value| page(&template, "board", "/p", &d, "", &RailSources::default(), &mut ShownGerbers::default());
        assert_eq!(p(json!({}))["layerReset"], false); assert_eq!(p(json!({"@view.off.board": "32"}))["layerReset"], true);
        assert_eq!(p(json!({"@view.focus.board": "12|1"}))["layerReset"], true); assert_eq!(p(json!({"@view.focus.board": "12|0"}))["layerReset"], false);
        let q = p(json!({"@view.focus.board": "27|1"})); let l = q["layerMarks"].as_array().unwrap();
        assert_eq!(l.iter().map(|r| r["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Removed", "Changed", "Added"]); assert_eq!(l[1]["active"], true);
        assert!(q["layerList"].as_array().unwrap().iter().all(|r| r["layer"].as_u64().unwrap() < 26), "a plain plot's list is Lyr.order's");
        assert_eq!(q["layerHead"], "Layer: Changed");
        assert!(page(&template, "3d", "/p", &json!({}), "", &RailSources::default(), &mut ShownGerbers::default())["layerList"].as_array().unwrap().is_empty(), "a 3D mesh has no layers");
    }

    fn thread_on(page_kind: &str) -> (State, Value, String) {
        let mut st = State::new(); for l in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(l); }
        let th = "t1700000003-8".to_string();
        let session = json!({"sel": th, "rid": 1, "drafts": {format!("@view:{th}"): page_kind}, "open": {}, "adding": false, "panel": false, "info": {}});
        (st, session, th)
    }
    #[test] fn ctrl_h_acts_on_the_page_or_the_split_pane_and_nowhere_else() {
        let (st, session, _) = thread_on("board");
        assert_eq!(layer_action(&st, &session, "view-layer-cycle", "").unwrap()["drafts"]["@view.focus.board"], "12|1");
        assert_eq!(layer_action(&st, &session, "view-layer-cycle", " 32").unwrap()["drafts"]["@view.focus.board"], "5|1", "the plot's layers ride after a space");
        assert_eq!(layer_action(&st, &session, "view-layer-mode", "2 32").unwrap()["drafts"]["@view.focus.board"], "5|2");
        let (st, session, _) = thread_on("schematic");
        assert_eq!(layer_action(&st, &session, "view-layer-cycle", "").unwrap()["drafts"]["@view.focus.schematic"], "0|1");
        let (st, session, _) = thread_on("split");
        assert_eq!(layer_action(&st, &session, "view-layer-cycle", "").unwrap()["drafts"]["@view.focus.board"], "12|1");
        assert_eq!(layer_action(&st, &session, "view-layer-cycle", "schematic").unwrap()["drafts"]["@view.focus.schematic"], "0|1");
        assert_eq!(layer_action(&st, &session, "view-layer-cycle", "schematic 64").unwrap()["drafts"]["@view.focus.schematic"], "6|1");
        assert!(layer_action(&st, &session, "view-layer", "5").is_none(), "Split has no Layers menu");
        let (st, session, _) = thread_on("3d"); assert!(layer_action(&st, &session, "view-layer-cycle", "").is_none());
    }
    #[test] fn reset_clears_what_the_person_hid_and_the_focus() {
        let (st, mut session, th) = thread_on("board");
        session["drafts"] = json!({format!("@view:{th}"): "board", "@view.off.board": "32", "@view.focus.board": "5|2"});
        let p = layer_action(&st, &session, "view-layers-reset", "").unwrap();
        assert_eq!(p["drafts"]["@view.off.board"], ""); assert_eq!(p["drafts"]["@view.focus.board"], "");
    }

    #[test] fn a_viewer_show_of_a_part_opens_mech_on_it() {
        let d = crate::plat::tmp::dir("mech2"); std::fs::create_dir_all(d.join("mech")).unwrap();
        for f in ["mech/a.step", "mech/b.step"] { std::fs::write(d.join(f), "x").unwrap(); }
        let root = d.to_string_lossy().into_owned();
        let mut st = State::new(); for l in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(l); }
        let th = "t1700000003-8"; let proj = st.threads.get(th).map(|t| t.project.clone()).unwrap();
        if let Some(p) = st.projects.get_mut(&proj) { p.root = root.clone(); }
        let session = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o = view_action(&st, "h", &session, &format!("mech\t{root}/mech/b.step")).unwrap();
        assert_eq!(o.patch["drafts"][format!("@mech.part:{th}")], "mech/b.step");
        let p = sent(&o.before[0]); assert_eq!((p["kind"].as_str(), p["path"].as_str()), (Some("3d"), Some(format!("{root}/mech/b.step").as_str())), "{p}");
        // another page, then Mech again from the rail (no part named): the part chosen last, not the first
        let session = json!({"sel": th, "rid": 2, "drafts": {format!("@view:{th}"): "mech", format!("@mech.part:{th}"): "mech/b.step"}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o = view_action(&st, "h", &session, "3d").unwrap();
        assert!(o.patch["drafts"].get(format!("@mech.part:{th}")).is_none(), "3D leaves Mech's choice");
        let session = json!({"sel": th, "rid": 3, "drafts": {format!("@view:{th}"): "3d", format!("@mech.part:{th}"): "mech/b.step"}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o = view_action(&st, "h", &session, "mech").unwrap();
        assert_eq!(o.patch["drafts"][format!("@mech.part:{th}")], "mech/b.step");
        assert_eq!(sent(&o.before[0])["path"], json!(format!("{root}/mech/b.step")));
    }

    #[test]
    fn linked_schematic_waits_for_peer_evidence_without_a_local_root() {
        let (mut st, th) = state();
        let peer = "peer~pending-document";
        let mut thread = st.threads[&th].clone();
        thread.project.clear();
        thread.worktree.clear();
        st.threads.insert(peer.into(), thread);
        for selected in ["", "boards/second.kicad_pcb"] {
            let session = sess(peer, json!({format!("@view:{peer}"):"schematic", format!("@view.board:{peer}"):selected}));
            let v = viewer_json(&st, &json!({}), &session).unwrap();
            assert_eq!(v["identity"]["page"], "schematic");
            assert!(v["identity"].get("missing").is_none());
            assert!(v["identity"].get("source").is_none());
        }
        assert_eq!(schematic_for_board("boards/second.kicad_pcb"), "boards/second.kicad_sch");
    }

    #[test]
    fn split_and_schematic_share_selected_document_facts() {
        let (st, th, root) = files_world("identity-selected");
        for name in ["docs/main.kicad_pcb", "docs/main.kicad_sch", "docs/deep/child.kicad_sch"] {
            std::fs::write(root.join(name), "").unwrap();
        }
        let board = root.join("docs/main.kicad_pcb");
        let mut session = sess(&th, json!({
            format!("@view:{th}"): "schematic",
            format!("@view.board:{th}"): board,
            format!("@view.sheet:{th}"): root.join("docs/main.kicad_sch"),
        }));
        let v = viewer_json(&st, &json!({}), &session).unwrap();
        assert_eq!(v["identity"]["source"]["rel"], "docs/main.kicad_sch");
        assert!(v["identity"].get("sheet").is_none());

        session["drafts"][format!("@view:{th}")] = json!("split");
        session["drafts"][format!("@view.sheet:{th}")] = json!(root.join("docs/deep/child.kicad_sch"));
        std::fs::remove_file(board).unwrap();
        let v = viewer_json(&st, &json!({}), &session).unwrap();
        assert_eq!(v["has"]["board"], false);
        assert!(v["identity"].get("missing").is_none());
        let panes = &v["identity"]["panes"];
        assert_eq!(panes[0]["sheet"], "docs/deep/child.kicad_sch");
        assert_eq!(panes[1]["missing"], true);
        assert_eq!(panes[2]["missing"], true);
    }

    #[test]
    fn explicit_gerber_set_keeps_its_time_and_drops_board_history() {
        use std::time::{Duration, UNIX_EPOCH};
        let (st, th, root) = files_world("identity-gerbers");
        for (dir, time) in [("older", 1_600_000_000), ("newer", 1_600_000_100)] {
            let set = root.join("mfg").join(dir);
            std::fs::create_dir_all(&set).unwrap();
            std::fs::File::create(set.join("copper.gbr")).unwrap()
                .set_modified(UNIX_EPOCH + Duration::from_secs(time)).unwrap();
        }
        let mut session = sess(&th, json!({
            format!("@view:{th}"): "board", format!("@view.gerbers:{th}"): "1",
        }));
        session["watchedHistory"] = json!({"kind":"board","historyRel":"a.kicad_pcb",
            "version":"1234abcd","comparison":{"from":"first","to":"last"}});
        for (file, set, time) in [("", "mfg/newer", 1_600_000_100), ("mfg/older", "mfg/older", 1_600_000_000)] {
            session["drafts"][format!("@view.file:{th}")] = json!(file);
            let v = viewer_json(&st, &json!({}), &session).unwrap();
            assert_eq!(v["identity"]["set"], json!({"rel":set,"madeAt":time}));
            assert!(v["identity"].get("version").is_none());
            assert!(v["identity"].get("scope").is_none());
        }
        std::fs::remove_dir_all(root.join("mfg")).unwrap();
        assert_eq!(viewer_json(&st, &json!({}), &session).unwrap()["identity"]["missing"], true);
    }

    #[cfg(unix)]
    #[test]
    fn comparison_watch_keeps_both_operands_under_the_registered_root_alias() {
        let (mut st, th, root) = files_world("identity-gerber-root-alias");
        let aliases = crate::plat::tmp::dir("identity-root-alias");
        let alias = aliases.join("project");
        std::os::unix::fs::symlink(&*root, &alias).unwrap();
        let project = st.threads[&th].project.clone();
        st.projects.get_mut(&project).unwrap().root = alias.to_string_lossy().into_owned();
        std::fs::create_dir(root.join("mfg")).unwrap();
        std::fs::write(root.join("mfg/copper.gbr"), "").unwrap();
        std::fs::write(root.join("a.kicad_pro"), "{}").unwrap();
        let session = sess(&th, json!({}));
        let action = view_action(&st, "h", &session, "gerbers\tboard").unwrap();
        let watch: Value = serde_json::from_str(action.before[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(watch["p"]["path"], format!("gerbercmp\n{0}/mfg\n{0}/a.kicad_pcb", alias.display()));
    }

    #[cfg(unix)]
    #[test]
    fn escaping_gerber_set_is_missing_for_default_and_explicit_selection() {
        let (st, th, root) = files_world("identity-gerber-link");
        let outside = crate::plat::tmp::dir("identity-external-set");
        std::fs::write(outside.join("copper.gbr"), "").unwrap();
        std::fs::create_dir(root.join("mfg")).unwrap();
        std::os::unix::fs::symlink(&*outside, root.join("mfg/out")).unwrap();
        for selected in ["", "mfg/out"] {
            let session = sess(&th, json!({format!("@view:{th}"):"board",
                format!("@view.gerbers:{th}"):"1", format!("@view.file:{th}"):selected}));
            let v = viewer_json(&st, &json!({}), &session).unwrap();
            assert_eq!(v["identity"]["missing"], true);
            assert!(v["identity"].get("set").is_none());
        }
    }

    #[test] fn the_gerbers_page_is_the_board_page_on_the_newest_set() {
        let d = crate::plat::tmp::dir("gerb-view"); std::fs::create_dir_all(d.join("mfg/b/gerber")).unwrap();
        std::fs::write(d.join("mfg/b/gerber/b-F_Cu.gbr"), "%FSLAX46Y46*%M02*").unwrap();
        let root = d.to_string_lossy().into_owned();
        let mut st = State::new(); for l in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(l); }
        let th = "t1700000003-8"; let proj = st.threads.get(th).map(|t| t.project.clone()).unwrap();
        if let Some(p) = st.projects.get_mut(&proj) { p.root = root.clone(); }
        let session = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o = view_action(&st, "h", &session, "gerbers").unwrap();
        use crate::plat::tmp::sl; let want = sl(format!("{root}/mfg/b/gerber"));
        assert_eq!((o.patch["drafts"][format!("@view:{th}")].as_str(), o.patch["drafts"][format!("@view.file:{th}")].as_str().map(sl), o.patch["drafts"][format!("@view.gerbers:{th}")].as_str()), (Some("board"), Some(want.clone()), Some("1")));
        let w = o.before[0]["text"].as_str().unwrap(); assert!(w.contains("\"kind\":\"board\"") && sl(w.replace("\\\\", "\\")).contains(&want), "{w}");
        let set = o.patch["drafts"][format!("@view.file:{th}")].as_str().unwrap().to_string(); // the set as the hub names it (Windows: with "\\")
        let mut s2 = session.clone(); crate::session::patch::merge(&mut s2, &o.patch);
        let v = viewer_json(&st, &json!({}), &s2).unwrap();
        assert_eq!((v["open"].as_str(), v["gerbers"].as_bool(), v["hasGerbers"].as_bool()), (Some("board"), Some(true), Some(true)));
        assert!(v["choices"].as_array().unwrap().iter().any(|c| c["value"] == "gerbers" && c["on"] == true), "the Gerbers tab is the one on");
        let names: Vec<&str> = v["layerList"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"F.Mask") && names.contains(&"B.Paste") && names.contains(&"Drills") && !names.contains(&"Vias"), "{names:?}");
        // compared with its board: the set and the board side by side in the watched path, marked so
        std::fs::write(d.join("b.kicad_pro"), "{}").unwrap(); std::fs::write(d.join("b.kicad_pcb"), "(kicad_pcb)").unwrap();
        let o2 = view_action(&st, "h", &s2, "gerbers\tboard").unwrap();
        let f = o2.patch["drafts"][format!("@view.file:{th}")].as_str().unwrap().to_string();
        assert_eq!(sl(&f), sl(format!("gerbercmp\n{set}\n{root}/b.kicad_pcb")));
        let mut s3 = s2.clone(); crate::session::patch::merge(&mut s3, &o2.patch);
        assert_eq!(viewer_json(&st, &json!({}), &s3).unwrap()["gerbersVsBoard"], true);
        assert_eq!(o2.patch["drafts"]["@view.focus.board"], "12|1", "on F.Cu's differences, the other layers dimmed");
        crate::files::kicad::gerber::set_counts(&set, vec![("F.Cu".into(), 3, 1)]);
        let v3 = viewer_json(&st, &json!({}), &s3).unwrap();
        assert!(v3["layerList"].as_array().unwrap().iter().any(|r| r["name"] == "F.Cu · 4"), "{}", v3["layerList"]);
        // and back to the set alone
        let o3 = view_action(&st, "h", &s3, "gerbers").unwrap();
        assert_eq!(o3.patch["drafts"][format!("@view.file:{th}")], set.as_str());
        // the Board page again: its own board, not marked
        let o = view_action(&st, "h", &s2, "board").unwrap();
        assert_eq!(o.patch["drafts"][format!("@view.gerbers:{th}")], "");
        // a project with no fab output: Gerbers opens its empty state instead of refusing with PRESENTER_UNAVAILABLE
        std::fs::remove_dir_all(d.join("mfg")).unwrap();
        forget_root_scan(&root);
        let o_empty = view_action(&st, "h", &session, "gerbers").expect("empty Gerbers page opens");
        assert!(o_empty.before.is_empty(), "nothing to watch when there is no Gerber set");
        let mut s_empty = session.clone(); crate::session::patch::merge(&mut s_empty, &o_empty.patch);
        let v_empty = viewer_json(&st, &json!({}), &s_empty).unwrap();
        assert_eq!((v_empty["open"].as_str(), v_empty["gerbers"].as_bool(), v_empty["hasGerbers"].as_bool(), v_empty["key"].as_str()), (Some("board"), Some(true), Some(false), Some("")));
        assert_eq!((v_empty["empty"].as_str(), v_empty["emptyNext"].as_str()), (Some("No Gerber files in this project yet"), Some("Ask an agent to export fabrication files into mfg/.")));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Issue 1102: a GLB or STEP shown from outside mech/ (build/f1_model/picobiscuit.glb) is the part on show, not mech/'s first.
    #[test] fn a_model_shown_from_outside_mech_is_the_one_drawn() {
        let d = crate::plat::tmp::named("mech-out", "my project");
        std::fs::create_dir_all(d.join("mech")).unwrap(); std::fs::create_dir_all(d.join("build/f1 model")).unwrap();
        for f in ["mech/littelfuse.step", "build/f1 model/pico biscuit.glb"] { std::fs::write(d.join(f), "x").unwrap(); }
        let root = d.to_string_lossy().into_owned();
        let mut st = State::new(); for l in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(l); }
        let th = "t1700000003-8"; let proj = st.threads.get(th).map(|t| t.project.clone()).unwrap();
        if let Some(p) = st.projects.get_mut(&proj) { p.root = root.clone(); }
        let glb = d.join("build/f1 model/pico biscuit.glb").to_string_lossy().into_owned();
        let session = json!({"sel": th, "rid": 1, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
        let o = view_action(&st, "h", &session, &format!("mech\t{glb}")).unwrap();
        assert_eq!(o.patch["drafts"][format!("@mech.part:{th}")], "build/f1 model/pico biscuit.glb");
        let w: Value = serde_json::from_str(o.before[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(w["p"]["path"].as_str().map(|p| p.replace('\\', "/")), Some(glb.replace('\\', "/")), "the GLB asked for is watched, not mech/littelfuse.step");
        let mut s2 = session.clone(); crate::session::patch::merge(&mut s2, &o.patch);
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let v = viewer_json(&st, &template, &s2).unwrap();
        assert_eq!(v["mech"]["rel"], "build/f1 model/pico biscuit.glb");
        let on: Vec<&str> = v["mech"]["parts"].as_array().unwrap().iter().filter(|p| p["on"] == true).map(|p| p["value"].as_str().unwrap()).collect();
        assert_eq!(on, ["build/f1 model/pico biscuit.glb"], "the build output shown is the one marked, and only it");
        // a chip pressed (mech-part) and a refresh keep it too; one outside the project is kept by its absolute path
        let o = mech_action(&st, "h", &s2, &glb, true).unwrap(); assert!(o.before.is_empty(), "refresh: still that GLB");
        let far = crate::plat::tmp::file("mech-far", "far.step"); std::fs::write(&far, "x").unwrap(); let fs = far.to_string_lossy().into_owned();
        assert_eq!(parts_of(&root, th, &fs)[0], fs);
        assert_eq!(parts_of(&root, th, "mech/gone.step"), ["mech/littelfuse.step", "build/f1 model/pico biscuit.glb"], "a file that is not there is not listed (build outputs are)");
    }
    #[test] fn paths_are_kept_from_the_root_whatever_the_separator() {
        assert_eq!(rel_in("/p/x", "/p/x/mech/a.step"), "mech/a.step"); assert_eq!(rel_in("/p/x/", "/p/x/build/b.glb"), "build/b.glb");
        assert_eq!(rel_in("/p/x", "/p/xy/a.step"), "/p/xy/a.step", "a sibling folder is not the root"); assert_eq!(rel_in("/p/x", "mech/a.step"), "mech/a.step");
        assert_eq!(rel_in(r"C:\Users\a b\proj", r"C:\Users\a b\proj\build\m.glb"), "build/m.glb"); assert_eq!(rel_in("C:/p", r"C:\p\mech\a.step"), "mech/a.step");
        assert_eq!(rel_in(r"C:\p", r"D:\q\a.step"), r"D:\q\a.step");
    }
    #[test] fn viewer_show_refuses_what_it_cannot_show() {
        let d = crate::plat::tmp::dir("vs-ref"); std::fs::create_dir_all(d.join("mech")).unwrap(); std::fs::write(d.join("mech/a.STEP"), "x").unwrap();
        let (root, abs) = (d.to_string_lossy().into_owned(), d.join("mech/a.STEP").to_string_lossy().into_owned()); let roots = [root.clone()];
        for (k, p) in [("mech", abs.as_str()), ("mech", "mech/a.STEP"), ("3d", abs.as_str()), ("", abs.as_str()), ("mech", ""), ("board", ""), ("schematic", "x.kicad_sch"), ("", "b.kicad_pcb"), ("files", ""), ("3d", "")] {
            assert_eq!(show_refusal(k, p, &roots), None, "{k} {p}");
        }
        for (k, p) in [("mech", "mech/gone.step"), ("mech", "board.kicad_pcb"), ("", "notes.md"), ("teapot", ""), ("3d", "mech/gone.glb")] {
            assert!(show_refusal(k, p, &roots).is_some(), "{k} {p}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_sheet_is_part_of_the_schematics_source_and_is_watched_by_its_file() {
        let template: Value = serde_json::from_str::<Value>(include_str!("thread_static.json")).unwrap()["viewer"].clone();
        let drafts = json!({"@view.sheet:t1": "/p/amp.kicad_sch"});
        assert_eq!(page(&template, "schematic", "/p", &drafts, "t1", &RailSources::default(), &mut ShownGerbers::default())["key"], "1|/p|/p/amp.kicad_sch");
        assert_eq!(page(&template, "schematic", "/p", &drafts, "t2", &RailSources::default(), &mut ShownGerbers::default())["key"], "1|/p|", "another thread's sheet is not this one's");
        assert_eq!(page(&template, "board", "/p", &drafts, "t1", &RailSources::default(), &mut ShownGerbers::default())["key"], "0|/p|");
    }

    /// A burst of pictures of one root shares one stamp of the disk (ROOT_STAMP_MIN), a change on disk is still seen and scanned behind
    /// the caller, and an entry under refresh is served as it is. The decision is tested on an entry of the test's own: the cache is the
    /// process's, and a parallel test may empty it (clear_rail_sources_cache) or push this root out (ROOT_SCAN_CAP).
    #[test] fn root_scan_stamps_the_disk_once_per_interval_and_still_sees_a_change_bench() {
        let d = crate::plat::tmp::dir("root-stamp"); let root = d.to_string_lossy().into_owned();
        std::fs::write(d.join("p.kicad_pro"), "{}").unwrap();
        let stats = || ROOT_STAMP_STATS.with(|c| c.get());
        let long = std::time::Duration::from_secs(3600); let zero = std::time::Duration::ZERO;
        let mut e = scan_root_uncached(&root);
        let s0 = stats(); assert!(s0 >= 10, "a scan stamps the root's folders: {s0}");
        for _ in 0..100 { assert!(root_scan_due(&mut e, long).is_none()); }
        assert_eq!(stats(), s0, "inside the interval a hit touches no file");
        let Some(Some((stamp, extra, entry_gen))) = root_scan_due(&mut e, zero) else { panic!("a due entry is compared with the disk") };
        assert!(entry_gen == e.gen && stamp == root_stamp(&root, &extra), "nothing changed: no refresh");
        assert!(!e.refreshing && root_scan_due(&mut e, long).is_none(), "and the comparison is not asked again inside the interval");
        std::fs::create_dir(d.join("mech")).unwrap();
        assert!(stamp != root_stamp(&root, &extra), "a new folder changes the stamp");
        e.refreshing = true; assert!(root_scan_due(&mut e, zero).is_none(), "an entry under refresh is served as it is");
        e.refreshing = false; e.at = std::time::Instant::now().checked_sub(ROOT_SCAN_TTL).unwrap();
        assert!(matches!(root_scan_due(&mut e, long), Some(None)) && e.refreshing, "an old entry is refreshed whatever the interval, and marked");
        // through the cache: a board appears and a later picture has it, without the caller scanning
        let _ = cached_root_scan_every(&root, zero);
        std::fs::write(d.join("p.kicad_pcb"), "(kicad_pcb)").unwrap();
        if !crate::files::kicad::project::read(&root).pcb.is_empty() {
            let t0 = std::time::Instant::now();
            while cached_root_scan_every(&root, zero).files.pcb.is_empty() { assert!(t0.elapsed() < std::time::Duration::from_secs(30), "the refreshed scan has the board"); std::thread::sleep(std::time::Duration::from_millis(5)); }
        }
        // before/after: every hit stamps (the old behaviour, less its lock) against one stamp per interval
        let n = 20_000u32;
        let t = std::time::Instant::now(); for _ in 0..n { std::hint::black_box(cached_root_scan_every(&root, zero)); } let old_us = t.elapsed().as_secs_f64() * 1e6 / f64::from(n);
        let t = std::time::Instant::now(); for _ in 0..n { std::hint::black_box(cached_root_scan_every(&root, long)); } let new_us = t.elapsed().as_secs_f64() * 1e6 / f64::from(n);
        eprintln!("ROOT_SCAN_STAMP_BENCH (warm hit, {} stats per stamp): every-call={old_us:.2}us -> throttled={new_us:.2}us ({:.1}x)", e.stamp.mtimes.len() + e.extra_dirs.len(), old_us / new_us.max(0.001));
        forget_root_scan(&root);
    }

    #[test] fn stale_root_refresh_never_overwrites_forgotten_or_newer_scan() {
        let d = crate::plat::tmp::dir("root-stale-refresh"); let root = d.to_string_lossy().into_owned();
        std::fs::create_dir_all(d.join("mfg/rev1")).unwrap();
        std::fs::write(d.join("mfg/rev1/b-F_Cu.gbr"), "%FSLAX46Y46*%M02*").unwrap();
        let mut cache = std::collections::HashMap::new();
        let mut initial = scan_root_uncached(&root);
        let gen1 = initial.gen;
        initial.refreshing = true;
        cache.insert(root.clone(), initial);
        // A background scan captured stale pre-delete disk state
        let stale_fresh = scan_root_uncached(&root);
        assert!(stale_fresh.scan.newest.is_some());
        // Meanwhile mfg/ is deleted, the cache entry is forgotten, and a new sync scan lands
        std::fs::remove_dir_all(d.join("mfg")).unwrap();
        cache.remove(&root);
        assert!(!install_root_refresh(&mut cache, root.clone(), gen1, scan_root_uncached(&root)), "forgotten entry must not be repopulated by an older background refresh");
        let newer = scan_root_uncached(&root);
        assert!(newer.scan.newest.is_none());
        let gen2 = newer.gen;
        cache.insert(root.clone(), newer);
        assert!(!install_root_refresh(&mut cache, root.clone(), gen1, stale_fresh), "stale refresh for an older generation must never overwrite a newer scan");
        assert_eq!(cache.get(&root).unwrap().gen, gen2);
        assert!(cache.get(&root).unwrap().scan.newest.is_none());
        // Matching generation with refreshing=true still installs cleanly
        cache.get_mut(&root).unwrap().refreshing = true;
        let newest_scan = scan_root_uncached(&root);
        let gen3 = newest_scan.gen;
        assert!(install_root_refresh(&mut cache, root.clone(), gen2, newest_scan));
        assert_eq!(cache.get(&root).unwrap().gen, gen3);
    }

    #[test] fn vanished_default_gerber_set_honors_explicit_refresh_over_stale_root_scan() {
        let d = crate::plat::tmp::dir("gerber-stale-default"); let root = d.to_string_lossy().into_owned();
        std::fs::write(d.join("unit.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::create_dir_all(d.join("mfg/rev1")).unwrap();
        std::fs::write(d.join("mfg/rev1/unit-F_Cu.gbr"), "%FSLAX46Y46*%M02*").unwrap();
        let mut st = State::new();
        st.apply_line(&json!({"$":"ProjectCreated","id":"p","title":"Board","root":root,"at":1}).to_string());
        st.apply_line(&json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string());
        let mut sess = json!({"sel":"t","rid":1,"drafts":{"@view:t":"board","@view.at":format!("0|{root}|")},"panel":false,"info":{}});
        let LayoutOut::Ok(vo) = layout_action(&st, "h", &sess, Some(10), "en", "layout-add", r#"{"side":"right","kind":"gerbers"}"#).unwrap() else { panic!() };
        crate::session::patch::merge(&mut sess, &vo.patch);
        // Pin `refreshing = true` so the stale root_scan entry (still naming mfg/rev1 as default) is served as-is
        struct ForgetRoot(String);
        impl Drop for ForgetRoot { fn drop(&mut self) { forget_root_scan(&self.0); } }
        let _forget = ForgetRoot(root.clone());
        {
            let mut g = root_scan_cache().lock().unwrap_or_else(|e| e.into_inner());
            let e = g.get_mut(&root).expect("layout_action must populate root_scan_cache for this root");
            e.refreshing = true;
        }
        std::fs::remove_dir_all(d.join("mfg")).unwrap();
        refresh_gerber_sets_for_root(&root);
        let v = viewer_json(&st, &json!({}), &sess).unwrap();
        assert_eq!(v["tiles"]["t2"]["key"], "", "explicitly refreshed vanished default Gerber set must not stay alive behind a stale root scan");
        assert_eq!(v["tiles"]["t2"]["empty"], "No Gerber files in this project yet");
        assert_eq!(v["tiles"]["t2"]["identity"]["missing"], true);
    }

    #[test] fn split_pane_empty_reports_only_missing_sources_and_ignores_far_machines() {
        let d = crate::plat::tmp::dir("split-empty"); let root = d.to_string_lossy().into_owned();
        // empty project: all three panes missing
        assert_eq!(split_pane_empty("schematic", &root, "", "", false), Some(("No schematic in this project yet", "Ask an agent to draw one.")));
        assert_eq!(split_pane_empty("board", &root, "", "", false), Some(("No board in this project yet", "Ask an agent to lay one out.")));
        assert_eq!(split_pane_empty("3d", &root, "", "", false), Some(("No board in this project yet", "Ask an agent to lay one out.")));
        // far machine: never reports local missing
        assert_eq!(split_pane_empty("board", &root, "", "", true), None);
        // schematic only: board & 3d missing, schematic present
        std::fs::write(d.join("p.kicad_pro"), "{}").unwrap();
        let sch = d.join("p.kicad_sch"); std::fs::write(&sch, "(kicad_sch)").unwrap();
        forget_root_scan(&root);
        assert_eq!(split_pane_empty("schematic", &root, "", &sch.to_string_lossy(), false), None);
        if !crate::files::kicad::project::read(&root).sch.is_empty() {
            assert_eq!(split_pane_empty("schematic", &root, "", "", false), None);
            assert!(split_pane_empty("board", &root, "", "", false).is_some());
            assert!(split_pane_empty("3d", &root, "", "", false).is_some());
            // board added: all three present
            std::fs::write(d.join("p.kicad_pcb"), "(kicad_pcb)").unwrap();
            forget_root_scan(&root);
            for k in ["schematic", "board", "3d"] { assert_eq!(split_pane_empty(k, &root, "", "", false), None, "{k}"); }
        } else {
            std::fs::write(d.join("p.kicad_pcb"), "(kicad_pcb)").unwrap();
            forget_root_scan(&root);
            assert_eq!(split_pane_empty("board", &root, "p.kicad_pcb", "", false), None);
            assert_eq!(split_pane_empty("3d", &root, "p.kicad_pcb", "", false), None);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test] fn retry_re_sends_complete_watch_for_split_and_far_threads() {
        assert!(retry_allowed(0, 10_000));
        assert!(!retry_allowed(10_000, 10_000));
        assert!(!retry_allowed(10_000, 10_999));
        assert!(retry_allowed(10_000, 11_000));
        let (st, th, d) = files_world("retry"); let root = d.to_string_lossy().into_owned();
        let mut s1 = sess(&th, json!({}));
        let o = view_action(&st, "h", &s1, "split").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let sub = format!("{root}/power.kicad_sch");
        let o = sheet_action(&st, "h", &s1, &sub).unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        // First retry at t=10_000 ms emits forced Split watch preserving sheet and records @view.retry.at
        let r = view_action_at(&st, "h", &s1, "retry", 10_000).unwrap();
        assert_eq!(r.before.len(), 1, "retry re-sends forced kicad.watch");
        let p = sent(&r.before[0]);
        assert_eq!((p["kind"].as_str(), p["path"].as_str(), p["force"].as_bool()), (Some("split"), Some(sub.as_str()), Some(true)), "Split retry preserves kind, sheet and force: {p}");
        crate::session::patch::merge(&mut s1, &r.patch);
        // Spammed retry within 1 s is ignored; after 1 s it is accepted again
        assert!(view_action_at(&st, "h", &s1, "retry", 10_500).unwrap().before.is_empty(), "spammed retry within 1 s is ignored");
        let r2 = view_action_at(&st, "h", &s1, "retry", 11_000).unwrap();
        assert_eq!(r2.before.len(), 1, "retry accepted again after 1 s");
        // Standalone schematic with a picked board AND active subsheet: retry keeps the active subsheet (not the picked board's root schematic)
        let mut s_sch = sess(&th, json!({format!("@view.board:{th}"): "sub/b.kicad_pcb"}));
        let o = view_action(&st, "h", &s_sch, "schematic").unwrap(); crate::session::patch::merge(&mut s_sch, &o.patch);
        let o = sheet_action(&st, "h", &s_sch, &sub).unwrap(); crate::session::patch::merge(&mut s_sch, &o.patch);
        let rs = view_action_at(&st, "h", &s_sch, "retry", 10_000).unwrap();
        assert_eq!(rs.before.len(), 1);
        assert_eq!((sent(&rs.before[0])["path"].as_str(), sent(&rs.before[0])["force"].as_bool()), (Some(sub.as_str()), Some(true)), "standalone schematic retry keeps active subsheet even with picked board");
        // far thread retry preserves `on` and `force: true`
        let mut far_st = State::new();
        for l in [r#"{"$":"ProjectCreated","id":"L~p1","title":"Board","root":"/desk/board","at":1}"#, r#"{"$":"ThreadCreated","id":"L~t1","project":"L~p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}"#] { far_st.apply_line(l); }
        let mut fs = sess("L~t1", json!({}));
        let o = view_action(&far_st, "h", &fs, "board").unwrap(); crate::session::patch::merge(&mut fs, &o.patch);
        let fr = view_action_at(&far_st, "h", &fs, "retry", 10_000).unwrap();
        assert_eq!(fr.before.len(), 1);
        assert_eq!((sent(&fr.before[0])["on"].as_str(), sent(&fr.before[0])["force"].as_bool()), (Some("L"), Some(true)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test] fn gerbers_empty_recovers_when_files_appear_and_vs_board_says_when_no_board() {
        let d = crate::plat::tmp::dir("gerb-coh"); let root = d.to_string_lossy().into_owned();
        let mut st = State::new(); for l in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/slim/fixtures/thread-log.jsonl")).lines() { st.apply_line(l); }
        let th = "t1700000003-8"; let proj = st.threads.get(th).map(|t| t.project.clone()).unwrap();
        if let Some(p) = st.projects.get_mut(&proj) { p.root = root.clone(); }
        let mut s1 = sess(th, json!({}));
        // 1. Open Gerbers when no fab output exists
        let o = view_action(&st, "h", &s1, "gerbers").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let v1 = viewer_json(&st, &json!({}), &s1).unwrap();
        assert_eq!((v1["gerbers"].as_bool(), v1["key"].as_str(), v1["empty"].as_str()), (Some(true), Some(""), Some("No Gerber files in this project yet")));
        assert_eq!(s(&s1["drafts"], "@view.at"), "");
        // 2. Fab files appear on disk while the empty Gerbers page is open: presenter sync starts the watch and records @view.at
        std::fs::create_dir_all(d.join("mfg/b/gerber")).unwrap();
        std::fs::write(d.join("mfg/b/gerber/b-F_Cu.gbr"), "%FSLAX46Y46*%M02*").unwrap();
        let mut cmds = vec![];
        sync_gerbers(&st, "h", &mut s1, &mut cmds);
        assert_eq!(cmds.len(), 1, "presenter starts Gerber watch once files appear");
        let wp = sent(&cmds[0]);
        assert_eq!(wp["kind"].as_str(), Some("board"));
        assert!(wp["path"].as_str().unwrap_or("").contains("gerber"), "watch targets Gerber set: {wp}");
        assert!(s1["drafts"]["@view.at"].as_str().unwrap_or("").contains("gerber"), "@view.at recorded");
        let mut cmds2 = vec![];
        sync_gerbers(&st, "h", &mut s1, &mut cmds2);
        assert!(cmds2.is_empty(), "sync_gerbers is idempotent");
        let v2 = viewer_json(&st, &json!({}), &s1).unwrap();
        let k2 = v2["key"].as_str().unwrap();
        assert!(k2.contains("mfg") && k2.contains("gerber"), "expected Gerber set key, got {k2:?}");
        assert!(v2.get("empty").is_none());
        // 3. Closing the recovered Gerbers page stops the watch (no subscription left)
        let close = view_action(&st, "h", &s1, "").unwrap();
        assert_eq!(close.before.len(), 1, "closing stops the presenter-started Gerber watch");
        assert_eq!(sent(&close.before[0])["kind"].as_str(), Some(""));
        assert_eq!(close.patch["drafts"]["@view.at"], "");
        // 4. "vs board" with a Gerber set and no board says so instead of silently showing the plain set
        let o_vs = view_action(&st, "h", &s1, "gerbers\tboard").unwrap();
        let mut s_vs = s1.clone(); crate::session::patch::merge(&mut s_vs, &o_vs.patch);
        let v_vs = viewer_json(&st, &json!({}), &s_vs).unwrap();
        assert_eq!((v_vs["gerbers"].as_bool(), v_vs["gerbersVsBoard"].as_bool(), v_vs["key"].as_str()), (Some(true), Some(true), Some("")));
        assert_eq!(v_vs["empty"].as_str(), Some("No board to compare these Gerbers against."));
        // 5. Nested project with Gerbers and a parent project's board outside its root still refuses "vs board"
        let nested = d.join("nested");
        std::fs::create_dir_all(nested.join("mfg")).unwrap();
        std::fs::write(nested.join("mfg/n-F_Cu.gbr"), "%FSLAX46Y46*%M02*").unwrap();
        std::fs::write(d.join("parent.kicad_pro"), "{}").unwrap();
        std::fs::write(d.join("parent.kicad_pcb"), "(kicad_pcb)").unwrap();
        if let Some(p) = st.projects.get_mut(&proj) { p.root = nested.to_string_lossy().into_owned(); }
        let mut sn = sess(th, json!({}));
        let o_ng = view_action(&st, "h", &sn, "gerbers").unwrap(); crate::session::patch::merge(&mut sn, &o_ng.patch);
        let o_nvs = view_action(&st, "h", &sn, "gerbers\tboard").unwrap();
        crate::session::patch::merge(&mut sn, &o_nvs.patch);
        let v_nvs = viewer_json(&st, &json!({}), &sn).unwrap();
        assert_eq!((v_nvs["gerbers"].as_bool(), v_nvs["gerbersVsBoard"].as_bool(), v_nvs["key"].as_str()), (Some(true), Some(true), Some("")));
        assert_eq!(v_nvs["empty"].as_str(), Some("No board to compare these Gerbers against."));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn gerbers_layer_reply_exposes_gerber_layers_and_modes() {
        let present = (1 << 14) | (1 << 12) | (1 << 24);
        let r = layer_reply("gerbers", present, 0, "", "", "").expect("gerbers layer reply");
        assert_eq!(r["layerModes"], json!(true));
        let names: Vec<&str> = r["layerList"].as_array().unwrap().iter().filter_map(|row| row["name"].as_str()).collect();
        assert!(names.contains(&"F.Mask") && names.contains(&"Drills") && names.contains(&"F.Fab"), "{names:?}");
        // `present` controls which layer cycle/mode activates (same as board: absent bits are skipped).
        let only_mask = 1 << 14;
        let cycled = layer_reply("gerbers", only_mask, 0, "", "cycle", "").unwrap();
        assert_eq!(cycled["lift"], json!(14), "cycle picks only a present layer bit");
        assert_eq!(cycled["layerHead"], json!("Layer: F.Mask"));
        let picked = layer_reply("gerbers", present, 0, "", "pick", "14").unwrap();
        assert_eq!(picked["layerHead"], json!("Layer: F.Mask"));
        assert_eq!(picked["lift"], json!(14));
        let toggled = layer_reply("gerbers", present, 0, "", "toggle", "14").unwrap();
        assert_eq!(toggled["off"], json!(1 << 14));
        // Existing phones sending kind="board" continue to work unchanged.
        assert!(layer_reply("board", present, 0, "", "", "").is_some());
    }

    #[test]
    fn multiboard_schematic_and_split_watches_carry_selected_board_tree() {
        let d = crate::plat::tmp::dir("mb-sheets-1882");
        let root = d.to_string_lossy().into_owned();
        std::fs::create_dir_all(d.join("main_b")).unwrap();
        std::fs::create_dir_all(d.join("front")).unwrap();
        std::fs::write(d.join(".backplane.json"), r#"{"project":"main_b/main_b.kicad_pro"}"#).unwrap();
        std::fs::write(d.join("main_b/main_b.kicad_pro"), "{}").unwrap();
        std::fs::write(d.join("main_b/main_b.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(d.join("main_b/main_b.kicad_sch"), "(kicad_sch)").unwrap();
        std::fs::write(d.join("front/front.kicad_pro"), "{}").unwrap();
        std::fs::write(d.join("front/front.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(d.join("front/front.kicad_sch"), "(kicad_sch (sheet (property \"Sheetname\" \"Power\") (property \"Sheetfile\" \"power.kicad_sch\")))").unwrap();
        std::fs::write(d.join("front/power.kicad_sch"), "(kicad_sch)").unwrap();

        let mut st = State::new();
        st.apply_line(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":root,"at":1}).to_string());
        st.apply_line(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string());

        let front_sch = format!("{root}/front/front.kicad_sch");
        let front_power = format!("{root}/front/power.kicad_sch");
        let mut s1 = json!({
            "sel": "t1", "rid": 1, "drafts": {}, "panel": false,
            "info": {"fab.board:t1": "main_b/main_b.kicad_pcb", "fab.boards:t1": "main_b/main_b.kicad_pcb\nfront/front.kicad_pcb"}
        });

        // 1. Open schematic on default board -> tree is ""
        let o = view_action(&st, "h", &s1, "schematic").unwrap();
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(""));
        crate::session::patch::merge(&mut s1, &o.patch);

        // 2. Switch to non-default board while on schematic -> tree is front.kicad_sch
        let o = board_action(&st, "h", &s1, "front/front.kicad_pcb").unwrap();
        assert_eq!(sent(&o.before[0])["path"].as_str(), Some(front_sch.as_str()));
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(front_sch.as_str()));
        crate::session::patch::merge(&mut s1, &o.patch);

        // 3. Click a sub-sheet of the non-default board -> tree stays front.kicad_sch
        let o = sheet_action(&st, "h", &s1, &front_power).unwrap();
        assert_eq!(sent(&o.before[0])["path"].as_str(), Some(front_power.as_str()));
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(front_sch.as_str()));
        crate::session::patch::merge(&mut s1, &o.patch);

        // 4. Retry keeps both the sub-sheet and front.kicad_sch tree
        let o = view_action_at(&st, "h", &s1, "retry", 10_000).unwrap();
        assert_eq!(sent(&o.before[0])["path"].as_str(), Some(front_power.as_str()));
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(front_sch.as_str()));

        // 5. Switch to Split while front is selected -> tree is front.kicad_sch
        let o = view_action(&st, "h", &s1, "split").unwrap();
        assert_eq!(sent(&o.before[0])["kind"].as_str(), Some("split"));
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(front_sch.as_str()));
        crate::session::patch::merge(&mut s1, &o.patch);

        // 6. Click sub-sheet in Split -> tree stays front.kicad_sch
        let o = sheet_action(&st, "h", &s1, &front_power).unwrap();
        assert_eq!(sent(&o.before[0])["path"].as_str(), Some(front_power.as_str()));
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(front_sch.as_str()));
        crate::session::patch::merge(&mut s1, &o.patch);

        // 7. Switch back to default board on Split -> tree is ""
        let o = board_action(&st, "h", &s1, "main_b/main_b.kicad_pcb").unwrap();
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(""));
        crate::session::patch::merge(&mut s1, &o.patch);

        // 8. Close and reopen Schematic after picking front on Board -> tree is front.kicad_sch
        let o = view_action(&st, "h", &s1, "board").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let o = board_action(&st, "h", &s1, "front/front.kicad_pcb").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let o = view_action(&st, "h", &s1, "schematic").unwrap();
        assert_eq!(sent(&o.before[0])["path"].as_str(), Some(front_sch.as_str()));
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(front_sch.as_str()));
        crate::session::patch::merge(&mut s1, &o.patch);

        // 9. Opening a non-default board's schematic from Files tab sets tree to that board's root schematic
        let o = view_action(&st, "h", &s1, "").unwrap(); crate::session::patch::merge(&mut s1, &o.patch);
        let o = files_action(&st, "h", &s1, "fm-open", "front/power.kicad_sch").unwrap();
        // Files discovers the owner by hierarchy, whose tree key uses forward slashes.
        let tree = crate::plat::tmp::sl(&front_sch);
        assert_eq!(sent(&o.before[0])["tree"].as_str(), Some(tree.as_str()));

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rail_sources_cache_hit_and_invalidation_bench() {
        let d = crate::plat::tmp::dir("viewer-rail-sources-cache");
        let root = d.to_string_lossy().into_owned();
        // Seed a realistic project tree with many nested dirs/files so an uncached FS walk is measurable.
        for i in 0..40 {
            let sub = d.join(format!("src/mod_{i:02}"));
            std::fs::create_dir_all(&sub).unwrap();
            for j in 0..5 {
                std::fs::write(sub.join(format!("f_{j}.rs")), "fn f() {}\n").unwrap();
            }
        }
        std::fs::write(d.join("board.kicad_pro"), "{}").unwrap();
        std::fs::write(d.join("board.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(d.join("board.kicad_sch"), "(kicad_sch)").unwrap();
        clear_rail_sources_cache();

        let t_cold = std::time::Instant::now();
        let s_cold = rail_sources(&root);
        let cold_us = t_cold.elapsed().as_micros();
        assert!(s_cold.board && s_cold.schematic && !s_cold.mech && !s_cold.gerbers);

        let n_hits = 100usize;
        let t_warm = std::time::Instant::now();
        for _ in 0..n_hits {
            let s = rail_sources(&root);
            assert_eq!((s.board, s.schematic, s.mech, s.gerbers), (true, true, false, false));
        }
        let warm_avg_us = t_warm.elapsed().as_secs_f64() * 1_000_000.0 / n_hits as f64;
        eprintln!(
            "VIEWER_RAIL_SOURCES_BENCH: cold={cold_us}us warm_avg={warm_avg_us:.1}us ({:.1}x)",
            cold_us as f64 / warm_avg_us.max(0.1),
        );
        assert!(warm_avg_us < cold_us as f64, "cached rail_sources ({warm_avg_us:.1}us) should be faster than cold walk ({cold_us}us)");

        // Adding a mech file triggers stale-while-revalidate background refresh (never blocks caller).
        std::fs::create_dir_all(d.join("mech")).unwrap();
        std::fs::write(d.join("mech/part.sc"), "box(1,1,1)\n").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut saw_mech = false;
        while std::time::Instant::now() < deadline {
            if rail_sources(&root).mech {
                saw_mech = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(saw_mech, "rail_sources background refresh must reflect newly added mech/part.sc");

        // Removing the board file is reflected immediately via working-file check.
        std::fs::remove_file(d.join("board.kicad_pcb")).unwrap();
        let s_nobrd = rail_sources(&root);
        assert!(!s_nobrd.board, "rail_sources must immediately reflect removed board.kicad_pcb");
    }

    #[test]
    fn file_page_markdown_cache_hits_and_invalidates() {
        let d = crate::plat::tmp::dir("viewer-md-cache");
        let p = d.join("notes.md");
        let abs = p.to_string_lossy().into_owned();
        std::fs::write(&p, "# Heading One\n\nSome **bold** text.\n").unwrap();
        let first = file_page("text", &abs);
        let second = file_page("text", &abs);
        assert_eq!(first, second, "cached markdown file_page must match cold render");
        assert!(first["blocks"].as_array().is_some_and(|b| !b.is_empty()));
        // Modify file size + content -> cache must invalidate
        std::fs::write(&p, "# Heading Two\n\nUpdated paragraph with extra content.\n").unwrap();
        let third = file_page("text", &abs);
        assert_ne!(first["blocks"], third["blocks"], "changed markdown file must invalidate cache");
        assert!(third["blocks"].to_string().contains("Heading Two"));
    }

    #[test]
    fn net_color_action_toggles_board_net_watch_and_preserves_default_schema() {
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/proj","at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","at":2}));
        let mut sess = json!({"sel":"t1","rid":10,"drafts":{"@view:t1":"board","@view.at":"0|/tmp/proj|"},"info":{}});
        let sent = |c: &Value| serde_json::from_str::<Value>(c["text"].as_str().unwrap()).unwrap()["p"].clone();

        // Off by default: viewer_json omits netColor and uses 0| key
        let tmpl = json!({"open":"","key":"","layers":"","choices":[]});
        let v0 = viewer_json(&st, &tmpl, &sess).unwrap();
        assert_eq!(v0["key"], "0|/tmp/proj|");
        assert!(v0.get("netColor").is_none());

        // Toggle ON -> watches kind "board-net", sets @view.netcolor="1", key becomes "5|/tmp/proj|", netColor=true
        let o1 = net_color_action(&st, "h", &sess).unwrap();
        assert_eq!(sent(&o1.before[0])["kind"], "board-net");
        crate::session::patch::merge(&mut sess, &o1.patch);
        let v1 = viewer_json(&st, &tmpl, &sess).unwrap();
        assert_eq!(v1["key"], "5|/tmp/proj|");
        assert_eq!(v1["netColor"], true);

        // Toggle OFF -> watches kind "board", clears @view.netcolor, key returns to "0|/tmp/proj|", netColor omitted
        let o2 = net_color_action(&st, "h", &sess).unwrap();
        assert_eq!(sent(&o2.before[0])["kind"], "board");
        crate::session::patch::merge(&mut sess, &o2.patch);
        let v2 = viewer_json(&st, &tmpl, &sess).unwrap();
        assert_eq!(v2["key"], "0|/tmp/proj|");
        assert!(v2.get("netColor").is_none());
    }

    #[test]
    fn files_page_cache_hits_and_invalidates_on_file_and_mfg_changes() {
        let d = crate::plat::tmp::dir("viewer-files-cache");
        let root = d.to_string_lossy().replace('\\', "/");
        std::fs::write(d.join("a.txt"), "hello").unwrap();
        let mut st = State::new();
        st.lean = true;
        st.apply(&json!({"$":"ProjectCreated","id":"p1","title":"P","root":root,"at":1}));
        st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","at":2}));

        let first = files_page(&st, &root, "t1", "");
        let second = files_page(&st, &root, "t1", "");
        assert_eq!(first, second, "cached files_page must match cold listing");
        assert_eq!(first["mfg"], "");
        assert_eq!(first["rows"].as_array().unwrap().len(), 1);

        // Adding a file + mfg directory updates dir_mtime/root_mtime -> immediate invalidation
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(d.join("b.txt"), "world").unwrap();
        std::fs::create_dir_all(d.join("mfg")).unwrap();
        let third = files_page(&st, &root, "t1", "");
        assert_eq!(third["mfg"], "mfg", "newly created mfg/ must be reflected immediately");
        assert_eq!(third["rows"].as_array().unwrap().len(), 3, "new file and mfg/ must appear immediately");

        forget_root_scan(&root);
    }

    #[test]
    fn shown_gerber_cache_hits_and_invalidates_on_change() {
        let d = crate::plat::tmp::dir("viewer-gerber-cache");
        let root = d.to_string_lossy().replace('\\', "/");
        let mfg = d.join("mfg");
        std::fs::create_dir_all(&mfg).unwrap();
        std::fs::write(mfg.join("b-F_Cu.gbr"), "G04 test*\nM02*\n").unwrap();

        let (f1, m1) = cached_shown_gerber_set(&root, &mfg, None);
        let (f2, m2) = cached_shown_gerber_set(&root, &mfg, None);
        assert_eq!((&f1, m1), (&f2, m2));
        assert_eq!(f1.len(), 1);

        // Adding a job file changes mfg/ mtime -> immediate invalidation to job file
        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(mfg.join("b-job.gbrjob"), "{}").unwrap();
        let (f3, _) = cached_shown_gerber_set(&root, &mfg, None);
        assert_eq!(f3.len(), 1);
        assert!(f3[0].ends_with("b-job.gbrjob"), "expected job file after invalidation, got {f3:?}");

        forget_root_scan(&root);
    }

    #[test]
    fn nonblocking_root_scan_guard_zero_blocking_disk_io_and_warms_async_bench() {
        let d = crate::plat::tmp::dir("viewer-nb-root-scan");
        let root = d.to_string_lossy().replace('\\', "/");
        std::fs::write(d.join("board.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(d.join("board.kicad_sch"), "(kicad_sch)").unwrap();
        std::fs::write(d.join("board.kicad_pro"), "{}").unwrap();
        // Add 200 extra files to make a cold directory walk measurable.
        for i in 0..200 {
            std::fs::write(d.join(format!("extra_{i:03}.txt")), "x").unwrap();
        }
        forget_root_scan(&root);

        // Baseline: synchronous cold scan on state.read.
        let t_sync = std::time::Instant::now();
        let sync_scan = cached_root_scan(&root);
        let sync_us = t_sync.elapsed().as_secs_f64() * 1e6;
        assert!(sync_scan.has_project_sch);
        forget_root_scan(&root);

        // Nonblocking guard: cold miss returns immediately in microseconds without blocking on disk,
        // and warms the cache on a background thread, invoking `on_warm`.
        let warmed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let warmed_cb = std::sync::Arc::clone(&warmed);
        let t_nb = std::time::Instant::now();
        {
            let _g = NonblockingRootScanGuard::enter_with(std::sync::Arc::new(move || {
                warmed_cb.store(true, std::sync::atomic::Ordering::Release);
            }));
            let immediate = cached_root_scan(&root);
            assert!(!immediate.has_project_sch, "nonblocking cold miss must return empty default immediately");
        }
        let nb_us = t_nb.elapsed().as_secs_f64() * 1e6;

        // Wait up to 2s for background warm to finish.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !warmed.load(std::sync::atomic::Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(warmed.load(std::sync::atomic::Ordering::Acquire), "background root scan must fire on_warm");
        assert!(root_scan_cached(&root), "root must be cached after background warm");

        let warm_scan = cached_root_scan(&root);
        assert_eq!(warm_scan.files.pcb, sync_scan.files.pcb);
        assert_eq!(warm_scan.files.sch, sync_scan.files.sch);
        assert_eq!(warm_scan.has_project_sch, sync_scan.has_project_sch);

        eprintln!(
            "BENCH_VIEWER_ROOT_SCAN (203 files): before_sync_cold={sync_us:.1}us -> after_nonblocking={nb_us:.1}us ({:.1}x)",
            sync_us / nb_us.max(0.1)
        );
        forget_root_scan(&root);
    }
}
