//! A told note joins the thread's ride and starts no turn; the next turn takes it (Ride.post).
use super::*;
use super::lost::rig;

async fn room_post(ag: &Arc<Agents>, from: &str, id: &str, body: &str) {
    let name = if from == "person" { "you" } else { "peer" };
    let text = format!("[message from {name} in #lab]\n{body}");
    ag.deliver(T1, id, &text, Some((from.into(), "room".into(), "lab".into())), vec![]).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")] async fn room_burst_waits_for_the_original_codex_reply_and_runs_once_in_order() {
    let (hub, ag, sd) = codex_start("room-burst").await;
    let from = len(&hub).await;
    room_post(&ag, "bot:one", "first", "slow original").await;
    wait_file(&sd.join("pid")).await;
    for id in ["update-a", "update-b", "update-b", "update-c"] {
        room_post(&ag, "bot:two", id, id).await;
    }
    let ev = until(&hub, from, 20, |ev| ev.iter().filter(|e| turn_is(e, "completed")).count() >= 2).await;
    assert!(!ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"));
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2);
    let replies: Vec<_> = ev.iter().filter(|e| is(e, "MessagePosted") && e["role"] == "assistant").map(|e| e["text"].as_str().unwrap()).collect();
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert!(replies[0].contains("slow original") && !replies[0].contains("update-"));
    let mut rest = replies[1];
    for id in ["update-a", "update-b", "update-c"] {
        assert_eq!(ev.iter().filter(|e| is(e, "MessageFrom") && e["msg"] == id && e["from"] == "bot:two" && e["kind"] == "room").count(), 1);
        assert_eq!(replies[1].matches(id).count(), 1);
        rest = rest.split_once(id).unwrap().1;
    }
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn room_stop_holds_pending_posts_and_does_not_replay_tool_delivery() {
    for take in [false, true] {
        let (hub, ag, sd) = codex_start("room-stop").await;
        room_post(&ag, "person", "initial", "hang").await;
        wait_file(&sd.join("pid")).await;
        room_post(&ag, "bot:peer", "p1", "waiting-peer").await;
        if take {
            let (a, b) = tokio::join!(ag.ride_take(T1), ag.ride_take(T1));
            let blocks: Vec<_> = [a, b].into_iter().flatten().collect();
            assert_eq!(blocks.len(), 1);
            assert!(blocks[0].contains("waiting-peer"));
        }
        ag.interrupt(T1).await.unwrap();
        assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1);
        let pending = ag.world().await.setting(&format!("ride.{T1}")).to_string();
        assert!(!codex::ride_wakes(&pending));
        assert_eq!(pending.contains("waiting-peer"), !take);
        let from = len(&hub).await;
        room_post(&ag, "person", "next", "continue").await;
        let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
        let reply = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "assistant").unwrap();
        assert_eq!(reply["text"].as_str().unwrap().contains("waiting-peer"), !take);
        ag.shutdown();
    }
}

/// The stand-in's first words are out: a steer before that gives its message again (given.rs), and it hangs on "hang".
async fn has_spoken(hub: &Arc<Hub>) { until(hub, 0, 20, |ev| ev.iter().any(|e| is(e, "SessionSet"))).await; tokio::time::sleep(Duration::from_millis(300)).await }

#[tokio::test(flavor = "multi_thread")] async fn room_person_can_still_redirect_a_busy_codex_turn() {
    let (hub, ag, _sd) = codex_start("room-person").await;
    room_post(&ag, "bot:peer", "initial", "hang").await;
    has_spoken(&hub).await;
    let from = len(&hub).await;
    room_post(&ag, "person", "redirect", "new direction").await;
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"));
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().unwrap().contains("new direction")));
    ag.shutdown();
}

const SESSION_OK: &str = "{\"$\":\"SessionSet\",\"id\":\"t1700000001-2\",\"session\":\"fresh-old\",\"at\":1700000060}\n";

