//! One aggregate ActivityKit activity per installation on this hub.
use super::*;
use tokio::sync::Notify;
#[derive(Default)]
struct Changes {
    wake: Notify,
    tools: Mutex<HashMap<String, String>>,
}
impl crate::api::Observer for Changes {
    fn committed(&self, _: &Arc<Hub>, events: &[Value], _: u32) {
        for e in events {
            let th = e["thread"].as_str().unwrap_or_default();
            match e["$"].as_str() {
                Some("SettingSet") if e["key"] == "privacy.streamer" => (),
                Some("TurnChanged") => {
                    self.tools.lock().unwrap().remove(th);
                }
                Some("ActivityLogged") if e["tone"] == "tool" => {
                    let mut tools = self.tools.lock().unwrap();
                    if tools.len() > 1024 {
                        tools.clear()
                    }
                    tools.insert(
                        th.into(),
                        plain(e["kind"].as_str().unwrap_or("Working"), 32),
                    );
                }
                Some(
                    "AskOpened" | "AskClosed" | "DeviceRegistered" | "DeviceDropped"
                    | "DevicePrefs",
                ) => (),
                _ => continue,
            }
            self.wake.notify_one();
        }
    }
}
fn frame(event: &str, state: &Value, hub: &str, now: u64) -> apns::Frame {
    let mut aps = json!({"event":event,"timestamp":now,"content-state":state,"stale-date":now+600});
    if event == "start" {
        aps["attributes-type"] = json!("IslandAttributes");
        aps["attributes"] = json!({"hub":hub});
        aps["alert"] = json!({"title":"Backplane","body":state["headline"]});
        aps["input-push-token"] = json!(1);
    }
    if event == "end" {
        aps["dismissal-date"] = json!(now + 20);
    }
    apns::Frame {
        push_type: "liveactivity",
        priority: if event == "update" && state["approvalId"] == "" {
            5
        } else {
            10
        },
        collapse: String::new(),
        payload: json!({"aps":aps}),
    }
}
async fn snapshot(hub: &Hub, changes: &Changes, bots: &Bots) -> Value {
    let asks = crate::data::open_ask_index(hub);
    // Copy only running rows and release the model before acquiring bot state.
    let mut rows: Vec<_> = hub
        .model
        .read()
        .await
        .threads
        .iter()
        .filter(|(id, t)| {
            !t.deleted
                && !t.archived
                && (t.turn == "running" || asks.iter().any(|(_, th, _)| th == *id))
        })
        .map(|(id, t)| (id.clone(), t.activity, t.turn_seq, plain(&t.title, 72)))
        .collect();
    {
        let w = bots.world_read().await;
        rows.retain(|(id, ..)| {
            !w.private_is(id) && w.mail.run_of(id).is_none() && !id.starts_with("mailcoord-")
        });
    }
    let tools = changes.tools.lock().unwrap();
    let mut active: Vec<_> = rows
        .iter()
        .map(|(id, at, seq, title)| {
            let ask = asks
                .iter()
                .find(|(_, th, _)| th == id)
                .map(|(ask, _, _)| ask.as_str())
                .unwrap_or("");
            (ask.is_empty(), std::cmp::Reverse(*at), id, ask, *seq, title)
        })
        .collect();
    active.sort_unstable();
    let lines: Vec<_> = active
        .iter()
        .take(3)
        .map(|(_, _, id, ask, _, title)| {
            let doing = if !ask.is_empty() {
                "Review approval"
            } else {
                tools.get(*id).map(String::as_str).unwrap_or("Working")
            };
            json!({"thread":id,"title":title,"doing":doing})
        })
        .collect();
    drop(tools);
    let ask = active.first().map(|x| x.3).unwrap_or("");
    let start = active
        .iter()
        .filter_map(|x| x.4.checked_sub(1))
        .min()
        .and_then(|seq| hub.store.get(seq as usize).ok())
        .and_then(|line| serde_json::from_str::<Value>(&line).ok())
        .and_then(|event| event["at"].as_u64())
        .unwrap_or_default();
    let pending = asks
        .iter()
        .filter(|(_, th, _)| active.iter().any(|row| row.2 == th))
        .count();
    let quick = active
        .first()
        .and_then(|row| crate::data::quick_approval(hub, row.2, ask));
    let question = asks
        .iter()
        .find(|(id, _, _)| id == ask)
        .and_then(|(_, _, seq)| hub.store.get(*seq).ok())
        .and_then(|line| serde_json::from_str::<Value>(&line).ok())
        .map(|e| plain(e["detail"].as_str().unwrap_or_default(), 96))
        .unwrap_or_default();
    let headline = if active.is_empty() {
        "Finished"
    } else if !ask.is_empty() {
        "Needs approval"
    } else {
        "Working"
    };
    json!({"running":active.len(),"headline":headline,"lines":lines,"startedAt":start,
           "approvalId":ask,"quick":quick,"approvalText":quick.as_deref().unwrap_or(&question),"pending":pending})
}

