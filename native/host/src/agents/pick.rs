//! What a thread's instructions and tool list are built on, chosen once when its session starts and kept (`prompt.pick.<thread>`): a choice
//! that changed between two turns would change the start of every request, and the provider would read the whole conversation anew instead of
//! from its cache. A thread whose session began before there was such a record goes on as it did then: no record is the choice with nothing set.
use super::prompt;
use std::path::Path;

pub const KEY: &str = "prompt.pick.";
pub fn key(thread: &str) -> String { format!("{KEY}{thread}") }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pick {
    /// Plainly a code project: a word of hardware in its `.backplane/intent.md` brings no CAD text and no CAD schema. The thread's own words and
    /// design files still do.
    pub code: bool,
    /// The empty folder or the intent file asked for the CAD text: it stays when the folder fills with code or the file changes.
    pub hw: bool,
}
impl Pick {
    /// The setting's value; "" when nothing is set (no event is written for it).
    pub fn text(&self) -> String { if self.code { "code".into() } else if self.hw { "hw".into() } else { String::new() } }
    pub fn read(s: &str) -> Pick { Pick { code: s == "code", hw: s == "hw" } }
    /// The choice in force: the one kept; none kept in a session under way: the one with nothing set; before a session: what it would be now.
    pub fn now(kept: &str, begun: bool, fresh: impl FnOnce() -> Pick) -> Pick { if begun || !kept.is_empty() { Pick::read(kept) } else { fresh() } }
    /// Chosen from the project's folder as it is now. Reads the disk.
    pub fn of_folder(main: &str, is_bot: bool) -> Pick {
        let cad = prompt::read_cad(main);
        let code = cad.code;
        let designs = cad.has_kicad() || cad.has_altium() || !cad.canonical.pro.is_empty() || prompt::has_mech_files(main);
        Pick { code, hw: !code && !designs && (!is_bot && prompt::is_greenfield_project(main) || prompt::intent_md_has_hardware_intent(main)) }
    }
}

/// What says that a folder holds a program.
const MANIFESTS: &[&str] = &["cargo.toml", "package.json", "pyproject.toml", "setup.py", "requirements.txt", "go.mod", "cmakelists.txt", "pom.xml", "build.gradle", "build.gradle.kts",
    "gemfile", "composer.json", "package.swift", "mix.exs", "deno.json", "pubspec.yaml"];
/// Folders and files of a device's project: its board may be still to come, so its intent file counts.
const DEVICE: &[&str] = &["firmware", "fw", "hardware", "hw", "pcb", "pcbs", "board", "boards", "electronics", "electrical", "kicad", "altium", "mech", "mechanical", "cad", "enclosure",
    "platformio.ini", "west.yml", "sdkconfig", "sdkconfig.defaults", "idf_component.yml"];
const DESIGNS: &[&str] = &[".kicad_pro", ".kicad_pcb", ".kicad_sch", ".prjpcb", ".pcbdoc", ".schdoc", ".sc", ".solidcraft", ".step", ".stp", ".stpz", ".stepz", ".fcstd", ".ino", ".ioc"];
const MOST: usize = 20_000;

/// Whether `root` is plainly a code project: a manifest at its root or one folder down, no design file as deep as the project's own list looks
/// (kicad/project.rs `found`) and nothing of a device beside it. In doubt (a folder too large to look through, one that cannot be read) it is not.
pub fn is_code(root: &Path) -> bool {
    let (mut manifest, mut seen, mut stack) = (false, 0usize, vec![(root.to_path_buf(), 1u8)]);
    while let Some((dir, depth)) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) { Ok(rd) => rd, Err(_) if depth == 1 => return false, Err(_) => continue };
        for e in rd.flatten() {
            seen += 1; if seen > MOST { return false }
            let name = e.file_name().to_string_lossy().into_owned();
            if crate::files::kicad::project::skip_walk_dir(&name) { continue }
            let name = name.to_ascii_lowercase();
            if depth == 1 && DEVICE.contains(&name.as_str()) || DESIGNS.iter().any(|x| name.ends_with(x)) { return false }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() { if depth < 4 && !crate::plat::tcc_protected_dir(&e.path()) { stack.push((e.path(), depth + 1)) } }
            else if depth <= 2 && MANIFESTS.contains(&name.as_str()) { manifest = true }
        }
    }
    manifest
}

