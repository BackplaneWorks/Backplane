//! Ephemeral rooms (bots/life.rs) against a real Hub: a bots' exchange is listed to nobody, read and posted by its participants, closed at the
//! conversation cap or a day idle, read by its id after, and kept by the person. Stand-ins only.
use super::*;

fn thread_of(hub: &Arc<Hub>, b: &str) -> String { log(hub).iter().find(|e| e["$"] == "BotSet" && e["id"] == b).unwrap()["thread"].as_str().unwrap().to_string() }

#[tokio::test] async fn an_exchange_closes_at_the_cap_and_is_read_by_its_id() {
    let (hub, bots, _rec) = start("life-cap", "").await;
    let (ada, bob) = (bot(&hub, "ada").await, bot(&hub, "bob").await);
    let (ta, tb) = (thread_of(&hub, &ada), thread_of(&hub, &bob));
    let mut room = String::new();
    let cap = crate::bots::gate::LIMITS.chatter as u64; // the chatter guard closes an exchange (it replaced the 6-hop cap)
    for i in 1..=cap {
        let (from, to) = if i % 2 == 1 { (&ta, "bob") } else { (&tb, "ada") };
        let (ok, r) = bots.tool_call(from, "bot_send", &json!({"to":to,"text":format!("m{i}"),"topic":"pebble check"})).await; assert!(ok, "{r}");
        if i == cap { assert_eq!((r["held"].clone(), r["closed"].clone()), (json!(true), json!(true)), "{r}") }
        else if i == 1 { room = r["room"].as_str().unwrap().to_string() } else { assert_eq!(r["room"], room.as_str(), "message {i}") }
    }
    { let w = bots.world().await; let r = &w.rooms[&room]; assert!(r.ephemeral && r.closed); }
    let (ok, p) = bots.tool_call(&ta, "room_post", &json!({"room":room,"text":"one more"})).await; assert!(!ok && p["error"].as_str().unwrap().contains("closed"), "{p}");
    let (ok, read) = bots.tool_call(&tb, "room_read", &json!({"room":room})).await; assert!(ok); assert_eq!(read.as_array().unwrap().len(), cap as usize + 1, "kept for history, read by id: the posts and the hub's note that it paused");
    // the same topic later is a new exchange in a new room
    let (_, r) = bots.tool_call(&ta, "bot_send", &json!({"to":"bob","text":"new day","topic":"pebble check"})).await;
    assert_ne!(r["room"], room.as_str());
}

