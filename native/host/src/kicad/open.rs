//! Open in KiCad (0.14's `kicad-open`, server/kicad's `KiCad.open`): exactly what the thread's viewer shows, in the KiCad that sits beside
//! the hub's `kicad-cli` (ipc::runtime), detached so it outlives the hub and is never signalled by it. The client sends its viewer key
//! (`<kind>|<root>|<file>`; else the hub uses the client's last `viewer.state` report): the board editor on the board shown (a board shown
//! with viewer_show or from another project included), the schematic editor on the schematic; a page that names no file opens its folder's
//! project board or schematic, resolved as the viewer resolves it (a hardware project's main checkout, canonical::design_root). With nothing
//! on show it says so. Every outcome is a line in the thread too (ActivityLogged, kind `kicad`).
use super::project::{self, Files};
use crate::hub::Hub;
use serde_json::json;
use std::{path::{Path, PathBuf}, process::Stdio, sync::Arc};

/// Which program on which file: ("kicad", the project) | ("pcbnew", the board) | ("eeschema", the schematic). None: no design here.
pub fn pick(f: &Files) -> Option<(&'static str, String)> {
    let has = |p: &str| !p.is_empty() && Path::new(p).is_file();
    if has(&f.pro) { Some(("kicad", f.pro.clone())) } else if has(&f.pcb) { Some(("pcbnew", f.pcb.clone())) } else if has(&f.sch) { Some(("eeschema", f.sch.clone())) } else { None }
}
/// The program beside `cli` (an install's bin/, a macOS bundle's Contents/MacOS, /usr/bin): `tool`, else `tool.exe`.
pub fn program(cli: &str, tool: &str) -> Option<PathBuf> {
    let dir = Path::new(cli).parent()?;
    [tool.to_string(), format!("{tool}.exe")].into_iter().map(|n| dir.join(n)).find(|p| p.is_file())
}
/// Start `tool` on `file`, detached: its own group, no pipes, the hub's working folder never held. Waited for off the hub's threads, so no zombie stays.
pub fn launch(bin: &Path, file: &str) -> Result<(), String> {
    let mut _permit = super::geomguard::begin_launch();
    super::geomguard::fence_deferred(&mut _permit);
    let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, bin);
    c.arg(file).current_dir(Path::new(file).parent().unwrap_or(Path::new("/"))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::plat::proc::own_group(&mut c);
    let mut child = c.spawn().map_err(|e| format!("could not start {}: {e}", bin.display()))?;
    drop(_permit);
    crate::plat::proc::adopt(child.id(), false);
    note_detached(&super::ipc::pro_of(&super::canonical::route(file)), child.id(), file);
    std::thread::spawn(move || { let _ = child.wait(); });
    Ok(())
}
/// The KiCads this hub started detached (Open in KiCad), by project: (pid, the file it opened). Such a KiCad has no API server, so an
/// agent's change through the headless server reaches the files but not its window, and its next save would replace the change.
static DETACHED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (u32, String)>>> = std::sync::OnceLock::new();
fn detached() -> &'static std::sync::Mutex<std::collections::HashMap<String, (u32, String)>> { DETACHED.get_or_init(Default::default) }
pub fn note_detached(pro: &str, pid: u32, file: &str) { if !pro.is_empty() { detached().lock().unwrap().insert(pro.to_string(), (pid, file.to_string())); } }
/// The detached KiCad still open on `pro` (pid, file), forgotten once it has exited.
pub fn detached_open(pro: &str) -> Option<(u32, String)> {
    let mut m = detached().lock().unwrap();
    match m.get(pro).cloned() { Some((pid, f)) if crate::plat::proc::alive(pid) => Some((pid, f)), Some(_) => { m.remove(pro); None } None => None }
}
/// What the person and the agent are told when an agent changed `file` through the headless server while a detached KiCad has it open.
pub fn detached_warning(file: &str) -> String {
    let name = Path::new(file).file_name().and_then(|n| n.to_str()).unwrap_or(file);
    format!("KiCad is open in its own window on {name} and doesn't show this change: revert/reload it there before you save, or your save replaces the agent's edit")
}

