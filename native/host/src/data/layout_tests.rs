//! data/1 docking layout: the device store, its isolation from desktop sessions, the ops, the safety rules and the shapes.
use super::*;

struct Fx { dir: crate::plat::tmp::TempDir, root: String, st: crate::state::State }
// a Files tile draws its folder, which a Files page registers for the hub's disk watch: leave nothing behind for another test's poll
impl Drop for Fx { fn drop(&mut self) { crate::files::watch_dir::forget_root(&self.root) } }

fn fx() -> Fx {
    let d = crate::plat::tmp::dir("data-layout");
    let root = d.to_string_lossy().into_owned();
    std::fs::write(d.join("unit.kicad_pcb"), "(kicad_pcb)").unwrap();
    std::fs::write(d.join("unit.kicad_sch"), "(kicad_sch)").unwrap();
    std::fs::create_dir_all(d.join("mfg/rev1")).unwrap();
    std::fs::write(d.join("mfg/rev1/unit-F_Cu.gbr"), "%FSLAX46Y46*%M02*").unwrap();
    std::fs::create_dir_all(d.join("mech")).unwrap();
    std::fs::write(d.join("mech/case.step"), "ISO-10303-21;").unwrap();
    let mut st = crate::state::State::new();
    st.apply_line(&json!({"$":"ProjectCreated","id":"p","title":"Board","root":root,"at":1}).to_string());
    st.apply_line(&json!({"$":"ThreadCreated","id":"t","project":"p","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}).to_string());
    st.apply_line(&json!({"$":"ThreadCreated","id":"u","project":"p","title":"U","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3}).to_string());
    Fx { dir: d, root, st }
}

const DESKTOP: (f32, f32) = (1400.0, 900.0);

fn act(f: &Fx, store: &Store, device: &str, thread: &str, op: &str, p: Value, bounds: (f32, f32)) -> Result<Value, Refused> {
    let mut p = p;
    p["op"] = json!(op);
    super::act(&f.st, store, device, thread, op, &p, &f.root, "en", bounds)
}

/// Every string field of a reply that is not a plot key must hold no absolute path and not the project's folder.
fn no_absolute_paths(v: &Value, root: &str) {
    match v {
        Value::String(t) => { assert!(!t.starts_with('/') && !t.contains(root) && !t.contains(":\\"), "an absolute path in a reply: {t}") }
        Value::Array(a) => a.iter().for_each(|x| no_absolute_paths(x, root)),
        Value::Object(m) => m.values().for_each(|x| no_absolute_paths(x, root)),
        _ => {}
    }
}

#[test]
fn the_device_store_never_reads_or_writes_a_desktop_sessions_drafts() {
    let f = fx();
    let store = Store::new();
    // a desktop session on the same thread, with its own layout, page and a draft this module does not own
    let desktop = json!({"sel":"t","rid":7,"drafts":{"@view:t":"schematic","@view.at":format!("1|{}|", f.root),"@view.layout:t":"{\"version\":1,\"root\":null}","@composer:t":"secret words","other":"x"},"info":{"k":"v"},"panel":false});
    let before = desktop.clone();
    // 1. the synthetic session holds this device's own drafts only
    let s0 = session_for("t", None, "board", false);
    assert_eq!(s0["drafts"].as_object().unwrap().keys().cloned().collect::<Vec<_>>(), vec!["@view:t".to_string()]);
    assert!(s0["info"].as_object().unwrap().is_empty());
    let polluted = Entry { drafts: before["drafts"].as_object().unwrap().clone(), ..Default::default() };
    let s1 = session_for("t", Some(&polluted), "", false);
    let keys: Vec<_> = s1["drafts"].as_object().unwrap().keys().cloned().collect();
    assert!(keys.iter().all(|k| owned_key(k, "t")), "only the keys this module owns reach the hub's layout code: {keys:?}");
    assert!(!keys.contains(&"@composer:t".to_string()) && !keys.contains(&"other".to_string()) && !keys.contains(&"@view.at".to_string()));
    // 2. ops on the device's layout leave the desktop's session untouched, and what the store keeps is only its own keys
    act(&f, &store, "phone", "t", "add", json!({"kind":"gerbers","page":"board"}), DESKTOP).unwrap();
    act(&f, &store, "phone", "t", "add", json!({"kind":"mech"}), DESKTOP).unwrap();
    assert_eq!(desktop, before, "a device's ops never write a presenter session");
    let e = store.entry("phone", "t").unwrap();
    assert!(e.drafts.keys().all(|k| owned_key(k, "t")), "{:?}", e.drafts.keys().collect::<Vec<_>>());
    // 3. the desktop's own derived layout is not the device's: the device sees its layout, the desktop session still its schematic
    let dv = viewer::viewer_json(&f.st, &json!({}), &desktop).unwrap();
    assert_eq!(dv["layout"]["root"]["kind"], "schematic");
    assert_eq!(read(&f.st, &store, "phone", "t", DESKTOP, "", false, &f.root).unwrap()["tiles"].as_array().unwrap().len(), 3);
    // 4. another thread, another device: independent
    assert_eq!(read(&f.st, &store, "phone", "u", DESKTOP, "board", false, &f.root).unwrap()["tiles"].as_array().unwrap().len(), 1);
    assert_eq!(read(&f.st, &store, "tablet", "t", DESKTOP, "schematic", false, &f.root).unwrap()["tiles"].as_array().unwrap().len(), 1);
    // 5. a patch that tries to carry other drafts back is not stored
    let mut s = session_for("t", Some(&e), "", false);
    crate::session::patch::merge(&mut s, &json!({"drafts":{"@composer:t":"x","@view:other":"board"}}));
    assert!(s["drafts"].as_object().unwrap().contains_key("@composer:t"), "the merge itself is not the filter");
}

#[test]
fn multi_tile_layouts_survive_a_restart_and_go_with_a_revoked_or_expired_device() {
    let f = fx();
    let file = f.dir.join("viewer-layouts.json");
    let store = Store::open(Some(file.clone()));
    act(&f, &store, "d1", "t", "add", json!({"kind":"gerbers","page":"board"}), DESKTOP).unwrap();
    act(&f, &store, "d2", "t", "add", json!({"kind":"mech","source":"mech/case.step","page":"board"}), DESKTOP).unwrap();
    // a layout that is one tile again is the page: nothing of it stays on disk
    act(&f, &store, "d2", "t", "close", json!({"tile":"t2"}), DESKTOP).unwrap();
    store.flush();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("d1") && !text.contains("d2"), "{text}");
    assert!(!text.contains(&f.root), "no absolute path on disk either: {text}");
    assert!(!text.contains("@view.file") && text.contains("@view.layout:t"), "only the layout and the picked board are kept: {text}");
    // a hub restart: the same tree, the same rev, the same recency
    let back = Store::open(Some(file.clone()));
    let (a, b) = (store.entry("d1", "t").unwrap(), back.entry("d1", "t").unwrap());
    assert_eq!((a.drafts.get("@view.layout:t").cloned(), a.recent, a.rev), (b.drafts.get("@view.layout:t").cloned(), b.recent, b.rev));
    assert_eq!(read(&f.st, &back, "d1", "t", DESKTOP, "", false, &f.root).unwrap()["tiles"].as_array().unwrap().len(), 2);
    assert!(back.entry("d2", "t").is_none());
    // revoked: its entries and its file entry go; the hub token's stay; expired devices go at the next prune
    back.put("hub", "t", Entry { drafts: store.entry("d1", "t").unwrap().drafts, rev: 1, ..Default::default() });
    act(&f, &back, "d3", "t", "add", json!({"kind":"mech","source":"mech/case.step","page":"board"}), DESKTOP).unwrap();
    back.forget_device("d1");
    assert!(!std::fs::read_to_string(&file).unwrap().contains("d1"));
    back.flush();
    assert!(!std::fs::read_to_string(&file).unwrap().contains("hub"), "the hub token's layout is in memory only");
    back.prune_to(&["d3".to_string()], 1_000_000);
    assert!(back.entry("d3", "t").is_some() && back.entry("hub", "t").is_some());
    back.prune_to(&[], 2_000_000);
    assert!(back.entry("d3", "t").is_none() && back.entry("hub", "t").is_some(), "an unknown device is dropped, the hub token never");
    // a file that is not ours, or holds a single tile, is not read as a layout
    std::fs::write(&file, r#"{"devices":{"x":{"t":{"drafts":{"@view:t":"board","@composer:t":"no"},"recent":[],"rev":3}}}}"#).unwrap();
    assert_eq!(Store::open(Some(file)).len(), 0);
}

#[test]
fn sources_resolve_inside_the_project_or_are_refused() {
    let f = fx();
    let store = Store::new();
    for bad in ["../x", "a/../../x", "/etc/passwd", "C:\\x", "mfg\\rev1", "mfg/rev1\n", "mfg/rev1\0", "does/not/exist", "mfg/rev1/../../../x"] {
        let e = act(&f, &store, "d", "t", "add", json!({"kind":"gerbers","source":bad,"page":"board"}), DESKTOP).unwrap_err();
        assert_eq!(e.code, "invalidSource", "{bad:?}");
        let e = act(&f, &store, "d", "t", "overlay", json!({"tile":"t1","overlay":{"kind":"gerbers","source":bad}}), DESKTOP).unwrap_err();
        assert!(matches!(e.code, "invalidSource" | "notFound"), "{bad:?} {}", e.code);
        let e = act(&f, &store, "d", "t", "show", json!({"kind":"gerbers","source":bad,"page":"board"}), DESKTOP).unwrap_err();
        assert_eq!(e.code, "invalidSource", "{bad:?}");
    }
    // a symlink that leaves the project is a way out
    #[cfg(unix)]
    {
        let out = crate::plat::tmp::dir("data-layout-out");
        std::fs::write(out.join("f.gbr"), "x").unwrap();
        std::os::unix::fs::symlink(&*out, f.dir.join("escape")).unwrap();
        let e = act(&f, &store, "d", "t", "add", json!({"kind":"gerbers","source":"escape/f.gbr","page":"board"}), DESKTOP).unwrap_err();
        assert_eq!(e.code, "invalidSource");
    }
    // a file or folder inside the project is fine
    let ok = act(&f, &store, "d", "t", "add", json!({"kind":"gerbers","source":"mfg/rev1","page":"board"}), DESKTOP).unwrap();
    assert!(ok["tiles"].as_array().unwrap().iter().any(|t| t["source"] == "mfg/rev1"));
    no_absolute_paths(&ok, &f.root);
    // nothing was stored by a refusal
    assert_eq!(store.len(), 1);
}

// ---- review round: passive reads, the source-aware show, the file, the watch set, the boundary

#[test]
fn the_file_is_private_ordered_bounded_and_a_corrupt_one_is_kept() {
    let f = fx();
    let file = f.dir.join("viewer-layouts.json");
    let store = Store::open(Some(file.clone()));
    act(&f, &store, "d1", "t", "add", json!({"kind":"gerbers","page":"board"}), DESKTOP).unwrap();
    // memory only until a write: nothing is on disk from `act`
    assert!(!file.exists());
    store.flush();
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "device ids and relative paths are private"); }
    // nothing changed: nothing is written
    std::fs::remove_file(&file).unwrap();
    store.flush();
    assert!(!file.exists(), "an unchanged store writes nothing");
    // a later change writes the LATEST tree; a retired device is gone from the file the moment it is forgotten
    act(&f, &store, "d1", "t", "add", json!({"kind":"schematic"}), DESKTOP).unwrap();
    store.flush();
    assert_eq!(Store::open(Some(file.clone())).entry("d1", "t").unwrap().rev, store.entry("d1", "t").unwrap().rev);
    store.forget_device("d1");
    assert!(!std::fs::read_to_string(&file).unwrap().contains("d1"));
    // the limits hold for what is read back
    let two = r#"{"drafts":{"@view.layout:T":"{}"},"recent":[],"rev":1}"#;
    let mut devices = serde_json::Map::new();
    for i in 0..(DEVICES + 5) {
        let mut threads = serde_json::Map::new();
        for j in 0..(THREADS_PER_DEVICE + 3) { let t = format!("t{j}"); threads.insert(t.clone(), serde_json::from_str::<Value>(&two.replace("T", &t)).unwrap()); }
        devices.insert(format!("dev{i}"), Value::Object(threads));
    }
    let bin = f.dir.join("big.json");
    std::fs::write(&bin, json!({"version":1,"devices":devices}).to_string()).unwrap();
    let loaded = Store::open(Some(bin));
    assert!(loaded.len() <= DEVICES * THREADS_PER_DEVICE);
    let per: std::collections::BTreeMap<String, usize> = loaded.entries.lock().unwrap().keys().fold(Default::default(), |mut m, (d, _)| { *m.entry(d.clone()).or_default() += 1; m });
    assert!(per.len() <= DEVICES && per.values().all(|n| *n <= THREADS_PER_DEVICE), "{per:?}");
    // a file that is not JSON is copied aside, never silently dropped
    let broken = f.dir.join("broken.json");
    std::fs::write(&broken, "{\"devices\": ").unwrap();
    assert_eq!(Store::open(Some(broken.clone())).len(), 0);
    assert_eq!(std::fs::read_to_string(f.dir.join("broken.json.bad")).unwrap(), "{\"devices\": ");
}

#[cfg(unix)]
#[test]
fn a_saved_source_is_resolved_again_at_every_use_and_a_changed_link_is_not_followed() {
    let f = fx();
    let store = Store::new();
    // canonical: a link inside the project is stored as where it really is
    {
        std::os::unix::fs::symlink(f.dir.join("mfg/rev1"), f.dir.join("lnk")).unwrap();
        assert_eq!(safe_source(&f.root, "lnk").unwrap(), "mfg/rev1");
        assert_eq!(safe_source(&f.root, "./mfg/../mfg/rev1").unwrap_err().code, "invalidSource");
        // a layout kept with the link's own name (an older file, or one edited by hand), the link then pointed OUT of the project
        act(&f, &store, "d", "t", "add", json!({"kind":"gerbers","source":"mfg/rev1","page":"board"}), DESKTOP).unwrap();
        let mut e = store.entry("d", "t").unwrap();
        let text = e.drafts.get("@view.layout:t").unwrap().as_str().unwrap().replace("mfg/rev1", "swap");
        e.drafts.insert("@view.layout:t".into(), json!(text));
        store.put("d", "t", e);
        let out = crate::plat::tmp::dir("data-layout-out2");
        std::fs::write(out.join("f.gbr"), "x").unwrap();
        std::os::unix::fs::symlink(&*out, f.dir.join("swap")).unwrap();
        let r = read(&f.st, &store, "d", "t", DESKTOP, "", false, &f.root).unwrap();
        assert!(r["tiles"].as_array().unwrap().iter().any(|t| t["unavailable"] == true), "the tile whose source left the project says so: {r}");
        let set = watch_set_sources(&f.st, &store, "d", "t", DESKTOP, &f.root, "", false, false).unwrap();
        assert!(set.iter().all(|s| !s["path"].as_str().unwrap_or("").contains("swap") && !s["path"].as_str().unwrap_or("").contains(out.to_str().unwrap())), "never watched: {set:?}");
    }
}


#[test]
fn restart_keeps_the_last_changed_layout_when_the_device_fills() {
    let f = fx();
    let file = f.dir.join("viewer-layouts.json");
    let store = Store::open(Some(file.clone()));
    act(&f, &store, "d", "t", "add", json!({"kind":"gerbers","page":"board"}), DESKTOP).unwrap();
    let mut entry = store.entry("d", "t").unwrap();
    let layout = entry.drafts.remove("@view.layout:t").unwrap();
    for i in (1..THREADS_PER_DEVICE).rev() {
        let mut e = Entry::default();
        e.drafts.insert(format!("@view.layout:t{i}"), layout.clone());
        store.put("d", &format!("t{i}"), e);
    }
    act(&f, &store, "d", "t", "add", json!({"kind":"schematic"}), DESKTOP).unwrap();
    store.flush();
    let reopened = Store::open(Some(file));
    assert_eq!(reopened.len(), THREADS_PER_DEVICE);
    reopened.put("d", "new", Entry::default());
    assert!(reopened.entry("d", "t").is_some());
    assert!(reopened.entry("d", &format!("t{}", THREADS_PER_DEVICE - 1)).is_none());
}
