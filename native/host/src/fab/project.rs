//! A project's fab, picked once: `.backplane/fab-profile.json` in the project's design root, `{fab, kind, options, rev_seen}`. Until it is
//! picked the fab is the one Backplane orders from and the kind and options are the project's board fab file's (the first board kind
//! among its `*.fab.json`), else a rigid board with the copper layers and thickness of its KiCad board. A sidecar of Backplane's own:
//! nothing is written into a KiCad file.
use super::model::{Opts, KINDS};
use serde_json::{json, Value};
use std::path::Path;

pub const FILE: &str = ".backplane/fab-profile.json";

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub fab: String,
    pub kind: String,
    pub options: Value,
    /// where it comes from: "picked" (the file), "fab.json" (a board fab file), "board" (the KiCad board), "default"
    pub by: String,
    /// the profile revision the project last acknowledged (0: none), for "changed since" marks
    pub rev_seen: u64,
    /// the fab file it came from, if any
    pub from: String,
    /// which limits DRC holds the board to: "free" (the fab's base price, the default) or "extra" (what it makes for more)
    pub tier: String,
}
impl Choice {
    pub fn opts(&self) -> Opts { Opts::from(&self.options) }
    pub fn json(&self) -> Value { json!({"fab": self.fab, "kind": self.kind, "options": self.opts().json(), "by": self.by, "rev_seen": self.rev_seen, "from": self.from, "tier": self.tier}) }
}

/// Copper layers and thickness of a KiCad board (its `(layers ...)` and `(general (thickness ...))`), read from its head.
pub fn board_opts(text: &str) -> Value {
    let mut o = json!({});
    if let Some(i) = text.find("(layers") {
        let block = &text[i..]; let end = block.find("\n\t)").or_else(|| block.find("\n  )")).unwrap_or(block.len().min(20000));
        let n = block[..end].lines().filter(|l| { let l = l.trim(); l.starts_with('(') && l.split('"').nth(1).map_or(false, |n| n.ends_with(".Cu")) }).count();
        if n > 0 { o["layers"] = json!(n) }
    }
    if let Some(i) = text.find("(thickness ") { if let Some(v) = text[i + 11..].split(')').next().and_then(|s| s.trim().parse::<f64>().ok()) { o["thickness_mm"] = json!(v) } }
    if let Some(f) = super::finish::in_pcb(text).and_then(|f| super::finish::from_kicad(&f)) { o["finish"] = json!(f) }
    o
}

/// The project's choice. `fab_files` are its fab files as (path, text) (settings::fab::find_fab), `board` its KiCad board's text.
pub fn choice_in(root: &Path, fab_files: &[(String, String)], board: &str, default_fab: &str) -> Choice {
    if let Some(v) = std::fs::read_to_string(root.join(FILE)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        let fab = v["fab"].as_str().unwrap_or("").to_string(); let kind = v["kind"].as_str().unwrap_or("pcb");
        if !fab.is_empty() {
            return Choice { fab, kind: if KINDS.contains(&kind) { kind.into() } else { "pcb".into() }, options: v.get("options").cloned().unwrap_or(json!({})), by: "picked".into(), rev_seen: v["rev_seen"].as_u64().unwrap_or(0), from: FILE.into(), tier: tier_of(v["tier"].as_str().unwrap_or("")) }
        }
    }
    for (path, text) in fab_files {
        let Ok(v) = serde_json::from_str::<Value>(text) else { continue };
        let kind = v["kind"].as_str().unwrap_or("");
        if KINDS.contains(&kind) && v["order"] != json!(false) {
            // a finish the fab file does not choose is the board's KiCad stackup's (else lead-free HASL, Opts' default)
            let mut options = v.get("options").cloned().unwrap_or(json!({}));
            if let Some(o) = super::finish::fill(kind, &options, board_opts(board)["finish"].as_str()) { options = o }
            return Choice { fab: default_fab.into(), kind: kind.into(), options, by: "fab.json".into(), rev_seen: 0, from: path.clone(), tier: "free".into() }
        }
    }
    let b = board_opts(board);
    let by = if b.as_object().map_or(true, |m| m.is_empty()) { "default" } else { "board" };
    Choice { fab: default_fab.into(), kind: "pcb".into(), options: b, by: by.into(), rev_seen: 0, from: String::new(), tier: "free".into() }
}

pub fn tier_of(s: &str) -> String { if s == "extra" { "extra".into() } else { "free".into() } }

/// Keep the person's pick (and what revision they have seen). Refused on a copy.
pub fn write(root: &Path, previous: &Choice, fab: &str, kind: &str, options: &Value, tier: &str, rev_seen: u64) -> Result<(), String> {
    if crate::copy::on() { return Err(crate::copy::HOME_ONLY.into()) }
    if !KINDS.contains(&kind) { return Err(format!("{kind} is not a board kind (one of {})", KINDS.join(", "))) }
    let mut p = root.join(FILE);
    // Replace the target, keeping a project's link to shared settings in place.
    if p.is_symlink() {
        match crate::plat::fs::canonicalize(&p) {
            Ok(target) => p = target,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {} // write through a dangling link below
            Err(e) => return Err(e.to_string()),
        }
    }
    let existing = match std::fs::metadata(&p) {
        Ok(m) if m.is_file() => true,
        Ok(_) => return Err(format!("{FILE} is not a regular file")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.to_string()),
    };
    if previous.by != "picked" && existing {
        let loaded = crate::kept::or_aside(&p, |bytes| {
            let v = serde_json::from_slice::<Value>(bytes).ok()?;
            (!v["fab"].as_str()?.is_empty()).then_some(())
        });
        if loaded.is_some() { return Err(format!("{FILE} changed. Reopen the fab panel before saving.")) }
        if p.try_exists().map_err(|e| e.to_string())? { return Err(format!("Could not set aside {FILE}")) }
    }
    let text = serde_json::to_string_pretty(&json!({"fab": fab, "kind": kind, "options": options, "tier": tier_of(tier), "rev_seen": rev_seen})).unwrap() + "\n";
    if p.is_symlink() { return std::fs::write(&p, text).map_err(|e| e.to_string()) }
    crate::files::syncsafe::write_atomic(&p, text.as_bytes()).map_err(|e| e.to_string())
}

#[test]
fn a_broken_pick_survives_saving_defaults() {
    let root = crate::plat::tmp::dir("fab-broken-pick");
    let file = root.join(FILE);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let original = r#"{"fab":"custom","options":{"layers":6"#;
    std::fs::write(&file, original).unwrap();
    let c = choice_in(&root, &[], "", "default");
    write(&root, &c, "new", &c.kind, &c.options, &c.tier, 1).unwrap();
    assert_eq!(choice_in(&root, &[], "", "default").fab, "new");
    assert_eq!(crate::kept::aside(file.parent().unwrap()), [("fab-profile.json".to_string(), original.as_bytes().to_vec())]);
}

#[cfg(unix)]
#[test]
fn a_linked_profile_stays_linked() {
    let root = crate::plat::tmp::dir("fab-linked");
    let file = root.join(FILE);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("shared.json", &file).unwrap();
    for fab in ["first", "second"] {
        let c = choice_in(&root, &[], "", "default");
        write(&root, &c, fab, &c.kind, &c.options, &c.tier, 1).unwrap();
        assert!(file.is_symlink());
        assert_eq!(choice_in(&root, &[], "", "default").fab, fab);
    }
}
