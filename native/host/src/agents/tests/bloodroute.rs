//! Labs: Bloodroute (agents/mcp/bloodroute.rs) through the real MCP server, with a stand-in for the program. What KiCad does with a routed
//! board is docs/bloodroute.md's live run: no KiCad is needed here.
use super::*;
use crate::files::kicad::bloodroute as br;

const BOARD: &str = r#"(kicad_pcb (version 20240108) (net 0 "") (net 1 "A")
  (footprint "R" (layer "F.Cu") (uuid "f1") (at 1 1) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 1 "A"))))
"#;

async fn switch(hub: &Hub, val: &str) { hub.commit(&json!({"$":"SettingSet","key":br::SETTING,"value":val,"at":1700000010})).await.unwrap(); }
async fn tools(ag: &Arc<Agents>) -> Vec<Value> { rpc_mcp(ag, T1, "", "tools/list", json!({})).await.1["result"]["tools"].as_array().unwrap().clone() }
async fn route(ag: &Arc<Agents>, board: &str, dry: bool) -> Value { rpc_mcp(ag, T1, "", "tools/call", json!({"name": "bloodroute", "arguments": {"path": board, "dry_run": dry, "time_s": 10}})).await.1 }
/// A hub on a project with one board, and the program's stand-in where the built one would be.
async fn with_board(name: &str, program: &str) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir, crate::plat::tmp::TempDir, String) {
    let sd = dir(&format!("{name}-bin")); perf_standin(&sd, 1);
    let (hub, ag, home, work) = start(name, |w| { std::fs::write(w.join("b.kicad_pcb"), BOARD).unwrap(); std::fs::write(w.join("b.kicad_pro"), "{}").unwrap(); base_log(w, 1, "") }, |_| Cli::standin(&sd)).await;
    let p = br::program(&home); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); crate::plat::tmp::exe(&p, program);
    let board = work.join("b.kicad_pcb").to_string_lossy().into_owned();
    (hub, ag, home, work, board)
}
/// What `harness_guide(kicad)` says (asked directly: not every thread is offered that tool).
async fn guide(ag: &Arc<Agents>) -> String { crate::agents::harness_guide::call(ag, T1, &json!({"topic": "kicad"})).await.1.to_string() }
/// One run at a time in a hub, and the tests share one process: those that run the program take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
fn runs(home: &Path) -> usize { std::fs::read_dir(home.join("cache/bloodroute")).map_or(0, |d| d.count()) }

/// Off is the default, and off is as if it were not there: the same tools with the same words in the same order as before it existed, no call
/// is answered, no program runs and nothing is fetched or kept.
#[tokio::test(flavor = "multi_thread")] async fn off_changes_nothing() {
    let (hub, ag, home, _work, board) = with_board("br-off", "#!/bin/sh\ntouch \"$0.ran\"\n").await;
    let spec = crate::settings::registry::SPECS.iter().find(|s| s.key == br::SETTING).unwrap();
    assert_eq!(spec.default, "off");
    let fresh = tools(&ag).await;
    assert!(fresh.iter().any(|t| t["name"] == "kicad_edit") && !json!(fresh).to_string().to_lowercase().contains("bloodroute"), "no tool, and no word of it in another's");
    let told = guide(&ag).await;
    assert!(told.contains("Op Reference") && !told.to_lowercase().contains("bloodroute"), "{told}");
    let r = route(&ag, &board, false).await.to_string();
    assert!(r.contains("unknown tool"), "{r}");
    br::start(&hub).await; // what the hub does as it starts
    switch(&hub, "on").await;
    let on = tools(&ag).await;
    assert!(guide(&ag).await.contains("`bloodroute` tool"));
    switch(&hub, "off").await;
    assert_eq!((tools(&ag).await, guide(&ag).await), (fresh.clone(), told), "turned off again, nothing is left of it");
    // and on adds its one tool: every other is as it was
    assert_eq!(on.iter().filter(|t| t["name"] != "bloodroute").cloned().collect::<Vec<_>>(), fresh);
    assert_eq!(on.len(), fresh.len() + 1);
    let p = br::program(&home);
    assert!(!p.with_extension("ran").exists() && !home.join("bloodroute/building").exists() && runs(&home) == 0);
    assert_eq!(std::fs::read_to_string(&board).unwrap(), BOARD);
}

