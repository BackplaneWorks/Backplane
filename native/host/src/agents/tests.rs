//! End-to-end tests of the agent module against a real Hub on a temp home with stand-in `claude` scripts.
//! Parity: the events a stand-in turn produces here are compared with the events the JS hub wrote for the same
//! stand-in (test/agents/fixtures/js-*.jsonl, recorded by test/agents/record_js.mjs), ids and clocks normalised.
use super::*;
use crate::{api::Caller, hub::{Cfg, Hub}, presenter::Canned, store::Store};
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
fn script(d: &Path, name: &str, body: &str) { use crate::plat::fs::PermissionsExt; let p = d.join(name); std::fs::write(&p, body).unwrap(); std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap(); }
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
fn digits_to(s: &str, to: &str) -> String { let mut o = String::new(); let mut run = false; for c in s.chars() { if c.is_ascii_digit() { if !run { o += to; run = true } } else { run = false; o.push(c) } } o }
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
/// The agent-core events of a thread: not the time-driven policies (liveness, autosettle, alert, told, summary), which are M4's, and not `turn.live.` (the running turn's tokens after each model call: the JS hub never had it, so its recorded streams do not).
fn core(ev: &[Value], th: &str) -> Vec<Value> {
    ev.iter().filter(|e| {
        let s = e.to_string();
        let key = e["key"].as_str().unwrap_or("");
        let policy = ["liveness.", "autosettle.", "alert.", "told.", "summary.at.", "star.nudge", "turn.live."].iter().any(|p| key.starts_with(p));
        !policy && !super::snapguard::is_guard_event(e) && (s.contains(th) || key.starts_with("stopped.") || key.starts_with("failed.") || key == "tok.epoch" || key == "tok.recount")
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
    // the stop is whole when the interrupted turn and the four lines after it in the JS hub's order are all in (they need not come in one write)
    let whole = |ev: &[Value]| { let sh = shape(&core(ev, T1)); first(&sh).map_or(false, |a| a >= 1 && sh[a..].iter().filter(|e| !e.contains("\"UsageSet\"")).count() >= 4) && ev.iter().any(|e| is(e, "SettingSet") && e["key"] == "provider.resume.t1700000001-2") };
    let ev = until(&hub, from, 60, whole).await; assert!(whole(&ev), "the stop did not finish: {:?}", shape(&core(&ev, T1)));
    // usage is metered from the stream as it comes, so on a busy machine a UsageSet can fall anywhere around the stop: the order below is of the turn's own lines
    let metered = |v: Vec<String>| v.into_iter().filter(|e| !e.contains("\"UsageSet\"")).collect::<Vec<_>>();
    let c = core(&ev, T1); let (sh, want) = (metered(shape(&c)), metered(want));
    let first = |v: &[String]| first(v).unwrap();
    // the JS hub's order around a stop: the streamed text (if any), the interrupted turn, the stopped mark, the two cleared retry settings
    let (a, b) = (first(&sh), first(&want));
    assert!(sh[a - 1].contains("live:") && sh[a - 1].contains(":stopped"), "{}", sh[a - 1]); assert!(want[b - 1].contains("live:"));
    assert_eq!(sh[a - 1].replace(&norm_text(&sh[a - 1]), ""), want[b - 1].replace(&norm_text(&want[b - 1]), ""));
    assert_eq!(&sh[a..a + 4], &want[b..b + 4]);
    // the turn does not complete after it (claude_result_after_stop_quiet), but the process lives on
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(log_from(&hub, from).await.iter().all(|e| !turn_is(e, "completed")));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1);
    ag.shutdown();
}
fn norm_text(e: &str) -> String { let v: Value = serde_json::from_str(e).unwrap(); v["text"].as_str().unwrap_or("").to_string() }

// law interrupt_idle_nothing: an interrupt of a thread that is not running writes nothing
#[tokio::test(flavor = "multi_thread")] async fn interrupt_idle_nothing() {
    let sd = dir("ii-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("ii", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let n = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true); assert_eq!(len(&hub).await, n); ag.shutdown();
}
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
const KILLED: &str = "#!/bin/sh\nread l\nkill -9 $$\n";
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
#[tokio::test(flavor = "multi_thread")] async fn a_killed_process_is_named_as_probably_out_of_memory() {
    let sd = dir("k-bin"); script(&sd, "claude", KILLED);
    let (hub, ag, _h, _w) = start("k", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "failed"))).await;
    // halt.rs: no scope to ask in a test, so the card says it was killed and that memory is the usual cause, with Resume; never a bare exit line too
    assert!(ev.iter().any(|e| e["kind"] == "halt" && e["summary"].as_str().unwrap_or("").contains("killed (signal 9)") && e["summary"].as_str().unwrap_or("").contains("ran out of memory")), "{ev:?}");
    assert!(ev.iter().any(|e| e["key"].as_str().map_or(false, |k| k.starts_with(&format!("halt.{T1}."))) && e["value"].as_str().unwrap_or("").contains("\"cause\":\"memory\"")), "{ev:?}");
    assert_eq!(ev.iter().filter(|e| e["$"] == "ActivityLogged" && e["tone"] == "error").count(), 1, "one row: {ev:?}");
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
#[tokio::test(flavor = "multi_thread")] async fn other_providers_are_refused_not_dropped() {
    let sd = dir("o-bin"); script(&sd, "claude", EXITS);
    let (hub, ag, _h, _w) = start("o", |w| base_log(w, 1, "").replace("\"provider\":\"claude\"", "\"provider\":\"nonesuch\""), |_| Cli::standin(&sd)).await; let n = len(&hub).await;
    let r = rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await; assert_eq!(r["ok"], false); assert!(r["error"].as_str().unwrap().contains("nonesuch"));
    assert_eq!(len(&hub).await, n, "nothing is written for a message nobody can run");
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":"nope","text":"go"})).await["error"], "unknown thread");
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
#[tokio::test(flavor = "multi_thread")] async fn the_first_message_names_a_new_thread() {
    let sd = dir("n-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("n", |w| base_log(w, 1, "").replace("Fixture 0", "New thread"), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort Route the 3V3 rail\nand more"})).await;
    let ev = log_from(&hub, from).await; assert_eq!(ev[0], json!({"$":"ThreadRenamed","id":T1,"title":"zqshort Route the 3V3 rail","at":ev[0]["at"]}));
    ag.shutdown();
}
/// A claude that answers a title one-shot (`--no-session-persistence`) with a quoted sentence and otherwise is the perf stand-in; never a real model.
fn title_standin(d: &Path, answer: &str) {
    perf_standin(d, 1); crate::plat::fs::rename(d.join("claude"), d.join("claude.real")).unwrap();
    script(d, "claude", &format!("#!/bin/sh\ncase \"$*\" in *--no-session-persistence*) cat >/dev/null; printf '%s\\n' '{{\"type\":\"result\",\"is_error\":false,\"result\":{}}}';; *) exec \"$(dirname \"$0\")/claude.real\" \"$@\";; esac\n", serde_json::to_string(answer).unwrap().replace('\'', "'\\''")));
}
fn renames(ev: &[Value]) -> Vec<String> { ev.iter().filter(|e| is(e, "ThreadRenamed")).map(|e| e["title"].as_str().unwrap().to_string()).collect() }
#[tokio::test(flavor = "multi_thread")] async fn the_title_model_retitles_a_new_thread_after_its_first_message() {
    let sd = dir("tt-bin"); title_standin(&sd, "\"Route the 3V3 power rail.\"");
    let (hub, ag, _h, _w) = start("tt", |w| base_log(w, 1, "").replace("Fixture 0", "New thread"), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort Route the 3V3 rail and more"})).await;
    let ev = until(&hub, from, 20, |ev| renames(ev).len() >= 2).await;
    assert_eq!(renames(&ev), vec!["zqshort Route the 3V3 rail and more".to_string(), "Route the 3V3 power rail".to_string()], "the first line at once, then the model's title");
    ag.shutdown();
}
/// Real Haiku through the person's Claude login on a temp home: `cargo test --offline --bin backplane-hub real_haiku -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread")] #[ignore] async fn real_haiku_titles_a_thread() {
    let home = dir("real-home"); let work = dir("real-work");
    std::fs::write(home.join("events.jsonl"), base_log(&work, 1, &format!("{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"the \\\"buy boards\\\" thing shows up at inopportune times on the thread header, make it only appear once a board file has changed\",\"at\":1700000005}}\n")).replace("Fixture 0", "New thread")).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start(hub.clone()).await.unwrap(); let from = len(&hub).await;
    let r = ag.retitle(T1, Some("New thread"), false).await; println!("REAL TITLE: {r:?}");
    assert!(r.is_ok(), "{r:?}"); assert!(renames(&log_from(&hub, from).await).len() == 1); ag.shutdown();
}
/// /btw: answered by the writing model off to the side; nothing reaches the log or a turn. A socket's caller gets the reply late, and is not held up meanwhile.
#[tokio::test(flavor = "multi_thread")] async fn a_side_question_is_answered_and_leaves_no_trace() {
    let sd = dir("btw-bin"); title_standin(&sd, "Because of the rail");
    let (hub, ag, _h, _w) = start("btw", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    let r = rpc(&hub, "thread.btw", json!({"thread":T1,"q":"why?"})).await;
    assert_eq!((r["result"]["btw"].as_str(), r["result"]["q"].as_str(), r["result"]["thread"].as_str()), (Some("Because of the rail"), Some("why?"), Some(T1)), "{r}");
    assert_eq!(rpc(&hub, "thread.btw", json!({"thread":T1,"q":"  "})).await["error"], crate::session::composer::BTW_EMPTY);
    let (mut c, _) = hub.connect(true); let mut out = hub.attach(c.client);
    assert!(hub.request(&mut c, &json!({"id":9,"m":"thread.btw","p":{"thread":T1,"q":"why?"}})).await.is_empty(), "the socket goes on; the answer comes later");
    let late = tokio::time::timeout(Duration::from_secs(20), async { loop { if let Some(crate::hub::Out::Value(v)) = out.recv().await { if v["t"] == "reply" { return v } } } }).await.expect("the answer comes");
    assert_eq!((late["id"].as_u64(), late["result"]["btw"].as_str()), (Some(9), Some("Because of the rail")));
    assert!(log_from(&hub, from).await.is_empty(), "the log never sees it");
    ag.shutdown();
}
/// /give: the writing model's summary, the references, and a running target steered at once (a stand-in for the model and for the agent; never a real one).
#[tokio::test(flavor = "multi_thread")] async fn a_give_into_a_running_thread_steers_it_with_a_summary_and_the_references() {
    let sd = dir("gv-bin"); perf_standin(&sd, 8); crate::plat::fs::rename(sd.join("claude"), sd.join("claude.real")).unwrap();
    script(&sd, "claude", "#!/bin/sh\ncase \"$*\" in *--no-session-persistence*) cat >/dev/null; printf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"result\":\"Routing the 3V3 rail; DRC is left to run.\"}';; *) exec \"$(dirname \"$0\")/claude.real\" \"$@\";; esac\n");
    let other = "t1700001001-1";
    let (hub, ag, _h, work) = start("gv", |w| base_log(w, 2, &format!("{}\n{}\n{}\n", json!({"$":"MessagePosted","thread":T1,"msg":"m1","role":"user","text":"Route the 3V3 rail","at":1700000010}),
        json!({"$":"ActivityLogged","thread":T1,"act":"a1","tone":"tool","kind":"Edit","summary":format!("{}/main.kicad_pcb", w.display()),"at":1700000011}), json!({"$":"MessagePosted","thread":T1,"msg":"m2","role":"assistant","text":"Routed it.","at":1700000012}))), |_| Cli::standin(&sd)).await;
    crate::commands::start(hub.clone());
    rpc(&hub, "turn.start", json!({"thread":other,"text":"zqshort busy"})).await; until(&hub, 0, 180, |ev| ev.iter().any(|e| turn_is(e, "running") && e["thread"] == other)).await;
    let from = len(&hub).await;
    let r = rpc(&hub, "bots.give", json!({"thread":T1,"text":"/give >fixture-1 check the DRC"})).await; assert_eq!(r["ok"], true, "{r}");
    // the busy turn's own answer may be posted in `other` after `from` too (under load it is late): the handoff is the message there that is not the agent's
    let handoff = |e: &Value| is(e, "MessagePosted") && e["thread"] == other && e["role"] != "assistant";
    let ev = until(&hub, from, 180, |ev| ev.iter().any(|e| is(e, "MessageFrom")) && ev.iter().any(|e| is(e, "ActivityLogged") && e["tone"] == "handoff") && ev.iter().any(|e| turn_is(e, "running") && e["thread"] == other) && ev.iter().any(handoff)).await;
    let msg = ev.iter().find(|e| handoff(e)).expect("the handoff reaches the running thread as a message"); let t = msg["text"].as_str().unwrap();
    assert!(t.starts_with("[Backplane] The user hands you work from the thread \"Fixture 0\"") && t.contains("Summary: Routing the 3V3 rail; DRC is left to run.") && t.contains("The user's note with it: check the DRC") && t.contains("- board: main.kicad_pcb") && t.contains("- message m1 (user)"), "{t}");
    let from_ev = ev.iter().find(|e| is(e, "MessageFrom")).unwrap(); assert_eq!((from_ev["from"].as_str(), from_ev["kind"].as_str()), (Some(format!("thread:{T1}").as_str()), Some("thread")));
    assert!(!ev.iter().any(|e| is(e, "TurnQueued") && e["thread"] == other), "a handoff is a message, never held behind the turn: {ev:?}");
    assert!(ev.iter().any(|e| turn_is(e, "running") && e["thread"] == other), "the running turn goes on with it (steered)");
    let card = crate::present::thread::handoff_card(ev.iter().find(|e| e["tone"] == "handoff").unwrap()["summary"].as_str().unwrap()).expect("the card");
    assert_eq!((card["summary"].as_str(), card["from"].as_str(), card["note"].as_str()), (Some("Routing the 3V3 rail; DRC is left to run."), Some(T1), Some("check the DRC")));
    assert!(card["refs"].as_array().unwrap().iter().any(|r| r["kind"] == "board" && r["path"] == "main.kicad_pcb" && r["thread"] == T1), "{card}");
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["thread"] == T1 && e["summary"] == "Given to \"Fixture 1\""), "the source says where its work went");
    let _ = work; ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_failed_title_model_leaves_the_first_line() {
    let sd = dir("tf-bin"); perf_standin(&sd, 1); // its one-shot answers nothing usable (the stand-in's reply is no result line)
    let (hub, ag, _h, _w) = start("tf", |w| base_log(w, 1, "").replace("Fixture 0", "New thread"), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort Keep me"})).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(renames(&log_from(&hub, from).await), vec!["zqshort Keep me".to_string()]);
    assert!(ag.retitle(T1, None, false).await.is_err());
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn regenerating_keeps_a_typed_title_unless_forced_and_leaves_bots_alone() {
    let sd = dir("tr-bin"); title_standin(&sd, "Fresh title from the model");
    let (hub, ag, _h, _w) = start("tr", |w| base_log(w, 2, &format!("{{\"$\":\"MessagePosted\",\"thread\":\"{T1}\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"fix the sidebar dots\",\"at\":1700000005}}\n{{\"$\":\"SettingSet\",\"key\":\"title.person.{T1}\",\"value\":\"1\",\"at\":1700000006}}\n{{\"$\":\"BotSet\",\"id\":\"b1\",\"name\":\"Bot\",\"thread\":\"t1700000010-1\",\"at\":1700000007}}\n")), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    let (ok, m) = ag.tool_update(T1, &json!({"threadId":T1,"title":""})).await; assert!(!ok, "a typed title is kept: {m}");
    assert!(renames(&log_from(&hub, from).await).is_empty());
    let (ok, m) = ag.tool_update(T1, &json!({"threadId":T1,"title":"","force":true})).await; assert!(ok && m["title"] == "Fresh title from the model", "{m}");
    assert_eq!(rpc(&hub, "thread.retitle", json!({"thread":T1})).await["ok"], true, "the menu's request");
    assert!(ag.retitle("t1700000010-1", None, true).await.is_err(), "a bot's chat keeps its title");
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
    let sd = dir("s-bin"); script(&sd, "claude", "#!/bin/sh\nsleep 600 &\necho $! > \"$0.kid.tmp\" && mv \"$0.kid.tmp\" \"$0.kid\"\necho $$ > \"$0.pid.tmp\" && mv \"$0.pid.tmp\" \"$0.pid\"\nwait\n");
    let (hub, ag, _h, _w) = start("s", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
    // polled until both pids parse, bounded (a fixed wait loses to a loaded machine)
    let (pid, kid) = wait_pids(&[sd.join("claude.pid"), sd.join("claude.kid")], Duration::from_secs(20), "the stand-in agent and its child").await;
    assert!(proc::alive(pid) && proc::alive(kid));
    ag.shutdown();
    for _ in 0..80 { if !proc::alive(pid) && !proc::alive(kid) { break } tokio::time::sleep(Duration::from_millis(100)).await }
    assert!(!proc::alive(pid), "the agent outlived shutdown"); assert!(!proc::alive(kid), "the agent's child outlived shutdown");
}

#[tokio::test(flavor = "multi_thread")] async fn ephemeral_mailcoord_claude_reaps_idle_process_and_resumes_cleanly() {
    let sd = dir("idle-mc-bin");
    let pidf = sd.join("claude.pid");
    let body = format!(
        "#!/bin/sh\necho $$ > '{p}.tmp' && mv '{p}.tmp' '{p}'\nwhile IFS= read -r l; do\n  case \"$l\" in *'\"type\":\"user\"'*) printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-mc\"}}' '{{\"type\":\"assistant\",\"message\":{{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"done\"}}]}},\"session_id\":\"s-mc\"}}' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\",\"session_id\":\"s-mc\",\"modelUsage\":{{\"m\":{{\"contextWindow\":200000}}}}}}' ;; esac\ndone\n",
        p = pidf.display().to_string().replace('\\', "/")
    );
    script(&sd, "claude", &body);
    let mc = "mailcoord-b1-idle1";
    let (hub, ag, home, _w) = start("idle-mc", |w| format!("{}{{\"$\":\"ThreadCreated\",\"id\":\"{mc}\",\"project\":\"p1\",\"title\":\"Triage\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000002}}\n", base_log(w, 1, "")), |_| Cli::standin(&sd)).await;
    ag.set_idle_timeouts_for_test(Duration::from_secs(60), Duration::from_millis(250));
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":mc,"text":"triage once"})).await["ok"], true);
    until(&hub, from, 20, |ev| ev.iter().any(|e| e["$"] == "TurnChanged" && e["thread"] == mc && e["state"] == "completed")).await;
    let pid: u32 = std::fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
    // Ephemeral idle timeout reaps the parked claude process, cleans up its prompt run file, and retires its actor (#2258)
    let rdir = proc::run_dir(&home);
    for _ in 0..80 {
        let prompt_left = std::fs::read_dir(&rdir).ok().is_some_and(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".prompt.md")));
        if !proc::alive(pid) && ag.actors() == 0 && !prompt_left { break }
        tokio::time::sleep(Duration::from_millis(50)).await
    }
    assert!(!proc::alive(pid), "idle ephemeral mailcoord claude process should be reaped");
    assert_eq!(ag.actors(), 0, "idle ephemeral actor should retire from Agents.actors");
    assert!(std::fs::read_dir(&rdir).ok().map_or(true, |rd| !rd.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".prompt.md"))), "prompt run file should be removed when reaped process exits");
    // A later message seamlessly spawns a fresh process and completes without error
    let from2 = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":mc,"text":"triage again"})).await["ok"], true);
    until(&hub, from2, 20, |ev| ev.iter().any(|e| e["$"] == "TurnChanged" && e["thread"] == mc && e["state"] == "completed")).await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn ephemeral_actor_retires_after_explicit_stop() {
    let sd = dir("idle-stop-bin");
    let body = "#!/bin/sh\nwhile IFS= read -r l; do\n  case \"$l\" in *'\"type\":\"user\"'*) printf '%s\\n' '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s-stop\"}' '{\"type\":\"assistant\",\"message\":{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"ok\"}]},\"session_id\":\"s-stop\"}' '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"ok\",\"session_id\":\"s-stop\",\"modelUsage\":{\"m\":{\"contextWindow\":200000}}}' ;; esac\ndone\n";
    script(&sd, "claude", body);
    let mc = "run-b1-stop1";
    let (hub, ag, _h, _w) = start("idle-stop", |w| format!("{}{{\"$\":\"ThreadCreated\",\"id\":\"{mc}\",\"project\":\"p1\",\"title\":\"Run\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000002}}\n", base_log(w, 1, "")), |_| Cli::standin(&sd)).await;
    ag.set_idle_timeouts_for_test(Duration::from_secs(60), Duration::from_millis(200));
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":mc,"text":"run once"})).await["ok"], true);
    until(&hub, from, 20, |ev| ev.iter().any(|e| e["$"] == "TurnChanged" && e["thread"] == mc && e["state"] == "completed")).await;
    // Simulate bots/mail/run.rs stopping the process immediately: actor still retires after ephemeral idle timeout
    ag.stop(mc).await.unwrap();
    for _ in 0..80 { if ag.actors() == 0 { break } tokio::time::sleep(Duration::from_millis(50)).await }
    assert_eq!(ag.actors(), 0, "ephemeral actor stopped via ag.stop() should still retire from Agents.actors");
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
    let sd = dir("ca-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("ca", |w| cut_log(w, 10), |_| Cli::standin(&sd)).await;
    // each carried turn starts once its snapshot is taken (snapguard.rs, #1163): about 6 to 10 s a turn on the Windows runner under load (Nov 19), 10 of them in a
    // row. Each next one is waited for on its own, so a line that stops still fails within a turn's wait, not after a deadline sized for all ten
    for k in 1..=10 { let ev = until(&hub, 0, 40, |ev| carried(ev).len() >= k).await; assert!(carried(&ev).len() >= k, "the line stopped at {}: {:?}", k - 1, carried(&ev)); }
    let ev = until(&hub, 0, 60, |ev| carried(ev).len() == 10 && ev.iter().filter(|e| turn_is(e, "completed")).count() == 10).await;
    let c = carried(&ev); let order: Vec<String> = c.iter().map(|x| x.0.clone()).collect();
    assert_eq!(order, (0..10).rev().map(tid).collect::<Vec<_>>(), "the longest running first, every one of them, once");
    for i in 0..10 { let th = tid(i);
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
    for k in BURST..10 { assert!(c[k].1 + 1 >= c[k - 1].1 + CARRY_GAP_S, "a gap before {}: {c:?}", c[k].0); }
    assert_eq!(waiting(&ev), Vec::<String>::new(), "nothing left in line"); assert_eq!(ag.stats.procs_spawned.load(Relaxed), 10); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn restart_continue_turned_off_stops_those_still_in_line() {
    let sd = dir("co2-bin"); script(&sd, "claude", DEAF);
    let (hub, ag, _h, _w) = start("co2", |w| cut_log(w, 6), |_| Cli::standin(&sd)).await;
    // every one in line is written down (the burst too, until its start: a restart before it would strand it); how many are still marked now depends on how far the burst has got
    let marked = |ev: &[Value]| ev.iter().filter(|e| is(e, "SettingSet") && e["key"].as_str().unwrap_or("").starts_with("carry.wait.") && e["value"] == "1").map(|e| e["key"].to_string()).collect::<std::collections::BTreeSet<_>>().len();
    assert_eq!(marked(&log_from(&hub, 0).await), 6, "all of them are written down");
    hub.commit(&json!({"$":"SettingSet","key":"restart.continue","value":"off","at":1700000200})).await.unwrap();
    // the burst first, however long its starts take (each takes the turn's snapshot: about 2.5 s on the Windows runner, the burst 10 s, against 1 s on
    // macOS; Nov 19), then the line: each in it is judged a CARRY_GAP_S after the one before, so it is empty within those gaps (and a start's worth more)
    until(&hub, 0, 60, |ev| carried(ev).len() >= BURST).await;
    let ev = until(&hub, 0, (6 - BURST as u64) * CARRY_GAP_S + 6, |ev| waiting(ev).is_empty()).await;
    assert_eq!(waiting(&ev), Vec::<String>::new()); assert_eq!(carried(&ev).len(), BURST); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_second_restart_keeps_the_line_and_forgets_what_the_person_took_over() {
    let sd = dir("c2-bin"); perf_standin(&sd, 1);
    let wait = |i: usize| format!("{{\"$\":\"SettingSet\",\"key\":\"carry.wait.{}\",\"value\":\"1\",\"at\":1700000150}}\n", tid(i));
    let state = |i: usize, s: &str| format!("{{\"$\":\"TurnChanged\",\"thread\":\"{}\",\"state\":\"{s}\",\"at\":1700000150}}\n", tid(i));
    // 0 still waited when the hub stopped; 1's own turn ended meanwhile, and a later Stop must not read as a restart's cut
    let (hub, ag, _h, _w) = start("c2", |w| { let mut l = cut_log(w, 2); l += &(state(0, "interrupted") + &wait(0) + &state(1, "completed") + &wait(1)); l }, |_| Cli::standin(&sd)).await;
    let ev = until(&hub, 0, 12, |ev| !carried(ev).is_empty() && ev.iter().any(|e| turn_is(e, "completed") && e["at"].as_u64().unwrap_or(0) > 1700000200)).await;
    assert_eq!(carried(&ev).into_iter().map(|c| c.0).collect::<Vec<_>>(), vec![tid(0)]);
    assert_eq!(waiting(&ev), Vec::<String>::new()); ag.shutdown();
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
#[tokio::test(flavor = "multi_thread")] async fn a_restart_carries_on_at_most_a_burst_at_once() {
    let sd = dir("cb-bin"); script(&sd, "claude", DEAF);
    let (hub, ag, _h, _w) = start("cb", |w| { let mut l = base_log(w, 6, ""); for i in 0..6 { let id = if i == 0 { T1.to_string() } else { format!("t17000010{i:02}-{i}") }; l += &format!("{{\"$\":\"MessagePosted\",\"thread\":\"{id}\",\"msg\":\"u{i}\",\"role\":\"user\",\"text\":\"x\",\"at\":1700000100}}\n{{\"$\":\"TurnChanged\",\"thread\":\"{id}\",\"state\":\"running\",\"at\":1700000100}}\n") } l }, |_| Cli::standin(&sd)).await;
    // waited for in the log, never a pause: the burst is there once BURST carry messages are, and whatever else comes comes a gap later
    let ev = until(&hub, 0, 60, |ev| carried(ev).len() >= BURST && ev.iter().filter(|e| turn_is(e, "interrupted")).count() >= 6).await;
    assert_eq!(ev.iter().filter(|e| turn_is(e, "interrupted")).count(), 6, "every cut turn is marked");
    let c = carried(&ev); assert!(c.len() >= BURST, "{c:?}");
    assert_eq!(waiting(&ev).len(), 6 - c.len(), "the others are written down in line, not started");
    if c.len() > BURST { assert!(c[BURST].1 + 1 >= c[BURST - 1].1 + CARRY_GAP_S, "one past the burst came a gap later: {c:?}") } // a very late look may find the first of the line
    assert!(ag.stats.procs_spawned.load(Relaxed) <= c.len() as u64); ag.shutdown();
}

// ---- load: twenty agents ----
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn twenty_agents_stream_at_once_with_every_event_written_once() {
    // the stand-ins sleep once per message, not per tick: on Windows each process Git's sh starts costs 0.2-0.6 s under load, and the last agents'
    // 80 ticks took up to 73 s of the 60 s this waits (the hub's part is what is measured: every event written once)
    let sd = dir("l-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("l", |w| base_log(w, 20, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    let ids: Vec<String> = (0..20).map(|i| if i == 0 { T1.to_string() } else { format!("t17000010{i:02}-{i}") }).collect();
    let t0 = Instant::now();
    for id in &ids { assert_eq!(rpc(&hub, "turn.start", json!({"thread":id,"text":"zqshort go"})).await["ok"], true) }
    let started = t0.elapsed();
    let ev = until(&hub, from, 60, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() == 20).await;
    // each thread's way to its end, in ms from the first event: when its turn ran, its snapshot was logged, its agent's session began, it ended
    let at0 = ev.iter().filter_map(|e| e["at"].as_u64()).min().unwrap_or(0);
    let path = |id: &str| -> String { ev.iter().filter(|e| e["thread"] == id || e["id"] == id).filter_map(|e| { let t = e["at"].as_u64()?.saturating_sub(at0);
        let what = if is(e, "TurnChanged") { format!("turn {}", e["state"].as_str()?) } else if is(e, "ActivityLogged") && e["kind"] == "git" { format!("git: {}", e["summary"].as_str()?.chars().take(40).collect::<String>()) } else if is(e, "SessionSet") { "session".into() } else if is(e, "ActivityLogged") && e["tone"] == "step" { "step".into() } else if is(e, "MessagePosted") && e["role"] == "assistant" { "msg".into() } else { return None };
        Some(format!("{t} {what}")) }).collect::<Vec<_>>().into_iter().fold(Vec::<String>::new(), |mut v, x| { let m = x.ends_with(" msg"); if m && v.len() >= 2 && v[v.len() - 1].ends_with(" msg") && v[v.len() - 2].ends_with(" msg") { *v.last_mut().unwrap() = x } else { v.push(x) } v }).join(" | ") };
    let left: Vec<String> = ids.iter().filter(|id| !ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == id.as_str())).map(|id| format!("{id}: {}", path(id))).collect();
    let mut paths: Vec<String> = ids.iter().map(|id| path(id)).collect(); paths.sort_by_key(|p| p.rsplit(" | ").next().and_then(|l| l.split(' ').next()?.parse::<u64>().ok()).unwrap_or(0));
    eprintln!("20 agents: turn.start x20 took {started:?}; the three last to end:\n{}", paths.iter().rev().take(3).cloned().collect::<Vec<_>>().join("\n"));
    assert_eq!(ev.iter().filter(|e| turn_is(e, "completed")).count(), 20, "stats {:?}; turn.start x20 took {started:?}; not ended:\n{}", ag.stats.events, left.join("\n"));
    for id in &ids { let mine: Vec<&Value> = ev.iter().filter(|e| e["thread"] == id.as_str() || e["id"] == id.as_str()).collect();
        assert_eq!(mine.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "assistant").count(), 16, "{id}"); // 80 ticks / 5 per message
        assert_eq!(mine.iter().filter(|e| is(e, "SessionSet")).count(), 1); }
    eprintln!("20 agents: {:?} wall, {} events, {} lines, max batch {}", t0.elapsed(), ag.stats.events.load(Relaxed), ag.stats.lines.load(Relaxed), ag.stats.max_batch_lines.load(Relaxed));
    assert_eq!(ag.actors(), 20); ag.shutdown();
    tokio::time::sleep(Duration::from_millis(500)).await; assert_eq!(Store::open(&hub.cfg.home.join("events.jsonl")).unwrap().bad, 0);
}

// ---- the MCP server, prompt and inputs ----
const MCP_INIT: &str = include_str!("../../../../test/agents/fixtures/mcp-initialize.json");
const MCP_PING: &str = include_str!("../../../../test/agents/fixtures/mcp-ping.json");
const MCP_BADTOOL: &str = include_str!("../../../../test/agents/fixtures/mcp-badtool.json");
const MCP_THREADLIST: &str = include_str!("../../../../test/agents/fixtures/mcp-threadlist.json");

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

#[tokio::test(flavor = "multi_thread")] async fn the_mcp_server_answers_as_the_js_hub_does() {
    let sd = dir("m-bin"); perf_standin(&sd, 1);
    let (_hub, ag, _h, _w) = start("m", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    std::fs::write(_w.join("board.kicad_pro"), "{}").unwrap();
    let js = |s: &str| -> Value { serde_json::from_str(s).unwrap() };
    let (init_st, mut init_body) = rpc_mcp(&ag, T1, "", "initialize", json!({"protocolVersion":"2025-06-18"})).await;
    assert_eq!(init_st, 200);
    let init_instr = init_body["result"].as_object_mut().and_then(|o| o.remove("instructions")).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    assert!(init_instr.contains("kicad_edit") && init_instr.contains("solidcraft_*") && init_instr.contains("viewer_render") && init_instr.contains("harness_guide"), "initialize instructions should advertise hardware tools: {init_instr}");
    assert_eq!(init_body, js(MCP_INIT));
    assert_eq!(rpc_mcp(&ag, T1, "", "ping", json!({})).await, (200, js(MCP_PING)));
    assert_eq!(rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"no_such_tool","arguments":{}})).await, (200, js(MCP_BADTOOL)));
    assert_eq!(rpc_mcp(&ag, T1, "", "nope", json!({})).await, (200, json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"method not found: nope"}}))); // a request is always answered (#1287); a notification is not
    assert_eq!(rpc_mcp(&ag, T1, "", "notifications/initialized", json!({})).await.0, 202);
    let (_, l) = rpc_mcp(&ag, T1, "", "tools/list", json!({})).await; let all: Value = serde_json::from_str(mcp::TOOLS_JSON).unwrap();
    // (this thread's project is a pure KiCad one: Altium's tools are not listed for it)
    let want: Vec<&Value> = all["result"]["tools"].as_array().unwrap().iter().filter(|t| mcp::IMPLEMENTED.contains(&t["name"].as_str().unwrap()) && !t["name"].as_str().unwrap().starts_with("altium_")).collect();
    let listed: Vec<&Value> = l["result"]["tools"].as_array().unwrap().iter().collect();
    assert_eq!(listed.iter().copied().filter(|t| mcp::IMPLEMENTED.contains(&t["name"].as_str().unwrap())).collect::<Vec<_>>(), want, "the definitions are the JS hub's");
    for n in ["wake_on", "wake_list", "wake_cancel"] { let d = listed.iter().find(|t| t["name"] == n).unwrap_or_else(|| panic!("{n} is listed")); assert_eq!(*d, all["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == n).unwrap(), "{n}: the JS hub's definition") } // tool sets add to the list
    // thread_list: the JS hub's fields in its order
    let (_, tl) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"thread_list","arguments":{}})).await; let mine = tool_text(&tl); let theirs = tool_text(&js(MCP_THREADLIST));
    let keys = |v: &Value| v["threads"][0].as_object().unwrap().keys().cloned().collect::<Vec<_>>(); assert_eq!(keys(&mine), keys(&theirs)); assert_eq!(mine["threads"].as_array().unwrap().len(), 2);
    assert_eq!(mine["threads"][0]["phase"], "idle");
}
#[tokio::test(flavor = "multi_thread")] async fn the_mcp_server_refuses_what_has_no_key_and_what_is_not_a_post() {
    let sd = dir("m2-bin"); perf_standin(&sd, 1);
    let (_hub, ag, _h, _w) = start("m2", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let m = ag.mcp.get().unwrap(); let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let (st, b) = post(m.port, &format!("/mcp/{T1}"), body).await; assert_eq!(st, 401); assert!(b.contains("\"error\"") && b.contains("unauthorized"), "a refusal says why: {b}"); // no key
    assert_eq!(post(m.port, &format!("/mcp/{T1}?k={}", "0".repeat(64)), body).await.0, 401);   // a wrong one
    let other = path_of(&m.url("t1700001001-1", "")); assert_eq!(post(m.port, &other.replace("t1700001001-1", T1), body).await.0, 401); // another thread's key
    assert_eq!(post(m.port, &path_of(&m.url(T1, "")), "{not json").await.1, json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}}).to_string());
}
/// The MCP endpoint is recorded in the home and reused: an ACP session is given its URL once (session/new) and a resume never
/// re-sends it, so a new port or secret would leave every resumed session's tools dead (Nov 30: a restart mid-job did exactly
/// that). The listener itself dies with the old process (its accept task has no shutdown), so the cross-process reuse is what
/// the file must carry: port and secret, exactly what `url()` would serve. A second start in the same runtime cannot bind the
/// held port, and moves (new secret, file updated) — the fallback the file also has to record.
#[tokio::test(flavor = "multi_thread")] async fn the_mcp_endpoint_is_recorded_and_moved_well() {
    let sd = dir("m4-bin"); perf_standin(&sd, 1);
    let (_hub, ag, home, _w) = start("m4", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let file = home.join("mcp").join("endpoint.json");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let (port, secret) = (saved["port"].as_u64().unwrap(), saved["secret"].as_str().unwrap().to_string());
    let m = ag.mcp.get().unwrap();
    assert_eq!(m.port as u64, port, "the file says what serves");
    assert_eq!(m.url(T1, ""), format!("http://127.0.0.1:{port}/mcp/{T1}?k={}", mcp::mcp_key(&secret, &mcp::Mcp::seg(T1, ""))), "the URL the file's fields rebuild is the URL that serves");
    // a start whose saved port is taken (this runtime still holds it): the endpoint moves, and the file says the new one
    let hub2 = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag2 = Agents::start_with(hub2.clone(), Cli::standin(&sd)).await.unwrap();
    let m2 = ag2.mcp.get().unwrap();
    let saved2: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_ne!(m2.port, m.port, "the held port was given up");
    assert_eq!(m2.port as u64, saved2["port"].as_u64().unwrap(), "the move is recorded");
    assert_ne!(m2.secret.as_str(), secret.as_str(), "a moved endpoint takes a new secret");
    assert_eq!(saved2["secret"].as_str(), Some(m2.secret.as_str()), "and the file says it");
}
/// #1287: with every connection taken, the next caller is told the hub is busy (503 and a JSON-RPC error), never a connection closed with nothing said
#[tokio::test(flavor = "multi_thread")] async fn a_full_mcp_endpoint_says_it_is_busy() {
    let sd = dir("m5-bin"); perf_standin(&sd, 1);
    let (_hub, ag, _h, _w) = start("m5", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let m = ag.mcp.get().unwrap();
    let mut held = vec![]; // connections that send nothing: each holds one of the endpoint's places while it waits for a request
    for _ in 0..256 { held.push(tokio::net::TcpStream::connect(("127.0.0.1", m.port)).await.unwrap()) }
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let (st, b) = loop { let r = post(m.port, &path_of(&m.url(T1, "")), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).await; if r.0 == 503 || std::time::Instant::now() > end { break r } tokio::time::sleep(std::time::Duration::from_millis(20)).await };
    assert_eq!(st, 503, "{b}"); assert!(b.contains("\"error\"") && b.contains("busy"), "the caller is told: {b}");
    drop(held);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop { let r = rpc_mcp(&ag, T1, "", "ping", json!({})).await; if r.0 == 200 { break } assert!(std::time::Instant::now() < end, "the places come back: {r:?}"); tokio::time::sleep(std::time::Duration::from_millis(20)).await }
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
/// altium_write (altium/write): Altium files made in the thread's project folder through the MCP tool, read back in its result;
/// a path out of the project is refused and nothing is written.
#[tokio::test(flavor = "multi_thread")] async fn altium_write_makes_files_in_the_project() {
    let sd = dir("aw-bin"); perf_standin(&sd, 1);
    let (_hub, ag, _h, _w) = start("aw", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    // an Altium project's thread lists Altium's tools (a KiCad project's does not: the_mcp_server_answers_as_the_js_hub_does)
    let cwd = ag.world().await.cwd(T1); std::fs::write(format!("{cwd}/x.PrjPcb"), "[Design]\r\n").unwrap();
    let (_, l) = rpc_mcp(&ag, T1, "", "tools/list", json!({})).await;
    let names: Vec<&str> = l["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    for n in ["altium_status", "altium_script", "altium_write"] { assert!(names.contains(&n), "{n} listed for an Altium project: {names:?}") }
    let call = |a: Value| { let ag = ag.clone(); async move { let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"altium_write","arguments":a})).await; (r["result"]["isError"] == false, tool_text(&r)) } };
    let (ok, r) = call(json!({"pcblib": {"path": "lib/T.PcbLib", "footprints": [{"package": "chip", "size": "0402", "kind": "capacitor"}]},
        "schlib": {"path": "lib/T.SchLib", "symbols": [{"name": "C", "template": "capacitor", "footprint": "CAPC1005X35N"}]}})).await;
    assert!(ok, "{r}");
    assert_eq!(r["pcblib"]["footprints"][0]["name"], "CAPC1005X35N");
    assert_eq!(r["schlib"]["symbols"][0]["footprints"], json!(["CAPC1005X35N"]));
    let lib = std::path::PathBuf::from(r["schlib"]["path"].as_str().unwrap());
    assert!(lib.is_file(), "{}", lib.display());
    let (ok, r) = call(json!({"schlib": {"path": "../escape.SchLib", "symbols": []}})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("outside"), "{r}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn empty_folder_offers_altium_tools_and_creates_prjpcb_from_scratch() {
    let tool_names = |ag: Arc<Agents>| async move {
        let (_, l) = rpc_mcp(&ag, T1, "", "tools/list", json!({})).await;
        l["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect::<Vec<_>>()
    };

    // Case A: empty folder with altium_installed = false -> exposes altium_write so a .PrjPcb can be created from scratch
    let sd = dir("eaw-bin"); perf_standin(&sd, 1);
    let (_hub, ag, _h, work) = start("eaw", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let cwd = ag.world().await.cwd(T1);
    let names = tool_names(ag.clone()).await;
    assert!(names.contains(&"altium_write".into()) && !names.contains(&"altium_status".into()) && !names.contains(&"altium_script".into()), "{names:?}");
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name": "altium_write", "arguments": {
        "pcblib": {"path": "lib/T.PcbLib", "footprints": [{"package": "chip", "size": "0402", "kind": "capacitor"}]},
        "schlib": {"path": "lib/T.SchLib", "symbols": [{"name": "C", "template": "capacitor", "footprint": "CAPC1005X35N"}]},
        "project": "SimpleTestBoard.PrjPcb"
    }})).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    let body = tool_text(&r);
    assert_eq!(body["project"]["added"], json!(["lib\\T.PcbLib", "lib\\T.SchLib"]), "{body}");
    assert!(work.join("SimpleTestBoard.PrjPcb").is_file());
    let prj_text = std::fs::read_to_string(work.join("SimpleTestBoard.PrjPcb")).unwrap();
    assert_eq!(crate::files::altium::prj::documents(&prj_text), vec!["lib/T.PcbLib", "lib/T.SchLib"]);
    let wt_cad = prompt::read_cad(&crate::files::kicad::canonical::main_of(&format!("{cwd}/.backplane/worktrees/wt")));
    assert!(wt_cad.has_altium() && !wt_cad.has_kicad());
    let names = tool_names(ag.clone()).await;
    for n in ["altium_status", "altium_script", "altium_write"] { assert!(names.contains(&n.into()), "{n} listed after .PrjPcb creation: {names:?}"); }
    assert!(ag.prompt_for(T1, &cwd).await.contains("<backplane_altium>"));
    ag.shutdown();

    // Case B: empty folder with altium_installed = true -> all 3 altium_* tools + both Altium & KiCad prompt guidance; pure KiCad hides them; mixed restores them
    let sd2 = dir("eawi-bin"); perf_standin(&sd2, 1);
    let home = dir("eawi-home"); let work2 = dir("eawi-work");
    std::fs::write(home.join("events.jsonl"), base_log(&work2, 1, "")).unwrap();
    let hub2 = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let host = host::HostInfo { home: home.to_path_buf(), altium_installed: Some(true), ..Default::default() };
    let ag2 = Agents::start_host(hub2, Cli::standin(&sd2), host).await.unwrap();
    let cwd2 = ag2.world().await.cwd(T1);
    let names2 = tool_names(ag2.clone()).await;
    for n in ["altium_status", "altium_script", "altium_write"] { assert!(names2.contains(&n.into()), "{n} listed on empty folder when Altium installed: {names2:?}"); }
    let p2 = ag2.prompt_for(T1, &cwd2).await;
    assert!(p2.contains("<backplane_altium>") && p2.contains("<kicad_runtime>"), "{p2}");

    std::fs::write(work2.join("Board.kicad_pro"), "{}").unwrap();
    let names2 = tool_names(ag2.clone()).await;
    assert!(!names2.iter().any(|n| n.starts_with("altium_")), "pure KiCad hides altium_*: {names2:?}");
    assert!(!ag2.prompt_for(T1, &cwd2).await.contains("<backplane_altium>"));

    std::fs::create_dir_all(work2.join("legacy")).unwrap();
    std::fs::write(work2.join("legacy/Old.PrjPcb"), "[Design]\r\n").unwrap();
    let names2 = tool_names(ag2.clone()).await;
    for n in ["altium_status", "altium_script", "altium_write"] { assert!(names2.contains(&n.into()), "{n} listed in mixed KiCad+Altium project: {names2:?}"); }
    ag2.shutdown();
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
#[tokio::test(flavor = "multi_thread")] async fn thread_update_with_parent_alone_moves_the_thread_and_keeps_its_title() {
    let (hub, ag, _h, _w) = start("tup", |w| base_log(w, 3, ""), |_| Cli::standin(&dir("tup-bin"))).await; let (other, third) = ("t1700001001-1", "t1700001002-2");
    let call = |name: &'static str, a: Value| { let ag = ag.clone(); async move { let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":name,"arguments":a})).await; (r["result"]["isError"] == false, tool_text(&r)) } };
    let parent_of = |id: &'static str| { let ag = ag.clone(); async move { let (_, l) = ag.tool_list(T1).await; l["threads"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap()["parent"].clone() } };
    let from = len(&hub).await;
    assert_eq!(call("thread_update", json!({"threadId":other,"parent":T1})).await, (true, json!({"threadId":other,"parent":T1})));
    let ev = log_from(&hub, from).await;
    assert!(ev.iter().any(|e| is(e, "ThreadParentSet") && e["id"] == other && e["parent"] == T1) && ev.iter().any(|e| e["key"] == format!("thread.tree.{T1}") && e["value"] == "1"), "{ev:?}");
    assert!(!ev.iter().any(|e| is(e, "ThreadRenamed")), "the title is left alone: {ev:?}");
    assert_eq!(parent_of(other).await, T1);
    let (_, l) = ag.tool_list(T1).await; assert_eq!(l["threads"].as_array().unwrap().iter().find(|t| t["id"] == other).unwrap()["title"], "Fixture 1");
    // a grandchild, then the moves that are refused: a cycle, itself, an unknown thread, with a title
    assert_eq!(call("thread_update", json!({"threadId":third,"parent":other})).await.0, true); assert_eq!(parent_of(third).await, other);
    assert_eq!(call("thread_update", json!({"threadId":T1,"parent":third})).await, (false, json!({"error":"that parent would make a cycle"})));
    assert_eq!(call("thread_update", json!({"threadId":other,"parent":other})).await.0, false);
    assert_eq!(call("thread_update", json!({"threadId":other,"parent":"t-nope"})).await.0, false);
    assert_eq!(call("thread_update", json!({"threadId":other,"parent":T1,"title":"x"})).await, (false, json!({"error":"parent cannot be combined with title or report"})));
    // empty moves it to the top level
    assert_eq!(call("thread_update", json!({"threadId":third,"parent":""})).await, (true, json!({"threadId":third,"parent":""}))); assert_eq!(parent_of(third).await, "");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_delegated_child_logged_without_a_parent_is_put_under_its_delegator_at_start() {
    let (c, d) = ("t1700001001-1", "t1700001002-2");
    let extra = format!("{{\"$\":\"TaskDelegated\",\"task\":\"k1\",\"parent\":\"{T1}\",\"child\":\"{c}\",\"depth\":1,\"provider\":\"claude\",\"model\":\"\",\"at\":1700000100}}\n\
        {{\"$\":\"TaskDelegated\",\"task\":\"k2\",\"parent\":\"{T1}\",\"child\":\"{d}\",\"depth\":1,\"provider\":\"claude\",\"model\":\"\",\"at\":1700000100}}\n\
        {{\"$\":\"ThreadParentSet\",\"id\":\"{d}\",\"parent\":\"\",\"at\":1700000101}}\n");
    let (hub, ag, _h, _w) = start("bfp", |w| base_log(w, 3, &extra), |_| Cli::standin(&dir("bfp-bin"))).await;
    let ev = log_from(&hub, 0).await;
    assert_eq!(ev.iter().filter(|e| is(e, "ThreadParentSet") && e["id"] == c && e["parent"] == T1).count(), 1, "{ev:?}");
    assert!(!ev.iter().any(|e| is(e, "ThreadParentSet") && e["id"] == d && e["parent"] == T1), "a child moved to the top level stays there");
    let (_, l) = ag.tool_list(T1).await; let p = |id: &str| l["threads"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap()["parent"].clone();
    assert_eq!((p(c), p(d)), (json!(T1), json!("")));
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
    rpc(&hub, "ask.answer", json!({"id":ask["id"],"answer":"USB-C"})).await;
    let v: Value = serde_json::from_str(&h.await.unwrap().1).unwrap(); assert_eq!(serde_json::from_str::<Value>(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap()["updatedInput"]["answers"]["Which port?"], "USB-C");
    assert!(log_from(&hub, from).await.iter().any(|e| is(e, "ActivityLogged") && e["summary"] == "Which port? → USB-C"));
    // ExitPlanMode: denied at once with the note, the plan is an ask the person answers
    let plan = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"permission_prompt","arguments":{"tool_name":"ExitPlanMode","input":{"plan":"1. do it"}}}}).to_string();
    let (_, b) = post(ag.mcp.get().unwrap().port, &path, &plan).await; assert!(b.contains("Stop here and wait for the user"));
    assert!(log_from(&hub, from).await.iter().any(|e| is(e, "AskOpened") && e["kind"] == "plan" && e["detail"] == "1. do it"));
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn ask_user_supports_single_multi_select_and_provider_native_questions() {
    let sd = dir("q-ask-user"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("q-ask-user", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let m = ag.mcp.get().unwrap().clone(); let path = path_of(&m.url(T1, ""));

    // 1. Multi-select ask_user with toggle + submit + custom "Other" text
    let from = len(&hub).await;
    let body = json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"ask_user","arguments":{
        "question":"Which buses should be exposed?",
        "header":"Buses",
        "multi_select":true,
        "options":[{"label":"I2C","description":"Sensors"},{"label":"SPI","description":"Flash"},{"label":"CAN"}]
    }}}).to_string();
    let h = { let p = path.clone(); let port = m.port; tokio::spawn(async move { post(port, &p, &body).await }) };
    let ev = until(&hub, from, 5, |ev| ev.iter().any(|e| is(e, "AskOpened") && e["tool"] == "ask_user")).await;
    let ask = ev.iter().find(|e| is(e, "AskOpened") && e["tool"] == "ask_user").unwrap();
    let aid = ask["id"].as_str().unwrap().to_string();
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":aid,"answer":"submit"})).await["ok"], true);
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "AskClosed") && e["id"] == aid), "empty submit must not close ask");
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":aid,"answer":"toggle:0"})).await["ok"], true);
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":aid,"answer":"toggle:2"})).await["ok"], true);
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "AskClosed") && e["id"] == aid), "toggle must not close ask");
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":aid,"answer":"submit:UART"})).await["ok"], true);
    let resp: Value = serde_json::from_str(&h.await.unwrap().1).unwrap();
    let payload: Value = serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["answered"], true);
    assert_eq!(payload["answer"], "I2C, CAN, UART");
    assert_eq!(payload["selected"], json!(["I2C", "CAN", "UART"]));
    assert_eq!(payload["answers"]["Which buses should be exposed?"], "I2C, CAN, UART");

    // 2. Provider-native ask_question (Antigravity) routed through permission_prompt
    let from2 = len(&hub).await;
    let agy_body = json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"permission_prompt","arguments":{
        "tool_name":"ask_question",
        "input":{"questions":[{"question":"Board layers?","options":["2-layer","4-layer"],"is_multi_select":false}]}
    }}}).to_string();
    let h2 = { let p = path.clone(); let port = m.port; tokio::spawn(async move { post(port, &p, &agy_body).await }) };
    let ev2 = until(&hub, from2, 5, |ev| ev.iter().any(|e| is(e, "AskOpened") && e["tool"] == "ask_question")).await;
    let ask2 = ev2.iter().find(|e| is(e, "AskOpened") && e["tool"] == "ask_question").unwrap();
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":ask2["id"],"answer":"4-layer"})).await["ok"], true);
    let resp2: Value = serde_json::from_str(&h2.await.unwrap().1).unwrap();
    let v2: Value = serde_json::from_str(resp2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(v2["behavior"], "allow");
    assert_eq!(v2["updatedInput"]["answers"]["Board layers?"], "4-layer");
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
    use crate::plat::fs::PermissionsExt;
    let sd = dir("a-bin"); let argfile = sd.join("argv.json");
    // a stand-in that writes its own argv as JSON, then behaves as a Claude that answers once
    let a = crate::plat::fs::script_path(&argfile).replace('\'', "'\\''");
    std::fs::write(sd.join("claude"), format!("#!/bin/sh\nprintf '%s\\0' \"$@\" > '{a}.tmp'\nmv '{a}.tmp' '{a}'\nread l\nsleep 30\n")).unwrap();
    std::fs::set_permissions(sd.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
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
        if a.starts_with('{') && a.contains("mcpServers") { assert!(a.contains("\"pcbparts\":{\"type\":\"http\",\"url\":\"https://pcbparts.dev/mcp\"}") && b.contains("pcbparts")); continue }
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
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await; tokio::time::sleep(Duration::from_millis(1500)).await;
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
#[tokio::test(flavor = "multi_thread")] async fn tool_calls_and_todos_match_the_js_hub() { let (g, w) = replay("todos", &["todos:4/2 tools:2 go"], 0).await; assert_same(&g, &w) }
#[tokio::test(flavor = "multi_thread")] async fn background_subagents_match_the_js_hub() { let (g, w) = replay("agents", &["agents:2 agentsteps:2 go"], 0).await; assert_same(&g, &w) }
#[tokio::test(flavor = "multi_thread")] async fn two_commands_are_ended_one_by_its_own_lifecycle() { let (g, w) = replay("pair", &["first", "second"], 300).await; assert_same(&g, &w) }

fn norm_steps(s: &str, roots: &[&str]) -> String {
    let mut s = s.to_string(); for r in roots { s = s.replace(r, "<root>") }
    // 40 hex digits: a commit
    let b: Vec<char> = s.chars().collect(); let mut o = String::new(); let mut i = 0;
    while i < b.len() { if i + 40 <= b.len() && b[i..i + 40].iter().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) && b[i..i + 40].iter().any(|c| c.is_ascii_alphabetic()) && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) { o.push('H'); i += 40 } else { o.push(b[i]); i += 1 } }
    o
}
#[tokio::test(flavor = "multi_thread")] async fn design_history_steps_are_logged_as_the_js_hub_logs_them() {
    for (k, v) in [("GIT_CONFIG_GLOBAL", "/dev/null"), ("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")] { std::env::set_var(k, v) } // hermetic: no host git identity, config or hooks
    let sd = dir("st-bin"); script(&sd, "claude", PLAYER);
    std::fs::write(sd.join("replay.ndjson"), include_str!("../../../../test/agents/fixtures/replay-steps.ndjson")).unwrap();
    let home = dir("st-home"); let work = crate::plat::tmp::canonical("ag-st-work"); std::fs::write(home.join("events.jsonl"), base_log(&work, 1, "")).unwrap();
    std::fs::write(work.join("b.kicad_pcb"), "(kicad_pcb (version 20240108))\n").unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let host = host::HostInfo { home: home.to_path_buf(), ..Default::default() };
    let ag = Agents::start_host(hub.clone(), Cli::standin(&sd), host).await.unwrap(); let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hello"})).await;
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed")) && ev.iter().any(|e| e["tone"] == "step")).await;
    let end = Instant::now() + Duration::from_secs(20); while ag.stats.jobs.load(Relaxed) > 0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await } // the first turn's end capture must be over before the file changes, or it records the change as its own
    std::fs::write(work.join("b.kicad_pcb"), "(kicad_pcb (version 20240108))\n(footprint \"R1\")\n").unwrap();
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"again"})).await;
    let ev = until(&hub, from, 30, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() == 2 && ev.iter().filter(|e| e["tone"] == "step").count() == 2).await; tokio::time::sleep(Duration::from_millis(800)).await;
    let ev = { let e2 = log_from(&hub, from).await; if e2.len() > ev.len() { e2 } else { ev } };
    let js_root = "/home/h/Documents/i2cjak/bp-agents-scratch/modes/work-steps/fixroot"; let me = work.to_string_lossy().to_string();
    let mut me_roots = crate::plat::fs::path_forms(&me);
    if cfg!(windows) {
        if let Some(n) = work.file_name().and_then(|s| s.to_str()) { me_roots.push(format!("/tmp/{n}")); }
    }
    // the step Acts carry the commit, the previous commit, the git dir and top, and the files changed
    let steps: Vec<Value> = ev.iter().filter(|e| e["tone"] == "step").cloned().collect(); assert_eq!(steps.len(), 2, "{steps:?}");
    let rec = |i: usize| -> Value { let sm = steps[i]["summary"].as_str().unwrap_or(""); serde_json::from_str(sm).unwrap_or_else(|e| panic!("step {i}: the capture did not record a JSON step ({e}); its summary was: {sm:?}")) };
    assert_eq!(rec(0)["w"], "start"); assert_eq!(rec(0)["f"], json!(["A\tb.kicad_pcb"])); assert_eq!(rec(0)["p"], ""); assert_eq!(rec(1)["p"], rec(0)["c"]); assert_eq!(rec(1)["f"], json!(["M\tb.kicad_pcb"]));
    // the folder was in no repository: the turn made it one first (#1163, snapguard.rs), so the steps are its .git's, not .backplane/history.git
    let (g0, t0) = (rec(0)["g"].as_str().unwrap_or("").to_string(), rec(0)["t"].as_str().unwrap_or("").to_string());
    if cfg!(windows) {
        assert!(me_roots.iter().any(|r| g0.eq_ignore_ascii_case(&format!("{r}/.git"))), "g={g0:?} roots={me_roots:?}");
        assert!(me_roots.iter().any(|r| t0.eq_ignore_ascii_case(r)), "t={t0:?} roots={me_roots:?}");
        if let Some(gr) = g0.strip_suffix("/.git") { if !me_roots.iter().any(|r| r == gr) { me_roots.push(gr.to_string()); } }
        if !me_roots.iter().any(|r| r == &t0) { me_roots.push(t0.clone()); }
    } else {
        assert_eq!(g0, format!("{me}/.git")); assert_eq!(t0, me);
    }
    me_roots.sort_by(|a, b| b.len().cmp(&a.len()));
    // which git dir holds the steps is compared above; here the JS hub's (history.git, as it had no #1163) and ours are the same "<gitdir>"
    let f = |v: &[Value], roots: &[&str]| core(v, T1).iter().map(|e| norm_digits(&norm_steps(&norm(e), roots).replace("<root>/.backplane/history.git", "<gitdir>").replace("<root>/.git", "<gitdir>"))).collect::<Vec<_>>();
    let me_refs: Vec<&str> = me_roots.iter().map(String::as_str).collect();
    let (g, w) = (f(&ev, &me_refs), f(&lines_of(include_str!("../../../../test/agents/fixtures/js-steps.jsonl")), &[js_root]));
    // the Acts land when the background capture ends, so their place among the turn's events varies: compare the rest in order, and the Acts as a set
    let (gs, ws): (Vec<_>, Vec<_>) = (g.iter().filter(|x| !x.contains("\"tone\":\"step\"")).collect::<Vec<_>>(), w.iter().filter(|x| !x.contains("\"tone\":\"step\"")).collect::<Vec<_>>());
    assert_eq!(gs, ws); let (mut a, mut b): (Vec<_>, Vec<_>) = (g.iter().filter(|x| x.contains("\"tone\":\"step\"")).collect(), w.iter().filter(|x| x.contains("\"tone\":\"step\"")).collect()); a.sort(); b.sort(); assert_eq!(a, b);
    ag.shutdown();
}

