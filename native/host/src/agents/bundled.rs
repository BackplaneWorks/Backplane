//! Backplane's own skills (deploy/skills), compiled into the hub and written into each hub home at start, as
//! `<home>/bundled`: a Claude plugin (`.claude-plugin/plugin.json`, `skills/<name>/...`) that Claude loads with
//! `--plugin-dir` like KiStack, that the `$` popup lists under Backplane, and that every provider's prompt names
//! (`prompt::bundled_skills`), so Codex and the rest read its SKILL.md too. Nothing is fetched: a skill that needs
//! live data fetches it itself when it runs (sendcutsend's scripts/scs.py). A file of an older build that this one
//! no longer ships is removed; files are rewritten only when they differ.
use std::path::{Path, PathBuf};

const MANIFEST: &str = "{\"name\":\"backplane\",\"description\":\"Backplane's own skills\"}\n";

/// (path under `<home>/bundled`, contents)
pub const FILES: &[(&str, &str)] = &[
    ("skills/backplane-buy/SKILL.md", include_str!("../../../../deploy/skills/backplane-buy/SKILL.md")),
    ("skills/manufacturing-review/SKILL.md", include_str!("../../../../deploy/skills/manufacturing-review/SKILL.md")),
    ("skills/fab-spec/SKILL.md", include_str!("../../../../deploy/skills/fab-spec/SKILL.md")),
    ("skills/kicad-sim/SKILL.md", include_str!("../../../../deploy/skills/kicad-sim/SKILL.md")),
    ("skills/freecad/SKILL.md", include_str!("../../../../deploy/skills/freecad/SKILL.md")),
    ("skills/solidcraft-cad/SKILL.md", include_str!("../../../../deploy/skills/solidcraft-cad/SKILL.md")),
    ("skills/kicad-ipc/SKILL.md", include_str!("../../../../deploy/skills/kicad-ipc/SKILL.md")),
    ("skills/add-mcp-server/SKILL.md", include_str!("../../../../deploy/skills/add-mcp-server/SKILL.md")),
    ("skills/add-custom-skill/SKILL.md", include_str!("../../../../deploy/skills/add-custom-skill/SKILL.md")),
    ("skills/sendcutsend/SKILL.md", include_str!("../../../../deploy/skills/sendcutsend/SKILL.md")),
    ("skills/sendcutsend/scripts/scs.py", include_str!("../../../../deploy/skills/sendcutsend/scripts/scs.py")),
    ("skills/sendcutsend/scripts/scs_step.py", include_str!("../../../../deploy/skills/sendcutsend/scripts/scs_step.py")),
    ("skills/sendcutsend/scripts/scs_sheet.py", include_str!("../../../../deploy/skills/sendcutsend/scripts/scs_sheet.py")),
    ("skills/sendcutsend/examples/bracket.py", include_str!("../../../../deploy/skills/sendcutsend/examples/bracket.py")),
    ("skills/altium/SKILL.md", include_str!("../../../../deploy/skills/altium/SKILL.md")),
    ("skills/altium/reference.md", include_str!("../../../../deploy/skills/altium/reference.md")),
    ("skills/altium/write.md", include_str!("../../../../deploy/skills/altium/write.md")),
    ("skills/altium/recipes/close_document.pas", include_str!("../../../../deploy/skills/altium/recipes/close_document.pas")),
    ("skills/altium/recipes/ipc_batch_columns.txt", include_str!("../../../../deploy/skills/altium/recipes/ipc_batch_columns.txt")),
    ("skills/altium/recipes/libraries_find.pas", include_str!("../../../../deploy/skills/altium/recipes/libraries_find.pas")),
    ("skills/altium/recipes/new_documents.pas", include_str!("../../../../deploy/skills/altium/recipes/new_documents.pas")),
    ("skills/altium/recipes/open_project.pas", include_str!("../../../../deploy/skills/altium/recipes/open_project.pas")),
    ("skills/altium/recipes/outjob_run.pas", include_str!("../../../../deploy/skills/altium/recipes/outjob_run.pas")),
    ("skills/altium/recipes/pcb_add_track_via.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_add_track_via.pas")),
    ("skills/altium/recipes/pcb_autoroute.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_autoroute.pas")),
    ("skills/altium/recipes/pcb_board_outline.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_board_outline.pas")),
    ("skills/altium/recipes/pcb_delete.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_delete.pas")),
    ("skills/altium/recipes/pcb_drc.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_drc.pas")),
    ("skills/altium/recipes/pcb_from_schematic.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_from_schematic.pas")),
    ("skills/altium/recipes/pcb_list.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_list.pas")),
    ("skills/altium/recipes/pcb_list_area.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_list_area.pas")),
    ("skills/altium/recipes/pcb_move_component.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_move_component.pas")),
    ("skills/altium/recipes/pcb_polygon.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_polygon.pas")),
    ("skills/altium/recipes/pcb_update_from_sch.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_update_from_sch.pas")),
    ("skills/altium/recipes/pcb_violations.pas", include_str!("../../../../deploy/skills/altium/recipes/pcb_violations.pas")),
    ("skills/altium/recipes/pcblib_footprint.pas", include_str!("../../../../deploy/skills/altium/recipes/pcblib_footprint.pas")),
    ("skills/altium/recipes/pcblib_ipc_batch.pas", include_str!("../../../../deploy/skills/altium/recipes/pcblib_ipc_batch.pas")),
    ("skills/altium/recipes/pcblib_list.pas", include_str!("../../../../deploy/skills/altium/recipes/pcblib_list.pas")),
    ("skills/altium/recipes/project_netlist.pas", include_str!("../../../../deploy/skills/altium/recipes/project_netlist.pas")),
    ("skills/altium/recipes/save_document.pas", include_str!("../../../../deploy/skills/altium/recipes/save_document.pas")),
    ("skills/altium/recipes/sch_delete.pas", include_str!("../../../../deploy/skills/altium/recipes/sch_delete.pas")),
    ("skills/altium/recipes/sch_edit_component.pas", include_str!("../../../../deploy/skills/altium/recipes/sch_edit_component.pas")),
    ("skills/altium/recipes/sch_list_components.pas", include_str!("../../../../deploy/skills/altium/recipes/sch_list_components.pas")),
    ("skills/altium/recipes/sch_list_objects.pas", include_str!("../../../../deploy/skills/altium/recipes/sch_list_objects.pas")),
    ("skills/altium/recipes/sch_pcb_diff.pas", include_str!("../../../../deploy/skills/altium/recipes/sch_pcb_diff.pas")),
    ("skills/altium/recipes/sch_place_part.pas", include_str!("../../../../deploy/skills/altium/recipes/sch_place_part.pas")),
    ("skills/altium/recipes/sch_place_wire_label_power.pas", include_str!("../../../../deploy/skills/altium/recipes/sch_place_wire_label_power.pas")),
    ("skills/altium/recipes/schlib_list.pas", include_str!("../../../../deploy/skills/altium/recipes/schlib_list.pas")),
    ("skills/altium/recipes/schlib_symbol.pas", include_str!("../../../../deploy/skills/altium/recipes/schlib_symbol.pas")),
];

