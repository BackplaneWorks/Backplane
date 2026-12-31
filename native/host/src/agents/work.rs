//! Watched work: `work_run` starts a shell command Backplane owns, `work_watch` watches a pid or a file, `work_list`, `work_cancel`, `work_unwatch`.
//! The rows are the thread's `watch` WorkSet, the end is told to the thread as a system message (Watch.text) and wakes it, a command's output goes to
//! `<home>/work/<id>/out`. work_run's `lock` is locks.rs: the row waits for its grant, the job holds the lock until it ends. Not here yet: wake subscriptions on work (`wake_on` kind work). A command is its own process group and
//! survives a restart of the hub: its row keeps `pid:starttime` in the ident field, and at start it is watched again (cancel still reaches its group). Its outer sh writes the exit code to
//! `<home>/work/<id>/exit` as it ends (`EXIT`; not on Windows), so a hub that did not start it says how it ended, as the one that did would. Without that file (killed, the machine gone, a job of
//! an older hub) the outcome is unknown. The row keeps how it ended until that is told, under one message id: a hub that stops in between tells it at its next start, once. On a copy of a log all of this is off: the tools are refused and nothing is re-armed.
use super::{bg, hub_id, lines::s, locks, mcp::fail, now_s, Agents};
use serde_json::{json, Value};
use std::{path::PathBuf, process::Stdio, sync::Arc, time::Duration};
use tokio::sync::watch;

/// M.Bg.enc: a command or path kept whole on one tab-free line.
pub fn enc(t: &str) -> String { format!("\\e{}", t.replace('\\', "\\b").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")) }
pub fn dec(t: &str) -> String { match t.strip_prefix("\\e") { None => t.to_string(), Some(r) => { let mut o = String::new(); let mut it = r.chars(); while let Some(c) = it.next() { if c == '\\' { match it.next() { Some('b') => o.push('\\'), Some('t') => o.push('\t'), Some('n') => o.push('\n'), Some('r') => o.push('\r'), Some(x) => { o.push('\\'); o.push(x) } None => o.push('\\') } } else { o.push(c) } } o } } }
/// Watch.line
pub fn row(id: &str, state: &str, note: &str, kind: &str, target: &str, ident: &str, deadline: u64) -> String { format!("{}\t\t{}\twatch\t{}\t{}\t{}\t{}", bg::line(id, state), bg::clean(note), bg::clean(kind), enc(target), bg::clean(ident), deadline) }
pub fn kind(l: &str) -> String { bg::field(l, 5) }
pub fn target(l: &str) -> String { dec(&bg::field(l, 6)) }
pub fn deadline(l: &str) -> u64 { bg::field(l, 8).parse().unwrap_or(0) }
/// Watch.text
pub fn text(note: &str, word: &str, detail: &str) -> String { format!("[Backplane] Watched work \"{note}\" ended: {word}{}", if detail.is_empty() { String::new() } else { format!("\n{detail}") }) }
/// Watch.word
pub fn word(status: &str, cancelling: bool) -> String { if status == "gone" && cancelling { "cancelled".into() } else if status == "gone" { "it ended, outcome unknown (not known to have succeeded)".into() } else { status.into() } }

/// Environment variable carrying the shell command into a scoped `work_run` wrapper so user/agent
/// command text never appears in `systemd-run` argv (systemd >= 258 expands `$VAR`/`${VAR}`/`$$` in
/// `--scope` argv by default unless `--expand-environment=no` is passed).
pub(crate) const WORK_CMD_ENV: &str = "BACKPLANE_WORK_CMD";
/// The file a scoped job's wrapper writes when nothing was killed for memory in its scope and nothing of the job is left running;
/// a path, so it too stays out of `systemd-run` argv.
pub(crate) const WORK_CLEAN_ENV: &str = "BACKPLANE_WORK_CLEAN";
/// The file a job's outer sh writes as the job ends: "<work id> <exit code>", in one step (written beside it, then renamed), readable by the owner alone.
/// Gone once the end is told. Never read for another job: the folder is the work id's own, and the id is in it again.
const EXIT: &str = "exit";
pub(crate) const WORK_EXIT_ENV: &str = "BACKPLANE_WORK_EXIT";
pub(crate) const WORK_ID_ENV: &str = "BACKPLANE_WORK_ID";
/// The same without a scope: only the exit code to keep. Not on Windows: there the job is started as it was, and one that outlives its hub ends unknown.
pub(crate) const PLAIN_WORK_WRAPPER: &str = r#"set -- "$BACKPLANE_WORK_CMD" "$BACKPLANE_WORK_EXIT" "$BACKPLANE_WORK_ID"; unset BACKPLANE_WORK_CMD BACKPLANE_WORK_EXIT BACKPLANE_WORK_ID; sh -c -- "$1"; e=$?
[ -z "$2" ] || { umask 077; echo "$3 $e" >"$2.new" && mv -f "$2.new" "$2"; } 2>/dev/null
exit $e"#;
/// Outer POSIX `sh` wrapper for scoped `work_run` jobs: reads the command from `WORK_CMD_ENV` into
/// positional parameter `$1` (so no exported shell variable like `c` is clobbered), unsets
/// `WORK_CMD_ENV` before invoking the inner `sh`, and after its exit keeps the scope only while it is needed:
/// - a kill for memory counted there (the kernel counts it before it kills), or a count it cannot read: 0.6 s, so
///   `memscope::watch` can observe it;
/// - a process the command left running, whose output may still come: until it ends, about 0.6 s at most;
/// - neither: it writes `WORK_CLEAN_ENV`'s file and ends at once. The processes are read before the count: none left
///   means the count is final. Builtins only from there: a helper would be one more process in the scope.
/// Before that it writes the exit code (`EXIT`); with no file named for it, none (it would be `.new` in the current folder).
///
/// Contains no `${...}`, `$$`, `%`, or leading `$` so
/// `systemd-run` never rewrites it on any systemd version.
pub(crate) const SCOPED_WORK_WRAPPER: &str = r#"set -- "$BACKPLANE_WORK_CMD" "$BACKPLANE_WORK_CLEAN" "$BACKPLANE_WORK_EXIT" "$BACKPLANE_WORK_ID"; unset BACKPLANE_WORK_CMD BACKPLANE_WORK_CLEAN BACKPLANE_WORK_EXIT BACKPLANE_WORK_ID; sh -c -- "$1"; e=$?
[ -z "$3" ] || { umask 077; echo "$4 $e" >"$3.new" && mv -f "$3.new" "$3"; } 2>/dev/null
g=; i=0; read -r me p </proc/self/stat
while IFS=: read -r n p c; do [ "$n" = 0 ] && g=/sys/fs/cgroup$c; done </proc/self/cgroup
while :; do
o=; while read -r p; do [ "$p" = "$me" ] || o=1; done <"$g/cgroup.procs" || o=1
k=; while read -r a n; do [ "$a" = oom_kill ] && k=$n; done <"$g/memory.events"
[ "$k" = 0 ] || { sleep 0.6; break; }
[ "$o" ] || { true >"$2"; break; }
i=$((i+1)); [ $i -gt 25 ] && break; sleep 0.02
done 2>/dev/null
exit $e"#;

/// Attach `cmd` to a `work_run` `sh` command (scoped via `WORK_CMD_ENV` + `SCOPED_WORK_WRAPPER`, or
/// `PLAIN_WORK_WRAPPER` when unscoped; on Windows directly via `-c -- <cmd>`).
pub(crate) fn apply_work_cmd(c: &mut tokio::process::Command, cmd: &str, scoped: bool) {
    if scoped {
        c.env(WORK_CMD_ENV, cmd).args(["-c", SCOPED_WORK_WRAPPER]);
    } else if cfg!(windows) {
        c.env_remove(WORK_CMD_ENV).args(["-c", "--", cmd]);
    } else {
        c.env(WORK_CMD_ENV, cmd).args(["-c", PLAIN_WORK_WRAPPER]);
    }
}
fn job_dir(home: &std::path::Path, id: &str) -> PathBuf { home.join("work").join(id) }
/// How the job `id` ended by its own word (`EXIT`), whole and of this job, or None.
fn exit_said(home: &std::path::Path, id: &str) -> Option<i32> {
    let t = std::fs::read_to_string(job_dir(home, id).join(EXIT)).ok()?; let (of, code) = t.strip_suffix('\n')?.rsplit_once(' ')?;
    if of == id { code.parse().ok() } else { None }
}
/// The end of a job this hub did not start, or did not see end: (status, detail) as `run_work` has them.
fn end_said(home: &std::path::Path, id: &str) -> (String, String) {
    (exit_said(home, id).map_or_else(|| "gone".into(), |c| format!("exit {c}")), tail(&job_dir(home, id).join("out")))
}
/// The message that tells a job's end: one id a job, so it is posted once whoever tells it.
fn end_msg(id: &str) -> String { format!("{END_MSG}{id}") }
/// Where a hub before given.rs kept the ends told in the running turn (the ride's shape): read once more, then cleared.
pub(super) fn last_key(th: &str) -> String { format!("work.last.{th}") }
const END_MSG: &str = "t:backplane:l-"; // hub_id has no dash after its letter: no other message begins so

/// How long an end waits for the cut turn of its thread to go on.
const CARRY_MAX: Duration = Duration::from_secs(600);

pub struct Ctl { pub stop: watch::Sender<bool> }
/// What a copy of a log says to every work tool (SIDE-BY-SIDE.md): nothing is launched, watched or re-armed there.
pub const COPY_LINE: &str = "watched work is off on a copy of a log (BACKPLANE_COPY=1): nothing is started or watched here";
/// A process's start time: with the pid it names one process, so a reused pid is not mistaken for it (Watch.ident). `Ok(None)`: there is no such process, or only a zombie of it.
/// `Err`: it could not be read (the hub is out of open files, `ps` did not start), which says nothing about the process.
fn start_read(pid: u32) -> Result<Option<u64>, ()> {
    #[cfg(test)] if let Some(r) = FAKE_READ.lock().unwrap().get(&pid) { return *r }
    let r = start_os(pid); if r.is_err() && !crate::plat::proc::exists(pid) { return Ok(None) } r
}
/// Tests: what a read of these pids answers instead of the system.
#[cfg(test)] pub static FAKE_READ: std::sync::Mutex<std::collections::BTreeMap<u32, Result<Option<u64>, ()>>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
/// Clock ticks since boot, /proc/<pid>/stat field 22.
#[cfg(target_os = "linux")]
fn start_os(pid: u32) -> Result<Option<u64>, ()> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|_| ())?; let rest = s.rsplit_once(')').ok_or(())?.1;
    if matches!(rest.split_whitespace().next(), Some("Z" | "X")) { return Ok(None) }
    rest.split_whitespace().nth(19).and_then(|x| x.parse().ok()).map(Some).ok_or(())
}
/// No /proc: `ps` names the start second (the text is hashed); a pid that is not there prints nothing.
#[cfg(all(unix, not(target_os = "linux")))]
fn start_os(pid: u32) -> Result<Option<u64>, ()> {
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "ps").args(["-o", "stat=", "-o", "lstart=", "-p", &pid.to_string()]).env("LC_ALL", "C").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().map_err(|_| ())?;
    ps_start(&String::from_utf8_lossy(&o.stdout)).filter(|_| o.status.success()).ok_or(())
}
/// `ps -o stat= -o lstart=`: "Ss   Sat Dec 26 15:41:45 2026"; `Some(None)` for a zombie. The hash is of the time alone, as the hubs before wrote it.
#[cfg(any(test, all(unix, not(target_os = "linux"))))]
fn ps_start(out: &str) -> Option<Option<u64>> {
    let (stat, t) = out.trim().split_once(' ')?; if stat.starts_with('Z') { return Some(None) }
    Some(Some(t.trim().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))))
}
/// Windows: the process's creation time.
#[cfg(windows)]
fn start_os(pid: u32) -> Result<Option<u64>, ()> { crate::plat::proc::start_time(pid).map(Some).ok_or(()) }
pub fn ident_of(pid: u32) -> String { start_read(pid).ok().flatten().map_or_else(|| "-".into(), |st| format!("{pid}:{st}")) }
/// What became of the process an ident names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seen { Alive, /** no such process, or a zombie: its group, if anything is left in it, is still its own */ Gone, /** the pid is another process's now, and so is the group of that number */ Other, /** not known: asked again */ Unread }
pub fn ident_seen(ident: &str) -> Seen {
    let Some((p, st)) = ident.split_once(':') else { return Seen::Gone }; let (Ok(p), Ok(st)) = (p.parse::<u32>(), st.parse::<u64>()) else { return Seen::Gone };
    match start_read(p) { Ok(Some(x)) if x == st => Seen::Alive, Ok(Some(_)) => Seen::Other, Ok(None) => Seen::Gone, Err(()) => Seen::Unread }
}
#[cfg(all(test, unix))] pub fn ident_alive(ident: &str) -> bool { ident_seen(ident) == Seen::Alive }
/// An old row: past its time limit for longer than this, with its thread told "timed out" then. Its end is news to nobody.
const LATE_MAX: u64 = 86_400;
/// A row past its time limit that nobody hears of any more: over a day late, and its job left no exit code. (The rows of a hub before this one stayed for good.)
fn stale(home: &std::path::Path, l: &str) -> bool { bg::doing(l).strip_prefix(bg::ENDED) == Some("unknown") && now_s().saturating_sub(deadline(l)) > LATE_MAX && exit_said(home, &bg::field(l, 0)).is_none() }

