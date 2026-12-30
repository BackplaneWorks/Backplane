//! The sender's tests: the wire against docs/telemetry.md and the receiver's schema (Backplane.Works telemetry.py), the planner, the outbox,
//! and the consent paths end to end against a loopback receiver that checks the HMAC the way the real one does.
use super::*;
use crate::settings::{telemetry as tc, telemetry_usage as tu};
use std::sync::Mutex as StdMutex;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

#[test]
fn packaged_configuration_requires_the_real_endpoint_and_stamped_channel() {
    let mut c = Cfg { url: ENDPOINT.into(), kid: "rel-test".into(), key: KEY.into(), channel: "release".into() };
    let nightly = "1.2.3-nightly.20261228.1";
    assert!(package_config_ok(&c, "1.2.3"));
    for kid in ["rel-", "rel-TEST", "rel-x y", "rel-x_"] {
        assert!(!package_config_ok(&Cfg { kid: kid.into(), ..c.clone() }, "1.2.3"));
    }
    assert!(package_config_ok(&c, "1.2.3-beta.1"));
    assert!(!package_config_ok(&c, nightly));
    c.channel = "nightly".into();
    assert!(package_config_ok(&c, nightly));
    assert!(!package_config_ok(&c, "1.2.3"));
    c.url = "http://127.0.0.1:3799/api/v1/events".into();
    assert!(!package_config_ok(&c, nightly));
    c.url = ENDPOINT.into();
    c.key.clear();
    assert!(!package_config_ok(&c, nightly));
}

// ---- the planner and the outbox ----

fn view(day: &str, now: u64) -> View {
    View { reset: "0:".into(), ver: "0.16.2".into(), ch: "release".into(), os: "linux".into(), arch: "x64".into(), day: day.into(), now }
}

#[test]
fn heartbeat_wire_payload_matches_active_metadata_exactly() {
    let id = uuid(&[7; 16]);
    let v = view("2026-12-29", 1_798_502_400);
    let st = plan(&Tm::default(), &v, &id, "");
    let hb = st.queue.iter().find(|e| e.e == "heartbeat").expect("heartbeat queued");
    assert!(clean(hb));
    let obj = ev_json(hb);
    let map = obj.as_object().unwrap();
    assert_eq!(map.keys().map(String::as_str).collect::<Vec<_>>(), ["e", "day", "id", "share", "ver", "ch", "os", "arch"]);
    assert_eq!(obj, json!({"e": "heartbeat", "day": "2026-12-29", "id": id, "share": true, "ver": "0.16.2", "ch": "release", "os": "linux", "arch": "x64"}));
    // invalid heartbeat fields are rejected by clean()
    let mut bad_prev = hb.clone(); bad_prev.prev = "0.16.1".into(); assert!(!clean(&bad_prev));
    let mut bad_pow = hb.clone(); bad_pow.pow = "abc".into(); assert!(!clean(&bad_pow));
    let mut bad_share = hb.clone(); bad_share.share = false; assert!(!clean(&bad_share));
    let mut bad_held = hb.clone(); bad_held.held = true; assert!(!clean(&bad_held));
}

