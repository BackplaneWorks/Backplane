//! What this machine can enforce, found by doing it: a real `bwrap` run with the namespaces a launch uses, a real Landlock ruleset
//! applied to a real child (through this hub's own `--sandbox-exec`), a real `sandbox-exec`, a real restricted token. A tool that is
//! installed but does not work here (user namespaces switched off, AppArmor refusing bwrap) counts as not there, with what it said.
//! Probed once at the first question and again when Settings asks (`refresh`): a kernel or a package changes rarely.
use super::{Caps, Mechanism};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The whole probe's time, all its programs together.
const LIMIT: Duration = Duration::from_secs(8);
/// A computer that has just started, or a small one, can need longer for a healthy `bwrap`: what missed `LIMIT` is tried once more, with this for the whole.
const SLOW: Duration = Duration::from_secs(45);
/// "Did not finish in time" says nothing about what this machine can enforce, and it was kept for the whole session: every agent then ran with a weaker
/// sandbox or none. It is kept this long, so that a program that hangs for good does not hold up every start; then it is asked again behind the kept answer.
const LATE_FOR: Duration = Duration::from_secs(600);
static CAPS: Keeper = Keeper { kept: Mutex::new(None), one: Mutex::new(()) };

/// The last answer and when it came. `one`: held by the probe that runs, there is one for all who ask.
struct Keeper { kept: Mutex<Option<(Arc<Caps>, Instant)>>, one: Mutex<()> }
impl Keeper {
    fn at(&self) -> Option<(Arc<Caps>, Instant)> { self.kept.lock().unwrap_or_else(|e| e.into_inner()).clone() }
    fn known(&self) -> Option<Arc<Caps>> { self.at().map(|k| k.0) }
    /// The kept answer is only a late one, and old.
    fn due(&self, now: Instant) -> bool { self.at().is_some_and(|(c, at)| c.late && now.saturating_duration_since(at) >= LATE_FOR) }
    /// An answer newer than this question: the one a probe that ran meanwhile has brought, else a probe's.
    fn ask(&self, probe: impl Fn(Duration) -> Caps) -> Arc<Caps> {
        let asked = Instant::now(); let _one = self.one.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((c, at)) = self.at() { if at > asked { return c } }
        self.run(probe)
    }
    fn run(&self, probe: impl Fn(Duration) -> Caps) -> Arc<Caps> {
        let mut c = probe(LIMIT); if c.late { c = probe(SLOW) }
        let mut g = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        // what was found before is not taken back by a probe that found nothing out
        let c = match g.take() { Some((old, _)) if c.late && !old.late => old, _ => Arc::new(c) };
        *g = Some((c.clone(), Instant::now())); c
    }
    fn first(&self, probe: impl Fn(Duration) -> Caps) -> Arc<Caps> { self.known().unwrap_or_else(|| self.ask(probe)) }
    /// A `due` answer asked anew; None when it is not due, or a probe runs already.
    fn again(&self, now: Instant, probe: impl Fn(Duration) -> Caps) -> Option<Arc<Caps>> {
        let _one = self.one.try_lock().ok()?; if !self.due(now) { return None } Some(self.run(probe))
    }
}
fn here(limit: Duration) -> Caps { probe_in(helper(), find("bwrap"), limit) }

/// This machine's capabilities (probed the first time; blocking for up to a few seconds then, a minute at worst, so async callers use `spawn_blocking`).
pub fn caps() -> Arc<Caps> { CAPS.first(here) }
/// The probe's answer if it has run, without running it (a view never waits on a probe).
pub fn known() -> Option<Arc<Caps>> { CAPS.known() }
/// Check again.
pub fn refresh() -> Arc<Caps> { CAPS.ask(here) }
/// Whether the kept answer is one that ran out of time some while ago, and `again` (blocking) asks anew, for one caller at a time.
pub fn due() -> bool { CAPS.due(Instant::now()) }
pub fn again() -> Option<Arc<Caps>> { CAPS.again(Instant::now(), here) }
/// Tests: a machine with these capabilities.
#[cfg(all(test, unix))]
pub fn set(c: Caps) { *CAPS.kept.lock().unwrap_or_else(|e| e.into_inner()) = Some((Arc::new(c), Instant::now())); }

