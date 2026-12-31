//! An approval with a time limit ends at its time: in the turn that runs, and on a hub started again.
use super::*;
use crate::present::bot_tasks::{save_timebox_grant, ApprovalScopeKind, PersonalApprovalGrant};

fn until_ms(at: u64) -> PersonalApprovalGrant {
    PersonalApprovalGrant { id: "pgr-one".into(), thread: T1.into(), tool: "Bash".into(), project: None, scope: ApprovalScopeKind::UntilTime, created_at_ms: 1, expires_at_ms: Some(at), revoked: false, revoked_at_ms: None }
}
/// The agent asks to run a command: true when it is let through, false when the person is asked.
async fn let_through(hub: &Arc<Hub>, ag: &Arc<Agents>) -> bool {
    let from = len(hub).await; let ag2 = ag.clone();
    let call = tokio::spawn(async move { rpc_mcp(&ag2, T1, "", "tools/call", json!({"name":"permission_prompt","arguments":{"tool_name":"Bash","input":{"command":"ls"}}})).await.1 });
    let ev = until(hub, from, 5, |ev| call.is_finished() || ev.iter().any(|e| is(e, "AskOpened"))).await;
    let asked = ev.iter().any(|e| is(e, "AskOpened") && e["tool"] == "Bash");
    if asked { call.abort(); return false }
    let r = call.await.unwrap(); assert!(r.to_string().contains("allow"), "{r}"); true
}

#[tokio::test(flavor = "multi_thread")] async fn an_approval_with_a_time_limit_ends_in_a_running_turn_and_after_a_restart() {
    let sd = dir("ta-bin"); perf_standin(&sd, 1);
    let (hub, ag, home, _w) = start("ta", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let end = crate::hub::now_ms() + 4000; save_timebox_grant(&home, &until_ms(end)).unwrap();
    assert!(let_through(&hub, &ag).await, "within its time");
    tokio::time::sleep(Duration::from_millis((end + 50).saturating_sub(crate::hub::now_ms()))).await;
    assert!(!let_through(&hub, &ag).await, "its time is over: the same turn is asked again");
    ag.shutdown();
    // another hub that finds the same file: over is over, and one still in its time holds
    let (hub, ag, home2, _w) = start("ta2", |w| base_log(w, 1, ""), |_| Cli::standin(&sd)).await;
    let (from, to) = (crate::present::bot_tasks::approval_grants_path(&home), crate::present::bot_tasks::approval_grants_path(&home2));
    std::fs::create_dir_all(to.parent().unwrap()).unwrap(); std::fs::copy(from, to).unwrap();
    assert!(!let_through(&hub, &ag).await, "over before the restart");
    save_timebox_grant(&home2, &until_ms(crate::hub::now_ms() + 60_000)).unwrap(); assert!(let_through(&hub, &ag).await);
    ag.shutdown();
}
