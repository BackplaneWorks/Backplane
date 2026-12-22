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
    let u = bots.bot_prompt(&chat).await; assert!(u.contains("# You are the uberbot") && !u.contains("<recent_private_triage_assessments>"), "{u}");
    assert!(u.contains("full absolute paths rooted in the owning project's folder"), "uberbot prompt instructs absolute paths: {u}");
    assert!(u.contains("Always delegate coding, debugging, codebase investigation, and repository work to a new thread (thread_launch)"), "uberbot prompt instructs delegating repo/code work: {u}");
    assert!(!p.contains("Always delegate coding, debugging, codebase investigation, and repository work"), "regular bot prompt does not include uberbot-only delegation rule: {p}");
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
    bots.room_mentions("t-plain", vec!["r9".into(), "gone".into()], "see #ops-lab please", Value::Null).await; settle(&bots).await;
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
fn lanes(hub: &Arc<Hub>, bub: &str) -> Vec<String> { runs(hub).iter().filter_map(|r| r["thread"].as_str().filter(|t| t.starts_with(&format!("mailcoord-{bub}-"))).map(str::to_string)).collect() }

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
    until(&hub, |l| l.iter().any(|e| e["push"]["items"][0]["ref"] == "room:r1")).await;
    turn_said(&hub, "t-peer", "completed", "Synthesis posted.").await;
    settle(&bots).await;
    let lines = shown_lines(&hub, &chat);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("Chosen routing passes DRC."));
    assert_eq!(rec.notes.lock().unwrap().iter().filter(|n| n.0 == chat && n.2.contains("instant:done")).count(), 1);
    assert!(!log(&hub).iter().any(|e| e["$"] == "MailPosted" && e["id"].as_str().unwrap_or("").starts_with("triage-end:t-peer:")));
    hub.commit(&json!({"$":"AskOpened","id":"q-peer","thread":"t-peer","kind":"question","tool":"ask_user","detail":"Which connector?","options":"","at":now_s()})).await.unwrap();
    settle(&bots).await;
    assert!(log(&hub).iter().any(|e| e["$"] == "MailPosted" && e["id"] == "triage-ask:q-peer"));
}

#[tokio::test] async fn delegated_waits_do_not_hide_the_later_deliverable_or_decision() {
    let (hub, bots, _, _, chat) = uber("wait-quiet").await;
    for reply in ["Waiting for the candidate routing results", "Standing by for both peers", "Acknowledged the other peer's completion", "I'm awaiting results."] {
        report(&bots, &chat, "t-worker", "launch", &crate::agents::launch::note("t-worker", "Worker", "completed", reply)).await;
    }
    settle(&bots).await;
    assert!(shown_lines(&hub, &chat).is_empty() && runs(&hub).is_empty());
    for reply in ["Exported board.step and verified the fit.", "Waiting on you. This needs your approval."] {
        report(&bots, &chat, "t-worker", "launch", &crate::agents::launch::note("t-worker", "Worker", "completed", reply)).await;
        settle(&bots).await;
    }
    assert_eq!(shown_lines(&hub, &chat).len(), 2);
    assert!(log(&hub).iter().any(|e| e["push"]["items"][0]["kind"] == "needs_you"));
}

