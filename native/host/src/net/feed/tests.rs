use super::*;
use crate::{hub::Cfg, presenter::Canned};

fn created(id: &str, project: &str, at: u64) -> Value { json!({"$":"ThreadCreated","id":id,"project":project,"title":"T","env":"","branch":"","worktree":"","provider":"claude","model":"","at":at}) }
fn msg(th: &str, n: u64) -> Value { json!({"$":"MessagePosted","thread":th,"msg":format!("m{n}"),"role":"user","text":"hi","at":n}) }

#[test] fn far_a_mirrored_thread_is_never_re_exported() {
    let mut ix = Index::default();
    ix.fold(1, &created("p9~t", "", 1)); ix.fold(2, &msg("p9~t", 2));
    assert!(ix.shared_after(0).is_empty(), "ids with a ~ are mirrors");
}
#[test]
fn far_checkboxes_follow_the_owning_ask_only() {
    let mut ix = Index::default();
    let opened = |id: &str, thread: &str| json!({"$":"AskOpened","id":id,"thread":thread,
        "kind":"input","tool":"ask_user","detail":"Which items?","options":"","at":2});
    let setting = |key: &str, value: &str| json!({"$":"SettingSet","key":key,"value":value,"at":3});
    let rows = [
        created("t", "p", 1), opened("q1", "t"),
        created("peer~t", "peer~p", 1), opened("q2", "peer~t"),
        setting("ask.sel.q2", "1"), setting("ask.sel.missing", "2"),
        setting("ask.sel.q1", "text"), setting("other.q1", "3"),
        setting("ask.sel.q1", "0,6"), setting("ask.sel.q1", ""),
    ];
    for (i, row) in rows.iter().enumerate() { ix.fold(i as u32 + 1, row); }
    assert_eq!(ix.shared_after(0), &[1, 2, 9, 10]);
    assert_eq!(ix.last("p"), 10);
    let rename = |e: &Value| far::change("link", e, &|text, _| text.to_owned());
    assert!(rename(&rows[6]).is_none() && rename(&rows[7]).is_none());
    let mirrors = crate::mirror::Mirrors::default();
    for n in ix.shared_after(0) {
        let change = rename(&rows[*n as usize - 1]).unwrap();
        mirrors.fold("link", &[change]);
        if *n >= 9 {
            mirrors.with_thread("link~t", |st| {
                assert_eq!(st.settings.get("ask.sel.link~q1").map(String::as_str),
                    if *n == 9 { Some("0,6") } else { None });
                assert!(!st.settings.contains_key("ask.sel.q1"));
            }).unwrap();
        }
    }
}

