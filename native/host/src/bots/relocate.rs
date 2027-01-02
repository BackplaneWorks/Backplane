//! Where a bot lives: `~/.backplane/bots/<bot>` (its working folder, tasks and runs), and the one-time move of what older builds kept
//! elsewhere (`<hub home>/bots/<bot>`, or a folder a WorktreeSet once named, like a lane checkout) with the agent's own per-folder
//! session history and memory (`<home>/providers/accounts-v1/*/*/projects/<folder with / and . as ->`), which is keyed by the working
//! folder and would be orphaned by a plain switch.
//!
//! The move is: back up, copy, verify, then mark. Nothing is deleted or overwritten; the old folders stay as they were. A bot whose marker exists is skipped.
use std::path::{Path, PathBuf};

/// The file in a bot's folder that says it was moved.
pub const MARKER: &str = ".moved.json";

/// The bots' folder. `BACKPLANE_BOTS_DIR` wins; a copy of a real log (BACKPLANE_COPY=1) and a home under the temp dir (tests) keep
/// `<home>/bots`, so only a real hub writes `~/.backplane`.
pub fn root(home: &Path) -> PathBuf {
    if let Ok(d) = std::env::var("BACKPLANE_BOTS_DIR") { if !d.is_empty() { return PathBuf::from(d) } }
    let own = home.join("bots");
    if crate::copy::on() || crate::plat::dirs::in_temp(home) { return own }
    match std::env::var_os("HOME") { Some(h) if !h.is_empty() => Path::new(&h).join(".backplane").join("bots"), _ => own }
}

/// The agent CLI's name for a working folder's history: every character outside [A-Za-z0-9] becomes '-'.
pub fn munge(p: &str) -> String { p.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect() }

/// What a file is called in its new folder until it is whole: a start that was cut in a copy leaves this, never a short file under the real name.
const PART: &str = ".move.bp-tmp-0-0";
fn there(p: &Path) -> bool { std::fs::symlink_metadata(p).is_ok() }
/// A branch or tag of a repository that `d`'s own has in `packed-refs`, written since the move: the old folder's loose file is from before it, and git reads
/// that one first, so the branch would go back. (The same `packed-refs` in both came with the move, and there the loose file is the newer one.)
fn packed_since(s: &Path, d: &Path) -> bool {
    let Some(git) = d.ancestors().find(|a| a.file_name().is_some_and(|n| n == ".git")) else { return false }; let Ok(rel) = d.strip_prefix(git) else { return false };
    let Some(was) = s.ancestors().nth(rel.components().count()) else { return false }; if !rel.starts_with("refs") { return false }
    let Ok(now) = std::fs::read(git.join("packed-refs")) else { return false }; if std::fs::read(was.join("packed-refs")).is_ok_and(|w| w == now) { return false }
    let name = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
    String::from_utf8_lossy(&now).lines().any(|l| l.split_once(' ').is_some_and(|(_, n)| n == name))
}
/// Copies what `dst` does not have of `src` into it (files and folders; symlinks are skipped). What is there stays as it is, whatever it holds: a bot that
/// lost its marker has worked on in `dst`, and the old folder has only what it was before the move.
fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<usize> {
    let mut n = 0; std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?; let ty = e.file_type()?; let (s, d) = (e.path(), dst.join(e.file_name()));
        if ty.is_symlink() { continue }
        if ty.is_dir() { if d.is_dir() || !there(&d) { n += copy_tree(&s, &d)?; } continue }
        if there(&d) || packed_since(&s, &d) { continue }
        let part = dst.join(PART); if there(&part) { std::fs::remove_file(&part)?; }
        let len = std::fs::copy(&s, &part)?;
        if std::fs::metadata(&part)?.len() != len { return Err(std::io::Error::other(format!("{} was not copied whole", s.display()))) }
        crate::plat::fs::rename(&part, &d)?; n += 1;
    }
    Ok(n)
}
/// `dst` has something by the name of every file of `src` (`copy_tree` gives a file its name once it is whole).
fn verify_tree(src: &Path, dst: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(src) else { return false };
    for e in rd.flatten() {
        let Ok(ty) = e.file_type() else { return false }; let d = dst.join(e.file_name());
        if ty.is_symlink() { continue }
        if !there(&d) && !packed_since(&e.path(), &d) || ty.is_dir() && d.is_dir() && !verify_tree(&e.path(), &d) { return false }
    }
    true
}

