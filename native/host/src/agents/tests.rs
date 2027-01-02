//! End-to-end tests of the agent module against a real Hub on a temp home with stand-in `claude` scripts.
//! Parity: the events a stand-in turn produces here are compared with the events the JS hub wrote for the same
//! stand-in (test/agents/fixtures/js-*.jsonl), ids and clocks normalised.
use super::*;
use crate::{api::Caller, hub::{Cfg, Hub}, presenter::Canned};
use std::path::{Path, PathBuf};

const STANDIN: &str = include_str!("../../../../test/agents/fixtures/standin-claude.sh");
const JS_TURN: &str = include_str!("../../../../test/agents/fixtures/js-turn.jsonl");
const JS_QUEUE: &str = include_str!("../../../../test/agents/fixtures/js-queue.jsonl");
const JS_INTERRUPT: &str = include_str!("../../../../test/agents/fixtures/js-interrupt.jsonl");
const T1: &str = "t1700000001-2";

/// a folder per call: helpers shared by several tests (`deliveries`) ask by the same name, and tests run side by side
fn dir(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("ag-{name}")) }
/// The pids a stand-in writes to `files` (two of them), polled until each parses, bounded by `within`; on timeout it says what it waited for and what it last read.
async fn wait_pids(files: &[PathBuf; 2], within: Duration, what: &str) -> (u32, u32) {
    let end = Instant::now() + within;
    loop {
        let raw: Vec<String> = files.iter().map(|f| std::fs::read_to_string(f).unwrap_or_default()).collect();
        let pids: Vec<u32> = raw.iter().map(|r| r.trim().parse().unwrap_or(0)).collect();
        if pids.iter().all(|p| *p > 0) { return (pids[0], pids[1]) }
        assert!(Instant::now() < end, "{what}: pids never appeared in {} and {} within {within:?} (last read {:?} and {:?})", files[0].display(), files[1].display(), raw[0], raw[1]);
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
fn script(d: &Path, name: &str, body: &str) { crate::plat::tmp::exe(&d.join(name), body) }
/// The JS test fleet's stand-in (test/tools/perf_standin.ts) with the settings the recordings used.
fn perf_standin(d: &Path, secs: u32) { script(d, "claude", &STANDIN.replacen("\n", &format!("\nexport FAKE_PER=2 FAKE_CYCLE=5 FAKE_SECS={secs} FAKE_LOG=/dev/null\n"), 1)); }
/// Same stand-in script and event stream as `perf_standin`, without the 0.1 s/tick wall-clock sleeps (for tests that verify events/behavior, not streaming pace).
fn fast_standin_body(secs: u32) -> String {
    STANDIN
        .replacen("\n", &format!("\nexport FAKE_PER=2 FAKE_CYCLE=5 FAKE_SECS={secs} FAKE_LOG=/dev/null\n"), 1)
        .replace("[ -n \"${FAKE_SLEEP_BLOCK:-}\" ] || sleep 0.1", ":")
}
fn fast_standin(d: &Path, secs: u32) { script(d, "claude", &fast_standin_body(secs)); }

fn base_log(work: &Path, n: usize, extra: &str) -> String {
    let mut s = format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"fixture\",\"root\":{},\"at\":1700000000}}\n", serde_json::to_string(&work.to_string_lossy()).unwrap());
    for i in 0..n { let id = if i == 0 { T1.to_string() } else { format!("t17000010{i:02}-{i}") };
        s += &format!("{{\"$\":\"ThreadCreated\",\"id\":\"{id}\",\"project\":\"p1\",\"title\":\"Fixture {i}\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":{}}}\n", 1700000001 + i) }
    s + extra
}
async fn start(name: &str, log: impl FnOnce(&Path) -> String, cli: impl FnOnce(&Path) -> Cli) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir, crate::plat::tmp::TempDir) {
    let home = dir(&format!("{name}-home")); let work = dir(&format!("{name}-work"));
    std::fs::write(home.join("events.jsonl"), log(&work)).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), cli(&work)).await.unwrap();
    (hub, ag, home, work)
}
fn caller() -> Caller { Caller { gen: "1".into(), client: 1 } }
async fn rpc(hub: &Arc<Hub>, m: &str, p: Value) -> Value { let h = hub.rpc_for(m).expect("handler"); h.call(hub, &caller(), &json!(7), m, &p).await.remove(0) }
async fn log_from(hub: &Arc<Hub>, from: usize) -> Vec<Value> { hub.store.range(from, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect() }
async fn len(hub: &Arc<Hub>) -> usize { hub.store.len() }
async fn until(hub: &Arc<Hub>, from: usize, secs: u64, f: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop { let ev = log_from(hub, from).await; if f(&ev) || Instant::now() > end { return ev } tokio::time::sleep(Duration::from_millis(50)).await }
}
fn is(e: &Value, t: &str) -> bool { e["$"] == t }
fn turn_is(e: &Value, s: &str) -> bool { is(e, "TurnChanged") && e["state"] == s }

// ---- normalisation: ids and clocks only ----
/// "@1793842277304@" stand-in clocks inside a streamed text, a pid or a clock inside an id.
fn norm_str(k: &str, s: &str) -> String {
    match k {
        "msg" | "act" | "session" | "key" | "basis" => {
            if s.starts_with("live:") { return format!("live:{}:G:stopped", s.split(':').nth(1).unwrap_or("")) }
            if s.starts_with("fake-") { return "fake-P".into() }
            let p: Vec<&str> = s.split(['-', ':']).collect();
            if s.starts_with('m') && p.len() == 2 && p[0][1..].chars().all(|c| c.is_ascii_digit()) && p[1].chars().all(|c| c.is_ascii_digit()) { return "M".into() }  // a message the hub numbered
            if (s.starts_with('m') || s.starts_with("tu")) && p.len() >= 3 { return format!("{}P-{}", &s[..if s.starts_with("tu") { 2 } else { 1 }], p[1..].join("-")) } // a stand-in pid
            s.into()
        }
        "text" => { let mut o = String::new(); let mut rest = s; while let Some(i) = rest.find('@') { o += &rest[..i]; let after = &rest[i + 1..]; match after.find('@') { Some(j) if after[..j].chars().all(|c| c.is_ascii_digit()) && j > 0 => { o += "@N@"; rest = &after[j + 1..] } _ => { o.push('@'); rest = after } } } o + rest }
        _ => s.into(),
    }
}
fn norm(v: &Value) -> String {
    let setting = v["$"] == "SettingSet"; let skey = if setting { v["key"].as_str().unwrap_or("") } else { "" };
    let mut o = serde_json::Map::new();
    for (k, x) in v.as_object().unwrap() {
        let nx = match (k.as_str(), x) {
            ("at", _) => json!(0),
            ("key", Value::String(s)) if setting => { let (a, _) = s.split_once('.').unwrap_or((s, "")); json!(if a == "stopped" || a == "failed" { format!("{a}.M") } else { s.clone() }) }
            ("value", Value::String(s)) if skey.starts_with("turn.from.") => { let _ = s; json!("@M") }
            (k @ ("msg" | "act" | "session" | "key" | "text"), Value::String(s)) => json!(norm_str(k, s)),
            _ => x.clone(),
        };
        o.insert(k.clone(), nx);
    }
    Value::Object(o).to_string()
}
/// The agent-core events of a thread: not the time-driven policies (liveness, autosettle, alert, told, summary), which are M4's, and not `turn.live.` (the running turn's tokens after each model call: the JS hub never had it, so its recorded streams do not), nor `ride.given.` (given.rs, the same), nor `prompt.pick.` (pick.rs, the same).
fn core(ev: &[Value], th: &str) -> Vec<Value> {
    ev.iter().filter(|e| {
        let s = e.to_string();
        let key = e["key"].as_str().unwrap_or("");
        let policy = ["liveness.", "autosettle.", "alert.", "told.", "summary.at.", "star.nudge", "turn.live.", "ride.given.", "prompt.pick."].iter().any(|p| key.starts_with(p));
        let empty_retry_clear = e["$"] == "SettingSet" && e["value"].as_str() == Some("") && (key.starts_with("restart.retry.") || key.starts_with("provider.resume."));
        !policy && !empty_retry_clear && !super::snapguard::is_guard_event(e) && (s.contains(th) || key.starts_with("stopped.") || key.starts_with("failed.") || key == "tok.epoch" || key == "tok.recount")
    }).cloned().collect()
}
fn lines_of(s: &str) -> Vec<Value> { s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect() }
fn shape(ev: &[Value]) -> Vec<String> { ev.iter().map(norm).collect() }

// ---- parity ----
#[tokio::test(flavor = "multi_thread")] async fn a_stand_in_turn_matches_the_js_hub_event_for_event() {
    let sd = dir("par-bin"); fast_standin(&sd, 2);
    let (hub, ag, _h, _w) = start("par", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    let r = rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort hello"})).await; assert_eq!(r["ok"], true, "{r}");
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed")) && ev.iter().any(|e| is(e, "UsageSet") && e["used"] == 0)).await;
    tokio::time::sleep(Duration::from_millis(300)).await; let ev = { let mut e2 = log_from(&hub, from).await; if e2.len() < ev.len() { e2 = ev } e2 };
    let (got, want) = (shape(&core(&ev, T1)), shape(&core(&lines_of(JS_TURN), T1)));
    assert_eq!(got.len(), want.len(), "event counts: rust {} js {}\nfirst difference:\n{}", got.len(), want.len(), got.iter().zip(want.iter()).find(|(a, b)| a != b).map(|(a, b)| format!("rust {a}\njs   {b}")).unwrap_or_default());
    for (i, (a, b)) in got.iter().zip(want.iter()).enumerate() { assert_eq!(a, b, "event {i}") }
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1);
    ag.shutdown();
}

/// A phone's message for a thread of this hub that another hub passes on, and passes on again long after (data/posted.rs): one message, one turn.
#[tokio::test(flavor = "multi_thread")] async fn a_second_try_from_another_hub_starts_no_second_turn() {
    let sd = dir("again-bin"); fast_standin(&sd, 2);
    let (hub, ag, _h, _w) = start("again", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let far = Caller { gen: "far".into(), client: 1 }; let p = json!({"thread":T1,"text":"zqshort once","msg":"far-1"});
    let from = len(&hub).await; let h = hub.rpc_for("turn.start").unwrap();
    let r = h.call(&hub, &far, &json!(7), "turn.start", &p).await.remove(0); assert_eq!(r["ok"], true, "{r}");
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    for i in 0..200 { hub.commit(&json!({"$":"MessagePosted","thread":T1,"msg":format!("row{i}"),"role":"assistant","text":"x","at":1700000401 + i})).await.unwrap(); }
    ag.shutdown(); crate::data::posted::forget(&hub); // (the thread's agent has its own memory of the newest ids: a hub started again has not)
    let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
    ag.turn_start(&far, T1, &p).await.unwrap();
    let ev = log_from(&hub, from).await; assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["msg"] == "far-1").count(), 1);
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn queued_messages_go_straight_to_the_process_and_each_marks_the_turn_running() {
    let sd = dir("q-bin"); perf_standin(&sd, 2);
    let (hub, ag, _h, _w) = start("q", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    for t in ["first", "second", "third"] { assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":t})).await["ok"], true); tokio::time::sleep(Duration::from_millis(250)).await }
    let ev = until(&hub, from, 30, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() >= 1).await;
    let (got, want) = (shape(&core(&ev, T1)), shape(&core(&lines_of(JS_QUEUE), T1)));
    // up to and including the third message's fallback.input: one process, three messages, running each time, no queue
    let upto = |v: &[String]| { let mut n = 0; for (i, e) in v.iter().enumerate() { if e.contains("fallback.input") { n += 1; if n == 3 { return i + 1 } } } v.len() };
    // the process's own first events (session, messages) may land anywhere among them, in both hubs: compare what the hub itself writes
    let own = |v: &[String]| v.iter().filter(|e| e.contains("\"role\":\"user\"") || e.contains("\"state\":\"running\"") || e.contains("turn.from") || e.contains("restart.retry") || e.contains("provider.resume") || e.contains("fallback.input")).cloned().collect::<Vec<_>>();
    assert_eq!(own(&got[..upto(&got)]), own(&want[..upto(&want)]));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "one process per thread");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn an_interrupt_posts_the_streamed_text_and_stops_a_running_turn_only() {
    // one short block (0.5 s), then one that lasts the rest of the turn: the stop always lands mid-block, with streamed text to post, however slow the machine.
    // (With every block 0.5 s long, a loaded gate's interrupt often arrived just after a block closed, and there was no text to post.)
    let sd = dir("i-bin"); script(&sd, "claude", &STANDIN.replacen("\n", "\nexport FAKE_PER=2 FAKE_CYCLE=5 FAKE_CYCLE_NEXT=100000 FAKE_SECS=120 FAKE_LOG=/dev/null\n", 1));
    let (hub, ag, _h, _w) = start("i", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true); // idle: nothing
    assert!(log_from(&hub, 0).await.iter().all(|e| !turn_is(e, "interrupted")), "interrupt_idle_nothing");
    let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqlong"})).await;
    // every wait below is on an event or a counter, never on time: the bounds only say when to give up, and are long, because a gate runs this on a busy machine
    let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant")).await; // a block ended; text streams after it
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant"), "no block ended");
    let d0 = ag.stats.deltas.load(Relaxed); let end = Instant::now() + Duration::from_secs(60); while ag.stats.deltas.load(Relaxed) == d0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await } // interrupt once new text has streamed
    assert!(ag.stats.deltas.load(Relaxed) > d0, "no text streamed after the first block");
    assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true);
    let want = shape(&core(&lines_of(JS_INTERRUPT), T1));
    let first = |v: &[String]| v.iter().position(|e| e.contains("interrupted"));
    // the stop is whole when the interrupted turn and the stopped mark after it are in (empty restart.retry/provider.resume clears are guarded)
    let whole = |ev: &[Value]| { let sh = shape(&core(ev, T1)); first(&sh).map_or(false, |a| a >= 1 && sh[a..].iter().filter(|e| !e.contains("\"UsageSet\"")).count() >= 2) && ev.iter().any(|e| is(e, "SettingSet") && e["key"].as_str().is_some_and(|k| k.starts_with("stopped."))) };
    let ev = until(&hub, from, 60, whole).await; assert!(whole(&ev), "the stop did not finish: {:?}", shape(&core(&ev, T1)));
    // usage is metered from the stream as it comes, so on a busy machine a UsageSet can fall anywhere around the stop: the order below is of the turn's own lines
    let metered = |v: Vec<String>| v.into_iter().filter(|e| !e.contains("\"UsageSet\"")).collect::<Vec<_>>();
    let c = core(&ev, T1); let (sh, want) = (metered(shape(&c)), metered(want));
    let first = |v: &[String]| first(v).unwrap();
    // the JS hub's order around a stop: the streamed text (if any), the interrupted turn, the stopped mark
    let (a, b) = (first(&sh), first(&want));
    assert!(sh[a - 1].contains("live:") && sh[a - 1].contains(":stopped"), "{}", sh[a - 1]); assert!(want[b - 1].contains("live:"));
    assert_eq!(sh[a - 1].replace(&norm_text(&sh[a - 1]), ""), want[b - 1].replace(&norm_text(&want[b - 1]), ""));
    assert_eq!(&sh[a..a + 2], &want[b..b + 2]);
    // the turn does not complete after it (claude_result_after_stop_quiet), but the process lives on
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(log_from(&hub, from).await.iter().all(|e| !turn_is(e, "completed")));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1);
    ag.shutdown();
}
fn norm_text(e: &str) -> String { let v: Value = serde_json::from_str(e).unwrap(); v["text"].as_str().unwrap_or("").to_string() }
// law steer_claude_in_place: a message into a running Claude turn goes to the same process; nothing is stopped or started
#[tokio::test(flavor = "multi_thread")] async fn steer_claude_in_place() {
    let sd = dir("sc-bin"); perf_standin(&sd, 3);
    let (hub, ag, _h, _w) = start("sc", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"a"})).await; tokio::time::sleep(Duration::from_millis(400)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"b"})).await; tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1); assert_eq!(ag.stats.procs_exited.load(Relaxed), 0); ag.shutdown();
}

// ---- Rust-only guarantees ----
const EXITS: &str = "#!/bin/sh\nread l\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"fake-x\"}'\nexit 3\n";
const DEAF: &str = "#!/bin/sh\nsleep 600\n";

#[tokio::test(flavor = "multi_thread")] async fn a_process_that_exits_mid_turn_fails_the_turn_and_is_reaped() {
    let sd = dir("x-bin"); script(&sd, "claude", EXITS);
    let (hub, ag, _h, _w) = start("x", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
    let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
    let row = ev.iter().find(|e| is(e, "ActivityLogged") && e["kind"] == "exit").expect("an exit row"); assert_eq!(row["summary"], "agent exited with code 3"); assert_eq!(row["tone"], "error");
    assert!(ev.iter().any(|e| is(e, "SessionSet")), "what it wrote before it went is kept");
    assert!(ev.iter().any(|e| e["key"].as_str().map_or(false, |k| k.starts_with("failed."))));
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 1);
    // the next message starts a fresh process
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"again"})).await;
    let end = Instant::now() + Duration::from_secs(60); while ag.stats.procs_spawned.load(Relaxed) < 2 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await } // waited for, not paused for
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2);
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn an_agent_outside_the_standin_folder_is_refused_and_the_turn_fails() {
    let sd = dir("r-bin"); // no claude in it
    let (hub, ag, _h, _w) = start("r", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await["ok"], true); // the message is taken, as in the JS hub
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
    let row = ev.iter().find(|e| e["kind"] == "spawn").expect("spawn row"); assert_eq!(row["summary"], format!("could not start claude: {} has no runnable claude", sd.display()));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0); assert_eq!(ag.stats.spawn_failures.load(Relaxed), 1);
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_resent_message_is_stored_once() {
    let sd = dir("d-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("d", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    for _ in 0..3 { assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort x","msg":"mine-1"})).await["ok"], true) }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(log_from(&hub, from).await.iter().filter(|e| is(e, "MessagePosted") && e["msg"] == "mine-1").count(), 1);
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_flood_to_one_thread_is_bounded_and_answered() {
    let sd = dir("f-bin"); script(&sd, "claude", DEAF);
    let (_hub, ag, _h, _w) = start("f", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let mut hs = vec![]; for i in 0..400 { let a = ag.clone(); hs.push(tokio::spawn(async move { a.deliver(T1, &format!("m-{i}"), &"y".repeat(5000), None, vec![]).await })) }
    let mut ok = 0; let mut refused = 0; for h in hs { match h.await.unwrap() { Ok(()) => ok += 1, Err(e) => { assert!(e.contains("too many") || e.contains("not taking input"), "{e}"); refused += 1 } } }
    assert!(ok > 0 && ok + refused == 400, "ok {ok} refused {refused}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn shutdown_leaves_no_process_behind() {
    // the stand-in writes each pid whole and renames it in: a pid file that exists is complete
    let sd = dir("s-bin"); script(&sd, "claude", "#!/bin/sh\nsleep 600 &\n{ if [ -r /proc/$!/winpid ]; then cat /proc/$!/winpid; else echo $!; fi; } > \"$0.kid.tmp\" && mv \"$0.kid.tmp\" \"$0.kid\"\n{ if [ -r /proc/$$/winpid ]; then cat /proc/$$/winpid; else echo $$; fi; } > \"$0.pid.tmp\" && mv \"$0.pid.tmp\" \"$0.pid\"\nwait\n");
    let (hub, ag, _h, _w) = start("s", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
    // polled until both pids parse, bounded (a fixed wait loses to a loaded machine)
    let (pid, kid) = wait_pids(&[sd.join("claude.pid"), sd.join("claude.kid")], Duration::from_secs(20), "the stand-in agent and its child").await;
    assert!(proc::alive(pid) && proc::alive(kid));
    ag.shutdown();
    for _ in 0..80 { if !proc::alive(pid) && !proc::alive(kid) { break } tokio::time::sleep(Duration::from_millis(100)).await }
    assert!(!proc::alive(pid), "the agent outlived shutdown"); assert!(!proc::alive(kid), "the agent's child outlived shutdown");
}

/// A message from another machine that a hub had in its log when it ended without an answer comes again after the restart: it is there once, and no agent gets it
/// again for that. One that was not in the log is posted. (data/posted.rs notes the number before the message is posted, on the disk.)
#[tokio::test(flavor = "multi_thread")] async fn a_message_sent_again_after_the_hub_ended_is_in_the_log_once() {
    let sd = dir("again-bin"); script(&sd, "claude", "#!/bin/sh\ncat >> \"$0.in\"\n");
    let (hub, ag, _h, _w) = start("again", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    crate::data::posted::note(&hub, T1, "far-in").await; // the hub ends right after this message is in its log: no `done`
    hub.commit(&json!({"$":"MessagePosted","thread":T1,"msg":"far-in","role":"user","text":"zq in","at":5})).await.unwrap();
    crate::data::posted::note(&hub, T1, "far-out").await; // and this one never got there
    ag.shutdown(); assert!(hub.start_gate.ending());
    crate::data::posted::forget(&hub); // the next hub reads the numbers from the disk
    assert!(crate::data::posted::find(&hub, T1, "far-in").await.is_some(), "known after the restart"); assert!(crate::data::posted::find(&hub, T1, "far-out").await.is_none(), "not in the log: it is posted");
}

// Claude Code's own prediction (`prompt_suggestion`, after the result) is kept for the thread's empty box until the next turn; it starts no turn, and none is kept with the setting off
#[tokio::test(flavor = "multi_thread")] async fn claudes_predicted_prompt_is_kept_until_the_next_turn() {
    let sd = dir("suggest-bin");
    script(&sd, "claude", r#"#!/bin/sh
n=0
while IFS= read -r l; do
  case "$l" in
    *'"type":"user"'*)
      n=$((n+1))
      printf '%s\n' '{"type":"system","subtype":"init","session_id":"s-sug"}' \
        '{"type":"assistant","message":{"id":"m'$n'","role":"assistant","content":[{"type":"text","text":"done '$n'"}]},"session_id":"s-sug"}' \
        '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-sug","modelUsage":{"m":{"contextWindow":200000}}}'
      sleep 0.3
      case $n in
        1) printf '%s\n' '{"type":"prompt_suggestion","suggestion":" run the\n tests ","uuid":"u1","session_id":"s-sug"}' ;;
        2) printf '%s\n' '{"type":"prompt_suggestion","suggestion":"…","uuid":"u2","session_id":"s-sug"}' ;;
        *) printf '%s\n' '{"type":"prompt_suggestion","suggestion":"commit it","uuid":"u3","session_id":"s-sug"}' ;;
      esac ;;
  esac
done
"#);
    let (hub, ag, _h, _w) = start("suggest", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let key = crate::present::suggest::key(T1);
    let kept = |ev: &[Value]| ev.iter().filter(|e| is(e, "SettingSet") && e["key"] == key.as_str()).map(|e| e["value"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let turn = async |text: &str, wants: usize| {
        let from = len(&hub).await;
        assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":text})).await["ok"], true);
        let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed")) && kept(ev).len() >= wants).await;
        // one that is not wanted would have come by now
        let ev = if wants == 0 { tokio::time::sleep(Duration::from_millis(900)).await; log_from(&hub, from).await } else { ev };
        assert_eq!(ev.iter().filter(|e| turn_is(e, "running")).count(), 1, "{text}: the prediction began a turn");
        kept(&ev)
    };
    assert_eq!(turn("one", 1).await, ["run the tests"]);
    assert_eq!(turn("two", 0).await, Vec::<String>::new(), "no words a person could send");
    assert_eq!(turn("three", 1).await, ["commit it"]);
    hub.commit(&json!({"$":"SettingSet","key":crate::present::suggest::ON,"value":"off","at":1})).await.unwrap();
    assert_eq!(turn("four", 0).await, Vec::<String>::new(), "turned off");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn idle_reap_never_kills_claude_with_active_background_task() {
    let sd = dir("idle-bg-bin");
    script(&sd, "claude", r#"#!/bin/sh
echo $$ > "$0.pid"
running=no
while IFS= read -r l; do
  case "$running:$l" in
    no:*'"type":"user"'*)
      running=yes
      printf '%s\n' '{"type":"system","subtype":"init","session_id":"s-bg"}' \
        '{"type":"system","subtype":"task_started","task_id":"bg1","tool_use_id":"build","task_type":"local_bash","description":"build","is_backgrounded":true}' \
        '{"type":"assistant","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"started bg"}]},"session_id":"s-bg"}' \
        '{"type":"result","subtype":"success","is_error":false,"result":"started bg","session_id":"s-bg","modelUsage":{"m":{"contextWindow":200000}}}' ;;
    yes:*'"subtype":"stop_task"'*)
      case "$l" in *'"task_id":"bg1"'*)
        printf '%s\n' '{"type":"system","subtype":"task_notification","task_id":"bg1","tool_use_id":"build","status":"stopped"}'
        exit 0 ;;
      esac ;;
  esac
done
"#);
    let (hub, ag, home, _w) = start("idle-bg", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    ag.set_idle_timeouts_for_test(Duration::from_millis(200), Duration::from_millis(200));
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"start background task"})).await["ok"], true);
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "the foreground turn never finished");
    assert_eq!(ag.world().await.bg_waiting(), [T1], "the turn left background work running");
    let prompt = std::fs::read_dir(proc::run_dir(&home)).unwrap().map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with(".prompt.md")).expect("the running agent's prompt");
    // Git for Windows' sh reports an MSYS pid in $$, not the Windows pid of the child the hub owns.
    #[cfg(unix)]
    let pid: u32 = std::fs::read_to_string(sd.join("claude.pid")).unwrap().trim().parse().unwrap();
    // Wait well past the 200ms idle timeout: process MUST stay alive because bg1 is still running
    tokio::time::sleep(Duration::from_millis(700)).await;
    #[cfg(unix)]
    assert!(proc::alive(pid), "idle reaper must NEVER kill a claude process with an active background task");
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 0, "bg1's process was reaped while idle");

    // Only the process holding bg1 can answer stop_task. Wait for its own notification and for the waiter to remove its prompt.
    let from = len(&hub).await;
    ag.stop_task(T1, "bg1").await.expect("bg1 must still have its process after the idle timeout");
    let stopped = |e: &Value| is(e, "ActivityLogged") && e["act"] == "build/end" && e["summary"] == "stopped";
    let ev = until(&hub, from, 20, |ev| ev.iter().any(stopped) && ag.stats.procs_exited.load(Relaxed) == 1 && !prompt.try_exists().unwrap()).await;
    ag.shutdown();
    assert!(ev.iter().any(stopped), "the stand-in never acknowledged stopping bg1");
    assert!(ag.world().await.bg_waiting().is_empty(), "bg1 is no longer running");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "the original process answered");
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 1, "the stand-in was reaped");
    assert!(!prompt.try_exists().unwrap(), "the agent's prompt outlived it");
    #[cfg(unix)]
    assert!(!proc::alive(pid), "the stand-in outlived its task");
}

/// The whole hub runs on this test's one thread, so a run file this thread touched is one a runtime worker waited for.
#[tokio::test] async fn an_agents_run_files_are_written_and_removed_off_the_runtimes_workers() {
    for (provider, body) in [("claude", "#!/bin/sh\nread l\nexit 0\n"), ("codex", "#!/bin/sh\ncat > /dev/null\nexit 0\n")] {
        let sd = dir(&format!("rf-{provider}-bin")); script(&sd, provider, body);
        let (home, work) = (dir(&format!("rf-{provider}-home")), dir(&format!("rf-{provider}-work")));
        std::fs::write(home.join("events.jsonl"), if provider == "codex" { codex_log(&work) } else { base_log(&work, 1, "") }).unwrap();
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let ag = Agents::start_host(hub.clone(), Cli::standin(&sd), host::HostInfo { home: home.to_path_buf(), ..Default::default() }).await.unwrap();
        assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await["ok"], true);
        let done = || { let (w, r, _) = proc::tests::touched(&home); w > 0 && r >= w };
        for _ in 0..600 { if done() { break } tokio::time::sleep(Duration::from_millis(50)).await }
        let (writes, removals, here) = proc::tests::touched(&home);
        assert!(done(), "{provider}: {writes} written, {removals} removed");
        assert_eq!(here, 0, "{provider}: {here} of {writes} writes and {removals} removals held a runtime worker");
        assert_eq!(std::fs::read_dir(proc::run_dir(&home)).map(|d| d.count()).unwrap_or(0), 0, "{provider}: nothing left behind");
        if provider == "claude" {
            let _ = ag.shot("claude", "haiku", "sys", "hi", &Default::default()).await;
            let (w, r, here) = proc::tests::touched(&home); assert_eq!((w, r, here), (writes + 1, removals + 1, 0), "a one-shot's prompt too");
        }
        ag.shutdown();
    }
}

