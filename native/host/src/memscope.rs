//! Memory scopes (Linux): every agent process and every `work_run` command runs in a transient systemd scope of its own in `bpagent.slice`,
//! capped (`MemoryMax`, `BACKPLANE_SCOPE_MEM_MAX`, 40% of RAM by default; the slice holds them all under `BACKPLANE_SLICE_MEM_MAX`, 75%), with
//! `OOMPolicy=continue`: when something an agent started eats memory, the kernel's cgroup OOM killer kills that one process inside its scope, and
//! the agent, its other commands, the hub and every other thread go on. Before this, agents ran in the hub's own scope (OOMPolicy=stop), so the
//! kernel killing one runaway test client made systemd kill the hub and every agent with it (Nov 13 04:42: a 45 GB client). What they start also
//! gets a higher `oom_score_adj` than the hub's, so a machine-wide OOM picks it first. The thread is told when one of its processes is killed.
//!
//! Off when there is no user systemd answering (no `systemd-run`, no user bus, a container or WSL without one), on a copy, in tests, or with
//! `BACKPLANE_NO_SCOPE`: then commands start as before, with one log line. A scope gets only the properties a probe scope here took
//! (`scopeprobe.rs`: a scope takes OOMPolicy from 253 or a late 252 point release, ManagedOOMPreference from 248), and a scoped launch that still fails is
//! started again unscoped, and scopes stay off for the session (`spawn`). macOS has no equivalent (no cgroups; a memory cap per process tree would be a sampler that kills, not done); Windows' is a Job
//! Object memory limit with the same caps (`cap_job`; allocations past it fail, nothing is killed or told). KiCad and the browser helper have
//! scopes of their own (`wrap_helper`).
use std::sync::OnceLock;