#[test] fn far_epoch_is_the_signature_of_the_first_line_and_the_view() {
    // Far.history: SG.Sign.header("00", 0, first ++ "|view:4")
    let first = r#"{"$":"ProjectCreated","id":"p","title":"t","root":"/","at":1}"#;
    let e = epoch_of(first, 5, 5);
    assert!(e.starts_with("sha256=") && e.len() == 7 + 64);
    assert_eq!(e, sign::header("00", 0, &format!("{first}|view:4")));
    assert_ne!(epoch_of(first, 6, 5), e, "lines this build cannot decode give the history a new identity");
    assert_eq!(epoch_of(first, 6, 5), sign::header("00", 0, &format!("{first}|unknown:1|view:4")));
    assert_ne!(epoch_of("{\"$\":\"other\"}", 5, 5), e);
}
async fn hub(tag: &str) -> (Arc<Hub>, crate::plat::tmp::TempDir) {
    let h = crate::plat::tmp::dir(&format!("feed-{tag}"));
    (Hub::start(Cfg { home: h.to_path_buf(), version: "0.14.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap(), h)
}
#[tokio::test] async fn far_log_answers_a_pull_with_wire_lines_a_page_at_a_time() {
    let (hub, h) = hub("log").await;
    let n0 = hub.store.len() as u64; // (a started hub writes housekeeping lines of its own first)
    let big = "x".repeat(250_000);
    hub.commit_many(&[json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}), created("t1", "p1", 2), msg("t1", 3),
        json!({"$":"DeviceRegistered","token":"SECRETTOKEN","platform":"ios","kind":"alert","thread":"","env":"production","bundle":"b","at":4}),
        json!({"$":"MessagePosted","thread":"t1","msg":"b1","role":"user","text":big,"at":5}), json!({"$":"MessagePosted","thread":"t1","msg":"b2","role":"user","text":big,"at":6}),
        json!({"$":"MessagePosted","thread":"t1","msg":"b3","role":"user","text":"tail","at":7})]).await.unwrap();
    let f = Feed::new(); assert!(f.answer(&hub, 0, "", json!([])).await.is_none(), "not ready: the asker pulls again");
    f.start(&hub).await;
    let cat = f.catalog(&hub).await;
    assert_eq!((cat[0]["id"].as_str(), cat[0]["title"].as_str(), cat[0]["n"].as_u64()), (Some("p1"), Some("P"), Some(n0 + 7)), "{cat}");
    let p1 = f.answer(&hub, 0, "", cat.clone()).await.unwrap();
    assert_eq!(p1["epoch"], epoch(&hub)); assert_eq!(p1["since"], 0);
    let ns: Vec<u64> = p1["items"].as_array().unwrap().iter().map(|i| i["n"].as_u64().unwrap()).collect();
    assert_eq!(ns, vec![n0 + 1, n0 + 2, n0 + 3, n0 + 5], "the device registration is not shared; the first big message fits, the second starts the next page");
    assert_eq!((p1["more"].as_bool(), p1["head"].as_u64()), (Some(true), Some(n0 + 5)));
    let p2 = f.answer(&hub, n0 + 5, &epoch(&hub), cat.clone()).await.unwrap();
    assert_eq!(p2["items"].as_array().unwrap().iter().map(|i| i["n"].as_u64().unwrap()).collect::<Vec<_>>(), vec![n0 + 6, n0 + 7]);
    assert_eq!((p2["more"].as_bool(), p2["head"].as_u64()), (Some(false), Some(hub.store.len() as u64)));
    // another history's epoch is asked from the start
    assert_eq!(f.answer(&hub, n0 + 5, "sha256=other", cat).await.unwrap()["since"], 0);
    assert!(!p1.to_string().contains("SECRETTOKEN"));
    let _ = std::fs::remove_dir_all(h);
}

#[tokio::test] async fn far_a_pull_across_many_slices_and_a_commit_while_it_reads() {
    let (hub, h) = hub("slices").await;
    let n0 = hub.store.len() as u64;
    let evs: Vec<Value> = (0..9000).map(|i| msg("t", i + 10)).collect();
    hub.commit_many(&[json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}), created("t", "p1", 2)]).await.unwrap();
    for c in evs.chunks(1000) { hub.commit_many(c).await.unwrap(); }
    let f = Feed::new(); f.start(&hub).await;
    // the observer is not held up while a pull runs (the lock is taken only to copy numbers)
    let f2 = f.clone(); let hub2 = hub.clone();
    let pull = tokio::spawn(async move { f2.answer(&hub2, 0, "", json!([])).await.unwrap() });
    for i in 0..50u32 { f.observe(&[msg("t", 100_000 + i as u64)], hub.store.len() as u32 + 1 + i) }
    let a = pull.await.unwrap();
    let ns: Vec<u64> = a["items"].as_array().unwrap().iter().map(|i| i["n"].as_u64().unwrap()).collect();
    assert!(ns.windows(2).all(|w| w[0] < w[1]) && ns[0] == n0 + 1, "in order, from the start");
    assert!(a["more"].as_bool().unwrap() || ns.len() >= 9000, "{} items, more={}", ns.len(), a["more"]);
    let _ = std::fs::remove_dir_all(h);
}