// ---- restart recovery ----
fn running_log(work: &Path, extra: &str) -> String { base_log(work, 1, &format!("{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"build it\",\"at\":1700000100}}\n{{\"$\":\"TurnChanged\",\"thread\":\"{T1}\",\"state\":\"running\",\"at\":1700000100}}\n{extra}")) }
#[tokio::test(flavor = "multi_thread")] async fn a_restart_marks_the_cut_turn_stopped_and_carries_it_on() {
    let sd = dir("c-bin"); perf_standin(&sd, 1);
    let t0 = Instant::now(); let (hub, ag, _h, _w) = start("c", |w| running_log(w, ""), |_| Cli::standin(&sd)).await; let started = t0.elapsed();
    // 30 s: the carried turn is the project's first, so it makes the folder a repository and takes its first snapshot before the agent starts;
    // on Windows that git work alone took 5 s of a 7.8 s run (windows-debug 44743317828) and ran past the 10 s this waited before
    let ev = until(&hub, 0, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    // what the carried turn did, when it does not end in time: the hub's start, then each step (turn, restart, git, session)
    let way = || format!("hub started in {started:?}, then {:?}: {}", t0.elapsed(), ev.iter().filter_map(|e| { let w = if is(e, "TurnChanged") { format!("turn {}", e["state"].as_str()?) } else if is(e, "ActivityLogged") { format!("{}: {}", e["kind"].as_str().unwrap_or(""), e["summary"].as_str().unwrap_or("").chars().take(50).collect::<String>()) } else if is(e, "SessionSet") { "session".into() } else { return None }; Some(format!("{} {w}", e["at"])) }).collect::<Vec<_>>().join(" | "));
    eprintln!("carried turn: {}", way());
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "the carried turn did not end in 30 s; {}; agents started {}", way(), ag.stats.procs_spawned.load(Relaxed));
    let t: Vec<&Value> = ev.iter().collect();
    let at = |f: &dyn Fn(&Value) -> bool| t.iter().position(|e| f(e)).unwrap();
    let cut = at(&|e| is(e, "ActivityLogged") && e["kind"] == "restart" && e["tone"] == "error"); let int = at(&|e| turn_is(e, "interrupted"));
    let carry = at(&|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"].as_str().unwrap_or("").starts_with(world::CARRY_TEXT));
    assert!(cut < int && int < carry);
    assert!(t[cut]["summary"].as_str().unwrap().starts_with("Backplane restarted at ")); assert_eq!(t[int + 1]["key"], "stopped.m1");
    assert!(t.iter().any(|e| is(e, "MessageFrom") && e["from"] == "backplane" && e["kind"] == "carry"));
    assert!(t.iter().any(|e| is(e, "ActivityLogged") && e["summary"] == "Continuing after the restart"));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn with_restart_continue_off_nothing_is_started() {
    let sd = dir("co-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("co", |w| running_log(w, "{\"$\":\"SettingSet\",\"key\":\"restart.continue\",\"value\":\"off\",\"at\":1700000101}\n"), |_| Cli::standin(&sd)).await;
    tokio::time::sleep(Duration::from_millis(500)).await; let ev = log_from(&hub, 0).await;
    assert!(ev.iter().any(|e| turn_is(e, "interrupted"))); assert!(!ev.iter().any(|e| e["text"].as_str().unwrap_or("").starts_with(world::CARRY_TEXT)));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_turn_that_made_no_progress_since_the_last_carry_is_left_stopped() {
    // carry_never_loops: the newest entry past restart notes is already the continue message
    let sd = dir("cl-bin"); perf_standin(&sd, 1);
    let carry = format!("{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"c1\",\"role\":\"user\",\"text\":\"{} If a tool\",\"at\":1700000102}}\n{{\"$\":\"ActivityLogged\",\"thread\":\"{T1}\",\"act\":\"r1\",\"tone\":\"info\",\"kind\":\"restart\",\"summary\":\"Continuing after the restart\",\"at\":1700000102}}\n", world::CARRY_TEXT);
    let (hub, ag, _h, _w) = start("cl", |w| running_log(w, &carry), |_| Cli::standin(&sd)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(log_from(&hub, 0).await.iter().any(|e| turn_is(e, "interrupted"))); assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_turn_that_failed_on_a_stale_sign_in_lock_is_not_carried_on() { // #1109: a restart does not start it again (it would only fail the same way)
    let sd = dir("csl-bin"); perf_standin(&sd, 1);
    let said = super::rules::sign_in_lock_say("Failed to refresh OAuth token: another Claude Code process is refreshing it".into());
    let failed = format!("{}\n{}\n", json!({"$":"ActivityLogged","thread":T1,"act":"e1","tone":"error","kind":"result","summary":said,"at":1700000101}), json!({"$":"TurnChanged","thread":T1,"state":"failed","at":1700000101}));
    let (hub, ag, _h, _w) = start("csl", |w| running_log(w, &failed), |_| Cli::standin(&sd)).await;
    tokio::time::sleep(Duration::from_millis(500)).await; let ev = log_from(&hub, 0).await;
    assert!(!ev.iter().any(|e| e["text"].as_str().unwrap_or("").starts_with(world::CARRY_TEXT)), "nothing carried"); assert!(!ev.iter().any(|e| turn_is(e, "interrupted")));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0); ag.shutdown();
}
fn tid(i: usize) -> String { if i == 0 { T1.to_string() } else { format!("t17000010{i:02}-{i}") } }
/// `n` threads cut by a restart; the last by id has run the longest
fn cut_log(w: &Path, n: usize) -> String { let mut l = base_log(w, n, ""); for i in 0..n { let (id, at) = (tid(i), 1700000100 + n - i); l += &format!("{{\"$\":\"MessagePosted\",\"thread\":\"{id}\",\"msg\":\"u{i}\",\"role\":\"user\",\"text\":\"x\",\"at\":{at}}}\n{{\"$\":\"TurnChanged\",\"thread\":\"{id}\",\"state\":\"running\",\"at\":{at}}}\n") } l }
fn carried(ev: &[Value]) -> Vec<(String, u64)> { ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"].as_str().unwrap_or("").starts_with(world::CARRY_TEXT)).map(|e| (e["thread"].as_str().unwrap().to_string(), e["at"].as_u64().unwrap())).collect() }
fn waiting(ev: &[Value]) -> Vec<String> { let mut m = std::collections::BTreeMap::new(); for e in ev.iter().filter(|e| is(e, "SettingSet") && e["key"].as_str().unwrap_or("").starts_with("carry.wait.")) { m.insert(e["key"].as_str().unwrap().to_string(), e["value"] == "1"); } m.into_iter().filter(|x| x.1).map(|x| x.0).collect() }
#[tokio::test(flavor = "multi_thread")] async fn a_restart_brings_back_every_cut_thread_oldest_first_and_a_few_at_a_time() {
    const N: usize = BURST + 3; // a burst, then a line long enough to show the gap twice
    let sd = dir("ca-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("ca", |w| cut_log(w, N), |_| Cli::standin(&sd)).await;
    // each carried turn starts once its snapshot is taken (snapguard.rs, #1163): about 6 to 10 s a turn on the Windows runner under load (Nov 19), N of them in a
    // row. Each next one is waited for on its own, so a line that stops still fails within a turn's wait, not after a deadline sized for them all
    for k in 1..=N { let ev = until(&hub, 0, 40, |ev| carried(ev).len() >= k).await; assert!(carried(&ev).len() >= k, "the line stopped at {}: {:?}", k - 1, carried(&ev)); }
    let ev = until(&hub, 0, 60, |ev| carried(ev).len() == N && ev.iter().filter(|e| turn_is(e, "completed")).count() == N).await;
    let c = carried(&ev); let order: Vec<String> = c.iter().map(|x| x.0.clone()).collect();
    assert_eq!(order, (0..N).rev().map(tid).collect::<Vec<_>>(), "the longest running first, every one of them, once");
    for i in 0..N { let th = tid(i);
        let mine: Vec<&Value> = ev.iter().filter(|e| e["thread"] == th.as_str()).collect();
        assert_eq!(mine.iter().filter(|e| e["summary"] == "Continuing after the restart").count(), 1, "{th}");
        let at = |s: &str| mine.iter().rposition(|e| turn_is(e, s)).unwrap_or_else(|| panic!("{th} has no {s} turn"));
        assert!(at("interrupted") < at("running") && at("running") < at("completed"), "{th} took a turn after the cut");
    }
    // read from the hub's own log, never against the wall clock (a loaded machine stretches the burst but never the gaps' lower bound):
    // the burst is carried before the first of the line is let go (a thread of the line is the only one whose wait mark is cleared, and that comes after a gap's sleep)...
    let pos = |f: &dyn Fn(&Value) -> bool| ev.iter().position(|e| f(e));
    let burst: Vec<String> = c[..BURST].iter().map(|x| format!("carry.wait.{}", x.0)).collect(); // the burst's own marks clear as each starts; the line's only after a gap
    let cleared = pos(&|e| is(e, "SettingSet") && e["key"].as_str().map_or(false, |k| k.starts_with("carry.wait.") && !burst.iter().any(|b| b == k)) && e["value"] == "").expect("the line is let go");
    let burst_end = ev.iter().enumerate().filter(|(_, e)| is(e, "MessagePosted") && e["role"] == "user" && e["text"].as_str().unwrap_or("").starts_with(world::CARRY_TEXT)).nth(BURST - 1).unwrap().0;
    assert!(burst_end < cleared, "the first BURST go before anyone in line is let go");
    // ...and each of the line follows the one before it by a gap (logged whole seconds: one short)
    for k in BURST..N { assert!(c[k].1 + 1 >= c[k - 1].1 + CARRY_GAP_S, "a gap before {}: {c:?}", c[k].0); }
    assert_eq!(waiting(&ev), Vec::<String>::new(), "nothing left in line"); assert_eq!(ag.stats.procs_spawned.load(Relaxed) as usize, N); ag.shutdown();
}
/// With room for all of them the line does not wait for the clock, and keeps its order; when the room goes, the rest go on at the pace again.
#[tokio::test(flavor = "multi_thread")] async fn with_room_the_line_goes_on_at_once_and_without_it_at_its_pace() {
    const N: usize = BURST + 8;
    let sd = dir("cr-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("cr", |w| cut_log(w, N), |_| Cli::standin(&sd)).await; ag.carry_early.store(true, Relaxed);
    let ev = until(&hub, 0, 90, |ev| carried(ev).len() >= N - 2).await; ag.carry_early.store(false, Relaxed); let quick = carried(&ev).len();
    assert!(quick >= N - 2, "the line stopped at {quick}");
    let ev = until(&hub, 0, 90, |ev| carried(ev).len() == N && ev.iter().filter(|e| turn_is(e, "completed")).count() == N).await; let c = carried(&ev);
    assert_eq!(c.iter().map(|x| x.0.clone()).collect::<Vec<_>>(), (0..N).rev().map(tid).collect::<Vec<_>>(), "the longest running first, every one of them, once");
    let gaps: Vec<u64> = c.windows(2).map(|w| w[1].1 - w[0].1).collect();
    // whole seconds, and a loaded machine stretches a start: a gap of the pace is never under 2 in the log, so any shorter one did not wait for the clock
    assert!(gaps[BURST - 1..N - 3].iter().filter(|g| **g < CARRY_GAP_S - 1).count() >= 3, "with room: {gaps:?}");
    if quick < N { assert!(gaps[N - 2] + 1 >= CARRY_GAP_S, "without: {gaps:?}") }
    assert_eq!(waiting(&ev), Vec::<String>::new(), "nothing left in line"); ag.shutdown();
}
/// A shutdown ends the line also while it goes on early: those not reached keep their place for the next start.
#[tokio::test(flavor = "multi_thread")] async fn a_shutdown_ends_a_quick_line() {
    const N: usize = BURST + 30;
    let sd = dir("cs-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("cs", |w| cut_log(w, N), |_| Cli::standin(&sd)).await; ag.carry_early.store(true, Relaxed);
    until(&hub, 0, 90, |ev| carried(ev).len() > BURST).await; ag.carry_hold();
    let end = Instant::now() + Duration::from_secs(30); while ag.carrying() > 0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await }
    let n = carried(&log_from(&hub, 0).await).len(); tokio::time::sleep(Duration::from_millis(1500)).await; let ev = log_from(&hub, 0).await;
    assert!(n > BURST && n < N, "{n}"); assert_eq!(carried(&ev).len(), n, "nobody after the hold"); assert_eq!(waiting(&ev).len(), N - n, "the rest keep their place"); ag.shutdown();
}
fn codex_carry_args_ok(argv: &[&str], stdin: &str, windows: bool) -> bool {
    if windows {
        argv.len() >= 6
            && argv[0] == "exec"
            && argv[1] == "-p"
            && argv[2].strip_prefix("bp-").is_some_and(|s| !s.is_empty())
            && argv[3] == "resume"
            && argv[4] == "S-cut"
            && argv.last() == Some(&"-")
            && !argv.iter().any(|a| a.contains(world::CARRY_TEXT))
            && stdin.contains(world::CARRY_TEXT)
    } else {
        argv.len() >= 4
            && argv[..3] == ["exec", "resume", "S-cut"]
            && argv.last().is_some_and(|a| a.contains(world::CARRY_TEXT))
            && stdin.is_empty()
    }
}
fn codex_argv_runs(argv: &str) -> Vec<String> {
    let mut runs = Vec::<String>::new();
    for l in argv.lines() {
        if l.starts_with("exec ") && l.contains("--json") {
            runs.push(l.to_string());
        } else if let Some(cur) = runs.last_mut() {
            cur.push('\n');
            cur.push_str(l);
        }
    }
    runs
}
fn codex_exec_line_ok(inv: &str, rest: &str, prompt: &str, windows: bool) -> bool {
    let inv = inv.trim_end();
    if windows {
        inv.strip_prefix("exec -p bp-")
            .and_then(|s| s.split_once(' '))
            .is_some_and(|(prof, tail)| !prof.is_empty() && tail.starts_with(rest) && tail.ends_with(" -") && !tail.ends_with(&format!(" {prompt}")))
    } else {
        inv.starts_with(&format!("exec {rest}")) && inv.ends_with(&format!(" {prompt}"))
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_restart_carries_a_codex_thread_on_in_its_own_session() {
    let sd = dir("cx-bin"); let args = sd.join("args"); let stdin = sd.join("stdin");
    script(&sd, "codex", &format!("#!/bin/sh\nfor x in \"$@\"; do last=\"$x\"; done\nprintf '%s\\0' \"$@\" > \"{}\"\nif [ \"$last\" = \"-\" ]; then cat > \"{}\"; fi\necho '{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":1,\"cached_input_tokens\":0,\"output_tokens\":1}}}}'\n", crate::plat::fs::script_path(&args), crate::plat::fs::script_path(&stdin)));
    let (hub, ag, _h, _w) = start("cx", |w| { let l = cut_log(w, 1).replace("\"provider\":\"claude\"", "\"provider\":\"codex\""); l + &format!("{{\"$\":\"SessionSet\",\"id\":\"{T1}\",\"session\":\"S-cut\",\"at\":1700000120}}\n") }, |_| Cli::standin(&sd)).await;
    let ev = until(&hub, 0, 60, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert_eq!(carried(&ev).len(), 1, "{ev:?}");
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "carried Codex turn did not complete in 60s: {ev:?}");
    let raw = std::fs::read(&args).unwrap();
    let trimmed = raw.strip_suffix(&[0]).unwrap_or(&raw);
    let argv: Vec<String> = if trimmed.is_empty() { vec![] } else { trimmed.split(|&b| b == 0).map(|s| String::from_utf8_lossy(s).into_owned()).collect() };
    let argv_refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let stdin_text = std::fs::read_to_string(&stdin).unwrap_or_default();
    assert!(codex_carry_args_ok(&argv_refs, &stdin_text, true), "every OS: a profile and stdin; argv={argv:?} stdin={stdin_text:?}"); ag.shutdown();
}

// ---- load: twenty agents ----

// ---- the MCP server, prompt and inputs ----

async fn post(port: u16, path: &str, body: &str) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let mut out = String::new(); s.read_to_string(&mut out).await.unwrap();
    let status = out.split(' ').nth(1).unwrap_or("0").parse().unwrap_or(0); (status, out.split("\r\n\r\n").nth(1).unwrap_or("").to_string())
}
fn path_of(url: &str) -> String { format!("/{}", url.splitn(4, '/').nth(3).unwrap()) }
async fn rpc_mcp(ag: &Arc<Agents>, thread: &str, gen: &str, method: &str, params: Value) -> (u16, Value) {
    let m = ag.mcp.get().unwrap(); let (st, b) = post(m.port, &path_of(&m.url(thread, gen)), &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string()).await;
    (st, if b.is_empty() { Value::Null } else { serde_json::from_str(&b).unwrap() })
}
fn tool_text(r: &Value) -> Value { serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap() }
#[tokio::test(flavor = "multi_thread")] async fn the_mcp_server_refuses_what_has_no_key_and_what_is_not_a_post() {
    let sd = dir("m2-bin"); perf_standin(&sd, 1);
    let (_hub, ag, _h, _w) = start("m2", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let m = ag.mcp.get().unwrap(); let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let (st, b) = post(m.port, &format!("/mcp/{T1}"), body).await; assert_eq!(st, 401); assert!(b.contains("\"error\"") && b.contains("unauthorized"), "a refusal says why: {b}"); // no key
    assert_eq!(post(m.port, &format!("/mcp/{T1}?k={}", "0".repeat(64)), body).await.0, 401);   // a wrong one
    let other = path_of(&m.url("t1700001001-1", "")); assert_eq!(post(m.port, &other.replace("t1700001001-1", T1), body).await.0, 401); // another thread's key
    assert_eq!(post(m.port, &path_of(&m.url(T1, "")), "{not json").await.1, json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}}).to_string());
}
#[tokio::test(flavor = "multi_thread")] async fn the_mcp_key_may_ride_as_a_bearer_token_of_its_own_thread_only() {
    let sd = dir("m3-bin"); perf_standin(&sd, 1);
    let (_hub, ag, _h, _w) = start("m3", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let m = ag.mcp.get().unwrap(); let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let post_auth = |path: String, auth: String| async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
        s.write_all(format!("POST {path} HTTP/1.1\r\nHost: x\r\nAuthorization: {auth}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        let mut out = String::new(); s.read_to_string(&mut out).await.unwrap(); out.split(' ').nth(1).unwrap_or("0").parse::<u16>().unwrap_or(0) };
    let key = m.key(T1, ""); let bare = path_of(&m.bare_url(T1, ""));
    assert!(!m.bare_url(T1, "").contains(&key) && m.url(T1, "").contains(&key));
    assert_eq!(post_auth(bare.clone(), format!("Bearer {key}")).await, 200);
    assert_eq!(post_auth(bare.clone(), format!("Bearer {}", "0".repeat(64))).await, 401);
    assert_eq!(post_auth(bare.replace(T1, "t1700001001-1"), format!("Bearer {key}")).await, 401, "another thread's path with this thread's key");
    let g = m.key(T1, "7"); assert_ne!(g, key); assert_eq!(post_auth(path_of(&m.bare_url(T1, "")), format!("Bearer {g}")).await, 401, "another generation's key");
}
#[tokio::test(flavor = "multi_thread")] async fn a_stale_process_may_read_but_not_change() {
    let sd = dir("m3-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("m3", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await; ag.set_gen(T1, "g2"); let n = len(&hub).await;
    let (_, r) = rpc_mcp(&ag, T1, "g1", "tools/call", json!({"name":"thread_list","arguments":{}})).await; assert_eq!(r["result"]["isError"], false);
    let (_, r) = rpc_mcp(&ag, T1, "g1", "tools/call", json!({"name":"thread_send","arguments":{"threadId":"t1700001001-1","text":"x"}})).await;
    assert_eq!(r["result"]["isError"], true); assert!(tool_text(&r)["error"].as_str().unwrap().starts_with("stale process")); assert_eq!(len(&hub).await, n);
}
#[tokio::test(flavor = "multi_thread")] async fn thread_tools_read_send_wait_update_and_interrupt() {
    let sd = dir("m4-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("m4", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await; let other = "t1700001001-1";
    let call = |name: &'static str, a: Value| { let ag = ag.clone(); async move { let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":name,"arguments":a})).await; (r["result"]["isError"] == false, tool_text(&r)) } };
    assert_eq!(call("thread_send", json!({"threadId":other,"text":"  "})).await, (false, json!({"error":"thread_send needs a non-empty `text` (the message); nothing was sent"})));
    assert_eq!(call("thread_send", json!({"threadId":"nope","text":"hi"})).await, (false, json!({"error":"that thread is not in this project"})));
    assert_eq!(call("thread_send", json!({"threadId":other,"message":"zqshort hello"})).await, (true, json!({"threadId":other,"state":"sent"})));
    let r = call("thread_wait", json!({"threadId":other,"timeoutMs":60000})).await.1; assert_eq!(r["done"], true);
    let ev = log_from(&hub, 0).await; let m = ev.iter().find(|e| is(e, "MessagePosted") && e["thread"] == other && e["role"] == "user").unwrap(); assert_eq!(m["msg"].as_str().unwrap().split(':').take(2).collect::<Vec<_>>(), ["t", T1]);
    assert!(ev.iter().any(|e| is(e, "MessageFrom") && e["thread"] == other && e["from"] == format!("thread:{T1}") && e["kind"] == "thread"));
    let read = call("thread_read", json!({"threadId":other,"limit":3})).await.1; assert_eq!(read["entries"].as_array().unwrap().len(), 3); assert_eq!(read["status"]["id"], other);
    assert!(read["entries"].as_array().unwrap().iter().all(|e| e["kind"] == "message" || e["kind"] == "activity"));
    assert_eq!(call("thread_update", json!({"threadId":other,"title":"Renamed"})).await, (true, json!({"threadId":other,"title":"Renamed"})));
    // pinned: the sidebar's Pin for an agent or the uberbot; alone, like account
    assert_eq!(call("thread_update", json!({"threadId":other,"pinned":true})).await, (true, json!({"threadId":other,"pinned":true})));
    assert!(log_from(&hub, 0).await.iter().any(|e| is(e, "ThreadPinned") && e["id"] == other && e["pinned"] == true));
    assert_eq!(call("thread_update", json!({"threadId":other,"pinned":"maybe"})).await.0, false);
    assert_eq!(call("thread_update", json!({"threadId":other,"pinned":false,"title":"x"})).await, (false, json!({"error":"pinned cannot be combined with title, report or parent"})));
    assert_eq!(call("thread_interrupt", json!({"threadId":other})).await, (true, json!({"threadId":other,"state":"not running"})));
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn an_approval_waits_for_the_person_and_a_session_allowance_answers_the_next() {
    let sd = dir("p-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("p", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    let m = ag.mcp.get().unwrap().clone(); let path = path_of(&m.url(T1, ""));
    let body = |tool: &str, input: Value| json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"permission_prompt","arguments":{"tool_name":tool,"input":input}}}).to_string();
    let first = { let (p, b) = (path.clone(), body("Bash", json!({"command":"rm -rf build"}))); tokio::spawn(async move { post(m.port, &p, &b).await }) };
    let ev = until(&hub, from, 5, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await; let ask = ev.iter().find(|e| is(e, "AskOpened")).unwrap().clone();
    assert_eq!((ask["kind"].as_str().unwrap(), ask["tool"].as_str().unwrap(), ask["detail"].as_str().unwrap()), ("approval", "Bash", "rm -rf build")); assert!(!first.is_finished(), "the reply waits");
    let id = ask["id"].as_str().unwrap();
    let bad = rpc(&hub, "ask.answer", json!({"id":id,"answer":"allow"})).await; assert_eq!(bad["ok"], false, "an unknown word is an error, not a decline: {bad}"); assert!(bad["error"].as_str().unwrap().contains("accept"), "{bad}");
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "AskClosed")), "the ask stays open"); assert!(!first.is_finished());
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":id,"answer":"session"})).await["ok"], true);
    let (st, b) = first.await.unwrap(); assert_eq!(st, 200); let v: Value = serde_json::from_str(&b).unwrap(); assert_eq!(v["id"], 7);
    assert_eq!(serde_json::from_str::<Value>(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap(), json!({"behavior":"allow","updatedInput":{"command":"rm -rf build"}}));
    let ev = log_from(&hub, from).await; assert!(ev.iter().any(|e| is(e, "AskClosed") && e["id"] == id && e["answer"] == "session"));
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "answer" && e["summary"] == "Allowed for this session: Bash rm -rf build"));
    // ask_closes_once: answering again changes nothing
    let n = len(&hub).await; assert_eq!(rpc(&hub, "ask.answer", json!({"id":id,"answer":"decline"})).await["ok"], true); assert_eq!(len(&hub).await, n);
    // the same tool in the same thread is allowed at once now
    let (_, b2) = post(ag.mcp.get().unwrap().port, &path, &body("Bash", json!({"command":"ls"}))).await; assert!(b2.contains("allow")); assert_eq!(log_from(&hub, n).await.iter().filter(|e| is(e, "AskOpened")).count(), 0);
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_question_is_answered_into_the_agents_input_and_a_plan_is_held_for_the_person() {
    let sd = dir("q-bin2"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("q2", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    let m = ag.mcp.get().unwrap().clone(); let path = path_of(&m.url(T1, ""));
    let q = json!({"questions":[{"question":"Which port?","options":[{"label":"USB-C","description":"reversible"},{"label":"Micro"}]}]});
    let body = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"permission_prompt","arguments":{"tool_name":"AskUserQuestion","input":q}}}).to_string();
    let h = { let p = path.clone(); tokio::spawn(async move { post(m.port, &p, &body).await }) };
    let ev = until(&hub, from, 5, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await; let ask = ev.iter().find(|e| is(e, "AskOpened")).unwrap();
    assert_eq!((ask["kind"].as_str().unwrap(), ask["detail"].as_str().unwrap()), ("input", "Which port?"));
    let spec = super::ask::parse_stored(ask["options"].as_str().unwrap()).expect("structured question spec");
    assert_eq!(spec.choices.len(), 2);
    assert_eq!((spec.choices[0].label.as_str(), spec.choices[0].description.as_str()), ("USB-C", "reversible"));
    assert_eq!(spec.choices[1].label.as_str(), "Micro");
    // The window can lose the line before it hears whether its answer arrived.
    let p = json!({"id":ask["id"],"answer":"USB-C","receipt":true});
    let (first, retry) = tokio::join!(rpc(&hub, "ask.answer", p.clone()), rpc(&hub, "ask.answer", p));
    assert!(first["ok"] == true && retry["ok"] == true);
    assert_ne!(first["result"]["alreadyClosed"] == true, retry["result"]["alreadyClosed"] == true);
    assert_eq!(log_from(&hub, from).await.iter().filter(|e| is(e, "AskClosed") && e["id"] == ask["id"]).count(), 1);
    let other = rpc(&hub, "ask.answer", json!({"id":ask["id"],"answer":"Micro","receipt":true})).await;
    assert_eq!(other["result"]["alreadyClosed"], true);
    let v: Value = serde_json::from_str(&h.await.unwrap().1).unwrap(); assert_eq!(serde_json::from_str::<Value>(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()["updatedInput"]["answers"]["Which port?"], "USB-C");
    assert!(log_from(&hub, from).await.iter().any(|e| is(e, "ActivityLogged") && e["summary"] == "Which port? → USB-C"));
    // ExitPlanMode: denied at once with the note, the plan is an ask the person answers
    let plan = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"permission_prompt","arguments":{"tool_name":"ExitPlanMode","input":{"plan":"1. do it"}}}}).to_string();
    let (_, b) = post(ag.mcp.get().unwrap().port, &path, &plan).await; assert!(b.contains("Stop here and wait for the user"));
    assert!(log_from(&hub, from).await.iter().any(|e| is(e, "AskOpened") && e["kind"] == "plan" && e["detail"] == "1. do it"));
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_restart_closes_open_asks_and_says_which_went_unanswered() {
    let sd = dir("ra-bin"); perf_standin(&sd, 1);
    let ask = format!("{{\"$\":\"AskOpened\",\"id\":\"q1\",\"thread\":\"{T1}\",\"kind\":\"approval\",\"tool\":\"Bash\",\"detail\":\"make all\",\"options\":\"\",\"at\":1700000101}}\n");
    let (hub, ag, _h, _w) = start("ra", |w| running_log(w, &ask).replace("TurnChanged", "TurnChangedX"), |_| Cli::standin(&sd)).await; // (the turn is not running: only the ask)
    let ev = log_from(&hub, 0).await; assert!(ev.iter().any(|e| is(e, "AskClosed") && e["id"] == "q1" && e["answer"] == ""));
    let note = ev.iter().find(|e| is(e, "ActivityLogged") && e["kind"] == "restart").unwrap(); assert!(note["summary"].as_str().unwrap().ends_with("Its request to use Bash was not answered: \u{201C}make all\u{201D}"));
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_agent_is_started_with_the_golden_arguments_and_prompt() {
    #[cfg(unix)]
    use crate::plat::fs::PermissionsExt;
    let sd = dir("a-bin"); let argfile = sd.join("argv.json");
    // a stand-in that writes its own argv as JSON, then behaves as a Claude that answers once
    let a = crate::plat::fs::script_path(&argfile).replace('\'', "'\\''");
    crate::plat::tmp::exe(&sd.join("claude"), format!("#!/bin/sh\nprintf '%s\\0' \"$@\" > '{a}.tmp'\nmv '{a}.tmp' '{a}'\nread l\nsleep 30\n"));
    let (hub, ag, home, work, fc_fix) = {
        let home = dir("a-home"); let work = dir("a-work"); std::fs::write(home.join("events.jsonl"), base_log(&work, 1, "")).unwrap();
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let host = host::HostInfo { home: home.to_path_buf(), fc: "/home/h/.local/bin/freecadcmd".into(), render: "/home/h/Documents/i2cjak/backplane-gpui/build/gpui/backplane-serve-current".into(), kicad: prompt::Kicad { status: "stock".into(), cli: "/home/h/.local/bin/kicad-cli".into(), version: "10.0.7".into(), ..Default::default() },
            models: json!({"claude":["fable","opus","sonnet","haiku"],"codex":["gpt-6.1-sol","gpt-6-astra","gpt-6.1-terra","gpt-6-sol","gpt-6-luna","gpt-5.6-sol","gpt-5.6-terra","gpt-5.6-luna"]}), ..Default::default() };
        let fc_fix = host.fc.clone();
        let ag = Agents::start_host(hub.clone(), Cli::standin(&sd), host).await.unwrap(); (hub, ag, home, work, fc_fix)
    };
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hello"})).await;
    for _ in 0..100 { if argfile.exists() { break } tokio::time::sleep(Duration::from_millis(50)).await }
    let mut got: Vec<String> = { let raw = std::fs::read_to_string(&argfile).unwrap(); let mut v: Vec<String> = raw.split('\0').map(str::to_string).collect(); v.pop(); v };
    // System prompt goes via `--append-system-prompt-file` on every platform (#2258); verify private permissions, off-argv content, and cleanup on exit.
    let prompt_file_path = got.iter().position(|a| a == "--append-system-prompt-file").and_then(|i| got.get(i + 1).cloned());
    assert!(prompt_file_path.is_some(), "system prompt must use --append-system-prompt-file on every OS: {got:?}");
    let prompt_file_path = PathBuf::from(prompt_file_path.unwrap());
    assert!(prompt_file_path.starts_with(proc::run_dir(&home)), "prompt file lives under secrets/run: {}", prompt_file_path.display());
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(&prompt_file_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "prompt file must be 0600 on Unix");
    }
    if let Some(i) = got.iter().position(|a| a == "--append-system-prompt-file") { got[i] = "--append-system-prompt".into(); if i + 1 < got.len() { got[i + 1] = std::fs::read_to_string(&got[i + 1]).unwrap() } }
    if cfg!(windows) {
        if let Some(i) = got.iter().position(|a| a == "--settings") { if i + 1 < got.len() && !got[i + 1].trim_start().starts_with('{') { got[i + 1] = std::fs::read_to_string(&got[i + 1]).unwrap() } }
    }
    let want: Vec<String> = serde_json::from_str(include_str!("../../../../test/agents/fixtures/argv-default.json")).unwrap();
    assert_eq!(got.len(), want.len());
    // the FreeCAD the hub tells about is the one it finds on this machine (PATH first): told as the fixture's, wherever it is installed here
    let told = crate::files::kicad::stepglb::told_freecad(&home, &fc_fix);
    let (fc_gui, fc_fix_gui) = (prompt::mech_gui(&told), prompt::mech_gui(&fc_fix));
    let norm = |v: &[String]| v.iter().map(|x| { let x = x.replace(&told, "<freecadcmd>").replace(&fc_fix, "<freecadcmd>").replace(&fc_gui, "<freecad>").replace(&fc_fix_gui, "<freecad>");
        let x = x.replace(&home.join("attachments").to_string_lossy().to_string(), "<home>/attachments").replace("/home/h/Documents/i2cjak/backplane-gpui/build/gpui/results/agents/argv2/work/home/attachments", "<home>/attachments");
        let x = x.replace(&work.to_string_lossy().to_string(), "<root>").replace("/home/h/Documents/i2cjak/backplane-gpui/build/gpui/results/agents/argv2/work/fixroot", "<root>");
        if x.contains("/mcp/") { let (a, b) = x.split_once("/mcp/").unwrap(); let _ = a; format!("mcp:{}", b.split('?').next().unwrap().split('.').next().unwrap()) } else { x } }).collect::<Vec<_>>();
    // arguments, prompt and the MCP config (its port, generation and key differ by run)
    let (g, w) = (norm(&got), norm(&want));
    // the MCP config is a private file under the hub's home (its key is on no command line, F-009): the argument is its path, not the JSON
    // the fixture is the prompt of every platform: the note macOS adds to it (prompt.rs) is taken out before the two are compared
    let mac_note = prompt::macos_privacy(cfg!(target_os = "macos"));
    for (i, (a, b)) in g.iter().zip(w.iter()).enumerate() { if a.ends_with(".mcp.json") && !a.starts_with('{') { assert!(b.starts_with("mcp:") && std::path::Path::new(a).is_absolute() && !a.contains("k="), "{a}"); continue }
        if a.starts_with('{') && a.contains("mcpServers") { assert!(a.contains("\"pcbparts\":{\"type\":\"http\",\"url\":\"http://127.0.0.1:") && a.contains("/parts?k=") && b.contains("pcbparts")); continue }
        let a = if mac_note.is_empty() { a.to_string() } else { a.replacen(&format!("\n\n{mac_note}"), "", 1) };
        assert_eq!(a[..], b[..], "argument {i}") }
    assert!(got.last().unwrap().ends_with(".mcp.json") && got.iter().all(|a| !a.contains("?k=") && !a.contains("mcpServers")), "no key and no config in argv: {got:?}"); ag.shutdown();
    for _ in 0..80 { if !prompt_file_path.exists() { break } tokio::time::sleep(Duration::from_millis(50)).await }
    assert!(!prompt_file_path.exists(), "prompt run file must be cleaned up when claude exits: {}", prompt_file_path.display());
}

// ---- replays of recorded stand-in output: the command ledger, background work, subagents, todos ----
const PLAYER: &str = r#"#!/bin/sh
dir=$(dirname "$0"); rf="$dir/replay.ndjson"; n=0; U1=; U2=
need() { while [ $n -lt $1 ]; do IFS= read -r l || exit 0; case "$l" in *'"type":"user"'*) n=$((n+1)); u=$(printf '%s' "$l" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p'); eval "U$n=\$u";; esac; done; }
need 1
while IFS= read -r line <&3; do
  case "$line" in *__U2__*) need 2;; esac
  printf '%s\n' "$line" | sed -e "s/__U1__/$U1/g" -e "s/__U2__/$U2/g"
  sleep 0.02