impl Agents {
    pub(super) async fn rows_of(&self, th: &str) -> Vec<String> { let w = self.world().await; bg::lines(&w.setting(&format!("watch.{th}"))) }
    pub(super) async fn put_rows(&self, th: &str, rows: &[String]) { self.commit_events(vec![self.rows_event(th, rows)]).await }
    pub(super) fn rows_event(&self, th: &str, rows: &[String]) -> Value { json!({"$":"WorkSet","thread":th,"kind":"watch","rows":bg::show(rows),"at":now_s()}) }
    fn secs(&self, w: &super::world::World, a: &Value) -> u64 { let raw = match a.get("timeoutSec") { Some(Value::Number(n)) => n.to_string(), Some(Value::String(x)) => x.clone(), _ => String::new() }; let ok = |x: &str| !x.is_empty() && x.len() <= 10 && x.chars().all(|c| c.is_ascii_digit()); if ok(&raw) { raw.parse().unwrap_or(1200) } else { let d = w.setting("work.timeout.seconds"); if ok(&d) { d.parse().unwrap_or(1200) } else { 1200 } } }

    pub async fn tool_work_run(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        if crate::copy::on() { return fail(COPY_LINE) }
        let cmd = s(a, "command").to_string(); if cmd.trim().is_empty() { return fail("command is required") }
        let lock = s(a, "lock").to_string(); if !lock.is_empty() && !locks::name_ok(&lock) { return fail(&locks::bad_name(&lock)) }
        let _g = self.work_lock.lock().await;
        let (cwd, secs) = { let w = self.world().await; if !w.threads.get(thread).is_some_and(|t| !t.archived && !t.deleted) { return fail("unknown thread") } (w.cwd(thread), self.secs(&w, a)) };
        let (now, mut rows) = (now_s(), self.rows_of(thread).await); let id = format!("w-{thread}-{}-{}", super::now_ms(), self.seq_n());
        let note = if s(a, "note").is_empty() { cmd.clone() } else { s(a, "note").to_string() }; let dl = if secs == 0 { 0 } else { now + secs };
        // the job's intent and its place in the queue are one commit: a queued row always has its party, and a restart finds both
        let (state, pos) = if lock.is_empty() { rows.push(row(&id, "launching", &note, "run", &cmd, "-", dl)); self.put_rows(thread, &rows).await; ("launching".to_string(), None) } else {
            let l = self.lock_enter(&lock, locks::Party { id: id.clone(), kind: "work".into(), thread: thread.into(), note: note.clone(), since: now, lease: 0 }, now).await;
            let held = l.owner() == id && l.ready; let state = if held { "launching".to_string() } else { locks::wait_word(&lock, l.position(&id)) };
            rows.push(row(&id, &state, &note, "run", &cmd, "-", dl));
            self.commit_events(vec![json!({"$":"LockChanged","name":lock,"lock":l.json(),"at":now}), self.rows_event(thread, &rows)]).await;
            (state, Some(l.position(&id))) };
        if state == "launching" { self.work_launch(thread, &id, cmd, cwd, dl, Some(lock.as_str()).filter(|l| !l.is_empty())) }
        let mut r = json!({"id":id,"state":state,"next":"End your turn: you will be woken with the outcome."}); if let Some(p) = pos { r["position"] = json!(p) }
        (true, r)
    }
    /// The job starts: its stop switch, then its task. `lock`: the name whose flock the job takes with it, so exclusion ends when the command does, even if the hub is gone by then.
    pub(super) fn work_launch(self: &Arc<Self>, th: &str, id: &str, cmd: String, cwd: String, dl: u64, lock: Option<&str>) {
        let (tx, rx) = watch::channel(false); self.works.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), Ctl { stop: tx });
        let guard = lock.and_then(|n| self.guard_file(n, id));
        let me = self.clone(); let (th, id) = (th.to_string(), id.to_string());
        tokio::spawn(async move { me.run_work(th, id, cmd, cwd, dl, rx, guard).await });
    }
    async fn run_work(self: Arc<Self>, th: String, id: String, cmd: String, cwd: String, dl: u64, mut stop: watch::Receiver<bool>, guard: Option<std::fs::File>) {
        let dir = job_dir(&self.hub.cfg.home, &id); let outp = dir.join("out");
        // on the blocking pool, like the two removals at the end: a busy disk takes seconds for a new file, and a hub worker would wait them out
        let made = super::proc::file_work({ let (dir, outp, cmd) = (dir.clone(), outp.clone(), cmd.clone()); move || {
            #[cfg(test)] super::proc::tests::note(&dir, "write");
            let _ = std::fs::create_dir_all(&dir); let _ = std::fs::write(dir.join("cmd"), &cmd);
            std::fs::File::create(&outp).and_then(|f| f.try_clone().map(|g| (f, g)))
        } }).await;
        let Ok(made) = made else { return }; // the hub is stopping: the row stays, and the next one tells how it ended
        let (so, se) = match made { Ok(x) => x, Err(e) => { self.work_end(&th, &id, "gone", &format!("could not open the output file: {e}")).await; return } };
        // in a memory scope of its own (memscope.rs), the command in an inner sh: after a kill the outer one keeps the scope there until its watcher
        // has looked (a fast eater's sh ends with it, and the scope with them); else it says so in `clean` and ends (SCOPED_WORK_WRAPPER)
        let clean = dir.join("clean");
        // a start in a folder that does not answer would hold a hub worker for as long as it stays away
        if !cwd.is_empty() { if let Err(s) = crate::files::reach::ask(&cwd).await { self.work_end(&th, &id, "gone", &format!("could not start: {s}")).await; return } }
        let make = |scope: Option<Vec<String>>| { let scoped = scope.is_some();
            if !scoped { use std::io::Seek; let _ = so.set_len(0); let _ = (&so).seek(std::io::SeekFrom::Start(0)); } // a failed scope's words are not the job's output
            let mut c = crate::proc::tokio_cmd_in(crate::proc::Kind::Shell, "sh", scope); crate::memscope::raise_oom(&mut c);
            apply_work_cmd(&mut c, &cmd, scoped); c.env(WORK_EXIT_ENV, dir.join(EXIT)).env(WORK_ID_ENV, &id); if scoped { c.env(WORK_CLEAN_ENV, &clean); }
            let (o, e) = (so.try_clone().map(Stdio::from).unwrap_or_else(|_| Stdio::null()), se.try_clone().map(Stdio::from).unwrap_or_else(|_| Stdio::null()));
            c.current_dir(if cwd.is_empty() { self.hub.cfg.home.clone() } else { PathBuf::from(&cwd) }).env("BACKPLANE_LOCK_HOME", &self.hub.cfg.home).stdin(Stdio::null()).stdout(o).stderr(e).kill_on_drop(false);
            for (k, v) in super::proc::agent_tmp_env() { c.env(k, v); }
            for (k, v) in super::kicadsel::job_env(&self.kicad_env.lock().unwrap_or_else(|e| e.into_inner()), std::env::var_os("PATH")) { c.env(k, v); } // the KiCad the agent was given (kicadsel.rs)
            crate::plat::proc::own_group_tokio(&mut c);
            if let Some(f) = &guard { crate::plat::proc::inherit(&mut c, f) } // the job inherits its lock's flock
            c };
        // a launch that fails for its scope starts again unscoped (memscope::spawn)
        let spawned = crate::memscope::spawn(crate::memscope::wrap("work"), crate::memscope::Evidence::File(&outp), make); drop((so, se));
        let mut child = match spawned { Ok(c) => c, Err(e) => { self.work_end(&th, &id, "gone", &format!("could not start: {e}")).await; return } };
        let pid = child.id().unwrap_or(0); crate::plat::proc::adopt(pid, false); crate::memscope::cap_job(pid, "work"); drop(guard);
        let killed: Arc<std::sync::Mutex<Option<String>>> = Arc::default(); // a process of the job killed for memory in its scope (memscope.rs): said with its end
        { let k = killed.clone(); crate::memscope::watch(pid, move |w| { *k.lock().unwrap_or_else(|e| e.into_inner()) = Some(w.told()); }); }
        let ident = { let mut n = 0; while n < 20 && start_read(pid).is_err() { n += 1; tokio::time::sleep(Duration::from_millis(100)).await } ident_of(pid) };
        { let _g = self.work_lock.lock().await; let rows = self.rows_of(&th).await;
          if let Some(l) = rows.iter().find(|l| bg::field(l, 0) == bg::clean(&id)) { if bg::doing(l) == "launching" { // only this row, only if it is still launching (a cancel meanwhile keeps "cancelling")
              let nr: Vec<String> = rows.iter().map(|x| if bg::field(x, 0) == bg::clean(&id) { row(&id, "watching", &bg::work_title(x), "run", &target(x), &ident, deadline(x)) } else { x.clone() }).collect(); self.put_rows(&th, &nr).await } } }
        let mut timed_out = dl == 0;
        let status = loop {
            let left = if timed_out { Duration::from_secs(3600) } else { Duration::from_secs(dl.saturating_sub(now_s()).max(1)) };
            tokio::select! {
                r = child.wait() => break match r { Ok(st) => format!("exit {}", crate::plat::exit_code(&st)), Err(_) => "gone".into() },
                r = stop.changed() => { if r.is_err() || !*stop.borrow() { let st = child.wait().await; break match st { Ok(st) => format!("exit {}", crate::plat::exit_code(&st)), Err(_) => "gone".into() } } // unwatched: the command goes on, nobody is told
                    if pid > 0 { crate::plat::proc::kill_group(pid, crate::plat::proc::TERM); tokio::spawn(async move { tokio::time::sleep(Duration::from_secs(3)).await; crate::plat::proc::kill_group(pid, crate::plat::proc::KILL); }); } let _ = child.wait().await; break "gone".into() }
                _ = tokio::time::sleep(left), if !timed_out => { timed_out = true; self.work_end(&th, &id, "timeout", &tail(&outp)).await; }
            }
        };
        if pid > 0 { crate::plat::proc::kill_group(pid, crate::plat::proc::KILL); } // anything the command left running in its group
        // nothing in its scope was killed: any word of a kill is another scope's. Else the watcher's last word lands before the end is told
        let Ok(unharmed) = super::proc::file_work(move || {
            #[cfg(test)] super::proc::tests::note(&clean, "remove");
            std::fs::remove_file(&clean).is_ok()
        }).await else { return };
        let word = if unharmed { None } else { tokio::time::sleep(Duration::from_millis(150)).await; killed.lock().unwrap_or_else(|e| e.into_inner()).take() };
        let detail = match word { Some(w) => format!("{w}\n{}", tail(&outp)), None => tail(&outp) };
        self.work_end(&th, &id, &status, &detail).await;
    }
    /// Watch.end: the row says how it ended, the thread is told once, and then the row is dropped: a hub that stops in between still has the row and tells it at
    /// its next start (a timeout keeps the row, ended with the outcome unknown).
    pub async fn work_end(self: &Arc<Self>, th: &str, id: &str, status: &str, detail: &str) {
        let mut tells = vec![]; let timeout = status == "timeout";
        let work_say: Option<String> = {
            let _g = self.work_lock.lock().await;
            let held = self.lock_of(id).await;
            if !timeout { if let Some((name, _)) = &held { if !self.lock_free(name, id, &mut tells).await { self.lock_leave(name, id).await; } } } // whatever became of the row: the job is over, so is its claim
            let rows = self.rows_of(th).await;
            if let Some(l) = rows.iter().find(|l| bg::field(l, 0) == bg::clean(id)).cloned() {
                if timeout && held.is_some() { // a timeout cannot free a lock over live work: the row stays, watched, and the thread hears it once
                    if bg::doing(&l) == locks::TIMED_OUT { None } else {
                        let nr: Vec<String> = rows.iter().map(|x| if bg::field(x, 0) == bg::clean(id) { row(id, locks::TIMED_OUT, &bg::work_title(x), "run", &target(x), &bg::field(x, 7), 0) } else { x.clone() }).collect();
                        self.put_rows(th, &nr).await;
                        Some(text(&bg::work_title(&l), "timed out, still running, lock retained", detail))
                    }
                } else if bg::ended(&l) && !(bg::doing(&l).strip_prefix(bg::ENDED) == Some("unknown") && !timeout) {
                    None // told already
                } else {
                    let note = bg::work_title(&l); let cancelling = bg::doing(&l) == "cancelling";
                    let word = if timeout { "timed out, still running, outcome unknown".into() } else { word(status, cancelling) };
                    self.put_rows(th, &bg::set(&rows, id, &format!("{}{}", bg::ENDED, if timeout { "unknown" } else { &word }))).await;
                    Some(text(&note, &word, detail))
                }
            } else { None }
        };
        self.flush_lock_tells(tells).await;
        if timeout { if let Some(say) = work_say { self.work_tell(th, say).await; } return }
        self.work_told(th, id, work_say).await
    }
    /// The end is told and, once it is in the log, the exit file and the row go: in this order, for the row says how the job ended and nothing else would find the file again.
    async fn work_told(self: &Arc<Self>, th: &str, id: &str, say: Option<String>) {
        if let Some(say) = say { if !self.work_say(th, &end_msg(id), say).await { return } }
        self.works.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        let exit = job_dir(&self.hub.cfg.home, id).join(EXIT);
        let gone = super::proc::file_work(move || {
            #[cfg(test)] super::proc::tests::note(&exit, "remove");
            let _ = std::fs::remove_file(&exit);
        }).await;
        if gone.is_err() { return } // (a hub that is stopping leaves both to the next)
        let _g = self.work_lock.lock().await; let rows = self.rows_of(th).await;
        if rows.iter().any(|l| bg::field(l, 0) == bg::clean(id)) { let _ = self.hub.commit_many(&[self.rows_event(th, &bg::drop(&rows, id))]).await; } // (a hub that is stopping leaves it to the next)
    }
    /// An agent process of `th` watched in its memory scope: a process it started that the kernel kills for memory is told to the thread at once;
    /// the agent itself killed is kept for its end (`memscope::kill_of`), whose card says it (halt.rs), never "the agent goes on".
    pub(super) fn memory_watch(self: &Arc<Self>, th: &str, pid: u32) {
        let (me, th) = (self.clone(), th.to_string()); let rt = tokio::runtime::Handle::current();
        crate::memscope::watch(pid, move |k| {
            if k.whole { crate::memscope::note_kill(pid, k); return }
            let (me, th, w) = (me.clone(), th.clone(), k.told()); rt.spawn(async move { me.work_tell(&th, w).await });
        });
    }
    /// The outcome told: a stopped thread hears it without waking; an archived or deleted one is told nothing.
    pub(super) async fn work_tell(self: &Arc<Self>, th: &str, say: String) { let msg = format!("t:backplane:{}", hub_id("l", now_s(), self.seq_n())); self.work_say(th, &msg, say).await; }
    /// The same under the message id `msg`, once (one already in the log is not posted again). false: this hub is stopping and it may not be in the log, so the next one tells it.
    async fn work_say(self: &Arc<Self>, th: &str, msg: &str, say: String) -> bool {
        // a turn the restart cut, still in line to go on: told as that turn runs, else it would only be posted, to an agent that never sees it
        let by = tokio::time::Instant::now() + CARRY_MAX; // (a turn that cannot go on, its folder gone or its budget spent, holds nothing back for good)
        loop {
            if self.stopped.load(std::sync::atomic::Ordering::SeqCst) { return false }
            if tokio::time::Instant::now() > by { break }
            { let w = self.world().await; if !w.threads.get(th).is_some_and(|t| t.turn != "running") || w.setting(&super::wait_key(th)) != "1" { break } }
            tokio::time::sleep(Duration::from_millis(200)).await
        }
        if self.hub.has_recent_message(th, msg).await {
            // a hub before posted it. Its turn over, given.rs has let it go; else, at rest, that turn never began (a commit torn by a power cut): it does now
            let owed = { let w = self.world().await; w.threads.get(th).is_some_and(|t| matches!(t.turn.as_str(), "idle" | "completed") && !t.settled) && super::given::read(&w.setting(&super::given::key(th))).iter().any(|o| o.id == msg) };
            if owed { let _ = self.ride_defer(th, msg, &say).await; }
            return true
        }
        let (live, interrupted) = { let w = self.world().await; (w.threads.get(th).map_or(false, |t| !t.archived && !t.deleted), w.threads.get(th).map_or(false, |t| t.turn == "interrupted")) };
        if !live { return true }
        let post = vec![json!({"$":"MessagePosted","thread":th,"msg":msg,"role":"system","text":say,"at":now_s()})];
        if interrupted { return self.hub.commit_many(&post).await.is_ok() }
        // the message is what counts here: the row does not wait for the agent's start, which may take a while
        let mut sent = { let (me, th, msg, say) = (self.clone(), th.to_string(), msg.to_string(), say); tokio::spawn(async move { me.inbound("system", &th, &msg, &say, ("backplane".into(), "system".into(), "work".into()), vec![]).await.is_ok() }) };
        loop { tokio::select! { r = &mut sent => { if r.unwrap_or(false) { return true } break } _ = tokio::time::sleep(Duration::from_millis(50)) => if self.hub.has_recent_message(th, msg).await { return true } } }
        // refused (its folder gone, too many waiting): it stands in the thread all the same
        !self.stopped.load(std::sync::atomic::Ordering::SeqCst) && (self.hub.has_recent_message(th, msg).await || self.hub.commit_many(&post).await.is_ok())
    }

    pub async fn tool_work_watch(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        if crate::copy::on() { return fail(COPY_LINE) }
        let k = s(a, "kind").to_string(); if k != "pid" && k != "file" { return fail("kind must be pid or file") }
        let tgt = s(a, "target").to_string(); if tgt.trim().is_empty() { return fail("target is required") }
        let _g = self.work_lock.lock().await;
        let secs = { let w = self.world().await; if !w.threads.contains_key(thread) { return fail("unknown thread") } self.secs(&w, a) };
        let (now, mut rows) = (now_s(), self.rows_of(thread).await); let id = format!("w-{thread}-{}-{}", super::now_ms(), self.seq_n());
        let note = if s(a, "note").is_empty() { tgt.clone() } else { s(a, "note").to_string() }; let dl = if secs == 0 { 0 } else { now + secs };
        rows.push(row(&id, "watching", &note, &k, &tgt, if k == "file" { &id } else { "-" }, dl)); self.put_rows(thread, &rows).await;
        self.spawn_poll(thread.into(), id.clone(), k.clone(), tgt, dl, if k == "file" { id.clone() } else { "-".into() }, false, false);
        (true, json!({"id":id,"token":id,"next":if k == "file" { "Make the work write the token into the file when it is done, then end your turn." } else { "End your turn: you will be woken when it ends." }}))
    }
    /// Watches what this hub is not the parent of. `cancel`: a command told to stop by the hub before, which may not have got to the end of that. `old`: `stale`, but its process could not be
    /// read: found gone without having been seen alive, nobody is told.
    #[allow(clippy::too_many_arguments)]
    fn spawn_poll(self: &Arc<Self>, th: String, id: String, kind: String, target: String, dl: u64, ident: String, cancel: bool, old: bool) {
        let (tx, mut stop) = watch::channel(cancel); self.works.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), Ctl { stop: tx }); let me = self.clone();
        let pid = ident.split(':').next().and_then(|x| x.parse::<u32>().ok()).filter(|p| kind == "run" && *p > 1); // the group of a command taken over
        let kill = move |sig| { if let Some(p) = pid { crate::plat::proc::kill_group(p, sig); } };
        tokio::spawn(async move {
            let mut noted = dl == 0; let mut old = old; let mut scanned = None; let mut stopping: Option<tokio::time::Instant> = None; let out = job_dir(&me.hub.cfg.home, &id).join("out");
            loop {
                if stopping.is_none() && *stop.borrow() {
                    if kind != "run" { me.work_end(&th, &id, "gone", "").await; return }
                    let seen = ident_seen(&ident); if seen == Seen::Alive { kill(crate::plat::proc::TERM) }
                    if seen != Seen::Unread { stopping = Some(tokio::time::Instant::now()) }
                }
                tokio::select! {
                    r = stop.changed(), if stopping.is_none() => { if r.is_err() { return } continue } // unwatched: its row is gone, and nobody is told
                    _ = tokio::time::sleep(Duration::from_millis(if stopping.is_some() { 100 } else { 1000 })) => {}
                }
                if kind == "run" {
                    match ident_seen(&ident) {
                        Seen::Unread => {}
                        Seen::Alive => { old = false; if stopping.is_some_and(|t| t.elapsed() >= Duration::from_secs(3)) { kill(crate::plat::proc::KILL) } }
                        seen => { // as the hub that started it does: what it left running goes with it (a pid in use again is no group of its own), then its lock, then the word
                            if seen == Seen::Gone { kill(crate::plat::proc::KILL) }
                            if old { me.work_told(&th, &id, None).await; return }
                            let (status, detail) = end_said(&me.hub.cfg.home, &id);
                            me.work_end(&th, &id, if stopping.is_some() { "gone" } else { &status }, &detail).await; return
                        }
                    }
                } else if if kind == "pid" { target.parse::<i32>().map_or(true, |p| p <= 0 || !crate::plat::proc::exists(p as u32)) } else {
                    let (file, token) = (target.clone(), id.clone());
                    let Ok((found, next)) = super::proc::file_work(move || {
                        (has_token_since(&file, &token, &mut scanned), scanned)
                    }).await else { return };
                    scanned = next;
                    found
                } {
                    me.work_end(&th, &id, if kind == "file" { "found" } else { "gone" }, "").await; return
                }
                if !noted && now_s() >= dl { noted = true; me.work_end(&th, &id, "timeout", &if kind == "run" { tail(&out) } else { String::new() }).await }
            }
        });
    }

    pub async fn tool_work_list(self: &Arc<Self>, thread: &str) -> (bool, Value) {
        let rows = self.rows_of(thread).await;
        (true, json!({"work": rows.iter().map(|l| json!({"id":bg::field(l, 0),"state":if bg::ended(l) { bg::doing(l).trim_start_matches(bg::ENDED).to_string() } else { bg::doing(l) },"note":bg::work_title(l),"kind":kind(l),"target":target(l)})).collect::<Vec<_>>()}))
    }
    pub async fn tool_work_cancel(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        if crate::copy::on() { return fail(COPY_LINE) }
        let id = s(a, "id").to_string();
        let mut tells = vec![];
        let mut work_say = None;
        let res = {
            let _g = self.work_lock.lock().await;
            let rows = self.rows_of(thread).await; let l = rows.iter().find(|l| bg::field(l, 0) == bg::clean(&id)).cloned();
            match l {
                Some(l) if locks::queued_row(&bg::doing(&l)) => { // never launched: its place in the queue goes with its row
                    let ev = vec![self.rows_event(thread, &bg::drop(&rows, &id))]; // one commit with its place: on a full disk both stay, and it is said
                    let r = match self.lock_of(&id).await { Some((name, lk)) => self.lock_out(&name, lk, &id, ev, &mut tells).await, None => self.stored(ev).await.map_err(|_| locks::UNCHANGED.to_string()) };
                    match r { Err(e) => fail(&e), Ok(()) => { work_say = Some(text(&bg::work_title(&l), "cancelled", "")); (true, json!({"id":id,"state":"cancelled"})) } }
                }
                Some(l) if bg::alive(&l) => { // also one whose time is over: it still runs
                    self.put_rows(thread, &bg::set(&rows, &id, "cancelling")).await;
                    if let Some(c) = self.works.lock().unwrap_or_else(|e| e.into_inner()).get(&id) { let _ = c.stop.send(true); }
                    (true, json!({"id":id,"state":"cancelling"}))
                }
                _ => fail("no such work running"),
            }
        };
        self.flush_lock_tells(tells).await;
        if let Some(say) = work_say { self.work_tell(thread, say).await; }
        res
    }
    pub async fn tool_work_unwatch(self: &Arc<Self>, thread: &str, a: &Value) -> (bool, Value) {
        let id = s(a, "id").to_string(); let _g = self.work_lock.lock().await;
        let rows = self.rows_of(thread).await; let Some(l) = rows.iter().find(|l| bg::field(l, 0) == bg::clean(&id)).cloned() else { return fail("no such work, or it owns a lock; cancel locked work instead") };
        if self.lock_of(&id).await.is_some() { return fail("no such work, or it owns a lock; cancel locked work instead") }
        self.put_rows(thread, &bg::drop(&rows, &id)).await;
        if kind(&l) != "run" { if let Some(c) = self.works.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) { c.stop.send_replace(true); } } else { self.works.lock().unwrap_or_else(|e| e.into_inner()).remove(&id); } // an unwatched command may still run
        (true, json!({"id":id,"state":"no longer watched (it may still be running)"}))
    }
    /// At start (Watch.rearm): every row not told to its end is watched again, one past its time limit too (its end is still owed, for a day: `stale`). A `run` command is its own process group and may have
    /// outlived the hub: its `pid:starttime` ident is watched (cancel reaches its group). One that ended meanwhile is told by its exit file; without one, or as another process now, with
    /// the outcome unknown. Nothing happens on a copy of a log (the rows stay as they are, nothing is polled or delivered).
    pub async fn work_rearm(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let raw: Vec<(String, String)> = {
            let w = self.world().await;
            w.watch_nonempty.iter().map(|(th, v)| (th.clone(), v.clone())).collect()
        };
        for (th, rows) in raw { let mut late = vec![]; for l in bg::lines(&rows) {
            let doing = bg::doing(&l); let ended = doing.strip_prefix(bg::ENDED); let timed_out = ended == Some("unknown");
            if locks::queued_row(&doing) { continue } // it never started: it waits for its grant
            if let Some(word) = ended.filter(|_| !timed_out) { // the hub before knew its end and stopped before it was told
                let (me, th, id) = (self.clone(), th.clone(), bg::field(&l, 0)); let say = text(&bg::work_title(&l), word, &end_said(&self.hub.cfg.home, &id).1);
                tokio::spawn(async move { me.work_told(&th, &id, Some(say)).await }); continue
            }
            let (id, k, ident, cancel) = (bg::field(&l, 0), kind(&l), bg::field(&l, 7), doing == "cancelling");
            let seen = if k == "run" { ident_seen(&ident) } else { Seen::Unread }; let old = stale(&self.hub.cfg.home, &l);
            if old && (k != "run" || matches!(seen, Seen::Gone | Seen::Other)) { late.push(id); continue } // (a pid or a file watched that long ago is somebody else's by now)
            if k == "run" && matches!(seen, Seen::Gone | Seen::Other) {
                let (me, th) = (self.clone(), th.clone()); let (mut status, mut detail) = end_said(&self.hub.cfg.home, &id);
                if cancel { status = "gone".into() } else if status == "gone" && doing == "launching" {
                    // no process of it is on file. Its output file is made just before the start: without one it was never started
                    if job_dir(&self.hub.cfg.home, &id).join("out").exists() { detail = format!("Backplane ended as this was being started: it may never have begun{}{detail}", if detail.is_empty() { "" } else { "\n" }) }
                    else { status = "it was not started".into(); detail = "Backplane ended before it could start this. Run it again if it is still wanted.".into() }
                } else if status == "gone" { detail = format!("it was not running when Backplane started again{}{detail}", if detail.is_empty() { "" } else { "\n" }) }
                tokio::spawn(async move { me.work_end(&th, &id, &status, &detail).await }); continue // of its own: it may wait for the thread's turn to go on
            }
            self.spawn_poll(th.clone(), id, k, target(&l), if timed_out { 0 } else { deadline(&l) }, ident, cancel, old);
        }
            if !late.is_empty() { // in one commit, and nobody is told or woken
                let _g = self.work_lock.lock().await; let mut left = self.rows_of(&th).await; for id in &late { left = bg::drop(&left, id) }
                self.put_rows(&th, &left).await;
            }
        }
    }
}
/// The end of an output file: the last 4 KiB read as it is (lossy for bytes that are not UTF-8), at most 1500 characters of it; never the whole file.
fn tail(p: &std::path::Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(p) else { return String::new() }; let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(4096))); let mut b = vec![]; let _ = f.take(4096).read_to_end(&mut b);
    let t = String::from_utf8_lossy(&b); let t = t.trim_end(); let n = t.chars().count(); t.chars().skip(n.saturating_sub(1500)).collect()
}
/// How long a file must have been left alone before "same size, same time" is taken to mean "same bytes": a write in the same tick of a coarse clock
/// (1 s on some filesystems, 2 s on FAT) as the last read would otherwise never be seen.
const SCAN_SETTLED: Duration = Duration::from_secs(3);
#[derive(Clone, Copy)]
struct Scan {
    id: (u64, u64),
    len: u64,
    modified: Option<std::time::SystemTime>,
}

