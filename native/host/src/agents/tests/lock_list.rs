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
        T3,
        "",
        "tools/call",
        json!({"name":"lock_list","arguments":{"limit":1}}),
    )
    .await;
    let first = tool_text(&r);
    assert_eq!(first["locks"][0]["name"], "b", "{first}");
    assert_eq!(first["total"], 2);
    assert_eq!(first["nextOffset"], 1);
    let second = ag.tool_lock_list(T3, &json!({"offset":1})).await.1;
    assert!(second.get("nextOffset").is_none());
    assert!(second.to_string().len() <= 12 * 1024);
    let row = &second["locks"][0];
    assert_eq!(row["name"], "z");
    assert_eq!(row["ready"], false);
    assert_eq!(row["notesTruncated"], true);
    assert_eq!(row["waiterCount"], 20);
    let more = ag
        .tool_lock_list(T3, &json!({"name":"z","waiterOffset":row["nextWaiterOffset"]}))
        .await
        .1;
    assert_eq!(more["locks"][0]["waiters"][0]["id"], "job-8");
    assert_eq!(ag.tool_lock_list(T3, &json!({"name":"a"})).await.1["total"], 1);
    assert_eq!(
        ag.tool_lock_list(T3, &json!({"name":"absent"})).await.1["total"],
        0
    );
    assert_eq!(
        ag.tool_lock_list(T3, &json!({"includeIdle":true})).await.1["total"],
        3
    );
    ag.shutdown();
}

/// A page is cut at 40 locks and next to nobody asks for the second one: what the caller holds or waits for, then its project's, must be on the first.
#[tokio::test]
async fn lock_list_puts_the_callers_own_first() {
    let (_, ag, _home, _work) = locks_up("lk-near", |_| {
        format!(
            "{}\n",
            json!({"$":"ThreadCreated","id":"away","title":"Away","project":"p2","provider":"claude","at":1700000009})
        )
    })
    .await;
    let mut log: Vec<_> = (0..60)
        .map(|i| json!({"$":"LockChanged","name":format!("a-{i:02}"),"lock":{"holder":party("away","thread","away",0)},"at":1}))
        .collect();
    log.extend([
        json!({"$":"LockChanged","name":"m-project","lock":{"holder":party(T2,"thread",T2,0)},"at":2}),
        json!({"$":"LockChanged","name":"y-held","lock":{"holder":party(T1,"thread",T1,0)},"at":3}),
        json!({"$":"LockChanged","name":"z-waited","lock":{"holder":party("away","thread","away",0),"waiters":[party("job","work",T1,0)]},"at":4}),
        json!({"$":"LockChanged","name":"b-free","lock":{"holder":null},"at":5}),
    ]);
    ag.commit_events(log).await;
    let names = |r: &Value| -> Vec<String> {
        r["locks"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap().into()).collect()
    };
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"lock_list","arguments":{}})).await;
    let first = tool_text(&r);
    assert_eq!(names(&first)[..4], ["y-held", "z-waited", "m-project", "a-00"], "{first}");
    assert_eq!((&first["total"], first["nextOffset"].is_u64()), (&json!(63), true), "the rest is counted and can be asked for");
    // Every lock is on exactly one page.
    let mut all = names(&first);
    let mut page = first;
    while page["nextOffset"].is_u64() {
        page = ag.tool_lock_list(T1, &json!({"offset":page["nextOffset"]})).await.1;
        all.extend(names(&page));
    }
    assert_eq!(all.len(), 63);
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 63);
    // Free ones still come after every lock in use.
    let r = ag.tool_lock_list(T1, &json!({"includeIdle":true,"limit":100})).await.1;
    assert_eq!(names(&r).last().unwrap(), "b-free", "{r}");
    // Another project's thread sees its own first.
    let r = ag.tool_lock_list("away", &json!({"limit":1})).await.1;
    assert_eq!(names(&r), ["a-00"]);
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
                ag.tool_lock_list(T1, &json!({})).await.1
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

/// One post claims many files, and each claim is a lock: its holder and note are told once, and the claims come after the locks that have a name.
#[tokio::test]
async fn lock_list_tells_a_holder_once_and_puts_file_claims_after_named_locks() {
    let (_, ag, _home, _work) = locks_up("lk-claims", |_| String::new()).await;
    let claim = |note: &str| { let mut p = party(T2, "thread", T2, 0); p["note"] = json!(note); p };
    let mut log: Vec<_> = (0..20)
        .map(|i| json!({"$":"LockChanged","name":format!("file-{i:016x}"),"lock":{"holder":claim(if i < 19 { "claim rp1-1 in #amp" } else { "claim rp1-2 in #amp" })},"at":1}))
        .collect();
    log.push(json!({"$":"LockChanged","name":"mac-heavy","lock":{"holder":claim("all tests"),"waiters":[party("job","work",T3,0)]},"at":2}));
    log.push(json!({"$":"LockChanged","name":format!("file-{:016x}", 99),"lock":{"holder":party(T1,"thread",T1,0)},"at":2}));
    ag.commit_events(log).await;
    let (_, r) = rpc_mcp(&ag, T1, "", "tools/call", json!({"name":"lock_list","arguments":{}})).await;
    let r = tool_text(&r);
    let rows = r["locks"].as_array().unwrap();
    assert_eq!((rows.len(), &r["total"]), (22, &json!(22)));
    assert_eq!((&rows[0]["holder"]["id"], &rows[1]["name"]), (&json!(T1), &json!("mac-heavy")), "the caller's own, then the named: {r}");
    assert_eq!(rows[1]["waiters"][0]["id"], "job");
    assert_eq!(rows[2]["holder"]["note"], "claim rp1-1 in #amp");
    for row in &rows[3..21] {
        assert_eq!(row["holder"], json!({"sameAs":rows[2]["name"]}), "{r}");
        assert_eq!(row["ready"], rows[2]["ready"]);
    }
    assert_eq!(rows[21]["holder"]["note"], "claim rp1-2 in #amp", "another post's claim says its own");
    // a page of its own names its holder
    let second = ag.tool_lock_list(T1, &json!({"offset":5})).await.1;
    assert_eq!(second["locks"][0]["holder"]["id"], T2, "{second}");
    ag.shutdown();
}
