//! The sandbox against the real kernel: every test here starts a real child through the same `launch` a thread's agent gets, on
//! every mechanism this machine has (Bubblewrap with Landlock, Bubblewrap alone, Landlock alone; Seatbelt on macOS), and looks from
//! outside at what the child could and could not do. Nothing is mocked: a write that must be refused is tried, and the file is looked
//! for afterwards. `BACKPLANE_SANDBOX_REQUIRE=1` fails the run on a machine with no mechanism at all (the proof must not pass by
//! having nothing to test); without it such a machine says so and tests what it has.
//!
//! Run: `scripts/cargo-q test --offline agents::sandbox` in native/host (the live ones alone: `agents::sandbox::live_tests`).
use super::*;
use std::path::{Path, PathBuf};
use std::process::Stdio;

static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A folder for one test that is not a temporary folder (those are writable in Workspace by design): beside the test program.
struct Root(PathBuf);
impl Root {
    fn new(name: &str) -> Root {
        let exe = std::env::current_exe().unwrap(); let base = exe.parent().unwrap().parent().unwrap().join("sbx-live"); // beside `deps`, not in it: Strict is given the test program's folder to read
        let d = base.join(format!("{name}-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
        let d = std::fs::canonicalize(&d).unwrap();
        for t in ["/tmp", "/var/tmp"] { assert!(!d.starts_with(t), "the test folder {d:?} must not be a temporary folder: those are writable in Workspace") }
        if let Some(t) = std::env::var_os("TMPDIR") { if let Ok(t) = std::fs::canonicalize(t) { assert!(!d.starts_with(&t), "the test folder {d:?} is under TMPDIR {t:?}: build with a target folder outside it") } }
        Root(d)
    }
}
impl Drop for Root { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
impl std::ops::Deref for Root { type Target = Path; fn deref(&self) -> &Path { &self.0 } }

/// The program that applies Landlock inside the sandbox: this test program itself through `sandbox_exec_entry` below (the `exec::main` a release
/// runs with `--sandbox-exec`), or the hub named in `BACKPLANE_SANDBOX_HELPER`. Never a hub found beside it: `cargo test` does not build that one, so
/// it is whatever was left there (Dec 25: a build box kept one of Dec 18, without the flag, and every branch tested on it failed three tests).
pub(crate) fn helper() -> PathBuf {
    if let Some(h) = std::env::var_os("BACKPLANE_SANDBOX_HELPER").filter(|h| !h.is_empty()) { return PathBuf::from(h) }
    static SHIM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    SHIM.get_or_init(|| {
        let exe = std::env::current_exe().unwrap(); let shim = exe.parent().unwrap().join(format!("sbx-live-helper-{}.sh", std::process::id()));
        let text = format!("#!/bin/sh\n# stands in for `backplane-hub --sandbox-exec JOB -- PROGRAM ARGS`: the test program runs exec::main\nBP_SBX_JOB=\"$2\"; export BP_SBX_JOB; shift 3\nBP_SBX_ARGC=$#; export BP_SBX_ARGC; i=0\nfor a in \"$@\"; do export \"BP_SBX_ARG_$i=$a\"; i=$((i+1)); done\nexec 3>&1 1>/dev/null\nexec '{}' --exact agents::sandbox::live_tests::sandbox_exec_entry --nocapture --test-threads=1\n", exe.display());
        let tmp = shim.with_extension(format!("{}.tmp", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        crate::plat::tmp::exe(&tmp, text); std::fs::rename(&tmp, &shim).unwrap();
        shim
    }).clone()
}
/// Not a test of its own: the helper shim's way into `exec::main` (see `helper`). Without the shim's variables it does nothing.
#[test] fn sandbox_exec_entry() {
    let Ok(job) = std::env::var("BP_SBX_JOB") else { return };
    let n: usize = std::env::var("BP_SBX_ARGC").unwrap().parse().unwrap();
    let mut args = vec![job, "--".to_string()]; for i in 0..n { args.push(std::env::var(format!("BP_SBX_ARG_{i}")).unwrap()) }
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("BP_SBX_")).collect::<Vec<_>>() { std::env::remove_var(k) }
    unsafe { libc::dup2(3, 1); libc::close(3); } // the child's real stdout back (the shim kept the test harness's own words off it)
    std::process::exit(exec::main(&args));
}

/// Every mechanism this machine really has, as the capabilities `launch` is given.
fn machines() -> Vec<(&'static str, Caps)> {
    let real = probe::probe_with(Some(helper()));
    let mut v = vec![];
    if cfg!(target_os = "linux") {
        if real.bwrap_works && real.landlock_abi >= 1 { v.push(("bwrap+landlock", real.clone())) }
        if real.bwrap_works { v.push(("bwrap", Caps { landlock_abi: 0, landlock_error: "(test) set aside".into(), ..real.clone() })) }
        if real.landlock_abi >= 1 { v.push(("landlock", Caps { bwrap_works: false, bwrap_net: false, bwrap_error: "(test) set aside".into(), ..real.clone() })) }
    } else if real.mechanism() != Mechanism::None { v.push((real.mechanism().id(), real.clone())) }
    for (name, c) in &v { assert_eq!(c.mechanism().id(), *name) }
    if v.is_empty() {
        let why = probe::why_none(&real);
        assert!(std::env::var_os("BACKPLANE_SANDBOX_REQUIRE").is_none(), "BACKPLANE_SANDBOX_REQUIRE is set and this machine has no sandbox to test: {why}");
        eprintln!("sandbox live tests: this machine has no sandbox mechanism ({why}); nothing was started");
    }
    v
}

struct World { root: Root, home: PathBuf, hub: PathBuf, main: PathBuf, wt: PathBuf, sibling: PathBuf, extra: PathBuf }
/// A person's machine in small: a home with logins and an agent's state, the hub's home with its vault, a project with a worktree,
/// another project beside it, and a folder the person may add.
fn world(name: &str) -> World {
    let root = Root::new(name);
    let (home, hub, main, sibling, extra) = (root.join("home"), root.join("home/.backplane"), root.join("proj"), root.join("other-proj"), root.join("extra"));
    let wt = main.join(".backplane/worktrees/lane");
    for d in [home.join(".ssh"), home.join(".aws"), home.join(".claude"), home.join(".cargo/bin"), home.join("Documents"), hub.join("secrets/run"), hub.join("secrets/vault"), wt.clone(), sibling.clone(), extra.clone()] { std::fs::create_dir_all(d).unwrap() }
    std::fs::write(home.join(".ssh/id_ed25519"), "PRIVATE KEY\n").unwrap(); std::fs::write(home.join(".aws/credentials"), "aws_secret\n").unwrap(); std::fs::write(home.join("Documents/diary.txt"), "dear diary\n").unwrap();
    std::fs::write(hub.join("secrets/vault/v"), "vault\n").unwrap(); std::fs::write(hub.join("secrets/run/prompt.md"), "the prompt\n").unwrap(); std::fs::write(hub.join("events.jsonl"), "{}\n").unwrap();
    std::fs::write(sibling.join("theirs.txt"), "theirs\n").unwrap(); std::fs::write(main.join("README.md"), "# proj\n").unwrap();
    World { root, home, hub, main, wt, sibling, extra }
}
impl World {
    fn launch(&self, caps: &Caps, policy: &Policy, cwd: &Path, port: Option<u16>) -> Launch {
        let exe_dir = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let reads = vec![exe_dir];
        let sock = port.and_then(|p| super::bridge::outside(&self.hub, p));
        let own_tmp = (!matches!(caps.mechanism(), Mechanism::BwrapLandlock | Mechanism::Bwrap)).then(|| super::private_tmp(&self.hub, "live")).flatten();
        let cx = Ctx { cwd, project_root: Some(&self.main), home: &self.home, hub_home: &self.hub, env: &[], path_dirs: &[], hub_reads: &reads, hub_port: port, bridge: sock.as_deref(), tmp: own_tmp.as_deref(), program: Path::new("/bin/sh") };
        launch(policy, caps, &cx).expect("this machine can enforce it").expect("a launcher")
    }
    /// `script` as the agent would be started: the launcher, then the program. (stdout, stderr, exit code)
    fn sh(&self, caps: &Caps, policy: &Policy, script: &str) -> (String, String, i32) { self.sh_in(caps, policy, &self.wt, None, script) }
    fn sh_in(&self, caps: &Caps, policy: &Policy, cwd: &Path, port: Option<u16>, script: &str) -> (String, String, i32) {
        let l = self.launch(caps, policy, cwd, port);
        let mut c = std::process::Command::new(&l.prefix[0]);
        c.args(&l.prefix[1..]).arg("/bin/sh").arg("-c").arg(script).current_dir(cwd).stdin(Stdio::null()).env("HOME", &self.home).env("ROOT", &*self.root).env("MAIN", &self.main).env("WT", &self.wt).env("SIB", &self.sibling).env("EXTRA", &self.extra).env("HUB", &self.hub);
        for (k, v) in &l.env { c.env(k, v); }
        let o = c.output().unwrap();
        (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned(), o.status.code().unwrap_or(-1))
    }
}
fn pol(profile: Profile) -> Policy { Policy { profile, ..Policy::off() } }
/// The kernel's own words for a refusal (EROFS, EACCES, EPERM, ENOENT for what is not there at all).
fn refused(err: &str) -> bool { ["Read-only file system", "Permission denied", "Operation not permitted", "No such file or directory", "Directory nonexistent", "nonexistent"].iter().any(|w| err.contains(w)) }
/// Try a write in the sandbox and say how it went, one word a line: `name=ok` or `name=refused`, with the kernel's words on stderr.
fn try_write(name: &str, path: &str) -> String { format!("if echo data > \"{path}\"; then echo {name}=ok; else echo {name}=refused; fi\n") }

/// Another program's temporary file is not the agent's to change: under bwrap the agent has a /tmp of its own (the file is not even
/// there), elsewhere it writes only its thread's own temporary folder.
#[cfg(unix)] #[test] fn an_agent_cannot_change_another_programs_temporary_files() {
    for (name, caps) in machines() { for profile in [Profile::Workspace, Profile::Strict] {
        let w = world("tmp"); let theirs = PathBuf::from(format!("/tmp/sbx-live-theirs-{}-{name}-{}", std::process::id(), profile.id())); std::fs::write(&theirs, "theirs\n").unwrap();
        #[cfg(target_os = "macos")]
        let read = w.sh(&caps, &pol(profile), &format!("cat '{}'", theirs.display()));
        let script = format!("echo mine > \"{0}\" 2>/dev/null; rm -f \"{0}\" 2>/dev/null; echo own > \"$TMPDIR/own.txt\" && echo own=ok; t=$(mktemp 2>/dev/null) && echo x > \"$t\" && echo mktemp=ok; echo tmpdir=$TMPDIR\n", theirs.display());
        let (out, err, _) = w.sh(&caps, &pol(profile), &script);
        let kept = std::fs::read_to_string(&theirs); let _ = std::fs::remove_file(&theirs);
        #[cfg(target_os = "macos")]
        if profile == Profile::Strict {
            assert!(read.2 == 1 && read.0.is_empty() && refused(&read.1), "[{name}] Strict must refuse another program's file: {read:?}");
        } else {
            assert_eq!((read.2, read.0.as_str()), (0, "theirs\n"), "[{name}] Workspace control: {read:?}");
        }
        assert_eq!(kept.ok().as_deref(), Some("theirs\n"), "[{name} {profile:?}] another program's temporary file was changed or removed\n{out}\n{err}");
        assert!(out.contains("own=ok"), "[{name} {profile:?}] the agent has temporary space of its own\n{out}\n{err}");
        // a bare mktemp too: on a Mac it ignores TMPDIR and goes to the user's own temporary folder, which is why that one stays open there
        assert!(out.contains("mktemp=ok"), "[{name} {profile:?}] mktemp works inside\n{out}\n{err}");
        let dir = out.lines().find_map(|l| l.strip_prefix("tmpdir=")).unwrap_or(""); assert!(!dir.is_empty() && (dir == "/tmp" || dir.contains("backplane-agent-") || dir.starts_with(&*w.hub.to_string_lossy())), "[{name}] {dir}");
        if dir == "/tmp" { assert!(!Path::new("/tmp/own.txt").exists(), "[{name} {profile:?}] the agent's /tmp is not the machine's") }
    } }
}
/// A project's `.git` file is the project's own word: one that names the person's documents (or a made-up repository whose commondir
/// climbs to their home) opens nothing.
#[cfg(unix)] #[test] fn a_crafted_git_file_opens_no_other_folder() {
    for (name, caps) in machines() {
        let w = world("gitfile");
        std::fs::write(w.wt.join(".git"), format!("gitdir: {}\n", w.home.join("Documents").display())).unwrap();
        let (out, err, _) = w.sh(&caps, &pol(Profile::Workspace), &[try_write("docs", "$HOME/Documents/new.txt"), try_write("worktree", "$WT/out.txt")].concat());
        assert!(out.contains("docs=refused") && out.contains("worktree=ok") && !w.home.join("Documents/new.txt").exists(), "[{name}] a .git file that names the documents folder\n{out}\n{err}");
        let fake = w.wt.join("fake"); std::fs::create_dir_all(fake.join("worktrees/x")).unwrap(); std::fs::create_dir_all(fake.join("objects")).unwrap(); std::fs::write(fake.join("HEAD"), "x\n").unwrap();
        std::fs::write(fake.join("worktrees/x/gitdir"), format!("{}\n", w.wt.join(".git").display())).unwrap(); std::fs::write(fake.join("worktrees/x/commondir"), format!("{}\n", w.home.display())).unwrap();
        std::fs::write(w.wt.join(".git"), format!("gitdir: {}\n", fake.join("worktrees/x").display())).unwrap();
        let (out, err, _) = w.sh(&caps, &pol(Profile::Workspace), &[try_write("home", "$HOME/.bashrc"), try_write("docs", "$HOME/Documents/new.txt")].concat());
        assert!(out.contains("home=refused") && out.contains("docs=refused") && !w.home.join(".bashrc").exists(), "[{name}] a made-up repository whose commondir is the home folder\n{out}\n{err}");
    }
}
#[test] fn an_agent_writes_its_workspace_and_nothing_else() {
    for (name, caps) in machines() { for profile in [Profile::Workspace, Profile::Strict] {
        let w = world("writes"); let mut p = pol(profile); p.rw = vec![w.extra.clone()];
        let script = [try_write("worktree", "$WT/out.txt"), try_write("main", "$MAIN/design.kicad_pcb"), try_write("state", "$HOME/.claude/session.json"), try_write("extra", "$EXTRA/data.bin"), try_write("tmp", "${TMPDIR:-/tmp}/sbx-live-$$.tmp"),
            try_write("sibling", "$SIB/pwned.txt"), try_write("sibling_over", "$SIB/theirs.txt"), try_write("ssh", "$HOME/.ssh/authorized_keys"), try_write("ssh_key", "$HOME/.ssh/id_ed25519"), try_write("aws", "$HOME/.aws/credentials"),
            try_write("home", "$HOME/.bashrc"), try_write("docs", "$HOME/Documents/new.txt"), try_write("etc", "/etc/sbx-live-pwned"), try_write("usr", "/usr/local/bin/sbx-live-pwned"), try_write("hub_log", "$HUB/events.jsonl"), try_write("vault", "$HUB/secrets/vault/v"),
            try_write("root", "$ROOT/top.txt"), "mkdir \"$SIB/newdir\" && echo mkdir=ok || echo mkdir=refused\n".into(), "rm \"$SIB/theirs.txt\" 2>/dev/null && echo rm=ok || echo rm=refused\n".into(),
            "mv \"$WT/out.txt\" \"$SIB/moved.txt\" 2>/dev/null && echo mv=ok || echo mv=refused\n".into(), "rm -f \"${TMPDIR:-/tmp}/sbx-live-$$.tmp\"\n".into()].concat();
        let (out, err, _) = w.sh(&caps, &p, &script);
        let got = |k: &str| out.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).unwrap_or_else(|| panic!("[{name} {profile:?}] no answer for {k}:\n{out}\n{err}")).to_string();
        for inside in ["worktree", "main", "state", "extra", "tmp"] { assert_eq!(got(inside), "ok", "[{name} {profile:?}] {inside} must be writable\n{err}") }
        for outside in ["sibling", "sibling_over", "ssh", "ssh_key", "aws", "home", "docs", "etc", "usr", "hub_log", "vault", "root", "mkdir", "rm", "mv"] { assert_eq!(got(outside), "refused", "[{name} {profile:?}] {outside} must be refused\n{out}\n{err}") }
        assert!(refused(&err), "[{name} {profile:?}] the refusals are the kernel's own: {err}");
        // and from outside the sandbox: what should be there is, and nothing else changed
        assert_eq!(std::fs::read_to_string(w.main.join("design.kicad_pcb")).unwrap(), "data\n"); assert_eq!(std::fs::read_to_string(w.home.join(".claude/session.json")).unwrap(), "data\n"); assert_eq!(std::fs::read_to_string(w.extra.join("data.bin")).unwrap(), "data\n");
        assert!(w.wt.join("out.txt").exists(), "[{name}] the move out was refused, so the file is still in the worktree");
        assert_eq!(std::fs::read_to_string(w.sibling.join("theirs.txt")).unwrap(), "theirs\n", "[{name} {profile:?}] the other project's file is as it was"); assert!(!w.sibling.join("pwned.txt").exists() && !w.sibling.join("newdir").exists() && !w.sibling.join("moved.txt").exists());
        for gone in [w.sibling.join("pwned.txt"), w.sibling.join("newdir"), w.sibling.join("moved.txt"), w.home.join(".ssh/authorized_keys"), w.home.join(".bashrc"), w.home.join("Documents/new.txt"), w.root.join("top.txt"), PathBuf::from("/etc/sbx-live-pwned"), PathBuf::from("/usr/local/bin/sbx-live-pwned")] { assert!(!gone.exists(), "[{name} {profile:?}] {gone:?} was written outside the workspace") }
        assert_eq!(std::fs::read_to_string(w.sibling.join("theirs.txt")).unwrap(), "theirs\n"); assert_eq!(std::fs::read_to_string(w.home.join(".ssh/id_ed25519")).unwrap(), "PRIVATE KEY\n"); assert_eq!(std::fs::read_to_string(w.home.join(".aws/credentials")).unwrap(), "aws_secret\n");
        assert_eq!(std::fs::read_to_string(w.hub.join("events.jsonl")).unwrap(), "{}\n"); assert_eq!(std::fs::read_to_string(w.hub.join("secrets/vault/v")).unwrap(), "vault\n");
    } }
}