#[tokio::test] async fn a_launched_thread_finishing_reaches_the_persons_chat_in_under_a_second_without_llm() {
    let (hub, bots, _rec, bub, chat) = uber("done-one").await;
    let text = crate::agents::launch::note("t1794400000-1", "KiCad embed", "completed", "Landed 1a2b3c4 on main: KiCad opens inside the Board tab.\nDetails follow.");
    let t0 = std::time::Instant::now();
    report(&bots, &chat, "t1794400000-1", "launch", &text).await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:"))).await;
    let elapsed = t0.elapsed();
    settle(&bots).await;
    assert!(elapsed < std::time::Duration::from_secs(1), "instant push must finish in < 1s (took {elapsed:?})");
    assert!(runs(&hub).is_empty(), "instant push starts zero triage runs and zero mailcoord LLM lanes");
    assert!(lanes(&hub, &bub).is_empty(), "zero mailcoord lanes spawned on hot path");
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "one crisp instant push card: {shown:?}");
    assert!(shown[0].contains("Landed 1a2b3c4 on main"), "{shown:?}");
    let posted: Vec<Value> = log(&hub).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["role"] == "assistant").collect();
    assert!(posted[0]["msg"].as_str().unwrap().starts_with("tell:"), "{posted:?}");
    assert_eq!(posted[0]["push"]["items"][0]["kind"], "landed", "structured LANDED push payload: {}", posted[0]);
    // the same report routed again (the owner's outbox walk routes pending tickets again and again) is not a second finish
    let body = { let w = bots.world().await; let m = log(&hub).into_iter().find(|e| e["$"] == "MailPosted" && e["kind"] == "launch").unwrap(); let conv = m["conv"].as_str().unwrap();
        crate::bots::mail::Body { conv: w.mail.conv(conv), mail: w.mail.headers(conv).iter().find(|h| h.id == m["id"].as_str().unwrap()).cloned().unwrap(), text: text.clone() } };
    bots.route_body(body).await;
    settle(&bots).await;
    assert!(lanes(&hub, &bub).is_empty(), "still no mailcoord lane");
    assert_eq!(shown_lines(&hub, &chat).len(), 1, "re-routed report deduplicated");
}

#[tokio::test] async fn two_rapid_finishes_push_immediately_and_fold_live_into_one_burst_card() {
    let (hub, bots, _rec, bub, chat) = uber("done-two").await;
    let t0 = std::time::Instant::now();
    report(&bots, &chat, "t1794400000-2", "launch", &crate::agents::launch::note("t1794400000-2", "Sync-token fix", "completed", "Landed 5d6e7f8 on main.")).await;
    report(&bots, &chat, "t1794400000-3", "launch", &crate::agents::launch::note("t1794400000-3", "Scroll fixes", "completed", "Chat scrolls up without jumps.")).await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).count() >= 2).await;
    let elapsed = t0.elapsed();
    settle(&bots).await;
    assert!(elapsed < std::time::Duration::from_secs(1), "both pushes delivered in < 1s (took {elapsed:?})");
    assert!(runs(&hub).is_empty() && lanes(&hub, &bub).is_empty(), "zero LLM lanes");
    // Present the timeline entries and confirm fold_bursts collapses both rapid cards into one burst card cleanly.
    let posted: Vec<Value> = log(&hub).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).collect();
    assert_eq!(posted.len(), 2);
    let mut entries: Vec<Value> = posted.iter().map(|e| {
        let id = e["msg"].as_str().unwrap();
        let text = e["text"].as_str().unwrap();
        let at = e["at"].as_u64().unwrap();
        let push = crate::present::mailpush::card(id, &format!("push{}", e["push"]), text, at).unwrap();
        json!({"id": id, "kind": "assistant", "text": text, "stamp": "12:00", "push": push})
    }).collect();
    crate::present::mailpush::fold_bursts(&mut entries, 0, |_| false, crate::present::mailpush::BURST_FOLD_SECS);
    assert_eq!(entries.len(), 1, "two rapid pushes fold live into one burst card: {entries:?}");
    let items = entries[0]["push"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(entries[0]["text"].as_str().unwrap().contains("5d6e7f8") && entries[0]["text"].as_str().unwrap().contains("Scroll") || items.iter().any(|i| i["title"].as_str().unwrap().contains("Chat scrolls up")));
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
    let m = |k: &str, t: &str, at: u64| crate::bots::world::Mem { bot: "b".into(), key: k.into(), kind: "pref".into(), text: t.into(), tags: String::new(), created: at, updated: at, pinned: false, scope: String::new() };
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

#[tokio::test] async fn tell_person_from_private_lane_pushes_immediately_and_deduplicates_refs() {
    let (hub, bots, _rec, bub, chat) = uber("gate-three").await;
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-land").await;
    for (i, sha) in ["5f3811dc45", "a5e910b3e", "fdf63299f"].iter().enumerate() {
        let line = format!("Fix {i} landed on main ({sha}); it will be in your next build.");
        let rf = format!("commit:BackplaneWorks/Backplane@{sha}");
        assert!(!bots.mail_tool(&lane, "tell_person", &json!({"text":line,"key":format!("k{i}"),"kind":"landed","ref":rf})).await.0, "unverified commit refused");
        verified(&rf);
        let r = bots.mail_tool(&lane, "tell_person", &json!({"text":line,"key":format!("k{i}"),"kind":"landed","ref":rf})).await;
        assert!(r.0 && r.1["told"] == "now", "material tell pushes immediately with zero batch wait: {}", r.1);
        let dup = bots.mail_tool(&lane, "tell_person", &json!({"text":line,"key":format!("k{i}-dup"),"kind":"landed","ref":rf})).await;
        assert!(dup.0 && dup.1["told"] == "already", "same ref deduplicated across keys: {}", dup.1);
    }
    end(&hub, &lane, "completed").await; settle(&bots).await;
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 3, "three distinct verified landings pushed immediately: {shown:?}");
}

