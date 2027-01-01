//! Against a real Hub on a temp home; messages into threads are recorded, no agent runs (no model, no network).
use super::*;
use crate::{api::{Caller, Fut}, hub::{Cfg, Hub}, presenter::Canned};
use super::rpc::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex as StdMutex};

type Got = (String, String, String, Option<(String, String, String)>);
#[derive(Default)] struct Rec { rides: StdMutex<Vec<(String, String, String)>>, notes: StdMutex<Vec<(String, String, String)>>, got: StdMutex<Vec<Got>>, stopped: StdMutex<Vec<String>>, slow: bool, hub: std::sync::OnceLock<Arc<Hub>>, answer: StdMutex<String>, queue: StdMutex<Vec<String>> }
impl Inbox for Arc<Rec> {
    fn deliver<'a>(&'a self, th: &'a str, msg: &'a str, text: &'a str, o: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            if self.slow { tokio::time::sleep(std::time::Duration::from_millis(150)).await }
            self.got.lock().unwrap().push((th.into(), msg.into(), text.into(), o.clone()));
            // what the agents module files for a delivered message (agents::Agents::user): the message, then its origin
            if let Some(hub) = self.hub.get() {
                let mut ev = vec![json!({"$":"MessagePosted","thread":th,"msg":msg,"role":"user","text":text,"at":1})];
                if let Some((from, kind, r)) = o { ev.push(json!({"$":"MessageFrom","thread":th,"msg":msg,"from":from,"kind":kind,"ref":r,"at":1})) }
                let _ = hub.commit_many(&ev).await;
            }
            Ok(())
        })
    }
    fn stop<'a>(&'a self, th: &'a str) -> Fut<'a, ()> { Box::pin(async move { self.stopped.lock().unwrap().push(th.into()); }) }
    fn queued<'a>(&'a self, _th: &'a str) -> Fut<'a, Vec<String>> { Box::pin(async move { self.queue.lock().unwrap().clone() }) }
    fn approve<'a>(&'a self, _th: &'a str, _tool: &'a str, _detail: &'a str) -> Fut<'a, Result<String, String>> { Box::pin(async move { Ok(self.answer.lock().unwrap().clone()) }) }
    fn note<'a>(&'a self, th: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { self.notes.lock().unwrap().push((th.into(), id.into(), text.into())); Ok(()) }) }
    fn ride<'a>(&'a self, th: &'a str, id: &'a str, text: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async move { self.rides.lock().unwrap().push((th.into(), id.into(), text.into())); Ok(()) }) }
}
async fn start_slow(name: &str, log: &str, slow: bool) -> (crate::hub::TestHub, Arc<Bots>, Arc<Rec>) {
    let home = crate::plat::tmp::dir(&format!("bots-{name}"));
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let rec = Arc::new(Rec { slow, ..Default::default() });
    if name.starts_with("parity") { let _ = rec.hub.set(hub.clone()); }
    let bots = Bots::start_with(hub.clone(), Arc::new(rec.clone())).await;
    (crate::hub::TestHub { hub, _tmp: home }, bots, rec)
}
async fn start(name: &str, log: &str) -> (crate::hub::TestHub, Arc<Bots>, Arc<Rec>) { start_slow(name, log, false).await }
const DESK_ONLY: &str = "shown on the person's desktop; only the uberbot reaches their phone";
fn caller() -> Caller { Caller { gen: "1".into(), client: 1 } }
async fn rpc(hub: &Arc<Hub>, m: &str, p: Value) -> Value { let h = hub.rpc_for(m).expect("handler"); h.call(hub, &caller(), &json!(7), m, &p).await.remove(0) }
fn log(hub: &Arc<Hub>) -> Vec<Value> { hub.store.range(0, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect() }
fn kinds(hub: &Arc<Hub>, from: usize) -> Vec<String> { log(hub)[from..].iter().map(|e| e["$"].as_str().unwrap_or("").to_string()).collect() }
/// Waits for the state `f` sees in the hub's log; a stuck wait says which call it was (`#[track_caller]` on a plain fn: an async fn cannot carry it)
#[track_caller] fn until<'a>(hub: &'a Arc<Hub>, f: impl Fn(&[Value]) -> bool + 'a) -> impl std::future::Future<Output = ()> + 'a {
    let at = std::panic::Location::caller();
    async move { for _ in 0..2400 { if f(&log(hub)) { return } tokio::time::sleep(std::time::Duration::from_millis(50)).await } panic!("timed out waiting at {at}") }
}
// (`until` returns when the state is there; two minutes is only how long a stuck one is waited for)
/// creates a bot and waits for its home job (the WorktreeSet that follows the reply), so a later count of events is steady
async fn bot(hub: &Arc<Hub>, name: &str) -> String {
    let b = rpc(hub, "bots.create", json!({"name":name})).await["bot"].as_str().unwrap().to_string();
    let th = log(hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == b.as_str()).unwrap()["thread"].as_str().unwrap().to_string();
    until(hub, |l| l.iter().any(|e| e["$"] == "WorktreeSet" && e["id"] == th.as_str())).await; b
}

#[tokio::test] async fn bots_create_requests_do_not_race() {
    // one request decides and commits at a time: the same name is taken once, other names get their own ids
    let (hub, _b, _r) = start("race", "").await;
    let hs: Vec<_> = (0..8).map(|_| { let h = hub.clone(); tokio::spawn(async move { rpc(&h, "bots.create", json!({"name":"same"})).await }) }).collect();
    let mut oks = 0; for h in hs { if h.await.unwrap()["ok"] == true { oks += 1 } }
    assert_eq!(oks, 1);
    let hs: Vec<_> = (0..6).map(|i| { let h = hub.clone(); tokio::spawn(async move { rpc(&h, "bots.create", json!({"name":format!("n{i}")})).await }) }).collect();
    for h in hs { assert_eq!(h.await.unwrap()["ok"], true) }
    let ev = log(&hub); let mut ids: Vec<String> = ev.iter().filter(|e| e["$"] == "BotSet" || e["$"] == "ThreadCreated").map(|e| e["id"].as_str().unwrap().to_string()).collect();
    let n = ids.len(); ids.sort(); ids.dedup(); assert_eq!(ids.len(), n, "ids are unique");
}

#[tokio::test] async fn bots_create_uber_promotes_after_a_backup() {
    let (hub, _b, _r) = start("uber", "").await;
    let r = rpc(&hub, "bots.create", json!({"name":"kit","uber":true})).await; let b = r["bot"].as_str().unwrap().to_string();
    until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet")).await;
    let u = log(&hub).into_iter().find(|e| e["$"] == "UberSet").unwrap(); assert_eq!(u["bot"], b.as_str()); assert!(u["uid"].as_str().unwrap().starts_with('u'));
    let dir = hub.cfg.home.join("backups"); assert!(std::fs::read_dir(dir).unwrap().next().is_some(), "backed up first");
    assert_eq!(rpc(&hub, "bots.uber", json!({"bot":b})).await["ok"], true, "the uberbot again changes nothing");
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "UberSet").count(), 1);
    assert_eq!(rpc(&hub, "bots.uber", json!({"bot":"p1~b9"})).await["error"], "that machine did not take it: that is done on its own machine");
    assert_eq!(rpc(&hub, "bots.uber", json!({"bot":"nope"})).await["error"], "only a bot on this machine can be the uberbot");
    assert_eq!(rpc(&hub, "bots.uber", json!({"bot":""})).await["ok"], true);
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "UberSet").count(), 2);
}

/// The Web app's Create Uberbot (data/1 `bot.create`): the bot has the colour picked and is the uberbot when the answer comes; a hub makes one.
#[tokio::test] async fn a_browser_makes_the_uberbot_with_its_colour_and_only_one() {
    let (hub, _b, _r) = start("data-create", "").await;
    let mut c = crate::hub::Conn { local_view_socket: false, sent: vec![], client: 0, gen: String::new(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let r = crate::data::ext::call(&hub, &mut c, "bot.create", &json!({"name":"Nori","color":"#6fb1f2"}), true).await.unwrap().unwrap();
    let ev = log(&hub);
    let b = ev.iter().find(|e| e["$"] == "BotSet").unwrap();
    assert_eq!((&b["id"], b["name"].as_str(), b["color"].as_str()), (&r["bot"], Some("Nori"), Some("#6fb1f2")));
    assert_eq!(ev.iter().find(|e| e["$"] == "UberSet").map(|e| &e["bot"]), Some(&r["bot"]), "promoted before the answer");
    let again = crate::data::ext::call(&hub, &mut c, "bot.create", &json!({"name":"Second"}), true).await.unwrap().unwrap_err();
    assert!(again.to_string().contains("This hub has an uberbot already."), "{again}");
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "BotSet").count(), 1);
}

#[tokio::test] async fn bots_edit_keeps_what_is_not_given_and_delete_stops_the_thread_after_the_commit() {
    let (hub, _b, rec) = start("edit", "").await;
    let b = rpc(&hub, "bots.create", json!({"name":"bo","look":5,"persona":"p1"})).await["bot"].as_str().unwrap().to_string();
    until(&hub, |l| l.iter().any(|e| e["$"] == "WorktreeSet")).await;
    let n = log(&hub).len();
    assert_eq!(rpc(&hub, "bots.edit", json!({"bot":b,"persona":"p2"})).await["ok"], true);
    let e = &log(&hub)[n]; assert_eq!((e["$"].as_str().unwrap(), e["thread"].as_str().unwrap(), e["look"].as_u64().unwrap(), e["persona"].as_str().unwrap(), e["name"].as_str().unwrap()), ("BotSet", "", 5, "p2", "bo"));
    assert_eq!(rpc(&hub, "bots.edit", json!({"bot":"nope"})).await["error"], "no such bot");
    let th = log(&hub).iter().find(|e| e["$"] == "ThreadCreated").unwrap()["id"].as_str().unwrap().to_string();
    // the bot's page offers Delete bot (the clients' button), naming the bot
    assert_eq!(crate::bots::bot_page_from(&hub, &b, "settings", 1000, 0).await.unwrap()["delete"], json!({"label":"Delete bot","action":"bot-delete","value":b,"ask":crate::bots::api::delete_ask("bo")}));
    assert_eq!(rpc(&hub, "bots.delete", json!({"bot":b})).await["ok"], true);
    assert_eq!(*rec.stopped.lock().unwrap(), vec![th]);
    assert_eq!(rpc(&hub, "bots.delete", json!({"bot":b})).await["error"], "no such bot");
    assert_eq!(rec.stopped.lock().unwrap().len(), 1, "a refused delete stops nothing");
    assert_eq!(rpc(&hub, "bots.create", json!({"name":"bo"})).await["ok"], true, "a deleted bot's name is free again");
}

#[tokio::test] async fn a_bot_whose_folder_got_no_repository_gets_it_at_the_next_start() {
    let (hub, bots, _) = start("nogit", "").await; let (b, other) = (bot(&hub, "bo").await, bot(&hub, "keep").await); let root = super::relocate::root(&hub.cfg.home);
    std::fs::remove_dir_all(root.join(&b).join(".git")).unwrap(); std::fs::write(root.join(&b).join("notes.md"), "x").unwrap(); std::fs::remove_dir_all(root.join(&other)).unwrap(); std::fs::create_dir_all(root.join("not-a-bot")).unwrap();
    bots.homes_left().await;
    assert!(root.join(&b).join(".git").exists() && root.join(&b).join("notes.md").exists()); assert!(!root.join(&other).exists() && !root.join("not-a-bot/.git").exists());
}

