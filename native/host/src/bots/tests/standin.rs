//! The uberbot end to end on a temp home: the real hub, agents and bots (`bots::start`, as main.rs does) with a stand-in `claude` that reaches its tools over the MCP URL it was started with.
//! The person's message gives Bub a turn, a tool call saves a memory, the next turn starts with that memory, and a routine that comes due gives its run a turn of its own.
use super::*;
use crate::agents::{proc::Cli, Agents};
use std::{path::Path, time::{Duration, Instant}};

/// `@LOG@`: a file; each turn's input and each tool answer go there. A message with `zqsave` saves a memory, a run's brief (`<charter>`) saves another from the run's own thread.
const AGENT: &str = r#"#!/bin/sh
cfg=""; args=$(printf '%s ' "$@" | tr '\n' ' '); prompt=""
while [ $# -gt 0 ]; do
  if [ "$1" = --mcp-config ]; then cfg="$2"; fi
  if [ "$1" = --append-system-prompt-file ]; then prompt=$(tr '\n' ' ' < "$2"); fi
  shift
done
printf 'ARGS %s PROMPT %s\n' "$args" "$prompt" >> @LOG@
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
    own=$(printf %s "$line" | sed 's/<chat>.*<\/chat>//; s/<open_loops>.*<\/open_loops>//') # the turn's own words: not its memory view (bots/recall), nor what it owes (mail/loops)
    printf '{"type":"system","subtype":"init","session_id":"%s","cwd":"/tmp","tools":["Bash"],"model":"fake","permissionMode":"default"}\n' "$sid"
    case "$own" in
      *'close the loop]'*zqmute*) say "" ;;
      *'close the loop]'*) t=$(printf %s "$own" | sed -nE 's/.*- thread: ([^ \\]+).*/\1/p'); tool close_loop "{\"thread\":\"$t\",\"outcome\":\"done\",\"text\":\"It is settled.\"}"; say "told them" ;;
      *zqquiet*) tool thread_launch '{"title":"Quiet work","prompt":"child work please","report":false}'; say "quietly" ;;
      *zqrundelegate*) tool delegate_task '{"prompt":"child work please"}'; say "delegated" ;;
      *'<charter>'*) tool memory_save '{"key":"run-note","kind":"note","text":"the run saw the morning routine"}'; say "planned the day" ;;
      *zqwait*) while [ ! -f "@HOLD@" ]; do sleep 0.05; done; say "answered the person" ;;
      *'You were restarted'*) say "" ;;
      *zqlate*) while [ ! -f "@HOLD@" ]; do sleep 0.05; done; tool memory_save '{"key":"late","kind":"fact","text":"saved after another hub started"}'; say "saved late" ;;
      *zqhold*) tool thread_launch '{"project":"p1","prompt":"child work please"}'; while [ ! -f "@HOLD@" ]; do sleep 0.05; done; say "launched it" ;;
      *zqlead*) tool thread_launch '{"title":"Plan the trip","prompt":"zqnest please"}'; say "on its way" ;;
      *zqnest*) tool thread_launch '{"title":"Three stays in Lisbon","prompt":"child work please"}'; say "handed on" ;;
      *zqown*) tool thread_launch '{"title":"Three stays in Lisbon","prompt":"child work please"}'; say "on its way" ;;
      *zqheavy*) tool work_run '{"command":"sleep 600"}'; tool memory_recall '{"query":"anything"}'; say "handed over" ;;
      *zqdelegate*) tool delegate_task '{"prompt":"child work please"}'; say "delegated" ;;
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

