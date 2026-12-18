//! The OS sandbox an agent CLI is started in: Bubblewrap and Landlock on Linux, Seatbelt on macOS, a restricted low-integrity token in a
//! Job Object on Windows. The hub decides (`policy`), asks the machine what it can enforce (`probe`), says what a launch will really
//! get (`status`: never "enforced" for something the machine cannot do) and builds the launcher that goes in front of the agent's
//! own command line (`launch`). agents/proc.rs `spawn_with` puts it there, below the copy guard, so the guard still judges the agent.
//!
//! What each profile promises, on every system:
//! - Workspace: the agent writes only the project (its worktree, the project's folder, the repository they share), its own state
//!   folders, temporary folders and the extra folders the person added. It reads everything. Logins and keys are never writable.
//! - Strict: the same writes; it reads only the system, its toolchains, the project and added folders. The rest of the home folder,
//!   logins and keys included, is not there. A machine that cannot enforce this starts no agent (fail closed).
//! - Network off: no network but the hub's own loopback port where the system can leave one open.
pub mod policy;
pub mod probe;
pub mod linux;
pub mod seatbelt;
pub mod win;
pub mod exec;
pub mod bridge;
pub mod view;
pub mod rpc;
#[cfg(all(test, unix))]
pub(crate) mod live_tests;

pub use policy::{Policy, Profile};
use std::path::{Path, PathBuf};

/// What enforces a launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mechanism { BwrapLandlock, Bwrap, Landlock, Seatbelt, WindowsToken, None }
impl Mechanism {
    /// The word on the badge and in every client.
    pub fn id(self) -> &'static str { match self { Mechanism::BwrapLandlock => "bwrap+landlock", Mechanism::Bwrap => "bwrap", Mechanism::Landlock => "landlock", Mechanism::Seatbelt => "seatbelt", Mechanism::WindowsToken => "restricted token", Mechanism::None => "none" } }
}

