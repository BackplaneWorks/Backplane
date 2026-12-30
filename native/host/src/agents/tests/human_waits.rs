use super::*;

async fn receipt(ag: &Arc<Agents>, name: &str, args: Value) -> String {
    ag.set_gen(T1, "live");
    let (status, r) = tokio::time::timeout(
        Duration::from_secs(10),
        rpc_mcp(
            ag,
            T1,
            "live",
            "tools/call",
            json!({"name":name,"arguments":args}),
        ),
    )
    .await
    .expect("a provider should get its receipt without waiting on a person");
    assert_eq!(status, 200);
    let body = tool_text(&r);
    assert_eq!(body["status"], "awaiting person", "{r}");
    body["request"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn answer_survives_the_stdio_client_leaving_and_two_days_of_idle_time() {
    let (hub, ag, sd) = codex_start("late-choice").await;
    ag.set_gen(T1, "live");
    let url = ag.mcp.get().unwrap().url(T1, "live");
    let body = tokio::task::spawn_blocking(move || {
        let (host, path) = mcp_stdio::endpoint(&url).unwrap();
        let line = json!({"id":2,"jsonrpc":"2.0","method":"tools/call","params":{"name":"ask_user","arguments":{
            "question":"Which port?","options":["USB-C","Micro"]}}});
        mcp_stdio::answer(&host, &path, &line.to_string()).unwrap()
    });
    let r = tokio::time::timeout(Duration::from_secs(10), body)
        .await
        .unwrap()
        .unwrap();
    let id = tool_text(&serde_json::from_str(&r).unwrap())["request"]
        .as_str()
        .unwrap()
        .to_string();
    ag.retire_process(T1).await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(2 * 86400)).await;
    tokio::task::yield_now().await;
    tokio::time::resume();
    assert!(ag.world().await.asks.contains_key(&id));
    let from = len(&hub).await;
    ag.answer(&id, "USB-C").await.unwrap();
    let ev = until(&hub, from, 20, |ev| {
        ev.iter().any(|e| turn_is(e, "completed"))
    })
    .await;
    assert!(ag.parked.lock().unwrap().is_empty());
    assert_eq!(
        ev.iter()
            .filter(|e| is(e, "AskClosed") && e["id"] == id)
            .count(),
        1
    );
    assert!(ev.iter().any(|e| turn_is(e, "running")), "{ev:?}");
    let sent = ["argv.log", "stdin.log"]
        .map(|f| std::fs::read_to_string(sd.join(f)).unwrap_or_default())
        .join("");
    assert!(sent.contains("USB-C") && sent.contains(&id), "{sent}");
    ag.shutdown();
}

async fn wait_for_release(ag: &Agents) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while ag.pending_result(T1) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stop_interrupt_and_shutdown_release_pending_calls_without_waking_the_thread() {
    let (hub, ag, _sd) = codex_start("stop-choices").await;
    for action in ["interrupt", "stop", "shutdown"] {
        let id = receipt(&ag, "ask_user", json!({"question":"Which folder?"})).await;
        match action {
            "interrupt" => ag.interrupt(T1).await.unwrap(),
            "stop" => ag.stop(T1).await.unwrap(),
            _ => ag.shutdown(),
        }
        assert!(ag.parked.lock().unwrap().is_empty());
        if action != "shutdown" {
            assert!(!ag.world().await.asks.contains_key(&id));
            ag.answer(&id, "late").await.unwrap();
            assert_eq!(hub.model().await.threads[T1].pending, 0);
        }
    }
    assert!(!log_from(&hub, 0)
        .await
        .iter()
        .any(|e| turn_is(e, "running")));
}

#[tokio::test]
async fn project_creation_stays_blocked_until_approved_and_stop_prevents_creation() {
    let sd = dir("project-prompt");
    script(&sd, "codex", CODEX_STANDIN);
    let (hub, ag, _home, work) = start("project-approval", |w| {
        format!("{}{}\n", codex_log(w), json!({"$":"BotSet","id":"b1","name":"Alex","thread":T1,"look":1,"persona":"","at":5}))
    }, |_| Cli::standin(&sd)).await;
    let bots = crate::bots::Bots::start_with(hub.clone(), Arc::new(ag.clone())).await;
    ag.add_tools(Arc::new(crate::bots::tools::BotToolSet(bots)));
    let path = work.join("new-project");
    let rejected = receipt(&ag, "project_create", json!({"path":path})).await;
    ag.answer(&rejected, "decline").await.unwrap();
    wait_for_release(&ag).await;
    assert!(!path.exists());
    assert!(!log_from(&hub, 0)
        .await
        .iter()
        .any(|e| turn_is(e, "running")));
    let id = receipt(&ag, "project_create", json!({"path":path})).await;
    ag.interrupt(T1).await.unwrap();
    ag.answer(&id, "accept").await.unwrap();
    assert!(!path.exists());
    let id = receipt(&ag, "project_create", json!({"path":path})).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(86401)).await;
    tokio::task::yield_now().await;
    tokio::time::resume();
    assert!(!path.exists());
    assert!(ag.parked.lock().unwrap().contains_key(&id));
    let from = len(&hub).await;
    ag.answer(&id, "accept").await.unwrap();
    let ev = until(&hub, from, 10, |ev| {
        ev.iter().any(|e| is(e, "ProjectCreated"))
    })
    .await;
    assert!(path.is_dir());
    assert_eq!(ev.iter().filter(|e| is(e, "ProjectCreated")).count(), 1);
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_stdio_permission_waits_for_a_real_verdict_and_dismisses_a_question() {
    let sd = dir("stdio-approve");
    script(
        &sd,
        "claude",
        r#"#!/bin/sh
read -r line
echo '{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}'
read -r answer
printf '%s\n' "$answer" > reply1
echo '{"type":"control_request","request_id":"r2","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"question":"Which?"}}}'
read -r answer
printf '%s\n' "$answer" > reply2
echo '{"type":"result","subtype":"success","result":"ok"}'
"#,
    );
    let (hub, ag, _home, work) =
        start("stdio-perm", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"test"})).await;
    for (n, tool, answer, behavior) in [
        (1, "Bash", "accept", "allow"),
        (2, "AskUserQuestion", "", "deny"),
    ] {
        let ev = until(&hub, 0, 15, |ev| {
            ev.iter().any(|e| is(e, "AskOpened") && e["tool"] == tool)
        })
        .await;
        let opened = ev
            .iter()
            .find(|e| is(e, "AskOpened") && e["tool"] == tool)
            .expect("provider card");
        let path = work.join(format!("reply{n}"));
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!path.exists());
        ag.answer(opened["id"].as_str().unwrap(), answer)
            .await
            .unwrap();
        let _ = until(&hub, 0, 5, |_| {
            std::fs::read_to_string(&path).is_ok_and(|s| !s.is_empty())
        })
        .await;
        let reply: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(reply["response"]["request_id"], format!("r{n}"));
        assert_eq!(reply["response"]["response"]["behavior"], behavior);
        assert_eq!(reply["response"]["response"]["message"] == ask::DISMISSED, answer.is_empty());
    }
    assert!(ag.driver_asks.lock().unwrap().is_empty());
    ag.shutdown();
}