#[tokio::test] async fn a_tell_that_needs_the_person_goes_at_once_and_burst_guards_second_urgent_ask() {
    let (hub, bots, _rec, bub, chat) = uber("gate-needs").await;
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-needs").await;
    for q in ["q-lic", "q-priv"] { hub.commit(&json!({"$":"AskOpened","id":q,"thread":"t1794400002-1","kind":"question","tool":"AskUserQuestion","detail":"x","options":"","at":now_s()})).await.unwrap(); }
    assert!(shown_lines(&hub, &chat).is_empty());
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":"KiCad bp.13.x licence: GPL-only or keep the extra notices? Your call.","key":"k-b","kind":"needs_you","ref":"ask:q-lic"})).await;
    assert!(r.0 && r.1["told"] == "now", "{}", r.1); settle(&bots).await;
    let shown = shown_lines(&hub, &chat); assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].contains("KiCad bp.13.x licence"), "{}", shown[0]);
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":"Approve the Mac mini privacy prompt?","key":"k-c","kind":"needs_you","ref":"ask:q-priv"})).await;
    assert!(r.0 && r.1["told"] == "batched", "a second urgent ask within GAP waits: {}", r.1); settle(&bots).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1);
    tell_now(&hub, &bots, &bub).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 2);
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
    let queued: usize = bots.world().await.settings.entries_with_prefix("triage.queue.").into_iter().map(|(_, v)| serde_json::from_str::<Vec<String>>(&v).map_or(0, |q| q.len())).sum();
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

    // Ending bg/watch/task work allows verification to pass and pushes immediately ("now").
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
    assert!(mon_ok.0 && mon_ok.1["told"] == "now", "{}", mon_ok.1);
    let task_ok = bots.mail_tool(&lane, "tell_person", &json!({
        "text": "Delegated BOM task finished cleanly.",
        "key": format!("{key}-task"),
        "kind": "completed",
        "ref": "backplane://thread/t-task"
    })).await;
    assert!(task_ok.0 && task_ok.1["told"] == "now", "backplane://thread/<id> accepted: {}", task_ok.1);

    // Local completed deliverable succeeds immediately and deduplicates across keys.
    let fw_msg = "CH32X035 firmware built (firmware.elf, 18.4 KB) and verified on hardware.";
    let r = bots.mail_tool(&lane, "tell_person", &json!({"text":fw_msg,"key":key,"kind":"completed","ref":"thread:t-fw-1"})).await;
    assert!(r.0 && r.1["told"] == "now", "{}", r.1);
    let dup = bots.mail_tool(&lane, "tell_person", &json!({"text":fw_msg,"key":format!("{key}-dup"),"kind":"completed","ref":"thread:t-fw-1"})).await;
    assert!(dup.0 && dup.1["told"] == "already", "same thread ref deduplicated: {}", dup.1);

    // Mirrored completed deliverable also succeeds immediately.
    let cad_msg = "Enclosure STEP PDF render completed on L (output/enclosure.pdf).";
    let r_far = bots.mail_tool(&lane, "tell_person", &json!({"text":cad_msg,"key":format!("{key}-far"),"kind":"completed","ref":"thread:L~t-cad-1"})).await;
    assert!(r_far.0 && r_far.1["told"] == "now", "{}", r_far.1);

    // A needs_you tell also pushes immediately (not blocked by prior non-urgent pushes).
    hub.commit(&json!({"$":"AskOpened","id":"q-flush","thread":"t-fw-1","kind":"question","tool":"AskUserQuestion","detail":"Flash?","options":"","at":20})).await.unwrap();
    let ask_msg = "Flash the new firmware to the target board now? Your call.";
    let r_ask = bots.mail_tool(&lane, "tell_person", &json!({"text":ask_msg,"key":format!("{key}-ask"),"kind":"needs_you","ref":"ask:q-flush"})).await;
    assert!(r_ask.0 && r_ask.1["told"] == "now", "needs_you pushes immediately even right after DONE pushes: {}", r_ask.1);
    assert!(log(&hub).iter().any(|e| e["push"]["items"][0]["ref"] == "ask:q-flush" && e["push"]["items"][0]["threadId"] == "t-fw-1"));

    end(&hub, &lane, "completed").await; settle(&bots).await;
    let shown = shown_lines(&hub, &chat);
    assert!(shown.iter().any(|s| s.contains("Watch build finished cleanly.")), "{shown:?}");
    assert!(shown.iter().any(|s| s.contains("Delegated BOM task finished cleanly.")), "{shown:?}");
    assert!(shown.iter().any(|s| s.contains(fw_msg)) && shown.iter().any(|s| s.contains(cad_msg)) && shown.iter().any(|s| s.contains(ask_msg)), "{shown:?}");
}