/// Open in KiCad on Backplane's own runtime, on a computer where it has never run: KiCad 10's first-run "KiCad Setup" wizard (a modal
/// over everything, bp-win Nov 17) would ask about (1) settings: import a previous version's, or start from defaults, shown when the
/// version's folder has no kicad_common.json; (2) libraries: default tables, import or blank, shown only when the global tables are not
/// valid (Backplane KiCad seeds its own default tables before it asks, global-tables-seeded); (3) privacy: KiCad's update checks (KiCad
/// and the plugin manager) and anonymous crash reporting, shown until both prompts are marked seen. The seed answers each: (1) defaults,
/// nothing imported (a kicad_common.json of our own); (2) left to the runtime's own seeding; (3) both prompts marked seen with KiCad's and
/// the plugin manager's update checks off and no crash-reporting opt-in file written (data collection stays off). Only into our own
/// runtime's config version folder (10.99 for the fork), only when it has no kicad_common.json, never into a stock KiCad's (10.0 ...):
/// that one's first run is the person's. Some(the folder) when written.
pub fn seed_first_run(config_root: &Path, version: &str) -> Option<PathBuf> {
    if !super::libtables::backplane_version(version) { return None }
    let dir = config_root.join(super::libtables::settings_version(version)?);
    if dir.join("kicad_common.json").exists() { return None }
    std::fs::create_dir_all(&dir).ok()?;
    let common = json!({"meta": {"filename": "kicad_common.json", "version": 7},
        "do_not_show_again": {"data_collection_prompt": true, "update_check_prompt": true},
        "input": {"center_on_zoom": false}, "system": {"first_run_shown": true}});
    std::fs::write(dir.join("kicad_common.json"), serde_json::to_string_pretty(&common).ok()?).ok()?;
    let kicad = dir.join("kicad.json");
    if !kicad.exists() {
        let k = json!({
            "meta": {"filename": "kicad.json", "version": 0},
            "appearance": {"color_theme": bp_kicad_core::ae_theme::DARK_THEME_NAME},
            "system": {"check_for_kicad_updates": false},
            "pcm": {"check_for_updates": false}
        });
        std::fs::write(&kicad, serde_json::to_string_pretty(&k).ok()?).ok()?;
    }
    let _ = super::ae_theme::sync_dir_for_mode(&dir, "dark", true);
    eprintln!("kicad open: {} had no settings: seeded so KiCad's first-run wizard does not ask (defaults, update checks off, no data collection)", dir.display());
    Some(dir)
}