#[test]
fn planner_emits_one_heartbeat_per_utc_day_without_ui_actions_and_rolls_over() {
    let id = uuid(&[9; 16]);
    let id2 = uuid(&[10; 16]);
    let day1 = view("2026-12-29", 1_798_502_400);
    let st1 = plan(&Tm::default(), &day1, &id, "");
    assert_eq!(st1.queue.iter().map(|e| e.e.as_str()).collect::<Vec<_>>(), ["install", "heartbeat"]);
    assert_eq!(st1.heartbeat_day, "2026-12-29");
    assert_eq!(st1.today, "");

    // second pass same UTC day: no duplicate heartbeat (even after queue was acknowledged)
    let mut acked = st1.clone(); acked.queue.clear();
    let st2 = plan(&acked, &day1, &id2, "");
    assert!(st2.queue.is_empty());
    assert_eq!(st2.id, id);
    assert_eq!(st2.heartbeat_day, "2026-12-29");

    // clock jitter backwards across midnight does not re-emit yesterday
    let jitter = view("2026-12-28", day1.now - 5);
    let st_jitter = plan(&st2, &jitter, &id2, "");
    assert!(st_jitter.queue.is_empty());
    assert_eq!(st_jitter.heartbeat_day, "2026-12-29");

    // next UTC day rolls over and emits exactly one heartbeat, still zero active events
    let day2 = view("2026-12-30", day1.now + 86400);
    let st3 = plan(&st2, &day2, &id2, "");
    assert_eq!(st3.queue.len(), 1);
    assert_eq!((st3.queue[0].e.as_str(), st3.queue[0].day.as_str()), ("heartbeat", "2026-12-30"));
    assert_eq!(st3.heartbeat_day, "2026-12-30");
    assert_eq!(st3.today, "");

    // duplicate heartbeat for same day in queue is deduplicated by tidy()
    let mut dup = st3.clone();
    dup.heartbeat_day.clear();
    let st4 = plan(&dup, &day2, &id2, "");
    assert_eq!(st4.queue.iter().filter(|e| e.e == "heartbeat" && e.day == "2026-12-30").count(), 1);

    // expiry after 7 days and queue cap (200) drop oldest daily events first
    let mut old_hb = st3.queue[0].clone(); old_hb.made = day2.now - WEEK - 1;
    let mut st_exp = st3.clone(); st_exp.queue = vec![old_hb];
    let st_exp = plan(&st_exp, &day2, &id2, "");
    assert!(st_exp.queue.is_empty(), "heartbeat older than 7 days expires");

    let mut st_cap = st3.clone();
    st_cap.queue = vec![Ev { e: "update".into(), day: "2026-12-29".into(), share: true, id: id.clone(), ver: "0.16.2".into(), prev: "0.16.1".into(), ch: "release".into(), os: "linux".into(), arch: "x64".into(), pow: String::new(), made: day2.now, held: false }];
    for i in 0..205u32 {
        let d = format!("2026-{:02}-{:02}", 1 + (i / 28), 1 + (i % 28));
        st_cap.queue.push(Ev { e: "heartbeat".into(), day: d, share: true, id: id.clone(), ver: "0.16.2".into(), prev: String::new(), ch: "release".into(), os: "linux".into(), arch: "x64".into(), pow: String::new(), made: day2.now, held: false });
    }
    let st_cap = plan(&st_cap, &day2, &id2, "");
    assert_eq!(st_cap.queue.len(), MAX_QUEUE);
    assert_eq!(st_cap.queue[0].e, "update", "cap drops oldest daily events before update");

    // legacy state.json without heartbeat_day deserializes cleanly and queues today's heartbeat
    let legacy: Tm = serde_json::from_str(&format!(r#"{{"id":"{id}","ver":"0.16.2","today":"2026-12-29","share":true,"reset":"0:","queue":[],"next":0,"busy":0,"seen":true}}"#)).unwrap();
    assert_eq!(legacy.heartbeat_day, "");
    let upgraded = plan(&legacy, &day1, &id2, "");
    assert_eq!(upgraded.id, id);
    assert_eq!(upgraded.queue.iter().map(|e| e.e.as_str()).collect::<Vec<_>>(), ["heartbeat"]);
}

#[test]
fn reset_rotates_id_and_emits_fresh_heartbeat_and_kill_switches_block_sending() {
    let id1 = uuid(&[11; 16]);
    let id2 = uuid(&[12; 16]);
    let v1 = view("2026-12-29", 1_798_502_400);
    let st1 = plan(&Tm::default(), &v1, &id1, "");
    let mut v2 = v1.clone(); v2.reset = "1:".into();
    let st2 = plan(&st1, &v2, &id2, "");
    assert_eq!(st2.id, id2);
    assert_eq!(st2.queue.iter().map(|e| (e.e.as_str(), e.id.as_str())).collect::<Vec<_>>(), [("install", id2.as_str()), ("heartbeat", id2.as_str())]);

    // kill switches close the gate (blocking install, active, heartbeat and usage alike)
    let clean_env = |_: &str| String::new();
    assert!(gate(&clean_env, false));
    assert!(!gate(&clean_env, true), "--sandbox");
    for (k, v) in [("DO_NOT_TRACK", "1"), ("BACKPLANE_TELEMETRY", "0"), ("BACKPLANE_TELEMETRY", "off"), ("CI", "true"), ("BACKPLANE_SANDBOX", "1")] {
        assert!(!gate(&|name| if name == k { v.into() } else { String::new() }, false), "{k}={v}");
    }
}

#[test]
fn active_allowlist_stays_limited_to_the_seven_ui_actions() {
    let allowed = ["turn.start", "thread.create", "bots.say", "bots.post", "project.new", "project.add", "thread.fork"];
    for m in allowed { assert!(human_method(m), "{m} must be allowlisted"); }
    for m in ["view.update", "view.open", "hello", "setting.set", "telemetry.notice", "telemetry.choice", "thread.list", "project.list", "heartbeat", "turn.stop", "bots.list"] {
        assert!(!human_method(m), "{m} must not trigger active");
    }
}

#[test]
fn ready_core_and_ready_heartbeat_separate_batches() {
    let id = uuid(&[13; 16]);
    let v = view("2026-12-29", 1_798_502_400);
    let mut st = plan(&Tm::default(), &v, &id, "2026-12-29");
    for e in st.queue.iter_mut().filter(|e| e.e == "install") { e.pow = "1".into(); }
    assert_eq!(ready_core(&st.queue, v.now).iter().map(|e| e.e.as_str()).collect::<Vec<_>>(), ["install", "active"]);
    assert_eq!(ready_heartbeat(&st.queue, v.now).iter().map(|e| e.e.as_str()).collect::<Vec<_>>(), ["heartbeat"]);
}

// ---- end to end: a hub, a loopback receiver ----

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// `ALLOWED`, `HUMAN` and the usage counters are process-wide, and a successful `thread.create` or `turn.start` on ANY hub in the binary (hub.rs) or a board counted anywhere feeds them while
/// sending is allowed, which these tests switch on. `SERIAL` only keeps this module's tests from each other, so a test that claims exact events runs in a process of its own, with nothing else
/// in it to touch them: the parent starts the binary again for that one test and judges its result.
fn alone(name: &str) -> bool {
    if std::env::var_os("BP_TELEMETRY_TEST_ALONE").is_some() { return false }
    let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", name, "--test-threads=1", "--nocapture"]).env("BP_TELEMETRY_TEST_ALONE", "1").output().unwrap();
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{name} on its own:\n{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    true
}
/// A receiver on 127.0.0.1 that checks the signature and answers `status`; keeps each accepted body.
/// If `reject_heartbeat` is set, any request containing `e == "heartbeat"` receives HTTP 400 (simulating an older receiver) and is not recorded as accepted.
struct Recv { port: u16, bodies: Arc<StdMutex<Vec<Value>>>, seen: Arc<StdMutex<Vec<(u16, Value)>>>, status: Arc<AtomicU64>, reject_heartbeat: Arc<AtomicBool> }
async fn receiver() -> Recv {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    let (bodies, seen, status, reject_heartbeat) = (Arc::new(StdMutex::new(vec![])), Arc::new(StdMutex::new(vec![])), Arc::new(AtomicU64::new(202)), Arc::new(AtomicBool::new(false)));
    let (b2, seen2, s2, rh2) = (bodies.clone(), seen.clone(), status.clone(), reject_heartbeat.clone());
    tokio::spawn(async move { loop {
        let Ok((mut sock, _)) = l.accept().await else { return };
        let (b3, seen3, s3, rh3) = (b2.clone(), seen2.clone(), s2.clone(), rh2.clone());
        tokio::spawn(async move {
            let mut buf = vec![]; let mut chunk = [0u8; 4096];
            let (head, body) = loop {
                let n = sock.read(&mut chunk).await.unwrap_or(0); if n == 0 { return } buf.extend_from_slice(&chunk[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..i]).to_string();
                    let len: usize = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                    while buf.len() < i + 4 + len { let n = sock.read(&mut chunk).await.unwrap_or(0); if n == 0 { break } buf.extend_from_slice(&chunk[..n]); }
                    break (head, String::from_utf8_lossy(&buf[i + 4..]).to_string());
                }
            };
            let h = |k: &str| head.lines().find_map(|l| { let (a, b) = l.split_once(':')?; a.trim().eq_ignore_ascii_case(k).then(|| b.trim().to_string()) }).unwrap_or_default();
            let ts: u64 = h("X-Backplane-Timestamp").parse().unwrap_or(0);
            let genuine = h("X-Backplane-Key") == "dev-test" && crate::net::sign::check(KEY, now_ms() / 1000, ts, &body, &h("X-Backplane-Signature")) && h("Content-Type") == "application/json";
            let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let has_hb = parsed["events"].as_array().map_or(false, |evs| evs.iter().any(|e| e["e"] == "heartbeat"));
            let code = if !genuine { 401 } else if rh3.load(Relaxed) && has_hb { 400 } else { s3.load(Relaxed) as u16 };
            if genuine { seen3.lock().unwrap().push((code, parsed.clone())); }
            if genuine && code == 202 { b3.lock().unwrap().push(parsed); }
            // A stalled server reads the request but neither commits nor replies.
            if code == 0 { let _ = sock.read(&mut chunk).await; return }
            let response = if code == 400 && !has_hb { r#"{"error":"timestamp"}"# } else { "{}" };
            let _ = sock.write_all(format!("HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).as_bytes()).await;
        });
    } });
    Recv { port, bodies, seen, status, reject_heartbeat }
}
fn tcfg(port: u16) -> Cfg { Cfg { url: format!("http://127.0.0.1:{port}/api/v1/events"), kid: "dev-test".into(), key: KEY.into(), channel: "dev".into() } }
async fn hub(name: &str) -> crate::hub::TestHub {
    let home = crate::plat::tmp::dir(&format!("tm-{name}"));
    open_version(home, "0.15.3").await
}
async fn open_version(home: crate::plat::tmp::TempDir, version: &str) -> crate::hub::TestHub {
    let h = Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: version.into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    h.register_rpc(Arc::new(tc::TelemetryRpc)); observe(&h); TEST_CAPABLE.store(true, Relaxed); tu::clear(); HUMAN.store(0, Relaxed);
    crate::hub::TestHub::new(h, home)
}
async fn set(h: &Arc<Hub>, kv: &[(&str, &str)]) { let evs: Vec<Value> = kv.iter().map(|(k, v)| json!({"$":"SettingSet","key":k,"value":v,"at":1})).collect(); h.commit_many(&evs).await.unwrap(); }
async fn call(h: &Arc<Hub>, m: &str, p: Value) -> Value { h.rpc_for(m).unwrap().call(h, &crate::api::Caller { gen: String::new(), client: 0 }, &json!(1), m, &p).await.remove(0) }
async fn project(h: &Arc<Hub>) { h.commit(&json!({"$":"ProjectCreated","id":"p1","title":"Secret Board Co","root":"/home/someone/secret-path","at":1})).await.unwrap(); }
fn sent_kinds(r: &Recv) -> Vec<String> { r.bodies.lock().unwrap().iter().flat_map(|b| b["events"].as_array().cloned().unwrap_or_default()).map(|e| e["e"].as_str().unwrap_or("").to_string()).collect() }

#[tokio::test] async fn a_new_install_that_turns_it_off_in_setup_sends_nothing() {
    let _g = SERIAL.lock().await; let r = receiver().await; let h = hub("new-off").await; let c = tcfg(r.port);
    set(&h, &[("onboard.step", "welcome")]).await;
    let st = crate::state::State::new();
    let ob = crate::present::onboard::act(&st, "h", &json!({"rid":1}), &json!({}), &crate::present::onboard::Client { phone: false, os: "linux".into(), launcher: false }, "/h", "ob-usage", "off").unwrap();
    for cmd in &ob.cmds { let t: Value = serde_json::from_str(cmd["text"].as_str().unwrap()).unwrap(); let (k, v) = (t["p"]["key"].as_str().unwrap(), t["p"]["value"].as_str().unwrap());
        if tc::reserved(k) { tc::legacy(&h, &json!(1), k, v).await; } else { set(&h, &[(k, v)]).await; } }
    call(&h, "telemetry.notice.act", json!({"action":"setup"})).await; set(&h, &[("onboard.done", "1")]).await;
    for _ in 0..3 { job(&h, &c).await; }
    assert!(r.bodies.lock().unwrap().is_empty()); assert!(!dir(&h.cfg.home).join("state.json").exists()); assert!(tc::offer(&h).await.is_null());
    assert_eq!(h.setting("telemetry.share").await.as_deref(), Some("off"));
}
#[tokio::test] async fn an_existing_install_with_an_explicit_off_stays_off_and_sends_nothing() {
    let _g = SERIAL.lock().await; let r = receiver().await; let h = hub("existing-off").await; let c = tcfg(r.port);
    set(&h, &[("onboard.done", "1"), ("telemetry.share", "off"), ("telemetry.asked", "1"), ("telemetry.usage.asked", "0")]).await; project(&h).await;
    assert!(tc::offer(&h).await.is_null(), "no notice: Off is the answer");
    call(&h, "telemetry.notice.act", json!({"token": tc::NOTICE_TOKEN, "action": "shown"})).await; assert_eq!(h.setting(tc::NOTICE).await.unwrap_or_default(), "", "a notice that is not out records nothing");
    call(&h, "telemetry.notice.act", json!({"action": "setup"})).await; // even a disclosure recorded later never flips an Off
    for _ in 0..3 { job(&h, &c).await; }
    assert!(r.bodies.lock().unwrap().is_empty()); assert!(!dir(&h.cfg.home).join("state.json").exists());
    // an older decline in setup is the same
    let h2 = hub("existing-declined").await; set(&h2, &[("onboard.done", "1"), ("onboard.usage", "off"), (tc::NOTICE, "shown")]).await;
    job(&h2, &c).await; assert!(r.bodies.lock().unwrap().is_empty());
}
#[tokio::test] async fn the_outbox_survives_a_restart_and_is_replayed_once() {
    if alone("settings::telemetry_send::tests::the_outbox_survives_a_restart_and_is_replayed_once") { return }
    let _g = SERIAL.lock().await; let r = receiver().await; let h = hub("replay").await; let c = tcfg(r.port);
    set(&h, &[("onboard.done", "1"), (tc::NOTICE, "chosen")]).await;
    r.status.store(503, Relaxed); ALLOWED.store(true, Relaxed); human(); job(&h, &c).await;
    let st = load_state(&h.cfg.home).unwrap(); assert_eq!(st.queue.iter().map(|e| e.e.as_str()).collect::<Vec<_>>(), ["install", "active", "heartbeat"]); assert!(st.next > now_ms() / 1000);
    // a receiver down: nothing sent again before the backoff
    r.status.store(202, Relaxed); job(&h, &c).await; assert!(r.bodies.lock().unwrap().is_empty());
    // "restart": the in-memory state goes; the file is all that is left (the backoff is let lapse)
    let mut st = load_state(&h.cfg.home).unwrap(); st.next = 0; write_private(&h.cfg.home, "state.json", &serde_json::to_string(&st).unwrap()).unwrap(); write_private(&h.cfg.home, "state.backup.json", &serde_json::to_string(&st).unwrap()).unwrap(); HUMAN.store(0, Relaxed);
    job(&h, &c).await; job(&h, &c).await;
    assert_eq!(sent_kinds(&r), ["install", "active", "heartbeat"], "each queued event once, the outbox's own"); assert!(load_state(&h.cfg.home).unwrap().queue.is_empty());
    let id = load_state(&h.cfg.home).unwrap().id;
    assert_eq!(r.bodies.lock().unwrap().len(), 2, "core batch first, heartbeat in its own separate batch");
    assert!(r.bodies.lock().unwrap().iter().flat_map(|b| b["events"].as_array().unwrap()).all(|e| e["id"] == id.as_str()));
}
#[tokio::test] async fn nothing_but_the_documented_fields_and_numbers_ever_leaves() {
    if alone("settings::telemetry_send::tests::nothing_but_the_documented_fields_and_numbers_ever_leaves") { return }
    let _g = SERIAL.lock().await; let r = receiver().await; let h = hub("content").await; let c = tcfg(r.port);
    set(&h, &[("onboard.done", "1"), (tc::NOTICE, "shown")]).await;
    job(&h, &c).await; // registered
    project(&h).await;
    h.commit_many(&[json!({"$":"ThreadCreated","id":"t-secret","project":"p1","title":"My Secret Thread Title","at":1}),
        json!({"$":"MessagePosted","thread":"t-secret","msg":"m1","role":"user","text":"PROMPT-CONTENT-sk-ant-api03-SECRETKEY /home/someone/secret-path/board.kicad_pcb","at":1}),
        json!({"$":"MessagePosted","thread":"t-secret","msg":"m2","role":"assistant","text":"ASSISTANT-CONTENT","at":1}),
        json!({"$":"MessagePosted","thread":"L1~t9","msg":"m3","role":"user","text":"mirrored","at":1}),
        json!({"$":"MailPosted","id":"mail-1","conv":"c","from":"bot:Secret Bot Name","to":"thread:t-secret","kind":"note","ref":"","want":"","head":"SECRET-HEAD","size":3,"at":1}),
        json!({"$":"MailPosted","id":"mail-1","conv":"c","from":"bot:Secret Bot Name","to":"thread:t-secret","kind":"note","ref":"","want":"","head":"SECRET-HEAD","size":3,"at":1}),
        json!({"$":"BotWoke","bot":"Secret Bot Name","hop":0,"at":1}),
        json!({"$":"TurnUsage","thread":"t-secret","provider":"claude","model":"claude-secret-model","key":"k","input":10,"cread":20,"cwrite":30,"output":40,"reasoning":5,"cost":99,"known":"irwo","basis":"b","at":1})]).await.unwrap();
    tu::bump(tu::BOARDS_CREATED, 1); tu::bump(tu::BOARDS_ORDERED, 1);
    human(); job(&h, &c).await;
    let all: String = r.bodies.lock().unwrap().iter().map(|b| b.to_string()).collect();
    for bad in ["Secret", "SECRET", "CONTENT", "secret-path", "kicad_pcb", "sk-ant", "claude", "t-secret", "mail-1", "p1", "/home", KEY, "cost", "reasoning", "mirrored"] { assert!(!all.contains(bad), "{bad} leaked: {all}") }
    let allowed_ev: std::collections::HashSet<&str> = ["e", "day", "id", "share", "ver", "prev", "ch", "os", "arch", "pow", "counts"].into();
    for b in r.bodies.lock().unwrap().iter() {
        assert_eq!(b.as_object().unwrap().keys().collect::<Vec<_>>(), ["v", "ts", "nonce", "events"]);
        for e in b["events"].as_array().unwrap() { for k in e.as_object().unwrap().keys() { assert!(allowed_ev.contains(k.as_str()), "{k}") } }
    }
    let usage: Vec<Value> = r.bodies.lock().unwrap().iter().flat_map(|b| b["events"].as_array().cloned().unwrap_or_default()).filter(|e| e["e"] == "usage").collect();
    assert_eq!(usage.len(), 1); let n = &usage[0]["counts"];
    assert_eq!([&n["threads_created"], &n["user_messages"], &n["assistant_messages"], &n["bot_messages"], &n["bot_wakes"], &n["input_tokens"], &n["cache_read_tokens"], &n["cache_write_tokens"], &n["output_tokens"], &n["usage_turns"], &n["boards_created"], &n["boards_ordered"]].map(|v| v.as_u64().unwrap()),
        [1, 1, 1, 1, 1, 10, 20, 30, 40, 1, 1, 1], "one mail id counts once; a mirrored thread counts nothing");
    // an unchanged snapshot is not sent again
    job(&h, &c).await; assert_eq!(r.bodies.lock().unwrap().iter().flat_map(|b| b["events"].as_array().cloned().unwrap_or_default()).filter(|e| e["e"] == "usage").count(), 1);
}

// ---- a 0.14 Off an import before 0.16.1 lost (import014/telemetry.rs) ----

/// A 0.14 home whose log ends with these settings, in its own temp folder.
fn old_014(name: &str, kv: &[(&str, &str)]) -> crate::plat::tmp::TempDir {
    let d = crate::plat::tmp::dir(&format!("tm-old-{name}"));
    let mut log = String::from("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"Board\",\"root\":\"/x\",\"at\":1}\n");
    for (k, v) in kv { log.push_str(&json!({"$":"SettingSet","key":k,"value":v,"at":2}).to_string()); log.push('\n'); }
    std::fs::write(d.join("events.jsonl"), log).unwrap(); d
}
/// What Settings, Privacy shows as selected: On or Off.
fn privacy_on(h: &Hub, st: &tc::State) -> bool {
    let _ = h; let mut s = crate::state::State::new();
    for (k, v) in [("telemetry.share", &st.share), ("telemetry.asked", &st.asked), ("telemetry.usage.asked", &st.usage_asked), ("onboard.usage", &st.onboard_usage), (tc::NOTICE, &st.notice)] { s.settings.insert(k.into(), v.clone()); }
    let v = crate::present::settings::view(&s, &json!({"drafts": {"@settings.page": "privacy"}}), &json!({}));
    let row = v["rows"].as_array().unwrap().iter().find(|r| r["buttons"].as_array().map_or(false, |b| b.iter().any(|x| x["action"] == "telemetry-on"))).cloned().unwrap();
    assert_ne!(row["buttons"][0]["on"], row["buttons"][1]["on"]); row["buttons"][0]["on"] == true
}
/// A home 0.15.x or 0.16.0 imported from `old`: the result recorded, setup done, the project here, the 0.14 choice not.
async fn imported_from(h: &Arc<Hub>, old: &std::path::Path) {
    let done = json!({"state":"done","from":old.to_string_lossy(),"counts":{},"at":1}).to_string();
    set(h, &[(crate::import014::DONE, &done), ("onboard.done", "1")]).await; project(h).await;
}

#[tokio::test] async fn an_imported_home_that_lost_its_0_14_off_gets_it_back_before_anything_is_sent() {
    let _g = SERIAL.lock().await; let r = receiver().await; let c = tcfg(r.port);
    let old = old_014("off", &[("telemetry.share", "off"), ("telemetry.asked", "1"), ("telemetry.usage.asked", "0"), ("telemetry.choice.revision", "1")]);
    // the notice untouched, and the notice already drawn under 0.16.0 (it may send then): either way the first pass restores Off and sends nothing
    for (n, notice) in [("lost-off", ""), ("lost-off-shown", "shown")] {
        let h = hub(n).await; imported_from(&h, &old).await; if !notice.is_empty() { set(&h, &[(tc::NOTICE, notice)]).await; }
        assert!(privacy_on(&h, &tc::state(&h).await), "the bug: the 0.14 Off is On here");
        for _ in 0..3 { job(&h, &c).await; }
        assert!(r.bodies.lock().unwrap().is_empty(), "{n}: nothing sent"); assert!(!dir(&h.cfg.home).join("state.json").exists(), "{n}: no id, no outbox");
        let s = tc::state(&h).await; assert!(tc::off(&s.share, &s.usage_asked, &s.onboard_usage), "{n}: {s:?}");
        assert_eq!((s.share.as_str(), s.asked.as_str(), s.usage_asked.as_str()), ("off", "1", "0"), "{n}: the same as Settings' Off");
        assert!(!privacy_on(&h, &s), "{n}: Settings, Privacy shows Off"); assert!(tc::offer(&h).await.is_null(), "{n}: no notice");
        assert_eq!(h.setting(crate::import014::telemetry::MENDED).await.as_deref(), Some("off"));
        assert_eq!(crate::import014::telemetry::mend(&h).await, "", "{n}: once");
    }
}