/// What the machine can enforce (probe.rs fills it by trying, not by looking for files).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub os: String,
    /// bwrap's path, when one was found.
    pub bwrap: Option<PathBuf>, pub bwrap_version: String,
    /// A real `bwrap` run with the namespaces a launch uses came back 0; else what it said.
    pub bwrap_works: bool, pub bwrap_error: String,
    /// The same with `--unshare-net`.
    pub bwrap_net: bool,
    /// Landlock's ABI (0: the kernel has none or it is not switched on), and why it is 0.
    pub landlock_abi: i32, pub landlock_error: String,
    /// macOS: `sandbox-exec` applied a profile to a real child.
    pub seatbelt: bool, pub seatbelt_error: String,
    /// Windows: a restricted low-integrity token could be made.
    pub win_token: bool, pub win_error: String,
    /// This hub's own program, which applies Landlock (Linux) or starts the restricted child (Windows).
    pub helper: Option<PathBuf>,
    pub kernel: String,
}
impl Caps {
    pub fn mechanism(&self) -> Mechanism {
        match self.os.as_str() {
            "linux" => match (self.bwrap_works && self.bwrap.is_some(), self.landlock_abi >= 1 && self.helper.is_some()) { (true, true) => Mechanism::BwrapLandlock, (true, false) => Mechanism::Bwrap, (false, true) => Mechanism::Landlock, _ => Mechanism::None },
            "macos" => if self.seatbelt { Mechanism::Seatbelt } else { Mechanism::None },
            "windows" => if self.win_token && self.helper.is_some() { Mechanism::WindowsToken } else { Mechanism::None },
            _ => Mechanism::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No sandbox was asked for.
    Off,
    /// Everything the profile promises is enforced by the system.
    Enforced,
    /// The agent runs, with less than the profile promises (`gaps` says what); only ever in Workspace.
    Degraded,
    /// Strict cannot be kept: no agent starts.
    Blocked,
}
impl State { pub fn id(self) -> &'static str { match self { State::Off => "off", State::Enforced => "enforced", State::Degraded => "degraded", State::Blocked => "blocked" } } }

/// What a launch under `policy` really gets on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status { pub profile: Profile, pub net: bool, pub mechanism: Mechanism, pub state: State, /* each promise the machine cannot keep, as a sentence */ pub gaps: Vec<String> }
impl Status {
    /// The badge's word: the mechanism that is really in force, "off", "not sandboxed" or "blocked".
    pub fn badge(&self) -> &'static str {
        match self.state { State::Off => "off", State::Blocked => "blocked", _ if self.mechanism == Mechanism::None => "not sandboxed", _ => self.mechanism.id() }
    }
}

/// `policy` against what the machine can do. Pure, so the badge and the launch can never disagree: both ask this.
pub fn status(policy: &Policy, caps: &Caps) -> Status {
    let m = caps.mechanism();
    if policy.profile == Profile::Off { return Status { profile: Profile::Off, net: policy.net, mechanism: Mechanism::None, state: State::Off, gaps: vec![] } }
    let mut gaps: Vec<String> = vec![];
    match m {
        Mechanism::None => gaps.push(format!("This machine has no working sandbox: {}", probe::why_none(caps))),
        Mechanism::BwrapLandlock | Mechanism::Seatbelt => {}
        Mechanism::Bwrap => {}
        Mechanism::Landlock => {
            if !policy.net && caps.landlock_abi < 4 { gaps.push(format!("The network cannot be turned off: Bubblewrap does not work here ({}) and this kernel's Landlock (ABI {}) has no network rules.", probe::short_error(&caps.bwrap_error), caps.landlock_abi)) }
            else if !policy.net { gaps.push(format!("Only TCP is blocked, not UDP: Bubblewrap does not work here ({}), and Landlock alone has no rule for UDP.", probe::short_error(&caps.bwrap_error))) }
        }
        Mechanism::WindowsToken => {
            if policy.profile == Profile::Strict { gaps.push("Windows' restricted token stops writes, not reads: the rest of your user folder stays readable.".into()) }
            if !policy.net { gaps.push("The network cannot be turned off for one program on Windows without administrator rights.".into()) }
        }
    }
    if m == Mechanism::Bwrap && !policy.net && !caps.bwrap_net { gaps.push("The network cannot be turned off: Bubblewrap could not make a network namespace here.".into()) }
    if m == Mechanism::BwrapLandlock && !policy.net && !caps.bwrap_net && caps.landlock_abi < 4 { gaps.push("The network cannot be turned off: Bubblewrap could not make a network namespace here.".into()) }
    let state = if gaps.is_empty() { State::Enforced } else if policy.profile == Profile::Strict { State::Blocked } else { State::Degraded };
    Status { profile: policy.profile, net: policy.net, mechanism: m, state, gaps }
}

/// Everything one launch may touch, as real paths that exist (a rule or a mount on a path that is not there is an error on every system).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spec {
    pub strict: bool, pub net: bool,
    /// Folders and files the agent writes: the workspace, its state, extra folders.
    pub rw: Vec<PathBuf>,
    /// Temporary folders: shared and writable in Workspace; Strict gets private ones in their place.
    pub tmp: Vec<PathBuf>,
    /// Strict: what it reads beside the system (toolchains, the hub's files for it, extra folders). Workspace reads everything.
    pub ro: Vec<PathBuf>,
    /// Logins and keys that exist: read-only in Workspace even inside a writable folder, absent in Strict.
    pub deny: Vec<PathBuf>,
    /// What no agent reads in any profile: the hub's vault.
    pub hide: Vec<PathBuf>,
    pub home: PathBuf, pub cwd: PathBuf,
    /// The hub's loopback port (its MCP endpoint), left reachable when the network is off where the system can.
    pub hub_port: Option<u16>,
    /// The socket file that leads to the hub's port (bridge.rs), for a launch whose network is off in a namespace of its own.
    pub bridge: Option<PathBuf>,
}

/// The launcher to put in front of an agent's command line, and what the child's environment needs with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch { pub prefix: Vec<String>, pub env: Vec<(String, String)>, pub status: Status }

/// A path as the kernel names it; None when it does not exist.
pub fn real(p: &Path) -> Option<PathBuf> { std::fs::canonicalize(p).ok() }
fn push_real(out: &mut Vec<PathBuf>, p: &Path) { if let Some(r) = real(p) { if !out.contains(&r) { out.push(r) } } }

/// Folders under the home an agent CLI keeps its own state in (sessions, logins, caches): writable in every profile, made when missing
/// only by the CLI itself. A file here (`.claude.json`) is given as a file.
pub const STATE_DIRS: &[&str] = &[".claude", ".claude.json", ".claude.json.backup", ".codex", ".grok", ".gemini", ".antigravity", ".pi", ".omp", ".opencode", ".muse", ".config/claude", ".config/opencode", ".config/codex", ".config/grok", ".config/muse", ".config/agy",
    ".local/share/claude", ".local/share/opencode", ".local/state/claude", ".local/state/opencode", ".local/share/pi", ".cache", ".npm", ".bun/install", ".cargo/registry", ".cargo/git", ".rustup/downloads", ".rustup/tmp", ".gradle", ".m2", ".cache/go-build", "go/pkg",
    "Library/Caches", "Library/Application Support/Claude", "Library/Application Support/claude", "Library/Application Support/codex", "Library/Application Support/opencode", "Library/Logs", "AppData/Local/Temp", "AppData/Roaming/Claude", "AppData/Local/claude", "AppData/Roaming/npm-cache", "AppData/Local/npm-cache"];
/// Folders under the home that hold programs and their settings: readable in Strict (which hides the rest of the home).
pub const TOOL_DIRS: &[&str] = &[".cargo", ".rustup", ".nvm", ".bun", ".deno", ".volta", ".pyenv", ".rbenv", ".asdf", ".sdkman", ".local/bin", ".local/lib", ".local/share/fnm", ".local/share/pnpm", ".local/share/pi-node", ".local/share/mise", ".local/opt", ".npm-global", "go",
    ".gitconfig", ".config/git", ".gitignore", ".gitignore_global", ".tool-versions", ".profile", ".bashrc", ".zshrc", ".zshenv", ".inputrc", ".editorconfig", ".config/kicad", ".local/share/kicad", "Library/pnpm", "Library/Application Support/fnm", "Library/Preferences/kicad"];
/// Variables whose value is a folder the child was given to keep state or caches in: writable.
/// The variables of [`STATE_ENV`] the hub sets for its children itself: read from the launch, never from the hub's own environment.
pub const HUB_SET_ENV: &[&str] = &["PYTHONPYCACHEPREFIX", "PYTHONUSERBASE"];
pub const STATE_ENV: &[&str] = &["CLAUDE_CONFIG_DIR", "CODEX_HOME", "PYTHONPYCACHEPREFIX", "PYTHONUSERBASE", "CARGO_TARGET_DIR", "XDG_CACHE_HOME", "XDG_STATE_HOME", "GOCACHE", "GOMODCACHE", "npm_config_cache", "BUN_INSTALL_CACHE_DIR", "SCCACHE_DIR", "KICAD_DOCUMENTS_HOME"];

/// The repository a worktree shares with its main checkout (`<dir>/.git` a file naming `gitdir:`), and for a plain checkout nothing
/// (its `.git` folder is inside the workspace already). Git writes objects, refs and the worktree's index there. The file is the
/// project's own word, so it is believed only as far as the repository agrees: see `worktree_repo`.
pub fn git_dirs(cwd: &Path) -> Vec<PathBuf> {
    let mut d = Some(cwd);
    while let Some(dir) = d {
        let dot = dir.join(".git");
        if dot.is_file() { return worktree_repo(&dot).into_iter().collect() }
        if dot.is_dir() { break }
        d = dir.parent();
    }
    vec![]
}
/// The repository behind a worktree's `.git` file, only when it is one: the folder it names is `<repository>/worktrees/<name>`, that
/// folder's own `gitdir` names this very file back (git writes it; a project cannot write it into a folder that is not its own), its
/// `commondir` if any says the same repository, and the repository has objects and a HEAD. So a `.git` file that names `~/.ssh`, or a
/// folder of the project's own making whose `commondir` climbs to the home folder, opens nothing.
fn worktree_repo(dot: &Path) -> Option<PathBuf> {
    let at = |base: &Path, t: &str| { let t = t.trim(); if Path::new(t).is_absolute() { PathBuf::from(t) } else { base.join(t) } };
    let named = std::fs::read_to_string(dot).ok()?.lines().find_map(|l| l.strip_prefix("gitdir:").map(|x| x.trim().to_string()))?;
    let g = real(&at(dot.parent()?, &named))?;
    let back = real(&at(&g, &std::fs::read_to_string(g.join("gitdir")).ok()?))?;
    if back != real(dot)? || g.parent()?.file_name()? != "worktrees" { return None }
    let repo = g.parent()?.parent()?.to_path_buf();
    if let Ok(c) = std::fs::read_to_string(g.join("commondir")) { if real(&at(&g, &c))? != repo { return None } }
    (repo.join("objects").is_dir() && repo.join("HEAD").is_file()).then_some(repo)
}

/// What a launch needs to know of the hub and the thread.
pub struct Ctx<'a> {
    /// The thread's working folder and its project's folder (the same for a thread in the main checkout).
    pub cwd: &'a Path, pub project_root: Option<&'a Path>,
    /// The person's home as the child sees it, and the hub's own home.
    pub home: &'a Path, pub hub_home: &'a Path,
    /// The child's own variables (the hub's `env` for it): the state folders among them become writable.
    pub env: &'a [(String, String)],
    /// Folders the agent's programs are found in (its PATH), and other things of the hub's the agent reads (skills, bundled files).
    pub path_dirs: &'a [PathBuf], pub hub_reads: &'a [PathBuf],
    pub hub_port: Option<u16>,
    /// The socket file that leads to `hub_port` (bridge::outside), when the hub has one.
    pub bridge: Option<&'a Path>,
    /// This thread's own temporary folder (`private_tmp`), for a sandbox that cannot give the agent a /tmp of its own (all but bwrap).
    pub tmp: Option<&'a Path>,
    /// The agent's own program (after npm shims are resolved).
    pub program: &'a Path,
}

