//! Which names are power symbols: for `pins: {pin: net}`, where a net gets its power symbol, or a label when the power library has none
//! of that name. KiCad was asked for `power:<net>` for every signal net too, and the first name it lacks makes it load every library.
//! The names are read from the files of the library KiCad's own tables call `power` (the project's or the person's, not a list here).
//! Only a sure "no" is said: a name that is in the library, one that differs in writing alone, or a library that cannot be read in full
//! is KiCad's to answer, as before.
use super::super::sexpr;
use super::{Call, C};
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// A library's names as `plain` has them.
type Names = Arc<HashSet<String>>;
/// The files of a library with their time and size.
type Files = Vec<(PathBuf, SystemTime, u64)>;
/// The libraries read, with the state of their files then.
static KEPT: Mutex<Vec<(PathBuf, Files, Names)>> = Mutex::new(vec![]);
const KEPT_MOST: usize = 8;
/// A file written this shortly before it was read may be written again at the same time and size: its names are not kept.
const FRESH: Duration = Duration::from_secs(2);

/// A name without case, punctuation, spaces and KiCad's escapes: names that are equal here may be one symbol to KiCad.
fn plain(name: &str) -> String {
    const ESCAPES: [&str; 11] = ["{slash}", "{backslash}", "{lt}", "{gt}", "{colon}", "{dblquote}", "{brace}", "{space}", "{tab}", "{return}", "{bar}"];
    ESCAPES.iter().fold(name.to_string(), |s, e| s.replace(e, "")).chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}
