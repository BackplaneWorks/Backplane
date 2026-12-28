//! The bots of a room are woken together (bots/waking.rs): each hears its posts in the log's order, and none waits for another.
use super::*;
use std::{collections::HashSet, time::{Duration, Instant}};

/// An inbox whose deliveries can be held, take a time that differs from one to the next, and may post into the room themselves
#[derive(Default)] pub(super) struct Door {
    pub(super) held: StdMutex<HashSet<String>>, begun: StdMutex<Vec<(String, String)>>, over: StdMutex<Vec<(String, String)>>, uneven: bool,
    /// the bots that answer the person's post into the room from inside their own waking, and how that went
    answers: StdMutex<HashSet<String>>, answered: StdMutex<Vec<(bool, Duration)>>, bots: std::sync::OnceLock<std::sync::Weak<Bots>>,
}
impl Door {
    pub(super) fn begun(&self) -> usize { self.begun.lock().unwrap().len() }
    pub(super) fn heard(&self, th: &str) -> Vec<String> { self.over.lock().unwrap().iter().filter(|g| g.0 == th).map(|g| g.1.clone()).collect() }
}
impl Inbox for Arc<Door> {
    fn deliver<'a>(&'a self, th: &'a str, _msg: &'a str, text: &'a str, _o: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> {
        Box::pin(async move {
            let said = text.lines().last().unwrap_or("").to_string();
            let n = { let mut b = self.begun.lock().unwrap(); b.push((th.into(), said.clone())); b.len() as u64 };
            if self.uneven { tokio::time::sleep(Duration::from_millis(n * 7 % 23)).await }
            while self.held.lock().unwrap().contains(th) { tokio::time::sleep(Duration::from_millis(5)).await }
            if said == "go" && self.answers.lock().unwrap().contains(th) {
                let (bots, at) = (self.bots.get().and_then(std::sync::Weak::upgrade).unwrap(), Instant::now());
                let (ok, _) = bots.tool_call(th, "room_post", &json!({"room":"r1","text":format!("from {th}")})).await;
                self.answered.lock().unwrap().push((ok, at.elapsed()));
            }
            self.over.lock().unwrap().push((th.into(), said)); Ok(())
        })
    }
    fn stop<'a>(&'a self, _th: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
    fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
}

/// A room `r1` of `n` bots; their threads
pub(super) async fn room(name: &str, n: usize, door: Door) -> (crate::hub::TestHub, Arc<Bots>, Arc<Door>, Vec<String>) {
    let mut log = String::new(); let mut members = vec![];
    for i in 0..n {
        log += &format!("{}\n", json!({"$":"ThreadCreated","id":format!("t{i}"),"project":"","title":format!("bot{i}"),"provider":"claude","model":"m","runtime":"full","interaction":"default","branch":"","worktree":"/w","at":1}));
        log += &format!("{}\n", json!({"$":"BotSet","id":format!("b{i}"),"name":format!("bot{i}"),"thread":format!("t{i}"),"persona":"","space":"","look":1,"at":1}));
        members.push(format!("b{i}"));
    }
    log += &format!("{}\n", json!({"$":"RoomSet","id":"r1","name":"lab","members":members.join("\n"),"at":1}));
    let (hub, bots, door) = open(name, &log, door).await;
    (hub, bots, door, (0..n).map(|i| format!("t{i}")).collect())
}
/// A hub on this log
pub(super) async fn open(name: &str, log: &str, door: Door) -> (crate::hub::TestHub, Arc<Bots>, Arc<Door>) {
    let home = crate::plat::tmp::dir(&format!("waking-{name}"));
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let door = Arc::new(door);
    let bots = Bots::start_with(hub.clone(), Arc::new(door.clone())).await;
    let _ = door.bots.set(Arc::downgrade(&bots));
    (crate::hub::TestHub { hub, _tmp: home }, bots, door)
}
pub(super) fn post(hub: &Arc<Hub>, id: &str) -> tokio::task::JoinHandle<Value> {
    let (hub, id) = (hub.clone(), id.to_string());
    tokio::spawn(async move { rpc(&hub, "bots.post", json!({"room":"r1","text":id,"msg":id})).await })
}
pub(super) fn posted(l: &[Value]) -> Vec<String> { l.iter().filter(|e| e["$"] == "RoomPosted").map(|e| e["text"].as_str().unwrap().to_string()).collect() }