/// A provider's own question tool that already got its receipt: dismissed, its thread is woken and told to go on. A declined approval still wakes nobody.
#[tokio::test(flavor = "multi_thread")]
async fn a_dismissed_native_question_wakes_its_agent() {
    let (hub, ag, sd) = codex_start("native-dismiss").await;
    let id = receipt(&ag, "permission_prompt", json!({"tool_name":"AskUserQuestion","input":{"question":"Which?"}})).await;
    let from = len(&hub).await;
    ag.answer(&id, "").await.unwrap();
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| turn_is(e, "completed"))).await;
    assert!(ev.iter().any(|e| turn_is(e, "running")), "{ev:?}");
    assert_eq!(given(&sd, "The person dismissed this question"), 1);
    let id = receipt(&ag, "permission_prompt", json!({"tool_name":"Bash","input":{"command":"ls"}})).await;
    let from = len(&hub).await;
    ag.answer(&id, "decline").await.unwrap();
    wait_for_release(&ag).await;
    assert!(!log_from(&hub, from).await.iter().any(|e| turn_is(e, "running")));
    ag.shutdown();
}

/// A request for a secret put away: the agent that ended its turn to wait for it is woken once and goes on without.
#[tokio::test(flavor = "multi_thread")]
async fn a_dismissed_secret_request_wakes_its_agent() {
    let (hub, ag, sd) = codex_start("secret-dismiss").await;
    hub.register_rpc(Arc::new(crate::settings::secret::SecretRpc { agents: Some(ag.clone()) }));
    let key = crate::settings::secret::ask_key("fab-key");
    hub.commit(&json!({"$":"SettingSet","key":key,"value":crate::settings::secret::ask_body("the quote", T1, T1, now_s()),"at":now_s()})).await.unwrap();
    let from = len(&hub).await;
    assert_eq!(rpc(&hub, "secret.dismiss", json!({"name":"fab-key"})).await["ok"], true);
    assert_eq!(rpc(&hub, "secret.dismiss", json!({"name":"fab-key"})).await["ok"], true, "a second press changes nothing");
    let ev = ended(&hub, from, T1).await;
    assert_eq!(runs(&ev, T1), 1);
    assert!(hub.setting(&key).await.unwrap_or_default().is_empty());
    assert_eq!(given(&sd, "dismissed your request for the secret `fab-key`"), 1);
    ag.shutdown();
}