#[tokio::test] async fn unmanaged_thread_completion_and_failure_push_in_under_a_second_with_zero_llm() {
    let (hub, bots, _rec, bub, chat) = uber("instant-unmanaged").await;
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p_hw","title":"Hardware","root":"/w/hardware","at":1}),
        json!({"$":"ThreadCreated","id":"t-case","project":"p_hw","title":"3D printable case","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-pr","project":"p_hw","title":"Fix scroll","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-fail","project":"p_hw","title":"Nightly macOS","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-quiet","project":"p_hw","title":"Lead: KiCad","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-mon","project":"p_hw","title":"Watching job","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"WorkSet","thread":"t-mon","kind":"bg","rows":"b1\trunning\tc1\tWatch build\tshell","at":1}),
    ]).await.unwrap();

    // 1. Completed non-PR deliverable -> DONE push card in < 1s, zero mailcoord lane.
    let t0 = std::time::Instant::now();
    turn_said(&hub, "t-case", "completed", "Case shells exported to /w/hardware/mech/case.step.\nZero interference on fit check.\nNext: print rev-A test shell").await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:"))).await;
    let d1 = t0.elapsed();
    settle(&bots).await;
    assert!(d1 < std::time::Duration::from_secs(1), "unmanaged completion must push in < 1s (took {d1:?})");
    assert!(lanes(&hub, &bub).is_empty(), "zero mailcoord lanes spawned");
    assert!(bots.owner_records().await.is_empty(), "triage-end ticket claimed on instant emission");

    // 2. Landed PR -> LANDED push card with PR ref + Open thread pill + checks passed in < 1s.
    let t1 = std::time::Instant::now();
    turn_said(&hub, "t-pr", "completed", "Eliminated timeline scroll jumps.\nMerged https://github.com/BackplaneWorks/Backplane/pull/2042 on main. All tests pass.").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).count() >= 2).await;
    let d2 = t1.elapsed();
    settle(&bots).await;
    assert!(d2 < std::time::Duration::from_secs(1), "landed PR must push in < 1s (took {d2:?})");

    // 3. Failed thread -> FAILED push card with error detail in < 1s.
    let t2 = std::time::Instant::now();
    hub.commit(&json!({"$":"TurnChanged","thread":"t-fail","state":"running","at":now_s()})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"ActivityLogged","thread":"t-fail","act":"e1","tone":"error","kind":"err","summary":"xcodebuild exited with code 65","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-fail","state":"failed","at":now_s()}),
    ]).await.unwrap();
    until(&hub, |l| l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).count() >= 3).await;
    let d3 = t2.elapsed();
    settle(&bots).await;
    assert!(d3 < std::time::Duration::from_secs(1), "failed thread must push in < 1s (took {d3:?})");

    // 4. Quiet recurring-lead chatter and monitoring thread -> suppressed silently (still only 3 cards!).
    turn_said(&hub, "t-quiet", "completed", "Nothing landed yet; PR #1418 is still in review.").await;
    turn_said(&hub, "t-mon", "completed", "Started background build watcher.").await;
    settle(&bots).await;
    assert!(lanes(&hub, &bub).is_empty(), "still zero mailcoord lanes");

    let posted: Vec<Value> = log(&hub).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).collect();
    assert_eq!(posted.len(), 3, "only the 3 material events pushed: {posted:?}");
    assert_eq!(posted[0]["push"]["items"][0]["kind"], "completed");
    assert_eq!(posted[0]["push"]["items"][0]["projectId"], "p_hw");
    assert!(posted[0]["text"].as_str().unwrap().contains("/w/hardware/mech/case.step") && posted[0]["text"].as_str().unwrap().contains("Next: print rev-A test shell"));
    assert_eq!(posted[1]["push"]["items"][0]["kind"], "landed");
    assert_eq!(posted[1]["push"]["items"][0]["ref"], "pr:BackplaneWorks/Backplane#2042");
    assert_eq!(posted[1]["push"]["items"][0]["thread"], "t-pr");
    assert_eq!(posted[2]["push"]["items"][0]["kind"], "failed");
    assert_eq!(posted[2]["push"]["items"][0]["badge"], "FAILED");
    assert_eq!(posted[2]["push"]["items"][0]["tone"], "bad");
    assert!(posted[2]["text"].as_str().unwrap().contains("xcodebuild exited with code 65"));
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
    // An imported owner:[uid,origin,"triage-end:..."] mail pushes instantly (no triage run).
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
    settle(&bots).await;
    assert!(bots.owner_records().await.is_empty(), "all duplicate, imported, and stale tickets must be claimed");
    assert!(runs(&hub).is_empty(), "imported triage-end pushes instantly, never starts a triage run");
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 2, "1 for t-storm + 1 for L~t-remote, 0 for stale t-old: {shown:?}");
    assert!(shown.iter().any(|s| s.contains("Latest reply 1")) && shown.iter().any(|s| s.contains("Remote output ready.")), "{shown:?}");
    assert!(!shown.iter().any(|s| s.contains("Ancient reply")), "stale mail must not push");

    // An actionable ask still starts a triage run as expected.
    hub.commit(&json!({"$":"AskOpened","id":"q-mid","thread":"t-ask","kind":"approval","tool":"Bash","detail":"confirm step","options":"","at":now_s()})).await.unwrap();
    settle(&bots).await;
    assert!(runs(&hub).iter().any(|r| r["mail"] == "triage-ask:q-mid"), "act ask still routes to triage");
}