#[tokio::test] async fn far_a_shared_commit_landing_mid_answer_reaches_the_mirror_by_the_next_pull() {
    let (hub, h) = hub("mid").await;
    hub.commit_many(&[json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}), created("t1", "p1", 2), msg("t1", 3)]).await.unwrap();
    let f = Feed::new(); f.start(&hub).await;
    let top = hub.store.len() as u64;                       // the answer read the end here ...
    hub.commit(&msg("t1", 4)).await.unwrap();               // ... and a shared line lands before it finished
    f.observe(&[msg("t1", 4)], top as u32 + 1);             // (the writer's observer; the test hub has none of ours registered)
    let a = f.answer_at(&hub, top, 0, "", json!([])).await.unwrap();
    assert!(a["items"].as_array().unwrap().iter().all(|i| i["n"].as_u64().unwrap() <= top), "no line above the end that was read");
    assert_eq!((a["head"].as_u64(), a["more"].as_bool()), (Some(top), Some(false)), "the head is that end, not the log's end now");
    // the mirror takes it: head = top. The push of the new line (n = top + 1, since = top) then lands, not filtered out
    let mirror = crate::net::farstore::FarStore::open(&h).unwrap();
    let items: Vec<far::Item> = a["items"].as_array().unwrap().iter().map(far::Item::of).collect();
    mirror.take("L", "e", 0, top, &items).unwrap();
    let pushed = mirror.take("L", "e", top, top + 1, &[far::Item { n: top + 1, c: msg("t1", 4) }]).unwrap();
    assert_eq!(pushed.events.len(), 1, "the line the pull did not carry arrives with its push");
    // and the next pull carries it too
    let next = f.answer_at(&hub, top + 1, top, &epoch(&hub), json!([])).await.unwrap();
    assert_eq!(next["items"].as_array().unwrap().iter().map(|i| i["n"].as_u64().unwrap()).collect::<Vec<_>>(), vec![top + 1]);
    let _ = std::fs::remove_dir_all(h);
}

#[tokio::test]
async fn feed_advance_checkpoint_off_lock_parity_and_no_lock_hold() {
    let (hub, h) = hub("ckpt_offlock").await;
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}),
        created("t1", "p1", 2),
        msg("t1", 3),
    ]).await.unwrap();
    let f = Feed::new();
    f.start(&hub).await;
    let path = crate::ckpt::dir(hub.store.path()).join("feed.json");
    // Seed initial checkpoint on disk.
    let init_snap = {
        let g = f.st.lock().unwrap();
        (g.0.applied as usize, g.0.clone())
    };
    crate::ckpt::save_json(&path, &hub.store, init_snap.0, crate::ckpt::stamps::FEED, &init_snap.1);
    // Append additional events past the initial checkpoint.
    for i in 0..10u64 {
        hub.commit(&msg("t1", 10 + i)).await.unwrap();
    }
    let target = hub.store.len();
    // Hold `f.st.lock()` across `Index::advance_checkpoint` to prove it never touches the live mutex.
    let _held = f.st.lock().unwrap();
    assert!(Index::advance_checkpoint(&path, &hub.store, target), "off-lock advance_checkpoint must succeed");
    drop(_held);
    let loaded: Index = crate::ckpt::load_json(&path, &hub.store, crate::ckpt::stamps::FEED, |i: &Index| i.applied as usize)
        .expect("advanced feed.json must load cleanly");
    let mut expected = Index::default();
    for (i, l) in hub.store.range(0, target).unwrap().iter().enumerate() {
        if let Ok(e) = serde_json::from_str::<Value>(l) { expected.fold((i + 1) as u32, &e); }
    }
    expected.applied = target as u32;
    expected.built = true;
    assert_eq!(loaded.applied as usize, target);
    assert!(loaded.built);
    assert_eq!(loaded.last("p1"), expected.last("p1"));
    assert_eq!(loaded.shared_after(0), expected.shared_after(0));
    let _ = std::fs::remove_dir_all(h);
}

