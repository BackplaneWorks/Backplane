//! kicad.export10 and the agents' kicad_export10: a project downgraded by kicad-cli into <home>/exports/..., through
//! hub's guard script (scripts/kexport_guard.sh), with the report's words as consent. The rules are kicad/kexport.rs. A deadline
//! returns to the caller without signalling the child: the command keeps its .busy folder until it exits.
#[cfg(not(test))]
use super::git::proc;
use super::git::Ran;
use super::kicad::bj::{self, J};
use super::kicad::{ipc, kexport as kx, project};
use super::threadpath;
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex}, time::Duration};

const GUARD: &str = include_str!("scripts/kexport_guard.sh");
#[cfg(not(test))]
const OPEN: &str = include_str!("scripts/kexport_open.sh");
const DEADLINE: Duration = Duration::from_secs(600);
/// The line of the guard script that names the folder it exported into: a new one each time, so no earlier copy is lost.
const TO: &str = "backplane-export-to:";
/// The report last returned to an agent, by project: its `force` accepts that one and no other. A hub that starts again asks again.
static TOLD: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
fn told(pro: &str) -> Option<String> { TOLD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(pro).cloned()) }
fn tell(pro: &str, signature: Option<String>) {
    let mut g = TOLD.lock().unwrap_or_else(|e| e.into_inner()); let m = g.get_or_insert_with(HashMap::new);
    match signature { Some(s) => { m.insert(pro.into(), s); } None => { m.remove(pro); } }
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
    let mut a = vec!["-c", GUARD, "sh", home, &base, pro, mode, cli]; a.extend_from_slice(flags);
    within(super::git::proc_ro("sh", &a, "/", &[])).await
}
fn report_at(home: &str, pro: &str) -> Option<J> { std::fs::read(kx::paths(home, pro).report).ok().and_then(|b| bj::parse(&super::kicad::sexpr::decode(&b))) }
/// KExport.project
async fn project_export(home: &str, pro: &str, cli: &str, anyway: bool, expected: &str, agent: bool) -> J {
    if !(crate::plat::fs::is_abs(pro) && pro.ends_with(".kicad_pro") && pro_outside_on(cfg!(windows), home, pro)) { return result(home, pro, &J::Null, "error", "Export needs an absolute .kicad_pro path outside the managed export folder.") }
    let r = command(home, pro, cli, "dry", &["--dry-run"]).await;
    let report = report_at(home, pro).unwrap_or(J::Null);
    if r.code != 0 { return result(home, pro, &report, "error", &r.out) }
    if !kx::valid(&report) { return result(home, pro, &report, "error", "KiCad did not write a valid compatibility report.") }
    let rep = kx::report(&report);
    let now = kx::signature(&report);
    // Nothing is written before the report was shown and accepted, also when it is empty.
    let consent = anyway && if agent { told(pro).as_deref() == Some(now.as_str()) } else { bj::parse(expected).is_some_and(|seen| kx::valid(&seen) && kx::signature(&seen) == now) };
    if !consent {
        if agent { tell(pro, Some(now)) }
        return result(home, pro, &report, "confirm", if !rep.changes() { "Nothing in this project changes for KiCad 10. Confirm to export the copy." } else { "Review the changes before exporting." })
    }
    if agent { tell(pro, None) }
    let r = command(home, pro, cli, "export", &kx::flags(&rep, anyway)).await;
    let last = report_at(home, pro).unwrap_or(report);
    if r.code != 0 { return result(home, pro, &last, "error", &r.out) }
    let Some(to) = written(&r.out, &kx::paths(home, pro).base) else { return result(home, pro, &last, "error", "The export did not say where it wrote the copy.") };
    put(result(home, pro, &last, "done", &kx::success(&to)), "path", J::Str(to))
}
/// KExport.export: `anyway` accepts the reported changes (a person's when `expected` is the report they saw, an agent's when it is the one last returned to it)
pub async fn export(rt: &ipc::Env, home: &str, pro: &str, anyway: bool, expected: &str, agent: bool) -> J {
    if let Some(why) = super::kicad::blood::lacks(&rt.cli, "KiCad 10 export").filter(|_| !rt.caps.iter().any(|c| c == "export-v10")) {
        return J::obj(&[("kicad", J::str(&rt.status)), ("export10", J::str("unavailable")), ("text", J::str(&why))])
    }
    if rt.status != "ok" || !rt.caps.iter().any(|c| c == "export-v10") {
        return J::obj(&[("kicad", J::str(&rt.status)), ("export10", J::str("unavailable")), ("text", J::str("KiCad 10 export needs a healthy Backplane KiCad runtime with export-v10 capability."))])
    }
    project_export(home, pro, &rt.cli, anyway, expected, agent).await
}
/// KH.put.obj
fn put(o: J, key: &str, v: J) -> J {
    match o { J::Obj(f) => { let mut n = vec![(key.to_string(), v)]; n.extend(f.into_iter().filter(|(k, _)| k != key)); J::Obj(n) } _ => J::obj(&[(key, v)]) }
}
/// KExport.open: the copy opened in stock KiCad 10 (or the file opener); a hub on a copied log opens nothing
async fn open(o: J, pro: &str) -> J {
    if crate::copy::on() { return o }
    #[cfg(test)]
    {
        let _ = pro;
        return put(o, "openError", J::Str(String::new()));
    }
    #[cfg(not(test))]
    {
        let path = o.get_str("path", "").to_string();
        let file = pro.rsplit(crate::plat::fs::SEPS).next().unwrap_or("project.kicad_pro");
        let r = within(proc("sh", &["-c", OPEN, "sh", &path, &format!("{path}{file}")], "/", &[])).await;
        put(o, "openError", J::Str(if r.code == 0 { String::new() } else { bj::trim(&r.out).to_string() }))
    }
}
/// The MCP tool kicad_export10 {path, force} (KExportMcp.run): the result, and whether it is a good answer (done or confirm). Never opens a GUI.
pub async fn mcp(hub: &Arc<Hub>, path: &str, force: bool) -> (bool, Value) {
    let rt = ipc::runtime(hub).await; let home = hub.cfg.home.to_string_lossy().into_owned();
    let r = export(&rt, &home, path, force, "", true).await;
    (matches!(r.get_str("export10", ""), "done" | "confirm"), r.value())
}

