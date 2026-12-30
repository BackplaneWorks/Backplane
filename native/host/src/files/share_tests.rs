use super::*;

fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::canonical(&format!("share-{n}")) }

#[test] fn the_rule_is_applied_to_the_handle_opened() {
    let d = tmp("handle"); let (proj, out, home) = (d.join("proj"), d.join("out"), d.join("home"));
    for x in [&proj, &out, &home] { std::fs::create_dir_all(x).unwrap() }
    std::fs::write(proj.join("a.zip"), b"in").unwrap(); std::fs::write(out.join("b.zip"), b"out").unwrap();
    let roots = vec![proj.clone()];
    let o = open_checked(Who::Native, &roots, &home, &s(&proj.join("a.zip"))).unwrap();
    assert_eq!((o.real.clone(), o.md.len()), (proj.join("a.zip"), 2), "the handle's own path and size");
    // a path that is a link when opened is never followed: a swap of the checked file for a link to one outside fails at the open
    crate::plat::fs::symlink(out.join("b.zip"), proj.join("swapped.zip")).unwrap();
    assert!(open_real(Who::Native, &roots, &home, &proj.join("swapped.zip")).is_err(), "O_NOFOLLOW");
    // a file the handle says is outside the roots is refused even when opened by a path inside
    assert_eq!(open_real(Who::Native, &roots, &home, &out.join("b.zip")).err(), Some("that file is not in a project"));
    assert!(open_checked(Who::Native, &roots, &home, &s(&proj)).is_err(), "a folder");
}

#[test] fn the_store_is_private_from_its_first_byte_and_revokes_say_when_they_fail() {
    let d = tmp("mutate");
    let sh = Share { id: "a".into(), token: "t".repeat(48), path: "/p/a.zip".into(), name: "a.zip".into(), size: 1, thread: "t1".into(), created: 1, expires: u64::MAX, tailnet: false, url: String::new() };
    mutate(&d, |v| v.push(sh.clone())).unwrap();
    assert_eq!(drop_shares(&d, Some("nope")).unwrap_err(), "no such share");
    let (left, went) = drop_shares(&d, Some("a")).unwrap(); assert!(left.is_empty() && went);
    assert!(!d.join("shares-v1.json.tmp").exists());
    // a store that cannot be written: the revoke says so and the share stays
    mutate(&d, |v| v.push(sh.clone())).unwrap();
    #[cfg(unix)] {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o500)).unwrap();
        let r = drop_shares(&d, Some("a"));
        std::fs::set_permissions(&*d, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(r.unwrap_err().starts_with("could not save the shares"), "reported");
        assert_eq!(load(&d).len(), 1, "not revoked on disk, and not said to be");
    }
}

fn s(p: &Path) -> String { p.to_string_lossy().into_owned() }

