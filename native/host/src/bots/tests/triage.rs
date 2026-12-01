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
fn runs(hub: &Arc<Hub>) -> Vec<Value> { log(hub).into_iter().filter(|e| e["$"] == "RunSet").collect() }
/// every reaction the mailroom owes the log so far is done (`Bots::idle`): what a check reads next is final, and a check that nothing happened has seen the work that could have done it end
pub(super) async fn settle(b: &Bots) { b.idle().await }
/// what an agent's turn leaves in the log; the mailroom answers from the log, as it does for a real one
async fn turn(hub: &Arc<Hub>, th: &str, end: &str) { turn_said(hub, th, end, "worked on it").await }
pub(super) async fn turn_said(hub: &Arc<Hub>, th: &str, end: &str, text: &str) {
    hub.commit_many(&[json!({"$":"TurnChanged","thread":th,"state":"running","at":now_s()})]).await.unwrap();
    hub.commit_many(&[json!({"$":"MessagePosted","thread":th,"msg":format!("a{}", hub.store.len()),"role":"assistant","text":text,"at":now_s()}), json!({"$":"TurnChanged","thread":th,"state":end,"at":now_s()})]).await.unwrap();
}
async fn running(hub: &Arc<Hub>, th: &str) { hub.commit(&json!({"$":"TurnChanged","thread":th,"state":"running","at":now_s()})).await.unwrap(); }
async fn end(hub: &Arc<Hub>, th: &str, st: &str) { hub.commit(&json!({"$":"TurnChanged","thread":th,"state":st,"at":now_s()})).await.unwrap(); }
async fn routine(hub: &Arc<Hub>, bot: &str, id: &str) { assert_eq!(rpc(hub, "bots.routine", json!({"bot":bot,"routine":id,"name":id,"schedule":"daily 09:30","prompt":"go"})).await["ok"], true); assert_eq!(rpc(hub, "bots.routine_run", json!({"routine":id})).await["ok"], true); }
fn setting_of(hub: &Arc<Hub>, k: &str) -> String { log(hub).iter().rev().find(|e| e["$"] == "SettingSet" && e["key"] == k).map_or(String::new(), |e| e["value"].as_str().unwrap().to_string()) }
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

#[tokio::test] async fn a_routine_of_the_uberbot_reaches_a_run_and_never_its_chat() {
    let (hub, bots, rec, bub, chat) = uber("reach").await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    settle(&bots).await;
    let got = rec.got.lock().unwrap().clone(); assert_eq!(got.len(), 1, "{got:?}"); assert!(got[0].0.starts_with("run"), "a thread of its own"); assert!(got[0].2.starts_with("<charter>"));
    assert!(got.iter().all(|g| g.0 != chat), "nothing in the person's conversation");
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
    let ok = bots.mail_tool(&th, "mail_dispose", &json!({"input":input,"mode":"done","reason":"routine status"})).await; assert!(ok.0, "{ok:?}"); assert_eq!(ok.1["state"], "handled"); assert_eq!(ok.1["next_input"], "");
    let again = bots.mail_tool(&th, "mail_dispose", &json!({"input":input,"mode":"done","reason":"routine status"})).await; assert_eq!(again.1["state"], "already handled");
    assert!(!setting_of(&hub, &disposition_key(&th, &input)).is_empty());
    end(&hub, &th, "completed").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet").count() == 2).await; settle(&bots).await;
    let next = runs(&hub)[1].clone(); assert!(next["thread"].as_str().unwrap().starts_with("run"), "the waiting input is a fresh run, no back office"); assert_ne!(next["mail"], run["mail"]);
    assert_eq!(setting_of(&hub, &key), "[]");
    assert!(!log(&hub).iter().any(|e| e["$"] == "ThreadCreated" && e["id"].as_str().unwrap().starts_with("mailcoord-")));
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

#[tokio::test] async fn the_funnel_files_every_inbound_for_the_uberbot_and_leaves_the_rest() {
    let (hub, bots, _r, _bub, chat) = uber("funnel").await;
    let ada = bot(&hub, "ada").await; let at = bots.world().await.bot(&ada).unwrap().thread.clone();
    let room = Room(Arc::downgrade(&bots));
    let f = |r: Funnel| matches!(r, Funnel::Filed(Ok(())));
    // a thread's message, a launch report, a task's note, a wake, work's note: filed, none posted in the chat
    assert!(f(room.funnel("user", &chat, &format!("t:{at}:m1"), "a word", &origin(&format!("thread:{at}"), "thread", ""), "", &[]).await));
    let ack = json!({"$":"SettingSet","key":"autosettle.report.tx","value":"1","at":1});
    assert!(f(room.funnel("user", &chat, "t:tx:lr-1", "[Backplane] Launched thread", &origin("tx", "launch", ""), "", std::slice::from_ref(&ack)).await));
    assert!(f(room.funnel("system", &chat, "t:tx:td-1", "[Backplane] Delegated task", &origin("tx", "task", ""), "", &[]).await));
    assert!(f(room.funnel("user", &chat, "t:tx:lr-2", "Wake w1: done", &origin("tx", "wake", "w1"), "thread:tx:k", &[]).await));
    assert!(f(room.funnel("system", &chat, "w1", "work ended", &origin("backplane", "system", "work"), "", &[]).await));
    settle(&bots).await;
    let l = log(&hub); let mails: Vec<&Value> = l.iter().filter(|e| e["$"] == "MailPosted").collect(); assert_eq!(mails.len(), 5, "{mails:?}");
    assert!(mails.iter().all(|m| m["to"].as_str().unwrap().starts_with("bot:")));
    let by = |k: &str| mails.iter().find(|m| m["kind"] == k).unwrap();
    assert_eq!((by("thread")["from"].as_str().unwrap(), by("thread")["want"].as_str().unwrap()), (format!("bot:{ada}").as_str(), "act"), "a bot's thread is its bot; a direct message asks");
    assert_eq!(by("launch")["want"], "fyi"); assert_eq!(by("task")["want"], "fyi"); assert_eq!(by("wake")["id"], "wake:thread:tx:k");
    let i = l.iter().position(|e| e["$"] == "MailPosted" && e["kind"] == "launch").unwrap(); assert!(l[i..].iter().any(|e| e["key"] == "autosettle.report.tx"), "the producer's acknowledgement rides with the header");
    assert!(!l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str()), "no line in the person's conversation");
    assert!(l.iter().any(|e| e["$"] == "RunSet"), "and the mail is routed to a run");
    // the same id again only commits the acknowledgement
    let n = log(&hub).iter().filter(|e| e["$"] == "MailPosted").count(); assert!(f(room.funnel("user", &chat, "t:tx:lr-1", "x", &origin("tx", "launch", ""), "", &[]).await)); settle(&bots).await; assert_eq!(log(&hub).iter().filter(|e| e["$"] == "MailPosted").count(), n);
    // a person's message and any other thread pass; with the mailroom on a thread is delivered and filed, a bot only filed
    assert!(matches!(room.funnel("user", &chat, "m9", "hi", &origin("", "person", ""), "", &[]).await, Funnel::Deliver));
    assert!(matches!(room.funnel("user", &at, "t:x:m2", "hi", &origin("thread:x", "thread", ""), "", &[]).await, Funnel::Deliver));
    hub.commit(&json!({"$":"SettingSet","key":"mail.on","value":"on","at":2})).await.unwrap();
    assert!(matches!(room.funnel("user", &at, "t:x:m3", "[message from bob]\nhi", &origin("thread:x", "thread", ""), "", &[]).await, Funnel::Filed(_)));
    let t2 = rpc(&hub, "bots.create", json!({"name":"tmp"})).await; let _ = t2;
    assert!(matches!(room.funnel("user", "t-plain", "t:x:m4", "[message from bob]\nhi", &origin("thread:x", "thread", ""), "", &[]).await, Funnel::Tee));
}

#[tokio::test] async fn reports_go_to_the_holders_thread_and_an_ask_to_triage() {
    let (hub, bots, _r, _bub, chat) = uber("dest").await;
    let room = Room(Arc::downgrade(&bots));
    assert_eq!(room.dest(&chat).await, chat, "this machine holds the conversation"); assert_eq!(room.dest("t-other").await, "t-other");
    let (uid, me) = { let w = bots.world().await; (w.uid(), w.me()) };
    // the lease moves to m2, whose binding and link are known: the holder's thread is that machine's
    let ops = { let w = bots.world().await; w.ops(now_s() + 5, &[uber_bodies_lease("m2", 2)]) }; hub.commit_many(&ops).await.unwrap();
    hub.commit(&json!({"$":"SettingSet","key":format!("uber.link.{uid}.m2"),"value":"l2","at":3})).await.unwrap();
    hub.commit(&json!({"$":"UberOp","uid":uid,"origin":"m2","n":1,"stamp":"9999999999.000000.m2","op":crate::bots::uber::b_bind("m2", "b2", "t2", "bub"),"at":3})).await.unwrap();
    assert_eq!(room.dest(&chat).await, "l2~t2"); assert!(room.chat_is("l2~t2").await); assert!(room.chat_is(&chat).await, "this machine's thread is still one of them");
    assert_eq!(room.dest("t-other").await, "t-other"); let _ = me;
}
fn uber_bodies_lease(m: &str, t: u64) -> String { crate::bots::uber::b_lease(m, t) }

#[tokio::test] async fn a_memory_saved_before_the_first_ops_does_not_lose_who_lease_and_bind() {
    // hub's bug: an op before the minute's init made vv 1, and init never ran. Here init runs whenever this machine has no bind op, and once
    let (hub, bots, _r) = start("parity-init", "").await;
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; let bub = r["bot"].as_str().unwrap().to_string();
    until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet")).await;
    hub.commit(&json!({"$":"SettingSet","key":"machine.id","value":"m1","at":1})).await.unwrap();
    assert_eq!(rpc(&hub, "bots.remember", json!({"bot":bub,"key":"k","kind":"fact","text":"t"})).await["ok"], true);
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "UberOp").count(), 1);
    assert!(bots.uber_init(now_s()).await > 0, "the memory's op does not stop init");
    assert!(log(&hub).iter().any(|e| e["$"] == "UberOp" && e["op"].as_str().unwrap().contains("\"bind\"")));
    assert_eq!(bots.uber_init(now_s()).await, 0, "and it runs once");
}

#[tokio::test] async fn a_report_the_journal_refused_reaches_a_private_lane_and_is_not_marked_filed() {
    let (hub, bots, rec, bub, chat) = uber("failure").await;
    let _ = std::fs::remove_dir_all(hub.cfg.home.join("mail")); std::fs::write(hub.cfg.home.join("mail"), "not a folder").unwrap();
    let room = Room(Arc::downgrade(&bots)); let ack = json!({"$":"TaskDelivered","task":"k1","at":1});
    let r = room.funnel("system", &chat, "t:tx:td-1", "note", &origin("tx", "task", ""), "", std::slice::from_ref(&ack)).await;
    assert!(matches!(r, Funnel::Filed(Err(_))), "the producer hears it failed");
    until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await; settle(&bots).await;
    assert!(!log(&hub).iter().any(|e| e["$"] == "TaskDelivered"), "no acknowledgement for what was never filed");
    assert!(!log(&hub).iter().any(|e| e["$"] == "MailPosted"));
    let run = runs(&hub)[0].clone(); assert!(run["thread"].as_str().unwrap().starts_with(&format!("mailcoord-{bub}-"))); assert_eq!(run["mail"], "delivery-failed:t:tx:td-1");
    assert!(rec.rides.lock().unwrap()[0].2.contains("Internal mail delivery FAILED"));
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

