use super::*;

#[tokio::test]
async fn thread_list_scope_order_and_paging() {
    let bin = dir("thread-page-bin");
    perf_standin(&bin, 1);
    let (_hub, ag, _home, _work) = start(
        "thread-page",
        |work| {
            let mut log = base_log(work, 1, "");
            for (id, project, at) in [
                ("run42", "p1", 1700000030),
                ("removed", "p1", 1700000020),
                ("other", "p2", 1700000040),
                ("b", "p1", 1700000010),
                ("a", "p1", 1700000010),
            ] {
                log += &format!(
                    "{}\n",
                    json!({"$":"ThreadCreated","id":id,"title":"Shared","project":project,
                "provider":"claude","at":at})
                );
            }
            log += &format!(
                "{}\n",
                json!({"$":"ThreadDeleted","id":"removed","at":1700000050})
            );
            log
        },
        |_| Cli::standin(&bin),
    )
    .await;
    let (_, r) = rpc_mcp(
        &ag,
        T1,
        "",
        "tools/call",
        json!({"name":"thread_list","arguments":{"limit":1}}),
    )
    .await;
    let first = tool_text(&r);
    assert_eq!(first["total"], 3, "{first}");
    assert_eq!(first["threads"][0]["id"], "a");
    assert_eq!(first["nextOffset"], 1);
    let second = ag
        .tool_list(T1, &json!({"offset":first["nextOffset"]}))
        .await
        .1;
    assert_eq!(second["threads"][0]["id"], "b");
    assert_eq!(second["threads"][1]["id"], T1);
    assert!(second.get("nextOffset").is_none());
    assert_eq!(
        ag.tool_list(T1, &json!({"query":"SHARED","turn":"idle"}))
            .await
            .1["total"],
        2
    );
    assert_eq!(
        ag.tool_list(T1, &json!({"query":"run42"})).await.1["total"],
        0
    );
    assert_eq!(
        ag.tool_list(T1, &json!({"turn":"running"})).await.1["total"],
        0
    );
    let past = ag.tool_list(T1, &json!({"offset":u64::MAX})).await.1;
    assert_eq!(past["threads"], json!([]));
    assert!(past.get("nextOffset").is_none());
    let (ok, far) = ag
        .far_serve("link", "from", "thread_list", &json!({"limit":1}))
        .await;
    assert!(ok);
    assert_eq!(far["total"], 4);
    assert_eq!(far["threads"][0]["id"], "other");
    let (_, far) = ag
        .far_serve(
            "link",
            "from",
            "thread_list",
            &json!({"project":"fixture","offset":1}),
        )
        .await;
    assert_eq!(far, second);
    // A single enormous title must not obscure following threads or stall paging.
    ag.commit_events(vec![json!({"$":"ThreadCreated","id":"huge","project":"p1",
        "title":"界".repeat(20_000),"provider":"claude","at":1700000100})])
        .await;
    let big = ag.tool_list(T1, &json!({})).await.1;
    assert_eq!(big["threads"][0]["id"], "huge");
    assert_eq!(big["threads"][0]["truncated"], true);
    assert_eq!(big["nextOffset"], 1);
    assert!(big.to_string().len() <= 12 * 1024);
    ag.shutdown();
}

#[tokio::test]
#[ignore = "manual comparison with the pre-pagination list and MCP encoding"]
async fn thread_list_scale() {
    let bin = dir("thread-scale-bin");
    perf_standin(&bin, 1);
    let (_, ag, _home, _work) = start("thread-scale",
        |work| base_log(work,2111,"").replace("Fixture ", "Review the fixture build logs and verify that the selected checks pass for thread "),
        |_| Cli::standin(&bin)).await;
    for old in [true, false] {
        let mut samples = vec![];
        let mut bytes = 0;
        for i in 0..12 {
            let start = Instant::now();
            let body = if old {
                let project = ag.world().await.threads[T1].project.clone();
                let mut rows: Vec<_> = ag
                    .hub
                    .model()
                    .await
                    .threads
                    .iter()
                    .filter(|(_, t)| !t.deleted && t.project == project)
                    .map(|(k, t)| tools::ListRow::from_meta(k, t))
                    .collect();
                rows.sort_by(|a, b| a.id.cmp(&b.id));
                rows.retain(|r| !crate::state::is_mail_run_id(&r.id));
                let out = ag.threads_json(rows).await;
                json!({"threads":out})
            } else {
                ag.tool_list(T1, &json!({})).await.1
            };
            let answer = mcp::shaped(true, &body);
            if i > 0 {
                samples.push(start.elapsed().as_micros());
            }
            bytes = answer["content"][0]["text"].as_str().unwrap().len();
            if old {
                assert_eq!(body["threads"].as_array().unwrap().len(), 2111);
            } else {
                assert_eq!(body["total"], 2111);
                assert_eq!(body["nextOffset"], 40);
                assert!(bytes <= 12 * 1024);
            }
        }
        samples.sort_unstable();
        println!(
            "thread_list old={old} bytes={bytes} median_us={}",
            samples[5]
        );
    }
    ag.shutdown();
}
