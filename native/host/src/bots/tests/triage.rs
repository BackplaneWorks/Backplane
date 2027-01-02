//! Mail slice 3 against a real Hub on a temp home: what a filed mail does next, what a run's end owes, the funnel, the uberbot's routines. Stand-ins only: a turn is events the test commits.
use super::*;
use crate::agents::mailroom::{Funnel, Mailroom};
use crate::bots::mail::{funnel::Room, tools::{lists, MailTools}, escalate::disposition_key};
use crate::agents::mcp::ToolSet;

pub(super) async fn uber(name: &str) -> (crate::hub::TestHub, Arc<Bots>, Arc<Rec>, String, String) {
    let (hub, bots, rec) = start(&format!("parity-{name}"), "").await;
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; let bub = r["bot"].as_str().unwrap().to_string();
    until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().any(|e| e["$"] == "WorktreeSet")).await;
    let th = log(&hub).iter().find(|e| e["$"] == "BotSet").unwrap()["thread"].as_str().unwrap().to_string();
    hub.commit(&json!({"$":"SettingSet","key":"machine.id","value":"m1","at":1})).await.unwrap();
    assert!(bots.uber_init(now_s()).await > 0);
    (hub, bots, rec, bub, th)
}
pub(super) fn runs(hub: &Arc<Hub>) -> Vec<Value> { log(hub).into_iter().filter(|e| e["$"] == "RunSet").collect() }
/// every reaction the mailroom owes the log so far is done (`Bots::idle`): what a check reads next is final, and a check that nothing happened has seen the work that could have done it end
pub(super) async fn settle(b: &Bots) { b.idle().await }
/// what an agent's turn leaves in the log; the mailroom answers from the log, as it does for a real one
async fn turn(hub: &Arc<Hub>, th: &str, end: &str) { turn_said(hub, th, end, "worked on it").await }
pub(super) async fn turn_said(hub: &Arc<Hub>, th: &str, end: &str, text: &str) {
    hub.commit_many(&[json!({"$":"TurnChanged","thread":th,"state":"running","at":now_s()})]).await.unwrap();
    hub.commit_many(&[json!({"$":"MessagePosted","thread":th,"msg":format!("a{}", hub.store.len()),"role":"assistant","text":text,"at":now_s()}), json!({"$":"TurnChanged","thread":th,"state":end,"at":now_s()})]).await.unwrap();
}
pub(super) async fn running(hub: &Arc<Hub>, th: &str) { hub.commit(&json!({"$":"TurnChanged","thread":th,"state":"running","at":now_s()})).await.unwrap(); }
pub(super) async fn end(hub: &Arc<Hub>, th: &str, st: &str) { hub.commit(&json!({"$":"TurnChanged","thread":th,"state":st,"at":now_s()})).await.unwrap(); }
async fn routine(hub: &Arc<Hub>, bot: &str, id: &str) { assert_eq!(rpc(hub, "bots.routine", json!({"bot":bot,"routine":id,"name":id,"schedule":"daily 09:30","prompt":"go"})).await["ok"], true); assert_eq!(rpc(hub, "bots.routine_run", json!({"routine":id})).await["ok"], true); }
pub(super) fn setting_of(hub: &Arc<Hub>, k: &str) -> String { log(hub).iter().rev().find(|e| e["$"] == "SettingSet" && e["key"] == k).map_or(String::new(), |e| e["value"].as_str().unwrap().to_string()) }
fn origin(f: &str, k: &str, r: &str) -> (String, String, String) { (f.into(), k.into(), r.into()) }

#[tokio::test] async fn overdue_uberbot_routines_fire_once_each_never_a_backlog_per_missed_minute() {
    // the machine slept ten hours through two hourly routines of the uberbot: each fires once, each with its own op, and no later minute of that hour fires anything
    let (hub, bots, _r, bub, _) = uber("backlog").await;
    for id in ["ra", "rb"] { assert_eq!(rpc(&hub, "bots.routine", json!({"bot":bub,"routine":id,"name":id,"schedule":"@hourly","prompt":"go"})).await["ok"], true) }
    let wake = (now_s() + 36000) / 3600 * 3600 + 60; // a minute past an hour, ten slots later
    assert_eq!(bots.tick_at(wake).await, 2, "two routines overdue by ten slots each: one firing each");
    for m in 1..30 { assert_eq!(bots.tick_at(wake + m * 60).await, 0, "minute {m} after the wake fires nothing") }
    let l = log(&hub);
    assert_eq!(l.iter().filter(|e| e["$"] == "RoutineFired").count(), 2);
    let ops: Vec<&Value> = l.iter().filter(|e| e["$"] == "UberOp" && e["op"].as_str().unwrap_or("").contains("\"fired\"")).collect(); assert_eq!(ops.len(), 2, "one fired op a slot");
    assert_ne!(ops[0]["n"], ops[1]["n"], "the second routine of a tick decides on the first's op count");
    { let w = bots.world().await; let me = w.me(); assert_eq!(w.vv(&w.uid(), &me), ops[1]["n"].as_u64().unwrap(), "both ops were taken by the fold"); }
    settle(&bots).await;
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "MailPosted" && e["kind"] == "routine").count(), 2, "filed once each");
    assert_eq!(bots.tick_at(wake + 3700).await, 2, "the next slot fires once more");
}

#[tokio::test] async fn a_run_that_ends_without_a_receipt_goes_to_a_private_lane_once_and_the_lane_is_cut_back_to_the_owner() {
    let (hub, bots, rec, bub, chat) = uber("lane").await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    let run = runs(&hub)[0].clone(); let th = run["thread"].as_str().unwrap().to_string(); let input = run["mail"].as_str().unwrap().to_string();
    turn(&hub, &th, "completed").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet").count() == 2).await; settle(&bots).await;
    let lane = runs(&hub)[1]["thread"].as_str().unwrap().to_string(); assert!(lane.starts_with(&format!("mailcoord-{bub}-")), "{lane}");
    assert_eq!(setting_of(&hub, &format!("run.forwarded.{th}")), input);
    assert_eq!(setting_of(&hub, &format!("mail.private.owner.{lane}")), bub);
    assert_eq!(setting_of(&hub, &format!("mail.private.input.{lane}")), input);
    let rides = rec.rides.lock().unwrap().clone(); assert_eq!(rides.len(), 1); assert_eq!(rides[0].0, lane); assert_eq!(rides[0].1, format!("triage:{input}")); assert!(rides[0].2.contains("<private_mailroom_turn") && rides[0].2.contains(&input));
    assert!(rec.got.lock().unwrap().iter().all(|g| g.0 != chat), "never the person's conversation");
    // the back office is cut off before it told anyone: its owner takes the note over, once
    turn(&hub, &lane, "failed").await; settle(&bots).await; turn(&hub, &lane, "failed").await; settle(&bots).await;
    let rides = rec.rides.lock().unwrap().clone(); assert_eq!(rides.len(), 2, "{rides:?}"); assert_eq!(rides[1].0, chat); assert_eq!(rides[1].1, format!("lost:{lane}"));
    assert_eq!(runs(&hub).len(), 2, "no lane starts another");
}

#[tokio::test] async fn a_disposed_input_needs_nothing_more_and_the_queue_goes_on() {
    let (hub, bots, _r, bub, _) = uber("dispose").await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    let run = runs(&hub)[0].clone(); let th = run["thread"].as_str().unwrap().to_string(); let input = run["mail"].as_str().unwrap().to_string();
    running(&hub, &th).await; settle(&bots).await;
    // a second firing while the run is live waits in the queue, unbound to it
    assert_eq!(rpc(&hub, "bots.routine_run", json!({"routine":"r1"})).await["ok"], true); settle(&bots).await;
    assert_eq!(runs(&hub).len(), 1); let key = format!("triage.queue.{}", serde_json::to_string(&json!([bub, "routine:r1"])).unwrap()); assert_ne!(setting_of(&hub, &key), "[]");
    let bad = bots.mail_tool(&th, "mail_dispose", &json!({"input":"nope","mode":"done","reason":"x"})).await; assert!(!bad.0); assert_eq!(bad.1["current_input"], input.as_str());
    let extra = bots.mail_tool(&th, "mail_dispose", &json!({"input":input,"mode":"done","reason":"x","more":"y"})).await; assert!(!extra.0, "no other fields");
    let e = extra.1["error"].as_str().unwrap(); assert!(e.contains("input, mode") && e.contains("more"), "the refusal names what was sent: {e}");
    let ok = bots.mail_tool(&th, "mail_dispose", &json!({"input":input,"mode":"done","reason":"routine status"})).await; assert!(ok.0, "{ok:?}"); assert_eq!(ok.1["state"], "handled"); assert_eq!(ok.1["next_input"], "");
    let again = bots.mail_tool(&th, "mail_dispose", &json!({"input":input,"mode":"done","reason":"routine status"})).await; assert_eq!(again.1["state"], "already handled");
    assert!(!setting_of(&hub, &disposition_key(&th, &input)).is_empty());
    end(&hub, &th, "completed").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet").count() == 2).await; settle(&bots).await;
    let next = runs(&hub)[1].clone(); assert!(next["thread"].as_str().unwrap().starts_with("run"), "the waiting input is a fresh run, no back office"); assert_ne!(next["mail"], run["mail"]);
    assert_eq!(setting_of(&hub, &key), "[]");
    assert!(!log(&hub).iter().any(|e| e["$"] == "ThreadCreated" && e["id"].as_str().unwrap().starts_with("mailcoord-")));
}

#[tokio::test] async fn a_mail_run_has_its_three_tools_loaded_up_front_and_no_other_thread_does() {
    let (hub, bots, _r, bub, chat) = uber("loaded").await;
    let loaded = |th: &str| -> Vec<String> { MailTools(bots.clone()).list(th).iter().filter(|t| t["_meta"]["anthropic/alwaysLoad"] == true).map(|t| t["name"].as_str().unwrap().to_string()).collect() };
    let listed = |th: &str| -> Vec<String> { MailTools(bots.clone()).list(th).iter().map(|t| t["name"].as_str().unwrap().to_string()).collect() };
    // with the mailroom on every thread lists `decide` and `escalate`: only the run has them loaded
    hub.commit(&json!({"$":"SettingSet","key":"mail.on","value":"on","at":1})).await.unwrap(); settle(&bots).await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    let run = runs(&hub)[0]["thread"].as_str().unwrap().to_string();
    running(&hub, &run).await; settle(&bots).await;
    assert_eq!(loaded(&run), ["decide", "escalate", "mail_dispose"]);
    for th in [chat.as_str(), "an-ordinary-thread"] {
        assert!(listed(th).contains(&"decide".to_string()), "{th} lists it: {:?}", listed(th));
        assert!(loaded(th).is_empty(), "{th}: {:?}", loaded(th));
    }
}

#[tokio::test] async fn a_stop_holds_the_queue_with_the_input_at_its_front_and_a_restart_cut_does_not() {
    let (hub, bots, _r, bub, _) = uber("hold").await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    let run = runs(&hub)[0].clone(); let th = run["thread"].as_str().unwrap().to_string(); let input = run["mail"].as_str().unwrap();
    running(&hub, &th).await; settle(&bots).await;
    let room = Room(Arc::downgrade(&bots)); room.stopping(&th).await;
    end(&hub, &th, "interrupted").await; settle(&bots).await;
    let conv = "routine:r1"; let hold = format!("triage.hold.{}", serde_json::to_string(&json!([bub, conv])).unwrap()); let q = format!("triage.queue.{}", serde_json::to_string(&json!([bub, conv])).unwrap());
    assert_eq!(setting_of(&hub, &hold), th); assert_eq!(setting_of(&hub, &q), serde_json::to_string(&json!([input])).unwrap());
    assert_eq!(runs(&hub).len(), 1, "an interrupted run is not forwarded");
    assert_eq!(rpc(&hub, "bots.routine_run", json!({"routine":"r1"})).await["ok"], true); settle(&bots).await;
    assert_eq!(runs(&hub).len(), 1, "a held conversation starts nothing");
}

