//! The project picker's folder requests: `fs.list`, `fs.mkdir`, `fs.find`, and the folder
//! half of `project.add` / `project.new`. Paths are arguments to the scripts, never shell text.
use crate::files::git::{proc, proc_ro, Ran};
use serde_json::{json, Value};

/// FP.Folder.path.sh: "" and ~ are home, ~/x and relative paths are under home.
const PATH: &str = "d=\"$1\"; if command -v cygpath >/dev/null 2>&1; then case \"$d\" in /[a-zA-Z]:[\\\\/]*) d=\"${d#/}\";; esac; case \"$d\" in [a-zA-Z]:[\\\\/]*|\\\\\\\\*|//*) d=$(cygpath -au -- \"$d\") || { echo \"cannot resolve folder: $1\"; exit 2; };; [a-zA-Z]:*) echo \"invalid drive path: $d (use an absolute folder)\"; exit 2;; esac; fi; case \"$d\" in ''|'~') d=\"$HOME\";; '~/'*) d=\"$HOME/${d#??}\";; /*) ;; [a-zA-Z]:*) echo \"cannot resolve Windows folder: $d\"; exit 2;; *) d=\"$HOME/$d\";; esac; ";
const NATIVE: &str = "if command -v cygpath >/dev/null 2>&1; then d=$(cygpath -am -- \"$d\") || { echo \"cannot resolve folder: $d\"; exit 2; }; fi; ";
/// `$n`: the folder as the person reads it, for a message (Windows: cygpath -am's `C:/x/y`, never Git's sh's `/tmp/...` or `/c/...`, which the
/// answers already were and the errors were not, Nov 19: /project said "/tmp/.../afile is there and is not a folder."); elsewhere `$d`.
const SHOWN: &str = "n=$d; if command -v cygpath >/dev/null 2>&1; then n=$(cygpath -am -- \"$d\" 2>/dev/null) || n=$d; fi; ";
const DIR: &str = "[ -e \"$d\" ] || { echo \"no such folder: $n\"; exit 2; }; [ -d \"$d\" ] || { echo \"not a folder: $n\"; exit 2; }; [ -r \"$d\" ] && [ -x \"$d\" ] && d=$(cd -P -- \"$d\" && pwd -P && echo x) && d=${d%??} || { echo \"cannot open: $n\"; exit 2; }; ";
/// The answer: the folder between two NULs, so a space or a line end in its name stays its own, and `printf`, since `echo` reads a backslash.
const SAID: &str = "printf '\\0%s\\0' \"$d\"";
const TMO: &str = "tmo() { t=$1; shift; if command -v timeout >/dev/null 2>&1; then timeout -k 1 \"$t\" \"$@\"; elif command -v gtimeout >/dev/null 2>&1; then gtimeout -k 1 \"$t\" \"$@\"; else \"$@\"; fi; }; ";

fn list_sh() -> String { format!("exec 2>&1; set -e; {PATH}{SHOWN}{DIR}{NATIVE}{SAID}; find \"$d\" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sed 's|^.*/||' | LC_ALL=C sort | head -n 5000") }
fn mkdir_sh() -> String { format!("exec 2>&1; set -e; {PATH}{SHOWN}if [ -e \"$d\" ] || [ -L \"$d\" ]; then echo \"already exists: $n\"; exit 3; fi; mkdir -p -- \"$d\"; {DIR}{NATIVE}{SAID}") }
fn resolve_sh() -> String { format!("exec 2>&1; set -e; {PATH}{SHOWN}{DIR}{NATIVE}{SAID}") }
fn find_sh() -> String { format!("exec 2>/dev/null; {TMO}h=\"${{HOME%/}}\"; echo \"$HOME\"; tmo 5 find \"$HOME\" -xdev -mindepth 1 -maxdepth 5 \\( -type d \\( -name node_modules -o -path \"$h/Library\" -o -path \"$h/Movies/TV\" -o -path \"$h/Music/Music\" -o -path \"$h/Music/iTunes\" -o -iname '*.photoslibrary' -o -iname '*.photolibrary' -o -iname '*.migratedphotolibrary' -o -iname '*.tvlibrary' -o -iname '*.musiclibrary' -o -iname 'Photo Booth Library*' -o -iname 'AddressBook' -o \\( -name '.*' ! -name .backplane \\) \\) -prune \\) -o \\( -type d -name .backplane -print -prune \\) -o \\( -name .backplane.json -print \\) | sed 's|/[^/]*$||' | grep -vxF \"$HOME\" | LC_ALL=C sort -u | head -n 500; true") }

