//! A hub that ends in the middle of a room's waking (bots/missed.rs): its next start wakes the bots that had not heard the post, and no other.
use super::{waking::{open, post, posted, room, Door}, *};
use std::time::Duration;

/// The log of a hub that ended while three bots were woken for two posts: only the first bot has the first post's message
async fn cut(name: &str) -> Vec<Value> {
    let (hub, _b, door, ths) = room(name, 3, Door::default()).await;
    door.held.lock().unwrap().extend(ths);
    let _one = post(&hub, "one"); until(&hub, |l| posted(l) == ["one"]).await;
    let _two = post(&hub, "two"); until(&hub, |l| posted(l) == ["one", "two"] && l.iter().filter(|e| e["$"] == "BotWoke").count() == 3).await;
    let mut l = log(&hub);
    let first = l.iter().find(|e| e["$"] == "RoomPosted").unwrap().clone();
    assert_eq!(first["wakes"].as_array().unwrap().iter().map(|w| w[0].as_str().unwrap()).collect::<Vec<_>>(), ["b0", "b1", "b2"]);
    l.push(json!({"$":"MessagePosted","thread":"t0","msg":first["wakes"][0][1],"role":"user","text":"[message from you in #lab]\none","at":first["at"]}));
    door.held.lock().unwrap().clear();
    l
}
fn lines(l: &[Value]) -> String { l.iter().map(|e| format!("{e}\n")).collect() }
/// Every record's time, moved into the past
fn ago(l: &mut [Value], s: u64) { for e in l { if let Some(at) = e["at"].as_u64().filter(|at| *at > 1_000_000) { e["at"] = json!(at - s) } } }
/// Who hears what when a hub starts on this log
async fn next(name: &str, l: &[Value]) -> [Vec<String>; 3] {
    let (hub, bots, door) = open(name, &lines(l), Door::default()).await;
    let due: usize = bots.missed_count(); bots.wake_missed();
    until(&hub, |_| door.begun() >= due && (0..3).map(|i| door.heard(&format!("t{i}")).len()).sum::<usize>() >= due).await;
    tokio::time::sleep(Duration::from_millis(50)).await; // (nothing more is due)
    [door.heard("t0"), door.heard("t1"), door.heard("t2")]
}
const NOBODY: [Vec<String>; 3] = [vec![], vec![], vec![]];

#[tokio::test(flavor = "multi_thread")] async fn the_next_start_wakes_who_had_not_heard_in_the_log_s_order() {
    let l = cut("cut").await;
    let two = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(next("cut-next", &l).await, [two(&["two"]), two(&["one", "two"]), two(&["one", "two"])]);
}

#[tokio::test(flavor = "multi_thread")] async fn a_post_made_after_the_start_is_heard_after_the_missed_ones() {
    let l = cut("then").await;
    let (hub, bots, door) = open("then-next", &lines(&l), Door::default()).await;
    let p = post(&hub, "three"); until(&hub, |l| posted(l).len() == 3).await; // before the missed ones are sent
    bots.wake_missed(); assert_eq!(p.await.unwrap()["ok"], true);
    until(&hub, |_| ["t0", "t1", "t2"].iter().all(|t| door.heard(t).last().is_some_and(|x| x == "three"))).await;
    assert_eq!((door.heard("t0"), door.heard("t1")), (vec!["two".to_string(), "three".into()], vec!["one".to_string(), "two".into(), "three".into()]));
}

#[tokio::test(flavor = "multi_thread")] async fn an_old_post_a_long_time_away_and_what_is_gone_wake_nobody() {
    let l = cut("limits").await;
    let mut away = l.clone(); ago(&mut away, 3700); // the start's own records, written now, do not make the hub look less long away
    assert_eq!(next("away", &away).await, NOBODY, "more than an hour away");
    let mut old = l.clone(); ago(&mut old, 700); old.push(json!({"$":"SettingSet","key":"x","value":"y","at":now_s()}));
    assert_eq!(next("old", &old).await, NOBODY, "more than ten minutes before the end");
    let mut gone = l.clone(); for id in ["one", "two"] { gone.push(json!({"$":"RoomPostDeleted","room":"r1","id":id,"at":now_s()})) }
    assert_eq!(next("gone", &gone).await, NOBODY, "the posts were deleted");
    let mut left = l.clone(); left.push(json!({"$":"RoomSet","id":"r1","name":"lab","members":"b1","at":now_s()}));
    let got = next("left", &left).await;
    assert_eq!((got[0].len(), got[1].len(), got[2].len()), (0, 2, 0), "only who is still in the room");
    let mut deleted = l.clone(); deleted.push(json!({"$":"RoomDeleted","id":"r1","at":now_s()}));
    assert_eq!(next("deleted", &deleted).await, NOBODY, "the room was deleted");
}

#[test] fn whom_a_post_wakes_stays_on_its_machine() {
    let e = json!({"$":"RoomPosted","id":"p1","room":"r1","from":"you","text":"hi","hop":0,"at":1,"wakes":[["b1","m1"]]});
    let there = crate::net::far::change("L", &e, &|t, _| t.to_string()).unwrap();
    assert!(there.get("wakes").is_none() && there["text"] == "hi", "{there}");
}
