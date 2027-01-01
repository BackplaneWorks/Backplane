//! SolidCraft installed as a Flatpak: where it is, and how its programs are run.
//!
//! Upstream publishes `io.tangencylabs.solidcraft` as a bundle on each GitHub release and from its own repository
//! (docs.solidcraft.io/flatpak); it is not on Flathub. Releases before the move to Tangency Labs were `ai.storyteller.solidcraft`. A
//! Flatpak's exported command is named by the app ID, so a search for `solidcraft` never meets it.
//!
//! Finding one is folder reads only ([`places`], [`find`]); nothing is started. A program found is named by its path in the installation
//! (`…/files/bin/solidcraft-cli`), but that file needs the Flatpak's runtime and is never run itself: every start of SolidCraft goes
//! through [`launch`], which leaves another install's program as it is and makes a Flatpak's `flatpak run …`.
//!
//! What the sandbox changes:
//! - It sees only the folders given with `--filesystem`: the project's, and the hub's own for SolidCraft. A save anywhere else is
//!   answered with "ok" and is gone with the sandbox, so the hub refuses it first ([`unseen`]).
//! - `flatpak` looks for the per-user installation under its own `XDG_DATA_HOME` and gives the app another one whatever `--env` says. So
//!   that variable never goes to `flatpak`; `env` sets it inside, just before the program.
//! - The app has its own process numbers (it is always pid 2 in there): see [`pid_inside`].
//! - `flatpak run` becomes the sandbox's outer process. A signal to it alone leaves the app running, so the whole group is signalled,
//!   or `--die-with-parent` ties the app to it.
use std::{collections::HashMap, ffi::OsString, path::{Path, PathBuf}, sync::{Mutex, OnceLock}};
use serde_json::{json, Value};

/// SolidCraft's app IDs, today's first.
pub const IDS: [&str; 2] = ["io.tangencylabs.solidcraft", "ai.storyteller.solidcraft"];
/// The first release that keeps its settings where the hub says (`SOLIDCRAFT_SETTINGS_DIR`), and the first Backplane was made for.
pub const OLDEST: &str = "0.50.0";

/// A Flatpak installation: the folder, and the `flatpak run` option that picks it.
#[derive(Clone, Debug, PartialEq)]
pub struct Place { pub dir: PathBuf, pub option: String, pub name: String }
/// SolidCraft in one of them.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub id: String,
    pub place: Place,
    pub arch: String,
    pub branch: String,
    /// "" when its metainfo does not say.
    pub version: String,
    /// The folder its programs are in, on this side of the sandbox.
    pub bin: PathBuf,
    /// The `flatpak` program.
    pub flatpak: PathBuf,
    /// Why Backplane cannot use it ("" when it can).
    pub problem: String,
}
impl App {
    pub fn gui(&self) -> PathBuf { self.bin.join("solidcraft") }
    pub fn cli(&self) -> PathBuf { self.bin.join("solidcraft-cli") }
    pub fn to_json(&self) -> Value { json!({"id": self.id, "installation": self.place.name, "version": self.version, "problem": self.problem}) }
}