#[tokio::test]
async fn delete_cancels_a_waiter_after_the_provider_turn_ends() {
    let (hub, ag, _sd) = codex_start("delete-prompt").await;
    crate::commands::start_with(hub.clone(), Some(Arc::new(ag.clone())));
    let id = receipt(
        &ag,
        "ask_user",
        json!({"question":"Which?","options":["one","two"],"multi_select":true}),
    )
    .await;
    ag.answer(&id, "toggle:0").await.unwrap();
    let from = len(&hub).await;
    assert_eq!(
        rpc(&hub, "thread.delete", json!({"thread":T1})).await["ok"],
        true
    );
    assert!(ag.parked.lock().unwrap().is_empty());
    assert!(ag.world().await.asks.is_empty());
    assert!(hub
        .setting(&ask::sel_key(&id))
        .await
        .unwrap_or_default()
        .is_empty());
    assert_eq!(
        log_from(&hub, from)
            .await
            .iter()
            .filter(|e| is(e, "AskClosed") && e["id"] == id)
            .count(),
        1
    );
    ag.shutdown();
}

#[tokio::test]
async fn delegated_task_cannot_finish_between_card_close_and_result() {
    let (hub, ag, _sd) = codex_start("pending-child").await;
    let pending = mcp::Prompt::new(&ag, T1).hold();
    hub.commit_many(&[
        json!({"$":"TaskDelegated","task":"k1","parent":"parent","child":T1,"depth":1,"provider":"codex","model":"","at":now_s()}),
        json!({"$":"TaskStateSet","task":"k1","state":"running","summary":"","at":now_s()}),
        json!({"$":"TurnChanged","thread":T1,"state":"completed","at":now_s()}),
    ]).await.unwrap();
    ag.task_end(T1, "completed").await;
    assert!(!ag.world().await.tasks["k1"].terminal());
    assert!(ag.pending_result(T1));
    ag.shutdown();
    drop(pending);
    assert!(!ag.pending_result(T1));
}