/// A person's hub with the uberbot Bub and a stand-in `claude`: what the tests of a bot's own threads start with (docs/BOT-THREADS.md).
async fn with_bub(name: &str) -> (crate::plat::tmp::TempDir, std::path::PathBuf, Arc<Hub>, Arc<Agents>, Arc<Bots>, String, String) {
    let root = crate::plat::tmp::dir(name);
    let (home, bin) = (root.join("home"), root.join("bin")); std::fs::create_dir_all(&home).unwrap(); std::fs::create_dir_all(&bin).unwrap();
    let out = root.join("agent.log"); write_agent(&bin, &out);
    std::fs::write(home.join("events.jsonl"), "{\"$\":\"SettingSet\",\"key\":\"machine.id\",\"value\":\"m1\",\"at\":1}\n").unwrap();
    let (hub, ag, bots) = start_at(&root, "home").await;
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; let bub = r["bot"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
    wait_for(&hub, "the promotion", |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().any(|e| e["$"] == "WorktreeSet")).await;
    let chat = log(&hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == bub.as_str()).unwrap()["thread"].as_str().unwrap().to_string();
    (root, out, hub, ag, bots, bub, chat)
}
async fn start_at(root: &Path, home: &str) -> (Arc<Hub>, Arc<Agents>, Arc<Bots>) {
    let hub = Hub::start(Cfg { home: root.join(home), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&root.join("bin"))).await.unwrap();
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone()) as Arc<dyn crate::commands::seam::Seam>)); // archive and delete, as the lists call them
    let bots = crate::bots::start(hub.clone(), ag.clone()).await;
    (hub, ag, bots)
}
/// The hub's own state, folded as main.rs has it: what `bots.list` lists a bot's threads from.
async fn state_of(hub: &Arc<Hub>) -> Arc<crate::statehost::Policies> {
    let pol = crate::statehost::start_unshared(hub.clone()); let end = Instant::now() + Duration::from_secs(60);
    while !pol.booted() { assert!(Instant::now() < end, "the state never folded"); tokio::time::sleep(Duration::from_millis(10)).await }
    pol
}
/// The `work` of `bot`'s row in `bots.list`, once `f` holds of it (the state folds an event a moment after the log has it).
async fn work_of(hub: &Arc<Hub>, bot: &str, f: impl Fn(&Value) -> bool) -> Value {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let d = crate::bots::api::directory(hub).await;
        let w = d["bots"].as_array().unwrap().iter().find(|b| b["id"] == bot).unwrap()["work"].clone();
        if f(&w) { return w } assert!(Instant::now() < end, "{w}"); tokio::time::sleep(Duration::from_millis(20)).await
    }
}
/// The bot's repository leaves this folder of a thread of its own alone: the line in it (own.rs `THREADS`) fits the id a real launch gave.
fn left_alone(folder: &str) {
    let d = Path::new(folder); let rel = format!("threads/{}/", d.file_name().unwrap().to_string_lossy());
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "git").args(["check-ignore", "-q", &rel]).current_dir(d.parent().unwrap().parent().unwrap()).output().unwrap(); assert!(o.status.success(), "{rel} is not left alone");
}
fn child_of(l: &[Value], bot: &str) -> Option<Value> { l.iter().find(|e| e["$"] == "ThreadCreated" && e["project"] == format!("bot:{bot}")).cloned() }
fn ended(l: &[Value], th: &str) -> bool { l.iter().rev().find(|e| e["$"] == "TurnChanged" && e["thread"] == th).is_some_and(|e| e["state"] == "completed") }