#[tokio::test(flavor = "multi_thread")] async fn a_note_on_an_idle_thread_starts_no_turn_and_the_next_message_takes_it() {
    let r = rig("nt-idle", "result", SESSION_OK).await; let from = len(&r.hub).await;
    assert!(r.ag.ride_note(T1, "told:tell1", "[Backplane] note-words-zq the person was told").await.is_ok());
    tokio::time::sleep(Duration::from_millis(600)).await;
    let ev = log_from(&r.hub, from).await;
    assert!(!ev.iter().any(|e| is(e, "TurnChanged")), "no turn: {ev:?}");
    assert!(!ev.iter().any(|e| e["kind"] == "ride" && e["$"] == "ActivityLogged"), "nothing is said to be delivered: {ev:?}");
    assert!(r.starts().is_empty(), "no process: {:?}", r.starts());
    assert!(r.ag.world().await.setting(&format!("ride.{T1}")).contains("note-words-zq"), "the ride holds it");
    assert!(r.ag.ride_note(T1, "told:tell1", "again").await.is_ok());
    assert_eq!(r.ag.world().await.setting(&format!("ride.{T1}")).matches("told:tell1").count(), 1, "once per id");
    // the person's next message runs with it, and the ride is emptied
    let from = len(&r.hub).await; rpc(&r.hub, "turn.start", json!({"thread":T1,"text":"zqshort and now?"})).await;
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}");
    let u = r.users(); assert_eq!(u.len(), 1, "{u:?}");
    assert!(u[0].contains("note-words-zq") && u[0].contains("zqshort and now?"), "{}", u[0]);
    assert!(u[0].find("note-words-zq") < u[0].find("zqshort and now?"), "the note goes ahead of the message");
    assert_eq!(r.ag.world().await.setting(&format!("ride.{T1}")), "");
    r.ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")] async fn a_wake_still_starts_an_idle_thread() { // Wake.ride keeps Ride.start: the triage and lost-lane escalations
    let r = rig("nt-wake", "result", SESSION_OK).await; let from = len(&r.hub).await;
    assert!(r.ag.wake_ride(T1, "triage:x", "[Backplane] wake-words-zq").await.is_ok());
    let ev = until(&r.hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")), "{ev:?}"); assert!(r.users()[0].contains("wake-words-zq"));
    r.ag.shutdown();
}

/// Stand-in ACP `sh` for an `antigravity` thread: handles initialize/authenticate/session/set_mode/session/prompt,
/// logs every prompt to `$D/prompts.log`, and when the prompt contains `wait-bg` spawns a background child (`sleep 60 &`)
/// and waits for `$D/release` before finishing the turn (modelling a live `agy` turn waiting on an interactive command).
const AGY_ACP_STANDIN: &str = r#"#!/bin/sh
D=$(dirname "$0")
while IFS= read -r l; do
  case "$l" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}\n' ;;
    *'"method":"authenticate"'*) printf '{"jsonrpc":"2.0","id":4,"result":{}}\n' ;;
    *'"method":"session/new"'*|*'"method":"session/resume"'*) printf '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"agy-s1"}}\n' ;;
    *'"id":15,'*) printf '{"jsonrpc":"2.0","id":15,"result":{}}\n' ;;
    *'"id":5,'*) printf '{"jsonrpc":"2.0","id":5,"result":{}}\n' ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' "$l" >> "$D/prompts.log"
      case "$l" in
        *wait-bg*)
          sleep 60 &
          bg=$!
          echo "$bg" > "$D/bg_pid.tmp" && mv "$D/bg_pid.tmp" "$D/bg_pid"
          echo "$$" > "$D/pid.tmp" && mv "$D/pid.tmp" "$D/pid"
          printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy-s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"waiting-for-callback"}}}}\n'
          while [ ! -f "$D/release" ]; do sleep 0.05; done
          kill "$bg" 2>/dev/null || true
          printf '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}\n'
          ;;
        *)
          printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"agy-s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"agy-ok"}}}}\n'
          printf '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}\n'
          ;;
      esac
      ;;
  esac
done
"#;

