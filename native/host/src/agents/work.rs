//! Watched work: `work_run` starts a shell command Backplane owns, `work_watch` watches a pid or a file, `work_list`, `work_cancel`, `work_unwatch`.
//! The rows are the thread's `watch` WorkSet, the end is told to the thread as a system message (Watch.text) and wakes it, a command's output goes to
//! `<home>/work/<id>/out`. work_run's `lock` is locks.rs: the row waits for its grant, the job holds the lock until it ends. Not here yet: wake subscriptions on work (`wake_on` kind work). A command is its own process group and
//! survives a restart of the hub: its row keeps `pid:starttime` in the ident field, and at start it is watched again (cancel still reaches its group); when it is gone, or the pid is another
//! process now, it ends with the outcome unknown. On a copy of a log all of this is off: the tools are refused and nothing is re-armed.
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
/// Outer POSIX `sh` wrapper for scoped `work_run` jobs: reads the command from `WORK_CMD_ENV` into
/// positional parameter `$1` (so no exported shell variable like `c` is clobbered), unsets
/// `WORK_CMD_ENV` before invoking the inner `sh`, and after its exit keeps the scope only while it is needed:
/// - a kill for memory counted there (the kernel counts it before it kills), or a count it cannot read: 0.6 s, so
///   `memscope::watch` can observe it;
/// - a process the command left running, whose output may still come: until it ends, about 0.6 s at most;
/// - neither: it writes `WORK_CLEAN_ENV`'s file and ends at once. The processes are read before the count: none left
///   means the count is final. Builtins only: a helper would be one more process in the scope.
///
/// Contains no `${...}`, `$$`, `%`, or leading `$` so
/// `systemd-run` never rewrites it on any systemd version.
pub(crate) const SCOPED_WORK_WRAPPER: &str = r#"set -- "$BACKPLANE_WORK_CMD" "$BACKPLANE_WORK_CLEAN"; unset BACKPLANE_WORK_CMD BACKPLANE_WORK_CLEAN; sh -c -- "$1"; e=$?; g=; i=0; read -r me p </proc/self/stat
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
/// directly via `-c -- <cmd>` when unscoped).
pub(crate) fn apply_work_cmd(c: &mut tokio::process::Command, cmd: &str, scoped: bool) {
    if scoped {
        c.env(WORK_CMD_ENV, cmd).args(["-c", SCOPED_WORK_WRAPPER]);
    } else {
        c.env_remove(WORK_CMD_ENV).args(["-c", "--", cmd]);
    }
}

