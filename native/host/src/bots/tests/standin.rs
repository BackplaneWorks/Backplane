//! The uberbot end to end on a temp home: the real hub, agents and bots (`bots::start`, as main.rs does) with a stand-in `claude` that reaches its tools over the MCP URL it was started with.
//! The person's message gives Bub a turn, a tool call saves a memory, the next turn starts with that memory, and a routine that comes due gives its run a turn of its own.
use super::*;
use crate::agents::{proc::Cli, Agents};
use std::{path::Path, time::{Duration, Instant}};

/// `@LOG@`: a file; each turn's input and each tool answer go there. A message with `zqsave` saves a memory, a run's brief (`<charter>`) saves another from the run's own thread.
const AGENT: &str = r#"#!/bin/sh
cfg=""
while [ $# -gt 0 ]; do
  if [ "$1" = --mcp-config ]; then cfg="$2"; fi
  shift
done
# the MCP URL, read from the config (a file the hub wrote, F-009) when a tool is first called, as late as a slow agent reads it: a file gone by then is a test failure, never a guess
mcp_url() { c="$cfg"; [ -f "$c" ] && c=$(cat "$c"); printf %s "$c" | sed -nE 's/.*"backplane":\{"type":"http","url":"([^"]*)".*/\1/p'; }
sid="fake-$$"; n=0; url=""
# one call: the answer, or the reason there is none (curl's exit code and HTTP status) on its CURL line (#1287); an empty TOOL line is a failure, never taken as done
tool() { [ -n "$url" ] || url=$(mcp_url); o=$(curl -sS -w '\n@@%{http_code}' -X POST -H 'content-type: application/json' --data "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"$1\",\"arguments\":$2}}" "$url" 2>&1); rc=$?
  r=""; [ $rc = 0 ] && r=$(printf %s "$o" | sed '$d'); printf 'CURL %s rc=%s cfg=%s out=%s\n' "$1" "$rc" "$([ -f "$cfg" ] && echo file || echo gone)" "$(printf %s "$o" | tr '\n' ' ' | cut -c1-300)" >> @LOG@; printf 'TOOL %s %s\n' "$1" "$r" >> @LOG@; }
say() { printf '{"type":"assistant","message":{"id":"m%s-%s","role":"assistant","content":[{"type":"text","text":"%s"}],"usage":{"input_tokens":1,"output_tokens":1}},"session_id":"%s"}\n' "$$" "$n" "$1" "$sid"; }
while IFS= read -r line; do
  case "$line" in *'"type":"user"'*)
    n=$((n + 1)); printf 'TURN %s\n' "$line" >> @LOG@
    own=$(printf %s "$line" | sed 's/<chat>.*<\/chat>//') # the turn's own words: not its memory view (bots/recall)
    printf '{"type":"system","subtype":"init","session_id":"%s","cwd":"/tmp","tools":["Bash"],"model":"fake","permissionMode":"default"}\n' "$sid"
    case "$own" in
      *'<charter>'*) tool memory_save '{"key":"run-note","kind":"note","text":"the run saw the morning routine"}'; say "planned the day" ;;
      *zqwait*) while [ ! -f "@HOLD@" ]; do sleep 0.05; done; say "answered the person" ;;
      *'You were restarted'*) say "" ;;
      *zqlate*) while [ ! -f "@HOLD@" ]; do sleep 0.05; done; tool memory_save '{"key":"late","kind":"fact","text":"saved after another hub started"}'; say "saved late" ;;
      *zqhold*) tool thread_launch '{"project":"p1","prompt":"child work please"}'; while [ ! -f "@HOLD@" ]; do sleep 0.05; done; say "launched it" ;;
      *zqlaunch*) tool thread_launch '{"project":"p1","prompt":"child work please"}'; say "launched it" ;;
      *'Launched thread'*) say "heard the report" ;;
      *'child work please'*) while [ ! -f "@GATE@" ]; do sleep 0.05; done; say "child done" ;;
      *zqsave*) tool memory_save '{"key":"favourite-part","kind":"fact","text":"likes the 0603 footprint"}'; say "saved it" ;;
      *) say "hello" ;;
    esac
    printf '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"%s","modelUsage":{"fake":{"contextWindow":200000}}}\n' "$sid" ;;
  esac