#[test]
fn state_survives_partial_writes_corruption_and_concurrent_readers() {
    let home = crate::plat::tmp::dir("tm-durable");
    let st = Tm { id: uuid(&[1; 16]), ..Default::default() };
    let data = serde_json::to_string(&st).unwrap();
    for name in ["state.json", "state.backup.json"] { write_private(&home, name, &data).unwrap(); }
    let file = dir(&home).join("state.json");
    std::fs::write(dir(&home).join(".state.json.tmp"), "{").unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| for _ in 0..20 { write_private(&home, "state.json", &data).unwrap(); });
        for _ in 0..100 {
            assert_eq!(serde_json::from_slice::<Tm>(&std::fs::read(&file).unwrap()).unwrap(), st);
        }
    });
    std::fs::write(&file, "{").unwrap();
    assert_eq!(load_state(&home).unwrap(), st);
    std::fs::remove_file(&file).unwrap();
    assert_eq!(load_state(&home).unwrap(), st);
    std::fs::create_dir(&file).unwrap();
    assert!(load_state(&home).is_err());
    std::fs::remove_dir(&file).unwrap();
    write_private(&home, "state.backup.json", "{}").unwrap();
    assert!(load_state(&home).is_err());
    forget(&home);
    assert_eq!(load_state(&home).unwrap(), Tm::default());
}