// ---- the JS hub's own run of the scenario (test/bots/record_triage.mjs), compared line by line ----
const JS_TRIAGE: &str = include_str!("../../../../../test/bots/fixtures/js-triage.jsonl");
const JS_TRIAGE_CALLS: &str = include_str!("../../../../../test/bots/fixtures/js-triage-calls.json");

/// the events routing and escalation are about: a hub's run ids become ordinals, its clock, machine and uid go
/// a pair's two addresses in one order: `pair` sorts them as text, and a hub id's own digits (`-15` before `-7`) differ from run to run
fn pair_sorted(s: &str) -> String {
    let (mut o, mut rest) = (String::new(), s);
    while let Some(i) = rest.find("pair:") {
        let (head, tail) = rest.split_at(i + 5); o += head;
        let end = tail.find(|c| c == '"' || c == '\\').unwrap_or(tail.len()); let (id, after) = tail.split_at(end);
        match id.split_once('|') { Some((a, b)) if a > b => { o += &format!("{b}|{a}") } _ => o += id }
        rest = after;
    }
    o + rest
}
fn triage_view(ev: &[Value]) -> Vec<String> {
    let mine = |k: &str| ["run.", "triage.", "mail.private.", "owner.mail.pending."].iter().any(|p| k.starts_with(p)) || k.starts_with("told.tell") || (k.starts_with("account.thread.") && (k.contains(".run") || k.contains("mailcoord")));
    let (uid, me): (String, String) = (ev.iter().find(|e| e["$"] == "UberSet").map_or(String::new(), |e| e["uid"].as_str().unwrap().into()), ev.iter().find(|e| e["$"] == "UberOp").map_or(String::new(), |e| e["origin"].as_str().unwrap().into()));
    let keep: Vec<Value> = ev.iter().filter(|e| { let (k, id) = (e["$"].as_str().unwrap_or(""), e["id"].as_str().unwrap_or(""));
        let ours = id.starts_with("run") || id.starts_with("mailcoord-");
        match k { "RunSet" | "MailMarked" | "DecisionLogged" | "ConvSet" | "MailPosted" | "MessageFrom" => !(k == "MessageFrom" && e["kind"] != "tell-person"), "ThreadCreated" | "ModesSet" => ours, "SettingSet" => mine(e["key"].as_str().unwrap_or("")), "MessagePosted" => id.is_empty() && e["msg"].as_str().unwrap_or("").starts_with("tell"), _ => false } })
        .map(|e| { let mut o = e.clone(); let m = o.as_object_mut().unwrap(); m.remove("at"); if m.contains_key("worktree") { m.insert("worktree".into(), json!("<w>")); } o }).collect();
    let mut seen: Vec<String> = vec![];
    keep.iter().map(|e| {
        let s = serde_json::to_string(e).unwrap().replace(&uid, "<uid>").replace(&me, "<me>"); let cs: Vec<char> = s.chars().collect(); let (mut o, mut i) = (String::new(), 0);
        while i < cs.len() {
            // <letters><10 digits>-<digits>: an id the hub made
            let mut j = i; while j < cs.len() && cs[j].is_ascii_lowercase() { j += 1 }
            let mut d = j; while d < cs.len() && cs[d].is_ascii_digit() { d += 1 }
            if d - j == 10 && d < cs.len() && cs[d] == '-' && cs.get(d + 1).map_or(false, |c| c.is_ascii_digit()) && (i == 0 || !cs[i - 1].is_ascii_alphanumeric()) {
                let mut e2 = d + 1; while e2 < cs.len() && cs[e2].is_ascii_digit() { e2 += 1 }
                let tok: String = cs[i..e2].iter().collect(); let pre: String = cs[i..j].iter().collect();
                let n = seen.iter().position(|x| *x == tok).unwrap_or_else(|| { seen.push(tok); seen.len() - 1 }); o += &format!("<{pre}#{n}>"); i = e2; continue
            }
            o.push(cs[i]); i += 1
        }
        pair_sorted(&unclock(&o))
    }).collect()
}
// Off the gate: parity with the JS hub is not a goal for the uberbot. It reads a report's `size`, which holds a thread id's digits, and those differ from run to run (`-147` here, `-7` there),
// so it is red whatever the code is. The behaviours it walks have tests of their own in this file. Run it by hand with --ignored.
#[ignore = "compares with a JS recording; a hub id's length moves a mail's size"]
#[tokio::test] async fn js_parity_triage() {
    // the scenario of record_triage.mjs on the Rust hub: a turn here is the events a stand-in's turn leaves. Compared with the JS hub's log, line by line.
    std::env::set_var("TZ", "Etc/UTC");
    let (hub, bots, _rec) = start("parity-triage", "").await; let room = Room(Arc::downgrade(&bots));
    let ada = bot(&hub, "ada").await;
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; let bub = r["bot"].as_str().unwrap().to_string();
    until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().filter(|e| e["$"] == "WorktreeSet").count() == 2).await;
    hub.commit(&json!({"$":"SettingSet","key":"machine.id","value":"machine-one","at":1})).await.unwrap(); bots.uber_init(now_s()).await;
    let one = |id: &str, name: &str, p: &str| json!({"bot":bub,"routine":id,"name":name,"at":"in 3d","prompt":p});
    let next = |n: usize| { let (h, b) = (hub.clone(), bots.clone()); async move { until(&h, |l| l.iter().filter(|e| e["$"] == "RunSet").count() >= n).await; settle(&b).await; runs(&h)[n - 1].clone() } };
    let th = |r: &Value| r["thread"].as_str().unwrap().to_string();
    // a run with no receipt: its back office
    rpc(&hub, "bots.routine", one("ra", "quick", "mode:plain quick report")).await; rpc(&hub, "bots.routine_run", json!({"routine":"ra"})).await;
    let r1 = next(1).await; turn(&hub, &th(&r1), "completed").await; let l1 = next(2).await; turn(&hub, &th(&l1), "completed").await; settle(&bots).await;
    // disposed
    rpc(&hub, "bots.routine", one("rb", "slow", "mode:stop slow report")).await; rpc(&hub, "bots.routine_run", json!({"routine":"rb"})).await;
    let r2 = next(3).await; running(&hub, &th(&r2)).await; settle(&bots).await; let i2 = r2["mail"].as_str().unwrap();
    let want: Vec<Value> = serde_json::from_str(JS_TRIAGE_CALLS).unwrap(); let call = |tag: &str| want.iter().find(|c| c["tag"] == tag).unwrap().clone();
    let text = |c: &Value| c["result"]["content"][0]["text"].as_str().unwrap().to_string(); let err = |c: &Value| c["result"]["isError"].as_bool().unwrap();
    let same = |tag: &str, got: (bool, Value)| { let c = call(tag); assert_eq!(!got.0, err(&c), "{tag}"); let w: Value = serde_json::from_str(&text(&c)).unwrap(); for k in ["state", "scope", "error", "ok"] { assert_eq!(got.1.get(k), w.get(k), "{tag}: {k}") } };
    same("wrong input", bots.mail_tool(&th(&r2), "mail_dispose", &json!({"input":"nope","mode":"done","reason":"x"})).await);
    same("done", bots.mail_tool(&th(&r2), "mail_dispose", &json!({"input":i2,"mode":"done","reason":"routine status"})).await);
    same("again", bots.mail_tool(&th(&r2), "mail_dispose", &json!({"input":i2,"mode":"done","reason":"routine status"})).await);
    same("decide", bots.mail_tool(&th(&r2), "decide", &json!({"text":"filed it","reason":"routine"})).await);
    end(&hub, &th(&r2), "completed").await; settle(&bots).await;
    // escalated with a key, told once
    rpc(&hub, "bots.routine", one("rc", "escalated", "mode:stop to escalate")).await; rpc(&hub, "bots.routine_run", json!({"routine":"rc"})).await;
    let r3 = next(4).await; running(&hub, &th(&r3)).await; settle(&bots).await; let i3 = r3["mail"].as_str().unwrap();
    same("no input", bots.mail_tool(&th(&r3), "escalate", &json!({"to":"person","text":"x"})).await);
    same("keyed", bots.mail_tool(&th(&r3), "escalate", &json!({"to":"person","text":"mode:stop it finished","input":i3,"key":"ev-1"})).await);
    let l3 = next(5).await; running(&hub, &th(&l3)).await; settle(&bots).await;
    same("tell", bots.mail_tool(&th(&l3), "tell_person", &json!({"text":"The report is in.","key":"ev-1"})).await);
    same("tell again", bots.mail_tool(&th(&l3), "tell_person", &json!({"text":"The report is in.","key":"ev-1"})).await);
    same("tell bad args", bots.mail_tool(&th(&l3), "tell_person", &json!({"text":"x","key":"k","extra":"no"})).await);
    same("notify from a back office", bots.notify_relay(&th(&l3), &json!({"reason":"r","text":"t"})).await.unwrap());
    end(&hub, &th(&r3), "completed").await; settle(&bots).await; end(&hub, &th(&l3), "completed").await; settle(&bots).await;
    // stopped
    rpc(&hub, "bots.routine", one("rd", "held", "mode:stop to stop")).await; rpc(&hub, "bots.routine_run", json!({"routine":"rd"})).await;
    let r4 = next(6).await; running(&hub, &th(&r4)).await; settle(&bots).await;
    end(&hub, &th(&r4), "interrupted").await; room.stopping(&th(&r4)).await; settle(&bots).await;
    assert_eq!(rpc(&hub, "bots.routine_run", json!({"routine":"rd"})).await["ok"], false, "a done routine is not run again");
    // another bot's report, then a thread's word for the uberbot while that run is live
    let at = bots.world().await.bot(&ada).unwrap().thread.clone();
    rpc(&hub, "bots.say", json!({"bot":ada,"text":"mode:plain report please"})).await; turn_said(&hub, &at, "completed", "REPLY mode:plain report please").await; // the recorded stand-in's words: a report's size is in the log
    let r5 = next(7).await; running(&hub, &th(&r5)).await; settle(&bots).await;
    let chat = bots.world().await.triage_thread();
    assert!(matches!(room.funnel("user", &chat, &format!("t:{at}:m{}-9", now_s()), "mode:plain a word for the uberbot", &origin(&format!("thread:{at}"), "thread", ""), "", &[]).await, Funnel::Filed(Ok(())))); settle(&bots).await;
    let js: Vec<Value> = JS_TRIAGE.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let (a, b) = (triage_view(&js), triage_view(&log(&hub)));
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() { assert_eq!(x, y, "line {i}: JS left, Rust right") }
    assert_eq!(a.len(), b.len(), "the same lines\nJS: {:#?}\nRust: {:#?}", &a[a.len().min(b.len())..], &b[a.len().min(b.len())..]);
}

