//! The project's SolidCraft files as Mech shows them: what each `.sc` is, read from the design itself, not from its name.
//!
//! A `.sc` is a zip (`container.json` `{"format":"solidcraft-container/1"}`, `document.json`, `blobs/`, `cache/`). Its `document.json`
//! names the files it is built from in `links` (`{"<component>": {"path": "<file, from the design's folder>", "file_sha256": ...}}`):
//! a design with links is an assembly, one without is a part. An assembly another design links is a sub-assembly; one nobody links is
//! a top-level assembly. A STEP, STL or GLB with the stem of a design is that design's export; anything under `build/`, `out/` or
//! `dist/` is a build variant. A design that does not open (not a zip, no `document.json`, bad JSON) is listed as broken, with why.
//!
//! A link resolves from the design's folder; a link written from another folder (`../../../mech/x.sc` in a design moved from a
//! build folder) falls back to the same name beside the design, then to the root. A link that resolves nowhere is `missing`; one
//! whose file no longer has the hash the assembly was saved with is `stale` (the assembly shows an older copy of it).
//!
//! Reads are cached per file by `(len, mtime)`, so a listing after the first reads only the files that changed; hashes for the stale
//! check are taken off the caller's thread and land in the next listing.
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap, HashSet}, io::Read, path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex, OnceLock}};

