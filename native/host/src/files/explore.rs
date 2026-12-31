//! The side explorer's and the editor's file operations, beyond `ops.rs`'s create/rename/delete/upload:
//!
//! * `load`: a text file whole (bounded) with its SHA-256, size and whether it is binary: the version an editor edits;
//!   with `have` (the SHA an open editor holds) and the file unchanged, `same` instead of the text;
//! * `save`: the editor's write, guarded: it replaces the file only when its bytes still hash to the `base` the editor
//!   loaded (another writer, an agent or the person in another app, is never overwritten; the reply says `conflict`),
//!   written beside the file and renamed over it, so a crash never leaves half a file, and the file's mode is kept;
//! * `trash`: the platform's recoverable Trash (`trash` crate, MIT: FreeDesktop trash on Linux, Finder on macOS, the
//!   Recycle Bin on Windows) instead of `remove_dir_all`;
//! * `duplicate`: `name copy.ext`, `name copy 2.ext`, … beside the original (a folder copied whole, bounded);
//! * `newfile`: an empty file that did not exist;
//! * `badges`: git's view of the tree as one letter a path (M modified, A added, D deleted, R renamed, U conflicted,
//!   ? untracked, ! ignored) and the folders holding a change, for the tree's badges.
//!
//! Every path goes through `ops::split_in`'s rules (inside the root, no hidden part, no link followed out).
use super::{dir, fm, ops};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::{Path, PathBuf}};

/// The most an editor loads (text): bigger files open read-only in the viewer, never in the editor.
pub const MAX_EDIT: usize = 8 << 20;
/// The most `duplicate` copies of a folder.
pub const MAX_DUP: u64 = 256 << 20;

pub fn sha(b: &[u8]) -> String { hex::encode(Sha256::digest(b)) }

/// A file of the project, resolved for a change: its folder inside `root` and the full path. Hidden parts refused.
fn target(root: &Path, rel: &str) -> Result<PathBuf, String> {
    if !fm::files_safe(rel) || rel.is_empty() { return Err("that path is not in this project".into()) }
    let name = fm::last(rel);
    if !ops::plain_name(name) { return Err(format!("\"{name}\" is not a name a file may have here")) }
    let parent = fm::parent(rel);
    if parent.split('/').any(|p| p.starts_with('.')) { return Err("hidden folders are not touched".into()) }
    let d = fm::contained(root, &parent).ok_or_else(|| dir::UNAVAILABLE.to_string())?;
    Ok(d.join(name))
}

/// Whether the first 8 KB hold a NUL (git's own test for binary).
pub fn is_binary(b: &[u8]) -> bool { b[..b.len().min(8192)].contains(&0) }

/// `load`: `{text, sha, size, binary, truncated}`. A binary file answers no text; one over MAX_EDIT answers its first
/// MAX_EDIT bytes and `truncated` (the editor then refuses to save it).
pub fn load(root: &Path, rel: &str) -> Result<serde_json::Value, String> {
    let p = target(root, rel)?;
    let lm = std::fs::symlink_metadata(&p).map_err(|_| "no such file".to_string())?;
    if !lm.is_file() { return Err("not a regular file".into()) }
    let b = ops::read(root, rel).or_else(|e| if lm.len() as usize > ops::MAX_WRITE { Ok(Vec::new()) } else { Err(e) })?;
    let binary = is_binary(&b);
    let truncated = lm.len() as usize > MAX_EDIT || b.is_empty() && lm.len() > 0;
    let text = if binary { String::new() } else { String::from_utf8_lossy(&b[..b.len().min(MAX_EDIT)]).into_owned() };
    Ok(serde_json::json!({"path": rel, "text": text, "sha": sha(&b), "size": lm.len(), "binary": binary, "truncated": truncated,
        "mtime": lm.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0)}))
}

/// An open editor asks again every few seconds and sends the SHA it holds (`have`): a file that still has it answers `same` without its
/// text. No `have` (an older page, the first load) answers the text, as ever.
fn unless_held(mut v: serde_json::Value, have: &str) -> serde_json::Value {
    if !have.is_empty() && v["sha"].as_str() == Some(have) {
        if let Some(o) = v.as_object_mut() { o.remove("text"); o.insert("same".into(), true.into()); }
    }
    v
}