#[tokio::test] async fn a_bots_agent_is_told_who_it_is_and_a_run_only_its_role() {
    let (hub, bots, _r, bub, chat) = uber("prompt").await; let ada = rpc(&hub, "bots.create", json!({"name":"ada","persona":"dry and brief"})).await["bot"].as_str().unwrap().to_string();
    until(&hub, |l| l.iter().filter(|e| e["$"] == "WorktreeSet").count() == 2).await;
    let at = bots.world().await.bot(&ada).unwrap().thread.clone();
    let p = bots.bot_prompt(&at).await; assert!(p.contains("# You are ada, a Backplane bot") && p.contains("dry and brief") && crate::plat::tmp::sl(&p).contains(&format!("/bots/{ada})")), "{p}"); assert!(!p.contains("You are the uberbot"));
    assert!(p.contains("full absolute path under that project's folder"), "regular bot prompt instructs absolute paths: {p}");
    assert!(p.contains("A room pauses after 12 messages in a row") && p.contains("in their time zone, which is "), "{p}"); // the zone itself is the host's, or whatever TZ another test of this process set
    let u = bots.bot_prompt(&chat).await; assert!(u.contains("# You are the uberbot") && u.contains("<recent_private_triage_assessments>"), "{u}");
    assert!(u.contains("full absolute paths rooted in the owning project's folder"), "uberbot prompt instructs absolute paths: {u}");
    assert_eq!(bots.bot_prompt("t-plain").await, "", "a plain thread has no bot part");
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await; settle(&bots).await;
    let th = runs(&hub)[0]["thread"].as_str().unwrap().to_string(); let r = bots.bot_prompt(&th).await;
    assert!(r.starts_with("\n# Private coordinator mailroom") && !r.contains("# You are bub"), "a triage run borrows no persona: {r}");
    assert!(r.contains("full absolute project-rooted file paths"), "triage run prompt instructs absolute paths: {r}");
    assert!(crate::bots::mail::escalate::PRIVATE_BRIEF.contains("full absolute paths rooted in the owning project folder"));
    assert!(crate::bots::mail::tools::tool("tell_person")["inputSchema"]["properties"]["text"]["description"].as_str().unwrap().contains("full absolute paths"));
    assert!(include_str!("../tools.json").contains("full absolute paths under their project folder"));
    assert_eq!(rpc(&hub, "bots.remember", json!({"bot":ada,"key":"tea","kind":"pref","text":"likes tea"})).await["ok"], true);
    assert!(crate::bots::mail::prompt::memory(&*bots.world().await, &at, "anything", now_s()).contains("likes tea"), "what a turn starts with");
}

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

#[tokio::test] async fn a_held_input_keeps_a_ticket_and_a_snooze_reopens_with_the_mailroom_on() {
    let (hub, bots, _r, bub, _) = uber("legacy").await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await; settle(&bots).await;
    let th = runs(&hub)[0]["thread"].as_str().unwrap().to_string(); running(&hub, &th).await; settle(&bots).await;
    assert!(bots.owner_records().await.is_empty(), "the run claimed its input");
    Room(Arc::downgrade(&bots)).stopping(&th).await; end(&hub, &th, "interrupted").await; settle(&bots).await;
    bots.owner_legacy().await; assert_eq!(bots.owner_records().await.len(), 1, "a stopped input is waiting again");
    hub.commit_many(&[json!({"$":"SettingSet","key":"mail.on","value":"on","at":1}), json!({"$":"MailMarked","bot":bub,"conv":"routine:r1","status":"snoozed","seen":0,"until":50,"at":1})]).await.unwrap();
    bots.mail_due(40).await; assert!(!log(&hub).iter().any(|e| e["$"] == "MailMarked" && e["status"] == "unread"), "not yet");
    bots.mail_due(60).await; assert!(log(&hub).iter().any(|e| e["$"] == "MailMarked" && e["status"] == "unread" && e["conv"] == "routine:r1"));
}

#[tokio::test] async fn a_room_a_thread_message_names_gets_the_message_with_where_it_was_said() {
    let (hub, bots, _rec, _bub, _chat) = uber("roommention").await; let ada = bot(&hub, "ada").await;
    assert_eq!(rpc(&hub, "bots.room", json!({"room":"r9","name":"ops lab","members":ada.clone()})).await["ok"], true);
    bots.room_mentions("t-plain", vec!["r9".into(), "gone".into()], "see #ops-lab please").await; settle(&bots).await;
    let l = log(&hub); let posts: Vec<&Value> = l.iter().filter(|e| e["$"] == "RoomPosted" && e["room"] == "r9").collect();
    assert_eq!(posts.len(), 1, "one post, the missing room skipped: {posts:?}"); assert_eq!(posts[0]["from"], "you");
    assert!(posts[0]["text"].as_str().unwrap().starts_with("[from the thread \"") && posts[0]["text"].as_str().unwrap().ends_with("see #ops-lab please"), "{:?}", posts[0]["text"]);
}

// ---- Done is material (mail/done.rs): a launched thread's finish reaches the person once, near-simultaneous finishes go out together, progress stays quiet ----
/// what the agents lane does with a launched thread's report to the uberbot (`launch_tell` → the funnel)
async fn report(bots: &Arc<Bots>, chat: &str, from: &str, kind: &str, text: &str) {
    let msg = format!("t:{from}:lr-{}", rand_n()); let o = origin(from, kind, "");
    assert!(matches!(Room(Arc::downgrade(bots)).funnel("user", chat, &msg, text, &o, "", &[]).await, Funnel::Filed(Ok(()))), "filed for the uberbot");
}
fn rand_n() -> u64 { static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1); N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) }
/// the assistant lines the person's Bub chat shows: in the uberbot's conversation, not left out as a backend turn's reply
fn shown_lines(hub: &Arc<Hub>, chat: &str) -> Vec<String> {
    let rows: Vec<Value> = log(hub).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat).collect();
    let hid = crate::present::thread::backend_replies(rows.iter().map(|e| (e["msg"].as_str().unwrap(), true, e["role"].as_str().unwrap(), e["text"].as_str().unwrap())), true);
    rows.iter().filter(|e| e["role"] == "assistant" && !hid.contains(e["msg"].as_str().unwrap()) && !crate::present::thread::hidden(true, e["msg"].as_str().unwrap(), "assistant", e["text"].as_str().unwrap())).map(|e| e["text"].as_str().unwrap().to_string()).collect()
}
async fn due_now(hub: &Arc<Hub>, bots: &Arc<Bots>, bub: &str) { hub.commit(&json!({"$":"SettingSet","key":crate::bots::mail::done::due_key(bub),"value":"1","at":now_s()})).await.unwrap(); bots.done_tick().await; settle(bots).await }
/// the gate's batch is due now (its 30 minutes are over): the tick sends it
async fn tell_now(hub: &Arc<Hub>, bots: &Arc<Bots>, bub: &str) { hub.commit(&json!({"$":"SettingSet","key":crate::bots::mail::gate::due_key(bub),"value":"1","at":now_s()})).await.unwrap(); bots.done_tick().await; settle(bots).await }
/// GitHub's word, in a test: this ref is merged or published
fn verified(r: &str) { let r = crate::bots::mail::gate::Ref::parse(r).unwrap(); crate::bots::mail::gate::test_verified().lock().unwrap().insert(r.key()); }
/// the tell_person key a done lane's brief gives it
fn lane_tell_key(rec: &Arc<Rec>, lane: &str) -> String { let ride = rec.rides.lock().unwrap().iter().find(|r| r.0 == lane).cloned().unwrap(); ride.2.split("tell_person key: ").nth(1).unwrap().lines().next().unwrap().to_string() }
fn lanes(hub: &Arc<Hub>, bub: &str) -> Vec<String> { runs(hub).iter().filter_map(|r| r["thread"].as_str().filter(|t| t.starts_with(&format!("mailcoord-{bub}-"))).map(str::to_string)).collect() }

#[tokio::test] async fn a_launched_thread_finishing_reaches_the_persons_chat_as_exactly_one_line() {
    let (hub, bots, rec, bub, chat) = uber("done-one").await;
    let text = crate::agents::launch::note("t1794400000-1", "KiCad embed", "completed", "Landed 1a2b3c4 on main: KiCad opens inside the Board tab.\nDetails follow.");
    report(&bots, &chat, "t1794400000-1", "launch", &text).await; settle(&bots).await;
    assert!(runs(&hub).is_empty(), "a finish is no triage run to keep quiet: it joins the done batch");
    assert!(setting_of(&hub, &crate::bots::mail::done::batch_key(&bub)).contains("KiCad embed"));
    bots.done_tick().await; settle(&bots).await; assert!(lanes(&hub, &bub).is_empty(), "the batch waits for its window");
    due_now(&hub, &bots, &bub).await;
    let ls = lanes(&hub, &bub); assert_eq!(ls.len(), 1, "one lane for the batch");
    let ride = rec.rides.lock().unwrap().iter().find(|r| r.0 == ls[0]).cloned().unwrap();
    assert!(ride.2.contains("pref.fewer-progress-notes") && ride.2.contains("KiCad embed") && ride.2.contains("Running hub build:") && ride.2.contains("tell_person key: done:") && ride.2.contains("full absolute path under its project folder"), "{}", ride.2);
    let key = ride.2.split("tell_person key: ").nth(1).unwrap().lines().next().unwrap().to_string();
    running(&hub, &ls[0]).await; settle(&bots).await;
    let line = "KiCad embed landed (1a2b3c4): not in your running build yet, it needs a hub restart; then open a board and press Open in KiCad.";
    let rf = "commit:BackplaneWorks/Backplane@1a2b3c4";
    assert!(!bots.mail_tool(&ls[0], "tell_person", &json!({"text":line,"key":key,"ref":rf})).await.0, "a tell names its kind"); settle(&bots).await;
    assert!(!bots.mail_tool(&ls[0], "tell_person", &json!({"text":line,"key":key,"kind":"landed"})).await.0, "and its ref"); settle(&bots).await;
    assert!(!bots.mail_tool(&ls[0], "tell_person", &json!({"text":line,"key":key,"kind":"landed","ref":rf})).await.0, "a commit GitHub does not have on main"); settle(&bots).await;
    verified(rf);
    assert!(bots.mail_tool(&ls[0], "tell_person", &json!({"text":line,"key":key,"kind":"landed","ref":rf})).await.0); settle(&bots).await;
    assert!(bots.mail_tool(&ls[0], "tell_person", &json!({"text":line,"key":key,"kind":"landed","ref":rf})).await.0); settle(&bots).await;
    end(&hub, &ls[0], "completed").await; settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty(), "a landing waits for the batch"); tell_now(&hub, &bots, &bub).await;
    assert_eq!(shown_lines(&hub, &chat), vec![line.to_string()], "one visible line, shown although the chat's last input was the hub's");
    let posted: Vec<Value> = log(&hub).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["role"] == "assistant").collect();
    assert!(posted[0]["msg"].as_str().unwrap().starts_with("tell:"), "{posted:?}");
    // the same report routed again (the owner's outbox walk routes pending tickets again and again) is not a second finish
    let body = { let w = bots.world().await; let m = log(&hub).into_iter().find(|e| e["$"] == "MailPosted" && e["kind"] == "launch").unwrap(); let conv = m["conv"].as_str().unwrap();
        crate::bots::mail::Body { conv: w.mail.conv(conv), mail: w.mail.headers(conv).iter().find(|h| h.id == m["id"].as_str().unwrap()).cloned().unwrap(), text: text.clone() } };
    bots.route_body(body).await; due_now(&hub, &bots, &bub).await;
    assert_eq!(lanes(&hub, &bub).len(), 1, "no second lane"); assert!(runs(&hub).len() == 1, "and no triage run");
    assert_eq!(shown_lines(&hub, &chat).len(), 1);
}