/// The slice every scope goes in: `bpagent.slice`, or BACKPLANE_SCOPE_SLICE (a test hub's own, so it never sets the person's slice's cap).
pub fn slice() -> String { std::env::var("BACKPLANE_SCOPE_SLICE").ok().filter(|v| v.ends_with(".slice") && v.len() > 6 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')).unwrap_or_else(|| "bpagent.slice".into()) }
static ON: OnceLock<bool> = OnceLock::new();

/// A scope's cap and the slice's (systemd's syntax: a percentage of RAM or a size).
pub fn scope_max() -> String {
    let o = AGENT_CAP.read().map(|g| g.clone()).unwrap_or_default(); if !o.is_empty() { return o }
    std::env::var("BACKPLANE_SCOPE_MEM_MAX").ok().filter(|v| valid_size(v)).unwrap_or_else(|| "40%".into())
}
/// The person's own cap for a thread's agent and commands (the setting `memory.agent.max`, set by a memory card's Raise limit): over
/// BACKPLANE_SCOPE_MEM_MAX and the 40% default; "" goes back to them. Takes effect for the next process started.
static AGENT_CAP: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());
pub fn set_agent_cap(v: &str) { let v = v.trim(); if v.is_empty() || valid_size(v) { if let Ok(mut g) = AGENT_CAP.write() { *g = v.to_string() } } }
/// The machine's RAM in bytes (Linux: /proc/meminfo; macOS/Windows: OS query).
pub fn total_ram() -> Option<u64> { crate::plat::proc::total_ram() }
/// Dynamic shared slice `(MemoryHigh, MemoryMax)` in bytes for a machine with `total` bytes of RAM:
/// - `MemoryHigh`: 40% of `total` (capped so at least 24 GiB stays free on machines with >= 48 GiB RAM)
///   so the OS, desktop compositor, GPUI, and browser stay responsive under heavy agent/build workloads.
/// - `MemoryMax`: 50% of `total` (likewise leaving at least 24 GiB free on >= 48 GiB machines), and
///   always `>= MemoryHigh`.
pub fn slice_limits_for(total: u64) -> (u64, u64) {
    const GIB: u64 = 1 << 30;
    if total == 0 { return (0, 0) }
    let mut high = total * 40 / 100;
    let mut max = total * 50 / 100;
    if total >= 48 * GIB {
        let cap = total.saturating_sub(24 * GIB);
        high = high.min(cap);
        max = max.min(cap);
    }
    let max = max.max(high);
    (high, max)
}
/// Format a byte limit for systemd in MiB (or bytes below 1 MiB); always accepted by `valid_size`.
fn fmt_bytes(bytes: u64) -> String {
    if bytes >= (1 << 20) { format!("{}M", bytes >> 20) } else { bytes.to_string() }
}
/// Derive a throttling `MemoryHigh` (~85%) from a `MemoryMax` string ("40%" -> "34%", "400M" -> "340M").
pub fn high_from_max(max: &str) -> Option<String> {
    if !valid_size(max) { return None }
    if let Some(p) = max.strip_suffix('%').and_then(|s| s.parse::<u64>().ok()) {
        return Some(format!("{}%", (p.min(100) * 85 / 100).max(1)));
    }
    let b = cap_bytes(max, 0)?;
    if b == 0 { return None }
    Some(fmt_bytes((b * 85 / 100).max(1)))
}
/// Raise limit: the next cap after `cur` (systemd's syntax), never past the slice's (`top`), or None when it is already there. A percentage
/// grows by 15 points, a size by half again (rounded to a whole GB, or MB under 2 GB), so two presses reach the slice's cap from the default.
pub fn raised(cur: &str, top: &str, total: u64) -> Option<String> {
    let (c, t) = (cap_bytes(cur, total)?, cap_bytes(top, total)?);
    if c >= t { return None }
    if cur.ends_with('%') && top.ends_with('%') {
        let (cp, tp): (u64, u64) = (cur.trim_end_matches('%').parse().ok()?, top.trim_end_matches('%').parse().ok()?);
        return Some(format!("{}%", (cp + 15).min(tp)))
    }
    let n = (c + c / 2).min(t);
    Some(if n == t && !top.ends_with('%') { top.to_string() } else if n >= 2 << 30 { format!("{}G", (n + (1 << 29)) >> 30) } else { format!("{}M", n >> 20) })
}
/// A size for people: "38.4 GB", "400 MB".
pub fn human(bytes: u64) -> String { crate::agents::halt_view::human(bytes) }
/// Shared slice hard cap (`MemoryMax`): `BACKPLANE_SLICE_MEM_MAX` if set, else dynamically computed
/// from `total_ram()` at 50% of RAM (leaving >= 24 GiB free on >= 48 GiB machines; fallback `"50%"`).
pub fn slice_max() -> String {
    if let Some(v) = std::env::var("BACKPLANE_SLICE_MEM_MAX").ok().filter(|v| valid_size(v)) { return v }
    match total_ram().filter(|&t| t > 0) {
        Some(t) => fmt_bytes(slice_limits_for(t).1),
        None => "50%".into(),
    }
}
/// Shared slice throttling threshold (`MemoryHigh`): only `BACKPLANE_SLICE_MEM_HIGH` when set; by default none, and `init` clears any
/// left on the slice (`MemoryHigh=infinity`). A `MemoryHigh` on a slice that systemd-oomd watches (`ManagedOOMMemoryPressure=kill`)
/// kills healthy agents: the slice's page cache (git, cargo, copies of repos) pushes it over the threshold, the kernel throttles every
/// task in it, that throttling is memory pressure, and oomd kills whichever scope shows the most of it, a 20-180 MB agent whose death
/// frees nothing, every ~16 s (Dec 13: 268 kills, AGY, Codex and Claude turns, with 33-51 GB free on the host). `MemoryMax`
/// stays the hard cap: at it the kernel reclaims the page cache first and kills (`OOMPolicy=continue`) only the process that is too big.
pub fn slice_high() -> Option<String> { std::env::var("BACKPLANE_SLICE_MEM_HIGH").ok().filter(|v| valid_size(v)) }
/// Shared slice swap cap (`MemorySwapMax`): `BACKPLANE_SLICE_SWAP_MAX` if set, else `"512M"` so agents
/// can never thrash swap and freeze the desktop.
pub fn slice_swap_max() -> String {
    std::env::var("BACKPLANE_SLICE_SWAP_MAX").ok().filter(|v| valid_size(v)).unwrap_or_else(|| "512M".into())
}
/// Per-scope throttling threshold (`MemoryHigh`): only with `BACKPLANE_SCOPE_MEM_HIGH=1`, then 85% of `scope_max()`; by default none,
/// for the same reason as `slice_high` (each scope is watched by oomd too).
fn throttle() -> bool { std::env::var("BACKPLANE_SCOPE_MEM_HIGH").map_or(false, |v| v == "1") }
pub fn scope_high() -> Option<String> { if throttle() { high_from_max(&scope_max()) } else { None } }
/// "40%", "24G", "512M", "1073741824": what MemoryMax takes (never anything that could be another argument).
pub fn valid_size(v: &str) -> bool {
    let d = v.trim_end_matches(['%', 'K', 'M', 'G', 'T']);
    !d.is_empty() && d.len() + 1 >= v.len() && d.chars().all(|c| c.is_ascii_digit())
}

/// Whether scopes are used: decided once, by `init` (false until then), and off for the rest of the session once a scoped launch failed (`give_up`).
pub fn on() -> bool { *ON.get().unwrap_or(&false) && !OFF.load(std::sync::atomic::Ordering::Relaxed) }
static OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The properties this machine's systemd took in a scope (`scopeprobe::probe`): a subset of `WANTED`.
static PROPS: OnceLock<Vec<String>> = OnceLock::new();
/// Every scope's properties but its memory caps, each used only where systemd takes it (a scope's OOMPolicy from 253 or a late 252 point release, ManagedOOM* from 248).
const WANTED: [&str; 4] = ["MemorySwapMax=512M", "OOMPolicy=continue", "ManagedOOMPreference=none", "ManagedOOMMemoryPressure=kill"];
fn wanted() -> Vec<String> {
    let mut v = Vec::with_capacity(WANTED.len() + 2);
    if let Some(h) = scope_high() { v.push(format!("MemoryHigh={h}")); }
    v.push(format!("MemoryMax={}", scope_max()));
    v.extend(WANTED.iter().map(|s| s.to_string()));
    v
}
/// The properties a scope gets here: those the probe found (or every one, before it ran: only tests).
fn props() -> Vec<String> { PROPS.get().cloned().unwrap_or_else(|| WANTED.iter().map(|s| s.to_string()).collect()) }
/// A scoped launch failed for the scope (systemd-run ended before it started the command): every later one starts unscoped, said once.
pub fn give_up(why: &str) {
    if !OFF.swap(true, std::sync::atomic::Ordering::Relaxed) { eprintln!("memscope: a scoped launch failed ({why}): agents and jobs start without scopes for the rest of this session") }
}

/// At the hub's start (blocking: run it off the runtime): probe a scope once, with the properties it should have, then cap the slice.
pub fn init() {
    let live = cfg!(target_os = "linux") && !cfg!(test);
    let w = wanted();
    let s = if !live { None } else if crate::copy::on() { None } else { Some(crate::scopeprobe::probe(&|p| crate::proc::std_cmd(crate::proc::Kind::Local, p), &[format!("--slice={}", slice())], &w)) };
    let on = s.as_ref().map_or(false, |s| s.ok);
    if let Some(s) = &s {
        let _ = PROPS.set(s.props.iter().filter(|p| !p.starts_with("MemoryMax=") && !p.starts_with("MemoryHigh=")).cloned().collect());
    }
    let capped = s.as_ref().map_or(false, |s| s.props.iter().any(|p| p.starts_with("MemoryMax=")));
    let high_capped = s.as_ref().map_or(false, |s| s.props.iter().any(|p| p.starts_with("MemoryHigh=")));
    let no_expand = s.as_ref().map_or(false, |s| s.no_expand);
    if on {
        let (sh, sm, sw) = (slice_high().unwrap_or_else(|| "infinity".into()), slice_max(), slice_swap_max());
        let mut sp = vec!["--user".to_string(), "set-property".into(), "--runtime".into(), slice()];
        // Always set (infinity by default): a runtime MemoryHigh an earlier hub left on the slice would otherwise stay.
        if high_capped || capped { sp.push(format!("MemoryHigh={sh}")); }
        if capped { sp.push(format!("MemoryMax={sm}")); }
        if props().iter().any(|p| p.starts_with("MemorySwapMax=")) { sp.push(format!("MemorySwapMax={sw}")); }
        if props().iter().any(|p| p.starts_with("ManagedOOMMemoryPressure=")) { sp.push("ManagedOOMMemoryPressure=kill".into()); }
        let st = crate::proc::std_cmd(crate::proc::Kind::Local, "systemctl").args(&sp).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        eprintln!("memscope: agents and jobs run in scopes of their own in {} (each high {} / max {}, slice high {} / max {}, swap {}{}; {})",
            slice(), scope_high().unwrap_or_else(|| "none".into()), scope_max(), sh, sm, sw,
            if st.map_or(false, |s| s.success()) { "" } else { "; the slice's cap was not set" }, crate::scopeprobe::describe(s.as_ref().unwrap(), &w));
    } else if live {
        let why = match &s { Some(s) => crate::scopeprobe::describe(s, &w), None => "a copy".into() };
        eprintln!("memscope: off ({why}): agents and jobs start without scopes of their own");
    }
    let _ = CAPPED.set(capped);
    let _ = HIGH_CAPPED.set(high_capped);
    let _ = NO_EXPAND.set(no_expand);
    let _ = ON.set(on);
}
/// Whether a scope can be made here: the probe found it so (and no scoped launch has failed since), or the probe has not run (a command-line
/// use of the hub's code: try it, a failure falls back).
#[cfg(target_os = "linux")]
pub fn usable() -> bool { ON.get().is_none() || on() }
/// Whether this machine's systemd takes `prop` ("ManagedOOMPreference=none") in a scope; true before the probe ran.
#[cfg(target_os = "linux")]
pub fn takes(prop: &str) -> bool {
    let key = prop.split('=').next().unwrap_or(prop);
    if key == "MemoryMax" { return capped() }
    if key == "MemoryHigh" { return high_capped() }
    PROPS.get().map_or(true, |v| v.iter().any(|p| p.split('=').next() == Some(key)))
}
/// Whether systemd took MemoryMax / MemoryHigh in a scope here (else scopes go on, uncapped).
static CAPPED: OnceLock<bool> = OnceLock::new();
static HIGH_CAPPED: OnceLock<bool> = OnceLock::new();
/// Whether `systemd-run` accepts `--expand-environment=no` here (systemd >= 254).
static NO_EXPAND: OnceLock<bool> = OnceLock::new();
fn capped() -> bool { *CAPPED.get().unwrap_or(&true) }
fn high_capped() -> bool { *HIGH_CAPPED.get().unwrap_or(&true) }
/// Whether `systemd-run` here accepts `--expand-environment=no` (from `init()`, or lazily probed via `--version` if `init()` did not run).
pub fn no_expand() -> bool {
    *NO_EXPAND.get_or_init(|| {
        if !cfg!(target_os = "linux") { return false }
        let prog = crate::scopeprobe::program();
        crate::proc::std_cmd(crate::proc::Kind::Local, &prog)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| crate::scopeprobe::supports_no_expand(crate::scopeprobe::parse_version(&String::from_utf8_lossy(&o.stdout))))
            .unwrap_or(false)
    })
}

