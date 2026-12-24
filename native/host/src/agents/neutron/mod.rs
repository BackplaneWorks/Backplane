//! Neutron: an experimental KiCad workbench for agents (deploy/neutron), off until the person turns it on in Settings → Labs.
//!
//! Each thread that uses it has one worker, a Python process that keeps the project's files parsed between calls. The worker is
//! contained in the project's folder by its own checks. Scripts themselves are trusted, as in `blender_exec`, so the worker runs in the
//! thread's sandbox when it has one. Before its first write to a file the worker asks here: that is where the turn's snapshot, the
//! document's lock and unsaved edits in KiCad are settled, as for any other write.
use super::{proc::search_dirs, sandbox, Agents};
use crate::{
    files::kicad::{canonical, ipc},
    plat,
    proc::{tokio_cmd_boxed, Kind},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    future::Future,
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::{Arc, LazyLock, Weak},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout},
    sync::Mutex,
    time::Instant,
};

pub(crate) const SETTING: &str = "labs.neutron";
pub(crate) const EXEC: &str = "neutron_exec";
pub(crate) const PLAN: &str = "neutron_plan";
const TOOLS: &str = include_str!("../../../../../deploy/neutron/neutron/tools.json");
/// The worker's own limits (runtime.py), and the time it gets beyond them to roll back and answer.
const DEFAULT_TIMEOUT: f64 = 60.0;
const MAX_TIMEOUT: f64 = 600.0;
const GRACE: Duration = Duration::from_secs(10);
/// How long a worker nobody calls keeps its parsed files and session recipes.
const IDLE: Duration = Duration::from_secs(15 * 60);
const PYTHON_MIN: &str = "import sys; sys.exit(sys.version_info < (3, 11))";

pub(crate) async fn enabled(ag: &Agents) -> bool {
    ag.hub.setting(SETTING).await.as_deref() == Some("on")
}

pub(crate) fn owns(name: &str) -> bool {
    matches!(name, EXEC | PLAN)
}

pub(crate) fn tools() -> Vec<Value> {
    serde_json::from_str(TOOLS).expect("deploy/neutron/neutron/tools.json")
}

/// What a worker was started with. Another value means another worker.
#[derive(Clone, PartialEq)]
struct Setup {
    root: PathBuf,
    python: PathBuf,
    kicad: String,
    sandbox: String,
}

struct Worker {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    setup: Setup,
    calls: u64,
    last: Instant,
}

impl Drop for Worker {
    /// With what a script started. A write cut short is put back by the next worker.
    fn drop(&mut self) {
        if let Some(pid) = self.child.id() {
            plat::proc::kill_group(pid, 9);
        }
    }
}

/// Neutron's files, written where the worker runs them from: only those that differ.
fn install(app: &Path) -> Result<PathBuf> {
    fs::create_dir_all(app.join("neutron"))?;
    for (rel, text) in bp_bundled::neutron::FILES {
        let path = app.join(rel);
        if fs::read_to_string(&path).ok().as_deref() != Some(text) {
            let part = path.with_extension("part");
            fs::write(&part, text)?;
            fs::rename(&part, &path)?;
        }
    }
    Ok(app.join("cli.py"))
}

fn venv_python(base: &Path) -> PathBuf {
    base.join(if cfg!(windows) { "venv/Scripts/python.exe" } else { "venv/bin/python" })
}

/// The command that gives Neutron the packages some of its calls need.
fn setup_command(base: &Path, python: &Path) -> String {
    let (venv, new) = (base.join("venv"), venv_python(base));
    let packages = "numpy shapely pillow pymupdf";
    if python == new {
        return format!("\"{}\" -m pip install {packages}", new.display());
    }
    format!("\"{}\" -m venv \"{}\" && \"{}\" -m pip install {packages}", python.display(), venv.display(), new.display())
}