#[tokio::test] async fn delete_bot_removes_its_threads_routines_and_home_folder_and_refuses_the_uberbot() {
    // what the confirm says (api::delete_ask) is what goes: the bot's threads (its chat, its mail runs), its routines, its home folder; nothing else
    let (hub, bots, rec) = start("delall", "").await;
    crate::commands::start(hub.clone()); // `thread.delete`, as the running hub has it
    let (b, other, u) = (bot(&hub, "bo").await, bot(&hub, "keep").await, bot(&hub, "uu").await);
    let w = bots.world().await; let (chat, kept) = (w.bot(&b).unwrap().thread.clone(), w.bot(&other).unwrap().thread.clone()); drop(w);
    hub.commit_many(&[json!({"$":"ThreadCreated","id":"trun","project":"","title":"run","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
        json!({"$":"RunSet","thread":"trun","bot":b,"conv":"c1","mail":"m1","at":2})]).await.unwrap();
    for (who, r) in [(&b, "r1"), (&b, "r2"), (&other, "r3")] { assert_eq!(rpc(&hub, "bots.routine", json!({"bot":who,"routine":r,"name":r,"schedule":"daily 09:30","prompt":"p"})).await["ok"], true); }
    let root = super::relocate::root(&hub.cfg.home); let home = root.join(&b);
    std::fs::create_dir_all(home.join("tasks")).unwrap(); std::fs::write(home.join("tasks/a.md"), "x").unwrap(); std::fs::create_dir_all(root.join(&other)).unwrap();
    // the confirm names the bot and says exactly that, on its page and on its bots.list row
    let ask = json!({"title":"Delete bo?","body":"This removes bo's threads, its routines and its home folder.","yes":"Delete bot"});
    assert_eq!(crate::bots::bot_page_from(&hub, &b, "settings", 1000, 0).await.unwrap()["delete"]["ask"], ask);
    hub.commit(&json!({"$":"SettingSet","key":"uber.bot","value":u,"at":3})).await.unwrap();
    let rows = crate::bots::api::directory(&hub).await;
    let row = |id: &str| rows["bots"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone();
    assert_eq!(row(&b)["ask"], ask); assert!(row(&u)["delete"] == false && row(&u)["ask"].is_null(), "the uberbot offers no Delete bot");
    assert!(crate::bots::bot_page_from(&hub, &u, "settings", 1000, 0).await.unwrap()["delete"].is_null());
    // the uberbot is refused by the hub itself, whatever a client sends
    let n = log(&hub).len();
    assert_eq!(rpc(&hub, "bots.delete", json!({"bot":u})).await["error"], "the uberbot cannot be deleted");
    assert_eq!(log(&hub).len(), n, "a refused delete logs nothing"); assert!(bots.world().await.live(&u));
    assert_eq!(rpc(&hub, "bots.delete", json!({"bot":b})).await["ok"], true);
    let l = log(&hub);
    let gone: std::collections::BTreeSet<String> = l.iter().filter(|e| e["$"] == "ThreadDeleted").map(|e| e["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(gone, [chat.clone(), "trun".to_string()].into_iter().collect(), "its chat and its mail run's thread, no other thread");
    let rdel: Vec<&str> = l.iter().filter(|e| e["$"] == "RoutineDeleted").map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(rdel, ["r1", "r2"], "its routines, not another bot's");
    let w = bots.world().await;
    assert!(!w.live(&b) && w.live(&other) && w.routines["r3"].deleted == false && w.routines.values().filter(|r| r.bot == b).all(|r| r.deleted));
    drop(w);
    assert!(!home.exists(), "its home folder is removed"); assert!(root.join(&other).is_dir(), "another bot's folder stays");
    assert!(!gone.contains(&kept));
    let stopped = rec.stopped.lock().unwrap().clone(); assert!(stopped.contains(&chat) && stopped.contains(&"trun".to_string()), "{stopped:?}");
}

/// Delete bot is one commit: the bot, its routines, its threads and the mark that the rest is still to do. A hub that ended right after it does the rest at its next start. A bot that is
/// gone because it moved to another machine has no mark: its thread and its files stay.
#[tokio::test] async fn a_bot_deleted_by_a_hub_that_ended_is_finished_at_the_next_start() {
    let (hub, _bots, _rec) = start("delhalf", "").await; let b = bot(&hub, "bo").await; let from = log(&hub).len();
    assert_eq!(rpc(&hub, "bots.delete", json!({"bot":b})).await["ok"], true); let l = log(&hub)[from..].to_vec();
    let end = l.iter().position(|e| e["$"] == "SettingSet" && e["key"] == format!("bot.deleting.{b}") && e["value"] != "").expect("the mark");
    assert_eq!(l[..=end].iter().map(|e| e["$"].as_str().unwrap()).collect::<Vec<_>>(), ["BotDeleted", "ThreadDeleted", "SettingSet"], "in one commit");
    assert_eq!(l.last().unwrap()["value"], "", "done: {l:?}");
    // the log of a hub that ended after that commit, and a bot that moved away
    let old = log(&hub)[..from + end + 1].iter().map(|e| format!("{e}\n")).collect::<String>()
        + &[json!({"$":"ThreadCreated","id":"tmoved","project":"","title":"mo","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}), json!({"$":"BotSet","id":"bmoved","name":"mo","thread":"tmoved","look":1,"persona":"","at":2}), json!({"$":"BotDeleted","id":"bmoved","at":3})].iter().map(|e| format!("{e}\n")).collect::<String>();
    let chat = l.iter().find(|e| e["$"] == "ThreadDeleted").unwrap()["id"].as_str().unwrap().to_string();
    let (hub, bots, rec) = start("delhalf2", &old).await; let root = super::relocate::root(&hub.cfg.home); for d in [b.as_str(), "bmoved"] { std::fs::create_dir_all(root.join(d)).unwrap() }
    for _ in 0..2 { bots.left_deletes().await }
    assert_eq!(*rec.stopped.lock().unwrap(), [chat], "its agent, once; the moved bot's not"); assert!(!root.join(&b).exists()); assert!(root.join("bmoved").is_dir());
    assert!(!log(&hub).iter().any(|e| e["$"] == "ThreadDeleted" && e["id"] == "tmoved"));
}

#[tokio::test] async fn bots_say_once() {
    // law bots_say_once: sent again with the same msg, answered ok, stored and woken once, also while the first is still being delivered
    let (hub, bots, rec) = start_slow("say", "", true).await;
    let b = bot(&hub, "bo").await;
    let (h1, h2) = (hub.clone(), hub.clone()); let (b1, b2) = (b.clone(), b.clone());
    let a = tokio::spawn(async move { rpc(&h1, "bots.say", json!({"bot":b1,"text":"hi","msg":"m1"})).await });
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    let c = tokio::spawn(async move { rpc(&h2, "bots.say", json!({"bot":b2,"text":"hi","msg":"m1"})).await });
    assert_eq!(a.await.unwrap()["ok"], true); assert_eq!(c.await.unwrap()["ok"], true);
    { let got = rec.got.lock().unwrap(); assert_eq!(got.len(), 1); assert_eq!((got[0].1.as_str(), got[0].2.as_str()), ("m1", "hi")); }
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "BotWoke" && e["hop"] == 0).count(), 1);
    // once the agent filed it, a later repeat is still a repeat
    let th = bots.world().await.bot(&b).unwrap().thread.clone();
    hub.commit(&json!({"$":"MessagePosted","thread":th,"msg":"m1","role":"user","text":"hi","at":9})).await.unwrap();
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":b,"text":"hi","msg":"m1"})).await["ok"], true);
    assert_eq!(rec.got.lock().unwrap().len(), 1);
    assert_eq!(rpc(&hub, "bots.say", json!({"bot":"gone","text":"x"})).await["error"], "no such bot", "a dead bot");
}

#[tokio::test] async fn bots_post_once_and_wakes_other_members_here() {
    // laws bots_post_once, bot_held_wakes_none: a person's post (hop 0) is logged once, every live member bot hears it with its origin;
    // members elsewhere, a deleted bot and the uberbot do not
    let (hub, _b, rec) = start("post", "").await;
    let (a, b, c, u) = (bot(&hub, "aa").await, bot(&hub, "bb").await, bot(&hub, "cc").await, bot(&hub, "uu").await);
    rpc(&hub, "bots.delete", json!({"bot":c})).await;
    hub.commit(&json!({"$":"SettingSet","key":"uber.bot","value":u,"at":1})).await.unwrap();
    assert_eq!(rpc(&hub, "bots.room", json!({"room":"r1","name":"lab","members":format!("{a}\n{b}\n{c}\n{u}\nzed@far")})).await["ok"], true);
    let n = log(&hub).len();
    assert_eq!(rpc(&hub, "bots.post", json!({"room":"r1","text":"hello all","msg":"p1"})).await["ok"], true);
    assert_eq!(kinds(&hub, n)[..3], ["RoomPosted", "BotWoke", "BotWoke"]); // the post first; the uberbot is not woken: the post is filed for it
    assert!(kinds(&hub, n).iter().any(|k| k == "MailPosted"), "the uberbot in the room: filed as the room's mail, though the fold already holds the post's header");
    let e = &log(&hub)[n]; assert_eq!((e["id"].as_str().unwrap(), e["from"].as_str().unwrap(), e["hop"].as_u64().unwrap()), ("p1", "you", 0));
    let mut got = rec.got.lock().unwrap().clone(); assert_eq!(got.len(), 2);
    got.sort_by(|x, y| x.1.cmp(&y.1)); // the two are woken together: either may be first
    assert_eq!(got[0].2, "[message from you in #lab]\nhello all");
    assert_eq!(got[0].3, Some(("person".into(), "room".into(), "lab".into())));
    assert!(got[0].1.ends_with(".0") && got[1].1.ends_with(".1"));
    assert_eq!(rpc(&hub, "bots.post", json!({"room":"r1","text":"hello all","msg":"p1"})).await["ok"], true);
    let count = |k: &str| kinds(&hub, n).iter().filter(|x| x.as_str() == k).count();
    assert_eq!((count("RoomPosted"), count("BotWoke")), (1, 2), "a repeat stores and wakes nothing");
    assert_eq!(rpc(&hub, "bots.post", json!({"room":"nope","text":"x"})).await["error"], "no such room");
    let (th, h) = (|id: &str| log(&hub).iter().rev().find(|e| e["$"] == "BotSet" && e["id"] == id).unwrap()["thread"].as_str().unwrap().to_string(), hub.rpc_for("bots.post").unwrap());
    let d = bot(&hub, "dd").await; let (ta, td) = (th(&a), th(&d)); assert!(!ta.is_empty() && !td.is_empty());
    assert!(h.hears("r1", &ta).await && !h.hears("r1", &td).await && !h.hears("nope", &ta).await, "who hears a room's posts");
    // a rename (a room row's Rename: no `members`) keeps who is in it
    let before = { let b = crate::bots::api::of(&hub).unwrap(); let w = b.world().await; w.room("r1").unwrap().members.clone() };
    assert_eq!(rpc(&hub, "bots.room", json!({"room":"r1","name":"bench"})).await["ok"], true);
    { let b = crate::bots::api::of(&hub).unwrap(); let w = b.world().await; let r = w.room("r1").unwrap(); assert_eq!((r.name.as_str(), &r.members), ("bench", &before)); assert!(!before.is_empty()); }
    assert_eq!(rpc(&hub, "bots.room_delete", json!({"room":"r1"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.post", json!({"room":"r1","text":"x"})).await["error"], "no such room");
}

#[test] fn bot_held_wakes_none() {
    // law bot_held_wakes_none: a message the guards hold (a paused room, a hop past the backstop) is heard by no bot (docs/SWARM.md)
    use super::gate::{verdict, Budget, PostMeta, Verdict, LIMITS};
    let p = PostMeta { member: "ada".into(), text: "x".into(), at: 1, ..Default::default() };
    assert_eq!(verdict(&[], &p, false, LIMITS.backstop + 1, &Budget::default(), &Budget::default(), &LIMITS), Verdict::Hold("backstop"));
    assert_eq!(verdict(&[], &p, true, 1, &Budget::default(), &Budget::default(), &LIMITS), Verdict::Hold("paused"));
}

// ---- the same scenario as the JS hub's, compared event by event ----
const JS_EVENTS: &str = include_str!("../../../../test/bots/fixtures/js-bots.jsonl");
const JS_STEPS: &str = include_str!("../../../../test/bots/fixtures/js-steps.json");

/// test/bots/filter.py: the events a bots scenario is about, without clocks
fn filter(ev: &[Value]) -> Vec<Value> {
    let threads: std::collections::HashSet<String> = ev.iter().filter(|e| e["$"] == "BotSet" && !e["thread"].as_str().unwrap_or("").is_empty()).map(|e| e["thread"].as_str().unwrap().to_string()).collect();
    const KEEP: [&str; 22] = ["BotSet", "BotDeleted", "RoomSet", "RoomDeleted", "RoomPosted", "BotWoke", "MemorySaved", "MemoryForgot", "SpaceSet", "WorktreeSet", "UberSet",
        "RoutineSet", "RoutinePlan", "RoutineFired", "RoutineSlot", "RoutineDone", "RoutineDeleted", "Reminded", "UberOp", "ConvSet", "MailPosted", "MailFile"];
    ev.iter().filter(|e| { let k = e["$"].as_str().unwrap_or(""); let th = e["thread"].as_str().unwrap_or("");
        let s = serde_json::to_string(e).unwrap_or_default();
        // what the JS hub's routing adds after a mail is filed (triage, escalations, claims) is slice 3: not compared
        if s.contains("triage-") || (k == "ThreadCreated" && (e["id"].as_str().unwrap_or("").starts_with("run") || e["id"].as_str().unwrap_or("").starts_with("mailcoord-"))) || (k == "ConvSet" && e["id"].as_str().unwrap_or("").starts_with("pair:")) || (k == "MailPosted" && e["conv"].as_str().unwrap_or("").starts_with("pair:"))
            || (k == "MessageFrom" && e["kind"] == "escalation") || (k == "SettingSet" && e["key"].as_str().unwrap_or("").starts_with("owner.mail.") && e["value"] == "") { return false }
        match k { "ThreadCreated" => e["project"] == "", "MessagePosted" => threads.contains(th) && e["role"] == "user", "MessageFrom" => threads.contains(th), "SettingSet" => e["key"].as_str().unwrap_or("").starts_with("owner.mail."),
            "WorktreeSet" => threads.contains(e["id"].as_str().unwrap_or("")), _ => KEEP.contains(&k) } })
        .map(|e| { let mut o = e.clone(); let m = o.as_object_mut().unwrap(); m.remove("at"); m.remove("wakes"); // (the recordings are older than `wakes`)
            for k in ["once", "slot"] { if m.get(k).and_then(Value::as_u64).map_or(false, |n| n > 0) { m.insert(k.into(), json!("<T>")); } } // instants are the run's own
            o }).collect()
}
/// The bots of a room are woken together, so whose records come first is chance: in each run of them they are put bot by bot (as the bots were
/// made), each bot's own in the order they were logged
fn by_bot(ev: &[Value]) -> Vec<Value> {
    let bots: Vec<(&str, &str)> = ev.iter().filter(|e| e["$"] == "BotSet").map(|e| (e["id"].as_str().unwrap_or(""), e["thread"].as_str().unwrap_or(""))).collect();
    let whose = |e: &Value| match e["$"].as_str() {
        Some("BotWoke") => bots.iter().position(|b| e["bot"] == b.0),
        Some("MessagePosted" | "MessageFrom") => bots.iter().position(|b| e["thread"] == b.1),
        _ => None,
    };
    let mut out = ev.to_vec();
    for run in out.chunk_by_mut(|a, b| whose(a).is_some() && whose(b).is_some()) { run.sort_by_key(|e| whose(e)) }
    out
}
/// ids the hub made (b/t/m + 10-digit clock + "-" + counter) become ordinals by first appearance; a worktree path loses its home
fn norm(ev: &[Value]) -> Vec<String> {
    let ev = by_bot(ev); let mut seen: Vec<String> = vec![];
    ev.iter().map(|e| {
        // a BotSet's cat since setup's Your uberbot (bots/cat.rs): the recordings stored the name's raw seed as `look` and had no `auto` or
        // `color`; the look shown is that seed mod 72 either way, so the cat is compared as drawn
        let mut e = e.clone();
        if e["$"] == "BotSet" { if let Some(o) = e.as_object_mut() { o.remove("auto"); o.remove("color"); if let Some(l) = o.get("look").and_then(Value::as_u64) { o.insert("look".into(), json!(l % 72)); } } }
        if e["$"] == "UberOp" { if let Ok(mut op) = serde_json::from_str::<Value>(e["op"].as_str().unwrap_or("")) { if op["k"] == "who" { if let Some(l) = op["look"].as_u64() { op["look"] = json!(l % 72); e["op"] = json!(op.to_string()); } } } }
        if e["$"] == "WorktreeSet" {
            if let Some(wt) = e.get("worktree").and_then(Value::as_str) {
                let wt = crate::plat::tmp::sl(wt);
                if let Some(i) = wt.rfind("/bots/") { e["worktree"] = json!(format!("<home>{}", &wt[i..])); }
            }
        }
        let s = serde_json::to_string(&e).unwrap();
        let cs: Vec<char> = s.chars().collect(); let mut out = String::new(); let mut i = 0;
        while i < cs.len() {
            let c = cs[i];
            let ok = "btm".contains(c) && (i == 0 || !cs[i - 1].is_ascii_alphanumeric() || (cs[i - 1] == 'n' && i >= 2 && cs[i - 2] == '\\')) && cs.len() > i + 12 && cs[i + 1..i + 11].iter().all(|d| d.is_ascii_digit()) && cs[i + 11] == '-' && cs[i + 12].is_ascii_digit();
            if ok { let mut j = i + 12; while j < cs.len() && cs[j].is_ascii_digit() { j += 1 } let tok: String = cs[i..j].iter().collect();
                let n = match seen.iter().position(|x| *x == tok) { Some(p) => p, None => { seen.push(tok); seen.len() - 1 } }; out += &format!("<{c}#{n}>"); i = j }
            else { out.push(c); i += 1 }
        }
        out
    }).collect()
}

#[tokio::test] async fn js_parity() {
    let (hub, _b, _r) = start("parity", "").await;
    let steps: Vec<Value> = serde_json::from_str(JS_STEPS).unwrap();
    let mut ids: std::collections::HashMap<&str, String> = Default::default();
    let run = |i: usize, m: &'static str, p: Value| { let hub = hub.clone(); let want = steps[i].clone(); async move {
        let r = rpc(&hub, m, p).await;
        assert_eq!((r["ok"].as_bool().unwrap(), r.get("error").and_then(Value::as_str).map(str::to_string)), (want["ok"].as_bool().unwrap(), want["error"].as_str().map(str::to_string)), "step {} ({})", i, want["name"]);
        if m == "bots.create" && r["ok"] == true { let b = r["bot"].as_str().unwrap().to_string(); let th = log(&hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == b.as_str()).unwrap()["thread"].as_str().unwrap().to_string();
            until(&hub, |l| l.iter().any(|e| e["$"] == "WorktreeSet" && e["id"] == th.as_str())).await; }
        r } };
    let ada = run(0, "bots.create", json!({"name":"ada","persona":"dry"})).await["bot"].as_str().unwrap().to_string(); ids.insert("ada", ada.clone());
    run(1, "bots.create", json!({"name":"ADA"})).await;
    let bob = run(2, "bots.create", json!({"name":"bob"})).await["bot"].as_str().unwrap().to_string();
    run(3, "bots.create", json!({"name":"bad name"})).await;
    run(4, "bots.edit", json!({"bot":ada,"persona":"new"})).await;
    run(5, "bots.edit", json!({"bot":"nope"})).await;
    run(6, "bots.room", json!({"room":"r1","name":"lab","members":format!("{ada}\n{bob}\nzed@far")})).await;
    run(7, "bots.post", json!({"room":"r1","text":"hello all","msg":"p1"})).await;
    run(8, "bots.post", json!({"room":"r1","text":"hello all","msg":"p1"})).await;
    run(9, "bots.post", json!({"room":"nope","text":"x"})).await;
    run(10, "bots.say", json!({"bot":ada,"text":"hi","msg":"m1"})).await;
    run(11, "bots.say", json!({"bot":ada,"text":"hi","msg":"m1"})).await;
    run(12, "bots.remember", json!({"bot":ada,"key":" My Key! ","kind":"PREF","text":"t","tags":"x"})).await;
    run(13, "bots.remember", json!({"bot":ada,"key":"k2","kind":"weird","text":"u"})).await;
    run(14, "bots.forget", json!({"bot":ada,"key":"k2"})).await;
    run(15, "bots.space", json!({"bot":ada,"action":"go","value":"x"})).await;
    run(16, "bots.delete", json!({"bot":bob})).await;
    run(17, "bots.delete", json!({"bot":bob})).await;
    run(18, "bots.say", json!({"bot":bob,"text":"x"})).await;
    run(19, "bots.post", json!({"room":"r1","text":"second","msg":"p2"})).await;
    run(20, "bots.room_delete", json!({"room":"r1"})).await;
    run(21, "bots.post", json!({"room":"r1","text":"x"})).await;
    let js: Vec<Value> = JS_EVENTS.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let ours = filter(&log(&hub));
    let (a, b) = (norm(&js), norm(&ours));
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() { assert_eq!(x, y, "event {i}: JS left, Rust right") }
    assert_eq!(a.len(), b.len(), "same number of events\nJS: {a:#?}\nRust: {b:#?}");
}

const JS_ROUTINE_EVENTS: &str = include_str!("../../../../test/bots/fixtures/js-routines.jsonl");
const JS_ROUTINE_STEPS: &str = include_str!("../../../../test/bots/fixtures/js-routines-steps.json");

#[tokio::test] async fn js_parity_routines() {
    std::env::set_var("TZ", "Etc/UTC"); // the recording's hub ran in UTC
    let (hub, _b, _r) = start("parity-routines", "").await;
    let steps: Vec<Value> = serde_json::from_str(JS_ROUTINE_STEPS).unwrap();
    let step = |i: usize, r: &Value| { let want = &steps[i]; assert_eq!((r["ok"].as_bool().unwrap(), r.get("error").and_then(Value::as_str).map(str::to_string)), (want["ok"].as_bool().unwrap(), want["error"].as_str().map(str::to_string)), "step {} ({})", i, want["name"]) };
    let ada = bot(&hub, "ada").await;
    let mut i = 1;
    for (m, p) in [
        ("bots.routine", json!({"bot":ada,"routine":"ro1","name":"morning","schedule":"daily 09:30","prompt":"good morning"})),
        ("bots.routine", json!({"bot":ada,"name":"x","schedule":"whenever","prompt":"p"})),
        ("bots.routine", json!({"bot":ada,"name":"x","prompt":"p"})),
        ("bots.routine", json!({"bot":ada,"name":"x","schedule":"daily 09:30","at":"in 1h","prompt":"p"})),
        ("bots.routine", json!({"bot":ada,"name":"x","schedule":"daily 09:30","tz":"not a zone","prompt":"p"})),
        ("bots.routine", json!({"bot":ada,"name":"x","at":"banana","prompt":"p"})),
        ("bots.routine", json!({"bot":"nope","name":"x","schedule":"daily 09:30","prompt":"p"})),
        ("bots.routine", json!({"bot":ada,"routine":"ro2","name":"soon","at":"in 3s","prompt":"once please"})),
        ("bots.routine", json!({"bot":ada,"routine":"ro3","name":"hourly","schedule":"@hourly","tz":"UTC","prompt":"tick"})),
        ("bots.routine", json!({"bot":ada,"routine":"ro3","name":"hourly","prompt":"tick","on":false,"keep":true})),
        ("bots.routine_run", json!({"routine":"ro1"})),
        ("bots.routine_run", json!({"routine":"ro2"})),
        ("bots.routine_delete", json!({"routine":"ro1"})),
        ("bots.routine_run", json!({"routine":"ro1"})),
        ("bots.routine_run", json!({"routine":"zz"})),
    ] { let r = rpc(&hub, m, p).await; step(i, &r); i += 1; }
    let js: Vec<Value> = JS_ROUTINE_EVENTS.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let (a, b) = (norm(&js), norm(&filter(&log(&hub))));
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() { assert_eq!(x, y, "event {i}: JS left, Rust right") }
    assert_eq!(a.len(), b.len(), "same number of events\nJS: {a:#?}\nRust: {b:#?}");
}

#[tokio::test] async fn routines_tick_fires_what_is_due_once_and_a_reminder_alerts() {
    std::env::set_var("TZ", "Etc/UTC");
    let (hub, bots, rec) = start("routine-tick", "").await;
    let ada = bot(&hub, "ada").await; let th = bots.world().await.bot(&ada).unwrap().thread.clone();
    // a one-time routine at a past instant is due; it fires once, then is done
    let past = 1_000_000u64;
    for e in [json!({"$":"RoutineSet","id":"o1","bot":ada,"name":"once","cron":"","prompt":"p1","on":true,"at":past}), json!({"$":"RoutinePlan","id":"o1","once":past + 10,"tz":"person","kind":"","at":past})] { hub.commit(&e).await.unwrap(); }
    assert_eq!(bots.tick_at(past + 20).await, 1); assert_eq!(bots.tick_at(past + 21).await, 0, "done is never due again");
    { let got = rec.got.lock().unwrap(); assert_eq!(got.len(), 1); assert_eq!(got[0].2, "[routine: once]\np1"); assert_eq!(got[0].3, Some(("routine:once".into(), "routine".into(), "once".into()))); }
    assert!(log(&hub).iter().any(|e| e["$"] == "RoutineDone" && e["id"] == "o1"));
    // a repeating routine fires once per slot
    for e in [json!({"$":"RoutineSet","id":"d1","bot":ada,"name":"daily","cron":"30 9 * * *","prompt":"p2","on":true,"at":past}), json!({"$":"RoutinePlan","id":"d1","once":0,"tz":"person","kind":"","at":past})] { hub.commit(&e).await.unwrap(); }
    let day = (past / 86400 + 1) * 86400 + 9 * 3600 + 30 * 60; // 09:30 UTC the next day
    assert_eq!(bots.tick_at(day - 1).await, 0); assert_eq!(bots.tick_at(day).await, 1); assert_eq!(bots.tick_at(day + 30).await, 0, "one fire per slot");
    // a reminder: no agent turn, an alert record for its thread
    for e in [json!({"$":"RoutineSet","id":"r1","bot":ada,"name":"water","cron":"","prompt":"drink\twater","on":true,"at":past}), json!({"$":"RoutinePlan","id":"r1","once":past + 10,"tz":"person","kind":"remind","at":past})] { hub.commit(&e).await.unwrap(); }
    let n = rec.got.lock().unwrap().len();
    assert_eq!(bots.tick_at(past + 30).await, 1);
    assert_eq!(rec.got.lock().unwrap().len(), n, "a reminder wakes no one");
    let ev = log(&hub); let rem = ev.iter().find(|e| e["$"] == "Reminded").unwrap();
    assert_eq!((rem["id"].as_str().unwrap(), rem["thread"].as_str().unwrap(), rem["text"].as_str().unwrap()), ("r1", th.as_str(), "drink\twater"));
    let al = ev.iter().rev().find(|e| e["$"] == "SettingSet" && e["key"] == format!("alert.{th}").as_str()).unwrap()["value"].as_str().unwrap().to_string();
    let f: Vec<&str> = al.split('\t').collect(); assert_eq!((f[0], f[1], f[4]), ("reminder", "remind-r1", "drink water"));
    // a deleted/retired bot's routines and reminders never fire (prevents duplicate alerts after move/demote)
    for e in [json!({"$":"RoutineSet","id":"r2","bot":ada,"name":"water2","cron":"","prompt":"stale","on":true,"at":past}), json!({"$":"RoutinePlan","id":"r2","once":past + 10,"tz":"person","kind":"remind","at":past}), json!({"$":"BotDeleted","id":ada,"at":past + 35})] { hub.commit(&e).await.unwrap(); }
    assert_eq!(bots.tick_at(past + 40).await, 0, "retired bot must not fire routines or reminders");
}