/// The whole of a bot's own thread: launched with no project, in a folder of the bot's, with a worker's tools, its end told to its bot, the same after a restart, gone with its delete.
#[tokio::test(flavor = "multi_thread")] async fn a_bots_thread_needs_no_project_and_is_the_bots_through_a_restart() {
    let (root, out, hub, ag, _bots, bub, chat) = with_bub("bot-own-e2e").await;
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"zqown find me a stay","msg":"m1"})).await["ok"], true);
    wait_for(&hub, "Bub's answer", |l| said(l, &chat, "on its way") && ended(l, &chat)).await;
    let answer = launch_answer(&out); assert!(answer.contains("\"isError\":false") && answer.contains("backplane://thread/"), "{answer}");
    let made = child_of(&log(&hub), &bub).unwrap_or_else(|| panic!("no thread of Bub's own: {answer}")); let child = made["id"].as_str().unwrap().to_string();
    let folder = made["worktree"].as_str().unwrap().to_string();
    assert!(Path::new(&folder).ends_with(Path::new(&bub).join("threads").join(&child)) && Path::new(&folder).is_dir(), "{folder}");
    left_alone(&folder);
    assert_eq!(made["title"], "Three stays in Lisbon");
    // the person's chat was free while it worked: Bub's turn is over, the child's is not
    assert!(!ended(&log(&hub), &child), "the chat did not wait for it");
    // its worker has every tool, and is told whose it is; Bub's own process started without the long ones
    // (the launch answers before the worker's process is up)
    let mut agent = String::new();
    for _ in 0..600 { agent = std::fs::read_to_string(&out).unwrap(); if agent.lines().any(|l| l.starts_with("ARGS ") && l.contains("You work for")) { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    let args: Vec<&str> = agent.lines().filter(|l| l.starts_with("ARGS ")).collect();
    let (boss, worker) = (args.iter().find(|a| a.contains("You coordinate")).unwrap_or_else(|| panic!("{args:?}")), args.iter().find(|a| a.contains("You work for")).unwrap_or_else(|| panic!("{args:?}")));
    let denied = |a: &str| a.split("--disallowedTools").nth(1).unwrap_or("").split(" --").next().unwrap_or("").to_string();
    for t in ["Bash", "Write", "Edit", "WebSearch", "WebFetch"] { assert!(denied(boss).contains(t), "the coordinator has no {t}: {}", denied(boss)); assert!(!denied(worker).contains(t), "the worker has {t}: {}", denied(worker)) }
    // both lists show it: the desktop's rows and the phones' and web's are made by the same code
    let pol = state_of(&hub).await; let first = |w: &Value| w["rows"][0]["id"] == child.as_str();
    work_of(&hub, &bub, |w| first(w) && w["running"] == 1).await;
    // a restart in the middle: the same thread, the same owner, and it carries on
    // (from the log as the first hub left it, in a home of its own: that hub is still in this process, and two on one log would each write theirs)
    let cut = log(&hub).iter().map(|e| format!("{e}\n")).collect::<String>(); ag.shutdown(); drop((hub, ag, _bots, pol));
    std::fs::create_dir_all(root.join("next")).unwrap(); std::fs::write(root.join("next/events.jsonl"), cut).unwrap(); std::fs::write(out.with_file_name("gate"), "go").unwrap();
    let (hub, ag, _bots) = start_at(&root, "next").await;
    assert!(log(&hub).iter().any(|e| e["$"] == "TurnChanged" && e["thread"] == child.as_str() && e["state"] == "interrupted"), "the cut turn is marked");
    let _pol = state_of(&hub).await; work_of(&hub, &bub, first).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":child,"text":"child work please","msg":"m9"})).await["ok"], true, "the person answers in it");
    wait_for(&hub, "the worker's end", |l| said(l, &child, "child done") && ended(l, &child)).await;
    // its end is Bub's news
    wait_for(&hub, "the report to Bub", |l| l.iter().any(|e| e["$"].as_str().is_some_and(|k| k.starts_with("Mail")) && e.to_string().contains(&child)) || l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["text"].as_str().is_some_and(|t| t.contains(&child)))).await;
    // archived it leaves the list, deleted it is gone
    assert_eq!(rpc(&hub, "thread.archive", json!({"thread":child,"archived":true})).await["ok"], true);
    work_of(&hub, &bub, Value::is_null).await;
    // brought back it is listed again, not left settled
    assert_eq!(rpc(&hub, "thread.unarchive", json!({"thread":child})).await["ok"], true);
    work_of(&hub, &bub, first).await;
    assert_eq!(rpc(&hub, "thread.delete", json!({"thread":child})).await["ok"], true);
    assert!(log(&hub).iter().any(|e| e["$"] == "ThreadDeleted" && e["id"] == child.as_str()));
    ag.shutdown(); let _ = std::fs::remove_dir_all(&root);
}