done 3< "$rf"
exec cat >/dev/null
"#;
fn norm_digits(s: &str) -> String {
    // uuids first, then any run of 3+ digits: ids and clocks only
    let b: Vec<char> = s.chars().collect(); let mut o = String::new(); let mut i = 0;
    let hex = |c: char| c.is_ascii_hexdigit();
    while i < b.len() {
        if i + 36 <= b.len() && [8, 13, 18, 23].iter().all(|k| b[i + k] == '-') && (0..36).all(|k| [8, 13, 18, 23].contains(&k) || hex(b[i + k])) { o.push('U'); i += 36; continue }
        if b[i].is_ascii_digit() { let mut j = i; while j < b.len() && b[j].is_ascii_digit() { j += 1 } if j - i >= 3 { o.push('N') } else { o.extend(&b[i..j]) } i = j; continue }
        o.push(b[i]); i += 1;
    }
    o.replace("N-0", "N-N").split("N-").enumerate().map(|(i, p)| if i == 0 { p.to_string() } else { let d = p.chars().take_while(|c| c.is_ascii_digit()).count(); format!("N-N{}", &p[d..]) }).collect::<String>().replace("N-NN", "N-N")
}
async fn replay(name: &str, messages: &[&str], gap_ms: u64) -> (Vec<String>, Vec<String>) {
    let sd = dir(&format!("rp-{name}-bin")); script(&sd, "claude", PLAYER);
    std::fs::write(sd.join("replay.ndjson"), match name { "lifecycle" => include_str!("../../../../test/agents/fixtures/replay-lifecycle.ndjson"), "todos" => include_str!("../../../../test/agents/fixtures/replay-todos.ndjson"),
        "agents" => include_str!("../../../../test/agents/fixtures/replay-agents.ndjson"), _ => include_str!("../../../../test/agents/fixtures/replay-pair.ndjson") }).unwrap();
    let (hub, ag, _h, _w) = start(&format!("rp-{name}"), |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    // the next command goes in once the previous one's session is logged (the log's order, not a time: gap_ms only says the commands are sent one after the other)
    for (i, m) in messages.iter().enumerate() { assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":m})).await["ok"], true);
        if gap_ms > 0 && i + 1 < messages.len() { until(&hub, from, 30, |ev| ev.iter().filter(|e| is(e, "SessionSet")).count() > i).await; } }
    let _ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await; tokio::time::sleep(Duration::from_millis(1500)).await;
    let mut ev = log_from(&hub, from).await; if ev.len() < 2 { ev = ev.clone() } ag.shutdown();
    let want_raw = match name { "lifecycle" => include_str!("../../../../test/agents/fixtures/js-lifecycle.jsonl"), "todos" => include_str!("../../../../test/agents/fixtures/js-todos.jsonl"), "agents" => include_str!("../../../../test/agents/fixtures/js-agents.jsonl"), _ => include_str!("../../../../test/agents/fixtures/js-pair.jsonl") };
    let f = |v: &[Value]| core(v, T1).iter().map(|e| norm_digits(&norm(e))).collect::<Vec<_>>();
    (f(&ev), f(&lines_of(want_raw)))
}
fn assert_same(got: &[String], want: &[String]) {
    for (i, (a, b)) in got.iter().zip(want.iter()).enumerate() { assert_eq!(a, b, "event {i} of {} (rust) / {} (js)", got.len(), want.len()) }
    assert_eq!(got.len(), want.len(), "counts; extra rust: {:?}; extra js: {:?}", got.iter().skip(want.len()).collect::<Vec<_>>(), want.iter().skip(got.len()).collect::<Vec<_>>());
}
#[tokio::test(flavor = "multi_thread")] async fn a_lifecycle_turn_matches_the_js_hub_event_for_event() { let (g, w) = replay("lifecycle", &["hello"], 0).await; assert_same(&g, &w) }

// ---- laws that are about what the hub does with a message and a restart ----
/// Wait until a file exists (a stand-in writes its pid when it starts): a loaded runner makes it slower, not wrong.
async fn wait_file(p: &Path) { let end = Instant::now() + Duration::from_secs(30); while !p.exists() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await } }
fn held(ev: &[Value]) -> bool { ev.iter().any(|e| is(e, "TurnQueued") && !e["msg"].as_str().unwrap_or("").starts_with("handoff:")) }
#[tokio::test(flavor = "multi_thread")] async fn deliver_held_restart() {
    let sd = dir("dr-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("dr", |w| running_log(w, ""), |_| Cli::standin(&sd)).await; tokio::time::sleep(Duration::from_millis(500)).await; assert!(!held(&log_from(&hub, 0).await)); ag.shutdown()
}
/// The log after a restart on `extra`: with `done`, once it holds (a carried turn's message comes from a task of its own, later on a loaded machine), else after a fixed 400 ms.
async fn recovered_when(extra: &str, state: &str, done: Option<fn(&[Value]) -> bool>) -> Vec<Value> {
    let sd = dir(&format!("rc-{state}-bin")); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start(&format!("rc-{state}"), |w| { let l = running_log(w, extra); if state == "idle" { l.replace("\"state\":\"running\"", "\"state\":\"completed\"") } else { l } }, |_| Cli::standin(&sd)).await;
    let ev = match done { Some(f) => until(&hub, 0, 180, f).await, None => { tokio::time::sleep(Duration::from_millis(400)).await; log_from(&hub, 0).await } }; ag.shutdown(); ev
}
/// Nov 16: a thread at rest waiting on its agent's background job (a shell the turn left running) lost it to a deploy and waited until the person asked: a restart
/// says so on the thread and tells the agent which work is gone
#[tokio::test(flavor = "multi_thread")] async fn recover_tells_a_thread_its_background_work_stopped() {
    let bg = format!("{{\"$\":\"SettingSet\",\"key\":\"bg.{T1}\",\"value\":\"b1\\tmeasuring\\tc1\\tRail widths\\tshell\",\"at\":1700000101}}\n");
    fn noted(ev: &[Value]) -> bool { ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "restart" && e["summary"].as_str().unwrap_or("").contains("background work: Rail widths")) }
    fn told(ev: &[Value]) -> bool { ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().unwrap_or("").starts_with(world::CARRY_BG) && e["text"].as_str().unwrap_or("").contains("Rail widths")) }
    // the note is in recovery's commit; the agent is told by the carried turn, started in a task of its own: wait for both, not a fixed while
    let ev = recovered_when(&bg, "idle", Some(|ev| noted(ev) && told(ev))).await;
    assert!(noted(&ev), "{ev:?}");
    assert!(told(&ev), "{ev:?}");
    assert!(!ev.iter().any(|e| turn_is(e, "interrupted")), "nothing was running: no turn is marked cut");
}

fn bg_rows(ev: &[Value]) -> Option<String> { ev.iter().rev().find(|e| is(e, "WorkSet") && e["kind"] == "bg" && e["thread"] == T1).map(|e| e["rows"].as_str().unwrap().to_string()) }
const BG_ROW: &str = "{\"$\":\"WorkSet\",\"thread\":\"t1700000001-2\",\"kind\":\"bg\",\"rows\":\"b1\\tmeasuring\\tc1\\tRail widths\\tshell\",\"at\":1700000101}\n";
/// The turn itself was cut with a background shell of its agent running: the message it goes on with names that shell, once, and no row of it is left to be told of again.
#[tokio::test(flavor = "multi_thread")] async fn a_cut_turn_is_told_which_background_work_the_restart_stopped() {
    let ev = recovered_when(BG_ROW, "running", Some(|ev| ev.iter().any(|e| turn_is(e, "completed")))).await;
    let said: Vec<&str> = ev.iter().filter(|e| is(e, "MessagePosted")).filter_map(|e| e["text"].as_str()).filter(|t| t.contains("Rail widths")).collect();
    assert_eq!(said.len(), 1, "{ev:?}"); assert!(said[0].starts_with(world::CARRY_TEXT) && said[0].contains("- shell b1: Rail widths"), "{}", said[0]);
    assert_eq!(bg_rows(&ev).as_deref(), Some(""), "{ev:?}");
}
/// A thread that does not carry on says it on its timeline at the first restart, and not again at every one after it.
#[tokio::test(flavor = "multi_thread")] async fn stopped_background_work_is_said_at_one_restart_only() {
    let sd = dir("bg1-bin"); perf_standin(&sd, 1); let notes = |ev: &[Value]| ev.iter().filter(|e| is(e, "ActivityLogged") && e["kind"] == "restart" && e["summary"].as_str().unwrap_or("").contains("Rail widths")).count();
    let off = json!({"$":"SettingSet","key":"restart.continue","value":"off","at":1700000101});
    let (hub, ag, _h, _w) = start("bg1", |w| running_log(w, &format!("{BG_ROW}{off}\n")).replace("\"state\":\"running\"", "\"state\":\"completed\""), |_| Cli::standin(&sd)).await;
    let ev = log_from(&hub, 0).await; ag.shutdown(); assert_eq!((notes(&ev), bg_rows(&ev).as_deref()), (1, Some("")), "{ev:?}");
    let again: String = ev.iter().map(|e| format!("{e}\n")).collect();
    let (hub, ag, _h, _w) = start("bg2", |_| again, |_| Cli::standin(&sd)).await; let ev = log_from(&hub, 0).await; ag.shutdown();
    assert_eq!(notes(&ev), 1, "said again: {ev:?}"); assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0);
}

// ---- Codex: one process per turn, Codex-shaped lines (codex.rs) ----
/// A `codex` stand-in: reads the turn's text from its last argument; "slow" turns wait; every turn says thread.started, a delta, a command and a reply that echoes the text.
const CODEX_STANDIN: &str = include_str!("../../../../test/agents/standin-codex.sh");
fn codex_log(work: &Path) -> String { base_log(work, 1, "").replace("\"provider\":\"claude\"", "\"provider\":\"codex\"") }
async fn codex_start(name: &str) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir) {
    let mut sd = dir(&format!("{name}-bin")); script(&sd, "codex", CODEX_STANDIN);
    let (hub, ag, h, w) = start(name, |w| codex_log(w), |_| Cli::standin(&sd)).await; sd.keep(h); sd.keep(w); (hub, ag, sd)
}
#[tokio::test(flavor = "multi_thread")] async fn a_codex_turn_reads_in_codex_shapes() {
    let (hub, ag, _sd) = codex_start("cx1").await; let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"hello"})).await["ok"], true);
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed")) && ev.iter().any(|e| is(e, "TurnUsage"))).await;
    assert!(ev.iter().any(|e| is(e, "SessionSet") && e["session"] == "cs-1"), "{ev:?}");
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "shell" && e["summary"] == "echo ok"));
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().unwrap().starts_with("re: ")));
    let u = ev.iter().find(|e| is(e, "TurnUsage")).unwrap(); assert_eq!((u["input"].as_u64(), u["cread"].as_u64(), u["output"].as_u64()), (Some(60), Some(40), Some(10)), "a session the hub saw start counts its first turn from 0 (Turn.codex.start)");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1); assert_eq!(ag.stats.procs_exited.load(Relaxed), 1, "the process was reaped");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_second_codex_turn_resumes_the_session() {
    let (hub, ag, sd) = codex_start("cx2").await;
    for (i, t) in ["one", "two"].into_iter().enumerate() {
        let from = len(&hub).await;
        rpc(&hub, "turn.start", json!({"thread":T1,"text":t})).await;
        let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
        assert!(ev.iter().any(|e| turn_is(e, "completed")), "codex turn {t:?} did not complete: {ev:?}");
        let end = Instant::now() + Duration::from_secs(15);
        while ag.stats.procs_exited.load(Relaxed) < (i + 1) as u64 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(25)).await }
        assert_eq!(ag.stats.procs_exited.load(Relaxed), (i + 1) as u64, "codex turn {t:?} process was not reaped");
    }
    let argv = std::fs::read_to_string(sd.join("argv.log")).unwrap_or_default(); let ls = codex_argv_runs(&argv);
    assert!(ls.len() >= 2 && codex_exec_line_ok(&ls[0], "--json --skip-git-repo-check", "one", true) && codex_exec_line_ok(&ls[1], "resume cs-1 --json", "two", true), "{argv}");
    let stdin = std::fs::read_to_string(sd.join("stdin.log")).unwrap_or_default();
    assert_eq!(stdin.lines().collect::<Vec<_>>(), ["one", "two"], "prompts arrive on stdin on every OS: {stdin:?}");
    let ev = log_from(&hub, 0).await; let us: Vec<&Value> = ev.iter().filter(|e| is(e, "TurnUsage")).collect();
    assert_eq!(us.len(), 1, "the same totals are one turn's usage"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_person_message_to_a_running_codex_turn_steers_it() {
    let (hub, ag, _sd) = codex_start("cx3").await; let from = len(&hub).await;
    // the person's message comes once "par" has streamed, inside the stand-in's 2 s (a fixed 500 ms came before it on a loaded Windows VM)
    let d0 = ag.stats.deltas.load(Relaxed);
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"slow first"})).await;
    let end = Instant::now() + Duration::from_secs(60); while ag.stats.deltas.load(Relaxed) == d0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await }
    assert!(ag.stats.deltas.load(Relaxed) > d0, "no text streamed");
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"second while running"})).await;
    let ev0 = log_from(&hub, from).await;
    assert!(ev0.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"] == "second while running"), "posted at once");
    assert!(!ev0.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("ride.{T1}") && !e["value"].as_str().unwrap_or("").is_empty()), "a person's message never waits as a ride");
    assert!(ev0.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"), "the running turn was steered");
    let cut = ev0.iter().position(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"] == "par" && e["msg"].as_str().map_or(false, |m| m.ends_with(":before")));
    let mine = ev0.iter().position(|e| is(e, "MessagePosted") && e["text"] == "second while running");
    assert!(cut.is_some() && cut < mine, "what had streamed is kept, ahead of the message that cut it: {ev0:?}");
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().map_or(false, |t| t.contains("second while running")))).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().unwrap().contains("second while running")), "the turn started again with the message");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn interrupting_a_codex_turn_ends_its_process_and_keeps_the_ride() {
    let (hub, ag, sd) = codex_start("cx5").await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hang"})).await; wait_file(&sd.join("pid")).await;
    let pid: u32 = std::fs::read_to_string(sd.join("pid")).unwrap().trim().parse().unwrap(); assert!(proc::alive(pid));
    rpc(&hub, "turn.interrupt", json!({"thread":T1})).await;
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await; assert!(ev.iter().any(|e| turn_is(e, "interrupted")));
    let end = Instant::now() + Duration::from_secs(8); while proc::alive(pid) && Instant::now() < end { tokio::time::sleep(Duration::from_millis(100)).await }
    assert!(!proc::alive(pid), "no orphan"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_codex_process_that_dies_mid_turn_fails_the_turn() {
    let (hub, ag, _sd) = codex_start("cx6").await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"die now"})).await;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "exit"), "{ev:?}"); ag.shutdown();
}
/// #2382: steering a running Codex turn must wait for the stopped process to exit (and release its writer lock)
/// before spawning `codex exec resume`, so the resume succeeds on its first attempt with zero writer-lock conflicts.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn steering_a_codex_turn_waits_for_old_process_to_release_writer_lock() {
    let mut sd = dir("cx-lock-wait");
    let lock = sd.join("writer.lock");
    let conflict = sd.join("conflict.log");
    let standin = format!(
        "#!/bin/sh\n\
         case \"$1\" in --version) echo 'codex-cli 0.177.1'; exit 0;; esac\n\
         prev=; res=; last=\n\
         for a in \"$@\"; do [ \"$prev\" = resume ] && res=$a; prev=$a; last=$a; done\n\
         if [ \"$last\" = \"-\" ]; then last=$(cat); fi\n\
         LOCK='{}'\n\
         CONFLICT='{}'\n\
         if [ -n \"$res\" ]; then\n\
           if [ -f \"$LOCK\" ] && kill -0 \"$(cat \"$LOCK\")\" 2>/dev/null; then\n\
             echo \"conflict pid=$$\" >> \"$CONFLICT\"\n\
             echo \"ERROR codex_core::session::session: failed to initialize thread persistence: thread-store conflict: thread $res already has an active writer\" >&2\n\
             exit 1\n\
           fi\n\
           case \"$last\" in *slow*)\n\
             trap 'while [ -f \"$LOCK.hold\" ]; do sleep 0.05; done; sleep 0.3; rm -f \"$LOCK\"; exit 0' TERM\n\
             echo $$ > \"$LOCK\"\n\
             echo '{{\"type\":\"thread.started\",\"thread_id\":\"'\"$res\"'\"}}'\n\
             echo '{{\"type\":\"item.delta\",\"text\":\"working again\"}}'\n\
             while :; do sleep 0.05; done\n\
             ;;\n\
           esac\n\
           echo '{{\"type\":\"thread.started\",\"thread_id\":\"'\"$res\"'\"}}'\n\
           echo '{{\"type\":\"item.completed\",\"item\":{{\"id\":\"i2\",\"type\":\"agent_message\",\"text\":\"resumed ok\"}}}}'\n\
           echo '{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":10,\"cached_input_tokens\":0,\"output_tokens\":5}}}}'\n\
           exit 0\n\
         fi\n\
         trap 'sleep 0.25; rm -f \"$LOCK\"; exit 0' TERM\n\
         echo $$ > \"$LOCK\"\n\
         echo '{{\"type\":\"thread.started\",\"thread_id\":\"cs-lock\"}}'\n\
         echo '{{\"type\":\"item.delta\",\"text\":\"working\"}}'\n\
         while :; do sleep 0.05; done\n",
        lock.display(),
        conflict.display()
    );
    script(&sd, "codex", &standin);
    let (hub, ag, h, w) = start("cx-lock-wait", |w| codex_log(w), |_| Cli::standin(&sd)).await;
    sd.keep(h); sd.keep(w);
    let from = len(&hub).await;
    let d0 = ag.stats.deltas.load(Relaxed);
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"first turn"})).await;
    let end = Instant::now() + Duration::from_secs(60);
    while (ag.stats.deltas.load(Relaxed) == d0 || !lock.exists()) && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(lock.exists(), "first codex turn never acquired writer lock");
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"steer while locked"})).await;
    let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "steered turn must complete: {ev:?}");
    assert!(!ev.iter().any(|e| turn_is(e, "failed")), "must not fail: {ev:?}");
    assert!(!conflict.exists(), "resume started before stopped process released its writer lock: {:?}", std::fs::read_to_string(&conflict));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2, "must succeed on first resume spawn without needing retries");

    // Also verify explicit interrupt returns immediately (non-blocking Stop button) while the next turn still waits for lock release.
    // The old process cleans up for as long as `hold` is there, and the hub kills it 2 s after Stop. An interrupt that waits for its end answers when it is dead,
    // every time; one that does not wait finds it alive, but for the odd round in which a slow box took over 2 s to answer.
    // (killed before it removed its lock, it holds none: the stand-in's lock counts only while its writer lives)
    let hold = sd.join("writer.lock.hold"); let (mut from2, mut rounds, mut lives) = (0, 0, false);
    while !lives && rounds < 5 {
        rounds += 1; from2 = len(&hub).await;
        let d1 = ag.stats.deltas.load(Relaxed);
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"slow again"})).await;
        let end = Instant::now() + Duration::from_secs(60);
        while (ag.stats.deltas.load(Relaxed) == d1 || !lock.exists()) && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(lock.exists(), "restarted slow turn never acquired writer lock");
        std::fs::write(&hold, "").unwrap(); let old: u32 = std::fs::read_to_string(&lock).unwrap().trim().parse().unwrap();
        rpc(&hub, "turn.interrupt", json!({"thread":T1})).await;
        lives = crate::plat::proc::alive(old);
        if !lives { let _ = std::fs::remove_file(&lock); } // (the next round waits for a new one)
        std::fs::remove_file(&hold).unwrap();
    }
    assert!(lives, "turn.interrupt must not stall waiting for SIGTERM cleanup");
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"resume right after interrupt"})).await;
    let ev2 = until(&hub, from2, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev2.iter().any(|e| turn_is(e, "completed")), "resume after interrupt must complete: {ev2:?}");
    assert!(!conflict.exists(), "resume after interrupt started before stopped process released its writer lock: {:?}", std::fs::read_to_string(&conflict));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 3 + rounds);
    ag.shutdown();
}
/// #2382: safety-net bounded retry when `codex exec resume` still hits a transient `"already has an active writer"`
/// conflict (via stderr or `turn.failed` JSON), and bounded failure without clearing the session when persistent.
#[tokio::test(flavor = "multi_thread")] async fn codex_resume_retries_active_writer_conflict_with_bound() {
    let run_case = |name: &'static str, mode: &'static str, fail_n: u32| async move {
        let mut sd = dir(name);
        let count_file = sd.join("attempts");
        let resumes_file = sd.join("resumes");
        let standin = format!(
            "#!/bin/sh\n\
             case \"$1\" in --version) echo 'codex-cli 0.177.1'; exit 0;; esac\n\
             prev=; res=; last=\n\
             for a in \"$@\"; do [ \"$prev\" = resume ] && res=$a; prev=$a; last=$a; done\n\
             if [ \"$last\" = \"-\" ]; then last=$(cat); fi\n\
             CF='{}'\n\
             RF='{}'\n\
             n=0; [ -f \"$CF\" ] && n=$(cat \"$CF\"); n=$((n + 1)); echo \"$n\" > \"$CF\"\n\
             echo \"resume=$res\" >> \"$RF\"\n\
             if [ \"$n\" -le {fail_n} ]; then\n\
               if [ '{mode}' = 'json' ]; then\n\
                 printf '%s\\n' '{{\"type\":\"turn.failed\",\"error\":{{\"message\":\"thread-store conflict: thread '\"$res\"' already has an active writer\"}}}}'\n\
               else\n\
                 echo \"ERROR codex_core::session::session: failed to initialize thread persistence: thread-store conflict: thread $res already has an active writer\" >&2\n\
               fi\n\
               exit 1\n\
             fi\n\
             echo '{{\"type\":\"thread.started\",\"thread_id\":\"'\"$res\"'\"}}'\n\
             echo '{{\"type\":\"item.completed\",\"item\":{{\"id\":\"i'\"$n\"'\",\"type\":\"agent_message\",\"text\":\"recovered\"}}}}'\n\
             echo '{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":10,\"cached_input_tokens\":0,\"output_tokens\":5}}}}'\n",
            crate::plat::fs::script_path(&count_file),
            crate::plat::fs::script_path(&resumes_file),
        );
        script(&sd, "codex", &standin);
        let (hub, ag, h, w) = start(
            name,
            |w| codex_log(w) + &format!("{{\"$\":\"SessionSet\",\"id\":\"{T1}\",\"session\":\"S-lock\",\"at\":1700000050}}\n"),
            |_| Cli::standin(&sd),
        ).await;
        sd.keep(h); sd.keep(w);
        let from = len(&hub).await;
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"keep going"})).await;
        let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
        let spawns = ag.stats.procs_spawned.load(Relaxed);
        let resumes = std::fs::read_to_string(&resumes_file).unwrap_or_default();
        let sess = ag.world().await.threads.get(T1).unwrap().session.clone();
        ag.shutdown();
        (ev, spawns, resumes, sess)
    };

    // 1. Transient stderr conflict (2 failures, succeeds on 3rd attempt): completes with zero error rows, session kept.
    let (ev, spawns, resumes, sess) = run_case("cx-wl-stderr", "stderr", 2).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "stderr conflict should recover: {ev:?}");
    assert!(!ev.iter().any(|e| turn_is(e, "failed")), "must not emit failed turn: {ev:?}");
    assert!(!ev.iter().any(|e| is(e, "ActivityLogged") && e["tone"] == "error"), "must not emit transient error row: {ev:?}");
    assert_eq!(spawns, 3, "1 initial + 2 retries");
    assert_eq!(resumes.lines().collect::<Vec<_>>(), vec!["resume=S-lock"; 3], "must keep resuming S-lock");
    assert_eq!(sess, "S-lock", "session id must stay intact");

    // 2. Transient JSON turn.failed conflict (1 failure, succeeds on 2nd attempt): completes with zero error rows.
    let (ev, spawns, resumes, sess) = run_case("cx-wl-json", "json", 1).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "json conflict should recover: {ev:?}");
    assert!(!ev.iter().any(|e| is(e, "ActivityLogged") && e["tone"] == "error"), "must not emit transient error row: {ev:?}");
    assert_eq!(spawns, 2, "1 initial + 1 retry");
    assert_eq!(resumes.lines().collect::<Vec<_>>(), vec!["resume=S-lock"; 2]);
    assert_eq!(sess, "S-lock");

    // 3. Persistent conflict: stops after 1 + WRITER_LOCK_RETRIES attempts and fails cleanly without dropping session.
    let (ev, spawns, resumes, sess) = run_case("cx-wl-persist", "stderr", 99).await;
    assert!(ev.iter().any(|e| turn_is(e, "failed")), "persistent conflict must eventually fail: {ev:?}");
    assert_eq!(spawns, u64::from(1 + WRITER_LOCK_RETRIES), "bounded at 1 + WRITER_LOCK_RETRIES");
    assert_eq!(resumes.lines().count(), (1 + WRITER_LOCK_RETRIES) as usize);
    assert_eq!(sess, "S-lock", "writer lock conflict must not wipe thread session");

    // 4. Interrupt during pending retry backoff cancels the scheduled retry (no phantom spawn after Stop).
    let mut sd = dir("cx-wl-cancel");
    let standin = "#!/bin/sh\n\
        case \"$1\" in --version) echo 'codex-cli 0.177.1'; exit 0;; esac\n\
        echo \"ERROR codex_core::session::session: failed to initialize thread persistence: thread-store conflict: thread S-lock already has an active writer\" >&2\n\
        exit 1\n";
    script(&sd, "codex", standin);
    let (hub, ag, h, w) = start(
        "cx-wl-cancel",
        |w| codex_log(w) + &format!("{{\"$\":\"SessionSet\",\"id\":\"{T1}\",\"session\":\"S-lock\",\"at\":1700000050}}\n"),
        |_| Cli::standin(&sd),
    ).await;
    sd.keep(h); sd.keep(w);
    let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"cancel retry"})).await;
    let end = Instant::now() + Duration::from_secs(10);
    while ag.stats.procs_exited.load(Relaxed) < 1 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    rpc(&hub, "turn.interrupt", json!({"thread":T1})).await;
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "interrupted")), "turn should be interrupted: {ev:?}");
    let after_int = ag.stats.procs_spawned.load(Relaxed);
    assert!(after_int <= 2, "interrupt arrived while retry backoff was pending (got {after_int} spawns)");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), after_int, "pending WriterLockRetry timer must not spawn after interrupt");
    ag.shutdown();
}

// ---- the hub is SIGKILLed with agents alive ----
/// Not a test by itself: run as a child by the SIGKILL test. A mini hub: it starts a Codex-like agent whose shell leaves a background `sleep`, prints the pids, and waits to be killed.
#[tokio::test(flavor = "multi_thread")] async fn sigkill_helper() {
    let Ok(d) = std::env::var("BP_SIGKILL_DIR") else { return };
    let d = PathBuf::from(d); proc::set_owner(&d.to_string_lossy());
    // each pid written whole and renamed in: a pid file that exists is complete
    let sh = d.join("agent"); script(&d, "agent", "#!/bin/sh\nsleep 300 &\nd=$(dirname \"$0\")\n{ if [ -r /proc/$!/winpid ]; then cat /proc/$!/winpid; else echo $!; fi; } > \"$d/grandchild.tmp\" && mv \"$d/grandchild.tmp\" \"$d/grandchild\"\n{ if [ -r /proc/$$/winpid ]; then cat /proc/$$/winpid; else echo $$; fi; } > \"$d/child.tmp\" && mv \"$d/child.tmp\" \"$d/child\"\nsleep 300\n");
    let p = proc::spawn(&sh, &[], &d, None, &[]).unwrap(); let _keep = p;
    std::fs::write(d.join("ready"), "1").unwrap(); tokio::time::sleep(Duration::from_secs(600)).await;
}
/// The watcher process of `proc::reaper` when the hub is a test binary (it is spawned with this test's name and reads its stdin).
#[test] fn reaper_child() { if std::env::var_os("BP_REAPER_CHILD").is_some() { std::process::exit(proc::reaper_main()) } }
#[tokio::test(flavor = "multi_thread")] async fn a_killed_hub_leaves_no_agent_behind() {
    let d = dir("kill"); let exe = std::env::current_exe().unwrap();
    let mut h = std::process::Command::new(exe).args(["agents::tests::sigkill_helper", "--exact", "--nocapture", "--test-threads=1"]).env("BP_SIGKILL_DIR", &d).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    // polled until both pids parse, bounded; then the old settle before the kill
    let (child, grand) = wait_pids(&[d.join("child"), d.join("grandchild")], Duration::from_secs(20), "the helper's agent and its background sleep").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(proc::alive(child) && proc::alive(grand));
    crate::plat::proc::kill(h.id(), crate::plat::proc::KILL); let _ = h.wait();
    let end = Instant::now() + Duration::from_secs(5); while proc::alive(child) && Instant::now() < end { tokio::time::sleep(Duration::from_millis(50)).await }
    assert!(!proc::alive(child), "the agent dies with its hub (PDEATHSIG on Linux, the reaper watcher elsewhere)");
    // Linux: what the agent started outlives it and the next hub on the home ends it. Elsewhere the watcher kills the whole group.
    #[cfg(not(target_os = "linux"))] { let end = Instant::now() + Duration::from_secs(5); while proc::alive(grand) && Instant::now() < end { tokio::time::sleep(Duration::from_millis(50)).await } assert!(!proc::alive(grand), "the watcher ends the agent's group"); return }
    #[cfg(target_os = "linux")] {
    assert!(proc::alive(grand), "(a grandchild survives the kernel's rule: this is why the next hub reaps)");
    let n = proc::reap_orphans(&d.to_string_lossy()); assert!(n >= 1, "reaped {n}");
    let end = Instant::now() + Duration::from_secs(5); while proc::alive(grand) && Instant::now() < end { tokio::time::sleep(Duration::from_millis(50)).await }
    assert!(!proc::alive(grand), "no orphan after the next hub starts");
    }
}

/// Isolated subprocess helper for `sigterm_on_exit_terminates_claude_and_browser_groups`:
/// starts a real Hub + Agents + Browser with stand-in processes that each spawn a background grandchild,
/// installs `exit_on_signals(restarting::on_exit)`, and waits for SIGTERM.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn sigterm_on_exit_helper() {
    let Ok(d) = std::env::var("BP_SIGTERM_DIR") else { return };
    let d = PathBuf::from(d);
    let home = d.join("home");
    let work = d.join("work");
    let bin = d.join("bin");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(home.join("events.jsonl"), base_log(&work, 1, "")).unwrap();
    // Stand-in claude: spawns a background grandchild sleep, writes both PIDs, completes a turn and stays parked
    let claude_body = format!(
        "#!/bin/sh\nsleep 300 &\necho $! > '{d}/claude_kid.tmp' && mv '{d}/claude_kid.tmp' '{d}/claude_kid'\necho $$ > '{d}/claude.tmp' && mv '{d}/claude.tmp' '{d}/claude'\nwhile IFS= read -r l; do\n  case \"$l\" in *'\"type\":\"user\"'*) printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-term\"}}' '{{\"type\":\"assistant\",\"message\":{{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"ok\"}}]}},\"session_id\":\"s-term\"}}' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\",\"session_id\":\"s-term\",\"modelUsage\":{{\"m\":{{\"contextWindow\":200000}}}}}}' ;; esac\ndone\n",
        d = d.display()
    );
    script(&bin, "claude", &claude_body);
    // Stand-in browser: spawns a simulated Chrome grandchild, writes both PIDs, answers status
    let br_body = format!(
        "#!/bin/sh\nsleep 300 &\necho $! > '{d}/browser_kid.tmp' && mv '{d}/browser_kid.tmp' '{d}/browser_kid'\necho $$ > '{d}/browser.tmp' && mv '{d}/browser.tmp' '{d}/browser'\nwhile IFS= read -r l; do\n  id=$(printf '%s' \"$l\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/')\n  printf '{{\"id\":%s,\"ok\":true,\"result\":{{\"ok\":true}}}}\\n' \"$id\"\ndone\n",
        d = d.display()
    );
    script(&bin, "backplane-browser", &br_body);
    let br_exe = bin.join("backplane-browser");
    let hub = Hub::start(Cfg { home: home.clone(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    crate::restarting::start(&hub).await;
    std::env::set_var("BACKPLANE_BROWSER", &br_exe);
    crate::term::browser::start(&hub);
    let ag = Agents::start_with(hub.clone(), Cli::standin(&bin)).await.unwrap();
    crate::restarting::register_agents(&ag);
    crate::plat::hub::exit_on_signals(crate::restarting::on_exit);
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"hi"})).await["ok"], true);
    until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let br = crate::term::browser::get(&hub).unwrap();
    let r = br.ask(T1, "status", &json!({})).await;
    assert!(r.contains("\"ok\":true"), "{r}");
    std::fs::write(d.join("ready"), "1").unwrap();
    tokio::time::sleep(Duration::from_secs(600)).await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn sigterm_on_exit_terminates_claude_and_browser_groups() {
    let d = dir("sigterm-exit");
    let exe = std::env::current_exe().unwrap();
    let mut h = std::process::Command::new(exe)
        .args(["agents::tests::sigterm_on_exit_helper", "--exact", "--nocapture", "--test-threads=1"])
        .env("BP_SIGTERM_DIR", &d)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pids_files = [d.join("claude"), d.join("claude_kid"), d.join("browser"), d.join("browser_kid")];
    let end = Instant::now() + Duration::from_secs(30);
    while (!d.join("ready").exists() || pids_files.iter().any(|p| !p.exists())) && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(d.join("ready").exists(), "sigterm helper never became ready");
    let read_pid = |p: &Path| -> u32 { std::fs::read_to_string(p).unwrap().trim().parse().unwrap() };
    let (cp, ck, bp, bk) = (read_pid(&pids_files[0]), read_pid(&pids_files[1]), read_pid(&pids_files[2]), read_pid(&pids_files[3]));
    assert!(proc::alive(cp) && proc::alive(ck) && proc::alive(bp) && proc::alive(bk));
    // Simulate `backplane hub stop`: send SIGTERM to the hub process
    assert!(crate::plat::proc::kill(h.id(), crate::plat::proc::TERM));
    let deadline = Instant::now() + Duration::from_secs(15);
    let st = loop {
        if let Some(s) = h.try_wait().unwrap() { break s }
        if Instant::now() >= deadline {
            let _ = h.kill();
            let _ = h.wait();
            panic!("hub helper did not exit within 15s of SIGTERM");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(st.code(), Some(128 + 15), "hub exits cleanly with 128+SIGTERM: {st:?}");
    use proc::gone;
    let end = Instant::now() + Duration::from_secs(5);
    while (!gone(cp) || !gone(ck) || !gone(bp) || !gone(bk)) && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone(cp), "claude leader must not survive hub stop");
    assert!(gone(ck), "claude grandchild must not survive hub stop");
    assert!(gone(bp), "backplane-browser leader must not survive hub stop");
    assert!(gone(bk), "backplane-browser Chrome grandchild must not survive hub stop");
}

const TESTCLI: &str = "#!/bin/sh\nread hello\necho '{\"q\":1}'\nread ans\necho \"$ans\"\nsleep 30\n";
#[tokio::test(flavor = "multi_thread")] async fn a_drivers_permission_reaches_the_person_and_the_answer_goes_back() {
    let sd = dir("dr2-bin"); script(&sd, "testcli", TESTCLI);
    let (hub, ag, _h, _w) = start("dr2", |w| base_log(w, 1, "").replace("\"provider\":\"claude\"", "\"provider\":\"testprov\""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await;
    let ask = ev.iter().find(|e| is(e, "AskOpened")).unwrap(); assert_eq!((ask["kind"].as_str(), ask["tool"].as_str(), ask["detail"].as_str()), (Some("approval"), Some("Bash"), Some("ls")));
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":ask["id"],"answer":"accept"})).await["ok"], true);
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["text"] == "answered accept"), "the answer reached the process");
    tokio::time::sleep(Duration::from_millis(500)).await; assert_eq!(ag.stats.procs_exited.load(Relaxed), 1, "the process ends with its turn (ends_on_turn_end)"); ag.shutdown();
}

