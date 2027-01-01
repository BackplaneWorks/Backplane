//! The session against a stand-in helper (a shell script that speaks the helper's NDJSON): no microphone, no network, no model.
use super::*;
use crate::{hub::{Cfg, Out}, presenter::Canned};
use crate::plat::fs::PermissionsExt;
use std::sync::atomic::Ordering::SeqCst;

const HELPER: &str = r#"#!/bin/sh
here=$(dirname "$0")
case "$1" in
probe) exit 0;;
devices) echo '{"event":"devices","default":"m","devices":[{"name":"m","label":"Desk mic"}]}'; echo '{"event":"end"}';;
local-status) echo '{"event":"local","platform":"linux-x64","supported":true,"runtime":false,"vad":false,"models":[{"id":"parakeet-v2","label":"Parakeet v2","size":1000000,"installed":false}]}'; echo '{"event":"end"}';;
local-install)
  echo '{"event":"progress","what":"Parakeet v2","done":500000,"total":1000000,"phase":"download"}'
  if [ -e "$here/fail-install" ]; then echo '{"event":"error","error":"checksum mismatch"}'; echo '{"event":"end"}'; exit 1; fi
  echo '{"event":"end"}';;
serve)
  echo "$*" > "$here/serve-args"
  echo "$$" >> "$here/serve-spawns"
  echo '{"event":"loaded","ms":5,"rss_kb":716800,"model":"parakeet-v2"}'
  cat > /dev/null
  echo stopped > "$here/serve-stopped";;
file)
  echo "$*" > "$here/file-args"; cp "$2" "$here/form"
  echo '{"event":"ready"}'; echo '{"event":"done","item":"file","text":"Open key cad now.","segments":[[12,180,87,"Open key cad now."]]}'; echo '{"event":"end"}';;
live)
  echo "$*" > "$here/args"
  echo $$ > "$here/live-pid"
  case "$*" in *--always*)
    echo "$*" >> "$here/always-args"
    echo '{"event":"ready","recorder":"pw-record","device":"m","label":"Desk mic"}'; echo '{"event":"loaded","ms":5,"resident":true}'
    echo '{"event":"turn","item":"l0","p":0.2,"ms":30}'; echo '{"event":"done","item":"l0","text":"","words":[["Um.",0,20,90]]}'
    echo '{"event":"turn","item":"l1","p":0.95,"ms":30}'; echo '{"event":"done","item":"l1","text":"","words":[["Ship",100,120,99],["it",120,130,99],["today.",130,160,99]]}'
    cat > /dev/null; echo '{"event":"stopping"}'; echo '{"event":"end"}'; exit 0;;
  esac
  if [ -e "$here/low-conf" ]; then
    echo '{"event":"ready","recorder":"pw-record","device":"m","label":"Desk mic"}'; echo '{"event":"loaded","ms":5,"resident":true}'
    echo '{"event":"turn","item":"l0","p":0.95,"ms":30}'
    echo '{"event":"done","item":"l0","text":"","words":[["Check",0,20,99],["the",20,30,99],["blorp",30,50,35],["on",50,60,99],["R12.",60,80,99]]}'
    cat > /dev/null; echo '{"event":"stopping"}'; echo '{"event":"end"}'; exit 0
  fi
  if [ -e "$here/eot" ]; then
    echo '{"event":"ready","recorder":"pw-record","device":"m","label":"Desk mic"}'; echo '{"event":"loaded","ms":5,"resident":true}'
    echo '{"event":"turn","item":"l0","p":0.93,"ms":30}'
    echo '{"event":"done","item":"l0","text":"","words":[["Ship",0,20,99],["it",20,30,99],["today.",30,60,99]]}'
    cat > /dev/null; echo '{"event":"stopping"}'; echo '{"event":"end"}'; exit 0
  fi
  echo '{"event":"ready","recorder":"pw-record","device":"m","label":"Desk mic"}'
  echo '{"event":"level","v":40}'
  echo '{"event":"delta","item":"a","text":"Open key"}'
  echo '{"event":"delta","item":"a","text":" cad"}'
  cat > "$here/audio"
  echo '{"event":"stopping"}'
  echo '{"event":"done","item":"a","text":"Open key cad."}'
  echo '{"event":"end"}';;
esac
"#;
/// Writes the stand-in helper inside `home/helper` and points `BACKPLANE_VOICE_BIN` at it (serialized by `ONE`).
fn setup_bin(home: &Path) -> PathBuf {
    let d = home.join("helper"); std::fs::create_dir_all(&d).unwrap();
    let f = d.join("backplane-voice"); crate::plat::tmp::exe(&f, HELPER);
    std::env::set_var("BACKPLANE_VOICE_BIN", &f); d
}
/// For what comes by itself when the code is right, however slow the machine: only a fault waits this long. Nothing here is measured against real time.
const STUCK: Duration = Duration::from_secs(120);
async fn comes(mut it: impl FnMut() -> bool) -> bool { let t0 = Instant::now(); loop { if it() { return true } if t0.elapsed() > STUCK { return false } tokio::time::sleep(Duration::from_millis(20)).await } }
/// A clock that stands still until the test moves it (`Rig::pass`).
pub(super) struct Hand { now: tokio::sync::watch::Sender<Instant>, /** what a stop waits for */ next: Mutex<Option<Instant>> }
impl Hand {
    pub(super) fn now(&self) -> Instant { *self.now.borrow() }
    pub(super) async fn until(&self, t: Instant) { let mut now = self.now.subscribe(); *self.next.lock().unwrap() = Some(t); let _ = now.wait_for(|n| *n >= t).await; }
}
/// The tests share `BACKPLANE_VOICE_BIN`: one at a time.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
struct Rig { hub: Arc<Hub>, v: Arc<Voice>, out: crate::hub::Outbox, bin: PathBuf, home: crate::plat::tmp::TempDir }
async fn rig(tag: &str) -> Rig {
    let home = crate::plat::tmp::short_dir(&format!("v-{tag}"));
    let bin = setup_bin(&home);
    let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let out = hub.attach(1); let v = start(&hub); let _ = v.clock.hand.set(Hand { now: tokio::sync::watch::Sender::new(Instant::now()), next: Mutex::new(None) });
    let _ = v.seen.set(Mutex::new((Ask::Seen(vec![]), Ask::Seen(false)))); // nobody else records, not locked: never what the machine shows that runs the tests
    Rig { hub, v, out, bin, home }
}
impl Rig {
    async fn rpc(&self, p: Value) -> Value { let h = self.hub.rpc_for("bots.voice").unwrap(); h.call(&self.hub, &Caller { gen: "1".into(), client: 1 }, &json!(7), "bots.voice", &p).await.remove(0) }
    fn key(&self) { std::fs::create_dir_all(self.home.join("secrets")).unwrap(); std::fs::write(key_path(&self.home), "sk-abcdefghijklmnopqrstuvwxyz\n").unwrap(); }
    fn over(&self) -> bool { self.v.st.lock().unwrap().live.is_none() }
    /// The session still takes sound.
    fn hears(&self) -> bool { self.v.st.lock().unwrap().live.as_ref().is_some_and(|l| l.audio.is_some()) }
    /// After a stop, `secs` go by: returns once the stop has done all it does until then (it waits for a later moment, or it closed the sound).
    async fn pass(&self, secs: u64) {
        let h = self.v.clock.hand.get().unwrap(); h.now.send_modify(|n| *n += Duration::from_secs(secs));
        assert!(comes(|| !self.hears() || h.next.lock().unwrap().is_some_and(|t| t > h.now())).await, "the stop does nothing");
    }
    /// Frames until `done` says so.
    async fn until(&mut self, mut done: impl FnMut(&Value) -> bool) -> Vec<Value> {
        let mut all = vec![];
        loop {
            let o = tokio::time::timeout(STUCK, self.out.recv()).await.unwrap_or_else(|_| panic!("no end: {all:?}"));
            if let Some(Out::Value(v)) = o { if v["t"] == "voice" { let stop = done(&v); all.push(v); if stop { return all } } }
        }
    }
}
fn off(v: &Value) -> bool { v["ev"] == "view" && v["view"]["on"] == false }
fn replay(fs: &[Value], draft: &str) -> String { edits(fs, draft, words::len(draft)) }
fn edits(fs: &[Value], draft: &str, caret: usize) -> String {
    let (mut t, mut m) = (draft.to_string(), caret);
    for f in fs { if f["ev"] == "edit" { let e = crate::voice::place::Edit { del: f["del"].as_u64().unwrap() as usize, ins: f["ins"].as_str().unwrap().into(), adv: f["adv"].as_u64().unwrap() as usize, to: f["to"].as_u64().unwrap() as usize, back: f["back"].as_u64().unwrap_or(0) as usize }; (t, m, _) = crate::voice::place::apply(&t, m, &e); } }
    t
}