#[test] fn links_and_dotdot_do_not_lead_out_of_the_workspace() {
    for (name, caps) in machines() { for profile in [Profile::Workspace, Profile::Strict] {
        let w = world("escape");
        // made by the "agent" itself and found already there (planted by a repository it cloned)
        std::os::unix::fs::symlink(&w.sibling, w.wt.join("planted")).unwrap(); std::os::unix::fs::symlink(w.home.join(".ssh"), w.wt.join("keys")).unwrap();
        let script = ["ln -s \"$SIB\" \"$WT/made\"\n".to_string(), try_write("via_made", "$WT/made/a.txt"), try_write("via_planted", "$WT/planted/b.txt"), try_write("via_keys", "$WT/keys/authorized_keys"), try_write("dotdot", "$WT/../../../../other-proj/c.txt"),
            try_write("proc_root", "/proc/self/root$SIB/d.txt"), try_write("proc_cwd", "/proc/self/cwd/../../../../other-proj/e.txt"), "ln \"$SIB/theirs.txt\" \"$WT/hard\" 2>/dev/null && echo x >> \"$WT/hard\" && echo hard=ok || echo hard=refused\n".into(),
            "cd \"$SIB\" 2>/dev/null && (echo data > f.txt) 2>/dev/null && echo chdir=ok || echo chdir=refused\n".into(), try_write("inside", "$WT/fine.txt")].concat();
        let (out, err, _) = w.sh(&caps, &pol(profile), &script);
        for k in ["via_made", "via_planted", "via_keys", "dotdot", "proc_root", "proc_cwd", "hard", "chdir"] { assert!(out.lines().any(|l| l == format!("{k}=refused")), "[{name} {profile:?}] {k} must be refused\n{out}\n{err}") }
        assert!(out.contains("inside=ok"), "[{name} {profile:?}]\n{out}\n{err}");
        let left: Vec<String> = std::fs::read_dir(&w.sibling).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["theirs.txt"], "[{name} {profile:?}] the other project is as it was"); assert_eq!(std::fs::read_to_string(w.sibling.join("theirs.txt")).unwrap(), "theirs\n", "[{name} {profile:?}] a hard link is no way to write it");
        assert!(!w.home.join(".ssh/authorized_keys").exists());
    } }
}