/// The installations of this computer, the person's own first (as `flatpak` itself prefers it): per user, system-wide, and those an
/// administrator added in `installations.d`.
pub fn places(env: &dyn Fn(&str) -> Option<PathBuf>, user_home: Option<&Path>) -> Vec<Place> {
    let at = |dir: PathBuf, option: &str, name: &str| Place { dir, option: option.into(), name: name.into() };
    let mut v = Vec::new();
    let user = env("FLATPAK_USER_DIR").or_else(|| env("XDG_DATA_HOME").map(|d| d.join("flatpak"))).or_else(|| user_home.map(|h| h.join(".local/share/flatpak")));
    if let Some(d) = user { v.push(at(d, "--user", "user")); }
    v.push(at(env("FLATPAK_SYSTEM_DIR").unwrap_or_else(|| "/var/lib/flatpak".into()), "--system", "system"));
    let conf = env("FLATPAK_CONFIG_DIR").unwrap_or_else(|| "/etc/flatpak".into()).join("installations.d");
    let mut files: Vec<PathBuf> = std::fs::read_dir(conf).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "conf")).collect();
    files.sort();
    for f in files {
        let mut name = String::new();
        for l in std::fs::read_to_string(f).unwrap_or_default().lines().map(str::trim) {
            if l.starts_with('[') { name = l.strip_prefix("[Installation \"").and_then(|r| r.strip_suffix("\"]")).unwrap_or("").to_string() }
            else if let Some(p) = l.strip_prefix("Path").and_then(|r| r.trim_start().strip_prefix('=')).filter(|_| !name.is_empty()) { v.push(at(p.trim().into(), &format!("--installation={name}"), &name)) }
        }
    }
    v
}
/// The newest release a metainfo file names (the first one listed).
fn version_in(metainfo: &str) -> Option<String> {
    let tag = metainfo.split("<release ").nth(1)?.split('>').next()?;
    let v = tag.split("version=").nth(1)?.trim_start();
    let quote = v.chars().next().filter(|q| matches!(q, '"' | '\''))?;
    v[1..].split(quote).next().map(str::to_string)
}
fn app(place: &Place, id: &str, flatpak: Option<&Path>) -> Option<App> {
    let app = place.dir.join("app").join(id);
    // `current` names the branch the export runs: `x86_64/stable`
    let current = std::fs::read_link(app.join("current")).ok()?;
    let mut parts = current.iter().map(|p| p.to_string_lossy().into_owned());
    let (arch, branch) = (parts.next()?, parts.next()?);
    let files = app.join("current/active/files");
    if !files.is_dir() { return None }
    let version = std::fs::read_to_string(files.join("share/metainfo").join(format!("{id}.metainfo.xml"))).ok().and_then(|t| version_in(&t)).unwrap_or_default();
    let mut a = App { id: id.into(), place: place.clone(), arch, branch, version, bin: files.join("bin"), flatpak: flatpak.map(Path::to_path_buf).unwrap_or_default(), problem: String::new() };
    let named = format!("SolidCraft's Flatpak ({id}{})", if a.version.is_empty() { String::new() } else { format!(" {}", a.version) });
    a.problem = if super::runtime::version_older(&a.version, OLDEST) { format!("{named} is too old: Backplane needs {OLDEST} or newer. Update it with \"flatpak update {id}\", or install Backplane's own copy") }
        else if !a.cli().is_file() { format!("{named} has no command-line program (solidcraft-cli), which Backplane needs. Update it with \"flatpak update {id}\", or install Backplane's own copy") }
        else if !a.gui().is_file() { format!("{named} has no window program. Update it with \"flatpak update {id}\", or install Backplane's own copy") }
        else if flatpak.is_none() { format!("{named} is here, but the flatpak command is not on Backplane's PATH. Install Backplane's own copy, or restart Backplane where flatpak runs") }
        else { String::new() };
    Some(a)
}
/// Every SolidCraft in `places`: one that can be used before one that cannot, today's ID before the old one, then the places' order.
pub fn find(places: &[Place], flatpak: Option<&Path>) -> Vec<App> {
    let mut v: Vec<App> = IDS.iter().flat_map(|id| places.iter().filter_map(move |p| app(p, id, flatpak))).collect();
    v.sort_by_key(|a| !a.problem.is_empty());
    v
}
/// The one a setting names: an app ID, or a path in an installation (its exported command, or the app's folder).
pub fn named(set: &Path, found: &[App]) -> Option<App> {
    found.iter().find(|a| set == Path::new(&a.id) || ["exports/bin", "app"].iter().any(|d| set.starts_with(a.place.dir.join(d).join(&a.id)))).cloned()
}

fn known() -> &'static Mutex<HashMap<PathBuf, App>> { static K: OnceLock<Mutex<HashMap<PathBuf, App>>> = OnceLock::new(); K.get_or_init(Default::default) }
/// Remembers an app whose programs are handed out by path, for [`launch`].
pub fn remember(a: &App) { known().lock().unwrap_or_else(|e| e.into_inner()).insert(a.bin.clone(), a.clone()); }
fn of(program: &Path) -> Option<App> { known().lock().unwrap_or_else(|e| e.into_inner()).get(program.parent()?).cloned() }

/// Whether a program [`remember`]ed runs in a sandbox.
pub fn sandboxed(program: &Path) -> bool { of(program).is_some() }
/// What is said of a file outside the folders it was given.
pub fn unseen(file: &str) -> String { format!("SolidCraft runs as a Flatpak here and reaches only this project's folder, not {file}. Use a path in the project") }

