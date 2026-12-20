//! server/git in Rust: the hub's own git (status, per-thread checkpoints and their diffs, revert, the design-history steps
//! and refs, `git show` of a version). The shell scripts are hub's text, extracted from git into scripts/*.sh
//! (test/files/extract_scripts.py --check keeps them equal), so the history.git trust registry, the filter blanking
//! (`bp_safe`) and the capped diff behave exactly as there. Every command runs with Proc.git.env: no fsmonitor, no hooks,
//! no pager. stdout and stderr come back together, as P.Proc.run gives them. Answers are text: the result, or "error: <git's output>".
use std::path::Path;

pub const SAFE: &str = include_str!("scripts/safe.sh");
// (scripts/index_seed.sh stays in the tree for test/files/extract_scripts.py's equality check and files/snapshot.rs's own use;
// the hub's snapshot seeds its index natively, `index_seed` below)
const STEP: &str = include_str!("scripts/step.sh");
// (scripts/refs.sh stays in the tree for test/files/extract_scripts.py's equality check;
// `refs()` and `repo_dirs()` below run git directly in parallel without spawning sh/awk)
const INIT: &str = include_str!("scripts/init.sh");
const DIFF_CAP: &str = include_str!("scripts/diff_cap.sh");
pub const STEP_MIGRATE: &str = include_str!("scripts/step_migrate.sh");

pub const GIT_ENV: [(&str, &str); 12] = [("GIT_CONFIG_COUNT", "5"), ("GIT_CONFIG_KEY_0", "core.fsmonitor"), ("GIT_CONFIG_VALUE_0", "false"), ("GIT_CONFIG_KEY_1", "core.hooksPath"), ("GIT_CONFIG_VALUE_1", "/dev/null"),
    ("GIT_CONFIG_KEY_2", "core.pager"), ("GIT_CONFIG_VALUE_2", "cat"), ("GIT_CONFIG_KEY_3", "diff.ignoreSubmodules"), ("GIT_CONFIG_VALUE_3", "dirty"),
    ("GIT_CONFIG_KEY_4", "log.showSignature"), ("GIT_CONFIG_VALUE_4", "false"), ("GIT_PAGER", "cat")];

pub struct Ran { pub code: i32, pub out: String }

