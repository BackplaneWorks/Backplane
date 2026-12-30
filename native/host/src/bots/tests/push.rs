//! The phone push gate on a real hub with the real tools, and a carrier that only records. Stand-ins only: no agent runs and nothing leaves. The pure rules are at the end.
use super::*;
use super::triage::uber;
use crate::settings::alerts::Desks;
type Res = (bool, Value);
use crate::push::{self, apns::{self, Frame}, Book, Carrier, Sent};
use crate::bots::world::Device;

#[derive(Default)] struct Fake { sent: StdMutex<Vec<(String, Frame)>>, dead: bool }
impl Carrier for Fake {
    fn send(self: Arc<Self>, _hub: Arc<Hub>, d: Device, f: Frame) -> futures_util::future::BoxFuture<'static, Sent> {
        let gone = d.token == "gone-activity";
        self.sent.lock().unwrap().push((d.token, f)); let r = if gone { apns::outcome("410", r#"{"reason":"Unregistered"}"#) } else if self.dead { Sent::Dead("BadDeviceToken".into()) } else { Sent::Ok }; Box::pin(async move { r })
    }
}
impl Fake {
    fn alerts(&self) -> Vec<Value> { self.sent.lock().unwrap().iter().filter(|x| x.1.push_type == "alert").map(|x| x.1.payload.clone()).collect() }
    fn clears(&self) -> Vec<Value> { self.sent.lock().unwrap().iter().filter(|x| x.1.push_type == "background").map(|x| x.1.payload.clone()).collect() }
    async fn wait(&self, n: usize) -> Vec<Value> { for _ in 0..2000 { if self.alerts().len() >= n { break } tokio::time::sleep(std::time::Duration::from_millis(30)).await } self.alerts() }
}
struct S { bots: Arc<Bots>, bub: String, chat: String, fake: Arc<Fake>, push: Arc<push::Push>, hub: crate::hub::TestHub, desks: std::sync::OnceLock<Arc<Desks>> }
impl S { /// the desk alerts (settings/alerts.rs) on this hub, kept so `settle` waits for their tasks too
    fn desks(&self) -> Arc<Desks> { self.desks.get_or_init(|| crate::settings::alerts::start(&self.hub)).clone() } }
async fn set(hub: &Arc<Hub>, k: &str, v: &str) { hub.commit(&json!({"$":"SettingSet","key":k,"value":v,"at":now_s()})).await.unwrap() ; }
async fn device(hub: &Arc<Hub>, token: &str) { hub.commit(&json!({"$":"DeviceRegistered","token":token,"platform":"ios","kind":"alert","thread":"","env":"sandbox","bundle":"dev.backplane.mobile","at":now_s()})).await.unwrap(); }
async fn setup_with(name: &str, fake: Fake) -> S {
    let (hub, bots, _rec, bub, chat) = uber(&format!("push-{name}")).await;
    set(&hub, push::QUIET, "off").await; set(&hub, push::BURST, "0").await; device(&hub, "tok1").await;
    let fake = Arc::new(fake); let p = push::start_with(&hub, bots.clone(), fake.clone());
    S { hub, bots, bub, chat, fake, push: p, desks: Default::default() }
}
async fn setup(name: &str) -> S { setup_with(name, Fake::default()).await }
/// Every reaction the log so far owes is done: the mailroom's (`Bots::idle`), the desk alerts' tasks (an alert record's order), and the push worker's queue (`Push::drained`),
/// round after round until a round commits nothing more (a push's PushSent and book are lines the mailroom follows too). A check that nothing reached a phone reads after this.
async fn quiesce(hub: &Arc<Hub>, bots: &Bots, p: &push::Push, desks: Option<&Desks>) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(180);
    loop {
        let n = hub.store.len();
        bots.idle().await; if let Some(d) = desks { d.idle().await } p.drained().await; bots.idle().await; if let Some(d) = desks { d.idle().await }
        if hub.store.len() == n { return }
        assert!(std::time::Instant::now() < end, "the hub never settled");
    }
}
async fn settle(s: &S) { quiesce(&s.hub, &s.bots, &s.push, s.desks.get().map(|d| &**d)).await }
/// a new message from the person: each call below is then a turn of its own
async fn person(s: &S, n: u64) { s.hub.commit(&json!({"$":"MessagePosted","thread":"elsewhere","msg":format!("m{n}"),"role":"user","text":"hi","at":now_s()})).await.unwrap(); s.hub.commit(&json!({"$":"MessagePosted","thread":s.chat,"msg":format!("p{n}"),"role":"user","text":format!("go {n}"),"at":now_s() + n})).await.unwrap(); }
async fn notify(s: &S, reason: &str, text: &str, at: u64) -> Res { s.bots.tool_call_at(&s.chat, "notify_person", &json!({"reason":reason,"text":text}), at).await }
async fn order(s: &S, how: &str, bot: &str) { s.hub.commit(&json!({"$":"PushOrdered","id":format!("x{how}{bot}"),"how":how,"bot":bot,"reason":"needs_you","thread":"t1","ask":"","text":"forged","at":now_s()})).await.unwrap(); }

#[tokio::test] async fn the_uberbots_notify_reaches_the_phone_once_with_its_link() {
    let s = setup("once").await;
    let r = notify(&s, "needs_you", "Approve the deploy?\nmore detail", now_s()).await; assert!(r.0, "{r:?}");
    let a = s.fake.wait(1).await; assert_eq!(a.len(), 1, "{a:?}");
    assert_eq!((a[0]["aps"]["alert"]["body"].as_str(), a[0]["thread"].as_str(), a[0]["aps"]["thread-id"].as_str()), (Some("Approve the deploy?"), Some(s.chat.as_str()), Some(s.chat.as_str())), "plain and short, linked to and grouped by the thread");
    assert_eq!(a[0]["aps"]["badge"], 1);
    until(&s.hub, |l| l.iter().any(|e| e["$"] == "PushSent")).await; // recorded once the carrier answered
    let sent = log(&s.hub).into_iter().find(|e| e["$"] == "PushSent").expect("what a socket hears"); assert_eq!((sent["kind"].as_str(), sent["sent"].as_u64()), (Some("needs_you"), Some(1)));
}