/// Where a scoped launch's systemd-run would have said why it failed: its stderr pipe (read, and put back when it was not that), the file its
/// stderr went to (a job's output), or nowhere (`Assume`: a long-lived helper ending at once with systemd-run's exit code 1 is taken as one).
pub enum Evidence<'a> { Stderr, File(&'a std::path::Path), Assume }
/// Starts `make(wrap)`: in a scope when `wrap` is Some, and when systemd-run ended before it started the command saying it could not make the
/// scope (an unknown property, the user manager gone: `scopeprobe::scope_failure`), the same launch again unscoped, once, and scopes off for
/// the session (`give_up`). A command that ran and ended at once is never started twice. `make` builds the whole command each time (fresh
/// pipes). Blocks until the scope is made (a few ms; at most 3 s).
pub fn spawn(wrap: Option<Vec<String>>, ev: Evidence, mut make: impl FnMut(Option<Vec<String>>) -> tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    let scoped = wrap.is_some();
    let mut child = make(wrap).spawn()?;
    if !scoped { return Ok(child) }
    let pid = child.id().unwrap_or(0);
    let mut code = None;
    let went = crate::scopeprobe::wait_exec(pid, || match child.try_wait() { Ok(Some(s)) => { code = s.code(); true } Ok(None) => false, Err(_) => true }, std::time::Duration::from_secs(3));
    if went != crate::scopeprobe::Launch::Failed || code != Some(1) { return Ok(child) }
    let said = match ev {
        Evidence::Stderr => match child.stderr.take() { Some(e) => { let (b, back) = take_back(e); child.stderr = back; String::from_utf8_lossy(&b).into_owned() } None => String::new() },
        Evidence::File(p) => std::fs::read_to_string(p).unwrap_or_default(),
        Evidence::Assume => "Failed to start transient scope (systemd-run exited 1)".into(),
    };
    if !crate::scopeprobe::scope_failure(&said) { return Ok(child) }
    give_up(said.lines().find(|l| crate::scopeprobe::scope_failure(l)).unwrap_or("systemd-run exited 1").trim());
    make(None).spawn()
}
/// Elsewhere (macOS and Windows: no systemd scopes, so no systemd-run to read) the stderr is handed back untouched. `init` turns scopes on
/// only on Linux, so `spawn` returns before it reads any evidence there; even if it got here, nothing is read and nothing waits.
#[cfg(not(target_os = "linux"))]
fn take_back(e: tokio::process::ChildStderr) -> (Vec<u8>, Option<tokio::process::ChildStderr>) { (Vec::new(), Some(e)) }
/// What an exited child wrote to its stderr pipe, and a pipe that gives the same bytes again to whoever reads it next.
#[cfg(target_os = "linux")]
fn take_back(e: tokio::process::ChildStderr) -> (Vec<u8>, Option<tokio::process::ChildStderr>) {
    use std::io::{Read, Write};
    let Ok(fd) = e.into_owned_fd() else { return (vec![], None) };
    let mut f = std::fs::File::from(fd); let mut b = Vec::new(); let mut buf = [0u8; 8192];
    loop { match f.read(&mut buf) { Ok(0) => break, Ok(n) => b.extend_from_slice(&buf[..n]), Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue, Err(_) => break } } // non-blocking: what is there
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 { return (b, None) }
    use std::os::fd::FromRawFd;
    let (r, mut w) = unsafe { (std::os::fd::OwnedFd::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) };
    let bytes = b.clone(); std::thread::spawn(move || { let _ = w.write_all(&bytes); });
    let back = tokio::process::ChildStderr::from_std(std::process::ChildStderr::from(r)).ok();
    (b, back)
}

