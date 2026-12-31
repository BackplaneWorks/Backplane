//! Between staging and the switch: the staged build folds the log for its own start (`backplane-hub --prefold`, prefold.rs; docs/STARTUP.md, "Folding before the switch")
//! while this hub still serves. It is an extra: however it ends, the update goes on, and what was saved until then counts.
use crate::proc::{self, Kind};
use std::{fs, path::Path, process::Stdio, sync::{atomic::{AtomicBool, Ordering::SeqCst}, Arc}, time::{Duration, Instant}};

/// An automatic update waits this long at most (scripts/fresh-watch.sh has the same).
pub(super) const CAP: Duration = Duration::from_secs(600);
/// How long a hub has been up before a build that waits for the person folds: its start is over, and the check of what it took (`prefold::check_taken`, after two minutes) has begun.
pub(super) const SETTLED: Duration = Duration::from_secs(300);
/// `BACKPLANE_NO_PREFOLD` set to anything: no build folds before an update, as before there was a fold.
pub(super) fn off(v: Option<std::ffi::OsString>) -> bool { v.is_some_and(|v| !v.is_empty()) }

/// Starts the fold and says how it ended, in a few words for the log. `stop` or `cap` ends it with a kill, which is safe anywhere: it writes files beside and renames them.
/// A thread of its own, not the runtime's: Linux ends the process with the thread that started it, and a hub that stops waits for no thread like this one.
pub(super) fn start(exe: &Path, home: &Path, cap: Duration, stop: Arc<AtomicBool>) -> tokio::sync::oneshot::Receiver<String> {
    let (tx, rx) = tokio::sync::oneshot::channel(); let (exe, home) = (exe.to_path_buf(), home.to_path_buf());
    // (no thread: `tx` is dropped, and the receiver says so)
    let _ = std::thread::Builder::new().name("update-fold".into()).spawn(move || { let _ = tx.send(run(&exe, &home, cap, &stop)); });
    rx
}
fn run(exe: &Path, home: &Path, cap: Duration, stop: &AtomicBool) -> String {
    let (t, said) = (Instant::now(), home.join("update").join("prefold.log"));
    let mut c = proc::std_cmd(Kind::Local, exe);
    c.arg(crate::prefold::FLAG).arg("--home").arg(home).args(["--seconds", &cap.as_secs().max(1).to_string(), "--parent", &std::process::id().to_string()])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(fs::File::create(&said).map_or_else(|_| Stdio::null(), Stdio::from));
    #[cfg(target_os = "linux")] unsafe { use std::os::unix::process::CommandExt; c.pre_exec(|| { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL); Ok(()) }); }
    let mut child = match c.spawn() { Ok(c) => c, Err(e) => return format!("did not start: {e}") };
    crate::plat::proc::adopt(child.id(), true); // Windows: it ends with this hub
    let how = loop {
        match child.try_wait() { Ok(None) => {} Ok(Some(s)) if s.success() => break "done".to_string(), Ok(Some(s)) => break format!("ended early ({s})"), Err(e) => break format!("lost: {e}") }
        if stop.load(SeqCst) { break "ended for the update".into() }
        if t.elapsed() >= cap { break "ended: out of time".into() }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = child.kill(); let _ = child.wait();
    #[cfg(windows)] crate::plat::proc::kill_group(child.id(), 9); // lets go of its Job Object
    let last = fs::read(&said).ok().and_then(|b| String::from_utf8_lossy(&b).lines().rev().find(|l| !l.trim().is_empty()).map(|l| l.chars().take(200).collect::<String>())).unwrap_or_default();
    format!("{how} after {:.1} s{}{last}", t.elapsed().as_secs_f32(), if last.is_empty() { "" } else { "; " })
}