fn env_tmp() -> Vec<PathBuf> { let mut v = vec![]; if cfg!(windows) { push_real(&mut v, &std::env::temp_dir()) } else { for p in ["/tmp", "/var/tmp"] { push_real(&mut v, Path::new(p)) } if let Some(t) = std::env::var_os("TMPDIR").filter(|t| !t.is_empty()) { push_real(&mut v, Path::new(&t)) } if cfg!(target_os = "macos") { push_real(&mut v, &std::env::temp_dir()) } } v }

/// macOS: the temporary folder the system keeps for this user alone (`getconf DARWIN_USER_TEMP_DIR`, what TMPDIR is at login): a folder under
/// /var/folders that is this user's and closed to everyone else. None anywhere else, and none when the hub's TMPDIR was set to another place.
#[cfg(target_os = "macos")]
pub fn user_tmp() -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let t = real(&std::env::temp_dir())?; let m = std::fs::metadata(&t).ok()?;
    let me = std::fs::metadata(crate::plat::dirs::home_or_empty()).map(|h| h.uid()).ok()?;
    (t.starts_with("/private/var/folders") && m.is_dir() && m.uid() == me && m.mode() & 0o077 == 0).then_some(t)
}
#[cfg(not(target_os = "macos"))]
pub fn user_tmp() -> Option<PathBuf> { None }
/// Temporary folders an agent may be given: never one that is, or holds, the person's home or the hub's (a TMPDIR set to the home
/// folder, or to a folder above it, would open everything the sandbox closes).
pub fn safe_tmp(tmp: Vec<PathBuf>, home: &Path, hub_home: Option<&Path>) -> Vec<PathBuf> {
    tmp.into_iter().filter(|t| t.parent().is_some() && !home.starts_with(t) && !hub_home.is_some_and(|h| h.starts_with(t))).collect()
}
/// The machine's shared temporary folders, which bwrap replaces with the agent's own.
pub const SHARED_TMP: &[&str] = &["/tmp", "/var/tmp"];
/// A temporary folder of this thread's own, made if it is not there: in the system's temporary folder (short, for the sockets tools
/// put there), and only a real folder of this user's that no one else can enter; else under the hub's home.
pub fn private_tmp(hub_home: &Path, thread: &str) -> Option<PathBuf> {
    let name: String = thread.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).take(64).collect();
    if name.is_empty() { return None }
    let mine = |d: &Path| -> bool {
        match std::fs::symlink_metadata(d) { Ok(m) if !m.is_dir() => return false, Ok(_) => {}, Err(_) => if make_private(d).is_err() { return false } }
        let Ok(m) = std::fs::symlink_metadata(d) else { return false };
        #[cfg(unix)] { use std::os::unix::fs::MetadataExt; let me = std::fs::metadata(hub_home).map(|h| h.uid()).ok(); if !m.is_dir() || Some(m.uid()) != me || m.mode() & 0o077 != 0 { return false } }
        m.is_dir()
    };
    let first = std::env::temp_dir().join(format!("backplane-agent-{name}"));
    let second = hub_home.join("sandbox").join("tmp").join(&name);
    [first, second].into_iter().find(|d| mine(d)).and_then(|d| real(&d))
}
fn make_private(d: &Path) -> std::io::Result<()> {
    if let Some(p) = d.parent() { std::fs::create_dir_all(p)? }
    #[cfg(unix)] { use std::os::unix::fs::DirBuilderExt; std::fs::DirBuilder::new().mode(0o700).create(d) }
    #[cfg(not(unix))] { std::fs::create_dir(d) }
}
fn hub_home_of(cx: &Ctx) -> Option<PathBuf> { real(cx.hub_home) }