#[tokio::test] async fn two_finishes_within_a_minute_are_one_lane_and_a_silent_lanes_digest_is_never_told() {
    let (hub, bots, rec, bub, chat) = uber("done-two").await;
    report(&bots, &chat, "t1794400000-2", "launch", &crate::agents::launch::note("t1794400000-2", "Sync-token fix", "completed", "Landed 5d6e7f8 on main.")).await;
    report(&bots, &chat, "t1794400000-3", "launch", &crate::agents::launch::note("t1794400000-3", "Scroll fixes", "completed", "Chat scrolls up without jumps.")).await; settle(&bots).await;
    assert!(runs(&hub).is_empty());
    due_now(&hub, &bots, &bub).await;
    let ls = lanes(&hub, &bub); assert_eq!(ls.len(), 1, "both finishes in one lane");
    let ride = rec.rides.lock().unwrap().iter().find(|r| r.0 == ls[0]).cloned().unwrap(); assert!(ride.2.contains("Sync-token fix") && ride.2.contains("Scroll fixes") && ride.2.contains("Finished (2)"));
    // the lane says nothing and ends: the hub's digest names no verified ref, so nothing is posted (Nov 20: 56 "Done: …" digests reached the person)
    running(&hub, &ls[0]).await; settle(&bots).await; end(&hub, &ls[0], "completed").await; settle(&bots).await;
    end(&hub, &ls[0], "failed").await; settle(&bots).await; tell_now(&hub, &bots, &bub).await;
    let shown = shown_lines(&hub, &chat); assert!(shown.is_empty(), "{shown:?}");
    assert!(!rec.rides.lock().unwrap().iter().any(|r| r.1.starts_with("lost:")), "a done lane is not handed over as lost");
    bots.done_tick().await; settle(&bots).await; assert_eq!(lanes(&hub, &bub).len(), 1, "nothing left to flush");
}

#[tokio::test] async fn progress_pings_and_unfinished_reports_put_no_line_in_the_persons_chat() {
    let (hub, bots, _rec, bub, chat) = uber("done-none").await;
    report(&bots, &chat, "t1794400000-4", "thread", "Still building: 3 of 7 crates done.").await;
    report(&bots, &chat, "t1794400000-4", "launch", &crate::agents::launch::note("t1794400000-4", "Windows #1102", "finished its turn and waits for an answer", "Which installer, MSI or MSIX?")).await;
    report(&bots, &chat, "t1794400000-4", "launch", &crate::agents::launch::note("t1794400000-4", "Windows #1102", "failed", "rate limited")).await; settle(&bots).await;
    assert_eq!(setting_of(&hub, &crate::bots::mail::done::batch_key(&bub)), "", "no finish among them");
    due_now(&hub, &bots, &bub).await;
    assert!(lanes(&hub, &bub).is_empty(), "no done lane");
    assert!(shown_lines(&hub, &chat).is_empty(), "nothing in the person's chat: progress goes to quiet triage");
}

#[test] fn the_owners_preferences_reach_the_mailroom_lanes_reporting_ones_first() {
    let m = |k: &str, t: &str, at: u64| crate::bots::world::Mem { bot: "b".into(), key: k.into(), kind: "pref".into(), text: t.into(), tags: String::new(), created: at, updated: at };
    let mut ms: Vec<crate::bots::world::Mem> = (0..40).map(|i| m(&format!("pref.other-{i}"), &"x".repeat(400), 100 + i)).collect();
    ms.push(m("pref.report-completions", "When work the person asked for lands or finishes, tell them right away in one short line.", 1));
    let refs: Vec<&crate::bots::world::Mem> = ms.iter().collect();
    let b = crate::bots::mail::route::pref_block(&refs);
    assert!(b.contains("<owner_preferences>") && b.contains("pref.report-completions") && b.contains("Obey them over this brief"), "an old reporting rule is kept ahead of newer others");
    assert!(b.chars().count() < 6400);
    assert!(!crate::bots::mail::route::mem_block(&refs, "anything", 200).contains("pref.report-completions"), "the <memory> block alone loses it");
}

// ---- The tell gate (mail/gate.rs; Nov 20, the person: "I'm getting 30 billion KiCad messages, please fix that") ----
const QUIET: [&str; 10] = ["Nothing landed, and your build is unchanged. PR #1361 is pushed and the Integrator runs its checks.",
    "No new results: Integrator has passed my decision to the lanes.", "KiCad: still nothing to try. The macOS first-click fix is written.",
    "PR #1410 passed review and is landing now, but it isn't on main yet.", "The Follow lane's fix build is compiled for Windows and queued with Carbon. No results yet.",
    "PR #1400 is rebased; the Mac mini compile passed. It is not landed yet.", "Still testing the bp.13.3 Mac run on the Mac mini.",
    "Two landings stopped short, both for reasons outside the changes. Nothing was merged.", "PR #1418 is in review with the Integrator.",
    "The Windows freeze probe is written but nothing new has run on bp-win yet."];

#[tokio::test] async fn a_burst_of_twenty_lead_turn_ends_with_no_landing_tells_the_person_nothing() {
    let (hub, bots, rec, bub, chat) = uber("gate-burst").await;
    let lead = "t1794519048-116";
    for i in 0..20 { report(&bots, &chat, lead, "launch", &crate::agents::launch::note(lead, "Lead: KiCad", "completed", &format!("{}\nRound {i} details.", QUIET[i % QUIET.len()]))).await }
    settle(&bots).await; due_now(&hub, &bots, &bub).await; tell_now(&hub, &bots, &bub).await;
    assert!(lanes(&hub, &bub).is_empty(), "a no-change turn-end spawns no lane");
    assert_eq!(shown_lines(&hub, &chat), Vec::<String>::new(), "twenty no-change turn-ends: no message");
    // a turn-end whose first line says nothing either way gets a lane; the lane's no-change tells are refused by the hub, and its silent digest is no landing
    hub.commit(&json!({"$":"MemorySaved","bot":bub,"key":"pref.fewer-progress-notes","kind":"pref","text":"Don't send \"still in progress, nothing to try\" updates. Speak only when something lands, finishes, or needs them.","tags":"","at":5})).await.unwrap();
    report(&bots, &chat, lead, "launch", &crate::agents::launch::note(lead, "Lead: KiCad", "completed", "Round 21 report from the lanes.")).await; settle(&bots).await;
    due_now(&hub, &bots, &bub).await; let ls = lanes(&hub, &bub); assert_eq!(ls.len(), 1);
    let key = lane_tell_key(&rec, &ls[0]); running(&hub, &ls[0]).await; settle(&bots).await;
    for (i, k) in ["landed", "release", "needs_you"].iter().cycle().take(20).enumerate() {
        let r = bots.mail_tool(&ls[0], "tell_person", &json!({"text":format!("KiCad: {}", QUIET[i % QUIET.len()]),"key":format!("{key}-{i}"),"kind":k})).await;
        assert!(!r.0, "refused: {i} {k}"); assert!(r.1["error"].as_str().unwrap().contains("pref.fewer-progress-notes"), "the refusal quotes the person's rule: {}", r.1);
    }
    end(&hub, &ls[0], "completed").await; settle(&bots).await; tell_now(&hub, &bots, &bub).await;
    assert_eq!(shown_lines(&hub, &chat), Vec::<String>::new(), "nothing told: no tell passed, and the hub's digest of progress is not told");
}

#[tokio::test] async fn three_landings_within_ten_minutes_are_one_message_and_the_next_waits_its_thirty_minutes() {
    let (hub, bots, rec, bub, chat) = uber("gate-three").await;
    let mut said = vec![];
    for (i, (th, sha)) in [("t1794400001-1", "5f3811dc45"), ("t1794400001-2", "a5e910b3e"), ("t1794400001-3", "fdf63299f")].iter().enumerate() {
        report(&bots, &chat, th, "launch", &crate::agents::launch::note(th, &format!("Fix {i}"), "completed", &format!("Landed {sha} on main."))).await; settle(&bots).await;
        due_now(&hub, &bots, &bub).await; let ls = lanes(&hub, &bub); assert_eq!(ls.len(), i + 1); let lane = ls.iter().find(|l| !said.iter().any(|(x, _): &(String, String)| x == *l)).unwrap().clone();
        let key = lane_tell_key(&rec, &lane); running(&hub, &lane).await; settle(&bots).await;
        let line = format!("Fix {i} landed on main ({sha}); it will be in your next build."); let rf = format!("commit:BackplaneWorks/Backplane@{sha}"); verified(&rf);
        let r = bots.mail_tool(&lane, "tell_person", &json!({"text":line,"key":key,"kind":"landed","ref":rf})).await; assert!(r.0 && r.1["told"] == "batched", "{}", r.1);
        assert!(r.1["sends_at"].as_u64().unwrap() >= now_s() + crate::bots::mail::gate::BATCH - 5, "collected for 30 minutes");
        end(&hub, &lane, "completed").await; settle(&bots).await; said.push((lane, line));
        assert!(shown_lines(&hub, &chat).is_empty(), "collected, not sent");
    }
    tell_now(&hub, &bots, &bub).await;
    let shown = shown_lines(&hub, &chat); assert_eq!(shown.len(), 1, "three landings, one message: {shown:?}");
    for (_, l) in &said { assert!(shown[0].contains(l.as_str()), "{}", shown[0]) }
    // a fourth landing right after waits 30 minutes from that message
    report(&bots, &chat, "t1794400001-4", "launch", &crate::agents::launch::note("t1794400001-4", "Fix 4", "completed", "Landed 335f784238 on main.")).await; settle(&bots).await;
    due_now(&hub, &bots, &bub).await; let lane = lanes(&hub, &bub).into_iter().find(|l| !said.iter().any(|(x, _)| x == l)).unwrap();
    let key = lane_tell_key(&rec, &lane); running(&hub, &lane).await; settle(&bots).await;
    verified("commit:BackplaneWorks/Backplane@335f784238");
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":"Fix 4 landed on main (335f784238).","key":key,"kind":"landed","ref":"commit:BackplaneWorks/Backplane@335f784238"})).await;
    assert!(r.0 && r.1["told"] == "batched" && r.1["sends_at"].as_u64().unwrap() >= now_s() + crate::bots::mail::gate::BATCH - 5, "{}", r.1);
    bots.done_tick().await; settle(&bots).await; assert_eq!(shown_lines(&hub, &chat).len(), 1, "never several in a row");
}

#[tokio::test] async fn a_tell_that_needs_the_person_goes_at_once_with_what_was_collected_but_never_twice_a_minute() {
    let (hub, bots, rec, bub, chat) = uber("gate-needs").await;
    report(&bots, &chat, "t1794400002-1", "launch", &crate::agents::launch::note("t1794400002-1", "Lead: KiCad", "completed", "Landed 9dfb99ed5 on main; the licence choice is yours to make.")).await; settle(&bots).await;
    due_now(&hub, &bots, &bub).await; let lane = lanes(&hub, &bub)[0].clone(); let key = lane_tell_key(&rec, &lane); running(&hub, &lane).await; settle(&bots).await;
    verified("pr:BackplaneWorks/Backplane#1406");
    assert!(bots.mail_tool(&lane, "tell_person", &json!({"text":"PR #1406 landed on main (9dfb99ed5).","key":format!("{key}-a"),"kind":"landed","ref":"BackplaneWorks/Backplane#1406"})).await.0);
    for q in ["q-lic", "q-priv"] { hub.commit(&json!({"$":"AskOpened","id":q,"thread":"t1794400002-1","kind":"question","tool":"AskUserQuestion","detail":"x","options":"","at":now_s()})).await.unwrap(); }
    assert!(shown_lines(&hub, &chat).is_empty());
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":"KiCad bp.13.x licence: GPL-only or keep the extra notices? Your call.","key":format!("{key}-b"),"kind":"needs_you","ref":"ask:q-lic"})).await;
    assert!(r.0 && r.1["told"] == "now", "{}", r.1); settle(&bots).await;
    let shown = shown_lines(&hub, &chat); assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].starts_with("- KiCad bp.13.x licence") && shown[0].contains("PR #1406 landed"), "the ask first, the landing with it: {}", shown[0]);
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":"Approve the Mac mini privacy prompt?","key":format!("{key}-c"),"kind":"needs_you","ref":"ask:q-priv"})).await;
    assert!(r.0 && r.1["told"] == "batched", "a second ask within a minute waits: {}", r.1); settle(&bots).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1);
}

