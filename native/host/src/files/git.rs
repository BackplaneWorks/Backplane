//! server/git in Rust: the hub's own git (status, per-thread checkpoints and their diffs, revert, the design-history steps
//! and refs, `git show` of a version). The shell scripts are hub's text, extracted from git into scripts/*.sh
//! (test/files/extract_scripts.py --check keeps them equal), so the history.git trust registry, the filter blanking
//! (`bp_safe`) and the capped diff behave exactly as there. Every command runs with Proc.git.env: no fsmonitor, no hooks,
//! no pager. What a program that worked says on stderr is no part of its answer (`Ran`). Answers are text: the result, or "error: <git's output>".
use std::path::Path;
use super::{idxmemo, reach::{self, Silent}};

pub const SAFE: &str = include_str!("scripts/safe.sh");
// (scripts/index_seed.sh stays in the tree for test/files/extract_scripts.py's equality check and files/snapshot.rs's own use;
// the hub's snapshot seeds its index natively, `index_seed` below)
const STEP: &str = include_str!("scripts/step.sh");
// (scripts/refs.sh stays in the tree for test/files/extract_scripts.py's equality check;
// `refs()` and `repo_dirs()` below run git directly in parallel without spawning sh/awk)
const INIT: &str = include_str!("scripts/init.sh");

pub const GIT_ENV: [(&str, &str); 12] = [("GIT_CONFIG_COUNT", "5"), ("GIT_CONFIG_KEY_0", "core.fsmonitor"), ("GIT_CONFIG_VALUE_0", "false"), ("GIT_CONFIG_KEY_1", "core.hooksPath"), ("GIT_CONFIG_VALUE_1", "/dev/null"),
    ("GIT_CONFIG_KEY_2", "core.pager"), ("GIT_CONFIG_VALUE_2", "cat"), ("GIT_CONFIG_KEY_3", "diff.ignoreSubmodules"), ("GIT_CONFIG_VALUE_3", "dirty"),
    ("GIT_CONFIG_KEY_4", "log.showSignature"), ("GIT_CONFIG_VALUE_4", "false"), ("GIT_PAGER", "cat")];

/// How a program ended and what it said. `out`: its stdout when it worked, stdout then stderr when it did not, since the reason is on either. A git
/// that works may still warn, at every command (a setting it no longer likes), and that is no id, path or name. `err`: its stderr, either way.
#[derive(Debug, Default)]
pub struct Ran { pub code: i32, pub out: String, pub err: String }
impl Ran {
    pub fn of(code: i32, out: impl Into<String>) -> Ran { Ran { code, out: out.into(), err: String::new() } }
    fn told(code: i32, mut out: String, err: &[u8]) -> Ran { let err = String::from_utf8_lossy(err).into_owned(); if code != 0 { out.push_str(&err) } Ran { code, out, err } }
    /// What it answered, for a caller that does not look at the code: nothing when it failed, never the reason. As it came: a list of names.
    pub fn raw(&self) -> &str { if self.code == 0 { &self.out } else { "" } }
    /// `raw` without the space around it: an id, a path, a branch.
    pub fn answer(&self) -> &str { self.raw().trim() }
    /// stdout then stderr, also when it worked: for a program whose warnings are shown to the person.
    pub fn all(&self) -> String { if self.code == 0 { format!("{}{}", self.out, self.err) } else { self.out.clone() } }
}