/// systemd-run's arguments that start what follows them in a new scope (`what`: "agent" or "work", in its unit's name), or None when scopes are off.
pub fn wrap(what: &str) -> Option<Vec<String>> {
    if !on() { return None }
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let max = capped().then(scope_max);
    let high = if throttle() && high_capped() { max.as_deref().and_then(high_from_max) } else { None };
    Some(args_with_opts(what, std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed), high.as_deref(), max.as_deref(), &slice(), &props(), no_expand()))
}
/// The hub's own long-lived helpers, each in a scope of its own outside the hub's (a kill there never stops the hub, and never takes the hub's
/// other children with it): the embedded KiCad (`kicad`: in bpkicad.slice, BACKPLANE_KICAD_MEM_MAX, 12G by default: lane A's real boards peak at
/// 4.1-4.5 GB per KiCad, so about 2.7 times that) and the browser helper (`browser`: in bpagent.slice, BACKPLANE_BROWSER_MEM_MAX, 8G).
pub fn wrap_helper(what: &str) -> Option<Vec<String>> {
    if !on() { return None }
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (slice, max) = helper_cap(what);
    let high = if throttle() && high_capped() && capped() { high_from_max(&max) } else { None };
    Some(args_with_opts(what, std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed), high.as_deref(), capped().then_some(max.as_str()), &slice, &props(), no_expand()))
}
pub fn helper_cap(what: &str) -> (String, String) {
    let env = |k: &str, d: &str| std::env::var(k).ok().filter(|v| valid_size(v)).unwrap_or_else(|| d.into());
    match what { "kicad" => ("bpkicad.slice".into(), env("BACKPLANE_KICAD_MEM_MAX", "12G")), _ => (slice(), env("BACKPLANE_BROWSER_MEM_MAX", "8G")) }
}
/// Windows: the same caps as a Job Object memory limit (bytes), from systemd's syntax and the machine's RAM: "40%" of 64 GiB, "12G", "512M".
pub fn cap_bytes(size: &str, total: u64) -> Option<u64> {
    if !valid_size(size) { return None }
    let (n, unit) = size.split_at(size.len() - size.chars().last().map_or(0, |c| if c.is_ascii_digit() { 0 } else { 1 }));
    let n: u64 = n.parse().ok()?;
    Some(match unit { "%" => ((total as u128 * n.min(100) as u128) / 100) as u64, "K" => n << 10, "M" => n << 20, "G" => n << 30, "T" => n << 40, _ => n })
}
/// The cap for an agent or job ("agent", "work") or a helper ("kicad", "browser"), in bytes for a machine with `total` bytes of RAM.
#[cfg(windows)]
pub fn cap_for(what: &str, total: u64) -> Option<u64> {
    let size = match what { "kicad" | "browser" => helper_cap(what).1, _ => scope_max() };
    cap_bytes(&size, total)
}
/// Windows: what an agent, its job or a helper started is held to its cap by its Job Object (JOB_OBJECT_LIMIT_JOB_MEMORY): past it, the job's
/// allocations fail, so the runaway fails alone (Windows does not kill on a job's memory limit; the process usually ends on its failed allocation)
/// and the hub and the other agents go on. Off with BACKPLANE_NO_SCOPE.
pub fn cap_job(pid: u32, what: &str) {
    #[cfg(windows)] {
        if pid == 0 || std::env::var_os("BACKPLANE_NO_SCOPE").is_some() || crate::copy::on() { return }
        if let Some(b) = crate::plat::proc::total_ram().and_then(|t| cap_for(what, t)) { crate::plat::proc::cap_job_memory(pid, b) }
    }
    #[cfg(not(windows))] { let _ = (pid, what); }
}
/// A helper's scope logged when the kernel kills a process in it for memory (the hub log; the KiCad pane's own "KiCad closed" handling follows).
pub fn watch_helper(pid: u32, what: &'static str) { watch_as(pid, Some(what), move |w| eprintln!("memscope: {w}")) }
/// systemd-run's arguments for a scope with every property (a current systemd).
#[cfg(test)]
pub fn args(what: &str, hub: u32, n: u64, max: &str, slice: &str) -> Vec<String> {
    let high = if throttle() { high_from_max(max) } else { None };
    args_with_high(what, hub, n, high.as_deref(), Some(max), slice, &WANTED.map(String::from))
}
/// ... with only `props` (those this systemd takes) and the cap `max` when it takes MemoryMax.
#[cfg(all(test, unix))]
pub fn args_with(what: &str, hub: u32, n: u64, max: Option<&str>, slice: &str, props: &[String]) -> Vec<String> {
    args_with_high(what, hub, n, None, max, slice, props)
}
/// ... with optional `MemoryHigh` (`high`), optional `MemoryMax` (`max`), and `props`.
#[cfg(test)]
pub fn args_with_high(what: &str, hub: u32, n: u64, high: Option<&str>, max: Option<&str>, slice: &str, props: &[String]) -> Vec<String> {
    args_with_opts(what, hub, n, high, max, slice, props, false)
}
/// ... plus optional `--expand-environment=no` (`no_expand`, systemd >= 254).
pub fn args_with_opts(what: &str, hub: u32, n: u64, high: Option<&str>, max: Option<&str>, slice: &str, props: &[String], no_expand: bool) -> Vec<String> {
    let mut a = crate::scopeprobe::scope_base_args(no_expand);
    a.push(format!("--slice={slice}")); a.push(format!("--unit=bp-{what}-{hub}-{n}"));
    if let Some(h) = high { a.push("-p".into()); a.push(format!("MemoryHigh={h}")); }
    if let Some(m) = max { a.push("-p".into()); a.push(format!("MemoryMax={m}")); }
    a.extend(crate::scopeprobe::p_args(props)); a.push("--".into()); a
}

/// What runs in a scope gets the hub's own `oom_score_adj` plus 300 (at most 1000): a machine-wide OOM takes it before the hub or the window.
/// Raising it needs no privilege. Linux only.
pub fn raise_oom(c: &mut tokio::process::Command) {
    #[cfg(target_os = "linux")] {
        let own: i32 = std::fs::read_to_string("/proc/self/oom_score_adj").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        let v = format!("{}\0", (own + 300).min(1000)); let path = b"/proc/self/oom_score_adj\0";
        unsafe { c.pre_exec(move || {
            let fd = libc::open(path.as_ptr() as *const libc::c_char, libc::O_WRONLY);
            if fd >= 0 { let b = v.as_bytes(); let _ = libc::write(fd, b.as_ptr() as *const libc::c_void, b.len() - 1); libc::close(fd); }
            Ok(())
        }); }
    }
    #[cfg(not(target_os = "linux"))] { let _ = c; }
}

