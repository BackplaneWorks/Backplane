use super::*;
use crate::{hub::{Cfg, TestHub}, presenter::Canned};

async fn test_hub() -> TestHub {
    let dir = crate::plat::tmp::dir("alwayson-alert");
    let cfg = Cfg {
        home: dir.to_path_buf(), version: "0.1.0-dev".into(), commit: "test".into(),
        listen: "x".into(), os: "linux".into(), arch: "x64".into(),
    };
    let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    TestHub::new(hub, dir)
}

fn orders(hub: &Hub) -> Vec<Value> {
    hub.store.range(0, hub.store.len()).unwrap().iter()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|e| e["how"] == "alwayson").collect()
}

#[tokio::test]
async fn unlinked_adoption_is_informational_when_home_is_here() {
    let hub = test_hub().await;
    let sh = Shared::default();
    let boat = json!({"id":"old","name":"Old VM","made":true,"adopted":true});
    save(&hub, &sh, |v| *v = boat.clone()).await;
    hub.commit(&json!({"$":"SettingSet","key":CHOICE_KEY,"value":"here","at":1})).await.unwrap();
    for at in [10, 910, 1810] {
        record_health(&hub, &sh, "old", json!({"hub":"down"}), at).await;
    }
    assert_eq!(sh.saved(), boat);
    assert_eq!(sh.st.lock().unwrap().status["hub"], "down");
    assert!(orders(&hub).is_empty());
    assert!(monitored(&boat, "boat"));
    assert!(!monitored(&boat, "machine"));
    assert!(!monitored(&json!({"made":false}), "boat"));
}

#[tokio::test]
async fn one_order_across_monitor_restarts_until_recovery() {
    let hub = test_hub().await;
    let sh = Shared::default();
    save(&hub, &sh, |v| *v = json!({"id":"a","name":"Home","made":true,"link":"peer"})).await;
    let down = json!({"hub":"down"});
    for at in [10, 909] {
        record_health(&hub, &sh, "a", down.clone(), at).await;
    }
    assert!(orders(&hub).is_empty());
    record_health(&hub, &sh, "a", down.clone(), 910).await;
    assert_eq!(hub.setting(ALERTED).await.as_deref(), Some("a"));
    let first = orders(&hub);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["at"], 910);
    assert_eq!(first[0]["id"], "alwayson-down-910");
    assert_eq!(first[0]["reason"], "needs_you");
    assert!(first[0]["text"].as_str().unwrap().starts_with("Home has not answered for 15 minutes."));

    // A new monitor has only the saved Boat and the hub's durable settings.
    let restarted = Shared::default();
    restarted.st.lock().unwrap().saved = serde_json::from_str(&hub.setting(SETTING).await.unwrap()).unwrap();
    for at in [1000, 1900, 2800] {
        record_health(&hub, &restarted, "a", down.clone(), at).await;
    }
    assert_eq!(orders(&hub).len(), 1);
    record_health(&hub, &restarted, "a", json!({"hub":"up"}), 3100).await;
    assert!(hub.setting(ALERTED).await.unwrap_or_default().is_empty());
    for at in [3400, 4300] {
        record_health(&hub, &restarted, "a", down.clone(), at).await;
    }
    assert_eq!(orders(&hub).len(), 2);

    save(&hub, &restarted, |v| v["id"] = json!("b")).await;
    record_health(&hub, &restarted, "a", down.clone(), 4600).await;
    record_health(&hub, &restarted, "b", down.clone(), 5500).await;
    assert_eq!(orders(&hub).len(), 2);
    record_health(&hub, &restarted, "b", down, 6400).await;
    assert_eq!(orders(&hub).len(), 3);
    assert_eq!(hub.setting(ALERTED).await.as_deref(), Some("b"));
}