/// The Python to run: Neutron's own environment when the person made one, else the first on PATH that is new enough.
async fn python(base: &Path) -> Result<PathBuf> {
    static GOOD: LazyLock<std::sync::Mutex<Option<PathBuf>>> = LazyLock::new(Default::default);
    let own = venv_python(base);
    let known = GOOD.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(p) = known.filter(|p| p.is_file() && (*p == own || !own.is_file())) {
        return Ok(p);
    }
    let names: &[&str] = if cfg!(windows) { &["python.exe", "python3.exe"] } else { &["python3", "python"] };
    let found = search_dirs().iter().flat_map(|d| names.iter().map(move |n| d.join(n)));
    let found: Vec<PathBuf> = std::iter::once(own).chain(found).filter(|p| p.is_file()).collect();
    for p in found {
        let mut c = crate::proc::tokio_cmd(Kind::Local, &p);
        c.args(["-I", "-c", PYTHON_MIN]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        if matches!(tokio::time::timeout(Duration::from_secs(10), c.status()).await, Ok(Ok(s)) if s.success()) {
            *GOOD.lock().unwrap_or_else(|e| e.into_inner()) = Some(p.clone());
            return Ok(p);
        }
    }
    bail!("Neutron needs Python 3.11 or newer on this machine")
}

impl Worker {
    async fn start(ag: &Agents, thread: &str, base: &Path, setup: Setup) -> Result<Self> {
        let dir = base.to_owned();
        let cli = tokio::task::spawn_blocking(move || install(&dir.join("app"))).await??;
        let boxed = sandbox::for_helper(ag, thread, &setup.root.to_string_lossy(), &setup.python)
            .await
            .map_err(|e| anyhow!(e))?;
        let prefix = boxed.as_ref().map(|l| l.prefix.clone()).unwrap_or_default();
        let mut cmd = tokio_cmd_boxed(Kind::Shell, &setup.python, None, &prefix);
        // Scripts run as the local user. Do not pass provider credentials to them.
        for (name, _) in std::env::vars_os() {
            let key = name.to_string_lossy().to_ascii_uppercase();
            if ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"].iter().any(|s| key.contains(s)) {
                cmd.env_remove(name);
            }
        }
        // -I: neither PYTHON* variables, the person's site packages nor the project's folder decide what is imported.
        cmd.arg("-I").arg(cli).arg("--root").arg(&setup.root).current_dir(&setup.root);
        cmd.env("NEUTRON_SETUP", setup_command(base, &setup.python));
        if !setup.kicad.is_empty() {
            cmd.env("NEUTRON_KICAD_CLI", &setup.kicad);
        }
        match boxed {
            // a sandboxed worker cannot write under the hub's home: its cache stays in the person's
            Some(l) => { cmd.envs(l.env); }
            None => { cmd.env("NEUTRON_CACHE_DIR", base.join("cache")); }
        }
        let log = base.join("worker.log");
        if fs::metadata(&log).is_ok_and(|m| m.len() > 1 << 20) {
            let _ = fs::remove_file(&log);
        }
        let log = fs::OpenOptions::new().create(true).append(true).open(log)?;
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::from(log)).kill_on_drop(true);
        plat::proc::own_group_tokio(&mut cmd);
        let mut child = cmd.spawn().with_context(|| format!("{} did not start", setup.python.display()))?;
        let stdin = child.stdin.take().context("no stdin")?;
        let lines = BufReader::new(child.stdout.take().context("no stdout")?).lines();
        let mut w = Self { child, stdin, lines, setup, calls: 0, last: Instant::now() };
        let hello = json!({"protocolVersion":"2025-06-18","capabilities":{"experimental":{"neutron/write":{}}},"clientInfo":{"name":"backplane","version":ag.hub.cfg.version}});
        let id = w.ask("initialize", hello).await?;
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if w.read().await?["id"] == id {
                    return Ok::<(), anyhow::Error>(());
                }
            }
        })
        .await
        .context("Neutron did not start")??;
        Ok(w)
    }

    async fn send(&mut self, msg: &Value) -> Result<()> {
        self.stdin.write_all(format!("{msg}\n").as_bytes()).await.context("Neutron stopped. Call it again.")
    }
    async fn ask(&mut self, method: &str, params: Value) -> Result<u64> {
        self.calls += 1;
        self.send(&json!({"jsonrpc":"2.0","id":self.calls,"method":method,"params":params})).await?;
        Ok(self.calls)
    }
    async fn read(&mut self) -> Result<Value> {
        let line = self.lines.next_line().await?.context("Neutron stopped unexpectedly. Changes of this script are undone at the next call.")?;
        serde_json::from_str(&line).context("Neutron sent something unreadable")
    }

    /// One tool call. None: the agent hung up, and the script was stopped and rolled back.
    async fn call(&mut self, ag: &Arc<Agents>, thread: &str, name: &str, args: &Value, limit: Duration, hangup: impl Future<Output = ()>) -> Result<Option<Value>> {
        let id = self.ask("tools/call", json!({"name":name,"arguments":args})).await?;
        let mut deadline = Instant::now() + limit;
        let mut gone = false;
        tokio::pin!(hangup);
        loop {
            let msg = tokio::select! {
                _ = &mut hangup, if !gone => {
                    gone = true;
                    deadline = Instant::now() + GRACE;
                    self.send(&json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}})).await?;
                    continue;
                }
                r = tokio::time::timeout_at(deadline, self.read()) => r.context("The script did not stop in time, so Neutron was ended. Its changes are undone at the next call.")??,
            };
            if msg["method"] == "neutron/write" {
                let asked = Instant::now();
                let refused = if gone { Some("the turn ended".to_string()) } else {
                    may_write(ag, thread, &self.setup.root, msg["params"]["path"].as_str().unwrap_or("")).await.err().map(|e| format!("{e:#}"))
                };
                self.send(&json!({"jsonrpc":"2.0","id":msg["id"],"result":{"refused":refused}})).await?;
                deadline += asked.elapsed();
            } else if msg["id"] == id {
                if gone {
                    return Ok(None);
                }
                if let Some(e) = msg["error"]["message"].as_str() {
                    bail!("{e}")
                }
                return Ok(Some(msg["result"].clone()));
            }
        }
    }
}