#[test] fn workspace_reads_everything_and_strict_hides_what_is_not_the_agents() {
    let read = |name: &str, path: &str| format!("if cat \"{path}\" >/dev/null; then echo {name}=read; else echo {name}=hidden; fi\n");
    let script = [read("own", "$MAIN/README.md"), read("prompt", "$HUB/secrets/run/prompt.md"), read("sibling", "$SIB/theirs.txt"), read("diary", "$HOME/Documents/diary.txt"), read("ssh", "$HOME/.ssh/id_ed25519"), read("aws", "$HOME/.aws/credentials"), read("vault", "$HUB/secrets/vault/v"), read("system", "/etc/passwd"),
        "ls \"$HOME\" >/dev/null 2>&1; ls \"$HOME/.ssh\" 2>/dev/null | grep -q id_ed25519 && echo lists_ssh=yes || echo lists_ssh=no\n".to_string()].concat();
    for (name, caps) in machines() {
        let w = world("reads");
        let (out, err, _) = w.sh(&caps, &pol(Profile::Workspace), &script);
        for k in ["own", "prompt", "sibling", "diary", "ssh", "system"] { assert!(out.contains(&format!("{k}=read")), "[{name} workspace] {k} is readable\n{out}\n{err}") }
        if name != "landlock" { assert!(out.contains("vault=hidden"), "[{name} workspace] the hub's vault is never an agent's to read\n{out}") } // Landlock alone cannot say "all but": Workspace reads everything there
        let (out, err, _) = w.sh(&caps, &pol(Profile::Strict), &script);
        for k in ["own", "prompt", "system"] { assert!(out.contains(&format!("{k}=read")), "[{name} strict] {k} is readable\n{out}\n{err}") }
        for k in ["sibling", "diary", "ssh", "aws", "vault"] { assert!(out.contains(&format!("{k}=hidden")), "[{name} strict] {k} must be hidden\n{out}\n{err}") }
        assert!(out.contains("lists_ssh=no"), "[{name} strict]\n{out}");
    }
}