#[tokio::test] async fn a_missing_git_ask_is_the_persons_and_never_starts_mailroom_work() {
    // bare gate on a stock Ubuntu (no git, a44963adbc): every turn opened an Install Git ask (agents/snapguard.rs). The person's thread's ask went to the
    // uberbot as mail; its run's own ask became a private lane; the lane's own ask was filed as new mail, which started a run, whose ask... 4966 turns in
    // twenty minutes, the hub at 5.4 GB. The ask is the person's (the thread shows it, Install Git answers it): the mailroom starts nothing for it.
    let git = crate::agents::snapguard::GIT_TOOL;
    let (hub, bots, _r, bub, _) = uber("gitask").await;
    hub.commit(&json!({"$":"ThreadCreated","id":"tg","project":"","title":"Board","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();
    hub.commit(&json!({"$":"AskOpened","id":"ag","thread":"tg","kind":"input","tool":git,"detail":"Not started: git is not installed","options":"Install Git\nNot now","at":2})).await.unwrap();
    settle(&bots).await;
    assert!(runs(&hub).is_empty(), "the person's Install Git ask starts no run: {:?}", runs(&hub));
    // a run's and a lane's own Install Git ask: no lane, no new mail, no new run
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await; settle(&bots).await;
    let run = runs(&hub)[0]["thread"].as_str().unwrap().to_string();
    hub.commit(&json!({"$":"AskOpened","id":"ar","thread":run,"kind":"input","tool":git,"detail":"Not started: git is not installed","options":"Install Git\nNot now","at":3})).await.unwrap();
    settle(&bots).await;
    assert_eq!(runs(&hub).len(), 1, "a run's own Install Git ask opens no private lane");
    turn(&hub, &run, "completed").await; until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet").count() == 2).await; settle(&bots).await;
    let lane = runs(&hub)[1]["thread"].as_str().unwrap().to_string(); assert!(lane.starts_with(&format!("mailcoord-{bub}-")), "{lane}");
    let mails = log(&hub).iter().filter(|e| e["$"] == "MailPosted").count();
    hub.commit(&json!({"$":"AskOpened","id":"al","thread":lane,"kind":"input","tool":git,"detail":"Not started: git is not installed","options":"Install Git\nNot now","at":4})).await.unwrap();
    settle(&bots).await;
    assert_eq!(runs(&hub).len(), 2, "a lane's own Install Git ask starts no run");
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "MailPosted").count(), mails, "and files no mail");
    // any other ask of the person's thread still reaches the uberbot
    hub.commit(&json!({"$":"AskOpened","id":"ab","thread":"tg","tool":"Bash","detail":"rm x","at":5})).await.unwrap();
    settle(&bots).await;
    assert!(log(&hub).iter().filter(|e| e["$"] == "MailPosted").count() > mails, "a Bash ask is still mail for the uberbot");
}

#[tokio::test] async fn an_ask_raised_inside_the_mailroom_is_never_mail_whatever_its_tool() {
    // the Install Git loop's shape with any ask: a lane's ask filed as mail started a run, whose ask started a lane... Mail is the person's
    // message or a report meant for the person; an ask of a lane, a run or a bot's own thread stays where it was raised.
    let (hub, bots, _r, bub, _) = uber("askloop").await;
    routine(&hub, &bub, "r1").await; until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await; settle(&bots).await;
    let run = runs(&hub)[0]["thread"].as_str().unwrap().to_string();
    turn(&hub, &run, "completed").await; until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet").count() == 2).await; settle(&bots).await;
    let lane = runs(&hub)[1]["thread"].as_str().unwrap().to_string(); assert!(lane.starts_with(&format!("mailcoord-{bub}-")), "{lane}");
    let mails = |hub: &Arc<Hub>| log(hub).iter().filter(|e| e["$"] == "MailPosted").count(); let m0 = mails(&hub);
    hub.commit(&json!({"$":"AskOpened","id":"al","thread":lane,"kind":"approval","tool":"Bash","detail":"rm x","at":3})).await.unwrap();
    settle(&bots).await;
    assert_eq!(runs(&hub).len(), 2, "a lane's own Bash ask starts no run: {:?}", runs(&hub));
    assert_eq!(mails(&hub), m0, "and files no mail");
    // another bot's own thread: its ask stays there too
    let r = rpc(&hub, "bots.create", json!({"name":"ada"})).await; let ada = r["bot"].as_str().unwrap().to_string();
    let ada_th = bots.world().await.bot(&ada).unwrap().thread.clone();
    hub.commit(&json!({"$":"AskOpened","id":"aa","thread":ada_th,"kind":"approval","tool":"Bash","detail":"rm y","at":4})).await.unwrap();
    settle(&bots).await;
    assert_eq!(runs(&hub).len(), 2, "a bot's own ask starts no run"); assert_eq!(mails(&hub), m0, "and files no mail");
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
    let w = (now_s() / 60).to_string(); let tripped = setting_of(&hub, &format!("mail.capped.{bub}"));
    assert!(tripped == w || tripped == (now_s() / 60 - 1).to_string(), "the trip is recorded once, for its minute: {tripped}");
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "SettingSet" && e["key"] == format!("mail.capped.{bub}")).count(), 1, "once a minute");
    let queued: usize = bots.world().await.settings.iter().filter(|(k, _)| k.starts_with("triage.queue.")).map(|(_, v)| serde_json::from_str::<Vec<String>>(v).map_or(0, |q| q.len())).sum();
    assert_eq!(queued, n - cap, "the mail over the cap waits in the owner's queues, none lost");
    bots.queues_due().await; settle(&bots).await;
    if now_s() / 60 == w.parse::<u64>().unwrap() { assert_eq!(runs(&hub).len(), cap, "within the same minute the tick starts nothing more") }
}

#[tokio::test] async fn a_launch_report_mailroom_run_is_not_assigned_to_the_project() {
    let (hub, bots, _r, bub, _) = uber("launch-proj").await;
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"Thermostat","root":"/tmp/p1","at":1}),
        json!({"$":"ThreadCreated","id":"tw","project":"p1","title":"Fix sensor","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
    ]).await.unwrap();
    // File a launch-origin mail from tw to Bub (same path as a launched thread reporting back)
    let w = bots.world().await;
    let o = crate::bots::mail::Origin::new("thread:tw", "launch", "");
    bots.file_operational(&w, 10, &o, &format!("bot:{bub}"), "Sensor fixed and tested.", "t:tw:lr-1", "act", vec![]).await.unwrap();
    drop(w);
    until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    settle(&bots).await;
    let l = log(&hub);
    let conv = l.iter().find(|e| e["$"] == "ConvSet" && e["subject"] == "Launch: Fix sensor").expect("ConvSet for launch");
    assert_eq!(conv["project"], "p1", "conversation keeps project context for mail_list/escalation");
    let run_id = runs(&hub)[0]["thread"].as_str().unwrap().to_string();
    assert!(crate::state::is_mail_run_id(&run_id), "run id shape: {run_id}");
    let tc = l.iter().find(|e| e["$"] == "ThreadCreated" && e["id"] == run_id.as_str()).expect("ThreadCreated for run");
    assert_eq!(tc["project"], "", "new mailroom run must not be assigned to a user project");
}

#[tokio::test] async fn completed_non_pr_deliverable_verifies_thread_state_and_delivers_once() {
    let (hub, bots, rec, bub, chat) = uber("completed-deliverable").await;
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

    let text = crate::agents::launch::note("t-fw-1", "Build CH32X035 firmware", "completed", "Built firmware.elf (18.4 KB) and verified flash.");
    report(&bots, &chat, "t-fw-1", "launch", &text).await; settle(&bots).await;
    due_now(&hub, &bots, &bub).await;
    let lane = lanes(&hub, &bub)[0].clone();
    let ride = rec.rides.lock().unwrap().iter().find(|r| r.0 == lane).cloned().unwrap();
    assert!(ride.2.contains("completed") && ride.2.contains("thread:<id>"), "done brief teaches completed: {}", ride.2);
    let key = lane_tell_key(&rec, &lane);
    running(&hub, &lane).await; settle(&bots).await;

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

    // Ending bg/watch/task work allows verification to pass.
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

    // Local completed deliverable succeeds, batches, and deduplicates across keys.
    let fw_msg = "CH32X035 firmware built (firmware.elf, 18.4 KB) and verified on hardware.";
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":fw_msg,"key":key,"kind":"completed","ref":"thread:t-fw-1"})).await;
    assert!(r.0 && r.1["told"] == "batched", "{}", r.1);
    let dup = bots.mail_tool(&lane, "tell_person", &json!({"text":fw_msg,"key":format!("{key}-dup"),"kind":"completed","ref":"thread:t-fw-1"})).await;
    assert!(dup.0 && dup.1["told"] == "already", "same thread ref deduplicated: {}", dup.1);

    // Mirrored completed deliverable also succeeds and joins the batch.
    let cad_msg = "Enclosure STEP PDF render completed on L (output/enclosure.pdf).";
    let r_far = bots.mail_tool(&lane, "tell_person", &json!({"text":cad_msg,"key":format!("{key}-far"),"kind":"completed","ref":"thread:L~t-cad-1"})).await;
    assert!(r_far.0 && r_far.1["told"] == "batched", "{}", r_far.1);

    // A needs_you tell flushes the batched completed deliverables immediately together, urgent first.
    hub.commit(&json!({"$":"AskOpened","id":"q-flush","thread":"t-fw-1","kind":"question","tool":"AskUserQuestion","detail":"Flash?","options":"","at":20})).await.unwrap();
    let ask_msg = "Flash the new firmware to the target board now? Your call.";
    let r_ask = bots.mail_tool(&lane, "tell_person", &json!({"text":ask_msg,"key":format!("{key}-ask"),"kind":"needs_you","ref":"ask:q-flush"})).await;
    assert!(r_ask.0 && r_ask.1["told"] == "now", "needs_you flushes batched completed tells: {}", r_ask.1);

    end(&hub, &lane, "completed").await; settle(&bots).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "flushed into one message: {shown:?}");
    assert!(shown[0].starts_with(&format!("- {ask_msg}")) && shown[0].contains(fw_msg) && shown[0].contains(cad_msg), "{}", shown[0]);
}