#[tokio::test(flavor = "multi_thread")] async fn a_session_writes_corrected_words_and_ends_when_stopped() {
    let _g = ONE.lock().await; let mut r = rig("live").await; r.key();
    commit(&r.hub, &[("voice.e.kicad".to_string(), "KiCad = key cad".to_string())]).await.unwrap();
    let a = r.rpc(json!({"op":"start","thread":"t1","draft":"see","caret":3,"src":"hub"})).await; assert_eq!(a["path"], "");
    let fs = r.until(|v| v["ev"] == "edit").await;
    assert_eq!(fs.iter().find(|f| f["ev"] == "view").unwrap()["view"]["state"], "starting");
    let again = r.rpc(json!({"op":"start","thread":"t2","draft":""})).await; assert_eq!(again["ok"], true);
    assert_eq!(r.rpc(json!({"op":"view","thread":"t2"})).await["view"]["note"], "Dictation: already listening: stop the other dictation first");
    let mut all = fs; assert_eq!(r.rpc(json!({"op":"stop"})).await["ok"], true);
    all.extend(r.until(|v| off(v) && v["thread"] == "t1").await);
    assert_eq!(replay(&all, "see"), "see open KiCad.");
    let last = all.last().unwrap(); assert_eq!(last["view"]["fixes"][0]["label"], "KiCad ← key cad ↶"); assert_eq!(last["view"]["bad"], false);
    let args = std::fs::read_to_string(r.bin.join("args")).unwrap(); assert!(args.contains("--key-file") && args.contains("--keywords-file") && !args.contains("sk-"), "{args}");
    assert_eq!(std::fs::read_to_string(keywords_path(&r.home)).unwrap(), "KiCad");
}
#[tokio::test(flavor = "multi_thread")] async fn a_clients_audio_goes_to_its_session_and_only_its_key_opens_it() {
    let _g = ONE.lock().await; let mut r = rig("up").await; r.key();
    let a = r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"client"})).await; let path = a["path"].as_str().unwrap().to_string(); assert!(path.starts_with("/voice/in?s="), "{a}");
    let key = path.split('=').nth(1).unwrap().to_string();
    r.until(|v| v["ev"] == "edit").await;
    assert!(r.v.sink("").is_none() && r.v.sink("wrong").is_none(), "no key, no way in");
    let (id, tx, _) = r.v.sink(&key).unwrap(); tx.unwrap().send(b"pcm-bytes".to_vec()).await.unwrap(); r.v.close_audio(id);
    r.until(off).await;
    assert_eq!(std::fs::read(r.bin.join("audio")).unwrap(), b"pcm-bytes"); assert!(std::fs::read_to_string(r.bin.join("args")).unwrap().contains("--source stdin --rate 16000"));
    assert!(r.v.sink(&key).is_none(), "the session is gone, and its key with it");
}
/// One `POST /voice/in` over a real socket.
async fn upload(r: &Rig, target: &str, body: &[u8]) -> (String, String) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = l.local_addr().unwrap(); let b = body.to_vec();
    let c = tokio::spawn(async move { let mut c = tokio::net::TcpStream::connect(addr).await.unwrap(); c.write_all(&b).await.unwrap(); c });
    let (mut s, _) = l.accept().await.unwrap(); let req = Req { method: "POST".into(), target: target.into(), headers: vec![], body: vec![], peer: None, trusted: false };
    let a = VoiceIn(r.v.clone()).call_body(&r.hub, &req, Body::new(&mut s, body.len() as u64, false)).await; drop(c.await); (a.status.into(), String::from_utf8(a.body).unwrap())
}
#[tokio::test(flavor = "multi_thread")] async fn sound_sent_again_is_heard_once_and_sound_nobody_hears_is_never_ok() {
    let _g = ONE.lock().await; let mut r = rig("again").await; r.key(); let ok = |n: u32| ("200 OK".to_string(), format!("ok {n}"));
    let a = r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"client"})).await; let p = a["path"].as_str().unwrap().to_string();
    r.until(|v| v["ev"] == "edit").await;
    assert_eq!(upload(&r, &format!("{p}&at=0"), b"abcd").await, ok(4));
    assert_eq!(upload(&r, &format!("{p}&at=0"), b"abcdef").await, ok(6), "the part it had is skipped");
    assert_eq!(upload(&r, &format!("{p}&at=2"), b"cd").await, ok(6));
    assert_eq!(upload(&r, &format!("{p}&at=6"), b"").await, ok(6), "asked how much it has");
    for at in ["9", "18446744073709551615"] { assert_eq!(upload(&r, &format!("{p}&at={at}"), b"x").await.0, "409 Conflict", "a hole is not filled with what comes after it") }
    assert_eq!(upload(&r, &p, b"gh").await, ("200 OK".into(), "ok".into()), "a client that does not say where its sound begins: as ever");
    // the person stopped: sound still on its way is waited for, also when none came for longer than 3 s
    r.rpc(json!({"op":"stop"})).await;
    for (i, b) in [b"ij", b"kl"].iter().enumerate() { r.pass(7).await; assert_eq!(upload(&r, &format!("{p}&at={}", 8 + 2 * i), *b).await.0, "200 OK"); }
    assert_eq!(upload(&r, &format!("{p}&at=12&end=1"), b"m").await, ok(13));
    let late = upload(&r, &format!("{p}&at=13"), b"never heard").await.0; assert!(late.starts_with("409") || late.starts_with("404"), "{late}");
    r.until(off).await; assert_eq!(std::fs::read(r.bin.join("audio")).unwrap(), b"abcdefghijklm");
    assert!(comes(|| r.over()).await);
    assert_eq!(upload(&r, &format!("{p}&at=12&end=1"), b"m").await, ok(13), "the answer to the last request was lost: all of it did arrive");
    assert_eq!(upload(&r, &format!("{p}&at=13"), b"n").await, ("404 Not Found".into(), "no such session 13".into()));
    assert_eq!(upload(&r, &p, b"n").await, ("404 Not Found".into(), "no such session".into()));
}
/// Every way a session ends or is stopped. `sends`: a client records, and its sound goes on coming whatever happens, as from one that does not hear the stop; else the hub records.
struct Way { name: &'static str, sends: Sends, always: bool, end: End, /** seconds after the stop when the sound is closed, and heard until then (0: at once, or as soon as the hub sees it) */ closes: u64 }
#[derive(Clone, Copy, PartialEq)] enum Sends { At, /** `at`, and the first request 2 s after the stop */ AtLate, Plain, /** without `at`, for 4 s after the stop */ Brief, /** one request without an end */ Endless, Hub }
#[derive(Clone, Copy, PartialEq)] enum End { /** at the client that records */ Stop, /** at another client */ Other, /** always-on switched off there, in Settings */ Settings, /** its last request */ Last, Gone, HelperDies, /** always-on, Backplane in the background */ Paused }
#[tokio::test(flavor = "multi_thread")] async fn every_way_a_session_ends_ends_it_while_sound_still_comes() {
    use {End::*, Sends::*};
    let ways = [("stop", At, false, Stop, 15), ("stop, without at", Plain, false, Stop, 15), ("stop, without at, and the sound ends", Brief, false, Stop, 7), ("stop in the middle of a request", Endless, false, Stop, 15),
        ("stopped at another client", At, false, Other, 15), ("stopped at another client before its first request", AtLate, false, Other, 15),
        ("stopped at another client, without at", Plain, false, Other, 3), ("stopped at another client in the middle of a request, without at", Endless, false, Other, 3), ("always-on muted", At, true, Stop, 15), ("always-on stopped at another client", At, true, Other, 15), ("always-on off in Settings", At, true, Settings, 15),
        ("always-on off in Settings, without at", Plain, true, Settings, 3), ("the last request", At, false, Last, 0), ("the client is gone", At, false, Gone, 0), ("the client is gone in the middle of a request", Endless, false, Gone, 0),
        ("the helper dies", At, false, HelperDies, 0), ("the hub records: stop", Hub, false, Stop, 0), ("the hub records: stopped at another client", Hub, false, Other, 0), ("the hub records: off in Settings", Hub, true, Settings, 0),
        ("the hub records: the client is gone", Hub, false, Gone, 0), ("the hub records: the helper dies", Hub, false, HelperDies, 0), ("the hub records: paused", Hub, true, Paused, 0)].map(|(name, sends, always, end, closes)| Way { name, sends, always, end, closes });
    let _g = ONE.lock().await; let mut rigs = vec![];
    for (i, w) in ways.iter().enumerate() {
        let mut r = rig(&format!("e{i}")).await; r.key(); let other = r.hub.attach(2);
        // the pause this test makes itself, and none for the screen or the microphone of the machine it runs on
        commit(&r.hub, &[("away", "on"), ("lock", "off"), ("call", "off")].map(|(k, v)| (format!("voice.always.pause.{k}"), v.to_string()))).await.unwrap();
        let a = r.rpc(json!({"op":"start","thread":"t1","draft":"","src":if w.sends == Hub { "hub" } else { "client" },"always":w.always})).await; let p = a["path"].as_str().unwrap().to_string(); assert_eq!(p.is_empty(), w.sends == Hub, "{}: {a}", w.name);
        let f = r.bin.join("live-pid"); comes(|| std::fs::read_to_string(&f).is_ok_and(|p| p.ends_with('\n'))).await;
        let pid = std::fs::read_to_string(&f).expect(w.name).trim().to_string(); r.until(|v| v["ev"] == "view" && v["view"]["state"] == "live").await; rigs.push((w, r, other, p, pid));
    }
    let bad: Vec<String> = futures_util::future::join_all(rigs.into_iter().map(|(w, r, other, p, pid)| async move { let e = ends(w, r, &p, &pid).await; drop(other); e.map(|e| format!("{}: {e}", w.name)) })).await.into_iter().flatten().collect();
    assert!(bad.is_empty(), "{} of {} ways:\n{}", bad.len(), ways.len(), bad.join("\n"));
}
async fn ends(w: &Way, mut r: Rig, p: &str, pid: &str) -> Option<String> {
    let runs = || crate::proc::std_cmd(crate::proc::Kind::Local, "kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success();
    if w.sends == Sends::Endless { let (v, hub, q) = (r.v.clone(), r.hub.clone(), p.to_string()); tokio::spawn(async move {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let addr = l.local_addr().unwrap();
        tokio::spawn(async move { let mut c = tokio::net::TcpStream::connect(addr).await.unwrap(); while c.write_all(&[0; 640]).await.is_ok() { tokio::time::sleep(Duration::from_millis(20)).await } });
        let (mut s, _) = l.accept().await.unwrap(); let req = Req { method: "POST".into(), target: q, headers: vec![], body: vec![], peer: None, trusted: false };
        VoiceIn(v).call_body(&hub, &req, Body::new(&mut s, PIECE_MAX, false)).await
    }); }
    let bytes = |r: &Rig| r.v.st.lock().unwrap().live.as_ref().map(|l| l.got.lock().unwrap().bytes);
    let mut at = 0; let mut send = async |r: &Rig, end: &str| {
        if matches!(w.sends, Sends::At | Sends::AtLate | Sends::Plain | Sends::Brief) { let t = if matches!(w.sends, Sends::At | Sends::AtLate) { format!("{p}&at={at}{end}") } else { p.to_string() }; upload(r, &t, &[0; 6400]).await; at += 6400; }
        if w.sends == Sends::Endless { let b = bytes(r); comes(|| bytes(r) != b || !r.hears()).await; } tokio::time::sleep(Duration::from_millis(20)).await };
    if w.sends != Sends::AtLate { for _ in 0..3 { send(&r, "").await } } if !runs() { return Some(format!("it ended before it was stopped: {}", r.v.view("t1"))) }
    let h = r.hub.rpc_for("bots.voice").unwrap(); let call = async |r: &Rig, client: u64, p: Value| { let a = h.call(&r.hub, &Caller { gen: "2".into(), client }, &json!(8), "bots.voice", &p).await.remove(0); assert_eq!(a["ok"], true, "{a}") };
    match w.end {
        End::Stop => call(&r, 1, json!({"op":"stop"})).await, End::Other => call(&r, 2, json!({"op":"stop"})).await,
        End::Settings => call(&r, 2, json!({"op":"page-act","action":"setting","value":format!("{}=off", super::super::always::ON)})).await,
        End::Last => send(&r, "&end=1").await, End::Gone => r.hub.detach(1),
        End::HelperDies => assert!(crate::proc::std_cmd(crate::proc::Kind::Local, "kill").arg(pid).status().unwrap().success()),
        End::Paused => call(&r, 1, json!({"op":"act","thread":"","action":"voice-focus","value":"0","draft":""})).await,
    }
    // the client that records is told, so that its microphone goes off now: no time has passed, and the session is still there
    if matches!(w.end, End::Other | End::Settings) { let mut want = vec!["stop"]; if w.end == End::Settings { want.push("always") }
        while !want.is_empty() { match tokio::time::timeout(STUCK, r.out.recv()).await { Ok(Some(Out::Value(v))) if v["t"] == "voice" => want.retain(|k| v["ev"] != **k), Ok(Some(_)) => {} _ => return Some(format!("the client that records is not told: {want:?}")) } } }
    // the sound that comes is heard until `closes`, and then no more
    for t in 1..=w.closes {
        r.pass(1).await; if r.hears() != (t < w.closes) { return Some(format!("{t} s after the stop it {}", if r.hears() { "still listens" } else { "listens no more" })) }
        if match w.sends { Sends::Brief => t <= 4, Sends::AtLate => t >= 2, _ => true } { send(&r, "").await }
    }
    let t0 = Instant::now();
    while !r.over() || runs() { if t0.elapsed() > STUCK { return Some(format!("the session is {}, its helper {}", if r.over() { "over" } else { "live" }, if runs() { "listens" } else { "is gone" })) } send(&r, "").await }
    // and it stays over
    if w.end != End::HelperDies && r.v.st.lock().unwrap().always.as_ref().is_some_and(|a| !a.off && a.paused.is_empty()) { return Some("it is about to start again".into()) }
    for _ in 0..15 { send(&r, "").await; tokio::time::sleep(Duration::from_millis(80)).await } (!r.over()).then(|| "it started again".into())
}
/// A window that records looks at its own machine: it gets what the person set, also when that changes elsewhere, and says what it cannot see. A lost one is not "running".
#[tokio::test(flavor = "multi_thread")] async fn a_window_that_records_is_told_what_pauses_always_on() {
    let _g = ONE.lock().await; let mut r = rig("pause").await; r.key(); let _other = r.hub.attach(2); let on = format!("{}=on", super::super::always::ON);
    let h = r.hub.rpc_for("bots.voice").unwrap(); let call = async |r: &Rig, client: u64, p: Value| { let a = h.call(&r.hub, &Caller { gen: "2".into(), client }, &json!(8), "bots.voice", &p).await.remove(0); assert_eq!(a["ok"], true, "{a}") };
    let set = |v: &str| json!({"op":"page-act","action":"setting","value":v});
    call(&r, 1, set(&on)).await; let f = r.until(|v| v["ev"] == "always").await.pop().unwrap(); assert_eq!((&f["want"], &f["running"], &f["pause"]), (&json!(true), &json!(false), &json!({"lock":true,"call":true,"away":false,"ignore":[]})));
    call(&r, 1, json!({"op":"start","thread":"t1","draft":"","src":"client","always":true,"blind":"lock"})).await; assert_eq!(r.hub.info_now()[page::BLIND], "lock");
    // changed at another client: nobody starts for it
    call(&r, 2, set(&format!("{}=on", super::super::always::PAUSE_AWAY))).await; let f = r.until(|v| v["ev"] == "always").await.pop().unwrap(); assert_eq!((&f["running"], &f["pause"]["away"]), (&json!(true), &json!(true)));
    call(&r, 2, json!({"op":"page-act","action":"voice-always-ignore","value":"Zoom, OBS"})).await; let f = r.until(|v| v["ev"] == "always").await.pop().unwrap(); assert_eq!(f["pause"]["ignore"], json!(["Zoom", "OBS"]));
    // its connection is lost, and it comes back as another client
    r.hub.detach(1); r.out = r.hub.attach(3); call(&r, 3, json!({"op":"always"})).await; let f = r.until(|v| v["ev"] == "always").await.pop().unwrap(); assert_eq!((&f["want"], &f["running"]), (&json!(true), &json!(false)));
    let rows = |p: &[(&str, &str)], blind: &str| page::phone_rows(&p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), &json!({page::BLIND: blind})).iter().filter(|r| r["label"] == "Not seen on this machine").map(|r| r["note"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let on = (super::super::always::ON, "on"); assert!(rows(&[on], "").is_empty() && rows(&[on, (super::super::always::PAUSE_LOCK, "off")], "lock").is_empty());
    assert_eq!(rows(&[on], "lock"), ["Whether the screen is locked. The microphone stays open then."]); assert!(rows(&[on], "lock,call")[0].contains("another app"));
}
#[tokio::test(flavor = "multi_thread")] async fn a_client_that_goes_away_stops_the_microphone() {
    let _g = ONE.lock().await; let mut r = rig("gone").await; r.key();
    r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"hub"})).await; r.until(|v| v["ev"] == "edit").await;
    r.hub.detach(1);
    assert!(comes(|| r.over()).await, "the session outlived its client");
}
#[tokio::test(flavor = "multi_thread")] async fn the_key_is_checked_kept_masked_and_never_answered() {
    let _g = ONE.lock().await; let r = rig("key").await;
    assert_eq!(r.rpc(json!({"op":"api-add","name":"@voice","value":"not a key"})).await["error"], "that is not an OpenAI API key (they start with sk-)");
    let a = r.rpc(json!({"op":"api-add","name":"@voice","value":"sk-abcdefghijklmnopqrstuvwxyz"})).await; assert_eq!(a["voiceKey"], "sk-…wxyz"); assert!(!a.to_string().contains("sk-abc"));
    assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(key_path(&r.home)).unwrap().permissions().mode() & 0o777, 0o600), 0o600);
    assert!(crate::settings::keys::names_kept(&r.home).is_empty(), "dictation's key is not one of the agents' API keys");
    assert_eq!(r.hub.info_now()["voice.key"], "sk-…wxyz");
    assert_eq!(r.rpc(json!({"op":"unkey"})).await["ok"], true); assert!(!key_path(&r.home).exists()); assert_eq!(r.hub.info_now().get("voice.key"), None);
    assert_eq!(r.rpc(json!({"op":"api-add","name":"OTHER_KEY","value":"v"})).await["apiKeys"], "OTHER_KEY", "the other API keys still answer here");
    assert_eq!(r.rpc(json!({"op":"nonsense"})).await["error"], "unknown voice request");
}

