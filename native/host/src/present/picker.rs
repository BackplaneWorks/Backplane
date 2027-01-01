//! The Add project folder picker's picture (`shown.folders`, which the client draws): a path field, the folders under it, ".." and an Add or Create row.
//! The session holds only `@proj.open` and `@proj.text` (commands/actions.rs); the rows are made here from the folder on disk. Values are absolute paths
//! (`~` written out), so the request that follows needs no guessing. Pure but for reading that folder, which is kept (`Cache`) so a presentation that changes nothing reads no directory.
use serde_json::{json, Value};
use std::path::Path;

/// The field opens holding "~/", so a whole path pasted or typed into it lands behind that: "~//home/me/board", "~/~/board". A path that
/// starts again after the "~/" is the path meant (as a shell's file prompt reads "//"), not a folder under the home.
fn expand(text: &str, home: &str) -> String {
    if text == "~" { home.to_string() }
    else if let Some(r) = text.strip_prefix("~/") { if r.starts_with('/') || r == "~" || r.starts_with("~/") || crate::plat::fs::is_abs(r) { expand(r, home) } else { format!("{}/{}", home.trim_end_matches('/'), r) } }
    else { text.to_string() }
}
/// What the field holds as the hub reads it. On Windows "\\" separates as "/" does ("D:\\x", "\\\\server\\share" read "D:/x", "//server/share"),
/// Explorer's "Copy as path" quotes are dropped (also when pasted behind the field's initial "~/"), and a bare drive "D:" is
/// the drive's root. An empty field is the home folder, but stays empty: the field is the person's to clear (#1230: it was put back as "~/").
fn norm(text: &str, win: bool) -> String {
    let raw = if win {
        if let Some(r) = text.strip_prefix("~/") {
            let u = crate::commands::fs::slashed(r);
            if u != r { u } else { text.to_string() }
        } else {
            crate::commands::fs::slashed(text)
        }
    } else {
        text.to_string()
    };
    let t = if win { raw.replace('\\', "/") } else { raw };
    let b = t.as_bytes();
    if t.is_empty() { "~/".to_string() } else if win && b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' { format!("{t}/") } else { t }
}
/// (the folder being typed in, the part of a name typed so far): "~/pro" is ("<home>/", "pro"); "~/proj/" is ("<home>/proj/", "").
fn split(expanded: &str) -> (String, String) {
    if expanded.ends_with('/') { return (expanded.to_string(), String::new()) }
    match expanded.rfind('/') { Some(i) => (expanded[..=i].to_string(), expanded[i + 1..].to_string()), None => ("/".to_string(), expanded.to_string()) }
}
fn parent(dir: &str) -> String {
    let t = dir.trim_end_matches('/');
    match t.rfind('/') { Some(0) | None => "/".to_string(), Some(i) => format!("{}/", &t[..i]) }
}
fn whole_path(x: &str, win: bool) -> String {
    let s = if win { x.replace('\\', "/") } else { x.to_string() };
    let t = s.trim_end_matches('/');
    let b = t.as_bytes();
    if t.is_empty() { "/".to_string() }
    else if win && b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' { format!("{t}/") }
    else { t.to_string() }
}
/// A path as the person reads it: under the home it is written "~/..." (the field and the labels; the values stay absolute).
fn tilde(p: &str, home: &str) -> String {
    let h = home.trim_end_matches('/');
    if h.is_empty() { return p.to_string() }
    if p == h { "~".to_string() } else if let Some(r) = p.strip_prefix(h).filter(|r| r.starts_with('/')) { format!("~{r}") } else { p.to_string() }
}
fn name_ok(n: &str) -> bool { !n.is_empty() && n != "." && n != ".." && !n.contains('/') && !n.contains('\0') }