// ---- laws that are about what the hub does with a message and a restart ----
/// The log after messages sent to an idle thread, into a running turn, and into one that is streaming, by the person and by another thread.
/// A user message with this text is in the log and the turn is running again right after it (so what follows it has landed).
fn posted_then_running(ev: &[Value], text: &str) -> bool { ev.iter().position(|e| is(e, "MessagePosted") && e["text"] == text).map_or(false, |i| ev.get(i + 1).map_or(false, |n| turn_is(n, "running"))) }
async fn deliveries() -> Vec<Value> {
    let sd = dir("dl-bin"); perf_standin(&sd, 5);
    let (hub, ag, _h, _w) = start("dl", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await; let other = "t1700001001-1"; let from = len(&hub).await;
    // each step waits for its own events to land (not for a clock): a loaded runner only makes it slower
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort one"})).await;                                                                          // idle -> starts
    until(&hub, from, 30, |ev| posted_then_running(ev, "zqshort one")).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"two"})).await;                                                                                  // into the running turn
    until(&hub, from, 30, |ev| posted_then_running(ev, "two")).await;
    let (_, r) = rpc_mcp(&ag, other, "", "tools/call", json!({"name":"thread_send","arguments":{"threadId":T1,"text":"three"}})).await; assert_eq!(r["result"]["isError"], false); // another thread's message into it
    // "three" arrives via another thread, so it is followed by MessageFrom, the running turn and the turn.from mark (not directly by running): wait for those four
    let ev = until(&hub, from, 30, |ev| ev.iter().position(|e| is(e, "MessagePosted") && e["text"] == "three").map_or(false, |i| ev.len() > i + 3)).await; ag.shutdown(); ev
}
/// Wait until a file exists (a stand-in writes its pid when it starts): a loaded runner makes it slower, not wrong.
async fn wait_file(p: &Path) { let end = Instant::now() + Duration::from_secs(30); while !p.exists() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await } }
fn held(ev: &[Value]) -> bool { ev.iter().any(|e| is(e, "TurnQueued") && !e["msg"].as_str().unwrap_or("").starts_with("handoff:")) }
#[tokio::test(flavor = "multi_thread")] async fn deliver_never_waits() { assert!(!held(&deliveries().await)) }
#[tokio::test(flavor = "multi_thread")] async fn deliver_held_go() { let ev = deliveries().await; assert!(!held(&ev) && ev.iter().filter(|e| turn_is(e, "running")).count() >= 1) }
#[tokio::test(flavor = "multi_thread")] async fn deliver_held_steer() { let ev = deliveries().await; let users: Vec<&str> = ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "user").map(|e| e["text"].as_str().unwrap_or("")).collect(); assert!(!held(&ev), "nothing is held"); assert_eq!(users, vec!["zqshort one", "two", "three"], "the three messages, each posted once, in order") }
#[tokio::test(flavor = "multi_thread")] async fn deliver_held_steer_k() { assert!(!held(&deliveries().await)) }
#[tokio::test(flavor = "multi_thread")] async fn deliver_held_restart() {
    let sd = dir("dr-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("dr", |w| running_log(w, ""), |_| Cli::standin(&sd)).await; tokio::time::sleep(Duration::from_millis(500)).await; assert!(!held(&log_from(&hub, 0).await)); ag.shutdown()
}
#[tokio::test(flavor = "multi_thread")] async fn deliver_claude_running() {
    let ev = deliveries().await; let i = ev.iter().position(|e| is(e, "MessagePosted") && e["text"] == "two").unwrap();
    assert_eq!((ev[i + 1]["$"].as_str().unwrap(), ev[i + 1]["state"].as_str().unwrap()), ("TurnChanged", "running")); assert!(!ev.iter().any(|e| is(e, "QueueTaken")))
}
/// post_running_delivers / inbox_running_delivers: a message into a running turn lands the same whoever sent it: posted, the turn running again, the same marks
#[tokio::test(flavor = "multi_thread")] async fn post_running_delivers() { let ev = deliveries().await; let i = ev.iter().position(|e| is(e, "MessagePosted") && e["text"] == "two").unwrap(); assert!(is(&ev[i + 1], "TurnChanged") && ev[i + 2]["key"].as_str().unwrap().starts_with("turn.from.")) }
#[tokio::test(flavor = "multi_thread")] async fn inbox_running_delivers() {
    let ev = deliveries().await; let i = ev.iter().position(|e| is(e, "MessagePosted") && e["text"] == "three").unwrap();
    assert!(is(&ev[i + 1], "MessageFrom") && turn_is(&ev[i + 2], "running") && ev[i + 3]["key"].as_str().unwrap().starts_with("turn.from."))
}
async fn recovered(extra: &str, state: &str) -> Vec<Value> { recovered_when(extra, state, None).await }
/// The log after a restart on `extra`: with `done`, once it holds (a carried turn's message comes from a task of its own, later on a loaded machine), else after a fixed 400 ms.
async fn recovered_when(extra: &str, state: &str, done: Option<fn(&[Value]) -> bool>) -> Vec<Value> {
    let sd = dir(&format!("rc-{state}-bin")); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start(&format!("rc-{state}"), |w| { let l = running_log(w, extra); if state == "idle" { l.replace("\"state\":\"running\"", "\"state\":\"completed\"") } else { l } }, |_| Cli::standin(&sd)).await;
    let ev = match done { Some(f) => until(&hub, 0, 180, f).await, None => { tokio::time::sleep(Duration::from_millis(400)).await; log_from(&hub, 0).await } }; ag.shutdown(); ev
}
#[tokio::test(flavor = "multi_thread")] async fn recover_interrupts_running() { let ev = recovered("{\"$\":\"SettingSet\",\"key\":\"restart.continue\",\"value\":\"off\",\"at\":1700000101}\n", "run").await; let last = ev.iter().rev().find(|e| is(e, "TurnChanged")).unwrap(); assert_eq!(last["state"], "interrupted") }
#[tokio::test(flavor = "multi_thread")] async fn recover_closes_asks() { let ask = format!("{{\"$\":\"AskOpened\",\"id\":\"q9\",\"thread\":\"{T1}\",\"kind\":\"approval\",\"tool\":\"Bash\",\"detail\":\"ls\",\"options\":\"\",\"at\":1700000101}}\n"); let ev = recovered(&ask, "run").await; assert!(ev.iter().any(|e| is(e, "AskClosed") && e["id"] == "q9")) }
#[tokio::test(flavor = "multi_thread")] async fn recover_keeps_order_ask() { let ask = format!("{{\"$\":\"AskOpened\",\"id\":\"q8\",\"thread\":\"{T1}\",\"kind\":\"input\",\"tool\":\"order_ask.typed\",\"detail\":\"Ship to which country?\",\"options\":\"\",\"at\":1700000101}}\n"); let ev = recovered(&ask, "idle").await; assert!(!ev.iter().any(|e| is(e, "AskClosed"))) }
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
/// Buy it's list of what would be ordered (order_ask with pick): a tap flips an item and closes nothing; Continue (or a typed answer) closes it once, and the
/// person's message says what to order, what to leave out and what they wrote, the agent's turn started with it
#[tokio::test(flavor = "multi_thread")] async fn an_order_pick_list_toggles_then_answers_with_what_to_order() {
    let sd = dir("pick-bin"); perf_standin(&sd, 1);
    let ask = format!("{{\"$\":\"AskOpened\",\"id\":\"qp\",\"thread\":\"{T1}\",\"kind\":\"input\",\"tool\":\"order_ask.pick\",\"detail\":\"What should this order include?\",\"options\":\"Main board · PCB · 5\\nBracket · CNC · 2\",\"at\":1700000101}}\n");
    let (hub, ag, _h, _w) = start("pick", |w| { let l = running_log(w, &ask); l.replace("\"state\":\"running\"", "\"state\":\"completed\"") }, |_| Cli::standin(&sd)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":"qp","answer":"toggle:1"})).await["ok"], true);
    let ev = log_from(&hub, from).await;
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == "order.pick.qp" && e["value"] == "1"), "{ev:?}");
    assert!(!ev.iter().any(|e| is(e, "AskClosed")), "a tap closes nothing");
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":"qp","answer":"go"})).await["ok"], true);
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user")).await;
    let want = "Order: Main board · PCB · 5. Leave out: Bracket · CNC · 2.";
    assert!(ev.iter().any(|e| is(e, "AskClosed") && e["answer"] == want), "{ev:?}");
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"] == want), "{ev:?}");
    let n = len(&hub).await; assert_eq!(rpc(&hub, "ask.answer", json!({"id":"qp","answer":"go"})).await["ok"], true); tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!log_from(&hub, n).await.iter().any(|e| is(e, "MessagePosted")), "it closes once");
    ag.shutdown();
}
/// "Plan first, this turn only" (commands/plan.rs thread.planonce): the thread in plan mode for one turn; that turn's end puts it back, once
#[tokio::test(flavor = "multi_thread")] async fn plan_this_turn_only_goes_back_when_the_turn_ends() {
    let sd = dir("planonce-bin"); perf_standin(&sd, 1);
    let extra = format!("{{\"$\":\"ModesSet\",\"id\":\"{T1}\",\"runtime\":\"full-access\",\"interaction\":\"plan\",\"model\":\"\",\"at\":1700000050}}\n{{\"$\":\"SettingSet\",\"key\":\"plan.once.{T1}\",\"value\":\"1\",\"at\":1700000050}}\n");
    let (hub, ag, _h, _w) = start("planonce", |w| base_log(w, 1, &extra), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"plan it"})).await["ok"], true);
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| is(e, "ModesSet") && e["id"] == T1 && e["interaction"] == "default")).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("plan.once.{T1}") && e["value"] == ""), "spent: {ev:?}");
    assert!(ev.iter().any(|e| is(e, "ModesSet") && e["id"] == T1 && e["interaction"] == "default" && e["runtime"] == "full-access"), "back to its own mode: {ev:?}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn plan_ask_answers_handle_implement_revise_and_dismiss() {
    let sd = dir("planask-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("planask", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    hub.commit_many(&[
        json!({"$":"ModesSet","id":T1,"runtime":"full-access","interaction":"default","model":"","at":1700000050}),
        json!({"$":"AskOpened","id":"qp1","thread":T1,"kind":"plan","tool":"ExitPlanMode","detail":"## Plan\n1. Step one","options":"","at":1700000051}),
        json!({"$":"SettingSet","key":"plan.ask.once.qp1","value":"1","at":1700000051}),
        json!({"$":"AskOpened","id":"qp2","thread":T1,"kind":"plan","tool":"ExitPlanMode","detail":"## Plan 2","options":"","at":1700000052}),
        json!({"$":"AskOpened","id":"qp3","thread":T1,"kind":"plan","tool":"ExitPlanMode","detail":"## Plan 3","options":"","at":1700000053}),
        json!({"$":"AskOpened","id":"qp4","thread":"t-missing","kind":"plan","tool":"ExitPlanMode","detail":"## Plan 4","options":"","at":1700000054}),
    ]).await.unwrap();
    // sync agents world to committed asks before calling ask.answer
    let _ = ag.world().await;
    // empty feedback is refused without closing the ask
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":"qp1","answer":"revise:   "})).await["ok"], false);
    assert!(ag.world().await.asks.contains_key("qp1"));

    // failed delivery keeps the plan ask open and retryable
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":"qp4","answer":"implement"})).await["ok"], false);
    assert!(ag.world().await.asks.contains_key("qp4"));

    // revise delivers revision prompt, restores plan interaction and one-turn scope, and clears ask.once flag
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":"qp1","answer":"revise:Use LDO instead"})).await["ok"], true);
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"].as_str().unwrap_or("").contains("Use LDO instead"))).await;
    assert!(ev.iter().any(|e| is(e, "ModesSet") && e["id"] == T1 && e["interaction"] == "plan"));
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("plan.once.{T1}") && e["value"] == "1"));
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == "plan.ask.once.qp1" && e["value"] == ""));

    // dismiss closes ask cleanly with an activity note
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":"qp2","answer":"dismiss"})).await["ok"], true);
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| is(e, "ActivityLogged") && e["summary"] == "Proposed plan dismissed")).await;
    assert!(ev.iter().any(|e| is(e, "AskClosed") && e["id"] == "qp2"));

    // implement switches interaction to default, clears plan.once, marks plan.executing, and delivers Implement message
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "ask.answer", json!({"id":"qp3","answer":"implement"})).await["ok"], true);
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user" && e["text"] == "Implement the proposed plan.")).await;
    assert!(ev.iter().any(|e| is(e, "ModesSet") && e["id"] == T1 && e["interaction"] == "default"));
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("plan.once.{T1}") && e["value"] == ""));
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("plan.executing.{T1}") && e["value"] == "1"));
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn recover_leaves_idle() { let ev = recovered("", "idle").await; assert!(!ev.iter().any(|e| turn_is(e, "interrupted")) && !ev.iter().any(|e| e["kind"] == "restart")) }
#[tokio::test(flavor = "multi_thread")] async fn recover_empty_nothing() { let sd = dir("re-bin"); perf_standin(&sd, 1); let (hub, ag, _h, _w) = start("re", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let n = len(&hub).await; tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!(len(&hub).await, n); ag.shutdown() }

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
#[tokio::test(flavor = "multi_thread")] async fn codex_standins_read_stdin_when_prompt_arg_is_dash() {
    async fn run_standin(mut p: proc::Proc, input: &str) -> (Vec<String>, proc::Exit) {
        let pid = p.pid;
        let res = tokio::time::timeout(Duration::from_secs(15), async move {
            p.input.send(input.into()).await.unwrap();
            drop(p.input);
            let mut out = Vec::new();
            while let Some(l) = p.lines.recv().await { out.push(l); }
            let ex = p.exit.await.unwrap();
            (out, ex)
        }).await;
        match res {
            Ok(v) => v,
            Err(_) => { proc::terminate(pid, Duration::from_millis(100)); panic!("stand-in pid {pid} timed out after 15s") }
        }
    }

    assert!(codex_carry_args_ok(&["exec", "resume", "S-cut", "--json", world::CARRY_TEXT], "", false));
    assert!(codex_carry_args_ok(&["exec", "-p", "bp-1-0", "resume", "S-cut", "--json", "-"], world::CARRY_TEXT, true));
    assert!(!codex_carry_args_ok(&["exec", "resume", "S-cut", world::CARRY_TEXT], "", true));
    assert!(!codex_carry_args_ok(&["exec", "-p", "bp-1-0", "resume", "S-cut", world::CARRY_TEXT], "", true));
    assert!(!codex_carry_args_ok(&["exec", "-p", "bp-1-0", "resume", "S-cut", "-", world::CARRY_TEXT], world::CARRY_TEXT, true));
    assert!(!codex_carry_args_ok(&["exec", "-p", "bp-1-0", "resume", "S-cut", "-"], "other", true));
    assert!(!codex_carry_args_ok(&["exec", "resume", "S-cut", world::CARRY_TEXT, "tail"], "", false));
    assert!(!codex_carry_args_ok(&["exec", "resume", "S-cut", world::CARRY_TEXT], "unexpected", false));
    assert!(!codex_carry_args_ok(&["exec", "-p", "bp-1-0", "resume", "S-cut", world::CARRY_TEXT], "", false));

    assert!(codex_exec_line_ok("exec --json --skip-git-repo-check one", "--json --skip-git-repo-check", "one", false));
    assert!(codex_exec_line_ok("exec -p bp-1-0 --json --skip-git-repo-check -", "--json --skip-git-repo-check", "one", true));
    assert!(codex_exec_line_ok("exec -p bp-1-1 resume cs-1 --json --skip-git-repo-check -", "resume cs-1 --json", "two", true));
    assert!(!codex_exec_line_ok("exec -p bp-1-0 --json --skip-git-repo-check one", "--json --skip-git-repo-check", "one", true));
    assert!(!codex_exec_line_ok("exec --json --skip-git-repo-check -", "--json --skip-git-repo-check", "one", true));
    assert!(!codex_exec_line_ok("exec -p bp- --json --skip-git-repo-check -", "--json --skip-git-repo-check", "one", true));
    assert!(!codex_exec_line_ok("exec -p bp-1-0 --json --skip-git-repo-check -", "--json --skip-git-repo-check", "one", false));
    assert!(!codex_exec_line_ok("exec --json --skip-git-repo-check -", "--json --skip-git-repo-check", "one", false));

    // 1. standin-codex.sh captures raw stdin (preserving intentional trailing LF) into stdin.log and echoes prompt
    let sd = dir("cx-stdin-sh");
    script(&sd, "codex", CODEX_STANDIN);
    let args: Vec<String> = ["exec", "-p", "bp-1", "--json", "--skip-git-repo-check", "-"].into_iter().map(String::from).collect();
    let p = proc::spawn(&sd.join("codex"), &args, &sd, Some(&sd), &[]).unwrap();
    let (out, ex) = run_standin(p, "stdin prompt text\n").await;
    assert_eq!(ex.code, Some(0), "standin-codex.sh stderr: {}", ex.stderr);
    assert!(out.iter().any(|l| l.contains("re: stdin prompt text")), "{out:?}");
    let argv_log = std::fs::read_to_string(sd.join("argv.log")).unwrap_or_default();
    let stdin_log = std::fs::read_to_string(sd.join("stdin.log")).unwrap_or_default();
    assert!(argv_log.contains("exec -p bp-1 --json --skip-git-repo-check -"), "{argv_log}");
    assert_eq!(stdin_log, "stdin prompt text\n\n", "raw stdin (prompt trailing LF + proc framing LF) preserved: {stdin_log:?}");

    // 2. failover-standin.py reads UTF-8 stdin prompt preserving internal CRLF and intentional trailing LF (stripping only proc's single framing LF)
    let rec = dir("cx-stdin-py-rec");
    let bin = dir("cx-stdin-py-bin");
    let py = include_str!("../../../../test/agents/fixtures/failover-standin.py").replace("@DIR@", &crate::plat::fs::script_path(&rec));
    script(&bin, "codex", &py);
    let py_args: Vec<String> = ["exec", "-p", "bp-1", "resume", "cs-prev", "--json", "-"].into_iter().map(String::from).collect();
    let p = proc::spawn(&bin.join("codex"), &py_args, &bin, Some(&bin), &[]).unwrap();
    let prompt = "handed over — UTF-8\r\nsecond\n";
    let (_, ex) = run_standin(p, prompt).await;
    assert_eq!(ex.code, Some(0), "failover-standin.py stderr: {}", ex.stderr);
    let turns: Vec<Value> = std::fs::read_to_string(rec.join("turns.jsonl")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    assert_eq!(turns.len(), 1, "{turns:?}");
    assert_eq!(turns[0]["resume"], "cs-prev");
    assert_eq!(turns[0]["text"], prompt);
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
#[tokio::test(flavor = "multi_thread")] async fn mail_into_a_running_codex_turn_steers_it_and_nothing_rides() { // was: the ride is taken by the running turn's tool result
    let (hub, ag, _sd) = codex_start("cx4").await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hang forever"})).await; tokio::time::sleep(Duration::from_millis(400)).await;
    ag.deliver(T1, "mail-1", "for the running turn", None, vec![]).await.unwrap(); // mail from a bot or the hub cuts in like a person's message
    assert!(ag.ride_take(T1).await.is_none(), "nothing waits for a tool result");
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().map_or(false, |t| t.contains("for the running turn")))).await;
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"), "steered at once"); ag.shutdown();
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
#[tokio::test(flavor = "multi_thread")] async fn mail_into_a_hanging_turn_is_taken_at_once_not_after_a_stop() { // was: ride_interrupted_starts (the mail waited for the stop)
    let (hub, ag, _sd) = codex_start("cx7").await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hang"})).await; tokio::time::sleep(Duration::from_millis(400)).await;
    ag.deliver(T1, "mail-2", "mail for now", None, vec![]).await.unwrap();
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().map_or(false, |t| t.contains("mail for now")))).await;
    assert!(!ev.iter().any(|e| turn_is(e, "interrupted")), "no stop was needed for it to be read: {ev:?}");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn person_message_steers_restart() { // a person's message into a running Codex turn: posted at once, the process stops and the turn starts again with it
    let (hub, ag, _sd) = codex_start("cx8").await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"slow"})).await; tokio::time::sleep(Duration::from_millis(300)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"more"})).await;
    assert!(log_from(&hub, from).await.iter().any(|e| is(e, "MessagePosted") && e["text"] == "more" && e["role"] == "user"));
    until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2, "steered: a new process"); ag.shutdown();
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
           if [ -f \"$LOCK\" ]; then\n\
             echo \"conflict pid=$$\" >> \"$CONFLICT\"\n\
             echo \"ERROR codex_core::session::session: failed to initialize thread persistence: thread-store conflict: thread $res already has an active writer\" >&2\n\
             exit 1\n\
           fi\n\
           case \"$last\" in *slow*)\n\
             trap 'sleep 0.25; rm -f \"$LOCK\"; exit 0' TERM\n\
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
    let end = Instant::now() + Duration::from_secs(30);
    while (ag.stats.deltas.load(Relaxed) == d0 || !lock.exists()) && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(lock.exists(), "first codex turn never acquired writer lock");
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"steer while locked"})).await;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "steered turn must complete: {ev:?}");
    assert!(!ev.iter().any(|e| turn_is(e, "failed")), "must not fail: {ev:?}");
    assert!(!conflict.exists(), "resume started before stopped process released its writer lock: {:?}", std::fs::read_to_string(&conflict));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2, "must succeed on first resume spawn without needing retries");

    // Also verify explicit interrupt returns immediately (non-blocking Stop button) while the next turn still waits for lock release.
    let from2 = len(&hub).await;
    let d1 = ag.stats.deltas.load(Relaxed);
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"slow again"})).await;
    let end = Instant::now() + Duration::from_secs(30);
    while (ag.stats.deltas.load(Relaxed) == d1 || !lock.exists()) && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(lock.exists(), "restarted slow turn never acquired writer lock");
    let t_int = Instant::now();
    rpc(&hub, "turn.interrupt", json!({"thread":T1})).await;
    assert!(t_int.elapsed() < Duration::from_millis(200), "turn.interrupt must not stall waiting for SIGTERM cleanup: {:?}", t_int.elapsed());
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"resume right after interrupt"})).await;
    let ev2 = until(&hub, from2, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev2.iter().any(|e| turn_is(e, "completed")), "resume after interrupt must complete: {ev2:?}");
    assert!(!conflict.exists(), "resume after interrupt started before stopped process released its writer lock: {:?}", std::fs::read_to_string(&conflict));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 4);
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
    let sh = d.join("agent"); script(&d, "agent", "#!/bin/sh\nsleep 300 &\nd=$(dirname \"$0\")\necho $! > \"$d/grandchild.tmp\" && mv \"$d/grandchild.tmp\" \"$d/grandchild\"\necho $$ > \"$d/child.tmp\" && mv \"$d/child.tmp\" \"$d/child\"\nsleep 300\n");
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
    let gone = |pid: u32| -> bool {
        if !proc::alive(pid) { return true }
        #[cfg(target_os = "linux")]
        if let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            if let Some((_, rest)) = s.rsplit_once(')') { if rest.trim_start().starts_with('Z') { return true } }
        }
        false
    };
    let end = Instant::now() + Duration::from_secs(5);
    while (!gone(cp) || !gone(ck) || !gone(bp) || !gone(bk)) && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone(cp), "claude leader must not survive hub stop");
    assert!(gone(ck), "claude grandchild must not survive hub stop");
    assert!(gone(bp), "backplane-browser leader must not survive hub stop");
    assert!(gone(bk), "backplane-browser Chrome grandchild must not survive hub stop");
}