async fn agy_start(name: &str) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir) {
    let mut sd = dir(&format!("{name}-bin"));
    script(&sd, "sh", AGY_ACP_STANDIN);
    let home = dir(&format!("{name}-home"));
    let work = dir(&format!("{name}-work"));
    std::fs::write(home.join("events.jsonl"), base_log(&work, 1, "").replace("\"provider\":\"claude\"", "\"provider\":\"antigravity\"")).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let ag = Agents::start_host(hub.clone(), Cli::standin(&sd), host::HostInfo { home: home.to_path_buf(), ..Default::default() }).await.unwrap();
    sd.keep(home); sd.keep(work);
    (hub, ag, sd)
}

#[tokio::test(flavor = "multi_thread")] async fn a_quiet_told_note_during_running_antigravity_turn_does_not_restart_or_kill_background_work_or_spawn_followup_turn() {
    let (hub, ag, sd) = agy_start("agy-told-running").await;
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"wait-bg login flow"})).await["ok"], true);
    wait_file(&sd.join("pid")).await;
    wait_file(&sd.join("bg_pid")).await;
    #[cfg(unix)]
    let (pid, bg_pid) = {
        let pid: u32 = std::fs::read_to_string(sd.join("pid")).unwrap().trim().parse().unwrap();
        let bg_pid: u32 = std::fs::read_to_string(sd.join("bg_pid")).unwrap().trim().parse().unwrap();
        assert!(proc::alive(pid) && proc::alive(bg_pid), "agy process and its background command are running");
        (pid, bg_pid)
    };

    // Quiet mailroom instant:done notifications arrive mid-turn: must NOT steer, kill, or cycle the agy process!
    assert!(ag.ride_note(T1, "told:tell:1", "[Backplane] Your private mailroom just told the person this in your conversation (key instant:done-1).\n\nFinished: worker A").await.is_ok());
    assert!(ag.ride_note(T1, "told:tell:2", "[Backplane] Your private mailroom just told the person this in your conversation (key instant:done-2).\n\nFinished: worker B").await.is_ok());
    tokio::time::sleep(Duration::from_millis(500)).await;

    #[cfg(unix)]
    {
        assert!(proc::alive(pid), "quiet told note must not kill the running agy process");
        assert!(proc::alive(bg_pid), "quiet told note must not kill agy's background command");
    }
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "no second agy process spawned mid-turn");
    let mid_ev = log_from(&hub, from).await;
    assert!(!mid_ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"), "quiet told note must never steer: {mid_ev:?}");
    let ride_mid = ag.world().await.setting(&format!("ride.{T1}")).to_string();
    assert!(ride_mid.contains("worker A") && ride_mid.contains("worker B") && !codex::ride_wakes(&ride_mid), "quiet told notes wait in ride: {ride_mid}");

    // Let the running turn finish cleanly without calling any Backplane MCP tool: codex_next must NOT spawn a follow-up turn for quiet notes!
    std::fs::write(sd.join("release"), "ok").unwrap();
    let done_ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(done_ev.iter().any(|e| turn_is(e, "completed")), "{done_ev:?}");
    let after_done = len(&hub).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let quiet_after = log_from(&hub, after_done).await;
    assert!(!quiet_after.iter().any(|e| turn_is(e, "running")), "codex_next must not wake antigravity for quiet told notes: {quiet_after:?}");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "still only the original process");
    let ride_after = ag.world().await.setting(&format!("ride.{T1}")).to_string();
    assert!(ride_after.contains("worker A") && ride_after.contains("worker B"), "quiet told notes stay queued for the next real turn: {ride_after}");

    // The next real user turn carries the queued told notes along and empties the ride.
    let from_next = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"follow up after login"})).await["ok"], true);
    let next_ev = until(&hub, from_next, 20, |ev| ev.iter().any(|e| turn_is(e, "completed") || turn_is(e, "failed"))).await;
    assert!(next_ev.iter().any(|e| turn_is(e, "completed")), "{next_ev:?}");
    let prompts = std::fs::read_to_string(sd.join("prompts.log")).unwrap_or_default();
    let second = prompts.lines().nth(1).unwrap_or("");
    assert!(second.contains("worker A") && second.contains("worker B") && second.contains("follow up after login"), "second prompt carries quiet told notes: {prompts}");
    assert_eq!(ag.world().await.setting(&format!("ride.{T1}")), "");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn ride_defer_does_not_restart_running_non_claude_turn_and_runs_at_turn_end() {
    let (hub, ag, sd) = agy_start("agy-defer").await;
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T1,"text":"wait-bg peer test"})).await["ok"], true);
    wait_file(&sd.join("pid")).await;
    #[cfg(unix)]
    let pid: u32 = {
        let pid: u32 = std::fs::read_to_string(sd.join("pid")).unwrap().trim().parse().unwrap();
        assert!(proc::alive(pid));
        pid
    };

    // Deferred wake (swarm peer post): does not restart the running turn, but wakes at turn end.
    assert!(ag.ride_defer(T1, "room:r1:p1", "[#room] peer posted an update").await.is_ok());
    tokio::time::sleep(Duration::from_millis(400)).await;
    #[cfg(unix)]
    assert!(proc::alive(pid), "ride_defer must not kill the running turn");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "no mid-turn restart");
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"));

    // Once the running turn ends, codex_next runs the deferred peer post automatically.
    std::fs::write(sd.join("release"), "ok").unwrap();
    let done = until(&hub, from, 20, |ev| ev.iter().filter(|e| turn_is(e, "completed") || turn_is(e, "failed")).count() >= 2).await;
    assert_eq!(done.iter().filter(|e| turn_is(e, "completed")).count(), 2, "initial and deferred turns both complete: {done:?}");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2, "deferred wake started after turn end");
    let prompts = std::fs::read_to_string(sd.join("prompts.log")).unwrap_or_default();
    assert!(prompts.contains("peer posted an update"), "deferred note delivered in follow-up turn: {prompts}");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn room_peer_post_defers_on_antigravity_and_stop_preserves_deferred_posts() {
    let (hub, ag, sd) = agy_start("agy-room-stop").await;
    let from = len(&hub).await;
    room_post(&ag, "person", "init", "wait-bg work").await;
    wait_file(&sd.join("pid")).await;
    #[cfg(unix)]
    let pid: u32 = {
        let pid: u32 = std::fs::read_to_string(sd.join("pid")).unwrap().trim().parse().unwrap();
        assert!(proc::alive(pid));
        pid
    };
    room_post(&ag, "bot:peer", "p1", "peer-room-update").await;
    ag.ride_defer(T1, "room:r1:p2", "swarm-peer-update").await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    #[cfg(unix)]
    assert!(proc::alive(pid), "peer room posts must not kill a running non-Claude turn");
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1);
    assert!(!log_from(&hub, from).await.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"));

    // Pressing Stop preserves both unread peer posts without waking a follow-up turn.
    ag.interrupt(T1).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "Stop must not wake deferred peer posts");
    let pending = ag.world().await.setting(&format!("ride.{T1}")).to_string();
    assert!(!codex::ride_wakes(&pending), "pending room posts downgraded to quiet: {pending}");
    assert!(pending.contains("peer-room-update") && pending.contains("swarm-peer-update"), "unread peer posts preserved: {pending}");

    // Next real turn from the person delivers both preserved posts and empties the ride.
    let from_next = len(&hub).await;
    room_post(&ag, "person", "next", "carry on").await;
    let ev = until(&hub, from_next, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "completed")));
    let prompts = std::fs::read_to_string(sd.join("prompts.log")).unwrap_or_default();
    let second = prompts.lines().nth(1).unwrap_or("");
    assert!(second.contains("peer-room-update") && second.contains("swarm-peer-update") && second.contains("carry on"), "second prompt carries preserved peer posts: {prompts}");
    assert_eq!(ag.world().await.setting(&format!("ride.{T1}")), "");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn remote_person_room_post_still_steers_busy_codex_turn() {
    let (hub, ag, sd) = codex_start("room-far-person").await;
    room_post(&ag, "bot:peer", "initial", "hang").await;
    wait_file(&sd.join("pid")).await; has_spoken(&hub).await;
    // Matches `bots/far.rs` (`far_room_post`) -> `bots/post.rs` (`mail::classify`): person posts from a paired machine arrive as `you@<machine>`.
    let text = "[message from you@winbox in #lab]\nremote redirect";
    let origin = crate::bots::mail::classify("", "m-far-1", false, text);
    assert_eq!(origin.from, "person", "paired machine person room post classifies as person: {origin:?}");
    assert_eq!(origin.kind, "room");
    let from = len(&hub).await;
    ag.deliver(T1, "m-far-1", text, Some((origin.from, origin.kind, origin.r#ref)), vec![]).await.unwrap();
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| is(e, "ActivityLogged") && e["kind"] == "steer"), "remote person room post must steer: {ev:?}");
    assert!(ev.iter().any(|e| is(e, "MessagePosted") && e["role"] == "assistant" && e["text"].as_str().unwrap().contains("remote redirect")));
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn stale_generation_ride_take_does_not_swallow_new_turns_room_posts() {
    let (_hub, ag, sd) = codex_start("room-gen").await;
    room_post(&ag, "person", "initial", "hang").await;
    wait_file(&sd.join("pid")).await;
    let cur_gen = ag.gen_of(T1).expect("active process generation");
    room_post(&ag, "bot:peer", "p1", "fresh-peer-post").await;
    assert!(ag.ride_take_gen(T1, "stale-gen-from-killed-proc").await.is_none(), "stale generation must not drain ride");
    assert!(ag.world().await.setting(&format!("ride.{T1}")).contains("fresh-peer-post"), "ride untouched by stale gen");
    let got = ag.ride_take_gen(T1, &cur_gen).await.expect("current generation drains ride");
    assert!(got.contains("fresh-peer-post"));
    assert_eq!(ag.world().await.setting(&format!("ride.{T1}")), "");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn room_stop_during_pending_end_capture_preserves_held_posts() {
    let (hub, ag, sd) = codex_start("room-stop-settle").await;
    room_post(&ag, "person", "initial", "hang").await;
    wait_file(&sd.join("pid")).await;
    room_post(&ag, "bot:peer", "p1", "waiting-peer").await;
    ag.interrupt(T1).await.unwrap();
    assert!(ag.world().await.setting(&format!("ride.{T1}")).contains("waiting-peer"));

    // Hold a simulated end capture so the next turn drains `ride` and blocks in `settle_ends()`.
    let ends = ag.ends_of(T1);
    ends.n.fetch_add(1, Relaxed);
    let from = len(&hub).await;
    room_post(&ag, "person", "next", "continue").await;
    until(&hub, from, 10, |ev| ev.iter().any(|e| turn_is(e, "running"))).await;
    // Interrupt before the capture settles: `user()` returns before spawning and restores the held room post.
    ag.interrupt(T1).await.unwrap();
    ends.n.fetch_sub(1, Relaxed);
    ends.done.notify_waiters();

    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "cancelled turn never spawned a process");
    let pending = ag.world().await.setting(&format!("ride.{T1}")).to_string();
    assert!(!codex::ride_wakes(&pending), "restored post stays quiet: {pending}");
    assert!(pending.contains("waiting-peer"), "held room post was not lost across Stop during settle_ends: {pending}");

    let from2 = len(&hub).await;
    room_post(&ag, "person", "final", "really continue").await;
    let ev = until(&hub, from2, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    let reply = ev.iter().find(|e| is(e, "MessagePosted") && e["role"] == "assistant").unwrap();
    assert!(reply["text"].as_str().unwrap().contains("waiting-peer"), "next real turn still receives the preserved post: {reply}");
    assert_eq!(ag.world().await.setting(&format!("ride.{T1}")), "");
    ag.shutdown();
}