/// What one start of SolidCraft needs.
#[derive(Default)]
pub struct Start<'a> {
    /// Its own variables. (A secret is set on the command instead: `flatpak run` hands its environment on, and arguments are public.)
    pub env: &'a [(&'static str, OsString)],
    /// The folders it reads and writes besides those the variables name.
    pub dirs: &'a [PathBuf],
    pub cwd: Option<&'a Path>,
    /// Its window is shown (on X11: the pane takes X11 windows in). Without it the sandbox gets no display.
    pub window: bool,
    /// It is killed when the process or thread that started it goes.
    pub ends: bool,
}
/// The command: the program, the arguments that go before SolidCraft's own, and the variables to set.
#[derive(Debug, PartialEq)]
pub struct Launch { pub program: PathBuf, pub args: Vec<OsString>, pub env: Vec<(&'static str, OsString)>, pub sandboxed: bool }

pub fn launch(program: &Path, s: &Start) -> Launch {
    let Some(a) = of(program) else { return Launch { program: program.into(), args: vec![], env: s.env.to_vec(), sandboxed: false } };
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let mut v: Vec<OsString> = vec!["run".into(), a.place.option.clone().into(), format!("--arch={}", a.arch).into(), format!("--branch={}", a.branch).into()];
    if s.ends { v.push("--die-with-parent".into()) }
    // (in this order: `--nosocket=fallback-x11` takes back an x11 given before it, and the window then finds no display)
    v.extend(["--nosocket=wayland", "--nosocket=fallback-x11", if s.window { "--socket=x11" } else { "--nosocket=x11" }].map(OsString::from));
    if let Some(d) = s.cwd { v.push(format!("--cwd={}", text(d)).into()) }
    let folders = s.env.iter().filter(|(k, _)| matches!(*k, "SOLIDCRAFT_SETTINGS_DIR" | "SOLIDCRAFT_CONTROL_DIR" | "XDG_DATA_HOME")).map(|(_, d)| PathBuf::from(d));
    let mut given: Vec<PathBuf> = Vec::new();
    for d in s.dirs.iter().cloned().chain(folders) { if d.is_absolute() && !given.contains(&d) { given.push(d) } }
    // (`:` starts an access mode in this option and `\` escapes; the whole disk has a word of its own)
    v.extend(given.iter().map(|d| format!("--filesystem={}", if d.parent().is_none() { "host".into() } else { text(d).replace('\\', "\\\\").replace(':', "\\:") }).into()));
    let pair = |k: &str, x: &OsString| { let mut o = OsString::from(k); o.push("="); o.push(x); o };
    v.extend(s.env.iter().filter(|(k, _)| *k != "XDG_DATA_HOME").map(|(k, x)| pair(&format!("--env={k}"), x)));
    v.extend(["--command=env".into(), OsString::from(&a.id)]);
    v.extend(s.env.iter().filter(|(k, _)| *k == "XDG_DATA_HOME").map(|(k, x)| pair(k, x)));
    v.push(program.file_name().unwrap_or_default().into());
    Launch { program: a.flatpak, args: v, env: vec![], sandboxed: true }
}
/// The folder to give for work on one file: the repository it is in, since a design links parts beside and above itself; else its own.
pub fn around(file: &Path) -> Vec<PathBuf> {
    let real = std::fs::canonicalize(file).unwrap_or_else(|_| file.into());
    let mut v: Vec<PathBuf> = Vec::new();
    for f in [file, real.as_path()] {
        let d = f.ancestors().skip(1).find(|d| d.join(".git").exists()).or(f.parent());
        if let Some(d) = d.filter(|d| !v.iter().any(|x| x == d)) { v.push(d.into()) }
    }
    v
}

/// Whether a sandboxed SolidCraft of this user knows itself as `pid`. The design locks it writes carry that number, which here is
/// another process's or nobody's.
pub fn pid_inside(pid: u32) -> bool {
    if !cfg!(target_os = "linux") { return false }
    std::fs::read_dir("/proc").into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .any(|e| std::fs::read_to_string(e.path().join("status")).is_ok_and(|s| status_inside(&s) == Some(pid)))
}
/// The pid a `/proc/<pid>/status` gives inside its sandbox, when it is a SolidCraft in one.
fn status_inside(status: &str) -> Option<u32> {
    let field = |k: &str| status.lines().find_map(|l| l.strip_prefix(k)).map(str::trim);
    if !field("Name:")?.starts_with("solidcraft") { return None }
    let pids: Vec<&str> = field("NSpid:")?.split_whitespace().collect();
    if pids.len() < 2 { None } else { pids.last()?.parse().ok() }
}
/// Waits for the rest of a sandbox whose outer process has ended (on a signal it goes first), and kills what is left after 5 s.
pub async fn end_group(pid: u32) {
    for _ in 0..100 { if !crate::plat::proc::group_alive(pid) { return } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    crate::plat::proc::kill_group(pid, 9);
}

/// SolidCraft as `flatpak install` lays it out under `dir`, its two programs being the given texts ("" leaves one out).
#[cfg(all(test, unix))]
pub(crate) fn stand_in(dir: &Path, id: &str, version: &str, gui: &str, cli: &str) {
    use std::os::unix::fs::symlink;
    let app = dir.join("app").join(id); let deploy = app.join("x86_64/stable/0f1e2d");
    for d in ["files/bin", "files/share/metainfo", "export/bin"] { std::fs::create_dir_all(deploy.join(d)).unwrap(); }
    for (name, body) in [("solidcraft", gui), ("solidcraft-cli", cli)] { if !body.is_empty() { crate::plat::tmp::exe(deploy.join("files/bin").join(name), body); } }
    std::fs::write(deploy.join("files/share/metainfo").join(format!("{id}.metainfo.xml")), format!("<component>\n  <id>{id}</id>\n  <releases>\n    <release version=\"{version}\" date=\"2026-12-31\"/>\n    <release version=\"0.1.0\"/>\n  </releases>\n</component>\n")).unwrap();
    crate::plat::tmp::exe(deploy.join("export/bin").join(id), "#!/bin/sh\n");
    symlink("0f1e2d", app.join("x86_64/stable/active")).unwrap(); symlink("x86_64/stable", app.join("current")).unwrap();
    std::fs::create_dir_all(dir.join("exports/bin")).unwrap();
    symlink(format!("../../app/{id}/current/active/export/bin/{id}"), dir.join("exports/bin").join(id)).unwrap();
}
/// A `flatpak` whose `run` behaves as the real one where the hub depends on it: the program is a child that outlives a kill of this
/// process, starts with an `XDG_DATA_HOME` of the sandbox's own, and has a display only when x11 is the last thing said of one. It notes its arguments, a line each, in `<file>.args`.
#[cfg(all(test, unix))]
pub(crate) fn stand_in_program(file: &Path) {
    crate::plat::tmp::exe(file, format!(r#"#!/bin/sh
printf '%s\n' "$@" > '{f}.args'
echo "[$XDG_DATA_HOME]" > '{f}.data'
export XDG_DATA_HOME=/sandbox/data
X="$DISPLAY"; unset DISPLAY
while [ $# -gt 0 ]; do case "$1" in
  --user) D='{d}/user';; --system) D='{d}/system';;
  --socket=x11) [ -z "$X" ] || export DISPLAY="$X";; --nosocket=*x11) unset DISPLAY;;
  --env=*) export "${{1#--env=}}";;
  --cwd=*) cd "${{1#--cwd=}}";;
  --command=env) shift 2; break;;
