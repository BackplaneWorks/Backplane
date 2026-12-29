//! The scripts around the guard keep to what keeps the person's hub up (docs/HUB-RESILIENCE.md). Each rule here came from a stop of the live hub:
//! - a test's cleanup ends what it started through its own process group or a pidfile, never a name or a pattern (`pkill -f -- "$T/"` with an empty `$T`
//!   matches every process of the user, the live hub included; test/e2e/lib/own-group.sh);
//! - dev-cut.sh publishes no build without the guard (2026-11-09 10:54: a stale builder copy published hub-and-window builds, and the hub ran unguarded).
use std::{fs, path::{Path, PathBuf}, process::Command};

fn root() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap() }
fn tmp(n: &str) -> crate::tmp::TempDir { crate::tmp::dir(&format!("guard-scripts-{n}")) }

fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path(); let n = e.file_name().to_string_lossy().to_string();
        if matches!(n.as_str(), "node_modules" | "target" | "build" | ".git") { continue }
        if p.is_dir() { walk(&p, out) } else if matches!(p.extension().and_then(|x| x.to_str()), Some("sh" | "bash" | "py" | "mjs" | "js" | "ts")) { out.push(p) }
    }
}

/// What a line does, without its comment: a whole-line `#` or `//` comment is nothing.
fn code(line: &str) -> &str { let t = line.trim_start(); if t.starts_with('#') || t.starts_with("//") { "" } else { line } }

fn kills_by_name(line: &str) -> bool {
    let l = code(line);
    let word = |w: &str| l.match_indices(w).any(|(i, _)| {
        let b = l[..i].chars().last().map_or(true, |c| !(c.is_alphanumeric() || c == '_' || c == '-'));
        let a = l[i + w.len()..].chars().next().map_or(true, |c| !(c.is_alphanumeric() || c == '_' || c == '-'));
        b && a });
    word("pkill") || word("killall") || (l.contains("kill") && l.contains("$(pgrep -f"))
}

#[test] fn no_script_or_test_kills_by_name() {
    let r = root(); let mut files = vec![];
    for d in ["scripts", "test", "deploy", "tools"] { walk(&r.join(d), &mut files) }
    assert!(files.len() > 50, "the walk found {} files under {}", files.len(), r.display());
    let mut bad = vec![];
    for f in files { let Ok(t) = fs::read_to_string(&f) else { continue }; for (i, l) in t.lines().enumerate() { if kills_by_name(l) { bad.push(format!("{}:{}: {}", f.strip_prefix(&r).unwrap().display(), i + 1, l.trim())) } } }
    assert!(bad.is_empty(), "these end processes by name or pattern; end your own process group or pidfile instead (test/e2e/lib/own-group.sh):\n{}", bad.join("\n"));
}

#[test] fn dev_cut_publishes_no_build_without_the_guard() {
    let d = tmp("cut"); let (src, dev) = (d.join("src"), d.join("dev")); fs::create_dir_all(&src).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let prog = |n: &str| { let p = src.join(n); fs::write(&p, b"\x7fELF fake").unwrap(); fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap(); };
    prog("backplane-hub"); prog("backplane-gpui"); fs::write(src.join("COMMIT"), "abc123\n").unwrap();
    let cut = || Command::new(root().join("scripts/dev-cut.sh")).arg(&src).env("GPUI_DEV_DIR", &dev).env_remove("DEV_CUT_NO_GUARD").output().unwrap();
    let o = cut();
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("no guard"), "a build without the guard was published: {o:?}");
    assert!(!dev.join("CURRENT").exists(), "CURRENT was written for a build without the guard");
    prog("backplane");
    let o = cut();
    assert!(o.status.success(), "a whole build was refused: {o:?}");
    let cur = fs::read_to_string(dev.join("CURRENT")).unwrap();
    assert!(dev.join("builds").join(cur.trim()).join("backplane").is_file(), "the guard is not in the published build");
}