#[tokio::test]
async fn feed_batched_get_many_parity_and_error_fallback() {
    let (hub, h) = hub("batch_get_many").await;
    let mut evs = vec![
        json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}),
        created("t1", "p1", 2),
    ];
    for i in 0..400u64 {
        // Include multi-byte UTF-8 to verify `count_chars` (answer_at) vs byte len (stream_page).
        evs.push(json!({"$":"MessagePosted","thread":"t1","msg":format!("m{i}"),"role":"user","text":format!("msg-{i}-héllo-🚀"),"at":10 + i}));
    }
    hub.commit_many(&evs).await.unwrap();
    let f = Feed::new();
    f.start(&hub).await;

    let top = hub.store.len() as u64;
    let nums: Vec<u32> = f.with(|ix| ix.shared_after(0).to_vec());
    assert!(nums.len() >= 400);

    // Reference single-line `s.get` loop.
    let single = |room: i64, page_empty: bool, count_chars: bool| {
        let (mut out, mut r, mut stop) = (vec![], room, false);
        for &n in &nums {
            let Ok(line) = hub.store.get(n as usize - 1) else { continue };
            let len = if count_chars { line.chars().count() } else { line.len() } as i64;
            if !(page_empty && out.is_empty()) && len > r { stop = true; break }
            r -= len;
            out.push((n, line));
        }
        (out, r, stop)
    };

    for (room, count_chars) in [(5_000i64, true), (5_000i64, false), (50i64, true), (500_000i64, false)] {
        hub.store.reset_get_many_calls();
        let batched = read_feed_slice(&hub.store, &nums, room, true, count_chars);
        let expected = single(room, true, count_chars);
        assert_eq!(batched, expected, "parity mismatch for room={room} count_chars={count_chars}");
        assert!(hub.store.get_many_calls() > 0, "must use Store::get_many");
    }

    // Error fallback: inject an out-of-bounds line number mid-chunk; `get_many` returns Err and
    // per-line fallback must skip the invalid line while returning all valid lines.
    let mut bad_nums = vec![nums[0], (top as u32) + 999, nums[1], nums[2]];
    let (got, _, stop) = read_feed_slice(&hub.store, &bad_nums, 100_000, true, true);
    assert!(!stop);
    let got_ns: Vec<u32> = got.iter().map(|x| x.0).collect();
    assert_eq!(got_ns, vec![nums[0], nums[1], nums[2]]);

    // End-to-end `answer_at` and `stream_page` parity.
    hub.store.reset_get_many_calls();
    let ans = f.answer_at(&hub, top, 0, "", json!([])).await.unwrap();
    assert!(hub.store.get_many_calls() > 0);
    hub.store.reset_get_many_calls();
    let (ep, from, head, items, more) = f.stream_page(&hub, top, 0, "", 16_000).await.unwrap();
    assert!(hub.store.get_many_calls() > 0);
    assert_eq!(ep, epoch(&hub));
    assert_eq!(from, 0);
    assert!(more);
    assert!(head < top);
    assert!(!items.is_empty());
    assert_eq!(ans["epoch"], ep);
    bad_nums.clear();
    let _ = std::fs::remove_dir_all(h);
}

#[tokio::test]
#[ignore]
async fn bench_feed_get_many_vs_single_get() {
    let (hub, h) = hub("bench_get_many").await;
    hub.commit_many(&[
        json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}),
        created("t1", "p1", 2),
    ]).await.unwrap();
    let payload = "a".repeat(240);
    for c in 0..40u64 {
        let batch: Vec<Value> = (0..250u64).map(|i| {
            let n = c * 250 + i;
            json!({"$":"MessagePosted","thread":"t1","msg":format!("m{n}"),"role":"user","text":format!("{n}:{payload}"),"at":10 + n})
        }).collect();
        hub.commit_many(&batch).await.unwrap();
    }
    // Reopen store with tiny hot window so lines come from DiskIdx / archive rather than `recent`.
    let log_path = hub.store.path().to_path_buf();
    let store = crate::store::Store::open(&log_path).unwrap();
    let total = store.len() as u32;
    let nums: Vec<u32> = (1..=total.min(4096)).collect();

    let t0 = std::time::Instant::now();
    let mut single_cnt = 0usize;
    for _ in 0..5 {
        for &n in &nums {
            if let Ok(line) = store.get(n as usize - 1) { single_cnt += line.len(); }
        }
    }
    let single_ms = t0.elapsed().as_secs_f64() * 1000.0 / 5.0;

    let t1 = std::time::Instant::now();
    let mut batch_cnt = 0usize;
    for _ in 0..5 {
        let (got, _, _) = read_feed_slice(&store, &nums, i64::MAX / 2, true, false);
        for (_, line) in got { batch_cnt += line.len(); }
    }
    let batch_ms = t1.elapsed().as_secs_f64() * 1000.0 / 5.0;
    assert_eq!(single_cnt, batch_cnt);
    println!("feed read_feed_slice (4096 DiskIdx lines): single s.get = {single_ms:.2} ms | batched get_many = {batch_ms:.2} ms ({:.1}x faster)", single_ms / batch_ms.max(0.001));
    let _ = std::fs::remove_dir_all(h);
}
