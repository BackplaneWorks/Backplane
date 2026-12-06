//! The Add project folder picker's picture (`shown.folders`, which the client draws): a path field, the folders under it, ".." and an Add or Create row.
//! The session holds only `@proj.open` and `@proj.text` (commands/actions.rs); the rows are made here from the folder on disk. Values are absolute paths
//! (`~` written out), so the request that follows needs no guessing. Pure but for reading that folder, which is kept (`Cache`) so a presentation that changes nothing reads no directory.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The field opens holding "~/", so a whole path pasted or typed into it lands behind that: "~//home/me/board", "~/~/board". A path that
/// starts again after the "~/" is the path meant (as a shell's file prompt reads "//"), not a folder under the home.
fn expand(text: &str, home: &str) -> String {
    if text == "~" { home.to_string() }
    else if let Some(r) = text.strip_prefix("~/") { if r.starts_with('/') || r == "~" || r.starts_with("~/") || crate::plat::fs::is_abs(r) { expand(r, home) } else { format!("{}/{}", home.trim_end_matches('/'), r) } }
    else { text.to_string() }
}
/// What the field holds as the hub reads it. On Windows "\\" separates as "/" does ("D:\\x", "\\\\server\\share" read "D:/x", "//server/share"), and a bare drive "D:" is
/// the drive's root. An empty field is the home folder, but stays empty: the field is the person's to clear (#1230: it was put back as "~/").
fn norm(text: &str, win: bool) -> String {
    let t = if win { text.replace('\\', "/") } else { text.to_string() };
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

/// `roots`: every project's (folder, id).
pub fn folders(drafts: &Value, home: &str, roots: &[(&str, &str)]) -> Value {
    if drafts["@proj.open"].as_str() != Some("1") { return Value::Null }
    static CACHE: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();
    folders_in(CACHE.get_or_init(Default::default), drafts, home, roots)
}
fn folders_in(cache: &Shared, drafts: &Value, home: &str, roots: &[(&str, &str)]) -> Value {
    use crate::commands::clone::{self as cl, view as cv};
    // Clone from git (commands/clone/view.rs): the clone under way, else the repository step; the destination step is drawn below, from the folders
    if !drafts["@proj.job"].as_str().unwrap_or("").is_empty() { return cv::job_step(drafts, home) }
    let clone_mode = drafts["@proj.mode"].as_str() == Some("clone");
    if clone_mode && drafts["@proj.clone"].as_str().unwrap_or("").is_empty() { return cv::repo_step(drafts, home) }
    let mut text = drafts["@proj.text"].as_str().unwrap_or("").to_string();
    // the destination step opened with no folder yet (/project <address>): where it goes by default
    if text.is_empty() { if let Some(r) = cl::parse(drafts["@proj.clone"].as_str().unwrap_or("")) { text = cl::tilde(&cl::default_dest(&cl::default_parent(home), &r, home).to_string_lossy(), home); } }
    // a Git repository's address typed instead of a folder: one row, Clone, which then asks where (the same steps as Clone it here)
    if drafts["@proj.clone"].as_str().unwrap_or("").is_empty() {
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
    let whole = x.trim_end_matches('/'); let whole = if whole.is_empty() { "/" } else { whole };
    let root_id = |p: &str| roots.iter().find(|(r, _)| r.trim_end_matches('/') == p).map(|(_, id)| *id);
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
        else { items.push(json!({"label": format!("Add {}", t(whole)), "action": "proj-add", "value": whole, "kind": "add"})) }
    } else if name_ok(&part) && Path::new(&dir).is_dir() {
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
        if let Some(id) = id { it["project"] = json!(id); }
        items.push(it);
    }
    // `@proj.err`: why the dialog was opened on this folder (/project found it not empty), until the field changes
    let said = drafts["@proj.err"].as_str().unwrap_or("");
    let error = if let Some(w) = blocked { w } else if !Path::new(&dir).is_dir() { format!("{} is not a folder", t(&dir)) } else if let Some(w) = win_err { w } else { said.to_string() };
    let hint = if clone.is_empty() { "Path of a folder, e.g. ~/projects/board, or a Git repository's address to clone it".to_string() } else { "Where to clone it: a folder, and the new folder's name".to_string() };
    // `more`: the folders that match past the rows sent (typing narrows them); `cut`: the folder holds more entries than are read, so there may be others
    let mut out = json!({"mode": if clone.is_empty() { "folder" } else { "clone" }, "tabs": cv::tabs(!clone.is_empty()), "text": text, "hint": hint, "error": error, "items": items, "more": more, "cut": cut});
    if !clone.is_empty() { out["repo"] = cv::dest_header(drafts).0; out["signin"] = cv::signin(drafts); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn open(t: &str) -> Value { json!({"@proj.open": "1", "@proj.text": t}) }
    fn d(tag: &str) -> crate::plat::tmp::TempDir { let p = crate::plat::tmp::dir(&format!("picker-{tag}")); std::fs::create_dir_all(p.join("alpha/inner")).unwrap(); std::fs::create_dir_all(p.join("beta")).unwrap(); std::fs::create_dir_all(p.join(".hidden")).unwrap(); p }
    #[test] fn the_field_can_be_emptied_and_takes_windows_paths() {
        assert_eq!(norm("", false), "~/", "an empty field lists the home folder");
        for (t, want) in [("D:\\", "D:/"), ("D:/", "D:/"), ("D:", "D:/"), ("D:\\work\\board", "D:/work/board"), ("\\\\srv\\share\\x", "//srv/share/x"), ("~\\a", "~/a")] { assert_eq!(norm(t, true), want, "{t}"); }
        assert_eq!(norm("a\\b", false), "a\\b", "a backslash is a name's character off Windows");
        assert_eq!(expand(&norm("D:\\x", true), "C:/Users/me"), "D:/x");
        assert_eq!(expand(&norm("~\\a", true), "C:/Users/me"), "C:/Users/me/a");
        let f = folders_in(&Shared::default(), &json!({"@proj.open": "1", "@proj.text": ""}), "/nonexistent-home", &[]);
        assert_eq!(f["text"], "", "the hub does not put \"~/\" back in a field that was emptied");
    }
    #[test] fn clone_it_here_confirms_the_folder_and_refuses_one_that_holds_something_else() {
        // a repository's address typed where the path goes: one Clone row, in every form people paste
        for (typed, origin) in [("https://github.com/o/Board.git", "github.com/o/Board"), ("git@github.com:o/Board.git", "github.com/o/Board"), ("github.com/o/Board", "github.com/o/Board"), ("~/https://github.com/o/Board.git", "github.com/o/Board"), ("/home/me/work/git@github.com:o/Board.git", "github.com/o/Board"), ("ssh://git@gitlab.example.com/team/sub/r", "gitlab.example.com/team/sub/r")] {
            assert_eq!(repo_typed(typed).as_deref(), Some(origin), "{typed}");
            let f = folders_in(&Shared::default(), &json!({"@proj.open": "1", "@proj.text": typed}), "/h", &[]);
            assert_eq!(f["items"], json!([{"label": format!("Clone {origin}"), "action": "proj-clone", "value": origin, "kind": "add"}]), "{typed}");
        }
        for path in ["~/projects/board", "/srv/x", "./a", "board", "notes.txt/a", "github.com/o", "https://github.com", "a b.com/o/r", "x.com/../etc/r"] { assert_eq!(repo_typed(path), None, "{path}"); }
        let home = d("clone"); let h = home.to_str().unwrap();
        let c = |t: &str| folders(&json!({"@proj.open": "1", "@proj.text": t, "@proj.clone": "github.com/o/r"}), h, &[]);
        let f = c("~/r"); assert_eq!((f["items"][0]["action"].as_str(), f["items"][0]["value"].as_str().unwrap()), (Some("proj-clone-go"), format!("github.com/o/r\u{1f}{h}/r").as_str()));
        assert_eq!((f["repo"]["label"].as_str(), f["mode"].as_str()), (Some("o/r"), Some("clone")), "GitHub's owner/repo");
        assert_eq!(f["items"][1]["kind"], "toggle", "the first thread, on by default"); assert_eq!(f["items"][1]["on"], true);
        let f = c("~/"); assert_eq!(f["items"][0]["value"].as_str().unwrap(), format!("github.com/o/r\u{1f}{h}/r"), "on a folder: the repository's own name in it");
        std::fs::create_dir_all(home.join("empty")).unwrap();
        let f = c("~/empty"); assert_eq!(f["items"][0]["action"], "proj-clone-go", "an empty folder is cloned into");
        let f = c("~/alpha"); assert_eq!((f["items"][0]["kind"].as_str(), f["items"][0]["action"].as_str()), (Some("note"), Some("")), "a folder that is there and is not that repository");
        std::fs::create_dir_all(home.join("beta/.git")).unwrap(); std::fs::write(home.join("beta/.git/config"), "[remote \"origin\"]\n\turl = git@github.com:o/r.git\n").unwrap();
        let f = c("~/beta"); assert_eq!((f["items"][0]["action"].as_str(), f["items"][0]["label"].as_str().unwrap().starts_with("Add ")), (Some("proj-clone-go"), true), "already a clone of it: added as it is");
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test] fn a_listing_is_read_once_until_the_folder_changes_and_links_to_folders_count() {
        let home = d("cache"); let h = home.to_str().unwrap(); let c = Shared::default();
        std::fs::write(home.join("file.txt"), "x").unwrap();
        #[cfg(unix)] std::os::unix::fs::symlink(home.join("beta"), home.join("link")).unwrap();
        let labels = |f: &Value| f["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "dir").map(|i| i["label"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let f = folders_in(&c, &open("~/"), h, &[]); assert_eq!(lock(&c).reads, 1);
        #[cfg(unix)] assert_eq!(labels(&f), ["alpha/", "beta/", "link/"], "a link to a folder is a folder; a file is not");
        for t in ["~/", "~/a", "~/al", "~/.h"] { folders_in(&c, &open(t), h, &[]); }
        assert_eq!(lock(&c).reads, 1, "typing in the same folder reads nothing again");
        std::thread::sleep(std::time::Duration::from_millis(30)); std::fs::create_dir_all(home.join("gamma")).unwrap();
        let f = folders_in(&c, &open("~/"), h, &[]); assert_eq!(lock(&c).reads, 2, "the folder's mtime moved"); assert!(labels(&f).contains(&"gamma/".to_string()));
        for i in 0..KEPT + 4 { let p = home.join(format!("alpha/n{i}")); std::fs::create_dir_all(&p).unwrap(); names(&c, &format!("{}/", p.to_str().unwrap())); }
        assert!(lock(&c).dirs.len() <= KEPT, "the cache stays small");
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test] fn folders_that_are_or_look_like_projects_carry_a_tag() {
        let home = d("tags"); let h = home.to_str().unwrap(); let c = Shared::default();
        std::fs::create_dir_all(home.join("alpha/.git")).unwrap(); std::fs::write(home.join("alpha/board.kicad_pro"), "{}").unwrap();
        std::fs::create_dir_all(home.join("beta/.git")).unwrap(); std::fs::create_dir_all(home.join("gamma")).unwrap(); std::fs::create_dir_all(home.join("mine")).unwrap();
        let f = folders_in(&c, &open("~/"), h, &[(&format!("{h}/mine/"), "p9")]);
        let tags: Vec<(&str, Option<&str>)> = f["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "dir").map(|i| (i["label"].as_str().unwrap(), i["tag"].as_str())).collect();
        assert_eq!(tags, [("alpha/", Some("KiCad")), ("beta/", Some("git")), ("gamma/", None), ("mine/", Some("project"))]);
        let mine = f["items"].as_array().unwrap().iter().find(|i| i["label"] == "mine/").unwrap(); assert_eq!((mine["project"].as_str(), mine["action"].as_str()), (Some("p9"), Some("proj-cd")), "its project's id, for the client to open; an older client goes in");
        assert!(f["items"].as_array().unwrap().iter().filter(|i| i["label"] != "mine/").all(|i| i.get("project").is_none()));
        assert!(f["items"][0].get("tag").is_none() && f["items"][0]["kind"] == "add", "the other rows are as they were");
        assert_eq!(look(&format!("{h}/nope")), "");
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
    #[test] fn closed_is_null_and_open_lists_folders_with_add_and_up() {
        assert!(folders(&json!({}), "/h", &[]).is_null());
        let home = d("list"); let h = home.to_str().unwrap();
        let f = folders(&open("~/"), h, &[]);
        let labels: Vec<&str> = f["items"].as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap()).collect();
        assert_eq!(labels[0], "Add ~", "paths under the home read \"~/\""); assert_eq!(&labels[1..], ["..", "alpha/", "beta/"], "hidden folders are not listed");
        let alpha = &f["items"][2]; assert_eq!((alpha["action"].as_str(), alpha["value"].as_str().unwrap(), alpha["field"].as_str()), (Some("proj-cd"), format!("{h}/alpha/").as_str(), Some("~/alpha/")));
        let f = folders(&open("~/alpha/"), h, &[]); assert_eq!((f["items"][0]["label"].as_str(), f["items"][1]["field"].as_str()), (Some("Add ~/alpha"), Some("~/")), "the Add row and \"..\" in the \"~/\" form");
        assert_eq!(f["more"], 0);
        assert_eq!(tilde("/h/x", "/h"), "~/x"); assert_eq!(tilde("/h", "/h/"), "~"); assert_eq!(tilde("/hx/y", "/h"), "/hx/y", "only the home itself"); assert_eq!(tilde("/a", ""), "/a");
    }
    #[test] fn a_typed_name_filters_and_a_new_one_can_be_created_or_a_project_is_noted() {
        let home = d("typed"); let h = home.to_str().unwrap();
        let f = folders(&open("~/al"), h, &[]); let items = f["items"].as_array().unwrap();
        assert_eq!(items[0]["action"], "proj-new"); assert_eq!(items[0]["value"], format!("{h}/al")); assert_eq!(items[0]["label"], "Create ~/al"); assert!(items.iter().any(|i| i["label"] == "alpha/") && !items.iter().any(|i| i["label"] == "beta/"));
        let f = folders(&open("~/alpha"), h, &[(&format!("{h}/alpha"), "p1")]); assert_eq!(f["items"][0]["action"], ""); assert!(f["items"][0]["label"].as_str().unwrap().contains("already"));
        let f = folders(&open("~/nope/x"), h, &[]); assert!(f["error"].as_str().unwrap().contains("not a folder")); assert!(f["items"].as_array().unwrap().iter().all(|i| i["action"] != "proj-add" && i["action"] != "proj-new"));
    }
    #[test] fn a_whole_path_pasted_behind_the_fields_own_tilde_is_the_path_meant() {
        let home = d("pasted"); let h = home.to_str().unwrap();
        // a path typed into the field is read with "/" on Windows (`norm`, #1230: "C:\\x" is "C:/x"), the form project.add shows a folder in; the home is not typed
        let typed = norm(h, cfg!(windows));
        let f = folders(&open(&format!("~/{h}/alpha")), h, &[]);
        assert_eq!(f["error"], ""); assert_eq!((f["items"][0]["action"].as_str(), f["items"][0]["value"].as_str().unwrap()), (Some("proj-add"), format!("{typed}/alpha").as_str()), "\"~//abs/path\" is /abs/path");
        let f = folders(&open("~/~/beta"), h, &[]); assert_eq!(f["items"][0]["value"], format!("{h}/beta"), "and a second ~/ is the home once");
        let f = folders(&open(&format!("~/{h}/new-board")), h, &[]); assert_eq!((f["items"][0]["action"].as_str(), f["items"][0]["value"].as_str().unwrap()), (Some("proj-new"), format!("{typed}/new-board").as_str()));
        assert_eq!(expand("~/x", "/h"), "/h/x"); assert_eq!(expand("~//x", "/h"), "/x"); assert_eq!(expand("~", "/h"), "/h");
    }
    #[test] fn a_folder_made_since_the_listing_is_seen_at_once_and_past_200_rows_are_counted() {
        let home = d("made"); let h = home.to_str().unwrap(); let c = Shared::default();
        folders_in(&c, &open("~/"), h, &[]); assert_eq!(lock(&c).reads, 1);
        // the listing is still within its time and the clock may not move the mtime: a folder named in the field that the listing lacks is read again
        std::fs::create_dir_all(home.join("fresh")).unwrap(); lock(&c).dirs.get_mut(&format!("{h}/")).unwrap().mtime = std::fs::metadata(&home).unwrap().modified().ok();
        let f = folders_in(&c, &open("~/fresh"), h, &[]); assert!(f["items"].as_array().unwrap().iter().any(|i| i["label"] == "fresh/"), "{f}");
        folders_in(&c, &open("~/zz"), h, &[]); let n = lock(&c).reads; folders_in(&c, &open("~/zzz"), h, &[]); assert_eq!(lock(&c).reads, n, "a name that is not a folder reads nothing");
        for i in 0..230 { std::fs::create_dir_all(home.join(format!("many/d{i:03}"))).unwrap(); }
        let f = folders_in(&c, &open("~/many/"), h, &[]); assert_eq!((f["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "dir").count(), f["more"].as_u64()), (200, Some(30)));
        let f = folders_in(&c, &open("~/many/d22"), h, &[]); assert_eq!(f["more"], 0);
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test] fn a_huge_folder_is_read_up_to_a_cap_and_its_cut_listing_is_not_read_again_for_a_name_past_it() {
        let home = d("huge"); let h = home.to_str().unwrap(); let c = Shared::default();
        for i in 0..40 { std::fs::create_dir_all(home.join(format!("big/d{i:02}"))).unwrap(); }
        let (got, cut) = read_names(&format!("{h}/big/"), 25); assert!(cut && got.len() == 25, "the read stops at its cap"); assert!(!read_names(&format!("{h}/big/"), 40).1 && !read_names(&format!("{h}/nope/"), 5).1);
        // a cut listing lacks names by its nature: a name typed that is a folder past the cut must not throw the listing away on every presentation
        let dir = format!("{h}/big/"); names(&c, &dir); { let mut g = lock(&c); let l = g.dirs.get_mut(&dir).unwrap(); l.cut = true; l.names = std::sync::Arc::new(vec![]); }
        let f = folders_in(&c, &open("~/big/d07"), h, &[]); assert_eq!(lock(&c).reads, 1, "{f}"); assert_eq!((f["items"][0]["action"].as_str(), f["cut"].as_bool()), (Some("proj-add"), Some(true)), "the name typed in full still gets its Add row");
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test] fn names_that_are_not_ascii_filter_without_case_and_links_that_loop_are_no_folders() {
        let home = d("names"); let h = home.to_str().unwrap(); let c = Shared::default();
        for n in ["Écran", "基板", "ÉTÉ"] { std::fs::create_dir_all(home.join(n)).unwrap(); }
        #[cfg(unix)] { std::os::unix::fs::symlink(home.join("loop"), home.join("loop")).unwrap(); std::os::unix::fs::symlink(home.join("gone"), home.join("dangling")).unwrap(); }
        let labels = |t: &str| folders_in(&c, &open(t), h, &[])["items"].as_array().unwrap().iter().filter(|i| i["kind"] == "dir").map(|i| i["label"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(labels("~/"), ["alpha/", "beta/", "Écran/", "ÉTÉ/", "基板/"]); assert_eq!(labels("~/é"), ["Écran/", "ÉTÉ/"]); assert_eq!(labels("~/基"), ["基板/"]);
        // a folder that cannot be read lists nothing and is no error
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let p = home.join("beta"); std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
            let f = folders_in(&c, &open("~/beta/"), h, &[]); assert_eq!(f["error"], ""); assert!(f["items"].as_array().unwrap().iter().all(|i| i["kind"] != "dir"));
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test] fn up_stops_at_the_root_and_names_are_checked() {
        assert_eq!(parent("/a/b/"), "/a/"); assert_eq!(parent("/a/"), "/"); assert_eq!(parent("/"), "/");
        assert!(name_ok("x") && !name_ok("..") && !name_ok("a/b") && !name_ok(""));
        let home = d("winres"); let h = home.to_str().unwrap(); let c = Shared::default();
        let f = folders_in(&c, &open("~/aux"), h, &[]);
        assert!(f["error"].as_str().unwrap_or("").contains("AUX") && f["error"].as_str().unwrap_or("").contains("Windows"), "{f}");
        assert!(f["items"].as_array().unwrap().iter().all(|i| i["action"] != "proj-new"), "no Create row for reserved name: {f}");
        let f = folders_in(&c, &open("~/auxiliary"), h, &[]);
        assert_eq!(f["error"], "");
        assert!(f["items"].as_array().unwrap().iter().any(|i| i["action"] == "proj-new"), "valid name gets Create row: {f}");
        let _ = std::fs::remove_dir_all(&home);
    }
}