/// The agent history folders (`projects` of each account profile) under the hub home.
fn project_dirs(home: &Path) -> Vec<PathBuf> {
    let mut v = vec![]; let base = home.join("providers").join("accounts-v1");
    for a in std::fs::read_dir(&base).into_iter().flatten().flatten() { for b in std::fs::read_dir(a.path()).into_iter().flatten().flatten() { let p = b.path().join("projects"); if p.is_dir() { v.push(p) } } }
    v
}

/// Moves one bot. `old_cwd` is where its thread worked until now ("" if unknown). Returns a line for the log.
pub fn move_bot(home: &Path, root: &Path, bot: &str, old_cwd: &str, stamp: u64) -> String {
    let dest = root.join(bot); let marker = dest.join(MARKER);
    if marker.exists() { return format!("bots: {bot} already at {}", dest.display()) }
    let old_home = home.join("bots").join(bot);
    let mut from: Vec<PathBuf> = vec![]; // folders whose files come over
    if old_home != dest && old_home.is_dir() { from.push(old_home.clone()) }
    let mut cwds: Vec<String> = vec![]; // folders whose session history comes over
    for c in [old_cwd.to_string(), old_home.to_string_lossy().into_owned()] { if !c.is_empty() && Path::new(&c) != dest && !cwds.contains(&c) { cwds.push(c) } }
    let dest_key = munge(&dest.to_string_lossy());
    let hist: Vec<(PathBuf, PathBuf)> = project_dirs(home).into_iter().flat_map(|p| cwds.iter().map(|c| (p.join(munge(c)), p.join(&dest_key))).collect::<Vec<_>>()).filter(|(s, _)| s.is_dir()).collect();
    let backup = root.parent().unwrap_or(root).join("backups").join(format!("bots-move-{stamp}")).join(bot);
    let mut copied = 0usize;
    let all_there = || from.iter().all(|f| verify_tree(f, &dest)) && hist.iter().all(|(s, d)| verify_tree(s, d));
    let step = (|| -> std::io::Result<bool> {
        // (nothing to bring over: no backup either, or a bot whose marker cannot be written would get one at every start)
        if !all_there() {
            for (i, f) in from.iter().enumerate() { copy_tree(f, &backup.join(format!("folder{i}")))?; }
            for (i, (s, _)) in hist.iter().enumerate() { copy_tree(s, &backup.join(format!("history{i}")))?; }
        }
        std::fs::create_dir_all(&dest)?;
        for f in &from { copied += copy_tree(f, &dest)?; }
        for (s, d) in &hist { copied += copy_tree(s, d)?; }
        Ok(all_there())
    })();
    match step {
        Ok(true) => {
            let m = serde_json::json!({"bot":bot,"from":from.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),"oldCwd":old_cwd,"history":hist.iter().map(|(s, _)| s.to_string_lossy()).collect::<Vec<_>>(),"files":copied,"backup":backup.to_string_lossy(),"at":stamp});
            if let Err(e) = std::fs::write(&marker, m.to_string()) { return format!("bots: {bot}: every file is at {}, but {} could not be written: {e}", dest.display(), marker.display()) }
            format!("bots: {bot} moved to {} ({copied} files; backup {})", dest.display(), backup.display())
        }
        Ok(false) => format!("bots: {bot}: copy did not verify; left unmarked, old folders untouched (backup {})", backup.display()),
        Err(e) => format!("bots: {bot}: move failed ({e}); left unmarked, old folders untouched"),
    }
}

