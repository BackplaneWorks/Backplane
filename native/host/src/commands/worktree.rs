//! A new thread's worktree: a branch of its own from upstream in
//! `<repo>/.backplane/worktrees`, the folder's uncommitted code work carried over (never its
//! KiCad documents: those live once in the main folder and every thread edits that copy —
//! kicad/canonical.rs); or the thread works in the project folder.
//! Runs after the thread is committed and logs what the server's job reports: `WorktreeSet` / `WorktreeSkipped` and a note.
//! Nothing here runs on a copy of a log (it writes git).
use super::fetch;
use crate::{files::git::{self, Ran}, hub::Hub};
use serde_json::json;
use std::{collections::HashMap, sync::{Arc, LazyLock, Mutex}};
use tokio::sync::watch;

/// The threads whose first worktree this hub is making now, by hub home and thread. No turn of theirs starts before the job has ended (agents: `Actor::own_folder`).
/// Only what runs here and now counts, never what the log says: a thread of an older hub that never got a worktree is not waited for.
static MAKING: LazyLock<Mutex<HashMap<String, Job>>> = LazyLock::new(Default::default);
/// `end`: `changed()` is an error once the job has ended, and the value then says why it failed, if it did. `copying`: the files it copies now, "" while it does not.
#[derive(Clone)]
pub struct Job { pub end: watch::Receiver<Option<String>>, copying: Arc<Mutex<String>> }
impl Job { pub fn copying(&self) -> String { self.copying.lock().unwrap_or_else(|e| e.into_inner()).clone() } }
/// Held by the job. Dropped, however the job ends and only after its report is in the log, it wakes who waits; `failed`: why there is no worktree although there is a repository.
pub(crate) struct Making { key: String, end: watch::Sender<Option<String>>, copying: Arc<Mutex<String>> }
impl Making {
    pub(crate) fn new(hub: &Hub, th: &str) -> Self { let key = making_key(hub, th); let (end, rx) = watch::channel(None); let copying = Arc::<Mutex<String>>::default(); MAKING.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), Job { end: rx, copying: copying.clone() }); Self { key, end, copying } }
    pub(crate) fn failed(&self, why: &str) { self.end.send_replace(Some(why.to_string())); }
    pub(crate) fn copies(&self, what: String) { *self.copying.lock().unwrap_or_else(|e| e.into_inner()) = what; }
}
impl Drop for Making { fn drop(&mut self) { MAKING.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.key); } }
fn making_key(hub: &Hub, th: &str) -> String { format!("{}\n{th}", hub.cfg.home.display()) }
/// The running job of this thread's worktree.
pub fn making(hub: &Hub, th: &str) -> Option<Job> { MAKING.lock().unwrap_or_else(|e| e.into_inner()).get(&making_key(hub, th)).cloned() }

fn mix(mut h: u32) -> u32 { h ^= h >> 16; h = h.wrapping_mul(2246822507); h ^= h >> 13; h = h.wrapping_mul(3266489909); h ^ (h >> 16) }
/// B.Wt.seed: the digits of the thread id, read as a number (wrapping).
pub fn seed(id: &str) -> u32 { id.bytes().filter(u8::is_ascii_digit).fold(0u32, |a, c| a.wrapping_mul(10).wrapping_add((c - 48) as u32)) }
/// Git.branch.temp: backplane/<8 hex> from the seed.
pub fn temp_branch(seed: u32) -> String { format!("backplane/{:08x}", mix(seed)) }

/// Git.branch.sanitize: lowercase [a-z0-9._/-], each run of separators one ('/' over '-' over '.'), none leading or trailing, at most 64 chars.
pub fn sanitize(s: &str) -> String {
    let cls = |c: char| if c.is_ascii_digit() || c.is_ascii_lowercase() || c == '_' { 0 } else if c == '.' { 1 } else if c == '/' { 3 } else { 2 };
    let (mut out, mut pend, mut started) = (String::new(), 0u8, false);
    for c in s.chars().map(|c| c.to_ascii_lowercase()) {
        let k = cls(c);
        if k == 0 { if started && pend > 0 { out.push(match pend { 3 => '/', 2 => '-', _ => '.' }) } pend = 0; out.push(c); started = true } else if started { pend = pend.max(k) }
    }
    // a pending separator at the end is dropped; the first 64 characters are kept, and separators at the end of those too
    let t: String = out.chars().take(64).collect();
    t.trim_end_matches(|c| c == '.' || c == '/' || c == '-').to_string()
}