// Scan a snapshot of the length, so even a faster writer cannot keep a poll
// running forever. Revisit one marker at each boundary, including between polls.
fn has_token_since(p: &str, token: &str, seen: &mut Option<Scan>) -> bool {
    scan_marker(p, token, seen, |_| {})
}

fn scan_marker(p: &str, token: &str, seen: &mut Option<Scan>, mut read: impl FnMut(usize)) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let old = seen.take();
    let Ok(mut f) = std::fs::File::open(p) else { return false };
    let Ok(m) = f.metadata() else { return false };
    if !m.is_file() { return false }
    #[cfg(unix)]
    let id = { use std::os::unix::fs::MetadataExt; (m.dev(), m.ino()) };
    #[cfg(windows)]
    // Windows can give a replacement log the old file's creation time.
    // Without an identity we must start the scan afresh.
    let (id, old) = match crate::plat::fs::handle_info(&f) {
        Ok(i) if i.nFileIndexHigh != 0 || i.nFileIndexLow != 0 =>
            ((i.dwVolumeSerialNumber as u64, (i.nFileIndexHigh as u64) << 32 | i.nFileIndexLow as u64), old),
        _ => ((0, 0), None),
    };
    let now = Scan { id, len: m.len(), modified: m.modified().ok() };
    // Bound discovery (including replacement and truncation). Appends resume
    // from the previous end even when more than this limit has arrived.
    let mut pos = now.len.saturating_sub(256 << 20);
    if let Some(prev) = old.filter(|s| s.id == id) {
        if prev.len == now.len && prev.modified.is_some() && prev.modified == now.modified {
            *seen = Some(now);
            return false
        }
        if prev.len == now.len { pos = now.len.saturating_sub(1 << 20); }
        if prev.len < now.len { pos = prev.len.saturating_sub(token.len() as u64); }
    }
    if f.seek(SeekFrom::Start(pos)).is_err() { return false }
    let mut buf = vec![0; 65536 + token.len()];
    let mut carry = 0;
    while pos < now.len {
        let size = (now.len - pos).min(65536) as usize;
        let end = carry + size;
        if f.read_exact(&mut buf[carry..end]).is_err() { return false }
        read(size);
        if String::from_utf8_lossy(&buf[..end]).contains(token) { return true }
        carry = token.len().min(end);
        buf.copy_within(end - carry..end, 0);
        pos += size as u64;
    }
    // On coarse clocks a fresh same-size rewrite can still have the same timestamp.
    let settled = now.modified.is_some_and(|t| t.elapsed().is_ok_and(|d| d >= SCAN_SETTLED));
    *seen = Some(Scan { modified: now.modified.filter(|_| settled), ..now });
    false
}

