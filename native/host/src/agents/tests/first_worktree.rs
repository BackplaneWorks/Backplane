//! A new thread's first message and the worktree that is still being made: no agent starts before the job has ended, and never in the project folder instead.
//! The checks are on order and counts: how many agents ran, in which folder, what the log says before what.
use super::*;
use crate::commands::worktree::{making, spawn_with, Making};

/// Says where it runs and what it was sent. While `$REC.hold` is there it answers nothing (`W::hold`).
const CLAUDE: &str = r#"#!/bin/sh
echo "START $(cygpath -w "$PWD" 2>/dev/null || pwd -W 2>/dev/null || pwd -P)" >> "$REC"
sid="s-$$"
while IFS= read -r line; do
  case "$line" in *'"type":"user"'*)
    printf 'USER %s\n' "$line" >> "$REC"
    [ ! -e "$REC.hold" ] || sleep 20
    printf '%s\n' '{"type":"system","subtype":"init","session_id":"'"$sid"'","cwd":"/tmp","tools":["Bash"],"model":"fake","permissionMode":"default"}'
    printf '%s\n' '{"type":"assistant","message":{"id":"m'"$$"'","role":"assistant","content":[{"type":"text","text":"ok"}]},"session_id":"'"$sid"'"}'
    printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"'"$sid"'","modelUsage":{"fake":{"contextWindow":200000}}}' ;;
  esac
done
"#;
struct W { hub: Arc<Hub>, ag: Arc<Agents>, rec: PathBuf, work: crate::plat::tmp::TempDir, _d: [crate::plat::tmp::TempDir; 2] }
fn git(d: &Path, a: &[&str]) { let o = std::process::Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "init.defaultBranch=main"]).args(a).current_dir(d).output().unwrap(); assert!(o.status.success(), "git {a:?}: {}", String::from_utf8_lossy(&o.stderr)); }
/// A project (a repository with one commit when `repo`) with one thread made for a worktree and none yet, as `thread.create` logs it.
async fn w(name: &str, provider: &str, repo: bool, extra: &str) -> W {
    let bin = dir(&format!("{name}-bin")); let rec = bin.join("rec"); let env = format!("\nexport REC={}\n", crate::plat::fs::script_path(&rec));
    script(&bin, "claude", &CLAUDE.replacen('\n', &env, 1));
    script(&bin, "codex", &CODEX_STANDIN.replacen('\n', &format!("{env}case \" $* \" in *\" exec \"*) echo \"START $(cygpath -w \"$PWD\" 2>/dev/null || pwd -W 2>/dev/null || pwd -P)\" >> \"$REC\"; [ ! -e \"$REC.hold\" ] || sleep 20 ;; esac\n"), 1));
    let (hub, ag, home, work) = start(name, |w| {
        std::fs::write(w.join("f"), "x").unwrap(); if repo { git(w, &["init", "-q"]); git(w, &["add", "."]); git(w, &["commit", "-qm", "x"]); if extra.contains("ThreadForked") { checkpoint(w) } }
        base_log(w, 1, extra).replace("\"env\":\"local\"", "\"env\":\"worktree\"").replace("\"provider\":\"claude\"", &format!("\"provider\":\"{provider}\""))
    }, |_| Cli::standin(&bin)).await;
    W { hub, ag, rec, work, _d: [bin, home] }
}
impl W {
    fn seen(&self, k: &str) -> Vec<String> { std::fs::read_to_string(&self.rec).unwrap_or_default().lines().filter_map(|l| l.strip_prefix(k)).map(str::to_string).collect() }
    /// The folders agents started in.
    fn ran(&self) -> Vec<PathBuf> { self.seen("START ").iter().map(|p| std::fs::canonicalize(p).unwrap()).collect() }
    /// From now on an agent works until it is stopped.
    fn hold(&self) { std::fs::write(self.rec.with_extension("hold"), "").unwrap() }
    fn root(&self) -> PathBuf { std::fs::canonicalize(&*self.work).unwrap() }
    async fn say(&self, text: &str) { assert_eq!(rpc(&self.hub, "turn.start", json!({"thread":T1,"text":text,"msg":format!("m-{text}")})).await["ok"], true, "{text}"); }
    async fn wait(&self, from: usize, state: &str) -> Vec<Value> { let ev = until(&self.hub, from, 90, |ev| ev.iter().any(|e| turn_is(e, state))).await; assert!(ev.iter().any(|e| turn_is(e, state)), "{state}: {ev:?}"); ev }
    /// The job's report: the worktree is there.
    async fn set(&self) -> PathBuf { let d = self.work.join("own"); std::fs::create_dir_all(&d).unwrap(); self.hub.commit(&json!({"$":"WorktreeSet","id":T1,"branch":"b","worktree":d.to_str().unwrap(),"at":now_s()})).await.unwrap(); std::fs::canonicalize(d).unwrap() }
    fn job(&self) { spawn_with(false, self.hub.clone(), Arc::new(tokio::sync::Mutex::new(Default::default())), T1.into(), self.work.to_str().unwrap().into(), "auto".into(), String::new(), "claude".into(), String::new(), Default::default()); }
}
fn at(ev: &[Value], f: impl Fn(&Value) -> bool) -> usize { ev.iter().position(f).unwrap_or_else(|| panic!("not in the log: {ev:?}")) }
fn lines(ev: &[Value], s: &str) -> usize { ev.iter().filter(|e| is(e, "ActivityLogged") && e["summary"].as_str().is_some_and(|x| x.contains(s))).count() }