/// This hub's own program for `--sandbox-exec`: the hub itself, or (a test binary) the hub built beside it.
pub fn helper() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BACKPLANE_SANDBOX_HELPER").filter(|p| !p.is_empty()) { return Some(PathBuf::from(p)).filter(|p| p.is_file()) }
    let me = std::env::current_exe().ok()?;
    let name = me.file_stem()?.to_string_lossy().into_owned();
    if name == "backplane-hub" || name.starts_with("backplane-hub-full") || name == "backplane" { return Some(me) }
    crate::plat::helper("backplane-hub")
}

fn find(name: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BACKPLANE_BWRAP").filter(|p| !p.is_empty()) { if name == "bwrap" { return Some(PathBuf::from(p)).filter(|p| p.is_file()) } }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).chain(["/usr/bin", "/bin", "/usr/local/bin"].iter().map(PathBuf::from)).map(|d| d.join(name)).find(|p| p.is_file())
}
/// `until`: when the whole probe must be over. A program gets half of what is left, so one that hangs leaves time for those after it (Landlock, when it is bwrap).
fn out_in(until: Instant, late: &std::cell::Cell<bool>, program: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, program); c.args(args).stdin(std::process::Stdio::null());
    let limit = until.saturating_duration_since(Instant::now()) / 2;
    crate::proc::probe_output_result(c, limit).map_err(|e| {
        if matches!(e, crate::proc::ProbeError::Timeout) { late.set(true) }
        format!("{} did not start or did not finish in {:.0} s", program.display(), limit.as_secs_f64())
    })
}
fn said(o: &std::process::Output) -> String { let e = String::from_utf8_lossy(&o.stderr); let e = e.trim(); if e.is_empty() { format!("it ended with {}", o.status) } else { e.lines().last().unwrap_or("").trim().to_string() } }

/// The first sentence of an error, short enough for a row.
pub fn short_error(e: &str) -> String { let e = e.trim().trim_start_matches("bwrap: "); let e = e.split(". ").next().unwrap_or(e).trim_end_matches('.'); if e.is_empty() { "no reason given".into() } else if e.chars().count() > 140 { format!("{}…", e.chars().take(139).collect::<String>()) } else { e.to_string() } }

/// The probe itself, with `helper` as the program that applies Landlock or starts the restricted child.
pub fn probe_with(helper: Option<PathBuf>) -> Caps { probe_in(helper, find("bwrap"), LIMIT) }
fn probe_in(helper: Option<PathBuf>, bwrap: Option<PathBuf>, limit: Duration) -> Caps {
    let until = Instant::now() + limit; let late = std::cell::Cell::new(false); let out = |p: &Path, a: &[&str]| out_in(until, &late, p, a);
    let mut c = Caps { os: std::env::consts::OS.to_string(), helper, ..Caps::default() };
    match c.os.as_str() {
        "linux" => {
            c.kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()).unwrap_or_default();
            match bwrap {
                None => c.bwrap_error = "bwrap is not installed".into(),
                Some(b) => {
                    c.bwrap_version = out(&b, &["--version"]).ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().trim_start_matches("bubblewrap ").to_string()).unwrap_or_default();
                    let base = ["--die-with-parent", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"];
                    let t = find("true").unwrap_or_else(|| "/bin/true".into()); let t = t.to_string_lossy();
                    match out(&b, &[&base[..], &["--", &*t]].concat()) { Ok(o) if o.status.success() => c.bwrap_works = true, Ok(o) => c.bwrap_error = said(&o), Err(e) => c.bwrap_error = e }
                    if c.bwrap_works { c.bwrap_net = out(&b, &[&base[..], &["--unshare-net", "--", &*t]].concat()).is_ok_and(|o| o.status.success()) }
                    c.bwrap = Some(b);
                }
            }
            match super::linux::abi() {
                Err(e) => c.landlock_error = e,
                Ok(abi) => match &c.helper {
                    None => { c.landlock_abi = abi; c.landlock_error = "Backplane's own hub program was not found beside this one, and it is what applies Landlock".into() }
                    // the kernel has it; does a ruleset really hold a child? (a seccomp filter or a container can refuse the syscalls)
                    Some(h) => { let t = find("true").unwrap_or_else(|| "/bin/true".into());
                        let job = super::exec::Job::Landlock(super::linux::Rules { read_all: true, ..Default::default() }).encode();
                        match out(h, &[super::exec::FLAG, &job, "--", &t.to_string_lossy()]) { Ok(o) if o.status.success() => c.landlock_abi = abi, Ok(o) => c.landlock_error = said(&o), Err(e) => c.landlock_error = e } }
                },
            }
        }
        "macos" => {
            c.kernel = out(Path::new("/usr/bin/sw_vers"), &["-productVersion"]).ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
            let se = Path::new(super::seatbelt::SANDBOX_EXEC);
            if !se.is_file() { c.seatbelt_error = "/usr/bin/sandbox-exec is missing".into() } else {
                match out(se, &["-p", "(version 1)(allow default)(deny file-write* (subpath \"/nonexistent-backplane-probe\"))", "/usr/bin/true"]) { Ok(o) if o.status.success() => c.seatbelt = true, Ok(o) => c.seatbelt_error = said(&o), Err(e) => c.seatbelt_error = e }
            }
        }
        "windows" => match super::win::can_restrict() { Ok(()) => c.win_token = true, Err(e) => c.win_error = e },
        _ => {}
    }
    c.late = late.get(); c
}