pub struct Ctl { pub stop: watch::Sender<bool> }
/// What a copy of a log says to every work tool (SIDE-BY-SIDE.md): nothing is launched, watched or re-armed there.
pub const COPY_LINE: &str = "watched work is off on a copy of a log (BACKPLANE_COPY=1): nothing is started or watched here";
/// A process's start time (clock ticks since boot, /proc/<pid>/stat field 22): with the pid it names one process, so a reused pid is not mistaken for it (Watch.ident).
#[cfg(target_os = "linux")]
pub fn start_time(pid: u32) -> Option<u64> { let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?; let rest = s.rsplit_once(')')?.1; rest.split_whitespace().nth(19)?.parse().ok() }
/// No /proc: `ps -o lstart=` names the start second (the text is hashed); a pid that is not there prints nothing.
#[cfg(all(unix, not(target_os = "linux")))]
pub fn start_time(pid: u32) -> Option<u64> {
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "ps").args(["-o", "lstart=", "-p", &pid.to_string()]).env("LC_ALL", "C").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    let t = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if !o.status.success() || t.is_empty() { return None }
    Some(t.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)))
}
/// Windows: the process's creation time.
#[cfg(windows)]
pub fn start_time(pid: u32) -> Option<u64> { crate::plat::proc::start_time(pid) }
pub fn ident_of(pid: u32) -> String { start_time(pid).map_or_else(|| "-".into(), |st| format!("{pid}:{st}")) }
/// Whether the process an ident names is still that process.
pub fn ident_alive(ident: &str) -> bool { let Some((p, st)) = ident.split_once(':') else { return false }; match (p.parse::<u32>(), st.parse::<u64>()) { (Ok(p), Ok(st)) => start_time(p) == Some(st), _ => false } }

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
        let dir: PathBuf = self.hub.cfg.home.join("work").join(&id); let _ = std::fs::create_dir_all(&dir);
        let outp = dir.join("out"); let _ = std::fs::write(dir.join("cmd"), &cmd);
        let (so, se) = match std::fs::File::create(&outp).and_then(|f| f.try_clone().map(|g| (f, g))) { Ok(x) => x, Err(e) => { self.work_end(&th, &id, "gone", &format!("could not open the output file: {e}")).await; return } };
        // in a memory scope of its own (memscope.rs), the command in an inner sh: after a kill the outer one keeps the scope there until its watcher
        // has looked (a fast eater's sh ends with it, and the scope with them); else it says so in `clean` and ends (SCOPED_WORK_WRAPPER)
        let clean = dir.join("clean");
        let make = |scope: Option<Vec<String>>| { let scoped = scope.is_some();
            if !scoped { use std::io::Seek; let _ = so.set_len(0); let _ = (&so).seek(std::io::SeekFrom::Start(0)); } // a failed scope's words are not the job's output
            let mut c = crate::proc::tokio_cmd_in(crate::proc::Kind::Shell, "sh", scope); crate::memscope::raise_oom(&mut c);
            apply_work_cmd(&mut c, &cmd, scoped); if scoped { c.env(WORK_CLEAN_ENV, &clean); }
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
        { let _g = self.work_lock.lock().await; let rows = self.rows_of(&th).await;
          if let Some(l) = rows.iter().find(|l| bg::field(l, 0) == bg::clean(&id)) { if bg::doing(l) == "launching" { // only this row, only if it is still launching (a cancel meanwhile keeps "cancelling")
              let nr: Vec<String> = rows.iter().map(|x| if bg::field(x, 0) == bg::clean(&id) { row(&id, "watching", &bg::work_title(x), "run", &target(x), &ident_of(pid), deadline(x)) } else { x.clone() }).collect(); self.put_rows(&th, &nr).await } } }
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
        let word = if std::fs::remove_file(&clean).is_ok() { None } else { tokio::time::sleep(Duration::from_millis(150)).await; killed.lock().unwrap_or_else(|e| e.into_inner()).take() };
        let detail = match word { Some(w) => format!("{w}\n{}", tail(&outp)), None => tail(&outp) };
        self.work_end(&th, &id, &status, &detail).await;
    }
    /// Watch.end: the row is dropped and the thread told once (a timeout keeps the row, ended with the outcome unknown).
    pub async fn work_end(self: &Arc<Self>, th: &str, id: &str, status: &str, detail: &str) {
        let mut tells = vec![];
        let work_say: Option<String> = {
            let _g = self.work_lock.lock().await;
            let timeout = status == "timeout"; let held = self.lock_of(id).await;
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
                    let (rows, say) = if timeout { (bg::end(&rows, id, "unknown"), text(&note, "timed out, still running, outcome unknown", detail)) } else { (bg::drop(&rows, id), text(&note, &word(status, cancelling), detail)) };
                    if !timeout { self.works.lock().unwrap_or_else(|e| e.into_inner()).remove(id); }
                    self.put_rows(th, &rows).await;
                    Some(say)
                }
            } else { None }
        };
        self.flush_lock_tells(tells).await;
        if let Some(say) = work_say { self.work_tell(th, say).await; }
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
    pub(super) async fn work_tell(self: &Arc<Self>, th: &str, say: String) {
        let (live, interrupted) = { let w = self.world().await; (w.threads.get(th).map_or(false, |t| !t.archived && !t.deleted), w.threads.get(th).map_or(false, |t| t.turn == "interrupted")) };
        if !live { return }
        let msg = format!("t:backplane:{}", hub_id("l", now_s(), self.seq_n()));
        if interrupted { self.commit_events(vec![json!({"$":"MessagePosted","thread":th,"msg":msg,"role":"system","text":say,"at":now_s()})]).await }
        else { let _ = self.inbound("system", th, &msg, &say, ("backplane".into(), "system".into(), "work".into()), vec![]).await; }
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
        self.spawn_poll(thread.into(), id.clone(), k.clone(), tgt, dl, if k == "file" { id.clone() } else { "-".into() });
        (true, json!({"id":id,"token":id,"next":if k == "file" { "Make the work write the token into the file when it is done, then end your turn." } else { "End your turn: you will be woken when it ends." }}))
    }
    fn spawn_poll(self: &Arc<Self>, th: String, id: String, kind: String, target: String, dl: u64, ident: String) {
        let (tx, mut stop) = watch::channel(false); self.works.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), Ctl { stop: tx }); let me = self.clone();
        tokio::spawn(async move {
            let mut noted = dl == 0; let mut scanned = None;
            loop {
                tokio::select! { r = stop.changed() => {
                    if r.is_ok() && *stop.borrow() && kind == "run" { if let Some(p) = ident.split(':').next().and_then(|x| x.parse::<i32>().ok()) { if ident_alive(&ident) && p > 1 { crate::plat::proc::kill_group(p as u32, crate::plat::proc::TERM); tokio::spawn(async move { tokio::time::sleep(Duration::from_secs(3)).await; crate::plat::proc::kill_group(p as u32, crate::plat::proc::KILL); }); } } } // a re-armed command: cancel reaches its group
                    me.work_end(&th, &id, "gone", "").await; return } _ = tokio::time::sleep(Duration::from_secs(1)) => {} }
                let done = match kind.as_str() { "run" => !ident_alive(&ident), "pid" => target.parse::<i32>().map_or(true, |p| p <= 0 || !crate::plat::proc::exists(p as u32)), _ => has_token_since(&target, &id, &mut scanned) };
                if done { me.work_end(&th, &id, if kind == "file" { "found" } else { "gone" }, "").await; return }
                if !noted && now_s() >= dl { noted = true; me.work_end(&th, &id, "timeout", "").await }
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
                    if let Some((name, lk)) = self.lock_of(&id).await { if lk.owner() == id { self.lock_free(&name, &id, &mut tells).await; } else { self.lock_leave(&name, &id).await; } }
                    self.put_rows(thread, &bg::drop(&self.rows_of(thread).await, &id)).await;
                    work_say = Some(text(&bg::work_title(&l), "cancelled", ""));
                    (true, json!({"id":id,"state":"cancelled"}))
                }
                Some(l) if !bg::ended(&l) => {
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
    /// At start (Watch.rearm): every open row is watched again. A `run` command is its own process group and may have outlived the hub: its `pid:starttime` ident is watched (cancel reaches its group);
    /// gone, or another process now, it ends with the outcome unknown. Nothing happens on a copy of a log (the rows stay as they are, nothing is polled or delivered).
    pub async fn work_rearm(self: &Arc<Self>) {
        if crate::copy::on() { return }
        let raw: Vec<(String, String)> = {
            let w = self.world().await;
            w.watch_nonempty.iter().map(|(th, v)| (th.clone(), v.clone())).collect()
        };
        let all: Vec<(String, Vec<String>)> = raw.into_iter().map(|(th, v)| (th, bg::lines(&v))).collect();
        for (th, rows) in all { for l in rows.iter().filter(|l| !bg::ended(l)) {
            if locks::queued_row(&bg::doing(l)) { continue } // it never started: it waits for its grant
            let id = bg::field(l, 0); let (k, ident) = (kind(l), bg::field(l, 7));
            if k == "run" && !ident_alive(&ident) { self.work_end(&th, &id, "gone", "it was not running when Backplane started again").await; continue }
            self.spawn_poll(th.clone(), id, k, target(l), deadline(l), ident);
        } }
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
/// `has_token` for a watch that asks every second: a file with the size and time of the last read that did not find the token is not read again
/// (a stat instead of up to 1 MiB read and searched each second for every file watch). `seen` is that last read, kept only once the file had settled.
fn has_token_since(p: &str, token: &str, seen: &mut Option<(u64, std::time::SystemTime)>) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    if seen.is_some() {
        let Ok(m) = std::fs::metadata(p) else { *seen = None; return false };
        if m.modified().ok().map(|t| (m.len(), t)) == *seen { return false }
    }
    let Ok(mut f) = std::fs::File::open(p) else { *seen = None; return false }; let meta = f.metadata().ok();
    let len = meta.as_ref().map_or(0, |m| m.len()); let at = meta.and_then(|m| m.modified().ok()).map(|t| (len, t));
    if at.is_some() && at == *seen { return false }
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(1 << 20))); let mut b = Vec::with_capacity(len.min(1 << 20) as usize); let _ = f.take(1 << 20).read_to_end(&mut b);
    let found = String::from_utf8_lossy(&b).contains(token);
    *seen = at.filter(|(_, t)| !found && t.elapsed().map_or(false, |d| d >= SCAN_SETTLED));
    found
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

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
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A parallel test thread's fork may briefly hold the newly written script open (ETXTBSY).
        for _ in 0..200 {
            match std::process::Command::new(&fake).args(["--", "true"]).stdout(Stdio::null()).stderr(Stdio::null()).status() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => std::thread::sleep(Duration::from_millis(10)),
                _ => break,
            }
        }

        // 1. Even WITHOUT --expand-environment=no (e.g. systemd < 254 or backported expansion),
        //    apply_work_cmd keeps the command out of systemd-run argv completely.
        let wrap_no_flag = crate::memscope::args_with_opts("work", 1, 0, None, None, "bpagent.slice", &[], false);
        let mut c = tokio::process::Command::new(&fake);
        c.args(&wrap_no_flag).arg("sh").env("c", "mine");
        apply_work_cmd(&mut c, TRICKY_CMD, true);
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
                apply_work_cmd(&mut real_c, TRICKY_CMD, true);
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
            std::fs::write(&fake_sr, format!("#!/bin/sh\necho \"systemd {ver} (test)\"\n")).unwrap();
            std::fs::set_permissions(&fake_sr, std::fs::Permissions::from_mode(0o755)).unwrap();
            let fake_sc = bin.join("systemctl");
            std::fs::write(&fake_sc, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&fake_sc, std::fs::Permissions::from_mode(0o755)).unwrap();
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
            std::fs::write(&stub_sc, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&stub_sc, std::fs::Permissions::from_mode(0o755)).unwrap();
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
    use std::os::unix::fs::PermissionsExt;
    const NONE: &str = "low 0\nhigh 0\nmax 9\noom 1\noom_kill 0\noom_group_kill 0\n";
    const KILL: &str = "low 0\nhigh 0\nmax 9\noom 1\noom_kill 1\noom_group_kill 0\n";
    fn program(p: &std::path::Path, text: &str) { std::fs::write(p, text).unwrap(); std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap(); }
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
        let st = std::process::Command::new("sh").args(["-c", &sh]).env(WORK_CMD_ENV, cmd).env(WORK_CLEAN_ENV, &clean)
            .env("PATH", format!("{}:/usr/bin:/bin", f("bin").display())).status().unwrap();
        (st.code().unwrap(), std::fs::read_to_string(f("slept")).unwrap_or_default().lines().map(String::from).collect(), clean.exists())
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
