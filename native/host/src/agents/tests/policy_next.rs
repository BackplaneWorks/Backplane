//! A company's policy made stricter holds for the next turn, also of an agent that was kept running, and for a turn nobody pressed (a routine's, a bot's).
use super::*;
use crate::enterprise::policy::{set_for_test, Capability};

/// A stand-in `claude`: writes its arguments to argv.log and ends each turn at once.
const QUICK: &str = r#"#!/bin/sh
D=$(dirname "$0"); printf '%s\n' "$*" >> "$D/argv.log"
printf '%s\n' '{"type":"system","subtype":"init","session_id":"pn-1"}'
while read -r l; do case "$l" in *'"type":"user"'*) printf '%s\n' "$l" >> "$D/in.log"
  printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"pn-1"}';; esac; done
"#;

#[tokio::test(flavor = "multi_thread")] async fn a_stricter_policy_holds_for_the_next_turn_of_a_kept_agent_and_for_a_routines() {
    let sd = dir("pn-bin"); script(&sd, "claude", QUICK);
    let (hub, ag, home, _w) = start("pn", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let read = |f: &str| -> Vec<String> { std::fs::read_to_string(sd.join(f)).unwrap_or_default().lines().map(str::to_string).collect() };
    let denied = |argv: &str| argv.split(' ').skip_while(|a| *a != "--disallowedTools").nth(1).unwrap().split(',').map(str::to_string).collect::<Vec<_>>();
    // as a routine's message comes: not through `turn.start`
    let turn = |n: usize| { let (hub, ag) = (hub.clone(), ag.clone()); async move { let from = len(&hub).await;
        ag.deliver(T1, &format!("m-pn{n}"), "zq go", None, vec![]).await.unwrap();
        until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await } };
    set_for_test(&home, &[]);
    for n in 0..2 { assert!(turn(n).await.iter().any(|e| turn_is(e, "completed"))); }
    assert_eq!(read("argv.log").len(), 1, "the agent is kept between turns while nothing changes"); assert!(!denied(&read("argv.log")[0]).contains(&"Bash".to_string()));
    // no shell any more: the next turn has an agent without it
    set_for_test(&home, &[Capability::ToolsShellExec]);
    assert!(turn(2).await.iter().any(|e| turn_is(e, "completed")));
    let argv = read("argv.log"); assert_eq!(argv.len(), 2, "the kept agent still had its shell"); assert!(denied(&argv[1]).contains(&"Bash".to_string()), "{}", argv[1]);
    // no models any more: the next turn does not reach the agent, and says why
    set_for_test(&home, &[Capability::AiLlmUse]);
    let ev = turn(3).await; assert!(ev.iter().any(|e| turn_is(e, "failed")) && !ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    assert_eq!(read("in.log").len(), 3, "nothing went to the agent"); assert!(ev.iter().any(|e| e.to_string().contains("is blocked")), "{ev:?}");
    ag.shutdown();
}