#[test] fn a_file_under_a_root_is_served_and_nothing_else_is() {
    let d = tmp("rule"); let (proj, home, out) = (d.join("proj"), d.join("home"), d.join("out"));
    for x in [&proj, &home, &out, &proj.join("mfg"), &proj.join(".git"), &proj.join(".backplane"), &proj.join("sub/.ssh"), &home.join("attachments"), &home.join("secrets")] { std::fs::create_dir_all(x).unwrap() }
    let w = |p: &Path| std::fs::write(p, b"x").unwrap();
    for f in ["mfg/board.zip", "a.step", ".git/config", ".env", ".env.local", "id_rsa", "id_ed25519.pub", "server.pem", "k.key", "sub/.ssh/known_hosts", ".backplane/review.md", ".hidden", "credentials.json", ".backplane.json"] { w(&proj.join(f)) }
    w(&out.join("x.zip")); w(&home.join("attachments/a.png")); w(&home.join("secrets/vault.json")); w(&home.join("token"));
    let roots = vec![proj.clone(), home.join("attachments")];
    let ok = |p: &str| check(&roots, &home, p).map(|(r, _)| r);
    assert_eq!(ok(&s(&proj.join("mfg/board.zip"))).unwrap(), proj.join("mfg/board.zip"));
    assert!(ok(&s(&proj.join("a.step"))).is_ok() && ok(&s(&proj.join(".backplane/review.md"))).is_ok() && ok(&s(&proj.join(".backplane.json"))).is_ok());
    assert!(ok(&s(&home.join("attachments/a.png"))).is_ok(), "the hub's attachments are the person's own files");
    for bad in [".git/config", ".env", ".env.local", "id_rsa", "id_ed25519.pub", "server.pem", "k.key", "sub/.ssh/known_hosts", ".hidden", "credentials.json"] {
        assert_eq!(ok(&s(&proj.join(bad))).unwrap_err(), "that file is not shared", "{bad}");
    }
    assert_eq!(ok(&s(&out.join("x.zip"))).unwrap_err(), "that file is not in a project");
    assert_eq!(ok(&s(&home.join("secrets/vault.json"))).unwrap_err(), "that file is not shared", "a vault, even were its home a root");
    assert_eq!(check(&[home.clone()], &home, &s(&home.join("token"))).unwrap_err(), "that file is not shared", "nothing of the hub's home but its two folders");
    assert_eq!(ok(&s(&proj.join("mfg"))).unwrap_err(), "not a file");
    assert_eq!(ok(&s(&proj.join("none.txt"))).unwrap_err(), "no such file");
    for bad in ["mfg/board.zip", "", "/", &format!("{}/mfg/../a.step", s(&proj)), &format!("{}/./a.step", s(&proj)), "/etc/pass\0wd"] { assert!(ok(bad).is_err(), "{bad:?}") }
    assert!(ok(&format!("file://{}", s(&proj.join("a.step")))).is_ok());
    // a link inside the project to a file outside it is the file outside it
    crate::plat::fs::symlink(out.join("x.zip"), proj.join("link.zip")).unwrap();
    assert_eq!(ok(&s(&proj.join("link.zip"))).unwrap_err(), "that file is not in a project");
    crate::plat::fs::symlink(&out, proj.join("outdir")).unwrap();
    assert!(ok(&s(&proj.join("outdir/x.zip"))).is_err());
    // a link to a secret is a secret
    crate::plat::fs::symlink(proj.join(".env"), proj.join("env.txt")).unwrap();
    assert!(ok(&s(&proj.join("env.txt"))).is_err());
}

#[test] fn roots_are_live_projects_and_worktrees_never_the_home_or_slash() {
    let d = tmp("roots"); let home = d.join("home"); std::fs::create_dir_all(home.join("attachments")).unwrap();
    let (a, b, wt) = (d.join("a"), d.join("b"), d.join("wt")); for x in [&a, &b, &wt] { std::fs::create_dir_all(x).unwrap() }
    let mut m = crate::model::Model::default();
    m.projects.insert("p1".into(), crate::model::ProjectMeta { title: "a".into(), root: s(&a), removed: false });
    m.projects.insert("p2".into(), crate::model::ProjectMeta { title: "b".into(), root: s(&b), removed: true });
    m.projects.insert("p3".into(), crate::model::ProjectMeta { title: "h".into(), root: crate::plat::dirs::home_or_empty(), removed: false });
    m.projects.insert("p4".into(), crate::model::ProjectMeta { title: "r".into(), root: "/".into(), removed: false });
    let mut t = crate::model::ThreadMeta::default(); t.project = "p1".into(); t.worktree = s(&wt); m.threads.insert("t1".into(), t);
    *m.active_worktrees.entry(s(&wt)).or_insert(0) += 1;
    let r = roots_of(&m, &home, "");
    assert!(r.contains(&a) && r.contains(&wt) && r.contains(&home.join("attachments")), "{r:?}");
    assert!(!r.contains(&b), "a removed project");
    assert!(!r.iter().any(|x| x.parent().is_none()) && !r.iter().any(|x| s(x) == crate::plat::dirs::home_or_empty()), "never / or the whole home: {r:?}");
}