/// the run's own machine id, uberbot id, stamp seconds and one-time instants inside op bodies, as test/bots/filter.py makes them
fn canon(raw: &[Value]) -> Vec<String> {
    let me = raw.iter().rev().find(|e| e["$"] == "SettingSet" && e["key"] == "machine.id").and_then(|e| e["value"].as_str()).unwrap_or("").to_string();
    let uid = raw.iter().find(|e| e["$"] == "UberSet" && !e["uid"].as_str().unwrap_or("").is_empty()).and_then(|e| e["uid"].as_str()).unwrap_or("").to_string();
    norm(&filter(raw)).into_iter().map(|mut s| {
        if !me.is_empty() { s = s.replace(&me, "<me>") } if !uid.is_empty() { s = s.replace(&uid, "<uid>") }
        let cs: Vec<char> = s.chars().collect(); let mut o = String::new(); let mut i = 0;
        while i < cs.len() { // 10 digits . 6 digits . <me>  ->  <S>.dddddd.<me>
            let st: String = cs[i..].iter().take(25).collect();
            if i + 10 <= cs.len() && cs[i..i + 10].iter().all(|c| c.is_ascii_digit()) && (i == 0 || !cs[i - 1].is_ascii_digit()) && st.len() >= 21 && &st[10..11] == "." && st[11..17].bytes().all(|b| b.is_ascii_digit()) && st[17..].starts_with(".<me>") { o += "<S>.<c>"; i += 17 } else { o.push(cs[i]); i += 1 }
        }
        let mut res = String::new(); let mut rest = o.as_str(); // once\":N inside an op body
        while let Some(p) = rest.find("once\\\":") { let (a, b) = rest.split_at(p + 7); res += a; let d = b.bytes().take_while(u8::is_ascii_digit).count(); if d > 0 && !b.starts_with('0') { res += "<T>"; rest = &b[d..] } else { rest = b } }
        res + rest
    }).collect()
}

#[tokio::test] async fn uber_join_makes_a_replica_bot_tied_to_the_offered_uid() {
    // Ub.joined: ThreadCreated, BotSet, UberSet, the offer cleared, then the bind op as this machine's first op under the uid
    let (hub, bots, _r) = start("uber-join", "").await;
    hub.commit(&json!({"$":"SettingSet","key":"uber.offer","value":"{\"uid\":\"u9-x\",\"name\":\"kit\",\"look\":7,\"machine\":\"m2\",\"link\":\"l1\"}","at":3})).await.unwrap();
    let n = log(&hub).len();
    let r = rpc(&hub, "bots.uber_join", json!({"uid":"u9-x"})).await; assert_eq!(r["ok"], true); let b = r["bot"].as_str().unwrap().to_string();
    let ev = log(&hub); let all: Vec<&Value> = ev[n..].iter().filter(|e| e["$"] != "WorktreeSet").collect();
    assert!(all[1]["$"] == "SettingSet" && all[1]["key"].as_str().unwrap().starts_with("account.thread."), "the thread's account binding follows its ThreadCreated");
    let new: Vec<&Value> = all.iter().enumerate().filter(|(i, _)| *i != 1).map(|(_, e)| *e).collect();
    let kinds: Vec<&str> = new.iter().map(|e| e["$"].as_str().unwrap()).collect();
    assert_eq!(kinds, vec!["ThreadCreated", "BotSet", "UberSet", "SettingSet", "UberOp"]);
    assert_eq!((new[0]["title"].as_str().unwrap(), new[0]["project"].as_str().unwrap()), ("kit", ""));
    assert_eq!((new[1]["id"].as_str().unwrap(), new[1]["look"].as_u64().unwrap(), new[1]["persona"].as_str().unwrap(), new[1]["thread"].as_str().unwrap()), (b.as_str(), 7, "", new[0]["id"].as_str().unwrap()));
    assert_eq!((new[2]["bot"].as_str().unwrap(), new[2]["uid"].as_str().unwrap()), (b.as_str(), "u9-x"));
    assert_eq!((new[3]["key"].as_str().unwrap(), new[3]["value"].as_str().unwrap()), ("uber.offer", ""));
    let me = bots.world().await.me();
    assert_eq!((new[4]["uid"].as_str().unwrap(), new[4]["origin"].as_str().unwrap(), new[4]["n"].as_u64().unwrap()), ("u9-x", me.as_str(), 1));
    assert_eq!(new[4]["op"], format!(r#"{{"k":"bind","machine":"{me}","bot":"{b}","thread":"{}","name":"kit"}}"#, new[0]["id"].as_str().unwrap()).as_str());
    assert_eq!(bots.world().await.uber_bot(), b);
    // the offer is spent; a second join is refused as an uberbot already here
    assert_eq!(rpc(&hub, "bots.uber_join", json!({"uid":"u9-x"})).await["error"], "that uberbot is not on offer here");
    // a name taken: offer again under another uid with the name of a bot here
    bot(&hub, "kit2").await;
    hub.commit(&json!({"$":"SettingSet","key":"uber.offer","value":"{\"uid\":\"u10-y\",\"name\":\"kit2\",\"look\":1}","at":4})).await.unwrap();
    assert_eq!(rpc(&hub, "bots.uber_join", json!({"uid":"u10-y"})).await["error"], "this machine has an uberbot already; make it not the uberbot first");
}

#[tokio::test] async fn uber_home_moves_the_lease_one_term_on_from_another_machines() {
    // Ub.home: with another machine holding the lease at term 2, this machine's lease op is term 3 and its stamp is later than the last one seen
    let (hub, bots, _r) = start("uber-home", "").await;
    let bub = bot(&hub, "bub").await;
    hub.commit(&json!({"$":"UberSet","bot":bub,"uid":"u5-z","at":9})).await.unwrap();
    hub.commit(&json!({"$":"UberOp","uid":"u5-z","origin":"mX","n":1,"stamp":"4102444800.000004.mX","op":"{\"k\":\"lease\",\"holder\":\"mX\",\"term\":2}","at":9})).await.unwrap();
    { let w = bots.world().await; assert_eq!(w.lease(), ("mX".to_string(), 2)); assert!(!w.holder_me()); }
    let n = log(&hub).len();
    assert_eq!(rpc(&hub, "bots.uber_home", json!({})).await["ok"], true);
    let op = &log(&hub)[n]; let me = bots.world().await.me();
    assert_eq!((op["$"].as_str().unwrap(), op["origin"].as_str().unwrap(), op["n"].as_u64().unwrap()), ("UberOp", me.as_str(), 1));
    assert_eq!(op["op"], format!(r#"{{"k":"lease","holder":"{me}","term":3}}"#).as_str());
    assert_eq!(op["stamp"], format!("4102444800.000005.{me}").as_str(), "later than the other machine's stamp whatever the clock says");
    assert_eq!(log(&hub).len(), n + 1);
    { let w = bots.world().await; assert_eq!(w.lease(), (me.clone(), 3)); assert!(w.holder_me()); }
    assert_eq!(rpc(&hub, "bots.uber_home", json!({})).await["ok"], true); assert_eq!(log(&hub).len(), n + 1, "already the holder: nothing");
}

#[tokio::test]
async fn mail_switched_off_while_a_snooze_waits_stays_put() {
    let (h, bots, _) = start("due-switch", "").await;
    h.commit_many(&[
        json!({"$":"SettingSet","key":"mail.on","value":"on","at":1}),
        json!({"$":"MailMarked","bot":"a","conv":"c","status":"snoozed","until":10,"seen":1,"at":2}),
    ]).await.unwrap();
    assert_eq!(bots.world_read().await.mail.due(11).len(), 1);
    let busy = bots.tx_lock().await;
    let due = bots.mail_due(11);
    tokio::pin!(due);
    tokio::select! { biased; _ = &mut due => panic!("expected the transaction to wait"), _ = std::future::ready(()) => {} }
    h.commit(&json!({"$":"SettingSet","key":"mail.on","value":"off","at":11})).await.unwrap();
    drop(busy);
    due.await;
    assert_eq!(bots.world_read().await.mail.mark_of("a", "c").status, "snoozed");
    h.commit(&json!({"$":"SettingSet","key":"mail.on","value":"on","at":12})).await.unwrap();
    bots.mail_due(12).await;
    assert_eq!(bots.world_read().await.mail.mark_of("a", "c").status, "unread");
}

const JS_MAIL1_EVENTS: &str = include_str!("../../../../test/bots/fixtures/js-mail1.jsonl");
const JS_MAIL1_STEPS: &str = include_str!("../../../../test/bots/fixtures/js-mail1-steps.json");

#[tokio::test] async fn js_parity_mail_filing() {
    // the mailroom on: a room post is filed, a routine's firing is filed instead of delivered; the uberbot's routine is filed with an owner ticket. Compared with a JS-hub recording
    // (events, and the journal files line by line) up to the post in the uberbot's room: there the JS hub filed nothing, so the uberbot never heard it, and this hub files it on purpose.
    std::env::set_var("TZ", "Etc/UTC");
    let (hub, bots, rec) = start("parity-mail1", "").await;
    let steps: Vec<Value> = serde_json::from_str(JS_MAIL1_STEPS).unwrap();
    let step = |i: usize, r: &Value| { let want = &steps[i]; assert_eq!((r["ok"].as_bool().unwrap(), r.get("error").and_then(Value::as_str).map(str::to_string)), (want["ok"].as_bool().unwrap(), want["error"].as_str().map(str::to_string)), "step {} ({})", i, want["name"]) };
    let ada = bot(&hub, "ada").await; let bob = bot(&hub, "bob").await;
    hub.commit(&json!({"$":"SettingSet","key":"mail.on","value":"on","at":1})).await.unwrap();
    step(3, &rpc(&hub, "bots.room", json!({"room":"r1","name":"lab","members":format!("{ada}\n{bob}")})).await);
    step(4, &rpc(&hub, "bots.post", json!({"room":"r1","text":"hello all","msg":"p1"})).await);
    step(5, &rpc(&hub, "bots.post", json!({"room":"r1","text":"hello all","msg":"p1"})).await);
    step(6, &rpc(&hub, "bots.routine", json!({"bot":ada,"routine":"ro1","name":"later","at":"in 3d","prompt":"do it"})).await);
    step(7, &rpc(&hub, "bots.routine_run", json!({"routine":"ro1"})).await);
    // with the mailroom on the bot's agent is not told directly: its mail starts a run, whose brief is the only delivery
    for _ in 0..100 { if !rec.got.lock().unwrap().is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    assert!(rec.got.lock().unwrap().iter().all(|g| g.0.starts_with("run") && g.2.starts_with("<charter>")), "only a run's brief is delivered");
    hub.commit(&json!({"$":"SettingSet","key":"mail.on","value":"off","at":2})).await.unwrap();
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; step(9, &r); let bub = r["bot"].as_str().unwrap().to_string();
    until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet")).await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "WorktreeSet").count() >= 3).await;
    assert!(bots.uber_init(now_s()).await > 0);
    step(10, &rpc(&hub, "bots.room", json!({"room":"r2","name":"ops","members":format!("{bub}\n{ada}")})).await);
    step(11, &rpc(&hub, "bots.post", json!({"room":"r2","text":"status?","msg":"p2"})).await);
    step(12, &rpc(&hub, "bots.routine", json!({"bot":bub,"routine":"ro2","name":"morning","at":"in 3d","prompt":"plan the day"})).await);
    step(13, &rpc(&hub, "bots.routine_run", json!({"routine":"ro2"})).await);
    let js: Vec<Value> = JS_MAIL1_EVENTS.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let mut ours = log(&hub);
    let dir = hub.cfg.home.join("mail"); let mut names: Vec<String> = std::fs::read_dir(&dir).map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default(); names.sort();
    for n in names.iter().filter(|n| n.ends_with(".jsonl")) { let lines: Vec<String> = std::fs::read_to_string(dir.join(n)).unwrap().lines().map(str::to_string).collect(); ours.push(json!({"$":"MailFile","name":n,"lines":lines})); }
    let (a, b): (Vec<String>, Vec<String>) = (norm(&js).iter().map(|s| unclock(s)).collect(), canon(&ours).iter().map(|s| unclock(s)).collect());
    let at = |v: &[String]| v.iter().position(|s| s.contains("RoomPosted") && s.contains("\"p2\"")).expect("the post in the uberbot's room");
    assert_eq!(a[..=at(&a)], b[..=at(&b)], "JS left, Rust right");
    let file = |v: &[String], n: &str| v.iter().find(|s| s.contains("MailFile") && s.contains(n)).cloned();
    assert_eq!(file(&a, "room%3Ar1.jsonl"), file(&b, "room%3Ar1.jsonl")); assert!(file(&a, "routine%3Aro1.jsonl").is_some()); assert_eq!(file(&a, "routine%3Aro1.jsonl"), file(&b, "routine%3Aro1.jsonl"));
    assert!(file(&a, "room%3Ar2.jsonl").is_none() && file(&b, "room%3Ar2.jsonl").is_some(), "the post in the uberbot's room is filed here");
    let l = log(&hub); assert!(l.iter().any(|e| e["$"] == "RunSet" && e["conv"] == "room:r2" && e["bot"] == bub.as_str()), "and wakes a triage run");
    assert!(l.iter().any(|e| e["$"] == "MailPosted" && e["conv"] == "routine:ro2") && l.iter().any(|e| e["$"] == "SettingSet" && e["key"].as_str().unwrap_or("").starts_with("owner.mail.pending.")), "the uberbot's routine: filed with its ticket");
}
/// the run's clock inside a record (a ten-digit second, and the log length in an owner ticket's stamp)
fn unclock(s: &str) -> String {
    let cs: Vec<char> = s.chars().collect(); let mut o = String::new(); let mut i = 0;
    while i < cs.len() {
        if cs[i].is_ascii_digit() && (i == 0 || !cs[i - 1].is_ascii_alphanumeric()) { let mut j = i; while j < cs.len() && cs[j].is_ascii_digit() { j += 1 }
            if j - i == 10 { o += "<T>"; i = j; if i < cs.len() && cs[i] == ':' { o.push(':'); i += 1; let k = i; while i < cs.len() && cs[i].is_ascii_digit() { i += 1 } if i > k { o += "<n>" } } continue } }
        o.push(cs[i]); i += 1
    }
    o
}

mod mail_tests {
    use super::super::mail::*;
    use super::*;
    fn o(f: &str, k: &str, r: &str) -> Origin { Origin::new(f, k, r) }
    #[test] fn mail_route_names_the_conversation() {
        // Mail.route_kind: the conversation a mail belongs to, by the origin's kind
        assert_eq!(route(&o("thread:b", "thread", ""), "bot:a"), "pair:bot:a|thread:b");
        assert_eq!(route(&o("bot:a", "bot", ""), "bot:b"), "pair:bot:a|bot:b");
        assert_eq!(route(&o("x", "room", "lab"), "room:lab"), "room:lab");
        assert_eq!(route(&o("x", "room", "dm:ada:you"), "room:dm:ada:you"), "pair:bot:ada|person");
        assert_eq!(route(&o("thread:t1", "launch", ""), "bot:a"), "launch:t1");
        assert_eq!(route(&o("thread:t1", "task", ""), "bot:a"), "launch:t1");
        assert_eq!(route(&o("thread:t1", "wake", ""), "bot:a"), "launch:t1");
        assert_eq!(route(&o("thread:t1", "wake", "w9"), "bot:a"), "wake:w9");
        assert_eq!(route(&o("routine:r", "routine", "r"), "bot:a"), "routine:r");
        assert_eq!(route(&o("hook:h", "hook", "h"), "bot:a"), "hook:h");
        assert_eq!(route(&o("peer:m2", "peer", "x"), "bot:a"), "peer:m2:x");
        assert_eq!(route(&o("backplane", "deploy", ""), "bot:a"), "system:a");
        assert_eq!(route(&o("person", "person", ""), "bot:a"), "");
    }
    #[tokio::test] async fn mail_recover_gives_a_journaled_body_its_header_once() {
        let (hub, bots, _r) = start("mail-recover", "").await;
        while bots.quiet.busy.load(std::sync::atomic::Ordering::SeqCst) > 0 { tokio::time::sleep(std::time::Duration::from_millis(5)).await; }
        let b = Body { conv: Conv { id: "routine:r9".into(), subject: "s".into(), kind: "routine".into(), parts: vec!["routine:r9".into(), "bot:x".into()], project: String::new(), tags: vec![], made: 7, last: 7, n: 0 },
            mail: Hdr { id: "m-lost".into(), conv: "routine:r9".into(), from: "routine:r9".into(), to: "bot:x".into(), kind: "routine".into(), r#ref: "r9".into(), want: "act".into(), head: "h".into(), size: 1, at: 7 }, text: "t".into() };
        store::append(&hub.cfg.home, &b).unwrap();
        // a torn last write is cut off by the next append, and does not count
        { use std::io::Write; let mut f = std::fs::OpenOptions::new().append(true).open(store::path(&hub.cfg.home, "routine:r9")).unwrap(); f.write_all(b"{\"v\":1,\"conv").unwrap(); }
        assert_eq!(bots.mail_recover().await, 1);
        let ev = log(&hub); assert_eq!(ev.iter().filter(|e| e["$"] == "MailPosted" && e["id"] == "m-lost").count(), 1); assert!(ev.iter().any(|e| e["$"] == "ConvSet" && e["id"] == "routine:r9"));
        assert_eq!(bots.mail_recover().await, 0, "once");
        let mut b2 = b.clone(); b2.mail.id = "m-two".into(); assert_eq!(store::append(&hub.cfg.home, &b2), Ok(true), "the torn line was repaired");
        assert_eq!(store::read(&store::path(&hub.cfg.home, "routine:r9")).len(), 2);
    }
}

mod store_tests {
    use super::super::mail::*;
    
    fn body(conv: &str, id: &str) -> Body {
        Body { conv: Conv { id: conv.into(), subject: "s".into(), kind: "pair".into(), parts: vec![], project: String::new(), tags: vec![], made: 1, last: 1, n: 0 },
            mail: Hdr { id: id.into(), conv: conv.into(), from: "a".into(), to: "b".into(), kind: "bot".into(), r#ref: String::new(), want: "fyi".into(), head: "h".into(), size: 1, at: 1 }, text: "SECRET".into() }
    }
    fn home(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("store-{name}")) }
    #[test] fn the_journal_is_not_opened_through_a_link() {
        use crate::plat::fs::symlink;
        let h = home("links"); let outside = home("links-outside");
        // a link in the journal's place: refused, and what it points at is not written
        std::fs::create_dir_all(h.join("mail")).unwrap(); let target = outside.join("elsewhere"); std::fs::write(&target, b"").unwrap();
        symlink(&target, store::path(&h, "c1")).unwrap();
        assert_eq!(store::append(&h, &body("c1", "m1")), Err(store::StoreError::Link)); assert_eq!(std::fs::read(&target).unwrap().len(), 0);
        assert!(store::read(&store::path(&h, "c1")).is_empty() && store::headers(&store::path(&h, "c1")).is_empty(), "nor read through it");
        // a second name for a journal: refused for a write
        assert_eq!(store::append(&h, &body("c2", "m1")), Ok(false)); std::fs::hard_link(store::path(&h, "c2"), h.join("mail").join("alias")).unwrap();
        assert_eq!(store::append(&h, &body("c2", "m2")), Err(store::StoreError::Hardlink)); assert_eq!(store::read(&store::path(&h, "c2")).len(), 1);
        // not a regular file
        std::fs::create_dir(store::path(&h, "c3")).unwrap(); assert_eq!(store::append(&h, &body("c3", "m1")), Err(store::StoreError::NotRegular));
        // the directory itself a link
        let h2 = home("links-dir"); symlink(&outside, h2.join("mail")).unwrap();
        assert_eq!(store::append(&h2, &body("c4", "m1")), Err(store::StoreError::Link)); assert!(!outside.join("c4.jsonl").exists());
        // errors say the kind, never the conversation
        assert!(!format!("{}", store::StoreError::Link).contains("c1"));
    }
    #[test] fn headers_drop_the_text_and_a_new_journal_is_private() {
        use crate::plat::fs::PermissionsExt;
        let h = home("hdr"); store::append(&h, &body("c", "m1")).unwrap(); store::append(&h, &body("c", "m2")).unwrap();
        let hs = store::headers(&store::path(&h, "c")); assert_eq!(hs.iter().map(|(_, m)| m.id.as_str()).collect::<Vec<_>>(), vec!["m1", "m2"]);
        assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(store::path(&h, "c")).unwrap().permissions().mode() & 0o777, 0o600), 0o600);
    }
}