/// Folders under the root Mech looks into: authored designs, then where builds and extras go.
pub const SOURCE_DIRS: &[&str] = &["mech", "cad", "extra"];
pub const BUILD_DIRS: &[&str] = &["build", "out", "dist"];
const DEPTH: usize = 6;
const CAP: usize = 6000;
/// The largest `document.json` read (a design's own description; the geometry is in blobs/ and cache/).
const DOC_CAP: u64 = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role { Assembly, SubAssembly, Part, Model, Broken, Export, Variant }
impl Role {
    pub fn key(self) -> &'static str {
        match self { Role::Assembly => "assembly", Role::SubAssembly => "subassembly", Role::Part => "part", Role::Model => "model", Role::Broken => "broken", Role::Export => "export", Role::Variant => "variant" }
    }
    /// What the picker calls the kind (said, never colour alone).
    pub fn label(self) -> &'static str {
        match self { Role::Assembly => "Assembly", Role::SubAssembly => "Sub-assembly", Role::Part => "Part", Role::Model => "Model", Role::Broken => "Broken", Role::Export => "Export", Role::Variant => "Build" }
    }
    /// The picker's group heading for this kind.
    pub fn group(self) -> &'static str {
        match self { Role::Assembly => "Assemblies", Role::SubAssembly => "Sub-assemblies", Role::Part => "Parts", Role::Model => "Models", Role::Broken => "Cannot open", Role::Export => "Exports", Role::Variant => "Build outputs" }
    }
    /// Lucide icon names both clients draw (all in assets/icons.json).
    pub fn icon(self) -> &'static str {
        match self { Role::Assembly => "layers", Role::SubAssembly => "file-stack", Role::Part => "box", Role::Model => "file", Role::Broken => "circle-alert", Role::Export => "archive", Role::Variant => "wrench" }
    }
    /// Groups folded in the picker until opened or searched (out of the way, still reachable).
    pub fn folded(self) -> bool { matches!(self, Role::Export | Role::Variant) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState { Ok, Stale, Missing }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub path: String, pub written: String, pub uses: usize, pub state: LinkState,
    /// For a link to an export (`head.step`) whose design is in the project (`head.sc`): that design, the file to open and edit. The link
    /// itself stays what the assembly holds (`path`, its hash checked against it).
    pub source: String,
}
impl Link {
    /// The file this link stands for in the project's tree: its design when it links that design's export, else the file it links.
    pub fn target(&self) -> &str { if self.source.is_empty() { &self.path } else { &self.source } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// From the root, with `/`.
    pub rel: String,
    pub role: Role,
    pub links: Vec<Link>,
    pub used_by: Vec<String>,
    /// For an export: the design it was exported from.
    pub export_of: String,
    pub error: String,
    pub occurrences: usize,
    pub bytes: u64,
}
impl Entry {
    pub fn name(&self) -> String { stem(&self.rel) }
    pub fn missing(&self) -> usize { self.links.iter().filter(|l| l.state == LinkState::Missing).count() }
    pub fn stale(&self) -> usize { self.links.iter().filter(|l| l.state == LinkState::Stale).count() }
    /// One line on what the file is: "Assembly · 12 files · 527 instances", "Part · used in 3", "Broken · document.json line 4: ...".
    pub fn note(&self) -> String {
        let mut bits: Vec<String> = vec![];
        match self.role {
            Role::Broken => bits.push(self.error.clone()),
            Role::Export => if !self.export_of.is_empty() { bits.push(format!("exported from {}", last(&self.export_of))) },
            _ => {}
        }
        if !self.links.is_empty() { bits.push(plural(self.links.len(), "file", "files")); }
        if self.occurrences > 0 && !self.links.is_empty() { bits.push(plural(self.occurrences, "instance", "instances")); }
        if !self.used_by.is_empty() { bits.push(format!("used in {}", self.used_by.len())); }
        if self.missing() > 0 { bits.push(format!("{} missing", self.missing())); }
        if self.stale() > 0 { bits.push(format!("{} changed since saved", self.stale())); }
        bits.join(" · ")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Catalog {
    pub entries: Vec<Entry>, pub truncated: bool,
    /// Every folder walked, the root and the CAD folders looked for (absent ones too) with their modification times: a file added,
    /// removed or renamed in any of them changes one, so the cached listing is known stale without walking the files again.
    pub dirs: Vec<(PathBuf, Option<std::time::SystemTime>)>,
    /// O(1) index from `Entry::rel` to its position in `entries`.
    by_rel: HashMap<String, usize>,
}
impl Catalog {
    pub fn get(&self, rel: &str) -> Option<&Entry> { self.by_rel.get(rel).and_then(|&i| self.entries.get(i)) }
    pub fn rels(&self) -> Vec<String> { self.entries.iter().map(|e| e.rel.clone()).collect() }
    /// The file Mech opens on when none was chosen: the project's own choice (`.backplane.json` `"mech"`), else the top-level assembly
    /// that holds the most of the project (most files below it, then most instances, then by path), else the first part, else the first file.
    pub fn default_rel(&self, primary: &str) -> Option<String> {
        if !primary.is_empty() { if let Some(e) = self.get(primary) { return Some(e.rel.clone()) } }
        let mut tops: Vec<(usize, &Entry)> = self.entries.iter()
            .filter(|e| e.role == Role::Assembly)
            .map(|e| (self.below(&e.rel).len(), e))
            .collect();
        tops.sort_by(|(ra, a), (rb, b)| rb.cmp(ra).then(b.occurrences.cmp(&a.occurrences)).then(a.rel.as_bytes().cmp(b.rel.as_bytes())));
        tops.first().map(|(_, e)| e.rel.clone())
            .or_else(|| self.entries.iter().find(|e| matches!(e.role, Role::SubAssembly | Role::Part | Role::Model)).map(|e| e.rel.clone()))
            .or_else(|| self.entries.first().map(|e| e.rel.clone()))
    }
    /// Every listed file an assembly holds, at any depth (each once; a link loop ends).
    pub fn below(&self, rel: &str) -> Vec<String> {
        let mut seen = HashSet::new(); let mut todo = vec![rel.to_string()]; let mut out = vec![];
        while let Some(r) = todo.pop() {
            let Some(e) = self.get(&r) else { continue };
            for l in &e.links { let t = l.target().to_string(); if l.state != LinkState::Missing && t != rel && seen.insert(t.clone()) { out.push(t.clone()); todo.push(t); } }
        }
        out
    }
    /// The way down from a top-level assembly to this file, through the designs that link it (first by path at each step), the file last.
    pub fn trail(&self, rel: &str) -> Vec<String> {
        let mut out = vec![rel.to_string()]; let mut seen: HashSet<String> = out.iter().cloned().collect();
        let mut at = rel.to_string();
        while let Some(up) = self.get(&at).and_then(|e| e.used_by.iter().find(|u| !seen.contains(*u)).cloned()) { seen.insert(up.clone()); out.insert(0, up.clone()); at = up; }
        out
    }
}

pub fn stem(p: &str) -> String { let f = last(p); f.rsplit_once('.').map_or(f, |x| x.0).to_string() }
fn last(p: &str) -> &str { p.rsplit(['/', '\\']).next().unwrap_or(p) }
fn plural(n: usize, one: &str, many: &str) -> String { format!("{n} {}", if n == 1 { one } else { many }) }
fn in_dirs(rel: &str, dirs: &[&str]) -> bool { dirs.iter().any(|d| rel.split('/').next() == Some(*d)) }

/// What a design says about itself: its links as written, with the hash each was saved at, and how many instances it places.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc { pub links: Vec<(String, String)>, pub occurrences: usize }

/// Reads a `.sc`: a SolidCraft container (zip with `document.json`) or a bare JSON document. Err says what is wrong, with the line for bad JSON.
pub fn read_doc(path: &Path) -> Result<Doc, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("cannot read: {e}"))?;
    let mut head = [0u8; 4]; let n = f.read(&mut head).map_err(|e| format!("cannot read: {e}"))?;
    if n == 0 { return Err("empty file".into()) }
    let text = if head[..n].starts_with(b"PK") {
        let mut z = zip::ZipArchive::new(std::fs::File::open(path).map_err(|e| format!("cannot read: {e}"))?).map_err(|e| format!("not a SolidCraft archive ({e})"))?;
        let mut d = z.by_name("document.json").map_err(|_| "the archive has no document.json".to_string())?;
        if d.size() > DOC_CAP { return Err(format!("document.json is {} MB, over the {} MB read", d.size() >> 20, DOC_CAP >> 20)) }
        let mut s = String::new(); d.read_to_string(&mut s).map_err(|e| format!("document.json cannot be unpacked ({e})"))?; s
    } else {
        let b = std::fs::read(path).map_err(|e| format!("cannot read: {e}"))?;
        let t = String::from_utf8_lossy(&b).into_owned();
        if !t.trim_start().starts_with('{') { return Err("not a SolidCraft design (neither an archive nor JSON)".into()) } t
    };
    parse_doc(&text)
}
pub fn parse_doc(text: &str) -> Result<Doc, String> {
    // only `links` and the count of `occurrences` are kept: every other field (features, appearances: most of a big assembly's
    // document) is skipped by the parser without being built
    #[derive(serde::Deserialize)]
    struct Lite { #[serde(default)] links: Value, #[serde(default)] occurrences: Option<Vec<serde::de::IgnoredAny>> }
    if !text.trim_start().starts_with('{') { return Err("document.json is not an object".into()) }
    let v: Lite = serde_json::from_str(text).map_err(|e| format!("document.json line {}, column {}: {}", e.line(), e.column(), short_err(&e)))?;
    let mut links: Vec<(String, String)> = match &v.links {
        Value::Object(m) => m.values().filter_map(|l| l["path"].as_str().filter(|p| !p.is_empty()).map(|p| (p.replace('\\', "/"), l["file_sha256"].as_str().unwrap_or("").to_string()))).collect(),
        Value::Array(a) => a.iter().filter_map(|l| l["path"].as_str().filter(|p| !p.is_empty()).map(|p| (p.replace('\\', "/"), l["file_sha256"].as_str().unwrap_or("").to_string()))).collect(),
        _ => vec![],
    };
    links.sort();
    Ok(Doc { links, occurrences: v.occurrences.map_or(0, |o| o.len()) })
}
fn short_err(e: &serde_json::Error) -> String { let s = e.to_string(); s.split(" at line ").next().unwrap_or(&s).to_string() }

type Stamp = (u64, i128);
fn stamp(m: &std::fs::Metadata) -> Stamp {
    let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as i128);
    (m.len(), t)
}
fn docs() -> &'static Mutex<HashMap<PathBuf, (Stamp, Result<Doc, String>)>> { static D: OnceLock<Mutex<HashMap<PathBuf, (Stamp, Result<Doc, String>)>>> = OnceLock::new(); D.get_or_init(Default::default) }
fn hashes() -> &'static Mutex<HashMap<PathBuf, (Stamp, String)>> { static H: OnceLock<Mutex<HashMap<PathBuf, (Stamp, String)>>> = OnceLock::new(); H.get_or_init(Default::default) }
/// Files waiting to be hashed, and whether the one worker is running: one file at a time on one thread, so a project of hundreds of
/// designs is hashed behind the person's work, never as hundreds of reads at once.
fn hashing() -> &'static Mutex<(std::collections::VecDeque<(PathBuf, Stamp)>, HashSet<PathBuf>, bool)> {
    static H: OnceLock<Mutex<(std::collections::VecDeque<(PathBuf, Stamp)>, HashSet<PathBuf>, bool)>> = OnceLock::new(); H.get_or_init(Default::default)
}

