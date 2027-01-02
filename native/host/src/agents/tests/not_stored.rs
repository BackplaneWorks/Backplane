//! A full disk: the log takes nothing of a message. Its sender is told so, no agent gets it, what was to go with it still waits, and the same message sent again once there is
//! space is stored, once.
use super::*;

/// Claude's stand-in: keeps what it is given and streams the start of a reply it never ends.
const HALF: &str = "#!/bin/sh\nD=$(dirname \"$0\")\necho '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"rec-1\"}'\nwhile read -r l; do printf '%s\\n' \"$l\" >> \"$D/in.log\"; case \"$l\" in *'\"type\":\"user\"'*) printf '%s\\n' '{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"one line\\nand a half\"}},\"session_id\":\"rec-1\"}';; esac; done\n";
fn full(hub: &Hub, on: bool) { hub.fail_writes.store(on, Relaxed) }
fn mine(ev: &[Value], msg: &str) -> usize { ev.iter().filter(|e| is(e, "MessagePosted") && e["msg"] == msg).count() }
async fn send(hub: &Arc<Hub>, msg: &str, text: &str) -> Value { rpc(hub, "turn.start", json!({"thread":T1,"text":text,"msg":msg})).await }
fn refused(r: &Value) { assert_eq!((r["ok"].as_bool(), r["error"].as_str()), (Some(false), Some(NOT_STORED)), "{r}") }
/// The agent streamed `n` pieces and the screen has them (a piece is counted just before the hub gets it).
async fn streamed(hub: &Hub, ag: &Agents, n: u64) { let end = Instant::now() + Duration::from_secs(60); while ag.stats.deltas.load(Relaxed) < n || hub.live_snapshot().is_empty() { assert!(Instant::now() < end, "no text streamed"); tokio::time::sleep(Duration::from_millis(10)).await } }

