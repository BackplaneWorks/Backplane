//! What a new thread's worktree starts from: origin's default branch, fetched first, but never waited for longer than `HOLD` when an earlier
//! fetch left a copy to start from (the first message waits for the worktree, so nothing starts elsewhere meanwhile), and `WAIT` when the last fetch here took longer than `HOLD`.
//!   * One fetch at a time per repository and branch: threads started together wait for the same one.
//!   * A thread that stops waiting starts from the commit the branch was at BEFORE the fetch, named by its id, so the fetch, which goes on in
//!     the background for the next thread, never moves it. The thread says so, with how old that copy is when git knows.
//!   * The fetch holds no lock while it waits for the network; `END` ends it with everything it started.
//!   * A fetch that fails while it is waited for is what it always was: the last fetched copy, no line. One that fails later changes nothing for the
//!     thread that already started (it said it did not wait); hub.log says so, and the next thread fetches again.
use crate::{files::git::{self, SAFE}, plat::proc::ScopedGroup};
use std::{collections::HashMap, sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc, LazyLock, Mutex}, time::{Duration, Instant, UNIX_EPOCH}};
use tokio::{sync::watch, time::timeout};

/// How long a thread waits at least for a fetch that does not end, when it has an earlier copy to start from (the words of `line` say it).
pub const WAIT: Duration = Duration::from_secs(2);
/// How long after a fetch began its threads wait for it, on an origin whose last fetch was no slower than this: a slow link that works makes no thread older.
pub const HOLD: Duration = Duration::from_secs(5);
/// How long a fetch may take in all.
pub const END: Duration = Duration::from_secs(30);
/// The three of them (tests take shorter ones).
#[derive(Clone, Copy)]
pub struct Limits { pub wait: Duration, pub hold: Duration, pub end: Duration }
pub const LIMITS: Limits = Limits { wait: WAIT, hold: HOLD, end: END };

/// The branch and the commit it is at now, a line each; nothing when uncommitted work is carried or there is no origin.
const BASE: &str = "bp_safe; [ \"$1\" = 1 ] && git ls-files -m -o -d --exclude-standard | grep -v -e '-backups/' -e '\\.lck$' -e 'fp-info-cache$' -e '_autosave-' | grep -q . && exit 0; git remote get-url origin >/dev/null 2>&1 || exit 0; b=$(git symbolic-ref -q --short refs/remotes/origin/HEAD); b=${b:-origin/main}; printf '%s\\n' \"$b\"; git rev-parse -q --verify \"refs/remotes/$b\"; exit 0";
/// `END` is the hub's to keep; `timeout`, where there is one, only ends a fetch whose hub was killed (--foreground: it stays in the group the hub ends).
const FETCH: &str = "bp_safe; bp_fetchable() { c=$(git config --show-scope --name-only --list 2>/dev/null) || return 1; ! printf '%s\\n' \"$c\" | awk -F '\\t' '$1 == \"local\" || $1 == \"worktree\" { print tolower($2) }' | grep -Eq '^(core[.](sshcommand|gitproxy|askpass|alternaterefscommand)|credential[.].*|protocol[.].*|url[.].*|ssh[.].*|uploadpack[.].*|remote[.].*[.](uploadpack|receivepack|vcs|proxy))$'; }; bp_fetchable || exit 0; t=; timeout --foreground 1 true >/dev/null 2>&1 && t='timeout --foreground 40'; GIT_TERMINAL_PROMPT=0 $t git fetch -q --no-recurse-submodules origin \"${1#origin/}\" </dev/null >/dev/null 2>&1";

/// `name`: the branch ("origin/main"), "" when the thread starts from HEAD. `at`: what `git worktree add` is given: the branch, or the commit when
/// the fetch was not waited for, and then `late` is the line for the thread.
#[derive(Default, Debug)]
pub struct Base { pub name: String, pub at: String, pub late: Option<String> }

/// A repository's newest fetch: running while its sender lives. `seen`: the commit the branch was at before it and when origin was last known to be there.
/// `hold`: until when its threads wait for it. `slow`: it took longer than `HOLD`, or was cut.
struct Flight { done: watch::Receiver<()>, seen: Option<(String, u64)>, hold: Instant, slow: Arc<AtomicBool> }
static FLIGHTS: LazyLock<Mutex<HashMap<String, Flight>>> = LazyLock::new(Default::default);

/// Whether a fetch of this branch runs, so that a test can wait for its end.
#[cfg(all(test, unix))] pub fn running(common: &str, name: &str) -> bool { FLIGHTS.lock().unwrap().get(&format!("{common}\n{name}")).is_some_and(|f| f.done.has_changed().is_ok()) }

/// `gitdir`, `common`: the repository's git folders (`rev-parse --git-dir --git-common-dir`).
pub async fn base(top: &str, gitdir: &str, common: &str, carry: bool, lim: Limits) -> Base {
    let script = format!("{SAFE}{BASE}");
    let r = git::proc("sh", &["-c", &script, "sh", if carry { "1" } else { "0" }], top, &[]).await;
    let mut l = r.out.lines().map(str::trim); let (name, commit) = (l.next().unwrap_or("").to_string(), l.next().unwrap_or("").to_string());
    if r.code != 0 || name.is_empty() { return Base::default() }
    let (mut done, seen, hold) = join(top, gitdir, common, &name, &commit, lim);
    if commit.is_empty() {
        // never fetched: there is nothing to start from but the fetch
        let _ = done.changed().await;
        let there = git::run_ro(top, &["rev-parse", "-q", "--verify", &format!("refs/remotes/{name}")]).await.code == 0;
        return if there { Base { at: name.clone(), name, late: None } } else { Base::default() }
    }
    // the sender only ever goes away: `changed` answers when the fetch has ended, however it did
    if timeout(hold.saturating_duration_since(Instant::now()).max(lim.wait), done.changed()).await.is_ok() { return Base { at: name.clone(), name, late: None } }
    let seen = seen.max(moved_at(top, &name, &commit).await);
    let now = UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    Base { late: Some(line(&name, seen.map(|t| now.saturating_sub(t)))), at: commit, name }
}