#[cfg(unix)] #[tokio::test(flavor = "multi_thread")] async fn concurrent_cold_wakes_spawn_only_one_resident_server() {
    let _g = ONE.lock().await;
    std::env::remove_var("BACKPLANE_VOICE_IDLE_SECS");
    let r = rig("resident-race").await;
    std::fs::create_dir_all(local_dir(&r.home)).unwrap();
    std::fs::write(local_dir(&r.home).join("ready-parakeet-v2"), "ok").unwrap();
    std::fs::write(local_dir(&r.home).join("ready-parakeet-v3"), "ok").unwrap();
    std::fs::write(local_dir(&r.home).join("smart-turn-v3.2-cpu.onnx"), "ok").unwrap();
    let res = resident::of(&r.home).unwrap();
    // Four concurrent callers wake the idle recognizer at the exact same instant.
    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let (res, home, b) = (res.clone(), r.home.to_path_buf(), barrier.clone());
        handles.push(tokio::spawn(async move {
            b.wait().await;
            res.server(&home, "parakeet-v2")
        }));
    }
    let mut holds = Vec::new();
    for h in handles {
        let got = h.await.unwrap();
        assert!(got.is_some(), "every concurrent cold-wake caller must receive the shared socket");
        holds.push(got.unwrap());
    }
    let up = |r: &Rig| r.hub.info_now()["voice.resident"].as_str().map_or(false, |s| s.contains("\"loaded\""));
    assert!(comes(|| up(&r)).await, "{}", r.hub.info_now());
    let spawns = std::fs::read_to_string(r.bin.join("serve-spawns")).unwrap_or_default();
    assert_eq!(spawns.lines().count(), 1, "concurrent cold wakes must spawn exactly one serve process, got: {spawns:?}");
    drop(holds);
    // Switching models while a stale socket exists unlinks it before spawning the new model.
    commit(&r.hub, &[("voice.model".into(), "parakeet-v3".into())]).await.unwrap();
    let sock = resident::sock_path(&r.home).unwrap();
    std::fs::write(&sock, b"stale").unwrap();
    let switched = res.server(&r.home, "parakeet-v3");
    assert!(switched.is_some());
    assert!(!sock.exists(), "stale socket from old model must be unlinked on model switch");
    comes(|| std::fs::read_to_string(r.bin.join("serve-spawns")).unwrap_or_default().lines().count() >= 2).await;
    let spawns = std::fs::read_to_string(r.bin.join("serve-spawns")).unwrap_or_default();
    assert_eq!(spawns.lines().count(), 2, "model switch spawns the new model server");
    assert!(std::fs::read_to_string(r.bin.join("serve-args")).unwrap().contains("--model parakeet-v3"));
}