/// The folders a thread's sheet lists as writable, each with what it is: the spec's, then its temporary folders where they are real folders of
/// the machine (`own_tmp`: bwrap gives the agent an empty /tmp of its own instead, which is no folder of the person's to list). On a Mac the
/// user's own temporary folder is one of them, and the sheet must say so: "nothing else" would be untrue.
pub fn shown_writable(sp: &Spec, policy: &Policy, cx: &Ctx, own_tmp: bool) -> (Vec<PathBuf>, Vec<&'static str>) {
    let mut rw = sp.rw.clone(); let mut kinds: Vec<&'static str> = rw.iter().map(|p| kind_of(p, policy, cx)).collect();
    if !own_tmp { let user = user_tmp(); for t in &sp.tmp { if !rw.contains(t) { rw.push(t.clone()); kinds.push(if user.as_ref() == Some(t) { "Your temporary folder" } else { "Temporary files" }) } } }
    (rw, kinds)
}
/// What a writable folder of a launch is, for the thread's sheet: a path alone (an account's store, a cache) does not say why the agent has it.
pub fn kind_of(p: &Path, policy: &Policy, cx: &Ctx) -> &'static str {
    let is = |q: &Path| real(q).is_some_and(|r| r == p);
    if is(cx.cwd) || cx.project_root.is_some_and(is) { "Project" }
    else if policy.rw.iter().any(|q| is(q)) { "Added folder" }
    else if cx.project_root.into_iter().chain([cx.cwd]).flat_map(git_dirs).any(|g| is(&g)) { "Repository" }
    else { "Agent state" }
}
/// The spec of a launch: `policy` laid over this thread's folders.
pub fn spec(policy: &Policy, cx: &Ctx) -> Spec {
    let mut s = Spec { strict: policy.profile == Profile::Strict, net: policy.net, home: real(cx.home).unwrap_or_else(|| cx.home.to_path_buf()), cwd: real(cx.cwd).unwrap_or_else(|| cx.cwd.to_path_buf()), hub_port: cx.hub_port, bridge: cx.bridge.map(Path::to_path_buf), ..Spec::default() };
    push_real(&mut s.rw, cx.cwd);
    if let Some(r) = cx.project_root { push_real(&mut s.rw, r); for g in git_dirs(r) { push_real(&mut s.rw, &g) } }
    for g in git_dirs(cx.cwd) { push_real(&mut s.rw, &g) }
    for d in STATE_DIRS { push_real(&mut s.rw, &cx.home.join(d)) }
    for (k, v) in cx.env { if STATE_ENV.contains(&k.as_str()) && Path::new(v).is_absolute() { push_real(&mut s.rw, Path::new(v)) } }
    // the hub's own environment, as the agent inherits it: never a provider's store (accounts_io STORE_ENV), which the launch takes out of the
    // agent's environment or names itself in `cx.env`. The hub's own CLAUDE_CONFIG_DIR is whoever started the hub's, not this agent's.
    // nor Python's cache and user base: the hub gives every child its own (`<hub home>/cache/pycache`, bp-plat proc PYCACHE), and a value the hub
    // was started with is some other program's folder (another hub's, when this one was started from an agent's shell). Python caches nothing then.
    for d in [crate::proc::PYCACHE.get(), crate::proc::PYUSERBASE.get()].into_iter().flatten() { if HUB_SET_ENV.iter().all(|k| std::env::var_os(k).is_none_or(|v| v.is_empty())) { push_real(&mut s.rw, d) } }
    for k in STATE_ENV { if crate::settings::accounts_io::STORE_ENV.contains(k) || HUB_SET_ENV.contains(k) { continue } if let Some(v) = std::env::var_os(k) { if !cx.env.iter().any(|(e, _)| e == k) && Path::new(&v).is_absolute() { push_real(&mut s.rw, Path::new(&v)) } } }
    for p in &policy.rw { push_real(&mut s.rw, p) }
    // temporary files: this thread's own folder; the machine's shared ones only where no such folder was made (and bwrap mounts its own /tmp over them)
    // macOS: beside its own folder, this user's temporary folder (/var/folders/…/T, no one else's): mktemp(1) and every program that asks the
    // system (NSTemporaryDirectory, confstr) go there whatever TMPDIR says, and Seatbelt cannot give them another. Never the shared /tmp.
    s.tmp = match cx.tmp.and_then(real) { Some(t) => { let mut v = vec![t]; v.extend(safe_tmp(user_tmp().into_iter().collect(), &s.home, hub_home_of(cx).as_deref())); v } None => safe_tmp(env_tmp(), &s.home, hub_home_of(cx).as_deref()) };
    // a worktree's repository is opened on the project's word (its .git file): never a folder a person could not have added themselves
    { let own: Vec<PathBuf> = cx.project_root.into_iter().chain([cx.cwd]).flat_map(git_dirs).filter(|g| policy::check_path(&g.to_string_lossy(), &s.home).is_err()).collect(); s.rw.retain(|p| !own.contains(p) || p == &s.cwd); }
    // never the whole home, the disk or the hub's own home, whatever a variable or a project's folder says: the hub's log and vault are not an agent's to write
    let hub_home = real(cx.hub_home);
    s.rw.retain(|p| p.parent().is_some() && !hub_home.as_ref().is_some_and(|h| h == p || h.starts_with(p)) || p == &s.cwd);
    if s.strict {
        for d in TOOL_DIRS { push_real(&mut s.ro, &cx.home.join(d)) }
        for d in cx.path_dirs { push_real(&mut s.ro, d) }
        for d in cx.hub_reads { push_real(&mut s.ro, d) }
        if let Some(p) = real(cx.program) { if let Some(d) = p.parent() { push_real(&mut s.ro, d) } }
        for p in &policy.ro { push_real(&mut s.ro, p) }
        // the hub's home is read (run files, skills, attachments) but never its vault
        if let Some(h) = &hub_home { push_real(&mut s.ro, h) }
    }
    else {
        // Workspace reads everything but the machine's shared /tmp (bwrap mounts the agent's own over it): what the agent runs from there stays readable
        let mut seen = vec![]; for d in cx.path_dirs.iter().chain(cx.hub_reads.iter()) { push_real(&mut seen, d) }
        if let Some(p) = real(cx.program) { if let Some(d) = p.parent() { push_real(&mut seen, d) } }
        s.ro.extend(seen.into_iter().filter(|p| SHARED_TMP.iter().any(|t| p.starts_with(t) && p != Path::new(t))));
    }
    for c in policy::credentials(cx.home) { push_real(&mut s.deny, &c) }
    if let Some(h) = &hub_home { let v = h.join("secrets"); if v.is_dir() { for e in std::fs::read_dir(&v).into_iter().flatten().flatten() { if e.file_name() != "run" { push_real(&mut s.hide, &e.path()) } } } }
    // a credential folder is no toolchain, whatever PATH says
    let closed: Vec<PathBuf> = s.deny.iter().chain(s.hide.iter()).cloned().collect();
    s.ro.retain(|p| !closed.iter().any(|d| p == d || p.starts_with(d)));
    s.rw.retain(|p| !closed.iter().any(|d| p == d || p.starts_with(d)));
    s
}