#[tokio::test] async fn every_other_path_is_refused() {
    let s = setup("refused").await;
    // another bot, by the real tool: it reaches the uberbot and no phone
    let ada = bot(&s.hub, "ada").await; let ada_th = s.bots.world().await.bot(&ada).unwrap().thread.clone();
    let r = s.bots.tool_call(&ada_th, "notify_person", &json!({"reason":"needs_you","text":"ada wants a push"})).await; assert!(r.0, "{r:?}");
    assert!(r.1.to_string().contains("no direct person alert"), "{r:?}");
    // (a thread's alert record is a push of its own unless a focused desk shows the thread: a_threads_alert_reaches_the_phone_unless_a_focused_desk_shows_it)
    // a routine's turn that is not a reminder, and a reminder another bot planned, even after a toggle
    let past = 1_000_000u64;
    for e in [json!({"$":"RoutineSet","id":"w1","bot":ada,"name":"work","cron":"","prompt":"p","on":true,"at":past}), json!({"$":"RoutinePlan","id":"w1","once":past + 10,"tz":"person","kind":"","at":past}),
        json!({"$":"RoutineSet","id":"r1","bot":ada,"name":"nag","cron":"","prompt":"nag them","on":true,"at":past}), json!({"$":"RoutinePlan","id":"r1","once":past + 10,"tz":"person","kind":"remind","by":ada,"at":past}),
        json!({"$":"RoutineSet","id":"r1","bot":ada,"name":"nag","cron":"","prompt":"nag them","on":true,"at":past + 1})] { s.hub.commit(&e).await.unwrap(); }
    assert_eq!(s.bots.world().await.routines["r1"].by, ada, "a toggle keeps who planned it");
    assert_eq!(s.bots.tick_at(past + 20).await, 2);
    // an order made by anything but the two sources, committed straight to the log
    for (how, b) in [("notify", ada.as_str()), ("notify", ""), ("turn", s.bub.as_str()), ("webhook", s.bub.as_str()), ("mailroom", s.bub.as_str()), ("reminder", ada.as_str()), ("", "")] { order(&s, how, b).await }
    // a client writing the book
    let h = crate::settings::set::SettingSet { agents: None };
    let r = crate::api::RpcHandler::call(&h, &s.hub, &caller(), &json!(7), "setting.set", &json!({"key":push::BOOK,"value":"{}"})).await.remove(0); assert_eq!(r["ok"], false, "{r:?}");
    settle(&s).await; settle(&s).await;
    assert!(s.fake.sent.lock().unwrap().is_empty(), "nothing reached a phone: {:?}", s.fake.sent.lock().unwrap());
    assert!(!log(&s.hub).iter().any(|e| e["$"] == "PushSent"), "and no socket heard one either");
    // the gate's opposite: the same hub still delivers the uberbot's
    person(&s, 5).await; let r = notify(&s, "needs_you", "the real one", now_s() + 10).await; assert!(r.0, "{r:?}"); assert_eq!(s.fake.wait(1).await.len(), 1);
}

#[test] fn only_the_gate_can_build_an_order() {
    // a new path cannot quietly mint one: only these files may name the event or a source
    fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) { for e in std::fs::read_dir(d).unwrap().flatten() { let p = e.path(); if p.is_dir() { walk(&p, out) } else if p.extension().map_or(false, |x| x == "rs") { out.push(p) } } }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"); let mut files = vec![]; walk(&root, &mut files);
    // import014: the hub's own one notice that a 0.14 import ended (Source::import_done, admitted only as how "import" with no bot)
    let allowed = ["push/mod.rs", "bots/tools.rs", "bots/routines.rs", "bots/mail/escalate.rs", "state/mod.rs", "bots/tests/push.rs", "import014/mod.rs", "import014/tests.rs", "net/alwayson/mod.rs", "fold_golden.rs" /* tests only: a generated log */];
    for f in files {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
        if allowed.contains(&rel.as_str()) { continue }
        let t = std::fs::read_to_string(&f).unwrap();
        assert!(!t.contains("PushOrdered") && !t.contains("Source::notify") && !t.contains("Source::reminder"), "{rel} names the push gate");
    }
}

/// A quiet window that holds now whatever time of day the test runs: two hours either side of the person's wall clock (the zone `push` reads it in). A fixed
/// "00:00-23:59" is open for the last minute of every day (23:59 in the person's zone), and a test that ran then saw nothing held.
async fn quiet_around_now(s: &S) -> String {
    let rule = { let w = s.bots.world().await; let z = crate::bots::clock::Zones { settings: &w.settings }; let n = z.person();
        if n == "UTC" { crate::bots::clock::TzRule::parse(push::ZONE_DEFAULT) } else { z.rule(&n).or_else(|| crate::bots::clock::TzRule::parse(push::ZONE_DEFAULT)) } };
    quiet_window_around(rule.map_or(now_s(), |r| r.wall(now_s())) % 86400 / 60)
}
/// The window for the minute of the day `m`: two hours either side, across midnight when it must.
fn quiet_window_around(m: u64) -> String {
    let (a, b) = ((m + 1440 - 120) % 1440, (m + 120) % 1440);
    let spec = format!("{:02}:{:02}-{:02}:{:02}", a / 60, a % 60, b / 60, b % 60);
    assert!(push::quiet_left(&spec, m * 60).is_some(), "{spec} holds the minute it was made in");
    spec
}

#[tokio::test] async fn quiet_hours_hold_until_they_end_and_a_needs_you_passes_only_if_allowed() {
    let s = setup("quiet").await;
    let q = quiet_around_now(&s).await; set(&s.hub, push::QUIET, &q).await; settle(&s).await;
    s.hub.commit(&json!({"$":"ThreadCreated","id":"tw","project":"","title":"Worker","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();
    // about a worker thread: the person writing in the uberbot's thread below deals with what is about that thread only
    let r = s.bots.tool_call_at(&s.chat, "notify_person", &json!({"reason":"needs_you","text":"Held while quiet","thread":"tw"}), now_s()).await; assert!(r.0, "{r:?}");
    settle(&s).await; assert!(s.fake.alerts().is_empty(), "held");
    // the worker saves the book after it routes the order: wait for it rather than a fixed pause (a loaded machine is slower than settle)
    let mut held = 0; for _ in 0..2000 { held = s.hub.setting(push::BOOK).await.and_then(|v| serde_json::from_str::<Book>(&v).ok()).map_or(0, |b| b.held.len()); if held == 1 { break } tokio::time::sleep(std::time::Duration::from_millis(30)).await }
    assert_eq!(held, 1, "and it survives a restart in the book");
    set(&s.hub, push::QUIET_URGENT, "on").await; settle(&s).await;
    person(&s, 1).await;
    let r = notify(&s, "needs_you", "This one passes", now_s() + 5).await; assert!(r.0, "{r:?}");
    let a = s.fake.wait(1).await; assert_eq!(a[0]["aps"]["alert"]["body"], "This one passes");
    set(&s.hub, push::QUIET, "off").await;
    assert_eq!(s.fake.wait(2).await.len(), 2, "quiet off lets the held one go");
}

#[tokio::test] async fn urgent_bypass_keeps_done_quiet_and_delivers_it_without_through() {
    let s = setup("quiet-done").await;
    person(&s, 0).await;
    set(&s.hub, push::QUIET, &quiet_around_now(&s).await).await;
    set(&s.hub, push::QUIET_URGENT, "on").await;
    settle(&s).await;
    let r = notify(&s, "done", "Build finished", now_s()).await;
    assert!(r.0, "{r:?}");
    until(&s.hub, |l| l.iter().any(|e| e["key"] == push::BOOK && e["value"].as_str()
        .and_then(|v| serde_json::from_str::<Book>(v).ok())
        .is_some_and(|b| b.held.len() == 1 && b.held[0].reason == "done"))).await;
    assert!(s.fake.alerts().is_empty());
    set(&s.hub, push::QUIET, "off").await;
    until(&s.hub, |l| l.iter().any(|e| e["$"] == "PushSent" && e["kind"] == "done" && e["through"] == false)).await;
    assert_eq!(s.fake.alerts().len(), 1);
}

#[tokio::test] async fn a_dead_token_is_retired() {
    let s = setup_with("dead", Fake { dead: true, ..Fake::default() }).await;
    let r = notify(&s, "needs_you", "to a dead phone", now_s()).await; assert!(r.0, "{r:?}");
    until(&s.hub, |l| l.iter().any(|e| e["$"] == "DeviceDropped")).await;
    assert!(s.bots.world().await.devices.is_empty());
}