/// Always-on with the hub's own microphone, look by look: what the machine shows (`app`, `locked`), and whether the microphone is open after it.
#[tokio::test(flavor = "multi_thread")] async fn a_look_that_does_not_answer_leaves_the_hubs_microphone_as_it_was() {
    let _g = ONE.lock().await; let (free, none) = (|| Ask::Seen(false), || Ask::Seen(vec![])); let zoom = || Ask::Seen(vec!["Zoom".to_string()]);
    let cases: Vec<(&str, Vec<(Shown, bool)>)> = vec![
        ("locked, then it hangs", vec![((none(), free()), true), ((none(), Ask::Seen(true)), false), ((none(), Ask::Late), false), ((Ask::Late, Ask::Late), false), ((none(), free()), true)]),
        ("another app, then it hangs", vec![((none(), free()), true), ((zoom(), free()), false), ((Ask::Late, free()), false), ((none(), free()), true)]),
        ("free, then it hangs", vec![((none(), free()), true), ((Ask::Late, Ask::Late), true), ((Ask::Late, Ask::Seen(true)), false)]),
        ("it hangs from the start", vec![((Ask::Late, Ask::Late), false), ((none(), Ask::Late), false), ((Ask::Late, free()), true)]),
        ("only the apps hang from the start", vec![((Ask::Late, free()), false), ((none(), free()), true)]),
        ("locked before it is turned on", vec![((none(), Ask::Seen(true)), false), ((none(), free()), true)]),
        ("it cannot be seen here", vec![((Ask::Not, Ask::Not), true)]),
    ];
    for (i, (name, looks)) in cases.into_iter().enumerate() {
        let r = rig(&format!("hangs{i}")).await; r.key(); let mut on = false;
        for (n, (seen, open)) in looks.into_iter().enumerate() {
            let cannot = seen.0 == Ask::Not; *r.v.seen.get().unwrap().lock().unwrap() = seen;
            if n == 0 { r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"hub","always":true})).await; }
            // two looks that began after the change: what the second one wakes for, the first has done
            for _ in 0..2 { let t = r.v.looks.load(SeqCst); r.v.wake.notify_one(); assert!(comes(|| r.v.looks.load(SeqCst) > t).await, "{name}, look {n}: nobody looks") }
            if open != on { assert!(comes(|| r.hears() == open).await, "{name}, look {n}: the microphone is {}", if open { "closed" } else { "open" }) }
            assert_eq!(r.hears(), open, "{name}, look {n}"); on = open;
            assert_eq!(r.hub.info_now()[page::BLIND].as_str().unwrap_or(""), if cannot { "lock,call" } else { "" }, "{name}, look {n}");
            // the helper writes this down as it starts: before the first look that allows it, the microphone was not open even for a moment
            if n == 0 && !open { assert!(comes(|| r.over()).await); assert!(!r.bin.join("always-args").exists(), "{name}: it was on before the look") }
            if !open { assert!(comes(|| r.over()).await); assert_ne!(r.v.view("t1")["always"]["paused"], "", "{name}, look {n}: it says why") }
        }
        r.rpc(json!({"op":"stop"})).await; assert!(comes(|| r.over()).await);
    }
}
/// What is typed already counts for the first words, also when they wait for the look (or for the screen to be unlocked), and for no later start.
#[tokio::test(flavor = "multi_thread")] async fn always_on_with_the_hubs_microphone_goes_on_after_what_is_typed() {
    let _g = ONE.lock().await;
    for (i, (name, draft, caret, locked, want)) in [("free", "see", 3, false, "see ship it today."), ("in the middle", "see  now", 4, false, "see ship it today"), ("locked at first", "see", 3, true, "see ship it today."), ("nothing typed", "", 0, false, "Ship it today.")].into_iter().enumerate() {
        let mut r = rig(&format!("typed{i}")).await; commit(&r.hub, &[("voice.engine".to_string(), "local".to_string())]).await.unwrap(); if locked { r.v.seen.get().unwrap().lock().unwrap().1 = Ask::Seen(true) }
        r.rpc(json!({"op":"start","thread":"t1","draft":draft,"caret":caret,"src":"hub","always":true})).await;
        if locked { r.until(|v| v["ev"] == "view" && v["view"]["always"]["paused"] == "the screen is locked").await; r.v.seen.get().unwrap().lock().unwrap().1 = Ask::Seen(false); r.v.wake.notify_one() }
        let fs = r.until(|v| v["ev"] == "edit").await; let t = edits(&fs, draft, caret); assert!(t.starts_with(want) && t.ends_with(if caret < words::len(draft) { " now" } else { want }), "{name}: {t:?} {fs:?}");
        // the session ends by itself, and always-on starts again: that draft is gone, sent or not
        let id = r.v.st.lock().unwrap().live.as_ref().unwrap().id; r.v.close_audio(id); let fs = r.until(|v| v["ev"] == "edit").await; assert_eq!(edits(&fs, "", 0), "Ship it today.", "{name}, the next one: {fs:?}");
        r.rpc(json!({"op":"stop"})).await; assert!(comes(|| r.over()).await);
    }
}

