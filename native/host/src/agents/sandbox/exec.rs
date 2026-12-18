//! `backplane-hub --sandbox-exec JOB -- PROGRAM ARGS…`: this program restricts itself and becomes the agent. On Linux it applies
//! Landlock and execs (inside bwrap when there is one, so the rules name paths as the agent sees them); on Windows it starts the agent
//! under a restricted token in a Job Object and waits for it, passing its pipes through and its exit code back. It fails closed: a
//! restriction that cannot be applied starts nothing and says why on stderr (the hub shows an agent's last stderr when it will not start).
use super::{linux::Rules, Spec};
use serde_json::{json, Value};
use std::path::PathBuf;

pub const FLAG: &str = "--sandbox-exec";
/// Exit code when the sandbox itself could not be set up (126: "found but could not run", as a shell says it).
pub const EXIT_SETUP: i32 = 126;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Landlock(Rules), Windows { rw: Vec<PathBuf> },
    /// Nothing more to apply: the launcher only becomes the program (after a bridge, inside a bwrap that has no Landlock under it).
    Plain,
    /// First put the hub's loopback port back inside a network namespace (bridge.rs), then the job inside.
    Bridged { port: u16, sock: PathBuf, then: Box<Job> },
}

fn paths(v: &Value) -> Vec<PathBuf> { v.as_array().into_iter().flatten().filter_map(Value::as_str).map(PathBuf::from).collect() }
fn strs(v: &[PathBuf]) -> Vec<String> { v.iter().map(|p| p.to_string_lossy().into_owned()).collect() }

impl Job {
    /// Landlock's rules for `sp`. `in_bwrap`: bwrap has laid the mounts (only what may be read is there; temp is private in Strict).
    /// `block_net`: the network is off and no namespace took it away.
    pub fn landlock(sp: &Spec, in_bwrap: bool, block_net: bool) -> Job {
        let mut rw = sp.rw.clone();
        if sp.strict && in_bwrap { rw.extend(["/tmp".into(), "/var/tmp".into()]) } else { rw.extend(sp.tmp.iter().cloned()) }
        // inside bwrap logins and keys are mounted read-only or gone, and a rule is by inode: the folder around them is opened as it is
        let closed: Vec<PathBuf> = if in_bwrap { vec![] } else { sp.deny.iter().chain(sp.hide.iter()).cloned().collect() };
        Job::Landlock(Rules { read_all: !sp.strict || in_bwrap, rw, ro: sp.ro.clone(), deny: closed.clone(), hide: closed, block_net, port: sp.hub_port, scope: sp.strict })
    }
    pub fn windows(sp: &Spec) -> Job { let mut rw = sp.rw.clone(); rw.extend(sp.tmp.iter().cloned()); Job::Windows { rw } }
    /// This job behind a bridge to the hub's port, when there is one to make.
    pub fn bridged(self, b: Option<(u16, PathBuf)>) -> Job { match b { Some((port, sock)) => Job::Bridged { port, sock, then: Box::new(self) }, None => self } }
    pub fn encode(&self) -> String { self.json().to_string() }
    fn json(&self) -> Value {
        match self {
            Job::Plain => json!({"k": "plain"}),
            Job::Bridged { port, sock, then } => json!({"k": "bridge", "port": port, "sock": sock.to_string_lossy(), "then": then.json()}),
            Job::Landlock(r) => json!({"k": "landlock", "all": r.read_all, "rw": strs(&r.rw), "ro": strs(&r.ro), "deny": strs(&r.deny), "hide": strs(&r.hide), "net": r.block_net, "port": r.port, "scope": r.scope}),
            Job::Windows { rw } => json!({"k": "windows", "rw": strs(rw)}),
        }
    }
    pub fn decode(text: &str) -> Result<Job, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("the sandbox job is not JSON: {e}"))?;
        Job::from(&v, 0)
    }
    fn from(v: &Value, depth: u8) -> Result<Job, String> {
        match v["k"].as_str() {
            Some("plain") => Ok(Job::Plain),
            Some("bridge") if depth == 0 => match (v["port"].as_u64().and_then(|p| u16::try_from(p).ok()), v["sock"].as_str()) {
                (Some(port), Some(sock)) if !sock.is_empty() => Ok(Job::Bridged { port, sock: PathBuf::from(sock), then: Box::new(Job::from(&v["then"], 1)?) }),
                _ => Err("the sandbox job's bridge names no port or socket".into()),
            },
            Some("landlock") => Ok(Job::Landlock(Rules { read_all: v["all"].as_bool().unwrap_or(false), rw: paths(&v["rw"]), ro: paths(&v["ro"]), deny: paths(&v["deny"]), hide: paths(&v["hide"]), block_net: v["net"].as_bool().unwrap_or(false), port: v["port"].as_u64().and_then(|p| u16::try_from(p).ok()), scope: v["scope"].as_bool().unwrap_or(false) })),
            Some("windows") => Ok(Job::Windows { rw: paths(&v["rw"]) }),
            _ => Err("the sandbox job names no mechanism this program knows".into()),
        }
    }
}