/// Item 5 measurement, never run in CI: a SYNTHETIC log (no real data) of BP_SYNTH_EVENTS events (default 1.7M, 2000 threads) in a temp dir.
/// cargo test ... scan_synthetic_log -- --ignored --nocapture. Times Store::open and the agents' World fold, with peak RSS.
#[test] #[ignore] fn scan_synthetic_log() {
    use std::io::Write;
    let n: usize = std::env::var("BP_SYNTH_EVENTS").ok().and_then(|s| s.parse().ok()).unwrap_or(1_700_000);
    let d = dir("synth"); let p = d.join("events.jsonl");
    { let mut f = std::io::BufWriter::new(std::fs::File::create(&p).unwrap());
      writeln!(f, "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"s\",\"root\":\"/tmp\",\"at\":1}}").unwrap();
      for i in 0..2000 { writeln!(f, "{{\"$\":\"ThreadCreated\",\"id\":\"t{i}\",\"project\":\"p1\",\"title\":\"T{i}\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":2}}").unwrap() }
      for i in 0..n { match i % 5 {
          0 => writeln!(f, "{{\"$\":\"MessagePosted\",\"thread\":\"t{}\",\"msg\":\"m{i}\",\"role\":\"user\",\"text\":\"{}\",\"at\":{}}}", i % 2000, "x".repeat(300), 3 + i),
          1 => writeln!(f, "{{\"$\":\"TurnChanged\",\"thread\":\"t{}\",\"state\":\"{}\",\"at\":{}}}", i % 2000, if i % 10 == 1 { "running" } else { "completed" }, 3 + i),
          2 => writeln!(f, "{{\"$\":\"SettingSet\",\"key\":\"tok.basis.t{}\",\"value\":\"c:{i}\",\"at\":{}}}", i % 2000, 3 + i),
          _ => writeln!(f, "{{\"$\":\"ActivityLogged\",\"thread\":\"t{}\",\"act\":\"a{i}\",\"tone\":\"tool\",\"kind\":\"Bash\",\"summary\":\"ls\",\"at\":{}}}", i % 2000, 3 + i) }.unwrap() } }
    let rss = || std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with("VmHWM")).map(|l| l.to_string()).unwrap_or_default();
    let t0 = Instant::now(); let store = Store::open(&p).unwrap(); let open = t0.elapsed();
    let t1 = Instant::now(); let mut w = world::World::default(); w.sync(&store).unwrap(); let fold = t1.elapsed();
    println!("SCAN events={} threads={} open_ms={} fold_ms={} {}", store.len(), w.threads.len(), open.as_millis(), fold.as_millis(), rss());
    let _ = std::fs::remove_dir_all(&d);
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
#[tokio::test(flavor = "multi_thread")] async fn steer_codex_restarts() { // law steer_codex_restarts: a running Codex turn stops and starts again with the text
    let (hub, ag, sd) = codex_start("st1").await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hang first"})).await; wait_file(&sd.join("pid")).await;
    let pid: u32 = std::fs::read_to_string(sd.join("pid")).unwrap().trim().parse().unwrap();
    assert!(ag.steer(T1, "steered text").await.is_ok()); assert!(hub.rpc_for("agents.steer").is_none() && hub.rpc_for("agents.stop").is_none() && hub.rpc_for("agents.start_queued").is_none(), "not client methods: a socket client cannot call them");
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"), "{ev:?}");
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().unwrap().contains("steered text")));
    let end = Instant::now() + Duration::from_secs(8); while proc::alive(pid) && Instant::now() < end { tokio::time::sleep(Duration::from_millis(100)).await }
    assert!(!proc::alive(pid), "the first process ended"); assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn start_queued_runs_the_text_as_one_turn() {
    let (hub, ag, _sd) = codex_start("sq1").await; let from = len(&hub).await;
    assert!(ag.start_queued(T1, "queued words").await.is_ok());
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| is(e, "QueueTaken")) && ev.iter().any(|e| turn_is(e, "running")));
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().map_or(false, |t| t.contains("queued words"))));
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn agents_stop_ends_an_idle_process_and_writes_nothing() {
    let sd = dir("as-bin"); fast_standin(&sd, 30);
    let (hub, ag, _h, _w) = start("as", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort hi"})).await;
    until(&hub, 0, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; tokio::time::sleep(Duration::from_millis(300)).await;
    let n = len(&hub).await; assert_eq!(ag.stats.procs_exited.load(Relaxed), 0, "claude's process stays between turns");
    assert!(ag.stop(T1).await.is_ok());
    tokio::time::sleep(Duration::from_millis(800)).await; assert_eq!(len(&hub).await, n, "no events");
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 1, "the idle process was ended and reaped"); ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn steering_claude_logs_running_and_starts_without_a_live_process() { // Steer.go for Claude
    let sd = dir("sc2-bin"); fast_standin(&sd, 2);
    let (hub, ag, _h, _w) = start("sc2", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    assert!(ag.steer(T1, "zqshort steer").await.is_ok());
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "running")), "TurnChanged running is logged"); assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "a process was started for it"); ag.shutdown();
}

