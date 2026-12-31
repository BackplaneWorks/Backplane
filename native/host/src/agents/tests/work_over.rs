//! Watched work over a restart of the hub: how each job ended is told, once, whoever saw the end.
use super::*;

const LAST: &str = "ride.given."; // agents/given.rs
/// A hub on a log and the work folders of `jobs` (id, exit file, output), as the next start after a kill finds them.
async fn on(name: &str, log: &str, jobs: &[(&str, &str, &str)]) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir, PathBuf) {
    let mut sd = dir(&format!("{name}-bin")); script(&sd, "codex", CODEX_STANDIN);
    let home = dir(&format!("{name}-home")); let work = dir(&format!("{name}-work"));
    for (id, exit, out) in jobs { let d = home.join("work").join(id); std::fs::create_dir_all(&d).unwrap(); std::fs::write(d.join("out"), out).unwrap(); if !exit.is_empty() { std::fs::write(d.join("exit"), exit).unwrap() } }
    let log = if log.starts_with("{\"$\":\"ProjectCreated\"") { log.to_string() } else { codex_log(&work) + &had_a_turn() + log };
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap(); let at = home.to_path_buf();
    sd.keep(home); sd.keep(work); (hub, ag, sd, at)
}
/// A thread that runs watched work has had a turn, and its agent a session to go on with.
fn had_a_turn() -> String { [json!({"$":"TurnChanged","thread":T1,"state":"running","at":1700000005}), json!({"$":"SessionSet","id":T1,"session":"cs-1","at":1700000005}), json!({"$":"TurnChanged","thread":T1,"state":"completed","at":1700000006})].iter().map(|e| format!("{e}\n")).collect() }
fn rows(rows: &[String]) -> String { format!("{}\n", json!({"$":"WorkSet","thread":T1,"kind":"watch","rows":rows.join("\n"),"at":1700000020})) }
fn said(ev: &[Value], note: &str) -> Vec<String> { let head = format!("[Backplane] Watched work \"{note}\" ended: "); ev.iter().filter(|e| is(e, "MessagePosted")).filter_map(|e| e["text"].as_str()?.strip_prefix(&head).map(str::to_string)).collect() }
fn given(sd: &Path, what: &str) -> usize { ["argv.log", "stdin.log"].iter().map(|f| std::fs::read_to_string(sd.join(f)).unwrap_or_default().matches(what).count()).sum() }
/// For a failure: the log and what the agent was given.
fn tale(ev: &[Value], sd: &Path) -> String { let mut s: String = ev.iter().rev().take(40).rev().map(|e| e.to_string().chars().take(260).collect::<String>() + "\n").collect(); for f in ["argv.log", "stdin.log"] { s += &format!("{f}: {:?}\n", std::fs::read_to_string(sd.join(f))) } s }
async fn open_rows(ag: &Arc<Agents>) -> usize { ag.tool_work_list(T1).await.1["work"].as_array().unwrap().len() }
async fn quiet(ag: &Arc<Agents>) { let end = Instant::now() + Duration::from_secs(30); while (open_rows(ag).await > 0 || ag.world().await.running(T1)) && Instant::now() < end { tokio::time::sleep(Duration::from_millis(50)).await } assert_eq!(open_rows(ag).await, 0) }
/// A job as a hub before this one left it: alive, with its own exit file; and what reaps it, as init does.
#[cfg(unix)] pub(super) fn left(home: &Path, id: &str, cmd: &str, lock: Option<&std::fs::File>) -> (String, std::thread::JoinHandle<()>) {
    let d = home.join("work").join(id); std::fs::create_dir_all(&d).unwrap(); let out = std::fs::File::create(d.join("out")).unwrap();
    let mut c = std::process::Command::new("sh"); c.args(["-c", work::PLAIN_WORK_WRAPPER]).env(work::WORK_CMD_ENV, cmd).env(work::WORK_EXIT_ENV, d.join("exit")).env(work::WORK_ID_ENV, id).stdout(out).stderr(std::process::Stdio::null());
    crate::plat::proc::own_group(&mut c);
    if let Some(f) = lock { use std::os::{fd::AsRawFd, unix::process::CommandExt}; let fd = f.as_raw_fd(); unsafe { c.pre_exec(move || { libc::fcntl(fd, libc::F_SETFD, 0); Ok(()) }); } }
    let mut child = c.spawn().unwrap(); let ident = work::ident_of(child.id()); (ident, std::thread::spawn(move || { let _ = child.wait(); }))
}