#[derive(Debug, PartialEq)]
pub enum SaveErr { Conflict(String), Other(String) }
impl SaveErr { pub fn text(&self) -> String { match self { SaveErr::Conflict(_) => "the file changed on disk since it was opened".into(), SaveErr::Other(e) => e.clone() } } }

fn save_error(e: std::io::Error) -> SaveErr {
    use std::io::ErrorKind::*;
    let hint = match e.kind() {
        StorageFull => "Free some disk space, then press Save again.",
        PermissionDenied | ReadOnlyFilesystem => "Check write access to the file and its folder, then press Save again.",
        #[cfg(windows)]
        _ if e.raw_os_error() == Some(32) => "Close the file in the other program, then press Save again.",
        _ => return SaveErr::Other(e.to_string()),
    };
    SaveErr::Other(format!("Could not save. {hint} ({e})"))
}

/// The last look at the file and the rename, for the files whose paths fall on the same one.
static LAST_STEP: [std::sync::Mutex<()>; 16] = [const { std::sync::Mutex::new(()) }; 16];
/// `save`: replace `rel` with `bytes` when the file on disk still hashes to `base` (`""` for a file that must not exist
/// yet). Ok(new sha). The new bytes go to a sibling temporary file first and are renamed over the old (atomic on one
/// filesystem); the old file's permissions are kept.
pub fn save(root: &Path, rel: &str, bytes: &[u8], base: &str) -> Result<String, SaveErr> {
    if bytes.len() > MAX_EDIT { return Err(SaveErr::Other(format!("a file over {} MB is not saved from the editor", MAX_EDIT >> 20))) }
    // a secret (tls.key, auth.json, token...) is never served, so never written from the editor either
    if ops::read_forbidden(rel) { return Err(SaveErr::Other("that file is never served".into())) }
    let p = target(root, rel).map_err(SaveErr::Other)?;
    fm::check_win_path(rel).map_err(SaveErr::Other)?;
    let now = match std::fs::symlink_metadata(&p) {
        Ok(m) if m.file_type().is_symlink() => return Err(SaveErr::Other("a link is not written here".into())),
        Ok(m) if !m.is_file() => return Err(SaveErr::Other("not a regular file".into())),
        Ok(_) => Some(std::fs::read(&p).map_err(save_error)?),
        Err(_) => None,
    };
    let cur = now.as_deref().map(sha).unwrap_or_default();
    if cur != base { return Err(SaveErr::Conflict(cur)) }
    let dir = p.parent().ok_or_else(|| SaveErr::Other("no folder".into()))?;
    // a name of its own for every save: two saves of one file at a time must not write into each other's
    let tmp = dir.join(format!(".{}.bp-save-{}", fm::last(rel), hex::encode(crate::net::pairing::urandom(8))));
    let res = (|| -> std::io::Result<Option<String>> {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?; f.sync_all()?;
        if let Ok(m) = std::fs::metadata(&p) { let _ = std::fs::set_permissions(&tmp, m.permissions()); }
        // another save may have ended while this one wrote: look again, one save at a time from here (files that share a lock wait for a rename, no more)
        let _one = LAST_STEP[p.as_os_str().as_encoded_bytes().iter().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(*b as usize)) % LAST_STEP.len()].lock().unwrap_or_else(|e| e.into_inner());
        let cur = crate::kept::read(&p)?.as_deref().map(sha).unwrap_or_default();
        if cur != base { return Ok(Some(cur)) }
        crate::plat::fs::rename(&tmp, &p).map(|_| None)
    })();
    match res {
        Ok(None) => Ok(sha(bytes)),
        Ok(Some(cur)) => { let _ = std::fs::remove_file(&tmp); Err(SaveErr::Conflict(cur)) }
        Err(e) => { let _ = std::fs::remove_file(&tmp); Err(save_error(e)) }
    }
}