#[tokio::test] async fn completed_thread_is_not_permanently_muted_for_future_turns() {
    let (hub, bots, _rec, bub, chat) = uber("turn-dedup").await;
    hub.commit_many(&[
        json!({"$":"ThreadCreated","id":"t-multi","project":"","title":"Iterative CAD","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();

    // Turn 1 completes -> instant push card #1.
    hub.commit(&json!({"$":"TurnChanged","thread":"t-multi","state":"running","at":now_s()})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-multi","msg":"m-turn-1","role":"assistant","text":"Revision 1 STEP exported.","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-multi","state":"completed","at":now_s()}),
    ]).await.unwrap();
    until(&hub, |l| l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:"))).await;
    settle(&bots).await;
    assert_eq!(shown_lines(&hub, &chat).len(), 1);

    // Immediately afterwards (inside 30-min cooldown), Turn 2 with a new `last_entry` pushes immediately!
    hub.commit(&json!({"$":"TurnChanged","thread":"t-multi","state":"running","at":now_s()})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-multi","msg":"m-turn-2","role":"assistant","text":"Revision 2 STEP exported.","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-multi","state":"completed","at":now_s()}),
    ]).await.unwrap();
    until(&hub, |l| l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).count() >= 2).await;
    settle(&bots).await;
    assert!(lanes(&hub, &bub).is_empty(), "zero LLM lanes");
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 2, "second turn pushes immediately, not muted: {shown:?}");
    assert!(shown[1].contains("Revision 2 STEP exported."), "{shown:?}");
}