pub struct Export10;
impl RpcHandler for Export10 {
    fn methods(&self) -> &'static [&'static str] { &["kicad.export10"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, who: &'a Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let j = J::of(p);
            let thread = j.get_str("thread", "");
            let Some(cwd) = super::root_of(hub, thread).await else { return vec![threadpath::refusal(id)] };
            if let Err(s) = super::reach::ask(&cwd.to_string_lossy()).await { return vec![s.reply(id, thread)] }
            let Some(pro) = chosen(&cwd.to_string_lossy(), j.get_str("project", "")) else { return vec![json!({"t":"reply","id":id,"ok":false,"error":"That KiCad project is not in this thread's folder."})] };
            let (rt, home) = (ipc::runtime(hub).await, hub.cfg.home.to_string_lossy().into_owned());
            let r = export(&rt, &home, &pro, j.get_bool("anyway", false), j.get_str("report", ""), false).await;
            let state = r.get_str("export10", "").to_string();
            let text = r.get_str("text", "").to_string();
            let out = if state == "done" { open(r, &pro).await } else { r };
            if state == "done" { // KExportJob.activity
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let _ = hub.commit(&json!({"$":"ActivityLogged","thread":thread,"act":format!("export10:{}:{id}:{now}", who.client),"tone":"info","kind":"kicad.export10","summary":text,"at":now})).await;
            }
            vec![json!({"t":"reply","id":id,"ok":state != "error","result":put(out, "thread", J::str(thread)).value()})]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempStr { crate::plat::tmp::canonical_str(&format!("kx-{n}")) }
    /// a stand-in kicad-cli for `project downgrade`: the report it writes comes from $REPORT
    fn rt(dir: &str, report: &str) -> ipc::Env {
        let p = format!("{dir}/kicad-cli");
        crate::plat::tmp::exe(&p, format!("#!/bin/sh\nrep=; out=; prev=; for a in \"$@\"; do [ \"$prev\" = --report-json ] && rep=$a; [ \"$prev\" = -o ] && out=$a; prev=$a; done\nprintf '%s' '{report}' > \"$rep\"\ncase \" $* \" in *' --dry-run '*) ;; *) mkdir -p \"$out\"; echo \"$*\" > \"$out/args\";; esac\n"));
        ipc::Env { cli: p, status: "ok".into(), caps: vec!["export-v10".into()], ..Default::default() }
    }
    const LOSSY: &str = r#"{"entries":[{"category":"lower","feature":"Text","detail":"Converted","count":2}]}"#;
    #[tokio::test] async fn consent_follows_the_report_that_was_shown() {
        let (home, bin, proj) = (tmp("home"), tmp("bin"), tmp("proj")); let pro = format!("{proj}/My Board.kicad_pro"); std::fs::write(&pro, "{}").unwrap();
        let env = rt(&bin, LOSSY);
        let a = export(&env, &home, &pro, false, "", false).await; assert_eq!(a.get_str("export10", ""), "confirm"); assert_eq!(a.get_str("text", ""), "Review the changes before exporting.");
        let seen = a.get_obj("report").show();
        let no = export(&env, &home, &pro, true, r#"{"entries":[]}"#, false).await; assert_eq!(no.get_str("export10", ""), "confirm"); // a stale consent is no consent
        let yes = export(&env, &home, &pro, true, &seen, false).await; assert_eq!(yes.get_str("export10", ""), "done", "{yes:?}");
        let out = yes.get_str("path", ""); assert!(out.starts_with(&format!("{home}/exports/My-Board-")) && out.ends_with("/kicad10/"));
        assert!(std::fs::read_to_string(format!("{out}args")).unwrap().contains("--force")); assert_eq!(yes.get_str("text", ""), kx::success(out));
        // a second copy goes beside the first, which stays as it is
        std::fs::write(format!("{out}edited"), "mine").unwrap();
        let two = export(&env, &home, &pro, true, &seen, false).await; let there = two.get_str("path", ""); assert!(there.ends_with("/kicad10-2/"), "{two:?}"); assert!(std::path::Path::new(&format!("{there}args")).exists()); assert_eq!(std::fs::read_to_string(format!("{out}edited")).unwrap(), "mine");
        // an agent's force accepts the report it was given, once
        let state = |r: J| r.get_str("export10", "").to_string();
        assert_eq!(state(export(&env, &home, &pro, true, "", true).await), "confirm"); assert_eq!(state(export(&env, &home, &pro, true, "", true).await), "done"); assert_eq!(state(export(&env, &home, &pro, true, "", true).await), "confirm");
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
        let r = export(&env, &home, &pro, false, "", false).await; assert_eq!(r.get_str("export10", ""), "error"); assert!(r.get_str("text", "").contains("Unmarked export folder refused"), "{r:?}"); assert!(std::path::Path::new(&format!("{base}/kicad10/keep")).exists());
        let (h2, victim) = (tmp("home5"), tmp("victim")); symlink_dir(&victim, &format!("{h2}/exports"));
        let r = export(&env, &h2, &pro, false, "", false).await; assert_eq!(r.get_str("export10", ""), "error"); assert!(r.get_str("text", "").contains("Symlinked exports folder refused"), "{r:?}"); assert!(std::fs::read_dir(&victim).unwrap().next().is_none());
    }
}
