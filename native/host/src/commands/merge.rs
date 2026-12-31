//! A thread whose branch is merged into main settles by itself, and its worktree and branch go (the person's word, 2026-11-06).
//! The Bend hub asked gh for merged pull requests (server.bend `MergeJob`); a branch that reaches main locally (a fast-forward, a rebase)
//! has no pull request, so this reads git itself: the branch made commits of its own (its tip is not where it was created) and its tip
//! is in main. Once settled, a clean worktree of ours is checkpointed (a hidden ref), removed, and the branch deleted.
//! Nothing here runs on a copy of a log (it writes git).
use super::{fold::Fold, plan};
use crate::{api::{Fut, Ticker}, files::git, hub::Hub};
use serde_json::{json, Value};
use std::sync::Arc;

/// Still at work: waiting messages, an open ask, background or watched rows, a child thread running.
fn busy(f: &Fold, th: &str) -> bool {
    !f.queue(th).is_empty() || f.asks.values().any(|a| a.thread == th)
        || !f.setting(&format!("bg.{th}")).is_empty() || !f.setting(&format!("watch.{th}")).is_empty()
        || f.threads.iter().any(|(c, t)| t.turn == "running" && f.setting(&format!("thread.parent.{c}")) == th)
}

pub struct MergeTicker { pub fold: Arc<tokio::sync::Mutex<Fold>>, /// per thread: the entry count and the tool-call texts read at it
    pub seen: std::sync::Mutex<std::collections::HashMap<String, (usize, Vec<String>)>>, pub not_in: NotIn, pub quiet: super::quiet::Quiet }

pub(super) const MAINS: &[&str] = &["refs/heads/main", "refs/heads/master", "refs/remotes/origin/main", "refs/remotes/origin/master"];