/// The harness, not the prompt: a coordinator's long call is refused with the one launch that does it, its quick calls go through, and a worker bot does the work itself.
#[tokio::test(flavor = "multi_thread")] async fn a_coordinators_long_call_is_answered_with_the_launch_and_a_worker_bots_is_run() {
    let (root, out, hub, ag, _bots, bub, chat) = with_bub("bot-heavy-e2e").await;
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"zqheavy please","msg":"m1"})).await["ok"], true);
    wait_for(&hub, "Bub's answer", |l| said(l, &chat, "handed over")).await;
    let long = tool_answer(&out, "work_run"); assert!(long.contains("coordinator_delegates") && long.contains("thread_launch") && long.contains("zqheavy please"), "the refusal carries the launch with the person's words: {long}");
    let quick = tool_answer(&out, "memory_recall"); assert!(quick.contains("\"isError\":false"), "{quick}");
    assert!(ag.mcp.get().unwrap().list_tools(&ag, &chat).await.iter().all(|t| crate::bots::own::heavy(t["name"].as_str().unwrap()).is_none()), "what it does not run is not offered");
    // a permission prompt is no way round it: the tool it asks for is what counts
    for t in ["Bash", "WebFetch", "mcp__backplane__work_run", "mcp__pcbparts__jlc_search"] { assert!(ag.coordinator_refusal(&chat, t).await.is_some(), "{t}") }
    let shown = |hub: Arc<Hub>, bub: String| async move { let row = crate::bots::api::directory(&hub).await["bots"].as_array().unwrap().iter().find(|b| b["id"] == bub.as_str()).unwrap()["mode"].clone();
        (row, crate::bots::bot_page_from(&hub, &bub, "settings", 1000, 0).await.unwrap()["mode"].clone()) };
    assert_eq!(shown(hub.clone(), bub.clone()).await, (json!("coordinator"), json!("coordinator")));
    // the person makes it a worker: the same call runs
    assert_eq!(rpc(&hub, "bots.edit", json!({"bot":bub,"mode":"worker"})).await["ok"], true);
    assert!(!ag.world().await.coordinates(&chat)); assert!(ag.coordinator_refusal(&chat, "work_run").await.is_none());
    // every place that says how it works says so, its next prompt too, and after a restart
    assert_eq!(shown(hub.clone(), bub.clone()).await, (json!("worker"), json!("worker")));
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"plain words","msg":"m1b"})).await["ok"], true);
    wait_for(&hub, "the worker's answer", |l| said(l, &chat, "hello") && ended(l, &chat)).await;
    let starts = std::fs::read_to_string(&out).unwrap(); let last = starts.lines().filter(|l| l.starts_with("ARGS ")).last().unwrap();
    assert!(!last.contains("You coordinate") && !last.contains("--disallowedTools Agent,Task,Bash"), "it was started again as a worker: {last}");
    let kept = log(&hub).iter().map(|e| format!("{e}\n")).collect::<String>(); std::fs::create_dir_all(root.join("next")).unwrap(); std::fs::write(root.join("next/events.jsonl"), kept).unwrap();
    { let (hub2, ag2, _b2) = start_at(&root, "next").await; assert_eq!(shown(hub2.clone(), bub.clone()).await, (json!("worker"), json!("worker"))); assert!(!ag2.world().await.coordinates(&chat)); ag2.shutdown(); }
    assert_eq!(rpc(&hub, "bots.edit", json!({"bot":bub,"mode":"sometimes"})).await["ok"], false);
    // any other bot is a worker until the person says otherwise
    let ada = rpc(&hub, "bots.create", json!({"name":"ada"})).await["bot"].as_str().unwrap().to_string();
    wait_for(&hub, "Ada's chat", |l| l.iter().any(|e| e["$"] == "BotSet" && e["id"] == ada.as_str() && e["thread"].as_str().is_some_and(|t| !t.is_empty()))).await;
    let hers = log(&hub).iter().rev().find(|e| e["$"] == "BotSet" && e["id"] == ada.as_str()).unwrap()["thread"].as_str().unwrap().to_string();
    assert!(!ag.world().await.coordinates(&hers));
    // and her delegate_task needs no project either: the child is hers, and goes with her
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":ada,"text":"zqdelegate it","msg":"m2"})).await["ok"], true);
    wait_for(&hub, "Ada's own thread", |l| child_of(l, &ada).is_some()).await;
    let child = child_of(&log(&hub), &ada).unwrap()["id"].as_str().unwrap().to_string();
    assert_eq!(rpc(&hub, "bots.delete", json!({"bot":ada})).await["ok"], true);
    wait_for(&hub, "her thread's end", |l| l.iter().any(|e| e["$"] == "ThreadDeleted" && e["id"] == child.as_str())).await;
    ag.shutdown(); let _ = std::fs::remove_dir_all(&root);
}