#[tokio::test]
async fn failed_persistence_sends_nothing_and_a_replacement_id_never_inherits_usage() {
    if alone("settings::telemetry_send::tests::failed_persistence_sends_nothing_and_a_replacement_id_never_inherits_usage") { return }
    let _g = SERIAL.lock().await;
    let r = receiver().await;
    let h = hub("replacement").await;
    let c = tcfg(r.port);
    let home = &h.cfg.home;
    set(&h, &[(tc::NOTICE, "chosen")]).await;
    let d = private_dir(home).unwrap();
    std::fs::create_dir(d.join("state.backup.json")).unwrap();
    job(&h, &c).await;
    assert!(sent_kinds(&r).is_empty());
    std::fs::remove_dir(d.join("state.backup.json")).unwrap();
    job(&h, &c).await;
    let id = load_state(home).unwrap().id;
    tu::count(&[json!({"$":"ThreadCreated","id":"t"})], now_ms()/1000 - 86400);
    job(&h, &c).await;
    assert_eq!(sent_kinds(&r), ["install", "heartbeat", "usage"]);
    std::fs::remove_file(d.join("state.json")).unwrap();
    job(&h, &c).await;
    assert_eq!(load_state(home).unwrap().id, id);
    for f in ["state.json", "state.backup.json"] { std::fs::remove_file(d.join(f)).unwrap(); }
    job(&h, &c).await;
    assert_ne!(load_state(home).unwrap().id, id);
    assert_eq!(sent_kinds(&r), ["install", "heartbeat", "usage", "install", "heartbeat"]);
}