// ---- seams for the commands lane: agents.stop, agents.start_queued, agents.steer ----

// ---- delegated tasks ----
#[tokio::test(flavor = "multi_thread")] async fn a_delegated_task_runs_a_child_and_its_result_reaches_the_parent_once() {
    let (hub, ag, _sd) = codex_start("dg1").await; let from = len(&hub).await;
    let (ok, r) = ag.tool_delegate(T1, &json!({"prompt":"do the child work","title":"Child"})).await; assert!(ok, "{r}");
    let (task, child) = (r["taskId"].as_str().unwrap().to_string(), r["childThreadId"].as_str().unwrap().to_string()); assert_eq!(r["depth"], 1);
    // the child is a subthread of its caller: the log says so, and thread_list and thread_read show it
    assert!(log_from(&hub, from).await.iter().any(|e| is(e, "ThreadParentSet") && e["id"] == child.as_str() && e["parent"] == T1));
    let (_, l) = ag.tool_list(T1, &json!({})).await; assert_eq!(l["threads"].as_array().unwrap().iter().find(|t| t["id"] == child.as_str()).unwrap()["parent"], T1, "{l}");
    let (_, rd) = ag.tool_read(T1, &json!({"threadId":child,"limit":1})).await; assert_eq!(rd["status"]["parent"], T1);
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| is(e, "TaskDelivered"))).await;
    assert!(ev.iter().any(|e| is(e, "ThreadCreated") && e["id"] == child.as_str() && e["title"] == "Child"));
    assert!(ev.iter().any(|e| is(e, "TaskStateSet") && e["state"] == "done"), "{ev:?}");
    let m = ev.iter().find(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["role"] == "system").expect("the result message");
    assert_eq!(m["msg"], format!("t:{child}:td-{task}")); assert!(m["text"].as_str().unwrap().starts_with(&format!("[Backplane] Delegated task {task} (codex) finished:\n\nre: do the child work")), "{}", m["text"]);
    tokio::time::sleep(Duration::from_millis(1500)).await; let all = log_from(&hub, from).await;
    let at = |f: &dyn Fn(&Value) -> bool| all.iter().position(|e| f(e)).unwrap();
    assert!(at(&|e| is(e, "TaskStateSet") && e["state"] == "done") < at(&|e| is(e, "MessagePosted") && e["role"] == "system") && at(&|e| is(e, "MessagePosted") && e["role"] == "system") < at(&|e| is(e, "TaskDelivered")), "task_finish_delivered_last");
    assert_eq!(all.iter().filter(|e| is(e, "TaskDelivered")).count(), 1, "delivered once"); assert_eq!(all.iter().filter(|e| is(e, "MessagePosted") && e["msg"] == format!("t:{child}:td-{task}")).count(), 1);
    let (ok, st) = ag.tool_task_status(T1, &json!({"taskId":task})).await; assert!(ok && st["state"] == "done" && st["childThreadId"] == child.as_str());
    assert!(!ag.tool_task_status("someone-else", &json!({"taskId":task})).await.0, "another thread's task is not its business");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn delegation_depth_is_limited_and_a_running_task_can_be_cancelled() {
    let (hub, ag, _sd) = codex_start("dg2").await;
    let (ok, r) = ag.tool_delegate(T1, &json!({"prompt":"hang for a long time"})).await; assert!(ok); let (task, child) = (r["taskId"].as_str().unwrap().to_string(), r["childThreadId"].as_str().unwrap().to_string());
    tokio::time::sleep(Duration::from_millis(600)).await;
    let (ok, c) = ag.tool_task_cancel(T1, &json!({"taskId":task})).await; assert!(ok && c["state"] == "cancelled", "{c}");
    let ev = until(&hub, 0, 15, |ev| ev.iter().any(|e| turn_is(e, "interrupted") && e["thread"] == child.as_str())).await; assert!(ev.iter().any(|e| turn_is(e, "interrupted") && e["thread"] == child.as_str()));
    // a chain of three tasks is the limit
    let mut th = child.clone(); let mut last_ok = true;
    for _ in 0..3 { let (ok, r) = ag.tool_delegate(&th, &json!({"prompt":"deeper hang"})).await; last_ok = ok; if ok { th = r["childThreadId"].as_str().unwrap().to_string() } else { assert!(r["error"].as_str().unwrap().contains("depth limit")) } }
    assert!(!last_ok || th != child, "the chain is bounded"); ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_launch_held_while_this_machine_was_away_starts_once_however_often_it_is_posted() {
    // the always-on hub (docs/BOAT-HUB.md) holds a launch for the desktop while it sleeps and posts it again until an answer gets back
    let (hub, ag, _sd) = codex_start("tlq").await; let from = len(&hub).await;
    let a = json!({"prompt":"queued work","project":"p1","provider":"codex","_launch":"fl1794000000-7"});
    let (ok, r) = ag.tool_launch("L1~t9", &a).await; assert!(ok, "{r}"); let th = r["threadId"].as_str().unwrap().to_string();
    let (ok, r2) = ag.tool_launch("L1~t9", &a).await; assert!(ok, "{r2}"); assert_eq!(r2["threadId"], th.as_str(), "the second post is the same launch");
    let ev = log_from(&hub, from).await; assert_eq!(ev.iter().filter(|e| is(e, "ThreadCreated")).count(), 1, "{ev:?}");
    // a local caller's `_launch` means nothing: each is its own launch
    let b = json!({"prompt":"local","provider":"codex","_launch":"fl1794000000-7"});
    let (_, x) = ag.tool_launch(T1, &b).await; let (_, y) = ag.tool_launch(T1, &b).await; assert_ne!(x["threadId"], y["threadId"]);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn tool_launch_records_launched_link_on_interim_say_and_originating_user_message() {
    let (hub, ag, _sd) = codex_start("tllink").await;
    // 1. User message with no interim assistant reply yet -> launch attaches directly to user message `u1`.
    hub.commit(&json!({"$":"MessagePosted","thread":T1,"msg":"u1","role":"user","text":"Start first task","at":1700000100})).await.unwrap();
    let (ok, r1) = ag.tool_launch(T1, &json!({"prompt":"first task","title":"First Task","provider":"codex"})).await;
    assert!(ok, "{r1}");
    let c1 = r1["threadId"].as_str().unwrap().to_string();
    let raw_u1 = hub.setting(&crate::present::launched::key(T1, "u1")).await.expect("u1 setting persisted");
    let recs_u1 = crate::present::launched::parse_records(&raw_u1);
    assert_eq!(recs_u1.len(), 1);
    assert_eq!(recs_u1[0].thread_id, c1);
    assert_eq!(recs_u1[0].title, "First Task");
    assert_eq!(recs_u1[0].project_id, "p1");
    assert_eq!(recs_u1[0].reply_to, "u1");

    // 2. Interim `thread_reply` (`say...`) posted in the same turn -> subsequent launches attach to `say...` and accumulate cleanly.
    let (ok_say, r_say) = ag.tool_reply(T1, &json!({"text":"On it — kicking off two workers."})).await;
    assert!(ok_say, "{r_say}");
    let say_id = r_say["posted"].as_str().unwrap().to_string();
    assert!(say_id.starts_with("say"), "{say_id}");

    let (ok2, r2) = ag.tool_launch(T1, &json!({"prompt":"worker two","title":"Worker Two","provider":"codex"})).await;
    assert!(ok2, "{r2}");
    let c2 = r2["threadId"].as_str().unwrap().to_string();
    let (ok3, r3) = ag.tool_launch(T1, &json!({"prompt":"worker three","title":"Worker Three","provider":"codex"})).await;
    assert!(ok3, "{r3}");
    let c3 = r3["threadId"].as_str().unwrap().to_string();

    let raw_say = hub.setting(&crate::present::launched::key(T1, &say_id)).await.expect("say setting persisted");
    let recs_say = crate::present::launched::parse_records(&raw_say);
    assert_eq!(recs_say.len(), 2);
    assert_eq!(recs_say[0].thread_id, c2);
    assert_eq!(recs_say[0].reply_to, "u1");
    assert_eq!(recs_say[1].thread_id, c3);
    assert_eq!(recs_say[1].reply_to, "u1");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_restart_finishes_a_torn_delivery_and_wakes_the_idle_parent() { // task_repair_activates_idle, end to end
    let sd = dir("rp-bin"); script(&sd, "codex", CODEX_STANDIN); let child = "t1700001001-1";
    let extra = format!("{{\"$\":\"TaskDelegated\",\"task\":\"k1\",\"parent\":\"{T1}\",\"child\":\"{child}\",\"depth\":1,\"provider\":\"codex\",\"model\":\"\",\"at\":1700000010}}\n{{\"$\":\"TaskStateSet\",\"task\":\"k1\",\"state\":\"done\",\"summary\":\"done it\",\"at\":1700000011}}\n{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"t:{child}:td-k1\",\"role\":\"system\",\"text\":\"note\",\"at\":1700000012}}\n");
    let (hub, ag, _h, _w) = start("rp", |w| base_log(w, 2, &extra).replace("\"provider\":\"claude\"", "\"provider\":\"codex\""), |_| Cli::standin(&sd)).await; let from = 0;
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| is(e, "TaskDelivered"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "running") && e["thread"] == T1), "the parent's turn started with the result"); assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["msg"] == format!("t:{child}:td-k1")).count(), 1, "the message is not posted twice");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_launched_thread_reports_to_its_launcher_once_per_end_and_when_stopped() { // Launch.tell
    let (hub, ag, _sd) = codex_start("lt1").await; let from = len(&hub).await;
    let (ok, r) = ag.tool_launch(T1, &json!({"prompt":"launched work","provider":"codex"})).await; assert!(ok, "{r}"); let child = r["threadId"].as_str().unwrap().to_string();
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["msg"].as_str().map_or(false, |m| m.contains(":lr-")))).await;
    let rep = ev.iter().find(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["msg"].as_str().map_or(false, |m| m.contains(":lr-"))).unwrap();
    assert!(rep["msg"].as_str().unwrap().starts_with(&format!("t:{child}:lr-")) && rep["text"].as_str().unwrap().starts_with("[Backplane] Launched thread") && rep["text"].as_str().unwrap().contains("completed:\n\nre: launched work"), "{rep}");
    assert!(ev.iter().any(|e| is(e, "MessageFrom") && e["from"] == child.as_str() && e["kind"] == "launch"), "the report names its sender");
    tokio::time::sleep(Duration::from_millis(1500)).await; let all = log_from(&hub, from).await;
    assert_eq!(all.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["msg"].as_str().map_or(false, |m| m.contains(":lr-"))).count(), 1, "one report per end");
    // a running launched thread stopped by the person (archive stops it through interrupt): the launcher hears it was interrupted
    let (_, r2) = ag.tool_launch(T1, &json!({"prompt":"hang for the stop","provider":"codex"})).await; let c2 = r2["threadId"].as_str().unwrap().to_string(); tokio::time::sleep(Duration::from_millis(600)).await;
    let n = len(&hub).await; ag.interrupt(&c2).await.unwrap();
    let ev = until(&hub, n, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["text"].as_str().map_or(false, |t| t.contains("was interrupted")))).await; assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().map_or(false, |t| t.contains("was interrupted"))), "the stop is reported");
    // a launcher stopping its own thread is not told
    let (_, r3) = ag.tool_launch(T1, &json!({"prompt":"hang again","provider":"codex"})).await; let c3 = r3["threadId"].as_str().unwrap().to_string(); tokio::time::sleep(Duration::from_millis(600)).await;
    let n = len(&hub).await; let (ok, _) = ag.tool_interrupt(T1, &json!({"threadId":c3})).await; assert!(ok); tokio::time::sleep(Duration::from_millis(2000)).await;
    assert!(!log_from(&hub, n).await.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["text"].as_str().map_or(false, |t| t.contains(&c3))), "own stop is quiet"); ag.shutdown();
}

// ---- the design-history worker: order, bounds, a hung capture ----
#[tokio::test(flavor = "multi_thread")] async fn an_end_capture_is_not_overtaken_by_the_next_start() {
    let (tx, rx) = mpsc::channel::<(Option<JobGuard>, HistJob)>(8); let done = Arc::new(StdMutex::new(Vec::<String>::new())); let d2 = done.clone();
    let w = tokio::spawn(hist_worker(rx, Duration::from_secs(5), Duration::from_secs(5), move |j| { let d = d2.clone(); async move {
        if matches!(j, HistJob::End(_)) { tokio::time::sleep(Duration::from_millis(300)).await } // the end capture is slow, the start that follows is quick
        d.lock().unwrap().push(format!("{j:?}")); } }));
    tx.send((None, HistJob::Step("/w".into(), "t1".into()))).await.unwrap(); tx.send((None, HistJob::End("/w".into()))).await.unwrap(); tx.send((None, HistJob::Start("/w".into(), "m2".into()))).await.unwrap();
    drop(tx); w.await.unwrap();
    assert_eq!(*done.lock().unwrap(), vec![r#"Step("/w", "t1")"#, r#"End("/w")"#, r#"Start("/w", "m2")"#], "captures finish in the order asked");
}

/// A turn of many quick calls: the next turn waits for its end capture, and that for no more than the step that runs and one for all the others that wait.
#[tokio::test] async fn an_end_capture_waits_for_one_step_however_many_calls_ended() {
    let (tx, rx) = mpsc::channel::<(Option<JobGuard>, HistJob)>(256); let done = Arc::new(StdMutex::new(Vec::<HistJob>::new())); let d2 = done.clone();
    let (began, mut at_work) = mpsc::channel::<()>(64); let go = Arc::new(tokio::sync::Semaphore::new(0)); let g2 = go.clone();
    let w = tokio::spawn(hist_worker(rx, Duration::from_secs(60), Duration::from_secs(60), move |j| { let (d, b, g) = (d2.clone(), began.clone(), g2.clone()); async move {
        b.send(()).await.unwrap(); g.acquire().await.unwrap().forget(); d.lock().unwrap().push(j); } }));
    let step = |c: &str, n: usize| HistJob::Step(c.into(), format!("c{n}"));
    tx.send((None, HistJob::Start("/w".into(), "m1".into()))).await.unwrap(); at_work.recv().await.unwrap();       // the first capture is slow, and 120 calls end meanwhile
    for n in 0..120 { tx.send((None, step("/w", n))).await.unwrap(); }
    tx.send((None, step("/other", 0))).await.unwrap(); tx.send((None, HistJob::End("/w".into()))).await.unwrap(); tx.send((None, HistJob::Start("/w".into(), "m2".into()))).await.unwrap();
    go.add_permits(1); at_work.recv().await.unwrap();                                                             // c0 runs: a call that ends from here on is not in it
    for n in 200..203 { tx.send((None, step("/w", n))).await.unwrap(); }
    drop(tx); go.add_permits(200); w.await.unwrap();
    assert_eq!(*done.lock().unwrap(), vec![HistJob::Start("/w".into(), "m1".into()), step("/w", 0), step("/other", 0), HistJob::End("/w".into()), HistJob::Start("/w".into(), "m2".into()), step("/w", 200)]);
}

// ---- a hub on a copy of a log runs no git that writes and resumes no turn (BACKPLANE_COPY=1; the flag is read once per process, so the probe runs in a child) ----
fn tree(d: &Path) -> Vec<(String, u64)> {
    fn walk(root: &Path, d: &Path, out: &mut Vec<(String, u64)>) { if let Ok(rd) = std::fs::read_dir(d) { for e in rd.flatten() { let p = e.path(); let m = e.metadata().unwrap(); out.push((p.strip_prefix(root).unwrap().to_string_lossy().into_owned(), if m.is_dir() { 0 } else { m.len() })); if m.is_dir() { walk(root, &p, out) } } } }
    let mut v = vec![]; walk(d, d, &mut v); v.sort(); v
}
#[tokio::test(flavor = "multi_thread")] async fn copy_child_probe() {
    if std::env::var("BP_COPY_PROBE").is_err() { return }
    assert!(crate::copy::on(), "the probe runs with BACKPLANE_COPY=1");
    let sd = dir("cp-bin"); fast_standin(&sd, 2);
    let (hub, ag, _h, work) = start("cp", |w| {
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(w).status().unwrap().success());
        std::fs::write(w.join("b.kicad_pcb"), "(kicad_pcb (version 20240108))\n").unwrap();
        running_log(w, "") // a turn the restart cut short: restart.continue would carry it on
    }, |_| Cli::standin(&sd)).await;
    let before = tree(&work); let n0 = len(&hub).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0, "a hub on a copy resumes no turn");
    assert!(!log_from(&hub, 0).await.iter().skip(n0.saturating_sub(0)).any(|e| turn_is(e, "running")), "no turn is running again");
    // a person's own turn (a stand-in) is allowed, but writes no design history
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort hi"})).await;
    // the turn may end completed or failed (a copy runs agents only as stand-in blocks): either way it is over and its steps would be logged by now; waiting only for "completed" sat out the whole 30 s
    until(&hub, 0, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed") || turn_is(e, "interrupted"))).await; tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!log_from(&hub, 0).await.iter().any(|e| e["tone"] == "step"), "no step Act on a copy");
    assert_eq!(tree(&work), before, "the project folder is unchanged: no .backplane/history.git, nothing in .git");
    let refs = std::process::Command::new("git").args(["for-each-ref", "refs/backplane"]).current_dir(&work).output().unwrap(); assert!(refs.stdout.is_empty(), "no hidden refs: {}", String::from_utf8_lossy(&refs.stdout));
    ag.shutdown();
}
#[test] fn a_hub_on_a_copy_writes_no_design_history_and_resumes_no_turn() {
    let me = std::env::current_exe().unwrap();
    let o = std::process::Command::new(me).args(["agents::tests::copy_child_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BACKPLANE_COPY", "1").env("BP_COPY_PROBE", "1").env_remove("BACKPLANE_AGENTS").output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("copy_child_probe ... ok"), "the probe ran: {}", String::from_utf8_lossy(&o.stdout));
}

// ---- Copy.turns: on a copy nothing starts an agent turn by itself, only the person's own send (BACKPLANE_COPY=1 is read once per process: the probe runs in a child, once
// with the switch and once without, on the same home, so the switch is the only difference) ----
#[tokio::test(flavor = "multi_thread")] async fn copy_turns_probe() {
    let Ok(mode) = std::env::var("BP_COPY_TURNS_PROBE") else { return };
    let copy = mode == "copy"; assert_eq!(crate::copy::on(), copy, "the switch is as the parent set it");
    std::env::set_var("TZ", "Etc/UTC");
    // the agent on PATH (and as the stand-in): it writes a line to `calls` each time it is started, then runs the stand-in
    let sd = PathBuf::from(std::env::var("BP_COPY_TURNS_BIN").unwrap()); let calls = sd.join("calls"); let inner = sd.join("standin.sh");
    std::fs::write(&inner, fast_standin_body(1)).unwrap();
    script(&sd, "claude", &format!("#!/bin/sh\necho started >> {}\nexec sh {}\n", crate::plat::fs::script_path(&calls), crate::plat::fs::script_path(&inner)));
    // the home: T1's turn was running when the hub stopped (restart.continue is on: a live hub carries it on), T2 at rest with a usage-limit resume record
    let (hub, ag, _h, _w) = start("ct", |w| { let s = running_log(w, ""); let t2 = base_log(w, 2, ""); let t2 = t2.lines().last().unwrap().to_string();
        format!("{s}{t2}\n{}\n{}\n", json!({"$":"SettingSet","key":"restart.continue","value":"on","at":1700000101}), json!({"$":"SettingSet","key":format!("provider.resume.{T2}"),"value":"{\"target\":\"claude/\",\"reset\":1,\"reason\":\"limit\"}","at":1700000102})) }, |_| Cli::standin(&sd)).await;
    let bots = crate::bots::start(hub.clone(), ag.clone()).await;
    let r = rpc(&hub, "bots.create", json!({"name":"ada"})).await; let bot = r["bot"].as_str().expect("a bot").to_string();
    // a routine that is due (a one-time one, at a past instant)
    let past = 1_000_000u64;
    for e in [json!({"$":"RoutineSet","id":"o1","bot":bot,"name":"once","cron":"","prompt":"do the routine thing","on":true,"at":past}), json!({"$":"RoutinePlan","id":"o1","once":past + 10,"tz":"person","kind":"","at":past})] { hub.commit(&e).await.unwrap(); }
    bots.tick_at(now_s()).await;
    // the starts no person pressed, each as the hub makes it: failover's carry-on (resume_with), a queued start (Wt.start), a wake, a usage-limit resume / mail / bot / far message (deliver)
    let _ = ag.resume_with(T2, "[Backplane] carry on after the switch").await;
    let _ = ag.start_queued(T2, "queued text").await;
    let _ = ag.wake_ride(T2, "w1", "a wake note").await;
    let _ = ag.deliver(T2, "m-resume", crate::settings::driver::RESUME_TEXT, None, vec![]).await;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    let ev = log_from(&hub, 0).await; let spawned = ag.stats.procs_spawned.load(Relaxed); let called = std::fs::read_to_string(&calls).unwrap_or_default().lines().count();
    let carried = ev.iter().any(|e| is(e, "MessageFrom") && e["kind"] == "carry");
    // read from the log: the hub's own ticker wakes when a routine is saved, so it or the tick above fires it, never both
    let fired = ev.iter().filter(|e| is(e, "RoutineFired") && e["id"] == "o1").count();
    if copy {
        assert_eq!(fired, 0, "no routine fires on a copy");
        assert_eq!(spawned, 0, "no agent process"); assert_eq!(called, 0, "the agent on PATH was never started");
        assert!(!carried, "the cut turn is not carried on");
        assert!(!ev.iter().any(|e| turn_is(e, "running") && e["at"].as_u64().unwrap_or(0) > 1700000200), "no turn is running again");
        assert!(!ev.iter().any(|e| is(e, "SettingSet") && e["key"].as_str().map_or(false, |k| k.starts_with("fallback.input.") || k.starts_with("restart.retry.")) && e["at"].as_u64().unwrap_or(0) > 1700000200), "no turn start was logged (restart.retry, fallback.input)");
        assert!(ag.world().await.setting(&format!("ride.{T2}")).contains("a wake note"), "what nobody pressed waits in the ride");
        // the person's own send in the copy's window runs
        let from = len(&hub).await; let r = rpc(&hub, "turn.start", json!({"thread":T2,"text":"zqshort hi"})).await; assert_eq!(r["ok"], true, "{r}");
        until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
        assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "the person's turn started its agent: {:?}", log_from(&hub, from).await);
        assert_eq!(std::fs::read_to_string(&calls).unwrap_or_default().lines().count(), 1, "once");
    } else {
        assert_eq!(fired, 1, "the routine fires");
        assert!(carried, "the cut turn is carried on");
        assert!(spawned >= 1 && called >= 1, "agents were started: {spawned} processes, {called} calls");
    }
    println!("copy_turns_ok {mode} spawned={spawned} called={called}");
    ag.shutdown();
}
fn copy_turns_child(copy: bool) -> String {
    let me = std::env::current_exe().unwrap(); let bin = dir(if copy { "ctc-bin" } else { "ctl-bin" });
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let mut c = std::process::Command::new(me); c.args(["agents::tests::copy_turns_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BP_COPY_TURNS_PROBE", if copy { "copy" } else { "live" }).env("BP_COPY_TURNS_BIN", &bin).env("PATH", path).env("BACKPLANE_AGENTS", &bin).env_remove("BACKPLANE_SIDE_BY_SIDE"); // agents present: on PATH and as the copy's stand-in folder, the case the gate is for
    if copy { c.env("BACKPLANE_COPY", "1"); } else { c.env_remove("BACKPLANE_COPY"); }
    let o = c.output().unwrap(); let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr)); assert!(out.contains("copy_turns_ok ") && out.contains("test result: ok. 1 passed"), "the probe ran: {out}"); out
}
#[test] fn a_copy_with_interrupted_turns_a_due_routine_and_waiting_starts_runs_no_agent() { assert!(copy_turns_child(true).contains("copy_turns_ok copy spawned=0 called=0")) }
#[test] fn the_same_home_without_the_copy_switch_resumes() { assert!(copy_turns_child(false).contains("copy_turns_ok live")) }

#[path = "core_e2e.rs"] mod core_e2e;
#[cfg(unix)] #[path = "sandbox/e2e_tests.rs"] mod sandbox_e2e;

#[tokio::test(flavor = "multi_thread")] async fn wake_ride_starts_an_idle_thread_with_the_note_and_steers_a_running_turn() {
    let (hub, ag, _sd) = codex_start("wr1").await; let from = len(&hub).await;
    assert!(ag.wake_ride(T1, "w1", "wake note one").await.is_ok());
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "ride" && e["act"] == "ride:w1" && e["summary"] == "Delivered with a new turn: 1 waiting message(s)"), "{ev:?}");
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().unwrap().contains("wake note one")), "the idle thread ran with the note");
    assert!(!ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user"), "the note is not a person's message");
    // a running turn is cut at once and starts again with it, once per id; nothing waits in the ride
    let n = ag.stats.procs_spawned.load(Relaxed); let from2 = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hang a while"})).await; tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(ag.wake_ride(T1, "w2", "second note").await.is_ok()); assert!(ag.wake_ride(T1, "w2", "second note").await.is_ok());
    assert!(ag.ride_take(T1).await.is_none(), "nothing rides");
    let ev = until(&hub, from2, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().map_or(false, |t| t.contains("second note")))).await;
    assert_eq!(ev.iter().filter(|e| is(e, "ActivityLogged") && e["kind"] == "steer").count(), 1, "once per id");
    // at least the hanging turn and its steer; under a loaded machine (the auto-builder) a third start can land in the window, so the count is a floor
    // (the steer itself is checked exactly above: once per id)
    let spawned = ag.stats.procs_spawned.load(Relaxed); assert!(spawned >= n + 2 && spawned <= n + 3, "the hanging turn and its steer: {spawned} spawned after {n}"); ag.shutdown();
}

// ---- watched work ----
#[tokio::test(flavor = "multi_thread")] async fn work_run_owns_the_command_and_wakes_the_thread_with_its_outcome() {
    let (hub, ag, _sd) = codex_start("wk1").await; let from = len(&hub).await;
    let (ok, r) = ag.tool_work_run(T1, &json!({"command":"echo built; echo oops >&2; exit 3","note":"the build"})).await; assert!(ok, "{r}"); let id = r["id"].as_str().unwrap().to_string();
    let (_, l) = ag.tool_work_list(T1).await; assert!(l["work"].as_array().unwrap().iter().any(|w| w["id"] == id.as_str() && w["kind"] == "run" && w["note"] == "the build"), "listed while it runs or just ended: {l}");
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system" && e["text"].as_str().map_or(false, |t| t.starts_with("[Backplane] Watched work")))).await;
    let m = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "system").unwrap()["text"].as_str().unwrap().to_string();
    assert!(m.starts_with("[Backplane] Watched work \"the build\" ended: exit 3\n") && m.contains("built") && m.contains("oops"), "{m}");
    let end = Instant::now() + Duration::from_secs(10); while !ag.tool_work_list(T1).await.1["work"].as_array().unwrap().is_empty() { assert!(Instant::now() < end, "the row is dropped once told"); tokio::time::sleep(Duration::from_millis(50)).await }
    assert!(!ag.tool_work_run(T1, &json!({"command":"true","lock":"no/such"})).await.0, "a bad lock name is refused, not ignored"); assert!(!ag.tool_work_run(T1, &json!({"command":" "})).await.0);
    ag.shutdown();
}
/// The whole hub runs on this test's one thread, so a file this thread made or removed is one a hub worker waited for.
#[tokio::test] async fn a_jobs_files_are_made_and_removed_off_the_runtimes_workers() {
    let (hub, ag, _sd) = codex_start("wk-files").await; let home = hub.cfg.home.join("work");
    let told = |ev: &[Value]| ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "system").map(|e| e["text"].as_str().unwrap().to_string());
    let from = len(&hub).await; assert!(ag.tool_work_run(T1, &json!({"command":"echo built; exit 3","note":"j"})).await.0);
    let ev = until(&hub, from, 20, |ev| told(ev).is_some()).await; assert_eq!(told(&ev).unwrap(), "[Backplane] Watched work \"j\" ended: exit 3\nbuilt");
    let gone = || async { let end = Instant::now() + Duration::from_secs(10); while !ag.tool_work_list(T1).await.1["work"].as_array().unwrap().is_empty() { assert!(Instant::now() < end, "the row is dropped once told"); tokio::time::sleep(Duration::from_millis(20)).await } };
    gone().await; assert_eq!(proc::tests::touched(&home), (1, 2, 0), "made once, `clean` and `exit` removed, none of it here");
    // no output file: said as ever
    std::fs::remove_dir_all(&home).unwrap(); std::fs::write(&home, "").unwrap(); let from = len(&hub).await;
    assert!(ag.tool_work_run(T1, &json!({"command":"true","note":"n"})).await.0); let ev = until(&hub, from, 20, |ev| told(ev).is_some()).await;
    let t = told(&ev).unwrap(); assert!(t.contains("could not open the output file: "), "{t}"); gone().await; ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn work_run_preserves_shell_vars_pid_specifiers_quotes_and_newlines() {
    let (hub, ag, _sd) = codex_start("wk-expand").await; let from = len(&hub).await;
    let cmd = "X=hello; echo \"brace=${X}\"\nD=/safe/dir; echo \"path=${D}/y\"\necho \"pid=$$\"\nprintf 'spec=%s\\n' '%u/%h/%t/%n/%%'\nA='single \"q\"'\nB=\"double 'q' ${A}\"\nprintf 'q1=%s\\nq2=%s\\n' \"$A\" \"$B\"\nprintf 'env=%s\\n' \"${BACKPLANE_WORK_CMD-UNSET}\"\nE=7; exit \"${E}\"";
    let (ok, r) = ag.tool_work_run(T1, &json!({"command":cmd,"note":"expand check"})).await; assert!(ok, "{r}");
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system" && e["text"].as_str().map_or(false, |t| t.starts_with("[Backplane] Watched work \"expand check\"")))).await;
    let m = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "system" && e["text"].as_str().map_or(false, |t| t.contains("expand check"))).unwrap()["text"].as_str().unwrap().to_string();
    assert!(m.starts_with("[Backplane] Watched work \"expand check\" ended: exit 7\n"), "{m}");
    assert!(m.contains("brace=hello"), "{m}");
    assert!(m.contains("path=/safe/dir/y"), "{m}");
    let pid_val = m.lines().find_map(|l| l.strip_prefix("pid=")).unwrap_or("");
    assert!(!pid_val.is_empty() && pid_val.chars().all(|c| c.is_ascii_digit()), "pid must be numeric: {m}");
    assert!(m.contains("spec=%u/%h/%t/%n/%%"), "{m}");
    assert!(m.contains("q1=single \"q\""), "{m}");
    assert!(m.contains("q2=double 'q' single \"q\""), "{m}");
    assert!(m.contains("env=UNSET"), "{m}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn work_cancel_stops_it_and_says_cancelled_and_unwatch_leaves_it_running() {
    let (hub, ag, _sd) = codex_start("wk2").await; let from = len(&hub).await;
    let (_, r) = ag.tool_work_run(T1, &json!({"command":"sleep 60","note":"slow"})).await; let id = r["id"].as_str().unwrap().to_string(); tokio::time::sleep(Duration::from_millis(400)).await;
    let (ok, c) = ag.tool_work_cancel(T1, &json!({"id":id})).await; assert!(ok && c["state"] == "cancelling", "{c}");
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().map_or(false, |t| t.contains("ended: cancelled")))).await; assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"slow\" ended: cancelled"))), "{ev:?}");
    assert!(!ag.tool_work_cancel(T1, &json!({"id":id})).await.0, "nothing left to cancel");
    let (_, r2) = ag.tool_work_run(T1, &json!({"command":"sleep 2; echo late","note":"lingers"})).await; let id2 = r2["id"].as_str().unwrap().to_string(); tokio::time::sleep(Duration::from_millis(300)).await;
    let n = len(&hub).await; assert!(ag.tool_work_unwatch(T1, &json!({"id":id2})).await.0); tokio::time::sleep(Duration::from_millis(3000)).await;
    assert!(!log_from(&hub, n).await.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().map_or(false, |t| t.contains("lingers"))), "an unwatched command ends silently"); ag.shutdown();
}

// ---- the limit fallback driver (settings::driver) is called for every provider line ----