pub fn dir(home: &Path) -> PathBuf { home.join("bundled") }

/// Writes `p` only when it differs (kistack.rs installs the same way).
pub(crate) fn put(p: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if std::fs::read(p).ok().as_deref() == Some(bytes) { return Ok(()) }
    if let Some(d) = p.parent() { std::fs::create_dir_all(d)? }
    let tmp = p.with_extension("bp-new"); std::fs::write(&tmp, bytes)?; std::fs::rename(&tmp, p)
}

/// Removes every file under `at` that `keep` does not name, and the folders left empty.
pub(crate) fn sweep(root: &Path, at: &Path, keep: &[PathBuf]) {
    let Ok(rd) = std::fs::read_dir(at) else { return };
    for e in rd.flatten() {
        let p = e.path(); let Ok(t) = e.file_type() else { continue };
        if t.is_dir() { sweep(root, &p, keep); let _ = std::fs::remove_dir(&p); } // only when empty
        else if !keep.contains(&p) && p.strip_prefix(root).is_ok() { let _ = std::fs::remove_file(&p); }
    }
}

/// Folder name of a bundled entry (`skills/<name>/...` -> `<name>`).
fn skill_folder(rel: &str) -> &str {
    rel.strip_prefix("skills/").and_then(|r| r.split('/').next()).unwrap_or("")
}

/// Writes the skills into `<home>/bundled`, skipping any bundled skill folder in `disabled`; returns the folder, or None when it could not be written.
pub fn install_with_disabled(home: &Path, disabled: &[String]) -> Option<PathBuf> {
    let d = dir(home);
    let mut keep = vec![d.join(".claude-plugin/plugin.json")];
    let r: std::io::Result<()> = (|| {
        put(&keep[0], MANIFEST.as_bytes())?;
        for (rel, text) in FILES {
            let folder = skill_folder(rel);
            if !folder.is_empty() && disabled.iter().any(|x| x == folder) { continue }
            let p = d.join(rel); put(&p, text.as_bytes())?; keep.push(p);
        }
        Ok(())
    })();
    if let Err(e) = r { eprintln!("bundled skills: {}: {e}", d.display()); return None }
    sweep(&d, &d.join("skills"), &keep);
    Some(d)
}

/// Writes the skills into `<home>/bundled`; the folder, or None when it could not be written (the hub runs on without).
pub fn install(home: &Path) -> Option<PathBuf> { install_with_disabled(home, &[]) }

/// Each bundled skill: (name, description, SKILL.md path), for the prompt.
pub fn list(d: &Path) -> Vec<(String, String, String)> {
    catalog(d).into_iter().map(|(n, desc, p, _)| (n, desc, p)).collect()
}

