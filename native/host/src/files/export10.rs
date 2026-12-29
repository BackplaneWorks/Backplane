//! kicad.export10 and the agents' kicad_export10: a project downgraded by kicad-cli into <home>/exports/..., through
//! hub's guard script (scripts/kexport_guard.sh), with the report's words as consent. The rules are kicad/kexport.rs. A deadline
//! returns to the caller without signalling the child: the command keeps its .busy folder until it exits.
#[cfg(all(not(windows), not(test)))]
use super::git::proc;
use super::git::Ran;
use super::kicad::bj::{self, J};
use super::kicad::{ipc, kexport as kx, project};
use super::threadpath;
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex}, time::Duration};

const GUARD: &str = include_str!("scripts/kexport_guard.sh");
#[cfg(any(all(not(windows), not(test)), all(target_os = "linux", test)))]
const OPEN: &str = include_str!("scripts/kexport_open.sh");
const DEADLINE: Duration = Duration::from_secs(600);
/// The line of the guard script that names the folder it exported into: a new one each time, so no earlier copy is lost.
const TO: &str = "backplane-export-to:";
/// What someone was shown before they agreed: the report's signature, and the files that were not saved.
type Shown = (String, Vec<String>);
/// What was last returned to an agent, by its thread and the project: its `force` accepts that and nothing else, and never what only
/// another thread was shown. A hub that starts again asks again.
static TOLD: Mutex<Option<HashMap<(String, String), Shown>>> = Mutex::new(None);
fn told(thread: &str, pro: &str) -> Option<Shown> { TOLD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&(thread.into(), pro.into())).cloned()) }
fn tell(thread: &str, pro: &str, shown: Option<Shown>) {
    let mut g = TOLD.lock().unwrap_or_else(|e| e.into_inner()); let m = g.get_or_insert_with(HashMap::new); let key = (thread.to_string(), pro.to_string());
    match shown { Some(s) => { m.insert(key, s); } None => { m.remove(&key); } }
}
/// Who asks for the copy: a person, with the report and the unsaved files their dialog showed, or an agent, by its thread.
pub enum Asks<'a> { Person { report: &'a str, unsaved: Vec<String> }, Agent(&'a str) }
impl Asks<'_> {
    fn shown(&self, pro: &str) -> Option<Shown> {
        match self {
            Asks::Agent(thread) => told(thread, pro),
            Asks::Person { report, unsaved } => bj::parse(report).filter(kx::valid).map(|seen| (kx::signature(&seen), unsaved.clone())),
        }
    }
}
/// The board and schematic files of the project with edits that are not on disk, where the copy is made from. A KiCad that does not answer
/// counts as unsaved, by the project's name.
async fn unsaved(hub: &Arc<Hub>, pro: &str) -> Vec<String> {
    use super::kicad::{blood, embed};
    let dir = std::path::Path::new(pro).parent().unwrap_or(std::path::Path::new(""));
    let mut all = embed::agent_unsaved(pro);
    let gui = embed::gui_route(pro);
    let sock = match &gui {
        Some(g) => (g.mode == "blood").then(|| g.sock.clone()),
        None => match ipc::ready_socket(pro).await { Some(s) if blood::is_cli(&ipc::runtime(hub).await.cli) => Some(s), _ => None },
    };
    match sock {
        Some(s) => match blood::unsaved_files(&s).await { Ok(files) => all.extend(files), Err(_) => all.push(pro.into()) },
        None if gui.is_some() => all.extend(embed::unsaved_docs_for(pro)),
        None => {}
    }
    names(dir, all)
}
/// The files of this folder by their name in it, each once.
fn names(dir: &std::path::Path, files: Vec<String>) -> Vec<String> {
    let real = dir.canonicalize().unwrap_or_else(|_| dir.into());
    let norm = |s: String| if cfg!(windows) { s.replace('\\', "/") } else { s };
    let mut v: Vec<String> = files.into_iter().filter_map(|f| {
        let p = std::path::Path::new(&f);
        if !p.is_absolute() { return Some(norm(f)) }
        p.strip_prefix(dir).map(|r| r.to_path_buf()).ok().or_else(|| p.canonicalize().ok()?.strip_prefix(&real).ok().map(|r| r.to_path_buf())).map(|r| norm(r.to_string_lossy().into_owned()))
    }).collect();
    v.sort(); v.dedup(); v
}