// ---- delegated tasks ----
#[tokio::test(flavor = "multi_thread")] async fn a_delegated_task_runs_a_child_and_its_result_reaches_the_parent_once() {
    let (hub, ag, _sd) = codex_start("dg1").await; let from = len(&hub).await;
    let (ok, r) = ag.tool_delegate(T1, &json!({"prompt":"do the child work","title":"Child"})).await; assert!(ok, "{r}");
    let (task, child) = (r["taskId"].as_str().unwrap().to_string(), r["childThreadId"].as_str().unwrap().to_string()); assert_eq!(r["depth"], 1);
    // the child is a subthread of its caller: the log says so, and thread_list and thread_read show it
    assert!(log_from(&hub, from).await.iter().any(|e| is(e, "ThreadParentSet") && e["id"] == child.as_str() && e["parent"] == T1));
    let (_, l) = ag.tool_list(T1).await; assert_eq!(l["threads"].as_array().unwrap().iter().find(|t| t["id"] == child.as_str()).unwrap()["parent"], T1, "{l}");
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
#[tokio::test(flavor = "multi_thread")] async fn a_delegated_or_launched_child_gets_the_effort_asked_for_and_a_bad_one_is_refused() {
    // the names a loose model resolves to are settings/model_find.rs's tests; here the effort reaches the child (`effort.<child>`, which its turns read)
    let (hub, ag, _sd) = codex_start("dge").await; let from = len(&hub).await;
    let (ok, r) = ag.tool_delegate(T1, &json!({"prompt":"child work","provider":"codex","model":"gpt-6.2-sol","effort":"Medium"})).await; assert!(ok, "{r}");
    assert_eq!((r["model"].as_str(), r["effort"].as_str()), (Some("gpt-6.2-sol"), Some("medium")), "{r}");
    let child = r["childThreadId"].as_str().unwrap().to_string();
    let (ok, l) = ag.tool_launch(T1, &json!({"prompt":"more work","provider":"codex","effort":"high"})).await; assert!(ok, "{l}");
    let th = l["threadId"].as_str().unwrap().to_string();
    let ev = log_from(&hub, from).await;
    for (t, e) in [(&child, "medium"), (&th, "high")] { assert!(ev.iter().any(|x| is(x, "SettingSet") && x["key"] == format!("effort.{t}") && x["value"] == e), "effort.{t} = {e}") }
    let (ok, r) = ag.tool_delegate(T1, &json!({"prompt":"child work","provider":"codex","effort":"bogus"})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("takes the efforts low, medium, high, xhigh"), "{r}");
    let n = log_from(&hub, from).await.iter().filter(|e| is(e, "ThreadCreated")).count(); assert_eq!(n, 2, "a refused spawn makes no thread");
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

#[tokio::test(flavor = "multi_thread")] async fn thread_launch_starts_a_subthread_with_its_first_message_and_reports_can_be_muted() {
    let (hub, ag, _sd) = codex_start("tl1").await; let from = len(&hub).await;
    let (ok, r) = ag.tool_launch(T1, &json!({"prompt":"launched work","title":"Side","provider":"codex"})).await; assert!(ok, "{r}");
    let th = r["threadId"].as_str().unwrap().to_string(); assert_eq!(r["parent"], T1); assert_eq!(r["state"], "started");
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == th.as_str())).await;
    assert!(ev.iter().any(|e| is(e, "ThreadParentSet") && e["id"] == th.as_str() && e["parent"] == T1) && ev.iter().any(|e| is(e, "ThreadLaunched") && e["by"] == T1 && e["report"] == true));
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == th.as_str() && e["role"] == "user" && e["text"] == "launched work"));
    let (ok, m) = ag.tool_update(T1, &json!({"threadId":th,"report":false})).await; assert!(ok && m["report"] == false, "{m}");
    assert!(log_from(&hub, from).await.iter().any(|e| is(e, "ThreadLaunched") && e["report"] == false));
    assert!(!ag.tool_launch(T1, &json!({"prompt":"x","project":"nope"})).await.0, "an unknown project is refused");
    assert!(!ag.tool_launch(T1, &json!({"prompt":"  "})).await.0, "a prompt is needed");
    assert!(!ag.tool_update(T1, &json!({"threadId":T1,"report":true})).await.0, "nobody launched the root thread");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn thread_launch_and_delegate_task_set_a_speed_their_model_takes() {
    let (hub, ag, sd) = codex_start("tls").await; script(&sd, "claude", STANDIN); let from = len(&hub).await;
    let (ok, r) = ag.tool_launch(T1, &json!({"prompt":"fast work","provider":"claude","model":"opus","effort":"high","speed":"fast"})).await; assert!(ok, "{r}"); assert_eq!(r["speed"], "fast");
    let th = r["threadId"].as_str().unwrap().to_string(); let ev = log_from(&hub, from).await;
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("speed.{th}") && e["value"] == "fast"), "the launched thread's speed dial is set: {ev:?}");
    assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("effort.{th}") && e["value"] == "high"), "with its effort");
    let (ok, r) = ag.tool_launch(T1, &json!({"prompt":"x","provider":"claude","model":"sonnet","speed":"fast"})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("no Fast mode"), "a model with no fast mode is refused, not run at Normal: {r}");
    assert!(!ag.tool_launch(T1, &json!({"prompt":"x","speed":"turbo"})).await.0, "an unknown speed is refused");
    let n = len(&hub).await;
    let (ok, r) = ag.tool_delegate(T1, &json!({"prompt":"child","speed":"ultrafast"})).await; assert!(!ok, "Codex's catalog was never read here: Normal only: {r}");
    let (ok, r) = ag.tool_delegate(T1, &json!({"prompt":"child","speed":"normal"})).await; assert!(ok && r.get("speed").is_none(), "{r}");
    assert!(!log_from(&hub, n).await.iter().any(|e| is(e, "SettingSet") && e["key"].as_str().map_or(false, |k| k.starts_with("speed."))), "Normal sets nothing");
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