fn end_state(previous: &Value, now: u64, streamer: bool) -> Value {
    // Never reuse a pre-toggle title or approval in the final card.
    if streamer { finished(&Value::Null, now) } else { finished(previous, now) }
}

#[test]
fn streamer_end_has_no_preview() {
    let previous = json!({"running":1,"lines":[{"thread":"t1","title":"Review power rails with alex@example.org"}],
        "quick":"Allow /home/alex/Aurora?", "approvalText":"lab.tail7.ts.net"});
    assert_eq!(end_state(&previous, 100, false)["lines"][0]["title"], previous["lines"][0]["title"]);
    let state = end_state(&previous, 100, true);
    let payload = frame("end", &state, "home", 100).payload.to_string();
    for private in ["alex", "Aurora", "ts.net", "Review power"] {
        assert!(!payload.contains(private));
    }
    assert_eq!(state["lines"], json!([]));
    assert_eq!(state["approvalId"], "");
    assert_eq!(state["running"], 0);
}

fn finished(previous: &Value, now: u64) -> Value {
    let mut lines = Vec::new();
    if let Some(line) = previous["lines"].get(0) {
        lines.push(json!({"thread":line["thread"],"title":line["title"],"doing":"Open the thread for results"}));
    }
    json!({"running":0,"startedAt":previous["startedAt"],"finishedAt":now,
        "approvalId":"","pending":0,"headline":"Finished","lines":lines})
}

pub(super) fn start(hub: &Arc<Hub>, bots: &Arc<Bots>, carrier: &Arc<dyn Carrier>) {
    let changes = Arc::new(Changes::default());
    hub.register_observer(changes.clone());
    let (weak, weak_bots, carrier) = (Arc::downgrade(hub), Arc::downgrade(bots), carrier.clone());
    tokio::spawn(async move {
        let mut sent: HashMap<String, (Value, u64)> = HashMap::new();
        let mut starts: HashMap<String, u64> = HashMap::new();
        loop {
            let (Some(hub), Some(bots)) = (weak.upgrade(), weak_bots.upgrade()) else {
                return;
            };
            let devices: Vec<_> = bots
                .world_read()
                .await
                .devices
                .values()
                .filter(|d| {
                    d.platform == "ios"
                        && matches!(d.kind.as_str(), "start" | "activity")
                        && !d.installation.is_empty()
                })
                .cloned()
                .collect();
            sent.retain(|k, _| devices.iter().any(|d| &d.token == k));
            if !devices.is_empty() {
                let state = snapshot(&hub, &changes, &bots).await;
                let now = now_s();
                let streamer = hub.setting("privacy.streamer").await.as_deref() == Some("on");
                let idle = streamer || state["running"] == 0;
                if idle {
                    starts.clear();
                }
                for d in &devices {
                    let event = if d.kind == "start" {
                        if idle
                            || d.mute
                            || starts.get(&d.installation).is_some_and(|at| now < at + 600)
                            || devices
                                .iter()
                                .any(|a| a.kind == "activity" && a.installation == d.installation)
                        {
                            continue;
                        }
                        "start"
                    } else if idle || d.mute || now.saturating_sub(d.registered_at) >= 8 * 3600 {
                        "end"
                    } else {
                        "update"
                    };
                    if event == "update"
                        && sent
                            .get(&d.token)
                            .is_some_and(|(prev, at)| prev == &state && now < at + 300)
                    {
                        continue;
                    }
                    let final_state;
                    let content = if event == "end" {
                        final_state = end_state(
                            sent.get(&d.token).map(|v| &v.0).unwrap_or(&state), now, streamer,
                        );
                        &final_state
                    } else {
                        &state
                    };
                    let f = frame(event, content, &d.hub_key, now);
                    match carrier.clone().send(hub.clone(), d.clone(), f).await {
                        Sent::Ok if event != "end" => {
                            starts.insert(d.installation.clone(), now);
                            sent.insert(d.token.clone(), (state.clone(), now));
                        }
                        Sent::Ok | Sent::Dead(_) => {
                            let _ = hub
                                .commit(&crate::net::devices::dropped(
                                    &json!({"token":d.token}),
                                    now,
                                ))
                                .await;
                        }
                        Sent::Later(_) => {
                            tokio::time::sleep(Duration::from_secs(12)).await;
                        }
                    }
                }
            }
            drop(bots);
            drop(hub);
            let _ = tokio::time::timeout(Duration::from_secs(60), changes.wake.notified()).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}
#[test]
fn lifecycle() {
    let state = json!({"running":1,"approvalId":"","lines":[]});
    let start = frame("start", &state, "home", 100);
    assert_eq!(start.payload["aps"]["attributes"]["hub"], "home");
    assert_eq!(start.push_type, "liveactivity");
    assert_eq!(
        frame("update", &state, "home", 101).payload["aps"]["content-state"],
        state
    );
    assert_eq!(
        frame("end", &state, "home", 102).payload["aps"]["dismissal-date"],
        122
    );
}