const T2: &str = "t1700000002-1";
/// Two Codex threads with a session, at rest: what a restart may carry on.
fn two(work: &Path) -> String {
    let s = |t: &str| format!("{}\n", json!({"$":"SessionSet","id":t,"session":"cs-1","at":1700000010}));
    base_log(work, 2, "").replace("\"provider\":\"claude\"", "\"provider\":\"codex\"").replace("t1700001001-1", T2) + &s(T1) + &s(T2)
}
/// A hub on a log, as after a kill: what the last one held in memory is gone.
async fn on(name: &str, log: &str) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir) {
    let mut sd = dir(&format!("{name}-bin")); script(&sd, "codex", CODEX_STANDIN);
    let (hub, ag, h, w) = start(name, |w| if log.is_empty() { two(w) } else { log.into() }, |_| Cli::standin(&sd)).await;
    sd.keep(h); sd.keep(w); (hub, ag, sd)
}
fn text(hub: &Hub, upto: usize) -> String { hub.store.range(0, upto).unwrap().iter().map(|l| format!("{l}\n")).collect() }
async fn card(ag: &Arc<Agents>, th: &str, q: &str) -> String {
    ag.set_gen(th, "live");
    let (_, r) = rpc_mcp(ag, th, "live", "tools/call", json!({"name":"ask_user","arguments":{"question":q,"options":["USB-C","Micro"]}})).await;
    let b = tool_text(&r); assert_eq!(b["status"], "awaiting person", "{r}"); b["request"].as_str().unwrap().to_owned()
}
fn runs(ev: &[Value], th: &str) -> usize { ev.iter().filter(|e| turn_is(e, "running") && e["thread"] == th).count() }
fn closes(ev: &[Value], id: &str) -> usize { ev.iter().filter(|e| is(e, "AskClosed") && e["id"] == id).count() }
/// How often an agent of this stand-in folder was given `what`.
fn given(sd: &Path, what: &str) -> usize { ["argv.log", "stdin.log"].iter().map(|f| std::fs::read_to_string(sd.join(f)).unwrap_or_default().matches(what).count()).sum() }
async fn ended(hub: &Arc<Hub>, from: usize, th: &str) -> Vec<Value> { let ev = until(hub, from, 30, |ev| ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == th)).await; assert!(ev.iter().any(|e| turn_is(e, "completed") && e["thread"] == th), "{ev:?}"); ev }

#[tokio::test(flavor = "multi_thread")]
async fn cards_stay_over_a_restart_and_each_answer_wakes_its_thread_once() {
    let (hub, ag, _sd) = on("keep-a", "").await;
    let (a, b, c) = (card(&ag, T1, "Which port?").await, card(&ag, T1, "Which fuse?").await, card(&ag, T2, "Which port?").await);
    let log = text(&hub, usize::MAX); ag.shutdown();
    let (hub, ag, sd) = on("keep-b", &log).await;
    let ev = log_from(&hub, log.lines().count()).await;
    assert!(!ev.iter().any(|e| is(e, "AskOpened") || is(e, "AskClosed") || is(e, "PendingChanged") || (is(e, "ActivityLogged") && e["kind"] == "restart")), "nothing is said of a card that stays: {ev:?}");
    assert_eq!(ag.world().await.asks.len(), 3); assert_eq!((hub.model().await.threads[T1].pending, hub.model().await.threads[T2].pending), (2, 1));
    // two taps at once, and one more later
    let from = len(&hub).await;
    let (x, y) = tokio::join!(ag.answer(&a, "USB-C"), ag.answer(&a, "Micro")); x.unwrap(); y.unwrap();
    let ev = ended(&hub, from, T1).await; ag.answer(&a, "Micro").await.unwrap();
    assert_eq!((runs(&ev, T1), closes(&ev, &a), runs(&ev, T2)), (1, 1, 0)); assert_eq!(given(&sd, &format!("(request {a})")), 1);
    assert_eq!(hub.model().await.threads[T1].pending, 1);
    // the log has the turn's end a moment before the model does (`Hub` appends, then folds), and `ended` reads the log
    let key = format!("ask.last.{T1}");
    let cleared = tokio::time::timeout(Duration::from_secs(10), async { while !hub.setting(&key).await.unwrap_or_default().is_empty() { tokio::time::sleep(Duration::from_millis(20)).await } }).await;
    assert!(cleared.is_ok(), "the turn that read it is over");
    // dismissed: closed at once, off the waiting count, and its agent goes on without an answer
    let from = len(&hub).await; ag.answer(&b, "").await.unwrap();
    assert!(!ag.world().await.asks.contains_key(&b)); assert_eq!(hub.model().await.threads[T1].pending, 0);
    let ev = ended(&hub, from, T1).await; ag.answer(&b, "").await.unwrap();
    assert_eq!((closes(&ev, &b), runs(&ev, T1)), (1, 1)); assert_eq!(given(&sd, "The person dismissed this question"), 1);
    let from = len(&hub).await; ag.answer(&c, "Micro").await.unwrap(); let ev = ended(&hub, from, T2).await;
    assert_eq!((runs(&ev, T1), runs(&ev, T2)), (0, 1)); assert_eq!(given(&sd, &format!("(request {c})")), 1);
    assert!(ag.world().await.asks.is_empty()); ag.shutdown();
}

