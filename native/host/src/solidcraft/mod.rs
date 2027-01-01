//! SolidCraft (github.com/tangency-labs/solidcraft, Apache-2.0/MIT): the desktop's CAD pane and the hub's headless CAD program.
//!   - `runtime`: where its programs are (a managed install under `<home>/solidcraft/<version>`, else the system's), and the install of
//!     the pinned release (downloaded, checked against the digest pinned here and the release's SHA256SUMS, unpacked, moved into place).
//!   - `embed`: one GUI SolidCraft per project in the desktop's pane (`editor.solidcraft.*`, info `editor.solidcraft.<digest>`), started
//!     with its control channel on a port and a token the hub chose, so the hub (file follow) and the agent's MCP bridge reach that window.
//!   - `flatpak`: SolidCraft installed as a Flatpak, and the one way any SolidCraft program is started (`flatpak::launch`).
//!   - `render`: pictures of a model from `solidcraft-cli snapshot`, with no window (viewer_render).
//! The hub does no window work: the client adopts the program's window by its pid, as it does stock KiCad's.
pub mod catalog;
pub mod embed;
pub mod flatpak;
pub mod mechtab;
pub mod remote;
pub mod render;
pub mod runtime;
pub mod web;

use crate::hub::Hub;
use std::sync::Arc;

/// What SolidCraft opens, by extension without regard to case: its own designs, B-rep exchange files and meshes.
pub use crate::files::fm::CAD_EXTS as CAD_EXT;
/// Packed STEP is an import format. A plain STEP export must never replace its compressed source.
pub fn is_packed_step(path: &str) -> bool { ends(path, &[".stpz", ".stepz", ".step.gz", ".stp.gz"]) }
/// SolidCraft's own design files: the ones with a timeline and parameters to edit.
pub const DESIGN_EXT: &[&str] = &[".sc", ".solidcraft"];

fn ends(path: &str, exts: &[&str]) -> bool { let l = path.to_ascii_lowercase(); exts.iter().any(|e| l.len() > e.len() && l.ends_with(e)) }
/// Whether the desktop's CAD pane opens this file.
pub fn is_cad(path: &str) -> bool { ends(path, CAD_EXT) }
/// Whether this is a SolidCraft design (`.sc`, `.solidcraft`).
pub fn is_design(path: &str) -> bool { ends(path, DESIGN_EXT) }
/// Whether this is an imported CAD or mesh file.
pub fn is_import(path: &str) -> bool { is_cad(path) && !is_design(path) }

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
/// Whether `solidcraft-cli snapshot` is asked to draw this file: designs, plain, packed or XML STEP, OSD and STL. The other mesh and
/// exchange formats keep the hub's own mesher, and so does any file the CLI refuses (`render::snapshot`'s Err).
pub fn cli_reads(path: &str) -> bool { is_design(path) || is_packed_step(path) || ends(path, &[".step", ".stp", ".stpx", ".osd", ".stl"]) }

/// A SolidCraft command-line child (a render, a mesh for the viewer) dies with the hub that started it (Linux: SIGKILL when the starting
/// thread ends, PR_SET_PDEATHSIG): a big assembly's render (gigabytes, minutes) never runs on, orphaned, after the hub stops.
#[cfg(all(test, target_os = "linux"))]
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
    crate::files::kicad::solidread::set_solidcraft_hook(Box::new(move |file, out| {
        let cli = runtime::cli_path()?;
        if !crate::copy::on() { let _ = embed::seed_settings(&home); }
        let mut dirs = flatpak::around(file); dirs.push(out.into());
        let run = flatpak::launch(&cli, &flatpak::Start { env: &embed::data_env(&home), dirs: &dirs, ends: true, ..Default::default() });
        Some((run.program, run.args, run.env))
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
    fn packed_step_imports_keep_their_compound_suffix() {
        for file in ["case.stpZ", "case.STEPZ", "case.STEP.gz", "case.stp.GZ"] {
            assert!(is_packed_step(file) && is_import(file) && cli_reads(file));
            assert_eq!(catalog::stem(file), "case");
        }
        assert!(is_import("case.STPX") && cli_reads("case.stpx") && !is_packed_step("case.stpx"));
        assert!(!is_cad("case.stpxz") && !crate::files::fm::is_binary_cad("case.stpx"));
        assert!(is_import("case.OSD") && !is_packed_step("case.osd"));
        assert!(!is_cad("case.gz") && !is_cad("case.step.gz.bak"));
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
