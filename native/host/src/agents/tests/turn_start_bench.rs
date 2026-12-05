//! Reproducible p50/p95 turn-start & MCP bootstrap benchmarks on the real Backplane repo.
//! Run with: `scripts/cargo-q test --offline --lib turn_start_bench -- --ignored --nocapture`
use super::*;
use crate::{hub::{Cfg, Hub}, presenter::Canned};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn pct(samples: &mut [f64], p: f64) -> f64 {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    if samples.is_empty() { return 0.0 }
    let idx = ((samples.len() as f64 - 1.0) * p).round() as usize;
    samples[idx.min(samples.len() - 1)]
}

fn report(name: &str, mut ms: Vec<f64>) {
    let p50 = pct(&mut ms, 0.50);
    let p95 = pct(&mut ms, 0.95);
    let min = ms.first().copied().unwrap_or(0.0);
    let max = ms.last().copied().unwrap_or(0.0);
    println!("BENCH {name:<44} n={:<2} p50={p50:7.2}ms  p95={p95:7.2}ms  min={min:6.2}ms  max={max:7.2}ms", ms.len());
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf()
}

fn make_exec(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn bench_turn_start_phases_and_mcp() {
    let repo = repo_root();
    let repo_s = repo.to_string_lossy().into_owned();
    let tmp = crate::plat::tmp::dir("bench-turn-start");
    let home = tmp.join("hub-home");
    std::fs::create_dir_all(&home).unwrap();
    let ks_dir = kistack::install(&home).expect("kistack install");
    let user_home = crate::plat::dirs::home_or_empty();
    let sk_env = skills::env_from(&user_home, &home, Some(&ks_dir));
    let n = 20usize;

    println!("\n=== Turn-Start & MCP Bootstrap Benchmark (repo: {repo_s}) ===");

    // 1. prompt::read_cad on real Backplane repo
    let mut xs = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let _ = prompt::read_cad(&repo_s);
        xs.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("prompt::read_cad (Backplane repo)", xs);

    // 2. kistack::describe
    let mut xs = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let _ = kistack::describe(&ks_dir);
        xs.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("kistack::describe", xs);

    // 3. skills::scan_all (uncached, currently used for $skill in codex_run/claude_send)
    let mut xs = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let _ = skills::scan_all(&sk_env, &repo_s);
        xs.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("skills::scan_all (uncached)", xs);

    // 4. skills::index (cached with fingerprint)
    let mut xs = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let _ = skills::index(&sk_env, &repo_s);
        xs.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("skills::index (fingerprinted)", xs);

    // 5. Prompt::build_scoped (antigravity, claude, codex)
    for prov in ["antigravity", "claude", "codex"] {
        let mut xs = Vec::with_capacity(n);
        for _ in 0..n {
            let t0 = Instant::now();
            let _ = context::Prompt::build_scoped("BASE".into(), &sk_env, &repo_s, prov, "", "p1", "", false, context::ClaudeFiles::default());
            xs.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        report(&format!("Prompt::build_scoped ({prov})"), xs);
    }

    // 6. mcpx::project::scan on Backplane repo
    let mut xs = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let _ = crate::mcpx::project::scan(&repo_s);
        xs.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("mcpx::project::scan (Backplane repo)", xs);

    // 7. agy_cli::ensure_mcp (warm file)
    let agy_home = tmp.join("agy-home");
    let mcp_cfg = providers::agy_cli::mcp_config(&agy_home);
    let _ = providers::agy_cli::ensure_mcp(&mcp_cfg, true, &[]);
    let mut xs = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let _ = providers::agy_cli::ensure_mcp(&mcp_cfg, true, &[]);
        xs.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("agy_cli::ensure_mcp (warm)", xs);

    // 8. Real Hub + Agents: prompt_context + MCP HTTP + mcp_stdio handshake
    let log = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"Backplane\",\"root\":{},\"at\":1700000000}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"t-bench\",\"project\":\"p1\",\"title\":\"Bench\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"antigravity\",\"model\":\"\",\"at\":1700000001}}\n",
        serde_json::to_string(&repo_s).unwrap()
    );
    std::fs::write(home.join("events.jsonl"), log).unwrap();
    let hub = Hub::start(
        Cfg { home: home.clone(), version: "0.1.0-bench".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
        Arc::new(Canned { reply: json!({}) }),
    ).await.unwrap();
    let mut hinfo = host::HostInfo::probe(&home);
    hinfo.live_kicad = false; // isolate from system kicad binary variance
    let ag = Agents::start_host(hub.clone(), Cli::standin(&tmp), hinfo).await.unwrap();
    ag.set_gen("t-bench", "g1");

    // 8a. ag.prompt_context on real Backplane repo
    let mut xs = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let _ = ag.prompt_context("t-bench", &repo_s, "antigravity", "", false).await;
        xs.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("Agents::prompt_context (Backplane repo)", xs);

    // 8b. MCP handshake over mcp_stdio::answer (initialize + initialized + tools/list + ping + 5x ping)
    let mcp = ag.mcp.get().expect("mcp started");
    let url = mcp.url("t-bench", "g1");
    let (hp, path) = mcp_stdio::endpoint(&url).expect("endpoint");

    let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;
    let init_notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let list_req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;
    let ping_req = r#"{"jsonrpc":"2.0","id":3,"method":"ping","params":{}}"#;
    let call_req = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"orchestrator_capabilities","arguments":{}}}"#;

    let mut xs_list = Vec::with_capacity(n);
    let mut xs_boot = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let r1 = mcp_stdio::answer(&hp, &path, init_req).expect("init");
        assert!(r1.contains("protocolVersion"));
        assert!(mcp_stdio::answer(&hp, &path, init_notif).is_none());
        let tl = Instant::now();
        let r2 = mcp_stdio::answer(&hp, &path, list_req).expect("tools/list");
        xs_list.push(tl.elapsed().as_secs_f64() * 1000.0);
        assert!(r2.contains("thread_list"));
        let r3 = mcp_stdio::answer(&hp, &path, ping_req).expect("ping");
        assert!(r3.contains("result"));
        let r4 = mcp_stdio::answer(&hp, &path, call_req).expect("call");
        assert!(r4.contains("content"));
        xs_boot.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("MCP tools/list (Backplane repo)", xs_list);
    report("MCP full bootstrap (init+list+ping+call)", xs_boot);

    // 8c. Burst of 20 sequential pings via mcp_stdio::answer
    let mut xs_burst = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        for _ in 0..20 {
            let r = mcp_stdio::answer(&hp, &path, ping_req).expect("ping");
            assert!(r.contains("result"));
        }
        xs_burst.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("MCP 20x sequential pings (mcp_stdio)", xs_burst);

    // 9. End-to-end warm vs cold turn-start with stand-in agy CLI (simulating 200ms CLI cold boot)
    let bin_dir = tmp.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    make_exec(&bin_dir.join("sh"), "#!/bin/sh\nexec /bin/sh \"$@\"\n");
    // Create a small clean git repo for e2e turn-start test (isolating provider launch from big-repo git snapshot)
    let work = tmp.join("work-repo");
    std::fs::create_dir_all(&work).unwrap();
    let _ = std::process::Command::new("git").args(["init", "-q"]).current_dir(&work).status();
    let _ = std::process::Command::new("git").args(["config", "user.email", "t@example.com"]).current_dir(&work).status();
    let _ = std::process::Command::new("git").args(["config", "user.name", "T"]).current_dir(&work).status();
    std::fs::write(work.join("README.md"), "hi\n").unwrap();
    let _ = std::process::Command::new("git").args(["add", "."]).current_dir(&work).status();
    let _ = std::process::Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(&work).status();

    let home2 = tmp.join("hub-home-e2e");
    std::fs::create_dir_all(&home2).unwrap();
    make_exec(&home2.join("test-agy"), r#"#!/bin/sh
sleep 0.2
while IFS= read -r line; do
  [ -z "$line" ] && continue
  printf '{"event":"init","conversation_id":"conv-bench-1","init":{}}\n'
  printf '{"event":"step_update","step_update":{"conversation_id":"conv-bench-1","step_index":0,"state":"ACTIVE","step_type":"agent_response","text_delta":"ok"}}\n'
  printf '{"event":"step_update","step_update":{"conversation_id":"conv-bench-1","step_index":0,"state":"DONE","step_type":"agent_response"}}\n'
  printf '{"event":"result","result":{"conversation_id":"conv-bench-1","status":"SUCCESS","response":"ok","usage":{"input_tokens":10,"output_tokens":2}}}\n'
done
"#);
    let work_s = work.to_string_lossy().into_owned();
    let log2 = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"W\",\"root\":{},\"at\":1700000000}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"t-agy\",\"project\":\"p1\",\"title\":\"Agy\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"antigravity\",\"model\":\"\",\"at\":1700000001}}\n",
        serde_json::to_string(&work_s).unwrap()
    );
    std::fs::write(home2.join("events.jsonl"), log2).unwrap();
    let hub2 = Hub::start(
        Cfg { home: home2.clone(), version: "0.1.0-bench".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
        Arc::new(Canned { reply: json!({}) }),
    ).await.unwrap();
    let ag2 = Agents::start_host(hub2.clone(), Cli::standin(&bin_dir), host::HostInfo { home: home2.clone(), ..Default::default() }).await.unwrap();

    // Measure Turn 1 (cold) + Turns 2..11 (warm)
    let mut warm_ms = Vec::new();
    let mut cold_ms = 0.0;
    for i in 0..11 {
        let from = hub2.store.len();
        let t0 = Instant::now();
        ag2.deliver_person("t-agy", &format!("m-{i}"), &format!("hello {i}"), vec![]).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let evs: Vec<Value> = hub2.store.range(from, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
            if evs.iter().any(|e| e["$"] == "TurnChanged" && e["state"] == "completed") { break }
            assert!(Instant::now() < deadline, "turn {i} timed out; evs={evs:?}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let dt = t0.elapsed().as_secs_f64() * 1000.0;
        if i == 0 { cold_ms = dt; } else { warm_ms.push(dt); }
    }
    println!("BENCH {:<44} cold={cold_ms:7.2}ms  spawns={}", "e2e agy Turn 1 (cold, 200ms CLI boot)", ag2.stats.procs_spawned.load(Relaxed));
    report("e2e agy Turns 2..11 (warm)", warm_ms);

    // 10. End-to-end claude warm turns & codex pre-flight turns (cross-provider parity)
    make_exec(&bin_dir.join("claude"), r#"#!/bin/sh
printf '{"type":"system","subtype":"init","session_id":"cl-bench-1"}\n'
while IFS= read -r line; do
  [ -z "$line" ] && continue
  printf '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"ok"}}}\n'
  printf '{"type":"assistant","message":{"content":[{"type":"text","text":"ok"}]}}\n'
  printf '{"type":"result","subtype":"success","is_error":false,"session_id":"cl-bench-1","result":"ok"}\n'
done
"#);
    make_exec(&bin_dir.join("codex"), r#"#!/bin/sh
printf '{"type":"thread.started","thread_id":"cx-bench-1"}\n'
printf '{"type":"item.delta","text":"ok"}\n'
printf '{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"ok"}}\n'
printf '{"type":"turn.completed","usage":{"input_tokens":5,"output_tokens":1}}\n'
"#);
    let home3 = tmp.join("hub-home-cc");
    std::fs::create_dir_all(&home3).unwrap();
    let log3 = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"W\",\"root\":{},\"at\":1700000000}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"t-cl\",\"project\":\"p1\",\"title\":\"Claude\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000001}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"t-cx\",\"project\":\"p1\",\"title\":\"Codex\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"codex\",\"model\":\"\",\"at\":1700000002}}\n",
        serde_json::to_string(&work_s).unwrap()
    );
    std::fs::write(home3.join("events.jsonl"), log3).unwrap();
    let hub3 = Hub::start(
        Cfg { home: home3.clone(), version: "0.1.0-bench".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
        Arc::new(Canned { reply: json!({}) }),
    ).await.unwrap();
    let ag3 = Agents::start_host(hub3.clone(), Cli::standin(&bin_dir), host::HostInfo { home: home3.clone(), ..Default::default() }).await.unwrap();

    let mut cl_warm = Vec::new();
    let mut cl_cold = 0.0;
    for i in 0..11 {
        let from = hub3.store.len();
        let t0 = Instant::now();
        ag3.deliver_person("t-cl", &format!("cm-{i}"), &format!("hi {i}"), vec![]).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let evs: Vec<Value> = hub3.store.range(from, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
            if evs.iter().any(|e| e["$"] == "TurnChanged" && e["state"] == "completed") { break }
            assert!(Instant::now() < deadline, "claude turn {i} timed out; evs={evs:?}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let dt = t0.elapsed().as_secs_f64() * 1000.0;
        if i == 0 { cl_cold = dt; } else { cl_warm.push(dt); }
    }
    println!("BENCH {:<44} cold={cl_cold:7.2}ms  spawns={}", "e2e claude Turn 1 (cold)", ag3.stats.procs_spawned.load(Relaxed));
    report("e2e claude Turns 2..11 (warm)", cl_warm);

    let mut cx_ms = Vec::new();
    for i in 0..10 {
        let from = hub3.store.len();
        let t0 = Instant::now();
        ag3.deliver_person("t-cx", &format!("xm-{i}"), &format!("hi {i}"), vec![]).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let evs: Vec<Value> = hub3.store.range(from, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
            if evs.iter().any(|e| e["$"] == "TurnChanged" && e["state"] == "completed") { break }
            assert!(Instant::now() < deadline, "codex turn {i} timed out; evs={evs:?}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        cx_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    report("e2e codex Turns 1..10 (pre-flight+spawn)", cx_ms);

    ag.shutdown();
    ag2.shutdown();
    ag3.shutdown();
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

#[test]
fn cad_cache_invalidates_immediately_on_backplane_json_change() {
    let dir = crate::plat::tmp::dir("cad-cache-inv");
    let root = dir.to_string_lossy().into_owned();
    let f1 = prompt::read_cad(&root);
    assert!(!f1.has_kicad() && !f1.has_altium());
    assert!(prompt::read_cad_cached(&root).is_some(), "second lookup should hit cache");

    // Create a KiCad project and write .backplane.json -> stamp changes immediately
    std::fs::create_dir_all(dir.join("boards/a")).unwrap();
    std::fs::write(dir.join("boards/a/a.kicad_pro"), "{}").unwrap();
    std::fs::write(dir.join("boards/a/a.kicad_pcb"), "(kicad_pcb)").unwrap();
    std::fs::write(dir.join(".backplane.json"), r#"{"project":"boards/a/a.kicad_pro"}"#).unwrap();
    let f2 = prompt::read_cad(&root);
    assert!(f2.has_kicad(), "cache must invalidate immediately when .backplane.json changes");
    assert!(f2.canonical.pcb.ends_with("a.kicad_pcb"));
}