#[tokio::test(flavor = "multi_thread")] async fn what_ended_while_no_hub_ran_is_told_by_its_own_file_and_never_by_a_guess() {
    let dead = "4000000:1"; let ended = |w: &str| format!("{}{w}", bg::ENDED); let r = |id: &str, state: &str, ident: &str| work::row(id, state, &format!("job {id}"), "run", "make", ident, 1700000030);
    let log = rows(&[r("w-ok", "watching", dead), r("w-bad", "watching", dead), r("w-none", "watching", dead), r("w-other", "watching", dead), r("w-torn", "watching", dead), r("w-late", &ended("unknown"), dead),
        r("w-known", &ended("exit 5"), dead), r("w-stop", "cancelling", dead), r("w-new", "launching", "-"), r("w-may", "launching", "-"), r("w-never", "launching", "-")]);
    let jobs = [("w-ok", "w-ok 0\n", "all built\n"), ("w-bad", "w-bad 3\n", "it broke\n"), ("w-none", "", "half way\n"), ("w-other", "w-ok 0\n", ""), ("w-torn", "w-torn 0", ""), ("w-late", "w-late 4\n", "slow\n"),
        ("w-known", "", "five\n"), ("w-stop", "w-stop 0\n", ""), ("w-new", "w-new 6\n", "quick\n"), ("w-may", "", "")];
    let (hub, ag, _sd, home) = on("wo-dead", &log, &jobs).await; quiet(&ag).await; let ev = log_from(&hub, 0).await;
    let unknown = "it ended, outcome unknown (not known to have succeeded)\nit was not running when Backplane started again";
    for (id, want) in [("w-ok", "exit 0\nall built".to_string()), ("w-bad", "exit 3\nit broke".into()), ("w-none", format!("{unknown}\nhalf way")), ("w-other", unknown.into()), ("w-torn", unknown.into()), ("w-late", "exit 4\nslow".into()),
        ("w-known", "exit 5\nfive".into()), ("w-stop", "cancelled".into()), ("w-new", "exit 6\nquick".into()),
        ("w-may", "it ended, outcome unknown (not known to have succeeded)\nBackplane ended as this was being started: it may never have begun".into()),
        ("w-never", "it was not started\nBackplane ended before it could start this. Run it again if it is still wanted.".into())] {
        assert_eq!(said(&ev, &format!("job {id}")), [want], "{id}"); assert!(!home.join("work").join(id).join("exit").exists() , "{id}: told, so its file is gone");
    }
    assert!(hub.setting(&format!("{LAST}{T1}")).await.unwrap_or_default().is_empty(), "their turn is over"); ag.shutdown();
}