#[tokio::test]
async fn running_hub_emits_daily_heartbeat_with_zero_ui_actions_and_rolls_over() {
    if alone("settings::telemetry_send::tests::running_hub_emits_daily_heartbeat_with_zero_ui_actions_and_rolls_over") { return }
    let _g = SERIAL.lock().await; let r = receiver().await; let h = hub("hb-daily").await; let c = tcfg(r.port);
    // uncompleted onboarding (no notice recorded yet): sends nothing
    set(&h, &[("onboard.step", "welcome")]).await;
    job(&h, &c).await;
    assert!(r.bodies.lock().unwrap().is_empty(), "uncompleted onboarding sends no heartbeat");
    assert!(!dir(&h.cfg.home).join("state.json").exists());

    // onboarding completed with telemetry allowed, zero UI actions
    call(&h, "telemetry.notice.act", json!({"action": "setup"})).await;
    set(&h, &[("onboard.done", "1")]).await;
    job(&h, &c).await;
    job(&h, &c).await; // second pass same UTC day must not duplicate heartbeat
    assert_eq!(sent_kinds(&r), ["install", "heartbeat"], "zero UI actions => install + one heartbeat, no active");
    {
        let bodies = r.bodies.lock().unwrap();
        assert_eq!(bodies.len(), 2, "install and heartbeat go in separate requests");
        assert_eq!(bodies[0]["events"].as_array().unwrap().len(), 1);
        assert_eq!(bodies[0]["events"][0]["e"], "install");
        assert_eq!(bodies[1]["events"].as_array().unwrap().len(), 1);
        let hb = &bodies[1]["events"][0];
        assert_eq!(hb["e"], "heartbeat");
        assert_eq!(hb.as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(), ["e", "day", "id", "share", "ver", "ch", "os", "arch"]);
        assert_eq!(hb["share"], true);
    }

    // simulate UTC day rollover by rewinding persisted heartbeat_day to yesterday
    let mut st = load_state(&h.cfg.home).unwrap();
    st.heartbeat_day = day_of(now_ms() / 1000 - 86400);
    let data = serde_json::to_string(&st).unwrap();
    write_private(&h.cfg.home, "state.json", &data).unwrap();
    write_private(&h.cfg.home, "state.backup.json", &data).unwrap();
    job(&h, &c).await;
    job(&h, &c).await;
    assert_eq!(sent_kinds(&r), ["install", "heartbeat", "heartbeat"], "next UTC day sends one more heartbeat, still no active");

    // reset-id rotates identity and emits fresh install + heartbeat under new id
    let old_id = load_state(&h.cfg.home).unwrap().id;
    set(&h, &[("telemetry.reset", "1")]).await;
    job(&h, &c).await;
    let new_id = load_state(&h.cfg.home).unwrap().id;
    assert_ne!(new_id, old_id);
    assert_eq!(sent_kinds(&r), ["install", "heartbeat", "heartbeat", "install", "heartbeat"]);
    let last_hb = r.bodies.lock().unwrap().last().unwrap()["events"][0].clone();
    assert_eq!(last_hb["e"], "heartbeat");
    assert_eq!(last_hb["id"], new_id.as_str());

    // opt-out clears everything and sends nothing further
    set(&h, &[("telemetry.share", "off")]).await;
    let before = r.bodies.lock().unwrap().len();
    job(&h, &c).await;
    assert_eq!(r.bodies.lock().unwrap().len(), before);
    assert!(!dir(&h.cfg.home).join("state.json").exists());
}