/// Every program `spawn_in` started, (folder, program, arguments, the folder's real path): what a test counts, by its own folder, however that is
/// written or reached: git names a test's `C:\a` as `C:/a` and macOS's `/var/x` as `/private/var/x`, and the hub then starts it there.
#[cfg(test)] pub static STARTED: std::sync::Mutex<Vec<(String, String, Vec<String>, Option<std::path::PathBuf>)>> = std::sync::Mutex::new(Vec::new());
#[cfg(test)] pub fn started(cwd: &str) -> Vec<Vec<String>> {
    let real = std::fs::canonicalize(cwd).ok();
    STARTED.lock().unwrap().iter().filter(|(d, c, _, r)| c == "git" && (super::threadpath::path_eq(d, cwd) || real.is_some() && *r == real)).map(|x| x.2.clone()).collect()
}
/// git for `args`: the real program instead of macOS's or Git for Windows' wrapper around it (bp_plat::realgit) for the commands below, which are
/// nearly all the hub starts. They run no hook and no fsmonitor here (GIT_ENV), none signs (each commit-tree says --no-gpg-sign), and what one may still start (a person's own filter, a partial
/// clone's fetch) sees the wrapper's environment. Any other command, and one given variables that are not git's own, starts `git` as before;
/// so does everything on Linux.
fn git_cmd(args: &[&str], env: &[(&str, &str)]) -> tokio::process::Command {
    // On macOS Finder launches (minimal PATH without Homebrew), prefer Homebrew git ahead of Apple's /usr/bin stub / realgit wrapper,
    // unless the caller explicitly supplied PATH in `env`.
    #[cfg(target_os = "macos")]
    if !env.iter().any(|(k, _)| *k == "PATH") {
        if let Some(p) = crate::settings::tools_install::mac_git_exe() {
            return crate::proc::tokio_cmd(crate::proc::Kind::Local, p);
        }
    }
    #[cfg(any(target_os = "macos", windows))]
    if past_the_wrapper(args, env) { if let Some(g) = bp_plat::realgit::find() {
        let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &g.program); c.envs(g.env.iter().map(|(k, v)| (k, v))); return c
    } }
    let _ = (args, env);
    crate::proc::tokio_cmd(crate::proc::Kind::Local, "git")
}
/// Where a git works: started in the root and sent to `cwd` with -C, as `cd` before it. A program started *in* a folder holds the thread that starts it until
/// the folder answers, and with it a lock of this whole process (std's, on the environment; Windows' own on starting programs): on a drive that is
/// gone every other thread then waits too. A folder that is not absolute, or Windows' `\\?\` form, which git does not take, stays the start's own.
pub(super) fn git_in(c: &mut tokio::process::Command, cwd: &str) {
    if super::threadpath::absolute(cwd) && !cwd.starts_with(r"\\?\") { c.arg("-C").arg(cwd).current_dir("/"); } else { c.current_dir(cwd); }
}
#[cfg(any(target_os = "macos", windows, test))]
fn past_the_wrapper(args: &[&str], env: &[(&str, &str)]) -> bool {
    env.iter().all(|(k, _)| k.starts_with("GIT_")) && subcommand(args).is_some_and(|i| matches!(args[i], "rev-parse" | "for-each-ref" | "ls-files" | "ls-tree" | "cat-file" | "status"
        | "diff" | "diff-tree" | "log" | "rev-list" | "merge-base" | "show-ref" | "config" | "write-tree" | "add" | "commit-tree" | "update-ref"))
}

/// P.Proc.run: `cmd args` in `cwd`, stdin closed (or fed `stdin`), what it said as `Ran` has it, code 127 when it cannot start.
async fn spawn(cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)], kill: bool, write: bool) -> Ran { spawn_in(cmd, args, cwd, env, kill, write, None).await }
tokio::task_local! { /** the commands this task starts get the lowest priority */ pub(super) static LOW: (); }
pub(super) async fn spawn_in(cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)], kill: bool, write: bool, stdin: Option<&[u8]>) -> Ran {
    // default-deny on a copy (BACKPLANE_COPY=1): only a call that says it is a read (`read`, `proc_ro`, `run_ro`, `sh_ro`) runs; `proc`, `run`, `run_idx`, `sh` are writes or unknown
    if let Some(why) = write_refused(crate::copy::on(), write, cmd) { return Ran::of(126, why) }
    // Proc.run.folder: an empty working folder is refused, never the hub's own directory
    if cwd.is_empty() { return Ran::of(2, "No working folder: refusing to use the hub working directory") }
    // a copy of a log runs no network command (copy.rs: curl, gh, ssh, git push/fetch..., also through sh -c)
    if crate::copy::refused(cmd, args) { return Ran::of(126, crate::copy::refusal(cmd)) }
    #[cfg(test)] STARTED.lock().unwrap().push((cwd.to_string(), cmd.to_string(), args.iter().map(|a| a.to_string()).collect(), std::fs::canonicalize(cwd).ok()));
    let mut c = if cmd == "git" { git_cmd(args, env) } else { crate::proc::tokio_cmd(crate::proc::Kind::Local, cmd) };
    if cmd == "git" { git_in(&mut c, cwd) } else { c.current_dir(cwd); }
    #[cfg(target_os = "macos")]
    if cmd == "sh" && !env.iter().any(|(k, _)| *k == "PATH") {
        if let Some(p) = crate::settings::tools_install::mac_git_promoted_path() { c.env("PATH", p); }
    }
    c.args(args).envs(GIT_ENV.iter().copied()).envs(env.iter().copied()).kill_on_drop(kill);
    // a listed read on a copy must not refresh the real repository's index or take its lock while a live agent works there (git status would)
    if crate::copy::on() { c.env("GIT_OPTIONAL_LOCKS", "0"); }
    if LOW.try_with(|_| ()).is_ok() {
        #[cfg(unix)] unsafe { c.pre_exec(|| { libc::setpriority(libc::PRIO_PROCESS as _, 0, 19); Ok(()) }); }
        #[cfg(windows)] { const BELOW_NORMAL: u32 = 0x0000_4000; c.creation_flags(crate::plat::proc::NO_WINDOW | BELOW_NORMAL); }
    }
    // the exit through proc::output (proc::wait): tokio's own output() waits for SIGCHLD once the pipes close, and a macOS hub that misses it waits for ever (#1108, #1110).
    // When `kill` is set (bounded reads), isolate in a process group / Windows Job Object so dropping the future kills descendants too.
    let res = if kill { crate::proc::output_in_group(&mut c, stdin).await } else { crate::proc::output_in(&mut c, stdin).await };
    match res {
        Ok(o) => Ran::told(o.status.code().unwrap_or(1), String::from_utf8_lossy(&o.stdout).into_owned(), &o.stderr),
        Err(e) => Ran::of(127, e.to_string()),
    }
}
/// A command, left running if the future waiting for it is dropped: a write (commit, push, worktree, checkpoint, export, release) must finish once it has
/// started, or it can die mid-way and leave `index.lock` or a half-made worktree. For a read a caller wants to time out, use `read`.
pub async fn proc(cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> Ran { spawn(cmd, args, cwd, env, false, true).await }
/// `proc` with `stdin` fed to the command.
pub async fn proc_in(cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)], stdin: &[u8]) -> Ran { spawn_in(cmd, args, cwd, env, false, true, Some(stdin)).await }
/// A listed READ (it changes nothing outside the hub's home; it may fill a cache inside it): the only kind of `proc` a copy runs. Not killed on drop.
pub async fn proc_ro(cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> Ran { spawn(cmd, args, cwd, env, false, false).await }
/// Copy.write: why a copy refuses `cmd`, None when it may run. A copy writes nothing outside its home, so a command is allowed only when its caller listed it as a read.
pub fn write_refused(copy: bool, write: bool, cmd: &str) -> Option<String> {
    if copy && write { Some(format!("backplane: a hub on a copied log (BACKPLANE_COPY=1) writes nothing outside its home and does not run {cmd} here")) } else { None }
}
/// A READ, killed when the future waiting for it is dropped: a caller's `tokio::time::timeout` (commands/home.rs wraps `git log` and `gh pr list` in
/// 1.5 s, as the JS effect's execFile timeout does) must not leave the child running. Only for commands that change nothing.
pub async fn read(cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> Ran { spawn(cmd, args, cwd, env, true, false).await }
/// `read` under a time limit: past it the child is killed (its future dropped) and the answer is code 124. A read that could hang the caller
/// (a git on a large history, a child exit the hub missed: #1108, #1110) is bounded with this, never with a bare `proc_ro`.
pub async fn read_within(limit: std::time::Duration, cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> Ran {
    match tokio::time::timeout(limit, read(cmd, args, cwd, env)).await { Ok(r) => r, Err(_) => Ran::of(124, format!("{cmd} did not finish within {} s", limit.as_secs_f32())) }
}

/// Result of probing `git --version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitProbe {
    /// `git --version` succeeded (exit 0); `version` is parsed (e.g. `"2.56.1"`), or empty if unparseable.
    Ok { version: String },
    /// `git` binary was genuinely not found (`ErrorKind::NotFound` and not present on `PATH` or standard install dirs).
    NotInstalled,
    /// `git` exists on disk or previously succeeded in this hub session, or the probe failed transiently
    /// (timed out, non-zero exit, or non-`NotFound` spawn error). Never mislabeled as "not installed".
    TransientError { reason: String, known_installed: bool },
}

static KNOWN_GIT_VERSION: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The git version last observed succeeding in this hub process, if any.
pub fn known_git_version() -> Option<String> {
    KNOWN_GIT_VERSION.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn record_known_git_version(v: &str) {
    let mut g = KNOWN_GIT_VERSION.lock().unwrap_or_else(|e| e.into_inner());
    if !v.is_empty() || g.is_none() {
        *g = Some(v.to_string());
    }
}

/// Whether a `git` executable exists on `PATH` (or in Git for Windows' standard install folders).
pub fn git_binary_exists() -> bool {
    let exe = if cfg!(windows) { "git.exe" } else { "git" };
    if let Some(path) = std::env::var_os("PATH") {
        if std::env::split_paths(&path).any(|d| d.join(exe).is_file()) {
            return true;
        }
    }
    if cfg!(windows) {
        if crate::settings::tools_install::git_dirs(|k| std::env::var_os(k))
            .into_iter()
            .any(|d| d.join(exe).is_file())
        {
            return true;
        }
    }
    if cfg!(target_os = "macos") && crate::settings::tools_install::mac_git_exe().is_some() {
        return true;
    }
    false
}

fn fmt_probe_secs(limit: std::time::Duration) -> String {
    let secs = limit.as_secs_f64();
    if secs >= 1.0 && secs.fract() == 0.0 { format!("{} s", secs as u64) } else { format!("{secs:.2} s") }
}

/// Probe `cmd --version` within `limit`, retrying once on timeout and distinguishing true `NotFound`
/// from transient failures (timeout, non-zero exit, non-`NotFound` spawn error).
/// Every failure is logged to stderr (`hub.log`) with its exact reason.
pub async fn probe_git_cmd(
    cmd: &str,
    limit: std::time::Duration,
    binary_exists: bool,
    previously_succeeded: bool,
) -> GitProbe {
    let mut attempt = 0u8;
    loop {
        attempt += 1;
        let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, cmd);
        c.arg("--version")
            .envs(GIT_ENV.iter().copied())
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let deadline = tokio::time::Instant::now() + limit;
        let mut busy_tries = 0u8;
        let res = loop {
            match tokio::time::timeout_at(deadline, crate::proc::output(&mut c)).await {
                Err(_) => break Err(None),
                Ok(Err(e)) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) && busy_tries < 20 => {
                    busy_tries += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
                Ok(Err(e)) => break Err(Some(e)),
                Ok(Ok(o)) => break Ok(o),
            }
        };
        match res {
            Ok(o) if o.status.success() => {
                let stdout = String::from_utf8_lossy(&o.stdout);
                let version = crate::settings::onboard::git_version(&stdout);
                return GitProbe::Ok { version };
            }
            Ok(o) => {
                let code = o.status.code().unwrap_or(-1);
                let stderr = String::from_utf8_lossy(&o.stderr);
                let stdout = String::from_utf8_lossy(&o.stdout);
                let detail = stderr.lines().chain(stdout.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                let detail_short: String = detail.chars().take(120).collect();
                let reason = if detail_short.is_empty() {
                    format!("git exited with code {code}")
                } else {
                    format!("git exited with code {code}: {detail_short}")
                };
                eprintln!("git probe: {cmd} --version failed (attempt {attempt}): {reason}");
                return GitProbe::TransientError { reason, known_installed: binary_exists || previously_succeeded };
            }
            Err(None) => {
                let secs = fmt_probe_secs(limit);
                if attempt == 1 {
                    eprintln!("git probe: {cmd} --version timed out after {secs}; retrying once");
                    continue;
                }
                let reason = format!("git timed out after {secs} (retried once)");
                eprintln!("git probe: {cmd} --version failed (attempt {attempt}): {reason}");
                return GitProbe::TransientError { reason, known_installed: binary_exists || previously_succeeded };
            }
            Err(Some(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                if !binary_exists && !previously_succeeded {
                    eprintln!("git probe: {cmd} not found ({e})");
                    return GitProbe::NotInstalled;
                }
                let reason = format!("git failed to start: {e}");
                eprintln!("git probe: {cmd} --version failed despite git being present/previously seen: {reason}");
                return GitProbe::TransientError { reason, known_installed: true };
            }
            Err(Some(e)) => {
                let reason = format!("git failed to start: {e}");
                eprintln!("git probe: {cmd} --version failed (attempt {attempt}): {reason}");
                return GitProbe::TransientError { reason, known_installed: binary_exists || previously_succeeded };
            }
        }
    }
}

/// Probe whether `git` runs on this computer within `limit` (Windows: picks up a Git installed since this hub started).
/// Retries once on timeout, logs any failure to stderr (`hub.log`), and distinguishes a genuinely missing `git`
/// (`GitProbe::NotInstalled`) from a transient probe failure (`GitProbe::TransientError`).
pub async fn probe_git(limit: std::time::Duration) -> GitProbe {
    crate::settings::tools_install::git_pick_up();
    let exists = git_binary_exists();
    let prev = known_git_version().is_some();
    let cmd = crate::settings::tools_install::mac_git_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "git".to_string());
    let res = probe_git_cmd(&cmd, limit, exists, prev).await;
    if let GitProbe::Ok { ref version } = res {
        record_known_git_version(version);
    }
    res
}
/// Fast-path `probe_git`: returns the cached `GitProbe::Ok` immediately (0 spawns) once git has
/// succeeded in this hub session and still exists on `PATH`; otherwise runs `probe_git(limit)`.
pub async fn probe_git_cached(limit: std::time::Duration) -> GitProbe {
    if let Some(version) = known_git_version() {
        if git_binary_exists() {
            return GitProbe::Ok { version };
        }
    }
    probe_git(limit).await
}
async fn sh(script: &str, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> Ran {
    let (script, args) = carry_braces(script, args); let mut a = vec!["-c", script.as_str(), "sh"]; a.extend(args.iter().map(String::as_str));
    proc("sh", &a, cwd, env).await
}
/// A listed read through `sh -c script`.
pub async fn sh_ro(script: &str, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> Ran {
    let (script, args) = carry_braces(script, args); let mut a = vec!["-c", script.as_str(), "sh"]; a.extend(args.iter().map(String::as_str));
    proc_ro("sh", &a, cwd, env).await
}
/// Windows: Git's sh (Cygwin's runtime) expands braces in the arguments a Windows program gives it, quoted or not, so `HEAD^{tree}` reached git as
/// `HEAD^tree` (measured on windows-latest, Nov 19): restore, the snapshot's "nothing changed" test, `@{upstream}` and every `^{commit}` check failed.
/// So a `{` or `}` goes in an argument as a word without one, and the script puts them back before it uses `"$@"`. Nowhere else: one argument
/// that holds neither is untouched, and off Windows nothing changes. The words: `%` is `%0`, `{` is `%1`, `}` is `%2`, every argument of the call (so the three are told apart).
/// What a script starts with so its `"$@"` are the arguments as given (see [`carry_braces`]).
const UNBRACE: &str = "bp_l='{'; bp_r='}'; bp_n=$#; while [ $bp_n -gt 0 ]; do bp_a=$1; shift; bp_a=${bp_a//%1/$bp_l}; bp_a=${bp_a//%2/$bp_r}; bp_a=${bp_a//%0/%}; set -- \"$@\" \"$bp_a\"; bp_n=$((bp_n - 1)); done; unset bp_l bp_r bp_n bp_a\n";
pub fn carry_braces(script: &str, args: &[&str]) -> (String, Vec<String>) { carry_braces_on(cfg!(windows), script, args) }
pub fn carry_braces_on(windows: bool, script: &str, args: &[&str]) -> (String, Vec<String>) {
    if !windows || !args.iter().any(|a| a.contains(['{', '}'])) { return (script.to_string(), args.iter().map(|a| a.to_string()).collect()) }
    (format!("{UNBRACE}{script}"), args.iter().map(|a| a.replace('%', "%0").replace('{', "%1").replace('}', "%2")).collect())
}
/// Git.run: a write, or unknown (refused on a copy); `run_ro` is the read.
pub async fn run(cwd: &str, args: &[&str]) -> Ran { git_safe(cwd, args, &[], true).await }
/// Git.run for git that only reads (rev-parse, status, for-each-ref, cat-file, ls-files, a diff between two refs).
pub async fn run_ro(cwd: &str, args: &[&str]) -> Ran { git_safe(cwd, args, &[], false).await }
/// `run_ro` with extra environment variables (e.g. `GIT_OPTIONAL_LOCKS=0`), still blanking repository filters.
pub async fn run_ro_env(cwd: &str, args: &[&str], env: &[(&str, &str)]) -> Ran { git_safe(cwd, args, env, false).await }
/// Git.run.idx: git with a private index file
pub async fn run_idx(cwd: &str, idx: &str, args: &[&str]) -> Ran { git_safe_in(cwd, args, &[("GIT_INDEX_FILE", idx)], true, None).await }
/// `run_idx` with the child's input fed whole (update-index --index-info's listing).
pub async fn run_idx_in(cwd: &str, idx: &str, args: &[&str], stdin: &[u8]) -> Ran { git_safe_in(cwd, args, &[("GIT_INDEX_FILE", idx)], true, Some(stdin)).await }
/// `run` with more environment (an author, a private index): a write.
pub async fn run_env(cwd: &str, args: &[&str], env: &[(&str, &str)]) -> Ran { git_safe(cwd, args, env, true).await }
/// `run_env` with stdin bytes fed whole (e.g. `git add --pathspec-from-file=- --pathspec-file-nul`).
pub async fn run_env_in(cwd: &str, args: &[&str], env: &[(&str, &str)], stdin: &[u8]) -> Ran { git_safe_in(cwd, args, env, true, Some(stdin)).await }

/// `bp_safe` (scripts/safe.sh) in Rust: the repository's own filters (`filter.*.clean|smudge|process` set in its local or worktree config, an
/// includeIf'd file there too) blanked for this one git, as GIT_CONFIG_KEY_n/VALUE_n after the hub's own (GIT_ENV), so no command of the
/// repository's runs and what git stores or writes out is the files as they are. git is then started directly: through sh each call was
/// bp-sh, sh, git config, awk and git (Windows: 6 to 10 s a turn's snapshot under load, Nov 19), now git config and git.
pub async fn safe_env(cwd: &str) -> Vec<(String, String)> {
    let r = proc_ro("git", &["config", "--show-scope", "--name-only", "--get-regexp", "^filter[.].*[.](clean|smudge|process)$"], cwd, &[]).await;
    safe_env_of(if r.code == 0 { &r.out } else { "" })
}
/// `safe_env` from what `git config --show-scope --name-only --get-regexp` printed (`<scope>\t<key>` a line; anything else ignored, as
/// safe.sh's awk does): the keys of the local and worktree scopes, each blanked, numbered after GIT_ENV's.
pub fn safe_env_of(listing: &str) -> Vec<(String, String)> {
    let base: usize = GIT_ENV.iter().find(|(k, _)| *k == "GIT_CONFIG_COUNT").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    let keys: Vec<&str> = listing.lines().filter_map(|l| { let (scope, key) = l.split_once('\t')?; matches!(scope, "local" | "worktree").then_some(key) }).collect();
    let mut v: Vec<(String, String)> = vec![];
    for (i, k) in keys.iter().enumerate() { v.push((format!("GIT_CONFIG_KEY_{}", base + i), k.to_string())); v.push((format!("GIT_CONFIG_VALUE_{}", base + i), String::new())); }
    v.push(("GIT_CONFIG_COUNT".into(), (base + keys.len()).to_string()));
    v
}
tokio::task_local! { static SAFE_HELD: (String, Vec<(String, String)>); }
/// `f` with `cwd`'s safe environment read once for every git it runs in `cwd` (one snapshot, restore or first commit, under the repository's
/// lock: Backplane changes no filter setting meanwhile), instead of a `git config` before each. Elsewhere each git reads it, as before.
pub async fn with_safe<F: std::future::Future>(cwd: &str, f: F) -> F::Output { let e = safe_env(cwd).await; SAFE_HELD.scope((cwd.to_string(), e), f).await }
/// `with_safe` using a pre-computed safe environment (e.g. from a combined `git config` query).
pub async fn with_safe_env<F: std::future::Future>(cwd: &str, env: Vec<(String, String)>, f: F) -> F::Output { SAFE_HELD.scope((cwd.to_string(), env), f).await }

/// Files a new worktree writes at once (git's `checkout.workers`; git's own default is one). Past four little more is gained, for more CPU.
const CHECKOUT_WORKERS: u32 = 4;
/// How many such workers the whole hub may have running, by cores and system. Under four cores none: git's documentation says one worker is
/// often faster there. macOS one checkout's worth: its file system gets slower, not faster, when many processes make files (eight new worktrees at
/// once with a worker per core: 14.8 s, with git's default 1.7 s). Elsewhere one a core.
fn checkout_budget(cores: usize, macos: bool) -> usize { let w = CHECKOUT_WORKERS as usize; if cores < w { 0 } else if macos { w } else { cores } }
/// The workers one `git worktree add` may use, given back when dropped. None (git's default, one) when the person set `checkout.workers`
/// themselves, the disk under `dir` spins (many writers make it seek) or the hub's other checkouts have them all.
pub(crate) struct Workers { _held: tokio::sync::SemaphorePermit<'static>, pub arg: String }
pub(crate) fn checkout_workers(dir: &str, set_by_person: bool) -> Option<Workers> {
    static FREE: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    let free = FREE.get_or_init(|| tokio::sync::Semaphore::new(checkout_budget(std::thread::available_parallelism().map_or(1, |n| n.get()), cfg!(target_os = "macos"))));
    if set_by_person || spins(dir) { None } else { workers_from(free) }
}
fn workers_from(free: &'static tokio::sync::Semaphore) -> Option<Workers> {
    Some(Workers { _held: free.try_acquire_many(CHECKOUT_WORKERS).ok()?, arg: format!("checkout.workers={CHECKOUT_WORKERS}") })
}
/// Linux says so of a disk or a partition of it; a network drive, and every other system, reads as not spinning.
#[cfg(target_os = "linux")]
fn spins(dir: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::metadata(dir) else { return false };
    let dev = format!("/sys/dev/block/{}:{}", libc::major(m.dev()), libc::minor(m.dev()));
    ["queue", "../queue"].iter().find_map(|q| std::fs::read_to_string(format!("{dev}/{q}/rotational")).ok()).is_some_and(|r| r.trim() == "1")
}
#[cfg(not(target_os = "linux"))]
fn spins(_: &str) -> bool { false }
/// `git worktree add <args>` in `top` with several checkout workers for this one command (`-c`, nothing is written to a config). Whether the person
/// set `checkout.workers` is read by the same `git config` that reads the filters to blank, so it costs no git start of its own.
pub async fn worktree_add(top: &str, args: &[&str]) -> Ran {
    let r = proc_ro("git", &["config", "--show-scope", "--name-only", "--get-regexp", "^(filter[.].*[.](clean|smudge|process)|checkout[.]workers)$"], top, &[]).await;
    let (workers, filters): (Vec<&str>, Vec<&str>) = (if r.code == 0 { r.out.as_str() } else { "" }).lines().partition(|l| l.ends_with("\tcheckout.workers"));
    let w = checkout_workers(top, !workers.is_empty());
    let mut a = vec![]; if let Some(w) = &w { a.extend(["-c", w.arg.as_str()]) }
    a.extend(["worktree", "add"]); let flags = &a;
    with_safe_env(top, safe_env_of(&filters.join("\n")), add_again(top, args, |args| async move { let a: Vec<&str> = flags.iter().copied().chain(args.iter().map(String::as_str)).collect(); run(top, &a).await })).await
}
/// Who is making or pruning worktrees in a repository (by its common folder, so its linked worktrees count as one with it): adds share it, a
/// prune has it alone. A prune that meets a half-made entry removes it, and git may then say the new worktree is there when it is none.
async fn worktrees_of(top: &str) -> std::sync::Arc<tokio::sync::RwLock<()>> {
    static M: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::RwLock<()>>>>> = std::sync::OnceLock::new();
    let common = dirs_of(top).await.ok().flatten().map_or_else(|| top.to_string(), |d| d.common);
    let key = crate::files::kicad::canonical::same_file(&common);
    M.get_or_init(Default::default).lock().unwrap().entry(key).or_default().clone()
}
/// `git worktree prune` in `top` while the hub makes no worktree there. Asked for again and again, never queued: a waiting writer would hold up
/// every thread that starts. After 10 s it goes ahead.
pub async fn worktree_prune(top: &str) -> Ran {
    let l = worktrees_of(top).await; let t = std::time::Instant::now();
    let alone = loop { match l.try_write() { Ok(g) => break Some(g), Err(_) if t.elapsed().as_secs() >= 10 => break None, Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await } };
    let r = run(top, &["worktree", "prune"]).await; drop(alone); r
}
/// git lists the worktrees before it adds one, and ends when it meets one that another git is making at that moment ("failed to read
/// .git/worktrees/x/commondir"; the words are the person's language, the path is not). Nothing of its own is made by then but the branch.
fn met_half_made(r: &Ran) -> bool { r.code != 0 && r.out.contains("worktrees/") && r.out.contains("/commondir") }
/// `add` run with the arguments of a `git worktree add`, again for a moment while it meets a half-made worktree: the person or an agent may run
/// git here too, so no lock of the hub's is enough. A branch asked for with `-b` is there by then and this call made it: git refuses a name that
/// is taken before it lists the worktrees, with another error. So the next try checks that branch out instead of making it.
pub(crate) async fn add_again<F: std::future::Future<Output = Ran>>(top: &str, args: &[&str], add: impl Fn(Vec<String>) -> F) -> Ran {
    let l = worktrees_of(top).await; let _making = l.read().await;
    let mut args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut wait = 20;
    loop {
        let r = add(args.clone()).await;
        if !met_half_made(&r) || wait > 640 { return r }
        tokio::time::sleep(std::time::Duration::from_millis(wait)).await; wait *= 2;
        if let Some(i) = args.iter().position(|a| a == "-b").filter(|i| args.len() > i + 2) {
            if run_ro(top, &["rev-parse", "--verify", "-q", &format!("refs/heads/{}", args[i + 1])]).await.code == 0 {
                let mut there: Vec<String> = args[..i].iter().filter(|a| *a != "--no-track").cloned().collect(); there.extend([args[i + 2].clone(), args[i + 1].clone()]); args = there;
            }
        }
    }
}
/// Whether a `git` invocation can trigger repository clean/smudge/process filters.
/// Pure plumbing/query subcommands (`rev-parse`, `for-each-ref`, `ls-files`, `log`, `write-tree`,
/// `commit-tree`, `update-ref`, `symbolic-ref`, `merge-base`, `config`, etc.) never run worktree
/// filters, so skipping the pre-flight `git config` spawn saves an entire process launch per call
/// (critical on Windows, #2310).
pub fn needs_safe_env(args: &[&str]) -> bool {
    let Some(i) = subcommand(args) else { return true };
    match args[i] {
        "rev-parse" | "for-each-ref" | "symbolic-ref" | "update-ref" | "commit-tree"
        | "write-tree" | "ls-files" | "log" | "merge-base" | "config" | "rev-list"
        | "show-ref" | "--version" => false,
        "cat-file" => args[i + 1..].iter().any(|x| *x == "--filters" || *x == "--textconv"),
        _ => true,
    }
}
/// Where git's own options end and its subcommand is.
fn subcommand(args: &[&str]) -> Option<usize> {
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" => i += 2,
            a if a.starts_with("--git-dir=") || a.starts_with("--work-tree=") || a.starts_with("--namespace=") => i += 1,
            "--no-pager" | "-p" | "--paginate" | "--bare" | "--no-replace-objects" | "--literal-pathspecs" | "--glob-pathspecs" | "--noglob-pathspecs" | "--icase-pathspecs" | "--no-optional-locks" => i += 1,
            _ => return Some(i),
        }
    }
    None
}
/// `f` with `cwd`'s safe environment read once if not already held for `cwd`.
pub(crate) async fn with_safe_if_needed<F: std::future::Future>(cwd: &str, f: F) -> F::Output {
    let already = SAFE_HELD.try_with(|(c, _)| c == cwd).unwrap_or(false);
    if already { f.await } else { with_safe(cwd, f).await }
}
/// git run directly in `cwd` with the safe environment (`safe_env`, or the one `with_safe` read for `cwd`) and `env`; `write` as `proc`
/// (refused on a copy), else as `proc_ro`.
async fn git_safe(cwd: &str, args: &[&str], env: &[(&str, &str)], write: bool) -> Ran { git_safe_in(cwd, args, env, write, None).await }
async fn git_safe_in(cwd: &str, args: &[&str], env: &[(&str, &str)], write: bool, stdin: Option<&[u8]>) -> Ran {
    if !needs_safe_env(args) {
        return spawn_in("git", args, cwd, env, false, write, stdin).await;
    }
    let held = SAFE_HELD.try_with(|(c, e)| (c == cwd).then(|| e.clone())).ok().flatten();
    let safe = match held { Some(e) => e, None => safe_env(cwd).await };
    let mut e: Vec<(&str, &str)> = safe.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(); e.extend_from_slice(env);
    spawn_in("git", args, cwd, &e, false, write, stdin).await
}
/// Git.seq: a non-zero exit is "error: <output>", else the trimmed output (raw keeps it untouched, for diffs).
fn seq(r: Ran, raw: bool) -> Result<String, String> { if r.code == 0 { Ok(if raw { r.out } else { r.out.trim().to_string() }) } else { Err(format!("error: {}", r.out.trim())) } }
pub fn flat(r: Result<String, String>) -> String { match r { Ok(s) | Err(s) => s } }
/// Git.failed
pub fn failed(s: &str) -> bool { s.starts_with("error: ") || s.contains("\nerror: ") }

/// Git.b64url: base64url of the UTF-8 bytes, no padding.
pub fn b64url(s: &str) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let b = s.as_bytes(); let mut o = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        o.push(A[(n >> 18) as usize & 63] as char); o.push(A[(n >> 12) as usize & 63] as char);
        if c.len() > 1 { o.push(A[(n >> 6) as usize & 63] as char) } if c.len() > 2 { o.push(A[n as usize & 63] as char) }
    }
    o
}
pub fn checkpoint_ref(thread: &str, n: u64) -> String { format!("refs/backplane/checkpoints/{}/turn/{n}", b64url(thread)) }
fn checkpoint_prev(thread: &str, n: u64) -> String { if n == 0 { "refs/backplane/none".into() } else { checkpoint_ref(thread, n - 1) } }

/// Inside a git work tree: the folders `dirs_of` keeps (no git once known), else `git rev-parse --is-inside-work-tree`.
pub async fn is_repo(cwd: &str) -> Result<bool, Silent> {
    Ok(repo_probe(cwd).await?.0)
}
/// Keep Git's own instructions for a refused checkout. An ownership refusal
/// must not offer to initialize the folder or imply there is nothing to review.
pub(super) async fn repo_probe(cwd: &str) -> Result<(bool, Option<String>), Silent> {
    if super::threadpath::absolute(cwd) {
        if !reach::ask(cwd).await? { return Ok((false, None)) }
        if kept(cwd).await.is_some() { return Ok((true, None)) }
    }
    let r = run_ro(cwd, &["rev-parse", "--is-inside-work-tree"]).await;
    let refused = (r.code != 0 && r.err.contains("safe.directory")).then(|| r.err.trim().to_owned());
    Ok((r.code == 0 && r.out.trim() == "true", refused))
}
/// Git.status: `git status --porcelain=v1 --branch -uall` text, or "error: ...".
pub async fn status(cwd: &str) -> String { flat(seq(run_ro(cwd, &["-c", "core.quotepath=false", "status", "--porcelain=v1", "--branch", "-uall"]).await, true)) }

/// Run `git args` in `cwd` and return raw stdout bytes (no stderr merged, no UTF-8 lossy conversion) on exit 0.
pub(crate) async fn run_stdout_bytes(cwd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    if let Some(why) = write_refused(crate::copy::on(), true, "git") { return Err(why) }
    stdout_bytes(cwd, args).await
}
/// `run_stdout_bytes` for a read (a copy runs it too).
pub(crate) async fn run_stdout_bytes_ro(cwd: &str, args: &[&str]) -> Result<Vec<u8>, String> { stdout_bytes(cwd, args).await }
async fn stdout_bytes(cwd: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    if cwd.is_empty() { return Err("No working folder: refusing to use the hub working directory".into()) }
    if crate::copy::refused("git", args) { return Err(crate::copy::refusal("git")) }
    #[cfg(test)] STARTED.lock().unwrap().push((cwd.to_string(), "git, bytes".into(), args.iter().map(|a| a.to_string()).collect(), None)); // (not in `started`: files/stepcap.rs counts these too)
    let mut c = git_cmd(args, &[]);
    git_in(&mut c, cwd); c.args(args).envs(GIT_ENV.iter().copied());
    if crate::copy::on() { c.env("GIT_OPTIONAL_LOCKS", "0"); }
    match crate::proc::output(&mut c).await {
        Ok(o) if o.status.success() => Ok(o.stdout),
        Ok(o) => Err(format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}
/// Parse `git ls-files -t --full-name --stage -z -- :/` raw bytes into:
/// - the NUL-delimited `--index-info` payload (`<mode> <oid> <stage>\t<path>\0`), and
/// - the paths carrying the skip-worktree tag (`S `).
pub fn parse_ls_files_tagged_stage(raw: &[u8]) -> (Vec<u8>, Vec<String>) {
    let mut info = Vec::with_capacity(raw.len());
    let mut skip = Vec::new();
    for entry in raw.split(|&b| b == 0) {
        if entry.len() < 3 || entry[1] != b' ' { continue }
        let tag = entry[0];
        let rest = &entry[2..];
        info.extend_from_slice(rest);
        info.push(0);
        if tag == b'S' {
            if let Some(tab) = rest.iter().position(|&b| b == b'\t') {
                let p = String::from_utf8_lossy(&rest[tab + 1..]);
                if !p.is_empty() { skip.push(p.into_owned()); }
            }
        }
    }
    (info, skip)
}
/// Git.snapshot's index seed, native (was scripts/index_seed.sh through sh; that spawn is one of two left in a snapshot on Windows, where
/// a process costs): the thread's private index seeded from the repository's own, so its `add -A` and `write-tree` never touch the real
/// index. The real index's listing is captured as raw stdout bytes (no stderr merged, no UTF-8 mangling), the private index removed and
/// refilled from it; a repository with no index yet (nothing ever staged) leaves none.
pub async fn index_seed(cwd: &str, idx: &str) -> Result<(), String> {
    // writes a private index inside the real repository's git dir: never on a copy hub (F-014)
    if let Some(why) = write_refused(crate::copy::on(), true, "git") { return Err(why) }
    let src = seq(run(cwd, &["rev-parse", "--path-format=absolute", "--git-path", "index"]).await, false)?;
    if !Path::new(&src).is_file() { let _ = std::fs::remove_file(idx); return Ok(()) }
    let listing = run_stdout_bytes(cwd, &["ls-files", "--full-name", "--stage", "-z", "--", ":/"]).await?;
    seq(run_idx(cwd, idx, &["read-tree", "--empty"]).await, false)?;
    if !listing.is_empty() {
        seq(run_idx_in(cwd, idx, &["-c", "core.ignorestat=false", "update-index", "-z", "--index-info"], &listing).await, false)?;
    }
    Ok(())
}
/// Git.snapshot: the work tree (tracked, ignored tracked, untracked non-ignored) as a tree id, through the thread's private index.
pub async fn snapshot(cwd: &str, thread: &str) -> Result<String, String> {
    // `add -A` / `write-tree` write the private index and loose objects into the real repository: never on a copy hub (F-014)
    if let Some(why) = write_refused(crate::copy::on(), true, "git") { return Err(why) }
    with_safe_if_needed(cwd, async {
        let gd = own_git_dir(cwd).await?;
        super::syncsafe::keep_out_of_git(&gd);
        let own = own_index(&gd, thread).await;
        if !idxmemo::on() || own.beside.is_some() { return plain_tree(cwd, &gd, &own.idx).await }
        let turn = idxmemo::began(&gd);
        if let Some((tree, taken)) = remembered_tree(cwd, &gd, &own.idx, idxmemo::CLOCK).await {
            if taken > 0 && idxmemo::due(&gd) { tokio::spawn(look_later(cwd.to_string(), gd.clone(), own.idx.clone(), tree.clone(), turn)); }
            return Ok(tree)
        }
        idxmemo::forget(&gd);
        plain_tree(cwd, &gd, &own.idx).await
    }).await
}
/// How long after a snapshot its check starts: the checkpoint is written and a message sent at once has been taken by then.
const LOOK_AFTER: std::time::Duration = std::time::Duration::from_secs(5);
/// The tree a remembered snapshot gave, made the plain way too (`idxmemo::due`: the first few of a checkout, then one now and then). At the lowest
/// priority, one at a time, and given up once the next snapshot of the checkout has begun. A wrong one switches the memory off until the hub restarts.
async fn look_later(cwd: String, gd: String, idx: String, tree: String, turn: u64) {
    static ONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    tokio::time::sleep(LOOK_AFTER).await;
    let Ok(_one) = ONE.try_acquire() else { return }; let still = || idxmemo::on() && idxmemo::turn(&gd) == turn;
    let same = LOW.scope((), async { let mut same = None; let _ = with_safe_if_needed(&cwd, async { same = same_tree(&cwd, &gd, &idx, &tree, idxmemo::CLOCK, &still).await; Ok::<String, String>(String::new()) }).await; same }).await;
    looked(&gd, same);
}
fn looked(gd: &str, same: Option<bool>) {
    match same { None => {} Some(true) => idxmemo::checked(gd), Some(false) => { idxmemo::distrust(gd); eprintln!("checkpoint: the remembered index gave another tree than a plain git add; it is not used again until the hub restarts") } }
}
/// Whether `tree`, a remembered snapshot's, is what the plain way gives. Another tree is no proof, a file may have changed since: the plain way, the
/// remembered one and the plain one again are made now, and only two like plain ones around another remembered one are. None: not known.
async fn same_tree(cwd: &str, gd: &str, idx: &str, tree: &str, clock: idxmemo::Clock, still: &(dyn Fn() -> bool + Sync)) -> Option<bool> {
    let own = beside(idx); let i = &own.0;
    if !still() { return None } let plain = plain_tree(cwd, gd, i).await.ok()?; if plain == tree { return Some(true) }
    if !still() { return None } let (_, _, taken) = seed_known(cwd, gd, i, clock).await?; if taken == 0 { return None }
    seq(run_idx(cwd, i, &["add", "-A"]).await, false).ok()?; let known = tree_id(run_idx(cwd, i, &["write-tree"]).await).ok()?;
    if !still() { return None } let again = plain_tree(cwd, gd, i).await.ok()?;
    (plain == again).then_some(known == plain)
}
/// A lock on a thread's private index this old belongs to nobody: git holds it for one `add`.
const LOCK_LEFT: std::time::Duration = std::time::Duration::from_secs(600);
/// The private index one snapshot or revert of a thread writes: `idx` is the thread's own, or one beside it while its lock is held. One job
/// of this hub at a time has it (a turn's end, the Diff page and a revert use the same). The snapshot before a turn has its own (snapshot.rs).
pub(super) struct OwnIndex { pub idx: String, pub beside: Option<Beside>, _one: tokio::sync::OwnedMutexGuard<()> }
/// An index for one job, gone with it.
pub(super) struct Beside(String);
impl Drop for Beside { fn drop(&mut self) { for f in [self.0.clone(), format!("{}.lock", self.0)] { let _ = std::fs::remove_file(f); } } }
fn beside(idx: &str) -> Beside {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    Beside(format!("{idx}.{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))
}
/// `OwnIndex` of `thread`. A hub killed in the middle of an `add` leaves the index's lock, and every later `add` of the thread failed on it, for
/// good and without a word: a lock older than `LOCK_LEFT` goes, a younger one (the killed hub's git may still be at work) is stepped round.
async fn own_index(gd: &str, thread: &str) -> OwnIndex { free_index(format!("{gd}/backplane-{}.index", b64url(thread))).await }
/// The private indexes in use or waited for, by path.
static BUSY: std::sync::Mutex<Option<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> = std::sync::Mutex::new(None);
fn index_turn(idx: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    let mut g = BUSY.lock().unwrap_or_else(|e| e.into_inner()); let g = g.get_or_insert_with(Default::default); g.retain(|_, m| std::sync::Arc::strong_count(m) > 1); g.entry(idx.to_string()).or_default().clone()
}
/// Whether a snapshot of any checkout is being made.
pub(super) fn snapshot_running() -> bool { BUSY.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|g| g.values().any(|m| std::sync::Arc::strong_count(m) > 1)) }
/// `idx` held as a snapshot holds it (one that begins meanwhile waits), None while one has it.
pub(super) fn hold_index(idx: &str) -> Option<tokio::sync::OwnedMutexGuard<()>> { index_turn(idx).try_lock_owned().ok() }
pub(super) async fn free_index(idx: String) -> OwnIndex {
    let lock = format!("{idx}.lock");
    let one = index_turn(&idx).lock_owned().await;
    if std::fs::metadata(&lock).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > LOCK_LEFT)) { let _ = std::fs::remove_file(&lock); drop_beside(&idx); }
    if !Path::new(&lock).exists() { return OwnIndex { idx, beside: None, _one: one } }
    let b = beside(&idx); OwnIndex { idx: b.0.clone(), beside: Some(b), _one: one }
}
/// The indexes made beside a thread's own (`<idx>.<pid>-<n>`, their locks and seeds, and its own seed) that a killed hub left.
fn drop_beside(idx: &str) {
    let p = Path::new(idx); let (Some(dir), Some(name)) = (p.parent(), p.file_name().map(|n| format!("{}.", n.to_string_lossy()))) else { return };
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let n = e.file_name(); let Some(rest) = n.to_str().and_then(|n| n.strip_prefix(&name)) else { continue };
        let ours = rest == "seed" || rest.strip_suffix(".lock").or(rest.strip_suffix(".seed")).unwrap_or(rest).split_once('-').is_some_and(|(a, b)| [a, b].iter().all(|x| !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit())));
        if ours { let _ = std::fs::remove_file(e.path()); }
    }
}
/// The work tree as a tree id from a fresh copy of the real index.
async fn plain_tree(cwd: &str, gd: &str, idx: &str) -> Result<String, String> {
    seed_in(cwd, gd, idx).await?;
    seq(run_idx(cwd, idx, &["add", "-A"]).await, false)?;
    tree_id(run_idx(cwd, idx, &["write-tree"]).await)
}
/// `write-tree`'s answer: the id alone, its first line.
fn tree_id(r: Ran) -> Result<String, String> { seq(r, false).map(|s| id_line(&s)) }
/// The id in what `write-tree` answered: its first line.
pub(super) fn id_line(out: &str) -> String { out.trim().lines().next().unwrap_or("").to_string() }
/// `plain_tree`, with what the last one hashed (files/idxmemo.rs), and how many entries that was. None: not for this repository, or git refused; the caller then goes the plain way.
async fn remembered_tree(cwd: &str, gd: &str, idx: &str, clock: idxmemo::Clock) -> Option<(String, usize)> {
    if split_index_in(gd) { return None }
    if !idxmemo::wants(gd) { // nothing worth it last time: as before, then look whether that has changed
        let tree = plain_tree(cwd, gd, idx).await.ok()?;
        let (g, i) = (gd.to_string(), idx.to_string()); let _ = tokio::task::spawn_blocking(move || idxmemo::look_again(&g, &i)).await;
        return Some((tree, 0))
    }
    let (place, seeded, taken) = seed_known(cwd, gd, idx, clock).await?;
    if run_idx(cwd, idx, &["add", "-A"]).await.code != 0 { return None }
    let tree = tree_id(run_idx(cwd, idx, &["write-tree"]).await).ok()?;
    let i = idx.to_string(); let _ = tokio::task::spawn_blocking(move || idxmemo::learn(&place, &i, seeded, clock)).await;
    Some((tree, taken))
}
/// `idx` made from the real index and the remembered entries that hold, and how many those are.
async fn seed_known(cwd: &str, gd: &str, idx: &str, clock: idxmemo::Clock) -> Option<(idxmemo::Place, idxmemo::Seeded, usize)> {
    let d = dirs_of(cwd).await.ok()?.filter(|d| d.object_format == "sha1")?;
    let place = idxmemo::Place { top: d.top.clone(), gd: gd.to_string(), common: d.common };
    let config = proc_ro("git", &["config", "--list", "-z"], cwd, &[]).await; if config.code != 0 { return None }
    let (p, c) = (place.clone(), config.out.clone());
    let mut plan: idxmemo::Plan = tokio::task::spawn_blocking(move || idxmemo::plan(&p, &c, clock)).await.ok()??;
    let ask = std::mem::take(&mut plan.ask); let taken = plan.taken();
    let ignored = if ask.is_empty() { None } else {
        let r = spawn_in("git", &["check-ignore", "--no-index", "-z", "--stdin"], &d.top, &[], false, false, Some(&nul_list(&ask))).await;
        matches!(r.code, 0 | 1).then(|| r.out.split('\0').map(str::to_string).collect::<std::collections::HashSet<String>>())
    };
    let (p, i, c) = (place.clone(), idx.to_string(), config.out);
    let seeded = tokio::task::spawn_blocking(move || idxmemo::write(&p, &i, plan, ignored.as_ref(), c, clock)).await.ok()??;
    Some((place, seeded, taken))
}
/// This checkout's own git dir (`dirs_of`, no git once known), else `git rev-parse --absolute-git-dir`.
pub(crate) async fn own_git_dir(cwd: &str) -> Result<String, String> {
    if let Some(d) = dirs_of(cwd).await? { return Ok(d.git_dir) }
    // (only the line's end: a worktree's name in git may end in a space of another kind, and without it is another worktree's)
    seq(run(cwd, &["rev-parse", "--absolute-git-dir"]).await, true).map(|d| d.trim_end_matches(['\n', '\r']).to_string())
}
/// `src` (a real index) copied to `idx` with its own modification time: git takes an entry whose file changed in the second the index was
/// written for racily clean only by comparing with the index file's time, and a copy dated now hid such an edit (a file rewritten at
/// once with the same size was kept as it was, measured on Windows). False when it is not copied (`index_copyable`, or any error).
fn copy_index(src: &str, idx: &str) -> bool {
    // the time first: an index git writes again meanwhile gives newer bytes under an older time, which only makes git look again
    let Ok(when) = std::fs::metadata(src).and_then(|m| m.modified()) else { return false };
    let Ok(b) = std::fs::read(src) else { return false };
    if index_copyable(&b) != Some(true) { return false }
    let done = std::fs::write(idx, &b).is_ok() && std::fs::OpenOptions::new().write(true).open(idx).and_then(|f| f.set_modified(when)).is_ok();
    if !done { let _ = std::fs::remove_file(idx); }
    done
}
/// Whether an index file (`<git dir>/index`) may be copied to seed a private one: a version 2, 3 or 4 index of SHA-1 entries none of which is
/// marked assume-unchanged (`update-index --assume-unchanged`: `add -A` would keep its old blob, where the rebuilt seed has no such mark).
/// None when it cannot be read that far (the seed is then rebuilt with git, as before).
pub fn index_copyable(b: &[u8]) -> Option<bool> {
    if b.len() < 12 || &b[..4] != b"DIRC" { return None }
    let v = u32::from_be_bytes(b[4..8].try_into().ok()?); let n = u32::from_be_bytes(b[8..12].try_into().ok()?) as usize;
    if !(2..=4).contains(&v) { return None }
    const HASH: usize = 20; // a SHA-256 repository's entries are longer: they do not parse, and the seed is rebuilt
    let mut at = 12;
    for _ in 0..n {
        let start = at; let fl = at + 40 + HASH;
        let flags = u16::from_be_bytes(b.get(fl..fl + 2)?.try_into().ok()?);
        if flags & 0x8000 != 0 { return Some(false) }
        let mut name = fl + 2; if flags & 0x4000 != 0 { if v < 3 { return None } name += 2 }
        if v == 4 {
            while *b.get(name)? & 0x80 != 0 { name += 1 } name += 1; // the prefix length (a varint)
            at = name + b.get(name..)?.iter().position(|&c| c == 0)? + 1;
        } else {
            let len = b.get(name..)?.iter().position(|&c| c == 0)?;
            if (flags & 0xfff) as usize != 0xfff && (flags & 0xfff) as usize != len { return None }
            at = start + ((name - start + len + 8) & !7);
        }
        if at > b.len() { return None }
    }
    // what follows the entries is extensions and the checksum: the last 20 bytes
    (at + HASH <= b.len()).then_some(true)
}
/// Whether this git dir's index may be split (`core.splitIndex`: a `sharedindex.*` beside it). A split index is not copied: it names a
/// shared file git may drop.
pub(super) fn split_index_in(gd: &str) -> bool {
    let shared = |d: &Path| std::fs::read_dir(d).map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("sharedindex."))).unwrap_or(true);
    let p = Path::new(gd);
    // a linked worktree's git dir is <common>/worktrees/<name>
    shared(p) || (p.parent().and_then(Path::file_name).is_some_and(|n| n == "worktrees") && p.parent().and_then(Path::parent).is_some_and(shared))
}
/// The thread's private index from the real one, skip-worktree bits included: a code worktree's design files are skip-worktree
/// (kicad::canonical::strip_design), not on disk there and not deleted either. Without the bit `add -A` took them for deleted, and a
/// hardware thread's Diff listed every design file as removed.
pub(crate) async fn seed_in(cwd: &str, gd: &str, idx: &str) -> Result<(), String> {
    if let Some(why) = write_refused(crate::copy::on(), true, "git") { return Err(why) }
    let src = format!("{gd}/index");
    if !Path::new(&src).is_file() { let _ = std::fs::remove_file(idx); return Ok(()) }
    // #2310: the real index copied as it is (skip-worktree bits and its stat cache with it: `add -A` then hashes only what changed),
    // as files/snapshot.rs seeds its own; it was ls-files, read-tree and update-index, three git starts each snapshot
    if !split_index_in(gd) && dirs_of(cwd).await.ok().flatten().is_some_and(|d| d.object_format == "sha1") && copy_index(&src, idx) { return Ok(()) }
    let raw = run_stdout_bytes(cwd, &["ls-files", "-t", "--full-name", "--stage", "-z", "--", ":/"]).await?;
    let (listing, skip) = parse_ls_files_tagged_stage(&raw);
    seq(run_idx(cwd, idx, &["read-tree", "--empty"]).await, false)?;
    if !listing.is_empty() {
        seq(run_idx_in(cwd, idx, &["-c", "core.ignorestat=false", "update-index", "-z", "--index-info"], &listing).await, false)?;
    }
    // (the names are from the top of the repository, and here git takes them from the folder it runs in)
    if !skip.is_empty() { let d = dirs_of(cwd).await?; let top = d.as_ref().map_or(cwd, |d| d.top.as_str()); seq(run_idx_in(top, idx, &SKIP_WORKTREE, &nul_list(&skip)).await, false)?; }
    Ok(())
}
/// Marks the paths on its input (`nul_list`) skip-worktree: one git and one index write however many there are (it was one per 200 paths), and
/// all of them or, on an error, none.
pub(crate) const SKIP_WORKTREE: [&str; 4] = ["update-index", "--skip-worktree", "-z", "--stdin"];
pub(crate) fn nul_list<S: AsRef<str>>(paths: &[S]) -> Vec<u8> { paths.iter().flat_map(|p| p.as_ref().bytes().chain([0])).collect() }
/// The skip-worktree paths in `git ls-files -t -z` output (its "S " entries), relative to where it ran.
pub fn skip_worktree(out: &str) -> Vec<String> { out.split('\0').filter_map(|e| e.strip_prefix("S ")).filter(|p| !p.is_empty()).map(str::to_string).collect() }
/// Git.checkpoint.capture: the work tree as turn n of a thread (no commit lands on any branch); answers the commit id.
pub async fn checkpoint_capture(cwd: &str, thread: &str, n: u64) -> Result<String, String> {
    if let Some(why) = write_refused(crate::copy::on(), true, "git") { return Err(why) }
    let prev = run(cwd, &["rev-parse", "--verify", "-q", &checkpoint_prev(thread, n)]).await;
    capture_on(cwd, thread, n, (prev.code == 0).then(|| prev.out.trim().to_string())).await
}
/// `checkpoint_capture` with the previous checkpoint's commit already known (`checkpoints`).
async fn capture_on(cwd: &str, thread: &str, n: u64, prev: Option<String>) -> Result<String, String> {
    with_safe_if_needed(cwd, async {
        let tree = snapshot(cwd, thread).await?;
        let parents: Vec<String> = match prev { Some(p) if !p.is_empty() => vec!["-p".into(), p], _ => vec![] };
        let mut msg = format!("backplane checkpoint {thread} turn {n}");
        let safe = SAFE_HELD.try_with(|(_, e)| e.clone()).unwrap_or_default();
        if !super::snapshot::blanked(&safe).is_empty() {
            if let Some(d) = dirs_of(cwd).await? { msg = with_safe_env(&d.top, safe.clone(), super::snapshot::with_note(&d.top, &tree, &msg, &safe)).await }
        }
        let mut a: Vec<&str> = vec!["commit-tree", "--no-gpg-sign", "-m", &msg, &tree];
        a.extend(parents.iter().map(String::as_str));
        let env = [("GIT_AUTHOR_NAME", "Backplane"), ("GIT_AUTHOR_EMAIL", "backplane@localhost"), ("GIT_COMMITTER_NAME", "Backplane"), ("GIT_COMMITTER_EMAIL", "backplane@localhost")];
        let sha = seq(proc("git", &a, cwd, &env).await, false)?;
        let r = checkpoint_ref(thread, n); let a = ["update-ref", r.as_str(), sha.as_str()]; seq(super::mend::again(cwd, &r, || run(cwd, &a)).await, false)?;
        Ok(sha)
    }).await
}
/// How many checkpoints a thread has (its next turn number): GitJob.count.
pub async fn checkpoint_count(cwd: &str, thread: &str) -> u64 { checkpoints(cwd, thread).await.len() as u64 }
/// A thread's checkpoints, `(ref, commit)` each, in one git.
async fn checkpoints(cwd: &str, thread: &str) -> Vec<(String, String)> {
    let r = proc_ro("git", &["for-each-ref", "--format=%(refname) %(objectname)", &format!("refs/backplane/checkpoints/{}/turn/", b64url(thread))], cwd, &[]).await;
    if r.code != 0 { return vec![] }
    r.out.lines().filter_map(|l| { let (a, b) = l.trim().split_once(' ')?; Some((a.to_string(), b.to_string())) }).collect()
}
/// The work tree as the thread's next checkpoint (its count), the last one its parent: one `for-each-ref` for both (GitJob checkpoint).
pub async fn checkpoint_next(cwd: &str, thread: &str) -> Result<String, String> {
    if let Some(why) = write_refused(crate::copy::on(), true, "git") { return Err(why) }
    // the checkpoints and the repository's filters read at once
    let (have, safe) = tokio::join!(checkpoints(cwd, thread), safe_env(cwd));
    let n = have.len() as u64;
    let prev = if n == 0 { None } else { let want = checkpoint_ref(thread, n - 1); have.into_iter().find(|(r, _)| *r == want).map(|x| x.1) };
    with_safe_env(cwd, safe, capture_on(cwd, thread, n, prev)).await
}
fn diff_args<'a>(a: &'a str, b: &'a str) -> Vec<&'a str> { vec!["-c", "core.quotepath=false", "diff", "--no-color", "--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", "-M", a, b, "--"] }
/// Git.run.capped: git through the cap (a file past 64 KB of changes, a diff past 128 KB, more than 150 files, are summarised). Between two
/// commits or trees: no file of the work tree is read, so no filter can run and no safe environment is read for it.
async fn run_capped(cwd: &str, args: &[&str]) -> Ran { capped(cwd, args, &[], false).await }
/// `run_capped` with more environment (a private index: files/hunks.rs, the Diff page's unstaged changes), the repository's filters blanked.
pub(crate) async fn run_capped_env(cwd: &str, args: &[&str], env: &[(&str, &str)]) -> Ran { capped(cwd, args, env, true).await }
/// scripts/diff_cap.sh in the hub (#2310: through sh it was sh, git config, awk, git, awk, mktemp, cat and rm, a diff): git's stdout
/// through `cap`, its stderr and its own exit code, as `Ran` has them.
async fn capped(cwd: &str, args: &[&str], env: &[(&str, &str)], safe: bool) -> Ran {
    if cwd.is_empty() { return Ran::of(2, "No working folder: refusing to use the hub working directory") }
    if crate::copy::refused("git", args) { return Ran::of(126, crate::copy::refusal("git")) }
    let held = if safe { SAFE_HELD.try_with(|(c, e)| (c == cwd).then(|| e.clone())).ok().flatten() } else { Some(vec![]) };
    let extra = match held { Some(e) => e, None => safe_env(cwd).await };
    let mut c = git_cmd(args, env);
    git_in(&mut c, cwd); c.args(args).envs(GIT_ENV.iter().copied()).envs(extra.iter().map(|(k, v)| (k.as_str(), v.as_str()))).envs(env.iter().copied()).kill_on_drop(false);
    if crate::copy::on() { c.env("GIT_OPTIONAL_LOCKS", "0"); }
    // git's stdout read a line at a time through the cap, as the script's pipe into awk did: a huge diff is never held whole
    use tokio::io::AsyncReadExt;
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = match c.spawn() { Ok(ch) => ch, Err(e) => return Ran::of(127, e.to_string()) };
    let (o, e) = (child.stdout.take(), child.stderr.take());
    let mut k = Cap::default();
    let read_o = async { if let Some(o) = o { k.read(tokio::io::BufReader::new(o), &mut Vec::new()).await } };
    let mut err = Vec::new();
    let read_e = async { if let Some(mut e) = e { let _ = e.read_to_end(&mut err).await; } };
    tokio::join!(read_o, read_e);
    let code = crate::proc::wait(&mut child).await.ok().and_then(|s| s.code()).unwrap_or(1);
    Ran::told(code, k.end(), &err)
}
/// `cap`, a line (without its newline) at a time.
#[derive(Default)]
struct Cap { out: Vec<u8>, infile: bool, inbody: bool, big: bool, head: Vec<u8>, body: Vec<u8>, adds: u64, dels: u64, size: usize, total: usize, files: usize, extra: usize, skip: bool }
impl Cap {
    const PER: usize = 65536; const MAX: usize = 131072; const MAXFILES: usize = 150;
    async fn read(&mut self, mut r: impl tokio::io::AsyncBufRead + Unpin, line: &mut Vec<u8>) {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt};
        loop {
            line.clear();
            // PER bytes of hunk text already overflow the budget with the newline.
            // Count that line once and drain its tail without growing the buffer.
            let mut part = (&mut r).take(Self::PER as u64);
            let Ok(n) = part.read_until(b'\n', line).await else { break };
            if n == 0 { break }
            if n == Self::PER && !line.ends_with(b"\n") {
                if self.skip || (self.inbody && !line.starts_with(b"diff --git ")) {
                    while let Ok(bytes) = r.fill_buf().await {
                        if bytes.is_empty() { break }
                        let end = bytes.iter().position(|&b| b == b'\n');
                        let used = end.map_or(bytes.len(), |i| i + 1);
                        r.consume(used);
                        if end.is_some() { break }
                    }
                } else if r.read_until(b'\n', line).await.is_err() { break }
            }
            if line.ends_with(b"\n") { line.pop(); }
            self.line(line);
        }
    }
    fn flush(&mut self) {
        if !self.infile { return }
        if self.big { self.out.extend_from_slice(&self.head); self.out.extend_from_slice(format!("@@ -0,0 +0,0 @@\n\\ Too big to show here: +{} -{} lines\n", self.adds, self.dels).as_bytes()) }
        else { self.out.extend_from_slice(&self.head); self.out.extend_from_slice(&self.body); self.total += self.size }
        self.infile = false; self.inbody = false; self.big = false; self.head.clear(); self.body.clear(); self.adds = 0; self.dels = 0; self.size = 0;
    }
    fn line(&mut self, l: &[u8]) {
        if l.starts_with(b"diff --git ") {
            self.flush(); self.files += 1;
            if self.files > Self::MAXFILES { self.extra += 1; self.skip = true; return }
            self.infile = true;
        }
        if self.skip { return }
        if !self.infile { self.out.extend_from_slice(l); self.out.push(b'\n'); return }
        if !self.inbody && l.starts_with(b"@@ ") { self.inbody = true }
        if !self.inbody { self.head.extend_from_slice(l); self.head.push(b'\n'); return }
        match l.first() { Some(b'+') => self.adds += 1, Some(b'-') => self.dels += 1, _ => {} }
        if self.big { return }
        self.size += l.len() + 1;
        if self.size > Self::PER || self.total + self.size > Self::MAX { self.big = true; self.body.clear(); return }
        self.body.extend_from_slice(l); self.body.push(b'\n');
    }
    fn end(mut self) -> String {
        self.flush();
        if self.extra > 0 { self.out.extend_from_slice(format!("\\ {} more changed files not shown here\n", self.extra).as_bytes()) }
        String::from_utf8_lossy(&self.out).into_owned()
    }
}
/// A read's stdout to the byte (no stderr merged, no lossy UTF-8), with the safe environment and `env`: the diff a hunk's patch is built from.
pub(crate) async fn run_ro_bytes(cwd: &str, args: &[&str], env: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    if cwd.is_empty() { return Err("No working folder: refusing to use the hub working directory".into()) }
    if crate::copy::refused("git", args) { return Err(crate::copy::refusal("git")) }
    let held = SAFE_HELD.try_with(|(c, e)| (c == cwd).then(|| e.clone())).ok().flatten();
    let safe = match held { Some(e) => e, None => safe_env(cwd).await };
    let mut c = git_cmd(args, env);
    git_in(&mut c, cwd); c.args(args).envs(GIT_ENV.iter().copied()).envs(safe.iter().map(|(k, v)| (k.as_str(), v.as_str()))).envs(env.iter().copied()).kill_on_drop(true);
    if crate::copy::on() { c.env("GIT_OPTIONAL_LOCKS", "0"); }
    match crate::proc::output(&mut c).await {
        Ok(o) if o.status.success() => Ok(o.stdout),
        Ok(o) => Err(format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}
/// Git.checkpoint.diff: unified diff from checkpoint a to b ("" when equal).
pub async fn checkpoint_diff(cwd: &str, thread: &str, a: u64, b: u64) -> String {
    let (ra, rb) = (checkpoint_ref(thread, a), checkpoint_ref(thread, b));
    flat(seq(run_capped(cwd, &diff_args(&ra, &rb)).await, true))
}
/// Git.checkpoint.diff_worktree: from checkpoint n to the files as they are now.
pub async fn checkpoint_diff_worktree(cwd: &str, thread: &str, n: u64) -> String {
    with_safe_if_needed(cwd, async {
        match snapshot(cwd, thread).await { Err(e) => e, Ok(tree) => { let r = checkpoint_ref(thread, n); flat(seq(run_capped(cwd, &diff_args(&r, &tree)).await, true)) } }
    }).await
}
/// GitJob.diff: b = -1 means "against the work tree now"; a missing checkpoint (git says 1) is an empty diff.
pub async fn diff(cwd: &str, thread: &str, a: &str, b: &str) -> String {
    let an: u64 = a.parse().unwrap_or(0);
    if b == "-1" {
        let r = run_ro(cwd, &["rev-parse", "--verify", "-q", &checkpoint_ref(thread, an)]).await;
        if r.code == 1 { String::new() } else { checkpoint_diff_worktree(cwd, thread, an).await }
    } else { checkpoint_diff(cwd, thread, an, b.parse().unwrap_or(0)).await }
}
/// Git.checkpoint.revert: the work tree exactly as checkpoint n had it; HEAD, the branch and the real index do not move. When done: "", or what it
/// kept first because it was in no commit (snapshot.rs `keep`) and what it left.
/// Whole or not at all, by the same steps as `/restore` (snapshot.rs `put_back`), but only what differs is written. A file the checkout leaves out
/// (skip-worktree) that differs is written or removed too, unless it was changed on disk: that is in no checkpoint, so nothing is done then.
pub async fn checkpoint_revert(cwd: &str, thread: &str, n: u64) -> String { checkpoint_revert_kept(cwd, thread, n).await.0 }
/// `checkpoint_revert`, and the number of the state it kept (`/restore revert-<number>`), when it kept one.
pub async fn checkpoint_revert_kept(cwd: &str, thread: &str, n: u64) -> (String, Option<u64>) {
    let number = std::sync::Mutex::new(None); let said = revert_to(cwd, thread, n, &number).await; let number = number.into_inner().unwrap_or(None); (said, number)
}
async fn revert_to(cwd: &str, thread: &str, n: u64, number: &std::sync::Mutex<Option<u64>>) -> String {
    let dirs = match dirs_of(cwd).await { Ok(Some(d)) => d, Ok(None) => return "error: not a git repository".into(), Err(s) => return format!("error: {s}") };
    if let Err(e) = check_operation(cwd, &dirs.git_dir, false).await { return format!("error: {e}") }
    if let Err(e) = super::snapshot::put_cut_back(&dirs.top).await { return format!("error: {e}. No file was changed.") }
    let _l = super::snapshot::repo_lock(&dirs.top).await; let safe = safe_env(cwd).await;
    let go: std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + '_>> = Box::pin(async {
        let (top, gd) = (dirs.top.as_str(), dirs.git_dir.as_str());
        let to = seq(run(top, &["rev-parse", "--verify", &format!("{}^{{commit}}", checkpoint_ref(thread, n))]).await, false)?;
        // before the look at the files, or another restore's work would be missing in it, and stay beside this one's
        let one = super::snapshot::alone(top, gd).await.map_err(|e| format!("error: {e}"))?;
        super::syncsafe::keep_out_of_git(gd);
        let own = own_index(gd, thread).await; let idx = &own.idx;
        seed_in(top, gd, idx).await?;
        seq(run_idx(top, idx, &["add", "-A"]).await, false)?;
        let mut now = seq(run_idx(top, idx, &["write-tree"]).await, false)?;
        let out = run_idx(top, idx, &["ls-files", "-t", "-z"]).await; let mut skip = skip_worktree(&seq(out, true)?);
        if !skip.is_empty() {
            let d = seq(run_ro(top, &["diff-tree", "-r", "--no-renames", "--raw", "-z", &now, &to]).await, true)?; let d: Vec<&str> = d.split('\0').collect();
            let d: std::collections::HashMap<&str, &str> = d.chunks_exact(2).map(|c| (c[1], c[0])).collect(); skip.retain(|p| d.contains_key(p.as_str()));
            if !skip.is_empty() {
                seq(run_idx_in(top, idx, &["update-index", "--no-skip-worktree", "-z", "--stdin"], &nul_list(&skip)).await, false)?;
                // a submodule may be at any commit, as for git itself
                let m = seq(run_idx(top, idx, &["diff-files", "--name-only", "--ignore-submodules=all", "-z"]).await, true)?; let m: std::collections::HashSet<&str> = m.split('\0').collect();
                let mut leave = vec![];
                for p in &skip {
                    let Ok(on) = std::fs::symlink_metadata(Path::new(top).join(p)) else { continue };
                    // something else in the place of a submodule stays where the turn has nothing there, as with git itself
                    let other = d[p.as_str()].starts_with(":160000") && !on.is_dir(); let under = format!("{p}/");
                    if other && d[p.as_str()].split(' ').nth(1) == Some("000000") && !d.keys().any(|q| q.starts_with(&under)) { leave.push(p.clone()) }
                    else if other || m.contains(p.as_str()) { return Err(format!("error: {p} was changed on disk, and git leaves it out of this checkout, so it is in no checkpoint. Move it out of the project, then revert again. No file was changed.")) }
                }
                if !leave.is_empty() { seq(run_idx_in(top, idx, &["update-index", "--force-remove", "-z", "--stdin"], &nul_list(&leave)).await, false)?; now = seq(run_idx(top, idx, &["write-tree"]).await, false)?; }
            }
        }
        let (_, _, left, kept) = super::snapshot::put_back(super::snapshot::PutBack { top, gd, thread, idx, alone: &one, now: &now, to: &to, safe: &safe, skipped: &[], big: u64::MAX, changed_only: true, keep: true, exact: false, held_by: "They" }).await.map_err(|e| format!("error: {e}"))?;
        *number.lock().unwrap() = kept.as_ref().map(|k| k.n);
        Ok([kept.map_or(String::new(), |k| k.note()), super::snapshot::unsaved_note(&left)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "))
    });
    flat(with_safe_env(&dirs.top, safe.clone(), go).await)
}
/// Git.step.capture: a step of the thread's KiCad files ("" when nothing changed); `reg` is the hub's history.trusted file.
pub async fn step_capture(cwd: &str, thread: &str, reg: &str) -> String {
    if !super::threadpath::absolute(cwd) { return String::new() }
    // #2310: inside a git repository the hub takes the step itself (files/stepcap.rs); a folder outside git goes through the script
    // one at a time for a thread, the script's too: on Windows neither can tell that the other's lock belongs to a running step (exclusive.rs)
    let (c, n, reg) = (cwd.to_string(), b64url(thread), reg.to_string());
    let turn = super::stepcap::turn(&n).lock_owned().await;
    // on a task of its own, with the turn: a caller that stops waiting (agents/mod.rs hist_worker's limit) does not drop a step half way, with
    // its lock let go while its git still writes the step's index
    tokio::spawn(async move {
        let _turn = turn;
        if let Some(out) = super::stepcap::capture(&c, &n).await { return out }
        let r = sh(STEP, &[&c, &n, &reg], "/", &[]).await; if r.code == 0 { r.out } else { String::new() }
    }).await.unwrap_or_default()
}
/// Compute the logical top-level path when `cwd` was reached through a symlink (e.g. macOS `/var` -> `/private/var`),
/// preserving the path prefix the caller opened so History matches `<top>/<file>`.
fn logical_top(cwd: &str, cdup: &str, real_top: &str) -> String {
    if !real_top.starts_with('/') { return real_top.to_string() }
    let mut parts: Vec<&str> = cwd.trim_end_matches('/').split('/').collect();
    for seg in cdup.split('/') {
        if seg == ".." && parts.len() > 1 { parts.pop(); }
    }
    let lt = if parts.len() <= 1 { "/".to_string() } else { parts.join("/") };
    if lt != real_top {
        if let (Ok(a), Ok(b)) = (std::fs::canonicalize(&lt), std::fs::canonicalize(real_top)) {
            if a == b { return lt }
        }
    }
    real_top.to_string()
}
/// A repository's folders as git names them: the common git dir, the top as the caller opened it (`logical_top`), the top as git says it and this
/// checkout's own git dir.
#[derive(Clone, Debug, PartialEq)]
pub struct Dirs { pub common: String, pub top: String, pub real_top: String, pub git_dir: String, /** `sha1` or `sha256` */ pub object_format: String }
/// What `<top>/.git` was when its folders were read: a folder (its `config`: `core.worktree` there moves the top), or a worktree's `gitdir:`
/// file; each with its length and time.
#[derive(Clone, Copy, PartialEq)]
enum DotGit { Dir(Option<(u64, Option<std::time::SystemTime>)>), File(u64, Option<std::time::SystemTime>) }
fn dot_git(top: &Path) -> Option<DotGit> {
    let m = std::fs::symlink_metadata(top.join(".git")).ok()?;
    if m.is_dir() { Some(DotGit::Dir(std::fs::metadata(top.join(".git/config")).ok().map(|c| (c.len(), c.modified().ok())))) } else if m.is_file() { Some(DotGit::File(m.len(), m.modified().ok())) } else { None }
}
#[derive(Clone)]
struct Known { dirs: Dirs, depth: usize, dot: DotGit, real: Option<std::path::PathBuf>, at: std::time::Instant }
/// #2310: each folder's `Dirs`, read with one `git rev-parse` and then kept: a panel opening, a step after each tool call and a turn's
/// checkpoint asked git again every time (40 ms a start on a Windows machine with Defender on). Kept while the `.git` the top had is
/// unchanged and no folder between `cwd` and the top has gained one of its own, for at most DIRS_KEPT; git's own environment
/// (GIT_DIR and the rest) keeps nothing.
/// The lock is every project's: never held while a folder is asked.
static DIRS: std::sync::Mutex<Option<std::collections::HashMap<String, Known>>> = std::sync::Mutex::new(None);
const DIRS_KEPT: std::time::Duration = std::time::Duration::from_secs(300);
/// The tests of one program share the map: hundreds of folders in seconds, and one that counts git's starts relies on its own staying kept.
const DIRS_MAX: usize = if cfg!(test) { usize::MAX } else { 256 };
/// Room for one more: what is past its time goes, then the folders read longest ago; never all, or a person with that many worktrees would lose every one at once.
fn dirs_room(m: &mut std::collections::HashMap<String, Known>, max: usize) {
    if m.len() < max { return }
    m.retain(|_, k| k.at.elapsed() <= DIRS_KEPT);
    while m.len() >= max { let Some(p) = m.iter().min_by_key(|(_, k)| k.at).map(|(p, _)| p.clone()) else { return }; m.remove(&p); }
}
pub(crate) fn git_env_set() -> bool { ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_CEILING_DIRECTORIES", "GIT_DISCOVERY_ACROSS_FILESYSTEM"].iter().any(|k| std::env::var_os(k).is_some()) }
/// `cwd`'s ancestor `depth` folders up, and whether each folder below it still has no `.git`.
fn up(cwd: &str, depth: usize) -> Option<std::path::PathBuf> {
    #[cfg(test)] reach::tests::held(cwd);
    let mut p = Path::new(cwd);
    for _ in 0..depth { if p.join(".git").exists() { return None } p = p.parent()?; }
    Some(p.to_path_buf())
}
pub(super) fn dirs_kept(cwd: &str) -> Option<Dirs> {
    if git_env_set() { return None }
    let k = DIRS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(cwd)?.clone();
    if k.at.elapsed() > DIRS_KEPT { return None }
    let top = up(cwd, k.depth)?;
    // the same folder still: a symlink anywhere on the way that now leads elsewhere makes it another folder
    (dot_git(&top) == Some(k.dot) && std::fs::canonicalize(cwd).ok() == k.real).then_some(k.dirs)
}
async fn kept(cwd: &str) -> Option<Dirs> { let c = cwd.to_string(); reach::blocking(move || dirs_kept(&c)).await }
fn dirs_keep(cwd: &str, dirs: &Dirs, cdup: &str) {
    if git_env_set() { return }
    let depth = cdup.split('/').filter(|s| *s == "..").count();
    let Some(top) = up(cwd, depth) else { return };
    let Some(dot) = dot_git(&top) else { return };
    let real = std::fs::canonicalize(cwd).ok(); if real.is_none() { return }
    let mut g = DIRS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(Default::default);
    dirs_room(m, DIRS_MAX);
    m.insert(cwd.to_string(), Known { dirs: dirs.clone(), depth, dot, real, at: std::time::Instant::now() });
}
/// The folders of the repository `cwd` is in (`Dirs`), None outside one (or for a relative or missing `cwd`). One `git rev-parse` the
/// first time, none after (`DIRS`). `Silent`: the folder does not answer, and nothing is known of it.
pub async fn dirs_of(cwd: &str) -> Result<Option<Dirs>, Silent> {
    if !super::threadpath::absolute(cwd) || !reach::ask(cwd).await? { return Ok(None) }
    if let Some(d) = kept(cwd).await { return Ok(Some(d)) }
    let r = read("git", &["rev-parse", "--show-toplevel", "--show-cdup", "--path-format=absolute", "--git-common-dir", "--absolute-git-dir", "--show-object-format"], cwd, &[]).await;
    if r.code != 0 { return Ok(None) }
    let cwd = cwd.to_string(); Ok(reach::blocking(move || dirs_read(&cwd, &r.out)).await)
}
fn dirs_read(cwd: &str, out: &str) -> Option<Dirs> {
    let mut lines = out.lines();
    let raw_top = lines.next()?;
    let cdup = lines.next()?.trim();
    let mut gd = lines.next()?;
    // Older Git echoes unknown switches. Its common directory may be
    // relative to cwd. The next answer is still the absolute per-worktree dir.
    let legacy = gd == "--path-format=absolute";
    if legacy { gd = lines.next()?; }
    let own = lines.next()?;
    let fmt = match lines.next().unwrap_or("").trim() { "--show-object-format" => "sha1", f => f };
    if raw_top.is_empty() || gd.is_empty() || own.is_empty() { return None }
    let common = if legacy && Path::new(gd).is_relative() {
        std::fs::canonicalize(Path::new(cwd).join(gd)).ok()?.to_str()?.to_owned()
    } else { gd.to_string() };
    let d = Dirs { common, top: logical_top(cwd, cdup, raw_top), real_top: raw_top.to_string(), git_dir: own.to_string(), object_format: fmt.to_string() };
    dirs_keep(cwd, &d, cdup);
    Some(d)
}
/// Resolve `(git_common_dir, top_level, is_git_repo)` (was `scripts/refs.sh`); outside a repository, the folder's own history.git.
async fn resolve_repo_dirs(cwd: &str) -> Result<Option<(String, String, bool)>, Silent> {
    if !super::threadpath::absolute(cwd) || !reach::ask(cwd).await? { return Ok(None) }
    if let Some(d) = dirs_of(cwd).await? { return Ok(Some((d.common, d.top, true))) }
    let norm = cwd.replace('\\', "/");
    let top = if norm.len() > 1 { norm.trim_end_matches('/').to_string() } else { norm };
    Ok(Some((format!("{top}/.backplane/history.git"), top, false)))
}
/// Git.refs: what a file may be compared with (git dir, top, then `kind\tlabel\tcommit` lines).
/// Native Rust implementation (replaces spawning `sh` + 10 sequential `git` calls + `awk` in `scripts/refs.sh`,
/// which caused multi-second PCB/schematic panel stalls on Windows: #2310).
pub async fn refs(cwd: &str, thread: &str) -> Result<String, Silent> {
    let dirs = dirs_of(cwd).await?;
    let Some((gd, top, is_git)) = (match &dirs { Some(d) => Some((d.common.clone(), d.top.clone(), true)), None => resolve_repo_dirs(cwd).await? }) else { return Ok(String::new()) };
    let mut out = format!("{gd}\n{top}\n");
    if !is_git { return Ok(out) }
    let name = b64url(thread);
    let cp_prefix = format!("refs/backplane/checkpoints/{name}/turn/");
    let snap_prefix = format!("refs/backplane/snapshots/{name}/");
    let fer_args = [
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname)%09%(refname:short)%09%(objectname)%09%(*objectname)%09%(creatordate:unix)",
        "refs/heads",
        "refs/remotes",
        "refs/tags",
        &cp_prefix,
        &snap_prefix,
    ];
    // #2310: HEAD is read from its file and found among the refs for-each-ref lists (no `rev-parse HEAD`), when the file says plainly
    let head_file = dirs.as_ref().map_or(HeadFile::Unknown, head_file);
    let ask_head = async { if head_file == HeadFile::Unknown { Some(read("git", &["rev-parse", "-q", "--verify", "HEAD"], cwd, &[]).await) } else { None } };
    let (head_r, fer_r, log_r) = tokio::join!(
        ask_head,
        read("git", &fer_args, cwd, &[]),
        read("git", &["log", "-n", "40", "--format=commit%x09%h %s%x09%H", "--", "*.kicad_[ps]c[bh]"], cwd, &[]),
    );
    let oid_of: std::collections::HashMap<&str, &str> = if fer_r.code == 0 { fer_r.out.lines().filter_map(|l| { let mut c = l.split('\t'); let r = c.next()?; c.next()?; Some((r, c.next()?)) }).collect() } else { Default::default() };
    let head = match (head_r, &head_file) {
        (Some(r), _) => if r.code == 0 { r.out.trim().to_string() } else { String::new() },
        (None, HeadFile::Detached(oid)) => oid.clone(),
        (None, HeadFile::On(branch)) if fer_r.code == 0 => oid_of.get(branch.as_str()).map_or(String::new(), |o| o.to_string()),
        (None, _) => { let r = read("git", &["rev-parse", "-q", "--verify", "HEAD"], cwd, &[]).await; if r.code == 0 { r.out.trim().to_string() } else { String::new() } }
    };
    if !head.is_empty() {
        out.push_str(&format!("head\tHEAD\t{head}\n"));
    }
    let mut branches: Vec<(&str, &str)> = Vec::new();
    let mut tags: Vec<(i64, &str, &str)> = Vec::new();
    let mut turns: Vec<(&str, &str)> = Vec::new();
    let mut snaps: Vec<(&str, &str)> = Vec::new();
    let mut all_refs: std::collections::HashSet<&str> = std::collections::HashSet::new();
    if fer_r.code == 0 {
        for line in fer_r.out.lines() {
            let mut cols = line.split('\t');
            let (Some(refname), Some(short), Some(oid)) = (cols.next(), cols.next(), cols.next()) else { continue };
            let peeled = cols.next().unwrap_or("");
            let created: i64 = cols.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            all_refs.insert(refname);
            if refname.starts_with("refs/heads/") || refname.starts_with("refs/remotes/") {
                if branches.len() < 40 { branches.push((short, oid)); }
            } else if refname.starts_with("refs/tags/") {
                let target = if peeled.is_empty() { oid } else { peeled };
                tags.push((created, short, target));
            } else if refname.starts_with(&cp_prefix) {
                turns.push((refname, oid));
            } else if refname.starts_with(&snap_prefix) {
                if snaps.len() < 40 && refname.rsplit('/').next().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) {
                    snaps.push((refname, oid));
                }
            }
        }
    }
    if !head.is_empty() {
        for (full, short) in [
            ("refs/remotes/origin/HEAD", "origin/HEAD"),
            ("refs/remotes/origin/main", "origin/main"),
            ("refs/remotes/origin/master", "origin/master"),
            ("refs/heads/main", "main"),
            ("refs/heads/master", "master"),
        ] {
            if !all_refs.contains(full) { continue }
            let Some(m) = merge_base(cwd, &gd, &head, short, oid_of.get(full).copied().unwrap_or("")).await else { continue };
            let m = m.as_str();
            if !m.is_empty() && m != head {
                let label = if short == "origin/HEAD" {
                    match symref_in(&gd, full) {
                        Some(t) if t.starts_with("refs/remotes/") => t["refs/remotes/".len()..].to_string(),
                        _ => {
                            let ab = read("git", &["rev-parse", "--abbrev-ref", short], cwd, &[]).await;
                            let t = ab.out.trim();
                            if ab.code == 0 && !t.is_empty() { t.to_string() } else { short.to_string() }
                        }
                    }
                } else {
                    short.to_string()
                };
                out.push_str(&format!("base\t{label}\t{m}\n"));
            }
            break;
        }
    }
    for (short, oid) in branches { out.push_str(&format!("branch\t{short}\t{oid}\n")); }
    tags.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, short, oid) in tags.into_iter().take(40) { out.push_str(&format!("tag\t{short}\t{oid}\n")); }
    if log_r.code == 0 {
        for line in log_r.out.lines() {
            if line.starts_with("commit\t") { out.push_str(line); out.push('\n'); }
        }
    }
    for (refname, oid) in turns { out.push_str(&format!("turn\t{refname}\t{oid}\n")); }
    for (refname, oid) in snaps { out.push_str(&format!("snap\t{refname}\t{oid}\n")); }
    Ok(out)
}
/// What a checkout's HEAD file says, when it says it plainly: a branch (`ref: refs/heads/...`) or a commit. Anything else (a reftable
/// repository, whose HEAD names `.invalid`; a symbolic ref to elsewhere; no file) is Unknown, and git is asked.
#[derive(Clone, Debug, PartialEq)]
enum HeadFile { On(String), Detached(String), Unknown }
fn head_file(d: &Dirs) -> HeadFile {
    if Path::new(&d.common).join("reftable").exists() { return HeadFile::Unknown }
    let Ok(t) = std::fs::read_to_string(Path::new(&d.git_dir).join("HEAD")) else { return HeadFile::Unknown };
    let t = t.trim_end_matches(['\r', '\n']);
    if let Some(r) = t.strip_prefix("ref: ") { return if r.starts_with("refs/heads/") && !r.ends_with("/.invalid") && !r.contains(char::is_whitespace) { HeadFile::On(r.to_string()) } else { HeadFile::Unknown } }
    if (t.len() == 40 || t.len() == 64) && t.bytes().all(|b| b.is_ascii_hexdigit()) { HeadFile::Detached(t.to_ascii_lowercase()) } else { HeadFile::Unknown }
}
/// The ref a symbolic ref file (`<common>/<name>`, as `refs/remotes/origin/HEAD`) points at: None when it is not one (git then answers).
fn symref_in(common: &str, name: &str) -> Option<String> {
    if Path::new(common).join("reftable").exists() { return None }
    let t = std::fs::read_to_string(Path::new(common).join(name)).ok()?;
    t.trim_end_matches(['\r', '\n']).strip_prefix("ref: ").filter(|r| r.starts_with("refs/") && !r.contains(char::is_whitespace)).map(str::to_string)
}
/// `git merge-base HEAD <short>`, kept for the pair of commits (#2310: a panel opening again asked again; two commits' merge base never
/// changes). None when git found none.
async fn merge_base(cwd: &str, common: &str, head: &str, short: &str, other: &str) -> Option<String> {
    static KEPT: std::sync::Mutex<Vec<((String, String, String), String)>> = std::sync::Mutex::new(Vec::new());
    let key = (common.to_string(), head.to_string(), other.to_string());
    let known = !head.is_empty() && !other.is_empty();
    if known { if let Some(m) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key).map(|x| x.1.clone()) { return Some(m) } }
    let mb = if known { read("git", &["merge-base", head, other], cwd, &[]).await } else { read("git", &["merge-base", "HEAD", short], cwd, &[]).await };
    if mb.code != 0 { return None }
    let m = mb.out.trim().to_string();
    if known { let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner()); if k.len() >= 64 { k.remove(0); } k.push((key, m.clone())); }
    Some(m)
}
/// Just the git dir and top lines (`history.steps` needs only those, not branches/tags/log).
pub async fn repo_dirs(cwd: &str) -> Result<String, Silent> {
    Ok(resolve_repo_dirs(cwd).await?.map_or_else(String::new, |(gd, top, _)| format!("{gd}\n{top}\n")))
}
/// Git.show: a file as a commit has it (`git --git-dir G show OBJ`), None when it is not there.
/// Calls `git` directly (no `sh` wrapper) to avoid shell-spawn overhead on Windows (#2310).
pub async fn show(gitdir: &str, obj: &str) -> Option<Vec<u8>> {
    let o = crate::proc::tokio_cmd(crate::proc::Kind::Local, crate::settings::tools_install::git_program())
        .args(["--git-dir", gitdir, "show", obj])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .envs(GIT_ENV.iter().copied())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    if o.status.success() { Some(o.stdout) } else { None }
}