/// Where the thread's work stands: its tip (the worktree's HEAD while the worktree is there, so a branch deleted later is still known;
/// else the branch) and the commit the work began at (the oldest line of that reflog). Neither known: None, and the thread is left alone.
/// The second: whether every git that was asked gave an answer (a yes, or a plain no).
async fn tip_born(root: &str, branch: &str, wt: &str) -> (Option<(String, String)>, bool) {
    let mut sure = true;
    let mut places: Vec<(&str, String)> = vec![];
    if has_wt(wt) { places.push((wt, "HEAD".into())) }
    places.push((root, format!("refs/heads/{branch}")));
    for (cwd, r) in places {
        let tip = git::run_ro(cwd, &["rev-parse", "--verify", "-q", &format!("{r}^{{commit}}")]).await;
        if tip.code != 0 { sure &= tip.code == 1; continue }
        let log = git::run_ro(cwd, &["reflog", "show", "--format=%H", &r]).await;
        let born = if log.code == 0 { log.out.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string() } else { String::new() };
        sure &= log.code == 0;
        if born.is_empty() { continue }
        return (Some((tip.out.trim().to_string(), born)), sure);
    }
    (None, sure)
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Lane { /// no commit of its own, or its tip is not known
    Empty, /// every commit it made is in main, by this way
    Landed(&'static str), /// a commit main lacks
    Pending }

/// Main commits a tip was found not to be in, so a quiet lane is not worked out again every minute (up to 300 commits' diffs a time).
/// Only that answer is kept: "landed" makes the hub delete a branch, so it is worked out each time. The key is what the answer is made from:
/// the folder, git's settings there (a diff setting changes patch-ids), main's commit and the tip; the merge base follows from the two commits.
/// What no key holds (.gitattributes, replaced or newly fetched old history, a git killed half way) can only make a merge show late, by `keep`.
/// (folder, git's settings there, a main's commit, the lane's tip)
pub(super) type Key = (String, u64, String, String);
pub struct NotIn { known: std::sync::Mutex<std::collections::HashMap<Key, std::time::Instant>>, pub(super) keep: std::time::Duration,
    #[cfg(test)] worked: std::sync::atomic::AtomicUsize }
impl Default for NotIn {
    fn default() -> Self { NotIn { known: Default::default(), keep: std::time::Duration::from_secs(3600), #[cfg(test)] worked: Default::default() } }
}
impl NotIn {
    pub(super) fn has(&self, k: &Key) -> bool { self.known.lock().unwrap().get(k).is_some_and(|t| t.elapsed() < self.keep) }
    fn add(&self, k: Key) { let mut m = self.known.lock().unwrap(); m.retain(|_, t| t.elapsed() < self.keep); m.insert(k, std::time::Instant::now()); }
}
/// git's settings as they hold in `root`, hashed; None when git did not say (then nothing is kept).
async fn settings(root: &str) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let c = git::run_ro(root, &["config", "--list", "-z"]).await;
    if c.code != 0 { return None }
    let mut h = std::collections::hash_map::DefaultHasher::new(); c.out.hash(&mut h); Some(h.finish())
}

/// How one lane's work stands against the main lines (`main`, `master`, `origin/main`, `origin/master`: a push moves the latter):
/// "ancestor" (a fast-forward or a merge: the tip is in main), "cherry-pick" (every commit it has that main lacks has a patch-id twin in main)
/// or "squash" (its whole change is one commit of main). `Pending` while any of its commits is not in main.
pub async fn lane(not_in: &NotIn, root: &str, branch: &str, wt: &str) -> Lane { ask(not_in, root, branch, wt).await.0 }
/// `lane`, and when every git answered and it is not landed: the mains `not_in` holds it by (none for an empty one). What quiet.rs may keep.
pub(super) async fn ask(not_in: &NotIn, root: &str, branch: &str, wt: &str) -> (Lane, Option<Vec<Key>>) {
    let (found, mut sure) = tip_born(root, branch, wt).await;
    let Some((tip, born)) = found else { return (Lane::Empty, sure.then(Vec::new)) };
    if tip == born { return (Lane::Empty, sure.then(Vec::new)) }
    // the mains' commits, read once; everything below asks about these commits, not the names, so an answer is about exactly its key
    let refs = git::run_ro(root, &[&["for-each-ref", "--format=%(refname) %(objectname)"], MAINS].concat()).await;
    let mut mains: Vec<&str> = vec![];
    for m in MAINS { if let Some(c) = refs.out.lines().find_map(|l| l.strip_prefix(m)?.strip_prefix(' ')) { if !mains.contains(&c) { mains.push(c) } } }
    let set = settings(root).await; sure &= refs.code == 0 && set.is_some(); let mut held = vec![];
    for m in mains {
        let key = set.map(|s| (root.to_string(), s, m.to_string(), tip.clone()));
        if let Some(k) = key.as_ref().filter(|k| not_in.has(k)) { held.push(k.clone()); continue }
        #[cfg(test)] not_in.worked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let anc = git::run_ro(root, &["merge-base", "--is-ancestor", &tip, m]).await.code;
        if anc == 0 { return (Lane::Landed("ancestor"), None) }
        let c = git::run_ro(root, &["cherry", m, &tip]).await;
        if c.code == 0 && c.out.lines().any(|l| l.starts_with('-')) && !c.out.lines().any(|l| l.starts_with('+')) { return (Lane::Landed("cherry-pick"), None) }
        let sq = git::sh_ro("mb=$(git merge-base \"$1\" \"$2\") || exit 1; d=$(git diff \"$mb\" \"$2\" | git patch-id --stable | cut -d' ' -f1); [ -n \"$d\" ] || exit 1; \
git log -p --no-merges -n 300 --format='commit %H' \"$mb..$1\" | git patch-id --stable | cut -d' ' -f1 | grep -qx \"$d\"", &[m, &tip], root, &[]).await;
        if sq.code == 0 { return (Lane::Landed("squash"), None) }
        // each git said no (another code is a git that failed: asked again next time)
        if let (1, 0, 1, Some(k)) = (anc, c.code, sq.code, key) { held.push(k.clone()); not_in.add(k) } else { sure = false }
    }
    (Lane::Pending, sure.then_some(held))
}
/// Where each lane of a thread stands, by what is known of the quiet ones. Once one has landed the thread's folders and branches may go, so then
/// git is asked about every lane.
async fn states(quiet: &super::quiet::Quiet, not_in: &NotIn, root: &str, lanes: &[(String, String)]) -> Vec<Lane> {
    let mut all = vec![];
    for (b, w) in lanes { all.push(quiet.lane(not_in, root, b, w).await) }
    if all.iter().any(|(s, _)| matches!(s, Lane::Landed(_))) {
        for ((b, w), s) in lanes.iter().zip(&mut all).filter(|(_, s)| s.1) { *s = (lane(not_in, root, b, w).await, false) }
    }
    all.into_iter().map(|s| s.0).collect()
}
#[cfg(test)]
pub async fn landed(root: &str, branch: &str, wt: &str) -> Option<&'static str> { match lane(&NotIn::default(), root, branch, wt).await { Lane::Landed(h) => Some(h), _ => None } }

/// The branches and worktrees a thread made itself, read from its own tool calls: a path under `.backplane/worktrees/<name>`, and the name
/// after `-b`, `-B` or `-c` (`git worktree add -b`, `git checkout -b`, `git switch -c`). Each is (branch, worktree folder or "").
pub fn made_lanes(texts: &[String], root: &str, skip_wt: &str) -> Vec<(String, String)> {
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let mut names: Vec<String> = vec![];
    let mut add = |n: &str| { let n = n.trim_matches(|c| c == '.' || c == '-'); if !n.is_empty() && !matches!(n, "main" | "master") && !names.iter().any(|x| x == n) { names.push(n.to_string()) } };
    for t in texts {
        let mut rest = t.as_str();
        while let Some(i) = rest.find(".backplane/worktrees/") { rest = &rest[i + 21..]; let n: String = rest.chars().take_while(|c| ok(*c)).collect(); add(&n) }
        let tok: Vec<&str> = t.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ';').filter(|x| !x.is_empty()).collect();
        for w in tok.windows(2) { if matches!(w[0], "-b" | "-B" | "-c") { let n = w[1].trim_start_matches("refs/heads/"); if n.chars().all(|c| ok(c) || c == '/') { add(n) } } }
    }
    names.into_iter().map(|n| { let wt = format!("{root}/.backplane/worktrees/{n}"); (n, if wt == skip_wt { String::new() } else { wt }) }).collect()
}

/// The lane's worktree is one of ours and stands.
pub(super) fn has_wt(wt: &str) -> bool { ours(wt) && std::path::Path::new(wt).join(".git").exists() }
fn ours(wt: &str) -> bool { wt.contains("/.backplane/worktrees/") && !wt.contains("..") }

/// Whether a merged thread still lives in its worktree. A merge is not the thread's end: a turn the restart cut goes on there, background work and watches run there, a queued message or an open
/// ask will start a turn there. `running` alone is not enough: a restart turns a running thread `interrupted` first, and this ticker used to take its folder before it could carry on.
pub fn in_use(f: &Fold, th: &str) -> bool {
    let Some(t) = f.threads.get(th) else { return false };
    // (`settled` is no help here: ThreadMerged settles a thread the moment the merge is seen, whatever it is doing)
    matches!(t.turn.as_str(), "running" | "interrupted") || !f.setting(&format!("carry.wait.{th}")).is_empty() || !f.queue(th).is_empty()
        || f.asks.values().any(|a| a.thread == th)
        || ["bg", "watch"].iter().any(|k| f.setting(&format!("{k}.{th}")).split('\n').any(|l| !l.is_empty() && !crate::agents::bg::ended(l)))
}
/// Whether a process works in this folder (a shell, a build, a monitor the log knows nothing of). Linux only: elsewhere the log's word stands.
fn process_in(wt: &str) -> bool {
    let Ok(d) = std::fs::read_dir("/proc") else { return false };
    let inside = |p: &std::path::Path| p.starts_with(wt);
    d.flatten().filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())).any(|e| std::fs::read_link(e.path().join("cwd")).map_or(false, |c| inside(&c)))
}

/// Removes a landed lane's worktree and branch: nothing when the worktree has uncommitted work. True when it went.
async fn clean_up(root: &str, th: &str, branch: &str, wt: &str) -> bool {
    // The worktree HEAD can be a different branch. An absent reflog also looks
    // like an empty lane. Check the actual refs independently before removing either.
    let safe = |b: String| async move {
        let reference = format!("refs/heads/{b}");
        let tip = git::run_ro(root, &["rev-parse", "--verify", "-q", &reference]).await;
        if tip.code == 1 { return None }
        if tip.code != 0 { return Some(false) }
        Some(match lane(&NotIn::default(), root, &b, "").await {
            Lane::Landed(_) => true,
            Lane::Pending => false,
            Lane::Empty => {
                let refs = git::run_ro(root, &[&["for-each-ref", "--format=%(refname)", "--contains", tip.out.trim()], MAINS].concat()).await;
                refs.code == 0 && refs.out.lines().any(|r| MAINS.contains(&r))
            }
        })
    };
    let mut branches = match safe(branch.to_string()).await {
        Some(true) => vec![branch.to_string()],
        Some(false) => return false,
        None => vec![], // never delete a ref created after the lookup
    };
    let present = std::path::Path::new(wt).join(".git");
    if ours(wt) && match present.try_exists() { Ok(yes) => yes, Err(_) => return false } {
        let st = git::run_ro(wt, &["status", "--porcelain", "-uall"]).await;
        if st.code != 0 || !st.out.trim().is_empty() { return false }
        let on = git::run_ro(wt, &["symbolic-ref", "--short", "-q", "HEAD"]).await; // the branch it is really on
        if on.code == 1 {
            let head = git::run_ro(wt, &["rev-parse", "--verify", "HEAD"]).await;
            if head.code != 0 || head.out.trim().is_empty() { return false }
            let mut refs = MAINS.iter().map(|r| r.to_string()).collect::<Vec<_>>();
            if !branches.is_empty() { refs.push(format!("refs/heads/{branch}")) }
            let mut args = vec!["for-each-ref", "--format=%(refname)", "--contains", head.out.trim()];
            args.extend(refs.iter().map(String::as_str));
            let found = git::run_ro(root, &args).await;
            if found.code != 0 || !found.out.lines().any(|r| refs.iter().any(|name| name == r)) { return false }
        } else if on.code != 0 || on.out.trim().is_empty() { return false }
        else if !branches.iter().any(|b| b == on.out.trim()) {
            if safe(on.out.trim().to_string()).await != Some(true) { return false }
            branches.push(on.out.trim().to_string());
        }
        let n = git::checkpoint_count(wt, th).await;
        if git::checkpoint_capture(wt, th, n).await.is_err() { return false }
        let of = std::path::PathBuf::from(wt); let entry = std::fs::read_to_string(&present).ok().and_then(|t| Some(of.join(t.strip_prefix("gitdir:")?.trim())));
        if git::run(root, &["worktree", "remove", wt]).await.code != 0 {
            // git takes the worktree off its list also when it could not remove a file in it (a container's, ignored): there is no worktree any more then,
            // only a folder no git works in, and nothing later would clear it or its branch. What can go goes; the container's files stay
            if entry.is_none_or(|e| e.exists()) { return false }
            let _ = tokio::task::spawn_blocking(move || { for e in std::fs::read_dir(&of).into_iter().flatten().flatten() { let p = e.path(); let _ = if e.file_type().is_ok_and(|t| t.is_dir()) { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) }; } let _ = std::fs::remove_dir(&of); }).await;
        }
    }
    let _ = git::worktree_prune(root).await;
    // landed was checked against main just before: -D, since a branch main contains (by patch-id too) but HEAD does not trips -d; one
    // already deleted is as good; main itself and the branch the project folder is on stay
    let here = git::run_ro(root, &["symbolic-ref", "--short", "-q", "HEAD"]).await.answer().to_string();
    let mut all = true;
    for b in branches.iter().filter(|b| !matches!(b.as_str(), "main" | "master") && **b != here) {
        if git::run_ro(root, &["rev-parse", "--verify", "-q", &format!("refs/heads/{b}")]).await.code == 0 && git::run(root, &["branch", "-D", b]).await.code != 0 { all = false }
    }
    all
}