#[tokio::test] async fn mirrored_triage_end_via_owner_received_pushes_instantly_to_holder_chat() {
    let super::Pair { hb, bb, ha: _, ba, ua, ubb, ame, .. } = super::owner_pair("mirrored-triage-end").await;
    let link = Arc::new(super::ToHolder { holder: bb.clone(), as_link: "linkA".into(), sent: Default::default() });
    ba.set_owner_link(link.clone());
    let link_name = hb.setting(&format!("uber.link.{}.{}", bb.world().await.uid(), ame)).await.unwrap();
    hb.mirrors().fold(&link_name, &[
        json!({"$":"ProjectCreated","id":format!("{link_name}~p1"),"title":"CAD","root":"/tmp/cad","at":1}),
        json!({"$":"ThreadCreated","id":format!("{link_name}~t-remote"),"project":format!("{link_name}~p1"),"title":"Remote enclosure","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"TurnChanged","thread":format!("{link_name}~t-remote"),"state":"completed","at":3}),
    ]);

    let ts = now_s();
    let t0 = std::time::Instant::now();
    {
        let w = ba.world().await;
        let o = crate::bots::mail::Origin::new("thread:t-remote", "thread", "");
        ba.file_operational(&w, ts, &o, &format!("bot:{ua}"), "Thread completed: Remote enclosure (backplane://thread/t-remote)\nEnclosure STEP exported cleanly.", &format!("triage-end:t-remote:{ts}"), "fyi", vec![]).await.unwrap();
    }
    super::walk_until(&ba, |r| r.is_empty()).await;
    settle(&bb).await;
    let elapsed = t0.elapsed();

    assert!(elapsed < std::time::Duration::from_secs(1), "mirrored completion pushes in < 1s (took {elapsed:?})");
    assert!(bb.owner_records().await.is_empty(), "holder claims imported triage-end ticket");
    assert!(runs(&hb).is_empty(), "imported triage-end does NOT start a triage run or mailcoord lane");
    let expected_th = format!("{link_name}~t-remote");
    let chat = bb.world().await.bot(&ubb).unwrap().thread.clone();
    let shown = shown_lines(&hb, &chat);
    assert_eq!(shown.len(), 1, "mirrored completion delivered immediately to holder chat: {shown:?}");
    assert!(shown[0].contains("Enclosure STEP exported cleanly."), "{shown:?}");
    let posted: Vec<Value> = log(&hb).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).collect();
    assert_eq!(posted[0]["push"]["items"][0]["ref"], format!("thread:{expected_th}"));
    assert_eq!(posted[0]["push"]["items"][0]["source"], "Remote enclosure");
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

    // 3. User switches away to t-other, and a NEW turn finishes in t-active -> push card IS delivered in < 1s!
    let r2 = hub.request(&mut c, &json!({"id":2,"m":"desk.look","p":{"thread":"t-other","focused":true}})).await;
    assert_eq!(r2[0]["ok"], true, "{r2:?}");
    let t0 = std::time::Instant::now();
    hub.commit(&json!({"$":"TurnChanged","thread":"t-active","state":"running","at":now_s()})).await.unwrap();
    hub.commit_many(&[
        json!({"$":"MessagePosted","thread":"t-active","msg":"m-live-2","role":"assistant","text":"Exported rev-2 schematic PDF cleanly.","at":now_s()}),
        json!({"$":"TurnChanged","thread":"t-active","state":"completed","at":now_s()}),
    ]).await.unwrap();
    until(&hub, |l| l.iter().any(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:"))).await;
    let elapsed = t0.elapsed();
    settle(&bots).await;
    assert!(elapsed < std::time::Duration::from_secs(1), "push after switching away must arrive in < 1s (took {elapsed:?})");
    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 1, "one push card after navigating away: {shown:?}");
    assert!(shown[0].contains("Exported rev-2 schematic PDF cleanly."), "{shown:?}");
}

#[tokio::test] async fn unfocused_backgrounded_stale_or_disconnected_client_still_receives_instant_push() {
    let (hub, bots, _rec, _bub, chat) = uber("active-view-away").await;
    let _desks = crate::settings::alerts::start(&hub);
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p_away","title":"Work","root":"/w/work","at":1}),
        json!({"$":"ThreadCreated","id":"t-bg","project":"p_away","title":"Backgrounded","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-disc","project":"p_away","title":"Disconnected","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"ThreadCreated","id":"t-stale","project":"p_away","title":"Stale","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
    ]).await.unwrap();

    // 1. Backgrounded / unfocused client looking at t-bg -> push card IS delivered in < 1s.
    let (mut c1, _) = hub.connect(false);
    let _o1 = hub.attach(c1.client);
    hub.request(&mut c1, &json!({"id":1,"m":"desk.look","p":{"thread":"t-bg","focused":false}})).await;
    let t0 = std::time::Instant::now();
    turn_said(&hub, "t-bg", "completed", "Finished backgrounded build cleanly.").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).count() >= 1).await;
    assert!(t0.elapsed() < std::time::Duration::from_secs(1));
    settle(&bots).await;

    // 2. Client was focused on t-disc, then disconnected -> push card IS delivered in < 1s.
    let (mut c2, _) = hub.connect(false);
    let _o2 = hub.attach(c2.client);
    hub.request(&mut c2, &json!({"id":1,"m":"desk.look","p":{"thread":"t-disc","focused":true}})).await;
    assert!(hub.viewed_threads(now_s()).contains("t-disc"));
    hub.detach(c2.client);
    assert!(!hub.viewed_threads(now_s()).contains("t-disc"), "detached client cleared immediately");
    let t1 = std::time::Instant::now();
    turn_said(&hub, "t-disc", "completed", "Finished disconnected build cleanly.").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).count() >= 2).await;
    assert!(t1.elapsed() < std::time::Duration::from_secs(1));
    settle(&bots).await;

    // 3. Stale look older than WINDOW_S -> push card IS delivered in < 1s.
    hub.desks.say(c1.client, "t-stale", true, now_s().saturating_sub(crate::settings::alerts::WINDOW_S + 5));
    let t2 = std::time::Instant::now();
    turn_said(&hub, "t-stale", "completed", "Finished stale-window build cleanly.").await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).count() >= 3).await;
    assert!(t2.elapsed() < std::time::Duration::from_secs(1));
    settle(&bots).await;

    let shown = shown_lines(&hub, &chat);
    assert_eq!(shown.len(), 3, "all three non-active scenarios pushed: {shown:?}");
}