#[tokio::test] async fn escalate_starts_a_lane_once_per_key_and_tell_person_publishes_once() {
    let (hub, bots, rec, bub, chat) = uber("tell").await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    let run = runs(&hub)[0].clone(); let th = run["thread"].as_str().unwrap().to_string(); let input = run["mail"].as_str().unwrap().to_string();
    running(&hub, &th).await; settle(&bots).await;
    assert!(!bots.mail_tool(&th, "escalate", &json!({"to":"person","text":"x"})).await.0, "the exact input is required");
    assert!(bots.mail_tool(&th, "escalate", &json!({"to":"person","text":"done","input":input,"key":"ev-1"})).await.0);
    let twice = bots.mail_tool(&th, "mail_dispose", &json!({"input":input,"mode":"done","reason":"escalated"})).await; assert!(twice.0 && twice.1["state"].as_str().unwrap().starts_with("already settled"), "{twice:?}");
    until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet").count() == 2).await; settle(&bots).await;
    let lane = runs(&hub)[1]["thread"].as_str().unwrap().to_string(); running(&hub, &lane).await; settle(&bots).await;
    let names: Vec<String> = MailTools(bots.clone()).list(&lane).iter().map(|t| t["name"].as_str().unwrap().to_string()).collect(); assert!(names.contains(&"tell_person".to_string()) && names.contains(&"mail_context".to_string()), "{names:?}");
    assert!(!bots.mail_tool(&th, "tell_person", &json!({"text":"t","key":"k"})).await.0, "only a live back office publishes");
    assert!(!bots.mail_tool(&lane, "tell_person", &json!({"text":"t","key":"k","x":"y"})).await.0);
    assert!(!bots.mail_tool(&lane, "tell_person", &json!({"text":"The report is in.","key":"ev-1"})).await.0, "no kind, no material: refused"); settle(&bots).await;
    let ask = "The report needs your answer: ship it to the Mac mini first?";
    assert!(!bots.mail_tool(&lane, "tell_person", &json!({"text":ask,"key":"ev-1","kind":"needs_you"})).await.0, "no ref: refused"); settle(&bots).await;
    assert!(!bots.mail_tool(&lane, "tell_person", &json!({"text":ask,"key":"ev-1","kind":"needs_you","ref":"ask:q-tell-1"})).await.0, "no such open ask: refused"); settle(&bots).await;
    hub.commit(&json!({"$":"AskOpened","id":"q-tell-1","thread":th,"kind":"question","tool":"AskUserQuestion","detail":"Ship it to the Mac mini first?","options":"","at":now_s()})).await.unwrap();
    assert!(bots.mail_tool(&lane, "tell_person", &json!({"text":ask,"key":"ev-1","kind":"needs_you","ref":"ask:q-tell-1"})).await.0); settle(&bots).await;
    assert!(bots.mail_tool(&lane, "tell_person", &json!({"text":ask,"key":"ev-1b","kind":"needs_you","ref":"ask:q-tell-1"})).await.0, "said again, another key, the same ask: no second post"); settle(&bots).await;
    let posted: Vec<Value> = log(&hub).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["role"] == "assistant").collect(); assert_eq!(posted.len(), 1, "{posted:?}"); assert_eq!(posted[0]["text"], ask);
    assert!(rec.notes.lock().unwrap().iter().any(|r| r.0 == chat && r.1.starts_with("told:")), "the owner's agent hears what was said");
    assert!(!rec.rides.lock().unwrap().iter().any(|r| r.1.starts_with("told:")), "a tell is a note alone: it starts no turn in the person's conversation");
    assert!(matches!(bots.notify_relay(&lane, &json!({"reason":"r","text":"t"})).await, Some((false, _))), "a back office has only tell_person");
    // the lane's end owes nothing more: it told
    end(&hub, &lane, "failed").await; settle(&bots).await;
    assert!(!rec.rides.lock().unwrap().iter().any(|r| r.1.starts_with("lost:")));
}

#[tokio::test] async fn a_runs_risky_tools_follow_the_charter_and_a_run_asks_no_one() {
    let (hub, bots, _r, bub, _) = uber("charter").await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    let th = runs(&hub)[0]["thread"].as_str().unwrap().to_string(); let room = Room(Arc::downgrade(&bots));
    assert_eq!(room.permit(&th, "Read", &json!({"file_path":"/x"})).await.unwrap()["behavior"], "allow", "not risky: no ask");
    let v = room.permit(&th, "Bash", &json!({"command":"git push"})).await.unwrap(); assert_eq!(v["behavior"], "deny"); assert!(v["message"].as_str().unwrap().contains("private triage charter"));
    assert!(room.permit("t-other", "Bash", &json!({"command":"git push"})).await.is_none(), "any other thread keeps its ask");
    hub.commit(&json!({"$":"CharterSet","bot":bub,"text":"may: tool:deploy_main","by":"bot","at":1})).await.unwrap();
    assert!(room.gate(&th, "deploy_main", &json!({})).await.is_none(), "granted: the call goes on"); settle(&bots).await;
    assert!(log(&hub).iter().any(|e| e["$"] == "DecisionLogged" && e["reason"] == "charter: may: tool:deploy_main"));
    assert_eq!(room.gate(&th, "deploy_restart", &json!({})).await.unwrap().0, false);
}

#[tokio::test] async fn a_private_lane_is_read_only_by_its_owner_and_a_run_works_as_its_bot() {
    let (hub, bots, _r, bub, chat) = uber("reach2").await; let ada = bot(&hub, "ada").await; let at = bots.world().await.bot(&ada).unwrap().thread.clone();
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    let th = runs(&hub)[0]["thread"].as_str().unwrap().to_string(); turn(&hub, &th, "failed").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet").count() == 2).await;
    let lane = runs(&hub)[1]["thread"].as_str().unwrap().to_string(); let room = Room(Arc::downgrade(&bots));
    assert_eq!(room.reach(&at, &lane).await, Some(false), "another bot may not read a back office"); assert_eq!(room.reach(&chat, &lane).await, Some(true));
    assert_eq!(room.reach("t-plain", &at).await, None, "a plain thread goes by its project");
    assert_eq!(room.launcher(&lane).await, chat, "a back office launches as its owner");
    let w = bots.world().await; assert_eq!(w.run_bot(&lane).unwrap().id, bub); assert!(w.managed(&at) && w.managed(&lane)); let l = lists(&w); assert!(l[&chat].contains(&"mail_list"));
}

// ---- the JS hub's own run of the scenario, compared line by line ----

#[tokio::test] async fn a_mention_and_a_webhook_for_the_uberbot_are_filed_and_for_another_bot_delivered() {
    let (hub, bots, rec, bub, chat) = uber("mention").await; let ada = bot(&hub, "ada").await; let at = bots.world().await.bot(&ada).unwrap().thread.clone();
    bots.mentions("t-plain", vec![bub.clone(), ada.clone()], "hello @bub @ada").await; settle(&bots).await;
    let l = log(&hub); let m: Vec<&Value> = l.iter().filter(|e| e["$"] == "MailPosted").collect(); assert_eq!(m.len(), 1, "{m:?}"); assert_eq!(m[0]["to"], format!("bot:{bub}").as_str()); assert_eq!(m[0]["from"], "thread:t-plain");
    assert_eq!(l.iter().filter(|e| e["$"] == "BotWoke").count(), 2);
    let got = rec.got.lock().unwrap().clone(); assert!(got.iter().any(|g| g.0 == at && g.2.starts_with("[the person mentioned you in the thread")), "{got:?}"); assert!(got.iter().all(|g| g.0 != chat));
    bots.mentions(&at, vec![ada.clone()], "@ada").await; settle(&bots).await; assert_eq!(log(&hub).iter().filter(|e| e["$"] == "BotWoke").count(), 2, "never the thread's own bot");
    hub.commit_many(&[json!({"$":"HookSet","id":"h1","bot":bub,"name":"ci","revoked":false,"at":1}), json!({"$":"HookSet","id":"h2","bot":ada,"name":"ci","revoked":false,"at":1})]).await.unwrap();
    assert!(bots.hook_hit("h1", "{\"a\":1}").await); assert!(bots.hook_hit("h2", "{}").await); assert!(!bots.hook_hit("nope", "").await); settle(&bots).await;
    let l = log(&hub); let hook: Vec<&Value> = l.iter().filter(|e| e["$"] == "MailPosted" && e["kind"] == "hook").collect(); assert_eq!(hook.len(), 1); assert_eq!(hook[0]["conv"], "hook:h1"); assert_eq!(hook[0]["want"], "act");
    assert!(rec.got.lock().unwrap().iter().any(|g| g.0 == at && g.2.starts_with("[webhook: ci]")));
    assert_eq!(l.iter().filter(|e| e["$"] == "HookHit").count(), 2);
}

// ---- Done is material (mail/done.rs): a launched thread's finish reaches the person once, near-simultaneous finishes go out together, progress stays quiet ----
/// what the agents lane does with a launched thread's report to the uberbot (`launch_tell` → the funnel)
pub(super) async fn report(bots: &Arc<Bots>, chat: &str, from: &str, kind: &str, text: &str) {
    let msg = format!("t:{from}:lr-{}", rand_n()); let o = origin(from, kind, "");
    assert!(matches!(Room(Arc::downgrade(bots)).funnel("user", chat, &msg, text, &o, "", &[]).await, Funnel::Filed(Ok(()))), "filed for the uberbot");
}
fn rand_n() -> u64 { static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1); N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) }
/// the assistant lines the person's Bub chat shows: in the uberbot's conversation, not left out as a backend turn's reply
fn shown_lines(hub: &Arc<Hub>, chat: &str) -> Vec<String> {
    let rows: Vec<Value> = log(hub).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat).collect();
    let hid = crate::present::thread::backend_replies(rows.iter().map(|e| (e["msg"].as_str().unwrap(), true, e["role"].as_str().unwrap(), match e["personTurn"].as_bool() { Some(true) => "turn:person", Some(false) => "turn:backend", None => "" }, e["text"].as_str().unwrap())), crate::present::thread::Turnk { backend: true, ..Default::default() });
    rows.iter().filter(|e| e["role"] == "assistant" && !hid.contains(e["msg"].as_str().unwrap()) && !crate::present::thread::hidden(true, e["msg"].as_str().unwrap(), "assistant", e["text"].as_str().unwrap())).map(|e| e["text"].as_str().unwrap().to_string()).collect()
}
/// the collected updates go out: the tick a while after the hold, `after` seconds from now
async fn flush(bots: &Arc<Bots>, after: u64) { settle(bots).await; bots.done_tick_at(now_s() + after).await; settle(bots).await }
const HELD: u64 = crate::bots::mail::gate::HOLD + 1;
/// a thread of the person's, or one another thread is made to own by the events after it
pub(super) fn th(id: &str, title: &str) -> Value { json!({"$":"ThreadCreated","id":id,"project":"","title":title,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}) }
fn triage_ends(hub: &Arc<Hub>) -> Vec<String> { log(hub).iter().filter(|e| e["$"] == "MailPosted").filter_map(|e| crate::bots::mail::done::triage_end_thread_of_id(e["id"].as_str().unwrap())).collect() }
/// GitHub's word, in a test: this ref is merged or published
fn verified(r: &str) { let r = crate::bots::mail::gate::Ref::parse(r).unwrap(); crate::bots::mail::gate::test_verified().lock().unwrap().insert(r.key()); }
pub(super) fn lanes(hub: &Arc<Hub>, bub: &str) -> Vec<String> { runs(hub).iter().filter_map(|r| r["thread"].as_str().filter(|t| t.starts_with(&format!("mailcoord-{bub}-"))).map(str::to_string)).collect() }

/// Spawn a real private escalation lane (`mailcoord-<bub>-...`) via an unresolved routine run for testing `tell_person`.
async fn open_escalation_lane(hub: &Arc<Hub>, bots: &Arc<Bots>, bub: &str, name: &str) -> String {
    let before = lanes(hub, bub).len();
    routine(hub, bub, name).await;
    until(hub, |l| l.iter().filter(|e| e["$"] == "RunSet").count() > before).await;
    settle(bots).await;
    let run = runs(hub).into_iter().rev().find(|r| r["thread"].as_str().is_some_and(|t| t.starts_with("run"))).unwrap()["thread"].as_str().unwrap().to_string();
    turn(hub, &run, "completed").await;
    until(hub, |l| l.iter().filter(|e| e["$"] == "RunSet" && e["thread"].as_str().unwrap_or("").starts_with(&format!("mailcoord-{bub}-"))).count() > before).await;
    settle(bots).await;
    let lane = lanes(hub, bub).pop().unwrap();
    running(hub, &lane).await;
    settle(bots).await;
    lane
}

#[tokio::test] async fn mcp_oauth_stays_out_of_uberbot_mail_and_live_state() {
    let (hub, bots, _, _, chat) = uber("oauth-quiet").await;
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"Board","root":"/w","at":1}),
        json!({"$":"ThreadCreated","id":"worker","project":"p1","title":"Worker","provider":"antigravity","model":"","at":1}),
        json!({"$":"RoomSet","id":"r1","kind":"swarm","name":"Placement","project":"p1","members":"thread:worker\nthread:peer","by":chat,"state":"","at":2}),
        json!({"$":"AskOpened","id":"mcp-auth-docs-1","thread":"worker","kind":"input","tool":"mcp_oauth:docs","detail":"Sign in to docs","options":"","at":now_s()}),
    ]).await.unwrap();
    settle(&bots).await;
    assert!(!log(&hub).iter().any(|e| e["$"] == "MailPosted" && e["id"] == "triage-ask:mcp-auth-docs-1"));
    assert!(runs(&hub).is_empty() && shown_lines(&hub, &chat).is_empty());
    {
        let w = bots.world().await;
        assert!(w.asks["mcp-auth-docs-1"].2);
        assert!(!w.ask_text.contains_key("mcp-auth-docs-1"));
    }
    hub.commit(&json!({"$":"AskOpened","id":"q-worker","thread":"worker","kind":"question","tool":"ask_user","detail":"Which connector?","options":"","at":now_s()})).await.unwrap();
    settle(&bots).await;
    assert!(log(&hub).iter().any(|e| e["$"] == "MailPosted" && e["id"] == "triage-ask:q-worker"));
}

