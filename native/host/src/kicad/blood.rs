//! Native KiCad discovery and browser RPC. Edits share the project's IPC
//! process and commit guards with kicad_edit. Open documents supply their current in-memory scene snapshot.
use super::{ipc, kedit, kserve};
use crate::hub::Hub;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

fn runtime_dirs_from(
    ecad: Option<std::ffi::OsString>,
    legacy: Option<std::ffi::OsString>,
    exe: PathBuf,
) -> Vec<PathBuf> {
    let root = ecad.or(legacy).map(PathBuf::from);
    let mut dirs = vec![exe.join("kicad-blood"), exe];
    if let Some(root) = root.filter(|r| r.is_absolute()) {
        dirs.splice(
            ..0,
            [root.join("build"), root.join("bin"), root.join("lib"), root],
        );
    }
    dirs
}

fn runtime_dirs() -> Option<Vec<PathBuf>> {
    let exe = std::env::current_exe().ok()?.parent()?.to_owned();
    Some(runtime_dirs_from(
        std::env::var_os("BACKPLANE_ECAD"),
        std::env::var_os("BACKPLANE_KICAD_BLOOD"),
        exe,
    ))
}

/// The program as this system names it (`blood-kicad-cli.exe` on Windows).
fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// What a person or an agent is told when `what` needs regular KiCad and `cli` is Blood's, which has none of it yet. None: `cli` is not Blood's.
pub(crate) fn lacks(cli: &str, what: &str) -> Option<String> {
    is_cli(cli).then(|| format!("The installed KiCad package has no {what} yet. An older Backplane KiCad (17.x) has it: if one is still installed, press Go back in Settings > Labs"))
}

/// Whether a runtime's CLI is Blood's own, with or without `.exe`.
pub(crate) fn is_cli(cli: impl AsRef<Path>) -> bool {
    cli.as_ref().file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        let n = n.strip_suffix(".exe").unwrap_or(n);
        n == CLI
    })
}

/// The 3D model folders to start `cli` with: KiCad's own finds its library itself, Blood's looks only beside itself and at the variables.
pub(crate) fn model_env(cli: &str) -> Vec<(String, String)> {
    if !is_cli(cli) {
        return vec![];
    }
    super::pcb3d::models::Env::system(Some(Path::new(cli))).missing_from(|k| std::env::var(k).ok())
}

fn managed_bin_dirs(managed: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<(String, PathBuf)> = managed
        .iter()
        .flat_map(|d| {
            std::fs::read_dir(d)
                .map(|r| {
                    r.flatten()
                        .filter_map(|e| e.file_name().into_string().ok().map(|n| (n, d.clone())))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect();
    v.sort_by(|a, b| match (kserve::version_ge(&a.0, &b.0), kserve::version_ge(&b.0, &a.0)) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Greater,
    });
    v.into_iter()
        .filter(|(n, d)| !n.starts_with('.') && crate::update::bundles::visible(&d.join(n)))
        .map(|(n, d)| d.join(n).join("bin"))
        .collect()
}

fn executable_in(name: &str, managed: &[PathBuf]) -> Option<PathBuf> {
    let name = exe(name);
    let mut dirs = runtime_dirs()?;
    dirs.extend(managed_bin_dirs(managed));
    dirs.extend(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute()),
    );
    dirs.into_iter().map(|d| d.join(&name)).find(|p| p.is_file())
}

/// User-installed standalone Backplane-eCAD directories (`~/.local/lib/backplane-ecad`, `~/.local/bin`).
fn standalone_runtime_dirs() -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()) else {
            return vec![];
        };
        vec![home.join(".local/lib/backplane-ecad"), home.join(".local/bin")]
    }
    #[cfg(not(unix))]
    {
        vec![]
    }
}

fn is_runnable_file(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && crate::plat::fs::runnable(&m))
}

/// Locate an installed standalone Backplane-eCAD editor binary (`backplane-ecad` or `kicad-blood`).
/// Checks `BACKPLANE_ECAD_BIN` (or `BACKPLANE_ECAD` if it names an executable), beside `cli`,
/// Backplane runtime dirs, `~/.local/bin` / `~/.local/lib/backplane-ecad`, and `PATH`.
pub(super) fn standalone_editor(cli: &str) -> Option<PathBuf> {
    let override_bin = std::env::var_os("BACKPLANE_ECAD_BIN")
        .or_else(|| std::env::var_os("BACKPLANE_ECAD"))
        .map(PathBuf::from);
    standalone_editor_in(
        override_bin,
        cli,
        runtime_dirs().unwrap_or_default(),
        standalone_runtime_dirs(),
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .collect(),
    )
}

fn standalone_editor_in(
    override_bin: Option<PathBuf>,
    cli: &str,
    runtime: Vec<PathBuf>,
    standalone: Vec<PathBuf>,
    path_dirs: Vec<PathBuf>,
) -> Option<PathBuf> {
    if let Some(p) = override_bin.filter(|p| p.is_absolute() && is_runnable_file(p)) {
        return Some(p);
    }
    let mut dirs = Vec::new();
    if let Some(parent) = Path::new(cli).parent().filter(|p| !p.as_os_str().is_empty()) {
        dirs.push(parent.to_path_buf());
        if let Some(grand) = parent.parent() {
            dirs.push(grand.join("bin"));
        }
    }
    dirs.extend(runtime);
    dirs.extend(standalone);
    dirs.extend(path_dirs);
    for name in [exe("backplane-ecad"), exe("kicad-blood")] {
        if let Some(found) = dirs.iter().map(|d| d.join(&name)).find(|p| is_runnable_file(p)) {
            return Some(found);
        }
    }
    None
}

pub(super) const VERSION: &str = "10.99.0-bp.17.4+blood";

#[cfg(unix)]
#[path = "../../../ecad_socket.rs"]
mod ecad_socket;

/// The Desktop's editor of a project, as far as its socket says.
#[cfg(unix)]
#[derive(Debug, PartialEq)]
enum Editor {
    Here(String),
    Closed,
    /// One may be open, with unsaved edits, and cannot be asked.
    Unknown(String),
}
#[cfg(unix)]
fn editor_in(folder: Result<Option<PathBuf>, String>, project: &str) -> Editor {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let dir = match folder {
        Ok(Some(dir)) => dir,
        Ok(None) => return Editor::Closed,
        Err(why) => return Editor::Unknown(why),
    };
    let sock = dir.join(format!("{:016x}.sock", project_hash(&super::canonical::name_of(project)))); // (its last known name: this never waits for the project's drive)
    let meta = match sock.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Editor::Closed,
        Err(e) => return Editor::Unknown(format!("{}: {e}", sock.display())),
    };
    // The Desktop does not listen where something else is.
    if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::geteuid() } {
        return Editor::Unknown(format!("{} is not this user's socket. Delete it, then open the editor again", sock.display()));
    }
    if settled(&meta) && left_behind(&sock) {
        return Editor::Closed;
    }
    sock.to_str().map_or(Editor::Closed, |s| Editor::Here(s.into()))
}
#[cfg(unix)]
fn editor(project: &str) -> Editor {
    if std::env::var("BACKPLANE_KICAD_ENGINE").as_deref() == Ok("legacy") {
        return Editor::Closed;
    }
    editor_in(ecad_socket::folder(false), project)
}
#[cfg(unix)]
pub(super) fn desktop_socket(project: &str) -> Option<String> {
    match editor(project) { Editor::Here(sock) => Some(sock), _ => None }
}
/// Where the Desktop's editor of a project listens. None where there is no folder for it.
#[cfg(all(test, unix))]
pub(super) fn socket_for_test(project: &str) -> Option<PathBuf> {
    Some(ecad_socket::folder(true).ok()??.join(format!("{:016x}.sock", project_hash(&super::canonical::name_of(project)))))
}
/// Why an agent may not write `project`'s files now: whether the Desktop's editor has unsaved edits of them cannot be found out.
#[cfg(unix)]
pub(super) fn cannot_ask(project: &str) -> Option<String> {
    match editor(project) {
        Editor::Unknown(why) => Some(format!("Nothing was changed. Backplane cannot reach the Backplane-eCAD editor on this computer, so it cannot tell whether the person has unsaved edits in this project, and writing the file could lose them. The reason: {why}. Tell the person")),
        _ => None,
    }
}
#[cfg(windows)]
pub(super) fn cannot_ask(_: &str) -> Option<String> { None }
/// The editors here that tell events, by their request socket. Whose they are, and whether to trust them, `desktop_socket` says.
#[cfg(unix)]
pub(super) fn events_sockets() -> Vec<String> {
    let Ok(Some(dir)) = ecad_socket::folder(false) else { return vec![] };
    let Ok(all) = std::fs::read_dir(&dir) else { return vec![] };
    all.flatten()
        .filter_map(|e| Some(dir.join(e.file_name().to_str()?.strip_suffix(".events").filter(|n| n.ends_with(".sock"))?).to_str()?.to_owned()))
        // a killed Desktop leaves both files
        .filter(|sock| sock_answers(sock))
        .collect()
}
#[cfg(unix)]
fn sock_answers(sock: &str) -> bool {
    let sock = Path::new(sock);
    sock.symlink_metadata().is_ok_and(|m| !settled(&m) || !left_behind(sock))
}
#[cfg(windows)]
pub(super) fn events_sockets() -> Vec<String> {
    let Ok(all) = std::fs::read_dir(r"\\.\pipe\") else { return vec![] };
    all.flatten().filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".events").filter(|n| n.starts_with("backplane-blood-"))?.to_owned())).collect()
}
/// Whether the socket file is old enough for a refusal to mean anything: one is bound a moment before its editor listens (up to 216 ms
/// when memory is short), and an editor that is starting must not have its file edited behind it. A time ahead of the clock is no reason to wait.
#[cfg(unix)]
fn settled(file: &std::fs::Metadata) -> bool {
    const STARTING: std::time::Duration = std::time::Duration::from_secs(2);
    file.modified().ok().and_then(|t| t.elapsed().ok()).is_none_or(|age| age > STARTING)
}
/// A Desktop leaves its socket file when it quits, crashes or is killed: nobody listens there, and a request must go to the headless server
/// instead of to an editor that is gone. Only "Connection refused" says so, as in the Desktop's own `socket`. It never waits. (macOS
/// also refuses when 128 clients wait unaccepted; the Desktop accepts on a thread of its own, so its editor being busy does not do that.)
#[cfg(unix)]
fn left_behind(sock: &std::path::Path) -> bool {
    use std::os::{fd::{AsRawFd, FromRawFd, OwnedFd}, unix::ffi::OsStrExt};
    let name = sock.as_os_str().as_bytes();
    // SAFETY: all zeroes is a valid sockaddr_un, and the path is copied only when it fits with its closing zero.
    let mut to: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if name.len() >= to.sun_path.len() {
        return false;
    }
    to.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (d, s) in to.sun_path.iter_mut().zip(name) {
        *d = *s as libc::c_char;
    }
    // SAFETY: a plain socket call; the descriptor is owned (and closed) from here on.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return false;
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: `fd` is open, and `to` is a whole sockaddr_un.
    unsafe {
        libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK);
        let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
        libc::connect(fd.as_raw_fd(), (&raw const to).cast(), len) != 0
            && std::io::Error::last_os_error().kind() == std::io::ErrorKind::ConnectionRefused
    }
}
#[cfg(all(test, unix))]
#[test]
fn an_editor_that_cannot_be_asked_is_not_a_closed_one() {
    let dir = crate::plat::tmp::short_dir("blood-ask");
    let (dir, pro) = (PathBuf::from(&*dir), "/p/blood-ask/a.kicad_pro");
    let look = || editor_in(Ok(Some(dir.clone())), pro);
    assert_eq!(editor_in(Ok(None), pro), Editor::Closed);
    assert_eq!(look(), Editor::Closed);
    let sock = dir.join(format!("{:016x}.sock", project_hash(&super::canonical::name_of(pro))));
    std::fs::write(&sock, "").unwrap();
    assert!(matches!(look(), Editor::Unknown(_)), "the Desktop does not listen there");
    std::fs::remove_file(&sock).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    assert_eq!(look(), Editor::Here(sock.to_str().unwrap().into()));
    drop(listener);
    assert_eq!(editor_in(Err("no folder".into()), pro), Editor::Unknown("no folder".into()));
}
#[cfg(all(test, unix))]
#[test]
fn a_socket_left_by_a_closed_desktop_is_not_an_open_editor() {
    let dir = crate::plat::tmp::short_dir("blood-left");
    let sock = std::path::Path::new(&dir).join("a.sock");
    assert!(!left_behind(&sock), "no file says nothing");
    let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    assert!(!left_behind(&sock));
    // an editor whose queue is full is still there, and is not waited for
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `l` is a listening socket; this only shortens its queue.
        unsafe { libc::listen(std::os::fd::AsRawFd::as_raw_fd(&l), 1) };
        let from = std::time::Instant::now();
        for _ in 0..50 {
            assert!(!left_behind(&sock));
        }
        assert!(from.elapsed().as_secs() < 5);
    }
    drop(l);
    // (a child another test is just starting holds a copy of the listener until its exec)
    assert!(sock.exists() && (0..100).any(|_| left_behind(&sock) || { std::thread::sleep(std::time::Duration::from_millis(50)); false }));
    // refused just after it was made: its editor may be starting
    let made = std::fs::File::open(sock.parent().unwrap()).unwrap();
    let old = |ago: u64| {
        made.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(ago)).unwrap();
        settled(&made.metadata().unwrap())
    };
    assert!(!old(0) && !old(1) && old(3));
}
/// The Desktop editor's named pipe, by its bare name: the nng dialer puts `\\.\pipe\` before it.
/// The hash is over std's canonical path, `\\?\` prefix included, as the Desktop makes it.
#[cfg(windows)]
pub(super) fn desktop_socket(project: &str) -> Option<String> {
    if std::env::var("BACKPLANE_KICAD_ENGINE").as_deref() == Ok("legacy") {
        return None;
    }
    let name = project_pipe(std::fs::canonicalize(project).ok()?.to_str()?);
    // Any account can make a pipe of this name first: only this user's own Desktop is trusted.
    crate::plat::ipc::served_by_me(&name).then_some(name)
}
#[cfg(any(windows, test))]
fn project_pipe(canonical: &str) -> String {
    format!("backplane-blood-{:016x}", project_hash(canonical))
}