#[tokio::test]
async fn older_receiver_rejecting_heartbeat_never_costs_install_update_active_or_usage() {
    if alone("settings::telemetry_send::tests::older_receiver_rejecting_heartbeat_never_costs_install_update_active_or_usage") { return }
    let _g = SERIAL.lock().await; let r = receiver().await; let h = hub("hb-compat").await; let c = tcfg(r.port);
    r.reject_heartbeat.store(true, Relaxed);
    set(&h, &[("onboard.done", "1"), (tc::NOTICE, "chosen")]).await;

    // 1. Fresh install + UI action: install & active arrive together (202), heartbeat gets 400 in its own batch without backoff
    ALLOWED.store(true, Relaxed);
    human();
    job(&h, &c).await;
    assert_eq!(sent_kinds(&r), ["install", "active"], "heartbeat 400 never drops or delays install or active");
    {
        let seen = r.seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "two separate HTTP requests: core, then heartbeat");
        assert_eq!(seen[0].0, 202);
        assert_eq!(seen[0].1["events"].as_array().unwrap().iter().map(|e| e["e"].as_str().unwrap()).collect::<Vec<_>>(), ["install", "active"]);
        assert_eq!(seen[1].0, 400);
        assert_eq!(seen[1].1["events"].as_array().unwrap().iter().map(|e| e["e"].as_str().unwrap()).collect::<Vec<_>>(), ["heartbeat"]);
    }
    let st = load_state(&h.cfg.home).unwrap();
    assert!(st.queue.is_empty(), "rejected heartbeat was consumed");
    assert_eq!(st.next, 0, "permanent 400 on heartbeat must not trigger backoff");

    // 2. Version upgrade + next day UI action + usage: update & active (202), heartbeat (400), usage (202) in three separate batches
    let mut prev = st.clone();
    prev.ver = "0.15.2".into();
    prev.today = day_of(now_ms() / 1000 - 86400);
    prev.heartbeat_day = day_of(now_ms() / 1000 - 86400);
    let data = serde_json::to_string(&prev).unwrap();
    write_private(&h.cfg.home, "state.json", &data).unwrap();
    write_private(&h.cfg.home, "state.backup.json", &data).unwrap();
    human();
    tu::count(&[json!({"$": "ThreadCreated", "id": "t1"})], now_ms() / 1000);
    job(&h, &c).await;
    assert_eq!(sent_kinds(&r), ["install", "active", "update", "active", "usage"], "update, active, and usage succeed despite heartbeat 400");
    {
        let seen = r.seen.lock().unwrap();
        assert_eq!(seen.len(), 5, "core, heartbeat(400), then update+active, heartbeat(400), usage");
        assert_eq!(seen[2].0, 202);
        assert_eq!(seen[3].0, 400);
        assert_eq!(seen[3].1["events"].as_array().unwrap().iter().map(|e| e["e"].as_str().unwrap()).collect::<Vec<_>>(), ["heartbeat"]);
        assert_eq!(seen[4].0, 202);
        assert_eq!(seen[4].1["events"].as_array().unwrap().iter().map(|e| e["e"].as_str().unwrap()).collect::<Vec<_>>(), ["usage"]);
    }
}