/// The launcher for one agent start, None when the policy is Off, or why no agent may start (Strict on a machine that cannot keep it).
/// A Workspace launch on a machine with no sandbox at all is None too: it runs as before, and `status` says "not sandboxed" everywhere.
pub fn launch(policy: &Policy, caps: &Caps, cx: &Ctx) -> Result<Option<Launch>, String> {
    let st = status(policy, caps);
    match st.state {
        State::Off => return Ok(None),
        State::Blocked => return Err(view::blocked_message(&st)),
        State::Degraded if st.mechanism == Mechanism::None => return Ok(None),
        _ => {}
    }
    let sp = spec(policy, cx);
    let helper = caps.helper.as_deref().map(|h| h.to_string_lossy().into_owned());
    let mut env: Vec<(String, String)> = vec![("BACKPLANE_SANDBOX".into(), format!("{}:{}", policy.profile.id(), st.mechanism.id()))];
    if !matches!(st.mechanism, Mechanism::BwrapLandlock | Mechanism::Bwrap) { if let Some(t) = cx.tmp.and_then(real) { for k in ["TMPDIR", "TMP", "TEMP"] { env.push((k.into(), t.to_string_lossy().into_owned())) } } }
    let prefix = match st.mechanism {
        Mechanism::BwrapLandlock | Mechanism::Bwrap => {
            let ll = st.mechanism == Mechanism::BwrapLandlock;
            env.push(("TMPDIR".into(), "/tmp".into()));
            // the network is off in a namespace of its own: the hub's port is put back through the socket file (bridge.rs)
            let bridged = (!sp.net && caps.bwrap_net && helper.is_some()).then(|| sp.hub_port.zip(sp.bridge.clone())).flatten();
            let job = match (ll, bridged) {
                (true, b) => Some(exec::Job::landlock(&sp, true, !sp.net && !caps.bwrap_net).bridged(b)),
                (false, Some(b)) => Some(exec::Job::Plain.bridged(Some(b))),
                (false, None) => None,
            };
            let mut v = vec![caps.bwrap.as_ref().map(|b| b.to_string_lossy().into_owned()).unwrap_or_else(|| "bwrap".into())];
            v.extend(linux::bwrap_args(&sp, caps.bwrap_net, if job.is_some() { caps.helper.as_deref() } else { None }));
            v.push("--".into());
            if let Some(j) = job { v.extend([helper.clone().unwrap_or_default(), exec::FLAG.into(), j.encode(), "--".into()]) }
            v
        }
        Mechanism::Landlock => vec![helper.unwrap_or_default(), exec::FLAG.into(), exec::Job::landlock(&sp, false, !sp.net).encode(), "--".into()],
        Mechanism::Seatbelt => vec![seatbelt::SANDBOX_EXEC.into(), "-p".into(), seatbelt::profile(&sp)],
        Mechanism::WindowsToken => vec![helper.unwrap_or_default(), exec::FLAG.into(), exec::Job::windows(&sp).encode(), "--".into()],
        Mechanism::None => return Ok(None),
    };
    Ok(Some(Launch { prefix, env, status: st }))
}

/// This machine's capabilities without holding up the async runtime: the probe's answer if it has run, else run now on a blocking thread.
pub async fn caps_now() -> std::sync::Arc<Caps> {
    if let Some(c) = probe::known() { return c }
    tokio::task::spawn_blocking(probe::caps).await.unwrap_or_else(|_| std::sync::Arc::new(Caps::default()))
}
/// The person's home an agent of `ag` sees (a person's own turn has another: `person_home`).
fn home_of(ag: &super::Agents, person_home: Option<&Path>) -> PathBuf { person_home.map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(&ag.host.user_home)) }

