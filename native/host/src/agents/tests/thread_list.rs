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

#[tokio::test]
async fn thread_page_parity_settled_turn_query_and_visibility() {
    let bin = dir("thread-page-parity-bin");
    perf_standin(&bin, 1);
    let (_hub, ag, _home, _work) = start(
        "thread-page-parity",
        |work| {
            let mut log = base_log(work, 1, "");
            for (id, project, title, at) in [
                ("active_alpha", "p1", "Alpha Build", 1700000100),
                ("settled_alpha", "p1", "Alpha Old", 1700000090),
                ("archived_beta", "p1", "Beta Archived", 1700000080),
                ("unicode_t", "p1", "设计 Review", 1700000070),
                ("run999", "p1", "Mail run", 1700000060),
                ("other_active", "p2", "Alpha Other", 1700000110),
                ("other_settled", "p2", "Other Settled", 1700000050),
            ] {
                log += &format!(
                    "{}\n",
                    json!({"$":"ThreadCreated","id":id,"title":title,"project":project,"provider":"claude","at":at})
                );
            }
            log += &format!("{}\n", json!({"$":"ThreadSettled","id":"settled_alpha","at":1700000120}));
            log += &format!("{}\n", json!({"$":"ThreadArchived","id":"archived_beta","archived":true,"at":1700000121}));
            log += &format!("{}\n", json!({"$":"ThreadSettled","id":"other_settled","at":1700000122}));
            log
        },
        |_| Cli::standin(&bin),
    )
    .await;

    // Default (settled: false) on p1: T1, active_alpha, unicode_t visible; settled_alpha & archived_beta hidden; run999 excluded.
    let r = ag.tool_list(T1, &json!({})).await.1;
    assert_eq!(r["total"], 3, "{r}");
    assert_eq!(r["hidden"], 2, "{r}");
    let ids: Vec<&str> = r["threads"].as_array().unwrap().iter().map(|x| x["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["active_alpha", "unicode_t", T1]);

    // settled: true includes settled_alpha and archived_beta, no `hidden` field.
    let r_all = ag.tool_list(T1, &json!({"settled": true})).await.1;
    assert_eq!(r_all["total"], 5, "{r_all}");
    assert!(r_all.get("hidden").is_none());

    // Case-insensitive ASCII query matches active_alpha and counts settled_alpha in hidden.
    let r_q = ag.tool_list(T1, &json!({"query": "ALPHA"})).await.1;
    assert_eq!(r_q["total"], 1, "{r_q}");
    assert_eq!(r_q["hidden"], 1, "{r_q}");
    assert_eq!(r_q["threads"][0]["id"], "active_alpha");

    // Unicode query works.
    let r_u = ag.tool_list(T1, &json!({"query": "设计"})).await.1;
    assert_eq!(r_u["total"], 1, "{r_u}");
    assert_eq!(r_u["threads"][0]["id"], "unicode_t");

    // Cross-project (project: None, like bot/far caller): includes other_active, hides other_settled too.
    let (_, r_cross) = ag.thread_page(T1, None, &json!({})).await;
    assert_eq!(r_cross["total"], 4, "{r_cross}");
    assert_eq!(r_cross["hidden"], 3, "{r_cross}");

    ag.shutdown();
}

#[tokio::test]
#[ignore = "release microbenchmark for thread_page at 14k settled + 400 active scale"]
async fn bench_thread_page_14k() {
    let bin = dir("thread-page-14k-bin");
    perf_standin(&bin, 1);
    let n_settled = 14_000usize;
    let n_active = 400usize;
    let (_hub, ag, _home, _work) = start(
        "thread-page-14k",
        |work| {
            let mut log = base_log(work, 1, "");
            for i in 0..n_settled {
                let id = format!("s{i:05}");
                log += &format!(
                    "{}\n{}\n",
                    json!({"$":"ThreadCreated","id":id,"title":format!("Settled thread {i}"),"project":"p1","provider":"claude","at":1700000000 + i}),
                    json!({"$":"ThreadSettled","id":id,"at":1700020000 + i}),
                );
            }
            for i in 0..n_active {
                let id = format!("a{i:04}");
                log += &format!(
                    "{}\n",
                    json!({"$":"ThreadCreated","id":id,"title":format!("Active thread {i}"),"project":"p1","provider":"claude","at":1700050000 + i}),
                );
            }
            log
        },
        |_| Cli::standin(&bin),
    )
    .await;

    // Simulate old `thread_page` resting-set allocation + double model.read + full ID clone.
    let iters = 15usize;
    let mut old_us = Vec::with_capacity(iters);
    let mut new_us = Vec::with_capacity(iters);
    for i in 0..=iters {
        let t0 = Instant::now();
        {
            let ids: Vec<String> = {
                let m = ag.hub.model().await;
                m.threads.iter().filter(|(id, t)| !t.deleted && t.project == "p1" && !crate::state::is_mail_run_id(id)).map(|(id, _)| id.clone()).collect()
            };
            let resting: std::collections::HashSet<String> = {
                let w = ag.world().await;
                w.threads.iter().filter(|(id, t)| (t.settled || t.archived) && t.project == "p1"
                    && !w.bg_nonempty.contains_key(*id) && !w.watch_nonempty.contains_key(*id))
                    .map(|(id, _)| id.clone()).collect()
            };
            let rows = {
                let m = ag.hub.model().await;
                let mut hits: Vec<_> = ids.iter().filter_map(|id| m.threads.get(id).map(|t| (id, t))).collect();
                hits.retain(|(id, t)| t.turn == "running" || t.pending > 0 || !resting.contains(*id));
                let cmp = |a: &(&String, &crate::model::ThreadMeta), b: &(&String, &crate::model::ThreadMeta)| {
                    b.1.activity.cmp(&a.1.activity).then_with(|| a.0.cmp(b.0))
                };
                if hits.len() > 40 { hits.select_nth_unstable_by(40, cmp); }
                let end = hits.len().min(40);
                let w = &mut hits[..end];
                w.sort_unstable_by(cmp);
                w.iter().map(|(id, t)| tools::ListRow::from_meta(id, t)).collect::<Vec<_>>()
            };
            let _ = ag.threads_json(rows).await;
        }
        if i > 0 { old_us.push(t0.elapsed().as_micros()); }

        let t1 = Instant::now();
        let (_, body) = ag.thread_page(T1, Some("p1"), &json!({})).await;
        if i > 0 { new_us.push(t1.elapsed().as_micros()); }
        assert_eq!(body["total"], n_active + 1);
        assert_eq!(body["hidden"], n_settled);
    }
    old_us.sort_unstable();
    new_us.sort_unstable();
    let old_med = old_us[iters / 2] as f64 / 1000.0;
    let new_med = new_us[iters / 2] as f64 / 1000.0;
    println!(
        "BENCH_THREAD_PAGE_14K old_median_ms={old_med:.2} new_median_ms={new_med:.2} speedup={:.2}x",
        old_med / new_med.max(0.001)
    );
    ag.shutdown();
}