#[test]
fn wire_dates_are_calendar_days_in_the_receivers_window() {
    let now = 1_709_251_200; // 2024-03-01 UTC
    assert_eq!(day_of(now), "2024-03-01");
    let v = view("2024-03-01", now);
    let id = uuid(&[7; 16]);
    let days = ["2024-02-22", "2024-02-23", "2024-02-29", "2024-02-30", "2024-03-02", "2024-03-03"];
    let q: Vec<_> = days.iter().map(|day| ev("active", "", &v, &id, day)).collect();
    let batch = batch(&ready_core(&q, now));
    assert_eq!(batch.iter().map(|e| e.day.as_str()).collect::<Vec<_>>(), ["2024-02-23", "2024-02-29", "2024-03-02"]);
    assert!(!receiver_day("2024-03-02", now, true));
    assert!(!receiver_day("2024-02-30", now, true));
}

#[tokio::test]
async fn outage_retries_all_four_once_across_upgrade_and_restart() {
    if alone("settings::telemetry_send::tests::outage_retries_all_four_once_across_upgrade_and_restart") { return }
    let mut now = 1_798_502_400; // Start at UTC midnight so retries stay on the same day.
    let r = receiver().await;
    let c = tcfg(r.port);
    let h = open_version(crate::plat::tmp::dir("tm-outage"), "0.17.2").await;
    set(&h, &[(tc::NOTICE, "chosen")]).await;
    // Seed a damaged saved proof. A syntactically valid "0" would receive
    // 202 from the service but leave the entire installation unverified.
    let mut v = view(&day_of(now), now);
    v.ver = h.cfg.version.clone();
    v.ch = c.channel.clone();
    let mut queued = plan(&Tm::default(), &v, &uuid(&[0; 16]), "");
    queued.queue[0].pow = "0".into();
    assert!(!pow_ok(&queued.id, "0", POW_BITS));
    write_private(&h.cfg.home, "state.json", &serde_json::to_string(&queued).unwrap()).unwrap();
    r.status.store(503, Relaxed);
    job_with_clock(&h, &c, || now).await;
    let first = load_state(&h.cfg.home).unwrap();
    assert_eq!(first.id, queued.id);
    assert!(pow_ok(&first.id, &first.queue[0].pow, POW_BITS));
    assert_eq!(first.next, now + 3600);
    assert_eq!(r.seen.lock().unwrap()[0].0, 503);
    drop(h.hub);
    let h = open_version(h._tmp, "0.17.3").await;
    HUMAN.store(now, Relaxed);
    job_with_clock(&h, &c, || now).await;
    let home = &h.cfg.home;
    let pending = load_state(home).unwrap();
    assert_eq!(pending.queue.iter().map(|e| e.e.as_str()).collect::<Vec<_>>(), ["install", "heartbeat", "update", "active"]);
    assert_eq!(pending.next, first.next);
    assert_eq!(r.seen.lock().unwrap().len(), 1, "backoff persisted");
    // A bound but non-listening socket reserves a refused port.
    let refused = tokio::net::TcpSocket::new_v4().unwrap();
    refused.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    assert_eq!(load_state(home).unwrap().next, now + 3600);
    now += 3600;
    job_with_clock(&h, &tcfg(refused.local_addr().unwrap().port()), || now).await;
    assert_eq!(load_state(home).unwrap().queue, pending.queue);
    for code in [503, 0, 400] { // server unavailable, curl timeout, clock skew
        assert_eq!(load_state(home).unwrap().next, now + 3600);
        now += 3600;
        r.status.store(code, Relaxed);
        HUMAN.store(now, Relaxed);
        job_with_clock(&h, &c, || now).await;
        assert_eq!(r.seen.lock().unwrap().last().unwrap().0, code as u16);
        assert_eq!(load_state(home).unwrap().queue, pending.queue);
        assert!(sent_kinds(&r).is_empty());
    }
    assert_eq!(load_state(home).unwrap().next, now + 3600);
    now += 3600;
    r.status.store(202, Relaxed);
    job_with_clock(&h, &c, || now).await;
    drop(h.hub);
    let h = open_version(h._tmp, "0.17.3").await;
    for _ in 0..2 { HUMAN.store(now, Relaxed); job_with_clock(&h, &c, || now).await; }
    let final_state = load_state(&h.cfg.home).unwrap();
    assert_eq!(first.id, final_state.id);
    assert!(final_state.queue.is_empty());
    assert_eq!(sent_kinds(&r), ["install", "update", "active", "heartbeat"]);
    let seen = r.seen.lock().unwrap();
    assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), [503, 503, 0, 400, 202, 202]);
    assert_eq!(seen.iter().map(|s| s.1["nonce"].as_str().unwrap()).collect::<std::collections::HashSet<_>>().len(), seen.len());
    let accepted: Vec<Value> = seen.iter().filter(|s| s.0 == 202).flat_map(|s| s.1["events"].as_array().unwrap().clone()).collect();
    assert!(accepted.iter().all(|e| e["id"] == first.id));
    assert!(pow_ok(&first.id, accepted[0]["pow"].as_str().unwrap(), POW_BITS));
    assert_eq!(accepted[1]["prev"], "0.17.2");
    assert_eq!(accepted[1]["ver"], "0.17.3");
    for e in pending.queue { assert_eq!(accepted.iter().filter(|v| **v == ev_json(&e)).count(), 1); }
}