// --- stacked actions (Git.act): commit | push | create_pr | commit_push | commit_push_pr | init
pub fn last_line(s: &str) -> String { s.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string() }
fn label(name: &str, r: Result<String, String>) -> Result<String, String> { r.map_err(|e| format!("error: {name}: {}", e.strip_prefix("error: ").unwrap_or(&e))) }
/// Network commands (push, gh) are refused on a hub running on a copied log, as P.Proc.run does.
fn copy_refused() -> bool { std::env::var("BACKPLANE_COPY").as_deref() == Ok("1") }
const QUIET: [(&str, &str); 3] = [("GH_PROMPT_DISABLED", "1"), ("GH_NO_UPDATE_NOTIFIER", "1"), ("GIT_TERMINAL_PROMPT", "0")];
/// GhRun.plain: the command as it is, without prompts. (The several-accounts choice of core/gh, GhRun.try, is not ported: it
/// only acts when `gh auth status` lists two or more accounts for the remote's host.)
pub async fn plain(cwd: &str, cmd: &str, args: &[&str]) -> Ran { if copy_refused() { return Ran::of(126, format!("refused: {cmd} on a copy of a log")) } proc(cmd, args, cwd, &QUIET).await }

/// GhRun.push (git push and ls-remote): as the user's git has it set up, refused on a copied log. (Its several-accounts retry is GhRun.try, not ported.)
/// It ends when nothing moves any more (`idle_env`), and says that in plain words.
pub async fn push(cwd: &str, args: &[&str]) -> Ran {
    if copy_refused() { return plain(cwd, "git", args).await }
    let idle = idle_env(cwd, None).await;
    let env: Vec<(&str, &str)> = QUIET.iter().copied().chain(idle.iter().map(|(k, v)| (*k, v.as_str()))).collect();
    let mut r = proc("git", args, cwd, &env).await;
    if r.code != 0 { if let Some(plain) = no_answer(&r.out) { r.out = plain.into() } }
    r
}
/// How long an ssh connection may stand still, in seconds: ssh asks the server three times in that time (its own ServerAliveCountMax), and one
/// that is busy answers.
const IDLE_S: u32 = if cfg!(test) { 3 } else { 60 };
/// The same for http, where a server that checks a big push for long says nothing git counts: 60 s would cut off a push that works.
const SILENT_S: u32 = if cfg!(test) { 3 } else { 300 };
/// What makes git give up on a server where nothing moves any more: never a limit on the whole, a big push over a slow line goes through.
/// Only added to what the person set (their environment, their git's configuration, their ssh's), never in place of it.
/// `ssh`: the caller's own ssh command, which takes the place of theirs.
pub async fn idle_env(cwd: &str, ssh: Option<&str>) -> Vec<(&'static str, String)> { idle_env_in(cwd, ssh, |k| std::env::var(k).ok()).await }
async fn idle_env_in(cwd: &str, ssh: Option<&str>, var: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String)> {
    let set = |k: &str| var(k).filter(|v| !v.is_empty());
    let conf = proc_ro("git", &["config", "-z", "--get-regexp", r"^(http\.(.*\.)?lowspeed(limit|time)|core\.sshcommand|ssh\.variant)$"], cwd, &[]).await;
    if conf.code > 1 { return vec![] } // not read: what they set is not known
    let conf: Vec<(&str, &str)> = conf.out.split('\0').filter_map(|e| e.split_once('\n')).collect();
    let mut env = vec![];
    if set("GIT_HTTP_LOW_SPEED_LIMIT").is_none() && set("GIT_HTTP_LOW_SPEED_TIME").is_none() && !conf.iter().any(|(k, _)| k.starts_with("http.")) {
        env.extend([("GIT_HTTP_LOW_SPEED_LIMIT", "1".to_string()), ("GIT_HTTP_LOW_SPEED_TIME", SILENT_S.to_string())]);
    }
    let theirs = ssh.map(str::to_string).or_else(|| set("GIT_SSH_COMMAND")).or_else(|| conf.iter().rev().find(|(k, _)| *k == "core.sshcommand").map(|(_, v)| v.to_string()));
    let variant = set("GIT_SSH_VARIANT").is_some() || conf.iter().any(|(k, _)| *k == "ssh.variant");
    let ssh = match theirs { Some(c) => c, None if set("GIT_SSH").is_some() => return env, None => "ssh".into() };
    if !variant { if let Some(c) = idle_ssh(&ssh) { env.extend([("GIT_SSH_COMMAND", c), ("GIT_SSH_VARIANT", "ssh".to_string())]); } }
    env
}
/// The ssh command `ssh` with the options its owner has not set, None when it is not plainly OpenSSH's. ssh itself says what is set, for the
/// host git asks for (`-G`, which connects to nothing): an option given here would win over their ~/.ssh/config.
fn idle_ssh(ssh: &str) -> Option<String> {
    let name = ssh.split_whitespace().next()?.trim_matches(['"', '\'']).rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    if !matches!(name.as_str(), "ssh" | "ssh.exe") { return None }
    Some(format!("bp_ssh() {{ c=$({ssh} -G \"$@\" 2>/dev/null </dev/null); o=; case \"$c\" in *'connecttimeout none'*) o='-o ConnectTimeout={}';; esac; \
case \"$c\" in *'serveraliveinterval 0'*) o=\"$o -o ServerAliveInterval={}\";; esac; {ssh} $o \"$@\"; }}; bp_ssh", IDLE_S / 2, IDLE_S / 3))
}
/// A push that ended because the server did not answer: curl's words and ssh's, neither is translated. Any other failure stays as git said it.
fn no_answer(out: &str) -> Option<&'static str> {
    if out.contains("Operation too slow") || (out.contains("Timeout, server") && out.contains("not responding")) {
        Some("The server stopped answering, so git stopped waiting. Nothing is lost: your commits are still in this project. Try again when the connection works.")
    } else if out.contains("ssh: connect to host") && out.contains("timed out") || out.contains("Connection timed out during banner exchange") {
        Some("The server could not be reached. Nothing is lost: your commits are still in this project. Try again when the connection works.")
    } else { None }
}