fn doc_cached(path: &Path, st: Stamp) -> Result<Doc, String> {
    if let Some((s, d)) = docs().lock().unwrap_or_else(|e| e.into_inner()).get(path) { if *s == st { return d.clone() } }
    let d = read_doc(path);
    docs().lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), (st, d.clone()));
    d
}
/// The file's sha256 when known for its present stamp; else None, and it is hashed on a worker for the next listing.
fn hash_known(path: &Path, st: Stamp, wait: bool) -> Option<String> {
    if let Some((s, h)) = hashes().lock().unwrap_or_else(|e| e.into_inner()).get(path) { if *s == st { return Some(h.clone()) } }
    if wait { let h = sha256(path)?; hashes().lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), (st, h.clone())); return Some(h) }
    let start = {
        let mut q = hashing().lock().unwrap_or_else(|e| e.into_inner());
        if q.1.insert(path.to_path_buf()) { q.0.push_back((path.to_path_buf(), st)); }
        let start = !q.2; q.2 = true; start
    };
    if start {
        std::thread::spawn(|| loop {
            let next = { let mut q = hashing().lock().unwrap_or_else(|e| e.into_inner()); let n = q.0.pop_front(); if n.is_none() { q.2 = false; } n };
            let Some((p, st)) = next else { return };
            if let Some(h) = sha256(&p) { hashes().lock().unwrap_or_else(|e| e.into_inner()).insert(p.clone(), (st, h)); }
            hashing().lock().unwrap_or_else(|e| e.into_inner()).1.remove(&p);
        });
    }
    None
}
fn sha256(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(path).ok()?; let mut h = Sha256::new(); let mut buf = vec![0u8; 1 << 16];
    loop { let n = f.read(&mut buf).ok()?; if n == 0 { break } h.update(&buf[..n]); }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The CAD files under the root's source and build folders (hidden folders skipped), as (path from the root, metadata), sorted by path.
type Dirs = Vec<(PathBuf, Option<std::time::SystemTime>)>;
fn dir_time(p: &Path) -> Option<std::time::SystemTime> { std::fs::metadata(p).ok().and_then(|m| m.modified().ok()) }
fn walk(root: &Path) -> (Vec<(String, std::fs::Metadata)>, bool, Dirs) {
    fn go(dir: &Path, rel: &str, depth: usize, out: &mut Vec<(String, std::fs::Metadata)>, full: &mut bool, dirs: &mut Dirs) {
        dirs.push((dir.to_path_buf(), dir_time(dir)));
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" { continue }
            let r = format!("{rel}/{name}");
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() { if depth < DEPTH { go(&e.path(), &r, depth + 1, out, full, dirs) } }
            else if ft.is_file() && crate::solidcraft::is_cad(&name) {
                if out.len() >= CAP { *full = true; continue }
                if let Ok(m) = e.metadata() { out.push((r, m)) }
            }
        }
    }
    let (mut out, mut full, mut dirs) = (vec![], false, vec![(root.to_path_buf(), dir_time(root))]);
    for d in SOURCE_DIRS.iter().chain(BUILD_DIRS) { go(&root.join(d), d, 0, &mut out, &mut full, &mut dirs); }
    out.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    (out, full, dirs)
}

/// Normalises `a/b/../c` to `a/c`; None when it climbs out of the root.
fn norm(p: &str) -> Option<String> {
    let mut out: Vec<&str> = vec![];
    for seg in p.split('/') { match seg { "" | "." => {}, ".." => { out.pop()?; }, s => out.push(s) } }
    Some(out.join("/"))
}
fn dir_of(rel: &str) -> &str { rel.rsplit_once('/').map_or("", |x| x.0) }