#[tokio::test] async fn a_stream_is_the_range_asked_and_head_is_no_body() {
    let d = tmp("stream"); let f = d.join("big.bin");
    let data: Vec<u8> = (0..(3 * BUF + 17)).map(|i| (i % 251) as u8).collect(); std::fs::write(&f, &data).unwrap();
    let md = std::fs::metadata(&f).unwrap();
    let get = |hs: Vec<(&str, String)>, method: &str| { let mut r = Req::new(method, "/file?path=x", hs.into_iter().map(|(a, b)| (a.to_string(), b)).collect()); r.peer = None; r };
    let run = |r: Req| { let f = f.clone(); async move { let mut out: Vec<u8> = vec![]; let o = open_real(Who::Native, &[f.parent().unwrap().to_path_buf()], Path::new("/nonexistent-home"), &f).unwrap(); stream(&mut out, Who::Native, &r, o, "big.bin").await.unwrap(); out } };
    let split = |v: &[u8]| { let i = v.windows(4).position(|w| w == b"\r\n\r\n").unwrap(); (String::from_utf8_lossy(&v[..i]).into_owned(), v[i + 4..].to_vec()) };
    let (h, b) = split(&run(get(vec![], "GET")).await);
    assert!(h.starts_with("HTTP/1.1 200 OK") && h.contains(&format!("Content-Length: {}", data.len())) && h.contains("Accept-Ranges: bytes") && h.contains("ETag: \"") && h.contains("attachment; filename=\"big.bin\""), "{h}");
    assert_eq!(b, data);
    let tag = etag(&md);
    let (h, b) = split(&run(get(vec![("Range", format!("bytes={}-", BUF + 5)), ("If-Range", tag.clone())], "GET")).await);
    assert!(h.starts_with("HTTP/1.1 206") && h.contains(&format!("Content-Range: bytes {}-{}/{}", BUF + 5, data.len() - 1, data.len())), "{h}");
    assert_eq!(b, data[BUF + 5..]);
    let (h, b) = split(&run(get(vec![("Range", "bytes=0-9".into()), ("If-Range", "\"other\"".into())], "GET")).await);
    assert!(h.starts_with("HTTP/1.1 200") && b == data, "a changed file is sent whole");
    let (h, b) = split(&run(get(vec![], "HEAD")).await); assert!(h.starts_with("HTTP/1.1 200") && b.is_empty());
    let out = run(get(vec![("Range", "bytes=999999-".into())], "GET")).await; assert!(out.starts_with(b"HTTP/1.1 416"));
    assert!(String::from_utf8_lossy(&out).contains(&format!("Content-Range: bytes */{}\r\n", data.len())), "a 416 says the size");
}

#[test] fn headers_never_let_a_file_act_with_the_origin_and_never_leak_a_share() {
    for who in [Who::Native, Who::Browser, Who::Share] {
        let h = String::from_utf8(head_bytes(who, "200 OK", "text/plain; charset=utf-8", 1, "")).unwrap();
        for need in ["X-Content-Type-Options: nosniff", "sandbox", "Cross-Origin-Resource-Policy: same-origin", "Referrer-Policy: no-referrer", "default-src 'none'"] { assert!(h.contains(need), "{who:?} {need}") }
        assert!(h.contains(if who == Who::Native { "Cache-Control: private, no-cache" } else { "Cache-Control: private, no-store" }), "{who:?}");
    }
    for t in ["image/png", "application/pdf", "text/plain; charset=utf-8"] { assert!(inline_ok(t)) }
    for t in ["text/html", "image/svg+xml", "text/csv; charset=utf-8", "application/json", "application/octet-stream", "application/xhtml+xml"] { assert!(!inline_ok(t), "{t}") }
    for n in ["a.html", "a.htm", "a.svg", "a.xhtml", "a.js"] { assert!(!inline_ok(ctype(n)), "{n}: {}", ctype(n)) }
}