#[test] fn a_der_signature_becomes_64_bytes() {
    let mut der = vec![0x30, 0x45, 0x02, 0x21, 0x00]; der.extend([0xAA; 32]); der.extend([0x02, 0x20]); der.extend([0xBB; 32]);
    let r = apns::raw_sig(&der).unwrap(); assert_eq!(&r[..32], &[0xAA; 32]); assert_eq!(&r[32..], &[0xBB; 32]);
    let mut short = vec![0x30, 0x24, 0x02, 0x1F]; short.extend([0xCC; 31]); short.extend([0x02, 0x01, 0x01]); let r = apns::raw_sig(&short).unwrap(); assert_eq!(r[0], 0, "a short integer is padded left"); assert_eq!(r[1], 0xCC); assert_eq!(r[63], 1);
    assert!(apns::raw_sig(&[0x31, 0]).is_none() && apns::raw_sig(&[]).is_none());
}
#[test] fn a_real_key_signs_a_token_openssl_verifies() {
    let d = crate::plat::tmp::dir("push-jwt"); let (k, p) = (d.join("k.pem"), d.join("p.pem"));
    let sh = |a: &[&str]| std::process::Command::new("openssl").args(a).output().unwrap();
    assert!(sh(&["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", k.to_str().unwrap()]).status.success());
    assert!(sh(&["ec", "-in", k.to_str().unwrap(), "-pubout", "-out", p.to_str().unwrap()]).status.success());
    let t = apns::token(&k, "KID", "TEAM", 1700000000).unwrap(); let parts: Vec<&str> = t.split('.').collect(); assert_eq!(parts.len(), 3);
    use base64::Engine; let un = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&un(parts[0])).unwrap(), json!({"alg":"ES256","kid":"KID"})); assert_eq!(serde_json::from_slice::<Value>(&un(parts[1])).unwrap(), json!({"iss":"TEAM","iat":1700000000}));
    let raw = un(parts[2]); assert_eq!(raw.len(), 64);
    // back to DER for openssl to check it
    let int = |b: &[u8]| { let b: Vec<u8> = b.iter().copied().skip_while(|x| *x == 0).collect(); let mut v = vec![0x02]; if b[0] & 0x80 != 0 { v.push(b.len() as u8 + 1); v.push(0) } else { v.push(b.len() as u8) } v.extend(b); v };
    let (r, s2) = (int(&raw[..32]), int(&raw[32..])); let mut der = vec![0x30, (r.len() + s2.len()) as u8]; der.extend(r); der.extend(s2);
    std::fs::write(d.join("sig"), der).unwrap(); std::fs::write(d.join("msg"), format!("{}.{}", parts[0], parts[1])).unwrap();
    let o = sh(&["dgst", "-sha256", "-verify", p.to_str().unwrap(), "-signature", d.join("sig").to_str().unwrap(), d.join("msg").to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
}

// ---- Settings → Notifications: every press changes what a phone is alerted to (the page's own half is `push/page.rs`; the rows are `present/settings.rs`) ----
async fn worker(hub: &Arc<Hub>, id: &str) { hub.commit(&json!({"$":"ThreadCreated","id":id,"project":"","title":"Worker","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap(); }

// ---- Nov 10: what reached the phone and should not have (a room's bot-to-bot chatter, a mailroom run's failure, raw markdown) ----

/// Bot.backend (Nov 11: after every restart Bub's "I read the plane; nothing was halted" showed in the person's chat): a turn the person did not start is private.
/// A restart's wake answered in plain text shows nothing and pushes nothing; the same turn's notify_person shows exactly its one line; the person's turns are as before.
#[tokio::test] async fn a_turn_the_person_did_not_start_is_private_and_only_notify_person_speaks_from_it() {
    let s = setup("backend").await;
    let posted = |id: &str, role: &str, text: &str| json!({"$":"MessagePosted","thread":s.chat,"msg":id,"role":role,"text":text,"at":now_s()});
    // the person's own turn: their message and the reply show
    s.hub.commit(&posted("p1", "user", "how is the board?")).await.unwrap(); s.hub.commit(&posted("a1", "assistant", "Routed, two errors left.")).await.unwrap();
    // a restart's wake (bots/uber.rs restarted_text, delivered as a system message) answered in plain text
    s.hub.commit(&posted("w1", "system", &crate::bots::uber::restarted_text("update"))).await.unwrap();
    s.hub.commit(&posted("a2", "assistant", "I read the plane; nothing was halted.")).await.unwrap();
    let hid = crate::data::backend_now(&s.hub, &s.chat).await;
    assert!(hid.contains("a2") && !hid.contains("a1"), "the wake's reply is private, the person's is not: {hid:?}");
    assert!(crate::present::thread::last_input_backend(&s.hub.model().await.tail(&s.hub.store, &s.chat, 48)), "its turn's end alerts no one (settings/alerts.rs)");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await; assert!(s.fake.alerts().is_empty(), "nothing pushed");
    // from the same kind of turn, notify_person is the one way to the person: one line in the chat, one push
    let r = notify(&s, "needs_you", "The restart halted Lane F and I could not resume it.", now_s()).await; assert!(r.0, "{r:?}");
    let tells: Vec<Value> = log(&s.hub).into_iter().filter(|e| e["$"] == "MessagePosted" && e["thread"] == s.chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:")).collect();
    assert_eq!(tells.len(), 1, "{tells:?}"); assert_eq!(tells[0]["text"], "The restart halted Lane F and I could not resume it."); assert_eq!(tells[0]["role"], "assistant");
    let hid = crate::data::backend_now(&s.hub, &s.chat).await; assert!(!hid.contains(tells[0]["msg"].as_str().unwrap()), "the told line shows");
    assert_eq!(s.fake.wait(1).await.len(), 1, "and it is the one push");
    // a report, another bot, a room or a webhook start private turns the same way; the person's next message starts theirs again
    for (i, (id, text)) in [("t:t9:lr-r1", "[Backplane] Launched thread \"x\" (t9) completed:\n\ndone"), ("b1", "[message from ada] the calendar is full"), ("h1", "[webhook: ring] note")].iter().enumerate() {
        s.hub.commit(&posted(id, "user", text)).await.unwrap(); s.hub.commit(&posted(&format!("r{i}"), "assistant", "noted")).await.unwrap();
        assert!(crate::data::backend_now(&s.hub, &s.chat).await.contains(&format!("r{i}")), "{id}'s reply is private");
    }
    s.hub.commit(&posted("p2", "user", "thanks")).await.unwrap(); s.hub.commit(&posted("a3", "assistant", "Any time.")).await.unwrap();
    let hid = crate::data::backend_now(&s.hub, &s.chat).await; assert!(!hid.contains("a3") && !hid.contains("a1"), "{hid:?}");
    // several inputs that run as one turn: the person's among them makes it theirs
    s.hub.commit(&posted("h2", "user", "[webhook: ring] another")).await.unwrap(); s.hub.commit(&posted("p3", "user", "and look at this")).await.unwrap();
    s.hub.commit(&posted("a4", "assistant", "Looked.")).await.unwrap();
    assert!(!crate::data::backend_now(&s.hub, &s.chat).await.contains("a4"), "a turn the person steered is theirs");
    // in the person's own turn notify_person adds no chat line (the reply says it)
    let n = log(&s.hub).iter().filter(|e| e["msg"].as_str().map_or(false, |m| m.starts_with("tell:"))).count(); let _ = notify(&s, "done", "Done.", now_s()).await;
    assert_eq!(log(&s.hub).iter().filter(|e| e["msg"].as_str().map_or(false, |m| m.starts_with("tell:"))).count(), n);
}

#[tokio::test] async fn a_secret_request_alerts_the_phone_tells_bub_shows_on_the_plane_reminds_once_and_clears_when_set() {
    // no wall clock: every wait is for a condition (bounded at 60 s), and the reminder comes by an explicit tick (`remind_now`), never by its hour passing
    async fn eventually<F: std::future::Future<Output = bool>>(what: &str, f: impl Fn() -> F) { for _ in 0..2000 { if f().await { return } tokio::time::sleep(std::time::Duration::from_millis(30)).await } panic!("timed out waiting for {what}") }
    let s = setup("secret").await;
    let book_of = || async { s.hub.setting(push::BOOK).await.and_then(|v| serde_json::from_str::<Book>(&v).ok()).unwrap_or_default() };
    let cleared = |s: &S| log(&s.hub).iter().filter(|e| e["$"] == "PushCleared").count();
    s.hub.commit(&json!({"$":"ProjectCreated","id":"pw","title":"Builds","root":"/w","at":1})).await.unwrap();
    s.hub.commit(&json!({"$":"ThreadCreated","id":"tw","project":"pw","title":"Windows build VM","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})).await.unwrap();
    // what secret_request writes (settings/secret.rs `tool_request`), asked now: its reminder is an hour away
    let at = now_s();
    let key = crate::settings::secret::ask_key("tailscale-winbuild");
    set(&s.hub, &key, &crate::settings::secret::ask_body("join the build VM to the tailnet", "tw", "tw", at)).await;
    // the phone: one needs_you alert in the uberbot's name, naming the secret, the purpose and the thread, opening that thread (its masked box)
    let a = s.fake.wait(1).await; assert_eq!(a.len(), 1, "{a:?}");
    assert_eq!((a[0]["thread"].as_str(), a[0]["kind"].as_str()), (Some("tw"), Some("needs_you")), "{a:?}");
    assert_eq!(a[0]["aps"]["alert"]["body"].as_str(), Some("Windows build VM needs the secret tailscale-winbuild: join the build VM to the tailnet. Tap to enter it."));
    let ordered = log(&s.hub).into_iter().find(|e| e["$"] == "PushOrdered").unwrap(); assert_eq!((ordered["how"].as_str(), ordered["bot"].as_str()), (Some("notify"), Some(s.bub.as_str())));
    // the reminder waits in the book for its hour, out of the badge
    eventually("the first alert open and its reminder held", || async { let b = book_of().await; b.open.len() == 1 && b.held.len() == 1 }).await;
    let b = book_of().await; assert!(b.held[0].id.ends_with("-again") && b.held[0].due == at + push::SECRET_AGAIN_S, "{b:?}"); assert_eq!(b.badge(0), 1);
    // Bub's conversation: a visible ask linking to the box
    let tell = log(&s.hub).into_iter().find(|e| e["$"] == "MessagePosted" && e["thread"] == s.chat.as_str() && e["msg"].as_str().unwrap_or("").starts_with("tell:secret-")).expect("a line in Bub's chat");
    let t = tell["text"].as_str().unwrap(); assert!(t.contains("`tailscale-winbuild`") && t.contains("(backplane://thread/tw)") && t.contains("masked box"), "{t}");
    // the plane: waiting on the person
    let (_, plane) = s.bots.tool_call(&s.chat, "plane_read", &json!({})).await; let p = plane["text"].as_str().unwrap_or("").to_string();
    assert!(p.contains("Needs you (1)") && p.contains("- tw · secret · Windows build VM · waiting on the person for the secret `tailscale-winbuild` (join the build VM to the tailnet)"), "{p}");
    // asking again while it waits adds nothing; looking at the thread is not answering it
    set(&s.hub, &key, &crate::settings::secret::ask_body("again", "tw", "tw", at)).await;
    s.push.seen("tw");
    // the hour passes: the reminder, once, in place of the first alert (whose clear goes first)
    s.push.remind_now();
    let a = s.fake.wait(2).await; assert_eq!(a.len(), 2, "{a:?}");
    assert!(a[1]["aps"]["alert"]["body"].as_str().unwrap().starts_with("Still waiting: Windows build VM needs the secret tailscale-winbuild"), "{a:?}");
    eventually("the reminder open alone", || async { let b = book_of().await; b.held.is_empty() && b.open.len() == 1 && b.open[0].id.ends_with("-again") }).await;
    eventually("the first alert's clear", || async { cleared(&s) >= 1 }).await;
    assert_eq!((cleared(&s), book_of().await.badge(0)), (1, 1));
    // the secret is set: the request is emptied, and every alert of it goes (the book is saved before its clear is recorded: wait for both)
    set(&s.hub, &key, "").await;
    eventually("the book empty and the reminder's clear", || async { let b = book_of().await; b.open.is_empty() && b.held.is_empty() && cleared(&s) == 2 }).await;
    let (_, plane) = s.bots.tool_call(&s.chat, "plane_read", &json!({})).await; assert!(!plane["text"].as_str().unwrap_or("").contains("secret"), "{plane}");
    // nothing more is sent: the worker has handled the clear (the book is empty), and the reminder is gone from it
    assert_eq!(s.fake.alerts().len(), 2, "no more alerts");
}

// ---- Deterministic Presence, Deferral, Dedup, Badge, Categories & Diagnostics Tests ----

#[tokio::test]
async fn active_web_session_defers_other_thread_then_cancels_on_read_or_fires_once_on_timeout() {
    let s = setup("presence-web").await;
    let desks = s.desks();
    set(&s.hub, push::DESK_TIMEOUT, "60").await;
    set(&s.hub, push::CAT_TURNS, "on").await;
    worker(&s.hub, "tv").await;
    worker(&s.hub, "tw1").await;
    worker(&s.hub, "tw2").await;
    let _o = s.hub.attach(11);
    let now = now_s();
    // Active Web session focused on tv
    desks.say_full(11, "tv", true, now, now, "web");
    // Alert on tw1 -> deferred (0 immediate pushes, badge stays 0)
    set(&s.hub, "alert.tw1", "done\tturn-tw1\tm\t1.1\tFirst finished").await;
    settle(&s).await;
    assert!(s.fake.alerts().is_empty(), "deferred while Web is active on tv");
    let book: Book = serde_json::from_str(&s.hub.setting(push::BOOK).await.unwrap_or_default()).unwrap_or_default();
    assert_eq!(book.held.len(), 1);
    assert!(book.held[0].deferred);
    assert_eq!(book.badge(0), 0, "deferred item does not inflate phone badge");
    // User reads tw1 on Web before timeout -> cancelled cleanly (0 pushes, 0 clears needed!)
    s.push.seen("tw1");
    settle(&s).await;
    s.push.flush_now();
    settle(&s).await;
    assert!(s.fake.alerts().is_empty(), "reading tw1 before timeout cancelled the deferred push");
    assert!(s.fake.clears().is_empty(), "never-delivered deferred item needs no silent clear");
    // Alert on tw2 while still on tv -> deferred; user does NOT read tw2; timeout expires -> fires ONCE
    set(&s.hub, "alert.tw2", "done\tturn-tw2\tm\t1.2\tSecond finished").await;
    settle(&s).await;
    assert!(s.fake.alerts().is_empty(), "still deferred before expiry");
    s.push.flush_now();
    let a = s.fake.wait(1).await;
    assert_eq!(a.len(), 1, "fires exactly once on timeout expiry: {a:?}");
    assert_eq!(a[0]["aps"]["badge"], 1);
    // Flushing again does NOT re-fire or double-count
    s.push.flush_now();
    settle(&s).await;
    assert_eq!(s.fake.alerts().len(), 1, "never double-fires after expiry");
}

#[tokio::test]
async fn duplicate_alerts_and_same_ask_never_double_fire_or_double_count() {
    let s = setup("dedup-exact").await;
    let _desks = s.desks();
    set(&s.hub, push::DESK_TIMEOUT, "0").await;
    set(&s.hub, push::CAT_TURNS, "on").await;
    worker(&s.hub, "tw").await;
    // Fire same logical alert key twice at different timestamps -> delivered ONCE
    push::alert(&s.hub, "tw", "done", "same-key-1", "Finished step", "", now_s()).await;
    let a = s.fake.wait(1).await;
    assert_eq!(a.len(), 1);
    push::alert(&s.hub, "tw", "done", "same-key-1", "Finished step", "", now_s() + 5).await;
    settle(&s).await;
    assert_eq!(s.fake.alerts().len(), 1, "duplicate alert key with newer timestamp is deduped");
    // Same open ask from both alert.<thread> and notify_person -> delivered ONCE, badge accurate
    s.hub.commit(&json!({"$":"AskOpened","id":"ask-dup-1","thread":"tw","tool":"Bash","detail":"run","at":now_s()})).await.unwrap();
    push::alert(&s.hub, "tw", "ask", "ask-k", "Needs you: run", "ask-dup-1", now_s()).await;
    let a = s.fake.wait(2).await;
    assert_eq!(a.len(), 2);
    let r = s.bots.tool_call_at(&s.chat, "notify_person", &json!({"reason":"needs_you","text":"Approve run","ask":"ask-dup-1"}), now_s() + 2).await;
    assert!(r.0, "{r:?}");
    settle(&s).await;
    assert_eq!(s.fake.alerts().len(), 2, "same ask from notify_person does not double-fire");
    let book: Book = serde_json::from_str(&s.hub.setting(push::BOOK).await.unwrap_or_default()).unwrap_or_default();
    assert_eq!(book.badge(1), 2, "1 unique done + 1 unique open ask = badge 2");
    assert!(book.seen_ids.iter().any(|d| d.id == "alert-tw-done-same-key-1"), "persisted dedup window recorded id");
}

/// Mark all as read (`push.mark_all_read`): one commit takes the badge to 0 on every client, whatever is waiting, and answers nothing.
#[tokio::test(flavor = "multi_thread")] async fn mark_all_as_read_takes_everything_to_zero_in_one_commit_and_answers_nothing() {
    let s = setup("read-all").await; let _desks = s.desks();
    let book_of = || async { s.hub.setting(push::BOOK).await.and_then(|v| serde_json::from_str::<Book>(&v).ok()).unwrap_or_default() };
    let state = || async { call(&s.hub, "push.state", json!({"pending":true})).await["result"].clone() };
    set(&s.hub, push::DESK_TIMEOUT, "0").await; set(&s.hub, push::CAT_TURNS, "on").await;
    for t in ["tw1", "tw2", "tw3"] { worker(&s.hub, t).await; push::alert(&s.hub, t, "done", &format!("k-{t}"), "Finished", "", now_s()).await; }
    s.hub.commit(&json!({"$":"AskOpened","id":"a1","thread":"tw1","tool":"Bash","detail":"run","at":now_s()})).await.unwrap();
    push::alert(&s.hub, "tw1", "ask", "ask-k", "Needs you: run", "a1", now_s()).await;
    // an ask that nobody told the phones about still counts, and so does a secret an agent waits for
    s.hub.commit(&json!({"$":"AskOpened","id":"a2","thread":"tw2","tool":"Bash","detail":"quiet","at":now_s()})).await.unwrap();
    let secret = crate::settings::secret::ask_key("vpn-key");
    set(&s.hub, &secret, &crate::settings::secret::ask_body("join", "tw3", "tw3", now_s())).await;
    s.fake.wait(5).await; settle(&s).await;
    let v = state().await; assert_eq!((v["badge"].as_u64(), v["keys"].as_array().unwrap().len()), (Some(6), 5), "{v}");
    // a desk and a phone's socket are listening
    let mut desk = s.hub.attach(7);
    let lines = s.hub.store.len();
    let r = call(&s.hub, "push.mark_all_read", json!({})).await; assert_eq!(r["ok"], true, "{r}");
    assert_eq!((r["result"]["badge"].as_u64(), r["result"]["before"].as_u64(), r["result"]["notifications"].as_u64()), (Some(0), Some(6), Some(5)), "{r}");
    // answered once it is on the disk, the clear last in the same batch
    let new: Vec<Value> = log(&s.hub).split_off(lines);
    let at = new.iter().position(|e| e["$"] == "PushCleared").expect("the clear is recorded when the answer comes");
    assert_eq!((new[at]["badge"].as_u64(), new[at]["all"].as_bool(), new[at]["keys"].as_array().unwrap().len()), (Some(0), Some(true), 5), "{:?}", new[at]);
    assert!(new[..at].iter().any(|e| e["key"] == push::BOOK), "{new:?}");
    let v = state().await; assert_eq!((v["badge"].as_u64(), v["keys"].as_array().unwrap().len(), v["pending"].as_array().unwrap().len()), (Some(0), 0, 0), "{v}");
    let mut heard = false; for _ in 0..200 { match desk.try_recv() { Ok(crate::hub::Out::Value(v)) if v["t"] == "notify.clear" => { assert_eq!(v["all"], true); heard = true; break } Ok(_) => {} Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await } }
    assert!(heard, "every desk is told");
    settle(&s).await;
    let c = s.fake.clears(); let c = c.last().unwrap(); assert_eq!((c["aps"]["badge"].as_u64(), c["all"].as_bool()), (Some(0), Some(true)), "{c}");
    // nothing was answered: both approvals and the secret still wait
    assert_eq!(crate::data::open_ask_total(&s.hub), 2); assert!(!s.hub.setting(&secret).await.unwrap_or_default().is_empty());
    let b = book_of().await; assert_eq!((b.open.len(), b.held.len(), b.read.len()), (2, 1, 3), "the ask, the secret and its reminder stay: {b:?}");
    // again: nothing to do, nothing written, nothing sent
    let (lines, sent) = (s.hub.store.len(), s.fake.clears().len());
    let r = call(&s.hub, "push.mark_all_read", json!({})).await; assert_eq!((r["result"]["badge"].as_u64(), r["result"]["before"].as_u64(), r["result"]["notifications"].as_u64()), (Some(0), Some(0), Some(0)), "{r}");
    settle(&s).await; assert_eq!((s.hub.store.len(), s.fake.clears().len()), (lines, sent));
    // what comes after counts from 0, and an answered one leaves without a trace
    s.hub.commit(&json!({"$":"AskOpened","id":"a3","thread":"tw3","tool":"Bash","detail":"new","at":now_s()})).await.unwrap();
    assert_eq!(state().await["badge"], 1, "a new approval is unread");
    s.hub.commit(&json!({"$":"AskClosed","id":"a1","answer":"accept","at":now_s()})).await.unwrap(); settle(&s).await;
    assert_eq!(state().await["badge"], 1); assert!(book_of().await.open.iter().all(|i| i.ask != "a1"));
}
/// The sidebar's unread results are read in the same commit, and a reply that comes later is unread again.
#[tokio::test(flavor = "multi_thread")] async fn mark_all_as_read_reads_the_finished_threads_too() {
    let s = setup("read-all-threads").await;
    let pol = crate::statehost::start_unshared(s.hub.hub.clone()); // what marks a thread's reply unread, and what the sidebar is drawn from
    for _ in 0..1000 { if pol.booted() { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await } assert!(pol.booted());
    let root = s.hub.cfg.home.join("w"); std::fs::create_dir_all(&root).unwrap();
    s.hub.commit(&json!({"$":"ProjectCreated","id":"pr","title":"Radio","root":root.to_str().unwrap(),"at":now_s()})).await.unwrap();
    let said = |t: &'static str, m: &'static str| [json!({"$":"TurnChanged","thread":t,"state":"running","at":now_s()}), json!({"$":"MessagePosted","thread":t,"msg":m,"role":"assistant","text":"Done.","at":now_s()}), json!({"$":"TurnChanged","thread":t,"state":"completed","at":now_s()})];
    for (t, m) in [("t1", "m1"), ("t2", "m2")] {
        s.hub.commit(&json!({"$":"ThreadCreated","id":t,"project":"pr","title":t,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now_s()})).await.unwrap();
        s.hub.commit_many(&said(t, m)).await.unwrap();
    }
    let unread = |t: &'static str| { let hub = s.hub.hub.clone(); async move { for _ in 0..200 { if crate::statehost::with_state_of(&hub, |st| st.pebble.is_autosettle_unread(t)) == Some(true) { return true } tokio::time::sleep(std::time::Duration::from_millis(20)).await } false } };
    assert!(unread("t1").await && unread("t2").await);
    let r = call(&s.hub, "push.mark_all_read", json!({})).await; assert_eq!((r["ok"].as_bool(), r["result"]["threads"].as_u64()), (Some(true), Some(2)), "{r}");
    assert_eq!((s.hub.setting("autosettle.read.t1").await.as_deref(), s.hub.setting("autosettle.read.t2").await.as_deref()), (Some("m1"), Some("m2")));
    assert!(crate::statehost::with_state_of(&s.hub, |st| !st.pebble.is_autosettle_unread("t1") && !st.pebble.is_autosettle_unread("t2")).unwrap());
    let r = call(&s.hub, "push.mark_all_read", json!({})).await; assert_eq!(r["result"]["threads"], 0, "{r}");
    s.hub.commit_many(&said("t1", "m3")).await.unwrap(); assert!(unread("t1").await, "a new reply is unread");
}
/// 2026-12-30: a clear that named 157 notifications was over what a carrier takes (4 KB), so no phone heard it and the icon kept its 160.
#[test] fn a_clear_of_many_keys_fits_a_push_and_keeps_its_badge() {
    let keys: Vec<String> = (0..200).map(|i| format!("alert-t1794347576-{i}-done-turn-1798665856")).collect();
    let f = Frame::clear(&keys, 0).all(); let named = f.payload["clear"].as_array().unwrap().len();
    assert!(named > 30 && named < 200, "{named}"); assert!(f.payload.to_string().len() < 3500, "{}", f.payload.to_string().len());
    assert_eq!((f.payload["aps"]["badge"].as_u64(), f.payload["all"].as_bool()), (Some(0), Some(true)));
    let few = Frame::clear(&keys[..3], 2); assert_eq!(few.payload["clear"].as_array().unwrap().len(), 3); assert!(few.payload["all"].is_null());
}
/// A book from before Mark all as read reads as it is, and one never marked is written as it was.
#[test] fn a_held_alert_about_an_open_ask_is_still_to_come() {
    let mut b: Book = serde_json::from_str(r#"{"open":[],"held":[],"last":0}"#).unwrap(); assert!(!serde_json::to_string(&b).unwrap().contains("read"));
    let i = |id: &str, ask: &str| push::Item { id: id.into(), ask: ask.into(), key: id.into(), at: 10, ..Default::default() };
    b.open = vec![i("n1", ""), i("n2", "a-closed"), i("n3", "a-open")]; b.held = vec![i("h1", ""), i("h2", "a-open2"), i("h3", "a-closed2")];
    let (keys, n) = b.read_all(&["a-open".into(), "a-open2".into()], 20);
    assert_eq!((keys, n), (vec!["n1".to_string(), "n2".into(), "n3".into()], 6));
    assert_eq!((b.open.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), b.held.iter().map(|i| i.id.as_str()).collect::<Vec<_>>()), (vec!["n3"], vec!["h2"]));
    assert_eq!(b.badge(0), 0); assert!(b.is_duplicate(&i("h1", ""), 21), "one that was held is not sent later");
}

// ---- the surfaces outside the app: what a glance says, and how an alert is treated ----
async fn glance(hub: &Arc<Hub>) -> Value { call(hub, "glance.get", json!({})).await["result"].clone() }
async fn call(hub: &Arc<Hub>, m: &str, p: Value) -> Value {
    let h = hub.rpc_for(m).unwrap_or_else(|| panic!("no {m}")); h.call(hub, &crate::api::Caller { gen: "test".into(), client: 0 }, &json!(1), m, &p).await.remove(0)
}
/// A thread in a folder that is there: what a yes costs is judged by where the work is.
async fn placed(s: &S) {
    worker(&s.hub, "tw").await;
    s.hub.commit(&json!({"$":"WorktreeSet","id":"tw","worktree":s.hub.cfg.home.to_string_lossy(),"at":1})).await.unwrap();
}
async fn asked(s: &S, id: &str, tool: &str, detail: &str) {
    s.hub.commit(&json!({"$":"AskOpened","id":id,"thread":"tw","kind":"approval","tool":tool,"detail":detail,"options":"","at":now_s()})).await.unwrap();
    push::alert(&s.hub, "tw", "ask", id, &format!("Needs you: {detail}"), id, now_s()).await;
}
/// The push list is written when it differs from the stored one: not after a press that changes nothing in it, and again after a write that failed.
#[tokio::test] async fn the_book_is_written_only_when_it_differs_from_the_stored_one() {
    let s = setup("book-same").await;
    let press = |value: &'static str| { let hub = s.hub.hub.clone(); async move { assert_eq!(call(&hub, "notify.page.act", json!({"action": "notify-quiet", "value": value, "fields": {}})).await["ok"], true, "{value}") } };
    let books = || log(&s.hub).iter().filter(|e| e["key"] == push::BOOK).count();
    press("on").await; settle(&s).await; let n = books();
    for v in ["off", "on", "off", "on"] { press(v).await; settle(&s).await }
    assert_eq!(books(), n, "nothing in it changed");
    // a message held for the quiet hours goes out while the disk refuses every write: the stored list still has it, and the next press puts that right
    let held = || async { s.hub.setting(push::BOOK).await.and_then(|v| serde_json::from_str::<Book>(&v).ok()).map_or(0, |b| b.held.len()) };
    person(&s, 0).await; set(&s.hub, push::QUIET, &quiet_around_now(&s).await).await; settle(&s).await;
    let r = notify(&s, "done", "Build finished", now_s()).await; assert!(r.0, "{r:?}"); settle(&s).await; assert_eq!(held().await, 1);
    s.hub.fail_writes.store(true, std::sync::atomic::Ordering::Relaxed); s.push.flush_now(); s.push.drained().await;
    assert_eq!((s.fake.alerts().len(), held().await), (1, 1), "sent, and the write failed");
    s.hub.fail_writes.store(false, std::sync::atomic::Ordering::Relaxed); set(&s.hub, push::QUIET_URGENT, "on").await; settle(&s).await;
    assert_eq!(held().await, 0, "written at the next press");
}
/// Settings, Notifications: "Phone delay while active", in the very words the window and the phone apps send (an installed app keeps sending them), and what stays refused.
#[tokio::test] async fn the_phone_delay_is_kept_as_the_clients_send_it() {
    let s = setup("desk-delay").await;
    let press = |action: &'static str, value: &'static str| { let hub = s.hub.hub.clone(); async move { call(&hub, "notify.page.act", json!({"action": action, "value": value, "fields": {}})).await } };
    // (the presets the clients offer, then "off", a hand-written one and the most there is)
    for (sent, kept) in [("30", "30"), ("60", "60"), ("120", "120"), ("300", "300"), ("0", "0"), ("off", "0"), ("45", "45"), ("3600", "3600")] {
        let value: &'static str = Box::leak(format!("notify.desk.timeout.s={sent}").into_boxed_str());
        let r = press("setting", value).await; assert_eq!(r["ok"], true, "{value}: {r}");
        assert_eq!(s.hub.setting(push::DESK_TIMEOUT).await.as_deref(), Some(kept), "{value}");
        assert_eq!(call(&s.hub, "push.status", json!({})).await["result"]["timeout_s"], kept.parse::<u64>().unwrap(), "{value}: what the page then shows");
    }
    for value in ["notify.desk.timeout.s=3601", "notify.desk.timeout.s=-1", "notify.desk.timeout.s=on", "notify.quiet=on", "agent.provider=on", "notify.needs=60"] {
        assert_eq!(press("setting", value).await["ok"], false, "{value}");
    }
    assert_eq!(s.hub.setting(push::DESK_TIMEOUT).await.as_deref(), Some("3600"), "a refused one changes nothing");
    assert_eq!(press("notify-desk-timeout", "120").await["ok"], true); assert_eq!(s.hub.setting(push::DESK_TIMEOUT).await.as_deref(), Some("120"));
}
#[tokio::test] async fn the_notification_sound_volume_is_validated_clamped_and_mutes_at_zero() {
    let s = setup("sound-vol").await;
    let press = |value: &'static str| { let hub = s.hub.hub.clone(); async move { call(&hub, "notify.page.act", json!({"action": "setting", "value": value, "fields": {}})).await } };
    assert_eq!(push::sound_volume(None), 100);
    assert_eq!(push::sound_volume(Some("")), 100);
    assert_eq!(push::sound_volume(Some("45")), 45);
    assert_eq!(push::sound_volume(Some("0")), 0);
    assert_eq!(push::sound_volume(Some("150")), 100);
    assert_eq!(push::sound_volume(Some("-5")), 0);
    assert_eq!(push::sound_volume(Some("bogus")), 100);
    assert!(push::sound_audible(None, Some("25")));
    assert!(!push::sound_audible(None, Some("0")));
    assert!(!push::sound_audible(Some("off"), Some("100")));
    assert!(crate::net::settings_sync::is_shared(push::SOUND_VOLUME));
    assert!(crate::net::settings_sync::value_ok(push::SOUND_VOLUME, "50"));
    assert!(!crate::net::settings_sync::value_ok(push::SOUND_VOLUME, "101"));
    for (sent, kept) in [("0", "0"), ("35", "35"), ("100", "100")] {
        let value: &'static str = Box::leak(format!("notify.sound.volume={sent}").into_boxed_str());
        assert_eq!(press(value).await["ok"], true, "{value}");
        assert_eq!(s.hub.setting(push::SOUND_VOLUME).await.as_deref(), Some(kept), "{value}");
        assert_eq!(call(&s.hub, "push.status", json!({})).await["result"]["settings"][push::SOUND_VOLUME], kept);
    }
    for bad in ["notify.sound.volume=101", "notify.sound.volume=-1", "notify.sound.volume=loud"] {
        assert_eq!(press(bad).await["ok"], false, "{bad}");
    }
    assert_eq!(s.hub.setting(push::SOUND_VOLUME).await.as_deref(), Some("100"));
    // Setting volume to 0% silences push alerts without flipping notify.sound off.
    assert_eq!(press("notify.sound.volume=0").await["ok"], true);
    let r = notify(&s, "needs_you", "Quiet check", now_s()).await; assert!(r.0, "{r:?}");
    let a = s.fake.wait(1).await;
    assert!(a[0]["aps"]["sound"].is_null(), "0% volume omits APNs sound: {a:?}");
}
#[tokio::test] async fn a_glance_says_what_waits_and_streamer_mode_hides_it_before_it_leaves_the_hub() {
    let s = setup("glance").await; placed(&s).await;
    s.hub.commit(&json!({"$":"TurnChanged","thread":"tw","turn":"r1","state":"running","at":now_s()})).await.unwrap();
    asked(&s, "a1", "Bash", "cargo test").await; asked(&s, "a2", "Bash", "rm -rf secret-plans").await;
    let g = glance(&s.hub).await;
    assert_eq!((g["pending"].as_u64(), g["streamer"].as_bool()), (Some(2), Some(false)), "{g}");
    assert_eq!((g["asks"][0]["quick"].as_str(), g["asks"][0]["risk"].as_str()), (Some("Bash: cargo test"), Some("low")));
    assert_eq!((g["asks"][1]["quick"].is_null(), g["asks"][1]["risk"].as_str(), g["asks"][1]["text"].as_str()), (true, Some("high"), Some("rm -rf secret-plans")), "a dangerous request is shown and never one tap");
    assert_eq!(g["threads"][0]["state"], "needs"); assert_eq!(g["bub"]["thread"], json!(s.chat));
    set(&s.hub, "privacy.streamer", "on").await;
    let t = glance(&s.hub).await.to_string();
    for hidden in ["Worker", "cargo test", "secret-plans"] { assert!(!t.contains(hidden), "{hidden} in {t}") }
    assert!(t.contains("\"a1\""), "the request is still counted and opens in the app");
}
/// An account of `n` threads put straight into the model: ties in activity, archived, deleted, never active and running ones, and the newest ones private.
async fn account(s: &S, n: usize, private: usize) {
    let mut m = s.hub.model.write().await;
    for i in 0..n {
        let id = if i < private { format!("mailcoord-x-{i}") } else { format!("g{i}") };
        m.threads.insert(id, crate::model::ThreadMeta { project: format!("p{}", i % 7), title: format!("## **Thread** [{i}](https://example.com/{i}) `x`"), turn: if i % 997 == 500 { "running" } else { "completed" }.into(),
            activity: if i % 53 == 52 { 0 } else { 5_000_000_000 - (i / 3) as u64 }, archived: i % 11 == 10, deleted: i % 13 == 12, ..Default::default() });
    }
    m.rebuild_secondary_indexes();
}
#[tokio::test] async fn a_glance_cleans_only_the_titles_it_shows_and_a_hidden_thread_gives_its_place_to_the_next() {
    let s = setup("glance-titles").await;
    for (n, private) in [(1_000, 0), (1_000, 20), (14_000, 20)] {
        { let mut m = s.hub.model.write().await; m.threads.retain(|id, _| !id.starts_with('g') && !id.starts_with("mailcoord-x-")); m.rebuild_secondary_indexes(); }
        account(&s, n, private).await;
        push::CLEANED.with(|c| c.set(0));
        let g = glance(&s.hub).await;
        let cleaned = push::CLEANED.with(|c| c.get());
        assert!(cleaned < 60, "{n} threads: {cleaned} titles cleaned to show {} running and {} recent", g["threads"].as_array().unwrap().len(), g["recent"].as_array().unwrap().len());
        // what is shown, worked out the plain way: every thread, newest first, then by id
        let mut want: Vec<(u64, String, String)> = s.hub.model.read().await.threads.iter()
            .filter(|(id, t)| !t.deleted && !t.archived && t.turn != "running" && t.activity > 0 && !id.starts_with("mailcoord-"))
            .map(|(id, t)| (t.activity, id.clone(), t.title.clone())).collect();
        want.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let want: Vec<Value> = want.iter().take(8).map(|(at, id, title)| json!([id, push::plain(title, 72), at])).collect();
        let got: Vec<Value> = g["recent"].as_array().unwrap().iter().map(|r| json!([r["thread"], r["title"], r["at"]])).collect();
        assert_eq!(got, want, "{n} threads, the newest {private} private");
        assert!(got.iter().all(|r| r[1].as_str().unwrap().starts_with("Thread ")), "cleaned: {got:?}");
        assert!(g["threads"].as_array().unwrap().iter().all(|r| r["title"].as_str().unwrap().starts_with("Thread ")), "{}", g["threads"]);
    }
}
#[tokio::test] async fn a_focus_that_hides_names_redacts_that_phone_and_no_other() {
    let s = setup("focus").await; device(&s.hub, "tok2").await;
    s.hub.commit(&crate::net::devices::prefs(&json!({"token":"tok2","private":true}), now_s()).unwrap()).await.unwrap();
    let r = notify(&s, "needs_you", "Approve the merger deck?", now_s()).await; assert!(r.0, "{r:?}");
    s.fake.wait(2).await;
    let by = |t: &str| s.fake.sent.lock().unwrap().iter().find(|x| x.0 == t && x.1.push_type == "alert").map(|x| x.1.payload.clone()).unwrap();
    assert_eq!(by("tok1")["aps"]["alert"]["body"], "Approve the merger deck?");
    assert_eq!((by("tok2")["aps"]["alert"]["body"].as_str(), by("tok2").to_string().contains("merger")), (Some("•••"), false));
    assert!(by("tok1")["aps"]["filter-criteria"].as_str().unwrap().starts_with("needs project=") && by("tok1")["aps"]["filter-criteria"].as_str().unwrap().ends_with(" named"));
    assert!(by("tok2")["aps"]["filter-criteria"].as_str().unwrap().ends_with(" hidden"));
    // a phone registering again in the same Focus stays hidden; the Focus ending shows names again, and neither touches its mute
    device(&s.hub, "tok2").await; assert!(s.bots.world().await.devices["tok2"].private);
    s.hub.commit(&crate::net::devices::prefs(&json!({"token":"tok2","mute":true}), now_s()).unwrap()).await.unwrap(); assert!(s.bots.world().await.devices["tok2"].private);
    s.hub.commit(&crate::net::devices::prefs(&json!({"token":"tok2","private":false}), now_s()).unwrap()).await.unwrap();
    { let w = s.bots.world().await; assert_eq!((w.devices["tok2"].private, w.devices["tok2"].mute), (false, true)); } // let go before the glance asks for it
    assert_eq!((call(&s.hub, "glance.get", json!({"private":true})).await["result"]["streamer"].clone(), glance(&s.hub).await["streamer"].clone()), (json!(true), json!(false)));
}
#[tokio::test] async fn an_alert_offers_allow_only_when_it_is_safe_and_news_of_a_thread_replaces_its_older_news() {
    let s = setup("treat").await; placed(&s).await; set(&s.hub, push::DESK_TIMEOUT, "0").await; set(&s.hub, push::CAT_TURNS, "on").await;
    asked(&s, "a1", "Bash", "cargo test").await; let a = s.fake.wait(1).await;
    assert_eq!((a[0]["aps"]["category"].as_str(), a[0]["aps"]["interruption-level"].as_str(), a[0]["quick"].as_str()), (Some("APPROVAL_ASK"), Some("time-sensitive"), Some("Bash: cargo test")));
    asked(&s, "a2", "Bash", "git push --force").await; let a = s.fake.wait(2).await;
    assert_eq!((a[1]["aps"]["category"].as_str(), a[1]["risk"].as_str(), a[1]["quick"].is_null()), (Some("APPROVAL_REVIEW"), Some("high"), true));
    push::alert(&s.hub, "tw", "done", "k1", "First", "", now_s()).await; s.fake.wait(3).await;
    push::alert(&s.hub, "tw", "done", "k2", "Second", "", now_s()).await; let a = s.fake.wait(4).await;
    assert_eq!((a[3]["aps"]["category"].as_str(), a[3]["aps"]["interruption-level"].as_str()), (Some("THREAD_DONE"), Some("active")));
    assert_eq!(a[2]["key"], a[3]["key"], "the second takes the first's place on the phone"); assert_eq!(a[2]["aps"]["badge"], a[3]["aps"]["badge"], "and is not counted twice");
    // answered on one device: the others are told which request went
    s.hub.commit(&json!({"$":"AskClosed","id":"a1","answer":"accept","at":now_s()})).await.unwrap(); settle(&s).await;
    assert!(s.fake.clears().iter().any(|c| c["dismiss_ask"] == "a1" && c["aps"]["badge"].is_u64()), "{:?}", s.fake.clears());
    // muted: its news stays quiet, its requests do not
    let r = call(&s.hub, "push.mute", json!({"thread":"tw","seconds":3600})).await; assert_eq!(r["ok"], true, "{r}");
    push::alert(&s.hub, "tw", "done", "k3", "Third", "", now_s()).await; settle(&s).await; assert_eq!(s.fake.alerts().len(), 4);
    asked(&s, "a3", "Read", "x.rs").await; assert_eq!(s.fake.wait(5).await.len(), 5);
    call(&s.hub, "push.mute", json!({"thread":"tw","seconds":0})).await; assert!(push::mutes(s.hub.setting(push::MUTES).await.as_deref(), now_s()).is_empty());
}
#[tokio::test] async fn an_agent_makes_a_widget_the_phone_hears_of_it_and_a_tap_comes_back() {
    use crate::agents::mcp::ToolSet;
    let s = setup("widgets").await; worker(&s.hub, "tw").await; let t = push::widgets::Tools(Arc::downgrade(&s.hub));
    let bad = t.call("tw", "widget_set", &json!({"title":"Tests","blueprint":{"body":{"type":"chart"}}})).await; assert!(!bad.0 && bad.1.to_string().contains("no block"), "{bad:?}");
    let r = t.call("tw", "widget_set", &json!({"title":"Tests","data":{"pass":3,"todo":[{"text":"ship","done":false}]},"blueprint":{"body":{"type":"vstack","children":[{"type":"metric","value":"{{pass}}"},{"type":"checklist","key":"todo"}]}}})).await;
    assert!(r.0, "{r:?}"); assert_eq!(r.1["id"], "tests"); settle(&s).await;
    assert!(s.fake.clears().iter().any(|c| c["widgets"] == json!(["tests"])), "a silent push names it");
    assert!(t.call("tw", "widget_set", &json!({"id":"tests","data":{"pass":4}})).await.0, "data alone");
    let w = call(&s.hub, "widgets.get", json!({"id":"tests"})).await["result"].clone(); assert_eq!((w["widget"]["data"]["pass"].as_u64(), w["widget"]["by"].as_str()), (Some(4), Some("tw"))); assert!(w["glance"]["threads"].is_array());
    let r = call(&s.hub, "widgets.act", json!({"id":"tests","do":"check","key":"todo","index":0,"text":"ship"})).await; assert_eq!(r["result"]["widget"]["data"]["todo"][0]["done"], true, "{r}");
    set(&s.hub, "privacy.streamer", "on").await; let l = call(&s.hub, "widgets.list", json!({})).await.to_string(); assert!(!l.contains("Tests") && l.contains("private"), "{l}");
    assert!(t.call("tw", "widget_delete", &json!({"id":"tests"})).await.0); assert_eq!(call(&s.hub, "widgets.get", json!({"id":"tests"})).await["ok"], false);
}
