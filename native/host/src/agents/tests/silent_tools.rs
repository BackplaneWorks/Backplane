//! Agents' tool calls in a project whose drive went. The tool list is made before every tool and reads the project's folder: a few calls there held every
//! hub worker, and with them every other project.
use super::*;
use crate::files::reach::tests::{silence, silent, WAIT};

const AWAY: &str = "t1700009999-9";

/// 8, 16 and 32 calls at once in the silent project, on a hub of two workers: the other project's calls are answered meanwhile, and so are these, for they need
/// nothing of the folder. A tool that works in the folder says that it does not answer, late once and then at once; a job says it instead of starting late.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)] async fn tool_calls_in_a_silent_project_hold_nobody() {
    let bin = dir("st-bin"); script(&bin, "claude", "#!/bin/sh\ncat > /dev/null\n"); let gone = dir("st-gone"); let x = gone.to_string_lossy().into_owned();
    std::fs::write(gone.join("b.kicad_pro"), "{}").unwrap(); std::fs::write(gone.join("b.kicad_pcb"), "(kicad_pcb)").unwrap();
    let more = format!("{}\n{}\n", json!({"$":"ProjectCreated","id":"p2","title":"away","root":x,"at":1700000000}), json!({"$":"ThreadCreated","id":AWAY,"project":"p2","title":"Away","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000009}));
    let (hub, ag, _home, _work) = start("st", |w| base_log(w, 1, &more), |_| Cli::standin(&bin)).await;
    let call = |th: &'static str, name: &'static str, a: Value| { let ag = ag.clone(); async move { let t = Instant::now(); let (_, r) = rpc_mcp(&ag, th, "", "tools/call", json!({"name":name,"arguments":a})).await; (r["result"]["isError"] == false, r["result"].to_string(), t.elapsed()) } };
    for th in [T1, AWAY] { let (ok, r, _) = call(th, "work_list", json!({})).await; assert!(ok, "{r}"); }
    // (a hub whose workers are all held runs no timer either: the folder is let go from outside then, and the times below say it)
    let quiet = Arc::new(std::sync::Mutex::new(Some(silence(&x)))); let (over, late) = std::sync::mpsc::channel::<()>();
    { let quiet = quiet.clone(); std::thread::spawn(move || if late.recv_timeout(Duration::from_secs(30)).is_err() { quiet.lock().unwrap().take(); }); }
    for n in [8usize, 16, 32] {
        let away = futures_util::future::join_all((0..n).map(|i| call(AWAY, ["work_list", "thread_list", "lock_list"][i % 3], json!({}))));
        let near = async { let t = Instant::now(); for _ in 0..10 { let (ok, r, _) = call(T1, "work_list", json!({})).await; assert!(ok, "{r}"); } t.elapsed() };
        let (away, near) = tokio::join!(away, near);
        assert!(silent(&x) && near < WAIT, "{n} calls in the silent project: ten in the other one took {near:?}");
        for (ok, r, took) in away { assert!(ok, "{r}"); assert!(took < WAIT, "{n} calls: one that needs no folder took {took:?}"); }
    }
    // a tool of the folder
    let path = format!("{x}/b.kicad_pcb"); let edit = || call(AWAY, "kicad_edit", json!({"path":path,"ops":[{"find":{"kind":"footprint"}}]}));
    let (ok, r, _) = edit().await; assert!(!ok && r.contains("does not answer"), "{r}");
    let (ok, r, took) = edit().await; assert!(!ok && r.contains("does not answer") && took < WAIT / 2, "{took:?} {r}");
    // a job
    let from = len(&hub).await; let (ok, r, took) = call(AWAY, "work_run", json!({"command":"echo ran"})).await; assert!(ok && took < WAIT, "{took:?} {r}");
    let said = |ev: &[Value]| ev.iter().any(|e| { let t = e.to_string(); t.contains("could not start") && t.contains("does not answer") });
    let ev = until(&hub, from, 20, |ev| said(ev)).await; assert!(said(&ev) && silent(&x), "{ev:?}");
    // back
    let _ = over.send(()); quiet.lock().unwrap().take(); let t = Instant::now(); while crate::files::reach::ask(&x).await.is_err() { assert!(t.elapsed() < Duration::from_secs(20)); tokio::time::sleep(Duration::from_millis(5)).await }
    let (ok, r, _) = call(AWAY, "work_list", json!({})).await; assert!(ok, "{r}"); ag.shutdown();
}
