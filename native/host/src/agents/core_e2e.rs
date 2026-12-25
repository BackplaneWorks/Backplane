//! The core MCP loop a Claude thread drives, with a stand-in agent (its turns echo "re: <text>"): launch a subthread, send it a message,
//! read the reply, receive its reports, and wait on it with wake_on. Same hub, same tool entry points the MCP server calls.
use super::*;
use serde_json::json;

fn tool(ag: &Arc<Agents>, name: &str) -> Arc<dyn mcp::ToolSet> { ag.tool_sets().into_iter().find(|s| s.owns(name)).expect("a tool set serves it") }
/// The reports posted to `to`; not its own answer to one, whose id starts with the report's (cut short, and posted, when the next report comes mid-turn).
fn reports(ev: &[Value], to: &str) -> Vec<String> { ev.iter().filter(|e| is(e, "MessagePosted") && e["thread"] == to && e["role"] != "assistant" && e["msg"].as_str().map_or(false, |m| m.contains(":lr-"))).map(|e| e["text"].as_str().unwrap_or("").to_string()).collect() }

#[tokio::test(flavor = "multi_thread")] async fn launch_send_read_and_the_reports_come_back() {
    let (hub, ag, _sd) = codex_start("ce1").await; let from = len(&hub).await;
    let (ok, r) = ag.tool_launch(T1, &json!({"prompt":"first job","provider":"codex"})).await; assert!(ok, "{r}"); let child = r["threadId"].as_str().unwrap().to_string();
    let ev = until(&hub, from, 30, |ev| !reports(ev, T1).is_empty()).await;
    assert!(reports(&ev, T1)[0].contains("completed:\n\nre: first job"), "{:?}", reports(&ev, T1));
    let (ok, r) = ag.tool_send(T1, &json!({"threadId":child,"text":"second job"})).await; assert!(ok, "{r}");
    let ev = until(&hub, from, 30, |ev| reports(ev, T1).len() >= 2).await;
    assert!(reports(&ev, T1)[1].contains("completed:\n\nre: second job"), "{:?}", reports(&ev, T1));
    let (ok, r) = ag.tool_read(T1, &json!({"threadId":child})).await; assert!(ok, "{r}");
    let texts: Vec<String> = r["entries"].as_array().unwrap().iter().filter_map(|e| e["text"].as_str().map(String::from)).collect();
    assert!(texts.iter().any(|t| t.trim() == "re: first job") && texts.iter().any(|t| t.trim() == "re: second job"), "{texts:?}");
    let (ok, r) = ag.tool_list(T1, &json!({})).await; assert!(ok && r.to_string().contains(&child), "{r}"); ag.shutdown();
}

// ---- a hub on a copy of a log: BACKPLANE_COPY=1 is read once per process, so the probe runs in a child ----
#[tokio::test(flavor = "multi_thread")] async fn wake_copy_child_probe() {
    if std::env::var("BP_WAKE_COPY_PROBE").is_err() { return }
    assert!(crate::copy::on());
    let sd = dir("wkc-bin"); perf_standin(&sd, 1); const T2: &str = "t1700001001-1";
    let (hub, ag, _h, _w) = start("wkc", |w| base_log(w, 2, &format!("{{\"$\":\"WakeSet\",\"id\":\"w-open\",\"by\":\"{T1}\",\"kind\":\"thread\",\"target\":\"{T2}\",\"events\":[\"end\",\"ask\"],\"once\":false,\"note\":\"\",\"at\":1700000005}}\n")), |_| Cli::standin(&sd)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    hub.commit_many(&[json!({"$":"TurnChanged","thread":T2,"state":"running","at":1700000010}), json!({"$":"AskOpened","id":"q1","thread":T2,"kind":"question","tool":"AskUserQuestion","detail":"which?","options":"","at":1700000011}), json!({"$":"TurnChanged","thread":T2,"state":"completed","at":1700000012})]).await.unwrap();
    let n = len(&hub).await; tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(len(&hub).await, n, "nothing is written on a copy: no wake message, no turn, no drop");
    assert!(!log_from(&hub, 0).await.iter().any(|e| e["thread"] == T1 && is(e, "MessagePosted")), "the subscriber was told nothing");
    let ts = tool(&ag, "wake_on");
    let (ok, l) = ts.call(T1, "wake_list", &json!({})).await; assert!(ok && l["wakes"].as_array().unwrap().len() == 1, "{l}");
    for (name, a) in [("wake_on", json!({"kind":"thread","target":T2})), ("wake_cancel", json!({"id":"w-open"}))] { let (ok, r) = ts.call(T1, name, &a).await; assert!(!ok && r["error"].as_str().unwrap().contains("off on a copy"), "{name}: {r}"); }
    assert_eq!(len(&hub).await, n, "a refused tool writes nothing"); ag.shutdown();
}
#[test] fn a_hub_on_a_copy_wakes_nobody_and_the_writing_tools_are_refused() {
    let me = std::env::current_exe().unwrap();
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, me).args(["agents::tests::core_e2e::wake_copy_child_probe", "--exact", "--nocapture", "--test-threads=1"]).env("BACKPLANE_COPY", "1").env("BP_WAKE_COPY_PROBE", "1").env_remove("BACKPLANE_AGENTS").output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)); assert!(String::from_utf8_lossy(&o.stdout).contains("wake_copy_child_probe ... ok"));
}