/// The whole request on known paths: what was opened ("pcbnew /x/b.kicad_pcb"), or why not.
pub fn open_in(cli: &str, root: &str) -> Result<String, String> {
    let Some((tool, file)) = pick(&project::read(root)) else { return Err("no KiCad project here".into()) };
    run(cli, tool, &file)
}
fn run(cli: &str, tool: &str, file: &str) -> Result<String, String> {
    if cli.is_empty() { return Err("KiCad was not found: set its path in Settings, CAD".into()) }
    let Some(bin) = program(cli, tool) else { return Err(format!("KiCad has no {tool} beside {cli}")) };
    launch(&bin, file).map(|_| format!("{tool} {file}"))
}
/// What the viewer draws, from its key (`<kind>|<root>|<file>`: 0 board, 1 schematic, 2 3D or a
/// Mech part, `split`), resolved as the viewer resolves it: the file it names, else the root's
/// project board or schematic for that page (a hardware project's main checkout, canonical::design_root).
/// Ok(program, file); Err says what is on show instead.
pub fn shown(key: &str) -> Result<(&'static str, String), String> {
    let mut it = key.splitn(3, '|');
    let (kind, root, file) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
    if kind.is_empty() || (root.is_empty() && file.is_empty()) { return Err(NOTHING.into()) }
    let is = |p: &str, x: &str| p.ends_with(x) && Path::new(p).is_file();
    if is(file, ".kicad_pcb") { return Ok(("pcbnew", file.to_string())) }
    if is(file, ".kicad_sch") { return Ok(("eeschema", file.to_string())) }
    if !file.is_empty() && kind == "2" { return Err(format!("The viewer shows a 3D model ({}), not a KiCad design", file.rsplit('/').next().unwrap_or(file))) }
    if !file.is_empty() { return Err(format!("The file the viewer shows is gone: {file}")) }
    let f = project::read(&super::canonical::design_root(root));
    let has = |p: &str| !p.is_empty() && Path::new(p).is_file();
    let pick_kind = match kind { "1" if has(&f.sch) => Some(("eeschema", f.sch.clone())), "0" | "2" | "5" if has(&f.pcb) => Some(("pcbnew", f.pcb.clone())), _ => None };
    pick_kind.or_else(|| pick(&f)).ok_or_else(|| format!("The viewer's folder has no KiCad project: {root}"))
}
/// The Altium file to open for a viewer key (or, with none, the thread's root): the Altium document it names, else for an Altium
/// project its page's board or top sheet, else the project itself. None: not Altium.
pub fn altium_target(key: &str, root: &str) -> Option<String> {
    let mut it = key.splitn(3, '|');
    let (kind, kroot, file) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
    if crate::files::altium::is_altium(file) && Path::new(file).is_file() { return Some(file.to_string()) }
    let root = if kroot.is_empty() { root } else { kroot };
    if root.is_empty() || !file.is_empty() { return None }
    let f = project::read(&super::canonical::design_root(root));
    if !project::is_altium(&f) { return None }
    let has = |p: &str| !p.is_empty() && Path::new(p).is_file();
    Some(match kind { "1" if has(&f.sch) => f.sch, "0" | "2" | "5" if has(&f.pcb) => f.pcb, _ => f.pro })
}
const NOTHING: &str = "Nothing KiCad is on show in this thread's viewer: show a board or schematic first, then Open in KiCad opens it";
/// `kicad.open {thread, key}`: exactly what the thread's viewer shows (`key`, the client's viewer key; with none, its last
/// `viewer.state` report), else the thread's design; the runtime, the launch, and its line in the thread.
pub async fn open(hub: &Arc<Hub>, thread: &str, key: &str) -> Result<String, String> {
    if crate::copy::on() { return Err("a copy of the log opens nothing".into()) }
    if let Some((link, far_th)) = thread.split_once('~') {
        return super::remote::open_for_thread(hub, link, far_th, key).await;
    }
    let rt = super::ipc::runtime(hub).await; let cli = rt.cli.clone();
    // Backplane's own runtime: never its first-run wizard on a press of Open in KiCad (seed_first_run; a stock KiCad's is left as it is)
    if let Some(root) = super::libtables::config_root() { let v = rt.version.clone(); let _ = tokio::task::spawn_blocking(move || seed_first_run(&root, &v)).await; }
    // #1185: the person's own KiCad opens without the window geometry an older runtime's embedded KiCad saved (while no KiCad runs);
    // hold the launch permit until after KiCad is spawned so no deferred exit repair can overlap the launch.
    let mut launch = super::geomguard::begin_launch();
    let launch = { let (v, h) = (rt.version.clone(), hub.cfg.home.clone()); tokio::task::spawn_blocking(move || { super::geomguard::guard_for_launch(&mut launch, &v, &h); launch }).await.ok() };
    let key = if key.is_empty() { super::watch::viewer_state(thread).1["key"].as_str().unwrap_or("").to_string() } else { key.to_string() };
    let root = crate::files::root_of(hub, thread).await.map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
    // an Altium project: what is on show (a .PcbDoc or .SchDoc, else the project) opens in the person's Altium
    if let Some(file) = altium_target(&key, &root) {
        let r = crate::files::altium::live::open_file(&file).await;
        let now = crate::agents::now_ms();
        let (tone, summary) = match &r { Ok(_) => ("info", format!("Opened {} in Altium", file.rsplit(['/', '\\']).next().unwrap_or(&file))), Err(why) => ("warn", format!("Open in Altium: {why}")) };
        let _ = hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("kicad-open:{now}"),"tone":tone,"kind":"kicad","summary":summary,"at":now})).await;
        return r
    }
    let r = tokio::task::spawn_blocking(move || {
        let _launch = launch;
        if !key.is_empty() { return shown(&key).and_then(|(tool, file)| run(&cli, tool, &file)) }
        // no viewer report: the thread's own design, if it has one
        let f = project::read(&super::canonical::design_root(&root));
        match pick(&f) { Some((tool, file)) if !root.is_empty() => run(&cli, tool, &file), _ => Err(NOTHING.into()) }
    }).await.unwrap_or_else(|e| Err(e.to_string()));
    let now = crate::agents::now_ms();
    let (tone, summary) = match &r { Ok(what) => ("info", format!("Opened {} in KiCad", what.split_once(' ').map_or(what.as_str(), |(_, f)| f))), Err(why) => ("warn", format!("Open in KiCad: {why}")) };
    let _ = hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("kicad-open:{now}"),"tone":tone,"kind":"kicad","summary":summary,"at":now})).await;
    r
}