/// A Windows drive or UNC path with its backslashes as slashes (`C:\x\y` -> `C:/x/y`, `\\srv\s` -> `//srv/s`); any other path as it is.
/// Git for Windows' sh reads a `-c` script from a command line that MSYS2 parses again, so the script's `[\\/]` reaches it as `[\/]` and a
/// pasted `C:\...` was refused as "invalid drive path" (bp-win, 2026-11-15); the script's own forms `C:/...` and `//...` go through cygpath.
/// Explorer's "Copy as path" puts such a path in quotes: they are not part of it.
pub fn slashed(p: &str) -> String {
    let windows = |p: &str| {
        let b = p.as_bytes();
        p.starts_with("\\\\") || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\')
    };
    let p = p.trim().strip_prefix('"').and_then(|x| x.strip_suffix('"')).filter(|x| !x.contains('"') && windows(x)).unwrap_or(p);
    if windows(p) { p.replace('\\', "/") } else { p.to_string() }
}
/// `slashed` on Windows; untouched on Unix (where quotes and backslashes are ordinary path characters).
pub fn win_path(p: &str) -> String { if cfg!(windows) { slashed(p) } else { p.to_string() } }
/// `d` with its own capitals (`C:/Plain` for a typed `c:/PLAIN`), as `real`, Windows' full path for it, has them: the script answers with those that were
/// typed, and one folder became two projects. The drive stays (a mapped one keeps its letter), and `None` when `real` spells it another way (a link,
/// a short name).
fn own_case_opt(d: &str, real: &str) -> Option<String> {
    let b = d.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/';
    let unc = d.starts_with("//") && d.len() > 2;
    if !drive && !unc { return None }
    let t = &d[2..];
    let at = real.char_indices().rev().nth(t.chars().count() - 1).map(|(at, _)| at)
        .filter(|&at| (!unc || (real.starts_with("//") && at == 2)) && crate::files::fm::same_case(&real[at..], t))?;
    let prefix = if drive { format!("{}:", (b[0] as char).to_ascii_uppercase()) } else { "//".to_string() };
    Some(format!("{prefix}{}", &real[at..]))
}
fn own_case(d: &str, real: &str) -> String { own_case_opt(d, real).unwrap_or_else(|| d.to_string()) }
fn named(d: String) -> String {
    if !cfg!(windows) { return d }
    crate::plat::fs::canonicalize(&d).map_or_else(|_| d.clone(), |r| own_case(&d, &r.to_string_lossy().replace('\\', "/")))
}
/// A write (mkdir) is refused on a copy; `sh_ro` is the listed read.
async fn sh(script: &str, path: &str) -> Ran { let p = win_path(path); proc("sh", &["-c", script, "sh", &p], "/", &[]).await }
async fn sh_ro(script: &str, path: &str) -> Ran { let p = win_path(path); proc_ro("sh", &["-c", script, "sh", &p], "/", &[]).await }
fn lines(out: &str) -> Vec<String> { out.trim_matches(['\r', '\n']).lines().map(str::to_string).collect() }
/// The folder a script answered (`SAID`), "" for none, and what it said after it.
fn said(out: &str) -> (String, &str) { let mut p = out.splitn(3, '\0').skip(1); (p.next().unwrap_or("").to_string(), p.next().unwrap_or("")) }
fn error(out: &str) -> Value { json!({"error": out.trim()}) }