/// Lists and classifies the root's CAD files. `wait_hashes` hashes linked files now (tests); otherwise their stale state appears on a
/// later listing once a worker has hashed them.
pub fn scan_with(root: &Path, wait_hashes: bool) -> Catalog {
    let (files, truncated, dirs) = walk(root);
    let present: HashSet<&str> = files.iter().map(|f| f.0.as_str()).collect();
    let stamps: HashMap<&str, Stamp> = files.iter().map(|(r, m)| (r.as_str(), stamp(m))).collect();
    // each design's links, resolved to listed files (from its folder; else the same name beside it; else from the root)
    let mut entries: Vec<Entry> = vec![];
    let mut design_stems: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (rel, m) in &files {
        let build = in_dirs(rel, BUILD_DIRS);
        let mut e = Entry { rel: rel.clone(), role: Role::Model, links: vec![], used_by: vec![], export_of: String::new(), error: String::new(), occurrences: 0, bytes: m.len() };
        // a build output is listed as one whatever it holds: its design is not read (a build folder can hold hundreds of big ones)
        if crate::solidcraft::is_design(rel) && !build {
            design_stems.entry(stem(rel)).or_default().push(rel.clone());
            match doc_cached(&root.join(rel), stamp(m)) {
                Err(err) => { e.role = Role::Broken; e.error = err; }
                Ok(doc) => {
                    e.occurrences = doc.occurrences;
                    e.role = if doc.links.is_empty() { Role::Part } else { Role::Assembly };
                    let mut by: BTreeMap<String, Link> = BTreeMap::new();
                    for (written, sha) in &doc.links {
                        let here = dir_of(rel);
                        let tries = [norm(&if here.is_empty() { written.clone() } else { format!("{here}/{written}") }), norm(&if here.is_empty() { last(written).to_string() } else { format!("{here}/{}", last(written)) }), norm(written)];
                        let hit = tries.into_iter().flatten().find(|t| present.contains(t.as_str()));
                        let (path, mut state) = match hit { Some(p) => (p, LinkState::Ok), None => (norm(&format!("{here}/{written}")).unwrap_or_else(|| written.clone()), LinkState::Missing) };
                        if state == LinkState::Ok && !sha.is_empty() {
                            if let Some(h) = stamps.get(path.as_str()).and_then(|st| hash_known(&root.join(&path), *st, wait_hashes)) { if !h.eq_ignore_ascii_case(sha) { state = LinkState::Stale } }
                        }
                        let l = by.entry(path.clone()).or_insert(Link { path, written: written.clone(), uses: 0, state: state.clone(), source: String::new() });
                        l.uses += 1; if state != LinkState::Ok { l.state = state; }
                    }
                    e.links = by.into_values().collect();
                }
            }
        }
        if build { e.role = Role::Variant; }
        entries.push(e);
    }
    // a design's export with the design in the project: the design beside it first, else the first of that name
    let design_of = |rel: &str| -> Option<String> {
        if crate::solidcraft::is_design(rel) { return None }
        let c = design_stems.get(&stem(rel))?; c.iter().find(|d| dir_of(d) == dir_of(rel)).or_else(|| c.first()).cloned()
    };
    for e in &mut entries { for l in &mut e.links { if let Some(d) = design_of(&l.path) { if d != e.rel { l.source = d; } } } }
    // who links whom (build variants do not make a source design a sub-assembly); an assembly holding a design's export uses that design
    let mut used: HashMap<String, Vec<String>> = HashMap::new();
    for e in entries.iter().filter(|e| e.role != Role::Variant) { for l in &e.links { if l.state == LinkState::Missing { continue }
        for t in [l.path.as_str(), l.source.as_str()] { if !t.is_empty() && t != e.rel { used.entry(t.to_string()).or_default().push(e.rel.clone()); } } } }
    for e in &mut entries {
        if let Some(u) = used.remove(&e.rel) { e.used_by = u; e.used_by.sort(); e.used_by.dedup(); }
        if e.role == Role::Assembly && !e.used_by.is_empty() { e.role = Role::SubAssembly; }
        if e.role == Role::Model {
            // a mesh or STEP with a design's name is that design's export (the design beside it first), linked by an assembly or not
            if let Some(d) = design_of(&e.rel) { e.role = Role::Export; e.export_of = d; }
        }
    }
    entries.sort_by(|a, b| a.role.cmp(&b.role).then(a.rel.as_bytes().cmp(b.rel.as_bytes())));
    let by_rel: HashMap<String, usize> = entries.iter().enumerate().map(|(i, e)| (e.rel.clone(), i)).collect();
    Catalog { entries, truncated, dirs, by_rel }
}

static NEXT_CATALOG_GEN: AtomicU64 = AtomicU64::new(1);
fn next_catalog_gen() -> u64 { NEXT_CATALOG_GEN.fetch_add(1, Ordering::Relaxed) }

fn empty_catalog_arc() -> Arc<Catalog> {
    static EMPTY: OnceLock<Arc<Catalog>> = OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Catalog::default())))
}

