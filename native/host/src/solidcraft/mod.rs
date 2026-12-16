//! SolidCraft (github.com/tangency-labs/solidcraft, Apache-2.0/MIT): the desktop's CAD pane and the hub's headless CAD program.
//!   - `runtime`: where its programs are (a managed install under `<home>/solidcraft/<version>`, else the system's), and the install of
//!     the pinned release (downloaded, checked against the digest pinned here and the release's SHA256SUMS, unpacked, moved into place).
//!   - `embed`: one GUI SolidCraft per project in the desktop's pane (`editor.solidcraft.*`, info `editor.solidcraft.<digest>`), started
//!     with its control channel on a port and a token the hub chose, so the hub (file follow) and the agent's MCP bridge reach that window.
//!   - `render`: pictures of a model from `solidcraft-cli snapshot`, with no window (viewer_render).
//! The hub does no window work: the client adopts the program's window by its pid, as it does stock KiCad's.
pub mod catalog;
pub mod embed;
pub mod remote;
pub mod render;
pub mod runtime;
pub mod web;

use crate::hub::Hub;
use std::sync::Arc;

/// What SolidCraft opens, by extension without regard to case: its own designs, B-rep exchange files and meshes.
pub const CAD_EXT: &[&str] = &[".sc", ".solidcraft", ".step", ".stp", ".iges", ".igs", ".stl", ".3mf", ".obj", ".glb"];
/// SolidCraft's own design files: the ones with a timeline and parameters to edit.
pub const DESIGN_EXT: &[&str] = &[".sc", ".solidcraft"];
/// Meshes: triangles only, measured but not edited as solids.
pub const MESH_EXT: &[&str] = &[".stl", ".3mf", ".obj", ".glb"];

fn ends(path: &str, exts: &[&str]) -> bool { let l = path.to_ascii_lowercase(); exts.iter().any(|e| l.len() > e.len() && l.ends_with(e)) }
/// Whether the desktop's CAD pane opens this file.
pub fn is_cad(path: &str) -> bool { ends(path, CAD_EXT) }
/// Whether this is a SolidCraft design (`.sc`, `.solidcraft`).
pub fn is_design(path: &str) -> bool { ends(path, DESIGN_EXT) }
/// Whether this is an imported non-design CAD/mesh file (`.step`, `.stp`, `.iges`, `.igs`, `.stl`, `.3mf`, `.obj`, `.glb`).
pub fn is_import(path: &str) -> bool { is_cad(path) && !is_design(path) }
/// Whether this is a mesh file.
pub fn is_mesh(path: &str) -> bool { ends(path, MESH_EXT) }

/// Classify whether a `document.inspect` / `inspect_design` JSON reply represents real unsaved
/// user edits (`Ok(true)`) versus a clean document or an untouched imported file (`Ok(false)`).
/// Fails closed (`Err`) when the `dirty` flag is missing or non-boolean.
///
/// SolidCraft imports non-`.sc` files (`.step`, `.stp`, `.iges`, `.igs`, `.stl`, `.3mf`, `.obj`,
/// `.glb`) into an in-memory document with `path: null` and `dirty: true`, `undo: 0`, `redo: 0`,
/// `active_sketch: null`, `params: []`, `sketches: []`, `marker: >= 1`. Viewing or orbiting an
/// untouched import must not trip the unsaved-edits guard; any actual modification (feature/param
/// edit, undo/redo history, active sketch, or revision change after import) — or any incomplete
/// inspection reply or unconfirmed import provenance — fails closed and trips the guard.
pub fn has_unsaved_user_edits(
    inspect: &serde_json::Value,
    opened_file: Option<&str>,
    baseline_rev: Option<u64>,
) -> Result<bool, String> {
    use serde_json::Value;
    let dirty = inspect
        .get("dirty")
        .and_then(Value::as_bool)
        .ok_or_else(|| "inspect_design omitted dirty flag".to_string())?;
    if !dirty {
        return Ok(false);
    }
    let path = inspect
        .get("path")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    // A saved `.sc` design reporting `dirty: true` always has real unsaved user edits.
    if path.is_some() {
        return Ok(true);
    }
    // Require affirmative import provenance: either we know an import file was opened, or (when no
    // file path is known) the document has a positive timeline marker (an import BaseFeature; blank
    // unsaved designs have marker == 0). Any known non-import file fails closed.
    let confirmed_import = match opened_file {
        Some(f) if !f.is_empty() => is_import(f),
        _ => inspect.get("marker").and_then(Value::as_u64).is_some_and(|m| m >= 1),
    };
    if !confirmed_import {
        return Ok(true);
    }
    // Fail closed when any required inspection field is missing or has an unexpected type.
    let Some(undo) = inspect.get("undo").and_then(Value::as_u64) else {
        return Ok(true);
    };
    let Some(redo) = inspect.get("redo").and_then(Value::as_u64) else {
        return Ok(true);
    };
    let Some(active_sketch) = inspect.get("active_sketch") else {
        return Ok(true);
    };
    let Some(params) = inspect.get("params").and_then(Value::as_array) else {
        return Ok(true);
    };
    let Some(sketches) = inspect.get("sketches").and_then(Value::as_array) else {
        return Ok(true);
    };
    let rev_moved = match baseline_rev {
        Some(base) => match inspect.get("revision").and_then(Value::as_u64) {
            Some(cur) => cur != base,
            None => return Ok(true),
        },
        None => false,
    };
    Ok(undo > 0
        || redo > 0
        || !active_sketch.is_null()
        || !params.is_empty()
        || !sketches.is_empty()
        || rev_moved)
}
/// Whether `solidcraft-cli snapshot` is asked to draw this file: designs, STEP and STL (seen drawn by 0.50.0+). The other mesh and
/// exchange formats keep the hub's own mesher, and so does any file the CLI refuses (`render::snapshot`'s Err).
pub fn cli_reads(path: &str) -> bool { ends(path, &[".sc", ".solidcraft", ".step", ".stp", ".stl"]) }