/// What a killed process was: its name, pid and size at the last look.
#[derive(Clone, Debug, PartialEq)]
pub struct Big { pub name: String, pub pid: u32, pub mb: u64 }
/// Why the kernel killed it: the scope's own cap (`MemoryMax`), the cap every agent shares (the slice's), or the whole machine out of memory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why { Cap, #[cfg_attr(not(target_os = "linux"), allow(dead_code))] Shared, #[cfg_attr(not(target_os = "linux"), allow(dead_code))] Machine }
impl Why {
    /// Why in the words of a sentence about what was killed, but for a cap: whose it was is the caller's to say. None: the cap.
    pub fn say(self) -> Option<&'static str> { match self { Why::Cap => None, Why::Shared => Some("and the agents together reached the memory limit they share"), Why::Machine => Some("when the computer ran out of memory") } }
    pub fn key(self) -> &'static str { match self { Why::Cap => "cap", Why::Shared => "shared", Why::Machine => "machine" } }
}
/// A kill seen in a watched scope: the process (the largest at the last look), the scope's cap ("400 MB"; its bytes), why, and whether the
/// watched process itself died (`whole`: the agent, not something it started).
#[derive(Clone, Debug, PartialEq)]
pub struct Kill { pub big: Option<Big>, pub cap: String, pub cap_bytes: u64, pub why: Why, pub whole: bool }
impl Kill { pub fn told(&self) -> String { told_as(None, self.big.as_ref(), self.why, &self.cap) } }
/// The kills of watched processes that died themselves, by pid, until the process's end asks (`kill_of`).
static KILLS: std::sync::Mutex<Vec<(u32, Kill)>> = std::sync::Mutex::new(Vec::new());
pub fn note_kill(pid: u32, k: Kill) { if let Ok(mut v) = KILLS.lock() { v.retain(|(p, _)| *p != pid); v.push((pid, k)); let n = v.len(); if n > 64 { v.drain(..n - 64); } } }
/// The kill that ended `pid`, taken (once).
pub fn kill_of(pid: u32) -> Option<Kill> { let mut v = KILLS.lock().ok()?; let i = v.iter().position(|(p, _)| *p == pid)?; Some(v.remove(i).1) }
/// `oom N` from memory.events: how often the cgroup's own limit was hit (not `oom_kill`, which counts a kill of any OOM).
#[cfg(target_os = "linux")]
pub fn ooms(events: &str) -> Option<u64> { events.lines().find_map(|l| l.strip_prefix("oom ")).and_then(|n| n.trim().parse().ok()) }
/// Why, from the scope's and the slice's `oom` counts before and after.
#[cfg(target_os = "linux")]
pub fn why(scope: (u64, u64), slice: (u64, u64)) -> Why { if scope.1 > scope.0 { Why::Cap } else if slice.1 > slice.0 { Why::Shared } else { Why::Machine } }
/// The words for the thread: what was killed, the limit that was reached, and that nothing else was. `helper`: one of the hub's own ("KiCad",
/// "the browser helper"), said as such.
pub fn told_as(helper: Option<&str>, big: Option<&Big>, why: Why, cap: &str) -> String {
    let what = match big { Some(b) => format!("{} (pid {}, about {} MB)", b.name, b.pid, b.mb), None => "a process".into() };
    // full was what the agents share, or the computer: this one was picked, and the cap of its own was not what it reached
    if let Some(why) = why.say() {
        let size = big.map_or(" was running".into(), |b| format!(" was using about {}", human(b.mb << 20))); let what = match big { Some(b) => format!("{} (pid {})", b.name, b.pid), None => "a process".into() };
        return match helper {
            Some(h) => format!("{h} killed for memory: {what}{size} {why}, and the kernel killed it. The hub goes on."),
            None => format!("Killed for memory: {what}, started by this thread,{size} {why}, and the kernel killed it. This thread's agent and the hub go on. \
                             Other work held part of that memory: run it again when less runs beside it, or so that it takes less."),
        }
    }
    if let Some(h) = helper { return format!("{h} killed for memory: {what} reached {h}'s memory cap ({cap}) and the kernel killed it. Only {h} was killed: the hub and every thread go on.") }
    format!("Killed for memory: {what}, started by this thread, reached the memory cap of this thread's commands ({cap}) and the kernel killed it. \
             Only that process was killed: this thread's agent, the hub and other threads go on. Look for a leak or an unbounded queue in it before running it again.")
}
/// `oom_kill N` from a cgroup's memory.events.
#[cfg(target_os = "linux")]
pub fn kills(events: &str) -> Option<u64> { events.lines().find_map(|l| l.strip_prefix("oom_kill ")).and_then(|n| n.trim().parse().ok()) }

/// How many processes the kernel has killed for memory in this process's own cgroup, where what it starts without a scope runs. None: not known here.
pub fn own_kills() -> Option<u64> {
    #[cfg(target_os = "linux")] {
        let cg = std::fs::read_to_string("/proc/self/cgroup").ok()?; let own = cg.lines().find_map(|l| l.strip_prefix("0::/"))?;
        return kills(&std::fs::read_to_string(std::path::Path::new("/sys/fs/cgroup").join(own).join("memory.events")).ok()?)
    }
    #[cfg(not(target_os = "linux"))] None
}