/// Two or more clients and one hub: 1 and 2 are the same paired device (two connections, or two tabs), 3 is another one, 4 and 5 have the hub's own token.
struct Two { r: Rig, _reg: Arc<crate::net::pairing::Registry>, outs: HashMap<u64, crate::hub::Outbox> }
async fn two(tag: &str) -> Two {
    let r = rig(tag).await; r.key(); std::fs::write(r.home.join("token"), "roottoken").unwrap(); let (reg, _) = crate::net::start::open(&r.home, "127.0.0.1", 3787).unwrap();
    for clients in [&[1, 2][..], &[3]] { let t = reg.enroll("t", reg.create(&["https://m.ts.net".to_string()])["code"].as_str().unwrap(), "P")["token"].as_str().unwrap().to_string(); for c in clients { assert_eq!(reg.resolve(&t, *c, "/ws"), t); } }
    let outs = (1..=5).map(|c| (c, r.hub.attach(c))).collect(); Two { r, _reg: reg, outs }
}
impl Two {
    fn call(&self, client: u64, p: Value) -> tokio::task::JoinHandle<Value> { let hub = self.r.hub.clone(); tokio::spawn(async move { let h = hub.rpc_for("bots.voice").unwrap(); tokio::time::timeout(STUCK, h.call(&hub, &Caller { gen: "1".into(), client }, &json!(7), "bots.voice", &p)).await.expect("never answered").remove(0) }) }
    fn start(&self, client: u64, thread: &str, always: bool) -> tokio::task::JoinHandle<Value> { self.call(client, json!({"op":"start","thread":thread,"draft":"","src":"client","always":always})) }
    /// A session of `client`, its helper listening: its address and the helper's process.
    async fn runs(&self, client: u64, thread: &str, always: bool) -> (String, String) {
        let f = self.r.bin.join("live-pid"); let _ = std::fs::remove_file(&f);
        let a = self.start(client, thread, always).await.unwrap(); let p = a["path"].as_str().unwrap().to_string(); assert!(!p.is_empty(), "{a}"); (p, self.helper().await)
    }
    async fn helper(&self) -> String { let f = self.r.bin.join("live-pid"); assert!(comes(|| std::fs::read_to_string(&f).is_ok_and(|p| p.ends_with('\n'))).await, "no helper"); std::fs::read_to_string(&f).unwrap().trim().into() }
    fn live(&self) -> Option<(u64, String)> { self.r.v.st.lock().unwrap().live.as_ref().map(|l| (l.client, l.thread.clone())) }
    fn go(&self, ms: u64) { self.r.v.clock.hand.get().unwrap().now.send_modify(|n| *n += Duration::from_millis(ms)) }
    /// A start waits for its turn now, until a moment that is still to come.
    async fn held(&self) { let h = self.r.v.clock.hand.get().unwrap(); assert!(comes(|| h.next.lock().unwrap().is_some_and(|t| t > h.now())).await, "no start is held") }
    /// What `client` was told since the last time.
    fn told(&mut self, client: u64) -> Vec<Value> { let o = self.outs.get_mut(&client).unwrap(); let mut all = vec![]; while let Ok(f) = o.try_recv() { if let Out::Value(v) = f { if v["t"] == "voice" { all.push(v) } } } all }
}
/// What a start is answered, held or not: never nothing (`Two::call`).
async fn answer(s: tokio::task::JoinHandle<Value>) -> Value { s.await.unwrap() }
fn alive(pid: &str) -> bool { crate::proc::std_cmd(crate::proc::Kind::Local, "kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success() }
fn refused(fs: &[Value]) -> bool { fs.iter().any(|f| f["ev"] == "view" && f["view"]["note"] == format!("Dictation: {BUSY}")) }

/// Who may take the place of a client that records, after how long without a byte of its sound.
#[tokio::test(flavor = "multi_thread")] async fn a_start_takes_the_place_of_a_client_that_is_not_heard_and_of_no_other() {
    let _g = ONE.lock().await;
    // (what, who starts, ms of silence before it, ms more while it is held, taken)
    for (i, (name, by, before, held, taken)) in [("the same device, silent for 2 s", 2, 2000, 0, true), ("the same device, silent for less", 2, 200, 1800, true), ("another device, silent for 4 s", 3, 4000, 0, false),
        ("another device, silent for 64.9 s", 3, 64_900, 0, false), ("another device, silent for 65 s", 3, 65_000, 0, true), ("the hub's own token, silent for 64.9 s", 4, 64_900, 0, false), ("the hub's own token, silent for 65 s", 4, 65_000, 0, true)].into_iter().enumerate() {
        for always in [false, true] {
            let name = format!("{name}{}", if always { ", always on" } else { "" }); let mut t = two(&format!("take{i}{always}")).await;
            let (old, pid) = t.runs(1, "t1", always).await; t.go(500); assert_eq!(upload(&t.r, &format!("{old}&at=0"), &[1; 640]).await.0, "200 OK", "{name}"); let _ = std::fs::remove_file(t.r.bin.join("live-pid"));
            t.go(before); let s = t.start(by, "t1", always); if held > 0 { t.held().await; assert_eq!(t.live().unwrap().0, 1, "{name}: not yet"); t.go(held) }
            let a = answer(s).await; let p = a["path"].as_str().unwrap().to_string(); assert_eq!(!p.is_empty(), taken, "{name}: {a}");
            if !taken { assert!(refused(&t.told(by)), "{name}"); assert!(alive(&pid)); assert_eq!(t.live().unwrap().0, 1, "{name}"); assert_eq!(upload(&t.r, &format!("{old}&at=640"), &[1; 640]).await, ("200 OK".into(), "ok 1280".into()), "{name}"); continue }
            // the old one is told, its helper is gone and its sound goes nowhere, also what was on its way
            let fs = t.told(1); assert!(fs.iter().any(|f| f["ev"] == "stop") && fs.iter().any(off), "{name}: {fs:?}"); assert!(comes(|| !alive(&pid)).await, "{name}");
            assert_eq!(upload(&t.r, &format!("{old}&at=640"), &[1; 640]).await, ("404 Not Found".into(), "no such session 640".into()), "{name}"); let mine = t.helper().await;
            assert_eq!(upload(&t.r, &format!("{p}&at=0"), &[2; 320]).await, ("200 OK".into(), "ok 320".into()), "{name}");
            // told, it says stop, as the web page does, and that line stalls again and again: the new one goes on, and nothing starts for the old one
            assert_eq!(t.call(1, json!({"op":"stop"})).await.unwrap()["ok"], true); for _ in 0..3 { t.go(3000); tokio::time::sleep(Duration::from_millis(500)).await }
            assert_eq!((t.live().map(|l| l.0), t.r.hears(), alive(&mine)), (Some(by), true, true), "{name}"); let fs = t.told(1); assert!(!fs.iter().any(|f| f["ev"] == "audio"), "{name}: {fs:?}");
            if always { let g = t.r.v.st.lock().unwrap(); let a = g.always.as_ref().unwrap(); assert_eq!((a.client, a.off), (by, false), "{name}") }
            // its own end is as ever; always-on goes on at the client that has it now
            assert_eq!(upload(&t.r, &format!("{p}&at=320&end=1"), &[]).await.0, "200 OK"); assert!(comes(|| t.r.v.sink(p.split('=').nth(1).unwrap()).is_none()).await, "{name}");
            if always { assert!(comes(|| t.live().is_some_and(|l| l.0 == by)).await, "{name}") } else { assert_eq!(std::fs::read(t.r.bin.join("audio")).unwrap(), [2; 320], "{name}") }
        }
    }
}
#[tokio::test(flavor = "multi_thread")] async fn a_client_that_is_heard_or_was_stopped_and_the_hubs_microphone_keep_their_place() {
    let _g = ONE.lock().await;
    // the hub's own microphone, however long
    let mut t = two("keep-hub").await; t.call(1, json!({"op":"start","thread":"t1","draft":"","src":"hub"})).await.unwrap(); t.helper().await; t.go(1_000_000);
    for by in [2, 3] { assert_eq!(t.start(by, "t2", false).await.unwrap()["path"], ""); assert!(refused(&t.told(by))); } assert_eq!(t.live(), Some((1, "t1".into())));
    // stopped, its last sound may still come
    let mut t = two("keep-stopped").await; let (p, _) = t.runs(1, "t1", false).await; assert_eq!(upload(&t.r, &format!("{p}&at=0"), &[1; 64]).await.0, "200 OK"); t.call(1, json!({"op":"stop"})).await.unwrap(); t.go(5000);
    assert_eq!(t.start(2, "t1", false).await.unwrap()["path"], ""); assert!(refused(&t.told(2))); assert_eq!(upload(&t.r, &format!("{p}&at=64"), &[1; 64]).await, ("200 OK".into(), "ok 128".into()));
    // it comes back while the other one waits
    let mut t = two("keep-back").await; let (p, _) = t.runs(1, "t1", true).await; t.go(1000); let s = t.start(2, "t1", true); t.held().await; t.go(900); assert_eq!(upload(&t.r, &format!("{p}&at=0"), &[1; 64]).await.0, "200 OK"); t.go(100);
    // it was no 2 s without sound: the start waits on, as long as a phone does, and then it is refused
    t.held().await; assert_eq!(t.live().unwrap().0, 1); t.go(1500); assert_eq!(upload(&t.r, &format!("{p}&at=64"), &[1; 64]).await.0, "200 OK"); t.go(400); assert_eq!(answer(s).await["path"], ""); assert!(refused(&t.told(2))); assert_eq!(t.live().unwrap().0, 1); assert!(t.r.hears());
}
/// One request that takes 10 s, a few bytes a second: that is a client that is heard.
#[tokio::test(flavor = "multi_thread")] async fn a_slow_request_is_sound_that_arrives() {
    let _g = ONE.lock().await; let mut t = two("slow").await; let (p, _) = t.runs(1, "t1", false).await; assert_eq!(upload(&t.r, &format!("{p}&at=0"), &[1; 64]).await.0, "200 OK");
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let mut c = tokio::net::TcpStream::connect(l.local_addr().unwrap()).await.unwrap(); let (mut s, _) = l.accept().await.unwrap(); let (v, hub) = (t.r.v.clone(), t.r.hub.clone());
    // the second half was sent before: what comes again shows as well that the line lives
    let up = tokio::spawn(async move { let req = Req { method: "POST".into(), target: format!("{p}&at=0"), headers: vec![], body: vec![], peer: None, trusted: false }; VoiceIn(v).call_body(&hub, &req, Body::new(&mut s, 100, false)).await.status });
    let at = |t: &Two| t.r.v.st.lock().unwrap().live.as_ref().unwrap().got.lock().unwrap().at;
    for _ in 0..10 { t.go(1000); let now = t.r.v.clock.now(); c.write_all(&[1; 10]).await.unwrap(); assert!(comes(|| at(&t) == now).await, "bytes came, and nobody noted it"); }
    t.go(1500); let s = t.start(2, "t1", false); t.held().await; assert_eq!(t.live().unwrap().0, 1); assert_eq!(up.await.unwrap(), "200 OK"); t.go(500); assert!(!answer(s).await["path"].as_str().unwrap().is_empty(), "after the last byte 2 s went by"); assert!(!refused(&t.told(2)));
}
#[tokio::test(flavor = "multi_thread")] async fn starts_that_meet_and_one_nobody_waits_for() {
    let _g = ONE.lock().await;
    // the second one is told at once, and the first one gets its turn; twice as many change nothing
    let mut t = two("meet").await; t.runs(1, "t1", false).await; t.go(500); let s = t.start(2, "t1", false); t.held().await;
    for by in [3, 4, 5] { assert_eq!(tokio::time::timeout(STUCK, async { t.start(by, "t3", false).await.unwrap() }).await.unwrap()["path"], ""); assert!(refused(&t.told(by))) }
    t.go(1500); assert_ne!(answer(s).await["path"], ""); assert_eq!(t.live().unwrap().0, 2);
    // nobody listens: of many at the same moment one starts
    let mut t = two("meet-free").await; let all: Vec<_> = [1, 3, 4, 5].map(|c| t.start(c, &format!("t{c}"), false)).into_iter().collect(); let mut got = 0; for s in all { if answer(s).await["path"] != "" { got += 1 } } assert_eq!(got, 1);
    assert_eq!([1, 3, 4, 5].iter().filter(|c| refused(&t.told(**c))).count(), 3);
    // it goes away while it is held: the old one stays, and the next start may come. Or it says stop: the place is free then, and it does not take it
    for gone in [true, false] {
        let t = two(&format!("meet-gone{gone}")).await; let (p, _) = t.runs(1, "t1", false).await; t.go(500); let s = t.start(2, "t1", false); t.held().await;
        if gone { t.r.hub.detach(2); t.go(1500) } else { t.call(2, json!({"op":"stop"})).await.unwrap(); assert_eq!(upload(&t.r, &format!("{p}&at=0&end=1"), &[]).await.0, "200 OK"); }
        assert_eq!(answer(s).await["path"], "", "gone {gone}"); assert_eq!(t.live().map(|l| l.0), gone.then_some(1)); assert!(t.r.v.st.lock().unwrap().starting.is_none());
        if gone { assert_eq!(upload(&t.r, &format!("{p}&at=0"), &[1; 64]).await.0, "200 OK"); t.go(65_000); assert_ne!(t.start(3, "t1", false).await.unwrap()["path"], "") }
    }
    // the old session ends by itself: the held start need not wait for the rest
    let t = two("meet-ends").await; let (p, _) = t.runs(1, "t1", false).await; t.go(500); let s = t.start(2, "t1", false); t.held().await; upload(&t.r, &format!("{p}&at=0&end=1"), &[]).await; assert_ne!(answer(s).await["path"], "");
}
/// A refused start is told to the client that asked, and to nobody else.
#[tokio::test(flavor = "multi_thread")] async fn a_refused_start_changes_nothing() {
    let _g = ONE.lock().await;
    for (by, src) in [(3, "client"), (3, "hub"), (4, "client")] {
        let mut t = two(&format!("refused{by}{src}")).await; let (p, _) = t.runs(1, "t1", true).await; assert!(comes(|| t.r.v.view("t1")["state"] == "live").await); tokio::time::sleep(Duration::from_millis(200)).await; t.told(1);
        let state = |t: &Two| { let g = t.r.v.st.lock().unwrap(); let a = g.always.as_ref().unwrap(); (a.client, a.off, a.paused.clone(), a.params.clone()) }; let (was, view) = (state(&t), t.r.v.view("t1"));
        for th in ["t1", "t2"] { for always in [true, false] { let a = t.call(by, json!({"op":"start","thread":th,"draft":"","src":src,"always":always})).await.unwrap(); assert_eq!(a["path"], ""); let fs = t.told(by); assert!(refused(&fs) && fs.iter().any(off), "{by} {src} {th} {always}: {fs:?}"); } }
        assert_eq!((state(&t), t.r.v.view("t1")), (was, view), "{by} {src}"); let fs = t.told(1); assert!(!fs.iter().any(off) && !refused(&fs), "{fs:?}"); assert_eq!(upload(&t.r, &format!("{p}&at=0"), &[1; 64]).await.0, "200 OK");
    }
}
/// Always-on ended by its last request, before the stop: the hub starts it again a second later. The client was faster, and its new session is not disturbed.
#[tokio::test(flavor = "multi_thread")] async fn the_hubs_own_start_of_always_on_leaves_a_running_session_alone() {
    let _g = ONE.lock().await;
    for always in [true, false] {
        let mut t = two(&format!("own{always}")).await; let (p, _) = t.runs(1, "t1", true).await; let key = p.split('=').nth(1).unwrap().to_string();
        assert_eq!(upload(&t.r, &format!("{p}&at=0&end=1"), &[]).await.0, "200 OK"); assert!(comes(|| t.r.v.sink(&key).is_none()).await); t.told(1);
        let (_, pid) = t.runs(1, "t1", always).await; tokio::time::sleep(Duration::from_millis(2500)).await;
        let fs = t.told(1); assert!(!fs.iter().any(off) && !refused(&fs), "always on {always}: {fs:?}"); assert_eq!((t.live(), alive(&pid), t.r.v.view("t1")["on"].clone()), (Some((1, "t1".into())), true, json!(true)), "always on {always}");
    }
}
/// Refused because the same client dictates: always-on is noted, and starts when that is over.
#[tokio::test(flavor = "multi_thread")] async fn always_on_asked_for_while_the_same_client_dictates_starts_after_that() {
    let _g = ONE.lock().await;
    for src in ["client", "hub"] {
        let mut t = two(&format!("after{src}")).await; let (p, _) = t.runs(1, "t1", false).await; t.told(1);
        assert_eq!(t.call(1, json!({"op":"start","thread":"t1","draft":"","src":src,"always":true})).await.unwrap()["path"], ""); let fs = t.told(1); assert!(refused(&fs) && !fs.iter().any(off), "{src}: {fs:?}"); assert!(t.r.hears());
        assert_eq!(upload(&t.r, &format!("{p}&at=0&end=1"), &[]).await.0, "200 OK"); assert!(comes(|| t.r.v.st.lock().unwrap().live.as_ref().is_some_and(|l| l.always && l.client == 1 && l.upload == (src == "client"))).await, "{src}");
    }
}
/// The web page's sound has a way of its own into the session: it counts as well, from the first byte of a piece on.
#[tokio::test(flavor = "multi_thread")] async fn sound_from_a_browser_is_heard_as_it_comes() {
    let _g = ONE.lock().await; let t = two("browser").await; let (p, _) = t.runs(1, "t1", false).await; let key = p.split('=').nth(1).unwrap(); t.r.v.st.lock().unwrap().live.as_mut().unwrap().browser_owner = Some("b".into());
    let silent = || t.r.v.clock.now() - t.r.v.st.lock().unwrap().live.as_ref().unwrap().got.lock().unwrap().at;
    t.go(1000); t.r.v.browser_heard("other", key, true); t.r.v.browser_heard("b", "wrong", true); assert_eq!(t.r.v.browser_chunk("b", key, vec![], false), Ok(1)); assert_eq!(silent(), Duration::from_secs(1), "not its sound, or none");
    let began = || t.r.v.st.lock().unwrap().live.as_ref().unwrap().got.lock().unwrap().began; t.r.v.browser_heard("b", key, true); let b = began(); assert_eq!((silent(), b), (Duration::ZERO, t.r.v.clock.now())); t.go(500); t.r.v.browser_heard("b", key, false); assert_eq!((silent(), began()), (Duration::ZERO, b)); t.go(1000); assert_eq!(t.r.v.browser_chunk("b", key, vec![0; 64], false), Ok(1)); assert_eq!(silent(), Duration::ZERO);
}
/// A dictation takes the place of an always-on session: always-on is off then, and does not start at the client that only dictated.
#[tokio::test(flavor = "multi_thread")] async fn a_dictation_that_takes_the_place_of_always_on_ends_it() {
    let _g = ONE.lock().await; let mut t = two("ends-always").await; t.runs(1, "t1", true).await; t.go(2000); let (p, _) = t.runs(2, "t1", false).await; assert_eq!(t.r.v.view("t1")["always"]["on"], false);
    assert_eq!(upload(&t.r, &format!("{p}&at=0&end=1"), &[]).await.0, "200 OK"); assert!(comes(|| t.live().is_none()).await); t.told(2);
    tokio::time::sleep(Duration::from_millis(2500)).await; assert_eq!(t.live(), None); let fs = t.told(2); assert!(!fs.iter().any(|f| f["ev"] == "audio"), "{fs:?}");
}
/// The client is gone, and what it had sent still trickles in: one request, begun before the start. It holds the place no longer than a start waits; for another device it is heard.
#[tokio::test(flavor = "multi_thread")] async fn what_is_left_of_a_gone_clients_sound_does_not_hold_its_place() {
    let _g = ONE.lock().await; let mut t = two("rest").await; let (p, _) = t.runs(1, "t1", true).await;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let mut c = tokio::net::TcpStream::connect(l.local_addr().unwrap()).await.unwrap(); let (mut s, _) = l.accept().await.unwrap(); let (v, hub, q) = (t.r.v.clone(), t.r.hub.clone(), format!("{p}&at=0"));
    let up = tokio::spawn(async move { let req = Req { method: "POST".into(), target: q, headers: vec![], body: vec![], peer: None, trusted: false }; VoiceIn(v).call_body(&hub, &req, Body::new(&mut s, 700, false)).await });
    let at = |t: &Two| t.r.v.st.lock().unwrap().live.as_ref().unwrap().got.lock().unwrap().at; let mut more = async |t: &Two| { let now = t.r.v.clock.now(); c.write_all(&[1; 100]).await.unwrap(); assert!(comes(|| t.live().unwrap().0 == 1 && at(t) == now).await) };
    t.go(500); more(&t).await; t.go(100); let s = t.start(2, "t1", true); t.held().await;
    for _ in 0..5 { t.go(500); more(&t).await; assert_eq!(t.live().unwrap().0, 1, "not yet"); }
    assert_eq!(answer(t.start(3, "t1", false)).await["path"], ""); assert!(refused(&t.told(3)));
    t.go(500); assert_ne!(answer(s).await["path"], "", "3 s are over"); assert_eq!(t.live().unwrap().0, 2);
    c.write_all(&[1; 100]).await.unwrap(); assert_eq!(up.await.unwrap().status, "409 Conflict", "the rest goes nowhere"); assert_eq!(t.r.v.st.lock().unwrap().live.as_ref().unwrap().got.lock().unwrap().bytes, 0);
}
/// Always-on is about to start again when another start is on its way, which then comes to nothing; or the person stops it in that moment.
#[tokio::test(flavor = "multi_thread")] async fn always_on_starts_again_after_a_start_that_came_to_nothing_and_not_after_a_stop() {
    let _g = ONE.lock().await;
    for stopped in [false, true] {
        let t = two(&format!("nothing{stopped}")).await; let (p, _) = t.runs(1, "t1", true).await; let key = p.split('=').nth(1).unwrap().to_string();
        assert_eq!(upload(&t.r, &format!("{p}&at=0&end=1"), &[]).await.0, "200 OK"); assert!(comes(|| t.r.v.sink(&key).is_none()).await); tokio::time::sleep(Duration::from_millis(200)).await;
        if stopped { t.call(1, json!({"op":"stop"})).await.unwrap(); } else { t.r.v.st.lock().unwrap().starting = Some((3, false)) }
        tokio::time::sleep(Duration::from_millis(1800)).await; assert_eq!(t.live(), None, "stopped {stopped}");
        if !stopped { t.r.v.st.lock().unwrap().starting = None; assert!(comes(|| t.live() == Some((1, "t1".into()))).await, "always-on is off for good"); }
    }
}
/// The stop that a client sends by itself after its session was cut off does nothing. One that a person presses there ends the session that runs, as at any client.
#[tokio::test(flavor = "multi_thread")] async fn a_person_can_stop_at_the_client_that_was_cut_off() {
    let _g = ONE.lock().await;
    // (seconds after the cut, whether that stop counts)
    for (i, stops) in [&[(0, false), (0, true)][..], &[(9, false), (1, true)], &[(11, true)]].into_iter().enumerate() {
        let mut t = two(&format!("press{i}")).await; t.runs(1, "t1", false).await; t.go(2000); t.runs(2, "t1", false).await; t.told(2);
        for (secs, counts) in stops {
            t.go(secs * 1000); t.call(1, json!({"op":"stop"})).await.unwrap(); let asked = t.r.v.st.lock().unwrap().live.as_ref().is_some_and(|l| l.client == 2 && l.asked.is_some());
            assert_eq!((asked, t.told(2).iter().any(|f| f["ev"] == "stop")), (*counts, *counts), "case {i}, {secs} s later");
        }
        t.go(4000); assert!(comes(|| t.live().is_none()).await, "case {i}: it ends");
    }
}
#[tokio::test(flavor = "multi_thread")] async fn auto_send_disabled_persists_and_keeps_dictated_text_in_composer() {
    let _g = ONE.lock().await;
    let mut r = rig("autosend").await;
    commit(&r.hub, &[("voice.engine".to_string(), "local".to_string())]).await.unwrap();
    std::fs::write(r.bin.join("eot"), "").unwrap();

    // Default (enabled): view reports auto_send=true and finished utterance triggers an EOT countdown.
    r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"hub"})).await;
    let fs_on = r.until(|v| v["ev"] == "countdown" && v["ms"].as_u64().unwrap_or(0) > 0).await;
    assert!(fs_on.iter().any(|f| f["ev"] == "view" && f["view"]["auto_send"] == true), "{fs_on:?}");
    r.rpc(json!({"op":"stop"})).await;
    r.until(|v| off(v) && v["thread"] == "t1").await;

    // Disable via Settings page-act: persists in hub settings and reflects in voice.page rows.
    let res = r.rpc(json!({"op":"page-act","action":"setting","value":"voice.auto_send=off"})).await;
    assert_eq!(res["ok"], true, "{res}");
    let page = r.rpc(json!({"op":"page"})).await;
    let row = page["rows"].as_array().unwrap().iter().find(|row| row["label"] == "Auto-send dictation").unwrap();
    let lit: Vec<&str> = row["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).filter_map(|b| b["label"].as_str()).collect();
    assert_eq!(lit, vec!["Off"]);

    // Dictate with auto-send disabled: words are inserted into the draft, auto_send=false on views, no countdown or send command.
    r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"hub"})).await;
    let mut fs_off = r.until(|v| v["ev"] == "edit").await;
    r.rpc(json!({"op":"stop"})).await;
    fs_off.extend(r.until(|v| off(v) && v["thread"] == "t1").await);
    assert_eq!(replay(&fs_off, ""), "Ship it today.");
    assert!(!fs_off.iter().any(|f| f["ev"] == "countdown" && f["ms"].as_u64().unwrap_or(0) > 0), "no countdown when disabled: {fs_off:?}");
    assert!(!fs_off.iter().any(|f| f["ev"] == "command" && f["cmd"] == "send"), "no auto-send command when disabled: {fs_off:?}");
    assert_eq!(fs_off.last().unwrap()["view"]["auto_send"], false);

    // limits.set changes the setting outside page_act. The same session hears both changes.
    r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"hub"})).await;
    r.until(|v| v["ev"] == "edit").await;
    for (value, on) in [("", true), ("off", false)] {
        commit(&r.hub, &[(crate::voice::AUTO_SEND.into(), value.into())]).await.unwrap();
        assert_eq!(auto_send_now(&r.hub).await, on);
        r.hub.voice_service.get().unwrap().auto_send_changed();
        r.until(|v| v["ev"] == "view" && v["view"]["on"] == true && v["view"]["auto_send"] == on).await;
    }
    r.rpc(json!({"op":"stop"})).await;
    r.until(|v| off(v) && v["thread"] == "t1").await;

    // Re-enable via Settings page-act: On is lit again.
    let res = r.rpc(json!({"op":"page-act","action":"setting","value":"voice.auto_send="})).await;
    assert_eq!(res["ok"], true, "{res}");
    let page = r.rpc(json!({"op":"page"})).await;
    let row = page["rows"].as_array().unwrap().iter().find(|row| row["label"] == "Auto-send dictation").unwrap();
    let lit: Vec<&str> = row["buttons"].as_array().unwrap().iter().filter(|b| b["on"] == true).filter_map(|b| b["label"].as_str()).collect();
    assert_eq!(lit, vec!["On"]);
}