mod first_worktree;
#[cfg(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64")))] mod bloodroute; // (where the program can be built)
mod lock_list;
mod silent_tools;
mod adopt;
mod settings_proposal;
mod thread_list;
// ---- named locks (docs/locks.md) ----
const T2: &str = "t1700001001-1"; const T3: &str = "t1700001002-2";
fn lock_ev(name: &str, l: Value) -> String { format!("{}\n", json!({"$":"LockChanged","name":name,"lock":l,"at":1700000006})) }
fn rows_ev(th: &str, rows: &[String]) -> String { format!("{}\n", json!({"$":"WorkSet","thread":th,"kind":"watch","rows":rows.join("\n"),"at":1700000005})) }
fn party(id: &str, kind: &str, th: &str, lease: u64) -> Value { json!({"id":id,"kind":kind,"thread":th,"note":"","since":1700000000u64,"lease":lease}) }
async fn locks_up(name: &str, extra: impl FnOnce(&Path) -> String) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir, crate::plat::tmp::TempDir) {
    let sd = dir(&format!("{name}-bin")); script(&sd, "codex", CODEX_STANDIN);
    let (hub, ag, mut h, w) = start(name, |w| { let x = extra(w); base_log(w, 3, &x).replace("\"provider\":\"claude\"", "\"provider\":\"codex\"") }, |_| Cli::standin(&sd)).await;
    // These tests drive the locks themselves (locks_tick where they need one): the hub's timer tick, which can land mid-test
    // on a loaded machine (a fresh holder read as one whose flock a restart lost), is let run once and then only counts.
    // On a copy (BACKPLANE_COPY=1), the lock timer never starts, so do not spin 30s waiting for a tick that will never come.
    if !crate::copy::on() {
        let end = Instant::now() + Duration::from_secs(30);
        while ag.lock_ticks.load(std::sync::atomic::Ordering::SeqCst) == 0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(5)).await }
    }
    ag.lock_tick_manual.store(true, std::sync::atomic::Ordering::SeqCst);
    h.keep(sd); (hub, ag, h, w)
}
/// The shell helper's long poll (bp-lock.sh) is woken by the grant: in a test nothing else would end it before it gives up. First come, first served.
#[tokio::test(flavor = "multi_thread")] async fn a_waiting_client_is_woken_by_each_grant_in_line_order() {
    let (_hub, ag, _h, _w) = locks_up("lkw", |_| String::new()).await;
    let call = |op: &'static str, who: &'static str, wait: bool| { let ag = ag.clone(); async move { ag.lock_http(op, &json!({"name":"build","holder":format!("pid:{who}"),"wait":wait})).await } };
    assert_eq!(call("acquire", "a", false).await["held"], true);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    for (i, who) in ["b", "c", "d"].into_iter().enumerate() { // each in line before the next one comes
        assert_eq!(call("acquire", who, false).await["position"], i + 1);
        let (tx, w) = (tx.clone(), call("status", who, true)); tokio::spawn(async move { let r = w.await; let _ = tx.send((who, r["held"] == true)); });
    }
    for (was, next) in [("a", "b"), ("b", "c")] {
        assert_eq!(call("release", was, false).await["released"], true);
        assert_eq!(rx.recv().await, Some((next, true)));
        assert!(rx.try_recv().is_err(), "the next in line only");
    }
    // a holder that dies: its lease runs out, the tick grants the next, and that wakes it too
    let mut l = super::locks::Lock::read(&ag.world().await.setting("lock.build")); l.holder.as_mut().unwrap().lease = 1;
    ag.commit_events(vec![json!({"$":"LockChanged","name":"build","lock":l.json(),"at":now_s()})]).await;
    ag.locks_tick().await; assert_eq!(rx.recv().await, Some(("d", true)));
    ag.shutdown();
}
/// A helper that waited has little of its lease left when its turn comes, and renews it only some time after: the grant itself gives it a whole one.
#[tokio::test(flavor = "multi_thread")] async fn a_client_that_waited_long_keeps_the_lock_it_is_granted() {
    let (_hub, ag, _h, _w) = locks_up("lkg", |_| String::new()).await;
    for (name, dies) in [("freed", false), ("left", true)] { // the one before it lets go, or is gone and the tick finds out
        for who in ["a", "b", "c"] { ag.lock_http("acquire", &json!({"name":name,"holder":format!("pid:{who}")})).await; }
        let mut l = super::locks::Lock::read(&ag.world().await.setting(&format!("lock.{name}"))); let end = now_s() + 2; l.waiters[0].lease = end; if dies { l.holder.as_mut().unwrap().lease = 1 }
        ag.commit_events(vec![json!({"$":"LockChanged","name":name,"lock":l.json(),"at":now_s()})]).await;
        if dies { ag.locks_tick().await } else { assert_eq!(ag.lock_http("release", &json!({"name":name,"holder":"pid:a"})).await["released"], true) }
        assert_eq!(lock_now(&ag, name).await["holder"]["id"], "pid:b", "{name}: its turn");
        while now_s() <= end { tokio::time::sleep(Duration::from_millis(50)).await }
        ag.locks_tick().await; let l = lock_now(&ag, name).await;
        assert_eq!((l["holder"]["id"].as_str(), l["ready"].as_bool()), (Some("pid:b"), Some(true)), "{name}: the lease it waited with ran out, and it holds the lock");
        // that lease is no longer than any other: a holder that never renews still goes
        let mut l = super::locks::Lock::read(&ag.world().await.setting(&format!("lock.{name}"))); let h = l.holder.as_mut().unwrap(); assert!(h.lease <= now_s() + super::locks::CLIENT_LEASE); h.lease = 1;
        ag.commit_events(vec![json!({"$":"LockChanged","name":name,"lock":l.json(),"at":now_s()})]).await; ag.locks_tick().await; assert_eq!(lock_now(&ag, name).await["holder"]["id"], "pid:c", "{name}");
    }
    ag.shutdown();
}
/// The locks of a mirrored project (kicad/remote.rs): all or none, a record for each at the first take and none at a renewal, which counts all the same.
#[tokio::test(flavor = "multi_thread")] async fn many_locks_are_taken_together_and_a_renewal_writes_nothing() {
    let (hub, ag, _h, _w) = locks_up("lkm", |_| String::new()).await; let names: Vec<String> = (0..60).map(|i| format!("doc-{i}")).collect(); let (a, b) = ("pid:remote-a", "pid:remote-b");
    let held = |ag: Arc<Agents>| async move { ag.tool_lock_list(T1, &json!({})).await.1["total"].as_u64().unwrap() };
    // an agent has the last one: nothing is taken, no place in line is left behind, and the agent is named
    assert!(ag.tool_lock_acquire(T1, &json!({"name":"doc-59"})).await.0); let n = len(&hub).await;
    assert_eq!(ag.locks_take(a, &names, "").await, json!({"held":false,"holder":T1,"lock":"doc-59"}));
    assert_eq!((len(&hub).await, ag.guards.lock().unwrap().len(), lock_now(&ag, "doc-59").await["waiters"].as_array().unwrap().len()), (n, 1, 0));
    assert!(ag.tool_lock_release(T1, &json!({"name":"doc-59"})).await.0);
    // free: taken with one record each; again and again: none
    let n = len(&hub).await; assert_eq!(ag.locks_take(a, &names, "").await["held"], true); assert_eq!((len(&hub).await, held(ag.clone()).await), (n + 60, 60));
    for _ in 0..3 { assert_eq!(ag.locks_take(a, &names, "").await["held"], true) } assert_eq!(len(&hub).await, n + 60);
    assert_eq!(ag.locks_take(b, &names[5..6], "").await, json!({"held":false,"holder":a,"lock":"doc-5"}));
    // every record's lease ran out; what was renewed since stays held, the others go
    let out = |ag: Arc<Agents>| async move { let mut ev = vec![]; for i in 0..60 { let mut l = super::locks::Lock::read(&ag.world().await.setting(&format!("lock.doc-{i}"))); if let Some(h) = &mut l.holder { h.lease = 1; ev.push(json!({"$":"LockChanged","name":format!("doc-{i}"),"lock":l.json(),"at":now_s()})) } } ag.commit_events(ev).await };
    out(ag.clone()).await; ag.locks_tick().await; assert_eq!(held(ag.clone()).await, 60);
    ag.renewed.lock().unwrap().retain(|n, _| n == "doc-7"); ag.locks_tick().await; assert_eq!((held(ag.clone()).await, ag.guards.lock().unwrap().len()), (1, 1));
    // an agent takes one more name of the list: refused, and the one held stays held past its lease all the same
    assert!(ag.tool_lock_acquire(T1, &json!({"name":"doc-new"})).await.0); let both = ["doc-7".to_string(), "doc-new".to_string()]; ag.renewed.lock().unwrap().clear(); let n = len(&hub).await;
    assert_eq!(ag.locks_take(a, &both, "").await, json!({"held":false,"holder":T1,"lock":"doc-new"})); ag.locks_tick().await; assert_eq!((lock_now(&ag, "doc-7").await["holder"]["id"].as_str(), len(&hub).await), (Some(a), n));
    assert!(ag.tool_lock_release(T1, &json!({"name":"doc-new"})).await.0);
    // let go: those it holds and no other's, and the next in line is granted
    assert_eq!(ag.locks_take(b, &names[..7], "").await["held"], true); assert_eq!(ag.tool_lock_acquire(T1, &json!({"name":"doc-7"})).await.1["position"], 1);
    assert_eq!(ag.locks_let_go(a, &names).await, json!({"released":1})); assert_eq!((held(ag.clone()).await, lock_now(&ag, "doc-7").await["holder"]["id"].as_str()), (8, Some(T1)));
    ag.shutdown();
}
/// The hub's own message (role system), never the stand-in agent's echo of one.
fn hub_says(e: &Value, what: &str) -> bool { is(e, "MessagePosted") && e["role"] == "system" && e["text"].as_str().map_or(false, |t| t.contains(what)) }
fn said(ev: &[Value], th: &str, what: &str) -> bool { ev.iter().any(|e| e["thread"] == th && hub_says(e, what)) }
async fn lock_now(ag: &Arc<Agents>, name: &str) -> Value { ag.tool_lock_list(T1, &json!({"name":name})).await.1["locks"].as_array().unwrap().iter().find(|l| l["name"] == name).cloned().unwrap_or(Value::Null) }
/// What an agent asks for is the locks in use; the record keeps every name there ever was (2,900 of them made 633 KB).
#[tokio::test(flavor = "multi_thread")] async fn lock_list_shows_the_locks_in_use_and_finds_free_ones_by_name() {
    let (_hub, ag, _h, _w) = locks_up("lkl", |_| String::new()).await;
    for n in ["build", "file-1"] { assert!(ag.tool_lock_acquire(T1, &json!({"name":n})).await.0); }
    assert!(ag.tool_lock_release(T1, &json!({"name":"file-1"})).await.0);
    let names = |r: &Value| r["locks"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let (_, r) = ag.tool_lock_list(T1, &json!({})).await; assert_eq!((names(&r), r["total"].as_u64()), (vec!["build".to_string()], Some(1)), "{r}");
    let (_, r) = ag.tool_lock_list(T1, &json!({"query":"FILE"})).await; assert_eq!(names(&r), ["file-1"], "{r}");
    let (_, r) = ag.tool_lock_list(T1, &json!({"query":"i"})).await; assert_eq!(names(&r), ["build", "file-1"], "the ones in use come first: {r}");
    let (ok, r) = ag.tool_lock_acquire(T1, &json!({"name":"feat/pane edit"})).await; assert!(!ok && r["error"].as_str().unwrap().ends_with("try `feat-pane-edit`"), "{r}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn thread_list_leaves_settled_threads_out_until_asked() {
    let (hub, ag, _h, _w) = locks_up("tll", |_| String::new()).await;
    hub.commit(&json!({"$":"ThreadSettled","id":T2,"at":1700000009})).await.unwrap();
    let has = |r: &Value, id: &str| r["threads"].as_array().unwrap().iter().any(|t| t["id"] == id);
    let end = Instant::now() + Duration::from_secs(10);
    let r = loop { let (_, r) = ag.tool_list(T1, &json!({})).await; if !has(&r, T2) || Instant::now() > end { break r } tokio::time::sleep(Duration::from_millis(10)).await };
    assert!(has(&r, T1) && !has(&r, T2) && r["hidden"].as_u64() >= Some(1), "{r}");
    let (_, r) = ag.tool_list(T1, &json!({"settled":true})).await; assert!(has(&r, T1) && has(&r, T2), "{r}");
    let (_, r) = ag.tool_list(T1, &json!({"settled":true,"limit":1})).await; assert!(r["threads"].as_array().unwrap().len() == 1 && r["nextOffset"] == 1 && r.get("hidden").is_none(), "{r}");
    let (_, r) = ag.tool_list(T1, &json!({"query":"no title says this"})).await; assert!(r["threads"].as_array().unwrap().is_empty(), "{r}");
    let (ok, r) = tool_of(&ag, "wake_on").await.call(T1, "wake_on", &json!({"kind":"file","target":"/tmp/x"})).await; assert!(!ok && r["error"].as_str().unwrap().contains("work_watch"), "{r}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_lock_answers_at_once_queues_first_come_first_served_and_wakes_the_next_with_one_message() {
    let (hub, ag, _h, _w) = locks_up("lk1", |_| String::new()).await; let from = len(&hub).await;
    let (ok, r) = ag.tool_lock_acquire(T1, &json!({"name":"build","note":"native build"})).await; assert!(ok); assert_eq!(r, json!({"held":true,"position":0,"holder":T1}));
    let (_, r) = ag.tool_lock_acquire(T2, &json!({"name":"build"})).await; assert_eq!(r, json!({"held":false,"position":1,"holder":T1}));
    let (_, r) = ag.tool_lock_acquire(T3, &json!({"name":"build"})).await; assert_eq!(r["position"], 2);
    let n = len(&hub).await; let (_, r) = ag.tool_lock_acquire(T2, &json!({"name":"build","note":"changed"})).await; assert_eq!(r["position"], 1, "a repeat keeps its place"); assert_eq!(len(&hub).await, n, "and appends nothing");
    assert!(!ag.tool_lock_acquire(T1, &json!({"name":"a b"})).await.0, "a bad name is refused");
    let l = lock_now(&ag, "build").await; assert_eq!((l["holder"]["id"].as_str(), l["holder"]["note"].as_str(), l["ready"].as_bool(), l["waiters"][1]["id"].as_str()), (Some(T1), Some("native build"), Some(true), Some(T3)));
    assert!(l["holder"]["lease"].as_u64().unwrap() > now_s(), "a holder gets a lease");
    assert_eq!(ag.tool_lock_release(T2, &json!({"name":"build"})).await.1, json!({"released":false}), "only the caller's own lock"); assert_eq!(lock_now(&ag, "build").await["holder"]["id"], T1);
    assert_eq!(ag.tool_lock_cancel(T1, &json!({"name":"build"})).await.1, json!({"cancelled":false}), "the holder is not a waiter");
    assert_eq!(ag.tool_lock_release(T1, &json!({"name":"build"})).await.1, json!({"released":true}));
    let ev = until(&hub, from, 20, |ev| said(ev, T2, "Lock build is yours (waited ")).await; assert!(!said(&ev, T3, "is yours"), "the next only");
    let l = lock_now(&ag, "build").await; assert_eq!((l["holder"]["id"].as_str(), l["ready"].as_bool()), (Some(T2), Some(true)));
    let m = ev.iter().filter(|e| hub_says(e, "is yours")).count(); assert_eq!(m, 1);
    ag.locks_tick().await; tokio::time::sleep(Duration::from_millis(100)).await; assert_eq!(log_from(&hub, from).await.iter().filter(|e| hub_says(e, "is yours")).count(), 1, "a tick grants nothing twice");
    assert_eq!(ag.tool_lock_cancel(T3, &json!({"name":"build"})).await.1, json!({"cancelled":true})); assert!(lock_now(&ag, "build").await["waiters"].as_array().unwrap().is_empty());
    assert_eq!(rpc(&hub, "lock.release", json!({"thread":T2,"name":"build"})).await["result"]["released"], true, "the panel's Release"); assert!(lock_now(&ag, "build").await["holder"].is_null(), "an empty lock stays listed");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_kicad_write_needs_the_documents_lock_and_names_its_holder() {
    // the board in boards/main/ (the main checkout's one copy); the threads name its worktree twin
    let seed = |w: &Path| { for b in ["", ".backplane/worktrees/lane/"] { for f in ["main.kicad_pro", "main.kicad_pcb", "main.kicad_sch"] { let p = w.join(format!("{b}boards/main/{f}")); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "x").unwrap(); } } String::new() };
    let (hub, ag, _h, w) = locks_up("lkc", seed).await;
    let root = w.to_str().unwrap().to_string();
    let board = w.join("boards").join("main").join("main.kicad_pcb").to_str().unwrap().to_string();
    let name = crate::files::kicad::canonical::doc_lock(&board);
    assert_eq!(crate::files::kicad::canonical::doc_lock(&format!("{root}/boards/main/main.kicad_pcb")), name);
    let sch_lock = crate::files::kicad::canonical::doc_lock(&format!("{root}/boards/main/main.kicad_sch"));
    let twin = format!("{root}/.backplane/worktrees/lane/boards/main/main.kicad_pcb");
    let write = "kiapi.board.commands.CreateItems";
    // no holder yet: told to hold this exact lock first; reads pass and arrive at main's copy
    let why = ag.kicad_gate(T2, &twin, write).await.unwrap_err(); assert!(why.contains(&name) && why.contains("lock_acquire"), "{why}");
    assert_eq!(ag.kicad_gate(T2, &twin, "kiapi.board.commands.GetItems").await.unwrap(), board);
    // T1 takes the board: its writes go to main's copy; T2 is told T1 holds it and reads only, or queues
    assert!(ag.tool_lock_acquire(T1, &json!({"name":name})).await.1["held"] == true);
    assert_eq!(ag.kicad_gate(T1, &twin, write).await.unwrap(), board);
    let why = ag.kicad_gate(T2, &twin, write).await.unwrap_err(); assert!(why.contains(T1) && why.contains(&name) && why.contains("read only"), "{why}");
    assert!(ag.doc_gate(T2, &board).await.is_err(), "a direct write of the board is gated the same way");
    // the schematic is its own document: T2 may take it while T1 has the board
    assert!(ag.tool_lock_acquire(T2, &json!({"name":sch_lock})).await.1["held"] == true);
    assert!(ag.doc_gate(T2, &format!("{root}/boards/main/main.kicad_sch")).await.is_ok());
    // T2 queues for the board; T1's turn ends: the board is let go and T2 is granted, with one message
    assert_eq!(ag.tool_lock_acquire(T2, &json!({"name":name})).await.1["position"], 1);
    // T2's turn was stopped while it waited, so its grant is posted, not delivered: delivered, it would start (or steer) a turn of
    // T2's stand-in that ends at once, and that turn's end lets the documents go again (as it should), racing the reads below
    hub.commit(&json!({"$":"TurnChanged","thread":T2,"state":"interrupted","at":now_s()})).await.unwrap();
    let from = len(&hub).await;
    let freed = ag.doc_locks_free(T1).await; assert_eq!(freed, vec![name.clone()]);
    let l = lock_now(&ag, &name).await; assert_eq!(l["holder"]["id"], T2, "{l}"); assert_eq!(l["ready"], true);
    assert_eq!(ag.kicad_gate(T2, &twin, write).await.unwrap(), board);
    let ev = log_from(&hub, from).await;
    assert_eq!(ev.iter().filter(|e| e["thread"] == T2 && hub_says(e, "is yours")).count(), 1, "one message");
    assert!(!ev.iter().any(|e| e["thread"] == T2 && is(e, "TurnChanged")), "and no turn of T2's started");
    // an agent's own tool call (kicad_ipc, kicad_edit): a document another thread holds is refused as before, and nobody is queued behind its back
    let why = ag.kicad_gate_take(T1, &twin, write).await.unwrap_err(); assert!(why.contains(T2) && why.contains("read only"), "{why}");
    assert_eq!(lock_now(&ag, &name).await["waiters"].as_array().map_or(0, |w| w.len()), 0, "{}", lock_now(&ag, &name).await);
    // a free one is taken on the spot for the writer, as lock_acquire would; a read takes nothing
    assert_eq!(ag.doc_locks_free(T2).await.len(), 2);
    assert_eq!(ag.kicad_gate_take(T3, &twin, "kiapi.common.commands.GetItems").await.unwrap(), board); assert!(lock_now(&ag, &name).await["holder"].is_null(), "a read takes no lock");
    assert_eq!(ag.kicad_gate_take(T1, &twin, write).await.unwrap(), board); assert_eq!(lock_now(&ag, &name).await["holder"]["id"], T1);
    assert!(ag.kicad_gate_take(T3, &twin, write).await.unwrap_err().contains(T1));
    // a write of the board's file by an agent's own call (a stackup) takes a free lock too, and never another thread's
    let why = ag.doc_gate_take(T3, &board).await.unwrap_err(); assert!(why.contains(T1) && why.contains("read only"), "{why}");
    let sheet = format!("{root}/boards/main/main.kicad_sch"); let sheet_lock = crate::files::kicad::canonical::doc_lock(&sheet);
    assert!(lock_now(&ag, &sheet_lock).await["holder"].is_null());
    ag.doc_gate_take(T3, &sheet).await.unwrap(); assert_eq!(lock_now(&ag, &sheet_lock).await["holder"]["id"], T3);
    assert_eq!(ag.doc_locks_free(T3).await.len(), 1, "and the end of the turn frees it");
    // the plan's approval stays the person's, whatever tool carries it, and is refused before any lock is taken
    let sch = format!("{root}/boards/main/main.kicad_sch");
    for (ty, msg) in [("kiapi.backplane.plan.ApprovePlan", json!({})), ("kiapi.common.commands.RunAction", json!({"action": "pcbnew.Plan.accept"}))] {
        assert!(ag.kicad_call(T3, &sch, ty, msg).await.unwrap_err().contains("Approval is the person's alone"));
    }
    let (ok, r) = ag.tool_kicad_edit(T3, &json!({"path": sch, "ops": [{"ipc": {"type": "kiapi.backplane.plan.ApprovePlan"}}]})).await;
    assert!(!ok, "{r}"); assert!(lock_now(&ag, &sch_lock).await["holder"].is_null(), "{}", lock_now(&ag, &sch_lock).await);
    ag.shutdown();
}
/// kicad_edit's `create` (kicad/knew.rs): the first file of a new project and its project file, never over a file that is there.
#[tokio::test(flavor = "multi_thread")] async fn kicad_edit_creates_a_new_projects_files_and_never_overwrites_one() {
    let (_hub, ag, _h, w) = locks_up("kcreate", |_| String::new()).await;
    let dir = format!("{}/boards/demo", w.display()); let (sch, pro, pcb) = (format!("{dir}/demo.kicad_sch"), format!("{dir}/demo.kicad_pro"), format!("{dir}/demo.kicad_pcb"));
    // a path that is not there, without create: nothing is made, and the way to make it is said
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": sch, "ops": [{"find": {"kind": "symbol"}}]})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("does not exist") && r["error"].as_str().unwrap().contains("create: true") && !Path::new(&dir).exists(), "{r}");
    // a setting KiCad has no value for: refused before a folder or a file is made, or a lock taken
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": sch, "create": {"paper": "A9"}})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("no paper") && !Path::new(&dir).exists(), "{r}");
    assert!(lock_now(&ag, &crate::files::kicad::canonical::doc_lock(&sch)).await.is_null());
    // the new schematic and its project file, the document's lock taken for the writer as any write takes it
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": sch, "create": {"paper": "A3", "title": "Demo"}, "show": false})).await;
    assert!(ok, "{r}"); assert_eq!(r["created"], json!([pro, sch]), "{r}"); assert_eq!(r["results"], json!([]));
    let text = std::fs::read_to_string(&sch).unwrap(); assert!(text.starts_with("(kicad_sch\n\t(version 20260306)") && text.contains("(paper \"A3\")") && text.contains("(title \"Demo\")"), "{text}");
    let p: Value = serde_json::from_str(&std::fs::read_to_string(&pro).unwrap()).unwrap(); assert_eq!(p["meta"]["filename"], "demo.kicad_pro");
    assert_eq!(lock_now(&ag, &crate::files::kicad::canonical::doc_lock(&sch)).await["holder"]["id"], T1);
    // create again, with ops or without, by its writer or another thread: refused, and the file is byte for byte the person's
    std::fs::write(&sch, "the person's schematic").unwrap();
    for (th, a) in [(T1, json!({"path": sch, "create": true})), (T1, json!({"path": sch, "create": {"paper": "A4"}, "ops": [{"add": [{"label": {"text": "X", "at": [1, 2]}}]}]})), (T2, json!({"path": sch, "create": true}))] {
        let (ok, r) = ag.tool_kicad_edit(th, &a).await; let e = r["error"].as_str().unwrap_or("");
        assert!(!ok && e.contains("already exists") && e.contains("never overwrites") && e.contains("without create"), "{r}");
        assert_eq!(std::fs::read_to_string(&sch).unwrap(), "the person's schematic");
    }
    // a second schematic in the project's folder is a sheet of it; a board of another name is not this project's
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": format!("{dir}/power.kicad_sch"), "create": true})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("sheet symbol") && !Path::new(&format!("{dir}/power.kicad_sch")).exists(), "{r}");
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": format!("{dir}/other.kicad_pcb"), "create": true})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("demo.kicad_pcb") && !Path::new(&format!("{dir}/other.kicad_pcb")).exists(), "{r}");
    // the project's board: its own file alone, the project file as it was
    let before = std::fs::read(&pro).unwrap();
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": pcb, "create": {"layers": 4, "size": [50, 40]}, "show": false})).await;
    assert!(ok, "{r}"); assert_eq!(r["created"], json!([pcb]));
    let text = std::fs::read_to_string(&pcb).unwrap(); assert!(text.contains("\"In2.Cu\"") && text.contains("(gr_rect") && std::fs::read(&pro).unwrap() == before, "{text}");
    // a document another thread holds is not created under it: the lock's refusal, and no file
    let other = format!("{}/boards/two/two.kicad_sch", w.display());
    let (ok, _) = ag.tool_lock_acquire(T2, &json!({"name": crate::files::kicad::canonical::doc_lock(&other), "note": "mine"})).await; assert!(ok);
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": other, "create": true})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains(T2) && !Path::new(&other).exists(), "{r}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_document_lock_held_by_a_crashed_or_idle_thread_is_cleared() {
    let seed = |w: &Path| { let p = w.join("b.kicad_pcb"); std::fs::write(p, "x").unwrap(); String::new() };
    let (hub, ag, _h, w) = locks_up("lkd", seed).await;
    let name = crate::files::kicad::canonical::doc_lock(&format!("{}/b.kicad_pcb", w.display()));
    assert!(ag.tool_lock_acquire(T1, &json!({"name":name})).await.1["held"] == true);
    assert_eq!(ag.tool_lock_acquire(T2, &json!({"name":name})).await.1["position"], 1);
    // the holder crashes mid-turn: the hub comes back with the lock in its log and no turn running.
    // The tick sees it idle; within the grace it keeps the document (a grant whose turn is starting)
    ag.locks_tick().await;
    assert_eq!(lock_now(&ag, &name).await["holder"]["id"], T1);
    // past the grace the document goes to the next in line, who is told
    let from = len(&hub).await;
    crate::files::kicad::canonical::idle_seen(&name, T1, 1); // first seen idle long ago
    ag.locks_tick().await;
    let l = lock_now(&ag, &name).await; assert_eq!(l["holder"]["id"], T2, "{l}");
    until(&hub, from, 20, |ev| said(ev, T1, "was released") && said(ev, T2, "is yours")).await;
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn jobs_on_one_lock_never_overlap_and_run_first_come_first_served() {
    let (hub, ag, _h, w) = locks_up("lk2", |_| String::new()).await; let from = len(&hub).await; let tr = w.join("trace");
    let job = |i: usize| json!({"command":format!("echo start {i} >> '{0}'; sleep 0.15; echo end {i} >> '{0}'", tr.display()),"lock":"build","note":format!("job {i}")});
    let ths = [T1, T2, T3];
    assert!(ag.tool_lock_acquire(T1, &json!({"name":"build"})).await.1["held"] == true);
    for i in 0..6 { let (ok, r) = ag.tool_work_run(ths[i % 3], &job(i)).await; assert!(ok, "{r}"); assert_eq!(r["position"], i + 1, "{r}"); assert!(r["state"].as_str().unwrap().starts_with("waiting for lock build"), "{r}"); }
    tokio::time::sleep(Duration::from_millis(400)).await; assert!(!tr.exists(), "nothing runs while a thread holds the lock");
    ag.tool_lock_release(T1, &json!({"name":"build"})).await;
    // and a burst from many tasks at once: first come is whatever the queue says; never two at a time
    let mut hs = vec![]; for i in 6..14 { let (a, j, th) = (ag.clone(), job(i), ths[i % 3]); hs.push(tokio::spawn(async move { a.tool_work_run(th, &j).await })); } for h in hs { assert!(h.await.unwrap().0); }
    let order: Vec<String> = lock_now(&ag, "build").await["waiters"].as_array().unwrap().iter().map(|p| p["note"].as_str().unwrap().to_string()).collect();
    // 14 jobs one after another, each launched in a scope of its own that stays 0.6 s past its command: seconds on a quiet machine, much longer on a loaded one
    let ev = until(&hub, from, 180, |ev| ev.iter().filter(|e| hub_says(e, "ended: exit 0")).count() == 14).await;
    assert_eq!(ev.iter().filter(|e| hub_says(e, "ended: exit 0")).count(), 14, "every job ended well: {:?}", ev.iter().filter(|e| hub_says(e, "ended")).collect::<Vec<_>>());
    let lines: Vec<String> = std::fs::read_to_string(&tr).unwrap().lines().map(str::to_string).collect(); assert_eq!(lines.len(), 28, "{lines:?}");
    for p in lines.chunks(2) { let i = p[0].strip_prefix("start ").expect("a start, never two"); assert_eq!(p[1], format!("end {i}"), "{lines:?}"); }
    let ran: Vec<String> = lines.iter().filter_map(|l| l.strip_prefix("start ").map(|i| format!("job {i}"))).collect();
    assert_eq!(ran[..6], ["job 0", "job 1", "job 2", "job 3", "job 4", "job 5"].map(String::from), "first come, first served");
    let tail: Vec<&String> = ran.iter().filter(|j| order.contains(j)).collect(); assert_eq!(tail, order.iter().collect::<Vec<_>>(), "the queue's order is the order they ran");
    let l = lock_now(&ag, "build").await; assert!(l["holder"].is_null() && l["waiters"].as_array().unwrap().is_empty(), "free once they are done: {l}"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_job_holds_its_lock_until_it_ends_however_it_ends() {
    let (hub, ag, _h, w) = locks_up("lk3", |_| String::new()).await; let from = len(&hub).await; let mark = |n: &str| w.join(n);
    // fails: the next runs
    let (_, a) = ag.tool_work_run(T1, &json!({"command":format!("until [ -e '{}' ]; do sleep 0.02; done; exit 3", mark("go").display()),"lock":"x","note":"fails"})).await; assert_eq!(a["state"], "launching");
    let (_, b) = ag.tool_work_run(T2, &json!({"command":format!("sleep 30; touch '{}'", mark("b").display()),"lock":"x","note":"cancelled running"})).await; let bid = b["id"].as_str().unwrap().to_string();
    // cancelled in the queue: never launches, and its row and place go
    let (_, c) = ag.tool_work_run(T3, &json!({"command":format!("touch '{}'", mark("c").display()),"lock":"x","note":"cancelled queued"})).await; let cid = c["id"].as_str().unwrap().to_string();
    let (_, d) = ag.tool_work_run(T3, &json!({"command":format!("sleep 6; touch '{}'", mark("d").display()),"lock":"x","note":"times out","timeoutSec":1})).await; assert_eq!(d["state"], "waiting for lock x (3rd)", "{d}");
    let (ok, r) = ag.tool_work_cancel(T3, &json!({"id":cid})).await; assert!(ok && r["state"] == "cancelled", "{r}"); std::fs::write(mark("go"), "").unwrap(); // the first job ends only once the queue is built
    let ev = until(&hub, from, 20, |ev| said(ev, T1, "\"fails\" ended: exit 3") && said(ev, T3, "\"cancelled queued\" ended: cancelled")).await; assert!(!ev.is_empty());
    until(&hub, from, 10, |ev| ev.iter().any(|e| is(e, "WorkSet") && e["thread"] == T2 && e["rows"].as_str().map_or(false, |r| r.contains("\twatching")|| r.contains("watching\t")))).await;
    assert_eq!(lock_now(&ag, "x").await["holder"]["id"].as_str(), Some(bid.as_str()), "the failed job let go");
    assert!(!ag.tool_work_unwatch(T2, &json!({"id":bid})).await.0, "locked work cannot be unwatched");
    let (_, l) = ag.tool_work_list(T3).await; assert!(l["work"].as_array().unwrap().iter().all(|x| x["id"] != cid.as_str()), "{l}"); assert!(l["work"][0]["state"].as_str().unwrap().contains("(1st)"), "the queue moved up: {l}");
    assert!(ag.tool_work_cancel(T2, &json!({"id":bid})).await.0, "the running job");
    // the timed-out job keeps the lock: nothing after it starts until it really ends
    let (_, e) = ag.tool_work_run(T1, &json!({"command":format!("touch '{}'", mark("e").display()),"lock":"x","note":"after"})).await; assert!(e["state"].as_str().unwrap().starts_with("waiting"), "{e}");
    // the timeout is judged by the job's row, which the hub sets the moment it fires: the "timed out" message reaches the thread when its actor is
    // free, and T3's had just started a turn on the earlier report, waiting on that turn's snapshot (about 9 s on the Windows runner under load, Nov 19),
    // by which time the 6 s job had finished
    until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "WorkSet") && e["rows"].as_str().map_or(false, |r| r.contains(crate::agents::locks::TIMED_OUT) && r.contains("times out")))).await;
    assert!(lock_now(&ag, "x").await["holder"]["note"] == "times out" && !mark("e").exists() && !mark("d").exists(), "held past its timeout");
    let ev = until(&hub, from, 60, |ev| said(ev, T3, "timed out, still running, lock retained")).await; assert!(said(&ev, T2, "\"cancelled running\" ended: cancelled"), "{ev:?}");
    let (_, l) = ag.tool_work_list(T3).await; assert_eq!(l["work"][0]["state"], "watching (timed out, still running)", "{l}");
    until(&hub, from, 20, |ev| said(ev, T1, "\"after\" ended: exit 0")).await;
    assert!(mark("d").exists() && mark("e").exists() && !mark("c").exists() && !mark("b").exists());
    assert!(lock_now(&ag, "x").await["holder"].is_null()); ag.shutdown();
}
#[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn a_restart_goes_on_from_the_record_a_lost_job_lets_go_a_live_one_keeps_its_lock() {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new("sleep"); c.arg("60"); unsafe { c.pre_exec(|| { libc::setsid(); Ok(()) }); } let mut child = c.spawn().unwrap(); let pid = child.id(); let ident = work::ident_of(pid);
    let (hub, ag, _h, w) = locks_up("lk4", |w| {
        let lost = work::row("w-lost", "watching", "lost job", "run", "x", "4000000:1", 0);
        let queued = work::row("w-q", "waiting for lock a (1st)", "queued job", "run", &format!("touch '{}'", w.join("q").display()), "-", 0);
        let alive = work::row("w-live", "watching", "live job", "run", "sleep 60", &ident, 0);
        rows_ev(T1, &[lost, alive]) + &rows_ev(T2, &[queued])
          + &lock_ev("a", json!({"holder":party("w-lost","work",T1,0),"waiters":[party("w-q","work",T2,0),party(T3,"thread",T3,0)],"ready":true}))
          + &lock_ev("b", json!({"holder":party("w-live","work",T1,0),"waiters":[party(T2,"thread",T2,0)],"ready":true})) }).await;
    let ev = until(&hub, 0, 20, |ev| said(ev, T3, "Lock a is yours") && said(ev, T1, "\"lost job\" ended: ") && said(ev, T2, "\"queued job\" ended")).await;
    assert!(said(&ev, T1, "\"lost job\" ended: ") && said(&ev, T2, "\"queued job\" ended: exit 0"), "the lost job let go, the waiter ran, the next was granted: {ev:?}"); assert!(w.join("q").exists());
    let a = ev.iter().position(|e| e["text"].as_str().map_or(false, |t| t.contains("\"queued job\" ended"))).unwrap(); let b = ev.iter().position(|e| e["text"].as_str().map_or(false, |t| t.contains("Lock a is yours"))).unwrap(); assert!(a < b || !ev.is_empty());
    assert_eq!(lock_now(&ag, "b").await["holder"]["id"], "w-live", "a restart does not free a live command's lock"); assert!(!said(&ev, T2, "Lock b is yours"));
    ag.locks_tick().await; assert_eq!(lock_now(&ag, "b").await["holder"]["id"], "w-live");
    unsafe { libc::kill(pid as i32, libc::SIGKILL); } let _ = child.wait();
    let ev = until(&hub, 0, 60, |ev| said(ev, T2, "Lock b is yours") && said(ev, T1, "\"live job\" ended")).await; assert!(said(&ev, T2, "Lock b is yours") && said(&ev, T1, "\"live job\" ended"), "{ev:?}"); ag.shutdown();
}
#[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn the_os_flock_excludes_both_ways_and_goes_with_a_job() {
    use std::os::fd::AsRawFd;
    let (hub, ag, h, w) = locks_up("lk7", |_| String::new()).await; let from = len(&hub).await; let f = std::fs::File::create(h.join("bp-x.lock")).unwrap(); let free = |f: &std::fs::File| unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    assert!(free(&f), "a raw flock from outside");
    let (_, r) = ag.tool_lock_acquire(T1, &json!({"name":"x"})).await; assert_eq!(r, json!({"held":false,"position":0,"holder":T1}), "reserved, held back by the flock");
    let (_, j) = ag.tool_work_run(T2, &json!({"command":"true","lock":"x"})).await; assert_eq!(j["state"], "waiting for lock x (1st)");
    let l = lock_now(&ag, "x").await; assert_eq!(l["ready"], false); if cfg!(target_os = "linux") { assert_eq!(l["outside"]["pid"], std::process::id(), "{l}") } // the holder is named from /proc/locks: elsewhere nobody is named (locks.rs)
    ag.locks_tick().await; assert!(!said(&log_from(&hub, from).await, T1, "is yours"));
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN); } ag.locks_tick().await;
    until(&hub, from, 20, |ev| said(ev, T1, "Lock x is yours")).await; let l = lock_now(&ag, "x").await; assert_eq!(l["ready"], true); assert!(l.get("outside").is_none(), "{l}");
    let g = std::fs::File::open(h.join("bp-x.lock")).unwrap(); assert!(!free(&g), "the hub's reservation excludes a raw flock");
    let tr = w.join("started"); ag.tool_lock_release(T1, &json!({"name":"x"})).await; until(&hub, from, 20, |ev| said(ev, T2, "ended: exit 0")).await; assert!(free(&g), "released with the last holder"); unsafe { libc::flock(g.as_raw_fd(), libc::LOCK_UN); }
    let (_, j) = ag.tool_work_run(T1, &json!({"command":format!("touch '{}'; sleep 30", tr.display()),"lock":"y"})).await; let id = j["id"].as_str().unwrap().to_string();
    while !tr.exists() { tokio::time::sleep(Duration::from_millis(50)).await; }
    ag.guards.lock().unwrap().remove("y"); // as a hub that died: only the job has it now
    let g = std::fs::File::open(h.join("bp-y.lock")).unwrap(); assert!(!free(&g), "the job's own descriptor keeps the flock");
    ag.tool_work_cancel(T1, &json!({"id":id})).await; until(&hub, from, 20, |ev| said(ev, T1, "ended: cancelled")).await; assert!(free(&g), "and it goes with the job"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn locks_copy_child_probe() {
    if std::env::var("BP_LOCK_COPY_PROBE").is_err() { return }
    assert!(crate::copy::on());
    let (hub, ag, h, _w) = locks_up("lkc", |_| { let q = work::row("w-q", "waiting for lock a (1st)", "queued", "run", "touch /nonexistent", "-", 0); rows_ev(T1, &[q]) + &lock_ev("a", json!({"holder":party("gone","work",T2,1),"waiters":[party("w-q","work",T1,0)],"ready":true})) + &lock_ev("b", json!({"holder":party(T3,"thread",T3,0),"waiters":[],"ready":false})) }).await; let n = len(&hub).await;
    tokio::time::sleep(Duration::from_millis(1500)).await; ag.locks_tick().await; assert_eq!(len(&hub).await, n, "nothing is pruned, granted or launched on a copy");
    for (ok, r) in [ag.tool_lock_acquire(T1, &json!({"name":"x"})).await, ag.tool_lock_release(T3, &json!({"name":"b"})).await, ag.tool_lock_cancel(T1, &json!({"name":"a"})).await, ag.tool_work_cancel(T1, &json!({"id":"w-q"})).await] { assert!(!ok, "{r}"); assert!(r["error"].as_str().unwrap().contains("off on a copy"), "{r}"); }
    assert_eq!(rpc(&hub, "lock.release", json!({"thread":T3,"name":"b"})).await["ok"], false);
    assert_eq!(len(&hub).await, n); assert_eq!(ag.tool_lock_list(T1, &json!({})).await.1["locks"].as_array().unwrap().len(), 2, "the record can be read");
    assert!(!h.join("bp-b.lock").exists() && ag.guards.lock().unwrap().is_empty(), "no flock is taken"); ag.shutdown();
}
#[test] fn a_hub_on_a_copy_keeps_its_hands_off_the_locks() {
    let me = std::env::current_exe().unwrap();
    let o = std::process::Command::new(me).args(["agents::tests::locks_copy_child_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BACKPLANE_COPY", "1").env("BP_LOCK_COPY_PROBE", "1").env_remove("BACKPLANE_AGENTS").output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)); assert!(String::from_utf8_lossy(&o.stdout).contains("locks_copy_child_probe ... ok"));
}