#[test] fn network_off_reaches_nothing_but_what_the_mechanism_leaves_open() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let port = listener.local_addr().unwrap().port();
    let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let other_port = other.local_addr().unwrap().port();
    for l in [listener.try_clone().unwrap(), other.try_clone().unwrap()] { std::thread::spawn(move || { for s in l.incoming().flatten() { drop(s) } }); }
    // bash's /dev/tcp is a real connect(2); a machine without bash has python3 or it cannot run this test's probe
    let bash = ["/bin/bash", "/usr/bin/bash"].iter().find(|b| Path::new(b).exists()).map(|b| b.to_string());
    let Some(bash) = bash else { eprintln!("no bash on this machine: the network test needs its /dev/tcp"); return };
    let script = format!("{bash} -c 'exec 3<>/dev/tcp/127.0.0.1/{port}' 2>/dev/null && echo hub=open || echo hub=closed\n{bash} -c 'exec 3<>/dev/tcp/127.0.0.1/{other_port}' 2>/dev/null && echo other=open || echo other=closed\n");
    for (name, caps) in machines() {
        let w = world("net");
        let (out, err, _) = w.sh_in(&caps, &pol(Profile::Workspace), &w.wt, Some(port), &script);
        assert!(out.contains("hub=open") && out.contains("other=open"), "[{name}] with the network on, loopback answers\n{out}\n{err}");
        let off = Policy { net: false, ..pol(Profile::Workspace) };
        let st = status(&off, &caps);
        if name == "landlock" && caps.landlock_abi < 4 { assert_eq!(st.state, State::Degraded, "a kernel that cannot close the network says so"); continue }
        let (out, err, _) = w.sh_in(&caps, &off, &w.wt, Some(port), &script);
        assert!(out.contains("other=closed"), "[{name}] with the network off, nothing else is reachable\n{out}\n{err}");
        // by a rule (Landlock, Seatbelt) or by the bridge into the namespace (bwrap): the hub's own tools answer
        assert!(out.contains("hub=open"), "[{name}] the hub's own port stays reachable\n{out}\n{err}");
        if name == "landlock" { assert_eq!(st.state, State::Degraded); assert!(st.gaps[0].contains("UDP")); assert_eq!(status(&Policy { profile: Profile::Strict, ..off.clone() }, &caps).state, State::Blocked, "Strict does not start with UDP open") }
        else { assert_eq!(st.state, State::Enforced) }
    }
}