/// A kill after every line of the log from the card to the end of the turn that its answer starts: the card is open, or the agent has the answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_at_any_line_of_the_answer_neither_loses_nor_doubles_it() {
    let (hub, ag, _sd) = on("cut-a", "").await; let id = card(&ag, T1, "Which port?").await; let from = len(&hub).await;
    ag.answer(&id, "USB-C").await.unwrap(); ended(&hub, from, T1).await; let to = len(&hub).await; ag.shutdown();
    let (mut open, mut carried) = (0, 0);
    for n in from..=to {
        let log = text(&hub, n); let was: Vec<Value> = lines_of(&log);
        let (h2, a2, sd) = on(&format!("cut-{n}"), &log).await;
        if closes(&was, &id) == 0 {
            open += 1; assert!(a2.world().await.asks.contains_key(&id), "line {n}: the card is gone");
            if runs(&was, T1) > 0 { ended(&h2, n, T1).await; } // a torn batch: the turn it began is carried on
            let at = len(&h2).await; a2.answer(&id, "USB-C").await.unwrap(); let ev = ended(&h2, at, T1).await;
            assert_eq!((closes(&ev, &id), runs(&ev, T1)), (1, 1), "line {n}"); assert!(given(&sd, "USB-C") > 0, "line {n}");
        } else {
            assert!(!a2.world().await.asks.contains_key(&id), "line {n}: a second card");
            if !was.iter().any(|e| turn_is(e, "completed")) { carried += 1; let ev = ended(&h2, n, T1).await; assert_eq!(runs(&ev, T1), 1, "line {n}"); assert!(given(&sd, &format!("(request {id})")) >= 1, "line {n}: the answer is lost"); }
        }
        a2.shutdown();
    }
    assert!(open > 0 && carried > 0, "{open} {carried}");
}

/// Killed between the card and the agent's receipt: the turn is carried on, is told of the card, and a second ask of the same closes the first.
#[tokio::test(flavor = "multi_thread")]
async fn a_card_whose_receipt_never_came_wakes_nobody_twice() {
    let (hub, ag, _sd) = on("rcpt-a", "").await;
    hub.commit(&json!({"$":"TurnChanged","thread":T1,"state":"running","at":now_s()})).await.unwrap();
    let old = card(&ag, T1, "Which port?").await; let log = text(&hub, usize::MAX); ag.shutdown();
    let (hub, ag, sd) = on("rcpt-b", &log).await; let n = log.lines().count();
    ended(&hub, n, T1).await; assert_eq!(given(&sd, &format!("(request {old}) is still open")), 1);
    let new = card(&ag, T1, "Which port?").await; let other = card(&ag, T1, "Which fuse?").await;
    let open: std::collections::BTreeSet<String> = ag.world().await.asks.keys().cloned().collect(); assert_eq!(open, [new.clone(), other.clone()].into());
    assert_eq!(hub.model().await.threads[T1].pending, 2);
    let from = len(&hub).await; ag.answer(&old, "Micro").await.unwrap(); assert_eq!(len(&hub).await, from, "the older card wakes nobody");
    ag.answer(&new, "USB-C").await.unwrap(); let ev = ended(&hub, from, T1).await; assert_eq!(runs(&ev, T1), 1);
    ag.shutdown();
}