/// On, a run that ends well but that no KiCad has checked is not used, and one that fails says why. The board stays as it is, byte for byte.
#[tokio::test(flavor = "multi_thread")] async fn a_run_that_fails_leaves_the_board() {
    let _turn = TURN.lock().await;
    // $1 is the copy; -o and its file follow
    let (hub, ag, home, _work, board) = with_board("br-fail", "#!/bin/sh\nhead -c 20 \"$1\" > \"$3\"\n").await;
    switch(&hub, "on").await;
    let says = |r: Value| { assert_eq!(r["result"]["isError"], true, "{r}"); tool_text(&r)["error"].as_str().unwrap().to_string() };
    let half = says(route(&ag, &board, false).await);
    assert!(half.contains("incomplete"), "half a board is no result: {half}");
    let program = br::program(&home);
    for (body, why) in [("echo 'blood trap: integer_overflow in x' >&2; exit 101", "integer_overflow"), ("echo 'plan: nets: no net' >&2; exit 2", "no net"), ("exit 0", "wrote no board"),
        ("sed 's/(at 1 1)/(at 2 2)/' \"$1\" > \"$3\"", "changed a footprint")] {
        crate::plat::tmp::exe(&program, &format!("#!/bin/sh\n{body}\n"));
        let said = says(route(&ag, &board, false).await);
        assert!(said.contains(why), "{body}: {said}");
    }
    // nothing came and nothing went: said so, with no KiCad asked
    crate::plat::tmp::exe(&program, "#!/bin/sh\ncp \"$1\" \"$3\"\n");
    let same = tool_text(&route(&ag, &board, true).await);
    assert!(same["applied"] == false && same["note"].as_str().unwrap().contains("changed nothing"), "{same}");
    assert_eq!(std::fs::read_to_string(&board).unwrap(), BOARD);
    assert_eq!(runs(&home), 0, "the copies go with their run");
}

/// The agent hangs up (its turn was stopped): the program ends, its copies go and the board was never touched. The next run is free to start.
#[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn a_cancelled_run_leaves_the_board() {
    use tokio::io::AsyncWriteExt;
    let _turn = TURN.lock().await;
    let (hub, ag, home, work, board) = with_board("br-stop", "").await;
    let pid = work.join("pid");
    crate::plat::tmp::exe(&br::program(&home), &format!("#!/bin/sh\necho $$ > '{}.new'; mv '{0}.new' '{0}'\nexec sleep 300\n", pid.display()));
    switch(&hub, "on").await;
    let m = ag.mcp.get().unwrap();
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"bloodroute","arguments":{"path":board,"time_s":300}}}).to_string();
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
    s.write_all(format!("POST {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", path_of(&m.url(T1, "")), body.len()).as_bytes()).await.unwrap();
    let until = |what: &'static str, ok: Box<dyn Fn() -> bool + Send>| async move { for _ in 0..400 { if ok() { return } tokio::time::sleep(std::time::Duration::from_millis(50)).await } panic!("{what}") };
    let p = pid.clone(); until("the program never started", Box::new(move || p.exists())).await;
    let n = std::fs::read_to_string(&pid).unwrap().trim().to_string();
    assert!(crate::proc::is_live_non_zombie(&n) && runs(&home) == 1);
    drop(s);
    let n2 = n.clone(); until("the program went on", Box::new(move || !crate::proc::is_live_non_zombie(&n2))).await;
    let h = home.to_path_buf(); until("the copies stayed", Box::new(move || runs(&h) == 0)).await;
    assert_eq!(std::fs::read_to_string(&board).unwrap(), BOARD);
    crate::plat::tmp::exe(&br::program(&home), "#!/bin/sh\ncp \"$1\" \"$3\"\n");
    assert!(tool_text(&route(&ag, &board, true).await)["note"].is_string());
}