// ---- the bots' MCP tools against the recorded JS hub ----
#[tokio::test] async fn bot_messages_past_the_depth_bound_are_held_and_wake_nobody() {
    // the chatter guard (docs/SWARM.md; it replaced the 6-hop cap): twelve messages back and forth with no claim, no done and no person, and the twelfth
    // is kept in its room for the person and wakes nobody
    let (hub, bots, rec) = start("tools-held", "").await;
    let (ada, bob) = (bot(&hub, "ada").await, bot(&hub, "bob").await);
    let lt = |b: &str| log(&hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == b).unwrap()["thread"].as_str().unwrap().to_string();
    let (ta, tb) = (lt(&ada), lt(&bob));
    let mut hop = 0;
    let cap = super::gate::LIMITS.chatter as u64;
    for i in 1..=cap {
        let (from, to) = if i % 2 == 1 { (&ta, "bob") } else { (&tb, "ada") };
        let before = rec.got.lock().unwrap().len();
        let (ok, body) = bots.tool_call(from, "bot_send", &json!({"to":to,"text":format!("m{i}"),"direct":true})).await;
        assert!(ok, "{body}");
        let woke = rec.got.lock().unwrap().len() > before;
        if i < cap { assert!(woke && body["held"].is_null(), "message {i}: {body}"); hop = i } else { assert!(!woke && body["held"] == true, "message {i}: {body}") }
        // the person's turn does not end between them: the hop the last woken bot stands at is what the next message goes past
        let _ = hop;
    }
    assert!(log(&hub).iter().any(|e| e["$"] == "RoomPosted" && e["hop"] == cap && e["held"] == "chatter" && e["text"] == format!("m{cap}")));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn two_sends_in_one_tick_get_two_message_ids_and_both_are_delivered() {
    // the id is decided before the commit: two sends of one second used to share `mail<now>-<len>`, and the second delivery was skipped with an ok
    let (hub, bots, rec) = start("sameid", "").await;
    let _ada = bot(&hub, "ada").await;
    hub.commit(&json!({"$":"ThreadCreated","id":"tw","project":"","title":"work","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2})).await.unwrap();
    let (a, b) = tokio::join!(rpc(&hub, "mail.send", json!({"to":"thread:tw","text":"one"})), rpc(&hub, "mail.send", json!({"to":"thread:tw","text":"two"})));
    assert_eq!((a["ok"].clone(), b["ok"].clone()), (json!(true), json!(true)));
    let got = rec.got.lock().unwrap().clone();
    let ids: std::collections::HashSet<_> = got.iter().filter(|g| g.0 == "tw").map(|g| g.1.clone()).collect();
    assert_eq!(got.iter().filter(|g| g.0 == "tw").count(), 2, "{got:?}"); assert_eq!(ids.len(), 2, "two ids: {ids:?}");
    assert_eq!(rpc(&hub, "mail.list", json!({})).await["result"]["total"], 1, "one conversation, two mails");
    let c = rpc(&hub, "mail.list", json!({})).await["result"]["convs"][0]["n"].clone(); assert_eq!(c, 2);
    // ids asked for in one second are distinct whatever the log's length
    let ids: std::collections::HashSet<String> = (0..50).map(|_| bots.hub_id("x", 5)).collect(); assert_eq!(ids.len(), 50);
}
pub(super) struct ToHolder { pub(super) holder: Arc<Bots>, pub(super) as_link: String, pub(super) sent: StdMutex<Vec<String>> }
impl mail::owner::OwnerLink for ToHolder {
    fn post<'a>(&'a self, link: &'a str, body: String) -> Fut<'a, Option<(u16, String)>> {
        Box::pin(async move { self.sent.lock().unwrap().push(link.to_string()); if link != "linkB" { return None } let o: Value = serde_json::from_str(&body).unwrap(); Some(self.holder.owner_received(&self.as_link, &o).await) })
    }
}
/// Walk A's outbox until `f` holds for its pending tickets (a walk already going makes ours return at once; the clock only bounds a hang).
pub(super) async fn walk_until(b: &Arc<Bots>, f: impl Fn(&[Value]) -> bool) { for _ in 0..800 { b.owner_outbox().await; if f(&b.owner_records().await) { return } tokio::time::sleep(std::time::Duration::from_millis(25)).await } panic!("the outbox never got there") }
pub(super) struct Pair { pub(super) bb: Arc<Bots>, pub(super) ba: Arc<Bots>, pub(super) ua: String, pub(super) ubb: String, pub(super) uid: String, pub(super) ame: String, pub(super) bme: String, pub(super) hb: crate::hub::TestHub, pub(super) ha: crate::hub::TestHub }
/// machine B holds the uberbot's conversation; machine A has a replica of it (same uid, the lease held by B) and the two know each other's links
pub(super) async fn owner_pair(tag: &str) -> Pair {
    std::env::set_var("TZ", "Etc/UTC");
    let (hb, bb, _r) = start(&format!("owner{tag}B"), "").await;
    let r = rpc(&hb, "bots.create", json!({"name":"bub","uber":true})).await; assert_eq!(r["ok"], true);
    until(&hb, |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().any(|e| e["$"] == "WorktreeSet")).await;
    assert!(bb.uber_init_now(now_s()).await > 0);
    let lb = log(&hb); let uid = lb.iter().find(|e| e["$"] == "UberSet").unwrap()["uid"].as_str().unwrap().to_string();
    let bme = hb.setting("machine.id").await.unwrap(); let ubb = lb.iter().find(|e| e["$"] == "UberSet").unwrap()["bot"].as_str().unwrap().to_string();
    let (ha, ba, _ra) = start(&format!("owner{tag}A"), "").await;
    let ua = bot(&ha, "ua").await; let ame = ha.setting("machine.id").await.unwrap(); assert_ne!(ame, bme);
    let mut evs: Vec<Value> = vec![json!({"$":"UberSet","bot":ua,"uid":uid,"at":5})];
    evs.extend(lb.iter().filter(|e| e["$"] == "UberOp").cloned());
    evs.push(json!({"$":"SettingSet","key":format!("uber.link.{uid}.{bme}"),"value":"linkB","at":6}));
    ha.commit_many(&evs).await.unwrap();
    hb.commit(&json!({"$":"SettingSet","key":format!("uber.link.{uid}.{ame}"),"value":"linkA","at":6})).await.unwrap();
    Pair { hb, bb, ha, ba, ua, ubb, uid, ame, bme }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn owner_mail_moves_waiting_mail_to_the_holder_and_is_acknowledged_once() {
    let Pair { hb, bb, ha, ba, ua, ubb, uid, ame, bme } = owner_pair("main").await;
    let link = Arc::new(ToHolder { holder: bb.clone(), as_link: "linkA".into(), sent: Default::default() });
    ba.set_owner_link(link.clone());
    // mail for the uberbot arrives on A: filed, with a pending ticket
    assert_eq!(rpc(&ha, "mail.send", json!({"to":format!("bot:{ua}"),"text":"hello owner\nmore"})).await["ok"], true);
    let pend = ba.owner_records().await; assert_eq!(pend.len(), 1, "{pend:?}"); let r = pend[0].clone(); assert_eq!(r["id"].as_str().unwrap().starts_with("mail"), true);
    // a walk of the background timer or owner_kick may hold the walker, and ours then returns at once: walk until the step has happened, not once
    walk_until(&ba, |r| r.is_empty() || r[0]["to"] == bme.as_str()).await;   // plans: the holder is chosen and persisted before IO
    walk_until(&ba, |r| r.is_empty()).await;                                 // sends
    assert_eq!(link.sent.lock().unwrap().as_slice(), ["linkB"]);
    assert!(ba.owner_records().await.is_empty(), "committed: the ticket is cleared");
    // B has the mail: its own conversation, the original text, addressed to its uberbot, and a ticket of its own
    let l = rpc(&hb, "mail.list", json!({})).await["result"].clone(); assert_eq!(l["total"], 1, "{l}");
    let cid = l["convs"][0]["id"].as_str().unwrap().to_string(); assert!(cid.starts_with("owner:"), "{cid}");
    assert!(l["convs"][0]["parts"].as_array().unwrap().iter().any(|p| p == &json!(format!("bot:{ubb}"))));
    let rd = rpc(&hb, "mail.read", json!({"conv":cid})).await["result"].clone(); assert_eq!(rd["mails"][0]["text"], "hello owner\nmore"); assert_eq!(rd["mails"][0]["to"], format!("bot:{ubb}").as_str());
    until(&hb, |l| l.iter().any(|e| e["$"] == "RunSet")).await;
    assert!(bb.owner_records().await.is_empty(), "the holder's run claims the ticket as it starts");
    // the same request again is acknowledged without a second filing; a wrong link, a stale term and a body that is not the ticket's are refused
    let key = mail::owner::key(&r);
    let req = |term: u64, id: &str| json!({"m":"owner.mail","p":{"sender":ame,"uid":uid,"term":term,"ticket":{"uid":uid,"origin":ame,"mail":{"id":id},"conversation":{},"id":id,"conv":"c"},"body":{},"hold":""}});
    let ticket = r.clone(); let again = json!({"m":"owner.mail","p":{"sender":ame,"uid":uid,"term":1,"ticket":ticket,"body":null,"hold":""}});
    assert_eq!(bb.owner_received("linkA", &again).await, (200, mail::owner::response(&ticket, "committed")));
    assert_eq!(bb.owner_received("linkZ", &again).await.0, 403);
    assert_eq!(bb.owner_received("linkA", &req(9, "m-new")).await, (409, mail::owner::response(&req(9, "m-new")["p"]["ticket"], "moved")));
    assert_eq!(bb.owner_received("linkA", &req(1, "m-new")).await.0, 400, "a ticket whose body is not there is invalid");
    assert_eq!(rpc(&hb, "mail.list", json!({})).await["result"]["total"], 1);
    assert!(key.starts_with("owner:["));
}

/// a link whose request takes a while (and counts), standing in for a slow machine
struct Slow { n: std::sync::atomic::AtomicUsize }
impl mail::owner::OwnerLink for Slow {
    fn post<'a>(&'a self, _l: &'a str, _b: String) -> Fut<'a, Option<(u16, String)>> { Box::pin(async move { self.n.fetch_add(1, std::sync::atomic::Ordering::SeqCst); tokio::time::sleep(std::time::Duration::from_millis(400)).await; None }) }
}
/// three machines, of which the first and the last are asleep; no answer comes before all three were asked
struct AskedTogether(tokio::sync::Barrier);
impl mail::owner::OwnerLink for AskedTogether {
    fn post<'a>(&'a self, l: &'a str, b: String) -> Fut<'a, Option<(u16, String)>> { Box::pin(async move {
        assert!(b.contains("bots.list")); self.0.wait().await;
        (l == "L2").then(|| (200, json!({"bots":["ada","bob"]}).to_string()))
    }) }
    fn machines(&self) -> Vec<(String, String, String)> { (1..4).map(|i| (format!("L{i}"), format!("m{i}"), String::new())).collect() }
}
/// bot_list asks every linked machine at once (one asleep never adds its wait to another's) and lists them in their own order
#[tokio::test] async fn the_bots_of_linked_machines_are_asked_for_at_once() {
    let (_hub, bots, _r) = start("far-bots-at-once", "").await;
    bots.set_owner_link(Arc::new(AskedTogether(tokio::sync::Barrier::new(3))));
    let r = tokio::time::timeout(std::time::Duration::from_secs(10), bots.far_bots()).await.expect("the machines were asked one after another");
    assert_eq!(r, json!([{"machine":"m1","link":"L1","away":true}, {"name":"ada@m2","machine":"m2","link":"L2"}, {"name":"bob@m2","machine":"m2","link":"L2"}, {"machine":"m3","link":"L3","away":true}]));
}
#[test] fn owner_copy_child_probe() {
    if std::env::var("BP_OWNER_COPY_PROBE").ok().as_deref() != Some("1") { return }
    assert!(crate::copy::on());
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap().block_on(async {
        let p = owner_pair("copy").await;
        assert_eq!(rpc(&p.ha, "mail.send", json!({"to":format!("bot:{}", p.ua),"text":"hi"})).await["ok"], true);
        // a walk plans nothing on a copy, so the ticket is given its recipient by hand: the one thing left to stop is the request
        let r = p.ba.owner_records().await.remove(0); let next = mail::owner::attempt(&r, &p.bme, 1, "s");
        p.ha.commit(&json!({"$":"SettingSet","key":mail::owner::pending_key(&mail::owner::key(&r)),"value":next.to_string(),"at":9})).await.unwrap();
        let link = Arc::new(Slow { n: Default::default() }); p.ba.set_owner_link(link.clone());
        p.ba.owner_outbox().await;
        assert_eq!(link.n.load(std::sync::atomic::Ordering::SeqCst), 0, "a hub on a copy of a log sends no mail to anyone");
        assert_eq!(p.ba.owner_records().await.len(), 1);
    });
}
#[test] fn a_hub_on_a_copy_walks_no_owner_outbox() {
    let me = std::env::current_exe().unwrap();
    let o = std::process::Command::new(me).args(["bots::tests::owner_copy_child_probe", "--exact", "--nocapture", "--test-threads=1"])
        .env("BACKPLANE_COPY", "1").env("BP_OWNER_COPY_PROBE", "1").env_remove("BACKPLANE_AGENTS").output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("owner_copy_child_probe ... ok"), "the probe ran: {}", String::from_utf8_lossy(&o.stdout));
}

/// the unprompted work of the lane: a due routine, the uberbot's first ops and a journal body whose header never reached the log
fn unprompted_probe() {
    let copy = crate::copy::on();
    assert_eq!(copy, std::env::var("BP_UNPROMPTED_EXPECT").ok().as_deref() == Some("quiet"), "the probe runs the mode it expects");
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap().block_on(async {
        let (hub, bots, _r) = start(if copy { "unprompted-copy" } else { "unprompted-live" }, "").await;
        let ada = bot(&hub, "ada").await;
        assert_eq!(rpc(&hub, "bots.routine", json!({"bot":ada,"name":"r","cron":"* * * * *","prompt":"p"})).await["ok"], true);
        let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; assert_eq!(r["ok"], true);
        until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().any(|e| e["$"] == "WorktreeSet" && e["id"] != "x")).await;
        let home = hub.cfg.home.clone();
        let conv = mail::Conv { id: "pair:orphan".into(), subject: "s".into(), kind: "pair".into(), parts: vec![], project: String::new(), tags: vec![], made: 1, last: 1, n: 0 };
        let mail = mail::Hdr { id: "orph1".into(), conv: "pair:orphan".into(), from: "a".into(), to: "b".into(), kind: "bot".into(), r#ref: String::new(), want: "fyi".into(), head: "h".into(), size: 1, at: 1 };
        assert_eq!(mail::store::append(&home, &mail::Body { conv, mail, text: "t".into() }), Ok(false));
        let n0 = hub.store.len();
        let (ticks, init, rec) = (bots.tick_at(now_s() + 300).await, bots.uber_init(now_s()).await, bots.mail_recover().await);
        if copy { assert_eq!((ticks, init, rec, hub.store.len()), (0, 0, 0, n0), "a hub on a copy fires no routine, makes no first ops, recovers no header, and writes nothing"); }
        else { assert!(ticks > 0 && init > 0 && rec > 0, "the same work runs on a live hub: {ticks} {init} {rec}"); assert!(hub.store.len() > n0) }
    });
}
#[test] fn unprompted_work_runs_live_and_not_on_a_copy_hub() {
    if std::env::var("BP_UNPROMPTED").ok().as_deref() == Some("1") { return unprompted_probe() }
    let me = std::env::current_exe().unwrap();
    for (copy, expect) in [(true, "quiet"), (false, "work")] {
        let mut c = std::process::Command::new(&me);
        c.args(["bots::tests::unprompted_work_runs_live_and_not_on_a_copy_hub", "--exact", "--nocapture", "--test-threads=1"]).env("BP_UNPROMPTED", "1").env("BP_UNPROMPTED_EXPECT", expect).env_remove("BACKPLANE_AGENTS");
        if copy { c.env("BACKPLANE_COPY", "1"); } else { c.env_remove("BACKPLANE_COPY"); }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{expect}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert!(String::from_utf8_lossy(&o.stdout).contains("unprompted_work_runs_live_and_not_on_a_copy_hub ... ok"), "the probe ran ({expect})");
    }
}

// ---- the ledger tools, notify_person and project_create against the recorded JS hub ----
#[tokio::test] async fn notify_skips_a_queued_message_when_it_finds_the_turn() {
    // Turn.of.state: a message waiting behind the turn is not its trigger
    let (hub, bots, rec) = start("notify-q", "").await;
    let b = bot(&hub, "ada").await; let th = log(&hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == b.as_str()).unwrap()["thread"].as_str().unwrap().to_string();
    hub.commit_many(&[json!({"$":"MessagePosted","thread":th,"msg":"m1","role":"user","text":"[routine: digest]\nmake it","at":100}), json!({"$":"MessagePosted","thread":th,"msg":"m2","role":"user","text":"later","at":101})]).await.unwrap();
    let digest = |bots: Arc<Bots>, th: String| async move { bots.tool_call_at(&th, "notify_person", &json!({"text":"d","reason":"digest"}), 200).await };
    assert!(!digest(bots.clone(), th.clone()).await.0, "the turn's message is the newest");
    *rec.queue.lock().unwrap() = vec!["m2".into()];
    assert_eq!(digest(bots.clone(), th.clone()).await, (true, json!({"ok":true,"note":DESK_ONLY})), "no uberbot here, so the desk only");
}
#[tokio::test] async fn a_filed_mail_to_the_uberbot_gives_its_agent_a_turn_once_however_often_it_is_routed() {
    // a routine's firing is filed for the uberbot; its run is bound to that input, claims the owner ticket, and the agent is handed the brief with the exact body.
    // Routing the same header again (the owner outbox walk does, every 20 s) starts nothing.
    std::env::set_var("TZ", "Etc/UTC");
    let (hub, bots, rec) = start("route-once", "").await;
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await; let bub = r["bot"].as_str().unwrap().to_string();
    until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet")).await;
    until(&hub, |l| l.iter().filter(|e| e["$"] == "WorktreeSet").count() >= 1).await;
    assert!(bots.uber_init(now_s()).await > 0);
    assert_eq!(rpc(&hub, "bots.routine", json!({"bot":bub,"routine":"ro2","name":"morning","at":"in 3d","prompt":"plan the day"})).await["ok"], true);
    assert_eq!(rpc(&hub, "bots.routine_run", json!({"routine":"ro2"})).await["ok"], true);
    for _ in 0..100 { if !rec.got.lock().unwrap().is_empty() { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    let got = rec.got.lock().unwrap().clone(); assert_eq!(got.len(), 1, "one brief");
    let (th, _msg, text, _o) = &got[0];
    assert!(th.starts_with("run") && text.starts_with("<charter>") && text.contains("<mail_history newest-first>") && text.contains("private mailroom triage"), "the owner's brief");
    let ev = log(&hub);
    let run = ev.iter().find(|e| e["$"] == "RunSet").expect("RunSet"); let mail_id = run["mail"].as_str().unwrap().to_string();
    assert_eq!((run["bot"].as_str().unwrap(), run["conv"].as_str().unwrap(), run["thread"].as_str().unwrap()), (bub.as_str(), "routine:ro2", th.as_str()));
    assert!(ev.iter().any(|e| e["$"] == "SettingSet" && e["key"] == format!("run.bound.{th}") && e["value"] == mail_id.as_str()), "bound to its input");
    assert!(ev.iter().any(|e| e["$"] == "SettingSet" && e["key"].as_str().unwrap_or("").starts_with("owner.mail.pending.") && e["value"] == ""), "the owner ticket is claimed with the run");
    let body = mail::store::read(&mail::store::path(&hub.cfg.home, "routine:ro2")).remove(0);
    let n = ev.len();
    bots.route_body(body.clone()).await; bots.route_body(body).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "RunSet").count(), 1, "a header already bound to a run starts no second one");
    assert_eq!(log(&hub).len(), n, "and logs nothing");
    assert_eq!(rec.got.lock().unwrap().len(), 1);
}

