//! The speed chosen in a Codex conversation is the one its next turn runs at (#3930). The stand-in keeps a conversation's tier as codex-cli 0.180 does, seen
//! against a local mock provider: `resume` holds the saved tier whatever this turn asks, `fork` takes this turn's, `default` is no tier at all in the request,
//! and a fork's running totals start at its source's. The same over the real CLI: test/e2e/codex-speed.mjs.
use super::*;

const CODEX: &str = r#"#!/bin/sh
case "$1" in --version) echo 'codex-cli 0.180.0'; exit 0;; esac
D=$(dirname "$0"); S='@HOME@/sessions/2027/01/01'; mkdir -p "$S"
if [ -f "$D/busy" ]; then cat > /dev/null; : > "$D/met"; while [ -f "$D/busy" ]; do sleep 0.05; done; echo "thread $2 already has an active writer" >&2; exit 1; fi
how=fresh; from=; want=; prof=; prev=
for a in "$@"; do
  case "$prev" in resume|fork) how=$prev; from=$a;; -p) prof=$a;; esac
  case "$a" in service_tier=*) want=${a#service_tier=};; esac
  prev=$a
done
[ -n "$want" ] || want=$(sed -n 's/^service_tier = "*\([a-z]*\)"*$/\1/p' "@HOME@/$prof.config.toml")
case "$want" in fast) want=priority;; "") want=default;; esac
cat > /dev/null
n=$(ls "$S" | wc -l | tr -d ' '); id=c$((n + 1)); past=0
[ -z "$from" ] || past=$(cat "$D/total.$from")
if [ "$how" = resume ]; then id=$from; want=$(sed -n 's/.*"service_tier":"\([a-z]*\)".*/\1/p' "$S/rollout-x-$id.jsonl" | tail -n 1)
else printf '{"type":"event_msg","payload":{"type":"thread_settings_applied","thread_id":"%s","thread_settings":{"service_tier":"%s"}}}\n' "$id" "$want" > "$S/rollout-x-$id.jsonl"; fi
echo "$how $want" >> "$D/requests"
t=$((past + 100)); echo $t > "$D/total.$id"
echo '{"type":"thread.started","thread_id":"'$id'"}'
echo '{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"done"}}'
echo '{"type":"turn.completed","usage":{"input_tokens":'$t',"cached_input_tokens":0,"output_tokens":'$((t / 10))'}}'
"#;

async fn speed(hub: &Hub, mode: &str) { hub.commit(&json!({"$":"SettingSet","key":format!("speed.{T1}"),"value":mode,"at":1700000070})).await.unwrap(); }
fn log(work: &Path) -> String { codex_log(work).replace("\"model\":\"\"", &format!("\"model\":\"{}\"", crate::agents::speed::TEST_MODEL)) }

#[tokio::test(flavor = "multi_thread")] async fn the_speed_chosen_in_a_codex_conversation_is_the_next_turns() {
    let modes = [("", "default"), ("fast", "priority"), ("ultrafast", "ultrafast")];
    let mut all = vec![]; for a in modes { for b in modes { if a != b { all.push((a, b)) } } }
    let runs = all.into_iter().enumerate().map(|(i, (a, b))| async move {
        let sd = dir(&format!("cxs{i}-bin"));
        let (hub, ag, h, _w) = start(&format!("cxs{i}"), |w| log(w), |_| Cli::standin(&sd)).await;
        script(&sd, "codex", &CODEX.replace("@HOME@", &crate::plat::fs::script_path(&proc::run_dir(&h)))); let why = format!("{:?} to {:?}", a.0, b.0);
        // two turns at each speed: the change takes one fork, and the turn after it goes on in the conversation the fork made
        for (n, mode) in [a.0, a.0, b.0, b.0].into_iter().enumerate() {
            speed(&hub, mode).await; let from = len(&hub).await;
            assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":format!("turn {n}")})).await["ok"], true);
            let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed")) && ev.iter().any(|e| is(e, "TurnUsage"))).await;
            assert!(ev.iter().any(|e| turn_is(e, "completed")), "{why}: {ev:?}");
            let u = ev.iter().find(|e| is(e, "TurnUsage")).unwrap(); assert_eq!((u["input"].as_u64(), u["output"].as_u64()), (Some(100), Some(10)), "{why}, turn {n}: this turn's own usage, not the conversation's");
            assert!(ev.iter().filter(|e| is(e, "SessionSet")).count() == usize::from(n == 0 || n == 2), "{why}, turn {n}: one conversation at each speed: {ev:?}");
            let end = Instant::now() + Duration::from_secs(20); while ag.stats.procs_exited.load(Relaxed) < n as u64 + 1 && Instant::now() < end { tokio::time::sleep(Duration::from_millis(20)).await }
        }
        let got = std::fs::read_to_string(sd.join("requests")).unwrap();
        assert_eq!(got.lines().collect::<Vec<_>>(), [format!("fresh {}", a.1), format!("resume {}", a.1), format!("fork {}", b.1), format!("resume {}", b.1)], "{why}");
        ag.shutdown();
    });
    futures_util::future::join_all(runs).await;
}

/// A message that has to be started again runs at the speed it was sent with, not at one chosen since.
#[tokio::test(flavor = "multi_thread")] async fn a_message_started_again_keeps_its_speed() {
    let sd = dir("cxr-bin"); let (hub, ag, h, _w) = start("cxr", log, |_| Cli::standin(&sd)).await;
    script(&sd, "codex", &CODEX.replace("@HOME@", &crate::plat::fs::script_path(&proc::run_dir(&h))));
    for n in 0..2 {
        let from = len(&hub).await; if n == 1 { std::fs::write(sd.join("busy"), "").unwrap(); }
        assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"go on"})).await["ok"], true);
        if n == 1 { wait_file(&sd.join("met")).await; speed(&hub, "fast").await; std::fs::remove_file(sd.join("busy")).unwrap(); }
        let ev = until(&hub, from, 60, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await; assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    }
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 3, "the busy start was made again");
    assert_eq!(std::fs::read_to_string(sd.join("requests")).unwrap().lines().collect::<Vec<_>>(), ["fresh default", "resume default"]); ag.shutdown();
}