/// Every bundled skill compiled in: `(name, description, SKILL.md path, raw SKILL.md text)`, even when disabled on disk.
pub fn catalog(d: &Path) -> Vec<(String, String, String, &'static str)> {
    FILES.iter().filter(|(rel, _)| rel.ends_with("/SKILL.md")).map(|(rel, text)| {
        let p = d.join(rel); let folder = rel.trim_end_matches("/SKILL.md").rsplit('/').next().unwrap_or("");
        let s = crate::agents::skills::parse_skill(text, folder, &p.to_string_lossy()); (s.name, s.description, s.path, *text)
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("bundled-{n}")) }

    #[test] fn the_skills_are_written_into_the_home_as_a_plugin_and_old_files_go() {
        let h = tmp("install");
        let stale = h.join("bundled/skills/gone/SKILL.md"); std::fs::create_dir_all(stale.parent().unwrap()).unwrap(); std::fs::write(&stale, "old").unwrap();
        let d = install(&h).unwrap();
        assert_eq!(d, h.join("bundled"));
        assert!(std::fs::read_to_string(d.join(".claude-plugin/plugin.json")).unwrap().contains("\"backplane\""));
        let md = std::fs::read_to_string(d.join("skills/sendcutsend/SKILL.md")).unwrap();
        assert!(md.starts_with("---\nname: sendcutsend\n"));
        assert!(d.join("skills/sendcutsend/scripts/scs.py").is_file() && d.join("skills/sendcutsend/scripts/scs_step.py").is_file());
        assert!(std::fs::read_to_string(d.join("skills/altium/SKILL.md")).unwrap().starts_with("---\nname: altium\n") && d.join("skills/altium/recipes/pcb_drc.pas").is_file());
        assert!(!stale.exists() && !h.join("bundled/skills/gone").exists(), "a skill an older build shipped is removed");
        let t0 = std::fs::metadata(d.join("skills/sendcutsend/SKILL.md")).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20)); install(&h).unwrap();
        assert_eq!(std::fs::metadata(d.join("skills/sendcutsend/SKILL.md")).unwrap().modified().unwrap(), t0, "an unchanged file is not rewritten");
        let l = list(&d); for name in ["backplane-buy", "manufacturing-review", "fab-spec", "kicad-sim", "freecad", "solidcraft-cad", "kicad-ipc", "add-mcp-server", "add-custom-skill", "altium", "sendcutsend"] {
            let (_, trigger, path) = l.iter().find(|s| s.0 == name).expect(name);
            assert!(!trigger.is_empty() && Path::new(path).is_file(), "{name}");
        }
        let d2 = install_with_disabled(&h, &["add-mcp-server".into()]).unwrap();
        assert!(!d2.join("skills/add-mcp-server/SKILL.md").exists(), "disabled bundled skill is swept");
        assert!(d2.join("skills/add-custom-skill/SKILL.md").is_file(), "other bundled skills remain");
        assert!(catalog(&d2).iter().any(|(n, _, _, raw)| n == "add-mcp-server" && raw.contains("mcp_add")), "catalog still knows disabled bundled skills");
        install_with_disabled(&h, &[]).unwrap();
        assert!(d2.join("skills/add-mcp-server/SKILL.md").is_file(), "re-enabled bundled skill is restored");
        let _ = std::fs::remove_dir_all(&h);
    }

    #[test] fn the_popup_and_the_turn_find_the_skill_under_backplane() {
        let h = tmp("scan"); let home = h.join("person"); std::fs::create_dir_all(&home).unwrap();
        install(&h.join("hub")).unwrap();
        let env = crate::agents::skills::Env { home: home.to_string_lossy().into(), hub_home: h.join("hub"), kistack: None, codex_home: None };
        let ss = crate::agents::skills::scan_all(&env, &h.to_string_lossy());
        let f = ss.iter().find(|f| f.name == "sendcutsend").expect("listed");
        assert_eq!((f.group.as_str(), f.kind), ("Backplane", crate::agents::skills::Kind::Hub));
        assert!(crate::agents::skills::prepare("$sendcutsend check the bracket", &ss, "codex", false).replace('\\', "/").contains("bundled/skills/sendcutsend/SKILL.md"), "Codex is told the file");
        assert!(crate::agents::skills::prepare("$sendcutsend check the bracket", &ss, "claude", false).starts_with("/sendcutsend"), "Claude loads it itself");
        let _ = std::fs::remove_dir_all(&h);
    }

    /// The skill's own tests (test/skills/sendcutsend: the helper on recorded copies of SendCutSend's files, no network;
    /// the DFM rules on the sample bracket and MDF panel), so the gate runs them. Skipped where there is no python3.
    #[test] fn the_sendcutsend_helper_passes_its_tests() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."); let dir = root.join("test/skills/sendcutsend");
        let py = ["python3", "/usr/bin/python3"].into_iter().find(|p| std::process::Command::new(p).arg("-V").output().map_or(false, |o| o.status.success()));
        let Some(py) = py else { eprintln!("skip: no python3"); return };
        let tmp = tmp("py");
        let o = std::process::Command::new(py).args(["-I", "-W", "ignore", "-m", "unittest", "discover", "-s"]).arg(&dir).current_dir(&tmp)
            .env("TMPDIR", &tmp).env("SCS_CACHE", tmp.join("never-used")).env_remove("SCS_LIVE").env_remove("SCS_OFFLINE").output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "the skill's tests failed:\n{err}");
        assert!(err.contains("OK"), "{err}");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