#[test]
fn r96_file_marker_before_the_tail_and_across_writes() {
    use std::io::Write;
    let dir = crate::plat::tmp::dir("watch-marker");
    let file = dir.join("log");
    let mut seen = None;
    let mut found = || has_token_since(file.to_str().unwrap(), "marker", &mut seen);
    std::fs::write(&file, format!("{}marker{}", "x".repeat(65534), "x".repeat(1<<20))).unwrap();
    assert!(found());
    std::fs::write(&file, "mar").unwrap();
    assert!(!found());
    std::fs::OpenOptions::new().append(true).open(&file).unwrap().write_all(b"ker").unwrap();
    assert!(found());
    std::fs::write(&file, "x".repeat(500)).unwrap();
    assert!(!found());
    std::fs::write(&file, "marker").unwrap();
    assert!(found());
    std::fs::write(&file, "x".repeat(500)).unwrap();
    assert!(!found());
    std::fs::rename(&file,dir.join("previous")).unwrap();
    std::fs::write(&file, format!("marker{}", "x".repeat(700))).unwrap();
    assert!(found());

    let big = dir.join("sparse");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(300 << 20).unwrap();
    let mut seen = None;
    for expected in [256 << 20, 1 << 20, 1 << 20] {
        let mut bytes = 0;
        assert!(!scan_marker(big.to_str().unwrap(), "marker", &mut seen, |n| bytes += n));
        assert_eq!(bytes, expected);
        // Force the next same-size check even on a slow test machine.
        seen.as_mut().unwrap().modified = None;
    }
    let mut bytes = 0;
    std::fs::OpenOptions::new().append(true).open(&big).unwrap().write_all(b"marker").unwrap();
    assert!(scan_marker(big.to_str().unwrap(), "marker", &mut seen, |n| bytes += n));
    assert_eq!(bytes, 12); // appended marker and one marker of overlap

}