/// A triage run's own question is nobody's to answer once its turn is over: it is closed unanswered, and no later brief quotes it. A source worker's stays open and quoted.
#[tokio::test] async fn a_triage_runs_own_question_ends_with_its_turn_and_is_in_no_later_brief() {
    let (hub, bots, rec, bub, _) = uber("run-ask").await;
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"Board","root":"/w","at":1}),
        json!({"$":"ThreadCreated","id":"worker","project":"p1","title":"Worker","provider":"claude","model":"","at":1}),
        json!({"$":"AskOpened","id":"q-worker","thread":"worker","kind":"input","tool":"ask_user","detail":"Which connector?","options":"","at":now_s(),"wake":true}),
    ]).await.unwrap();
    settle(&bots).await;
    let run = runs(&hub)[0]["thread"].as_str().unwrap().to_string(); running(&hub, &run).await;
    hub.commit_many(&[json!({"$":"AskOpened","id":"q-run","thread":run,"kind":"input","tool":"ask_user","detail":"The $tidy skill was invoked with no text","options":"","at":now_s(),"wake":true}), json!({"$":"PendingChanged","thread":run,"count":1,"at":now_s()})]).await.unwrap();
    settle(&bots).await;
    let closed = |id: &str| log(&hub).iter().filter(|e| e["$"] == "AskClosed" && e["id"] == id).cloned().collect::<Vec<_>>();
    assert!(closed("q-run").is_empty(), "its turn still runs");
    let (before, had) = (rec.got.lock().unwrap().len(), runs(&hub).iter().filter(|r| r["thread"].as_str().unwrap().starts_with("run")).count());
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet" && e["thread"].as_str().unwrap().starts_with("run")).count() > had).await; settle(&bots).await;
    let briefs: Vec<String> = rec.got.lock().unwrap()[before..].iter().filter(|g| g.2.contains("<live_state>")).map(|g| g.2.clone()).collect();
    assert!(!briefs.is_empty() && briefs.iter().all(|b| b.contains("worker needs you: ask_user Which connector?") && !b.contains("$tidy")), "{briefs:?}");
    end(&hub, &run, "completed").await; settle(&bots).await;
    let c = closed("q-run"); assert_eq!(c.len(), 1); assert_eq!(c[0]["answer"], "", "closed, not answered");
    assert_eq!(log(&hub).iter().rev().find(|e| e["$"] == "PendingChanged" && e["thread"] == run.as_str()).unwrap()["count"], 0);
    assert!(closed("q-worker").is_empty(), "a worker's question is the person's");
}
/// Questions that runs of an earlier hub left open are closed at the next start, and nobody else's: not a worker's, not a private lane's, not a run's whose turn goes on.
#[tokio::test] async fn questions_of_runs_that_are_over_are_closed_at_the_next_start() {
    let (hub, bots, _, bub, _) = uber("run-ask-old").await;
    let lane = format!("mailcoord-{bub}-turn1");
    let mut evs = vec![json!({"$":"ProjectCreated","id":"p1","title":"Board","root":"/w","at":1})];
    for (th, st) in [("run1-1", "completed"), ("run1-2", "failed"), ("run1-3", "running"), (lane.as_str(), "completed"), ("worker", "completed")] {
        evs.push(json!({"$":"ThreadCreated","id":th,"project":"","title":th,"provider":"claude","model":"","at":1}));
        if th != "worker" { evs.push(json!({"$":"RunSet","thread":th,"bot":bub,"conv":format!("c-{th}"),"mail":"m1","at":1})) }
        evs.push(json!({"$":"TurnChanged","thread":th,"state":st,"at":2}));
    }
    hub.commit_many(&evs).await.unwrap(); settle(&bots).await;
    let asks: Vec<Value> = ["run1-1", "run1-2", "run1-3", lane.as_str(), "worker"].iter().map(|th| json!({"$":"AskOpened","id":format!("q-{th}"),"thread":th,"kind":"input","tool":"ask_user","detail":"what?","options":"","at":3,"wake":true})).collect();
    hub.commit_many(&asks).await.unwrap(); settle(&bots).await;
    bots.run_recover(&[]).await; settle(&bots).await;
    let mut closed: Vec<String> = log(&hub).iter().filter(|e| e["$"] == "AskClosed").map(|e| { assert_eq!(e["answer"], ""); e["id"].as_str().unwrap().to_string() }).collect(); closed.sort();
    assert_eq!(closed, ["q-run1-1", "q-run1-2"]);
}

#[tokio::test] async fn swarm_peer_turns_stay_private_but_the_room_synthesis_and_real_asks_get_through() {
    let (hub, bots, rec, _, chat) = uber("peer-quiet").await;
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"Board","root":"/w","at":1}),
        json!({"$":"ThreadCreated","id":"t-peer","project":"p1","title":"Peer","provider":"claude","model":"","at":1}),
        json!({"$":"RoomSet","id":"r1","kind":"swarm","name":"Placement","project":"p1","members":"thread:t-peer\nthread:t-other","by":chat,"state":"","at":2}),
        json!({"$":"ThreadLaunched","id":"t-peer","by":"t-lead","report":false,"at":2}),
    ]).await.unwrap();
    for (state, reply) in [("completed", "Waiting for the candidate routing results"), ("completed", "Exported the final board."), ("failed", "Tool failed")] {
        turn_said(&hub, "t-peer", state, reply).await;
        settle(&bots).await;
    }
    report(&bots, &chat, "t-peer", "launch", &crate::agents::launch::note("t-peer", "Peer", "completed", "Landed on main.")).await;
    settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty() && runs(&hub).is_empty());
    assert!(bots.owner_records().await.is_empty());
    let (ok, v) = bots.tool_call("t-peer", "room_post", &json!({"room":"r1","tags":["synthesis"],"text":"Chosen routing passes DRC."})).await;
    assert!(ok && v["held"] != true, "{v}");
    // the swarm's end files its result from a task of its own, which `settle` does not count
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"] == "t:room:r1:end")).await;
    flush(&bots, HELD).await;
    assert!(log(&hub).iter().any(|e| e["push"]["items"][0]["ref"] == "room:r1"));
    turn_said(&hub, "t-peer", "completed", "Synthesis posted.").await;
    settle(&bots).await;
    let lines = shown_lines(&hub, &chat);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("Chosen routing passes DRC."));
    assert_eq!(rec.notes.lock().unwrap().iter().filter(|n| n.0 == chat && n.2.contains("Chosen routing passes DRC.")).count(), 1);
    assert!(!log(&hub).iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-peer:")));
    hub.commit(&json!({"$":"AskOpened","id":"q-peer","thread":"t-peer","kind":"question","tool":"ask_user","detail":"Which connector?","options":"","at":now_s()})).await.unwrap();
    settle(&bots).await;
    assert!(log(&hub).iter().any(|e| e["$"] == "MailPosted" && e["id"] == "triage-ask:q-peer"));
}

// ---- The tell gate (mail/gate.rs; Nov 20, the person: "I'm getting 30 billion KiCad messages, please fix that") ----
const QUIET: [&str; 10] = ["Nothing landed, and your build is unchanged. PR #1361 is pushed and the Integrator runs its checks.",
    "No new results: Integrator has passed my decision to the lanes.", "KiCad: still nothing to try. The macOS first-click fix is written.",
    "PR #1410 passed review and is landing now, but it isn't on main yet.", "The Follow lane's fix build is compiled for Windows and queued with Carbon. No results yet.",
    "PR #1400 is rebased; the Mac mini compile passed. It is not landed yet.", "Still testing the bp.13.3 Mac run on the Mac mini.",
    "Two landings stopped short, both for reasons outside the changes. Nothing was merged.", "PR #1418 is in review with the Integrator.",
    "The Windows freeze probe is written but nothing new has run on bp-win yet."];

#[tokio::test] async fn a_burst_of_twenty_lead_turn_ends_with_no_landing_tells_the_person_nothing() {
    let (hub, bots, _rec, bub, chat) = uber("gate-burst").await;
    let lead = "t1794519048-116";
    for i in 0..20 { report(&bots, &chat, lead, "launch", &crate::agents::launch::note(lead, "Lead: KiCad", "completed", &format!("{}\nRound {i} details.", QUIET[i % QUIET.len()]))).await }
    settle(&bots).await;
    assert!(lanes(&hub, &bub).is_empty(), "a no-change turn-end spawns no lane");
    assert_eq!(shown_lines(&hub, &chat), Vec::<String>::new(), "twenty no-change turn-ends: no message");
    // And on a real private escalation lane, tell_person still refuses no-change chatter and quotes owner prefs.
    hub.commit(&json!({"$":"MemorySaved","bot":bub,"key":"pref.fewer-progress-notes","kind":"pref","text":"Don't send \"still in progress, nothing to try\" updates. Speak only when something lands, finishes, or needs them.","tags":"","at":5})).await.unwrap();
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-quiet").await;
    for (i, k) in ["landed", "release", "needs_you"].iter().cycle().take(20).enumerate() {
        let r = bots.mail_tool(&lane, "tell_person", &json!({"text":format!("KiCad: {}", QUIET[i % QUIET.len()]),"key":format!("k-{i}"),"kind":k})).await;
        assert!(!r.0, "refused: {i} {k}"); assert!(r.1["error"].as_str().unwrap().contains("pref.fewer-progress-notes"), "the refusal quotes the person's rule: {}", r.1);
    }
    end(&hub, &lane, "completed").await; settle(&bots).await;
    assert_eq!(shown_lines(&hub, &chat), Vec::<String>::new(), "nothing told when all tells refused");
}

#[tokio::test] async fn tell_person_from_a_private_lane_collects_landings_into_one_message_and_deduplicates_refs() {
    let (hub, bots, _rec, bub, chat) = uber("gate-three").await;
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-land").await;
    for (i, sha) in ["5f3811dc45", "a5e910b3e", "fdf63299f"].iter().enumerate() {
        let line = format!("Fix {i} landed on main ({sha}); it will be in your next build.");
        let rf = format!("commit:BackplaneWorks/Backplane@{sha}");
        assert!(!bots.mail_tool(&lane, "tell_person", &json!({"text":line,"key":format!("k{i}"),"kind":"landed","ref":rf})).await.0, "unverified commit refused");
        verified(&rf);
        let r = bots.mail_tool(&lane, "tell_person", &json!({"text":line,"key":format!("k{i}"),"kind":"landed","ref":rf})).await;
        assert!(r.0 && r.1["told"] == "batched", "a landing waits for the others: {}", r.1);
        let dup = bots.mail_tool(&lane, "tell_person", &json!({"text":line,"key":format!("k{i}-dup"),"kind":"landed","ref":rf})).await;
        assert!(dup.0 && dup.1["told"] == "already", "same ref deduplicated across keys: {}", dup.1);
    }
    end(&hub, &lane, "completed").await; flush(&bots, HELD).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "three landings, one message: {shown:?}");
    for i in 0..3 { assert!(shown[0].contains(&format!("Fix {i} landed on main")), "{shown:?}") }
}

#[tokio::test] async fn the_mailroom_starts_at_most_its_cap_of_runs_a_minute_and_keeps_the_rest_queued() {
    // the loop breaker: whatever the shape of a new loop, a bot's mailroom starts at most RUN_CAP runs in a minute; the rest of the mail waits, filed
    let cap = crate::bots::mail::route::RUN_CAP;
    let (hub, bots, _r, bub, _) = uber("cap").await;
    let n = cap + 5;
    // each routine is a conversation of its own (an owner runs one input of a conversation at a time), so each could start a run
    for i in 0..n { routine(&hub, &bub, &format!("r{i}")).await }
    settle(&bots).await;
    assert_eq!(runs(&hub).len(), cap, "{n} conversations' inputs in a minute: {cap} runs");
    // The cap covers a rolling 60 seconds, but its notices use clock minutes. A burst can straddle a minute boundary.
    let w = now_s() / 60;
    let key = format!("mail.capped.{bub}");
    let mut seen = std::collections::HashSet::new();
    for e in log(&hub).iter().filter(|e| e["$"] == "SettingSet" && e["key"] == key) {
        let minute = e["at"].as_u64().unwrap() / 60;
        assert_eq!(e["value"], minute.to_string());
        assert!(seen.insert(minute), "duplicate cap notice for minute {minute}");
    }
    let tripped = setting_of(&hub, &key).parse::<u64>().unwrap();
    assert!(seen.contains(&tripped) && (tripped == w || tripped == w - 1), "the trip is recorded for its minute: {tripped}");
    let queued: usize = bots.world().await.settings.entries_with_prefix("triage.queue.").into_iter().map(|(_, v)| serde_json::from_str::<Vec<String>>(&v).map_or(0, |q| q.len())).sum();
    assert_eq!(queued, n - cap, "the mail over the cap waits in the owner's queues, none lost");
    bots.queues_due().await; settle(&bots).await;
    if now_s() / 60 == w { assert_eq!(runs(&hub).len(), cap, "within the same minute the tick starts nothing more") }
}