done
"#;
async fn wait_for(hub: &Arc<Hub>, what: &str, f: impl Fn(&[Value]) -> bool) {
    let end = Instant::now() + Duration::from_secs(120); // a bound for a starved full-suite run, never a pause: the loop leaves as soon as the event is there
    while Instant::now() < end { if f(&log(hub)) { return } tokio::time::sleep(Duration::from_millis(50)).await }
    let timeline: Vec<String> = log(hub).iter().filter(|e| !matches!(e["$"].as_str(), Some("SettingSet" | "UsageSet" | "SessionSet"))).map(|e| format!("{} {} {} {}", e["$"].as_str().unwrap_or(""), e["thread"].as_str().or(e["id"].as_str()).unwrap_or(""), e["state"].as_str().or(e["role"].as_str()).unwrap_or(""), e["text"].as_str().unwrap_or("").chars().take(60).collect::<String>())).collect();
    panic!("{what} never came; the log in order:\n{}", timeline.join("\n"));
}
/// What the stand-in's `thread_launch` call answered (its `TOOL` line): the child exists only if the tool answered, so a test says what the tool said when no child came
fn launch_answer(out: &Path) -> String { tool_answer(out, "thread_launch") }
/// A tool's answer in the stand-in's log (its `TOOL` line), with what curl said (its `CURL` line: exit code, HTTP status, whether the MCP config file was still there) when it is no answer
fn tool_answer(out: &Path, tool: &str) -> String { let s = std::fs::read_to_string(out).unwrap_or_default(); let t = s.lines().find(|l| l.starts_with(&format!("TOOL {tool} "))).unwrap_or("no call was logged").to_string(); if t.contains("\"isError\":false") { t } else { format!("{t}\n{}", s.lines().filter(|l| l.starts_with(&format!("CURL {tool} "))).collect::<Vec<_>>().join("\n")) } }
fn said(l: &[Value], th: &str, text: &str) -> bool { l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == th && e["role"] == "assistant" && e["text"] == text) }
fn write_agent(d: &Path, out: &Path) { let p = d.join("claude"); crate::plat::tmp::exe(&p, AGENT.replace("@LOG@", &crate::plat::fs::script_path(out)).replace("@HOLD@", &crate::plat::fs::script_path(&out.with_file_name("hold"))).replace("@GATE@", &crate::plat::fs::script_path(&out.with_file_name("gate")))); }