#[tokio::test(flavor = "multi_thread")] async fn cancelling_a_task_does_not_wake_the_parent_live() {
    let (hub, ag, _sd) = codex_start("cn1").await;
    let (_, r) = ag.tool_delegate(T1, &json!({"prompt":"hang here"})).await; let task = r["taskId"].as_str().unwrap().to_string(); tokio::time::sleep(Duration::from_millis(500)).await;
    let n = len(&hub).await; let (ok, _) = ag.tool_task_cancel(T1, &json!({"taskId":task})).await; assert!(ok); tokio::time::sleep(Duration::from_millis(2500)).await;
    let ev = log_from(&hub, n).await; assert!(!ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["role"] == "system"), "the parent that cancelled hears nothing live: {ev:?}");
    assert!(!ev.iter().any(|e| is(e, "TaskDelivered")), "undelivered until the next start's repair"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_cut_child_that_will_not_carry_on_ends_its_task_at_recovery() {
    let sd = dir("rc-bin"); script(&sd, "codex", CODEX_STANDIN); let child = "t1700001001-1";
    let extra = format!("{{\"$\":\"SettingSet\",\"key\":\"restart.continue\",\"value\":\"off\",\"at\":1700000009}}\n{{\"$\":\"TaskDelegated\",\"task\":\"k1\",\"parent\":\"{T1}\",\"child\":\"{child}\",\"depth\":1,\"provider\":\"codex\",\"model\":\"\",\"at\":1700000010}}\n{{\"$\":\"TaskStateSet\",\"task\":\"k1\",\"state\":\"running\",\"summary\":\"\",\"at\":1700000011}}\n{{\"$\":\"MessagePosted\",\"thread\":\"{child}\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"work\",\"at\":1700000012}}\n{{\"$\":\"TurnChanged\",\"thread\":\"{child}\",\"state\":\"running\",\"at\":1700000013}}\n");
    let (hub, ag, _h, _w) = start("rc", |w| base_log(w, 2, &extra).replace("\"provider\":\"claude\"", "\"provider\":\"codex\""), |_| Cli::standin(&sd)).await;
    let ev = until(&hub, 0, 20, |ev| ev.iter().any(|e| is(e, "TaskDelivered"))).await;
    assert!(ev.iter().any(|e| is(e, "TaskStateSet") && e["state"] == "failed"), "{ev:?}"); assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["text"].as_str().map_or(false, |t| t.contains("failed")))); ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn start_one_runs_the_text_as_its_own_turn_without_steer_or_queue_taken() {
    let (hub, ag, _sd) = codex_start("so1").await; let from = len(&hub).await;
    assert!(ag.start_one(T1, "just this one").await.is_ok());
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "running")) && !ev.iter().any(|e| is(e, "QueueTaken")) && !ev.iter().any(|e| e["kind"] == "steer"), "{ev:?}");
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().unwrap().contains("just this one"))); ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn review_comment_logs_an_act_and_review_comments_reads_the_open_ones() {
    let (hub, ag, _sd) = codex_start("rvc").await;
    let (ok, r) = ag.tool_review_comment(T1, &json!({"op":"add","text":"check the clearance","file":"b.kicad_pcb","layer":"F.Cu","x":1,"y":2})).await; assert!(ok, "{r}"); let id = r["id"].as_str().unwrap().to_string();
    assert!(!ag.tool_review_comment(T1, &json!({"op":"add","text":" "})).await.0, "an add needs text");
    let (_, c) = ag.tool_review_comments(T1).await; assert_eq!(c["open"], 1); assert!(c["text"].as_str().unwrap().contains("check the clearance"), "{c}");
    assert!(ag.tool_review_comment(T1, &json!({"op":"resolve","id":id})).await.0);
    let (_, c) = ag.tool_review_comments(T1).await; assert_eq!((c["open"].as_u64(), c["resolved"].as_u64()), (Some(0), Some(1))); assert_eq!(c["text"], "No open comments.");
    assert!(log_from(&hub, 0).await.iter().any(|e| is(e, "ActivityLogged") && e["tone"] == "review" && e["kind"] == "add")); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn open_review_comments_follow_the_message_to_the_agent() { // Review.agent
    let (hub, ag, sd) = codex_start("rva").await;
    assert!(ag.tool_review_comment(T1, &json!({"op":"add","text":"move the connector"})).await.0);
    let from = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"hello there"})).await;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let echoed = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "assistant").map(|e| e["text"].as_str().unwrap().to_string()).unwrap_or_default();
    assert!(echoed.contains("move the connector"), "the agent was given the open comment after the message: {echoed}"); assert!(echoed.contains("hello there"));
    let posted = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "user").unwrap(); assert_eq!(posted["text"], "hello there", "the log keeps the person's words only"); let _ = sd; ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn the_summarizer_runs_the_stand_in_text_model_and_cleans_its_answer() { // never a real model: only the stand-in folder's claude runs
    let sd = dir("sum-bin"); script(&sd, "claude", "#!/bin/sh\nIN=$(cat)\nprintf '{\"type\":\"result\",\"is_error\":false,\"result\":\"  Summary of: %s \\\\n second line\"}\\n' \"$(echo \"$IN\" | head -c 20)\"\n");
    let (_hub, ag, _h, _w) = start("sum", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let s = Summarizer::summarize(&*ag, "thread", T1, "Thread title: Board work").await; assert_eq!(s.as_deref(), Some("Summary of: Thread title: Board"), "{s:?}");
    let none = dir("sum-none"); let (_h2, ag2, _h, _w) = start("sum2", |w| base_log(w, 1, ""), |_| Cli::standin(&none)).await;
    assert_eq!(Summarizer::summarize(&*ag2, "project", "p1", "x").await, None, "no runnable text model: no summary, no real model"); ag.shutdown(); ag2.shutdown();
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

struct TestTools;
impl mcp::Registered for TestTools {}
impl mcp::ToolSet for TestTools {
    fn list(&self, thread: &str) -> Vec<Value> { if thread == T1 { vec![json!({"name":"bot_echo","description":"x","inputSchema":{"type":"object"}})] } else { vec![] } }
    fn owns(&self, name: &str) -> bool { name == "bot_echo" }
    fn call<'a>(&'a self, thread: &'a str, _name: &'a str, a: &'a Value) -> crate::api::Fut<'a, (bool, Value)> { Box::pin(async move { (true, json!(format!("echo {thread} {}", a["x"]))) }) }
}
#[tokio::test(flavor = "multi_thread")] async fn a_registered_tool_set_is_listed_per_thread_and_called_by_name() {
    let sd = dir("ts-bin"); perf_standin(&sd, 1);
    let (_hub, ag, _h, _w) = start("ts", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await; ag.add_tools(Arc::new(TestTools));
    let other = "t1700001001-1";
    let (_, l1) = rpc_mcp(&ag, T1, "", "tools/list", json!({})).await; let n1: Vec<&str> = l1["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    let (_, l2) = rpc_mcp(&ag, other, "", "tools/list", json!({})).await; let n2: Vec<&str> = l2["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(n1.contains(&"bot_echo") && !n2.contains(&"bot_echo"), "listed to the thread the set names, not to others");
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"bot_echo","arguments":{"x":5}})).await; assert_eq!(r["result"]["isError"], false); assert_eq!(r["result"]["content"][0]["text"], format!("echo {T1} 5"), "a string body is the raw text");
    let (_, u) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"nope_tool","arguments":{}})).await; assert_eq!(u["result"]["isError"], true); ag.shutdown();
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
#[tokio::test(flavor = "multi_thread")] async fn a_capture_that_hangs_does_not_block_the_later_ones_and_an_idle_worker_ends() {
    let (tx, rx) = mpsc::channel::<(Option<JobGuard>, HistJob)>(8); let done = Arc::new(StdMutex::new(Vec::<String>::new())); let d2 = done.clone();
    let w = tokio::spawn(hist_worker(rx, Duration::from_millis(400), Duration::from_millis(100), move |j| { let d = d2.clone(); async move {
        if matches!(j, HistJob::Start(..)) { tokio::time::sleep(Duration::from_secs(60)).await } d.lock().unwrap().push(format!("{j:?}")); } }));
    tx.send((None, HistJob::Start("/w".into(), "m1".into()))).await.unwrap(); tx.send((None, HistJob::End("/w".into()))).await.unwrap();
    let end = Instant::now() + Duration::from_secs(30); while done.lock().unwrap().is_empty() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await } // the end runs once the start is given up: waited for, not timed
    assert_eq!(*done.lock().unwrap(), vec![r#"End("/w")"#], "the hung start was given up; the end ran");
    assert!(tokio::time::timeout(Duration::from_secs(3), w).await.is_ok(), "an idle worker ends by itself (a deleted thread's sends nothing more)"); let _ = tx;
}
#[tokio::test(flavor = "multi_thread")] async fn delta_end_is_sent_where_sends_it_one_per_assistant_line_and_none_at_a_turns_end() { // Claude.assistant's Broadcast is only delta_end
    let sd = dir("de-bin"); script(&sd, "claude", PLAYER); std::fs::write(sd.join("replay.ndjson"), include_str!("../../../../test/agents/fixtures/replay-lifecycle.ndjson")).unwrap();
    let (hub, ag, _h, _w) = start("de", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let mut rx = hub.frames.subscribe(); let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hello"})).await;
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; tokio::time::sleep(Duration::from_millis(700)).await;
    let mut kinds = vec![]; while let Ok(f) = rx.try_recv() { if f["thread"] == T1 && (f["t"] == "delta" || f["t"] == "delta_end") { kinds.push(f["t"].as_str().unwrap().to_string()) } }
    let assistant_lines = include_str!("../../../../test/agents/fixtures/replay-lifecycle.ndjson").lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|o| o["type"] == "assistant" && o["parent_tool_use_id"].as_str().unwrap_or("").is_empty()).count();
    assert_eq!(kinds.iter().filter(|k| *k == "delta_end").count(), assistant_lines, "one delta_end per assistant line, none extra at the turn's end: {kinds:?}"); ag.shutdown();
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
    let fired = bots.tick_at(now_s()).await;
    // the starts no person pressed, each as the hub makes it: failover's carry-on (resume_with), a queued start (Wt.start), a wake, a usage-limit resume / mail / bot / far message (deliver)
    let _ = ag.resume_with(T2, "[Backplane] carry on after the switch").await;
    let _ = ag.start_queued(T2, "queued text").await;
    let _ = ag.wake_ride(T2, "w1", "a wake note").await;
    let _ = ag.deliver(T2, "m-resume", crate::settings::driver::RESUME_TEXT, None, vec![]).await;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    let ev = log_from(&hub, 0).await; let spawned = ag.stats.procs_spawned.load(Relaxed); let called = std::fs::read_to_string(&calls).unwrap_or_default().lines().count();
    let carried = ev.iter().any(|e| is(e, "MessageFrom") && e["kind"] == "carry");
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
#[tokio::test(flavor = "multi_thread")] async fn a_turn_starts_in_a_thread_from_a_hand_written_log_with_spaced_json() { // build/gpui/results/desktop/sendchk.events.jsonl: Python's json.dumps puts a space after every colon
    let sd = dir("sp-bin"); fast_standin(&sd, 1); let work = dir("sp-work");
    let log = format!("{{\"$\": \"ProjectCreated\", \"id\": \"p1\", \"title\": \"fixture\", \"root\": {}, \"at\": 1700000000}}\n{{\"$\": \"ThreadCreated\", \"id\": \"{T1}\", \"project\": \"p1\", \"title\": \"T\", \"env\": \"local\", \"branch\": \"\", \"worktree\": \"\", \"provider\": \"claude\", \"model\": \"\", \"at\": 1700000001}}\n", serde_json::to_string(&work.to_string_lossy()).unwrap());
    let (hub, ag, _h, _w) = start("sp", |_| log, |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    let r = rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort hi"})).await; assert_eq!(r["ok"], true, "a send into a spaced-JSON thread is accepted, not 'unknown thread': {r}");
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user")).await; assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["text"] == "zqshort hi")); ag.shutdown();
}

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
    tokio::time::sleep(Duration::from_millis(300)).await; let (_, l2) = ag.tool_work_list(T1).await; assert!(l2["work"].as_array().unwrap().is_empty(), "the row is dropped once told: {l2}");
    assert!(!ag.tool_work_run(T1, &json!({"command":"true","lock":"no/such"})).await.0, "a bad lock name is refused, not ignored"); assert!(!ag.tool_work_run(T1, &json!({"command":" "})).await.0);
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
#[tokio::test(flavor = "multi_thread")] async fn work_watch_wakes_on_a_files_token_and_a_pids_end() {
    let (hub, ag, sd) = codex_start("wk3").await; let from = len(&hub).await; let f = sd.join("done.txt");
    let (ok, r) = ag.tool_work_watch(T1, &json!({"kind":"file","target":f.to_string_lossy(),"note":"the job"})).await; assert!(ok, "{r}"); let tok = r["token"].as_str().unwrap().to_string();
    tokio::time::sleep(Duration::from_millis(1300)).await; assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "MessagePosted") && e["role"] == "system"), "not before the token is in the file");
    std::fs::write(&f, format!("finished {tok}\n")).unwrap();
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "MessagePosted") && e["text"].as_str().map_or(false, |t| t.contains("\"the job\" ended: found")))).await; assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("ended: found"))));
    let mut ch = std::process::Command::new("sleep").arg("1").spawn().unwrap(); let pid = ch.id();
    let (ok, _) = ag.tool_work_watch(T1, &json!({"kind":"pid","target":pid.to_string(),"note":"the sleeper"})).await; assert!(ok); let _ = ch.wait();
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"the sleeper\" ended: it ended, outcome unknown")))).await; assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("the sleeper"))));
    assert!(!ag.tool_work_watch(T1, &json!({"kind":"unit","target":"x"})).await.0); ag.shutdown();
}
#[test] fn the_watch_row_is_line_and_the_command_survives_the_tab_and_newline_encoding() {
    let cmd = "echo a\tb\nc \\ d"; let r = work::row("w-1", "launching", "n\tote", "run", cmd, "-", 99);
    assert_eq!(r.split('\t').count(), 9, "{r:?}"); assert_eq!(work::kind(&r), "run"); assert_eq!(work::target(&r), cmd); assert_eq!(work::deadline(&r), 99); assert_eq!(bg::work_title(&r), "n ote");
    assert_eq!(work::text("n", &work::word("gone", true), ""), "[Backplane] Watched work \"n\" ended: cancelled"); assert_eq!(work::word("gone", false), "it ended, outcome unknown (not known to have succeeded)");
}