/// The hub meshes a STEP with `backplane-step2glb` beside itself, and without it every new STEP waits seconds for FreeCAD. dev-build.sh staged it
/// and dev-cut.sh left it out of every published build, silently (found 2026-12-24).
#[test] fn dev_cut_ships_the_step_mesher_and_says_when_there_is_none() {
    let d = tmp("cut-step"); let (src, dev) = (d.join("src"), d.join("dev")); fs::create_dir_all(&src).unwrap();
    use std::os::unix::fs::PermissionsExt;
    let prog = |n: &str| { let p = src.join(n); fs::write(&p, format!("\x7fELF fake {n}")).unwrap(); fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap(); };
    prog("backplane-hub"); prog("backplane-gpui"); prog("backplane");
    // each cut under a name of its own: two in one second must not be one build
    let cut = |name: &str| {
        fs::write(src.join("COMMIT"), format!("{name}\n")).unwrap();
        let o = Command::new(root().join("scripts/dev-cut.sh")).arg(&src).env("GPUI_DEV_DIR", &dev).env_remove("DEV_CUT_NO_GUARD").env_remove("SEXCRANDR_BUNDLE").output().unwrap();
        assert!(o.status.success(), "the cut {name} failed: {o:?}");
        let cur = fs::read_to_string(dev.join("CURRENT")).unwrap(); assert!(cur.trim().ends_with(name), "CURRENT is {cur}");
        (dev.join("builds").join(cur.trim()).join("backplane-step2glb"), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    let (mesher, err) = cut("without");
    assert!(!mesher.exists());
    assert!(err.contains("warning: no STEP mesher"), "a cut without the mesher did not say so: {err:?}");
    prog("backplane-step2glb");
    let (mesher, err) = cut("with");
    assert_eq!(fs::read(&mesher).ok(), fs::read(src.join("backplane-step2glb")).ok(), "the staged mesher is not in the published build");
    assert!(fs::metadata(&mesher).unwrap().permissions().mode() & 0o111 != 0, "the published mesher cannot be run");
    assert!(!err.contains("STEP mesher"), "{err:?}");
    let _ = fs::remove_dir_all(&d);
}

/// The build slots (scripts/lib-buildslot.sh): who goes next, and that two compiles that do not fit in memory together do not run at once
/// (scripts/lib-buildmem.sh). Stand-in jobs that only sleep, each script in a lock folder of its own; both at the same time, about 15 s.
#[cfg(target_os = "linux")]
#[test] fn build_slots_keep_their_order_and_their_memory() {
    let run = ["build_queue_test.sh", "build_memory_test.sh"].map(|t| std::thread::spawn(move || (t, Command::new("bash").arg(root().join("test/land").join(t)).output().unwrap())));
    for r in run {
        let (t, o) = r.join().unwrap();
        assert!(o.status.success(), "{t}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
}

/// Links to build folders on the data drive: one whose folder was removed gets it again, and the janitor spares a worktree whose only link is target-wincheck.
#[cfg(target_os = "linux")]
#[test] fn a_target_link_leads_somewhere() {
    let o = Command::new("bash").arg(root().join("test/target-link.sh")).output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

#[cfg(target_os = "linux")]
#[test] fn main_builder_trims_only_idle_caches_and_waits_for_cleanup() {
    let o = Command::new("bash").arg(root().join("test/main-builder-trim.sh")).output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

/// The disk janitor (scripts/worktree-gc.sh; Nov 11: 157 GB of ~/.cache/bp-tmp and 137 GB of finished lanes' target/ dirs filled the disk): landed worktrees go, idle
/// build dirs and temp entries go, sccache is trimmed to its cap, and nothing a process holds, nothing unlanded and nothing fresh is touched.
/// Linux-only: scripts/worktree-gc.sh relies on /proc, flock, ionice, and GNU find/du/rm/touch.
#[cfg(target_os = "linux")]
#[test] fn the_janitor_frees_what_is_done_and_keeps_what_is_used() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmp("jan"); let repo = d.join("repo"); let bt = d.join("bptmp"); let scc = d.join("scc");
    let git = |dir: &Path, a: &[&str]| { let o = Command::new("git").arg("-C").arg(dir).args(a).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap(); assert!(o.status.success(), "git {a:?}: {o:?}"); String::from_utf8_lossy(&o.stdout).trim().to_string() };
    fs::create_dir_all(&repo).unwrap(); git(&repo, &["init", "-q", "-b", "main"]); git(&repo, &["config", "core.hooksPath", "/dev/null"]);
    // a .bp-keep git tracks (the repo carried one at its root from Oct 21 to Nov 16) is in every checkout: it keeps nothing
    fs::write(repo.join("a"), "a").unwrap(); fs::write(repo.join(".gitignore"), "target/\n").unwrap(); fs::write(repo.join(".bp-keep"), "").unwrap(); git(&repo, &["add", "a", ".gitignore", ".bp-keep"]); git(&repo, &["commit", "-qm", "a"]);
    let wt = |n: &str| repo.join(".backplane/worktrees").join(n);
    let add = |n: &str| { git(&repo, &["worktree", "add", "-q", "-b", n, wt(n).to_str().unwrap()]); };
    let commit = |n: &str| { fs::write(wt(n).join(n), n).unwrap(); git(&wt(n), &["add", n]); git(&wt(n), &["commit", "-qm", n]); };
    let target = |n: &str| { let t = wt(n).join("native/host/target/fast/deps"); fs::create_dir_all(&t).unwrap(); fs::write(t.join("lib.rlib"), vec![0u8; 1 << 20]).unwrap(); };
    // landed: a commit of its own that origin/main now has; fresh: made from main, nothing done yet; mine: unlanded work; dirty: landed but with an edit; busy: landed, a shell in it
    for n in ["landed", "fresh", "mine", "dirty", "busy", "recent", "kept"] { add(n) }
    for n in ["landed", "dirty", "busy", "kept"] { commit(n) }
    git(&repo, &["checkout", "-q", "--detach"]);
    for n in ["landed", "dirty", "busy", "kept"] { git(&repo, &["merge", "-q", "--no-edit", "--no-ff", n]); }
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    commit("mine"); fs::write(wt("dirty").join("edit"), "x").unwrap();
    for n in ["landed", "fresh", "mine", "dirty", "busy", "recent", "kept"] { target(n) }
    git(&wt("kept"), &["rm", "-q", "--cached", ".bp-keep"]); git(&wt("kept"), &["commit", "-qm", "untrack"]);   // its marker is one put there, not git's   // (untracked, so "kept" is not clean either: its target staying is what the marker does)
    // bp-tmp: an old scratch target, an old one a process has open, a fresh one, the sccache server's dir, an old file
    for (n, f) in [("aot-build", "big"), ("held", "log"), ("new", "x"), ("sccache", "s"), ("claude", "c"), ("forkgate", "venv")] { fs::create_dir_all(bt.join(n)).unwrap(); fs::write(bt.join(n).join(f), vec![0u8; 1 << 20]).unwrap(); }
    fs::write(bt.join("old.log"), "x").unwrap(); fs::write(bt.join("forkgate/.bp-keep"), "").unwrap();
    fs::create_dir_all(&scc).unwrap(); for i in 0..6 { fs::write(scc.join(format!("o{i}")), vec![1u8; 1 << 20]).unwrap(); }
    // age everything but what must look fresh (mtimes only: GC_CTIME=0, a test cannot age a ctime)
    let age = |p: &Path, when: &str| { let o = Command::new("find").arg(p).args(["-depth", "-exec", "touch", "-h", "-d", when, "{}", "+"]).output().unwrap(); assert!(o.status.success()); };
    age(&repo, "3 days ago"); age(&bt, "3 days ago"); for i in 0..6 { age(&scc.join(format!("o{i}")), &format!("{} days ago", 10 - i)); }
    age(&wt("recent").join("native/host/target"), "2 hours ago"); age(&bt.join("new"), "1 hour ago");
    // The holders block on pipes kept open by the test, with no elapsed-time limit.
    // sleep 120 expired in loaded runs (190–580 s), making "busy" and "held" look idle.
    struct Holder(std::process::Child);
    impl Drop for Holder { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
    let holder = || { let mut c = Command::new("sh"); c.args(["-c", "read -r line"]).stdin(std::process::Stdio::piped()); c };
    let shell = Holder(holder().current_dir(wt("busy")).spawn().unwrap());
    let open = Holder(holder().stdout(fs::File::open(bt.join("held/log")).unwrap()).spawn().unwrap());
    let script = root().join("scripts/worktree-gc.sh"); fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).ok();
    let run_with = |apply: bool, extra: &[(&str, String)]| { let mut c = Command::new(&script); if apply { c.arg("--apply"); }
        // never the machine's own: its data drive, shared targets, home bp-tmp, or its free space deciding what goes (Nov 17: under 150 GB free the pressure rule fired here)
        c.env("BP_DATA", d.join("data")).env("BP_TARGET", d.join("bptarget")).env("GC_LEGACY_TMP", "").env("GC_LOW_GB", "0").env("GC_WORK_NOTES", d.join("work"));
        let o = c.args(["--sccache-size", "3M"]).current_dir(&d).env("GC_REPO", &repo).env("GC_UPSTREAM", "origin/main").env("BP_TMP", &bt).env("GC_TMP_BASES", &bt)
            .env("GC_LOCK", d.join("lock")).env("SCCACHE_DIR", &scc).env("GC_CTIME", "0").env_remove("TMPDIR").env_remove("CLAUDE_CODE_TMPDIR").envs(extra.iter().map(|(k, v)| (*k, v.as_str()))).output().unwrap();
        assert!(o.status.success(), "{o:?}"); String::from_utf8_lossy(&o.stdout).to_string() };
    let run = |apply: bool| run_with(apply, &[("GC_PAUSE", d.join("no-pause").to_string_lossy().to_string())]);
    let dry = run(false); let dry2 = run(false);
    // the guard runs it through a link ($DEV/janitor -> scripts/worktree-gc.sh): Nov 16 that failed ("lib-bptmp.sh: No such file", "not a git repository") when the disk was nearly full.
    // The link names the script inside the test's own clone (the same file, beside its lib-bptmp.sh), so the clone it must find beside the resolved script is one this test
    // made: a checkout of the tree that git cannot read (the land gate's copy on a Boat box has no .git) or one whose repository came and went mid-test (a probe of the tree
    // after the run said "a repository" while the run had found none) decides nothing here.
    let here = repo.join("scripts"); fs::create_dir_all(&here).unwrap();
    for f in ["worktree-gc.sh", "lib-bptmp.sh"] { fs::copy(root().join("scripts").join(f), here.join(f)).unwrap(); fs::set_permissions(here.join(f), fs::Permissions::from_mode(0o755)).unwrap(); }
    let link = d.join("janitor"); std::os::unix::fs::symlink(here.join("worktree-gc.sh"), &link).unwrap();
    let o = Command::new(&link).current_dir(&d).env_remove("GC_REPO").env("BP_DATA", d.join("data")).env("BP_TARGET", d.join("bptarget")).env("GC_LEGACY_TMP", "").env("GC_LOW_GB", "0").env("GC_WORK_NOTES", d.join("work")).env("BP_TMP", &bt).env("GC_TMP_BASES", &bt).env("GC_LOCK", d.join("lock")).env("SCCACHE_DIR", &scc).env("GC_PAUSE", d.join("no-pause")).env("GC_CTIME", "0").output().unwrap();
    let (lo, le) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success() && lo.contains("would have freed") && !le.contains("No such file") && !le.contains("not a git repository"), "it runs through the guard's link:\n{lo}\n{le}");
    assert!(lo.contains("worktree") && lo.contains("/landed"), "through the link it finds the clone beside the script it resolves:\n{lo}");
    assert!(dry2.contains("worktree") && dry2.contains("/landed"), "a run does not make a worktree look used (git status writes no index):\n{dry2}");
    assert!(dry.contains("would have freed") && wt("landed").exists() && bt.join("aot-build").exists(), "a dry run changes nothing:\n{dry}");
    // paused (a release night): the /tmp and bp-tmp sweeps stop, and say why
    fs::write(d.join("pause"), "bp.13 and 0.16.0 release").unwrap();
    let paused = run_with(true, &[("GC_PAUSE", d.join("pause").to_string_lossy().to_string())]);
    assert!(paused.contains("sweeps paused") && paused.contains("0.16.0") && bt.join("aot-build").exists() && bt.join("old.log").exists(), "a pause file stops the tmp sweeps:\n{paused}");
    // Nov 16: a run folder made while the janitor walked (after its held and fresh lists were read) was taken as "idle 24 h" mid-run; every removal is checked again on the spot
    let late = bt.join("bp-kembed.late"); let late_s = late.to_string_lossy().to_string();
    let out = run_with(true, &[("GC_PAUSE", d.join("no-pause").to_string_lossy().to_string()), ("GC_TEST_AFTER_SCAN", format!("mkdir -p '{late_s}' && echo log > '{late_s}/hub.log'"))]);
    assert!(late.join("hub.log").exists(), "a folder made after the scans is not taken as idle:\n{out}");
    drop(shell); drop(open);
    let tg = |n: &str| wt(n).join("native/host/target").exists();
    assert!(!wt("landed").exists(), "a landed, clean, idle worktree is removed:\n{out}");
    assert!(!git(&repo, &["branch", "--list", "landed"]).contains("landed"), "with its branch");
    assert!(wt("fresh").exists() && !tg("fresh"), "a fresh branch is no landing: the worktree stays, its idle target goes:\n{out}");
    assert!(wt("mine").exists() && !tg("mine"), "unlanded work stays; its target, idle a day, goes");
    assert!(wt("dirty").join("edit").exists() && !tg("dirty"), "a landed branch with an edit keeps the edit and loses its target");
    assert!(wt("busy").exists() && tg("busy"), "a worktree a process works in is left whole:\n{out}");
    assert!(tg("recent"), "a target built two hours ago stays");
    assert!(wt("kept").exists() && tg("kept"), "a worktree with .bp-keep stays whole, landed and idle or not:\n{out}");
    assert!(bt.join("forkgate/venv").exists(), "a bp-tmp entry with .bp-keep stays, idle or not:\n{out}");
    assert!(!bt.join("aot-build").exists() && !bt.join("old.log").exists(), "idle bp-tmp entries go:\n{out}");
    assert!(bt.join("held/log").exists() && bt.join("new").exists() && bt.join("sccache").exists() && bt.join("claude").exists(), "held, fresh, sccache's and claude's stay:\n{out}");
    // Nov 17 (bp-tmp at 160 GB, the disk at 98%): over its cap, the oldest unused entries go until it is under; under the free-space floor, every unused one may go, never a fresh one
    let bt2 = d.join("bptmp2"); for (n, mb, when) in [("old1", 2usize, "5 days ago"), ("old2", 2, "3 days ago"), ("fresh", 1, ""), ("noted", 0, "6 days ago")] { fs::create_dir_all(bt2.join(n)).unwrap(); fs::write(bt2.join(n).join("f"), vec![0u8; mb << 20]).unwrap(); if !when.is_empty() { age(&bt2.join(n), when) } }
    let p2 = |extra: &[(&str, &str)]| { let mut v: Vec<(&str, String)> = vec![("BP_TMP", bt2.to_string_lossy().to_string()), ("GC_TMP_BASES", bt2.to_string_lossy().to_string()), ("GC_PAUSE", d.join("pause").to_string_lossy().to_string()), ("GC_TMP_CAP", "4M".into())]; for (k, x) in extra { v.push((*k, x.to_string())) } run_with(true, &v) };
    // a work_run of the last day names it (KiCad lead, Nov 17: a GUI test waiting on a window writes nothing for many minutes and may hold nothing open there)
    let note = d.join("work/w-t1-1-1"); fs::create_dir_all(&note).unwrap(); fs::write(note.join("cmd"), format!("cd {} && ./gui-test.sh\n", bt2.join("noted").display())).unwrap();
    let capped = p2(&[]);
    assert!(!bt2.join("old1").exists() && bt2.join("old2").exists() && bt2.join("fresh").exists() && capped.contains("over its cap"), "over the cap the oldest unused goes, and only until it is under (even paused):\n{capped}");
    let low = p2(&[("GC_TMP_CAP", "1T"), ("GC_LOW_GB", "999999")]);
    assert!(!bt2.join("old2").exists() && bt2.join("fresh").exists() && bt2.join("noted").exists() && low.contains("nothing more it may remove"), "under the free-space floor the unused go, a fresh one and one a work note names stay, and it says so:\n{low}");
    let left: Vec<String> = fs::read_dir(&scc).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    assert!(left.len() <= 3 && left.iter().any(|n| n == "o5") && !left.iter().any(|n| n == "o0"), "sccache trimmed to its cap, oldest first: {left:?}\n{out}");
    assert!(out.contains("janitor: freed") && out.contains("aot-build") && paused.contains("landed"), "it says what it freed (the landed worktree went in the paused run: a pause stops only the tmp sweeps):\n{paused}\n{out}");
}