fn err(r: &Ran) -> String { format!("error: {}", r.out.trim()) }
fn sub(prefix: &str) -> &str { prefix.strip_suffix('/').unwrap_or(prefix) }
fn is_tree(r: &Ran) -> bool { r.code == 0 && r.out.trim() == "tree" }

/// Git.thread_wt: the thread's directory, "skip: <why>" when there is no repository to branch, or "error: ...". `late`: the line that says the
/// worktree starts from an earlier fetch, when this one was not waited for (commands/fetch.rs).
#[cfg(test)] pub async fn thread_wt(cwd: &str, carry: bool, branch: &str, onto: &str, late: &mut Option<String>) -> String { thread_wt_say(cwd, carry, branch, onto, late, &|_| {}).await }
/// `say`: told what of the folder's uncommitted work is copied (commands/carry.rs), before the copy starts.
pub async fn thread_wt_say(cwd: &str, carry: bool, branch: &str, onto: &str, late: &mut Option<String>, say: &(dyn Fn(String) + Sync)) -> String {
    let b = sanitize(branch);
    let r = git::run_ro(cwd, &["rev-parse", "--show-toplevel"]).await;
    let top = if r.code == 0 { r.out.trim().to_string() } else { String::new() };
    if top.is_empty() { return "skip: not a git repository".into() }
    let r = git::run_ro(cwd, &["rev-parse", "--show-prefix"]).await; if r.code != 0 { return err(&r) }
    let prefix = r.out.trim().to_string();
    // a folder inside another repository that does not track it (ignored, or never added) is no part of it: a worktree of that repository would not have it
    if !prefix.is_empty() && !is_tree(&git::run_ro(&top, &["cat-file", "-t", &format!("HEAD:{}", sub(&prefix))]).await) { return format!("skip: not a git repository (inside {top}, which does not track it)") }
    if git::run_ro(cwd, &["rev-parse", "--verify", "-q", "HEAD"]).await.code != 0 { return "skip: no commit yet".into() }
    // Git.exclude: /.backplane/ in the repository's info/exclude, once
    let r = git::run_ro(&top, &["rev-parse", "--path-format=absolute", "--git-common-dir", "--git-dir"]).await; if r.code != 0 { return err(&r) }
    let (common, gitdir) = r.out.trim().split_once('\n').map_or_else(|| (r.out.trim().to_string(), String::new()), |(c, g)| (c.trim().to_string(), g.trim().to_string()));
    if let Err(e) = crate::files::syncsafe::keep_worktrees_out_of_git(std::path::Path::new(&common)) { return format!("error: {common}/info/exclude: {e}") }
    // A named base (an Improvements send): that LOCAL branch and nothing else: no fetch, no origin default, no carried work; a base that is not there is an error, never main
    if !onto.is_empty() {
        let r = git::run_ro(&top, &["rev-parse", "--verify", "-q", &format!("refs/heads/{onto}^{{commit}}")]).await;
        if r.code != 0 { return format!("error: base branch {onto} does not exist") }
    }
    // Git.upstream: origin's default branch, fetched first (waited for 5 s at most when there is an earlier fetch); "" (HEAD) when there is no origin or uncommitted work is carried
    let from = if onto.is_empty() { fetch::base(&top, &gitdir, &common, carry, fetch::LIMITS).await } else { fetch::Base { name: onto.into(), at: onto.into(), late: None } };
    let mut base = from.at;
    // a subdirectory project may only exist on the checked-out branch
    if onto.is_empty() && !base.is_empty() && !prefix.is_empty() {
        let r = git::run_ro(&top, &["cat-file", "-t", &format!("{base}:{}", sub(&prefix))]).await;
        if !is_tree(&r) {
            let h = git::run_ro(&top, &["cat-file", "-t", &format!("HEAD:{}", sub(&prefix))]).await;
            if is_tree(&h) { base = String::new() } else { return format!("error: project directory {} is not a directory in {} or HEAD", sub(&prefix), from.name) }
        }
    }
    let path = format!("{top}/.backplane/worktrees/{}", b.replace('/', "-"));
    let mut args = vec!["--no-track", "-b", b.as_str(), path.as_str()]; if !base.is_empty() { args.push(&base) }
    let r = git::worktree_add(&top, &args).await; if r.code != 0 { return err(&r) }
    let cwd_out = if prefix.is_empty() { path.clone() } else { format!("{path}/{}", sub(&prefix)) };
    if carry && onto.is_empty() {
        if let Err(why) = super::carry::carry(&top, &path, say).await {
            // no half worktree stays: it and its branch were made just above, and nobody has been told of them
            if git::run(&top, &["worktree", "remove", "--force", "--force", &path]).await.code != 0 { let p = path.clone(); let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(p)).await; let _ = git::worktree_prune(&top).await; }
            let _ = git::run(&top, &["branch", "-D", &b]).await;
            return format!("error: {why}")
        }
    }
    *late = from.late.filter(|_| !base.is_empty());
    cwd_out
}