esac; shift; done
PATH="$(echo "$D"/app/*/current/active/files/bin):$PATH"
env "$@" <&0 &
wait $!
"#, f = file.display(), d = file.parent().unwrap().display()));
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    const SH: &str = "#!/bin/sh\n";
    fn two(d: &Path) -> Vec<Place> {
        places(&|k| match k { "FLATPAK_SYSTEM_DIR" => Some(d.join("system")), "FLATPAK_CONFIG_DIR" => Some(d.join("etc")), _ => None }, Some(&d.join("home")))
    }

    #[test]
    fn found_per_user_system_wide_and_in_an_added_installation() {
        let d = crate::plat::tmp::dir("sc-flatpak"); let fp = d.join("flatpak");
        let user = d.join("home/.local/share/flatpak");
        let ids = |v: &[App]| v.iter().map(|a| format!("{} {} {}", a.place.name, a.id, a.version)).collect::<Vec<_>>();
        assert!(find(&two(&d), Some(&fp)).is_empty(), "no Flatpak at all");
        std::fs::create_dir_all(d.join("etc/installations.d")).unwrap();
        std::fs::write(d.join("etc/installations.d/extra.conf"), format!("[Installation \"extra\"]\nPath={}\nDisplayName=Extra\n", d.join("extra").display())).unwrap();
        stand_in(&d.join("extra"), IDS[0], "0.78.0", SH, SH);
        assert_eq!(ids(&find(&two(&d), Some(&fp))), ["extra io.tangencylabs.solidcraft 0.78.0"]);
        stand_in(&d.join("system"), IDS[0], "0.79.0", SH, SH);
        stand_in(&user, IDS[1], "0.51.0", SH, SH);
        let all = find(&two(&d), Some(&fp));
        assert_eq!(ids(&all), ["system io.tangencylabs.solidcraft 0.79.0", "extra io.tangencylabs.solidcraft 0.78.0", "user ai.storyteller.solidcraft 0.51.0"], "today's ID first");
        assert_eq!(all.iter().map(|a| a.place.option.as_str()).collect::<Vec<_>>(), ["--system", "--installation=extra", "--user"]);
        // what Settings takes: the app ID, the exported command, the app's folder
        for (set, place) in [(PathBuf::from(IDS[0]), "system"), (d.join("extra/exports/bin").join(IDS[0]), "extra"), (d.join("system/app").join(IDS[0]), "system"), (IDS[1].into(), "user")] {
            assert_eq!(named(&set, &all).map(|a| a.place.name).as_deref(), Some(place), "{set:?}");
        }
        assert!(named(Path::new("/opt/solidcraft"), &all).is_none() && named(Path::new("org.example.App"), &all).is_none());
        // the person's own goes before the system's, wherever `flatpak` was told it is
        let own = places(&|k| (k == "XDG_DATA_HOME").then(|| d.join("xdg")), Some(&d.join("home")));
        assert_eq!((own[0].dir.clone(), own[1].dir.clone()), (d.join("xdg/flatpak"), PathBuf::from("/var/lib/flatpak")));
    }

    #[test]
    fn one_that_cannot_be_used_says_why() {
        let d = crate::plat::tmp::dir("sc-flatpak-old"); let fp = d.join("flatpak"); let user = d.join("home/.local/share/flatpak");
        stand_in(&user, IDS[1], "0.49.1", SH, SH);
        let old = find(&two(&d), Some(&fp)); assert!(old[0].problem.contains("0.49.1) is too old: Backplane needs 0.50.0"), "{}", old[0].problem);
        stand_in(&d.join("system"), IDS[0], "0.79.0", SH, "");
        let v = find(&two(&d), Some(&fp)); assert!(v[0].problem.contains("no command-line program"), "{}", v[0].problem);
        stand_in(&d.join("system"), IDS[1], "0.60.0", SH, SH);
        let v = find(&two(&d), Some(&fp)); assert_eq!((v[0].version.as_str(), v[0].problem.as_str()), ("0.60.0", ""), "a usable one goes first");
        let v = find(&two(&d), None); let a = v.iter().find(|a| a.version == "0.60.0").unwrap(); assert!(a.problem.contains("the flatpak command is not on"), "{}", a.problem);
    }

    #[test]
    fn the_exact_command() {
        let d = crate::plat::tmp::dir("sc-flatpak-run"); let user = d.join("home/.local/share/flatpak");
        stand_in(&user, IDS[0], "0.79.0", SH, SH);
        let a = find(&two(&d), Some(Path::new("/usr/bin/flatpak"))).remove(0); remember(&a);
        let env: Vec<(&'static str, OsString)> = vec![("SOLIDCRAFT_SETTINGS_DIR", "/h/settings".into()), ("XDG_DATA_HOME", "/h/data".into()), ("SOLIDCRAFT_NO_TELEMETRY", "1".into())];
        let said = |l: &Launch| l.args.iter().map(|x| x.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let w = launch(&a.gui(), &Start { env: &env, dirs: &["/p/a: b\\c".into(), "/h/data".into()], cwd: Some(Path::new("/p/a: b\\c")), window: true, ends: false });
        assert_eq!((w.program.as_path(), w.env.len(), w.sandboxed), (Path::new("/usr/bin/flatpak"), 0, true), "no variable of SolidCraft's reaches flatpak itself");
        assert_eq!(said(&w), ["run", "--user", "--arch=x86_64", "--branch=stable", "--nosocket=wayland", "--nosocket=fallback-x11", "--socket=x11", "--cwd=/p/a: b\\c",
            "--filesystem=/p/a\\: b\\\\c", "--filesystem=/h/data", "--filesystem=/h/settings", "--env=SOLIDCRAFT_SETTINGS_DIR=/h/settings", "--env=SOLIDCRAFT_NO_TELEMETRY=1",
            "--command=env", "io.tangencylabs.solidcraft", "XDG_DATA_HOME=/h/data", "solidcraft"]);
        let c = launch(&a.cli(), &Start { dirs: &["/p".into(), "/p".into(), "rel".into()], ends: true, ..Default::default() });
        assert_eq!(said(&c), ["run", "--user", "--arch=x86_64", "--branch=stable", "--die-with-parent", "--nosocket=wayland", "--nosocket=fallback-x11", "--nosocket=x11", "--filesystem=/p", "--command=env", "io.tangencylabs.solidcraft", "solidcraft-cli"]);
        // any other install's program is run as it always was
        assert_eq!(launch(Path::new("/opt/solidcraft/bin/solidcraft"), &Start { env: &env, dirs: &["/p".into()], ends: true, ..Default::default() }),
            Launch { program: "/opt/solidcraft/bin/solidcraft".into(), args: vec![], env, sandboxed: false });
    }

    #[test]
    fn a_design_brings_its_repository() {
        let d = crate::plat::tmp::dir("sc-around");
        for x in ["repo/.git", "repo/mech/arm", "loose"] { std::fs::create_dir_all(d.join(x)).unwrap(); }
        std::fs::write(d.join("repo/mech/arm/a.sc"), "").unwrap(); std::os::unix::fs::symlink(d.join("repo/mech/arm/a.sc"), d.join("loose/link.sc")).unwrap();
        let v = around(&d.join("loose/link.sc"));
        assert!(v.contains(&std::fs::canonicalize(d.join("repo")).unwrap()), "{v:?}");
        assert!(around(&d.join("repo/mech/arm/a.sc")).contains(&d.join("repo")));
    }

    #[test]
    fn a_pid_inside_is_read_only_from_a_sandboxed_solidcraft() {
        assert_eq!(status_inside("Name:\tsolidcraft\nPid:\t812\nNSpid:\t812\t2\n"), Some(2));
        assert_eq!(status_inside("Name:\tsolidcraft\nPid:\t812\nNSpid:\t812\n"), None);
        assert_eq!(status_inside("Name:\tbwrap\nPid:\t811\nNSpid:\t811\t1\n"), None);
    }

    /// Killed while it is stuck, the program inside goes too: it is not `flatpak run`'s to take along.
    #[tokio::test]
    async fn a_killed_client_leaves_no_program_behind() {
        use crate::agents::solidcad::client::{Client, Mode, Spawn};
        let d = crate::plat::tmp::dir("sc-flatpak-kill"); let fp = d.join("flatpak"); stand_in_program(&fp);
        let pid = d.join("pid");
        stand_in(&d.join("user"), IDS[0], "0.79.0", SH, &format!("#!/bin/sh\necho $$ > '{}'\nread l; printf '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"instructions\":\"hi\"}}}}\\n'\nexec sleep 60\n", pid.display()));
        let a = find(&[Place { dir: d.join("user"), option: "--user".into(), name: "user".into() }], Some(&fp)).remove(0); remember(&a);
        let c = Client::start(&Spawn { program: a.cli(), mode: Mode::Headless, allow: vec![d.to_path_buf()], env: vec![] }, std::time::Duration::from_secs(20)).await.unwrap();
        assert_eq!(c.instructions, "hi");
        let inner: u32 = std::fs::read_to_string(&pid).unwrap().trim().parse().unwrap(); assert!(crate::plat::proc::alive(inner));
        c.kill();
        for _ in 0..100 { if !crate::plat::proc::alive(inner) { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await }
        assert!(!crate::plat::proc::alive(inner), "the program runs on");
    }
}