#[tokio::test(flavor = "multi_thread")] async fn every_bot_hears_quick_posts_in_the_order_of_the_log() {
    // two clients post at once, and a later waking is often the shorter one
    let (hub, _b, door, ths) = room("order", 12, Door { uneven: true, ..Default::default() }).await;
    let all: Vec<_> = (0..5).flat_map(|i| [post(&hub, &format!("x{i}")), post(&hub, &format!("y{i}"))]).collect();
    for p in all { assert_eq!(p.await.unwrap()["ok"], true) }
    until(&hub, |_| ths.iter().all(|t| door.heard(t).len() == 10)).await;
    let want = posted(&log(&hub)); assert_eq!(want.len(), 10);
    for t in &ths { assert_eq!(door.heard(t), want, "{t}") }
    assert_eq!(log(&hub).iter().filter(|e| e["$"] == "BotWoke").count(), 120);
}

#[tokio::test(flavor = "multi_thread")] async fn a_bot_that_hangs_keeps_back_only_itself() {
    let (hub, _b, door, ths) = room("hang", 10, Door::default()).await;
    door.held.lock().unwrap().insert("t3".into());
    let one = post(&hub, "one"); until(&hub, |l| posted(l) == ["one"]).await;
    let two = post(&hub, "two"); // is logged and heard while the first one's waking still hangs
    until(&hub, |l| posted(l) == ["one", "two"] && ths.iter().filter(|t| *t != "t3").all(|t| door.heard(t) == ["one", "two"])).await;
    assert!(door.heard("t3").is_empty());
    door.held.lock().unwrap().clear();
    until(&hub, |_| door.heard("t3").len() == 2).await;
    assert_eq!(door.heard("t3"), ["one", "two"]);
    assert_eq!((&one.await.unwrap()["ok"], &two.await.unwrap()["ok"]), (&json!(true), &json!(true)));
}

#[tokio::test(flavor = "multi_thread")] async fn eight_are_woken_at_a_time() {
    let most = crate::bots::waking::PLACES;
    let (hub, _b, door, ths) = room("eight", most + 4, Door::default()).await;
    door.held.lock().unwrap().extend(ths.iter().cloned());
    let at = Instant::now(); let p = post(&hub, "one");
    until(&hub, |_| door.begun() >= most).await; tokio::time::sleep(Duration::from_millis(200)).await;
    let n = door.begun();
    // (a held one gives its place back after ten seconds: on a computer that slow there is nothing to see)
    if at.elapsed() < Duration::from_secs(9) { assert_eq!(n, most) }
    door.held.lock().unwrap().clear();
    assert_eq!(p.await.unwrap()["ok"], true);
    until(&hub, |_| ths.iter().all(|t| door.heard(t) == ["one"])).await;
}

#[tokio::test(flavor = "multi_thread")] async fn held_bots_do_not_keep_the_places() {
    // as many hang as there are places: the rest is woken all the same, and the sender has its answer
    let most = crate::bots::waking::PLACES;
    let (hub, _b, door, ths) = room("places", most + 2, Door::default()).await;
    door.held.lock().unwrap().extend(ths[..most].iter().cloned());
    assert_eq!(post(&hub, "one").await.unwrap()["ok"], true);
    until(&hub, |_| ths[most..].iter().all(|t| door.heard(t) == ["one"])).await;
    assert!(ths[..most].iter().all(|t| door.heard(t).is_empty()));
    door.held.lock().unwrap().clear();
    until(&hub, |_| ths.iter().all(|t| door.heard(t) == ["one"])).await;
}

#[tokio::test(flavor = "multi_thread")] async fn bots_that_post_while_they_are_woken_do_not_wait_for_each_other() {
    // each one's post waits, at the other bot, for the waking it is sent from
    let (hub, _b, door, ths) = room("inside", 2, Door::default()).await;
    door.answers.lock().unwrap().extend(ths.iter().cloned());
    assert_eq!(post(&hub, "go").await.unwrap()["ok"], true);
    until(&hub, |_| ths.iter().all(|t| door.heard(t).len() == 2)).await;
    assert_eq!((door.heard("t0"), door.heard("t1")), (vec!["go".to_string(), "from t1".into()], vec!["go".to_string(), "from t0".into()]));
    let answered = door.answered.lock().unwrap().clone();
    assert!(answered.len() == 2 && answered.iter().all(|(ok, took)| *ok && *took < Duration::from_secs(9)), "{answered:?}");
}