#[cfg(test)] #[test] fn ps_says_the_start_as_before_and_a_zombie_is_no_process() {
    let was = |t: &str| t.trim().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)); // `ps -o lstart=` alone, as rows of a hub before have it
    assert_eq!(ps_start("Ss   Sat Dec 26 15:41:45 2026    \n"), Some(Some(was("Sat Dec 26 15:41:45 2026    \n"))));
    assert_eq!(ps_start("Z    Sat Dec 26 15:41:45 2026\n"), Some(None)); assert_eq!(ps_start(""), None);
}
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    const TRICKY_CMD: &str = concat!(
        "X=hello; echo \"brace=${X}\"\n",
        "D=/safe/dir; echo \"path=${D}/y\"\n",
        "echo \"pid=$$\"\n",
        "printf 'spec=%s\\n' '%u/%h/%t/%n/%%'\n",
        "A='single \"q\"'\n",
        "B=\"double 'q' ${A}\"\n",
        "printf 'q1=%s\\nq2=%s\\n' \"$A\" \"$B\"\n",
        "printf 'env=%s\\n' \"${BACKPLANE_WORK_CMD-UNSET}\"\n",
        "printf 'keep_c=%s\\n' \"${c-UNSET}\"\n",
        "cat <<'EOF'\n",
        "heredoc=${UNSET_HEREDOC} $$ %u/%h/%t\n",
        "EOF\n",
        "E=42; exit \"${E}\""
    );

    fn assert_tricky_output(out: &std::process::Output, label: &str) {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(42), "{label}: exit code; stdout={stdout:?} stderr={stderr:?}");
        assert!(stderr.is_empty(), "{label}: unexpected stderr (e.g. systemd-run unset var warning): {stderr:?}");
        let lines: Vec<&str> = stdout.lines().collect();
        assert!(lines.contains(&"brace=hello"), "{label}: ${{X}} expanded away: {stdout:?}");
        assert!(lines.contains(&"path=/safe/dir/y"), "{label}: ${{D}}/y safety pattern broken: {stdout:?}");
        let pid_line = lines.iter().find(|l| l.starts_with("pid=")).copied().unwrap_or("");
        let pid_val = pid_line.strip_prefix("pid=").unwrap_or("");
        assert!(!pid_val.is_empty() && pid_val.chars().all(|c| c.is_ascii_digit()), "{label}: $$ not numeric pid: {pid_line:?} in {stdout:?}");
        assert!(lines.contains(&"spec=%u/%h/%t/%n/%%"), "{label}: % specifiers mangled: {stdout:?}");
        assert!(lines.contains(&"q1=single \"q\""), "{label}: single/double quotes mangled: {stdout:?}");
        assert!(lines.contains(&"q2=double 'q' single \"q\""), "{label}: nested var/quotes mangled: {stdout:?}");
        assert!(lines.contains(&"env=UNSET"), "{label}: BACKPLANE_WORK_CMD leaked into child env: {stdout:?}");
        assert!(lines.contains(&"keep_c=mine"), "{label}: exported env var 'c' was clobbered by wrapper: {stdout:?}");
        assert!(lines.contains(&"heredoc=${UNSET_HEREDOC} $$ %u/%h/%t"), "{label}: heredoc/newlines mangled: {stdout:?}");
    }

    /// Runs `apply_work_cmd` through a mock `systemd-run` that actively expands `${NAME}`, leading
    /// `$NAME`, and `$$` in argv unless `--expand-environment=no` is passed (emulating systemd >= 258
    /// even in containers without a user systemd bus), proving BOTH:
    /// 1) `work_run` (`apply_work_cmd`) is immune across ALL systemd versions (even without the flag), and
    /// 2) `memscope::args_with_opts(..., true)` prevents expansion for non-shell commands too.
    #[tokio::test]
    async fn work_cmd_and_scope_args_resist_systemd_run_expansion() {
        let d = crate::plat::tmp::dir("work-systemd-expand");
        let fake = d.join("systemd-run");
        let script = r#"#!/usr/bin/env python3
import os, re, sys
args = sys.argv[1:]
no_expand = False
i = 0
while i < len(args):
    a = args[i]
    if a == "--":
        i += 1
        break
    if a == "--expand-environment=no":
        no_expand = True
    i += 1
cmd = args[i:]
def expand_arg(s):
    if s.startswith("$") and not s.startswith("${") and not s.startswith("$$"):
        name = s[1:]
        if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name):
            val = os.environ.get(name)
            return None if not val else val
        sys.stderr.write(f"Invalid environment variable name evaluates to an empty string: {name}\n")
        return None
    out = []
    j = 0
    while j < len(s):
        if s[j] == "$":
            if j + 1 < len(s) and s[j + 1] == "$":
                out.append("$"); j += 2; continue
            if j + 1 < len(s) and s[j + 1] == "{":
                k = s.find("}", j + 2)
                if k != -1:
                    name = s[j + 2:k]
                    val = os.environ.get(name, "")
                    if name not in os.environ:
                        sys.stderr.write(f"Referenced but unset environment variable evaluates to an empty string: {name}\n")
                    out.append(val); j = k + 1; continue
        out.append(s[j]); j += 1
    return "".join(out)