fn result(home: &str, pro: &str, report: &J, state: &str, text: &str) -> J {
    J::obj(&[("export10", J::str(state)), ("path", J::Str(if state == "done" { kx::paths(home, pro).output } else { String::new() })), ("project", J::str(pro)), ("report", report.clone()), ("groups", groups(report)), ("changes", J::Flag(kx::report(report).changes())), ("text", J::str(text))])
}
fn groups(report: &J) -> J {
    J::Arr(kx::groups(&kx::report(report)).into_iter().map(|(label, lines)| J::obj(&[("label", J::str(label)), ("lines", J::Arr(lines.iter().map(|l| J::str(l)).collect()))])).collect())
}
/// The project a person asked for, one in the thread's folder: it can hold several designs. Without one, the folder's own.
fn chosen(cwd: &str, asked: &str) -> Option<String> {
    if asked.is_empty() { return Some(project::read(cwd).pro) }
    let (root, file) = (std::fs::canonicalize(cwd).ok()?, std::fs::canonicalize(asked).ok()?);
    (file.starts_with(root) && asked.ends_with(".kicad_pro")).then(|| asked.to_string())
}
/// The folder the guard script says it wrote, one of this project's own.
fn written(out: &str, base: &str) -> Option<String> {
    let name = out.lines().rev().find_map(|l| l.trim().strip_prefix(TO))?;
    (name.starts_with("kicad10") && kx::slug(name) == name).then(|| format!("{base}/{name}/"))
}
/// KExport.run
async fn within(work: impl std::future::Future<Output = Ran>) -> Ran {
    tokio::time::timeout(DEADLINE, work).await.unwrap_or(Ran { code: 124, out: "KiCad export timed out after ten minutes. Its export folder stays locked until the command exits.".into() })
}
fn may_clear_base(home: &str, base: &str, marker: bool) -> bool { may_clear_base_on(cfg!(windows), home, base, marker) }
fn may_clear_base_on(windows: bool, home: &str, base: &str, marker: bool) -> bool {
    if !windows || (base.starts_with('/') && !base.starts_with("//")) { return kx::may_clear_in(home, base, marker) }
    let posix = |s: &str| -> String {
        let s = s.replace('\\', "/");
        let b = s.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/' { s[2..].to_string() }
        else if let Some(rest) = s.strip_prefix("//").filter(|r| !r.starts_with('/') && !r.starts_with("?/") && r.contains('/')) { format!("/{rest}") }
        else { s }
    };
    kx::within(home, base) && kx::may_clear_in(&posix(home), &posix(base), marker)
}
fn pro_outside_on(windows: bool, home: &str, pro: &str) -> bool {
    if !windows { return !pro.starts_with(&format!("{home}/exports/")) }
    let norm = |s: &str| -> String {
        let s = s.replace('\\', "/").to_ascii_lowercase();
        let b = s.as_bytes();
        if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b'/' {
            format!("{}:{}", b[1] as char, &s[2..])
        } else { s }
    };
    !norm(pro).starts_with(&format!("{}/exports/", norm(home).trim_end_matches('/')))
}
/// KExport.command: only a marked, managed folder is cleared
async fn command(home: &str, pro: &str, cli: &str, mode: &str, flags: &[&str]) -> Ran {
    let base = kx::paths(home, pro).base;
    let marker = std::path::Path::new(&format!("{base}/.backplane-export")).is_file();
    let mode = if mode == "export" && !may_clear_base(home, &base, marker) { "refuse" } else { mode };
    let a = guard_args(cfg!(windows), [home, &base, pro, mode, cli], flags);
    within(super::git::proc_ro("sh", &a.iter().map(String::as_str).collect::<Vec<_>>(), "/", &[])).await
}
/// The guard script's command line. Cygwin's sh runs a name without a `/` from PATH only, and the runtime's path on Windows has none (Git's sh
/// takes both): the CLI goes with slashes. The script puts the folders through `cygpath` itself.
fn guard_args(windows: bool, [home, base, pro, mode, cli]: [&str; 5], flags: &[&str]) -> Vec<String> {
    let cli = crate::agents::kicadsel::sh_path(cli, windows);
    ["-c", GUARD, "sh", home, base, pro, mode, &cli].iter().chain(flags).map(|s| s.to_string()).collect()
}
fn report_at(home: &str, pro: &str) -> Option<J> { std::fs::read(kx::paths(home, pro).report).ok().and_then(|b| bj::parse(&super::kicad::sexpr::decode(&b))) }
/// Why an export failed. One that was killed, or whose KiCad crashed, left no reason of its own.
fn why(r: &Ran) -> &str {
    let said = r.out.trim();
    if said.is_empty() || !(0..=128).contains(&r.code) { "The export stopped before it was finished, and no copy was made. Try again." } else { said }
}
/// The report with the hatching KiCad 10 does not draw, counted in the project's sheets.
async fn told_of_hatching(report: J, pro: &str, omit: bool) -> J {
    let root = format!("{}.kicad_sch", pro.strip_suffix(".kicad_pro").unwrap_or(pro));
    let n = tokio::task::spawn_blocking(move || { let sheets = super::kicad::bompanel::read_sheets(&root); kx::hatched(&sheets.iter().map(|s| &s.text[..]).collect::<Vec<_>>(), omit) }).await.unwrap_or_default();
    kx::with_hatched(report, n)
}
/// KExport.project
async fn project_export(home: &str, pro: &str, cli: &str, anyway: bool, asks: &Asks<'_>, unsaved: &[String]) -> J {
    if !(crate::plat::fs::is_abs(pro) && pro.ends_with(".kicad_pro") && pro_outside_on(cfg!(windows), home, pro)) { return result(home, pro, &J::Null, "error", "Export needs an absolute .kicad_pro path outside the managed export folder.") }
    // What can only be approximated is refused, and left out with a second flag. That changes other entries too, so the report that is shown
    // is the one of the export that would be made.
    let (mut report, mut omit) = (J::Null, false);
    for flags in [&["--dry-run"][..], &["--dry-run", "--drop-approximations"][..]] {
        let r = command(home, pro, cli, "dry", flags).await;
        report = report_at(home, pro).unwrap_or(J::Null);
        if r.code != 0 { return result(home, pro, &report, "error", why(&r)) }
        if !kx::valid(&report) { return result(home, pro, &report, "error", "KiCad did not write a valid compatibility report.") }
        omit = flags.len() > 1;
        if !kx::report(&report).blocked() { break }
    }
    let report = told_of_hatching(report, pro, omit).await;
    let rep = kx::report(&report);
    if rep.blocked() { return result(home, pro, &report, "blocked", "This project cannot be exported for KiCad 10. The report says what KiCad 10 would get wrong.") }
    let now = kx::signature(&report);
    // Nothing is written before the report was shown and accepted, also when it is empty.
    let consent = anyway && asks.shown(pro).is_some_and(|(seen, open)| seen == now && unsaved.iter().all(|f| open.contains(f)));
    if !consent {
        if let Asks::Agent(thread) = asks { tell(thread, pro, Some((now, unsaved.to_vec()))) }
        let mut text = if !rep.changes() && rep.undrawn.is_empty() { "Nothing in this project changes for KiCad 10. Confirm to export the copy." } else { "Review the changes before exporting." }.to_string() + " " + kx::CHECKS;
        if !unsaved.is_empty() { text += &format!(" Not saved yet: {}. The copy is made from the files on disk, without those edits: save them first, or tell the person.", unsaved.join(", ")) }
        return put(result(home, pro, &report, "confirm", &text), "unsaved", J::Arr(unsaved.iter().map(|f| J::str(f)).collect()))
    }
    if let Asks::Agent(thread) = asks { tell(thread, pro, None) }
    let r = command(home, pro, cli, "export", &kx::flags(anyway, omit)).await;
    let last = match report_at(home, pro) { Some(r) => told_of_hatching(r, pro, omit).await, None => report };
    if r.code != 0 { return result(home, pro, &last, "error", why(&r)) }
    let Some(to) = written(&r.out, &kx::paths(home, pro).base) else { return result(home, pro, &last, "error", "The export did not say where it wrote the copy.") };
    put(result(home, pro, &last, "done", &kx::success(&to)), "path", J::Str(to))
}
/// KExport.export: `anyway` accepts what `asks` was shown: the reported changes, and that the `unsaved` edits are not in the copy
pub async fn export(rt: &ipc::Env, home: &str, pro: &str, anyway: bool, asks: &Asks<'_>, unsaved: &[String]) -> J {
    if let Some(why) = super::kicad::blood::lacks(&rt.cli, "KiCad 10 export").filter(|_| !rt.caps.iter().any(|c| c == "export-v10")) {
        return J::obj(&[("kicad", J::str(&rt.status)), ("export10", J::str("unavailable")), ("text", J::str(&why))])
    }
    if rt.status != "ok" || !rt.caps.iter().any(|c| c == "export-v10") {
        return J::obj(&[("kicad", J::str(&rt.status)), ("export10", J::str("unavailable")), ("text", J::str("KiCad 10 export needs a healthy Backplane KiCad runtime with export-v10 capability."))])
    }
    project_export(home, pro, &rt.cli, anyway, asks, unsaved).await
}
/// KH.put.obj
fn put(o: J, key: &str, v: J) -> J {
    match o { J::Obj(f) => { let mut n = vec![(key.to_string(), v)]; n.extend(f.into_iter().filter(|(k, _)| k != key)); J::Obj(n) } _ => J::obj(&[(key, v)]) }
}
/// The finished copy's folder as Windows writes it, where the person and the agent read it: it is put together with slashes.
fn spelled(windows: bool, o: J) -> J {
    let path = o.get_str("path", "").replace('/', "\\");
    if !windows || path.is_empty() || o.get_str("export10", "") != "done" { return o }
    let text = kx::success(&path);
    put(put(o, "path", J::Str(path)), "text", J::Str(text))
}
/// What opens the copy on Windows: the window program beside `stock`, a stock KiCad 10's kicad-cli, and the project it is given. None: there is no
/// such KiCad, or no such project in the copy, and the copy's folder is shown.
#[cfg(any(windows, test))]
fn window(stock: Option<&std::path::Path>, folder: &str, file: &str) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let (gui, project) = (stock?.with_file_name("kicad.exe"), std::path::Path::new(folder).join(file));
    (gui.is_file() && project.is_file()).then_some((gui, project))
}
/// Neither KiCad nor Explorer is waited for: Explorer ends with an error code also when it showed the folder.
#[cfg(all(windows, not(test)))]
async fn open_there(folder: &str, file: &str, runtime_cli: &str) -> Result<(), String> {
    use std::{os::windows::process::CommandExt, process::Stdio};
    let folder = super::misc::normalize_win_path(folder, None);
    let stock = crate::review::stockdrc::find(runtime_cli).await;
    if let Some((gui, project)) = window(stock.as_ref().map(|s| &*s.0), &folder, file) {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, &gui);
        c.creation_flags(0).arg(&project).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        match c.spawn() { Ok(_) => return Ok(()), Err(e) => eprintln!("kicad.export10: {} did not start: {e}", gui.display()) }
    }
    super::misc::open_on_windows(&folder, false)
}
/// KExport.open: the copy opened in stock KiCad 10 (or the file opener); a hub on a copied log opens nothing. The copy is made by now:
/// `openError` says only why it was not opened.
async fn open(o: J, pro: &str, runtime_cli: &str) -> J {
    if crate::copy::on() { return o }
    #[cfg(test)]
    {
        let _ = (pro, runtime_cli);
        return put(o, "openError", J::Str(String::new()));
    }
    #[cfg(not(test))]
    {
        let path = o.get_str("path", "").to_string();
        let file = pro.rsplit(crate::plat::fs::SEPS).next().unwrap_or("project.kicad_pro");
        #[cfg(windows)]
        let failed = open_there(&path, file, runtime_cli).await.err();
        #[cfg(not(windows))]
        let failed = { let _ = runtime_cli; let r = within(proc("sh", &["-c", OPEN, "sh", &path, &format!("{path}{file}")], "/", &[])).await; (r.code != 0).then(|| bj::trim(&r.out).to_string()) };
        put(o, "openError", J::Str(failed.unwrap_or_default()))
    }
}
/// The MCP tool kicad_export10 {path, force} (KExportMcp.run): the result, and whether it is a good answer (done or confirm). Never opens a GUI.
pub async fn mcp(hub: &Arc<Hub>, thread: &str, path: &str, force: bool) -> (bool, Value) {
    let rt = ipc::runtime(hub).await; let home = hub.cfg.home.to_string_lossy().into_owned();
    let r = spelled(cfg!(windows), export(&rt, &home, path, force, &Asks::Agent(thread), &unsaved(hub, path).await).await);
    (matches!(r.get_str("export10", ""), "done" | "confirm"), r.value())
}