/// What a restart still closes: a card from before `wake`, one an agent waits in, and one of a thread that is archived or gone. Stop closes a kept one.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_keeps_no_card_that_nothing_would_hear() {
    let (hub, ag, _sd) = on("not-a", "").await; let kept = card(&ag, T1, "Which port?").await; card(&ag, T2, "Which port?").await;
    let log = text(&hub, usize::MAX); ag.shutdown();
    let old = json!({"$":"AskOpened","id":"q-old","thread":T1,"kind":"input","tool":"ask_user","detail":"Old?","options":"","at":5});
    let arch = json!({"$":"ThreadArchived","id":T2,"archived":true,"at":6});
    let (hub, ag, _sd) = on("not-b", &format!("{log}{old}\n{arch}\n")).await;
    let open: Vec<String> = ag.world().await.asks.keys().cloned().collect(); assert_eq!(open, [kept.clone()]); assert_eq!(hub.model().await.threads[T1].pending, 1);
    let from = len(&hub).await; ag.interrupt(T1).await.unwrap(); ag.answer(&kept, "USB-C").await.unwrap();
    let ev = log_from(&hub, from).await; assert_eq!((closes(&ev, &kept), runs(&ev, T1)), (1, 0)); ag.shutdown();
}

/// A restart loses what an agent at rest waits for: it is told once, of all of it, whatever restarts follow. Not a running turn, nor a card the hub asked by itself.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_whose_requests_a_restart_lost_is_told_once() {
    let done = |t: &str| json!({"$":"TurnChanged","thread":t,"state":"completed","at":1700000020});
    let ask = |id: &str, t: &str, kind: &str, tool: &str| json!({"$":"AskOpened","id":id,"thread":t,"kind":kind,"tool":tool,"detail":format!("detail {id}\nmore"),"options":"","at":1700000021});
    let work = dir("lost-work"); let base = two(&work);
    let log: String = base + &[done(T1), done(T2), ask("q1", T1, "approval", "project_create"), ask("q2", T1, "input", "ask_user"), ask("q3", T2, "input", "checks_ok"), ask("q4", T2, "plan", "ExitPlanMode")].iter().map(|e| format!("{e}\n")).collect::<String>();
    let from = log.lines().count();
    let (hub, ag, sd) = on("lost-a", &log).await; let ev = ended(&hub, from, T1).await; tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((runs(&ev, T1), runs(&log_from(&hub, from).await, T2)), (1, 0)); assert!(ag.world().await.asks.is_empty());
    assert_eq!((given(&sd, "nothing was done"), given(&sd, "- project_create: detail q1"), given(&sd, "- ask_user: detail q2")), (1, 1, 1));
    // killed after the note was saved and before its turn began, or in that turn before the agent read it: the next start tells it; after the turn: nobody is told again
    let all = log_from(&hub, 0).await; let end = all.len(); ag.shutdown();
    let saved = all.iter().position(|e| is(e, "SettingSet") && e["key"] == format!("ride.{T1}") && e["value"].as_str().unwrap().contains("nothing was done")).unwrap() + 1;
    let begun = saved + all[saved..].iter().position(|e| is(e, "SettingSet") && e["key"] == format!("ride.{T1}") && e["value"] == "").unwrap() + 1;
    let begun = begun.max(saved + all[saved..].iter().position(|e| is(e, "TurnChanged") && e["thread"] == T1 && e["state"] == "running").unwrap() + 1);
    assert!(!all[..begun].iter().skip(saved).any(|e| is(e, "TurnChanged") && e["state"] == "completed")); assert!(all.iter().rfind(|e| is(e, "SettingSet") && e["key"] == format!("ask.last.{T1}")).unwrap()["value"] == "", "the turn that read it is over");
    for (n, times) in [(saved, 1), (begun, 1), (end, 0)] {
        let (h2, a2, s2) = on(&format!("lost-{n}"), &text(&hub, n)).await;
        if times == 1 { ended(&h2, n, T1).await; } tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!((runs(&log_from(&h2, n).await, T1), given(&s2, "nothing was done")), (times, times), "line {n}"); a2.shutdown();
    }
    // told not to go on after a restart: the note waits for the person's next message
    let off = json!({"$":"SettingSet","key":"restart.continue","value":"off","at":1700000022});
    let (h3, a3, s3) = on("lost-off", &format!("{log}{off}\n")).await; tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(given(&s3, "nothing was done"), 0); let n = len(&h3).await;
    rpc(&h3, "turn.start", json!({"thread":T1,"text":"go on"})).await; ended(&h3, n, T1).await; assert_eq!(given(&s3, "nothing was done"), 1); a3.shutdown();
}