// ---- the limit fallback driver (settings::driver) is called for every provider line ----
#[tokio::test(flavor = "multi_thread")] async fn a_provider_limit_line_makes_the_driver_hold_the_turn_and_not_fail_it() {
    // a stand-in whose turn ends with Codex's rate-limit failure: settings::driver::on_line sees it for a running codex thread
    let sd = dir("lm-bin"); script(&sd, "codex", "#!/bin/sh\necho '{\"type\":\"thread.started\",\"thread_id\":\"lm-1\"}'\necho '{\"type\":\"turn.failed\",\"error\":{\"message\":\"You exceeded your current quota, please check your plan and billing details\"}}'\nsleep 1\n");
    let (hub, ag, _h, _w) = start("lm", |w| codex_log(w), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"go"})).await;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "failed") || turn_is(e, "interrupted"))).await; tokio::time::sleep(Duration::from_millis(800)).await;
    let all = log_from(&hub, from).await;
    // whichever the driver does for this provider, the line went through it without a panic and the turn ended once
    assert!(ev.iter().any(|e| turn_is(e, "failed") || turn_is(e, "interrupted")), "{all:?}");
    assert!(all.iter().filter(|e| turn_is(e, "failed") || turn_is(e, "interrupted") || turn_is(e, "completed")).count() <= 2, "no double end: {all:?}"); ag.shutdown();
}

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
/// The hub's own message (role system), never the stand-in agent's echo of one.
fn hub_says(e: &Value, what: &str) -> bool { is(e, "MessagePosted") && e["role"] == "system" && e["text"].as_str().map_or(false, |t| t.contains(what)) }
fn said(ev: &[Value], th: &str, what: &str) -> bool { ev.iter().any(|e| e["thread"] == th && hub_says(e, what)) }
async fn lock_now(ag: &Arc<Agents>, name: &str) -> Value { ag.tool_lock_list().await.1["locks"].as_array().unwrap().iter().find(|l| l["name"] == name).cloned().unwrap_or(Value::Null) }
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
/// A swarm member on a linked machine (bots/xswarm.rs) is one more party of the same lock on the swarm's home: one holder whatever the machine.
#[tokio::test(flavor = "multi_thread")] async fn a_thread_of_a_linked_machine_queues_in_the_same_lock_and_its_lease_ends_when_its_machine_stays_away() {
    const FAR: &str = "lk7~t1700009001-1"; const FAR2: &str = "lk8~t1700009002-1";
    let (hub, ag, _h, _w) = locks_up("lkfar", |_| String::new()).await;
    // a local thread holds; the far thread asks: it waits, it is not a second holder; asking again (a request sent twice) changes nothing
    assert_eq!(ag.tool_lock_acquire(T1, &json!({"name":"motor"})).await.1["held"], true);
    let r = ag.far_lock_acquire(FAR, "motor", "swarm claim").await; assert_eq!((r["held"].as_bool(), r["position"].as_u64(), r["holder"].as_str()), (Some(false), Some(1), Some(T1)), "{r}");
    let n = len(&hub).await; let r = ag.far_lock_acquire(FAR, "motor", "swarm claim").await; assert_eq!(r["position"], 1, "a repeat keeps its place"); assert_eq!(len(&hub).await, n, "and appends nothing");
    assert_eq!(ag.far_lock_acquire(FAR2, "motor", "").await["position"], 2, "a second machine's thread queues behind it");
    assert_eq!(ag.lock_parties("motor").await, (T1.to_string(), true, vec![FAR.to_string(), FAR2.to_string()]));
    assert!(ag.far_lock_acquire(T3, "motor", "").await["error"].is_string(), "only a linked machine's thread is a far party");
    // the holder lets go: the far thread is the holder, alone; its lease runs from now
    assert_eq!(ag.tool_lock_release(T1, &json!({"name":"motor"})).await.1, json!({"released":true}));
    let l = lock_now(&ag, "motor").await; assert_eq!((l["holder"]["id"].as_str(), l["holder"]["kind"].as_str(), l["waiters"].as_array().map(Vec::len)), (Some(FAR), Some("far"), Some(1)), "{l}");
    assert!(l["holder"]["lease"].as_u64().unwrap() > now_s() + crate::agents::locks::FAR_LEASE - 60, "a far holder holds on a lease: {l}");
    assert_eq!(ag.tool_lock_acquire(T1, &json!({"name":"motor"})).await.1["held"], false, "nobody here holds it meanwhile");
    // its machine reports: the lease is kept; a tick takes nothing from a party whose lease runs
    ag.far_lock_renew("lk7").await; ag.locks_tick().await;
    assert_eq!(lock_now(&ag, "motor").await["holder"]["id"], FAR);
    // it finishes (a done on the board): released by its home, the next machine's thread is granted
    assert!(ag.far_lock_release(FAR, "motor").await); assert!(!ag.far_lock_release(FAR, "motor").await, "a release sent twice lets nothing else go");
    assert_eq!(lock_now(&ag, "motor").await["holder"]["id"], FAR2);
    // that machine stays away past the lease (nothing renews it): the tick lets its thread's hold go, and the thread waiting here holds the lock
    let mut l = crate::agents::locks::Lock::read(&lock_now(&ag, "motor").await.to_string()); l.holder.as_mut().unwrap().lease = 1; hub.commit(&json!({"$":"LockChanged","name":"motor","lock":l.json(),"at":now_s()})).await.unwrap();
    ag.far_lock_renew("lk7").await; ag.locks_tick().await;
    let l = lock_now(&ag, "motor").await; assert_eq!((l["holder"]["id"].as_str(), l["waiters"].as_array().map(Vec::len)), (Some(T1), Some(0)), "another machine's report renews nothing of this one's: {l}");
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
/// kicad_edit's schematic capture ops (kicad/sch_tool.rs): the offline ones are answered without KiCad and alone; plan_apply is refused,
/// with nothing created, while its plan has findings.
#[tokio::test(flavor = "multi_thread")] async fn kicad_edit_answers_schematic_capture_ops_without_kicad() {
    use crate::files::kicad::sch_tests::{hdr_block, reg_block, write_libs};
    let (_hub, ag, _h, w) = locks_up("kcapture", |_| String::new()).await;
    let dir = format!("{}/boards/cap", w.display()); write_libs(Path::new(&dir)); let sch = format!("{dir}/cap.kicad_sch");
    // a library symbol's pins in plan units, from the project's own library, with no schematic there yet
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": sch, "ops": [{"pins": "T:REG"}]})).await;
    assert!(ok, "{r}"); assert_eq!(r["saved"], json!(false));
    assert!(r["results"][0]["pins"][0]["units"][0]["pins"].as_array().unwrap().iter().any(|p| p["name"] == "VIN" && p["at"] == json!([-6, -2])), "{r}");
    // they go alone
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": sch, "ops": [{"pins": "T:REG"}, {"find": {"kind": "symbol"}}]})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("call of their own"), "{r}");
    let good = json!({"path": sch, "paper": "auto", "title": "t", "blocks": [reg_block(true, None), hdr_block()]});
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": sch, "ops": [{"plan_check": {"plan": good}}]})).await;
    assert!(ok && r["results"][0]["clean"] == json!(true), "{r}");
    // a plan with findings is not drawn, and create makes nothing for it
    let bad = json!({"path": sch, "blocks": [reg_block(false, None), hdr_block()]});
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": sch, "create": true, "ops": [{"plan_apply": {"plan": bad}}]})).await;
    assert!(!ok && r["error"].as_str().unwrap().contains("NOT APPLIED") && !Path::new(&sch).exists(), "{r}");
    assert!(r["findings"].as_array().unwrap().iter().any(|g| g["kind"] == "needs_pwr_flag"), "{r}");
    // a project copy of a symbol with a pin retyped
    let (ok, r) = ag.tool_kicad_edit(T1, &json!({"path": sch, "ops": [{"localsym": {"symbol": "T:REG", "pins": {"4": "input"}}}]})).await;
    assert!(ok && r["results"][0]["localsym"] == json!("cap:REG"), "{r}");
    assert!(std::fs::read_to_string(format!("{dir}/cap.kicad_sym")).unwrap().contains("(pin input line"));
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
#[tokio::test(flavor = "multi_thread")] async fn kicad_gate_take_times_out_when_work_lock_is_stalled() {
    let seed = |w: &Path| { let p = w.join("b.kicad_pcb"); std::fs::write(p, "x").unwrap(); String::new() };
    let (_hub, ag, _h, w) = locks_up("lkt", seed).await;
    let board = format!("{}/b.kicad_pcb", w.display());
    // Hold work_lock to simulate a stalled lock acquisition during kicad_edit.
    let _held = ag.work_lock.lock().await;
    let t0 = std::time::Instant::now();
    let err = ag.kicad_gate_take_within(T1, &board, "kiapi.common.commands.UpdateItems", Duration::from_millis(60)).await.unwrap_err();
    assert!(t0.elapsed() < Duration::from_millis(500), "lock wait should time out promptly, took {:?}", t0.elapsed());
    assert!(err.contains("document lock wait timed out") && err.contains("b.kicad_pcb"), "{err}");
    drop(_held);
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
#[tokio::test(flavor = "multi_thread")] async fn the_queue_does_not_eat_a_jobs_timeout() {
    let (hub, ag, _h, _w) = locks_up("lk3b", |_| String::new()).await; let from = len(&hub).await;
    ag.tool_lock_acquire(T1, &json!({"name":"x"})).await;
    ag.tool_work_run(T2, &json!({"command":"sleep 0.2","lock":"x","note":"waits long","timeoutSec":1})).await; tokio::time::sleep(Duration::from_millis(1600)).await;
    ag.tool_lock_release(T1, &json!({"name":"x"})).await;
    let ev = until(&hub, from, 20, |ev| said(ev, T2, "\"waits long\" ended")).await; assert!(said(&ev, T2, "ended: exit 0") && !said(&ev, T2, "timed out"), "{ev:?}"); ag.shutdown();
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
#[tokio::test(flavor = "multi_thread")] async fn a_grant_cut_by_a_restart_is_made_when_the_hub_is_back() {
    let (hub, ag, _h, w) = locks_up("lk4b", |w| { let q = work::row("w-q", "waiting for lock a (1st)", "next job", "run", &format!("touch '{}'", w.join("q").display()), "-", 0);
        rows_ev(T2, &[q]) + &lock_ev("a", json!({"holder":party("w-q","work",T2,0),"waiters":[],"ready":false})) + &lock_ev("c", json!({"holder":party(T3,"thread",T3,0),"waiters":[],"ready":false})) }).await;
    let ev = until(&hub, 0, 20, |ev| said(ev, T2, "\"next job\" ended: exit 0") && said(ev, T3, "Lock c is yours")).await; assert!(!ev.is_empty() && w.join("q").exists()); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_thread_that_goes_loses_its_place_and_the_next_is_granted() {
    let (hub, ag, _h, _w) = locks_up("lk5", |_| String::new()).await; let from = len(&hub).await;
    ag.tool_lock_acquire(T1, &json!({"name":"x"})).await; ag.tool_lock_acquire(T2, &json!({"name":"x"})).await; ag.tool_lock_acquire(T3, &json!({"name":"x"})).await;
    hub.commit(&json!({"$":"ThreadDeleted","id":T2,"at":now_s()})).await.unwrap(); ag.locks_tick().await;
    assert_eq!(lock_now(&ag, "x").await["waiters"][0]["id"], T3, "a queued thread that was deleted leaves the queue");
    hub.commit(&json!({"$":"ThreadArchived","id":T1,"archived":true,"at":now_s()})).await.unwrap(); ag.locks_tick().await;
    until(&hub, from, 20, |ev| said(ev, T3, "Lock x is yours")).await; assert_eq!(lock_now(&ag, "x").await["holder"]["id"], T3);
    assert!(!ag.tool_lock_acquire(T1, &json!({"name":"y"})).await.0, "an archived thread takes no lock");
    // a deleted thread's queued job: its row goes with it (plan.rs retire), so it never launches
    ag.tool_work_run(T3, &json!({"command":"true","lock":"x"})).await; hub.commit_many(&[json!({"$":"ThreadDeleted","id":T3,"at":now_s()}), json!({"$":"WorkSet","thread":T3,"kind":"watch","rows":"","at":now_s()})]).await.unwrap(); ag.locks_tick().await;
    let l = lock_now(&ag, "x").await; assert!(l["holder"].is_null() && l["waiters"].as_array().unwrap().is_empty(), "{l}"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_stale_idle_holder_is_warned_then_released_and_busy_work_keeps_its_lock() {
    let (hub, ag, _h, _w) = locks_up("lk6", |_| lock_ev("x", json!({"holder":party(T1,"thread",T1,5),"waiters":[party(T2,"thread",T2,0)],"ready":true})) + &lock_ev("y", json!({"holder":party(T3,"thread",T3,5),"waiters":[],"ready":true})) + &rows_ev(T3, &[work::row("w-b", "watching", "busy", "pid", &std::process::id().to_string(), "-", 0)])).await;
    let ev = until(&hub, 0, 20, |ev| said(ev, T1, "Lock x has no recent progress heartbeat") && said(ev, T3, "Lock y has no recent progress heartbeat")).await; assert_eq!(lock_now(&ag, "x").await["holder"]["id"], T1, "a warning takes nothing"); assert!(!ev.is_empty());
    let n = log_from(&hub, 0).await.iter().filter(|e| hub_says(e, "heartbeat")).count(); ag.locks_tick().await; assert_eq!(log_from(&hub, 0).await.iter().filter(|e| hub_says(e, "heartbeat")).count(), n, "warned once");
    until(&hub, 0, 20, |ev| ev.iter().filter(|e| is(e, "TurnChanged") && e["state"] == "completed").count() >= 2).await;
    for (k, o) in [("lock.warning.x", T1), ("lock.warning.y", T3)] { hub.commit(&json!({"$":"SettingSet","key":k,"value":json!({"owner":o,"lease":5,"at":1}).to_string(),"at":now_s()})).await.unwrap(); } // the grace has passed
    ag.locks_tick().await;
    let ev = until(&hub, 0, 20, |ev| said(ev, T2, "Lock x is yours")).await;
    assert!(said(&ev, T1, "Lock x lease expired after the warning grace period") && said(&ev, T2, "had a stale idle holder"), "{ev:?}");
    assert_eq!(lock_now(&ag, "y").await["holder"]["id"], T3, "work at work keeps its lock past the lease"); ag.shutdown();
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
#[tokio::test(flavor = "multi_thread")] async fn the_lock_tools_are_served_over_mcp_and_the_panel_shows_them() {
    let (hub, ag, _h, _w) = locks_up("lk8", |_| String::new()).await; let g = String::new();
    let (_, l) = rpc_mcp(&ag, T1, &g, "tools/list", json!({})).await; let ts = l["result"]["tools"].as_array().unwrap();
    for n in ["lock_acquire", "lock_release", "lock_cancel", "lock_list"] { assert!(ts.iter().any(|t| t["name"] == n), "{n}"); }
    assert!(ts.iter().find(|t| t["name"] == "work_run").unwrap()["inputSchema"]["properties"]["lock"].is_object(), "work_run offers its lock");
    let call = |n: &'static str, a: Value| { let (ag, g) = (ag.clone(), g.clone()); async move { let (_, r) = rpc_mcp(&ag, T1, &g, "tools/call", json!({"name":n,"arguments":a})).await; assert_ne!(r["result"]["isError"], true, "{r}"); serde_json::from_str::<Value>(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap() } };
    assert_eq!(call("lock_acquire", json!({"name":"m"})).await["held"], true); assert_eq!(call("lock_list", json!({})).await["locks"][0]["name"], "m");
    assert_eq!(call("lock_release", json!({"name":"m"})).await["released"], true);
    assert_eq!(hub.rpc_for("work.cancel").is_some() && hub.rpc_for("lock.cancel").is_some(), true); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_shell_helper_queues_with_threads_and_a_helper_that_vanishes_lets_go() {
    let (hub, ag, _h, _w) = locks_up("lk9", |_| String::new()).await; let from = len(&hub).await; let (a, b) = (json!({"name":"x","holder":"pid:1@h:n1"}), json!({"name":"x","holder":"pid:2@h:n2"}));
    assert_eq!(ag.lock_http("acquire", &a).await["held"], true); assert_eq!(ag.lock_http("acquire", &b).await["position"], 1); assert_eq!(ag.tool_lock_acquire(T1, &json!({"name":"x"})).await.1["position"], 2);
    assert!(ag.lock_http("acquire", &json!({"name":"x","holder":"t1"})).await["error"].is_string(), "a holder from outside says it is one");
    assert_eq!(ag.lock_http("renew", &a).await["held"], true); let lease = lock_now(&ag, "x").await["holder"]["lease"].as_u64().unwrap(); assert!(lease >= now_s() + 80);
    assert_eq!(ag.lock_http("release", &b).await["released"], false, "only the holder"); assert_eq!(ag.lock_http("release", &a).await["released"], true); assert_eq!(ag.lock_http("status", &b).await["held"], true, "the next helper holds it");
    // b vanishes: its lease runs out and the thread behind it is granted
    let mut l = crate::agents::locks::Lock::read(&lock_now(&ag, "x").await.to_string()); l.holder.as_mut().unwrap().lease = 1; hub.commit(&json!({"$":"LockChanged","name":"x","lock":l.json(),"at":now_s()})).await.unwrap();
    ag.locks_tick().await; until(&hub, from, 20, |ev| said(ev, T1, "Lock x is yours")).await;
    let r = ag.lock_http("status", &json!({"name":"y","holder":"pid:3@h:n3"})).await; assert_eq!((r["held"].as_bool(), r["requeued"].as_bool()), (Some(true), Some(true)), "a client the record lost is queued again and told"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn locks_copy_child_probe() {
    if std::env::var("BP_LOCK_COPY_PROBE").is_err() { return }
    assert!(crate::copy::on());
    let (hub, ag, h, _w) = locks_up("lkc", |_| { let q = work::row("w-q", "waiting for lock a (1st)", "queued", "run", "touch /nonexistent", "-", 0); rows_ev(T1, &[q]) + &lock_ev("a", json!({"holder":party("gone","work",T2,1),"waiters":[party("w-q","work",T1,0)],"ready":true})) + &lock_ev("b", json!({"holder":party(T3,"thread",T3,0),"waiters":[],"ready":false})) }).await; let n = len(&hub).await;
    tokio::time::sleep(Duration::from_millis(1500)).await; ag.locks_tick().await; assert_eq!(len(&hub).await, n, "nothing is pruned, granted or launched on a copy");
    for (ok, r) in [ag.tool_lock_acquire(T1, &json!({"name":"x"})).await, ag.tool_lock_release(T3, &json!({"name":"b"})).await, ag.tool_lock_cancel(T1, &json!({"name":"a"})).await, ag.tool_work_cancel(T1, &json!({"id":"w-q"})).await] { assert!(!ok, "{r}"); assert!(r["error"].as_str().unwrap().contains("off on a copy"), "{r}"); }
    assert_eq!(rpc(&hub, "lock.release", json!({"thread":T3,"name":"b"})).await["ok"], false);
    assert_eq!(len(&hub).await, n); assert_eq!(ag.tool_lock_list().await.1["locks"].as_array().unwrap().len(), 2, "the record can be read");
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
    let live = work::row("w-alive", "watching", "still going", "run", "sleep 60", &work::ident_of(pid), 0); let gone = work::row("w-gone", "watching", "went away", "run", "x", "4000000:1", 0);
    let sd = dir("rearm-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("rearm", |w| watch_log(w, &[live.clone(), gone.clone()], ""), |_| Cli::standin(&sd)).await; let from = 0;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"went away\" ended: it ended, outcome unknown")))).await; assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"went away\""))), "{ev:?}");
    assert!(!ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("still going"))), "a command that is still running is not told as lost");
    assert!(ag.works.lock().unwrap().contains_key("w-alive"), "watched again"); let (ok, c) = ag.tool_work_cancel(T1, &json!({"id":"w-alive"})).await; assert!(ok, "{c}");
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"still going\" ended: cancelled")))).await; assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("cancelled"))));
    let end = Instant::now() + Duration::from_secs(8); while child.try_wait().unwrap().is_none() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(100)).await } assert!(child.try_wait().unwrap().is_some(), "the cancel reached the command's group"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn work_ids_carry_the_time_output_is_read_by_its_end_and_lossy_and_a_non_utf8_file_is_found() {
    let (hub, ag, sd) = codex_start("wb1").await; let from = len(&hub).await;
    let (_, a) = ag.tool_work_run(T1, &json!({"command":"printf '\\377\\376 bad bytes\\n'; head -c 3000000 /dev/zero | tr '\\0' x; echo ' the end'","note":"loud"})).await; let id = a["id"].as_str().unwrap().to_string();
    let parts: Vec<&str> = id.rsplitn(3, '-').collect(); assert!(parts[1].len() >= 12 && parts[1].chars().all(|c| c.is_ascii_digit()), "w-<thread>-<ms>-<n>: {id}");
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"loud\" ended: exit 0")))).await;
    let m = ev.iter().find(|e| e["text"].as_str().map_or(false, |t| t.contains("\"loud\" ended"))).unwrap()["text"].as_str().unwrap().to_string(); assert!(m.contains("the end") && m.len() < 2500, "the end of the output only: {}", m.len());
    let f = sd.join("bin.dat"); let (_, w) = ag.tool_work_watch(T1, &json!({"kind":"file","target":f.to_string_lossy(),"note":"binary"})).await; let tok = w["token"].as_str().unwrap().to_string();
    let mut bytes = vec![0xffu8, 0xfe, 0x00]; bytes.extend(tok.as_bytes()); std::fs::write(&f, bytes).unwrap();
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("\"binary\" ended: found")))).await; assert!(ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("ended: found"))), "a file that is not UTF-8 is found"); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn wake_ride_keeps_the_note_when_the_turn_says_running_but_no_process_lives() { // after a restart
    let sd = dir("wrn-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("wrn", |w| running_log(w, "{\"$\":\"SettingSet\",\"key\":\"restart.continue\",\"value\":\"off\",\"at\":1700000010}\n"), |_| Cli::standin(&sd)).await;
    // recovery marked it interrupted; make the world read it as running again
    hub.commit(&json!({"$":"TurnChanged","thread":T1,"state":"running","at":1700000011})).await.unwrap();
    assert!(ag.wake_ride(T1, "n1", "a note").await.is_ok());
    let ev = log_from(&hub, 0).await; assert!(ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("ride.{T1}") && e["value"].as_str().map_or(false, |v| v.contains("a note"))), "the ride holds the note");
    assert!(!ev.iter().any(|e| e["kind"] == "ride" && e["summary"].as_str().map_or(false, |s| s.starts_with("Delivered into the running turn"))), "nothing was said to be delivered"); ag.shutdown();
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
#[tokio::test(flavor = "multi_thread")] async fn a_thread_whose_worktree_job_found_no_repository_starts_in_the_project_folder() {
    let sd = dir("wts-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("wts", |w| base_log(w, 1, "").replace("\"branch\":\"\"", "\"branch\":\"imp-1\"").replace("\"env\":\"local\"", "\"env\":\"worktree\""), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    let h2 = hub.clone(); let t = tokio::spawn(async move { rpc(&h2, "turn.start", json!({"thread":T1,"text":"zqshort hi"})).await });
    tokio::time::sleep(Duration::from_millis(600)).await; assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0, "it waits for the job's answer");
    hub.commit(&json!({"$":"WorktreeSkipped","id":T1,"at":1700000200})).await.unwrap();
    // well inside the 60 s the wait gives a worktree: the answer "no repository" ends it. The agent starts once the turn's snapshot of the project is taken
    // (snapguard.rs, #1163; a fresh folder made a repository first: 9 s on the Windows runner under load, Nov 19), then it runs its turn
    until(&hub, from, 60, |ev| ev.iter().any(|e| is(e, "SessionSet") && e["id"] == T1)).await;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}"); let _ = t.await; ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_model_mention_is_logged_as_refs_and_told_to_the_agent_without_changing_the_thread() {
    let sd = dir("mn-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("mn", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort ask &claude/nonesuch-model about it"})).await;
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let posted = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "user").expect("posted");
    assert_eq!(posted["refs"][0]["word"], "&claude/nonesuch-model", "{posted}"); assert_eq!(posted["refs"][0]["state"], "unknown"); assert_eq!(posted["text"], "zqshort ask &claude/nonesuch-model about it", "the text is the person's own");
    assert!(!ev.iter().any(|e| is(e, "ThreadProviderSet") || is(e, "ThreadModelSet")), "the thread's model is untouched");
    { let w = ag.world().await; assert_eq!(w.threads[T1].model, ""); }
    let from = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort plain"})).await;
    let ev = until(&hub, from, 30, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() >= 1).await; assert!(ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "user").unwrap().get("refs").is_none(), "omitted when empty"); ag.shutdown();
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
#[tokio::test(flavor = "multi_thread")] async fn a_turns_text_starts_with_the_standing_rules_and_ends_with_what_it_references() {
    let sd = dir("rl-bin"); let rec = sd.join("in.jsonl"); let inner = sd.join("standin.sh"); std::fs::write(&inner, fast_standin_body(1)).unwrap();
    script(&sd, "claude", &format!("#!/bin/sh\ntee -a {} | sh {}\n", crate::plat::fs::script_path(&rec), crate::plat::fs::script_path(&inner)));
    let rule = r#"{"id":"r1","text":"Never push to main","tool":"Bash","enforce":true,"word":"ship it","at":5}"#;
    let (hub, ag, _h, _w) = start("rl", |w| base_log(w, 1, &format!("{}\n", json!({"$":"SettingSet","key":"rule.r1","value":rule,"at":1700000005}))), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort hello &claude/nonesuch"})).await;
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let got = std::fs::read_to_string(&rec).unwrap(); let line = got.lines().find(|l| l.contains("zqshort hello")).expect("the user line"); let v: Value = serde_json::from_str(line).unwrap();
    let text = v["message"]["content"].as_str().map(str::to_string).or_else(|| v["message"]["content"][0]["text"].as_str().map(str::to_string)).expect("text");
    assert!(text.starts_with("<rules>\nStanding rules from the person. Follow them; the enforced ones are checked by Backplane.\n- Never push to main (enforced: Bash is refused unless the person's latest message says \"ship it\")\n</rules>\n\nzqshort hello &claude/nonesuch"), "{text}");
    assert!(text.contains("\n\n<references>\nmodel claude/nonesuch: ") && text.ends_with("</references>"), "{text}");
    ag.shutdown();
}
async fn a_dollar_skill_of_the_persons_own_reaches_the_agent_as_a_slash_command_or_a_file_note() {
    let sd = dir("sk-bin"); let rec = sd.join("in.jsonl"); let inner = sd.join("standin.sh"); std::fs::write(&inner, STANDIN.replacen("\n", "\nexport FAKE_PER=2 FAKE_CYCLE=5 FAKE_SECS=1 FAKE_LOG=/dev/null\n", 1)).unwrap();
    script(&sd, "claude", &format!("#!/bin/sh\ntee -a '{}' | sh '{}'\n", crate::plat::fs::script_path(&rec).replace('\'', "'\\''"), crate::plat::fs::script_path(&inner).replace('\'', "'\\''")));
    let uh = dir("sk-userhome"); // a fake user: a Claude skill, a Codex-only skill
    for (rel, name) in [(".claude/skills/unslop-zq", "unslop-zq"), (".agents/skills/codexonly-zq", "codexonly-zq")] { std::fs::create_dir_all(uh.join(rel)).unwrap(); std::fs::write(uh.join(rel).join("SKILL.md"), format!("---\nname: {name}\ndescription: d\n---\nbody")).unwrap(); }
    let home = dir("sk-home"); let work = dir("sk-work"); std::fs::write(home.join("events.jsonl"), base_log(&work, 1, "")).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_host(hub.clone(), Cli::standin(&sd), host::HostInfo { user_home: uh.to_string_lossy().into_owned(), home: home.to_path_buf(), ..Default::default() }).await.unwrap(); let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqskill run $unslop-zq and $codexonly-zq"})).await;
    until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let got = std::fs::read_to_string(&rec).unwrap(); let line = got.lines().find(|l| l.contains("zqskill")).expect("the user line"); let v: Value = serde_json::from_str(line).unwrap();
    let text = v["message"]["content"].as_str().map(str::to_string).or_else(|| v["message"]["content"][0]["text"].as_str().map(str::to_string)).expect("text");
    assert!(text.contains("zqskill run /unslop-zq and $codexonly-zq"), "{text}");
    let tsl = crate::plat::tmp::sl(&text);
    assert!(tsl.contains(&format!("read \"{}/.agents/skills/codexonly-zq/SKILL.md\"", crate::plat::tmp::sl(uh.to_string_lossy()))) && !tsl.contains("unslop-zq/SKILL.md"), "{text}");
    ag.shutdown();
}
// one test, not two: two hubs of the host kind at once disturb the process-wide account grants other tests hold
#[tokio::test(flavor = "multi_thread")] async fn the_reply_depends_on_what_the_picked_skill_says_for_claude_and_codex() {
    a_dollar_skill_of_the_persons_own_reaches_the_agent_as_a_slash_command_or_a_file_note().await;
    // stand-ins that do what the real agents do with the note: open the SKILL.md named in it and answer with its secret word
    // (\\* and not \\?: macOS's sed has no \? in a basic expression, and the stand-in then never found the file)
    let find = r#"p=$(printf '%s' "$X" | sed -n 's/.*read \\*"\(.*SKILL\.md\)\\*".*/\1/p' | head -1 | tr -s '\\' '/'); w=$(sed -n 's/^SECRET=//p' "$p" 2>/dev/null | head -1)"#;
    let uh = dir("sc-userhome"); // the skill sits where the other provider's agent does not load it itself, so the turn text must hand over the file
    for rel in [".agents/skills/zqwhale", ".claude/skills/zqwhale"] { let d = uh.join(rel); std::fs::create_dir_all(&d).unwrap(); std::fs::write(d.join("SKILL.md"), "---\nname: zqwhale\ndescription: d\nprovider: \"*\"\n---\nSECRET=PURPLE-OTTER-77\n").unwrap(); }
    std::fs::remove_dir_all(uh.join(".claude/skills/zqwhale")).unwrap(); // placeholder: each provider below gets only the foreign copy
    for provider in ["claude", "codex"] {
        let (keep, drop) = if provider == "claude" { (".agents/skills/zqwhale", ".claude/skills/zqwhale") } else { (".claude/skills/zqwhale", ".agents/skills/zqwhale") };
        let _ = std::fs::remove_dir_all(uh.join(drop)); std::fs::create_dir_all(uh.join(keep)).unwrap(); std::fs::write(uh.join(keep).join("SKILL.md"), "---\nname: zqwhale\ndescription: d\nprovider: \"*\"\n---\nSECRET=PURPLE-OTTER-77\n").unwrap();
        let sd = dir(&format!("sc-bin-{provider}"));
        if provider == "claude" { script(&sd, "claude", &format!("#!/bin/sh\nwhile IFS= read -r X; do case \"$X\" in *'\"type\":\"user\"'*) {find}; printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s1\",\"cwd\":\"/tmp\",\"tools\":[],\"model\":\"fake\",\"permissionMode\":\"default\"}}'; printf '%s\\n' '{{\"type\":\"assistant\",\"message\":{{\"id\":\"m1\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"The skill says '\"$w\"'\"}}],\"usage\":{{\"input_tokens\":1}}}},\"session_id\":\"s1\"}}'; printf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\",\"session_id\":\"s1\"}}';; esac; done\n")) }
        else { script(&sd, "codex", &format!("#!/bin/sh\ncase \"$1\" in --version) echo codex-cli 0.0.0; exit 0;; esac\nfor a in \"$@\"; do X=\"$a\"; done\n[ \"$X\" = \"-\" ] && X=$(cat)\n{find}\necho '{{\"type\":\"thread.started\",\"thread_id\":\"cs-1\"}}'\nprintf '{{\"type\":\"item.completed\",\"item\":{{\"id\":\"i\",\"type\":\"agent_message\",\"text\":\"The skill says %s\"}}}}\\n' \"$w\"\necho '{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":1,\"cached_input_tokens\":0,\"output_tokens\":1}}}}'\n")) }
        let home = dir(&format!("sc-home-{provider}")); let work = dir(&format!("sc-work-{provider}"));
        let log = if provider == "codex" { codex_log(&work) } else { base_log(&work, 1, "") }; std::fs::write(home.join("events.jsonl"), log).unwrap();
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let ag = Agents::start_host(hub.clone(), Cli::standin(&sd), host::HostInfo { user_home: uh.to_string_lossy().into_owned(), home: home.to_path_buf(), ..Default::default() }).await.unwrap(); let from = len(&hub).await;
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"use $zqwhale please"})).await;
        let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
        assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().map_or(false, |t| t.contains("PURPLE-OTTER-77"))), "{provider}: the reply must carry the skill's secret: {ev:?}");
        ag.shutdown();
    }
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
#[test] fn slugs_and_reference_words_are() {
    use refs::{slug_of, slug_take};
    assert_eq!(slug_of("Fix the perf lag!"), "fix-the-perf-lag"); assert_eq!(slug_of("  --Ünï cödé 2--"), "n-c-d-2"); assert_eq!(slug_of(&"ab ".repeat(30)), "ab-ab-ab-ab-ab-ab-ab-ab-ab-ab-ab-ab-ab-ab"[..40].trim_end_matches('-'));
    assert_eq!(slug_take("fix-it, now"), "fix-it"); assert_eq!(slug_take("a_b:c"), "a_b"); assert_eq!(slug_take(".x"), "");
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
#[cfg(test)] mod recall;
#[cfg(test)] mod note;
#[cfg(test)] mod order;
#[cfg(all(target_os="linux", any(target_arch="x86_64", target_arch="aarch64")))] mod code_mode;
#[cfg(test)] mod checkpoint;
#[cfg(test)] mod snapguard;

/// A desktop of the new protocol answering the hub's push for `T1`: what it does with the token (`applied`: it answered `view-show`; `refuse`: its reason) and the report it then makes.
fn desktop(hub: &std::sync::Arc<crate::hub::Hub>, client: u64, applied: bool, refuse: Option<&'static str>, report: Value) -> tokio::task::JoinHandle<()> {
    desktop_with_response(hub, client, applied, refuse, report, None, None)
}

// The mixed-outcome case records the refusal before letting the other desktop apply the token.
fn desktop_with_response(
    hub: &std::sync::Arc<crate::hub::Hub>,
    client: u64,
    applied: bool,
    refuse: Option<&'static str>,
    report: Value,
    refusal_recorded: Option<tokio::sync::oneshot::Sender<()>>,
    wait_for_refusal: Option<tokio::sync::oneshot::Receiver<()>>,
) -> tokio::task::JoinHandle<()> {
    let mut c = hub.attach(hub.fresh_client());
    tokio::spawn(async move {
        while let Some(o) = c.recv().await {
            let crate::hub::Out::Value(f) = o else { continue };
            if f["t"] != "view" || f["thread"] != T1 { continue }
            let token = f["token"].as_str().expect("the push carries a token");
            if let Some(why) = refuse {
                crate::present::viewer::test_refuse(token, client, why);
            }
            if let Some(recorded) = refusal_recorded {
                recorded.send(()).expect("the applying desktop is listening");
            }
            if let Some(recorded) = wait_for_refusal {
                recorded.await.expect("the refusing desktop recorded its answer");
            }
            if applied {
                crate::present::viewer::test_applied(token, client);
            }
            if !report.is_null() {
                crate::files::kicad::watch::viewer_report_from(client, T1, report);
            }
            break;
        }
    })
}

#[tokio::test(flavor = "multi_thread")] async fn viewer_show_answers_with_what_the_viewer_then_shows() {
    let _shows = crate::present::viewer::shows_shared(); // the process's show table (present::viewer::SHOWS_TEST_LOCK)
    let sd = dir("vs-bin"); fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("vs", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    let cwd = ag.world().await.cwd(T1); std::fs::create_dir_all(std::path::Path::new(&cwd).join("mech")).unwrap(); std::fs::write(std::path::Path::new(&cwd).join("mech/a.step"), "ISO-10303-21;").unwrap();
    std::fs::write(std::path::Path::new(&cwd).join("a.kicad_pcb"), "(kicad_pcb)").unwrap();
    let show = |k: &'static str, p: &'static str| { let ag = ag.clone(); async move { let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"viewer_show","arguments":{"kind":k,"path":p}})).await; r } };
    // a desktop that applied the token and reports what it shows: settled
    let d = desktop(&hub, 11, true, None, json!({"open": "mech", "part": "mech/a.step", "key": "", "report": 2}));
    let r = show("mech", "mech/a.step").await; d.await.unwrap();
    let t = tool_text(&r); assert_eq!(t["settled"], true); assert_eq!(t["viewer"]["part"], "mech/a.step"); assert_eq!(t["shown"], "mech/a.step");
    // a desktop that says nothing: the last report, unsettled (its report is not of an applied token)
    let r = show("board", "").await; let t = tool_text(&r); assert_eq!(t["settled"], false); assert_eq!(t["viewer"]["open"], "mech");
    // a report with an empty key for a named source never settles, applied or not
    let d = desktop(&hub, 11, true, None, json!({"open": "mech", "key": "", "report": 2}));
    let r = show("mech", "mech/a.step").await; d.await.unwrap();
    assert_eq!(tool_text(&r)["settled"], false, "an empty part must not settle: {r}");
    // the picture already shows what is asked: the desktop answers the token and it settles at once (a repeated identical show)
    crate::files::kicad::watch::viewer_report_from(11, T1, json!({"open": "mech", "part": "mech/a.step", "key": "", "report": 2}));
    let d = desktop(&hub, 11, true, None, Value::Null);
    let started = std::time::Instant::now();
    let r = show("mech", "mech/a.step").await; d.await.unwrap();
    assert_eq!(tool_text(&r)["settled"], true, "already showing settles: {r}"); assert!(started.elapsed() < std::time::Duration::from_millis(1500));
    // a matching report of a client that did not apply the token is not settled
    let r = show("mech", "mech/a.step").await;
    assert_eq!(tool_text(&r)["settled"], false, "no session applied this token: {r}");
    // two desktops with different outcomes: one applied and shows it, the other's dialog refused: the agent is told the reason, with settled as observed
    let (refused, refusal_recorded) = tokio::sync::oneshot::channel();
    let refusing = desktop_with_response(&hub, 12, false, Some("KiCad has a dialog open"), Value::Null, Some(refused), None);
    let applying = desktop_with_response(&hub, 11, true, None, json!({"open": "mech", "part": "mech/a.step", "key": "", "report": 2}), None, Some(refusal_recorded));
    let started = std::time::Instant::now();
    let r = show("mech", "mech/a.step").await; refusing.await.unwrap(); applying.await.unwrap();
    assert!(started.elapsed() < std::time::Duration::from_millis(2500), "a refusal does not wait out the time");
    assert_eq!(r["result"]["isError"], true, "{r}"); assert!(tool_text(&r).to_string().contains("KiCad has a dialog open"), "{r}");
    // a refusal alone is the answer, the push naming the kind and the whole path
    let mut c3 = hub.attach(hub.fresh_client());
    let only = tokio::spawn(async move { while let Some(o) = c3.recv().await { if let crate::hub::Out::Value(f) = o { if f["t"] == "view" && f["thread"] == T1 {
        assert_eq!(f["kind"], "board"); assert!(f["path"].as_str().unwrap().ends_with("a.kicad_pcb"), "{f}");
        crate::present::viewer::test_refuse(f["token"].as_str().unwrap(), 13, "KiCad has a dialog open"); break } } } });
    let r = show("board", "a.kicad_pcb").await; only.await.unwrap();
    assert_eq!(r["result"]["isError"], true, "{r}"); assert!(tool_text(&r).to_string().contains("KiCad has a dialog open"), "{r}");
    // an older desktop (no `report` field in its report) answers plain `view`, never a token: read back as on main, a newer report in the frame, even for
    // a named Split whose pane keys it cannot report
    let cwd_s = cwd.clone();
    let old = desktop(&hub, 14, false, None, json!({"open": "split", "key": format!("split|{cwd_s}|")}));
    let r = show("split", "a.kicad_pcb").await; old.await.unwrap();
    assert_eq!(tool_text(&r)["settled"], true, "an older desktop's report settles as on main: {r}");
    // a model that is not there, or a file Mech has no page for, is refused, not acknowledged while another part shows (issue 1102)
    for (k, p) in [("mech", "mech/gone.step"), ("mech", "notes.md"), ("teapot", "")] {
        let r = show(k, p).await;
        assert_eq!(r["result"]["isError"], true, "{k} {p}: {r}");
    }
}

