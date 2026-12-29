//! The driver against a stand-in helper (a shell script that answers each request line and announces a frame on `open`): no Chrome.
use super::*;
use crate::{hub::{Cfg, Hub}, presenter::Canned};

const STANDIN: &str = r#"#!/bin/sh
# stand-in backplane-browser: echoes each request line back in result.line; "open" also announces a frame; "big" answers a screenshot
while IFS= read -r l; do
  printf '%s\n' "$l" >> "$(dirname "$0")/standin.log"
  id=$(printf '%s' "$l" | sed 's/.*"id":\([0-9]*\).*/\1/')
  esc=$(printf '%s' "$l" | sed 's/\\/\\\\/g; s/"/\\"/g')
  case "$l" in
    *'"op":"open"'*) printf '{"event":"frame","page":"t1","n":3}\n' ;;
  esac
  case "$l" in
    *'"op":"snapshot"'*) printf '{"id":%s,"ok":true,"result":{"url":"u","screenshot":{"data":"QUJD","mimeType":"image/png"}}}\n' "$id" ;;
    *'"op":"evaluate"'*) printf '{"id":%s,"ok":false,"error":"boom"}\n' "$id" ;;
    *'"op":"die"'*) exit 3 ;;
    *) printf '{"id":%s,"ok":true,"result":{"line":"%s"}}\n' "$id" "$esc" ;;
  esac
done
"#;

static BROWSER_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) async fn hub_with_helper(name: &str) -> (Arc<Hub>, crate::plat::tmp::TempDir) {
    let d = crate::plat::tmp::dir(&format!("br-{name}"));
    let exe = d.join("backplane-browser"); crate::plat::tmp::exe(&exe, STANDIN);
    let mut log = String::from("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"f\",\"root\":\"/tmp\",\"at\":1700000000}\n");
    for t in ["t1", "t2", "b1", "b2", "b9"] { log += &format!("{{\"$\":\"ThreadCreated\",\"id\":\"{t}\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000001}}\n"); }
    std::fs::write(d.join("events.jsonl"), log).unwrap();
    std::fs::write(d.join("token"), "roottoken").unwrap(); // a hub without one refuses every request
    let hub = Hub::start(Cfg { home: d.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    // the helper is found when the driver starts: the variable and the start are one step, or a parallel test would give this hub its own helper
    { let _g = BROWSER_ENV_LOCK.lock().unwrap(); std::env::set_var("BACKPLANE_BROWSER", &exe); super::super::start(hub.clone()); }
    (hub, d)
}
fn text(body: &Value) -> String { body["$content"][0]["text"].as_str().unwrap().to_string() }

#[tokio::test] async fn a_preview_call_goes_to_the_helper_on_the_threads_own_page_and_arguments_cannot_change_the_page() {
    let (hub, _d) = hub_with_helper("page").await;
    let (ok, body) = preview(&hub, "t1", "preview_navigate", &json!({"url":"example.com","page":"someone-else","__desktopActor":"person"})).await;
    assert!(ok, "{body}"); let line: Value = serde_json::from_str(&text(&body)).unwrap(); let req: Value = serde_json::from_str(line["line"].as_str().unwrap()).unwrap();
    assert_eq!((req["op"].as_str(), req["page"].as_str(), req["url"].as_str()), (Some("navigate"), Some("t1"), Some("example.com")));
    assert!(req.get("__desktopActor").is_none(), "the actor mark is the dispatcher's, never an argument's");
}
#[tokio::test] async fn while_the_person_drives_the_agents_calls_never_reach_the_helper() {
    let (hub, _d) = hub_with_helper("drive").await; let b = get(&hub).unwrap();
    assert!(b.set_drive("t1", "takeover").await);
    // refused only after it waited TURN_WAIT for the page
    tokio::time::pause(); let from = tokio::time::Instant::now();
    let (ok, body) = preview(&hub, "t1", "preview_click", &json!({"x":1,"y":2})).await; assert!(!ok); assert_eq!(text(&body), REFUSAL);
    assert!(from.elapsed() >= TURN_WAIT); tokio::time::resume();
    assert!(b.st.lock().await.input.is_none(), "the helper was never started for it");
    b.set_drive("t1", "").await; let (ok, _) = preview(&hub, "t1", "preview_click", &json!({"x":1,"y":2})).await; assert!(ok);
    // a recording has no such end: refused at once
    assert!(b.set_drive("t1", "teach").await); let from = tokio::time::Instant::now();
    let (ok, body) = preview(&hub, "t1", "preview_click", &json!({"x":1,"y":2})).await; assert!(!ok); assert_eq!(text(&body), REFUSAL_TEACH);
    assert!(from.elapsed() < TURN_WAIT / 2);
}
#[tokio::test] async fn a_helper_that_dies_fails_the_waiting_call_and_is_started_again_for_the_next() {
    let (hub, _d) = hub_with_helper("die").await; let b = get(&hub).unwrap();
    let line = b.ask("t1", "die", &json!({})).await; assert!(line.contains("\"ok\":false"), "{line}");
    let line = b.ask("t1", "status", &json!({})).await; assert!(line.contains("\"ok\":true"), "{line}");
}