/// The files of a library as KiCad reads it: one `.kicad_sym`, or every one in a folder.
fn files(lib: &Path) -> Option<Files> {
    let of = |p: PathBuf| { let m = std::fs::metadata(&p).ok()?; m.is_file().then_some((p, m.modified().ok()?, m.len())) };
    if !lib.is_dir() { return Some(vec![of(lib.to_path_buf())?]) }
    let mut all = vec![];
    for e in std::fs::read_dir(lib).ok()? { let p = e.ok()?.path(); if p.extension().is_some_and(|x| x == "kicad_sym") { all.push(of(p)?) } }
    all.sort();
    Some(all)
}
/// The names in a library, read again when one of its files has changed. None: it cannot be read in full.
fn names(lib: &Path) -> Option<Names> {
    let now = files(lib)?;
    if let Some(k) = KEPT.lock().unwrap().iter().find(|k| k.0 == lib && k.1 == now) { return Some(k.2.clone()) }
    let at = SystemTime::now(); let mut all = HashSet::new();
    for (p, _, _) in &now {
        let bytes = std::fs::read(p).ok()?;
        if !bytes.trim_ascii_start().starts_with(b"(kicad_symbol_lib") { return None }
        for f in sexpr::forms(&bytes)? {
            let s = sexpr::parse(f);
            if s.name() == "symbol" { let n = s.arg(0); all.insert(plain(n)); if let Some((_, n)) = n.split_once(':') { all.insert(plain(n)); } }
        }
    }
    let all = Arc::new(all);
    let mut kept = KEPT.lock().unwrap(); kept.retain(|k| k.0 != lib);
    if now.iter().all(|f| at.duration_since(f.1).is_ok_and(|d| d > FRESH)) { if kept.len() >= KEPT_MOST { kept.remove(0); } kept.push((lib.to_path_buf(), now, all.clone())) }
    Some(all)
}
/// The power symbols' names, asked for once per `add`, when a net first needs them.
#[derive(Default)]
pub(super) struct Power { asked: bool, names: Option<Names> }
impl Power {
    /// The library certainly has no symbol of this name: there is nothing to ask KiCad.
    pub(super) async fn lacks(&mut self, c: &dyn Call, net: &str) -> bool {
        let n = plain(net); if n.is_empty() { return false }
        if !self.asked {
            // (a name some library read before has goes to KiCad anyway: no need to look at the files again)
            if KEPT.lock().unwrap().iter().any(|k| k.2.contains(&n)) { return false }
            self.asked = true; self.names = Self::read(c).await;
        }
        self.names.as_ref().is_some_and(|all| !all.contains(&n))
    }
    async fn read(c: &dyn Call) -> Option<Names> {
        let r = c.call(&format!("{C}GetLibraryTable"), json!({"type": "LT_SYMBOL", "scope": "LTS_BOTH", "substituted": true})).await.ok()?;
        let libs: Vec<PathBuf> = r["rows"].as_array()?.iter().filter(|r| r["nickname"] == "power")
            .map(|r| (r["plugin_type"] == "KiCad").then(|| PathBuf::from(r["uri"].as_str().unwrap_or(""))).filter(|p| p.is_absolute())).collect::<Option<_>>()?;
        if libs.is_empty() { return None }
        tokio::task::spawn_blocking(move || {
            let mut sets = libs.iter().map(|l| names(l)).collect::<Option<Vec<_>>>()?;
            if sets.len() == 1 { return sets.pop() }
            Some(Arc::new(sets.iter().flat_map(|s| s.iter().cloned()).collect()))
        }).await.ok()?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lib(names: &[&str]) -> String { format!("(kicad_symbol_lib (version 20241209)\n{})\n", names.iter().map(|n| format!("(symbol \"{n}\" (power))\n")).collect::<String>()) }
    fn dir(tag: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("bp-power-{tag}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }
    fn old(p: &Path, secs: u64) { std::fs::File::options().write(true).open(p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(secs)).unwrap() }
    #[test] fn names_that_kicad_may_take_for_one_symbol_are_one() {
        for (a, b) in [("+3V3", "+3v3"), ("A/B", "A{slash}B"), ("GND ", "GND"), ("~{GND}", "GND")] { assert_eq!(plain(a), plain(b)) }
        assert_ne!(plain("GND"), plain("GNDA")); assert_eq!(plain("+"), "");
    }
    #[test] fn a_library_is_read_again_only_when_a_file_changed() {
        let d = dir("change"); let one = d.join("mine.kicad_sym");
        std::fs::write(&one, lib(&["VCC", "power:VOLD"])).unwrap(); old(&one, 100);
        let a = names(&one).unwrap(); assert!(a.contains("vcc") && a.contains("vold") && !a.contains("vnew"));
        assert!(Arc::ptr_eq(&a, &names(&one).unwrap()), "kept while the file is the same");
        std::fs::write(&one, lib(&["VCC", "VNEW"])).unwrap(); assert!(names(&one).unwrap().contains("vnew"), "a name added later");
        // written a moment ago: the same size and time may hold other names by the next look, so nothing is kept
        assert!(!KEPT.lock().unwrap().iter().any(|k| k.0 == one));
        // a folder library: a file more, and a file changed in place
        let f = d.join("power.kicad_symdir"); std::fs::create_dir(&f).unwrap(); std::fs::write(f.join("GND.kicad_sym"), lib(&["GND"])).unwrap(); old(&f.join("GND.kicad_sym"), 100);
        assert_eq!(names(&f).unwrap().len(), 1); std::fs::write(f.join("X.kicad_sym"), lib(&["VX"])).unwrap(); old(&f.join("X.kicad_sym"), 100); assert!(names(&f).unwrap().contains("vx"));
        std::fs::write(f.join("X.kicad_sym"), lib(&["VX", "VY"])).unwrap(); assert!(names(&f).unwrap().contains("vy"));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_library_that_cannot_be_read_in_full_has_no_answer() {
        let d = dir("bad"); let p = d.join("p.kicad_sym"); assert!(names(&p).is_none(), "no file");
        for bad in ["", "(kicad_symbol_lib (symbol \"VCC\"", "EESchema-LIBRARY Version 2.4"] { std::fs::write(&p, bad).unwrap(); assert!(names(&p).is_none(), "{bad}") }
        let _ = std::fs::remove_dir_all(&d);
    }
}