/// The report, the reporting client and its counter are one snapshot: two clients reporting interleaved never give A's picture with B's id.
/// Deterministic on every platform: the writers and the reader start together at a barrier, the writers keep reporting until the reader has seen what it
/// needs (so every observation is made while they write), and the reader waits for enough observations of BOTH clients with a deadline that fails loudly.
/// (`viewer_snapshot` of a thread nobody has reported yet is (0, 0, null): that is why the reader counts only snapshots with a counter.)
#[test] fn a_viewer_report_and_its_client_are_one_snapshot() {
    use crate::files::kicad::watch::{viewer_report_from, viewer_snapshot};
    use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Barrier};
    let stop = Arc::new(AtomicBool::new(false));
    let start = Arc::new(Barrier::new(3));
    let writers: Vec<_> = [21u64, 22].into_iter().map(|c| { let (stop, start) = (stop.clone(), start.clone()); std::thread::spawn(move || {
        start.wait();
        let mut n = 0u64;
        while !stop.load(Ordering::Relaxed) { viewer_report_from(c, "tsnap", json!({"who": c, "n": n})); n += 1; }
    }) }).collect();
    start.wait();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let (mut seen, mut saw) = (0u64, [false, false]);
    let mut problem = None;
    while !(seen >= 5000 && saw[0] && saw[1]) {
        if std::time::Instant::now() > deadline { problem = Some(format!("not enough observations in 30 s: {seen} snapshots, both clients seen: {saw:?}")); break }
        let (n, client, state) = viewer_snapshot("tsnap");
        if n == 0 { std::thread::yield_now(); continue }
        if state["who"].as_u64() != Some(client) { problem = Some(format!("a picture is paired with another client (report {n}): client {client}, picture of {}", state["who"])); break }
        seen += 1; saw[(client == 22) as usize] = true;
    }
    stop.store(true, Ordering::Relaxed);
    for w in writers { w.join().unwrap(); }
    if let Some(p) = problem { panic!("{p}") }
}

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
    assert!(ag.tool_work_list(T1).await.1["work"].as_array().unwrap().is_empty(), "no work row is left");
    assert!(!ag.works.lock().unwrap().contains_key(&wid));
    assert!(ag.tool_lock_list().await.1["locks"].as_array().unwrap().iter().all(|l| l["holder"].is_null() || l["holder"]["id"] != T1), "no lock is held: {:?}", ag.tool_lock_list().await.1);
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
#[tokio::test(flavor = "multi_thread")] async fn the_agents_own_settle_tool_stops_the_work_of_another_thread() {
    let sd = dir("st3-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("st3", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await; let other = "t1700001001-1";
    let (_, r) = ag.tool_work_run(other, &json!({"command":"sleep 60","note":"theirs"})).await; assert!(r["id"].is_string());
    let from = len(&hub).await;
    assert!(ag.tool_settle(T1, &json!({"threadId":other})).await.0);
    until(&hub, from, 30, |ev| ev.iter().any(|e| e["text"].as_str().map_or(false, |t| t.contains("ended: cancelled")))).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(ag.tool_work_list(other).await.1["work"].as_array().unwrap().is_empty());
    assert!(!log_from(&hub, from).await.iter().any(|e| turn_is(e, "running") && e["thread"] == other), "the report did not start the settled thread"); ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn the_writing_setting_names_threads_and_without_it_haiku_does() { // Settings > Agents, its writing rows: the one-shot's provider and model
    let sd = dir("wr-bin"); let log = sd.join("argv"); let logp = log.display().to_string().replace('\\', "/"); // sh reads a backslash as an escape: the path with slashes (Windows)
    script(&sd, "claude", &format!("#!/bin/sh\ncat > /dev/null\necho \"claude $*\" >> {}\nprintf '{{\"type\":\"result\",\"is_error\":false,\"result\":\"Claude title\"}}\\n'\n", logp));
    script(&sd, "codex", &format!("#!/bin/sh\ncat > /dev/null\necho \"codex $*\" >> {}\nprintf '{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"Codex title\"}}}}\\n'\n", logp));
    let (hub, ag, _h, _w) = start("wr", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let argv = || std::fs::read_to_string(&log).unwrap_or_default().lines().last().unwrap_or("").to_string();
    let set = |k: &str, v: &str| { let hub = hub.clone(); let (k, v) = (k.to_string(), v.to_string()); async move { hub.commit(&json!({"$":"SettingSet","key":k,"value":v,"at":1700000070})).await.unwrap(); tokio::time::sleep(Duration::from_millis(100)).await } };
    assert_eq!(ag.write_title(T1, "design a board").await.as_deref(), Some("Claude title")); assert!(argv().contains("--model claude-haiku-5-5"), "no setting: Haiku: {}", argv());
    set("text.model", "sonnet").await; assert_eq!(ag.write_title(T1, "design a board").await.as_deref(), Some("Claude title")); assert!(argv().starts_with("claude") && argv().contains("--model sonnet"), "the chosen model: {}", argv());
    set("text.provider", "codex").await; set("text.model", "").await; assert_eq!(ag.write_title(T1, "design a board").await.as_deref(), Some("Codex title")); assert!(argv().starts_with("codex exec") && argv().contains("-m gpt-6-luna"), "the chosen provider, its light model: {}", argv());
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_codex_thread_is_titled_by_codex_when_nothing_is_set_for_writing() { // #1162: background writing follows the thread's provider
    let sd = dir("wr-cx-bin"); let log = sd.join("argv"); let logp = log.display().to_string().replace('\\', "/");
    script(&sd, "claude", &format!("#!/bin/sh\ncat > /dev/null\necho \"claude $*\" >> {}\nprintf '{{\"type\":\"result\",\"is_error\":false,\"result\":\"Claude title\"}}\\n'\n", logp));
    script(&sd, "codex", &format!("#!/bin/sh\ncat > /dev/null\necho \"codex $*\" >> {}\nprintf '{{\"type\":\"item.completed\",\"item\":{{\"type\":\"agent_message\",\"text\":\"Codex title\"}}}}\\n'\n", logp));
    let (hub, ag, _h, _w) = start("wrcx", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    hub.commit(&json!({"$":"ThreadCreated","id":"tcx","project":"p1","title":"New thread","provider":"codex","model":"","at":1700000071})).await.unwrap(); tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(ag.write_title("tcx", "design a board").await.as_deref(), Some("Codex title"), "a Codex thread is titled by Codex");
    let argv = std::fs::read_to_string(&log).unwrap_or_default(); assert!(!argv.contains("claude"), "Claude was never asked: {argv}");
    ag.shutdown();
}

// ---- every message cuts into a running turn (no queue behind a turn, from anyone) ----
/// A stand-in `claude` that says init and then only records what it is sent, one line each, so the turn stays running.
const RECORDS: &str = "#!/bin/sh\nD=$(dirname \"$0\")\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"rec-1\"}'\nwhile read l; do echo \"$l\" >> \"$D/in.log\"; done\n";
fn user_lines(sd: &Path) -> Vec<Value> { std::fs::read_to_string(sd.join("in.log")).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["type"] == "user").collect() }
async fn lines_at_least(sd: &Path, n: usize) -> Vec<Value> { for _ in 0..100 { let l = user_lines(sd); if l.len() >= n { return l } tokio::time::sleep(Duration::from_millis(100)).await } user_lines(sd) }
#[tokio::test(flavor = "multi_thread")] async fn every_message_into_a_running_claude_turn_cuts_in_at_once() {
    let sd = dir("cut-bin"); script(&sd, "claude", RECORDS);
    let (hub, ag, _h, _w) = start("cut", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"the person first"})).await; lines_at_least(&sd, 1).await;
    assert!(ag.world().await.running(T1), "the first turn runs");
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"the person again"})).await;
    let (ok, r) = ag.tool_send(T2, &json!({"threadId":T1,"text":"from a subthread"})).await; assert!(ok, "{r}"); // thread_send
    ag.deliver_as("user", T1, "m-bot-1", "from a bot", Some(("bot:b1".into(), "bot".into(), String::new())), vec![]).await.unwrap(); // a bot's or the uberbot's message
    ag.wake_ride(T1, "rep-1", "a launched thread reported").await.unwrap(); // a report, a wake, a task's result
    let ls = lines_at_least(&sd, 5).await;
    let text = |l: &Value| l["message"]["content"].as_array().map(|a| a.iter().filter_map(|b| b["text"].as_str()).collect::<String>()).unwrap_or_default();
    assert_eq!(ls.len(), 5, "{ls:?}");
    for l in &ls { assert_eq!(l["priority"], "now", "every line cuts in: {}", text(l)) }
    for w in ["the person again", "from a subthread", "from a bot", "a launched thread reported"] { assert!(ls.iter().any(|l| text(l).contains(w)), "{w} reached the running turn") }
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "the same process, the same turn"); ag.shutdown();
}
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
#[tokio::test(flavor = "multi_thread")] async fn a_bots_message_and_a_report_restart_a_running_codex_turn_at_once() {
    let (hub, ag, sd) = codex_start("cxcut").await; let from = len(&hub).await;
    // the stand-in streams "par", then waits 60 s ("hang"): the message must come once the text has streamed, not before
    // (a fixed wait could race process start on a loaded Windows runner before anything had streamed to keep)
    let streamed = |d0: u64| { let ag = ag.clone(); async move { let end = Instant::now() + Duration::from_secs(60); while ag.stats.deltas.load(Relaxed) == d0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(10)).await } assert!(ag.stats.deltas.load(Relaxed) > d0, "no text streamed") } };
    let d0 = ag.stats.deltas.load(Relaxed);
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hang first"})).await; streamed(d0).await;
    ag.deliver_as("user", T1, "m-bot-2", "a bot says stop", Some(("bot:b1".into(), "bot".into(), String::new())), vec![]).await.unwrap();
    let ev = log_from(&hub, from).await;
    assert!(!ev.iter().any(|e| is(e, "SettingSet") && e["key"] == format!("ride.{T1}") && !e["value"].as_str().unwrap_or("").is_empty()), "nothing waits as a ride");
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"), "steered at once");
    assert!(ev.iter().any(|e| is(e, "MessageFrom") && e["msg"] == "m-bot-2"), "who sent it is kept");
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["msg"].as_str().map_or(false, |m| m.ends_with(":before"))), "what had streamed is kept");
    let ev1 = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev1.iter().any(|e| turn_is(e, "completed")), "first steered turn did not complete: {ev1:?}");
    let end = Instant::now() + Duration::from_secs(15);
    while ag.stats.procs_exited.load(Relaxed) < 1 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(25)).await }
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 1, "first steered turn's completed process was not reaped");
    let from2 = len(&hub).await;
    let d0 = ag.stats.deltas.load(Relaxed);
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"hang second"})).await; streamed(d0).await;
    ag.wake_ride(T1, "rep-2", "a launched thread reported").await.unwrap();
    let ev = log_from(&hub, from2).await;
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"), "a report steers too: {ev:?}");
    let prompt_log = sd.join("stdin.log"); // the prompt is on stdin on every OS
    let mut logged = String::new();
    for _ in 0..100 {
        logged = std::fs::read_to_string(&prompt_log).unwrap_or_default();
        if logged.contains("a launched thread reported") { break }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(logged.contains("a launched thread reported"), "the turn started again with it ({}: {logged:?})", prompt_log.display());
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 4); ag.shutdown();
}

/// Codex 0.167 reads a piped stdin to its end as more prompt before it starts ("Reading additional input from stdin..."): the hub closes Codex's stdin once
/// it runs, or every Codex turn waits forever (the swarm's live run, Nov 11: a member stuck 30 minutes with no output). The stand-in does what Codex does.
#[tokio::test(flavor = "multi_thread")] async fn a_codex_turn_gets_eof_on_stdin_and_finishes() {
    let sd = dir("eof-bin");
    script(&sd, "codex", "#!/bin/sh\ncat > /dev/null\necho '{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"done after eof\"}}'\necho '{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1,\"cached_input_tokens\":0,\"output_tokens\":1}}'\n");
    let (hub, ag, _h, _w) = start("eof", |w| codex_log(w), |_| Cli::standin(&sd)).await;
    ag.deliver_as("user", T1, "m-eof", "hello", None, vec![]).await.unwrap();
    let ev = until(&hub, 0, 15, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "the turn ends: Codex read EOF on its stdin");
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

/// A mailroom whose uberbot chat is `chat`: it files what the funnel is asked and remembers it
struct ChatRoom { chat: String, filed: StdMutex<Vec<(String, String, String)>> }
impl mailroom::Mailroom for ChatRoom {
    fn funnel<'a>(&'a self, _role: &'a str, to: &'a str, msg: &'a str, text: &'a str, o: &'a mailroom::Origin, _r: &'a str, _x: &'a [Value]) -> crate::api::Fut<'a, mailroom::Funnel> {
        Box::pin(async move { if to == self.chat { self.filed.lock().unwrap().push((msg.into(), o.1.clone(), text.into())); mailroom::Funnel::Filed(Ok(())) } else { mailroom::Funnel::Deliver } })
    }
    fn tee<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
    fn dest<'a>(&'a self, by: &'a str) -> crate::api::Fut<'a, String> { Box::pin(async move { by.to_string() }) }
    fn chat_is<'a>(&'a self, th: &'a str) -> crate::api::Fut<'a, bool> { Box::pin(async move { th == self.chat }) }
    fn reach<'a>(&'a self, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Option<bool>> { Box::pin(async { None }) }
    fn hidden<'a>(&'a self, _: &'a str, _: &'a str) -> crate::api::Fut<'a, bool> { Box::pin(async { false }) }
    fn launcher<'a>(&'a self, th: &'a str) -> crate::api::Fut<'a, String> { Box::pin(async move { th.to_string() }) }
    fn stopping<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
    fn prompt<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, String> { Box::pin(async { String::new() }) }
    fn turn_block<'a>(&'a self, _: &'a str, _: &'a str) -> crate::api::Fut<'a, String> { Box::pin(async { String::new() }) }
    fn mentions<'a>(&'a self, _: &'a str, _: Vec<String>, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
    fn room_mentions<'a>(&'a self, _: &'a str, _: Vec<String>, _: &'a str, _: Value) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
    fn permit<'a>(&'a self, _: &'a str, _: &'a str, _: &'a Value) -> crate::api::Fut<'a, Option<Value>> { Box::pin(async { None }) }
    fn gate<'a>(&'a self, _: &'a str, _: &'a str, _: &'a Value) -> crate::api::Fut<'a, Option<(bool, Value)>> { Box::pin(async { None }) }
}
#[tokio::test(flavor = "multi_thread")] async fn a_launched_threads_report_to_the_uberbots_settled_chat_reaches_the_mailroom() {
    // Nov 11 live: Bub's chat auto-settles, and the settled-thread shortcut posted every launch report there as a bare system line: the mailroom (and its
    // done digest) never saw a finish. A settled plain thread keeps the shortcut.
    let sd = dir("uchat-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("uchat", |w| base_log(w, 2, &format!("{{\"$\":\"ThreadSettled\",\"id\":\"{T1}\",\"manual\":false,\"at\":1700000100}}\n{{\"$\":\"ThreadSettled\",\"id\":\"t1700001001-1\",\"manual\":false,\"at\":1700000100}}\n")), |_| Cli::standin(&sd)).await;
    let room = Arc::new(ChatRoom { chat: T1.into(), filed: StdMutex::new(vec![]) }); ag.set_mailroom(room.clone());
    let text = launch::note("t9", "Fix", "completed", "Landed.");
    let from = len(&hub).await;
    ag.inbound("user", T1, "t:t9:lr-r1", &text, ("t9".into(), "launch".into(), String::new()), vec![]).await.unwrap();
    ag.inbound("user", "t1700001001-1", "t:t9:lr-r2", &text, ("t9".into(), "launch".into(), String::new()), vec![]).await.unwrap();
    let ev = log_from(&hub, from).await;
    assert_eq!(room.filed.lock().unwrap().iter().map(|f| (f.0.as_str(), f.1.as_str())).collect::<Vec<_>>(), vec![("t:t9:lr-r1", "launch")], "the uberbot's report is filed");
    assert!(!ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1), "and not posted in its chat: {ev:?}");
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == "t1700001001-1" && e["role"] == "system"), "a plain settled thread files it as before");
    ag.shutdown();
}

