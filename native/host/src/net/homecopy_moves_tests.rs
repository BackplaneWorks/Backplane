// Included by the tests of homemove.rs: whole moves between two hubs, with a relay that says no, a line that breaks and a try that stops half way.

/// Files of a bot, each with its own content.
fn fill(two: &Two, n: usize, size: usize) { for i in 0..n { put_file(&two.a.home, &format!("bots/b-bub/deep/f{i}.bin"), &vec![i as u8; size]) } }
fn put_file(home: &Path, rel: &str, b: &[u8]) { let p = home.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, b).unwrap() }
/// The vault is one for all tests of this process: those that call a receiver under the same link, or look at its secrets, go one after another, each with the
/// vault of its own receiver (`open_there`).
fn vault_alone() -> impl Drop { std::env::set_var("BACKPLANE_VAULT_KEYRING", "file"); tokio::task::block_in_place(|| crate::settings::vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())) }
fn open_there(two: &Two) { crate::settings::vault::open(&two.b.home); }
/// What the second hub calls the first.
fn link_there(two: &Two) -> String { two.b.hub.far_machines()[0].0.clone() }
/// A file as it waits there before the move is finished.
fn waits_there(two: &Two, f: &str) -> Option<PathBuf> { std::fs::read_dir(two.b.home.join("home-move-stage")).ok()?.flatten().map(|d| d.path().join(f)).find(|p| p.is_file()) }
fn no_trace(home: &Path) { for f in ["home-move-stage/", "home-move-before", "home-move-placed.json"] { let p = home.join(f); assert!(!p.exists() || p.is_dir() && std::fs::read_dir(&p).unwrap().flatten().all(|e| e.path().is_file()), "{f} is left") } }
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
    let sent = (0..40).find(|i| waits_there(&two, &format!("bots/b-bub/deep/f{i}.bin")).is_some()).expect("some went");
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
        if old { assert!(first.iter().all(|p| again.contains(p)), "a receiver that cannot say what it holds gets all of it again") }
        else { assert!(!again.is_empty() && again.iter().all(|p| *p == format!("{went}@0")), "only the changed one went again: {again:?}") }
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
    let e = move_to_with(hub, &two.link, false).await.unwrap_err(); assert!(e.contains("as soon as it answers"), "{e}"); assert!(!vault::own_names("hub.move.").is_empty(), "they wait there"); assert_eq!(vault::names(), ["shared"]);
    two.gate.open(); homecopy::settle(hub).await; assert!(vault::own_names("hub.move").is_empty()); assert_eq!(vault::names(), ["shared"]); assert!(two.bots_b.world_read().await.bots.values().all(|b| b.deleted));
    mine("two"); move_to_with(hub, &two.link, false).await.expect("the next try");
    assert_eq!(vault::person_get("api-key").unwrap(), "two"); assert_eq!(vault::person_get("shared").unwrap(), "theirs", "its own is not overwritten");
    assert!(job(hub).is_null()); let st = hub.home_move.state.lock().unwrap().clone().unwrap(); assert!(st["warnings"].to_string().contains("shared"), "and the person is told: {st}");
    assert_eq!(std::fs::read(two.b.home.join("secrets/ring.key")).unwrap(), b"ring-a"); no_trace(&two.b.home);
}
/// A value that a move brought and nobody changed is replaced by a later move's, and comes back when that one does not hold.
#[tokio::test(flavor = "multi_thread")] async fn a_later_move_replaces_a_secret_an_earlier_one_brought() {
    use crate::settings::vault;
    let _vault = tokio::task::block_in_place(|| vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())); std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
    let two = Two::new("stale").await; vault::open(&two.b.home); let b = &two.b.hub;
    let say = async |v: &str| serve(b, "L", "home.secret", &json!({"name": "k", "value": v})).await;
    let drop = async |p: Value| serve(b, "L", "home.drop", &p).await;
    assert_eq!(say("one").await["ok"], true); assert!(vault::person_get("k").is_none(), "not before the move is finished");
    homecopy::place(b, "L", "", 1).unwrap(); assert_eq!(drop(json!({"kept": true})).await["ok"], true); assert_eq!(vault::person_get("k").unwrap(), "one");
    // cancelled before the finish, and taken back after it
    assert!(say("two").await.get("differs").is_none()); drop(json!({"secrets": true, "all": true})).await; assert_eq!(vault::person_get("k").unwrap(), "one");
    say("two").await; homecopy::place(b, "L", "", 2).unwrap(); homecopy::place(b, "L", "", 2).unwrap(); assert_eq!(vault::person_get("k").unwrap(), "two");
    homecopy::take_back(b, "L", 2).unwrap(); assert_eq!(vault::person_get("k").unwrap(), "one"); drop(json!({"secrets": true, "all": true})).await;
    assert!(vault::own_names("hub.move").is_empty(), "nothing waits any more");
    say("two").await; homecopy::place(b, "L", "", 3).unwrap(); drop(json!({"kept": true})).await; assert_eq!(vault::person_get("k").unwrap(), "two"); assert!(vault::own_names("hub.move").is_empty());
    // a finished move that its sender did not take back holds
    say("four").await; homecopy::place(b, "L", "", 5).unwrap(); assert_eq!(drop(json!({"secrets": true})).await["ok"], true); assert_eq!(vault::person_get("k").unwrap(), "four"); homecopy::take_back(b, "L", 5).unwrap(); assert_eq!(vault::person_get("k").unwrap(), "four");
    vault::put("k", "the person's", "", "person"); assert_eq!(say("three").await["differs"], true); homecopy::place(b, "L", "", 6).unwrap(); assert_eq!(vault::person_get("k").unwrap(), "the person's");
}
fn b64(x: &[u8]) -> String { use base64::Engine as _; base64::engine::general_purpose::STANDARD.encode(x) }
async fn bring(h: &Arc<Hub>, rel: &str, b: &[u8]) { let r = serve(h, "L", "home.file", &json!({"root":"home","rel":rel,"off":0,"b64":b64(b)})).await; assert_eq!(r["ok"], true, "{r}") }
#[tokio::test(flavor = "multi_thread")] async fn what_a_lost_sender_brought_is_not_kept_for_ever() {
    let _vault = vault_alone(); let two = Two::new("sweep").await; open_there(&two); let (b, home) = (&two.b.hub, &two.b.home);
    for f in ["mail/x.txt", "secrets/hooks/h1"] { bring(b, f, b"abc").await }
    let has = |f: &str| waits_there(&two, &format!("home/{f}")).is_some();
    homecopy::sweep(b, now_s() + 3600); assert!(has("mail/x.txt") && has("secrets/hooks/h1"));
    homecopy::sweep(b, now_s() + 2 * 86_400); assert!(has("mail/x.txt") && !has("secrets/hooks/h1"), "the secret goes after a day"); homecopy::sweep(b, now_s() + 8 * 86_400); assert!(!has("mail/x.txt")); no_trace(home);
    // another machine's move does not take it away, and a path is checked like any the move writes
    bring(b, "mail/y.txt", b"abc").await; serve(b, "M", "home.drop", &json!({"all": true})).await; assert!(has("mail/y.txt"));
    let v = serve(b, "L", "home.have", &json!({"files": [["home", "mail/y.txt", 3, hex::encode(Sha256::digest(b"abc")), true], ["home", "devices-v1.json", 3, "", true], ["home", "mail/../devices-v1.json", 3, "", true]]})).await; assert_eq!(v["have"], json!([0]), "{v}");
    // a finished move whose sender never said that it holds: it holds after a day
    put_file(home, "mail/y.txt", b"own"); homecopy::place(b, "L", "", 5).unwrap(); homecopy::sweep(b, now_s() + 3600); assert!(home.join("home-move-before").exists());
    homecopy::sweep(b, now_s() + 2 * 86_400); assert_eq!(std::fs::read(home.join("mail/y.txt")).unwrap(), b"abc"); no_trace(home); homecopy::take_back(b, "L", 5).unwrap(); assert_eq!(std::fs::read(home.join("mail/y.txt")).unwrap(), b"abc");
}
/// A file there with the same name: as it was while the move goes, after a cancel, and after a finish that did not hold; wherever that was cut off.
#[tokio::test(flavor = "multi_thread")] async fn a_file_that_was_there_before_comes_back_from_every_point_of_a_move() {
    let _vault = vault_alone(); let two = Two::new("before").await; open_there(&two); let (b, home) = (&two.b.hub, &two.b.home); let at = |f: &str| std::fs::read(home.join(f)).ok();
    for f in ["mail/a", "mail/b", "secrets/hooks/h"] { put_file(home, f, b"own") }
    let fill = async || { for f in ["mail/a", "mail/b", "secrets/hooks/h", "mail/new/c"] { bring(b, f, b"moved").await } };
    let own = |w: &str| { for f in ["mail/a", "mail/b", "secrets/hooks/h"] { assert_eq!(at(f).as_deref(), Some(&b"own"[..]), "{w}: {f}") } assert!(!home.join("mail/new").exists(), "{w}") };
    fill().await; own("while it goes"); assert_eq!(serve(b, "L", "home.drop", &json!({"secrets": true, "all": true})).await["ok"], true); own("cancelled"); no_trace(home);
    // in its place, and back; the files wait for the next try
    fill().await; homecopy::place(b, "L", "", 7).unwrap(); assert_eq!(at("mail/a").unwrap(), b"moved"); assert_eq!(at("mail/new/c").unwrap(), b"moved");
    homecopy::take_back(b, "L", 6).unwrap(); homecopy::take_back(b, "M", 7).unwrap(); assert_eq!(at("mail/a").unwrap(), b"moved", "another move, another machine");
    homecopy::take_back(b, "L", 7).unwrap(); own("taken back"); homecopy::take_back(b, "L", 7).unwrap(); own("twice"); assert!(waits_there(&two, "home/mail/a").is_some());
    // a folder in the way of one of them: the place fails half way and the rest goes back
    std::fs::create_dir_all(home.join("home-move-before")).unwrap(); let blocked = home.join("ring"); std::fs::write(&blocked, b"no folder").unwrap(); bring(b, "ring/x", b"moved").await;
    assert!(homecopy::place(b, "L", "", 8).is_err()); homecopy::unplace(b, "L", 8); own("half way"); assert_eq!(std::fs::read(&blocked).unwrap(), b"no folder");
    std::fs::remove_file(&blocked).unwrap(); homecopy::place(b, "L", "", 9).unwrap(); homecopy::place(b, "L", "", 9).unwrap(); assert_eq!(at("ring/x").unwrap(), b"moved");
    assert_eq!(serve(b, "L", "home.drop", &json!({"kept": true})).await["ok"], true); homecopy::take_back(b, "L", 9).unwrap(); assert_eq!(at("mail/a").unwrap(), b"moved", "it holds"); no_trace(home);
}
/// The other machine finished, and this one does not see it: everything there is as before, and no call of that move that comes late changes it.
#[tokio::test(flavor = "multi_thread")] async fn a_finish_that_is_not_confirmed_is_taken_back_whole_and_late_calls_change_nothing() {
    let two = Two::new("unseen").await; fill(&two, 5, 100); let hub = &two.a.hub; put_file(&two.b.home, "bots/b-bub/deep/f1.bin", b"its own");
    put_file(&two.b.home, "mail/m", b"its own"); put_file(&two.a.home, "mail/m", b"moved");
    // (the answer to the finish never comes back)
    let b = two.b.hub.clone(); let (h, l) = (b.clone(), link_there(&two));
    let got = Arc::new(AtomicUsize::new(0)); let n = got.clone();
    two.gate.rule(move |m, p| if m == "home.finish" { if n.fetch_add(1, Ordering::SeqCst) == 0 { let (h, l, p) = (h.clone(), l.clone(), p.clone()); tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(async { let r = serve(&h, &l, "home.finish", &p).await; assert_eq!(r["ok"], true, "{r}") })); } Act::Say(501, "") } else { Act::Pass });
    let e = move_to_with(hub, &two.link, false).await.unwrap_err(); assert!(got.load(Ordering::SeqCst) > 0, "{e}");
    assert_eq!(std::fs::read(two.b.home.join("bots/b-bub/deep/f1.bin")).unwrap(), b"its own"); assert_eq!(std::fs::read(two.b.home.join("mail/m")).unwrap(), b"its own"); assert!(!two.b.home.join("bots/b-bub/deep/f2.bin").exists());
    assert_eq!(two.ubers().await, ("b-bub".into(), String::new())); assert!(!two.b.home.join("home-move-placed.json").exists());
    let l = link_there(&two); let calls: Vec<(String, Value)> = two.gate.calls.lock().unwrap().iter().filter(|(m, _)| matches!(m.as_str(), "home.log" | "home.file" | "home.import")).cloned().collect(); assert!(calls.iter().any(|(m, _)| m == "home.log"));
    let old = gs(&calls[0].1, "of").to_string();
    let replay = async || {
        for (m, p) in &calls { let r = serve(&b, &l, m, p).await; assert!(r["ok"] == false, "{m}: {r}") }
        let bub = json!({"$":"BotSet","id":"b-bub","name":"Bub","thread":"t-bub","at":now_s() + 9}).to_string();
        for (m, p) in [("home.have", json!({"begin": true, "fresh": true, "of": old})), ("home.import", json!({"lines": [bub], "of": old})), ("home.log", json!({"move": "again", "open": true, "fresh": true, "of": old}))] { let r = serve(&b, &l, m, &p).await; assert!(r["ok"] == false, "{m}: {r}") }
    };
    replay().await;
    // the same when that hub was started again before any other move began: what it knew only in memory is gone
    let forget = async || { b.home_move.over.lock().unwrap().clear(); *b.home_move.intake.lock().await = None; *b.home_move.seen.lock().unwrap() = None; }; forget().await; replay().await;
    // and what is still to be cleaned up of it can be
    let r = serve(&b, &l, "home.drop", &json!({"secrets": true, "all": true, "of": old})).await; assert_eq!(r["ok"], true, "{r}"); forget().await; replay().await;
    let w = two.bots_b.world_read().await; assert!(w.bots.values().all(|b| b.deleted)); drop(w);
    two.gate.open(); move_to_with(hub, &two.link, false).await.expect("the next try"); two.until("moved", ("", "b-bub")).await; same_files(&two, 5); no_trace(&two.b.home); assert!(homecopy::Book::read(&two.a.home).is_none());
}
/// A call of this very move whose answer was lost, and that arrives once more after the ones that followed it.
#[tokio::test(flavor = "multi_thread")] async fn a_late_repeat_within_a_move_changes_nothing() {
    let _vault = vault_alone(); let two = Two::new("again").await; open_there(&two); let (b, home) = (&two.b.hub, &two.b.home); for f in ["mail/a", "mail/b"] { put_file(home, f, b"own") }
    let say = async |m: &str, mut p: Value| { p["of"] = json!("mv"); let r = serve(b, "L", m, &p).await; assert_eq!(r["ok"], true, "{m}: {r}") };
    let begin = json!({"begin": true, "fresh": true, "seq": 1}); let piece = |seq: u64, rel: &str, off: u64, t: &str| json!({"root":"home","rel":rel,"off":off,"b64":b64(t.as_bytes()),"seq":seq});
    say("home.have", begin.clone()).await;
    say("home.file", piece(2, "mail/a", 0, "abc")).await; say("home.file", piece(3, "mail/a", 3, "def")).await;
    say("home.file", piece(4, "mail/b", 0, "old")).await; let gone = json!({"files": ["home/mail/b"], "seq": 5}); say("home.drop", gone.clone()).await; say("home.file", piece(6, "mail/b", 0, "new")).await;
    // (of files that were not there, the one piece there is)
    let new = [piece(7, "mail/c", 0, "new"), piece(8, "secrets/hooks/n", 0, "new")]; for p in &new { say("home.file", p.clone()).await }
    let at = |f: &str| std::fs::read(home.join(f)).unwrap();
    for p in [begin.clone(), gone.clone()] { say(if p["begin"] == true { "home.have" } else { "home.drop" }, p).await } for p in [piece(2, "mail/a", 0, "abc"), piece(4, "mail/b", 0, "old")].iter().chain(&new) { say("home.file", p.clone()).await }
    homecopy::place(b, "L", "mv", 3).unwrap(); assert_eq!((at("mail/a"), at("mail/b"), at("mail/c")), (b"abcdef".to_vec(), b"new".to_vec(), b"new".to_vec()));
    // after the finish, before the sender has seen that it holds; then once more with what this hub knew only in memory gone
    let after = async || {
        say("home.have", begin.clone()).await; say("home.drop", gone.clone()).await;
        for (m, p) in new.iter().cloned().chain([piece(2, "mail/a", 0, "abc"), piece(4, "mail/b", 0, "old")]).map(|p| ("home.file", p)).chain([("home.secret", json!({"name": "late", "value": "v"}))]) { let mut p = p; p["of"] = json!("mv"); let r = serve(b, "L", m, &p).await; assert_eq!(r["ok"], false, "{m}: {r}") }
        for f in ["mail/a", "mail/b", "mail/c", "secrets/hooks/n"] { assert!(waits_there(&two, &format!("home/{f}")).is_none(), "{f} waits again") }
        assert_eq!((at("mail/a"), at("home-move-before/home/mail/a")), (b"abcdef".to_vec(), b"own".to_vec()));
    };
    after().await; b.home_move.copy.forget_calls(); b.home_move.over.lock().unwrap().clear(); after().await;
    homecopy::take_back(b, "L", 3).unwrap(); assert_eq!((at("mail/a"), at("mail/b")), (b"own".to_vec(), b"own".to_vec()), "it can still be taken back");
    for f in ["mail/c", "secrets/hooks/n"] { assert!(!home.join(f).exists(), "{f} was not there before") }
    // one that holds brings nothing more either
    for (of, seq) in [("mv2", 20)] { for (m, mut p) in [("home.have", json!({"begin": true, "fresh": true})), ("home.file", piece(seq, "mail/c", 0, "new"))] { p["of"] = json!(of); assert_eq!(serve(b, "L", m, &p).await["ok"], true) } }
    homecopy::place(b, "L", "mv2", 4).unwrap(); for _ in 0..2 { assert_eq!(serve(b, "L", "home.drop", &json!({"kept": true, "of": "mv2"})).await["ok"], true) }
    let mut p = piece(20, "mail/c", 0, "new"); p["of"] = json!("mv2"); assert_eq!(serve(b, "L", "home.file", &p).await["ok"], false); assert!(waits_there(&two, "home/mail/c").is_none());
}
/// The home went to this machine from one, was taken back, and came from another later: what the first says late does not take it away.
#[tokio::test(flavor = "multi_thread")] async fn a_late_retire_of_one_machine_does_not_take_what_another_brought() {
    let two = Two::new("links").await; let (b, home) = (&two.b.hub, &two.b.home);
    let say = async |l: &str, of: &str, m: &str, mut p: Value| { p["of"] = json!(of); serve(b, l, m, &p).await };
    let finish = |t: u64| json!({"revive": [{"$":"ThreadCreated","id":"t-bub","project":"","title":"Bub","at":1}, {"$":"BotSet","id":"b-bub","name":"Bub","thread":"t-bub","at":now_s()}, {"$":"UberSet","bot":"b-bub","uid":"u-two","at":now_s()}], "leaseTerm": t, "reclaimEpoch": 0});
    let retire = |t: u64| json!({"retire": [{"$":"UberSet","bot":"","uid":"","at":now_s()}, {"$":"BotDeleted","id":"b-bub","at":now_s()}], "uid": "u-two", "leaseTerm": t});
    let bring = async |l: &str, of: &str, t: u64| { for (m, p) in [("home.have", json!({"begin": true, "fresh": true})), ("home.file", json!({"root":"home","rel":"mail/a","off":0,"b64":b64(of.as_bytes()),"seq":1})), ("home.finish", finish(t))] { let r = say(l, of, m, p).await; assert_eq!(r["ok"], true, "{l} {m}: {r}") } };
    let at = || std::fs::read(home.join("mail/a")).ok(); let uber = async || two.bots_b.world_read().await.uber_bot();
    bring("A", "one", 5).await; assert_eq!(uber().await, "b-bub"); let r = say("A", "one", "home.retire", retire(5)).await; assert_eq!(r["ok"], true); assert!(r["moot"].is_null()); assert_eq!((uber().await, at()), (String::new(), None));
    // (asked again before anything else came: done again, as after a commit that failed)
    assert!(say("A", "one", "home.retire", retire(5)).await["moot"].is_null());
    bring("C", "two", 7).await; let here = b.setting("home.here").await.unwrap(); assert!(here.contains("\"C\""), "{here}");
    for _ in 0..2 { assert_eq!(say("A", "one", "home.retire", retire(5)).await["moot"], true); b.home_move.over.lock().unwrap().clear(); }
    assert_eq!((uber().await, at()), ("b-bub".into(), Some(b"two".to_vec()))); assert_eq!(b.setting("home.here").await.unwrap(), here);
    // the one it came from can still take it back, and what was never said to hold is over when another follows
    assert!(say("C", "two", "home.retire", retire(7)).await["moot"].is_null()); assert_eq!((uber().await, at()), (String::new(), None));
    bring("C", "three", 9).await; serve(b, "C", "home.retire", &json!({"retire": [{"$":"UberSet","bot":"","uid":"","at":now_s()}, {"$":"BotDeleted","id":"b-bub","at":now_s()}]})).await; bring("A", "four", 11).await;
    b.home_move.over.lock().unwrap().clear(); let r = say("C", "three", "home.file", json!({"root":"home","rel":"mail/a","off":0,"b64":b64(b"late"),"seq":1})).await; assert_eq!(r["ok"], false, "{r}"); assert_eq!(at().unwrap(), b"four");
}
/// A sender from before this names no move and never says that one holds: its next move brings all it has, and a late piece of it is no harm.
#[tokio::test(flavor = "multi_thread")] async fn two_moves_of_an_older_sender_one_after_the_other() {
    let _vault = vault_alone(); let two = Two::new("older").await; open_there(&two); let (b, home) = (&two.b.hub, &two.b.home); let at = |f: &str| std::fs::read(home.join(f)).unwrap();
    for (n, t) in [(1, b"one"), (2, b"two")] { for f in ["mail/a", "mail/b"] { bring(b, f, t).await } homecopy::place(b, "L", "", n).unwrap(); assert_eq!((at("mail/a"), at("mail/b")), (t.to_vec(), t.to_vec())); }
    homecopy::take_back(b, "L", 2).unwrap(); assert_eq!(at("mail/a"), b"one", "back to what the move before brought");
    bring(b, "mail/d", b"new").await; homecopy::place(b, "L", "", 3).unwrap(); bring(b, "mail/d", b"new").await; homecopy::take_back(b, "L", 3).unwrap(); assert!(!home.join("mail/d").exists());
    // a day after one, in the middle of the next
    homecopy::place(b, "L", "", 4).unwrap(); bring(b, "mail/e", b"next").await; homecopy::sweep(b, now_s() + 86_400 + 30); homecopy::place(b, "L", "", 5).unwrap(); assert_eq!(at("mail/e"), b"next");
}
/// A folder or a link where a file is to go stays what it is, and the move says so at once.
#[tokio::test(flavor = "multi_thread")] async fn a_folder_in_the_place_of_a_file_is_not_touched() {
    let _vault = vault_alone(); let two = Two::new("folder").await; open_there(&two); let (b, home) = (&two.b.hub, &two.b.home); put_file(home, "mail/box/inside", b"own");
    let send = async |rel: &str| serve(b, "L", "home.file", &json!({"root":"home","rel":rel,"off":0,"b64":b64(b"moved")})).await;
    let r = send("mail/box").await; assert_eq!(r["ok"], false, "{r}"); #[cfg(unix)] { std::os::unix::fs::symlink(home.join("mail/box"), home.join("mail/link")).unwrap(); assert_eq!(send("mail/link").await["ok"], false); }
    // and one that comes up after the file went
    for f in ["mail/a", "mail/late"] { assert_eq!(send(f).await["ok"], true) } put_file(home, "mail/late/inside", b"own"); put_file(home, "mail/a", b"own");
    assert!(homecopy::place(b, "L", "", 1).is_err()); homecopy::unplace(b, "L", 1); for f in ["mail/box/inside", "mail/late/inside", "mail/a"] { assert_eq!(std::fs::read(home.join(f)).unwrap(), b"own", "{f}") }
}
/// Every call of a move that comes again after the next one began: it changes neither what waits nor what is kept for taking that one back.
#[tokio::test(flavor = "multi_thread")] async fn a_late_repeat_of_an_earlier_move_does_not_touch_the_next() {
    use crate::settings::vault;
    let _vault = tokio::task::block_in_place(|| vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())); std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
    let two = Two::new("repeat").await; let (b, home) = (&two.b.hub, &two.b.home); vault::open(home); put_file(home, "mail/a", b"own");
    let say = async |of: &str, m: &str, mut p: Value| { p["of"] = json!(of); serve(b, "L", m, &p).await };
    let file = |t: &str| json!({"root":"home","rel":"mail/a","off":0,"b64":b64(t.as_bytes())});
    let late = async || {
        for p in [json!({"all": true, "secrets": true}), json!({"files": ["home/mail/a"]}), json!({"kept": true})] { assert_eq!(say("one", "home.drop", p).await["moot"].as_bool().unwrap_or(true), true) }
        for (m, p) in [("home.file", file("late")), ("home.have", json!({"begin": true})), ("home.secret", json!({"name": "k", "value": "late"})), ("home.log", json!({"move": "x", "open": true})), ("home.import", json!({"lines": []})), ("home.finish", json!({"revive": [], "leaseTerm": 1}))] { let r = say("one", m, p).await; assert_eq!(r["ok"], false, "{m}: {r}") }
        assert_eq!(say("one", "home.retire", json!({"retire": [], "uid": "u", "leaseTerm": 2})).await["moot"], true);
    };
    for of in ["one", "two"] { assert_eq!(say(of, "home.have", json!({"begin": true})).await["ok"], true); assert_eq!(say(of, "home.file", file(of)).await["ok"], true); assert_eq!(say(of, "home.secret", json!({"name": "k", "value": of})).await["ok"], true) }
    late().await; homecopy::place(b, "L", "two", 2).unwrap(); assert_eq!(std::fs::read(home.join("mail/a")).unwrap(), b"two"); assert_eq!(vault::person_get("k").unwrap(), "two");
    // (also when this hub was started again in between)
    b.home_move.over.lock().unwrap().clear(); late().await; assert_eq!(std::fs::read(home.join("home-move-before/home/mail/a")).unwrap(), b"own");
    homecopy::take_back(b, "L", 2).unwrap(); assert_eq!(std::fs::read(home.join("mail/a")).unwrap(), b"own"); assert!(vault::person_get("k").is_none());
}
/// A lease term that was taken back is refused, also by a finish that waited for its turn meanwhile.
#[tokio::test(flavor = "multi_thread")] async fn a_finish_that_waited_while_its_move_was_taken_back_is_refused() {
    let _vault = vault_alone(); let two = Two::new("turns").await; open_there(&two); let b = two.b.hub.clone(); bring(&b, "mail/z", b"moved").await;
    let g = b.home_move.ownership.lock().await; let (x, y) = (b.clone(), b.clone());
    let retire = tokio::spawn(async move { serve(&x, "L", "home.retire", &json!({"retire": [], "uid": "u-cut", "leaseTerm": 9, "of": "mv"})).await }); tokio::time::sleep(Duration::from_millis(200)).await;
    let finish = tokio::spawn(async move { serve(&y, "L", "home.finish", &json!({"revive": [{"$":"BotSet","id":"b-bub","name":"Bub","thread":"t-bub","at":9}, {"$":"UberSet","bot":"b-bub","uid":"u-cut","at":9}], "leaseTerm": 9, "reclaimEpoch": 0, "of": "mv"})).await }); tokio::time::sleep(Duration::from_millis(200)).await;
    drop(g); assert_eq!(retire.await.unwrap()["ok"], true); let r = finish.await.unwrap(); assert_eq!(r["ok"], false, "{r}");
    assert_eq!(two.ubers().await.1, ""); assert!(!two.b.home.join("mail/z").exists());
}
/// What the other machine is to take back after a failure stays open until it says that it did it, each part for itself, across a restart and a move elsewhere.
#[tokio::test(flavor = "multi_thread")] async fn a_clean_up_that_was_refused_is_asked_again_until_it_is_done() {
    let two = Two::new("debts").await; fill(&two, 3, 100); let hub = &two.a.hub; put_file(&two.a.home, "secrets/ring.key", b"ring-a");
    two.gate.rule(|m, p| match m { "home.file" if p["rel"] == "secrets/ring.key" => Act::Say(200, "{\"ok\":false,\"error\":\"full\"}"), "home.retire" => Act::Say(200, "{\"ok\":false,\"error\":\"not now\"}"), _ => Act::Pass });
    let e = move_to_with(hub, &two.link, false).await.unwrap_err(); assert!(e.contains("as soon as it answers"), "{e}");
    let live = async || two.bots_b.world_read().await.bots.values().any(|b| !b.deleted);
    assert!(live().await, "they are still on there"); let book = || std::fs::read_to_string(two.a.home.join("home-move-sent.json")).unwrap_or_default();
    assert!(book().contains("BotDeleted"), "and that is not forgotten"); homecopy::settle(hub).await; assert!(live().await && book().contains("BotDeleted"));
    // a move to another machine in between keeps it
    homecopy::Book::open(&two.a.home, "elsewhere", "m-other").save(&two.a.home).unwrap(); assert!(book().contains("BotDeleted"));
    two.gate.open(); homecopy::settle(hub).await; assert!(!live().await); assert!(!book().contains("BotDeleted"), "{}", book());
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