/// The slice's cgroup folder, known once the first scope in it was found (`watch_k`).
static SLICE_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
/// How full the slice every agent shares is, in percent of its cap, counting only what the kernel cannot drop: page cache and reclaimable
/// kernel memory are left out (they fill any slice up to its cap on a busy machine, so `memory.current` says nothing). None without scopes or a cap. Read at most every 5 s.
pub fn slice_load() -> Option<u64> {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, Option<u64>)>> = std::sync::Mutex::new(None);
    let dir = SLICE_DIR.get()?;
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = *g { if at.elapsed() < std::time::Duration::from_secs(5) { return v } }
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let v = load_of(&read("memory.stat"), &read("memory.max"));
    *g = Some((std::time::Instant::now(), v)); v
}
/// The slice now, not cached: (`full avg10` of its memory pressure, percent of its cap held). It holds nothing when its folder is not there (no agent
/// or job since the machine's start, or all are gone). None without scopes, a cap, or a user systemd to look under.
#[cfg_attr(test, allow(dead_code))] // tests say it themselves (`Agents::room`)
pub fn slice_now() -> Option<(f64, u64)> {
    if !on() { return None }
    let dir = SLICE_DIR.get().cloned().or_else(slice_path)?; if !dir.is_dir() { return Some((0.0, 0)) }
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    Some((full_of(&read("memory.pressure"))?, load_of(&read("memory.stat"), &read("memory.max"))?))
}
/// `full avg10` of a pressure file (Linux PSI).
pub fn full_of(p: &str) -> Option<f64> { p.lines().find_map(|l| l.strip_prefix("full avg10="))?.split(' ').next()?.parse().ok() }
/// Where the slice's folder is or will be, for a hub that has started no scope yet: under this person's systemd, "a-b.slice" in "a.slice".
fn slice_path() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")] {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata("/proc/self").ok()?.uid();
        let base = std::path::PathBuf::from(format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service")); if !base.is_dir() { return None }
        let s = slice(); let stem = s.strip_suffix(".slice")?;
        return Some(stem.match_indices('-').map(|(i, _)| &stem[..i]).chain([stem]).fold(base, |p, x| p.join(format!("{x}.slice"))))
    }
    #[cfg(not(target_os = "linux"))] None
}
/// `slice_load` from the cgroup's files. No cap ("max") or an unreadable file: None.
pub fn load_of(stat: &str, max: &str) -> Option<u64> {
    let max: u64 = max.trim().parse().ok().filter(|m| *m > 0)?;
    let of = |k: &str| stat.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(' ')).and_then(|n| n.trim().parse::<u64>().ok());
    // shmem (a tmpfs /tmp) is counted in `file` but only swap could take it back
    let held = of("anon")? + of("shmem").unwrap_or(0) + of("slab_unreclaimable").unwrap_or(0);
    Some(held.saturating_mul(100) / max)
}

