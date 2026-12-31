//! A settings proposal from the agent's tool to what the hub does when the person accepts it (settings/proposal.rs), with the hub's own state running
//! as in main.rs: the state policy is what closes a proposal somebody else's write made out of date.
use super::*;
use crate::settings::{outside, proposal as p, registry as reg};

async fn up(name: &str) -> (Arc<Hub>, Arc<Agents>, [crate::plat::tmp::TempDir; 3]) {
    let sd = dir(&format!("{name}-bin")); perf_standin(&sd, 1);
    let (hub, ag, h, w) = start(name, |w| base_log(w, 2, ""), |_| Cli::standin(&sd)).await;
    hub.register_rpc(Arc::new(crate::settings::set::SettingSet)); hub.register_rpc(Arc::new(crate::net::devicespage::DevicesPage));
    let pol = crate::statehost::start_unshared(hub.clone()); let end = Instant::now() + Duration::from_secs(20);
    while !pol.booted() && Instant::now() < end { tokio::time::sleep(Duration::from_millis(5)).await } assert!(pol.booted());
    (hub, ag, [sd, h, w])
}
async fn propose(ag: &Arc<Agents>, id: &str, items: Value) -> (bool, Value) { p::tool_propose(ag, T1, &ag.host.models, &json!({"reason":"You asked.","items":items}), 1700000100, id).await }
async fn accept(hub: &Arc<Hub>, id: &str, answer: &str) -> Value { rpc(hub, "ask.answer", json!({"id":id,"answer":answer})).await }
async fn closed(hub: &Arc<Hub>, id: &str) -> Vec<String> { log_from(hub, 0).await.iter().filter(|e| is(e, "AskClosed") && e["id"] == id).map(|e| e["answer"].as_str().unwrap().to_string()).collect() }
async fn pending(hub: &Arc<Hub>) -> Option<u64> { log_from(hub, 0).await.iter().rev().find(|e| is(e, "PendingChanged") && e["thread"] == T1).and_then(|e| e["count"].as_u64()) }