/// One folder's sub-folders as last read: every name with its lower-case form (hidden ones too, sorted by that form), the folder's mtime then,
/// whether the read stopped at `READ_MAX`, and the tags found so far.
struct Listing { mtime: Option<std::time::SystemTime>, at: std::time::Instant, names: Names, cut: bool, tags: std::collections::HashMap<String, &'static str> }
type Names = std::sync::Arc<Vec<(String, String)>>;
/// The listings kept between presentations (the picker is drawn again on every one while it is open): a folder is read from disk once, then
/// again only when its mtime moved or `TTL` passed (a `.git` made inside a child does not move the parent's mtime). Asking costs one stat.
/// The lock is held only to look up and to put: every read of the disk (the stat, the listing, the tags) happens outside it, so a slow folder
/// stalls only the presentation that asked for it.
#[derive(Default)]
pub struct Cache { dirs: std::collections::HashMap<String, Listing>, #[cfg(test)] reads: usize }
type Shared = std::sync::Mutex<Cache>;
fn lock(c: &Shared) -> std::sync::MutexGuard<'_, Cache> { c.lock().unwrap_or_else(|e| e.into_inner()) }
const TTL: std::time::Duration = std::time::Duration::from_secs(20);
const KEPT: usize = 16;
/// How many of a child's entries are looked at for its tag.
const PEEK: usize = 256;
/// How many of a folder's entries are looked at for its listing: past it the listing is `cut` (a folder of 100 000 files costs no more than
/// this on any read; a name typed in full still gets its Add row, which asks the disk for that one name).
const READ_MAX: usize = 20_000;
/// The sub-folders of `dir` (ending in "/"), and whether the listing was cut.
fn names(c: &Shared, dir: &str) -> (Names, bool) {
    let mtime = std::fs::metadata(dir).and_then(|m| m.modified()).ok();
    if let Some(l) = lock(c).dirs.get(dir).filter(|l| l.mtime == mtime && l.at.elapsed() < TTL) { return (l.names.clone(), l.cut) }
    let (read, cut) = read_names(dir, READ_MAX); let read: Names = std::sync::Arc::new(read);
    let mut g = lock(c);
    if g.dirs.len() >= KEPT && !g.dirs.contains_key(dir) { if let Some(old) = g.dirs.iter().min_by_key(|(_, l)| l.at).map(|(k, _)| k.clone()) { g.dirs.remove(&old); } }
    #[cfg(test)] { g.reads += 1; }
    g.dirs.insert(dir.to_string(), Listing { mtime, at: std::time::Instant::now(), names: read.clone(), cut, tags: Default::default() });
    (read, cut)
}
/// Forget `dir`'s listing when `name` is a folder in it that the listing lacks (made just now, as Create does: a folder whose mtime has a
/// coarse clock may not have moved), so it is read again. A cut listing lacks names by its nature and is left alone.
fn check(c: &Shared, dir: &str, name: &str) {
    if !name_ok(name) || !lock(c).dirs.get(dir).map_or(false, |l| !l.cut && !l.names.iter().any(|(_, n)| n == name)) { return }
    if Path::new(&format!("{dir}{name}")).is_dir() { lock(c).dirs.remove(dir); }
}
/// What each child in `shown` of `dir` looks like: "KiCad", "git" or "". Those not known yet are looked at (outside the lock) and kept with the listing.
fn tags(c: &Shared, dir: &str, shown: &[&str]) -> Vec<&'static str> {
    let mut out: Vec<Option<&'static str>> = { let g = lock(c); let l = g.dirs.get(dir); shown.iter().map(|n| l.and_then(|l| l.tags.get(*n).copied())).collect() };
    let found: Vec<(usize, &'static str)> = out.iter().enumerate().filter(|(_, t)| t.is_none()).map(|(i, _)| {
        let child = format!("{dir}{}", shown[i]);
        let tag = if crate::plat::privacy_guarded(&child) || crate::plat::tcc_protected_dir(Path::new(&child)) { "" } else { look(&child) };
        (i, tag)
    }).collect();
    if !found.is_empty() {
        let mut g = lock(c);
        for (i, t) in &found { out[*i] = Some(t); if let Some(l) = g.dirs.get_mut(dir) { l.tags.insert(shown[*i].to_string(), t); } }
    }
    out.into_iter().map(|t| t.unwrap_or("")).collect()
}
/// The folders among the first `max` entries of `dir`, and whether it holds more entries than that: the entry's own type says it (no stat),
/// and only a link is followed (one stat: a link that loops or leads nowhere is no folder).
fn read_names(dir: &str, max: usize) -> (Vec<(String, String)>, bool) {
    let Ok(mut rd) = std::fs::read_dir(dir) else { return (vec![], false) };
    let mut names: Vec<(String, String)> = rd.by_ref().take(max).filter_map(|e| e.ok()).filter(|e| match e.file_type() { Ok(t) if t.is_dir() => true, Ok(t) if t.is_symlink() => e.path().is_dir(), _ => false })
        .filter_map(|e| e.file_name().into_string().ok()).map(|n| (n.to_lowercase(), n)).collect();
    let cut = rd.next().is_some();
    names.sort(); (names, cut)
}
/// A folder that looks like a project: it holds a KiCad project ("KiCad") or a repository ("git"). One read of it, its first `PEEK` entries.
fn look(path: &str) -> &'static str {
    let mut git = false;
    for e in std::fs::read_dir(path).into_iter().flatten().filter_map(|e| e.ok()).take(PEEK) {
        let n = e.file_name(); let n = n.to_string_lossy();
        if n.ends_with(".kicad_pro") { return "KiCad" }
        if n == ".git" { git = true }
    }
    if git { "git" } else { "" }
}
/// How many rows of folders are sent; the rest are counted (`more`).
const ROWS: usize = 200;
/// The names shown for what is typed: those that start with it (case aside), hidden ones only once a dot is typed; at most `ROWS`, and how many match in all.
fn shown<'a>(names: &'a [(String, String)], part: &str) -> (Vec<&'a str>, usize) {
    let p = part.to_lowercase();
    let mut all = names.iter().filter(|(low, n)| (part.starts_with('.') || !n.starts_with('.')) && low.starts_with(&p));
    let out: Vec<&str> = all.by_ref().take(ROWS).map(|(_, n)| n.as_str()).collect();
    let n = out.len() + all.count(); (out, n)
}