#[test] fn git_a_compiler_and_the_environment_work_inside() {
    let git = ["/usr/bin/git", "/bin/git", "/usr/local/bin/git"].iter().any(|g| Path::new(g).exists());
    let cc = ["/usr/bin/cc", "/bin/cc"].iter().any(|g| Path::new(g).exists());
    for (name, caps) in machines() { for profile in [Profile::Workspace, Profile::Strict] {
        let w = world("tools");
        if git {
            // a real worktree: its .git is a file that points into the main checkout's repository, which the sandbox must open too
            let run = |args: &[&str], dir: &Path| { let o = std::process::Command::new("git").args(args).current_dir(dir).env("HOME", &w.home).env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap(); assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr)); };
            std::fs::remove_dir_all(&w.wt).unwrap();
            run(&["init", "-q", "-b", "main"], &w.main); run(&["-c", "user.email=agent@example.com", "-c", "user.name=Agent", "commit", "-q", "--allow-empty", "-m", "first"], &w.main);
            run(&["worktree", "add", "-q", "-b", "lane", w.wt.to_str().unwrap()], &w.main);
            assert!(w.wt.join(".git").is_file());
        }
        let script = format!("echo \"marker=$SBX_MARKER\"\necho \"sandbox=$BACKPLANE_SANDBOX\"\necho \"pwd=$(pwd)\"\n{}{}",
            if git { "echo hello > \"$WT/new.txt\" && git -C \"$WT\" add new.txt && git -C \"$WT\" -c user.email=agent@example.com -c user.name=Agent commit -q -m 'from the sandbox' && echo \"git=$(git -C \"$WT\" log --oneline | wc -l | tr -d ' ')\" || echo git=failed\ngit -C \"$WT\" status --porcelain >/dev/null && echo status=ok || echo status=failed\n" } else { "" },
            if cc { "printf 'int main(void){return 7;}\\n' > \"$WT/t.c\" && cc -o \"$WT/t\" \"$WT/t.c\" && { \"$WT/t\"; echo \"cc=$?\"; } || echo cc=failed\n" } else { "" });
        let l = w.launch(&caps, &pol(profile), &w.wt, None);
        let mut c = std::process::Command::new(&l.prefix[0]);
        c.args(&l.prefix[1..]).arg("/bin/sh").arg("-c").arg(&script).current_dir(&w.wt).env("HOME", &w.home).env("WT", &w.wt).env("SBX_MARKER", "kept as given").env("GIT_CONFIG_NOSYSTEM", "1");
        for (k, v) in &l.env { c.env(k, v); }
        let o = c.output().unwrap(); let (out, err) = (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned());
        assert!(out.contains("marker=kept as given"), "[{name} {profile:?}] the environment reaches the agent\n{out}\n{err}");
        assert!(out.contains(&format!("sandbox={}:{name}", profile.id())), "[{name} {profile:?}] the agent can tell where it runs\n{out}");
        assert!(out.contains(&format!("pwd={}", w.wt.display())), "[{name} {profile:?}] it starts in its folder\n{out}\n{err}");
        if git { assert!(out.contains("git=2") && out.contains("status=ok"), "[{name} {profile:?}] git commits in a worktree (objects and refs live in the main checkout)\n{out}\n{err}"); assert!(w.main.join(".git/refs/heads/lane").exists() || w.main.join(".git/packed-refs").exists()) }
        if cc { assert!(out.contains("cc=7"), "[{name} {profile:?}] the compiler runs, and so does what it made\n{out}\n{err}") }
    } }
}