#[tokio::test(flavor = "multi_thread")]
async fn exhausted_launch_known_limits_refuse_before_creating_threads_or_tasks() {
    let (hub, ag, _sd) = codex_start("exhausted-known").await;
    let now = now_s();
    let reset = now + 600;
    let limit = json!({"scope":"claude/opus","reason":"HTTP 429: too many requests","reset":reset,"at":now});
    hub.commit(&set("fallback.outage.claude/opus".into(), limit.to_string(), now)).await.unwrap();
    let from = len(&hub).await;
    let args = json!({"prompt":"worker","provider":"claude","model":"opus","project":"p1"});
    for (ok, r) in [ag.tool_launch(T1, &args).await, ag.tool_delegate(T1, &args).await,
                    ag.far_serve("L", "L~boss", "thread_launch", &args).await] {
        assert!(!ok, "{r}");
        assert_eq!(r["code"], "provider_unavailable");
        assert_eq!(r["reason"], limit["reason"]);
        assert_eq!(r["resetsAt"], reset);
        assert_eq!(r["model"], "opus");
        assert!(r["alternatives"].as_array().unwrap().iter().any(|a| a["provider"] == "claude" && a["model"] != "opus"), "{r}");
    }
    let usage = json!({"provider":"codex","state":"ok","at":now,"windows":[{"scope":"five_hour","used_percent":90,"resets_at":reset}]});
    hub.commit_many(&[set(quota::FIVE_HOUR_KEY.into(),"80".into(),now),set("allowance.codex".into(),usage.to_string(),now)]).await.unwrap();
    let (ok, r) = ag.tool_delegate(T1, &json!({"prompt":"worker"})).await;
    assert!(!ok && r["reason"].as_str().unwrap().contains("80%"), "{r}");
    let bots = crate::bots::start(hub.clone(), ag.clone()).await;
    let (ok, r) = bots.swarm_create(T1, &json!({"topic":"test","members":[args,{"provider":"codex"}]})).await;
    assert!(!ok && r["failures"].as_array().unwrap().len() == 2, "{r}");
    assert_eq!(r["failures"][0]["resetsAt"], reset);
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e,"TaskDelegated") || is(e,"ThreadLaunched")));
    ag.shutdown();
}

fn failing_codex(dir: &Path, reason: &str, reset: u64) {
    let fail = json!({"type":"turn.failed","error":{"message":reason,"resets_at":reset}});
    script(dir, "codex", &format!("#!/bin/sh\necho '{{\"type\":\"thread.started\",\"thread_id\":\"test\"}}'\necho '{fail}'\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn exhausted_launch_muted_swarm_member_reports_wait_once() {
    let sd = dir("exhausted-wait");
    let reset = now_s() + 600;
    failing_codex(&sd, "HTTP 429: too many requests", reset);
    fast_standin(&sd, 1);
    let (hub, ag, _h, _w) = start("exhausted-wait", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let bots = crate::bots::start(hub.clone(), ag.clone()).await;
    hub.commit_many(&[set("fallback.on".into(),"off".into(),now_s()),
        set("fallback.outage.grok".into(),json!({"scope":"grok","reason":"no capacity","reset":reset}).to_string(),now_s())]).await.unwrap();
    let from = len(&hub).await;
    let (ok, r) = bots.swarm_create(T1, &json!({"topic":"test","members":[{"provider":"codex","model":"gpt-6.2-sol"},{"provider":"grok"}]})).await;
    assert!(ok && r["members"].as_array().unwrap().len() == 1, "{r}");
    assert_eq!(r["failures"][0]["provider"], "grok");
    let child = r["members"][0]["thread"].as_str().unwrap();
    let ev = until(&hub, from, 20, |ev| !reports(ev, T1).is_empty()).await;
    let notes = reports(&ev, T1);
    assert_eq!(notes.len(), 1, "{ev:?}");
    for expected in [child, "codex/gpt-6.2-sol", "HTTP 429", "waiting", &reset.to_string(), "claude"] {
        assert!(notes[0].contains(expected), "{notes:?}");
    }
    let (ok, add) = bots.swarm_control(T1, &json!({"room":r["room"],"action":"add","member":{"provider":"codex","model":"gpt-6.2-sol"}})).await;
    assert!(!ok && add["code"] == "provider_unavailable", "{add}");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn exhausted_launch_settled_bot_hears_about_a_worker_waiting_for_reset() {
    let bin = dir("exhausted-bot");
    let reset = now_s() + 300;
    failing_codex(&bin, "Model out of capacity", reset);
    fast_standin(&bin, 1);
    let (hub, ag, _h, _w) = start("exhausted-bot", |w| base_log(w, 1, ""), |_| Cli::standin(&bin)).await;
    let _bots = crate::bots::start(hub.clone(), ag.clone()).await;
    let bot = rpc(&hub, "bots.create", json!({"name":"coordinator"})).await["bot"].clone();
    let ev = until(&hub, 0, 20, |ev| ev.iter().any(|e| is(e,"BotSet") && e["id"] == bot)).await;
    let chat = ev.iter().find(|e| is(e,"BotSet") && e["id"] == bot).unwrap()["thread"].as_str().unwrap();
    let now = now_s();
    hub.commit_many(&[set("fallback.chain".into(), "codex".into(), now),
        json!({"$":"ThreadSettled","id":chat,"manual":false,"at":now})]).await.unwrap();
    let from = len(&hub).await;
    let (ok, r) = ag.tool_launch(chat, &json!({"project":"p1","prompt":"work","provider":"codex","model":"gpt-6.2-sol"})).await;
    assert!(ok, "{r}");
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e,"running") && e["thread"] == chat)).await;
    let notes = reports(&ev, chat);
    assert_eq!(notes.len(), 1, "{ev:?}");
    assert!(notes[0].contains("Model out of capacity") && notes[0].contains(&reset.to_string()), "{notes:?}");
    assert!(ev.iter().any(|e| turn_is(e,"running") && e["thread"] == chat));
    ag.shutdown();
}