#[tokio::test(flavor = "multi_thread")] async fn the_uberbot_answers_remembers_and_wakes_for_a_routine_with_a_stand_in_agent() {
    std::env::set_var("TZ", "Etc/UTC");
    let root = crate::plat::tmp::dir("uber-e2e");
    let (home, bin) = (root.join("home"), root.join("bin")); std::fs::create_dir_all(&home).unwrap(); std::fs::create_dir_all(&bin).unwrap();
    let out = root.join("agent.log"); write_agent(&bin, &out);
    std::fs::write(home.join("events.jsonl"), "{\"$\":\"SettingSet\",\"key\":\"machine.id\",\"value\":\"m1\",\"at\":1}\n").unwrap();
    let hub = Hub::start(Cfg { home, version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&bin)).await.unwrap();
    let bots = crate::bots::start(hub.clone(), ag.clone()).await;

    // the person makes Bub the uberbot
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; let bub = r["bot"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    wait_for(&hub, "the promotion", |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().any(|e| e["$"] == "WorktreeSet")).await;
    assert!(bots.uber_init(now_s()).await > 0, "the uberbot's first ops");
    let chat = log(&hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == bub.as_str()).unwrap()["thread"].as_str().unwrap().to_string();

    // the person's message is a turn in Bub's thread, and a tool call saves a memory
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"zqsave what I like","msg":"m1"})).await["ok"], true);
    wait_for(&hub, "Bub's reply", |l| said(l, &chat, "saved it")).await;
    wait_for(&hub, "the memory", |l| l.iter().any(|e| e["$"] == "MemorySaved" && e["bot"] == bub.as_str() && e["key"] == "favourite-part")).await;
    let agent = std::fs::read_to_string(&out).unwrap();
    assert!(agent.contains("TOOL memory_save") && agent.contains("\"isError\":false"), "the tool answered over MCP: {agent}");
    wait_for(&hub, "the turn's end", |l| l.iter().rev().find(|e| e["$"] == "TurnChanged" && e["thread"] == chat.as_str()).map_or(false, |e| e["state"] == "completed")).await;

    // the next turn starts with what was saved (a fact rides when the message's words pick it: mem_block)
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"which footprint again?","msg":"m2"})).await["ok"], true);
    wait_for(&hub, "the second reply", |l| said(l, &chat, "hello")).await;
    let agent = std::fs::read_to_string(&out).unwrap();
    let turn = agent.lines().filter(|l| l.starts_with("TURN ")).last().unwrap();
    assert!(turn.contains("which footprint again?") && turn.contains("likes the 0603 footprint"), "the memory rides the turn: {turn}");

    // a routine comes due: the tick fires it, it is filed, and a run of its own gets a turn with the tools of the bot; the person's chat stays out of it
    assert_eq!(rpc(&hub, "bots.routine", json!({"bot":bub,"routine":"ro1","name":"morning","schedule":"@hourly","prompt":"plan the day"})).await["ok"], true);
    let chat_lines = |hub: &Arc<Hub>| log(hub).iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str()).count();
    let before = chat_lines(&hub);
    assert_eq!(bots.tick_at(now_s() + 7200).await, 1, "the routine fired");
    wait_for(&hub, "the routine's run", |l| l.iter().any(|e| e["$"] == "RunSet" && e["bot"] == bub.as_str() && e["conv"] == "routine:ro1")).await;
    let run = log(&hub).iter().find(|e| e["$"] == "RunSet").unwrap()["thread"].as_str().unwrap().to_string();
    wait_for(&hub, "the run's reply", |l| said(l, &run, "planned the day")).await;
    wait_for(&hub, "the run's memory", |l| l.iter().any(|e| e["$"] == "MemorySaved" && e["bot"] == bub.as_str() && e["key"] == "run-note")).await;
    wait_for(&hub, "the run's end", |l| l.iter().any(|e| e["$"] == "TurnChanged" && e["thread"] == run.as_str() && e["state"] == "completed")).await;
    let agent = std::fs::read_to_string(&out).unwrap();
    assert!(agent.lines().any(|l| l.starts_with("TURN ") && l.contains("<charter>") && l.contains("plan the day")), "the brief carries the routine's prompt");
    assert_eq!(chat_lines(&hub), before, "nothing in the person's conversation");
    ag.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