impl super::Agents {
    /// Before a process starts: a new session is chosen for and the choice kept; one that is resumed keeps what it has.
    pub(super) async fn pick_at_start(&self, th: &str, cwd: &str, session: &str) {
        if !session.is_empty() { return }
        let is_bot = !self.world().await.bot(th).is_empty(); let cwd = cwd.to_string();
        let new = tokio::task::spawn_blocking(move || Pick::of_folder(&crate::files::kicad::canonical::main_of(&cwd), is_bot)).await.unwrap_or_default().text();
        if self.world().await.setting(&key(th)) != new {
            let ev = serde_json::json!({"$":"SettingSet","key":key(th),"value":new,"at":super::now_s()});
            if let Err(e) = self.hub.commit(&ev).await { eprintln!("agents: a thread's prompt choice was not kept: {e:#}") }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn put(d: &Path, rel: &str, body: &str) { let p = d.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, body).unwrap(); }

    #[test] fn only_a_folder_with_a_manifest_and_no_design_is_plainly_code() {
        for (n, files, code) in [
            ("root", &["Cargo.toml", "src/main.rs"][..], true), ("one-down", &["web/package.json", "docs/a.md"], true), ("deep-only", &["a/b/package.json"], false),
            ("no-manifest", &["notes.md"], false), ("empty", &[], false), ("intent-only", &[".backplane/intent.md"], false),
            ("board", &["package.json", "main.kicad_pro"], false), ("board-deep", &["package.json", "a/b/c/x.kicad_sch"], false), ("altium", &["package.json", "a/X.PrjPcb"], false),
            ("step", &["pyproject.toml", "parts/lid.STEP"], false), ("solidcraft", &["go.mod", "arm.sc"], false), ("mech", &["go.mod", "mech/readme.md"], false),
            ("firmware", &["package.json", "firmware/main.c"], false), ("arduino", &["CMakeLists.txt", "fan/fan.ino"], false),
            // a fixture deeper than the project's own list looks, and what a build made, are no designs
            ("fixture", &["Cargo.toml", "test/files/fixtures/plot/x.kicad_pcb"], true), ("built", &["Cargo.toml", "target/x.step"], true),
        ] {
            let d = crate::plat::tmp::dir(&format!("pick-{n}")); for f in files { put(&d, f, "x") }
            assert_eq!(is_code(&d), code, "{n}");
        }
        assert!(!is_code(Path::new("/nowhere/at/all")));
    }
    #[test] fn a_choice_reads_back_and_nothing_set_is_no_value() {
        for p in [Pick::default(), Pick { code: true, hw: false }, Pick { code: false, hw: true }] { assert_eq!(Pick::read(&p.text()), p) }
        assert_eq!(Pick::default().text(), "");
    }
    #[test] fn the_intent_file_counts_unless_the_project_is_plainly_code() {
        const HW: &str = "# Goal\nA KiCad PCB with an RP2040.\n";
        assert!(prompt::has_hardware_intent(HW));
        let d = crate::plat::tmp::dir("pick-intent"); put(&d, ".backplane/intent.md", HW); put(&d, "notes.txt", "x");
        assert_eq!(Pick::of_folder(&d.to_string_lossy(), false), Pick { code: false, hw: true }, "only its intent file");
        let c = crate::plat::tmp::dir("pick-intent-code"); put(&c, ".backplane/intent.md", HW); put(&c, "Cargo.toml", "[package]");
        assert_eq!(Pick::of_folder(&c.to_string_lossy(), false), Pick { code: true, hw: false });
        let e = crate::plat::tmp::dir("pick-empty");
        assert_eq!((Pick::of_folder(&e.to_string_lossy(), false), Pick::of_folder(&e.to_string_lossy(), true)), (Pick { code: false, hw: true }, Pick::default()), "an empty folder, and a bot's");
    }
}