/// The arguments after the flag: JOB, `--`, the program and its own arguments.
pub fn parse(args: &[String]) -> Result<(Job, &[String]), String> {
    let (job, rest) = args.split_first().ok_or("usage: --sandbox-exec JOB -- PROGRAM [ARGS]")?;
    let rest = match rest.split_first() { Some((dd, r)) if dd == "--" && !r.is_empty() => r, _ => return Err("usage: --sandbox-exec JOB -- PROGRAM [ARGS]".into()) };
    Ok((Job::decode(job)?, rest))
}

/// Never returns to the hub's `main` with a started agent: on success this process is the agent (Linux) or exits with its code (Windows).
pub fn main(args: &[String]) -> i32 {
    let (job, cmd) = match parse(args) { Ok(x) => x, Err(e) => { eprintln!("backplane sandbox: {e}"); return EXIT_SETUP } };
    let job = match job {
        Job::Bridged { port, sock, then } => {
            if let Err(e) = super::bridge::inside(port, &sock) { eprintln!("backplane sandbox: {e}, so nothing was started"); return EXIT_SETUP }
            *then
        }
        j => j,
    };
    match job {
        Job::Bridged { .. } => { eprintln!("backplane sandbox: a bridge inside a bridge"); EXIT_SETUP }
        Job::Plain => become_program(cmd),
        Job::Landlock(rules) => {
            if let Err(e) = super::linux::apply(&rules) { eprintln!("backplane sandbox: Landlock could not be applied, so nothing was started: {e}"); return EXIT_SETUP }
            become_program(cmd)
        }
        Job::Windows { rw } => super::win::run(&rw, cmd),
    }
}

#[cfg(unix)]
fn become_program(cmd: &[String]) -> i32 {
    // execvp, not a Command: this process becomes the agent, keeping its pid, pipes, group and environment exactly as the hub made them
    let c: Vec<std::ffi::CString> = match cmd.iter().map(|a| std::ffi::CString::new(a.as_bytes())).collect() { Ok(c) => c, Err(_) => { eprintln!("backplane sandbox: an argument holds a NUL byte"); return EXIT_SETUP } };
    let mut argv: Vec<*const libc::c_char> = c.iter().map(|a| a.as_ptr()).collect(); argv.push(std::ptr::null());
    unsafe { libc::execvp(argv[0], argv.as_ptr()) };
    let e = std::io::Error::last_os_error();
    eprintln!("backplane sandbox: could not start {}: {e}", cmd[0]);
    if e.kind() == std::io::ErrorKind::NotFound { 127 } else { EXIT_SETUP }
}
#[cfg(not(unix))]
fn become_program(cmd: &[String]) -> i32 { eprintln!("backplane sandbox: Landlock is Linux's; {} was not started", cmd[0]); EXIT_SETUP }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_job_survives_its_trip_through_the_command_line() {
        let sp = Spec { strict: true, net: false, rw: vec!["/w/it's \"here\"".into(), "/w/ü".into()], tmp: vec!["/tmp".into()], ro: vec!["/opt/t".into()], deny: vec!["/home/user/.ssh".into()], hub_port: Some(4123), ..Spec::default() };
        for j in [Job::landlock(&sp, false, true), Job::landlock(&sp, true, false), Job::windows(&sp), Job::Plain.bridged(Some((4123, "/h/sandbox/mcp.sock".into()))), Job::landlock(&sp, true, false).bridged(Some((1, "/s".into())))] { assert_eq!(Job::decode(&j.encode()).unwrap(), j) }
        let Job::Landlock(alone) = Job::landlock(&sp, false, true) else { panic!() };
        assert!(!alone.read_all && alone.deny.len() == 1 && alone.block_net && alone.port == Some(4123) && alone.rw.contains(&PathBuf::from("/tmp")));
        let Job::Landlock(inside) = Job::landlock(&sp, true, false) else { panic!() };
        assert!(inside.read_all && inside.deny.is_empty() && !inside.block_net && inside.rw.contains(&PathBuf::from("/var/tmp")));
        let a: Vec<String> = [Job::windows(&sp).encode().as_str(), "--", "claude", "-p"].iter().map(|x| x.to_string()).collect();
        assert_eq!(parse(&a).unwrap().1, ["claude", "-p"]);
        assert!(parse(&a[..2]).is_err() && parse(&a[..1]).is_err() && parse(&["{}".to_string(), "--".into(), "x".into()]).is_err());
    }
}