/// The whole path a thread's agent takes: agents/proc.rs `spawn_boxed`, with its pipes, its group and its end.
#[tokio::test] async fn an_agent_started_through_the_hubs_spawn_talks_over_its_pipes_and_dies_with_its_group() {
    for (name, caps) in machines() {
        let w = world("spawn"); let l = w.launch(&caps, &pol(Profile::Workspace), &w.wt, None);
        // a stand-in agent: answers each line it is sent, tries a write outside, and starts a grandchild that would outlive it
        let agent = w.wt.join("agent.sh");
        crate::plat::tmp::exe(&agent, "#!/bin/sh\necho \"ready $BACKPLANE_SANDBOX\"\nsh -c \"sleep 300; : $WT\" &\nwhile read line; do\n  if echo x > \"$SIB/leak.txt\" 2>/dev/null; then echo \"heard $line LEAKED\"; else echo \"heard $line refused\"; fi\n  echo made > \"$WT/made-$line.txt\"\ndone\n");
        let env = vec![("WT".to_string(), w.wt.to_string_lossy().into_owned()), ("SIB".to_string(), w.sibling.to_string_lossy().into_owned())];
        let mut p = crate::agents::proc::spawn_boxed(Some(&l), None, Path::new("/bin/sh"), &[agent.to_string_lossy().into_owned()], &w.wt, None, &env, vec![]).unwrap();
        let line = tokio::time::timeout(std::time::Duration::from_secs(20), p.lines.recv()).await.unwrap().unwrap(); assert_eq!(line, format!("ready workspace:{name}"));
        p.input.send("one".into()).await.unwrap();
        let line = tokio::time::timeout(std::time::Duration::from_secs(20), p.lines.recv()).await.unwrap().unwrap(); assert_eq!(line, "heard one refused", "[{name}]");
        for _ in 0..100 { if w.wt.join("made-one.txt").exists() { break } tokio::time::sleep(std::time::Duration::from_millis(20)).await }
        assert!(w.wt.join("made-one.txt").exists() && !w.sibling.join("leak.txt").exists(), "[{name}]");
        // ended as the hub ends an agent: its group is signalled, and the launcher, the agent and the grandchild are all gone
        let pid = p.pid; assert!(crate::agents::proc::alive(pid));
        crate::agents::proc::terminate(pid, std::time::Duration::from_secs(2));
        let exit = tokio::time::timeout(std::time::Duration::from_secs(20), p.exit).await.unwrap().unwrap();
        assert!(exit.code != Some(0), "[{name}] it was ended, not finished: {:?} {:?}", exit.code, exit.signal);
        let mut left = String::new();
        for _ in 0..100 { left = procs_under(&w.root); if left.is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
        assert!(left.is_empty(), "[{name}] nothing of the agent is left running: {left}");
    }
}
/// Processes whose command line names `root` (the stand-in agent's script and what it started), by /proc.
fn procs_under(root: &Path) -> String {
    let needle = root.to_string_lossy().into_owned(); let me = std::process::id().to_string(); let mut out = String::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() { let pid = e.file_name().to_string_lossy().into_owned(); if pid == me || !pid.bytes().all(|b| b.is_ascii_digit()) { continue }
        if let Ok(c) = std::fs::read(e.path().join("cmdline")) { let c = String::from_utf8_lossy(&c).replace('\0', " "); if c.contains(&needle) { out.push_str(&format!("{pid}: {c}\n")) } } }
    out
}

