//! What a save writes besides the change it is for. KiCad's GUI rewrites documents nobody changed: an unmodified schematic saved is
//! upgraded to the runtime's format (Collar's collar_main.kicad_sch: 20260306 -> 20261025, 15,776 lines, its symbol paths re-keyed and
//! implied junctions given fresh UUIDs on every save) while KiCad says unmodified throughout (DMS_UNMODIFIED, no change in the co-edit
//! log); and a board opened in the GUI carries its load-time 3D model migration (coedit::LOAD_MIGRATION). So the hub never saves a document
//! KiCad says is unmodified, and a save that does go into a file older than the runtime's format says so, a line in its result and in
//! the commit Backplane makes, so a diff that is mostly KiCad's is not taken for the edit (integrator, Nov 14; bp.12.3 / batch 7 make
//! an unmodified save write nothing, the hub does not depend on it).
use serde_json::{json, Value};
use std::path::Path;

/// The `(version N)` near the top of a .kicad_pcb / .kicad_sch, None when unreadable.
pub fn file_version(text: &str) -> Option<u64> {
    let head: String = text.chars().take(4096).collect();
    let i = head.find("(version ")? + "(version ".len();
    head[i..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}
/// The files a save of `doc` writes: the board, or the schematic and every sheet beside it.
pub fn files_of(doc: &str) -> Vec<String> {
    if doc.ends_with(".kicad_pcb") { return vec![doc.to_string()] }
    // the root and the sheets it names (each sheet's "Sheetfile", relative to the file naming it: Hubble_DK keeps its sheets in sheets/)
    let mut v = vec![doc.to_string()]; let mut i = 0;
    while i < v.len() && v.len() < 400 {
        let f = v[i].clone(); i += 1;
        let Ok(t) = std::fs::read_to_string(&f) else { continue };
        let dir = Path::new(&f).parent().map(Path::to_path_buf).unwrap_or_default();
        for name in sheet_files(&t) {
            let p = norm_rel_join(&dir, &name);
            if !v.contains(&p) { v.push(p) }
        }
    }
    v
}
/// Join `name` onto `dir` while normalizing redundant `.` components so sub-sheet deduplication works across `./sheets/a.kicad_sch` and `sheets/a.kicad_sch`.
fn norm_rel_join(dir: &Path, name: &str) -> String {
    let mut out = dir.to_path_buf();
    for comp in Path::new(name).components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => { out.pop(); }
            other => out.push(other),
        }
    }
    out.to_string_lossy().into_owned()
}
/// The sheet files a schematic names (its sheets' "Sheetfile" properties).
pub fn sheet_files(text: &str) -> Vec<String> {
    text.match_indices("(property \"Sheetfile\" \"").filter_map(|(i, m)| { let rest = &text[i + m.len()..]; rest.find('"').map(|e| rest[..e].to_string()) }).collect()
}
/// The line a save says when it upgrades the files' format: (oldest version among them, the runtime's), None when all are current.
pub fn upgrade_line(versions: &[u64], runtime: u64) -> Option<String> {
    let old = versions.iter().copied().filter(|v| *v > 0 && *v < runtime).min()?;
    Some(format!("KiCad also upgraded the file format in this save (version {old} to {runtime}): most of the diff is KiCad's rewrite, not the edit."))
}
/// The same for a document about to be saved through the open KiCad (`route`): the runtime's own format from GetCapabilities.
pub async fn upgrade_of(route: &super::embed::GuiRoute, doc: &str) -> Option<String> {
    let caps = super::embed::gui_call(route, "kiapi.backplane.GetCapabilities", json!({})).await;
    let field = if doc.ends_with(".kicad_pcb") { "board_file_version" } else { "schematic_file_version" };
    let runtime = caps["message"][field].as_u64().or_else(|| caps["message"][field].as_str().and_then(|s| s.parse().ok()))?;
    let files = files_of(doc);
    let versions = tokio::task::spawn_blocking(move || files.iter().filter_map(|f| std::fs::read_to_string(f).ok().and_then(|t| file_version(&t))).collect::<Vec<u64>>()).await.ok()?;
    upgrade_line(&versions, runtime)
}
/// Whether the open KiCad says `document` (a DocumentSpecifier) is modified; Err when KiCad could not be probed or returned an unknown state (fail-closed callers refuse).
pub async fn modified_result(route: &super::embed::GuiRoute, document: &Value) -> Result<bool, String> {
    let o = super::embed::gui_call(route, "kiapi.common.commands.GetDocumentModifiedState", json!({"document": document})).await;
    if o["ok"] != true {
        return Err(o["error"].as_str().unwrap_or("GetDocumentModifiedState failed").to_string());
    }
    match o["message"]["state"].as_str() {
        Some("DMS_MODIFIED") => Ok(true),
        Some("DMS_UNMODIFIED") => Ok(false),
        other => Err(format!("unexpected modified state: {:?}", other)),
    }
}
/// Whether the open KiCad says `document` (a DocumentSpecifier) is modified; None when it cannot say (an older runtime: the save goes on).
pub async fn modified(route: &super::embed::GuiRoute, document: &Value) -> Option<bool> {
    modified_result(route, document).await.ok()
}
/// Whether KiCad says a save wrote nothing (bp.12.3 / batch 7: AS_OK, its status message "not modified: ..."); older runtimes always write.
pub fn wrote_nothing(reply: &Value) -> bool { reply["message"]["_status"].as_str().is_some_and(|s| s.starts_with("not modified")) }
/// A board's or schematic's save refused by the Symbol Editor (an upstream KiCad bug: its SaveDocument handler answers before checking the
/// document is its own, so with a new, unsaved symbol open it refuses every save: fork fix 93d03b6527, bp.12.4 / batch 7): said in words the
/// person can act on, else the error as it is.
/// A board's or schematic's save refused because KiCad's Symbol Editor is open (upstream KiCad keeps its API handlers in pointer order and
/// the Symbol Editor's SaveDocument refuses before checking the document is its own: an open Symbol Editor with no library symbol loaded,
/// even an empty one, refuses everyone's saves; fork fix 93d03b6527, bp.12.4). Keyed on the document, not the runtime: a fixed runtime never
/// answers this for a board or schematic, so there this is inert; a real Symbol Editor save keeps KiCad's own words.
pub fn explain_save_error(err: &str, board_or_schematic: bool) -> String {
    if board_or_schematic && err.contains("the open symbol has no library yet") {
        return format!("KiCad's Symbol Editor took this save (a KiCad bug, fixed in the next Backplane KiCad): while it is open with no library symbol loaded, it refuses every save. Close KiCad's Symbol Editor (or load a library symbol in it), then save again. (KiCad: {err})")
    }
    err.to_string()
}
/// Whether a SaveDocument message is for a board or a schematic (its document type, else the file it names).
pub fn saves_design(msg: &serde_json::Value, path: &str) -> bool {
    match msg["document"]["type"].as_str() { Some(t) => t == "DOCTYPE_PCB" || t == "DOCTYPE_SCHEMATIC", None => path.ends_with(".kicad_pcb") || path.ends_with(".kicad_sch") }
}
/// What a skipped save says.
pub const NOTHING_CHANGED: &str = "nothing to save: KiCad says the document is unmodified, and a save would write only KiCad's own rewrite of it (its file format, its load-time changes), so it was not saved";

