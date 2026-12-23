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
    use crate::plat::fs::PermissionsExt;
    let d = crate::plat::tmp::dir(&format!("br-{name}"));
    let exe = d.join("backplane-browser"); std::fs::write(&exe, STANDIN).unwrap(); std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut log = String::from("{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"f\",\"root\":\"/tmp\",\"at\":1700000000}\n");
    for t in ["t1", "t2", "b1", "b2", "b9"] { log += &format!("{{\"$\":\"ThreadCreated\",\"id\":\"{t}\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000001}}\n"); }
    std::fs::write(d.join("events.jsonl"), log).unwrap();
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
    let (ok, body) = preview(&hub, "t1", "preview_click", &json!({"x":1,"y":2})).await; assert!(!ok); assert_eq!(text(&body), REFUSAL);
    assert!(b.st.lock().await.input.is_none(), "the helper was never started for it");
    b.set_drive("t1", "").await; let (ok, _) = preview(&hub, "t1", "preview_click", &json!({"x":1,"y":2})).await; assert!(ok);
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
fn proc_gone(pid: u32) -> bool {
    if !crate::agents::proc::alive(pid) { return true }
    // On Linux containers without a PID-1 zombie reaper, a killed grandchild stays a 'Z' zombie
    // (kill(pid, 0) == 0 even though the process is already dead).
    #[cfg(target_os = "linux")]
    if let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        if let Some((_, rest)) = s.rsplit_once(')') {
            if rest.trim_start().starts_with('Z') { return true }
        }
    }
    false
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")] async fn browser_idle_reap_and_stop_kill_entire_process_group() {
    use crate::plat::fs::PermissionsExt;
    let d = crate::plat::tmp::dir("br-reap");
    let pidf = d.join("helper.pid");
    let kidf = d.join("chrome.pid");
    let script = format!(
        "#!/bin/sh\nsleep 600 &\necho $! > '{k}.tmp' && mv '{k}.tmp' '{k}'\necho $$ > '{p}.tmp' && mv '{p}.tmp' '{p}'\nwhile IFS= read -r l; do\n  id=$(printf '%s' \"$l\" | sed 's/.*\"id\":\\([0-9]*\\).*/\\1/')\n  printf '{{\"id\":%s,\"ok\":true,\"result\":{{\"ok\":true}}}}\\n' \"$id\"\ndone\n",
        p = pidf.display(),
        k = kidf.display(),
    );
    let exe = d.join("backplane-browser");
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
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