#[tokio::test(flavor = "multi_thread")] async fn nothing_changes_until_the_person_accepts_and_then_only_what_they_chose() {
    let (hub, ag, _d) = up("sp-some").await;
    let (ok, r) = propose(&ag, "s1", json!([{"key":"ui.theme","value":"light"},{"key":"voice.always.words","value":"3"},{"key":"web.enabled","value":"on"},{"key":"notify.all","value":"off"}])).await; assert!(ok, "{r}");
    assert_eq!(r["proposal"]["items"].as_array().unwrap().len(), 3, "what is so already is dropped: {r}"); assert_eq!(pending(&hub).await, Some(1));
    assert_eq!((hub.setting("ui.theme").await, hub.setting("web.enabled").await), (None, None), "proposed is not applied");
    assert_eq!(accept(&hub, "s1", "accept:push.webhook.secret").await["ok"], false); assert!(closed(&hub, "s1").await.is_empty(), "it stays open");
    let r = accept(&hub, "s1", "accept:ui.theme,web.enabled").await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!((hub.setting("ui.theme").await.as_deref(), hub.setting("web.enabled").await.as_deref(), hub.setting("voice.always.words").await), (Some("light"), Some("1"), None), "in the log's own form");
    assert_eq!(closed(&hub, "s1").await, ["accept:web.enabled,ui.theme"], "in the order they were written"); assert_eq!(pending(&hub).await, Some(0));
    // a second answer changes nothing
    let n = len(&hub).await; accept(&hub, "s1", "accept").await; assert_eq!(len(&hub).await, n);
    // a session permission is not a yes, and neither is a decline
    for (id, a) in [("s2", "session"), ("s3", "decline")] {
        let (ok, r) = propose(&ag, id, json!([{"key":"notify.all","value":"on"}])).await; assert!(ok, "{r}");
        accept(&hub, id, a).await; assert_eq!(closed(&hub, id).await, ["decline"]); assert_eq!(hub.setting("notify.all").await, None);
    }
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn any_writer_of_a_proposed_setting_makes_the_proposal_stale() {
    let (hub, ag, d) = up("sp-stale").await; std::fs::write(d[1].join("token"), "tok").unwrap();
    let _reg = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 0).unwrap();
    for (id, item) in [("a", json!({"key":"ui.theme","value":"light"})), ("b", json!({"key":"web.enabled","value":"on"})), ("c", json!({"key":"files.max.mb","value":"1024"})), ("d", json!({"key":"notify.all","value":"on"}))] { let (ok, r) = propose(&ag, id, json!([item])).await; assert!(ok, "{r}"); }
    assert_eq!(pending(&hub).await, Some(4));
    assert_eq!(rpc(&hub, "setting.set", json!({"key":"ui.theme","value":"dark"})).await["ok"], true); assert_eq!(closed(&hub, "a").await, ["stale"], "Settings");
    let r = rpc(&hub, "devices.page.act", json!({"action":"device-web-access","value":"1"})).await; assert_eq!(r["ok"], true, "{r}"); assert_eq!(closed(&hub, "b").await, ["stale"], "the Machines page's own button");
    hub.commit(&json!({"$":"SettingSet","key":"files.max.mb","value":"64","at":1700000200})).await.unwrap(); assert_eq!(closed(&hub, "c").await, ["stale"], "a writer that knows nothing of proposals");
    assert_eq!(pending(&hub).await, Some(1), "the thread waits for the one that is left"); assert!(closed(&hub, "d").await.is_empty());
    let n = len(&hub).await; accept(&hub, "a", "accept").await; assert_eq!(len(&hub).await, n, "a stale one is not answered");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn accepting_the_web_ui_with_its_forwarding_asks_tailscale_as_settings_does() {
    let (hub, ag, _d) = up("sp-web").await; let mut asked = crate::net::listener::webprovision::setups_of(&hub.cfg.home);
    let plan = "tailscale serve --bg --https=443 http://127.0.0.1:1"; // the hub's own plan, as Settings shows it
    hub.set_info("web.status", &json!({"available":false,"reason":"","command":""}).to_string()).await;
    let (ok, r) = propose(&ag, "w0", json!([{"key":"web.forwarding","value":"on"}])).await; assert!(!ok && r["error"].as_str().unwrap().contains("web.enabled"), "{r}");
    let (ok, r) = propose(&ag, "w1", json!([{"key":"web.forwarding","value":"on"},{"key":"web.enabled","value":"on"}])).await; assert!(ok, "{r}");
    tokio::time::sleep(Duration::from_millis(100)).await; assert!(asked.try_recv().is_err(), "a proposal sets nothing up");
    let r = accept(&hub, "w1", "accept").await; assert_eq!(r["ok"], true, "{r}"); assert_eq!(hub.setting("web.enabled").await.as_deref(), Some("1"));
    // the plan comes once the hub has looked at Tailscale; it is asked for word for word, once
    hub.set_info("web.status", &json!({"available":false,"canEnable":true,"command":plan}).to_string()).await;
    let got = tokio::time::timeout(Duration::from_secs(20), asked.recv()).await.unwrap(); assert_eq!(got.as_deref(), Some(plan));
    hub.set_info("web.status", &json!({"available":true,"address":"https://desk.example.ts.net","command":""}).to_string()).await;
    let ev = until(&hub, 0, 20, |ev| ev.iter().any(|e| e["act"] == "settings:w1:web")).await;
    let said = ev.iter().find(|e| e["act"] == "settings:w1:web").unwrap(); assert_eq!(said["summary"], "The Web UI is on your tailnet at https://desk.example.ts.net"); assert!(asked.try_recv().is_err(), "asked once");
    // an agent reads the address there
    let (_, r) = p::tool_inspect(&hub, &ag.host.models, &json!({"find":"tailscale"})).await; assert_eq!(r["web"]["address"], "https://desk.example.ts.net", "{r}"); assert_eq!(outside::now(&hub, reg::FORWARDING).await.as_deref(), Some("on"));
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn a_paired_browser_cannot_approve_what_it_cannot_change_and_loses_its_connection_with_browser_access() {
    let (hub, ag, d) = up("sp-br").await; std::fs::write(d[1].join("token"), "tok").unwrap();
    hub.commit(&json!({"$":"SettingSet","key":"web.enabled","value":"1","at":1700000050})).await.unwrap();
    let (regy, _r) = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 0).unwrap();
    let (req, poll) = regy.browser_request("person@example.com", "Test Browser").unwrap(); assert!(regy.browser_decide(req["id"].as_str().unwrap(), true));
    let cookie = regy.browser_wait("person@example.com", &poll).await.unwrap().unwrap(); assert!(regy.browser_verify("person@example.com", &cookie, Some(77), true).is_some());
    let (ok, r) = propose(&ag, "b1", json!([{"key":"web.enabled","value":"off"},{"key":"ui.theme","value":"light"}])).await; assert!(ok, "{r}");
    let from_browser = |answer: &'static str| { let hub = hub.clone(); async move { let h = hub.rpc_for("ask.answer").unwrap(); h.call(&hub, &Caller { gen: "b".into(), client: 77 }, &json!(1), "ask.answer", &json!({"id":"b1","answer":answer})).await.remove(0) } };
    let r = from_browser("accept").await; assert_eq!(r["ok"], false, "{r}"); assert!(r["error"].as_str().unwrap().contains("not from a browser")); assert!(closed(&hub, "b1").await.is_empty());
    assert_eq!(hub.setting("web.enabled").await.as_deref(), Some("1"));
    let (waiting, _) = regy.browser_request("person@example.com", "Another").unwrap(); assert_eq!(regy.browser_pending().as_array().unwrap().len(), 1, "{waiting}");
    let r = accept(&hub, "b1", "accept").await; assert_eq!(r["ok"], true, "the desktop may: {r}"); assert_eq!(hub.setting("web.enabled").await.as_deref(), Some("0"));
    assert!(regy.browser_pending().as_array().unwrap().is_empty(), "turning it off forgets who waits, as in Settings");
    let (ok, r) = propose(&ag, "b2", json!([{"key":"notify.all","value":"on"}])).await; assert!(ok, "{r}");
    let h = hub.rpc_for("ask.answer").unwrap(); let r = h.call(&hub, &Caller { gen: "b".into(), client: 77 }, &json!(1), "ask.answer", &json!({"id":"b2","answer":"accept"})).await.remove(0); assert_eq!(r["ok"], true, "{r}"); assert_eq!(hub.setting("notify.all").await.as_deref(), Some("on"));
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn an_accepted_setting_does_what_the_same_press_does() {
    let (hub, ag, _d) = up("sp-fx").await;
    // provider and model land together, the provider first; a project's settings go to that project
    let (ok, r) = propose(&ag, "f1", json!([{"key":"telemetry.share","value":"off"},{"key":"mcp.agents.p1","value":"allow"},{"key":"sandbox.project.p1.profile","value":"strict"},{"key":"eda.project.p1","value":"tscircuit"}])).await; assert!(ok, "{r}");
    assert_eq!(r["proposal"]["items"][1]["of"], "fixture");
    let r = accept(&hub, "f1", "accept").await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!((hub.setting("mcp.agents.p1").await.as_deref(), hub.setting("sandbox.project.p1.profile").await.as_deref()), (Some("allow"), Some("strict")));
    let s = p::Snapshot::take(&hub, &["telemetry.share", "eda.project.p1"]).await; assert_eq!((s.now("telemetry.share").as_deref(), s.now("eda.project.p1").as_deref()), (Some("off"), Some("tscircuit")));
    // a refusal of the shared check writes nothing at all, not even the settings before it
    let n = len(&hub).await; let (ok, r) = propose(&ag, "f2", json!([{"key":"ui.theme","value":"light"},{"key":"sandbox.rw","value":"/etc"}])).await; assert!(!ok, "{r}"); assert_eq!(len(&hub).await, n);
    let (ok, r) = propose(&ag, "f2", json!([{"key":"person.tz","value":"Mars/Olympus"}])).await; assert!(!ok && r["error"].as_str().unwrap().contains("Mars/Olympus"), "what accepting would refuse is refused before the person sees it: {r}");
    for k in ["mcp.agents.gone", "bot.tools.gone", "notify.phone.gone"] { let v = match &k[..3] { "mcp" => "allow", "bot" => "skip", _ => "muted" }; let (ok, r) = propose(&ag, "f3", json!([{"key":k,"value":v}])).await; assert!(!ok && r["error"].as_str().unwrap().contains("there is no such"), "{r}"); }
    // a shortcut goes through the keymap's own check
    let (_, r) = p::tool_inspect(&hub, &ag.host.models, &json!({"find":"shortcut"})).await; let k = r["settings"].as_array().unwrap().iter().find(|s| s["key"].as_str().unwrap().starts_with("shortcut.")).unwrap()["key"].as_str().unwrap().to_string();
    let (ok, r) = propose(&ag, "f4", json!([{"key":k,"value":"ctrl-alt-shift-f9"}])).await; assert!(ok, "{r}"); let r = accept(&hub, "f4", "accept").await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!(outside::now(&hub, &k).await.as_deref(), Some("ctrl-alt-shift-f9"));
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")] async fn an_agent_reads_every_setting_and_no_secret() {
    let (hub, ag, _d) = up("sp-in").await;
    for (k, v) in [("push.webhook.secret", "zq-secret-1"), ("push.webhook.url", "https://zq-secret-2.example"), ("account.chosen.t1.claude", "zq-secret-3"), ("browser.start", "https://u:zq-secret-4@example.com/?k=zq-secret-5"), ("enterprise.policy", "zq-secret-6")] { hub.commit(&json!({"$":"SettingSet","key":k,"value":v,"at":1700000050})).await.unwrap(); }
    for a in [json!({}), json!({"project":"fixture"}), json!({"find":"shortcut"}), json!({"find":"webhook"}), json!({"find":"account"})] {
        let (ok, r) = p::tool_inspect(&hub, &ag.host.models, &a).await; assert!(ok); assert!(!r.to_string().contains("zq-secret"), "{a}: {r}");
        for s in r["settings"].as_array().unwrap() { assert!(!reg::blocked(s["key"].as_str().unwrap()), "{s}") }
    }
    let (_, r) = p::tool_inspect(&hub, &ag.host.models, &json!({"project":"fixture"})).await; let keys: Vec<&str> = r["settings"].as_array().unwrap().iter().map(|s| s["key"].as_str().unwrap()).collect();
    for s in reg::SPECS { assert!(keys.contains(&s.key), "{}", s.key) } assert!(keys.contains(&"sandbox.project.p1.rw") && keys.contains(&"eda.project.p1"));
    assert!(!p::tool_inspect(&hub, &ag.host.models, &json!({"project":"nope"})).await.0);
    let n = len(&hub).await;
    for k in ["push.webhook.secret", "account.chosen.t1.claude", "enterprise.policy", "peer.own.p1", "voice.api_key"] { let (ok, r) = propose(&ag, "x", json!([{"key":k,"value":"zq-secret-7"}])).await; assert!(!ok && !r.to_string().contains("zq-secret"), "{r}"); }
    assert_eq!(len(&hub).await, n, "nothing is stored of it");
    ag.shutdown();
}