/// Killed after any single line of the log from the job's start to the end of the turn that heard of it: told once in the thread, and its agent has it.
#[tokio::test(flavor = "multi_thread")] async fn a_kill_at_any_line_tells_the_end_once() {
    let (hub, ag, _sd, _h) = on("wo-line", "", &[]).await; let from = len(&hub).await;
    let (_, r) = ag.tool_work_run(T1, &json!({"command":"echo built; exit 3","note":"the build"})).await; let id = r["id"].as_str().unwrap().to_string();
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; quiet(&ag).await; let all = log_from(&hub, 0).await; ag.shutdown();
    let raw: Vec<String> = hub.store.range(0, all.len()).unwrap().iter().map(|l| l.to_string()).collect();
    let row_gone = all.iter().rposition(|e| is(e, "WorkSet") && e["rows"] == "").unwrap(); let file = format!("{id} 3\n");
    for n in from + 1..=all.len() {
        let log: String = raw[..n].iter().map(|l| format!("{l}\n")).collect(); let kept = if n <= row_gone { file.as_str() } else { "" };
        let (h2, a2, s2, home) = on(&format!("wo-line-{n}"), &log, &[(&id, kept, "built\n")]).await;
        // the pid of the finished job is free or another process's: its start time tells
        until(&h2, 0, 30, |ev| said(ev, "the build").len() == 1).await; quiet(&a2).await;
        let over = all[..n].iter().any(|e| turn_is(e, "completed") && e["at"].as_u64().unwrap() > 1700000100);
        if !over { let end = Instant::now() + Duration::from_secs(30); while given(&s2, "\"the build\" ended: exit 3") == 0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(50)).await } } quiet(&a2).await; tokio::time::sleep(Duration::from_millis(300)).await;
        let ev = log_from(&h2, 0).await; assert_eq!(said(&ev, "the build"), ["exit 3\nbuilt"], "cut after line {n}: {:?}", &all[n - 1]["$"]);
        if !over { assert!(given(&s2, "\"the build\" ended: exit 3") >= 1, "cut after line {n}: its agent has it: {}\n{}", &raw[n - 1], tale(&ev, &s2)) } else { assert_eq!(given(&s2, "the build"), 0, "cut after line {n}: heard and over") }
        assert!(!home.join("work").join(&id).join("exit").exists()); a2.shutdown();
    }
}

/// Two hubs killed within one second count their message ids from 1 both: the cut turn goes on all the same, and so does what waits for it.
#[tokio::test(flavor = "multi_thread")] async fn a_second_start_in_the_same_second_still_goes_on() {
    let now = now_s(); let mut log = String::new();
    for s in 0..8 { for n in 1..6 { log += &format!("{}\n", json!({"$":"MessagePosted","thread":T1,"msg":format!("c{}-{n}", now + s),"role":"user","text":"an earlier start said this","at":now})) } }
    log += &format!("{}\n", json!({"$":"TurnChanged","thread":T1,"state":"running","at":now})); log += &rows(&[work::row("w-q", "watching", "job w-q", "run", "make", "4000000:1", 0)]);
    let (hub, ag, sd, _h) = on("wo-second", &log, &[("w-q", "w-q 0\n", "fine\n")]).await;
    until(&hub, 0, 30, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().unwrap_or("").starts_with(world::CARRY_TEXT)) && !said(ev, "job w-q").is_empty()).await; quiet(&ag).await;
    // the job's end can steer the turn and stop the stand-in before it wrote its first line: the one started then is given that text again (given.rs)
    assert_eq!(said(&log_from(&hub, 0).await, "job w-q"), ["exit 0\nfine"]); assert!(given(&sd, world::CARRY_TEXT) >= 1, "{}", tale(&log_from(&hub, 0).await, &sd)); ag.shutdown();
}