/// The running fetch of this branch, or a new one; when origin was last known to be at `commit`; and until when to wait for it.
fn join(top: &str, gitdir: &str, common: &str, name: &str, commit: &str, lim: Limits) -> (watch::Receiver<()>, Option<u64>, Instant) {
    let fetched = fetched_at(gitdir, name, commit);
    let mut m = FLIGHTS.lock().unwrap_or_else(|e| e.into_inner());
    let key = format!("{common}\n{name}");
    let old = m.get(&key);
    let kept = old.and_then(|f| f.seen.as_ref()).filter(|(c, _)| c == commit).map(|(_, t)| *t);
    if let Some(f) = old.filter(|f| f.done.has_changed().is_ok()) { return (f.done.clone(), kept, f.hold) }
    // a fetch that hung left FETCH_HEAD empty: what was known before it still is
    let seen = fetched.max(kept);
    let (tx, done) = watch::channel(());
    let hold = Instant::now() + if old.is_some_and(|f| f.slow.load(Relaxed)) { lim.wait } else { lim.hold };
    let slow = Arc::<AtomicBool>::default(); let was = slow.clone();
    m.insert(key, Flight { done: done.clone(), seen: seen.map(|t| (commit.to_string(), t)), hold, slow });
    let (top, name) = (top.to_string(), name.to_string());
    tokio::spawn(async move {
        let t0 = Instant::now();
        let code = fetch(&top, &name, lim.end).await;
        was.store(t0.elapsed() > lim.hold, Relaxed);
        if t0.elapsed() > WAIT { eprintln!("git fetch before a new thread: {} after {:.1} s", match code { Some(0) => "done".into(), Some(c) => format!("failed (exit {c})"), None => "ended".to_string() }, t0.elapsed().as_secs_f32()); }
        drop(tx);
    });
    (done, seen, hold)
}

/// `git fetch` for at most `end`: its exit code, None when it was cut or did not start. It runs in a group of its own (ssh, git's https helper), all of which is ended.
async fn fetch(top: &str, name: &str, end: Duration) -> Option<i32> {
    if git::write_refused(crate::copy::on(), true, "git").is_some() { return None }
    let null = std::process::Stdio::null;
    if !crate::files::reach::ask(top).await.unwrap_or(false) { return None } // (a start in a folder that does not answer holds the hub)
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, "sh");
    c.args(["-c", &format!("{SAFE}{FETCH}"), "sh", name]).current_dir(top).envs(git::GIT_ENV).stdin(null()).stdout(null()).stderr(null()).kill_on_drop(true);
    ScopedGroup::prepare(&mut c);
    let mut child = c.spawn().ok()?;
    let pid = child.id().unwrap_or(0);
    let mut group = ScopedGroup::attach(pid);
    if let Ok(s) = timeout(end, crate::proc::wait(&mut child)).await { group.disarm(); return s.ok().and_then(|s| s.code()) }
    // asked first: git takes away its lock files and half a pack when it is told to end, and cannot when it is killed
    if cfg!(unix) { crate::plat::proc::kill_group(pid, crate::plat::proc::TERM); tokio::time::sleep(Duration::from_secs(1)).await }
    drop(group);
    crate::proc::kill_and_reap(child);
    None
}

/// When a fetch last found origin's branch at `commit`: FETCH_HEAD's time, if that is what it says.
fn fetched_at(gitdir: &str, name: &str, commit: &str) -> Option<u64> {
    let p = std::path::Path::new(gitdir).join("FETCH_HEAD");
    let branch = format!("branch '{}' of ", name.strip_prefix("origin/").unwrap_or(name));
    if commit.is_empty() || !std::fs::read_to_string(&p).ok()?.lines().any(|l| l.starts_with(commit) && l.contains(&branch)) { return None }
    Some(p.metadata().ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs())
}
/// When the branch came to `commit` here (a fetch or a push), by its reflog; None in a clone that has not fetched since.
async fn moved_at(top: &str, name: &str, commit: &str) -> Option<u64> {
    let r = git::read_within(Duration::from_secs(1), "git", &["reflog", "show", "-n", "50", "--date=unix", "--format=%H %gd", &format!("refs/remotes/{name}"), "--"], top, &[]).await;
    if r.code != 0 { return None }
    r.out.lines().find_map(|l| l.strip_prefix(commit)).and_then(|l| l.rsplit_once("@{")?.1.trim_end().strip_suffix('}')?.parse().ok())
}

/// The thread's line; the catalogs have both forms (`i18n/*.msg`, `thread.fetch.late*`).
pub fn line(name: &str, age_s: Option<u64>) -> String {
    let head = format!("Fetching {name} took more than {} s, so this thread starts from the", WAIT.as_secs());
    match age_s {
        Some(s) => { let (m, h) = (s / 60, s / 3600); format!("{head} copy fetched {} ago.", if h >= 48 { format!("{} d", h / 24) } else if h > 0 { format!("{h} h") } else { format!("{} min", m.max(1)) }) }
        None => format!("{head} last fetched copy."),
    }
}