#[tokio::test] async fn a_completion_arriving_while_a_mailcoord_turn_is_running_spawns_a_followup_turn_and_tells() {
    let (hub, bots, rec, bub, chat) = uber("followup").await;
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t-first","project":"","title":"First task","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-second","project":"","title":"Case 3D design","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"ThreadCreated","id":"t-ask","project":"","title":"Ask worker","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3}),
    ]).await.unwrap();
    turn_said(&hub, "t-first", "completed", "First deliverable finished.").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-first:"))).await;
    settle(&bots).await;
    due_now(&hub, &bots, &bub).await;
    let ls = lanes(&hub, &bub);
    assert_eq!(ls.len(), 1, "first completion opens lane1: {ls:?}");
    let lane1 = ls[0].clone();
    running(&hub, &lane1).await;
    settle(&bots).await;

    // While lane1 is running, t-second completes and t-ask opens an actionable ask.
    turn_said(&hub, "t-second", "completed", "Exported case_top.step and case_base.step.").await;
    hub.commit(&json!({"$":"AskOpened","id":"q-mid","thread":"t-ask","kind":"approval","tool":"Bash","detail":"confirm step","options":"","at":now_s()})).await.unwrap();
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-second:"))).await;
    settle(&bots).await;
    assert!(runs(&hub).iter().any(|r| r["mail"] == "triage-ask:q-mid"), "act ask starts a triage run even while mailcoord is running");

    // Even if done_tick runs past WINDOW while lane1 is still active, done_due waits for lane1 to end.
    bots.done_tick_at(now_s() + crate::bots::mail::done::WINDOW + 1).await;
    settle(&bots).await;
    assert_eq!(lanes(&hub, &bub).len(), 1, "t-second waits in done.batch until lane1 finishes");

    // lane1 tells t-first cleanly, then ends -> follow-up lane2 starts immediately for t-second.
    let key1 = lane_tell_key(&rec, &lane1);
    let msg1 = "First task deliverable finished cleanly.";
    assert!(bots.mail_tool(&lane1, "tell_person", &json!({"text":msg1,"key":key1,"kind":"completed","ref":"thread:t-first"})).await.0);
    end(&hub, &lane1, "completed").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet" && e["thread"].as_str().unwrap_or("").starts_with(&format!("mailcoord-{bub}-"))).count() >= 2).await;
    settle(&bots).await;
    let ls2 = lanes(&hub, &bub);
    assert_eq!(ls2.len(), 2, "follow-up lane started when lane1 ended: {ls2:?}");
    let lane2 = ls2[1].clone();
    let ride2 = rec.rides.lock().unwrap().iter().find(|r| r.0 == lane2).cloned().unwrap();
    assert!(ride2.2.contains("Case 3D design") && ride2.2.contains("Exported case_top.step"), "{}", ride2.2);

    running(&hub, &lane2).await;
    settle(&bots).await;
    let key2 = lane_tell_key(&rec, &lane2);
    let msg2 = "Case 3D design finished (case_top.step and case_base.step exported).";
    let res = bots.mail_tool(&lane2, "tell_person", &json!({"text":msg2,"key":key2,"kind":"completed","ref":"thread:t-second"})).await;
    assert!(res.0, "{res:?}");
    end(&hub, &lane2, "completed").await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].contains(msg1) && shown[0].contains(msg2), "{shown:?}");

    // Advancing past FALLBACK_AFTER must not emit any duplicate fallback tell.
    bots.done_tick_at(now_s() + crate::bots::mail::done::FALLBACK_AFTER + 60).await;
    settle(&bots).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1, "no duplicate fallback after tell_person");
}

#[tokio::test] async fn an_unmanaged_completion_with_no_other_traffic_wakes_within_window_and_falls_back_if_untold() {
    let (hub, bots, rec, bub, chat) = uber("unmanaged-fallback").await;
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t-case","project":"","title":"3D printable case","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-silent","project":"","title":"Quick chat","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-never-bad","project":"","title":"No change thread","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-never-ok","project":"","title":"Standalone PCB","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();
    let t0 = now_s();
    turn_said(&hub, "t-case", "completed", "Case shells exported to case.step.\nZero interference on fit check.").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-case:"))).await;
    settle(&bots).await;

    assert!(bots.owner_records().await.is_empty(), "triage-end ticket must be claimed on admission");
    assert!(setting_of(&hub, &crate::bots::mail::done::batch_key(&bub)).contains("t-case"));
    assert!(setting_of(&hub, &crate::bots::mail::done::pending_key(&bub)).contains("t-case"));

    // Within WINDOW (no other traffic), done_tick_at spawns a mailcoord lane and gives it LANE_STALL_AFTER grace.
    let t_win = t0 + crate::bots::mail::done::WINDOW + 1;
    bots.done_tick_at(t_win).await;
    settle(&bots).await;
    let ls = lanes(&hub, &bub);
    assert_eq!(ls.len(), 1, "mailcoord lane spawned after WINDOW: {ls:?}");
    let lane = ls[0].clone();
    let ride = rec.rides.lock().unwrap().iter().find(|r| r.0 == lane).cloned().unwrap();
    assert!(ride.2.contains("3D printable case") && ride.2.contains("Case shells exported to case.step."), "{}", ride.2);

    // While lane is still running inside its bumped LANE_STALL_AFTER grace, done_tick_at does NOT race with a fallback tell.
    running(&hub, &lane).await;
    settle(&bots).await;
    bots.done_tick_at(t0 + crate::bots::mail::done::LANE_STALL_AFTER).await;
    settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty(), "running lane keeps its full stall grace before fallback");
    assert_eq!(setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub)), "");

    // If that mailcoord lane fails without calling tell_person, its deadline restores to t0 + FALLBACK_AFTER and fallback enters the 30-min tell batch.
    end(&hub, &lane, "failed").await;
    settle(&bots).await;
    let t_fb = t0 + crate::bots::mail::done::FALLBACK_AFTER + 2;
    bots.done_tick_at(t_fb).await;
    settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty(), "fallback respects 30-minute tell batching and is not posted immediately");
    assert!(setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub)).contains("Case shells exported to case.step."));

    tell_now(&hub, &bots, &bub).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "batched fallback tell reaches chat when tell due fires: {shown:?}");
    assert!(shown[0].contains("3D printable case"), "{}", shown[0]);
    assert!(shown[0].contains("Case shells exported to case.step."), "{}", shown[0]);
    assert!(shown[0].contains("Zero interference on fit check."), "{}", shown[0]);
    assert!(shown[0].contains("backplane://thread/t-case"), "{}", shown[0]);

    // Subsequent ticks must not repeat the fallback tell.
    bots.done_tick_at(t_fb + 120).await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1);

    // Cleanly completed mailcoord lane that deliberately chooses silence for BOTH triage-end and launch items NEVER triggers fallback.
    turn_said(&hub, "t-silent", "completed", "Quick chat answer only.").await;
    report(&bots, &chat, "t-lead", "launch", &crate::agents::launch::note("t-lead", "Lead: Repo", "completed", "Round 3 status from lanes.")).await;
    settle(&bots).await;
    bots.done_tick_at(t_fb + 200).await;
    settle(&bots).await;
    let ls2 = lanes(&hub, &bub);
    assert_eq!(ls2.len(), 2);
    running(&hub, &ls2[1]).await;
    end(&hub, &ls2[1], "completed").await;
    settle(&bots).await;
    bots.done_tick_at(t_fb + 600).await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1, "silent completed lane (both triage-end and launch) must never trigger fallback");

    // A never-started pending item (lane == "") runs through gate::refusal(): no-change words are refused, real deliverable batches cleanly via private_tell_as.
    turn_said(&hub, "t-never-bad", "completed", "Nothing landed yet; still in review.").await;
    turn_said(&hub, "t-never-ok", "completed", "Generated Gerber files and BOM cleanly.").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-never-ok:"))).await;
    settle(&bots).await;
    let never_t = now_s() + crate::bots::mail::done::FALLBACK_AFTER + 2;
    // Remove done.due so done_tick_at triggers fallback directly with lane == "".
    hub.commit(&json!({"$":"SettingSet","key":crate::bots::mail::done::due_key(&bub),"value":"","at":now_s()})).await.unwrap();
    bots.done_tick_at(never_t).await;
    settle(&bots).await;
    let tell_batch = setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub));
    assert!(!tell_batch.contains("t-never-bad"), "refusal() must reject no-change fallback: {tell_batch}");
    assert!(tell_batch.contains("Generated Gerber files and BOM cleanly."), "valid never-started fallback enters tell.batch: {tell_batch}");
    assert_eq!(shown_lines(&hub, &chat).len(), 1, "still waits for 30-min tell batch");
    bots.done_tick_at(never_t + crate::bots::mail::gate::BATCH + 1).await;
    settle(&bots).await;
    let shown2 = shown_lines(&hub, &chat);
    assert_eq!(shown2.len(), 2, "flushed with empty lane via private_tell_as: {shown2:?}");
    assert!(shown2[1].contains("Generated Gerber files and BOM cleanly."), "{}", shown2[1]);
}

