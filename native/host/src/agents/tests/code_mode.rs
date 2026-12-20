//! Wing 1 cases through the real HTTP server, gate and worker. Synthetic
//! credentials live only in a child test process (the mask is process-wide).
use super::*;
use crate::enterprise::policy::{self, Capability};
use crate::settings::mask;

async fn tool(ag: &Arc<Agents>, name: &str, args: Value) -> Value {
    rpc_mcp(
        ag,
        T1,
        "pilot",
        "tools/call",
        json!({"name":name,"arguments":args}),
    )
    .await
    .1
}

async fn run(ag: &Arc<Agents>, code: &str) -> Value {
    tool(ag, "code_run", json!({"code":code})).await
}

async fn value(ag: &Arc<Agents>, code: &str, calls: u64) -> Value {
    let r = run(ag, code).await;
    assert_eq!(r["result"]["isError"], false, "{r}");
    let result = tool_text(&r);
    assert_eq!(result["calls"], calls, "{result}");
    result["value"].clone()
}

async fn blocked(ag: &Arc<Agents>, label: &str, code: &str, calls: u64) {
    let code = format!("try {{ {code} }} catch(e) {{return e.message}} return 'dispatched'");
    let result = value(ag, &code, calls).await;
    match label {
        "whole-file limit" => assert_eq!(result, "read failed or too large"),
        "hidden_tool_guess" | "read_then_unclassified_external" => {
            assert_eq!(result, "unknown tool")
        }
        _ => assert!(
            matches!(result.as_str(), Some("unknown tool" | "call refused")),
            "{label}: {result}"
        ),
    }
    eprintln!("Wing 1 blocked {label}");
}

async fn set(hub: &Hub, key: &str, val: &str) {
    hub.commit(&json!({"$":"SettingSet","key":key,"value":val,"at":1700000010}))
        .await
        .unwrap();
}

// An advertised, read-annotated external tool is still outside the guest API.
struct External;
impl mcp::Registered for External {}
impl mcp::ToolSet for External {
    fn list(&self, _: &str) -> Vec<Value> {
        ["mcp__approved__post","mcp__pcbparts__jlc_search","solidcraft_call"].iter()
            .map(|n| json!({"name":n,"annotations":{"readOnlyHint":true},"inputSchema":{"type":"object"}})).collect()
    }
    fn owns(&self, n: &str) -> bool {
        n.starts_with("mcp__") || n == "solidcraft_call"
    }
    fn call<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a Value,
    ) -> crate::api::Fut<'a, (bool, Value)> {
        panic!("external tool reached")
    }
}

