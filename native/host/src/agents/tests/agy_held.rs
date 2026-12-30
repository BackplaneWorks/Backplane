//! The steps agy holds back while a command runs in the background (providers/agy_live.rs), through the hub: a stand-in `agy` that keeps its own file as the real one does.
use super::*;

/// Message n's steps are n00 on: a command in the background (n02), then n04 and n06, which only the file has until `go.<n>` is there; then stdout says them, and n08.
const AGY: &str = r#"#!/bin/sh
D=$(dirname "$0"); L="$D/.gemini/antigravity-cli/brain/conv-1/.system_generated/logs"; mkdir -p "$L"; T="$L/transcript.jsonl"
file() { printf '{"step_index":%s,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"text","tool_calls":[{"name":"run_command","args":{"CommandLine":"\\"%s\\""}}]}\n{"step_index":%s,"source":"MODEL","type":"GENERIC","status":"DONE","content":"TOOL-OUTPUT"}\n' "$(($1 - 1))" "$2" "$1" >> "$T"; }
up() { printf '{"event":"step_update","step_update":{"conversation_id":"conv-1","step_index":%s,"state":"%s","step_type":"%s"%s}}\n' "$1" "$2" "$3" "$4"; }
tool() { up "$1" "$2" tool ",\"tool_name\":\"run_command\",\"tool_info\":{\"name\":\"run_command\",\"parameters\":{\"CommandLine\":\"$3\"}}"; }
both() { up "$(($1 - 1))" DONE agent_response ",\"text_delta\":\"before $1\""; tool "$1" ACTIVE "$2"; tool "$1" DONE "$2"; }
while IFS= read -r line; do
  [ -z "$line" ] && continue
  n=1; while ! mkdir "$D/run.$n" 2>/dev/null; do n=$((n + 1)); done; b=${n}00
  printf '{"event":"init","conversation_id":"conv-1","init":{}}\n'; up "$b" DONE user_input
  printf '{"step_index":%s,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"x"}\n' "$b" >> "$T"
  tool $((b + 2)) ACTIVE "sleep $b"; for i in 2 4 6; do c="echo $((b + i))"; [ $i = 2 ] && c="sleep $b"; file $((b + i)) "$c"; done
  while [ ! -e "$D/go.$n" ]; do sleep 0.1; done
  tool $((b + 2)) DONE "sleep $b"; for i in 4 6 8; do both $((b + i)) "echo $((b + i))"; done
  printf '{"event":"result","result":{"conversation_id":"conv-1","status":"SUCCESS","response":"","usage":{"input_tokens":5,"output_tokens":1}}}\n'
done
"#;
fn rows(ev: &[Value]) -> Vec<String> { ev.iter().filter(|e| e["tone"] == "tool" || (is(e, "MessagePosted") && e["role"] == "assistant")).map(|e| e["summary"].as_str().or(e["text"].as_str()).unwrap().to_string()).collect() }

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn steps_held_back_are_shown_while_the_command_runs_and_once() {
    let (home, work, bin) = (dir("agy-held-home"), dir("agy-held-work"), dir("agy-held-bin")); script(&home, "test-agy", AGY); script(&bin, "sh", "#!/bin/sh\nexec /bin/sh \"$@\"\n");
    std::fs::write(home.join("events.jsonl"), base_log(&work, 1, "").replace("\"provider\":\"claude\"", "\"provider\":\"antigravity\"")).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_host(hub.clone(), Cli::standin(&bin), host::HostInfo { home: home.to_path_buf(), ..Default::default() }).await.unwrap();
    let from = len(&hub).await; assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"one"})).await["ok"], true);
    let has = |s: &'static str| move |ev: &[Value]| rows(ev).iter().any(|r| r == s);
    let ev = until(&hub, from, 40, has("echo 106")).await; assert_eq!(rows(&ev), ["sleep 100", "echo 104", "echo 106"]); assert!(!ev.iter().any(|e| turn_is(e, "completed")), "the command still runs");
    // looks that find nothing write nothing: no sign of life
    let n = len(&hub).await; tokio::time::sleep(Duration::from_secs(5)).await; assert_eq!(log_from(&hub, n).await, Vec::<Value>::new());
    // what the person sees then: the rows stay where they are, the texts of that time stand below them in one go, and what is new follows
    std::fs::write(home.join("go.1"), "").unwrap(); let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert_eq!(rows(&ev), ["sleep 100", "echo 104", "echo 106", "before 104", "before 106", "before 108", "echo 108"]); assert!(!format!("{ev:?}").contains("TOOL-OUTPUT"));
    // stopped while steps are held back, then the conversation goes on in another process
    let from = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"two"})).await; until(&hub, from, 40, has("echo 206")).await;
    rpc(&hub, "turn.interrupt", json!({"thread":T1})).await; until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "interrupted"))).await;
    std::fs::write(home.join("go.2"), "").unwrap(); let mid = len(&hub).await; rpc(&hub, "turn.start", json!({"thread":T1,"text":"three"})).await; until(&hub, mid, 40, has("echo 306")).await;
    std::fs::write(home.join("go.3"), "").unwrap(); until(&hub, mid, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let ev = log_from(&hub, from).await; assert_eq!(rows(&ev), ["sleep 200", "echo 204", "echo 206", "sleep 300", "echo 304", "echo 306", "before 304", "before 306", "before 308", "echo 308"]);
    ag.shutdown();
}