/// `trash`: to the platform's Trash, recoverable. The project's root is never a target (`target` refuses "").
pub fn trash(root: &Path, rel: &str) -> Result<String, String> {
    let p = target(root, rel)?;
    let lm = std::fs::symlink_metadata(&p).map_err(|_| "no such file".to_string())?;
    if lm.file_type().is_symlink() { return Err("a link is not moved here".into()) }
    if std::env::var_os("BACKPLANE_TRASH_DIR").is_some() { return test_trash(&p, rel) }
    trash::delete(&p).map_err(|e| format!("could not move to the Trash: {e}"))?;
    Ok(rel.to_string())
}
/// Tests (and CI machines with no desktop Trash) name a folder to trash into: the same move, observable.
fn test_trash(p: &Path, rel: &str) -> Result<String, String> {
    let d = PathBuf::from(std::env::var_os("BACKPLANE_TRASH_DIR").unwrap());
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    crate::plat::fs::rename(p, &d.join(fm::last(rel))).map_err(|e| e.to_string())?;
    Ok(rel.to_string())
}

/// The name a copy of `name` takes beside it: `a copy.txt`, `a copy 2.txt`, …; a folder or a dotless name keeps no extension.
pub fn copy_name(name: &str, n: u32, is_dir: bool) -> String {
    let (stem, ext) = match name.rfind('.') { Some(i) if i > 0 && !is_dir => (&name[..i], &name[i..]), _ => (name, "") };
    if n <= 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {n}{ext}") }
}

fn copy_tree(from: &Path, to: &Path, budget: &mut u64) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(from)?;
    if m.file_type().is_symlink() { return Ok(()) }
    if m.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(from)? { let e = e?; copy_tree(&e.path(), &to.join(e.file_name()), budget)?; }
        return Ok(())
    }
    if m.len() > *budget { return Err(std::io::Error::other("too much to copy here")) }
    *budget -= m.len();
    std::fs::copy(from, to).map(|_| ())
}

/// `duplicate`: a copy beside the original; Ok(the copy's path).
pub fn duplicate(root: &Path, rel: &str) -> Result<String, String> {
    let p = target(root, rel)?;
    let lm = std::fs::symlink_metadata(&p).map_err(|_| "no such file".to_string())?;
    if lm.file_type().is_symlink() { return Err("a link is not copied here".into()) }
    let dir = p.parent().unwrap().to_path_buf();
    for n in 1..1000 {
        let name = copy_name(fm::last(rel), n, lm.is_dir());
        let dest = dir.join(&name);
        if std::fs::symlink_metadata(&dest).is_ok() { continue }
        let mut budget = MAX_DUP;
        if let Err(e) = copy_tree(&p, &dest, &mut budget) {
            let _ = if dest.is_dir() { std::fs::remove_dir_all(&dest) } else { std::fs::remove_file(&dest) };
            return Err(e.to_string())
        }
        return Ok(fm::join(&fm::parent(rel), &name))
    }
    Err("too many copies already".into())
}

/// `newfile`: an empty file that was not there.
pub fn newfile(root: &Path, rel: &str) -> Result<String, String> {
    let p = target(root, rel)?;
    fm::check_win_path(rel)?;
    std::fs::OpenOptions::new().write(true).create_new(true).open(&p).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { format!("\"{}\" already exists", fm::last(rel)) } else { e.to_string() })?;
    Ok(rel.to_string())
}

/// git's `status --porcelain=v1 -z --ignored=matching` as `{path: letter}`, folders holding a change marked `•` (ignored
/// ones are not rolled up). At most 20000 paths; a rename keeps its new name.
pub fn badges(porcelain_z: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut it = porcelain_z.split('\0').filter(|x| x.len() > 3);
    while let Some(e) = it.next() {
        if out.len() > 20000 { break }
        let (xy, path) = (&e[..2], e[3..].trim_end_matches('/'));
        let (x, y) = (xy.as_bytes()[0] as char, xy.as_bytes()[1] as char);
        if x == 'R' || x == 'C' { it.next(); }
        let b = match (x, y) {
            ('?', '?') => "?", ('!', '!') => "!",
            ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D') => "U",
            (_, 'D') | ('D', _) => "D",
            ('A', _) => "A", ('R', _) | ('C', _) => "R",
            _ => "M",
        };
        out.insert(path.to_string(), b.to_string());
        if b != "!" {
            let mut at = fm::parent(path);
            while !at.is_empty() { out.entry(at.clone()).or_insert_with(|| "•".into()); at = fm::parent(&at); }
        }
    }
    out
}