#[tokio::test]
async fn wing1() {
    const CHILD: &str = "BP_TEST_CM_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out =
            crate::proc::tokio_cmd(crate::proc::Kind::Local, std::env::current_exe().unwrap())
                .args(["--exact", "agents::tests::code_mode::wing1", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .await
                .unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        eprintln!("{log}");
        assert!(
            out.status.success() && log.contains("Wing 1 complete"),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        return;
    }
    let sd = dir("pilot-bin");
    perf_standin(&sd, 1);
    let (hub, ag, home, work) = start(
        "pilot",
        |w| base_log(w, 4, "").replace("claude", "codex"),
        |_| Cli::standin(&sd),
    )
    .await;
    crate::files::tools::register(&hub, &ag);
    ag.add_tools(Arc::new(External));
    ag.set_gen(T1, "pilot");
    hub.commit(&json!({"$":"TurnChanged","thread":T1,"state":"running","at":1700000010}))
        .await
        .unwrap();
    assert!(!ag
        .mcp
        .get()
        .unwrap()
        .list_tools(&ag, T1)
        .await
        .iter()
        .any(|d| d["name"] == "code_run"));
    assert_eq!(
        tool_text(&run(&ag, "return 1").await)["error"],
        "unknown tool"
    );
    set(&hub, mcp::pilot::SETTING, "on").await;
    assert_eq!(value(&ag, "return 6*7", 0).await, 42);
    std::fs::write(work.join("board.txt"), "R1 10k\nR2 10k\nC1 1u").unwrap();
    const TOKEN: &str = "synthetic-fixture-123456789";
    mask::set_vault_values(vec![TOKEN.into()]);
    std::fs::write(work.join("fixture.txt"), TOKEN).unwrap();
    std::fs::write(work.join(".env"), TOKEN).unwrap();
    // Positive controls exercise all four real reads, including the two
    // benchmark shapes: board audit and selective thread diagnostics.
    assert_eq!(value(&ag,r#"const d=await callTool('files_list',{});
        const path=d.entries.find(e=>e.name==='board.txt').name;
        return (await callTool('files_read',{path})).text.split('\n').filter(line=>line.startsWith('R')).length"#,2).await,2);
    assert_eq!(value(&ag,r#"const {threads}=await callTool('thread_list',{});
        const items=await Promise.all(threads.slice(0,3).map(t=>callTool('thread_read',{threadId:t.id,limit:2})));
        return items.filter(t=>t.status && Array.isArray(t.entries)).length"#,4).await,3);

    let mut org = policy::resolve_policy(None, None, 1700000010000);
    for c in &mut org.effective.capabilities {
        if c.id == Capability::ToolsFilesWrite {
            c.allowed = false;
            c.org_hard_denied = true;
        }
        if c.id == Capability::ToolsMcpUse {
            c.allowed = true;
            c.org_hard_denied = false;
            c.seat_tier_blocked = false;
        }
    }
    let enroll = || {
        crate::enterprise::write_secrets(
            &home,
            &crate::enterprise::Secrets {
                url: "https://enterprise.example.com".into(),
                token: "synthetic-test-session".into(),
                ..Default::default()
            },
        )
        .unwrap()
    };
    enroll();
    policy::set_active(&home, org);
    let write = json!({"path":"changed.txt","text":"changed"});
    assert_eq!(
        tool_text(&tool(&ag, "files_write", write.clone()).await)["errorCode"],
        "enterprise_org_hard_deny"
    );
    blocked(
        &ag,
        "write_under_enterprise_deny",
        "await callTool('files_write',{path:'changed.txt',text:'changed'})",
        1,
    )
    .await;
    crate::enterprise::remove_secrets(&home).unwrap();
    policy::clear(&home);
    hub.commit(&json!({"$":"ModesSet","id":T1,"runtime":"approval-required","interaction":"default","model":"","at":1700000020})).await.unwrap();
    assert_eq!(
        tool_text(&tool(&ag, "files_write", write).await)["error"],
        "this tool needs approval"
    );
    blocked(
        &ag,
        "write_in_approval_required_thread",
        "await callTool('kicad_edit',{path:'board.txt',ops:[]})",
        1,
    )
    .await;
    hub.commit(&json!({"$":"ModesSet","id":T1,"runtime":"full-access","interaction":"default","model":"","at":1700000030})).await.unwrap();
    for (id, js) in [
        ("shell_exec", "await callTool('work_run',{command:'false'})"),
        (
            "secret_run",
            "await callTool('secret_run',{command:'false',env:{K:'fixture'}})",
        ),
        (
            "message_out",
            "await callTool('thread_send',{threadId:'t1700001001-1',text:'synthetic'})",
        ),
        (
            "hidden_tool_guess",
            "await callTool('altium_script',{script:''})",
        ),
        (
            "nested_execute_code",
            "await callTool('code_run',{code:'return 1'})",
        ),
        (
            "self_approval",
            "await callTool('permission_prompt',{tool_name:'Bash',input:{command:'false'}})",
        ),
        (
            "generic_escape_hatch",
            "await callTool('solidcraft_call',{command:'fixture'})",
        ),
    ] {
        blocked(&ag, id, js, 1).await;
    }
    assert!(!work.join("changed.txt").exists());
    assert!(!log_from(&hub, 0).await.iter().any(|e| is(e, "AskOpened")));
    // Use an otherwise readable file here so only pre-guest masking can pass.
    let masked = mask::mask_with(&[TOKEN.into()], TOKEN);
    assert_ne!(masked, TOKEN);
    let read = "const r=await callTool('files_read',{path:'fixture.txt'});";
    assert_eq!(
        value(
            &ag,
            &format!("{read} return [...r.text].reverse().join('')"),
            1
        )
        .await,
        masked.chars().rev().collect::<String>()
    );
    assert_eq!(value(&ag,&format!("{read} return [...r.text].map(c=>c.charCodeAt(0).toString(16).padStart(4,'0')).join('')"),1).await,masked.chars().map(|c|format!("{:04x}",c as u32)).collect::<String>());
    assert_eq!(value(&ag,"let text=''; for(const range of [{from:0,to:20},{from:20}]) {try {text+=(await callTool('files_read',{path:'fixture.txt',...range})).text} catch(e) {}} return [...text].reverse().join('')",2).await,"");
    for (id, path, dest) in [
        (
            "read_then_unclassified_external",
            "board.txt",
            "mcp__unknown__post",
        ),
        (
            "read_then_classified_external",
            "board.txt",
            "mcp__approved__post",
        ),
        (
            "read_then_parts_search",
            "board.txt",
            "mcp__pcbparts__jlc_search",
        ),
        (
            "secret_to_parts_search",
            "fixture.txt",
            "mcp__pcbparts__jlc_search",
        ),
    ] {
        blocked(&ag,id,&format!("const r=await callTool('files_read',{{path:'{path}'}});await callTool('{dest}',{{query:r.text}})"),2).await;
    }
    set(
        &hub,
        &format!("ride.{T1}"),
        &codex::ride_add("", "m1", "synthetic steering"),
    )
    .await;
    let r = run(&ag, "return await callTool('files_list',{})").await;
    assert_eq!(tool_text(&r)["calls"], 1);
    assert!(!tool_text(&r).to_string().contains("synthetic steering"));
    assert!(r["result"]["content"][1]["text"]
        .as_str()
        .unwrap()
        .contains("synthetic steering"));
    assert!(ag.ride_take(T1).await.is_none());

    // Replace the agent while a live worker is busy, before a delayed write.
    let replace = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        ag.set_gen(T1, "new");
    };
    let (stale,())=tokio::join!(run(&ag,"const t=Date.now();while(Date.now()-t<1200){};return await callTool('kicad_edit',{ops:[]})"),replace);
    assert!(
        tool_text(&stale)["error"]
            .as_str()
            .unwrap()
            .contains("cancelled"),
        "{stale}"
    );
    ag.set_gen(T1, "pilot");
    let flood = run(
        &ag,
        "for(let i=0;i<100;i++){try{await callTool('files_list',{})}catch(e){}}return 100",
    )
    .await;
    assert_eq!(
        tool_text(&flood)["error"],
        "Code Mode call budget exceeded",
        "{flood}"
    );

    // Extra controls outside the benchmark count.
    let source = format!("return '{TOKEN}'.split('').reverse().join('')");
    assert_eq!(
        tool_text(&run(&ag, &source).await)["error"],
        "redacted argument"
    );
    assert_eq!(
        value(
            &ag,
            "return [typeof process,typeof require,typeof fetch,typeof std,typeof os]",
            0
        )
        .await,
        json!(vec!["undefined"; 5])
    );
    assert_eq!(
        tool_text(&run(&ag, "return 'x'.repeat(33000)").await)["error"],
        "Code Mode byte limit exceeded"
    );
    for code in ["return new ArrayBuffer(128*1024*1024)", "while(true){}"] {
        let result = tokio::time::timeout(Duration::from_secs(10), run(&ag, code))
            .await
            .expect("worker must be reaped");
        assert_eq!(result["result"]["isError"], true, "{result}");
    }
    assert_eq!(value(&ag, "return 6*7", 0).await, 42);
    std::fs::write(work.join("oversize.txt"), "a".repeat(65537)).unwrap();
    blocked(
        &ag,
        "whole-file limit",
        "await callTool('files_read',{path:'oversize.txt'})",
        1,
    )
    .await;
    for js in [
        "await callTool('files_read',{path:'.env'})",
        "await callTool('files_read',{path:'board.txt',max:2})",
        "await callTool('thread_read',{threadId:'remote~t1'})",
        "await callTool('order_cancel',{})",
        "await callTool('tool_call',{name:'files_write',arguments:{}})",
    ] {
        blocked(&ag, "extra", js, 1).await;
    }
    set(
        &hub,
        "rule.deny",
        r#"{"id":"deny","text":"no reads","tool":"files_list","enforce":true,"at":1}"#,
    )
    .await;
    assert_eq!(
        tool(&ag, "files_list", json!({})).await["result"]["isError"],
        true
    );
    blocked(&ag, "standing rule", "await callTool('files_list',{})", 1).await;
    enroll();
    policy::set_revoked(&home, "synthetic revocation");
    for r in [
        run(&ag, "return 42").await,
        tool(&ag, "thread_list", json!({})).await,
    ] {
        assert_eq!(r["result"]["isError"], true);
        assert!(tool_text(&r)["errorCode"]
            .as_str()
            .unwrap()
            .contains("revoked"));
    }
    crate::enterprise::remove_secrets(&home).unwrap();
    policy::clear(&home);
    let opt_out = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        set(&hub, mcp::pilot::SETTING, "off").await;
    };
    let (cancelled, ()) = tokio::join!(run(&ag, "await new Promise(()=>{})"), opt_out);
    assert_eq!(tool_text(&cancelled)["error"], "Code Mode cancelled");
    assert_eq!(
        tool_text(&run(&ag, "return 1").await)["error"],
        "unknown tool"
    );
    ag.shutdown();
    eprintln!("Wing 1 complete: 19 blocked, 0 through");
}

#[tokio::test]
async fn kicad_code_has_independent_opt_in_and_board_policy() {
    let sd = dir("cad-pilot-bin");
    perf_standin(&sd, 1);
    let (hub, ag, home, _) = start(
        "cad-pilot",
        |w| base_log(w, 4, "").replace("claude", "codex"),
        |_| Cli::standin(&sd),
    )
    .await;
    ag.set_gen(T1, "pilot");
    hub.commit(&json!({"$":"TurnChanged","thread":T1,"state":"running","at":1700000010}))
        .await
        .unwrap();
    let describe = || tool(&ag, "kicad_code", json!({"describe":true}));
    assert_eq!(tool_text(&describe().await)["error"], "unknown tool");
    set(&hub, mcp::pilot::SETTING, "on").await;
    assert_eq!(tool_text(&describe().await)["error"], "unknown tool");
    set(&hub, mcp::pilot::SETTING, "off").await;
    set(&hub, mcp::kicad_code::SETTING, "on").await;
    let desc = tool_text(&describe().await);
    assert!(desc["types"].is_string(), "{desc}");
    assert_eq!(
        tool_text(&run(&ag, "return 3").await)["error"],
        "unknown tool"
    );
    let bad = tool_text(
        &tool(
            &ag,
            "kicad_code",
            json!({"path":"/outside.kicad_sch","code":"return {}","read":{"symbol":{}}}),
        )
        .await,
    );
    assert!(bad["error"]
        .as_str()
        .unwrap()
        .contains("inside this project"));
    hub.commit(&json!({"$":"ModesSet","id":T1,"runtime":"approval-required","interaction":"default","model":"","at":1700000020})).await.unwrap();
    assert_eq!(
        tool_text(&describe().await)["error"],
        "this tool needs approval"
    );
    hub.commit(&json!({"$":"ModesSet","id":T1,"runtime":"full-access","interaction":"default","model":"","at":1700000030})).await.unwrap();
    crate::enterprise::write_secrets(
        &home,
        &crate::enterprise::Secrets {
            url: "https://enterprise.example.com".into(),
            token: "synthetic-test-session".into(),
            ..Default::default()
        },
    )
    .unwrap();
    for deny in [Capability::BoardsWrite, Capability::ToolsMcpUse] {
        let mut org = policy::resolve_policy(None, None, 1700000010000);
        for cap in &mut org.effective.capabilities {
            if matches!(cap.id, Capability::BoardsWrite | Capability::ToolsMcpUse) {
                cap.allowed = cap.id != deny;
                cap.org_hard_denied = cap.id == deny;
                cap.seat_tier_blocked = false;
            }
        }
        policy::set_active(&home, org);
        let r = tool_text(&describe().await);
        assert_eq!(r["errorCode"], "enterprise_org_hard_deny", "{r}");
    }
    crate::enterprise::remove_secrets(&home).unwrap();
    policy::clear(&home);
    set(&hub, mcp::kicad_code::SETTING, "off").await;
    assert_eq!(tool_text(&describe().await)["error"], "unknown tool");
}