mod triage;
mod loops;
mod push;
mod standin;
mod ownrepo;
mod life;
mod swarm;
mod xswarm;
mod adopt;
mod projects;
mod waking;
mod missed;

async fn call_hook(hub: &Arc<Hub>, hid: &str, hs: Vec<(String, String)>, body: &str) -> (String, String) {
    let h = hub.http_for(&format!("/hook/{hid}")).expect("the /hook route is registered");
    let mut r = crate::auth::Req::new("POST", &format!("/hook/{hid}"), hs); r.body = body.as_bytes().to_vec();
    let a = h.call(hub, &r).await; (a.status.to_string(), String::from_utf8_lossy(&a.body).into_owned())
}
#[tokio::test] async fn a_webhook_is_made_signed_calls_reach_the_bot_once_and_revoking_drops_its_secret() {
    use crate::net::sign;
    let (hub, _b, rec) = start("hooks", "").await; let a = bot(&hub, "ada").await;
    assert_eq!(rpc(&hub, "bots.hook", json!({"bot":"nobody","name":"ci"})).await["ok"], false);
    let r = rpc(&hub, "bots.hook", json!({"bot":a,"name":"ci"})).await; assert_eq!(r["ok"], true, "{r}");
    let (hid, secret) = (r["hook"].as_str().unwrap().to_string(), r["secret"].as_str().unwrap().to_string());
    assert_eq!(r["path"], format!("/hook/{hid}")); assert_eq!(secret.len(), 64);
    let page = crate::bots::bot_page(&hub, &a, "hooks", 10).await.unwrap(); assert_eq!(page["hooks"][0]["name"], "ci");
    // no credentials, then a wrong signature, then a stale one
    assert_eq!(call_hook(&hub, &hid, vec![], "{}").await.0, "401 Unauthorized");
    let now = crate::bots::rpc::now_s(); let body = r#"{"event":"build","ok":true}"#;
    let hs = |ts: u64, sig: String| vec![("X-Backplane-Timestamp".to_string(), ts.to_string()), ("X-Backplane-Signature".to_string(), sig)];
    assert_eq!(call_hook(&hub, &hid, hs(now, "sha256=00".into()), body).await.1, "bad or stale signature");
    assert_eq!(call_hook(&hub, &hid, hs(now - 1000, sign::header(&secret, now - 1000, body)), body).await.1, "bad or stale signature");
    assert!(rec.got.lock().unwrap().is_empty(), "nothing reached the bot yet");
    // a genuine call: heard once as data, counted; the same call again is a replay
    let good = hs(now, sign::header(&secret, now, body));
    assert_eq!(call_hook(&hub, &hid, good.clone(), body).await, ("200 OK".to_string(), "ok".to_string()));
    assert_eq!(call_hook(&hub, &hid, good, body).await.1, "already seen");
    let got = rec.got.lock().unwrap().clone(); assert_eq!(got.len(), 1, "{got:?}"); assert!(got[0].2.starts_with("[webhook: ci] A signed request arrived."), "{}", got[0].2); assert!(got[0].2.contains(body));
    assert_eq!(crate::bots::bot_page(&hub, &a, "hooks", 10).await.unwrap()["hooks"][0]["count"], 1);
    // GitHub's signature, keyed by the secret's text and replayed by its delivery id
    let gh = format!("sha256={}", hex::encode(crate::net::owner::hmac_sha256(secret.as_bytes(), body.as_bytes())));
    let ghs = vec![("X-Hub-Signature-256".to_string(), gh), ("X-GitHub-Delivery".to_string(), "d1".to_string())];
    assert_eq!(call_hook(&hub, &hid, ghs.clone(), body).await.0, "200 OK"); assert_eq!(call_hook(&hub, &hid, ghs, body).await.1, "already seen");
    // a bearer token: none until one is made, then each call is new, then off
    let bearer = |t: &str| vec![("Authorization".to_string(), format!("Bearer {t}"))];
    assert_eq!(call_hook(&hub, &hid, bearer("x"), body).await.1, "this webhook has no bearer token: make one in its bot's Webhooks tab");
    let t = rpc(&hub, "bots.hook_token", json!({"hook":hid,"op":"show"})).await; let tok = t["token"].as_str().unwrap().to_string();
    assert_eq!(tok.len(), 32); assert!(t["tokenUrl"].as_str().unwrap().ends_with(&format!("/hook/{hid}")));
    assert_eq!(rpc(&hub, "bots.hook_token", json!({"hook":hid,"op":"show"})).await["token"], tok.as_str(), "shown again, not remade");
    assert_eq!(call_hook(&hub, &hid, bearer("wrong"), body).await.1, "wrong bearer token");
    assert_eq!(call_hook(&hub, &hid, bearer(&tok), body).await.0, "200 OK"); assert_eq!(call_hook(&hub, &hid, bearer(&tok), body).await.0, "200 OK");
    let new = rpc(&hub, "bots.hook_token", json!({"hook":hid,"op":"new"})).await["token"].as_str().unwrap().to_string(); assert_ne!(new, tok);
    assert_eq!(call_hook(&hub, &hid, bearer(&tok), body).await.1, "wrong bearer token");
    assert_eq!(rpc(&hub, "bots.hook_token", json!({"hook":"nope","op":"show"})).await["ok"], false);
    // revoking drops the hook and its files: the secret that signed before is refused
    assert_eq!(rpc(&hub, "bots.hook_revoke", json!({"hook":hid})).await["ok"], true);
    assert!(!hub.cfg.home.join("secrets/hooks").join(&hid).exists() && !hub.cfg.home.join("secrets/hooks").join(format!("{hid}.token")).exists());
    let n = rec.got.lock().unwrap().len(); let later = hs(now + 1, sign::header(&secret, now + 1, "x"));
    assert_eq!(call_hook(&hub, &hid, later, "x").await.0, "401 Unauthorized"); assert_eq!(rec.got.lock().unwrap().len(), n);
}

// ---- bots across linked machines (bots/far.rs): two hubs, each with its Bots, wired to each other through an OwnerLink that calls the other's `far_received`
// (the route's own gate, "only a link that is one of the owner's own", is net/rpc/tests.rs)
struct Wire { to: std::sync::OnceLock<Arc<Bots>>, as_link: String, peer_name: String, up: std::sync::atomic::AtomicBool, seen: StdMutex<Vec<String>>, hold: Hold,
    /** the machine finder has taken the other one from its list */ unlisted: std::sync::atomic::AtomicBool }