/// A job taken over alive: its lock is let go as it ends and not before, its time limit and Cancel work, and one past its limit is still told.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn a_job_taken_over_keeps_its_lock_its_limit_and_its_cancel() {
    let mut sd = dir("wo-live-bin"); script(&sd, "codex", CODEX_STANDIN); let home = dir("wo-live-home"); let wk = dir("wo-live-work"); let go = wk.join("go");
    let flock = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(home.join("bp-x.lock")).unwrap(); assert!(crate::plat::hub::lock(&flock));
    let wait = format!("until [ -e '{}' ]; do sleep 0.05; done", go.display());
    let (held, _a) = left(&home, "w-held", &format!("{wait}; sleep 30 & echo done; exit 4"), Some(&flock)); drop(flock); // it leaves a process behind that has the lock's file open
    let (stubborn, b) = left(&home, "w-cut", "trap '' TERM; exec sleep 60", None); let (late, _c) = left(&home, "w-late", &format!("{wait}; exit 2"), None); let (slow, _d) = left(&home, "w-slow", &format!("echo so far; {wait}; exit 0"), None);
    let r = |id: &str, state: &str, ident: &str, dl: u64| work::row(id, state, &format!("job {id}"), "run", "make", ident, dl);
    let party = |id: &str| json!({"id":id,"kind":"work","thread":T1,"note":"","since":1700000020,"lease":0});
    let log = codex_log(&wk) + &rows(&[r("w-held", "watching", &held, 0), r("w-cut", "watching", &stubborn, 0), r("w-late", &format!("{}unknown", bg::ENDED), &late, 1700000030), r("w-slow", "watching", &slow, now_s() + 2), work::row("w-next", "waiting for lock x (1st)", "job w-next", "run", "echo mine", "-", 0)])
        + &format!("{}\n{}\n", json!({"$":"SettingSet","key":"locks.names","value":"x","at":1700000020}), json!({"$":"LockChanged","name":"x","lock":{"holder":party("w-held"),"waiters":[party("w-next")],"ready":true},"at":1700000020}));
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap(); let from = 0;
    until(&hub, from, 20, |ev| !said(ev, "job w-slow").is_empty()).await;
    assert_eq!(ag.lock_parties("x").await.0, "w-held", "its lock stays with it"); assert!(ag.tool_work_cancel(T1, &json!({"id":"w-cut"})).await.0);
    until(&hub, from, 30, |ev| !said(ev, "job w-cut").is_empty()).await; assert!(!work::ident_alive(&stubborn), "not said to be over before it is");
    std::fs::write(&go, "").unwrap(); quiet(&ag).await; let ev = log_from(&hub, from).await;
    assert_eq!(said(&ev, "job w-slow"), ["timed out, still running, outcome unknown\nso far", "exit 0\nso far"]); assert_eq!(said(&ev, "job w-late"), ["exit 2"]); assert_eq!(said(&ev, "job w-cut"), ["cancelled"]); assert!(b.is_finished());
    assert_eq!(said(&ev, "job w-held"), ["exit 4\ndone"]); assert_eq!(said(&ev, "job w-next"), ["exit 0\nmine"], "the next in line had the lock");
    let at = |f: &dyn Fn(&Value) -> bool| ev.iter().position(f).unwrap();
    assert!(at(&|e| is(e, "LockChanged") && e["lock"]["holder"]["id"] == "w-next") > at(&|e| is(e, "MessagePosted") && e["text"].as_str().unwrap().contains("so far")));
    ag.shutdown(); sd.keep(home); sd.keep(wk);
}