/// The start-up move for every bot: `bots` is (bot id, the folder its thread last worked in). A no-op when the root is `<home>/bots`
/// itself, or on a copy of a real log.
pub fn run(home: &Path, bots: &[(String, String)]) -> Vec<String> {
    let r = root(home);
    if crate::copy::on() || r == home.join("bots") { return vec![] }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let _ = std::fs::create_dir_all(&r);
    bots.iter().filter(|(b, _)| super::rpc::safe_id(b)).map(|(b, c)| move_bot(home, &r, b, c, stamp)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn w(p: &Path, s: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, s).unwrap() }

    #[test] fn a_bot_moves_with_its_history_a_backup_is_kept_and_a_second_run_does_nothing() {
        let t = crate::plat::tmp::dir("relocate");
        let home = t.join("hub"); let root = t.join("dot/bots"); let lane = t.join("lanes/bub");
        w(&home.join("bots/b1/tasks/a.json"), "{}"); w(&lane.join("note.txt"), "x");
        let pj = home.join("providers/accounts-v1/acc/prof/projects");
        w(&pj.join(munge(&lane.to_string_lossy())).join("s1.jsonl"), "history"); w(&pj.join(munge(&home.join("bots/b1").to_string_lossy())).join("memory/m.md"), "mem");
        let a = move_bot(&home, &root, "b1", &lane.to_string_lossy(), 7); assert!(a.contains("moved"), "{a}");
        assert_eq!(std::fs::read_to_string(root.join("b1/tasks/a.json")).unwrap(), "{}");
        let key = pj.join(munge(&root.join("b1").to_string_lossy()));
        assert_eq!(std::fs::read_to_string(key.join("s1.jsonl")).unwrap(), "history"); assert_eq!(std::fs::read_to_string(key.join("memory/m.md")).unwrap(), "mem");
        assert!(t.join("dot/backups/bots-move-7/b1").is_dir() && home.join("bots/b1/tasks/a.json").exists() && lane.join("note.txt").exists(), "old data and backup stay");
        assert!(move_bot(&home, &root, "b1", &lane.to_string_lossy(), 8).contains("already"));
        assert!(!t.join("dot/backups/bots-move-8").exists());
    }

    /// The marker is an ordinary file of the bot's folder, and it has been lost (a Discard in the bot's chat): the start after that moves again.
    #[test] fn a_bot_that_lost_its_marker_keeps_every_file_it_has_and_gets_only_what_it_lacks() {
        let t = crate::plat::tmp::dir("relocate-again"); let (home, root) = (t.join("hub"), t.join("dot/bots")); let (old, new) = (home.join("bots/b1"), root.join("b1"));
        let pj = home.join("providers/accounts-v1/acc/prof/projects"); let (was, is) = (pj.join(munge(&old.to_string_lossy())), pj.join(munge(&new.to_string_lossy())));
        w(&old.join("notes.md"), "old"); w(&old.join("tasks/a.json"), "{}"); w(&old.join("plan"), "a file then"); w(&old.join("log/1"), "a folder then"); w(&was.join("s1.jsonl"), "old session"); w(&was.join("memory/m.md"), "old");
        assert!(move_bot(&home, &root, "b1", "", 1).contains(" moved to "));
        w(&new.join("notes.md"), "newer and longer"); w(&is.join("s1.jsonl"), "old session, and what was said since"); w(&is.join("memory/m.md"), "");
        std::fs::remove_file(new.join("plan")).unwrap(); w(&new.join("plan/b"), "a folder now"); std::fs::remove_dir_all(new.join("log")).unwrap(); w(&new.join("log"), "a file now");
        std::fs::remove_file(new.join("tasks/a.json")).unwrap(); std::fs::remove_file(new.join(MARKER)).unwrap();
        let a = move_bot(&home, &root, "b1", "", 2); assert!(a.contains(" moved to ") && a.contains("(1 files"), "marked again, or every start does this: {a}");
        let read = |p: &Path| std::fs::read_to_string(p).unwrap();
        assert_eq!((read(&new.join("notes.md")), read(&is.join("s1.jsonl")), read(&is.join("memory/m.md"))), ("newer and longer".into(), "old session, and what was said since".into(), String::new()));
        assert_eq!((read(&new.join("plan/b")), read(&new.join("log")), read(&new.join("tasks/a.json"))), ("a folder now".into(), "a file now".into(), "{}".into()), "only what it lacks comes over");
        assert!(move_bot(&home, &root, "b1", "", 3).contains("already"));
        // unmarked once more with nothing missing, start after start: nothing changes, and no backup is made
        for n in [4, 5] {
            std::fs::remove_file(new.join(MARKER)).unwrap(); assert!(move_bot(&home, &root, "b1", "", n).contains("(0 files"));
            assert_eq!((read(&new.join("notes.md")), read(&is.join("s1.jsonl"))), ("newer and longer".into(), "old session, and what was said since".into())); assert!(!t.join(format!("dot/backups/bots-move-{n}")).exists());
        }
    }

    /// Git packed the branches after the move, so the old folder's loose file is "missing": it stays away, or the branch goes back to the commit of then.
    #[test] fn a_branch_that_was_packed_since_the_move_does_not_go_back() {
        let t = crate::plat::tmp::dir("relocate-packed"); let (home, root) = (t.join("hub"), t.join("dot/bots")); let (old, new) = (home.join("bots/b1"), root.join("b1"));
        let git = |d: &Path, a: &[&str]| { let o = crate::proc::std_cmd(crate::proc::Kind::Local, "git").args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(a).current_dir(d).output().unwrap(); assert!(o.status.success(), "{a:?}: {}", String::from_utf8_lossy(&o.stderr)); String::from_utf8_lossy(&o.stdout).trim().to_string() };
        w(&old.join("a"), "1"); git(&old, &["init", "-q", "-b", "main"]); git(&old, &["add", "a"]); git(&old, &["commit", "-qm", "1"]); git(&old, &["pack-refs", "--all"]);
        w(&old.join("a"), "2"); git(&old, &["commit", "-qam", "2"]); git(&old, &["tag", "then"]); let then = git(&old, &["rev-parse", "main"]); // (a packed branch, and its newer loose file)
        // cut after `packed-refs` and before the branch: the loose file still has to come
        w(&new.join(".git/packed-refs"), &std::fs::read_to_string(old.join(".git/packed-refs")).unwrap());
        assert!(move_bot(&home, &root, "b1", "", 1).contains(" moved to ")); assert_eq!(git(&new, &["rev-parse", "main"]), then);
        w(&new.join("a"), "3"); git(&new, &["commit", "-qam", "3"]); let now = git(&new, &["rev-parse", "main"]); git(&new, &["pack-refs", "--all"]); assert!(!new.join(".git/refs/heads/main").exists() && now != then);
        for n in [2, 3] {
            std::fs::remove_file(new.join(MARKER)).unwrap(); let a = move_bot(&home, &root, "b1", "", n); assert!(a.contains("(0 files") && !t.join(format!("dot/backups/bots-move-{n}")).exists(), "{a}");
            assert_eq!((git(&new, &["rev-parse", "main"]), git(&new, &["rev-parse", "then"])), (now.clone(), then.clone())); assert_eq!(git(&new, &["status", "--porcelain", "--", "a"]), "");
        }
    }

    #[test] fn a_move_that_was_cut_in_a_file_is_finished_at_the_next_start() {
        let t = crate::plat::tmp::dir("relocate-cut"); let (home, root) = (t.join("hub"), t.join("dot/bots")); let (old, new) = (home.join("bots/b1"), root.join("b1"));
        for n in ["a.md", "b.md", "deep/c.md"] { w(&old.join(n), &format!("all of {n}")) }
        // as the cut left it: one file over, the next one begun, the rest not
        w(&new.join("a.md"), "all of a.md"); w(&new.join(PART), "all o"); w(&new.join("deep").join(PART), "");
        assert!(move_bot(&home, &root, "b1", "", 1).contains(" moved to "));
        for n in ["a.md", "b.md", "deep/c.md"] { assert_eq!(std::fs::read_to_string(new.join(n)).unwrap(), format!("all of {n}")) }
        assert!(!new.join(PART).exists() && !new.join("deep").join(PART).exists() && new.join(MARKER).exists());
    }
}
