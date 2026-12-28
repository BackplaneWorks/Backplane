//! One aggregate ActivityKit activity per installation on this hub.
//!
//! What it shows is `glance.rs`'s picture cut to what a Live Activity may carry (4 KB). A new request, or the first or last thread, goes at once at priority 10; a tool
//! changing under a running thread is news worth keeping but not worth Apple's budget, so it waits and goes with whatever else changed by then (`Change`).
use super::{glance::Live, *};

/// The shortest time between two updates that only say what a running thread is doing.
const QUIET_S: u64 = 15;
/// Updates this close together are one update.
const SETTLE: Duration = Duration::from_millis(600);

fn frame(event: &str, state: &Value, hub: &str, now: u64) -> apns::Frame {
    let mut aps = json!({"event":event,"timestamp":now,"content-state":state,"stale-date":now+600,
        "relevance-score":if state["pending"].as_u64().unwrap_or(0) > 0 { 100 } else { 50 }});
    if event == "start" {
        aps["attributes-type"] = json!("IslandAttributes");
        aps["attributes"] = json!({"hub":hub});
        aps["alert"] = json!({"title":"Backplane","body":state["headline"]});
        aps["input-push-token"] = json!(1);
    }
    if event == "end" {
        // long enough to read what came of it, short enough not to linger
        aps["dismissal-date"] = json!(now + if state["summary"].as_str().unwrap_or("").is_empty() { 20 } else { 120 });
    }
    apns::Frame {
        push_type: "liveactivity",
        priority: if event == "update" && state["approvalId"] == "" { 5 } else { 10 },
        collapse: String::new(),
        payload: json!({"aps":aps}),
    }
}

/// What one update changes: nothing, a detail that can wait, or something the person should see now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change { None, Quiet, Loud }
fn change(was: &Value, is: &Value) -> Change {
    if was == is { return Change::None }
    let ids = |v: &Value| -> Vec<String> { v["lines"].as_array().map(|a| a.iter().map(|l| l["thread"].to_string()).collect()).unwrap_or_default() };
    if ["approvalId", "pending", "running", "private", "quick"].iter().any(|k| was[*k] != is[*k]) || ids(was) != ids(is) { Change::Loud } else { Change::Quiet }
}

/// The content state for a glance. Every key the first app version read keeps its meaning; the rest is optional there.
pub(super) fn state(g: &Value) -> Value {
    let none = Vec::new();
    let threads = g["threads"].as_array().unwrap_or(&none);
    let lines: Vec<Value> = threads.iter().take(3).map(|t| {
        json!({"thread":t["thread"],"title":t["title"],"doing":if t["asks"].as_u64().unwrap_or(0) > 0 { json!("Review approval") } else { t["doing"].clone() },
            "project":t["project"],"bot":t["bot"],"startedAt":t["startedAt"],"asks":t["asks"]})
    }).collect();
    // the request shown is the one of the first thread listed: the text and the row under it agree
    let first = threads.first().map(|t| t["thread"].clone()).unwrap_or(Value::Null);
    let ask = g["asks"].as_array().and_then(|a| a.iter().find(|a| a["thread"] == first)).cloned().unwrap_or(Value::Null);
    let start = threads.iter().filter_map(|t| t["startedAt"].as_u64().filter(|s| *s > 0)).min().unwrap_or(0);
    let text = ask["quick"].as_str().map(str::to_string).unwrap_or_else(|| plain(ask["text"].as_str().unwrap_or(""), 120));
    let headline = if threads.is_empty() { "Finished" } else if !ask.is_null() { "Needs approval" } else { "Working" };
    json!({"running":threads.len(),"headline":headline,"lines":lines,"startedAt":start,"approvalId":ask["id"].as_str().unwrap_or(""),"approvalThread":ask["thread"],
        "quick":ask["quick"],"approvalText":text,"pending":g["pending"],"kind":ask["kind"],"tool":ask["tool"],"risk":ask["risk"],"private":g["streamer"]})
}