#[tokio::test(flavor = "multi_thread")] async fn a_first_message_is_kept_and_shown_at_work_and_starts_in_the_worktree_when_it_is_there() {
    for provider in ["claude", "codex"] {
        let w = w(&format!("fwt-{provider}"), provider, false, "").await; let job = Making::new(&w.hub, T1); let from = len(&w.hub).await;
        w.say("hello").await;
        let ev = w.wait(from, "running").await;
        assert!(at(&ev, |e| is(e, "MessagePosted") && e["text"] == "hello") < at(&ev, |e| turn_is(e, "running")));
        until(&w.hub, from, 30, |ev| lines(ev, "Making this thread's worktree") == 1).await; // it says what it waits for
        assert_eq!(w.ran(), Vec::<PathBuf>::new(), "{provider}: nothing starts while the worktree is being made");
        let own = w.set().await; drop(job);
        let ev = w.wait(from, "completed").await;
        assert_eq!(w.ran(), [own], "{provider}: once, in its own folder");
        assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "user").count(), 1);
        w.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn the_real_job_in_the_same_call_and_a_moment_later() {
    for late in [false, true] {
        let w = w(&format!("fwt-real-{late}"), "claude", true, "").await; let from = len(&w.hub).await;
        w.job(); assert!(making(&w.hub, T1).is_some(), "known before a message can come");
        if late { until(&w.hub, from, 60, |ev| ev.iter().any(|e| is(e, "WorktreeSet"))).await; }
        w.say("hello").await; let ev = w.wait(from, "completed").await;
        let own = ev.iter().find(|e| is(e, "WorktreeSet")).unwrap()["worktree"].as_str().unwrap().to_string();
        assert!(own.contains("worktrees")); assert_eq!(w.ran(), [std::fs::canonicalize(own).unwrap()]); assert!(making(&w.hub, T1).is_none());
        w.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn without_a_repository_it_starts_in_the_project_folder_after_the_line_that_says_so() {
    let w = w("fwt-norepo", "claude", false, "").await; let from = len(&w.hub).await;
    // held first, so that the message is there before the job says anything
    let job = Making::new(&w.hub, T1); w.say("hello").await; w.wait(from, "running").await;
    w.hub.commit_many(&[json!({"$":"ActivityLogged","thread":T1,"act":"g1","tone":"info","kind":"git","summary":"working in the project folder: not a git repository","at":now_s()}), json!({"$":"WorktreeSkipped","id":T1,"at":now_s()})]).await.unwrap(); drop(job);
    w.wait(from, "completed").await; assert_eq!(w.ran(), [w.root()]); w.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_worktree_that_could_not_be_made_starts_nothing_until_the_person_sends_again() {
    // the job failed and said so, and a job that ended with no word at all
    for (said, waited) in [(true, true), (false, true), (true, false), (false, false), (true, false), (false, false)] {
        let w = w(&format!("fwt-fail-{said}-{waited}"), "claude", false, "").await; let from = len(&w.hub).await;
        let job = Making::new(&w.hub, T1); w.say("one").await; if waited { waits(&w, from).await } // else it ends at once, maybe before the turn has looked for it
        if said { job.failed("disk full"); w.hub.commit(&json!({"$":"WorktreeSkipped","id":T1,"at":now_s()})).await.unwrap(); }
        drop(job);
        let ev = w.wait(from, "failed").await; assert_eq!(lines(&ev, if said { "not started: this thread's worktree could not be made (disk full)" } else { "not started: this thread's worktree could not be made (the job ended" }), 1, "{ev:?}");
        assert_eq!((w.ran().len(), ev.iter().filter(|e| is(e, "MessagePosted") && e["text"] == "one").count()), (0, 1), "nothing ran, and the message is in the thread");
        let from = len(&w.hub).await; w.say("two").await; w.wait(from, "completed").await; assert_eq!(w.ran(), [w.root()]);
        w.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_message_sent_before_the_job_failed_never_starts_in_the_project_folder() {
    // the second message is behind the first, so its turn comes when the job is long gone; the one sent after the failure was shown does start there
    for said in [true, false] {
        let w = w(&format!("fwt-late-{said}"), "claude", false, "").await; let from = len(&w.hub).await;
        let job = Making::new(&w.hub, T1); w.say("one").await; waits(&w, from).await;
        let end = async { behind(&w, "m-two").await; if said { job.failed("disk full"); w.hub.commit(&json!({"$":"WorktreeSkipped","id":T1,"at":now_s()})).await.unwrap(); } drop(job); };
        tokio::join!(w.say("two"), end);
        let ev = until(&w.hub, from, 60, |ev| ev.iter().filter(|e| turn_is(e, "failed")).count() == 2).await;
        assert_eq!((lines(&ev, "not started: this thread's worktree could not be made"), w.ran().len()), (2, 0), "{ev:?}");
        let from = len(&w.hub).await; w.say("three").await; w.wait(from, "completed").await; assert_eq!(w.ran(), [w.root()]);
        w.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_job_that_hangs_ends_the_turn_with_a_word_and_never_starts_elsewhere() {
    let w = w("fwt-hang", "claude", false, "").await; let job = Making::new(&w.hub, T1); let from = len(&w.hub).await;
    w.say("one").await; let ev = w.wait(from, "failed").await;
    assert_eq!((lines(&ev, "Making this thread's worktree"), lines(&ev, "is still being made after"), w.ran().len()), (1, 1, 0));
    assert_eq!(lines(&ev, "Send the message again to wait for it, or start a new thread."), 1);
    // sent again it waits again, and starts in the worktree when the job does end
    let from = len(&w.hub).await; w.say("two").await; w.wait(from, "running").await; let own = w.set().await; drop(job);
    w.wait(from, "completed").await; assert_eq!(w.ran(), [own]); w.ag.shutdown();
}
/// The thread waits, and says for what.
async fn waits(w: &W, from: usize) { let ev = until(&w.hub, from, 30, |ev| lines(ev, "Making this thread's worktree") == 1).await; assert_eq!((lines(&ev, "Making this thread's worktree"), w.ran().len()), (1, 0), "{ev:?}"); }
/// The message is on its way in, behind the one that waits.
async fn behind(w: &W, msg: &str) {
    let end = Instant::now() + Duration::from_secs(30); while !w.hub.incoming(T1).iter().any(|m| m.0 == msg) && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await }
    tokio::time::sleep(Duration::from_millis(200)).await;
}
#[tokio::test(flavor = "multi_thread")] async fn a_stop_with_another_message_behind_starts_nothing_in_the_project_folder() {
    for provider in ["claude", "codex"] {
        let w = w(&format!("fwt-stop2-{provider}"), provider, false, "").await; let job = Making::new(&w.hub, T1); let from = len(&w.hub).await;
        w.hold(); // the Stop comes after "two" in the thread's queue: an agent that answers in a millisecond could be through before it
        w.say("one").await; w.wait(from, "running").await;
        let stop = async { behind(&w, "m-two").await; let end = async { tokio::time::sleep(Duration::from_millis(500)).await; assert_eq!(w.ran().len(), 0, "{provider}"); w.set().await; drop(job); }; tokio::join!(rpc(&w.hub, "turn.interrupt", json!({"thread":T1})), end); };
        tokio::join!(w.say("two"), stop); w.wait(from, "interrupted").await;
        let own = std::fs::canonicalize(w.work.join("own")).unwrap(); assert!(w.ran().iter().all(|r| *r == own), "{provider}: {:?}", w.ran()); w.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn messages_sent_during_the_wait_arrive_in_order_once_each() {
    let w = w("fwt-order", "claude", false, "").await; let job = Making::new(&w.hub, T1); let from = len(&w.hub).await;
    w.say("one").await; waits(&w, from).await;
    let third = async { behind(&w, "m-two").await; w.say("three").await };
    let end = async { behind(&w, "m-three").await; assert_eq!(w.ran().len(), 0); w.set().await; drop(job); };
    tokio::join!(w.say("two"), third, end);
    let end = Instant::now() + Duration::from_secs(60); while w.seen("USER ").len() < 3 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await }
    let got = w.seen("USER "); assert_eq!(got.len(), 3, "{got:?}");
    for (l, t) in got.iter().zip(["one", "two", "three"]) { assert!(l.contains(t), "{t}: {l}") }
    let ev = log_from(&w.hub, from).await; let said: Vec<&str> = ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "user").filter_map(|e| e["text"].as_str()).collect();
    assert_eq!((said, w.ran().len()), (vec!["one", "two", "three"], 1)); w.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_stop_during_the_wait_starts_nothing_and_the_next_message_does() {
    let w = w("fwt-stop", "claude", false, "").await; let job = Making::new(&w.hub, T1); let from = len(&w.hub).await;
    w.say("one").await; waits(&w, from).await;
    assert_eq!(rpc(&w.hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true);
    let ev = w.wait(from, "interrupted").await; assert_eq!(ev.iter().filter(|e| turn_is(e, "failed")).count(), 0);
    let own = w.set().await; drop(job);
    let from = len(&w.hub).await; w.say("two").await; w.wait(from, "completed").await;
    let got = w.seen("USER "); assert_eq!((w.ran(), got.len()), (vec![own], 1)); assert!(got[0].contains("two")); w.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_hub_that_ended_in_the_middle_makes_the_worktree_and_carries_the_message_on() {
    let extra = format!("{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"measure the rails\",\"at\":{0}}}\n{{\"$\":\"TurnChanged\",\"thread\":\"{T1}\",\"state\":\"running\",\"at\":{0}}}\n", now_s());
    let w = w("fwt-restart", "claude", true, &extra).await;
    let ev = w.wait(0, "completed").await; let own = ev.iter().find(|e| is(e, "WorktreeSet")).unwrap()["worktree"].as_str().unwrap();
    assert_eq!(w.ran(), [std::fs::canonicalize(own).unwrap()]);
    let got = w.seen("USER "); assert_eq!(got.len(), 1); assert!(got[0].contains("measure the rails") && got[0].contains(world::CARRY_TEXT), "{}", got[0]); w.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn what_has_no_job_waits_for_nothing() {
    // a thread of an older hub: its log says worktree, it never got one, and nothing is making it one
    let old = w("fwt-old", "claude", true, "").await; let from = len(&old.hub).await;
    old.say("hello").await; let ev = old.wait(from, "completed").await;
    assert_eq!((old.ran(), lines(&ev, "worktree"), ev.iter().filter(|e| is(e, "WorktreeSet")).count()), (vec![old.root()], 0, 0));
    // a copy and an Improvements thread are as they were
    let go = |copy, th: &str, mode: &str| { spawn_with(copy, old.hub.clone(), Arc::new(tokio::sync::Mutex::new(Default::default())), th.into(), old.work.to_str().unwrap().into(), mode.into(), String::new(), "claude".into(), String::new(), Default::default()); making(&old.hub, th).is_some() };
    assert_eq!([go(true, "t1-1", "auto"), go(false, "t1-2", "fork"), go(false, "improvement-0", "auto")], [false, true, false]);
    assert!(go(false, "t1-3", "auto")); until(&old.hub, 0, 60, |ev| ev.iter().filter(|e| lines(std::slice::from_ref(e), "worktree ") == 1 || is(e, "WorktreeSkipped")).count() >= 4).await; old.ag.shutdown();
}
/// T1 as a fork of `SRC`, whose newest checkpoint has a file the project folder does not: its log lines.
const SRC: &str = "t0-0";
fn fork_of() -> String { format!("{{\"$\":\"ThreadForked\",\"id\":\"{T1}\",\"source\":\"{SRC}\",\"at\":{0}}}\n{{\"$\":\"TurnQueued\",\"thread\":\"{T1}\",\"msg\":\"handoff:{SRC}\",\"text\":\"what the source said\",\"at\":{0}}}\n", now_s()) }
fn checkpoint(d: &Path) {
    std::fs::write(d.join("wip"), "from the source").unwrap(); git(d, &["add", "wip"]); git(d, &["commit", "-qm", "wip"]);
    git(d, &["update-ref", &crate::files::git::checkpoint_ref(SRC, 0), "HEAD"]); git(d, &["reset", "-q", "--hard", "HEAD~1"]); assert!(!d.join("wip").exists());
}
/// It ran once, in a folder of its own with the source's files, and was given the source's conversation and `text`.
fn forked(w: &W, text: &str) {
    let ran = w.ran(); assert_eq!(ran.len(), 1, "{ran:?}"); assert!(ran[0] != w.root() && ran[0].join("wip").is_file(), "{ran:?}");
    let got = w.seen("USER "); assert_eq!(got.len(), 1); assert!(got[0].contains("what the source said") && got[0].contains(text), "{}", got[0]);
}
/// The thread becomes a fork while the hub runs, as `thread.fork` logs it.
async fn fork(w: &W) { for l in fork_of().lines() { w.hub.commit(&serde_json::from_str(l).unwrap()).await.unwrap(); } }
#[tokio::test(flavor = "multi_thread")] async fn a_forks_first_message_waits_for_its_sources_files() {
    let w = w("fwt-fork", "claude", true, "").await; checkpoint(&w.work); fork(&w).await; let from = len(&w.hub).await;
    spawn_with(false, w.hub.clone(), Arc::new(tokio::sync::Mutex::new(Default::default())), T1.into(), w.work.to_str().unwrap().into(), "fork".into(), SRC.into(), "claude".into(), String::new(), Default::default());
    assert!(making(&w.hub, T1).is_some(), "known before a message can come");
    w.say("go on").await; let ev = w.wait(from, "completed").await; forked(&w, "go on");
    assert_eq!(ev.iter().filter(|e| is(e, "QueueRemoved")).count(), 1); w.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_wait_that_ends_without_an_agent_keeps_the_sources_conversation_for_the_next_message() {
    for stop in [true, false] {
        let w = w(&format!("fwt-fork-keep-{stop}"), "claude", false, "").await; fork(&w).await; let job = Making::new(&w.hub, T1); let from = len(&w.hub).await;
        w.say("one").await; waits(&w, from).await;
        if stop { assert_eq!(rpc(&w.hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true); w.wait(from, "interrupted").await; drop(job) } else { job.failed("disk full"); drop(job); w.wait(from, "failed").await; }
        assert_eq!(w.ran().len(), 0); w.set().await; let from = len(&w.hub).await; w.say("two").await; w.wait(from, "completed").await;
        let got = w.seen("USER "); assert_eq!(got.len(), 1); assert!(got[0].contains("what the source said") && got[0].contains("two"), "stop {stop}: {}", got[0]); w.ag.shutdown();
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_fork_cut_by_a_restart_gets_its_sources_files_and_is_given_everything() {
    let extra = format!("{}{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"measure the rails\",\"at\":{1}}}\n{{\"$\":\"TurnChanged\",\"thread\":\"{T1}\",\"state\":\"running\",\"at\":{1}}}\n", fork_of(), now_s());
    let w = w("fwt-fork-restart", "claude", true, &extra).await;
    w.wait(0, "completed").await; forked(&w, "measure the rails"); w.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_long_copy_is_named_with_what_it_copies() {
    let w = w("fwt-copy", "claude", false, "").await; let job = Making::new(&w.hub, T1); job.copies("20000 files, 1.9 GB".into()); let from = len(&w.hub).await;
    w.say("one").await; let ev = until(&w.hub, from, 30, |ev| lines(ev, "Copying this folder's uncommitted files") == 1).await;
    assert_eq!((lines(&ev, "(20000 files, 1.9 GB); the agent starts when it is ready"), lines(&ev, "Making this thread's worktree"), w.ran().len()), (1, 0, 0));
    w.set().await; drop(job); w.wait(from, "completed").await; w.ag.shutdown();
}

/// The project is removed while the first message waits for the worktree: the message is kept in the thread, and no agent starts once the worktree is there.
#[tokio::test(flavor = "multi_thread")] async fn a_project_removed_during_the_wait_starts_nothing_when_the_worktree_is_there() {
    let w = w("fwt-gone", "claude", false, "").await; crate::commands::start_with(w.hub.clone(), Some(Arc::new(w.ag.clone()) as Arc<dyn crate::commands::seam::Seam>));
    let job = Making::new(&w.hub, T1); let from = len(&w.hub).await; w.say("one").await; waits(&w, from).await;
    assert_eq!(rpc(&w.hub, "project.remove", json!({"project":"p1"})).await["ok"], true);
    w.set().await; drop(job); tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(w.ran(), Vec::<PathBuf>::new()); assert!(!w.ag.world().await.running(T1)); assert!(log_from(&w.hub, from).await.iter().any(|e| is(e, "MessagePosted") && e["text"] == "one")); w.ag.shutdown();
}