/// Rows that hubs before kept for good: long past their limit, their process gone. They go without a word; only an exit code, or a limit just passed, is still news.
#[tokio::test(flavor = "multi_thread")] async fn rows_long_past_their_limit_go_without_a_word_or_a_turn() {
    let sd = dir("wo-old-bin"); perf_standin(&sd, 1); let home = dir("wo-old-home"); let wk = dir("wo-old-work"); let old = now_s() - 40 * 86_400; let unknown = format!("{}unknown", bg::ENDED);
    let mut log = base_log(&wk, 33, ""); let ids: Vec<String> = lines_of(&log).iter().filter(|e| is(e, "ThreadCreated")).map(|e| e["id"].as_str().unwrap().to_string()).collect(); assert_eq!(ids.len(), 33);
    let job = |id: &str, dl: u64| work::row(id, &unknown, &format!("job {id}"), "run", "make", "4000000:1", dl);
    for (i, th) in ids.iter().enumerate() {
        let v = match i { 30 => vec![job("w-code", old)], 31 => vec![job("w-hour", now_s() - 3600)],
            32 => vec![work::row("w-pid", &unknown, "job w-pid", "pid", &std::process::id().to_string(), "-", old), work::row("w-file", &unknown, "job w-file", "file", "/nowhere", "w-file", old)], // the pid is another process's by now
            _ => vec![job(&format!("w-{i}-a"), old), job(&format!("w-{i}-b"), old)] };
        for e in [json!({"$":"TurnChanged","thread":th,"state":"running","at":old}), json!({"$":"TurnChanged","thread":th,"state":"completed","at":old}), json!({"$":"WorkSet","thread":th,"kind":"watch","rows":v.join("\n"),"at":old})] { log += &format!("{e}\n") }
    }
    let was = lines_of(&log).len(); std::fs::write(home.join("events.jsonl"), log).unwrap(); let d = home.join("work/w-code"); std::fs::create_dir_all(&d).unwrap(); std::fs::write(d.join("exit"), "w-code 3\n").unwrap(); std::fs::write(d.join("out"), "late\n").unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
    until(&hub, was, 30, |ev| ev.iter().filter(|e| is(e, "TurnChanged") && e["state"] == "completed").count() >= 2).await; tokio::time::sleep(Duration::from_millis(1500)).await;
    let ev = log_from(&hub, was).await; assert!(ag.world().await.watch_nonempty.is_empty(), "every row is gone");
    let mut told: Vec<(&str, &str)> = ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "system").map(|e| (e["thread"].as_str().unwrap(), e["text"].as_str().unwrap())).collect(); told.sort();
    assert_eq!(told.iter().map(|x| x.0).collect::<Vec<_>>(), { let mut v = vec![ids[30].as_str(), ids[31].as_str()]; v.sort(); v }, "{told:?}");
    assert!(told.iter().any(|x| x.1.contains("\"job w-code\" ended: exit 3\nlate")) && told.iter().any(|x| x.1.contains("\"job w-hour\" ended: it ended, outcome unknown")), "{told:?}");
    let mut turns: Vec<&str> = ev.iter().filter(|e| turn_is_running(e)).map(|e| e["thread"].as_str().unwrap()).collect(); turns.sort(); turns.dedup(); assert_eq!(turns.len(), 2, "{turns:?}");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2); for th in &ids[..30] { assert_eq!(ev.iter().filter(|e| is(e, "WorkSet") && e["thread"] == th.as_str()).count(), 1, "one commit a thread") }
    ag.shutdown();
}
fn turn_is_running(e: &Value) -> bool { is(e, "TurnChanged") && e["state"] == "running" }