fn hardware(root: &str) -> bool { crate::files::kicad::canonical::hardware(root) }

async fn note(hub: &Arc<Hub>, th: &str, tone: &str, summary: String) -> Vec<serde_json::Value> {
    let at = super::now_s();
    vec![json!({"$":"ActivityLogged","thread":th,"act":super::plan::hub_id("g", at, hub.alloc_n(1) as usize),"tone":tone,"kind":"git","summary":summary,"at":at})]
}

/// The design files taken out of a hardware thread's new worktree: how many. Tried twice (another git may hold the index for a moment); when they stay in,
/// the thread is told, since its design edits then land in the worktree and not in the main checkout.
async fn taken_out(hub: &Arc<Hub>, th: &str, wt: &str) -> Option<usize> {
    use crate::files::kicad::canonical::strip_design;
    if let Ok(n) = strip_design(wt).await { return Some(n) }
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    match strip_design(wt).await {
        Ok(n) => Some(n),
        Err(e) => { let _ = hub.commit_many(&note(hub, th, "error", format!("the design files could not be taken out of this thread's worktree, so its changes to them stay there and do not show in the main checkout: {e}")).await).await; None }
    }
}

/// Hub.job.ready: the job's report lands only if the thread still has the provider and account binding it started with; then the change, the
/// record that the worktree was asked for again is cleared (Wt.answered) and the thread's waiting messages start (Wt.start, the agents'
/// `agents.start_queued`). A stale report only commits the change and the clearing.
async fn ready(hub: &Arc<Hub>, fold: Option<&Arc<tokio::sync::Mutex<super::fold::Fold>>>, th: &str, provider: &str, binding: &str, change: serde_json::Value) {
    let Some(fold) = fold else { let _ = hub.commit(&change).await; return }; // made again at the hub's start: no account or queue of this job's to look after
    let (same, answered, text) = {
        let mut f = fold.lock().await; let _ = f.sync(&hub.store);
        let now_provider = f.threads.get(th).map(|t| t.provider.clone()).unwrap_or_default();
        let now_binding = f.setting(&format!("account.thread.{th}.{now_provider}")).to_string();
        // Wt.start: the thread's waiting messages start unless held, running, or only handed-over context waits, or the project was removed meanwhile: then it rests, and they wait for the person
        let gone = f.threads.get(th).and_then(|t| f.projects.get(&t.project)).is_some_and(|p| p.removed);
        let go = !gone && f.setting(&format!("thread.config.hold.{th}")) != "on" && f.threads.get(th).map_or(false, |t| t.turn != "running") && f.queue(th).iter().any(|(m, _)| !m.starts_with("handoff:"));
        (now_provider == provider && now_binding == binding, !f.setting(&format!("wt.again.{th}")).is_empty(), go.then(|| f.queue_text(th)))
    };
    let mut ev = vec![change];
    if answered { ev.push(json!({"$":"SettingSet","key":format!("wt.again.{th}"),"value":"","at":super::now_s()})) }
    let _ = hub.commit_many(&ev).await;
    if let (true, Some(text), Some(s)) = (same, text, super::seam::current()) { if let Err(e) = s.start_queued(th, &text).await { eprintln!("commands: {th}: what waited for its worktree did not start: {e}") } }
}