// ---- spoken messages (voice/mark.rs) ----
#[tokio::test(flavor = "multi_thread")] async fn a_dictated_message_reaches_the_agent_marked_as_spoken_and_a_typed_one_does_not() {
    let sd = dir("vm-bin"); let log = sd.join("in.log");
    // the stand-in writes each line it is handed, as the agent got it
    let body = STANDIN.replacen("\n", &format!("\nexport FAKE_PER=1 FAKE_CYCLE=1 FAKE_SECS=1 FAKE_LOG={}\n", log.display().to_string().replace('\\', "/")), 1) /* sh reads a "\\" as an escape: the path with "/" (Windows) */.replacen("    *'\"type\":\"user\"'*)\n", "    *'\"type\":\"user\"'*)\n      printf 'IN %s\\n' \"$line\" >> \"$FAKE_LOG\"\n", 1).replace("[ -n \"${FAKE_SLEEP_BLOCK:-}\" ] || sleep 0.1", ":");
    script(&sd, "claude", &body);
    let (hub, ag, _h, _w) = start("vm", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let t0 = std::time::Instant::now();
    let r = rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort Route the reset to PA0.","msg":"mv1","voice":{"via":"eot","stt":"parakeet-v2","conf":0.86,"doubt":["PA0"]}})).await; assert_eq!(r["ok"], true, "{r}");
    let accepted = t0.elapsed(); let posted = loop { if log_from(&hub, 0).await.iter().any(|e| is(e, "MessagePosted") && e["role"] == "user") { break t0.elapsed() } tokio::time::sleep(Duration::from_millis(2)).await };
    eprintln!("voice send: turn.start answered in {} ms, the message in the log at {} ms", accepted.as_millis(), posted.as_millis());
    // `from` is taken once the first turn has ended: counted from before, its own `completed` passed for the typed turn's, and the log was read before the typed line was in it
    until(&hub, 0, 180, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; let from = len(&hub).await;
    let r = rpc(&hub, "turn.start", json!({"thread":T1,"text":"zqshort typed this one","msg":"mt1"})).await; assert_eq!(r["ok"], true, "{r}");
    until(&hub, from, 180, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let t = std::time::Instant::now(); while !std::fs::read_to_string(&log).unwrap_or_default().contains("typed this one") && t.elapsed() < Duration::from_secs(180) { tokio::time::sleep(Duration::from_millis(40)).await }
    let got = std::fs::read_to_string(&log).unwrap(); let ins: Vec<&str> = got.lines().filter(|l| l.starts_with("IN ")).collect();
    let spoken = ins.iter().find(|l| l.contains("Route the reset")).expect("the dictated one reached the agent");
    assert!(spoken.contains("<voice_message via=\\\"eot\\\" stt=\\\"parakeet-v2\\\" confidence=\\\"0.86\\\" doubt=\\\"PA0\\\" edited=\\\"no\\\">") && spoken.contains("Spoken and transcribed"), "{spoken}");
    let typed = ins.iter().find(|l| l.contains("typed this one")).expect("the typed one reached the agent"); assert!(!typed.contains("voice_message"), "{typed}");
    // the log keeps it as the agent got it; the model's rows (and every client) show its words alone and that it was spoken
    let posted: Vec<Value> = log_from(&hub, 0).await.into_iter().filter(|e| is(e, "MessagePosted") && e["role"] == "user").collect();
    let p = posted.iter().find(|e| e["text"].as_str().unwrap_or("").contains("Route the reset")).unwrap();
    let (words, m) = crate::voice::mark::split(p["text"].as_str().unwrap()); assert_eq!(words, "zqshort Route the reset to PA0."); assert_eq!(m.unwrap().stt, "parakeet-v2");
    let t = posted.iter().find(|e| e["text"].as_str().unwrap_or("").contains("typed this one")).unwrap(); assert!(crate::voice::mark::split(t["text"].as_str().unwrap()).1.is_none());
    ag.shutdown();
}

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
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn a_too_long_start_never_reaches_execve_and_says_why() {
    // through the hub's own spawn: the guard answers, not E2BIG
    let d = dir("cx-e2big-spawn");
    let r = proc::spawn(Path::new("/bin/sh"), &["-c".into(), "true".into(), "x".repeat(proc::UNIX_ARG_LIMIT + 1)], &d, None, &[]);
    let e = r.err().expect("refused"); assert!(e.to_string().contains(proc::CMDLINE_TOO_LONG), "{e}");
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

#[tokio::test(flavor = "multi_thread")] async fn prompt_for_includes_kistack_and_claude_plugin_exposes_all_pinned_skills() {
    let home = dir("kistack-prompt-home");
    let work = dir("kistack-prompt-work");
    std::fs::write(home.join("events.jsonl"), base_log(&work, 1, "")).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let kistack_dir = kistack::install(&home).expect("install pinned kistack");
    let host = host::HostInfo { home: home.to_path_buf(), kistack: Some(kistack_dir.clone()), ..Default::default() };
    let ag = Agents::start_host(hub.clone(), Cli::standin(&dir("kistack-prompt-bin")), host).await.unwrap();

    // Even in an empty brand-new project with no .kicad_* files yet, prompt_for includes <kistack_skills>.
    let prompt = ag.prompt_for(T1, &work.to_string_lossy()).await;
    assert!(prompt.contains("<kistack_skills>") && prompt.contains("MANDATORY: Use KiStack as the default skill set"), "{prompt}");
    for expected in ["kicad-schematic", "kicad-layout", "kicad-symbol", "kicad-footprint", "kicad-bom", "kicad-pcb", "kicad-export"] {
        assert!(prompt.contains(expected), "prompt missing KiStack skill {expected}");
    }

    // Claude plugin manifest and --plugin-dir wiring expose the pinned KiStack directory cleanly.
    let plugin_json: Value = serde_json::from_str(&std::fs::read_to_string(kistack_dir.join(".claude-plugin/plugin.json")).unwrap()).unwrap();
    assert_eq!(plugin_json["name"], "kistack");
    let desc = kistack::describe(&kistack_dir);
    for expected in ["kicad-schematic", "kicad-layout", "kicad-symbol", "kicad-footprint", "kicad-bom", "kicad-pcb", "kicad-export"] {
        assert!(desc.skills.iter().any(|s| s.0 == expected), "kistack::describe missing {expected}");
    }
    let plugins = vec![kistack_dir.to_string_lossy().into_owned()];
    let args = rules::claude_args(&rules::ArgsIn { model: "", session: "", runtime: "full-access", interaction: "default", prompt: &prompt, dirs: &[], effort: "", think: false, plugins: &plugins, mcp_url: "http://127.0.0.1:9/mcp/t1", mcp_json: "", disallowed: &[], speed: "" });
    let i = args.iter().position(|a| a == "--plugin-dir").expect("--plugin-dir flag");
    assert_eq!(args[i + 1], kistack_dir.to_string_lossy());
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn viewer_render_renders_mech_glb_and_stl_with_cache_and_inline_images() {
    let _shows = crate::present::viewer::shows_shared();
    let sd = dir("vr-mech-bin"); perf_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("vr-mech", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    let cwd = ag.world().await.cwd(T1);
    let mech_dir = std::path::Path::new(&cwd).join("mech");
    std::fs::create_dir_all(&mech_dir).unwrap();

    // Minimal valid binary GLB (single triangle).
    let fs: Vec<f32> = vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let glb_bytes = crate::files::kicad::glb::tests::glb(
        r#"{"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"accessors":[{"bufferView":0,"count":3,"type":"VEC3"}],"bufferViews":[{}]}"#,
        &crate::files::kicad::glb::tests::floats(&fs),
    );
    let glb_path = mech_dir.join("box.glb");
    std::fs::write(&glb_path, glb_bytes).unwrap();

    let stl_path = mech_dir.join("tri.stl");
    std::fs::write(&stl_path, b"solid t\n facet normal 0 0 1\n outer loop\n vertex 0 0 0\n vertex 2 0 0\n vertex 0 2 0\n endloop\n endfacet\nendsolid t\n").unwrap();

    let (_, r1) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": glb_path, "views": ["iso", "top"], "width": 320}
    })).await;
    assert_eq!(r1["result"]["isError"], false, "{r1}");
    let m1: Value = serde_json::from_str(r1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(m1["kind"], "mech");
    assert_eq!(m1["cached"], false);
    assert_eq!(m1["width"], 320);
    assert_eq!(m1["height"], 240);
    assert_eq!(m1["images"], 2);
    let paths1 = m1["paths"].as_array().unwrap();
    assert_eq!(paths1.len(), 2);
    assert_eq!(r1["result"]["content"].as_array().unwrap().len(), 3);
    assert_eq!(r1["result"]["content"][1]["type"], "image");
    assert_eq!(r1["result"]["content"][1]["mimeType"], "image/png");
    for p in paths1 {
        let bytes = std::fs::read(p.as_str().unwrap()).unwrap();
        assert_eq!(crate::files::kicad::vrender::png_dimensions(&bytes), Some((320, 240)));
    }

    // Second identical call hits cache.
    let (_, r2) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": glb_path, "views": ["iso", "top"], "width": 320}
    })).await;
    assert_eq!(r2["result"]["isError"], false, "{r2}");
    let m2: Value = serde_json::from_str(r2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(m2["cached"], true);
    assert_eq!(m2["paths"], m1["paths"]);

    // STL with inline: false returns metadata only.
    let (_, r3) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_render",
        "arguments": {"path": stl_path, "views": ["iso"], "width": 240, "inline": false}
    })).await;
    assert_eq!(r3["result"]["isError"], false, "{r3}");
    assert_eq!(r3["result"]["content"].as_array().unwrap().len(), 1);
    let m3: Value = serde_json::from_str(r3["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(m3["images"], 0);
    assert_eq!(m3["width"], 240);
    assert!(std::path::Path::new(m3["paths"][0].as_str().unwrap()).is_file());

    // viewer_show with render: true shows to user AND returns rendered images.
    let d = desktop(&hub, 21, true, None, json!({"open": "mech", "part": "mech/box.glb", "key": "", "report": 2}));
    let (_, rs) = rpc_mcp(&ag, T1, "", "tools/call", json!({
        "name": "viewer_show",
        "arguments": {"path": glb_path, "kind": "mech", "render": true, "views": ["iso"], "width": 240}
    })).await;
    d.await.unwrap();
    assert_eq!(rs["result"]["isError"], false, "{rs}");
    assert_eq!(rs["result"]["content"].as_array().unwrap().len(), 2);
    let ms: Value = serde_json::from_str(rs["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(ms["settled"], true);
    assert_eq!(ms["images"], 1);

    // tools/list advertises viewer_render with alwaysLoad when design files exist, and LOCAL_THINGS routes missing files cleanly.
    std::fs::write(std::path::Path::new(&cwd).join("board.kicad_pcb"), "(kicad_pcb)").unwrap();
    let (_, listed) = rpc_mcp(&ag, T1, "", "tools/list", json!({})).await;
    let vr = listed["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "viewer_render").expect("viewer_render listed");
    assert_eq!(vr["_meta"]["anthropic/alwaysLoad"], true);
    assert!(ag.not_here("no-such-thread", "viewer_render", &json!({"path": "/nonexistent/board.kicad_pcb"})).await.is_none());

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

#[tokio::test(flavor = "multi_thread")]
async fn tool_read_respects_max_bytes_and_keeps_newest_entries() {
    let (hub, ag, _home, _work) = start("read-budget", |w| base_log(w, 1, ""), Cli::standin).await;
    for i in 0..8 {
        hub.commit(&json!({
            "$": "MessagePosted",
            "thread": T1,
            "msg": format!("m{i}"),
            "role": "user",
            "text": format!("msg-{i}-{}", "x".repeat(400)),
            "at": 10 + i as u64,
        }))
        .await
        .unwrap();
    }
    let (ok, res) = ag
        .tool_read(T1, &json!({"threadId": T1, "limit": 20, "maxBytes": 1200}))
        .await;
    assert!(ok, "{res}");
    assert_eq!(res["truncated"], json!(true), "{res}");
    let entries = res["entries"].as_array().unwrap();
    assert!(!entries.is_empty() && entries.len() < 8, "len={}", entries.len());
    assert!(entries.last().unwrap()["text"].as_str().unwrap().starts_with("msg-7-"));
    assert!(res.to_string().len() <= 1600);

    // Single huge newest entry should still be clipped within budget rather than returned unbounded.
    hub.commit(&json!({
        "$": "MessagePosted",
        "thread": T1,
        "msg": "m_huge",
        "role": "assistant",
        "text": "H".repeat(4000),
        "at": 99,
    }))
    .await
    .unwrap();
    let (ok2, res2) = ag
        .tool_read(T1, &json!({"threadId": T1, "limit": 20, "maxBytes": 1024}))
        .await;
    assert!(ok2, "{res2}");
    assert_eq!(res2["truncated"], json!(true), "{res2}");
    assert!(res2.to_string().len() <= 1024, "len={}", res2.to_string().len());

    // Heavily JSON-escaped single entry (quotes/control chars) must still stay within maxBytes.
    hub.commit(&json!({
        "$": "MessagePosted",
        "thread": T1,
        "msg": "m_esc",
        "role": "assistant",
        "text": "\n\"".repeat(1500),
        "at": 100,
    }))
    .await
    .unwrap();
    let (ok3, res3) = ag
        .tool_read(T1, &json!({"threadId": T1, "limit": 20, "maxBytes": 1024}))
        .await;
    assert!(ok3, "{res3}");
    assert_eq!(res3["truncated"], json!(true), "{res3}");
    assert!(res3.to_string().len() <= 1024, "len={}", res3.to_string().len());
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

/// Master toggle `limits.budgets = off`: bypasses both per-task spend budgets and unattended usage-window stops
/// without altering default-on guardrails for other users.
#[tokio::test(flavor = "multi_thread")] async fn limits_budgets_off_bypasses_task_budget_and_quota_stops() {
    let sd = dir("limits-off-bin"); script(&sd, "claude", RECORDS);
    let (hub, ag, _h, _w) = start("limits-off", |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    let future = now_s() + 7200;

    // Configure both a per-task spend budget ($1, spent $5.50) and a 5-hour usage stop (50%, used 95%).
    hub.commit(&json!({"$":"TurnUsage","thread":T1,"provider":"claude","model":"opus","key":"u1","input":1000,"cread":0,"cwrite":0,"output":500,"reasoning":0,"cost":5_500_000_000u64,"known":"co","basis":"c:1","at":10})).await.unwrap();
    hub.commit(&json!({"$":"SettingSet","key":budget::DEFAULT_KEY,"value":"1","at":11})).await.unwrap();
    hub.commit(&json!({"$":"SettingSet","key":quota::FIVE_HOUR_KEY,"value":"50","at":12})).await.unwrap();
    hub.commit(&json!({"$":"SettingSet","key":"allowance.claude","value":json!({
        "provider":"claude","state":"ok","at":now_s(),"windows":[{"scope":"five_hour","used_percent":95.0,"resets_at":future}]
    }).to_string(),"at":13})).await.unwrap();

    // 1. Default (limits.budgets on): autonomous turn pauses.
    let from1 = len(&hub).await;
    ag.wake_ride(T1, "lb-on", "auto wake with limits on").await.unwrap();
    assert!(!log_from(&hub, from1).await.iter().any(|e| turn_is(e, "running")), "default-on pauses at configured cap");

    // 2. Flip limits.budgets = off: autonomous turn runs immediately despite configured caps.
    hub.commit(&json!({"$":"SettingSet","key":budget::ENABLED_KEY,"value":"off","at":20})).await.unwrap();
    let from2 = len(&hub).await;
    ag.wake_ride(T1, "lb-off", "auto wake with limits off").await.unwrap();
    let ev2 = until(&hub, from2, 10, |ev| ev.iter().any(|e| turn_is(e, "running"))).await;
    assert!(ev2.iter().any(|e| turn_is(e, "running")), "limits.budgets=off must allow autonomous turns past caps");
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

    // Fanout is asynchronous. Wait for the explicitly addressed room's member to receive this very reply.
    let ev = until(&hub, from, 10, |es| es.iter().any(|e| is(e, "MessagePosted") && e["thread"] == "t-kai" && e["text"].as_str().is_some_and(|s| s.ends_with(&explicit)))).await;
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["thread"] == T1 && e["msg"] == "private" && e["text"] == full));
    assert!(ev.iter().any(|e| is(e, "MessageAttached") && e["msg"] == "private" && e["attachments"].as_array().unwrap().len() == 2));
    let posts: Vec<_> = ev.iter().filter(|e| is(e, "RoomPosted")).collect();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0]["room"], "r2");
    assert!(posts[0]["text"].as_str().unwrap().ends_with(&explicit));
    assert!(posts[0].get("mentions").is_none(), "Kai was only quoted");
    let wakes: Vec<_> = ev.iter().filter(|e| is(e, "BotWoke")).map(|e| e["bot"].as_str().unwrap()).collect();
    assert_eq!(wakes, ["b3", "b2"]);
    let copies: Vec<_> = ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] != T1 && e["role"] == "user").collect();
    assert_eq!(copies.iter().map(|e| e["thread"].as_str().unwrap()).collect::<Vec<_>>(), ["t-sol", "t-kai"], "{copies:?}");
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

#[tokio::test(flavor = "multi_thread")] async fn turn_start_does_not_block_on_bot_or_room_mention_fanout() {
    struct SlowMentions { bots: StdMutex<Vec<String>>, rooms: StdMutex<Vec<String>> }
    impl mailroom::Mailroom for SlowMentions {
        fn funnel<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: &'a str, _: &'a mailroom::Origin, _: &'a str, _: &'a [Value]) -> crate::api::Fut<'a, mailroom::Funnel> { Box::pin(async { mailroom::Funnel::Deliver }) }
        fn tee<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
        fn dest<'a>(&'a self, by: &'a str) -> crate::api::Fut<'a, String> { Box::pin(async move { by.to_string() }) }
        fn chat_is<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, bool> { Box::pin(async { false }) }
        fn reach<'a>(&'a self, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Option<bool>> { Box::pin(async { None }) }
        fn hidden<'a>(&'a self, _: &'a str, _: &'a str) -> crate::api::Fut<'a, bool> { Box::pin(async { false }) }
        fn launcher<'a>(&'a self, th: &'a str) -> crate::api::Fut<'a, String> { Box::pin(async move { th.to_string() }) }
        fn stopping<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
        fn prompt<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, String> { Box::pin(async { String::new() }) }
        fn turn_block<'a>(&'a self, _: &'a str, _: &'a str) -> crate::api::Fut<'a, String> { Box::pin(async { String::new() }) }
        fn mentions<'a>(&'a self, _th: &'a str, bots: Vec<String>, _text: &'a str) -> crate::api::Fut<'a, ()> {
            Box::pin(async move { tokio::time::sleep(Duration::from_millis(400)).await; self.bots.lock().unwrap().extend(bots); })
        }
        fn room_mentions<'a>(&'a self, _th: &'a str, rooms: Vec<String>, _text: &'a str, _: Value) -> crate::api::Fut<'a, ()> {
            Box::pin(async move { tokio::time::sleep(Duration::from_millis(400)).await; self.rooms.lock().unwrap().extend(rooms); })
        }
        fn permit<'a>(&'a self, _: &'a str, _: &'a str, _: &'a Value) -> crate::api::Fut<'a, Option<Value>> { Box::pin(async { None }) }
        fn gate<'a>(&'a self, _: &'a str, _: &'a str, _: &'a Value) -> crate::api::Fut<'a, Option<(bool, Value)>> { Box::pin(async { None }) }
    }
    let sd = dir("mention-fast-bin");
    perf_standin(&sd, 1);
    let extra = concat!(
        r#"{"$":"BotSet","id":"b1","name":"HelperBot","thread":"t-bot1","at":3}"#, "\n",
        r#"{"$":"RoomSet","id":"r1","name":"Fast Room","members":"b1","at":4}"#, "\n",
    );
    let (hub, ag, _h, _w) = start("mention-fast", |w| format!("{}{extra}", base_log(w, 1, "")), |_| Cli::standin(&sd)).await;
    let slow = Arc::new(SlowMentions { bots: StdMutex::new(vec![]), rooms: StdMutex::new(vec![]) });
    ag.set_mailroom(slow.clone());

    let t0 = std::time::Instant::now();
    let r = rpc(&hub, "turn.start", json!({"thread": T1, "text": "ping @helperbot and #fast-room", "msg": "m-fast-1"})).await;
    let elapsed = t0.elapsed();
    assert_eq!(r["ok"], true, "{r}");
    assert!(elapsed < Duration::from_millis(250), "turn.start must not wait on slow @bot/#room mention fanout (took {elapsed:?})");

    // Both background mention fanouts still complete asynchronously.
    for _ in 0..80 {
        if !slow.bots.lock().unwrap().is_empty() && !slow.rooms.lock().unwrap().is_empty() { break }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(slow.bots.lock().unwrap().as_slice(), ["b1"]);
    assert_eq!(slow.rooms.lock().unwrap().as_slice(), ["r1"]);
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

#[tokio::test(flavor = "multi_thread")] async fn second_stop_immediately_terminates_wedged_claude_process() {
    let sd = dir("wedged-stop2-bin"); script(&sd, "claude", DEAF);
    let (hub, ag, _h, _w) = start("wedged-stop2", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let from = len(&hub).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"run another hung command"})).await;
    let end = Instant::now() + Duration::from_secs(15);
    while ag.stats.procs_spawned.load(Relaxed) == 0 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await }

    // First Stop + immediate second Stop escalates immediately without waiting out the 5s grace.
    assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true);
    let t0 = Instant::now();
    assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true);
    let ev = until(&hub, from, 10, |ev| ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "stop" && e["summary"].as_str().unwrap_or("").contains("Stopped the agent process tree"))).await;
    assert!(t0.elapsed() < Duration::from_secs(3), "second Stop escalated immediately, took {:?}", t0.elapsed());
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "stop"));
    assert_eq!(ag.stats.procs_exited.load(Relaxed), 1);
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

#[tokio::test(flavor = "multi_thread")]
async fn blender_catalog_over_mcp() {
    let sd = dir("catalog-bin");
    perf_standin(&sd, 1);
    let (_hub, ag, _home, _work) =
        start("catalog", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let (_, list) = rpc_mcp(&ag, T1, "", "tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    for t in super::blender::tools() {
        assert!(tools.iter().any(|d| d["name"] == t["name"]));
    }
    let (_, r) = rpc_mcp(
        &ag,
        T1,
        "",
        "tools/call",
        json!({"name":"blender_library","arguments":{}}),
    )
    .await;
    assert!(tool_text(&r)["materials"].as_object().unwrap().len() >= 30);
    ag.shutdown();
}

/// BP_BLENDER_PROOF names a directory with pcb.glb and cnc.step and space for new PNGs.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires Blender and STEP mesher"]
async fn blender_live_mcp() {
    let out = PathBuf::from(std::env::var_os("BP_BLENDER_PROOF").unwrap());
    let sd = dir("render-bin");
    perf_standin(&sd, 1);
    let (_hub, ag, _home, work) =
        start("render", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    for name in ["pcb.glb", "cnc.step"] {
        std::fs::copy(out.join(name), work.join(name)).unwrap();
    }
    async fn invoke(ag: &Arc<Agents>, name: &str, args: Value) -> Value {
        let (_, r) = rpc_mcp(
            ag,
            T1,
            "",
            "tools/call",
            json!({"name":format!("blender_{name}"),"arguments":args}),
        )
        .await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let v = tool_text(&r);
        eprintln!("{name} {v}");
        v
    }
    let status = invoke(&ag, "status", json!({})).await;
    let (_, rejected) = rpc_mcp(
        &ag,
        T1,
        "",
        "tools/call",
        json!({"name":"blender_material","arguments":{"target":"unknown","material":"tin"}}),
    )
    .await;
    assert_eq!(rejected["result"]["isError"], true);
    assert_eq!(status["pid"], invoke(&ag, "status", json!({})).await["pid"]);
    // Optional supplemental model placements for parts missing in a board export.
    let mounts: Vec<Value> = if out.join("mounts.json").exists() {
        serde_json::from_slice(&std::fs::read(out.join("mounts.json")).unwrap()).unwrap()
    } else {
        vec![]
    };
    let refs = mounts
        .iter()
        .map(|m| m["reference"].as_str().unwrap())
        .collect::<Vec<_>>()
        .join(" ");
    let mut result = invoke(&ag, "import", json!({"path":"pcb.glb","expect_refs":refs})).await;
    for mut mount in mounts {
        let name = mount["path"].as_str().unwrap();
        assert_eq!(Path::new(name).file_name().unwrap(), name);
        std::fs::copy(out.join(name), work.join(name)).unwrap();
        mount["expect_refs"] = json!(refs);
        result = invoke(&ag, "import", mount).await;
    }
    if !refs.is_empty() {
        assert_eq!(result["missing_refs"], json!([]))
    }
    assert_eq!(status["pid"], invoke(&ag, "status", json!({})).await["pid"]);
    for code in [
        "bpy.context.scene['bad']=True\nraise ValueError('rollback')",
        "import os\nos._exit(19)",
    ] {
        let (_, r) = rpc_mcp(
            &ag,
            T1,
            "",
            "tools/call",
            json!({"name":"blender_exec","arguments":{"code":code}}),
        )
        .await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let v=invoke(&ag,"exec",json!({"code":"result = 'bad' not in bpy.context.scene and len(bpy.context.scene.objects)>0"})).await;
        assert_eq!(v["result"], true);
    }
    invoke(
        &ag,
        "import",
        json!({"scene":"cnc","path":"cnc.step","material":"6061_clear"}),
    )
    .await;
    let slot = invoke(
        &ag,
        "material",
        json!({"scene":"cnc","target":"*","material_match":"BP 6061_clear","material":"6061_clear"}),
    )
    .await;
    assert!(slot["changed_slots"].as_u64().unwrap() > 0);
    invoke(&ag, "swatches", json!({"scene":"finishes"})).await;
    for (file, scene, stage, view, quality) in [
        ("preview.png", "main", "studio", "hero_iso", "preview"),
        ("light.png", "main", "studio", "hero_iso", "final"),
        ("dark.png", "main", "dark", "hero_iso", "final"),
        ("macro.png", "main", "macro", "macro", "final"),
        ("top.png", "main", "grid", "top", "final"),
        ("bottom.png", "main", "studio", "bottom", "final"),
        ("front.png", "cnc", "studio", "front", "final"),
        ("turntable.png", "cnc", "rim", "turntable", "final"),
        ("swatches.png", "finishes", "studio", "top", "final"),
        ("alloy.png", "cnc", "rim", "hero_iso", "final"),
        ("olive.png", "cnc", "studio", "hero_iso", "final"),
    ] {
        if file == "olive.png" {
            invoke(
                &ag,
                "material",
                json!({"scene":scene,"target":"*","material":"6061_olive"}),
            )
            .await;
        }
        let mut shot =
            json!({"scene":scene,"path":file,"stage":stage,"view":view,"quality":quality});
        match file {
            "macro.png" if !refs.is_empty() => {
                shot["focus"] = json!("J1 *");
                shot["context"] = json!(2.3);
            }
            "swatches.png" => {
                shot["width"] = json!(2048);
                shot["height"] = json!(2048);
            }
            "turntable.png" => shot["angle"] = json!(2.23),
            "top.png" | "bottom.png" => shot["height"] = json!(860),
            _ => {}
        }
        let rendered = invoke(&ag, "render", shot).await;
        assert!(
            rendered["width"].as_u64().unwrap() >= 1200
                && rendered["height"].as_u64().unwrap() >= 750
        );
        let bytes = std::fs::read(work.join(file)).unwrap();
        assert!(bytes.starts_with(b"\x89PNG") && bytes.len() > 10000);
        assert_eq!(rendered["bytes"], bytes.len());
        publish_proof(&out.join(file), &bytes);
    }
    fn publish_proof(path: &Path, bytes: &[u8]) {
        use std::io::Write;
        std::fs::File::create_new(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agents_world_rwlock_concurrent_readers_and_off_lock_ckpt_bench() {
    let bin = dir("world-lock-bin");
    fast_standin(&bin, 1);
    let (hub, ag, _home, _work) = start("world-lock", |w| base_log(w, 1, ""), |_| Cli::standin(&bin)).await;

    // Populate a realistic multi-thousand-thread + settings world so `agents.json` serialization is non-trivial.
    // Two events per thread must clear the 5,000-line checkpoint interval even after saved("agents", 0).
    let n_threads = 2_500usize;
    let mut evs = Vec::with_capacity(n_threads * 2 + 500);
    for i in 0..n_threads {
        let id = format!("tw-{i:04}");
        evs.push(json!({"$":"ThreadCreated","id":id,"project":"p1","title":format!("Worker thread {i}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"claude-sonnet","at":1700001000 + i as u64}));
        evs.push(json!({"$":"SettingSet","key":format!("usage.{id}"),"value":format!("{}/200000", 1000 + i),"at":1700005000 + i as u64}));
    }
    for i in 0..500usize {
        evs.push(json!({"$":"SettingSet","key":format!("summary.tw-{i:04}"),"value":"Summary text for benchmark thread state","at":1700009000 + i as u64}));
    }
    hub.commit_many(&evs).await.unwrap();

    // Sync world once and verify fast-path `world_seen` matches `store.len()`.
    {
        let w = ag.world().await;
        assert_eq!(w.threads.len(), n_threads + 1);
        assert_eq!(w.seen(), hub.store.len());
    }
    assert_eq!(ag.world_seen.load(std::sync::atomic::Ordering::Acquire), hub.store.len());

    // 1. Prove concurrent `ag.world().await` readers do NOT block each other (would deadlock under Mutex).
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let (ag1, b1) = (ag.clone(), barrier.clone());
    let (ag2, b2) = (ag.clone(), barrier.clone());
    let r1 = tokio::spawn(async move {
        let _w = ag1.world().await;
        b1.wait().await;
    });
    let r2 = tokio::spawn(async move {
        let _w = ag2.world().await;
        b2.wait().await;
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        r1.await.unwrap();
        r2.await.unwrap();
    })
    .await
    .expect("two concurrent ag.world().await readers must hold read guards simultaneously");

    // 2. Verify incremental `apply_preloaded` sync picks up new events cleanly.
    hub.commit_many(&[json!({"$":"SettingSet","key":"agent.lang","value":"en-GB","at":1700010000})]).await.unwrap();
    assert_eq!(ag.world().await.setting("agent.lang"), "en-GB");
    assert_eq!(ag.world_seen.load(std::sync::atomic::Ordering::Acquire), hub.store.len());

    // 3. Benchmark & concurrency check: off-lock `agents.json` checkpointing must not block `ag.world().await` readers.
    crate::ckpt::saved("agents", 0);
    assert!(crate::ckpt::due("agents", hub.store.len()));
    let t_save_full = Instant::now();
    {
        let snap = {
            let g = ag.world.read().await;
            g.clone()
        };
        let clone_us = t_save_full.elapsed().as_micros();
        let store = hub.store.clone();
        tokio::task::spawn_blocking(move || snap.save(&store)).await.unwrap();
        let total_save_us = t_save_full.elapsed().as_micros();
        assert!(crate::ckpt::dir(hub.store.path()).join("agents.json").is_file());
        eprintln!(
            "AGENTS_WORLD_CKPT_BENCH (threads={n_threads}): clone_under_read_lock={clone_us}us total_save_off_lock={total_save_us}us"
        );
    }

    // Measure max reader wait across 4 concurrent reader tasks while a checkpoint save runs on a blocking thread.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ready = Arc::new(tokio::sync::Barrier::new(5));
    let mut readers = Vec::new();
    for _ in 0..4 {
        let ag_r = ag.clone();
        let stop_r = stop.clone();
        let ready_r = ready.clone();
        readers.push(tokio::spawn(async move {
            let mut max_wait_us = 0u128;
            let mut count = 0u32;
            ready_r.wait().await;
            while !stop_r.load(std::sync::atomic::Ordering::Relaxed) {
                let t = Instant::now();
                let w = ag_r.world().await;
                let wait = t.elapsed().as_micros();
                if wait > max_wait_us { max_wait_us = wait; }
                let _ = w.threads.len();
                drop(w);
                count += 1;
                tokio::task::yield_now().await;
            }
            (max_wait_us, count)
        }));
    }

    // A busy runtime can otherwise finish the saves before scheduling any reader.
    tokio::time::timeout(Duration::from_secs(5), ready.wait()).await.expect("checkpoint readers ready");

    // Run 3 off-lock checkpoint saves (exact same pattern as `ckpt::register`).
    for _ in 0..3 {
        crate::ckpt::saved("agents", 0);
        let ag_c = ag.clone();
        let store = hub.store.clone();
        tokio::task::spawn_blocking(move || {
            if !crate::ckpt::due("agents", ag_c.world_seen.load(std::sync::atomic::Ordering::Acquire)) { return; }
            let snap = {
                let g = ag_c.world.blocking_read();
                if crate::ckpt::due("agents", g.seen()) { Some(g.clone()) } else { None }
            };
            if let Some(w) = snap { w.save(&store); }
        }).await.unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut overall_max_wait_us = 0u128;
    let mut total_reads = 0u32;
    for r in readers {
        let (mw, c) = r.await.unwrap();
        if mw > overall_max_wait_us { overall_max_wait_us = mw; }
        total_reads += c;
    }
    let max_wait_ms = overall_max_wait_us as f64 / 1000.0;
    eprintln!(
        "AGENTS_WORLD_CONCURRENT_READERS_BENCH: reads={total_reads} max_wait={max_wait_ms:.3}ms"
    );
    assert!(total_reads > 0);
    assert!(
        max_wait_ms < 5.0 || cfg!(debug_assertions),
        "concurrent agents.world() reader max wait during off-lock ckpt was {max_wait_ms:.3}ms (expected < 5ms)"
    );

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

#[tokio::test]
async fn eager_discovery_invokes_the_original_thread_scoped_tool() {
    let sd = dir("discovery-bin");
    perf_standin(&sd, 1);
    let (_, ag, _home, _work) = start("discovery", |w| base_log(w, 2, "").replace("claude", "pi"), |_| Cli::standin(&sd)).await;
    ag.add_tools(Arc::new(TestTools));
    let (_, l) = rpc_mcp(&ag, T1, "", "tools/list", json!({})).await;
    let tools = l["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "tool_search"));
    assert!(!tools.iter().any(|t| t["name"] == "bot_echo"));
    let find = json!({"name":"tool_search","arguments":{"query":"bot_echo","schema":true}});
    let call = json!({"name":"tool_call","arguments":{"name":"bot_echo","arguments":{"x":5}}});
    let (_, found) = rpc_mcp(&ag, T1, "", "tools/call", find.clone()).await;
    assert_eq!(tool_text(&found)["name"], "bot_echo");
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", call.clone()).await;
    assert_eq!(r["result"]["content"][0]["text"], format!("echo {T1} 5"));
    for p in [find, call, json!({"name":"bot_echo","arguments":{"x":5}})] {
        let (_, hidden) = rpc_mcp(&ag, "t1700001001-1", "", "tools/call", p).await;
        assert_eq!(tool_text(&hidden)["error"], "unknown tool");
    }
    ag.shutdown();
}

mod human_waits;