impl MergeTicker {
    /// The thread's tool calls (its activity rows), read again only when the thread has new entries.
    async fn calls(&self, hub: &Arc<Hub>, th: &str, count: usize) -> Vec<String> {
        if let Some((n, v)) = self.seen.lock().unwrap().get(th) { if *n == count { return v.clone() } }
        let v: Vec<String> = super::entries_of(hub, th).await.entries.into_iter().filter(|l| !l.msg).map(|l| l.text).collect();
        self.seen.lock().unwrap().insert(th.to_string(), (count, v.clone()));
        v
    }
}

impl Ticker for MergeTicker {
    fn every_s(&self) -> u64 { 60 }
    fn tick<'a>(&'a self, hub: &'a Arc<Hub>, now: u64) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if crate::copy::on() { return vec![] }
            // (thread, project folder, hub-assigned branch, its worktree, merge recorded, entry count)
            let cands: Vec<(String, String, String, String, bool, usize)> = {
                let mut f = self.fold.lock().await;
                if f.sync(&hub.store).is_err() { return vec![] }
                f.threads.iter().filter(|(_, t)| !t.deleted && !t.branch.is_empty() && t.turn != "running")
                    .filter_map(|(th, t)| {
                        let p = f.projects.get(&t.project).filter(|p| !p.removed && !p.root.is_empty())?;
                        if busy(&f, th) { return None }
                        let recorded = !f.setting(&format!("merged.{th}")).is_empty();
                        // not yet merged: due as Merge.due; merged already: only its leftovers (a worktree) are looked at
                        let due = !plan::merged(&f, th, "", now).is_empty();
                        if !due && !(recorded && !t.worktree.is_empty()) { return None }
                        Some((th.clone(), p.root.clone(), t.branch.clone(), t.worktree.clone(), recorded, f.count.get(th).copied().unwrap_or(0)))
                    }).collect()
            };
            for (th, root, branch, wt, recorded, count) in cands {
                // the lanes: the hub's branch and worktree, and any the thread made itself (its commits may be on a branch it chose)
                let mut lanes = vec![(branch.clone(), wt.clone())];
                lanes.extend(made_lanes(&self.calls(hub, &th, count).await, &root, &wt));
                let states = states(&self.quiet, &self.not_in, &root, &lanes).await;
                // settled: some lane landed and none has a commit main lacks
                if !states.iter().any(|s| matches!(s, Lane::Landed(_))) || states.iter().any(|s| *s == Lane::Pending) { continue }
                if !recorded {
                    let ev = { let f = self.fold.lock().await; plan::merged(&f, &th, "", now) };
                    if ev.is_empty() || hub.commit_many(&ev).await.is_err() { continue }
                }
                // the merge is recorded; the folders wait until the thread is done with them (this ticker comes back every minute while a worktree stands)
                { let mut f = self.fold.lock().await; if f.sync(&hub.store).is_err() || in_use(&f, &th) { continue } }
                for ((b, w), s) in lanes.iter().zip(&states) {
                    if !w.is_empty() && process_in(w) { continue }
                    let went = match s { Lane::Pending => false, Lane::Empty if w.is_empty() => false, _ => clean_up(&root, &th, b, w).await };
                    if went && *w == wt && !wt.is_empty() {
                        let ev = vec![json!({"$":"WorktreeRemoved","id":th,"at":now}),
                            json!({"$":"ActivityLogged","thread":th,"act":plan::hub_id("g", now, hub.revision().await as usize),"tone":"info","kind":"git","summary":format!("worktree and branch {b} removed after the merge"),"at":now})];
                        let _ = hub.commit_many(&ev).await;
                    }
                }
            }
            vec![]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    fn sh(d: &Path, a: &[&str]) -> String { let o = std::process::Command::new("git").args(a).current_dir(d).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap(); assert!(o.status.success(), "{a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).trim().to_string() }
    fn repo(name: &str) -> crate::plat::tmp::TempDir {
        let d = crate::plat::tmp::dir(&format!("merge-{name}"));
        sh(&d, &["init", "-q", "-b", "main"]); std::fs::write(d.join("f"), "a\n").unwrap(); sh(&d, &["add", "f"]); sh(&d, &["commit", "-q", "-m", "a"]); d
    }
    fn mk(d: &Path, name: &str) -> String { let wt = format!("{}/.backplane/worktrees/{name}", d.display()); sh(d, &["worktree", "add", "-q", "-b", name, &wt]); wt }
    fn commit(wt: &str, file: &str, text: &str, msg: &str) { std::fs::write(Path::new(wt).join(file), text).unwrap(); sh(Path::new(wt), &["add", file]); sh(Path::new(wt), &["commit", "-q", "-m", msg]); }

    /// A container wrote into the worktree as another user, into a folder git ignores: git removes the rest and gives up, but the worktree is off its list.
    #[cfg(unix)] #[tokio::test] async fn a_landed_worktree_with_files_that_cannot_be_removed_is_cleared_all_the_same() {
        use std::os::unix::fs::PermissionsExt; let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let d = repo("wt-container"); let r = d.to_str().unwrap(); std::fs::write(d.join(".gitignore"), "data/\n").unwrap(); sh(&d, &["add", ".gitignore"]); sh(&d, &["commit", "-q", "-m", "ignore"]);
        let wt = mk(&d, "w1"); commit(&wt, "g", "g\n", "g"); sh(&d, &["merge", "-q", "--ff-only", "w1"]);
        let data = Path::new(&wt).join("data"); std::fs::create_dir(&data).unwrap(); std::fs::write(data.join("db"), "x").unwrap(); mode(&data, 0o555);
        if std::fs::write(data.join("probe"), "").is_ok() { return } // root writes everywhere
        let went = clean_up(r, "t1", "w1", &wt).await; let there: Vec<_> = std::fs::read_dir(&wt).unwrap().flatten().map(|e| e.file_name()).collect(); mode(&data, 0o755);
        assert!(went, "it is no worktree any more"); assert_eq!(there, ["data"], "the container's files stay, the rest goes"); assert_eq!(git::run_ro(r, &["rev-parse", "--verify", "-q", "refs/heads/w1"]).await.code, 1);
    }
    #[tokio::test] async fn r120_a_landed_checkout_does_not_clear_the_previous_branch() {
        let d = repo("switched"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1");
        commit(&wt, "private", "only here", "unmerged");
        let tip = sh(&d, &["rev-parse", "w1"]);
        sh(Path::new(&wt), &["checkout", "-qb", "other", "main"]);
        commit(&wt, "public", "ok", "landed");
        sh(&d, &["merge", "-q", "--ff-only", "other"]);
        assert_eq!(landed(r, "w1", &wt).await, Some("ancestor"));
        clean_up(r, "t1", "w1", &wt).await;
        assert_eq!(sh(&d, &["rev-parse", "--verify", "refs/heads/w1"]), tip);
    }
    #[tokio::test] async fn r120_missing_reflogs_do_not_make_a_branch_disposable() {
        let d = repo("nolog"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1");
        commit(&wt, "private", "only here", "unmerged");
        let gd = sh(Path::new(&wt), &["rev-parse", "--absolute-git-dir"]);
        std::fs::remove_file(Path::new(&gd).join("logs/HEAD")).unwrap();
        std::fs::remove_file(d.join(".git/logs/refs/heads/w1")).unwrap();
        assert_eq!(lane(&NotIn::default(), r, "w1", &wt).await, Lane::Empty);
        // A sibling landed, so the ticker also tries the apparently empty lane.
        assert!(!clean_up(r, "t1", "w1", &wt).await);
        assert!(Path::new(&wt).join("private").exists());
    }
    #[tokio::test] async fn r120_detached_and_missing_branches_need_a_contained_head() {
        for missing in [false, true] {
            let d = repo("detach"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1");
            commit(&wt, "b", "b", "landed");
            sh(&d, &["merge", "-q", "--ff-only", "w1"]);
            sh(Path::new(&wt), &["checkout", "-q", "--detach"]);
            if missing { sh(&d, &["branch", "-d", "w1"]); }
            commit(&wt, "private", "only here", "detached");
            assert!(!clean_up(r, "t1", "w1", &wt).await);
            assert!(Path::new(&wt).join("private").exists());
            sh(Path::new(&wt), &["checkout", "-q", "--detach", "main"]);
            assert!(clean_up(r, "t1", "w1", &wt).await);
            assert!(!Path::new(&wt).exists());
        }
    }
    #[tokio::test] async fn r120_git_calls() {
        let d = repo("calls"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1");
        commit(&wt, "b", "b", "b");
        let lanes = vec![("w1".to_string(), wt.clone())];
        let q = super::super::quiet::Quiet::at_once(); let k = NotIn::default();
        let count = || git::started(r).len() + git::started(&wt).len();
        for _ in 0..3 { assert_eq!(states(&q, &k, r, &lanes).await, [Lane::Pending]); }
        let idle = count();
        assert_eq!(states(&q, &k, r, &lanes).await, [Lane::Pending]);
        eprintln!("r120 quiet git calls {}", count() - idle);
        sh(&d, &["merge", "-q", "--ff-only", "w1"]);
        assert_eq!(states(&q, &k, r, &lanes).await, [Lane::Landed("ancestor")]);
        let before = count();
        assert!(clean_up(r, "t1", "w1", &wt).await);
        eprintln!("r120 cleanup git calls {}", count() - before);
    }
    #[tokio::test] async fn a_fast_forward_lands_and_goes_with_its_worktree_and_branch() {
        let d = repo("ff"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1");
        assert!(landed(r, "w1", &wt).await.is_none(), "a fresh branch is not landed, though its tip is in main");
        commit(&wt, "b", "b\n", "b");
        assert!(landed(r, "w1", &wt).await.is_none(), "work main does not have is not landed");
        sh(&d, &["merge", "-q", "--ff-only", "w1"]);
        assert_eq!(landed(r, "w1", &wt).await, Some("ancestor"));
        assert!(clean_up(r, "t1", "w1", &wt).await);
        assert!(!Path::new(&wt).exists());
        assert!(git::run_ro(r, &["rev-parse", "--verify", "-q", "refs/heads/w1"]).await.code != 0, "the branch is deleted");
    }
    #[tokio::test] async fn a_cherry_pick_lands_and_a_half_landed_branch_does_not() {
        let d = repo("cp"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1");
        commit(&wt, "b", "b\n", "b"); commit(&wt, "c", "c\n", "c");
        let (b, c) = (sh(&d, &["rev-parse", "w1~1"]), sh(&d, &["rev-parse", "w1"]));
        std::fs::write(d.join("g"), "g\n").unwrap(); sh(&d, &["add", "g"]); sh(&d, &["commit", "-q", "-m", "g"]); // main has moved: the picks are new commits
        sh(&d, &["cherry-pick", &b]);
        assert!(landed(r, "w1", &wt).await.is_none(), "one of two commits is on main");
        sh(&d, &["cherry-pick", &c]);
        assert_eq!(landed(r, "w1", &wt).await, Some("cherry-pick"));
    }
    #[tokio::test] async fn a_squash_lands() {
        let d = repo("sq"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1");
        commit(&wt, "b", "b\n", "b"); commit(&wt, "c", "c\n", "c");
        sh(&d, &["merge", "-q", "--squash", "w1"]); sh(&d, &["commit", "-q", "-m", "w1 squashed"]);
        assert_eq!(landed(r, "w1", &wt).await, Some("squash"));
    }
    #[tokio::test] async fn an_unmerged_lane_is_worked_out_once_for_its_commits_and_settings() {
        let d = repo("once"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1"); let k = NotIn::default();
        let worked = |k: &NotIn| k.worked.swap(0, std::sync::atomic::Ordering::Relaxed);
        commit(&wt, "b", "b\n", "b"); commit(&wt, "c", "c\n", "c");
        sh(&d, &["update-ref", "refs/remotes/origin/main", "main"]);
        for _ in 0..10 { assert_eq!(lane(&k, r, "w1", &wt).await, Lane::Pending); }
        assert_eq!(worked(&k), 1, "ten minutes of a quiet lane, main and origin/main at one commit: worked out once");
        // each input that moves asks again
        commit(&wt, "e", "e\n", "e"); lane(&k, r, "w1", &wt).await; assert_eq!(worked(&k), 1, "a new tip");
        std::fs::write(d.join("g"), "g\n").unwrap(); sh(&d, &["add", "g"]); sh(&d, &["commit", "-q", "-m", "g"]);
        lane(&k, r, "w1", &wt).await; assert_eq!(worked(&k), 1, "main moved, origin/main did not");
        sh(&d, &["update-ref", "refs/remotes/origin/main", "main~1"]); lane(&k, r, "w1", &wt).await; assert_eq!(worked(&k), 0, "a main seen before");
        sh(&d, &["config", "diff.algorithm", "patience"]); lane(&k, r, "w1", &wt).await; assert_eq!(worked(&k), 2, "a setting, for both mains");
        // the squash lands: seen at once, though the lane was known as unmerged a moment ago
        sh(&d, &["merge", "-q", "--squash", "w1"]); sh(&d, &["commit", "-q", "-m", "w1 squashed"]);
        assert_eq!(lane(&k, r, "w1", &wt).await, Lane::Landed("squash"));
        // and "landed" is never kept: main goes back, and it is not landed
        sh(&d, &["reset", "-q", "--hard", "HEAD~1"]); assert_eq!(lane(&k, r, "w1", &wt).await, Lane::Pending);
        // what no key holds is asked again when the time is up
        worked(&k); let k = NotIn { keep: std::time::Duration::ZERO, ..k }; lane(&k, r, "w1", &wt).await; assert_eq!(worked(&k), 2);
    }
    #[tokio::test] async fn once_a_lane_has_landed_git_is_asked_about_every_lane() {
        let d = repo("all"); let r = d.to_str().unwrap(); let (w1, w2) = (mk(&d, "w1"), mk(&d, "w2")); commit(&w1, "b", "b\n", "b");
        let q = super::super::quiet::Quiet::at_once(); let k = NotIn::default(); let lanes = [("w1".to_string(), w1), ("w2".to_string(), w2.clone())];
        for _ in 0..3 { assert_eq!(states(&q, &k, r, &lanes).await, [Lane::Pending, Lane::Empty]); }
        let n0 = git::started(&w2).len(); states(&q, &k, r, &lanes).await; assert_eq!(git::started(&w2).len(), n0, "quiet");
        sh(&d, &["merge", "-q", "--ff-only", "w1"]);
        for i in 1..4 { assert_eq!(states(&q, &k, r, &lanes).await, [Lane::Landed("ancestor"), Lane::Empty]); assert!(git::started(&w2).len() >= n0 + 2 * i, "an empty lane goes with the landed one: git's own word each time"); }
    }
    #[tokio::test] async fn a_git_that_failed_is_asked_again() {
        let d = repo("fail"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1"); let k = NotIn::default();
        commit(&wt, "b", "b\n", "b");
        std::fs::create_dir_all(d.join(".git/refs/remotes/origin")).unwrap();
        std::fs::write(d.join(".git/refs/remotes/origin/main"), "1234567890123456789012345678901234567890\n").unwrap(); // a commit that is not there
        for _ in 0..2 { assert_eq!(lane(&k, r, "w1", &wt).await, Lane::Pending); }
        assert!(k.known.lock().unwrap().keys().all(|k| !k.2.starts_with("1234")), "nothing is kept about a commit git could not read");
    }
    #[tokio::test] async fn origin_main_counts_and_uncommitted_work_is_kept() {
        let d = repo("or"); let r = d.to_str().unwrap(); let wt = mk(&d, "w1");
        commit(&wt, "b", "b\n", "b");
        sh(&d, &["update-ref", "refs/remotes/origin/main", "w1"]); // main itself has not moved
        assert_eq!(landed(r, "w1", &wt).await, Some("ancestor"));
        std::fs::write(Path::new(&wt).join("wip"), "x").unwrap();
        assert!(!clean_up(r, "t1", "w1", &wt).await && Path::new(&wt).exists(), "uncommitted work stays");
    }
    fn fold(lines: &[&str]) -> Fold { let mut f = Fold::default(); f.threads.insert("t1".into(), Default::default()); for l in lines { f.apply(l); } f }
    fn set(k: &str, v: &str) -> String { json!({"$":"SettingSet","key":k,"value":v,"at":1}).to_string() }
    #[test] fn a_merged_thread_keeps_its_folder_while_it_still_lives_there() {
        let turn = |s: &str| json!({"$":"TurnChanged","thread":"t1","state":s,"at":1}).to_string();
        assert!(!in_use(&fold(&[&turn("completed")]), "t1"), "done with it: the folder may go");
        assert!(in_use(&fold(&[&turn("running")]), "t1"));
        assert!(in_use(&fold(&[&turn("interrupted")]), "t1"), "the restart cut it: it goes on here (the Bub storage thread's folder went this way)");
        assert!(in_use(&fold(&[&json!({"$":"ThreadMerged","id":"t1","url":"","at":5}).to_string(), &turn("interrupted")]), "t1"), "a merge settles the thread; the cut turn still goes on here");
        assert!(in_use(&fold(&[&turn("completed"), &set("carry.wait.t1", "1")]), "t1"), "waiting its turn to carry on");
        assert!(in_use(&fold(&[&turn("completed"), &set("watch.t1", "w1\trunning\tsleep 9")]), "t1"), "monitoring: its turn is over, its work is not");
        assert!(in_use(&fold(&[&turn("completed"), &set("bg.t1", "b1\trunning\tmake")]), "t1"));
        assert!(!in_use(&fold(&[&turn("completed"), &set("watch.t1", &format!("w1\t{}done\tsleep 9", crate::agents::bg::ENDED))]), "t1"), "that work ended");
        let ask = json!({"$":"AskOpened","id":"a1","thread":"t1","kind":"approval","tool":"Bash"}).to_string();
        assert!(in_use(&fold(&[&turn("completed"), &ask]), "t1"), "an open ask comes back to this folder");
        assert!(!in_use(&fold(&[]), "nobody"));
    }
    #[test] fn a_process_in_the_folder_counts() {
        let d = std::env::current_dir().unwrap();
        // Linux reads /proc; elsewhere there is no way to ask and the log's word stands (false)
        assert_eq!(process_in(d.to_str().unwrap()), cfg!(target_os = "linux"), "this test runs here");
        assert!(!process_in("/no/such/folder"));
    }
}