/// Why there is no mechanism at all, in one sentence.
pub fn why_none(c: &Caps) -> String {
    match c.os.as_str() {
        "linux" => format!("Bubblewrap: {}. Landlock: {}.", short_error(&c.bwrap_error), short_error(&c.landlock_error)),
        "macos" => format!("sandbox-exec: {}.", short_error(&c.seatbelt_error)),
        "windows" => if c.helper.is_none() { "Backplane's hub program was not found to start the restricted child.".into() } else { format!("{}.", short_error(&c.win_error)) },
        os => format!("Backplane has no sandbox for {os}."),
    }
}

/// One thing the probe looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding { pub name: &'static str, /* "ok", "missing" or "partial" */ pub state: &'static str, pub detail: String, /* what to do about it; empty when nothing is needed */ pub fix: String }

/// What bwrap's own words mean and what to do, for the errors people meet.
fn bwrap_fix(err: &str) -> String {
    let e = err.to_ascii_lowercase();
    if e.contains("not installed") { "Install it: sudo apt install bubblewrap (Debian, Ubuntu), sudo dnf install bubblewrap (Fedora), sudo pacman -S bubblewrap (Arch). Then Check again.".into() }
    else if e.contains("uid map") || e.contains("user namespace") || e.contains("operation not permitted") || e.contains("permission denied") {
        "This system does not let programs make user namespaces. On Ubuntu 24.04 and newer: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0 (or add an AppArmor profile for bwrap). Elsewhere: sudo sysctl -w kernel.unprivileged_userns_clone=1. Then Check again.".into() }
    else { "Run `bwrap --ro-bind / / true` in a terminal to see the error, fix it, then Check again.".into() }
}