/// The person's own MCP servers answer a coordinator's chat three times a turn: the fourth call gets the launch, a new turn starts at none, a worker has no limit.
#[tokio::test(flavor = "multi_thread")] async fn a_coordinators_look_ups_are_counted_by_the_turn() {
    let (root, out, hub, ag, _bots, bub, chat) = with_bub("bot-lookups-e2e").await; let hold = out.with_file_name("hold");
    for (i, text) in ["zqwait for one", "zqwait for two"].into_iter().enumerate() {
        let _ = std::fs::remove_file(&hold); tokio::time::sleep(Duration::from_millis(1100)).await; // a turn is known by the second it began
        assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":text,"msg":format!("m{i}")})).await["ok"], true);
        wait_for(&hub, "the turn", |l| l.iter().filter(|e| e["$"] == "TurnChanged" && e["thread"] == chat.as_str() && e["state"] == "running").count() > i && !ended(l, &chat)).await;
        for n in 0..crate::bots::own::LOOKUPS { assert_eq!(ag.coordinator_lookup(&chat, "search").await, None, "turn {i}, look-up {n}") }
        for _ in 0..2 { let no = ag.coordinator_lookup(&chat, "search").await.expect("past the limit"); assert!(no.contains("thread_launch") && no.contains(text), "the launch carries the person's words: {no}") }
        std::fs::write(&hold, "go").unwrap(); wait_for(&hub, "the turn's end", |l| ended(l, &chat)).await;
    }
    assert_eq!(rpc(&hub, "bots.edit", json!({"bot":bub,"mode":"worker"})).await["ok"], true);
    for _ in 0..9 { assert_eq!(ag.coordinator_lookup(&chat, "search").await, None) }
    ag.shutdown(); let _ = std::fs::remove_dir_all(&root);
}

/// A bot's worker that starts a worker: both are the bot's, the report goes to the one that started it, and that one may read it.
#[tokio::test(flavor = "multi_thread")] async fn a_bots_worker_hears_from_the_worker_it_launched() {
    let (root, out, hub, ag, _bots, bub, chat) = with_bub("bot-nest-e2e").await;
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"zqlead the trip","msg":"m1"})).await["ok"], true);
    let named = |l: &[Value], title: &str| l.iter().find(|e| e["$"] == "ThreadCreated" && e["title"] == title).cloned();
    wait_for(&hub, "both workers", |l| named(l, "Three stays in Lisbon").is_some() && named(l, "Plan the trip").is_some_and(|t| ended(l, t["id"].as_str().unwrap()))).await;
    let l = log(&hub); let (lead, kid) = (named(&l, "Plan the trip").unwrap(), named(&l, "Three stays in Lisbon").unwrap());
    let (lead_id, kid_id) = (lead["id"].as_str().unwrap().to_string(), kid["id"].as_str().unwrap().to_string());
    for t in [&lead, &kid] { assert_eq!(t["project"], format!("bot:{bub}"), "{t}") }
    let by = |th: &str| l.iter().find(|e| e["$"] == "ThreadLaunched" && e["id"] == th).unwrap()["by"].as_str().unwrap().to_string();
    assert_eq!((by(&lead_id), by(&kid_id)), (chat.clone(), lead_id.clone()));
    assert!(ag.same_project(&lead_id, &kid_id).await, "it may read and answer the thread it started");
    std::fs::write(out.with_file_name("gate"), "go").unwrap();
    wait_for(&hub, "the report to the worker", |l| l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == lead_id.as_str() && e["role"] == "user" && e["text"].as_str().is_some_and(|t| t.contains(&kid_id) && t.contains("child done")))).await;
    wait_for(&hub, "its answer", |l| said(l, &lead_id, "heard the report")).await;
    ag.shutdown(); let _ = std::fs::remove_dir_all(&root);
}