/// #1239: a thread a bot launched ends its turn: the report wakes the bot (a turn of its own, with the report as its input), as a person's launcher is woken
#[tokio::test(flavor = "multi_thread")] async fn a_report_from_a_thread_a_bot_launched_wakes_the_bot_with_the_report_as_input() {
    let root = crate::plat::tmp::dir("bot-launch-e2e");
    let (home, bin, work) = (root.join("home"), root.join("bin"), root.join("work")); for d in [&home, &bin, &work] { std::fs::create_dir_all(d).unwrap(); }
    let out = root.join("agent.log"); write_agent(&bin, &out);
    std::fs::write(home.join("events.jsonl"), format!("{{\"$\":\"SettingSet\",\"key\":\"machine.id\",\"value\":\"m1\",\"at\":1}}\n{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"toy\",\"root\":{},\"at\":1}}\n", serde_json::to_string(&work.to_string_lossy()).unwrap())).unwrap();
    let hub = Hub::start(Cfg { home, version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&bin)).await.unwrap();
    let _bots = crate::bots::start(hub.clone(), ag.clone()).await;
    let r = rpc(&hub, "bots.create", json!({"name":"ada"})).await; let ada = r["bot"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    let chat = { let end = Instant::now() + Duration::from_secs(60); loop { if let Some(e) = log(&hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == ada.as_str() && e["thread"].as_str().map_or(false, |t| !t.is_empty())) { break e["thread"].as_str().unwrap().to_string() } assert!(Instant::now() < end, "the bot's thread"); tokio::time::sleep(Duration::from_millis(50)).await } };
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":ada,"text":"zqlaunch it","msg":"m1"})).await["ok"], true);
    // the bot's turn is over and its thread has settled (it idles) while the child works
    wait_for(&hub, "the bot's first turn", |l| said(l, &chat, "launched it") && l.iter().rev().find(|e| e["$"] == "TurnChanged" && e["thread"] == chat.as_str()).map_or(false, |e| e["state"] == "completed")).await;
    assert!(launch_answer(&out).contains("\"isError\":false"), "the bot's thread_launch: {}", launch_answer(&out));
    hub.commit(&json!({"$":"ThreadSettled","id":chat,"manual":false,"at":now_s()})).await.unwrap();
    std::fs::write(out.with_file_name("gate"), "go").unwrap(); // only now may the child finish: the report always meets a settled thread, whatever the load
    wait_for(&hub, "the report in the bot's thread", |l| l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["text"].as_str().map_or(false, |t| t.starts_with("[Backplane] Launched thread")))).await;
    wait_for(&hub, "the bot's turn on the report", |l| said(l, &chat, "heard the report")).await;
    let agent = std::fs::read_to_string(&out).unwrap();
    assert!(agent.lines().any(|l| l.starts_with("TURN ") && l.contains("Launched thread") && l.contains("completed")), "the report is the bot's input: {agent}");
    ag.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

/// #1246: the restart's wake waited for nobody. Thirty seconds after every start (a fresh install's first start too) it went into the uberbot's chat as a system
/// message; when the person had just asked something, it steered their turn (a Codex turn starts again with only the wake's text) and told the agent the turn was
/// private and to say nothing, so the person's question was never answered. The wake now waits for the turn in the chat to end, and only then has a turn of its own.
#[tokio::test(flavor = "multi_thread")] async fn the_restart_wake_waits_for_the_persons_turn_in_the_uberbots_chat() {
    let root = crate::plat::tmp::dir("uber-wake-idle");
    let (home, bin) = (root.join("home"), root.join("bin")); std::fs::create_dir_all(&home).unwrap(); std::fs::create_dir_all(&bin).unwrap();
    let out = root.join("agent.log"); write_agent(&bin, &out);
    std::fs::write(home.join("events.jsonl"), "{\"$\":\"SettingSet\",\"key\":\"machine.id\",\"value\":\"m1\",\"at\":1}\n").unwrap();
    let hub = Hub::start(Cfg { home, version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&bin)).await.unwrap();
    let bots = crate::bots::start(hub.clone(), ag.clone()).await;
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; let bub = r["bot"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    wait_for(&hub, "the promotion", |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().any(|e| e["$"] == "WorktreeSet")).await;
    assert!(bots.uber_init(now_s()).await > 0, "the uberbot's first ops");
    let chat = log(&hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == bub.as_str()).unwrap()["thread"].as_str().unwrap().to_string();
    let woke = |l: &[Value]| l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["role"] == "system" && e["text"].as_str().map_or(false, |t| t.starts_with("You were restarted")));

    // the person asks; their turn is still running when the wake comes
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"zqwait how do I start?","msg":"m1"})).await["ok"], true);
    wait_for(&hub, "the person's turn in the agent", |_| std::fs::read_to_string(&out).unwrap_or_default().contains("zqwait")).await;
    let b2 = bots.clone(); let wake = tokio::spawn(async move { b2.wake_uber_within("update", Duration::from_secs(60), Duration::from_millis(100)).await });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!woke(&log(&hub)), "the wake did not go into the person's running turn");
    assert!(!log(&hub).iter().any(|e| e["$"] == "ActivityLogged" && e["thread"] == chat.as_str() && e["kind"] == "steer"), "nothing steered the person's turn");
    assert!(!wake.is_finished(), "the wake waits");

    // the person's turn ends with its answer, and then the wake has its own turn
    std::fs::write(out.with_file_name("hold"), "go").unwrap();
    wait_for(&hub, "the answer to the person", |l| said(l, &chat, "answered the person")).await;
    assert_eq!(tokio::time::timeout(Duration::from_secs(60), wake).await.expect("the wake goes once the chat is idle").unwrap(), Ok(true));
    let l = log(&hub);
    let at = |f: &dyn Fn(&Value) -> bool| l.iter().position(|e| f(e)).unwrap();
    let answer = at(&|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["text"] == "answered the person");
    let wake_msg = at(&|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["role"] == "system" && e["text"].as_str().map_or(false, |t| t.starts_with("You were restarted")));
    assert!(answer < wake_msg, "the person was answered before the wake was posted");
    let turns = std::fs::read_to_string(&out).unwrap();
    let person_turn = turns.lines().find(|l| l.starts_with("TURN ") && l.contains("zqwait")).unwrap();
    assert!(!person_turn.contains("You were restarted"), "the person's turn never carried the wake: {person_turn}");
    ag.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

