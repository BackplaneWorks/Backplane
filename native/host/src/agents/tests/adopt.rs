//! An existing thread joins a swarm with real turns (stand-in agent): its conversation and session go on, a running turn is not cut short, and its
//! launcher is not told of every turn its peers' posts start (bots/adopt.rs).
use super::*;

const T2: &str = "t1700001001-1";
fn ends(ev: &[Value], th: &str) -> usize { ev.iter().filter(|e| turn_is(e, "completed") && e["thread"] == th).count() }
fn replies(ev: &[Value], th: &str) -> Vec<String> { ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == th && e["role"] == "assistant").map(|e| e["text"].as_str().unwrap().to_string()).collect() }
fn reports(ev: &[Value], to: &str) -> usize { ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == to && e["role"] != "assistant" && e["msg"].as_str().is_some_and(|m| m.contains(":lr-"))).count() }
/// (the brief says "change": a stand-in that hangs on "hang" would wait a minute on it)
fn plain() -> String { let s = CODEX_STANDIN.replace(" *die*) exit 3;; *hang*) sleep 60;;", ""); assert_ne!(s, CODEX_STANDIN); s }
async fn two(name: &str) -> (Arc<Hub>, Arc<Agents>, Arc<crate::bots::rpc::Bots>, [crate::plat::tmp::TempDir; 3]) {
    let sd = dir(&format!("{name}-bin")); script(&sd, "codex", &plain());
    let (hub, ag, h, w) = start(name, |w| base_log(w, 2, "").replace("\"provider\":\"claude\"", "\"provider\":\"codex\""), |_| Cli::standin(&sd)).await;
    let bots = crate::bots::start(hub.clone(), ag.clone()).await; (hub, ag, bots, [sd, h, w])
}

#[tokio::test(flavor = "multi_thread")] async fn an_idle_thread_joins_with_its_session_and_history_and_leaves_with_them() {
    let (hub, ag, bots, d) = two("ad-idle").await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq the old work"})).await; until(&hub, 0, 30, |ev| ends(ev, T1) == 1).await;
    let from = len(&hub).await;
    let (ok, r) = bots.swarm_create("", &json!({"topic":"debounce","seed":"zq-seed","members":[{"thread":T1,"role":"driver"},{"thread":T2}]})).await; assert!(ok, "{r}"); let room = r["room"].as_str().unwrap();
    // idle: the brief starts a turn in the same session, and the conversation goes on in the same thread
    let ev = until(&hub, from, 30, |ev| ends(ev, T1) >= 1 && ends(ev, T2) >= 1).await; assert!(ends(&ev, T1) >= 1, "{ev:?}");
    let said = replies(&ev, T1); assert!(said[0].contains("your own thread, now also a member") && said[0].contains("zq-seed"), "{said:?}");
    let argv = std::fs::read_to_string(d[0].join("argv.log")).unwrap(); assert!(argv.lines().any(|l| l.contains("resume") && l.contains("cs-1")), "its session is resumed: {argv}");
    assert!(!ev.iter().any(|e| is(e, "ThreadCreated")), "no new thread");
    let (_, h) = ag.tool_read(T1, &json!({"threadId":T1})).await; assert!(h.to_string().contains("zq the old work"), "{h}");
    // a peer's post wakes it as it does every member
    let from = len(&hub).await; let (ok, x) = bots.tool_call(T2, "room_post", &json!({"room":room,"text":"@driver zq-ping"})).await; assert!(ok, "{x}");
    let ev = until(&hub, from, 30, |ev| replies(ev, T1).iter().any(|t| t.contains("zq-ping"))).await; assert!(replies(&ev, T1).iter().any(|t| t.contains("zq-ping")), "{ev:?}");
    // removed: the thread is there with all of it, and works on by itself
    let (ok, x) = bots.swarm_control("", &json!({"room":room,"action":"remove","thread":T1})).await; assert!(ok, "{x}");
    let from = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq on my own"})).await;
    let ev = until(&hub, from, 30, |ev| replies(ev, T1).iter().any(|t| t.contains("zq on my own"))).await; assert!(replies(&ev, T1).iter().any(|t| t.contains("zq on my own")), "{ev:?}");
    assert!(!log_from(&hub, 0).await.iter().any(|e| is(e, "ThreadArchived") || is(e, "ThreadDeleted")));
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_running_turn_ends_as_it_would_and_then_the_brief_comes() {
    let (hub, ag, bots, d) = two("ad-run").await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"slow original"})).await; wait_file(&d[0].join("pid")).await; until(&hub, 0, 20, |ev| ev.iter().any(|e| turn_is(e, "running") && e["thread"] == T1)).await;
    let (ok, r) = bots.swarm_create("", &json!({"topic":"debounce","members":[{"thread":T2},{"provider":"codex"}]})).await; assert!(ok, "{r}");
    let (ok, a) = bots.swarm_control("", &json!({"room":r["room"],"action":"add","thread":T1,"role":"driver"})).await; assert!(ok, "{a}");
    assert_eq!(ends(&log_from(&hub, 0).await, T1), 0, "it is still at work when it joins");
    let ev = until(&hub, 0, 40, |ev| ends(ev, T1) >= 2).await; let said = replies(&ev, T1);
    assert!(said.len() >= 2 && said[0].contains("slow original") && !said[0].contains("your own thread"), "the running turn ends with its own work: {said:?}");
    assert!(said[1].contains("your own thread, now also a member"), "then the brief: {said:?}");
    assert!(!ev.iter().any(|e| e["thread"] == T1 && is(e, "ActivityLogged") && e["kind"] == "steer"), "nothing was cut short");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_launched_thread_in_a_swarm_does_not_report_its_board_turns() {
    let (hub, ag, bots, _d) = two("ad-rep").await;
    // (the hub's state says who is in a live swarm: main.rs starts it with every hub)
    let pol = crate::statehost::start_unshared(hub.clone()); let end = Instant::now() + Duration::from_secs(20); while !pol.booted() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(5)).await } assert!(pol.booted());
    let (ok, r) = ag.tool_launch(T1, &json!({"prompt":"zq job","provider":"codex"})).await; assert!(ok, "{r}"); let child = r["threadId"].as_str().unwrap().to_string();
    until(&hub, 0, 30, |ev| reports(ev, T1) == 1).await; tokio::time::sleep(Duration::from_millis(1100)).await;
    let (ok, r) = bots.swarm_create("", &json!({"topic":"debounce","members":[{"thread":child},{"thread":T2}]})).await; assert!(ok, "{r}");
    until(&hub, 0, 30, |ev| ends(ev, &child) >= 2).await; tokio::time::sleep(Duration::from_millis(1200)).await;
    let ev = log_from(&hub, 0).await; assert!(ends(&ev, &child) >= 2, "{ev:?}"); assert_eq!(reports(&ev, T1), 1, "only its own job was reported");
    // out of the swarm its launcher hears of it again
    let (ok, x) = bots.swarm_control("", &json!({"room":r["room"],"action":"remove","thread":child})).await; assert!(ok, "{x}");
    let (ok, x) = ag.tool_send(T1, &json!({"threadId":child,"text":"zq second job"})).await; assert!(ok, "{x}");
    let ev = until(&hub, 0, 30, |ev| reports(ev, T1) >= 2).await; assert!(reports(&ev, T1) >= 2, "its launcher hears again");
    ag.shutdown();
}
