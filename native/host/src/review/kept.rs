//! The stock KiCad's report kept (stockdrc.rs), so a board that did not change is not checked by it again: vme-wren's review waits over a
//! minute for it. A report is found by everything it depends on (`key`): the three files the check copies, both programs, the settings
//! they read and this file's own FORMAT. Only a run that ended well is kept, and only when the key is the same after it. A damaged entry is
//! none. Kept in the hub's cache: at most MAX entries and MAX_BYTES together, the longest unused leave first.
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Raise it when the check runs other commands, or what is kept changes.
const FORMAT: u32 = 1;
const MAX: usize = 24;
const MAX_BYTES: u64 = 32 << 20;
/// The files of the project the check copies; nothing else of the folder goes in.
pub const FILES: [&str; 3] = ["kicad_pro", "kicad_pcb", "kicad_dru"];

/// A run's outcome: the stock KiCad's report as it wrote it, and what the export for 10.0 left out.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry { pub report: String, pub dropped: Vec<String> }

fn dir(cache: &Path) -> PathBuf { cache.join("stock-drc-kept") }

/// A program as it is on disk: its own files' real path, size and time of change (KiCad's kicad-cli is a small starter: the DRC is in the
/// `_pcbnew` library beside it, or in PlugIns on macOS). None when it cannot be told.
fn program(cli: &Path) -> Option<String> {
    let real = std::fs::canonicalize(cli).ok()?; let bin = real.parent()?;
    let mut v = vec![];
    for d in [bin.to_path_buf(), bin.parent()?.join("PlugIns")] {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if e.path() != real && !n.starts_with("kicad-cli") && !n.starts_with("_pcbnew") { continue }
            let m = std::fs::metadata(e.path()).ok()?; let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
            v.push(format!("{} {} {}", e.path().display(), m.len(), t.as_nanos()));
        }
    }
    v.sort(); Some(v.join("\n"))
}
/// What the person's KiCad settings add to a check: path variables and language, and the footprint tables. (The rest is windows, colours
/// and tools, which KiCad writes again as it runs.)
pub fn settings() -> String { settings_in(&crate::plat::dirs::kicad_config_roots().into_iter().map(PathBuf::from).collect::<Vec<_>>()) }
fn settings_in(roots: &[PathBuf]) -> String {
    let mut s = String::new();
    for r in roots { for v in ["10.0", "10.99"] {
        let d = r.join(v);
        if let Some(j) = std::fs::read_to_string(d.join("kicad_common.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
            // (nothing set reads the same as no file: KiCad writes one on its first run)
            let (vars, lang) = (&j["environment"]["vars"], j["system"]["language"].as_str().unwrap_or(""));
            if vars.as_object().is_some_and(|v| !v.is_empty()) || !matches!(lang, "" | "Default") { s += &format!("{} {vars} {lang}\n", d.display()) }
        }
        if let Ok(t) = std::fs::read_to_string(d.join("fp-lib-table")) { s += &format!("{} {t}\n", d.display()) }
    } }
    let mut env: Vec<String> = std::env::vars_os().filter_map(|(k, v)| { let k = k.to_string_lossy().into_owned(); (k.starts_with("KICAD") || k.starts_with("LC_") || k.starts_with("LANG")).then(|| format!("{k}={}", v.to_string_lossy())) }).collect();
    env.sort(); s + &env.join("\n")
}
/// The key of a check of `<dir>/<stem>.*`. None: not to be kept, since a file cannot be read, or the board draws text with the system's
/// fonts, which are not in any of this.
pub fn key(dir: &Path, stem: &str, clis: &[(&Path, &str)], settings: &str) -> Option<String> {
    let mut h = Sha256::new(); let mut part = |name: &str, b: &[u8]| { h.update(format!("{name} {}\n", b.len())); h.update(b) };
    part("format", &FORMAT.to_le_bytes()); part("name", stem.as_bytes());
    for (cli, version) in clis { part("version", version.as_bytes()); part("program", program(cli)?.as_bytes()) }
    part("settings", settings.as_bytes());
    for ext in FILES {
        match crate::plat::read_file(dir.join(format!("{stem}.{ext}"))) {
            Ok(b) => { if ext == "kicad_pcb" && b.windows(7).any(|w| w == b"(face \"") { return None } part(ext, &b) }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => part("none", ext.as_bytes()),
            Err(_) => return None,
        }
    }
    Some(hex::encode(h.finalize()))
}
fn sum(body: &str) -> String { hex::encode(Sha256::digest(body.as_bytes())) }
/// The entry under a key; one that is not whole is removed and is none.
pub fn get(cache: &Path, key: &str) -> Option<Entry> {
    let f = dir(cache).join(key); let t = std::fs::read_to_string(&f).ok()?;
    let e = (|| { let (s, body) = t.split_once('\n')?; if s != sum(body) { return None } let (d, report) = body.split_once('\n')?; Some(Entry { dropped: serde_json::from_str(d).ok()?, report: report.into() }) })();
    if e.is_none() { let _ = std::fs::remove_file(&f); }
    // (used now: the longest unused leave first)
    else if let Ok(o) = std::fs::OpenOptions::new().write(true).open(&f) { let _ = o.set_modified(std::time::SystemTime::now()); }
    e
}
/// Keep an entry, written whole or not at all, then drop what is over the bounds. A full disk only means it runs again.
pub fn put(cache: &Path, key: &str, e: &Entry) {
    let body = format!("{}\n{}", serde_json::to_string(&e.dropped).unwrap_or_default(), e.report);
    if body.len() as u64 > MAX_BYTES / 4 { return }
    if crate::ckpt::write_atomic(&dir(cache).join(key), &[sum(&body).as_bytes(), b"\n", body.as_bytes()]).is_err() { return }
    let mut v: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(dir(cache)).into_iter().flatten().flatten().filter_map(|e| { let m = e.metadata().ok()?; Some((m.modified().ok()?, m.len(), e.path())) }).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    let mut total = 0;
    for (i, (_, n, p)) in v.iter().enumerate() { total += n; if i >= MAX || total > MAX_BYTES { let _ = std::fs::remove_file(p); } }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn len(c: &Path) -> (usize, u64) { std::fs::read_dir(dir(c)).unwrap().flatten().fold((0, 0), |(n, b), e| (n + 1, b + e.metadata().unwrap().len())) }
    #[test] fn kept_reports_are_bounded_and_the_longest_unused_leave_first() {
        let c = crate::plat::tmp::dir("kept"); let old = |k: &str, s: u64| std::fs::OpenOptions::new().write(true).open(dir(&c).join(k)).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(s)).unwrap();
        let e = |n: usize| Entry { report: "r".repeat(n), dropped: vec!["rule 'a'\nb".into()] };
        for i in 0..MAX { put(&c, &format!("k{i}"), &e(9)); old(&format!("k{i}"), 1000 - i as u64); }
        assert_eq!(get(&c, "k0"), Some(e(9)), "as it was, and used now");
        put(&c, "new", &e(9)); assert_eq!(len(&c).0, MAX); assert!(get(&c, "k0").is_some() && get(&c, "k1").is_none());
        put(&c, "big", &e(MAX_BYTES as usize / 4)); assert!(get(&c, "big").is_none(), "one too large is not kept");
        for i in 0..6 { put(&c, &format!("m{i}"), &e(7 << 20)) } assert!(len(&c).1 <= MAX_BYTES);
        std::fs::write(dir(&c).join("bad"), "x\n[]\n{}").unwrap(); assert!(get(&c, "bad").is_none() && !dir(&c).join("bad").exists());
    }
    #[test] fn the_settings_that_count_are_in_the_key_and_the_others_are_not() {
        let r = crate::plat::tmp::dir("kept-settings"); let d = r.join("10.0"); std::fs::create_dir_all(&d).unwrap(); let s = || settings_in(&[r.to_path_buf()]);
        let common = |t: &str| std::fs::write(d.join("kicad_common.json"), t).unwrap();
        let none = s(); common(r#"{"environment":{"vars":{}},"system":{"language":"Default"},"session":{"a":1}}"#); assert_eq!(s(), none, "KiCad's first run writes this");
        common(r#"{"environment":{"vars":{"LIB":"/a"}}}"#); let a = s(); assert_ne!(a, none);
        common(r#"{"environment":{"vars":{"LIB":"/a"}},"session":{"a":2}}"#); assert_eq!(s(), a);
        std::fs::write(d.join("fp-lib-table"), "(x)").unwrap(); assert_ne!(s(), a);
    }
}