/// FNV-1a of the canonical project path, as the Desktop names its socket (kicad_blood_embed.rs).
fn project_hash(canonical: &str) -> u64 {
    canonical.bytes().fold(0xcbf29ce484222325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

const CLI: &str = "blood-kicad-cli";
const SERVER: &str = "kicad-blood-ipc";
/// Where the server reads KiCad's schema: it looks beside itself only on Linux.
pub(super) const SCHEMA_ENV: &str = "KICAD_API_DESCRIPTOR";

// The built-in descriptor covers the handshake only. Reuse the installed
// KiCad schema when the standalone Blood binaries ship without api.desc.
static SCHEMA: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static DISCOVERED_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
// Verbatim Windows paths (including current_exe in a long install folder)
// require native separators all the way to the file.
fn descriptor_path(root: &str) -> PathBuf {
    Path::new(root).join("share").join("backplane").join("api.desc")
}

pub(super) fn remember_schema(root: &str) {
    if SCHEMA.get().is_some() || root.is_empty() {
        return;
    }
    let desc = descriptor_path(root).to_string_lossy().into_owned();
    if Path::new(&desc).is_file()
        && super::proto::load(&desc).knows("kiapi.common.commands.GetOpenDocuments")
    {
        let _ = SCHEMA.set(desc);
    }
}
pub(super) fn schema() -> String {
    if let Some(s) = SCHEMA.get() {
        return s.clone();
    }
    for dir in runtime_dirs().unwrap_or_default().into_iter().chain(standalone_runtime_dirs()) {
        remember_schema(&dir.to_string_lossy());
        if let Some(parent) = dir.parent() {
            remember_schema(&parent.to_string_lossy());
        }
        if let Some(s) = SCHEMA.get() {
            return s.clone();
        }
    }
    String::new()
}

pub(super) async fn runtime() -> Option<ipc::Env> {
    runtime_in(&[]).await
}

pub(super) async fn runtime_in(managed: &[PathBuf]) -> Option<ipc::Env> {
    let managed = managed.to_vec();
    tokio::task::spawn_blocking(move || discover_in(&managed)).await.ok().flatten()
}

fn described(cli: &Path, manifest: Value) -> Option<ipc::Env> {
    let version = manifest["version"].as_str()?;
    let root = cli.parent()?.parent()?.to_string_lossy().into_owned();
    let api = manifest["apiVersion"].as_u64()?;
    let caps: Vec<String> = serde_json::from_value(manifest["capabilities"].clone()).ok()?;
    let status = kserve::status(true, true, version.contains("-bp."), version, api);
    if status != "ok" || !caps.iter().any(|c| c == "api-server") {
        return None;
    }
    Some(ipc::Env {
        cli: cli.to_string_lossy().into_owned(),
        root,
        version: version.into(),
        caps: kserve::caps_safe(&caps, api),
        status: status.into(),
        why: String::new(),
    })
}

fn discover_in(managed: &[PathBuf]) -> Option<ipc::Env> {
    let cli = executable_in(CLI, managed)?;
    #[cfg(windows)]
    let cli = {
        use std::os::windows::ffi::OsStrExt;
        // Use the extended path for CreateProcess when the program exceeds MAX_PATH.
        // Resolve the directory, keeping the bundled CLI and server names intact.
        if cli.as_os_str().encode_wide().count() >= 260 {
            cli.parent()?.canonicalize().ok()?.join(exe(CLI))
        } else {
            cli
        }
    };
    let server = cli.with_file_name(exe(SERVER));
    if ![&cli, &server]
        .iter()
        .all(|p| p.metadata().is_ok_and(|m| crate::plat::fs::runnable(&m)))
    {
        return None;
    }
    // A server upgrade can change which partial edits are safe even when
    // its protocol version stays the same. Probe once per installed binary.
    struct Probe {
        server: PathBuf,
        modified: std::time::SystemTime,
        size: u64,
        env: ipc::Env,
    }
    static CACHE: std::sync::Mutex<Option<Probe>> = std::sync::Mutex::new(None);
    let meta = server.metadata().ok()?;
    let modified = meta.modified().ok()?;
    let size = meta.len();
    let mut cache = CACHE.lock().ok()?;
    if let Some(p) = cache.as_ref() {
        if p.server == server && p.modified == modified && p.size == size {
            return Some(p.env.clone());
        }
    }
    // beside the programs, as the bundle has it, or in the folder above their bin
    let dir = cli.parent()?;
    remember_schema(&dir.to_string_lossy());
    remember_schema(&dir.parent().unwrap_or(dir).to_string_lossy());
    let (mut cmd, _home) = crate::proc::kicad_probe(&server);
    if !schema().is_empty() {
        cmd.env(SCHEMA_ENV, schema());
    }
    cmd.arg("--describe");
    let out = crate::proc::probe_output(cmd, std::time::Duration::from_secs(2))?;
    if !out.status.success() {
        return None;
    }
    let env = described(&cli, serde_json::from_slice(&out.stdout).ok()?)?;
    if let Ok(mut d) = DISCOVERED_DIR.lock() {
        *d = Some(dir.to_path_buf());
    }
    *cache = Some(Probe {
        server,
        modified,
        size,
        env: env.clone(),
    });
    Some(env)
}

pub(super) fn argv(env: &ipc::Env, project: &str, dir: &str, pid: u32) -> Vec<String> {
    let mut args = kserve::argv(&env.cli, project, dir, pid, &env.caps);
    let cli = Path::new(&env.cli);
    if is_cli(cli) {
        args.extend(["--human-client".into(), person()]);
        args.splice(
            ..2,
            [cli.with_file_name(exe(SERVER)).to_string_lossy().into_owned()],
        );
    }
    args
}

/// Blood answers a document change "OK" and an empty history "EMPTY" (its claims say "ok").
fn undone(result: Value, undo: bool) -> Result<Value, String> {
    let status = result["status"].as_str().unwrap_or("");
    if status.eq_ignore_ascii_case("ok") {
        return Ok(result);
    }
    if status == "EMPTY" {
        return Err(if undo {
            "Nothing to undo"
        } else {
            "Nothing to redo"
        }
        .into());
    }
    Err(match result["conflict"]["conflicting_actor"].as_str() {
        Some(who) if !who.is_empty() => format!("{who} is editing these items"),
        _ => format!("KiCad refused: {status}"),
    })
}

/// Blood keeps one schematic file open per project, and answers for that file whichever sheet a request
/// names. So each schematic request is checked against the file that is really open: a sheet is read and
/// changed only as its own document, never through the root or another sheet.
#[derive(Debug, PartialEq)]
pub(super) enum Sheet {
    Open,
    /// Another schematic, saved and not being edited, has to be closed first.
    Switch,
}

pub(super) const SHEETS_CAP: &str = "schematic-sheets";
const OTHER_SHEET: &str = "This KiCad edits one schematic sheet at a time";

/// The schematic a request is about, "" when it is about none.
fn sheet_wanted(path: &str, ty: &str, msg: &Value) -> String {
    let short = ty.rsplit('.').next().unwrap_or(ty);
    let doc = [&msg["header"]["document"], &msg["document"], msg]
        .into_iter()
        .find(|d| !d["type"].is_null());
    let schematic = doc.map(|d| d["type"] == "DOCTYPE_SCHEMATIC" || d["type"] == 1);
    let names_one = schematic.is_some()
        || ty.starts_with("kiapi.schematic.")
        || matches!(short, "BeginCommit" | "EndCommit" | "OpenDocument");
    if !names_one || schematic == Some(false) {
        String::new()
    } else if path.ends_with(".kicad_sch") {
        path.into()
    } else if schematic == Some(true) {
        super::checkrun::root_sch(path)
    } else {
        String::new()
    }
}

fn same_file(a: &str, b: &str) -> bool {
    a == b
        || std::fs::canonicalize(a)
            .ok()
            .zip(std::fs::canonicalize(b).ok())
            .is_some_and(|(a, b)| a == b)
}

pub(super) fn is_root(path: &str) -> bool {
    same_file(path, &super::checkrun::root_sch(path))
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn in_use(want: &str) -> String {
    format!("{OTHER_SHEET}, and another sheet is being edited. Try {want} again in a moment. Nothing was changed")
}

/// `open`: the schematic Blood has open and whether it has unsaved changes. `sheets`: this server finds
/// a sub-sheet by the request's own sheet path (`SHEETS_CAP`).
fn sheet_state(
    want: &str,
    ty: &str,
    msg: &Value,
    open: Option<(&str, bool)>,
    desktop: bool,
    sheets: bool,
) -> Result<Sheet, String> {
    if !sheets && msg["header"]["document"]["sheet_path"]["path"]
        .as_array()
        .or_else(|| msg["document"]["sheet_path"]["path"].as_array())
        .is_some_and(|p| p.len() > 1)
    {
        return Err(format!(
            "{OTHER_SHEET}: to work on a sub-sheet, give its own .kicad_sch file as the path, without `sheet`. Nothing was changed"
        ));
    }
    let Some((open, unsaved)) = open.filter(|(open, _)| !same_file(open, want)) else {
        return Ok(Sheet::Open);
    };
    let (want, open) = (file_name(want), file_name(open));
    let opening = matches!(
        ty.rsplit('.').next(),
        Some("GetOpenDocuments" | "OpenDocument")
    );
    Err(if desktop {
        format!("{OTHER_SHEET}: {open} is open in the Desktop editor. Open {want} there to edit it. Nothing was changed")
    } else if !opening {
        in_use(want)
    } else if unsaved {
        format!("{OTHER_SHEET}: {open} has unsaved changes. Save it, then edit {want}. Nothing was changed")
    } else {
        return Ok(Sheet::Switch);
    })
}

/// Which sheet each client works on, (project, client, sheet), and until when that keeps the others waiting.
type Leases = std::collections::HashMap<(String, String, String), std::time::Instant>;
static LEASES: std::sync::LazyLock<std::sync::Mutex<Leases>> =
    std::sync::LazyLock::new(Default::default);
/// Between the requests of one edit.
const STEP_HELD: std::time::Duration = std::time::Duration::from_secs(1);
/// A client that never ends its commit does not keep the other sheets closed for longer than this.
const COMMIT_HELD: std::time::Duration = std::time::Duration::from_secs(120);
const SHEET_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// Take `sheet` for this request, or say that another sheet of the project is in use.
fn lease(leases: &mut Leases, pro: &str, client: &str, sheet: &str, short: &str) -> bool {
    let now = std::time::Instant::now();
    leases.retain(|_, until| *until > now);
    let opening = matches!(short, "GetOpenDocuments" | "OpenDocument");
    if opening && leases.keys().any(|(p, _, s)| p == pro && s != sheet) {
        return false;
    }
    let key = (pro.to_owned(), client.to_owned(), sheet.to_owned());
    match short {
        "BeginCommit" => drop(leases.insert(key, now + COMMIT_HELD)),
        "EndCommit" => drop(leases.insert(key, now + STEP_HELD)),
        "SaveDocument" | "RevertDocument" | "CloseDocument" => drop(leases.remove(&key)),
        _ => {
            let until = leases.entry(key).or_insert(now);
            *until = (*until).max(now + STEP_HELD);
        }
    }
    true
}

/// The schematics Blood has open and whether each is unsaved. The first is the one a request without a
/// sheet path reaches; the others are its sub-sheets.
async fn open_schematics(sock: &str) -> Result<Vec<(String, bool)>, String> {
    open_files(sock, ".kicad_sch").await
}

/// The files of one kind Blood has open and whether each is unsaved.
async fn open_files(sock: &str, ext: &str) -> Result<Vec<(String, bool)>, String> {
    let docs = v2::call(sock, "", "ListDocuments", json!({})).await?;
    let docs = docs["documents"]
        .as_array()
        .ok_or("KiCad did not list its documents")?;
    Ok(docs
        .iter()
        .filter_map(|d| {
            let path = d["path"].as_str().or_else(|| d["doc_id"].as_str())?;
            path.ends_with(ext)
                .then(|| (path.to_owned(), d["modified"] == true))
        })
        .collect())
}

/// The board and schematic files Blood holds unsaved edits of.
pub(crate) async fn unsaved_files(sock: &str) -> Result<Vec<String>, String> {
    let mut all = open_files(sock, ".kicad_pcb").await?;
    all.extend(open_schematics(sock).await?);
    Ok(all.into_iter().filter(|(_, unsaved)| *unsaved).map(|(f, _)| f).collect())
}

/// Whether a file of this kind has unsaved edits, sub-sheets included. Blood answers GetOpenDocuments
/// with an error for a kind it has not open, and GetDocumentModifiedState only for the root's own file.
pub(super) async fn unsaved(sock: &str, ext: &str) -> Result<bool, String> {
    Ok(open_files(sock, ext).await?.iter().any(|(_, unsaved)| *unsaved))
}

/// A symbol's own sheet path, sent back with its edit, has one step. In a sub-sheet opened as its own
/// document that is the file itself. In the root Blood (up to 1a8ebb6) gives an id it made up on opening
/// and then refuses it. Both mean the document that is open; another top-level sheet's id stays.
pub(super) fn drop_own_sheet(path: &str, msg: &mut Value) {
    if !path.ends_with(".kicad_sch") {
        return;
    }
    for at in ["/header/document", "/document"] {
        let Some(doc) = msg.pointer_mut(at).and_then(Value::as_object_mut) else {
            continue;
        };
        let steps = doc.get("sheet_path").and_then(|s| s["path"].as_array());
        let own = match steps.map(Vec::as_slice) {
            Some([]) => true,
            Some([step]) => {
                let id = step["value"].as_str().or(step.as_str()).unwrap_or("");
                !is_root(path) || !names_sheet(path, id)
            }
            _ => false,
        };
        if own {
            doc.remove("sheet_path");
        }
    }
}

/// Whether the root schematic or its project knows this sheet id.
fn names_sheet(path: &str, id: &str) -> bool {
    [path.to_owned(), ipc::pro_of(path)]
        .iter()
        .any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains(id)))
}

/// A Desktop request: answered here, or to be sent, with the places of the sheet it is about.
pub(super) enum Desk {
    Answer(Value),
    Ask(Vec<Value>),
}

/// Whether the Desktop editor works on sub-sheets. Its yes holds while it runs, and is not asked for again. An editor too busy
/// to answer has not said no: the request is then to be tried again, not sent to another path.
async fn desktop_sheets(gui: &super::embed::GuiRoute) -> Result<bool, String> {
    static ABLE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<(String, u32)>>> =
        std::sync::LazyLock::new(Default::default);
    let editor = (gui.sock.clone(), gui.pid);
    if ABLE.lock().is_ok_and(|a| a.contains(&editor)) {
        return Ok(true);
    }
    let got = super::embed::gui_call(gui, "kiapi.backplane.GetCapabilities", json!({})).await;
    if got["ok"] == true {
        let able = got["message"].to_string().contains(&format!("\"{SHEETS_CAP}\""));
        // the same socket serves the next editor too, so it is remembered by process
        if let (true, true, Ok(mut a)) = (able, gui.pid != 0, ABLE.lock()) {
            a.insert(editor);
        }
        return Ok(able);
    }
    // an editor from before this command
    if matches!(got["status"].as_str(), Some("AS_UNHANDLED" | "AS_UNIMPLEMENTED")) {
        return Ok(false);
    }
    let why = got["error"].as_str().unwrap_or("no reply");
    Err(format!("The Desktop editor is busy ({why}). Nothing was changed: try again in a moment"))
}

/// The Desktop's own server finds any sheet under the schematic it has open first, the person's open copy when there is
/// one. So a request made for another sheet's file is given that sheet's place, and is not refused.
pub(super) async fn desktop_sheet(
    gui: &super::embed::GuiRoute,
    path: &str,
    ty: &str,
    msg: &mut Value,
) -> Result<Desk, String> {
    let want = sheet_wanted(path, ty, msg);
    if want.is_empty() {
        return Ok(Desk::Ask(vec![]));
    }
    drop_own_sheet(path, msg);
    let docs = open_schematics(&gui.sock).await?;
    let Some(root) = docs.first().map(|(p, _)| p.clone()) else {
        return Ok(Desk::Ask(vec![]));
    };
    let nested = ["/header/document", "/document"].iter().any(|at| {
        msg.pointer(at)
            .and_then(|d| d["sheet_path"]["path"].as_array())
            .is_some_and(|p| p.len() > 1)
    });
    if !nested && same_file(&root, &want) {
        return Ok(Desk::Ask(vec![]));
    }
    if !desktop_sheets(gui).await? {
        return sheet_state(&want, ty, msg, Some((&root, false)), true, false).map(|_| Desk::Ask(vec![]));
    }
    if nested {
        return Ok(Desk::Ask(vec![]));
    }
    let at = sheet_at(&root, &want).await;
    if at.is_empty() {
        let (want, root) = (file_name(&want), file_name(&root));
        return Err(format!("{want} is not a sheet under {root}, which the Desktop editor has open. Open {want} there to edit it. Nothing was changed"));
    }
    let short = ty.rsplit('.').next().unwrap_or(ty);
    if short == "OpenDocument" {
        // It is reached through the root, which is open: say where
        let ask = "kiapi.common.commands.GetOpenDocuments";
        let mut got = super::embed::gui_call(gui, ask, json!({"type": "DOCTYPE_SCHEMATIC"})).await;
        if got["ok"] != true {
            return Err(got["error"].as_str().unwrap_or("KiCad did not answer").into());
        }
        got["message"] = json!({"document": got["message"]["documents"][0].take()});
        shape(short, &at, &mut got["message"]);
        return Ok(Desk::Answer(json!({"type": format!("{ty}Response"), "message": got["message"].take()})));
    }
    address(msg, short, &at);
    Ok(Desk::Ask(at))
}

/// The place of the sheet a headless request is about, when it is a sheet under the project's root schematic: it is then
/// reached through the root, which is what gives its parts the references they have in this project.
pub(super) async fn child_sheet(path: &str, ty: &str, msg: &Value) -> Option<(String, Vec<Value>)> {
    let want = sheet_wanted(path, ty, msg);
    if want.is_empty() || is_root(&want) {
        return None;
    }
    let root = super::checkrun::root_sch(&want);
    let at = sheet_at(&root, &want).await;
    (!at.is_empty()).then_some((root, at))
}

async fn sheet_at(root: &str, file: &str) -> Vec<Value> {
    let (root, file) = (root.to_owned(), file.to_owned());
    tokio::task::spawn_blocking(move || super::xprobe::sheet_ids(&root, &file))
        .await
        .unwrap_or_default()
}

/// An answer for the whole schematic, as the sheet's own: every place it is used, with what is below it.
pub(super) fn shape(short: &str, at: &[Value], message: &mut Value) {
    if short == "OpenDocument" && message["document"].is_object() {
        message["document"]["sheet_path"] = at[0].clone();
    } else if short == "GetSchematicHierarchy" {
        message["top_level_sheets"] = json!(sheets_at(&message["top_level_sheets"], at));
    }
}

/// Put the sheet's (first) place in a request. A commit that names no document would mean the board. A save is the whole
/// schematic's, as in KiCad: an edit through a sheet can reach the sheets below it.
pub(super) fn address(msg: &mut Value, short: &str, at: &[Value]) {
    let Some(at) = at.first().filter(|_| short != "SaveDocument") else {
        return;
    };
    if matches!(short, "BeginCommit" | "EndCommit") && !msg["header"]["document"].is_object() {
        msg["header"]["document"] = json!({"type": "DOCTYPE_SCHEMATIC"});
    }
    for doc in ["/header/document", "/document"] {
        let Some(doc) = msg.pointer_mut(doc).filter(|d| d.is_object()) else {
            continue;
        };
        // a part's own place is already whole
        if doc["sheet_path"]["path"].as_array().is_none_or(|p| p.len() < 2) {
            doc["sheet_path"] = at.clone();
        }
    }
}

/// The part of a hierarchy at a sheet's path.
fn sheets_at(tops: &Value, at: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    for n in tops.as_array().into_iter().flatten() {
        if at.iter().any(|at| at["path"] == n["path"]["path"]) {
            out.push(n.clone());
        } else {
            out.extend(sheets_at(&n["children"], at));
        }
    }
    out
}

/// Closing the root loses all sheets. Its own modified flag covers only one file.
pub(super) async fn schematics_clean(pro: &str) -> bool {
    let Some(sock) = ipc::ready_socket(pro).await else { return false };
    let Ok(list) = v2::call(&sock, "", "ListDocuments", json!({})).await else { return false };
    let Some(docs) = list["documents"].as_array() else { return false };
    let mut found = false;
    for d in docs {
        let Some(file) = d["path"].as_str().or_else(|| d["doc_id"].as_str()) else { return false };
        if !file.ends_with(".kicad_sch") { continue }
        if d["modified"] != false { return false }
        found = true;
    }
    found
}

/// Whether a save of the root has work to do in one of its sheets.
pub(super) async fn sheets_unsaved(sock: &str) -> bool {
    open_schematics(sock)
        .await
        .is_ok_and(|docs| docs.iter().skip(1).any(|(_, unsaved)| *unsaved))
}

/// Before a v1 request goes to Blood. `sock` is None while no server runs: it then opens what is asked.
pub(super) async fn sheet_gate(
    sock: Option<&str>,
    pro: &str,
    path: &str,
    ty: &str,
    msg: &Value,
    client: &str,
    desktop: bool,
    sheets: bool,
) -> Result<Sheet, String> {
    let want = sheet_wanted(path, ty, msg);
    if want.is_empty() {
        return Ok(Sheet::Open);
    }
    let until = std::time::Instant::now() + SHEET_WAIT;
    let short = ty.rsplit('.').next().unwrap_or(ty);
    loop {
        // The lease comes first: after it no other client closes the sheet that is found open
        let leased = desktop
            || LEASES
                .lock()
                .is_ok_and(|mut l| lease(&mut l, pro, client, &want, short));
        let state = if leased {
            let docs = match sock {
                Some(sock) => open_schematics(sock).await?,
                None => vec![],
            };
            let unsaved = docs.iter().any(|(_, m)| *m);
            let open = docs.first().map(|(p, _)| (p.as_str(), unsaved));
            sheet_state(&want, ty, msg, open, desktop, sheets)
        } else {
            Err(in_use(file_name(&want)))
        };
        if state.is_err() && !desktop {
            if leased {
                if let Ok(mut l) = LEASES.lock() {
                    l.remove(&(pro.to_owned(), client.to_owned(), want.clone()));
                }
            }
            // Another client's edit is short: wait for it, and for its save, before refusing
            if short == "GetOpenDocuments" && std::time::Instant::now() < until {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
        }
        return state;
    }
}

/// A browser's edits all come as the same person, whose commits cannot overlap: they go one after another.
async fn browser_turn(pro: &str) -> tokio::sync::OwnedMutexGuard<()> {
    type Turns = std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>;
    static TURNS: std::sync::LazyLock<std::sync::Mutex<Turns>> =
        std::sync::LazyLock::new(Default::default);
    let turn = TURNS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(pro.to_owned())
        .or_default()
        .clone();
    turn.lock_owned().await
}

/// Whether the person's next undo or redo step is only the refill a saved edit ends with.
async fn refill_is_next(sock: &str, path: &str, undo: bool) -> bool {
    if !path.ends_with(".kicad_pcb") {
        return false;
    }
    let Ok(steps) = v2::call(sock, path, "InspectUndoRedo", json!({"redo": !undo})).await else {
        return false;
    };
    refill_last(&steps)
}

/// Blood names the person's own steps "".
fn refill_last(steps: &Value) -> bool {
    let mine = steps["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| g["actor"] == "")
        .next_back();
    mine.is_some_and(|g| g["description"] == "RefillZones")
}

struct Browser<'a> {
    hub: &'a Arc<Hub>,
    path: &'a str,
    env: ipc::Env,
}
impl kedit::Call for Browser<'_> {
    fn call<'a>(&'a self, ty: &'a str, msg: Value) -> kedit::Fut<'a> {
        Box::pin(async move {
            let mut reply = ipc::kicad_ipc(self.hub, self.path, ty, msg).await?;
            let mut body = reply["message"].take();
            for key in ["not_saved", "format_upgrade", "kicad_load_changes"] {
                if reply[key].is_string() {
                    if !body.is_object() {
                        body = json!({})
                    }
                    body[key] = reply[key].take();
                }
            }
            Ok(body)
        })
    }
    fn check<'a>(&'a self) -> kedit::Fut<'a> {
        Box::pin(async move {
            if let Some(why) = super::checkrun::refused(self.hub, self.path).await { return Err(why) }
            super::checkrun::report_of(self.hub, self.path)
                .await
                .ok_or_else(|| "KiCad returned no check report".to_string())
        })
    }
    fn caps(&self) -> Vec<String> {
        self.env.caps.clone()
    }
    fn served(&self) -> Option<&'static str> {
        ipc::SERVED.try_with(|s| s.borrow().last()).ok().flatten()
    }
    fn raw_commit_open(&self) -> bool {
        true
    }
}