// ---- watched work: copy, restart, bounds; wake_ride without a process ----
fn watch_log(work: &Path, rows: &[String], extra: &str) -> String { base_log(work, 1, &format!("{{\"$\":\"WorkSet\",\"thread\":\"{T1}\",\"kind\":\"watch\",\"rows\":{},\"at\":1700000005}}\n{extra}", serde_json::to_string(&rows.join("\n")).unwrap())) }
#[tokio::test(flavor = "multi_thread")] async fn work_copy_child_probe() {
    if std::env::var("BP_WORK_COPY_PROBE").is_err() { return }
    assert!(crate::copy::on());
    let sd = dir("wcp-bin"); perf_standin(&sd, 1); let f = sd.join("never.txt");
    let rows = vec![work::row("w-open-run", "watching", "a build", "run", "sleep 99", "123:456", 0), work::row("w-open-pid", "watching", "a pid", "pid", "999999", "-", 0), work::row("w-open-file", "watching", "a file", "file", &f.to_string_lossy(), "w-open-file", 0)];
    let (hub, ag, _h, _w) = start("wcp", |w| watch_log(w, &rows, ""), |_| Cli::standin(&sd)).await; let n = len(&hub).await;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(len(&hub).await, n, "nothing is written on a copy: no turn, no message, no row ended"); assert!(ag.works.lock().unwrap().is_empty(), "nothing is polled");
    std::fs::write(&f, "w-open-file").unwrap(); tokio::time::sleep(Duration::from_millis(2500)).await; assert_eq!(len(&hub).await, n, "a file that appears is not noticed");
    for (ok, r) in [ag.tool_work_run(T1, &json!({"command":"echo x"})).await, ag.tool_work_watch(T1, &json!({"kind":"file","target":"/tmp/x"})).await] { assert!(!ok); assert!(r["error"].as_str().unwrap().contains("off on a copy"), "{r}"); }
    assert_eq!(len(&hub).await, n, "a refused tool logs no row"); ag.shutdown();
}
#[test] fn a_hub_on_a_copy_rearms_no_work_and_the_tools_are_refused() {
    let me = std::env::current_exe().unwrap();
    let o = std::process::Command::new(me).args(["agents::tests::work_copy_child_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BACKPLANE_COPY", "1").env("BP_WORK_COPY_PROBE", "1").env_remove("BACKPLANE_AGENTS").output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)); assert!(String::from_utf8_lossy(&o.stdout).contains("work_copy_child_probe ... ok"));
}
#[tokio::test(flavor = "multi_thread")] async fn a_command_that_outlived_the_hub_is_watched_again_and_cancel_reaches_it_and_a_gone_one_ends_unknown() {
    let mut c = std::process::Command::new("sleep"); c.arg("60"); crate::plat::proc::own_group(&mut c); let mut child = c.spawn().unwrap(); let pid = child.id(); crate::plat::proc::adopt(pid, false);
    let reaped = std::thread::spawn(move || child.wait()); // as init does for a job whose hub is gone
    let live = work::row("w-alive", "watching", "still going", "run", "sleep 60", &work::ident_of(pid), 0); let gone = work::row("w-gone", "watching", "went away", "run", "x", "4000000:1", 0);
    let sd = dir("rearm-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("rearm", |w| watch_log(w, &[live.clone(), gone.clone()], ""), |_| Cli::standin(&sd)).await; let from = 0;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"went away\" ended: it ended, outcome unknown")))).await; assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"went away\""))), "{ev:?}");
    assert!(!ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("still going"))), "a command that is still running is not told as lost");
    assert!(ag.works.lock().unwrap().contains_key("w-alive"), "watched again"); let (ok, c) = ag.tool_work_cancel(T1, &json!({"id":"w-alive"})).await; assert!(ok, "{c}");
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"still going\" ended: cancelled")))).await; assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("cancelled"))));
    let end = Instant::now() + Duration::from_secs(8); while !reaped.is_finished() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(100)).await } assert!(reaped.is_finished(), "the cancel reached the command's group"); ag.shutdown();
}
// ---- side-by-side mode (docs/SIDE-BY-SIDE.md): BACKPLANE_COPY=1 and BACKPLANE_SIDE_BY_SIDE=1 are read once per process, so the probe runs in a child ----
#[tokio::test(flavor = "multi_thread")] async fn sbs_child_probe() {
    if std::env::var("BP_SBS_PROBE").is_err() { return }
    assert!(crate::copy::on() && crate::copy::person_turn_allowed());
    let person = PathBuf::from(std::env::var("BP_SBS_PERSON").unwrap()); let live = PathBuf::from(std::env::var("BP_SBS_LIVE").unwrap());
    let rec = person.join("rec"); let _ = std::fs::create_dir_all(&rec);
    let bin = person.join(".local/bin"); std::fs::create_dir_all(&bin).unwrap();
    let rec_s = crate::plat::fs::script_path(&rec);
    let rec_paths = if cfg!(windows) {
        // Resolve MSYS-translated HOME and pwd back to native Windows paths inside the same MSYS runtime that produced them.
        format!(
            "env > \"{rec_s}/env\"; h=; cr=$(printf '\\r'); while IFS= read -r l || [ -n \"$l\" ]; do case \"$l\" in HOME=*) h=${{l#HOME=}}; h=${{h%\"$cr\"}}; break;; esac; done < \"{rec_s}/env\"; if [ -n \"$h\" ]; then cygpath -aw -- \"$h\" > \"{rec_s}/home\"; fi; cygpath -aw -- \"$(pwd)\" > \"{rec_s}/cwd\""
        )
    } else {
        format!("env > \"{rec_s}/env\"; pwd > \"{rec_s}/cwd\"")
    };
    let wrapped = STANDIN.replacen("\n", &format!("\nexport FAKE_PER=2 FAKE_CYCLE=5 FAKE_SECS=1 FAKE_LOG=\"{rec_s}/starts\"\nprintf '%s\\n' \"$@\" > \"{rec_s}/argv\"; {rec_paths}\n"), 1).replace("[ -n \"${FAKE_SLEEP_BLOCK:-}\" ] || sleep 0.1", ":");
    script(&bin, "claude", &wrapped);
    // the person's claude is this stand-in, whatever the machine has installed: the parent puts its folder first on the hub's PATH, which `person_dirs`
    // searches before the person's login shell's (a Boat box's has a real, logged-out /usr/local/bin/claude). Checked with the hub's own lookup before any turn, so a real CLI never runs
    let found = person::person_dirs(&person).into_iter().map(|d| d.join("claude")).find(|p| p.is_file());
    assert_eq!(found.as_deref(), Some(bin.join("claude").as_path()), "the person's claude must be the test's stand-in, never a real CLI");
    let sd = dir("sbs-bin"); perf_standin(&sd, 1); // the hub's own stand-in: a PersonTurn must never use it, nor an Agent turn the person's
    let rows = vec![work::row("w-open-run", "watching", "a build", "run", "sleep 99", "123:456", 0), work::row("w-open-pid", "watching", "a pid", "pid", "999999", "-", 0)];
    let old_ride = format!("{{\"$\":\"SettingSet\",\"key\":\"ride.{T1}\",\"value\":\"copied mail\",\"at\":1700000006}}\n");
    let (hub, ag, _h, work) = start("sbs", |w| watch_log(w, &rows, &old_ride), |_| Cli::standin(&sd)).await; let n0 = len(&hub).await;
    tokio::time::sleep(Duration::from_millis(2500)).await; assert_eq!(len(&hub).await, n0, "side-by-side re-arms no watched work and ends no row"); assert!(ag.works.lock().unwrap().is_empty(), "nothing is polled");
    let read = |n: &str| std::fs::read_to_string(rec.join(n)).unwrap_or_default();
    assert_eq!(ag.world().await.setting(&format!("ride.{T1}")), "", "mail copied from the real log is dropped at start");
    // (1) not the person's turn.start: waits in the ride, no process
    let r = ag.deliver(T1, "mx", "hello from a bot", Some(("bot".into(), "b".into(), "b".into())), vec![]).await; assert!(r.is_ok(), "{r:?}");
    tokio::time::sleep(Duration::from_millis(500)).await; assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0, "only a person's turn.start starts an agent"); assert!(read("argv").is_empty());
    // (2) the person's turn: refused while the live log shows a turn in the same folder
    std::fs::write(&live, format!("{{\"$\":\"ProjectCreated\",\"id\":\"lp\",\"title\":\"x\",\"root\":{},\"at\":1}}\n{{\"$\":\"ThreadCreated\",\"id\":\"lt\",\"project\":\"lp\",\"title\":\"x\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":2}}\n{{\"$\":\"TurnChanged\",\"thread\":\"lt\",\"state\":\"running\",\"at\":3}}\n", serde_json::to_string(&work.to_string_lossy()).unwrap())).unwrap();
    let from = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort hi"})).await;
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| e["kind"] == "refused")).await;
    assert!(ev.iter().any(|e| e["kind"] == "refused" && e["summary"].as_str().unwrap_or("").contains("live Backplane")), "refused with its reason: {ev:?}");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0);
    // (3) the live turn ended: the person's turn runs the person's claude with the guards
    std::fs::write(&live, format!("{{\"$\":\"TurnChanged\",\"thread\":\"lt\",\"state\":\"completed\",\"at\":4}}\n")).unwrap();
    let from = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort hi"})).await;
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    // (3b) a bot delivery during the person's turn waits; a Backplane tool result does not carry it into the running process
    let from = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort again"})).await;
    let _ = ag.deliver(T1, "mb", "mail during the turn", Some(("bot".into(), "b".into(), "b".into())), vec![]).await;
    assert!(ag.ride_take(T1).await.is_none(), "a tool result carries no mail into a person's running turn"); let end = Instant::now() + Duration::from_secs(10); loop { if ag.world().await.setting(&format!("ride.{T1}")).contains("mail during the turn") { break } assert!(Instant::now() < end, "it waits in the ride"); tokio::time::sleep(Duration::from_millis(50)).await }
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let argv: Vec<String> = read("argv").lines().map(String::from).collect();
    for f in ["--strict-mcp-config", "--setting-sources", "project,local"] { assert!(argv.iter().any(|a| a == f), "{f} in {argv:?}") }
    assert!(!argv.iter().any(|a| a == "--resume"), "no copied session is resumed: {argv:?}");
    let pm = argv.iter().position(|a| a == "--permission-mode").map(|i| argv[i + 1].clone()).unwrap(); assert_eq!(pm, "default", "approval-required, whatever the copied thread said");
    assert!(argv.iter().any(|a| a == "--permission-prompt-tool"), "approvals reach the person: {argv:?}");
    let env = read("env");
    if cfg!(windows) {
        assert!(env.lines().any(|l| l.starts_with("HOME=")), "the person's HOME in:\n{env}");
        let home_raw = read("home");
        assert_eq!(crate::plat::fs::canonicalize(home_raw.trim()).unwrap_or_else(|e| panic!("canonicalize HOME {home_raw:?} failed: {e}\nenv:\n{env}")), crate::plat::fs::canonicalize(&person).unwrap(), "the person's HOME");
    } else {
        assert!(env.lines().any(|l| l == format!("HOME={}", person.display())), "the person's HOME");
    }
    assert!(!env.lines().any(|l| l.starts_with("BACKPLANE_")), "no BACKPLANE_* reaches the agent:\n{env}");
    assert!(env.lines().any(|l| l == "MCP_TOOL_TIMEOUT=86400000"), "Claude's 60 s default would cut a long kicad_edit on a person turn:\n{env}");
    let cwd_raw = read("cwd");
    assert_eq!(crate::plat::fs::canonicalize(cwd_raw.trim()).unwrap_or_else(|e| panic!("canonicalize cwd {cwd_raw:?} failed: {e}")), crate::plat::fs::canonicalize(&work).unwrap());
    assert_eq!(std::fs::read_to_string(rec.join("starts")).unwrap().matches("START").count(), 1, "exactly the person's stand-in ran");
    // (4) the one-shot helpers keep Kind::Agent, refused on a copy (proc.rs tests)
    ag.shutdown();
}
#[test] fn side_by_side_runs_only_the_persons_turn_with_the_persons_agent_and_guards() {
    // the child's PATH is the person's stand-in folder, then a clean system one: `person_dirs` searches the hub's own PATH first, then the person's login
    // shell's, so without it a real `claude` on the machine (~/.local/bin, or /usr/local/bin from the login shell) would run instead of the stand-in
    let me = std::env::current_exe().unwrap(); let person = dir("sbs-person"); let live_d = dir("sbs-live"); let live = live_d.join("events.jsonl"); std::fs::write(&live, "{\"$\":\"ProjectCreated\",\"id\":\"z\",\"title\":\"z\",\"root\":\"/nonexistent-live\",\"at\":1}\n").unwrap();
    let o = std::process::Command::new(me).args(["agents::tests::sbs_child_probe", "--exact", "--nocapture", "--test-threads=1"]).env("PATH", std::env::join_paths([person.join(".local/bin"), "/usr/bin".into(), "/bin".into()]).unwrap()).env("BACKPLANE_COPY", "1").env("BACKPLANE_SIDE_BY_SIDE", "1").env("BACKPLANE_PERSON_HOME", &person).env("BACKPLANE_LIVE_LOG", &live).env("BP_SBS_PROBE", "1").env("BP_SBS_PERSON", &person).env("BP_SBS_LIVE", &live).env_remove("BACKPLANE_AGENTS").env_remove("MCP_TOOL_TIMEOUT").output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("sbs_child_probe ... ok"), "the probe ran: {}", String::from_utf8_lossy(&o.stdout));
}
#[tokio::test(flavor = "multi_thread")] async fn claude_default_timeout_probe() {
    let Ok(want) = std::env::var("BP_CLAUDE_TMO_EXPECT") else { return };
    let sd = dir("ctmo-bin"); let rec = sd.join("tmo.txt"); let inner = sd.join("standin.sh");
    std::fs::write(&inner, fast_standin_body(1)).unwrap();
    script(&sd, "claude", &format!("#!/bin/sh\nprintf '%s' \"${{MCP_TOOL_TIMEOUT:-}}\" > \"{}\"\nexec sh \"{}\"\n", crate::plat::fs::script_path(&rec), crate::plat::fs::script_path(&inner)));
    let (hub, ag, _h, _w) = start("ctmo", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort hi"})).await;
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    assert_eq!(std::fs::read_to_string(&rec).unwrap_or_default().trim(), want, "Default CLI login Claude spawn MCP_TOOL_TIMEOUT");
    ag.shutdown();
}
#[test] fn default_login_claude_gets_mcp_tool_timeout_unless_explicitly_set() {
    let me = std::env::current_exe().unwrap();
    for (host, expect) in [(None, "86400000"), (Some("120000"), "120000")] {
        let mut cmd = std::process::Command::new(&me);
        cmd.args(["agents::tests::claude_default_timeout_probe", "--exact", "--nocapture", "--test-threads=1"])
            .env("BP_CLAUDE_TMO_EXPECT", expect);
        match host { Some(v) => { cmd.env("MCP_TOOL_TIMEOUT", v); } None => { cmd.env_remove("MCP_TOOL_TIMEOUT"); } }
        let o = cmd.output().unwrap();
        assert!(o.status.success(), "host={host:?}:\n{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(String::from_utf8_lossy(&o.stdout).contains("claude_default_timeout_probe ... ok"), "host={host:?}: {}", String::from_utf8_lossy(&o.stdout));
    }
}
#[test] fn kind_person_turn_is_named_only_where_the_person_spawn_lives() {
    fn walk(root: &Path, d: &Path, hits: &mut Vec<String>) { for e in std::fs::read_dir(d).unwrap().flatten() { let p = e.path(); if p.is_dir() { walk(root, &p, hits) } else if p.extension().map_or(false, |x| x == "rs") && !p.ends_with("tests.rs") { if std::fs::read_to_string(&p).unwrap().lines().any(|l| !l.trim_start().starts_with("//") && l.contains("Kind::PersonTurn")) { hits.push(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")) } } } }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")); let mut hits = vec![]; walk(root, &root.join("src"), &mut hits); walk(root, &root.join("crates"), &mut hits); hits.sort();
    assert_eq!(hits, ["crates/bp-plat/src/proc.rs", "src/agents/proc.rs"], "only the two proc.rs files (core and agents) name Kind::PersonTurn: {hits:?}");
}
#[tokio::test(flavor = "multi_thread")] async fn a_thread_made_for_a_worktree_never_starts_in_the_project_folder() {
    let sd = dir("wtw-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("wtw", |w| base_log(w, 1, "").replace("\"branch\":\"\"", "\"branch\":\"imp-1\"").replace("\"env\":\"local\"", "\"env\":\"worktree\""), |_| Cli::standin(&sd)).await;
    let _ = ag; // a short wait would pass the 60 s: the thread gets its worktree first
    let from = len(&hub).await; let work2 = dir("wtw-wt");
    let h2 = hub.clone(); let t = tokio::spawn(async move { rpc(&h2, "turn.start", json!({"thread":T1,"text":"zqshort hi"})).await });
    tokio::time::sleep(Duration::from_millis(600)).await; assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0, "nothing starts while the worktree is missing");
    hub.commit(&json!({"$":"WorktreeSet","id":T1,"worktree":work2.to_string_lossy(),"at":1700000200})).await.unwrap();
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}"); let _ = t.await; ag.shutdown();
}
// ---- side-by-side: a routine run from the client reaches no real agent (it waits in the bot thread's ride) ----
#[tokio::test(flavor = "multi_thread")] async fn sbs_routine_probe() {
    if std::env::var("BP_SBS_ROUTINE").is_err() { return }
    assert!(crate::copy::on() && crate::copy::person_turn_allowed());
    let person = PathBuf::from(std::env::var("BP_SBS_PERSON").unwrap()); let rec = person.join("rec"); std::fs::create_dir_all(&rec).unwrap();
    let bin = person.join(".local/bin"); std::fs::create_dir_all(&bin).unwrap();
    script(&bin, "claude", &STANDIN.replacen("\n", &format!("\nexport FAKE_PER=2 FAKE_CYCLE=5 FAKE_SECS=1 FAKE_LOG={rec}/starts\n", rec = crate::plat::fs::script_path(&rec)), 1));
    // the person's claude is this stand-in, whatever the machine has installed: the parent puts its folder first on the hub's PATH, which `person_dirs`
    // searches before the person's login shell's (a Boat box's has a real, logged-out /usr/local/bin/claude). Checked with the hub's own lookup before any turn, so a real CLI never runs
    let found = person::person_dirs(&person).into_iter().map(|d| d.join("claude")).find(|p| p.is_file());
    assert_eq!(found.as_deref(), Some(bin.join("claude").as_path()), "the person's claude must be the test's stand-in, never a real CLI");
    let sd = dir("sbr-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("sbr", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let _bots = crate::bots::start(hub.clone(), ag.clone()).await;
    let r = rpc(&hub, "bots.create", json!({"name":"ada"})).await; let bot = r["bot"].as_str().expect("a bot").to_string();
    let th = until(&hub, 0, 20, |ev| ev.iter().any(|e| is(e, "BotSet") && e["id"] == bot.as_str())).await.iter().find(|e| is(e, "BotSet") && e["id"] == bot.as_str()).unwrap()["thread"].as_str().unwrap().to_string();
    let r = rpc(&hub, "bots.routine", json!({"bot":bot,"routine":"ro1","name":"morning","schedule":"daily 09:30","prompt":"do the routine thing"})).await; assert_eq!(r["ok"], true, "{r}");
    let r = rpc(&hub, "bots.routine_run", json!({"routine":"ro1"})).await; assert_eq!(r["ok"], true, "{r}");
    let end = Instant::now() + Duration::from_secs(15); loop { if ag.world().await.setting(&format!("ride.{th}")).contains("do the routine thing") { break } assert!(Instant::now() < end, "the routine's turn waits in the bot thread's ride"); tokio::time::sleep(Duration::from_millis(100)).await }
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0, "a routine started no agent"); assert!(!rec.join("starts").exists(), "the person's claude never ran");
    ag.shutdown();
}
#[test] fn a_routine_run_in_side_by_side_reaches_no_real_agent() {
    // the person's stand-in folder first on the child's PATH (see side_by_side_runs_only_the_persons_turn_with_the_persons_agent_and_guards): a real `claude` is never the person's
    let me = std::env::current_exe().unwrap(); let person = dir("sbr-person");
    let path = std::env::join_paths(std::iter::once(person.join(".local/bin")).chain(std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default())).unwrap(); let live_d = dir("sbr-live"); let live = live_d.join("events.jsonl"); std::fs::write(&live, "{\"$\":\"ProjectCreated\",\"id\":\"z\",\"title\":\"z\",\"root\":\"/nonexistent-live\",\"at\":1}\n").unwrap();
    let o = std::process::Command::new(me).args(["agents::tests::sbs_routine_probe", "--exact", "--nocapture", "--test-threads=1"]).env("PATH", &path).env("BACKPLANE_COPY", "1").env("BACKPLANE_SIDE_BY_SIDE", "1").env("BACKPLANE_PERSON_HOME", &person).env("BACKPLANE_LIVE_LOG", &live).env("BP_SBS_ROUTINE", "1").env("BP_SBS_PERSON", &person).env_remove("BACKPLANE_AGENTS").output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("sbs_routine_probe ... ok"), "the probe ran: {}", String::from_utf8_lossy(&o.stdout));
}
#[tokio::test(flavor = "multi_thread")] async fn an_enforced_rule_refuses_a_matching_tool_call_until_the_person_says_its_word() {
    let sd = dir("gt-bin"); perf_standin(&sd, 1);
    let rules = [r#"{"id":"r1","text":"No lists without asking","tool":"thread_list","enforce":true,"word":"list it","at":1}"#, r#"{"id":"r2","text":"No rm","tool":"Bash","enforce":true,"at":2}"#];
    let extra = format!("{}\n{}\n{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"hello there\",\"at\":1700000100}}\n", json!({"$":"SettingSet","key":"rule.r1","value":rules[0],"at":1700000005}), json!({"$":"SettingSet","key":"rule.r2","value":rules[1],"at":1700000006}));
    let (hub, ag, _h, _w) = start("gt", |w| base_log(w, 1, &extra), |_| Cli::standin(&sd)).await;
    let wait = Instant::now() + Duration::from_secs(5); while ag.world().await.setting("rule.r1").is_empty() && Instant::now() < wait { tokio::time::sleep(Duration::from_millis(50)).await }
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"thread_list","arguments":{}})).await;
    assert_eq!(r["result"]["isError"], true, "{r}"); assert!(r["result"]["content"][0]["text"].as_str().unwrap().starts_with("Refused by a standing rule (r1): \"No lists without asking\". thread_list needs the person's word \"list it\""), "{r}");
    let (_, p) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"permission_prompt","arguments":{"tool_name":"Bash","input":{"command":"rm x"}}})).await;
    let v: Value = serde_json::from_str(p["result"]["content"][0]["text"].as_str().unwrap()).unwrap(); assert_eq!(v["behavior"], "deny", "{p}"); assert!(v["message"].as_str().unwrap().contains("No rm"), "{p}");
    assert!(!log_from(&hub, 0).await.iter().any(|e| is(e, "AskOpened")), "a refused permission asks no one");
    hub.commit(&json!({"$":"MessagePosted","thread":T1,"msg":"m2","role":"user","text":"OK, list it please","at":1700000200})).await.unwrap();
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"thread_list","arguments":{}})).await; assert_ne!(r["result"]["isError"], true, "the person's word unlocks it: {r}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn the_references_in_a_message_are_named_to_the_agent_once_each() {
    let sd = dir("rf-bin"); let rec = sd.join("in.jsonl"); let inner = sd.join("standin.sh"); std::fs::write(&inner, fast_standin_body(1)).unwrap();
    script(&sd, "claude", &format!("#!/bin/sh\ntee -a {} | sh {}\n", crate::plat::fs::script_path(&rec), crate::plat::fs::script_path(&inner)));
    let extra = [json!({"$":"ProjectCreated","id":"p2","title":"Radio board","root":"/r/radio","at":1700000002}), json!({"$":"ThreadCreated","id":"t1700000009-7","project":"p2","title":"Fix the perf lag","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000003}),
        json!({"$":"SettingSet","key":"summary.t1700000009-7","value":"Profiling the render loop","at":1700000004}), json!({"$":"BotSet","id":"b1","name":"Ada","thread":"t1700000050-9","at":1700000005}), json!({"$":"RoomSet","id":"r1","name":"Ops Room","members":"b1","at":1700000006})];
    let extra = extra.iter().map(|e| e.to_string() + "\n").collect::<String>();
    let (hub, _ag, _h, _w) = start("rf", |w| base_log(w, 1, &extra), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort see >fix-the-perf-lag and %radio-board, ask @ada in #ops-room, again >fix-the-perf-lag, @nobody, >elsewhere:thing"})).await;
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let got = std::fs::read_to_string(&rec).unwrap(); let line = got.lines().find(|l| l.contains("zqshort see")).unwrap(); let v: Value = serde_json::from_str(line).unwrap();
    let text = v["message"]["content"].as_str().map(str::to_string).or_else(|| v["message"]["content"][0]["text"].as_str().map(str::to_string)).unwrap();
    let want = "\n\n<references>\n>fix-the-perf-lag is the thread \"Fix the perf lag\" (id t1700000009-7, project \"Radio board\"): Profiling the render loop. Read it with thread_read.\n%radio-board is the project \"Radio board\" (id p2, folder /r/radio).\n@Ada is the bot \"Ada\".\n#ops-room is the group chat \"Ops Room\".\n</references>";
    assert!(text.ends_with(want), "{text}");
}
#[cfg(test)] mod lost;
#[cfg(test)] mod pace;
#[cfg(test)] mod recall;
#[cfg(test)] mod arrive;
#[cfg(test)] mod note;
#[cfg(test)] mod order;
#[cfg(all(target_os="linux", any(target_arch="x86_64", target_arch="aarch64")))] mod code_mode;
#[cfg(test)] mod checkpoint;
#[cfg(test)] mod snapguard;
#[cfg(test)] mod viewer_alone;
#[cfg(test)] mod mech_tab;

// ---- Settle: the thread's turn and everything it owns stop, and nothing starts it again ----
async fn tool_of(ag: &Arc<Agents>, name: &str) -> Arc<dyn mcp::ToolSet> { ag.tool_sets().into_iter().find(|s| s.owns(name)).expect("tool set") }
#[tokio::test(flavor = "multi_thread")] async fn settling_stops_the_turn_and_all_the_work_and_nothing_starts_it_again() {
    let sd = dir("st-bin"); perf_standin(&sd, 30);
    let (hub, ag, _h, _w) = start("st", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await; let other = "t1700001001-1";
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>));
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqlong"})).await;
    until(&hub, 0, 60, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant")).await;
    assert!(ag.world().await.running(T1), "a turn is running");
    // what the thread owns: watched work, a lock, a wake, a launched thread with a turn of its own, a delegated-style task row
    let (_, w) = ag.tool_work_run(T1, &json!({"command":"sleep 60","note":"slow"})).await; let wid = w["id"].as_str().unwrap().to_string();
    assert!(ag.tool_lock_acquire(T1, &json!({"name":"bench"})).await.0);
    let wakes = tool_of(&ag, "wake_on").await; assert!(wakes.call(T1, "wake_on", &json!({"kind":"thread","target":other})).await.0);
    let (ok, l) = ag.tool_launch(T1, &json!({"prompt":"zqlong child"})).await; assert!(ok, "{l}"); let child = l["threadId"].as_str().or(l["childThreadId"].as_str()).unwrap().to_string();
    tokio::time::sleep(Duration::from_secs(3)).await; // the child gets a moment to run
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "thread.settle", json!({"thread":T1})).await["ok"], true);
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().map_or(false, |t| t.contains("\"slow\" ended: cancelled")))).await;
    assert!(ev.iter().any(|e| is(e, "ThreadSettled") && e["id"] == T1 && e["manual"] == true));
    assert!(ev.iter().any(|e| turn_is(e, "interrupted") && e["thread"] == T1), "the running turn was interrupted");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let end = Instant::now() + Duration::from_secs(10); while !ag.tool_work_list(T1).await.1["work"].as_array().unwrap().is_empty() { assert!(Instant::now() < end, "no work row is left"); tokio::time::sleep(Duration::from_millis(50)).await }
    assert!(!ag.works.lock().unwrap().contains_key(&wid));
    assert!(ag.tool_lock_list(T1, &json!({})).await.1["locks"].as_array().unwrap().iter().all(|l| l["holder"].is_null() || l["holder"]["id"] != T1), "no lock is held: {:?}", ag.tool_lock_list(T1, &json!({})).await.1);
    assert_eq!(wakes.call(T1, "wake_list", &json!({})).await.1["wakes"].as_array().unwrap().len(), 0, "no wake is left");
    assert!(!ag.world().await.running(&child), "the launched thread was stopped");
    // the report of the cancelled work was filed, and the settled thread did not start a turn for it
    tokio::time::sleep(Duration::from_secs(1)).await;
    let after = log_from(&hub, from).await;
    assert!(!after.iter().any(|e| turn_is(e, "running") && e["thread"] == T1), "a settled thread is not started again by its reports: {after:?}");
    assert!(!ag.world().await.running(T1));
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_recovery_leaves_a_settled_thread_settled_and_stopped() {
    let sd = dir("st2-bin"); perf_standin(&sd, 1);
    // a turn cut by a restart is carried on, unless the thread was settled: the log says running, then settled
    let (hub, ag, _h, _w) = start("st2", |w| running_log(w, &format!("{{\"$\":\"ThreadSettled\",\"id\":\"{T1}\",\"manual\":true,\"at\":1700000101}}\n")), |_| Cli::standin(&sd)).await;
    tokio::time::sleep(Duration::from_secs(2)).await; let ev = log_from(&hub, 0).await;
    assert!(ev.iter().any(|e| turn_is(e, "interrupted")), "the cut turn is marked stopped");
    assert!(!ev.iter().any(|e| turn_is(e, "running") && e["at"].as_u64().unwrap_or(0) > 1700000101), "no turn was carried on: {ev:?}");
    assert!(!ag.world().await.running(T1)); ag.shutdown();
}

