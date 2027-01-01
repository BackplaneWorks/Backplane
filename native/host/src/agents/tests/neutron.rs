//! Neutron through the real MCP server, gate and worker (agents/neutron): off by default, each of its gates, and a script end to end.
use super::*;
use crate::agents::neutron::{EXEC, PLAN, SETTING};
use crate::enterprise::policy::{self, Capability};

async fn tool(ag: &Arc<Agents>, name: &str, args: Value) -> Value {
    rpc_mcp(ag, T1, "gen", "tools/call", json!({"name":name,"arguments":args})).await.1
}
async fn exec(ag: &Arc<Agents>, code: &str) -> Value {
    tool_text(&tool(ag, EXEC, json!({"code":code})).await)
}
async fn set(hub: &Hub, key: &str, val: &str) {
    hub.commit(&json!({"$":"SettingSet","key":key,"value":val,"at":1700000010})).await.unwrap();
}
async fn names(ag: &Arc<Agents>) -> Vec<String> {
    let r = rpc_mcp(ag, T1, "gen", "tools/list", json!({})).await.1;
    r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}
async fn running(name: &str, provider: &str) -> (Arc<Hub>, Arc<Agents>, crate::plat::tmp::TempDir, crate::plat::tmp::TempDir) {
    let sd = dir(&format!("{name}-bin"));
    perf_standin(&sd, 1);
    let x = start(name, |w| base_log(w, 2, "").replace("claude", provider), |_| Cli::standin(&sd)).await;
    x.1.set_gen(T1, "gen");
    x.0.commit(&json!({"$":"TurnChanged","thread":T1,"state":"running","at":1700000010})).await.unwrap();
    x
}
/// Python 3.11, or None: the test then checks only what needs no worker.
fn python() -> Option<()> {
    let ok = ["python3", "python"].iter().any(|p| std::process::Command::new(p).args(["-I", "-c", "import sys; sys.exit(sys.version_info < (3, 11))"]).status().is_ok_and(|s| s.success()));
    if !ok { eprintln!("skip: no Python 3.11") }
    ok.then_some(())
}