/// The sandbox for a start of `th`'s agent: None when its policy is Off (or Workspace on a machine with no sandbox, which every view
/// then says), the launcher otherwise, or the words for a thread whose Strict policy this machine cannot keep. Notes what was started
/// (view::started), so the thread's badge shows the sandbox its agent really has.
pub async fn for_thread(ag: &super::Agents, th: &str, cwd: &str, program: &Path, env: &[(String, String)], person_home: Option<&Path>) -> Result<Option<Launch>, String> {
    let home = home_of(ag, person_home);
    let (policy, root) = { let w = ag.world().await; let project = w.threads.get(th).map(|t| t.project.clone()).unwrap_or_default();
        let get = |k: &str| w.setting(k).to_string();
        (policy::resolve(&get, &project, &home), w.roots.get(&project).cloned().unwrap_or_default()) };
    if policy.profile == Profile::Off { view::ended(th); return Ok(None) }
    let caps = caps_now().await;
    let mut reads: Vec<PathBuf> = vec![]; reads.extend(ag.host.kistack.clone()); reads.extend(ag.host.bundled.clone());
    if let Ok(me) = std::env::current_exe() { if let Some(d) = me.parent() { reads.push(d.to_path_buf()) } }
    let port = ag.mcp.get().map(|m| m.port);
    // only a launch that loses its loopback needs the socket: the network off, and a namespace to take it away
    let bridge = match port { Some(p) if !policy.net && caps.bwrap_net && matches!(caps.mechanism(), Mechanism::BwrapLandlock | Mechanism::Bwrap) => { let h = ag.hub.cfg.home.clone(); tokio::task::spawn_blocking(move || bridge::outside(&h, p)).await.ok().flatten() } _ => None };
    // bwrap gives the agent a /tmp of its own; every other mechanism gets a folder of this thread's, never the machine's shared one
    let tmp = if matches!(caps.mechanism(), Mechanism::BwrapLandlock | Mechanism::Bwrap) { None } else { let (h, t) = (ag.hub.cfg.home.clone(), th.to_string()); tokio::task::spawn_blocking(move || private_tmp(&h, &t)).await.ok().flatten() };
    let cx = Ctx { cwd: Path::new(cwd), project_root: (!root.is_empty()).then(|| Path::new(&root)), home: &home, hub_home: &ag.hub.cfg.home, env, path_dirs: super::proc::search_dirs(), hub_reads: &reads, hub_port: port, bridge: bridge.as_deref(), tmp: tmp.as_deref(), program };
    match launch(&policy, &caps, &cx) {
        Ok(Some(l)) => { let sp = spec(&policy, &cx); let (rw, kinds) = shown_writable(&sp, &policy, &cx, matches!(caps.mechanism(), Mechanism::BwrapLandlock | Mechanism::Bwrap)); view::started(th, l.status.clone(), rw, kinds); ag.hub.bump_views(); Ok(Some(l)) }
        Ok(None) => { view::started(th, status(&policy, &caps), vec![], vec![]); ag.hub.bump_views(); Ok(None) }
        Err(e) => { view::ended(th); Err(e) }
    }
}
/// What of the sandbox a running agent was started with, as a word in its process key: a change starts the agent again at its next turn.
pub async fn key_for(ag: &super::Agents, th: &str) -> String {
    let home = home_of(ag, None);
    let w = ag.world().await; let project = w.threads.get(th).map(|t| t.project.clone()).unwrap_or_default();
    let get = |k: &str| w.setting(k).to_string();
    let p = policy::resolve(&get, &project, &home);
    if p.profile == Profile::Off { return String::new() }
    let list = |v: &[PathBuf]| v.iter().map(|x| x.to_string_lossy()).collect::<Vec<_>>().join(":");
    format!("|sbx:{}:{}:{}:{}:{}", p.profile.id(), p.net, probe::known().map(|c| c.mechanism().id()).unwrap_or("?"), list(&p.rw), list(&p.ro))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn caps(os: &str) -> Caps { Caps { os: os.into(), helper: Some("/opt/bp/backplane-hub".into()), ..Caps::default() } }
    fn pol(p: Profile, net: bool) -> Policy { Policy { profile: p, net, ..Policy::off() } }
    #[test] fn a_temp_folder_that_holds_the_home_is_not_opened() {
        let tmp = vec![PathBuf::from("/tmp"), PathBuf::from("/home/user"), PathBuf::from("/home"), PathBuf::from("/"), PathBuf::from("/home/user/.cache/tmp"), PathBuf::from("/srv/hub")];
        assert_eq!(safe_tmp(tmp, Path::new("/home/user"), Some(Path::new("/srv/hub/home"))), vec![PathBuf::from("/tmp"), PathBuf::from("/home/user/.cache/tmp")]);
    }
    #[test] fn the_badge_says_what_is_really_in_force() {
        let full = Caps { bwrap: Some("/usr/bin/bwrap".into()), bwrap_works: true, bwrap_net: true, landlock_abi: 6, ..caps("linux") };
        assert_eq!(status(&pol(Profile::Workspace, true), &full).badge(), "bwrap+landlock");
        assert_eq!(status(&pol(Profile::Off, true), &full).badge(), "off");
        let no_ll = Caps { landlock_abi: 0, ..full.clone() };
        let s = status(&pol(Profile::Strict, false), &no_ll); assert_eq!((s.badge(), s.state), ("bwrap", State::Enforced));
        let no_bwrap = Caps { bwrap_works: false, bwrap_error: "setting up uid map: Permission denied".into(), ..full.clone() };
        let s = status(&pol(Profile::Strict, true), &no_bwrap); assert_eq!((s.badge(), s.state), ("landlock", State::Enforced));
        let s = status(&pol(Profile::Workspace, false), &no_bwrap); assert_eq!(s.state, State::Degraded); assert!(s.gaps[0].contains("UDP"), "{:?}", s.gaps);
        let s = status(&pol(Profile::Strict, false), &no_bwrap); assert_eq!((s.badge(), s.state), ("blocked", State::Blocked), "Strict never runs with a promise it cannot keep");
        let nothing = caps("linux");
        let s = status(&pol(Profile::Workspace, true), &nothing); assert_eq!((s.badge(), s.state), ("not sandboxed", State::Degraded));
        let s = status(&pol(Profile::Strict, true), &nothing); assert_eq!((s.badge(), s.state), ("blocked", State::Blocked));
        let mac = Caps { seatbelt: true, ..caps("macos") };
        assert_eq!(status(&pol(Profile::Strict, false), &mac).badge(), "seatbelt");
        let win = Caps { win_token: true, ..caps("windows") };
        assert_eq!(status(&pol(Profile::Workspace, true), &win).badge(), "restricted token");
        assert_eq!(status(&pol(Profile::Strict, true), &win).state, State::Blocked);
        assert_eq!(status(&pol(Profile::Workspace, false), &win).state, State::Degraded);
        assert_eq!(status(&pol(Profile::Workspace, true), &Caps { helper: None, ..win }).badge(), "not sandboxed");
    }
    #[test] fn a_blocked_launch_is_an_error_and_an_unsandboxed_one_has_no_launcher() {
        let d = crate::plat::tmp::dir("sbx-launch"); let cx = Ctx { cwd: &d, project_root: None, home: &d, hub_home: &d.join("hub"), env: &[], path_dirs: &[], hub_reads: &[], hub_port: None, bridge: None, tmp: None, program: Path::new("/bin/sh") };
        let e = launch(&pol(Profile::Strict, true), &caps("linux"), &cx).unwrap_err(); assert!(e.contains("Strict") && e.contains("Settings"), "{e}");
        assert_eq!(launch(&pol(Profile::Workspace, true), &caps("linux"), &cx).unwrap(), None);
        assert_eq!(launch(&pol(Profile::Off, true), &caps("linux"), &cx).unwrap(), None);
        let mac = Caps { seatbelt: true, ..caps("macos") };
        let l = launch(&pol(Profile::Workspace, true), &mac, &cx).unwrap().unwrap(); assert_eq!(l.prefix[0], "/usr/bin/sandbox-exec"); assert_eq!(l.prefix.len(), 3);
        assert!(l.env.iter().any(|(k, v)| k == "BACKPLANE_SANDBOX" && v == "workspace:seatbelt"));
    }
    #[test] fn the_spec_opens_the_workspace_and_state_and_never_logins_or_the_hubs_home() {
        let d = crate::plat::tmp::dir("sbx-spec"); let d = real(&d).unwrap();
        let (home, hub, main, wt) = (d.join("home"), d.join("home/.backplane"), d.join("proj"), d.join("proj/.backplane/worktrees/a"));
        for p in [home.join(".ssh"), home.join(".claude"), home.join(".cargo/registry"), home.join(".cargo/bin"), hub.join("secrets/run"), hub.join("secrets/vault"), main.join(".git/worktrees/a"), wt.clone(), d.join("extra"), d.join("acct")] { std::fs::create_dir_all(p).unwrap() }
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/a").display())).unwrap(); std::fs::write(main.join(".git/worktrees/a/commondir"), "../..\n").unwrap();
        std::fs::write(main.join(".git/worktrees/a/gitdir"), format!("{}\n", wt.join(".git").display())).unwrap(); std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap(); std::fs::create_dir_all(main.join(".git/objects")).unwrap();
        std::fs::write(home.join(".claude.json"), "{}").unwrap();
        let env = vec![("CODEX_HOME".to_string(), d.join("acct").to_string_lossy().into_owned()), ("BACKPLANE_LOCK_HOME".to_string(), hub.to_string_lossy().into_owned()), ("XDG_STATE_HOME".to_string(), hub.to_string_lossy().into_owned())];
        let p = Policy { profile: Profile::Strict, rw: vec![d.join("extra"), d.join("missing")], ..Policy::off() };
        let path = vec![home.join(".cargo/bin"), home.join(".ssh")];
        let s = spec(&p, &Ctx { cwd: &wt, project_root: Some(&main), home: &home, hub_home: &hub, env: &env, path_dirs: &path, hub_reads: &[], hub_port: Some(4000), bridge: None, tmp: None, program: Path::new("/bin/sh") });
        for want in [wt.clone(), main.clone(), main.join(".git"), home.join(".claude"), home.join(".claude.json"), home.join(".cargo/registry"), d.join("extra"), d.join("acct")] { assert!(s.rw.contains(&want), "{want:?} in {:?}", s.rw) }
        assert!(!s.rw.iter().any(|p| p == &hub || p == &home || p.ends_with("missing") || p.ends_with(".ssh")), "{:?}", s.rw);
        // a provider's store comes from the launch's own variables (CODEX_HOME above), never from whoever started the hub: a hub run from inside
        // an agent's shell has that agent's CLAUDE_CONFIG_DIR, which is no folder of this thread's
        if let Some(v) = std::env::var_os("PYTHONPYCACHEPREFIX").and_then(|v| real(Path::new(&v))) { assert!(!s.rw.contains(&v), "the hub's own PYTHONPYCACHEPREFIX {v:?} in {:?}", s.rw) }
        if let Some(v) = std::env::var_os("CLAUDE_CONFIG_DIR").and_then(|v| real(Path::new(&v))) { assert!(!s.rw.contains(&v), "the hub's own CLAUDE_CONFIG_DIR {v:?} in {:?}", s.rw) }
        assert!(STATE_ENV.iter().filter(|k| crate::settings::accounts_io::STORE_ENV.contains(k)).count() == crate::settings::accounts_io::STORE_ENV.len(), "every store variable is one the launch names itself");
        assert_eq!((kind_of(&wt, &p, &Ctx { cwd: &wt, project_root: Some(&main), home: &home, hub_home: &hub, env: &env, path_dirs: &path, hub_reads: &[], hub_port: None, bridge: None, tmp: None, program: Path::new("/bin/sh") }), kind_of(&d.join("acct"), &p, &Ctx { cwd: &wt, project_root: Some(&main), home: &home, hub_home: &hub, env: &env, path_dirs: &path, hub_reads: &[], hub_port: None, bridge: None, tmp: None, program: Path::new("/bin/sh") })), ("Project", "Agent state"));
        assert!(s.deny.contains(&home.join(".ssh")) && s.hide.contains(&hub.join("secrets/vault")) && !s.hide.contains(&hub.join("secrets/run")), "{:?} {:?}", s.deny, s.hide);
        assert!(s.ro.contains(&home.join(".cargo")) && s.ro.contains(&hub) && !s.ro.contains(&home.join(".ssh")), "{:?}", s.ro);
        assert!(s.strict && s.net && s.hub_port == Some(4000));
        assert_eq!(git_dirs(&main), Vec::<PathBuf>::new(), "a plain checkout's .git is inside it");
    }
    #[test] fn a_git_file_opens_a_repository_only_when_the_repository_names_it_back() {
        let d = real(&crate::plat::tmp::dir("sbx-git")).unwrap(); let (home, proj, repo) = (d.join("home"), d.join("proj"), d.join("repo"));
        for p in [home.join("Documents"), home.join(".ssh"), proj.join("fake/worktrees/x"), proj.join("fake/objects"), repo.join("worktrees/a"), repo.join("objects")] { std::fs::create_dir_all(p).unwrap() }
        let dot = proj.join(".git"); let point = |to: &Path| std::fs::write(&dot, format!("gitdir: {}\n", to.display())).unwrap();
        // a folder that is no worktree record of any repository: the person's documents, their keys
        for target in [home.join("Documents"), home.join(".ssh"), home.clone()] { point(&target); assert_eq!(git_dirs(&proj), Vec::<PathBuf>::new(), "{target:?}") }
        // a real repository that does not name this checkout back
        std::fs::write(repo.join("HEAD"), "ref: refs/heads/main\n").unwrap(); std::fs::write(repo.join("worktrees/a/commondir"), "../..\n").unwrap();
        point(&repo.join("worktrees/a")); assert_eq!(git_dirs(&proj), Vec::<PathBuf>::new(), "no gitdir file there");
        std::fs::write(repo.join("worktrees/a/gitdir"), format!("{}\n", d.join("elsewhere/.git").display())).unwrap(); assert_eq!(git_dirs(&proj), Vec::<PathBuf>::new(), "it names another checkout");
        // a record of the project's own making whose commondir climbs to the home folder
        std::fs::write(proj.join("fake/worktrees/x/gitdir"), format!("{}\n", dot.display())).unwrap(); std::fs::write(proj.join("fake/HEAD"), "x\n").unwrap();
        std::fs::write(proj.join("fake/worktrees/x/commondir"), format!("{}\n", home.display())).unwrap(); point(&proj.join("fake/worktrees/x"));
        assert_eq!(git_dirs(&proj), Vec::<PathBuf>::new(), "its commondir is not the repository it lies in");
        let s = spec(&Policy { profile: Profile::Workspace, ..Policy::off() }, &Ctx { cwd: &proj, project_root: Some(&proj), home: &home, hub_home: &home.join(".backplane"), env: &[], path_dirs: &[], hub_reads: &[], hub_port: None, bridge: None, tmp: None, program: Path::new("/bin/sh") });
        assert!(!s.rw.iter().any(|p| p == &home || p.starts_with(home.join("Documents")) || home.starts_with(p)), "{:?}", s.rw);
        // and the true one is opened
        std::fs::write(repo.join("worktrees/a/gitdir"), format!("{}\n", dot.display())).unwrap(); point(&repo.join("worktrees/a")); assert_eq!(git_dirs(&proj), vec![repo.clone()]);
    }
    #[cfg(unix)] #[test] fn a_threads_temporary_folder_is_its_own_and_private() {
        use std::os::unix::fs::MetadataExt;
        let d = real(&crate::plat::tmp::dir("sbx-tmp")).unwrap(); let hub = d.join("hub"); std::fs::create_dir_all(&hub).unwrap();
        let name = format!("t-{}-a/../b", std::process::id());
        let t = private_tmp(&hub, &name).unwrap(); assert!(t.is_dir() && std::fs::metadata(&t).unwrap().mode() & 0o077 == 0, "{t:?}");
        assert!(t.file_name().unwrap().to_string_lossy().ends_with("-a____b"), "a thread's name cannot climb out: {t:?}"); assert_eq!(private_tmp(&hub, &name), Some(t.clone()), "the same folder each start");
        assert_ne!(private_tmp(&hub, &format!("t-{}-c", std::process::id())), Some(t.clone())); assert_eq!(private_tmp(&hub, ""), None);
        let s = spec(&Policy { profile: Profile::Workspace, ..Policy::off() }, &Ctx { cwd: &d, project_root: None, home: &d.join("home"), hub_home: &hub, env: &[], path_dirs: &[], hub_reads: &[], hub_port: None, bridge: None, tmp: Some(&t), program: Path::new("/bin/sh") });
        { let p = Policy { profile: Profile::Workspace, ..Policy::off() }; let cx = Ctx { cwd: &d, project_root: None, home: &d.join("home"), hub_home: &hub, env: &[], path_dirs: &[], hub_reads: &[], hub_port: None, bridge: None, tmp: Some(&t), program: Path::new("/bin/sh") };
          let (rw, kinds) = shown_writable(&s, &p, &cx, false); let at = rw.iter().position(|x| x == &t).expect("the thread's temporary folder is listed"); assert_eq!(kinds[at], "Temporary files");
          // (this test's home is itself in the temporary folder, and a temporary folder that holds the home is never opened: `mac` is empty then)
          let mac = safe_tmp(user_tmp().into_iter().collect(), &d.join("home"), Some(&hub));
          for u in &mac { assert_eq!(kinds[rw.iter().position(|x| x == u).expect("a Mac lists the user's temporary folder")], "Your temporary folder") }
          assert_eq!(s.tmp[1..].to_vec(), mac, "then only this user's own on a Mac");
          assert!(!shown_writable(&s, &p, &cx, true).0.contains(&t), "bwrap's own /tmp is no folder to list"); }
        assert_eq!(s.tmp[0], t, "its own first"); assert!(!s.tmp.iter().any(|p| SHARED_TMP.iter().any(|x| real(Path::new(x)).is_some_and(|r| &r == p))), "and not the machine's shared one: {:?}", s.tmp);
        for p in [Some(t), private_tmp(&hub, &format!("t-{}-c", std::process::id()))].into_iter().flatten() { let _ = std::fs::remove_dir(p); }
    }
}