#[tokio::test(flavor = "multi_thread")] async fn a_message_the_log_did_not_take_starts_nothing_and_goes_once_when_sent_again() {
    let sd = dir("ns-idle-bin"); script(&sd, "claude", RECORDS);
    let ride = codex::ride_add("", "mail-1", "waiting mail");
    let extra = [json!({"$":"SettingSet","key":format!("ride.{T1}"),"value":ride,"at":5}), json!({"$":"TurnQueued","thread":T1,"msg":"handoff:x","text":"the other agent's work","at":5})].iter().map(|e| format!("{e}\n")).collect::<String>();
    let (hub, ag, _h, _w) = start("ns-idle", |w| base_log(w, 1, &extra), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    full(&hub, true);
    for _ in 0..2 { refused(&send(&hub, "m-1", "zq the words").await) }
    assert_eq!(len(&hub).await, from); assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0, "no agent was started"); assert!(!ag.world().await.running(T1));
    full(&hub, false);
    for _ in 0..2 { assert_eq!(send(&hub, "m-1", "zq the words").await["ok"], true) }
    let l = lines_at_least(&sd, 1).await; let ev = log_from(&hub, from).await;
    assert_eq!(mine(&ev, "m-1"), 1, "{ev:?}"); assert_eq!(l.len(), 1, "{l:?}");
    let got = l[0].to_string(); for w in ["zq the words", "waiting mail", "the other agent's work"] { assert_eq!(got.matches(w).count(), 1, "{w}: {got}") }
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_message_into_a_running_claude_turn_the_log_did_not_take_leaves_the_turn_alone() {
    let sd = dir("ns-mid-bin"); script(&sd, "claude", HALF);
    let (hub, ag, _h, _w) = start("ns-mid", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    assert_eq!(send(&hub, "m-1", "zq first").await["ok"], true); streamed(&hub, &ag, 1).await; let from = len(&hub).await; let live = hub.live_snapshot(); assert_eq!(live[0].1, "one line\nand a half");
    full(&hub, true); refused(&send(&hub, "m-2", "zq second").await); full(&hub, false);
    assert_eq!(hub.live_snapshot(), live, "what had streamed is on the screen as before");
    tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!(user_lines(&sd).len(), 1, "the agent got nothing of it"); assert!(ag.world().await.running(T1));
    assert_eq!(send(&hub, "m-2", "zq second").await["ok"], true);
    let l = lines_at_least(&sd, 2).await; let ev = log_from(&hub, from).await; assert_eq!(l.len(), 2);
    assert_eq!(mine(&ev, "m-2"), 1); assert_eq!(ev.iter().filter(|e| e["msg"] == "m-2:before" && e["text"] == "one line\n").count(), 1, "the reply's start is posted once: {ev:?}");
    assert!(l[1].to_string().contains("zq second")); ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_steer_of_a_codex_turn_the_log_did_not_take_does_not_stop_it() {
    let (hub, ag, sd) = codex_start("ns-cx").await;
    assert_eq!(send(&hub, "m-1", "slow first").await["ok"], true); streamed(&hub, &ag, 1).await; let from = len(&hub).await; let live = hub.live_snapshot(); assert_eq!(live[0].1, "par");
    full(&hub, true); refused(&send(&hub, "m-2", "zq second").await); let after = hub.live_snapshot(); full(&hub, false);
    assert_eq!(after, live); assert_eq!((ag.stats.procs_spawned.load(Relaxed), ag.stats.procs_exited.load(Relaxed)), (1, 0), "the running turn was not cut");
    assert_eq!(send(&hub, "m-2", "zq second").await["ok"], true);
    let ev = until(&hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await; assert_eq!(mine(&ev, "m-2"), 1, "{ev:?}");
    assert!(std::fs::read_to_string(sd.join("stdin.log")).unwrap().contains("zq second")); ag.shutdown();
}
/// One message from the queue, and all that waits (Resume): the queue is as it was, and nothing started.
#[tokio::test(flavor = "multi_thread")] async fn what_waits_in_the_queue_still_waits_when_the_log_does_not_take_its_start() {
    let sd = dir("ns-queue-bin"); script(&sd, "claude", RECORDS);
    let extra = ["a", "b", "c"].map(|m| json!({"$":"TurnQueued","thread":T1,"msg":m,"text":format!("zq {m}"),"at":5}).to_string() + "\n").concat();
    let (hub, ag, _h, _w) = start("ns-queue", |w| base_log(w, 1, &extra), |_| Cli::standin(&sd)).await; let from = len(&hub).await;
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone())));
    full(&hub, true);
    refused(&rpc(&hub, "queue.steer", json!({"thread":T1,"msg":"b"})).await); refused(&rpc(&hub, "queue.resume", json!({"thread":T1})).await);
    assert_eq!(len(&hub).await, from); assert_eq!(ag.stats.procs_spawned.load(Relaxed), 0);
    full(&hub, false);
    assert_eq!(rpc(&hub, "queue.steer", json!({"thread":T1,"msg":"b"})).await["ok"], true); assert_eq!(rpc(&hub, "queue.steer", json!({"thread":T1,"msg":"b"})).await["ok"], false, "it is gone from the queue");
    let l = lines_at_least(&sd, 1).await; assert_eq!(l.len(), 1); assert!(l[0].to_string().contains("zq b") && !l[0].to_string().contains("zq a"), "{l:?}");
    let ev = log_from(&hub, from).await; let at = |f: &dyn Fn(&Value) -> bool| ev.iter().position(f).unwrap();
    assert_eq!(at(&|e| turn_is(e, "running")), at(&|e| is(e, "QueueTakenOne")) + 1, "out of the queue with its start: {ev:?}"); ag.shutdown();
}
/// A hub that ends anywhere while a queued message goes to its agent: at every line of that commit (a power cut can tear it, a kill cannot) the words are in the queue or
/// with the agent's next turn, once, and never in both or neither. For a turn of its own, for one that runs, and for Resume.
#[tokio::test(flavor = "multi_thread")] async fn a_hub_that_ends_as_a_queued_message_goes_to_its_agent_has_it_in_one_place() {
    for (name, running, method, p) in [("one", false, "queue.steer", json!({"thread":T1,"msg":"b"})), ("mid", true, "queue.steer", json!({"thread":T1,"msg":"b"})), ("all", false, "queue.resume", json!({"thread":T1}))] {
        let sd = dir(&format!("ns-kill-{name}-bin")); script(&sd, "claude", RECORDS); let queued = |m: &str| json!({"$":"TurnQueued","thread":T1,"msg":m,"text":format!("zq-{m}"),"at":5}).to_string() + "\n";
        let (hub, ag, _h, _w) = start(&format!("ns-kill-{name}"), |w| base_log(w, 1, &(queued("b") + &if method == "queue.steer" { queued("c") } else { String::new() })), |_| Cli::standin(&sd)).await;
        crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone())));
        if running { assert_eq!(send(&hub, "m-1", "first").await["ok"], true); lines_at_least(&sd, 1).await; }
        let from = len(&hub).await; let r = rpc(&hub, method, p).await; assert_eq!(r["ok"], true, "{name}: {r}"); ag.shutdown();
        let all = hub.store.range(0, usize::MAX).unwrap(); let out = (from..all.len()).find(|i| all[*i].contains("\"QueueTaken")).unwrap();
        for cut in from..=(out + 2).min(all.len()) {
            let sd = dir(&format!("ns-kill-{name}{cut}-bin")); script(&sd, "claude", RECORDS);
            let (hub, ag, _h, _w) = start(&format!("ns-kill-{name}{cut}"), |_| all[..cut].join("\n") + "\n", |_| Cli::standin(&sd)).await;
            assert_eq!(send(&hub, "m-9", "go").await["ok"], true); let end = Instant::now() + Duration::from_secs(20);
            while !user_lines(&sd).iter().any(|l| l.to_string().contains("go")) { assert!(Instant::now() < end, "{name} {cut}"); tokio::time::sleep(Duration::from_millis(50)).await }
            let waits = ag.world().await.queue_waiting(T1) && hub_queue(&hub, "b"); let told: usize = user_lines(&sd).iter().map(|l| l.to_string().matches("zq-b").count()).sum();
            assert_eq!((waits, told), if cut <= out { (true, 0) } else { (false, 1) }, "{name}: {} of the commit's lines: {:?}", cut - from, &all[from..cut]); ag.shutdown();
        }
    }
}
fn hub_queue(hub: &Hub, msg: &str) -> bool { hub.store.all().iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).fold(false, |q, e| match e["$"].as_str() { Some("TurnQueued") if e["msg"] == msg => true, Some("QueueTakenOne") if e["msg"] == msg => false, Some("QueueTaken") => false, _ => q }) }
/// The agent's own words to the person (`thread_reply`): it is told when nobody can see them, and said again they are there once.
#[tokio::test(flavor = "multi_thread")] async fn an_agents_reply_the_log_did_not_take_is_an_error_to_the_agent_and_is_posted_once_when_said_again() {
    let sd = dir("ns-say-bin"); script(&sd, "claude", RECORDS); let (hub, ag, _h, _w) = start("ns-say", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    assert_eq!(send(&hub, "m-1", "zq long work").await["ok"], true); lines_at_least(&sd, 1).await;
    let say = || rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"thread_reply","arguments":{"text":"zq halfway"}})); let from = len(&hub).await;
    full(&hub, true); let (_, r) = say().await; full(&hub, false);
    assert_eq!(r["result"]["isError"], true, "{r}"); assert!(r.to_string().contains(NOT_STORED) && r.to_string().contains("The person has not seen it"), "{r}"); assert!(ag.world().await.running(T1), "the turn goes on");
    let (_, r) = say().await; assert_eq!(r["result"]["isError"], false, "{r}");
    assert_eq!(log_from(&hub, from).await.iter().filter(|e| is(e, "MessagePosted") && e["text"] == "zq halfway").count(), 1); ag.shutdown();
}
/// An agent's review comment: no id for one that is nowhere.
#[tokio::test(flavor = "multi_thread")] async fn a_review_comment_the_log_did_not_take_is_an_error_to_the_agent() {
    let sd = dir("ns-rv-bin"); script(&sd, "claude", RECORDS); let (hub, ag, _h, _w) = start("ns-rv", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let a = json!({"op":"add","text":"zq too thin","file":"a.c","line":3});
    full(&hub, true); let (ok, r) = ag.tool_review_comment(T1, &a).await; full(&hub, false); assert_eq!((ok, r), (false, json!({"error":NOT_STORED}))); assert!(ag.review_list(T1).await.is_empty());
    let (ok, r) = ag.tool_review_comment(T1, &a).await; assert!(ok && r["id"].is_string(), "{r}"); assert_eq!(ag.review_list(T1).await.len(), 1); ag.shutdown();
}
/// A Stop on a full disk stops the agent and says that it was not saved. The log hears of it once there is space, with the text written by then: by itself, by a second Stop, or
/// ahead of the next message. Claude and Codex.
#[tokio::test(flavor = "multi_thread")] async fn a_stop_the_log_did_not_take_is_said_and_kept_once_there_is_space() {
    for (cx, how) in [(false, "press"), (true, "press"), (false, "alone"), (false, "message")] {
        let claude = dir("ns-stop-bin"); script(&claude, "claude", HALF);
        let (hub, ag, _a, _b) = if cx { let (h, a, sd) = codex_start("ns-stop-cx").await; (h, a, Some(sd), None) } else { let (h, a, x, y) = start("ns-stop", |w| base_log(w, 1, ""), |_| Cli::standin(&claude)).await; (h, a, Some(x), Some(y)) };
        let who = format!("codex {cx}, {how}"); assert_eq!(send(&hub, "m-1", "slow first").await["ok"], true); streamed(&hub, &ag, 1).await; let from = len(&hub).await;
        full(&hub, true); let r = rpc(&hub, "turn.interrupt", json!({"thread":T1})).await; assert_eq!((r["ok"].as_bool(), r["error"].as_str()), (Some(false), Some(STOP_NOT_STORED)), "{who}");
        assert!(hub.live_snapshot().is_empty(), "{who}: the agent is stopped");
        // (what the turn's own start still writes meanwhile, as the agent's session, is none of this)
        let said = log_from(&hub, from).await; assert!(!said.iter().any(|e| turn_is(e, "interrupted") || is(e, "MessagePosted")), "{who}: nothing of the stop is in the log: {said:?}");
        if how == "press" { assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["error"], STOP_NOT_STORED, "{who}: still no space") }
        if how == "message" { refused(&send(&hub, "m-2", "zq second").await) }
        full(&hub, false);
        match how { "press" => assert_eq!(rpc(&hub, "turn.interrupt", json!({"thread":T1})).await["ok"], true), "message" => assert_eq!(send(&hub, "m-2", "zq second").await["ok"], true), _ => {} }
        let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await; tokio::time::sleep(Duration::from_millis(300)).await; let all = log_from(&hub, from).await;
        assert_eq!(all.iter().filter(|e| turn_is(e, "interrupted")).count(), 1, "{who}: once: {all:?}"); assert_eq!(ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "assistant").count(), 1, "{who}: what it had written is kept: {ev:?}");
        if how == "message" { assert!(ev.iter().position(|e| turn_is(e, "interrupted")) < all.iter().position(|e| e["msg"] == "m-2"), "{all:?}"); assert_eq!(mine(&all, "m-2"), 1) } else { assert!(!ag.world().await.running(T1), "{who}") }
        ag.shutdown();
    }
}
/// Work that waits for a lock, a lock given back and a place in its queue: what the log did not take is answered with the reason and has changed nothing. With space it is as asked.
#[tokio::test(flavor = "multi_thread")] async fn a_cancel_the_log_did_not_take_is_said_and_the_work_still_waits() {
    const UNCHANGED: &str = super::super::locks::UNCHANGED;
    let (hub, ag, _h, w) = locks_up("ns-lock", |_| String::new()).await; let made = w.join("made");
    assert_eq!(ag.tool_lock_acquire(T1, &json!({"name":"x"})).await.1["held"], true);
    let (_, j) = ag.tool_work_run(T2, &json!({"command":format!("touch '{}'", made.display()),"lock":"x","note":"zq job"})).await; let id = j["id"].as_str().unwrap().to_string();
    assert_eq!(ag.tool_lock_acquire(T3, &json!({"name":"x"})).await.1["position"], 2);
    let from = len(&hub).await; let before = lock_now(&ag, "x").await; full(&hub, true);
    assert_eq!(rpc(&hub, "work.cancel", json!({"thread":T2,"id":id})).await["error"], UNCHANGED, "the person's Stop");
    for (ok, r) in [ag.tool_work_cancel(T2, &json!({"id":id})).await, ag.tool_lock_cancel(T3, &json!({"name":"x"})).await, ag.tool_lock_release(T1, &json!({"name":"x"})).await] { assert!(!ok && r["error"] == UNCHANGED, "{r}") }
    full(&hub, false); assert_eq!(len(&hub).await, from); assert_eq!(lock_now(&ag, "x").await, before); assert_eq!(ag.rows_of(T2).await.len(), 1, "its row still shows it");
    assert_eq!(ag.tool_work_cancel(T2, &json!({"id":id})).await.1["state"], "cancelled"); assert_eq!(ag.tool_lock_cancel(T3, &json!({"name":"x"})).await.1["cancelled"], true); assert_eq!(ag.tool_lock_release(T1, &json!({"name":"x"})).await.1["released"], true);
    let l = lock_now(&ag, "x").await; assert!(l["holder"].is_null() && l["waiters"].as_array().unwrap().is_empty(), "{l}"); assert!(ag.rows_of(T2).await.is_empty());
    tokio::time::sleep(Duration::from_millis(500)).await; assert!(!made.exists(), "it never started"); ag.shutdown();
}
