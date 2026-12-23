//! Reproducible p50/p95 turn-start & MCP bootstrap benchmarks on the real Backplane repo.
//! Run with: `scripts/cargo-q test --offline --lib turn_start_bench -- --ignored --nocapture`
use super::*;
use crate::{hub::{Cfg, Hub}, presenter::Canned};
use std::path::Path;
use std::time::Instant;

fn make_exec(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn persistent_agy_reuses_process_and_respawns_on_key_change_or_failure() {
    let tmp = crate::plat::tmp::dir("agy-persistent");
    let bin = tmp.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    make_exec(&bin.join("sh"), "#!/bin/sh\nexec /bin/sh \"$@\"\n");

    let work = tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let _ = std::process::Command::new("git").args(["init", "-q"]).current_dir(&work).status();
    let _ = std::process::Command::new("git").args(["config", "user.email", "t@example.com"]).current_dir(&work).status();
    let _ = std::process::Command::new("git").args(["config", "user.name", "T"]).current_dir(&work).status();
    std::fs::write(work.join("f.txt"), "1\n").unwrap();
    let _ = std::process::Command::new("git").args(["add", "."]).current_dir(&work).status();
    let _ = std::process::Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(&work).status();

    let home = tmp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    make_exec(&home.join("test-agy"), r#"#!/bin/sh
while IFS= read -r line; do
  [ -z "$line" ] && continue
  printf '{"event":"init","conversation_id":"conv-p1","init":{}}\n'
  case "$line" in
    *FAIL_NOW*)
      printf '{"event":"result","result":{"conversation_id":"conv-p1","status":"ERROR","error":"boom"}}\n'
      ;;
    *)
      printf '{"event":"step_update","step_update":{"conversation_id":"conv-p1","step_index":0,"state":"ACTIVE","step_type":"agent_response","text_delta":"hi"}}\n'
      printf '{"event":"step_update","step_update":{"conversation_id":"conv-p1","step_index":0,"state":"DONE","step_type":"agent_response"}}\n'
      printf '{"event":"result","result":{"conversation_id":"conv-p1","status":"SUCCESS","response":"hi","usage":{"input_tokens":5,"output_tokens":1}}}\n'
      ;;
  esac
done
"#);
    let log = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"W\",\"root\":{},\"at\":1700000000}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"Agy\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"antigravity\",\"model\":\"\",\"at\":1700000001}}\n",
        serde_json::to_string(&work.to_string_lossy()).unwrap()
    );
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(
        Cfg { home: home.clone(), version: "0.1.0-test".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
        Arc::new(Canned { reply: json!({}) }),
    ).await.unwrap();
    let ag = Agents::start_host(hub.clone(), Cli::standin(&bin), host::HostInfo { home: home.clone(), ..Default::default() }).await.unwrap();

    async fn run_turn(hub: &Arc<Hub>, ag: &Arc<Agents>, msg: &str, text: &str, extra: Vec<Value>, want: &str) {
        let from = hub.store.len();
        ag.deliver_person("t1", msg, text, extra).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let evs: Vec<Value> = hub.store.range(from, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
            if evs.iter().any(|e| e["$"] == "TurnChanged" && e["state"] == want) { break }
            assert!(Instant::now() < deadline, "turn {msg} timed out waiting for {want}; evs={evs:?}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    // Turn 1: cold spawn
    run_turn(&hub, &ag, "m1", "first", vec![], "completed").await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1);

    // Turn 2 & 3: warm reuse (same process, zero new spawns)
    run_turn(&hub, &ag, "m2", "second", vec![], "completed").await;
    run_turn(&hub, &ag, "m3", "third", vec![], "completed").await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 1, "warm agy turns must reuse the live process");

    // Turn 4: runtime mode change invalidates key -> respawns
    run_turn(&hub, &ag, "m4", "mode change", vec![json!({"$":"ModesSet","id":"t1","runtime":"auto","interaction":"","model":"","at":1700000010})], "completed").await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 2, "mode change must respawn persistent agy");

    // Turn 5: speed tier change invalidates key -> respawns
    run_turn(&hub, &ag, "m5s", "speed change", vec![json!({"$":"SettingSet","key":"speed.t1","value":"fast","at":1700000011})], "completed").await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 3, "speed change must respawn persistent agy");

    // Turn 6: turn.failed runs on the warm process (still 3 spawns), then kills it so Turn 7 starts fresh (4 spawns)
    run_turn(&hub, &ag, "m5", "FAIL_NOW", vec![], "failed").await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 3, "failed turn should have reused warm process before terminating it");
    run_turn(&hub, &ag, "m6", "recover", vec![], "completed").await;
    assert_eq!(ag.stats.procs_spawned.load(Relaxed), 4, "failed persistent turn must respawn on next turn");

    ag.shutdown();
}