pub(super) async fn rpc(hub: &Arc<Hub>, method: &str, p: &Value) -> Result<Value, String> {
    // Match registered project paths on Windows. The pipe hash separately
    // uses the verbatim form shared with Desktop.
    let root =
        crate::plat::fs::canonicalize(p["root"].as_str().unwrap_or("")).map_err(|e| e.to_string())?;
    let file = crate::plat::fs::canonicalize(root.join(p["path"].as_str().unwrap_or("")))
        .map_err(|e| e.to_string())?;
    let path = file.to_str().ok_or("Invalid path")?;
    if !file.starts_with(&root)
        || !file.is_file()
        || !(path.ends_with(".kicad_pcb") || path.ends_with(".kicad_sch"))
        || !super::known_root(hub, root.to_str().unwrap_or(""), path).await
    {
        return Err("Expected a board or schematic in an open project".into());
    }
    if hub.setting("kicad.engine").await.as_deref() == Some("legacy") {
        return Err("Native KiCad disabled".into());
    }
    let pro = ipc::known_pro(path).await?;
    let socket = if hub.setting("kicad.ipc").await.as_deref() == Some("off") {
        None
    } else if let Some(sock) = desktop_socket(&pro) {
        Some(sock)
    } else if runtime().await.is_some() {
        ipc::ready_socket(&pro).await
    } else {
        None
    };
    let board = path.ends_with(".kicad_pcb");
    let schematics = match socket.as_deref().filter(|_| !board) {
        Some(sock) => open_schematics(sock).await?,
        None => vec![],
    };
    // Whether requests reach this file: another sheet's contents are never shown or saved as this one's
    let mine = board || schematics.iter().any(|(open, _)| same_file(open, path));
    if method == "kicad.blood.scene" {
        let snapshot =
            if !mine {
                None
            } else if super::embed::gui_route(&pro).is_some() || ipc::headless_active(&pro).await {
                let kind = if path.ends_with(".kicad_pcb") {
                    "DOCTYPE_PCB"
                } else {
                    "DOCTYPE_SCHEMATIC"
                };
                let docs = ipc::kicad_ipc(
                    hub,
                    path,
                    "kiapi.common.commands.GetOpenDocuments",
                    json!({"type":kind}),
                )
                .await?;
                let doc = docs["message"]["documents"]
                    .as_array()
                    .and_then(|ds| crate::agents::design::match_open_document(ds, path, kind));
                if let Some(doc) = doc {
                    let mut r = ipc::kicad_ipc(
                        hub,
                        path,
                        "kiapi.common.commands.SaveDocumentToString",
                        json!({"document":doc}),
                    )
                    .await?;
                    let Value::String(text) = r["message"]["contents"].take() else {
                        return Err("Missing live document contents".into());
                    };
                    Some(text.into_bytes())
                } else {
                    None
                }
            } else {
                None
            };
        let modified = if let Some(sock) = socket.as_deref() {
            let docs = v2::call(sock, path, "ListDocuments", json!({})).await.ok();
            docs.as_ref()
                .and_then(|d| d["documents"].as_array())
                .and_then(|ds| v2::document(ds, path))
                .and_then(|d| d["modified"].as_bool())
        } else {
            None
        };
        let claims = if let Some(sock) = socket {
            v2::call(&sock, path, "ListClaims", json!({})).await.ok()
        } else {
            None
        };
        let mut scene = tokio::task::spawn_blocking(move || scene::read(&file, snapshot))
            .await
            .map_err(|e| e.to_string())??;
        if let Some(dirty) = modified {
            scene["dirty"] = json!(dirty);
            scene["info"]["dirty"] = json!(u32::from(dirty));
        }
        if let Some(c) = claims {
            scene["leases"] = json!(v2::leases(&c));
            scene["revision"] = c["current_seq"].clone();
        }
        return Ok(scene);
    }
    if crate::copy::on() {
        return Err("Edits are unavailable in a copy".into());
    }
    if let Some(why) = super::embed::cannot_ask(&pro) {
        return Err(why);
    }
    if method == "kicad.blood.takeover" {
        return v2::takeover(&socket.ok_or("No active Blood server")?, path, p).await;
    }
    let ops = p["ops"]
        .as_array()
        .ok_or("Expected KiCad edit operations")?;
    if let [op] = ops.as_slice() {
        if op["check"] == true {
            // Prefer the open document including unsaved edits. A CLI check
            // is valid only for a saved file, never as a silent retry after a
            // failed live check.
            // A sub-sheet is checked through the project's root schematic.
            let root = if board { path.to_owned() } else { super::checkrun::root_sch(path) };
            let mut live = socket;
            if live.is_none()
                && is_cli(&ipc::runtime(hub).await.cli)
            {
                let kind = if board {
                    "DOCTYPE_PCB"
                } else {
                    "DOCTYPE_SCHEMATIC"
                };
                ipc::kicad_ipc(
                    hub,
                    &root,
                    "kiapi.common.commands.GetOpenDocuments",
                    json!({"type":kind}),
                )
                .await?;
                live = ipc::ready_socket(&pro).await;
            }
            if let Some(sock) = live.as_deref().filter(|_| !board) {
                // Another sheet is open: every edit there is saved, so the check of the files is right
                if !open_schematics(sock).await?.iter().any(|(open, _)| same_file(open, &root)) {
                    live = None;
                }
            }
            if let Some(sock) = live {
                if board {
                    // (the server of this project, whether the editor's or the headless one, is the package's own)
                    if let Some(why) = super::checkrun::refused(hub, path).await { return Err(why) }
                }
                let cmd = if board { "PcbRunDrc" } else { "SchRunErc" };
                let mut report = v2::call(&sock, &root, cmd, json!({})).await?;
                if report["ok"] != true {
                    return Err(report["error"]
                        .as_str()
                        .unwrap_or("Blood check failed")
                        .to_owned());
                }
                let rows = report["violations"]
                    .as_array_mut()
                    .ok_or("Missing Blood violations")?;
                for row in rows {
                    if let (Some(x), Some(y)) = (row["at_nm"][0].as_f64(), row["at_nm"][1].as_f64())
                    {
                        row["at"] = json!([x / 1e6, y / 1e6]);
                    }
                }
                return Ok(report);
            }
            if let Some(why) = super::checkrun::refused(hub, path).await { return Err(why) }
            let mut report = super::checkrun::report_of(hub, path)
                .await
                .ok_or("KiCad did not return a check report")?;
            if !report["violations"].is_array() {
                let sheets = report["sheets"]
                    .as_array()
                    .ok_or("Invalid KiCad check report")?;
                report["violations"] = Value::Array(
                    sheets
                        .iter()
                        .flat_map(|sheet| {
                            sheet["violations"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .cloned()
                        })
                        .collect(),
                );
            }
            return Ok(report);
        }
        if op["undo"] == true || op["redo"] == true {
            let cmd = if op["undo"] == true {
                "UndoActor"
            } else {
                "RedoActor"
            };
            if !board && socket.is_some() && !schematics.iter().any(|(open, _)| same_file(open, path)) {
                return Err(if op["undo"] == true { "Nothing to undo" } else { "Nothing to redo" }.into());
            }
            let sock = socket.ok_or("No active Blood server")?;
            let _turn = browser_turn(&pro).await;
            // An edit and the refill of the pours after it are one step to the person
            let undo = op["undo"] == true;
            if undo && refill_is_next(&sock, path, undo).await {
                undone(v2::call(&sock, path, cmd, json!({})).await?, undo)?;
            }
            let result = undone(v2::call(&sock, path, cmd, json!({})).await?, undo)?;
            if !undo && refill_is_next(&sock, path, undo).await {
                return undone(v2::call(&sock, path, cmd, json!({})).await?, undo);
            }
            return Ok(result);
        }
        if op["save"] == true && !mine && socket.is_some() {
            return Ok(json!({"message": {}, "not_saved": super::savegate::NOTHING_CHANGED}));
        }
        if op["save"] == true {
            let kind = if path.ends_with(".kicad_pcb") {
                "DOCTYPE_PCB"
            } else {
                "DOCTYPE_SCHEMATIC"
            };
            let docs = ipc::kicad_ipc(
                hub,
                path,
                "kiapi.common.commands.GetOpenDocuments",
                json!({"type":kind}),
            )
            .await?;
            let doc = docs["message"]["documents"]
                .as_array()
                .and_then(|ds| crate::agents::design::match_open_document(ds, path, kind))
                .ok_or("Document is not open")?;
            return BROWSER
                .scope(
                    (),
                    ipc::kicad_ipc(
                        hub,
                        path,
                        "kiapi.common.commands.SaveDocument",
                        json!({"document":doc}),
                    ),
                )
                .await;
        }
    }
    let _turn = browser_turn(&pro).await;
    let ops = ops.iter().map(browser_op).collect::<Result<Vec<_>, _>>()?;
    let via = Browser {
        hub,
        path,
        env: ipc::runtime(hub).await,
    };
    let args =
        json!({"ops":ops,"message":p["message"].as_str().unwrap_or("Browser edit"),"check":false});
    ipc::SERVED
        .scope(
            Default::default(),
            BROWSER.scope((), kedit::run(&via, path, &args)),
        )
        .await
}

mod scene {
    use super::*;
    use std::{ffi::c_void, sync::OnceLock};
    /// Loads a library by its absolute path and never unloads it.
    #[cfg(unix)]
    fn library(file: &Path) -> Option<*mut c_void> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(file.as_os_str().as_bytes()).ok()?;
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        (!handle.is_null()).then_some(handle)
    }
    #[cfg(unix)]
    unsafe fn symbol(library: *mut c_void, name: &std::ffi::CStr) -> *mut c_void {
        unsafe { libc::dlsym(library, name.as_ptr()) }
    }
    #[cfg(windows)]
    fn library(file: &Path) -> Option<*mut c_void> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::LibraryLoader::{
            LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LoadLibraryExW,
        };
        let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
        // Its own folder and the system's: never the working directory or PATH.
        let handle = unsafe {
            LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            )
        };
        (!handle.is_null()).then_some(handle)
    }
    #[cfg(windows)]
    unsafe fn symbol(library: *mut c_void, name: &std::ffi::CStr) -> *mut c_void {
        use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
        unsafe { GetProcAddress(library, name.as_ptr().cast()) }
            .map_or(std::ptr::null_mut(), |f| f as *mut c_void)
    }
    #[repr(C)]
    #[derive(Default, Clone, serde::Serialize)]
    struct Info {
        kind: u32,
        dirty: u32,
        file_version: i64,
        revision: u64,
        item_count: u64,
        prim_count: u64,
        point_count: u64,
        string_bytes: u64,
        layer_count: u64,
        undo_count: u64,
        redo_count: u64,
        pending_count: u64,
        x0: i64,
        y0: i64,
        x1: i64,
        y1: i64,
    }
    #[repr(C)]
    #[derive(Default, Clone, serde::Serialize)]
    struct Item {
        uuid_hi: u64,
        uuid_lo: u64,
        x0: i64,
        y0: i64,
        x1: i64,
        y1: i64,
        at_x: i64,
        at_y: i64,
        kind: u32,
        parent: u32,
        layer: i32,
        angle: i32,
        first_prim: u32,
        prim_count: u32,
        name_off: u32,
        name_len: u32,
        net_off: u32,
        net_len: u32,
        flags: u32,
        reserved: u32,
    }
    #[repr(C)]
    #[derive(Default, Clone, serde::Serialize)]
    struct Layer {
        id: i32,
        kind: u32,
        name_off: u32,
        name_len: u32,
    }
    #[repr(C)]
    #[derive(Default, Clone, serde::Serialize)]
    struct Pt {
        x: i64,
        y: i64,
    }
    #[repr(C)]
    #[derive(Default, Clone, serde::Serialize)]
    struct Prim {
        kind: u32,
        layer: i32,
        item: u32,
        flags: u32,
        x0: i64,
        y0: i64,
        x1: i64,
        y1: i64,
        x2: i64,
        y2: i64,
        width: i64,
        first: u32,
        count: u32,
    }
    type CopyOut<T> = unsafe extern "C" fn(u64, *mut T, usize, *mut u64) -> i32;
    struct Api {
        open: unsafe extern "C" fn(*const u8, usize, *mut u64) -> i32,
        close: unsafe extern "C" fn(u64) -> i32,
        info: unsafe extern "C" fn(u64, *mut Info) -> i32,
        items: CopyOut<Item>,
        layers: CopyOut<Layer>,
        points: CopyOut<Pt>,
        prims: CopyOut<Prim>,
        strings: CopyOut<u8>,
        leave: unsafe extern "C" fn(),
    }
    static API: OnceLock<Api> = OnceLock::new();
    // Blood installs thread exit hooks. Keep the library loaded for the life of the host.
    fn load() -> Result<Api, String> {
        // Match Desktop's explicit override, including its error on an
        // invalid path. Never dlopen a library from an executable PATH entry.
        let file = if let Some((var, path)) = std::env::var_os("BACKPLANE_ECAD_LIB")
            .map(|p| ("BACKPLANE_ECAD_LIB", p))
            .or_else(|| std::env::var_os("KICAD_BLOOD_LIB").map(|p| ("KICAD_BLOOD_LIB", p)))
        {
            std::fs::canonicalize(&path).map_err(|e| format!("{var} {path:?}: {e}"))?
        } else {
            // kicad_blood.dll, libkicad_blood.dylib or libkicad_blood.so, as the Desktop loads it.
            let name = format!(
                "{}kicad_blood{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            );
            let mut dirs = Vec::new();
            if let Ok(d) = DISCOVERED_DIR.lock() {
                if let Some(dir) = d.as_ref() {
                    dirs.push(dir.clone());
                }
            }
            dirs.extend(runtime_dirs().unwrap_or_default());
            dirs.into_iter()
                .map(|dir| dir.join(&name))
                .find(|p| p.is_file())
                .ok_or("Install the Backplane-eCAD library or set BACKPLANE_ECAD_LIB or BACKPLANE_ECAD")?
        };
        // SAFETY: only the installed or host-configured library is loaded. All
        // signatures and repr(C) layouts correspond to kicad_blood.h ABI 1.
        unsafe {
            let handle = library(&file)
                .ok_or_else(|| format!("Could not load {}", file.display()))?;
            macro_rules! sym {
                ($name:literal,$ty:ty) => {{
                    let name = concat!($name, "\0").as_bytes();
                    let ptr = symbol(handle, std::ffi::CStr::from_bytes_with_nul_unchecked(name));
                    if ptr.is_null() {
                        return Err(format!("Missing Blood symbol {}", $name));
                    }
                    std::mem::transmute::<*mut c_void, $ty>(ptr)
                }};
            }
            if sym!("kb_abi_version", unsafe extern "C" fn() -> u32)() != 1 {
                return Err("Unsupported Backplane-eCAD ABI".into());
            }
            Ok(Api {
                open: sym!(
                    "kb_doc_open_bytes",
                    unsafe extern "C" fn(*const u8, usize, *mut u64) -> i32
                ),
                close: sym!("kb_doc_close", unsafe extern "C" fn(u64) -> i32),
                info: sym!("kb_doc_info", unsafe extern "C" fn(u64, *mut Info) -> i32),
                items: sym!("kb_scene_items", CopyOut<Item>),
                layers: sym!("kb_scene_layers", CopyOut<Layer>),
                points: sym!("kb_scene_points", CopyOut<Pt>),
                prims: sym!("kb_scene_prims", CopyOut<Prim>),
                strings: sym!("kb_scene_strings", CopyOut<u8>),
                leave: sym!("blood_thread_leave", unsafe extern "C" fn()),
            })
        }
    }
    struct Worker(&'static Api);
    impl Drop for Worker {
        fn drop(&mut self) {
            unsafe { (self.0.leave)() }
        }
    }
    thread_local! {static WORKER:Worker=Worker(API.get().unwrap());}
    struct Doc(u64, &'static Api);
    impl Drop for Doc {
        fn drop(&mut self) {
            unsafe {
                (self.1.close)(self.0);
            }
        }
    }
    fn check(code: i32) -> Result<(), String> {
        if code == 1 {
            Ok(())
        } else {
            Err(format!("Blood scene status {code}"))
        }
    }
    impl Doc {
        fn array<T: Default + Clone>(&self, n: u64, copy: CopyOut<T>) -> Result<Vec<T>, String> {
            if n == 0 {
                return Ok(Vec::new());
            }
            if n > 128 * 1024 * 1024 / std::mem::size_of::<T>() as u64 {
                return Err("Scene too large".into());
            }
            let mut data = vec![T::default(); n as usize];
            let mut got = 0;
            // SAFETY: this document is exclusive to the current call, the
            // destination has n initialized elements and got is disjoint.
            check(unsafe { copy(self.0, data.as_mut_ptr(), data.len(), &mut got) })?;
            if got != n {
                return Err("Incomplete Blood scene".into());
            }
            Ok(data)
        }
    }
    pub(super) fn read(file: &Path, snapshot: Option<Vec<u8>>) -> Result<Value, String> {
        if API.get().is_none() {
            let _ = API.set(load()?);
        }
        let a = WORKER.with(|w| w.0);
        if file.metadata().map_err(|e| e.to_string())?.len() > 128 * 1024 * 1024 {
            return Err("Document too large".into());
        }
        let dirty = snapshot
            .as_ref()
            .is_some_and(|bytes| std::fs::read(file).map_or(true, |saved| saved != *bytes));
        let data = match snapshot {
            Some(bytes) => bytes,
            None => std::fs::read(file).map_err(|e| e.to_string())?,
        };
        let mut h = 0;
        // SAFETY: data is immutable for the call, and Doc owns the resulting
        // handle until all arrays have been copied, including on early return.
        check(unsafe { (a.open)(data.as_ptr(), data.len(), &mut h) })?;
        let doc = Doc(h, a);
        let mut info = Info::default();
        check(unsafe { (a.info)(h, &mut info) })?;
        let strings = doc.array(info.string_bytes, a.strings)?;
        let text = |off: u32, len: u32| {
            strings
                .get(off as usize..)
                .and_then(|s| s.get(..len as usize))
                .and_then(|s| std::str::from_utf8(s).ok())
                .unwrap_or("")
        };
        info.dirty = u32::from(dirty);
        let mut items = doc
            .array(info.item_count, a.items)?
            .into_iter()
            .map(|i| {
                let mut v = json!(i);
                v["name"] = json!(text(i.name_off, i.name_len));
                if matches!(i.kind, 1 | 20) {
                    v["ref"] = v["name"].clone();
                }
                v["xNm"] = json!(i.at_x);
                v["yNm"] = json!(i.at_y);
                v["angleDeg"] = json!(i.angle as f64 / 1e6);
                for k in ["x0", "y0", "x1", "y1"] {
                    v[format!("{k}Nm")] = v[k].clone();
                }
                v["net"] = json!(text(i.net_off, i.net_len));
                let d = format!("{:016x}{:016x}", i.uuid_hi, i.uuid_lo);
                v["uuid"] = json!(format!(
                    "{}-{}-{}-{}-{}",
                    &d[..8],
                    &d[8..12],
                    &d[12..16],
                    &d[16..20],
                    &d[20..]
                ));
                v
            })
            .collect::<Vec<_>>();
        // Field metadata is in the same snapshot as the geometry. A second
        // read from disk could overwrite a live edit in the inspector.
        let mut by_id = std::collections::HashMap::new();
        for (index, item) in items.iter().enumerate() {
            if matches!(item["kind"].as_u64(), Some(1 | 20 | 27)) {
                by_id.insert(item["uuid"].as_str().unwrap_or_default().to_owned(), index);
            }
        }
        for raw in super::super::sexpr::forms(&data).unwrap_or_default() {
            if ![b"(footprint".as_slice(), b"(symbol", b"(sheet"]
                .iter()
                .any(|tag| raw.starts_with(tag))
            {
                continue;
            }
            let sx = super::super::sexpr::parse(raw);
            let Some(index) = by_id.get(sx.attr("uuid")) else {
                continue;
            };
            let item = &mut items[*index];
            let mut fields = json!({});
            for prop in sx.all("property") {
                let key = prop.arg(0);
                let field = match key {
                    "Value" => "value",
                    "Reference" => "ref",
                    "Footprint" => "footprint",
                    "Sheetfile" | "Sheet file" => "sheetFile",
                    "Sheetname" | "Sheet name" => "sheetName",
                    _ => {
                        fields[key] = json!(prop.arg(1));
                        continue;
                    }
                };
                item[field] = json!(prop.arg(1));
            }
            if sx.name() == "footprint" {
                item["footprint"] = json!(sx.arg(0));
            }
            item["fields"] = fields;
        }
        let layers = doc
            .array(info.layer_count, a.layers)?
            .into_iter()
            .map(|l| {
                let mut v = json!(l);
                v["name"] = json!(text(l.name_off, l.name_len));
                v
            })
            .collect::<Vec<_>>();
        let primitives = doc
            .array(info.prim_count, a.prims)?
            .into_iter()
            .map(|p| {
                let mut v = json!(p);
                if p.kind == 5 {
                    v["text"] = json!(text(p.first, p.count))
                }
                v
            })
            .collect::<Vec<_>>();
        let mut result = json!({"info":info,"dirty":dirty,"points":doc.array(info.point_count,a.points)?,"strings":String::from_utf8_lossy(&strings)});
        result["layers"] = Value::Array(layers);
        result["items"] = Value::Array(items);
        result["primitives"] = Value::Array(primitives);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_blood_lacks_is_named_and_only_for_blood() {
        let why = super::lacks("/x/bin/blood-kicad-cli", "routing plan").unwrap();
        assert!(why.contains("no routing plan") && why.contains("press Go back in Settings > Labs"), "{why}");
        assert!(super::lacks("/x/bin/kicad-cli", "routing plan").is_none());
    }

    use super::*;
    #[test]
    fn a_request_reaches_only_the_sheet_that_is_open() {
        const GET: &str = "kiapi.common.commands.GetOpenDocuments";
        const ADD: &str = "kiapi.common.commands.CreateItems";
        let (root, sub) = ("/p/main.kicad_sch", "/p/power.kicad_sch");
        let sch = json!({"header": {"document": {"type": "DOCTYPE_SCHEMATIC"}}});
        let state = |want, ty, open, unsaved, desktop| {
            sheet_state(want, ty, &sch, Some((open, unsaved)), desktop, false)
        };
        for (want, open) in [(root, sub), (sub, root)] {
            assert_eq!(state(open, ADD, open, true, true), Ok(Sheet::Open));
            assert_eq!(state(want, GET, open, false, false), Ok(Sheet::Switch));
            assert!(state(want, ADD, open, false, false).is_err());
            assert!(state(want, GET, open, true, false).unwrap_err().contains("unsaved"));
            assert!(state(want, GET, open, false, true).unwrap_err().contains("Desktop"));
        }
        assert_eq!(sheet_state(sub, ADD, &sch, None, false, false), Ok(Sheet::Open));
        let nested = json!({"header": {"document": {"type": "DOCTYPE_SCHEMATIC", "sheet_path": {"path": [{"value": "a"}, {"value": "b"}]}}}});
        assert!(sheet_state(root, ADD, &nested, Some((root, false)), false, false).is_err());
        assert_eq!(sheet_state(root, ADD, &nested, Some((root, false)), false, true), Ok(Sheet::Open));

        assert_eq!(sheet_wanted(sub, ADD, &sch), sub);
        assert_eq!(sheet_wanted(sub, GET, &json!({"type": "DOCTYPE_PCB"})), "");
        assert_eq!(sheet_wanted("/p/main.kicad_pcb", ADD, &json!({"header": {"document": {"type": "DOCTYPE_PCB"}}})), "");
        assert_eq!(sheet_wanted(sub, "kiapi.backplane.GetCapabilities", &json!({})), "");
    }
    #[test]
    fn a_sheet_is_addressed_by_its_place_under_the_open_root() {
        let at = json!({"path": [{"value": "r"}, {"value": "a"}]});
        let mut begin = json!({});
        address(&mut begin, "BeginCommit", &[at.clone()]);
        assert_eq!(begin["header"]["document"], json!({"type": "DOCTYPE_SCHEMATIC", "sheet_path": at}));
        let mut save = json!({"document": {"type": "DOCTYPE_SCHEMATIC"}});
        address(&mut save, "SaveDocument", &[at.clone()]);
        assert_eq!(save, json!({"document": {"type": "DOCTYPE_SCHEMATIC"}}));
        address(&mut save, "RevertDocument", &[at.clone()]);
        assert_eq!(save["document"]["sheet_path"], at);
        assert!(save["header"].is_null());
        let leaf = json!({"path": at, "name": "A"});
        let tops = json!([{"path": {"path": [{"value": "r"}]}, "children": [leaf, {"path": {"path": [{"value": "r"}, {"value": "b"}]}}]}]);
        assert_eq!(sheets_at(&tops, &[at]), [leaf]);
    }
    #[test]
    fn a_made_up_sheet_id_means_the_open_sheet() {
        let dir = crate::plat::tmp::dir("blood-sheet");
        let at = |f: &str| dir.join(f).to_str().unwrap().to_owned();
        std::fs::write(at("p.kicad_pro"), r#"{"uuid":"other-top"}"#).unwrap();
        std::fs::write(at("p.kicad_sch"), "(kicad_sch (uuid \"root\"))").unwrap();
        std::fs::write(at("sub.kicad_sch"), "(kicad_sch (uuid \"sub\"))").unwrap();
        let kept = |file: &str, ids: &[&str]| {
            let steps: Vec<_> = ids.iter().map(|v| json!({"value": v})).collect();
            let mut m = json!({"header": {"document": {"sheet_path": {"path": steps}}}});
            drop_own_sheet(&at(file), &mut m);
            !m["header"]["document"]["sheet_path"].is_null()
        };
        assert!(!kept("p.kicad_sch", &["made-up"]));
        assert!(kept("p.kicad_sch", &["root"]));
        assert!(kept("p.kicad_sch", &["other-top"]));
        assert!(kept("p.kicad_sch", &["root", "child"]));
        assert!(!kept("sub.kicad_sch", &["sub"]));
        assert!(kept("sub.kicad_sch", &["sub", "child"]));
    }
    #[test]
    fn a_refill_is_undone_with_its_edit() {
        let step = |who: &str, what: &str| json!({"actor": who, "description": what});
        let steps = |s: &[Value]| json!({"groups": s});
        assert!(refill_last(&steps(&[step("", "Move"), step("", "RefillZones"), step("x", "Move")])));
        assert!(!refill_last(&steps(&[step("", "RefillZones"), step("", "Move")])));
        assert!(!refill_last(&steps(&[step("x", "RefillZones")])));
        assert!(!refill_last(&steps(&[])));
    }
    #[test]
    fn edits_of_two_sheets_take_turns() {
        let mut l = Leases::new();
        assert!(lease(&mut l, "p", "a", "root", "GetOpenDocuments"));
        assert!(!lease(&mut l, "p", "b", "sub", "GetOpenDocuments"));
        assert!(lease(&mut l, "p", "b", "root", "GetOpenDocuments"), "the same sheet is shared");
        assert!(lease(&mut l, "other", "b", "sub", "GetOpenDocuments"));
        lease(&mut l, "p", "b", "root", "SaveDocument");
        lease(&mut l, "p", "a", "root", "BeginCommit");
        lease(&mut l, "p", "a", "root", "CreateItems");
        let held = l[&("p".into(), "a".into(), "root".into())] - std::time::Instant::now();
        assert!(held > STEP_HELD, "a step does not shorten an open commit");
        lease(&mut l, "p", "a", "root", "EndCommit");
        assert!(!lease(&mut l, "p", "b", "sub", "GetOpenDocuments"), "not before the save");
        lease(&mut l, "p", "a", "root", "SaveDocument");
        assert!(lease(&mut l, "p", "b", "sub", "GetOpenDocuments"));
    }
    #[test]
    fn partial_updates_require_server_advertisement() {
        let cli = Path::new("/runtime/bin/blood-kicad-cli");
        let mut m = json!({"version": VERSION, "apiVersion":2, "capabilities":["api-server"]});
        assert_eq!(described(cli, m.clone()).unwrap().caps, ["api-server"]);
        m["capabilities"] = json!(["api-server", kserve::FP_CAP]);
        assert_eq!(
            described(cli, m.clone()).unwrap().caps,
            ["api-server", kserve::FP_CAP]
        );
        m["apiVersion"] = json!(1);
        assert!(described(cli, m).is_none());
        assert!(described(cli, Value::Null).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn descriptor_in_a_verbatim_runtime_uses_native_separators() {
        let root = format!(r"\\?\C:\{}\{}\Backplane Desktop\kicad-blood", "x".repeat(130), "y".repeat(130));
        assert_eq!(
            descriptor_path(&root).as_os_str(),
            std::ffi::OsStr::new(&format!(r"{root}\share\backplane\api.desc"))
        );
    }

    #[test]
    fn blood_cli_is_known_with_and_without_exe() {
        assert!(is_cli("/runtime/bin/blood-kicad-cli"));
        assert!(is_cli(Path::new("bin").join("blood-kicad-cli.exe")));
        assert!(!is_cli("/usr/bin/kicad-cli"));
        assert!(!is_cli("/usr/bin/blood-kicad-cli.real"));
        assert!(!is_cli(""));
    }
    // The same path and name as pipe_matches_canonical_windows_project in the Desktop.
    #[test]
    fn desktop_pipe_name_matches_the_desktop() {
        assert_eq!(
            project_pipe(r"\\?\C:\PCB Demo\board.kicad_pro"),
            "backplane-blood-d0fe25ad03af2027"
        );
    }

    #[test]
    fn standalone_ipc_preserves_supervision() {
        let env = ipc::Env {
            cli: "/bin/blood-kicad-cli".into(),
            caps: vec!["idle-exit".into()],
            ..Default::default()
        };
        let args = argv(&env, "board.kicad_pro", "/run", 123);
        assert!(Path::new(&args[0]).ends_with(exe(SERVER)));
        assert_eq!(
            &args[1..6],
            [
                "board.kicad_pro",
                "--socket",
                "/run/api.sock",
                "--parent-pid",
                "123"
            ]
        );
        assert!(args.iter().any(|a| a == "--idle-exit"));
    }
    #[cfg(unix)]
    #[test]
    #[ignore = "requires BACKPLANE_KICAD_BLOOD and BLOOD_TEST_BOARD"]
    fn native_scene() {
        let path = std::env::var("BLOOD_TEST_BOARD").unwrap();
        let v = scene::read(Path::new(&path), None).unwrap();
        assert_eq!(v["dirty"], false);
        assert!(
            v["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["value"].is_string()
                    || (i["sheetName"].is_string() && i["sheetFile"].is_string())),
            "Missing inspector fields"
        );
        for key in ["items", "primitives", "layers"] {
            let n = v[key].as_array().unwrap().len();
            println!("{key} {n}");
            assert!(n > 0);
        }
    }
}

tokio::task_local! {static BROWSER: ();}
pub(super) fn browser_edit() -> bool {
    BROWSER.try_with(|_| ()).is_ok()
}
pub(super) fn person() -> String {
    super::coedit::client_name(&super::coedit::Who::Person)
}

// The browser submits a target and its changed attributes together. Keep
// attributes out of the kicad_edit selector, where they would be filters.
fn browser_op(input: &Value) -> Result<Value, String> {
    let mut op = input.clone();
    let keys = op.as_object().ok_or("Expected one KiCad operation")?;
    if keys.len() != 1 {
        return Err("Expected one KiCad operation".into());
    }
    let verb = keys.keys().next().unwrap().clone();
    match verb.as_str() {
        "move" | "set" | "delete" | "flip" => {
            let mut sel = op[&verb].take();
            if !["id", "ref"]
                .iter()
                .any(|k| sel[*k].as_str().is_some_and(|v| !v.is_empty()))
            {
                return Err("Select an item first".into());
            }
            if verb == "delete" && sel["id"].is_string() {
                return Ok(json!({"delete":sel["id"]}));
            }
            if verb == "move" {
                op["to"] = sel["at"].take();
                sel.as_object_mut().unwrap().remove("at");
            }
            if verb == "set" {
                for k in ["rot", "value", "footprint", "fields"] {
                    if let Some(v) = sel.as_object_mut().unwrap().remove(k) {
                        op[k] = v;
                    }
                }
            }
            op[&verb] = sel;
        }
        "add" => {
            let item = op["add"].as_object_mut().ok_or("Expected one item")?;
            if item.len() != 1
                || !matches!(
                    item.keys().next().unwrap().as_str(),
                    "wire" | "bus" | "label" | "track" | "via" | "zone"
                )
            {
                return Err("Unsupported browser item".into());
            }
            if let Some(t) = item.get_mut("track").and_then(Value::as_object_mut) {
                for (a, b) in [("start", "from"), ("end", "to")] {
                    if let Some(v) = t.remove(a) {
                        t.insert(b.into(), v);
                    }
                }
            }
        }
        "refill" | "check" => (),
        _ => return Err(format!("Unsupported browser operation {verb}")),
    }
    Ok(op)
}

// v2 commands use one JSON field in a protobuf Any. The host's embedded
// descriptor covers v1, so keep this extension local to the Blood transport.
pub(super) mod v2 {
    use super::*;
    use prost::Message;
    #[derive(Message)]
    struct Header {
        #[prost(string, tag = "2")]
        client: String,
    }
    #[derive(Message)]
    struct Payload {
        #[prost(string, tag = "1")]
        json: String,
    }
    #[derive(Message)]
    struct Any {
        #[prost(string, tag = "1")]
        url: String,
        #[prost(bytes = "vec", tag = "2")]
        bytes: Vec<u8>,
    }
    #[derive(Message)]
    struct Request {
        #[prost(message, optional, tag = "1")]
        header: Option<Header>,
        #[prost(message, optional, tag = "2")]
        body: Option<Any>,
    }
    #[derive(Message)]
    struct Status {
        #[prost(int32, tag = "1")]
        code: i32,
        #[prost(string, tag = "2")]
        error: String,
    }
    #[derive(Message)]
    struct Response {
        #[prost(message, optional, tag = "2")]
        status: Option<Status>,
        #[prost(message, optional, tag = "3")]
        body: Option<Any>,
    }

    pub(super) async fn call(
        socket: &str,
        path: &str,
        command: &str,
        args: Value,
    ) -> Result<Value, String> {
        as_client(socket, path, command, args, person()).await
    }
    // V2 compares document IDs byte for byte. A Windows server can have
    // verbatim Desktop paths and slash-separated lazy sheets in the same list.
    pub(super) fn document<'a>(docs: &'a [Value], path: &str) -> Option<&'a Value> {
        docs.iter().find(|d| d["doc_id"] == path).or_else(|| {
            docs.iter().find(|d| d["doc_id"].as_str().is_some_and(|id| same_file(id, path)))
        })
    }

    pub(crate) async fn as_client(
        socket: &str,
        path: &str,
        command: &str,
        args: Value,
        client: String,
    ) -> Result<Value, String> {
        #[cfg(windows)]
        let listed;
        #[cfg(windows)]
        let path = if command != "ListDocuments" && std::path::Path::new(path).is_absolute() {
            listed = request(socket, "", "ListDocuments", json!({}), client.clone()).await?;
            listed["documents"]
                .as_array()
                .and_then(|ds| document(ds, path))
                .and_then(|d| d["doc_id"].as_str())
                .unwrap_or(path)
        } else {
            path
        };
        request(socket, path, command, args, client).await
    }

    async fn request(
        socket: &str,
        path: &str,
        command: &str,
        mut args: Value,
        client: String,
    ) -> Result<Value, String> {
        args["doc_id"] = json!(path);
        let req = Request {
            header: Some(Header { client }),
            body: Some(Any {
                url: format!("type.googleapis.com/kiapi.backplane.v2.{command}"),
                bytes: Payload {
                    json: args.to_string(),
                }
                .encode_to_vec(),
            }),
        };
        let seconds = if matches!(command, "PcbRunDrc" | "SchRunErc") {
            90
        } else {
            3
        };
        let bytes = tokio::time::timeout(std::time::Duration::from_secs(seconds), async {
            let mut transport = super::super::nng::Req::dial(socket).await?;
            transport.request(&req.encode_to_vec()).await
        })
        .await
        .map_err(|_| "Blood IPC timed out")??;
        let r = Response::decode(bytes.as_slice()).map_err(|e| e.to_string())?;
        if let Some(s) = r.status {
            if s.code != 1 {
                return Err(s.error);
            }
        }
        let body = r.body.ok_or("Missing Blood response")?;
        let data = Payload::decode(body.bytes.as_slice()).map_err(|e| e.to_string())?;
        serde_json::from_str(&data.json).map_err(|e| e.to_string())
    }
    pub(super) fn leases(reply: &Value) -> Vec<Value> {
        reply["claims"].as_array().into_iter().flatten().map(|c|{
            let mut lease=json!({"id":c["token"].to_string(),"actor":c["actor_id"],"items":c["uuids"],"human":c["human"]});
            if let Some(b)=c["regions"].get(0){lease["boxMm"]=json!(["x1","y1","x2","y2"].map(|k|b[k].as_f64().unwrap_or_default()/1e6));}
            lease
        }).collect()
    }
    pub(super) async fn takeover(socket: &str, path: &str, p: &Value) -> Result<Value, String> {
        let id = p["token"].as_str().ok_or("Missing lease")?;
        let reply = call(socket, path, "ListClaims", json!({})).await?;
        let c = reply["claims"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| {
                c["token"].to_string() == id && c["actor_id"] == p["actor"] && c["human"] == false
            })
            .ok_or("The selected lease is no longer active")?;
        let (cmd, body) = if c["uuids"].get(0).is_some() {
            ("ClaimItems", json!({"uuids":c["uuids"],"is_human":true}))
        } else {
            (
                "ClaimRegion",
                json!({"regions":c["regions"],"is_human":true}),
            )
        };
        let result = call(socket, path, cmd, body).await?;
        if result["status"] != "ok"
            || !result["preempted"]
                .as_array()
                .is_some_and(|ids| ids.contains(&c["token"]))
        {
            return Err("The selected lease was not preempted".into());
        }
        Ok(result)
    }
}
#[cfg(all(test, unix))]
pub(super) async fn test_claims(sock: &str, path: &str) {
    let claims = v2::call(sock, path, "ListClaims", json!({})).await.unwrap();
    assert!(claims["claims"].is_array());
    let r = v2::as_client(
        sock,
        path,
        "ClaimRegion",
        json!({"bbox_nm":{"x1":0,"y1":0,"x2":50000,"y2":50000}}),
        "agent:fixture".into(),
    )
    .await
    .unwrap();
    assert_eq!(r["status"], "ok", "{r}");
    let params = json!({"token":r["token"].to_string(),"actor":"agent:fixture"});
    v2::takeover(sock, path, &params).await.unwrap();
    assert!(v2::takeover(sock, path, &params).await.is_err());
    let claims = v2::call(sock, path, "ListClaims", json!({})).await.unwrap();
    assert!(v2::leases(&claims).iter().any(|c| c["human"] == true));
}
#[test]
fn browser_edits_separate_selection_from_attributes() {
    assert_eq!(
        browser_op(&json!({"move":{"id":"a","at":[1,2]}})).unwrap(),
        json!({"move":{"id":"a"},"to":[1,2]})
    );
    assert_eq!(
        browser_op(&json!({"set":{"ref":"R1","rot":90}})).unwrap(),
        json!({"set":{"ref":"R1"},"rot":90})
    );
    assert!(browser_op(&json!({"delete":{}})).is_err());
    assert!(browser_op(&json!({"add":{"sheet":{"file":"other"}}})).is_err());
}
#[test]
fn v2_selects_the_listed_path_without_matching_by_basename() {
    let file = std::env::current_exe().unwrap();
    let dir = file.parent().unwrap();
    let name = file.file_name().unwrap();
    let alias = dir.join(".").join(name);
    let other = dir.join("not-a-project").join(name);
    let docs = [json!({"doc_id":other}), json!({"doc_id":alias}), json!({"doc_id":file})];
    let path = file.to_str().unwrap();
    assert_eq!(v2::document(&docs[..1], path), None);
    assert_eq!(v2::document(&docs[..2], path), Some(&docs[1]));
    assert_eq!(v2::document(&docs, path), Some(&docs[2]));
}

#[test]
fn undo_reads_bloods_own_words() {
    let done = json!({"status":"OK","seq":2,"changed":1,"conflict":null});
    assert_eq!(undone(done.clone(), true).unwrap(), done);
    assert_eq!(
        undone(json!({"status":"EMPTY"}), true).unwrap_err(),
        "Nothing to undo"
    );
    assert_eq!(
        undone(json!({"status":"EMPTY"}), false).unwrap_err(),
        "Nothing to redo"
    );
    let busy = json!({"status":"BUSY","conflict":{"conflicting_actor":"agent:a"}});
    assert!(undone(busy, true).unwrap_err().contains("agent:a"));
    assert!(undone(json!({}), true).is_err());
}

/// Unprivileged actor used by web/test/kicad-desktop-peer.mjs. The browser
/// and its hub, never this test process, must take the lease from us.
#[cfg(test)]
#[tokio::test]
async fn a_busy_desktop_is_not_one_that_edits_a_single_sheet() {
    use std::sync::{Arc, Mutex};
    let yes = json!({"ok": true, "message": {"capabilities": ["coedit", SHEETS_CAP]}});
    let answers = Arc::new(Mutex::new(vec![]));
    let (asked, from) = (Arc::new(Mutex::new(0)), answers.clone());
    let count = asked.clone();
    let mut gui = super::embed::mock_gui_route_for_test("/p/a.kicad_pro", move |_, _, reply| {
        *count.lock().unwrap() += 1;
        let _ = reply.send(from.lock().unwrap().remove(0));
    });
    gui.pid = u32::MAX - 7;
    let busy = json!({"ok": false, "error": "KiCad did not answer in 10 s", "why": "timeout"});
    let old = json!({"ok": false, "status": "AS_UNHANDLED", "error": "no handler"});
    *answers.lock().unwrap() = vec![busy, old, json!({"ok": true, "message": {"capabilities": ["coedit"]}}), yes.clone()];
    let why = desktop_sheets(&gui).await.unwrap_err();
    assert!(why.contains("busy") && why.contains("try again") && !why.contains(OTHER_SHEET), "{why}");
    assert_eq!(desktop_sheets(&gui).await, Ok(false));
    assert_eq!(desktop_sheets(&gui).await, Ok(false));
    // its yes is kept: with no answer left, asking again would panic
    assert_eq!((desktop_sheets(&gui).await, desktop_sheets(&gui).await), (Ok(true), Ok(true)));
    assert_eq!(*asked.lock().unwrap(), 4);
    // another editor on that socket is asked anew
    gui.pid -= 1;
    *answers.lock().unwrap() = vec![yes];
    assert_eq!(desktop_sheets(&gui).await, Ok(true));
    assert_eq!(*asked.lock().unwrap(), 5);
}

#[cfg(all(test, target_os = "linux"))]
#[tokio::test]
#[ignore = "requires the isolated GPUI and browser harness"]
async fn browser_takeover_agent() {
    let board =
        std::fs::canonicalize(std::env::var_os("BACKPLANE_BLOOD_FIXTURE").unwrap()).unwrap();
    let project = board.with_extension("kicad_pro");
    let path = board.to_str().unwrap();
    let actor = "agent:browser-fixture";
    let region = json!({"x1":0,"y1":0,"x2":50000,"y2":50000});
    let (sock, token) = tokio::time::timeout(std::time::Duration::from_secs(25), async {
        loop {
            if let Some(sock) = desktop_socket(project.to_str().unwrap()) {
                let request = json!({"ttl_ms":60000,"bbox_nm":region});
                if let Ok(r) =
                    v2::as_client(&sock, path, "ClaimRegion", request, actor.into()).await
                {
                    assert_eq!(r["status"], "ok", "{r}");
                    break (sock, r["token"].clone());
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("GPUI did not attach the board");
    println!("Agent lease ready {token}");
    tokio::time::timeout(std::time::Duration::from_secs(45), async {
        loop {
            let reply = v2::as_client(&sock, path, "ListClaims", json!({}), actor.into())
                .await
                .unwrap();
            let claims = reply["claims"].as_array().unwrap();
            if !claims.iter().any(|c| c["token"] == token) {
                assert!(
                    claims.iter().any(|c| c["human"] == true
                        && c["regions"].as_array().is_some_and(|rs| rs.iter().any(|r| [
                            "x1", "y1", "x2", "y2"
                        ]
                        .iter()
                        .all(|k| r[*k] == region[*k])))),
                    "Expected the person's replacement lease: {reply}"
                );
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
    })
    .await
    .expect("Browser did not take the agent's lease");
}

#[test]
fn managed_bin_dirs_orders_newest_first_and_skips_hidden() {
    let t = crate::plat::tmp::dir("blood-managed");
    for d in ["10.99.0-bp.17.4", "10.99.0-bp.18.0", ".install-tmp"] {
        std::fs::create_dir_all(t.join(d).join("bin")).unwrap();
    }
    let got = managed_bin_dirs(&[t.path().to_path_buf()]);
    assert_eq!(got, vec![t.join("10.99.0-bp.18.0/bin"), t.join("10.99.0-bp.17.4/bin")]);
}

#[test]
fn runtime_dirs_prefers_ecad_and_falls_back_to_legacy() {
    let base = if cfg!(windows) { PathBuf::from(r"C:\opt") } else { PathBuf::from("/opt") };
    let exe = base.join("backplane").join("bin");
    let ecad = base.join("ecad");
    let legacy = base.join("kicad-blood");
    let both = runtime_dirs_from(Some(ecad.as_os_str().to_os_string()), Some(legacy.as_os_str().to_os_string()), exe.clone());
    assert_eq!(both[0], ecad.join("build"));
    assert_eq!(both[3], ecad);
    let fallback = runtime_dirs_from(None, Some(legacy.as_os_str().to_os_string()), exe.clone());
    assert_eq!(fallback[0], legacy.join("build"));
    assert_eq!(fallback[3], legacy);
    let none = runtime_dirs_from(None, None, exe.clone());
    assert_eq!(none, vec![exe.join("kicad-blood"), exe]);
}

#[cfg(unix)]
#[test]
fn standalone_editor_prefers_override_then_sibling_then_standalone_dir() {
    use std::os::unix::fs::PermissionsExt;
    let t = crate::plat::tmp::dir("blood-standalone-ed");
    let make_exec = |p: &Path| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let cli = t.join("rt/bin/blood-kicad-cli");
    make_exec(&cli);
    let sibling = t.join("rt/bin/backplane-ecad");
    let local_bin = t.join("local-bin/backplane-ecad");
    let override_bin = t.join("custom/ecad");
    make_exec(&local_bin);
    make_exec(&override_bin);

    // Override wins when absolute and runnable
    assert_eq!(
        standalone_editor_in(
            Some(override_bin.clone()),
            cli.to_str().unwrap(),
            vec![],
            vec![local_bin.parent().unwrap().to_path_buf()],
            vec![],
        ),
        Some(override_bin)
    );
    // Standalone ~/.local/bin dir found when no override or sibling exists
    assert_eq!(
        standalone_editor_in(
            None,
            cli.to_str().unwrap(),
            vec![],
            vec![local_bin.parent().unwrap().to_path_buf()],
            vec![],
        ),
        Some(local_bin.clone())
    );
    // Sibling beside blood-kicad-cli wins over ~/.local/bin
    make_exec(&sibling);
    assert_eq!(
        standalone_editor_in(
            None,
            cli.to_str().unwrap(),
            vec![],
            vec![local_bin.parent().unwrap().to_path_buf()],
            vec![],
        ),
        Some(sibling)
    );
    // Non-executable file is ignored
    let nonexec = t.join("nonexec/backplane-ecad");
    std::fs::create_dir_all(nonexec.parent().unwrap()).unwrap();
    std::fs::write(&nonexec, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&nonexec, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        standalone_editor_in(
            Some(nonexec),
            "/nonexistent/blood-kicad-cli",
            vec![],
            vec![],
            vec![],
        ),
        None
    );
}