#[tokio::test] async fn arguments_cannot_choose_the_op_or_the_id() {
    let (hub, _d) = hub_with_helper("inject").await;
    let (ok, body) = preview(&hub, "t1", "preview_status", &json!({"op":"close","id":1,"type":"evaluate","method":"x","path":"/tmp/x"})).await;
    assert!(ok, "{body}"); let line: Value = serde_json::from_str(&text(&body)).unwrap(); let req: Value = serde_json::from_str(line["line"].as_str().unwrap()).unwrap();
    assert_eq!(req["op"], "status"); assert!(req.get("type").is_none() && req.get("method").is_none());
    let m = paged("t1", &json!({"op":"close","id":1,"type":"a","method":"b","keep":2}), true); assert_eq!(m.len(), 2); assert!(m.contains_key("page") && m.contains_key("keep"));
}

#[test] fn browser_idle_policy_respects_env_and_active_leases() {
    assert_eq!(idle_timeout_from(None), Some(Duration::from_secs(DEFAULT_IDLE_SECS)));
    assert_eq!(idle_timeout_from(Some("120")), Some(Duration::from_secs(120)));
    assert_eq!(idle_timeout_from(Some("0")), None);
    let now = std::time::Instant::now();
    let idle = Duration::from_secs(60);
    let mut st = St::default();
    assert!(!Browser::can_reap_idle(&st, now, idle), "no running helper");
    let (tx, _rx) = mpsc::channel(1);
    st.input = Some(tx);
    st.last_active = Some(now - Duration::from_secs(120));
    assert!(Browser::can_reap_idle(&st, now, idle), "idle helper with no pending/drive/watchers is reapable");
    // Pending call blocks reaping
    st.pending.insert(1, oneshot::channel().0);
    assert!(!Browser::can_reap_idle(&st, now, idle), "pending call blocks reap");
    st.pending.clear();
    // Active teach/takeover drive blocks reaping
    st.drive.insert("t1".into(), "takeover".into());
    assert!(!Browser::can_reap_idle(&st, now, idle), "active drive blocks reap");
    st.drive.clear();
    // Recent phone screencast or remote watcher blocks reaping
    st.cast.insert("t1".into(), now - Duration::from_secs(2));
    assert!(!Browser::can_reap_idle(&st, now, idle), "recent cast blocks reap");
    st.cast.clear();
    st.far_watchers.insert(("t1".into(), "peer".into()), (now - Duration::from_secs(2), None));
    assert!(!Browser::can_reap_idle(&st, now, idle), "recent far watcher blocks reap");
    st.far_watchers.clear();
    // Recent activity blocks reaping
    st.last_active = Some(now - Duration::from_secs(5));
    assert!(!Browser::can_reap_idle(&st, now, idle), "recent activity blocks reap");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn browser_idle_reap_and_stop_kill_entire_process_group() {
    use crate::agents::proc::gone as proc_gone;
    let d = crate::plat::tmp::dir("br-reap");
    let pidf = d.join("helper.pid");
    let kidf = d.join("chrome.pid");
    let script = format!(
        "#!/bin/sh\nsleep 600 &\necho $! > '{k}.tmp' && mv '{k}.tmp' '{k}'\necho $$ > '{p}.tmp' && mv '{p}.tmp' '{p}'\nwhile IFS= read -r l; do\n  id=$(printf '%s' \"$l\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/')\n  printf '{{\"id\":%s,\"ok\":true,\"result\":{{\"ok\":true}}}}\\n' \"$id\"\ndone\n",
        p = pidf.display(),
        k = kidf.display(),
    );
    let exe = d.join("backplane-browser");
    crate::plat::tmp::exe(&exe, script);
    std::fs::write(d.join("events.jsonl"), "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"f\",\"root\":\"/tmp\",\"at\":1700000000}\n{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000001}\n").unwrap();
    let hub = Hub::start(Cfg { home: d.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    { let _g = BROWSER_ENV_LOCK.lock().unwrap(); std::env::set_var("BACKPLANE_BROWSER", &exe); super::super::start(hub.clone()); }
    let b = get(&hub).unwrap();
    b.set_idle_timeout_for_test(Duration::from_millis(250));
    let r = b.ask("t1", "status", &json!({})).await;
    assert!(r.contains("\"ok\":true"), "{r}");
    let mut pid = 0u32; let mut kid = 0u32;
    for _ in 0..80 {
        if let (Ok(ps), Ok(ks)) = (std::fs::read_to_string(&pidf), std::fs::read_to_string(&kidf)) {
            if let (Ok(p), Ok(k)) = (ps.trim().parse(), ks.trim().parse()) { pid = p; kid = k; break }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(pid > 0 && kid > 0, "helper and child pids recorded");
    assert!(!proc_gone(pid) && !proc_gone(kid));
    // Idle reaper kills both the helper and its simulated Chrome child group (#2258)
    for _ in 0..100 {
        if proc_gone(pid) && proc_gone(kid) { break }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(proc_gone(pid), "idle browser helper should be reaped");
    assert!(proc_gone(kid), "idle browser helper's Chrome child should be reaped with its group");
    // A subsequent call seamlessly respawns a fresh helper (raise idle timeout first so the reaper cannot race with stop_helper)
    let _ = std::fs::remove_file(&pidf);
    let _ = std::fs::remove_file(&kidf);
    b.set_idle_timeout_for_test(Duration::from_secs(3600));
    let r2 = b.ask("t1", "status", &json!({})).await;
    assert!(r2.contains("\"ok\":true"), "helper respawns after idle reap: {r2}");
    let mut pid2 = 0u32; let mut kid2 = 0u32;
    for _ in 0..80 {
        if let (Ok(ps), Ok(ks)) = (std::fs::read_to_string(&pidf), std::fs::read_to_string(&kidf)) {
            if let (Ok(p), Ok(k)) = (ps.trim().parse(), ks.trim().parse()) { pid2 = p; kid2 = k; break }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(b.stop_helper(None).await);
    for _ in 0..100 {
        if proc_gone(pid2) && proc_gone(kid2) { break }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(proc_gone(pid2) && proc_gone(kid2), "stop_helper kills helper and child group");
}

/// Which page an owner's browser opens and what the clients are told of it: a person who opens a thread's Browser, takes it over or hands it back
/// is on the agent's page, never on the start page over it.
mod pages {
    use super::*;
    const PAGE: &str = "https://fab.example/sign-in";
    const START: &str = "https://www.google.com";
    fn tabs(page: &str, url: &str, external: bool) -> String {
        json!({"event":"tabs","page":page,"external":external,"tabs":[{"id":"tab-1","title":"Sign in","url":url,"active":true}]}).to_string()
    }
    fn info(hub: &Hub, owner: &str) -> Value {
        hub.info_arc()[format!("browser.tabs.{owner}")].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null)
    }
    /// What the helper was sent for a call.
    async fn sent(b: &Arc<Browser>, owner: &str, op: &str, args: Value) -> Value {
        let line: Value = serde_json::from_str(&b.ask(owner, op, &args).await).unwrap();
        serde_json::from_str(line["result"]["line"].as_str().unwrap()).unwrap()
    }

    #[tokio::test] async fn an_open_or_attach_without_an_address_keeps_the_owners_page() {
        let (hub, _d) = hub_with_helper("landing").await; let b = get(&hub).unwrap();
        assert_eq!(sent(&b, "t1", "open", json!({})).await["homeUrl"], START, "a page that never was anywhere");
        assert!(sent(&b, "t1", "attach", json!({"port": 1})).await.get("homeUrl").is_none(), "nothing to hand over");
        let first = json!({"preferLive": true, "start": true, "seed": "about:blank"});
        assert_eq!(sent(&b, "t1", "attach", first.clone()).await["homeUrl"], START);
        b.line(&tabs("t1", PAGE, false)).await;
        assert_eq!(sent(&b, "t1", "attach", first).await["homeUrl"], PAGE);
        assert_eq!(sent(&b, "t1", "open", json!({})).await["homeUrl"], PAGE);
        let a = sent(&b, "t1", "attach", json!({"port": 1, "url": START, "start": true})).await;
        assert_eq!((a["homeUrl"].as_str(), a["page"].as_str()), (Some(PAGE), Some("t1")));
        assert!(sent(&b, "t1", "open", json!({"url": "https://b.example/"})).await.get("homeUrl").is_none(), "an address of its own is used");
        assert_eq!(sent(&b, "t2", "open", json!({})).await["homeUrl"], START, "another thread has nothing of it");
        // a blank tab is not where the page was
        b.line(&tabs("t1", "about:blank", false)).await;
        assert_eq!(sent(&b, "t1", "open", json!({})).await["homeUrl"], PAGE);
    }

    #[tokio::test] async fn a_page_an_agent_shows_says_when_and_each_show_is_later() {
        let (hub, _d) = hub_with_helper("shown").await; let b = get(&hub).unwrap();
        b.line(&tabs("t1", PAGE, false)).await;
        assert!(info(&hub, "t1").get("shown").is_none(), "nobody showed it");
        preview(&hub, "t1", "preview_open", &json!({"url": PAGE})).await;
        let first = info(&hub, "t1")["shown"].as_u64().unwrap();
        b.line(&tabs("t1", "https://fab.example/cart", false)).await;
        assert_eq!(info(&hub, "t1")["shown"].as_u64(), Some(first), "the page going on is not another show");
        preview(&hub, "t1", "preview_snapshot", &json!({})).await;
        assert_eq!(info(&hub, "t1")["shown"].as_u64(), Some(first), "nor is the agent looking at it");
        preview(&hub, "t1", "preview_navigate", &json!({"url": PAGE})).await;
        assert!(info(&hub, "t1")["shown"].as_u64().unwrap() > first);
        assert!(info(&hub, "t2").is_null());
        // shown before its first tabs event
        preview(&hub, "t2", "preview_open", &json!({"url": PAGE})).await; assert!(info(&hub, "t2").is_null());
        b.line(&tabs("t2", PAGE, false)).await; assert!(info(&hub, "t2")["shown"].as_u64().is_some());
    }

    #[tokio::test] async fn a_page_an_agent_showed_is_still_there_after_the_helper_went_away() {
        let (hub, _d) = hub_with_helper("parked").await; let b = get(&hub).unwrap();
        preview(&hub, "t1", "preview_open", &json!({"url": PAGE})).await;
        let two = json!({"event":"tabs","page":"t1","external":false,"tabs":[{"id":"tab-0","title":"Else","url":"https://else.example/","active":false},{"id":"tab-1","title":"Sign in","url":PAGE,"active":true}]});
        b.line(&two.to_string()).await; b.line(&tabs("t2", "https://b.example/", false)).await;
        b.ask("t1", "die", &json!({})).await;
        for _ in 0..200 { if info(&hub, "t1")["parked"] == true && info(&hub, "t2").is_null() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        let v = info(&hub, "t1");
        assert_eq!((v["parked"].as_bool(), v["tabs"][0]["url"].as_str()), (Some(true), Some(PAGE)));
        assert_eq!(v["tabs"].as_array().unwrap().len(), 1, "only the page that was shown");
        assert!(v["shown"].as_u64().is_some()); assert!(info(&hub, "t2").is_null(), "one nobody was shown goes, as before");
        assert_eq!(sent(&b, "t1", "open", json!({})).await["homeUrl"], PAGE, "and opening it loads it again");
        b.line(&tabs("t1", PAGE, false)).await; assert!(info(&hub, "t1").get("parked").is_none());
    }

    #[tokio::test] async fn an_agent_goes_on_with_the_page_its_last_helper_had() {
        let (hub, d) = hub_with_helper("asleep").await; let b = get(&hub).unwrap();
        b.ask("t1", "status", &json!({})).await; b.line(&tabs("t1", PAGE, false)).await; b.ask("t1", "die", &json!({})).await;
        for _ in 0..200 { if b.st.lock().await.tabs.is_empty() { break } tokio::time::sleep(Duration::from_millis(10)).await; }
        std::fs::write(d.join("standin.log"), "").unwrap();
        preview(&hub, "t1", "preview_status", &json!({})).await; preview(&hub, "t1", "preview_snapshot", &json!({})).await;
        let ops = || std::fs::read_to_string(d.join("standin.log")).unwrap().lines().map(|l| { let v: Value = serde_json::from_str(l).unwrap(); format!("{} {}", v["op"].as_str().unwrap(), v["homeUrl"].as_str().unwrap_or("")) }).collect::<Vec<_>>();
        assert_eq!(ops(), ["status ".to_string(), format!("open {PAGE}"), "snapshot ".to_string()]);
        b.line(&tabs("t1", PAGE, false)).await; preview(&hub, "t1", "preview_snapshot", &json!({})).await;
        assert_eq!(ops().len(), 4, "the page is there: nothing is opened for it");
        // the desktop that held its last tab quit
        b.line(&json!({"event":"tabs","page":"t1","external":false,"tabs":[]}).to_string()).await; preview(&hub, "t1", "preview_snapshot", &json!({})).await;
        assert_eq!(ops()[4..], [format!("open {PAGE}"), "snapshot ".to_string()]);
    }

    #[tokio::test] async fn parked_pages_are_few_and_a_refused_call_shows_nothing() {
        let (hub, _d) = hub_with_helper("few").await; let b = get(&hub).unwrap();
        let shown = |i: usize| (format!("x{i}"), with_shown(&tabs(&format!("x{i}"), PAGE, false), 5));
        b.clear_tabs_info((0..MAX_PARKED + 3).map(shown).collect()).await;
        assert!(info(&hub, "x2").is_null()); assert_eq!(info(&hub, "x3")["parked"], true);
        assert_eq!(b.st.lock().await.parked.len(), MAX_PARKED);
        b.line(&tabs("t1", PAGE, false)).await; assert!(b.set_drive("t1", "takeover").await);
        tokio::time::pause(); // it waits TURN_WAIT for the page first
        let (ok, _) = preview(&hub, "t1", "preview_navigate", &json!({"url": PAGE})).await; tokio::time::resume();
        assert!(!ok && info(&hub, "t1").get("shown").is_none(), "the person has the page");
        // a call whose turn comes while it waits shows the page then, not before
        let h = hub.clone(); let call = tokio::spawn(async move { preview(&h, "t1", "preview_navigate", &json!({"url": PAGE})).await.0 });
        tokio::time::sleep(Duration::from_millis(50)).await; assert!(!call.is_finished() && info(&hub, "t1").get("shown").is_none());
        b.set_drive("t1", "").await; assert!(call.await.unwrap()); assert!(info(&hub, "t1")["shown"].as_u64().is_some());
    }

    #[tokio::test] async fn a_page_that_was_shut_is_forgotten() {
        let none = |external: bool| json!({"event":"tabs","page":"t1","external":external,"tabs":[]}).to_string();
        let (hub, _d) = hub_with_helper("shut").await; let b = get(&hub).unwrap();
        // the desktop that held the page quit: the page is not done with
        assert!(b.set_drive("t1", "takeover").await);
        b.line(&tabs("t1", PAGE, true)).await; b.line(&none(false)).await;
        assert_eq!(sent(&b, "t1", "open", json!({})).await["homeUrl"], PAGE);
        // the person shut the last tab
        b.line(&tabs("t1", PAGE, false)).await; b.line(&none(false)).await;
        assert_eq!(sent(&b, "t1", "open", json!({})).await["homeUrl"], START);
        // the thread was deleted
        b.set_drive("t1", "").await; preview(&hub, "t1", "preview_open", &json!({"url": PAGE})).await; b.line(&tabs("t1", PAGE, false)).await;
        hub.rpc_for("browser.close").unwrap().call(&hub, &crate::api::Caller { gen: String::new(), client: 0 }, &json!(0), "browser.close", &json!({"thread": "t1"})).await;
        assert!(info(&hub, "t1").is_null()); assert_eq!(sent(&b, "t1", "open", json!({})).await["homeUrl"], START);
        let st = b.st.lock().await; assert!(st.shown.is_empty());
    }

    #[tokio::test] async fn a_hand_back_names_the_page_the_thread_is_on() {
        let (hub, _d) = hub_with_helper("handback").await; let b = get(&hub).unwrap();
        b.line(&tabs("t1", PAGE, false)).await; b.line(&tabs("t2", START, false)).await;
        assert!(b.set_drive("t1", "takeover").await);
        b.line(&tabs("t1", PAGE, true)).await; // the window that shows it took the page over
        let said = super::super::super::teach::handback_msg(b.tabs_of("t1").await.as_deref());
        assert!(said.contains(PAGE) && !said.contains("google"), "{said}");
    }
}