/// FsJob.listed: `{dir, entries}` or `{error}`.
fn listed(r: &Ran) -> Value {
    if r.code != 0 { return error(&r.out) }
    let (d, rest) = said(&r.out);
    if d.is_empty() { return json!({"error":"not a folder"}) }
    // (a name with a line end in it comes as two)
    json!({"dir": d, "entries": lines(rest).into_iter().filter(|e| !e.is_empty()).collect::<Vec<_>>()})
}
/// A folder macOS's privacy settings refuse lists as empty or fails as "cannot open": then the words for it (plat::privacy_block) instead.
fn private(path: &str, v: Value) -> Value {
    let empty = v["entries"].as_array().map_or(false, |e| e.is_empty());
    if v.get("error").is_none() && !empty { return v }
    match crate::plat::privacy_block(v["dir"].as_str().unwrap_or(path)) { Some(w) => error(&w), None => v }
}
/// Reject Windows-incompatible folder names before creating a new directory (`fs.mkdir`, `project.new`).
fn check_new_dir(path: &str) -> Result<(), Value> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "~" { return Ok(()) }
    let home = crate::plat::dirs::home_or_empty();
    let d = native::path(&win_path(path), &home).map_err(|e| error(&e))?;
    crate::files::fm::check_win_new_path(&d.to_string_lossy()).map_err(|e| error(&e))
}
pub async fn list(path: &str) -> Value { if no_sh() { return native::list(&win_path(path), &crate::plat::dirs::home_or_empty()) } if let Some((d, Some(e))) = quick(path, true).await { return json!({"dir": d, "entries": e}) } private(path, listed(&sh_ro(&list_sh(), path).await)) }
/// FsJob.made: a new folder, then its listing.
pub async fn mkdir(path: &str) -> Value { if let Err(e) = check_new_dir(path) { return e } if no_sh() { return match make(path).await { Ok(d) => list(&d).await, Err(e) => e } } let r = sh(&mkdir_sh(), path).await; if r.code == 0 { list(&said(&r.out).0).await } else { error(&r.out) } }
pub async fn find() -> Value {
    let r = sh_ro(&find_sh(), "").await; let mut ls = lines(&r.out);
    if ls.is_empty() { json!({"found": []}) } else { let h = ls.remove(0); json!({"home": h, "found": ls}) }
}
/// The folder a project would have: the resolved path or `{error}`.
pub async fn resolve(path: &str) -> Result<String, Value> { if no_sh() { return native::resolve(&win_path(path), &crate::plat::dirs::home_or_empty()).map_err(|e| error(&e)) } if let Some((d, _)) = quick(path, false).await { return Ok(d) } let r = sh_ro(&resolve_sh(), path).await; if r.code == 0 { Ok(named(said(&r.out).0)) } else { Err(private(path, error(&r.out))) } }
/// FsJob.create's folder half for project.new: make it, then answer its path.
pub async fn make(path: &str) -> Result<String, Value> {
    check_new_dir(path)?;
    if no_sh() { if crate::copy::on() { return Err(error("a hub on a copy makes no folders")) } return native::make(&win_path(path), &crate::plat::dirs::home_or_empty()).map_err(|e| error(&e)) }
    let r = sh(&mkdir_sh(), path).await; if r.code == 0 { Ok(named(said(&r.out).0)) } else { Err(private(path, error(&r.out))) } }
