//! What a thread's instructions and tool list are built on, chosen once when its session starts and kept (`prompt.pick.<thread>`): a choice
//! that changed between two turns would change the start of every request, and the provider would read the whole conversation anew instead of
//! from its cache. A thread whose session began before there was such a record goes on as it did then: no record is the choice with nothing set.
use super::prompt;
use serde_json::{json, Value};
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
    /// For a thread that names no model: the provider and the model its CLI was going to run, where that could be known ("" else).
    pub provider: String,
    pub model: String,
}
impl Pick {
    /// The setting's value; "" when nothing is set (no event is written for it).
    pub fn text(&self) -> String {
        let kind = if self.code { "code" } else if self.hw { "hw" } else { "" };
        if !self.model.is_empty() { format!("{kind}|{}|{}", self.provider, self.model) } else { kind.into() }
    }
    pub fn read(s: &str) -> Pick {
        let mut p = s.splitn(3, '|'); let kind = p.next().unwrap_or("");
        Pick { code: kind == "code", hw: kind == "hw", provider: p.next().unwrap_or("").into(), model: p.next().unwrap_or("").into() }
    }
    /// The model the text is chosen by: the thread's own; it names none: the one kept for this provider.
    pub fn runs<'a>(&'a self, provider: &str, model: &'a str) -> &'a str { if model.is_empty() && self.provider == provider { &self.model } else { model } }
    /// The choice in force: the one kept; none kept in a session under way: the one with nothing set; before a session: what it would be now.
    pub fn now(kept: &str, begun: bool, fresh: impl FnOnce() -> Pick) -> Pick { if begun || !kept.is_empty() { Pick::read(kept) } else { fresh() } }
    /// Chosen from the project's folder as it is now. Reads the disk.
    pub fn of_folder(main: &str, is_bot: bool) -> Pick {
        let cad = prompt::read_cad(main);
        let code = cad.code;
        let designs = cad.has_kicad() || cad.has_altium() || !cad.canonical.pro.is_empty() || prompt::has_mech_files(main);
        Pick { code, hw: !code && !designs && (!is_bot && prompt::is_greenfield_project(main) || prompt::intent_md_has_hardware_intent(main)), ..Pick::default() }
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

/// The model a picker's label of Claude's default names: "Default (recommended) · claude-opus-5-6".
fn of_label(about: &Value) -> String {
    about["claude"]["labels"]["default"].as_str().and_then(|l| l.rsplit_once(" \u{b7} ")).map(|x| x.1.trim()).filter(|m| m.starts_with("claude-") && !m.contains(char::is_whitespace)).unwrap_or("").into()
}
/// The model the settings files Claude reads name, the closest first: a file's `ANTHROPIC_MODEL`, then `env`'s (this process's), then a file's `model`.
fn of_settings(files: &[std::path::PathBuf], env: &str) -> String {
    let vs: Vec<Value> = files.iter().filter_map(|f| serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()).collect();
    let one = |s: Option<&str>| s.map(str::trim).filter(|m| !m.is_empty() && *m != "default").map(str::to_string);
    vs.iter().find_map(|v| one(v["env"]["ANTHROPIC_MODEL"].as_str())).or_else(|| one(Some(env))).or_else(|| vs.iter().find_map(|v| one(v["model"].as_str()))).unwrap_or_default()
}

impl super::Agents {
    /// The model a thread that names none will run, "" where it cannot be known. `account`: the saved account it runs under ("": the CLI's own login), whose
    /// default is the one its own catalog names; `isolated`: Claude does not read the person's settings.
    async fn default_model(&self, provider: &str, cwd: &str, account: &str, isolated: bool) -> String {
        if provider != "claude" { return String::new() }
        if !account.is_empty() {
            let inv: Value = serde_json::from_str(&self.world().await.setting("accounts.inventory")).unwrap_or_default();
            let row = inv["profiles"].as_array().into_iter().flatten().find(|p| p["id"] == account && p["provider"] == "claude").and_then(|p| p["catalog"].as_array()?.iter().find(|c| c["id"] == "default").cloned());
            return of_label(&json!({"claude":{"labels":{"default":row.unwrap_or_default()["label"]}}}))
        }
        if !isolated {
            let live = !self.cli.test_mode();
            let user = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|_| live).map(std::path::PathBuf::from).unwrap_or_else(|| Path::new(&self.host.user_home).join(".claude"));
            let files = [Path::new(cwd).join(".claude/settings.local.json"), Path::new(cwd).join(".claude/settings.json"), user.join("settings.json")];
            let env = if live { std::env::var("ANTHROPIC_MODEL").unwrap_or_default() } else { String::new() };
            let set = tokio::task::spawn_blocking(move || of_settings(&files, &env)).await.unwrap_or_default();
            if !set.is_empty() { return set }
        }
        of_label(&crate::settings::models::info_value()["about"])
    }
    /// The model the thread's instructions are chosen by: its own, or what its CLI runs when it names none (`Pick::now`'s rule for which answer counts).
    pub(super) async fn model_that_runs(&self, th: &str, cwd: &str, provider: &str, model: &str, isolated: bool) -> String {
        if !model.is_empty() { return model.into() }
        let (kept, begun, bound) = { let w = self.world().await; (w.setting(&key(th)).to_string(), w.threads.get(th).is_some_and(|t| !t.session.is_empty()), w.setting(&crate::settings::accounts::binding_key(th, provider)).to_string()) };
        if begun || !kept.is_empty() { return Pick::read(&kept).runs(provider, "").into() }
        let account = serde_json::from_str::<Value>(&bound).ok().and_then(|b| b["id"].as_str().map(str::to_string)).unwrap_or_default();
        self.default_model(provider, cwd, &account, isolated).await
    }
    /// Before a process starts: a new session is chosen for and the choice kept; one that is resumed keeps what it has.
    pub(super) async fn pick_at_start(&self, th: &str, cwd: &str, session: &str, (provider, model): (&str, &str), account: &str, isolated: bool) {
        if !session.is_empty() { return }
        let is_bot = !self.world().await.bot(th).is_empty(); let runs = if model.is_empty() { self.default_model(provider, cwd, account, isolated).await } else { String::new() }; let cwd = cwd.to_string();
        let mut new = tokio::task::spawn_blocking(move || Pick::of_folder(&crate::files::kicad::canonical::main_of(&cwd), is_bot)).await.unwrap_or_default();
        if !runs.is_empty() { new.provider = provider.into(); new.model = runs }
        let new = new.text();
        if self.world().await.setting(&key(th)) != new {
            let ev = json!({"$":"SettingSet","key":key(th),"value":new,"at":super::now_s()});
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
        for p in [Pick::default(), Pick { provider: "claude".into(), model: "claude-opus-5-6".into(), ..Pick::default() }, Pick { code: true, provider: "claude".into(), model: "m|x".into(), ..Pick::default() }, Pick { code: true, ..Pick::default() }, Pick { hw: true, ..Pick::default() }] { assert_eq!(Pick::read(&p.text()), p) }
        assert_eq!(Pick::default().text(), "");
    }
    #[test] fn the_default_model_is_read_from_the_settings_and_the_label() {
        let label = |l: &str| of_label(&json!({"claude":{"labels":{"default":l}}}));
        assert_eq!(label("Default (recommended) \u{b7} claude-opus-5-6"), "claude-opus-5-6");
        for l in ["Claude Code's own default", "Default \u{b7} the best model", ""] { assert_eq!(label(l), "", "{l}") }
        let d = crate::plat::tmp::dir("pick-settings"); let f = |n: &str| d.join(n);
        put(&d, "near", r#"{"model":"default"}"#); put(&d, "far", r#"{"model":"sonnet"}"#); put(&d, "env", r#"{"model":"sonnet","env":{"ANTHROPIC_MODEL":"claude-opus-5-6"}}"#); put(&d, "bad", "{");
        assert_eq!(of_settings(&[f("near"), f("bad"), f("none"), f("far")], ""), "sonnet"); assert_eq!(of_settings(&[f("far")], "opus"), "opus");
        assert_eq!(of_settings(&[f("env")], "haiku"), "claude-opus-5-6"); assert_eq!(of_settings(&[f("near")], ""), "");
        let p = Pick { provider: "claude".into(), model: "claude-opus-5-6".into(), ..Pick::default() };
        assert_eq!((p.runs("claude", ""), p.runs("codex", ""), p.runs("claude", "haiku")), ("claude-opus-5-6", "", "haiku"));
    }
    #[test] fn the_intent_file_counts_unless_the_project_is_plainly_code() {
        const HW: &str = "# Goal\nA KiCad PCB with an RP2040.\n";
        assert!(prompt::has_hardware_intent(HW));
        let d = crate::plat::tmp::dir("pick-intent"); put(&d, ".backplane/intent.md", HW); put(&d, "notes.txt", "x");
        assert_eq!(Pick::of_folder(&d.to_string_lossy(), false), Pick { hw: true, ..Pick::default() }, "only its intent file");
        let c = crate::plat::tmp::dir("pick-intent-code"); put(&c, ".backplane/intent.md", HW); put(&c, "Cargo.toml", "[package]");
        assert_eq!(Pick::of_folder(&c.to_string_lossy(), false), Pick { code: true, ..Pick::default() });
        let e = crate::plat::tmp::dir("pick-empty");
        assert_eq!((Pick::of_folder(&e.to_string_lossy(), false), Pick::of_folder(&e.to_string_lossy(), true)), (Pick { hw: true, ..Pick::default() }, Pick::default()), "an empty folder, and a bot's");
    }
}