/// The system not saying is not an end: the job, its row and its lock stay, and a Cancel waits for an answer. A pid that is another process's now is an end, and that process is not touched.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn a_read_that_fails_ends_nothing_and_another_process_is_not_killed() {
    let mut sd = dir("wo-read-bin"); script(&sd, "codex", CODEX_STANDIN); let home = dir("wo-read-home"); let wk = dir("wo-read-work");
    let (a, _a) = left(&home, "w-unread", "exec sleep 60", None); let (b, _b) = left(&home, "w-other", "exec sleep 60", None); let (c, _c) = left(&home, "w-stop", "exec sleep 60", None);
    let pid = |i: &str| i.split(':').next().unwrap().parse::<u32>().unwrap(); let fake = |i: &str, r: Option<Result<Option<u64>, ()>>| { let mut m = work::FAKE_READ.lock().unwrap(); match r { Some(r) => { m.insert(pid(i), r); } None => { m.remove(&pid(i)); } } };
    for i in [&a, &b, &c] { fake(i, Some(Err(()))) }
    let r = |id: &str, ident: &str| work::row(id, "watching", &format!("job {id}"), "run", "make", ident, 0); let party = json!({"id":"w-unread","kind":"work","thread":T1,"note":"","since":1700000020,"lease":0});
    let log = codex_log(&wk) + &had_a_turn() + &rows(&[r("w-unread", &a), r("w-other", &b), r("w-stop", &c)])
        + &format!("{}\n{}\n", json!({"$":"SettingSet","key":"locks.names","value":"x","at":1700000020}), json!({"$":"LockChanged","name":"x","lock":{"holder":party,"waiters":[],"ready":true},"at":1700000020}));
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap(); assert!(ag.tool_work_cancel(T1, &json!({"id":"w-stop"})).await.0);
    tokio::time::sleep(Duration::from_millis(4500)).await; let real = |i: &str| crate::plat::proc::exists(pid(i));
    assert_eq!(open_rows(&ag).await, 3); assert_eq!(ag.lock_parties("x").await.0, "w-unread"); assert!(real(&a) && real(&b) && real(&c), "nothing was killed on a read that failed");
    fake(&b, Some(Ok(Some(1)))); fake(&c, None);
    let ev = until(&hub, 0, 30, |ev| !said(ev, "job w-other").is_empty() && !said(ev, "job w-stop").is_empty()).await;
    assert!(said(&ev, "job w-other")[0].starts_with("it ended, outcome unknown")); assert_eq!(said(&ev, "job w-stop"), ["cancelled"]);
    tokio::time::sleep(Duration::from_millis(500)).await; assert!(real(&b), "that pid is another process now: not ours to kill"); assert!(!work::ident_alive(&c)); assert!(said(&ev, "job w-unread").is_empty());
    fake(&a, None); fake(&b, None); crate::plat::proc::kill_group(pid(&b), crate::plat::proc::KILL); assert!(ag.tool_work_cancel(T1, &json!({"id":"w-unread"})).await.0);
    until(&hub, 0, 30, |ev| said(ev, "job w-unread") == ["cancelled"]).await; quiet(&ag).await; assert_eq!(ag.lock_parties("x").await.0, ""); ag.shutdown(); sd.keep(home); sd.keep(wk);
}