#[test]
fn mcp_keep_alive_does_not_retry_mid_response_failure() {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let hits = Arc::new(AtomicUsize::new(0));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let hp = l.local_addr().unwrap().to_string();
    let hits2 = hits.clone();
    std::thread::spawn(move || {
        // First request succeeds with keep-alive so the socket enters the pool.
        let (mut s, _) = l.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf);
        hits2.fetch_add(1, Ordering::SeqCst);
        let body = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
        let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{body}", body.len());
        let _ = s.write_all(resp.as_bytes());
        // Second request on the SAME pooled socket: send partial headers+body, then drop mid-response!
        let _ = s.read(&mut buf);
        hits2.fetch_add(1, Ordering::SeqCst);
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n{\"jsonrpc\":");
        drop(s);
        // Listen briefly in case buggy retry logic tries to open a second connection.
        let _ = l.set_nonblocking(true);
        for _ in 0..20 {
            if let Ok((mut s2, _)) = l.accept() {
                let _ = s2.read(&mut buf);
                hits2.fetch_add(1, Ordering::SeqCst);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let r1 = mcp_stdio::post(&hp, "/mcp/t?k=1", r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).unwrap();
    assert_eq!(r1.0, 200);
    let r2 = mcp_stdio::post(&hp, "/mcp/t?k=1", r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"thread_send"}}"#);
    assert!(r2.is_err(), "mid-response truncation must return Err, not succeed: {r2:?}");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(hits.load(Ordering::SeqCst), 2, "must NOT double-POST a request that failed mid-response");
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_keep_alive_handles_sequential_concurrent_and_stale_socket_recovery() {
    let tmp = crate::plat::tmp::dir("mcp-keepalive");
    let home = tmp.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let log = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"W\",\"root\":{},\"at\":1700000000}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000001}}\n",
        serde_json::to_string(&tmp.to_string_lossy()).unwrap()
    );
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(
        Cfg { home: home.clone(), version: "0.1.0-test".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
        Arc::new(Canned { reply: json!({}) }),
    ).await.unwrap();
    let ag = Agents::start_with(hub.clone(), Cli::standin(&tmp)).await.unwrap();
    ag.set_gen("t1", "g1");
    let mcp = ag.mcp.get().expect("mcp started");
    let url = mcp.url("t1", "g1");
    let (hp, path) = mcp_stdio::endpoint(&url).unwrap();

    // Sequential handshake + calls over keep-alive pool
    let r1 = mcp_stdio::answer(&hp, &path, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#).unwrap();
    assert!(r1.contains("protocolVersion"));
    assert!(mcp_stdio::answer(&hp, &path, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    let r2 = mcp_stdio::answer(&hp, &path, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#).unwrap();
    assert!(r2.contains("thread_list"));

    // Concurrent calls across 8 threads
    let mut handles = Vec::new();
    for i in 0..8 {
        let (hp, path) = (hp.clone(), path.clone());
        handles.push(std::thread::spawn(move || {
            for j in 0..5 {
                let id = i * 10 + j;
                let req = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"ping","params":{{}}}}"#);
                let resp = mcp_stdio::answer(&hp, &path, &req).expect("ping reply");
                assert!(resp.contains(&format!("\"id\":{id}")), "{resp}");
            }
        }));
    }
    for h in handles { h.join().unwrap(); }

    // Stale pooled socket recovery: mock server closes after 1 response without Connection: close header
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mock_hp = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for (idx, s) in l.incoming().take(2).enumerate() {
            let mut s = s.unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let body = format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{}}}}"#, idx + 1);
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            let _ = s.write_all(resp.as_bytes());
            // Drop immediately so the pooled client socket sees EOF on next reuse.
        }
    });
    let a = mcp_stdio::answer(&mock_hp, "/mcp/t?k=1", r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).unwrap();
    assert!(a.contains("\"id\":1"), "{a}");
    let b = mcp_stdio::answer(&mock_hp, "/mcp/t?k=1", r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#).unwrap();
    assert!(b.contains("\"id\":2"), "must transparently reconnect after stale pooled socket EOF: {b}");

    ag.shutdown();
}