#[tokio::test] async fn completed_non_pr_deliverable_verifies_thread_state_and_delivers_once() {
    let (hub, bots, _rec, bub, chat) = uber("completed-deliverable").await;
    hub.commit(&json!({"$":"MemorySaved","bot":bub,"key":"pref.fewer-progress-notes","kind":"pref","text":"Speak only when something lands, finishes, or needs them.","tags":"","at":1})).await.unwrap();
    // Create local threads in various states and a launched finished report so we get a live done lane.
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p-fw","title":"Sensor","root":"/tmp/fw","at":1}),
        json!({"$":"ThreadCreated","id":"t-fw-1","project":"p-fw","title":"Build CH32X035 firmware","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"TurnChanged","thread":"t-fw-1","state":"running","at":3}),
        json!({"$":"TurnChanged","thread":"t-fw-1","state":"completed","at":4}),
        json!({"$":"ThreadCreated","id":"t-idle","project":"p-fw","title":"Idle","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":5}),
        json!({"$":"ThreadCreated","id":"t-run","project":"p-fw","title":"Running","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":6}),
        json!({"$":"TurnChanged","thread":"t-run","state":"running","at":7}),
        json!({"$":"ThreadCreated","id":"t-fail","project":"p-fw","title":"Failed","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":8}),
        json!({"$":"TurnChanged","thread":"t-fail","state":"failed","at":9}),
        json!({"$":"ThreadCreated","id":"t-int","project":"p-fw","title":"Interrupted","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":9}),
        json!({"$":"TurnChanged","thread":"t-int","state":"interrupted","at":9}),
        json!({"$":"ThreadCreated","id":"t-ask","project":"p-fw","title":"Asking","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":10}),
        json!({"$":"TurnChanged","thread":"t-ask","state":"completed","at":11}),
        json!({"$":"AskOpened","id":"q-fw","thread":"t-ask","kind":"question","tool":"AskUserQuestion","detail":"Voltage?","options":"","at":12}),
        json!({"$":"ThreadCreated","id":"t-sec","project":"p-fw","title":"Secret ask","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}),
        json!({"$":"TurnChanged","thread":"t-sec","state":"completed","at":12}),
        json!({"$":"SettingSet","key":"secret.ask.k1","value":"{\"thread\":\"t-sec\",\"purpose\":\"key\"}","at":12}),
        json!({"$":"ThreadCreated","id":"t-auth","project":"p-fw","title":"Auth wait","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}),
        json!({"$":"TurnChanged","thread":"t-auth","state":"completed","at":12}),
        json!({"$":"SettingSet","key":"auth.wait.t-auth","value":"1","at":12}),
        json!({"$":"ThreadCreated","id":"t-lim","project":"p-fw","title":"Provider limit","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}),
        json!({"$":"TurnChanged","thread":"t-lim","state":"completed","at":12}),
        json!({"$":"SettingSet","key":"provider.resume.t-lim","value":"123","at":12}),
        json!({"$":"ThreadCreated","id":"t-held","project":"p-fw","title":"Fallback held","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}),
        json!({"$":"TurnChanged","thread":"t-held","state":"completed","at":12}),
        json!({"$":"TurnQueued","thread":"t-held","msg":"fallback:held:1","text":"retry","at":12}),
        json!({"$":"ThreadCreated","id":"t-mon","project":"p-fw","title":"Monitoring","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":13}),
        json!({"$":"TurnChanged","thread":"t-mon","state":"completed","at":14}),
        json!({"$":"WorkSet","thread":"t-mon","kind":"bg","rows":"b1\trunning\tc1\tWatch build\tshell","at":15}),
        json!({"$":"ThreadCreated","id":"t-watch","project":"p-fw","title":"Watching","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":15}),
        json!({"$":"TurnChanged","thread":"t-watch","state":"completed","at":15}),
        json!({"$":"WorkSet","thread":"t-watch","kind":"watch","rows":"w1\trunning\tc1\tWatch job\tshell","at":15}),
        json!({"$":"ThreadCreated","id":"t-ord","project":"p-fw","title":"Order wait","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":15}),
        json!({"$":"TurnChanged","thread":"t-ord","state":"completed","at":15}),
        json!({"$":"SettingSet","key":"order.wait.t-ord","value":"ord-1","at":15}),
        json!({"$":"ThreadCreated","id":"t-task","project":"p-fw","title":"Delegated task","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":15}),
        json!({"$":"TurnChanged","thread":"t-task","state":"completed","at":15}),
        json!({"$":"TaskDelegated","task":"tk-1","parent":"t-task","child":"t-child","depth":1,"at":15}),
        json!({"$":"ThreadCreated","id":"t-del","project":"p-fw","title":"Deleted","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":16}),
        json!({"$":"TurnChanged","thread":"t-del","state":"completed","at":17}),
        json!({"$":"ThreadDeleted","id":"t-del","at":18}),
    ]).await.unwrap();
    // Mirror a far machine `L` with a completed CAD thread and running/monitoring/asking/internal threads.
    hub.mirrors().fold("L", &[
        json!({"$":"ProjectCreated","id":"L~p1","title":"Enclosure","root":"/tmp/cad","at":1}),
        json!({"$":"ThreadCreated","id":"L~t-cad-1","project":"L~p1","title":"Render STEP PDF","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"TurnChanged","thread":"L~t-cad-1","state":"completed","at":3}),
        json!({"$":"ThreadCreated","id":"L~t-run","project":"L~p1","title":"Far running","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":4}),
        json!({"$":"TurnChanged","thread":"L~t-run","state":"running","at":5}),
        json!({"$":"ThreadCreated","id":"L~t-mon","project":"L~p1","title":"Far monitoring","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":6}),
        json!({"$":"TurnChanged","thread":"L~t-mon","state":"completed","at":7}),
        json!({"$":"SettingSet","key":"bg.L~t-mon","value":"b1\trunning\tc1\tWatch\tshell","at":8}),
        json!({"$":"ThreadCreated","id":"L~t-ask","project":"L~p1","title":"Far asking","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":9}),
        json!({"$":"TurnChanged","thread":"L~t-ask","state":"completed","at":10}),
        json!({"$":"AskOpened","id":"L~q1","thread":"L~t-ask","kind":"approval","tool":"Bash","detail":"x","options":"","at":11}),
        json!({"$":"ThreadCreated","id":"L~run123-1","project":"","title":"Internal","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":12}),
        json!({"$":"TurnChanged","thread":"L~run123-1","state":"completed","at":13}),
    ]);

    let lane = open_escalation_lane(&hub, &bots, &bub, "r-deliv").await;
    let key = "deliv-1";

    // Non-completed, missing, waiting, limit-held, monitoring, and internal threads must all be refused.
    for (i, bad_ref) in [
        "thread:t-missing", "thread:t-del", "thread:t-idle", "thread:t-run", "thread:t-fail", "thread:t-int",
        "thread:t-ask", "thread:t-sec", "thread:t-auth", "thread:t-lim", "thread:t-held",
        "thread:t-mon", "thread:t-watch", "thread:t-ord", "thread:t-task",
        &format!("thread:{lane}"), &format!("thread:{chat}"),
        "thread:L~t-run", "thread:L~t-mon", "thread:L~t-ask", "thread:L~run123-1",
    ].iter().enumerate() {
        let r = bots.mail_tool(&lane, "tell_person", &json!({
            "text": "Deliverable finished: firmware build ready.",
            "key": format!("{key}-bad-{i}"),
            "kind": "completed",
            "ref": bad_ref
        })).await;
        assert!(!r.0, "{bad_ref} must be refused: {}", r.1);
    }

    // Progress-chatter wording is still refused even on a genuinely completed thread, and quotes owner rules.
    for (i, chatter) in ["Still waiting on flashing.", "Nothing landed yet for the board.", "In review with the hardware lead."].iter().enumerate() {
        let r = bots.mail_tool(&lane, "tell_person", &json!({
            "text": chatter,
            "key": format!("{key}-chat-{i}"),
            "kind": "completed",
            "ref": "thread:t-fw-1"
        })).await;
        assert!(!r.0, "chatter refused: {chatter}");
        assert!(r.1["error"].as_str().unwrap().contains("pref.fewer-progress-notes"), "{}", r.1);
    }

    // Ending bg/watch/task work allows verification to pass: it joins the batch.
    hub.commit_many(&[
        json!({"$":"WorkSet","thread":"t-mon","kind":"bg","rows":"b1\t\u{1}ended:done\tc1\tWatch build\tshell","at":19}),
        json!({"$":"WorkSet","thread":"t-watch","kind":"watch","rows":"","at":19}),
        json!({"$":"TaskStateSet","task":"tk-1","state":"done","summary":"ok","at":19}),
    ]).await.unwrap();
    let mon_ok = bots.mail_tool(&lane, "tell_person", &json!({
        "text": "Watch build finished cleanly.",
        "key": format!("{key}-mon"),
        "kind": "completed",
        "ref": "thread:t-mon"
    })).await;
    assert!(mon_ok.0 && mon_ok.1["told"] == "batched", "{}", mon_ok.1);
    let task_ok = bots.mail_tool(&lane, "tell_person", &json!({
        "text": "Delegated BOM task finished cleanly.",
        "key": format!("{key}-task"),
        "kind": "completed",
        "ref": "backplane://thread/t-task"
    })).await;
    assert!(task_ok.0 && task_ok.1["told"] == "batched", "backplane://thread/<id> accepted: {}", task_ok.1);

    // A local completed deliverable is taken and deduplicates across keys.
    let fw_msg = "CH32X035 firmware built (firmware.elf, 18.4 KB) and verified on hardware.";
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":fw_msg,"key":key,"kind":"completed","ref":"thread:t-fw-1"})).await;
    assert!(r.0 && r.1["told"] == "batched", "{}", r.1);
    let dup = bots.mail_tool(&lane, "tell_person", &json!({"text":fw_msg,"key":format!("{key}-dup"),"kind":"completed","ref":"thread:t-fw-1"})).await;
    assert!(dup.0 && dup.1["told"] == "already", "same thread ref deduplicated: {}", dup.1);

    // A mirrored one too.
    let cad_msg = "Enclosure STEP PDF render completed on L (output/enclosure.pdf).";
    let r_far = bots.mail_tool(&lane, "tell_person", &json!({"text":cad_msg,"key":format!("{key}-far"),"kind":"completed","ref":"thread:L~t-cad-1"})).await;
    assert!(r_far.0 && r_far.1["told"] == "batched", "{}", r_far.1);

    // A needs_you tell goes at once and takes the collected ones with it.
    hub.commit(&json!({"$":"AskOpened","id":"q-flush","thread":"t-fw-1","kind":"question","tool":"AskUserQuestion","detail":"Flash?","options":"","at":20})).await.unwrap();
    let ask_msg = "Flash the new firmware to the target board now? Your call.";
    let r_ask = bots.mail_tool(&lane, "tell_person", &json!({"text":ask_msg,"key":format!("{key}-ask"),"kind":"needs_you","ref":"ask:q-flush"})).await;
    assert!(r_ask.0 && r_ask.1["told"] == "now", "needs_you never waits for the batch: {}", r_ask.1);
    assert!(log(&hub).iter().any(|e| e["push"]["items"][0]["ref"] == "ask:q-flush" && e["push"]["items"][0]["threadId"] == "t-fw-1"));

    end(&hub, &lane, "completed").await; settle(&bots).await;
    let shown = shown_lines(&hub, &chat);
    assert!(shown.iter().any(|s| s.contains("Watch build finished cleanly.")), "{shown:?}");
    assert!(shown.iter().any(|s| s.contains("Delegated BOM task finished cleanly.")), "{shown:?}");
    assert!(shown.iter().any(|s| s.contains(fw_msg)) && shown.iter().any(|s| s.contains(cad_msg)) && shown.iter().any(|s| s.contains(ask_msg)), "{shown:?}");
}

#[tokio::test] async fn duplicate_completions_for_the_same_thread_are_deduplicated_and_stale_dropped() {
    let (hub, bots, _rec, bub, chat) = uber("dedup-storm").await;
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t-storm","project":"","title":"Quick chat","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-ask","project":"","title":"Ask worker","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();
    hub.mirrors().fold("L", &[
        json!({"$":"ProjectCreated","id":"L~p1","title":"Remote","root":"/tmp/r","at":1}),
        json!({"$":"ThreadCreated","id":"L~t-remote","project":"L~p1","title":"Remote deliverable","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"TurnChanged","thread":"L~t-remote","state":"completed","at":3}),
    ]);

    // 3 duplicate triage-end mails for the same thread with no new turn token emit ONLY 1 push card.
    // An imported owner:[uid,origin,"triage-end:..."] mail is told without a triage run.
    // A stale historical triage-end (> 2 hours old) is claimed and dropped without pushing.
    {
        let w = bots.world().await;
        let o = crate::bots::mail::Origin::new("thread:t-storm", "thread", "");
        let base = now_s();
        for i in 1..=3u64 {
            let msg = format!("triage-end:t-storm:{}", base + i);
            bots.file_operational(&w, base + i, &o, &format!("bot:{bub}"), &format!("Thread completed: Quick chat (backplane://thread/t-storm)\nLatest reply {i}"), &msg, "fyi", vec![]).await.unwrap();
        }
        let imp = format!("owner:[\"u1\",\"m2\",\"triage-end:t-remote:{}\"]", base + 4);
        let o_imp = crate::bots::mail::Origin::new("thread:L~t-remote", "thread", "");
        bots.file_operational(&w, base + 4, &o_imp, &format!("bot:{bub}"), "Thread completed: Remote deliverable (backplane://thread/L~t-remote)\nRemote output ready.", &imp, "fyi", vec![]).await.unwrap();
        let o_old = crate::bots::mail::Origin::new("thread:t-old", "thread", "");
        bots.file_operational(&w, 1_700_000_100, &o_old, &format!("bot:{bub}"), "Thread completed: Old thread (backplane://thread/t-old)\nAncient reply.", "triage-end:t-old:1700000100", "fyi", vec![]).await.unwrap();
    }
    flush(&bots, HELD).await;
    assert!(bots.owner_records().await.is_empty(), "all duplicate, imported, and stale tickets must be claimed");
    assert!(runs(&hub).is_empty(), "imported triage-end never starts a triage run");
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "one message: {shown:?}");
    assert_eq!(shown[0].matches("Latest reply").count(), 1, "t-storm once: {shown:?}");
    assert!(shown.iter().any(|s| s.contains("Latest reply 1")) && shown.iter().any(|s| s.contains("Remote output ready.")), "{shown:?}");
    assert!(!shown.iter().any(|s| s.contains("Ancient reply")), "stale mail must not push");

    // An actionable ask still starts a triage run as expected.
    hub.commit(&json!({"$":"AskOpened","id":"q-mid","thread":"t-ask","kind":"approval","tool":"Bash","detail":"confirm step","options":"","at":now_s()})).await.unwrap();
    settle(&bots).await;
    assert!(runs(&hub).iter().any(|r| r["mail"] == "triage-ask:q-mid"), "act ask still routes to triage");
}

#[tokio::test] async fn actively_viewed_thread_suppresses_instant_push_marks_read_and_resumes_on_switch_away() {
    let (hub, bots, _rec, bub, chat) = uber("active-view-suppress").await;
    let _desks = crate::settings::alerts::start(&hub);
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p_chat","title":"Workspace","root":"/w/app","at":1}),
        json!({"$":"ThreadCreated","id":"t-active","project":"p_chat","title":"Quick Q&A","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-other","project":"p_chat","title":"Other work","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();

    // Foreground client actively views t-active via desk.look.
    let (mut c, _) = hub.connect(false);
    let _out = hub.attach(c.client);
    let r = hub.request(&mut c, &json!({"id":1,"m":"desk.look","p":{"thread":"p_chat|t-active","focused":true}})).await;
    assert_eq!(r[0]["ok"], true, "{r:?}");
    assert!(hub.viewed_threads(now_s()).contains("t-active"));

    // 1. User chats in t-active and assistant finishes its reply while t-active is actively viewed -> NO push card!
    hub.commit(&json!({"$":"TurnChanged","thread":"t-active","state":"running","at":now_s()})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-active","msg":"m-live-1","role":"assistant","text":"No, nothing rigid — keep it flexible.","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-active","state":"completed","at":now_s()}),
    ]).await.unwrap();
    settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty(), "actively viewed thread must NOT emit a push card to Uberbot");
    assert!(!log(&hub).iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-active")), "no triage-end mail filed for actively viewed thread");
    assert_eq!(setting_of(&hub, "autosettle.read.t-active"), "m-live-1", "actively viewed reply marked read");

    // 2. Launched completion report for t-active while still actively viewed -> NO push card and Mailroom conv marked done!
    let lnote = crate::agents::launch::note("t-active", "Quick Q&A", "completed", "Landed a1b2c3d on main.");
    report(&bots, &chat, "t-active", "launch", &lnote).await;
    settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty(), "launched report for actively viewed thread must NOT emit a push card");
    assert!(log(&hub).iter().any(|e| e["$"] == "MailMarked" && e["bot"] == bub.as_str() && e["status"] == "done"), "mailroom conv marked done/read");

    // 3. User switches away to t-other, and a NEW turn finishes in t-active -> its card is delivered with the next batch.
    let r2 = hub.request(&mut c, &json!({"id":2,"m":"desk.look","p":{"thread":"t-other","focused":true}})).await;
    assert_eq!(r2[0]["ok"], true, "{r2:?}");
    hub.commit(&json!({"$":"TurnChanged","thread":"t-active","state":"running","at":now_s()})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-active","msg":"m-live-2","role":"assistant","text":"Exported rev-2 schematic PDF cleanly.","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-active","state":"completed","at":now_s()}),
    ]).await.unwrap();
    flush(&bots, HELD).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "one push card after navigating away: {shown:?}");
    assert!(shown[0].contains("Exported rev-2 schematic PDF cleanly."), "{shown:?}");
}

// ---- Dec 24, the person: "we're getting flooded with messages please slow them down from bubbling up into uberbot" ----

#[tokio::test] async fn a_workers_own_subthreads_report_to_the_worker_and_never_to_the_person() {
    let (hub, bots, _rec, bub, chat) = uber("flood-owned").await;
    hub.commit_many(&[
        th("t-lead", "Slop audit"), json!({"$":"ThreadLaunched","id":"t-lead","by":chat,"report":true,"at":2}),
        th("t-task", "Slop audit: host_bots"), json!({"$":"TaskDelegated","task":"k1","parent":"t-lead","child":"t-task","depth":1,"at":2}), json!({"$":"ThreadParentSet","id":"t-task","parent":"t-lead","at":2}),
        th("t-grand", "Verify host_bots"), json!({"$":"TaskDelegated","task":"k2","parent":"t-task","child":"t-grand","depth":2,"at":2}),
        th("t-lane", "Lane"), json!({"$":"ThreadLaunched","id":"t-lane","by":"t-lead","report":true,"at":2}),
        th("t-sub", "Subthread"), json!({"$":"ThreadParentSet","id":"t-sub","parent":"t-lead","at":2}),
        // the uberbot's own delegated child, and one whose parent is gone, have no other thread to report to
        th("t-bubs", "Bub's errand"), json!({"$":"TaskDelegated","task":"k3","parent":chat,"child":"t-bubs","depth":1,"at":2}), json!({"$":"ThreadParentSet","id":"t-bubs","parent":chat,"at":2}),
        th("t-gone", "Gone"), th("t-orphan", "Orphan"), json!({"$":"ThreadLaunched","id":"t-orphan","by":"t-gone","report":true,"at":2}), json!({"$":"ThreadDeleted","id":"t-gone","at":3}),
    ]).await.unwrap();
    for t in ["t-task", "t-grand", "t-lane", "t-sub"] {
        turn_said(&hub, t, "completed", "Completed the read-only audit and wrote the validated findings.").await;
        turn_said(&hub, t, "failed", "The tool crashed.").await;
    }
    flush(&bots, HELD).await;
    assert_eq!(triage_ends(&hub), Vec::<String>::new(), "no mail for the uberbot");
    // an older machine's hub still files one
    { let w = bots.world().await; let at = now_s();
      bots.file_operational(&w, at, &crate::bots::mail::Origin::new("thread:t-task", "thread", ""), &format!("bot:{bub}"), "Thread completed: Slop audit: host_bots (backplane://thread/t-task)\nAll findings written.", &format!("triage-end:t-task:{at}"), "fyi", vec![]).await.unwrap(); }
    flush(&bots, HELD).await;
    assert!(shown_lines(&hub, &chat).is_empty() && runs(&hub).is_empty() && bots.owner_records().await.is_empty(), "claimed, told to no one");
    for t in ["t-bubs", "t-orphan"] { turn_said(&hub, t, "completed", &format!("Exported the board for {t}.")).await }
    flush(&bots, HELD).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "{shown:?}"); assert!(shown[0].contains("for t-bubs.") && shown[0].contains("for t-orphan."), "{shown:?}");
}

#[tokio::test] async fn a_turn_that_left_work_running_is_no_finish_and_a_thread_that_goes_on_takes_its_card_back() {
    let (hub, bots, _rec, _bub, chat) = uber("flood-monitoring").await;
    let task = |k: &str, st: &str| json!({"$":"TaskStateSet","task":k,"state":st,"summary":"","at":now_s()});
    hub.commit_many(&[
        th("t-lead", "PR cleanup"), th("t-c1", "Triage #2099"), th("t-c2", "Triage #2101"),
        json!({"$":"TaskDelegated","task":"k1","parent":"t-lead","child":"t-c1","depth":1,"at":2}), json!({"$":"TaskDelegated","task":"k2","parent":"t-lead","child":"t-c2","depth":1,"at":2}),
        th("t-watch", "Release build"), json!({"$":"WorkSet","thread":"t-watch","kind":"watch","rows":"w1\trunning\tc1\tBuild\tshell","at":2}),
    ]).await.unwrap();
    turn_said(&hub, "t-lead", "completed", "Handed the pull requests to two reviewers.").await;
    turn_said(&hub, "t-watch", "completed", "Started the release build.").await;
    flush(&bots, HELD).await;
    assert!(triage_ends(&hub).is_empty() && shown_lines(&hub, &chat).is_empty(), "children and watched work still run");
    // every task has ended but a result is still on its way in: the words say it waits (the leak of 22:20:42)
    hub.commit_many(&[task("k1", "done"), task("k2", "done")]).await.unwrap();
    report(&bots, &chat, "t-lead", "launch", &crate::agents::launch::note("t-lead", "PR cleanup", "completed", "11 of 15 parallel reviewers have completed; waiting for the final 4 before reading all reports.")).await;
    flush(&bots, HELD).await;
    assert!(shown_lines(&hub, &chat).is_empty());
    // a finish the thread works on from before it is told is not told; the end it comes to is, once, in its own words and not those another thread keeps from it
    turn_said(&hub, "t-lead", "completed", "Read the first reports.").await; settle(&bots).await;
    running(&hub, "t-lead").await;
    flush(&bots, HELD).await;
    assert!(shown_lines(&hub, &chat).is_empty(), "it is running again");
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-lead","msg":"a-final","role":"assistant","text":"Closed four stale pull requests.","at":now_s()}),
        json!({"$":"MessagePosted","thread":"t-other","msg":"t:t-lead:td-k9:before","role":"assistant","text":"Another thread's words.","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-lead","state":"completed","at":now_s()}),
    ]).await.unwrap();
    flush(&bots, HELD).await;
    assert_eq!(shown_lines(&hub, &chat), vec!["Closed four stale pull requests.".to_string()]);
}

#[tokio::test] async fn a_burst_of_finishes_is_one_message_and_the_next_keeps_its_distance() {
    use crate::bots::mail::gate::{SPACING, SPACING_FEWER};
    let (hub, bots, _rec, bub, chat) = uber("flood-burst").await;
    for i in 0..12 {
        hub.commit(&th(&format!("t-b{i}"), &format!("Board {i}"))).await.unwrap();
        turn_said(&hub, &format!("t-b{i}"), "completed", &format!("Exported board {i}.\nGerbers and drill files are in mfg/.")).await;
    }
    settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty(), "held for the others");
    let armed = bots.done_timer_at.load(std::sync::atomic::Ordering::SeqCst);
    assert!(armed > 0 && armed <= now_s() + crate::bots::mail::gate::HOLD, "the timer is set for the batch: {armed}");
    flush(&bots, HELD).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "twelve finishes, one message: {shown:?}");
    assert_eq!(shown[0], (0..12).map(|i| format!("- Exported board {i}.")).collect::<Vec<_>>().join("\n"), "a list of headlines");
    let push = log(&hub).into_iter().find(|e| e["push"]["items"].is_array()).unwrap()["push"].clone();
    assert_eq!(push["items"].as_array().unwrap().len(), 12); assert!(push["items"][0]["text"].as_str().unwrap().contains("Gerbers"), "the card has each whole");
    // the next finishes wait out the spacing, together
    for i in 0..3 { turn_said(&hub, &format!("t-b{i}"), "completed", &format!("Routed board {i}.")).await }
    flush(&bots, HELD + SPACING - 60).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1, "too soon after the last");
    flush(&bots, HELD + SPACING + 1).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 2);
    // the person's rule: one message in thirty minutes
    hub.commit(&json!({"$":"MemorySaved","bot":bub,"key":"pref.fewer-progress-notes","kind":"pref","text":"At most one message every 30 minutes.","tags":"","at":now_s()})).await.unwrap();
    turn_said(&hub, "t-b5", "completed", "Checked board 5.").await;
    let last = HELD + SPACING + 1;
    flush(&bots, last + SPACING_FEWER - 60).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 2, "within the person's thirty minutes");
    flush(&bots, last + SPACING_FEWER + 60).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 3);
}