/// A routine's run is the bot's as its chat is: what it delegates without a project is the bot's own thread, not one nobody lists.
#[tokio::test(flavor = "multi_thread")] async fn what_a_bots_run_delegates_is_the_bots() {
    let (root, _out, hub, ag, bots, bub, _chat) = with_bub("bot-run-delegates-e2e").await;
    assert_eq!(rpc(&hub, "bots.routine", json!({"bot":bub,"routine":"ro1","name":"morning","schedule":"@hourly","prompt":"zqrundelegate it"})).await["ok"], true);
    assert_eq!(bots.tick_at(now_s() + 7200).await, 1, "the routine fired");
    wait_for(&hub, "the run's child", |l| l.iter().any(|e| e["$"] == "TaskDelegated")).await;
    let l = log(&hub); let task = l.iter().find(|e| e["$"] == "TaskDelegated").unwrap(); let child = child_of(&l, &bub).unwrap_or_else(|| panic!("{task}"));
    assert!(child["id"] == task["child"] && Path::new(child["worktree"].as_str().unwrap()).ends_with(Path::new(&bub).join("threads").join(child["id"].as_str().unwrap())), "{child}");
    left_alone(child["worktree"].as_str().unwrap());
    assert!(l.iter().any(|e| e["$"] == "RunSet" && e["thread"] == task["parent"]), "a run started it: {task}");
    ag.shutdown(); let _ = std::fs::remove_dir_all(&root);
}