/// Watches the scope `pid` runs in: each time the kernel kills a process there for memory, `tell` gets the words (`told`). Ends with the scope.
pub fn watch(pid: u32, tell: impl Fn(Kill) + Send + 'static) { watch_k(pid, tell) }
fn watch_as(pid: u32, helper: Option<&'static str>, tell: impl Fn(String) + Send + 'static) { watch_k(pid, move |k| tell(told_as(helper, k.big.as_ref(), k.why, &k.cap))) }
fn watch_k(pid: u32, tell: impl Fn(Kill) + Send + 'static) {
    if !on() || pid == 0 { return }
    // a scope this hub made (bp-<what>-<hub pid>-<n>): until systemd-run has moved itself, the process is still in its parent's cgroup, which
    // may be another hub's scope (a test hub started from an agent's job)
    let me = format!("-{}-", std::process::id());
    tokio::spawn(async move {
        let mut dir = None;
        for _ in 0..250 { // systemd-run moves itself into the scope before it starts the command
            if let Ok(cg) = std::fs::read_to_string(format!("/proc/{pid}/cgroup")) { if let Some(p) = cg.lines().find_map(|l| l.strip_prefix("0::")).filter(|p| p.rsplit('/').next().map_or(false, |s| s.starts_with("bp-") && s.ends_with(".scope") && s.contains(&me))) { dir = Some(std::path::PathBuf::from(format!("/sys/fs/cgroup{}", p.trim()))); break } }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let dbg = std::env::var_os("BACKPLANE_MEMSCOPE_DEBUG").is_some();
        let Some(dir) = dir else { if dbg { eprintln!("memscope: pid {pid}: no scope found") } return };
        if dbg { eprintln!("memscope: pid {pid} in {}", dir.display()) }
        if in_agent_slice(&dir) { let _ = SLICE_DIR.set(dir.parent().map(|p| p.to_path_buf()).unwrap_or_default()); }
        #[cfg(target_os = "linux")] {
            let told = std::sync::Arc::default();
            loop {
                let mut said = crate::memwatch::add(dir.clone(), pid, &told); while let Some(k) = said.recv().await { tell(k) }
                if !crate::memwatch::live(&dir) { break }
                eprintln!("memscope: pid {pid}: its memory watch ended before it did: started again"); tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
        #[cfg(not(target_os = "linux"))] { let _ = (dir, tell); } // never here: no scopes (`on`)
    });
}
/// Whether a scope is in the agents' slice (KiCad's own scope is in another: `wrap_helper`).
fn in_agent_slice(scope: &std::path::Path) -> bool { scope.parent().and_then(|p| p.file_name()).is_some_and(|n| n.to_string_lossy() == slice()) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_pressure_is_the_full_line_of_the_last_ten_seconds() {
        assert_eq!(full_of("some avg10=71.20 avg60=40.00 avg300=9.00 total=12\nfull avg10=63.52 avg60=31.00 avg300=7.10 total=9\n"), Some(63.52));
        assert_eq!(full_of("some avg10=71.20 avg60=40.00 avg300=9.00 total=12\n"), None);
        assert_eq!(full_of(""), None);
    }
    #[test] fn the_slice_load_counts_only_what_the_kernel_cannot_drop() {
        // bpagent.slice on Dec 24, both times at its cap by memory.current: once really filling up, once mostly page cache
        let stat = "anon 17154703360\nfile 10552868864\nshmem 5343543296\nactive_file 209715200\nslab_reclaimable 3784310784\nslab_unreclaimable 158334976\nslab 3942645760\n";
        assert_eq!(load_of(stat, "31906070528\n"), Some(71));
        assert_eq!(load_of("anon 10000\nfile 20000\nshmem 4000\nactive_file 15000\nslab_unreclaimable 800\n", "30428"), Some(48));
        assert_eq!(load_of(stat, "max"), None, "no cap, no load");
        assert_eq!(load_of("", "31906070528"), None);
    }
    #[test] fn the_limit_that_was_reached_is_the_one_named() {
        let k = |why, big: bool| Kill { big: big.then(|| Big { name: "cc1plus".into(), pid: 7, mb: 512 }), cap: "819 MB".into(), cap_bytes: 819 << 20, why, whole: false };
        let cap = k(Why::Cap, true).told(); assert!(cap.contains("cc1plus (pid 7, about 512 MB)") && cap.contains("reached the memory cap of this thread's commands (819 MB)"), "{cap}");
        for (why, say) in [(Why::Shared, "and the agents together reached the memory limit they share"), (Why::Machine, "when the computer ran out of memory")] {
            let t = k(why, true).told(); assert!(t.starts_with(&format!("Killed for memory: cc1plus (pid 7), started by this thread, was using about 512 MB {say}, and the kernel killed it.")), "{t}"); assert!(!t.contains("819"), "{t}");
            let t = k(why, false).told(); assert!(t.contains(&format!("a process, started by this thread, was running {say}, ")), "{t}");
            // the card of an agent that was killed itself says the same
            let c = crate::agents::halt::memory_say("claude", Some(&k(why, true))); assert!(c.contains(&format!("cc1plus was using about 512 MB {say}.")), "{c}");
            let t = told_as(Some("KiCad"), k(why, true).big.as_ref(), why, "12G"); assert!(t.starts_with("KiCad killed for memory: ") && t.contains(say) && !t.contains("12G"), "{t}");
        }
    }
    #[test] fn a_scope_is_capped_and_outlives_a_kill_inside_it() {
        let a = args("work", 7, 3, "40%", "bpagent.slice");
        assert_eq!(a.last().map(String::as_str), Some("--"), "the command follows");
        for want in [
            "--scope", "--collect", "--slice=bpagent.slice", "--unit=bp-work-7-3",
            "MemoryMax=40%", "MemorySwapMax=512M",
            "OOMPolicy=continue", "ManagedOOMPreference=none", "ManagedOOMMemoryPressure=kill",
        ] {
            assert!(a.iter().any(|x| x == want), "{want} in {a:?}");
        }
        // No MemoryHigh throttle under oomd's pressure watch by default: page cache over it throttles every task and oomd kills a bystander.
        if std::env::var_os("BACKPLANE_SCOPE_MEM_HIGH").is_none() {
            assert!(!a.iter().any(|x| x.starts_with("MemoryHigh=")), "no MemoryHigh in {a:?}");
            assert_eq!(scope_high(), None);
        }
        if std::env::var_os("BACKPLANE_SLICE_MEM_HIGH").is_none() { assert_eq!(slice_high(), None); }
        let ne = args_with_opts("work", 7, 3, None, Some("40%"), "bpagent.slice", &[], true);
        let pos_ne = ne.iter().position(|x| x == "--expand-environment=no").expect("--expand-environment=no present");
        let pos_dd = ne.iter().position(|x| x == "--").expect("-- present");
        assert!(pos_ne < pos_dd, "--expand-environment=no must precede --: {ne:?}");
        assert!(!args_with_opts("work", 7, 3, None, Some("40%"), "bpagent.slice", &[], false).iter().any(|x| x == "--expand-environment=no"));
    }
    /// A scope systemd would not make (an older systemd's "Unknown assignment: OOMPolicy=continue"): the same launch again unscoped, and the
    /// command runs; one that systemd made runs scoped.
    #[cfg(target_os = "linux")]
    #[tokio::test] async fn a_launch_whose_scope_fails_runs_unscoped() {
        let (_d, f) = super::probe_tests::fake("memscope", 249, &["OOMPolicy"], false); // Ubuntu 22.04's answer (#1312)
        let tries = std::sync::Arc::new(std::sync::Mutex::new(Vec::<bool>::new()));
        let run = |wrap: Option<Vec<String>>| {
            let t = tries.clone(); let f = f.clone();
            let child = spawn(wrap, Evidence::Stderr, move |w: Option<Vec<String>>| {
                t.lock().unwrap().push(w.is_some());
                let mut c = match w { Some(w) => { let mut c = tokio::process::Command::new(&f); c.args(w).arg("sh"); c } None => tokio::process::Command::new("sh") };
                c.args(["-c", "echo ran"]).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()); c
            }).unwrap();
            child
        };
        let o = run(Some(args("agent", 1, 0, "40%", "t.slice"))).wait_with_output().await.unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "ran"); assert!(o.status.success());
        assert_eq!(*tries.lock().unwrap(), vec![true, false], "scoped, then unscoped once");
        assert!(OFF.load(std::sync::atomic::Ordering::Relaxed), "scopes off for the session");
        tries.lock().unwrap().clear();
        let o = run(Some(args_with("agent", 1, 1, Some("40%"), "t.slice", &["MemorySwapMax=1G".into()]))).wait_with_output().await.unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "ran"); assert_eq!(*tries.lock().unwrap(), vec![true], "a scope it takes: no retry");
        // a command that fails at once by itself (exit 1, its own words) is never run twice, and its stderr is still there for the caller
        tries.lock().unwrap().clear();
        let ff = f.clone(); let t = tries.clone();
        let o = spawn(Some(args_with("agent", 1, 2, None, "t.slice", &[])), Evidence::Stderr, move |w| { t.lock().unwrap().push(w.is_some());
            let mut c = match w { Some(w) => { let mut c = tokio::process::Command::new(&ff); c.args(w).arg("sh"); c } None => tokio::process::Command::new("sh") };
            c.args(["-c", "echo not logged in >&2; exit 1"]).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()); c }).unwrap().wait_with_output().await.unwrap();
        assert_eq!(*tries.lock().unwrap(), vec![true], "run once"); assert_eq!(o.status.code(), Some(1)); assert_eq!(String::from_utf8_lossy(&o.stderr).trim(), "not logged in");
        let a = args_with("work", 7, 3, None, "s.slice", &["MemorySwapMax=1G".into()]);
        assert!(!a.iter().any(|x| x.starts_with("MemoryMax") || x.starts_with("OOMPolicy")) && a.iter().any(|x| x == "MemorySwapMax=1G"), "{a:?}");
    }
}

#[cfg(all(test, target_os = "linux"))]
pub mod probe_tests {
    use crate::scopeprobe::*;
    use std::process::Command;
    /// A stand-in systemd-run: `version` for --version, rejecting every property in `rejects` the way systemd does ("Unknown assignment"),
    /// else running what follows `--`; `no_manager`: one that cannot make any scope (no user manager). Each call's arguments are appended
    /// to `<its path>.calls` (`scopes_made`).
    /// (its folder, removed when dropped; the stand-in's path)
    pub fn fake(name: &str, version: u32, rejects: &[&str], no_manager: bool) -> (crate::plat::tmp::TempDir, std::path::PathBuf) {
        let d = crate::plat::tmp::dir(&format!("scopeprobe-{name}"));
        let p = d.join("systemd-run");
        let rej: String = rejects.iter().map(|r| format!("{r}=*) echo \"Unknown assignment: $a\" >&2; exit 1;; ")).collect();
        let body = format!("#!/bin/sh\necho \"$*\" >> \"$0.calls\"\ncase \"$1\" in --version) echo \"systemd {version} (test)\"; echo +PAM; exit 0;; esac\n{}for a; do case \"$a\" in {rej}esac; done\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"\n",
            if no_manager { "echo 'Failed to create bus connection: No such file or directory' >&2; exit 1\n" } else { "" });
        crate::plat::tmp::exe(&p, body);
        (d, p)
    }
    fn w(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }
    /// The scopes a stand-in was asked to make (each call's arguments, `--version` left out).
    fn scopes_made(f: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(f.with_extension("calls")).unwrap_or_default().lines().filter(|l| !l.starts_with("--version")).map(String::from).collect()
    }
    /// #1312: systemd 249 (Ubuntu 22.04) refuses OOMPolicy for a scope, 253 takes it, and 252 takes it in some point releases only. Each gets
    /// a scope with what it takes, 249 without ever being asked for OOMPolicy, and a systemd that refuses one anyway ("Unknown assignment"
    /// where its version says it should not) is asked again without it. A current one is probed once.
    #[test] fn each_systemd_version_gets_a_scope_with_what_it_takes() {
        let want = w(&["MemoryMax=40%", "MemorySwapMax=1G", "OOMPolicy=continue", "ManagedOOMPreference=none"]);
        let no_oom = w(&["MemoryMax=40%", "MemorySwapMax=1G", "ManagedOOMPreference=none"]);
        let probe = |name: &str, v: u32, rejects: &[&str]| { let (d, f) = fake(name, v, rejects, false); let s = probe_in(&|p| Command::new(p), f.to_str().unwrap(), true, &[], &want); (s, scopes_made(&f), d) };