#[tokio::test] async fn mail_private_done_paths_suppress_viewed_threads_while_real_asks_still_escalate() {
    let (hub, bots, _rec, bub, chat) = uber("active-view-done-and-asks").await;
    let _desks = crate::settings::alerts::start(&hub);
    let now = now_s();
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p_mix","title":"Mix","root":"/w/mix","at":1}),
        json!({"$":"ThreadCreated","id":"t-v","project":"p_mix","title":"Viewed batch","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"MessagePosted","thread":"t-v","msg":"m-v1","role":"assistant","text":"Built local artifact.","at":2}),
        json!({"$":"TurnChanged","thread":"t-v","state":"completed","at":2}),
        json!({"$":"ThreadCreated","id":"t-fb","project":"p_mix","title":"Viewed fallback","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        json!({"$":"MessagePosted","thread":"t-fb","msg":"m-fb1","role":"assistant","text":"Fallback artifact.","at":2}),
        json!({"$":"TurnChanged","thread":"t-fb","state":"completed","at":2}),
    ]).await.unwrap();
    settle(&bots).await;

    let (mut c, _) = hub.connect(false);
    let _o = hub.attach(c.client);
    hub.request(&mut c, &json!({"id":1,"m":"desk.look","p":{"thread":"t-v","focused":true}})).await;

    // 1. Seed mail.private.done.batch with t-v -> done_tick drops it without spawning a mailcoord lane and marks it read.
    hub.commit_many(&[
        json!({"$":"SettingSet","key":crate::bots::mail::done::batch_key(&bub),"value":serde_json::to_string(&json!([{"input":"inp-v","conv":"c1","thread":"t-v","title":"Viewed batch","summary":"Built local artifact.","source":"launch","turn":"m-v1","at":now}])).unwrap(),"at":now}),
        json!({"$":"SettingSet","key":crate::bots::mail::done::due_key(&bub),"value":now.to_string(),"at":now}),
    ]).await.unwrap();
    bots.done_tick_at(now + 1).await;
    settle(&bots).await;
    assert!(lanes(&hub, &bub).is_empty(), "viewed done.batch item must not spawn a mailcoord lane");
    assert_eq!(setting_of(&hub, "autosettle.read.t-v"), "m-v1", "done.batch suppression marks thread read");

    // 2. Seed mail.private.done.pending with an expired entry for t-fb while actively viewed -> done_fallback_flush skips it.
    let tells_before = shown_lines(&hub, &chat).len();
    hub.request(&mut c, &json!({"id":2,"m":"desk.look","p":{"thread":"t-fb","focused":true}})).await;
    hub.commit(&json!({"$":"SettingSet","key":crate::bots::mail::done::pending_key(&bub),"value":serde_json::to_string(&json!([{"input":"inp-fb","thread":"t-fb","title":"Viewed fallback","summary":"Fallback artifact.","source":"launch","at":now,"due_at":now,"lane":""}])).unwrap(),"at":now})).await.unwrap();
    bots.done_tick_at(now + 1).await;
    settle(&bots).await;
    assert_eq!(shown_lines(&hub, &chat).len(), tells_before, "viewed done.pending fallback must not push to Uberbot");
    assert_eq!(setting_of(&hub, "autosettle.read.t-fb"), "m-fb1", "done.pending suppression marks thread read");

    // 3. tell_person(completed) for an actively viewed completed thread is suppressed quietly, while
    // real approvals (AskOpened) and needs_you escalations STILL route & deliver even while the thread is viewed!
    let lane = open_escalation_lane(&hub, &bots, &bub, "r-real-ask").await;
    let r_comp = bots.mail_tool(&lane, "tell_person", &json!({"text":"Fallback artifact finished.","key":"k-comp-viewed","kind":"completed","ref":"thread:t-fb"})).await;
    assert!(r_comp.0 && r_comp.1["told"] == "already", "completed tell_person for actively viewed thread is suppressed quietly: {}", r_comp.1);
    assert_eq!(shown_lines(&hub, &chat).len(), tells_before, "no push card emitted for viewed completed tell_person");

    hub.commit(&json!({"$":"AskOpened","id":"q-real","thread":"t-fb","kind":"approval","tool":"Bash","detail":"rm -rf dist","options":"","at":now + 2})).await.unwrap();
    settle(&bots).await;
    assert!(runs(&hub).iter().any(|r| r["mail"] == "triage-ask:q-real"), "real approval still routes to triage");
    let r_ask = bots.mail_tool(&lane, "tell_person", &json!({"text":"Approve deleting dist/? Your call.","key":"k-real-ask","kind":"needs_you","ref":"ask:q-real"})).await;
    assert!(r_ask.0 && r_ask.1["told"] == "now", "needs_you ask escalation still delivers immediately: {}", r_ask.1);
}

#[tokio::test] async fn instant_done_tells_antigravity_uberbot_via_quiet_note_never_wake_or_deliver() {
    let (hub, bots, rec, _bub, chat) = uber("instant-done-agy-note").await;
    hub.commit_many(&[
        json!({"$":"ProviderSet","id":chat,"provider":"antigravity","model":"gemini-4-argon","at":2}),
        json!({"$":"ProjectCreated","id":"p_agy","title":"Demo","root":"/w/demo","at":2}),
        json!({"$":"ThreadCreated","id":"t-work","project":"p_agy","title":"Build firmware","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":3}),
        json!({"$":"MessagePosted","thread":"t-work","msg":"m-w1","role":"assistant","text":"Built firmware image cleanly; all checks passed.","at":4}),
        json!({"$":"TurnChanged","thread":"t-work","state":"completed","at":4}),
    ]).await.unwrap();
    settle(&bots).await;

    assert!(shown_lines(&hub, &chat).iter().any(|t| t.contains("Built firmware image")), "instant:done card posted in chat: {:?}", shown_lines(&hub, &chat));
    let notes = rec.notes.lock().unwrap().clone();
    assert!(notes.iter().any(|n| n.0 == chat && n.1.starts_with("told:") && n.2.contains("instant:done")), "instant:done delivers to owner via quiet note: {notes:?}");
    let rides = rec.rides.lock().unwrap().clone();
    assert!(!rides.iter().any(|r| r.0 == chat), "instant:done must never wake or steer the owner thread via ride: {rides:?}");
    let got = rec.got.lock().unwrap().clone();
    assert!(!got.iter().any(|g| g.0 == chat), "instant:done must never deliver directly to the owner thread: {got:?}");
}