#[tokio::test] async fn duplicate_completions_for_the_same_thread_are_deduplicated_and_told_once() {
    let (hub, bots, rec, bub, chat) = uber("dedup-storm").await;
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t-storm","project":"","title":"Quick chat","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-storm2","project":"","title":"Repeat refresh","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-lead-dup","project":"","title":"Lead","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();
    hub.mirrors().fold("L", &[
        json!({"$":"ProjectCreated","id":"L~p1","title":"Remote","root":"/tmp/r","at":1}),
        json!({"$":"ThreadCreated","id":"L~t-remote","project":"L~p1","title":"Remote deliverable","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"TurnChanged","thread":"L~t-remote","state":"completed","at":3}),
    ]);

    // 6 rapid completions of t-storm2 produce only 1 triage-end MailPosted AND refresh done.batch/pending in place with Answer 5.
    for i in 0..6 {
        turn_said(&hub, "t-storm2", "completed", &format!("Answer {i}")).await;
        settle(&bots).await;
    }
    let te_count = log(&hub).iter().filter(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-storm2:")).count();
    assert_eq!(te_count, 1, "rapid turns on same thread must emit at most 1 triage-end");
    let b0: Vec<Value> = serde_json::from_str(&setting_of(&hub, &crate::bots::mail::done::batch_key(&bub))).unwrap_or_default();
    let s0 = b0.iter().find(|i| i["thread"] == "t-storm2").expect("t-storm2 in batch");
    assert_eq!(s0["summary"], "Answer 5", "repeat turn inside window replaces older summary in done.batch: {b0:?}");
    let p0: Vec<Value> = serde_json::from_str(&setting_of(&hub, &crate::bots::mail::done::pending_key(&bub))).unwrap_or_default();
    let ps0 = p0.iter().find(|i| i["thread"] == "t-storm2").expect("t-storm2 in pending");
    assert_eq!(ps0["summary"], "Answer 5", "repeat turn inside window replaces older preview in done.pending: {p0:?}");

    // Duplicate triage-end mails filed directly update the open batch entry with the newer reply (not duplicated).
    {
        let w = bots.world().await;
        let o = crate::bots::mail::Origin::new("thread:t-storm", "thread", "");
        let base = now_s();
        for i in 1..=3u64 {
            let msg = format!("triage-end:t-storm:{}", base + i);
            bots.file_operational(&w, base + i, &o, &format!("bot:{bub}"), &format!("Thread completed: Quick chat (backplane://thread/t-storm)\nLatest reply {i}"), &msg, "fyi", vec![]).await.unwrap();
        }
        // An imported owner:[uid,origin,"triage-end:..."] mail is also recognized by done_admit (no triage run).
        let imp = format!("owner:[\"u1\",\"m2\",\"triage-end:t-remote:{}\"]", base + 4);
        let o_imp = crate::bots::mail::Origin::new("thread:L~t-remote", "thread", "");
        bots.file_operational(&w, base + 4, &o_imp, &format!("bot:{bub}"), "Thread completed: Remote deliverable (backplane://thread/L~t-remote)\nRemote output ready.", &imp, "fyi", vec![]).await.unwrap();
        // Stale historical triage-end (> 2 hours old) is claimed and dropped without entering batch/pending.
        let o_old = crate::bots::mail::Origin::new("thread:t-old", "thread", "");
        bots.file_operational(&w, 1_700_000_100, &o_old, &format!("bot:{bub}"), "Thread completed: Old thread (backplane://thread/t-old)", "triage-end:t-old:1700000100", "fyi", vec![]).await.unwrap();
    }
    settle(&bots).await;
    assert!(bots.owner_records().await.is_empty(), "all duplicate, imported, and stale tickets must be claimed");
    assert!(runs(&hub).is_empty(), "imported triage-end must join done.batch, never start a triage run");
    let batch: Vec<Value> = serde_json::from_str(&setting_of(&hub, &crate::bots::mail::done::batch_key(&bub))).unwrap_or_default();
    assert_eq!(batch.len(), 3, "t-storm2, t-storm, L~t-remote; none for stale t-old: {batch:?}");
    let storm_item = batch.iter().find(|i| i["thread"] == "t-storm").unwrap();
    assert_eq!(storm_item["summary"], "Latest reply 3", "open batch keeps the newest reply");

    let t_win = now_s() + crate::bots::mail::done::WINDOW + 1;
    bots.done_tick_at(t_win).await;
    settle(&bots).await;
    assert_eq!(lanes(&hub, &bub).len(), 1, "exactly one mailcoord lane");
    let lane = lanes(&hub, &bub)[0].clone();
    running(&hub, &lane).await;
    end(&hub, &lane, "failed").await;
    settle(&bots).await;

    bots.done_tick_at(now_s() + crate::bots::mail::done::FALLBACK_AFTER + 2).await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "all 3 batched fallbacks go out together once when tell due fires: {shown:?}");
    assert!(shown[0].contains("t-storm") && shown[0].contains("t-storm2") && shown[0].contains("L~t-remote"), "{shown:?}");

    // Verify a recurring launch thread is NOT permanently muted after an earlier completion, even if a newer turn arrives while a lane is already running.
    report(&bots, &chat, "t-lead-dup", "launch", &crate::agents::launch::note("t-lead-dup", "Lead", "completed", "Landed aaa1111 on main.")).await;
    settle(&bots).await;
    bots.done_tick_at(now_s() + crate::bots::mail::done::FALLBACK_AFTER + 10).await;
    settle(&bots).await;
    let ls2 = lanes(&hub, &bub);
    assert_eq!(ls2.len(), 2);
    let k2 = lane_tell_key(&rec, &ls2[1]);
    running(&hub, &ls2[1]).await;
    // Second launch turn arrives while ls2[1] is still running: must re-admit into done.batch and spawn a follow-up lane on end.
    report(&bots, &chat, "t-lead-dup", "launch", &crate::agents::launch::note("t-lead-dup", "Lead", "completed", "Landed bbb2222 on main.")).await;
    settle(&bots).await;
    verified("commit:BackplaneWorks/Backplane@aaa1111");
    assert!(bots.mail_tool(&ls2[1], "tell_person", &json!({"text":"Landed aaa1111 on main.","key":k2,"kind":"landed","ref":"commit:BackplaneWorks/Backplane@aaa1111"})).await.0);
    end(&hub, &ls2[1], "completed").await;
    settle(&bots).await;
    assert_eq!(lanes(&hub, &bub).len(), 3, "recurring launch thread is not muted and spawns follow-up lane for newer turn");
}

#[tokio::test] async fn stall_grace_prevents_early_fallback_and_late_lane_tell_replaces_queued_fallback() {
    let (hub, bots, rec, bub, chat) = uber("stall-replace").await;
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t-pr","project":"","title":"Ship PR fix","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-deliv","project":"","title":"Hardware BOM","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();
    turn_said(&hub, "t-pr", "completed", "Ready for release.").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-pr:"))).await;
    settle(&bots).await;
    let t_spawn = now_s() + crate::bots::mail::done::WINDOW + 1;
    bots.done_tick_at(t_spawn).await;
    settle(&bots).await;
    let lane1 = lanes(&hub, &bub)[0].clone();
    running(&hub, &lane1).await;
    settle(&bots).await;

    // Between FALLBACK_AFTER and LANE_STALL_AFTER, running lane is NOT raced by fallback.
    bots.done_tick_at(t_spawn + crate::bots::mail::done::FALLBACK_AFTER + 30).await;
    settle(&bots).await;
    assert_eq!(setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub)), "");

    // Once LANE_STALL_AFTER elapses, fallback enters tell.batch (still not posted immediately).
    bots.done_tick_at(t_spawn + crate::bots::mail::done::LANE_STALL_AFTER + 5).await;
    settle(&bots).await;
    assert!(setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub)).contains("t-pr"));
    assert!(shown_lines(&hub, &chat).is_empty());

    // Late lane then calls tell_person with a verified PR ref: queued fallback is stripped so only the richer PR tell goes out.
    let key1 = lane_tell_key(&rec, &lane1);
    verified("pr:BackplaneWorks/Backplane#4242");
    let r = bots.mail_tool(&lane1, "tell_person", &json!({
        "text": "PR #4242 landed on main with the fix.",
        "key": key1,
        "kind": "landed",
        "ref": "BackplaneWorks/Backplane#4242"
    })).await;
    assert!(r.0 && r.1["told"] == "batched", "{}", r.1);
    end(&hub, &lane1, "completed").await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "no double-tell: {shown:?}");
    assert!(shown[0].contains("#4242") && !shown[0].contains("Finished: Ship PR fix"), "lane PR tell replaced fallback: {shown:?}");

    // Same when late lane tells with kind=completed, ref=thread:t-deliv after fallback queued into tell.batch.
    turn_said(&hub, "t-deliv", "completed", "BOM exported to bom.csv.").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-deliv:"))).await;
    settle(&bots).await;
    let t_spawn2 = now_s() + crate::bots::mail::done::WINDOW + 10;
    bots.done_tick_at(t_spawn2).await;
    settle(&bots).await;
    let lane2 = lanes(&hub, &bub)[1].clone();
    running(&hub, &lane2).await;
    bots.done_tick_at(t_spawn2 + crate::bots::mail::done::LANE_STALL_AFTER + 5).await;
    settle(&bots).await;
    assert!(setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub)).contains("t-deliv"));

    let key2 = lane_tell_key(&rec, &lane2);
    let r2 = bots.mail_tool(&lane2, "tell_person", &json!({
        "text": "Verified BOM CSV generated with LCSC stock check.",
        "key": key2,
        "kind": "completed",
        "ref": "thread:t-deliv"
    })).await;
    assert!(r2.0 && r2.1["told"] == "batched", "lane completed tell replaces queued fallback: {}", r2.1);
    end(&hub, &lane2, "completed").await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    let shown2 = shown_lines(&hub, &chat);
    assert_eq!(shown2.len(), 2, "{shown2:?}");
    assert!(shown2[1].contains("Verified BOM CSV generated") && !shown2[1].contains("Finished: Hardware BOM"), "{shown2:?}");
}

#[tokio::test] async fn completed_thread_is_not_permanently_muted_for_future_turns() {
    let (hub, bots, rec, bub, chat) = uber("turn-dedup").await;
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t-multi","project":"","title":"Iterative CAD","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-legacy","project":"","title":"Legacy muted","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();
    // Simulate a legacy queued:<due> permanent marker well past its cooldown.
    let legacy_key = crate::bots::mail::escalate::private_told_key(&bub, "thread:t-legacy");
    hub.commit(&json!({"$":"SettingSet","key":legacy_key,"value":"queued:100","at":10})).await.unwrap();
    turn_said(&hub, "t-legacy", "completed", "New legacy deliverable.").await;

    // Turn 1 on t-multi completes -> lane tells thread:t-multi -> duplicate on same turn returns "already".
    turn_said(&hub, "t-multi", "completed", "Revision 1 STEP exported.").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-multi:"))).await;
    settle(&bots).await;
    due_now(&hub, &bots, &bub).await;
    let lane1 = lanes(&hub, &bub)[0].clone();
    let k1 = lane_tell_key(&rec, &lane1);
    running(&hub, &lane1).await;
    let r1 = bots.mail_tool(&lane1, "tell_person", &json!({"text":"Revision 1 STEP exported cleanly.","key":k1,"kind":"completed","ref":"thread:t-multi"})).await;
    assert!(r1.0 && r1.1["told"] == "batched", "{}", r1.1);
    let r1_dup = bots.mail_tool(&lane1, "tell_person", &json!({"text":"Revision 1 STEP exported cleanly.","key":format!("{k1}-2"),"kind":"completed","ref":"thread:t-multi"})).await;
    assert!(r1_dup.0 && r1_dup.1["told"] == "already", "same turn stays deduplicated: {}", r1_dup.1);
    // Using `key == "thread:<id>"` (S6) must not permanently mute subsequent turns.
    let r_leg = bots.mail_tool(&lane1, "tell_person", &json!({"text":"Legacy thread finished revision 2.","key":"thread:t-legacy","kind":"completed","ref":"thread:t-legacy"})).await;
    assert!(r_leg.0 && r_leg.1["told"] == "batched", "expired legacy queued:<due> does not mute: {}", r_leg.1);
    end(&hub, &lane1, "completed").await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1);

    // Immediately afterwards (inside 30-min cooldown, with no timestamp manipulation), a brand new turn
    // with a new `last_entry` is NOT muted by `triage_thread_end`, `done_admit`, or `gate` (S3), and
    // `key == "thread:..."` did not permanently mute t-legacy either (S6).
    hub.commit(&json!({"$":"TurnChanged","thread":"t-multi","state":"running","at":now_s()})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-multi","msg":"m-turn-2","role":"assistant","text":"Revision 2 STEP exported.","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-multi","state":"completed","at":now_s()}),
    ]).await.unwrap();
    hub.commit(&json!({"$":"TurnChanged","thread":"t-legacy","state":"running","at":now_s()})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-legacy","msg":"m-leg-2","role":"assistant","text":"Legacy revision 3 exported.","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-legacy","state":"completed","at":now_s()}),
    ]).await.unwrap();
    until(&hub, |l| l.iter().filter(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-multi:")).count() >= 2).await;
    settle(&bots).await;

    due_now(&hub, &bots, &bub).await;
    let ls2 = lanes(&hub, &bub);
    assert_eq!(ls2.len(), 2, "new turn opens a new done lane immediately: {ls2:?}");
    let lane2 = ls2[1].clone();
    let k2 = lane_tell_key(&rec, &lane2);
    running(&hub, &lane2).await;
    let r2 = bots.mail_tool(&lane2, "tell_person", &json!({"text":"Revision 2 STEP exported cleanly.","key":k2,"kind":"completed","ref":"thread:t-multi"})).await;
    assert!(r2.0 && r2.1["told"] == "batched", "new turn on same thread must NOT be muted: {}", r2.1);
    let r_leg2 = bots.mail_tool(&lane2, "tell_person", &json!({"text":"Legacy revision 3 exported cleanly.","key":"thread:t-legacy","kind":"completed","ref":"thread:t-legacy"})).await;
    assert!(r_leg2.0 && r_leg2.1["told"] == "batched", "key == rkey must not permanently mute next turn: {}", r_leg2.1);
    end(&hub, &lane2, "completed").await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    let shown2 = shown_lines(&hub, &chat);
    assert_eq!(shown2.len(), 2, "second turn deliverables reach chat: {shown2:?}");
    assert!(shown2[1].contains("Revision 2 STEP") && shown2[1].contains("Legacy revision 3"), "{shown2:?}");
}

#[tokio::test] async fn held_batch_item_does_not_fall_back_before_a_lane_judges_it_and_silent_stalled_lane_cancels_fallback() {
    let (hub, bots, _rec, bub, chat) = uber("held-b1-s1").await;
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t-first","project":"","title":"First turn","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-held","project":"","title":"Lead status","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();

    let t0 = now_s();
    turn_said(&hub, "t-first", "completed", "First work done.").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-first:"))).await;
    settle(&bots).await;
    let t_spawn = t0 + crate::bots::mail::done::WINDOW + 1;
    bots.done_tick_at(t_spawn).await;
    settle(&bots).await;
    let lane1 = lanes(&hub, &bub)[0].clone();
    running(&hub, &lane1).await;
    settle(&bots).await;

    // While lane1 is live, t-held arrives and stays in done.batch with lane == "".
    report(&bots, &chat, "t-held", "launch", &crate::agents::launch::note("t-held", "Lead status", "completed", "Round 3 status from lanes.")).await;
    settle(&bots).await;
    assert!(setting_of(&hub, &crate::bots::mail::done::batch_key(&bub)).contains("t-held"));

    // B1: Advancing past FALLBACK_AFTER while lane1 is live must NOT fall back t-held before a lane sees it.
    bots.done_tick_at(t_spawn + crate::bots::mail::done::FALLBACK_AFTER + 60).await;
    settle(&bots).await;
    assert_eq!(setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub)), "", "t-held must not bypass done.batch into tell.batch");
    assert!(setting_of(&hub, &crate::bots::mail::done::batch_key(&bub)).contains("t-held"), "t-held remains queued for a lane");

    // S1: Once lane1 stalls past LANE_STALL_AFTER, fallback for t-first queues into tell.batch with lane == lane1
    // (and t-held spawns lane2 to be judged by a lane instead of bypassing directly to fallback).
    bots.done_tick_at(t_spawn + crate::bots::mail::done::LANE_STALL_AFTER + 5).await;
    settle(&bots).await;
    assert!(setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub)).contains("t-first"));
    assert_eq!(lanes(&hub, &bub).len(), 2, "t-held goes to lane2 once lane1 exits grace: {:?}", lanes(&hub, &bub));

    // Now lane1 ends `completed` without calling tell_person (choosing silence): its queued fallback in tell.batch must be stripped!
    end(&hub, &lane1, "completed").await;
    settle(&bots).await;
    assert!(!setting_of(&hub, &crate::bots::mail::gate::batch_key(&bub)).contains("t-first"), "silent completed lane cancels its queued fallback");
    tell_now(&hub, &bots, &bub).await;
    assert!(shown_lines(&hub, &chat).is_empty(), "person receives nothing when stalled lane chose silence: {:?}", shown_lines(&hub, &chat));
}