#[tokio::test]
async fn legacy_install_id_survives_every_upgrade_and_backup_recovery() {
    if alone("settings::telemetry_send::tests::legacy_install_id_survives_every_upgrade_and_backup_recovery") { return }
    for marker in [None, Some(""), Some("0"), Some("0:")] {
        let r = receiver().await;
        let c = tcfg(r.port);
        let id = uuid(&[41; 16]);
        let mut home = crate::plat::tmp::dir("tm-versions");
        let mut legacy = json!({"id":id,"share":true,"ver":"0.17.2","today":"","queue":[],"busy":0,"next":0,"seen":true});
        if let Some(reset) = marker { legacy["reset"] = json!(reset); }
        write_private(&home, "state.json", &legacy.to_string()).unwrap();
        let mut versions = vec!["0.17.2", "0.17.3", "0.17.4", "0.17.5"];
        if versions.last().copied() != Some(crate::build_version::VERSION) { versions.push(crate::build_version::VERSION); }
        for (i, version) in versions.iter().enumerate() {
            if i == 2 { std::fs::remove_file(dir(&home).join("state.json")).unwrap(); }
            let h = open_version(home, version).await;
            if i == 0 { set(&h, &[(tc::NOTICE, "chosen")]).await; }
            job(&h, &c).await;
            job(&h, &c).await;
            drop(h.hub);
            home = h._tmp;
            for name in ["state.json", "state.backup.json"] {
                let st: Tm = serde_json::from_slice(&std::fs::read(dir(&home).join(name)).unwrap()).unwrap();
                assert_eq!(st.id, id);
                assert_eq!(st.ver, *version);
                assert!(st.queue.is_empty());
            }
        }
        let bodies = r.bodies.lock().unwrap();
        let events: Vec<_> = bodies.iter().flat_map(|b| b["events"].as_array().unwrap()).collect();
        assert!(events.iter().all(|e| e["id"] == id && e["e"] != "install"));
        let updates: Vec<_> = events.iter().filter(|e| e["e"] == "update").collect();
        assert_eq!(updates.len(), versions.len() - 1);
        for (update, pair) in updates.iter().zip(versions.windows(2)) {
            assert_eq!(update["prev"], pair[0]);
            assert_eq!(update["ver"], pair[1]);
        }
    }
}