pub struct Export10;
impl RpcHandler for Export10 {
    fn methods(&self) -> &'static [&'static str] { &["kicad.export10"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move { named(run(hub, who, id, p).await, p) })
    }
}
/// The replies with the request's own `ask`: a dialog that was closed and opened again tells an earlier request's answer from its own.
fn named(mut replies: Vec<Value>, p: &Value) -> Vec<Value> {
    if !p["ask"].is_null() { for r in &mut replies { r["ask"] = p["ask"].clone(); } }
    replies
}
async fn run(hub: &Arc<Hub>, who: &Caller, id: &Value, p: &Value) -> Vec<Value> {
    let j = J::of(p);
    let thread = j.get_str("thread", "");
    let Some(cwd) = super::root_of(hub, thread).await else { return vec![threadpath::refusal(id)] };
    if let Err(s) = super::reach::ask(&cwd.to_string_lossy()).await { return vec![s.reply(id, thread)] }
    // the folder the viewer shows the design from: a worktree's thread sees the main checkout's
    let Some(cwd) = super::pane_root(hub, thread).await else { return vec![threadpath::refusal(id)] };
    let Some(pro) = chosen(&cwd.to_string_lossy(), j.get_str("project", "")) else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"That KiCad project is not in this thread's folder."})] };
    let (rt, home) = (ipc::runtime(hub).await, hub.cfg.home.to_string_lossy().into_owned());
    let r = {
        let shown = p["unsaved"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect();
        spelled(cfg!(windows), export(&rt, &home, &pro, j.get_bool("anyway", false), &Asks::Person { report: j.get_str("report", ""), unsaved: shown }, &unsaved(hub, &pro).await).await)
    };
    let state = r.get_str("export10", "").to_string();
    let text = r.get_str("text", "").to_string();
    let out = if state == "done" { open(r, &pro, &rt.cli).await } else { r };
    if state == "done" { // KExportJob.activity
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("export10:{}:{id}:{now}", who.client),"tone":"info","kind":"kicad.export10","summary":text,"at":now})).await;
    }
    vec![json!({"t":"reply","id":id,"ok":state != "error","result":put(out, "thread", J::str(thread)).value()})]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempStr { crate::plat::tmp::canonical_str(&format!("kx-{n}")) }
    /// a stand-in kicad-cli for `project downgrade`: the report it writes comes from $REPORT
    fn rt(dir: &str, report: &str) -> ipc::Env {
        let p = format!("{dir}/kicad-cli");
        crate::plat::tmp::exe(&p, format!("#!/bin/sh\nrep=; out=; prev=; for a in \"$@\"; do [ \"$prev\" = --report-json ] && rep=$a; [ \"$prev\" = -o ] && out=$a; prev=$a; done\nprintf '%s' '{report}' > \"$rep\"\ncase \" $* \" in *' --dry-run '*) ;; *) mkdir -p \"$out\"; echo \"$*\" > \"$out/args\";; esac\n"));
        // spelled as the runtime is found on Windows
        ipc::Env { cli: if cfg!(windows) { p.replace('/', "\\") } else { p }, status: "ok".into(), caps: vec!["export-v10".into()], ..Default::default() }
    }
    fn person(report: &str) -> Asks<'_> { Asks::Person { report, unsaved: vec![] } }
    const LOSSY: &str = r#"{"entries":[{"category":"lower","feature":"Text","detail":"Converted","count":2}]}"#;
    #[test] fn the_cli_goes_to_the_script_without_backslashes_on_windows_and_as_it_is_elsewhere() {
        let cli = |windows, p| guard_args(windows, ["h", "b", "p", "dry", p], &["--dry-run"])[7..].to_vec();
        assert_eq!(cli(true, r"C:\Program Files\KiCad\bin\kicad-cli.exe"), ["C:/Program Files/KiCad/bin/kicad-cli.exe", "--dry-run"]);
        assert_eq!(cli(false, r"/opt/a\b/kicad-cli"), [r"/opt/a\b/kicad-cli", "--dry-run"]);
    }
    #[test] fn the_copys_folder_is_written_the_windows_way_there_alone() {
        let made = |state, path: &str| J::obj(&[("export10", J::str(state)), ("path", J::str(path)), ("text", J::str("t"))]);
        let o = spelled(true, made("done", r"C:\Users\Zoë B\home/exports/b-1-2/kicad10-3/"));
        let there = r"C:\Users\Zoë B\home\exports\b-1-2\kicad10-3\";
        assert_eq!(o.get_str("path", ""), there); assert_eq!(o.get_str("text", ""), kx::success(there));
        assert_eq!(spelled(false, made("done", r"/home/a\b/exports/")).value(), made("done", r"/home/a\b/exports/").value());
        assert_eq!(spelled(true, made("error", "")).value(), made("error", "").value());
    }
    #[test] fn on_windows_the_copy_opens_in_a_kicad_10_with_its_window_or_as_a_folder() {
        let (d, copy) = (tmp("Prögram Files"), tmp("My copies é")); let bin = std::path::Path::new(&*d).join("KiCad/10.0/bin"); std::fs::create_dir_all(&bin).unwrap();
        let (cli, gui, file) = (bin.join("kicad-cli.exe"), bin.join("kicad.exe"), "My Bøard.kicad_pro");
        let pro = std::path::Path::new(&*copy).join(file); std::fs::write(&pro, "{}").unwrap();
        assert_eq!(window(Some(&cli), &copy, file), None, "a kicad-cli without its window");
        std::fs::write(&gui, "").unwrap();
        assert_eq!(window(Some(&cli), &copy, file), Some((gui, pro)));
        assert_eq!(window(Some(&cli), &copy, "gone.kicad_pro"), None);
        assert_eq!(window(None, &copy, file), None, "no KiCad 10");
    }
    #[cfg(target_os = "linux")]
    #[test] fn on_linux_the_script_still_gives_the_project_to_a_stock_kicad_10() {
        let (bin, copy) = (tmp("bin11"), tmp("copy 11 é")); let (pro, got) = (format!("{copy}/b.kicad_pro"), format!("{copy}/got"));
        crate::plat::tmp::exe(&format!("{bin}/kicad-cli"), "#!/bin/sh\necho 10.0.8\n"); crate::plat::tmp::exe(&format!("{bin}/kicad"), format!("#!/bin/sh\nprintf %s \"$1\" > '{got}.part'; mv '{got}.part' '{got}'\n"));
        let o = std::process::Command::new("sh").args(["-c", OPEN, "sh", &copy, &pro]).env("PATH", format!("{bin}:{}", std::env::var("PATH").unwrap())).output().unwrap();
        assert!(o.status.success(), "{o:?}");
        for _ in 0..200 { if std::path::Path::new(&got).exists() { break } std::thread::sleep(Duration::from_millis(20)); }
        assert_eq!(std::fs::read_to_string(&got).unwrap(), pro);
    }
    #[tokio::test] async fn consent_follows_the_report_that_was_shown() {
        let (home, bin, proj) = (tmp("home"), tmp("bin"), tmp("proj")); let pro = format!("{proj}/My Board.kicad_pro"); std::fs::write(&pro, "{}").unwrap();
        let env = rt(&bin, LOSSY);
        let a = export(&env, &home, &pro, false, &person(""), &[]).await; assert_eq!(a.get_str("export10", ""), "confirm"); assert_eq!(a.get_str("text", ""), format!("Review the changes before exporting. {}", kx::CHECKS));
        let seen = a.get_obj("report").show();
        let no = export(&env, &home, &pro, true, &person(r#"{"entries":[]}"#), &[]).await; assert_eq!(no.get_str("export10", ""), "confirm"); // a stale consent is no consent
        let yes = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert_eq!(yes.get_str("export10", ""), "done", "{yes:?}");
        let out = yes.get_str("path", ""); assert!(out.starts_with(&format!("{home}/exports/My-Board-")) && out.ends_with("/kicad10/"));
        assert!(std::fs::read_to_string(format!("{out}args")).unwrap().contains("--force")); assert_eq!(yes.get_str("text", ""), kx::success(out));
        // a second copy goes beside the first, which stays as it is
        std::fs::write(format!("{out}edited"), "mine").unwrap();
        let two = export(&env, &home, &pro, true, &person(&seen), &[]).await; let there = two.get_str("path", ""); assert!(there.ends_with("/kicad10-2/"), "{two:?}"); assert!(std::path::Path::new(&format!("{there}args")).exists()); assert_eq!(std::fs::read_to_string(format!("{out}edited")).unwrap(), "mine");
        // an agent's force accepts the report it was given, once
        let state = |r: J| r.get_str("export10", "").to_string();
        assert_eq!(state(export(&env, &home, &pro, true, &Asks::Agent("t1"), &[]).await), "confirm"); assert_eq!(state(export(&env, &home, &pro, true, &Asks::Agent("t1"), &[]).await), "done"); assert_eq!(state(export(&env, &home, &pro, true, &Asks::Agent("t1"), &[]).await), "confirm");
    }
    #[tokio::test] async fn what_cannot_be_kept_is_reported_as_the_export_leaves_it() {
        let (home, bin, proj) = (tmp("home9"), tmp("bin9"), tmp("proj9")); let pro = format!("{proj}/b.kicad_pro"); std::fs::write(&pro, "{}").unwrap();
        // blocked, unless approximations are left out
        let env = rt(&bin, r#"{"entries":[{"category":"block","feature":"Ellipse","detail":"Approximated","count":1}]}"#);
        let sh = std::fs::read_to_string(&env.cli).unwrap();
        crate::plat::tmp::exe(&env.cli, format!("{sh}case \" $* \" in *' --drop-approximations '*) sed -i.bak -e s/block/drop/ -e s/Approximated/Omitted/ \"$rep\";; esac\n"));
        let a = export(&env, &home, &pro, false, &person(""), &[]).await; assert_eq!(a.get_str("export10", ""), "confirm"); assert_eq!(a.value()["groups"], json!([{"label":"Removed","lines":["Ellipse: Omitted (1)"]}]));
        let r = export(&env, &home, &pro, true, &person(&a.get_obj("report").show()), &[]).await; assert_eq!(r.get_str("export10", ""), "done", "{r:?}");
        assert!(std::fs::read_to_string(format!("{}args", r.get_str("path", ""))).unwrap().contains("--force --drop-approximations"));
        // blocked either way: said, and never exported
        crate::plat::tmp::exe(&env.cli, sh);
        let b = export(&env, &home, &pro, false, &person(""), &[]).await; assert_eq!(b.get_str("export10", ""), "blocked");
        let b = export(&env, &home, &pro, true, &person(&b.get_obj("report").show()), &[]).await; assert_eq!(b.get_str("export10", ""), "blocked"); assert!(!std::path::Path::new(&format!("{}/kicad10-2", kx::paths(&home, &pro).base)).exists());
    }
    #[tokio::test] async fn a_threads_consent_is_its_own() {
        let (home, bin, proj) = (tmp("home6"), tmp("bin6"), tmp("proj6")); let pro = format!("{proj}/b.kicad_pro"); std::fs::write(&pro, "{}").unwrap(); let env = rt(&bin, LOSSY);
        let state = |r: J| r.get_str("export10", "").to_string();
        assert_eq!(state(export(&env, &home, &pro, false, &Asks::Agent("a"), &[]).await), "confirm");
        assert_eq!(state(export(&env, &home, &pro, true, &Asks::Agent("b"), &[]).await), "confirm", "b was shown nothing");
        assert_eq!(state(export(&env, &home, &pro, true, &Asks::Agent("a"), &[]).await), "done");
    }
    #[tokio::test] async fn unsaved_edits_are_named_before_anything_is_written() {
        let (home, bin, proj) = (tmp("home7"), tmp("bin7"), tmp("proj7")); let pro = format!("{proj}/b.kicad_pro"); std::fs::write(&pro, "{}").unwrap(); let env = rt(&bin, r#"{"entries":[]}"#);
        let open = vec!["b.kicad_pcb".to_string()]; let report = r#"{"entries":[]}"#;
        let a = export(&env, &home, &pro, false, &Asks::Agent("u"), &open).await; assert!(a.get_str("text", "").contains("Not saved yet: b.kicad_pcb."), "{a:?}"); assert_eq!(a.value()["unsaved"], json!(["b.kicad_pcb"]));
        // edited after the report was shown: asked again
        let r = export(&env, &home, &pro, true, &person(report), &open).await; assert_eq!(r.get_str("export10", ""), "confirm");
        let r = export(&env, &home, &pro, true, &Asks::Person { report, unsaved: open.clone() }, &open).await; assert_eq!(r.get_str("export10", ""), "done");
        // saved since: what was agreed to still holds
        let r = export(&env, &home, &pro, true, &Asks::Agent("u"), &[]).await; assert_eq!(r.get_str("export10", ""), "done");
        let dir = std::path::Path::new(&*proj);
        assert_eq!(names(dir, vec![format!("{proj}/sub/s.kicad_sch"), dir.join("sub").join("s.kicad_sch").to_string_lossy().into_owned(), pro.clone(), "b.kicad_pcb".into(), "b.kicad_pcb".into(), format!("{home}/other.kicad_pcb")]), ["b.kicad_pcb", "b.kicad_pro", "sub/s.kicad_sch"]);
        #[cfg(unix)]
        assert_eq!(names(dir, vec!["sub/s.kicad_sch".into(), r"sub\s.kicad_sch".into()]), ["sub/s.kicad_sch", r"sub\s.kicad_sch"]);
    }
    #[tokio::test] async fn a_failed_export_leaves_no_folder_of_its_own_and_every_earlier_one() {
        let (home, bin, proj) = (tmp("home8"), tmp("bin8"), tmp("proj8 \u{e9}")); let pro = format!("{proj}/b.kicad_pro"); std::fs::write(&pro, "{}").unwrap(); let env = rt(&bin, LOSSY);
        let seen = export(&env, &home, &pro, false, &person(""), &[]).await.get_obj("report").show();
        let one = export(&env, &home, &pro, true, &person(&seen), &[]).await; let first = one.get_str("path", "").to_string(); assert!(first.ends_with("/kicad10/"), "{one:?}");
        let sh = std::fs::read_to_string(&env.cli).unwrap(); crate::plat::tmp::exe(&env.cli, format!("{sh}case \" $* \" in *' --dry-run '*) ;; *) echo 'disk full'; exit 3;; esac\n"));
        let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert_eq!(r.get_str("export10", ""), "error"); assert!(r.get_str("text", "").contains("disk full"), "{r:?}");
        let base = kx::paths(&home, &pro).base; let mut left: Vec<String> = std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect(); left.sort(); assert_eq!(left, [".backplane-export", "kicad10", "report.json"]);
        assert!(std::path::Path::new(&format!("{first}args")).exists());
        #[cfg(unix)] { // its KiCad is killed, or it is itself
            for who in ["$$", "$PPID"] {
                crate::plat::tmp::exe(&env.cli, format!("{}case \" $* \" in *' --dry-run '*) ;; *) kill -9 {who}; sleep 1;; esac\n", sh));
                let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert!(r.get_str("text", "").starts_with("The export stopped before it was finished"), "{who} {r:?}");
            }
        }
        // the folder a killed run left goes; one whose run is alive, one that names no run and every finished copy stay
        let (gone, named) = (format!("{base}/kicad10-2.4000000-1.part"), format!("{base}/kicad10-7.part")); for d in [&gone, &named] { std::fs::create_dir_all(format!("{d}/sub")).unwrap(); }
        crate::plat::tmp::exe(&env.cli, sh);
        let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert!(r.get_str("path", "").ends_with("/kicad10-2/"), "{r:?}");
        assert!(!std::path::Path::new(&gone).exists() && std::path::Path::new(&format!("{named}/sub")).exists() && std::path::Path::new(&format!("{first}args")).exists());
    }
    #[cfg(unix)]
    #[tokio::test] async fn a_folder_that_cannot_be_written_is_not_called_a_running_export() {
        use std::os::unix::fs::PermissionsExt;
        let (home, bin, proj) = (tmp("home9"), tmp("bin9"), tmp("proj9")); let pro = format!("{proj}/b.kicad_pro"); std::fs::write(&pro, "{}").unwrap(); let env = rt(&bin, LOSSY);
        let seen = export(&env, &home, &pro, false, &person(""), &[]).await.get_obj("report").show();
        let base = kx::paths(&home, &pro).base; let busy = format!("{base}/.busy");
        let mode = |m| std::fs::set_permissions(&base, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o500);
        // root writes anywhere: nothing to see there
        if std::fs::create_dir(format!("{base}/probe")).is_err() {
            let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert!(r.get_str("text", "").starts_with("Backplane's export folder cannot be written to."), "{r:?}");
        }
        mode(0o700);
        // one that runs is said to, also while only its KiCad is left; the lock of a killed one is free at once
        let refused = |r: &J| r.get_str("text", "").starts_with("An export of this project is still running.");
        let mut other = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let born_of = |pid: u32| String::from_utf8(std::process::Command::new("sh").args(["-c", &format!("{}; born {}", &GUARD[GUARD.find("born()").unwrap()..GUARD.find("; old()").unwrap()], pid)]).output().unwrap().stdout).unwrap().trim().to_string();
        let born = born_of(other.id());
        assert!(!born.is_empty());
        let lock = |t: &str| std::fs::write(&busy, t).unwrap();
        lock(&format!("4000000 1\n{} {}\n", other.id(), born));
        let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert!(refused(&r), "{r:?}");
        other.kill().unwrap(); other.wait().unwrap();
        let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert_eq!(r.get_str("export10", ""), "done", "{r:?}"); assert!(!std::path::Path::new(&busy).exists());
        // its number belongs to another process by now
        lock(&format!("{} 1\n", std::process::id()));
        let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert_eq!(r.get_str("export10", ""), "done", "{r:?}");
        // a run's own report: one of a killed run goes with the next export, one whose run is alive stays, and none is left of this one
        let base = kx::paths(&home, &pro).base; let mut other = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let (gone, live) = (format!("{base}/.report-4000000-1.json"), format!("{base}/.report-{}-{}.json", other.id(), born_of(other.id()).replace(|c: char| !c.is_ascii_alphanumeric(), "_")));
        for f in [&gone, &live] { std::fs::write(f, "late").unwrap(); }
        let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert_eq!(r.get_str("export10", ""), "done", "{r:?}"); assert_eq!(r.get_obj("report").show(), seen);
        other.kill().unwrap(); other.wait().unwrap();
        let left: Vec<String> = std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().path().to_string_lossy().into_owned()).filter(|f| f.contains("/.report-") || f.ends_with(".part")).collect(); assert_eq!(left, [live]);
        // a lock without a name: just made, or left so
        lock(""); let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert!(refused(&r), "{r:?}");
        std::fs::File::options().write(true).open(&busy).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120)).unwrap();
        let r = export(&env, &home, &pro, true, &person(&seen), &[]).await; assert_eq!(r.get_str("export10", ""), "done", "{r:?}");
    }
    #[test] fn every_reply_names_its_request() {
        let r = named(vec![json!({"t":"reply","id":4,"ok":false,"error":"x"})], &json!({"ask": 7})); assert_eq!(r[0]["ask"], 7);
        assert!(named(vec![json!({"t":"reply"})], &json!({}))[0].get("ask").is_none());
    }
    fn symlink_dir(target: &str, link: &str) {
        match crate::plat::fs::symlink(target, link) {
            Ok(()) => {}
            #[cfg(windows)]
            Err(e) if e.raw_os_error() == Some(1314) => {
                // Without Developer Mode Windows requires symlink privilege; an NTFS junction still tests the guard's link refusal.
                let (link_w, target_w) = (link.replace('/', "\\"), target.replace('/', "\\"));
                let st = std::process::Command::new("cmd").args(["/C", "mklink", "/J", &link_w, &target_w]).status().unwrap();
                assert!(st.success(), "mklink /J failed: {st}");
            }
            Err(e) => panic!("symlink({target}, {link}) failed: {e}"),
        }
    }
    #[test] fn only_a_project_of_the_threads_folder_is_taken() {
        let (here, other) = (tmp("in"), tmp("out")); std::fs::create_dir_all(format!("{here}/b")).unwrap();
        for f in [format!("{here}/a.kicad_pro"), format!("{here}/b/b.kicad_pro"), format!("{here}/b/b.kicad_pcb"), format!("{other}/c.kicad_pro")] { std::fs::write(f, "{}").unwrap(); }
        assert_eq!(chosen(&here, &format!("{here}/b/b.kicad_pro")), Some(format!("{here}/b/b.kicad_pro")));
        for no in [format!("{other}/c.kicad_pro"), format!("{here}/../{}/c.kicad_pro", other.rsplit('/').next().unwrap()), format!("{here}/b/b.kicad_pcb"), format!("{here}/gone.kicad_pro")] { assert_eq!(chosen(&here, &no), None, "{no}"); }
    }
    #[tokio::test] async fn an_unmarked_folder_is_never_adopted_and_a_link_never_followed() {
        let (home, bin, proj) = (tmp("home4"), tmp("bin4"), tmp("proj4")); let pro = format!("{proj}/b.kicad_pro"); std::fs::write(&pro, "{}").unwrap(); let env = rt(&bin, r#"{"entries":[]}"#);
        let base = kx::paths(&home, &pro).base; std::fs::create_dir_all(format!("{base}/kicad10")).unwrap(); std::fs::write(format!("{base}/kicad10/keep"), "x").unwrap();
        let r = export(&env, &home, &pro, false, &person(""), &[]).await; assert_eq!(r.get_str("export10", ""), "error"); assert!(r.get_str("text", "").contains("Unmarked export folder refused"), "{r:?}"); assert!(std::path::Path::new(&format!("{base}/kicad10/keep")).exists());
        let (h2, victim) = (tmp("home5"), tmp("victim")); symlink_dir(&victim, &format!("{h2}/exports"));
        let r = export(&env, &h2, &pro, false, &person(""), &[]).await; assert_eq!(r.get_str("export10", ""), "error"); assert!(r.get_str("text", "").contains("Symlinked exports folder refused"), "{r:?}"); assert!(std::fs::read_dir(&victim).unwrap().next().is_none());
    }
    /// Two first exports at once: the second one can look between the first one's `mkdir` and its marker. A run killed there leaves an empty folder.
    #[cfg(unix)]
    #[tokio::test] async fn an_empty_folder_is_taken_as_ours_and_one_with_anything_else_in_it_is_not() {
        let (home, bin, proj) = (tmp("home10"), tmp("bin10"), tmp("proj10")); let pro = format!("{proj}/b.kicad_pro"); std::fs::write(&pro, "{}").unwrap(); let env = rt(&bin, r#"{"entries":[]}"#);
        let run = |script: String, base: &str, path: &str| { let mut c = std::process::Command::new("sh"); c.args(["-c", &script, "sh", &home, base, &pro, "export", &env.cli]).env("PATH", format!("{path}:{}", std::env::var("PATH").unwrap())); c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()); c };
        let said = |c: &mut std::process::Command| String::from_utf8(c.output().unwrap().stdout).unwrap();
        let at = |n: &str| { let b = format!("{home}/exports/{n}"); std::fs::create_dir_all(&b).unwrap(); b };
        assert!(said(&mut run(GUARD.into(), &at("empty"), "")).contains("backplane-export-to:kicad10"));
        for (n, f) in [("file", "mine.txt"), ("dot", ".mine")] {
            let b = at(n); std::fs::write(format!("{b}/{f}"), "x").unwrap();
            assert!(said(&mut run(GUARD.into(), &b, "")).contains("Unmarked export folder refused"), "{n}");
            assert_eq!(std::fs::read_dir(&b).unwrap().count(), 1, "{n}: nothing written");
        }
        let victim = tmp("victim10"); let link = format!("{home}/exports/link"); symlink_dir(&victim, &link);
        assert!(said(&mut run(GUARD.into(), &link, "")).contains("Symlinked export base refused")); assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
        // an `ls` that fails says nothing about the folder; one that lists what another run just wrote is looked at again
        let ls = |n: &str, body: &str| { let d = tmp(n); crate::plat::tmp::exe(&format!("{d}/ls"), format!("#!/bin/sh\n{body}\n")); d };
        let b = at("unread"); assert!(said(&mut run(GUARD.into(), &b, &ls("ls1", "exit 2"))).contains("Unmarked export folder refused")); assert_eq!(std::fs::read_dir(&b).unwrap().count(), 0);
        let b = at("late"); assert!(said(&mut run(GUARD.into(), &b, &ls("ls2", &format!("echo backplane-export > '{b}/.backplane-export'; echo .busy")))).contains("backplane-export-to:kicad10"));
        // the gap itself, held open for the first run while the second one goes through it
        let made = "mkdir \"$base\" 2>/dev/null || :;"; assert_eq!(GUARD.matches(made).count(), 1);
        let (b, go) = (format!("{home}/exports/gap"), format!("{home}/go"));
        let first = run(GUARD.replace(made, &format!("{made} while [ ! -e '{go}' ]; do sleep 0.05; done;")), &b, "").spawn().unwrap();
        for _ in 0..200 { if std::path::Path::new(&b).exists() { break } std::thread::sleep(std::time::Duration::from_millis(20)); }
        assert_eq!(std::fs::read_dir(&b).unwrap().count(), 0, "in the gap");
        assert!(said(&mut run(GUARD.into(), &b, "")).contains("backplane-export-to:kicad10"));
        std::fs::write(&go, "").unwrap(); assert!(String::from_utf8(first.wait_with_output().unwrap().stdout).unwrap().contains("backplane-export-to:kicad10-2"));
    }
}