#[tokio::test(flavor = "multi_thread")]
async fn neutron_is_off_until_turned_on_and_keeps_every_gate() {
    let (hub, ag, home, _work) = running("neutron-gates", "codex").await;
    let off = names(&ag).await;
    assert!(!off.iter().any(|n| n.starts_with("neutron")));
    for t in [EXEC, PLAN] { assert_eq!(tool_text(&tool(&ag, t, json!({})).await)["error"], "unknown tool") }
    set(&hub, SETTING, "on").await;
    let on = names(&ag).await;
    assert_eq!(on.iter().filter(|n| !off.contains(n)).collect::<Vec<_>>(), [EXEC, PLAN], "nothing else changes");
    // Codex without approvals to ask for: the script tool is refused, the search is not
    hub.commit(&json!({"$":"ModesSet","id":T1,"runtime":"approval-required","interaction":"default","model":"","at":1700000020})).await.unwrap();
    assert_eq!(exec(&ag, "1").await["error"], "this tool needs approval");
    if python().is_some() { assert_eq!(tool(&ag, PLAN, json!({"query":"undo"})).await["result"]["isError"], false) }
    hub.commit(&json!({"$":"ModesSet","id":T1,"runtime":"full-access","interaction":"default","model":"","at":1700000030})).await.unwrap();
    crate::enterprise::write_secrets(&home, &crate::enterprise::Secrets { url: "https://enterprise.example.com".into(), token: "synthetic-test-session".into(), ..Default::default() }).unwrap();
    let needs = [Capability::ToolsMcpUse, Capability::BoardsWrite, Capability::ToolsShellExec];
    for deny in needs {
        let mut org = policy::resolve_policy(None, None, 1700000010000);
        for cap in &mut org.effective.capabilities {
            if needs.contains(&cap.id) { cap.allowed = cap.id != deny; cap.org_hard_denied = cap.id == deny; cap.seat_tier_blocked = false }
        }
        policy::set_active(&home, org);
        assert_eq!(exec(&ag, "1").await["errorCode"], "enterprise_org_hard_deny");
    }
    crate::enterprise::remove_secrets(&home).unwrap();
    policy::clear(&home);
    // a process that is no longer the thread's
    let stale = rpc_mcp(&ag, T1, "old", "tools/call", json!({"name":EXEC,"arguments":{"code":"1"}})).await.1;
    assert!(tool_text(&stale)["error"].as_str().unwrap().contains("stale"), "{stale}");
    set(&hub, SETTING, "off").await;
    assert_eq!(exec(&ag, "1").await["error"], "unknown tool");
    ag.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn neutron_scripts_change_a_project_under_the_hubs_locks() {
    if python().is_none() { return }
    let (hub, ag, home, work) = running("neutron-run", "claude").await;
    set(&hub, SETTING, "on").await;
    let r = exec(&ag, "nt.create('.', 'demo', kicad_version=9)\nnt.set_outline(40, 30)\nnt.summary()['pcb']['size_mm']").await;
    assert_eq!((&r["ok"], &r["result"]), (&json!(true), &json!([40.0, 30.0])), "{r}");
    let board = work.join("demo.kicad_pcb");
    // the worker lives on: a second call finds the recipe the first one saved for the session
    let r = exec(&ag, "nt.save_recipe('label', \"nt.add_text(text, 5, 5)\", params={'text': 'str'}, scope='session')").await;
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(exec(&ag, "nt.run_recipe('label', text='A')").await["changed"]["demo.kicad_pcb"]["graphics"], "+1");
    assert!(tool(&ag, PLAN, json!({"query":"label"})).await["result"]["content"][0]["text"].as_str().unwrap().contains("nt.label(text"));
    // what a script defines is there for the next
    exec(&ag, "def size(): return nt.summary()['pcb']['size_mm']").await;
    assert_eq!(exec(&ag, "size()").await["result"], json!([40.0, 30.0]));
    // an error, and a file outside the project
    let before = std::fs::read(&board).unwrap();
    let r = tool(&ag, EXEC, json!({"code":"nt.add_text('B', 5, 9)\n1/0"})).await;
    assert_eq!(r["result"]["isError"], true);
    let r = tool_text(&r);
    assert_eq!((&r["error"]["line"], &r["rolled_back"]), (&json!(2), &json!(["demo.kicad_pcb"])), "{r}");
    for path in ["../other", "/etc"] { assert_eq!(exec(&ag, &format!("nt.create({path:?}, 'x')")).await["ok"], false) }
    assert_eq!(std::fs::read(&board).unwrap(), before);
    // the board is this thread's to write now, and another thread's when that one holds its lock
    let lock = crate::files::kicad::canonical::doc_lock(&board.to_string_lossy());
    let held = ag.tool_lock_list(&json!({})).await.1;
    assert!(held["locks"].as_array().unwrap().iter().any(|l| l["name"] == lock.as_str() && l.to_string().contains(T1)), "{held}");
    ag.tool_lock_release(T1, &json!({"name":lock})).await;
    let other = "t1700001001-1";
    assert!(ag.tool_lock_acquire(other, &json!({"name":lock})).await.0);
    let r = exec(&ag, "nt.add_text('C', 5, 9)").await;
    assert!(r["error"]["message"].as_str().unwrap().contains("being edited by"), "{r}");
    assert_eq!(exec(&ag, "nt.items('text')['total']").await["result"], 1, "reading needs no lock");
    // a script in the thread's shell meets the same lock, and takes it when it is free
    let env = crate::agents::neutron::shell_env(&ag, T1, "gen", &work.to_string_lossy()).await;
    let shell = |code: &str| {
        let bin = &env.iter().find(|(k, _)| k == crate::agents::kicadsel::SHIMS_KEY).unwrap().1;
        let mut c = std::process::Command::new(Path::new(bin).join(if cfg!(windows) { "neutron.cmd" } else { "neutron" }));
        c.args(["exec", code]).current_dir(&*work).envs(env.iter().map(|(k, v)| (k, v)));
        async move { serde_json::from_slice::<Value>(&tokio::task::spawn_blocking(move || c.output()).await.unwrap().unwrap().stdout).unwrap() }
    };
    let r = shell("nt.add_text('S', 5, 9)").await;
    assert!(r["error"]["message"].as_str().unwrap().contains("being edited by"), "{r}");
    ag.tool_lock_release(other, &json!({"name":lock})).await;
    assert_eq!(shell("nt.add_text('S', 5, 9)").await["ok"], true);
    assert!(ag.tool_lock_list(&json!({})).await.1["locks"].as_array().unwrap().iter().any(|l| l["name"] == lock.as_str() && l.to_string().contains(T1)));
    assert_eq!(exec(&ag, "nt.undo()\nnt.items('text')['total']").await["result"], 1);
    // its key opens nothing else, and no other thread's door
    let m = ag.mcp.get().unwrap();
    let (url, key) = m.neutron_door(T1, "gen");
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    assert_eq!(post(m.port, &format!("/mcp/{T1}.gen?k={key}"), ping).await.0, 401);
    assert_eq!(post(m.port, &format!("/neutron/{T1}.gen?k={}", m.key(T1, "gen")), "{}").await.0, 401);
    assert_eq!(post(m.port, &format!("/neutron/{other}.gen?k={key}"), "{}").await.0, 401);
    let door = |path: String| { let at = format!("{}?k={key}", path_of(&url)); let port = m.port; async move { serde_json::from_str::<Value>(&post(port, &at, &json!({"path":path}).to_string()).await.1).unwrap()["refused"].clone() } };
    assert_eq!(door("/etc/passwd".into()).await, "Path escapes project");
    set(&hub, SETTING, "off").await;
    assert_eq!(door(board.to_string_lossy().into_owned()).await, "unknown tool");
    assert!(crate::agents::neutron::shell_env(&ag, T1, "gen", &work.to_string_lossy()).await.is_empty());
    set(&hub, SETTING, "on").await;
    // too long
    let r = tool_text(&tool(&ag, EXEC, json!({"code":"nt.add_text('D', 5, 9)\nwhile True: pass","timeout_s":1})).await);
    assert_eq!(r["error"]["type"], "Timeout", "{r}");
    assert_eq!(std::fs::read(&board).unwrap(), before);
    assert!(home.join("neutron/app/cli.py").is_file() && !work.join("neutron").exists());
    ag.shutdown();
}

/// What the worker of `thread` can reach when the thread is sandboxed. Called by sandbox/e2e_tests.rs, which owns the process-wide
/// facts about this machine's sandbox.
#[cfg(unix)]
pub(crate) async fn a_worker_keeps_the_sandbox(ag: &Arc<Agents>, thread: &str, work: &Path, outside: &Path, profile: &str) {
    if python().is_none() { return }
    let code = format!("nt.create('.', '{profile}', kicad_version=9)\nnt.set_outline(40, 30)\nimport os\nout = []\nfor p in ({:?}, {:?}):\n    try:\n        open(p, 'w').close()\n        out.append('ok')\n    except OSError:\n        out.append('refused')\n[os.environ.get('BACKPLANE_SANDBOX', ''), *out]",
        work.join("by-script").to_string_lossy(), outside.join("escape").to_string_lossy());
    let (ok, v) = crate::agents::neutron::call(ag, thread, EXEC, &json!({"code":code}), std::future::pending()).await.unwrap();
    assert!(ok, "[{profile}] {v}");
    let r: Value = serde_json::from_str(v["$content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(r["result"][0].as_str().unwrap().starts_with(profile), "[{profile}] {r}");
    assert_eq!((&r["result"][1], &r["result"][2]), (&json!("ok"), &json!("refused")), "[{profile}] {r}");
    assert!(work.join(format!("{profile}.kicad_pcb")).is_file() && !outside.join("escape").exists(), "[{profile}] the files say the same");
}