/// WtJob.run for a new thread (`mode` the env the person asked: "auto" or "worktree") or a fork (`mode` "fork", `src` its source).
/// The job's reports are logged as the server's job does: the note, then the thread's folder (or its skip).
/// Tests of the requests keep the job quiet (its reports arrive on their own time).
pub static SUPPRESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What an Improvements send names: the local branch to start from and the branch to make (both empty: today's worktree).
#[derive(Clone, Default, Debug)]
/// `prefer`: the project's default base (setting worktree.base.<project> or worktree.base), used when no base was asked for and that local branch exists
pub struct Opts { pub base: String, pub branch: String, pub prefer: String }

pub fn spawn(hub: Arc<Hub>, fold: Arc<tokio::sync::Mutex<super::fold::Fold>>, th: String, root: String, mode: String, src: String, provider: String, binding: String, opts: Opts) {
    if cfg!(test) && SUPPRESS.load(std::sync::atomic::Ordering::Relaxed) { return }
    spawn_with(crate::copy::on(), hub, fold, th, root, mode, src, provider, binding, opts)
}
pub fn spawn_with(copy: bool, hub: Arc<Hub>, fold: Arc<tokio::sync::Mutex<super::fold::Fold>>, th: String, root: String, mode: String, src: String, provider: String, binding: String, opts: Opts) {
    if root.is_empty() { return }
    // A copied log skips the worktree unconditionally. Never probe its paths or
    // substitute "/" as a project, which starts a hardware scan of the filesystem.
    // an Improvements thread has its own wait; a copy makes no worktree. A fork's job ends when its source's files are in it
    let making = (!copy && !th.starts_with("improvement-")).then(|| Making::new(&hub, &th));
    tokio::spawn(async move { if copy || there(&root).await { job(copy, hub, Some(fold), th, root, mode, src, provider, binding, opts, making).await } });
}
/// Whether the project's folder is there: one that is gone gets no worktree and no "not a git repository" note, for the turn's start says it is gone
/// (agents::folder_gone). One that does not answer (its drive is gone) is waited for: the worktree is made once it is back.
async fn there(root: &str) -> bool {
    loop {
        let r = root.to_string();
        match crate::files::reach::apart(root, move || async move { crate::agents::folder_gone(&r, &r).is_none() }).await { Ok(there) => return there, Err(_) => tokio::time::sleep(std::time::Duration::from_secs(2)).await }
    }
}
/// A thread whose hub ended before its first worktree was reported gets one now, on a branch of its own: what the ended job left behind is not touched. `src`: the thread it is a fork of, "" for none.
pub fn again(hub: &Arc<Hub>, th: &str, root: &str, prefer: &str, src: &str) {
    if root.is_empty() { return }
    let making = Making::new(hub, th); let (hub, th, root, src) = (hub.clone(), th.to_string(), root.to_string(), src.to_string());
    let (mode, prefer) = if src.is_empty() { ("auto", prefer.to_string()) } else { ("fork", String::new()) }; // as each was first asked for
    tokio::spawn(async move {
        if !there(&root).await { return }
        let mut branch = String::new();
        for n in 0..100 {
            branch = temp_branch(seed(&th).wrapping_add(n));
            let there = git::run_ro(&root, &["show-ref", "--verify", "-q", &format!("refs/heads/{branch}")]).await.code == 0;
            if !there { break }
        }
        job(false, hub, None, th, root, mode.into(), src, String::new(), String::new(), Opts { branch, prefer, ..Default::default() }, Some(making)).await
    });
}
#[allow(clippy::too_many_arguments)]
async fn job(copy: bool, hub: Arc<Hub>, fold: Option<Arc<tokio::sync::Mutex<super::fold::Fold>>>, th: String, root: String, mode: String, src: String, provider: String, binding: String, opts: Opts, making: Option<Making>) {
        if !copy {
            if let Err(why) = crate::files::history_guard::check(&hub, &th, None).await {
                if let Some(m) = &making { m.failed(&why) }
                let _ = hub.commit_many(&note(&hub, &th, "error", why).await).await;
                return;
            }
        }
        let mut opts = opts;
        if opts.base.is_empty() && !opts.prefer.is_empty() && !copy && git::run_ro(&root, &["rev-parse", "--verify", "-q", &format!("refs/heads/{}^{{commit}}", opts.prefer)]).await.code == 0 { opts.base = opts.prefer.clone() }
        let named = !opts.base.is_empty();
        let carry = !copy && mode != "fork" && !named && { let r = root.clone(); tokio::task::spawn_blocking(move || hardware(&r)).await.unwrap_or(false) };
        let branch = if sanitize(&opts.branch).is_empty() { temp_branch(seed(&th)) } else { opts.branch.clone() };
        let mut late = None;
        let mut r = if copy { "skip: not a git repository".to_string() } else { thread_wt_say(&root, carry, &branch, &opts.base, &mut late, &|what| if let Some(m) = &making { m.copies(what) }).await };
        if mode == "fork" && !git::failed(&r) && !r.starts_with("skip: ") {
            let n = git::checkpoint_count(&r, &src).await;
            if n > 0 { let (c, t) = (r.clone(), src.clone()); let _ = crate::files::reach::apart(&r, move || async move { git::checkpoint_revert(&c, &t, n - 1).await }).await; }
        }
        if r.starts_with("skip: ") || git::failed(&r) {
            let (tone, why) = if r.starts_with("skip: ") { (if mode == "worktree" { "error" } else { "info" }, r[6..].to_string()) } else { r = r.trim().to_string(); ("error", r.clone()) };
            if let Some(m) = making.as_ref().filter(|_| !r.starts_with("skip: ")) { m.failed(&why) }
            if named && !r.starts_with("skip: ") {
                // a base was asked for in a repository: this thread never falls back to the project folder from here (the folder is the guarded line); a folder that is no repository has nothing to guard
                let _ = hub.commit_many(&note(&hub, &th, "error", format!("could not make the worktree from {}: {why}", opts.base)).await).await;
                return;
            }
            let _ = hub.commit_many(&note(&hub, &th, tone, format!("working in the project folder: {why}")).await).await;
            ready(&hub, fold.as_ref(), &th, &provider, &binding, json!({"$":"WorktreeSkipped","id":th,"at":super::now_s()})).await;
        } else {
            // a hardware project: the thread works in the main checkout for design files, and this
            // worktree (with its design files taken out) holds its code (agents/design.rs)
            let hw = { let rr = root.clone(); tokio::task::spawn_blocking(move || hardware(&rr)).await.unwrap_or(false) };
            let stripped = if hw { taken_out(&hub, &th, &r).await } else { None };
            if stripped.is_some() { let _ = hub.commit_many(&[json!({"$":"SettingSet","key":crate::agents::design::main_key(&th),"value":"on","at":super::now_s()})]).await; }
            if let Some(l) = late { let _ = hub.commit_many(&note(&hub, &th, "warn", l).await).await; }
            ready(&hub, fold.as_ref(), &th, &provider, &binding, json!({"$":"WorktreeSet","id":th,"branch":sanitize(&branch),"worktree":r,"at":super::now_s()})).await;
            let what = match stripped { Some(n) => format!("code worktree {r} ({n} design file{} left in the main checkout, where this thread edits them)", if n == 1 { "" } else { "s" }), None => format!("worktree {r}{}", if carry { " (with the folder's uncommitted work)" } else { "" }) };
            let _ = hub.commit_many(&note(&hub, &th, "info", what).await).await;
            tokio::spawn(crate::files::newindex::settle(r)); // the thread has its folder: nothing waits for this
        }
        drop(making);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test] async fn a_folder_that_is_not_a_repository_is_skipped() {
        let d = crate::plat::tmp::dir("wt");
        assert_eq!(thread_wt(d.to_str().unwrap(), false, "backplane/x", "", &mut None).await, "skip: not a git repository");
    }
    #[tokio::test] async fn a_repository_gets_a_worktree_on_its_own_branch_and_carries_code_but_never_kicad_documents() {
        // The hybrid split: uncommitted code rides into the thread's worktree; KiCad documents
        // do not (they live once in the main folder — kicad/canonical.rs).
        let d = crate::plat::tmp::dir("wt2");
        let p = d.to_str().unwrap();
        let g = |a: &[&str]| { let o = std::process::Command::new("git").args(a).current_dir(p).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap(); assert!(o.status.success(), "{a:?}"); };
        g(&["init", "-q"]); std::fs::write(d.join("a.kicad_pro"), "{}").unwrap(); g(&["add", "."]); g(&["commit", "-qm", "x"]);
        assert!(thread_wt(p, false, "backplane/none", "", &mut None).await.starts_with("skip:") == false);
        std::fs::write(d.join("new.kicad_sch"), "uncommitted").unwrap();
        std::fs::write(d.join("code.rs"), "uncommitted code").unwrap();
        let r = thread_wt(p, true, "backplane/carry1", "", &mut None).await;
        assert!(r.ends_with("/.backplane/worktrees/backplane-carry1"), "{r}");
        assert_eq!(std::fs::read_to_string(format!("{r}/code.rs")).unwrap(), "uncommitted code");
        assert!(!std::path::Path::new(&format!("{r}/new.kicad_sch")).exists(), "a KiCad document is never carried into a worktree");
        assert_eq!(std::fs::read_to_string(d.join("new.kicad_sch")).unwrap(), "uncommitted", "and stays in the main folder");
    }
    /// `/.backplane/` was always put behind what `info/exclude` holds, and a thread got its worktree wherever that could be done.
    #[cfg(unix)] #[tokio::test] async fn a_thread_gets_its_worktree_where_the_exclude_file_can_only_be_added_to() {
        use std::os::unix::fs::PermissionsExt; use crate::files::syncsafe::tests::{a_write_under_way, git}; let ours = "\n# Backplane thread worktrees\n/.backplane/\n";
        // its folder takes no new file
        let d = a_write_under_way("wt-shut"); let p = d.to_string_lossy().into_owned(); let info = d.join(".git/info"); std::fs::create_dir_all(&info).unwrap(); std::fs::write(info.join("exclude"), "*.log").unwrap();
        let mode = |m| std::fs::set_permissions(&info, std::fs::Permissions::from_mode(m)).unwrap(); mode(0o500);
        let (a, b) = (thread_wt(&p, false, "one", "", &mut None).await, thread_wt(&p, false, "two", "", &mut None).await); mode(0o755);
        assert!(a.ends_with("/.backplane/worktrees/one") && b.ends_with("/.backplane/worktrees/two"), "{a} {b}"); assert!(std::fs::read_to_string(info.join("exclude")).unwrap().ends_with(&format!("*.log{ours}")), "once");
        // a link to a file that is not there yet
        let d = a_write_under_way("wt-link"); let p = d.to_string_lossy().into_owned(); let ex = d.join(".git/info/exclude"); std::fs::create_dir_all(d.join(".git/info")).unwrap(); let _ = std::fs::remove_file(&ex);
        let away = crate::plat::tmp::dir("wt-link-away"); std::os::unix::fs::symlink(away.join("rules"), &ex).unwrap();
        let a = thread_wt(&p, false, "one", "", &mut None).await; assert!(a.ends_with("/.backplane/worktrees/one"), "{a}");
        assert!(std::fs::read_to_string(away.join("rules")).unwrap().ends_with(ours)); assert!(ex.symlink_metadata().unwrap().is_symlink()); assert!(!git(&d, &["status", "--porcelain"]).contains(".backplane"));
        // a link that leads nowhere at all: said, and no worktree
        let d = a_write_under_way("wt-nowhere"); let p = d.to_string_lossy().into_owned(); let ex = d.join(".git/info/exclude"); std::fs::create_dir_all(d.join(".git/info")).unwrap(); let _ = std::fs::remove_file(&ex);
        std::os::unix::fs::symlink(away.join("no/such/rules"), &ex).unwrap(); let a = thread_wt(&p, false, "one", "", &mut None).await; assert!(a.starts_with("error"), "{a}");
    }
    #[tokio::test] async fn design_files_that_stay_in_a_worktree_are_said_in_the_thread() {
        let home = crate::plat::tmp::dir("strip-home"); let hub = Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let d = crate::plat::tmp::dir("strip-said"); let p = d.to_str().unwrap();
        let g = |a: &[&str]| { let o = std::process::Command::new("git").args(a).current_dir(p).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap(); assert!(o.status.success(), "{a:?}") };
        g(&["init", "-q"]); std::fs::write(d.join("a.kicad_pro"), "{}").unwrap(); std::fs::write(d.join("a.kicad_pcb"), "(pcb)").unwrap(); g(&["add", "."]); g(&["commit", "-qm", "x"]);
        let r = thread_wt(p, false, "backplane/said", "", &mut None).await; let lock = d.join(".git/worktrees/backplane-said/index.lock");
        let said = |n0: usize| hub.store.range(n0, hub.store.len()).unwrap().iter().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).collect::<Vec<_>>();
        // held for good: one line that says so, and the files are still there
        std::fs::write(&lock, "").unwrap(); let n0 = hub.store.len(); assert_eq!(taken_out(&hub, "t1", &r).await, None);
        let ev = said(n0); assert_eq!(ev.len(), 1, "{ev:?}"); assert_eq!((ev[0]["$"].as_str(), ev[0]["thread"].as_str(), ev[0]["tone"].as_str()), (Some("ActivityLogged"), Some("t1"), Some("error")));
        assert!(ev[0]["summary"].as_str().unwrap().contains("index.lock"), "{}", ev[0]); assert!(std::path::Path::new(&r).join("a.kicad_pcb").exists());
        // held for a moment: the second try does it, and nothing is said
        let l2 = lock.clone(); tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_millis(300)).await; std::fs::remove_file(l2).unwrap(); });
        let n0 = hub.store.len(); assert!(taken_out(&hub, "t1", &r).await.unwrap() >= 1); assert!(said(n0).is_empty()); assert!(!std::path::Path::new(&r).join("a.kicad_pcb").exists());
    }
}