#[tokio::test] async fn overlapping_turn_refresh_detaches_lane_preserves_new_turn_and_replaces_queued_tell() {
    let (hub, bots, rec, bub, chat) = uber("overlap-s2-s4-s5").await;
    hub.commit(&json!({"$":"ThreadCreated","id":"t-overlap","project":"","title":"Board layout","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();

    // Turn 1 completes -> spawns lane1.
    hub.commit(&json!({"$":"TurnChanged","thread":"t-overlap","state":"running","at":1})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-overlap","msg":"ov-m1","role":"assistant","text":"Turn 1 export finished.","at":2}),
        json!({"$":"TurnChanged","thread":"t-overlap","state":"completed","at":3}),
    ]).await.unwrap();
    until(&hub, |l| l.iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-overlap:"))).await;
    settle(&bots).await;
    due_now(&hub, &bots, &bub).await;
    let lane1 = lanes(&hub, &bub)[0].clone();
    let k1 = lane_tell_key(&rec, &lane1);
    running(&hub, &lane1).await;
    settle(&bots).await;

    // S4: While lane1 is running, Turn 2 finishes -> detaches t-overlap from lane1 into done.batch with newer content.
    hub.commit(&json!({"$":"TurnChanged","thread":"t-overlap","state":"running","at":4})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-overlap","msg":"ov-m2","role":"assistant","text":"Turn 2 final revision finished.","at":5}),
        json!({"$":"TurnChanged","thread":"t-overlap","state":"completed","at":6}),
    ]).await.unwrap();
    settle(&bots).await;
    assert!(setting_of(&hub, &crate::bots::mail::done::batch_key(&bub)).contains("Turn 2 final revision"), "Turn 2 queued for follow-up lane");
    assert!(setting_of(&hub, &crate::bots::mail::done::pending_key(&bub)).contains("t-overlap"));

    // S5: lane1 (briefed on Turn 1) calls tell_person for thread:t-overlap -> MUST NOT consume Turn 2's pending entry or Turn 2's turn token!
    let r1 = bots.mail_tool(&lane1, "tell_person", &json!({"text":"Turn 1 deliverable finished.","key":k1,"kind":"completed","ref":"thread:t-overlap"})).await;
    assert!(r1.0 && r1.1["told"] == "batched", "{}", r1.1);
    assert!(setting_of(&hub, &crate::bots::mail::done::pending_key(&bub)).contains("t-overlap"), "lane1 must not clear detached Turn 2 pending entry");

    // lane1 ends -> follow-up lane2 spawns for Turn 2 and tells Turn 2 while Turn 1 is still waiting in tell.batch.
    end(&hub, &lane1, "completed").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "RunSet" && e["thread"].as_str().unwrap_or("").starts_with(&format!("mailcoord-{bub}-"))).count() >= 2).await;
    settle(&bots).await;
    let lane2 = lanes(&hub, &bub)[1].clone();
    let k2 = lane_tell_key(&rec, &lane2);
    running(&hub, &lane2).await;
    let r2 = bots.mail_tool(&lane2, "tell_person", &json!({"text":"Turn 2 final deliverable finished.","key":k2,"kind":"completed","ref":"thread:t-overlap"})).await;
    assert!(r2.0 && r2.1["told"] == "batched", "S2/S5: Turn 2 must NOT be dropped as already: {}", r2.1);

    end(&hub, &lane2, "completed").await;
    settle(&bots).await;
    tell_now(&hub, &bots, &bub).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "one message with Turn 2 replacing Turn 1: {shown:?}");
    assert!(shown[0].contains("Turn 2 final deliverable") && !shown[0].contains("Turn 1 deliverable"), "S2: Turn 2 replaced Turn 1 in tell.batch: {shown:?}");
}

#[tokio::test] async fn mirrored_triage_end_via_owner_received_reaches_done_batch_and_verifies_on_fallback() {
    let super::Pair { hb, bb, ha, ba, ua, ubb, ame, .. } = super::owner_pair("mirrored-triage-end").await;
    let link = Arc::new(super::ToHolder { holder: bb.clone(), as_link: "linkA".into(), sent: Default::default() });
    ba.set_owner_link(link.clone());
    // Mirror A's completed remote thread onto holder B so gate::verify recognizes L/linkA~t-remote.
    let link_name = hb.setting(&format!("uber.link.{}.{}", bb.world().await.uid(), ame)).await.unwrap();
    hb.mirrors().fold(&link_name, &[
        json!({"$":"ProjectCreated","id":format!("{link_name}~p1"),"title":"CAD","root":"/tmp/cad","at":1}),
        json!({"$":"ThreadCreated","id":format!("{link_name}~t-remote"),"project":format!("{link_name}~p1"),"title":"Remote enclosure","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"TurnChanged","thread":format!("{link_name}~t-remote"),"state":"completed","at":3}),
    ]);

    let ts = now_s();
    {
        let w = ba.world().await;
        let o = crate::bots::mail::Origin::new("thread:t-remote", "thread", "");
        ba.file_operational(&w, ts, &o, &format!("bot:{ua}"), "Thread completed: Remote enclosure (backplane://thread/t-remote)\nEnclosure STEP exported cleanly.", &format!("triage-end:t-remote:{ts}"), "fyi", vec![]).await.unwrap();
    }
    super::walk_until(&ba, |r| r.is_empty()).await;
    settle(&bb).await;

    assert!(bb.owner_records().await.is_empty(), "holder claims imported triage-end ticket into done.batch");
    assert!(runs(&hb).is_empty(), "imported triage-end does NOT start a full triage run");
    let expected_th = format!("{link_name}~t-remote");
    let batch_s = setting_of(&hb, &crate::bots::mail::done::batch_key(&ubb));
    assert!(batch_s.contains(&expected_th), "done.batch uses mirrored thread id: {batch_s}");

    // Flush batch -> lane -> crash lane -> fallback verifies mirrored thread and enters tell.batch -> flush to holder chat.
    let chat = bb.world().await.bot(&ubb).unwrap().thread.clone();
    bots_flush_mirrored_fallback(&hb, &bb, &ubb, ts).await;
    let shown = shown_lines(&hb, &chat);
    assert_eq!(shown.len(), 1, "mirrored fallback delivered to holder chat: {shown:?}");
    assert!(shown[0].contains("Remote enclosure") && shown[0].contains(&expected_th), "{}", shown[0]);
}

async fn bots_flush_mirrored_fallback(hb: &Arc<Hub>, bb: &Arc<Bots>, ubb: &str, ts: u64) {
    hb.commit(&json!({"$":"SettingSet","key":crate::bots::mail::done::due_key(ubb),"value":"1","at":ts})).await.unwrap();
    bb.done_tick_at(ts + 1).await;
    settle(bb).await;
    let lane = lanes(hb, ubb)[0].clone();
    running(hb, &lane).await;
    end(hb, &lane, "failed").await;
    settle(bb).await;
    bb.done_tick_at(ts + crate::bots::mail::done::FALLBACK_AFTER + 2).await;
    settle(bb).await;
    bb.done_tick_at(ts + crate::bots::mail::done::FALLBACK_AFTER + crate::bots::mail::gate::BATCH + 10).await;
    settle(bb).await;
}

#[tokio::test] async fn done_batch_brief_includes_thread_project_root() {
    let (hub, bots, rec, bub, chat) = uber("done-proj").await;
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p_hw","title":"Hardware","root":"/w/hardware","at":now_s()}),
        json!({"$":"ThreadCreated","id":"t_hw","project":"p_hw","title":"Case STL","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now_s()}),
    ]).await.unwrap();
    let text = crate::agents::launch::note("t_hw", "Case STL", "completed", "Exported /w/hardware/mech/case_top.stl.");
    report(&bots, &chat, "t_hw", "launch", &text).await; settle(&bots).await;
    due_now(&hub, &bots, &bub).await;
    let ls = lanes(&hub, &bub);
    assert_eq!(ls.len(), 1);
    let ride = rec.rides.lock().unwrap().iter().find(|r| r.0 == ls[0]).cloned().unwrap();
    assert!(ride.2.contains("project /w/hardware"), "{}", ride.2);
}