fn walk_rs(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path(); let n = e.file_name().to_string_lossy().to_string();
        if matches!(n.as_str(), "vendor" | "target" | "build" | ".git") { continue }
        if p.is_dir() { walk_rs(&p, out) } else if p.extension().and_then(|x| x.to_str()) == Some("rs") { out.push(p) }
    }
}

/// Nov 11: unguarded `temp_dir().join(...)` and `/tmp/bp-*` test folders leaked ~24,700 folders (~6,000 files per checkpoint worktree) into `/tmp`,
/// exhausting the 1,048,576-inode tmpfs cap and breaking shells. Every test folder goes through `plat::tmp` / `crate::tmp` (honouring `TMPDIR`,
/// falling back off `/tmp` onto `BP_TMP` / `~/.cache/bp-tmp`, and removing on drop even on panic).
#[test] fn no_rust_test_bypasses_tmpdir_or_drop_guards() {
    let r = root(); let mut files = vec![];
    for d in ["native/host/src", "native/guard/src", "native/gpui/src"] { walk_rs(&r.join(d), &mut files) }
    assert!(files.len() > 200, "walk found {} .rs files", files.len());
    // production code that makes its own temp folder, each with a drop guard (proc.rs: a KiCad probe's throwaway KICAD_CONFIG_HOME)
    let allowed_prod_join = ["native/host/src/agents/locks.rs", /* a thread's own temporary folder and the bridge's socket folder: short paths the agent and its sockets need, kept across starts */ "native/host/src/agents/sandbox/bridge.rs", "native/host/src/agents/sandbox/mod.rs", "native/host/src/kicad/embed.rs", "native/host/src/kicad/ipc.rs", "native/host/src/mcpx/health.rs", "native/host/src/mcpx/run.rs", "native/host/src/proc.rs"];
    let mut bad = vec![];
    for f in files {
        let rel = f.strip_prefix(&r).unwrap().to_string_lossy().replace('\\', "/");
        let Ok(t) = fs::read_to_string(&f) else { continue };
        let mut in_test = false;
        let lines: Vec<&str> = t.lines().collect();
        for (i, raw) in lines.iter().copied().enumerate() {
            // a test module (`#[cfg(test)] mod …`, on its line or the next) makes the rest of the file test code; a single `#[cfg(test)]` item
            // (a helper fn, as embed.rs has had since 1c2d6f45ae) does not, or the production lines after it would be read as tests
            if let Some(rest) = raw.trim_start().strip_prefix("#[cfg(test)]") {
                let item = if rest.trim().is_empty() { lines.get(i + 1).map_or("", |n| n.trim_start()) } else { rest.trim_start() };
                if item.starts_with("mod ") || item.starts_with("pub mod ") || item.starts_with("pub(crate) mod ") { in_test = true }
            }
            let l = code(raw).split("//").next().unwrap_or("");
            if l.is_empty() { continue }
            if l.contains(concat!("temp_dir()", ".join(")) && !(!in_test && allowed_prod_join.contains(&rel.as_str())) {
                bad.push(format!("{rel}:{}: unguarded temp_dir().join (use plat::tmp / crate::tmp): {}", i + 1, raw.trim()));
            }
            for pat in ["create_dir_all(\"/tmp", "write(\"/tmp", "File::create(\"/tmp", "Path::new(\"/tmp/bp-", "PathBuf::from(\"/tmp/bp-", "format!(\"/tmp/bp-"] {
                if l.contains(pat) {
                    bad.push(format!("{rel}:{}: hardcoded /tmp path (use plat::tmp / crate::tmp): {}", i + 1, raw.trim()));
                }
            }
        }
    }
    assert!(bad.is_empty(), "tests must use plat::tmp / crate::tmp drop guards and never write directly to /tmp:\n{}", bad.join("\n"));
}