#[test] fn a_damaged_store_is_never_overwritten() {
    let d = tmp("damaged");
    std::fs::write(d.join("shares-v1.json"), b"{not json").unwrap();
    assert!(mutate(&d, |v| v.clear()).unwrap_err().contains("damaged"), "the change fails and says why");
    assert_eq!(std::fs::read(d.join("shares-v1.json")).unwrap(), b"{not json", "left as it was");
    std::fs::remove_file(d.join("shares-v1.json")).unwrap();
    assert!(mutate(&d, |v| v.len()).is_ok(), "no store yet is an empty list");
}

#[tokio::test]
async fn refresh_skips_in_o1_when_roots_unchanged_and_invalidates_on_changes() {
    let d = tmp("refresh-o1");
    let home = d.join("home");
    let p1 = d.join("proj1");
    let p2 = d.join("proj2");
    let wt1 = d.join("wt1");
    let extra_dir = d.join("extra");
    for x in [&home, &p1, &p2, &wt1, &extra_dir] { std::fs::create_dir_all(x).unwrap(); }
    let hub = Hub::start(crate::hub::Cfg { home: home.clone(), version: "0".into(), commit: String::new(), listen: "127.0.0.1:0".into(), os: String::new(), arch: String::new() }, Arc::new(crate::present::NotPorted)).await.unwrap();
    // Seed 1 project + 15,000 threads (live scale) directly in model + event for p1
    hub.commit(&json!({"$":"ProjectCreated","id":"p1","title":"P1","root":s(&p1),"at":1})).await.unwrap();
    {
        let mut m = hub.model_mut_for_test().await;
        for i in 0..15_000usize {
            let mut tm = crate::model::ThreadMeta::default();
            tm.project = "p1".into();
            if i % 500 == 0 {
                tm.worktree = s(&wt1);
                *m.active_worktrees.entry(s(&wt1)).or_insert(0) += 1;
            }
            m.threads.insert(format!("t{i:05}"), tm);
        }
    }
    // Cold refresh populates ROOTS
    let t_cold = std::time::Instant::now();
    refresh(&hub).await;
    let cold_us = t_cold.elapsed().as_secs_f64() * 1e6;
    assert!(roots_at(&home).contains(&p1));
    assert!(roots_at(&home).contains(&wt1));

    // Steady-state refreshes must skip in O(1)
    let iters = 50usize;
    let t_warm = std::time::Instant::now();
    for _ in 0..iters {
        refresh(&hub).await;
    }
    let warm_us = t_warm.elapsed().as_secs_f64() * 1e6 / iters as f64;
    eprintln!("BENCH files::share::refresh (15k threads): cold={cold_us:.1}us warm_skip={warm_us:.1}us speedup={:.1}x", cold_us / warm_us.max(0.001));

    // Invalidation on ProjectCreated
    hub.commit(&json!({"$":"ProjectCreated","id":"p2","title":"P2","root":s(&p2),"at":2})).await.unwrap();
    refresh(&hub).await;
    assert!(roots_at(&home).contains(&p2), "ProjectCreated must invalidate refresh");

    // Invalidation on ProjectRemoved
    hub.commit(&json!({"$":"ProjectRemoved","id":"p2","at":3})).await.unwrap();
    refresh(&hub).await;
    assert!(!roots_at(&home).contains(&p2), "ProjectRemoved must invalidate refresh");

    // Invalidation on WorktreeSet & ThreadDeleted
    let wt2 = d.join("wt2");
    std::fs::create_dir_all(&wt2).unwrap();
    hub.commit(&json!({"$":"ThreadCreated","id":"tw","project":"p1","title":"W","env":"local","branch":"","worktree":"","at":4})).await.unwrap();
    hub.commit(&json!({"$":"WorktreeSet","id":"tw","branch":"b","worktree":s(&wt2),"at":5})).await.unwrap();
    refresh(&hub).await;
    assert!(roots_at(&home).contains(&wt2), "WorktreeSet must invalidate refresh");
    hub.commit(&json!({"$":"ThreadDeleted","id":"tw","at":6})).await.unwrap();
    refresh(&hub).await;
    assert!(!roots_at(&home).contains(&wt2), "ThreadDeleted must invalidate refresh");

    // Invalidation on files.share.roots setting change
    hub.commit(&json!({"$":"SettingSet","key":"files.share.roots","value":s(&extra_dir),"at":7})).await.unwrap();
    refresh(&hub).await;
    assert!(roots_at(&home).contains(&extra_dir), "files.share.roots setting must invalidate refresh");
}


