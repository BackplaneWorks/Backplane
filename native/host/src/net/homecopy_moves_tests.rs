// Included by the tests of homemove.rs: whole moves between two hubs, with a relay that says no, a line that breaks and a try that stops half way.

/// Files of a bot, each with its own content.
fn fill(two: &Two, n: usize, size: usize) { for i in 0..n { put_file(&two.a.home, &format!("bots/b-bub/deep/f{i}.bin"), &vec![i as u8; size]) } }
fn put_file(home: &Path, rel: &str, b: &[u8]) { let p = home.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b).unwrap() }
/// The files' times are old enough to be trusted (`homecopy::send`).
async fn settle_times() { tokio::time::sleep(Duration::from_millis(1100)).await }
fn same_files(two: &Two, n: usize) { for i in 0..n { let f = format!("bots/b-bub/deep/f{i}.bin"); assert!(std::fs::read(two.a.home.join(&f)).unwrap() == std::fs::read(two.b.home.join(&f)).unwrap_or_default(), "{f}") } }
impl Gate {
    fn rule(&self, r: impl Fn(&str, &Value) -> Act + Send + Sync + 'static) { *self.rule.lock().unwrap() = Some(Box::new(r)) }
    fn open(&self) { *self.rule.lock().unwrap() = None; }
    fn pieces(&self) -> Vec<String> { self.calls.lock().unwrap().iter().filter(|(m, _)| m == "home.file").map(|(_, p)| format!("{}@{}", gs(p, "rel"), p["off"])).collect() }
    fn clear(&self) { self.calls.lock().unwrap().clear() }
}
/// Passes `n` pieces of files, then answers the rest so.
fn after(n: usize, code: u16, body: &'static str) -> Rule { let k = AtomicUsize::new(0); Box::new(move |m, _| if m == "home.file" && k.fetch_add(1, Ordering::SeqCst) >= n { Act::Say(code, body) } else { Act::Pass }) }
const BUSY: &str = "relay bridge rate limit exceeded";

#[tokio::test(flavor = "multi_thread")] async fn a_move_waits_when_the_relay_says_too_many_requests() {
    let two = Two::new("busy").await; fill(&two, 30, 1000);
    let k = AtomicUsize::new(0); two.gate.rule(move |m, _| if m == "home.file" && (10..14).contains(&k.fetch_add(1, Ordering::SeqCst)) { Act::Say(429, BUSY) } else { Act::Pass });
    move_to_with(&two.a.hub, &two.link, false).await.expect("it waits and goes on with the same piece");
    same_files(&two, 30); two.until("moved", ("", "b-bub")).await;
}
#[tokio::test(flavor = "multi_thread")] async fn a_second_try_takes_away_what_was_deleted_here_meanwhile() {
    let two = Two::new("deleted").await; fill(&two, 40, 1000); settle_times().await;
    two.a.hub.home_move.copy.quiet_test.store(300, Ordering::SeqCst);
    *two.gate.rule.lock().unwrap() = Some(after(25, 429, BUSY));
    move_to_with(&two.a.hub, &two.link, false).await.unwrap_err(); two.gate.open();
    let sent = (0..40).find(|i| two.b.home.join(format!("bots/b-bub/deep/f{i}.bin")).is_file()).expect("some went");
    let gone = format!("bots/b-bub/deep/f{sent}.bin"); std::fs::remove_file(two.a.home.join(&gone)).unwrap();
    move_to_with(&two.a.hub, &two.link, false).await.expect("the second try");
    assert!(!two.b.home.join(&gone).exists(), "a file deleted here does not live on there");
}
#[tokio::test(flavor = "multi_thread")] async fn a_line_lost_for_a_while_ends_no_move_and_sends_no_confirmed_piece_again() {
    let two = Two::new("gone").await; fill(&two, 30, 400 << 10);
    let (k, t) = (AtomicUsize::new(0), std::sync::OnceLock::new());
    two.gate.rule(move |m, _| if m == "home.file" && k.fetch_add(1, Ordering::SeqCst) >= 40 && t.get_or_init(std::time::Instant::now).elapsed().as_millis() < 2500 { Act::Say(0, "") } else { Act::Pass });
    two.a.hub.home_move.copy.quiet_test.store(20_000, Ordering::SeqCst); settle_times().await;
    move_to_with(&two.a.hub, &two.link, false).await.expect("the line comes back");
    same_files(&two, 30); let mut p = two.gate.pieces(); let n = p.len(); p.sort(); p.dedup(); assert_eq!((n, p.len()), (90, 90), "each piece once");
}
#[tokio::test(flavor = "multi_thread")] async fn a_try_after_a_stop_half_way_sends_only_the_rest() {
    for old in [false, true] {
        let two = Two::new(&format!("half-{old}")).await; two.gate.old.store(old, Ordering::SeqCst);
        fill(&two, 40, 1000); put_file(&two.a.home, "bots/b-bub/big.bin", &vec![7; 900 << 10]); settle_times().await;
        let hub = &two.a.hub; hub.home_move.copy.quiet_test.store(300, Ordering::SeqCst);
        *two.gate.rule.lock().unwrap() = Some(after(30, 0, ""));
        let e = move_to_with(hub, &two.link, false).await.unwrap_err(); assert!(e.starts_with(AWAY), "{e}");
        assert_eq!(two.ubers().await, ("b-bub".into(), String::new()), "it stayed");
        let first = two.gate.pieces(); assert_eq!(first.len(), 30); two.gate.open(); two.gate.clear();
        // this hub ends and starts again: only its record on disk is left; meanwhile one file that went changes
        *hub.home_move.state.lock().unwrap() = None;
        let went = first.iter().find(|p| p.contains("/deep/")).unwrap().trim_end_matches("@0").to_string(); put_file(&two.a.home, &format!("bots/{went}"), b"changed");
        hub.home_move.copy.quiet_test.store(8000, Ordering::SeqCst);
        move_to_with(hub, &two.link, false).await.expect("the second try");
        let again: Vec<String> = two.gate.pieces().into_iter().filter(|p| first.contains(p)).collect();
        assert!(!again.is_empty() && again.iter().all(|p| *p == format!("{went}@0")), "{old}: only the changed one went again: {again:?}");
        same_files(&two, 40); assert!(std::fs::read(two.b.home.join("bots/b-bub/big.bin")).unwrap() == vec![7; 900 << 10], "{old}");
        assert!(homecopy::Book::read(&two.a.home).is_none(), "nothing is kept of a move that is done");
    }
}
#[tokio::test(flavor = "multi_thread")] async fn the_bots_answer_while_the_files_go_and_wait_only_for_the_rest() {
    let two = Two::new("hold").await; fill(&two, 30, 1000); let hub = &two.a.hub;
    let turns = Arc::new(AtomicUsize::new(0)); hub.register_rpc(Arc::new(CountTurn(turns.clone())));
    *two.gate.rule.lock().unwrap() = Some(after(10, 429, "Retry-After: 1"));
    begin(hub, &two.link).await.expect("it starts");
    for _ in 0..200 { if two.gate.pieces().len() == 10 { break } tokio::time::sleep(Duration::from_millis(20)).await; }
    assert_eq!(job(hub)["state"], "moving"); assert_eq!(job(hub)["cancel"], true);
    assert!(intercept(hub, "t-bub", &json!({"thread":"t-bub","msg":"now","text":"are you there"}), false).await.is_none(), "the bot here still takes it");
    assert!(!held_path(&two.a.home).exists());
    // the log waits: now they are held
    two.gate.rule(|m, _| if m == "home.log" { Act::Say(429, "Retry-After: 1") } else { Act::Pass });
    for _ in 0..400 { if held_path(&two.a.home).exists() { break } tokio::time::sleep(Duration::from_millis(20)).await; }
    assert_eq!(intercept(hub, "t-bub", &json!({"thread":"t-bub","msg":waits(&two),"text":"and now"}), false).await, Some(Ok(())));
    two.gate.open(); two.until("moved", ("", "b-bub")).await; same_files(&two, 30);
}
#[tokio::test(flavor = "multi_thread")] async fn a_cancelled_move_leaves_nothing_there_and_the_bot_here() {
    let two = Two::new("cancel").await; fill(&two, 30, 1000); let hub = &two.a.hub;
    put_file(&two.b.home, "bots/b-own/notes.md", b"its own"); put_file(&two.b.home, "bots/b-bub/older.md", b"from before");
    *two.gate.rule.lock().unwrap() = Some(after(12, 429, "Retry-After: 60"));
    begin(hub, &two.link).await.unwrap();
    for _ in 0..200 { if two.gate.pieces().len() == 12 { break } tokio::time::sleep(Duration::from_millis(20)).await; }
    let t0 = std::time::Instant::now(); cancel(hub).await.expect("it may be cancelled");
    for _ in 0..400 { if hub.home_move.one.try_lock().is_ok() { break } tokio::time::sleep(Duration::from_millis(20)).await; }
    assert!(t0.elapsed().as_secs() < 8, "at once, not after the wait");
    assert_eq!(hub.setting("home.moving").await.unwrap_or_default(), ""); assert!(job(hub).is_null(), "{}", job(hub));
    assert!(!two.b.home.join("bots/b-bub/deep").exists(), "what it brought is gone");
    assert_eq!(std::fs::read(two.b.home.join("bots/b-own/notes.md")).unwrap(), b"its own"); assert_eq!(std::fs::read(two.b.home.join("bots/b-bub/older.md")).unwrap(), b"from before");
    assert_eq!(two.ubers().await, ("b-bub".into(), String::new())); assert!(homecopy::Book::read(&two.a.home).is_none());
    assert!(cancel(hub).await.is_err(), "nothing left to cancel");
    two.gate.open(); move_to_with(hub, &two.link, false).await.expect("and it can move after that"); same_files(&two, 30);
}
/// After the log went, a move that fails: the bots it made there are off, its secrets are gone, and that machine's own are as they were.
#[tokio::test(flavor = "multi_thread")] async fn a_failed_move_takes_back_its_secrets_and_bots_and_a_second_try_brings_the_new_value() {
    use crate::settings::vault;
    let _vault = tokio::task::block_in_place(|| vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())); std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
    let two = Two::new("secrets").await; fill(&two, 3, 100); let hub = &two.a.hub;
    // (one vault in this process: the sender's is read from its disk, the receiver's is the open one)
    let mine = |v: &str| { vault::open(&two.a.home); assert!(!vault::put("api-key", v, "", "person").starts_with("fail") && !vault::put("shared", "mine", "", "person").starts_with("fail")); vault::open(&two.b.home); };
    mine("one"); assert!(!vault::put("shared", "theirs", "", "person").starts_with("fail"));
    put_file(&two.a.home, "secrets/ring.key", b"ring-a"); put_file(&two.b.home, "secrets/ring.key", b"ring-b");
    // the last pass over the files finds a full disk, with the secrets over already
    two.gate.rule(|m, p| if m == "home.file" && p["rel"] == "secrets/ring.key" && p["off"] == 0 { Act::Say(200, "{\"ok\":false,\"error\":\"No space left on device\"}") } else { Act::Pass });
    let e = move_to_with(hub, &two.link, false).await.unwrap_err(); assert!(e.contains("No space"), "{e}");
    assert!(two.gate.calls.lock().unwrap().iter().any(|(m, _)| m == "home.secret"), "they had gone");
    assert_eq!(vault::names(), ["shared"], "the secret it brought is gone"); assert_eq!(vault::person_get("shared").unwrap(), "theirs");
    assert!(two.bots_b.world_read().await.bots.values().all(|b| b.deleted), "no bot runs there");
    assert_eq!(std::fs::read(two.b.home.join("secrets/ring.key")).unwrap(), b"ring-b");
    // the same when that machine is away just then: as soon as it answers
    let k = AtomicUsize::new(0); two.gate.rule(move |m, p| match m { "home.file" if p["rel"] == "secrets/ring.key" => Act::Say(200, "{\"ok\":false,\"error\":\"full\"}"), "home.drop" | "home.retire" if k.fetch_add(1, Ordering::SeqCst) < 9 => Act::Say(0, ""), _ => Act::Pass });
    let e = move_to_with(hub, &two.link, false).await.unwrap_err(); assert!(e.contains("as soon as it answers"), "{e}"); assert!(vault::names().contains(&"api-key".to_string()));
    two.gate.open(); homecopy::settle(hub).await; assert_eq!(vault::names(), ["shared"]); assert!(two.bots_b.world_read().await.bots.values().all(|b| b.deleted));
    mine("two"); move_to_with(hub, &two.link, false).await.expect("the next try");
    assert_eq!(vault::person_get("api-key").unwrap(), "two"); assert_eq!(vault::person_get("shared").unwrap(), "theirs", "its own is not overwritten");
    assert!(job(hub).is_null()); let st = hub.home_move.state.lock().unwrap().clone().unwrap(); assert!(st["warnings"].to_string().contains("shared"), "and the person is told: {st}");
    assert_eq!(std::fs::read(two.b.home.join("secrets/ring.key")).unwrap(), b"ring-a"); assert!(!two.b.home.join("secrets/ring.key.before-move").exists());
}
/// A receiver keeps a value that a move brought and nobody changed only until a later move brings another.
#[tokio::test(flavor = "multi_thread")] async fn a_later_move_replaces_a_secret_an_earlier_one_brought() {
    use crate::settings::vault;
    let _vault = tokio::task::block_in_place(|| vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())); std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
    let two = Two::new("stale").await; vault::open(&two.b.home); let b = &two.b.hub;
    let say = async |v: &str| serve(b, "L", "home.secret", &json!({"name": "k", "value": v})).await;
    assert_eq!(say("one").await["ok"], true); homecopy::kept(b); assert!(say("two").await.get("differs").is_none()); assert_eq!(vault::person_get("k").unwrap(), "two");
    serve(b, "L", "home.drop", &json!({"secrets": true, "all": true})).await; assert_eq!(vault::person_get("k").unwrap(), "two", "it was here before this move");
    vault::put("k", "the person's", "", "person"); assert_eq!(say("three").await["differs"], true); assert_eq!(vault::person_get("k").unwrap(), "the person's");
}
#[tokio::test(flavor = "multi_thread")] async fn what_a_lost_sender_brought_is_not_kept_for_ever() {
    let two = Two::new("sweep").await; let b = &two.b.hub;
    for f in ["mail/x.txt", "secrets/hooks/h1"] { let r = serve(b, "L", "home.file", &json!({"root":"home","rel":f,"off":0,"b64":"YWJj"})).await; assert_eq!(r["ok"], true, "{r}") }
    let (mail, hook) = (two.b.home.join("mail/x.txt"), two.b.home.join("secrets/hooks/h1"));
    homecopy::sweep(b, now_s() + 3600); assert!(mail.exists() && hook.exists());
    homecopy::sweep(b, now_s() + 2 * 86_400); assert!(mail.exists() && !hook.exists(), "the secret goes after a day"); homecopy::sweep(b, now_s() + 8 * 86_400); assert!(!mail.exists());
    // another machine's move does not take it away, and a path is checked like any the move writes
    serve(b, "L", "home.file", &json!({"root":"home","rel":"mail/y.txt","off":0,"b64":"YWJj"})).await; serve(b, "M", "home.drop", &json!({"all": true})).await; assert!(two.b.home.join("mail/y.txt").exists());
    let v = serve(b, "L", "home.have", &json!({"files": [["home", "mail/y.txt", 3, hex::encode(Sha256::digest(b"abc"))], ["home", "devices-v1.json", 3, ""], ["home", "mail/../devices-v1.json", 3, ""]]})).await; assert_eq!(v["have"], json!([0]), "{v}");
}
/// A picture that a bot's message names is filed under names the log never has. It is there after the move and after the move back, the first machine's
/// file gone; a project chat's stays, and one that is missing ends nothing.
#[tokio::test(flavor = "multi_thread")] async fn the_pictures_of_a_bots_chat_move_with_it_and_back() {
    use crate::files::mimg;
    let png = |n: u8| { let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x08\0\0\0\x08\x08\x06\0\0\0".to_vec(); v.extend([n; 40]); v.extend(b"\0\0\0\0IEND\xaeB`\x82"); v };
    let two = Two::new("pictures").await; let (a, b) = (&two.a, &two.b);
    let dir = crate::plat::tmp::canonical("move-pics"); let src = |n: &str| dir.join(n).to_string_lossy().into_owned();
    for (n, name) in ["bub.png", "project.png", "lost.png"].iter().enumerate() { std::fs::write(dir.join(name), png(n as u8)).unwrap(); }
    a.hub.commit_many(&[json!({"$":"ThreadCreated","id":"t-desk","project":"p1","title":"Desk","at":1}),
        json!({"$":"MessagePosted","thread":"t-bub","msg":"m-pic","role":"assistant","text":format!("here: {} and {}", src("bub.png"), src("lost.png")),"at":5}),
        json!({"$":"MessagePosted","thread":"t-desk","msg":"m-desk","role":"assistant","text":format!("here: {}", src("project.png")),"at":5})]).await.unwrap();
    for (msg, name, th) in [("m-pic", "bub.png", "t-bub"), ("m-pic", "lost.png", "t-bub"), ("m-desk", "project.png", "t-desk")] { mimg::snapshot(&a.home, msg, &src(name), th).unwrap_or_else(|e| panic!("{name}: {e}")); }
    std::fs::remove_file(&mimg::lookup(&a.home, "m-pic", &src("lost.png")).ok().unwrap().path).unwrap();
    move_to_with(&a.hub, &two.link, false).await.expect("moved"); two.until("moved", ("", "b-bub")).await;
    std::fs::remove_dir_all(a.home.join("message-images")).unwrap(); std::fs::remove_file(dir.join("bub.png")).unwrap();
    let there = mimg::lookup(&b.home, "m-pic", &src("bub.png")).ok().expect("served from the new home"); assert_eq!(std::fs::read(&there.path).unwrap(), png(0)); assert_eq!(there.thread.as_deref(), Some("t-bub"));
    assert!(mimg::lookup(&b.home, "m-desk", &src("project.png")).is_err(), "a project's picture stays with the project");
    let st = a.hub.home_move.state.lock().unwrap().clone().unwrap(); assert!(st["warnings"].to_string().contains("1 picture of the chats could not be read"), "{st}");
    // and back

    move_to_with(&b.hub, &two.link, false).await.expect("back"); two.until("back", ("b-bub", "")).await;
    assert!(mimg::lookup(&a.home, "m-pic", &src("bub.png")).is_ok(), "and after the move back");
}
/// Calls of the log that are on the way when the move is cancelled do not bring the bots back there after they were switched off.
#[tokio::test(flavor = "multi_thread")] async fn a_move_cancelled_while_the_log_goes_leaves_no_bot_there() {
    let two = Two::new("cancel-log").await; let hub = &two.a.hub;
    let more: Vec<Value> = (0..3000).map(|i| json!({"$":"MessagePosted","thread":"t-bub","msg":format!("x{i}"),"role":"user","text":hex::encode(Sha256::digest(format!("{i}"))).repeat(30),"at":5})).collect(); hub.commit_many(&more).await.unwrap();
    let k = Arc::new(AtomicUsize::new(0)); let n = k.clone(); two.gate.rule(move |m, p| if m == "home.log" && p["n"].is_u64() && n.fetch_add(1, Ordering::SeqCst) >= 6 { Act::Say(429, "Retry-After: 60") } else { Act::Pass });
    begin(hub, &two.link).await.unwrap(); for _ in 0..800 { if k.load(Ordering::SeqCst) > 6 { break } tokio::time::sleep(Duration::from_millis(10)).await; }
    assert!(k.load(Ordering::SeqCst) > 6); cancel(hub).await.expect("the log is still going");
    for _ in 0..1000 { if hub.home_move.one.try_lock().is_ok() { break } tokio::time::sleep(Duration::from_millis(20)).await; }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(two.bots_b.world_read().await.bots.values().all(|b| b.deleted), "no bot of it runs there"); assert!(!held_path(&two.a.home).exists(), "nothing is held any more");
    two.gate.open(); assert!(homelog::usable(hub, &two.link), "a cancel is no fault of the log's way over");
    move_to_with(hub, &two.link, false).await.expect("the next try"); two.until("moved", ("", "b-bub")).await;
}