/// FsJob.register: a resolved path must be a folder.
pub fn is_dir(path: &str) -> bool { std::fs::metadata(path).map_or(false, |m| m.is_dir()) }
/// A folder with nothing in it (hidden files count): /project makes its project in one, never in one that holds something.
pub fn is_empty(path: &str) -> bool { std::fs::read_dir(path).map_or(false, |mut r| r.next().is_none()) }
/// /project's refusal of a folder that holds something: the folder, and what to do instead.
pub fn not_empty(dir: &str) -> String { format!("{dir} is there and is not empty. Add it as it is (Add existing), or give /project a new name.") }
/// A folder request's error in the person's words for /project: no permission said plainly, the script's own words otherwise.
pub fn plain(e: &str) -> String {
    let low = e.to_lowercase();
    if low.contains("permission denied") || low.contains("access is denied") || low.contains("read-only file system") { return format!("No permission to make that folder there ({}).", e.trim()) }
    if let Some(p) = e.trim().strip_prefix("cannot open: ") { return format!("No permission to open {p}.") }
    if let Some(p) = e.trim().strip_prefix("already exists: ") { return format!("{p} is there and is not a folder.") }
    e.trim().to_string()
}

/// Windows, where starting Git's sh takes over 100 ms: the script's answer (the folder, and with `list` its sub-folders) without it, or None for the
/// script to answer. Only a folder whose path as given is already Windows' own full path for it is answered here; every other form means something of
/// its own to the script and is left to it: a link or junction, a mapped or `subst` drive (the script keeps its letter), a share, `/c/x`, `..`,
/// a short name, other capitals, a very long path. So is every error.
async fn quick(path: &str, list: bool) -> Option<(String, Option<Vec<String>>)> {
    if !cfg!(windows) { return None }
    let p = path.to_string();
    tokio::task::spawn_blocking(move || { let d = quick_path(&p, sh_home(&crate::plat::dirs::process_env).as_deref())?; native::own(&d, list).map(|e| (d, e)) }).await.ok().flatten()
}
/// Git's sh's `$HOME` when it is the person's folder (USERPROFILE); None when HOME, or HOMEDRIVE and HOMEPATH, which it goes by first, name another.
fn sh_home(env: crate::plat::dirs::Env) -> Option<String> {
    let home = env("USERPROFILE")?;
    let sh = env("HOME").unwrap_or_else(|| format!("{}{}", env("HOMEDRIVE").unwrap_or_default(), env("HOMEPATH").unwrap_or_default()));
    (sh.is_empty() || sh == home).then(|| home.replace('\\', "/"))
}
/// The `C:/x/y` a folder request names, None when it is not of that plain form.
fn quick_path(p: &str, home: Option<&str>) -> Option<String> {
    let p = slashed(p); let drive = |p: &str| { let b = p.as_bytes(); b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/' };
    let full = match p.as_str() {
        "" | "~" => home?.to_string(),
        x if drive(x) => x.to_string(),
        x if x.starts_with(['/', '\\']) || x.as_bytes().get(1) == Some(&b':') => return None,
        x => format!("{}/{}", home?.trim_end_matches('/'), x.strip_prefix("~/").unwrap_or(x)),
    };
    if !drive(&full) || full.len() > 240 || full.contains('\\') || full[2..].contains([':', '\n', '\r']) || full.trim() != full { return None }
    let t = full.trim_end_matches('/'); Some(if t.len() == 2 { format!("{t}/") } else { t.to_string() })
}

/// Windows before Git for Windows is installed (#1163): no `sh` runs the scripts above, so the picker and project.add/new do the same in
/// Rust (setup's Design tools step, or a thread's Install Git ask, installs it). Answers and errors are the scripts' own: `C:/x/y` as
/// cygpath -am writes it, "no such folder: ...". `fs.find` finds nothing then.
fn no_sh() -> bool { cfg!(windows) && crate::plat::hub::program(std::ffi::OsStr::new("sh")) == "sh.exe" }
mod native {
    use serde_json::{json, Value};
    use std::path::{Path, PathBuf};
    /// FP.Folder.path.sh: "" and ~ are home, ~/x and relative paths are under home; a drive with no slash after it is refused.
    pub fn path(p: &str, home: &str) -> Result<PathBuf, String> {
        let b = p.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && !(b.len() >= 3 && (b[2] == b'\\' || b[2] == b'/')) { return Err(format!("invalid drive path: {p} (use an absolute folder)")) }
        let rooted = b.len() >= 3 && b[1] == b':' || p.starts_with('/') || p.starts_with('\\');
        Ok(match p {
            "" | "~" => PathBuf::from(home),
            _ if p.starts_with("~/") || p.starts_with("~\\") => Path::new(home).join(&p[2..]),
            _ if rooted => PathBuf::from(p),
            _ => Path::new(home).join(p),
        })
    }
    fn shown(d: &Path) -> String { d.to_string_lossy().replace('\\', "/") }
    pub fn resolve(p: &str, home: &str) -> Result<String, String> {
        let d = path(p, home)?; let s = shown(&d);
        if !d.exists() { return Err(format!("no such folder: {s}")) }
        if !d.is_dir() { return Err(format!("not a folder: {s}")) }
        std::fs::read_dir(&d).map_err(|_| format!("cannot open: {s}"))?;
        let real = crate::plat::fs::canonicalize(&d).map(|c| shown(&c)).map_err(|_| format!("cannot open: {s}"))?;
        // Match the shell path: keep a mapped/subst drive's own letter with the folder's on-disk capitals when there are no `.`/`..` parts.
        if cfg!(windows) && !d.components().any(|c| matches!(c, std::path::Component::CurDir | std::path::Component::ParentDir)) {
            if let Some(cased) = super::own_case_opt(&crate::commands::plan::norm_root(&s), &real) { return Ok(cased) }
        }
        Ok(real)
    }
    /// `quick`: whether `d` is a folder that opens and whose full path is `d` itself, to the letter; with `list`, its sub-folders as the script lists
    /// them. None for a name the script would show otherwise (Git's sh maps U+F000..U+F0FF to the characters Windows forbids; its output is trimmed).
    pub fn own(d: &str, list: bool) -> Option<Option<Vec<String>>> {
        if shown(&crate::plat::fs::canonicalize(d).ok()?) != d { return None }
        // the script enters the folder and reads its attributes too: the rights for all of it (generic read and execute), asked for at once
        #[cfg(windows)] { use std::os::windows::fs::OpenOptionsExt; std::fs::OpenOptions::new().access_mode(0x1200A9).custom_flags(0x0200_0000 /* a folder: FILE_FLAG_BACKUP_SEMANTICS */).open(d).ok()?; }
        let r = std::fs::read_dir(d).ok()?; let mapped = |n: &str| n.contains(|c| ('\u{f000}'..='\u{f0ff}').contains(&c));
        if mapped(d) { return None } if !list { return Some(None) }
        let mut v = vec![];
        for e in r {
            let e = e.ok()?; if !e.file_type().ok()?.is_dir() { continue }
            let n = e.file_name().into_string().ok()?;
            if n.trim() != n || mapped(&n) { return None }
            v.push(n);
        }
        v.sort(); v.truncate(5000); Some(Some(v))
    }
    pub fn make(p: &str, home: &str) -> Result<String, String> {
        let d = path(p, home)?;
        if !p.trim().is_empty() && p.trim() != "~" {
            crate::files::fm::check_win_new_path(&d.to_string_lossy())?;
        }
        if d.exists() || d.symlink_metadata().is_ok() { return Err(format!("already exists: {}", shown(&d))) }
        std::fs::create_dir_all(&d).map_err(|e| format!("cannot make {}: {e}", shown(&d)))?;
        resolve(&shown(&d), home)
    }
    /// FsJob.listed: `{dir, entries}` (sub-folders by name, byte order, at most 5000) or `{error}`.
    pub fn list(p: &str, home: &str) -> Value {
        let d = match resolve(p, home) { Ok(d) => d, Err(e) => return json!({"error": e}) };
        let mut v: Vec<String> = std::fs::read_dir(&d).map(|r| r.flatten().filter(|e| e.file_type().map_or(false, |t| t.is_dir())).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        v.sort(); v.truncate(5000);
        json!({"dir": d, "entries": v})
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn only_plain_paths_skip_the_script() {
        let h = Some("C:/Users/person");
        for (p, want) in [("", "C:/Users/person"), ("~", "C:/Users/person"), ("~/x", "C:/Users/person/x"), ("x/y", "C:/Users/person/x/y"), (r"D:\a b\c", "D:/a b/c"), ("D:/a/", "D:/a"), (r"D:\", "D:/"), ("d:/", "d:/")] { assert_eq!(quick_path(p, h).as_deref(), Some(want), "{p}"); }
        for p in ["/", "/c/Users", "/c:/x", "//srv/share", r"\\srv\share", r"\x", "D:", "D:x", r"~\x", r"x\y", "D:/a:b", "D:/a ", " D:/a", "D:/a\nb"] { assert_eq!(quick_path(p, h), None, "{p}"); }
        assert_eq!(quick_path(&format!("D:/{}", "x".repeat(300)), h), None);
        assert_eq!(quick_path("~", None), None); assert_eq!(quick_path("D:/a", None).as_deref(), Some("D:/a"));
    }
    #[test] fn a_path_copied_in_explorer_loses_its_quotes() {
        for (p, want) in [(r#""C:\a b\c""#, "C:/a b/c"), (r#" "C:\a" "#, "C:/a"), (r#""C:\""#, "C:/"), (r#""\\srv\share""#, "//srv/share"), (r"C:\a", "C:/a")] { assert_eq!(slashed(p), want, "{p}"); }
        for p in [r#""notes""#, r#""/home/user/x""#, r#""C:\a"#, r#""C:\a" "D:\b""#, r#"""#, "", "~", "a b"] { assert_eq!(slashed(p), p, "{p}"); }
        #[cfg(not(windows))]
        assert_eq!(win_path(r#""\\srv\share""#), r#""\\srv\share""#, "non-Windows leaves quoted paths untouched");
    }
    #[test] fn a_folder_has_its_own_capitals() {
        for (d, real, want) in [
            ("D:/PLAIN/sub", "D:/Plain/Sub", "D:/Plain/Sub"),
            ("d:/plain", "D:/Plain", "D:/Plain"),
            ("D:/", "D:/", "D:/"),
            ("d:/", "D:/", "D:/"),
            ("//SRV/share/x", "//srv/Share/X", "//srv/Share/X"),
            ("D:/\u{fc}N", "D:/\u{dc}n", "D:/\u{dc}n"),
            ("D:/\u{03c2}", "D:/\u{03a3}", "D:/\u{03a3}"),
            ("Z:/PLAIN", "//srv/share/Plain", "Z:/Plain"),
            ("z:/PLAIN", "D:/work/Plain", "Z:/Plain"),
            ("D:/link/x", "D:/real/x", "D:/link/x"),
            ("D:/PROGRA~1", "D:/Program Files", "D:/PROGRA~1"),
            ("//a/share", "//ba/share", "//a/share"),
            ("/foo/bar", "/foo/Bar", "/foo/bar"),
            ("D:/a", "", "D:/a"),
            ("", "D:/a", ""),
        ] { assert_eq!(own_case(d, real), want, "{d} {real}"); }
    }
    /// `tail ` is not its neighbour `tail`: the project was the other folder, and the agent worked there.
    #[cfg(not(windows))] #[tokio::test] async fn a_folder_is_the_one_that_was_named_to_the_letter() {
        let t = crate::plat::tmp::dir("fs-letter"); let t = std::fs::canonicalize(&t).unwrap().to_string_lossy().into_owned();
        let names = ["tail", "tail ", " tail", "a", "a\n", "a\n\n", "back\\tslash", "back\\\\slash", "J\u{f6}rg's [1] $HOME `x`", "-n", "%s", "100%"];
        for n in names { std::fs::create_dir(format!("{t}/{n}")).unwrap() }
        for n in names { let p = format!("{t}/{n}"); assert_eq!(resolve(&p).await, Ok(p.clone()), "{n:?}"); assert_eq!(list(&p).await, json!({"dir": p, "entries": []}), "{n:?}"); }
        let all: Vec<String> = list(&t).await["entries"].as_array().unwrap().iter().map(|e| e.as_str().unwrap().to_string()).collect();
        for n in names.iter().filter(|n| !n.contains('\n')) { assert_eq!(all.iter().filter(|a| a == n).count(), if *n == "a" { 3 } else { 1 }, "{n:?} in {all:?}"); }
        let new = format!("{t}/new/a\\tb"); assert_eq!(make(&new).await, Ok(new.clone())); assert_eq!(mkdir(&format!("{t}/x y")).await["dir"], format!("{t}/x y"));
        assert!(resolve(&format!("{t}/none ")).await.is_err()); assert_eq!(resolve(&format!("{t}/a/../tail /")).await, Ok(format!("{t}/tail ")));
    }
    #[test] fn home_is_used_only_when_git_sh_has_the_same() {
        let of = |v: &[(&str, &str)]| { let v: Vec<(String, String)> = v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(); sh_home(&move |k| v.iter().find(|x| x.0 == k).map(|x| x.1.clone())) };
        let up = ("USERPROFILE", r"C:\Users\person");
        assert_eq!(of(&[up]).as_deref(), Some("C:/Users/person")); assert_eq!(of(&[up, ("HOMEDRIVE", "C:"), ("HOMEPATH", r"\Users\person")]).as_deref(), Some("C:/Users/person"));
        assert_eq!(of(&[up, ("HOME", up.1), ("HOMEDRIVE", "H:"), ("HOMEPATH", r"\")]).as_deref(), Some("C:/Users/person"));
        assert_eq!(of(&[up, ("HOME", r"C:\SPB_Data")]), None); assert_eq!(of(&[up, ("HOMEDRIVE", "H:"), ("HOMEPATH", r"\")]), None); assert_eq!(of(&[]), None);
    }
    #[cfg(windows)] #[tokio::test] async fn a_folder_has_one_path_however_it_is_typed() {
        let t = crate::plat::tmp::dir("fs-case"); let root = native::resolve(&t.to_string_lossy(), "").unwrap(); let want = format!("{root}/Plain/S\u{fc}b"); std::fs::create_dir_all(&want).unwrap();
        for p in [want.clone(), format!("{root}/PLAIN/s\u{fc}b"), format!("{root}/plain/S\u{dc}B/"), format!("\"{}\"", want.replace('/', "\\"))] { assert_eq!(resolve(&p).await.unwrap(), want, "{p}"); }
        assert_eq!(make(&format!("{root}/PLAIN/new")).await.unwrap(), format!("{root}/Plain/new"));
        let _ = std::fs::remove_dir_all(&t);
    }
    /// On Windows itself: what is answered without the script is the script's answer, and the plain cases are answered without it.
    #[cfg(windows)] #[tokio::test] async fn quick_answers_are_the_scripts() {
        let t = crate::plat::tmp::dir("fs-quick"); let t = native::resolve(&t.to_string_lossy(), "").unwrap();
        for d in ["Plain/Sub", "Plain/b", "Plain/A", ".dot", "\u{fc}n\u{ee}/x"] { std::fs::create_dir_all(format!("{t}/{d}")).unwrap(); }
        std::fs::write(format!("{t}/file"), "x").unwrap();
        for (p, fast) in [("", true), ("/Plain", true), ("/Plain/", true), ("/\u{fc}n\u{ee}", true), ("/PLAIN", false), ("/Plain/../Plain", false), ("/file", false), ("/none", false)] {
            let p = format!("{t}{p}"); let q = quick(&p, true).await; assert_eq!(q.is_some(), fast, "{p}");
            let s = listed(&sh_ro(&list_sh(), &p).await); if let Some((d, e)) = q { assert_eq!(json!({"dir": d, "entries": e}), s, "{p}"); }
            assert_eq!(list(&p).await, s, "{p}");
        }
        let _ = std::fs::remove_dir_all(&t);
    }
}