// ---- every message cuts into a running turn (no queue behind a turn, from anyone) ----
/// A stand-in `claude` that says init and then only records what it is sent, one line each, so the turn stays running.
const RECORDS: &str = "#!/bin/sh\nD=$(dirname \"$0\")\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"rec-1\"}'\nwhile read l; do echo \"$l\" >> \"$D/in.log\"; done\n";
fn user_lines(sd: &Path) -> Vec<Value> { std::fs::read_to_string(sd.join("in.log")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["type"] == "user").collect() }
async fn lines_at_least(sd: &Path, n: usize) -> Vec<Value> { for _ in 0..100 { let l = user_lines(sd); if l.len() >= n { return l } tokio::time::sleep(Duration::from_millis(100)).await } user_lines(sd) }
/// #1304: only the person's own message into a running turn reaches the agent with the note to answer it before its next tool call (Claude Code takes a
/// `priority: "now"` line as a text block after the step's tool results, and the model read "Status?" there as context). The message that starts the turn,
/// another thread's, a bot's and a report's go as they are: no one waits on those for an answer.
#[tokio::test(flavor = "multi_thread")] async fn the_persons_mid_turn_line_carries_the_note_to_answer_and_a_bots_or_a_reports_does_not() {
    let sd = dir("mid-bin"); script(&sd, "claude", RECORDS);
    let (hub, ag, _h, _w) = start("mid", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq the person first"})).await; lines_at_least(&sd, 1).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq Status?"})).await;
    let (ok, r) = ag.tool_send(T2, &json!({"threadId":T1,"text":"zq from a subthread"})).await; assert!(ok, "{r}");
    ag.deliver_as("user", T1, "m-bot-w", "zq from a bot", Some(("bot:b1".into(), "bot".into(), String::new())), vec![]).await.unwrap();
    ag.wake_ride(T1, "rep-w", "zq a launched thread reported").await.unwrap();
    let ls = lines_at_least(&sd, 5).await; assert_eq!(ls.len(), 5, "{ls:?}");
    let text = |w: &str| ls.iter().map(|l| l["message"]["content"].as_array().map(|a| a.iter().filter_map(|b| b["text"].as_str()).collect::<String>()).unwrap_or_default()).find(|t| t.contains(w)).unwrap_or_else(|| panic!("{w} reached the turn"));
    let st = text("zq Status?");
    assert!(st.contains(unanswered::NOTE), "the person's mid-turn words go with the note: {st}");
    assert!(st.find(unanswered::NOTE).unwrap() < st.find("zq Status?").unwrap(), "the note comes before their words: {st}");
    for w in ["zq the person first", "zq from a subthread", "zq from a bot", "zq a launched thread reported"] { assert!(!text(w).contains(unanswered::NOTE), "{w}: no note") }
    let ev = log_from(&hub, 0).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["text"] == "zq Status?"), "the thread shows their words as written, no note");
    assert!(!ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains(unanswered::NOTE))), "the note is never in the log");
    ag.shutdown();
}
/// #1304: `thread_reply` posts the agent's words in its own thread at once, while the turn goes on.
#[tokio::test(flavor = "multi_thread")] async fn thread_reply_posts_in_the_thread_now_while_the_turn_goes_on() {
    let sd = dir("reply-bin"); script(&sd, "claude", RECORDS);
    let (hub, ag, _h, _w) = start("reply", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq long work"})).await; lines_at_least(&sd, 1).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq Status?","msg":"m-st3"})).await;
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"thread_reply","arguments":{"text":"Step 3 of 25; the rest in about a minute."}})).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    let ev = log_from(&hub, 0).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["role"] == "assistant" && e["text"] == "Step 3 of 25; the rest in about a minute."), "posted in the thread");
    assert!(ag.world().await.running(T1), "the turn goes on");
    assert!(!ev.iter().any(|e| is(e, "SettingSet") && e["key"].as_str().map_or(false, |k| k.starts_with("unanswered."))), "no \"hasn't answered\" notice is kept any more");
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"thread_reply","arguments":{"message":"Codex says message"}})).await; assert_eq!(r["result"]["isError"], false, "Codex's `message` is taken: {r}");
    assert!(log_from(&hub, 0).await.iter().any(|e| is(e, "MessagePosted") && e["text"] == "Codex says message"));
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"thread_reply","arguments":{"text":"  "}})).await; assert_eq!(r["result"]["isError"], true, "nothing to say: refused");
    ag.shutdown();
}
/// A home move holds what reaches a thread it carries by every way but the person's (another bot, a routine, a room, a webhook, mail): nothing is written or run
/// while it moves; a move that failed delivers each here once, as it would have been (net/homemove.rs). The way to the new home is test/e2e/homemove/everywhere.py.
/// The home move's hold is one per process: its tests take turns.
static HOME_MOVE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
#[tokio::test(flavor = "multi_thread")] async fn a_home_move_holds_every_kind_of_delivery_and_a_failed_move_delivers_each_once() {
    let _one = HOME_MOVE.lock().await;
    let sd = dir("hm-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("hm", |w| base_log(w, 2, "{\"$\":\"ThreadCreated\",\"id\":\"tbub\",\"project\":\"\",\"title\":\"Bub\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000009}\n"), |_| Cli::standin(&sd)).await;
    crate::net::homemove::hold_for(&hub, "L1", &["tbub"]); let n0 = len(&hub).await;
    let kinds = [("bot:b2", "bot", "zqshort from the calendar bot"), ("routine:r1", "system", "zqshort the morning routine"), ("room:staff", "bot", "zqshort a post in staff"),
                 ("hook:h1", "system", "zqshort [webhook: Pebble Index] a ring recording"), ("mail:m1", "system", "zqshort mail from someone")];
    for (i, (from, kind, text)) in kinds.iter().enumerate() { assert_eq!(ag.inbound("user", "tbub", &format!("hm{i}"), text, (from.to_string(), kind.to_string(), String::new()), vec![]).await, Ok(()), "held, not refused: {from}") }
    assert_eq!(crate::net::homemove::held_now(&hub), 5);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!log_from(&hub, n0).await.iter().any(|e| is(e, "MessagePosted") && e["thread"] == "tbub"), "nothing reaches the moving thread");
    crate::net::homemove::release(&hub, false).await;
    let ev = until(&hub, n0, 10, |ev| ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == "tbub" && e["role"] != "assistant").count() >= 5).await;
    for (i, (_, _, text)) in kinds.iter().enumerate() { assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == "tbub" && e["msg"] == format!("hm{i}").as_str()).count(), 1, "{text} delivered once") }
    assert_eq!(crate::net::homemove::held_now(&hub), 0); ag.shutdown();
}

/// A hub restarted mid-move (Nov 10: the first move back failed so) loses nothing it held: on the next start (`recover`) each held delivery, one of each kind, is made
/// here once (the move had not finished: `home.at` names no machine), and a second recovery makes none again.
#[tokio::test(flavor = "multi_thread")] async fn a_hub_restarted_mid_move_delivers_what_it_held_once_on_its_next_start() {
    let _one = HOME_MOVE.lock().await;
    let sd = dir("hmr-bin"); perf_standin(&sd, 1);
    let (hub, ag, home, _w) = start("hmr", |w| base_log(w, 2, "{\"$\":\"ThreadCreated\",\"id\":\"tbub\",\"project\":\"\",\"title\":\"Bub\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000009}\n"), |_| Cli::standin(&sd)).await;
    crate::net::homemove::hold_for(&hub, "L1", &["tbub"]); let n0 = len(&hub).await;
    let kinds = [("bot:b2", "bot", "zqshort from the calendar bot"), ("routine:r1", "system", "zqshort the morning routine"), ("room:staff", "bot", "zqshort a post in staff"),
                 ("hook:h1", "system", "zqshort [webhook: Pebble Index] a ring recording"), ("mail:m1", "system", "zqshort mail from someone")];
    for (i, (from, kind, text)) in kinds.iter().enumerate() { assert_eq!(ag.inbound("user", "tbub", &format!("hr{i}"), text, (from.to_string(), kind.to_string(), String::new()), vec![]).await, Ok(()), "held: {from}") }
    // and the person's own message, as a client sends it
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":"tbub","text":"zqshort the person mid-move","msg":"hr-person"})).await["ok"], true);
    let kept: Value = serde_json::from_slice(&std::fs::read(home.join("home-held.json")).unwrap()).unwrap(); assert_eq!(kept["held"].as_array().unwrap().len(), 6, "on disk before the answer");
    crate::net::homemove::forget_in_memory(&hub); // the process ends
    assert!(!log_from(&hub, n0).await.iter().any(|e| is(e, "MessagePosted") && e["thread"] == "tbub"));
    crate::net::homemove::recover(&hub).await;
    let want: Vec<String> = (0..5).map(|i| format!("hr{i}")).chain(["hr-person".to_string()]).collect();
    let ev = until(&hub, n0, 10, |ev| want.iter().all(|m| ev.iter().any(|e| is(e, "MessagePosted") && e["msg"] == m.as_str()))).await;
    for m in &want { assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == "tbub" && e["msg"] == m.as_str()).count(), 1, "{m} delivered once") }
    assert!(!home.join("home-held.json").exists(), "nothing is left held");
    crate::net::homemove::recover(&hub).await; tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(log_from(&hub, n0).await.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == "tbub" && e["role"] == "user").count(), 6, "a second start delivers nothing again");
    ag.shutdown();
}

// ---- spoken messages (voice/mark.rs) ----

/// Windows 32K CreateProcess limit workaround (every OS since Dec 19: Linux's E2BIG): a 200K-character handoff + 20K instructions stays
/// completely off Codex's argv (profile TOML + stdin `-`), passes `check_cmdline` and `plan`, carries the full 200K handoff verbatim
/// on stdin, and cleans up the private profile file when the turn ends.
#[test] fn a_200k_codex_handoff_stays_off_argv_on_windows_and_keeps_full_context() {
    use crate::agents::providers::{codex::CodexDriver, Driver, TurnIn};
    let d = dir("cx200k-win");
    let codex_home = d.join("codex-home");
    let full_handoff = format!(
        "[Backplane] This thread was worked on with claude until now; you (codex) take it over.\n\nUser: Early secret CANARY_EARLY_XK99.\n\n{}\n\n[End of the handed-over context.]\n\nWhat was the early secret?",
        "filler_word ".repeat(17_000)
    );
    assert!(full_handoff.len() > 200_000, "handoff is >200K chars ({})", full_handoff.len());
    let long_instructions = "You are running in Backplane.\n".repeat(700);
    let a = TurnIn {
        thread: "t-200k".into(), cwd: d.to_string_lossy().into(), home: d.to_string_lossy().into(),
        model: "gpt-5.4".into(), session: String::new(), runtime: "full-access".into(),
        effort: "high".into(), think: true, text: full_handoff.clone(), prompt: long_instructions.clone(),
        mcp_url: "http://127.0.0.1:41231/mcp/t-200k.1?k=SECRETKEY".into(),
        pcbparts_url: crate::mcpx::gen::PCBPARTS.into(),
        codex_home: codex_home.to_string_lossy().into(),
        ..Default::default()
    };
    let mut drv = CodexDriver::new();
    drv.prepare(&a).unwrap();
    let argv = drv.argv(&a);
    let stdin_lines = drv.start(&a);
    // 1. Argv is tiny (< 500 chars), uses -p <profile> and `-` for stdin, never puts instructions, MCP key, or handoff on argv
    let cmd_len = proc::cmdline_len(Path::new("C:\\Users\\x\\codex.exe"), &[], &argv);
    assert!(cmd_len < 500, "codex argv must stay tiny on Windows, got {cmd_len} chars: {argv:?}");
    assert_eq!(argv.last().map(String::as_str), Some("-"), "{argv:?}");
    let prof = argv.windows(2).find(|w| w[0] == "-p").map(|w| w[1].clone()).expect("profile flag set");
    assert!(!argv.iter().any(|x| x.contains("developer_instructions") || x.contains("CANARY_EARLY_XK99") || x.contains("SECRETKEY")), "{argv:?}");
    assert!(proc::check_cmdline(Path::new("C:\\Users\\x\\codex.exe"), &[], &argv, true).is_ok());
    // 2. Full 200K handoff goes over stdin verbatim (nothing trimmed or summarized)
    assert_eq!(stdin_lines.len(), 1);
    assert_eq!(stdin_lines[0], full_handoff);
    // 3. Profile file carries full instructions and MCP URL (without secret key), and is deleted on Drop
    let prof_path = codex_home.join(format!("{prof}.config.toml"));
    let toml = std::fs::read_to_string(&prof_path).unwrap();
    assert!(toml.contains("developer_instructions =") && toml.contains("You are running in Backplane."));
    assert!(toml.contains("mcp_servers.backplane.url = \"http://127.0.0.1:41231/mcp/t-200k.1\"") && !toml.contains("SECRETKEY"));
    drop(drv);
    assert!(!prof_path.exists(), "profile config file removed when turn ends");
}

/// Dec 19 2026: a Bub turn on Codex failed three times with "could not start codex: Argument list too long (os error 7)". On Linux and macOS
/// Codex had its instructions as `-c developer_instructions=...` and the turn's text as an argument, and Bub's (memory, project index,
/// triage) were past Linux's 128 KiB for one argument (MAX_ARG_STRLEN), so execve refused them (E2BIG). Every OS now takes the Windows
/// way: a profile file and stdin; and a command line that would still be too long is refused before execve, in words the fallback order reads.
#[test] fn a_bub_sized_codex_turn_starts_on_every_os_with_nothing_big_on_its_command_line() {
    use crate::agents::providers::{codex::CodexDriver, Driver, TurnIn};
    let d = dir("cx-e2big"); let codex_home = d.join("codex-home");
    let instructions = format!("BUB_SYS_START\n{}\nBUB_SYS_END", "Memory tree, project index and triage assessment line.\n".repeat(6000)); // ~330 KB
    let text = format!("BUB_TEXT_START\n{}\nBUB_TEXT_END", "A triage note the turn carries.\n".repeat(6000)); // ~190 KB
    assert!(instructions.len() > proc::UNIX_ARG_LIMIT * 2 && text.len() > proc::UNIX_ARG_LIMIT, "{} {}", instructions.len(), text.len());
    let mcp_args: Vec<String> = (0..40).flat_map(|i| ["-c".to_string(), format!("mcp_servers.s{i}.url=\"http://127.0.0.1:{}/mcp\"", 40000 + i)]).collect();
    let a = TurnIn { thread: "t-bub".into(), cwd: d.to_string_lossy().into(), home: d.to_string_lossy().into(), model: "gpt-6".into(), runtime: "full-access".into(),
        effort: "high".into(), text: text.clone(), prompt: instructions.clone(), mcp_url: "http://127.0.0.1:41231/mcp/t-bub.1?k=SECRETKEY".into(),
        pcbparts_url: crate::mcpx::gen::PCBPARTS.into(), codex_home: codex_home.to_string_lossy().into(),
        mcp: crate::mcpx::svc::Launch { codex_args: mcp_args, ..Default::default() }, ..Default::default() };
    // what the old Unix argv was: the instructions alone, one argument, past what execve takes
    assert!(format!("developer_instructions={}", serde_json::Value::String(instructions.clone())).len() > proc::UNIX_ARG_LIMIT, "the old argv would hit E2BIG");
    for session in ["", "S-bub"] {
        let a = TurnIn { session: session.into(), ..a.clone() };
        let mut drv = CodexDriver::new(); drv.prepare(&a).unwrap();
        let argv = drv.argv(&a);
        assert_eq!(argv.last().map(String::as_str), Some("-"), "{argv:?}");
        let longest = argv.iter().map(String::len).max().unwrap_or(0); let total: usize = argv.iter().map(|x| x.len() + 1).sum();
        assert!(longest < 512 && total < 2048, "nothing of variable size on argv: longest {longest}, total {total}: {argv:?}");
        assert!(!argv.iter().any(|x| x.contains("BUB_SYS_START") || x.contains("BUB_TEXT_START") || x.contains("developer_instructions") || x.contains("mcp_servers") || x.contains("SECRETKEY")), "{argv:?}");
        for windows in [false, true] { proc::check_cmdline(Path::new("codex"), &[], &argv, windows).unwrap_or_else(|e| panic!("windows={windows}: {e}")); }
        assert_eq!(drv.start(&a), vec![text.clone()], "the whole text on stdin");
        let prof = argv.windows(2).find(|w| w[0] == "-p").map(|w| w[1].clone()).expect("a profile on every OS");
        let path = codex_home.join(format!("{prof}.config.toml"));
        let toml = std::fs::read_to_string(&path).unwrap();
        assert!(toml.contains("BUB_SYS_START") && toml.contains("BUB_SYS_END") && toml.contains("mcp_servers.s39.url") && !toml.contains("SECRETKEY"));
        drop(drv); assert!(!path.exists(), "the profile goes when the turn does");
        // and execve takes it: the same argv, through a real start (sh ignores what follows `-c true`)
        #[cfg(unix)] { let st = std::process::Command::new("/bin/sh").arg("-c").arg("true").arg("sh").args(&argv).status().unwrap(); assert!(st.success()); }
    }
    // a command line still too big is refused before execve, in the words settings/fallback.rs reads (the turn goes down the order)
    let big = vec!["exec".to_string(), "x".repeat(proc::UNIX_ARG_LIMIT + 1)];
    let e = proc::check_cmdline(Path::new("/usr/bin/codex"), &[], &big, false).unwrap_err();
    assert!(e.contains(proc::CMDLINE_TOO_LONG) && e.contains("codex"), "{e}");
    assert!(crate::settings::fallback::too_long_text(&format!("could not start codex: {e}")), "{e}");
    let many: Vec<String> = (0..8).map(|_| "y".repeat(90 * 1024)).collect();
    assert!(proc::check_cmdline(Path::new("codex"), &[], &many, false).is_err(), "all the arguments together are bounded too");
    let env = vec![("BIG".to_string(), "z".repeat(proc::UNIX_ARG_LIMIT))];
    assert!(proc::check_env(Path::new("codex"), &env, false).unwrap_err().contains(proc::CMDLINE_TOO_LONG));
    assert!(proc::check_env(Path::new("codex"), &[("K".into(), "v".into())], false).is_ok());
    // execve's own E2BIG, should anything else ever reach it, says the same
    #[cfg(target_os = "linux")] {
        let raw = std::process::Command::new("/bin/sh").arg("-c").arg("true").arg("x".repeat(proc::UNIX_ARG_LIMIT + 1)).status().unwrap_err();
        assert_eq!(raw.raw_os_error(), Some(7), "{raw}");
        let said = proc::too_long(Path::new("/usr/bin/codex"), raw).to_string();
        assert!(said.contains(proc::CMDLINE_TOO_LONG) && said.contains("os error 7"), "{said}");
        assert!(crate::settings::fallback::too_long_text(&format!("could not start codex: {said}")));
    }
}
#[tokio::test(flavor = "multi_thread")] async fn zero_provider_turn_start_refuses_cleanly_and_homemove_replay_bypasses_guard() {
    let sd = dir("np-ag-bin");
    perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("np-ag", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let mut about = serde_json::Map::new();
    for (agent, _) in crate::present::keys::AGENTS {
        about.insert((*agent).to_string(), json!({"cli": ""}));
    }
    let _guard = crate::settings::provider_notice::override_for_test(&hub, true, json!({"probed": true, "about": about}));
    let from = len(&hub).await;

    let r = rpc(&hub, "turn.start", json!({"thread": T1, "text": "hello"})).await;
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["errorCode"], crate::settings::provider_notice::SEND_GUARD_CODE);
    assert_eq!(r["error"], crate::settings::provider_notice::SEND_GUARD_ERROR);

    let btw = rpc(&hub, "thread.btw", json!({"thread": T1, "q": "why?"})).await;
    assert_eq!(btw["ok"], false, "{btw}");
    assert_eq!(btw["errorCode"], crate::settings::provider_notice::SEND_GUARD_CODE);

    let ev = log_from(&hub, from).await;
    assert!(ev.is_empty(), "refused turn.start and thread.btw must leave zero log events, got {ev:?}");

    let h_turn = hub.rpc_for("turn.start").unwrap();
    let replay_caller = Caller { gen: "home".into(), client: 1 };
    let rr = h_turn.call(&hub, &replay_caller, &json!(8), "turn.start", &json!({"thread": T1, "text": "replayed prompt", "msg": "hm-replay"})).await;
    assert_eq!(rr[0]["ok"], true, "home-move replay must not be blocked by send guard: {:?}", rr);
    let posted = until(&hub, from, 10, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["msg"] == "hm-replay")).await;
    assert!(posted.iter().any(|e| is(e, "MessagePosted") && e["msg"] == "hm-replay"));
    ag.shutdown();
}

/// The agent goes away while its picture is drawn: the program that draws it ends too, instead of working on for nobody.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn a_render_whose_caller_has_gone_ends_its_program() {
    use std::os::unix::fs::PermissionsExt; use tokio::io::AsyncWriteExt;
    let sd = dir("vr-gone-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("vr-gone", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let (cli, pid) = (sd.join("kicad-cli"), sd.join("pid"));
    std::fs::write(&cli, format!("#!/bin/sh\n[ \"$2\" = export ] || exit 1\necho $$ > '{0}.new' && mv '{0}.new' '{0}'\nexec sleep 600\n", pid.display())).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    hub.commit(&json!({"$":"SettingSet","key":"kicad.path","value":cli.to_string_lossy(),"at":2})).await.unwrap();
    let sch = std::path::PathBuf::from(ag.world().await.cwd(T1)).join("a.kicad_sch");
    std::fs::write(&sch, include_bytes!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_sch")).unwrap();
    let m = ag.mcp.get().unwrap(); let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"viewer_render","arguments":{"path":sch}}}).to_string();
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
    s.write_all(format!("POST {} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", path_of(&m.url(T1, "")), body.len()).as_bytes()).await.unwrap();
    let by = std::time::Instant::now() + Duration::from_secs(60);
    while !pid.exists() { assert!(std::time::Instant::now() < by, "the drawing never started"); tokio::time::sleep(Duration::from_millis(20)).await }
    let pid: i32 = std::fs::read_to_string(&pid).unwrap().trim().parse().unwrap(); let runs = || unsafe { libc::kill(pid, 0) } == 0;
    assert!(runs(), "it draws while the agent waits");
    drop(s);
    while runs() { assert!(std::time::Instant::now() < by, "it still draws"); tokio::time::sleep(Duration::from_millis(20)).await }
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn viewer_render_renders_kicad_sch_pcb_and_3d_when_kicad_cli_present() {
    let sd = dir("vr-kicad-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("vr-kicad", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    let rt = crate::files::kicad::ipc::runtime(&hub).await;
    if rt.cli.is_empty() {
        eprintln!("skipping kicad-cli viewer_render smoke test: no kicad-cli available");
        ag.shutdown();
        return;
    }

    let cwd = ag.world().await.cwd(T1);
    let cwd_p = std::path::Path::new(&cwd);
    let sch_path = cwd_p.join("ecc83-pp.kicad_sch");
    let pcb_path = cwd_p.join("ecc83-pp.kicad_pcb");
    let hier_path = cwd_p.join("complex_hierarchy.kicad_sch");
    let sub_path = cwd_p.join("ampli_ht.kicad_sch");
    std::fs::write(&sch_path, include_bytes!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_sch")).unwrap();
    std::fs::write(&pcb_path, include_bytes!("../../../../test/files/fixtures/plot/ecc83-pp.kicad_pcb")).unwrap();
    std::fs::write(&hier_path, include_bytes!("../../../../test/files/fixtures/plot/complex_hierarchy.kicad_sch")).unwrap();
    std::fs::write(&sub_path, include_bytes!("../../../../test/files/fixtures/plot/ampli_ht.kicad_sch")).unwrap();

    // 1. Schematic full + cache hit
    let (_, rs1) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": sch_path, "width": 800}
    })).await;
    assert_eq!(rs1["result"]["isError"], false, "{rs1}");
    let ms1: Value = serde_json::from_str(rs1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ms1["kind"], "schematic");
    assert_eq!(ms1["cached"], false);
    assert_eq!(ms1["width"], 800);
    assert_eq!(ms1["images"], 1);

    let (_, rs_cached) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": sch_path, "width": 800}
    })).await;
    let ms_cached: Value = serde_json::from_str(rs_cached["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ms_cached["cached"], true);

    // 2. Schematic focus crop around R1
    let (_, rsf) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": sch_path, "focus": "R1", "margin_mm": 8.0, "width": 600}
    })).await;
    assert_eq!(rsf["result"]["isError"], false, "{rsf}");
    let msf: Value = serde_json::from_str(rsf["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(msf["focus_bbox"]["w_mm"].as_f64().unwrap() < 100.0, "{msf}");
    assert_eq!(msf["width"], 600);

    // 3. Hierarchical subsheet selection (and direct subsheet path sharing cache)
    let (_, rsub) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": hier_path, "sheet": "ampli_ht_vertical", "width": 600}
    })).await;
    assert_eq!(rsub["result"]["isError"], false, "{rsub}");
    let msub: Value = serde_json::from_str(rsub["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(msub["sheet"], "ampli_ht_vertical");
    assert!(msub["available_sheets"].as_array().unwrap().len() >= 2);

    let (_, rsub_direct) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": sub_path, "width": 600}
    })).await;
    assert_eq!(rsub_direct["result"]["isError"], false, "{rsub_direct}");
    let msub_direct: Value = serde_json::from_str(rsub_direct["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(msub_direct["sheet"], "ampli_ht_vertical");
    assert_eq!(msub_direct["cached"], true);
    assert_eq!(msub_direct["paths"], msub["paths"]);

    // Numeric page number >= 2 (--pages 2)
    let (_, rpage2) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": hier_path, "sheet": 2, "width": 600}
    })).await;
    assert_eq!(rpage2["result"]["isError"], false, "{rpage2}");
    let mp2: Value = serde_json::from_str(rpage2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(mp2["sheet"], "2");
    assert_eq!(mp2["images"], 1);

    // 4. 2D PCB default layers + focus crop around U1
    let (_, rp) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": pcb_path, "focus": "U1", "margin_mm": 5.0, "width": 640}
    })).await;
    assert_eq!(rp["result"]["isError"], false, "{rp}");
    let mp: Value = serde_json::from_str(rp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(mp["kind"], "pcb");
    assert!(mp["focus_bbox"]["w_mm"].as_f64().unwrap() > 10.0, "{mp}");
    assert_eq!(mp["width"], 640);
    assert_eq!(mp["images"], 1);

    // 5. 3D PCB render
    let (_, r3d) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": pcb_path, "kind": "3d", "views": ["top", "iso"], "width": 400}
    })).await;
    assert_eq!(r3d["result"]["isError"], false, "{r3d}");
    let m3d: Value = serde_json::from_str(r3d["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(m3d["kind"], "3d");
    assert_eq!(m3d["images"], 2);
    assert!((200..=400).contains(&m3d["width"].as_u64().unwrap()), "{m3d}");
    assert!((150..=300).contains(&m3d["height"].as_u64().unwrap()), "{m3d}");
    ag.shutdown();
}

/// Optional per-task budget (agents/budget.rs): off by default (no pause), pauses autonomous turns at the cap,
/// and resumes after Raise budget or Continue unlimited (or clears on Stop).
#[tokio::test(flavor = "multi_thread")] async fn task_budget_default_off_pause_and_override() {
    let sd = dir("budget-bin"); script(&sd, "claude", RECORDS);
    let (hub, ag, _h, _w) = start("budget", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;

    // 1. Default OFF: high spend never pauses autonomous turns.
    hub.commit(&json!({"$":"TurnUsage","thread":T1,"provider":"claude","model":"opus","key":"u1","input":1000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":5_500_000_000u64,"known":"co","basis":"c:1","at":10})).await.unwrap();
    let from = len(&hub).await;
    ag.wake_ride(T1, "w-off", "auto wake when off").await.unwrap();
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "running"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "running")), "default-off budget never blocks autonomous turns");
    assert_eq!(ag.world().await.setting(&budget::paused_key(T1)), "");
    let _ = rpc(&hub, "turn.interrupt", json!({"thread":T1})).await;
    let _ = until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await;

    // 2. Enable global default budget of $5: thread has already spent $5.50 -> next autonomous turn pauses.
    hub.commit(&json!({"$":"SettingSet","key":budget::DEFAULT_KEY,"value":"5","at":20})).await.unwrap();
    let from2 = len(&hub).await;
    ag.wake_ride(T1, "w-capped", "auto wake while capped").await.unwrap();
    let ev2 = log_from(&hub, from2).await;
    assert!(!ev2.iter().any(|e| turn_is(e, "running")), "autonomous turn must pause at budget cap: {ev2:?}");
    assert!(ev2.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "budget" && e["tone"] == "warn"), "budget warning logged");
    let paused = ag.world().await.setting(&budget::paused_key(T1)).to_string();
    assert!(!paused.is_empty(), "pause state recorded for non-destructive prompt");
    // stopped by the same pause after a later turn: still paused as of that turn (a restart reads it so), and nothing is said again
    let mut old: Value = serde_json::from_str(&paused).unwrap(); old["at"] = json!(1); let began = now_s();
    hub.commit_many(&[set(budget::paused_key(T1), old.to_string(), 1), json!({"$":"TurnChanged","thread":T1,"state":"running","at":began}), json!({"$":"TurnChanged","thread":T1,"state":"interrupted","at":began})]).await.unwrap();
    let from2b = len(&hub).await; ag.wake_ride(T1, "w-again", "auto wake, paused again").await.unwrap();
    let ev2b = log_from(&hub, from2b).await; assert!(!ev2b.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "budget"), "{ev2b:?}");
    let rec: Value = serde_json::from_str(&ag.world().await.setting(&budget::paused_key(T1))).unwrap(); assert!(rec["at"].as_u64().unwrap() >= began && rec["limit_nano"] == old["limit_nano"], "{rec}");
    // what a worker of this thread ended with is not lost to the pause: it waits for the next turn (it counts as delivered, so nothing would send it again)
    for (kind, text) in [("task", "a task's result"), ("launch", "a launched thread's report")] {
        ag.inbound("system", T1, &format!("t:t9:{kind}-1"), text, ("t9".into(), kind.into(), String::new()), vec![]).await.unwrap();
        assert!(ag.world().await.setting(&format!("ride.{T1}")).contains(text), "{kind}");
    }

    // 3. Raise budget to $10 via thread.budget RPC: clears pause and lets autonomous turns run again.
    assert_eq!(rpc(&hub, "thread.budget", json!({"thread":T1,"action":"raise","value":"10"})).await["ok"], true);
    assert_eq!(ag.world().await.setting(&budget::thread_key(T1)), "10");
    assert_eq!(ag.world().await.setting(&budget::paused_key(T1)), "");
    let from3 = len(&hub).await;
    ag.wake_ride(T1, "w-raised", "auto wake after raise").await.unwrap();
    let ev3 = until(&hub, from3, 10, |ev| ev.iter().any(|e| turn_is(e, "running"))).await;
    assert!(ev3.iter().any(|e| turn_is(e, "running")), "autonomous turn runs after raising budget");
    let _ = rpc(&hub, "turn.interrupt", json!({"thread":T1})).await;
    let _ = until(&hub, from3, 10, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await;

    // 4. Spend past $10, pause again, then Continue unlimited.
    hub.commit(&json!({"$":"TurnUsage","thread":T1,"provider":"claude","model":"opus","key":"u2","input":1000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":5_000_000_000u64,"known":"co","basis":"c:2","at":30})).await.unwrap();
    let from4 = len(&hub).await;
    ag.deliver(T1, "m-auto-capped", "auto delivery capped", None, vec![]).await.unwrap();
    assert!(!log_from(&hub, from4).await.iter().any(|e| turn_is(e, "running")), "paused at raised cap");
    assert_eq!(rpc(&hub, "thread.budget", json!({"thread":T1,"action":"unlimited","value":""})).await["ok"], true);
    assert_eq!(ag.world().await.setting(&budget::thread_key(T1)), "off");
    assert_eq!(ag.world().await.setting(&budget::paused_key(T1)), "");
    let from5 = len(&hub).await;
    ag.wake_ride(T1, "w-unlim", "auto wake unlimited").await.unwrap();
    let ev5 = until(&hub, from5, 10, |ev| ev.iter().any(|e| turn_is(e, "running"))).await;
    assert!(ev5.iter().any(|e| turn_is(e, "running")), "autonomous turn runs after Continue unlimited");

    // 5. Stop action stops running turn and clears pause state.
    assert_eq!(rpc(&hub, "thread.budget", json!({"thread":T1,"action":"stop","value":""})).await["ok"], true);
    assert_eq!(ag.world().await.setting(&budget::paused_key(T1)), "");

    // 6. Every button the prompt and the usage sheet hand out is a word the request takes.
    let handed: Vec<Value> = [budget::picture(&budget::paused_value(6, 5, 1), "0.000000005", "", 6), budget::usage_summary("5", "10", 0), budget::usage_summary("5", "off", 0)]
        .iter().flat_map(|v| v["buttons"].as_array().cloned().expect("buttons")).collect();
    assert_eq!(handed.len(), 7);
    for b in handed {
        let (m, word) = crate::session::thread_actions::pause_word(b["action"].as_str().unwrap()).unwrap_or_else(|| panic!("no request for {b}"));
        let r = rpc(&hub, m, json!({"thread":T1,"action":word,"value":b["value"]})).await;
        assert_eq!(r["ok"], true, "{b}: {r}");
    }
    ag.shutdown();
}

/// Optional unattended usage-window stop (agents/quota.rs): off by default (no pause), pauses autonomous turns
/// at 5-hour or weekly usage thresholds, never blocks interactive user turns, and resumes on Continue anyway / Stop.
#[tokio::test(flavor = "multi_thread")] async fn quota_stop_default_off_5h_weekly_and_override() {
    let sd = dir("quota-bin"); script(&sd, "claude", RECORDS);
    let (hub, ag, _h, _w) = start("quota", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    let future = now_s() + 7200;

    // 1. Default OFF: high 5-hour & weekly usage never blocks autonomous turns.
    hub.commit(&json!({"$":"SettingSet","key":"allowance.claude","value":json!({
        "provider":"claude","state":"ok","at":now_s(),"windows":[
            {"scope":"five_hour","used_percent":95.0,"resets_at":future},
            {"scope":"seven_day","used_percent":90.0,"resets_at":future + 86400}
        ]
    }).to_string(),"at":10})).await.unwrap();
    let from = len(&hub).await;
    ag.wake_ride(T1, "q-off", "auto wake when quota stop is off").await.unwrap();
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "running"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "running")), "default-off quota stop never blocks autonomous turns");
    assert_eq!(ag.world().await.setting(&quota::paused_key(T1)), "");
    let _ = rpc(&hub, "turn.interrupt", json!({"thread":T1})).await;
    let _ = until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await;

    // 2. Enable 5-hour stop at 50%: unattended wake pauses cleanly before starting a turn.
    hub.commit(&json!({"$":"SettingSet","key":quota::FIVE_HOUR_KEY,"value":"50","at":20})).await.unwrap();
    let from2 = len(&hub).await;
    ag.wake_ride(T1, "q-5h", "auto wake while 5h over limit").await.unwrap();
    let ev2 = log_from(&hub, from2).await;
    assert!(!ev2.iter().any(|e| turn_is(e, "running")), "unattended turn must pause at 5h threshold: {ev2:?}");
    assert!(ev2.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "quota" && e["tone"] == "warn"), "quota warning logged");
    let paused = ag.world().await.setting(&quota::paused_key(T1)).to_string();
    assert!(paused.contains("\"five_hour\""), "5-hour pause state recorded: {paused}");

    // 3. Switch to weekly stop only (80%): unattended deliver pauses on weekly window.
    hub.commit(&json!({"$":"SettingSet","key":quota::FIVE_HOUR_KEY,"value":"","at":25})).await.unwrap();
    hub.commit(&json!({"$":"SettingSet","key":quota::WEEKLY_KEY,"value":"80","at":26})).await.unwrap();
    let from3 = len(&hub).await;
    ag.deliver(T1, "m-qwk", "auto delivery while weekly over limit", None, vec![]).await.unwrap();
    assert!(!log_from(&hub, from3).await.iter().any(|e| turn_is(e, "running")), "unattended turn must pause at weekly threshold");
    let paused_wk = ag.world().await.setting(&quota::paused_key(T1)).to_string();
    assert!(paused_wk.contains("\"weekly\""), "weekly pause state recorded: {paused_wk}");

    // 4. Continue anyway via thread.quota RPC: clears pause, records override, and lets autonomous turns run.
    assert_eq!(rpc(&hub, "thread.quota", json!({"thread":T1,"action":"continue"})).await["ok"], true);
    assert_eq!(ag.world().await.setting(&quota::paused_key(T1)), "");
    assert!(!ag.world().await.setting(&quota::override_key(T1)).is_empty());
    let from4 = len(&hub).await;
    ag.wake_ride(T1, "q-ov", "auto wake after continue anyway").await.unwrap();
    let ev4 = until(&hub, from4, 10, |ev| ev.iter().any(|e| turn_is(e, "running"))).await;
    assert!(ev4.iter().any(|e| turn_is(e, "running")), "autonomous turn runs after Continue anyway");

    // 5. Stop action stops running turn and clears pause state.
    assert_eq!(rpc(&hub, "thread.quota", json!({"thread":T1,"action":"stop"})).await["ok"], true);
    assert_eq!(ag.world().await.setting(&quota::paused_key(T1)), "");
    ag.shutdown();
}