#[tokio::test] async fn what_needs_the_person_does_not_wait_and_takes_the_collected_updates_with_it() {
    let (hub, bots, _rec, _bub, chat) = uber("flood-needs").await;
    hub.commit_many(&[th("t-a", "Board A"), th("t-b", "Board B"), th("t-c", "Board C")]).await.unwrap();
    turn_said(&hub, "t-a", "completed", "Exported board A.").await; settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty());
    turn_said(&hub, "t-b", "completed", "The stackup needs your decision.\nNext: should board B be four layers or six?").await; settle(&bots).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "told at once, with no tick: {shown:?}");
    assert!(shown[0].find("four layers or six?").unwrap() < shown[0].find("Exported board A.").unwrap(), "what needs the person first: {shown:?}");
    // a second one right after keeps the burst guard, not the updates' spacing
    turn_said(&hub, "t-c", "completed", "The connector needs your decision.\nNext: should board C use USB-C or a header?").await;
    settle(&bots).await;
    if shown_lines(&hub, &chat).len() > 1 { // a loaded machine may have spent the guard's ten seconds already: then it was right to go
        let at: Vec<u64> = log(&hub).iter().filter(|e| e["push"]["urgent"] == true).map(|e| e["at"].as_u64().unwrap()).collect();
        assert!(at[1] - at[0] >= crate::bots::mail::gate::GAP, "{at:?}");
    }
    flush(&bots, crate::bots::mail::gate::GAP + 1).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 2);
    // an open ask in a worker's own subthread still reaches the uberbot's triage
    hub.commit_many(&[json!({"$":"TaskDelegated","task":"k1","parent":"t-a","child":"t-c","depth":1,"at":now_s()}),
        json!({"$":"AskOpened","id":"q-sub","thread":"t-c","kind":"approval","tool":"Bash","detail":"flash the board","options":"","at":now_s()})]).await.unwrap();
    settle(&bots).await;
    assert!(runs(&hub).iter().any(|r| r["mail"] == "triage-ask:q-sub"));
}