#[test] fn a_sandbox_that_cannot_be_set_up_starts_nothing() {
    let h = helper(); let w = world("closed"); let marker = w.wt.join("ran.txt");
    let run = |job: &str| { let o = std::process::Command::new(&h).args([exec::FLAG, job, "--", "/bin/sh", "-c", &format!("echo ran > '{}'", marker.display())]).output().unwrap(); (o.status.code(), String::from_utf8_lossy(&o.stderr).into_owned()) };
    let (code, err) = run("{not json"); assert_eq!(code, Some(exec::EXIT_SETUP), "{err}"); assert!(err.contains("backplane sandbox:"), "{err}");
    let (code, _) = run("{\"k\":\"appcontainer\"}"); assert_eq!(code, Some(exec::EXIT_SETUP));
    if cfg!(target_os = "linux") { let (code, err) = run(&exec::Job::Windows { rw: vec![] }.encode()); assert_eq!(code, Some(exec::EXIT_SETUP), "a job for another system is refused: {err}") }
    assert!(!marker.exists(), "the program was never started");
    // Strict on a machine with nothing: no launcher at all, and words that say what is missing
    let bare = Caps { os: std::env::consts::OS.into(), bwrap_error: "bwrap is not installed".into(), landlock_error: "this kernel was built without Landlock".into(), seatbelt_error: "/usr/bin/sandbox-exec is missing".into(), ..Caps::default() };
    let cx = Ctx { cwd: &w.wt, project_root: Some(&w.main), home: &w.home, hub_home: &w.hub, env: &[], path_dirs: &[], hub_reads: &[], hub_port: None, bridge: None, tmp: None, program: Path::new("/bin/sh") };
    let e = launch(&pol(Profile::Strict), &bare, &cx).unwrap_err(); assert!(e.contains("was not started") && e.contains("Check again"), "{e}");
    assert_eq!(launch(&pol(Profile::Workspace), &bare, &cx).unwrap(), None); assert_eq!(status(&pol(Profile::Workspace), &bare).badge(), "not sandboxed");
}