/// The last card: what finished and, unless Streamer Mode is on, the first line of what it said.
async fn end_state(hub: &Hub, previous: &Value, now: u64, streamer: bool) -> Value {
    // Never reuse a pre-toggle title or approval in the final card.
    if streamer { return finished(&Value::Null, now, "") }
    let said = match previous["lines"][0]["thread"].as_str() { Some(t) => glance::summary(hub, t).await, None => String::new() };
    finished(previous, now, &said)
}

fn finished(previous: &Value, now: u64, said: &str) -> Value {
    let mut lines = Vec::new();
    if let Some(line) = previous["lines"].get(0) {
        lines.push(json!({"thread":line["thread"],"title":line["title"],"project":line["project"],"bot":line["bot"],"doing":"Open the thread for results"}));
    }
    json!({"running":0,"startedAt":previous["startedAt"],"finishedAt":now,
        "approvalId":"","pending":0,"headline":"Finished","lines":lines,"summary":said})
}

pub(super) fn start(hub: &Arc<Hub>, bots: &Arc<Bots>, carrier: &Arc<dyn Carrier>, live: &Arc<Live>) {
    let (weak, weak_bots, carrier, live) = (Arc::downgrade(hub), Arc::downgrade(bots), carrier.clone(), live.clone());
    tokio::spawn(async move {
        let mut sent: HashMap<String, (Value, u64)> = HashMap::new();
        let mut starts: HashMap<String, u64> = HashMap::new();
        loop {
            let (Some(hub), Some(bots)) = (weak.upgrade(), weak_bots.upgrade()) else {
                return;
            };
            let mut rest = 60;
            let devices: Vec<_> = bots
                .world_read()
                .await
                .devices
                .values()
                .filter(|d| d.platform == "ios" && matches!(d.kind.as_str(), "start" | "activity") && !d.installation.is_empty())
                .cloned()
                .collect();
            sent.retain(|k, _| devices.iter().any(|d| &d.token == k));
            if !devices.is_empty() {
                let shown = state(&glance::island_snapshot(&hub, &bots, &live, false).await);
                // a phone whose Focus hides names gets this one, and only that phone
                let hidden = if devices.iter().any(|d| d.private) { state(&glance::island_snapshot(&hub, &bots, &live, true).await) } else { Value::Null };
                let now = now_s();
                let idle = shown["running"] == 0;
                if idle {
                    starts.clear();
                }
                for d in &devices {
                    let state = if d.private { &hidden } else { &shown };
                    let streamer = state["private"] == true;
                    let event = if d.kind == "start" {
                        if idle
                            || d.mute
                            || starts.get(&d.installation).is_some_and(|at| now < at + 600)
                            || devices.iter().any(|a| a.kind == "activity" && a.installation == d.installation)
                        {
                            continue;
                        }
                        "start"
                    } else if idle || d.mute || now.saturating_sub(d.registered_at) >= 8 * 3600 {
                        "end"
                    } else {
                        "update"
                    };
                    if event == "update" {
                        if let Some((was, at)) = sent.get(&d.token) {
                            let due = at + match change(was, state) { Change::None => 300, Change::Quiet => QUIET_S, Change::Loud => 0 };
                            if now < due {
                                rest = rest.min(due - now);
                                continue;
                            }
                        }
                    }
                    let last;
                    let content = if event == "end" {
                        last = end_state(&hub, sent.get(&d.token).map(|v| &v.0).unwrap_or(state), now, streamer).await;
                        &last
                    } else {
                        state
                    };
                    let f = frame(event, content, &d.hub_key, now);
                    match carrier.clone().send(hub.clone(), d.clone(), f).await {
                        Sent::Ok if event != "end" => {
                            starts.insert(d.installation.clone(), now);
                            sent.insert(d.token.clone(), (state.clone(), now));
                        }
                        Sent::Ok | Sent::Dead(_) => {
                            let _ = hub.commit(&crate::net::devices::dropped(&json!({"token":d.token}), now)).await;
                        }
                        Sent::Later(_) => {
                            tokio::time::sleep(Duration::from_secs(12)).await;
                        }
                    }
                }
            }
            drop(bots);
            drop(hub);
            let _ = tokio::time::timeout(Duration::from_secs(rest), live.wake.notified()).await;
            tokio::time::sleep(SETTLE).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn glance(asks: Value, doing: &str) -> Value {
        json!({"streamer":false,"pending":asks.as_array().unwrap().len(),"asks":asks,"threads":[
            {"thread":"t1","title":"Route the board","project":"Watch","bot":"","doing":doing,"startedAt":90,"asks":0},{"thread":"t2","title":"Docs","project":"","bot":"Bub","doing":"Edit","startedAt":80,"asks":0}]})
    }
    #[test]
    fn lifecycle() {
        let state = state(&glance(json!([]), "Bash"));
        assert_eq!((state["running"].as_u64(), state["startedAt"].as_u64(), state["headline"].as_str()), (Some(2), Some(80), Some("Working")));
        assert_eq!(state["lines"][0]["project"], "Watch");
        let start = frame("start", &state, "home", 100);
        assert_eq!(start.payload["aps"]["attributes"]["hub"], "home");
        assert_eq!(start.push_type, "liveactivity");
        assert_eq!(frame("update", &state, "home", 101).payload["aps"]["content-state"], state);
        assert_eq!(frame("end", &finished(&state, 102, ""), "home", 102).payload["aps"]["dismissal-date"], 122);
        let done = finished(&state, 102, "All 42 tests pass.");
        assert_eq!((done["summary"].as_str(), done["lines"][0]["title"].as_str()), (Some("All 42 tests pass."), Some("Route the board")));
        assert_eq!(frame("end", &done, "home", 102).payload["aps"]["dismissal-date"], 222);
        assert_eq!(finished(&Value::Null, 1, "")["lines"], json!([]), "a streamer's last card names nothing");
    }
    #[test]
    fn a_new_request_goes_at_once_and_a_tool_label_waits() {
        let (a, b) = (state(&glance(json!([]), "Bash")), state(&glance(json!([]), "Edit")));
        assert_eq!((change(&a, &a), change(&a, &b)), (Change::None, Change::Quiet));
        let c = state(&glance(json!([{"id":"a1","thread":"t1","kind":"approval","tool":"Bash","text":"ls","quick":"Bash: ls","risk":"low"}]), "Bash"));
        assert_eq!(change(&a, &c), Change::Loud);
        assert_eq!((c["approvalId"].as_str(), c["approvalText"].as_str(), c["risk"].as_str()), (Some("a1"), Some("Bash: ls"), Some("low")));
        let f = frame("update", &c, "h", 1);
        assert_eq!((f.priority, f.payload["aps"]["relevance-score"].as_u64()), (10, Some(100)));
        assert_eq!(frame("update", &a, "h", 1).priority, 5);
    }
    #[test]
    fn a_full_card_fits_apples_limit() {
        let long = "ü".repeat(72);
        let t = |i: u64| json!({"thread":format!("t1794347576-{i}"),"title":long,"project":"ü".repeat(48),"bot":"ü".repeat(32),"doing":"ü".repeat(32),"startedAt":1794347576u64,"asks":1});
        let g = json!({"streamer":false,"pending":9,"threads":[t(1),t(2),t(3),t(4)],"asks":[{"id":"ask1794347576-1","thread":"t1794347576-1","kind":"approval","tool":"Bash","text":"ü".repeat(240),"quick":null,"risk":"high"}]});
        let f = frame("start", &state(&g), "https://machine.example.ts.net:8443", 1794347576);
        assert!(f.payload.to_string().len() < 4096, "{}", f.payload.to_string().len());
    }
}