/// A link of any kind: a symlink, and on Windows a junction or any other reparse point.
fn is_link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    m.is_symlink()
}

/// `path` as the worker names it, when it is a file of `root` reached through no link.
fn contained(root: &Path, path: &str) -> Result<PathBuf> {
    let p = Path::new(path);
    let rel = p.strip_prefix(root).ok().context("Path escapes project")?;
    ensure!(rel.components().count() > 0 && rel.components().all(|c| matches!(c, Component::Normal(_))), "Path escapes project");
    let mut at = root.to_owned();
    for c in rel.components() {
        at.push(c);
        match fs::symlink_metadata(&at) {
            Ok(m) => ensure!(!is_link(&m), "Path goes through a link"),
            Err(_) => break,
        }
    }
    Ok(p.to_owned())
}

/// What any other write of the hub's does first (agents/mcp.rs `files_write`): the review's refusal and the turn's snapshot, then a
/// board's or schematic's lock, taken when it is free and refused over unsaved edits in KiCad.
async fn may_write(ag: &Arc<Agents>, thread: &str, root: &Path, path: &str) -> Result<()> {
    let p = contained(root, path)?;
    let path = p.to_string_lossy().replace('\\', "/");
    ag.write_guard(thread, &path).await.map_err(|e| anyhow!(e))?;
    if canonical::is_document(&path) {
        ag.kicad_gate_take(thread, &path, EXEC).await.map_err(|e| anyhow!(e))?;
    }
    Ok(())
}

type Slot = Arc<Mutex<Option<Worker>>>;
static WORKERS: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(Default::default);

async fn slot(ag: &Arc<Agents>, thread: &str) -> Slot {
    // a test runs several hubs in one process, with the same thread ids
    let key = format!("{}\0{thread}", ag.hub.cfg.home.display());
    let mut all = WORKERS.lock().await;
    if let Some(s) = all.get(&key) {
        return s.clone();
    }
    let s: Slot = Default::default();
    all.insert(key.clone(), s.clone());
    tokio::spawn(evict(key, Arc::downgrade(ag)));
    s
}

/// Ends a worker that is idle too long, or whose setting was turned off.
async fn evict(key: String, ag: Weak<Agents>) {
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let on = match ag.upgrade() { Some(ag) => enabled(&ag).await, None => false };
        let mut all = WORKERS.lock().await;
        let Some(s) = all.get(&key) else { return };
        let done = Arc::strong_count(s) == 1 && s.try_lock().is_ok_and(|w| w.as_ref().is_none_or(|w| !on || w.last.elapsed() > IDLE));
        if done {
            all.remove(&key);
            return;
        }
    }
}

/// The time the hub waits for a call: what the script asked for, within the worker's own limits.
fn limit(name: &str, args: &Value) -> Duration {
    let s = if name == EXEC { args["timeout_s"].as_f64().filter(|s| *s > 0.0).unwrap_or(DEFAULT_TIMEOUT).min(MAX_TIMEOUT) } else { 20.0 };
    Duration::from_secs_f64(s) + GRACE
}