/// A SolidCraft command-line child (a render, a mesh for the viewer) dies with the hub that started it (Linux: SIGKILL when the starting
/// thread ends, PR_SET_PDEATHSIG): a big assembly's render (gigabytes, minutes) never runs on, orphaned, after the hub stops.
pub fn die_with_hub(c: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    unsafe { use std::os::unix::process::CommandExt; c.pre_exec(|| { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL); Ok(()) }); }
    #[cfg(not(target_os = "linux"))]
    let _ = c;
}
/// [`die_with_hub`] for a tokio child.
pub fn die_with_hub_tokio(c: &mut tokio::process::Command) {
    #[cfg(target_os = "linux")]
    unsafe { c.pre_exec(|| { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL); Ok(()) }); }
    #[cfg(not(target_os = "linux"))]
    let _ = c;
}

pub fn start(hub: &Arc<Hub>) {
    let home = hub.cfg.home.clone();
    crate::files::kicad::solidread::set_solidcraft_hook(Box::new(move || {
        let cli = runtime::cli_path()?;
        if !crate::copy::on() { let _ = embed::seed_settings(&home); }
        Some((cli, embed::data_env(&home)))
    }));
    runtime::start(hub);
    embed::start(hub);
    remote::start(hub);
    web::start(hub);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extensions() {
        for p in ["a.step", "A.STP", "mech/case.sc", "x.solidcraft", "p.iges", "p.igs", "m.stl", "m.3mf", "m.obj", "m.GLB"] { assert!(is_cad(p), "{p}"); }
        for p in ["a.kicad_pcb", "notes.md", "step", ".sc", "a.scad", "a.step.bak"] { assert!(!is_cad(p), "{p}"); }
        assert!(is_design("a.SC") && !is_design("a.step"));
        for p in ["a.step", "A.STP", "p.iges", "p.igs", "m.stl", "m.3mf", "m.obj", "m.GLB"] { assert!(is_import(p), "{p}"); }
        for p in ["mech/case.sc", "x.solidcraft", "a.kicad_pcb", "notes.md"] { assert!(!is_import(p), "{p}"); }
        assert!(is_mesh("a.stl") && !is_mesh("a.step"));
        assert!(cli_reads("a.stp") && cli_reads("a.sc") && cli_reads("a.stl") && !cli_reads("a.glb"));
    }
    #[test]
    fn untouched_imports_are_not_unsaved_user_edits() {
        use serde_json::json;
        // Clean .sc design
        assert_eq!(has_unsaved_user_edits(&json!({"path": "/p/a.sc", "dirty": false, "undo": 0, "redo": 0}), Some("/p/a.sc"), None).unwrap(), false);
        // Dirty .sc design is ALWAYS real user edits even with undo == 0
        assert_eq!(has_unsaved_user_edits(&json!({"path": "/p/a.sc", "dirty": true, "undo": 0, "redo": 0}), Some("/p/a.sc"), None).unwrap(), true);
        // Untouched STEP / mesh import (SolidCraft reports path: null, dirty: true, undo: 0, redo: 0, marker >= 1)
        let untouched = json!({
            "path": null, "dirty": true, "undo": 0, "redo": 0, "marker": 1,
            "active_sketch": null, "params": [], "sketches": [], "revision": 3
        });
        for imp in ["/p/a.step", "/p/a.stp", "/p/a.iges", "/p/a.stl", "/p/a.3mf", "/p/a.obj", "/p/a.glb"] {
            assert_eq!(has_unsaved_user_edits(&untouched, Some(imp), Some(3)).unwrap(), false, "{imp}");
        }
        assert_eq!(has_unsaved_user_edits(&untouched, None, None).unwrap(), false);
        // Incomplete inspection or unconfirmed import provenance MUST fail closed (Ok(true))!
        assert_eq!(has_unsaved_user_edits(&json!({"dirty": true, "undo": 0}), Some("/p/a.step"), None).unwrap(), true);
        assert_eq!(has_unsaved_user_edits(&json!({"path": null, "dirty": true, "undo": 0, "redo": 0, "marker": 0, "active_sketch": null, "params": [], "sketches": []}), None, None).unwrap(), true);
        assert_eq!(has_unsaved_user_edits(&untouched, Some("/p/a.sc"), None).unwrap(), true);
        // Missing revision when baseline_rev is provided fails closed
        assert_eq!(has_unsaved_user_edits(&json!({"path": null, "dirty": true, "undo": 0, "redo": 0, "active_sketch": null, "params": [], "sketches": []}), Some("/p/a.step"), Some(3)).unwrap(), true);
        // Real edits on an imported STEP trip the guard
        assert_eq!(has_unsaved_user_edits(&json!({"path": null, "dirty": true, "undo": 1, "redo": 0, "marker": 2, "active_sketch": null, "params": [], "sketches": [], "revision": 4}), Some("/p/a.step"), Some(3)).unwrap(), true);
        // Edit then undo (redo > 0) trips the guard
        assert_eq!(has_unsaved_user_edits(&json!({"path": null, "dirty": true, "undo": 0, "redo": 1, "marker": 1, "active_sketch": null, "params": [], "sketches": [], "revision": 5}), Some("/p/a.step"), Some(3)).unwrap(), true);
        // Active sketch trips the guard
        assert_eq!(has_unsaved_user_edits(&json!({"path": null, "dirty": true, "undo": 0, "redo": 0, "marker": 1, "active_sketch": 2, "params": [], "sketches": []}), Some("/p/a.step"), None).unwrap(), true);
        // Added user parameter trips the guard
        assert_eq!(has_unsaved_user_edits(&json!({"path": null, "dirty": true, "undo": 0, "redo": 0, "marker": 1, "active_sketch": null, "params": [{"name": "w"}], "sketches": []}), Some("/p/a.step"), None).unwrap(), true);
        // Revision advance after import (e.g. hiding/moving without undo) trips the guard
        assert_eq!(has_unsaved_user_edits(&json!({"path": null, "dirty": true, "undo": 0, "redo": 0, "marker": 1, "active_sketch": null, "params": [], "sketches": [], "revision": 4}), Some("/p/a.step"), Some(3)).unwrap(), true);
        // Missing undo fails closed (treats dirty: true as real edits)
        assert_eq!(has_unsaved_user_edits(&json!({"path": null, "dirty": true}), Some("/p/a.step"), None).unwrap(), true);
        // Missing dirty flag fails closed with Err
        assert!(has_unsaved_user_edits(&json!({"path": null, "undo": 0}), Some("/p/a.step"), None).is_err());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn a_cli_child_dies_with_the_thread_that_started_it() {
        let pid = std::thread::spawn(|| {
            let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, "sleep"); c.arg("30");
            die_with_hub(&mut c);
            c.spawn().unwrap().id()
        }).join().unwrap();
        let gone = (0..100).any(|_| { std::thread::sleep(std::time::Duration::from_millis(20)); !crate::plat::proc::alive(pid) || std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |s| s.contains(") Z ")) });
        assert!(gone, "the child outlived the thread (and so would outlive the hub)");
    }
}
