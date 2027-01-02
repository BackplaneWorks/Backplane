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
        let Ok(t) = crate::plat::read_text(&f) else { continue };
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
// Only accept the standard first child, with the entire version inside the prefix.
fn board_header(mut reader: impl std::io::Read) -> Option<u64> {
    let mut buf = [0; 128];
    reader.read_exact(&mut buf).ok()?;
    let text = std::str::from_utf8(&buf).ok()?;
    let rest = text.strip_prefix("(kicad_pcb")?.trim_start().strip_prefix("(version ")?;
    let (digits, _) = rest.split_once(')')?;
    if digits.len() != 8 || !digits.bytes().all(|b| b.is_ascii_digit()) { return None }
    digits.parse().ok()
}

fn saved_version(file: &str) -> Option<u64> {
    if file.ends_with(".kicad_pcb") {
        if let Some(v) = crate::plat::open_file(file).ok().and_then(board_header) { return Some(v) }
    }
    file_version(&crate::plat::read_text(file).ok()?)
}

#[cfg(test)]
#[test]
fn only_clear_board_headers_take_the_short_read() {
    let mut bytes = b"(kicad_pcb\r\n\t(version 20241229)".to_vec();
    bytes.resize(100_000, b' ');
    let mut input = bytes.as_slice();
    assert_eq!(board_header(&mut input), Some(20241229));
    assert_eq!(bytes.len() - input.len(), 128);
    for head in ["(kicad_sch (version 20241229)", "(kicad_pcb (version 20241229", "(kicad_pcb (version 20241229x)", "(kicad_pcb (other) (version 20241229)"] {
        assert_eq!(board_header(format!("{head:200}").as_bytes()), None);
    }
    assert_eq!(board_header(&bytes[..30]), None);
}

/// The files a save of `doc` may write, each with its format, taken before the save for `upgraded`.
pub async fn formats(doc: &str) -> Vec<(String, u64)> {
    let doc = doc.to_string();
    tokio::task::spawn_blocking(move || files_of(&doc).into_iter().filter_map(|f| saved_version(&f).map(|v| (f, v))).collect()).await.unwrap_or_default()
}
/// The line for a save that is done, from `formats` before it. Read from the files: whether an older format is kept differs between KiCads.
pub async fn upgraded(before: Vec<(String, u64)>) -> Option<String> {
    tokio::task::spawn_blocking(move || {
        let newer: Vec<(u64, u64)> = before.iter().filter_map(|(f, old)| saved_version(f).filter(|new| new > old).map(|new| (*old, new))).collect();
        upgrade_line(&newer.iter().map(|(old, _)| *old).collect::<Vec<_>>(), newer.iter().map(|(_, new)| *new).max()?)
    }).await.ok()?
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
/// Whether KiCad says a save wrote nothing (bp.12.3 / batch 7: AS_OK, its status message "not modified: ..."); older runtimes always write.
pub fn wrote_nothing(reply: &Value) -> bool { reply["message"]["_status"].as_str().is_some_and(|s| s.starts_with("not modified")) }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[tokio::test] async fn a_save_is_said_to_upgrade_only_what_it_did() {
        let dir = std::env::temp_dir().join(format!("bp-save-format-{}", std::process::id())); std::fs::create_dir_all(&dir).unwrap();
        let at = |n: &str| dir.join(n).to_string_lossy().into_owned();
        let head = |kind: &str, v: u64, rest: &str| format!("(kicad_{kind} (version {v}) (generator \"x\") {rest:200})");
        let (board, root, sub) = (at("b.kicad_pcb"), at("b.kicad_sch"), at("sub.kicad_sch"));
        let names = "(property \"Sheetfile\" \"sub.kicad_sch\")";
        std::fs::write(&board, head("pcb", 20241229, "")).unwrap();
        std::fs::write(&root, head("sch", 20250114, names)).unwrap();
        std::fs::write(&sub, head("sch", 20231120, "")).unwrap();
        // the format is kept
        let was = formats(&board).await; assert_eq!(was, [(board.clone(), 20241229)]);
        std::fs::write(&board, head("pcb", 20241229, "(net 1)")).unwrap();
        assert_eq!(upgraded(was).await, None);
        // it is not
        let was = formats(&board).await;
        std::fs::write(&board, head("pcb", 20261031, "")).unwrap();
        assert!(upgraded(was).await.unwrap().contains("(version 20241229 to 20261031)"));
        // of a schematic, only the sheet that was written anew
        let was = formats(&root).await; assert_eq!(was.len(), 2);
        std::fs::write(&root, head("sch", 20261130, names)).unwrap();
        assert!(upgraded(was).await.unwrap().contains("(version 20250114 to 20261130)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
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
}