if not no_expand:
    expanded = []
    for a in cmd:
        v = expand_arg(a)
        if v is not None:
            expanded.append(v)
    cmd = expanded
os.execvp(cmd[0], cmd)
"#;
        crate::plat::tmp::exe(&fake, script);

        // 1. Even WITHOUT --expand-environment=no (e.g. systemd < 254 or backported expansion),
        //    apply_work_cmd keeps the command out of systemd-run argv completely.
        let wrap_no_flag = crate::memscope::args_with_opts("work", 1, 0, None, None, "bpagent.slice", &[], false);
        let mut c = tokio::process::Command::new(&fake);
        c.args(&wrap_no_flag).arg("sh").env("c", "mine");
        apply_work_cmd(&mut c, TRICKY_CMD, true); c.env(WORK_EXIT_ENV, d.join(EXIT)).env(WORK_ID_ENV, "w-1");
        let out = c.stdin(Stdio::null()).output().await.unwrap();
        assert_tricky_output(&out, "fake expanding systemd-run without --expand-environment=no");

        // 2. With --expand-environment=no (systemd >= 254), arbitrary non-shell argv containing
        //    ${HOME}, ${UNSET}, and $$ is also passed verbatim.
        let wrap_with_flag = crate::memscope::args_with_opts("agent", 1, 1, None, None, "bpagent.slice", &[], true);
        let mut c2 = tokio::process::Command::new(&fake);
        c2.args(&wrap_with_flag).args(["/usr/bin/printf", "%s|%s|%s|%s", "${HOME}", "${UNSET_XYZ}", "$$", "%u/%h/%t"]);
        let out2 = c2.stdin(Stdio::null()).output().await.unwrap();
        assert!(out2.status.success(), "{out2:?}");
        assert!(out2.stderr.is_empty(), "{:?}", String::from_utf8_lossy(&out2.stderr));
        assert_eq!(String::from_utf8_lossy(&out2.stdout), "${HOME}|${UNSET_XYZ}|$$|%u/%h/%t");

        // 3. Real systemd-run --user --scope (when a user systemd bus answers on this Linux host):
        //    verify BOTH without and with --expand-environment=no against the host's real systemd-run.
        let probe = crate::scopeprobe::probe(&|p| std::process::Command::new(p), &[], &[]);
        if probe.ok {
            let prog = crate::scopeprobe::program();
            for no_exp in if probe.no_expand { vec![false, true] } else { vec![false] } {
                let mut real_c = tokio::process::Command::new(&prog);
                real_c.args(crate::scopeprobe::scope_base_args(no_exp)).args(["--", "sh"]).env("c", "mine");
                apply_work_cmd(&mut real_c, TRICKY_CMD, true); real_c.env(WORK_EXIT_ENV, d.join(EXIT)).env(WORK_ID_ENV, "w-1");
                let real_out = real_c.stdin(Stdio::null()).output().await.unwrap();
                assert_tricky_output(&real_out, &format!("real systemd-run (no_expand={no_exp})"));
            }
        }
    }

    /// `bq_scope` in `scripts/lib-buildslot.sh` adds `--expand-environment=no` on systemd >= 254
    /// (so commands run via `BQ_SCOPE` preserve `${VAR}`, `$$`, and `%` specifiers) and omits it on < 254.
    #[tokio::test]
    async fn bq_scope_disables_systemd_run_expansion_when_supported() {
        let lib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/lib-buildslot.sh");
        if !lib.is_file() { return }
        let d = crate::plat::tmp::dir("bq-scope-test");
        let bus = d.join("bus");
        let _listener = std::os::unix::net::UnixListener::bind(&bus).unwrap();

        for (ver, expect_flag) in [(249u32, false), (253, false), (254, true), (259, true)] {
            let bin = d.join(format!("bin-{ver}"));
            std::fs::create_dir_all(&bin).unwrap();
            let fake_sr = bin.join("systemd-run");
            crate::plat::tmp::exe(&fake_sr, format!("#!/bin/sh\necho \"systemd {ver} (test)\"\n"));
            let fake_sc = bin.join("systemctl");
            crate::plat::tmp::exe(&fake_sc, "#!/bin/sh\nexit 0\n");
            let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
            let out = tokio::process::Command::new("bash")
                .args(["-c", ". \"$1\" && bq_scope && printf '%s\\n' \"${BQ_SCOPE[@]}\"", "bash", lib.to_str().unwrap()])
                .env("PATH", path)
                .env("XDG_RUNTIME_DIR", &d)
                .env_remove("BQ_NO_SCOPE")
                .env_remove("BP_ON_BOAT")
                .stdin(Stdio::null())
                .output()
                .await
                .unwrap();
            assert!(out.status.success(), "ver {ver}: {out:?}");
            let args: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect();
            let has = args.iter().any(|a| a == "--expand-environment=no");
            assert_eq!(has, expect_flag, "ver {ver}: BQ_SCOPE={args:?}");
            if expect_flag {
                let p_ne = args.iter().position(|a| a == "--expand-environment=no").unwrap();
                let p_dd = args.iter().position(|a| a == "--").unwrap();
                assert!(p_ne < p_dd, "ver {ver}: --expand-environment=no must precede --: {args:?}");
            }
        }

        // Real host systemd-run check via bq_scope when user systemd answers (skip on Boat builders
        // where BP_ON_BOAT intentionally disables bq_scope to avoid capping the Boat box's bpbuild.slice).
        // Stub systemctl so the test never mutates the host's live bpbuild.slice properties.
        let probe = crate::scopeprobe::probe(&|p| std::process::Command::new(p), &[], &[]);
        if probe.ok && std::env::var_os("BP_ON_BOAT").is_none() {
            let stub_bin = d.join("stub-systemctl");
            std::fs::create_dir_all(&stub_bin).unwrap();
            let stub_sc = stub_bin.join("systemctl");
            crate::plat::tmp::exe(&stub_sc, "#!/bin/sh\nexit 0\n");
            let path = format!("{}:{}", stub_bin.display(), std::env::var("PATH").unwrap_or_default());
            let out = tokio::process::Command::new("bash")
                .args([
                    "-c",
                    ". \"$1\" && bq_scope && \"${BQ_SCOPE[@]}\" sh -c 'X=hello; echo \"${X}|$$|%u/%h/%t\"'",
                    "bash",
                    lib.to_str().unwrap(),
                ])
                .env("PATH", path)
                .env_remove("BQ_NO_SCOPE")
                .env_remove("BP_ON_BOAT")
                .stdin(Stdio::null())
                .output()
                .await
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "real bq_scope failed: stdout={stdout:?} stderr={stderr:?}");
            assert!(stderr.is_empty(), "real bq_scope unexpected stderr: {stderr:?}");
            let line = stdout.trim();
            let parts: Vec<&str> = line.split('|').collect();
            assert_eq!(parts.len(), 3, "real bq_scope output: {stdout:?}");
            assert_eq!(parts[0], "hello", "real bq_scope ${{X}}: {stdout:?}");
            assert!(!parts[1].is_empty() && parts[1].chars().all(|c| c.is_ascii_digit()), "real bq_scope $$: {stdout:?}");
            assert_eq!(parts[2], "%u/%h/%t", "real bq_scope %: {stdout:?}");
        }
    }
}