#[cfg(test)]
mod tests {
    #[test] fn open_in_kicad_seeds_only_our_runtimes_first_run_and_never_a_stock_kicads() {
        let d = crate::plat::tmp::dir("kopen-seed");
        let dir = super::seed_first_run(&d, "10.99.0-bp.13").expect("Backplane KiCad's 10.99 seeded");
        assert_eq!(dir, d.join("10.99"));
        let c: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("kicad_common.json")).unwrap()).unwrap();
        assert!(c["do_not_show_again"]["data_collection_prompt"] == true && c["do_not_show_again"]["update_check_prompt"] == true, "the privacy page is not asked");
        let k: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("kicad.json")).unwrap()).unwrap();
        assert!(k["system"]["check_for_kicad_updates"] == false && k["pcm"]["check_for_updates"] == false, "no update check enabled by us");
        assert!(!dir.join("sentry-optin").exists() && !d.join("10.99").read_dir().unwrap().any(|e| e.unwrap().file_name().to_string_lossy().to_lowercase().contains("sentry")), "no data collection opt-in");
        // the person's own settings are never replaced
        std::fs::write(dir.join("kicad_common.json"), "{\"mine\": 1}").unwrap();
        assert!(super::seed_first_run(&d, "10.99.0-bp.13").is_none());
        assert_eq!(std::fs::read_to_string(dir.join("kicad_common.json")).unwrap(), "{\"mine\": 1}");
        // a stock KiCad's folder: its first run is the person's
        assert!(super::seed_first_run(&d, "10.0.7").is_none() && !d.join("10.0").exists());
    }
    #[test] fn a_detached_kicad_is_remembered_while_it_runs_and_forgotten_once_it_exits() {
        let me = std::process::id();
        super::note_detached("/p/live.kicad_pro", me, "/p/live.kicad_pcb");
        assert_eq!(super::detached_open("/p/live.kicad_pro"), Some((me, "/p/live.kicad_pcb".into())));
        super::note_detached("/p/gone.kicad_pro", 0, "/p/gone.kicad_pcb");
        assert_eq!(super::detached_open("/p/gone.kicad_pro"), None, "pid 0: never alive");
        assert_eq!(super::detached_open("/p/other.kicad_pro"), None);
        assert!(super::detached_warning("/p/live.kicad_pcb").starts_with("KiCad is open in its own window on live.kicad_pcb"));
    }
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("kopen-{n}")) }
    fn touch(p: PathBuf) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "").unwrap() }
    #[test] fn the_project_first_then_the_board_then_the_schematic() {
        let r = tmp("pick"); let root = r.to_str().unwrap(); use crate::plat::tmp::sl;
        assert_eq!(pick(&project::read(root)), None);
        touch(r.join("a.kicad_sch")); assert_eq!(pick(&project::read(root)).map(|x| x.0), Some("eeschema"));
        touch(r.join("a.kicad_pcb")); assert_eq!(pick(&project::read(root)).map(|x| x.0), Some("pcbnew"));
        touch(r.join("a.kicad_pro")); assert_eq!(pick(&project::read(root)).map(|(e, f)| (e, sl(f))), Some(("kicad", sl(format!("{root}/a.kicad_pro")))));
    }
    #[test] fn it_opens_exactly_what_the_viewer_shows() {
        // a bot's thread showing another project's board (viewer_show): its own folder has no project
        let r = tmp("shown"); let root = r.to_str().unwrap(); use crate::plat::tmp::sl; let shown = |s: &str| shown(s).map(|(e, f)| (e, sl(f)));
        for f in ["boards/usb/usb.kicad_pro", "boards/usb/usb.kicad_pcb", "boards/usb/usb.kicad_sch", "mech/case.step"] { touch(r.join(f)) }
        assert_eq!(shown(&format!("0|{root}/boards/usb|{root}/boards/usb/usb.kicad_pcb")).unwrap(), ("pcbnew", sl(format!("{root}/boards/usb/usb.kicad_pcb"))));
        assert_eq!(shown(&format!("2|{root}|{root}/boards/usb/usb.kicad_pcb")).unwrap().0, "pcbnew", "the 3D view of a board opens that board");
        assert_eq!(shown(&format!("1|{root}|{root}/boards/usb/usb.kicad_sch")).unwrap(), ("eeschema", sl(format!("{root}/boards/usb/usb.kicad_sch"))));
        // the page with no file named: the root's project board, or schematic, as the viewer resolves it
        assert_eq!(shown(&format!("0|{root}|")).unwrap(), ("pcbnew", sl(format!("{root}/boards/usb/usb.kicad_pcb"))));
        assert_eq!(shown(&format!("1|{root}|")).unwrap(), ("eeschema", sl(format!("{root}/boards/usb/usb.kicad_sch"))));
        // nothing on show, a Mech part, a folder without a project: said plainly
        assert!(shown("").unwrap_err().contains("Nothing KiCad is on show"));
        assert!(shown(&format!("2|{root}|{root}/mech/case.step")).unwrap_err().contains("3D model (case.step)"));
        let e = tmp("empty"); assert!(shown(&format!("0|{}|", e.display())).unwrap_err().contains("has no KiCad project"));
    }
    #[test] fn what_is_missing_is_said() {
        let r = tmp("miss"); let root = r.to_str().unwrap();
        assert_eq!(open_in("/x/kicad-cli", root), Err("no KiCad project here".into()));
        touch(r.join("a.kicad_pro"));
        assert_eq!(open_in("", root), Err("KiCad was not found: set its path in Settings, CAD".into()));
        assert_eq!(open_in(&format!("{root}/bin/kicad-cli"), root), Err(format!("KiCad has no kicad beside {root}/bin/kicad-cli")));
    }
    #[cfg(unix)] #[test] fn the_program_beside_the_cli_gets_the_file_and_runs_on_its_own() {
        use std::os::unix::fs::PermissionsExt;
        let r = tmp("run"); let root = r.to_str().unwrap(); touch(r.join("hw/m.kicad_pro")); let out = r.join("got");
        let bin = r.join("bin"); std::fs::create_dir_all(&bin).unwrap(); touch(bin.join("kicad-cli"));
        std::fs::write(bin.join("kicad"), format!("#!/bin/sh\necho \"$1 $(pwd)\" > '{}'\n", out.display())).unwrap(); std::fs::set_permissions(bin.join("kicad"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(open_in(&format!("{root}/bin/kicad-cli"), root), Ok(format!("kicad {root}/hw/m.kicad_pro")));
        for _ in 0..100 { if out.exists() && !std::fs::read_to_string(&out).unwrap().is_empty() { break } std::thread::sleep(std::time::Duration::from_millis(20)) }
        // the program's own `pwd` is the physical folder (macOS temp is /var -> /private/var): same folder, whichever spelling
        let got = std::fs::read_to_string(&out).unwrap(); let (file, cwd) = got.trim().split_once(' ').unwrap();
        assert_eq!(file, format!("{root}/hw/m.kicad_pro")); assert_eq!(std::fs::canonicalize(cwd).unwrap(), std::fs::canonicalize(format!("{root}/hw")).unwrap());
    }
}