/// The viewer loaded `path`, or itself wrote it, at its mtime now. A later agent write of the file is then newer than this copy.
pub fn remember_disk(path: &str) {
    if path.is_empty() { return }
    let Ok(t) = std::fs::metadata(path).and_then(|m| m.modified()) else { return };
    super::follow::viewer_loaded(path, t);
}
/// A save of the viewer's copy over a file that changed on disk after the viewer loaded it. `unsaved`: the viewer still has edits of its own.
/// True would replace the newer file. Pure.
pub fn clobber(loaded: std::time::SystemTime, disk: Option<std::time::SystemTime>, unsaved: bool) -> bool {
    unsaved && disk.is_some_and(|d| d > loaded)
}
/// Why a save of `path` must not go ahead: the file on disk is newer than the copy the viewer loaded, an agent wrote it since, and the viewer
/// still has unsaved edits. None when a save may replace the file.
pub fn refuse_over_newer(path: &str, unsaved: bool) -> Option<String> {
    if path.is_empty() || !unsaved { return None }
    let wrote = super::follow::wrote_time(path)?;
    let loaded = super::follow::loaded_time(path)?;
    if wrote <= loaded { return None }
    let disk = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if !clobber(loaded, disk, true) { return None }
    Some(format!("not saved: {path} changed on disk after the viewer opened it, and the viewer still has unsaved edits. Saving would replace the newer file. Reload the file from disk."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test] fn the_files_format_and_the_upgrade_line() {
        assert_eq!(file_version("(kicad_sch\n\t(version 20260306)\n\t(generator \"eeschema\")"), Some(20260306));
        assert_eq!(file_version("(kicad_pcb (version 20241229) (generator pcbnew)"), Some(20241229));
        assert_eq!(file_version("nothing"), None);
        assert_eq!(upgrade_line(&[20261025, 20260306], 20261025).unwrap(), "KiCad also upgraded the file format in this save (version 20260306 to 20261025): most of the diff is KiCad's rewrite, not the edit.");
        assert_eq!(upgrade_line(&[20261025], 20261025), None, "current: nothing to say");
        assert_eq!(sheet_files("(sheet (property \"Sheetname\" \"P\") (property \"Sheetfile\" \"sheets/Power.kicad_sch\"))"), ["sheets/Power.kicad_sch"]);
        let refused = "KiCad answered AS_BAD_REQUEST: the open symbol has no library yet; use SaveCopyOfDocument with a path to save it";
        let said = explain_save_error(refused, true);
        assert!(said.starts_with("KiCad's Symbol Editor took this save") && said.contains("Close KiCad's Symbol Editor (or load a library symbol in it), then save again") && said.ends_with(&format!("(KiCad: {refused})")));
        assert_eq!(explain_save_error(refused, false), refused, "the Symbol Editor's own save: KiCad's words");
        assert_eq!(explain_save_error("no answer", true), "no answer");
        assert!(saves_design(&json!({"document": {"type": "DOCTYPE_PCB"}}), "") && saves_design(&json!({"document": {"type": "DOCTYPE_SCHEMATIC"}}), ""));
        assert!(!saves_design(&json!({"document": {"type": "DOCTYPE_SYMBOL"}}), "/p/x.kicad_pcb") && saves_design(&json!({}), "/p/x.kicad_sch") && !saves_design(&json!({}), "/p/x.kicad_sym"));
        assert!(wrote_nothing(&json!({"ok": true, "message": {"_status": "not modified: nothing written"}})) && !wrote_nothing(&json!({"ok": true, "message": {}})));
        assert_eq!(norm_rel_join(Path::new("/p/board"), "./sheets/power.kicad_sch"), norm_rel_join(Path::new("/p/board"), "sheets/power.kicad_sch"));
    }
    #[test] fn a_save_does_not_replace_a_file_that_changed_after_the_viewer_opened_it() {
        use std::time::{Duration, SystemTime};
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let t1 = t0 + Duration::from_secs(30);
        assert!(clobber(t0, Some(t1), true), "unsaved edits and a newer file: saving would lose the newer file");
        assert!(!clobber(t0, Some(t1), false), "nothing unsaved: the view reloads the file");
        assert!(!clobber(t1, Some(t0), true), "the viewer's copy is the newer one");
        assert!(!clobber(t0, None, true));
        let d = crate::plat::tmp::dir("save-newer");
        let pcb = d.join("a.kicad_pcb");
        std::fs::write(&pcb, "(kicad_pcb old)\n").unwrap();
        let p = pcb.to_string_lossy().into_owned();
        remember_disk(&p);
        assert!(refuse_over_newer(&p, true).is_none(), "nobody has written it since the viewer loaded it");
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&pcb, "(kicad_pcb agent)\n").unwrap();
        super::super::follow::note_board("t-save-newer", &p);
        let why = refuse_over_newer(&p, true).expect("the agent's write is newer");
        assert!(why.contains("changed on disk") && why.contains(&p), "{why}");
        assert!(refuse_over_newer(&p, false).is_none(), "no unsaved edits: do not block a reload");
        remember_disk(&p);
        assert!(refuse_over_newer(&p, true).is_none(), "the viewer took the newer file");
    }
}