/// A step's command for the test below. When it is one to end, it ends every process between itself and the gate, as a kill of the step from outside does.
/// It ends them only when the climb from its parent came to the gate, whose parent is the test (`TEST_PID`), within 10 steps. Otherwise (the gate is
/// gone, say, and the climb would go on to the person's session) it ends nothing and fails with words.
#[cfg(target_os = "linux")] const STEP: &str = r#"#!/bin/bash
case " $KILLED " in *" @N@ "*) ;; *) exit 0;; esac
no() { echo "@N@: ended nothing: $*" >&2; exit 3; }
case "$TEST_PID" in ''|*[!0-9]*|0|1) no "no test process given";; esac
p=$PPID; own=(); gate=
for _ in 1 2 3 4 5 6 7 8 9 10; do
  case "$p" in ''|*[!0-9]*|0|1) break;; esac
  up=$(ps -o ppid= -p "$p" | tr -d ' ')
  if [ "$up" = "$TEST_PID" ]; then gate=$p; break; fi
  own+=("$p"); p=$up
done
[ -n "$gate" ] || no "the climb from $PPID did not come to the gate"
[ "${#own[@]}" -gt 0 ] || no "nothing between this step and the gate"
kill -9 "${own[@]}"
"#;

/// A gate whose steps are ended from outside (killed, out of memory) says FAILED and which steps gave no result. It exited 1 but printed "nothing to
/// compile … passed" when none of them reported (found 2026-12-26). Those words are for a PR that starts no step.
#[cfg(target_os = "linux")] #[test] fn land_gate_names_the_steps_that_were_ended_and_never_calls_that_passed() {
    let d = tmp("land-gate"); let repo = d.join("repo"); fs::create_dir_all(repo.join("native/guard")).unwrap(); fs::create_dir_all(repo.join("scripts")).unwrap();
    fs::copy(root().join("scripts/hub-outside-files.py"), repo.join("scripts/hub-outside-files.py")).unwrap();
    let git = |a: &[&str]| { let o = Command::new("git").arg("-C").arg(&repo).args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]).args(a).output().unwrap(); assert!(o.status.success(), "git {a:?}: {o:?}"); String::from_utf8_lossy(&o.stdout).trim().to_string() };
    let commit = |f: &str| { fs::write(repo.join(f), f).unwrap(); git(&["add", "-A"]); git(&["commit", "-q", "-m", f]); git(&["rev-parse", "HEAD"]) };
    git(&["init", "-q"]); let (first, docs, guard) = (commit("a"), commit("README.md"), commit("native/guard/b"));
    let step = |n: &str| { let p = d.join(n); crate::tmp::exe(&p, STEP.replace("@N@", n)); p };
    let (cargo, win) = (step("cargo"), step("win"));
    let gate = |base: &str, head: &str, killed: &str| {
        git(&["checkout", "-q", head]);
        let o = Command::new("bash").arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/land-gate.sh")).current_dir(&repo).env("LAND_GATE_CARGO", &cargo).env("LAND_GATE_WINCHECK", &win).env("LAND_GATE_BASE", base).env("LAND_GATE_LOCAL", "1").env("BP_TMP", &*d).env("KILLED", killed).env("TEST_PID", std::process::id().to_string()).output().unwrap();
        let said = String::from_utf8_lossy(&o.stderr).to_string(); (o.status.code(), said.lines().last().unwrap_or_default().to_string(), said)
    };
    let (test, check) = ("guard: unit tests", "guard: Windows check");
    let (code, last, all) = gate(&docs, &guard, ""); assert!(code == Some(0) && last.contains("gate: passed in") && last.contains(test) && last.contains(check), "both steps ran: {all}");
    let (code, last, all) = gate(&docs, &guard, "win"); assert!(code == Some(1) && last.contains("gate: FAILED after") && last.contains("guard: Windows check FAILED (no result)") && !last.contains(&format!("{test} FAILED")), "one ended: {all}");
    let (code, last, all) = gate(&docs, &guard, "cargo win"); assert!(code == Some(1) && last.contains("gate: FAILED after") && last.contains(&format!("{test} FAILED (no result)")) && last.contains("guard: Windows check FAILED (no result)") && !all.contains("passed"), "all ended: {all}");
    let (code, last, all) = gate(&first, &docs, "cargo win"); assert!(code == Some(0) && last.contains("nothing to compile") && last.contains("passed"), "no step to start: {all}");
}