/// A project whose drive went, on a hub of two workers. The hub starts without its folder. Messages into four of its threads: each stands in its thread at once,
/// the other project's too, then the thread says that the folder does not answer, and the turns' ends hold nobody either. A new thread's worktree is made once
/// the drive is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn a_silent_project_keeps_no_message_and_no_start_waiting() {
    use crate::files::reach::tests::{silence, silent, WAIT};
    let bin = dir("sm-bin"); script(&bin, "claude", "#!/bin/sh\ncat > /dev/null\n"); let gone = dir("sm-gone"); let x = gone.to_string_lossy().into_owned();
    std::fs::write(gone.join("b.kicad_pro"), "{}").unwrap(); std::fs::write(gone.join("b.kicad_pcb"), "(kicad_pcb)").unwrap();
    for a in [&["init", "-q", "-b", "main"][..], &["add", "."], &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-qm", "1"]] { assert!(std::process::Command::new("git").args(a).current_dir(&*gone).status().unwrap().success()) }
    let known = String::from_utf8(std::process::Command::new("git").args(["rev-parse", "HEAD"]).current_dir(&*gone).output().unwrap().stdout).unwrap();
    let away: Vec<String> = (0..4).map(|i| format!("t170000999{i}-9")).collect(); let fresh = "t1700009998-9"; let tree = "t1700009997-9"; let none = format!("{x}-none");
    let mut more = format!("{}\n{}\n", json!({"$":"ProjectCreated","id":"p2","title":"away","root":x,"at":1700000000}), json!({"$":"ProjectCreated","id":"p3","title":"none","root":none,"at":1700000000}));
    for th in away.iter().map(String::as_str).chain([fresh]) { more += &format!("{}\n{}\n", json!({"$":"ThreadCreated","id":th,"project":"p2","title":"Away","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000009}), json!({"$":"SettingSet","key":format!("kicad.main.{th}"),"value":"on","at":1700000009})) }
    more += &format!("{}\n", json!({"$":"ThreadCreated","id":tree,"project":"p2","title":"Tree","env":"worktree","branch":"own","worktree":"","provider":"claude","model":"","at":1700000009}));
    // (a hub whose workers are all held runs no timer either: the folder is let go from outside then, and the times say it)
    let quiet = Arc::new(std::sync::Mutex::new(Some(silence(&x)))); let (over, late) = std::sync::mpsc::channel::<()>();
    { let quiet = quiet.clone(); std::thread::spawn(move || if late.recv_timeout(WAIT * 10).is_err() { quiet.lock().unwrap().take(); }); }
    let (hub, ag, _home, _work) = start("sm", |w| base_log(w, 1, &more), |_| Cli::standin(&bin)).await;
    assert!(silent(&x), "the hub started only once the folder was back"); assert_eq!(hub.setting("projects.missing").await.unwrap_or_default(), " p3 ", "the folder that is not there, and not the silent one");
    hub.commit(&crate::files::history_guard::setting("git.history.p2", known.trim())).await.unwrap();
    let send = |th: &str, n: usize| { let (ag, th) = (ag.clone(), th.to_string()); tokio::spawn(async move { let _ = ag.deliver_person(&th, &format!("m{n}-{th}"), "hello", vec![]).await; }); };
    let posted = |ev: &[Value]| ev.iter().filter(|e| is(e, "MessagePosted") && e["text"] == "hello").count();
    let from = len(&hub).await; let t = Instant::now(); for th in away.iter().map(String::as_str).chain([T1]) { send(th, 1) }
    let ev = until(&hub, from, 10, |ev| posted(ev) == 5).await; let took = t.elapsed(); assert!(posted(&ev) == 5 && silent(&x) && took < WAIT, "{} of 5 after {took:?}", posted(&ev));
    assert!(!crate::files::git::started(&x).iter().any(|a| a.iter().any(|v| v=="cat-file")));
    let t = Instant::now(); crate::commands::worktree::again(&hub, fresh, &x, "", ""); assert!(t.elapsed() < WAIT / 2, "{:?}", t.elapsed());
    // a thread that has to have a worktree is refused with the reason: it must not start in the project's own folder should the drive be back a moment later
    let e = ag.deliver_person(tree, "m-tree", "own tree", vec![]).await.unwrap_err(); assert!(e.contains("does not answer") && silent(&x), "{e}");
    let told = |ev: &[Value]| away.iter().all(|th| ev.iter().any(|e| e["thread"] == th.as_str() && is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|s| s.contains("does not answer"))) && ev.iter().any(|e| e["thread"] == th.as_str() && is(e, "TurnChanged") && e["state"] != "running"));
    let ev = until(&hub, from, 20, |ev| told(ev)).await; assert!(told(&ev) && silent(&x), "{ev:?}");
    // their ends too: what a turn's end does with the design files of a hardware project asks first
    for th in &away { let (ag, th) = (ag.clone(), th.clone()); tokio::spawn(async move { ag.design_turn_end(&th).await }); } tokio::time::sleep(Duration::from_millis(300)).await;
    let from = len(&hub).await; let t = Instant::now(); send(T1, 2); let ev = until(&hub, from, 10, |ev| posted(ev) == 1).await; assert!(posted(&ev) == 1 && silent(&x) && t.elapsed() < WAIT, "{:?}", t.elapsed());
    let made = |ev: &[Value]| ev.iter().any(|e| is(e, "WorktreeSet") && e["id"] == fresh); assert!(!made(&log_from(&hub, 0).await));
    let _ = over.send(()); quiet.lock().unwrap().take();
    let ev = until(&hub, 0, 20, |ev| made(ev)).await; assert!(made(&ev), "no worktree once the drive was back: {ev:?}");
    assert!(!ev.iter().any(|e| e["thread"] == tree && is(e, "TurnChanged")), "started without its worktree"); ag.shutdown();
}