#[tokio::test] async fn a_waiting_card_is_checked_again_when_it_goes_out() {
    let (hub, bots, _rec, bub, chat) = uber("flood-recheck").await;
    let watch = |rows: &str| json!({"$":"WorkSet","thread":"t-a","kind":"watch","rows":rows,"at":now_s()});
    hub.commit_many(&[th("t-a", "Board A"), th("t-b", "Board B"), th("t-lead", "Lead"), th("t-kid", "Kid"), json!({"$":"TaskDelegated","task":"k1","parent":"t-lead","child":"t-kid","depth":1,"at":2})]).await.unwrap();
    // work starts on A after its finish: a card that needs the person takes nothing stale along, though it is B's facts that sent it
    turn_said(&hub, "t-a", "completed", "Exported board A.").await; settle(&bots).await;
    hub.commit(&watch("w1\trunning\tc1\tDRC\tshell")).await.unwrap();
    turn_said(&hub, "t-b", "completed", "The stackup needs your decision.\nNext: should board B be four layers or six?").await; settle(&bots).await;
    let shown = shown_lines(&hub, &chat);
    assert!(shown.len() == 1 && !shown[0].contains("Exported board A."), "{shown:?}");
    // the same turn, reported again once that work is over, is told: the card taken back left no mark
    hub.commit(&watch("")).await.unwrap();
    report(&bots, &chat, "t-a", "launch", &crate::agents::launch::note("t-a", "Board A", "completed", "Exported board A.")).await;
    flush(&bots, HELD + crate::bots::mail::gate::SPACING).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 2); assert!(shown_lines(&hub, &chat)[1].contains("Exported board A."));
    // the back office cannot tell of a worker's subthread either
    turn_said(&hub, "t-kid", "completed", "Wrote the findings.").await;
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-kid").await;
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":"The audit's findings are written.","key":"kid","kind":"completed","ref":"thread:t-kid"})).await;
    assert!(!r.0 && r.1["error"].as_str().unwrap().contains("reports to the thread that started it"), "{}", r.1);
    // taken out from under the thread that delegated it, a finished task's thread is the person's own
    hub.commit_many(&[json!({"$":"TaskStateSet","task":"k1","state":"done","summary":"","at":now_s()}), json!({"$":"ThreadParentSet","id":"t-kid","parent":"","at":now_s()})]).await.unwrap();
    turn_said(&hub, "t-kid", "completed", "Drew the new outline.").await;
    flush(&bots, 3 * (HELD + crate::bots::mail::gate::SPACING)).await;
    assert!(shown_lines(&hub, &chat).iter().any(|s| s.contains("Drew the new outline.")));
}

#[tokio::test] async fn another_machines_thread_is_told_by_its_own_id_and_a_failure_replaces_its_waiting_finish() {
    let (hub, bots, _rec, bub, chat) = uber("flood-far").await;
    let far = |id: &str| [json!({"$":"ThreadCreated","id":id,"project":"","title":"Far","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}), json!({"$":"TurnChanged","thread":id,"state":"completed","at":3})];
    hub.mirrors().fold("L", &[far("L~t-one"), far("L~t-two")].concat());
    // `far_report`: the sender is this machine's name for the thread, the words are its own machine's
    report(&bots, &chat, "L~t-one", "launch", &crate::agents::launch::note("t-one", "Far", "completed", "Rendered the enclosure.")).await;
    let end = |state: &'static str, text: &'static str, n: u64| { let (bots, bub) = (bots.clone(), bub.clone()); async move {
        let w = bots.world().await; let at = now_s();
        bots.file_operational(&w, at, &crate::bots::mail::Origin::new("thread:L~t-two", "thread", ""), &format!("bot:{bub}"), &format!("Thread {state}: Far (backplane://thread/L~t-two)\n{text}"), &format!("owner:[\"u1\",\"m2\",\"triage-end:t-two:{}\"]", at + n), "fyi", vec![]).await.unwrap();
    } };
    end("completed", "Built the case.", 1).await; settle(&bots).await;
    hub.mirrors().fold("L", &[json!({"$":"TurnChanged","thread":"L~t-two","state":"failed","at":4})]);
    end("failed", "The printer jammed.", 2).await; settle(&bots).await;
    // mail can come newest first: this older success changes nothing
    { let w = bots.world().await;
      bots.file_operational(&w, now_s() - 600, &crate::bots::mail::Origin::new("thread:L~t-two", "thread", ""), &format!("bot:{bub}"), "Thread completed: Far (backplane://thread/L~t-two)\nSliced the case.", "owner:[\"u1\",\"m2\",\"triage-end:t-two:5\"]", "fyi", vec![]).await.unwrap(); }
    // the report of an end can come before the mirror shows it
    hub.mirrors().fold("L", &[&far("L~t-late")[..], &[json!({"$":"TurnChanged","thread":"L~t-late","state":"running","at":4})]].concat());
    report(&bots, &chat, "L~t-late", "launch", &crate::agents::launch::note("t-late", "Far", "completed", "Milled the lid.")).await; settle(&bots).await;
    hub.mirrors().fold("L", &[json!({"$":"TurnChanged","thread":"L~t-late","state":"completed","at":5})]);
    flush(&bots, HELD).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].contains("Rendered the enclosure.") && shown[0].contains("The printer jammed.") && shown[0].contains("Milled the lid.") && !shown[0].contains("the case."), "{shown:?}");
}

#[tokio::test] async fn a_card_the_hub_cannot_place_yet_waits_without_breaking_the_spacing_and_a_withdrawn_tell_can_be_told() {
    use crate::bots::mail::gate::SPACING;
    let (hub, bots, _rec, bub, chat) = uber("flood-unknown").await;
    hub.commit_many(&[th("t-a", "Board A"), th("t-c", "Board C"), th("t-d", "Board D")]).await.unwrap();
    // the hub has no thread of this name: whose it is, is not known
    report(&bots, &chat, "t-ghost", "launch", &crate::agents::launch::note("t-ghost", "Ghost", "completed", "Exported the ghost board.")).await;
    turn_said(&hub, "t-a", "completed", "Exported board A.").await;
    flush(&bots, HELD).await;
    assert_eq!(shown_lines(&hub, &chat), vec!["Exported board A.".to_string()]);
    turn_said(&hub, "t-c", "completed", "Exported board C.").await;
    flush(&bots, 3 * HELD).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1, "the waiting card opens no early batch");
    flush(&bots, HELD + SPACING + 1).await; // and past its limit it is told rather than lost
    flush(&bots, 2 * (HELD + SPACING + 1) + 60).await;
    let shown = shown_lines(&hub, &chat);
    assert!(shown[1].contains("Exported board C.") && shown[2].contains("Exported the ghost board.") && shown.len() == 3, "{shown:?}");
    // a back office's tell withdrawn because its thread went on can be made again under the same key
    turn_said(&hub, "t-d", "completed", "Routed it.").await;
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-key").await;
    let tell = || async { bots.mail_tool(&lane, "tell_person", &json!({"text":"Board D is routed.","key":"board-d","kind":"completed","ref":"thread:t-d"})).await.1["told"].clone() };
    hub.commit(&json!({"$":"SettingSet","key":crate::bots::mail::gate::batch_key(&bub),"value":"[]","at":now_s()})).await.unwrap();
    hub.commit(&json!({"$":"SettingSet","key":format!("mail.private.told.{}", json!([bub, "thread:t-d"])),"value":"","at":now_s()})).await.unwrap();
    assert_eq!(tell().await, "batched"); assert_eq!(tell().await, "already");
    running(&hub, "t-d").await; flush(&bots, 4 * (HELD + SPACING)).await;
    end(&hub, "t-d", "completed").await; settle(&bots).await;
    hub.commit(&json!({"$":"SettingSet","key":format!("mail.private.told.{}", json!([bub, "thread:t-d"])),"value":"","at":now_s()})).await.unwrap();
    assert_eq!(tell().await, "batched", "the withdrawn key is free again");
}

#[tokio::test] async fn a_far_card_outlasts_a_mirror_that_is_behind_and_ends_keep_the_order_they_were_made_in() {
    use crate::bots::mail::gate::SPACING;
    let (hub, bots, _rec, bub, chat) = uber("flood-order").await;
    let made = |id: &str, turn: &str| [json!({"$":"ThreadCreated","id":id,"project":"","title":"Far","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}), json!({"$":"TurnChanged","thread":id,"state":turn,"at":3})];
    hub.mirrors().fold("L", &[made("L~t-lag", "running"), made("L~t-tie", "completed"), made("L~t-land", "failed")].concat());
    let (base, bots2) = (now_s(), bots.clone());
    let end = move |th: &'static str, state: &'static str, text: &'static str, at: u64, seq: u64| { let (bots, bub) = (bots2.clone(), bub.clone()); async move {
        let w = bots.world().await;
        bots.file_operational(&w, at, &crate::bots::mail::Origin::new(&format!("thread:L~{th}"), "thread", ""), &format!("bot:{bub}"), &format!("Thread {state}: Far (backplane://thread/L~{th})\n{text}"), &format!("owner:[\"u1\",\"m2\",\"triage-end:{th}:{at}-{seq}\"]"), "fyi", vec![]).await.unwrap();
        drop(w); settle(&bots).await;
    } };
    end("t-lag", "completed", "Milled the lid.", base, 5).await;
    // one second, newest first: the retry that worked, then the failure before it
    end("t-tie", "completed", "Sliced the case.", base, 9).await; end("t-tie", "failed", "The printer jammed.", base, 7).await;
    // a landing made before a failure that came first: both are news
    end("t-land", "failed", "The release build broke.", base, 9).await;
    end("t-land", "completed", "Landed https://github.com/BackplaneWorks/Backplane/pull/4242 on main.", base - 60, 3).await;
    flush(&bots, HELD).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].contains("Sliced the case.") && !shown[0].contains("The printer jammed."), "{shown:?}");
    assert!(shown[0].contains("The release build broke.") && shown[0].contains("4242"), "{shown:?}");
    assert!(!shown[0].contains("Milled the lid."), "its machine's mirror still says running");
    // the mirror was right: a newer turn ran, and its end takes the waiting card's place
    end("t-lag", "completed", "Milled the lid and the base.", base, 8).await;
    hub.mirrors().fold("L", &[json!({"$":"TurnChanged","thread":"L~t-lag","state":"completed","at":4})]);
    flush(&bots, HELD + SPACING + 1).await;
    let shown = shown_lines(&hub, &chat);
    assert!(shown.len() == 2 && shown[1] == "Milled the lid and the base.", "{shown:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn mail_context_does_not_nest_model_inside_bots_world() {
    let (hub, bots, _rec, bub, chat) = uber("mail-ctx-lock").await;
    hub.commit(&json!({"$":"MessagePosted","thread":chat,"msg":"m-own-1","role":"user","text":"owner context line","at":now_s()})).await.unwrap();
    routine(&hub, &bub, "r-ctx").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    let run_th = runs(&hub)[0]["thread"].as_str().unwrap().to_string();

    // Non-running caller: hold `bots.world()` write lock while calling `mail_context`.
    // Because `model.read()` runs BEFORE `bots.world` and returns early when `!live`,
    // this completes immediately without deadlocking on `bots.world`!
    {
        let _w = bots.world().await;
        let res = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            bots.mail_tool(&run_th, "mail_context", &json!({})),
        ).await.expect("mail_context must check model.read() before bots.world and never deadlock");
        assert!(res.0 && res.1["error"].is_string(), "non-running caller rejected: {res:?}");
    }

    // Live caller: succeeds and returns owner history.
    running(&hub, &run_th).await;
    let res = bots.mail_tool(&run_th, "mail_context", &json!({})).await;
    assert!(res.0 && res.1["error"].is_null(), "live caller succeeds: {res:?}");
    assert_eq!(res.1["owner"], chat);
    assert!(res.1["messages"].as_array().unwrap().iter().any(|m| m["text"] == "owner context line"));
}