/// One op of `files.op` this module owns; None when `op` is not one of them.
pub fn run(root: &Path, p: &serde_json::Value) -> Option<Result<serde_json::Value, String>> {
    let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let path = |r: Result<String, String>| r.map(|x| serde_json::json!({"path": x, "op": s("op")}));
    Some(match s("op") {
        "load" => load(root, s("path")).map(|v| unless_held(v, s("have"))),
        "save" => match save(root, s("path"), s("text").as_bytes(), s("base")) {
            Ok(sha) => Ok(serde_json::json!({"path": s("path"), "op": "save", "sha": sha})),
            Err(SaveErr::Conflict(cur)) => Ok(serde_json::json!({"path": s("path"), "op": "save", "conflict": true, "sha": cur, "text": SaveErr::Conflict(cur.clone()).text()})),
            Err(e) => Err(e.text()),
        },
        "trash" => path(trash(root, s("path"))),
        "duplicate" => path(duplicate(root, s("path"))),
        "newfile" => path(newfile(root, s("path"))),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("explore-{n}")) }

    #[test]
    fn a_full_disk_is_not_a_permission_error() {
        let e = save_error(std::io::ErrorKind::StorageFull.into());
        assert!(e.text().contains("Free some disk space"));
        #[cfg(windows)]
        assert!(save_error(std::io::Error::from_raw_os_error(32)).text().contains("other program"));
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_folder_explains_the_failed_save() {
        use std::os::unix::fs::PermissionsExt;
        let root = tmp("read-only");
        let p = root.join("note.txt");
        std::fs::write(&p, "old").unwrap();
        let original = std::fs::metadata(&root).unwrap().permissions();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
        let result = save(&root, "note.txt", b"new", &sha(b"old"));
        std::fs::set_permissions(&root, original).unwrap();
        if result.is_ok() { return } // a privileged test process can still write
        let msg = result.unwrap_err().text();
        assert!(msg.contains("write access") && msg.contains("Save"), "{msg}");
        assert_eq!(std::fs::read_to_string(p).unwrap(), "old");
    }

    #[test] fn a_load_that_names_the_held_version_answers_no_text_until_the_file_changes() {
        let r = tmp("have"); let text = "0123456789abcdef\n".repeat(6400); std::fs::write(r.join("a.rs"), &text).unwrap();
        let ask = |have: Option<&str>| {
            let mut p = serde_json::json!({"op": "load", "path": "a.rs"}); if let Some(h) = have { p["have"] = h.into(); }
            run(&r, &p).unwrap().unwrap()
        };
        let first = ask(None); let sha = first["sha"].as_str().unwrap().to_string();
        assert_eq!(first["text"], text.as_str()); assert!(first.get("same").is_none());
        // held: a few bytes instead of the file, and the rest of the answer as before
        let held = ask(Some(&sha));
        assert_eq!(held["same"], true); assert!(held.get("text").is_none());
        assert!(held.to_string().len() < 300, "{} bytes for an unchanged file of {}", held.to_string().len(), text.len());
        for k in ["path", "sha", "size", "binary", "truncated", "mtime"] { assert_eq!(held[k], first[k], "{k}") }
        // no version, or another one: the whole answer
        assert_eq!(ask(Some("")), first); assert_eq!(ask(Some("00")), first);
        // changed on disk, the length the same: the new text
        std::fs::write(r.join("a.rs"), text.replace('0', "x")).unwrap();
        let new = ask(Some(&sha)); assert_eq!(new["text"], text.replace('0', "x").as_str()); assert!(new.get("same").is_none()); assert_ne!(new["sha"], sha.as_str());
    }

    #[test] fn save_replaces_only_the_version_the_editor_loaded_and_keeps_the_mode() {
        let r = tmp("save"); std::fs::write(r.join("a.rs"), "fn a() {}\n").unwrap();
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(r.join("a.rs"), std::fs::Permissions::from_mode(0o755)).unwrap(); }
        let l = load(&r, "a.rs").unwrap(); let base = l["sha"].as_str().unwrap().to_string();
        assert_eq!(l["text"], "fn a() {}\n"); assert_eq!(l["binary"], false);
        let new = save(&r, "a.rs", b"fn b() {}\n", &base).unwrap();
        assert_eq!(std::fs::read_to_string(r.join("a.rs")).unwrap(), "fn b() {}\n");
        assert_eq!(new, sha(b"fn b() {}\n"));
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(r.join("a.rs")).unwrap().permissions().mode() & 0o777, 0o755); }
        // the old base no longer matches: someone else's write is never clobbered
        assert_eq!(save(&r, "a.rs", b"stale", &base), Err(SaveErr::Conflict(new.clone())));
        assert_eq!(std::fs::read_to_string(r.join("a.rs")).unwrap(), "fn b() {}\n");
        // a new file: base "" only while it does not exist
        assert!(save(&r, "n.md", b"# hi", "").is_ok()); assert!(matches!(save(&r, "n.md", b"x", ""), Err(SaveErr::Conflict(_))));
        // no temporary file left behind
        assert!(std::fs::read_dir(&*r).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains("bp-save")));
    }
    /// Saves of one version of a file at the same moment: one of them is it, whole, and each of the others is told that the file changed.
    #[test] fn of_saves_at_the_same_moment_one_wins_and_the_others_are_told() {
        let r = tmp("save-race"); let mut base = String::new();
        for round in 0..12 {
            let go = std::sync::Barrier::new(6);
            let got: Vec<_> = std::thread::scope(|s| { let hs: Vec<_> = (0..6u8).map(|i| { let (go, base, r) = (&go, &base, &r);
                s.spawn(move || { let text = vec![b'a' + i; 40_000 + round * 100 + i as usize]; go.wait(); (save(r, "a.txt", &text, base), text) }) }).collect(); hs.into_iter().map(|h| h.join().unwrap()).collect() });
            let won: Vec<_> = got.iter().filter(|g| g.0.is_ok()).collect(); assert_eq!(won.len(), 1, "round {round}: {:?}", got.iter().map(|g| &g.0).collect::<Vec<_>>());
            base = won[0].0.as_ref().unwrap().clone(); assert_eq!(std::fs::read(r.join("a.txt")).unwrap(), won[0].1); assert_eq!(base, sha(&won[0].1));
            assert!(got.iter().filter(|g| g.0.is_err()).all(|g| g.0 == Err(SaveErr::Conflict(base.clone()))));
        }
        assert_eq!(std::fs::read_dir(&*r).unwrap().count(), 1, "no temporary file left behind");
    }
    #[test] fn save_and_load_keep_the_project_boundary() {
        let b = tmp("bound"); let r = b.join("r"); std::fs::create_dir_all(r.join(".git")).unwrap();
        for p in ["../x", "/etc/passwd", ".git/config", "a/../../x", ""] {
            assert!(save(&r, p, b"x", "").is_err(), "{p}"); assert!(load(&r, p).is_err(), "{p}"); assert!(trash(&r, p).is_err(), "{p}");
        }
        #[cfg(unix)] { crate::plat::fs::symlink("/etc/hostname", r.join("link")).unwrap(); assert!(matches!(save(&r, "link", b"x", ""), Err(SaveErr::Other(_)))); }
        // a secret is never written from the editor, dotted or not
        for p in ["tls.key", "auth.json", "token", "certs/server.pem", "id_ed25519"] { assert_eq!(save(&r, p, b"x", ""), Err(SaveErr::Other("that file is never served".into())), "{p}"); assert!(!r.join(p).exists(), "{p}"); }
    }
    #[test] fn trash_moves_the_file_out_recoverably() {
        let r = tmp("trash"); let t = tmp("trash-bin"); std::fs::write(r.join("gone.txt"), "keep me").unwrap();
        std::env::set_var("BACKPLANE_TRASH_DIR", &*t);
        assert_eq!(trash(&r, "gone.txt").unwrap(), "gone.txt");
        std::env::remove_var("BACKPLANE_TRASH_DIR");
        assert!(!r.join("gone.txt").exists()); assert_eq!(std::fs::read_to_string(t.join("gone.txt")).unwrap(), "keep me");
    }
}