/// The person's words end their hold on the thread's browser page at once: a message (not the hub's own retry), an answered question.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_or_an_answer_gives_the_browser_page_back() {
    let (hub, ag, _sd) = codex_start("page-back").await;
    crate::term::browser::start(&hub);
    let br = crate::term::browser::get(&hub).unwrap();
    let take = json!({"bot":T1,"op":"takeover"});
    assert_eq!(rpc(&hub, "bots.browser", take.clone()).await["ok"], true);
    assert_eq!(br.drive_of(T1).await, "takeover");
    let from = len(&hub).await;
    assert_eq!(
        rpc(&hub, "turn.start", json!({"thread":T1,"text":"go on"})).await["ok"],
        true
    );
    assert_eq!(br.drive_of(T1).await, "");
    let ev = until(&hub, from, 20, |ev| {
        ev.iter().any(|e| turn_is(e, "completed"))
    })
    .await;
    let said = ev
        .iter()
        .filter(|e| is(e, "MessagePosted") && e["role"] == "user")
        .count();
    assert_eq!(said, 1, "only the person's own message: {ev:?}");

    let id = receipt(&ag, "ask_user", json!({"question":"Which port?","options":["USB-C","Micro"]})).await;
    assert_eq!(rpc(&hub, "bots.browser", take).await["ok"], true);
    assert_eq!(br.drive_of(T1).await, "takeover");
    ag.answer(&id, "USB-C").await.unwrap();
    assert_eq!(br.drive_of(T1).await, "");
    ag.shutdown();
}