struct Cached {
    at: std::time::Instant,
    wall: std::time::SystemTime,
    gen: u64,
    catalog: Arc<Catalog>,
    refreshing: bool,
}
fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> { static C: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new(); C.get_or_init(Default::default) }
/// Whether a listing taken at `at` still holds: no folder of it changed since, and none had changed so near `at` that a change in the same
/// clock tick could hide behind an equal time (git's "racily clean" rule).
fn still(dirs: &Dirs, at: std::time::SystemTime) -> bool {
    let near = std::time::Duration::from_millis(100);
    dirs.iter().all(|(d, t)| dir_time(d) == *t && t.map_or(true, |t| t + near < at))
}
fn insert_cached(key: PathBuf, wall: std::time::SystemTime, c: Arc<Catalog>) -> (u64, Arc<Catalog>) {
    let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
    let gen = match g.get(&key) {
        Some(prev) if prev.catalog.entries == c.entries && prev.catalog.truncated == c.truncated => prev.gen,
        _ => next_catalog_gen(),
    };
    g.insert(key, Cached { at: std::time::Instant::now(), wall, gen, catalog: Arc::clone(&c), refreshing: false });
    (gen, c)
}
/// Stale-while-revalidate catalog lookup for UI/presenter hot paths: returns `(gen, Arc<Catalog>)`
/// immediately when cached (even if stale, spawning at most one background refresh thread off
/// `state.read`), and only walks the filesystem synchronously on a cold miss (or after `forget`).
pub fn scan_arc_swr(root: &str) -> (u64, Arc<Catalog>) {
    if root.is_empty() { return (0, empty_catalog_arc()) }
    let key = PathBuf::from(root);
    let mut spawn_refresh = false;
    {
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = g.get_mut(&key) {
            let fresh = entry.at.elapsed() < std::time::Duration::from_secs(2) && still(&entry.catalog.dirs, entry.wall);
            if !fresh && !entry.refreshing {
                entry.refreshing = true;
                spawn_refresh = true;
            }
            let out = (entry.gen, Arc::clone(&entry.catalog));
            drop(g);
            if spawn_refresh {
                let key_bg = key;
                let _ = std::thread::Builder::new().name("solidcraft-catalog-refresh".into()).spawn(move || {
                    let wall = std::time::SystemTime::now();
                    let c = Arc::new(scan_with(&key_bg, false));
                    insert_cached(key_bg, wall, c);
                });
            }
            return out;
        }
    }
    let wall = std::time::SystemTime::now();
    let c = Arc::new(scan_with(&key, false));
    insert_cached(key, wall, c)
}
/// The root's catalog as a shared `Arc<Catalog>`, refreshed synchronously when stale.
pub fn scan_arc(root: &str) -> Arc<Catalog> {
    if root.is_empty() { return empty_catalog_arc() }
    let key = PathBuf::from(root);
    if let Some(entry) = cache().lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if entry.at.elapsed() < std::time::Duration::from_secs(2) && still(&entry.catalog.dirs, entry.wall) {
            return Arc::clone(&entry.catalog);
        }
    }
    let wall = std::time::SystemTime::now();
    let c = Arc::new(scan_with(&key, false));
    insert_cached(key, wall, c).1
}
/// The root's catalog. The last listing is kept while none of its folders changed (a file added, removed or renamed shows at once) and
/// for at most two seconds (a design saved in place is read again after that; each design itself only when its size or time changed).
pub fn scan(root: &str) -> Catalog { (*scan_arc(root)).clone() }
/// Fast existence check for whether `root` contains any CAD file under `SOURCE_DIRS`/`BUILD_DIRS`.
/// Uses the cached catalog when fresh, otherwise short-circuits on the first matching CAD file
/// without parsing `.sc` archives or walking the rest of the tree.
pub fn has_any_cad(root: &str) -> bool {
    if root.is_empty() { return false }
    let key = PathBuf::from(root);
    if let Some(entry) = cache().lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if entry.at.elapsed() < std::time::Duration::from_secs(2) && still(&entry.catalog.dirs, entry.wall) {
            return !entry.catalog.entries.is_empty();
        }
    }
    fn any_in(dir: &Path, depth: usize) -> bool {
        let Ok(rd) = std::fs::read_dir(dir) else { return false };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" { continue }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < DEPTH && any_in(&e.path(), depth + 1) { return true }
            } else if ft.is_file() && crate::solidcraft::is_cad(&name) {
                return true;
            }
        }
        false
    }
    SOURCE_DIRS.iter().chain(BUILD_DIRS).any(|d| any_in(&key.join(d), 0))
}
/// Drops the root's cached listing (a file was written: the next look reads it again).
pub fn forget(root: &str) { cache().lock().unwrap_or_else(|e| e.into_inner()).remove(Path::new(root)); }