async fn run(ag: &Arc<Agents>, thread: &str, name: &str, args: &Value, hangup: impl Future<Output = ()>) -> Result<Option<Value>> {
    ensure!(!crate::copy::on(), "Neutron is disabled on copied logs");
    let cwd = ag.world().await.cwd(thread);
    ensure!(!cwd.is_empty(), "Choose a project first");
    // a hardware project's design is main's, whichever worktree the thread's code is in
    let root = tokio::task::spawn_blocking(move || plat::fs::canonicalize(Path::new(&canonical::design_root(&cwd)))).await?.context("Choose a project first")?;
    ensure!(root.is_dir() && root.parent().is_some(), "Choose a project first");
    let base = ag.hub.cfg.home.join("neutron");
    fs::create_dir_all(&base)?;
    let setup = Setup { python: python(&base).await?, kicad: ipc::runtime(&ag.hub).await.cli, sandbox: sandbox::key_for(ag, thread).await, root };
    let slot = slot(ag, thread).await;
    let mut state = slot.lock().await;
    // Moving it out means a failure on any path drops and ends the worker.
    let mut kept = state.take().filter(|w| w.setup == setup);
    if kept.as_mut().is_some_and(|w| !matches!(w.child.try_wait(), Ok(None))) {
        kept = None;
    }
    let mut worker = match kept {
        Some(w) => w,
        None => Worker::start(ag, thread, &base, setup).await?,
    };
    let out = worker.call(ag, thread, name, args, limit(name, args), hangup).await?;
    worker.last = Instant::now();
    *state = Some(worker);
    Ok(out)
}

/// None: the agent hung up while the script ran.
pub(crate) async fn call(ag: &Arc<Agents>, thread: &str, name: &str, args: &Value, hangup: impl Future<Output = ()>) -> Option<(bool, Value)> {
    let args = if args.is_null() { json!({}) } else { args.clone() };
    match run(ag, thread, name, &args, hangup).await {
        Ok(None) => None,
        Ok(Some(r)) => Some((r["isError"] != true, json!({"$content": r["content"]}))),
        Err(e) => Some((false, json!({"error": format!("{e:#}")}))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_package_is_embedded_and_nothing_else() {
        let names: Vec<&str> = bp_bundled::neutron::FILES.iter().map(|f| f.0).collect();
        for n in ["cli.py", "LICENSE", "neutron/__init__.py", "neutron/server.py", "neutron/tools.json", "neutron/builtin_recipes.py"] {
            assert!(names.contains(&n), "{n}");
        }
        assert!(names.iter().all(|n| !n.contains("test") && !n.contains("cache")), "{names:?}");
        let temp = plat::tmp::dir("neutron-app");
        let cli = install(temp.path()).unwrap();
        assert!(cli.is_file() && temp.path().join("neutron/sdk.py").is_file());
        fs::write(&cli, "changed").unwrap();
        install(temp.path()).unwrap();
        assert!(fs::read_to_string(&cli).unwrap().contains("neutron.server"));
    }

    #[test]
    fn two_small_tools() {
        let t = tools();
        assert_eq!(t.iter().map(|t| t["name"].as_str().unwrap()).collect::<Vec<_>>(), [EXEC, PLAN]);
        assert!(serde_json::to_string(&t).unwrap().len() < 3000, "what every turn pays for");
        assert_eq!((&t[0]["annotations"]["readOnlyHint"], &t[1]["annotations"]["readOnlyHint"]), (&json!(false), &json!(true)));
        assert!(t[0]["description"].as_str().unwrap().contains("unsandboxed"));
    }

    #[test]
    fn a_write_outside_the_project_is_refused() {
        let temp = plat::tmp::dir("neutron-root");
        let root = plat::fs::canonicalize(temp.path()).unwrap().join("project");
        fs::create_dir_all(root.join("sub")).unwrap();
        let at = |p: &str| contained(&root, &root.join(p).to_string_lossy());
        assert!(at("a.kicad_pcb").is_ok() && at("sub/new/b.kicad_sch").is_ok());
        for bad in ["../a.kicad_pcb", "sub/../../a", ""] {
            assert!(at(bad).is_err(), "{bad}");
        }
        assert!(contained(&root, "/etc/passwd").is_err() && contained(&root, "a.kicad_pcb").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(temp.path(), root.join("out")).unwrap();
            assert!(at("out/a.kicad_pcb").is_err() && at("out").is_err());
        }
    }

    #[test]
    fn a_call_is_waited_for_a_little_longer_than_its_script_may_run() {
        assert_eq!(limit(EXEC, &json!({})), Duration::from_secs(70));
        assert_eq!(limit(EXEC, &json!({"timeout_s":5})), Duration::from_secs(15));
        for (bad, s) in [(json!({"timeout_s":-1}), 70), (json!({"timeout_s":1e9}), 610), (json!({"timeout_s":"x"}), 70)] {
            assert_eq!(limit(EXEC, &bad), Duration::from_secs(s));
        }
    }

    #[test]
    fn the_setup_command_makes_an_environment_once() {
        let base = Path::new("/hub/neutron");
        assert!(setup_command(base, Path::new("/usr/bin/python3")).contains("-m venv \"/hub/neutron/venv\" && "));
        assert!(!setup_command(base, &venv_python(base)).contains("venv \""));
    }
}