        let (s, made, _d) = probe("v249", 249, &["OOMPolicy"]);
        assert!(s.ok, "{s:?}"); assert!(!s.no_expand); assert_eq!(s.props, no_oom); assert_eq!(made.len(), 1, "one probe scope: {made:?}");
        assert!(!made.iter().any(|m| m.contains("OOMPolicy") || m.contains("--expand-environment")), "249 is never asked for OOMPolicy or --expand-environment: {made:?}");
        assert_eq!(describe(&s, &want), "systemd 249; without OOMPolicy=continue (not supported here)");

        let (s, made, _d) = probe("v252-0", 252, &["OOMPolicy"]); // 252.0: refuses it, so the retry leaves it out
        assert!(s.ok); assert!(!s.no_expand); assert_eq!(s.props, no_oom); assert!(made[0].contains("OOMPolicy=continue"), "{made:?}");
        assert!(!made[1].contains("-p "), "then the scope alone: {made:?}");
        assert_eq!(made.len(), 6, "all four at once, the scope alone, then each of the four alone: {made:?}");

        let (s, made, _d) = probe("v252-39", 252, &[]); // Debian 12's 252.39 takes it
        assert!(!s.no_expand); assert_eq!(s.props, want); assert_eq!(made.len(), 1);

        let (s, made, _d) = probe("v253", 253, &[]);
        assert!(s.ok); assert!(!s.no_expand); assert_eq!(s.props, want); assert_eq!(made.len(), 1);
        assert!(!made[0].contains("--expand-environment"), "253 does not take --expand-environment=no: {made:?}");

        for v in [254, 255, 259] {
            let (s, made, _d) = probe(&format!("v{v}"), v, &[]);
            assert!(s.ok); assert!(s.no_expand, "systemd {v} takes --expand-environment=no"); assert_eq!(s.props, want, "systemd {v}"); assert_eq!(made.len(), 1, "systemd {v}: one probe scope");
            assert!(made[0].contains("--expand-environment=no"), "systemd {v}: {made:?}");
            assert_eq!(describe(&s, &want), format!("systemd {v}"));
        }
        let (s, _, _d) = probe("v253-odd", 253, &["OOMPolicy"]); // a build that refuses it anyway: the probe, not the version, decides
        assert!(s.ok); assert!(!s.no_expand); assert_eq!(s.props, no_oom);

        // A build whose version is 254..257 (or unknown) that rejects --expand-environment=no falls back cleanly without it,
        // and describe() reports the missing flag.
        for (name, ver_line) in [("v254-no-flag", "systemd 254 (test)"), ("unknown-no-flag", "custom-init 1.0")] {
            let d = crate::plat::tmp::dir(&format!("scopeprobe-{name}"));
            let p = d.join("systemd-run");
            let body = format!("#!/bin/sh\ncase \"$1\" in --version) echo \"{ver_line}\"; exit 0;; esac\nfor a; do case \"$a\" in --expand-environment=*) echo \"systemd-run: unrecognized option '$a'\" >&2; exit 1;; esac; done\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"\n");
            crate::plat::tmp::exe(&p, body);
            let s = probe_in(&|prog| Command::new(prog), p.to_str().unwrap(), true, &[], &want);
            assert!(s.ok, "{name}: {s:?}");
            assert!(!s.no_expand, "{name}: should fall back to no_expand=false");
            assert_eq!(s.props, want, "{name}: should still keep all wanted props");
            assert!(describe(&s, &want).contains("--expand-environment=no"), "{name}: describe should note missing flag: {}", describe(&s, &want));
        }

        // systemd >= 258 expands --scope argv by default: never fail open to no_expand=false on either
        // a refused option or a transient timeout / D-Bus error.
        {
            let d = crate::plat::tmp::dir("scopeprobe-v259-timeout");
            let p = d.join("systemd-run");
            let ctr = d.join("cnt");
            let body = format!("#!/bin/sh\ncase \"$1\" in --version) echo \"systemd 259 (test)\"; exit 0;; esac\nn=$(cat \"{}\" 2>/dev/null || echo 0); n=$((n + 1)); echo \"$n\" > \"{}\"\nif [ \"$n\" -le 2 ]; then echo \"Connection timed out\" >&2; exit 1; fi\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"\n", ctr.display(), ctr.display());
            crate::plat::tmp::exe(&p, body);
            let s = probe_in(&|prog| Command::new(prog), p.to_str().unwrap(), true, &[], &want);
            assert!(!s.ok, "v259 transient timeout must NOT fail open to no_expand=false: {s:?}");
        }
        {
            let d = crate::plat::tmp::dir("scopeprobe-v258-refused");
            let p = d.join("systemd-run");
            let body = "#!/bin/sh\ncase \"$1\" in --version) echo \"systemd 258 (test)\"; exit 0;; esac\nfor a; do case \"$a\" in --expand-environment=*) echo \"systemd-run: unrecognized option '$a'\" >&2; exit 1;; esac; done\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"\n";
            crate::plat::tmp::exe(&p, body);
            let s = probe_in(&|prog| Command::new(prog), p.to_str().unwrap(), true, &[], &want);
            assert!(!s.ok, "v258 refusing --expand-environment=no must disable scopes rather than run unsafely: {s:?}");
        }
    }
}