/// P.Proc.run: `cmd args` in `cwd`, stdin closed (or fed `stdin`), stdout then stderr, code 127 when it cannot start.
async fn spawn(cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)], kill: bool, write: bool) -> Ran { spawn_in(cmd, args, cwd, env, kill, write, None).await }
async fn spawn_in(cmd: &str, args: &[&str], cwd: &str, env: &[(&str, &str)], kill: bool, write: bool, stdin: Option<&[u8]>) -> Ran {
    // default-deny on a copy (BACKPLANE_COPY=1): only a call that says it is a read (`read`, `proc_ro`, `run_ro`, `sh_ro`) runs; `proc`, `run`, `run_idx`, `sh` are writes or unknown
    if let Some(why) = write_refused(crate::copy::on(), write, cmd) { return Ran { code: 126, out: why } }
    // Proc.run.folder: an empty working folder is refused, never the hub's own directory
    if cwd.is_empty() { return Ran { code: 2, out: "No working folder: refusing to use the hub working directory".into() } }
    // a copy of a log runs no network command (copy.rs: curl, gh, ssh, git push/fetch..., also through sh -c)
    if crate::copy::refused(cmd, args) { return Ran { code: 126, out: crate::copy::refusal(cmd) } }
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, cmd);
    c.args(args).current_dir(cwd).envs(GIT_ENV.iter().copied()).envs(env.iter().copied()).kill_on_drop(kill);
    // a listed read on a copy must not refresh the real repository's index or take its lock while a live agent works there (git status would)
    if crate::copy::on() { c.env("GIT_OPTIONAL_LOCKS", "0"); }
    // the exit through proc::output (proc::wait): tokio's own output() waits for SIGCHLD once the pipes close, and a macOS hub that misses it waits for ever (#1108, #1110).
    // When `kill` is set (bounded reads), isolate in a process group / Windows Job Object so dropping the future kills descendants too.
    let res = if kill { crate::proc::output_in_group(&mut c, stdin).await } else { crate::proc::output_in(&mut c, stdin).await };
    match res {
        Ok(o) => { let mut out = String::from_utf8_lossy(&o.stdout).into_owned(); out.push_str(&String::from_utf8_lossy(&o.stderr)); Ran { code: o.status.code().unwrap_or(1), out } }
        Err(e) => Ran { code: 127, out: e.to_string() },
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
    match tokio::time::timeout(limit, read(cmd, args, cwd, env)).await { Ok(r) => r, Err(_) => Ran { code: 124, out: format!("{cmd} did not finish within {} s", limit.as_secs_f32()) } }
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
    let res = probe_git_cmd("git", limit, exists, prev).await;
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
/// `sh_ro`, killed (the `sh`, which execs or waits on its git) when the future waiting for it is dropped.
pub async fn sh_read(script: &str, args: &[&str], cwd: &str, env: &[(&str, &str)]) -> Ran {
    let (script, args) = carry_braces(script, args); let mut a = vec!["-c", script.as_str(), "sh"]; a.extend(args.iter().map(String::as_str));
    read("sh", &a, cwd, env).await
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
/// Whether a `git` invocation can trigger repository clean/smudge/process filters.
/// Pure plumbing/query subcommands (`rev-parse`, `for-each-ref`, `ls-files`, `log`, `write-tree`,
/// `commit-tree`, `update-ref`, `symbolic-ref`, `merge-base`, `config`, etc.) never run worktree
/// filters, so skipping the pre-flight `git config` spawn saves an entire process launch per call
/// (critical on Windows, #2310).
pub fn needs_safe_env(args: &[&str]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        match a {
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" | "--super-prefix" => { i += 2; continue }
            _ if a.starts_with("--git-dir=") || a.starts_with("--work-tree=") || a.starts_with("--namespace=") => { i += 1; continue }
            "--no-pager" | "-p" | "--paginate" | "--bare" | "--no-replace-objects" | "--literal-pathspecs" | "--glob-pathspecs" | "--noglob-pathspecs" | "--icase-pathspecs" | "--no-optional-locks" => { i += 1; continue }
            _ => {
                return match a {
                    "rev-parse" | "for-each-ref" | "symbolic-ref" | "update-ref" | "commit-tree"
                    | "write-tree" | "ls-files" | "log" | "merge-base" | "config" | "rev-list"
                    | "show-ref" | "--version" => false,
                    "cat-file" => args[i + 1..].iter().any(|x| *x == "--filters" || *x == "--textconv"),
                    _ => true,
                };
            }
        }
    }
    true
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
pub async fn is_repo(cwd: &str) -> bool {
    if dirs_kept(cwd).is_some() { return true }
    let r = run_ro(cwd, &["rev-parse", "--is-inside-work-tree"]).await; r.code == 0 && r.out.trim() == "true"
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
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git");
    c.args(args).current_dir(cwd).envs(GIT_ENV.iter().copied());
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
        let idx = format!("{gd}/backplane-{}.index", b64url(thread));
        seed_in(cwd, &gd, &idx).await?;
        seq(run_idx(cwd, &idx, &["add", "-A"]).await, false)?;
        seq(run_idx(cwd, &idx, &["write-tree"]).await, false)
    }).await
}
/// This checkout's own git dir (`dirs_of`, no git once known), else `git rev-parse --absolute-git-dir`.
async fn own_git_dir(cwd: &str) -> Result<String, String> {
    if let Some(d) = dirs_of(cwd).await { return Ok(d.git_dir) }
    seq(run(cwd, &["rev-parse", "--absolute-git-dir"]).await, false)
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
fn split_index_in(gd: &str) -> bool {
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
    if !split_index_in(gd) && dirs_of(cwd).await.is_some_and(|d| d.object_format == "sha1") && copy_index(&src, idx) { return Ok(()) }
    let raw = run_stdout_bytes(cwd, &["ls-files", "-t", "--full-name", "--stage", "-z", "--", ":/"]).await?;
    let (listing, skip) = parse_ls_files_tagged_stage(&raw);
    seq(run_idx(cwd, idx, &["read-tree", "--empty"]).await, false)?;
    if !listing.is_empty() {
        seq(run_idx_in(cwd, idx, &["-c", "core.ignorestat=false", "update-index", "-z", "--index-info"], &listing).await, false)?;
    }
    for chunk in skip.chunks(200) {
        let mut a = vec!["update-index", "--skip-worktree", "--"];
        a.extend(chunk.iter().map(String::as_str));
        seq(run_idx(cwd, idx, &a).await, false)?;
    }
    Ok(())
}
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
        let msg = format!("backplane checkpoint {thread} turn {n}");
        let mut a: Vec<&str> = vec!["commit-tree", "--no-gpg-sign", "-m", &msg, &tree];
        a.extend(parents.iter().map(String::as_str));
        let env = [("GIT_AUTHOR_NAME", "Backplane"), ("GIT_AUTHOR_EMAIL", "backplane@localhost"), ("GIT_COMMITTER_NAME", "Backplane"), ("GIT_COMMITTER_EMAIL", "backplane@localhost")];
        let sha = seq(proc("git", &a, cwd, &env).await, false)?;
        seq(run(cwd, &["update-ref", &checkpoint_ref(thread, n), &sha]).await, false)?;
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
/// through `cap`, then its stderr; git's own exit code.
async fn capped(cwd: &str, args: &[&str], env: &[(&str, &str)], safe: bool) -> Ran {
    if cwd.is_empty() { return Ran { code: 2, out: "No working folder: refusing to use the hub working directory".into() } }
    if crate::copy::refused("git", args) { return Ran { code: 126, out: crate::copy::refusal("git") } }
    let held = if safe { SAFE_HELD.try_with(|(c, e)| (c == cwd).then(|| e.clone())).ok().flatten() } else { Some(vec![]) };
    let extra = match held { Some(e) => e, None => safe_env(cwd).await };
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git");
    c.args(args).current_dir(cwd).envs(GIT_ENV.iter().copied()).envs(extra.iter().map(|(k, v)| (k.as_str(), v.as_str()))).envs(env.iter().copied()).kill_on_drop(false);
    if crate::copy::on() { c.env("GIT_OPTIONAL_LOCKS", "0"); }
    // git's stdout read a line at a time through the cap, as the script's pipe into awk did: a huge diff is never held whole
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = match c.spawn() { Ok(ch) => ch, Err(e) => return Ran { code: 127, out: e.to_string() } };
    let (o, e) = (child.stdout.take(), child.stderr.take());
    let mut k = Cap::default();
    let read_o = async { if let Some(o) = o { let mut r = tokio::io::BufReader::new(o); let mut l = Vec::new();
        loop { l.clear(); match r.read_until(b'\n', &mut l).await { Ok(0) | Err(_) => break, Ok(_) => { if l.last() == Some(&b'\n') { l.pop(); } k.line(&l) } } } } };
    let mut err = Vec::new();
    let read_e = async { if let Some(mut e) = e { let _ = e.read_to_end(&mut err).await; } };
    tokio::join!(read_o, read_e);
    let code = crate::proc::wait(&mut child).await.ok().and_then(|s| s.code()).unwrap_or(1);
    let mut out = k.end(); out.push_str(&String::from_utf8_lossy(&err));
    Ran { code, out }
}
/// diff_cap.sh's awk, byte for byte: a file whose changes pass 64 KB, or that would take the whole past 128 KB, is its header and one
/// "Too big to show here" line; past 150 files the rest are counted on one line.
pub fn cap(diff: &[u8]) -> String {
    let mut k = Cap::default();
    let body = diff.strip_suffix(b"\n").unwrap_or(diff);
    if !diff.is_empty() { for l in body.split(|b| *b == b'\n') { k.line(l) } }
    k.end()
}
/// `cap`, a line (without its newline) at a time.
#[derive(Default)]
struct Cap { out: Vec<u8>, infile: bool, inbody: bool, big: bool, head: Vec<u8>, body: Vec<u8>, adds: u64, dels: u64, size: usize, total: usize, files: usize, extra: usize, skip: bool }
impl Cap {
    const PER: usize = 65536; const MAX: usize = 131072; const MAXFILES: usize = 150;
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
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git");
    c.args(args).current_dir(cwd).envs(GIT_ENV.iter().copied()).envs(safe.iter().map(|(k, v)| (k.as_str(), v.as_str()))).envs(env.iter().copied()).kill_on_drop(true);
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
/// Git.checkpoint.revert: the work tree exactly as checkpoint n had it; HEAD, the branch and the real index do not move. "" when done.
pub async fn checkpoint_revert(cwd: &str, thread: &str, n: u64) -> String {
    let go = with_safe_if_needed(cwd, async {
        let gd = seq(run(cwd, &["rev-parse", "--absolute-git-dir"]).await, false)?;
        let idx = format!("{gd}/backplane-{}.index", b64url(thread));
        let tree = seq(run(cwd, &["rev-parse", "--verify", &format!("{}^{{tree}}", checkpoint_ref(thread, n))]).await, false)?;
        seed_in(cwd, &gd, &idx).await?;
        seq(run_idx(cwd, &idx, &["add", "-A"]).await, false)?;
        seq(run_idx(cwd, &idx, &["read-tree", "-u", "--reset", &tree]).await, false)?;
        Ok::<String, String>(String::new())
    });
    flat(go.await)
}
/// Git.step.capture: a step of the thread's KiCad files ("" when nothing changed); `reg` is the hub's history.trusted file.
pub async fn step_capture(cwd: &str, thread: &str, reg: &str) -> String {
    if !super::threadpath::absolute(cwd) { return String::new() }
    // #2310: inside a git repository the hub takes the step itself (files/stepcap.rs); a folder outside git goes through the script
    // on a task of its own: a caller that stops waiting (agents/mod.rs hist_worker's limit) does not drop it half way, with its lock let go
    // while its git still writes the step's index
    let (c, n) = (cwd.to_string(), b64url(thread));
    match tokio::spawn(async move { super::stepcap::capture(&c, &n).await }).await { Ok(Some(out)) => return out, Ok(None) => {}, Err(_) => return String::new() }
    let r = sh(STEP, &[cwd, &b64url(thread), reg], "/", &[]).await; if r.code == 0 { r.out } else { String::new() } }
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
/// A repository's folders as git names them: the common git dir, the top as the caller opened it (`logical_top`) and this checkout's own git dir.
#[derive(Clone, Debug, PartialEq)]
pub struct Dirs { pub common: String, pub top: String, pub git_dir: String, /** `sha1` or `sha256` */ pub object_format: String }
/// What `<top>/.git` was when its folders were read: a folder, or a worktree's `gitdir:` file (its length and time).
#[derive(Clone, Copy, PartialEq)]
enum DotGit { Dir, File(u64, Option<std::time::SystemTime>) }
fn dot_git(top: &Path) -> Option<DotGit> {
    let m = std::fs::symlink_metadata(top.join(".git")).ok()?;
    if m.is_dir() { Some(DotGit::Dir) } else if m.is_file() { Some(DotGit::File(m.len(), m.modified().ok())) } else { None }
}
struct Known { dirs: Dirs, depth: usize, dot: DotGit, real: Option<std::path::PathBuf>, at: std::time::Instant }
/// #2310: each folder's `Dirs`, read with one `git rev-parse` and then kept: a panel opening, a step after each tool call and a turn's
/// checkpoint asked git again every time (40 ms a start on a Windows machine with Defender on). Kept while the `.git` the top had is
/// unchanged and no folder between `cwd` and the top has gained one of its own, for at most DIRS_KEPT; git's own environment
/// (GIT_DIR and the rest) keeps nothing.
static DIRS: std::sync::Mutex<Option<std::collections::HashMap<String, Known>>> = std::sync::Mutex::new(None);
const DIRS_KEPT: std::time::Duration = std::time::Duration::from_secs(300);
const DIRS_MAX: usize = 256;
fn git_env_set() -> bool { ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_CEILING_DIRECTORIES", "GIT_DISCOVERY_ACROSS_FILESYSTEM"].iter().any(|k| std::env::var_os(k).is_some()) }
/// `cwd`'s ancestor `depth` folders up, and whether each folder below it still has no `.git`.
fn up(cwd: &str, depth: usize) -> Option<std::path::PathBuf> {
    let mut p = Path::new(cwd);
    for _ in 0..depth { if p.join(".git").exists() { return None } p = p.parent()?; }
    Some(p.to_path_buf())
}
fn dirs_kept(cwd: &str) -> Option<Dirs> {
    if git_env_set() { return None }
    let g = DIRS.lock().unwrap_or_else(|e| e.into_inner());
    let k = g.as_ref()?.get(cwd)?;
    if k.at.elapsed() > DIRS_KEPT { return None }
    let top = up(cwd, k.depth)?;
    // the same folder still: a symlink anywhere on the way that now leads elsewhere makes it another folder
    (dot_git(&top) == Some(k.dot) && std::fs::canonicalize(cwd).ok() == k.real).then(|| k.dirs.clone())
}
fn dirs_keep(cwd: &str, dirs: &Dirs, cdup: &str) {
    if git_env_set() { return }
    let depth = cdup.split('/').filter(|s| *s == "..").count();
    let Some(top) = up(cwd, depth) else { return };
    let Some(dot) = dot_git(&top) else { return };
    let mut g = DIRS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(Default::default);
    if m.len() >= DIRS_MAX { m.retain(|_, k| k.at.elapsed() <= DIRS_KEPT); if m.len() >= DIRS_MAX { m.clear() } }
    let real = std::fs::canonicalize(cwd).ok(); if real.is_none() { return }
    m.insert(cwd.to_string(), Known { dirs: dirs.clone(), depth, dot, real, at: std::time::Instant::now() });
}
/// The folders of the repository `cwd` is in (`Dirs`), None outside one (or for a relative or missing `cwd`). One `git rev-parse` the
/// first time, none after (`DIRS`).
pub async fn dirs_of(cwd: &str) -> Option<Dirs> {
    if !super::threadpath::absolute(cwd) || !Path::new(cwd).is_dir() { return None }
    if let Some(d) = dirs_kept(cwd) { return Some(d) }
    let r = read("git", &["rev-parse", "--show-toplevel", "--show-cdup", "--path-format=absolute", "--git-common-dir", "--absolute-git-dir", "--show-object-format"], cwd, &[]).await;
    if r.code != 0 { return None }
    let mut lines = r.out.lines();
    let (raw_top, cdup, gd, own, fmt) = (lines.next().unwrap_or(""), lines.next().unwrap_or("").trim(), lines.next().unwrap_or(""), lines.next().unwrap_or(""), lines.next().unwrap_or("").trim());
    if raw_top.is_empty() || gd.is_empty() || own.is_empty() { return None }
    let d = Dirs { common: gd.to_string(), top: logical_top(cwd, cdup, raw_top), git_dir: own.to_string(), object_format: fmt.to_string() };
    dirs_keep(cwd, &d, cdup);
    Some(d)
}
/// Resolve `(git_common_dir, top_level, is_git_repo)` (was `scripts/refs.sh`); outside a repository, the folder's own history.git.
async fn resolve_repo_dirs(cwd: &str) -> Option<(String, String, bool)> {
    if !super::threadpath::absolute(cwd) || !Path::new(cwd).is_dir() { return None }
    if let Some(d) = dirs_of(cwd).await { return Some((d.common, d.top, true)) }
    let norm = cwd.replace('\\', "/");
    let top = if norm.len() > 1 { norm.trim_end_matches('/').to_string() } else { norm };
    Some((format!("{top}/.backplane/history.git"), top, false))
}
/// Git.refs: what a file may be compared with (git dir, top, then `kind\tlabel\tcommit` lines).
/// Native Rust implementation (replaces spawning `sh` + 10 sequential `git` calls + `awk` in `scripts/refs.sh`,
/// which caused multi-second PCB/schematic panel stalls on Windows: #2310).
pub async fn refs(cwd: &str, thread: &str) -> String {
    let dirs = dirs_of(cwd).await;
    let Some((gd, top, is_git)) = (match &dirs { Some(d) => Some((d.common.clone(), d.top.clone(), true)), None => resolve_repo_dirs(cwd).await }) else { return String::new() };
    let mut out = format!("{gd}\n{top}\n");
    if !is_git { return out }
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
    out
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
pub async fn repo_dirs(cwd: &str) -> String {
    match resolve_repo_dirs(cwd).await {
        Some((gd, top, _)) => format!("{gd}\n{top}\n"),
        None => String::new(),
    }
}
/// Git.show: a file as a commit has it (`git --git-dir G show OBJ`), None when it is not there.
/// Calls `git` directly (no `sh` wrapper) to avoid shell-spawn overhead on Windows (#2310).
pub async fn show(gitdir: &str, obj: &str) -> Option<Vec<u8>> {
    let o = crate::proc::tokio_cmd(crate::proc::Kind::Local, "git")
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
pub async fn plain(cwd: &str, cmd: &str, args: &[&str]) -> Ran { if copy_refused() { return Ran { code: 126, out: format!("refused: {cmd} on a copy of a log") } } proc(cmd, args, cwd, &QUIET).await }

/// GhRun.push (git push and ls-remote): as the user's git has it set up, refused on a copied log. (Its several-accounts retry is GhRun.try, not ported.)
pub async fn push(cwd: &str, args: &[&str]) -> Ran { plain(cwd, "git", args).await }

/// A commit git refused because it has no name or email for the person (a machine where git was never set up: "Author identity unknown", "*** Please tell
/// me who you are." and eight more lines): the one thing to do, in the words Init uses (scripts/init.sh). Any other failure stays as git said it.
pub fn no_identity(out: &str) -> Option<&'static str> {
    ["Please tell me who you are", "empty ident name", "unable to auto-detect email address", "auto-detection is disabled"].iter().any(|m| out.contains(m))
        .then_some("git does not know your name and email on this machine yet, so nothing was committed. Set them once (git config --global user.name \"Your Name\" and git config --global user.email you@example.com), then press it again.")
}
async fn step_commit(cwd: &str, msg: &str) -> Result<String, String> {
    let msg = if msg.trim().is_empty() { "Update from Backplane" } else { msg };
    label("commit", with_safe_if_needed(cwd, async {
        seq(run(cwd, &["add", "-A"]).await, false)?;
        let q = run(cwd, &["diff", "--no-ext-diff", "--no-textconv", "--cached", "--quiet"]).await;
        if q.code == 0 { return Ok("commit: nothing to commit".into()) }
        seq(run(cwd, &["commit", "-m", msg]).await, false).map_err(|e| no_identity(&e).map_or(e, |plain| format!("error: {plain}")))?;
        Ok(format!("commit: {}", seq(run(cwd, &["log", "-1", "--format=%h %s"]).await, false)?))
    }).await)
}
async fn branch(cwd: &str) -> Result<String, String> { let b = seq(run(cwd, &["symbolic-ref", "--short", "-q", "HEAD"]).await, false).unwrap_or_default(); if b.is_empty() { Err("error: detached HEAD".into()) } else { Ok(b) } }
async fn step_push(cwd: &str) -> Result<String, String> {
    label("push", async {
        let b = branch(cwd).await?;
        let up = run(cwd, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).await;
        if up.code == 0 { seq(plain(cwd, "git", &["push"]).await, false)?; Ok(format!("push: {b}")) }
        else { seq(plain(cwd, "git", &["push", "-u", "origin", &b]).await, false)?; Ok(format!("push: {b} -> origin/{b}")) }
    }.await)
}
async fn step_pr(cwd: &str, title: &str, body: &str) -> Result<String, String> {
    label("pr", async {
        let b = branch(cwd).await?;
        let args: Vec<&str> = if title.trim().is_empty() { vec!["pr", "create", "--fill", "--head", &b] } else { vec!["pr", "create", "--title", title, "--body", body, "--head", &b] };
        let out = seq(plain(cwd, "gh", &args).await, false)?;
        Ok(format!("pr: {}", last_line(&out)))
    }.await)
}
async fn step_init(cwd: &str) -> Result<String, String> {
    let out = seq(proc("sh", &["-c", INIT], cwd, &[]).await, false)?;
    Ok(format!("{cwd} is a git repository now (commit {out}); new threads get their own worktree"))
}
/// Git.act: one line per step ("commit: <sha> <subject>", "push: <branch>", "pr: <url>"); the first failing step ends it with "error: <step>: ...".
pub async fn act(cwd: &str, action: &str, message: &str, title: &str, body: &str) -> String {
    let steps: &[&str] = match action { "commit" => &["c"], "push" => &["p"], "create_pr" => &["r"], "commit_push" => &["c", "p"], "commit_push_pr" => &["c", "p", "r"], "init" => &["i"], _ => return format!("error: unknown action {action}") };
    let mut log = String::new();
    for s in steps {
        let line = match *s { "c" => step_commit(cwd, message).await, "p" => step_push(cwd).await, "r" => step_pr(cwd, title, body).await, _ => step_init(cwd).await };
        let (l, bad) = match line { Ok(l) => (l, false), Err(e) => (e, true) };
        log = if log.is_empty() { l } else { format!("{log}\n{l}") };
        if bad { return log }
    }
    log
}
pub fn exists(p: &str) -> bool { Path::new(p).exists() }

#[cfg(test)]
mod tests {
    /// Windows hands Git's sh its arguments without braces (carry_braces); the script's prefix gives them back exactly, here run by this machine's sh.
    #[tokio::test] async fn braces_cross_a_windows_sh_as_words_and_come_back_whole() {
        let args = ["rev-parse", "--verify", "abc^{commit}", "@{upstream}", "a b", "", "x}{y", "plain", "100%BPLB%", "%1", "50%", "%%2"];
        let (script, wire) = carry_braces_on(true, "printf '[%s]' \"$@\"", &args);
        assert!(wire.iter().all(|a| !a.contains(['{', '}'])), "nothing with a brace goes over: {wire:?}");
        let w: Vec<&str> = wire.iter().map(String::as_str).collect();
        let r = proc_ro("bash", &[&["-c", script.as_str(), "sh"][..], &w[..]].concat(), ".", &[]).await;
        assert_eq!(r.out, args.iter().map(|a| format!("[{a}]")).collect::<String>(), "{}", r.out);
        let (same, wire) = carry_braces_on(false, "x", &args); assert_eq!((same.as_str(), wire.len()), ("x", args.len())); assert!(wire.iter().any(|a| a.contains('{')), "off Windows nothing changes");
        let (same, _) = carry_braces_on(true, "x", &["no", "braces"]); assert_eq!(same, "x", "no brace, no prefix");
    }
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempStr { crate::plat::tmp::dir_str(&format!("git-{n}")) }
    async fn g(cwd: &str, a: &[&str]) -> Ran { proc("git", a, cwd, &[("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")]).await }
    /// e2e n1110: Commit on a machine where git was never set up put git's ten-line "*** Please tell me who you are." in red in the thread.
    #[test] fn a_commit_without_a_git_identity_says_the_one_thing_to_do() {
        let git = "Author identity unknown\n\n*** Please tell me who you are.\n\nRun\n\n  git config --global user.email \"you@example.com\"\n  git config --global user.name \"Your Name\"\n\nto set your account's default identity.\nOmit --global to set the identity only in this repository.\n\nfatal: unable to auto-detect email address (got 'kostas@KpcO.(none)')";
        let plain = no_identity(git).unwrap();
        assert!(plain.starts_with("git does not know your name and email") && plain.contains("git config --global user.email") && !plain.contains('\n'), "{plain}");
        for other in ["fatal: empty ident name (for <k@h>) not allowed", "fatal: no email was given and auto-detection is disabled"] { assert!(no_identity(other).is_some(), "{other}") }
        for other in ["nothing to commit, working tree clean", "error: pathspec 'x' did not match any file(s) known to git", "fatal: Unable to create '.git/index.lock': File exists."] { assert_eq!(no_identity(other), None, "{other}") }
        assert_eq!(label("commit", Err(format!("error: {plain}"))).unwrap_err(), format!("error: commit: {plain}"));
    }
    #[test] fn b64url_matches_rfc4648() {
        for (s, e) in [("", ""), ("f", "Zg"), ("fo", "Zm8"), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy"), ("t1793832639-1684539", "dDE3OTM4MzI2MzktMTY4NDUzOQ"), ("a?>b", "YT8-Yg")] { assert_eq!(b64url(s), e) }
        assert_eq!(checkpoint_ref("t1", 3), "refs/backplane/checkpoints/dDE/turn/3");
    }
    #[test] fn failed_words() { assert!(failed("error: x")); assert!(failed("a\nerror: b")); assert!(!failed("fine error: x")); assert!(!failed("")) }
    /// The native index seed (index_seed, was scripts/index_seed.sh through sh): the thread's private
    /// index holds exactly what the repository's own does — its write-tree gives the same tree id —
    /// and the real index is never touched (a.txt stays unstaged, new.txt untracked).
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
    // commands/home.rs times out git log / gh pr list: a READ's child must be gone when the future is dropped; a plain call (a write) must outlive the timeout
    #[cfg(target_os = "linux")] fn alive(pid: i32) -> bool { std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(false, |s| !s.contains(") Z ")) }
    #[cfg(target_os = "linux")] async fn gone_within(pid: i32, ms: u64) -> bool { for _ in 0..ms / 25 { if !alive(pid) { return true } tokio::time::sleep(std::time::Duration::from_millis(25)).await } !alive(pid) }
    #[cfg(target_os = "linux")]
    #[tokio::test] async fn a_read_is_killed_by_a_timeout_and_a_write_is_not() {
        let d = tmp("kill"); let (a, b) = (format!("{d}/read.pid"), format!("{d}/write.pid"));
        let script = "echo $$ > \"$0\"; exec sleep $1";
        let t = tokio::time::timeout(std::time::Duration::from_millis(300), read("sh", &["-c", script, &a, "30"], "/", &[])).await; assert!(t.is_err(), "the timeout fired");
        let pid: i32 = std::fs::read_to_string(&a).unwrap().trim().parse().unwrap(); assert!(gone_within(pid, 2000).await, "read child {pid} still running after the timeout");
        let t = tokio::time::timeout(std::time::Duration::from_millis(300), proc("sh", &["-c", script, &b, "2"], "/", &[])).await; assert!(t.is_err());
        let pid: i32 = std::fs::read_to_string(&b).unwrap().trim().parse().unwrap(); assert!(alive(pid), "a plain command must outlive its caller's timeout");
        assert!(gone_within(pid, 5000).await, "and end by itself");
    }
    #[test] fn the_safe_environment_blanks_only_the_repositorys_own_filters_after_the_hubs_settings() {
        // what safe.sh's awk took: the local and worktree scopes' keys, from `<scope>\t<key>` lines; the global, system and command scopes stay
        let l = "local\tfilter.lfs.clean\nglobal\tfilter.lfs.smudge\nworktree\tfilter.x.process\nsystem\tfilter.y.clean\nwarning: something\n";
        assert_eq!(safe_env_of(l), [("GIT_CONFIG_KEY_5", "filter.lfs.clean"), ("GIT_CONFIG_VALUE_5", ""), ("GIT_CONFIG_KEY_6", "filter.x.process"), ("GIT_CONFIG_VALUE_6", ""), ("GIT_CONFIG_COUNT", "7")].map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!(safe_env_of(""), [("GIT_CONFIG_COUNT".to_string(), "5".to_string())], "none: the hub's five");
    }
    #[tokio::test] async fn checkpoints_diff_revert_and_status() {
        let d = tmp("cp"); g(&d, &["init", "-q"]).await; std::fs::write(format!("{d}/a.txt"), "one\n").unwrap(); g(&d, &["add", "."]).await; g(&d, &["commit", "-qm", "i"]).await;
        assert!(is_repo(&d).await); assert_eq!(checkpoint_count(&d, "th").await, 0);
        let c0 = checkpoint_capture(&d, "th", 0).await.unwrap(); assert_eq!(c0.len(), 40);
        assert_eq!(g(&d, &["show", "-s", "--format=%an <%ae> / %cn <%ce>", &c0]).await.out.trim(), "Backplane <backplane@localhost> / Backplane <backplane@localhost>");
        std::fs::write(format!("{d}/a.txt"), "two\n").unwrap(); std::fs::write(format!("{d}/new.txt"), "n\n").unwrap();
        let df = diff(&d, "th", "0", "-1").await; assert!(df.contains("-one") && df.contains("+two") && df.contains("new.txt"), "{df}");
        checkpoint_capture(&d, "th", 1).await.unwrap(); assert_eq!(checkpoint_count(&d, "th").await, 2);
        let d01 = diff(&d, "th", "0", "1").await; assert!(d01.contains("+two"), "{d01}"); assert_eq!(diff(&d, "th", "1", "-1").await, "");
        assert!(status(&d).await.contains("## ")); // the real index was never touched: new.txt is untracked, a.txt unstaged
        assert!(status(&d).await.contains("?? new.txt") && status(&d).await.contains(" M a.txt"));
        assert_eq!(checkpoint_revert(&d, "th", 0).await, ""); assert_eq!(std::fs::read_to_string(format!("{d}/a.txt")).unwrap(), "one\n"); assert!(!Path::new(&format!("{d}/new.txt")).exists());
        assert!(status(&d).await.lines().count() == 1, "HEAD and index unmoved: {}", status(&d).await);
        // a missing checkpoint is an empty diff; outside a repository git's error
        assert_eq!(diff(&d, "other", "0", "-1").await, "");
        let none = tmp("nogit"); assert!(!is_repo(&none).await); assert!(failed(&status(&none).await));
    }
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
        assert_eq!(checkpoint_revert(&w, "th", 0).await, "");
        assert_eq!(std::fs::read_to_string(format!("{w}/code.py")).unwrap(), "one\n");
        assert!(!Path::new(&format!("{w}/a.kicad_pcb")).exists(), "no design file appears in the code worktree");
    }
    /// The cap in the hub (`cap`) prints what diff_cap.sh's awk printed, for small, big, too many and pre-header input.
    #[cfg(unix)] #[tokio::test] async fn the_cap_is_the_scripts_awk() {
        let mut cases: Vec<String> = vec![String::new(), "warning: x\n".into(), "diff --git a/a b/a\nindex 1..2\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-one\n+two\n".into()];
        cases.push(format!("diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1,3 +1,3 @@\n{}", "+y\n-x\n ctx\n".repeat(9000)));
        cases.push((0..160).map(|i| format!("diff --git a/f{i} b/f{i}\n--- a/f{i}\n+++ b/f{i}\n@@ -1 +1 @@\n-{i}\n+{}\n", "z".repeat(i * 7))).collect());
        cases.push((0..40).map(|i| format!("diff --git a/g{i} b/g{i}\nBinary files differ\n@@ -1 +1 @@\n{}", "+w\n".repeat(i * 300))).collect::<String>() + "trailing no newline");
        let d = tmp("capawk");
        for (i, c) in cases.iter().enumerate() {
            let f = format!("{d}/in{i}"); std::fs::write(&f, c).unwrap();
            let script = format!("git() {{ cat \"$1\"; }}; bp_safe() {{ :; }}; {DIFF_CAP}");
            let awk = proc_ro("sh", &["-c", &script, "sh", &f], &d, &[]).await;
            assert_eq!(cap(c.as_bytes()), awk.out, "case {i}");
        }
    }
    #[tokio::test] async fn big_diffs_are_capped() {
        let d = tmp("cap"); g(&d, &["init", "-q"]).await; std::fs::write(format!("{d}/big.txt"), "x\n").unwrap(); g(&d, &["add", "."]).await; g(&d, &["commit", "-qm", "i"]).await;
        checkpoint_capture(&d, "th", 0).await.unwrap();
        std::fs::write(format!("{d}/big.txt"), "y\n".repeat(200_000)).unwrap();
        let df = diff(&d, "th", "0", "-1").await; assert!(df.contains("Too big to show here"), "{}", &df[..df.len().min(300)]); assert!(df.len() < 1000);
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
        let fake = tmp("fakegh"); std::fs::write(format!("{fake}/gh"), "#!/bin/sh\necho creating\necho https://example.invalid/pr/7\n").unwrap();
        use crate::plat::fs::PermissionsExt; std::fs::set_permissions(format!("{fake}/gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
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
    #[tokio::test] async fn stacked_actions_pr_probe() {
        let Ok(d) = std::env::var("BP_STACKED_PR_DIR") else { return };
        assert_eq!(act(&d, "create_pr", "", "", "").await, "pr: https://example.invalid/pr/7");
    }
    #[tokio::test] async fn init_makes_a_repository_only_where_there_is_none() {
        let d = tmp("init"); std::fs::write(format!("{d}/f"), "x").unwrap(); let env = [("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")];
        let r = proc("sh", &["-c", INIT], &d, &env).await; assert_eq!(r.code, 0, "{}", r.out); assert!(is_repo(&d).await);
        let again = proc("sh", &["-c", INIT], &d, &env).await; assert_eq!(again.code, 1); assert!(again.out.contains("already a git repository"));
    }
    /// A project opened through a symlink (macOS: every folder under /tmp and /var): the step and the refs name its top the way it was
    /// opened, as the History compares "<top>/<file>" with the file on show; git alone would say the real path and the bar would be empty.
    #[cfg(unix)] #[tokio::test] async fn a_step_names_the_top_as_the_project_was_opened_through_a_symlink() {
        let real = tmp("step-real"); let home = tmp("step-linkhome"); let reg = format!("{home}/history.trusted");
        let link = format!("{home}/link"); std::os::unix::fs::symlink(&real, &link).unwrap();
        g(&real, &["init", "-q"]).await; std::fs::create_dir_all(format!("{real}/sub")).unwrap(); std::fs::write(format!("{real}/sub/b.kicad_pcb"), "(kicad_pcb)").unwrap();
        for at in [link.clone(), format!("{link}/sub")] {
            let s = step_capture(&at, &format!("th{}", at.len()), &reg).await; let l: Vec<&str> = s.split('\n').collect();
            assert_eq!(l[0].len(), 40, "{s:?}"); assert_eq!(l[3], link, "the top as opened, from {at}"); assert!(std::path::Path::new(l[2]).join("HEAD").exists(), "{s:?}");
            let r = refs(&at, "th").await; assert_eq!(r.lines().nth(1), Some(link.as_str()), "{r:?}");
        }
        let s = step_capture(&real, "th-real", &reg).await; assert_eq!(s.split('\n').nth(3), Some(real.as_str()), "the real path stays the real path");
    }
    /// #2310: the hub's own step (files/stepcap.rs) answers what scripts/step.sh answered in a repository: the same tree, the same
    /// lines and files, the tracked-but-ignored design file and an untracked one, from the top and from a folder below it.
    #[tokio::test] async fn a_step_taken_by_the_hub_is_the_scripts_step() {
        let d = tmp("stepparity"); let home = tmp("stepparityhome"); let reg = format!("{home}/history.trusted");
        g(&d, &["init", "-q"]).await; g(&d, &["config", "core.autocrlf", "false"]).await;
        std::fs::create_dir_all(format!("{d}/hw/x-backups")).unwrap();
        for (f, b) in [("hw/b.kicad_pcb", "(kicad_pcb)"), ("hw/b.kicad_sch", "(kicad_sch)"), ("hw/ign.kicad_pro", "{}"), ("code.py", "x")] { std::fs::write(format!("{d}/{f}"), b).unwrap() }
        std::fs::write(format!("{d}/.gitignore"), "*.kicad_pro\n").unwrap();
        g(&d, &["add", "-A"]).await; g(&d, &["add", "-f", "hw/ign.kicad_pro"]).await; g(&d, &["commit", "-qm", "i"]).await;
        // untracked: a new sheet (stepped), KiCad's backups and autosaves (left out)
        for (f, b) in [("hw/new.kicad_sch", "(new)"), ("hw/x-backups/old.kicad_pcb", "old"), ("hw/b_autosave-1.kicad_sch", "a")] { std::fs::write(format!("{d}/{f}"), b).unwrap() }
        for at in [d.to_string(), format!("{d}/hw")] {
            let (ours, theirs) = (format!("ours{}", at.len()), format!("theirs{}", at.len()));
            for round in 0..3 {
                if round == 2 { std::fs::write(format!("{d}/hw/b.kicad_pcb"), format!("(kicad_pcb {})", at.len())).unwrap() }
                let a = step_capture(&at, &ours, &reg).await;
                let b = sh(STEP, &[&at, &b64url(&theirs), &reg], "/", &[]).await.out;
                if round == 1 { assert_eq!((a.as_str(), b.as_str()), ("", ""), "nothing changed: no step"); continue }
                let (la, lb): (Vec<&str>, Vec<&str>) = (a.splitn(5, '\n').collect(), b.splitn(5, '\n').collect());
                assert_eq!(la.len(), 5, "{a:?}"); assert_eq!(la[0].len(), 40);
                assert_eq!((la[2], la[3], la[4]), (lb[2], lb[3], lb[4]), "git dir, top and files: {a:?} / {b:?}");
                let tree = |c: &str| { let (d, c) = (d.to_string(), c.to_string()); async move { g(&d, &["rev-parse", &format!("{c}^{{tree}}")]).await.out } };
                assert_eq!(tree(la[0]).await, tree(lb[0]).await, "the same files in the step");
                if round == 0 { assert!(la[1].is_empty() && la[4].contains("ign.kicad_pro") && la[4].contains("new.kicad_sch") && !la[4].contains("backups") && !la[4].contains("autosave"), "{a:?}") }
                else { assert!(la[1].len() == 40 && la[4].starts_with("M\0") && la[4].contains("b.kicad_pcb\0") && !la[4].contains("sch"), "only the board changed: {a:?}") }
            }
        }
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
        assert_eq!(dirs_of(&d).await.unwrap().object_format, "sha1");
        let s256 = tmp("sha256"); if g(&s256, &["init", "-q", "--object-format=sha256"]).await.code == 0 { assert_eq!(dirs_of(&s256).await.unwrap().object_format, "sha256") }
    }
    /// #2310: a folder's repository folders are kept, and given up when a folder between it and the top becomes a repository of its own,
    /// or the repository goes; HEAD is read from its file as git would read it.
    #[tokio::test] async fn the_repository_folders_are_kept_until_they_change() {
        let d = tmp("dirskept"); g(&d, &["init", "-q", "-b", "main"]).await; std::fs::create_dir_all(format!("{d}/a/b")).unwrap();
        let sub = format!("{d}/a/b");
        let one = dirs_of(&sub).await.unwrap(); assert_eq!(dirs_kept(&sub), Some(one.clone()));
        assert!(is_repo(&sub).await);
        g(&format!("{d}/a"), &["init", "-q"]).await;
        assert_eq!(dirs_kept(&sub), None, "a repository between: asked again");
        let two = dirs_of(&sub).await.unwrap(); assert_ne!(one.common, two.common); assert!(two.top.ends_with("/a"), "{two:?}");
        std::fs::remove_dir_all(format!("{d}/a/.git")).unwrap(); assert_eq!(dirs_kept(&sub), None);
        // HEAD: unborn, on a branch, detached
        let rp = |d: String| async move { g(&d, &["rev-parse", "-q", "--verify", "HEAD"]).await.out.trim().to_string() };
        let head_line = |r: String| r.lines().find(|l| l.starts_with("head\t")).map(|l| l[5..].to_string()).unwrap_or_default();
        assert_eq!(head_line(refs(&d, "th").await), "", "unborn: no head line");
        std::fs::write(format!("{d}/f"), "1").unwrap(); g(&d, &["add", "-A"]).await; g(&d, &["commit", "-qm", "1"]).await;
        assert_eq!(head_file(&dirs_of(&d).await.unwrap()), HeadFile::On("refs/heads/main".into()));
        assert_eq!(head_line(refs(&d, "th").await), format!("HEAD\t{}", rp(d.to_string()).await));
        let first = rp(d.to_string()).await;
        std::fs::write(format!("{d}/f"), "2").unwrap(); g(&d, &["commit", "-qam", "2"]).await; g(&d, &["update-ref", "refs/remotes/origin/main", &first]).await;
        g(&d, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]).await;
        let r = refs(&d, "th").await; assert!(r.contains(&format!("base\torigin/main\t{first}\n")), "{r}");
        assert!(refs(&d, "th").await.contains(&format!("base\torigin/main\t{first}\n")), "the kept merge base");
        g(&d, &["checkout", "-q", "--detach", &first]).await;
        assert_eq!(head_file(&dirs_of(&d).await.unwrap()), HeadFile::Detached(first.clone()));
        assert_eq!(head_line(refs(&d, "th").await), format!("HEAD\t{first}"));
    }
    #[tokio::test] async fn steps_refs_and_show() {
        let d = tmp("step"); let home = tmp("stephome"); let reg = format!("{home}/history.trusted");
        g(&d, &["init", "-q"]).await;
        assert_eq!(step_capture(&d, "th", &reg).await, ""); // no KiCad files: left at once
        std::fs::write(format!("{d}/b.kicad_pcb"), "(kicad_pcb)").unwrap();
        let s1 = step_capture(&d, "th", &reg).await; let l: Vec<&str> = s1.split('\n').collect();
        assert_eq!(l[0].len(), 40); assert_eq!(l[1], ""); assert!(l[2].ends_with(".git")); assert!(l[3].len() > 1 && s1.contains("b.kicad_pcb"), "{s1:?}");
        assert_eq!(step_capture(&d, "th", &reg).await, ""); // nothing changed
        std::fs::write(format!("{d}/b.kicad_pcb"), "(kicad_pcb 2)").unwrap();
        let s2 = step_capture(&d, "th", &reg).await; assert_eq!(s2.split('\n').nth(1).unwrap(), l[0]);
        let r = refs(&d, "th").await; assert!(r.lines().nth(0).unwrap().ends_with(".git") && r.contains("\n") );
        let dirs = repo_dirs(&d).await; let dl: Vec<&str> = dirs.lines().collect();
        assert_eq!(dl.len(), 2, "{dirs:?}");
        assert_eq!(dl[0], r.lines().nth(0).unwrap()); assert_eq!(dl[1], r.lines().nth(1).unwrap());
        let gd = l[2]; assert_eq!(show(gd, &format!("{}:b.kicad_pcb", l[0])).await.unwrap(), b"(kicad_pcb)"); assert!(show(gd, "nope:x").await.is_none());
        // a folder outside git keeps its steps in .backplane/history.git
        let f = tmp("shadow"); std::fs::write(format!("{f}/s.kicad_sch"), "(kicad_sch)").unwrap();
        let s3 = step_capture(&f, "th", &reg).await; assert!(s3.contains(".backplane/history.git"), "{s3:?}"); assert!(Path::new(&format!("{f}/.backplane/history.git")).exists());
        // an untrusted history.git (one a zip could ship) is moved aside, not used
        let z = tmp("zip"); std::fs::write(format!("{z}/s.kicad_sch"), "(s)").unwrap(); std::fs::create_dir_all(format!("{z}/.backplane/history.git")).unwrap();
        let s4 = step_capture(&z, "th", &reg).await; assert!(s4.contains(".backplane/history.git") && std::fs::read_dir(format!("{z}/.backplane")).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("untrusted")), "{s4:?}");
    }
    /// A step holds Altium's documents too, but not Altium's own History/ backups; a KiCad file in a folder named History is still the project's.
    #[tokio::test] async fn steps_take_altium_files_but_not_altiums_history() {
        let d = tmp("stepalt"); let home = tmp("stepalthome"); let reg = format!("{home}/history.trusted");
        g(&d, &["init", "-q"]).await;
        for (f, b) in [("hw/Board.PcbDoc", "b"), ("hw/Top.SchDoc", "s"), ("hw/Thing.PrjPcb", "p"), ("hw/History/Top~1.SchDoc", "old"), ("History/x.kicad_sch", "(kicad_sch)")] {
            let p = format!("{d}/{f}"); std::fs::create_dir_all(Path::new(&p).parent().unwrap()).unwrap(); std::fs::write(&p, b).unwrap();
        }
        let s = step_capture(&d, "th", &reg).await; let l: Vec<&str> = s.split('\n').collect(); assert_eq!(l[0].len(), 40, "{s:?}");
        let gd = l[2]; let has = |f: &str| { let (gd, c) = (gd.to_string(), l[0].to_string()); let f = f.to_string(); async move { show(&gd, &format!("{c}:{f}")).await.is_some() } };
        for f in ["hw/Board.PcbDoc", "hw/Top.SchDoc", "hw/Thing.PrjPcb", "History/x.kicad_sch"] { assert!(has(f).await, "{f} in the step") }
        assert!(!has("hw/History/Top~1.SchDoc").await, "Altium's backup is not");
        // a KiCad-only folder still steps as before (no Altium pattern makes git refuse)
        let k = tmp("stepkicad"); g(&k, &["init", "-q"]).await; std::fs::write(format!("{k}/b.kicad_pcb"), "(kicad_pcb)").unwrap();
        assert_eq!(step_capture(&k, "th", &reg).await.split('\n').next().unwrap().len(), 40);
    }
    #[tokio::test] async fn a_registered_history_stays_when_its_device_number_changes() {
        let f = tmp("remount"); let home = tmp("remounthome"); let reg = format!("{home}/history.trusted");
        std::fs::write(format!("{f}/s.kicad_sch"), "(kicad_sch)").unwrap();
        let s1 = step_capture(&f, "th", &reg).await; let c1 = s1.split('\n').next().unwrap().to_string(); assert_eq!(c1.len(), 40, "{s1:?}");
        // after a reboot the same folder may sit on another device number (btrfs): only the inode and the path name it
        let line = std::fs::read_to_string(&reg).unwrap(); let (dev_ino, path) = line.trim_end().split_once(' ').unwrap();
        std::fs::write(&reg, format!("{}:{} {path}\n", "999", dev_ino.split_once(':').unwrap().1)).unwrap();
        std::fs::write(format!("{f}/s.kicad_sch"), "(kicad_sch 2)").unwrap();
        let s2 = step_capture(&f, "th", &reg).await;
        assert_eq!(s2.split('\n').nth(1).unwrap(), c1, "the next step follows the last: {s2:?}");
        assert!(!std::fs::read_dir(format!("{f}/.backplane")).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("untrusted")), "not moved aside");
        // another folder's inode on that path is still not trusted
        std::fs::write(&reg, format!("1:1 {path}\n")).unwrap(); std::fs::write(format!("{f}/s.kicad_sch"), "(kicad_sch 3)").unwrap();
        let _ = step_capture(&f, "th", &reg).await;
        assert!(std::fs::read_dir(format!("{f}/.backplane")).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("untrusted")));
    }
    // Copy.write: a copy runs only what a caller listed as a read; everything else is refused, whatever it is
    /// #1108/#1110: a read under a limit is killed at it, and answers 124, however long the child would have run.
    #[tokio::test(flavor = "multi_thread")] async fn a_read_past_its_limit_is_killed() {
        let d = crate::plat::tmp::dir("git-read-within"); let pidf = d.join("pid"); let pf = pidf.to_string_lossy().into_owned();
        let t0 = std::time::Instant::now();
        // On Windows (Git for Windows / MSYS2), `$$` is the MSYS2 POSIX PID rather than the Win32 PID that `plat::proc::alive` checks;
        // `/proc/$$/winpid` holds the real Windows PID and is absent on Unix, where `$$` is the OS PID.
        let r = read_within(std::time::Duration::from_millis(800), "sh", &["-c", "p=; { read -r p < /proc/$$/winpid; } 2>/dev/null || true; [ -n \"$p\" ] || p=$$; echo \"$p\" > \"$1\"; exec sleep 30", "sh", &pf], "/", &[]).await;
        assert_eq!(r.code, 124, "{}", r.out); assert!(t0.elapsed() < std::time::Duration::from_secs(5));
        let pid: u32 = std::fs::read_to_string(&pidf).expect("child wrote its pid file before timeout").trim().parse().unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while crate::plat::proc::alive(pid) && std::time::Instant::now() < end { tokio::time::sleep(std::time::Duration::from_millis(50)).await }
        assert!(!crate::plat::proc::alive(pid), "the child (pid {pid}) was killed");
        assert_eq!(read_within(std::time::Duration::from_secs(10), "sh", &["-c", "echo ok"], "/", &[]).await.out.trim(), "ok");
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
                      index_seed(&cwd, "i").await.map_or_else(|e| Ran { code: 126, out: e }, |_| Ran { code: 0, out: String::new() }),
                      snapshot(&cwd, "t").await.map_or_else(|e| Ran { code: 126, out: e }, |s| Ran { code: 0, out: s }),
                      checkpoint_capture(&cwd, "t", 0).await.map_or_else(|e| Ran { code: 126, out: e }, |s| Ran { code: 0, out: s }),
                      step_init(&cwd).await.map_or_else(|e| Ran { code: 126, out: e }, |s| Ran { code: 0, out: s })] { assert_eq!(r.code, 126, "{}", r.out); }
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

    #[tokio::test] async fn git_probe_not_found_reports_not_installed() {
        let missing = "/nonexistent-dir-backplane-test/git-does-not-exist";
        let res = probe_git_cmd(missing, std::time::Duration::from_secs(2), false, false).await;
        assert_eq!(res, GitProbe::NotInstalled);
    }

    #[tokio::test] async fn git_probe_not_found_when_previously_succeeded_or_present_is_transient() {
        let missing = "/nonexistent-dir-backplane-test/git-does-not-exist";
        // Previously succeeded in this hub session -> must NOT claim NotInstalled
        match probe_git_cmd(missing, std::time::Duration::from_secs(2), false, true).await {
            GitProbe::TransientError { reason, known_installed } => {
                assert!(known_installed, "previously_succeeded implies known_installed");
                assert!(reason.contains("failed to start"), "{reason}");
            }
            other => panic!("expected TransientError, got {other:?}"),
        }
        // Binary exists on disk -> must NOT claim NotInstalled
        match probe_git_cmd(missing, std::time::Duration::from_secs(2), true, false).await {
            GitProbe::TransientError { reason, known_installed } => {
                assert!(known_installed, "binary_exists implies known_installed");
                assert!(reason.contains("failed to start"), "{reason}");
            }
            other => panic!("expected TransientError, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")] async fn git_probe_timeout_retries_once_and_recovers() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::plat::tmp::dir("git-probe-retry-ok");
        let count_file = d.join("count");
        let script_path = d.join("fake-git");
        let body = format!(
            "#!/bin/sh\n\
             n=0\n\
             [ -f \"{cf}\" ] && n=$(cat \"{cf}\")\n\
             n=$((n + 1))\n\
             echo \"$n\" > \"{cf}\"\n\
             if [ \"$n\" -eq 1 ]; then exec sleep 5; fi\n\
             echo \"git version 2.56.1.windows.1\"\n",
            cf = count_file.display()
        );
        std::fs::write(&script_path, body).unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let res = probe_git_cmd(
            &script_path.to_string_lossy(),
            std::time::Duration::from_millis(300),
            true,
            false,
        ).await;
        assert_eq!(res, GitProbe::Ok { version: "2.56.1".into() });
        assert_eq!(std::fs::read_to_string(&count_file).unwrap().trim(), "2", "retried once after first timeout");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")] async fn git_probe_timeout_twice_reports_transient_error_not_missing() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::plat::tmp::dir("git-probe-timeout-twice");
        let count_file = d.join("count");
        let script_path = d.join("fake-git");
        let body = format!(
            "#!/bin/sh\n\
             n=0\n\
             [ -f \"{cf}\" ] && n=$(cat \"{cf}\")\n\
             n=$((n + 1))\n\
             echo \"$n\" > \"{cf}\"\n\
             exec sleep 5\n",
            cf = count_file.display()
        );
        std::fs::write(&script_path, body).unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let res = probe_git_cmd(
            &script_path.to_string_lossy(),
            std::time::Duration::from_millis(250),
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
        assert_eq!(std::fs::read_to_string(&count_file).unwrap().trim(), "2", "attempted twice");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")] async fn git_probe_nonzero_exit_reports_transient_error_not_missing() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::plat::tmp::dir("git-probe-nonzero");
        let script_path = d.join("fake-git");
        std::fs::write(&script_path, "#!/bin/sh\necho \"antivirus lock busy\" >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let res = probe_git_cmd(
            &script_path.to_string_lossy(),
            std::time::Duration::from_secs(2),
            true,
            false,
        ).await;
        match res {
            GitProbe::TransientError { reason, known_installed } => {
                assert!(known_installed);
                assert!(reason.contains("exit") && reason.contains("antivirus lock busy"), "{reason}");
            }
            other => panic!("expected TransientError, got {other:?}"),
        }
    }
    #[test] fn needs_safe_env_skips_plumbing_and_keeps_filter_commands() {
        assert!(!needs_safe_env(&["rev-parse", "--absolute-git-dir"]));
        assert!(!needs_safe_env(&["-c", "core.quotepath=false", "ls-files", "-t", "-z"]));
        assert!(!needs_safe_env(&["for-each-ref", "refs/heads"]));
        assert!(!needs_safe_env(&["write-tree"]));
        assert!(!needs_safe_env(&["commit-tree", "abc"]));
        assert!(!needs_safe_env(&["update-ref", "refs/x", "abc"]));
        assert!(!needs_safe_env(&["cat-file", "-p", "HEAD"]));
        assert!(needs_safe_env(&["cat-file", "--filters", "HEAD:a"]));
        assert!(needs_safe_env(&["hash-object", "file"]));
        assert!(needs_safe_env(&["add", "-A"]));
        assert!(needs_safe_env(&["-c", "core.quotepath=false", "status", "--porcelain=v1"]));
        assert!(needs_safe_env(&["read-tree", "-u", "--reset", "abc"]));
        assert!(needs_safe_env(&["-c", "core.ignorestat=false", "update-index", "-z", "--index-info"]));
    }
    #[test] fn parse_ls_files_tagged_stage_extracts_index_info_and_skip_worktree() {
        let raw = b"H 100644 1111111111111111111111111111111111111111 0\tcode.py\0S 100644 2222222222222222222222222222222222222222 0\thw/board.kicad_pcb\0";
        let (info, skip) = parse_ls_files_tagged_stage(raw);
        assert_eq!(info, b"100644 1111111111111111111111111111111111111111 0\tcode.py\0100644 2222222222222222222222222222222222222222 0\thw/board.kicad_pcb\0");
        assert_eq!(skip, vec!["hw/board.kicad_pcb".to_string()]);
    }
    #[tokio::test] async fn native_refs_lists_head_base_branches_tags_commits_and_non_repo_fallback() {
        let d = tmp("refs-native");
        g(&d, &["init", "-q", "-b", "main"]).await;
        std::fs::write(format!("{d}/b.kicad_pcb"), "(kicad_pcb v1)").unwrap();
        g(&d, &["add", "."]).await; g(&d, &["commit", "-qm", "initial board"]).await;
        g(&d, &["tag", "v0.1"]).await;
        g(&d, &["checkout", "-qb", "feat"]).await;
        std::fs::write(format!("{d}/b.kicad_pcb"), "(kicad_pcb v2)").unwrap();
        g(&d, &["add", "."]).await; g(&d, &["commit", "-qm", "update board"]).await;
        checkpoint_capture(&d, "th1", 0).await.unwrap();

        let r = refs(&d, "th1").await;
        let ls: Vec<&str> = r.lines().collect();
        assert!(ls[0].ends_with(".git"), "git dir: {r:?}");
        assert!(ls.iter().any(|l| l.starts_with("head\tHEAD\t")), "{r:?}");
        assert!(ls.iter().any(|l| l.starts_with("base\tmain\t")), "merge-base vs main: {r:?}");
        assert!(ls.iter().any(|l| l.starts_with("branch\tfeat\t")), "{r:?}");
        assert!(ls.iter().any(|l| l.starts_with("branch\tmain\t")), "{r:?}");
        assert!(ls.iter().any(|l| l.starts_with("tag\tv0.1\t")), "{r:?}");
        assert!(ls.iter().any(|l| l.starts_with("commit\t") && l.contains("update board")), "{r:?}");
        assert!(ls.iter().any(|l| l.starts_with("turn\trefs/backplane/checkpoints/")), "{r:?}");

        let outside = tmp("refs-nogit");
        let nr = refs(&outside, "th1").await;
        assert!(nr.contains("/.backplane/history.git\n"), "non-repo fallback: {nr:?}");
    }
}