/// The Git repository typed where a folder's path goes (`https://github.com/o/r.git`, `git@github.com:o/r`, `github.com/o/r`), as the
/// remote `project.clone` takes (`host/path`); None for a path or anything else.
pub fn repo_typed(text: &str) -> Option<String> {
    let t = text.trim();
    // pasted after the folder already in the field (`~/`, a folder gone into): the address starts where its scheme does
    let t = match ["https://", "http://", "ssh://", "git://", "git@"].iter().filter_map(|m| t.find(m)).min() { Some(i) if i > 0 && t[..i].ends_with('/') => &t[i..], _ => t };
    if t.is_empty() || t.chars().any(char::is_whitespace) || t.contains("..") || t.starts_with(['~', '/', '.', '-']) { return None }
    let url = ["http://", "https://", "ssh://", "git://"].iter().any(|s| t.starts_with(s)) || (t.contains('@') && t.contains(':') && !t.contains("://"));
    // a bare `host.tld/owner/repo`: the first part is a host name with a dot, and there are an owner and a repository after it
    let bare = !url && !t.contains(':') && t.split('/').next().is_some_and(|h| h.contains('.') && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')) && t.trim_end_matches('/').split('/').count() >= 3;
    let o = crate::mirror::normalize_origin(&if bare { format!("https://{t}") } else if url { t.to_string() } else { return None });
    (o.split('/').count() >= 3 && !o.contains("..")).then_some(o)
}

// Preserve the first project for duplicate paths and the original order for
// Windows file identity checks. An exact match always takes precedence.
fn root_lookup<'a>(roots: &[(&str, &'a str)], win: bool, normalize: impl Fn(&str, bool) -> String)
    -> impl Fn(&str) -> Option<&'a str> {
    let mut exact = std::collections::HashMap::with_capacity(roots.len());
    let mut ordered = Vec::new();
    for &(root, id) in roots {
        let path = normalize(root, win);
        if win { ordered.push((path.clone(), id)); }
        exact.entry(path).or_insert(id);
    }
    move |p| exact.get(p).copied().or_else(|| ordered.iter().find(|(r, _)|
        crate::files::fm::same_case(r, p) && crate::files::fm::same_file_id(Path::new(r), Path::new(p))
    ).map(|(_, id)| *id))
}