/// When a scoped job's wrapper ends: counted in its sleeps, in a scope made of plain files.
#[cfg(all(test, target_os = "linux"))]
mod hold_tests {
    use super::*;
    const NONE: &str = "low 0\nhigh 0\nmax 9\noom 1\noom_kill 0\noom_group_kill 0\n";
    const KILL: &str = "low 0\nhigh 0\nmax 9\noom 1\noom_kill 1\noom_group_kill 0\n";
    fn program(p: &std::path::Path, text: &str) { crate::plat::tmp::exe(p, text); }
    /// Its exit code, its sleeps (a `sleep` that only writes down what it was asked, and runs `then`), and whether it said that nothing was killed.
    fn job(cmd: &str, events: Option<&str>, left: bool, then: &str) -> (i32, Vec<String>, bool) {
        let d = crate::plat::tmp::dir("workhold"); let f = |n: &str| d.join(n);
        std::fs::create_dir_all(f("cg/job.scope")).unwrap(); std::fs::create_dir(f("bin")).unwrap();
        std::fs::write(f("own"), "0::/job.scope\n").unwrap();
        std::fs::write(f("cg/job.scope/cgroup.procs"), if left { "1\n" } else { "" }).unwrap();
        if let Some(e) = events { std::fs::write(f("cg/job.scope/memory.events"), e).unwrap() }
        program(&f("bin/sleep"), &format!("#!/bin/sh\ncd '{}'\necho \"$1\" >>slept\n{then}\n", d.display()));
        let sh = SCOPED_WORK_WRAPPER.replace("/proc/self/cgroup", &f("own").to_string_lossy()).replace("/sys/fs/cgroup", &f("cg").to_string_lossy());
        // a path systemd-run would change if it saw it
        let clean = f("${HOME} $$ %h clean");
        let st = std::process::Command::new("sh").args(["-c", &sh]).env(WORK_CMD_ENV, cmd).env(WORK_CLEAN_ENV, &clean).env(WORK_EXIT_ENV, f(EXIT)).env(WORK_ID_ENV, "w-1")
            .env("PATH", format!("{}:/usr/bin:/bin", f("bin").display())).status().unwrap();
        (st.code().unwrap(), std::fs::read_to_string(f("slept")).unwrap_or_default().lines().map(String::from).collect(), clean.exists())
    }
    /// Both wrappers: the code is in the file as the job ends, whole, for its owner alone; a job whose sh is killed leaves none.
    #[test] fn the_exit_code_is_written_by_the_job_itself() {
        use std::os::unix::{fs::PermissionsExt, process::ExitStatusExt};
        for wrap in [SCOPED_WORK_WRAPPER, PLAIN_WORK_WRAPPER] {
            let d = crate::plat::tmp::dir("workexit"); let home = d.join("${HOME} $$ h"); let at = job_dir(&home, "w-1"); std::fs::create_dir_all(&at).unwrap();
            let run = |cmd: &str| { let _ = std::fs::remove_file(at.join(EXIT));
                std::process::Command::new("sh").args(["-c", wrap]).env(WORK_CMD_ENV, cmd).env(WORK_CLEAN_ENV, at.join("clean")).env(WORK_EXIT_ENV, at.join(EXIT)).env(WORK_ID_ENV, "w-1").status().unwrap() };
            for (cmd, code) in [("true", 0), ("exit 7", 7), ("kill -9 $$", 137), ("umask 000; exec false", 1), ("[ -z \"${BACKPLANE_WORK_EXIT+x}${BACKPLANE_WORK_ID+x}${BACKPLANE_WORK_CMD+x}\" ] || exit 9", 0)] {
                assert_eq!((run(cmd).code(), exit_said(&home, "w-1")), (Some(code), Some(code)), "{cmd}");
                assert_eq!(std::fs::metadata(at.join(EXIT)).unwrap().permissions().mode() & 0o777, 0o600); assert!(!at.join("exit.new").exists());
            }
            assert_eq!(run("kill -9 $PPID; sleep 0.2").signal(), Some(9)); assert_eq!(exit_said(&home, "w-1"), None, "killed: no word");
            for other in ["w-2 0\n", "w-1 0", "w-1 \n", "", "w-1 x\n"] { std::fs::write(at.join(EXIT), other).unwrap(); assert_eq!(exit_said(&home, "w-1"), None, "{other:?}") }
            assert!(!wrap.contains("$$") && !wrap.contains("${") && !wrap.contains('%'));
        }
    }
    #[test] fn a_job_with_no_file_for_its_exit_code_writes_none() {
        for wrap in [SCOPED_WORK_WRAPPER, PLAIN_WORK_WRAPPER] {
            let d = crate::plat::tmp::dir("workexit-none");
            let st = std::process::Command::new("sh").args(["-c", wrap]).current_dir(&*d).env(WORK_CMD_ENV, "exit 7").env(WORK_CLEAN_ENV, d.join("clean")).env_remove(WORK_EXIT_ENV).env_remove(WORK_ID_ENV).status().unwrap();
            assert_eq!(st.code(), Some(7)); assert!(!d.join(".new").exists());
        }
    }
    #[test] fn a_job_with_nothing_killed_ends_at_once_whatever_its_exit() {
        for code in [0, 1, 137] { assert_eq!(job(&format!("exit {code}"), Some(NONE), false, ""), (code, vec![], true)) }
    }
    #[test] fn a_kill_holds_the_scope_whatever_the_exit() {
        for code in [0, 137] { assert_eq!(job(&format!("exit {code}"), Some(KILL), false, ""), (code, vec!["0.6".into()], false)) }
    }
    #[test] fn a_count_that_cannot_be_read_holds_the_scope() { assert_eq!(job("exit 3", None, false, ""), (3, vec!["0.6".into()], false)); }
    #[test] fn what_the_command_left_running_is_waited_for_and_not_for_ever() {
        assert_eq!(job("true", Some(NONE), true, ": >cg/job.scope/cgroup.procs"), (0, vec!["0.02".into()], true), "its last process ended: the job does");
        let (code, slept, clean) = job("true", Some(NONE), true, "");
        assert_eq!((code, clean), (0, false)); assert!(slept.len() == 25 && slept.iter().all(|s| s == "0.02"), "{slept:?}");
    }
    #[test] fn a_kill_among_what_was_left_running_is_seen() {
        let then = "printf 'oom_kill 1\\n' >cg/job.scope/memory.events; : >cg/job.scope/cgroup.procs";
        assert_eq!(job("true", Some(NONE), true, then), (0, vec!["0.02".into(), "0.6".into()], false));
    }
    #[test] fn neither_of_the_wrappers_variables_reaches_the_command() {
        assert_eq!(job("[ -z \"${BACKPLANE_WORK_CMD+x}${BACKPLANE_WORK_CLEAN+x}\" ]", Some(NONE), false, ""), (0, vec![], true));
    }
    /// systemd-run reads `$$`, `${x}` and a leading `$x` in what it starts as its own, and `%` is a unit's.
    #[test] fn the_wrapper_has_nothing_systemd_run_would_change() {
        let w = SCOPED_WORK_WRAPPER; assert!(!w.contains("$$") && !w.contains("${") && !w.contains('%') && !w.starts_with('$'), "{w}");
    }
}