/// Closed loops (docs/CLOSED-LOOPS.md) the whole way: the launch opens one, the thread's own threads and a quiet launch do not, the back office closes it with its
/// tool, a back office that says nothing leaves it to the hub, and a restart repeats nothing.
#[tokio::test(flavor = "multi_thread")] async fn the_person_is_told_once_how_each_thread_they_asked_for_ended() {
    use crate::{bots::mail::{loops::{parse, REST}, LOOP_OPEN as PREFIX}, present::replyref};
    let (root, out, hub, ag, bots, bub, chat) = with_bub("bot-loop-e2e").await;
    tokio::time::sleep(Duration::from_millis(1100)).await; // the chat's id and a launched thread's are each a second and a count: of one second they can be the same
    let open = |l: &[Value]| -> Vec<(String, String)> { let mut m = std::collections::BTreeMap::new(); for e in l.iter().filter(|e| e["$"] == "SettingSet") { if let Some(t) = e["key"].as_str().unwrap().strip_prefix(PREFIX) { m.insert(t.to_string(), e["value"].as_str().unwrap().to_string()); } } m.into_iter().filter_map(|(t, v)| Some((t, parse(&v)?.origin))).collect() };
    let told = |l: &[Value]| -> Vec<(String, Vec<String>)> { l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str()).filter_map(|e| { let k = replyref::key(&chat, e["msg"].as_str().unwrap()); let v = l.iter().rev().find(|s| s["$"] == "SettingSet" && s["key"] == k.as_str())?; Some((e["text"].as_str().unwrap().to_string(), replyref::parse(v["value"].as_str().unwrap()).into_iter().map(|r| r.id).collect())) }).collect() };
    let named = |l: &[Value], title: &str| l.iter().find(|e| e["$"] == "ThreadCreated" && e["title"] == title).map(|e| e["id"].as_str().unwrap().to_string());
    // one message: a thread, which starts one of its own
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"zqlead the trip","msg":"m1"})).await["ok"], true);
    wait_for(&hub, "both workers", |l| named(l, "Three stays in Lisbon").is_some() && ended(l, &chat)).await; let lead = named(&log(&hub), "Plan the trip").unwrap();
    assert_eq!(open(&log(&hub)), [(lead.clone(), "m1".to_string())], "the thread started for the person, and not its child");
    assert!(log(&hub).iter().position(|e| e["$"] == "SettingSet" && e["key"] == format!("{PREFIX}{lead}")).unwrap() < log(&hub).iter().position(|e| e["$"] == "TurnChanged" && e["thread"] == lead.as_str()).unwrap(), "from before its first turn");
    // another message, whose launch is not to be reported
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"zqquiet please","msg":"m2"})).await["ok"], true);
    wait_for(&hub, "the quiet launch", |l| named(l, "Quiet work").is_some() && said(l, &chat, "quietly") && ended(l, &chat)).await; assert_eq!(open(&log(&hub)).len(), 1);
    // and a delegated task, whose back office will say nothing
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":bub,"text":"zqdelegate zqmute it","msg":"m3"})).await["ok"], true);
    wait_for(&hub, "the delegated task", |l| said(l, &chat, "delegated") && ended(l, &chat)).await; let l = log(&hub); let task = l.iter().find(|e| e["$"] == "TaskDelegated").unwrap()["child"].as_str().unwrap().to_string();
    assert!(open(&l).contains(&(task.clone(), "m3".into())) && open(&l).len() == 2, "{:?}", open(&l)); assert!(told(&l).is_empty(), "nothing has ended");
    std::fs::write(out.with_file_name("gate"), "go").unwrap();
    wait_for(&hub, "the ends", |l| said(l, &lead, "heard the report") && ended(l, &lead) && ended(l, &task)).await; bots.idle().await;
    // the back office is asked about each, and its turns end before the clock goes on: one that says nothing for STALL is given up on
    let lanes = |l: &[Value]| -> Vec<String> { l.iter().filter(|e| e["$"] == "RunSet" && e["mail"].as_str().is_some_and(|m| m.starts_with("loop:"))).map(|e| e["thread"].as_str().unwrap().to_string()).collect::<std::collections::BTreeSet<_>>().into_iter().collect() };
    bots.loops_tick_at(now_s() + REST + 1).await; bots.idle().await;
    wait_for(&hub, "the back office", |l| { let x = lanes(l); x.len() == 2 && x.iter().all(|t| ended(l, t)) }).await; bots.idle().await;
    for i in 0..40 { bots.loops_tick_at(now_s() + REST + 1 + i * 400).await; bots.idle().await; if told(&log(&hub)).len() == 2 { break } tokio::time::sleep(Duration::from_millis(500)).await }
    let l = log(&hub); let t = told(&l); assert_eq!(t.len(), 2, "{t:?} {}", tool_answer(&out, "close_loop"));
    assert!(t.contains(&("It is settled.".to_string(), vec!["m1".to_string()])), "{t:?}"); let plain = t.iter().find(|x| x.1 == ["m3"]).unwrap(); assert!(plain.0.contains("child done"), "the hub's own words: {plain:?}");
    assert!(open(&l).is_empty()); assert!(!std::fs::read_to_string(&out).unwrap().contains("Quiet work\\n  link"), "nobody is asked about the quiet one");
    // the next start, and time
    let cut = l.iter().map(|e| format!("{e}\n")).collect::<String>(); ag.shutdown(); drop((hub, ag, bots));
    std::fs::create_dir_all(root.join("next")).unwrap(); std::fs::write(root.join("next/events.jsonl"), cut).unwrap();
    let (hub, ag, bots) = start_at(&root, "next").await;
    // (a start follows nothing that was there before it: the line gives `idle` its end)
    hub.commit(&json!({"$":"SettingSet","key":"test.started","value":"2","at":now_s()})).await.unwrap(); for d in [60, 4000, 90000] { bots.loops_tick_at(now_s() + d).await; bots.done_tick_at(now_s() + d).await; bots.idle().await }
    assert_eq!(told(&log(&hub)).len(), 2); ag.shutdown(); let _ = std::fs::remove_dir_all(&root);
}