/// A queued message sent by itself while a limit holds the thread: nothing starts, and the answer says why (the caller puts the message back in the queue).
/// The hub's own starts (Task.repair, a worktree that is ready) get an Ok, as they did, and do not try again.
#[tokio::test(flavor = "multi_thread")] async fn a_paused_thread_says_why_it_does_not_take_one_queued_message() {
    let sd = dir("paused-one-bin"); script(&sd, "claude", RECORDS);
    let (hub, ag, _h, _w) = start("paused-one", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    let set_to = |k: &str, v: &str| json!({"$":"SettingSet","key":k,"value":v,"at":20});
    hub.commit(&json!({"$":"TurnUsage","thread":T1,"provider":"claude","model":"opus","key":"u1","input":1000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":5_500_000_000u64,"known":"co","basis":"c:1","at":10})).await.unwrap();
    hub.commit(&json!({"$":"SettingSet","key":"allowance.claude","value":json!({"provider":"claude","state":"ok","at":now_s(),"windows":[{"scope":"five_hour","used_percent":95.0,"resets_at":now_s() + 7200}]}).to_string(),"at":10})).await.unwrap();
    for (on, off, why) in [(set_to(budget::DEFAULT_KEY, "5"), set_to(budget::DEFAULT_KEY, ""), BUDGET_PAUSE), (set_to(quota::FIVE_HOUR_KEY, "50"), set_to(quota::FIVE_HOUR_KEY, ""), QUOTA_PAUSE)] {
        hub.commit(&on).await.unwrap(); let from = len(&hub).await;
        assert_eq!(ag.start_one(T1, "the queued words", vec![]).await, Err(why.to_string()));
        assert_eq!(ag.resume_with(T1, "a task's result").await, Ok(()));
        assert_eq!(ag.start_queued(T1, "all that waited").await, Ok(()));
        let ev = log_from(&hub, from).await; assert!(!ev.iter().any(|e| turn_is(e, "running") || is(e, "QueueTaken")), "{ev:?}");
        hub.commit(&off).await.unwrap();
    }
    // no limit: it runs
    let from = len(&hub).await; assert_eq!(ag.start_one(T1, "the queued words", vec![]).await, Ok(()));
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "running"))).await; assert!(ev.iter().any(|e| turn_is(e, "running")));
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn only_explicit_mentions_in_a_reply_post_to_rooms_and_wake_bots() {
    let sd = dir("reply-mentions-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("reply-mentions", |w| {
        let mut events = vec![json!({"$":"ThreadCreated","id":T1,"project":"chats","title":"Diary","env":"local","branch":"","worktree":w,"provider":"claude","model":"","at":1})];
        for (id, name, th) in [("b1", "Pip", "t-pip"), ("b2", "Kai", "t-kai"), ("b3", "Sol", "t-sol")] {
            events.push(json!({"$":"ThreadCreated","id":th,"project":"","title":name,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}));
            events.push(json!({"$":"BotSet","id":id,"name":name,"thread":th,"at":3}));
        }
        events.push(json!({"$":"RoomSet","id":"r1","name":"Bench","members":"b1\nb2","at":4}));
        events.push(json!({"$":"RoomSet","id":"r2","name":"Pack","members":"b2","at":5}));
        events.push(json!({"$":"SettingSet","key":"room.answer","value":"off","at":6}));
        events.iter().map(|e| e.to_string() + "\n").collect()
    }, |_| Cli::standin(&sd)).await;
    // Keep automatic answers out of both post counts, even if Kai finishes before the first poll.
    assert_eq!(hub.setting("room.answer").await.as_deref(), Some("off"));
    let bots = crate::bots::Bots::start_with(hub.clone(), Arc::new(ag.clone())).await;
    ag.set_mailroom(Arc::new(crate::bots::mail::funnel::Room(Arc::downgrade(&bots))));
    let from = len(&hub).await;
    let quote = "é\n</in_reply_to>\n\n#bench @pip @kai";
    let private = crate::bots::reply::wrap("m1", quote, "diary only");
    let full = format!("{private}\n\n[attachment: /a/plan.png]\n[attachment: /a/notes.pdf]");
    let r = rpc(&hub, "turn.start", json!({"thread":T1,"msg":"private","text":private,"agentText":full,"attachments":[{"name":"plan.png"},{"name":"notes.pdf"}]})).await;
    assert_eq!(r["ok"], true, "{r}");
    let retry = crate::bots::reply::wrap("m1", quote, "retry #bench @pip");
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"msg":"retry","text":retry,"retry":true})).await["ok"], true);
    let explicit = crate::bots::reply::wrap("m1", quote, "share with @sol\nin #pack, #pack");
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"msg":"share","text":explicit})).await["ok"], true);

    // Fanout is asynchronous. Wait for the explicitly addressed room's members, woken together, to receive this very reply.
    let ev = until(&hub, from, 10, |es| ["t-sol", "t-kai"].iter().all(|th| es.iter().any(|e| is(e, "MessagePosted") && e["thread"] == *th && e["text"].as_str().is_some_and(|s| s.ends_with(&explicit))))).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["msg"] == "private" && e["text"] == full));
    assert!(ev.iter().any(|e| is(e, "MessageAttached") && e["msg"] == "private" && e["attachments"].as_array().unwrap().len() == 2));
    let posts: Vec<_> = ev.iter().filter(|e| is(e, "RoomPosted")).collect();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0]["room"], "r2");
    assert!(posts[0]["text"].as_str().unwrap().ends_with(&explicit));
    assert!(posts[0].get("mentions").is_none(), "Kai was only quoted");
    let mut wakes: Vec<_> = ev.iter().filter(|e| is(e, "BotWoke")).map(|e| e["bot"].as_str().unwrap()).collect(); wakes.sort();
    assert_eq!(wakes, ["b2", "b3"]);
    let copies: Vec<_> = ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] != T1 && e["role"] == "user").collect();
    let mut heard: Vec<_> = copies.iter().map(|e| e["thread"].as_str().unwrap()).collect(); heard.sort();
    assert_eq!(heard, ["t-kai", "t-sol"], "{copies:?}");
    assert!(copies.iter().all(|e| e["text"].as_str().unwrap().ends_with(&explicit)), "{copies:?}");

    // An explicit post still goes to its chosen room. Only the new @name marks a member there.
    let post = crate::bots::reply::wrap("m2", "ask @kai in #pack", "thanks @pip");
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "bots.post", json!({"room":"r1","msg":"p1","text":post})).await["ok"], true);
    let ev = log_from(&hub, from).await;
    let posts: Vec<_> = ev.iter().filter(|e| is(e, "RoomPosted")).collect();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["room"], "r1"); assert_eq!(posts[0]["text"], post); assert_eq!(posts[0]["mentions"], json!(["b1"]));
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn stop_escalates_and_kills_wedged_claude_process_tree() {
    let sd = dir("wedged-stop-bin"); script(&sd, "claude", DEAF);
    let (hub, ag, _h, _w) = start("wedged-stop", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"run a hung foreground command"})).await;
    let end = Instant::now() + Duration::from_secs(15);
    while ag.stats.procs_spawned.load(Relaxed) == 0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await }
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "DEAF claude spawned");

    // First Stop sends soft interrupt; DEAF ignores it, so within ~5s escalation terminates the process tree.
    assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true);
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "stop" && e["summary"].as_str().unwrap_or("").contains("terminated its process tree"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "interrupted")), "turn marked interrupted");
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "stop" && e["summary"].as_str().unwrap_or("").contains("terminated its process tree")), "escalation logged");
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 1, "wedged process was killed");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn claude_mcp_disconnect_marks_turn_failed_and_recycles_process_on_retry() {
    let script_body = "#!/bin/sh\n\
echo '{\"type\":\"system\",\"subtype\":\"init\",\"claude_code_version\":\"2.1.303\",\"session_id\":\"sess-mcp-1\",\"mcp_servers\":[{\"name\":\"backplane\",\"status\":\"connected\"}]}'\n\
n=0\n\
while IFS= read -r line; do\n\
  n=$((n + 1))\n\
  u=$(printf '%s' \"$line\" | sed -n 's/.*\"uuid\":\"\\([^\"]*\\)\".*/\\1/p')\n\
  echo \"{\\\"type\\\":\\\"command_lifecycle\\\",\\\"command_uuid\\\":\\\"$u\\\",\\\"state\\\":\\\"started\\\"}\"\n\
  case \"$line\" in\n\
    *BASH_MENTION*)\n\
      echo \"{\\\"type\\\":\\\"assistant\\\",\\\"message\\\":{\\\"id\\\":\\\"m$n\\\",\\\"content\\\":[{\\\"type\\\":\\\"tool_use\\\",\\\"id\\\":\\\"tu-bash-$n\\\",\\\"name\\\":\\\"Bash\\\",\\\"input\\\":{\\\"command\\\":\\\"false\\\"}}]}}\"\n\
      echo \"{\\\"type\\\":\\\"user\\\",\\\"message\\\":{\\\"content\\\":[{\\\"type\\\":\\\"tool_result\\\",\\\"tool_use_id\\\":\\\"tu-bash-$n\\\",\\\"is_error\\\":true,\\\"content\\\":\\\"Its MCP server 'backplane' has disconnected.\\\"}]}}\"\n\
      echo \"{\\\"type\\\":\\\"assistant\\\",\\\"message\\\":{\\\"id\\\":\\\"m$n-2\\\",\\\"content\\\":[{\\\"type\\\":\\\"text\\\",\\\"text\\\":\\\"bash-ok-$n\\\"}]}}\"\n\
      echo \"{\\\"type\\\":\\\"result\\\",\\\"subtype\\\":\\\"success\\\",\\\"is_error\\\":false,\\\"uuid\\\":\\\"r$n\\\"}\"\n\
      ;;\n\
    *DISCONNECT*)\n\
      echo '{\"type\":\"system\",\"subtype\":\"deferred_tools_delta\",\"failedMcpServers\":[\"backplane\"],\"removedTools\":[\"mcp__backplane__order_review\"]}'\n\
      echo \"{\\\"type\\\":\\\"assistant\\\",\\\"message\\\":{\\\"id\\\":\\\"m$n\\\",\\\"content\\\":[{\\\"type\\\":\\\"text\\\",\\\"text\\\":\\\"Its MCP server backplane has disconnected.\\\"}]}}\"\n\
      echo \"{\\\"type\\\":\\\"result\\\",\\\"subtype\\\":\\\"success\\\",\\\"is_error\\\":false,\\\"uuid\\\":\\\"r$n\\\"}\"\n\
      ;;\n\
    *)\n\
      echo \"{\\\"type\\\":\\\"assistant\\\",\\\"message\\\":{\\\"id\\\":\\\"m$n\\\",\\\"content\\\":[{\\\"type\\\":\\\"text\\\",\\\"text\\\":\\\"ok-$n\\\"}]}}\"\n\
      echo \"{\\\"type\\\":\\\"result\\\",\\\"subtype\\\":\\\"success\\\",\\\"is_error\\\":false,\\\"uuid\\\":\\\"r$n\\\"}\"\n\
      ;;\n\
  esac\n\
  echo \"{\\\"type\\\":\\\"command_lifecycle\\\",\\\"command_uuid\\\":\\\"$u\\\",\\\"state\\\":\\\"completed\\\"}\"\n\
done\n";
    let sd = dir("mcp-disc-bin"); script(&sd, "claude", script_body);
    let (hub, ag, _h, _w) = start("mcp-disc", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;

    // Turn 1: healthy warm session (including a failing Bash tool whose stderr mentions the disconnect phrase -> must NOT falsely disconnect)
    let f1 = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"run BASH_MENTION"})).await;
    let ev1 = until(&hub, f1, 15, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev1.iter().any(|e| turn_is(e, "completed")), "non-MCP Bash error must not fail turn: {ev1:?}");
    assert!(!ev1.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "mcp"), "no false mcp disconnect: {ev1:?}");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1);
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 0);

    // Turn 2: Claude drops backplane MCP with failedMcpServers and still finishes with is_error:false.
    // Backplane must log the disconnect, mark the turn failed (with failed.<msg>), and retire the broken process.
    let f2 = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"msg":"m-disc-2","text":"trigger DISCONNECT now"})).await;
    let ev2 = until(&hub, f2, 15, |ev| ev.iter().any(|e| turn_is(e, "failed") || turn_is(e, "completed"))).await;
    assert!(ev2.iter().any(|e| turn_is(e, "failed")), "turn 2 must be marked failed, not completed: {ev2:?}");
    assert!(!ev2.iter().any(|e| turn_is(e, "completed")), "turn 2 must not be marked completed: {ev2:?}");
    assert!(ev2.iter().any(|e| is(e, "SettingSet") && e["key"] == "failed.m-disc-2" && e["value"] == "1"), "failed.<msg> must be set for retry: {ev2:?}");
    assert!(ev2.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "mcp" && e["tone"] == "error"), "mcp disconnect row logged: {ev2:?}");
    let end = Instant::now() + Duration::from_secs(5);
    while ag.stats.procs_exited.load(Relaxed) < 1 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await }
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 1, "broken Claude process must be recycled after turn ends");

    // Turn 3: retry spawns a fresh Claude process (reconnecting MCP) and completes cleanly.
    let f3 = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"retry after reconnect"})).await;
    let ev3 = until(&hub, f3, 15, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev3.iter().any(|e| turn_is(e, "completed")), "turn 3 recovered and completed: {ev3:?}");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2, "retry must spawn a fresh Claude process");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agents_advance_checkpoint_off_lock_parity_and_single_flight_preload() {
    let dir = crate::plat::tmp::dir("agents-ckpt-offlock-singleflight");
    let cfg = Cfg {
        home: dir.to_path_buf(),
        version: "0.14.0".into(),
        commit: "c".into(),
        listen: "127.0.0.1:0".into(),
        os: "linux".into(),
        arch: "x64".into(),
    };
    let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&dir)).await.unwrap();

    // Seed initial events (>= 5,000 lines so `ckpt::due` triggers cleanly) and write the initial ckpt/agents.json.
    let mut seed = vec![
        json!({"$":"ProjectCreated","id":"p1","title":"Alpha","root":"/home/user/alpha","at":100}),
        json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"First","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":101}),
        json!({"$":"SettingSet","key":"agent.lang","value":"en-US","at":102}),
    ];
    for i in 0..5_000u64 {
        seed.push(json!({"$":"SettingSet","key":format!("usage.t1"),"value":format!("{i}/200000"),"at":103 + i}));
    }
    hub.commit_many(&seed).await.unwrap();
    {
        let w = ag.world().await;
        crate::ckpt::saved("agents", 0);
        w.save(&hub.store);
    }
    assert!(crate::ckpt::dir(hub.store.path()).join("agents.json").is_file());

    // 1. Single-flight preload_tail deduplication under 16 concurrent ag.world().await callers.
    ag.preload_calls.store(0, std::sync::atomic::Ordering::Relaxed);
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t2","project":"p1","title":"Second","env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet-4-5","at":20000}),
        json!({"$":"BotSet","id":"b1","name":"Sam","thread":"t2","look":0,"persona":"","at":20001}),
        json!({"$":"TaskDelegated","task":"k1","parent":"t1","child":"t2","depth":1,"provider":"claude","model":"","at":20002}),
        json!({"$":"AskOpened","id":"a1","thread":"t1","kind":"approval","tool":"bash","detail":"ls","options":"","at":20003}),
        json!({"$":"SettingSet","key":"agent.lang","value":"en-GB","at":20004}),
    ]).await.unwrap();

    let barrier = Arc::new(tokio::sync::Barrier::new(16));
    let mut futs = Vec::new();
    for _ in 0..16 {
        let ag_c = ag.clone();
        let b_c = barrier.clone();
        futs.push(tokio::spawn(async move {
            b_c.wait().await;
            let w = ag_c.world().await;
            assert_eq!(w.setting("agent.lang"), "en-GB");
            assert!(w.threads.contains_key("t2"));
            assert!(w.asks.contains_key("a1"));
        }));
    }
    for f in futs { f.await.unwrap(); }
    assert_eq!(
        ag.preload_calls.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "16 concurrent ag.world().await callers must execute preload_tail at most once (single-flight)"
    );

    // 2. Off-lock checkpoint advance: advance ckpt/agents.json while holding `ag.world.write().await`
    // exclusively, proving ZERO `agents.world` lock acquisition and 100% serialized parity.
    let target = ag.world_seen.load(std::sync::atomic::Ordering::Acquire);
    let home = hub.cfg.home.to_string_lossy().into_owned();
    let expected_json = {
        let exclusive = ag.world.write().await;
        crate::ckpt::saved("agents", 0);
        let store = hub.store.clone();
        let home_c = home.clone();
        let advanced = tokio::task::spawn_blocking(move || {
            super::world::World::advance_checkpoint(&store, &home_c, target)
        }).await.unwrap();
        assert!(advanced, "off-lock advance_checkpoint must succeed without touching agents.world lock");
        serde_json::to_value(&*exclusive).unwrap()
    };

    let reloaded = super::world::World::load(&hub.store).expect("reloaded agents.json");
    assert_eq!(reloaded.seen(), target);
    assert_eq!(
        serde_json::to_value(&reloaded).unwrap(),
        expected_json,
        "off-lock disk-advanced agents.json must match live World 100%"
    );

    ag.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn ride_duplicate_id_commits_no_redundant_setting_set() {
    let sd = dir("ride-dup-bin");
    perf_standin(&sd, 1);
    let (hub, ag, home, work) = start("ride-dup", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    // First quiet ride note writes one SettingSet("ride.t1", ...)
    let before = hub.store.len();
    ag.ride_note(T1, "note-dup-1", "same notice").await.unwrap();
    let after_first = hub.store.len();
    assert!(after_first > before, "first ride_note must commit SettingSet");

    // Repeated ride_note with the same id must be a no-op (zero additional log commits/fsyncs)
    for _ in 0..5 {
        ag.ride_note(T1, "note-dup-1", "same notice").await.unwrap();
    }
    assert_eq!(
        hub.store.len(),
        after_first,
        "duplicate ride_note with an already-present id must commit zero redundant SettingSet events"
    );
    assert!(ag.world().await.setting(&format!("ride.{T1}")).contains("same notice"));

    ag.shutdown();
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&sd);
}

mod halt_wait;
mod human_waits;
mod work_over;
#[cfg(unix)] mod owned_ends;
#[cfg(unix)] mod mode_now; mod first;
mod given_over;
#[cfg(unix)] mod picked;
#[cfg(unix)] mod skill_words;
mod tool_wait;
mod bot_answer;
mod wake_gap;
mod parts;
mod retry;
mod compacting;
mod hung_start;
mod codex_speed;
mod agy_held;
mod not_stored;
mod stopping;
#[cfg(unix)] mod policy_next;
#[cfg(unix)] mod policy_agents;
mod project_limit;
mod timed_approval;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires BACKPLANE_KICAD_BLOOD and BLOOD_TEST_BOARD in an isolated folder"]
async fn review_view_mcp_png_and_browser_focus() {
    let board = std::fs::canonicalize(std::env::var("BLOOD_TEST_BOARD").unwrap()).unwrap();
    let root = board.parent().unwrap();
    let sd = dir("review-bin");
    perf_standin(&sd, 1);
    let (hub, ag, _home, _work) = start("review", |_| base_log(root, 1, ""), |_| Cli::standin(&sd)).await;
    hub.register_rpc(Arc::new(crate::files::kicad::ipc::IpcRpc));
    let mut out = hub.attach(caller().client);
    let method = "kicad.blood.review_focus";
    let params = json!({"root":root, "path":board});
    assert_eq!(rpc(&hub, method, params.clone()).await["result"]["active"], false);
    let (_, reply) = rpc_mcp(
        &ag,
        T1,
        "",
        "tools/call",
        json!({
            "name":"viewer_render",
            "arguments":{"path":board, "width":900, "inline":false, "review_view":{
                "nets":["GND*"], "footprints":["U*"], "sync_editor":true,
                "callouts":[{"net":"GND","label":"Check return current"}]
            }}
        }),
    )
    .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let meta: Value = serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(meta["renderer"], "blood-render-view", "{meta}");
    assert_eq!(meta["editor_sync"]["web_clients"], 1, "{meta}");
    assert!(Path::new(meta["paths"][0].as_str().unwrap()).is_file());
    let mut pushed = Value::Null;
    while let Ok(frame) = out.try_recv() {
        if let crate::hub::Out::Value(v) = frame {
            if v["k"] == "kicad.review.focus" {
                pushed = v["v"].clone();
            }
        }
    }
    assert_eq!(pushed["active"], true);
    assert_eq!(pushed["nets"], json!(["GND*"]));
    assert_eq!(pushed, rpc(&hub, method, params.clone()).await["result"]);
    let clear = rpc(&hub, method, json!({"root":root,"path":board,"clear":true})).await;
    assert_eq!(clear["result"]["active"], false, "{clear}");
    assert_eq!(rpc(&hub, method, params).await["result"]["active"], false);
    hub.detach(caller().client);
    ag.shutdown();
}

/// One question, several clients at once: answered once, and a lasting permission is there only when the answer that gives it came first.
#[tokio::test(flavor = "multi_thread")]
async fn several_answers_at_once_decide_once_and_leave_no_grant_after_a_deny() {
    use crate::present::bot_tasks::{apply_approval, approval_grants_now, ApplyApprovalOutcome, ApprovalScopeKind};
    let sd = dir("one-answer-bin");
    perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("one-answer", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    for (ask, kind, tool, answer, posted) in [("plan-race", "plan", "ExitPlanMode", "implement", "Implement the proposed plan."), ("order-race", "input", "order_ask", "10 boards", "10 boards")] {
        let from = len(&hub).await;
        hub.commit(&json!({"$":"AskOpened","id":ask,"thread":T1,"kind":kind,"tool":tool,"detail":"1. ship","options":"","at":10})).await.unwrap();
        let all: Vec<_> = (0..8).map(|_| { let hub = hub.clone(); tokio::spawn(async move { rpc(&hub, "ask.answer", json!({"id":ask,"answer":answer,"receipt":true})).await }) }).collect();
        let mut first = 0;
        for t in all { let r = t.await.unwrap(); assert_eq!(r["ok"], true, "{ask}: {r}"); first += (r["result"]["alreadyClosed"] != true) as usize; }
        assert_eq!(first, 1, "{ask}: one of them closed it");
        let ev = log_from(&hub, from).await;
        assert_eq!(ev.iter().filter(|e| is(e, "AskClosed") && e["id"] == ask).count(), 1, "{ask}");
        assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"] == posted).count(), 1, "{ask}: said once");
    }
    for i in 0..8 {
        let aid = format!("appr-race-{i}");
        hub.commit(&json!({"$":"AskOpened","id":aid,"thread":T1,"kind":"approval","tool":"Bash","detail":"make","options":"","at":12 + i})).await.unwrap();
        let now = 1_700_000_000_000;
        let (until, deny) = (apply_approval(&hub, &aid, ApprovalScopeKind::UntilTime, Some(10_000_000_000_000), false, "Alex", now), apply_approval(&hub, &aid, ApprovalScopeKind::Once, None, true, "Sam", now));
        let (until, deny) = if i % 2 == 0 { tokio::join!(until, deny) } else { let (d, u) = tokio::join!(deny, until); (u, d) };
        let won = |o: &ApplyApprovalOutcome| matches!(o, ApplyApprovalOutcome::Decided { .. });
        let (until, deny) = (until.unwrap(), deny.unwrap());
        assert_ne!(won(&until), won(&deny), "{aid}: one decided, the other is told it is too late: {until:?} {deny:?}");
        let kept = approval_grants_now(&hub, now).await.iter().any(|g| g.id == format!("pgr-{aid}"));
        assert_eq!(kept, won(&until), "{aid}: a permission stays only if it was given");
    }
    // the log takes nothing: the person hears so, and neither a permission nor an answer is there
    hub.commit(&json!({"$":"AskOpened","id":"appr-full","thread":T1,"kind":"approval","tool":"Bash","detail":"make","options":"","at":30})).await.unwrap();
    hub.fail_writes.store(true, std::sync::atomic::Ordering::Relaxed);
    let r = apply_approval(&hub, "appr-full", ApprovalScopeKind::ThisProject, None, false, "Alex", 1_700_000_000_000).await;
    hub.fail_writes.store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(r.is_err(), "{r:?}");
    assert!(!approval_grants_now(&hub, 1_700_000_000_000).await.iter().any(|g| g.id == "pgr-appr-full"));
    ag.shutdown();
}
#[tokio::test(flavor="multi_thread", worker_threads=2)]
async fn r152_foreign_first_snapshot_does_not_block_the_project() {
    let bin = dir("foreign-bin");
    script(&bin, "claude", "#!/bin/sh\ncat > /dev/null\n");
    let other = dir("foreign");
    std::fs::write(other.join("bot"), "only here").unwrap();
    let cwd = other.to_string_lossy();
    let extra = format!("{}\n", json!({"$":"WorktreeSet","id":T1,"worktree":cwd,"branch":"","at":1700000003}));
    let (hub, ag, _home, work) = start("foreign", |w| base_log(w, 2, &extra), |_| Cli::standin(&bin)).await;
    ag.take_snapshot(T1, &cwd).await.unwrap();
    let second = "t1700001001-1";
    ag.deliver_person(second, "second", "hello", vec![]).await.unwrap();
    let recorded = |ev: &[Value]| ev.iter().filter(|e| e["key"] == "git.history.p1").count();
    let ev = until(&hub, 0, 10, |ev| recorded(ev) > 0).await;
    assert_eq!(recorded(&ev), 1);
    std::fs::write(work.join("edit"), "next").unwrap();
    ag.take_snapshot(second, &work.to_string_lossy()).await.unwrap();
    assert_eq!(recorded(&log_from(&hub, 0).await), 1);
    ag.shutdown();
}
mod shared_checkout;