pub fn findings(c: &Caps) -> Vec<Finding> {
    let f = |name, state, detail: String, fix: String| Finding { name, state, detail, fix };
    match c.os.as_str() {
        "linux" => {
            let ll_alone = c.mechanism() == Mechanism::Landlock;
            vec![
                if c.bwrap_works { f("Bubblewrap", "ok", format!("bwrap {} at {} made its namespaces.", c.bwrap_version, c.bwrap.as_ref().map(|b| b.display().to_string()).unwrap_or_default()), String::new()) }
                else { f("Bubblewrap", "missing", if c.bwrap.is_some() { format!("bwrap {} is installed but does not work here: {}.", c.bwrap_version, short_error(&c.bwrap_error)) } else { "bwrap is not installed.".into() }, bwrap_fix(&c.bwrap_error)) },
                if !c.bwrap_works { f("Network namespace", "missing", "Needs Bubblewrap.".into(), String::new()) }
                else if c.bwrap_net { f("Network namespace", "ok", "bwrap can start an agent with no network.".into(), String::new()) }
                else { f("Network namespace", "missing", "bwrap could not make a network namespace.".into(), "Network off will not be enforced by Bubblewrap. Check kernel.unprivileged_userns_clone and your container's settings.".into()) },
                if c.landlock_abi >= 1 && c.landlock_error.is_empty() { f("Landlock", if c.landlock_abi >= 4 || !ll_alone { "ok" } else { "partial" }, format!("ABI {} on Linux {}: file rules{}.", c.landlock_abi, c.kernel, if c.landlock_abi >= 4 { " and TCP rules" } else { ", no network rules (those came with ABI 4, Linux 6.7)" }), String::new()) }
                else { f("Landlock", "missing", format!("{}.", short_error(&c.landlock_error)), if c.landlock_error.contains("lsm=") { "Add landlock to the lsm= kernel option (GRUB_CMDLINE_LINUX in /etc/default/grub), update GRUB and restart.".into() } else if c.landlock_error.contains("without Landlock") { "Landlock needs Linux 5.13 or newer built with CONFIG_SECURITY_LANDLOCK. Bubblewrap alone still sandboxes agents.".into() } else { String::new() }) },
            ]
        }
        "macos" => vec![if c.seatbelt { f("Seatbelt", "ok", format!("sandbox-exec applied a profile on macOS {}.", c.kernel), String::new()) } else { f("Seatbelt", "missing", format!("{}.", short_error(&c.seatbelt_error)), "sandbox-exec is part of macOS. If Backplane itself runs inside another sandbox, start it outside it.".into()) }],
        "windows" => vec![
            if c.win_token && c.helper.is_some() { f("Restricted token", "ok", "A Low-integrity restricted token and a Job Object can be made.".into(), String::new()) } else { f("Restricted token", "missing", why_none(c), "Start Backplane as a normal user (not SYSTEM, not inside another restricted program).".into()) },
            f("Read isolation", "missing", "Windows integrity levels stop writes, not reads.".into(), "Strict is not available on Windows. Use Workspace.".into()),
            f("Network off", "missing", "One program's network cannot be closed without administrator rights.".into(), "Network off is not enforced on Windows.".into()),
        ],
        os => vec![f("Sandbox", "missing", format!("Backplane has no sandbox for {os}."), String::new())],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A program and its folder, which is gone when the first is let go.
    #[cfg(target_os = "linux")]
    fn script(name: &str, body: &str) -> (crate::plat::tmp::TempDir, PathBuf) { let d = crate::plat::tmp::dir("sandbox-late"); let p = d.join(name); crate::plat::tmp::exe(&p, format!("#!/bin/sh\n{body}\n")); (d, p) }
    fn keeper() -> Keeper { Keeper { kept: Mutex::new(None), one: Mutex::new(()) } }
    fn late() -> Caps { Caps { late: true, ..Caps::default() } }
    fn good() -> Caps { Caps { bwrap_works: true, ..Caps::default() } }

    /// A bwrap that works but needs longer than the limit, as on a machine that has just started: the second try, with more time, counts.
    #[cfg(target_os = "linux")]
    #[test] fn a_slow_bwrap_is_found_at_the_second_try() {
        let (_d, b) = script("bwrap", "sleep 0.5"); let ask = |ms: u64| probe_in(None, Some(b.clone()), Duration::from_millis(ms));
        let k = keeper(); let c = k.first(|l| ask(if l == LIMIT { 300 } else { 60_000 }));
        assert!(c.bwrap_works && c.bwrap_net && !c.late, "{c:?}"); assert!(k.known().unwrap().bwrap_works);
        // refused, not late: an answer like any other
        let (_d2, b) = script("bwrap", "echo 'bwrap: No permissions' >&2; exit 1"); let no = probe_in(None, Some(b), Duration::from_secs(60));
        assert!(!no.late && no.bwrap_error.contains("No permissions"), "{no:?}");
    }
    /// One that hangs: the whole probe ends in its time, not each program in it, and Landlock behind it is still found.
    #[cfg(target_os = "linux")]
    #[test] fn a_bwrap_that_hangs_takes_the_probes_time_once_and_leaves_landlock() {
        let ((_d, b), (_d2, h)) = (script("bwrap", "exec sleep 60"), script("helper", "exit 0")); let t = Instant::now();
        let c = probe_in(Some(h), Some(b), Duration::from_secs(12)); let took = t.elapsed();
        assert!(c.late && !c.bwrap_works && took < Duration::from_secs(18), "{took:?} {c:?}");
        if super::super::linux::abi().is_ok() { assert!(c.landlock_abi >= 1 && c.landlock_error.is_empty(), "{c:?}") }
    }
    /// A probe that is late each time holds up the first start and no other; it is asked again after a while, behind the kept answer.
    #[test] fn a_probe_that_is_always_late_is_not_asked_at_every_start() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let (k, n) = (keeper(), AtomicUsize::new(0)); let probe = |_: Duration| { n.fetch_add(1, SeqCst); late() };
        for _ in 0..10 { assert!(k.first(probe).late) }
        assert_eq!(n.load(SeqCst), 2, "ten starts, one question: the try and the second try");
        let now = Instant::now(); assert!(!k.due(now) && k.again(now, probe).is_none() && k.due(now + LATE_FOR)); assert_eq!(n.load(SeqCst), 2);
        assert!(k.again(now + LATE_FOR, probe).is_some()); assert_eq!(n.load(SeqCst), 4);
        // Check again asks at once; what it finds stays, also when a later one is late
        assert!(k.ask(|_| good()).bwrap_works && !k.due(now + LATE_FOR * 2)); assert!(k.ask(probe).bwrap_works && k.known().unwrap().bwrap_works);
    }
    #[test] fn all_who_ask_at_once_share_one_probe() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let (k, n, all) = (keeper(), AtomicUsize::new(0), std::sync::Barrier::new(8));
        std::thread::scope(|s| for i in 0..8 { let (k, n, all) = (&k, &n, &all); s.spawn(move || { all.wait();
            let p = |_: Duration| { n.fetch_add(1, SeqCst); std::thread::sleep(Duration::from_millis(300)); good() }; let c = if i % 2 == 0 { k.first(p) } else { k.ask(p) }; assert!(c.bwrap_works) }); });
        assert_eq!(n.load(SeqCst), 1);
    }
    #[test] fn findings_name_what_is_missing_and_how_to_fix_it() {
        let c = Caps { os: "linux".into(), bwrap: Some("/usr/bin/bwrap".into()), bwrap_version: "0.9.0".into(), bwrap_error: "bwrap: setting up uid map: Permission denied".into(), landlock_abi: 3, helper: Some("/x/backplane-hub".into()), kernel: "6.5.0".into(), ..Caps::default() };
        let f = findings(&c);
        assert_eq!((f[0].name, f[0].state), ("Bubblewrap", "missing")); assert!(f[0].detail.contains("setting up uid map: Permission denied") && f[0].fix.contains("apparmor_restrict_unprivileged_userns"), "{:?}", f[0]);
        assert_eq!((f[2].name, f[2].state), ("Landlock", "partial")); assert!(f[2].detail.contains("ABI 3") && f[2].detail.contains("no network rules"));
        let none = Caps { os: "linux".into(), bwrap_error: "bwrap is not installed".into(), landlock_error: "Landlock is in the kernel but not switched on (it is missing from the lsm= boot option)".into(), ..Caps::default() };
        let f = findings(&none); assert!(f[0].fix.contains("apt install bubblewrap") && f[2].fix.contains("lsm="), "{f:?}");
        assert!(why_none(&none).contains("not installed") && why_none(&none).contains("lsm="));
        let ok = Caps { os: "linux".into(), bwrap: Some("/usr/bin/bwrap".into()), bwrap_version: "0.11.1".into(), bwrap_works: true, bwrap_net: true, landlock_abi: 7, helper: Some("/x/backplane-hub".into()), kernel: "7.0.0".into(), ..Caps::default() };
        assert!(findings(&ok).iter().all(|f| f.state == "ok" && f.fix.is_empty()));
        assert!(findings(&Caps { os: "windows".into(), win_token: true, helper: Some("x".into()), ..Caps::default() }).iter().any(|f| f.name == "Read isolation" && f.fix.contains("Workspace")));
        assert_eq!(short_error("bwrap: No permissions to create new namespace, likely because the kernel does not allow non-privileged user namespaces. On e.g. debian this can be enabled with 'sysctl kernel.unprivileged_userns_clone=1'."), "No permissions to create new namespace, likely because the kernel does not allow non-privileged user namespaces");
    }
}
