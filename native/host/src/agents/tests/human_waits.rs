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
    assert!(ag.parked.lock().unwrap().contains_key(&id));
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

#[tokio::test]
async fn dismissing_a_receipt_does_not_start_a_turn() {
    let (hub, ag, _sd) = codex_start("dismiss-choice").await;
    let id = receipt(&ag, "ask_user", json!({"question":"Which folder?"})).await;
    assert!(ag.pending_result(T1));
    ag.answer(&id, "").await.unwrap();
    wait_for_release(&ag).await;
    assert!(ag.parked.lock().unwrap().is_empty());
    assert!(!ag.world().await.asks.contains_key(&id));
    assert!(!log_from(&hub, 0)
        .await
        .iter()
        .any(|e| turn_is(e, "running")));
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
async fn stopping_during_setup_prevents_late_publication() {
    let (_hub, ag, _sd) = codex_start("stop-setup").await;
    let prompt = mcp::Prompt::new(&ag, T1);
    ag.interrupt(T1).await.unwrap();
    assert!(prompt.publishing().await.is_err());
    assert!(mcp::Prompt::new(&ag, T1).publishing().await.is_ok());
    ag.shutdown();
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
    }
    assert!(ag.driver_asks.lock().unwrap().is_empty());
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
async fn full_actor_mailbox_keeps_the_card_open_until_the_verdict_fits() {
    use futures_util::FutureExt;
    let (hub, ag, _sd) = codex_start("answer-backpressure").await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    ag.actors.lock().unwrap().insert(T1.into(), tx.clone());
    let full = tx.reserve().await.unwrap();
    let id = "q-full";
    ag.driver_asks.lock().unwrap().insert(id.into(), T1.into());
    hub.commit(&json!({"$":"AskOpened","id":id,"tool":"Bash","thread":T1,
        "detail":"ls","options":"","kind":"approval","at":now_s()}))
        .await
        .unwrap();
    let mut answer = Box::pin(ag.answer(id, "accept"));
    assert!(answer.as_mut().now_or_never().is_none());
    assert!(ag.world().await.asks.contains_key(id));
    drop(full);
    answer.await.unwrap();
    assert!(
        matches!(rx.try_recv(), Ok(Cmd::Answer { ask, answer }) if ask == id && answer == "accept")
    );
    assert!(!ag.world().await.asks.contains_key(id));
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