/// `bots.hello` held while `on` (a slow machine, made exact): `waiting` counts the ones that arrived
#[derive(Default)] struct Hold { on: std::sync::atomic::AtomicBool, waiting: std::sync::atomic::AtomicUsize }
impl mail::owner::OwnerLink for Wire {
    fn post<'a>(&'a self, link: &'a str, body: String) -> Fut<'a, Option<(u16, String)>> {
        Box::pin(async move {
            if link != "L1" || !self.up.load(std::sync::atomic::Ordering::SeqCst) || self.unlisted.load(std::sync::atomic::Ordering::SeqCst) { return None }
            let o: Value = serde_json::from_str(&body).unwrap(); let (m, p) = (o["m"].as_str().unwrap().to_string(), o["p"].clone());
            self.seen.lock().unwrap().push(m.clone());
            if m == "bots.hello" && self.hold.on.load(std::sync::atomic::Ordering::SeqCst) {
                self.hold.waiting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                while self.hold.on.load(std::sync::atomic::Ordering::SeqCst) { tokio::time::sleep(std::time::Duration::from_millis(10)).await }
            }
            let to = self.to.get().unwrap();
            if m == "mcp.call" { // what net/rpc.rs makes of it
                let (c, t) = to.far_received(&self.as_link, &format!("tool.{}", p["tool"].as_str().unwrap()), &p["args"]).await;
                return Some(if c == 200 { (200, json!({"ok":true,"body":serde_json::from_str::<Value>(&t).unwrap()}).to_string()) } else { (c, t) });
            }
            Some(to.far_received(&self.as_link, &m, &p).await)
        })
    }
    fn machines(&self) -> Vec<(String, String, String)> { if self.unlisted.load(std::sync::atomic::Ordering::SeqCst) { return vec![] } vec![("L1".into(), self.peer_name.clone(), "http://x".into())] }
}
struct Two { ba: Arc<Bots>, ra: Arc<Rec>, bb: Arc<Bots>, rb: Arc<Rec>, ada: String, bob: String, wa: Arc<Wire>, wb: Arc<Wire>, ha: crate::hub::TestHub, hb: crate::hub::TestHub }
async fn two(tag: &str) -> Two {
    let (ha, ba, ra) = start(&format!("far{tag}A"), "").await; let (hb, bb, rb) = start(&format!("far{tag}B"), "").await;
    let wa = Arc::new(Wire { to: Default::default(), as_link: "L1".into(), peer_name: "deskB".into(), up: true.into(), seen: Default::default(), hold: Default::default(), unlisted: false.into() });
    let wb = Arc::new(Wire { to: Default::default(), as_link: "L1".into(), peer_name: "deskA".into(), up: true.into(), seen: Default::default(), hold: Default::default(), unlisted: false.into() });
    wa.to.set(bb.clone()).ok(); wb.to.set(ba.clone()).ok();
    ba.set_owner_link(wa.clone()); bb.set_owner_link(wb.clone()); ba.far_start(); bb.far_start();
    let (ada, bob) = (bot(&ha, "ada").await, bot(&hb, "bob").await);
    Two { ha, ba, ra, hb, bb, rb, ada, bob, wa, wb }
}
fn thread_of(hub: &Arc<Hub>, bot: &str) -> String { log(hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == bot).unwrap()["thread"].as_str().unwrap().to_string() }
fn posts(hub: &Arc<Hub>, room: &str) -> Vec<(String, String)> { log(hub).iter().filter(|e| e["$"] == "RoomPosted" && e["room"] == room).map(|e| (e["from"].as_str().unwrap().to_string(), e["text"].as_str().unwrap().to_string())).collect() }
fn room_members(hub: &Arc<Hub>, room: &str) -> Option<String> { log(hub).iter().rev().find(|e| e["$"] == "RoomSet" && e["id"] == room).map(|e| e["members"].as_str().unwrap().to_string()) }

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_room_with_a_bot_on_another_machine_is_kept_on_both_and_posts_travel_both_ways() {
    let t = two("room").await;
    let (th_a, th_b) = (thread_of(&t.ha, &t.ada), thread_of(&t.hb, &t.bob));
    let (ok, r) = t.ba.tool_call(&th_a, "room_create", &json!({"name":"lab","members":"bob@deskB"})).await; assert!(ok, "{r}");
    let rid = log(&t.ha).iter().find(|e| e["$"] == "RoomSet").unwrap()["id"].as_str().unwrap().to_string();
    until(&t.hb, |l| l.iter().any(|e| e["$"] == "RoomSet" && e["id"] == rid.as_str())).await;
    assert_eq!(sorted(&room_members(&t.hb, &rid).unwrap()), sorted(&format!("{}\nada@L1", t.bob)), "B holds the room, ada as a bot of the other machine, bob as its own");
    // ada posts: bob hears it on B, from ada@deskA
    let (ok, _) = t.ba.tool_call(&th_a, "room_post", &json!({"room":"lab","text":"hi bob"})).await; assert!(ok);
    until(&t.hb, |l| l.iter().any(|e| e["$"] == "RoomPosted" && e["text"] == "hi bob")).await;
    assert_eq!(posts(&t.hb, &rid), vec![("ada@deskA".to_string(), "hi bob".to_string())]);
    for _ in 0..100 { if t.rb.got.lock().unwrap().iter().any(|g| g.0 == th_b) { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    assert!(t.rb.got.lock().unwrap().iter().any(|g| g.0 == th_b && g.2.contains("[message from ada@deskA in #lab]\nhi bob")), "bob's thread is told: {:?}", t.rb.got.lock().unwrap());
    // bob answers: A logs it and wakes ada
    let (ok, _) = t.bb.tool_call(&th_b, "room_post", &json!({"room":"lab","text":"hi ada"})).await; assert!(ok);
    until(&t.ha, |l| l.iter().any(|e| e["$"] == "RoomPosted" && e["text"] == "hi ada")).await;
    for _ in 0..100 { if t.ra.got.lock().unwrap().iter().any(|g| g.0 == th_a && g.2.contains("hi ada")) { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    assert!(t.ra.got.lock().unwrap().iter().any(|g| g.0 == th_a && g.2.contains("[message from bob@deskB in #lab]")));
    tokio::time::sleep(std::time::Duration::from_millis(300)).await; // an echo would show by now
    assert_eq!((posts(&t.ha, &rid).len(), posts(&t.hb, &rid).len()), (2, 2), "each post once on each machine, none sent back: {:?} {:?}", posts(&t.ha, &rid), posts(&t.hb, &rid));
    assert_eq!(log(&t.ha).iter().filter(|e| e["$"] == "RoomSet" && e["id"] == rid.as_str()).count(), 1, "the room change was not sent back and forth");
    assert_eq!(log(&t.hb).iter().filter(|e| e["$"] == "RoomSet" && e["id"] == rid.as_str()).count(), 1);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn room_images_reach_remote_bots_in_plain_rooms() {
    let t = two("room-pic").await;
    let th = thread_of(&t.ha, &t.ada);
    assert!(t.ba.tool_call(&th, "room_create", &json!({"name":"lab","members":"bob@deskB"})).await.0);
    until(&t.hb, |l| l.iter().any(|e| e["$"]=="RoomSet")).await;
    let room = log(&t.ha).into_iter().find(|e| e["$"]=="RoomSet").unwrap()["id"].clone();
    let img=json!({"mime":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="});
    let r = rpc(&t.ha, "bots.post", json!({"room":room,"text":"","attachments":[img]})).await;
    assert_eq!(r["ok"],true,"{r}");
    until(&t.hb, |l| l.iter().any(|e| e["$"]=="RoomPosted" && e["attachments"].is_array())).await;
    let posted = log(&t.ha).into_iter().find(|e| e["$"]=="RoomPosted" && e["attachments"].is_array()).unwrap();
    let id = posted["attachments"][0]["id"].as_str().unwrap();
    let mirrored = format!("L1~{}", room.as_str().unwrap());
    let entry = format!("L1~{}", posted["id"].as_str().unwrap());
    assert!(t.bb.fetch_room_image(&mirrored, "L1~unrelated", id).await.is_none());
    let snap = t.bb.fetch_room_image(&mirrored, &entry, id).await.unwrap();
    assert_eq!(snap.thread.unwrap(), format!("room:{mirrored}"));
    assert_eq!(crate::agents::inputs::b64(&std::fs::read(snap.path).unwrap()), img["data"]);
    for _ in 0..100 {
        if t.rb.got.lock().unwrap().iter().any(|g| crate::agents::inputs::read_images(&g.2).iter().any(|(_,b)| img["data"]==*b)) { return }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("remote bot did not receive image");
}
/// The room `lab` of ada on A and bob on B, on both; and what B has of it
async fn lab(t: &Two) -> String {
    assert!(t.ba.tool_call(&thread_of(&t.ha, &t.ada), "room_create", &json!({"name":"lab","members":"bob@deskB"})).await.0);
    until(&t.hb, |l| l.iter().any(|e| e["$"] == "RoomSet")).await;
    log(&t.ha).iter().find(|e| e["$"] == "RoomSet").unwrap()["id"].as_str().unwrap().to_string()
}
fn texts(hub: &Arc<Hub>, room: &str) -> Vec<String> { posts(hub, room).into_iter().map(|p| p.1).collect() }
fn up(t: &Two, on: bool) { t.wa.up.store(on, std::sync::atomic::Ordering::SeqCst) }
/// What A noted of posts that B misses: the notes in the log, the newest last ("" once B has all)
fn missing(hub: &Arc<Hub>) -> Vec<String> { log(hub).iter().filter(|e| e["$"] == "SettingSet" && e["key"].as_str().unwrap().starts_with("room.xout.L1.")).map(|e| e["value"].as_str().unwrap().to_string()).collect() }

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn posts_for_a_machine_that_is_away_reach_it_in_order_when_it_is_back() {
    let t = two("kept").await; let room = lab(&t).await; let th = thread_of(&t.ha, &t.ada);
    let say = |x: &'static str| { let (b, th) = (t.ba.clone(), th.clone()); async move { let (ok, r) = b.tool_call(&th, "room_post", &json!({"room":"lab","text":x})).await; assert!(ok, "{r}") } };
    say("one").await; until(&t.hb, |l| l.iter().any(|e| e["text"] == "one")).await;
    up(&t, false); say("two").await; until(&t.ha, |_| missing(&t.ha).len() == 1).await; say("three").await;
    // still away: nothing is lost by asking
    t.ba.far_behind_tick().await; assert_eq!(missing(&t.ha).len(), 1);
    // back, and a newer post comes before the tick: it does not go ahead of the two
    up(&t, true); say("four").await; tokio::time::sleep(std::time::Duration::from_millis(300)).await; assert_eq!(texts(&t.hb, &room), ["one"]);
    t.ba.far_behind_tick().await;
    until(&t.ha, |_| missing(&t.ha).last().is_some_and(|x| x.is_empty())).await;
    assert_eq!(texts(&t.hb, &room), ["one", "two", "three", "four"]); assert_eq!(missing(&t.ha).len(), 2, "one note when it began, one at its end");
    say("five").await; until(&t.hb, |l| l.iter().any(|e| e["text"] == "five")).await;
    let th_b = thread_of(&t.hb, &t.bob);
    for _ in 0..200 { if t.rb.got.lock().unwrap().iter().filter(|g| g.0 == th_b).count() >= 5 { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
    let heard: Vec<String> = t.rb.got.lock().unwrap().iter().filter(|g| g.0 == th_b).map(|g| g.2.clone()).collect(); assert_eq!(heard.len(), 5, "bob hears each once: {heard:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_room_made_while_the_other_machine_is_away_is_there_with_its_posts_when_it_is_back() {
    let t = two("kept-new").await; up(&t, false);
    let (ok, r) = t.ba.tool_call(&thread_of(&t.ha, &t.ada), "bot_send", &json!({"to":"bob@deskB","text":"build the board","topic":"board"})).await; assert!(ok, "{r}");
    until(&t.ha, |_| missing(&t.ha).iter().any(|x| x.starts_with('+'))).await; assert!(!log(&t.hb).iter().any(|e| e["$"] == "RoomSet"));
    up(&t, true); t.ba.far_behind_tick().await;
    until(&t.hb, |l| l.iter().any(|e| e["$"] == "RoomPosted" && e["text"] == "build the board")).await;
    until(&t.ha, |_| missing(&t.ha).last().is_some_and(|x| x.is_empty())).await;
    let th_b = thread_of(&t.hb, &t.bob);
    for _ in 0..200 { if t.rb.got.lock().unwrap().iter().any(|g| g.0 == th_b) { return } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
    panic!("bob was not woken");
}

/// A machine that is off leaves the machine finder's list at its next pass, long before most posts: they are kept all the same, with a room made then. Not
/// for a link that is not the owner's own machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn posts_are_kept_for_a_machine_the_finder_no_longer_lists() {
    let t = two("kept-off").await; let room = lab(&t).await; let th = thread_of(&t.ha, &t.ada); let off = |on: bool| { up(&t, !on); t.wa.unlisted.store(on, std::sync::atomic::Ordering::SeqCst) };
    let say = |x: &'static str| { let (b, th) = (t.ba.clone(), th.clone()); async move { let (ok, r) = b.tool_call(&th, "room_post", &json!({"room":"lab","text":x})).await; assert!(ok, "{r}") } };
    t.ha.commit(&json!({"$":"PeerSet","id":"L1","name":"deskB","url":"http://x","revoked":false,"at":1})).await.unwrap();
    off(true); say("a stranger's link").await; tokio::time::sleep(std::time::Duration::from_millis(1100)).await; assert!(missing(&t.ha).is_empty()); // (since when is kept in whole seconds: the next one is said in another)
    t.ha.commit(&json!({"$":"SettingSet","key":"peer.own.L1","value":"approved","at":1})).await.unwrap();
    say("one").await; until(&t.ha, |_| missing(&t.ha).len() == 1).await; say("two").await;
    let r = rpc(&t.ha, "bots.room", json!({"room":"new","name":"new","members":format!("{}\nbob@deskB", t.ada)})).await; assert_eq!(r["ok"], true, "{r}");
    until(&t.ha, |_| missing(&t.ha).last().is_some_and(|x| x.starts_with('+'))).await;
    let r = rpc(&t.ha, "bots.post", json!({"room":"new","text":"first"})).await; assert_eq!(r["ok"], true, "{r}");
    t.ba.far_behind_tick().await; assert_eq!(missing(&t.ha).len(), 2, "nothing is given up while it is away");
    off(false); t.ba.far_behind_tick().await;
    until(&t.hb, |_| texts(&t.hb, &room).len() == 2 && texts(&t.hb, "new").len() == 1).await; assert_eq!(texts(&t.hb, &room), ["one", "two"]);
    until(&t.ha, |_| missing(&t.ha).iter().filter(|x| x.is_empty()).count() == 2).await;
}

/// A hub that has just started does not know its owner's machines for some seconds and refuses the room (403): the posts wait, and are not taken for refused.
/// One that goes on refusing means it: it is not asked every minute for ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn posts_wait_for_a_machine_that_has_just_started() {
    let t = two("kept-new-start").await; let room = lab(&t).await; let th = thread_of(&t.ha, &t.ada); let knows = |on: bool| t.wb.unlisted.store(!on, std::sync::atomic::Ordering::SeqCst);
    let say = |x: &'static str| { let (b, th) = (t.ba.clone(), th.clone()); async move { let (ok, r) = b.tool_call(&th, "room_post", &json!({"room":"lab","text":x})).await; assert!(ok, "{r}") } };
    knows(false); say("one").await; until(&t.ha, |_| missing(&t.ha).len() == 1).await; say("two").await;
    let asked = || t.wa.seen.lock().unwrap().iter().filter(|m| *m == "bots.room_post").count();
    let n = asked(); t.ba.far_behind_tick().await; for _ in 0..200 { if asked() > n { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await }
    tokio::time::sleep(std::time::Duration::from_millis(100)).await; assert_eq!((asked(), missing(&t.ha).len()), (n + 1, 1), "asked once, still noted, nothing written again");
    knows(true); t.ba.far_behind_tick().await; until(&t.ha, |_| missing(&t.ha).last().is_some_and(|x| x.is_empty())).await;
    assert_eq!(texts(&t.hb, &room), ["one", "two"]);
    knows(false); say("three").await; until(&t.ha, |_| missing(&t.ha).len() == 3).await;
    for _ in 0..10 { let n = asked(); t.ba.far_behind_tick().await; for _ in 0..200 { if asked() > n { break } tokio::time::sleep(std::time::Duration::from_millis(25)).await } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    until(&t.ha, |_| missing(&t.ha).last().is_some_and(|x| x.is_empty())).await; let n = asked();
    t.ba.far_behind_tick().await; tokio::time::sleep(std::time::Duration::from_millis(200)).await; assert_eq!(asked(), n, "no more after that");
}

/// Hours later the talk is over: what was said is in the room, and nobody is woken for it. Of a long absence the newest posts come, and none that is days old.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn old_posts_come_as_history_and_only_so_many() {
    let t = two("kept-old").await; let room = lab(&t).await; let now = now_s(); up(&t, false);
    let old = |id: String, ago: u64| json!({"$":"RoomPosted","id":id,"room":room,"from":"ada","text":id,"hop":0,"at":now - ago});
    t.ha.commit(&old("days".into(), 4 * 86_400)).await.unwrap(); until(&t.ha, |_| missing(&t.ha).len() == 1).await;
    for i in 0..3 { t.ha.commit(&old(format!("p{i}"), 7200)).await.unwrap(); }
    up(&t, true); t.ba.far_behind_tick().await; until(&t.ha, |_| missing(&t.ha).last().is_some_and(|x| x.is_empty())).await;
    assert_eq!(texts(&t.hb, &room), ["p0", "p1", "p2"]);
    up(&t, false); t.ha.commit(&old("q0".into(), 7200)).await.unwrap(); until(&t.ha, |_| missing(&t.ha).len() == 3).await;
    for i in 1..60 { t.ha.commit(&old(format!("q{i}"), 7200)).await.unwrap(); }
    up(&t, true); t.ba.far_behind_tick().await; until(&t.ha, |_| missing(&t.ha).last().is_some_and(|x| x.is_empty())).await;
    let has = texts(&t.hb, &room); assert_eq!((has.len(), has[3].as_str(), has.last().unwrap().as_str()), (53, "q10", "q59"));
    // a machine from before this one sends them with their own hop: the time says it, and no mail is made of it either
    t.hb.commit(&json!({"$":"SettingSet","key":"mail.on","value":"on","at":now})).await.unwrap();
    let p = json!({"room":room,"msg":"late","from":"ada","text":"late","hop":0,"at":now - 7200});
    for _ in 0..2 { assert_eq!(t.bb.far_received("L1", "bots.room_post", &p).await.0, 200) }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let l = log(&t.hb); assert_eq!(l.iter().filter(|e| e["$"] == "RoomPosted" && e["text"] == "late").count(), 1, "sent twice, there once");
    assert!(l.iter().all(|e| e["$"] != "RoomPosted" || (e["held"] == "backstop" && e["wakes"].is_null()))); assert!(!l.iter().any(|e| e["$"] == "MailPosted" || e["$"] == "BotWoke"));
    assert!(t.rb.got.lock().unwrap().is_empty(), "nobody is woken");
}

/// Two transfers of one picture at once: both are answered well, and the picture is whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn one_picture_sent_twice_at_once_arrives() {
    use base64::{engine::general_purpose::STANDARD, Engine}; use sha2::Digest;
    let t = two("pic-twice").await; let room = lab(&t).await;
    let mut png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap(); png.resize(200 << 10, 7);
    let id = format!("{}.png", hex::encode(sha2::Sha256::digest(&png))); let half = 144 << 10;
    let part = |n: usize| { let (from, data) = if n == 0 { (0, &png[..half]) } else { (half, &png[half..]) }; json!({"room":room,"mirror":false,"id":id,"offset":from,"last":n == 1,"data":STANDARD.encode(data)}) };
    for (who, n) in [("first", 0), ("second", 0), ("first", 1), ("second", 1), ("a third", 0), ("a third", 1)] { let r = t.bb.far_received("L1", "bots.swarm_image", &part(n)).await; assert_eq!(r.0, 200, "{who}, part {n}: {}", r.1) }
    assert_eq!(crate::files::room_images::read(&t.hb.cfg.home, &room, &id).unwrap(), png);
}
fn sorted(s: &str) -> Vec<String> { let mut v: Vec<String> = s.lines().map(str::to_string).collect(); v.sort(); v }
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn bot_send_to_name_at_machine_opens_a_shared_room_and_the_plane_of_the_other_machine_reads() {
    let t = two("send").await;
    let (th_a, th_b) = (thread_of(&t.ha, &t.ada), thread_of(&t.hb, &t.bob));
    let (ok, r) = t.ba.tool_call(&th_a, "bot_list", &json!({})).await; assert!(ok);
    assert_eq!(r["elsewhere"][0]["name"], "bob@deskB", "{r}");
    let (ok, r) = t.ba.tool_call(&th_a, "bot_send", &json!({"to":"bob@deskB","text":"build the board","topic":"board"})).await; assert!(ok, "{r}");
    until(&t.hb, |l| l.iter().any(|e| e["$"] == "RoomPosted" && e["text"] == "build the board")).await;
    for _ in 0..100 { if t.rb.got.lock().unwrap().iter().any(|g| g.0 == th_b) { break } tokio::time::sleep(std::time::Duration::from_millis(50)).await }
    assert!(t.rb.got.lock().unwrap().iter().any(|g| g.0 == th_b && g.2.contains("build the board")));
    // the same topic again is the same room
    let (ok, _) = t.ba.tool_call(&th_a, "bot_send", &json!({"to":"bob@deskB","text":"and test it","topic":"board"})).await; assert!(ok);
    until(&t.hb, |l| l.iter().any(|e| e["$"] == "RoomPosted" && e["text"] == "and test it")).await;
    assert_eq!(log(&t.ha).iter().filter(|e| e["$"] == "RoomSet").count(), 1);
    // plane_read with `machine`: B's plane, its ids through the link
    let (ok, r) = t.ba.tool_call(&th_a, "plane_read", &json!({"machine":"deskB"})).await; assert!(ok, "{r}");
    let text = r["text"].as_str().unwrap(); assert!(text.contains("Status plane"), "{text}"); assert!(text.contains("L1~"), "bob's thread is named through the link: {text}");
    let (ok, r) = t.ba.tool_call(&th_a, "plane_read", &json!({"machine":"nowhere"})).await; assert!(!ok); assert!(r["error"].as_str().unwrap().contains("no machine of yours called nowhere"));
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn nothing_crosses_a_link_that_is_not_there_and_a_room_is_not_taken_by_guessing_its_id() {
    let t = two("down").await;
    let th_a = thread_of(&t.ha, &t.ada);
    t.wa.up.store(false, std::sync::atomic::Ordering::SeqCst); // away, or not the owner's own: the transport answers nothing
    let (ok, r) = t.ba.tool_call(&th_a, "bot_send", &json!({"to":"bob@deskB","text":"x","topic":"t"})).await; assert!(ok, "the room is made here; {r}");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!log(&t.hb).iter().any(|e| e["$"] == "RoomSet" || e["$"] == "RoomPosted"), "B heard nothing");
    let (ok, r) = t.ba.tool_call(&th_a, "plane_read", &json!({"machine":"deskB"})).await; assert!(!ok); assert!(r["error"].as_str().unwrap().contains("away"), "{r}");
    let (ok, r) = t.ba.tool_call(&th_a, "room_create", &json!({"name":"q","members":"bob@elsewhere"})).await; assert!(!ok); assert!(r["error"].as_str().unwrap().contains("no linked machine called elsewhere"), "{r}");
    // B has a room of its own; the other machine names its id and is told no
    let th_b = thread_of(&t.hb, &t.bob);
    assert!(t.bb.tool_call(&th_b, "room_create", &json!({"name":"mine","members":""})).await.0);
    let mine = log(&t.hb).iter().find(|e| e["$"] == "RoomSet").unwrap()["id"].as_str().unwrap().to_string();
    let (c, _) = t.bb.far_received("L1", "bots.room_sync", &json!({"room":mine,"name":"x","members":["ada@L1"],"deleted":false})).await; assert_eq!(c, 409);
    let (c, _) = t.bb.far_received("L1", "bots.room_post", &json!({"room":mine,"msg":"m1","from":"ada","text":"hello"})).await; assert_eq!(c, 403);
    let (c, _) = t.bb.far_received("L1", "bots.room_sync", &json!({"room":mine,"deleted":true})).await; assert_eq!(c, 409, "a room of its own is not deleted from elsewhere either");
}

// ---- the full mesh: three hubs, each linked directly to the other two. A link id is made per pair (`L<low><high>`: both ends of a pair use the same one, a third machine uses another), so a bot of a third machine travels as `name@<machine id>`.
struct Mesh3 { me: usize, nodes: Arc<std::sync::OnceLock<Vec<Arc<Bots>>>>, down: Arc<StdMutex<Vec<(usize, usize)>>>, sent: Arc<StdMutex<Vec<(usize, usize, String)>>> }
impl mail::owner::OwnerLink for Mesh3 {
    fn post<'a>(&'a self, link: &'a str, body: String) -> Fut<'a, Option<(u16, String)>> {
        Box::pin(async move {
            let (a, b): (usize, usize) = (link[1..2].parse().ok()?, link[2..3].parse().ok()?); let to = if a == self.me { b } else { a };
            if self.down.lock().unwrap().contains(&(self.me, to)) || self.down.lock().unwrap().contains(&(to, self.me)) { return None }
            let o: Value = serde_json::from_str(&body).unwrap(); let (m, p) = (o["m"].as_str().unwrap().to_string(), o["p"].clone());
            self.sent.lock().unwrap().push((self.me, to, m.clone()));
            let b = &self.nodes.get().unwrap()[to]; let from = link.to_string();
            Some(b.far_received(&from, &m, &p).await)
        })
    }
    fn machines(&self) -> Vec<(String, String, String)> { (0..3).filter(|j| *j != self.me).map(|j| (format!("L{}{}", j.min(self.me), j.max(self.me)), format!("m{j}"), format!("http://m{j}:3797"))).collect() }
}

#[tokio::test]
async fn machines_prompt_preserves_pins_and_allows_spreading_only_unpinned_work() {
    use crate::agents::{prompt::{build, PromptEnv}, tier::ModelTier};

    let (hub, bots, _) = start("machines-prompt", "").await;
    assert!(bots.machines_prompt().is_empty());

    bots.set_owner_link(Arc::new(Mesh3 {
        me: 0, nodes: Default::default(), down: Default::default(), sent: Default::default(),
    }));
    hub.mirrors().set_names(Arc::new(|| vec![("L01".into(), "m1".into()), ("L02".into(), "m2".into())]));
    hub.mirrors().set_away("L02", true);
    let machines = bots.machines_prompt();
    assert!(machines.starts_with("<machines>\n") && machines.ends_with("</machines>"));
    for rule in [
        "~machine or machine_route pins the target", "Never silently substitute another machine",
        "~local means the composing hub", "%project and &provider/model",
        "Without a pin, you may proactively spread", "parallel threads, swarm members or OS-specific work",
        "First check machine_list", "here means away=false", "with the project", "Verify the required environment",
        "resolved link as machine to thread_launch", "each relevant swarm_create member", "Omit machine only",
        "- ~m1 (m1, link L01): here", "- ~m2 (m2, link L02): away now",
    ] {
        assert!(machines.contains(rule), "missing {rule:?} in {machines}");
    }

    for tier in [ModelTier::Standard, ModelTier::Frontier] {
        for is_bot in [false, true] {
            let prompt = build(&PromptEnv { tier, is_bot, machines: machines.clone(), ..Default::default() });
            assert_eq!(prompt.matches(machines.as_str()).count(), 1, "{tier:?}, is_bot={is_bot}");
        }
    }
}

struct Three { b: Vec<Arc<Bots>>, bots: Vec<String>, th: Vec<String>, h: Vec<crate::hub::TestHub> }
async fn three(tag: &str) -> Three {
    let (mut h, mut b) = (vec![], vec![]);
    for (i, n) in ["ada", "bob", "cy"].iter().enumerate() { let (hub, bots, _r) = start(&format!("mesh{tag}{i}"), "").await; let _ = n; h.push(hub); b.push(bots); }
    let nodes = Arc::new(std::sync::OnceLock::new()); let down: Arc<StdMutex<Vec<(usize, usize)>>> = Default::default(); let sent: Arc<StdMutex<Vec<(usize, usize, String)>>> = Default::default();
    nodes.set(b.clone()).ok();
    for i in 0..3 { b[i].set_owner_link(Arc::new(Mesh3 { me: i, nodes: nodes.clone(), down: down.clone(), sent: sent.clone() })); b[i].far_start(); }
    let mut bots = vec![]; let mut th = vec![];
    for (i, n) in ["ada", "bob", "cy"].iter().enumerate() { let id = bot(&h[i], n).await; th.push(thread_of(&h[i], &id)); bots.push(id); }
    Three { h, b, bots, th }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)] async fn a_room_with_bots_on_three_machines_is_the_same_on_all_and_each_post_arrives_once() {
    let t = three("room").await;
    // machine ids are told on asking, are told apart, and persist in the home
    let mids: Vec<String> = (0..3).map(|i| t.b[i].my_mid()).collect();
    assert!(mids[0] != mids[1] && mids[1] != mids[2] && mids.iter().all(|m| m.len() == 16));
    assert_eq!(t.b[0].my_mid(), mids[0]); assert_eq!(std::fs::read_to_string(t.h[0].cfg.home.join("machine-id")).unwrap().trim(), mids[0]);
    let (ok, r) = t.b[0].tool_call(&t.th[0], "room_create", &json!({"name":"lab","members":"bob@m1\ncy@m2"})).await; assert!(ok, "{r}");
    let rid = log(&t.h[0]).iter().find(|e| e["$"] == "RoomSet").unwrap()["id"].as_str().unwrap().to_string();
    for i in [1, 2] { until(&t.h[i], |l| l.iter().any(|e| e["$"] == "RoomSet" && e["id"] == rid.as_str())).await; }
    // every machine holds the room with the other two machines' bots as bots of the machine they are on, its own as bare ids
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(sorted(&room_members(&t.h[0], &rid).unwrap()), sorted(&format!("{}\nbob@m1\ncy@m2", t.bots[0])), "A keeps them as typed");
    assert_eq!(sorted(&room_members(&t.h[1], &rid).unwrap()), sorted(&format!("{}\nada@L01\ncy@L12", t.bots[1])), "B reaches C by its own link to it");
    assert_eq!(sorted(&room_members(&t.h[2], &rid).unwrap()), sorted(&format!("{}\nada@L02\nbob@L12", t.bots[2])));
    // posts: each reaches each other machine once, from the sender's name and machine
    for (who, text) in [(0usize, "from ada"), (1, "from bob"), (2, "from cy")] {
        let (ok, r) = t.b[who].tool_call(&t.th[who], "room_post", &json!({"room":"lab","text":text})).await; assert!(ok, "{r}");
    }
    for i in 0..3 { until(&t.h[i], |l| l.iter().filter(|e| e["$"] == "RoomPosted" && e["room"] == rid.as_str()).count() >= 3).await; }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await; // an echo or a second copy would show by now
    for i in 0..3 {
        let got = posts(&t.h[i], &rid);
        assert_eq!(got.len(), 3, "machine {i}: {got:?}");
        assert_eq!(got.iter().map(|g| g.1.clone()).collect::<std::collections::BTreeSet<_>>().len(), 3, "each post once on machine {i}: {got:?}");
        assert!(got.iter().any(|g| g.0 == "ada@m0") == (i != 0) && got.iter().any(|g| g.0 == "bob@m1") == (i != 1) && got.iter().any(|g| g.0 == "cy@m2") == (i != 2), "senders on machine {i}: {got:?}");
    }
    // the room changes did not go round: each machine stored its room's members once or twice (the creation and the one that completed it), never more
    for i in 0..3 { let n = log(&t.h[i]).iter().filter(|e| e["$"] == "RoomSet" && e["id"] == rid.as_str()).count(); assert!(n <= 2, "machine {i} stored the room {n} times"); }
}

// A room's post deleted (session/msgdel.rs): the room's page, room_read and the guards' newest posts lose it, here and after the world is folded again; the line stays in the log.
#[tokio::test] async fn a_deleted_room_post_leaves_the_room() {
    use crate::session::msgdel;
    let (hub, bots, _r) = start("post-del", "").await;
    let ada = bot(&hub, "ada").await;
    hub.commit_many(&[json!({"$":"RoomSet","id":"r1","name":"shop","members":ada,"at":5}),
        json!({"$":"RoomPosted","id":"p1","room":"r1","from":"","text":"first from the person","hop":0,"at":6}),
        json!({"$":"RoomPosted","id":"p2","room":"r1","from":"ada","text":"a bot's answer","hop":1,"at":7}),
        json!({"$":"RoomPosted","id":"p3","room":"r1","from":"hub","text":"paused","hop":0,"guard":true,"at":8})]).await.unwrap();
    let ids = |v: Vec<Value>| -> Vec<String> { v.iter().map(|p| p["id"].as_str().unwrap().to_string()).collect() };
    assert_eq!(ids(super::api::room_posts(&hub, "r1", 40).await.unwrap()), ["p1", "p2", "p3"]);
    // the bot's post, then the person's: each is one RoomPostDeleted
    msgdel::delete_post(&hub, "r1", "p2").await.unwrap();
    assert_eq!(ids(super::api::room_posts(&hub, "r1", 40).await.unwrap()), ["p1", "p3"]);
    msgdel::delete_post(&hub, "r1", "p1").await.unwrap();
    assert_eq!(ids(super::api::room_posts(&hub, "r1", 40).await.unwrap()), ["p3"]);
    // refused: gone already, the guard's own note, a room that is not there, a room of another machine
    assert_eq!(msgdel::delete_post(&hub, "r1", "p2").await.unwrap_err(), msgdel::NO_POST);
    assert_eq!(msgdel::delete_post(&hub, "r1", "p3").await.unwrap_err(), msgdel::NOT_A_MESSAGE);
    assert_eq!(msgdel::delete_post(&hub, "nope", "p1").await.unwrap_err(), "unknown room");
    assert_eq!(msgdel::delete_post(&hub, "L~r1", "p1").await.unwrap_err(), msgdel::ELSEWHERE);
    let l = log(&hub); assert_eq!(l.iter().filter(|e| e["$"] == "RoomPostDeleted").count(), 2); assert_eq!(l.iter().filter(|e| e["$"] == "RoomPosted" && e["room"] == "r1").count(), 3, "no line is rewritten");
    { let w = bots.world().await; assert!(w.has_post("p1"), "the id stays taken: the same post sent again is not a new one");
      assert!(w.room_meta.get("r1").map_or(true, |m| m.iter().all(|p| p.id != "p1" && p.id != "p2")), "the guards read no deleted post"); }
    // a restart: the world folded from the whole log
    let mut w = super::world::World::default(); w.sync(&hub.store).unwrap(); assert_eq!(w.room_lines["r1"].len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn world_read_and_view_calls_do_not_stall_behind_tx_lock_while_writers_stay_serialized() {
    let (hub, bots, _r) = start("world-read-concurrency", "").await;
    let ada = bot(&hub, "ada").await;
    hub.commit_many(&[
        json!({"$":"UberSet","bot":ada,"uid":"u-conc","at":10}),
        json!({"$":"RoomSet","id":"r1","name":"lab","members":ada,"at":11}),
        json!({"$":"RoomPosted","id":"p1","room":"r1","from":"you","text":"hello","hop":0,"at":12}),
    ]).await.unwrap();
    // Ensure initial sync is done so world_read takes the shared fast path.
    let _ = bots.world_read().await;

    // Hold tx_lock (simulating a mutating writer in the middle of commit_many / facts_from).
    let tx = bots.tx_lock().await;

    // 1. Two concurrent world_read guards can be held simultaneously (shared RwLock read).
    let r1 = tokio::time::timeout(std::time::Duration::from_millis(200), bots.world_read())
        .await
        .expect("first world_read must not block behind tx_lock");
    let r2 = tokio::time::timeout(std::time::Duration::from_millis(200), bots.world_read())
        .await
        .expect("second concurrent world_read must not block behind first reader or tx_lock");
    assert_eq!(r1.uber_bot(), ada);
    assert_eq!(r2.uber_bot(), ada);
    drop(r2);
    drop(r1);

    // 2. View-side read APIs complete immediately while tx_lock is held.
    let (chat, page) = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        crate::bots::bot_view_from(&hub, &ada, "chat", 1000, 0),
    ).await.expect("bot_view_from must not stall behind tx_lock");
    assert!(chat.is_some(), "bot_view_from must return chat thread");
    assert_eq!(page.as_ref().and_then(|v| v["name"].as_str()), Some("ada"));

    let rpage = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        crate::bots::room_page(&hub, "r1", 1000),
    ).await.expect("room_page must not stall behind tx_lock");
    assert_eq!(rpage.as_ref().and_then(|v| v["posts"].as_array().map(|a| a.len())), Some(1));

    let meta = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        crate::bots::view_bots_meta(&hub, "u-conc", "desk"),
    ).await.expect("view_bots_meta must not stall behind tx_lock");
    assert!(meta.has_local_uber);
    assert_eq!(meta.uber_named, (ada.clone(), "ada".to_string()));

    // 3. A second writer IS serialized behind tx_lock (atomicity invariant preserved).
    let blocked = tokio::time::timeout(std::time::Duration::from_millis(50), bots.tx_lock()).await;
    assert!(blocked.is_err(), "second writer must wait while first writer holds tx_lock");
    drop(tx);
    let _tx2 = tokio::time::timeout(std::time::Duration::from_millis(200), bots.tx_lock())
        .await
        .expect("second writer must proceed once first writer releases tx_lock");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bot_create_concurrent_duplicate_name_is_atomic() {
    let (hub, bots, _r) = start("bot-create-atomic", "").await;
    let h1 = hub.clone();
    let h2 = hub.clone();
    let (r1, r2) = tokio::join!(
        tokio::spawn(async move { rpc(&h1, "bots.create", json!({"name":"racebot"})).await }),
        tokio::spawn(async move { rpc(&h2, "bots.create", json!({"name":"racebot"})).await }),
    );
    let (r1, r2) = (r1.unwrap(), r2.unwrap());
    let oks = [r1["ok"] == true, r2["ok"] == true].into_iter().filter(|b| *b).count();
    assert_eq!(oks, 1, "exactly one concurrent bots.create for same name must succeed: r1={r1} r2={r2}");
    let w = bots.world_read().await;
    assert_eq!(w.bots.values().filter(|b| !b.deleted && b.name == "racebot").count(), 1);
}

#[test]
fn startup_stalled_bot_reader_cannot_block_the_model() {
    let (mut send, batches) = batch_pipe();
    let (finished, wait) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        for i in 0..100 { send(i, vec![]); }
        finished.send(()).unwrap();
    });
    // Deliberately don't poll the consumer until the producer has finished.
    wait.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(batches.map(|(at, _)| at).collect::<Vec<_>>(), [0, 1]);
    worker.join().unwrap();
}

#[test]
fn startup_bot_preload_handles_shared_batches_gaps_quarantine_and_live_tail() {
    for mode in ["shared", "gap", "warm-model", "overlap"] {
        let dir = crate::plat::tmp::dir("bots-preload");
        let path = dir.join("events.jsonl");
        let first = r#"{"$":"SettingSet","key":"agent.model","value":"first"}"#;
        let poison = r#"{"$":"SettingSet","key":"agent.model","value":"bad"}"#;
        let last = r#"{"$":"SettingSet","key":"mail.on","value":"on"}"#;
        std::fs::write(&path, format!("{first}\n{poison}\n{last}\n")).unwrap();
        let store = crate::store::Store::open(&path).unwrap();
        let mut feed = super::rpc::preload(&store);
        let batch = store.range(0, store.len()).unwrap();
        store.quarantine(1, poison);
        match mode {
            "shared" => feed(0, batch),
            "gap" => feed(2, batch[2..].to_vec()),
            "overlap" => { feed(0, batch[..1].to_vec()); feed(0, batch); }
            _ => {}
        }
        drop(feed);
        store.append(r#"{"$":"SettingSet","key":"agent.model","value":"tail"}"#).unwrap();
        let mut world = crate::ckpt::take("bots", &store, || None::<super::world::World>).unwrap();
        assert_eq!(world.seen(), 3, "{mode}");
        assert_eq!(world.setting("agent.model", ""), "first", "{mode}");
        assert_eq!(world.setting("mail.on", ""), "on", "{mode}");
        world.sync(&store).unwrap();
        assert_eq!(world.setting("agent.model", ""), "tail");
        assert_eq!(world.seen(), 4);
    }
}

#[test]
fn an_escalation_never_reports_success_if_the_writer_stopped() {
    let runtime = || tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let rt = runtime();
    let (hub, bots, rec) = rt.block_on(start("mail-writer", ""));
    rt.block_on(hub.commit_many(&[
        json!({"$":"SettingSet","key":"mail.on","value":"on","at":1}),
        json!({"$":"BotSet","id":"b","name":"Sam","thread":"front","at":1}),
        json!({"$":"RunSet","thread":"run","bot":"b","conv":"c","mail":"m","at":2}),
    ])).unwrap();
    let args = json!({"to":"bot","text":"review"});
    assert!(rt.block_on(bots.mail_tool("run", "escalate", &args)).0);
    let delivered = rec.got.lock().unwrap().len();
    assert_eq!(delivered, 1);
    drop(rt); // The writer's receiver is now closed. Reads still see the same live run.
    let (ok, reply) = runtime().block_on(bots.mail_tool("run", "escalate", &args));
    assert!(!ok && reply["error"].as_str().unwrap().contains("commit"));
    assert_eq!(rec.got.lock().unwrap().len(), delivered);
}

#[test]
fn run_enqueue_skips_duplicate_queue_write_and_starts_when_ready() {
    use super::mail::{route::{Ctx, Facts, RouteOut}, Body, Conv, Hdr};
    let mut w = super::world::World::default();
    let conv = "system:ub";
    w.apply("BotSet", &json!({"id":"ub","name":"Ub","thread":"t-ub","look":0,"persona":"","at":1}));
    w.apply("UberSet", &json!({"bot":"ub","uid":"u1","at":2}));
    w.apply("ConvSet", &json!({"id":conv,"subject":"System","kind":"system","parts":"person\nbot:ub","project":"","tags":"","at":3}));
    w.apply("MailPosted", &json!({"id":"m1","conv":conv,"from":"person","to":"bot:ub","kind":"mail","ref":"","want":"act","head":"hi","size":2,"at":4}));
    w.apply("SettingSet", &json!({"key":Ctx::queue_key("ub", conv),"value":r#"["m1"]"#,"at":5}));
    w.apply("SettingSet", &json!({"key":Ctx::hold_key("ub", conv),"value":"held","at":5}));
    let f = Facts::default();
    let body = Body {
        conv: Conv { id: conv.into(), subject: "System".into(), parts: vec!["person".into(), "bot:ub".into()], ..Default::default() },
        mail: Hdr { id: "m1".into(), conv: conv.into(), from: "person".into(), to: "bot:ub".into(), kind: "mail".into(), want: "act".into(), head: "hi".into(), size: 2, at: 4, ..Default::default() },
        text: "hi".into(),
    };
    // Already queued + held => 0 SettingSet commits and 0 outs
    let st = Ctx::new(&w, &f, 100, 1).route(&body);
    assert!(st.cs.is_empty(), "already-queued held mail must emit 0 events, got: {:?}", st.cs);
    assert!(st.outs.is_empty(), "held mail must emit 0 outs, got: {:?}", st.outs);

    // New id while held => appends once to triage.queue
    let body2 = Body {
        mail: Hdr { id: "m2".into(), ..body.mail.clone() },
        ..body.clone()
    };
    let st2 = Ctx::new(&w, &f, 101, 2).route(&body2);
    assert_eq!(st2.cs.len(), 1);
    assert_eq!(st2.cs[0]["key"], Ctx::queue_key("ub", conv));
    assert_eq!(st2.cs[0]["value"], r#"["m1","m2"]"#);
    assert!(st2.outs.is_empty());

    // Hold cleared while m1 is already queued => queue_start dequeues m1 and spawns a run
    w.apply("SettingSet", &json!({"key":Ctx::hold_key("ub", conv),"value":"","at":6}));
    let st3 = Ctx::new(&w, &f, 102, 3).route(&body);
    assert!(st3.cs.iter().any(|e| e["$"] == "SettingSet" && e["key"] == Ctx::queue_key("ub", conv) && e["value"] == "[]"), "queue_start must dequeue m1: {:?}", st3.cs);
    assert!(st3.cs.iter().any(|e| e["$"] == "RunSet" && e["mail"] == "m1"), "queue_start must spawn run for m1: {:?}", st3.cs);
    assert!(st3.outs.iter().any(|o| matches!(o, RouteOut::RunStart { conv: c, .. } if c == conv)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owner_outbox_skips_held_queued_local_tickets_and_routes_on_unhold() {
    use std::sync::atomic::Ordering::Relaxed;
    let (hub, bots, _r) = start("owner-outbox-noop", "").await;
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await;
    assert_eq!(r["ok"], true);
    until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().any(|e| e["$"] == "WorktreeSet")).await;
    assert!(bots.uber_init_now(now_s()).await > 0);
    let ub = bots.world_read().await.uber_bot();
    let conv = format!("system:{ub}");
    // Hold the conversation before filing 8 inbound mails for the uberbot.
    hub.commit(&json!({"$":"SettingSet","key":super::mail::route::Ctx::hold_key(&ub, &conv),"value":"held","at":now_s()})).await.unwrap();
    for i in 0..8 {
        let res = rpc(&hub, "mail.send", json!({"to":format!("bot:{ub}"),"conv":conv,"text":format!("held ticket {i}")})).await;
        assert_eq!(res["ok"], true, "{res}");
    }
    bots.idle().await;
    // All 8 tickets should be pending and queued in triage.queue.[ub, conv].
    assert_eq!(bots.owner_records().await.len(), 8);
    let q: Vec<String> = serde_json::from_str(&bots.world_read().await.setting(&super::mail::route::Ctx::queue_key(&ub, &conv), "[]")).unwrap_or_default();
    assert_eq!(q.len(), 8, "all 8 held tickets should be queued");

    // Repeated owner_outbox walks must produce 0 commits and only 1 world_read per walk.
    let store_before = hub.store.len();
    let acq_before = bots.world_acquires.load(Relaxed);
    let iters = 20u32;
    let t0 = std::time::Instant::now();
    for _ in 0..iters {
        bots.owner_outbox().await;
    }
    bots.idle().await;
    let elapsed = t0.elapsed();
    let store_after = hub.store.len();
    let acq_after = bots.world_acquires.load(Relaxed);
    eprintln!(
        "OWNER_OUTBOX_BENCH ({iters} walks, 8 held queued tickets): total={:.2}ms ({:.2}ms/walk) | commits={} | world_acquires={}",
        elapsed.as_secs_f64() * 1000.0,
        elapsed.as_secs_f64() * 1000.0 / iters as f64,
        store_after - store_before,
        acq_after - acq_before,
    );
    assert_eq!(store_after, store_before, "held/queued owner_outbox walks must commit 0 events");
    assert_eq!(acq_after - acq_before, iters as usize, "each no-op owner_outbox walk must acquire bots.world only once");

    // Clearing the hold must let owner_outbox immediately route and start a run.
    hub.commit(&json!({"$":"SettingSet","key":super::mail::route::Ctx::hold_key(&ub, &conv),"value":"","at":now_s()})).await.unwrap();
    bots.owner_outbox().await;
    bots.idle().await;
    until(&hub, |l| l.iter().any(|e| e["$"] == "RunSet" && e["conv"] == conv.as_str())).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owner_legacy_reads_hub_store_emits_zero_commits_when_pending_restores_cleared_and_heals_zombie() {
    let (hub, bots, _r) = start("owner-legacy-fix", "").await;
    let r = rpc(&hub, "bots.create", json!({"name":"bub","uber":true})).await;
    assert_eq!(r["ok"], true);
    until(&hub, |l| l.iter().any(|e| e["$"] == "UberSet") && l.iter().any(|e| e["$"] == "WorktreeSet")).await;
    assert!(bots.uber_init_now(now_s()).await > 0);
    let ub = bots.world_read().await.uber_bot();
    let conv = format!("system:{ub}");

    // Hold the conversation and file 5 inbound mails so they sit in triage.queue.* with valid owner.mail.* tickets.
    hub.commit(&json!({"$":"SettingSet","key":super::mail::route::Ctx::hold_key(&ub, &conv),"value":"held","at":now_s()})).await.unwrap();
    for i in 0..5 {
        let res = rpc(&hub, "mail.send", json!({"to":format!("bot:{ub}"),"conv":conv,"text":format!("queued {i}")})).await;
        assert_eq!(res["ok"], true, "{res}");
    }
    bots.idle().await;
    assert_eq!(bots.owner_records().await.len(), 5);

    // 1. All 5 tickets are already pending in Hub/Store (even though World::kept() excludes owner.mail.pending.* / owner.mail.local.*):
    //    owner_legacy() MUST emit 0 commits!
    let len0 = hub.store.len();
    bots.owner_legacy().await;
    bots.idle().await;
    assert_eq!(hub.store.len(), len0, "owner_legacy() must emit 0 commits when queued items already have pending tickets");

    // 2. Clear one pending ticket (simulating a stop that cleared pending without removing from triage.queue.*):
    //    owner_legacy() must restore ONLY that valid ticket from owner.mail.local.* in Hub/Store and never emit owner:["","",""].
    let recs = bots.owner_records().await;
    let target_key = mail::owner::key(&recs[0]);
    let target_id = recs[0]["id"].as_str().unwrap().to_string();
    hub.commit(&json!({"$":"SettingSet","key":mail::owner::pending_key(&target_key),"value":"","at":now_s()})).await.unwrap();
    bots.idle().await;
    assert_eq!(bots.owner_records().await.len(), 4);

    let len1 = hub.store.len();
    bots.owner_legacy().await;
    bots.idle().await;
    assert_eq!(hub.store.len() - len1, 3, "owner_legacy() should restore exactly 1 ticket (3 SettingSet events)");
    assert_eq!(bots.owner_records().await.len(), 5, "cleared pending ticket must be restored");
    let restored: Value = serde_json::from_str(&hub.setting(&mail::owner::pending_key(&target_key)).await.unwrap()).unwrap();
    assert_eq!(restored["id"].as_str(), Some(target_id.as_str()));
    assert!(hub.setting(&mail::owner::map_key("")).await.unwrap_or_default().is_empty(), "must never emit owner.mail.id.");

    // Second owner_legacy() call must again emit 0 commits.
    let len2 = hub.store.len();
    bots.owner_legacy().await;
    assert_eq!(hub.store.len(), len2, "second owner_legacy() must emit 0 commits");

    // 3. Pre-existing zombie keys from earlier hubs must be self-healed once, then 0 commits thereafter.
    let zombie = r#"owner:["","",""]"#;
    hub.commit_many(&[
        json!({"$":"SettingSet","key":mail::owner::pending_key(zombie),"value":"{\"uid\":null}","at":now_s()}),
        json!({"$":"SettingSet","key":mail::owner::map_key(""),"value":zombie,"at":now_s()}),
    ]).await.unwrap();
    bots.idle().await;

    let len3 = hub.store.len();
    bots.owner_legacy().await;
    bots.idle().await;
    assert_eq!(hub.store.len() - len3, 2, "owner_legacy() should self-heal both zombie keys once");
    assert_eq!(hub.setting(&mail::owner::pending_key(zombie)).await.unwrap_or_default(), "");
    assert_eq!(hub.setting(&mail::owner::map_key("")).await.unwrap_or_default(), "");

    let len4 = hub.store.len();
    bots.owner_legacy().await;
    assert_eq!(hub.store.len(), len4, "post-heal owner_legacy() must emit 0 commits");

    // 4. Defensive guard in register(): invalid/null ticket produces 0 events.
    assert!(mail::owner::register(&mail::owner::attempt(&Value::Null, "", 1, "s"), now_s()).is_empty());
}

pub(crate) async fn start_recording(hub: Arc<Hub>) -> Arc<Bots> {
    Bots::start_with(hub, Arc::new(Arc::new(Rec::default()))).await
}
/// Members that are not woken while `shut`: (thread, the message's id) of each that was.
#[derive(Default)] pub(crate) struct Shut { pub(crate) shut: std::sync::atomic::AtomicBool, pub(crate) heard: StdMutex<Vec<(String, String)>> }
impl Shut {
    async fn hear(&self, th: &str, id: &str) -> Result<(), String> {
        while self.shut.load(std::sync::atomic::Ordering::SeqCst) { tokio::time::sleep(std::time::Duration::from_millis(5)).await }
        self.heard.lock().unwrap().push((th.into(), id.into())); Ok(())
    }
}
impl Inbox for Arc<Shut> {
    fn deliver<'a>(&'a self, th: &'a str, id: &'a str, _: &'a str, _: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(self.hear(th, id)) }
    // a swarm's member threads hear a post this way, those the inbox knows
    fn ride<'a>(&'a self, th: &'a str, id: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(self.hear(th, id)) }
    fn info<'a>(&'a self, _: &'a str) -> Fut<'a, Option<crate::bots::swarm::ThreadInfo>> { Box::pin(async { Some(Default::default()) }) }
    fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    fn stop<'a>(&'a self, _: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
}
pub(crate) async fn start_shut(hub: Arc<Hub>) -> (Arc<Bots>, Arc<Shut>) {
    let door = Arc::new(Shut::default()); door.shut.store(true, std::sync::atomic::Ordering::SeqCst);
    (Bots::start_with(hub, Arc::new(door.clone())).await, door)
}

/// A bot that takes a routine's message only when it is let go.
#[derive(Default)] struct SlowInbox { asked: tokio::sync::Notify, go: tokio::sync::Notify, got: StdMutex<Vec<String>> }
impl Inbox for Arc<SlowInbox> {
    fn deliver<'a>(&'a self, _: &'a str, _: &'a str, text: &'a str, _: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(async move { self.asked.notify_one(); self.go.notified().await; self.got.lock().unwrap().push(text.into()); Ok(()) }) }
    fn stop<'a>(&'a self, _: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
}
#[tokio::test]
async fn focus_does_not_combine_old_permission_and_new_activity() {
    let (h, bots, _) = start("focus-switch", "").await;
    let now = 1700000000;
    h.commit(&json!({"$":"SettingSet","key":"focus.enabled","value":"on","at":now})).await.unwrap();
    let busy = bots.world().await;
    assert!(busy.holder_me());
    assert_eq!(busy.setting("focus.enabled", ""), "on");
    let tick = bots.focus_tick(now);
    tokio::pin!(tick);
    tokio::select! { biased; _ = &mut tick => panic!("expected the reader to wait"), _ = std::future::ready(()) => {} }
    // Queue a writer just behind the tick's first read and ahead of its second.
    drop(busy);
    let writer = bots.world();
    tokio::pin!(writer);
    tokio::select! { biased; _ = &mut writer => panic!("reader first"), _ = std::future::ready(()) => {} }
    tokio::select! { biased; _ = &mut tick => panic!("expected the second read to wait"), _ = std::future::ready(()) => {} }
    let mut w = writer.await;
    w.settings.insert("focus.enabled".into(), "off".into());
    w.focus.apply_event(&json!({"$":"MessagePosted","role":"user","text":"Hello","at":now}));
    drop(w);
    tick.await;
    assert!(!log(&h.hub).iter().any(|e| e["$"] == "FocusBriefLogged"));

    bots.world().await.settings.insert("focus.enabled".into(), "on".into());
    bots.focus_tick(now).await;
    assert_eq!(log(&h.hub).iter().filter(|e| e["$"] == "FocusBriefLogged").count(), 1);
}

/// While a routine's message waits for its bot, rooms and other bots go on; a second Run meanwhile sends nothing more, and routines due together are still delivered in order.
#[tokio::test] async fn a_routine_whose_bot_is_slow_holds_up_no_room() {
    const LONG: std::time::Duration = std::time::Duration::from_secs(20);
    let home = crate::plat::tmp::dir("bots-slow-routine"); std::fs::write(home.join("events.jsonl"), "").unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let slow = Arc::new(SlowInbox::default()); let bots = Bots::start_with(hub.clone(), Arc::new(slow.clone())).await; let ada = bot(&hub, "ada").await; let past = 1_000_000u64;
    for r in ["r1", "r2"] { for e in [json!({"$":"RoutineSet","id":r,"bot":ada,"name":r,"cron":"","prompt":"go","on":true,"at":past}), json!({"$":"RoutinePlan","id":r,"once":past + 10,"tz":"person","kind":"","at":past})] { hub.commit(&e).await.unwrap(); } }
    let room = |n: &'static str| { let hub = hub.clone(); async move { tokio::time::timeout(LONG, rpc(&hub, "bots.room", json!({"name":n,"bots":[]}))).await.expect("a room does not wait for the bot") } };
    let tick = { let b = bots.clone(); tokio::spawn(async move { b.tick_at(past + 20).await }) };
    for n in ["one", "two"] { slow.asked.notified().await; room(n).await; slow.go.notify_one(); }
    assert_eq!(tick.await.unwrap(), 2); assert_eq!(*slow.got.lock().unwrap(), ["[routine: r1]\ngo", "[routine: r2]\ngo"]);
    hub.commit(&json!({"$":"RoutineSet","id":"r3","bot":ada,"name":"r3","cron":"30 9 * * *","prompt":"go","on":true,"at":past})).await.unwrap();
    let run = || { let hub = hub.clone(); tokio::spawn(async move { rpc(&hub, "bots.routine_run", json!({"routine":"r3"})).await }) };
    let first = run(); slow.asked.notified().await; room("three").await;
    let again = tokio::time::timeout(LONG, run()).await.expect("the second Run is answered").unwrap(); assert_eq!(again["ok"], true, "{again}"); assert!(!first.is_finished());
    slow.go.notify_one(); assert_eq!(first.await.unwrap()["ok"], true); assert_eq!(slow.got.lock().unwrap().len(), 3, "run once");
}

#[tokio::test]
async fn room_page_retries_missing_lines_even_when_older_posts_fill_the_page() {
    let (hub, bots, _r) = start("room-page-retry", "").await;
    for kind in ["room", "swarm"] {
        let mut events = vec![json!({"$":"RoomSet","id":kind,"name":kind,"kind":kind,"state":"stopped","members":"","at":1})];
        for i in 0..201 {
            events.push(json!({"$":"RoomPosted","id":format!("{kind}-{i}"),"room":kind,"from":"you","text":"hi","at":2}));
        }
        hub.commit_many(&events).await.unwrap();
        let lines = bots.world_read().await.room_lines[kind].clone();
        for count in [2, 201] {
            let mut broken = lines[..count].to_vec();
            broken[1] = 1_000_000; // indexed, but unreadable
            bots.world().await.room_lines.insert(kind.into(), broken);
            let page = || async { super::api::room_page_deferred(&hub, kind, 10).await.unwrap().1.unwrap() };
            let first = page().await;
            assert_eq!(first.posts.as_array().unwrap().len(), count - 1);
            assert_ne!(first.id, page().await.id, "retry a partial or backfilled page");
            bots.world().await.room_lines.insert(kind.into(), lines[..count].to_vec());
            let good = page().await;
            assert_eq!(good.posts.as_array().unwrap().len(), count.min(200));
            assert_eq!(good.id, page().await.id, "complete page should be shared");
        }
    }
}

#[tokio::test]
async fn room_page_rechecks_files_but_shares_plain_text() {
    let (hub, _bots, _r) = start("room-page-links", "").await;
    let dir = crate::plat::tmp::dir("room-report");
    let file = dir.join("report.md");
    hub.commit(&json!({"$":"ProjectCreated","id":"p","title":"Lab","root":dir.to_path_buf(),"at":1})).await.unwrap();
    for (id, text) in [("relative", "[report](report.md)"), ("absolute", "/work/report.md"), ("plain", "ordinary words")] {
        hub.commit_many(&[
            json!({"$":"RoomSet","id":id,"name":id,"project":"p","members":"","kind":"swarm","state":"stopped","at":1}),
            json!({"$":"RoomPosted","id":format!("{id}-1"),"room":id,"from":"you","text":text,"at":2}),
        ]).await.unwrap();
        let page = |now| super::api::room_page_deferred(&hub, id, now);
        let first = page(10).await.unwrap().1.unwrap();
        assert_eq!(first.id, page(19).await.unwrap().1.unwrap().id);
        std::fs::write(&file, "ready").unwrap();
        let second = page(20).await.unwrap().1.unwrap();
        assert_eq!(first.id == second.id, id == "plain");
        std::fs::remove_file(&file).unwrap();
        let third = page(30).await.unwrap().1.unwrap();
        if id == "relative" {
            let linked = |v: &Value| v[0]["blocks"][0]["kids"][0]["href"] == "report.md";
            assert!(!linked(&first.posts));
            assert!(linked(&second.posts));
            assert!(!linked(&third.posts));
        }
    }
}

#[tokio::test]
async fn h47_removed_remote() {
    struct Machine(StdMutex<String>);
    impl mail::owner::OwnerLink for Machine {
        fn post<'a>(&'a self, _: &'a str, _: String) -> Fut<'a, Option<(u16, String)>> { Box::pin(async { None }) }
        fn machines(&self) -> Vec<(String, String, String)> { vec![("L1".into(), self.0.lock().unwrap().clone(), String::new())] }
    }
    let (hub, bots, _) = start("former-member", "").await;
    let machine = Arc::new(Machine(StdMutex::new("Laptop".into())));
    bots.set_owner_link(machine.clone());
    hub.commit_many(&[
        json!({"$":"RoomSet","id":"r","name":"Lab","members":"thread:a\nthread:b\nthread:L1~c","kind":"swarm","project":"p","state":"","goal":"test","at":7}),
        json!({"$":"RoomPosted","room":"r","id":"old","thread":"L1~c","from":"Kit","text":"hello","hop":0,"at":8}),
    ]).await.unwrap();
    let (ok, reply) = bots.swarm_control("", &json!({"room":"r","action":"remove","thread":"L1~c"})).await;
    assert!(ok, "{reply}");
    let (before, old) = room_page_deferred(&hub, "r", 10).await.unwrap();
    let old = old.unwrap();
    assert_eq!(old.posts[0]["label"], "Kit@Laptop");
    *machine.0.lock().unwrap() = "Studio".into();
    let (after, new) = room_page_deferred(&hub, "r", 10).await.unwrap();
    let new = new.unwrap();
    // A different limit gives a cold render of the same two posts.
    let snap = { let w = bots.world_read().await; Bots::board_snap(&w, "r").unwrap() };
    let fresh = bots.board_from_mode("r", snap, "", 201, crate::bots::swarm::BoardMode::RoomPage { now: 10 }).await;
    assert_eq!(fresh["posts"][0]["label"], "Kit@Studio");
    assert_eq!(*new.posts, fresh["posts"]);
    assert_ne!(new.id, old.id);
    let shown = |bot: Value| json!({"shown":{"bot":bot}});
    let ctx = crate::delta::SnapDiffCtx { old_room_posts: Some(&old), new_room_posts: Some(&new), ..Default::default() };
    let ops = crate::delta::diff_with_snaps(&shown(before.clone()), &shown(after.clone()), &ctx).unwrap();
    let client = shown(old.hydrate_bot_clone(before.as_object().unwrap()));
    assert_eq!(crate::delta::apply(&ops, &client), shown(new.hydrate_bot_clone(after.as_object().unwrap())));
}

#[tokio::test]
async fn r96_changed_plan_starts_at_edit_but_wording_keeps_the_pending_run() {
    let (hub, bots, _) = start("routine-anchor", "").await;
    let ada = bot(&hub, "ada").await;
    let thread = bots.world().await.bot(&ada).unwrap().thread.clone();
    let now = now_s();
    for id in ["direct","tool","word","zone","enable"] {
        for e in [
            json!({"$":"RoutineSet","id":id,"bot":ada,"cron":"0 * * * *","on":id!="enable","at":now-86400}),
            json!({"$":"RoutinePlan","id":id,"once":0,"tz":"UTC","at":now-86400}),
        ] { hub.commit(&e).await.unwrap(); }
        let p = json!({"bot":ada,"id":id,"routine":id,"prompt":"edited","on":true,
            "schedule":if matches!(id,"direct"|"tool") {"every 1m"} else {"hourly"},
            "tz":if id=="zone" {"Etc/UTC"} else {"UTC"}});
        if id == "tool" { assert!(bots.tool_call_at(&thread, "routine_set", &p, now).await.0); }
        else { assert_eq!(rpc(&hub,"bots.routine",p).await["ok"],true); }
    }
    let mut replica = world::World::default();
    for e in log(&hub).iter().filter(|e| matches!(e["$"].as_str(),Some("RoutinePlan"|"RoutineSet"))) {
        replica.apply_line(&crate::net::far::change("link",e,&|_,s|s.into()).unwrap().to_string());
    }
    let w = bots.world().await;
    for (state, prefix) in [(&*w, ""), (&replica, "link~")] {
        let z = clock::Zones { settings: &state.settings };
        for id in ["direct","tool","word","zone","enable"] {
            let plan = sched_text::plan_of(&state.routines[&format!("{prefix}{id}")]);
            assert_eq!(plan.due(&z,now,0,true),id=="word","{prefix}{id}");
            assert!(plan.due(&z,now+86400,0,true));
        }
    }
}

#[tokio::test]
async fn r96_zone_distinguishes_a_typo_from_a_cold_rule() {
    let (hub,bots,_) = start("routine-zone", "").await;
    let ada = bot(&hub, "ada").await;
    let thread = bots.world().await.bot(&ada).unwrap().thread.clone();
    let bad = "America/New_Yrok";
    let p = json!({"bot":ada,"schedule":"hourly","prompt":"go","tz":bad});
    let reply = rpc(&hub,"bots.routine",p.clone()).await;
    assert!(reply["error"].as_str().is_some_and(|e| e.contains(bad)));
    let reply = bots.tool_call(&thread,"routine_set",&p).await;
    assert!(!reply.0 && reply.1.to_string().contains(bad));
    assert_eq!(rpc(&hub,"bots.routine",json!({"bot":ada,"schedule":"hourly","tz":"Asia/Tokyo"})).await["ok"],true);
    for e in [json!({"$":"RoutineSet","id":"bad","bot":ada,"on":true,"cron":"0 * * * *","at":1}),
        json!({"$":"RoutinePlan","id":"bad","tz":bad,"at":1})] { hub.commit(&e).await.unwrap(); }
    let w = bots.world().await;
    let z = clock::Zones { settings:&w.settings };
    assert!(z.rule("Asia/Tokyo").is_some());
    assert!(sched_text::row(&z,&w.routines["bad"],now_s()).when.contains(bad));
}

#[tokio::test]
async fn r96_sleeping_ticker_notices_a_new_appointment() {
    let (hub,bots,_) = start("routine-clock", "").await;
    let ada = bot(&hub, "ada").await;
    bots.start_ticker();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let now = now_s();
    let events = [json!({"$":"RoutineSet","id":"early","bot":ada,"on":true,"at":now,"prompt":"soon"}),
        json!({"$":"RoutinePlan","id":"early","once":now+2,"tz":"UTC","kind":"remind","at":now})];
    hub.commit_many(&events).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5),
        until(&hub, |l| l.iter().any(|e| e["$"]=="Reminded" && e["id"]=="early"))).await.unwrap();
    assert_eq!(log(&hub).iter().filter(|e| e["$"]=="RoutineFired" && e["id"]=="early").count(),1);
}

#[tokio::test]
async fn r96_only_a_local_press_repeats_a_done_task_once() {
    let (hub, bots, rec) = start("again-once", "").await;
    let ada = bot(&hub, "ada").await;
    hub.commit_many(&[
        json!({"$":"RoutineSet","id":"one","bot":ada,"name":"once","cron":"","prompt":"task","on":true,"at":10}),
        json!({"$":"RoutinePlan","id":"one","once":20,"at":10}),
    ]).await.unwrap();
    assert_eq!(bots.tick_at(21).await, 1);
    let p = json!({"routine":"one","last":21});
    assert_ne!(rpc(&hub, "bots.routine_run", p.clone()).await["ok"], true);
    let page = super::api::page(&hub, &ada, "routines", 100).await.unwrap();
    assert_eq!(page["routines"][0]["again"], "21:one");
    let m = "bots.routine_again";
    assert!(!crate::net::far::may(m));
    let mut internal = caller(); internal.client = 0;
    assert_ne!(hub.rpc_for(m).unwrap().call(&hub,&internal,&json!(1),m,&p).await[0]["ok"],true);
    let _ = tokio::join!(rpc(&hub,m,p.clone()),rpc(&hub,m,p));
    assert_eq!(rec.got.lock().unwrap().len(), 2);
    assert_eq!(bots.tick_at(now_s()+86400).await, 0);
    let page = super::api::page(&hub, &ada, "routines", now_s()).await.unwrap();
    let row = &page["routines"][0];
    assert_eq!(row["done"], true);
    assert_eq!(row["ran"], "ran just now");
    assert_eq!(row["next"], "");
    assert_ne!(row["again"], "21:one");
}

#[tokio::test]
async fn wake_soon_runs_the_routine_and_ends_the_snooze_on_one_clock_sample() {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::{Duration, Instant};
    for (jump, minute_races) in [(8 * 3600, false), (120, false), (8 * 3600, true)] {
        let (hub, bots, _) = start("wake-soon", "").await;
        let ada = bot(&hub, "ada").await;
        let before = 1_800_000_000u64; // exactly on a minute
        let plan = |id: &str| [
            json!({"$":"RoutineSet","id":id,"bot":ada,"on":true,"at":before,"prompt":"soon"}),
            json!({"$":"RoutinePlan","id":id,"once":before+90,"tz":"UTC","kind":"remind","at":before}),
        ];
        hub.commit_many(&plan("first")).await.unwrap();
        hub.commit_many(&[
            json!({"$":"SettingSet","key":"mail.on","value":"on","at":before}),
            json!({"$":"MailMarked","bot":ada,"conv":"c","status":"snoozed","until":before+90,"seen":1,"at":before}),
        ]).await.unwrap();
        let wall = Arc::new(AtomicU64::new(before));
        let (send, mut reads) = tokio::sync::mpsc::unbounded_channel();
        let clock = wall.clone();
        bots.start_ticker_with(move || {
            let now = clock.load(Relaxed);
            let _ = send.send(now);
            now
        });
        // Wait for the initial deadline calculation. The ticker now sleeps for a minute.
        for _ in 0..3 { assert_eq!(reads.recv().await, Some(before)); }
        let mut last = (before * 1000, Instant::now());
        wall.store(before + jump, Relaxed);
        if minute_races {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(60)).await;
            tokio::time::resume();
        }
        let sample = ((before + jump) * 1000, last.1 + Duration::from_millis(500));
        hub.schedule_changed.check_clock(&mut last, sample);
        if minute_races { hub.commit_many(&plan("edit")).await.unwrap(); }
        let count = |l: &[Value]| (
            l.iter().filter(|e| e["$"] == "RoutineFired").count(),
            l.iter().filter(|e| e["$"] == "MailMarked" && e["status"] == "unread").count(),
        );
        let expected = (if minute_races { 2 } else { 1 }, 1);
        tokio::time::timeout(Duration::from_secs(5), until(&hub, |l| count(l) == expected)).await.unwrap();
        let lines = log(&hub);
        for id in if minute_races { vec!["first", "edit"] } else { vec!["first"] } {
            assert_eq!(lines.iter().filter(|e| e["$"] == "RoutineFired" && e["id"] == id).count(), 1);
        }
        assert_eq!(count(&lines), expected);
    }
}