/// The catalog as clients and agents read it (`mech.catalog`, `solidcraft_status.catalog`, `viewer.mech.files`).
pub fn entry_json(c: &Catalog, e: &Entry) -> Value {
    json!({"value": e.rel, "label": e.name(), "file": last(&e.rel), "dir": dir_of(&e.rel), "role": e.role.key(), "kind": e.role.label(), "icon": e.role.icon(), "group": e.role.group(),
        "note": e.note(), "error": e.error, "links": e.links.iter().map(|l| json!({"value": l.target(), "label": stem(l.target()), "role": c.get(l.target()).map_or("missing", |t| t.role.key()), "kind": c.get(l.target()).map_or("Missing", |t| t.role.label()), "icon": c.get(l.target()).map_or("circle-x", |t| t.role.icon()), "uses": l.uses, "file": l.path, "via": if l.source.is_empty() { "" } else { l.path.as_str() },
            "state": match l.state { LinkState::Ok => "ok", LinkState::Stale => "stale", LinkState::Missing => "missing" }, "written": l.written})).collect::<Vec<_>>(),
        "usedBy": e.used_by, "exportOf": e.export_of, "instances": e.occurrences, "bytes": e.bytes})
}
/// What an agent is told about a CAD file it shows or works on (`viewer_show`'s `file`, `solidcraft_status`'s `file`): the catalog's row
/// for it with the way down from its top-level assembly, or None when the root does not list it (a file outside the project's CAD folders).
pub fn describe(root: &str, path: &str) -> Option<Value> {
    if root.is_empty() || path.is_empty() || !crate::solidcraft::is_cad(path) { return None }
    let (r, p) = (root.replace('\\', "/"), path.replace('\\', "/"));
    let rel = p.strip_prefix(&format!("{}/", r.trim_end_matches('/'))).unwrap_or(&p).to_string();
    let c = scan_arc(root); let e = c.get(&rel)?;
    let mut v = entry_json(&c, e);
    v["trail"] = json!(c.trail(&rel));
    v["missing"] = json!(e.missing()); v["stale"] = json!(e.stale());
    Some(v)
}
/// The project's CAD files in brief, for an agent: how many of each kind, the file Mech opens on, the assemblies (top-level and sub) by
/// path, and every design that does not open with why. Parts, exports and build outputs are counted, not listed.
pub fn brief(root: &str, primary: &str) -> Value {
    let c = scan_arc(root);
    let of = |r: Role| c.entries.iter().filter(|e| e.role == r).map(|e| e.rel.clone()).collect::<Vec<_>>();
    let n = |r: Role| c.entries.iter().filter(|e| e.role == r).count();
    json!({"summary": summary(&c), "default": c.default_rel(primary), "assemblies": of(Role::Assembly), "subassemblies": of(Role::SubAssembly),
        "parts": n(Role::Part), "models": n(Role::Model), "exports": n(Role::Export), "build": n(Role::Variant),
        "broken": c.entries.iter().filter(|e| e.role == Role::Broken).map(|e| json!({"path": e.rel, "error": e.error})).collect::<Vec<_>>()})
}
/// The picker's groups in order (Assemblies, Sub-assemblies, Parts, Models, Cannot open, Exports, Build outputs), the empty ones left out.
pub fn groups_json(c: &Catalog) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    for e in &c.entries {
        let g = e.role.group();
        if out.last().map_or(true, |l| l["label"] != g) { out.push(json!({"label": g, "role": e.role.key(), "folded": e.role.folded(), "count": 0})); }
        let l = out.last_mut().unwrap(); l["count"] = json!(l["count"].as_u64().unwrap_or(0) + 1);
    }
    out
}
pub fn summary(c: &Catalog) -> String {
    let n = |r: Role| c.entries.iter().filter(|e| e.role == r).count();
    let mut bits = vec![];
    for (r, one, many) in [(Role::Assembly, "assembly", "assemblies"), (Role::SubAssembly, "sub-assembly", "sub-assemblies"), (Role::Part, "part", "parts"), (Role::Model, "model", "models"), (Role::Broken, "broken", "broken")] {
        if n(r) > 0 { bits.push(plural(n(r), one, many)) }
    }
    bits.join(" · ")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    pub(crate) fn design(p: &Path, links: &[(&str, &str)], occ: usize) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let mut z = zip::ZipWriter::new(std::fs::File::create(p).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("container.json", o).unwrap(); z.write_all(br#"{"format":"solidcraft-container/1"}"#).unwrap();
        let l: serde_json::Map<String, Value> = links.iter().enumerate().map(|(i, (p, h))| (i.to_string(), json!({"path": p, "file_sha256": h}))).collect();
        let occs: Vec<Value> = (0..occ).map(|i| json!({"id": i})).collect();
        z.start_file("document.json", o).unwrap(); z.write_all(json!({"format": 1, "links": l, "occurrences": occs}).to_string().as_bytes()).unwrap();
        z.finish().unwrap();
    }
    fn tree() -> crate::plat::tmp::TempDir {
        let d = crate::plat::tmp::dir("sc-catalog");
        design(&d.join("mech/plate.sc"), &[], 0);
        design(&d.join("mech/bolt.sc"), &[], 0);
        design(&d.join("mech/arm.sc"), &[("plate.sc", ""), ("bolt.sc", ""), ("bolt.sc", "")], 3);
        design(&d.join("mech/robot.sc"), &[("arm.sc", ""), ("../../../mech/plate.sc", ""), ("gone.sc", "")], 9);
        design(&d.join("mech/jig.sc"), &[("plate.sc", "")], 1);
        design(&d.join("build/robot/v2/robot.sc"), &[("../../../mech/arm.sc", "")], 2);
        std::fs::write(d.join("mech/plate.step"), "ISO-10303-21;").unwrap();
        std::fs::write(d.join("mech/robot.glb"), "glTF").unwrap();
        std::fs::write(d.join("mech/vendor_motor.step"), "ISO-10303-21;").unwrap();
        std::fs::write(d.join("mech/broken.sc"), "PK\x03\x04 truncated").unwrap();
        std::fs::write(d.join("mech/bad.sc"), "{\n  \"links\": {\n    \"0\": [,]\n}").unwrap();
        std::fs::write(d.join("mech/notes.md"), "x").unwrap();
        d
    }
    #[test] fn classifies_from_the_designs_links_not_their_names() {
        let d = tree(); let c = scan_with(&d, true);
        let role = |r: &str| c.get(r).map(|e| e.role);
        assert_eq!(role("mech/robot.sc"), Some(Role::Assembly), "nobody links it");
        assert_eq!(role("mech/jig.sc"), Some(Role::Assembly));
        assert_eq!(role("mech/arm.sc"), Some(Role::SubAssembly), "robot links it");
        assert_eq!(role("mech/plate.sc"), Some(Role::Part)); assert_eq!(role("mech/bolt.sc"), Some(Role::Part));
        assert_eq!(role("mech/plate.step"), Some(Role::Export)); assert_eq!(c.get("mech/plate.step").unwrap().export_of, "mech/plate.sc");
        assert_eq!(role("mech/robot.glb"), Some(Role::Export));
        assert_eq!(role("mech/vendor_motor.step"), Some(Role::Model), "a STEP with no design of its name is a model of its own");
        assert_eq!(role("build/robot/v2/robot.sc"), Some(Role::Variant));
        assert_eq!(role("mech/broken.sc"), Some(Role::Broken)); assert_eq!(role("mech/bad.sc"), Some(Role::Broken));
        assert!(c.get("mech/notes.md").is_none());
        // order: kinds, then path
        let order: Vec<&str> = c.entries.iter().map(|e| e.rel.as_str()).collect();
        assert_eq!(order, ["mech/jig.sc", "mech/robot.sc", "mech/arm.sc", "mech/bolt.sc", "mech/plate.sc", "mech/vendor_motor.step", "mech/bad.sc", "mech/broken.sc", "mech/plate.step", "mech/robot.glb", "build/robot/v2/robot.sc"]);
    }
    #[test] fn links_resolve_beside_the_design_and_say_what_is_missing() {
        let d = tree(); let c = scan_with(&d, true);
        let robot = c.get("mech/robot.sc").unwrap();
        let ls: Vec<(&str, &LinkState)> = robot.links.iter().map(|l| (l.path.as_str(), &l.state)).collect();
        assert_eq!(ls, [("mech/arm.sc", &LinkState::Ok), ("mech/gone.sc", &LinkState::Missing), ("mech/plate.sc", &LinkState::Ok)], "a link written from a build folder falls back to the name beside it");
        assert_eq!(robot.missing(), 1); assert!(robot.note().contains("1 missing"), "{}", robot.note());
        assert_eq!(c.get("mech/arm.sc").unwrap().links.iter().find(|l| l.path == "mech/bolt.sc").unwrap().uses, 2, "two instances of one file are one link used twice");
        assert_eq!(c.get("mech/plate.sc").unwrap().used_by, ["mech/arm.sc", "mech/jig.sc", "mech/robot.sc"], "the build variant does not count as a user");
        assert_eq!(c.below("mech/robot.sc"), ["mech/arm.sc", "mech/plate.sc", "mech/bolt.sc"], "every file below, once, the missing one left out");
        assert_eq!(c.trail("mech/bolt.sc"), ["mech/robot.sc", "mech/arm.sc", "mech/bolt.sc"]);
    }
    #[test] fn an_assembly_holding_a_designs_export_uses_that_design() {
        let d = crate::plat::tmp::dir("sc-via");
        design(&d.join("mech/head.sc"), &[("quill.step", "")], 2); std::fs::write(d.join("mech/head.step"), "ISO").unwrap();
        std::fs::write(d.join("mech/quill.step"), "ISO").unwrap(); design(&d.join("mech/quill.sc"), &[], 0);
        design(&d.join("mech/line.sc"), &[("head.step", "")], 1);
        let c = scan_with(&d, true);
        let role = |r: &str| c.get(r).map(|e| e.role);
        assert_eq!((role("mech/line.sc"), role("mech/head.sc"), role("mech/quill.sc")), (Some(Role::Assembly), Some(Role::SubAssembly), Some(Role::Part)), "head.sc sits in line through its export");
        assert_eq!((role("mech/head.step"), c.get("mech/head.step").unwrap().export_of.as_str()), (Some(Role::Export), "mech/head.sc"), "an export stays an export when an assembly links it");
        let l = &c.get("mech/line.sc").unwrap().links[0]; assert_eq!((l.path.as_str(), l.target()), ("mech/head.step", "mech/head.sc"), "the literal link is kept");
        assert_eq!(c.trail("mech/quill.sc"), ["mech/line.sc", "mech/head.sc", "mech/quill.sc"]);
        assert_eq!(c.below("mech/line.sc"), ["mech/head.sc", "mech/quill.sc"]);
        let j = entry_json(&c, c.get("mech/line.sc").unwrap());
        assert_eq!((j["links"][0]["value"].as_str(), j["links"][0]["via"].as_str(), j["links"][0]["kind"].as_str()), (Some("mech/head.sc"), Some("mech/head.step"), Some("Sub-assembly")));
    }
    #[test] fn broken_designs_say_why_with_the_line() {
        let d = tree(); let c = scan_with(&d, true);
        assert!(c.get("mech/broken.sc").unwrap().error.starts_with("not a SolidCraft archive"), "{}", c.get("mech/broken.sc").unwrap().error);
        let bad = &c.get("mech/bad.sc").unwrap().error; assert!(bad.starts_with("document.json line 3, column"), "{bad}");
        std::fs::write(d.join("mech/empty.sc"), "").unwrap();
        assert_eq!(scan_with(&d, true).get("mech/empty.sc").unwrap().error, "empty file");
    }
    #[test] fn the_default_is_the_assembly_holding_the_most_unless_the_project_names_one() {
        let d = tree(); let c = scan_with(&d, true);
        assert_eq!(c.default_rel("").as_deref(), Some("mech/robot.sc"), "robot holds arm, plate and bolt; jig only plate");
        assert_eq!(c.default_rel("mech/jig.sc").as_deref(), Some("mech/jig.sc"));
        assert_eq!(c.default_rel("mech/nope.sc").as_deref(), Some("mech/robot.sc"), "a primary that is gone is not followed");
        let one = crate::plat::tmp::dir("sc-one"); design(&one.join("mech/only.sc"), &[], 0);
        assert_eq!(scan_with(&one, true).default_rel("").as_deref(), Some("mech/only.sc"));
        let none = crate::plat::tmp::dir("sc-none"); assert!(scan_with(&none, true).entries.is_empty()); assert_eq!(scan_with(&none, true).default_rel(""), None);
    }
    #[test] fn a_link_saved_at_another_hash_is_stale() {
        let d = crate::plat::tmp::dir("sc-stale");
        design(&d.join("mech/p.sc"), &[], 0);
        let h = sha256(&d.join("mech/p.sc")).unwrap();
        design(&d.join("mech/a.sc"), &[("p.sc", &h)], 1);
        assert_eq!(scan_with(&d, true).get("mech/a.sc").unwrap().links[0].state, LinkState::Ok);
        design(&d.join("mech/p.sc"), &[], 5); // the part changed after the assembly was saved
        let c = scan_with(&d, true); assert_eq!(c.get("mech/a.sc").unwrap().links[0].state, LinkState::Stale);
        assert!(c.get("mech/a.sc").unwrap().note().contains("1 changed since saved"));
    }
    #[test] fn a_link_loop_ends() {
        let d = crate::plat::tmp::dir("sc-loop");
        design(&d.join("mech/a.sc"), &[("b.sc", "")], 1); design(&d.join("mech/b.sc"), &[("a.sc", "")], 1);
        let c = scan_with(&d, true);
        assert_eq!(c.below("mech/a.sc"), ["mech/b.sc"]);
        assert_eq!(c.trail("mech/a.sc"), ["mech/b.sc", "mech/a.sc"]);
        assert_eq!(c.default_rel("").as_deref(), Some("mech/a.sc"), "a loop has no top: the first design opens");
    }
    #[test] fn groups_and_json_say_the_kind_in_words() {
        let d = tree(); let c = scan_with(&d, true);
        let g = groups_json(&c);
        let labels: Vec<&str> = g.iter().map(|x| x["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["Assemblies", "Sub-assemblies", "Parts", "Models", "Cannot open", "Exports", "Build outputs"]);
        assert_eq!((g[0]["count"].as_u64(), g[5]["folded"].as_bool(), g[0]["folded"].as_bool()), (Some(2), Some(true), Some(false)));
        let j = entry_json(&c, c.get("mech/arm.sc").unwrap());
        assert_eq!((j["kind"].as_str(), j["icon"].as_str(), j["links"][0]["role"].as_str()), (Some("Sub-assembly"), Some("file-stack"), Some("part")));
        assert_eq!(summary(&c), "2 assemblies · 1 sub-assembly · 2 parts · 1 model · 2 broken");
    }
    /// `BP_SC_CATALOG_ROOT=/path/to/project cargo test catalog_of_a_real_project -- --ignored --nocapture`: the catalog of a real
    /// project, cold and warm, with its counts (the timing the Mech page pays on its first and later looks).
    #[test] #[ignore] fn catalog_of_a_real_project() {
        let Ok(root) = std::env::var("BP_SC_CATALOG_ROOT") else { return };
        let t = std::time::Instant::now(); let c = scan_with(Path::new(&root), false); let cold = t.elapsed();
        let t = std::time::Instant::now(); let _ = scan_with(Path::new(&root), false); let warm = t.elapsed();
        let t = std::time::Instant::now(); let _ = scan(&root); let _ = scan(&root); let cached = t.elapsed(); println!("cached (two looks) {cached:?}");
        let c2 = scan_with(Path::new(&root), true); println!("stale links once hashed: {}", c2.entries.iter().map(|e| e.stale()).sum::<usize>());
        println!("{} files ({}) cold {:?} warm {:?} default {:?}", c.entries.len(), summary(&c), cold, warm, c.default_rel(""));
        for g in groups_json(&c) { println!("  {} {}", g["label"], g["count"]); }
        for e in c.entries.iter().filter(|e| matches!(e.role, Role::Assembly | Role::SubAssembly | Role::Broken)) { println!("  {:<13} {} — {}", e.role.label(), e.rel, e.note()); }
    }
    #[test] fn agents_are_told_what_a_file_is_and_what_the_project_holds() {
        let d = tree(); let root = d.to_string_lossy().into_owned();
        let v = describe(&root, &format!("{root}/mech/bolt.sc")).unwrap();
        assert_eq!((v["role"].as_str(), v["kind"].as_str()), (Some("part"), Some("Part")));
        assert_eq!(v["trail"], json!(["mech/robot.sc", "mech/arm.sc", "mech/bolt.sc"]));
        assert_eq!(describe(&root, "mech/robot.sc").unwrap()["missing"], 1);
        assert!(describe(&root, "mech/nope.sc").is_none() && describe(&root, "mech/notes.md").is_none());
        let b = brief(&root, "");
        assert_eq!((b["default"].as_str(), b["assemblies"].clone(), b["subassemblies"].clone()), (Some("mech/robot.sc"), json!(["mech/jig.sc", "mech/robot.sc"]), json!(["mech/arm.sc"])));
        assert_eq!(b["broken"].as_array().unwrap().len(), 2); assert_eq!((b["parts"].as_u64(), b["build"].as_u64()), (Some(2), Some(1)));
    }
    #[test] fn every_kind_has_an_icon_the_clients_draw() {
        let icons: Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icons.json")).unwrap()).unwrap();
        for r in [Role::Assembly, Role::SubAssembly, Role::Part, Role::Model, Role::Broken, Role::Export, Role::Variant] { assert!(icons.get(r.icon()).is_some(), "{}", r.icon()); }
        assert!(icons.get("circle-x").is_some(), "a missing link's icon");
    }
    #[test] fn a_file_added_or_removed_shows_in_the_next_listing() {
        let d = crate::plat::tmp::dir("sc-fresh"); let root = d.to_string_lossy().into_owned();
        assert!(scan(&root).entries.is_empty());
        design(&d.join("mech/a.sc"), &[], 0);
        assert_eq!(scan(&root).rels(), ["mech/a.sc"], "the new folder and file show at once, not after the cache's time");
        std::fs::remove_file(d.join("mech/a.sc")).unwrap();
        assert!(scan(&root).entries.is_empty());
    }
    #[test] fn bare_json_designs_and_array_links_read() {
        assert_eq!(parse_doc(r#"{"links":[{"path":"a\\b.sc"}],"occurrences":[1,2]}"#).unwrap(), Doc { links: vec![("a/b.sc".into(), String::new())], occurrences: 2 });
        assert!(parse_doc("[]").is_err());
    }
}