/// #1287: a hub that starts while another hub's agent is running (two hubs of one process: the test binary) leaves that agent's run files alone. The files are
/// its `--mcp-config` (the MCP URL and key) and its `--settings`. Both hubs' agents had no home of their own (`start_with`), so both wrote to `./secrets/run`, and
/// the second hub's start emptied it ("removed 1 run file(s) a previous hub left behind"): the running agent found no MCP config, and every tool call it made
/// reached nothing (an empty answer the stand-in once took as done). The agent here reads its config only after the second hub has started.
#[tokio::test(flavor = "multi_thread")] async fn a_hub_that_starts_leaves_another_hubs_running_agent_its_mcp_config() {
    let root = crate::plat::tmp::dir("bot-runfile");
    let (home, bin, work, home2) = (root.join("home"), root.join("bin"), root.join("work"), root.join("home2")); for d in [&home, &bin, &work, &home2] { std::fs::create_dir_all(d).unwrap(); }
    let out = root.join("agent.log"); write_agent(&bin, &out);
    std::fs::write(home.join("events.jsonl"), format!("{{\"$\":\"SettingSet\",\"key\":\"machine.id\",\"value\":\"m1\",\"at\":1}}\n{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"toy\",\"root\":{},\"at\":1}}\n", serde_json::to_string(&work.to_string_lossy()).unwrap())).unwrap();
    let hub = Hub::start(Cfg { home, version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&bin)).await.unwrap();
    let _bots = crate::bots::start(hub.clone(), ag.clone()).await;
    let r = rpc(&hub, "bots.create", json!({"name":"ada"})).await; let ada = r["bot"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    let chat = { let end = Instant::now() + Duration::from_secs(60); loop { if let Some(e) = log(&hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == ada.as_str() && e["thread"].as_str().map_or(false, |t| !t.is_empty())) { break e["thread"].as_str().unwrap().to_string() } assert!(Instant::now() < end, "the bot's thread"); tokio::time::sleep(Duration::from_millis(50)).await } };
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":ada,"text":"zqlate it","msg":"m1"})).await["ok"], true);
    // the agent is running (its turn has come) and has not read its MCP config yet
    wait_for(&hub, "the agent's turn", |_| std::fs::read_to_string(&out).unwrap_or_default().contains("TURN ")).await;
    // another hub starts in this process, as another test's does
    std::fs::write(home2.join("events.jsonl"), "{\"$\":\"SettingSet\",\"key\":\"machine.id\",\"value\":\"m2\",\"at\":1}\n").unwrap();
    let hub2 = Hub::start(Cfg { home: home2, version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag2 = Agents::start_with(hub2.clone(), Cli::standin(&bin)).await.unwrap();
    std::fs::write(out.with_file_name("hold"), "go").unwrap(); // only now does the agent read its config and call its tool
    wait_for(&hub, "the agent's reply", |l| said(l, &chat, "saved late")).await;
    assert!(tool_answer(&out, "memory_save").contains("\"isError\":false"), "the agent's tool call reached its hub: {}", tool_answer(&out, "memory_save"));
    wait_for(&hub, "the memory", |l| l.iter().any(|e| e["$"] == "MemorySaved" && e["key"] == "late")).await;
    ag2.shutdown(); ag.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

/// A routine that ran when the hub ended before its bot had the words: the next start gives them to the bot, once; a bot deleted meanwhile gets nothing.
#[tokio::test(flavor = "multi_thread")] async fn a_routine_cut_before_its_bot_had_the_words_is_delivered_once_at_the_next_start() {
    std::env::set_var("TZ", "Etc/UTC"); let past = 1_000_000u64;
    let root = crate::plat::tmp::dir("routine-cut"); let bin = root.join("bin"); std::fs::create_dir_all(&bin).unwrap(); let out = root.join("agent.log"); write_agent(&bin, &out);
    let hub_at = |name: &str, log: String| { let home = root.join(name); async move { std::fs::create_dir_all(&home).unwrap(); std::fs::write(home.join("events.jsonl"), log).unwrap();
        Hub::start(Cfg { home, version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap() } };
    let text = |l: &[Value]| l.iter().map(|e| format!("{e}\n")).collect::<String>();
    // the first hub: the routine fires, and the bot has nothing of it when the hub ends (its inbox never answers)
    let hub = hub_at("a", String::new()).await; let slow = Arc::new(SlowInbox::default()); let bots = Bots::start_with(hub.clone(), Arc::new(slow.clone())).await; let ada = bot(&hub, "ada").await;
    for e in [json!({"$":"RoutineSet","id":"r1","bot":ada,"name":"once","cron":"","prompt":"water the plants","on":true,"at":past}), json!({"$":"RoutinePlan","id":"r1","once":past + 10,"tz":"person","kind":"","at":past})] { hub.commit(&e).await.unwrap(); }
    let tick = tokio::spawn(async move { bots.tick_at(past + 20).await }); slow.asked.notified().await; tick.abort(); let cut = log(&hub);
    let th = cut.iter().find(|e| e["$"] == "BotSet").unwrap()["thread"].as_str().unwrap().to_string();
    let posts = |l: &[Value]| l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == th.as_str() && e["text"].as_str().unwrap_or("").contains("water the plants")).count();
    let owed = |l: &[Value]| l.iter().rev().find(|e| e["$"] == "SettingSet" && e["key"].as_str().unwrap_or("").starts_with("words.")).map_or(false, |e| e["value"] != "");
    assert!(cut.iter().any(|e| e["$"] == "RoutineDone")); assert!(posts(&cut) == 0 && owed(&cut), "it ran, and its words are owed");
    // the next start, and one more
    let mut l = cut.clone();
    for name in ["b", "c"] {
        let hub = hub_at(name, text(&l)).await; let ag = Agents::start_with(hub.clone(), Cli::standin(&bin)).await.unwrap(); let bots = crate::bots::start(hub.clone(), ag.clone()).await;
        wait_for(&hub, "the bot's answer", |l| said(l, &th, "hello") && !owed(l)).await; tokio::time::sleep(Duration::from_secs(1)).await; assert_eq!(bots.tick_at(past + 40).await, 0, "it ran already");
        l = log(&hub); assert_eq!(posts(&l), 1, "{name}: once: {l:?}"); assert!(l.iter().any(|e| e["$"] == "MessageFrom" && e["thread"] == th.as_str() && e["kind"] == "routine"), "it says what it came from"); ag.shutdown();
    }
    // deleted before that start: nothing is delivered, and nothing stays owed
    let mut l = cut.clone(); l.push(json!({"$":"BotDeleted","id":ada,"at":past + 30})); l.push(json!({"$":"ThreadDeleted","id":th,"at":past + 30}));
    let hub = hub_at("d", text(&l)).await; let ag = Agents::start_with(hub.clone(), Cli::standin(&bin)).await.unwrap(); let _bots = crate::bots::start(hub.clone(), ag.clone()).await;
    wait_for(&hub, "the words are given up", |l| !owed(l)).await; tokio::time::sleep(Duration::from_secs(1)).await; assert_eq!(posts(&log(&hub)), 0); ag.shutdown();
}