#[tokio::test(flavor = "multi_thread")]
async fn facts_from_extra_and_turn_context_batch_and_cache_recent_messages() {
    let (hub, bots, _rec, bub, chat) = uber("facts-cache").await;
    let now = now_s();
    let mut evs = vec![
        json!({"$":"MessagePosted","thread":chat,"msg":"m-c1","role":"user","text":"coord msg 1","at":now}),
        json!({"$":"MessagePosted","thread":chat,"msg":"m-c2","role":"assistant","text":"coord msg 2","at":now + 1}),
    ];
    let report_ids: Vec<String> = (1..=6).map(|i| format!("t-rep-{i}")).collect();
    for (idx, tid) in report_ids.iter().enumerate() {
        evs.push(json!({"$":"ThreadCreated","id":tid,"project":"","title":format!("Rep {idx}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now}));
        evs.push(json!({"$":"MessagePosted","thread":tid,"msg":format!("m-r-{idx}"),"role":"assistant","text":format!("reply {idx}"),"at":now + 2}));
    }
    hub.commit_many(&evs).await.unwrap();
    // Cold `facts_from_extra` across owner + 6 report threads: at most 1 `get_many` for
    // `settings_batch` + 1 batched `get_many` for all 7 threads' page hydration (<= 2 total,
    // instead of 1 + 7 = 8 unbatched calls).
    let input = { let w = bots.world_read().await; crate::bots::mail::run::FactsInput::from_world(&w) };
    hub.store.reset_get_many_calls();
    let f1 = bots.facts_from_extra(input, &report_ids, &[], now + 10).await;
    assert!(hub.store.get_many_calls() <= 2, "cold facts_from_extra across owner + 6 report threads must batch hydration into 1 store.get_many call (<=2 total with settings_batch), got {}", hub.store.get_many_calls());
    assert!(f1.recent.iter().any(|s| s == "coord msg 1") && f1.recent.iter().any(|s| s == "coord msg 2"), "{:?}", f1.recent);
    for (idx, tid) in report_ids.iter().enumerate() {
        assert_eq!(f1.last.get(tid).map(|(r, _)| r.as_str()), Some(format!("reply {idx}").as_str()));
    }

    // Warm second call for owner thread must hit RECENT_MSGS_CACHE (0 hydration `store.get_many` calls;
    // at most 1 if `settings_batch` reads a setting).
    let input2 = { let w = bots.world_read().await; crate::bots::mail::run::FactsInput::from_world(&w) };
    hub.store.reset_get_many_calls();
    let f2 = bots.facts_from_extra(input2, &[], &[], now + 11).await;
    let warm_calls = hub.store.get_many_calls();
    assert!(warm_calls <= 1, "warm facts_from_extra must make 0 hydration get_many calls (<=1 total with settings_batch), got {warm_calls}");
    assert_eq!(f2.recent, f1.recent);

    // Open a private lane and verify `turn_context` reuses the same cache (0 `store.get_many` calls).
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-tc").await;
    hub.store.reset_get_many_calls();
    let ctx = bots.turn_context(&lane, "status", now + 12).await;
    assert_eq!(hub.store.get_many_calls(), 0, "turn_context must reuse warm RECENT_MSGS_CACHE with 0 store.get_many calls");
    assert!(ctx.contains("coord msg 2"), "turn_context must include cached owner messages: {ctx}");

    // New message invalidates cache and shows up immediately.
    hub.commit(&json!({"$":"MessagePosted","thread":chat,"msg":"m-c3","role":"user","text":"coord msg 3 fresh","at":now + 13})).await.unwrap();
    let input3 = { let w = bots.world_read().await; crate::bots::mail::run::FactsInput::from_world(&w) };
    let f3 = bots.facts_from_extra(input3, &[], &[], now + 14).await;
    assert!(f3.recent.iter().any(|s| s == "coord msg 3 fresh"), "{:?}", f3.recent);

    // Deleted message invalidates cache and disappears immediately.
    hub.commit(&json!({"$":"MessageDeleted","thread":chat,"msg":"m-c3","at":now + 15})).await.unwrap();
    let input4 = { let w = bots.world_read().await; crate::bots::mail::run::FactsInput::from_world(&w) };
    let f4 = bots.facts_from_extra(input4, &[], &[], now + 16).await;
    assert!(!f4.recent.iter().any(|s| s == "coord msg 3 fresh"), "deleted msg must not stay cached: {:?}", f4.recent);
}

#[test] fn a_completion_card_is_never_cut_at_the_line_before_a_list() {
    use crate::{bots::mail::{brief, done}, present::mailpush};
    let lead = "The viewer modes are on the test channel: **build 7**. The code is on main in [PR #12](https://github.com/o/r/pull/12).";
    let report = |pad: usize| format!("{lead}\n\n## What you get\nEvery viewer now has buttons, and the active one is highlighted:\n- **Move:** the finger moves the view.\n- **Select:** tap a part.\n- **Box:** tap to place a mark.\n\n{}\n\n## Before you try it\n- **Hub:** it needs an update to draw text boxes.\n\n## Testing\nNo real phone was used.", "Two fingers pan and zoom. ".repeat(pad));
    let card = |r: &str| done::synthesize("t9", "Viewer modes", "completed", r, "", "done").unwrap();
    // it fits: the person gets all of it
    let c = card(&report(2)); assert!(c.text.starts_with(lead), "{}", c.text);
    for w in ["highlighted:\n\n- **Move:** the finger moves the view.\n- **Select:** tap a part.\n- **Box:** tap to place a mark.", "**Before you try it**\n\n- **Hub:** it needs an update", "No real phone was used."] { assert!(c.text.contains(w), "{w}\n{}", c.text) }
    assert!(!c.text.contains("full report"), "{}", c.text);
    // it does not: whole blocks, and the rest by name with a link
    let c = card(&report(60)); assert!(c.text.contains("- **Box:** tap to place a mark.") && c.text.ends_with("Also in the [full report](backplane://thread/t9): Before you try it, Testing."), "{}", c.text);
    let push = mailpush::from_batch(&[json!({"kind":c.kind,"ref":c.ref_key,"text":c.text,"at":100})], |_| String::new(), 100);
    let shown = mailpush::card("tell:1", &format!("push{push}"), &c.text, 100).unwrap(); let body = shown["items"][0]["bodyMd"].as_str().unwrap_or("");
    assert!(body.contains("- **Box:** tap to place a mark.") && body.contains("Before you try it"), "what the apps draw: {shown}");
    // a report that opens on such a line, a failure and the plain fallback
    let c = card("Two things changed in the viewer today:\n- the modes\n- the bar"); assert!(c.text.ends_with("- the modes\n- the bar"), "{}", c.text);
    let c = card("Here is how every viewer looks now:\n\n/data/one.png"); assert!(c.text.contains("see the report.") && c.text.contains("(backplane://thread/t9)"), "{}", c.text);
    for t in [done::synthesize("t9", "V", "failed", "", "The build stopped:\n- no space left\n- nothing was written", "").unwrap().text, done::fallback_text("V", "The build is out:\n- a\n- b\n- c\n- d\n- e", "t9")] { assert!(!t.lines().last().unwrap().ends_with(':') && (t.contains("- nothing was written") || t.contains("- e")), "{t}") }
    assert!(brief::BODY > brief::SHORT);
}
#[tokio::test]
async fn mailroom_completion_card_preserves_20_turn_launch_report_stop_warning() {
    use crate::agents::launch;
    use crate::bots::mail::done;

    // 1. Direct unit checks on `done::synthesize_launch` vs non-launch `done::synthesize`.
    let tid = "t-loop-20";
    let warn = launch::loop_note_body(tid);
    let long_reply = format!(
        "Built the firmware image cleanly.\n{}\n{}\nFourth substantive line.\nFifth substantive line.\nNext: confirm flash target?{}",
        "A".repeat(180),
        "B".repeat(180),
        launch::loop_note(tid),
    );
    let card = done::synthesize_launch(tid, "Long worker", "completed", &long_reply, "", "done").expect("long reply card");
    assert!(card.report_stopped);
    assert_eq!(card.kind, "needs_you", "report-stopped card must be urgent so multi-item bursts stay expanded");
    assert!(card.text.contains("Built the firmware image cleanly."), "{}", card.text);
    assert!(card.text.contains("Next: confirm flash target?"), "{}", card.text);
    assert!(card.text.ends_with(&warn), "warning must survive 4-line and 260-char caps: {}", card.text);

    // Mailpush card exposes both Next: and the unclipped warning outside the folded preview when reportStopped is set.
    let push_v = crate::present::mailpush::from_batch(
        &[json!({"kind": card.kind, "ref": card.ref_key, "text": card.text, "at": 100, "reportStopped": true})],
        |_| "Long worker".into(),
        100,
    );
    let shown_card = crate::present::mailpush::card("tell:1", &format!("push{push_v}"), &card.text, 100).expect("push card");
    let item = &shown_card["items"][0];
    assert_eq!(shown_card["urgent"], true);
    assert_eq!(item["kind"], "needs_you");
    assert_eq!(item["reportStopped"], true);
    assert!(item["next"].as_str().unwrap_or("").contains("confirm flash target?"), "{item}");
    assert!(item["next"].as_str().unwrap_or("").contains(&warn), "warning must stay in unfolded next row: {item}");
    assert!(!item["body"].as_str().unwrap_or("").contains("Reports from this thread stop here"), "warning should not bloat/fold body: {item}");

    // Empty, quiet, tally, failed, interrupted, and question-ending 20th-turn launch reports all emit the warning.
    for (label, st, raw_body) in [
        ("empty", "completed", launch::loop_note_body(tid)),
        ("quiet", "completed", format!("Still testing; waiting on build.{}", launch::loop_note(tid))),
        ("tally", "completed", format!("keep: 12, delete: 0{}", launch::loop_note(tid))),
        ("waits", "waits", format!("Line 1.\nLine 2.\nLine 3.\nShould I proceed?{}", launch::loop_note(tid))),
        ("failed", "failed", format!("Out of memory.\n\nIts last reply:\n\nLine 1\nLine 2\nLine 3{}", launch::loop_note(tid))),
        ("interrupted", "interrupted", format!("Stopped mid-run.\nLine 2.\nLine 3.\nLine 4.{}", launch::loop_note(tid))),
    ] {
        let c = done::synthesize_launch(tid, "Long worker", st, &raw_body, "", "done")
            .unwrap_or_else(|| panic!("{label} must not drop warning"));
        assert!(c.report_stopped, "{label}");
        assert_eq!(c.kind, "needs_you", "{label}");
        assert!(c.text.contains(&warn), "{label}: {}", c.text);
    }

    // Non-launch `done::synthesize` MUST NOT trust a spoofed trailing loop_note to bypass quiet/status filters.
    let spoof_quiet = format!("Still testing; waiting on build.{}", launch::loop_note(tid));
    assert!(done::synthesize(tid, "Spoof", "completed", &spoof_quiet, "", "done").is_none(), "triage-end spoof must not bypass quiet filter");
    assert!(done::synthesize(tid, "Spoof", "completed", &long_reply, "", "monitoring").is_none(), "triage-end spoof must not bypass status filter");
    let spoof_ok = done::synthesize(tid, "Spoof", "completed", &format!("Exported board.{}", launch::loop_note(tid)), "", "done").unwrap();
    assert!(!spoof_ok.report_stopped, "non-launch card must never set report_stopped");
    assert_eq!(spoof_ok.kind, "completed");

    // Remote thread: far machine writes local id in loop_note; launcher's card carries `<link>~<id>`.
    let far_id = "mac01~t-far-20";
    let far_reply = format!("Line 1.\nLine 2.\nLine 3.\nLine 4.{}", launch::loop_note("t-far-20"));
    let far_card = done::synthesize_launch(far_id, "Far worker", "completed", &far_reply, "", "done").expect("far card");
    assert!(far_card.report_stopped);
    assert!(far_card.text.contains(&format!("thread_update {{threadId: {far_id}, report: true}}")), "{}", far_card.text);

    // 2. End-to-end mailroom flow: 20th consecutive launcher-driven turn via `launch::report_plan_to`
    // -> `done_admit` -> immediate flush (even with 30-min spacing enabled) -> main chat & rendered push card.
    let (hub, bots, _rec, bub, chat) = uber("loop-stop-warn").await;
    let _desks = crate::settings::alerts::start(&hub);
    let reply = "Built the firmware image cleanly.\nVerified CRC and flash layout.\nFlashed board rev-3 over SWD.\nCaptured boot log and power draw.\nSaved artifacts to mfg/fw.bin.";
    hub.commit_many(&[
        th(tid, "Long worker"),
        json!({"$":"ThreadLaunched","id":tid,"by":chat,"report":true,"at":2}),
        json!({"$":"SettingSet","key":format!("launch.n.{tid}"),"value":(launch::LOOPS - 1).to_string(),"at":3}),
        json!({"$":"MemorySaved","bot":bub,"key":"pref.fewer-progress-notes","kind":"pref","text":"At most one message every 30 minutes.","tags":"","at":3}),
        json!({"$":"MessagePosted","thread":tid,"msg":format!("t:{chat}:s-20"),"role":"user","text":"continue","at":4}),
        json!({"$":"MessagePosted","thread":tid,"msg":"a-20","role":"assistant","text":reply,"at":5}),
        json!({"$":"TurnChanged","thread":tid,"state":"completed","at":6}),
    ]).await.unwrap();

    // Even if `tid` is actively viewed on a desk, main chat still receives the 20-turn suspension warning.
    let (mut client, _) = hub.connect(false);
    let _out = hub.attach(client.client);
    let r = hub.request(&mut client, &json!({"id":1,"m":"desk.look","p":{"thread":tid,"focused":true}})).await;
    assert_eq!(r[0]["ok"], true, "{r:?}");

    // Verify `report_plan_to` trips at turn 20 and commits `report: false` + appends `loop_note`.
    let mut w = crate::agents::world::World::default();
    for line in log(&hub) {
        w.apply(&line.to_string());
    }
    let plan = launch::report_plan_to(&w, tid, &[json!({"$":"TurnChanged","thread":tid,"state":"completed","at":6})], "", 6, &chat, true)
        .expect("20th turn emits report plan");
    assert!(plan.before.iter().any(|e| e["$"] == "ThreadLaunched" && e["id"] == tid && e["report"] == false), "{:?}", plan.before);
    assert!(plan.text.contains(&warn), "{}", plan.text);

    // Deliver that exact launch report into the mailroom: flushes immediately (needs_you), even while actively viewed.
    report(&bots, &chat, tid, "launch", &plan.text).await;
    settle(&bots).await;

    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "suspension warning flushes immediately even while viewed: {shown:?}");
    assert!(shown[0].contains("Built the firmware image cleanly."), "{shown:?}");
    assert!(shown[0].contains(&warn), "main chat must preserve warning & recovery command: {shown:?}");
    let posted = log(&hub).into_iter().find(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["push"]["items"].is_array()).expect("push card posted");
    let rendered = crate::present::mailpush::card(
        posted["msg"].as_str().unwrap(),
        &format!("push{}", posted["push"]),
        posted["text"].as_str().unwrap(),
        posted["at"].as_u64().unwrap(),
    ).expect("mailpush card");
    let ritem = &rendered["items"][0];
    assert_eq!(ritem["kind"], "needs_you");
    assert!(ritem["next"].as_str().unwrap_or("").contains(&warn), "rendered card next row must expose warning: {ritem}");

    // 3. Failed, interrupted, and question-ending 20th-turn launch reports are also preserved,
    // AND a thread resumed during the urgent GAP window is not dropped by `tell_fate`.
    let fail_tid = "t-loop-fail";
    let fail_warn = launch::loop_note_body(fail_tid);
    hub.commit_many(&[
        th(fail_tid, "Failing worker"),
        json!({"$":"ThreadLaunched","id":fail_tid,"by":chat,"report":true,"at":10}),
        json!({"$":"MessagePosted","thread":fail_tid,"msg":"a-f20","role":"assistant","text":"Build failed.","at":11}),
        json!({"$":"TurnChanged","thread":fail_tid,"state":"failed","at":12}),
    ]).await.unwrap();
    let fail_raw = format!(
        "{}{}",
        launch::note(fail_tid, "Failing worker", "failed", "Out of memory.\n\nIts last reply:\n\nBuild failed."),
        launch::loop_note(fail_tid),
    );
    // Right after the previous urgent card, this waits out GAP; resume the thread AND emit a newer same-thread
    // tell_person with a fresh turn token before GAP expires — neither `tell_fate` nor `tell_gate_as`'s `older_turn`
    // pruning may drop the queued suspension warning.
    report(&bots, &chat, fail_tid, "launch", &fail_raw).await;
    settle(&bots).await;
    running(&hub, fail_tid).await;
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":fail_tid,"msg":"a-f21","role":"assistant","text":"Retry build succeeded.","at":13}),
        json!({"$":"TurnChanged","thread":fail_tid,"state":"completed","at":14}),
    ]).await.unwrap();
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-gap-tell").await;
    let tp = bots.mail_tool(&lane, "tell_person", &json!({
        "key": "gap-follow-up",
        "kind": "completed",
        "ref": format!("thread:{fail_tid}"),
        "text": "Retry build succeeded cleanly.",
    })).await;
    assert!(tp.0, "follow-up tell_person accepted: {tp:?}");
    let t_gap = crate::bots::mail::gate::GAP + 2;
    flush(&bots, t_gap).await;
    let shown_f = shown_lines(&hub, &chat);
    assert_eq!(shown_f.len(), 2, "failed 20th-turn warning delivered alongside follow-up tell: {shown_f:?}");
    assert!(shown_f[1].contains(&fail_warn), "queued suspension warning must survive older_turn pruning during GAP: {shown_f:?}");
    assert!(shown_f[1].contains("Retry build succeeded cleanly."), "{shown_f:?}");

    // Question-ending and interrupted 20th-turn reports also preserve their warnings, while non-cap failed reports still go to triage (not done_admit).
    let q_tid = "t-loop-q";
    let q_warn = launch::loop_note_body(q_tid);
    hub.commit_many(&[
        th(q_tid, "Question worker"),
        json!({"$":"ThreadLaunched","id":q_tid,"by":chat,"report":true,"at":13}),
        json!({"$":"MessagePosted","thread":q_tid,"msg":"a-q20","role":"assistant","text":"Line 1.\nLine 2.\nLine 3.\nShould I flash rev-4?","at":14}),
        json!({"$":"TurnChanged","thread":q_tid,"state":"completed","at":15}),
    ]).await.unwrap();
    let q_raw = format!(
        "{}{}",
        launch::note(q_tid, "Question worker", "finished its turn and waits for an answer", "Line 1.\nLine 2.\nLine 3.\nShould I flash rev-4?"),
        launch::loop_note(q_tid),
    );
    report(&bots, &chat, q_tid, "launch", &q_raw).await;
    settle(&bots).await;
    running(&hub, q_tid).await;
    let t_q = t_gap + crate::bots::mail::gate::GAP + 2;
    flush(&bots, t_q).await;
    assert!(shown_lines(&hub, &chat).last().unwrap().contains(&q_warn), "question-ending 20th turn must preserve warning even after thread resumes during GAP");

    let int_tid = "t-loop-int";
    let int_warn = launch::loop_note_body(int_tid);
    hub.commit_many(&[
        th(int_tid, "Interrupted worker"),
        json!({"$":"ThreadLaunched","id":int_tid,"by":chat,"report":true,"at":15}),
        json!({"$":"MessagePosted","thread":int_tid,"msg":"a-int20","role":"assistant","text":"Interrupted during flash.","at":15}),
        json!({"$":"TurnChanged","thread":int_tid,"state":"interrupted","at":15}),
    ]).await.unwrap();
    let int_raw = format!(
        "{}{}",
        launch::note(int_tid, "Interrupted worker", "was interrupted", "Interrupted during flash."),
        launch::loop_note(int_tid),
    );
    report(&bots, &chat, int_tid, "launch", &int_raw).await;
    let t_int = t_q + crate::bots::mail::gate::GAP + 2;
    flush(&bots, t_int).await;
    assert!(shown_lines(&hub, &chat).last().unwrap().contains(&int_warn), "interrupted 20th turn must preserve warning");

    // Non-cap failed launch report must still bypass done_admit and enter triage runs (not emit an instant card).
    let runs_before = runs(&hub).len();
    let shown_before_noncap = shown_lines(&hub, &chat).len();
    let noncap_tid = "t-noncap-fail";
    hub.commit_many(&[
        th(noncap_tid, "Normal fail"),
        json!({"$":"ThreadLaunched","id":noncap_tid,"by":chat,"report":true,"at":15}),
    ]).await.unwrap();
    report(&bots, &chat, noncap_tid, "launch", &launch::note(noncap_tid, "Normal fail", "failed", "Transient error.")).await;
    let t_noncap = t_int + crate::bots::mail::gate::GAP + 2;
    flush(&bots, t_noncap).await;
    assert!(runs(&hub).len() > runs_before, "non-cap failed launch report should still spawn a triage run");
    assert_eq!(shown_lines(&hub, &chat).len(), shown_before_noncap, "non-cap failed launch report should not emit instant card");

    // 4. Stale turn token (`turn_dup`) does NOT suppress a genuine suspension warning (e.g. lagging mirror or earlier report).
    let stale_tid = "t-loop-stale";
    let stale_warn = launch::loop_note_body(stale_tid);
    hub.commit_many(&[
        th(stale_tid, "Stale mirror worker"),
        json!({"$":"ThreadLaunched","id":stale_tid,"by":chat,"report":true,"at":16}),
        json!({"$":"MessagePosted","thread":stale_tid,"msg":"a-stale-19","role":"assistant","text":"Turn 19 finished cleanly.","at":17}),
        json!({"$":"TurnChanged","thread":stale_tid,"state":"completed","at":18}),
    ]).await.unwrap();
    // Simulate turn 19 already told (consumes turn token `a-stale-19`).
    report(&bots, &chat, stale_tid, "launch", &launch::note(stale_tid, "Stale mirror worker", "completed", "Turn 19 finished cleanly.")).await;
    let t_s1 = t_noncap + crate::bots::mail::gate::SPACING_FEWER + HELD + 2;
    flush(&bots, t_s1).await;
    let before_stale = shown_lines(&hub, &chat).len();
    // Now turn 20's suspension launch report arrives while `last_entry` is still `a-stale-19`!
    let stale_20 = format!(
        "{}{}",
        launch::note(stale_tid, "Stale mirror worker", "completed", "Turn 20 completed.\nLine 2.\nLine 3.\nLine 4."),
        launch::loop_note(stale_tid),
    );
    report(&bots, &chat, stale_tid, "launch", &stale_20).await;
    let t_s2 = t_s1 + crate::bots::mail::gate::GAP + 2;
    flush(&bots, t_s2).await;
    let after_stale = shown_lines(&hub, &chat);
    assert_eq!(after_stale.len(), before_stale + 1, "stale turn_tok must not suppress suspension warning");
    assert!(after_stale.last().unwrap().contains(&stale_warn), "{after_stale:?}");

    // 5. Large burst (> 3 items, brief mode) + previously-told PR ref: warning preserved in main chat text AND floated to top as `needs_you`.
    let pr_tid = "t-loop-pr";
    let pr_warn = launch::loop_note_body(pr_tid);
    hub.commit_many(&[
        th(pr_tid, "PR worker"),
        json!({"$":"ThreadLaunched","id":pr_tid,"by":chat,"report":true,"at":20}),
        json!({"$":"MessagePosted","thread":pr_tid,"msg":"a-pr-1","role":"assistant","text":"PR BackplaneWorks/Backplane#9999 merged on main.","at":21}),
        json!({"$":"TurnChanged","thread":pr_tid,"state":"completed","at":22}),
    ]).await.unwrap();
    report(&bots, &chat, pr_tid, "launch", &launch::note(pr_tid, "PR worker", "completed", "PR BackplaneWorks/Backplane#9999 merged on main.")).await;
    let t_pr1 = t_s2 + crate::bots::mail::gate::SPACING_FEWER + HELD + 2;
    flush(&bots, t_pr1).await;
    let before_burst = shown_lines(&hub, &chat).len();

    // Burst 3 normal completions + `pr_tid` hitting the 20-turn cap while mentioning the already-told PR.
    for i in 0..3 {
        let bt = format!("t-burst-{i}");
        hub.commit(&th(&bt, &format!("Burst {i}"))).await.unwrap();
        turn_said(&hub, &bt, "completed", &format!("Exported burst board {i}.")).await;
    }
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":pr_tid,"msg":"a-pr-20","role":"assistant","text":"Verified BackplaneWorks/Backplane#9999 merged on main.\nLine 2.\nLine 3.\nLine 4.","at":now_s() + t_pr1}),
        json!({"$":"TurnChanged","thread":pr_tid,"state":"completed","at":now_s() + t_pr1}),
    ]).await.unwrap();
    let pr_cap_raw = format!(
        "{}{}",
        launch::note(pr_tid, "PR worker", "completed", "Verified BackplaneWorks/Backplane#9999 merged on main.\nLine 2.\nLine 3.\nLine 4."),
        launch::loop_note(pr_tid),
    );
    report(&bots, &chat, pr_tid, "launch", &pr_cap_raw).await;
    flush(&bots, t_pr1 + crate::bots::mail::gate::GAP + 2).await;
    let shown2 = shown_lines(&hub, &chat);
    assert_eq!(shown2.len(), before_burst + 1, "burst delivered: {shown2:?}");
    assert!(shown2.last().unwrap().contains(&pr_warn), "large burst and PR ref dedup must preserve warning: {shown2:?}");
    let burst_posted = log(&hub).into_iter().rev().find(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["push"]["items"].is_array()).expect("burst push card");
    let burst_card = crate::present::mailpush::card(
        burst_posted["msg"].as_str().unwrap(),
        &format!("push{}", burst_posted["push"]),
        burst_posted["text"].as_str().unwrap(),
        burst_posted["at"].as_u64().unwrap(),
    ).expect("burst rendered card");
    assert_eq!(burst_card["urgent"], true);
    assert_eq!(burst_card["items"][0]["kind"], "needs_you", "warning item must float to top & stay expanded in multi-item burst: {burst_card}");
    assert!(burst_card["items"][0]["next"].as_str().unwrap_or("").contains(&pr_warn), "{burst_card}");
}