/// A full disk: an answer the log did not take is refused, the card stays open and no agent hears of it. Sent again once there is space it is stored and told, once.
/// An idle thread; a running turn of Codex, where it waits; a dismissal; and a question whose agent waits for the answer itself.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_the_log_did_not_take_leaves_the_card_open_and_is_told_once_when_sent_again() {
    let (hub, ag, sd) = on("ans-full", "").await; let full = |on: bool| hub.fail_writes.store(on, Relaxed);
    let (idle, busy, gone) = (card(&ag, T1, "Which port?").await, card(&ag, T2, "Which fuse?").await, card(&ag, T1, "Which case?").await);
    assert_eq!(rpc(&hub, "turn.start", json!({"thread":T2,"text":"hang on"})).await["ok"], true); wait_file(&sd.join("pid")).await;
    let from = len(&hub).await; full(true);
    for (id, words) in [(&idle, "zq words"), (&busy, "zq words"), (&gone, "")] { assert_eq!(ag.answer(id, words).await, Err(NOT_STORED.to_string())) }
    full(false);
    assert_eq!(len(&hub).await, from); for id in [&idle, &busy, &gone] { assert!(ag.world().await.asks.contains_key(id)) }
    tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!((given(&sd, "zq words"), given(&sd, "dismissed this question")), (0, 0)); assert!(!ag.world().await.running(T1));
    for _ in 0..2 { ag.answer(&idle, "zq words").await.unwrap(); ag.answer(&busy, "zq words").await.unwrap(); }
    let ev = ended(&hub, from, T1).await; assert_eq!((closes(&ev, &idle), closes(&ev, &busy), closes(&ev, &gone), runs(&ev, T1)), (1, 1, 0, 1), "{ev:?}");
    assert_eq!(given(&sd, &format!("(request {idle})")), 1); assert_eq!(hub.setting(&format!("ride.{T2}")).await.unwrap_or_default().matches(&format!("(request {busy})")).count(), 1, "it waits for the running turn");
    ag.shutdown();
}
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_the_log_did_not_take_is_not_given_to_a_running_claude_turn_nor_to_an_agent_that_waits_for_it() {
    let sd = dir("ans-mid-bin"); script(&sd, "claude", &RECORDS.replace("read l;", "read -r l;").replace("echo \"$l\"", "printf '%s\\n' \"$l\"")); // (an answer's line has quotes in quotes)
    let ask = json!({"$":"AskOpened","id":"q-own","thread":T1,"kind":"input","tool":"request_user_input","detail":"Which one?","options":"","at":5}).to_string() + "\n";
    let (hub, ag, _h, _w) = start("ans-mid", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    rpc(&hub, "turn.start", json!({"thread":T1,"text":"zq first"})).await; lines_at_least(&sd, 1).await; let id = card(&ag, T1, "Which port?").await;
    hub.commit(&serde_json::from_str(&ask).unwrap()).await.unwrap(); let (tx, mut rx) = tokio::sync::oneshot::channel(); ag.parked.lock().unwrap().insert("q-own".into(), mcp::Parked { thread: T1.into(), tx });
    hub.fail_writes.store(true, Relaxed); for q in [id.as_str(), "q-own"] { assert_eq!(ag.answer(q, "zq words").await, Err(NOT_STORED.to_string())) } hub.fail_writes.store(false, Relaxed);
    tokio::time::sleep(Duration::from_millis(300)).await; assert_eq!(user_lines(&sd).len(), 1); assert!(rx.try_recv().is_err());
    for _ in 0..2 { for q in [id.as_str(), "q-own"] { ag.answer(q, "zq words").await.unwrap() } }
    let l = lines_at_least(&sd, 2).await; assert_eq!(l.len(), 2, "{l:?}"); assert!(l[1].to_string().contains("zq words")); assert_eq!(rx.await.unwrap(), "zq words"); assert!(ag.world().await.asks.is_empty()); ag.shutdown();
}
/// A paused browser task goes on only with an answer that was kept: the risky step is not taken while the person reads that their yes was not saved.
#[tokio::test(flavor = "multi_thread")]
async fn a_paused_browser_task_does_not_go_on_with_an_answer_the_log_did_not_take() {
    let (hub, ag, _sd) = codex_start("pause-full").await; crate::term::browser::start(&hub); let d = crate::term::driver::get(&hub).unwrap();
    let (ok, e) = d.tool(T1, "task_save", &json!({"slug":"pay","name":"Pay","steps":[{"n":1,"do":"navigate","url":"https://x.test"}]})).await; assert!(ok, "{e}");
    let (ok, r) = d.tool(T1, "task_run", &json!({"slug":"pay"})).await; assert!(ok, "{r}"); let from = len(&hub).await;
    let (d2, run) = (d.clone(), r["run"].clone()); let paused = tokio::spawn(async move { d2.tool(T1, "task_pause", &json!({"run":run,"n":1,"kind":"purchase","question":"Pay?","risky":true})).await });
    let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| is(e, "AskOpened"))).await; let id = ev.iter().find(|e| is(e, "AskOpened")).unwrap()["id"].as_str().unwrap().to_string();
    hub.fail_writes.store(true, Relaxed); assert_eq!(ag.answer(&id, "confirm").await, Err(NOT_STORED.to_string())); hub.fail_writes.store(false, Relaxed);
    tokio::time::sleep(Duration::from_millis(300)).await; assert!(!paused.is_finished() && ag.world().await.asks.contains_key(&id));
    ag.answer(&id, "confirm").await.unwrap(); let (ok, t) = paused.await.unwrap(); assert!(ok && t.as_str().unwrap().starts_with("The person confirmed"), "{t}"); assert!(ag.world().await.asks.is_empty()); ag.shutdown();
}