/// Ask Git for both identities before changing the real index; discards the resolved values on success.
pub(crate) async fn check_commit_identity(cwd: &str) -> Result<(), String> {
    with_safe_if_needed(cwd, async {
        for key in ["GIT_COMMITTER_IDENT", "GIT_AUTHOR_IDENT"] {
            let r = run_ro(cwd, &["var", key]).await;
            if r.code != 0 { return Err(r.out) }
        }
        Ok(())
    }).await
}
/// A commit git refused because it has no name or email for the person (a machine where git was never set up: "Author identity unknown", "*** Please tell
/// me who you are." and eight more lines): the one thing to do, in the words Init uses (scripts/init.sh). Any other failure stays as git said it.
pub fn no_identity(out: &str) -> Option<&'static str> {
    ["Please tell me who you are", "empty ident name", "unable to auto-detect email address", "auto-detection is disabled"].iter().any(|m| out.contains(m))
        .then_some("git does not know your name and email on this machine yet, so nothing was committed. Set them once (git config --global user.name \"Your Name\" and git config --global user.email you@example.com), then press it again.")
}
/// Check the worktree's own Git directory before changing its index or files.
/// The one operation Commit can finish is a merge whose conflicts are resolved.
pub(super) async fn check_operation(cwd: &str, gd: &str, commit: bool) -> Result<bool, String> {
    let present = |name: &str| Path::new(gd).join(name).try_exists().map_err(|e| format!("cannot check Git's {name}: {e}"));
    for (name, what) in [
        ("rebase-merge", "rebase"), ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"), ("REVERT_HEAD", "revert"),
    ] {
        if present(name)? {
            return Err(format!("A Git {what} is in progress. Finish it (git {what} --continue) or give it up (git {what} --abort), then try again."))
        }
    }
    if present("BISECT_START")? {
        return Err("A Git bisect is in progress. End it with git bisect reset, then try again.".into())
    }
    if !present("MERGE_HEAD")? { return Ok(false) }
    let merge = |why: &str| format!("A Git merge is in progress. {why}Finish it (git merge --continue) or give it up (git merge --abort), then try again.");
    let unmerged = run_ro(cwd, &["ls-files", "--unmerged", "--", ":/"]).await;
    if unmerged.code != 0 { return Err(merge("Git could not check the unmerged files. ")) }
    if !unmerged.out.is_empty() { return Err(merge("Resolve the conflicts and stage the resolved files. ")) }
    // Staging the markers clears the unmerged entries. Exit 2 also covers
    // whitespace warnings configured by .gitattributes, which are not conflicts.
    let check = run_ro_env(cwd, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--check", "HEAD", "--", ":/"], &[("LC_ALL", "C")]).await;
    if !matches!(check.code, 0 | 2) { return Err(merge("Git could not check for conflict markers. ")) }
    let mut files = Vec::new();
    for line in check.out.lines() {
        let Some((file, number)) = line.strip_suffix(": leftover conflict marker").and_then(|s| s.rsplit_once(':')) else { continue };
        if number.parse::<usize>().is_ok() && !files.contains(&file) { files.push(file); }
        if files.len() == 5 { break }
    }
    if !files.is_empty() {
        return Err(merge(&format!("Remove conflict markers and stage the resolved files, including {}. ", files.join(", "))))
    }
    if !commit { return Err(merge("")) }
    Ok(true)
}

async fn step_commit(cwd: &str, msg: &str) -> Result<String, String> {
    let msg = if msg.trim().is_empty() { "Update from Backplane" } else { msg };
    label("commit", with_safe_if_needed(cwd, async {
        let gd = own_git_dir(cwd).await?;
        let merging = check_operation(cwd, &gd, true).await?;
        super::syncsafe::keep_out_of_git(&gd);
        seq(run(cwd, &["add", "-A"]).await, false)?;
        let q = run(cwd, &["diff", "--no-ext-diff", "--no-textconv", "--cached", "--quiet"]).await;
        if !merging && q.code == 0 { return Ok("commit: nothing to commit".into()) }
        seq(run(cwd, &["commit", "-m", msg]).await, false).map_err(|e| no_identity(&e).map_or(e, |plain| format!("error: {plain}")))?;
        Ok(format!("commit: {}", seq(run(cwd, &["log", "-1", "--format=%h %s"]).await, false)?))
    }).await)
}
async fn branch(cwd: &str) -> Result<String, String> { let b = seq(run(cwd, &["symbolic-ref", "--short", "-q", "HEAD"]).await, false).unwrap_or_default(); if b.is_empty() { Err("error: detached HEAD".into()) } else { Ok(b) } }
/// The hub's pushes of one repository (its common git dir: worktrees share it) go one after the other, first come, first served: of two at once the server
/// refuses one. Held while git talks to the server, so nothing but a push may wait for it, and nobody takes it while they hold `repo_lock`.
pub async fn push_lock(cwd: &str) -> Result<tokio::sync::OwnedMutexGuard<()>, Silent> {
    static M: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>> = std::sync::LazyLock::new(Default::default);
    let key = super::kicad::canonical::same_file(&dirs_of(cwd).await?.map_or_else(|| cwd.to_string(), |d| d.common));
    let m = M.lock().unwrap().entry(key).or_default().clone();
    Ok(m.lock_owned().await)
}
async fn step_push(cwd: &str) -> Result<String, String> {
    label("push", async {
        let _one = push_lock(cwd).await?;
        let b = branch(cwd).await?;
        let up = run(cwd, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).await;
        if up.code == 0 { seq(push(cwd, &["push"]).await, false)?; Ok(format!("push: {b}")) }
        else { seq(push(cwd, &["push", "-u", "origin", &b]).await, false)?; Ok(format!("push: {b} -> origin/{b}")) }
    }.await)
}
async fn step_pr(cwd: &str, title: &str, body: &str) -> Result<String, String> {
    label("pr", async {
        drop(push_lock(cwd).await?); // behind the pushes before it; `gh` has no time limit, and no push waits for it
        let b = branch(cwd).await?;
        let args: Vec<&str> = if title.trim().is_empty() { vec!["pr", "create", "--fill", "--head", &b] } else { vec!["pr", "create", "--title", title, "--body", body, "--head", &b] };
        let r = plain(cwd, "gh", &args).await;
        if r.code != 0 { if let Some(url) = open_already(&r.out) { return Ok(format!("pr: it was open already, with the title and text it has\npr: {url}")) } }
        let out = seq(r, false)?;
        Ok(format!("pr: {}", last_line(&out)))
    }.await)
}
/// `gh pr create` for a branch that has its pull request: its address. An earlier press opened it, and its answer was lost with the hub.
fn open_already(out: &str) -> Option<&str> {
    let (_, after) = out.split_once("a pull request for branch ")?.1.split_once("already exists:")?;
    after.split_whitespace().next().filter(|u| u.starts_with("https://") && u.contains("/pull/"))
}
async fn step_init(cwd: &str, leave: &str) -> Result<String, String> {
    let out = seq(proc("sh", &["-c", INIT], cwd, &[("BP_LEAVE", leave)]).await, false)?;
    Ok(format!("{cwd} is a git repository now (commit {out}); new threads get their own worktree"))
}
/// `act`'s "init" with one more line of `info/exclude`, there before the first commit takes in all there is.
pub async fn init_without(cwd: &str, leave: &str) -> String { step_init(cwd, leave).await.unwrap_or_else(|e| e) }
/// Git.act: one line per step ("commit: <sha> <subject>", "push: <branch>", "pr: <url>"); the first failing step ends it with "error: <step>: ...".
pub async fn act(cwd: &str, action: &str, message: &str, title: &str, body: &str) -> String {
    let steps: &[&str] = match action { "commit" => &["c"], "push" => &["p"], "create_pr" => &["r"], "commit_push" => &["c", "p"], "commit_push_pr" => &["c", "p", "r"], "init" => &["i"], _ => return format!("error: unknown action {action}") };
    let mut log = String::new();
    for s in steps {
        if matches!(*s, "p" | "r") { crate::wire::beside::network().await }
        let line = match *s { "c" => step_commit(cwd, message).await, "p" => step_push(cwd).await, "r" => step_pr(cwd, title, body).await, _ => step_init(cwd, "").await };
        let (l, bad) = match line { Ok(l) => (l, false), Err(e) => (e, true) };
        log = if log.is_empty() { l } else { format!("{log}\n{l}") };
        if bad { return log }
    }
    log
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn only_reads_add_and_write_tree_go_past_gits_wrapper() {
        for a in [&["rev-parse", "HEAD"][..], &["-c", "core.quotepath=false", "status", "--porcelain=v1"], &["--literal-pathspecs", "add", "-f"], &["write-tree"], &["commit-tree", "--no-gpg-sign", "x"], &["update-ref", "x", "y"], &["config", "--get-regexp", "x"]] { assert!(past_the_wrapper(a, &[("GIT_INDEX_FILE", "i")]), "{a:?}") }
        // hooks, passwords, the network, a checkout; an alias or a word that is no command of the list
        for a in ["commit", "push", "fetch", "pull", "clone", "merge", "rebase", "checkout", "switch", "restore", "worktree", "stash", "submodule", "ls-remote", "remote", "lfs", "init", "reset", "co"] { assert!(!past_the_wrapper(&[a], &[]), "{a}") }
        assert!(!past_the_wrapper(&["-c", "status"], &[]) && !past_the_wrapper(&[], &[]));
        assert!(!past_the_wrapper(&["status"], &[("PATH", "/x")]), "a caller's own search path decides");
    }
    /// A program git starts sees the same environment, byte for byte, with and without the wrapper. A filter of the person's own (their global
    /// configuration, which `safe_env` leaves alone) is what `add` can start; an alias shows it for any other.
    #[cfg(any(target_os = "macos", windows))]
    #[tokio::test] async fn past_the_wrapper_a_filter_and_an_alias_see_the_wrappers_environment() {
        let mut real = None;
        for _ in 0..500 { real = bp_plat::realgit::find(); if real.is_some() { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await }
        let Some(real) = real else { eprintln!("the git on PATH has no wrapper: skipped"); return };
        let d = crate::plat::tmp::dir("past-wrapper"); let cwd = d.to_string_lossy().replace('\\', "/");
        assert_eq!(proc("git", &["init", "-q"], &cwd, &[]).await.code, 0);
        std::fs::write(d.join(".gitattributes"), "*.x filter=show\n").unwrap();
        let mut seen: Vec<String> = vec![];
        for direct in [false, true] {
            std::fs::write(d.join("a.x"), format!("{direct}\n")).unwrap();
            for args in [&["-c", "filter.show.clean=env > seen; cat", "add", "a.x"][..], &["-c", "alias.show-env=!env > seen", "show-env"]] {
                let mut c = if direct { let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &real.program); c.envs(real.env.iter().map(|(k, v)| (k, v))); c } else { crate::proc::tokio_cmd(crate::proc::Kind::Local, "git") };
                let o = c.args(args).current_dir(&cwd).envs(GIT_ENV).output().await.unwrap();
                assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
                let mut l: Vec<String> = std::fs::read_to_string(d.join("seen")).unwrap().lines().map(str::to_string).collect(); l.sort(); seen.push(l.join("\n"));
            }
        }
        assert_eq!(seen[0], seen[2], "a filter's"); assert_eq!(seen[1], seen[3], "an alias's");
        // and the call the hub makes takes that way (or Homebrew git on a macOS minimal PATH)
        let mac_brew = crate::settings::tools_install::mac_git_exe();
        assert_eq!(git_cmd(&["status"], &[]).as_std().get_program(), mac_brew.as_deref().unwrap_or(&real.program).as_os_str());
        assert_eq!(git_cmd(&["commit"], &[]).as_std().get_program(), mac_brew.as_deref().map(Path::as_os_str).unwrap_or("git".as_ref()));
        let _ = std::fs::remove_dir_all(&d);
    }
    fn tmp(n: &str) -> crate::plat::tmp::TempStr { crate::plat::tmp::dir_str(&format!("git-{n}")) }
    /// commit-tree and update-ref as the hub starts them (past the wrapper where there is one) and as a bare `git` in the same settings write the same
    /// repository, byte for byte, in one whose own settings ask for signing and that has hooks: no hook runs either way, `reference-transaction` too.
    #[tokio::test] async fn commits_and_refs_made_past_the_wrapper_are_the_same_bytes() {
        #[cfg(windows)] for _ in 0..500 { if bp_plat::realgit::find().is_some() { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await }
        const DATED: [(&str, &str); 6] = [("GIT_AUTHOR_NAME", "Zo\u{eb}"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "Zo\u{eb}"), ("GIT_COMMITTER_EMAIL", "t@t"), ("GIT_AUTHOR_DATE", "1700000000 +0130"), ("GIT_COMMITTER_DATE", "1700000001 +0000")];
        async fn bare(cwd: &str, args: &[&str]) -> Ran {
            let o = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git").args(args).current_dir(cwd).envs(GIT_ENV).envs(DATED).output().await.unwrap();
            Ran::told(o.status.code().unwrap_or(1), String::from_utf8_lossy(&o.stdout).into_owned(), &o.stderr)
        }
        fn files(dir: &Path, base: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() { let p = e.path(); if p.is_dir() { files(&p, base, out) } else { out.insert(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap()); } }
        }
        let mut seen = vec![];
        for direct in [true, false] {
            let d = tmp("same-bytes"); let cwd = d.replace('\\', "/"); let git = Path::new(&*d).join(".git");
            for a in [&["init", "-q", "-b", "main"][..], &["config", "core.autocrlf", "false"], &["config", "core.logAllRefUpdates", "always"], &["config", "commit.gpgSign", "true"], &["config", "tag.gpgSign", "true"], &["config", "gpg.program", "./sign.sh"]] { assert_eq!(bare(&cwd, a).await.code, 0) }
            let marks = |what: &str| format!("#!/bin/sh\necho {what} >> \"{cwd}/ran\"\nexit 1\n");
            std::fs::write(d.path().join("sign.sh"), marks("sign")).unwrap(); std::fs::create_dir_all(git.join("hooks")).unwrap();
            let hooks = ["reference-transaction", "pre-commit", "commit-msg", "post-commit", "update", "post-index-change"]; for h in hooks { std::fs::write(git.join("hooks").join(h), marks(h)).unwrap() }
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; for f in hooks.iter().map(|h| git.join("hooks").join(h)).chain([d.path().join("sign.sh")]) { std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap() } }
            let run = |a: Vec<String>| { let cwd = cwd.clone(); async move { let a: Vec<&str> = a.iter().map(String::as_str).collect(); let r = if direct { proc("git", &a, &cwd, &DATED).await } else { bare(&cwd, &a).await }; format!("{} {}", r.code, r.out) } };
            let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>(); let id = |s: &str| s.split_whitespace().nth(1).unwrap().to_string();
            std::fs::write(d.path().join("f"), "one\n").unwrap(); bare(&cwd, &["add", "f"]).await; let tree = id(&run(v(&["write-tree"])).await); let mut said = vec![];
            let c1 = run(v(&["commit-tree", "--no-gpg-sign", "-m", "subj\u{e9}ct\n\n\"quoted\" {braces} $HOME\\ end\n", &tree])).await; said.push(c1.clone()); let c1 = id(&c1);
            let c2 = run(v(&["commit-tree", "--no-gpg-sign", "-m", "two", &tree, "-p", &c1])).await; said.push(c2.clone()); let c2 = id(&c2);
            for a in [&["update-ref", "-m", "first", "HEAD", &c1][..], &["update-ref", "-m", "sna\u{fc}p", "refs/backplane/snapshots/dGg/1", &c1], &["update-ref", "--create-reflog", "-m", "d", "refs/backplane/design/main", &c1], &["update-ref", "-m", "on", "HEAD", &c2, &c1],
                // the old value is not that one: refused, and in the same words
                &["update-ref", "HEAD", &c1, &c1], &["update-ref", "refs/bad..name", &c1], &["commit-tree", "--no-gpg-sign", "-m", "x", &c1]] { said.push(run(v(a)).await) }
            assert!(!d.path().join("ran").exists(), "a hook or the signing program ran: {}", std::fs::read_to_string(d.path().join("ran")).unwrap_or_default());
            assert!(said[..6].iter().all(|s| s.starts_with("0 ")) && said[6..].iter().all(|s| !s.starts_with("0 ")), "{said:?}");
            let mut all = Default::default(); for part in ["objects", "refs", "logs"] { files(&git.join(part), &git, &mut all) } all.insert("HEAD".into(), std::fs::read(git.join("HEAD")).unwrap());
            assert!(all.len() >= 11, "{:?}", all.keys());
            // the hook is a working one: a git without the hub's settings runs it, and its refusal stops the change
            let o = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git").args(["update-ref", "refs/x", &c1]).current_dir(&cwd).envs(DATED).output().await.unwrap();
            assert!(!o.status.success() && std::fs::read_to_string(d.path().join("ran")).unwrap().contains("reference-transaction"));
            seen.push((said, all));
        }
        assert_eq!(seen[0].0, seen[1].0, "the answers"); assert_eq!(seen[0].1, seen[1].1, "objects, refs and their logs");
        #[cfg(windows)] if let Some(g) = bp_plat::realgit::find() { for a in ["commit-tree", "update-ref"] { assert_eq!(git_cmd(&[a], &DATED).as_std().get_program(), g.program.as_os_str()) } eprintln!("compared with the real git") }
    }
    async fn g(cwd: &str, a: &[&str]) -> Ran { proc("git", a, cwd, &[("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")]).await }
    /// The native index seed (index_seed, was scripts/index_seed.sh through sh): the thread's private
    /// index holds exactly what the repository's own does — its write-tree gives the same tree id —
    /// and the real index is never touched (a.txt stays unstaged, new.txt untracked).
    #[tokio::test] async fn a_lock_a_killed_hub_left_costs_no_checkpoint_and_no_revert() {
        let d = tmp("left-lock"); let d: &str = &d; g(d, &["init", "-q"]).await; g(d, &["config", "core.autocrlf", "false"]).await;
        std::fs::write(format!("{d}/a.txt"), "one\n").unwrap(); g(d, &["add", "."]).await; g(d, &["commit", "-qm", "i"]).await;
        let gd = own_git_dir(d).await.unwrap(); let idx = format!("{gd}/backplane-{}.index", b64url("th")); let lock = format!("{idx}.lock");
        checkpoint_capture(d, "th", 0).await.unwrap();
        let ours = || { let mut v: Vec<String> = std::fs::read_dir(&gd).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("backplane-") && n != "backplane-undo-lock").collect(); v.sort(); v }; // (that one stays: removed, two hubs could each hold one)
        let plain = |n: &'static str| async move { let i = format!("{d}/.git/{n}"); std::fs::copy(format!("{d}/.git/index"), &i).unwrap(); run_idx(d, &i, &["add", "-A"]).await; run_idx(d, &i, &["write-tree"]).await.out.trim().to_string() };
        // held: its owner may still be at work, so it stays, and the snapshot and the revert are made beside it
        std::fs::write(&lock, "half").unwrap(); std::fs::write(format!("{d}/a.txt"), "two!\n").unwrap(); std::fs::write(format!("{d}/new"), "n").unwrap();
        assert_eq!(snapshot(d, "th").await.unwrap(), plain("p1").await);
        assert_eq!(crate::files::snapshot::plain(checkpoint_revert(d, "th", 0).await), ""); assert_eq!(std::fs::read_to_string(format!("{d}/a.txt")).unwrap(), "one\n"); assert!(!Path::new(&format!("{d}/new")).exists());
        assert_eq!(std::fs::read_to_string(&lock).unwrap(), "half", "left to its owner"); assert_eq!(ours().len(), 2, "nothing stays beside it: {:?}", ours());
        // old: it goes, with what killed hubs left beside it; another thread's and a name that is not ours stay
        let old = || std::fs::OpenOptions::new().write(true).open(&lock).unwrap().set_modified(std::time::SystemTime::now() - LOCK_LEFT - std::time::Duration::from_secs(5)).unwrap();
        let other = format!("{gd}/backplane-{}.index.77-1", b64url("th2")); let odd = format!("{idx}.77-x");
        for f in [format!("{idx}.77-1"), format!("{idx}.77-1.lock"), other.clone(), odd.clone()] { std::fs::write(f, "x").unwrap() } old();
        std::fs::write(format!("{d}/a.txt"), "three\n").unwrap(); assert_eq!(snapshot(d, "th").await.unwrap(), plain("p2").await);
        for f in [&other, &odd] { std::fs::remove_file(f).expect("not ours to remove") } assert_eq!(ours(), vec![format!("backplane-{}.index", b64url("th"))]);
        std::fs::write(&lock, "half").unwrap(); old(); assert_eq!(crate::files::snapshot::plain(checkpoint_revert(d, "th", 0).await), ""); assert_eq!(std::fs::read_to_string(format!("{d}/a.txt")).unwrap(), "one\n"); assert!(!Path::new(&lock).exists());
        // many at once of one thread: each gets its tree, none fails on another's lock
        let want = plain("p3").await; for r in futures_util::future::join_all((0..8).map(|_| snapshot(d, "th"))).await { assert_eq!(r.unwrap(), want) }
    }
    /// A split index is read name by name. A project in a folder of the repository: the file left out of the checkout at the top (`z`) was marked as the
    /// folder's own of that name, so the checkpoint had no edit of that one, and the one at the top was taken for deleted.
    #[tokio::test] async fn a_project_in_a_folder_keeps_its_edit_beside_a_file_left_out_at_the_top() {
        let d = tmp("sub-skip"); let d: &str = &d; g(d, &["init", "-q", "-b", "main"]).await; g(d, &["config", "core.autocrlf", "false"]).await; std::fs::create_dir(format!("{d}/s")).unwrap();
        for f in ["z", "s/z"] { std::fs::write(format!("{d}/{f}"), "one\n").unwrap() } g(d, &["add", "."]).await; g(d, &["commit", "-qm", "i"]).await;
        for a in [&["update-index", "--skip-worktree", "z"][..], &["update-index", "--split-index"]] { assert_eq!(g(d, a).await.code, 0) } assert!(split_index_in(&own_git_dir(d).await.unwrap()));
        std::fs::remove_file(format!("{d}/z")).unwrap(); std::fs::write(format!("{d}/s/z"), "edited\n").unwrap(); let sub = format!("{d}/s");
        let at = checkpoint_capture(&sub, "th", 0).await.unwrap(); let has = |f: &'static str| { let at = at.trim().to_string(); async move { g(d, &["show", &format!("{at}:{f}")]).await.out } };
        assert_eq!((has("s/z").await.as_str(), has("z").await.as_str()), ("edited\n", "one\n"));
        std::fs::write(format!("{d}/s/z"), "later\n").unwrap(); assert_eq!(crate::files::snapshot::plain(checkpoint_revert(&sub, "th", 0).await), ""); assert_eq!(std::fs::read_to_string(format!("{d}/s/z")).unwrap(), "edited\n"); assert!(!Path::new(&format!("{d}/z")).exists());
    }
    #[tokio::test] async fn the_private_index_is_seeded_from_the_real_one_without_touching_it() {
        let d = tmp("seed"); g(&d, &["init", "-q"]).await; g(&d, &["config", "core.autocrlf", "false"]).await;
        std::fs::write(format!("{d}/a.txt"), "one\n").unwrap(); std::fs::write(format!("{d}/b.txt"), "two\n").unwrap();
        g(&d, &["add", "a.txt"]).await; g(&d, &["commit", "-qm", "i"]).await;
        std::fs::write(format!("{d}/a.txt"), "one changed\n").unwrap(); std::fs::write(format!("{d}/new.txt"), "n\n").unwrap();
        let gd = seq(run(&d, &["rev-parse", "--absolute-git-dir"]).await, false).unwrap();
        let idx = format!("{gd}/backplane-seed.index");
        index_seed(&d, &idx).await.unwrap();
        let priv_tree = seq(run_idx(&d, &idx, &["write-tree"]).await, false).unwrap();
        let real_tree = seq(run(&d, &["write-tree"]).await, false).unwrap();
        assert_eq!(priv_tree, real_tree, "the seeded index is the repository's own");
        // the real index never moved: a.txt's change and new.txt are not in it
        assert!(status(&d).await.contains(" M a.txt") && status(&d).await.contains("?? new.txt"), "{}", status(&d).await);
        // a repository with no index yet (nothing ever staged): no seed, an empty private index
        let d2 = tmp("seed-none"); g(&d2, &["init", "-q"]).await;
        let gd2 = seq(run(&d2, &["rev-parse", "--absolute-git-dir"]).await, false).unwrap();
        let idx2 = format!("{gd2}/backplane-seed.index");
        index_seed(&d2, &idx2).await.unwrap();
        assert!(seq(run_idx(&d2, &idx2, &["write-tree"]).await, false).unwrap() == seq(run(&d2, &["hash-object", "-t", "tree", "/dev/null"]).await, false).unwrap(), "the empty tree");
    }
    #[test] fn the_safe_environment_blanks_only_the_repositorys_own_filters_after_the_hubs_settings() {
        // what safe.sh's awk took: the local and worktree scopes' keys, from `<scope>\t<key>` lines; the global, system and command scopes stay
        let l = "local\tfilter.lfs.clean\nglobal\tfilter.lfs.smudge\nworktree\tfilter.x.process\nsystem\tfilter.y.clean\nwarning: something\n";
        assert_eq!(safe_env_of(l), [("GIT_CONFIG_KEY_5", "filter.lfs.clean"), ("GIT_CONFIG_VALUE_5", ""), ("GIT_CONFIG_KEY_6", "filter.x.process"), ("GIT_CONFIG_VALUE_6", ""), ("GIT_CONFIG_COUNT", "7")].map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!(safe_env_of(""), [("GIT_CONFIG_COUNT".to_string(), "5".to_string())], "none: the hub's five");
    }
    #[tokio::test] async fn checkpoints_diff_revert_and_status() {
        let d = tmp("cp"); g(&d, &["init", "-q"]).await; std::fs::write(format!("{d}/a.txt"), "one\n").unwrap(); g(&d, &["add", "."]).await; g(&d, &["commit", "-qm", "i"]).await;
        assert!(is_repo(&d).await.unwrap()); assert_eq!(checkpoint_count(&d, "th").await, 0);
        let c0 = checkpoint_capture(&d, "th", 0).await.unwrap(); assert_eq!(c0.len(), 40);
        assert_eq!(g(&d, &["show", "-s", "--format=%an <%ae> / %cn <%ce>", &c0]).await.out.trim(), "Backplane <backplane@localhost> / Backplane <backplane@localhost>");
        std::fs::write(format!("{d}/a.txt"), "two\n").unwrap(); std::fs::write(format!("{d}/new.txt"), "n\n").unwrap();
        let df = diff(&d, "th", "0", "-1").await; assert!(df.contains("-one") && df.contains("+two") && df.contains("new.txt"), "{df}");
        checkpoint_capture(&d, "th", 1).await.unwrap(); assert_eq!(checkpoint_count(&d, "th").await, 2);
        let d01 = diff(&d, "th", "0", "1").await; assert!(d01.contains("+two"), "{d01}"); assert_eq!(diff(&d, "th", "1", "-1").await, "");
        assert!(status(&d).await.contains("## ")); // the real index was never touched: new.txt is untracked, a.txt unstaged
        assert!(status(&d).await.contains("?? new.txt") && status(&d).await.contains(" M a.txt"));
        assert_eq!(crate::files::snapshot::plain(checkpoint_revert(&d, "th", 0).await), ""); assert_eq!(std::fs::read_to_string(format!("{d}/a.txt")).unwrap(), "one\n"); assert!(!Path::new(&format!("{d}/new.txt")).exists());
        assert!(status(&d).await.lines().count() == 1, "HEAD and index unmoved: {}", status(&d).await);
        // a missing checkpoint is an empty diff; outside a repository git's error
        assert_eq!(diff(&d, "other", "0", "-1").await, "");
        let none = tmp("nogit"); assert!(!is_repo(&none).await.unwrap()); assert!(failed(&status(&none).await));
    }
    #[test] fn checkouts_share_the_hubs_workers() {
        assert_eq!([(2, false), (3, true), (4, false), (16, false), (12, true)].map(|(c, m)| checkout_budget(c, m)), [0, 0, 4, 16, 4]);
        let two: &'static tokio::sync::Semaphore = Box::leak(Box::new(tokio::sync::Semaphore::new(checkout_budget(8, false))));
        let (a, b) = (workers_from(two), workers_from(two)); assert_eq!(a.as_ref().unwrap().arg, "checkout.workers=4"); assert!(b.is_some());
        assert!(workers_from(two).is_none(), "a third at once is git's default"); drop(a); assert!(workers_from(two).is_some(), "given back");
    }
    #[tokio::test] async fn a_new_worktree_is_written_by_several_workers_unless_the_person_chose() {
        async fn ok(d: &str, a: &[&str]) -> String { let r = g(d, a).await; assert_eq!(r.code, 0, "{a:?}: {}", r.out); r.out }
        // the real folder, which git names and `started` compares: macOS's temp folder is reached through a link
        let d = crate::plat::tmp::canonical_str("wtw"); let d: &str = &d; ok(d, &["init", "-q"]).await; let a_txt = format!("{d}/a.txt"); std::fs::write(&a_txt, "x\n").unwrap();
        // older than the index, so git never has to read it again to know it is unchanged
        std::fs::OpenOptions::new().write(true).open(&a_txt).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)).unwrap();
        ok(d, &["add", "."]).await; ok(d, &["commit", "-qm", "i"]).await;
        let adds = || started(d).into_iter().filter(|a| a.iter().any(|x| x == "add") && a.iter().any(|x| x == "worktree")).collect::<Vec<_>>();
        let several = |a: &Vec<String>| a[..2] == ["-c", "checkout.workers=4"];
        // other tests may hold the workers for a moment: one of these gets them
        let can = checkout_budget(std::thread::available_parallelism().map_or(1, |n| n.get()), cfg!(target_os = "macos")) > 0 && !spins(d);
        for i in 0..40 {
            let r = crate::commands::worktree::thread_wt(d, false, &format!("w{i}"), "", &mut None).await; assert!(Path::new(&format!("{r}/a.txt")).is_file(), "{r}");
            if !can || adds().iter().any(several) { break }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(adds().iter().any(several), can, "{:?}", adds());
        assert_ne!(g(d, &["config", "--get", "checkout.workers"]).await.code, 0, "nothing is written to a config");
        // the person's own value, and the filters to blank, in one `git config`
        ok(d, &["config", "checkout.workers", "1"]).await; ok(d, &["config", "filter.x.smudge", "tr x y"]).await;
        std::fs::write(format!("{d}/.gitattributes"), "*.txt filter=x\n").unwrap(); ok(d, &["add", ".gitattributes"]).await; ok(d, &["commit", "-qm", "f"]).await;
        assert_eq!(ok(d, &["show", "HEAD:.gitattributes"]).await, "*.txt filter=x\n", "a new worktree is due the filter");
        let (adds0, conf) = (adds().len(), |v: Vec<Vec<String>>| v.iter().filter(|a| a[0] == "config").count()); let conf0 = conf(started(d));
        let r = worktree_add(d, &["-q", "--detach", &format!("{d}/.backplane/worktrees/own"), "HEAD"]).await; assert_eq!(r.code, 0, "{}", r.out);
        assert_eq!(adds()[adds0][..2], ["worktree", "add"], "the person's value stands"); assert_eq!(conf(started(d)) - conf0, 1);
        assert_eq!(std::fs::read_to_string(format!("{d}/.backplane/worktrees/own/a.txt")).unwrap(), "x\n", "the repository's filter did not run");
    }
    /// A repository with one commit, and what another git has made of a worktree at the moment it is listed: its `commondir` still empty.
    async fn with_half_made(n: &str) -> (crate::plat::tmp::TempStr, std::path::PathBuf) {
        let d = tmp(n); g(&d, &["init", "-q", "-b", "main"]).await; std::fs::write(format!("{d}/a.txt"), "x\n").unwrap(); g(&d, &["add", "."]).await; g(&d, &["commit", "-qm", "i"]).await;
        let e = Path::new(&*d).join(".git/worktrees/other"); std::fs::create_dir_all(&e).unwrap();
        std::fs::write(e.join("locked"), "initializing").unwrap(); std::fs::write(e.join("gitdir"), format!("{d}/other/.git\n")).unwrap(); std::fs::write(e.join("commondir"), "").unwrap();
        (d, e)
    }
    fn adds(d: &str) -> usize { started(d).iter().filter(|a| a.iter().any(|x| x == "add") && a.iter().any(|x| x == "worktree")).count() }
    #[tokio::test] async fn a_worktree_another_git_is_making_only_delays_a_new_one() {
        let (d, e) = with_half_made("wthalf").await; let d: &str = &d;
        let done = { let (d, e) = (d.to_string(), e.clone()); tokio::spawn(async move { until(|| adds(&d) >= 2).await; std::fs::remove_dir_all(e).unwrap() }) };
        let w = crate::commands::worktree::thread_wt(d, false, "backplane/new", "", &mut None).await; done.await.unwrap();
        assert_eq!(std::fs::read_to_string(format!("{w}/a.txt")).expect(&w), "x\n");
        assert_eq!(run_ro(&w, &["symbolic-ref", "HEAD"]).await.out.trim(), "refs/heads/backplane/new");
        assert_ne!(run_ro(d, &["config", "--get-regexp", "^branch[.]"]).await.code, 0, "it tracks nothing");
    }
    #[tokio::test] async fn an_entry_that_stays_half_made_ends_in_gits_error() {
        let (d, _) = with_half_made("wtstuck").await; let d: &str = &d;
        let w = crate::commands::worktree::thread_wt(d, false, "backplane/new", "", &mut None).await;
        assert!(w.starts_with("error: ") && w.contains("commondir"), "{w}"); assert_eq!(adds(d), 7);
        // the same for a folder that is made again: it says so in the end and has no branch to take over
        let r = worktree_add(d, &["--detach", &format!("{d}/again"), "HEAD"]).await; assert!(r.code != 0 && !Path::new(&format!("{d}/again")).exists());
    }
    #[tokio::test] async fn a_branch_that_was_there_before_is_left_alone() {
        let (d, _e) = with_half_made("wttaken").await; let d: &str = &d;
        g(d, &["branch", "backplane/taken"]).await; std::fs::write(format!("{d}/a.txt"), "y\n").unwrap(); g(d, &["commit", "-qam", "j"]).await;
        let at = || async { run_ro(d, &["rev-parse", "backplane/taken"]).await.out }; let was = at().await;
        let w = crate::commands::worktree::thread_wt(d, false, "backplane/taken", "", &mut None).await;
        assert!(w.starts_with("error: ") && w.contains("backplane/taken") && !w.contains("commondir"), "{w}");
        assert_eq!((adds(d), at().await), (1, was), "one try, and the branch is where it was");
    }
    #[tokio::test] async fn six_worktrees_at_once_are_all_made() {
        // about 1 round in 100 failed; a prune beside them could also take a new one away
        for round in 0..60 {
            let d = tmp(&format!("wtsix{round}")); g(&d, &["init", "-q"]).await; std::fs::write(format!("{d}/a.txt"), "x\n").unwrap(); g(&d, &["add", "."]).await; g(&d, &["commit", "-qm", "i"]).await;
            let all: Vec<_> = (0..6).map(|k| { let d = d.to_string(); tokio::spawn(async move { if k % 3 == 0 { worktree_prune(&d).await; } crate::commands::worktree::thread_wt(&d, false, &format!("backplane/{k}"), "", &mut None).await }) }).collect();
            for (k, t) in all.into_iter().enumerate() { let w = t.await.unwrap(); assert!(Path::new(&format!("{w}/a.txt")).is_file(), "round {round}: {w}"); assert_eq!(run_ro(&w, &["symbolic-ref", "HEAD"]).await.out.trim(), format!("refs/heads/backplane/{k}"), "round {round}"); }
        }
    }
    #[tokio::test] async fn a_prune_waits_for_the_worktrees_being_made_and_holds_up_none() {
        let (d, e) = with_half_made("wtprune").await; let d: &str = &d;
        let l = worktrees_of(d).await; let making = l.read().await;
        let p = { let d = d.to_string(); tokio::spawn(async move { worktree_prune(&d).await }) };
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!started(d).iter().any(|a| a.iter().any(|x| x == "prune"))); drop(l.try_read().expect("another add goes on meanwhile"));
        std::fs::remove_dir_all(e).unwrap(); drop(making); assert_eq!(p.await.unwrap().code, 0);
        assert!(started(d).iter().any(|a| a.iter().any(|x| x == "prune")));
        // a linked worktree is the same repository
        let w = format!("{d}/w"); assert_eq!(worktree_add(d, &["-q", "--detach", &w, "HEAD"]).await.code, 0); assert!(std::sync::Arc::ptr_eq(&l, &worktrees_of(&w).await));
    }
    #[test] fn a_full_map_of_kept_folders_loses_the_oldest_and_not_all() {
        let now = std::time::Instant::now(); let mut m = std::collections::HashMap::new();
        let known = |i: u64| Known { dirs: Dirs { common: String::new(), top: String::new(), real_top: String::new(), git_dir: String::new(), object_format: String::new() }, depth: 0, dot: DotGit::Dir(None), real: None, at: now + std::time::Duration::from_millis(i) };
        for i in 0..20 { dirs_room(&mut m, 8); m.insert(format!("/{i}"), known(i)); assert_eq!(m.len(), 8.min(i as usize + 1)); assert!(m.contains_key(&format!("/{i}"))); }
        let mut left: Vec<_> = m.into_keys().collect(); left.sort(); assert_eq!(left, ["/12", "/13", "/14", "/15", "/16", "/17", "/18", "/19"]);
    }
    #[tokio::test] async fn a_git_started_in_a_folder_is_counted_however_the_folder_is_named() {
        let d = tmp("counted"); let d: &str = &d; let (a, b) = (format!("{d}/a"), format!("{d}/b")); for x in [&a, &b] { std::fs::create_dir(x).unwrap(); }
        g(&a, &["init", "-q"]).await; let top = run_ro(&a, &["rev-parse", "--show-toplevel"]).await.out.trim().to_string();
        let n = started(&a).len(); assert_eq!(n, 2); run_ro(&top, &["for-each-ref"]).await; // as git names it
        assert_eq!((started(&a).len(), started(&top).len(), started(&b).len()), (n + 1, n + 1, 0));
        #[cfg(unix)] { let link = format!("{d}/link"); std::os::unix::fs::symlink(&a, &link).unwrap(); assert_eq!(started(&link).len(), n + 1); run_ro(&link, &["for-each-ref"]).await; assert_eq!(started(&a).len(), n + 2); }
        #[cfg(windows)] { let (x, y) = (a.replace('/', "\\"), a.replace('\\', "/")); assert_ne!(x, y); assert_eq!((started(&x).len(), started(&y).len()), (n + 1, n + 1)); }
    }
    async fn until(f: impl Fn() -> bool) { let t = std::time::Instant::now(); while !f() { assert!(t.elapsed().as_secs() < 30); tokio::time::sleep(std::time::Duration::from_millis(5)).await } }
    #[tokio::test] async fn a_code_worktrees_design_files_are_not_taken_for_deleted() {
        assert_eq!(skip_worktree("H a.py\0S b.kicad_pcb\0S sub/c.kicad_sch\0"), ["b.kicad_pcb", "sub/c.kicad_sch"]);
        // a hardware thread's code worktree: its design files skip-worktree and gone from disk (canonical::strip_design)
        let d = tmp("wtskip"); g(&d, &["init", "-q"]).await; std::fs::write(format!("{d}/a.kicad_pcb"), "pcb\n").unwrap(); std::fs::write(format!("{d}/code.py"), "one\n").unwrap();
        g(&d, &["add", "."]).await; g(&d, &["commit", "-qm", "i"]).await;
        let wd = tmp("wtskip-w"); let w = format!("{wd}/wt"); assert_eq!(g(&d, &["worktree", "add", "-q", &w, "-b", "w"]).await.code, 0);
        g(&w, &["update-index", "--skip-worktree", "--", "a.kicad_pcb"]).await; std::fs::remove_file(format!("{w}/a.kicad_pcb")).unwrap();
        checkpoint_capture(&w, "th", 0).await.unwrap();
        std::fs::write(format!("{w}/code.py"), "two\n").unwrap();
        let df = diff(&w, "th", "0", "-1").await;
        assert!(df.contains("+two") && !df.contains("a.kicad_pcb"), "only the code changed: {df}");
        // the main checkout's snapshot (checkpoint 0 of a thread whose first turn began there) against the worktree's: the design file stays
        checkpoint_capture(&d, "th2", 0).await.unwrap(); checkpoint_capture(&w, "th2", 1).await.unwrap();
        let d01 = diff(&w, "th2", "0", "1").await; assert!(!d01.contains("deleted file") && !d01.contains("a.kicad_pcb"), "{d01}");
        assert!(g(&w, &["ls-files", "-t"]).await.out.contains("S a.kicad_pcb"), "the real index keeps its bit");
        // Revert thread in the worktree: the code goes back, the design file is not written into the worktree (it lives in the main checkout)
        assert_eq!(crate::files::snapshot::plain(checkpoint_revert(&w, "th", 0).await), "");
        assert_eq!(std::fs::read_to_string(format!("{w}/code.py")).unwrap(), "one\n");
        assert!(!Path::new(&format!("{w}/a.kicad_pcb")).exists(), "no design file appears in the code worktree");
    }
    // ---- files/idxmemo.rs: a snapshot with what the last one hashed is the one without it ----
    /// The margin a test can wait for (Windows stamps files with a clock that moves every 16 ms), and an index dated far ahead: git then trusts every entry it is given, so one given wrongly shows.
    const TEST_CLOCK: idxmemo::Clock = idxmemo::Clock { quiet: std::time::Duration::from_millis(if cfg!(windows) { 50 } else { 12 }), ahead: std::time::Duration::from_secs(100), files: 1 };
    async fn both(d: &str, th: &str) -> (Option<String>, Result<String, String>) {
        let gd = own_git_dir(d).await.unwrap(); let idx = format!("{gd}/backplane-{th}.index");
        // the plain way first: it is what the files are now, and writes only its own index
        let plain = plain_tree(d, &gd, &format!("{gd}/plain-{th}.index")).await;
        (remembered_tree(d, &gd, &idx, TEST_CLOCK).await.map(|x| x.0), plain)
    }
    async fn fresh_repo(n: &str) -> crate::plat::tmp::TempStr {
        let d = tmp(n); assert_eq!(g(&d, &["init", "-q", "-b", "main"]).await.code, 0);
        for (k, v) in [("user.name", "t"), ("user.email", "t@t"), ("commit.gpgsign", "false"), ("gc.auto", "0")] { g(&d, &["config", k, v]).await; } d
    }
    const NAP: std::time::Duration = std::time::Duration::from_millis(if cfg!(windows) { 100 } else { 30 });

    #[tokio::test] async fn a_snapshot_keeps_what_the_last_one_hashed() {
        let d = fresh_repo("memo").await; let d: &str = &d;
        std::fs::write(format!("{d}/a"), "a").unwrap(); g(d, &["add", "."]).await; g(d, &["commit", "-qm", "i"]).await;
        std::fs::create_dir(format!("{d}/u")).unwrap();
        for i in 0..300 { std::fs::write(format!("{d}/u/{i}"), vec![i as u8; 5000]).unwrap() }
        let gd = own_git_dir(d).await.unwrap(); std::thread::sleep(NAP);
        let mut taken = vec![];
        for _ in 0..3 {
            let (m, p) = both(d, "th").await; assert_eq!(m.unwrap(), p.unwrap()); std::thread::sleep(NAP);
            taken.push(idxmemo::taken(d, &gd, TEST_CLOCK));
        }
        assert!(taken.iter().all(|&n| n >= 300), "each untracked file is known after the first: {taken:?}");
        // one written again, with the same size and its old time back: only that one is read (on Windows it would not be seen: `idxmemo::TESTED`)
        let f = format!("{d}/u/7"); let old = std::fs::metadata(&f).unwrap().modified().unwrap(); std::fs::write(&f, vec![200u8; 5000]).unwrap();
        if cfg!(unix) { std::fs::OpenOptions::new().write(true).open(&f).unwrap().set_modified(old).unwrap(); }
        assert_eq!(idxmemo::taken(d, &gd, TEST_CLOCK), taken[2] - 1);
        { let (m, p) = both(d, "th").await; assert_eq!(m.unwrap(), p.unwrap()); }
        assert_eq!(g(d, &["status", "--porcelain"]).await.out, "?? u/\n", "the real index has none of it");
        // another thread of the same checkout starts with it
        std::thread::sleep(NAP); let (m, p) = both(d, "other").await; assert_eq!(m.unwrap(), p.unwrap());
    }
    #[test] fn a_failed_command_has_no_answer_only_a_reason() {
        let r = |code| Ran::told(code, " a \0b\n".into(), b"why\n");
        assert_eq!((r(0).raw(), r(0).answer(), r(0).out.as_str(), r(0).all().as_str()), (" a \0b\n", "a \0b", " a \0b\n", " a \0b\nwhy\n"));
        assert_eq!((r(1).raw(), r(1).answer(), r(1).out.as_str(), r(1).all().as_str()), ("", "", " a \0b\nwhy\n", " a \0b\nwhy\n")); assert_eq!((r(0).err, r(1).err), ("why\n".into(), "why\n".into()));
    }
    #[test] fn a_warning_is_no_part_of_a_tree_id() {
        assert_eq!(tree_id(Ran::of(0, "0274ee\nwarning: unable to access '.gitattributes'\n")), Ok("0274ee".into()));
        assert_eq!(tree_id(Ran::of(128, "fatal: a\nb")), Err("error: fatal: a\nb".into()));
    }
    /// `.gitattributes` deleted in the folder: git reads the index's copy while its entry is there, and `add -A` keeps to it for the whole run once a
    /// changed file before it in the index (`.a.txt`) made it look. The files next to it are hashed by rules that are gone at the next snapshot.
    #[tokio::test] async fn attributes_only_the_index_still_has_are_not_remembered_by() {
        for (sub, link) in [("", false), ("p/", false), ("", true)] {
            if link && !cfg!(unix) { continue }
            let d = fresh_repo("memo-attrs").await; let d: &str = &d; g(d, &["config", "core.autocrlf", "false"]).await; let gd = own_git_dir(d).await.unwrap();
            let at = |f: &str| format!("{d}/{sub}{f}"); let attrs = format!("{sub}.gitattributes"); std::fs::create_dir_all(at("")).unwrap();
            std::fs::write(at(".a.txt"), "x\r\n").unwrap(); g(d, &["add", "."]).await; std::fs::write(at(".gitattributes"), "*.txt text\n").unwrap(); g(d, &["add", &attrs]).await; g(d, &["commit", "-qm", "i"]).await;
            std::fs::write(at(".a.txt"), "x\r\ny\r\n").unwrap(); for i in 0..5 { std::fs::write(at(&format!("u{i}.txt")), format!("{i}\r\n")).unwrap() }
            let u = |t: &str| { let f = format!("{t}:{sub}u1.txt"); async move { g(d, &["cat-file", "-p", &f]).await.out } };
            let step = |what: &'static str| async move { std::thread::sleep(NAP); let mut t = String::new();
                for i in 0..2 { let (m, p) = both(d, "th").await; assert_eq!(m.as_ref(), p.as_ref().ok(), "{sub} link {link}, {what}, {i}"); t = p.unwrap(); std::thread::sleep(NAP); } t };
            let t = step("the file is there").await; assert_eq!(u(&t).await, "1\n"); assert!(idxmemo::taken(d, &gd, TEST_CLOCK) >= 6);
            std::fs::remove_file(at(".gitattributes")).unwrap(); #[cfg(unix)] { if link { std::fs::write(at("rules"), "").unwrap(); std::os::unix::fs::symlink("rules", at(".gitattributes")).unwrap(); } }
            let t = step("only the index has it").await; assert_eq!(u(&t).await, "1\n", "by the index's rules"); assert_eq!(idxmemo::taken(d, &gd, TEST_CLOCK), 0);
            g(d, &["rm", "-q", "--cached", "--", &attrs]).await;
            let t = step("gone from the index too").await; assert_eq!(u(&t).await, "1\r\n"); assert!(link || idxmemo::taken(d, &gd, TEST_CLOCK) >= 6);
            g(d, &["reset", "-q", "--", &attrs]).await;
            let t = step("back in the index only").await; assert_eq!(u(&t).await, "1\n");
            g(d, &["rm", "-q", "--cached", "--", &attrs]).await; g(d, &["commit", "-qm", "gone"]).await;
            let t = step("its deletion committed").await; assert_eq!(u(&t).await, "1\r\n");
        }
    }
    #[tokio::test] async fn a_file_changed_in_the_tick_after_it_was_read_is_seen() {
        let d = fresh_repo("memo-tick").await; let d: &str = &d; let gd = own_git_dir(d).await.unwrap();
        for i in 0..260 { std::fs::write(format!("{d}/f{i}"), "0000").unwrap() } g(d, &["add", "."]).await; g(d, &["commit", "-qm", "i"]).await;
        let f = format!("{d}/f0"); let idx = format!("{gd}/backplane-t.index");
        let rounds: u32 = std::env::var("BP_MEMO_TICKS").ok().and_then(|v| v.parse().ok()).unwrap_or(100);
        for i in 0..rounds {
            std::fs::write(&f, format!("{i:04}")).unwrap(); let at = std::fs::metadata(&f).unwrap().modified().unwrap();
            // the shipping margin: a file this new is never remembered. The index git compares with is dated ahead, as if git trusted all of it
            let c = idxmemo::Clock { ahead: std::time::Duration::from_secs(100), ..idxmemo::CLOCK };
            remembered_tree(d, &gd, &idx, c).await.unwrap();
            std::fs::write(&f, format!("{:04}", i + 5000)).unwrap(); std::fs::OpenOptions::new().write(true).open(&f).unwrap().set_modified(at).unwrap();
            let t = remembered_tree(d, &gd, &idx, c).await.unwrap().0;
            assert_eq!(run_ro(d, &["cat-file", "-p", &format!("{t}:f0")]).await.out, format!("{:04}", i + 5000), "round {i}");
        }
    }
    #[tokio::test] async fn a_kept_index_would_be_wrong_here() {
        let step = |d: &str| { let d = d.to_string(); async move { std::thread::sleep(NAP); let (m, p) = both(&d, "k").await; assert_eq!(m, p.ok()); } };
        let filler = |d: &str| for i in 0..260 { std::fs::write(format!("{d}/z{i}"), "z").unwrap() };
        let w = |d: &str, f: &str, s: &str| std::fs::write(format!("{d}/{f}"), s).unwrap();
        // untracked, later ignored; and ignored by the repository's own exclude file
        let d = fresh_repo("k1").await; filler(&d); w(&d, "u.log", "x"); for _ in 0..3 { step(&d).await } w(&d, ".gitignore", "*.log\n"); step(&d).await; w(&d, ".git/info/exclude", "z1*\n"); step(&d).await;
        // tracked but ignored: deleted, then made again
        let d = fresh_repo("k2").await; filler(&d); w(&d, "t.o", "1"); g(&d, &["add", "t.o"]).await; g(&d, &["commit", "-qm", "i"]).await; w(&d, ".gitignore", "*.o\n");
        step(&d).await; step(&d).await; std::fs::remove_file(format!("{d}/t.o")).unwrap(); step(&d).await; step(&d).await; w(&d, "t.o", "2"); step(&d).await;
        // an untracked folder becomes a repository; attributes and config that change what is stored
        let d = fresh_repo("k3").await; filler(&d); std::fs::create_dir_all(format!("{d}/n/m")).unwrap(); w(&d, "n/m/x", "1"); w(&d, "c.txt", "a\r\nb\r\n"); step(&d).await; step(&d).await;
        w(&d, "n/m/.gitattributes", "x text\n"); w(&d, "n/m/x", "1\r\n"); step(&d).await; step(&d).await; w(&d, ".gitattributes", "*.txt text\n"); step(&d).await; step(&d).await; std::fs::remove_file(format!("{d}/.gitattributes")).unwrap(); step(&d).await;
        g(&d, &["config", "core.autocrlf", "input"]).await; step(&d).await; step(&d).await; g(&d, &["config", "core.autocrlf", "false"]).await; step(&d).await;
        g(&format!("{d}/n"), &["init", "-q"]).await; g(&format!("{d}/n"), &["add", "-A"]).await; g(&format!("{d}/n"), &["commit", "-qm", "n"]).await; step(&d).await; step(&d).await;
    }
    #[tokio::test] async fn a_file_is_known_only_once_it_was_left_alone() {
        let d = fresh_repo("memo-quiet").await; let d: &str = &d; let gd = own_git_dir(d).await.unwrap(); let idx = format!("{gd}/backplane-q.index");
        for i in 0..300 { std::fs::write(format!("{d}/u{i}"), "x").unwrap() }
        for _ in 0..2 { remembered_tree(d, &gd, &idx, idxmemo::CLOCK).await.unwrap(); assert_eq!(idxmemo::taken(d, &gd, idxmemo::CLOCK), 0, "written just before git read them") }
        std::thread::sleep(idxmemo::CLOCK.quiet + NAP); remembered_tree(d, &gd, &idx, idxmemo::CLOCK).await.unwrap();
        assert_eq!(idxmemo::taken(d, &gd, idxmemo::CLOCK), 300);
    }
    #[tokio::test] async fn another_entry_in_the_real_index_asks_git_again() {
        // git keeps a file's CRLF where the index has it with CRLF, else stores LF: what a file is stored as depends on the real index's entry
        let d = fresh_repo("memo-base").await; let d: &str = &d; let gd = own_git_dir(d).await.unwrap(); g(d, &["config", "core.autocrlf", "input"]).await;
        for i in 0..260 { std::fs::write(format!("{d}/z{i}"), "z").unwrap() }
        let blob = |t: &'static str| async move { std::fs::write(format!("{d}/.git/x"), t).unwrap(); g(d, &["hash-object", "-w", "--no-filters", ".git/x"]).await.out.trim().to_string() };
        let (lf, crlf) = (blob("a\nb\n").await, blob("a\r\nb\r\nc\r\n").await); std::fs::write(format!("{d}/f.txt"), "a\r\nb\r\n").unwrap();
        let mut trees = vec![];
        for base in [&lf, &crlf, &lf] {
            assert_eq!(g(d, &["update-index", "--add", "--cacheinfo", &format!("100644,{base},f.txt")]).await.code, 0); std::thread::sleep(NAP);
            for _ in 0..2 { let (m, p) = both(d, "b").await; assert_eq!(m, p.clone().ok()); trees.push(p.unwrap()); std::thread::sleep(NAP); }
            assert!(idxmemo::taken(d, &gd, TEST_CLOCK) >= 260);
        }
        assert_ne!(trees[0], trees[2], "the two bases do differ");
    }
    #[tokio::test] async fn a_wrong_remembered_entry_is_caught_and_switches_the_memory_off() {
        let d = fresh_repo("memo-wrong").await; let d: &str = &d; let gd = own_git_dir(d).await.unwrap(); let idx = format!("{gd}/backplane-{}.index", b64url("th"));
        for i in 0..300 { std::fs::write(format!("{d}/u{i}"), format!("{i:04}")).unwrap() }
        let next = || async { std::thread::sleep(NAP); remembered_tree(d, &gd, &idx, TEST_CLOCK).await.unwrap() };
        next().await; let (tree, taken) = next().await; assert!(taken >= 300, "{taken}"); let yes = || true;
        let left = || std::fs::read_dir(&gd).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("backplane-")).count();
        assert_eq!(same_tree(d, &gd, &idx, &tree, TEST_CLOCK, &yes).await, Some(true)); assert_eq!(left(), 1, "the check leaves nothing");
        // a file changed after the snapshot is no fault of the memory
        std::fs::write(format!("{d}/u7"), "new!").unwrap(); assert_eq!(same_tree(d, &gd, &idx, &tree, TEST_CLOCK, &yes).await, Some(true));
        // the next turn has begun: given up
        assert_eq!(same_tree(d, &gd, &idx, &tree, TEST_CLOCK, &|| false).await, None);
        next().await; std::thread::sleep(NAP); idxmemo::spoil(&gd, "u5", "u6"); let (bad, _) = next().await;
        let u5 = g(d, &["cat-file", "-p", &format!("{bad}:u5")]).await; assert_eq!(u5.out, "0006", "the wrong entry got into the snapshot, or this test proves nothing");
        let same = same_tree(d, &gd, &idx, &bad, TEST_CLOCK, &yes).await; assert_eq!(same, Some(false)); assert_eq!(left(), 1);
        assert!(idxmemo::on()); looked(&gd, same); assert!(!idxmemo::on(), "off until the hub restarts");
        let t = snapshot(d, "th").await.unwrap(); assert_eq!(g(d, &["cat-file", "-p", &format!("{t}:u5")]).await.out, "0005"); assert_eq!(idxmemo::taken(d, &gd, TEST_CLOCK), 0);
    }
    #[test] fn the_memory_is_on_by_itself_only_where_it_was_tested() {
        assert_eq!(idxmemo::TESTED, cfg!(any(target_os = "linux", target_os = "macos")));
        for tested in [true, false] {
            assert_eq!((idxmemo::wanted(None, tested), idxmemo::wanted(Some(""), tested)), (tested, tested));
            for v in ["on", "1", "true"] { assert!(idxmemo::wanted(Some(v), tested)) } for v in ["off", "0", "false"] { assert!(!idxmemo::wanted(Some(v), tested)) }
        }
    }
    #[test] fn the_first_snapshots_are_checked_and_then_one_in_fifty() {
        let gd = "/memo-due"; let due: Vec<u64> = (1..=200).filter(|_| idxmemo::due(gd)).collect(); assert_eq!(due.len(), 3 + 20, "none got to the end: one in ten");
        let gd = "/memo-due-2"; let due: Vec<u64> = (1..=200).filter(|_| { let d = idxmemo::due(gd); if d { idxmemo::checked(gd) } d }).collect(); assert_eq!(due, [1, 2, 3, 50, 100, 150, 200]);
    }
    #[tokio::test] async fn a_broken_index_or_a_left_lock_costs_the_turn_nothing() {
        let d = fresh_repo("memo-broken").await; let d: &str = &d; let gd = own_git_dir(d).await.unwrap(); let idx = format!("{gd}/backplane-{}.index", b64url("th"));
        for i in 0..300 { std::fs::write(format!("{d}/u{i}"), "x").unwrap() }
        let want = snapshot(d, "th").await.unwrap();
        for bad in [&b""[..], b"DIRC", b"DIRC\0\0\0\x02\0\0\x01\x2c garbage that is no index at all, long enough"] { std::fs::write(&idx, bad).unwrap(); assert_eq!(snapshot(d, "th").await.unwrap(), want); }
        let half = std::fs::read(&idx).unwrap(); std::fs::write(&idx, &half[..half.len() / 2]).unwrap(); assert_eq!(snapshot(d, "th").await.unwrap(), want);
        std::fs::write(format!("{idx}.lock"), "half").unwrap(); assert_eq!(snapshot(d, "th").await.unwrap(), want, "beside a lock that is held");
        assert!(Path::new(&format!("{idx}.lock")).exists(), "which is left to its owner");
        // what hubs killed beside it left goes with it; nothing else does
        let other = format!("{gd}/backplane-{}.index.77-1", b64url("th2")); for f in [format!("{idx}.77-1"), format!("{idx}.77-1.lock"), format!("{idx}.seed"), other.clone()] { std::fs::write(f, "x").unwrap() }
        std::fs::OpenOptions::new().write(true).open(format!("{idx}.lock")).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600)).unwrap();
        assert_eq!(snapshot(d, "th").await.unwrap(), want); assert!(!Path::new(&format!("{idx}.lock")).exists(), "an old one goes"); std::fs::remove_file(&other).expect("another thread's is not touched");
        // a hashed blob git has thrown away since
        for e in std::fs::read_dir(format!("{gd}/objects")).unwrap().flatten() { if e.file_name().len() == 2 { std::fs::remove_dir_all(e.path()).unwrap() } }
        assert_eq!(snapshot(d, "th").await.unwrap(), want); assert_eq!(g(d, &["cat-file", "-e", &format!("{want}:u5")]).await.code, 0);
        let left: Vec<String> = std::fs::read_dir(&gd).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("backplane-")).collect();
        assert_eq!(left, vec![format!("backplane-{}.index", b64url("th"))], "one index, as before");
        // many at once, some of them the same thread, with the person's own git beside them
        let git = async { for i in 0..12 { g(d, &["add", &format!("u{i}")]).await; g(d, &["status"]).await; } };
        let snaps = futures_util::future::join_all((0..16).map(|i| async move { snapshot(d, ["th", "a", "b"][i % 3]).await }));
        for t in tokio::join!(git, snaps).1 { assert_eq!(t.unwrap(), want) }
        assert_eq!(run_ro(d, &["diff", "--cached", "--name-only"]).await.code, 0); assert_eq!(run_ro(d, &["ls-files"]).await.out.lines().count(), 12, "the real index has what the person added");
    }
    /// Several hundred random steps of an agent and a person at work; after each the remembered way and the plain way give one tree.
    #[tokio::test] async fn random_work_gives_the_same_trees() {
        let seeds: u64 = std::env::var("BP_MEMO_SEEDS").ok().and_then(|v| v.parse().ok()).unwrap_or(1); let steps: usize = std::env::var("BP_MEMO_STEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(150);
        let first: u64 = std::env::var("BP_MEMO_FIRST").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let mut used = 0usize; let mut errors = 0usize; let mut same = 0usize; let mut left = 0usize;
        for seed in first..first + seeds {
            let d = fresh_repo("memo-rand").await; let d: &str = &d; let gd = own_git_dir(d).await.unwrap();
            let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1; let mut r = move |n: usize| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x % n as u64) as usize };
            for i in 0..270 { std::fs::create_dir_all(format!("{d}/k{}", i % 9)).unwrap(); std::fs::write(format!("{d}/k{}/{i}", i % 9), format!("{i}\n")).unwrap() }
            let sub = fresh_repo("memo-sub").await; std::fs::write(format!("{sub}/s"), "s").unwrap(); g(&sub, &["add", "."]).await; g(&sub, &["commit", "-qm", "s"]).await;
            g(d, &["add", "k0", "k1", "k2", "k3"]).await; g(d, &["commit", "-qm", "0"]).await; let mut log: Vec<String> = vec![];
            let names = ["a", "b.txt", "c.log", "p/a", "p/b.txt", "p/q/c.log", "p/q/d", "k1/1", "k1/10", "k5/5", "k5/14", "k2", "A", "p", "s.sh", "\u{e9}.txt", "sp ace", ".a.txt", "p/.a.txt"];
            for step in 0..steps {
                let f = names[r(names.len())]; let p = format!("{d}/{f}"); let is_dir = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir());
                let text = ["1\n", "2\n", "a\r\nb\r\n", "a\nb\n", "", "$Id$\n"][r(6)]; let k = r(41);
                match k {
                    0..=7 => if !is_dir { let _ = Path::new(&p).parent().map(std::fs::create_dir_all); let _ = std::fs::write(&p, text); },
                    8..=9 => { let _ = std::fs::remove_file(&p); }
                    10 => { let _ = std::fs::rename(&p, format!("{d}/{}", names[r(names.len())])); }
                    #[cfg(unix)] 11 => { use std::os::unix::fs::PermissionsExt; if !is_dir { let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode([0o644, 0o755][r(2)])); } }
                    #[cfg(unix)] 12 => { let _ = std::fs::remove_file(&p); let _ = std::os::unix::fs::symlink(["a", "p", "nowhere"][r(3)], &p); }
                    #[cfg(not(unix))] 11 => { g(d, &["update-index", ["--chmod=+x", "--chmod=-x"][r(2)], "--", f]).await; }
                    #[cfg(not(unix))] 12 => { let _ = std::fs::remove_file(&p); let _ = std::fs::write(&p, ["a", "p", "nowhere"][r(3)]); }
                    13 => { let _ = std::fs::remove_file(&p); let _ = std::fs::remove_dir_all(&p); let _ = std::fs::create_dir_all(&p); let _ = std::fs::write(format!("{p}/in"), text); }
                    14 => { let _ = std::fs::remove_dir_all(&p); let _ = std::fs::write(&p, text); }
                    15..=16 => { let _ = std::fs::write(format!("{d}/{}", [".gitignore", "p/.gitignore", ".git/info/exclude"][r(3)]), ["*.log\n", "p\n", "", "k5/\n!k5/5\n", "b.txt\n"][r(5)]); }
                    17..=18 => { let _ = std::fs::write(format!("{d}/{}", [".gitattributes", "p/.gitattributes", "k5/.gitattributes", ".git/info/attributes"][r(4)]), ["* text\n", "*.txt eol=crlf\n", "", "* ident\n", "* -text\n"][r(5)]); }
                    19 => { g(d, &["config", "core.autocrlf", ["true", "input", "false"][r(3)]]).await; }
                    20 => { g(d, &["config", "core.filemode", ["true", "false"][r(2)]]).await; }
                    21..=22 => { g(d, &["add", "--", f]).await; }
                    23 => { g(d, &["add", ["-A", "-N"][r(2)], "."]).await; }
                    24 => { g(d, &["reset", "-q", ["--mixed", "--hard"][r(2)]]).await; }
                    25..=26 => { g(d, &["commit", "-qam", "c"]).await; }
                    27 => { g(d, &["checkout", "-q", "-B", ["x", "y"][r(2)]]).await; }
                    28 => { g(d, &["checkout", "-q", ["x", "y", "main"][r(3)]]).await; }
                    29 => { g(d, &["stash", ["push", "pop"][r(2)]]).await; }
                    30 => { g(d, &[["rebase", "merge"][r(2)], ["x", "y", "main"][r(3)]]).await; if r(2) == 0 { g(d, &["rebase", "--abort"]).await; g(d, &["merge", "--abort"]).await; } }
                    31 => { g(d, &["update-index", ["--skip-worktree", "--no-skip-worktree", "--assume-unchanged", "--no-assume-unchanged"][r(4)], "--", ["k1/1", "k1/10", "k2/2"][r(3)]]).await; }
                    32 => { g(d, &["rm", "-q", "--cached", "-r", "--", f]).await; }
                    33 => { g(d, &["config", ["core.untrackedCache", "core.fsmonitor"][r(2)], ["true", "false"][r(2)]]).await; g(d, &["status"]).await; }
                    34 => { if r(3) == 0 { g(d, &["update-index", ["--split-index", "--no-split-index"][r(2)]]).await; } g(d, &["update-index", "--index-version", ["2", "3", "4"][r(3)]]).await; }
                    35 => { let n = format!("{d}/k{}", 6 + r(2)); if Path::new(&format!("{n}/.git")).exists() { let _ = std::fs::remove_dir_all(format!("{n}/.git")); } else { g(&n, &["init", "-q"]).await; g(&n, &["add", "-A"]).await; g(&n, &["commit", "-qm", "n"]).await; } }
                    36 => { g(d, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", &sub, "sub"]).await; let _ = std::fs::write(format!("{d}/sub/s"), text); }
                    // an attributes file gone from the folder, the index or both, and back: git falls back from the one to the other
                    37..=39 => { let a = [".gitattributes", "p/.gitattributes", "k5/.gitattributes"][r(3)]; match r(6) { 0..=1 => { let _ = std::fs::remove_file(format!("{d}/{a}")); }
                        2 => { g(d, &["rm", "-q", "--cached", "--", a]).await; } 3 => { g(d, &["reset", "-q", "--", a]).await; } 4 => { g(d, &["add", "--", a]).await; } _ => { g(d, &["commit", "-qm", "attrs", "--", a]).await; } } }
                    _ => { if r(2) == 0 { g(d, &["sparse-checkout", "set", "k1", "p"]).await; } else { g(d, &["sparse-checkout", "disable"]).await; } }
                }
                log.push(format!("{k}:{f}")); if r(3) > 0 { std::thread::sleep(NAP); }
                if split_index_in(&gd) { continue }
                used += idxmemo::taken(d, &gd, TEST_CLOCK);
                let before = std::fs::read(format!("{gd}/index")).ok();
                let (m, p) = both(d, ["th", "tw"][r(2)]).await;
                assert_eq!(std::fs::read(format!("{gd}/index")).ok(), before, "the real index is not touched");
                match (m, p) { (Some(m), Ok(p)) => { same += 1; assert_eq!(m, p, "seed {seed} step {step}: {:?}", &log[log.len().saturating_sub(12)..]) } (_, Err(_)) => { errors += 1;
                    // out of what git add refuses, or the rest of the run compares nothing
                    g(d, &["sparse-checkout", "disable"]).await; g(d, &["config", "--unset", "core.sparseCheckout"]).await;
                    for n in ["k6", "k7", "sub"] { let _ = std::fs::remove_dir_all(format!("{d}/{n}/.git")); let _ = std::fs::remove_file(format!("{d}/{n}/.git")); } g(d, &["rm", "-rq", "--cached", "sub", "k6", "k7"]).await; } (None, Ok(_)) => left += 1 }
            }
        }
        eprintln!("same tree: {same} steps, entries taken over: {used}, left to the plain way: {left}, the plain way failed: {errors}"); if same >= 40 { assert!(used > 300, "{used} entries taken over in {same} compared snapshots") } // few compared (git add refused the rest): the count says nothing
    }
    #[tokio::test] async fn a_private_index_gets_every_skip_worktree_bit_in_one_git() {
        // sha256: the index is listed and rebuilt, not copied
        let d = tmp("seed"); let d: &str = &d; if g(d, &["init", "-q", "--object-format=sha256"]).await.code != 0 { return }
        for i in 0..450 { std::fs::write(format!("{d}/f {i}.kicad_mod"), "x").unwrap() } std::fs::write(format!("{d}/a.py"), "x").unwrap();
        g(d, &["add", "."]).await; let all: Vec<String> = (0..450).map(|i| format!("f {i}.kicad_mod")).collect();
        let mut a = vec!["update-index", "--skip-worktree", "--"]; a.extend(all.iter().map(String::as_str)); assert_eq!(g(d, &a).await.code, 0);
        let out = tmp("seed-i"); let idx = format!("{out}/index"); let bits = |d: String| d.split('\0').filter(|e| e.starts_with("S ")).count();
        let n0 = started(d).len(); seed_in(d, &format!("{d}/.git"), &idx).await.unwrap();
        assert_eq!(started(d)[n0..].iter().filter(|a| a.iter().any(|x| x == "--skip-worktree")).count(), 1);
        let (real, private) = (run_ro(d, &["ls-files", "-t", "-s", "-z"]).await.out, run_ro_env(d, &["ls-files", "-t", "-s", "-z"], &[("GIT_INDEX_FILE", &idx)]).await.out);
        assert_eq!(private, real); assert_eq!(bits(private), 450);
    }
    #[tokio::test] async fn stacked_actions_against_a_local_bare_remote() {
        let d = tmp("act"); let bare = tmp("bare"); g(&bare, &["init", "-q", "--bare"]).await; g(&d, &["init", "-q", "-b", "work"]).await;
        g(&d, &["config", "user.name", "t"]).await; g(&d, &["config", "user.email", "t@t"]).await;
        g(&d, &["remote", "add", "origin", &bare]).await; std::fs::write(format!("{d}/a.txt"), "1\n").unwrap();
        let r = act(&d, "commit_push", "first", "", "").await; let l: Vec<&str> = r.lines().collect();
        assert!(l[0].starts_with("commit: ") && l[0].ends_with(" first"), "{r}"); assert_eq!(l[1], "push: work -> origin/work", "{r}");
        assert!(g(&bare, &["rev-parse", "work"]).await.out.trim().len() == 40);
        assert_eq!(act(&d, "commit", "", "", "").await, "commit: nothing to commit");
        std::fs::write(format!("{d}/a.txt"), "2\n").unwrap(); let r = act(&d, "commit_push", "second", "", "").await; assert!(r.lines().nth(1).unwrap() == "push: work", "{r}"); // upstream now set
        assert_eq!(g(&bare, &["log", "-1", "--format=%s", "work"]).await.out.trim(), "second");
        assert!(act(&d, "nope", "", "", "").await.starts_with("error: unknown action"));
        // a failing push ends the stack with the step named; a detached HEAD is refused
        g(&d, &["remote", "set-url", "origin", "/nonexistent/remote.git"]).await; std::fs::write(format!("{d}/a.txt"), "3\n").unwrap();
        let r = act(&d, "commit_push", "third", "", "").await; assert!(r.lines().nth(1).unwrap().starts_with("error: push: "), "{r}");
        g(&d, &["checkout", "-q", "--detach"]).await; assert_eq!(act(&d, "push", "", "", "").await, "error: push: detached HEAD");
        // the pull request goes through gh: a stand-in on PATH answers
        let fake = tmp("fakegh"); crate::plat::tmp::exe(&format!("{fake}/gh"), "#!/bin/sh\necho creating\necho https://example.invalid/pr/7\n");
        g(&d, &["checkout", "-q", "work"]).await;
        let old_path = std::env::var_os("PATH");
        let mut paths = vec![fake.path().to_path_buf()];
        if let Some(ref old) = old_path { paths.extend(std::env::split_paths(old)); }
        let path = std::env::join_paths(paths).unwrap();
        let o = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["files::git::tests::stacked_actions_pr_probe", "--exact", "--nocapture", "--test-threads=1"])
            .env("BP_STACKED_PR_DIR", d.as_str())
            .env("PATH", &path)
            .env_remove("BACKPLANE_COPY")
            .output()
            .unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("stacked_actions_pr_probe ... ok"), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
    /// A server on this machine: `f` gets each request's first line and its connection.
    fn server(f: impl Fn(&str, &mut std::net::TcpStream) + Send + Sync + 'static) -> String {
        use std::io::{BufRead, BufReader};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let at = format!("http://127.0.0.1:{}/r", l.local_addr().unwrap().port()); let f = std::sync::Arc::new(f);
        std::thread::spawn(move || for c in l.incoming().flatten() {
            let f = f.clone();
            std::thread::spawn(move || { let mut c = c; let mut r = BufReader::new(c.try_clone().unwrap()); let mut first = String::new(); let _ = r.read_line(&mut first);
                let mut l = String::new(); while r.read_line(&mut l).is_ok_and(|n| n > 2) { l.clear() } f(&first, &mut c) });
        });
        at
    }
    async fn repo_at(name: &str, origin: &str) -> crate::plat::tmp::TempStr {
        let d = tmp(name); g(&d, &["init", "-q", "-b", "main"]).await; std::fs::write(format!("{d}/a"), "a").unwrap();
        g(&d, &["add", "-A"]).await; g(&d, &["commit", "-qm", "i"]).await; g(&d, &["remote", "add", "origin", origin]).await; d
    }
    /// A push to a server that takes the connection and says nothing ends, and the person reads that nothing is lost.
    #[tokio::test] async fn a_push_ends_when_the_server_says_nothing() {
        let at = server(|_, _| std::thread::sleep(std::time::Duration::from_secs(60)));
        let d = repo_at("idlehang", &at).await; let t = std::time::Instant::now();
        let r = act(&d, "push", "", "", "").await;
        assert_eq!(r, "error: push: The server stopped answering, so git stopped waiting. Nothing is lost: your commits are still in this project. Try again when the connection works.");
        assert!(t.elapsed().as_secs() < 40, "{:?}", t.elapsed());
    }
    /// One that is slow but sends a byte now and then is waited for, longer than a connection may stand still. A machine that itself stands still for
    /// that long ends one try, so one of five must come through.
    #[tokio::test] async fn a_slow_server_that_moves_is_waited_for() {
        use std::io::Write;
        let at = server(|first, c| {
            let body = format!("{}\trefs/heads/main\n", "a".repeat(40));
            if !first.contains("/info/refs") { let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"); return }
            let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
            for b in body.bytes() { std::thread::sleep(std::time::Duration::from_millis(130)); if c.write_all(&[b]).is_err() { return } }
        });
        let d = repo_at("idleslow", &at).await; let mut ended = vec![];
        for _ in 0..5 {
            let t = std::time::Instant::now(); let r = push(&d, &["ls-remote", "origin"]).await;
            if r.code != 0 { ended.push((t.elapsed(), r.out)); continue }
            assert!(r.out.contains("refs/heads/main"), "{}", r.out);
            assert!(t.elapsed().as_secs() >= 2 * SILENT_S as u64, "{:?}", t.elapsed());
            return
        }
        panic!("every try was ended: {ended:?}");
    }
    /// One that asks for a password is refused at once in git's own words, as before.
    #[tokio::test] async fn a_password_is_not_waited_for() {
        use std::io::Write;
        let at = server(|_, c| { let _ = c.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"); });
        let d = repo_at("idlepass", &at).await; g(&d, &["config", "credential.helper", ""]).await;
        let mut r = String::new();
        for _ in 0..5 { r = act(&d, "push", "", "", "").await; if !r.contains("Nothing is lost") { break } } // as above: a machine that stood still
        assert!(r.starts_with("error: push: ") && r.contains("Username") && !r.contains("Nothing is lost"), "{r}");
    }
    #[tokio::test] async fn what_the_person_set_for_a_slow_server_stays() {
        let d = repo_at("idleown", "http://127.0.0.1:1/r").await;
        let http = |e: Vec<(&str, String)>| e.iter().any(|(k, _)| k.starts_with("GIT_HTTP"));
        assert!(http(idle_env(&d, None).await));
        for key in ["http.lowSpeedLimit", "http.lowSpeedTime", "http.https://example.invalid/.lowSpeedTime"] {
            g(&d, &["config", key, "900"]).await; assert!(!http(idle_env(&d, None).await), "{key}"); g(&d, &["config", "--unset", key]).await;
        }
        let ssh = |e: Vec<(&str, String)>| e.into_iter().find(|(k, _)| *k == "GIT_SSH_COMMAND").map(|(_, v)| v);
        g(&d, &["config", "core.sshCommand", "ssh -i '/k/my key'"]).await;
        assert!(ssh(idle_env(&d, None).await).unwrap().contains("ssh -i '/k/my key' $o \"$@\""));
        // a program that is not plainly OpenSSH may not know its options
        for c in ["plink -batch", "/opt/bin/my-ssh-wrapper"] { g(&d, &["config", "core.sshCommand", c]).await; assert_eq!(ssh(idle_env(&d, None).await), None, "{c}"); }
        g(&d, &["config", "core.sshCommand", "ssh"]).await; g(&d, &["config", "ssh.variant", "simple"]).await; assert_eq!(ssh(idle_env(&d, None).await), None);
        // their environment, which git puts before the configuration
        g(&d, &["config", "--unset", "ssh.variant"]).await; g(&d, &["config", "core.sshCommand", "ssh -i conf"]).await;
        let with = |k: &'static str, v: &'static str| idle_env_in(&d, None, move |x| (x == k).then(|| v.to_string()));
        for k in ["GIT_HTTP_LOW_SPEED_LIMIT", "GIT_HTTP_LOW_SPEED_TIME"] { assert!(!http(with(k, "9").await), "{k}"); }
        let own = ssh(with("GIT_SSH_COMMAND", "ssh -i env").await).unwrap(); assert!(own.contains("ssh -i env $o") && !own.contains("conf"), "{own}");
        assert_eq!(ssh(with("GIT_SSH_COMMAND", "my-wrapper").await), None); assert_eq!(ssh(with("GIT_SSH_VARIANT", "plink").await), None);
        g(&d, &["config", "--unset", "core.sshCommand"]).await; assert_eq!(ssh(with("GIT_SSH", "/opt/bin/x").await), None);
    }
    /// ssh is given only what its owner has not set for that host, after their own options, and a push through it works.
    #[cfg(unix)] #[tokio::test] async fn ssh_gets_only_what_is_not_set() {
        let up = tmp("idlebare"); g(&up, &["init", "-q", "--bare", "-b", "main"]).await;
        let d = repo_at("idlessh", &format!("ssh://host.invalid{up}")).await; let bin = tmp("idlebin"); let ssh = format!("{bin}/ssh");
        g(&d, &["config", "core.sshCommand", &format!("'{ssh}' -i mine")]).await;
        for (said, added) in [("connecttimeout none\nserveraliveinterval 0", "-o ConnectTimeout=1 -o ServerAliveInterval=1 "), ("connecttimeout none\nserveraliveinterval 7", "-o ConnectTimeout=1 "), ("connecttimeout 9\nserveraliveinterval 0", "-o ServerAliveInterval=1 "), ("connecttimeout 9\nserveraliveinterval 7", "")] {
            crate::plat::tmp::exe(&ssh, format!("#!/bin/sh\ncase \" $* \" in *' -G '*) printf '{said}\\n'; exit 0;; esac\necho \"$*\" > '{bin}/args'\nfor a in \"$@\"; do c=$a; done\nexec sh -c \"$c\"\n"));
            let r = push(&d, &["push", "origin", "main"]).await; assert_eq!(r.code, 0, "{}", r.out);
            let args = std::fs::read_to_string(format!("{bin}/args")).unwrap(); let want = format!("-i mine {added}");
            assert!(args.starts_with(&want) && !args[want.len()..].contains("ConnectTimeout") && !args[want.len()..].contains("ServerAlive"), "{said:?}: {args}");
        }
    }
    #[test] fn only_a_server_that_did_not_answer_is_put_in_plain_words() {
        for (out, plain) in [("error: RPC failed; curl 28 Operation too slow. Less than 1 bytes/sec transferred the last 60 seconds\nfatal: the remote end hung up unexpectedly", "stopped answering"),
            ("Timeout, server example.com not responding.\r\nfatal: Could not read from remote repository.", "stopped answering"),
            ("ssh: connect to host example.com port 22: Connection timed out\nfatal: Could not read from remote repository.", "could not be reached")] { assert!(no_answer(out).is_some_and(|s| s.contains(plain)), "{out}") }
        for out in ["! [rejected] main -> main (fetch first)", "remote: error: hook timed out", "git@example.com: Permission denied (publickey).", ""] { assert_eq!(no_answer(out), None, "{out}") }
    }
    #[test] fn a_pull_request_that_is_open_already_is_the_answer_and_no_failure() {
        assert_eq!(open_already("a pull request for branch \"fix/a\" into branch \"main\" already exists:\nhttps://example.invalid/o/r/pull/7\n"), Some("https://example.invalid/o/r/pull/7"));
        for no in ["", "pull request create failed: GraphQL: No commits between main and fix/a (createPullRequest)", "a pull request for branch \"x\" into branch \"main\" already exists:", "error: label already exists: https://example.invalid/o/r/pull/7"] { assert_eq!(open_already(no), None, "{no}") }
    }
    #[tokio::test] async fn stacked_actions_pr_probe() {
        let Ok(d) = std::env::var("BP_STACKED_PR_DIR") else { return };
        assert_eq!(act(&d, "create_pr", "", "", "").await, "pr: https://example.invalid/pr/7");
    }
    /// One step of a thread at a time, the script's too, also when nobody waits for it any more.
    #[cfg(unix)] #[tokio::test] async fn a_step_keeps_its_turn_until_its_script_has_ended() {
        use std::time::Duration;
        let d = tmp("turn"); let home = tmp("turnhome"); let reg = format!("{home}/history.trusted"); let write = |t: &str| std::fs::write(format!("{d}/b.kicad_pcb"), t).unwrap();
        // no git repository: the script's
        write("1"); assert!(step_capture(&d, "turn-t", &reg).await.contains("b.kicad_pcb"));
        let turn = || super::super::stepcap::turn(&b64url("turn-t"));
        let steps = || { let o = std::process::Command::new("git").args([&format!("--git-dir={d}/.backplane/history.git"), "rev-list", "--count", &format!("refs/backplane/checkpoints/{}/steps", b64url("turn-t"))]).output().unwrap(); String::from_utf8(o.stdout).unwrap().trim().to_string() };
        assert_eq!(steps(), "1");
        // another step's turn: this one does not start
        let held = turn().lock_owned().await; write("2"); let (d2, r2) = (d.to_string(), reg.clone());
        let second = tokio::spawn(async move { step_capture(&d2, "turn-t", &r2).await });
        tokio::time::sleep(Duration::from_millis(700)).await; assert!(!second.is_finished()); assert_eq!(steps(), "1");
        drop(held); assert!(second.await.unwrap().contains("b.kicad_pcb")); assert_eq!(steps(), "2");
        // the script waits at a lock of a process that runs; its caller goes away
        let lock = std::path::PathBuf::from(format!("{d}/.backplane/history.git/backplane-{}.steps.lock", b64url("turn-t"))); assert!(super::super::exclusive::take(&lock)); write("3");
        assert!(tokio::time::timeout(Duration::from_millis(1500), step_capture(&d, "turn-t", &reg)).await.is_err());
        tokio::time::sleep(Duration::from_millis(300)).await; assert!(turn().try_lock().is_err(), "the script still runs"); assert_eq!(steps(), "2");
        super::super::exclusive::release(&lock);
        let _next = tokio::time::timeout(Duration::from_secs(20), turn().lock_owned()).await.expect("free once the script has ended"); assert_eq!(steps(), "3"); assert!(!lock.exists());
    }
    /// On Windows neither the hub nor Git's sh can look up the other's process: a young lock is waited for, one of over ten minutes is cleared.
    #[tokio::test] async fn on_windows_the_hub_and_the_script_go_by_the_age_of_each_others_locks() {
        if !cfg!(windows) { return }
        use std::time::Duration;
        let (repo, plain, home) = (tmp("winrepo"), tmp("winplain"), tmp("winhome")); let reg = format!("{home}/history.trusted"); let n = b64url("win-t");
        let write = |d: &str, t: &str| std::fs::write(format!("{d}/b.kicad_pcb"), t).unwrap();
        let start = |d: &str| { let (d, reg) = (d.to_string(), reg.clone()); tokio::spawn(async move { step_capture(&d, "win-t", &reg).await }) };
        let age = |p: &str| std::fs::File::options().write(true).open(p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(700)).unwrap();
        // the script's lock, made by the script's own lines, seen by the hub
        g(&repo, &["init", "-q"]).await; write(&repo, "1"); assert!(step_capture(&repo, "win-t", &reg).await.contains("b.kicad_pcb"));
        let lock = format!("{repo}/.git/backplane-{n}.steps.lock"); let lines = &STEP[STEP.find("\nborn()").unwrap()..STEP.find("\nold()").unwrap()];
        let made = sh(&format!("{lines}\nme=\"$$ $(born $$)\"\ntake \"$1\" && cat \"$1\""), &[&lock], "/", &[]).await; assert!(made.out.trim().split(' ').filter(|w| w.parse::<u64>().is_ok()).count() == 2, "{:?}", made.out);
        write(&repo, "2"); let step = start(&repo); tokio::time::sleep(Duration::from_secs(3)).await; assert!(!step.is_finished() && std::path::Path::new(&lock).exists(), "young: waited for");
        age(&lock); assert!(step.await.unwrap().contains("b.kicad_pcb"), "old: cleared"); assert!(!std::path::Path::new(&lock).exists());
        // the hub's lock, seen by the script (no git repository)
        write(&plain, "1"); assert!(step_capture(&plain, "win-t", &reg).await.contains("b.kicad_pcb"));
        let lock = format!("{plain}/.backplane/history.git/backplane-{n}.steps.lock"); assert!(super::super::exclusive::take(std::path::Path::new(&lock))); assert!(std::fs::read_to_string(&lock).unwrap().starts_with("win-"));
        write(&plain, "2"); let step = start(&plain); tokio::time::sleep(Duration::from_secs(5)).await; assert!(!step.is_finished() && std::path::Path::new(&lock).exists(), "young: waited for");
        age(&lock); assert!(step.await.unwrap().contains("b.kicad_pcb"), "old: cleared"); assert!(!std::path::Path::new(&lock).exists());
    }
    /// Review of #2310: a tracked but ignored design file that went away and came back is in the step again (the hub does not skip
    /// `add -f` while a tracked file is missing), and a file marked assume-unchanged is checkpointed as it is on disk (its index is
    /// rebuilt, not copied, with the mark).
    #[tokio::test] async fn an_ignored_file_back_again_and_an_assumed_unchanged_one_are_still_taken() {
        let d = tmp("stepback"); let home = tmp("stepbackhome"); let reg = format!("{home}/history.trusted");
        g(&d, &["init", "-q"]).await; g(&d, &["config", "core.autocrlf", "false"]).await;
        std::fs::write(format!("{d}/.gitignore"), "*.kicad_pro\n").unwrap(); std::fs::write(format!("{d}/b.kicad_pro"), "{}").unwrap(); std::fs::write(format!("{d}/b.kicad_pcb"), "(p)").unwrap();
        g(&d, &["add", "-A"]).await; g(&d, &["add", "-f", "b.kicad_pro"]).await; g(&d, &["commit", "-qm", "i"]).await;
        let has = |c: String| { let d = d.to_string(); async move { g(&d, &["cat-file", "-e", &format!("{c}:b.kicad_pro")]).await.code == 0 } };
        let s1 = step_capture(&d, "th", &reg).await; assert!(has(s1.lines().next().unwrap().to_string()).await, "{s1:?}");
        std::fs::remove_file(format!("{d}/b.kicad_pro")).unwrap();
        let s2 = step_capture(&d, "th", &reg).await; assert!(!has(s2.lines().next().unwrap().to_string()).await, "its deletion is a step: {s2:?}");
        std::fs::write(format!("{d}/b.kicad_pro"), "{\"back\": 1}").unwrap();
        let s3 = step_capture(&d, "th", &reg).await; assert!(!s3.is_empty() && has(s3.lines().next().unwrap().to_string()).await, "back in the step: {s3:?}");
        // assume-unchanged: the copied index would keep the old blob
        let gd = format!("{d}/.git");
        assert_eq!(index_copyable(&std::fs::read(format!("{gd}/index")).unwrap()), Some(true));
        g(&d, &["update-index", "--assume-unchanged", "b.kicad_pcb"]).await;
        assert_eq!(index_copyable(&std::fs::read(format!("{gd}/index")).unwrap()), Some(false));
        std::fs::write(format!("{d}/b.kicad_pcb"), "(p edited)").unwrap();
        let c = checkpoint_next(&d, "th").await.unwrap();
        assert_eq!(g(&d, &["show", &format!("{c}:b.kicad_pcb")]).await.out, "(p edited)", "the edit is in the checkpoint");
        // an index of version 4 parses too
        g(&d, &["update-index", "--no-assume-unchanged", "--index-version", "4", "b.kicad_pcb"]).await;
        assert_eq!(index_copyable(&std::fs::read(format!("{gd}/index")).unwrap()), Some(true));
        assert_eq!(index_copyable(b"DIRC"), None); assert_eq!(index_copyable(b"nope"), None);
        // a SHA-256 repository's index is never copied (its ids are 32 bytes): git names the format
        assert_eq!(dirs_of(&d).await.unwrap().unwrap().object_format, "sha1");
        let s256 = tmp("sha256"); if g(&s256, &["init", "-q", "--object-format=sha256"]).await.code == 0 { assert_eq!(dirs_of(&s256).await.unwrap().unwrap().object_format, "sha256") }
    }
    #[test] fn a_copy_refuses_every_command_not_listed_as_a_read() {
        assert!(write_refused(true, true, "touch").is_some()); assert!(write_refused(true, true, "git").unwrap().contains("BACKPLANE_COPY=1"));
        assert_eq!(write_refused(true, false, "git"), None); assert_eq!(write_refused(false, true, "touch"), None); assert_eq!(write_refused(false, false, "git"), None);
    }
    #[test] fn copy_child_probe() {
        if std::env::var("BP_COPY_PROBE").ok().as_deref() != Some("1") { return }
        assert!(crate::copy::on());
        let d = crate::plat::tmp::dir("copyprobe"); let cwd = d.to_string_lossy().into_owned();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // writes and unknowns: refused with code 126, nothing created
            for r in [proc("touch", &["w1"], &cwd, &[]).await, proc("sh", &["-c", "touch w2"], &cwd, &[]).await, run(&cwd, &["init", "-q"]).await, run_idx(&cwd, "i", &["add", "-A"]).await,
                      sh("touch w3", &[], &cwd, &[]).await, run_idx_in(&cwd, "i", &["update-index", "--index-info"], b"").await,
                      index_seed(&cwd, "i").await.map_or_else(|e| Ran::of(126, e), |_| Ran::of(0, "")),
                      snapshot(&cwd, "t").await.map_or_else(|e| Ran::of(126, e), |s| Ran::of(0, s)),
                      checkpoint_capture(&cwd, "t", 0).await.map_or_else(|e| Ran::of(126, e), |s| Ran::of(0, s)),
                      step_init(&cwd, "").await.map_or_else(|e| Ran::of(126, e), |s| Ran::of(0, s))] { assert_eq!(r.code, 126, "{}", r.out); }
            assert!(!d.join("w1").exists() && !d.join("w2").exists() && !d.join("w3").exists() && !d.join(".git").exists(), "something was written");
            // listed reads still run
            assert_eq!(proc_ro("sh", &["-c", "echo ok"], &cwd, &[]).await.out.trim(), "ok");
            assert_eq!(read("sh", &["-c", "echo ok"], &cwd, &[]).await.out.trim(), "ok");
            assert_eq!(run_ro(&cwd, &["--version"]).await.code, 0);
            assert_eq!(proc_ro("sh", &["-c", "echo $GIT_OPTIONAL_LOCKS"], &cwd, &[]).await.out.trim(), "0"); assert_eq!(read("sh", &["-c", "echo $GIT_OPTIONAL_LOCKS"], &cwd, &[]).await.out.trim(), "0");
        });
    }
    #[test] fn a_copy_run_writes_nothing_outside_its_home() {
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["files::git::tests::copy_child_probe", "--exact", "--nocapture", "--test-threads=1"])
            .env("BACKPLANE_COPY", "1").env("BP_COPY_PROBE", "1").env_remove("BACKPLANE_AGENTS").output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")] async fn git_probe_timeout_twice_reports_transient_error_not_missing() {
        let d = crate::plat::tmp::dir("git-probe-timeout-twice");
        let count_file = d.join("count");
        let script_path = d.join("fake-git");
        let body = format!(
            "#!/bin/sh\n\
             echo x >> \"{cf}\"\n\
             exec sleep 30\n",
            cf = count_file.display()
        );
        crate::plat::tmp::exe(&script_path, body);

        let res = probe_git_cmd(
            &script_path.to_string_lossy(),
            std::time::Duration::from_secs(3), // a busy Mac takes more than half a second to start a program it has not seen before
            true,
            true,
        ).await;
        match res {
            GitProbe::TransientError { reason, known_installed } => {
                assert!(known_installed);
                assert!(reason.contains("timed out") && reason.contains("retried once"), "{reason}");
            }
            other => panic!("expected TransientError, got {other:?}"),
        }
        assert_eq!(std::fs::read_to_string(&count_file).unwrap().lines().count(), 2, "attempted twice");
    }

    #[tokio::test] async fn a_temp_file_of_a_write_under_way_is_in_no_checkpoint() {
        use super::super::syncsafe::tests::{a_write_under_way, git as run_git, holds_no_temps, EVERYWHERE};
        let r = a_write_under_way("git-temps"); let d = r.to_string_lossy().into_owned();
        // (three times: with nothing remembered, and with what the last one hashed)
        for i in 0..3 { let t = snapshot(&d, "t1").await.unwrap(); holds_no_temps(&run_git(&r, &["ls-tree", "-r", "--name-only", &t]), EVERYWHERE, &format!("snapshot {i}")); }
        // in a worktree, whose git folder is another
        let beside = crate::plat::tmp::dir("git-temps-wt"); let wt = format!("{}/w", beside.to_string_lossy()); run_git(&r, &["worktree", "add", "-q", "-b", "w", &wt]); std::fs::write(format!("{wt}/lib.pretty/.x.kicad_mod.bp-tmp-12-3"), "half").unwrap();
        let t = snapshot(&wt, "t2").await.unwrap(); assert!(!run_git(&r, &["ls-tree", "-r", "--name-only", &t]).contains(".x.kicad_mod"), "in a worktree");
        // going back to a checkpoint leaves the files of the write alone
        checkpoint_capture(&d, "t1", 0).await.unwrap(); std::fs::write(format!("{d}/a.txt"), "three").unwrap();
        assert_eq!(crate::files::snapshot::plain(checkpoint_revert(&d, "t1", 0).await), ""); assert_eq!(std::fs::read_to_string(format!("{d}/a.txt")).unwrap(), "two two"); assert_eq!(std::fs::read_to_string(format!("{d}/lib.pretty/.x.kicad_mod.bp-tmp-12-3")).unwrap(), "half");
    }
    #[tokio::test] async fn a_temp_file_of_a_write_under_way_is_in_no_commit_of_the_person() {
        use super::super::syncsafe::tests::{a_write_under_way, git as run_git, holds_no_temps, EVERYWHERE};
        let r = a_write_under_way("git-temps-commit"); let d = r.to_string_lossy().into_owned();
        // the person's own lines stay as they are, and ours are written once
        let mine = "# mine\r\n*.log"; std::fs::write(r.join(".git/info/exclude"), mine).unwrap(); std::fs::write(r.join("x.log"), "x").unwrap();
        let said = step_commit(&d, "mine").await.unwrap(); assert!(said.starts_with("commit: "), "{said}");
        let has = run_git(&r, &["ls-tree", "-r", "--name-only", "HEAD"]); holds_no_temps(&has, EVERYWHERE, "Commit"); assert!(!has.contains("x.log"));
        let ex = std::fs::read_to_string(r.join(".git/info/exclude")).unwrap(); assert!(ex.ends_with(&format!("\n{mine}")) && ex.matches(".bp-tmp-[0-9]").count() == 1, "{ex}");
        std::fs::write(format!("{d}/a.txt"), "three").unwrap(); step_commit(&format!("{d}/sub"), "again").await.unwrap(); snapshot(&d, "t1").await.unwrap();
        assert_eq!(std::fs::read_to_string(r.join(".git/info/exclude")).unwrap(), ex);
        assert_eq!(run_git(&r, &["status", "--porcelain"]), "", "nothing left to commit");
    }
    #[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn the_persons_exclude_file_is_kept_whoever_writes_it_and_however_it_is() {
        use super::super::syncsafe::tests::{a_write_under_way, git as run_git}; use std::os::unix::fs::PermissionsExt;
        let ours = |ex: &str| ex.matches(".bp-tmp-[0-9]").count();
        // a rule of the person that hides files with such names goes on hiding them: ours come first
        let r = a_write_under_way("git-temps-rule"); let d = r.to_string_lossy().into_owned(); let ex = r.join(".git/info/exclude"); std::fs::write(&ex, ".*\n").unwrap();
        let t = snapshot(&d, "t1").await.unwrap(); let has = run_git(&r, &["ls-tree", "-r", "--name-only", &t]);
        assert!(has.contains("notes.bp-tmp-x") && !has.contains(".n.bp-tmp-"), "{has}"); assert_eq!(ours(&std::fs::read_to_string(&ex).unwrap()), 1);
        // its rights, and a link to a file kept elsewhere
        let r = a_write_under_way("git-temps-link"); let d = r.to_string_lossy().into_owned(); let ex = r.join(".git/info/exclude"); let away = crate::plat::tmp::dir("git-temps-away"); let real = away.join("my rules");
        std::fs::write(&real, "*.log").unwrap(); std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap(); let _ = std::fs::remove_file(&ex); std::os::unix::fs::symlink(&real, &ex).unwrap();
        snapshot(&d, "t1").await.unwrap(); let now = std::fs::read_to_string(&real).unwrap(); assert!(ours(&now) == 1 && now.ends_with("\n*.log"), "{now}");
        assert!(std::fs::symlink_metadata(&ex).unwrap().is_symlink()); assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o640);
        assert_eq!(std::fs::read_dir(&*away).unwrap().count(), 1, "nothing left beside it");
        // no `info` folder, as some tools make a repository
        let r = a_write_under_way("git-temps-none"); let d = r.to_string_lossy().into_owned(); std::fs::remove_dir_all(r.join(".git/info")).unwrap();
        snapshot(&d, "t1").await.unwrap(); assert_eq!(ours(&std::fs::read_to_string(r.join(".git/info/exclude")).unwrap()), 1);
        // snapshots of several threads and a new worktree at once: every line is there, each once
        for i in 0..8 {
            let r = a_write_under_way("git-temps-race"); let d = r.to_string_lossy().into_owned(); let ex = r.join(".git/info/exclude"); std::fs::write(&ex, "# mine\n*.log\n").unwrap();
            let snaps = (0..4).map(|n| { let d = d.clone(); tokio::spawn(async move { snapshot(&d, &format!("t{n}")).await.unwrap() }) }).collect::<Vec<_>>();
            let mut late = None; let wt = crate::commands::worktree::thread_wt(&d, false, "lane", "", &mut late).await; assert!(!wt.starts_with("error"), "{wt}"); for s in snaps { s.await.unwrap(); }
            let now = std::fs::read_to_string(&ex).unwrap(); assert!(now.contains("# mine\n*.log\n") && ours(&now) == 1 && now.lines().filter(|l| *l == "/.backplane/").count() == 1, "round {i}: {now}");
        }
    }
    /// (passes without the rule as well: a snapshot is worth more than what it is kept free of)
    #[cfg(unix)] #[tokio::test] async fn an_exclude_file_that_cannot_be_written_costs_no_snapshot() {
        use super::super::syncsafe::tests::{a_write_under_way, git as run_git}; use std::os::unix::fs::PermissionsExt;
        let r = a_write_under_way("git-temps-shut"); let d = r.to_string_lossy().into_owned(); let (info, ex) = (r.join(".git/info"), r.join(".git/info/exclude")); std::fs::create_dir_all(&info).unwrap(); std::fs::write(&ex, "*.log\n").unwrap();
        let mode = |m| std::fs::set_permissions(&info, std::fs::Permissions::from_mode(m)).unwrap(); mode(0o500);
        let t = snapshot(&d, "t1").await; let same = std::fs::read_to_string(&ex).unwrap(); mode(0o700);
        assert!(run_git(&r, &["ls-tree", "-r", "--name-only", &t.unwrap()]).contains("a.txt")); assert_eq!(same, "*.log\n");
    }
    #[test] fn the_first_commit_of_a_new_repository_leaves_temp_files_out() {
        for (leave, all) in [("", "a.txt\nnotes.bp-tmp-x\nthreads/own.md\nthreads/t1-1/f\n"), (crate::bots::own::THREADS, "a.txt\nnotes.bp-tmp-x\nthreads/own.md\n")] {
            let d = crate::plat::tmp::dir("git-temps-init"); std::fs::create_dir_all(d.join("threads/t1-1")).unwrap(); for f in ["a.txt", ".a.txt.bp-tmp-12-3", "notes.bp-tmp-x", "threads/own.md", "threads/t1-1/f"] { std::fs::write(d.join(f), "x").unwrap() }
            let o = std::process::Command::new("sh").args(["-c", INIT]).current_dir(&*d).envs([("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t"), ("BP_LEAVE", leave)]).output().unwrap(); assert!(o.status.success(), "{o:?}");
            assert_eq!(super::super::syncsafe::tests::git(&d, &["ls-tree", "-r", "--name-only", "HEAD"]), all, "{leave}");
        }
    }
}