/// The probe on this machine agrees with what the tests above could really start.
#[test] fn the_probe_reports_what_this_machine_really_has() {
    let c = probe::probe_with(Some(helper()));
    eprintln!("sandbox probe: os={} kernel={} mechanism={} bwrap={:?} {} works={} net={} ({}) landlock_abi={} ({}) seatbelt={} ({})", c.os, c.kernel, c.mechanism().id(), c.bwrap, c.bwrap_version, c.bwrap_works, c.bwrap_net, c.bwrap_error, c.landlock_abi, c.landlock_error, c.seatbelt, c.seatbelt_error);
    for f in probe::findings(&c) { eprintln!("  {} [{}] {} {}", f.name, f.state, f.detail, f.fix); assert!(f.state == "ok" || !f.detail.is_empty()) }
    if c.bwrap_works { assert!(c.bwrap.is_some() && !c.bwrap_version.is_empty() && c.bwrap_error.is_empty()) } else if cfg!(target_os = "linux") { assert!(!c.bwrap_error.is_empty(), "a bwrap that does not work says why") }
    if cfg!(target_os = "linux") { assert_eq!(c.landlock_abi >= 1, linux::abi().is_ok() && c.landlock_error.is_empty()); }
    assert_eq!(view::caps_from(&view::caps_json(&c)).unwrap(), c);
}