/// `roots`: every project's (folder, id).
pub fn folders(drafts: &Value, home: &str, roots: &[(&str, &str)]) -> Value {
    if drafts["@proj.open"].as_str() != Some("1") { return Value::Null }
    static CACHE: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();
    folders_in(CACHE.get_or_init(Default::default), drafts, home, roots)
}
fn folders_in(cache: &Shared, drafts: &Value, home: &str, roots: &[(&str, &str)]) -> Value {
    use crate::commands::clone::{self as cl, view as cv};
    let home_n = if cfg!(windows) { home.replace('\\', "/") } else { home.to_string() };
    let home = home_n.as_str();
    // Clone from git (commands/clone/view.rs): the clone under way, else the repository step; the destination step is drawn below, from the folders
    let moving = drafts["@proj.move"].as_str().unwrap_or("");
    if moving.is_empty() && !drafts["@proj.job"].as_str().unwrap_or("").is_empty() { return cv::job_step(drafts, home) }
    let clone_mode = drafts["@proj.mode"].as_str() == Some("clone");
    if clone_mode && drafts["@proj.clone"].as_str().unwrap_or("").is_empty() { return cv::repo_step(drafts, home) }
    let mut text = drafts["@proj.text"].as_str().unwrap_or("").to_string();
    // the destination step opened with no folder yet (/project <address>): where it goes by default
    if text.is_empty() { if let Some(r) = cl::parse(drafts["@proj.clone"].as_str().unwrap_or("")) { text = cl::tilde(&cl::default_dest(&cl::default_parent(home), &r, home).to_string_lossy(), home); } }
    // a Git repository's address typed instead of a folder: one row, Clone, which then asks where (the same steps as Clone it here)
    if moving.is_empty() && drafts["@proj.clone"].as_str().unwrap_or("").is_empty() {
        if let Some(origin) = repo_typed(&text) {
            return json!({"mode": "folder", "tabs": cv::tabs(false), "text": text, "hint": "Clones the repository and adds it as a project", "error": "", "more": 0, "cut": false,
                "items": [{"label": format!("Clone {origin}"), "action": "proj-clone", "value": origin, "kind": "add"}]});
        }
    }
    let x = expand(&norm(&text, cfg!(windows)), home);
    let (dir, part) = split(&x);
    check(cache, &dir, &part);
    let (all, cut) = names(cache, &dir);
    // macOS's privacy settings refuse this folder: it is said, and nothing is offered to add or make there (a refused folder reads as empty)
    let blocked = if all.is_empty() { crate::plat::privacy_block(&dir) } else { None };
    if blocked.is_some() { lock(cache).dirs.remove(&dir); } // read again next time: the person may allow it in System Settings meanwhile
    let (names, total) = shown(&all, &part);
    let t = |p: &str| tilde(p, home);
    let more = total - names.len();
    let mut items: Vec<Value> = vec![];
    let whole = whole_path(&x, cfg!(windows));
    let whole = whole.as_str();
    let root_id = root_lookup(roots, cfg!(windows), whole_path);
    let is_root = |p: &str| root_id(p).is_some();
    // Clone it here (the machine picker: `@proj.clone` holds the remote): the folder is confirmed first; a folder that is there is taken only when it
    // is that repository (it is added as it is), never cloned into
    let clone = drafts["@proj.clone"].as_str().unwrap_or("");
    let mut win_err: Option<String> = None;
    if blocked.is_some() {
    } else if !clone.is_empty() {
        // the folder typed, or (the field on a folder: "~/x/") the repository's own name in it; a folder that holds something is refused,
        // unless it is this repository's clone already (added as it is)
        let repo = cl::parse(clone);
        let (shown, origin, rname) = repo.as_ref().map(|r| (cl::shown(r), r.origin.clone(), r.name.clone())).unwrap_or_else(|| (clone.to_string(), clone.to_string(), String::new()));
        let name = if part.is_empty() { rname } else { part.clone() };
        if cl::name_ok(&name) && Path::new(&dir).is_dir() {
            let target = format!("{dir}{name}");
            match cl::dest_state(Path::new(&target), &origin, home) {
                cl::Dest::Busy(why) => items.push(json!({"label": why, "action": "", "value": "", "kind": "note", "tone": "bad"})),
                cl::Dest::Same => items.push(json!({"label": format!("Add {} (already a clone of {shown})", t(&target)), "action": "proj-clone-go", "value": format!("{clone}\u{1f}{target}"), "kind": "add"})),
                _ => match crate::files::fm::check_win_name(&name) {
                    Ok(()) => items.push(json!({"label": format!("Clone {shown} into {}", t(&target)), "action": "proj-clone-go", "value": format!("{clone}\u{1f}{target}"), "kind": "add"})),
                    Err(e) => win_err = Some(e),
                },
            }
        }
        items.push(cv::dest_header(drafts).1);
    } else if Path::new(whole).is_dir() {
        if is_root(whole) { items.push(json!({"label": format!("{} is a project already", t(whole)), "action": "", "value": "", "kind": "note"})) }
        else if !moving.is_empty() {
            let value = json!({"project":moving, "path":whole}).to_string();
            items.push(json!({"label":"Use this folder", "action":"proj-relocate", "value":value, "kind":"add"}));
        }
        else { items.push(json!({"label": format!("Add {}", t(whole)), "action": "proj-add", "value": whole, "kind": "add"})) }
    } else if moving.is_empty() && name_ok(&part) && Path::new(&dir).is_dir() {
        match crate::files::fm::check_win_name(&part) {
            Ok(()) => items.push(json!({"label": format!("Create {}", t(&format!("{dir}{part}"))), "action": "proj-new", "value": format!("{dir}{part}"), "kind": "add"})),
            Err(e) => win_err = Some(e),
        }
    }
    // `field`: what the path field shows on going into the row (the "~/" form); `tag`: a folder that is a project here already, or looks like
    // one (older clients draw the rows without either)
    if dir != "/" { let up = parent(&dir); items.push(json!({"label": "..", "action": "proj-cd", "field": t(&up), "value": up, "kind": "up"})) }
    // a folder that is a project already carries that project's id: the client opens its page instead of going in (Tab still goes in)
    let looks = tags(cache, &dir, &names);
    for (n, look) in names.iter().zip(looks) {
        let id = root_id(&format!("{dir}{n}"));
        let tag = if id.is_some() { "project" } else { look };
        let v = format!("{dir}{n}/");
        let mut it = json!({"label": format!("{n}/"), "action": "proj-cd", "field": t(&v), "value": v, "kind": "dir"});
        if !tag.is_empty() { it["tag"] = json!(tag); }
        if let Some(id) = id.filter(|_| moving.is_empty()) { it["project"] = json!(id); }
        items.push(it);
    }
    // `@proj.err`: why the dialog was opened on this folder (/project found it not empty), until the field changes
    let said = drafts["@proj.err"].as_str().unwrap_or("");
    let error = if let Some(w) = blocked { w } else if !Path::new(&dir).is_dir() { format!("{} is not a folder", t(&dir)) } else if let Some(w) = win_err { w } else { said.to_string() };
    let hint = if clone.is_empty() { "Path of a folder, e.g. ~/projects/board, or a Git repository's address to clone it".to_string() } else { "Where to clone it: a folder, and the new folder's name".to_string() };
    // `more`: the folders that match past the rows sent (typing narrows them); `cut`: the folder holds more entries than are read, so there may be others
    let mut out = json!({"mode": if clone.is_empty() { "folder" } else { "clone" }, "tabs": cv::tabs(!clone.is_empty()), "text": text, "hint": hint, "error": error, "items": items, "more": more, "cut": cut});
    if !moving.is_empty() {
        out["tabs"] = json!([]);
        out["mode"] = json!("move");
        out["hint"] = json!("Change folder");
    }
    if !clone.is_empty() { out["repo"] = cv::dest_header(drafts).0; out["signin"] = cv::signin(drafts); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_roots_are_normalized_once_for_all_rows() {
        let calls = std::cell::Cell::new(0);
        let roots = [("/a/", "first"), ("/a", "second"), ("/b", "other")];
        let lookup = root_lookup(&roots, false, |r, win| {
            calls.set(calls.get() + 1);
            whole_path(r, win)
        });
        for _ in 0..ROWS { assert_eq!(lookup("/missing"), None); }
        assert_eq!(lookup("/a"), Some("first"));
        assert_eq!(lookup("/b"), Some("other"));
        assert_eq!(calls.get(), roots.len());
        let win = root_lookup(&[(r"C:\boards\X", "win")], true, whole_path);
        assert_eq!(win("C:/boards/X"), Some("win"));
    }
    #[test] fn r153_move_selects_existing_folder_without_adding_or_cloning() {
        let root = d("move");
        let home = root.to_str().unwrap();
        let mut drafts = open("~/alpha/");
        drafts["@proj.move"] = json!("p7");
        let f = folders(&drafts, home, &[]);
        assert_eq!(f["tabs"], json!([]));
        let add = &f["items"][0];
        assert_eq!(add["action"], "proj-relocate");
        let target: Value = serde_json::from_str(add["value"].as_str().unwrap()).unwrap();
        assert_eq!(target["project"], "p7");
        assert_eq!(std::path::Path::new(target["path"].as_str().unwrap()), root.join("alpha"));
        drafts["@proj.text"] = json!("~/absent");
        assert!(!folders(&drafts, home, &[])["items"].as_array().unwrap().iter().any(|i| i["kind"] == "add"));
    }

    fn open(t: &str) -> Value { json!({"@proj.open": "1", "@proj.text": t}) }
    fn d(tag: &str) -> crate::plat::tmp::TempDir { let p = crate::plat::tmp::dir(&format!("picker-{tag}")); std::fs::create_dir_all(p.join("alpha/inner")).unwrap(); std::fs::create_dir_all(p.join("beta")).unwrap(); std::fs::create_dir_all(p.join(".hidden")).unwrap(); p }
    #[test] fn clone_it_here_confirms_the_folder_and_refuses_one_that_holds_something_else() {
        // a repository's address typed where the path goes: one Clone row, in every form people paste
        for (typed, origin) in [("https://github.com/o/Board.git", "github.com/o/Board"), ("git@github.com:o/Board.git", "github.com/o/Board"), ("github.com/o/Board", "github.com/o/Board"), ("~/https://github.com/o/Board.git", "github.com/o/Board"), ("/home/me/work/git@github.com:o/Board.git", "github.com/o/Board"), ("ssh://git@gitlab.example.com/team/sub/r", "gitlab.example.com/team/sub/r")] {
            assert_eq!(repo_typed(typed).as_deref(), Some(origin), "{typed}");
            let f = folders_in(&Shared::default(), &json!({"@proj.open": "1", "@proj.text": typed}), "/h", &[]);
            assert_eq!(f["items"], json!([{"label": format!("Clone {origin}"), "action": "proj-clone", "value": origin, "kind": "add"}]), "{typed}");
        }
        for path in ["~/projects/board", "/srv/x", "./a", "board", "notes.txt/a", "github.com/o", "https://github.com", "a b.com/o/r", "x.com/../etc/r"] { assert_eq!(repo_typed(path), None, "{path}"); }
        let home = d("clone"); let h = home.to_str().unwrap(); let h_shown = h.replace('\\', "/");
        let c = |t: &str| folders(&json!({"@proj.open": "1", "@proj.text": t, "@proj.clone": "github.com/o/r"}), h, &[]);
        let f = c("~/r");
        let v = f["items"][0]["value"].as_str().unwrap();
        assert!(!v.contains('\\'), "one separator throughout: {v}");
        assert_eq!((f["items"][0]["action"].as_str(), v), (Some("proj-clone-go"), format!("github.com/o/r\u{1f}{h_shown}/r").as_str()));
        assert_eq!((f["repo"]["label"].as_str(), f["mode"].as_str()), (Some("o/r"), Some("clone")), "GitHub's owner/repo");
        assert_eq!(f["items"][1]["kind"], "toggle", "the first thread, on by default"); assert_eq!(f["items"][1]["on"], true);
        let f = c("~/"); assert_eq!(f["items"][0]["value"].as_str().unwrap(), format!("github.com/o/r\u{1f}{h_shown}/r"), "on a folder: the repository's own name in it");
        std::fs::create_dir_all(home.join("empty")).unwrap();
        let f = c("~/empty"); assert_eq!(f["items"][0]["action"], "proj-clone-go", "an empty folder is cloned into");
        let f = c("~/alpha"); assert_eq!((f["items"][0]["kind"].as_str(), f["items"][0]["action"].as_str()), (Some("note"), Some("")), "a folder that is there and is not that repository");
        std::fs::create_dir_all(home.join("beta/.git")).unwrap(); std::fs::write(home.join("beta/.git/config"), "[remote \"origin\"]\n\turl = git@github.com:o/r.git\n").unwrap();
        let f = c("~/beta"); assert_eq!((f["items"][0]["action"].as_str(), f["items"][0]["label"].as_str().unwrap().starts_with("Add ")), (Some("proj-clone-go"), true), "already a clone of it: added as it is");
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test] fn picker_never_peeks_into_macos_tcc_protected_dirs() {
        let home = d("tcc"); let h = home.to_str().unwrap(); let c = Shared::default();
        std::fs::create_dir_all(home.join("Library/Application Support/AddressBook")).unwrap();
        std::fs::write(home.join("Library/board.kicad_pro"), "{}").unwrap();
        std::fs::create_dir_all(home.join("Photos Library.photoslibrary/.git")).unwrap();
        std::fs::write(home.join("Photos Library.photoslibrary/board.kicad_pro"), "{}").unwrap();
        std::fs::create_dir_all(home.join("AddressBook/.git")).unwrap();
        let f = folders_in(&c, &open("~/"), h, &[]);
        let items = f["items"].as_array().unwrap();
        for name in ["Library/", "Photos Library.photoslibrary/", "AddressBook/"] {
            let row = items.iter().find(|i| i["label"] == name).unwrap_or_else(|| panic!("missing {name}: {f}"));
            assert!(row.get("tag").is_none(), "must not peek/tag TCC-protected dir {name}: {row}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test] fn picker_norm_unquotes_windows_explorer_paths() {
        for (typed, want) in [
            (r#""D:\work\plain""#, "D:/work/plain"),
            (r#" "D:\work\plain" "#, "D:/work/plain"),
            (r#"~/"D:\work\plain""#, "D:/work/plain"),
            (r#"~/D:\work\plain"#, "D:/work/plain"),
            (r#""\\srv\share""#, "//srv/share"),
            (r#"~/"\\srv\share""#, "//srv/share"),
            ("D:", "D:/"),
            ("", "~/"),
            ("~/sub", "~/sub"),
            (r#""notes""#, r#""notes""#),
        ] {
            assert_eq!(norm(typed, true), want, "{typed}");
        }
        assert_eq!(norm(r#""D:\work\plain""#, false), r#""D:\work\plain""#);
        assert_eq!(whole_path("D:/", true), "D:/");
        assert_eq!(whole_path("D:/work/", true), "D:/work");
        assert_eq!(whole_path(r"C:\Users\Alex/Board", true), "C:/Users/Alex/Board");
        assert_eq!(whole_path(r"D:\", true), "D:/");
        assert_eq!(whole_path("/", false), "/");
        assert_eq!(whole_path("/tmp/a/", false), "/tmp/a");
    }
}