#[tokio::test]
async fn r113_large_diff_lines_use_only_the_existing_display_budget() {
    for size in [1, Cap::PER - 12, Cap::PER - 1, Cap::PER, Cap::PER + 1, 30_000_000] {
        let mut raw = b"diff --git a/one b/one\n@@ -1 +1 @@\n+".to_vec();
        raw.resize(raw.len() + size, b'x');
        raw.extend_from_slice(b"\n-old\ndiff --git a/two b/two\n@@ -1 +1 @@\n-a\n+b");
        let mut expected = Cap::default();
        for line in raw.split(|b| *b == b'\n') { expected.line(line); }
        let mut got = Cap::default();
        let mut buf = Vec::new();
        got.read(tokio::io::BufReader::with_capacity(4093, raw.as_slice()), &mut buf).await;
        assert_eq!(got.end(), expected.end());
        assert!(buf.capacity() <= 2 * Cap::PER, "line buffer grew to {}", buf.capacity());
    }
}

#[test]
fn r126_discovery_old_git_echoes_unrecognized_options() {
    let root = crate::plat::tmp::dir("legacy-git");
    let sub = root.join("sub");
    let own = root.join(".git");
    std::fs::create_dir(&sub).unwrap();
    std::fs::create_dir(&own).unwrap();
    for format in ["sha1", "--show-object-format"] {
        let reply = format!("{}\n../\n--path-format=absolute\n../.git\n{}\n{format}\n", root.display(), own.display());
        let dirs = dirs_read(sub.to_str().unwrap(), &reply).unwrap();
        assert_eq!(Path::new(&dirs.git_dir), own);
        assert_eq!(std::fs::canonicalize(dirs.common).unwrap(), std::fs::canonicalize(&own).unwrap());
        assert_eq!(dirs.object_format, "sha1");
    }
}