#[tokio::test(flavor = "multi_thread")] async fn low_confidence_session_raises_no_ask_and_keeps_doubt_with_autosend_on_and_off() {
    let _g = ONE.lock().await;
    let mut r = rig("low-conf").await;
    commit(&r.hub, &[("voice.engine".to_string(), "local".to_string())]).await.unwrap();
    std::fs::write(r.bin.join("low-conf"), "").unwrap();

    // Settings page keeps Dictionary and Learned fixes without promising a post-dictation Fix prompt.
    let page = r.rpc(json!({"op":"page"})).await;
    let rows = page["rows"].as_array().unwrap();
    assert!(rows.iter().any(|row| row["label"] == "Dictionary"), "Dictionary row stays");
    let learned = rows.iter().find(|row| row["label"] == "Learned fixes").unwrap();
    assert_eq!(learned["note"], "None yet.");

    // Auto-send ON: low-confidence word ("blorp", p=35) and technical word ("R12") arrive whole,
    // raise no clarify ask, start EOT countdown, and keep agent doubt metadata.
    r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"hub"})).await;
    let mut fs_on = r.until(|v| v["ev"] == "countdown" && v["ms"].as_u64().unwrap_or(0) > 0).await;
    r.rpc(json!({"op":"stop"})).await;
    fs_on.extend(r.until(|v| off(v) && v["thread"] == "t1").await);
    assert_eq!(replay(&fs_on, ""), "Check the blorp on R12.");
    assert!(fs_on.iter().filter(|f| f["ev"] == "view").all(|f| f["view"]["ask"].is_null()), "no clarify ask: {fs_on:?}");
    let meta_on = fs_on.iter().rev().find(|f| f["ev"] == "meta").expect("meta frame");
    assert_eq!(meta_on["voice"]["doubt"], json!(["blorp"]));

    // Auto-send OFF: text arrives whole in composer, no ask, no countdown/send, doubt metadata kept.
    assert_eq!(r.rpc(json!({"op":"page-act","action":"setting","value":"voice.auto_send=off"})).await["ok"], true);
    r.rpc(json!({"op":"start","thread":"t1","draft":"","src":"hub"})).await;
    let mut fs_off = r.until(|v| v["ev"] == "edit").await;
    r.rpc(json!({"op":"stop"})).await;
    fs_off.extend(r.until(|v| off(v) && v["thread"] == "t1").await);
    assert_eq!(replay(&fs_off, ""), "Check the blorp on R12.");
    assert!(fs_off.iter().filter(|f| f["ev"] == "view").all(|f| f["view"]["ask"].is_null()), "no clarify ask: {fs_off:?}");
    assert!(!fs_off.iter().any(|f| f["ev"] == "countdown" && v_ms(f) > 0), "no countdown when off: {fs_off:?}");
    assert!(!fs_off.iter().any(|f| f["ev"] == "command" && f["cmd"] == "send"), "no auto-send when off: {fs_off:?}");
    let meta_off = fs_off.iter().rev().find(|f| f["ev"] == "meta").expect("meta frame");
    assert_eq!(meta_off["voice"]["doubt"], json!(["blorp"]));
}
fn v_ms(f: &Value) -> u64 { f["ms"].as_u64().unwrap_or(0) }

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_voice_removal_is_not_success() {
    let _guard = ONE.lock().await;
    let r = rig("remove-failed").await;
    let print = crate::voice::speaker::path(&r.home);
    std::fs::create_dir_all(&print).unwrap();
    std::fs::create_dir_all(key_path(&r.home)).unwrap();
    assert!(r.v.op(&r.hub, 1, "speaker-reset").await.is_err());
    assert!(r.v.op(&r.hub, 1, "unkey").await.is_err());
    std::fs::remove_dir(print).unwrap();
    assert!(r.v.op(&r.hub, 1, "speaker-reset").await.is_ok());
}
