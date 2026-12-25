use super::*;

#[tokio::test]
async fn lock_list_pages_live_and_idle_records() {
    let (_, ag, _home, _work) = locks_up("lk-pages", |_| String::new()).await;
    let waiters: Vec<_> = (0..20)
        .map(|i| party(&format!("job-{i}"), "work", T1, 0))
        .collect();
    let mut owner = party(T1, "thread", T1, 0);
    owner["note"] = json!("🔒".repeat(10_000));
    ag.commit_events(vec![
        json!({"$":"LockChanged","name":"z","lock":{"holder":owner,"waiters":waiters,"ready":false},"at":1}),
        json!({"$":"LockChanged","name":"b","lock":{"holder":party(T2,"thread",T2,0)},"at":2}),
        json!({"$":"LockChanged","name":"a","lock":{"holder":null},"at":3}),
    ]).await;
    let (_, r) = rpc_mcp(
        &ag,
        T1,
        "",
        "tools/call",
        json!({"name":"lock_list","arguments":{"limit":1}}),
    )
    .await;
    let first = tool_text(&r);
    assert_eq!(first["locks"][0]["name"], "b", "{first}");
    assert_eq!(first["total"], 2);
    assert_eq!(first["nextOffset"], 1);
    let second = ag.tool_lock_list(&json!({"offset":1})).await.1;
    assert!(second.get("nextOffset").is_none());
    assert!(second.to_string().len() <= 12 * 1024);
    let row = &second["locks"][0];
    assert_eq!(row["name"], "z");
    assert_eq!(row["ready"], false);
    assert_eq!(row["notesTruncated"], true);
    assert_eq!(row["waiterCount"], 20);
    let more = ag
        .tool_lock_list(&json!({"name":"z","waiterOffset":row["nextWaiterOffset"]}))
        .await
        .1;
    assert_eq!(more["locks"][0]["waiters"][0]["id"], "job-8");
    assert_eq!(ag.tool_lock_list(&json!({"name":"a"})).await.1["total"], 1);
    assert_eq!(
        ag.tool_lock_list(&json!({"name":"absent"})).await.1["total"],
        0
    );
    assert_eq!(
        ag.tool_lock_list(&json!({"includeIdle":true})).await.1["total"],
        3
    );
    ag.shutdown();
}

#[tokio::test]
#[ignore = "manual comparison with the pre-pagination list and MCP encoding"]
async fn lock_list_scale() {
    let (_, ag, _home, _work) = locks_up("lk-scale", |_| String::new()).await;
    {
        let mut w = ag.world.write().await;
        let names: Vec<_> = (0..10_080)
            .map(|i| format!("fixture-lock-{i:05}"))
            .collect();
        let mut owner = party(T1, "thread", T1, 0);
        owner["note"] = json!("building fixture");
        for (i, name) in names.iter().enumerate() {
            let holder = if i < 30 { &owner } else { &Value::Null };
            w.st.insert(
                format!("lock.{name}"),
                json!({"holder":holder,"ready":i<30,"waiters":[]}).to_string(),
            );
        }
        w.st.insert("locks.names".into(), names.join("\n"));
        w.rebuild_active_locks();
    }
    for old in [true, false] {
        let mut samples = vec![];
        let mut bytes = 0;
        for i in 0..12 {
            let start = Instant::now();
            let body = if old {
                let w = ag.world().await;
                json!({"locks":bg::lines(&w.setting("locks.names")).iter().map(|n| {
                    let mut v = lockrec::Lock::read(&w.setting(&format!("lock.{n}"))).json();
                    v["name"] = json!(n);
                    v
                }).collect::<Vec<_>>()})
            } else {
                ag.tool_lock_list(&json!({})).await.1
            };
            let answer = mcp::shaped(true, &body);
            if i > 0 {
                samples.push(start.elapsed().as_micros());
            }
            bytes = answer["content"][0]["text"].as_str().unwrap().len();
            assert_eq!(
                body["locks"].as_array().unwrap().len(),
                if old { 10_080 } else { 30 }
            );
        }
        samples.sort_unstable();
        println!("lock_list old={old} bytes={bytes} median_us={}", samples[5]);
    }
    ag.shutdown();
}