#[test]
fn bot_report_shares_require_the_owner_and_an_unlinked_output() {
    let home = tmp("bot-report");
    let dir = crate::bots::relocate::root(&home).join("b1/reports");
    std::fs::create_dir_all(&dir).unwrap();
    let open = |name: &str, owner| open_share(Who::Share, &[], &home, &s(&dir.join(name)), owner);
    for name in ["chart.png", "report.pdf", ".env", "token.txt", "credentials.csv", "state.db", "id_rsa", "private.key", "memory.md"] {
        std::fs::write(dir.join(name), b"report").unwrap();
        assert_eq!(open(name, Some("b1")).is_ok(), matches!(name, "chart.png" | "report.pdf"), "{name}");
    }
    assert!(open("chart.png", Some("b2")).is_err());
    assert!(open("../reports/chart.png", Some("b1")).is_err());
    assert!(open_checked(Who::Native, &[], &home, &s(&dir.join("chart.png"))).is_err());
    crate::plat::fs::symlink(dir.join("token.txt"), dir.join("link.png")).unwrap();
    assert!(open("link.png", Some("b1")).is_err());
}

/// The bots' folder reached through a link, its real place inside a project: its files are the bots' all the same, whichever way they are named.
#[cfg(unix)]
#[test]
fn the_bots_folder_behind_a_link_is_not_the_projects() {
    let d = tmp("bots-link"); let (proj, home) = (d.join("proj"), d.join("home")); let real = proj.join("kept/bots");
    std::fs::create_dir_all(real.join("b1/reports")).unwrap(); std::fs::create_dir_all(&home).unwrap();
    for f in ["b1/notes.md", "b1/reports/chart.png"] { std::fs::write(real.join(f), b"x").unwrap() } std::fs::write(proj.join("kept/own.md"), b"x").unwrap();
    let roots = vec![proj.clone()]; let bots = crate::bots::relocate::root(&home); assert!(bots.starts_with(&home));
    let own = s(&proj.join("kept/own.md")); let taken = |p: &str| check(&roots, &home, p).is_ok();
    assert!(taken(&own), "no bots' folder yet"); crate::plat::fs::symlink(&real, &bots).unwrap();
    crate::plat::fs::symlink(real.join("b1/notes.md"), proj.join("link.md")).unwrap();
    for f in ["b1/notes.md", "b1/reports/chart.png"] { for p in [s(&bots.join(f)), s(&real.join(f)), s(&proj.join("link.md"))] {
        const NO: Option<&str> = Some("that file is not shared");
        assert_eq!(check(&roots, &home, &p).err(), NO, "{p}"); assert!(linkable_with_projects(&roots, &[], &home, &format!("see `{p}`")).is_empty(), "{p}");
        for who in [Who::Native, Who::Browser, Who::Share] { assert_eq!(open_checked(who, &roots, &home, &p).err(), NO, "{p}"); for bot in [None, Some("b1"), Some("b2")] { assert_eq!(open_share(who, &roots, &home, &p, bot).err(), NO, "{p} {bot:?}") } }
    } }
    assert!(taken(&own), "a file beside it is the project's"); assert!(open_share(Who::Share, &roots, &home, &own, None).is_ok());
}

#[test]
fn ordinary_prose_does_not_hide_paths_or_encoded_links() {
    let mut text = "plain words é line:52 https://example.org ".repeat(300);
    text.push_str("(/a/b:7:3), ~/c:L8 [d](file:///a%20b) FILE://%2Fx%2Fy /a/b");
    assert_eq!(candidates(&text), ["/a b", "/a/b", "~/c", "/x/y"]);
}
